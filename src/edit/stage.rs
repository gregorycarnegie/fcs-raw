//! The last stages of a render, from the placed picture to finished 8-bit samples, given out as
//! numbers and a shader: for a program that has a graphics card do them.
//!
//! [`Editor::stage`] does all up to there, or finds it kept. A [`Stage`] then has four buffers of
//! numbers and the few the settings make. The four are large and change seldom, so each has a key:
//! while that is the same, so is the buffer. [`shader`] is WGSL for all of them, with this binding
//! group 0:
//!
//! | Binding | Holds | Access |
//! |---|---|---|
//! | 0 | [`Stage::light`], three numbers a pixel | `storage, read` |
//! | 1 | [`Stage::places`] | `storage, read` |
//! | 2 | [`Stage::weights`] | `storage, read` |
//! | 3 | [`Stage::around`] | `storage, read` |
//! | 4 | [`Stage::numbers`] | `storage, read` |
//! | 5 | The result: for each pixel red, green and blue from the lowest byte up, then 255; or of a [`Output::Light`], three 32-bit floats | `storage, read_write` |
//!
//! Its entry point is `main`, for workgroups of [`GROUP`] pixels each way. What the numbers mean is
//! between this version's shader and its numbers, and no promise. `fcs-raw-gpu` runs it with `wgpu`.
//!
//! The bytes are the picture. Light still has to go through [`Stage::rgb8`], [`Stage::rgb16`] or
//! [`Stage::rgbf32`], which sharpen it and encode it as the editor does.

use super::look::Look;
use super::mask::{Ready, SHAPE};
use super::{
    Block, Control, DevelopParams, Editor, Plan, Progress, ROWS, Sharpen, View, detail, look,
};
use crate::develop::color::Matrix;
use crate::develop::{CLIPPING, KNEE};
use crate::{ColorSpace, Error, Raw, Result, Rgb8, Rgb16, RgbF32};
use rayon::prelude::*;
use std::borrow::Borrow;
use std::sync::{Arc, Mutex};

/// Pixels across and down of a workgroup of [`shader`].
pub const GROUP: u32 = 8;

/// The numbers there always are, and how many of each. Those named `_AT` say where a table starts.
const LAYOUT: [(&str, usize); 51] = [
    ("WIDTH", 1),
    ("HEIGHT", 1),
    ("WEIGHTS", 1),
    ("SIDES", 2),
    ("PLACED", 1),
    ("GUIDED", 1),
    ("GUIDE_SIZE", 2),
    ("GUIDE_STEP", 1),
    ("AIR", 3),
    ("RATIO", 3),
    ("CLIPS", 3),
    ("HIGHLIGHTS", 1),
    ("LUMA", 3),
    ("TO_PROPHOTO", 9),
    ("TO_SRGB", 9),
    ("FROM_SRGB", 9),
    ("OUT", 9),
    ("LIFT", 1),
    ("RAISE", 1),
    ("MIDDLE", 1),
    ("PRESENCE", 3),
    ("TONED", 1),
    ("TONE_AT", 1),
    ("LOCALS", 1),
    ("LOCALS_AT", 1),
    ("RANGED", 1),
    ("DISPLAY", 1),
    ("MOST", 1),
    ("SIGMOID", 11),
    ("FILM", 2),
    ("DISPLAY_TO", 9),
    ("DISPLAY_BACK", 9),
    ("MAP", 5),
    ("LOOK", 5),
    ("TONE_CURVE_AT", 1),
    ("TONE_CURVE_LAST", 1),
    ("CURVES", 1),
    ("CURVES_AT", 1),
    ("CHANNELS_AT", 3),
    ("CURVED", 1),
    ("CURVE_LAST", 1),
    ("MIXES", 1),
    ("GRADES", 1),
    ("SATURATION", 1),
    ("VIBRANCE", 1),
    ("MIXER", 24),
    ("GRADING", 12),
    ("BALANCE", 1),
    ("LEVELS_AT", 1),
    ("LINEAR", 1),
    ("HDR", 5),
];

