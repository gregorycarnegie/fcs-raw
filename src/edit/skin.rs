//! Opt-in: `FCS_RAW_SPECTRA=<dir>` measures what the cameras with measured colours make of people's
//! skin, and of things that are not skin, in the light of many lamps: from spectra alone, by the way
//! [`Rendering::Neutral`](super::Rendering::Neutral) takes a sensor's colours. `tools/spectra/convert.py`
//! makes the folder. docs/COLOR.md has the results.

use super::charts::required;
use crate::develop::color;
use crate::dng::colour::{ColorProfile, Light};
use rayon::prelude::*;
use std::path::Path;

/// From 380 to 780 nm by 5.
type Spectrum = [f64; 81];
type Named = (String, Spectrum);

fn spectra(path: &Path) -> Vec<Named> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let row = |line: &str| {
        // Names may have commas in them; the numbers are the last 81.
        let mut fields: Vec<_> = line.rsplitn(82, ',').collect();
        fields.reverse();
        let numbers: Vec<f64> = fields[1..].iter().map(|v| v.parse().unwrap()).collect();
        (
            fields[0].trim_matches('"').into(),
            numbers.try_into().unwrap(),
        )
    };
    text.lines().map(row).collect()
}

/// What `eyes`, an observer's or a camera's three, make of `thing` in `light`.
fn see(eyes: &[Spectrum; 3], light: &Spectrum, thing: &Spectrum) -> [f64; 3] {
    let one = |eye: &Spectrum| (0..81).map(|i| eye[i] * light[i] * thing[i]).sum();
    eyes.each_ref().map(one)
}

/// The middle, the 95th of a hundred and the worst.
fn spread(mut all: Vec<f32>) -> [f32; 3] {
    all.sort_by(f32::total_cmp);
    let last = all.len() - 1;
    [all[last / 2], all[last * 95 / 100], all[last]]
}

/// The kinds of lamps, in the order they are printed.
const LIGHTS: [&str; 7] = [
    "Bulbs, 2200 to 3200 K",
    "LEDs under 3500 K",
    "LEDs, 3500 to 5000 K",
    "Fluorescent, under 3500 K",
    "Fluorescent, 3500 K and up",
    "Half bulb, half daylight",
    "Daylight",
];

