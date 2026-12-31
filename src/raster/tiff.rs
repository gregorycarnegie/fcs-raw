//! TIFF that is a finished picture: grey or RGB, whole numbers or floats, packed without loss.

use super::profile::{Colour, Curve};
use super::{Picture, Samples, check_size};
use crate::camera::leaf::LEAF_DATA;
use crate::camera::{self, MAKE, MODEL, PACKBITS};
use crate::codecs::inflate;
use crate::dng::NEW_SUBFILE_TYPE;
use crate::dng::layout::{DEFLATE, FloatTile, Layout};
use crate::tiff::tags::*;
use crate::tiff::{Ifd, Tiff};
use crate::{Error, Result};
use rayon::prelude::*;

const LZW: u32 = 5;
/// Deflate by the number it had before it was given its own.
const OLD_DEFLATE: u32 = 32946;
const PLANAR: u16 = 284;
const PREDICTOR: u16 = 317;
const SAMPLE_FORMAT: u16 = 339;
const ICC_PROFILE: u16 = 34675;
const RGB: u32 = 2;

/// Whether the file says what camera it is from. Some of Leaf's backs do in data of their own alone.
pub(crate) fn names_camera(tiff: &Tiff, ifds: &[Ifd]) -> bool {
    let named = |tag| camera::text(tiff, &ifds[0], tag).is_ok_and(|m| !m.is_empty());
    !ifds.is_empty() && (named(MAKE) || named(MODEL) || ifds[0].has(LEAF_DATA))
}

/// Photoshop's layers, which may be most of a file.
const LAYERS: u16 = 37724;

/// Whether the file may be a finished picture: its first and largest one is of three colours, or a
/// grey one that names no camera or brings a profile. Where a camera is named the picture is a good
/// part of the file too: a damaged RAW is not its thumbnail. `ifds` are its directories, those
/// under others too.
pub(crate) fn is_finished(tiff: &Tiff, ifds: &[Ifd]) -> bool {
    let Some(first) = ifds.first() else {
        return false;
    };
    let field = |ifd: &Ifd, tag, none| tiff.uint_or(ifd, tag, none).unwrap_or(none);
    let size = |ifd| u64::from(field(ifd, IMAGE_WIDTH, 0)) * u64::from(field(ifd, IMAGE_LENGTH, 0));
    let kind = field(first, PHOTOMETRIC, u32::MAX);
    let coloured = kind == RGB && field(first, SAMPLES_PER_PIXEL, 1) >= 3;
    let named = names_camera(tiff, ifds);
    let grey = kind <= 1 && (!named || first.has(ICC_PROFILE));
    let largest = ifds[1..].iter().all(|other| {
        let raw = matches!(field(other, PHOTOMETRIC, 0), CFA | LINEAR_RAW);
        !raw && size(other) <= size(first)
    });
    let stored: f64 = [STRIP_BYTE_COUNTS, TILE_BYTE_COUNTS]
        .into_iter()
        .filter_map(|tag| tiff.get(first, tag).ok().flatten())
        .flatten()
        .sum();
    let whole = !named || first.has(LAYERS) || stored * 4.0 >= tiff.bytes.len() as f64;
    let packed = [UNCOMPRESSED, LZW, DEFLATE, OLD_DEFLATE, PACKBITS];
    (coloured || grey)
        && largest
        && whole
        && field(first, NEW_SUBFILE_TYPE, 0) & 1 == 0
        && packed.contains(&field(first, COMPRESSION, 1))
        && !first.has(CFA_PATTERN)
}

