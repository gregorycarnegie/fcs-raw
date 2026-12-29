//! The fuzz targets' seeds.

use crate::pinned::{chance, pinned, sum};

#[cfg(all(feature = "edit", feature = "export"))]
/// Regenerate the seeds of the fuzz targets. `raw` takes every format: one file per DNG decoder
/// path and one per other container, so the fuzzer starts past each magic. `metadata` takes what
/// says something of a picture, and `edit` settings and a raw file. Run with
/// `FCS_RAW_SEEDS=fuzz/seeds cargo test -- --ignored write_fuzz_seeds`.
#[test]
#[ignore = "writes files"]
fn write_fuzz_seeds() {
    let dir = std::path::PathBuf::from(std::env::var_os("FCS_RAW_SEEDS").expect("FCS_RAW_SEEDS"));
    for (target, seeds) in [
        ("raw", all_seeds()),
        ("metadata", about_seeds()),
        ("edit", edit_seeds()),
    ] {
        let dir = dir.join(target);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, bytes) in seeds {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
    }
}

#[cfg(all(feature = "edit", feature = "export"))]
fn about_seeds() -> Vec<(&'static str, Vec<u8>)> {
    [
        crate::metadata::tests::fuzz_seeds(),
        crate::icc::tests::fuzz_seeds(),
        vec![("camera.dcp", crate::dng::colour::tests::fuzz_seed())],
    ]
    .concat()
}

#[cfg(all(feature = "edit", feature = "export"))]
/// JSON, a NUL and a raw file each.
fn edit_seeds() -> Vec<(&'static str, Vec<u8>)> {
    let presets = [
        r#"{"exposure":0.7,"tone":{"contrast":0.2,"shadows":0.5}}"#,
        r#"{"frame":{"crop":[0.1,0.2,0.7,0.6]},"display":"agx"}"#,
        r#"{"white_balance":{"temperature":{"kelvin":4300.0,"tint":5.0}}}"#,
        r#"{"spots":[{"at":[0.4,0.5],"from":[0.7,0.6],"radius":0.1}],
            "local":[{"mask":{"shapes":[{"kind":{"alpha":{"name":"a"}}}]},"exposure":0.6}]}"#,
    ];
    let presets = presets.map(|json| {
        let params = crate::edit::DevelopParams::default().with_preset(json);
        params.expect(json).to_json()
    });
    let small = all_seeds().into_iter().filter(|(_, bytes)| {
        crate::decode(bytes).is_ok_and(|raw| raw.width * raw.height <= 1 << 14)
    });
    let kinds = small.zip(presets.iter().cycle());
    kinds
        .map(|((name, file), json)| (name, [json.as_bytes(), &[0], &file].concat()))
        .collect()
}

#[cfg(all(feature = "edit", feature = "export"))]
#[test]
fn what_a_seed_says_reads() {
    for (name, bytes) in about_seeds() {
        assert!(bytes.len() <= 65536, "{name}: {} bytes", bytes.len());
        let reads = match name.rsplit_once('.').unwrap().1 {
            "xmp" => crate::metadata::Xmp::parse(&bytes).is_ok(),
            "icc" => crate::IccProfile::new(&bytes).is_ok(),
            "dcp" => crate::ColorProfile::from_dcp(&bytes).is_ok(),
            _ => crate::metadata::read(&bytes).is_ok_and(|m| !m.tags.is_empty()),
        };
        assert!(reads, "{name}");
    }
    assert!(!edit_seeds().is_empty());
}

#[test]
fn every_format_over_the_limit_is_too_large() {
    for (name, bytes) in all_seeds() {
        let got = crate::decode_within(&bytes, 1).map(|raw| (raw.width, raw.height));
        assert!(
            matches!(got, Err(crate::Error::TooLarge(_))),
            "{name}: {got:?}"
        );
    }
}

pub(crate) fn all_seeds() -> Vec<(&'static str, Vec<u8>)> {
    [
        crate::dng::tests::seed_files(),
        crate::camera::arri::tests::fuzz_seeds(),
        crate::camera::tests::fuzz_seeds(),
        crate::camera::canon::cr3::tests::fuzz_seeds(),
        crate::camera::canon::crw::tests::fuzz_seeds(),
        crate::camera::fuji::tests::fuzz_seeds(),
        crate::camera::light::tests::fuzz_seeds(),
        crate::camera::minolta::tests::fuzz_seeds(),
        crate::camera::phaseone::tests::fuzz_seeds(),
        crate::rendered::tests::fuzz_seeds(),
        crate::dng::tests::fuzz_seeds(),
        crate::camera::sigma::tests::fuzz_seeds(),
    ]
    .concat()
    .into_iter()
    .filter(|(name, _)| cfg!(feature = "jxl") || !name.contains("jpeg_xl"))
    .collect()
}

