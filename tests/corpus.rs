//! Opt-in: `FCS_RAW_CORPUS=<dir>` checks [`fcs_raw::inspect`] against decoding on every RAW file
//! under a folder, and that reading through `Read + Seek` tells the same. In parts, which
//! nextest runs side by side; `FCS_RAW_EVERY=<n>` takes one file in n. `FCS_RAW_TABLE=<file>` has
//! what each model's files gave, by firmware, written there: docs/METADATA_MODELS.md.
//! With `FCS_RAW_RELEASE` set nothing is skipped, and the files must be those of
//! tools/corpus/manifest.tsv.

mod required;

use fcs_raw::edit::{Control, DevelopParams, Editor, LensProfile, Rendering, Shooting, View};
use fcs_raw::metadata::Value;
use fcs_raw::{ColorProfile, ColorSource, Encoding, Format, Source, Warning};
use rayon::prelude::*;
use required::say;
use rstest::rstest;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PARTS: usize = 6;

fn files(part: usize) -> Vec<PathBuf> {
    let chosen = required::files("FCS_RAW_CORPUS").into_iter();
    let chosen = chosen.step_by(required::every());
    chosen.skip(part).step_by(PARTS).collect()
}

/// The manifest's files are there, each as long as it says, and so every camera, format, chart and
/// large photo that the other tests are to have seen. More are allowed, and counted.
#[test]
fn the_photos_are_those_of_the_manifest() {
    if !required::is_release() {
        return say("SKIPPED, as FCS_RAW_RELEASE is not set");
    }
    let dir = required::folder("FCS_RAW_CORPUS").unwrap();
    let found = required::files("FCS_RAW_CORPUS").len();
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/tools/corpus/manifest.tsv");
    let manifest = std::env::var("FCS_RAW_MANIFEST").unwrap_or(manifest.into());
    let text = std::fs::read_to_string(&manifest).unwrap_or_else(|e| panic!("{manifest}: {e}"));
    let (mut wrong, mut cameras, mut marked) = (Vec::new(), BTreeMap::new(), BTreeSet::new());
    let lines = text.lines().filter(|l| !l.starts_with('#'));
    for line in lines.clone() {
        let [name, bytes, _, _, marks] = line.split('\t').collect::<Vec<_>>()[..] else {
            panic!("{manifest}: not a line of a manifest: {line}");
        };
        marked.extend(marks.split(',').map(|mark| (mark, name)));
        let there = std::fs::metadata(dir.join(name)).map(|m| m.len().to_string());
        let good = there.as_ref().is_ok_and(|n| n == bytes);
        let camera = name.rsplit_once('/').map_or("", |(camera, _)| camera);
        *cameras.entry(camera).or_insert(0) += usize::from(good);
        if !good {
            wrong.push(format!("{name}: {bytes} bytes expected, {there:?}"));
        }
    }
    for name in LARGE {
        assert!(
            marked.contains(&("large", name)),
            "{name} is not marked large"
        );
    }
    let missing: Vec<_> = cameras.iter().filter(|(_, n)| **n == 0).collect();
    say(&format!(
        "{found} files, {} in the manifest, of {} cameras",
        lines.count(),
        cameras.len()
    ));
    assert!(
        wrong.is_empty(),
        "{} cameras are missing: {missing:?}\n{}",
        missing.len(),
        wrong.join("\n")
    );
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
        // Every second one compressed.
        let dng = fcs_raw::export::Dng::new().metadata(&about);
        let dng = dng.compressed(saved % 2 == 1).encode(&raw);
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

/// The photo a file holds, and how it is turned.
fn photo(bytes: &[u8]) -> fcs_raw::Result<(Vec<u16>, u16)> {
    let raw = fcs_raw::decode(bytes)?;
    Ok((raw.data, raw.orientation))
}

/// Every DNG, TIFF and JPEG, and the largest JPEG in every other file, with a caption in two
/// languages and XMP too long for a segment; and without what tells the place and the camera.
/// Then a small PNG and JPEG XL of the same picture, with the same metadata.
#[rstest]
fn a_changed_copy_keeps_its_photo(#[values(0, 1, 2, 3, 4, 5)] part: usize) {
    use fcs_raw::export::{Codec, Export, Picture};
    use fcs_raw::metadata::xmp::{Property, ns};
    use fcs_raw::metadata::{Field, FieldValue, Redact, read, updated};
    let texts = |list: [(&str, &str); 2]| {
        FieldValue::Alternatives(list.map(|(a, b)| (a.to_owned(), b.to_owned())).to_vec())
    };
    let caption = texts([("x-default", "Größe"), ("ja", "道")]);
    let long = "x".repeat(70_000);
    let mut wrong = Vec::new();
    let mut counts: BTreeMap<_, (usize, usize)> = BTreeMap::new();
    let mut refused: BTreeMap<String, usize> = BTreeMap::new();
    for path in files(part) {
        let name = path.display();
        let mut bytes = std::fs::read(&path).unwrap();
        let Ok(told) = fcs_raw::inspect(&bytes) else {
            continue;
        };
        let rendered = told.source == Some(fcs_raw::Source::Rendered);
        if told.format != Format::Dng && !rendered {
            let jpegs = told
                .previews
                .iter()
                .filter(|p| p.encoding == Encoding::Jpeg);
            let Some(largest) = jpegs.max_by_key(|p| p.width * p.height) else {
                continue;
            };
            let Ok(jpeg) = largest.extract(&bytes) else {
                continue;
            };
            bytes = jpeg;
        }
        let change = |xmp: &mut fcs_raw::metadata::Xmp| {
            let mut said = fcs_raw::metadata::Editorial::from_xmp(xmp);
            said.set(Field::Caption, caption.clone());
            said.write_to(xmp)?;
            xmp.set(Property::text(ns::DC, "source", &long));
            Ok(())
        };
        let mut all = vec![(None, bytes)];
        if let Ok(raw) = fcs_raw::decode(&all[0].1) {
            let (edit, view) = (DevelopParams::default(), View::fit(200));
            let small = Editor::new(&raw).render_rgb8(&edit, &view, &Control::default());
            let (small, said) = (small.unwrap(), read(&all[0].1).unwrap());
            let picture = Picture::rgb8(&small, fcs_raw::ColorSpace::Srgb);
            for (kind, codec) in [("png", Codec::Png), ("jxl", Codec::JpegXl)] {
                let made = Export::new(codec).metadata(&said).encode(&picture);
                all.push((Some(kind), made.unwrap()));
            }
        }
        for (kind, bytes) in &all {
            let before = read(bytes).unwrap();
            let old = match photo(bytes) {
                Ok(old) => old,
                Err(e) => {
                    *refused.entry(e.to_string()).or_default() += 1;
                    continue;
                }
            };
            let mut check = |redact: Redact| {
                let out = match updated(bytes, change, redact) {
                    Ok(out) => out,
                    Err(e) => {
                        *refused.entry(e.to_string()).or_default() += 1;
                        return false;
                    }
                };
                let (after, new) = (read(&out).unwrap(), photo(&out));
                let xmp = after.xmp.as_ref().unwrap();
                let source = xmp.text(ns::DC, "source");
                let same = [
                    ("photo", new.as_ref() == Ok(&old)),
                    (
                        "caption",
                        after.editorial.get(Field::Caption) == Some(&caption),
                    ),
                    ("long text", source == Some(&long)),
                    (
                        "conflicts",
                        after.conflicts.iter().all(|c| c.field != Field::Caption),
                    ),
                    (
                        "shot",
                        format!("{:?}", before.shot) == format!("{:?}", after.shot),
                    ),
                    ("profile", before.icc == after.icc),
                ];
                let bad = same.iter().filter(|s| !s.1).map(|s| s.0);
                let mut bad: Vec<&str> = bad.collect();
                let note = |m: &fcs_raw::metadata::Metadata| format!("{:?}", m.camera);
                if redact == Redact::default() && note(&before) != note(&after) {
                    bad.push("maker note");
                }
                if redact == Redact::ALL {
                    let serial = [&after.body_serial, &after.lens_serial];
                    let there = after.gps.is_some() || serial.iter().any(|s| s.is_some());
                    if there || after.camera.vendor.is_some() {
                        bad.push("redaction");
                    }
                }
                if !bad.is_empty() {
                    wrong.push(format!("{name} {kind:?}: {}", bad.join(", ")));
                }
                true
            };
            let count = counts.entry(kind.unwrap_or("own")).or_insert((0, 0));
            count.0 += usize::from(check(Redact::default()));
            count.1 += usize::from(check(Redact::ALL));
        }
    }
    say(&format!(
        "part {part}: changed and redacted {counts:?}, refused {refused:?}"
    ));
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
        // A camera's own picture has been corrected.
        if raw.lens.is_some() && !raw.source.is_sensor() {
            wrong.push(format!("{name}: lens data for a finished picture"));
        }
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

/// How the camera wrote the file, as the sample's name tells it: raw.pixls.us names each
/// `<maker> - <model> - <mode> (<shape>)`.
fn mode(path: &Path) -> String {
    let stem = path.file_stem().unwrap().to_string_lossy();
    let model = path.parent().and_then(Path::file_name).unwrap();
    let rest = stem.split_once(&format!("{} - ", model.to_string_lossy()));
    let rest = rest.map_or("", |(_, rest)| rest);
    // The shape, as `(3_2)` or alone, says nothing of the file.
    let is_shape = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '_' | '.'))
    };
    let mut words: Vec<&str> = rest.split(' ').collect();
    words.pop_if(|w| is_shape(w.trim_matches(['(', ')'])));
    match words[..] {
        // The bits of a sample and of what they are stored in.
        [a, b, ..] if a == b => words[1..].join(" "),
        _ => words.join(" "),
    }
}

