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

#[cfg(test)]
mod tests {
    use super::super::tests::{RGGB, noise, sensor};
    use super::*;
    use crate::Cfa;
    use googletest::prelude::*;

    #[gtest]
    fn a_noisier_iso_is_taken_to_be_noisier() {
        // 50,000 electrons at ISO 100, and an error of three in reading them.
        let [scale, offset] = typical(100.0);
        expect_that!(scale, near(2e-5, 1e-10));
        expect_that!(offset, near(3.6e-9, 1e-13));
        let [scale, offset] = typical(6400.0);
        expect_that!(scale, near(64.0 * 2e-5, 1e-8));
        expect_that!(offset, near(4096.0 * 3.6e-9, 1e-9));
        expect_that!(typical(0.0), eq(typical(25.0)));
    }

    /// `w` x `h` steps of grey, with noise of `scale` and `offset`; a border about it of `edge`
    /// samples and `black`.
    fn steps(w: usize, h: usize, [scale, offset]: [f32; 2]) -> Raw {
        let grey = |x: f32, _: f32| [0.8 * 2f32.powi(-((x as i32) / 40)); 3];
        let mut raw = sensor(Some(Cfa::bayer(RGGB)), w, h, grey);
        for (i, v) in raw.data.iter_mut().enumerate() {
            let own = (f32::from(*v) - 100.0) / 4000.0;
            let own = own + (scale * own + offset).sqrt() * noise(i);
            *v = (100.0 + own * 4000.0).round().max(0.0) as u16;
        }
        raw
    }

    #[gtest]
    fn noise_is_measured_over_brightness() {
        let is = [4e-4, 4e-6];
        let raw = steps(240, 160, is);
        let [scale, offset] = measured(&raw).unwrap();
        expect_that!(scale, near(is[0], is[0] * 0.35));
        expect_that!(offset, near(is[1], 2e-5));
        // Floating-point samples say the same, and so does an active area inside a border.
        let mut floats = raw.clone();
        floats.floats = Some(raw.data.iter().map(|&v| v.into()).collect());
        floats.data = vec![0; raw.data.len()];
        expect_that!(measured(&floats), some(eq([scale, offset])));
        let (w, h) = (raw.width + 6, raw.height + 4);
        let mut border = raw.clone();
        border.data = (0..w * h)
            .map(|i| match (i % w, i / w) {
                (x, y) if x >= 6 && y >= 4 => raw.data[(y - 4) * raw.width + x - 6],
                _ => 9999,
            })
            .collect();
        (border.width, border.height) = (w, h);
        border.active_area = (6, 4, raw.width as u32, raw.height as u32);
        border.crop = (0, 0, raw.width as u32, raw.height as u32);
        expect_that!(measured(&border), some(eq([scale, offset])));
        // One of a single tone does not tell how noise goes with it, nor one too small.
        expect_that!(measured(&steps(40, 160, is)), none());
        expect_that!(measured(&steps(16, 160, is)), none());
        // Of no noise at all there is none.
        let still = measured(&steps(240, 160, [0.0; 2])).unwrap();
        expect_that!(still, each(all![ge(0.0), lt(1e-6)]));
    }

    /// Black says nothing of how noise goes with light.
    #[gtest]
    fn noise_is_not_measured_in_the_dark() {
        let is = [4e-4, 4e-5];
        let mut raw = steps(240, 160, is);
        let [scale, offset] = measured(&raw).unwrap();
        let mut darken = |part: std::ops::Range<usize>, to: fn(usize) -> u16| {
            let data = raw.data.iter_mut().enumerate();
            let part = data.filter(|(i, _)| part.contains(&(i % 240)));
            part.for_each(|(i, v)| *v = to(i));
            measured(&raw).unwrap()
        };
        let dark = darken(0..40, |_| 100);
        expect_that!(dark[0], near(scale, scale * 0.5));
        expect_that!(dark[1], near(offset, offset * 0.5));
        // Less than a level above it, on average, is as dark as is told apart.
        let faint = darken(120..160, |i| 100 + (crate::pinned::chance(i) % 2) as u16);
        expect_that!(faint, each(ge(0.0)));
    }

    /// Twelve even parts of a brightness are enough to tell its noise by.
    #[gtest]
    fn a_dozen_parts_tell_a_brightness() {
        let found = |across: usize| {
            // All clipped but three greys; the last holds four parts across and three down.
            let area = |x: usize, y: usize| match (x, y) {
                (0..60, 0..60) => Some(0.45),
                (100..160, 0..60) => Some(0.22),
                (200.., 100..125) if x < 200 + across => Some(0.1),
                _ => None,
            };
            let mut raw = sensor(Some(Cfa::bayer(RGGB)), 338, 242, |_, _| [1.0; 3]);
            for (i, v) in raw.data.iter_mut().enumerate() {
                if let Some(light) = area(i % 338, i / 338) {
                    let own = light + (4e-4 * light + 4e-6f32).sqrt() * noise(i);
                    *v = (100.0 + own * 4000.0) as u16;
                }
            }
            measured(&raw).is_some()
        };
        expect_that!((found(29), found(24)), eq((true, false)));
    }

    /// Noise as strong as the light is none a sensor has.
    #[gtest]
    fn too_much_noise_is_none() {
        let raw = sensor(Some(Cfa::bayer(RGGB)), 240, 160, |_, _| [0.0; 3]);
        let mut raw = raw;
        for (i, v) in raw.data.iter_mut().enumerate() {
            let one_in = [4, 8, 16, 32][i % 240 / 60];
            *v = 100 + 3500 * u16::from(crate::pinned::chance(i).is_multiple_of(one_in));
        }
        expect_that!(measured(&raw), none());
    }

    /// Where samples reach nine tenths of white they may have clipped.
    #[gtest]
    fn noise_is_not_measured_near_white() {
        let raw = steps(240, 160, [4e-4, 4e-6]);
        let up_to = |most: f32| {
            let mut floats = raw.clone();
            (floats.white, floats.black.levels) = ([1.0; 3], vec![0.0]);
            let level = |(i, v): (usize, &u16)| match i % 240 % 16 {
                0 | 1 => most,
                _ => ((f32::from(*v) - 100.0) / 4000.0).min(most),
            };
            floats.floats = Some(raw.data.iter().enumerate().map(level).collect());
            floats.data.fill(0);
            measured(&floats).is_some()
        };
        expect_that!((up_to(0.05), up_to(0.9)), eq((true, false)));
    }
}
