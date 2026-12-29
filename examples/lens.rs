//! How well the lens data in raw files undoes what the lens did, against the camera's own JPEG:
//! patches of the JPEG are looked for in the picture rendered here, without and with the data.
//!
//!     cargo run --release --example lens -- <file>...
//!
//! For each file: how far off the detail is, in ten thousandths of its distance from the middle
//! and apart from the picture's scale, before and after. Files whose JPEG was not corrected, is
//! too small, or has too few patches that are found again have no say, and it says so.

use fcs_raw::edit::{Control, DevelopParams, Editor, View};
use std::error::Error;

/// The longest side pictures are compared at, and half a patch's side.
const SIZE: usize = 1600;
const HALF: i32 = 14;
/// How far along the radius to look, and how alike patches must be.
const REACH: i32 = 90;
const ALIKE: f32 = 0.95;

struct Grey {
    w: usize,
    h: usize,
    data: Vec<f32>,
}

impl Grey {
    fn new(w: usize, h: usize, rgb: &[u8]) -> Self {
        let light =
            |p: &[u8; 3]| 0.3 * f32::from(p[0]) + 0.6 * f32::from(p[1]) + 0.1 * f32::from(p[2]);
        let data = rgb.as_chunks::<3>().0.iter().map(light).collect();
        Self { w, h, data }
    }

    /// Made smaller, `w` by `h`, by averages.
    fn resized(&self, w: usize, h: usize) -> Self {
        let part = |i: usize, of: usize, from: usize| {
            let start = i * from / of;
            start..((i + 1) * from / of).max(start + 1)
        };
        let mut data = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let (xs, ys) = (part(x, w, self.w), part(y, h, self.h));
                let n = (xs.len() * ys.len()) as f32;
                let rows = ys.map(|j| &self.data[j * self.w..][xs.clone()]);
                data.push(rows.flatten().sum::<f32>() / n);
            }
        }
        Self { w, h, data }
    }

    fn patch(&self, at: [i32; 2]) -> Option<impl Iterator<Item = f32> + '_> {
        let [x, y] = at.map(|v| v - HALF);
        let side = 2 * HALF as usize + 1;
        let inside = |v: i32, most: usize| v >= 0 && v as usize + side <= most;
        (inside(x, self.w) && inside(y, self.h)).then(|| {
            let rows = (y as usize..y as usize + side).map(move |y| y * self.w + x as usize);
            rows.flat_map(move |at| self.data[at..at + side].iter().copied())
        })
    }
}

/// The correlation of two patches; -1 for those that leave the picture or show nothing.
fn alike(a: &Grey, pa: [i32; 2], b: &Grey, pb: [i32; 2]) -> f32 {
    let (Some(a), Some(b)) = (a.patch(pa), b.patch(pb)) else {
        return -1.0;
    };
    let [mut u, mut v, mut uu, mut vv, mut uv, mut n] = [0.0f32; 6];
    for (a, b) in a.zip(b) {
        (u, v, n) = (u + a, v + b, n + 1.0);
        (uu, vv, uv) = (uu + a * a, vv + b * b, uv + a * b);
    }
    let (var_u, var_v) = (uu / n - (u / n).powi(2), vv / n - (v / n).powi(2));
    match var_u < 25.0 || var_v < 25.0 {
        true => -1.0,
        false => (uv / n - u / n * v / n) / (var_u * var_v).sqrt(),
    }
}

