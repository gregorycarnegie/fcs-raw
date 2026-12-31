//! PNG, of every kind of pixel the standard has, interlaced or not.

use super::profile::{Colour, Curve};
use super::{Picture, Samples, check_size};
use crate::codecs::inflate;
use crate::develop::color;
use crate::tiff::tags::ORIENTATION;
use crate::{Error, Result};

/// A PNG's chunks: where each starts, its name and what it holds. They end where the file or its
/// sense does.
pub(crate) fn chunks(png: &[u8]) -> impl Iterator<Item = (usize, [u8; 4], &[u8])> {
    let mut at = 8;
    std::iter::from_fn(move || {
        let (head, rest) = png.get(at..)?.split_first_chunk::<8>()?;
        let [a, b, c, d, name @ ..] = *head;
        let len = u32::from_be_bytes([a, b, c, d]) as usize;
        let body = rest.get(..len)?;
        let start = at;
        at += 12 + len;
        Some((start, name, body))
    })
}

#[cfg(feature = "metadata")]
const CRC: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut v = i as u32;
        let mut bit = 0;
        while bit < 8 {
            v = if v & 1 == 1 {
                0xEDB8_8320 ^ (v >> 1)
            } else {
                v >> 1
            };
            bit += 1;
        }
        table[i] = v;
        i += 1;
    }
    table
};

#[cfg(feature = "metadata")]
fn crc(parts: &[&[u8]]) -> u32 {
    let step = |crc: u32, b: &u8| CRC[usize::from(crc as u8 ^ b)] ^ (crc >> 8);
    !parts.iter().copied().flatten().fold(u32::MAX, step)
}

/// Adds a chunk to `out`.
#[cfg(feature = "metadata")]
pub(crate) fn chunk(out: &mut Vec<u8>, name: &[u8; 4], parts: &[&[u8]]) -> Result<()> {
    let body = parts.concat();
    let len = u32::try_from(body.len()).ok().filter(|&n| n < 1 << 31);
    let len = len.ok_or_else(|| Error::TooLarge("PNG chunk would pass 2 GiB".into()))?;
    out.extend(len.to_be_bytes());
    out.extend(name);
    out.extend(&body);
    out.extend(crc(&[name, &body]).to_be_bytes());
    Ok(())
}

/// How many samples a pixel of colour type `kind` has.
fn samples(kind: u8) -> Option<usize> {
    Some(match kind {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return None,
    })
}

/// Undoes the filter of `row`, whose first byte names it, with the row `above`: `step` bytes to a
/// pixel.
fn unfilter(row: &mut [u8], above: &[u8], step: usize) -> Result<()> {
    let (kind, row) = row.split_first_mut().ok_or("PNG row is empty")?;
    let left = |row: &[u8], i: usize| i.checked_sub(step).map_or(0, |i| row[i]);
    match kind {
        0 => {}
        1 => {
            for i in step..row.len() {
                row[i] = row[i].wrapping_add(row[i - step]);
            }
        }
        2 => {
            for (v, up) in row.iter_mut().zip(above) {
                *v = v.wrapping_add(*up);
            }
        }
        3 => {
            for i in 0..row.len() {
                let mean = (u16::from(left(row, i)) + u16::from(above[i])) / 2;
                row[i] = row[i].wrapping_add(mean as u8);
            }
        }
        4 => {
            for i in 0..row.len() {
                let guess = paeth(left(row, i), above[i], left(above, i));
                row[i] = row[i].wrapping_add(guess);
            }
        }
        _ => return Err("PNG row has an unknown filter".into()),
    }
    Ok(())
}

/// PNG's guess at a byte from its left, upper and upper left neighbours: the nearest to
/// left + up - corner.
pub(crate) fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let [a, b, c] = [left, up, corner].map(i32::from);
    let far = |v: i32| (a + b - c - v).abs();
    match () {
        _ if far(a) <= far(b) && far(a) <= far(c) => left,
        _ if far(b) <= far(c) => up,
        _ => corner,
    }
}

