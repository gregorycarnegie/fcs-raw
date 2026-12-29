//! Tone curves through points, and those the display mapping is made of.

use super::params::ParametricCurve;
use crate::develop::color::held;
use serde::{Deserialize, Serialize};

/// A curve through points of input and output in 0..1, rising between them without bumps
/// (monotone cubics, after Fritsch and Carlson, 1980), level before the first and past the
/// last. None is no change.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Curve(pub Vec<[f32; 2]>);

/// Steps of a [`Table`].
pub(super) const STEPS: usize = 1024;

/// A function of 0..1 looked up between even steps.
#[derive(Clone, Debug)]
pub(crate) struct Table(pub(super) Vec<f32>);

impl Table {
    pub(crate) fn of(f: impl Fn(f32) -> f32) -> Self {
        Self((0..=STEPS).map(|i| f(i as f32 / STEPS as f32)).collect())
    }

    /// The function at `x`, held to 0..1; NaN is 0.
    pub(crate) fn at(&self, x: f32) -> f32 {
        let x = held(x, 0.0, 1.0) * STEPS as f32;
        let i = (x as usize).min(STEPS - 1);
        self.0[i] + (self.0[i + 1] - self.0[i]) * (x - i as f32)
    }
}

impl Curve {
    /// Whether it is no change.
    pub fn is_neutral(&self) -> bool {
        self.0.iter().all(|p| p[0] == p[1])
            && (self.0.is_empty() || {
                let ends = (self.0[0][0], self.0[self.0.len() - 1][0]);
                ends == (0.0, 1.0)
            })
    }

    /// Whether its points are in 0..1 and each to the right of the last: none, or two to 64.
    pub(crate) fn is_usable(&self) -> bool {
        let inside = |p: &[f32; 2]| p.iter().all(|v| (0.0..=1.0).contains(v));
        let count = self.0.len();
        (count == 0 || (2..=64).contains(&count))
            && self.0.iter().all(inside)
            && self.0.windows(2).all(|w| w[1][0] - w[0][0] > 1e-4)
    }

    /// The curve at `x`.
    fn at(&self, x: f32) -> f32 {
        let p = &self.0;
        let [Some(first), Some(last)] = [p.first(), p.last()] else {
            return x;
        };
        if x <= first[0] {
            return first[1];
        }
        if x >= last[0] {
            return last[1];
        }
        let i = p.partition_point(|p| p[0] <= x) - 1;
        let slope = |i: usize| (p[i + 1][1] - p[i][1]) / (p[i + 1][0] - p[i][0]);
        // The harmonic mean of the slopes either side, by their spans; none at a turn.
        let tangent = |i: usize| {
            if i == 0 {
                return slope(0);
            }
            if i == p.len() - 1 {
                return slope(i - 1);
            }
            let (a, b) = (slope(i - 1), slope(i));
            if a * b <= 0.0 {
                return 0.0;
            }
            let (ha, hb) = (p[i][0] - p[i - 1][0], p[i + 1][0] - p[i][0]);
            3.0 * (ha + hb) / ((2.0 * hb + ha) / a + (hb + 2.0 * ha) / b)
        };
        let h = p[i + 1][0] - p[i][0];
        let t = (x - p[i][0]) / h;
        let (t2, t3) = (t * t, t * t * t);
        (2.0 * t3 - 3.0 * t2 + 1.0) * p[i][1]
            + (t3 - 2.0 * t2 + t) * h * tangent(i)
            + (3.0 * t2 - 2.0 * t3) * p[i + 1][1]
            + (t3 - t2) * h * tangent(i + 1)
    }

    /// Ready to look up, unless it is no change.
    pub(crate) fn table(&self) -> Option<Table> {
        (!self.is_neutral()).then(|| Table::of(|x| self.at(x).clamp(0.0, 1.0)))
    }
}

/// `t` in 0..1 eased at both ends, held to them.
pub(crate) fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl ParametricCurve {
    /// Ready to look up, unless it is no change.
    pub(crate) fn table(&self) -> Option<Table> {
        let by = [self.shadows, self.darks, self.lights, self.highlights];
        if by == [0.0; 4] {
            return None;
        }
        // Even hills a quarter apart: steepest where two meet, by 0.08 / 0.25 * 1.5 each way,
        // which leaves the sum rising whatever the four are.
        let raised = move |x: f32| {
            let hill = |i: usize| {
                let from = (i as f32 + 0.5) / 4.0;
                let hill = smooth(1.0 - (x - from).abs() * 4.0);
                // Nothing moves black and white.
                by[i] * 0.08 * hill * smooth(x * 8.0) * smooth((1.0 - x) * 8.0)
            };
            x + (0..4).map(hill).sum::<f32>()
        };
        let mut table = Table::of(raised);
        for i in 1..table.0.len() {
            table.0[i] = table.0[i].max(table.0[i - 1]);
        }
        Some(table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use proptest::prelude::*;

    #[gtest]
    fn a_curve_goes_through_its_points_and_no_change_is_none() {
        let curve = Curve(vec![[0.0, 0.1], [0.25, 0.2], [0.5, 0.7], [1.0, 0.9]]);
        for [x, y] in &curve.0 {
            expect_that!(curve.at(*x), near(*y, 1e-6));
        }
        expect_true!(Curve::default().table().is_none());
        expect_true!(Curve(vec![[0.0, 0.0], [1.0, 1.0]]).is_neutral());
        // One that starts late lifts what is before it.
        expect_false!(Curve(vec![[0.2, 0.2], [1.0, 1.0]]).is_neutral());
        expect_true!(ParametricCurve::default().table().is_none());
    }

    proptest! {
        /// A smooth gradient stays one: rising points give a curve that never falls back.
        #[test]
        fn rising_points_give_a_rising_curve(ys in proptest::collection::vec(0f32..1.0, 2..8)) {
            let mut ys = ys;
            ys.sort_by(f32::total_cmp);
            let n = ys.len();
            let curve = Curve((0..n).map(|i| [i as f32 / (n - 1) as f32, ys[i]]).collect());
            let table = Table::of(|x| curve.at(x));
            prop_assert!(table.0.windows(2).all(|w| w[1] >= w[0] - 1e-5));
        }

        #[test]
        fn a_parametric_curve_rises(by in proptest::array::uniform4(-1f32..=1.0)) {
            let [shadows, darks, lights, highlights] = by;
            let p = ParametricCurve { shadows, darks, lights, highlights };
            if let Some(table) = p.table() {
                prop_assert_eq!((table.at(0.0), table.at(1.0)), (0.0, 1.0));
                prop_assert!(table.0.windows(2).all(|w| w[1] >= w[0]));
            }
        }
    }
}
