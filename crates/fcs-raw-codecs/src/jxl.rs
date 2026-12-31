//! JPEG XL with losses, by jixel.

use fcs_raw::export::{Parts, Samples};
use fcs_raw::{ColorSpace, Error, Result};
use jixel::{
    ColorEncoding, EncodeConfig, Primaries, RenderingIntent, TransferFunction, WhitePoint,
};

pub(super) fn encode(parts: &Parts, quality: u8) -> Result<Vec<u8>> {
    let named = parts.space().and_then(ColorSpace::cicp);
    let Some((primaries, curve)) = named else {
        return Err(Error::Unsupported(
            "JPEG XL is written with losses only in a colour space that CICP numbers".into(),
        ));
    };
    let mut config = EncodeConfig::default()
        .with_quality(quality.into())
        .with_num_threads(rayon::current_num_threads())
        .with_color_encoding(ColorEncoding {
            white_point: WhitePoint::D65,
            primaries: match primaries {
                1 => Primaries::Bt709,
                // JPEG XL's own number for P3, beside a white of D65.
                12 => Primaries::Smpte431,
                _ => Primaries::Bt2020,
            },
            transfer: match curve {
                8 => TransferFunction::Linear,
                13 => TransferFunction::Srgb,
                16 => TransferFunction::Smpte2084,
                _ => TransferFunction::Hlg,
            },
            rendering_intent: RenderingIntent::Relative,
        });
    // How bright the highest number is, in cd/m².
    match curve {
        16 => config = config.with_intensity_target(10_000.0),
        18 => config = config.with_intensity_target(1000.0),
        _ => {}
    }
    if let Some(exif) = parts.exif() {
        config = config.with_exif(exif.to_vec());
    }
    if let Some(xmp) = parts.xmp() {
        config = config.with_xmp(xmp.as_bytes().to_vec());
    }
    let (w, h) = parts.size();
    let made = match (parts.samples(), parts.channels()) {
        (Samples::Eight(all), 1) => jixel::encode_image_gray(all, w, h, &config),
        (Samples::Eight(all), _) => jixel::encode_image(all, w, h, &config),
        (Samples::Sixteen(all), 1) => jixel::encode_image_gray_16bit(all, w, h, &config),
        (Samples::Sixteen(all), _) => jixel::encode_image_16bit(all, w, h, &config),
        _ => return Err(Error::Unsupported("JPEG XL of floats".into())),
    };
    made.map_err(|e| Error::Unsupported(format!("JPEG XL: {e:?}")))
}