/// What [`shader`] makes of each pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Output {
    /// Finished 8-bit samples.
    Bytes,
    /// Linear light of the view's space, not clipped to it, for [`Stage`] to finish.
    Light,
}

/// Why there is no [`Stage`] of a render: [`Editor::render_rgb8`] and the others make it all the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Beyond {
    /// A setting that [`shader`] does not have, by its name for people.
    Setting(&'static str),
    /// Only as [`Output::Light`]: output sharpening and the HDR spaces.
    Bytes,
    /// The picture is too large for the editor to keep.
    Size,
}

impl std::fmt::Display for Beyond {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Setting(name) => write!(f, "{name} is not done on a graphics card"),
            Self::Bytes => f.write_str("the picture is not finished in bytes on a graphics card"),
            Self::Size => f.write_str("the picture is too large to keep"),
        }
    }
}

/// Numbers of a local edit.
const LOCAL: usize = 23;

/// The WGSL that does a [`Stage`].
pub fn shader() -> String {
    let mut out = String::new();
    let mut at = 0;
    for (name, count) in LAYOUT {
        out += &format!("const {name}: u32 = {at}u;\n");
        at += count;
    }
    out += &format!("const KNEE: f32 = {KNEE};\n");
    out += &format!(
        "const CLIPPING = vec2f({}, {});\n",
        CLIPPING[0], CLIPPING[1]
    );
    out += &format!("const LOCAL: u32 = {LOCAL}u;\n");
    out += &format!("const SHAPE: u32 = {SHAPE}u;\n");
    out += &format!("const TONE_LAST: f32 = {}.0;\n", super::tone::COUNT - 1);
    out += &format!("const TONE_SIZE: u32 = {}u;\n", super::tone::COUNT);
    out + include_str!("stage.wgsl")
}

/// The numbers of a [`Stage`] as they are gathered.
struct Numbers(Vec<f32>);

impl Numbers {
    fn new() -> Self {
        Self(vec![0.0; LAYOUT.iter().map(|(_, count)| count).sum()])
    }

    fn put(&mut self, name: &str, values: &[f32]) {
        let mut at = 0;
        for (own, count) in LAYOUT {
            if own == name {
                debug_assert_eq!(count, values.len(), "{name}");
                self.0[at..at + count].copy_from_slice(values);
                return;
            }
            at += count;
        }
        debug_assert!(false, "{name} has no place");
    }

    fn matrix(&mut self, name: &str, m: &Matrix) {
        self.put(name, m.as_flattened());
    }

    /// Adds a table, and says where it starts.
    fn table(&mut self, values: impl IntoIterator<Item = f32>) -> f32 {
        let at = self.0.len();
        self.0.extend(values);
        at as f32
    }
}

/// What is left to do of a render once its picture is placed. See the [module](self).
pub struct Stage<'a> {
    /// Of the pixels to make, which for output sharpening are more than the picture's.
    width: usize,
    height: usize,
    light: Arc<Block>,
    plan: Plan<'a>,
    look: Look<'a>,
    given: u64,
    origin: (usize, usize),
    levels: &'static [u8],
    placed: bool,
    output: Output,
    space: ColorSpace,
    /// The picture in what is made: left, top, width and height.
    inside: (usize, usize, usize, usize),
    sharp: Sharpen,
    /// How far that looks.
    reach: usize,
}

