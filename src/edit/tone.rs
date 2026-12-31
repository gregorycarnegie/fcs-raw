//! Light and dark: the tone controls, in EV about middle grey, and the mappings from the scene's
//! light to a display's.

use super::curve::smooth;
use super::params::{Display, Filmic, HdrDisplay, ToneParams};
use crate::develop::color::{self, Matrix, srgb_decode};

/// Middle grey.
pub(crate) const GREY: f32 = 0.18;

/// EV about middle grey, from -[`SPAN`] to it, in [`STEPS`] to each.
const SPAN: f32 = 16.0;
const STEPS: f32 = 16.0;

/// Numbers in each of a [`Tone`]'s tables.
pub(super) const COUNT: usize = (2.0 * SPAN * STEPS) as usize + 1;

/// How many EV each brightness is raised by, by its own and by its surroundings'.
#[derive(Clone, Debug)]
pub(crate) struct Tone {
    own: Vec<f32>,
    around: Vec<f32>,
    /// None if nothing is raised.
    pub any: bool,
}

impl Tone {
    pub fn new(p: &ToneParams) -> Self {
        // Each rises less than the light falls, or the other way: 0.6 of it at the most.
        let around = |x: f32| {
            1.0 * p.highlights * smooth(x / 3.5) + 1.6 * p.shadows * smooth(-x / 4.5) * fade(x)
        };
        let own = |x: f32| {
            1.8 * p.contrast * (x / 3.0).tanh()
                + 0.8 * p.whites * smooth((x - 0.5) / 2.5)
                + 1.5 * p.blacks * smooth((-x - 2.0) / 4.0)
        };
        // What is very dark is left to be: raised, it would be noise alone.
        fn fade(x: f32) -> f32 {
            1.0 - 0.7 * smooth((-x - 5.0) / 5.0)
        }
        let at = |i: usize| i as f32 / STEPS - SPAN;
        let around: Vec<f32> = (0..COUNT).map(|i| around(at(i))).collect();
        let mut last = f32::NEG_INFINITY;
        let own = (0..COUNT).map(|i| {
            // Brighter light stays brighter whatever is asked for, where all is even.
            let to = (at(i) + own(at(i)) + around[i]).max(last + 0.05 / STEPS);
            last = to;
            to - at(i) - around[i]
        });
        Self {
            own: own.collect(),
            around: around.clone(),
            any: [p.contrast, p.highlights, p.shadows, p.whites, p.blacks] != [0.0; 5],
        }
    }

    /// Both its tables.
    pub fn numbers(&self) -> impl Iterator<Item = f32> {
        self.own.iter().chain(&self.around).copied()
    }

    /// The EV to raise light of `own` EV under white by, whose surroundings are `around`.
    pub fn raise(&self, own: f32, around: f32) -> f32 {
        if !self.any {
            return 0.0;
        }
        let look = |table: &[f32], ev: f32| {
            let x = (ev - GREY.log2() + SPAN) * STEPS;
            let x = color::held(x, 0.0, 2.0 * SPAN * STEPS);
            let i = (x as usize).min(table.len() - 2);
            table[i] + (table[i + 1] - table[i]) * (x - i as f32)
        };
        look(&self.own, own) + look(&self.around, around)
    }
}

/// A curve of light's logarithm with a straight middle and a power to each end, after the ones
/// of AgX.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Sigmoid {
    /// The EV about grey of black, and how many there are to white.
    black: f32,
    span: f32,
    /// Middle grey's place and value.
    grey: [f32; 2],
    slope: f32,
    /// The toe's reach and power, then the shoulder's.
    ends: [[f32; 2]; 2],
}

impl Sigmoid {
    fn new(f: &Filmic) -> Self {
        let span = f.white - f.black;
        let grey = [-f.black / span, color::srgb_encode(GREY)];
        // As steep as asked, or as reaching both ends takes.
        let slope = f
            .contrast
            .max(1.001 * grey[1] / grey[0])
            .max(1.001 * (1.0 - grey[1]) / (1.0 - grey[0]));
        let end = |x: f32, y: f32, power: f32| {
            let run = slope * x;
            [run / ((run / y).powf(power) - 1.0).powf(1.0 / power), power]
        };
        Self {
            black: f.black,
            span,
            grey,
            slope,
            ends: [
                end(grey[0], grey[1], f.toe),
                end(1.0 - grey[0], 1.0 - grey[1], f.shoulder),
            ],
        }
    }

