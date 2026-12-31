//! Camera makers' own RAW formats, as far as they are TIFF underneath: the raw image's
//! samples, filter, levels and crop from the file's directories and maker notes, and its
//! colour fitted to the camera's own JPEG preview (see `fit`), since these files carry no
//! colour matrix.

pub(crate) mod arri;
mod balance;
pub(crate) mod canon;
mod finish;
pub(crate) mod fuji;
mod hasselblad;
pub(crate) mod headerless;
mod kodak;
pub(crate) mod leaf;
pub(crate) mod light;
pub(crate) mod minolta;
pub(crate) mod nikon;
pub(crate) mod olympus;
mod packing;
mod panasonic;
mod pentax;
pub(crate) mod phaseone;
pub(crate) mod samsung;
pub(crate) mod sigma;
mod sony;
#[cfg(test)]
pub(crate) mod tests;
mod ycc;

pub(crate) use canon::cr2::CANON_RAW_DATA;
pub(crate) use finish::{finish, finish_fitted, masked_black, shifted};
pub(crate) use packing::{
    Packing, looks_like_noise, rough_score, unpack_as, unpack_choose, unpack_guess,
};

use crate::develop::{cmyg, fit};
use crate::dng::colour::{AS_SHOT_NEUTRAL, colour};
use crate::dng::{self, Layout};
use crate::geometry::{self, Rect};
use crate::raw::ColorSource;
use crate::tiff::tags::*;
use crate::tiff::{Ifd, Tiff};
use crate::{Cfa, Error, Raw, Result, Rgb8};
use canon::cr2;
use kodak::radc;
use sony::{arw6, srf};
use ycc::{ycc_rgb, ycc_tiles};

pub(crate) const MAKE: u16 = 271;
pub(crate) const MODEL: u16 = 272;
pub(crate) const JPEG_OFFSET: u16 = 513;
pub(crate) const JPEG_LENGTH: u16 = 514;
pub(crate) const EXIF_CFA_PATTERN: u16 = 41730;
pub(crate) const SONY_BLACK_LEVEL: u16 = 0x7310;
pub(crate) const SONY_WHITE_LEVEL: u16 = 0x787f;
/// PackBits, which Pentax and Samsung write on samples that are only packed.
pub(crate) const PACKBITS: u32 = 32773;
pub(crate) const SAMSUNG_WORDS: u32 = 32769;
pub(crate) const SAMSUNG_PACKED: u32 = 32770;
pub(crate) const SAMSUNG_CODED: u32 = 32772;
pub(crate) const KODAK: u32 = 65000;
/// Where Samsung's compressed rows start, as offsets from the strip.
pub(crate) const SAMSUNG_ROWS: u16 = 0xa010;
pub(crate) const YCBCR: u32 = 6;
pub(crate) const NIKON: u32 = 34713;
/// Sony's ARW6 ("Compressed RAW 2"), a wavelet code.
pub(crate) const ARW6: u32 = 32766;
/// Kodak's RADC (the DC40 and DC50), and the rate that says how it codes values outright.
pub(crate) const RADC: u32 = 32867;
pub(crate) const COMPRESSED_BITS_PER_PIXEL: u16 = 0x9102;
pub(crate) const PANA_JPEG: u16 = 0x2e;

/// The raw image before colour: what each format's reader finds.
pub(crate) struct Image {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u16>,
    /// The filter from the file's metadata, when it says.
    pub cfa: Option<Cfa>,
    /// The filter the metadata suggests but that is not trusted over the preview fit.
    pub hint: Option<[u8; 4]>,
    pub area: Rect,
    pub crop: Rect,
    /// Black per filter position (row by row from the area's corner), when the file says.
    pub black: Option<[f32; 4]>,
    pub white: White,
}

/// What a file says of its white level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum White {
    Stated(f32),
    /// Only how many bits a sample has; 16 may be no more than what they are stored in.
    Bits(u32),
}

