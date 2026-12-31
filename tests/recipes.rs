//! Edits that earlier releases saved open in this one, and give the picture that they gave: what is in
//! `recipes/0.2.0` and `recipes/0.3.0` was written by those releases themselves. A new release adds its own by
//! `FCS_RAW_PIN=1 cargo test --test recipes`.
#![cfg(all(feature = "edit", feature = "metadata"))]

use fcs_raw::edit::{Alpha, Control, DevelopParams, Editor, Lut, PARAMS_VERSION, Shooting, View};
use fcs_raw::metadata::Xmp;
use fcs_raw::{ColorProfile, LensProfile, Raw, Rgb16};
use googletest::prelude::*;
use rstest::rstest;
use std::path::{Path, PathBuf};

/// What is saved, by name: settings of every kind, a few with the rest left out, those that are made with a
/// camera profile and a lens that are not in the recipe, those with another program's mask, and those that came
/// after 0.3.0.
const SAVED: [(&str, &str); 5] = [
    (
        "everything",
        r#"{"exposure": 0.4, "white_balance": {"temperature": {"kelvin": 4300, "tint": 5}},
        "sensor": {"highlights": "spatial"},
        "optics": {"barrel": 0.2, "red_blue_scale": [1, -1], "corners": 0.5, "defringe": 0.5},
        "detail": {"luminance_noise": 0.3, "color_noise": 0.5, "capture": {"amount": 0.7}, "output": {"amount": 0.5}},
        "tone": {"contrast": 0.2, "highlights": -0.5, "shadows": 0.5, "whites": 0.1, "blacks": -0.1, "texture": 0.2,
        "clarity": 0.3, "dehaze": 0.2},
        "curves": {"parametric": {"darks": 0.3}, "channels": [[], [], [[0, 0.05], [0.5, 0.5], [1, 0.95]]]},
        "color": {"vibrance": 0.3, "saturation": -0.1,
        "grading": {"shadows": {"hue": 250, "saturation": 0.2, "luminance": 0.1}}},
        "display": "agx", "frame": {"angle": 3, "vertical": 0.1},
        "local": [{"mask": {"shapes": [{"join": "add", "kind": {"radial": {"centre": [0.4, 0.5],
        "radii": [0.3, 0.3], "angle": 20, "feather": 0.5}}}],
        "luminance": {"least": 0.2, "most": 0.9, "feather": 0.2}}, "exposure": 0.7, "warmth": 0.5}]}"#,
    ),
    ("few", r#"{"exposure": -0.5, "tone": {"shadows": 0.4}}"#),
    (
        "profiles",
        r#"{"profile": "House", "rendering": "calibrated", "exposure": 0.3}"#,
    ),
    (
        "mask",
        r#"{"local": [{"mask": {"shapes": [{"join": "add", "kind": {"alpha": {"name": "face"}}}]}, "exposure": 1}]}"#,
    ),
    (
        "later",
        r#"{"color": {"lut": {"name": "swap", "amount": 0.4}, "black_and_white": {"mixer": [0.5, 0.2, 0, -0.5, 0, -0.8, 0, 0.3]},
        "calibration": {"red": {"hue": 0.5, "saturation": 0.2}, "shadow_tint": 0.4}},
        "effects": {"vignette": {"amount": -0.6, "midpoint": 0.4, "roundness": 0.5, "feather": 0.7, "highlights": 0.3},
        "grain": {"amount": 0.7, "size": 0.9, "roughness": 0.6}},
        "detail": {"capture": {"amount": 1, "masking": 0.4}, "output": {"amount": 0.5, "masking": 0.3}},
        "display": {"hdr": {"headroom": 2}},
        "strokes": [{"points": [[0.2, 0.3], [0.5, 0.4]], "radius": 0.02, "from": [0.05, 0.2]}],
        "local": [{"mask": {"shapes": [{"join": "add", "kind": {"polygon": {"points": [[0.1, 0.1], [0.9, 0.2], [0.5, 0.9]],
        "feather": 0.05}}}, {"join": "add", "kind": {"airbrush": {"points": [[0.2, 0.8], [0.7, 0.6]], "flow": [0.9, 0.3],
        "radius": 0.1, "feather": 0.5}}}]}, "curve": [[0, 0.1], [1, 0.9]], "hue": 0.4, "sharpness": 1, "luminance_noise": 0.4,
        "color_noise": 0.5, "defringe": 0.6}]}"#,
    ),
];

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recipes")
}

