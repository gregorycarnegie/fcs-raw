//! Writes the tests' photo, for the clients in C and Python, and beside it what they give an editor: a camera
//! profile, a lens, a lookup table and a device's profile: `cargo run --example photo -- <file>`. Then a large
//! one, if a name for it follows.

#[path = "../../photo.rs"]
mod photo;

use fcs_raw::{ColorSpace, IccProfile};

fn main() {
    let path = std::env::args().nth(1).expect("a file to write");
    let write = |more: &str, bytes: &[u8]| std::fs::write(format!("{path}{more}"), bytes).unwrap();
    write("", &photo::dng());
    write(".dcp", &photo::dcp());
    write(".xml", photo::LENSFUN.as_bytes());
    write(".cube", photo::CUBE.as_bytes());
    write(".icc", IccProfile::of(ColorSpace::AdobeRgb).bytes());
    if let Some(large) = std::env::args().nth(2) {
        std::fs::write(large, photo::dng_of(6000, 4000, Vec::new())).unwrap();
    }
}
