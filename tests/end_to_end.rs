//! The documented examples, run from a raw file to finished ones as a program would use them.

#[path = "../examples/batch.rs"]
mod batch;
#[path = "../examples/edit.rs"]
mod edit;
#[path = "../examples/folder.rs"]
mod folder;

use fcs_raw::metadata::{Editorial, Field, Sidecar};
use googletest::prelude::*;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

const WIDTH: u32 = 240;
const HEIGHT: u32 = 160;

/// A DNG of a sensor that saw a warm ramp, brighter to the right, taken with the camera on its
/// side: little-endian, one directory, one strip.
fn dng() -> Vec<u8> {
    let sample = |i: u32| {
        let (x, y) = (i % WIDTH, i / WIDTH);
        // Red, green and blue of the Bayer filter, as this camera sees grey.
        let gain = [[60, 100], [100, 40]][y as usize % 2][x as usize % 2];
        (500 + x * gain) as u16
    };
    let strip = (0..WIDTH * HEIGHT).flat_map(|i| sample(i).to_le_bytes());
    let short = |tag: u16, v: &[u16]| {
        let bytes: Vec<u8> = v.iter().flat_map(|v| v.to_le_bytes()).collect();
        (tag, 3u16, v.len(), bytes)
    };
    let long = |tag: u16, v: u32| (tag, 4u16, 1, v.to_le_bytes().to_vec());
    let ratios = |tag: u16, kind: u16, v: &[u32]| {
        let bytes = v
            .iter()
            .flat_map(|v| [v.to_le_bytes(), 100u32.to_le_bytes()]);
        (tag, kind, v.len(), bytes.collect::<Vec<_>>().concat())
    };
    let text = |tag: u16, v: &str| (tag, 2u16, v.len() + 1, [v.as_bytes(), &[0]].concat());
    let mut entries = [
        long(254, 0),
        long(256, WIDTH),
        long(257, HEIGHT),
        short(258, &[16]),
        short(259, &[1]),
        short(262, &[32803]),
        text(271, "Acme"),
        text(272, "One"),
        long(273, 0),
        short(274, &[6]),
        short(277, &[1]),
        long(278, HEIGHT),
        long(279, WIDTH * HEIGHT * 2),
        text(306, "2026:01:02 03:04:05"),
        short(33421, &[2, 2]),
        (33422, 1, 4, vec![0, 1, 1, 2]),
        (50706, 1, 4, vec![1, 4, 0, 0]),
        text(50708, "Acme One"),
        short(50714, &[500]),
        short(50717, &[25000]),
        ratios(50721, 10, &[90, 0, 0, 0, 100, 0, 0, 0, 80]),
        ratios(50728, 5, &[60, 100, 40]),
        short(50778, &[21]),
    ];
    let mut at = 8 + 2 + entries.len() * 12 + 4;
    let ends: Vec<usize> = (entries.iter())
        .map(|e| {
            let here = at;
            at += if e.3.len() > 4 {
                e.3.len() + e.3.len() % 2
            } else {
                0
            };
            here
        })
        .collect();
    entries[8].3 = (at as u32).to_le_bytes().to_vec();
    let mut out = b"II*\0\x08\0\0\0".to_vec();
    out.extend((entries.len() as u16).to_le_bytes());
    for ((tag, kind, count, bytes), place) in entries.iter().zip(&ends) {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend((*count as u32).to_le_bytes());
        let mut field = bytes.clone();
        if field.len() > 4 {
            field = (*place as u32).to_le_bytes().to_vec();
        }
        field.resize(4, 0);
        out.extend(field);
    }
    out.extend([0; 4]);
    for (.., bytes) in entries.iter().filter(|e| e.3.len() > 4) {
        out.extend(bytes);
        out.resize(out.len().next_multiple_of(2), 0);
    }
    out.extend(strip);
    out
}

