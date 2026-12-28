//! Editing: settings that are saved apart from the picture ([`DevelopParams`]), and an
//! [`Editor`] that renders a decoded [`Raw`] by them, whole, in part or small, without
//! changing it.
//!
//! ```no_run
//! use fcs_raw::edit::{Control, DevelopParams, Editor, View};
//! let raw = fcs_raw::decode(&std::fs::read("photo.dng")?)?;
//! let editor = Editor::new(&raw);
//! let mut params = DevelopParams::default();
//! params.exposure = 0.5;
//! let preview = editor.render_rgb8(&params, &View::fit(2048), &Control::default())?;
//! std::fs::write("photo.json", params.to_json())?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Stages
//!
//! A picture is made in stages, each kept until a setting that it or an earlier one depends on
//! changes:
//!
//! 1. *Sensor* ([`DevelopParams::sensor`], but for `highlights`): levels, the camera's own white
//!    balance, bad pixels, the demosaic. What the decoder did already is in
//!    [`Raw::corrected`](crate::Raw::corrected) and is not done again.
//! 2. *Detail* ([`DevelopParams::detail`], and `optics.defringe`): noise, fringes, capture
//!    sharpening.
//! 3. *Place* ([`DevelopParams::frame`], [`DevelopParams::optics`]): the lens's distortion and
//!    lateral colour, perspective, rotation, crop and size, all in one resampling.
//! 4. *Colour* (all the rest), worked out for every render: darkened corners, white balance,
//!    highlights, local edits, haze, exposure, tones, the profile, the display's range, curves,
//!    and colour.
//! 5. *Output*: sharpening for the size, the colour space and its transfer curve.
//!
//! # Range
//!
//! The scene's light is not clipped before the display mapping: colours outside a space are
//! below 0, and light above white above 1. [`Editor::render_linear`] stops there, where 1 is
//! what the sensor's first clipping channel saturates at, before the exposure. The one limit
//! is the sensor's own: samples of whole numbers end at [`Raw::white`](crate::Raw::white), past which
//! [`Highlights`] says what to do; those of a floating-point DNG are taken as they are, to
//! 65,536 times white. A sample that is not a number is black. A picture the camera finished
//! ([`Source`](crate::Source)) is edited as light too, though its tone curve is in it.

#[cfg(test)]
mod charts;
mod curve;
mod detail;
mod frame;
mod guide;
mod hq;
mod look;
mod mask;
mod mix;
mod noise;
mod optics;
mod params;
#[cfg(test)]
mod pins;
#[cfg(test)]
mod saved;
mod sensor;
#[cfg(test)]
mod tests;
mod tone;
mod white;

pub use crate::LensProfile;
pub use curve::Curve;
pub use look::ProfileUsed;
pub use mask::{HueRange, Join, Kind, LuminanceRange, Mask, Place, Shape};
pub use optics::Shooting;
pub use params::{
    ColorParams, CurveParams, Demosaic, DetailParams, DevelopParams, Display, Filmic, FrameParams,
    Grading, Highlights, LocalEdit, Mix, OpticsParams, PARAMS_VERSION, ParametricCurve, Rendering,
    SensorParams, Sharpen, Tint, ToneParams,
};
pub use white::{WhiteBalance, as_shot, grey_card};

use crate::develop::color::held;
use crate::{ColorProfile, ColorSpace, Error, Raw, Result, Rgb8, Rgb16, RgbF32};
use detail::Detail;
use frame::Frame;
use guide::Guide;
use look::Look;
use optics::Lens;
use rayon::prelude::*;
use sensor::{Block, Sensor};
use std::borrow::Borrow;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Which part of an edited picture to render, how large and in which colours.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct View {
    /// The most pixels to the whole picture's longer side; `None` for all there are. A picture is
    /// never made larger.
    pub longest: Option<usize>,
    /// The part to render, `x`, `y`, width and height in pixels of the whole at that size; `None`
    /// for all of it. It comes out as that part of the whole would.
    pub region: Option<(usize, usize, usize, usize)>,
    /// The colour space of the result.
    pub space: ColorSpace,
}

