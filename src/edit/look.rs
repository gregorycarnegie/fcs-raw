//! From camera colour to the finished picture's, a pixel at a time: white balance, clipped
//! highlights, haze, exposure, tones, the profile, the display's range, curves and colours, in
//! that order.

use super::curve::{Table, smooth};
use super::effects::Effects;
use super::guide::{self, Around, Guide};
use super::lut::{self, Lut};
use super::made_with::Colors;
use super::mask::{Alpha, Ready};
use super::mix::{self, Mixer, Primaries};
use super::params::{DevelopParams, Display, Highlights, LocalEdit, Rendering, ToneParams};
use super::tone::{GREY, Hdr, Mapping, Tone};
use super::white::{self, Balance};
use crate::develop::color::{self, HueSatMap, Matrix};
use crate::develop::{CLIPPING, DNG_TONE_CURVE, KNEE, balance, exposed, fit, rebuilt};
use crate::dng::opcodes::RowOp;
use crate::raw::ColorSource;
use crate::{ColorProfile, ColorSpace, Error, GainTableMap, Raw, Result};
use std::borrow::Cow;
use std::sync::Arc;

/// Whose colours a picture was rendered with.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProfileUsed {
    /// What kind they are.
    pub source: ColorSource,
    /// The profile's name for itself, when it is one that has a name.
    pub name: Option<String>,
    /// Whether it is the one given to the editor, not the file's.
    pub given: bool,
}

/// How a picture's colour is made, before anything creative.
struct Colours<'a> {
    used: ProfileUsed,
    /// The matrix that was looked up, without a profile.
    matrix: Option<Matrix>,
    white: Balance,
    look: Option<&'a HueSatMap>,
    tone: Option<Cow<'a, [[f32; 2]]>>,
    gains: Option<&'a GainTableMap>,
    exposure: f32,
}

impl<'a> Colours<'a> {
    fn new(raw: &'a Raw, given: Option<&'a ColorProfile>, params: &DevelopParams) -> Result<Self> {
        let given = match (&params.profile, given) {
            (None, _) => None,
            (Some(name), Some(p)) if p.name().unwrap_or_default() == name => Some(p),
            (Some(name), _) => {
                return Err(Error::Inconsistent(format!(
                    "edit was made with the colour profile {name:?}, which was not given"
                )));
            }
        };
        let measured = !matches!(
            params.rendering,
            Rendering::File | Rendering::PreviewMatched
        );
        let fitted = params.rendering == Rendering::PreviewMatched
            && raw.color_source == ColorSource::Preview;
        let given = given.filter(|_| !fitted);
        let own = raw.profile.as_ref();
        // With what is known of this one camera besides.
        let profile = match (given, own) {
            (Some(given), Some(own)) => Some(Cow::Owned(given.for_camera(own))),
            (Some(given), None) => Some(Cow::Borrowed(given)),
            (None, own) => own.map(Cow::Borrowed),
        };
        let bundled = || {
            let name = |v: &'a Option<String>| v.as_deref().unwrap_or_default();
            ColorProfile::measured(
                name(&raw.shot.make),
                name(&raw.shot.model),
                params.measured_colors,
            )
        };
        let maker = || {
            let make = raw.shot.make.as_deref().unwrap_or_default();
            color::xyz_to_cam_for(fit::prior_of(make))
        };
        // Colour fitted to the preview has the camera's style in it.
        let typical = measured && profile.is_none() && raw.color_source == ColorSource::Preview;
        let kept = params.made_with.as_ref().and_then(|m| m.colors);
        let kept = kept.filter(|k| profile.is_none() && k.rendering == params.rendering);
        let bundled = match typical && raw.cpp == 1 && kept.is_none() && params.measured_colors > 0
        {
            true => bundled().map(Cow::Owned),
            false => None,
        };
        let is_bundled = bundled.is_some();
        let profile = profile.or(bundled);
        let matrix = match kept {
            // What was looked up when the edit was made, whatever would be now.
            Some(kept) => Some(kept.xyz_to_cam),
            None if typical && raw.cpp == 1 => maker(),
            None => raw.xyz_to_cam,
        };
        let mut white = white::balance(raw, profile.as_deref(), matrix, params.white_balance)?;
        if given.is_none() && !is_bundled && params.white_balance == super::WhiteBalance::AsShot {
            // The file's as decoded, which may have been changed since.
            white.xyz_to_cam = matrix;
            white.hue_sat_map = raw.hue_sat_map.clone();
        }
        let shown = raw.source.is_sensor();
        let (look, tone) = match (params.rendering, given) {
            (Rendering::Neutral, _) => (None, None),
            (Rendering::Calibrated, _) => (None, shown.then_some(&DNG_TONE_CURVE[..])),
            (_, Some(p)) => (
                p.look_table(),
                Some(p.tone_curve().unwrap_or(&DNG_TONE_CURVE)),
            ),
            _ => (raw.look_table.as_ref(), raw.tone_curve.as_deref()),
        };
        let gains = given
            .or(own)
            .filter(|_| !measured)
            .and_then(|p| p.gain_table_map());
        // Gains are for light that is yet to be toned, even a linear DNG's.
        let tone = tone.or(gains.map(|_| &DNG_TONE_CURVE[..]));
        let offset = |p: &ColorProfile| p.exposure_offset;
        let exposure = raw.exposure + given.map_or(0.0, |p| offset(p) - own.map_or(0.0, offset));
        Ok(Self {
            used: ProfileUsed {
                source: match (&profile, kept, typical) {
                    (Some(_), ..) if is_bundled => ColorSource::Measured,
                    (Some(_), ..) => ColorSource::Profile,
                    (None, Some(kept), _) => kept.source,
                    (None, None, true) => ColorSource::Maker,
                    _ => raw.color_source,
                },
                name: profile.as_ref().and_then(|p| p.name().map(str::to_owned)),
                given: given.is_some(),
            },
            matrix: matrix.filter(|_| profile.is_none()),
            white,
            look,
            tone: tone.map(Cow::Borrowed),
            gains,
            exposure: params.baseline_exposure.unwrap_or(exposure),
        })
    }
}

