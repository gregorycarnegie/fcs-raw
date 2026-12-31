//! What a file holds, told without decoding its picture: [`inspect`] and [`inspect_from`].

use crate::camera::canon::{cr3, crw};
use crate::camera::{self, arri, fuji, headerless, light, minolta, nikon, olympus, phaseone};
use crate::camera::{samsung, sigma};
use crate::codecs::bzip2;
use crate::dng::{self, NEW_SUBFILE_TYPE};
use crate::tiff::tags::*;
use crate::tiff::{Ifd, Tiff};
use crate::{Error, MAX_PIXELS, Result, Rgb8, Shot, jpeg_file, raster, rendered};
use jpeg_file::be32;
use std::io::{Read, Seek, SeekFrom};

/// The largest file [`inspect_from`] takes: past four gigabytes a TIFF cannot place anything.
pub const MAX_FILE: u64 = 1 << 32;

/// The most of one tag's value, or of one header, [`inspect_from`] reads.
const MAX_VALUE: usize = 16 << 20;

/// The most of a maker note, which may hold the raw image itself (Phase One's), and of each value
/// in one, which may be counted from another place than this takes it to be.
const MAX_NOTE: usize = 1 << 20;
const MAX_NOTE_VALUE: usize = 1 << 16;

/// What is read at once where there is no telling how much is needed. Little in tests, whose
/// small files would otherwise be read whole by the first of these.
const BLOCK: usize = if cfg!(test) { 128 } else { 4096 };

/// The most entries a directory [`inspect_from`] follows may have.
const MAX_ENTRIES: usize = 1024;

/// The most directories [`inspect_from`] follows.
const MAX_DIRECTORIES: usize = 256;

pub(crate) const GPS_IFD: u16 = 0x8825;
pub(crate) const INTEROP_IFD: u16 = 0xA005;
const COLOR_SPACE: u16 = 0xA001;

/// The container a file is, by its first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Format {
    /// Adobe's Digital Negative.
    Dng,
    /// A camera maker's own format built on TIFF: NEF, CR2, ARW, RW2, ORF, PEF, SRW and more. Or a
    /// TIFF that is a finished picture: its [`Inspection::source`] is [`Source::Rendered`].
    Tiff,
    /// Fujifilm RAF.
    Raf,
    /// Phase One and Leaf IIQ.
    Iiq,
    /// ARRIRAW.
    Ari,
    /// Minolta MRW.
    Mrw,
    /// Canon CRW.
    Crw,
    /// Sigma X3F.
    X3f,
    /// Canon CR3.
    Cr3,
    /// Light LRI.
    Lri,
    /// A JPEG, which may be a Raspberry Pi's with the sensor's samples after it.
    Jpeg,
    /// Casio CAM.
    Cam,
    /// None of these: perhaps nothing but samples.
    Headerless,
    /// PNG.
    Png,
    /// JPEG XL.
    Jxl,
}

impl Format {
    pub(crate) fn of(bytes: &[u8]) -> Self {
        type Test = (fn(&[u8]) -> bool, Format);
        let tests: [Test; 13] = [
            (dng::is_dng, Self::Dng),
            (fuji::is_raf, Self::Raf),
            (phaseone::is_iiq, Self::Iiq),
            (arri::is_ari, Self::Ari),
            (minolta::is_mrw, Self::Mrw),
            (crw::is_crw, Self::Crw),
            (sigma::is_x3f, Self::X3f),
            (cr3::is_cr3, Self::Cr3),
            (light::is_lri, Self::Lri),
            (rendered::is_jpeg, Self::Jpeg),
            (rendered::is_cam, Self::Cam),
            (raster::is_png, Self::Png),
            (raster::is_jxl, Self::Jxl),
        ];
        let found = tests.iter().find(|(is, _)| is(bytes)).map(|t| t.1);
        found.unwrap_or(match Tiff::new(bytes) {
            Some(_) => Self::Tiff,
            None => Self::Headerless,
        })
    }
}

/// What an image's samples are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Source {
    /// The sensor's, one colour a pixel under its filter.
    Mosaic,
    /// The sensor's, without a colour filter.
    Monochrome,
    /// Red, green and blue a pixel, not yet developed: a linear DNG, a small raw or a Foveon's.
    LinearRaw,
    /// A finished picture that is the whole file, such as a JPEG.
    Rendered,
    /// The finished JPEG inside a RAW file whose sensor data is not read (Nikon's High
    /// Efficiency).
    EmbeddedJpeg,
}

impl Source {
    /// Whether these are the sensor's samples rather than a finished picture.
    pub fn is_sensor(self) -> bool {
        !matches!(self, Self::Rendered | Self::EmbeddedJpeg)
    }
}

/// Something wrong in a file that did not stop [`inspect`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Warning {
    /// Metadata that is there but breaks its own format; a tag that is only missing is `None`.
    Malformed(String),
    /// The image is written in a way this crate does not read.
    Unsupported(String),
    /// The image's data is cut short or corrupt.
    Damaged(String),
}

/// How an embedded picture is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Encoding {
    /// A whole JPEG file.
    Jpeg,
    /// 8-bit red, green and blue, uncompressed.
    Rgb8,
}

/// The colours an embedded picture says it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PreviewColor {
    /// sRGB, by its EXIF.
    Srgb,
    /// Adobe RGB (1998), by its EXIF.
    AdobeRgb,
    /// Those of the ICC profile inside it.
    Icc,
    /// It does not say: most are sRGB.
    Unknown,
}

/// A picture stored beside the raw image.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Preview {
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// How it is stored.
    pub encoding: Encoding,
    /// Its own EXIF orientation, where it has one. Without, it is most often turned as the raw
    /// is: [`Inspection::orientation`].
    pub orientation: Option<u16>,
    /// The colours it is in.
    pub color: PreviewColor,
    /// Where its bytes are, in turn: offsets and lengths.
    pieces: Vec<(usize, usize)>,
}

impl Preview {
    /// The bytes it takes in the file.
    pub fn len(&self) -> usize {
        self.pieces.iter().map(|p| p.1).sum()
    }

    /// Whether it takes none, which one [`inspect`] lists never does.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Its bytes from the file it was found in: a JPEG file, or `width * height * 3` samples.
    pub fn extract(&self, file: &[u8]) -> Result<Vec<u8>> {
        self.extract_from(std::io::Cursor::new(file))
    }

    /// [`Preview::extract`], reading only those bytes. A file compressed with bzip2 is read
    /// and decompressed whole.
    pub fn extract_from<R: Read + Seek>(&self, reader: R) -> Result<Vec<u8>> {
        let mut file = Sparse::new(reader)?;
        file.fill(0, 4)?;
        if bzip2::is_bzip2(&file.bytes) {
            file.fill(0, file.bytes.len())?;
            file.bytes = crate::unzipped(&file.bytes, MAX_PIXELS)?;
            file.loaded = vec![(0, file.bytes.len())];
        }
        let mut out = Vec::with_capacity(self.len().min(file.bytes.len()));
        for &(at, len) in &self.pieces {
            file.fill(at, len)?;
            let piece = file.bytes.get(at..at.saturating_add(len));
            out.extend(piece.ok_or("preview runs past the end of the file")?);
        }
        // Minolta's cameras overwrite the first byte.
        if self.encoding == Encoding::Jpeg
            && let Some(first) = out.first_mut()
        {
            *first = 0xFF;
        }
        Ok(out)
    }
}

/// What a file holds: [`inspect`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Inspection {
    /// The container.
    pub format: Format,
    /// Whether the file is compressed with bzip2 around that.
    pub bzip2: bool,
    /// Width and height as [`crate::decode`] would store them, before any crop or turn; `None`
    /// when the file does not get as far as saying.
    pub size: Option<(usize, usize)>,
    /// What [`crate::decode`] would give; `None` when the image cannot be found.
    pub source: Option<Source>,
    /// EXIF orientation, 1 to 8, of the raw image.
    pub orientation: u16,
    /// How the photo was taken, each part `None` where the file does not say.
    pub shot: Shot,
    /// The pictures stored beside the raw one, largest first.
    pub previews: Vec<Preview>,
    /// What is wrong with the file.
    pub warnings: Vec<Warning>,
}

