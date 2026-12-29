//! What a pixel's rendering depends on besides itself, worked out once on a small copy of the
//! whole picture and looked up between its pixels: how bright its surroundings are, the haze over
//! them, and their colour. So every part of a picture comes out the same at any size and in any
//! tiles.
//!
//! Surroundings are averaged without crossing edges by the guided filter (He, Sun and Tang,
//! 2013), whose coefficients are what is kept, after its authors' fast version (2015). Haze is
//! found by the dark channel prior (He, Sun and Tang, 2009).

use super::sensor::Sensor;
use crate::Raw;
use crate::develop::CLIPPING;
use rayon::prelude::*;

/// The most pixels along the copy's longer side.
const LONGEST: usize = 768;

/// The darkest light told apart, in EV below the sensor's white.
const DARKEST: f32 = -14.0;

/// How bright balanced camera colour is, in EV below the sensor's white.
pub(crate) fn light([r, g, b]: [f32; 3]) -> f32 {
    (0.25 * r + 0.5 * g + 0.25 * b).max(DARKEST.exp2()).log2()
}

/// What is known of a place.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Around {
    /// The brightness of its small surroundings, as a line of its own: slope, then height.
    pub fine: [f32; 2],
    /// And of its large ones.
    pub coarse: [f32; 2],
    /// The part of the light that is the scene's own and not haze.
    pub clear: [f32; 2],
    /// How much brighter red and blue are than green, in EV.
    pub colour: [f32; 2],
}

/// The copy, and what was worked out on it.
#[derive(Clone, Debug)]
pub(crate) struct Guide {
    w: usize,
    h: usize,
    /// Pixels of the active area to one of its own.
    step: f64,
    around: Vec<[f32; 8]>,
    /// The haze's own light.
    pub air: [f32; 3],
}

impl Guide {
    pub fn new(raw: &Raw, sensor: &Sensor) -> Self {
        let (_, _, aw, ah) = raw.active_area;
        let step = Sensor::bin_step(raw);
        let bin = (aw.max(ah) as usize).div_ceil(LONGEST).div_ceil(step) * step;
        let (w, h) = Sensor::size(raw, bin);
        let rows: Vec<_> = (0..h).step_by(16).collect();
        let bands = rows.par_iter().map(|&y| {
            let band = sensor.rgb(bin, 0..w, y..(y + 16).min(h));
            band.data
        });
        let rgb: Vec<[f32; 3]> = bands.collect::<Vec<_>>().concat();
        let own: Vec<f32> = rgb.iter().map(|&p| light(p)).collect();
        // A hundredth and a twentieth of the picture across.
        let part = |n: usize| (w.max(h) / n).max(1);
        let (fine, (coarse, (air, clear))) = rayon::join(
            || guided(&own, &own, w, h, part(200), 0.05),
            || {
                rayon::join(
                    || guided(&own, &own, w, h, part(40), 0.4),
                    || {
                        let (air, clear) = haze(&rgb, w, h, part(100));
                        (air, guided(&own, &clear, w, h, part(40), 0.05))
                    },
                )
            },
        );
        let colour = colours(&rgb, sensor.gains, w, h);
        let around = (0..w * h).map(|i| {
            let ([a, b], [c, d], [e, f], [g, h]) = (fine[i], coarse[i], clear[i], colour[i]);
            [a, b, c, d, e, f, g, h]
        });
        Self {
            w,
            h,
            step: bin as f64,
            around: around.collect(),
            air,
        }
    }

    /// Its width and height, and the pixels of the active area to one of its own.
    pub fn size(&self) -> (usize, usize, f64) {
        (self.w, self.h, self.step)
    }

    /// What is known of each of its pixels, as [`Around`] has it.
    pub fn numbers(&self) -> &[f32] {
        self.around.as_flattened()
    }