/// Decode a non-DNG camera RAW file, refusing images over `max_pixels`.
pub(crate) fn decode_within(bytes: &[u8], max_pixels: usize) -> Result<Raw> {
    let tiff = Tiff::new(bytes)
        .ok_or_else(|| Error::Unrecognized("not a RAW format fcs-raw knows".into()))?;
    let chain = chain(&tiff)?;
    let ifd0 = chain.first().ok_or("TIFF has no directories")?;
    let make = text(&tiff, ifd0, MAKE)?;
    let ifds = with_subs(&tiff, &chain)?;
    let orientation = orientation(&tiff, ifd0, &ifds)?;
    let mut previews = previews(&tiff, &ifds);
    if let Some(picture) = nikon::high_efficiency(&tiff, &ifds, &previews, max_pixels) {
        let orientation = match orientation {
            1..=8 => orientation as u16,
            _ => 1,
        };
        return Ok(Raw {
            orientation,
            ..picture?
        });
    }
    previews.extend(nikon::preview(&tiff, ifd0));
    previews.extend(olympus::preview(&tiff, ifd0));
    if make.eq_ignore_ascii_case("samsung") {
        previews.extend(samsung::preview(&tiff, ifd0));
    }
    let thumbnails = thumbnails(&tiff, &ifds);
    let mut previews = fit::Previews::new(&previews, &thumbnails, &make);
    previews.as_shot = balance::as_shot(&tiff, &ifds);
    // The preview the colour is fitted to decodes alongside the raw.
    let (image, ()) = rayon::join(
        || {
            if bytes.get(8..10) == Some(b"CR") {
                Ok((cr2::image(&tiff, &chain, max_pixels)?, false))
            } else if tiff.u16_at(2) == Some(0x55) {
                panasonic::image(&tiff, ifd0, &make, max_pixels)
            } else {
                tiff_image(&tiff, &ifds, &make, max_pixels)
            }
        },
        // A limit of none asks only for the size: see `inspect`.
        || {
            if max_pixels > 0 {
                previews.prefetch();
            }
        },
    );
    let (image, partial) = image?;
    let mut raw = finish_fitted(image, &previews, orientation);
    // Hasselblad's files give their colour in DNG's tags; the preview still sets the exposure.
    if ifd0.has(AS_SHOT_NEUTRAL)
        && let Ok((matrix, neutral, _, profile)) = colour(&tiff, ifd0)
    {
        raw.neutral = neutral;
        raw.xyz_to_cam = matrix.or(raw.xyz_to_cam);
        if profile.is_some() {
            raw.color_source = ColorSource::Profile;
        }
        raw.profile = profile;
    }
    Ok(Raw { partial, ..raw })
}

/// The directories' uncompressed 8-bit RGB thumbnails, for files without a JPEG preview.
pub(crate) fn thumbnails(tiff: &Tiff, ifds: &[Ifd]) -> Vec<Rgb8> {
    ifds.iter()
        .filter_map(|ifd| {
            let (w, h) = thumbnail_size(tiff, ifd)?;
            let bytes = strips(tiff, ifd).ok()?;
            let pixels = bytes.get(..w * h * 3)?.to_vec();
            Some(Rgb8 {
                width: w,
                height: h,
                pixels,
            })
        })
        .collect()
}

/// The size of the uncompressed 8-bit RGB thumbnail a directory describes, if it does.
pub(crate) fn thumbnail_size(tiff: &Tiff, ifd: &Ifd) -> Option<(usize, usize)> {
    let field = |tag, default| tiff.uint_or(ifd, tag, default).ok();
    let rgb = field(COMPRESSION, 0)? == UNCOMPRESSED
        && field(PHOTOMETRIC, 0)? == 2
        && field(SAMPLES_PER_PIXEL, 1)? == 3
        && tiff.get(ifd, BITS_PER_SAMPLE).ok()?? == [8.0; 3];
    let (w, h) = (
        field(IMAGE_WIDTH, 0)? as usize,
        field(IMAGE_LENGTH, 0)? as usize,
    );
    // At most eight megapixels (Phase One's iXM has five): not some RGB main image.
    let fits = rgb && w > 0 && h > 0 && w.saturating_mul(h) <= 1 << 23;
    fits.then_some((w, h))
}

/// IFD0 and the directories chained after it.
pub(crate) fn chain(tiff: &Tiff) -> Result<Vec<Ifd>> {
    let mut out = vec![tiff.ifd(tiff.first_ifd)?];
    let mut at = tiff.first_ifd;
    while out.len() < 16 {
        match tiff.next_ifd(at) {
            Some(next) if next != at => match tiff.ifd(next) {
                Ok(ifd) => {
                    out.push(ifd);
                    at = next;
                }
                Err(_) => break,
            },
            _ => break,
        }
    }
    Ok(out)
}