/// What decoding gives for a table of what works: what the samples are, whose colours the
/// editor takes, and whether the file has corrections for the lens that it applies.
fn worked(bytes: &[u8]) -> [&'static str; 3] {
    let raw = match fcs_raw::decode(bytes) {
        Ok(raw) => raw,
        Err(fcs_raw::Error::Damaged(_)) => return ["damaged sample", "", ""],
        Err(_) => return ["not read", "", ""],
    };
    let samples = match raw.source {
        Source::Mosaic => "mosaic",
        Source::Monochrome => "monochrome",
        Source::LinearRaw => "linear",
        Source::Rendered => "finished picture",
        Source::EmbeddedJpeg => "preview only",
        _ => "other",
    };
    let mut params = DevelopParams::default();
    params.rendering = Rendering::Calibrated;
    let editor = Editor::new(&raw);
    let colours = match editor.profile_used(&params).unwrap().source {
        ColorSource::Profile => "file's profile",
        ColorSource::Matrix => "file's matrix",
        ColorSource::Measured => "measured",
        ColorSource::Preview => "preview",
        ColorSource::Maker => "maker's",
        _ => "",
    };
    let corrected = raw.lens.is_some() || raw.warp.is_some();
    [samples, colours, if corrected { "yes" } else { "" }]
}