    /// What is known of `at`, in pixels of the active area.
    pub fn at(&self, at: [f64; 2]) -> Around {
        let place = |v: f64, n: usize| {
            let v = (v / self.step - 0.5).max(0.0).min((n - 1) as f64);
            let i = (v as usize).min(n.saturating_sub(2));
            (i, (v - i as f64) as f32)
        };
        let ((x, fx), (y, fy)) = (place(at[0], self.w), place(at[1], self.h));
        let across = |y: usize| {
            let row = &self.around[y.min(self.h - 1) * self.w..][..self.w];
            let (a, b) = (&row[x], &row[(x + 1).min(self.w - 1)]);
            std::array::from_fn::<f32, 8, _>(|k| a[k] + (b[k] - a[k]) * fx)
        };
        let (above, below) = (across(y), across(y + 1));
        let v = std::array::from_fn::<f32, 8, _>(|k| above[k] + (below[k] - above[k]) * fy);
        Around {
            fine: [v[0], v[1]],
            coarse: [v[2], v[3]],
            clear: [v[4], v[5]],
            colour: [v[6], v[7]],
        }
    }
}

/// The mean of the values up to `r` away each way, those past the edge left out.
fn mean(plane: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let line = |values: &mut dyn Iterator<Item = f32>, sums: &mut Vec<f64>| {
        sums.clear();
        sums.push(0.0);
        let mut sum = 0.0;
        for v in values {
            sum += f64::from(v);
            sums.push(sum);
        }
    };
    let over = |sums: &[f64], i: usize| {
        let (from, to) = (i.saturating_sub(r), (i + r + 1).min(sums.len() - 1));
        ((sums[to] - sums[from]) / (to - from) as f64) as f32
    };
    let mut sums = Vec::new();
    let mut across = vec![0.0; w * h];
    for (row, out) in plane.chunks_exact(w).zip(across.chunks_exact_mut(w)) {
        line(&mut row.iter().copied(), &mut sums);
        out.iter_mut()
            .enumerate()
            .for_each(|(x, o)| *o = over(&sums, x));
    }
    let mut out = vec![0.0; w * h];
    for x in 0..w {
        line(&mut (0..h).map(|y| across[y * w + x]), &mut sums);
        (0..h).for_each(|y| out[y * w + x] = over(&sums, y));
    }
    out
}

/// `plane` averaged over `r` pixels each way where `by` is even, as lines of `by`: slope and
/// height. What varies by less than `edge` (a variance) counts as even.
fn guided(by: &[f32], plane: &[f32], w: usize, h: usize, r: usize, edge: f32) -> Vec<[f32; 2]> {
    let times =
        |a: &[f32], b: &[f32]| -> Vec<f32> { a.iter().zip(b).map(|(a, b)| a * b).collect() };
    let of = |plane: &[f32]| mean(plane, w, h, r);
    let (mean_by, mean_own) = (of(by), of(plane));
    let (square, cross) = (of(&times(by, by)), of(&times(by, plane)));
    let lines: Vec<[f32; 2]> = (0..w * h)
        .map(|i| {
            let variance = (square[i] - mean_by[i] * mean_by[i]).max(0.0);
            let slope = (cross[i] - mean_by[i] * mean_own[i]) / (variance + edge);
            [slope, mean_own[i] - slope * mean_by[i]]
        })
        .collect();
    let part = |k: usize| of(&lines.iter().map(|l| l[k]).collect::<Vec<_>>());
    part(0)
        .into_iter()
        .zip(part(1))
        .map(|(a, b)| [a, b])
        .collect()
}