/// Unpacks TIFF's LZW to at most `most` bytes: codes of 9 to 12 bits, the first of them first.
fn lzw(data: &[u8], most: usize) -> Result<Vec<u8>> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    let mut out: Vec<u8> = Vec::with_capacity(most.min(1 << 26));
    // Each code past those is a stretch of what is already unpacked.
    let mut table: Vec<(usize, usize)> = Vec::with_capacity(4096);
    let (mut held, mut count, mut width) = (0u32, 0, 9);
    let mut before: Option<(usize, usize)> = None;
    for &byte in data {
        held = held << 8 | u32::from(byte);
        count += 8;
        if count < width {
            continue;
        }
        count -= width;
        let code = (held >> count) as usize & ((1 << width) - 1);
        match code {
            END => break,
            CLEAR => {
                table.clear();
                (width, before) = (9, None);
                continue;
            }
            _ => {}
        }
        let start = out.len();
        // The stretch before it and one byte more is what each new code stands for.
        if let Some((at, len)) = before
            && table.len() < 4096 - 258
        {
            table.push((at, len + 1));
        }
        if code < 256 {
            out.push(code as u8);
        } else {
            let &(at, len) = table
                .get(code - 258)
                .ok_or("LZW data has an unknown code")?;
            // It may run into itself by a byte.
            for i in at..at + len {
                let v = *out.get(i).ok_or("LZW data has an unknown code")?;
                out.push(v);
            }
        }
        before = Some((start, out.len() - start));
        if out.len() >= most {
            break;
        }
        // One code early, as every program writes it.
        width = match table.len() + 258 {
            0..=510 => 9,
            511..=1022 => 10,
            1023..=2046 => 11,
            _ => 12,
        };
    }
    out.truncate(most);
    Ok(out)
}

/// Unpacks PackBits to at most `most` bytes.
fn packbits(mut data: &[u8], most: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(most.min(1 << 26));
    while let Some((&head, rest)) = data.split_first()
        && out.len() < most
    {
        data = match head {
            0..=127 => {
                let n = (usize::from(head) + 1).min(rest.len());
                out.extend_from_slice(&rest[..n]);
                &rest[n..]
            }
            128 => rest,
            _ => {
                let Some((&v, rest)) = rest.split_first() else {
                    break;
                };
                out.resize(out.len() + 257 - usize::from(head), v);
                rest
            }
        };
    }
    out.truncate(most);
    out
}

/// Puts what `decode` makes of each tile, rows of whole tiles, into a picture of `width` x
/// `layout.height` pixels, of the first `channels` of `per` samples.
fn joined<T: Copy + Default + Send + Sync>(
    layout: &Layout,
    (width, channels, per): (usize, usize, usize),
    planes: usize,
    decode: impl Fn(usize, usize) -> Result<Vec<T>> + Sync,
) -> Result<Vec<T>> {
    let mut data = vec![T::default(); width * layout.height * channels];
    let bands = data.par_chunks_mut(layout.tile_h * width * channels);
    let each = bands.enumerate().map(|(band, out)| -> Result<()> {
        let rows = out.len() / (width * channels);
        for plane in 0..planes.min(channels) {
            for t in band * layout.across..(band + 1) * layout.across {
                let down = layout.height.div_ceil(layout.tile_h);
                let tile = decode(plane * layout.across * down + t, rows)?;
                let x0 = t % layout.across * layout.tile_w;
                let stride = layout.tile_w * per;
                if tile.len() < stride * rows {
                    return Err("TIFF tile is shorter than its rows".into());
                }
                let lines = out.chunks_exact_mut(width * channels);
                for (line, row) in lines.zip(tile.chunks_exact(stride)) {
                    let pixels = line[x0 * channels..].chunks_exact_mut(channels);
                    for (to, from) in pixels.zip(row.chunks_exact(per)) {
                        match planes {
                            1 => to.copy_from_slice(&from[..channels]),
                            _ => to[plane] = from[0],
                        }
                    }
                }
            }
        }
        Ok(())
    });
    // The first that fails gives the error, whichever thread was first.
    each.collect::<Vec<_>>()
        .into_iter()
        .collect::<Result<()>>()?;
    Ok(data)
}

