//! What `tests/client.c` and the Python tests should have: hashes of the same renders in Rust.
//! `cargo run --example parity -- <photo>`, with the photo and what is beside it from `--example photo`.

use fcs_raw::edit::{
    Alpha, Control, DevelopParams, Display, Editor, HdrDisplay, Lut, Shooting, View,
};
use fcs_raw::export::{Codec, Dng, Export, Picture, Samples};
use fcs_raw::metadata::{Editorial, Field, FieldValue, Keep, Redact, TimeChange, Update};
use fcs_raw::{ColorProfile, ColorSpace, IccProfile, IccTransform, Intent, LensProfile};

fn hashed(bytes: impl IntoIterator<Item = u8>) -> String {
    let start = 0xcbf2_9ce4_8422_2325_u64;
    let hash = bytes.into_iter().fold(start, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{hash:016x}")
}

fn main() {
    let path = std::env::args().nth(1).expect("a photo");
    let beside = |more: &str| std::fs::read(format!("{path}{more}")).unwrap();
    let bytes = beside("");
    let mut editor = Editor::new(fcs_raw::decode(&bytes).unwrap());
    let about = fcs_raw::metadata::read(&bytes).unwrap();
    let mut params = DevelopParams::default();
    params.exposure = 0.5;
    let view = View::full().region((10, 20, 101, 77));
    let view = view.space(ColorSpace::DisplayP3);
    let control = Control::default();
    let eight = editor.render_rgb8(&params, &view, &control).unwrap();
    let sixteen = editor.render_rgb16(&params, &view, &control).unwrap();
    let floats = editor.render(&params, &view, &control).unwrap();
    let mut redact = Redact::default();
    redact.location = true;
    let png = Export::new(Codec::Png).metadata(&about);
    let png = png.keep(Keep::Rights).redact(redact);
    let png = png.encode(&Picture::rgb16(&sixteen, view.space)).unwrap();
    let mut all = vec![
        hashed(eight.pixels),
        hashed(sixteen.pixels.iter().flat_map(|v| v.to_ne_bytes())),
        hashed(floats.pixels.iter().flat_map(|v| v.to_ne_bytes())),
        hashed(editor.raw().data.iter().flat_map(|v| v.to_ne_bytes())),
        hashed(png),
    ];

    // With all that an editor is given.
    let profile = ColorProfile::from_dcp(&beside(".dcp")).unwrap();
    editor.set_profile(Some(profile)).unwrap();
    let shooting = Shooting {
        focal_length: 35.0,
        aperture: 4.0,
        distance: 10.0,
        crop_factor: 1.0,
    };
    let database = String::from_utf8(beside(".xml")).unwrap();
    let lens = LensProfile::from_lensfun(&database, "Zoom", shooting, (301, 200)).unwrap();
    editor.set_lens(Some(lens)).unwrap();
    let cube = String::from_utf8(beside(".cube")).unwrap();
    editor.set_lut(Some(Lut::from_cube("look", &cube).unwrap()));
    let mask = Alpha::new(3, 2, vec![0.0, 0.5, 1.0, 1.0, 0.25, 0.0]).unwrap();
    editor.set_alpha("sky", Some(mask));
    let params = r#"{"version":2,"exposure":0.5,"profile":"House",
        "color":{"lut":{"name":"look","amount":0.5}},
        "local":[{"mask":{"shapes":[{"kind":{"alpha":{"name":"sky"}}}]},"exposure":1}]}"#;
    let params = DevelopParams::from_json(params).unwrap();
    let view = View::fit(150);
    let (picture, scopes) = editor.render_scopes(&params, &view, &control).unwrap();
    all.extend([
        hashed(picture.pixels.iter().copied()),
        hashed(scopes.display_clipped),
        hashed(scopes.sensor_clipped),
    ]);
    let device = IccProfile::new(&beside(".icc")).unwrap();
    let srgb = IccProfile::of(ColorSpace::Srgb);
    let proof = IccTransform::proof(&device, Intent::Relative, true, &srgb, false).unwrap();
    let proof = editor.render_proof(&params, &view, &control, &proof, 2.0);
    let proof = proof.unwrap();
    all.push(hashed(proof.samples));
    all.push(hashed(proof.out_of_gamut.into_iter().map(u8::from)));

    let wide = view.space(ColorSpace::LinearProPhoto);
    let wide = editor.render(&params, &wide, &control).unwrap();
    let to = IccTransform::new(&device, Intent::Relative, true).unwrap();
    let samples = to.to_16(&wide).unwrap();
    let samples = Samples::Sixteen(&samples);
    let picture_of = Picture::device(wide.width, wide.height, samples, &device);
    let png = Export::new(Codec::Png).metadata(&about);
    all.push(hashed(png.encode(&picture_of).unwrap()));

    let mut brighter = params.clone();
    brighter.display = Display::Hdr(HdrDisplay::from_nits(1000.0));
    let hdr = view.space(ColorSpace::LinearRec2020);
    let hdr = editor.render(&brighter, &hdr, &control).unwrap();
    let jpeg = Export::new(Codec::Jpeg { quality: 90 }).metadata(&about);
    let picture = Picture::rgb8(&picture, view.space).hdr(&hdr);
    all.push(hashed(jpeg.encode(&picture).unwrap()));

    let dng = Dng::new().metadata(&about).compressed(true);
    all.push(hashed(dng.encode(editor.raw()).unwrap()));
    let mut update = Update::default();
    update.time = TimeChange::Set("2026-12-31T23:59:59+01:00".parse().unwrap());
    let copy = update.apply(&bytes, |xmp| {
        let mut said = Editorial::from_xmp(xmp);
        said.set(Field::Rating, FieldValue::Number(4));
        said.write_to(xmp)
    });
    all.push(hashed(copy.unwrap()));
    print!("{}", all.join(" "));
}
