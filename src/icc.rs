//! ICC profiles: a finished picture in the colours of one display or printer, as it would look
//! printed (a soft proof), and which of its colours a device cannot show.
//!
//! Pictures go through linear light under D50, in floats, so colours are clipped once, at the
//! device. `moxcms` reads the profiles and works through their curves, matrices and tables,
//! version 2's and 4's.

use crate::develop::color::{self, Matrix};
use crate::{ColorSpace, Error, Result, RgbF32};
use moxcms::{
    ColorProfile, DataColorSpace, Layout, LocalizableString, LutWarehouse, MatrixCoefficients,
    ProfileClass, ProfileText, ProfileVersion, RenderingIntent, ToneReprCurve,
    TransformF32Executor, TransformOptions, XyY, Xyzd,
};
use rayon::prelude::*;
use std::sync::Arc;

/// An ICC profile of a display, a printer or a colour space.
#[derive(Clone, Debug)]
pub struct IccProfile {
    profile: ColorProfile,
    bytes: Vec<u8>,
}

/// What to give up where a device cannot show every colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Intent {
    /// As the maker of the profile thinks looks best, which may move every colour.
    Perceptual,
    /// Colours the device has are exact, seen from its own white; the others are clipped.
    #[default]
    Relative,
    /// Strong colours stay strong, for charts.
    Saturation,
    /// Colours are exact whatever the device's white is: a paper's tint is made up for.
    Absolute,
}

impl From<Intent> for RenderingIntent {
    fn from(intent: Intent) -> Self {
        match intent {
            Intent::Perceptual => Self::Perceptual,
            // The absolute one is the relative one with the whites put back, which
            // [`Way::new`] does.
            Intent::Relative | Intent::Absolute => Self::RelativeColorimetric,
            Intent::Saturation => Self::Saturation,
        }
    }
}

fn unusable(e: moxcms::CmsError) -> Error {
    Error::Unsupported(format!("ICC profile cannot be used: {e}"))
}

impl IccProfile {
    /// The profile in `bytes`: an .icc or .icm file, or one from a picture.
    pub fn new(bytes: &[u8]) -> Result<Self> {
        let mut profile = ColorProfile::new_from_slice(bytes)
            .map_err(|e| Error::Damaged(format!("not an ICC profile: {e}")))?;
        let p = &mut profile;
        let curves = [&p.red_trc, &p.green_trc, &p.blue_trc, &p.gray_trc];
        if curves.into_iter().flatten().any(is_mostly_clipped) {
            return Err("ICC profile's tone curve describes no device".into());
        }
        let tables = [
            &mut p.lut_a_to_b_perceptual,
            &mut p.lut_a_to_b_colorimetric,
            &mut p.lut_a_to_b_saturation,
            &mut p.lut_b_to_a_perceptual,
            &mut p.lut_b_to_a_colorimetric,
            &mut p.lut_b_to_a_saturation,
        ];
        for (i, table) in tables.into_iter().enumerate() {
            // Some leave out curves that do nothing, which `moxcms` asks for.
            if let Some(LutWarehouse::Multidimensional(table)) = table
                && table.clut.is_some()
                && table.a_curves.is_empty()
            {
                let device = match i < 3 {
                    true => table.num_input_channels,
                    false => table.num_output_channels,
                };
                table.a_curves = vec![ToneReprCurve::Lut(vec![]); device.into()];
            }
        }
        let bytes = bytes.to_vec();
        Ok(Self { profile, bytes })
    }

    /// The profile that describes pictures of `space`, to go with them.
    pub fn of(space: ColorSpace) -> Self {
        Self::made(space_profile(space))
    }

    /// The profile of linear light of `space`'s primaries.
    #[cfg(feature = "export")]
    pub(crate) fn linear(space: ColorSpace) -> Self {
        let mut profile = space_profile(space);
        let light = Some(ToneReprCurve::Parametric(vec![1.0]));
        profile.red_trc = light.clone();
        profile.green_trc = light.clone();
        profile.blue_trc = light;
        // Where that names a curve, it is not this one.
        profile.cicp = None;
        if let Some(ProfileText::Localizable(all)) = &mut profile.description {
            let named = |name: &str| match name.starts_with("Linear") || space.is_linear() {
                true => name.to_owned(),
                false => format!("Linear {name}"),
            };
            all.iter_mut().for_each(|one| one.value = named(&one.value));
        }
        Self::made(profile)
    }

    fn made(profile: ColorProfile) -> Self {
        // Only curves and matrices of our own making.
        let bytes = profile.encode().unwrap_or_default();
        Self { profile, bytes }
    }

    /// The profile as a file.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The profile's name for itself.
    pub fn name(&self) -> Option<&str> {
        match self.profile.description.as_ref()? {
            ProfileText::PlainString(text) => Some(text),
            ProfileText::Localizable(all) => all.first().map(|one| one.value.as_str()),
            ProfileText::Description(one) => Some(&one.ascii_string),
        }
    }

    /// Samples to a pixel of the device: 1 for grey, 3 for red, green and blue, 4 for inks.
    pub fn channels(&self) -> usize {
        self.layout().map_or(0, Layout::channels)
    }

    fn layout(&self) -> Result<Layout> {
        match self.profile.color_space {
            DataColorSpace::Gray => Ok(Layout::Gray),
            DataColorSpace::Rgb => Ok(Layout::Rgb),
            DataColorSpace::Cmyk => Ok(Layout::Rgba),
            other => Err(Error::Unsupported(format!(
                "ICC profiles of {other:?} devices are not supported"
            ))),
        }
    }

