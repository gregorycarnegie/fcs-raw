//! Noise, false colours, fringes and sharpness of camera colour, in linear light.
//!
//! Noise is taken out of brightness and colour apart, in steps of size (an undecimated wavelet
//! transform with a B3 spline: Starck and Murtagh, 1994): what is small against the noise of its
//! step, by the sensor's own noise at that brightness, goes. The light stays linear: averaged in
//! any other scale, noisy darks would change colour.

use super::params::{DetailParams, Sharpen};
use super::sensor::Block;
use rayon::prelude::*;

/// The noise of balanced camera colour: the variance of a level `x` is `[0] * x + [1]`.
pub(crate) type Noise = [[f32; 2]; 3];

/// What is done to a picture's detail.
#[derive(Clone, Debug)]
pub(crate) struct Detail {
    params: DetailParams,
    defringe: f32,
    noise: Noise,
    bin: usize,
    /// How much of white noise's strength each step of a picture has, by step: brightness's,
    /// then colour's.
    steps: [[f32; STEPS]; 2],
}

/// Steps of size taken apart: from two pixels to 32.
const STEPS: usize = 5;

/// How strong unit noise is in each step: that of separate pixels, and that of the samples of a
/// filter array once they are demosaiced, which spreads a sample's noise around it. Measured,
/// brightness then colour, on flat noise through the default demosaic.
const SEPARATE: [[f32; STEPS]; 2] = [[0.89, 0.20, 0.086, 0.041, 0.020]; 2];
const BAYER: [[f32; STEPS]; 2] = [
    [0.61, 0.24, 0.115, 0.056, 0.028],
    [0.35, 0.30, 0.175, 0.085, 0.042],
];
const X_TRANS: [[f32; STEPS]; 2] = [
    [0.50, 0.25, 0.115, 0.056, 0.028],
    [0.28, 0.27, 0.200, 0.110, 0.055],
];

/// Pixels a fringe is looked for in, from an edge.
const FRINGE: usize = 6;

/// Brightness's share of each channel, and the colours it leaves.
const LUMA: [f32; 3] = [0.25, 0.5, 0.25];

fn apart([r, g, b]: [f32; 3]) -> [f32; 3] {
    [LUMA[0] * r + LUMA[1] * g + LUMA[2] * b, r - g, b - g]
}

fn together([y, r, b]: [f32; 3]) -> [f32; 3] {
    let g = y - LUMA[0] * r - LUMA[2] * b;
    [r + g, g, b + g]
}

impl Detail {
    /// `noise` is of single samples; `cfa` the filter's columns, none for full colour.
    pub fn new(
        params: &DetailParams,
        defringe: f32,
        noise: Noise,
        cfa: Option<usize>,
        bin: usize,
    ) -> Self {
        // How many of a cell's samples make up each colour.
        let shares = match cfa {
            None => [1.0; 3],
            Some(2) => [0.25, 0.5, 0.25],
            Some(_) => [2.0 / 9.0, 5.0 / 9.0, 2.0 / 9.0],
        };
        let count = |c: usize| match bin {
            1 => 1.0,
            _ => ((bin * bin) as f32 * shares[c]).max(1.0),
        };
        Self {
            params: params.clone(),
            defringe,
            noise: std::array::from_fn(|c| noise[c].map(|v| v / count(c))),
            bin,
            steps: match cfa {
                Some(2) if bin == 1 => BAYER,
                Some(_) if bin == 1 => X_TRANS,
                _ => SEPARATE,
            },
        }
    }

    /// The same picture's, doing nothing.
    pub fn none(&self) -> Self {
        let mut none = self.clone();
        let params = &mut none.params;
        (params.color_filter, params.capture.amount, none.defringe) = (false, 0.0, 0.0);
        (params.luminance_noise, params.color_noise) = (0.0, 0.0);
        none
    }

    /// The noise of a pixel, `bin` each way made one.
    pub fn noise(&self) -> Noise {
        self.noise
    }

    fn capture(&self) -> Option<Sharpen> {
        let own = self.params.capture;
        let radius = own.radius / self.bin as f32;
        // Smaller than a pixel, it is gone from a preview.
        (own.amount > 0.0 && radius >= 0.25).then_some(Sharpen { radius, ..own })
    }

    /// The steps noise is taken out of.
    fn noisy(&self) -> usize {
        // What spans 32 of the picture's own pixels spans fewer of a preview's.
        let finer = match self.params.coarse_previews {
            true => 0,
            false => (self.bin as f32).log2().round() as usize,
        };
        let steps = STEPS.saturating_sub(finer).max(1);
        self.wanted().min(steps)
    }