/// IFD0's orientation, else Leaf's rotation, else the first other directory's (Sinar's STI says
/// it only of the raw).
pub(crate) fn orientation(tiff: &Tiff, ifd0: &Ifd, ifds: &[Ifd]) -> Result<u32> {
    Ok(match tiff.uint_or(ifd0, ORIENTATION, 1)? {
        1 => leaf::rotation(tiff, ifd0)
            .or_else(|| {
                ifds.iter()
                    .filter_map(|ifd| tiff.uint_or(ifd, ORIENTATION, 1).ok())
                    .find(|&o| o != 1)
            })
            .unwrap_or(1),
        o => o,
    })
}

/// Whether a maker's TIFF holds full colour a pixel rather than a mosaic: Canon's and Nikon's
/// small raws and Sony's merged pixel shifts.
pub(crate) fn is_linear(tiff: &Tiff, ifds: &[Ifd]) -> bool {
    if tiff.bytes.get(8..10) == Some(b"CR") {
        let frame = ifds
            .get(3)
            .and_then(|raw| tiff.uint(raw, STRIP_OFFSETS).ok())
            .and_then(|at| crate::codecs::jpeg::lossless_frame(tiff.bytes.get(at as usize..)?));
        return frame.is_some_and(|(_, _, _, luma)| luma > 1);
    }
    let Some(raw) = raw_directory(tiff, ifds) else {
        // A film scanner's, or the F828's four colours made three.
        let named = |tag| text(tiff, &ifds[0], tag).unwrap_or_default();
        return named(MAKE) == "Nikon" || named(MODEL) == srf::MODEL;
    };
    let field = |tag| tiff.uint_or(raw, tag, 0).unwrap_or(0);
    field(PHOTOMETRIC) == YCBCR
        || field(SAMPLES_PER_PIXEL) == 4
        // A four-colour filter is developed to red, green and blue.
        || matches!(tiff.bytes_of(raw, CFA_PATTERN), Ok(Some(p)) if p.iter().any(|&c| c > 2))
        || field(COMPRESSION) == NIKON && nikon::is_small(tiff, &ifds[0])
}

/// The directories of `chain`, and after them those their SubIFDs tags place.
pub(crate) fn with_subs(tiff: &Tiff, chain: &[Ifd]) -> Result<Vec<Ifd>> {
    let mut ifds = chain.to_vec();
    for ifd in chain {
        let subs = tiff.get(ifd, SUB_IFDS)?.unwrap_or_default();
        ifds.extend(
            subs.into_iter()
                .take(8)
                .filter_map(|at| tiff.ifd(at as usize).ok()),
        );
    }
    Ok(ifds)
}

pub(crate) fn text(tiff: &Tiff, ifd: &Ifd, tag: u16) -> Result<String> {
    let bytes = tiff.bytes_of(ifd, tag)?.unwrap_or_default();
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    Ok(String::from_utf8_lossy(&bytes[..end]).trim().to_owned())
}

/// Where the maker note is, and its bytes.
pub(crate) fn maker_note<'a>(tiff: &Tiff<'a>, ifd0: &Ifd) -> Option<(usize, &'a [u8])> {
    let exif = tiff.ifd(tiff.uint(ifd0, EXIF_IFD).ok()? as usize).ok()?;
    tiff.bytes_at(&exif, MAKER_NOTE).ok()?
}

/// The JPEG of the directory that `tag` of a maker note places. Its length is not always right
/// (the EK-GN120's), but a JPEG says itself where it ends.
fn note_preview<'a>(note: &Tiff<'a>, ifd: &Ifd, tag: u16) -> Option<&'a [u8]> {
    let own = note.ifd(note.uint(ifd, tag).ok()? as usize).ok()?;
    let start = note.uint(&own, JPEG_OFFSET).ok()? as usize;
    let len = note.uint(&own, JPEG_LENGTH).ok()? as usize;
    let jpeg = note.bytes.get(start..)?;
    Some(&jpeg[..len.min(jpeg.len())]).filter(|j| j.starts_with(&[0xFF, 0xD8]))
}