/// What `bytes` holds, without decoding its picture. An error is for a file that is not a
/// photo's at all; one whose metadata or image is damaged comes back with
/// [`Inspection::warnings`] and what could be read.
///
/// Two kinds of file cost more. One compressed with bzip2 is decompressed first. One that is
/// nothing but samples ([`Format::Headerless`]) is decoded, as its size is worked out from them.
pub fn inspect(bytes: &[u8]) -> Result<Inspection> {
    if bzip2::is_bzip2(bytes) {
        let inner = crate::unzipped(bytes, MAX_PIXELS)?;
        return Ok(Inspection {
            bzip2: true,
            ..inspect(&inner)?
        });
    }
    let format = Format::of(bytes);
    let mut warnings = Vec::new();
    let (size, source, orientation) = image(bytes, format, &mut warnings)?;
    if let Some((tiff, ifds)) = main_tiff(bytes, format) {
        check(&tiff, &ifds, &mut warnings);
    }
    let mut previews: Vec<Preview> = Vec::new();
    for jpeg in jpegs(bytes, format) {
        // One tag may place the picture another does.
        let found = jpeg_preview(bytes, jpeg);
        previews.extend(found.filter(|p| !previews.iter().any(|q| q.pieces[0].0 == p.pieces[0].0)));
    }
    if let Some((tiff, ifds)) = main_tiff(bytes, format) {
        previews.extend(ifds.iter().filter_map(|ifd| rgb_preview(&tiff, ifd)));
    }
    previews.sort_by_key(|p| std::cmp::Reverse(p.width * p.height));
    Ok(Inspection {
        format,
        bzip2: false,
        size,
        source,
        orientation,
        shot: Shot::of(bytes),
        previews,
        warnings,
    })
}

/// [`inspect`], reading only the parts of a file that say what it holds. The rest is never
/// read, but takes its length in address space.
///
/// Read whole all the same: files compressed with bzip2, those that are nothing but samples,
/// Casio's CAM and Light's LRI, PNG and JPEG XL, and a Raspberry Pi's JPEG, whose samples have to be searched for.
pub fn inspect_from<R: Read + Seek>(reader: R) -> Result<Inspection> {
    inspect(&load(reader)?.bytes)
}

/// The file with only those parts of it read.
pub(crate) fn load<R: Read + Seek>(reader: R) -> Result<Sparse<R>> {
    let mut file = Sparse::new(reader)?;
    file.fill(0, BLOCK)?;
    let format = Format::of(&file.bytes);
    match format {
        // What bzip2 compressed is of no format either.
        Format::Lri | Format::Cam | Format::Headerless | Format::Png | Format::Jxl => {
            file.fill(0, file.bytes.len())?;
        }
        Format::Ari => {}
        Format::Dng | Format::Tiff => file.tiff(0)?,
        Format::Iiq => {
            file.tiff(0)?;
            if let Some(&(at, len)) = phaseone::header_parts(&file.bytes).first() {
                file.fill(at, len)?;
            }
            for (at, len) in phaseone::header_parts(&file.bytes) {
                file.fill(at, len.min(1 << 16))?;
            }
        }
        Format::Raf => file.raf()?,
        Format::Mrw => {
            let end = be32(&file.bytes, 4).unwrap_or(0).saturating_add(8);
            file.fill(0, end.min(MAX_VALUE))?;
        }
        Format::Crw => {
            let start = u32::from_le_bytes([2, 3, 4, 5].map(|i| file.byte(i))) as usize;
            file.crw(start, file.bytes.len().saturating_sub(start), 0)?;
        }
        Format::X3f => file.x3f()?,
        Format::Cr3 => file.cr3()?,
        Format::Jpeg => {
            file.jpeg(0, usize::MAX)?;
            let shot = Shot::of(&file.bytes);
            if shot.make.is_some_and(|m| m.contains("aspberry")) {
                file.fill(0, file.bytes.len())?;
            }
        }
    }
    let placed: Vec<usize> = jpegs(&file.bytes, format)
        .into_iter()
        .map(|jpeg| offset(&file.bytes, jpeg))
        .collect();
    for at in placed {
        file.jpeg(at, JPEG_HEAD)?;
    }
    Ok(file)
}

/// Where `part` of `bytes` starts in it.
fn offset(bytes: &[u8], part: &[u8]) -> usize {
    (part.as_ptr() as usize).saturating_sub(bytes.as_ptr() as usize)
}

/// The size, kind and orientation of the image decoding would give.
type Main = (Option<(usize, usize)>, Option<Source>, u16);

fn image(bytes: &[u8], format: Format, warnings: &mut Vec<Warning>) -> Result<Main> {
    let whole = |raw: crate::Raw| {
        (
            Some((raw.width, raw.height)),
            Some(raw.source),
            raw.orientation,
        )
    };
    // The samples alone tell these.
    if format == Format::Headerless {
        return headerless::decode_within(bytes, MAX_PIXELS).map(whole);
    }
    if let Some(size) = headerless::broadcom_size(bytes).filter(|_| format == Format::Jpeg) {
        return Ok((Some(size), Some(Source::Mosaic), 1));
    }
    let orientation = orientation(bytes, format);
    // Every decoder checks the size its file claims against the limit before it reads a sample,
    // so a limit of none has it say that size and stop.
    let refused = crate::decode_image(bytes, format, 0);
    let size = match refused {
        Ok(raw) => Some((raw.width, raw.height)),
        Err(Error::TooLarge(message)) => size_in(&message),
        Err(Error::Unsupported(message)) => {
            warnings.push(Warning::Unsupported(message));
            None
        }
        Err(Error::Unrecognized(message)) => return Err(Error::Unrecognized(message)),
        Err(e) => {
            warnings.push(Warning::Damaged(e.to_string()));
            None
        }
    };
    let source = size.map(|_| source(bytes, format));
    Ok((size, source, orientation))
}

/// The size a refusal of it names: see [`Error::size`].
fn size_in(message: &str) -> Option<(usize, usize)> {
    message.split_whitespace().find_map(|word| {
        let (w, h) = word.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    })
}

fn source(bytes: &[u8], format: Format) -> Source {
    if format == Format::Raf && fuji::is_linear(bytes)
        || format == Format::Crw && crw::is_linear(bytes)
    {
        return Source::LinearRaw;
    }
    if format == Format::Tiff && raster::is_finished_tiff(bytes) {
        return Source::Rendered;
    }
    let found = main_tiff(bytes, format).and_then(|(tiff, ifds)| match format {
        Format::Dng => {
            let raw = dng::main_image(&tiff, ifds.first()?).ok()??;
            let cfa = tiff.uint(&raw, PHOTOMETRIC).ok()? == CFA;
            let one = tiff.uint_or(&raw, SAMPLES_PER_PIXEL, 1).ok()? == 1;
            // A staggered filter's samples are turned, and come out in full colour.
            let staggered = tiff.uint_or(&raw, dng::CFA_LAYOUT, 1).ok()? == 2;
            Some(match (cfa && !staggered, one && !staggered) {
                (true, _) => Source::Mosaic,
                (_, true) => Source::Monochrome,
                _ => Source::LinearRaw,
            })
        }
        Format::Tiff if nikon::high_efficiency_size(&tiff, &ifds).is_some() => {
            Some(Source::EmbeddedJpeg)
        }
        Format::Tiff if camera::is_linear(&tiff, &ifds) => Some(Source::LinearRaw),
        _ => None,
    });
    found.unwrap_or(match format {
        Format::Jpeg | Format::Cam | Format::Png | Format::Jxl => Source::Rendered,
        Format::X3f => Source::LinearRaw,
        _ => Source::Mosaic,
    })
}