/// A folder of its own, gone with the test.
struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        let place = std::env::temp_dir().join(format!("fcs-raw-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&place).unwrap();
        std::fs::write(place.join("photo.dng"), dng()).unwrap();
        std::fs::write(place.join("notes.txt"), "not a photo").unwrap();
        Self(place)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A photo taken on its side comes out upright, lighter by the exposure it was given, and with
/// what its sidecar says.
#[gtest]
fn a_photo_is_edited_and_exported_as_every_kind() {
    let place = Place::new("edit");
    let photo = place.0.join("photo.dng");
    let level = |stops: f32| {
        let out = place.0.join("out.jpg");
        edit::run(&photo, &out, stops).unwrap();
        let file = std::fs::read(&out).unwrap();
        let told = fcs_raw::inspect(&file).unwrap();
        assert_eq!(told.size, Some((HEIGHT as usize, WIDTH as usize)));
        assert_eq!(told.orientation, 1);
        assert_eq!(told.shot.model.as_deref(), Some("One"));
        let said = fcs_raw::metadata::read(&file).unwrap();
        assert_eq!(said.editorial.number(Field::Rating), Some(3));
        let image = fcs_raw::decode(&file).unwrap();
        // Half way down, now that the ramp goes that way, and grey.
        let at = (HEIGHT * WIDTH / 2 + HEIGHT / 2) as usize * 3;
        let [r, g, b] = [0, 1, 2].map(|c| image.data[at + c]);
        assert!(r.abs_diff(b).max(r.abs_diff(g)) < 1000, "{r} {g} {b}");
        g
    };
    let (first, second) = (level(0.0), level(1.0));
    expect_that!(second, gt(first));
    // The second time added to the first: both are in the one sidecar.
    let sidecar = Sidecar::open(Sidecar::find(&photo)).unwrap();
    expect_eq!(sidecar.xmp.recipe().unwrap().unwrap().exposure, 1.0);
    expect_eq!(
        Editorial::from_xmp(&sidecar.xmp).number(Field::Rating),
        Some(3)
    );

    for (name, start) in [
        ("out.png", &b"\x89PNG"[..]),
        ("out.tif", b"II*\0"),
        ("out.jxl", b"\0\0\0\x0CJXL "),
        ("out.dng", b"II*\0"),
    ] {
        let out = place.0.join(name);
        edit::run(&photo, &out, 0.0).unwrap();
        let file = std::fs::read(&out).unwrap();
        expect_true!(file.starts_with(start), "{name}");
    }
    let saved = std::fs::read(place.0.join("out.dng")).unwrap();
    let saved = fcs_raw::decode(&saved).unwrap();
    expect_eq!(saved.data, fcs_raw::decode(&dng()).unwrap().data);
    // The photo itself is as it was.
    expect_true!(std::fs::read(&photo).unwrap() == dng());
}

#[gtest]
fn a_folder_is_listed_and_exported() {
    let place = Place::new("batch");
    // A DNG with a preview in it, to be found.
    let photo = place.0.join("photo.dng");
    edit::run(&photo, &place.0.join("second.dng"), 0.0).unwrap();
    let pictures = place.0.join("pictures");
    expect_eq!(folder::run(&place.0, Some(&pictures)).unwrap(), 2);
    let preview = std::fs::read(pictures.join("second.dng.jpg")).unwrap();
    let told = fcs_raw::inspect(&preview).unwrap();
    expect_eq!(told.size, Some((HEIGHT as usize, WIDTH as usize)));
    expect_false!(pictures.join("photo.dng.jpg").exists());

    let out = place.0.join("out");
    let stop = AtomicBool::new(false);
    let (done, failed) = batch::run(&place.0, &out, 100, &stop).unwrap();
    expect_eq!((done, failed), (2, vec![]));
    let small = std::fs::read(out.join("photo.dng.jpg")).unwrap();
    expect_eq!(fcs_raw::inspect(&small).unwrap().size, Some((67, 100)));

    // What is made already is not made again, until its photo changes.
    let first = std::fs::metadata(out.join("photo.dng.jpg")).unwrap();
    batch::run(&place.0, &out, 50, &stop).unwrap();
    let again = std::fs::metadata(out.join("photo.dng.jpg")).unwrap();
    expect_eq!(first.modified().unwrap(), again.modified().unwrap());

    let stopped = place.0.join("stopped");
    let stop = AtomicBool::new(true);
    let (done, _) = batch::run(&place.0, &stopped, 100, &stop).unwrap();
    expect_eq!(done, 0);
    expect_eq!(std::fs::read_dir(&stopped).unwrap().count(), 0);
}

/// Stopped once and run again, a folder with a damaged file in it gives what it gives in one go.
#[gtest]
fn a_stopped_folder_goes_on_where_it_was() {
    let place = Place::new("resume");
    for i in 0..5 {
        std::fs::write(place.0.join(format!("{i}.dng")), dng()).unwrap();
    }
    let cut = &dng()[..dng().len() / 2];
    std::fs::write(place.0.join("2 cut.dng"), cut).unwrap();
    let files = |folder: &str| {
        let all = std::fs::read_dir(place.0.join(folder)).unwrap();
        let read = |e: std::io::Result<std::fs::DirEntry>| {
            let e = e.unwrap();
            (e.file_name(), std::fs::read(e.path()).unwrap())
        };
        all.map(read).collect::<std::collections::BTreeMap<_, _>>()
    };
    let go = AtomicBool::new(false);
    let (done, told) = batch::run(&place.0, &place.0.join("whole"), 100, &go).unwrap();
    expect_eq!((done, told.len()), (6, 1));
    let (parts, stop) = (place.0.join("parts"), AtomicBool::new(false));
    std::thread::scope(|s| {
        s.spawn(|| {
            while !parts.join("1.dng.jpg").exists() {
                std::thread::yield_now();
            }
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        batch::run(&place.0, &parts, 100, &stop).unwrap();
    });
    expect_true!(
        files("parts")
            .iter()
            .all(|(name, _)| !name.to_string_lossy().ends_with("part"))
    );
    batch::run(&place.0, &parts, 100, &go).unwrap();
    expect_true!(files("parts") == files("whole"));
}
