//! The fuzz targets' seeds.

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
