//! What the photos in a folder are, without decoding them, and a small picture of each from the
//! one its camera put in it.
//!
//! cargo run --release --example folder -- <folder> [<folder for the pictures>]

use fcs_raw::export::{Codec, Export, Picture};
use fcs_raw::{ColorSpace, Inspection, PreviewColor};
use std::error::Error;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

/// What is wanted of a picture, to its longer side.
const LONGEST: usize = 1024;

/// The smallest picture in the file that is large enough, or the largest there is.
fn choose(told: &Inspection) -> Option<&fcs_raw::Preview> {
    let enough = |p: &&fcs_raw::Preview| p.width.max(p.height) >= LONGEST;
    // They come largest first.
    let small = told.previews.iter().rev().find(enough);
    small.or(told.previews.first())
}

fn save_preview(photo: &Path, told: &Inspection, folder: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let preview = choose(told).ok_or("no picture in it")?;
    // Reads only the bytes of that picture, and turns it upright.
    let image = preview.picture_from(File::open(photo)?, told.orientation)?;
    let space = match preview.color {
        PreviewColor::AdobeRgb => ColorSpace::AdobeRgb,
        _ => ColorSpace::Srgb,
    };
    let name = photo.file_name().ok_or("no name")?;
    let out = folder.join(name).with_added_extension("jpg");
    let jpeg = Export::new(Codec::Jpeg { quality: 85 }).encode(&Picture::rgb8(&image, space))?;
    std::fs::write(&out, jpeg)?;
    Ok(out)
}

/// The photos listed.
pub fn run(folder: &Path, previews: Option<&Path>) -> Result<usize, Box<dyn Error>> {
    if let Some(previews) = previews {
        std::fs::create_dir_all(previews)?;
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    let mut photos = 0;
    for file in files {
        // Reads the headers, not the whole file. An error is for what is no photo.
        let Ok(told) = fcs_raw::inspect_from(BufReader::new(File::open(&file)?)) else {
            continue;
        };
        photos += 1;
        let shot = &told.shot;
        let or = |text: &Option<String>| text.clone().unwrap_or("?".into());
        let (w, h) = told.size.unwrap_or_default();
        println!(
            "{}: {} {}, {w} x {h}, {}",
            file.display(),
            or(&shot.make),
            or(&shot.model),
            or(&shot.taken),
        );
        // A damaged photo is still listed, with what is wrong.
        told.warnings.iter().for_each(|w| println!("  {w:?}"));
        if let Some(previews) = previews {
            match save_preview(&file, &told, previews) {
                Ok(out) => println!("  -> {}", out.display()),
                Err(e) => println!("  no preview: {e}"),
            }
        }
    }
    Ok(photos)
}

#[allow(dead_code, reason = "tests/end_to_end.rs calls `run`")]
fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let folder = args.first().ok_or("usage: folder <folder> [<pictures>]")?;
    run(folder, args.get(1).map(PathBuf::as_path)).map(|_| ())
}