/// See [`super::Editor::profile_used`].
pub(crate) fn profile_used(
    raw: &Raw,
    given: Option<&ColorProfile>,
    params: &DevelopParams,
) -> Result<ProfileUsed> {
    Ok(Colours::new(raw, given, params)?.used)
}

/// The matrix looked up for `params`, when no profile is used.
pub(crate) fn looked_up(
    raw: &Raw,
    given: Option<&ColorProfile>,
    params: &DevelopParams,
) -> Result<Option<Colors>> {
    let colours = Colours::new(raw, given, params)?;
    Ok(colours.matrix.map(|xyz_to_cam| Colors {
        rendering: params.rendering,
        source: colours.used.source,
        xyz_to_cam,
    }))
}

/// A local edit made ready.
pub(super) struct Local<'a> {
    pub edit: &'a LocalEdit,
    pub mask: Ready<'a>,
    pub tone: Tone,
    /// What its warmth and tint multiply each channel by.
    pub colour: [f32; 3],
    pub curve: Option<Table>,
}

/// What an [`Editor`](super::Editor) was given besides the picture, and the size it is rendered at.
#[derive(Clone, Copy, Default)]
pub(crate) struct Given<'a> {
    pub profile: Option<&'a ColorProfile>,
    pub alphas: &'a [(String, Alpha)],
    pub lut: Option<&'a Lut>,
    pub size: (usize, usize),
}

/// Where a pixel is.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Place {
    /// In the upright frame, as fractions of it.
    pub upright: [f64; 2],
    /// In the rendered picture, as fractions of it.
    pub shown: [f64; 2],
    /// In the active area once the lens is corrected, in pixels, and where it was before.
    pub corrected: [f64; 2],
    pub source: [f64; 2],
    /// How many times brighter the lens's darkening makes it have to be.
    pub gain: f32,
}

