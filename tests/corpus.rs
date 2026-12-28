//! Opt-in: `FCS_RAW_CORPUS=<dir>` checks [`fcs_raw::inspect`] against decoding on every RAW file
//! under a folder, and that reading through `Read + Seek` tells the same. In parts, which
//! nextest runs side by side; `FCS_RAW_EVERY=<n>` takes one file in n. `FCS_RAW_TABLE=<file>` has
//! what the maker notes gave, by model and firmware, written there: docs/METADATA_MODELS.md.

use fcs_raw::edit::{Control, DevelopParams, Editor, View};
use fcs_raw::metadata::Value;
use fcs_raw::{Encoding, Format, Warning};
use rayon::prelude::*;
use rstest::rstest;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PARTS: usize = 6;

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a readable folder").flatten() {
        let path = entry.path();
        match path.is_dir() {
            true => walk(&path, out),
            false => out.push(path),
        }
    }
}

/// To the terminal itself: the harness hides what a passing test prints.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "corpus: {text}");
}

fn files(part: usize) -> Vec<PathBuf> {
    let Some(dir) = std::env::var_os("FCS_RAW_CORPUS") else {
        say("SKIPPED, as FCS_RAW_CORPUS is not set");
        return Vec::new();
    };
    let every = std::env::var("FCS_RAW_EVERY").ok();
    let every: usize = every.and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
    let mut all = Vec::new();
    walk(Path::new(&dir), &mut all);
    all.sort();
    let chosen = all.into_iter().step_by(every);
    chosen.skip(part).step_by(PARTS).collect()
}

/// Every kind of raw file saved as a DNG opens with its own samples, which saving checks, and
/// makes the picture it made: `FCS_RAW_EVERY` is best 10 or more, as each is developed twice.
#[rstest]
fn a_dng_makes_the_picture_of_its_raw_file(#[values(0, 1, 2, 3, 4, 5)] part: usize) {
    let (mut wrong, mut saved, mut refused) = (Vec::new(), 0, 0);
    for path in files(part) {
        let bytes = std::fs::read(&path).unwrap();
        let Ok(raw) = fcs_raw::decode(&bytes) else {
            continue;
        };
        let about = fcs_raw::metadata::read(&bytes).unwrap();
        let name = path.display();
        let dng = fcs_raw::export::Dng::new().metadata(&about).encode(&raw);
        let dng = match dng {
            Ok(dng) => dng,
            Err(_) if !raw.source.is_sensor() || raw.partial => {
                refused += 1;
                continue;
            }
            Err(e) => {
                wrong.push(format!("{name}: {e}"));
                continue;
            }
        };
        saved += 1;
        let again = fcs_raw::decode(&dng).unwrap();
        let (old, new) = (raw.develop().unwrap(), again.develop().unwrap());
        let pairs = old.pixels.iter().zip(&new.pixels);
        let (mut most, mut sum) = (0, 0u64);
        for (a, b) in pairs {
            most = a.abs_diff(*b).max(most);
            sum += u64::from(a.abs_diff(*b));
        }
        let mean = sum as f64 / old.pixels.len() as f64;
        // A few phones' lights are given by chromaticity, which a neutral comes near.
        if most > 16 || mean > 0.1 {
            wrong.push(format!("{name}: off by {most}, {mean:.3} on average"));
        }
        let said = fcs_raw::metadata::read(&dng).unwrap();
        // A place that only XMP had is in EXIF too.
        let lost = about.gps.is_some() && said.gps.is_none();
        if lost || (&said.shot.iso, &said.shot.taken) != (&about.shot.iso, &about.shot.taken) {
            wrong.push(format!("{name}: {:?} became {:?}", about.shot, said.shot));
        }
    }
    say(&format!("part {part}: {saved} saved, {refused} refused"));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A reader that counts what is read of it.
struct Counting<'a> {
    inner: Cursor<&'a [u8]>,
    read: usize,
}

impl Read for Counting<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(out)?;
        self.read += n;
        Ok(n)
    }
}

impl Seek for Counting<'_> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(to)
    }
}

