//! What every file of a folder decodes to, how long that takes and what the picture looks like,
//! for one release to be compared with another.
//!
//! cargo run --release --example report -- <folder> > new.tsv
//! cargo run --release --example report -- old.tsv new.tsv

use fcs_raw::{Error, Rgb8, Source};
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

fn record(folder: &Path) -> Result<(), Failed> {
    let mut all = Vec::new();
    files(folder, &mut all)?;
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
        let raw = match fcs_raw::decode(&bytes) {
            Ok(raw) => raw,
            Err(e) => {
                let kind = match e {
                    Error::Unrecognized(_) => "refused, not a photo",
                    Error::Unsupported(_) => "refused, unsupported",
                    Error::TooLarge(_) => "refused, too large",
                    _ => "refused, damaged",
                };
                println!("{name}\t{kind}\t{:.1}\t0\t\t{e}", ms(start));
                continue;
            }
        };
        let decode = ms(start);
        let start = Instant::now();
        let image = raw.develop()?;
        let develop = ms(start);
        let kind = match raw.source {
            _ if raw.partial => "damaged, part of it read",
            Source::LinearRaw => "linear raw",
            Source::Rendered => "finished picture",
            Source::EmbeddedJpeg => "embedded JPEG",
            _ => "full sensor",
        };
        let samples = hash(&raw.data);
        println!(
            "{name}\t{kind}\t{decode:.1}\t{develop:.1}\t{samples:016x}\t{}",
            seen(&image)
        );
    }
    Ok(())
}

struct Row {
    kind: String,
    decode: f64,
    develop: f64,
    samples: String,
    seen: Vec<f64>,
}

fn load(path: &str) -> Result<BTreeMap<String, Row>, Failed> {
    let mut out = BTreeMap::new();
    for line in std::fs::read_to_string(path)?.lines() {
        let [name, kind, decode, develop, samples, seen] =
            line.splitn(6, '\t').collect::<Vec<_>>()[..]
        else {
            return Err(format!("{path}: not a report's line: {line}").into());
        };
        let row = Row {
            kind: kind.into(),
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

fn compare(old: &str, new: &str) -> Result<(), Failed> {
    let (old, new) = (load(old)?, load(new)?);
    // By the new kind: files in both, and their times.
    let mut kinds: BTreeMap<&str, (usize, [f64; 4])> = BTreeMap::new();
    let (mut resampled, mut looks) = (0, Vec::new());
    for (name, now) in &new {
        let kind = kinds.entry(&now.kind).or_default();
        kind.0 += 1;
        let Some(was) = old.get(name) else { continue };
        let times = [was.decode, now.decode, was.develop, now.develop];
        kind.1.iter_mut().zip(times).for_each(|(sum, t)| *sum += t);
        if was.kind != now.kind {
            println!("{name}: {} is now {}", was.kind, now.kind);
        }
        resampled += usize::from(was.samples != now.samples);
        if was.seen.len() == now.seen.len() && !now.seen.is_empty() {
            let pairs = was.seen.iter().zip(&now.seen);
            let off = pairs.map(|(a, b)| (a - b).abs()).sum::<f64>() / now.seen.len() as f64;
            looks.push((off, name));
        }
    }
    for name in old.keys().filter(|name| !new.contains_key(*name)) {
        println!("{name}: not in the new report");
    }
    println!(
        "\n| Kind | Files | Decode, s: old | new | Develop, s: old | new |\n|---|---|---|---|---|---|"
    );
    for (kind, (count, times)) in &kinds {
        let times = times.map(|t| format!("{:.1}", t / 1e3)).join(" | ");
        println!("| {kind} | {count} | {times} |");
    }
    looks.sort_by(|a, b| b.0.total_cmp(&a.0));
    let over = |limit: f64| looks.iter().filter(|(off, _)| *off > limit).count();
    println!("\n{resampled} files have other samples.");
    println!(
        "Of {} pictures, {} differ by over 0.1 levels of 255 on average, {} by over 1 and {} by over 5:",
        looks.len(),
        over(0.1),
        over(1.0),
        over(5.0)
    );
    for (off, name) in looks.iter().filter(|(off, _)| *off > 1.0).take(20) {
        println!("  {off:.1} {name}");
    }
    Ok(())
}

fn main() -> Result<(), Failed> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match &args[..] {
        [folder] => record(Path::new(folder)),
        [old, new] => compare(old, new),
        _ => Err("usage: report <folder>, or report <old.tsv> <new.tsv>".into()),
    }
}
