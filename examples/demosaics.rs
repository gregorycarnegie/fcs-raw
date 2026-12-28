//! The editor's demosaics against each other: photos are developed at a third of their size,
//! where every pixel had all three colours, put under a colour filter again, and compared with
//! what is made of them. Then the same with a drawing of rings, all grey, that grow too fine to
//! tell apart. Finally the time each takes for 24 megapixels, best of three.
//!
//! cargo run --release --example demosaics -- <file>...

use fcs_raw::edit::{Control, Demosaic, DevelopParams, Editor, View};
use fcs_raw::{Cfa, ColorSpace, Raw};
use std::time::{Duration, Instant};

type Picture = (usize, usize, Vec<[f32; 3]>);

const WAYS: [Demosaic; 3] = [Demosaic::Fast, Demosaic::Detail, Demosaic::DetailThreePass];

fn filters() -> [(&'static str, Cfa); 2] {
    let rows = [1, 1, 0, 1, 1, 2, 1, 1, 2, 1, 1, 0, 2, 0, 1, 0, 2, 1];
    let more = [1, 1, 2, 1, 1, 0, 1, 1, 0, 1, 1, 2, 0, 2, 1, 2, 0, 1];
    [
        ("Bayer", Cfa::new(2, 2, &[0, 1, 1, 2]).unwrap()),
        ("X-Trans", Cfa::new(6, 6, &[rows, more].concat()).unwrap()),
    ]
}

/// `picture` as a sensor behind `cfa` has it; `like` is any decoded file.
fn sensor(like: &Raw, (w, h, picture): &Picture, cfa: Cfa) -> Raw {
    let mut raw = like.clone();
    (raw.width, raw.height, raw.cpp) = (*w, *h, 1);
    raw.active_area = (0, 0, *w as u32, *h as u32);
    raw.crop = raw.active_area;
    raw.cfa = Some(cfa);
    raw.floats = None;
    let level = |(i, p): (usize, &[f32; 3])| (p[usize::from(cfa.at(i / w, i % w))] * 6e4) as u16;
    raw.data = picture.iter().enumerate().map(level).collect();
    raw.black.repeat = (1, 1);
    raw.black.levels = vec![0.0];
    raw.black.rows.clear();
    raw.black.cols.clear();
    (raw.white, raw.neutral) = ([6e4; 3], [1.0; 3]);
    (raw.xyz_to_cam, raw.hue_sat_map, raw.look_table) = (None, None, None);
    (raw.profile, raw.warp, raw.lens, raw.noise) = (None, None, None, None);
    (raw.exposure, raw.orientation) = (0.0, 1);
    raw
}

fn render(raw: &Raw, demosaic: Demosaic) -> Vec<[f32; 3]> {
    let mut params = DevelopParams::default();
    params.sensor.demosaic = demosaic;
    let view = View::full().space(ColorSpace::LinearSrgb);
    let out = Editor::new(raw).render_linear(&params, &view, &Control::default());
    out.unwrap().pixels.as_chunks::<3>().0.to_vec()
}

/// Brightness's error as a peak signal to noise ratio in dB, and colour's, in thousandths of
/// white: both of the square roots of light, which are about as even to the eye.
fn errors(want: &Picture, got: &[[f32; 3]]) -> [f64; 2] {
    let (w, h, want) = want;
    let mut sum = [0.0f64; 2];
    for (i, (a, b)) in want.iter().zip(got).enumerate() {
        if !(8..w - 8).contains(&(i % w)) || !(8..h - 8).contains(&(i / w)) {
            continue;
        }
        let off: [f64; 3] = std::array::from_fn(|c| {
            let root = |v: f32| f64::from(v.clamp(0.0, 1.0)).sqrt();
            root(b[c]) - root(a[c])
        });
        let light = 0.25 * off[0] + 0.5 * off[1] + 0.25 * off[2];
        sum[0] += light * light;
        sum[1] += off.iter().map(|o| (o - light) * (o - light)).sum::<f64>() / 3.0;
    }
    let mean = sum.map(|v| v / ((w - 16) * (h - 16)) as f64);
    [-10.0 * mean[0].log10(), 1000.0 * mean[1].sqrt()]
}

fn rings(w: usize, h: usize) -> Picture {
    let at = |i: usize| {
        let (x, y) = ((i % w) as f32, (i / w) as f32);
        // At the far corner, as fine as pixels go.
        let r2 = (x * x + y * y) / (w * w + h * h) as f32;
        let most = std::f32::consts::PI * (w as f32).hypot(h as f32) / 2.0;
        [0.4 + 0.35 * (r2 * most).cos(); 3]
    };
    (w, h, (0..w * h).map(at).collect())
}

fn main() {
    let mut like = None;
    let mut photos: Vec<Picture> = Vec::new();
    for file in std::env::args().skip(1) {
        let raw = fcs_raw::decode(&std::fs::read(&file).unwrap()).unwrap();
        let params = DevelopParams::default();
        let editor = Editor::new(&raw);
        let (w, h) = editor.size(&params, None).unwrap();
        let view = View::fit(w.max(h) / 3).space(ColorSpace::LinearSrgb);
        let out = editor.render(&params, &view, &Control::default()).unwrap();
        let pixels = out.pixels.as_chunks::<3>().0;
        let pixels = pixels
            .iter()
            .map(|p| p.map(|v| v.clamp(0.0, 1.0)))
            .collect();
        photos.push((out.width, out.height, pixels));
        like = Some(raw);
    }
    let like = like.expect("a file");
    println!(
        "| Filter | Demosaic | Photos: detail | false colour | Rings: detail | false colour | 24 MP |"
    );
    println!("|---|---|---|---|---|---|---|");
    for (name, cfa) in filters() {
        for way in WAYS {
            let mut mean = [0.0; 2];
            for photo in &photos {
                let of = errors(photo, &render(&sensor(&like, photo, cfa), way));
                (0..2).for_each(|k| mean[k] += of[k] / photos.len() as f64);
            }
            let drawn = rings(900, 600);
            let ring = errors(&drawn, &render(&sensor(&like, &drawn, cfa), way));
            let large = sensor(&like, &rings(6000, 4000), cfa);
            let times = (0..3).map(|_| {
                let start = Instant::now();
                render(&large, way);
                start.elapsed()
            });
            let time = times.min().unwrap_or(Duration::ZERO).as_secs_f64() * 1e3;
            println!(
                "| {name} | {way:?} | {:.1} dB | {:.1} | {:.1} dB | {:.1} | {time:.0} ms |",
                mean[0], mean[1], ring[0], ring[1]
            );
        }
    }
}