fn orientation(bytes: &[u8], format: Format) -> u16 {
    let first = |tiff: Tiff| {
        let ifd = tiff.ifd(tiff.first_ifd).ok()?;
        tiff.uint_or(&ifd, ORIENTATION, 1).ok()
    };
    let found = match format {
        Format::Tiff => main_tiff(bytes, format)
            .and_then(|(tiff, ifds)| camera::orientation(&tiff, ifds.first()?, &ifds).ok()),
        Format::Dng => Tiff::new(bytes).and_then(first),
        Format::Raf => fuji::exif(bytes).and_then(first),
        Format::Jpeg => Tiff::of_jpeg(bytes).and_then(first),
        Format::Png => raster::exif(bytes).and_then(first),
        Format::Mrw => minolta::exif(bytes).and_then(first),
        Format::Cr3 => cr3::metadata(bytes, b"CMT1").and_then(first),
        Format::Crw => crw::orientation(bytes),
        Format::Iiq => phaseone::orientation(bytes),
        _ => None,
    };
    found.filter(|o| (1..=8).contains(o)).unwrap_or(1) as u16
}

/// The TIFF that is the file, and its directories.
pub(crate) fn main_tiff(bytes: &[u8], format: Format) -> Option<(Tiff<'_>, Vec<Ifd>)> {
    if !matches!(format, Format::Dng | Format::Tiff | Format::Iiq) {
        return None;
    }
    let tiff = Tiff::new(bytes)?;
    let ifds = camera::with_subs(&tiff, &camera::chain(&tiff).ok()?).ok()?;
    Some((tiff, ifds))
}

/// Warns of values the directories place outside the file or of no type TIFF has, and of image
/// data that runs past the file's end.
fn check(tiff: &Tiff, ifds: &[Ifd], warnings: &mut Vec<Warning>) {
    let exif = ifds.first().and_then(|ifd0| {
        let at = tiff.uint(ifd0, EXIF_IFD).ok()?;
        let exif = tiff.ifd(at as usize);
        if exif.is_err() {
            warnings.push(Warning::Malformed(
                "the EXIF directory lies outside the file".into(),
            ));
        }
        exif.ok()
    });
    for ifd in ifds.iter().chain(&exif) {
        if ifd.entries().len() > MAX_ENTRIES {
            warnings.push(Warning::Malformed(
                "a directory has more entries than any camera writes".into(),
            ));
            continue;
        }
        for e in ifd.entries() {
            let held = e.size().is_some_and(|size| {
                let end = tiff
                    .start(*e, size)
                    .ok()
                    .and_then(|at| at.checked_add(size));
                end.is_some_and(|end| end <= tiff.bytes.len())
            });
            if !held {
                warnings.push(Warning::Malformed(format!(
                    "tag {} has an unknown type or lies outside the file",
                    e.tag
                )));
            }
        }
        for (at, len) in [
            (STRIP_OFFSETS, STRIP_BYTE_COUNTS),
            (TILE_OFFSETS, TILE_BYTE_COUNTS),
        ] {
            let list = |tag| tiff.get(ifd, tag).ok().flatten().unwrap_or_default();
            let mut pieces = list(at).into_iter().zip(list(len));
            if pieces.any(|(at, len)| at + len > tiff.bytes.len() as f64) {
                let what = match tiff.uint_or(ifd, NEW_SUBFILE_TYPE, 0) {
                    Ok(1) => "a preview",
                    _ => "an image",
                };
                warnings.push(Warning::Damaged(format!(
                    "the data of {what} runs past the end of the file"
                )));
            }
        }
    }
}

/// Where the file's JPEGs are, whether or not they are.
fn jpegs(bytes: &[u8], format: Format) -> Vec<&[u8]> {
    if let Some((tiff, ifds)) = main_tiff(bytes, format) {
        let mut out = camera::placed_jpegs(&tiff, &ifds);
        let Some(ifd0) = ifds.first() else {
            return out;
        };
        out.extend(nikon::preview(&tiff, ifd0));
        out.extend(olympus::preview(&tiff, ifd0));
        out.extend(samsung::preview(&tiff, ifd0));
        return out;
    }
    match format {
        Format::Raf => fuji::preview(bytes).into_iter().collect(),
        Format::Cr3 => cr3::jpegs(bytes),
        Format::Crw => crw::preview(bytes).into_iter().collect(),
        Format::Mrw => minolta::stored_preview(bytes).into_iter().collect(),
        Format::X3f => sigma::jpegs(bytes),
        _ => Vec::new(),
    }
}

/// The part of a preview that is searched for its size.
const JPEG_HEAD: usize = 1 << 20;

fn jpeg_preview(bytes: &[u8], jpeg: &[u8]) -> Option<Preview> {
    if jpeg.get(1..3)? != [0xD8, 0xFF] {
        return None;
    }
    // The header with Minolta's first byte put back.
    let segments_end = jpeg.len().min(JPEG_HEAD);
    let head = [&[0xFF], &jpeg[1..segments_end]].concat();
    let (width, height) = jpeg_file::size(&head).filter(|_| jpeg_file::is_picture(&head))?;
    let tiff = Tiff::of_jpeg(&head);
    let ifd0 = tiff.as_ref().and_then(|t| t.ifd(t.first_ifd).ok());
    let own = tiff.as_ref().zip(ifd0.as_ref());
    let orientation = own.and_then(|(t, ifd)| t.uint(ifd, ORIENTATION).ok());
    let color = own.and_then(|(t, ifd)| {
        let exif = t.ifd(t.uint(ifd, EXIF_IFD).ok()? as usize).ok()?;
        match t.uint(&exif, COLOR_SPACE).ok()? {
            1 => Some(PreviewColor::Srgb),
            // DCF's way to say Adobe RGB: uncalibrated, and "R03" in the interoperability tags.
            _ => {
                let interop = t.ifd(t.uint(&exif, INTEROP_IFD).ok()? as usize).ok()?;
                (camera::text(t, &interop, 1).ok()? == "R03").then_some(PreviewColor::AdobeRgb)
            }
        }
    });
    Some(Preview {
        width,
        height,
        encoding: Encoding::Jpeg,
        orientation: orientation
            .filter(|o| (1..=8).contains(o))
            .map(|o| o as u16),
        color: match jpeg_file::icc(&head) {
            Some(_) => PreviewColor::Icc,
            None => color.unwrap_or(PreviewColor::Unknown),
        },
        pieces: vec![(offset(bytes, jpeg), jpeg.len())],
    })
}

fn rgb_preview(tiff: &Tiff, ifd: &Ifd) -> Option<Preview> {
    let (width, height) = camera::thumbnail_size(tiff, ifd)?;
    let list = |tag| tiff.get(ifd, tag).ok()?;
    let mut left = width * height * 3;
    let mut pieces = Vec::new();
    for (at, len) in list(STRIP_OFFSETS)?
        .into_iter()
        .zip(list(STRIP_BYTE_COUNTS)?)
    {
        let len = (len as usize).min(left);
        left -= len;
        pieces.push((at as usize, len));
    }
    let end = |p: &(usize, usize)| p.0.saturating_add(p.1);
    let fits = left == 0 && pieces.iter().all(|p| end(p) <= tiff.bytes.len());
    fits.then_some(Preview {
        width,
        height,
        encoding: Encoding::Rgb8,
        orientation: None,
        color: PreviewColor::Unknown,
        pieces,
    })
}

impl Preview {
    /// The picture itself from the file it was found in, upright by `orientation`: its own, or
    /// [`Inspection::orientation`] where it has none.
    pub fn picture(&self, file: &[u8], orientation: u16) -> Result<Rgb8> {
        self.picture_from(std::io::Cursor::new(file), orientation)
    }