    /// The display's light for the scene's.
    fn at(&self, v: f32) -> f32 {
        let ev = (v.max(1e-9) / GREY).log2();
        let x = ((ev - self.black) / self.span).clamp(0.0, 1.0);
        let away = self.slope * (x - self.grey[0]);
        let [reach, power] = self.ends[usize::from(away > 0.0)];
        let u = away.abs() / reach;
        let bent = reach * u / (1.0 + u.powf(power)).powf(1.0 / power);
        srgb_decode((self.grey[1] + bent.copysign(away)).clamp(0.0, 1.0))
    }
}

/// A [`Display`] other than the rendering's own, on linear ProPhoto.
#[derive(Clone, Debug)]
pub(crate) enum Mapping {
    Film {
        curve: Sigmoid,
        white: f32,
        desaturation: f32,
    },
    /// The colours it works in and back, drawn together and apart.
    Agx {
        curve: Sigmoid,
        to: Matrix,
        back: Matrix,
    },
    Aces {
        to: Matrix,
        back: Matrix,
    },
}

/// How far AgX draws the colours together.
const INSET: f32 = 0.15;

impl Mapping {
    pub fn new(display: &Display) -> Option<Self> {
        let from_prophoto = color::inverse(&color::prophoto_from_srgb()).unwrap_or(color::IDENTITY);
        let through = |to: Matrix| {
            let to = color::mul(&to, &from_prophoto);
            let back = color::inverse(&to).unwrap_or(color::IDENTITY);
            (to, back)
        };
        match display {
            Display::Rendering | Display::Linear | Display::Hdr(_) => None,
            Display::Filmic(f) => Some(Self::Film {
                curve: Sigmoid::new(f),
                white: f.white,
                desaturation: f.desaturation,
            }),
            Display::Agx => {
                let inset = std::array::from_fn(|i| {
                    std::array::from_fn(|k| {
                        f32::from(u8::from(i == k)) * (1.0 - INSET) + INSET / 3.0
                    })
                });
                // On sRGB's primaries, as AgX is: wider ones turn bright reds and blues.
                let (to, back) = through(inset);
                Some(Self::Agx {
                    // AgX's own range and slope.
                    curve: Sigmoid::new(&Filmic {
                        contrast: 2.4,
                        black: -10.0,
                        white: 6.5,
                        ..Filmic::default()
                    }),
                    to,
                    back,
                })
            }
            Display::Aces => {
                let aces = color::xy_to_xyz(color::ACES_XY);
                let (to, back) = through(color::rgb_from_srgb(color::AP1, aces));
                Some(Self::Aces { to, back })
            }
        }
    }

    pub fn map(&self, rgb: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Film {
                curve,
                white,
                desaturation,
            } => {
                let light = lit(rgb);
                if light <= 1e-9 {
                    return [0.0; 3];
                }
                let to = curve.at(light);
                let ev = (light / GREY).log2();
                let kept = 1.0 - desaturation * smooth(ev / white);
                let out = rgb.map(|v| to + (v / light * to - to) * kept);
                within(out, to)
            }
            Self::Agx { curve, to, back } => {
                color::apply(back, color::apply(to, rgb).map(|v| curve.at(v)))
            }
            Self::Aces { to, back } => {
                // K. Narkowicz, "ACES Filmic Tone Mapping Curve", 2015; 0.6 is its author's own
                // exposure for the reference's.
                let curve = |v: f32| {
                    let v = 0.6 * v.max(0.0);
                    (v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14)
                };
                color::apply(back, color::apply(to, rgb).map(|v| curve(v).min(1.0)))
            }
        }
    }
}

/// [`Display::Hdr`] on linear ProPhoto: the rendering's own curve up to where it shows half of white,
/// and from there on straight at first, then rolled off to the display's brightest.
#[derive(Clone, Debug)]
pub(crate) struct Hdr {
    /// The light where it leaves the curve, what the curve shows there, and how steep it is.
    from: f32,
    shown: f32,
    slope: f32,
    /// What is left to the display's brightest, and the light that comes to it, in the same units.
    room: f32,
    most: f32,
}

