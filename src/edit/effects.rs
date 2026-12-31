//! What is laid over a finished composition: a vignette and film grain. Both are placed in the crop, by
//! fractions of its longer side, so that they are the same at any size and in tiles.

use super::curve::smooth;
use super::tone::lit;
use crate::develop::color::{srgb_decode, srgb_encode};
use serde::{Deserialize, Serialize};

/// A vignette and film grain, both about the crop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct EffectParams {
    /// Darker or brighter towards the crop's corners. For what the lens darkened, see
    /// [`OpticsParams::corners`](super::OpticsParams::corners).
    pub vignette: Vignette,
    /// Grain like film's.
    pub grain: Grain,
}

/// Light taken from the crop's corners or added to them, before the display mapping.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct Vignette {
    /// How much: 2 EV darker at -1, brighter at 1.
    pub amount: f32,
    /// How far out it is half of that, of the way from the middle to the corners: 0 to 1.
    pub midpoint: f32,
    /// Its shape: an ellipse as the crop is at 0, a circle at 1, towards a rectangle at -1.
    pub roundness: f32,
    /// How gradual it is: 0 to 1.
    pub feather: f32,
    /// How much of their light the brightest parts keep: 0 to 1.
    pub highlights: f32,
}

impl Default for Vignette {
    fn default() -> Self {
        Self {
            amount: 0.0,
            midpoint: 0.6,
            roundness: 0.0,
            feather: 0.6,
            highlights: 0.0,
        }
    }
}

/// Grain, the same every time the same picture is rendered.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct Grain {
    /// How strong: 0 to 1.
    pub amount: f32,
    /// How coarse: from a 4000th of the crop's longer side at 0 to a 400th at 1. Finer than a pixel,
    /// it fades as a scan of it would.
    pub size: f32,
    /// How uneven: 0 to 1 adds clumps to it.
    pub roughness: f32,
}

impl Default for Grain {
    fn default() -> Self {
        Self {
            amount: 0.0,
            size: 0.25,
            roughness: 0.5,
        }
    }
}

/// [`EffectParams`] made ready for a crop of some size.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Effects {
    params: EffectParams,
    /// The crop's width and height as fractions of its longer side, and a pixel's.
    sides: [f32; 2],
    pixel: f32,
}

impl Effects {
    pub fn new(params: &EffectParams, (w, h): (usize, usize)) -> Self {
        let longer = w.max(h).max(1) as f32;
        Self {
            params: *params,
            sides: [w as f32 / longer, h as f32 / longer],
            pixel: 1.0 / longer,
        }
    }

    pub fn has_vignette(&self) -> bool {
        self.params.vignette.amount != 0.0
    }

    pub fn has_grain(&self) -> bool {
        self.params.grain.amount > 0.0
    }

    /// The EV to raise what is at `at`, in fractions of the crop, by; `light` is the display's, about.
    pub fn vignette(&self, at: [f32; 2], light: f32) -> f32 {
        let v = &self.params.vignette;
        // From the middle: 1 at the sides, and at the corners' distance once it is scaled.
        let [x, y] = [0, 1].map(|k| (at[k] * 2.0 - 1.0).abs());
        let round = v.roundness.max(0.0);
        let [w, h] = self.sides.map(|s| 1.0 + (s - 1.0) * round);
        let power = 2.0 + 6.0 * (-v.roundness).max(0.0);
        let norm = |x: f32, y: f32| (x.powf(power) + y.powf(power)).powf(1.0 / power);
        let out = norm(x * w, y * h) / norm(w, h);
        let half = (0.05 + 0.5 * v.feather).min(1.0);
        let part = smooth((out - v.midpoint) / (2.0 * half) + 0.5);
        let kept = v.highlights * smooth((srgb_encode(light.clamp(0.0, 1.0)) - 0.5) / 0.5);
        2.0 * v.amount * part * (1.0 - kept)
    }

    /// The display's light `c` with grain, at `at`.
    pub fn grain(&self, at: [f32; 2], c: [f32; 3]) -> [f32; 3] {
        let g = &self.params.grain;
        let own = srgb_encode(lit(c).clamp(0.0, 1.0));
        let cell = 10f32.powf(g.size) / 4000.0;
        let place = [0, 1].map(|k| at[k] * self.sides[k] / cell);
        // The mean of the grains in a pixel is as much less as there are more of them.
        let seen = |scale: f32| (cell * scale / self.pixel).min(1.0);
        let fine = noise(place, 1) * seen(1.0);
        let clumps = noise(place.map(|v| v / 3.0), 2) * seen(3.0);
        let grain = fine + g.roughness * clumps;
        // Black and white have none.
        let to = own + 0.12 * g.amount * grain * 4.0 * own * (1.0 - own);
        let by = srgb_decode(to.max(0.0)) / srgb_decode(own).max(1e-9);
        match own > 0.0 {
            true => c.map(|v| v * by),
            false => c,
        }
    }
}