    fn wanted(&self) -> usize {
        match self.params {
            DetailParams { color_noise, .. } if color_noise > 0.0 => STEPS,
            DetailParams {
                luminance_noise, ..
            } if luminance_noise > 0.0 => 3,
            _ => 0,
        }
    }

    /// How far from a pixel those are that it depends on.
    pub fn reach(&self) -> usize {
        let noise = 2 * ((1 << self.noisy()) - 1);
        let filter = if self.params.color_filter && self.bin == 1 {
            2
        } else {
            0
        };
        let fringe = if self.defringe > 0.0 { FRINGE * 3 } else { 0 };
        let sharpen = self.capture().map_or(0, sharpen_reach);
        noise + filter + fringe + sharpen
    }

    /// Does it all to `block`, whose outermost [`Detail::reach`] pixels are not to be used after,
    /// but for those at the picture's own edge.
    pub fn apply(&self, block: &mut Block, spare: &mut Spare) {
        let (w, h) = (block.w, block.h);
        if w == 0 || h == 0 {
            return;
        }
        if self.params.color_filter && self.bin == 1 {
            for _ in 0..2 {
                smooth_colour(&mut block.data, w, h);
            }
        }
        if self.noisy() > 0 {
            self.quiet(&mut block.data, w, h, spare);
        }
        if self.defringe > 0.0 {
            unfringe(&mut block.data, w, h, self.defringe);
        }
        if let Some(by) = self.capture() {
            let noise = self.noise.iter().zip(LUMA);
            let noise = noise.fold([0.0; 2], |s, (n, w)| {
                [s[0] + w * w * n[0], s[1] + w * w * n[1]]
            });
            // Noise that was taken out is not there to be brought back.
            let other = self.params.denoiser.as_ref().map_or(0.0, |d| d.amount);
            let left = (1.0 - 0.8 * self.params.luminance_noise) * (1.0 - 0.8 * other);
            sharpen(&mut block.data, w, h, by, noise.map(|v| v * left * left));
        }
    }

    /// Takes the noise out.
    fn quiet(&self, data: &mut [[f32; 3]], w: usize, h: usize, spare: &mut Spare) {
        let n = &self.noise;
        // The noise of each channel's detail over the brightness there: a slope and what is left
        // in the dark.
        let of = |by: [f32; 3]| [0, 1].map(|i| (0..3).map(|c| by[c] * n[c][i]).sum::<f32>());
        let noise = [
            of(LUMA.map(|v| v * v)),
            of([1.0, 1.0, 0.0]),
            of([0.0, 1.0, 1.0]),
        ];
        let strength = [
            3.0 * self.params.luminance_noise,
            4.0 * self.params.color_noise,
            4.0 * self.params.color_noise,
        ];
        // Each row is one of brightness and one of either colour.
        let [clean, plane, coarse] = &mut spare.0;
        for room in [&mut *clean, plane, coarse] {
            room.resize(3 * w * h, 0.0);
        }
        for (out, row) in clean.chunks_exact_mut(3 * w).zip(data.chunks_exact(w)) {
            for (x, p) in row.iter().enumerate() {
                let p = apart(*p);
                (0..3).for_each(|k| out[k * w + x] = p[k]);
            }
        }
        plane.copy_from_slice(clean);
        let (mut down, mut noisy) = (vec![0.0f32; w], vec![0.0f32; w]);
        let steps = |k: usize, step: usize| self.steps[usize::from(k > 0)][step];
        for step in 0..self.noisy() {
            for (y, out) in coarse.chunks_exact_mut(3 * w).enumerate() {
                for (k, out) in out.chunks_exact_mut(w).enumerate() {
                    let row = |y: usize| &plane[(3 * y + k) * w..][..w];
                    spread(row, y, h, 1 << step, &mut down, out);
                }
                let light = &out[..w];
                for (k, coarse) in out.chunks_exact(w).enumerate() {
                    // Brightness keeps its larger steps, which no noise is seen in.
                    if k == 0 && step > 2 {
                        continue;
                    }
                    let by = strength[k] * steps(k, step);
                    let [slope, dark] = noise[k].map(|v| v * by * by);
                    let at = (3 * y + k) * w;
                    let own = plane[at..][..w].iter().zip(coarse).zip(light);
                    for (noisy, ((own, coarse), light)) in noisy.iter_mut().zip(own) {
                        let detail = own - coarse;
                        let limit = slope * light.max(0.0) + dark;
                        *noisy = detail * (limit / (detail * detail).max(1e-20)).min(1.0);
                    }
                    let clean = clean[at..][..w].iter_mut();
                    clean.zip(&noisy).for_each(|(p, noisy)| *p -= noisy);
                }
            }
            std::mem::swap(plane, coarse);
        }
        for (row, from) in data.chunks_exact_mut(w).zip(clean.chunks_exact(3 * w)) {
            for (x, p) in row.iter_mut().enumerate() {
                *p = together([0, 1, 2].map(|k| from[k * w + x]));
            }
        }
    }
}