impl Hdr {
    /// `curve` is the rendering's, for light that is straight up to `knee`; `top` is the brightest there
    /// can be.
    pub fn new(display: &HdrDisplay, curve: Option<&[f32]>, knee: f32, top: f32) -> Self {
        let at = |v: f32| curve.map_or(v, |curve| color::tone_at(curve, v));
        const STEP: f32 = 1.0 / 64.0;
        let steps = (knee / STEP) as usize;
        let half = (1..=steps).find(|&i| at(i as f32 * STEP) >= 0.5);
        let from = half.unwrap_or(steps) as f32 * STEP;
        let shown = at(from);
        let slope = ((at(from + STEP) - at(from - STEP)) / (2.0 * STEP)).max(0.1);
        let room = (display.headroom.exp2() - shown).max(1e-3);
        Self {
            from,
            shown,
            slope,
            room,
            // Less bright than the display shows, light is left as it is.
            most: (slope * (top - from) / room).max(1.0),
        }
    }

    /// Its numbers, for [`super::stage`].
    pub fn numbers(&self) -> [f32; 5] {
        [self.from, self.shown, self.slope, self.room, self.most]
    }

    /// `c`, as the channels of [`color::rgb_tone`]: `toned` is what the curve makes of it.
    pub fn map(&self, c: [f32; 3], toned: impl Fn(f32) -> f32) -> [f32; 3] {
        let at = |v: f32| {
            if v <= self.from {
                return toned(v);
            }
            let t = (self.slope * (v - self.from) / self.room).min(self.most);
            // E. Reinhard et al., "Photographic Tone Reproduction for Digital Images", 2002, eq. 4.
            self.shown + self.room * t * (1.0 + t / (self.most * self.most)) / (1.0 + t)
        };
        let c = c.map(|v| v.max(0.0));
        let (least, most) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        let (low, high) = (at(least), at(most));
        match most > least {
            true => c.map(|v| low + (high - low) * (v - least) / (most - least)),
            false => [low; 3],
        }
    }
}

/// The numbers of a display by name, for [`super::stage`].
pub(super) fn display_numbers(
    mapping: &Option<Mapping>,
    display: Display,
    mut put: impl FnMut(&str, &[f32]),
) {
    let curve = |c: &Sigmoid, put: &mut dyn FnMut(&str, &[f32])| {
        let [[a, b], [d, e]] = c.ends;
        let own = [c.black, c.span, c.grey[0], c.grey[1], c.slope, a, b, d, e];
        put(
            "SIGMOID",
            &[&own[..], &[c.at(0.0), c.at(f32::MAX)]].concat(),
        );
    };
    let kind = match mapping {
        None if display == Display::Linear => 1.0,
        None if matches!(display, Display::Hdr(_)) => 5.0,
        None => 0.0,
        Some(Mapping::Film {
            curve: c,
            white,
            desaturation,
        }) => {
            curve(c, &mut put);
            put("FILM", &[*white, *desaturation]);
            2.0
        }
        Some(Mapping::Agx { curve: c, to, back }) => {
            curve(c, &mut put);
            put("DISPLAY_TO", to.as_flattened());
            put("DISPLAY_BACK", back.as_flattened());
            3.0
        }
        Some(Mapping::Aces { to, back }) => {
            put("DISPLAY_TO", to.as_flattened());
            put("DISPLAY_BACK", back.as_flattened());
            4.0
        }
    };
    put("DISPLAY", &[kind]);
}

/// The luminance of linear ProPhoto: its second row of XYZ.
pub(crate) fn lit([r, g, b]: [f32; 3]) -> f32 {
    0.288_071 * r + 0.711_843 * g + 0.000_086 * b
}