/// All that is done to a pixel.
pub(crate) struct Look<'a> {
    pub(super) raw: &'a Raw,
    pub(super) guide: Option<Arc<Guide>>,
    /// The new white balance over the camera's, and where each channel then clips.
    pub(super) ratio: [f32; 3],
    pub(super) clips: [f32; 3],
    pub(super) highlights: Highlights,
    /// Whether the samples stop at white.
    pub(super) stops: bool,
    pub(super) baseline: f32,
    pub(super) lift: f32,
    pub(super) luma: [f32; 3],
    pub(super) to_prophoto: Matrix,
    pub(super) out: Matrix,
    pub(super) map: Option<HueSatMap>,
    pub(super) look: Option<&'a HueSatMap>,
    pub(super) tone_curve: Option<Vec<f32>>,
    /// How much brighter the rendering's own tone curve shows middle grey: what the tones are
    /// counted from, and what the other mappings start with, to come out as bright.
    pub(super) middle: f32,
    /// The EV of the exposure and the baseline together, and of [`Look::middle`].
    pub(super) raise: [f32; 2],
    pub(super) gains: Option<&'a GainTableMap>,
    /// Only the scene's light is wanted.
    pub(super) scene: bool,
    pub(super) params: &'a DevelopParams,
    pub(super) tone: Tone,
    pub(super) local: Vec<Local<'a>>,
    pub(super) mapping: Option<Mapping>,
    pub(super) hdr: Option<Hdr>,
    pub(super) primaries: Option<Primaries>,
    pub(super) lut: Option<lut::Ready<'a>>,
    pub(super) effects: Effects,
    pub(super) curves: Vec<Table>,
    pub(super) channels: [Option<Table>; 3],
    pub(super) mixer: Mixer,
    pub(super) to_srgb: Matrix,
    pub(super) from_srgb: Matrix,
    /// What the file has done after its lens correction.
    pub(super) late: Vec<RowOp<'a, f32>>,
}

/// Whether `t` asks for anything the [`Guide`] knows.
fn is_guided(t: &ToneParams) -> bool {
    [t.highlights, t.shadows, t.texture, t.clarity, t.dehaze] != [0.0; 5]
}

/// Whether [`Look`] needs a [`Guide`] for `params`.
pub(crate) fn needs_guide(params: &DevelopParams, scene: bool) -> bool {
    params.sensor.highlights == Highlights::Spatial
        || !scene && (is_guided(&params.tone) || params.local.iter().any(|l| is_guided(&l.tone)))
}

