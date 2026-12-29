//! What every file of a folder decodes to, how long that takes and what the picture looks like,
//! for one release to be compared with another.
//!
//! cargo run --release --example report -- <folder> [<folder in it>...] > new.tsv
//! cargo run --release --example report -- old.tsv new.tsv [<manifest>]
//! cargo run --release --example report -- time <folder> <list of files> > times.tsv
//!
//! With a manifest (tools/corpus) every file must come out as it says, and files that are not in
//! it are counted but not named: they may be somebody's own.

use fcs_raw::{Error, Raw, Rgb8, Source};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

type Failed = Box<dyn std::error::Error>;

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

/// The averages of the picture's parts, 4 across and 4 down.
fn seen(image: &Rgb8) -> String {
    let (mut sums, mut counts) = ([0u64; 48], [0u64; 16]);
    for (i, p) in image.pixels.as_chunks::<3>().0.iter().enumerate() {
        let (x, y) = (i % image.width, i / image.width);
        let part = y * 4 / image.height * 4 + x * 4 / image.width;
        counts[part] += 1;
        (0..3).for_each(|c| sums[part * 3 + c] += u64::from(p[c]));
    }
    let mean =
        |(i, &sum): (usize, &u64)| format!("{:.1}", sum as f64 / counts[i / 3].max(1) as f64);
    let means: Vec<String> = sums.iter().enumerate().map(mean).collect();
    means.join(",")
}

/// FNV-1a.
fn hash(samples: &[u16]) -> u64 {
    let step = |h: u64, &v: &u16| (h ^ u64::from(v)).wrapping_mul(0x100_0000_01b3);
    samples.iter().fold(0xcbf2_9ce4_8422_2325, step)
}

/// What a file's samples are, or `none`, and in what state it was.
fn kind(raw: &fcs_raw::Result<Raw>) -> (&'static str, &'static str) {
    let raw = match raw {
        Ok(raw) => raw,
        Err(Error::Unrecognized(_)) => return ("none", "refused, not a photo"),
        Err(Error::Unsupported(_)) => return ("none", "refused, unsupported"),
        Err(Error::TooLarge(_)) => return ("none", "refused, too large"),
        Err(_) => return ("none", "refused, damaged"),
    };
    let source = match raw.source {
        Source::LinearRaw => "linear raw",
        Source::Rendered => "finished picture",
        Source::EmbeddedJpeg => "embedded JPEG",
        _ => "sensor",
    };
    (source, if raw.partial { "partial" } else { "whole" })
}

/// Milliseconds to decode and to develop each file of a list, best of five.
fn time(folder: &Path, list: &str) -> Result<(), Failed> {
    for name in std::fs::read_to_string(list)?.lines() {
        let bytes = std::fs::read(folder.join(name)).map_err(|e| format!("{name}: {e}"))?;
        let mut best = [f64::INFINITY; 2];
        for _ in 0..5 {
            let start = Instant::now();
            let raw = fcs_raw::decode(&bytes)?;
            let decoded = Instant::now();
            raw.develop()?;
            let took = [decoded - start, decoded.elapsed()].map(|t| t.as_secs_f64() * 1e3);
            best = [0, 1].map(|i| took[i].min(best[i]));
        }
        println!("{name}\t{:.1}\t{:.1}", best[0], best[1]);
    }
    Ok(())
}

fn record(folder: &Path, parts: &[String]) -> Result<(), Failed> {
    let mut all = Vec::new();
    for part in parts {
        files(&folder.join(part), &mut all)?;
    }
    if parts.is_empty() {
        files(folder, &mut all)?;
    }
    if all.is_empty() {
        return Err(format!("no files under {}", folder.display()).into());
    }
    all.sort();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    for path in all {
        let name = path
            .strip_prefix(folder)?
            .display()
            .to_string()
            .replace('\\', "/");
        let bytes = std::fs::read(&path)?;
        let start = Instant::now();
        let raw = fcs_raw::decode(&bytes);
        let (kind, state) = kind(&raw);
        let raw = match raw {
            Ok(raw) => raw,
            Err(e) => {
                println!("{name}\t{kind}\t{state}\t{:.1}\t0\t\t{e}", ms(start));
                continue;
            }
        };
        let decode = ms(start);
        let start = Instant::now();
        let image = raw.develop()?;
        let develop = ms(start);
        let samples = hash(&raw.data);
        println!(
            "{name}\t{kind}\t{state}\t{decode:.1}\t{develop:.1}\t{samples:016x}\t{}",
            seen(&image)
        );
    }
    Ok(())
}

struct Row {
    kind: String,
    state: String,
    decode: f64,
    develop: f64,
    samples: String,
    seen: Vec<f64>,
}

fn load(path: &str) -> Result<BTreeMap<String, Row>, Failed> {
    let mut out = BTreeMap::new();
    for line in std::fs::read_to_string(path)?.lines() {
        let [name, kind, state, decode, develop, samples, seen] =
            line.splitn(7, '\t').collect::<Vec<_>>()[..]
        else {
            return Err(format!("{path}: not a report's line: {line}").into());
        };
        let row = Row {
            kind: kind.into(),
            state: state.into(),
            decode: decode.parse()?,
            develop: develop.parse()?,
            samples: samples.into(),
            // An error's message, for a file refused.
            seen: seen.split(',').map_while(|v| v.parse().ok()).collect(),
        };
        out.insert(name.into(), row);
    }
    Ok(out)
}

