//! Colour by hue, saturation and tone, in Oklab (B. Ottosson, 2020), where turning a hue
//! leaves its lightness alone.

use super::curve::smooth;
use super::params::{Calibration, ColorParams, Grading, Primary, Tint};
use crate::develop::color::{self, Matrix};

const TO_LMS: Matrix = [
    [0.412_221_46, 0.536_332_55, 0.051_445_995],
    [0.211_903_5, 0.680_699_5, 0.107_396_96],
    [0.088_302_46, 0.281_718_85, 0.629_978_7],
];
const TO_LAB: Matrix = [
    [0.210_454_26, 0.793_617_8, -0.004_072_047],
    [1.977_998_5, -2.428_592_2, 0.450_593_7],
    [0.025_904_037, 0.782_771_77, -0.808_675_77],
];
const FROM_LAB: Matrix = [
    [1.0, 0.396_337_78, 0.215_803_76],
    [1.0, -0.105_561_346, -0.063_854_17],
    [1.0, -0.089_484_18, -1.291_485_5],
];
const FROM_LMS: Matrix = [
    [4.076_741_7, -3.307_711_6, 0.230_969_94],
    [-1.268_438, 2.609_757_4, -0.341_319_4],
    [-0.004_196_086_3, -0.703_418_6, 1.707_614_7],
];

/// Linear sRGB as lightness, green to red, and blue to yellow.
pub(crate) fn lab(rgb: [f32; 3]) -> [f32; 3] {
    color::apply(&TO_LAB, color::apply(&TO_LMS, rgb).map(f32::cbrt))
}

/// [`lab`] undone.
pub(crate) fn rgb(lab: [f32; 3]) -> [f32; 3] {
    color::apply(&FROM_LMS, color::apply(&FROM_LAB, lab).map(|v| v * v * v))
}

/// The hue of a colour of [`lab`], in degrees from 0 to 360, and its chroma.
pub(crate) fn hue([_, a, b]: [f32; 3]) -> (f32, f32) {
    (b.atan2(a).to_degrees().rem_euclid(360.0), a.hypot(b))
}

/// The hues of [`ColorParams::mixer`], in degrees.
const HUES: [f32; 8] = [29.0, 58.0, 105.0, 142.0, 195.0, 258.0, 300.0, 340.0];

/// [`ColorParams`] made ready.
#[derive(Clone, Debug)]
pub(crate) struct Mixer {
    params: ColorParams,
    mixes: bool,
    grades: bool,
}

/// How much `mixer` has of a colour of `turn` degrees: between two of the hues, more of the nearer.
#[inline]
fn between<const N: usize>(turn: f32, mixer: impl Fn(usize) -> [f32; N]) -> [f32; N] {
    let k = HUES.iter().rposition(|&h| h <= turn).unwrap_or(7);
    let next = (k + 1) % 8;
    let span = (HUES[next] - HUES[k]).rem_euclid(360.0);
    let part = smooth((turn - HUES[k]).rem_euclid(360.0) / span);
    let (one, two) = (mixer(k), mixer(next));
    std::array::from_fn(|i| one[i] + (two[i] - one[i]) * part)
}

/// [`Calibration`] made ready, on linear ProPhoto.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Primaries {
    to: Option<Matrix>,
    shadow_tint: f32,
}

impl Primaries {
    /// `None` if nothing is changed.
    pub fn new(p: &Calibration) -> Option<Self> {
        if *p == Calibration::default() {
            return None;
        }
        // CIE 1976's u'v', where equal steps look about equal.
        let uv = |[x, y]: [f32; 2]| {
            let by = -2.0 * x + 12.0 * y + 3.0;
            [4.0 * x / by, 9.0 * y / by]
        };
        let white = uv(color::D65_XY);
        let moved = |xy: [f32; 2], by: &Primary| {
            let [u, v] = uv(xy);
            let (du, dv) = (u - white[0], v - white[1]);
            let (sin, cos) = (25.0 * by.hue).to_radians().sin_cos();
            let far = 1.0 + 0.5 * by.saturation;
            let u = white[0] + far * (du * cos - dv * sin);
            let v = white[1] + far * (dv * cos + du * sin);
            let by = 6.0 * u - 16.0 * v + 12.0;
            [9.0 * u / by, 4.0 * v / by]
        };
        let [r, g, b] = color::SRGB;
        let own = [moved(r, &p.red), moved(g, &p.green), moved(b, &p.blue)];
        let same = [p.red, p.green, p.blue] == [Primary::default(); 3];
        let to = color::inverse(&color::rgb_from_srgb(own, color::D65)).filter(|_| !same);
        let prophoto = color::prophoto_from_srgb();
        let back = color::inverse(&prophoto).unwrap_or(color::IDENTITY);
        Some(Self {
            to: to.map(|to| color::mul(&prophoto, &color::mul(&to, &back))),
            shadow_tint: p.shadow_tint,
        })
    }

