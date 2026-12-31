//! Develops a photo and saves it as what the names of the files to make end in: `.avif`, `.jxl`, `.webp`, or
//! `.jpg` to compare them with. Says how long each took and how large it is.
//!
//! `cargo run --release --example save -- PHOTO QUALITY [LONGEST] OUT...`

use fcs_raw::ColorSpace;
use fcs_raw::edit::{Control, DevelopParams, Editor, View};
use fcs_raw::export::{Codec, Export, Picture};
use fcs_raw_codecs::Lossy;
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1).peekable();
    let mut next = || args.next().ok_or("PHOTO QUALITY [LONGEST] OUT...");
    let (photo, quality) = (next()?, next()?.parse()?);
    let longest = args.next_if(|a| a.parse::<usize>().is_ok());
    let bytes = std::fs::read(photo)?;
    let about = fcs_raw::metadata::read(&bytes)?;
    let editor = Editor::new(fcs_raw::decode(&bytes)?);
    let mut view = View::full().space(ColorSpace::DisplayP3);
    view.longest = longest.map(|l| l.parse()).transpose()?;
    let (params, control) = (DevelopParams::default(), Control::default());
    let coarse = editor.render_rgb8(&params, &view, &control)?;
    let fine = editor.render_rgb16(&params, &view, &control)?;
    for out in args {
        let export = Export::new(Codec::Jpeg { quality }).metadata(&about);
        let coarse = Picture::rgb8(&coarse, view.space);
        let fine = Picture::rgb16(&fine, view.space);
        let start = Instant::now();
        let file = match out.rsplit('.').next() {
            Some("avif") => fcs_raw_codecs::encode(&export, &fine, Lossy::avif(quality))?,
            Some("jxl") => fcs_raw_codecs::encode(&export, &fine, Lossy::JpegXl { quality })?,
            Some("webp") => {
                let quality = Some(quality);
                fcs_raw_codecs::encode(&export, &coarse, Lossy::WebP { quality })?
            }
            Some("jpg") => export.encode(&coarse)?,
            Some("png") => Export::new(Codec::Png).encode(&fine)?,
            _ => return Err(format!("{out}: no such kind of file").into()),
        };
        println!(
            "{out}: {:.2} MB in {:.2} s",
            file.len() as f64 / 1e6,
            start.elapsed().as_secs_f64()
        );
        std::fs::write(out, file)?;
    }
    Ok(())
}