/// The maker note's directory, for makers that write it as a plain IFD at its offset
/// with offsets from the start of the file (Canon).
pub(crate) fn maker_note_ifd(tiff: &Tiff, ifd0: &Ifd) -> Option<Ifd> {
    tiff.ifd(maker_note(tiff, ifd0)?.0).ok()
}

/// A directory's image size, zeros where it does not say.
fn size_of(tiff: &Tiff, ifd: &Ifd) -> (usize, usize) {
    let w = tiff.uint_or(ifd, IMAGE_WIDTH, 0).unwrap_or(0) as usize;
    let h = tiff.uint_or(ifd, IMAGE_LENGTH, 0).unwrap_or(0) as usize;
    (w, h)
}

/// The directory of the raw image: the largest whose samples are a mosaic, or deeper than eight
/// bits.
fn raw_directory<'a>(tiff: &Tiff, ifds: &'a [Ifd]) -> Option<&'a Ifd> {
    ifds.iter()
        .filter(|ifd| {
            let bits = tiff.uint_or(ifd, BITS_PER_SAMPLE, 0).unwrap_or(0);
            let photometric = tiff.uint_or(ifd, PHOTOMETRIC, 0).unwrap_or(0);
            // Old Olympus raws say RGB but hold one sample a pixel.
            let rgb = photometric == 2 && tiff.uint_or(ifd, SAMPLES_PER_PIXEL, 3).unwrap_or(3) != 1;
            photometric == CFA || (bits > 8 && !rgb)
        })
        // The largest; of equals (pixel-shift frames) the first, the primary one.
        .min_by_key(|ifd| {
            let (w, h) = size_of(tiff, ifd);
            std::cmp::Reverse(w.saturating_mul(h))
        })
}