/// What a manifest says of each file: its kind and state.
fn expected(manifest: &str) -> Result<BTreeMap<String, [String; 2]>, Failed> {
    let text = std::fs::read_to_string(manifest)?;
    let mut out = BTreeMap::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let [name, _, kind, state, _] = line.split('\t').collect::<Vec<_>>()[..] else {
            return Err(format!("{manifest}: not a manifest's line: {line}").into());
        };
        out.insert(name.into(), [kind.into(), state.into()]);
    }
    Ok(out)
}

/// Prints how the reports differ. An error if a file is not as the manifest says.
fn compare(old: &str, new: &str, manifest: Option<&str>) -> Result<(), Failed> {
    let (old, new) = (load(old)?, load(new)?);
    let expected = manifest.map(expected).transpose()?;
    let named = |name: &str| match &expected {
        Some(known) if !known.contains_key(name) => "(a file that is not in the manifest)".into(),
        _ => name.to_owned(),
    };
    // By what the samples are and by state, apart: a damaged file still has a source.
    let mut kinds: BTreeMap<&str, (usize, [f64; 4])> = BTreeMap::new();
    let mut states: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut resampled, mut looks, mut compared) = (Vec::new(), Vec::new(), 0);
    let mut wrong = Vec::new();
    for (name, now) in &new {
        *states.entry(&now.state).or_default() += 1;
        let kind = kinds.entry(&now.kind).or_default();
        kind.0 += 1;
        let Some(was) = old.get(name) else { continue };
        compared += 1;
        let times = [was.decode, now.decode, was.develop, now.develop];
        kind.1.iter_mut().zip(times).for_each(|(sum, t)| *sum += t);
        if (&was.kind, &was.state) != (&now.kind, &now.state) {
            let (was, now) = ([&was.kind, &was.state], [&now.kind, &now.state]);
            println!("{}: {was:?} is now {now:?}", named(name));
        }
        if was.samples != now.samples {
            resampled.push(name);
        }
        if was.seen.len() == now.seen.len() && !now.seen.is_empty() {
            let pairs = was.seen.iter().zip(&now.seen);
            let off = pairs.map(|(a, b)| (a - b).abs()).sum::<f64>() / now.seen.len() as f64;
            looks.push((off, name));
        }
    }
    for (name, want) in expected.iter().flatten() {
        let got = new.get(name).map(|r| [r.kind.clone(), r.state.clone()]);
        if got.as_ref() != Some(want) {
            wrong.push(format!("{name}: {want:?} expected, {got:?}"));
        }
    }
    let skipped = new.keys().filter(|n| !old.contains_key(*n)).count();
    let strange = expected.as_ref().map_or(0, |known| {
        new.keys().filter(|n| !known.contains_key(*n)).count()
    });
    println!(
        "{} files found and tried, {strange} of them not in the manifest; {compared} compared, \
         {skipped} skipped as the old report has them not.\n",
        new.len()
    );
    for name in old.keys().filter(|name| !new.contains_key(*name)) {
        println!("{}: not in the new report", named(name));
    }
    println!("| State | Files |\n|---|---|");
    for (state, count) in &states {
        println!("| {state} | {count} |");
    }
    println!(
        "\n| Samples | Files | Decode, s: old | new | Develop, s: old | new |\n|---|---|---|---|---|---|"
    );
    for (kind, (count, times)) in &kinds {
        let times = times.map(|t| format!("{:.1}", t / 1e3)).join(" | ");
        println!("| {kind} | {count} | {times} |");
    }
    looks.sort_by(|a, b| b.0.total_cmp(&a.0));
    let over = |limit: f64| looks.iter().filter(|(off, _)| *off > limit).count();
    println!("\n{} files have other samples:", resampled.len());
    for name in resampled.iter().take(20) {
        println!("  {}", named(name));
    }
    println!(
        "Of {} pictures, {} differ by over 0.1 levels of 255 on average, {} by over 1 and {} by over 5:",
        looks.len(),
        over(0.1),
        over(1.0),
        over(5.0)
    );
    for (off, name) in looks.iter().filter(|(off, _)| *off > 1.0).take(20) {
        println!("  {off:.1} {}", named(name));
    }
    match wrong.is_empty() {
        true => Ok(()),
        false => Err(format!("not as the manifest says:\n{}", wrong.join("\n")).into()),
    }
}

fn main() -> Result<(), Failed> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match &args[..] {
        [word, folder, list] if word == "time" => time(Path::new(folder), list),
        [folder, parts @ ..] if Path::new(folder).is_dir() => record(Path::new(folder), parts),
        [old, new] => compare(old, new, None),
        [old, new, manifest] => compare(old, new, Some(manifest)),
        _ => Err("usage: see the top of examples/report.rs; is the folder there?".into()),
    }
}
