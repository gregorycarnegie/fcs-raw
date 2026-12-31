//! Finished pictures in files that keep them exactly, for the editor to go on from: PNG, TIFF and
//! JPEG XL, of 8 and 16 bits a sample and of floats.
//!
//! They come back as linear light of sRGB's primaries. What an ICC profile of a larger space holds
//! past those stays, as numbers under 0 and over 1. Opacity is left out: a pixel's colour is taken
//! as it is stored.

#[cfg(feature = "jxl")]
mod jxl;
mod png;
mod profile;
mod tiff;

#[cfg(feature = "metadata")]
pub(crate) use png::chunk;
pub(crate) use png::chunks;
#[cfg(feature = "export")]
pub(crate) use png::paeth;

use crate::camera;
use crate::camera::canon::cr3::boxes;
use crate::codecs::inflate;
use crate::develop::color::{self, Matrix};
use crate::develop::hdr;
use crate::tiff::Tiff;
use crate::{Error, Raw, Result, Rgb8, rendered};
use profile::{Colour, Curve};
use rayon::prelude::*;
use std::borrow::Cow;

/// A PNG file.
pub(crate) fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

/// A JPEG XL file: boxes, or the stream alone. The stream's own mark is two bytes long, which
/// samples without a header may start with too.
pub(crate) fn is_jxl(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n") || bytes.starts_with(&[0xff, 0x0a])
}

/// A TIFF that is a finished picture, not a camera's RAW: some of those hold a finished one before
/// their samples (the EOS-1D's), so one that names a camera is only finished if no camera's decoder
/// finds samples in it.
pub(crate) fn is_finished_tiff(bytes: &[u8]) -> bool {
    // Canon's CR2 has its name here, and Panasonic's and others a number of their own before.
    let plain = matches!(bytes.get(2..4), Some([42, 0] | [0, 42]));
    if !plain || bytes.get(8..10) == Some(b"CR") {
        return false;
    }
    let Some(tiff) = Tiff::new(bytes) else {
        return false;
    };
    let ifds = camera::chain(&tiff).and_then(|chain| camera::with_subs(&tiff, &chain));
    let ifds = ifds.unwrap_or_default();
    // A limit of none asks only whether there are any: see `inspect`.
    let refused = || {
        matches!(
            camera::decode_within(bytes, 0),
            Err(Error::Unrecognized(_) | Error::Unsupported(_) | Error::Damaged(_))
        )
    };
    tiff::is_finished(&tiff, &ifds) && (!tiff::names_camera(&tiff, &ifds) || refused())
}

/// What a PNG's keyword for XMP is, by Adobe.
pub(crate) const PNG_XMP: &[u8] = b"XML:com.adobe.xmp\0";

/// The EXIF of a PNG or a JPEG XL.
pub(crate) fn exif(bytes: &[u8]) -> Option<Tiff<'_>> {
    if is_png(bytes) {
        let found = chunks(bytes).find(|(_, name, _)| name == b"eXIf");
        return Tiff::new(found?.2);
    }
    // A stream alone has no room for any.
    let mut held = boxes(bytes).filter(|_| is_jxl(bytes));
    let held = held.find(|(name, _)| name == b"Exif")?.1;
    let (skip, rest) = held.split_first_chunk::<4>()?;
    Tiff::new(rest.get(u32::from_be_bytes(*skip) as usize..)?)
}

/// The XMP of a PNG or a JPEG XL.
pub(crate) fn xmp(bytes: &[u8]) -> Option<Cow<'_, [u8]>> {
    if is_png(bytes) {
        let mut texts = chunks(bytes).filter(|(_, name, _)| name == b"iTXt");
        let text = texts.find_map(|(_, _, body)| body.strip_prefix(PNG_XMP))?;
        // Whether and how it is packed, then a language and a keyword in it.
        let ([packed, _], rest) = text.split_first_chunk::<2>()?;
        let mut parts = rest.splitn(3, |&b| b == 0);
        let text = parts.nth(2)?;
        return match packed {
            0 => Some(Cow::Borrowed(text)),
            _ => inflate::zlib(text, 64 << 20).ok().map(Cow::Owned),
        };
    }
    let mut held = boxes(bytes).filter(|_| is_jxl(bytes));
    held.find(|(name, _)| name == b"xml ")
        .map(|(_, text)| Cow::Borrowed(text))
}

/// The ICC profile of a PNG.
pub(crate) fn icc(png: &[u8]) -> Option<Vec<u8>> {
    let profile = chunks(png).find(|(_, name, _)| name == b"iCCP")?.2;
    let name = profile.iter().take(80).position(|&b| b == 0)?;
    inflate::zlib(profile.get(name + 2..)?, 16 << 20).ok()
}

/// Samples as a file has them.
enum Samples {
    U8(Vec<u8>),
    U16(Vec<u16>),
    /// Of floats 1 is white, and there may be more.
    F32(Vec<f32>),
}

/// A picture as a file has it.
struct Picture {
    width: usize,
    height: usize,
    /// 1 for grey, 3 for red, green and blue.
    channels: usize,
    samples: Samples,
    colour: Colour,
    orientation: u16,
}

pub(crate) fn png(bytes: &[u8], max_pixels: usize) -> Result<Raw> {
    png::read(bytes, max_pixels)?.raw()
}

