//! Writes the tests' photo, for the clients in C and Python: `cargo run --example photo -- <file>`.

#[path = "../../photo.rs"]
mod photo;

fn main() {
    let path = std::env::args().nth(1).expect("a file to write");
    std::fs::write(path, photo::dng()).unwrap();
}
