//! What every file of a folder says of its photo, a line each, to be compared with what ExifTool
//! says of the same (`tools/corpus/fields.py`).
//!
//! cargo run --release --example fields -- <folder> > fields.tsv

use rayon::prelude::*;
use std::path::{Path, PathBuf};

fn files(folder: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        match path.is_dir() {
            true => files(&path, out)?,
            false => out.push(path),
        }
    }
    Ok(())
}

const NAMES: [&str; 24] = [
    "File",
    "Model",
    "ISO",
    "Shutter",
    "Aperture",
    "FocalLength",
    "FocalLength35",
    "Bias",
    "Taken",
    "Subsecond",
    "Offset",
    "Orientation",
    "Lens",
    "ShutterCount",
    "MechanicalCount",
    "Program",
    "Metering",
    "Flash",
    "Artist",
    "Copyright",
    "BodySerial",
    "LensSerial",
    "Latitude",
    "Longitude",
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::args().nth(1).ok_or("fields <folder>")?;
    let mut all = Vec::new();
    files(Path::new(&root), &mut all)?;
    let line = |path: &PathBuf| -> Option<String> {
        let bytes = std::fs::read(path).ok()?;
        let m = fcs_raw::metadata::read(&bytes).ok()?;
        let name = path.strip_prefix(&root).ok()?.to_string_lossy();
        let number = |v: Option<f64>| v.map(|v| format!("{v}"));
        let whole = |v: Option<i64>| v.map(|v| v.to_string());
        use fcs_raw::metadata::{ExposureProgram as P, Metering as M};
        let program = m.program.map(|p| match p {
            P::Manual => 1,
            P::Program => 2,
            P::AperturePriority => 3,
            P::ShutterPriority => 4,
            P::Creative => 5,
            P::Action => 6,
            P::Portrait => 7,
            P::Landscape => 8,
            P::Bulb => 9,
            P::Other(v) => i64::from(v),
            _ => -1,
        });
        let metering = m.metering.map(|v| match v {
            M::Average => 1,
            M::CenterWeighted => 2,
            M::Spot => 3,
            M::MultiSpot => 4,
            M::Pattern => 5,
            M::Partial => 6,
            M::Other(v) => i64::from(v),
            _ => -1,
        });
        let taken = m.taken.as_ref();
        let place = m.gps.as_ref();
        let values = [
            Some(name.replace('\\', "/")),
            m.shot.model.clone(),
            whole(m.shot.iso.map(i64::from)),
            number(m.shot.shutter),
            number(m.shot.aperture),
            number(m.focal_length),
            number(m.focal_length_35mm),
            number(m.exposure_bias),
            taken.map(|t| t.local.clone()),
            taken.and_then(|t| t.subsecond.clone()),
            whole(taken.and_then(|t| t.offset).map(i64::from)),
            fcs_raw::inspect(&bytes)
                .ok()
                .map(|i| i.orientation.to_string()),
            m.shot.lens.clone(),
            whole(m.camera.shutter_count.map(i64::from)),
            whole(m.camera.mechanical_count.map(i64::from)),
            whole(program),
            whole(metering),
            whole(m.flash.map(|f| i64::from(f.0))),
            m.artist.clone(),
            m.copyright.clone(),
            m.body_serial.clone(),
            m.lens_serial.clone(),
            number(place.and_then(|g| g.latitude)),
            number(place.and_then(|g| g.longitude)),
        ];
        let plain =
            |v: Option<String>| v.unwrap_or_default().replace(['\t', '\n', '\r', '\0'], " ");
        Some(values.map(plain).join("\t"))
    };
    let mut lines: Vec<String> = all.par_iter().filter_map(line).collect();
    lines.sort();
    println!("{}", NAMES.join("\t"));
    lines.iter().for_each(|line| println!("{line}"));
    Ok(())
}