    /// [`Preview::picture`], reading only its bytes, as [`Preview::extract_from`] does.
    pub fn picture_from<R: Read + Seek>(&self, reader: R, orientation: u16) -> Result<Rgb8> {
        let bytes = self.extract_from(reader)?;
        let pixels = match self.encoding {
            Encoding::Jpeg => {
                return Ok(rendered::picture(&bytes, MAX_PIXELS)?.upright(orientation));
            }
            Encoding::Rgb8 => bytes,
        };
        let (width, height) = (self.width, self.height);
        Ok(Rgb8 {
            width,
            height,
            pixels,
        }
        .upright(orientation))
    }
}

/// A file whose bytes are zeros until [`Sparse::fill`] reads them, so that the parsers of
/// whole files work on it unchanged.
pub(crate) struct Sparse<R> {
    reader: R,
    pub bytes: Vec<u8>,
    loaded: Vec<(usize, usize)>,
}

impl<R: Read + Seek> Sparse<R> {
    fn new(mut reader: R) -> Result<Self> {
        let len = reader.seek(SeekFrom::End(0)).map_err(io)?;
        if len > MAX_FILE {
            return Err(Error::TooLarge(format!(
                "a file of {len} bytes is too large"
            )));
        }
        let len = usize::try_from(len).map_err(|_| Error::TooLarge("file is too large".into()))?;
        // Zeroed by the system as each page is first touched, so what is not read costs nothing.
        Ok(Self {
            reader,
            bytes: vec![0; len],
            loaded: Vec::new(),
        })
    }

    /// Whether `len` bytes at `at` were read, by one part or by several in turn.
    pub fn has(&self, at: usize, len: usize) -> bool {
        let (mut at, end) = (at, at.saturating_add(len));
        while at < end {
            match self.loaded.iter().find(|&&(a, b)| a <= at && at < b) {
                Some(&(_, to)) => at = to,
                None => return false,
            }
        }
        true
    }

    fn byte(&self, at: usize) -> u8 {
        self.bytes.get(at).copied().unwrap_or(0)
    }

    /// Reads `len` bytes at `at`, or those of them the file has.
    fn fill(&mut self, at: usize, len: usize) -> Result<()> {
        let end = at.saturating_add(len).min(self.bytes.len());
        let mut at = at;
        // What is read already need not be again, where it covers the start.
        while let Some(&(_, to)) = self.loaded.iter().find(|&&(a, b)| a <= at && at < b) {
            at = to;
        }
        if at >= end {
            return Ok(());
        }
        self.reader.seek(SeekFrom::Start(at as u64)).map_err(io)?;
        self.reader
            .read_exact(&mut self.bytes[at..end])
            .map_err(io)?;
        self.loaded.push((at, end));
        Ok(())
    }

    /// The directories of the TIFF at `base`, and every value they hold.
    fn tiff(&mut self, base: usize) -> Result<()> {
        self.fill(base, BLOCK)?;
        let Some(first) = Tiff::new(self.bytes.get(base..).unwrap_or_default()) else {
            return Ok(());
        };
        let little = first.little;
        let mut todo = vec![first.first_ifd];
        let mut seen = Vec::new();
        let mut notes = Vec::new();
        while let Some(at) = todo.pop() {
            if seen.contains(&at) || seen.len() >= MAX_DIRECTORIES {
                continue;
            }
            seen.push(at);
            let place = base.saturating_add(at);
            self.fill(place, 2)?;
            let view = |bytes: &[u8]| {
                let tiff = Tiff {
                    bytes: bytes.get(base..)?,
                    little,
                    first_ifd: at,
                    shift: 0,
                };
                Some((
                    usize::from(tiff.u16_at(at)?),
                    tiff.ifd(at).ok(),
                    tiff.next_ifd(at),
                ))
            };
            // More entries than any camera writes: not a directory, whatever placed it.
            let Some((n, ..)) = view(&self.bytes).filter(|(n, ..)| *n <= MAX_ENTRIES) else {
                continue;
            };
            self.fill(place, 2 + n * 12 + 4)?;
            let Some((_, Some(ifd), next)) = view(&self.bytes) else {
                continue;
            };
            // A maker note this takes for a directory may be anything.
            if notes.contains(&at) && ifd.entries().iter().any(|e| e.size().is_none()) {
                continue;
            }
            let noted = notes.contains(&at);
            // What follows a maker note's directory is rarely where it says.
            todo.extend(next.filter(|_| !noted));
            for e in ifd.entries() {
                let word = Tiff {
                    bytes: &self.bytes[base..],
                    little,
                    first_ifd: 0,
                    shift: 0,
                };
                let Some(size) = e.size() else { continue };
                let Ok(start) = word.start(*e, size) else {
                    continue;
                };
                let start = base.saturating_add(start);
                // One that leaves the file is malformed, and says nothing of where to read.
                if start.saturating_add(size) > self.bytes.len() {
                    continue;
                }
                // Not a whole JPEG held as a value: its header is read with the others'.
                let held = match e.tag {
                    camera::PANA_JPEG => 16,
                    MAKER_NOTE => size.min(MAX_NOTE),
                    _ if noted => size.min(MAX_NOTE_VALUE),
                    _ => size.min(MAX_VALUE),
                };
                self.fill(start, held)?;
                // The EOS-1D and 1Ds place their raw image, a lossless JPEG, in the note.
                if e.tag == camera::CANON_RAW_DATA && noted {
                    let place = Tiff {
                        bytes: &self.bytes[base..],
                        little,
                        first_ifd: 0,
                        shift: 0,
                    };
                    let raw = place.uint(&ifd, e.tag).unwrap_or(0) as usize;
                    self.jpeg(base.saturating_add(raw), JPEG_HEAD)?;
                }
                if noted
                    || !matches!(
                        e.tag,
                        SUB_IFDS
                            | EXIF_IFD
                            | GPS_IFD
                            | INTEROP_IFD
                            | KDC_IFD
                            | fuji::RAF_DIRECTORY
                            | MAKER_NOTE
                            | STRIP_OFFSETS
                            | TILE_OFFSETS
                    )
                {
                    continue;
                }
                if e.tag == MAKER_NOTE {
                    let note = self.maker_note(base, start, size)?;
                    notes.extend(note);
                    todo.extend(note);
                    continue;
                }
                let one = Tiff {
                    bytes: &self.bytes[base..],
                    little,
                    first_ifd: 0,
                    shift: 0,
                };
                let places = one.get(&ifd, e.tag).ok().flatten().unwrap_or_default();
                let places = places.into_iter().take(8).map(|v| v as usize);
                if matches!(e.tag, STRIP_OFFSETS | TILE_OFFSETS) {
                    // Enough to tell what coding it is in.
                    for at in places {
                        self.fill(base.saturating_add(at), 16)?;
                    }
                } else {
                    todo.extend(places);
                }
            }
        }
        Ok(())
    }

    /// What a maker note at `start` places: its directory when that counts from the TIFF's
    /// start; that of a TIFF of its own is read here.
    fn maker_note(&mut self, base: usize, start: usize, size: usize) -> Result<Option<usize>> {
        // Olympus's and others' values often lie past the note's stated end.
        self.fill(start, size.min(MAX_NOTE).saturating_add(1 << 16))?;
        let note = self.bytes.get(start..).unwrap_or_default();
        if note.starts_with(b"Nikon\0") {
            return self.tiff(start + 10).map(|()| None);
        }
        let header = match note {
            n if n.starts_with(b"OLYMPUS\0") || n.starts_with(b"OM SYSTEM\0") => return Ok(None),
            n if n.starts_with(b"OLYMP\0") || n.starts_with(b"EPSON\0") => 8,
            n if n.starts_with(b"SONY") || n.starts_with(b"Panasonic\0") => 12,
            _ => 0,
        };
        Ok(Some(start - base + header))
    }

