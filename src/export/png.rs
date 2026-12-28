//! PNG, its rows filtered and deflated in runs side by side.

use super::{About, Upright};
use crate::{Error, Result};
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