#[test]
fn every_seed_decodes_and_fits_the_fuzzers_input_cap() {
    for (name, bytes) in all_seeds() {
        // fuzz.yml runs the target with -max_len=65536; a longer seed is cut short.
        assert!(bytes.len() <= 65536, "{name}: {} bytes", bytes.len());
        crate::decode(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}

/// What a decoded file is, its samples as a count and a checksum.
fn told(raw: crate::Result<crate::Raw>) -> String {
    let mut raw = match raw {
        Ok(raw) => raw,
        Err(e) => return format!("{e:?}"),
    };
    let data = std::mem::take(&mut raw.data);
    let sums = [
        sum(data.iter().map(|&v| v.into())),
        sum(raw
            .floats
            .take()
            .unwrap_or_default()
            .iter()
            .map(|v| v.to_bits())),
    ];
    format!("{} {} {} {raw:?}", data.len(), sums[0], sums[1])
}

/// Every format gives what it did when pinned/seeds.txt was written: whole, cut short, under the least
/// limit that it decodes within, developed and only inspected.
#[test]
fn every_seed_is_read_as_it_was() {
    let mut lines = Vec::new();
    for (name, bytes) in all_seeds() {
        let raw = crate::decode(&bytes);
        let (mut no, mut yes) = (0, 1 << 20);
        while yes - no > 1 {
            let mid = (no + yes) / 2;
            match crate::decode_within(&bytes, mid) {
                Ok(_) => yes = mid,
                Err(_) => no = mid,
            }
        }
        let look = raw.as_ref().ok().map(|raw| {
            let out = raw.develop();
            let out = out.map(|p| {
                let n = p.pixels.len().max(1) as f64;
                let weighed = |k: usize| {
                    let all = p.pixels.iter().enumerate();
                    let all = all.map(|(i, &v)| f64::from(v) * ((i * k % 251) as f64 / 251.0));
                    (all.sum::<f64>() / n * 1e3).round() / 1e3
                };
                (p.width, p.height, [1, 7, 31, 97].map(weighed))
            });
            format!("{out:?}")
        });
        lines.push(format!("{name} is {}", told(raw)));
        lines.push(format!("{name} within {yes}"));
        lines.push(format!("{name} looks {}", look.unwrap_or_default()));
        lines.push(format!("{name} holds {:?}", crate::inspect(&bytes)));
        for part in [3, 5, 7] {
            let cut = crate::decode(&bytes[..bytes.len() * part / 8]);
            lines.push(format!("{name} cut{part} {}", told(cut)));
        }
    }
    // Processors round a few of a picture's values differently.
    pinned("seeds", &lines, |key| {
        if key.ends_with(" looks") { 0.02 } else { 2e-6 }
    });
}

/// `bytes` with one byte changed, `i` telling which and how, given to `each`.
pub(crate) fn changed<T>(bytes: &mut [u8], i: usize, each: impl FnOnce(&[u8]) -> T) -> T {
    // Most of what says what a file is comes first.
    let most = if i.is_multiple_of(4) {
        bytes.len()
    } else {
        bytes.len().min(1500)
    };
    let at = chance(2 * i) as usize % most;
    let own = bytes[at];
    bytes[at] = match i % 5 {
        0 => !own,
        1 => 0,
        2 => own.wrapping_add(1),
        3 => own.wrapping_sub(1),
        _ => chance(2 * i + 1) as u8,
    };
    let out = each(bytes);
    bytes[at] = own;
    out
}

/// Two digits of `text`: enough to tell a change by.
pub(crate) fn digits(text: &str) -> String {
    sum(text.bytes().map(u32::from))[..2].to_owned()
}

/// What decoding `bytes` gives, in two digits.
pub(crate) fn decoded(bytes: &[u8]) -> String {
    let raw = match crate::decode_within(bytes, 1 << 18) {
        Err(e) => return digits(&format!("{e:?}")),
        Ok(raw) => raw,
    };
    let data = sum(raw.data.iter().map(|&v| v.into()));
    let floats = raw.floats.iter().flatten().map(|v| v.to_bits());
    let floats = sum(floats);
    let areas = (raw.width, raw.active_area, raw.crop, raw.orientation);
    let kind = (raw.cfa, raw.partial, raw.color_source, raw.corrected);
    let (black, repeat) = (raw.black.levels, raw.black.repeat);
    // A fitted colour is rounded differently from one processor to another.
    let fitted = raw.color_source == crate::ColorSource::Preview;
    let colour = (!fitted).then_some((raw.neutral, raw.xyz_to_cam, raw.exposure));
    let levels = format!("{black:.2?} {repeat:?} {:.2?} {colour:.2?}", raw.white);
    digits(&format!("{data} {floats} {areas:?} {kind:?} {levels}"))
}

/// Every seed of the `part`th of eight parts. By name, as which there are goes by the features.
fn some_seeds(part: usize) -> impl Iterator<Item = (&'static str, Vec<u8>)> {
    let own = move |name: &str| name.bytes().map(usize::from).sum::<usize>() % 8 == part;
    all_seeds().into_iter().filter(move |(name, _)| own(name))
}

/// Every format, a byte of it changed at a time, is refused or read as it was: two digits for each
/// change, of what the file then is.
#[rstest::rstest]
fn a_seed_with_a_changed_byte_is_read_as_it_was(#[values(0, 1, 2, 3, 4, 5, 6, 7)] part: usize) {
    let told = |(name, mut bytes): (&str, Vec<u8>)| {
        let told: String = (0..400).map(|i| changed(&mut bytes, i, decoded)).collect();
        format!("{name} changed {told}")
    };
    let lines: Vec<String> = some_seeds(part).map(told).collect();
    pinned(&format!("changed_{part}"), &lines, |_| 0.0);
}

/// Every file made of directories, its makers, sizes, codings and all else they say changed one at
/// a time, is refused or read as it was.
#[rstest::rstest]
fn a_seed_that_says_otherwise_is_read_as_it_was(#[values(0, 1, 2, 3, 4, 5, 6, 7)] part: usize) {
    use crate::tiff::{Tiff, tags};
    let codings = [
        6, 7, 262, 32767, 32769, 32770, 32773, 34316, 34713, 34892, 65000, 65535,
    ];
    let makes = [
        "Canon",
        "Eastman Kodak",
        "EPSON",
        "FUJIFILM",
        "Hasselblad",
        "Kodak",
        "Leaf",
        "Leica",
        "Minolta",
        "NIKON",
        "Nikon",
        "OLYMPUS",
        "Panasonic",
        "PENTAX",
        "Phase One",
        "RICOH",
        "SAMSUNG",
        "SONY",
    ];
    let mut lines = Vec::new();
    for (name, mut bytes) in some_seeds(part) {
        let Some(tiff) = Tiff::new(&bytes) else {
            continue;
        };
        let (little, mut todo, mut seen) = (tiff.little, vec![tiff.first_ifd], Vec::new());
        let mut entries = Vec::new();
        while let Some(at) = todo.pop() {
            let Ok(ifd) = tiff.ifd(at) else { continue };
            if seen.contains(&at) {
                continue;
            }
            seen.push(at);
            todo.extend(tiff.next_ifd(at));
            for e in ifd.entries() {
                entries.push((seen.len(), *e, tiff.start(*e, e.size().unwrap_or(0)).ok()));
                if [tags::SUB_IFDS, tags::EXIF_IFD].contains(&e.tag) {
                    let places = tiff.get(&ifd, e.tag).ok().flatten().unwrap_or_default();
                    todo.extend(places.into_iter().map(|v| v as usize));
                }
            }
        }
        let own = bytes.clone();
        for (k, (directory, e, start)) in entries.into_iter().enumerate() {
            let mut told = String::new();
            // Its first value, where it is.
            let wide = match e.kind {
                3 => 2,
                4 => 4,
                _ => 1,
            };
            let place = start.unwrap_or(e.field);
            let Some(value) = own.get(place..place + wide) else {
                continue;
            };
            let value = value.iter().fold((0, 0), |(v, n), &b| match little {
                true => (v | u32::from(b) << n, n + 8),
                false => (v << 8 | u32::from(b), 0),
            });
            let v = value.0;
            let few = (0..17).chain([v + 1, v.wrapping_sub(1), v.wrapping_mul(2), v / 2]);
            let coded = codings.into_iter().filter(|_| e.tag == tags::COMPRESSION);
            for v in few.chain(coded) {
                let new = match little {
                    true => v.to_le_bytes()[..wide].to_vec(),
                    false => v.to_be_bytes()[4 - wide..].to_vec(),
                };
                bytes[place..place + wide].copy_from_slice(&new);
                told += &decoded(&bytes);
            }
            bytes.copy_from_slice(&own);
            if e.tag == crate::camera::MAKE {
                for make in makes.iter().filter(|m| m.len() < e.count) {
                    bytes[place..place + e.count].fill(0);
                    bytes[place..][..make.len()].copy_from_slice(make.as_bytes());
                    told += &decoded(&bytes);
                }
                bytes.copy_from_slice(&own);
            }
            // Its count, and without it at all: nobody has this tag.
            for (at, new) in [
                (e.field - 4, 0),
                (e.field - 4, 1),
                (e.field - 4, 3),
                (e.field - 8, 0x7777),
            ] {
                let new = if little {
                    u32::to_le_bytes(new)
                } else {
                    u32::to_be_bytes(new)
                };
                bytes[at..at + 4].copy_from_slice(&new);
                told += &decoded(&bytes);
                bytes[at..at + 4].copy_from_slice(&own[at..at + 4]);
            }
            lines.push(format!("{name} {directory}-{}-{k} {told}", e.tag));
        }
    }
    pinned(&format!("otherwise_{part}"), &lines, |_| 0.0);
}