impl<'a> Look<'a> {
    pub fn new(
        raw: &'a Raw,
        given: Given<'a>,
        params: &'a DevelopParams,
        guide: Option<Arc<Guide>>,
        space: ColorSpace,
        scene: bool,
    ) -> Result<Self> {
        let colours = Colours::new(raw, given.profile, params)?;
        let coloured = raw.cfa.is_some() || raw.cpp == 3;
        let of = |neutral| if coloured { balance(neutral) } else { [1.0; 3] };
        let (own, new) = (of(raw.neutral), of(colours.white.neutral));
        let from_camera = color::srgb_from_camera(colours.white.xyz_to_cam.as_ref());
        let prophoto = color::prophoto_from_srgb();
        let to_srgb = color::inverse(&prophoto).unwrap_or(color::IDENTITY);
        let (_, _, w, h) = raw.crop;
        let (w, h) = match params.frame.orientation.unwrap_or(raw.orientation) {
            5..=8 => (h, w),
            _ => (w, h),
        };
        let local = params.local.iter().filter(|_| !scene).map(|edit| {
            let third = |v: f32| (v / 3.0).exp2();
            Local {
                edit,
                mask: Ready::new(&edit.mask, w as f32, h as f32, given.alphas),
                tone: Tone::new(&edit.tone),
                colour: [
                    third(edit.warmth / 2.0 + edit.tint / 3.0),
                    third(-edit.tint * 2.0 / 3.0),
                    third(-edit.warmth / 2.0 + edit.tint / 3.0),
                ],
                curve: edit.curve.table(),
            }
        });
        let tone_curve = colours.tone.as_deref().map(color::tone_table);
        let curves = [
            params.curves.parametric.table(),
            params.curves.master.table(),
        ];
        let baseline = colours.exposure.exp2();
        let lift = params.exposure.exp2();
        let middle = tone_curve.as_deref().map_or(1.0, |curve| {
            let shown = |i: &usize| curve[*i] >= GREY;
            let at = (1..curve.len()).find(shown).unwrap_or(1);
            (GREY * (curve.len() - 1) as f32 / at as f32).clamp(0.25, 8.0)
        });
        let most = match params.sensor.highlights == Highlights::Clip {
            true => 1.0,
            false => new.iter().copied().fold(1.0, f32::max),
        };
        let hdr = match &params.display {
            Display::Hdr(display) => {
                let top = most * baseline * lift;
                Some(Hdr::new(display, tone_curve.as_deref(), KNEE, top))
            }
            _ => None,
        };
        let lut = params.color.lut.as_ref();
        Ok(Self {
            raw,
            guide,
            ratio: std::array::from_fn(|c| new[c] / own[c]),
            clips: new,
            highlights: params.sensor.highlights,
            stops: raw.floats.is_none(),
            baseline,
            lift,
            luma: std::array::from_fn(|c| {
                (0..3)
                    .map(|k| color::XYZ_FROM_SRGB[1][k] * from_camera[k][c])
                    .sum()
            }),
            to_prophoto: color::mul(&prophoto, &from_camera),
            out: color::mul(&space.srgb_to(), &to_srgb),
            map: colours.white.hue_sat_map,
            look: colours.look,
            middle,
            raise: [(baseline * lift).log2(), middle.log2()],
            tone_curve,
            gains: colours.gains,
            scene,
            params,
            tone: Tone::new(&params.tone),
            local: local.collect(),
            mapping: Mapping::new(&params.display),
            hdr,
            primaries: Primaries::new(&params.color.calibration),
            // The editor refuses to render without the one that is named.
            lut: lut.zip(given.lut).map(|(p, lut)| lut::Ready::new(lut, p)),
            effects: Effects::new(&params.effects, given.size),
            curves: curves.into_iter().flatten().collect(),
            channels: [0, 1, 2].map(|c| params.curves.channels[c].table()),
            mixer: Mixer::new(&params.color),
            from_srgb: prophoto,
            to_srgb,
            late: raw
                .late
                .of(raw.active_area.2 as usize, raw.active_area.3 as usize),
        })
    }

    /// Whether the file has gains or corrections of its own for each place.
    pub(super) fn has_tables(&self) -> bool {
        self.gains.is_some() || !self.late.is_empty()
    }

    /// Whether [`Look::pixel`] looks at its place.
    pub fn is_placed(&self) -> bool {
        self.guide.is_some()
            || !self.local.is_empty()
            || self.gains.is_some()
            || !self.late.is_empty()
            || !self.scene && (self.effects.has_vignette() || self.effects.has_grain())
    }

    /// The brightest there can be.
    pub(super) fn most(&self) -> f32 {
        match self.highlights == Highlights::Clip {
            true => 1.0,
            false => self.clips.iter().copied().fold(1.0, f32::max),
        }
    }