pub(super) fn read(bytes: &[u8], max_pixels: usize) -> Result<Picture> {
    let tiff = Tiff::new(bytes).ok_or("not a TIFF")?;
    let ifd = tiff.ifd(tiff.first_ifd)?;
    let field = |tag, none| tiff.uint_or(&ifd, tag, none);
    let [width, height] = [IMAGE_WIDTH, IMAGE_LENGTH].map(|tag| tiff.uint(&ifd, tag));
    let (width, height) = (width? as usize, height? as usize);
    check_size("TIFF", width, height, max_pixels)?;
    let per = field(SAMPLES_PER_PIXEL, 1)? as usize;
    let kind = field(PHOTOMETRIC, RGB)?;
    let channels = if kind == RGB { 3 } else { 1 };
    let bits = tiff
        .get(&ifd, BITS_PER_SAMPLE)?
        .unwrap_or_else(|| vec![1.0]);
    let form = tiff.get(&ifd, SAMPLE_FORMAT)?.unwrap_or_else(|| vec![1.0]);
    let alike = |all: &[f64]| all.iter().all(|v| *v == all[0]);
    if !(channels..=16).contains(&per) || !alike(&bits) || !alike(&form) {
        return Err(Error::Unsupported(
            "TIFF has samples of several sizes, or too few or many of them".into(),
        ));
    }
    let bits = bits.first().map_or(1, |&b| b as u32);
    let floats = form.first() == Some(&3.0);
    let compression = field(COMPRESSION, UNCOMPRESSED)?;
    let predictor = field(PREDICTOR, 1)?;
    let known = match (floats, bits) {
        (false, 8 | 16) => predictor <= 2,
        (true, 16 | 24 | 32) => matches!(predictor, 1 | 3),
        _ => false,
    };
    if !known || form.first() == Some(&2.0) {
        let what = if floats { "floating-point" } else { "whole" };
        return Err(Error::Unsupported(format!(
            "TIFF of {bits}-bit {what} samples with predictor {predictor} is not supported"
        )));
    }
    let planes = if field(PLANAR, 1)? == 2 { per } else { 1 };
    // Samples to a pixel of each tile.
    let own = if planes > 1 { 1 } else { per };
    let layout = Layout::of(&tiff, &ifd, width, height, max_pixels)?;
    let needed = layout.across * height.div_ceil(layout.tile_h) * planes;
    if layout.offsets.len() < needed || layout.counts.len() < needed {
        return Err("TIFF lists fewer tiles than its size needs".into());
    }
    let size = bits as usize / 8;
    let row_len = layout.tile_w * own;
    let unpacked = |t: usize, rows: usize| -> Result<Vec<u8>> {
        let (start, len) = (layout.offsets[t] as usize, layout.counts[t] as usize);
        let tile = bytes.get(start..start.saturating_add(len));
        let tile = tile.ok_or("TIFF tile lies outside the file")?;
        let need = row_len * size * rows;
        let data = match compression {
            UNCOMPRESSED => tile[..tile.len().min(need)].to_vec(),
            LZW => lzw(tile, need)?,
            DEFLATE | OLD_DEFLATE => inflate::zlib(tile, need)?,
            PACKBITS => packbits(tile, need),
            other => {
                return Err(Error::Unsupported(format!(
                    "TIFF compression {other} is not supported"
                )));
            }
        };
        match data.len() < need {
            true => Err("TIFF tile is shorter than its rows".into()),
            false => Ok(data),
        }
    };
    let shape = (width, channels, own);
    let samples = if floats {
        let form = FloatTile {
            deflated: false,
            predictor,
            scale: 1.0,
            bytes: size,
            cpp: own,
            little: tiff.little,
        };
        Samples::F32(joined(&layout, shape, planes, |t, rows| {
            form.decode(&unpacked(t, rows)?, row_len, rows)
        })?)
    } else if size == 1 {
        Samples::U8(joined(&layout, shape, planes, |t, rows| {
            let mut data = unpacked(t, rows)?;
            if predictor == 2 {
                for row in data.chunks_exact_mut(row_len) {
                    (own..row_len).for_each(|i| row[i] = row[i].wrapping_add(row[i - own]));
                }
            }
            if kind == 0 {
                data.iter_mut().for_each(|v| *v = !*v);
            }
            Ok(data)
        })?)
    } else {
        Samples::U16(joined(&layout, shape, planes, |t, rows| {
            let data = unpacked(t, rows)?;
            let read = |v: &[u8; 2]| match tiff.little {
                true => u16::from_le_bytes(*v),
                false => u16::from_be_bytes(*v),
            };
            let mut data: Vec<u16> = data.as_chunks::<2>().0.iter().map(read).collect();
            if predictor == 2 {
                for row in data.chunks_exact_mut(row_len) {
                    (own..row_len).for_each(|i| row[i] = row[i].wrapping_add(row[i - own]));
                }
            }
            if kind == 0 {
                data.iter_mut().for_each(|v| *v = !*v);
            }
            Ok(data)
        })?)
    };
    let colour = match tiff.bytes_of(&ifd, ICC_PROFILE)? {
        Some(icc) => Colour::of_icc(icc, channels)?,
        // Floats without a profile are light, as every program has them.
        None if floats => Colour::of(Curve::Linear),
        None => Colour::srgb(),
    };
    let turned = field(ORIENTATION, 1)?;
    Ok(Picture {
        width,
        height,
        channels,
        samples,
        colour,
        orientation: u16::try_from(turned)
            .ok()
            .filter(|o| (1..=8).contains(o))
            .unwrap_or(1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    /// Codes of `width` bits, packed first bit first.
    fn codes(all: &[(u32, u32)]) -> Vec<u8> {
        let bits: String = all
            .iter()
            .map(|&(v, n)| format!("{v:0n$b}", n = n as usize))
            .collect();
        let bits = format!("{bits:0<len$}", len = bits.len().next_multiple_of(8));
        let byte = |b: &[u8]| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 2).unwrap();
        bits.as_bytes().chunks(8).map(byte).collect()
    }

    /// The TIFF standard's own example, and one that runs into itself.
    #[gtest]
    fn lzw_is_the_standards() {
        let written = [256, 7, 258, 8, 8, 258, 6, 6, 257].map(|v| (v, 9));
        let want = [7, 7, 7, 8, 8, 7, 7, 6, 6];
        expect_that!(lzw(&codes(&written), 100).unwrap(), eq(&want));
        expect_that!(lzw(&codes(&written), 4).unwrap(), eq(&want[..4]));
        expect_that!(
            lzw(&codes(&[(256, 9), (7, 9), (300, 9)]), 9),
            err(anything())
        );
        expect_that!(lzw(&[], 9).unwrap(), is_empty());
    }

    /// Long enough for codes of every length and a table that starts again.
    #[gtest]
    fn lzw_codes_grow_and_start_again() {
        let data: Vec<u8> = (0..40_000u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 27) as u8)
            .collect();
        // As the standard has it written.
        let mut out = vec![(256, 9)];
        let mut table: std::collections::HashMap<Vec<u8>, u32> = Default::default();
        let mut next = 258;
        let width = |next: u32| match next {
            0..=511 => 9,
            512..=1023 => 10,
            1024..=2047 => 11,
            _ => 12,
        };
        let code = |table: &std::collections::HashMap<Vec<u8>, u32>, run: &[u8]| match run {
            [one] => u32::from(*one),
            run => table[run],
        };
        let mut run: Vec<u8> = Vec::new();
        for &v in &data {
            let longer = [&run[..], &[v]].concat();
            if longer.len() == 1 || table.contains_key(&longer) {
                run = longer;
                continue;
            }
            out.push((code(&table, &run), width(next)));
            table.insert(longer, next);
            next += 1;
            if next == 4095 {
                out.push((256, 12));
                table.clear();
                next = 258;
            }
            run = vec![v];
        }
        out.push((code(&table, &run), width(next)));
        expect_that!(lzw(&codes(&out), data.len()).unwrap() == data, eq(true));
    }

    /// Apple's own example of PackBits.
    #[gtest]
    fn packbits_is_apples() {
        let packed = [
            0xfe, 0xaa, 0x02, 0x80, 0x00, 0x2a, 0xfd, 0xaa, 0x03, 0x80, 0x00, 0x2a, 0x22, 0xf7,
            0xaa,
        ];
        let want = [
            0xaa, 0xaa, 0xaa, 0x80, 0x00, 0x2a, 0xaa, 0xaa, 0xaa, 0xaa, 0x80, 0x00, 0x2a, 0x22,
            0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa,
        ];
        expect_that!(packbits(&packed, 100), eq(&want));
        expect_that!(packbits(&packed, 5), eq(&want[..5]));
        expect_that!(packbits(&[5, 1], 5), eq(&[1]));
        expect_that!(packbits(&[0x81], 5), is_empty());
    }
}