    /// The segments of the JPEG at `at`, up to its scan. Where they do not follow each other, its
    /// first `most` bytes: a decoder searches past what is between them.
    fn jpeg(&mut self, at: usize, most: usize) -> Result<()> {
        // Some files say one is where none is.
        self.fill(at, 4)?;
        if self.bytes.get(at.saturating_add(1)..at.saturating_add(3)) != Some(&[0xD8, 0xFF]) {
            return Ok(());
        }
        let mut next = at.saturating_add(2);
        for _ in 0..1024 {
            self.fill(next, 4)?;
            let Some(&[0xFF, marker @ (0xC0..=0xCF | 0xDA..=0xFE), hi, lo]) =
                self.bytes.get(next..next.saturating_add(4))
            else {
                break;
            };
            let len = usize::from(u16::from_be_bytes([hi, lo]));
            self.fill(next, 2 + len)?;
            if len < 2 {
                break;
            }
            if marker == jpeg_file::SOS {
                return Ok(());
            }
            next += 2 + len;
        }
        self.fill(at, most)
    }

    fn raf(&mut self) -> Result<()> {
        let word = |file: &Self, at| be32(&file.bytes, at).unwrap_or(0);
        let preview = word(self, 84);
        self.jpeg(preview, JPEG_HEAD)?;
        let (table, len) = (word(self, 92), word(self, 96));
        self.fill(table, len.min(MAX_VALUE))?;
        let raw = word(self, 100);
        self.tiff(raw)
    }

    /// The records of the heap at `start`, which are listed at its end, and of those inside it.
    fn crw(&mut self, start: usize, len: usize, depth: u32) -> Result<()> {
        let end = start.saturating_add(len);
        let le32 = |file: &Self, at: usize| {
            u32::from_le_bytes([0, 1, 2, 3].map(|i| file.byte(at.saturating_add(i)))) as usize
        };
        self.fill(end.saturating_sub(4), 4)?;
        let table = start.saturating_add(le32(self, end.saturating_sub(4)));
        self.fill(table, 2)?;
        let n = usize::from(u16::from_le_bytes(
            [0, 1].map(|i| self.byte(table.saturating_add(i))),
        ));
        let n = n.min(1024);
        self.fill(table, 2 + 10 * n)?;
        for i in 0..n {
            let at = table.saturating_add(2 + 10 * i);
            let tag = u16::from_le_bytes([self.byte(at), self.byte(at.saturating_add(1))]);
            if tag >> 14 != 0 {
                continue; // held in the record itself
            }
            let size = le32(self, at.saturating_add(2));
            let place = start.saturating_add(le32(self, at.saturating_add(6)));
            if matches!(tag >> 8 & 0x38, 0x28 | 0x30) && depth < 8 {
                self.crw(place, size, depth + 1)?;
            } else {
                self.fill(place, size.min(BLOCK))?;
            }
        }
        Ok(())
    }

    fn x3f(&mut self) -> Result<()> {
        let len = self.bytes.len();
        self.fill(len.saturating_sub(4), 4)?;
        let Some(tail) = self.bytes.last_chunk::<4>() else {
            return Ok(());
        };
        let dir = u32::from_le_bytes(*tail) as usize;
        self.fill(dir, len.saturating_sub(dir).min(MAX_VALUE))?;
        for (at, size, properties) in sigma::section_places(&self.bytes) {
            // The property list whole; of the images, their headers and any small tables.
            self.fill(
                at,
                if properties {
                    size.min(MAX_VALUE)
                } else {
                    size.min(8192)
                },
            )?;
        }
        Ok(())
    }

    fn cr3(&mut self) -> Result<()> {
        let mut at = 0usize;
        for _ in 0..1024 {
            self.fill(at, 64)?;
            let Some(head) = self.bytes.get(at..at.saturating_add(8)) else {
                break;
            };
            let kind = [head[4], head[5], head[6], head[7]];
            let size = match be32(&self.bytes, at).unwrap_or(0) {
                0 => break,
                1 => {
                    let long = be32(&self.bytes, at + 8).zip(be32(&self.bytes, at + 12));
                    long.map_or(0, |(hi, lo)| (hi << 32) | lo)
                }
                size => size,
            };
            let packet = &kind == b"uuid" && self.bytes[at + 8..].starts_with(&cr3::XMP_UUID);
            if packet || &kind == b"moov" {
                self.fill(at, size.min(MAX_VALUE))?;
            }
            if size < 8 {
                break;
            }
            at = at.saturating_add(size);
        }
        for (at, size, picture) in cr3::sample_places(&self.bytes) {
            // What is no picture is notes, and read whole.
            let size = if picture { BLOCK } else { size.min(MAX_VALUE) };
            self.fill(at, size)?;
        }
        Ok(())
    }
}

fn io(e: std::io::Error) -> Error {
    Error::Io(format!("file cannot be read: {e}"))
}

impl Rgb8 {
    /// The picture turned to be upright, by an EXIF `orientation`.
    pub fn upright(self, orientation: u16) -> Self {
        let (width, height, pixels) =
            crate::orient::upright(self.width, self.height, 3, self.pixels, orientation);
        Self {
            width,
            height,
            pixels,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::tests::high_efficiency_file;
    use crate::codecs::jpeg_strips::tests::jpeg;
    use googletest::prelude::*;
    use rstest::rstest;
    use std::io::Cursor;

    /// Counts what is read of a file, and remembers where.
    struct Counting {
        file: Cursor<Vec<u8>>,
        read: Vec<(u64, u64)>,
    }

    impl Read for Counting {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let at = self.file.position();
            let n = self.file.read(out)?;
            self.read.push((at, at + n as u64));
            Ok(n)
        }
    }

    impl Seek for Counting {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.file.seek(to)
        }
    }

    /// Every container's seed files say of themselves what decoding them gives, read whole or
    /// in parts.
    #[gtest]
    fn inspection_agrees_with_decoding() {
        for (name, bytes) in crate::seeds::all_seeds() {
            let raw = crate::decode(&bytes).unwrap();
            let told = inspect(&bytes).unwrap();
            expect_that!(told.size, some(eq((raw.width, raw.height))), "{name}");
            expect_that!(told.source, some(eq(raw.source)), "{name}");
            expect_that!(told.orientation, eq(raw.orientation), "{name}");
            expect_that!(&told.shot, eq(&raw.shot), "{name}");
            let read = inspect_from(Cursor::new(&bytes)).unwrap();
            expect_that!(&read, eq(&told), "{name}");
            for cut in (0..bytes.len()).step_by(bytes.len() / 64 + 1) {
                let whole = inspect(&bytes[..cut]);
                let parts = inspect_from(Cursor::new(&bytes[..cut]));
                expect_that!(whole.is_ok(), eq(parts.is_ok()), "{name} cut at {cut}");
            }
        }
    }

    /// A one-directory TIFF of a 12-bit mosaic of 64 x 48 pixels, its samples at the end.
    fn mosaic(extra: &[(u16, u16, u32, u32)]) -> Vec<u8> {
        use crate::camera::tests::directory;
        let entries = |at: u32| {
            let own = [
                (IMAGE_WIDTH, 4, 1, 64),
                (IMAGE_LENGTH, 4, 1, 48),
                (BITS_PER_SAMPLE, 3, 1, 16),
                (COMPRESSION, 3, 1, 1),
                (PHOTOMETRIC, 3, 1, CFA),
                (STRIP_OFFSETS, 4, 1, at),
                (ORIENTATION, 3, 1, 6),
                (STRIP_BYTE_COUNTS, 4, 1, 64 * 48 * 2),
            ];
            directory(&[&own[..], extra].concat())
        };
        let at = 8 + entries(0).len();
        let samples = (0..64 * 48u16).flat_map(|i| (i % 4000).to_le_bytes());
        let head = [b"II*\0\x08\0\0\0".to_vec(), entries(at as u32)].concat();
        head.into_iter().chain(samples).collect()
    }

