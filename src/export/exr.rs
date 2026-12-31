//! OpenEXR: linear light in lines of channels, packed without loss.

use super::{Data, Upright};
use crate::{Error, Result};
use miniz_oxide::deflate::compress_to_vec_zlib;
use rayon::prelude::*;

/// How many lines a packed part has: what the format calls ZIP.
const LINES: usize = 16;
const ZIP: u8 = 3;

/// The nearest half float, ties to the even one; the largest there is for more than that.
fn half(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = (bits >> 16) as u16 & 0x8000;
    let v = v.abs();
    if v >= 65504.0 {
        return sign | 0x7BFF;
    }
    // Added to a number whose last bit is a half's at that size, all below that is rounded off.
    let size = v.to_bits().max(0x3880_0000) & 0x7F80_0000;
    let step = f32::from_bits(size + (13 << 23));
    let steps = (v + step).to_bits() - step.to_bits();
    let exponent = (size >> 23) - 113;
    // One rounded up to the next size is the first of that.
    sign | ((exponent << 10) + steps) as u16
}

fn attribute(out: &mut Vec<u8>, name: &str, kind: &str, value: &[u8]) {
    for text in [name, kind] {
        out.extend(text.as_bytes());
        out.push(0);
    }
    out.extend((value.len() as i32).to_le_bytes());
    out.extend(value);
}

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// A part's bytes as ZIP packs them: every other one first, then the others, each less the one before.
fn packed(part: Vec<u8>) -> Vec<u8> {
    let first = part.iter().step_by(2);
    let all: Vec<u8> = first
        .chain(part.iter().skip(1).step_by(2))
        .copied()
        .collect();
    let last = |i: usize| all[i - 1].wrapping_sub(128);
    let less = (0..all.len()).map(|i| {
        if i == 0 {
            all[0]
        } else {
            all[i].wrapping_sub(last(i))
        }
    });
    let small = compress_to_vec_zlib(&less.collect::<Vec<_>>(), 6);
    // One that does not get smaller is stored as it is, which its length tells.
    if small.len() < part.len() {
        small
    } else {
        part
    }
}

/// `picture` with halves or whole floats.
pub(super) fn encode(picture: &Upright, halves: bool) -> Result<Vec<u8>> {
    let (Data::Light(all), Some(space)) = (&picture.data, picture.space) else {
        return Err(Error::Unsupported(
            "OpenEXR holds light: give it Picture::linear".into(),
        ));
    };
    let (width, height) = (picture.width, picture.height);
    let last = |n: usize| {
        let refused = || Error::Unsupported("OpenEXR has at most 2^31 pixels a side".into());
        i32::try_from(n - 1).map_err(|_| refused())
    };
    let window: Vec<u8> = [0, 0, last(width)?, last(height)?]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let mut out = vec![0x76, 0x2F, 0x31, 0x01, 2, 0, 0, 0];
    let mut channels = Vec::new();
    for name in *b"BGR" {
        channels.extend([name, 0]);
        // The kind, that it is not linear to the eye, and a sample for every pixel.
        for word in [if halves { 1 } else { 2 }, 0, 1, 1] {
            channels.extend(i32::to_le_bytes(word));
        }
    }
    channels.push(0);
    let [red, green, blue] = space.primaries();
    let points = [red, green, blue, space.white()];
    attribute(&mut out, "channels", "chlist", &channels);
    attribute(
        &mut out,
        "chromaticities",
        "chromaticities",
        &floats(points.as_flattened()),
    );
    attribute(&mut out, "compression", "compression", &[ZIP]);
    attribute(&mut out, "dataWindow", "box2i", &window);
    attribute(&mut out, "displayWindow", "box2i", &window);
    attribute(&mut out, "lineOrder", "lineOrder", &[0]);
    attribute(&mut out, "pixelAspectRatio", "float", &floats(&[1.0]));
    attribute(&mut out, "screenWindowCenter", "v2f", &floats(&[0.0; 2]));
    attribute(&mut out, "screenWindowWidth", "float", &floats(&[1.0]));
    out.push(0);

    let parts: Vec<Vec<u8>> = all
        .par_chunks(LINES * width * 3)
        .map(|rows| {
            let mut part = Vec::with_capacity(rows.len() * if halves { 2 } else { 4 });
            for row in rows.as_chunks::<3>().0.chunks(width) {
                for c in [2, 1, 0] {
                    match halves {
                        true => part.extend(row.iter().flat_map(|p| half(p[c]).to_le_bytes())),
                        false => part.extend(row.iter().flat_map(|p| p[c].to_le_bytes())),
                    }
                }
            }
            packed(part)
        })
        .collect();
    let mut at = (out.len() + parts.len() * 8) as u64;
    for part in &parts {
        out.extend(at.to_le_bytes());
        at += part.len() as u64 + 8;
    }
    for (i, part) in parts.iter().enumerate() {
        out.extend(((i * LINES) as i32).to_le_bytes());
        out.extend((part.len() as i32).to_le_bytes());
        out.extend(part);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    fn whole(half: u16) -> f32 {
        let (exponent, part) = (i32::from(half >> 10 & 31), f32::from(half & 0x3FF));
        let size = match exponent {
            0 => part * 2f32.powi(-24),
            _ => (1.0 + part / 1024.0) * 2f32.powi(exponent - 15),
        };
        if half >> 15 == 1 { -size } else { size }
    }

    /// Every half comes back, and what is between two goes to the nearer, or to the even one.
    #[gtest]
    fn halves_are_the_nearest_there_are() {
        for bits in 0..0x7BFFu16 {
            let (low, high) = (whole(bits), whole(bits + 1));
            assert_eq!(half(low), bits);
            assert_eq!(half(-low), bits | 0x8000);
            let middle = (low + high) / 2.0;
            assert_eq!(half(middle), bits + (bits & 1), "{middle}");
            assert_eq!(half(middle.next_down()), bits, "{middle}");
            assert_eq!(half(middle.next_up()), bits + 1, "{middle}");
        }
        expect_that!([65504.0, 1e9, f32::INFINITY].map(half), eq([0x7BFF; 3]));
        expect_that!(half(1e-30), eq(0));
    }
}