impl<R: Borrow<Raw>> Editor<R> {
    /// The picture of [`Editor::render_rgb8`] with all done but its last stages, or `None` if these
    /// have a part that only this crate can do: see [`Editor::stage_as`], which says which.
    pub fn stage<'a>(
        &'a self,
        params: &'a DevelopParams,
        view: &View,
        control: &Control,
    ) -> Result<Option<Stage<'a>>> {
        let stage = self.stage_as(params, view, control, Output::Bytes)?;
        Ok(stage.ok())
    }

    /// The picture of a render with all done but its last stages, for [`shader`] to give as `output`. If only
    /// this crate can do those, why: a gain table, a DNG's corrections after its lens's, a lookup table, black
    /// and white, other primaries, the effects, a local edit's curve, hue or detail, and pictures too large to
    /// keep; for [`Output::Bytes`] output sharpening and the HDR spaces too.
    pub fn stage_as<'a>(
        &'a self,
        params: &'a DevelopParams,
        view: &View,
        control: &Control,
        output: Output,
    ) -> Result<std::result::Result<Stage<'a>, Beyond>> {
        let raw = self.ready(params)?;
        let progress = Progress {
            control,
            latest: &self.latest,
            done: Mutex::new(0.0),
        };
        let _turn = self.turn(control);
        progress.check()?;
        let plan = self.plan(params, view);
        let (x, y, w, h) = plan.region(view)?;
        let guide = look::needs_guide(params, false).then(|| self.guide(&params.sensor));
        let look = Look::new(
            raw,
            self.given(plan.frame.size),
            params,
            guide,
            view.space,
            false,
        )?;
        let sharp = params.detail.output;
        let reach = detail::output_reach(sharp);
        let (left, top) = (x.min(reach), y.min(reach));
        let (inside, (fw, fh)) = ((left, top, w, h), plan.frame.size);
        let (xs, ys) = (
            x - left..(x + w + reach).min(fw),
            y - top..(y + h + reach).min(fh),
        );
        let (x, y, w, h) = (xs.start, ys.start, xs.len(), ys.len());
        if let Some(name) = look.beyond_a_shader() {
            return Ok(Err(Beyond::Setting(name)));
        }
        if output == Output::Bytes && (reach > 0 || view.space.is_hdr()) {
            return Ok(Err(Beyond::Bytes));
        }
        if w * h * size_of::<[f32; 3]>() > self.limit / 2 {
            return Ok(Err(Beyond::Size));
        }
        let light = match self.find(&plan.place, &xs, &ys) {
            Some(light) => light,
            None => {
                let light = Arc::new(self.placed(&plan, xs, ys, &progress, 0.9)?);
                self.keep(&plan.place, &light);
                light
            }
        };
        progress.check()?;
        Ok(Ok(Stage {
            width: w,
            height: h,
            placed: look.is_placed() || plan.lens.is_lit(),
            light,
            look,
            given: self.given,
            origin: (x, y),
            levels: super::levels(view.space),
            plan,
            output,
            space: view.space,
            inside,
            sharp,
            reach,
        }))
    }
}

