//! PNG, its rows filtered and deflated in runs side by side.

use super::{About, Data, Upright};
use crate::develop::hdr;
use crate::{ColorSpace, Error, Result};
use miniz_oxide::DataFormat;
use miniz_oxide::deflate::compress_to_vec_zlib;
use miniz_oxide::deflate::core::{CompressorOxide, TDEFLFlush, TDEFLStatus, compress_to_output};
use rayon::prelude::*;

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

fn crc(parts: &[&[u8]]) -> u32 {
    let step = |crc: u32, b: &u8| CRC[usize::from(crc as u8 ^ b)] ^ (crc >> 8);
    !parts.iter().copied().flatten().fold(u32::MAX, step)
}

fn chunk(out: &mut Vec<u8>, name: &[u8; 4], parts: &[&[u8]]) -> Result<()> {
    let body = parts.concat();
    let len = u32::try_from(body.len()).ok().filter(|&n| n < 1 << 31);
    let len = len.ok_or_else(|| Error::TooLarge("PNG chunk would pass 2 GiB".into()))?;
    out.extend(len.to_be_bytes());
    out.extend(name);
    out.extend(&body);
    out.extend(crc(&[name, &body]).to_be_bytes());
    Ok(())
}

/// PNG's guess at `a` from its left, upper and upper left neighbours: the nearest to
/// left + up - corner.
fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let [a, b, c] = [left, up, corner].map(i32::from);
    let far = |v: i32| (a + b - c - v).abs();
    match () {
        _ if far(a) <= far(b) && far(a) <= far(c) => left,
        _ if far(b) <= far(c) => up,
        _ => corner,
    }
}

/// Adds `row` to `out`, by the filter that leaves the least, as the PNG standard advises. `step`
/// is the bytes of a pixel.
fn filter(row: &[u8], above: &[u8], step: usize, out: &mut Vec<u8>) {
    let left = |i: usize| i.checked_sub(step).map_or(0, |i| row[i]);
    let corner = |i: usize| i.checked_sub(step).map_or(0, |i| above[i]);
    let mean = |i: usize| ((u16::from(left(i)) + u16::from(above[i])) / 2) as u8;
    let mut best = (u64::MAX, 0, Vec::new());
    for kind in 0..5 {
        let line: Vec<u8> = match kind {
            0 => row.to_vec(),
            1 => (0..row.len())
                .map(|i| row[i].wrapping_sub(left(i)))
                .collect(),
            2 => row
                .iter()
                .zip(above)
                .map(|(a, b)| a.wrapping_sub(*b))
                .collect(),
            3 => (0..row.len())
                .map(|i| row[i].wrapping_sub(mean(i)))
                .collect(),
            _ => (0..row.len())
                .map(|i| row[i].wrapping_sub(paeth(left(i), above[i], corner(i))))
                .collect(),
        };
        let sum = line
            .iter()
            .map(|&v| u64::from((v as i8).unsigned_abs()))
            .sum();
        if sum < best.0 {
            best = (sum, kind, line);
        }
    }
    out.push(best.1);
    out.extend(best.2);
}

fn adler(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    // The most bytes whose sums fit in 32 bits.
    for run in data.chunks(5552) {
        for &v in run {
            a += u32::from(v);
            b += a;
        }
        (a, b) = (a % 65521, b % 65521);
    }
    b << 16 | a
}

/// Adler-32 of two runs of bytes on end, from that of each and the second's length.
fn joined(first: u32, second: u32, len: usize) -> u32 {
    const BASE: u64 = 65521;
    let split = |v: u32| (u64::from(v & 0xFFFF), u64::from(v >> 16));
    let ((a1, b1), (a2, b2)) = (split(first), split(second));
    let len = len as u64 % BASE;
    let a = (a1 + a2 + BASE - 1) % BASE;
    let b = (b1 + b2 + len * (a1 + BASE - 1)) % BASE;
    (b as u32) << 16 | a as u32
}

/// `data` deflated so that another run can follow it, unless it is the `last`.
fn deflated(data: &[u8], last: bool) -> Result<Vec<u8>> {
    let mut state = CompressorOxide::default();
    state.set_format_and_level(DataFormat::Raw, 6);
    let mut out = Vec::with_capacity(data.len() / 2);
    let flush = if last {
        TDEFLFlush::Finish
    } else {
        TDEFLFlush::Sync
    };
    let (status, read) = compress_to_output(&mut state, data, flush, |part| {
        out.extend_from_slice(part);
        true
    });
    let whole = read == data.len() && (status == TDEFLStatus::Done) == last;
    let good = matches!(status, TDEFLStatus::Okay | TDEFLStatus::Done);
    (whole && good)
        .then_some(out)
        .ok_or_else(|| "PNG could not be deflated".into())
}