/// The haze's light, and how much of each pixel's is not it.
fn haze(rgb: &[[f32; 3]], w: usize, h: usize, r: usize) -> ([f32; 3], Vec<f32>) {
    // The least of all channels nearby.
    let darkest = |of: &dyn Fn(&[f32; 3]) -> f32| {
        let own: Vec<f32> = rgb.iter().map(of).collect();
        let least = |near: &mut dyn Iterator<Item = f32>| near.fold(f32::INFINITY, f32::min);
        let across = |i: usize| {
            let (y, x) = (i / w, i % w);
            let row = &own[y * w..][..w];
            least(&mut row[x.saturating_sub(r)..(x + r + 1).min(w)].iter().copied())
        };
        let across: Vec<f32> = (0..w * h).into_par_iter().map(across).collect();
        let down = |i: usize| {
            let (y, x) = (i / w, i % w);
            least(&mut (y.saturating_sub(r)..(y + r + 1).min(h)).map(|y| across[y * w + x]))
        };
        (0..w * h).into_par_iter().map(down).collect::<Vec<f32>>()
    };
    let dark = darkest(&|p| p.iter().copied().fold(f32::INFINITY, f32::min));
    let mut order: Vec<usize> = (0..w * h).collect();
    let few = (w * h / 1000).clamp(1, (w * h - 1).max(1));
    if w * h > 1 {
        order.select_nth_unstable_by(few, |&a, &b| dark[b].total_cmp(&dark[a]).then(a.cmp(&b)));
    }
    let mut air = [0.0f32; 3];
    for &i in &order[..few] {
        (0..3).for_each(|c| air[c] += rgb[i][c].clamp(0.0, 1.0) / few as f32);
    }
    // A picture of the dark has no haze to speak of.
    let air = air.map(|v| v.max(0.05));
    let over = darkest(&|p| (0..3).map(|c| p[c] / air[c]).fold(f32::INFINITY, f32::min));
    (air, over.iter().map(|v| 1.0 - v.clamp(0.0, 1.0)).collect())
}

/// How much brighter red and blue are than green, in EV: of each pixel, and where one clipped,
/// of those around that did not.
fn colours(rgb: &[[f32; 3]], clips: [f32; 3], w: usize, h: usize) -> Vec<[f32; 2]> {
    // Weighted sums and weights, the finest first, each level half the last.
    let own = rgb.iter().map(|p| {
        let clipped = (0..3).map(|c| p[c] / clips[c]).fold(0.0, f32::max);
        let [from, _] = CLIPPING;
        // The brighter the surer; nothing near clipping.
        let sure = ((from - clipped) / 0.05).clamp(0.0, 1.0) * p[1].clamp(0.0, 1.0);
        let ev = |v: f32| (v.max(1e-5) / p[1].max(1e-5)).log2().clamp(-4.0, 4.0);
        [ev(p[0]) * sure, ev(p[2]) * sure, sure]
    });
    let mut levels = vec![(own.collect::<Vec<_>>(), w, h)];
    while let Some((last, w, h)) = levels.last()
        && w.max(h) > &1
    {
        let (half, high) = (w.div_ceil(2), h.div_ceil(2));
        let mut next = vec![[0.0f32; 3]; half * high];
        for (i, v) in last.iter().enumerate() {
            let sum = &mut next[i / w / 2 * half + i % w / 2];
            (0..3).for_each(|k| sum[k] += v[k]);
        }
        levels.push((next, half, high));
    }
    // From the coarsest down, each fills in what the finer one is unsure of.
    let Some((top, mut fw, mut fh)) = levels.pop() else {
        return Vec::new();
    };
    let mut filled: Vec<[f32; 2]> = top
        .iter()
        .map(|[r, b, n]| [r / n.max(1e-6), b / n.max(1e-6)])
        .collect();
    while let Some((own, w, h)) = levels.pop() {
        let next = (0..w * h).map(|i| {
            let place = |v: usize, n: usize| {
                let v = (v as f32 / 2.0 - 0.25).clamp(0.0, (n - 1) as f32);
                (v as usize, (v as usize + 1).min(n - 1), v.fract())
            };
            let ((x0, x1, fx), (y0, y1, fy)) = (place(i % w, fw), place(i / w, fh));
            let [r, b, n] = own[i];
            let around = [0, 1].map(|k| {
                let at = |y: usize, x: usize| filled[y * fw + x][k];
                let (a, b) = (at(y0, x0), at(y0, x1));
                let (c, d) = (at(y1, x0), at(y1, x1));
                let (up, down) = (a + (b - a) * fx, c + (d - c) * fx);
                up + (down - up) * fy
            });
            // Half sure is sure enough.
            let sure = (n * 4.0).min(1.0);
            let own = [r, b].map(|v| v / n.max(1e-6));
            [0, 1].map(|k| around[k] + (own[k] - around[k]) * sure)
        });
        filled = next.collect();
        (fw, fh) = (w, h);
    }
    filled
}