impl Default for View {
    fn default() -> Self {
        Self::full()
    }
}

impl View {
    /// All of the picture at its full size, in sRGB.
    pub fn full() -> Self {
        Self {
            longest: None,
            region: None,
            space: ColorSpace::Srgb,
        }
    }

    /// All of the picture, at most `longest` pixels to its longer side, in sRGB.
    pub fn fit(longest: usize) -> Self {
        Self {
            longest: Some(longest),
            ..Self::full()
        }
    }

    /// The part of this view at `region`.
    pub fn region(self, region: (usize, usize, usize, usize)) -> Self {
        Self {
            region: Some(region),
            ..self
        }
    }

    /// This view in `space`.
    pub fn space(self, space: ColorSpace) -> Self {
        Self { space, ..self }
    }
}

/// A render's place among those of one [`Editor`]: see [`Editor::ticket`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket(u64);

/// A way to stop a render and to hear how far it is.
#[derive(Clone, Copy, Default)]
#[non_exhaustive]
pub struct Control<'a> {
    /// Set to have the render end with [`Error::Cancelled`], a few milliseconds later.
    pub cancel: Option<&'a AtomicBool>,
    /// Told the part that is done, from 0 up to 1, from the thread that did it.
    pub progress: Option<&'a (dyn Fn(f32) + Sync)>,
    /// Ends the render as `cancel` does once a newer ticket is taken.
    pub ticket: Option<Ticket>,
}

impl<'a> Control<'a> {
    /// This, stopped by `cancel`.
    pub fn cancel(self, cancel: &'a AtomicBool) -> Self {
        Self {
            cancel: Some(cancel),
            ..self
        }
    }

    /// This, telling `progress` how far it is.
    pub fn progress(self, progress: &'a (dyn Fn(f32) + Sync)) -> Self {
        Self {
            progress: Some(progress),
            ..self
        }
    }

    /// This, given up when a newer ticket than `ticket` is taken.
    pub fn ticket(self, ticket: Ticket) -> Self {
        Self {
            ticket: Some(ticket),
            ..self
        }
    }
}

/// Renders one picture by any settings, keeping what the next render can use.
///
/// `R` is the picture: `&Raw`, or `Raw` or `Arc<Raw>` for an editor that outlives a scope. An
/// editor may be used from several threads at once. The work goes to rayon's current pool.
#[derive(Debug)]
pub struct Editor<R = Raw> {
    raw: R,
    profile: Option<ColorProfile>,
    lens: Option<LensProfile>,
    limit: usize,
    kept: Mutex<Vec<(String, Arc<Block>)>>,
    guide: Mutex<Option<(bool, Arc<Guide>)>>,
    noise: OnceLock<detail::Noise>,
    latest: AtomicU64,
}

/// Bytes of pictures an [`Editor`] keeps, unless it is told otherwise.
const LIMIT: usize = 512 << 20;

/// Rows of the result made together, and to a task.
const STRIP: usize = 512;
const ROWS: usize = 32;

/// Pixels to a side of what one task makes of the sensor's: a multiple of both filters' patterns.
const TILE: usize = 384;

/// Pixels between the places looked up in the lens's and the frame's curves, for pictures of
/// [`BENT`] or more to the longer side; between them they are taken to be straight.
const NODES: usize = 8;

/// From this size on that is about a hundredth of a pixel off at most, even for a fisheye.
const BENT: usize = 1024;

/// What is left to do of a render, told as it is done.
struct Progress<'a> {
    control: &'a Control<'a>,
    latest: &'a AtomicU64,
    done: Mutex<f32>,
}

