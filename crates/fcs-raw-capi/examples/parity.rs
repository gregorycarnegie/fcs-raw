//! What `tests/client.c` and the Python tests should have: hashes of the same renders in Rust.
//! `cargo run --example parity -- <photo>`

use fcs_raw::ColorSpace;
use fcs_raw::edit::{Control, DevelopParams, Editor, View};
use fcs_raw::export::{Codec, Export, Picture};
use fcs_raw::metadata::{Keep, Redact};

fn hashed(bytes: impl IntoIterator<Item = u8>) -> String {
    let start = 0xcbf2_9ce4_8422_2325_u64;
    let hash = bytes.into_iter().fold(start, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{hash:016x}")
}

fn main() {
    let bytes = std::fs::read(std::env::args().nth(1).expect("a photo")).unwrap();
    let editor = Editor::new(fcs_raw::decode(&bytes).unwrap());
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
    let all = [
        hashed(eight.pixels),
        hashed(sixteen.pixels.iter().flat_map(|v| v.to_ne_bytes())),
        hashed(floats.pixels.iter().flat_map(|v| v.to_ne_bytes())),
        hashed(editor.raw().data.iter().flat_map(|v| v.to_ne_bytes())),
        hashed(png),
    ];
    print!("{}", all.join(" "));
}