/// Room to take noise out in, kept from one picture to the next: getting it anew takes as long as
/// using it.
#[derive(Debug, Default)]
pub(crate) struct Spare([Vec<f32>; 3]);

/// Row `y` of a plane, by its rows, blurred by the B3 spline into `out`: its taps `gap` apart,
/// held to the edges. `down` is for the row blurred down alone.
fn spread<'a>(
    plane: impl Fn(usize) -> &'a [f32],
    y: usize,
    h: usize,
    gap: usize,
    down: &mut [f32],
    out: &mut [f32],
) {
    const TAPS: [f32; 5] = [1.0 / 16.0, 0.25, 0.375, 0.25, 1.0 / 16.0];
    let w = out.len();
    let near = |i: usize, k: usize, n: usize| (i + k * gap).saturating_sub(2 * gap).min(n - 1);
    let mix = |out: &mut [f32], [a, b, c, d, e]: [&[f32]; 5]| {
        let taps = a.iter().zip(e).zip(b.iter().zip(d)).zip(c);
        for (o, (((a, e), (b, d)), c)) in out.iter_mut().zip(taps) {
            *o = TAPS[0] * (a + e) + TAPS[1] * (b + d) + TAPS[2] * c;
        }
    };
    mix(down, [0, 1, 2, 3, 4].map(|k| plane(near(y, k, h))));
    // Past the edges the row is not looked at the plain way.
    let inside = (2 * gap).min(w)..w.saturating_sub(2 * gap).max((2 * gap).min(w));
    if !inside.is_empty() {
        let at = |k: usize| &down[inside.start + k * gap - 2 * gap..][..inside.len()];
        mix(&mut out[inside.clone()], [0, 1, 2, 3, 4].map(at));
    }
    for x in (0..inside.start).chain(inside.end..w) {
        out[x] = (0..5).map(|k| TAPS[k] * down[near(x, k, w)]).sum();
    }
}

/// The colours of `data` each the middle one of the nine around it.
fn smooth_colour(data: &mut [[f32; 3]], w: usize, h: usize) {
    let own: Vec<[f32; 3]> = data.iter().map(|&p| apart(p)).collect();
    data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let mut near = [[0.0f32; 9]; 2];
            for i in 0..9 {
                let yy = (y + i / 3).saturating_sub(1).min(h - 1);
                let xx = (x + i % 3).saturating_sub(1).min(w - 1);
                let p = own[yy * w + xx];
                (near[0][i], near[1][i]) = (p[1], p[2]);
            }
            let [r, b] = near.map(|mut v| *v.select_nth_unstable_by(4, f32::total_cmp).1);
            // Green stays as it was sampled.
            let g = p[1];
            *p = [r + g, g, b + g];
        }
    });
}

/// What `pick` leaves of the brightness of the pixels up to [`FRINGE`] away, by pixel.
fn around(own: &[[f32; 3]], w: usize, h: usize, pick: impl Fn(f32, f32) -> f32 + Sync) -> Vec<f32> {
    // A row at a time, which the compiler turns into steps of many pixels.
    let both = |out: &mut [f32], near: &[f32]| {
        out.iter_mut()
            .zip(near)
            .for_each(|(o, &n)| *o = pick(*o, n));
    };
    let mut across = vec![0.0; w * h];
    let rows = across.par_chunks_mut(w).zip(own.par_chunks(w));
    rows.for_each(|(out, own)| {
        let light: Vec<f32> = own.iter().map(|p| p[0]).collect();
        out.copy_from_slice(&light);
        for off in 1..=FRINGE.min(w - 1) {
            both(out, &light[off..]);
            both(&mut out[off..], &light);
        }
    });
    let mut all = across.clone();
    all.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
        let rows = y.saturating_sub(FRINGE) * w..(y + FRINGE + 1).min(h) * w;
        across[rows].chunks(w).for_each(|near| both(out, near));
    });
    all
}

