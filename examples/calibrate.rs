//! `calibrate <rawtoaces-data/data> [skin.csv]`: camera profiles from measured spectral sensitivities,
//! as the table in src/dng/measured.rs. For illuminant A and D65 each camera has a ColorMatrix, by which the
//! light is found from its white, and a ForwardMatrix to colours under D50: those with which the
//! training reflectances come closest to what they look like, white staying white. Each camera's
//! median and worst error under both go to stderr.
//!
//! With the spectra of people's skin, as `tools/spectra/convert.py` writes NIST's, the correction of
//! skin in tungsten light that suits each camera goes there too, and last the middle one of all, which
//! is the `SKIN` of that file.
//!
//! The data is Apache-2.0: <https://github.com/AcademySoftwareFoundation/rawtoaces-data>.

use serde_json::Value;
use std::path::Path;

type Matrix = [[f64; 3]; 3];

/// The CIE's daylight components, each 10 nm from 380.
const S0: [f64; 41] = [
    63.4, 65.8, 94.8, 104.8, 105.9, 96.8, 113.9, 125.6, 125.5, 121.3, 121.3, 113.5, 113.1, 110.8,
    106.5, 108.8, 105.3, 104.4, 100.0, 96.0, 95.1, 89.1, 90.5, 90.3, 88.4, 84.0, 85.1, 81.9, 82.6,
    84.9, 81.3, 71.9, 74.3, 76.4, 63.3, 71.7, 77.0, 65.2, 47.7, 68.6, 65.0,
];
const S1: [f64; 41] = [
    38.5, 35.0, 43.4, 46.3, 43.9, 37.1, 36.7, 35.9, 32.6, 27.9, 24.3, 20.1, 16.2, 13.2, 8.6, 6.1,
    4.2, 1.9, 0.0, -1.6, -3.5, -3.5, -5.8, -7.2, -8.6, -9.5, -10.9, -10.7, -12.0, -14.0, -13.6,
    -12.0, -13.3, -12.9, -10.6, -11.6, -12.2, -10.2, -7.8, -11.2, -10.4,
];
const S2: [f64; 41] = [
    3.0, 1.2, -1.1, -0.5, -0.7, -1.2, -2.6, -2.9, -2.8, -2.6, -2.6, -1.8, -1.5, -1.3, -1.2, -1.0,
    -0.5, -0.3, 0.0, 0.2, 0.5, 2.1, 3.2, 4.1, 4.7, 5.1, 6.7, 7.3, 8.6, 9.8, 10.2, 8.3, 9.6, 8.5,
    7.0, 7.6, 8.0, 6.7, 5.2, 7.4, 6.8,
];
/// Wavelengths: 380 to 780 nm by 5.
const N: usize = 81;

/// Daylight of the chromaticity `x`, `y`.
fn daylight([x, y]: [f64; 2]) -> [f64; N] {
    let m = 0.0241 + 0.2562 * x - 0.7341 * y;
    let one = (-1.3515 - 1.7703 * x + 5.9114 * y) / m;
    let two = (0.0300 - 31.4424 * x + 30.0717 * y) / m;
    std::array::from_fn(|i| {
        let at = |s: &[f64; 41]| (s[i / 2] + s[i.div_ceil(2)]) / 2.0;
        at(&S0) + one * at(&S1) + two * at(&S2)
    })
}

/// A black body, as illuminant A is defined.
fn tungsten() -> [f64; N] {
    std::array::from_fn(|i| {
        let nm = 380.0 + 5.0 * i as f64;
        let of = |nm: f64| nm.powi(-5) / ((1.435e7 / (2848.0 * nm)).exp() - 1.0);
        of(nm) / of(560.0)
    })
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).expect("a data file")).expect("JSON")
}

/// The rows of a data file at each wavelength.
fn rows(file: &Value) -> Vec<Vec<f64>> {
    let data = &file["spectral_data"]["data"]["main"];
    let row = |i: usize| {
        let row = data[(380 + 5 * i).to_string()].as_array().expect("a row");
        row.iter().map(|v| v.as_f64().expect("a number")).collect()
    };
    (0..N).map(row).collect()
}

