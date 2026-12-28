//! Opt-in: `FCS_RAW_SAMPLES=<dir>` decodes every DNG under the folder with fcs-raw and with
//! rawler, and requires the same samples wherever rawler can read the file. rawler is a
//! dev-dependency only, the oracle here; it is never linked into the library.

use rayon::prelude::*;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// To the terminal itself: the harness hides what a passing test prints.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "rawler parity: {text}");
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a readable folder").flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dng"))
        {
            out.push(path);
        }
    }
}

/// Renames every entry of an opcode list (tags 51008, 51009 and 51022, of bytes) to a tag nobody
/// reads: fcs-raw applies those opcodes to the samples, and rawler does not.
fn without_opcodes(mut bytes: Vec<u8>) -> Vec<u8> {
    let little = bytes.starts_with(b"II");
    let word = |v: u16| {
        if little {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        }
    };
    let entries = [51008, 51009, 51022]
        .map(|tag| [1, 7].map(|kind| [word(tag), word(kind)].concat()))
        .concat();
    let found: Vec<usize> = (0..bytes.len().saturating_sub(4))
        .filter(|&i| entries.iter().any(|e| bytes[i..i + 4] == **e))
        .collect();
    for i in found {
        bytes[i..i + 2].copy_from_slice(&word(0xfffe));
    }
    bytes
}

/// Files of raw.pixls.us that rawler 0.8 misreads: Samsung's lossless linear light, and DNG 1.0's
/// own lossless JPEG. Adobe's DNG SDK 1.7.1 makes the same picture of each as of this crate's
/// samples of it, saved as a DNG.
const WRONG: [&str; 5] = [
    "Galaxy S21 Ultra",
    "Galaxy S22 Ul",
    "Galaxy S23",
    "YI 4K",
    "YIAC 3",
];

/// How the two agree, or what is wrong.
fn compared(path: &Path) -> Result<&'static str, String> {
    let bytes = without_opcodes(std::fs::read(path).unwrap());
    let ours = fcs_raw::decode(&bytes);
    let source = rawler::rawsource::RawSource::new_from_slice(&bytes);
    let theirs = std::panic::catch_unwind(|| {
        rawler::decode(&source, &rawler::decoders::RawDecodeParams::default())
    });
    let Ok(Ok(theirs)) = theirs else {
        return match ours {
            Ok(_) => Ok("read by fcs-raw alone"),
            Err(_) => Ok("read by neither"),
        };
    };
    let ours = ours.map_err(|e| format!("only rawler reads it: {e}"))?;
    let developed = ours.develop().map_err(|e| format!("develop: {e}"))?;
    if developed.pixels.len() != developed.width * developed.height * 3 {
        return Err("a picture of another size than it says".into());
    }
    let size = (theirs.width, theirs.height, theirs.cpp);
    if (ours.width, ours.height, ours.cpp) != size {
        return Err(format!(
            "{}x{}x{}, not {size:?}",
            ours.width, ours.height, ours.cpp
        ));
    }
    let data = match (&theirs.data, &ours.floats) {
        (rawler::RawImageData::Integer(data), _) => data,
        (rawler::RawImageData::Float(data), Some(floats)) => {
            let differing = floats.iter().zip(data).filter(|(a, b)| a != b).count();
            return match differing {
                0 => Ok("the same, as floats"),
                n => Err(format!("{n} of {} floats differ", data.len())),
            };
        }
        (rawler::RawImageData::Float(_), None) => return Err("floats from rawler alone".into()),
    };
    let pairs = || ours.data.iter().zip(data);
    if pairs().all(|(a, b)| a == b) {
        return Ok("the same");
    }
    if WRONG
        .iter()
        .any(|name| path.to_string_lossy().contains(name))
    {
        return Ok("misread by rawler");
    }
    let white = f64::from(ours.white[0]);
    // rawler dithers between the entries of a linearization table, overflowing to black at the
    // top entry, and its lossy-JPEG decode rounds differently. So: close on average, and
    // every large disagreement is a white of ours that rawler wrapped.
    let sum: f64 = pairs().map(|(a, b)| f64::from(a.abs_diff(*b))).sum();
    let mean = sum / data.len() as f64;
    let unexplained = pairs()
        .filter(|&(&a, &b)| f64::from(a.abs_diff(b)) > white / 4.0 && f64::from(a) < white * 0.9)
        .count();
    let dithered = has_table(&bytes);
    if (ours.cpp == 1 && !dithered) || mean >= white / 100.0 || unexplained > 0 {
        let differing = pairs().filter(|(a, b)| a != b).count();
        return Err(format!(
            "{differing} of {} differ, {mean:.1} of {white} on average, {unexplained} by much",
            data.len()
        ));
    }
    match dithered {
        true => Ok("close, as rawler dithers a table"),
        false => Ok("close, as lossy"),
    }
}

/// Whether the file has a LinearizationTable (50712) of 16-bit words.
fn has_table(bytes: &[u8]) -> bool {
    let little = [[0x18, 0xc6], [3, 0]].concat();
    let big = [[0xc6, 0x18], [0, 3]].concat();
    bytes.windows(4).any(|w| w == little || w == big)
}

#[test]
fn dngs_match_rawler_sample_for_sample() {
    let Some(dir) = std::env::var_os("FCS_RAW_SAMPLES") else {
        say("SKIPPED, as FCS_RAW_SAMPLES is not set");
        return;
    };
    let mut files = Vec::new();
    walk(Path::new(&dir), &mut files);
    assert!(!files.is_empty(), "no DNG under {}", dir.display());
    // Few at once, as each is held several times over.
    let pool = rayon::ThreadPoolBuilder::new().num_threads(6).build();
    let found: Vec<_> = pool.unwrap().install(|| {
        let one = |path: &PathBuf| (path.clone(), compared(path));
        files.par_iter().with_max_len(1).map(one).collect()
    });
    let (mut counts, mut wrong) = (BTreeMap::new(), Vec::new());
    for (path, result) in found {
        match result {
            Ok(kind) => *counts.entry(kind).or_insert(0) += 1,
            Err(e) => wrong.push(format!("{}: {e}", path.display())),
        }
    }
    say(&format!(
        "{} DNGs: {counts:?}, {} wrong",
        files.len(),
        wrong.len()
    ));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
