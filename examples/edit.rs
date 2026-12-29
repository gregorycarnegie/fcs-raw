//! Edits one photo as a photo program would: its settings and rating come from the sidecar beside
//! it, are changed, saved back there, and the picture is exported.
//!
//! cargo run --release --example edit -- <photo> <out: .jpg .png .tif .jxl .dng> [<stops>]

use fcs_raw::ColorSpace;
use fcs_raw::edit::{Control, DevelopParams, Editor, View};
use fcs_raw::export::{Codec, Dng, Export, Picture};
use fcs_raw::metadata::{Editorial, Field, Sidecar, Xmp};
use std::error::Error;
use std::path::Path;

/// Makes `change` to the photo's sidecar. If another program has saved it in the meantime, the
/// change is made again to what that wrote, so that neither is lost.
fn sync(
    photo: &Path,
    change: impl Fn(&mut Xmp) -> fcs_raw::Result<()>,
) -> fcs_raw::Result<Sidecar> {
    loop {
        let mut sidecar = Sidecar::open(Sidecar::find(photo))?;
        change(&mut sidecar.xmp)?;
        match sidecar.save() {
            Err(fcs_raw::Error::Changed(_)) => continue,
            other => return other.map(|()| sidecar),
        }
    }
}

/// Exports `photo` to `out`, `stops` lighter than it was last left.
pub fn run(photo: &Path, out: &Path, stops: f32) -> Result<(), Box<dyn Error>> {
    let bytes = std::fs::read(photo)?;
    let raw = fcs_raw::decode(&bytes)?;
    if raw.partial {
        eprintln!("the file is damaged: part of the picture is black");
    }

    let editor = Editor::new(raw);
    let sidecar = sync(photo, |xmp| {
        // An error for a recipe of a later release, which is not to be written over.
        let mut params = xmp.recipe()?.unwrap_or_default();
        params.exposure = (params.exposure + stops).clamp(-5.0, 5.0);
        // With what it was made with, for another computer to give the same picture.
        xmp.set_recipe(&editor.recorded(&params)?);
        let mut said = Editorial::from_xmp(xmp);
        if said.number(Field::Rating).is_none() {
            said.set(Field::Rating, 3);
        }
        said.write_to(xmp)
    })?;
    let params: DevelopParams = sidecar.xmp.recipe()?.unwrap_or_default();
    let mut about = fcs_raw::metadata::read(&bytes)?;
    about.add_sidecar(&sidecar.xmp);

    let view = View::full().space(ColorSpace::DisplayP3);
    let kind = out.extension().and_then(|e| e.to_str()).unwrap_or("");
    let codec = match kind.to_lowercase().as_str() {
        "jpg" | "jpeg" => Codec::Jpeg { quality: 92 },
        "png" => Codec::Png,
        "tif" | "tiff" => Codec::Tiff { compress: true },
        "jxl" => Codec::JpegXl,
        "dng" => {
            // The sensor's own samples: edits are not in it, but in its metadata.
            std::fs::write(out, Dng::new().metadata(&about).encode(editor.raw())?)?;
            return Ok(());
        }
        other => return Err(format!("cannot write .{other}").into()),
    };
    let export = Export::new(codec).metadata(&about);
    let file = match codec {
        // As deep as the file can be.
        Codec::Jpeg { .. } => {
            let image = editor.render_rgb8(&params, &view, &Control::default())?;
            export.encode(&Picture::rgb8(&image, view.space))?
        }
        _ => {
            let image = editor.render_rgb16(&params, &view, &Control::default())?;
            export.encode(&Picture::rgb16(&image, view.space))?
        }
    };
    std::fs::write(out, file)?;
    Ok(())
}

#[allow(dead_code, reason = "tests/end_to_end.rs calls `run`")]
fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [photo, out, rest @ ..] = &args[..] else {
        return Err("usage: edit <photo> <out> [<stops>]".into());
    };
    let stops = rest.first().map_or(Ok(0.0), |s| s.parse())?;
    run(Path::new(photo), Path::new(out), stops)
}