/// The seven passes of an interlaced picture: where each starts, and its steps.
const PASSES: [[usize; 4]; 7] = [
    [0, 0, 8, 8],
    [4, 0, 8, 8],
    [0, 4, 4, 8],
    [2, 0, 4, 4],
    [0, 2, 2, 4],
    [1, 0, 2, 2],
    [0, 1, 1, 2],
];

/// What the file says its numbers mean, the first of these counting: the curve and primaries by
/// their numbers, an ICC profile, sRGB, or a power and primaries.
fn colour(all: &[([u8; 4], &[u8])], icc: Option<Vec<u8>>, channels: usize) -> Result<Colour> {
    let find = |name: &[u8; 4]| all.iter().find(|c| c.0 == *name).map(|c| c.1);
    if let Some(&[primaries, curve, ..]) = find(b"cICP") {
        let primaries = match primaries {
            1 => color::SRGB,
            9 => color::REC_2020,
            12 => color::DISPLAY_P3,
            other => {
                return Err(Error::Unsupported(format!(
                    "PNG has colour primaries {other}, which are not supported"
                )));
            }
        };
        let curve = match curve {
            13 => Curve::Srgb,
            8 => Curve::Linear,
            16 => Curve::Pq,
            18 => Curve::Hlg,
            other => {
                return Err(Error::Unsupported(format!(
                    "PNG has transfer curve {other}, which is not supported"
                )));
            }
        };
        return Ok(Colour::with(
            curve,
            primaries,
            color::xy_to_xyz(color::D65_XY),
        ));
    }
    if let Some(profile) = icc {
        return Colour::of_icc(&profile, channels);
    }
    let number = |of: &[u8], i: usize| {
        let v = of.get(4 * i..)?.first_chunk::<4>()?;
        Some(u32::from_be_bytes(*v) as f32 / 1e5)
    };
    if find(b"sRGB").is_some() {
        return Ok(Colour::srgb());
    }
    let curve = match find(b"gAMA").and_then(|g| number(g, 0)) {
        // What programs write for sRGB.
        Some(g) if (g - 0.45455).abs() < 0.001 => Curve::Srgb,
        Some(g) if (g - 1.0).abs() < 0.001 => Curve::Linear,
        Some(g) if g > 0.01 => Curve::Power(1.0 / g),
        _ => Curve::Srgb,
    };
    let places = find(b"cHRM").and_then(|c| {
        let mut all = [[0.0; 2]; 4];
        for (i, v) in all.as_flattened_mut().iter_mut().enumerate() {
            *v = number(c, i)?;
        }
        Some(all)
    });
    Ok(match places {
        Some([white, r, g, b]) if [white, r, g, b].iter().all(|p| p[1] > 0.01) => {
            Colour::with(curve, [r, g, b], color::xy_to_xyz(white))
        }
        _ => Colour::of(curve),
    })
}