impl Progress<'_> {
    fn check(&self) -> Result<()> {
        let cancelled = self
            .control
            .cancel
            .is_some_and(|c| c.load(Ordering::Relaxed));
        let latest = self.latest.load(Ordering::Relaxed);
        match cancelled || self.control.ticket.is_some_and(|t| t.0 != latest) {
            true => Err(Error::Cancelled("render was cancelled".into())),
            false => Ok(()),
        }
    }

    fn add(&self, part: f32) {
        if let Some(tell) = self.control.progress {
            // Held while it is told, so that it never hears of less than before.
            let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
            *done = (*done + part).min(1.0);
            tell(*done);
        }
    }
}

/// The settings one render is made by, made ready.
struct Plan<'a> {
    params: &'a DevelopParams,
    frame: Frame,
    lens: Lens,
    bin: usize,
    /// What names the stages before place, and place.
    camera: String,
    place: String,
}

impl<R: Borrow<Raw>> Editor<R> {
    /// An editor of `raw`.
    pub fn new(raw: R) -> Self {
        Self {
            raw,
            profile: None,
            lens: None,
            limit: LIMIT,
            kept: Mutex::default(),
            guide: Mutex::default(),
            noise: OnceLock::new(),
            latest: AtomicU64::new(0),
        }
    }

    /// The picture being edited.
    pub fn raw(&self) -> &Raw {
        self.raw.borrow()
    }

    /// Gives edits whose [`DevelopParams::profile`] names it a DCP profile. Refuses one made for
    /// another camera.
    pub fn set_profile(&mut self, profile: Option<ColorProfile>) -> Result<()> {
        if let Some(p) = profile.as_ref().filter(|p| !p.fits(self.raw())) {
            return Err(Error::Inconsistent(format!(
                "colour profile is for the camera {:?}",
                p.camera().unwrap_or_default()
            )));
        }
        self.profile = profile;
        Ok(())
    }

    /// Gives the lens's profile, to use in place of what the camera's own file says of the lens
    /// ([`Raw::lens`]). A DNG's corrections are part of its picture, and come before either.
    pub fn set_lens(&mut self, lens: Option<LensProfile>) -> Result<()> {
        if lens.as_ref().is_some_and(|l| !l.is_usable()) {
            return Err(Error::Inconsistent(
                "lens profile's tables do not describe a lens".into(),
            ));
        }
        self.lens = lens;
        self.clear();
        Ok(())
    }

    /// The most bytes of pictures to keep between renders: 512 MiB unless this is called. A
    /// full-size picture that does not fit is made a few hundred rows at a time instead.
    pub fn set_cache_limit(&mut self, bytes: usize) {
        self.limit = bytes;
        self.clear();
    }

    /// Bytes of pictures kept now.
    pub fn cached(&self) -> usize {
        self.kept().iter().map(|(_, b)| b.bytes()).sum()
    }

    /// Forgets what is kept.
    pub fn clear(&self) {
        self.kept().clear();
    }

    /// Makes every earlier ticket out of date, which ends the renders they were given to: take
    /// one for each change of a setting, and only the newest is rendered to the end.
    pub fn ticket(&self) -> Ticket {
        Ticket(self.latest.fetch_add(1, Ordering::Relaxed) + 1)
    }

    /// The size of the picture `params` make, at most `longest` pixels to its longer side.
    pub fn size(&self, params: &DevelopParams, longest: Option<usize>) -> Result<(usize, usize)> {
        params.check()?;
        self.raw().check()?;
        Ok(Frame::new(self.raw(), &params.frame, longest).size)
    }

    /// Whose colours `params` give the picture.
    pub fn profile_used(&self, params: &DevelopParams) -> Result<ProfileUsed> {
        params.check()?;
        look::profile_used(self.raw(), self.profile.as_ref(), params)
    }

    /// Where the place (`x`, `y`) of the picture `params` make, in fractions of it, is on the
    /// upright frame masks are placed in, in fractions of that. See [`FrameParams`].
    pub fn to_upright(&self, params: &DevelopParams, [x, y]: Place) -> Result<Place> {
        params.check()?;
        self.raw().check()?;
        let frame = Frame::new(self.raw(), &params.frame, None);
        let (w, h) = frame.size;
        let at = frame.upright(f64::from(x) * w as f64, f64::from(y) * h as f64);
        Ok(at.map(|v| v as f32))
    }