/// `rgb` drawn towards its own light `grey` until none is over 1 or under 0.
fn within(rgb: [f32; 3], grey: f32) -> [f32; 3] {
    let most = rgb.iter().copied().fold(0.0, f32::max);
    let least = rgb.iter().copied().fold(1.0, f32::min);
    let mut kept = 1.0f32;
    if most > 1.0 {
        kept = kept.min((1.0 - grey) / (most - grey).max(1e-6));
    }
    if least < 0.0 {
        kept = kept.min(grey / (grey - least).max(1e-6));
    }
    rgb.map(|v| grey + (v - grey) * kept.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use rstest::rstest;

    fn tone(values: [f32; 5]) -> ToneParams {
        let [contrast, highlights, shadows, whites, blacks] = values;
        ToneParams {
            contrast,
            highlights,
            shadows,
            whites,
            blacks,
            ..ToneParams::default()
        }
    }

    #[test]
    fn brighter_stays_brighter_at_every_extreme() {
        for bits in 0..32u32 {
            let ends = std::array::from_fn(|i| if bits >> i & 1 == 1 { 1.0 } else { -1.0 });
            let tone = Tone::new(&tone(ends));
            let to = |i: i32| {
                let ev = i as f32 / 40.0;
                ev + tone.raise(ev, ev)
            };
            for i in -500..200 {
                assert_that!(to(i + 1) - to(i), gt(0.0), "{ends:?} at {i}");
            }
        }
    }

    #[test]
    fn each_control_moves_its_own_tones() {
        let raise =
            |v: [f32; 5], ev: f32| Tone::new(&tone(v)).raise(ev + GREY.log2(), ev + GREY.log2());
        assert_that!(raise([0.0; 5], 1.0), eq(0.0));
        assert_that!(raise([1.0, 0.0, 0.0, 0.0, 0.0], 2.0), gt(0.5));
        assert_that!(raise([1.0, 0.0, 0.0, 0.0, 0.0], -2.0), lt(-0.5));
        assert_that!(raise([1.0, 0.0, 0.0, 0.0, 0.0], 0.0), near(0.0, 1e-3));
        assert_that!(raise([0.0, -1.0, 0.0, 0.0, 0.0], 2.4), lt(-0.5));
        assert_that!(raise([0.0, -1.0, 0.0, 0.0, 0.0], -1.0), near(0.0, 1e-3));
        assert_that!(raise([0.0, 0.0, 1.0, 0.0, 0.0], -3.0), gt(0.5));
        assert_that!(raise([0.0, 0.0, 1.0, 0.0, 0.0], 1.0), near(0.0, 1e-3));
    }

    #[rstest]
    #[case::filmic(Display::Filmic(Filmic::default()), 0.18)]
    #[case::agx(Display::Agx, 0.18)]
    #[case::aces(Display::Aces, 0.14)]
    fn mappings_rise_from_black_to_white_through_grey(#[case] display: Display, #[case] grey: f32) {
        let mapping = Mapping::new(&display).unwrap();
        let at = |v: f32| mapping.map([v; 3]);
        assert_that!(at(0.0)[1], near(0.0, 1e-4));
        assert_that!(at(0.18)[1], near(grey, 0.02));
        assert_that!(at(64.0)[1], near(1.0, 0.03));
        let mut last = -1.0;
        for i in -160..100 {
            let [r, g, b] = at(0.18 * (i as f32 / 16.0).exp2());
            assert_that!(g, ge(last - 1e-5));
            // Greys stay grey.
            assert_that!([r, b], each(near(g, 2e-3)));
            last = g;
        }
    }

    #[rstest]
    // How far B. Wrensch's published fit of AgX turns them by here, in degrees of Oklab's hue.
    #[case::red([1.0, 0.03, 0.03], -7.0)]
    #[case::green([0.05, 1.0, 0.05], 2.0)]
    #[case::blue([0.03, 0.05, 1.0], 10.0)]
    #[case::magenta([0.8, 0.05, 0.9], 0.0)]
    fn agx_turns_bright_colours_as_its_fit_does(#[case] colour: [f32; 3], #[case] turned: f32) {
        let mapping = Mapping::new(&Display::Agx).unwrap();
        let prophoto = color::prophoto_from_srgb();
        let srgb = color::inverse(&prophoto).unwrap();
        let hue = |ev: f32| {
            let c = color::apply(&prophoto, colour.map(|v| v * ev.exp2()));
            super::super::mix::hue(super::super::mix::lab(color::apply(&srgb, mapping.map(c)))).0
        };
        let by = (hue(2.0) - hue(-3.0) + 180.0).rem_euclid(360.0) - 180.0;
        assert_that!(by, near(turned, 4.0));
    }

    #[test]
    fn bright_colours_lose_their_colour_without_turning() {
        let mapping = Mapping::new(&Display::Filmic(Filmic::default())).unwrap();
        let colour = |v: f32| {
            let [r, g, b] = mapping.map([v, 0.5 * v, 0.25 * v]);
            ((r - b) / r, (g - b) / (r - b))
        };
        let (dull, own) = (colour(0.1), colour(2.0));
        assert_that!(own.0, lt(0.7 * dull.0));
        // Halfway between the others as before: the hue is the same.
        assert_that!(own.1, near(dull.1, 1e-3));
    }
}
