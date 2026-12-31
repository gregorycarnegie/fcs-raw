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
mod denoiser;
mod detail;
mod effects;
mod finders;
mod frame;
mod guide;
mod heal;
#[cfg(test)]
mod heal_tests;
mod hq;
mod look;
mod lut;
mod made_with;
mod mask;
mod mix;
mod noise;
mod optics;
mod params;
#[cfg(test)]
mod pins;
#[cfg(test)]
mod saved;
mod scopes;
#[cfg(test)]
mod scopes_tests;
mod sensor;
#[cfg(test)]
mod skin;
pub mod stage;
#[cfg(test)]
mod tests;
mod tone;
#[cfg(test)]
mod tools_tests;
mod white;

pub use crate::LensProfile;
pub use curve::Curve;
pub use denoiser::{Denoiser, DenoiserParams, NoisyTile};
pub use effects::{EffectParams, Grain, Vignette};
pub use heal::{Spot, Stroke};
pub use look::ProfileUsed;
pub use lut::{Lut, LutParams, LutSpace};
pub(crate) use made_with::Fingerprint;
pub use made_with::{Colors, Dependency, MadeWith, Problem, Resource, find_named};
pub use mask::{Alpha, HueRange, Join, Kind, LuminanceRange, Mask, Place, Shape};
pub use optics::{Projection, Shooting};
pub use params::{
    BlackAndWhite, Calibration, ColorParams, CurveParams, Demosaic, DetailParams, DevelopParams,
    Display, Filmic, FrameParams, Grading, HdrDisplay, Highlights, LocalEdit, Mix, OpticsParams,
    PARAMS_VERSION, ParametricCurve, Primary, Rendering, SensorParams, Sharpen, Tint, ToneParams,
};
#[cfg(feature = "icc")]
pub use scopes::Proof;
pub use scopes::Scopes;
pub use white::{WhiteBalance, as_shot, grey_card};

use crate::develop::color::held;
use crate::{ColorProfile, ColorSpace, Error, Raw, Result, Rgb8, Rgb16, RgbF32};
use detail::{Detail, Spare};
use frame::Frame;
use guide::Guide;
use look::Look;
use optics::Lens;
use rayon::prelude::*;
use sensor::{Block, Sensor};
use std::borrow::Borrow;
use std::ops::Range;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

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

/// How much of a local edit each pixel gets: see [`Editor::render_mask`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Coverage {
    /// Pixels to a row.
    pub width: usize,
    /// Rows.
    pub height: usize,
    /// One sample a pixel, row by row: 255 where the edit is whole.
    pub data: Vec<u8>,
}

/// A render's place among those of one [`Editor`]: see [`Editor::ticket`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket(u64);

/// For a program in another language to hold it as.
impl From<Ticket> for u64 {
    fn from(ticket: Ticket) -> Self {
        ticket.0
    }
}

/// A ticket that was a number. One that no editor gave out only ends the render it is given to.
impl From<u64> for Ticket {
    fn from(number: u64) -> Self {
        Self(number)
    }
}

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
    alphas: mask::Alphas,
    lut: Option<Lut>,
    /// Nothing of the editor's is half done while it is called.
    denoiser: AssertUnwindSafe<Option<Arc<dyn Denoiser>>>,
    limit: usize,
    kept: Mutex<Vec<(String, Arc<Block>)>>,
    guide: Mutex<Option<(bool, Arc<Guide>)>>,
    noise: OnceLock<detail::Noise>,
    spare: Mutex<Vec<Room>>,
    latest: AtomicU64,
    /// Held by the render with a ticket that is being made: see [`Editor::turn`].
    turn: Mutex<()>,
    /// Another number for every editor, and whenever it is given a lens, a mask or a
    /// denoiser: [`stage`]'s keys start with it.
    given: u64,
}

/// Whether `lut` is the one `params` name.
fn names_lut(params: &DevelopParams, lut: &Lut) -> bool {
    params
        .color
        .lut
        .as_ref()
        .is_some_and(|p| p.name == lut.name())
}

/// What `lut` or another named thing is to an edit that says `name`, by what was recorded of it.
fn named(name: &str, wanted: Option<&Resource>, given: Option<Resource>) -> Option<Problem> {
    match (wanted.filter(|w| w.name == name), given) {
        (_, None) => Some(Problem::Missing),
        (Some(w), Some(g)) if w.fingerprint != g.fingerprint => Some(Problem::Changed),
        _ => None,
    }
}

/// A number not given out before.
fn fresh() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Bytes of pictures an [`Editor`] keeps, unless it is told otherwise.
const LIMIT: usize = 512 << 20;

/// Rows of the result made together, and to a task.
const STRIP: usize = 512;
const ROWS: usize = 16;

/// Pixels to a side of what one task makes of the sensor's: a multiple of both filters' patterns.
const TILE: usize = 192;

/// The same where the detail of a small picture is seen to: with its room it stays in the processor's
/// own memory, which makes it several times as fast.
const FINE: usize = 128;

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

impl Control<'_> {
    fn check(&self, latest: &AtomicU64) -> Result<()> {
        let cancelled = self.cancel.is_some_and(|c| c.load(Ordering::Relaxed));
        let latest = latest.load(Ordering::Relaxed);
        match cancelled || self.ticket.is_some_and(|t| t.0 != latest) {
            true => Err(Error::Cancelled("render was cancelled".into())),
            false => Ok(()),
        }
    }
}

impl Progress<'_> {
    fn check(&self) -> Result<()> {
        self.control.check(self.latest)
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
    /// What names the sensor as it is, without its detail seen to but by a denoiser, the stages before place, and place.
    mosaic: String,
    plain: String,
    camera: String,
    place: String,
}