    /// The white of its paper or screen, where D50 is the profile's own.
    fn white(&self) -> [f32; 3] {
        // A version 2 display's is the screen's before it was adapted to D50.
        let adapted = self.profile.profile_class != ProfileClass::DisplayDevice
            || self.profile.version() >= ProfileVersion::V4_0;
        match self.profile.media_white_point.filter(|_| adapted) {
            Some(w) if w.x > 0.0 && w.y > 0.0 && w.z > 0.0 => [w.x as f32, w.y as f32, w.z as f32],
            _ => color::D50,
        }
    }
}

/// Whether a curve gives nothing, or the most there is, for much of what it is given. No device's
/// does, and `moxcms` takes seconds to turn one round.
fn is_mostly_clipped(curve: &ToneReprCurve) -> bool {
    match curve {
        ToneReprCurve::Lut(table) => {
            let most = (table.len() / 4).min(2048);
            let dark = table.iter().take_while(|v| **v == 0).count();
            let full = table.iter().rev().take_while(|v| **v == u16::MAX).count();
            // Short ones cost nothing.
            table.len() > 1024 && dark.max(full) > most
        }
        ToneReprCurve::Parametric(p) => {
            let p = |i: usize| p.get(i).copied();
            let (g, a, b) = (
                p(0).unwrap_or(1.0),
                p(1).unwrap_or(1.0),
                p(2).unwrap_or(0.0),
            );
            let at = |x: f32| {
                // Below the break: nothing, a constant (three numbers and one) or a line.
                let (from, below) = match (p(3), p(4)) {
                    (None, _) => (-b / a, 0.0),
                    (Some(c), None) => (-b / a, c),
                    (Some(c), Some(d)) => (d, c * x + p(6).unwrap_or(0.0)),
                };
                let raised = match p(4) {
                    None => p(3).unwrap_or(0.0),
                    Some(_) => p(5).unwrap_or(0.0),
                };
                match x >= from {
                    true => (a * x + b).powf(g) + raised,
                    false => below,
                }
            };
            let least = 0.5 / f32::from(u16::MAX);
            // A line that leaves the scale before it ends, and the curve then falls back from.
            let steep = match (p(3), p(4)) {
                (Some(c), Some(d)) => c * d + p(6).unwrap_or(0.0) > 1.0,
                _ => false,
            };
            steep || !(at(0.25) > least && at(0.25) < 1.0 && at(0.75) > least && at(0.75) < 1.0)
        }
    }
}

/// A profile of `primaries` as seen under `white`, with `curve` (a gamma, or [`SRGB`]).
fn space_profile(space: ColorSpace) -> ColorProfile {
    const SRGB: [f32; 5] = [2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045];
    let mut profile = match space {
        ColorSpace::DisplayP3 => ColorProfile::new_display_p3(),
        ColorSpace::Rec2100Pq => ColorProfile::new_bt2020_pq(),
        ColorSpace::Rec2100Hlg => ColorProfile::new_bt2020_hlg(),
        _ => ColorProfile::new_srgb(),
    };
    let curve = match space {
        ColorSpace::Srgb | ColorSpace::DisplayP3 => SRGB.to_vec(),
        ColorSpace::AdobeRgb => vec![563.0 / 256.0],
        _ => vec![1.0],
    };
    let name = match space {
        ColorSpace::Srgb => "sRGB",
        ColorSpace::DisplayP3 => "Display P3",
        ColorSpace::LinearSrgb => "Linear sRGB",
        ColorSpace::LinearDisplayP3 => "Linear Display P3",
        ColorSpace::LinearProPhoto => "Linear ProPhoto RGB",
        ColorSpace::AdobeRgb => "Adobe RGB (1998) compatible",
        ColorSpace::LinearRec2020 => "Linear Rec. 2020",
        ColorSpace::AcesCg => "ACEScg",
        ColorSpace::Aces2065_1 => "ACES2065-1",
        ColorSpace::Rec2100Pq => "Rec. 2100 PQ",
        ColorSpace::Rec2100Hlg => "Rec. 2100 HLG",
    };
    // `moxcms` has these to the digit their own profiles have.
    if !matches!(space, ColorSpace::Srgb | ColorSpace::DisplayP3) && !space.is_hdr() {
        let [x, y] = space.white().map(f64::from);
        let xyz = space.primaries().map(|p| {
            let [x, y] = p.map(f64::from);
            Xyzd {
                x,
                y,
                z: 1.0 - x - y,
            }
        });
        let white = XyY { x, y, yb: 1.0 };
        profile.update_rgb_colorimetry_triplet(white, xyz[0], xyz[1], xyz[2]);
    }
    if let Some(cicp) = &mut profile.cicp {
        // `moxcms` has these as video does; pictures are RGB, from 0 to the highest number.
        (cicp.matrix_coefficients, cicp.full_range) = (MatrixCoefficients::Identity, true);
    }
    if !space.is_hdr() {
        let curve = Some(ToneReprCurve::Parametric(curve));
        profile.red_trc = curve.clone();
        profile.green_trc = curve.clone();
        profile.blue_trc = curve;
    }
    let text = |s: &str| {
        let one = LocalizableString::new("en".into(), "US".into(), s.into());
        Some(ProfileText::Localizable(vec![one]))
    };
    profile.description = text(name);
    profile.copyright = text("No copyright, use freely");
    // The same bytes whenever it is made.
    let date = &mut profile.creation_date_time;
    (date.year, date.month, date.day_of_the_month) = (2026, 1, 1);
    (date.hours, date.minutes, date.seconds) = (0, 0, 0);
    profile
}