/// The raw image of a TIFF-based file (the largest whose samples are deeper than eight
/// bits), and whether damage cut it short.
fn tiff_image(tiff: &Tiff, ifds: &[Ifd], make: &str, max_pixels: usize) -> Result<(Image, bool)> {
    let size = |ifd: &Ifd| size_of(tiff, ifd);
    let Some(raw) = raw_directory(tiff, ifds) else {
        return match make {
            "Nikon" => nikon::scan(tiff, ifds, max_pixels),
            "Canon" => cr2::tif(tiff, &ifds[0], max_pixels),
            "SONY" if text(tiff, &ifds[0], MODEL)? == srf::MODEL => {
                let (w, h) = size(&ifds[0]);
                srf::image(tiff.bytes, w, h, max_pixels)
            }
            "SONY" => sony::a100(tiff, &ifds[0], max_pixels),
            _ if tiff.uint(&ifds[0], KDC_IFD).is_ok() => {
                kodak::kdc_packed(tiff, &ifds[0], max_pixels)
            }
            _ if tiff
                .get(&ifds[0], GRAY_RESPONSE_CURVE)?
                .is_some_and(|c| c.len() == 256) =>
            {
                kodak::companded(tiff, ifds, max_pixels)
            }
            _ => Err(Error::Unsupported(format!(
                "{make} file has no raw image fcs-raw can find"
            ))),
        }
        .map(|image| (image, false));
    };
    if make.starts_with("Eastman Kodak")
        && let Some(image) = kodak::dc120_image(tiff, raw)?
    {
        return Ok((image, false));
    }
    let (mut w, mut h) = size(raw);
    if w == 0 || h == 0 || w.saturating_mul(h + 8) > max_pixels {
        // The limit less those eight rows, so the refusal is of the same sizes as the check.
        let limit = max_pixels.saturating_sub(w.saturating_mul(8));
        let columns = h > 0
            && tiff.uint_or(raw, COMPRESSION, UNCOMPRESSED)? == SONY
            && strips(tiff, raw).is_ok_and(|s| {
                let (n, row) = (s.len(), w);
                let area = w.saturating_mul(h);
                n != area / 2 * 3 && !(area..area.saturating_add(row)).contains(&n)
            });
        let h = if columns { h.saturating_add(8) } else { h };
        let radc = tiff.uint_or(raw, COMPRESSION, UNCOMPRESSED)? == RADC;
        if radc && w.saturating_mul(h) > limit {
            let (w, h) = (radc::WIDTH, radc::HEIGHT);
            return Err(Error::TooLarge(format!(
                "{make} RAW of {w}x{h} is too large"
            )));
        }
        return Err(Error::size(&format!("{make} RAW"), w, h, limit));
    }
    let compression = tiff.uint_or(raw, COMPRESSION, UNCOMPRESSED)?;
    let ycc = tiff.uint_or(raw, PHOTOMETRIC, 0)? == YCBCR;
    let small = compression == NIKON && nikon::is_small(tiff, &ifds[0]);
    // A four-colour (CMYG) filter, and how many colours it repeats across.
    let complementary = match tiff.bytes_of(raw, CFA_PATTERN)? {
        Some(p) if !ycc && p.iter().any(|&c| c > 2) => {
            let across = tiff
                .get(raw, CFA_REPEAT_PATTERN_DIM)?
                .and_then(|d| d.get(1).copied());
            Some((p, across.unwrap_or(2.0) as usize))
        }
        _ => None,
    };
    let bits = tiff.uint_or(raw, BITS_PER_SAMPLE, 16)?;
    let mut pedestal = 0.0; // added to the black level, for samples lifted off zero
    let mut curve_top = None; // the white of samples mapped through a curve
    let mut unit = 1.0; // the samples' scale against the levels the tags give
    let mut partial = false; // damage cut the samples short
    let data = match compression {
        // Older Olympus raws ("IIRS") hold the even rows, then the odd, from the first strip
        // on: their strip byte counts cover only part of it.
        UNCOMPRESSED if make.starts_with("OLYMPUS") && tiff.bytes.get(2..4) == Some(b"RS") => {
            let at = tiff.uint(raw, STRIP_OFFSETS)? as usize;
            olympus::fields(tiff.bytes.get(at..).unwrap_or_default(), w, h)?
        }
        // Olympus marks its compressed strips uncompressed: they are shorter than 12 bits a sample.
        UNCOMPRESSED
            if (make.starts_with("OLYMPUS") || make.starts_with("OM Digital"))
                && strips(tiff, raw)?.len() < w * h * 3 / 2 =>
        {
            olympus::decode(&strips(tiff, raw)?, w, h)?
        }
        UNCOMPRESSED if make == "SONY" && tiff.uint_or(raw, SAMPLES_PER_PIXEL, 1)? == 4 => {
            sony::pixel_shift(&strips(tiff, raw)?, w, h)?
        }
        UNCOMPRESSED => {
            let data = strips(tiff, raw)?;
            // Too short for the 16 bits the tag says, but long enough for 12 (Olympus E-300).
            let bits = if bits == 16 && (w * h * 3 / 2..w * h * 2).contains(&data.len()) {
                12
            } else {
                bits
            };
            let samples = unpack_guess(&data, w, h, bits, make)?;
            // Olympus's first hold their bits high in the words, but give their black as it was:
            // the E-1 has 12, the E-10 and E-20 10, though some of their samples end in a half.
            if make.starts_with("OLYMPUS") {
                unit = match samples.iter().fold(0, |a, &v| a | v).trailing_zeros() {
                    0..=3 => 1.0,
                    4 => 16.0,
                    _ => 64.0,
                };
            }
            samples
        }
        LOSSLESS_JPEG if let Some(found) = hasselblad::samples(tiff, raw, w, h)? => {
            pedestal = found.1;
            found.0
        }
        LOSSLESS_JPEG if ycc => {
            let layout = Layout::of(tiff, raw, w, h, max_pixels)?;
            let (mcus, luma) = ycc_tiles(tiff, &layout, w, h)?;
            ycc_rgb(&mcus, w / 2, h / (luma / 2), luma, &ycc::JPEG).0
        }
        // Leaf's MOS mark their lossless JPEG 99.
        LOSSLESS_JPEG | 99 => {
            let layout = Layout::of(tiff, raw, w, h, max_pixels)?;
            let mut samples = match sony::quad_tiles(tiff, &layout, w, h)? {
                Some(data) => data,
                None => dng::read_tiles(
                    tiff,
                    &layout,
                    w,
                    h,
                    1,
                    LOSSLESS_JPEG,
                    bits,
                    CFA,
                    false,
                    None,
                )?,
            };
            // The DCS 520, 560 and EOS D2000 store theirs companded.
            (samples, curve_top) = kodak::expanded(tiff, &ifds[0], samples);
            samples
        }
        NIKON if small => nikon::small(&strips(tiff, raw)?, w, h, make)?,
        NIKON => {
            let samples;
            (samples, partial) = nikon::samples(tiff, &ifds[0], raw, w, h, bits, make)?;
            samples
        }
        // Sony's 32767 is a block code at a byte a pixel, or else 12-bit packing.
        SONY if (w * h..w * (h + 1)).contains(&strips(tiff, raw)?.len()) => {
            sony::blocks(tiff, raw, &ifds[0], w, h)?
        }
        RADC => {
            (w, h) = (radc::WIDTH, radc::HEIGHT);
            curve_top = Some(radc::WHITE);
            let rate = tiff.get(raw, COMPRESSED_BITS_PER_PIXEL)?;
            let rate = rate.and_then(|r| r.first().copied());
            radc::decode(&strips(tiff, raw)?, rate)?
        }
        // Its samples come out in units of half a 14-bit step (white 32766).
        ARW6 if bits == 14 => {
            unit = 2.0;
            curve_top = Some(16383.0);
            arw6::decode(&strips(tiff, raw)?, w, h)?
        }
        // Packed samples keep the top 12 of the 14 bits the levels are given at.
        SONY if strips(tiff, raw)?.len() == w * h / 2 * 3 => {
            unit = 0.25;
            unpack_guess(&strips(tiff, raw)?, w, h, bits, make)?
        }
        SONY => {
            h += 8;
            sony::decode_columns(&strips(tiff, raw)?, w, h)?
        }
        PENTAX => pentax::samples(tiff, &ifds[0], raw, w, h)?,
        // Samsung's 32773 (PackBits to others) is coded unless the strip holds every sample.
        PACKBITS
            if make.eq_ignore_ascii_case("samsung")
                && strips(tiff, raw)?.len() < w * h * bits as usize / 8 =>
        {
            samsung::decode_v3(
                tiff.bytes
                    .get(tiff.uint(raw, STRIP_OFFSETS)? as usize..)
                    .ok_or("Samsung RAW data lies outside the file")?,
                w,
                h,
                bits,
            )?
        }
        // Pentax and Samsung label plain packed samples PackBits. 32769 holds 16-bit words
        // (Samsung) or padded 12-bit packing (Epson); Samsung's 32770 without a table of
        // row starts, 12-bit packing.
        PACKBITS | SAMSUNG_WORDS => unpack_guess(&strips(tiff, raw)?, w, h, bits, make)?,
        SAMSUNG_PACKED if !raw.has(SAMSUNG_ROWS) => {
            unpack_guess(&strips(tiff, raw)?, w, h, bits, make)?
        }
        SAMSUNG_CODED => samsung::decode_v2(
            tiff.bytes
                .get(tiff.uint(raw, STRIP_OFFSETS)? as usize..)
                .ok_or("Samsung RAW data lies outside the file")?,
            w,
            h,
        )?,
        SAMSUNG_PACKED => {
            // Little-endian, as the coded rows are, even in a big-endian file.
            let table = tiff.uint(raw, SAMSUNG_ROWS)? as usize;
            let starts = crate::tiff::reads::words(tiff.bytes, table, 4, h, true)
                .ok_or("Samsung RAW row table lies outside the file")?;
            let data = tiff
                .bytes
                .get(tiff.uint(raw, STRIP_OFFSETS)? as usize..)
                .ok_or("Samsung RAW data lies outside the file")?;
            samsung::decode_v1(data, &starts, w, h)?
        }
        KODAK => {
            let samples;
            (samples, curve_top) = kodak::samples(tiff, &ifds[0], raw, w, h)?;
            samples
        }
        c => {
            return Err(Error::Unsupported(format!(
                "{make} RAW compression {c} is not supported yet"
            )));
        }
    };
    let data = if leaf::folded(tiff, &ifds[0]) {
        leaf::unfold_rows(&data, w, h)
    } else {
        data
    };
    let area = (0, 0, w as u32, h as u32);
    let crop = match (
        tiff.get(raw, DEFAULT_CROP_ORIGIN)?,
        tiff.get(raw, DEFAULT_CROP_SIZE)?,
    ) {
        (Some(o), Some(s)) if o.len() == 2 && s.len() == 2 => geometry::default_crop(
            w as u32,
            h as u32,
            o[0] as u32,
            o[1] as u32,
            s[0] as u32,
            s[1] as u32,
        )
        .unwrap_or(area),
        _ => area,
    };
    let ifd0 = &ifds[0];
    let black = [raw, ifd0]
        .into_iter()
        .find_map(|ifd| four(tiff.get(ifd, SONY_BLACK_LEVEL).ok()??))
        .or_else(|| four(tiff.get(raw, BLACK_LEVEL).ok()??))
        // The sensor's, which the camera has taken off a small raw.
        .or_else(|| nikon::black(tiff, ifd0, bits).filter(|_| !small))
        .or_else(|| nikon::coolpix_black(tiff, ifd0, raw, w * h))
        .or_else(|| sony::private_black(tiff, ifd0))
        .or_else(|| olympus::black(tiff, ifd0))
        .or_else(|| pentax::black(tiff, ifd0))
        .or_else(|| samsung::black(tiff, ifd0))
        .or_else(|| kodak::black(tiff, ifd0))
        .map(|b| b.map(|v| (v + pedestal) * unit))
        // Sony's YCbCr keeps the sensor's black, given at 14 bits, as a luma pedestal at
        // the samples' depth (1024 at 15 bits, measured on 10 files): an offset in R, G and B.
        .map(|b| match ycc {
            true => b.map(|v| v * (bits as f32 - 14.0).exp2()),
            false => b,
        });
    let white = [raw, ifd0]
        .into_iter()
        .find_map(|ifd| Some(*tiff.get(ifd, SONY_WHITE_LEVEL).ok()??.first()? as f32))
        .or_else(|| Some(*tiff.get(raw, WHITE_LEVEL).ok()??.first()? as f32 + pedestal))
        .or(curve_top)
        .map(|v| v * unit)
        .filter(|_| !ycc) // the sensor's, not that of YCbCr developed from it
        .map_or(White::Bits(bits), White::Stated);
    // Nikon's older Coolpix (the E5400, E5700, E8400 and E8800) store the even rows, then the odd.
    // shortcut: keyed on the name, as all four do; read it from the samples if another differs.
    let model = text(tiff, ifd0, MODEL)?;
    let data = match make.starts_with("NIKON") && model.starts_with('E') {
        true => nikon::interleaved(&data, w, h),
        false => data,
    };
    let stated = cfa_of(tiff, raw).or_else(|| exif_cfa(tiff, ifd0));
    // Samsung's NX300, NX2000, NX3000 and mini and Nikon's Coolpix P6000 state another
    // sensor's filter.
    let doubtful = make.eq_ignore_ascii_case("samsung") || model.starts_with("COOLPIX");
    let image = Image {
        width: w,
        height: h,
        data,
        cfa: stated.filter(|_| !doubtful).map(Cfa::bayer),
        hint: leaf::filter(tiff, ifd0).or(stated),
        area,
        crop,
        black,
        white,
    };
    match complementary {
        Some((pattern, across)) => cmyg::developed(image, pattern, across).ok_or_else(|| {
            Error::Unsupported(format!(
                "{make} RAW with this four-colour filter is not supported yet"
            ))
        }),
        None => Ok(image),
    }
    .map(|image| (image, partial))
}

