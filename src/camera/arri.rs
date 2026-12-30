//! ARRI's ARRIRAW (.ari): a 4096-byte little-endian header, then the sensor's samples, 12
//! bits packed least significant first. No preview and no colour matrix: the header's white
//! balance gains stand for the camera's white.

use crate::camera::{self, Image, Packing, White};
use crate::{Cfa, Error, Raw, Result, Shot, shot};

const MAGIC: &[u8] = b"ARRI\x12\x34\x56\x78";
const WIDTH: usize = 20;
const HEIGHT: usize = 24;
const DATA_OFFSET: usize = 68;
const DATA_LENGTH: usize = 72;
/// Red, green and blue gains, as `f32`.
const GAINS: usize = 100;
const BLACK: usize = 120;
/// The filter's four colours as letters, in a little-endian word (`RGGB` reads as BGGR).
const PATTERN: usize = 316;
/// Two binary-coded decimal digits a byte: day, month, year and century, then a frame, second,
/// minute and hour. The sample file's agree with the date in its reel's name.
const DATE: usize = 380;
/// The exposure in microseconds: the sample's is that of its shutter angle and frame rate, which
/// follow it.
const EXPOSURE: usize = 396;
/// The camera's name, `ARRI` first.
const CAMERA: usize = 760;

pub(crate) fn is_ari(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// What the header says of the shot. Not the ISO, f-number and lens: the one sample file gives
/// no way to tell where they are.
pub(crate) fn shot(bytes: &[u8]) -> Shot {
    let name = bytes.get(CAMERA..CAMERA + 32).map(crate::metadata::latin);
    let name = name.filter(|n| n.starts_with("ARRI "));
    let date = bytes.get(DATE..DATE + 8).and_then(|b| {
        let [day, month, year, century, _, second, minute, hour] = b else {
            return None;
        };
        shot::date(&format!(
            "{century:02x}{year:02x}:{month:02x}:{day:02x} {hour:02x}:{minute:02x}:{second:02x}"
        ))
    });
    let microseconds = le32(bytes, EXPOSURE).filter(|&v| v != u32::MAX);
    Shot {
        make: Some("ARRI".into()),
        model: name.map(|n| n["ARRI ".len()..].trim().to_owned()),
        shutter: microseconds.map(|v| f64::from(v) / 1e6),
        taken: date,
        ..Shot::default()
    }
}

pub(crate) fn decode_within(bytes: &[u8], max_pixels: usize) -> Result<Raw> {
    let bad = || "ARRIRAW header is damaged";
    let field = |at| le32(bytes, at).map(|v| v as usize).ok_or_else(bad);
    let (w, h) = (field(WIDTH)?, field(HEIGHT)?);
    if w == 0 || h == 0 || !w.is_multiple_of(2) || w.saturating_mul(h) > max_pixels {
        return Err(Error::size("ARRIRAW", w, h, max_pixels));
    }
    let (at, len) = (field(DATA_OFFSET)?, field(DATA_LENGTH)?);
    if len != w * h * 3 / 2 {
        return Err(Error::Unsupported(
            "ARRIRAW sample layout is not supported yet".into(),
        ));
    }
    let samples = bytes.get(at..).ok_or_else(bad)?;
    let data = camera::unpack_as(samples, w, h, 12, Packing::Lsb, w * 3 / 2, "ARRI")?;
    let mut pattern = [0u8; 4];
    for (i, c) in bytes
        .get(PATTERN..PATTERN + 4)
        .ok_or_else(bad)?
        .iter()
        .rev()
        .enumerate()
    {
        pattern[i] = match c {
            b'R' => 0,
            b'G' => 1,
            b'B' => 2,
            _ => {
                return Err(Error::Unsupported(
                    "ARRIRAW filter pattern is not supported".into(),
                ));
            }
        };
    }
    let black = field(BLACK)? as f32;
    let full = (0, 0, w as u32, h as u32);
    let image = Image {
        width: w,
        height: h,
        data,
        cfa: Some(Cfa::bayer(pattern)),
        hint: None,
        area: full,
        crop: full,
        black: Some([black; 4]),
        white: White::Stated(4095.0),
    };
    let mut raw = camera::finish(image, &[], 1);
    let gain = |k: usize| le32(bytes, GAINS + 4 * k).map(f32::from_bits);
    if let (Some(r), Some(g), Some(b)) = (gain(0), gain(1), gain(2))
        && [r, g, b].iter().all(|v| v.is_finite() && *v > 0.0)
    {
        let neutral = [g / r, 1.0, g / b];
        let top = neutral.iter().copied().fold(0.0, f32::max);
        raw.neutral = neutral.map(|n| n / top);
    }
    Ok(raw)
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) fn fuzz_seeds() -> Vec<(&'static str, Vec<u8>)> {
        vec![("arri.ari", file(6, 4, 36))]
    }

    use super::*;
    use googletest::prelude::*;

    /// An ARRIRAW file of `w` x `h` samples, each pair `0xABC, 0x123`.
    fn file(w: u32, h: u32, length: u32) -> Vec<u8> {
        let mut out = vec![0u8; 4096];
        out[..8].copy_from_slice(MAGIC);
        for (at, v) in [
            (WIDTH, w),
            (HEIGHT, h),
            (DATA_OFFSET, 4096),
            (DATA_LENGTH, length),
        ] {
            out[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        out[BLACK..BLACK + 4].copy_from_slice(&256u32.to_le_bytes());
        for (k, g) in [2.0f32, 1.0, 4.0].iter().enumerate() {
            out[GAINS + 4 * k..][..4].copy_from_slice(&g.to_bits().to_le_bytes());
        }
        out[PATTERN..PATTERN + 4].copy_from_slice(b"RGGB");
        for _ in 0..(w * h / 2) {
            out.extend([0xBC, 0x3A, 0x12]);
        }
        out
    }

    #[gtest]
    fn unpacks_twelve_bit_samples_least_significant_first() {
        let raw = decode_within(&file(6, 4, 36), 1 << 20).unwrap();
        expect_that!((raw.width, raw.height), eq((6, 4)));
        expect_that!(raw.data[..4], eq([0xABC, 0x123, 0xABC, 0x123]));
        // The pattern word, read little-endian, is BGGR.
        expect_that!(raw.cfa, some(eq(Cfa::bayer([2, 1, 1, 0]))));
        expect_that!(raw.black.levels, eq(&vec![256.0f32; 4]));
        // The camera's white from gains 2, 1, 4.
        expect_that!(raw.neutral, eq([1.0, 2.0, 0.5].map(|n| n / 2.0)));
    }

    #[gtest]
    fn the_header_says_when_and_by_what() {
        let mut ari = file(6, 4, 36);
        ari[DATE..DATE + 8].copy_from_slice(&[0x22, 0x07, 0x19, 0x20, 0, 0x37, 0x11, 0x16]);
        ari[EXPOSURE..EXPOSURE + 4].copy_from_slice(&20_000u32.to_le_bytes());
        ari[CAMERA..CAMERA + 16].copy_from_slice(b"ARRI ALEXA Mini\0");
        let shot = Shot::of(&ari);
        expect_that!(shot.make.as_deref(), some(eq("ARRI")));
        expect_that!(shot.model.as_deref(), some(eq("ALEXA Mini")));
        expect_that!(shot.shutter, some(eq(0.02)));
        expect_that!(shot.taken.as_deref(), some(eq("2019-07-22T16:11:37")));
        // Unset, and cut short.
        ari[DATE..DATE + 8].fill(0xFF);
        ari[EXPOSURE..EXPOSURE + 4].fill(0xFF);
        let shot = Shot::of(&ari);
        expect_that!((shot.shutter, shot.taken), eq(&(None, None)));
        expect_that!(Shot::of(&ari[..16]).model, none());
    }

    #[gtest]
    fn refuses_other_layouts_and_short_data() {
        expect_that!(decode_within(&file(6, 4, 48), 1 << 20), err(anything()));
        expect_that!(
            decode_within(&file(6, 4, 36)[..4120], 1 << 20),
            err(anything())
        );
        expect_that!(decode_within(&file(6, 4, 36), 20), err(anything()));
        expect_that!(decode_within(MAGIC, 1 << 20), err(anything()));
    }

    #[gtest]
    fn a_picture_without_width_or_height_is_refused() {
        for (w, h) in [(0, 4), (6, 0)] {
            let error = decode_within(&file(w, h, 0), 1 << 20).unwrap_err();
            let said = format!("ARRIRAW has unsupported size {w}x{h}");
            expect_that!(error, eq(&Error::Damaged(said)));
        }
    }

    #[gtest]
    fn gains_that_are_no_gains_leave_the_balance_alone() {
        let neutral = |gains: [f32; 3]| {
            let mut ari = file(6, 4, 36);
            for (k, g) in gains.iter().enumerate() {
                ari[GAINS + 4 * k..][..4].copy_from_slice(&g.to_le_bytes());
            }
            decode_within(&ari, 1 << 20).unwrap().neutral
        };
        expect_that!(neutral([0.5, 1.0, 4.0]), eq([1.0, 0.5, 0.125]));
        for bad in [0.0, -2.0, f32::INFINITY, f32::NAN] {
            expect_that!(neutral([bad, 1.0, 4.0]), eq([1.0; 3]));
        }
    }
}