/// The power [`bridge`]'s samples are encoded with, so that its tables are fine enough where it is
/// dark.
const BRIDGE: f32 = 1.8;

/// Where profiles meet: ProPhoto's primaries, which hold nearly every real colour.
fn bridge() -> ColorProfile {
    let mut profile = space_profile(ColorSpace::LinearProPhoto);
    let curve = Some(ToneReprCurve::Parametric(vec![BRIDGE]));
    profile.red_trc = curve.clone();
    profile.green_trc = curve.clone();
    profile.blue_trc = curve;
    profile
}

/// A change of linear light: a matrix, and what is added after it.
#[derive(Clone, Copy, Debug)]
struct Shift(Matrix, [f32; 3]);

impl Shift {
    const NONE: Self = Self(color::IDENTITY, [0.0; 3]);

    /// Of XYZ under D50 by `scale`, then `add`, for ProPhoto's light.
    fn of_xyz(scale: [f32; 3], add: [f32; 3]) -> Self {
        let from = color::inverse(&color::XYZ_D50_FROM_PROPHOTO).unwrap_or(color::IDENTITY);
        let by = color::mul(&color::diag(scale), &color::XYZ_D50_FROM_PROPHOTO);
        Self(color::mul(&from, &by), color::apply(&from, add))
    }

    fn apply(&self, p: [f32; 3]) -> [f32; 3] {
        let q = color::apply(&self.0, p);
        std::array::from_fn(|c| q[c] + self.1[c])
    }
}

/// Black point compensation: a [`Shift`] that takes black to one of luminance `black` and leaves
/// white, so that shadows darker than the device's black are not lost in it.
fn lift(black: f32) -> Shift {
    let black = black.clamp(0.0, 0.5);
    Shift::of_xyz([1.0 - black; 3], color::D50.map(|w| w * black))
}

/// To a device and back, by way of [`bridge`].
#[derive(Clone)]
struct Way {
    before: Shift,
    to: Arc<TransformF32Executor>,
    back: Arc<TransformF32Executor>,
    channels: usize,
    /// What the whites differ by, for light that comes [`Way::back`].
    paper: Shift,
}

impl Way {
    fn new(profile: &IccProfile, intent: Intent, compensate: bool) -> Result<Self> {
        let layout = profile.layout()?;
        let (bridge, device) = (bridge(), &profile.profile);
        let options = |intent: Intent| TransformOptions {
            rendering_intent: intent.into(),
            ..TransformOptions::default()
        };
        let to = bridge
            .create_transform_f32(Layout::Rgb, device, layout, options(intent))
            .map_err(unusable)?;
        // What the device shows is measured, whatever was wanted of it.
        let back = device
            .create_transform_f32(layout, &bridge, Layout::Rgb, options(Intent::Relative))
            .map_err(unusable)?;
        let white = profile.white();
        let mut way = Self {
            before: Shift::NONE,
            to,
            back,
            channels: layout.channels(),
            paper: Shift::of_xyz([0, 1, 2].map(|c| white[c] / color::D50[c]), [0.0; 3]),
        };
        way.before = match intent {
            Intent::Absolute => {
                Shift::of_xyz([0, 1, 2].map(|c| color::D50[c] / white[c]), [0.0; 3])
            }
            Intent::Relative if compensate => {
                let mut black = [0.0; 3];
                way.there_and_back(&mut black)?;
                lift(color::apply(&color::XYZ_D50_FROM_PROPHOTO, black)[1])
            }
            // These two have what their makers did about black in them.
            _ => Shift::NONE,
        };
        Ok(way)
    }

    /// Linear ProPhoto `light` as the device's samples.
    fn device(&self, light: &[f32], out: &mut Vec<f32>) -> Result<()> {
        let mut encoded = light.to_vec();
        for p in encoded.as_chunks_mut::<3>().0 {
            *p = self
                .before
                .apply(*p)
                .map(|v| color::held(v, 0.0, 1.0).powf(1.0 / BRIDGE));
        }
        out.resize(light.len() / 3 * self.channels, 0.0);
        self.to.transform(&encoded, out).map_err(unusable)
    }

    /// Linear ProPhoto `light` as it comes out of the device, seen from its own white.
    fn there_and_back(&self, light: &mut [f32]) -> Result<()> {
        let mut samples = Vec::new();
        self.device(light, &mut samples)?;
        self.back.transform(&samples, light).map_err(unusable)?;
        light
            .iter_mut()
            .for_each(|v| *v = color::held(*v, 0.0, 1.0).powf(BRIDGE));
        Ok(())
    }
}

/// Pictures to a device's colours, straight or as they would look on another.
#[derive(Clone)]
pub struct IccTransform {
    /// The device proofed, and whether with its paper.
    proof: Option<(Way, bool)>,
    to: Way,
    /// To find what is out of reach: colours as exact as the device can make them.
    exact: Way,
}