    /// The finished picture, upright, in linear light of the view's space, not clipped to it.
    pub fn render(&self, params: &DevelopParams, view: &View, control: &Control) -> Result<RgbF32> {
        self.floats(params, view, control, false)
    }

    /// The scene's light, upright: white balance, exposure, sensor, detail, lens and frame settings
    /// and the profile's colour applied, and nothing that is for a display or a taste: no local
    /// edits, tones, curves, look or roll-off, nor clipping. See the module's *Range*.
    pub fn render_linear(
        &self,
        params: &DevelopParams,
        view: &View,
        control: &Control,
    ) -> Result<RgbF32> {
        self.floats(params, view, control, true)
    }

    fn floats(
        &self,
        params: &DevelopParams,
        view: &View,
        control: &Control,
        scene: bool,
    ) -> Result<RgbF32> {
        let (width, height, pixels) = self.run(params, view, control, scene, |v| v)?;
        Ok(RgbF32 {
            width,
            height,
            pixels,
            space: view.space,
        })
    }

    /// [`Editor::render`] in 8-bit samples of the view's space.
    pub fn render_rgb8(
        &self,
        params: &DevelopParams,
        view: &View,
        control: &Control,
    ) -> Result<Rgb8> {
        // Even steps this fine are a twentieth of a level apart where the curve is steepest.
        static LEVELS: [OnceLock<Vec<u8>>; 3] = [const { OnceLock::new() }; 3];
        let space = view.space;
        let levels = LEVELS[match space {
            ColorSpace::Srgb | ColorSpace::DisplayP3 => 0,
            ColorSpace::AdobeRgb => 1,
            _ => 2,
        }]
        .get_or_init(|| {
            let level = |i: u16| (space.encode(f32::from(i) / 65535.0) * 255.0 + 0.5) as u8;
            (0..=u16::MAX).map(level).collect()
        });
        let encode = |v: f32| levels[(held(v, 0.0, 1.0) * 65535.0 + 0.5) as usize];
        let (width, height, pixels) = self.run(params, view, control, false, |p| p.map(encode))?;
        Ok(Rgb8 {
            width,
            height,
            pixels,
        })
    }

