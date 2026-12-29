//! Rec. ITU-R BT.2100's two transfer curves, for light where 1 is [`WHITE`].

use super::color::held;

/// What paper white is shown at, in cd/m²: BT.2408's reference white.
pub(crate) const WHITE: f32 = 203.0;
/// The brightest that PQ counts, in cd/m².
pub(crate) const PQ_PEAK: f32 = 10_000.0;
/// The brightest that HLG shows on the display it is defined on, in cd/m².
pub(crate) const HLG_PEAK: f32 = 1000.0;

const M1: f64 = 2610.0 / 16384.0;
const M2: f64 = 2523.0 / 4096.0 * 128.0;
const C1: f64 = 3424.0 / 4096.0;
const C2: f64 = 2413.0 / 4096.0 * 32.0;
const C3: f64 = 2392.0 / 4096.0 * 32.0;

/// Light as PQ (SMPTE ST 2084) counts it, 0 to 1. NaN is 0. In `f64`, as its powers take four
/// digits of an `f32`.
pub(crate) fn pq(light: f32) -> f32 {
    let y = f64::from(held(light * (WHITE / PQ_PEAK), 0.0, 1.0)).powf(M1);
    ((C1 + C2 * y) / (1.0 + C3 * y)).powf(M2) as f32
}

/// [`pq`] undone.
#[cfg(any(test, feature = "export"))]
pub(crate) fn from_pq(v: f32) -> f32 {
    let v = f64::from(v).powf(1.0 / M2);
    let y = ((v - C1).max(0.0) / (C2 - C3 * v)).powf(1.0 / M1);
    y as f32 * (PQ_PEAK / WHITE)
}

/// HLG's own display brightens a scene by this power of its luminance.
const GAMMA: f32 = 1.2;
const A: f32 = 0.178_832_77;
const B: f32 = 1.0 - 4.0 * A;
const C: f32 = 0.559_910_7;

/// The luminance of BT.2020's colours.
fn luminance(p: [f32; 3]) -> f32 {
    0.2627 * p[0] + 0.6780 * p[1] + 0.0593 * p[2]
}

/// The colour HLG has to say, 0 to 1, for its display to show `light`. Of a colour brighter or
/// stronger than that display's, the parts end at 1. NaN is 0.
pub(crate) fn hlg(light: [f32; 3]) -> [f32; 3] {
    let shown = light.map(|v| held(v * (WHITE / HLG_PEAK), 0.0, 1.0));
    let y = luminance(shown);
    if y <= 0.0 {
        return [0.0; 3];
    }
    let scale = y.powf(1.0 / GAMMA - 1.0);
    shown.map(|v| match (v * scale).min(1.0) {
        e if e <= 1.0 / 12.0 => (3.0 * e).sqrt(),
        e => (A * (12.0 * e - B).ln() + C).min(1.0),
    })
}

/// [`hlg`] undone.
#[cfg(any(test, feature = "export"))]
pub(crate) fn from_hlg(v: [f32; 3]) -> [f32; 3] {
    let scene = v.map(|v| match v <= 0.5 {
        true => v * v / 3.0,
        false => (((v - C) / A).exp() + B) / 12.0,
    });
    let y = luminance(scene);
    if y <= 0.0 {
        return [0.0; 3];
    }
    let scale = y.powf(GAMMA - 1.0) * (HLG_PEAK / WHITE);
    scene.map(|v| v * scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use proptest::prelude::*;

    /// BT.2408's table of levels: 203 cd/m² is 58 % of PQ and 75 % of HLG; ST 2084's 100 and 1000.
    #[gtest]
    fn levels_are_the_published_ones() {
        expect_that!(pq(1.0), near(0.5807, 1e-4));
        expect_that!(pq(100.0 / WHITE), near(0.5081, 1e-4));
        expect_that!(pq(1000.0 / WHITE), near(0.7518, 1e-4));
        expect_that!(pq(PQ_PEAK / WHITE), eq(1.0));
        expect_that!(hlg([1.0; 3]), each(near(0.75, 1e-3)));
        expect_that!(hlg([HLG_PEAK / WHITE; 3]), each(near(1.0, 1e-4)));
        for v in [f32::NAN, -1.0, 0.0] {
            expect_that!(pq(v), near(0.0, 1e-6));
            expect_that!(hlg([v; 3]), eq([0.0; 3]));
        }
        for v in [1e9, f32::INFINITY] {
            expect_that!(pq(v), eq(1.0));
            expect_that!(hlg([v; 3]), each(near(1.0, 1e-4)));
        }
    }

    proptest! {
        #[test]
        fn both_go_there_and_back(p in prop::array::uniform3(0.001f32..1.5)) {
            for (got, want) in from_hlg(hlg(p)).into_iter().chain(p.map(|v| from_pq(pq(v)))).zip(p.into_iter().chain(p)) {
                prop_assert!((got - want).abs() < 2e-3 * want.max(0.05), "{got} for {want}");
            }
        }
    }
}