impl IccTransform {
    /// For showing or printing pictures on the device `to` describes. With `Intent::Relative`,
    /// `black_point` makes the picture's darkest the device's, as is usual; without it shadows
    /// darker than the device's black are lost.
    pub fn new(to: &IccProfile, intent: Intent, black_point: bool) -> Result<Self> {
        Ok(Self {
            proof: None,
            to: Way::new(to, intent, black_point)?,
            exact: Way::new(to, Intent::Relative, false)?,
        })
    }

    /// For showing on `display` how pictures would come out of `printer`, printed by `intent` and
    /// `black_point`. With `paper`, its white and black are shown as they are, tinted and pale,
    /// not as the display's own.
    pub fn proof(
        printer: &IccProfile,
        intent: Intent,
        black_point: bool,
        display: &IccProfile,
        paper: bool,
    ) -> Result<Self> {
        Ok(Self {
            proof: Some((Way::new(printer, intent, black_point)?, paper)),
            to: Way::new(display, Intent::Relative, false)?,
            exact: Way::new(printer, Intent::Relative, false)?,
        })
    }

    /// Samples to a pixel of what this makes: see [`IccProfile::channels`].
    pub fn channels(&self) -> usize {
        self.to.channels
    }

    /// `picture` in the device's colours, by runs of pixels: `each` is given a run's place and its
    /// linear ProPhoto light.
    fn runs<T: Send>(
        &self,
        picture: &RgbF32,
        out: &mut [T],
        channels: usize,
        each: impl Fn(&mut [f32], &mut [T]) -> Result<()> + Sync,
    ) -> Result<()> {
        const RUN: usize = 1 << 12;
        let back = color::inverse(&picture.space.srgb_to()).unwrap_or(color::IDENTITY);
        let wide = color::mul(&ColorSpace::LinearProPhoto.srgb_to(), &back);
        out.par_chunks_mut(RUN * channels)
            .zip(picture.pixels.par_chunks(RUN * 3))
            .try_for_each(|(out, run)| {
                let mut light = run.to_vec();
                for p in light.as_chunks_mut::<3>().0 {
                    *p = color::apply(&wide, *p).map(|v| if v.is_nan() { 0.0 } else { v });
                }
                each(&mut light, out)
            })
    }

    fn samples<T: Send + Default + Clone>(
        &self,
        picture: &RgbF32,
        level: impl Fn(f32) -> T + Sync,
    ) -> Result<Vec<T>> {
        let channels = self.channels();
        let mut out = vec![T::default(); picture.pixels.len() / 3 * channels];
        self.runs(picture, &mut out, channels, |light, out| {
            if let Some((printer, paper)) = &self.proof {
                printer.there_and_back(light)?;
                if *paper {
                    for p in light.as_chunks_mut::<3>().0 {
                        *p = printer.paper.apply(*p);
                    }
                }
            }
            let mut samples = Vec::new();
            self.to.device(light, &mut samples)?;
            for (o, v) in out.iter_mut().zip(samples) {
                *o = level(color::held(v, 0.0, 1.0));
            }
            Ok(())
        })?;
        Ok(out)
    }

    /// `picture` as 8-bit samples of the device, [`IccTransform::channels`] to a pixel. Inks count
    /// up from none.
    pub fn to_8(&self, picture: &RgbF32) -> Result<Vec<u8>> {
        self.samples(picture, |v| (v * 255.0 + 0.5) as u8)
    }

    /// [`IccTransform::to_8`] in 16 bits.
    pub fn to_16(&self, picture: &RgbF32) -> Result<Vec<u16>> {
        self.samples(picture, |v| (v * 65535.0 + 0.5) as u16)
    }