pub(crate) fn tiff(bytes: &[u8], max_pixels: usize) -> Result<Raw> {
    tiff::read(bytes, max_pixels)?.raw()
}

#[cfg(feature = "jxl")]
pub(crate) fn jxl(bytes: &[u8], max_pixels: usize) -> Result<Raw> {
    jxl::read(bytes, max_pixels)?.raw()
}

#[cfg(not(feature = "jxl"))]
pub(crate) fn jxl(_: &[u8], _: usize) -> Result<Raw> {
    Err(Error::Unsupported(
        "this program was built without JPEG XL (fcs-raw's `jxl` feature)".into(),
    ))
}

/// Refuses a picture of no size, or of more than `max_pixels`.
fn check_size(what: &str, w: usize, h: usize, max_pixels: usize) -> Result<()> {
    let most = u32::MAX as usize;
    match w == 0 || h == 0 || w > most || h > most || w.saturating_mul(h) > max_pixels {
        true => Err(Error::size(what, w, h, max_pixels)),
        false => Ok(()),
    }
}

impl Picture {
    /// This picture as light that develops back to it.
    fn raw(self) -> Result<Raw> {
        let (width, height, channels) = (self.width, self.height, self.channels);
        let plain = self.colour.is_srgb();
        if let (Samples::U8(samples), true) = (&self.samples, plain) {
            // Exactly, as a JPEG's.
            let pixels = match channels {
                3 => samples.clone(),
                _ => samples.iter().flat_map(|&v| [v; 3]).collect(),
            };
            let rgb = Rgb8 {
                width,
                height,
                pixels,
            };
            return Ok(rendered::linear(&rgb, self.orientation));
        }
        let Colour { curves, to_srgb } = &self.colour;
        let table = |most: u32| -> Vec<Vec<f32>> {
            let of = |c: &Curve| {
                (0..=most)
                    .map(|v| c.light(v as f32 / most as f32))
                    .collect()
            };
            // Most have one curve for all three.
            match curves[1..].iter().all(|c| *c == curves[0]) {
                true => vec![of(&curves[0])],
                false => curves.iter().map(of).collect(),
            }
        };
        let hlg = curves[0] == Curve::Hlg;
        let finish = |light: [f32; 3]| {
            let light = if hlg { hdr::from_hlg(light) } else { light };
            let light = to_srgb.as_ref().map_or(light, |m| color::apply(m, light));
            // Counted as a sensor's samples are.
            light.map(|v| if v.is_nan() { 0.0 } else { v * 65535.0 })
        };
        let looked = |tables: &[Vec<f32>], at: usize, c: usize| tables[c.min(tables.len() - 1)][at];
        fn each<T: Sync>(
            samples: &[T],
            n: usize,
            of: impl Fn(&[T]) -> [f32; 3] + Sync,
        ) -> Vec<f32> {
            const RUN: usize = 1 << 12;
            let mut out = vec![0.0; samples.len() / n * 3];
            let runs = out.par_chunks_mut(3 * RUN).zip(samples.par_chunks(n * RUN));
            runs.for_each(|(out, samples)| {
                for (out, p) in out
                    .as_chunks_mut::<3>()
                    .0
                    .iter_mut()
                    .zip(samples.chunks_exact(n))
                {
                    *out = of(p);
                }
            });
            out
        }
        // Grey's one sample stands for all three.
        let from = |c: usize| if channels == 3 { c } else { 0 };
        let floats = match &self.samples {
            Samples::U8(s) => {
                let t = table(255);
                each(s, channels, |p| {
                    finish([0, 1, 2].map(|c| looked(&t, p[from(c)].into(), c)))
                })
            }
            Samples::U16(s) => {
                let t = table(65535);
                each(s, channels, |p| {
                    finish([0, 1, 2].map(|c| looked(&t, p[from(c)].into(), c)))
                })
            }
            Samples::F32(s) => each(s, channels, |p| {
                finish([0, 1, 2].map(|c| curves[c].light(p[from(c)])))
            }),
        };
        if floats.len() != width * height * 3 {
            return Err("picture has too few samples for its size".into());
        }
        let blank = Rgb8 {
            width,
            height,
            pixels: Vec::new(),
        };
        let level = |v: &f32| (v + 0.5).clamp(0.0, 65535.0) as u16;
        Ok(Raw {
            data: floats.par_iter().map(level).collect(),
            floats: Some(floats),
            ..rendered::linear(&blank, self.orientation)
        })
    }
}

/// From light of `primaries` under `white` to sRGB's under D65.
fn to_srgb(primaries: [[f32; 2]; 3], white: [f32; 3]) -> Matrix {
    let own = color::xyz_from_rgb(primaries, white);
    srgb_of_xyz(&own, white)
}

/// From what `to_xyz`, under `white`, starts from to sRGB's linear light.
fn srgb_of_xyz(to_xyz: &Matrix, white: [f32; 3]) -> Matrix {
    let to_d65 = color::mul(&color::adapt(white, color::D65), to_xyz);
    let from_xyz = color::inverse(&color::XYZ_FROM_SRGB).unwrap_or(color::IDENTITY);
    color::mul(&from_xyz, &to_d65)
}

#[cfg(test)]
mod tests;
