//! Exports every photo of a folder as a JPEG, by its sidecar's settings. Enter stops it, a few
//! milliseconds later, and leaves no half-written file. Run again it goes on where it stopped: a JPEG that is
//! newer than its photo and sidecar stays as it is, so choose another folder for another size.
//!
//! cargo run --release --example batch -- <folder> <out folder> [<longest side>]

use fcs_raw::edit::{Control, Editor, View};
use fcs_raw::export::{Codec, Export, Picture};
use fcs_raw::metadata::{Redact, Sidecar};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether `out` was made of `photo` and its sidecar as they are now.
fn is_made(photo: &Path, out: &Path) -> bool {
    let changed = |path: &Path| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let made = changed(out);
    made.is_some() && made > changed(photo) && made > changed(&Sidecar::find(photo))
}

/// Exports one, and says whether part of it is missing.
fn export(photo: &Path, out: &Path, longest: usize, stop: &AtomicBool) -> fcs_raw::Result<bool> {
    let io = |e: std::io::Error| fcs_raw::Error::Io(e.to_string());
    let bytes = std::fs::read(photo).map_err(io)?;
    let sidecar = Sidecar::open(Sidecar::find(photo))?;
    let mut about = fcs_raw::metadata::read(&bytes)?;
    about.add_sidecar(&sidecar.xmp);
    let params = sidecar.xmp.recipe()?.unwrap_or_default();

    let raw = fcs_raw::decode(&bytes)?;
    let missing = raw.partial;
    let editor = Editor::new(raw);
    let view = View::fit(longest);
    let image = editor.render_rgb8(&params, &view, &Control::default().cancel(stop))?;
    // For the web: whose it is and how it was taken, but not where, nor by which very camera.
    let jpeg = Export::new(Codec::Jpeg { quality: 88 })
        .metadata(&about)
        .redact(Redact::ALL)
        .encode(&Picture::rgb8(&image, view.space))?;
    // Under another name until it is whole.
    let part = out.with_added_extension("part");
    std::fs::write(&part, jpeg).map_err(io)?;
    std::fs::rename(&part, out).map_err(io)?;
    Ok(missing)
}

/// How many are exported now, and what went wrong with others or is missing in some of them. A folder's photos go one after
/// the other: each is decoded and rendered on all of rayon's threads, so that more at once would
/// take more memory and hardly less time.
pub fn run(
    folder: &Path,
    out: &Path,
    longest: usize,
    stop: &AtomicBool,
) -> Result<(usize, Vec<String>), Box<dyn Error>> {
    std::fs::create_dir_all(out)?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    let (mut done, mut failed) = (0, Vec::new());
    for photo in files {
        // Its whole name, as a raw file and its JPEG differ by the extension alone.
        let name = photo.file_name().unwrap_or_default();
        let target = out.join(name).with_added_extension("jpg");
        if is_made(&photo, &target) {
            done += 1;
            continue;
        }
        match export(&photo, &target, longest, stop) {
            Ok(missing) => {
                done += 1;
                if missing {
                    failed.push(format!("{}: damaged, a part is black", photo.display()));
                }
            }
            // Not a photo: a sidecar, say.
            Err(fcs_raw::Error::Unrecognized(_)) => {}
            Err(fcs_raw::Error::Cancelled(_)) => break,
            Err(e) => failed.push(format!("{}: {e}", photo.display())),
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }
    }
    Ok((done, failed))
}

#[allow(dead_code, reason = "tests/end_to_end.rs calls `run`")]
fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [folder, out, rest @ ..] = &args[..] else {
        return Err("usage: batch <folder> <out folder> [<longest side>]".into());
    };
    let longest = rest.first().map_or(Ok(2048), |s| s.parse())?;
    let stop = Arc::new(AtomicBool::new(false));
    let told = Arc::clone(&stop);
    std::thread::spawn(move || {
        let read = std::io::stdin().read_line(&mut String::new());
        // Without a terminal there is nobody to press it.
        told.store(matches!(read, Ok(n) if n > 0), Ordering::Relaxed);
    });
    let (done, failed) = run(Path::new(folder), Path::new(out), longest, &stop)?;
    println!("{done} exported, {} to look at", failed.len());
    failed.iter().for_each(|f| println!("  {f}"));
    Ok(())
}