/// One value repeated, or four, as black levels per filter position.
fn four(v: Vec<f64>) -> Option<[f32; 4]> {
    match v[..] {
        [a] => Some([a as f32; 4]),
        [a, b, c, d, ..] => Some([a, b, c, d].map(|x| x as f32)),
        _ => None,
    }
}

/// A directory's strips, joined.
pub(crate) fn strips<'a>(tiff: &Tiff<'a>, ifd: &Ifd) -> Result<std::borrow::Cow<'a, [u8]>> {
    // Tiles as wide as the image are strips by another name (Leaf's MOS, Sinar's STI).
    let tiled = !ifd.has(STRIP_OFFSETS)
        && tiff.uint_or(ifd, TILE_WIDTH, 0)? == tiff.uint_or(ifd, IMAGE_WIDTH, 1)?;
    let (offsets, counts) = if tiled {
        (TILE_OFFSETS, TILE_BYTE_COUNTS)
    } else {
        (STRIP_OFFSETS, STRIP_BYTE_COUNTS)
    };
    let (offsets, counts) = (tiff.need(ifd, offsets)?, tiff.need(ifd, counts)?);
    let piece = |o: f64, c: f64| {
        let (o, c) = (o as usize, c as usize);
        o.checked_add(c)
            .and_then(|end| tiff.bytes.get(o..end.min(tiff.bytes.len())))
            .ok_or("RAW strip lies outside the file")
    };
    if let ([o], [c]) = (&offsets[..], &counts[..]) {
        return Ok(std::borrow::Cow::Borrowed(piece(*o, *c)?));
    }
    let mut out = Vec::new();
    for (&o, &c) in offsets.iter().zip(&counts) {
        out.extend_from_slice(piece(o, c)?);
    }
    Ok(std::borrow::Cow::Owned(out))
}