    /// Which of `picture`'s pixels the device, or the printer proofed, cannot come within `far` of
    /// (a ΔE 2000; 2 or 3 is where a difference starts to show, and what a printer's tables are
    /// good to).
    pub fn out_of_gamut(&self, picture: &RgbF32, far: f32) -> Result<Vec<bool>> {
        let mut out = vec![false; picture.pixels.len() / 3];
        self.runs(picture, &mut out, 1, |light, out| {
            let mut seen = light.to_vec();
            self.exact.there_and_back(&mut seen)?;
            let pairs = light.as_chunks::<3>().0.iter().zip(seen.as_chunks::<3>().0);
            for (o, (wanted, got)) in out.iter_mut().zip(pairs) {
                let lab = |p: &[f32; 3]| {
                    let xyz = color::apply(&color::XYZ_D50_FROM_PROPHOTO, *p);
                    color::lab(xyz, color::D50)
                };
                // Brighter than white is another matter than a colour out of reach.
                let wanted = wanted.map(|v| v.min(1.0));
                *o = color::delta_e(lab(&wanted), lab(got)) > far;
            }
            Ok(())
        })?;
        Ok(out)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use googletest::prelude::*;
    use rstest::rstest;

    /// Greys, skin, foliage, sky and some strong colours, in linear sRGB.
    fn picture(space: ColorSpace) -> RgbF32 {
        let pixels = [
            [0.0, 0.0, 0.0],
            [0.18, 0.18, 0.18],
            [1.0, 1.0, 1.0],
            [0.55, 0.3, 0.2],
            [0.08, 0.15, 0.04],
            [0.1, 0.2, 0.55],
            [0.9, 0.02, 0.02],
            [0.02, 0.8, 0.05],
        ];
        RgbF32 {
            width: 4,
            height: 2,
            pixels: pixels.concat(),
            space: ColorSpace::LinearSrgb,
        }
        .into_space(space)
    }

    /// A picture in the colours of a space's own profile is the picture in that space, whichever
    /// it came from, and the profile stands being written and read.
    #[rstest]
    #[gtest]
    fn a_space_and_its_profile_agree(
        #[values(
            ColorSpace::Srgb,
            ColorSpace::DisplayP3,
            ColorSpace::AdobeRgb,
            ColorSpace::LinearProPhoto,
            ColorSpace::LinearRec2020,
            ColorSpace::AcesCg,
            ColorSpace::Aces2065_1
        )]
        space: ColorSpace,
        #[values(ColorSpace::LinearSrgb, ColorSpace::AcesCg)] from: ColorSpace,
    ) {
        let profile = IccProfile::new(IccProfile::of(space).bytes()).unwrap();
        expect_that!(profile.channels(), eq(3));
        expect_that!(profile.name(), some(not(eq(""))));
        let way = IccTransform::new(&profile, Intent::Relative, true).unwrap();
        let got = way.to_16(&picture(from)).unwrap();
        let want = picture(space).to_rgb16().pixels;
        for (got, want) in got.iter().zip(&want) {
            expect_that!(i32::from(*got) - i32::from(*want), all![ge(-140), le(140)]);
        }
    }

    #[gtest]
    fn a_spaces_profile_has_its_name() {
        let name = |space| IccProfile::of(space).name().map(str::to_owned);
        expect_that!(name(ColorSpace::Srgb).as_deref(), some(eq("sRGB")));
        let p3 = IccProfile::new(IccProfile::of(ColorSpace::DisplayP3).bytes()).unwrap();
        expect_that!(p3.name(), some(eq("Display P3")));
    }

    /// Paper's white counts, and a screen's from version 4 on; one of no light never does.
    #[gtest]
    fn the_white_is_the_papers() {
        let of = |class, version, [x, y, z]: [f64; 3]| {
            let mut profile = IccProfile::of(ColorSpace::Srgb).profile;
            profile.profile_class = class;
            profile.media_white_point = Some(moxcms::Xyzd { x, y, z });
            let mut bytes = profile.encode().unwrap();
            bytes[8] = version;
            let mut profile = ColorProfile::new_from_slice(&bytes).unwrap();
            profile.media_white_point = Some(moxcms::Xyzd { x, y, z });
            IccProfile { profile, bytes }.white()
        };
        let white = |class, version, y| of(class, version, [0.9, y, 0.6]);
        let (screen, paper) = (ProfileClass::DisplayDevice, ProfileClass::OutputDevice);
        let (old, new) = (2, 4);
        expect_that!(white(paper, old, 1.0), eq([0.9, 1.0, 0.6]));
        expect_that!(white(paper, new, 1.0), eq([0.9, 1.0, 0.6]));
        expect_that!(white(screen, new, 1.0), eq([0.9, 1.0, 0.6]));
        expect_that!(white(screen, old, 1.0), eq(color::D50));
        expect_that!(white(paper, old, 0.0), eq(color::D50));
        expect_that!(of(paper, old, [0.0, 1.0, 0.6]), eq(color::D50));
        expect_that!(of(paper, old, [0.9, 1.0, 0.0]), eq(color::D50));
    }

    /// In 8 bits as in 16, and by runs of pixels as well as at once.
    #[gtest]
    fn many_pixels_come_out_as_few_do() {
        let way = IccTransform::new(
            &IccProfile::of(ColorSpace::AdobeRgb),
            Intent::Relative,
            true,
        );
        let way = way.unwrap();
        let few = picture(ColorSpace::LinearSrgb);
        let sixteen = way.to_16(&few).unwrap();
        let eight = way.to_8(&few).unwrap();
        for (a, b) in eight.iter().zip(&sixteen) {
            expect_that!(f32::from(*a), near(f32::from(*b) / 257.0, 0.51));
        }
        let many = RgbF32 {
            width: few.width * 1500,
            pixels: few.pixels.repeat(1500),
            ..few
        };
        expect_true!(way.to_8(&many).unwrap() == eight.repeat(1500));
    }

    #[gtest]
    fn colours_out_of_a_devices_reach_are_told() {
        let srgb = IccTransform::new(&IccProfile::of(ColorSpace::Srgb), Intent::Relative, true);
        let srgb = srgb.unwrap();
        let inside = picture(ColorSpace::LinearDisplayP3);
        expect_that!(srgb.out_of_gamut(&inside, 1.0).unwrap(), each(eq(&false)));
        // Display P3's own red and green.
        let strong = RgbF32 {
            width: 3,
            height: 1,
            pixels: vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.5, 0.5, 0.5],
            space: ColorSpace::LinearDisplayP3,
        };
        expect_that!(
            srgb.out_of_gamut(&strong, 1.0).unwrap(),
            elements_are![eq(&true), eq(&true), eq(&false)]
        );
    }

    /// Lightness of the made-up printer's black, and how far a* and b* of its inks go.
    const INK: f32 = 20.0;
    const REACH: f32 = 60.0;
    /// XYZ of its yellowish paper.
    const PAPER: [f32; 3] = [0.88, 0.9, 0.62];

    /// A space's profile, and a printer's of each kind.
    pub(crate) fn fuzz_seeds() -> Vec<(&'static str, Vec<u8>)> {
        let bytes = |profile: IccProfile| profile.bytes().to_vec();
        vec![
            (
                "display_p3.icc",
                bytes(IccProfile::of(ColorSpace::DisplayP3)),
            ),
            ("printer_2.icc", bytes(printer(false, 9))),
            ("printer_4.icc", bytes(printer(true, 9))),
        ]
    }

    /// A printer whose three channels are L*, a* and b* over what it can print, by tables of
    /// version 2's kind or version 4's, `n` steps to a side.
    /// Curves that would keep `moxcms` busy for seconds are refused, and none a device has is.
    #[rstest]
    #[case::gamma(ToneReprCurve::Parametric(vec![2.6]), true)]
    #[case::offset(ToneReprCurve::Parametric(vec![2.4, 0.9, 0.1]), true)]
    #[case::raised(ToneReprCurve::Parametric(vec![2.4, 0.9, 0.05, 0.02]), true)]
    #[case::srgb(ToneReprCurve::Parametric(vec![2.4, 0.948, 0.052, 0.077, 0.04]), true)]
    #[case::whole(ToneReprCurve::Parametric(vec![2.4, 0.948, 0.052, 0.077, 0.04, 0.0, 0.0]), true)]
    #[case::too_bright(ToneReprCurve::Parametric(vec![2.4, 0.948, 2.0, 0.077, 0.04]), false)]
    #[case::lifted(ToneReprCurve::Parametric(vec![2.4, 0.9, 0.05, 1.0]), false)]
    #[case::lifted_low(ToneReprCurve::Parametric(vec![2.4, 0.948, 0.052, 0.077, 0.5, 0.0, 1.0]), false)]
    #[case::dark(ToneReprCurve::Parametric(vec![2.4, 1.0, -0.5]), false)]
    #[case::no_number(ToneReprCurve::Parametric(vec![2.4, -0.9, 0.0]), false)]
    #[case::none(ToneReprCurve::Lut(vec![]), true)]
    #[case::steps(ToneReprCurve::Lut(vec![0, 0, 0, 65535]), true)]
    #[case::table(table(32768, 480, 1), true)]
    #[case::table_dark(table(32768, 2049, 1), false)]
    #[case::table_dark_enough(table(32768, 2048, 1), true)]
    #[case::table_full(table(32768, 1, 2049), false)]
    #[case::short_table_dark(table(1100, 276, 1), false)]
    #[case::short_table(table(1100, 275, 275), true)]
    #[case::a_table_of_no_cost(table(1024, 600, 1), true)]
    fn a_curve_that_clips_most_is_refused(#[case] curve: ToneReprCurve, #[case] taken: bool) {
        assert_eq!(!is_mostly_clipped(&curve), taken);
        let mut profile = space_profile(ColorSpace::Srgb);
        profile.cicp = None;
        profile.green_trc = Some(curve);
        // One without curves to write cannot be made.
        if let Ok(bytes) = profile.encode() {
            assert_eq!(IccProfile::new(&bytes).is_ok(), taken);
        }
    }

    /// `n` values, `dark` of them 0 and `full` as high as they go, a line between.
    fn table(n: usize, dark: usize, full: usize) -> ToneReprCurve {
        let rise = |i: usize| (i - dark) * 65533 / (n - full - dark) + 1;
        let value = |i| match i {
            i if i < dark => 0,
            i if i >= n - full => u16::MAX,
            i => rise(i) as u16,
        };
        ToneReprCurve::Lut((0..n).map(value).collect())
    }

    fn printer(new: bool, n: usize) -> IccProfile {
        use moxcms::{LutDataType, LutMultidimensionalType, LutStore, LutType, Matrix3d, Vector3d};
        // Version 2 counts L*a*b* up to 0xFF00.
        let top = if new { 65535.0 } else { 65280.0 };
        let span = 255.0;
        let lab16 = |[l, a, b]: [f32; 3]| {
            [
                l / 100.0 * top,
                (a + 128.0) / span * top,
                (b + 128.0) / span * top,
            ]
            .map(|v| v.round() as u16)
        };
        let grid = |n: [usize; 3]| {
            let last = n.map(|n| (n - 1) as f32);
            (0..n[0] * n[1] * n[2]).map(move |i| {
                let at = [i / n[2] / n[1], i / n[2] % n[1], i % n[2]];
                [0, 1, 2].map(|k| at[k] as f32 / last[k])
            })
        };
        let shown = |d: [f32; 3]| {
            lab16([
                INK + (100.0 - INK) * d[0],
                (2.0 * d[1] - 1.0) * REACH,
                (2.0 * d[2] - 1.0) * REACH,
            ])
        };
        let printed = |t: [f32; 3]| {
            let full = 65535.0 / top;
            let (l, a, b) = (
                t[0] * 100.0 * full,
                t[1] * span * full - 128.0,
                t[2] * span * full - 128.0,
            );
            [
                (l - INK) / (100.0 - INK),
                a / REACH / 2.0 + 0.5,
                b / REACH / 2.0 + 0.5,
            ]
            .map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16)
        };
        let there: Vec<u16> = grid([2, 2, 2]).flat_map(shown).collect();
        let back: Vec<u16> = grid([n; 3]).flat_map(printed).collect();
        let line = || ToneReprCurve::Lut(vec![]);
        let table = |points: usize, data: Vec<u16>| match new {
            true => LutWarehouse::Multidimensional(LutMultidimensionalType {
                num_input_channels: 3,
                num_output_channels: 3,
                grid_points: std::array::from_fn(|i| if i < 3 { points as u8 } else { 0 }),
                clut: Some(LutStore::Store16(data)),
                a_curves: vec![line(), line(), line()],
                b_curves: vec![line(), line(), line()],
                m_curves: vec![],
                matrix: Matrix3d::IDENTITY,
                bias: Vector3d::default(),
            }),
            false => LutWarehouse::Lut(LutDataType {
                num_input_channels: 3,
                num_output_channels: 3,
                num_clut_grid_points: points as u8,
                matrix: Matrix3d::IDENTITY,
                num_input_table_entries: 2,
                num_output_table_entries: 2,
                input_table: LutStore::Store16([0, 65535].repeat(3)),
                clut_table: LutStore::Store16(data),
                output_table: LutStore::Store16([0, 65535].repeat(3)),
                lut_type: LutType::Lut16,
            }),
        };
        let mut profile = space_profile(ColorSpace::Srgb);
        profile.cicp = None;
        (profile.red_trc, profile.green_trc, profile.blue_trc) = (None, None, None);
        profile.profile_class = ProfileClass::OutputDevice;
        profile.pcs = DataColorSpace::Lab;
        let [x, y, z] = PAPER.map(f64::from);
        profile.media_white_point = Some(Xyzd { x, y, z });
        let (there, back) = (Some(table(2, there)), Some(table(n, back)));
        profile.lut_a_to_b_perceptual = there.clone();
        profile.lut_a_to_b_colorimetric = there;
        profile.lut_b_to_a_perceptual = back.clone();
        profile.lut_b_to_a_colorimetric = back;
        IccProfile::new(&profile.encode().unwrap()).unwrap()
    }

    fn lab_of(linear_srgb: [f32; 3]) -> [f32; 3] {
        let p = color::apply(&color::prophoto_from_srgb(), linear_srgb);
        let xyz = color::apply(&color::XYZ_D50_FROM_PROPHOTO, p);
        color::lab(xyz, color::D50)
    }

    /// The printer's samples are the colours' own L*a*b*, and what is proofed is what it printed,
    /// on its paper if that is asked for.
    #[rstest]
    #[gtest]
    fn a_printers_tables_are_followed(#[values(false, true)] new: bool) {
        let printer = printer(new, 33);
        let colours = [
            [0.18, 0.18, 0.18],
            [0.55, 0.3, 0.2],
            [0.08, 0.15, 0.06],
            [0.2, 0.3, 0.5],
            [0.002, 0.002, 0.002],
        ];
        let picture = RgbF32 {
            width: 5,
            height: 1,
            pixels: colours.concat(),
            space: ColorSpace::LinearSrgb,
        };
        let srgb = IccProfile::of(ColorSpace::LinearSrgb);
        let shown = |way: IccTransform| -> Vec<[f32; 3]> {
            let got = way.to_16(&picture).unwrap();
            let got: Vec<f32> = got.iter().map(|v| f32::from(*v) / 65535.0).collect();
            got.as_chunks::<3>().0.to_vec()
        };
        let straight = shown(IccTransform::new(&printer, Intent::Relative, false).unwrap());
        for (samples, colour) in straight.iter().zip(colours).take(4) {
            let want = lab_of(colour);
            let [l, a, b] = *samples;
            let got = [
                INK + (100.0 - INK) * l,
                (2.0 * a - 1.0) * REACH,
                (2.0 * b - 1.0) * REACH,
            ];
            expect_that!(color::delta_e(got, want), lt(0.6), "{got:?} {want:?}");
        }
        let proof = |intent, black_point, paper| {
            shown(IccTransform::proof(&printer, intent, black_point, &srgb, paper).unwrap())
        };
        let close = |got: [f32; 3], want: [f32; 3], within: f32| {
            let far = color::delta_e(lab_of(got), lab_of(want));
            expect_that!(far, lt(within), "{got:?} {want:?}");
        };
        // What it can print comes back; what is darker than its ink comes back as that.
        let plain = proof(Intent::Relative, false, false);
        (0..4).for_each(|i| close(plain[i], colours[i], 0.6));
        let ink = ((INK + 16.0) / 116.0).powi(3);
        close(plain[4], [ink; 3], 0.6);
        // Compensated, grey is lifted by as much as black is.
        let lifted = proof(Intent::Relative, true, false);
        close(lifted[0], [ink + (1.0 - ink) * 0.18; 3], 0.8);
        // Printed absolutely and seen on its paper, colours are what they were.
        let exact = proof(Intent::Absolute, false, true);
        (0..3).for_each(|i| close(exact[i], colours[i], 0.8));
        // Seen on its paper, grey has the paper's tint.
        let tinted = proof(Intent::Relative, false, true);
        let grey = color::apply(&color::XYZ_D50_FROM_PROPHOTO, {
            color::apply(&color::prophoto_from_srgb(), tinted[0])
        });
        for k in 0..3 {
            expect_that!(grey[k], near(0.18 * PAPER[k], 0.004));
        }
        // Reds stronger than its inks, and black, are out of its reach.
        let strong = RgbF32 {
            width: 3,
            height: 1,
            pixels: vec![0.9, 0.0, 0.0, 0.0, 0.0, 0.0, 0.3, 0.3, 0.3],
            space: ColorSpace::LinearSrgb,
        };
        let way = IccTransform::proof(&printer, Intent::Perceptual, true, &srgb, false).unwrap();
        expect_that!(
            way.out_of_gamut(&strong, 3.0).unwrap(),
            elements_are![eq(&true), eq(&true), eq(&false)]
        );
    }

    #[gtest]
    fn what_is_no_profile_is_refused() {
        expect_that!(IccProfile::new(b"not a profile"), err(anything()));
        let whole = IccProfile::of(ColorSpace::Srgb);
        for cut in [4, 100, 130, 200] {
            expect_that!(IccProfile::new(&whole.bytes()[..cut]), err(anything()));
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

        /// Whatever is wrong in a profile, it is refused or used.
        #[test]
        fn damaged_profiles_do_not_panic(
            which in 0usize..3,
            head in proptest::collection::vec((0usize..600, proptest::prelude::any::<u8>()), 1..6),
            cut in proptest::option::of(0usize..4000),
        ) {
            let whole = match which {
                0 => IccProfile::of(ColorSpace::DisplayP3),
                1 => printer(false, 33),
                _ => printer(true, 33),
            };
            let mut bytes = whole.bytes().to_vec();
            for (at, v) in head {
                let at = at % bytes.len();
                bytes[at] = v;
            }
            bytes.truncate(cut.unwrap_or(usize::MAX));
            if let Ok(profile) = IccProfile::new(&bytes)
                && let Ok(way) = IccTransform::new(&profile, Intent::Relative, true)
            {
                let _ = way.to_8(&picture(ColorSpace::Srgb));
                let _ = way.out_of_gamut(&picture(ColorSpace::Srgb), 2.0);
            }
        }
    }

    /// Curves right at the limits, and ones a change of a sign would put on the other side.
    #[rstest]
    #[case::shifted(vec![1.0, 1.2, -0.28], true)]
    #[case::raised(vec![1.0, 0.5, 0.0, 0.2], true)]
    #[case::least(vec![1.0, 4.0 * 0.5 / 65535.0, 0.0], false)]
    #[case::past_least(vec![1.0, 4.1 * 0.5 / 65535.0, 0.0], true)]
    #[case::most_low(vec![-1.0, 1.0, 0.75], false)]
    #[case::most_high(vec![1.0, 1.0, 0.25], false)]
    #[case::under_most(vec![1.0, 1.0, 0.24], true)]
    #[case::least_high(vec![1.0, -1.0, 0.75, 0.0, 0.0, 0.5 / 65535.0, 0.0], false)]
    // The break is at -b / a, a line or a number below it.
    #[case::from_below_zero(vec![2.0, 0.7, 0.3], true)]
    #[case::constant_from_below_zero(vec![2.0, 0.6, 0.3, 0.0], true)]
    #[case::constant_below(vec![2.2, 2.0, -1.0, 0.1], true)]
    #[case::constant_too_high(vec![1.0, 2.0, -1.0, 0.9], false)]
    #[case::line_and_more(vec![1.0, 1.0, 0.0, 4.0, 0.5, 0.0, 0.2], false)]
    #[case::steep_line(vec![1.0, 1.0, 0.0, 0.9, 0.5, 0.0, 0.0], true)]
    // A line that ends at the most there is, and ones that pass it by their slope or their start.
    #[case::line_to_the_top(vec![2.4, 0.9, 0.05, 16.0, 0.0625, 0.0, 0.0], true)]
    #[case::line_past_the_top(vec![2.4, 0.9, 0.05, 16.5, 0.0625, 0.0, 0.0], false)]
    #[case::line_from_too_high(vec![2.4, 0.9, 0.05, 16.0, 0.0625, 0.0, 0.1], false)]
    #[case::line_past_the_top_of_five(vec![2.4, 0.9, 0.05, 10752.0, 0.04], false)]
    fn curves_at_the_limits(#[case] curve: Vec<f32>, #[case] taken: bool) {
        assert_eq!(!is_mostly_clipped(&ToneReprCurve::Parametric(curve)), taken);
    }

    /// The two spaces with sRGB's curve have it written down, for those who read no code for it.
    #[test]
    fn srgbs_curve_is_written_down() {
        for (space, count) in [
            (ColorSpace::Srgb, 5),
            (ColorSpace::DisplayP3, 5),
            (ColorSpace::AdobeRgb, 1),
        ] {
            let Some(ToneReprCurve::Parametric(curve)) = space_profile(space).red_trc else {
                panic!("no curve");
            };
            assert_eq!(curve.len(), count);
            if let [g, a, b, c, d] = curve[..] {
                for v in [0.02f32, 0.05, 0.5, 1.0] {
                    let light = if v < d { c * v } else { (a * v + b).powf(g) };
                    assert!((light - space.decode(v)).abs() < 1e-6, "{space:?} {v}");
                }
            }
        }
    }

    /// Black and white are the ends of 16 bits, and black is no way out of reach.
    #[test]
    fn the_ends_are_the_ends() {
        let way = IccTransform::new(&IccProfile::of(ColorSpace::Srgb), Intent::Relative, true);
        let way = way.unwrap();
        let ends = RgbF32 {
            width: 2,
            height: 1,
            pixels: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            space: ColorSpace::LinearSrgb,
        };
        let got = way.to_16(&ends).unwrap();
        assert_eq!((&got[..3], got[4]), (&[0; 3][..], u16::MAX));
        assert!(got[3].min(got[5]) > 65500, "{got:?}");
        assert!(!way.out_of_gamut(&ends, 0.0).unwrap()[0]);
    }
}