/// Noise between about -1 and 1 that changes smoothly over a step of 1.
fn noise([x, y]: [f32; 2], layer: u32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let at = |i: u32, j: u32| {
        // P. Jarzynski and M. Olano's pcg2d (2020), with the layer mixed in.
        let step = |v: u32| v.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let mut a = step((x0 as i32 as u32).wrapping_add(i).wrapping_add(layer << 20));
        let mut b = step((y0 as i32 as u32).wrapping_add(j));
        a = a.wrapping_add(b.wrapping_mul(1_664_525));
        b = b.wrapping_add(a.wrapping_mul(1_664_525));
        a ^= a >> 16;
        b ^= b >> 16;
        a = a.wrapping_add(b.wrapping_mul(1_664_525));
        a ^= a >> 16;
        // As many bits as an `f32` holds.
        (a >> 8) as f32 / 8_388_608.0 - 1.0
    };
    let (fx, fy) = (smooth(x - x0), smooth(y - y0));
    let row = |j: u32| at(0, j) + (at(1, j) - at(0, j)) * fx;
    row(0) + (row(1) - row(0)) * fy
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    fn vignette(change: impl Fn(&mut Vignette)) -> Effects {
        let mut params = EffectParams::default();
        params.vignette.amount = -1.0;
        change(&mut params.vignette);
        Effects::new(&params, (300, 200))
    }

    #[gtest]
    fn a_vignette_is_full_at_the_corners_and_none_in_the_middle() {
        let v = vignette(|_| ());
        expect_that!(v.vignette([0.5, 0.5], 0.2), eq(0.0));
        for corner in [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]] {
            expect_that!(v.vignette(corner, 0.2), near(-2.0, 0.25));
        }
        // An ellipse as the crop is; a circle reaches the nearer sides less.
        expect_that!(
            v.vignette([1.0, 0.5], 0.2),
            near(v.vignette([0.5, 1.0], 0.2), 1e-6)
        );
        let round = vignette(|v| v.roundness = 1.0);
        expect_that!(
            round.vignette([1.0, 0.5], 0.2),
            lt(round.vignette([0.5, 1.0], 0.2) - 0.1)
        );
        let mut last = 0.0;
        for i in 0..100 {
            let next = v.vignette([0.5 + i as f32 / 200.0; 2], 0.2);
            expect_that!(next, all![le(last + 1e-6), gt(last - 0.1)]);
            last = next;
        }
        let kept = vignette(|v| v.highlights = 1.0);
        expect_that!(kept.vignette([0.0, 0.0], 1.0), near(0.0, 1e-6));
        expect_that!(kept.vignette([0.0, 0.0], 0.05), lt(-1.0));
    }

    /// It is half of itself at the midpoint, a circle's edge is as far in pixels each way, and a
    /// rectangle comes nearer to the sides' middles than an ellipse.
    #[gtest]
    fn a_vignettes_place_and_shape_are_as_told() {
        for midpoint in [0.3, 0.6, 0.8] {
            let v = vignette(|v| v.midpoint = midpoint);
            let there = v.vignette([0.5 + midpoint / 2.0; 2], 0.2);
            expect_that!(there, near(-1.0, 1e-4), "{midpoint}");
        }
        // 100 pixels to the right, and 100 down, of 300 x 200.
        let round = vignette(|v| v.roundness = 1.0);
        let right = round.vignette([0.5 + 100.0 / 300.0, 0.5], 0.2);
        expect_that!(round.vignette([0.5, 1.0], 0.2), near(right, 1e-4));
        let square = vignette(|v| v.roundness = -1.0).vignette([1.0, 0.5], 0.2);
        let own = vignette(|_| ()).vignette([1.0, 0.5], 0.2);
        expect_that!(square, lt(own - 0.2));
    }

    fn grainy(size: usize, change: impl Fn(&mut Grain)) -> Vec<f32> {
        let mut params = EffectParams::default();
        params.grain.amount = 1.0;
        change(&mut params.grain);
        let effects = Effects::new(&params, (size, size));
        let at = |i: usize| (i as f32 + 0.5) / size as f32;
        (0..size * size)
            .map(|i| effects.grain([at(i % size), at(i / size)], [0.2; 3])[1])
            .collect()
    }

    fn spread(v: &[f32]) -> f32 {
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        (v.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
    }

    /// Of a picture twice as large, four pixels together are as one of the small one.
    #[gtest]
    fn grain_is_the_same_at_any_size() {
        let coarse = |g: &mut Grain| (g.size, g.roughness) = (1.0, 0.0);
        let (large, small) = (grainy(3200, coarse), grainy(1600, coarse));
        let four = |i: usize| {
            let (x, y) = (i % 1600 * 2, i / 1600 * 2);
            let at = |x: usize, y: usize| large[y * 3200 + x];
            (at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1)) / 4.0
        };
        let off: Vec<f32> = (0..small.len()).map(|i| four(i) - small[i]).collect();
        expect_that!(spread(&off), lt(0.1 * spread(&small)));
        // As bright on the whole, and less seen where it is finer than the pixels.
        let mean = small.iter().sum::<f32>() / small.len() as f32;
        expect_that!(mean, near(0.2, 0.004));
        let fine = |g: &mut Grain| (g.size, g.roughness) = (0.0, 0.0);
        expect_that!(
            spread(&grainy(400, fine)),
            lt(0.2 * spread(&grainy(4000, fine)))
        );
        expect_that!(grainy(64, coarse), eq(&grainy(64, coarse)));
        // Once it is as coarse as the pixels it is seen in full, here at 2.5 and 4 of them.
        let full = spread(&grainy(1600, coarse));
        expect_that!(spread(&grainy(1000, coarse)), near(full, 0.05 * full));
    }

    #[gtest]
    fn black_and_white_have_no_grain() {
        let mut params = EffectParams::default();
        params.grain.amount = 1.0;
        let effects = Effects::new(&params, (4000, 3000));
        for i in 0..50 {
            let at = [i as f32 / 50.0, 0.3];
            expect_that!(effects.grain(at, [0.0; 3]), eq([0.0; 3]));
            expect_that!(effects.grain(at, [1.0; 3]), each(near(1.0, 1e-5)));
        }
    }
}