pub(super) fn read(png: &[u8], max_pixels: usize) -> Result<Picture> {
    let all: Vec<([u8; 4], &[u8])> = chunks(png).map(|(_, name, body)| (name, body)).collect();
    let find = |name: &[u8; 4]| all.iter().find(|c| c.0 == *name).map(|c| c.1);
    let header = find(b"IHDR").and_then(|h| h.first_chunk::<13>());
    let &[
        w0,
        w1,
        w2,
        w3,
        h0,
        h1,
        h2,
        h3,
        bits,
        kind,
        0,
        0,
        interlaced @ 0..=1,
    ] = header.ok_or("PNG has no header")?
    else {
        return Err("PNG header is damaged".into());
    };
    let [width, height] =
        [[w0, w1, w2, w3], [h0, h1, h2, h3]].map(|b| u32::from_be_bytes(b) as usize);
    check_size("PNG", width, height, max_pixels)?;
    let per = samples(kind).ok_or("PNG has an unknown kind of pixel")?;
    let allowed = match kind {
        0 => matches!(bits, 1 | 2 | 4 | 8 | 16),
        3 => matches!(bits, 1 | 2 | 4 | 8),
        _ => matches!(bits, 8 | 16),
    };
    if !allowed {
        return Err("PNG has samples of an unknown size".into());
    }
    let palette = find(b"PLTE").unwrap_or_default().as_chunks::<3>().0;
    if kind == 3 && palette.is_empty() {
        return Err("PNG has no palette".into());
    }
    let channels = if matches!(kind, 0 | 4) { 1 } else { 3 };
    let depth = per * usize::from(bits);
    let step = depth.div_ceil(8);
    let bytes_of = |w: usize| (w * depth).div_ceil(8);
    let passes: Vec<[usize; 6]> = match interlaced {
        0 => vec![[0, 0, 1, 1, width, height]],
        _ => PASSES
            .iter()
            .map(|&[x, y, dx, dy]| {
                let count = |n: usize, at: usize, step: usize| n.saturating_sub(at).div_ceil(step);
                [x, y, dx, dy, count(width, x, dx), count(height, y, dy)]
            })
            .filter(|p| p[4] > 0 && p[5] > 0)
            .collect(),
    };
    let need: usize = passes.iter().map(|p| (bytes_of(p[4]) + 1) * p[5]).sum();
    let parts: Vec<&[u8]> = all
        .iter()
        .filter(|c| c.0 == *b"IDAT")
        .map(|c| c.1)
        .collect();
    let packed = parts.concat();
    let mut data = inflate::zlib(&packed, need)?;
    if data.len() < need {
        return Err("PNG ends early".into());
    }
    let total = width * height * channels;
    let deep = bits == 16;
    let (mut small, mut large) = match deep {
        true => (Vec::new(), vec![0u16; total]),
        false => (vec![0u8; total], Vec::new()),
    };
    // A grey of fewer bits counts to white all the same.
    let spread = if kind == 0 && bits < 8 {
        255 / ((1 << bits) - 1)
    } else {
        1
    };
    let mut rest = &mut data[..];
    for [x0, y0, dx, dy, w, h] in passes {
        let len = bytes_of(w) + 1;
        let (own, after) = rest.split_at_mut(len * h);
        rest = after;
        let blank = vec![0; len];
        let mut above = &blank[..];
        for (j, row) in own.chunks_exact_mut(len).enumerate() {
            unfilter(row, &above[1..], step)?;
            let row = &*row;
            above = row;
            let (row, y) = (&row[1..], y0 + j * dy);
            for i in 0..w {
                let to = (y * width + x0 + i * dx) * channels;
                if deep {
                    for (c, out) in large[to..to + channels].iter_mut().enumerate() {
                        let at = (i * per + c) * 2;
                        *out = u16::from_be_bytes([row[at], row[at + 1]]);
                    }
                    continue;
                }
                let sample = |c: usize| match bits {
                    8 => row[i * per + c],
                    _ => {
                        let at = i * usize::from(bits);
                        let shift = 8 - usize::from(bits) - at % 8;
                        row[at / 8] >> shift & ((1 << bits) - 1)
                    }
                };
                let out = &mut small[to..to + channels];
                if kind == 3 {
                    // One past the palette's end is black.
                    let at = usize::from(sample(0));
                    out.copy_from_slice(palette.get(at).unwrap_or(&[0; 3]));
                } else {
                    for (c, out) in out.iter_mut().enumerate() {
                        *out = sample(c) * spread;
                    }
                }
            }
        }
    }
    let turned = super::exif(png).and_then(|tiff| {
        let ifd = tiff.ifd(tiff.first_ifd).ok()?;
        u16::try_from(tiff.uint(&ifd, ORIENTATION).ok()?).ok()
    });
    Ok(Picture {
        width,
        height,
        channels,
        samples: match deep {
            true => Samples::U16(large),
            false => Samples::U8(small),
        },
        // A palette's colours are RGB.
        colour: colour(&all, super::icc(png), channels)?,
        orientation: turned.filter(|o| (1..=8).contains(o)).unwrap_or(1),
    })
}