    #[gtest]
    fn a_file_without_a_preview_lists_none() {
        let told = inspect(&mosaic(&[])).unwrap();
        expect_that!(told.previews, is_empty());
        expect_that!(told.warnings, is_empty());
        expect_that!((told.size, told.orientation), eq((Some((64, 48)), 6)));
    }

    #[gtest]
    fn cut_samples_leave_the_metadata_and_a_warning() {
        let whole = mosaic(&[]);
        let told = inspect(&whole[..whole.len() - 3000]).unwrap();
        expect_that!((told.size, told.orientation), eq((Some((64, 48)), 6)));
        expect_that!(told.warnings, elements_are![pat!(Warning::Damaged(_))]);
    }

    #[gtest]
    fn a_tag_that_is_malformed_is_not_one_that_is_missing() {
        let bad = mosaic(&[(0x0110, 2, 40, 0xFFFF_0000)]);
        let told = inspect(&bad).unwrap();
        expect_that!(told.shot.model, none());
        expect_that!(told.warnings, elements_are![pat!(Warning::Malformed(_))]);
        expect_that!(inspect(b"not a photo").is_err(), eq(true));
    }

    #[gtest]
    fn the_samples_are_not_read() {
        let mut file = mosaic(&[]);
        let samples = file.len() - 64 * 48 * 2;
        // Far enough in to be past the first block, which is read whole.
        file.splice(samples..samples, vec![0; 8192]);
        let at = (samples + 8192) as u32;
        let field = file
            .windows(4)
            .position(|w| w == (samples as u32).to_le_bytes());
        file[field.unwrap()..][..4].copy_from_slice(&at.to_le_bytes());
        let mut reader = Counting {
            file: Cursor::new(file),
            read: Vec::new(),
        };
        expect_that!(inspect_from(&mut reader).unwrap().size, some(eq((64, 48))));
        // Its first bytes tell its coding; the rest is not touched.
        let last = reader.read.iter().map(|r| r.1).max().unwrap();
        expect_that!(last, eq(u64::from(at) + 16));
    }

    #[rstest]
    #[case::full_size(jpeg(64, 32, true, 0, 7), Some(Source::EmbeddedJpeg), false)]
    #[case::a_thumbnail(jpeg(16, 8, true, 0, 7), None, true)]
    fn a_high_efficiency_nef_is_told_from_sensor_data(
        #[case] picture: Vec<u8>,
        #[case] source: Option<Source>,
        #[case] refused: bool,
    ) {
        let file = high_efficiency_file(&picture);
        let told = inspect(&file).unwrap();
        assert_that!(told.source, eq(source));
        let unsupported = told
            .warnings
            .iter()
            .any(|w| matches!(w, Warning::Unsupported(_)));
        assert_that!(unsupported, eq(refused));
        // The picture is there either way, and comes out as it was put in.
        assert_that!(told.previews[0].extract(&file).unwrap(), eq(&picture));
        if let Ok(raw) = crate::decode(&file) {
            assert_that!(raw.require_sensor().is_err(), eq(true));
        }
    }

    /// Decoders search past what is between a damaged JPEG's segments, so a reader has to as well.
    #[gtest]
    fn strays_between_a_jpegs_segments_are_the_same_through_a_reader() {
        let picture = jpeg(64, 32, true, 0, 7);
        let comment = jpeg_file::tests::segment(0xFE, &[1; 5000]);
        let strayed = [&picture[..2], &comment, b"stray", &picture[2..]].concat();
        for file in [strayed.clone(), high_efficiency_file(&strayed)] {
            let told = inspect(&file).unwrap();
            expect_that!(told.size, some(eq((64, 32))));
            expect_that!(inspect_from(Cursor::new(&file)), ok(eq(&told)));
        }
    }

    #[gtest]
    fn a_preview_is_told_and_taken_through_a_reader() {
        let picture = jpeg(64, 32, true, 0, 7);
        let file = high_efficiency_file(&picture);
        let told = inspect_from(Cursor::new(&file)).unwrap();
        let preview = &told.previews[0];
        expect_that!((preview.width, preview.height), eq((64, 32)));
        expect_that!(preview.encoding, eq(Encoding::Jpeg));
        expect_that!(preview.color, eq(PreviewColor::Unknown));
        let taken = preview.extract_from(Cursor::new(&file)).unwrap();
        expect_that!(taken, eq(&picture));
        let shown = preview.picture(&file, told.orientation).unwrap();
        expect_that!((shown.width, shown.height), eq((32, 64)));
    }

    /// `file`, whose only directory has eight entries, with `more` chained after it.
    fn chained(mut file: Vec<u8>, more: impl Fn(u32) -> Vec<u8>) -> Vec<u8> {
        let at = file.len() as u32;
        file[8 + 2 + 8 * 12..][..4].copy_from_slice(&at.to_le_bytes());
        file.extend(more(at));
        file
    }

    /// Sony's second directory says what the lens does, and the image comes with it.
    #[gtest]
    fn an_image_comes_with_its_lens() {
        use crate::camera::tests::directory;
        let file = chained(mosaic(&[]), |at| {
            let bends = directory(&[(0x7037, 8, 4, at + 18)]);
            let values = [3i16, 0, -100, -200].map(i16::to_le_bytes);
            [&bends[..], values.as_flattened()].concat()
        });
        let lens = crate::decode(&file).unwrap().lens.unwrap();
        expect_that!(lens.distortion, some(anything()));
        expect_that!(crate::decode(&mosaic(&[])).unwrap().lens, none());
    }

    /// Sinar's says it only of the raw.
    #[gtest]
    fn an_orientation_may_be_in_another_directory() {
        use crate::camera::tests::directory;
        let mut file = mosaic(&[]);
        let six = [ORIENTATION, 3, 1, 0, 6].map(u16::to_le_bytes);
        let six = six.as_flattened();
        let at = file.windows(10).position(|w| w == six).unwrap();
        file[at + 8] = 1;
        let file = chained(file, |_| directory(&[(ORIENTATION, 3, 1, 8)]));
        expect_that!(crate::decode(&file).unwrap().orientation, eq(8));
        expect_that!(inspect(&file).unwrap().orientation, eq(8));
    }

    #[gtest]
    fn full_colour_is_told_from_a_mosaic() {
        use crate::camera::MAKE;
        use crate::camera::tests::directory;
        let of = |file: &[u8]| source(file, Format::Tiff);
        expect_that!(of(&mosaic(&[])), eq(Source::Mosaic));
        let four = mosaic(&[(SAMPLES_PER_PIXEL, 3, 1, 4)]);
        expect_that!(of(&four), eq(Source::LinearRaw));
        for (pattern, source) in [
            (0x0201_0100, Source::Mosaic),
            (0x0203_0100, Source::LinearRaw),
        ] {
            let file = mosaic(&[(CFA_PATTERN, 1, 4, pattern)]);
            expect_that!(of(&file), eq(source));
        }
        // A film scanner's, without any raw directory.
        let scanner = [
            b"II*\0\x08\0\0\0",
            &directory(&[(MAKE, 2, 6, 26)])[..],
            b"Nikon\0",
        ];
        expect_that!(of(&scanner.concat()), eq(Source::LinearRaw));
    }