#[rstest]
fn inspection_agrees_with_decoding(#[values(0, 1, 2, 3, 4, 5)] part: usize) {
    let files = files(part);
    let (mut wrong, mut decoded, mut refused, mut heavy) = (Vec::new(), 0, 0, 0);
    for path in &files {
        let name = path.display();
        let bytes = std::fs::read(path).unwrap();
        let told = fcs_raw::inspect(&bytes);
        let mut reader = Counting {
            inner: Cursor::new(&bytes),
            read: 0,
        };
        let streamed = fcs_raw::inspect_from(&mut reader);
        if told != streamed {
            let brief = |t: &fcs_raw::Result<fcs_raw::Inspection>| {
                t.as_ref()
                    .map(|t| (t.size, t.previews.len(), t.warnings.clone()))
                    .map_err(Clone::clone)
            };
            wrong.push(format!(
                "{name}: reader {:?} bytes {:?}",
                brief(&streamed),
                brief(&told)
            ));
        }
        let raw = match (fcs_raw::decode(&bytes), &told) {
            (Ok(raw), Ok(_)) => raw,
            (Err(_), _) => {
                refused += 1;
                continue;
            }
            (Ok(_), Err(e)) => {
                wrong.push(format!("{name}: decodes, but inspection says {e}"));
                continue;
            }
        };
        decoded += 1;
        let told = told.unwrap();
        let ours = (told.size, told.source, told.orientation, &told.shot);
        let theirs = (
            Some((raw.width, raw.height)),
            Some(raw.source),
            raw.orientation,
            &raw.shot,
        );
        if ours != theirs {
            let same_shot = told.shot == raw.shot;
            let (ours, theirs) = ((ours.0, ours.1, ours.2), (theirs.0, theirs.1, theirs.2));
            wrong.push(format!(
                "{name}: inspected {ours:?} decoded {theirs:?} shot {same_shot}"
            ));
        }
        let damaged = told
            .warnings
            .iter()
            .any(|w| matches!(w, Warning::Unsupported(_)));
        if damaged {
            wrong.push(format!("{name}: decodes, but {:?}", told.warnings));
        }
        let indexed = !matches!(
            told.format,
            Format::Headerless | Format::Cam | Format::Lri | Format::Jpeg
        );
        // Opening the previews costs their own bytes, not the sensor's.
        if indexed && !told.bzip2 && reader.read > (bytes.len() / 4).max(1 << 20) {
            heavy += 1;
            wrong.push(format!("{name}: read {} of {}", reader.read, bytes.len()));
        }
        if let Some(p) = told.previews.first() {
            let picture = p.picture(&bytes, 1);
            if picture.as_ref().map(|p| (p.width, p.height)) != Ok((p.width, p.height)) {
                wrong.push(format!("{name}: preview {p:?} gives {:?}", picture.err()));
            }
            assert!(matches!(p.encoding, Encoding::Jpeg | Encoding::Rgb8));
        }
    }
    println!(
        "part {part}: {} files, {decoded} decoded, {refused} refused, {heavy} read too much, {} wrong",
        files.len(),
        wrong.len()
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What a maker note gave, in the order of the table's columns.
fn given(notes: &fcs_raw::metadata::CameraNotes) -> [bool; 8] {
    [
        notes.shutter_count.is_some() || notes.mechanical_count.is_some(),
        notes.lens_id.is_some(),
        notes.focus.mode.is_some(),
        !notes.focus.areas.is_empty(),
        notes.focus.point.is_some(),
        notes.style.is_some(),
        !notes.tone.is_empty(),
        !notes.correction.is_empty(),
    ]
}

#[test]
fn metadata_is_read_alike_from_bytes_and_a_reader() {
    let files: Vec<PathBuf> = (0..PARTS).flat_map(files).collect();
    let rows: Vec<_> = files
        .par_iter()
        .map(|path| {
            let bytes = std::fs::read(path).unwrap();
            let mut read = fcs_raw::metadata::read(&bytes).unwrap();
            let streamed = fcs_raw::metadata::read_from(Cursor::new(&bytes)).unwrap();
            for (whole, part) in read.tags.iter_mut().zip(&streamed.tags) {
                // A reader is spared the longest values: whole pictures, mostly.
                if part.value == Value::Unread {
                    whole.value = Value::Unread;
                }
            }
            // As text: Panasonic writes numbers that are none, which equal nothing.
            let alike = format!("{read:?}") == format!("{streamed:?}");
            assert!(alike, "{}", path.display());
            let notes = read.camera;
            let maker = notes.vendor.map(|v| format!("{v:?}"));
            let columns = given(&notes);
            (maker, read.shot.model, notes.firmware, columns)
        })
        .collect();
    let mut table: BTreeMap<_, (usize, BTreeSet<String>, [bool; 8])> = BTreeMap::new();
    for (maker, model, firmware, columns) in rows {
        if let (Some(maker), Some(model)) = (maker, model) {
            let row = table.entry((maker, model)).or_default();
            row.0 += 1;
            row.1.extend(firmware);
            for (all, one) in row.2.iter_mut().zip(columns) {
                *all |= one;
            }
        }
    }
    let Some(to) = std::env::var_os("FCS_RAW_TABLE") else {
        return;
    };
    let mut text = String::from(
        "# Maker notes by model and firmware\n\nWritten by `tests/corpus.rs` from its sample \
         files; [METADATA.md](METADATA.md) says what each column is. An empty cell means that no \
         sample file of the model gave a value: the camera has none, did not say, or keeps it \
         where this crate does not read it.\n",
    );
    let mut last = String::new();
    for ((maker, model), (files, firmware, columns)) in &table {
        if *maker != last {
            text += &format!(
                "\n## {maker}\n\n| Model | Firmware | Files | Shutter count | Lens number | Focus \
                 mode | Focus areas | Focus point | Style | Tone | Lens correction |\n|{}\n",
                "---|".repeat(11)
            );
            last.clone_from(maker);
        }
        let firmware: Vec<&str> = firmware.iter().map(String::as_str).collect();
        let cells = columns.map(|c| if c { "yes" } else { "" });
        text += &format!(
            "| {model} | {} | {files} | {} |\n",
            firmware.join(", "),
            cells.join(" | ")
        );
    }
    std::fs::write(to, text).unwrap();
}

/// Photos of 40 to 102 megapixels, one of them X-Trans.
const LARGE: [&str; 5] = [
    "Fujifilm/GFX100 II/Fujifilm - GFX100 II - 14bit 14bit uncompressed (4_3).RAF",
    "Hasselblad/H6D-100c/Hasselblad - H6D-100c - 16bit (4_3).fff",
    "Phase One/IQ3 100MP/Phase One - IQ3 100MP - IIQ L (4_3).IIQ",
    "Nikon/D850/Nikon - D850 - 14bit 14bit uncompressed (3_2).NEF",
    "Fujifilm/X-H2/Fujifilm - X-H2 - 14bit 14bit uncompressed (3_2).RAF",
];

/// An edit that looks around itself in every stage.
fn far_reaching() -> DevelopParams {
    let json = r#"{"version":1,"exposure":0.3,
        "sensor":{"highlights":"spatial"},"optics":{"defringe":0.4},
        "detail":{"luminance_noise":0.3,"capture":{"amount":0.6},"output":{"amount":0.4}},
        "tone":{"shadows":0.5,"highlights":-0.5,"clarity":0.4,"dehaze":0.2},
        "frame":{"angle":2.5,"vertical":0.1},
        "local":[{"mask":{"shapes":[{"kind":{"radial":{"centre":[0.4,0.5],"radii":[0.3,0.3],
        "angle":20.0,"feather":0.5}}}]},"exposure":0.7}]}"#;
    DevelopParams::from_json(json).unwrap()
}

/// Tiles, by themselves and in an editor that keeps next to nothing, are the whole picture's to 1
/// in 50,000; at full size and as a preview. And a render told to stop does so soon.
#[rstest]
fn tiles_of_large_photos_make_the_whole(#[values(0, 1, 2, 3, 4)] which: usize) {
    let Some(dir) = std::env::var_os("FCS_RAW_CORPUS") else {
        say("SKIPPED, as FCS_RAW_CORPUS is not set");
        return;
    };
    let bytes = std::fs::read(Path::new(&dir).join(LARGE[which])).unwrap();
    let raw = fcs_raw::decode(&bytes).unwrap();
    let params = far_reaching();
    let mut tight = Editor::new(&raw);
    tight.set_cache_limit(64 << 20);
    for (view, tile) in [(View::full(), 2048), (View::fit(2560), 700)] {
        let whole = Editor::new(&raw)
            .render(&params, &view, &Control::default())
            .unwrap();
        let (w, h) = (whole.width, whole.height);
        let mut worst = 0.0f32;
        // Every third tile: they meet others of a different phase all the same.
        let corners = (0..h)
            .step_by(tile)
            .flat_map(|y| (0..w).step_by(tile).map(move |x| (x, y)));
        for (x, y) in corners.step_by(3) {
            let (tw, th) = (tile.min(w - x), tile.min(h - y));
            let part = view.region((x, y, tw, th));
            let part = tight.render(&params, &part, &Control::default()).unwrap();
            for (row, own) in part.pixels.chunks_exact(tw * 3).enumerate() {
                let from = &whole.pixels[((y + row) * w + x) * 3..][..tw * 3];
                let off = own.iter().zip(from).map(|(a, b)| (a - b).abs());
                worst = off.fold(worst, f32::max);
            }
        }
        println!("{}: {w} x {h}, tiles off by {worst:e}", LARGE[which]);
        assert!(worst < 2e-5, "{worst}");
    }
    let editor = Editor::new(&raw);
    let old = editor.ticket();
    let (stopped, asked) = std::thread::scope(|s| {
        let render = s.spawn(|| {
            let control = Control::default().ticket(old);
            let result = editor.render_rgb8(&params, &View::full(), &control);
            (result.is_err(), Instant::now())
        });
        std::thread::sleep(Duration::from_millis(150));
        let asked = Instant::now();
        editor.ticket();
        (render.join().unwrap(), asked)
    });
    println!(
        "stopped {} after {:?}",
        stopped.0,
        stopped.1.duration_since(asked)
    );
    assert!(stopped.0, "finished before it was told to stop");
}