    /// Balanced colour with what clipped cut or made up.
    fn whole(&self, q: [f32; 3], around: &Around) -> [f32; 3] {
        if !self.stops {
            return q;
        }
        match self.highlights {
            Highlights::Clip => q.map(|v| v.min(1.0)),
            Highlights::Pixel => rebuilt(q, self.clips),
            Highlights::Spatial => {
                let [from, to] = CLIPPING;
                let share = |c: usize| (q[c] / self.clips[c] - from) / (to - from);
                let clipped = [0, 1, 2].map(|c| share(c).clamp(0.0, 1.0));
                if clipped == [0.0; 3] {
                    return q;
                }
                // Green by each channel that did not clip, then the others by it.
                let [r, b] = around.colour;
                let over = [r, 0.0, b].map(f32::exp2);
                let over: [f32; 3] =
                    std::array::from_fn(|c| over[c] * self.ratio[c] / self.ratio[1]);
                let (mut green, mut sure) = (0.0, 0.0);
                for c in 0..3 {
                    let by = (1.0 - clipped[c]).max(1e-4);
                    green += by * q[c] / over[c];
                    sure += by;
                }
                let green = green / sure;
                // The colour around may be another thing's: no more than an EV over what was seen.
                let made: [f32; 3] = std::array::from_fn(|c| {
                    let made = (green * over[c]).min(2.0 * q[c]);
                    q[c] + clipped[c] * (made - q[c]).max(0.0)
                });
                let top = made.iter().copied().fold(0.0, f32::max);
                // White fades in from further down: there the colour around is all there is to go
                // by, and lights are seldom of it.
                let least = (0..3).map(|c| q[c] / self.clips[c]).fold(1.0, f32::min);
                let all = smooth((least - (from - 0.1)) / (to - from + 0.1));
                made.map(|v| v + all * (top - v))
            }
        }
    }

    /// How much of each local edit a pixel gets that has the balanced light `q`, before the exposure.
    #[inline(always)]
    fn weigh(&self, q: [f32; 3], at: &Place, weights: &mut [f32]) {
        let lift = self.baseline * self.lift;
        let ranged = |l: &Local| l.edit.mask.luminance.is_some() || l.edit.mask.hue.is_some();
        let (light, hue) = match self.local.iter().any(ranged) {
            true => {
                let c = color::apply(&self.to_prophoto, q.map(|v| v * lift));
                let lab = mix::lab(color::apply(&self.to_srgb, c));
                let light = super::tone::lit(c).clamp(0.0, 1.0);
                (color::srgb_encode(light), mix::hue(lab))
            }
            false => (0.0, (0.0, 0.0)),
        };
        let place = at.upright.map(|v| v as f32);
        for (l, weight) in self.local.iter().zip(weights) {
            *weight = l.mask.weight(l.mask.place(place), light, hue);
        }
    }

    /// How much of each local edit camera colour `p` gets at `at`: as [`Look::pixel`] has it.
    pub fn weights(&self, p: [f32; 3], at: &Place, weights: &mut [f32]) {
        self.weigh(self.balanced(p, Some(at)).0, at, weights);
    }

    /// How much of local edit `index` a pixel at `at` gets, whose mask goes by places alone.
    pub fn weight_of(&self, index: usize, at: &Place) -> f32 {
        let mask = &self.local[index].mask;
        mask.weight(mask.place(at.upright.map(|v| v as f32)), 0.0, (0.0, 0.0))
    }

    /// Camera colour `p` in balanced light, with what clipped seen to and the lens's darkening made up
    /// for; and what is about it.
    #[inline(always)]
    fn balanced(&self, p: [f32; 3], at: Option<&Place>) -> ([f32; 3], Around) {
        let around = match (&self.guide, at) {
            (Some(guide), Some(at)) => guide.at(at.source),
            _ => Around::default(),
        };
        let gain = at.map_or(1.0, |at| at.gain);
        let balanced: [f32; 3] = std::array::from_fn(|c| p[c] * self.ratio[c]);
        let mut q = self.whole(balanced, &around).map(|v| v * gain);
        if let Some(at) = at.filter(|_| !self.late.is_empty()) {
            let [x, y] = at.corrected.map(|v| v.max(0.0) as usize);
            self.late.iter().for_each(|op| op(y, x, &mut q));
        }
        (q, around)
    }