    pub fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        let [r, g, b] = self.to.as_ref().map_or(c, |to| color::apply(to, c));
        if self.shadow_tint == 0.0 {
            return [r, g, b];
        }
        let light = color::srgb_encode(super::tone::lit([r, g, b]).clamp(0.0, 1.0));
        let by = 0.4 * self.shadow_tint * (1.0 - smooth(light / 0.6));
        let (up, down) = ((by / 3.0).exp2(), (-2.0 * by / 3.0).exp2());
        [r * up, g * down, b * up]
    }
}

impl Mixer {
    pub fn new(params: &ColorParams) -> Self {
        Self {
            params: params.clone(),
            mixes: params.mixer != <[_; 8]>::default(),
            grades: params.grading != Grading::default(),
        }
    }

    pub fn is_neutral(&self) -> bool {
        !self.mixes
            && !self.grades
            && self.params.saturation == 0.0
            && self.params.vibrance == 0.0
            && self.params.black_and_white.is_none()
    }

    /// Its numbers by name, for [`super::stage`].
    pub fn numbers(&self, mut put: impl FnMut(&str, &[f32])) {
        let (p, g) = (&self.params, &self.params.grading);
        put("MIXES", &[f32::from(u8::from(self.mixes))]);
        put("GRADES", &[f32::from(u8::from(self.grades))]);
        put("SATURATION", &[p.saturation]);
        put("VIBRANCE", &[p.vibrance]);
        let mixer = p
            .mixer
            .each_ref()
            .map(|m| [m.hue, m.saturation, m.luminance]);
        put("MIXER", mixer.as_flattened());
        let tints = [&g.shadows, &g.midtones, &g.highlights, &g.global];
        let tints = tints.map(|t| [t.hue, t.saturation, t.luminance]);
        put("GRADING", tints.as_flattened());
        put("BALANCE", &[g.balance]);
    }

    /// Linear sRGB with its colour changed, by `saturation` and a turn of `hue` besides.
    pub fn apply(&self, own: [f32; 3], saturation: f32, hue: f32) -> [f32; 3] {
        let [mut l, a, b] = lab(own);
        let (mut turn, mut chroma) = self::hue([l, a, b]);
        let p = &self.params;
        if hue != 0.0 {
            turn = (turn + 45.0 * hue).rem_euclid(360.0);
        }
        if self.mixes {
            let of = |k: usize| {
                let m = &p.mixer[k];
                [m.hue, m.saturation, m.luminance]
            };
            let [hue, saturation, luminance] = between(turn, of);
            // Greys have no hue to go by.
            let sure = smooth(chroma / 0.03);
            turn += 45.0 * hue * sure;
            chroma *= 1.0 + saturation * sure;
            // Colours of little chroma are nearly grey: as much of the change.
            l *= 1.0 + 0.5 * luminance * sure * smooth(chroma / 0.12);
        }
        if let Some(bw) = &p.black_and_white {
            let [by] = between(turn.rem_euclid(360.0), |k| [bw.mixer[k]]);
            // A power leaves both ends where they are, so that nothing clips.
            let power = (-1.2 * by * smooth(chroma / 0.2)).exp2();
            l = if l > 0.0 && l < 1.0 { l.powf(power) } else { l };
            chroma = 0.0;
        }
        if p.vibrance != 0.0 {
            let dull = 1.0 - smooth(chroma / 0.25);
            // Skin, from about 25 to 75 degrees, is quickly too much.
            let skin = 1.0 - 0.6 * smooth(1.0 - (turn.rem_euclid(360.0) - 50.0).abs() / 35.0);
            chroma *= 1.0 + p.vibrance * dull * if p.vibrance > 0.0 { skin } else { 1.0 };
        }
        chroma *= (1.0 + p.saturation).max(0.0) * (1.0 + saturation).max(0.0);
        let (sin, cos) = turn.to_radians().sin_cos();
        let (mut a, mut b) = (chroma * cos, chroma * sin);
        if self.grades {
            let g = &p.grading;
            let at = l.clamp(0.0, 1.0);
            // Oklab's grey of 18% is 0.57.
            let middle = 0.57 + 0.3 * g.balance;
            let dark = 1.0 - smooth(at / middle);
            let bright = smooth((at - middle) / (1.0 - middle));
            let tones = [
                (&g.shadows, dark),
                (&g.midtones, 1.0 - dark - bright),
                (&g.highlights, bright),
                (&g.global, 1.0),
            ];
            // Black and white stay so.
            let ends = smooth(at * 8.0) * smooth((1.0 - at) * 8.0);
            let mut add = |t: &Tint, by: f32| {
                let (sin, cos) = t.hue.to_radians().sin_cos();
                a += 0.12 * t.saturation * by * ends * cos;
                b += 0.12 * t.saturation * by * ends * sin;
                l += 0.15 * t.luminance * by * ends;
            };
            tones.iter().for_each(|(t, by)| add(t, *by));
        }
        rgb([l, a, b])
    }
}

