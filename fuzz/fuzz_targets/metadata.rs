#![no_main]
//! Everything that reads or writes what is said about a picture, over arbitrary bytes: as a photo,
//! an XMP sidecar, a camera profile and an ICC profile. What this crate writes it must read again.

use fcs_raw::export::{Codec, Export, Picture};
use fcs_raw::metadata::{Field, Redact, Xmp, read, updated};
use fcs_raw::{ColorProfile, ColorSpace, IccProfile, IccTransform, Intent, Rgb8, RgbF32};
use libfuzzer_sys::fuzz_target;

/// Pictures larger than this are for the `raw` target's own limit.
const PIXELS: usize = 1 << 20;

fuzz_target!(init: {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).use_current_thread();
    pool.build_global().expect("the first pool");
}, |data: &[u8]| {
    photo(data);
    if let Ok(xmp) = Xmp::parse(data) {
        let _ = xmp.recipe();
        // A name XML cannot write is refused.
        if let Ok(text) = xmp.to_sidecar() {
            let again = Xmp::parse(text.as_bytes()).expect("a sidecar reads back");
            assert_eq!(again.to_sidecar().expect("and is written again"), text);
        }
    }
    let _ = ColorProfile::from_dcp(data);
    if let Ok(profile) = IccProfile::new(data) {
        let pixels = vec![0.0, 0.5, 1.0, f32::NAN, -1.0, 4.0];
        let picture = RgbF32 { width: 2, height: 1, pixels, space: ColorSpace::LinearProPhoto };
        for intent in [Intent::Perceptual, Intent::Relative] {
            if let Ok(way) = IccTransform::new(&profile, intent, true) {
                let _ = way.to_16(&picture);
                let _ = way.out_of_gamut(&picture, 2.0);
            }
        }
    }
});

fn photo(data: &[u8]) {
    let told = fcs_raw::inspect(data);
    let streamed = fcs_raw::inspect_from(std::io::Cursor::new(data));
    assert_eq!(told, streamed, "a reader is told something else");
    let Ok(about) = read(data) else { return };
    let small = told.is_ok_and(|told| {
        let small = |w: usize, h: usize| w.saturating_mul(h) <= PIXELS;
        for preview in told.previews.iter().filter(|p| small(p.width, p.height)) {
            let _ = preview.picture(data, 6);
        }
        told.size.is_some_and(|(w, h)| small(w, h))
    });

    let image = Rgb8 {
        width: 2,
        height: 3,
        pixels: (0..18).collect(),
    };
    // One of them each time: the input's length is as good as chance.
    let codec = [
        Codec::Jpeg { quality: 80 },
        Codec::Tiff { compress: true },
        Codec::Png,
        Codec::JpegXl,
    ][data.len() % 4];
    let redact = [Redact::default(), Redact::ALL][data.len() / 4 % 2];
    let export = Export::new(codec).metadata(&about).redact(redact);
    // An HDR version beside it now and then: a second picture, and a directory of both.
    let brighter = RgbF32 {
        width: 2,
        height: 3,
        pixels: (0..18).map(|v| v as f32 / 4.0).collect(),
        space: ColorSpace::LinearRec2020,
    };
    let mut picture = Picture::rgb8(&image, ColorSpace::Srgb);
    if matches!(codec, Codec::Jpeg { .. }) && data.len() / 8 % 2 == 1 {
        picture = picture.hdr(&brighter);
    }
    if let Ok(file) = export.encode(&picture)
        && matches!(codec, Codec::Jpeg { .. } | Codec::Tiff { .. })
    {
        let said = read(&file).expect("an export reads back");
        assert!(!redact.location || said.gps.is_none(), "the place is there");
        let serial = redact.identifiers && said.body_serial.is_some();
        assert!(!serial, "the serial number is there");
    }
    let title = |xmp: &mut Xmp| {
        let mut said = about.editorial.clone();
        said.set(Field::Title, "Fuzz");
        said.write_to(xmp)
    };
    let redact = if small {
        Redact::ALL
    } else {
        Redact::default()
    };
    if let Ok(file) = updated(data, title, redact) {
        let said = read(&file).expect("a changed copy reads back");
        assert_eq!(said.editorial.text(Field::Title), Some("Fuzz"));
    }
}
