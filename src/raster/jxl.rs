//! JPEG XL, lossless or not, by `jxl-oxide`.

use super::profile::{Colour, Curve};
use super::{Picture, Samples, check_size};
use crate::{Error, Result};
use jxl_oxide::{AllocTracker, EnumColourEncoding, JxlImage, RenderingIntent};

pub(super) fn read(bytes: &[u8], max_pixels: usize) -> Result<Picture> {
    let failed = |e: Box<dyn std::error::Error + Send + Sync>| {
        Error::Damaged(format!("JPEG XL does not decode: {e}"))
    };
    // A few bytes can declare a picture of gigabytes: its header comes first, in little room.
    let open = |limit: usize| {
        let tracker = AllocTracker::with_limit(limit);
        let image = JxlImage::builder().alloc_tracker(tracker);
        image.read(bytes).map_err(failed)
    };
    let sized = |image: &JxlImage| (image.width() as usize, image.height() as usize);
    let (width, height) = sized(&open(1 << 26)?);
    check_size("JPEG XL", width, height, max_pixels)?;
    let mut image = open((width * height).saturating_mul(256).saturating_add(1 << 26))?;
    // `hdr_type` panics on a file that has a colour profile of no bytes.
    let encoding = &image.image_header().metadata.colour_encoding;
    if encoding.want_icc() && image.original_icc().is_none() {
        return Err("JPEG XL has an empty colour profile".into());
    }
    if image.hdr_type().is_some() {
        return Err(Error::Unsupported(
            "JPEG XL for HDR displays is not supported".into(),
        ));
    }
    let own = image.image_header().metadata.xyb_encoded;
    let icc = image.original_icc().filter(|_| !own).map(<[u8]>::to_vec);
    if icc.is_none() {
        image.request_color_encoding(EnumColourEncoding::srgb_linear(RenderingIntent::Relative));
    }
    let frame = image.render_frame(0).map_err(failed)?;
    // Turned as the file says already, and without opacity.
    let mut stream = frame.stream_no_alpha();
    let channels = stream.channels() as usize;
    let size = (stream.width() as usize, stream.height() as usize);
    if !matches!(channels, 1 | 3) || size != (width, height) {
        return Err(Error::Unsupported(
            "JPEG XL is neither grey nor red, green and blue".into(),
        ));
    }
    let mut samples = vec![0.0f32; width * height * channels];
    if stream.write_to_buffer(&mut samples) != samples.len() {
        return Err("JPEG XL ends early".into());
    }
    let colour = match icc {
        Some(icc) => Colour::of_icc(&icc, channels)?,
        None => Colour::of(Curve::Linear),
    };
    Ok(Picture {
        width,
        height,
        channels,
        samples: Samples::F32(samples),
        colour,
        orientation: 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the fuzzer found it: this took the whole program down.
    #[test]
    fn a_colour_profile_of_no_bytes_is_damage() {
        let mark = b"ASRI\x12\x34\x56\x78\x23\x97\x17";
        let mut file = vec![0xB4; 105];
        file[..11].copy_from_slice(b"\xFF\x0A\x72\x0A\x73\x31\x00\xDF\x00\x3A\x50");
        file[69..80].copy_from_slice(mark);
        file[92..103].copy_from_slice(mark);
        file[103..].fill(0);
        let refused = read(&file, 1 << 20).err();
        let empty = Error::from("JPEG XL has an empty colour profile");
        assert_eq!(refused, Some(empty));
    }
}