#[cfg(test)]
mod tests {
    use super::super::params::{BlackAndWhite, Mix};
    use super::*;
    use googletest::prelude::*;
    use rstest::rstest;

    fn polar(rgb: [f32; 3]) -> (f32, f32) {
        hue(lab(rgb))
    }

    #[rstest]
    #[case::red([1.0, 0.0, 0.0], [0.627_96, 0.224_86, 0.125_85])]
    #[case::green([0.0, 1.0, 0.0], [0.866_44, -0.233_89, 0.179_5])]
    #[case::white([1.0, 1.0, 1.0], [1.0, 0.0, 0.0])]
    fn oklab_is_its_authors(#[case] own: [f32; 3], #[case] want: [f32; 3]) {
        let got = lab(own);
        for k in 0..3 {
            assert_that!(got[k], near(want[k], 2e-4));
            assert_that!(rgb(got)[k], near(own[k], 1e-4));
        }
    }

    #[test]
    fn hues_turn_without_a_seam_around_the_circle() {
        let mut params = ColorParams::default();
        for (i, m) in params.mixer.iter_mut().enumerate() {
            let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
            *m = Mix {
                hue: 0.5 * sign,
                saturation: 0.5 * sign,
                luminance: 0.3 * sign,
            };
        }
        let mixer = Mixer::new(&params);
        let at = |degrees: f32| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            lab(mixer.apply(rgb([0.6, 0.1 * cos, 0.1 * sin]), 0.0, 0.0))
        };
        let mut last = at(-0.5);
        for i in 0..720 {
            let next = at(i as f32 / 2.0);
            let step = (0..3)
                .map(|k| (next[k] - last[k]).abs())
                .fold(0.0, f32::max);
            assert_that!(step, lt(0.01), "at {}", i as f32 / 2.0);
            last = next;
        }
    }

    fn at_hue(degrees: f32, l: f32, chroma: f32) -> [f32; 3] {
        let (sin, cos) = degrees.to_radians().sin_cos();
        rgb([l, chroma * cos, chroma * sin])
    }

    /// Each hue by its own slider, no step between two, and neither end moved.
    #[gtest]
    fn black_and_white_has_no_colour_no_seams_and_no_clipping() {
        let of = |mixer: [f32; 8]| {
            Mixer::new(&ColorParams {
                black_and_white: Some(BlackAndWhite { mixer }),
                ..ColorParams::default()
            })
        };
        let plain = of([0.0; 8]);
        let blue = of([0.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0]);
        let all = of([1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0]);
        let light = |m: &Mixer, own: [f32; 3]| {
            let [l, a, b] = lab(m.apply(own, 0.0, 0.0));
            expect_that!(a.hypot(b), lt(1e-3));
            l
        };
        let (sky, face) = (at_hue(258.0, 0.6, 0.15), at_hue(50.0, 0.7, 0.08));
        expect_that!(light(&plain, sky), near(0.6, 1e-3));
        expect_that!(light(&blue, sky), lt(0.45));
        expect_that!(light(&blue, face), near(0.7, 1e-3));
        let mut last = light(&all, at_hue(-0.5, 0.6, 0.15));
        for i in 0..720 {
            let next = light(&all, at_hue(i as f32 / 2.0, 0.6, 0.15));
            expect_that!((next - last).abs(), lt(0.015), "at {}", i as f32 / 2.0);
            last = next;
        }
        let mut last = -1.0;
        for i in 0..=100 {
            let next = light(&all, at_hue(29.0, i as f32 / 100.0, 0.1));
            expect_that!(next, all![ge(last - 1e-4), le(1.0 + 1e-3)]);
            last = next;
        }
        for (own, want) in [([0.0; 3], 0.0), ([1.0; 3], 1.0)] {
            expect_that!(light(&all, own), near(want, 1e-3));
        }
        // Sepia is a tint of all tones.
        let mut params = ColorParams {
            black_and_white: Some(BlackAndWhite::default()),
            ..ColorParams::default()
        };
        params.grading.global = Tint {
            hue: 70.0,
            saturation: 0.3,
            luminance: 0.0,
        };
        let (turn, chroma) = polar(Mixer::new(&params).apply(sky, 0.0, 0.0));
        expect_that!((turn, chroma), (near(70.0, 1.0), gt(0.02)));
    }

    #[gtest]
    fn primaries_move_their_own_colours_and_no_grey() {
        let prophoto = color::prophoto_from_srgb();
        let back = color::inverse(&prophoto).unwrap();
        let of = |change: &dyn Fn(&mut Calibration), own: [f32; 3]| {
            let mut p = Calibration::default();
            change(&mut p);
            let to = Primaries::new(&p)
                .unwrap()
                .apply(color::apply(&prophoto, own));
            color::apply(&back, to)
        };
        for own in [[0.18; 3], [0.9; 3]] {
            let got = of(&|p| (p.red.hue, p.blue.saturation) = (1.0, -1.0), own);
            expect_that!(got, each(near(own[0], 1e-3)));
        }
        let red = [0.5, 0.05, 0.05];
        let (turn, chroma) = polar(red);
        expect_that!(polar(of(&|p| p.red.hue = 0.5, red)).0, gt(turn + 5.0));
        expect_that!(
            polar(of(&|p| p.red.hue = -0.5, red)).0.rem_euclid(360.0),
            not(near(turn, 5.0))
        );
        expect_that!(
            polar(of(&|p| p.red.saturation = 0.5, red)).1,
            gt(chroma * 1.05)
        );
        expect_that!(
            polar(of(&|p| p.red.saturation = -0.5, red)).1,
            lt(chroma * 0.95)
        );
        // What tints the dark leaves the bright.
        let tinted = |v: f32| of(&|p| p.shadow_tint = 1.0, [v; 3]);
        let [r, g, b] = tinted(0.02);
        expect_that!((r / g, b / g), (gt(1.15), gt(1.15)));
        expect_that!(tinted(0.8), each(near(0.8, 1e-3)));
        expect_that!(Primaries::new(&Calibration::default()).is_none(), eq(true));
        // The strongest there are.
        for s in 0..64 {
            let sign = |k: usize| if s >> k & 1 == 1 { 1.0 } else { -1.0 };
            let all = |p: &mut Calibration| {
                let one = |k| Primary {
                    hue: sign(k),
                    saturation: sign(k + 1),
                };
                (p.red, p.green, p.blue) = (one(0), one(2), one(4));
            };
            expect_that!(of(&all, [0.4; 3]), each(near(0.4, 2e-3)), "{s}");
        }
    }

    #[test]
    fn vibrance_spares_skin_and_strong_colours() {
        let mixer = Mixer::new(&ColorParams {
            vibrance: 1.0,
            ..ColorParams::default()
        });
        let gain = |degrees: f32, chroma: f32| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            polar(mixer.apply(rgb([0.6, chroma * cos, chroma * sin]), 0.0, 0.0)).1 / chroma
        };
        let (skin, sky) = (gain(50.0, 0.06), gain(250.0, 0.06));
        assert_that!(sky, gt(1.4));
        assert_that!(skin, all!(gt(1.05), lt(1.4)));
        assert_that!(gain(29.0, 0.24), lt(1.05));
    }

    #[test]
    fn grading_tints_its_own_tones_and_neither_end() {
        let blue = Tint {
            hue: 264.0,
            saturation: 1.0,
            luminance: 0.0,
        };
        let grading = Grading {
            shadows: blue,
            ..Grading::default()
        };
        let mixer = Mixer::new(&ColorParams {
            grading,
            ..ColorParams::default()
        });
        let chroma = |v: f32| polar(mixer.apply([v; 3], 0.0, 0.0)).1;
        assert_that!(chroma(0.02), gt(0.05));
        assert_that!(chroma(0.6), lt(0.003));
        assert_that!([chroma(0.0), chroma(1.0)], each(lt(1e-3)));
        let grey = Mixer::new(&ColorParams {
            saturation: -1.0,
            ..ColorParams::default()
        });
        assert_that!(polar(grey.apply([0.7, 0.2, 0.1], 0.0, 0.0)).1, lt(1e-3));
    }
}
