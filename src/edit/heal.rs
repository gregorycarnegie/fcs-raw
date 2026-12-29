//! Spots taken out, dust on the sensor most of all, with a part of the picture from elsewhere.
//! Places are fractions of the upright frame, as a mask's are, and each spot's pixels are looked up
//! on the sensor at their own places: a spot is the same at any size, under any crop and in tiles.

use super::curve::smooth;
use super::{Block, Editor, Plan, Progress, Sampler, Sensor};
use crate::{Raw, Result};
use serde::{Deserialize, Serialize};
use std::borrow::Borrow;

/// A round spot shown as another part of the picture is. All of them take from the picture as it
/// was without any, and where two overlap the later one is seen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct Spot {
    /// Its middle, as fractions of the upright frame.
    pub at: super::Place,
    /// The middle of the part to show there.
    pub from: super::Place,
    /// Its radius as a fraction of the upright frame's longer side: up to a half.
    pub radius: f32,
    /// How much of the radius it fades over: 0 to 1.
    pub feather: f32,
    /// Whether to fit the part's light and colour to what is around the spot, so that no edge
    /// shows; or else to copy it as it is.
    pub blend: bool,
}

impl Default for Spot {
    fn default() -> Self {
        Self {
            at: [0.5; 2],
            from: [0.5; 2],
            radius: 0.01,
            feather: 0.3,
            blend: true,
        }
    }
}

/// Places around a spot where its light is compared, and how far out they are, in radii.
const AROUND: usize = 32;
const RING: f64 = 1.15;
/// What is added to light before its logarithm: noise around black says nothing of its ratio.
const FLOOR: f32 = 0.002;

impl<R: Borrow<Raw>> Editor<R> {
    /// Puts `plan`'s spots into `block`, the rendered picture's pixels before any.
    pub(super) fn heal(&self, plan: &Plan, block: &mut Block, progress: &Progress) -> Result<()> {
        let frame = &plan.frame;
        let size = frame.upright;
        let longer = size[0].max(size[1]);
        for spot in &plan.params.spots {
            progress.check()?;
            let radius = f64::from(spot.radius) * longer;
            let middle = [0, 1].map(|k| f64::from(spot.at[k]) * size[k]);
            // By whole pixels of the sensor's, which resamples it no more than the rest.
            let away = [0, 1].map(|k| (f64::from(spot.from[k]) * size[k] - middle[k]).round());
            let around = |out: f64| {
                (0..AROUND).map(move |i| {
                    let (sin, cos) = (i as f64 / AROUND as f64 * std::f64::consts::TAU).sin_cos();
                    [
                        middle[0] + cos * out * radius,
                        middle[1] + sin * out * radius,
                    ]
                })
            };
            // Its box in the rendered picture. The ring's corners are a little inside the circle.
            let mut ends = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
            for p in around(1.01) {
                let at = frame.rendered(p);
                for k in 0..2 {
                    ends[k] = [ends[k][0].min(at[k]), ends[k][1].max(at[k])];
                }
            }
            let held = |[from, to]: [f64; 2], start: usize, n: usize| {
                let from = (from.floor() - 1.0).max(start as f64) as usize;
                from..((to.ceil() + 1.0).max(0.0) as usize).min(start + n)
            };
            let (xs, ys) = (
                held(ends[0], block.x, block.w),
                held(ends[1], block.y, block.h),
            );
            // A frame that turns the spot away gives numbers that are none, and an empty box.
            if xs.is_empty() || ys.is_empty() {
                continue;
            }
            // The sensor's pixels about a place, by where the ring around it comes from.
            let camera = |away: [f64; 2]| -> Result<Sampler> {
                let edge = around(RING + 0.3).map(|p| [p[0] + away[0], p[1] + away[1]]);
                let whole = Sensor::size(self.raw(), plan.bin);
                let from = self.camera(plan, plan.reached(edge, whole), progress, 0.0)?;
                Ok(Sampler::new(plan, whole, from))
            };
            let theirs = camera(away)?;
            let inside = |p: [f64; 2]| (0..2).all(|k| (0.0..=size[k]).contains(&p[k]));
            let shifted = |p: [f64; 2]| [p[0] + away[0], p[1] + away[1]];
            let mut fit = Vec::new();
            if spot.blend {
                let ours = camera([0.0; 2])?;
                let mean = |of: &Sampler, p: [f64; 2]| {
                    let mut sum = [0.0f32; 3];
                    for i in 0..25 {
                        let by = [i % 5, i / 5].map(|v| (f64::from(v) - 2.0) * 0.06 * radius);
                        let v = of.at(plan, [p[0] + by[0], p[1] + by[1]]);
                        (0..3).for_each(|c| sum[c] += v[c].max(0.0) / 25.0);
                    }
                    sum
                };
                for (i, p) in around(RING).enumerate() {
                    if inside(p) && inside(shifted(p)) {
                        let (a, b) = (mean(&ours, p), mean(&theirs, shifted(p)));
                        let by = [0, 1, 2].map(|c| ((a[c] + FLOOR) / (b[c] + FLOOR)).ln());
                        let turn = i as f64 / AROUND as f64 * std::f64::consts::TAU;
                        fit.push((turn.cos(), turn.sin(), by));
                    }
                }
            }
            let places = theirs.places;
            let within = |k: usize| (k as f64 + 0.5) / places as f64;
            for y in ys {
                for x in xs.clone() {
                    let upright = |i: usize, j: usize| {
                        let p = frame.upright(x as f64 + within(i), y as f64 + within(j));
                        [p[0] * size[0], p[1] * size[1]]
                    };
                    let p = frame.upright(x as f64 + 0.5, y as f64 + 0.5);
                    let d = [0, 1].map(|k| (p[k] * size[k] - middle[k]) / radius);
                    let out = d[0].hypot(d[1]);
                    let away = shifted([0, 1].map(|k| p[k] * size[k]));
                    // Off the picture there is nothing to show.
                    if out.is_nan() || out >= 1.0 || !inside(away) {
                        continue;
                    }
                    let mut sum = [0.0f32; 3];
                    for (i, j) in (0..places).flat_map(|j| (0..places).map(move |i| (i, j))) {
                        let v = theirs.at(plan, shifted(upright(i, j)));
                        (0..3).for_each(|c| sum[c] += v[c]);
                    }
                    let mut shown = sum.map(|v| v / (places * places) as f32);
                    if !fit.is_empty() {
                        // Poisson's integral over a disc: the smoothest change that is, all
                        // around, the one the ring asks for.
                        let (dx, dy) = (d[0] / RING, d[1] / RING);
                        let (mut by, mut all) = ([0.0f64; 3], 0.0);
                        for (cos, sin, change) in &fit {
                            let weight = 1.0 / ((dx - cos).powi(2) + (dy - sin).powi(2));
                            all += weight;
                            (0..3).for_each(|c| by[c] += weight * f64::from(change[c]));
                        }
                        shown = [0, 1, 2].map(|c| {
                            (shown[c].max(0.0) + FLOOR) * (by[c] / all).exp() as f32 - FLOOR
                        });
                    }
                    let feather = spot.feather.max(1e-6);
                    let part = smooth((1.0 - out as f32) / feather);
                    let own = &mut block.data[(y - block.y) * block.w + x - block.x];
                    (0..3).for_each(|c| own[c] += (shown[c] - own[c]) * part);
                }
            }
        }
        Ok(())
    }
}