/// What the files of one model gave.
#[derive(Default)]
struct Given {
    files: usize,
    firmware: BTreeSet<String>,
    modes: BTreeSet<String>,
    worked: [BTreeSet<&'static str>; 3],
    notes: [bool; 8],
}

#[test]
fn metadata_is_read_alike_from_bytes_and_a_reader() {
    let files: Vec<PathBuf> = (0..PARTS).flat_map(files).collect();
    let table = std::env::var_os("FCS_RAW_TABLE");
    let rows: Vec<_> = files
        .par_iter()
        .filter_map(|path| {
            let bytes = std::fs::read(path).unwrap();
            let read = fcs_raw::metadata::read(&bytes);
            let streamed = fcs_raw::metadata::read_from(Cursor::new(&bytes));
            if let Err(e @ fcs_raw::Error::Unrecognized(_)) = &read {
                // What is no photo is refused by both, and by the decoder.
                let same = streamed.is_err_and(|other| other.to_string() == e.to_string());
                let refused = fcs_raw::decode(&bytes).is_err();
                assert!(same && refused, "{}: {e}", path.display());
                return None;
            }
            let (mut read, streamed) = (read.unwrap(), streamed.unwrap());
            for (whole, part) in read.tags.iter_mut().zip(&streamed.tags) {
                // A reader is spared the longest values: whole pictures, mostly.
                if part.value == Value::Unread {
                    whole.value = Value::Unread;
                }
            }
            // As text: Panasonic writes numbers that are none, which equal nothing.
            let alike = format!("{read:?}") == format!("{streamed:?}");
            assert!(alike, "{}", path.display());
            table.as_ref()?;
            let maker = path.components().rev().nth(2)?;
            let maker = maker.as_os_str().to_string_lossy().into_owned();
            let folder = path.parent()?.file_name()?.to_string_lossy().into_owned();
            let model = read.shot.model.unwrap_or(folder);
            Some((maker, model, mode(path), worked(&bytes), read.camera))
        })
        .collect();
    let Some(to) = table else {
        return;
    };
    let mut table: BTreeMap<_, Given> = BTreeMap::new();
    for (maker, model, mode, worked, notes) in rows {
        let row = table.entry((maker, model.trim().to_owned())).or_default();
        row.files += 1;
        let columns = given(&notes);
        row.firmware.extend(notes.firmware);
        let unread = matches!(worked[0], "not read" | "preview only" | "damaged sample");
        row.modes.extend(match (mode.is_empty(), unread) {
            (true, _) => None,
            (_, true) => Some(format!("{mode}: {}", worked[0])),
            _ => Some(mode),
        });
        for (all, one) in row.worked.iter_mut().zip(worked) {
            all.extend((!one.is_empty()).then_some(one));
        }
        for (all, one) in row.notes.iter_mut().zip(columns) {
            *all |= one;
        }
    }
    let mut text = String::from(
        "# What each model's sample files gave\n\nWritten by `tests/corpus.rs` from its sample \
         files; [METADATA.md](METADATA.md#what-the-models-table-says) says what each column is. \
         An empty cell means that no sample file of the model gave a value: the camera has none, \
         did not say, or keeps it where this crate does not read it. A model, or a mode, that is \
         not here has not been tested; one that is here and not read says so.\n",
    );
    let mut last = String::new();
    let list = |set: &BTreeSet<String>| set.iter().cloned().collect::<Vec<_>>().join("; ");
    for ((maker, model), row) in &table {
        if *maker != last {
            text += &format!(
                "\n## {maker}\n\n| Model | Firmware | Files | Modes | Samples | Colours | Lens \
                 corrected | Shutter count | Lens number | Focus mode | Focus areas | Focus point \
                 | Style | Tone | Lens correction |\n|{}\n",
                "---|".repeat(15)
            );
            last.clone_from(maker);
        }
        let worked = row.worked.each_ref().map(|set| {
            let words: Vec<&str> = set.iter().copied().collect();
            words.join(", ")
        });
        let notes = row.notes.map(|c| if c { "yes" } else { "" });
        text += &format!(
            "| {model} | {} | {} | {} | {} | {} |\n",
            list(&row.firmware),
            row.files,
            list(&row.modes),
            worked.join(" | "),
            notes.join(" | ")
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
    let Some(dir) = required::folder("FCS_RAW_CORPUS") else {
        return;
    };
    let bytes = std::fs::read(dir.join(LARGE[which])).unwrap();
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

/// A Bayer and an X-Trans photo, and a DNG whose profile is taken for a DCP file, if any.
const MOVED: [(&str, Option<&str>); 2] = [
    (
        "Canon/EOS 5D Mark III/Canon - EOS 5D Mark III.CR2",
        Some(
            "Adobe DNG Converter/Canon EOS 5D Mark III/Adobe DNG Converter - Canon EOS 5D Mark III \
             - 16bit 16bit uncompressed (3_2).DNG",
        ),
    ),
    (
        "Fujifilm/X-T2/Fujifilm - X-T2 - 14bit 14bit compressed (3_2).RAF",
        None,
    ),
];

/// A lens in Lensfun's format, made up, that bends as much as `k`.
fn lens_file(k: f32) -> String {
    format!(
        r#"<lensdatabase version="2"><lens><maker>Acme</maker><model>Acme 50mm</model>
        <cropfactor>1</cropfactor><calibration>
        <distortion model="poly3" focal="50" k1="{k}"/>
        <vignetting model="pa" focal="50" aperture="4" distance="10" k1="-0.3" k2="0.1" k3="-0.05"/>
        </calibration></lens></lensdatabase>"#
    )
}

/// An edit reopened from its files alone, in this order: the photo, its sidecar, `lens.xml` and
/// `camera.dcp`. The names of the last two are looked for, not said.
fn reopened(dir: &Path, lens: &str) -> (Editor, DevelopParams) {
    let bytes = std::fs::read(dir.join("photo.raw")).unwrap();
    let raw = fcs_raw::decode(&bytes).unwrap();
    let sidecar = fcs_raw::metadata::Sidecar::open(dir.join("photo.xmp")).unwrap();
    let params = sidecar.xmp.recipe().unwrap().unwrap();
    let shooting = Shooting {
        focal_length: 50.0,
        aperture: 4.0,
        distance: 10.0,
        crop_factor: 1.0,
    };
    let size = (raw.crop.2, raw.crop.3);
    let lens = LensProfile::from_lensfun(lens, "Acme 50mm", shooting, size).unwrap();
    let mut editor = Editor::new(raw);
    editor.set_lens(Some(lens)).unwrap();
    if let Ok(dcp) = std::fs::read(dir.join("camera.dcp")) {
        let dcp = ColorProfile::from_dcp(&dcp).unwrap();
        editor.set_profile(Some(dcp)).unwrap();
    }
    (editor, params)
}

/// How far, of 1 for white, a picture may be from the one saved with the edit.
const TOLERANCE: f32 = 1.0 / 2000.0;

/// An edit with its photo, sidecar and profiles makes the same picture in another place, and says
/// so where a profile is missing or another. `FCS_RAW_PACK=<folder>` keeps the files there, and a
/// run that finds them only opens them: make them on one computer and run it on another.
#[rstest]
fn an_edit_moves_with_its_profiles(#[values(0, 1)] which: usize) {
    let pack = std::env::var_os("FCS_RAW_PACK");
    let own = std::env::temp_dir().join(format!("fcs-raw-pack-{}", std::process::id()));
    let dir = pack
        .as_ref()
        .map_or(own.clone(), PathBuf::from)
        .join(which.to_string());
    let view = View::fit(1200);
    let lens = lens_file(-0.02);
    if !dir.join("reference.f32").exists() {
        let Some(corpus) = required::folder("FCS_RAW_CORPUS") else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let (photo, dng) = MOVED[which];
        std::fs::copy(corpus.join(photo), dir.join("photo.raw")).unwrap();
        let mut params = far_reaching();
        params.frame.crop = Some([0.1, 0.15, 0.7, 0.6]);
        if let Some(dng) = dng {
            // A DCP is a TIFF by another number, and a DNG has its profile where a DCP does.
            let mut dcp = std::fs::read(corpus.join(dng)).unwrap();
            assert_eq!(&dcp[..4], b"II*\0");
            dcp[2..4].copy_from_slice(b"RC");
            params.profile = ColorProfile::from_dcp(&dcp)
                .unwrap()
                .name()
                .map(str::to_owned);
            assert!(params.profile.is_some());
            std::fs::write(dir.join("camera.dcp"), dcp).unwrap();
        }
        let mut sidecar = fcs_raw::metadata::Sidecar::open(dir.join("photo.xmp")).unwrap();
        sidecar.xmp.set_recipe(&params);
        sidecar.save().unwrap();
        let (editor, params) = reopened(&dir, &lens);
        sidecar.xmp.set_recipe(&editor.recorded(&params).unwrap());
        sidecar.save().unwrap();
        let picture = editor.render(&params, &view, &Control::default()).unwrap();
        let bytes: Vec<u8> = picture
            .pixels
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        std::fs::write(dir.join("reference.f32"), bytes).unwrap();
    }
    let (mut editor, params) = reopened(&dir, &lens);
    assert_eq!(editor.problems(&params), []);
    let picture = editor.render(&params, &view, &Control::default()).unwrap();
    let reference = std::fs::read(dir.join("reference.f32")).unwrap();
    let (reference, _) = reference.as_chunks::<4>();
    assert_eq!(reference.len(), picture.pixels.len());
    let pairs = picture.pixels.iter().zip(reference);
    let off = pairs.map(|(a, b)| (a - f32::from_le_bytes(*b)).abs());
    let worst = off.fold(0.0f32, f32::max);
    say(&format!("moved edit {which}: off by {worst:e} at most"));
    assert!(worst <= TOLERANCE, "{worst}");

    // Without the lens, with another of its name, and with another camera profile of its name.
    let refused = |editor: &Editor, what: &str| {
        let problems = editor.problems(&params);
        assert!(
            problems.iter().any(|p| p.to_string().contains(what)),
            "{problems:?}"
        );
        let render = editor.render(&params, &view, &Control::default());
        assert!(matches!(render, Err(fcs_raw::Error::Inconsistent(_))));
    };
    editor.set_lens(None).unwrap();
    refused(&editor, "lens profile \"Acme 50mm\" was not given");
    refused(
        &reopened(&dir, &lens_file(-0.03)).0,
        "lens profile \"Acme 50mm\" is not the one",
    );
    if let Ok(mut dcp) = std::fs::read(dir.join("camera.dcp")) {
        let same = ColorProfile::from_dcp(&dcp).unwrap();
        let (mut editor, _) = reopened(&dir, &lens);
        // The first of its first matrix's numbers, a little more.
        let at = first_matrix(&dcp);
        dcp[at] ^= 4;
        let other = ColorProfile::from_dcp(&dcp).unwrap();
        assert!(other.name() == same.name() && other != same);
        editor.set_profile(Some(other)).unwrap();
        refused(&editor, "is not the one the edit was made with");
    }
    if pack.is_none() {
        let _ = std::fs::remove_dir_all(own.join(which.to_string()));
        let _ = std::fs::remove_dir(&own);
    }
}

/// Where the numbers of ColorMatrix1 (50721) are in a little-endian TIFF.
fn first_matrix(file: &[u8]) -> usize {
    let long = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    let ifd = long(4);
    let count = usize::from(u16::from_le_bytes([file[ifd], file[ifd + 1]]));
    let mut entries = (0..count).map(|i| ifd + 2 + i * 12);
    let entry = entries.find(|&e| file[e..e + 2] == 50721u16.to_le_bytes());
    long(entry.unwrap() + 8)
}
