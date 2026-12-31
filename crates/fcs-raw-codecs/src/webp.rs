//! WebP: written by libwebp, in a container of this crate's own that has room for a profile and metadata;
//! read by image-webp.

use fcs_raw::export::{Codec, Export, Parts, Picture, Samples};
use fcs_raw::metadata::Value;
use fcs_raw::{ColorSpace, Error, IccProfile, Raw, Result, Rgb8};
use image_webp::{DecodingError, WebPDecoder};
use std::io::Cursor;

/// The most pixels to a side.
const MOST: usize = 16_383;

pub(super) fn encode(parts: &Parts, quality: Option<u8>) -> Result<Vec<u8>> {
    let (w, h) = parts.size();
    if w > MOST || h > MOST {
        return Err(Error::TooLarge(format!(
            "WebP has at most {MOST} pixels to a side"
        )));
    }
    let (Samples::Eight(all), 3) = (parts.samples(), parts.channels()) else {
        return Err(Error::Unsupported(
            "WebP has 8 bits of red, green and blue only".into(),
        ));
    };
    let failed = |what: &str| Error::Unsupported(format!("WebP: {what}"));
    let mut config = webp::WebPConfig::new().map_err(|()| failed("wrong version of libwebp"))?;
    config.thread_level = 1;
    match quality {
        None => config.lossless = 1,
        Some(quality) => {
            config.quality = quality.into();
            // Edges of strong colours keep their brightness, though their colour is coarser.
            config.use_sharp_yuv = 1;
        }
    }
    let made = webp::Encoder::from_rgb(all, w as u32, h as u32)
        .encode_advanced(&config)
        .map_err(|e| failed(&format!("{e:?}")))?;
    // Its own container has the picture alone: "RIFF", a length, "WEBP", and the chunk.
    let picture = made.get(12..).ok_or_else(|| failed("empty file"))?;

    let mut flags = 0u8;
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut add = |to: &mut Vec<u8>, flag: u8, name: &[u8; 4], body: Option<&[u8]>| {
        let Some(body) = body else { return };
        flags |= flag;
        to.extend(name);
        to.extend((body.len() as u32).to_le_bytes());
        to.extend(body);
        to.resize(to.len().next_multiple_of(2), 0);
    };
    add(&mut before, 0x20, b"ICCP", parts.icc());
    add(&mut after, 0x08, b"EXIF", parts.exif());
    add(&mut after, 0x04, b"XMP ", parts.xmp().map(str::as_bytes));
    let side = |v: usize| (v as u32 - 1).to_le_bytes();
    let (w, h) = (side(w), side(h));
    let head = [
        b"WEBPVP8X\x0A\0\0\0",
        &[flags, 0, 0, 0][..],
        &w[..3],
        &h[..3],
    ]
    .concat();
    let body = [&head[..], &before, picture, &after].concat();
    let size = u32::try_from(body.len()).map_err(|_| failed("more than 4 GiB"))?;
    Ok([b"RIFF", &size.to_le_bytes()[..], &body].concat())
}

/// Reads a WebP of at most `max_pixels` for an [`Editor`](https://docs.rs/fcs-raw) to go on from, as
/// [`fcs_raw::decode`] reads a PNG: in the colours its profile says, sRGB's if it has none, and the way
/// up its EXIF says. Opacity is left out, and an animation refused.
pub fn decode_webp(bytes: &[u8], max_pixels: usize) -> Result<Raw> {
    let failed = |e: DecodingError| Error::Damaged(format!("WebP: {e}"));
    let mut file = WebPDecoder::new(Cursor::new(bytes)).map_err(failed)?;
    let (w, h) = file.dimensions();
    let (w, h) = (w as usize, h as usize);
    if w.saturating_mul(h) > max_pixels {
        return Err(Error::TooLarge(format!("WebP of {w}x{h} pixels")));
    }
    if file.is_animated() {
        return Err(Error::Unsupported("an animated WebP is not a photo".into()));
    }
    // Profiles and EXIF beside the picture.
    file.set_memory_limit(64 << 20);
    let icc = file.icc_profile().map_err(failed)?;
    let exif = file.exif_metadata().map_err(failed)?;
    let size = file.output_buffer_size();
    let mut pixels = vec![0; size.ok_or_else(|| Error::TooLarge("WebP".into()))?];
    file.read_image(&mut pixels).map_err(failed)?;
    if file.has_alpha() {
        let own = pixels.as_chunks::<4>().0;
        pixels = own.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    }
    let image = Rgb8 {
        width: w,
        height: h,
        pixels,
    };
    let picture = match icc {
        Some(icc) => {
            let profile = IccProfile::new(&icc)?;
            Picture::device(w, h, Samples::Eight(&image.pixels), &profile)
        }
        None => Picture::rgb8(&image, ColorSpace::Srgb),
    };
    let about = exif.and_then(|exif| {
        let exif = exif.strip_prefix(b"Exif\0\0").unwrap_or(&exif);
        fcs_raw::metadata::read(exif).ok()
    });
    let orientation = about.and_then(|about| {
        let tag = about.tags.iter().find(|t| t.id == 0x112)?;
        match &tag.value {
            Value::Short(v) => v.first().copied(),
            _ => None,
        }
    });
    // fcs-raw reads a TIFF in any colours without a loss.
    let tiff = Export::new(Codec::Tiff { compress: false });
    let tiff = tiff.encode(&picture.orientation(orientation.unwrap_or(1)))?;
    fcs_raw::decode_within(&tiff, max_pixels)
}
