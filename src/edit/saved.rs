//! Saved edits give the same picture in every release: what each of saved.txt's lines renders,
//! against what it did when the line was written.

use super::tests::{RGGB, noise, scene, sensor, x_trans};
use super::*;
use crate::{Cfa, HueSatMap};
use googletest::prelude::*;
use rstest::rstest;

/// A small sensor with something for every control: smooth light and an edge, colours all
/// round, clipped spots, noise, hot pixels, and greens that differ from row to row.
fn made(kind: &str) -> Raw {
    let cfa = match kind {
        "x-trans" => Some(x_trans()),
        "grey" => None,
        "gbrg" => Some(Cfa::bayer([1, 2, 0, 1])),
        _ => Some(Cfa::bayer(RGGB)),
    };
    let mut raw = sensor(cfa, 90, 72, |x, y| {
        let light = scene(x, y);
        let turn = (x / 14.0 + y / 40.0) * std::f32::consts::TAU / 6.0;
        [0, 1, 2].map(|c| {
            let hue = 1.0 + 0.6 * (turn + c as f32 * 2.1).sin();
            let line = 1.0 + 0.3 * f32::from((x as usize / 2 + y as usize / 3).is_multiple_of(9));
            let grain = 0.01 * noise(y as usize * 90 + x as usize);
            let uneven = 1.0 + 0.02 * (y as usize % 2) as f32;
            light[c] * hue * line * uneven + grain
        })
    });
    for at in [1234, 3021, 4477, 5555] {
        raw.data[at] = 3900;
    }
    raw.data[2500] = 100;
    match kind {
        "lens" => {
            raw.lens = Some(LensProfile {
                name: "made up".into(),
                distortion: Some([1.0, 0.99, 1.01].map(|s| vec![s, s * 0.99, s * 0.96, s * 0.93])),
                vignetting: Some(vec![1.0, 0.9, 0.7, 0.5]),
            });
            raw.noise = Some([[2e-4, 1e-6]; 3]);
        }
        "tables" => {
            let entries = |n: usize| {
                let entry = |i| {
                    [
                        3.0 * noise(i),
                        1.0 + 0.1 * noise(i + 99),
                        1.0 + 0.05 * noise(i + 7),
                    ]
                };
                (0..n).map(entry).collect()
            };
            let map = |divisions: [usize; 3], srgb_value| HueSatMap {
                divisions,
                srgb_value,
                entries: entries(divisions.iter().product()),
            };
            raw.hue_sat_map = Some(map([6, 3, 1], false));
            raw.look_table = Some(map([5, 4, 3], true));
        }
        _ => {}
    }
    raw
}

/// `longest` or `full`, then `@x,y,w,h` for a part.
fn view(text: &str) -> View {
    let (longest, part) = text.split_once('@').unwrap_or((text, ""));
    let part: Vec<usize> = part.split(',').filter_map(|v| v.parse().ok()).collect();
    View {
        longest: longest.parse().ok(),
        region: part[..]
            .try_into()
            .ok()
            .map(|[x, y, w, h]: [usize; 4]| (x, y, w, h)),
        ..View::full()
    }
}

/// Every sample added up with signs by chance, eight times over: one that changes shows in each.
fn sums(picture: &RgbF32) -> Vec<f32> {
    let signed = |k: usize, i: usize, v: f32| match noise(i * 8 + k) > 0.0 {
        true => f64::from(v),
        false => -f64::from(v),
    };
    let all = || picture.pixels.iter().enumerate();
    let n = picture.pixels.len() as f64;
    (0..8)
        .map(|k| (all().map(|(i, &v)| signed(k, i, v)).sum::<f64>() / n.sqrt()) as f32)
        .collect()
}

/// Lines are a sensor, a view, settings and the sums. For a new line leave those out, and for a
/// change that is meant take them from what this says.
#[rstest]
fn saved_edits_look_as_they_did(
    #[values("bayer", "gbrg", "x-trans", "grey", "lens", "tables")] kind: &str,
) {
    let raw = made(kind);
    let editor = Editor::new(&raw);
    let mut changed = String::new();
    let lines = include_str!("saved.txt").lines();
    for line in lines.filter(|l| l.split(' ').next() == Some(kind)) {
        let mut words = line.splitn(4, ' ').skip(1);
        let mut next = || words.next().unwrap_or("");
        let (at, params, want) = (next(), next(), next());
        let settings = DevelopParams::from_json(params).unwrap();
        let picture = editor
            .render(&settings, &view(at), &Control::default())
            .unwrap();
        let got = sums(&picture);
        let want: Vec<f32> = want.split(' ').filter_map(|v| v.parse().ok()).collect();
        let same =
            got.len() == want.len() && got.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1.2e-5);
        if !same {
            let got: Vec<String> = got.iter().map(|v| format!("{v:.5}")).collect();
            changed += &format!("\n{kind} {at} {params} {}", got.join(" "));
        }
    }
    assert_that!(changed, eq(""));
}