/// The brightest pixel of a PQ picture and the mean of all, by the brightest of a pixel's three
/// parts, in cd/m²: CTA-861.3's MaxCLL and MaxFALL.
fn brightness(picture: &Upright) -> Option<(f64, f64)> {
    let (Some(ColorSpace::Rec2100Pq), Data::Sixteen(all)) = (picture.space, &picture.data) else {
        return None;
    };
    let light = |v: u16| f64::from(hdr::from_pq(f32::from(v) / 65535.0) * hdr::WHITE);
    let most = |p: &[u16; 3]| p[0].max(p[1]).max(p[2]);
    let pixels = all.as_chunks::<3>().0;
    let mut counts = vec![0u64; 1 << 16];
    pixels
        .iter()
        .for_each(|p| counts[usize::from(most(p))] += 1);
    let top = counts.iter().rposition(|&n| n > 0)?;
    let sum: f64 = (0..=u16::MAX)
        .zip(&counts)
        .map(|(v, &n)| light(v) * n as f64)
        .sum();
    Some((light(top as u16), sum / pixels.len() as f64))
}

pub(super) fn encode(picture: &Upright, about: About) -> Result<Vec<u8>> {
    let kind = match picture.channels {
        1 => 0,
        3 => 2,
        _ => return Err(Error::Unsupported("PNG has no inks: use TIFF".into())),
    };
    let size = |v: usize| {
        let v = u32::try_from(v).ok().filter(|&v| v < 1 << 31);
        v.ok_or_else(|| Error::TooLarge("PNG has at most 2^31 pixels a side".into()))
    };
    let (width, height) = (size(picture.width)?, size(picture.height)?);
    let mut out = b"\x89PNG\r\n\x1A\n".to_vec();
    let head = [
        &width.to_be_bytes()[..],
        &height.to_be_bytes(),
        &[picture.bits(), kind, 0, 0, 0],
    ];
    chunk(&mut out, b"IHDR", &head)?;
    let curve = match picture.space {
        Some(ColorSpace::Rec2100Pq) => Some(16),
        Some(ColorSpace::Rec2100Hlg) => Some(18),
        _ => None,
    };
    if let Some(curve) = curve {
        // BT.2020's primaries, the curve, RGB, and all of the range: before the profile, which it
        // counts more than.
        chunk(&mut out, b"cICP", &[&[9, curve, 0, 1]])?;
    }
    if let Some((most, mean)) = brightness(picture) {
        // In ten thousandths of a cd/m².
        let [most, mean] = [most, mean].map(|v| ((v * 1e4) as u32).to_be_bytes());
        chunk(&mut out, b"cLLI", &[&most, &mean])?;
    }
    if let Some(icc) = about.icc {
        let packed = compress_to_vec_zlib(icc, 9);
        chunk(&mut out, b"iCCP", &[b"ICC profile\0\0", &packed])?;
    }
    if let Some(exif) = about.exif()? {
        chunk(&mut out, b"eXIf", &[&exif])?;
    }
    if let Some(xmp) = &about.xmp {
        // Not compressed, and of no language.
        chunk(
            &mut out,
            b"iTXt",
            &[b"XML:com.adobe.xmp\0\0\0\0\0", xmp.as_bytes()],
        )?;
    }
    let step = picture.channels * usize::from(picture.bits() / 8);
    let runs = picture.runs();
    let parts: Result<Vec<(Vec<u8>, u32, usize)>> = (runs.par_iter().enumerate())
        .map(|(i, rows)| {
            let row = |y| picture.row(y, u16::to_be_bytes);
            let mut above = match rows.start {
                0 => vec![0; picture.width * step].into(),
                y => row(y - 1),
            };
            let mut lines = Vec::with_capacity(rows.len() * (picture.width * step + 1));
            for y in rows.clone() {
                let line = row(y);
                filter(&line, &above, step, &mut lines);
                above = line;
            }
            let packed = deflated(&lines, i + 1 == runs.len())?;
            Ok((packed, adler(&lines), lines.len()))
        })
        .collect();
    let mut sum = 1;
    for (i, (mut packed, part, len)) in parts?.into_iter().enumerate() {
        sum = joined(sum, part, len);
        if i + 1 == runs.len() {
            packed.extend(sum.to_be_bytes());
        }
        // The two bytes a zlib stream starts with.
        let head: &[u8] = if i == 0 { &[0x78, 0x9C] } else { &[] };
        chunk(&mut out, b"IDAT", &[head, &packed])?;
    }
    chunk(&mut out, b"IEND", &[])?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    #[gtest]
    fn the_nearest_neighbour_is_guessed() {
        // The standard's order: left, then up, then the corner.
        for (left, up, corner, is) in [
            (5, 9, 5, 9),
            (9, 5, 5, 9),
            (7, 7, 7, 7),
            (10, 20, 15, 15),
            (10, 14, 12, 12),
            (10, 13, 12, 10),
            (13, 10, 12, 10),
            (0, 255, 128, 128),
            (4, 4, 0, 4),
            (3, 8, 7, 3),
            (8, 3, 7, 3),
        ] {
            expect_that!(paeth(left, up, corner), eq(is), "{left} {up} {corner}");
        }
    }

    /// Each row goes by the filter that leaves nothing of it but its first pixel.
    #[gtest]
    fn a_row_takes_the_filter_that_leaves_least() {
        let kind = |row: &[u8], above: &[u8]| {
            let mut out = Vec::new();
            filter(row, above, 1, &mut out);
            (out[0], out[1..].to_vec())
        };
        expect_that!(kind(&[0, 1, 0, 1], &[90; 4]), eq(&(0, vec![0, 1, 0, 1])));
        expect_that!(kind(&[9, 9, 9, 9], &[90; 4]), eq(&(1, vec![9, 0, 0, 0])));
        expect_that!(kind(&[9, 70, 9, 70], &[9, 70, 9, 70]), eq(&(2, vec![0; 4])));
        // The mean of what is left and above, rounded down.
        let above = [100, 21, 180, 41];
        let mut row = [50u8; 4];
        for i in 1..4 {
            row[i] = ((u16::from(row[i - 1]) + u16::from(above[i])) / 2) as u8;
        }
        expect_that!(kind(&row, &above), eq(&(3, vec![0; 4])));
    }

    /// Sums of parts, joined, are the sum of the whole, by the formula of RFC 1950.
    #[gtest]
    fn sums_join() {
        expect_that!(adler(b"Wikipedia"), eq(0x11E6_0398));
        let all: Vec<u8> = (0..200_000u32)
            .map(|i| (i * 7 % 251) as u8 | 0x80)
            .collect();
        let slow = all.iter().fold((1u32, 0u32), |(a, b), &v| {
            let a = (a + u32::from(v)) % 65521;
            (a, (a + b) % 65521)
        });
        expect_that!(adler(&all), eq(slow.1 << 16 | slow.0));
        for at in [0, 1, 65_521, 100_000, 134_478, 200_000] {
            let (one, two) = all.split_at(at);
            expect_that!(
                joined(adler(one), adler(two), two.len()),
                eq(adler(&all)),
                "{at}"
            );
        }
    }

    /// The mean is of pixels, however many of them are alike.
    #[gtest]
    fn a_pictures_light_is_its_brightest_and_the_mean() {
        let level = |light: f32| (hdr::pq(light / hdr::WHITE) * 65535.0).round() as u16;
        let (low, high) = (level(100.0), level(1000.0));
        let pixels = [[low; 3], [low, 0, 0], [0, low, 0], [0, 0, high]].concat();
        let picture = Upright {
            width: 4,
            height: 1,
            channels: 3,
            data: Data::Sixteen(pixels.into()),
            space: Some(ColorSpace::Rec2100Pq),
        };
        let (most, mean) = brightness(&picture).unwrap();
        expect_that!(most, near(1000.0, 1.0));
        expect_that!(mean, near(325.0, 1.0));
    }

    /// The standard's sides have 31 bits.
    #[gtest]
    fn a_side_of_2_to_the_31_is_too_long() {
        for (width, height) in [(1 << 31, 1), (1, 1 << 31)] {
            let picture = Upright {
                width,
                height,
                channels: 3,
                data: super::super::Data::Eight(vec![].into()),
                space: None,
            };
            let about = About {
                tags: Default::default(),
                xmp: None,
                icc: None,
            };
            expect_that!(encode(&picture, about), err(pat!(Error::TooLarge(_))));
        }
    }
}