/// An editor of the photo, given what edit `name` needs.
fn editor(name: &str) -> Editor<Raw> {
    let mut editor = Editor::new(fcs_raw::decode(include_bytes!("recipes/photo.dng")).unwrap());
    if name == "profiles" {
        let profile = ColorProfile::from_dcp(include_bytes!("recipes/profile.dcp")).unwrap();
        editor.set_profile(Some(profile)).unwrap();
        let shooting = Shooting {
            focal_length: 35.0,
            aperture: 4.0,
            distance: 1000.0,
            crop_factor: 1.0,
        };
        let xml = include_str!("recipes/lens.xml");
        let lens = LensProfile::from_lensfun(xml, "Zoom", shooting, (90, 60)).unwrap();
        editor.set_lens(Some(lens)).unwrap();
    }
    if name == "later" {
        // Red for blue.
        let cube: String = (0..8)
            .map(|i| format!("{} {} {}\n", i >> 2, i >> 1 & 1, i & 1))
            .collect();
        let swap = Lut::from_cube("swap", &format!("LUT_3D_SIZE 2\n{cube}")).unwrap();
        editor.set_lut(Some(swap));
    }
    if name == "mask" {
        let ramp = (0..64).map(|i| i as f32 / 63.0).collect();
        editor.set_alpha("face", Some(Alpha::new(8, 8, ramp).unwrap()));
    }
    editor
}

fn picture(editor: &Editor<Raw>, params: &DevelopParams) -> Rgb16 {
    let control = Control::default();
    editor
        .render_rgb16(params, &View::full(), &control)
        .unwrap()
}

/// This version's own, if asked for.
#[test]
fn this_version_writes_its_own() {
    if std::env::var_os("FCS_RAW_PIN").is_none() {
        return;
    }
    let to = folder().join(env!("CARGO_PKG_VERSION"));
    // What a release wrote stays: raise the version first.
    if to.exists() {
        return;
    }
    std::fs::create_dir_all(&to).unwrap();
    for (name, settings) in SAVED {
        let editor = editor(name);
        let params = DevelopParams::from_json(settings).unwrap();
        let params = editor.recorded(&params).unwrap();
        let mut xmp = Xmp::default();
        xmp.set_recipe(&params);
        let bytes: Vec<u8> = picture(&editor, &params)
            .pixels
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        // `few` as a program of its own would write it: with a version, and no more than it changes.
        let json = match name {
            "few" => settings.replacen('{', &format!("{{\"version\": {PARAMS_VERSION}, "), 1),
            _ => params.to_json(),
        };
        let write = |kind: &str, bytes: &[u8]| {
            std::fs::write(to.join(format!("{name}.{kind}")), bytes).unwrap();
        };
        write("json", json.as_bytes());
        write("xmp", xmp.to_sidecar().unwrap().as_bytes());
        write("rgb16", &bytes);
    }
}

/// All that the next release is to write opens and changes the picture.
#[test]
fn what_is_saved_renders() {
    for (name, settings) in SAVED {
        let editor = editor(name);
        let params = DevelopParams::from_json(settings).unwrap();
        let params = editor.recorded(&params).unwrap();
        let plain = picture(&editor, &DevelopParams::default());
        assert_that!(picture(&editor, &params).pixels, not(eq(&plain.pixels)));
    }
}

/// How far a sample may be from what the release made, of 65535.
const APART: u16 = 2;

#[rstest]
fn saved_edits_open_and_look_as_they_did(
    #[values("0.2.0", "0.3.0")] release: &str,
    #[values("everything", "few", "profiles", "mask", "later")] name: &str,
) {
    let read = |kind: &str| std::fs::read(folder().join(release).join(format!("{name}.{kind}")));
    let Ok(json) = read("json") else {
        // Version 0.2.0 had no masks of another program's.
        assert_that!(
            name == "later" || (release, name) == ("0.2.0", "mask"),
            eq(true)
        );
        return;
    };
    let json = String::from_utf8(json).unwrap();
    let editor = editor(name);
    let own = read("rgb16").unwrap();
    let own = own
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b));
    let sidecar = Xmp::parse(&read("xmp").unwrap()).unwrap();
    let of_sidecar = sidecar.recipe().unwrap().unwrap();
    for params in [DevelopParams::from_json(&json).unwrap(), of_sidecar] {
        assert_that!(editor.problems(&params), len(eq(0)));
        let made = picture(&editor, &params);
        assert_that!(made.pixels.len(), eq(own.len()));
        let most = made
            .pixels
            .iter()
            .zip(own.clone())
            .map(|(a, b)| a.abs_diff(b));
        assert_that!(most.max().unwrap(), le(APART), "{release} {name}");
        // Saved again it is of this version, and the same edit.
        let again = DevelopParams::from_json(&params.to_json()).unwrap();
        assert_that!(again.version, eq(PARAMS_VERSION));
        assert_that!(again, eq(&params));
    }
}

/// What an edit was made with has to be there, or it is not rendered: 0.3.0 recorded it.
#[rstest]
fn what_is_missing_is_said(#[values("profiles", "mask")] name: &str) {
    let json = std::fs::read_to_string(folder().join(format!("0.3.0/{name}.json"))).unwrap();
    let params = DevelopParams::from_json(&json).unwrap();
    let without = editor("few");
    assert_that!(without.problems(&params), len(gt(0)));
    let made = without.render_rgb16(&params, &View::full(), &Control::default());
    assert_that!(made, err(anything()));
}