impl Stage<'_> {
    /// How many pixels to make, across and down: the picture's, and with output sharpening those around it.
    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// The picture in 8 bits of the `light` that was made of it, as [`Editor::render_rgb8`] has it.
    pub fn rgb8(&self, light: Vec<[f32; 3]>) -> Result<Rgb8> {
        let pixels = match self.space.is_hdr() {
            true => {
                let level = |v: f32| (v * 255.0 + 0.5) as u8;
                self.finished(light, |p| self.space.encode_rgb(p).map(level))?
            }
            false => {
                let at =
                    |v: f32| (crate::develop::color::held(v, 0.0, 1.0) * 65535.0 + 0.5) as usize;
                self.finished(light, |p| p.map(|v| self.levels[at(v)]))?
            }
        };
        let (_, _, width, height) = self.inside;
        Ok(Rgb8 {
            width,
            height,
            pixels,
        })
    }

    /// The picture in 16 bits of the `light` that was made of it, as [`Editor::render_rgb16`] has it.
    pub fn rgb16(&self, light: Vec<[f32; 3]>) -> Result<Rgb16> {
        let level = |v: f32| (v * 65535.0 + 0.5) as u16;
        let pixels = self.finished(light, |p| self.space.encode_rgb(p).map(level))?;
        let (_, _, width, height) = self.inside;
        Ok(Rgb16 {
            width,
            height,
            pixels,
        })
    }

    /// The picture in floats of the `light` that was made of it, as [`Editor::render`] has it.
    pub fn rgbf32(&self, light: Vec<[f32; 3]>) -> Result<RgbF32> {
        let pixels = self.finished(light, |p| p)?;
        let (_, _, width, height) = self.inside;
        Ok(RgbF32 {
            width,
            height,
            pixels,
            space: self.space,
        })
    }

    /// `light` sharpened and as `level` has it, without what is around the picture.
    fn finished<T: Copy + Default + Send>(
        &self,
        light: Vec<[f32; 3]>,
        level: impl Fn([f32; 3]) -> [T; 3] + Sync,
    ) -> Result<Vec<T>> {
        if self.output != Output::Light || light.len() != self.width * self.height {
            let (n, w, h) = (light.len(), self.width, self.height);
            return Err(Error::Inconsistent(format!(
                "{n} pixels of light are not a stage's of {w} x {h}"
            )));
        }
        let (x, y, w, h) = self.inside;
        let mut out = vec![T::default(); w * h * 3];
        let mut all = Block::new(0..0, 0..0);
        (all.w, all.h, all.data) = (self.width, self.height, light);
        let bands = out.par_chunks_mut(w * 3 * ROWS).enumerate();
        bands.for_each(|(k, band)| {
            let (top, rows) = (y + k * ROWS, band.len() / (w * 3));
            let ys = top.saturating_sub(self.reach)..(top + rows + self.reach).min(self.height);
            let made;
            let (from, first) = match self.reach {
                0 => (&all, top),
                _ => {
                    let mut own = all.part(0..self.width, ys.clone());
                    detail::sharpen_output(&mut own.data, own.w, own.h, self.sharp);
                    made = own;
                    (&made, top - ys.start)
                }
            };
            let lines = from.data.chunks_exact(self.width).skip(first);
            for (row, line) in band.chunks_exact_mut(w * 3).zip(lines) {
                let row = row.as_chunks_mut::<3>().0;
                row.iter_mut()
                    .zip(&line[x..])
                    .for_each(|(o, p)| *o = level(*p));
            }
        });
        Ok(out)
    }

    /// Names [`Stage::light`]: no other has the same name, of other editors either.
    pub fn light_key(&self) -> String {
        let (x, y) = self.origin;
        let place = &self.plan.place;
        format!(
            "{} {place} {x} {y} {} {}",
            self.given, self.width, self.height
        )
    }

    /// The placed picture, row by row: balanced camera colour in linear light.
    pub fn light(&self) -> Vec<[f32; 3]> {
        let (x, y) = self.origin;
        let block = &self.light;
        let rows = (y..y + self.height).into_par_iter();
        let row = |y: usize| &block.data[(y - block.y) * block.w + x - block.x..][..self.width];
        rows.flat_map_iter(|y| row(y).iter().copied()).collect()
    }

    /// Names [`Stage::places`].
    pub fn places_key(&self) -> String {
        format!("{} {}", self.light_key(), self.placed)
    }

    /// Where each pixel is, five numbers a pixel: its place on the sensor, how much brighter the lens's
    /// corners are to be, and its place in the upright frame. A single number if nothing asks for it.
    pub fn places(&self) -> Vec<f32> {
        if !self.placed {
            return vec![0.0];
        }
        self.each(5, |at, out| {
            let [x, y] = at.source.map(|v| v as f32);
            let [across, down] = at.upright.map(|v| v as f32);
            out.copy_from_slice(&[x, y, at.gain, across, down]);
        })
    }

    /// Names [`Stage::weights`].
    pub fn weights_key(&self) -> String {
        let local = self.look.params.local.iter().zip(&self.look.local);
        let shapes = local.filter(|(_, own)| own.mask.numbers().is_none());
        let shapes: Vec<_> = shapes.map(|(edit, _)| &edit.mask.shapes).collect();
        let shapes = serde_json::to_string(&shapes).unwrap_or_default();
        format!("{} {shapes}", self.light_key())
    }

    /// How much of each local edit's shapes each pixel is in, for the edits with strokes and other
    /// programs' masks: those of a pixel together. A single number if there are none.
    pub fn weights(&self) -> Vec<f32> {
        let masks = self.look.local.iter().map(|l| &l.mask);
        let masks: Vec<&Ready> = masks.filter(|m| m.numbers().is_none()).collect();
        if masks.is_empty() {
            return vec![0.0];
        }
        self.each(masks.len(), |at, out| {
            let place = at.upright.map(|v| v as f32);
            for (out, mask) in out.iter_mut().zip(&masks) {
                *out = mask.place(place);
            }
        })
    }

    /// `count` numbers a pixel, by its place.
    fn each(&self, count: usize, of: impl Fn(&look::Place, &mut [f32]) + Sync) -> Vec<f32> {
        let mut out = vec![0.0; self.width * self.height * count];
        let rows = out.par_chunks_exact_mut(self.width * count).enumerate();
        rows.for_each(|(y, row)| {
            for (x, out) in row.chunks_exact_mut(count).enumerate() {
                of(&self.plan.at(self.origin.0 + x, self.origin.1 + y), out);
            }
        });
        out
    }

    /// Names [`Stage::around`].
    pub fn around_key(&self) -> String {
        let hot = self.plan.params.sensor.hot_pixels;
        format!("{} {} {hot}", self.given, self.look.guide.is_some())
    }

    /// What is known of each place's surroundings, eight numbers a place. A single number if nothing
    /// asks for them.
    pub fn around(&self) -> &[f32] {
        match &self.look.guide {
            Some(guide) => guide.numbers(),
            None => &[0.0],
        }
    }

    /// What the settings make.
    pub fn numbers(&self) -> Vec<f32> {
        let mut n = Numbers::new();
        n.put("WIDTH", &[self.width as f32]);
        n.put("HEIGHT", &[self.height as f32]);
        n.put("PLACED", &[f32::from(u8::from(self.placed))]);
        if let Some(guide) = &self.look.guide {
            let (w, h, step) = guide.size();
            n.put("GUIDED", &[1.0]);
            n.put("GUIDE_SIZE", &[w as f32, h as f32]);
            n.put("GUIDE_STEP", &[step as f32]);
            n.put("AIR", &guide.air);
        }
        self.look.numbers(&mut n);
        let levels = n.table(self.levels.iter().map(|&v| f32::from(v)));
        n.put("LEVELS_AT", &[levels]);
        let linear = self.output == Output::Light;
        n.put("LINEAR", &[f32::from(u8::from(linear))]);
        n.0
    }
}