/// Gives purple and green pixels beside a bright edge the colour of their surroundings.
fn unfringe(data: &mut [[f32; 3]], w: usize, h: usize, amount: f32) {
    let own: Vec<[f32; 3]> = data.par_iter().map(|&p| apart(p)).collect();
    let (most, least) = (around(&own, w, h, f32::max), around(&own, w, h, f32::min));
    // How surely each is a fringe.
    let fringe: Vec<f32> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let [y, r, b] = own[i];
            let colour = (r.min(b)).max(-r.max(b)) / y.max(0.004);
            let edge = (most[i] - 0.15) * 4.0;
            let steep = (most[i] / least[i].max(0.002) - 2.0) / 2.0;
            let part = |v: f32| v.clamp(0.0, 1.0);
            part((colour - 0.08) * 8.0) * part(edge) * part(steep)
        })
        .collect();
    // Each one's part in the colour of its surroundings, and the weight of that.
    let parts: Vec<[f32; 3]> = own
        .par_iter()
        .zip(&fringe)
        .map(|(&[y, r, b], fringe)| {
            let (part, light) = (1.0 - fringe, y.max(0.01));
            [part * r / light, part * b / light, part]
        })
        .collect();
    data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let i = y * w + x;
            let by = fringe[i] * amount;
            if by <= 0.0 {
                continue;
            }
            let mut sums = [0.0f32; 3];
            let columns = x.saturating_sub(2 * FRINGE)..(x + 2 * FRINGE + 1).min(w);
            for yy in y.saturating_sub(2 * FRINGE)..(y + 2 * FRINGE + 1).min(h) {
                for part in &parts[yy * w..][columns.clone()] {
                    for (sum, v) in sums.iter_mut().zip(part) {
                        *sum += v;
                    }
                }
            }
            let [sum_r, sum_b, total] = sums;
            let [l, r, b] = own[i];
            let near = [sum_r, sum_b].map(|v| v / total.max(1e-3) * l);
            // Only ever less colour.
            let to = |own: f32, near: f32| if near.abs() < own.abs() { near } else { own };
            let colour = [
                l,
                r + by * (to(r, near[0]) - r),
                b + by * (to(b, near[1]) - b),
            ];
            *p = together(colour);
        }
    });
}

/// How far a blur of deviation `radius` looks.
fn blur_reach(radius: f32) -> usize {
    (radius * 3.0).ceil() as usize
}

/// `plane` blurred by a Gaussian of deviation `radius`, held to the edges.
pub(crate) fn blurred(plane: &[f32], w: usize, h: usize, radius: f32) -> Vec<f32> {
    let reach = blur_reach(radius);
    let weight = |i: usize| (-0.5 * ((i as f32 - reach as f32) / radius).powi(2)).exp();
    let mut taps: Vec<f32> = (0..=2 * reach).map(weight).collect();
    let total: f32 = taps.iter().sum();
    taps.iter_mut().for_each(|t| *t /= total);
    let near = |i: usize, k: usize, n: usize| (i + k).saturating_sub(reach).min(n - 1);
    let mut down = vec![0.0f32; w * h];
    down.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
        for (k, tap) in taps.iter().enumerate() {
            let from = &plane[near(y, k, h) * w..][..w];
            out.iter_mut().zip(from).for_each(|(o, v)| *o += tap * v);
        }
    });
    let across = |i: usize| {
        let row = &down[i / w * w..][..w];
        let taps = taps.iter().enumerate();
        taps.map(|(k, tap)| tap * row[near(i % w, k, w)]).sum()
    };
    (0..w * h).into_par_iter().map(across).collect()
}

/// How far [`sharpen`] looks.
fn sharpen_reach(by: Sharpen) -> usize {
    match by.masking > 0.0 {
        true => 2 * blur_reach(by.radius) + 1,
        false => blur_reach(by.radius),
    }
}

/// How surely each pixel of brightness `soft`, in the square root of light, is at an edge: 0 to 1.
fn edges(soft: &[f32], w: usize, h: usize, by: Sharpen) -> Vec<f32> {
    let steep = |i: usize| {
        let (x, y) = (i % w, i / w);
        let across = soft[y * w + (x + 1).min(w - 1)] - soft[y * w + x.saturating_sub(1)];
        let down = soft[(y + 1).min(h - 1) * w + x] - soft[y.saturating_sub(1) * w + x];
        across.hypot(down) / (soft[i] + 0.05)
    };
    let steep: Vec<f32> = (0..w * h).map(steep).collect();
    let near = blurred(&steep, w, h, by.radius);
    // At its fullest, what changes by a quarter from one side to the other.
    let sure = |v: &f32| super::curve::smooth(v / (0.25 * by.masking));
    near.iter().map(sure).collect()
}