fn apply(m: &Matrix, v: [f64; 3]) -> [f64; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

/// `a` solved for `b`, by elimination.
fn solve(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Vec<f64> {
    let n = b.len();
    for i in 0..n {
        let most = (i..n).max_by(|&p, &q| a[p][i].abs().total_cmp(&a[q][i].abs()));
        a.swap(i, most.unwrap());
        b.swap(i, most.unwrap());
        for j in i + 1..n {
            let times = a[j][i] / a[i][i];
            for k in i..n {
                a[j][k] -= times * a[i][k];
            }
            b[j] -= times * b[i];
        }
    }
    for i in (0..n).rev() {
        let known: f64 = (i + 1..n).map(|k| a[i][k] * b[k]).sum();
        b[i] = (b[i] - known) / a[i][i];
    }
    b
}

fn inverse(m: &Matrix) -> Matrix {
    let columns = [0, 1, 2].map(|k| {
        let unit = (0..3).map(|i| f64::from(u8::from(i == k))).collect();
        solve(m.iter().map(|r| r.to_vec()).collect(), unit)
    });
    std::array::from_fn(|r| std::array::from_fn(|c| columns[c][r]))
}

fn lab(xyz: [f64; 3], white: [f64; 3]) -> [f64; 3] {
    let f = |k: usize| {
        let t = xyz[k] / white[k];
        match t > 216.0 / 24389.0 {
            true => t.cbrt(),
            false => (24389.0 / 27.0 * t + 16.0) / 116.0,
        }
    };
    [
        116.0 * f(1) - 16.0,
        500.0 * (f(0) - f(1)),
        200.0 * (f(1) - f(2)),
    ]
}

/// The matrix from `camera`, 1 for white, to `real`, whose white is `white`, that keeps white and
/// makes the least of the squared errors in Lab, each for its colour's strength as in CIE94: by
/// Gauss and Newton from the identity on.
fn fit(camera: &[[f64; 3]], real: &[[f64; 3]], white: [f64; 3]) -> (Matrix, Vec<f64>) {
    // Two of each row; the third is what is left to white.
    let of = |p: &[f64]| -> Matrix {
        std::array::from_fn(|r| [p[2 * r], p[2 * r + 1], white[r] - p[2 * r] - p[2 * r + 1]])
    };
    let errors = |p: &[f64]| -> Vec<f64> {
        let m = of(p);
        let one = camera.iter().zip(real).flat_map(|(c, x)| {
            let (a, b) = (lab(apply(&m, *c), white), lab(*x, white));
            let chroma = b[1].hypot(b[2]);
            let hue = [b[1], b[2]].map(|v| v / chroma.max(1e-9));
            let (da, db) = (a[1] - b[1], a[2] - b[2]);
            [
                a[0] - b[0],
                (da * hue[0] + db * hue[1]) / (1.0 + 0.045 * chroma),
                (db * hue[0] - da * hue[1]) / (1.0 + 0.015 * chroma),
            ]
        });
        one.collect()
    };
    let mut p = vec![0.5, 0.3, 0.2, 0.7, 0.0, 0.1];
    for _ in 0..60 {
        let now = errors(&p);
        let slopes: Vec<Vec<f64>> = (0..6)
            .map(|k| {
                let mut q = p.clone();
                q[k] += 1e-6;
                errors(&q)
                    .iter()
                    .zip(&now)
                    .map(|(a, b)| (a - b) / 1e-6)
                    .collect()
            })
            .collect();
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        let normal = slopes
            .iter()
            .map(|a| slopes.iter().map(|b| dot(a, b)).collect());
        let right = slopes.iter().map(|a| -dot(a, &now)).collect();
        let step = solve(normal.collect(), right);
        p.iter_mut().zip(&step).for_each(|(p, s)| *p += s);
    }
    let off = errors(&p);
    let off = off
        .as_chunks::<3>()
        .0
        .iter()
        .map(|e| dot3(*e).sqrt())
        .collect();
    (of(&p), off)
}

/// Linear ProPhoto RGB through the map of skin that `p` makes: src/dng/measured.rs has the map, and
/// `p` the turn of pale skin's hue and of deep skin's, then what their saturation is times.
fn skin(rgb: [f64; 3], p: &[f64]) -> [f64; 3] {
    let most = rgb[0].max(rgb[1]).max(rgb[2]);
    let gap = most - rgb[0].min(rgb[1]).min(rgb[2]);
    // Only of the reds that skin has: from hue 0, where green is as little as blue, to 60.
    if rgb[0] < most || rgb[1] < rgb[2] || gap <= 0.0 {
        return rgb;
    }
    let (hue, saturation) = (60.0 * (rgb[1] - rgb[2]) / gap, gap / most);
    let across = (hue / 15.0).min(1.0).min((45.0 - hue) / 15.0).max(0.0);
    // Every eighth of the saturation, pale skin's up to the fourth and deep skin's from there.
    let much = [0.0, 0.5, 1.0, 1.0, 1.0, 0.5, 0.0, 0.0, 0.0];
    let (i, t) = ((saturation * 8.0).min(7.0) as usize, saturation * 8.0);
    let t = t - i as f64;
    let at = |k: usize, none: f64| {
        let of = |j: usize| much[j] * (p[k + usize::from(j >= 4)] - none);
        none + across * (of(i) * (1.0 - t) + of(i + 1) * t)
    };
    let (hue, saturation) = ((hue + at(0, 0.0)) / 60.0, saturation * at(2, 1.0));
    let low = most * (1.0 - saturation);
    [most, low + hue * (most - low), low]
}

/// The `p` of [`skin`] that brings `seen`, in linear ProPhoto RGB, closest to `real` in Lab, pale
/// people and deep ones counting the same: by Gauss and Newton from no change on.
fn fit_skin(seen: &[[f64; 3]], real: &[[f64; 3]], to_xyz: &Matrix, white: [f64; 3]) -> [f64; 4] {
    let real: Vec<_> = real.iter().map(|x| lab(*x, white)).collect();
    let pale = real.iter().filter(|l| l[0] >= 62.0).count();
    let errors = |p: &[f64]| -> Vec<f64> {
        let one = seen.iter().zip(&real).flat_map(|(rgb, b)| {
            let a = lab(apply(to_xyz, skin(*rgb, p)), white);
            let count = if b[0] >= 62.0 {
                pale
            } else {
                real.len() - pale
            };
            let (chroma, count) = (b[1].hypot(b[2]), (count as f64).sqrt());
            let (da, db) = (a[1] - b[1], a[2] - b[2]);
            [
                (da * b[1] + db * b[2]) / chroma / (1.0 + 0.045 * chroma) / count,
                (db * b[1] - da * b[2]) / chroma / (1.0 + 0.015 * chroma) / count,
            ]
        });
        one.collect()
    };
    let mut p = [0.0, 0.0, 1.0, 1.0];
    for _ in 0..30 {
        let now = errors(&p);
        let slopes = [0, 1, 2, 3].map(|k| {
            let mut q = p;
            q[k] += 1e-6;
            let there = errors(&q);
            there
                .iter()
                .zip(&now)
                .map(|(a, b)| (a - b) / 1e-6)
                .collect::<Vec<_>>()
        });
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        let normal = slopes
            .iter()
            .map(|a| slopes.iter().map(|b| dot(a, b)).collect());
        let step = solve(
            normal.collect(),
            slopes.iter().map(|a| -dot(a, &now)).collect(),
        );
        p.iter_mut().zip(&step).for_each(|(p, s)| *p += s);
    }
    p
}

fn dot3(v: [f64; 3]) -> f64 {
    v.iter().map(|v| v * v).sum()
}

fn main() {
    let dir = std::env::args()
        .nth(1)
        .expect("the folder of rawtoaces-data's data");
    let dir = Path::new(&dir);
    let observer = rows(&read(&dir.join("cmf/cmf_1931.json")));
    let training = rows(&read(&dir.join("training/training_spectral.json")));
    let see = |light: &[f64; N], by: &[Vec<f64>], patch: Option<usize>| -> [f64; 3] {
        let of = |k: usize| {
            let at = |i: usize| light[i] * by[i][k] * patch.map_or(1.0, |p| training[i][p]);
            (0..N).map(at).sum::<f64>()
        };
        [of(0), of(1), of(2)]
    };
    let patches = training[0].len();
    // Every patch and white, by the observer, with white's Y as 1.
    let real = |light: &[f64; N]| {
        let white = see(light, &observer, None);
        let all = (0..patches).map(|p| see(light, &observer, Some(p)).map(|v| v / white[1]));
        (all.collect::<Vec<_>>(), white.map(|v| v / white[1]))
    };
    let d50 = real(&daylight([0.34567, 0.35850]));
    let lights = [tungsten(), daylight([0.31271, 0.32902])];
    for (light, want) in lights.iter().zip([[0.44757, 0.40745], [0.31271, 0.32902]]) {
        let white = real(light).1;
        let sum: f64 = white.iter().sum();
        for k in 0..2 {
            assert!(
                (white[k] / sum - want[k]).abs() < 2e-4,
                "{white:?} is not {want:?}"
            );
        }
    }

    // People's skin: a row each, of a name and the values.
    let people: Vec<Vec<f64>> = std::env::args().nth(2).map_or(Vec::new(), |path| {
        let text = std::fs::read_to_string(path).expect("a table of spectra");
        let number = |v: &str| v.parse().expect("a number");
        let row = |l: &str| l.split(',').skip(1).map(number).collect();
        text.lines().map(row).collect()
    });
    let mut skins = Vec::new();

    let mut files: Vec<_> = std::fs::read_dir(dir.join("camera"))
        .expect("camera data")
        .collect();
    files.sort_by_key(|f| f.as_ref().unwrap().file_name());
    println!("pub(super) const CAMERAS: &[(&str, &str, [[i16; 9]; 2], [[i16; 9]; 2])] = &[");
    for file in files {
        let file = read(&file.unwrap().path());
        let curves = rows(&file);
        let name = |key: &str| file["header"][key].as_str().unwrap().to_owned();
        let (mut colour, mut forward, mut said) = (Vec::new(), Vec::new(), String::new());
        for light in &lights {
            let (there, white) = real(light);
            let neutral = see(light, &curves, None);
            let camera = |p| {
                let seen = see(light, &curves, Some(p));
                [0, 1, 2].map(|k| seen[k] / neutral[k])
            };
            let camera: Vec<_> = (0..patches).map(camera).collect();
            let (to_there, _) = fit(&camera, &there, white);
            let (to_d50, mut off) = fit(&camera, &d50.0, d50.1);
            // From XYZ to the camera's own, green being 1 for white.
            let back = inverse(&to_there);
            colour.push([0, 1, 2].map(|r| back[r].map(|v| v * neutral[r] / neutral[1])));
            forward.push(to_d50);
            off.sort_by(f64::total_cmp);
            said += &format!(" {:.2}/{:.2}", off[patches / 2], off[patches - 1]);
        }
        eprintln!(
            "{} {}: median/worst{said}",
            name("manufacturer"),
            name("model")
        );
        if !people.is_empty() {
            let of = |by: &[Vec<f64>], skin: Option<&Vec<f64>>| {
                let at = |k: usize, i: usize| lights[0][i] * by[i][k] * skin.map_or(1.0, |s| s[i]);
                [0, 1, 2].map(|k| (0..N).map(|i| at(k, i)).sum::<f64>())
            };
            // As people see it, their eyes used to the light (Bradford).
            const CONES: Matrix = [
                [0.8951, 0.2664, -0.1614],
                [-0.7502, 1.7135, 0.0367],
                [0.0389, -0.0685, 1.0296],
            ];
            let white = of(&observer, None);
            let (from, to) = (
                apply(&CONES, white.map(|v| v / white[1])),
                apply(&CONES, d50.1),
            );
            let real = people.iter().map(|skin| {
                let cones = apply(&CONES, of(&observer, Some(skin)).map(|v| v / white[1]));
                apply(
                    &inverse(&CONES),
                    [0, 1, 2].map(|k| cones[k] * to[k] / from[k]),
                )
            });
            let real: Vec<_> = real.collect();
            const TO_XYZ: Matrix = [
                [0.7976749, 0.1351917, 0.0313534],
                [0.2880402, 0.7118741, 0.0000857],
                [0.0, 0.0, 0.82521],
            ];
            let neutral = of(&curves, None);
            let seen = people.iter().map(|skin| {
                let raw = of(&curves, Some(skin));
                let xyz = apply(&forward[0], [0, 1, 2].map(|k| raw[k] / neutral[k]));
                apply(&inverse(&TO_XYZ), xyz)
            });
            let p = fit_skin(&seen.collect::<Vec<_>>(), &real, &TO_XYZ, d50.1);
            eprintln!(
                "  skin: hue {:+.2} {:+.2}, saturation {:.3} {:.3}",
                p[0], p[1], p[2], p[3]
            );
            skins.push(p);
        }
        let whole = |m: &[Matrix]| {
            let one = |m: &Matrix| {
                let v = m
                    .as_flattened()
                    .iter()
                    .map(|v| (v * 1e4).round().to_string());
                format!("[{}]", v.collect::<Vec<_>>().join(", "))
            };
            format!("[{}, {}]", one(&m[0]), one(&m[1]))
        };
        let [make, model] = [name("manufacturer"), name("model")];
        println!(
            "    ({make:?}, {model:?}, {}, {}),",
            whole(&colour),
            whole(&forward)
        );
    }
    println!("];");
    if !skins.is_empty() {
        let middle = [0, 1, 2, 3].map(|k| {
            let mut all: Vec<f64> = skins.iter().map(|p| p[k]).collect();
            all.sort_by(f64::total_cmp);
            (all[(all.len() - 1) / 2] + all[all.len() / 2]) / 2.0
        });
        eprintln!("skin, the middle of {} cameras: {middle:.3?}", skins.len());
    }
}