/// The 8-bit sample of each 65,535th of light in `space`: steps this fine are a twentieth of a
/// sample's apart where the curve is steepest.
fn levels(space: ColorSpace) -> &'static [u8] {
    static LEVELS: [OnceLock<Vec<u8>>; 3] = [const { OnceLock::new() }; 3];
    LEVELS[match space {
        ColorSpace::Srgb | ColorSpace::DisplayP3 => 0,
        ColorSpace::AdobeRgb => 1,
        _ => 2,
    }]
    .get_or_init(|| {
        let level = |i: u16| (space.encode(f32::from(i) / 65535.0) * 255.0 + 0.5) as u8;
        (0..=u16::MAX).map(level).collect()
    })
}

impl<R: Borrow<Raw>> Editor<R> {
    /// An editor of `raw`.
    pub fn new(raw: R) -> Self {
        Self {
            raw,
            profile: None,
            lens: None,
            alphas: Vec::new(),
            lut: None,
            denoiser: AssertUnwindSafe(None),
            limit: LIMIT,
            kept: Mutex::default(),
            guide: Mutex::default(),
            noise: OnceLock::new(),
            spare: Mutex::default(),
            latest: AtomicU64::new(0),
            turn: Mutex::default(),
            given: fresh(),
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
        self.given = fresh();
        self.clear();
        Ok(())
    }

    /// Gives the mask that edits call `name` ([`Kind::Alpha`]), in place of any it had by that name;
    /// `None` takes it away. It is not saved with an edit, only that it was used.
    pub fn set_alpha(&mut self, name: &str, alpha: Option<Alpha>) {
        self.given = fresh();
        self.alphas.retain(|(n, _)| n != name);
        self.alphas.extend(alpha.map(|a| (name.to_owned(), a)));
    }

    /// Gives the lookup table that edits name in [`ColorParams::lut`]. It is not saved with an edit, only
    /// which it was.
    pub fn set_lut(&mut self, lut: Option<Lut>) {
        self.lut = lut;
    }

    /// Gives the noise reduction that edits name in [`DetailParams::denoiser`]. It is not saved with an
    /// edit, only which it was.
    pub fn set_denoiser(&mut self, denoiser: Option<Arc<dyn Denoiser>>) -> Result<()> {
        if let Some(own) = &denoiser {
            denoiser::check(&**own)?;
        }
        self.denoiser = AssertUnwindSafe(denoiser);
        self.given = fresh();
        self.clear();
        Ok(())
    }

    /// The noise reduction given, if it is the one `params` name.
    fn denoiser_of(&self, params: &DevelopParams) -> Option<&dyn Denoiser> {
        let own = params.detail.denoiser.as_ref()?;
        self.denoiser.as_deref().filter(|d| d.name() == own.name)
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
        *self.spare.lock().unwrap_or_else(PoisonError::into_inner) = Vec::new();
    }

    /// Makes every earlier ticket out of date, which ends the renders they were given to: take
    /// one for each change of a setting, and only the newest is rendered to the end.
    pub fn ticket(&self) -> Ticket {
        Ticket(self.latest.fetch_add(1, Ordering::Relaxed) + 1)
    }

    /// [`Error::Cancelled`] if a render with `control` would be stopped now: for what a program does
    /// itself with a picture, such as finishing an [`Editor::stage`].
    pub fn check(&self, control: &Control) -> Result<()> {
        control.check(&self.latest)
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

    /// `params` with what this editor renders them by besides the photo: the profiles it was
    /// given and the colours that were looked up. Save these, for the edit to give the same
    /// picture elsewhere and in later releases, or an error. Settings that do so already keep the
    /// colours they were made with.
    pub fn recorded(&self, params: &DevelopParams) -> Result<DevelopParams> {
        params.check()?;
        let raw = self.raw();
        let used = look::profile_used(raw, self.profile.as_ref(), params)?;
        let profile = self.profile.as_ref().filter(|_| used.given);
        let lens = self.lens.as_ref().map(Resource::of_lens);
        let own = self.own_lens(params).map(Resource::of_lens);
        let lut = self.lut.as_ref().filter(|l| names_lut(params, l));
        let mut made_with = MadeWith {
            profile: profile.map(Resource::of_profile),
            file_lens: own.filter(|_| lens.is_none()),
            lens,
            colors: look::looked_up(raw, self.profile.as_ref(), params)?,
            alphas: self
                .alphas_of(params)
                .map(|(n, a)| Resource::of_alpha(n, a))
                .collect(),
            lut: lut.map(Resource::of_lut),
            lut_domain: lut.map(Lut::domain),
            denoiser: self.denoiser_of(params).map(Resource::of_denoiser),
        };
        // What the program said of their versions stays with them.
        if let Some(before) = &params.made_with {
            let pairs = [
                (&mut made_with.profile, &before.profile),
                (&mut made_with.lens, &before.lens),
                (&mut made_with.lut, &before.lut),
                (&mut made_with.denoiser, &before.denoiser),
            ];
            for (now, before) in pairs {
                if let (Some(now), Some(before)) = (now, before)
                    && now.fingerprint == before.fingerprint
                {
                    now.version.clone_from(&before.version);
                }
            }
        }
        Ok(DevelopParams {
            made_with: Some(made_with),
            ..params.clone()
        })
    }

    /// The file's own lens data, as far as `params` go by it.
    fn own_lens(&self, params: &DevelopParams) -> Option<&LensProfile> {
        let own = self.raw().lens.as_ref();
        own.filter(|l| params.optics.lens_data > 1 || l.name != crate::metadata::LENS_DATA_2)
    }

    /// What keeps this editor from rendering `params` as they were made; nothing for those that
    /// do not say ([`DevelopParams::made_with`]), but for a profile they name. A render with any
    /// of these is an error.
    pub fn problems(&self, params: &DevelopParams) -> Vec<Dependency> {
        let mut found = Vec::new();
        let made_with = params.made_with.as_ref();
        if let Some(name) = &params.profile {
            let named = |p: &&ColorProfile| p.name().unwrap_or_default() == name;
            let given = self.profile.as_ref().filter(named);
            let wanted = made_with.and_then(|m| m.profile.as_ref());
            let wrong = match (wanted.filter(|w| w.name == *name), given) {
                (_, None) => Some(Problem::Missing),
                (Some(w), Some(p)) if w.fingerprint != p.fingerprint() => Some(Problem::Changed),
                _ => None,
            };
            found.extend(wrong.map(|problem| Dependency::Profile(name.clone(), problem)));
        }
        let optics = &params.optics;
        if let Some(made_with) = made_with.filter(|_| optics.distortion || optics.vignetting) {
            let of = |lens: Option<&LensProfile>| lens.map(Resource::of_lens);
            let wrong = made_with::compared(made_with.lens.as_ref(), of(self.lens.as_ref()));
            // The file's own counts only where none is given.
            let wrong = wrong.or_else(|| match self.lens {
                Some(_) => None,
                None => {
                    made_with::compared(made_with.file_lens.as_ref(), of(self.own_lens(params)))
                }
            });
            found.extend(wrong.map(|(name, problem)| Dependency::Lens(name, problem)));
        }
        let recorded = made_with.map_or(&[][..], |m| &m.alphas);
        for name in params.alphas() {
            let given = self.alphas.iter().find(|(n, _)| n == name);
            let wanted = recorded.iter().find(|r| r.name == name);
            let problem = match (given, wanted) {
                (None, _) => Problem::Missing,
                (Some((_, a)), Some(w)) if a.fingerprint() != w.fingerprint => Problem::Changed,
                _ => continue,
            };
            found.push(Dependency::Alpha(name.to_owned(), problem));
        }
        if let Some(own) = &params.color.lut {
            let given = self.lut.as_ref().filter(|l| names_lut(params, l));
            let wanted = made_with.and_then(|m| m.lut.as_ref());
            let wrong = named(&own.name, wanted, given.map(Resource::of_lut));
            found.extend(wrong.map(|problem| Dependency::Lut(own.name.clone(), problem)));
        }
        if let Some(own) = &params.detail.denoiser {
            let given = self.denoiser_of(params).map(Resource::of_denoiser);
            let wanted = made_with.and_then(|m| m.denoiser.as_ref());
            let wrong = named(&own.name, wanted, given);
            found.extend(wrong.map(|problem| Dependency::Denoiser(own.name.clone(), problem)));
        }
        found
    }

    /// The masks given that `params` name.
    fn alphas_of(&self, params: &DevelopParams) -> impl Iterator<Item = &(String, Alpha)> {
        let names = params.alphas();
        self.alphas
            .iter()
            .filter(move |(n, _)| names.contains(&n.as_str()))
    }

    /// Refuses `params` that cannot be rendered as they were made.
    fn check_made_with(&self, params: &DevelopParams) -> Result<()> {
        let found = self.problems(params);
        if found.is_empty() {
            return Ok(());
        }
        let text: Vec<String> = found.iter().map(ToString::to_string).collect();
        Err(Error::Inconsistent(text.join("; ")))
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

    /// The photo's `regions`, such as faces, on the picture that `params` and `view` make: turned
    /// and cropped with it, without those whose middles are not in it, for
    /// [`Export::regions`](crate::export::Export::regions) or to draw them on it. They are taken to
    /// be placed on the picture without the lens's distortion, as on a camera's own.
    #[cfg(feature = "metadata")]
    pub fn regions(
        &self,
        params: &DevelopParams,
        view: &View,
        regions: &crate::metadata::Regions,
    ) -> Result<crate::metadata::Regions> {
        params.check()?;
        self.raw().check()?;
        let plan = self.plan(params, view);
        let (x, y, width, height) = plan.region(view)?;
        let frame = &plan.frame;
        let all = regions.upright(frame.orientation);
        Ok(all.moved((width as u32, height as u32), |[u, v]| {
            let at = frame.rendered([u * frame.upright[0], v * frame.upright[1]]);
            [
                (at[0] - x as f64) / width as f64,
                (at[1] - y as f64) / height as f64,
            ]
        }))
    }

    /// How much of [`DevelopParams::local`]'s edit `index` each pixel of `view` gets, 0 to 255, for a
    /// program to lay over the picture. By its shapes alone it takes no more than a look at each
    /// pixel's place; a range of brightness or hue takes the placed picture, which the next render
    /// uses again.
    pub fn render_mask(
        &self,
        params: &DevelopParams,
        index: usize,
        view: &View,
        control: &Control,
    ) -> Result<Coverage> {
        let raw = self.ready(params)?;
        let Some(local) = params.local.get(index) else {
            return Err(Error::Inconsistent(format!(
                "there is no local edit {index} among {}",
                params.local.len()
            )));
        };
        let progress = Progress {
            control,
            latest: &self.latest,
            done: Mutex::new(0.0),
        };
        let _turn = self.turn(control);
        progress.check()?;
        let plan = self.plan(params, view);
        let (x, y, width, height) = plan.region(view)?;
        let ranged = local.mask.luminance.is_some() || local.mask.hue.is_some();
        let guide = ranged && params.sensor.highlights == Highlights::Spatial;
        let guide = guide.then(|| self.guide(&params.sensor));
        let given = self.given(plan.frame.size);
        let look = Look::new(raw, given, params, guide, view.space, false)?;
        let mut data = vec![0; width * height];
        let level = |w: f32| (w.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        for (k, out) in data.chunks_mut(width * STRIP).enumerate() {
            let ys = y + k * STRIP..y + k * STRIP + out.len() / width;
            let part = out.len() as f32 / (width * height) as f32;
            let block = match ranged {
                true => Some(match self.find(&plan.place, &(x..x + width), &ys) {
                    Some(block) => block,
                    None => {
                        let made = self.placed(&plan, x..x + width, ys.clone(), &progress, part)?;
                        let made = Arc::new(made);
                        if made.h == height {
                            self.keep(&plan.place, &made);
                        }
                        made
                    }
                }),
                false => None,
            };
            let rows = out.par_chunks_mut(width).enumerate();
            rows.try_for_each_init(
                || vec![0.0; params.local.len()],
                |weights, (j, row)| {
                    progress.check()?;
                    let y = ys.start + j;
                    for (i, out) in row.iter_mut().enumerate() {
                        let at = plan.at(x + i, y);
                        *out = level(match &block {
                            Some(b) => {
                                let p = b.data[(y - b.y) * b.w + x + i - b.x];
                                look.weights(p, &at, weights);
                                weights[index]
                            }
                            None => look.weight_of(index, &at),
                        });
                    }
                    Ok::<_, Error>(())
                },
            )?;
        }
        Ok(Coverage {
            width,
            height,
            data,
        })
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
        let (width, height, pixels) = self.run(params, view, control, scene, None, |v| v)?;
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
        self.rgb8(params, view, control, None)
    }

    /// [`Editor::render_rgb8`], and in `clipped` which channels of each pixel the sensor clipped.
    fn rgb8(
        &self,
        params: &DevelopParams,
        view: &View,
        control: &Control,
        clipped: Option<&mut Vec<u8>>,
    ) -> Result<Rgb8> {
        if view.space.is_hdr() {
            let level = |v: f32| (v * 255.0 + 0.5) as u8;
            let encode = |p: [f32; 3]| view.space.encode_rgb(p).map(level);
            let (width, height, pixels) =
                self.run(params, view, control, false, clipped, encode)?;
            return Ok(Rgb8 {
                width,
                height,
                pixels,
            });
        }
        let levels = levels(view.space);
        let encode = |v: f32| levels[(held(v, 0.0, 1.0) * 65535.0 + 0.5) as usize];
        let (width, height, pixels) =
            self.run(params, view, control, false, clipped, |p| p.map(encode))?;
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
        let level = |v: f32| (v * 65535.0 + 0.5) as u16;
        let encode = |p: [f32; 3]| view.space.encode_rgb(p).map(level);
        let (width, height, pixels) = self.run(params, view, control, false, None, encode)?;
        Ok(Rgb16 {
            width,
            height,
            pixels,
        })
    }

    fn kept(&self) -> MutexGuard<'_, Vec<(String, Arc<Block>)>> {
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

    /// A picture of any content at `xs` and `ys`, in the room of one that has to be forgotten to
    /// keep it, if there is one: the system takes as long over new room as the making takes. Those
    /// that are `past` use go first.
    fn room(&self, xs: Range<usize>, ys: Range<usize>, past: impl Fn(&str) -> bool) -> Block {
        let pixels = xs.len() * ys.len();
        let need = pixels * size_of::<[f32; 3]>();
        let mut data = Vec::new();
        let mut kept = self.kept();
        let mut total: usize = kept.iter().map(|(_, b)| b.bytes()).sum();
        loop {
            let old = match kept.iter().position(|(key, _)| past(key)) {
                Some(i) => kept.remove(i).1,
                None if need <= self.limit && total + need > self.limit && !kept.is_empty() => {
                    kept.remove(0).1
                }
                None => break,
            };
            total -= old.bytes();
            if let Ok(old) = Arc::try_unwrap(old)
                && (pixels..=pixels * 2).contains(&old.data.capacity())
            {
                data = old.data;
            }
        }
        drop(kept);
        if data.is_empty() {
            return Block::new(xs, ys);
        }
        data.resize(pixels, [0.0; 3]);
        Block {
            x: xs.start,
            y: ys.start,
            w: xs.len(),
            h: ys.len(),
            data,
        }
    }

    fn guide(&self, params: &SensorParams) -> Arc<Guide> {
        let known = || self.guide.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, guide)) = known().as_ref().filter(|g| g.0 == params.hot_pixels) {
            return guide.clone();
        }
        // Not with the lock held: a thread that waits for its part of this may take up another
        // render, which would wait for the lock, and so for itself.
        let made = Arc::new(Guide::new(self.raw(), &Sensor::new(self.raw(), params)));
        *known() = Some((params.hot_pixels, made.clone()));
        made
    }

    fn plan<'a>(&self, params: &'a DevelopParams, view: &View) -> Plan<'a> {
        let raw = self.raw();
        let frame = Frame::new(raw, &params.frame, view.longest);
        let lens = Lens::new(
            raw,
            self.lens.as_ref().or(self.own_lens(params)),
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
        let mosaic = serde_json::to_string(&(&sensor, bin)).unwrap_or_default();
        let plain = match &detail.denoiser {
            None => mosaic.clone(),
            Some(own) => serde_json::to_string(&(&sensor, bin, own)).unwrap_or_default(),
        };
        let named = serde_json::to_string(&(detail, params.optics.defringe));
        let camera = format!("{plain} {}", named.unwrap_or_default());
        let named = serde_json::to_string(&(
            &params.frame,
            &params.optics,
            (&params.spots, &params.strokes),
            view.longest,
        ));
        let place = format!("placed {camera} {}", named.unwrap_or_default());
        Plan {
            params,
            frame,
            lens,
            bin,
            mosaic,
            plain,
            camera,
            place,
        }
    }

    /// Camera colour of the active area, `plan.bin` pixels each way made one, at `xs` and `ys` or
    /// more.
    fn camera(
        &self,
        plan: &Plan,
        (xs, ys): (Range<usize>, Range<usize>),
        progress: &Progress,
        share: f32,
    ) -> Result<Arc<Block>> {
        if let Some(block) = self.find(&plan.camera, &xs, &ys) {
            progress.add(share);
            return Ok(block);
        }
        let raw = self.raw();
        let (w, h) = Sensor::size(raw, plan.bin);
        let sensor = Sensor::new(raw, &plan.params.sensor);
        let noise = noise::balanced(*self.noise.get_or_init(|| noise::of(raw)), &sensor);
        let detail = Detail::new(
            &plan.params.detail,
            plan.params.optics.defringe,
            noise,
            raw.cfa.map(|cfa| cfa.size().0),
            plan.bin,
        );
        // Small enough, all of it serves the next region too, and what it is made of the next
        // setting for noise or sharpness.
        let denoiser = plan.params.detail.denoiser.as_ref();
        let denoiser = denoiser.filter(|d| d.amount > 0.0);
        let amount = denoiser.map_or(0.0, |d| d.amount);
        // Most of the time goes to it.
        let (first, share) = match denoiser {
            Some(_) => (share * 0.9, share * 0.1),
            None => (0.0, share),
        };
        let clean = |xs: Range<usize>, ys: Range<usize>| match denoiser {
            Some(_) => {
                let of = (&sensor, detail.noise(), (w, h));
                let block = self.denoised(plan, of, xs, ys, (progress, first))?;
                Ok::<_, Error>(Some(block))
            }
            None => Ok(None),
        };
        let read = |clean: &Option<Block>, tile: &mut Block, xs: Range<usize>, ys: Range<usize>| {
            let Some(clean) = clean else {
                *tile = sensor.rgb(plan.bin, xs, ys);
                return;
            };
            clean.copy(xs.clone(), ys.clone(), tile);
            if amount < 1.0 {
                let own = sensor.rgb(plan.bin, xs, ys).data;
                let both = tile.data.as_flattened_mut().iter_mut();
                both.zip(own.as_flattened())
                    .for_each(|(v, own)| *v = own + (*v - own) * amount);
            }
        };
        let own = Mutex::default();
        let all = || self.room(0..w, 0..h, |_| false);
        let block = if w * h * size_of::<[f32; 3]>() > self.limit / 3 {
            let reach = detail.reach();
            let wide = |r: &Range<usize>, most: usize| {
                r.start.saturating_sub(reach)..(r.end + reach).min(most)
            };
            let clean = clean(wide(&xs, w), wide(&ys, h))?;
            tiled(
                &detail,
                (w, h),
                Block::new(xs, ys),
                TILE,
                &|tile: &mut Block, xs, ys| read(&clean, tile, xs, ys),
                &own,
                (progress, share),
            )?
        } else if detail.reach() == 0 {
            let clean = clean(0..w, 0..h)?;
            let read = |tile: &mut Block, xs, ys| read(&clean, tile, xs, ys);
            tiled(&detail, (w, h), all(), TILE, &read, &own, (progress, share))?
        } else {
            // Of the settings for detail only the last one's is kept: what was placed of the
            // others is, and serves to go back to them.
            let before = format!("{} ", plan.plain);
            let past = |key: &str| key.starts_with(&before) && key != plan.camera;
            let plain = match self.find(&plan.plain, &xs, &ys) {
                Some(plain) => plain,
                None => {
                    let clean = clean(0..w, 0..h)?;
                    let made = tiled(
                        &detail.none(),
                        (w, h),
                        all(),
                        TILE,
                        &|tile: &mut Block, xs, ys| read(&clean, tile, xs, ys),
                        &own,
                        (progress, share),
                    )?;
                    let made = Arc::new(made);
                    self.keep(&plan.plain, &made);
                    made
                }
            };
            let from = |tile: &mut Block, xs, ys| plain.copy(xs, ys, tile);
            let made = tiled(
                &detail,
                (w, h),
                self.room(0..w, 0..h, past),
                FINE,
                &from,
                &self.spare,
                (progress, 0.0),
            )?;
            // What tiles are made in is an eighth of what pictures may take, at most.
            let room = 4 * size_of::<[f32; 3]>() * (FINE + 2 * detail.reach()).pow(2);
            let mut spare = self.spare.lock().unwrap_or_else(PoisonError::into_inner);
            spare.truncate(self.limit / 8 / room);
            made
        };
        let block = Arc::new(block);
        // Room is left beside it for what a preview makes of it.
        if block.bytes() <= self.limit / 4 * 3 {
            self.keep(&plan.camera, &block);
        }
        Ok(block)
    }

    /// What the denoiser `plan` names makes of the photo at `xs` and `ys`: whole squares of it are
    /// kept, for a photo too large to keep is asked for in parts.
    fn denoised(
        &self,
        plan: &Plan,
        (sensor, noise, whole): (&Sensor, detail::Noise, (usize, usize)),
        xs: Range<usize>,
        ys: Range<usize>,
        (progress, share): (&Progress, f32),
    ) -> Result<Block> {
        let Some(denoiser) = self.denoiser_of(plan.params) else {
            return Err(Error::Inconsistent("denoiser was not given".into()));
        };
        let size = denoiser.size();
        let within = |r: &Range<usize>| r.start / size..r.end.div_ceil(size);
        let (columns, rows) = (within(&xs), within(&ys));
        let part = share / (columns.len() * rows.len()).max(1) as f32;
        let mut block = Block::new(xs.clone(), ys.clone());
        // One after another, for it may use all the threads itself, or hold what only one can.
        for at in rows.flat_map(|row| columns.clone().map(move |column| (column, row))) {
            progress.check()?;
            let key = format!("denoised {at:?} {}", plan.mosaic);
            let inside =
                |i: usize, r: &Range<usize>| (i * size).max(r.start)..((i + 1) * size).min(r.end);
            let (across, down) = (inside(at.0, &xs), inside(at.1, &ys));
            let square = match self.find(&key, &across, &down) {
                Some(square) => square,
                None => {
                    let of = (plan.bin, noise);
                    let made = denoiser::square(denoiser, sensor, of, whole, at)?;
                    let made = Arc::new(made);
                    self.keep(&key, &made);
                    made
                }
            };
            for y in down {
                let to = (y - ys.start) * block.w + across.start - xs.start;
                let from = (y - square.y) * square.w + across.start - square.x;
                block.data[to..][..across.len()]
                    .copy_from_slice(&square.data[from..][..across.len()]);
            }
            progress.add(part);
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
        let near = (nearby(across, bin, w), nearby(down, bin, h));
        let from = self.camera(plan, near, progress, share * 0.8)?;
        let mut block = self.room(xs.clone(), ys.clone(), |_| false);
        let exact = frame.is_exact(lens) && plan.bin == 1;
        let sampler = Sampler::new(plan, (w, h), from);
        let places = sampler.places;
        let coloured = lens.is_coloured();
        let (fw, fh) = frame.size;
        let step = if fw.max(fh) >= BENT { NODES } else { 1 };
        let width = block.w.max(1);
        let part = share * 0.2 / block.h.div_ceil(ROWS).max(1) as f32;
        let within = |k: usize| (k as f64 + 0.5) / places as f64;
        let first = xs.start / step;
        let bands = block.data.par_chunks_mut(width * ROWS).enumerate();
        bands.try_for_each(|(k, band)| {
            progress.check()?;
            let mut nodes = Vec::new();
            for (y, row) in (ys.start + k * ROWS..).zip(band.chunks_exact_mut(width)) {
                if exact {
                    for (x, out) in xs.clone().zip(row) {
                        let at = frame.corrected(frame.upright(x as f64 + 0.5, y as f64 + 0.5));
                        *out = *sampler.get(at[0].floor() as isize, at[1].floor() as isize);
                    }
                    continue;
                }
                row.fill([0.0; 3]);
                for j in 0..places {
                    // Lenses and frames bend slowly: between places a few pixels apart, hardly
                    // at all. Counted from the picture's edge, so that a region
                    // has those of the whole.
                    nodes.clear();
                    nodes.extend((first..=xs.end / step + 1).map(|n| {
                        let upright = frame.upright((n * step) as f64, y as f64 + within(j));
                        let at = frame.corrected(upright);
                        match coloured {
                            true => [0, 1, 2].map(|c| sampler.own(lens.source(c, at))),
                            false => [sampler.own(lens.source(1, at)); 3],
                        }
                    }));
                    // Counted, for a division takes as long as looking a place up.
                    let (mut node, mut past) = (0, xs.start % step);
                    for out in &mut *row {
                        let [from, to] = [0, 1].map(|n| &nodes[node + n]);
                        for i in 0..places {
                            let t = (past as f64 + within(i)) / step as f64;
                            let at = |c: usize| {
                                let (from, to) = (from[c], to[c]);
                                [0, 1].map(|k| from[k] + (to[k] - from[k]) * t)
                            };
                            let p = match coloured {
                                true => [0, 1, 2].map(|c| sampler.sample_one(at(c), c)),
                                false => sampler.sample(at(1)),
                            };
                            (0..3).for_each(|c| out[c] += p[c]);
                        }
                        past += 1;
                        if past == step {
                            (node, past) = (node + 1, 0);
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
        self.heal(plan, &mut block, progress)?;
        Ok(block)
    }

    /// The picture, if it can be rendered by `params`.
    fn ready(&self, params: &DevelopParams) -> Result<&Raw> {
        params.check()?;
        self.check_made_with(params)?;
        let raw = self.raw();
        raw.check()?;
        let (_, _, w, h) = raw.crop;
        match w == 0 || h == 0 {
            true => Err(Error::Inconsistent("RAW image has an empty crop".into())),
            false => Ok(raw),
        }
    }

    /// What a [`Look`] is made with besides the picture, rendered at `size`.
    fn given(&self, size: (usize, usize)) -> look::Given<'_> {
        look::Given {
            profile: self.profile.as_ref(),
            alphas: &self.alphas,
            lut: self.lut.as_ref(),
            size,
        }
    }

    /// Has renders with tickets go one after the other: only the newest is wanted, and the one before
    /// it ends soon. Side by side, their work would queue for rayon's threads, and one that was overtaken
    /// would learn of it only when its turn came, seconds later. Rayon's own threads do their work
    /// themselves and must not wait: the render waited for may be on the same one.
    fn turn(&self, control: &Control) -> Option<MutexGuard<'_, ()>> {
        let waits = control.ticket.is_some() && rayon::current_thread_index().is_none();
        waits.then(|| self.turn.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Renders to samples made by `level` of each pixel's linear light, and to `clipped`, if there
    /// is one, which channels the sensor clipped: bits 0 to 2.
    fn run<T: Copy + Default + Send>(
        &self,
        params: &DevelopParams,
        view: &View,
        control: &Control,
        scene: bool,
        mut clipped: Option<&mut Vec<u8>>,
        level: impl Fn([f32; 3]) -> [T; 3] + Sync,
    ) -> Result<(usize, usize, Vec<T>)> {
        let raw = self.ready(params)?;
        let progress = Progress {
            control,
            latest: &self.latest,
            done: Mutex::new(0.0),
        };
        let _turn = self.turn(control);
        progress.check()?;
        let plan = self.plan(params, view);
        let (fw, fh) = plan.frame.size;
        let (x, y, w, h) = plan.region(view)?;
        let guide = look::needs_guide(params, scene).then(|| self.guide(&params.sensor));
        let look = Look::new(
            raw,
            self.given(plan.frame.size),
            params,
            guide,
            view.space,
            scene,
        )?;
        // The settings of each local edit that has detail of its own, for the whole picture.
        let own = params.local.iter().map(|l| l.detailed(params));
        let own: Vec<Option<DevelopParams>> = own.map(|p| p.filter(|_| !scene)).collect();
        let locals = own.iter().enumerate();
        let locals = locals.filter_map(|(i, own)| Some((i, self.plan(own.as_ref()?, view))));
        let locals: Vec<(usize, Plan)> = locals.collect();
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
        if let Some(clipped) = &mut clipped {
            **clipped = vec![0; w * h];
        }
        // Where each channel ends, as the samples are balanced; a resampled one a little below.
        let ends = Sensor::new(raw, &params.sensor).gains.map(|v| v * 0.998);
        for (k, out) in pixels.chunks_mut(w * 3 * strip).enumerate() {
            let rows = out.len() / (w * 3);
            let top = y + k * strip;
            let ys = wide(top, rows, fh);
            let share = 0.7 / strips / (1 + locals.len()) as f32;
            let made = |plan: &Plan| {
                if let Some(block) = self.find(&plan.place, &xs, &ys) {
                    progress.add(share);
                    return Ok(block);
                }
                let block = self.placed(plan, xs.clone(), ys.clone(), &progress, share)?;
                let block = Arc::new(block);
                if whole {
                    self.keep(&plan.place, &block);
                }
                Ok::<_, Error>(block)
            };
            let block = made(&plan)?;
            let others = locals.iter().map(|(i, plan)| Ok((*i, made(plan)?)));
            let others = others.collect::<Result<Vec<(usize, Arc<Block>)>>>()?;
            if let Some(clipped) = clipped.as_deref_mut().filter(|_| raw.floats.is_none()) {
                let from = (top - block.y) * block.w + x - block.x;
                let rows = clipped[k * strip * w..].par_chunks_mut(w).take(rows);
                rows.enumerate().for_each(|(j, row)| {
                    for (o, p) in row.iter_mut().zip(&block.data[from + j * block.w..]) {
                        *o = (0..3).map(|c| u8::from(p[c] >= ends[c]) << c).sum();
                    }
                });
            }
            let part = 0.3 / strips / rows.div_ceil(ROWS) as f32;
            let bands = out.par_chunks_mut(w * 3 * ROWS).enumerate();
            bands.try_for_each(|(k, band)| {
                progress.check()?;
                let rows = band.len() / (w * 3);
                let top = top + k * ROWS;
                let ys = wide(top, rows, fh);
                let mut own = block.part(xs.clone(), ys.clone());
                if !others.is_empty() {
                    let others: Vec<(usize, Block)> = others
                        .iter()
                        .map(|(i, b)| (*i, b.part(xs.clone(), ys.clone())))
                        .collect();
                    let mut weights = vec![0.0; params.local.len()];
                    for (i, p) in own.data.iter_mut().enumerate() {
                        let at = plan.at(xs.start + i % xs.len(), ys.start + i / xs.len());
                        look.weights(*p, &at, &mut weights);
                        let was = *p;
                        for (k, other) in &others {
                            let to = &other.data[i];
                            (0..3).for_each(|c| p[c] += weights[*k] * (to[c] - was[c]));
                        }
                    }
                }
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

/// Room for a tile and for what its noise is taken out in.
type Room = (Block, Spare);

/// Room borrowed for as long as this lives: getting it anew takes as long as using it.
struct Lent<'a> {
    from: &'a Mutex<Vec<Room>>,
    own: Room,
}

impl<'a> Lent<'a> {
    fn new(from: &'a Mutex<Vec<Room>>) -> Self {
        let own = from.lock().unwrap_or_else(PoisonError::into_inner).pop();
        Self {
            from,
            own: own.unwrap_or_default(),
        }
    }
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        let own = std::mem::take(&mut self.own);
        self.from
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(own);
    }
}

/// `block` made part of a picture `w` by `h`: what `from` gives, `size` pixels each way at a time, with
/// `detail` seen to.
fn tiled(
    detail: &Detail,
    (w, h): (usize, usize),
    mut block: Block,
    size: usize,
    from: &(impl Fn(&mut Block, Range<usize>, Range<usize>) + Sync),
    spares: &Mutex<Vec<Room>>,
    (progress, share): (&Progress, f32),
) -> Result<Block> {
    let reach = detail.reach();
    let (x0, y0, width) = (block.x, block.y, block.w);
    if block.data.is_empty() {
        return Ok(block);
    }
    // The rows of each tile, for it to be written to on its own.
    let across = width.div_ceil(size);
    let mut tiles: Vec<Vec<&mut [[f32; 3]]>> = Vec::new();
    tiles.resize_with(across * block.h.div_ceil(size), Vec::new);
    for (y, row) in block.data.chunks_exact_mut(width).enumerate() {
        for (x, part) in row.chunks_mut(size).enumerate() {
            tiles[y / size * across + x].push(part);
        }
    }
    let part = share / tiles.len() as f32;
    let tiles = tiles.into_par_iter().enumerate();
    tiles.try_for_each_init(
        || Lent::new(spares),
        |spare, (k, rows)| {
            progress.check()?;
            let (left, top) = (x0 + k % across * size, y0 + k / across * size);
            let (xs, ys) = (left..left + rows[0].len(), top..top + rows.len());
            let wide = |r: &Range<usize>, most: usize| {
                r.start.saturating_sub(reach)..(r.end + reach).min(most)
            };
            let (tile, spare) = &mut spare.own;
            from(tile, wide(&xs, w), wide(&ys, h));
            if reach > 0 {
                detail.apply(tile, spare);
            }
            for (y, row) in ys.zip(rows) {
                let at = (y - tile.y) * tile.w + left - tile.x;
                row.copy_from_slice(&tile.data[at..][..row.len()]);
            }
            progress.add(part);
            Ok::<_, Error>(())
        },
    )?;
    Ok(block)
}

/// The sensor's pixels, `bin` each way made one, that `r` in its own pixels may be sampled from: at
/// least one of the `most` there are.
fn nearby(r: Range<f64>, bin: f64, most: usize) -> Range<usize> {
    let least = ((r.start / bin).floor() - 2.0).max(0.0) as usize;
    let end = ((r.end / bin).ceil() + 2.0).max(0.0) as usize;
    least.min(most - 1)..end.min(most).max(least.min(most - 1) + 1)
}

/// Camera colour of part of the sensor, to look places up in.
struct Sampler {
    from: Arc<Block>,
    /// The size of all there is, `bin` pixels made one each way.
    whole: (usize, usize),
    bin: f64,
    /// Places to a rendered pixel each way: one smaller than the pixels there are is the mean of
    /// several.
    places: usize,
}

impl Sampler {
    fn new(plan: &Plan, whole: (usize, usize), from: Arc<Block>) -> Self {
        let bin = plan.bin as f64;
        let shrunk = 1.0 / (plan.frame.scale * bin);
        Self {
            from,
            whole,
            bin,
            places: (shrunk - 0.02).ceil().max(1.0) as usize,
        }
    }

    fn get(&self, x: isize, y: isize) -> &[f32; 3] {
        let from = &self.from;
        let x = (x.max(from.x as isize) as usize).min(from.x + from.w - 1) - from.x;
        let y = (y.max(from.y as isize) as usize).min(from.y + from.h - 1) - from.y;
        &from.data[y * from.w + x]
    }

    /// A place in the active area, in its pixels, among those there are.
    fn own(&self, at: [f64; 2]) -> [f64; 2] {
        let from = [self.from.x, self.from.y];
        [0, 1].map(|k| at[k] / self.bin - 0.5 - from[k] as f64)
    }

    /// What is at `at`, as [`Sampler::own`] gives it.
    fn sample(&self, at: [f64; 2]) -> [f32; 3] {
        self.mixed(at, |sum: &mut [f32; 3], p, by| {
            (0..3).for_each(|c| sum[c] += by * p[c])
        })
    }

    /// Channel `c` of what is at `at`.
    fn sample_one(&self, at: [f64; 2], c: usize) -> f32 {
        self.mixed(at, |sum: &mut f32, p, by| *sum += by * p[c])
    }

    fn mixed<T: Default>(&self, at: [f64; 2], add: impl Fn(&mut T, &[f32; 3], f32)) -> T {
        let from = &self.from;
        let mut sum = T::default();
        let [x, y] = at;
        // Pixels looked at before the one it is in, and after.
        let (before, after) = if self.places > 1 { (0, 1) } else { (1, 2) };
        let within =
            |v: f64, n: usize| v >= before as f64 && v < n as f64 - after as f64 && n < 1 << 31;
        if within(x, from.w) && within(y, from.h) {
            // Most are, and need no looking for the edges.
            let (x0, y0) = (x as i32 as usize, y as i32 as usize);
            let (fx, fy) = ((x - x0 as f64) as f32, (y - y0 as f64) as f32);
            let row = |j: usize| &from.data[(y0 + j - before) * from.w + x0 - before..];
            if self.places > 1 {
                let (gx, gy) = (1.0 - fx, 1.0 - fy);
                let (over, under) = (&row(0)[..2], &row(1)[..2]);
                add(&mut sum, &over[0], gx * gy);
                add(&mut sum, &over[1], fx * gy);
                add(&mut sum, &under[0], gx * fy);
                add(&mut sum, &under[1], fx * fy);
                return sum;
            }
            let (across, down) = (cubic(fx), cubic(fy));
            for (j, v) in down.iter().enumerate() {
                for (p, u) in row(j)[..4].iter().zip(across) {
                    add(&mut sum, p, u * v);
                }
            }
            return sum;
        }
        // Off the sensor there is nothing, nor at a place that is none.
        let (w, h) = self.whole;
        let inside = |v: f64, n: usize| v >= -1.5 && v <= n as f64 + 0.5;
        if !inside(x + from.x as f64, w) || !inside(y + from.y as f64, h) {
            return sum;
        }
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = ((x - x0) as f32, (y - y0) as f32);
        let (x0, y0) = (x0 as isize + from.x as isize, y0 as isize + from.y as isize);
        let (across, down) = if self.places > 1 {
            ([0.0, 1.0 - fx, fx, 0.0], [0.0, 1.0 - fy, fy, 0.0])
        } else {
            (cubic(fx), cubic(fy))
        };
        for (j, v) in down.iter().enumerate() {
            for (i, u) in across.iter().enumerate() {
                let from = self.get(x0 + i as isize - 1, y0 + j as isize - 1);
                add(&mut sum, from, u * v);
            }
        }
        sum
    }

    /// What is at `p` in the upright frame, in its pixels.
    fn at(&self, plan: &Plan, p: [f64; 2]) -> [f32; 3] {
        let at = plan.corrected(p);
        match plan.lens.is_coloured() {
            true => [0, 1, 2].map(|c| self.sample_one(self.own(plan.lens.source(c, at)), c)),
            false => self.sample(self.own(plan.lens.source(1, at))),
        }
    }
}

impl Plan<'_> {
    /// What of the picture `view` shows: where it starts and its size.
    fn region(&self, view: &View) -> Result<(usize, usize, usize, usize)> {
        let (fw, fh) = self.frame.size;
        let (x, y, w, h) = view.region.unwrap_or((0, 0, fw, fh));
        let inside =
            |at: usize, n: usize, of: usize| n > 0 && at.checked_add(n).is_some_and(|e| e <= of);
        match inside(x, w, fw) && inside(y, h, fh) {
            true => Ok((x, y, w, h)),
            false => Err(Error::Inconsistent(format!(
                "region {w}x{h} at ({x}, {y}) is not in the picture's {fw}x{fh}"
            ))),
        }
    }

    /// The place in the active area of one in the upright frame, both in pixels.
    fn corrected(&self, p: [f64; 2]) -> [f64; 2] {
        let size = self.frame.upright;
        self.frame.corrected([p[0] / size[0], p[1] / size[1]])
    }

    /// The pixels of the sensor's, `whole` of them, that lie among `places` in the upright frame.
    fn reached(
        &self,
        places: impl Iterator<Item = [f64; 2]>,
        whole: (usize, usize),
    ) -> (Range<usize>, Range<usize>) {
        let mut ends = [(); 2].map(|()| f64::INFINITY..f64::NEG_INFINITY);
        for p in places {
            for c in 0..3 {
                let at = self.lens.source(c, self.corrected(p));
                for (end, at) in ends.iter_mut().zip(at) {
                    *end = end.start.min(at)..end.end.max(at);
                }
            }
        }
        let bin = self.bin as f64;
        let [across, down] = ends;
        (nearby(across, bin, whole.0), nearby(down, bin, whole.1))
    }

    /// Where rendered pixel (`x`, `y`) is.
    fn at(&self, x: usize, y: usize) -> look::Place {
        let upright = self.frame.upright(x as f64 + 0.5, y as f64 + 0.5);
        let corrected = self.frame.corrected(upright);
        let source = self.lens.source(1, corrected);
        let (w, h) = self.frame.size;
        look::Place {
            upright,
            shown: [(x as f64 + 0.5) / w as f64, (y as f64 + 0.5) / h as f64],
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