    /// What is told of every container, whole and with bytes of it changed, and which parts of it
    /// are read to tell that.
    #[test]
    fn files_are_told_from_the_parts_they_were() {
        use crate::seeds::{changed, digits};
        let told = |bytes: &[u8]| {
            let mut reader = Counting {
                file: Cursor::new(bytes.to_vec()),
                read: Vec::new(),
            };
            let told = format!("{:?}", inspect_from(&mut reader));
            (
                told,
                format!("{:?}", reader.read),
                format!("{:?}", inspect(bytes)),
            )
        };
        let mut lines = Vec::new();
        let picture = jpeg(64, 32, true, 0, 7);
        let mut files = crate::seeds::all_seeds();
        files.push(("made.nef", high_efficiency_file(&picture)));
        files.push(("made.jpg", picture));
        for (name, mut bytes) in files {
            let (parts, read, whole) = told(&bytes);
            assert_eq!(parts, whole);
            lines.push(format!("{name} read {read}"));
            let all = (0..150).map(|i| {
                let (parts, read, whole) = changed(&mut bytes, i, told);
                digits(&(parts + &read + &whole))
            });
            lines.push(format!("{name} changed {}", all.collect::<String>()));
        }
        // Maker notes, by how they start.
        for name in [
            "Nikon\0",
            "OLYMPUS\0",
            "OM SYSTEM\0",
            "OLYMP\0",
            "EPSON\0",
            "SONY",
            "Panasonic\0",
            "Other",
        ] {
            let mut bytes = vec![7; 300];
            bytes[100..][..name.len()].copy_from_slice(name.as_bytes());
            bytes[110..118].copy_from_slice(b"II*\0\x08\0\0\0");
            let mut file = Sparse::new(Cursor::new(bytes)).unwrap();
            let found = file.maker_note(20, 100, 50).unwrap();
            let name = name.trim_end_matches('\0').replace(' ', "_");
            lines.push(format!("note {name} {found:?} {:?}", file.loaded));
        }
        crate::pinned::pinned("inspect", &lines, |_| 0.0);
        // What was read in turn, and what was not.
        let mut file = Sparse::new(Cursor::new(vec![1; 100])).unwrap();
        file.fill(10, 10).unwrap();
        file.fill(20, 5).unwrap();
        let has: Vec<_> = (8..12)
            .map(|at| [13, 14, 15, 16].map(|n| file.has(at, n)))
            .collect();
        assert_eq!(
            has,
            [
                [false; 4],
                [false; 4],
                [true, true, true, false],
                [true, true, false, false]
            ]
        );
        assert!(file.has(90, 0));
    }

    /// Directories in a chain, and `data` after them, whose place they are made with.
    fn chain_of(dirs: impl Fn(u32) -> Vec<Vec<(u16, u16, u32, u32)>>, data: &[u8]) -> Vec<u8> {
        use crate::camera::tests::directory;
        let at = 8 + dirs(0).iter().map(|d| 6 + 12 * d.len()).sum::<usize>();
        let mut file = b"II*\0\x08\0\0\0".to_vec();
        let all = dirs(at as u32);
        for (i, entries) in all.iter().enumerate() {
            let own = directory(entries);
            let end = file.len() + own.len();
            let next = if i + 1 < all.len() { end } else { 0 };
            file.extend(&own[..own.len() - 4]);
            file.extend((next as u32).to_le_bytes());
        }
        file.extend(data);
        file
    }

    type Entries = Vec<(u16, u16, u32, u32)>;

    /// A 4 x 2 picture's directory, its strips of these lengths, its depth at `at`.
    fn thumbnail(at: u32, strips: [(u32, u32); 2]) -> (Entries, Vec<u8>) {
        let words = [strips[0].0, strips[1].0, strips[0].1, strips[1].1];
        let entries = vec![
            (IMAGE_WIDTH, 4, 1, 4),
            (IMAGE_LENGTH, 4, 1, 2),
            (BITS_PER_SAMPLE, 3, 3, at),
            (COMPRESSION, 3, 1, 1),
            (PHOTOMETRIC, 3, 1, 2),
            (STRIP_OFFSETS, 4, 2, at + 6),
            (SAMPLES_PER_PIXEL, 3, 1, 3),
            (STRIP_BYTE_COUNTS, 4, 2, at + 14),
        ];
        let data = [
            &[8, 0, 8, 0, 8, 0][..],
            &words.map(u32::to_le_bytes).concat(),
        ]
        .concat();
        (entries, data)
    }

    #[gtest]
    fn previews_come_once_and_largest_first() {
        // As wide and high together, so only the area tells them apart.
        let (long, square) = (jpeg(64, 16, true, 0, 7), jpeg(48, 32, true, 0, 7));
        let (l, s) = (long.len() as u32, square.len() as u32);
        let samples: Vec<u8> = (0..24).collect();
        let place = |at, len| {
            vec![
                (camera::JPEG_OFFSET, 4, 1, at),
                (camera::JPEG_LENGTH, 4, 1, len),
            ]
        };
        let strips = |at| thumbnail(at + l + s, [(at + l + s + 22, 20), (at + l + s + 42, 9)]);
        let file = |rgb: &[u8]| {
            let dirs = |at| vec![place(at, l), place(at + l, s), place(at, l), strips(at).0];
            let at = 8 + 3 * 30 + 6 + 8 * 12;
            chain_of(dirs, &[&long[..], &square, &strips(at).1, rgb].concat())
        };
        let whole = file(&samples);
        let told = inspect(&whole).unwrap();
        let sizes: Vec<_> = told.previews.iter().map(|p| (p.width, p.height)).collect();
        expect_that!(sizes, eq(&vec![(48, 32), (64, 16), (4, 2)]));
        let rgb = &told.previews[2];
        expect_that!((rgb.encoding, rgb.len()), eq((Encoding::Rgb8, 24)));
        expect_that!(rgb.extract(&whole), ok(eq(&samples)));
        expect_that!(rgb.is_empty(), eq(false));
        let none = Preview {
            pieces: Vec::new(),
            ..rgb.clone()
        };
        expect_that!(none.is_empty(), eq(true));
        // Cut by a sample.
        let cut = inspect(&file(&samples[..23])).unwrap();
        expect_that!(cut.previews.len(), eq(2));
    }

    #[gtest]
    fn strips_that_hold_less_than_the_picture_are_none() {
        let of = |second: u32| {
            let strips = |at| thumbnail(at, [(at + 22, 20), (at + 42, second)]);
            let file = chain_of(
                |at| vec![strips(at).0],
                &[&strips(110).1[..], &[7; 24]].concat(),
            );
            let tiff = Tiff::new(&file).unwrap();
            rgb_preview(&tiff, &tiff.ifd(8).unwrap()).is_some()
        };
        expect_that!((of(3), of(4), of(5)), eq((false, true, true)));
    }

    #[gtest]
    fn a_previews_colours_are_told_by_its_exif() {
        use crate::camera::tests::directory;
        let of = |space: u32, index: &[u8; 4]| {
            let interop = directory(&[(1, 2, 4, u32::from_le_bytes(*index))]);
            let exif = directory(&[(COLOR_SPACE, 3, 1, space), (INTEROP_IFD, 4, 1, 56)]);
            let main = directory(&[(EXIF_IFD, 4, 1, 26)]);
            let tiff = [b"Exif\0\0II*\0\x08\0\0\0", &main[..], &exif, &interop].concat();
            let picture = jpeg(16, 8, true, 0, 7);
            let segment = jpeg_file::tests::segment(0xE1, &tiff);
            let file = [&picture[..2], &segment, &picture[2..]].concat();
            jpeg_preview(&file, &file).unwrap().color
        };
        expect_that!(of(1, b"R98\0"), eq(PreviewColor::Srgb));
        expect_that!(of(0xFFFF, b"R03\0"), eq(PreviewColor::AdobeRgb));
        expect_that!(of(0xFFFF, b"R98\0"), eq(PreviewColor::Unknown));
    }