    /// Camera colour `p`, balanced as shot, as the picture's, linear light of its space; `at` is
    /// where it is, for a [`Look`] that is placed.
    pub fn pixel(&self, p: [f32; 3], at: Option<&Place>) -> [f32; 3] {
        let (mut q, around) = self.balanced(p, at);
        let baseline = self.baseline;
        if self.scene {
            let lift = baseline * self.lift;
            return color::apply(&self.out, self.profiled(q.map(|v| v * lift)));
        }
        let seen = match self.guide.is_some() || self.tone.any || !self.local.is_empty() {
            true => guide::light(p),
            false => 0.0,
        };
        // The light as it will be, against that the surroundings were seen in.
        let brightness = |q: [f32; 3]| {
            let light = self.luma[0] * q[0] + self.luma[1] * q[1] + self.luma[2] * q[2];
            light.max(1e-6).log2()
        };
        let t = &self.params.tone;
        let (mut texture, mut clarity, mut dehaze) = (t.texture, t.clarity, t.dehaze);
        let mut raised = 0.0;
        let (mut saturation, mut hue) = (0.0, 0.0);
        let mut weights = [0.0f32; 16];
        let mut heavier = Vec::new();
        if let Some(at) = at.filter(|_| !self.local.is_empty()) {
            if self.local.len() > weights.len() {
                heavier = vec![0.0; self.local.len()];
            }
            let weights = if heavier.is_empty() {
                &mut weights[..]
            } else {
                &mut heavier[..]
            };
            self.weigh(q, at, weights);
            for (l, by) in self.local.iter().zip(weights) {
                let by = *by;
                if by <= 0.0 {
                    continue;
                }
                let e = l.edit;
                raised += by * e.exposure;
                saturation += by * e.saturation;
                hue += by * e.hue;
                texture += by * e.tone.texture;
                clarity += by * e.tone.clarity;
                dehaze += by * e.tone.dehaze;
                (0..3).for_each(|c| q[c] *= 1.0 + by * (l.colour[c] - 1.0));
            }
        }
        if dehaze != 0.0
            && let Some(guide) = &self.guide
        {
            let air: [f32; 3] = std::array::from_fn(|c| guide.air[c] * self.ratio[c]);
            let [slope, height] = around.clear;
            let clear = (slope * seen + height).clamp(0.0, 1.0);
            let left = match dehaze > 0.0 {
                // Never all of it: what is far away should look so.
                true => 1.0 / (1.0 - 0.9 * dehaze.min(1.0) * (1.0 - clear)).max(0.2),
                false => 1.0 + 0.6 * dehaze.max(-1.0),
            };
            q = std::array::from_fn(|c| (q[c] - air[c]) * left + air[c]);
        }
        if self.guide.is_some() || self.tone.any || !self.local.is_empty() {
            let own = brightness(q);
            // What surrounds it is as much brighter as it is itself.
            let shift = own - seen;
            let of = |[slope, height]: [f32; 2]| slope * seen + height;
            let (fine, coarse) = match self.guide {
                Some(_) => (of(around.fine), of(around.coarse)),
                None => (seen, seen),
            };
            raised += 0.8 * texture * (seen - fine) + 0.8 * clarity * (fine - coarse);
            let up = shift + self.raise[0] + raised + self.raise[1];
            let (own, surroundings) = (seen + up, coarse + up);
            raised += self.tone.raise(own, surroundings);
            let weights = if heavier.is_empty() {
                &weights[..]
            } else {
                &heavier[..]
            };
            for (l, by) in self.local.iter().zip(weights).filter(|(_, by)| **by > 0.0) {
                raised += by * l.tone.raise(own, surroundings);
            }
        }
        if let Some(at) = at.filter(|_| self.effects.has_vignette()) {
            let light = brightness(q) + self.raise[0] + raised + self.raise[1];
            let shown = at.shown.map(|v| v as f32);
            raised += self.effects.vignette(shown, light.exp2());
        }
        let creative = if raised == 0.0 { 1.0 } else { raised.exp2() };
        if let (Some(gains), Some(at)) = (self.gains, at) {
            let (_, _, w, h) = self.raw.active_area;
            let c = color::apply(&self.to_prophoto, q.map(|v| v * baseline));
            let [x, y] = at.source;
            let gain = gains.gain((y / f64::from(h)) as f32, (x / f64::from(w)) as f32, c);
            q = q.map(|v| v * gain);
        }
        let lift = baseline * self.lift;
        let out = match (&self.mapping, self.params.display) {
            (Some(mapping), _) => {
                let by = lift * creative * self.middle;
                mapping.map(self.coloured(q.map(|v| v * by)))
            }
            (None, Display::Linear) => self.coloured(q.map(|v| v * lift * creative)),
            (None, Display::Hdr(_)) => {
                let mut c = self.coloured(q.map(|v| v * lift * creative));
                if let Some(look) = self.look {
                    c = mapped(look, c);
                }
                let curve = self.tone_curve.as_deref();
                let toned = |v| curve.map_or(v, |curve| color::tone_at(curve, v));
                self.hdr.as_ref().map_or(c, |hdr| hdr.map(c, toned))
            }
            _ => {
                // The brightest there can be rolls off to white, channel by channel as
                // `Raw::develop` does it.
                let most = self.most();
                let top = most * lift;
                let rolled = q.map(|v| exposed(v * creative / most, top));
                let mut c = self.coloured(rolled);
                if let Some(look) = self.look {
                    c = mapped(look, c);
                }
                match &self.tone_curve {
                    Some(curve) => color::rgb_tone(curve, c),
                    None => c,
                }
            }
        };
        let weights = if heavier.is_empty() {
            &weights[..]
        } else {
            &heavier[..]
        };
        self.finished(out, (saturation, hue), weights, at)
    }