#[test]
fn skin_comes_out_as_people_see_it() {
    let Some(dir) = required::folder("FCS_RAW_SPECTRA") else {
        return;
    };
    let three = |all: &[Named]| [all[0].1, all[1].1, all[2].1];
    let observer = three(&spectra(&dir.join("observer.csv")));
    let every = [1.0; 81];
    let seen = |light: &Spectrum, thing: &Spectrum| {
        let white = see(&observer, light, &every)[1];
        see(&observer, light, thing).map(|v| (v / white) as f32)
    };

    let mut lamps = spectra(&dir.join("lamps.csv"));
    let find = |name: &str| lamps.iter().find(|l| l.0 == name).unwrap().1;
    // As bright as each other.
    let (bulb, day, d50) = (find("bulb 2848 K"), find("D65"), find("D50"));
    let scale = see(&observer, &bulb, &every)[1] / see(&observer, &day, &every)[1];
    lamps.push((
        "half".into(),
        std::array::from_fn(|i| bulb[i] + day[i] * scale),
    ));

    // Skin by how light it is in daylight, and all that is not skin.
    let mut groups: Vec<(&str, Vec<Spectrum>)> = [
        "Pale skin",
        "Medium skin",
        "Deep skin",
        "Skin-coloured things",
        "Other things",
    ]
    .map(|name| (name, Vec::new()))
    .into();
    let files = |name: &str| {
        let all = std::fs::read_dir(dir.join(name)).unwrap();
        let mut all: Vec<_> = all.map(|f| f.unwrap().path()).collect();
        all.sort();
        all.into_iter().flat_map(|path| spectra(&path))
    };
    let look = |thing: &Spectrum| color::lab(seen(&d50, thing), color::D50);
    for (_, skin) in files("skin") {
        let light = look(&skin)[0];
        let at = usize::from(light < 62.0) + usize::from(light < 50.0);
        groups[at].1.push(skin);
    }
    for (_, thing) in files("things") {
        let [light, a, b] = look(&thing);
        let (chroma, hue) = (a.hypot(b), b.atan2(a).to_degrees());
        let like = (25.0..85.0).contains(&light)
            && (10.0..35.0).contains(&chroma)
            && (25.0..75.0).contains(&hue);
        groups[if like { 3 } else { 4 }].1.push(thing);
    }

    let cameras = spectra(&dir.join("cameras.csv"));
    let (cameras, rest) = cameras.as_chunks::<3>();
    assert_eq!((cameras.len(), rest.len()), (52, 0));
    // Of each camera, lamp, group and version: how far its colours are from what people see in that
    // light, their eyes used to it, and how far from daylight's.
    let measure = |channels: &[Named; 3]| {
        let mut name = channels[0].0.split('|');
        let (make, model) = (name.next().unwrap(), name.next().unwrap());
        let sensor = three(channels);
        let mut found = Vec::new();
        for (lamp, light) in &lamps {
            let white = seen(light, &every);
            let kelvin = color::temperature(white);
            let class = match lamp {
                l if l == "half" => 5,
                l if l.starts_with("bulb") => 0,
                l if l.starts_with("FL") => 3 + usize::from(kelvin >= 3500.0),
                l if l.starts_with('D') => 6,
                _ if kelvin >= 5000.0 => continue,
                _ => 1 + usize::from(kelvin >= 3500.0),
            };
            let neutral = see(&sensor, light, &every);
            let adapt = color::adapt(white, color::D50);
            for version in [1, 2] {
                let profile = ColorProfile::measured(make, model, version).unwrap();
                let lit = profile.lit(Light::Neutral(neutral.map(|v| (v / neutral[1]) as f32)));
                let lit = lit.unwrap();
                let to_xyz = color::inverse(&lit.xyz_to_cam).unwrap();
                let to_pro = color::inverse(&color::XYZ_D50_FROM_PROPHOTO).unwrap();
                let to_pro = color::mul(
                    &to_pro,
                    &color::mul(&color::adapt(color::D65, color::D50), &to_xyz),
                );
                for (group, (_, things)) in groups.iter().enumerate() {
                    let off = |thing: &Spectrum| {
                        let raw = see(&sensor, light, thing).map(|v| (v / neutral[1]) as f32);
                        let rgb = color::apply(&to_pro, raw);
                        let rgb = lit.hue_sat_map.as_ref().map_or(rgb, |map| map.apply(rgb));
                        let xyz = color::apply(&color::XYZ_D50_FROM_PROPHOTO, rgb);
                        let lab = color::lab(xyz, color::D50);
                        let there =
                            color::lab(color::apply(&adapt, seen(light, thing)), color::D50);
                        [color::delta_e(lab, there), color::delta_e(lab, look(thing))]
                    };
                    let (there, daylight): (Vec<_>, Vec<_>) =
                        things.iter().map(off).map(|[a, b]| (a, b)).unzip();
                    let ([middle, most, worst], [daylight, ..]) = (spread(there), spread(daylight));
                    found.push(((class, group, version), [middle, most, worst, daylight]));
                }
            }
        }
        found
    };
    let found: Vec<_> = cameras.par_iter().flat_map_iter(measure).collect();

    for (class, light) in LIGHTS.iter().enumerate() {
        println!(
            "\n| {light} | Spectra | Middle | 95th of 100 | Worst | Middle, against daylight | Better |"
        );
        println!("|---|---|---|---|---|---|---|");
        for (group, (name, things)) in groups.iter().enumerate() {
            // Of every camera and lamp of the kind, by version 1 and by 2.
            let of = |version: u32| -> Vec<[f32; 4]> {
                let these = found.iter().filter(|f| f.0 == (class, group, version));
                these.map(|f| f.1).collect()
            };
            let all = [of(1), of(2)];
            // The middle camera and lamp, or the worst.
            let pair = |what: usize, which: usize| {
                all.each_ref()
                    .map(|v| spread(v.iter().map(|f| f[what]).collect())[which])
            };
            let (mid, most, worst, day) = (pair(0, 0), pair(1, 0), pair(2, 2), pair(3, 0));
            let better = all[0].iter().zip(&all[1]).filter(|(a, b)| b[0] < a[0]);
            let better = 100 * better.count() / all[0].len();
            // Nothing may get worse by more than this, which nobody would see, and skin under bulbs
            // must gain.
            let slack = [0.1, 0.1, 0.1, 0.3, 0.05][group];
            for [was, is] in [mid, most, worst] {
                assert!(is <= was + slack, "{light}, {name}: {was} -> {is}");
            }
            if class == 0 && group < 3 {
                assert!(mid[1] < 1.0 && most[1] < 1.7, "{name}: {mid:?} {most:?}");
            }
            let show = |p: [f32; 2]| format!("{:.1} → {:.1}", p[0], p[1]);
            println!(
                "| {name} | {} | {} | {} | {} | {} | {}% |",
                things.len(),
                show(mid),
                show(most),
                show(worst),
                show(day),
                better
            );
        }
    }
}