    /// [`Editor::render`] in 16-bit samples of the view's space.
    pub fn render_rgb16(
        &self,
        params: &DevelopParams,
        view: &View,
        control: &Control,
    ) -> Result<Rgb16> {
        let encode = |v: f32| (view.space.encode(held(v, 0.0, 1.0)) * 65535.0 + 0.5) as u16;
        let (width, height, pixels) = self.run(params, view, control, false, |p| p.map(encode))?;
        Ok(Rgb16 {
            width,
            height,
            pixels,
        })
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Vec<(String, Arc<Block>)>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The kept picture `key` names if it has `xs` and `ys`.
    fn find(&self, key: &str, xs: &Range<usize>, ys: &Range<usize>) -> Option<Arc<Block>> {
        let mut kept = self.kept();
        let i = kept.iter().position(|(k, b)| k == key && b.holds(xs, ys))?;
        // The last used is forgotten last.
        let found = kept.remove(i);
        let block = found.1.clone();
        kept.push(found);
        Some(block)
    }

    fn keep(&self, key: &str, block: &Arc<Block>) {
        let mut kept = self.kept();
        kept.retain(|(k, _)| k != key);
        kept.push((key.to_owned(), block.clone()));
        let mut total: usize = kept.iter().map(|(_, b)| b.bytes()).sum();
        while total > self.limit {
            total -= kept.remove(0).1.bytes();
        }
    }

    fn guide(&self, params: &SensorParams) -> Arc<Guide> {
        let mut guide = self.guide.lock().unwrap_or_else(PoisonError::into_inner);
        match &*guide {
            Some((mended, guide)) if *mended == params.hot_pixels => guide.clone(),
            _ => {
                let made = Arc::new(Guide::new(self.raw(), &Sensor::new(self.raw(), params)));
                *guide = Some((params.hot_pixels, made.clone()));
                made
            }
        }
    }

    fn plan<'a>(&self, params: &'a DevelopParams, view: &View) -> Plan<'a> {
        let raw = self.raw();
        let frame = Frame::new(raw, &params.frame, view.longest);
        let lens = Lens::new(
            raw,
            self.lens.as_ref().or(raw.lens.as_ref()),
            &params.optics,
        );
        // As many of the sensor's pixels to one as leave it no smaller than what is asked for.
        let step = Sensor::bin_step(raw);
        let (_, _, w, h) = raw.crop;
        let most = (w.min(h) as usize / 2).max(1);
        let bin = ((1.0 / frame.scale + 1e-6) as usize).min(most) / step * step;
        let bin = bin.max(1);
        // Highlights are the colour stage's, and output sharpening its own; the rest names what
        // is kept.
        let sensor = SensorParams {
            highlights: Highlights::default(),
            ..params.sensor.clone()
        };
        let detail = DetailParams {
            output: Sharpen::default(),
            ..params.detail.clone()
        };
        let named = serde_json::to_string(&(sensor, detail, params.optics.defringe, bin));
        let camera = named.unwrap_or_default();
        let named = serde_json::to_string(&(&params.frame, &params.optics, view.longest));
        let place = format!("{camera}{}", named.unwrap_or_default());
        Plan {
            params,
            frame,
            lens,
            bin,
            camera,
            place,
        }
    }

    /// Camera colour of the active area, `plan.bin` pixels each way made one, at `xs` and `ys` or
    /// more.
    fn camera(
        &self,
        plan: &Plan,
        xs: Range<usize>,
        ys: Range<usize>,
        progress: &Progress,
        share: f32,
    ) -> Result<Arc<Block>> {
        if let Some(block) = self.find(&plan.camera, &xs, &ys) {
            progress.add(share);
            return Ok(block);
        }
        let raw = self.raw();
        let (w, h) = Sensor::size(raw, plan.bin);
        // Small enough, all of it serves the next region too.
        let (xs, ys) = match w * h * size_of::<[f32; 3]>() <= self.limit / 4 {
            true => (0..w, 0..h),
            false => (xs, ys),
        };
        let sensor = Sensor::new(raw, &plan.params.sensor);
        let noise = noise::balanced(*self.noise.get_or_init(|| noise::of(raw)), &sensor);
        let detail = Detail::new(
            &plan.params.detail,
            plan.params.optics.defringe,
            noise,
            raw.cfa.map(|cfa| cfa.size().0),
            plan.bin,
        );
        let reach = detail.reach();
        let mut block = Block::new(xs.clone(), ys.clone());
        let width = block.w;
        if block.data.is_empty() {
            return Ok(Arc::new(block));
        }
        let part = share / block.h.div_ceil(TILE) as f32;
        let bands = block.data.par_chunks_mut(width * TILE).enumerate();
        bands.try_for_each(|(k, band)| {
            let top = ys.start + k * TILE;
            let ys = top..top + band.len() / width;
            let lefts: Vec<usize> = (0..width).step_by(TILE).collect();
            let tiles = lefts.par_iter().map(|&left| {
                progress.check()?;
                let xs = xs.start + left..xs.start + (left + TILE).min(width);
                if reach == 0 {
                    return Ok((left, sensor.rgb(plan.bin, xs, ys.clone())));
                }
                let wide = |r: &Range<usize>, most: usize| {
                    r.start.saturating_sub(reach)..(r.end + reach).min(most)
                };
                let mut tile = sensor.rgb(plan.bin, wide(&xs, w), wide(&ys, h));
                detail.apply(&mut tile);
                Ok((left, tile.part(xs, ys.clone())))
            });
            for (left, tile) in tiles.collect::<Result<Vec<_>>>()? {
                for (row, from) in band
                    .chunks_exact_mut(width)
                    .zip(tile.data.chunks_exact(tile.w))
                {
                    row[left..left + tile.w].copy_from_slice(from);
                }
            }
            progress.add(part);
            Ok::<_, Error>(())
        })?;
        let block = Arc::new(block);
        // Room is left beside it for what a preview makes of it.
        if block.bytes() <= self.limit / 4 * 3 {
            self.keep(&plan.camera, &block);
        }
        Ok(block)
    }

    /// Camera colour of the rendered picture's pixels at `xs` and `ys`.
    fn placed(
        &self,
        plan: &Plan,
        xs: Range<usize>,
        ys: Range<usize>,
        progress: &Progress,
        share: f32,
    ) -> Result<Block> {
        let (frame, lens) = (&plan.frame, &plan.lens);
        let bin = plan.bin as f64;
        let (w, h) = Sensor::size(self.raw(), plan.bin);
        let [across, down] = frame.reach(lens, xs.clone(), ys.clone());
        let near = |r: Range<f64>, most: usize| {
            let least = ((r.start / bin).floor() - 2.0).max(0.0) as usize;
            let end = ((r.end / bin).ceil() + 2.0).max(0.0) as usize;
            least.min(most - 1)..end.min(most).max(least.min(most - 1) + 1)
        };
        let from = self.camera(plan, near(across, w), near(down, h), progress, share * 0.8)?;
        let mut block = Block::new(xs.clone(), ys.clone());
        let exact = frame.is_exact(lens) && plan.bin == 1;
        // Smaller than the pixels there are, a pixel is the mean of several places.
        let shrunk = 1.0 / (frame.scale * bin);
        let places = (shrunk - 0.02).ceil().max(1.0) as usize;
        let coloured = lens.is_coloured();
        let (fw, fh) = frame.size;
        let step = if fw.max(fh) >= BENT { NODES } else { 1 };
        let get = |x: isize, y: isize| {
            let x = (x.max(from.x as isize) as usize).min(from.x + from.w - 1) - from.x;
            let y = (y.max(from.y as isize) as usize).min(from.y + from.h - 1) - from.y;
            &from.data[y * from.w + x]
        };
        let sample = |at: [f64; 2]| -> [f32; 3] {
            if !(at[0].is_finite() && at[1].is_finite()) {
                return [0.0; 3];
            }
            // Off the sensor there is nothing.
            if at[0] < -bin
                || at[1] < -bin
                || at[0] > (w as f64 + 1.0) * bin
                || at[1] > (h as f64 + 1.0) * bin
            {
                return [0.0; 3];
            }
            let (x, y) = (at[0] / bin - 0.5, at[1] / bin - 0.5);
            let (x0, y0) = (x.floor(), y.floor());
            let (fx, fy) = ((x - x0) as f32, (y - y0) as f32);
            let (x0, y0) = (x0 as isize, y0 as isize);
            let mut sum = [0.0f32; 3];
            let mut add = |p: &[f32; 3], by: f32| (0..3).for_each(|c| sum[c] += by * p[c]);
            if places > 1 {
                let (gx, gy) = (1.0 - fx, 1.0 - fy);
                add(get(x0, y0), gx * gy);
                add(get(x0 + 1, y0), fx * gy);
                add(get(x0, y0 + 1), gx * fy);
                add(get(x0 + 1, y0 + 1), fx * fy);
                return sum;
            }
            let (across, down) = (cubic(fx), cubic(fy));
            for (j, v) in down.iter().enumerate() {
                for (i, u) in across.iter().enumerate() {
                    add(get(x0 + i as isize - 1, y0 + j as isize - 1), u * v);
                }
            }
            sum
        };
        let width = block.w.max(1);
        let part = share * 0.2 / block.h.div_ceil(ROWS).max(1) as f32;
        let bands = block.data.par_chunks_mut(width * ROWS).enumerate();
        bands.try_for_each(|(k, band)| {
            progress.check()?;
            let mut nodes = Vec::new();
            for (y, row) in (ys.start + k * ROWS..).zip(band.chunks_exact_mut(width)) {
                if exact {
                    for (x, out) in xs.clone().zip(row) {
                        let at = frame.corrected(frame.upright(x as f64 + 0.5, y as f64 + 0.5));
                        *out = *get(at[0].floor() as isize, at[1].floor() as isize);
                    }
                    continue;
                }
                let within = |k: usize| (k as f64 + 0.5) / places as f64;
                for j in 0..places {
                    // Lenses and frames bend slowly: between places a few pixels apart, hardly
                    // at all. Counted from the picture's edge, so that a region
                    // has those of the whole.
                    let first = xs.start / step;
                    nodes.clear();
                    nodes.extend((first..=xs.end / step + 1).map(|n| {
                        let upright = frame.upright((n * step) as f64, y as f64 + within(j));
                        let at = frame.corrected(upright);
                        match coloured {
                            true => [0, 1, 2].map(|c| lens.source(c, at)),
                            false => [lens.source(1, at); 3],
                        }
                    }));
                    for (x, out) in xs.clone().zip(&mut *row) {
                        let [from, to] = [0, 1].map(|n| &nodes[x / step - first + n]);
                        for i in 0..places {
                            let t = ((x % step) as f64 + within(i)) / step as f64;
                            let at = |c: usize| {
                                let (from, to) = (from[c], to[c]);
                                [0, 1].map(|k| from[k] + (to[k] - from[k]) * t)
                            };
                            let p = match coloured {
                                true => [0, 1, 2].map(|c| sample(at(c))[c]),
                                false => sample(at(1)),
                            };
                            (0..3).for_each(|c| out[c] += p[c]);
                        }
                    }
                }
                for out in row {
                    *out = out.map(|v| v / (places * places) as f32);
                }
            }
            progress.add(part);
            Ok::<_, Error>(())
        })?;
        Ok(block)
    }

    /// Renders to samples made by `level` of each pixel's linear light.
    fn run<T: Copy + Default + Send>(
        &self,
        params: &DevelopParams,
        view: &View,
        control: &Control,
        scene: bool,
        level: impl Fn([f32; 3]) -> [T; 3] + Sync,
    ) -> Result<(usize, usize, Vec<T>)> {
        params.check()?;
        let raw = self.raw();
        raw.check()?;
        let (_, _, w, h) = raw.crop;
        if w == 0 || h == 0 {
            return Err(Error::Inconsistent("RAW image has an empty crop".into()));
        }
        let progress = Progress {
            control,
            latest: &self.latest,
            done: Mutex::new(0.0),
        };
        progress.check()?;
        let plan = self.plan(params, view);
        let (fw, fh) = plan.frame.size;
        let (x, y, w, h) = view.region.unwrap_or((0, 0, fw, fh));
        let inside =
            |at: usize, n: usize, of: usize| n > 0 && at.checked_add(n).is_some_and(|e| e <= of);
        if !inside(x, w, fw) || !inside(y, h, fh) {
            return Err(Error::Inconsistent(format!(
                "region {w}x{h} at ({x}, {y}) is not in the picture's {fw}x{fh}"
            )));
        }
        let guide = look::needs_guide(params, scene).then(|| self.guide(&params.sensor));
        let look = Look::new(
            raw,
            self.profile.as_ref(),
            params,
            guide.as_deref(),
            view.space,
            scene,
        )?;
        let sharp = params.detail.output;
        let reach = if scene {
            0
        } else {
            detail::output_reach(sharp)
        };
        let wide =
            |at: usize, n: usize, of: usize| at.saturating_sub(reach)..(at + n + reach).min(of);
        let xs = wide(x, w, fw);
        // What can be kept is made whole; else a strip at a time, forgotten after it.
        let whole = w * (h + 2 * reach) * size_of::<[f32; 3]>() <= self.limit / 2;
        let strip = if whole { h } else { STRIP };
        let placed = look.is_placed() || plan.lens.is_lit();
        let mut pixels = vec![T::default(); w * h * 3];
        let strips = h.div_ceil(strip) as f32;
        for (k, out) in pixels.chunks_mut(w * 3 * strip).enumerate() {
            let rows = out.len() / (w * 3);
            let top = y + k * strip;
            let ys = wide(top, rows, fh);
            let share = 0.7 / strips;
            let block = match self.find(&plan.place, &xs, &ys) {
                Some(block) => {
                    progress.add(share);
                    block
                }
                None => {
                    let block = self.placed(&plan, xs.clone(), ys.clone(), &progress, share)?;
                    let block = Arc::new(block);
                    if whole {
                        self.keep(&plan.place, &block);
                    }
                    block
                }
            };
            let part = 0.3 / strips / rows.div_ceil(ROWS) as f32;
            let bands = out.par_chunks_mut(w * 3 * ROWS).enumerate();
            bands.try_for_each(|(k, band)| {
                progress.check()?;
                let rows = band.len() / (w * 3);
                let top = top + k * ROWS;
                let ys = wide(top, rows, fh);
                let mut own = block.part(xs.clone(), ys.clone());
                for (y, row) in ys.clone().zip(own.data.chunks_exact_mut(xs.len())) {
                    for (x, p) in xs.clone().zip(row) {
                        *p = match placed {
                            true => look.pixel(*p, Some(&plan.at(x, y))),
                            false => look.pixel(*p, None),
                        };
                    }
                }
                if reach > 0 {
                    detail::sharpen_output(&mut own.data, own.w, own.h, sharp);
                }
                let rows = band.chunks_exact_mut(w * 3);
                for (row, from) in rows.zip(own.data.chunks_exact(own.w).skip(top - ys.start)) {
                    let from = &from[x - xs.start..][..w];
                    for (o, p) in row.as_chunks_mut::<3>().0.iter_mut().zip(from) {
                        *o = level(*p);
                    }
                }
                progress.add(part);
                Ok::<_, Error>(())
            })?;
        }
        if let Some(tell) = control.progress {
            tell(1.0);
        }
        Ok((w, h, pixels))
    }
}