    /// [`Look::profiled`], and with other primaries where that is asked for.
    fn coloured(&self, q: [f32; 3]) -> [f32; 3] {
        let c = self.profiled(q);
        self.primaries.as_ref().map_or(c, |p| p.apply(c))
    }

    /// Balanced camera colour as linear ProPhoto, by the profile's matrix and map.
    fn profiled(&self, q: [f32; 3]) -> [f32; 3] {
        let c = color::apply(&self.to_prophoto, q);
        self.map.as_ref().map_or(c, |map| mapped(map, c))
    }

    /// The display's light through the curves and the colour controls, in the picture's space, by the
    /// local edits' own `saturation` and `hue` and the `weights` of their curves.
    fn finished(
        &self,
        mut c: [f32; 3],
        (saturation, hue): (f32, f32),
        weights: &[f32],
        at: Option<&Place>,
    ) -> [f32; 3] {
        let local = || {
            let curves = self.local.iter().zip(weights);
            curves.filter_map(|(l, by)| Some((l.curve.as_ref()?, *by)))
        };
        let curved = !self.curves.is_empty() || self.channels.iter().any(Option::is_some);
        if curved || local().next().is_some() {
            for (c, own) in c.iter_mut().zip(&self.channels) {
                let mut v = color::srgb_encode(c.clamp(0.0, 1.0));
                for curve in &self.curves {
                    v = curve.at(v);
                }
                if let Some(own) = own {
                    v = own.at(v);
                }
                for (curve, by) in local() {
                    v += by * (curve.at(v) - v);
                }
                // What is brighter than white stays as much brighter as it was.
                let over = self.hdr.as_ref().map_or(1.0, |_| c.max(1.0));
                *c = color::srgb_decode(v) * over;
            }
        }
        if !self.mixer.is_neutral() || saturation != 0.0 || hue != 0.0 {
            let own = color::apply(&self.to_srgb, c);
            c = color::apply(&self.from_srgb, self.mixer.apply(own, saturation, hue));
        }
        if let Some(lut) = &self.lut {
            c = lut.apply(c);
        }
        if let Some(at) = at.filter(|_| self.effects.has_grain()) {
            c = self.effects.grain(at.shown.map(|v| v as f32), c);
        }
        color::apply(&self.out, c)
    }
}

/// `c` through `map`, what is negative kept beside it.
fn mapped(map: &HueSatMap, c: [f32; 3]) -> [f32; 3] {
    let whole = map.apply(c.map(|v| v.max(0.0)));
    std::array::from_fn(|k| whole[k] + c[k].min(0.0))
}
