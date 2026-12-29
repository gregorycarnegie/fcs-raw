//! Colour by hue, saturation and tone, in Oklab (B. Ottosson, 2020), where turning a hue
//! leaves its lightness alone.

use super::curve::smooth;
use super::params::{ColorParams, Grading, Tint};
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

impl Mixer {
    pub fn new(params: &ColorParams) -> Self {
        Self {
            params: params.clone(),
            mixes: params.mixer != <[_; 8]>::default(),
            grades: params.grading != Grading::default(),
        }
    }

    pub fn is_neutral(&self) -> bool {
        !self.mixes && !self.grades && self.params.saturation == 0.0 && self.params.vibrance == 0.0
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

    /// Linear sRGB with its colour changed, by `saturation` besides.
    pub fn apply(&self, own: [f32; 3], saturation: f32) -> [f32; 3] {
        let [mut l, a, b] = lab(own);
        let (mut turn, mut chroma) = hue([l, a, b]);
        let p = &self.params;
        if self.mixes {
            // Between two of the hues, more of the nearer.
            let k = HUES.iter().rposition(|&h| h <= turn).unwrap_or(7);
            let next = (k + 1) % 8;
            let span = (HUES[next] - HUES[k]).rem_euclid(360.0);
            let part = smooth((turn - HUES[k]).rem_euclid(360.0) / span);
            let (one, two) = (&p.mixer[k], &p.mixer[next]);
            let of = |a: f32, b: f32| a + (b - a) * part;
            // Greys have no hue to go by.
            let sure = smooth(chroma / 0.03);
            turn += 45.0 * of(one.hue, two.hue) * sure;
            chroma *= 1.0 + of(one.saturation, two.saturation) * sure;
            // Colours of little chroma are nearly grey: as much of the change.
            l *= 1.0 + 0.5 * of(one.luminance, two.luminance) * sure * smooth(chroma / 0.12);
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
    use super::super::params::Mix;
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
            lab(mixer.apply(rgb([0.6, 0.1 * cos, 0.1 * sin]), 0.0))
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

    #[test]
    fn vibrance_spares_skin_and_strong_colours() {
        let mixer = Mixer::new(&ColorParams {
            vibrance: 1.0,
            ..ColorParams::default()
        });
        let gain = |degrees: f32, chroma: f32| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            polar(mixer.apply(rgb([0.6, chroma * cos, chroma * sin]), 0.0)).1 / chroma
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
        let chroma = |v: f32| polar(mixer.apply([v; 3], 0.0)).1;
        assert_that!(chroma(0.02), gt(0.05));
        assert_that!(chroma(0.6), lt(0.003));
        assert_that!([chroma(0.0), chroma(1.0)], each(lt(1e-3)));
        let grey = Mixer::new(&ColorParams {
            saturation: -1.0,
            ..ColorParams::default()
        });
        assert_that!(polar(grey.apply([0.7, 0.2, 0.1], 0.0)).1, lt(1e-3));
    }
}