impl Plan<'_> {
    /// Where rendered pixel (`x`, `y`) is.
    fn at(&self, x: usize, y: usize) -> look::Place {
        let upright = self.frame.upright(x as f64 + 0.5, y as f64 + 0.5);
        let corrected = self.frame.corrected(upright);
        let source = self.lens.source(1, corrected);
        look::Place {
            upright,
            corrected,
            source,
            gain: self.lens.gain(source),
        }
    }
}

/// Catmull and Rom's weights of the four samples around a place `t` past the second.
fn cubic(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [
        (-t3 + 2.0 * t2 - t) / 2.0,
        (3.0 * t3 - 5.0 * t2 + 2.0) / 2.0,
        (-3.0 * t3 + 4.0 * t2 + t) / 2.0,
        (t3 - t2) / 2.0,
    ]
}

impl Raw {
    /// The scene's light in `space`: linear, not toned, rolled off or clipped, with the default
    /// crop, not oriented (as [`Raw::develop`]). 1 is where the sensor's first channel clips, times
    /// two to [`Raw::exposure`]. [`Raw::recover_highlights`] makes up channels past that, and otherwise
    /// each ends there, but for a floating-point file's.
    ///
    /// The same as [`Editor::render_linear`](crate::edit::Editor::render_linear) by default settings;
    /// use an [`Editor`](crate::edit::Editor) to choose others.
    pub fn render_linear(&self, space: ColorSpace) -> Result<RgbF32> {
        let mut params = DevelopParams::default();
        params.frame.orientation = Some(1);
        if self.recover_highlights {
            params.sensor.highlights = Highlights::Pixel;
        }
        let view = View::full().space(space);
        Editor::new(self).render_linear(&params, &view, &Control::default())
    }
}