    #[gtest]
    fn directories_are_checked_for_what_they_say() {
        let warned = |dirs: Vec<Vec<(u16, u16, u32, u32)>>| {
            let file = chain_of(|_| dirs.clone(), &[]);
            let tiff = Tiff::new(&file).unwrap();
            let mut warnings = Vec::new();
            check(&tiff, &camera::chain(&tiff).unwrap(), &mut warnings);
            format!("{warnings:?}")
        };
        let tags = |n: u16| (0..n).map(|i| (1000 + i, 1, 1, 0)).collect::<Vec<_>>();
        expect_that!(warned(vec![tags(1024)]), eq("[]"));
        expect_that!(warned(vec![tags(1025)]), contains_substring("more entries"));
        expect_that!(warned(vec![tags(1026)]), contains_substring("more entries"));
        let strip = |kind| {
            vec![
                (NEW_SUBFILE_TYPE, 4, 1, kind),
                (STRIP_OFFSETS, 4, 1, 9999),
                (STRIP_BYTE_COUNTS, 4, 1, 1),
            ]
        };
        expect_that!(warned(vec![strip(1)]), contains_substring("of a preview"));
        expect_that!(warned(vec![strip(0)]), contains_substring("of an image"));
    }

    /// Made by another program from a TIFF of black.
    #[gtest]
    fn a_compressed_file_is_told_as_what_is_in_it() {
        let hex = "\
425a683931415926535957e7e0a900005ffd40fdc060d0081040004020100040000008200050a069\
a191931048929a60c87a9b51ba015ed337b5de76201885868a69258c432140b2c422dd773be92e13\
60d0531e62980be17724538509057e7e0a90";
        let bytes: Vec<u8> = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        let told = inspect(&bytes).unwrap();
        expect_that!((told.bzip2, told.format), eq((true, Format::Tiff)));
        expect_that!(told.size, some(eq((64, 48))));
        expect_that!(inspect_from(Cursor::new(&bytes)), ok(eq(&told)));
        // More of it than is read at once.
        let more = [&bytes[..], &[1; 300]].concat();
        let read = load(Cursor::new(&more)).unwrap();
        expect_that!(read.has(0, more.len()), eq(true));
    }

    #[gtest]
    fn so_many_directories_are_read() {
        let file = chain_of(|_| vec![vec![(1000, 1, 1, 0)]; 300], &[]);
        let mut file = Sparse::new(Cursor::new(file)).unwrap();
        file.tiff(0).unwrap();
        let read = |i: usize| file.has(8 + 18 * i, 18);
        expect_that!((read(0), read(255)), eq((true, true)));
        expect_that!((read(256), read(299)), eq((false, false)));
    }

    /// The first bytes of a picture held as a value, as much of a note and of its values as is
    /// worth it, and the raw image only a note places.
    #[gtest]
    fn values_are_read_as_far_as_they_say_something() {
        use crate::camera::tests::directory;
        const M: usize = 1 << 20;
        let (picture, value, note) = (200_000, 300_000, M);
        let (noted, other, stray, raw) = (4 * M, 4 * M + 200_000, 4 * M + 210_000, 4 * M + 220_000);
        let mut bytes = vec![0; 4 * M + 300_000];
        let mut put = |at: usize, part: &[u8]| bytes[at..at + part.len()].copy_from_slice(part);
        put(0, b"II*\0\x08\0\0\0");
        put(
            8,
            &directory(&[
                (camera::PANA_JPEG, 7, 10_000, picture as u32),
                (camera::CANON_RAW_DATA, 4, 1, stray as u32),
                (0xC000, 7, 100_000, value as u32),
                (EXIF_IFD, 4, 1, 1000),
            ]),
        );
        put(1000, &directory(&[(MAKER_NOTE, 7, 2 << 20, note as u32)]));
        put(
            note,
            &directory(&[
                (camera::CANON_RAW_DATA, 4, 1, raw as u32),
                (0x7000, 4, 1, other as u32),
                (0x7001, 7, 100_000, noted as u32),
            ]),
        );
        put(raw, b"\xFF\xD8\xFF\xDB\0\x20");
        put(raw + 36, b"\xFF\xDA\0\x08");
        let mut file = Sparse::new(Cursor::new(bytes)).unwrap();
        file.tiff(0).unwrap();
        let ends = |at: usize, len: usize| (file.has(at, len), file.has(at + len, 1));
        expect_that!(ends(picture, 16), eq((true, false)));
        expect_that!(ends(value, 100_000), eq((true, false)));
        expect_that!(ends(note, M + 65536), eq((true, false)));
        expect_that!(ends(noted, 65536), eq((true, false)));
        expect_that!(ends(raw, 36 + 10), eq((true, false)));
        expect_that!((file.has(other, 1), file.has(stray, 1)), eq((false, false)));
    }

    #[gtest]
    fn a_nikons_note_is_a_file_of_its_own() {
        use crate::camera::tests::directory;
        let mut bytes = vec![0; 200_000];
        bytes[500..][..18].copy_from_slice(b"Nikon\0\x02\x10\0\0II*\0\xF0\x49\x02\0");
        let at = 510 + 0x249F0;
        bytes[at..][..18].copy_from_slice(&directory(&[(1, 1, 1, 0)]));
        let mut file = Sparse::new(Cursor::new(bytes)).unwrap();
        expect_that!(file.maker_note(0, 500, 50), ok(none()));
        expect_that!((file.has(at, 18), file.has(at + 18, 1)), eq((true, false)));
    }

    #[gtest]
    fn a_jpegs_empty_segment_is_one() {
        let read = |len: u8| {
            let mut bytes = vec![0; 1000];
            bytes[..6].copy_from_slice(&[0xFF, 0xD8, 0xFF, 0xFE, 0, len]);
            bytes[6..14].copy_from_slice(&[0xFF, 0xFE, 0, 2, 0xFF, 0xDA, 0, 2]);
            let mut file = Sparse::new(Cursor::new(bytes)).unwrap();
            file.jpeg(0, usize::MAX).unwrap();
            file.has(0, 1000)
        };
        expect_that!((read(0), read(1), read(2)), eq((true, true, false)));
    }

    /// A heap inside a heap, as deep as `crw::heap` looks.
    #[gtest]
    fn heaps_are_read_as_deep_as_they_are_looked_at() {
        use crw::tests::heap_of;
        let read = |deep: u8| {
            let mut inner = heap_of(&[(0x0805, vec![1; 500])]);
            for i in 0..deep {
                inner = heap_of(&[(0x0801, vec![i; 5]), (0x2807, inner)]);
            }
            let end = 5 * usize::from(deep) + 516;
            let len = inner.len();
            let mut file = Sparse::new(Cursor::new(inner)).unwrap();
            file.crw(0, len, 0).unwrap();
            file.has(end - 4, 4)
        };
        expect_that!((read(1), read(8), read(9)), eq((true, true, false)));
    }

    #[gtest]
    fn boxes_are_walked_to_the_one_that_is_read() {
        let read = |parts: &[&[u8]], more: usize| {
            let moov = [&3000u32.to_be_bytes()[..], b"moov", &[0; 2992]].concat();
            let mut bytes = parts.concat();
            bytes.resize(bytes.len() + more, 0);
            let at = bytes.len();
            bytes.extend(moov);
            let mut file = Sparse::new(Cursor::new(bytes)).unwrap();
            file.cr3().unwrap();
            (file.has(at, 3000), file.has(at / 2, 1))
        };
        // Of 64 bits, of no more than its head, and one too short to be a box.
        let long = |high: u32| {
            [
                [0, 0, 0, 1],
                *b"free",
                high.to_be_bytes(),
                5000u32.to_be_bytes(),
            ]
        };
        expect_that!(read(&[long(0).as_flattened()], 4984), eq((true, false)));
        expect_that!(read(&[long(1).as_flattened()], 4984), eq((false, false)));
        expect_that!(read(&[b"\0\0\0\x08free"], 0).0, eq(true));
        expect_that!(read(&[b"\0\0\0\x04"], 0).0, eq(false));
        // Another's box of its own is passed over.
        expect_that!(read(&[b"\0\0\x13\x88uuid"], 4992), eq((true, false)));
        let xmp = [b"\0\0\x13\x88uuid", &cr3::XMP_UUID[..]].concat();
        expect_that!(read(&[&xmp], 5000 - xmp.len()), eq((true, true)));
    }
}
