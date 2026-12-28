//! How noisy a sensor's samples are: as its file says, as they show, or as its ISO suggests.

use super::detail::Noise;
use super::sensor::Sensor;
use crate::Raw;

/// The noise of each colour's samples of `raw`, 0 to 1 as [`Raw::noise`] counts them.
pub(crate) fn of(raw: &Raw) -> Noise {
    let shown =
        || [measured(raw).unwrap_or_else(|| typical(raw.shot.iso.unwrap_or(100) as f32)); 3];
    raw.noise.unwrap_or_else(shown)
}

/// A full-frame sensor's of today: 50,000 electrons fill a sample at ISO 100, and reading it
/// errs by three.
fn typical(iso: f32) -> [f32; 2] {
    let full = 50_000.0 * 100.0 / iso.clamp(25.0, 1e6);
    [1.0 / full, (3.0 / full).powi(2)]
}

/// Blocks looked at, across and down, and samples of one colour to a block's side.
const BLOCKS: (usize, usize) = (80, 56);
const SIDE: usize = 8;

/// The noise of a picture's evenest parts, over their brightness.
fn measured(raw: &Raw) -> Option<[f32; 2]> {
    let (ax, ay, aw, ah) = raw.active_area;
    let (ax, ay, aw, ah) = (ax as usize, ay as usize, aw as usize, ah as usize);
    // The same place of the filter's pattern again.
    let step = raw.cfa.map_or(1, |c| c.size().0.max(c.size().1));
    let span = step * SIDE;
    if aw < span + step || ah < span + step {
        return None;
    }
    let level = |x: usize, y: usize| {
        let at = ((ay + y) * raw.width + ax + x) * raw.cpp;
        let v = match &raw.floats {
            Some(floats) => floats[at],
            None => f32::from(raw.data[at]),
        };
        let black = raw.black.at(y, x, 0, raw.cpp);
        (v - black) / (raw.white[0] - black).max(1.0)
    };
    // By brightness, four to an EV from white down.
    let mut bins: Vec<Vec<[f32; 2]>> = vec![Vec::new(); 48];
    let phases = step.min(2);
    for i in 0..BLOCKS.0 * BLOCKS.1 {
        let (bx, by) = (i % BLOCKS.0, i / BLOCKS.0);
        let place = |k: usize, n: usize, len: usize, odd: usize| {
            (len - span - step) * k / n / step * step + odd % phases
        };
        let x0 = place(bx, BLOCKS.0, aw, i);
        let y0 = place(by, BLOCKS.1, ah, i / 3);
        let v: [[f32; SIDE]; SIDE] =
            std::array::from_fn(|r| std::array::from_fn(|c| level(x0 + c * step, y0 + r * step)));
        let mean = v.iter().flatten().sum::<f32>() / (SIDE * SIDE) as f32;
        let most = v.iter().flatten().copied().fold(0.0, f32::max);
        if !(mean > 0.0 && most < 0.9) {
            continue;
        }
        // What a line through its neighbours misses each sample by, and nothing that changes
        // evenly.
        let bend = |of: &dyn Fn(usize, usize) -> f32| {
            let mut sum = 0.0;
            for a in 0..SIDE {
                for b in 1..SIDE - 1 {
                    sum += (of(a, b - 1) - 2.0 * of(a, b) + of(a, b + 1)).powi(2);
                }
            }
            sum / (6 * SIDE * (SIDE - 2)) as f32
        };
        let variance = bend(&|a, b| v[a][b]).min(bend(&|a, b| v[b][a]));
        let bin = ((-mean.log2() * 4.0).max(0.0) as usize).min(bins.len() - 1);
        bins[bin].push([mean, variance]);
    }
    // Detail only adds: the evenest are nearly noise alone, if a little lucky.
    let mut points = Vec::new();
    for bin in &mut bins {
        if bin.len() < 12 {
            continue;
        }
        bin.sort_by(|a, b| a[1].total_cmp(&b[1]));
        let [mean, variance] = bin[bin.len() / 6];
        points.push([mean, variance * 1.2]);
    }
    if points.len() < 3 {
        return None;
    }
    // The line that misses them by the least of their own size.
    let mut s = [0.0f64; 5];
    for [x, v] in points {
        let (x, v) = (f64::from(x), f64::from(v).max(1e-12));
        let w = 1.0 / (v * v);
        for (sum, add) in s.iter_mut().zip([w, w * x, w * x * x, w * v, w * x * v]) {
            *sum += add;
        }
    }
    let [w, wx, wxx, wv, wxv] = s;
    let whole = w * wxx - wx * wx;
    let mut scale = (w * wxv - wx * wv) / whole;
    let mut offset = (wxx * wv - wx * wxv) / whole;
    if offset < 0.0 || !offset.is_finite() {
        (scale, offset) = (wxv / wxx, 0.0);
    }
    if scale < 0.0 {
        (scale, offset) = (0.0, wv / w);
    }
    let found = [scale as f32, offset as f32];
    found
        .iter()
        .all(|v| v.is_finite() && *v < 0.1)
        .then_some(found)
}

/// `noise` of samples balanced as `sensor` balances them.
pub(crate) fn balanced(noise: Noise, sensor: &Sensor) -> Noise {
    std::array::from_fn(|c| {
        let gain = sensor.gains[c];
        [noise[c][0] * gain, noise[c][1] * gain * gain]
    })
}