/// The 2x2 filter a directory states, when it is a Bayer filter.
fn cfa_of(tiff: &Tiff, ifd: &Ifd) -> Option<[u8; 4]> {
    if tiff.get(ifd, CFA_REPEAT_PATTERN_DIM).ok()?? != [2.0, 2.0] {
        return None;
    }
    bayer(tiff.bytes_of(ifd, CFA_PATTERN).ok()??.try_into().ok()?)
}

/// The EXIF CFAPattern: horizontal and vertical repeat, then the filter colours.
fn exif_cfa(tiff: &Tiff, ifd0: &Ifd) -> Option<[u8; 4]> {
    let exif = tiff.ifd(tiff.uint(ifd0, EXIF_IFD).ok()? as usize).ok()?;
    let b = tiff.bytes_of(&exif, EXIF_CFA_PATTERN).ok()??;
    // The repeat is two shorts in either byte order; a 2x2 pattern reads 2 both ways round.
    if b.len() == 8 && (b[..4] == [0, 2, 0, 2] || b[..4] == [2, 0, 2, 0]) {
        bayer(b[4..8].try_into().ok()?)
    } else {
        None
    }
}

fn bayer(cfa: [u8; 4]) -> Option<[u8; 4]> {
    let mut sorted = cfa;
    sorted.sort_unstable();
    (sorted == [0, 1, 1, 2] && (cfa[0] == cfa[3] || cfa[1] == cfa[2])).then_some(cfa)
}