/// How many times farther out than in `theirs` its detail is in `ours`, for each patch found.
fn moved(theirs: &Grey, ours: &Grey) -> Vec<f64> {
    let middle = [theirs.w as f64 / 2.0, theirs.h as f64 / 2.0];
    let mut out = Vec::new();
    for (gx, gy) in (0..40).flat_map(|gy| (0..60).map(move |gx| (gx, gy))) {
        let at = [gx * theirs.w / 60, gy * theirs.h / 40].map(|v| v as i32 + HALF);
        let d = [0, 1].map(|k| f64::from(at[k]) - middle[k]);
        let r = d[0].hypot(d[1]);
        if r < 60.0 {
            continue;
        }
        let place = |along: i32, side: i32| {
            let (along, side) = (f64::from(along) / r, f64::from(side) / r);
            [d[0] * along - d[1] * side, d[1] * along + d[0] * side]
        };
        let score = |along: i32, side: i32| {
            let by = place(along, side);
            let to = [0, 1].map(|k| (f64::from(at[k]) + by[k]).round() as i32);
            alike(theirs, at, ours, to)
        };
        let all = (-2..=2).flat_map(|s| (-REACH..=REACH).map(move |a| (a, s)));
        let scored = all.map(|(a, s)| (score(a, s), a, s));
        let best = scored.max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        if best.0 < ALIKE || best.1.abs() == REACH {
            continue;
        }
        // Between pixels, by a parabola through the best and its neighbours.
        let (l, r2) = (score(best.1 - 1, best.2), score(best.1 + 1, best.2));
        let bend = l + r2 - 2.0 * best.0;
        let part = if bend < -1e-6 {
            (l - r2) / (2.0 * bend)
        } else {
            0.0
        };
        out.push((
            r,
            1.0 + (f64::from(best.1) + f64::from(part.clamp(-0.5, 0.5))) / r,
        ));
    }
    // By twentieths of the way out, the middle one of each.
    let corner = middle[0].hypot(middle[1]);
    let ring = |i: usize| {
        let inside = out.iter().filter(|p| (p.0 / corner * 20.0) as usize == i);
        let mut inside: Vec<f64> = inside.map(|p| p.1).collect();
        inside.sort_by(f64::total_cmp);
        (inside.len() >= 6).then(|| inside[inside.len() / 2])
    };
    (0..20).filter_map(ring).collect()
}

fn check(file: &str) -> Result<String, Box<dyn Error>> {
    let bytes = std::fs::read(file)?;
    let mut raw = fcs_raw::decode(&bytes)?;
    if raw.lens.is_none() {
        return Ok("no lens data".into());
    }
    raw.orientation = 1;
    let mut params = DevelopParams::default();
    params.frame.orientation = Some(1);
    let mut render = |plain: bool| -> fcs_raw::Result<Grey> {
        if plain {
            raw.lens = None;
        }
        let picture =
            Editor::new(&raw).render_rgb8(&params, &View::fit(SIZE), &Control::default())?;
        Ok(Grey::new(picture.width, picture.height, &picture.pixels))
    };
    let (corrected, plain) = (render(false)?, render(true)?);
    let shape = plain.w as f64 / plain.h as f64;
    let previews = fcs_raw::inspect(&bytes)?.previews;
    let same = |w: usize, h: usize| w >= 800 && (w as f64 / h as f64 / shape - 1.0).abs() < 0.02;
    let largest = previews
        .iter()
        .filter(|p| same(p.width, p.height))
        .max_by_key(|p| p.width);
    let Some(largest) = largest else {
        return Ok("no JPEG to compare with".into());
    };
    let jpeg = largest.picture(&bytes, 1)?;
    let jpeg = Grey::new(jpeg.width, jpeg.height, &jpeg.pixels).resized(plain.w, plain.h);
    let off = |ours: &Grey| {
        let rings = moved(&jpeg, ours);
        let mean = rings.iter().sum::<f64>() / rings.len() as f64;
        let square = rings.iter().map(|v| (v / mean - 1.0).powi(2)).sum::<f64>();
        (rings.len() >= 6).then(|| (square / rings.len() as f64).sqrt() * 1e4)
    };
    Ok(match (off(&plain), off(&corrected)) {
        (Some(before), Some(after)) => format!("{before:.0}\t{after:.0}"),
        _ => "too little detail found again".into(),
    })
}

fn main() {
    for file in std::env::args().skip(1) {
        let name = file.rsplit(['/', '\\']).next().unwrap_or(&file);
        match check(&file) {
            Ok(text) => println!("{name}\t{text}"),
            Err(e) => println!("{name}\t{e}"),
        }
    }
}