impl Look<'_> {
    /// What it does that [`shader`] does not.
    fn beyond_a_shader(&self) -> Option<&'static str> {
        let p = self.params;
        let local = |of: fn(&super::look::Local, &DevelopParams) -> bool| {
            self.local.iter().any(|l| of(l, p))
        };
        let all = [
            (self.has_tables(), "a gain table or correction of a DNG's"),
            (self.primaries.is_some(), "calibration"),
            (self.lut.is_some(), "a lookup table"),
            (p.color.black_and_white.is_some(), "black and white"),
            (p.effects != Default::default(), "a vignette or grain"),
            (local(|l, _| l.curve.is_some()), "a local edit's curve"),
            (local(|l, _| l.edit.hue != 0.0), "a local edit's hue"),
            (
                local(|l, p| l.edit.detailed(p).is_some()),
                "a local edit's detail",
            ),
        ];
        all.into_iter().find(|(is, _)| *is).map(|(_, name)| name)
    }

    fn numbers(&self, n: &mut Numbers) {
        use super::params::Highlights;
        let flag = |v: bool| [f32::from(u8::from(v))];
        n.put("RATIO", &self.ratio);
        n.put("CLIPS", &self.clips);
        let highlights = match self.highlights {
            _ if !self.stops => 0.0,
            Highlights::Clip => 1.0,
            Highlights::Pixel => 2.0,
            Highlights::Spatial => 3.0,
        };
        n.put("HIGHLIGHTS", &[highlights]);
        n.put("LUMA", &self.luma);
        n.matrix("TO_PROPHOTO", &self.to_prophoto);
        n.matrix("TO_SRGB", &self.to_srgb);
        n.matrix("FROM_SRGB", &self.from_srgb);
        n.matrix("OUT", &self.out);
        n.put("LIFT", &[self.baseline * self.lift]);
        n.put("RAISE", &[self.raise[0] + self.raise[1]]);
        n.put("MIDDLE", &[self.middle]);
        let t = &self.params.tone;
        n.put("PRESENCE", &[t.texture, t.clarity, t.dehaze]);
        n.put("TONED", &flag(self.tone.any));
        let tone = n.table(self.tone.numbers());
        n.put("TONE_AT", &[tone]);

        let mut locals = Vec::new();
        let mut weights = 0;
        for l in &self.local {
            n.put("SIDES", &l.mask.sides());
            // Its shapes, or which of the weights is its own.
            let shapes = match l.mask.numbers() {
                Some(shapes) => [
                    n.table(shapes.iter().flatten().copied()),
                    shapes.len() as f32,
                    0.0,
                ],
                None => {
                    weights += 1;
                    [0.0, 0.0, weights as f32]
                }
            };
            let e = l.edit;
            let tone = n.table(l.tone.numbers());
            let (light, hue) = (&e.mask.luminance, &e.mask.hue);
            let light = light.map_or([0.0; 4], |r| [1.0, r.least, r.most, r.feather]);
            let hue = hue.map_or([0.0; 4], |r| [1.0, r.hue, r.width, r.feather]);
            let own = [
                e.exposure,
                e.saturation,
                e.tone.texture,
                e.tone.clarity,
                e.tone.dehaze,
            ];
            locals.extend(l.colour);
            locals.extend(own);
            locals.extend([f32::from(u8::from(e.mask.invert)), e.mask.amount]);
            locals.extend(light);
            locals.extend(hue);
            locals.extend([f32::from(u8::from(l.tone.any)), tone]);
            locals.extend(shapes);
        }
        n.put("WEIGHTS", &[weights as f32]);
        debug_assert_eq!(locals.len(), LOCAL * self.local.len());
        let ranged =
            |l: &super::look::Local| l.edit.mask.luminance.is_some() || l.edit.mask.hue.is_some();
        n.put("LOCALS", &[self.local.len() as f32]);
        n.put("RANGED", &flag(self.local.iter().any(ranged)));
        let locals = n.table(locals);
        n.put("LOCALS_AT", &[locals]);

        n.put("MOST", &[self.most()]);
        if let Some(hdr) = &self.hdr {
            n.put("HDR", &hdr.numbers());
        }
        super::tone::display_numbers(&self.mapping, self.params.display, |name, v| n.put(name, v));
        for (name, map) in [("MAP", self.map.as_ref()), ("LOOK", self.look)] {
            let Some(map) = map else { continue };
            let [h, s, v] = map.divisions.map(|v| v as f32);
            let at = n.table(map.entries.iter().flatten().copied());
            n.put(name, &[at, h, s, v, f32::from(u8::from(map.srgb_value))]);
        }
        if let Some(curve) = &self.tone_curve {
            let at = n.table(curve.iter().copied());
            n.put("TONE_CURVE_AT", &[at]);
            n.put("TONE_CURVE_LAST", &[(curve.len() - 1) as f32]);
        }
        let curved = !self.curves.is_empty() || self.channels.iter().any(Option::is_some);
        n.put("CURVED", &flag(curved));
        n.put("CURVE_LAST", &[super::curve::STEPS as f32]);
        n.put("CURVES", &[self.curves.len() as f32]);
        let at = n.table(self.curves.iter().flat_map(|c| c.0.iter().copied()));
        n.put("CURVES_AT", &[at]);
        let channels = self.channels.each_ref().map(|c| match c {
            Some(c) => n.table(c.0.iter().copied()),
            None => 0.0,
        });
        n.put("CHANNELS_AT", &channels);
        self.mixer.numbers(|name, v| n.put(name, v));
    }
}