/// A filter written as letters, "RGGB" and the like, as colour indices.
pub(crate) fn filter_letters(letters: &[u8]) -> Option<[u8; 4]> {
    let colour = |c: &u8| match c {
        b'R' => Some(0),
        b'G' => Some(1),
        b'B' => Some(2),
        _ => None,
    };
    let v: Option<Vec<u8>> = letters.get(..4)?.iter().map(colour).collect();
    v?.try_into().ok()
}

/// Every embedded JPEG: thumbnails by JPEGInterchangeFormat, and strips that are JPEG.
fn previews<'a>(tiff: &Tiff<'a>, ifds: &[Ifd]) -> Vec<&'a [u8]> {
    let mut out = placed_jpegs(tiff, ifds);
    out.retain(|b| b.starts_with(&[0xFF, 0xD8]));
    out
}

/// What the directories say are JPEGs, which their bytes may belie.
pub(crate) fn placed_jpegs<'a>(tiff: &Tiff<'a>, ifds: &[Ifd]) -> Vec<&'a [u8]> {
    let mut out = Vec::new();
    for ifd in ifds {
        if let (Ok(Some(at)), Ok(Some(len))) =
            (tiff.get(ifd, JPEG_OFFSET), tiff.get(ifd, JPEG_LENGTH))
            && let (Some(&at), Some(&len)) = (at.first(), len.first())
            && let Some(b) = tiff
                .bytes
                .get(at as usize..(at as usize).saturating_add(len as usize))
        {
            out.push(b);
        }
        // Panasonic keeps a full JPEG (with its own EXIF) in IFD0's tag 0x2e.
        if let Ok(Some(b)) = tiff.bytes_of(ifd, PANA_JPEG) {
            out.push(b);
        }
        let jpeg_strip = matches!(
            tiff.uint_or(ifd, COMPRESSION, 0),
            Ok(OLD_JPEG | LOSSLESS_JPEG)
        ) && tiff.uint_or(ifd, BITS_PER_SAMPLE, 8).is_ok_and(|b| b == 8);
        if jpeg_strip && let Ok(std::borrow::Cow::Borrowed(b)) = strips(tiff, ifd) {
            out.push(b);
        }
    }
    out
}