/// Sharpens the brightness of `data`, in the square root of its light, all but what is as weak
/// as `noise`; colours keep their proportions.
fn sharpen(data: &mut [[f32; 3]], w: usize, h: usize, by: Sharpen, noise: [f32; 2]) {
    let root = |p: &[f32; 3]| apart(*p)[0].max(0.0).sqrt();
    let own: Vec<f32> = data.iter().map(root).collect();
    let soft = blurred(&own, w, h, by.radius);
    let edges = (by.masking > 0.0).then(|| edges(&soft, w, h, by));
    for (i, ((p, own), soft)) in data.iter_mut().zip(own).zip(soft).enumerate() {
        let detail = own - soft;
        let light = (soft * soft).max(1e-5);
        // The noise of a square root is that of its light over twice the root.
        let noise = (noise[0] * light + noise[1]) / (4.0 * light);
        let sure = detail * detail / (detail * detail + 2.0 * noise + 1e-12);
        let sure = edges.as_ref().map_or(sure, |edges| sure * edges[i]);
        let sharp = (own + by.amount * sure * detail).max(0.0);
        let times = ((sharp + 1e-4) / (own + 1e-4)).clamp(0.5, 2.0);
        *p = p.map(|v| v * times * times);
    }
}

/// Sharpens a finished picture for display: `data` is linear light of 0 to 1.
pub(crate) fn sharpen_output(data: &mut [[f32; 3]], w: usize, h: usize, by: Sharpen) {
    sharpen(data, w, h, by, [0.0, 1e-7]);
}

/// How far [`sharpen_output`] looks.
pub(crate) fn output_reach(by: Sharpen) -> usize {
    if by.amount > 0.0 {
        sharpen_reach(by)
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// [`unfringe`] said plainly, every sum in the same order.
    fn plainly(data: &[[f32; 3]], w: usize, h: usize, amount: f32) -> Vec<[f32; 3]> {
        let own: Vec<_> = data.iter().map(|&p| apart(p)).collect();
        let near = |i: usize, far: usize| {
            let (y, x) = (i / w, i % w);
            let rows = y.saturating_sub(far)..(y + far + 1).min(h);
            rows.flat_map(move |yy| {
                (x.saturating_sub(far)..(x + far + 1).min(w)).map(move |xx| yy * w + xx)
            })
        };
        let fringe = |i: usize| {
            let light = near(i, FRINGE).map(|j| own[j][0]);
            let (most, least) = (light.clone().fold(0.0, f32::max), light.fold(9.0, f32::min));
            let [y, r, b] = own[i];
            let colour = (r.min(b)).max(-r.max(b)) / y.max(0.004);
            ((colour - 0.08) * 8.0).clamp(0.0, 1.0)
                * ((most - 0.15) * 4.0).clamp(0.0, 1.0)
                * ((most / least.max(0.002) - 2.0) / 2.0).clamp(0.0, 1.0)
        };
        let fringe: Vec<f32> = (0..w * h).map(fringe).collect();
        let pixel = |i: usize| {
            let by = fringe[i] * amount;
            if by <= 0.0 {
                return data[i];
            }
            let mut sums = [0.0f32; 3];
            for j in near(i, 2 * FRINGE) {
                let (part, light) = (1.0 - fringe[j], own[j][0].max(0.01));
                sums[0] += part * own[j][1] / light;
                sums[1] += part * own[j][2] / light;
                sums[2] += part;
            }
            let [l, r, b] = own[i];
            let to = |own: f32, sum: f32| {
                let near = sum / sums[2].max(1e-3) * l;
                own + by * (if near.abs() < own.abs() { near } else { own } - own)
            };
            together([l, to(r, sums[0]), to(b, sums[1])])
        };
        (0..w * h).map(pixel).collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]
        #[test]
        fn fringes_are_taken_out_as_said_plainly(
            (w, h, data) in (1usize..40, 1usize..40).prop_flat_map(|(w, h)| {
                // Darks, lights and purple, so that many pixels are fringes.
                let pixel = prop_oneof![
                    Just([0.02f32; 3]),
                    Just([0.9f32; 3]),
                    [0.1f32..0.6, 0.0f32..0.3, 0.1f32..0.6],
                ];
                (Just(w), Just(h), prop::collection::vec(pixel, w * h))
            }),
            amount in 0.1f32..=1.0,
        ) {
            let mut got = data.clone();
            unfringe(&mut got, w, h, amount);
            let want = plainly(&data, w, h, amount);
            prop_assert_eq!(got, want);
        }
    }
}
