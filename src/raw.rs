//! A decoded RAW image, whatever format it came from.

use crate::develop::color::HueSatMap;
use crate::develop::demosaic::Cfa;
use crate::dng::colour::ColorProfile;
use crate::dng::opcodes::{Late, Warp};
use crate::geometry::Rect;
use crate::inspect::Source;
use crate::shot::Shot;
use crate::{Error, Result};

/// Refuse absurd dimensions before allocating: the largest pixel-shift cameras are ~400 MP.
pub const MAX_PIXELS: usize = 600_000_000;

/// A decoded RAW image: the sensor's samples and how to develop them. Its fields can be read
/// and changed, but only the decoders make one, so that fields can be added.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Raw {
    /// Stored width in pixels.
    pub width: usize,
    /// Stored height in pixels.
    pub height: usize,
    /// Samples per pixel: 1 for a colour filter array or a monochrome sensor, 3 for linear
    /// (already demosaiced) RGB.
    pub cpp: usize,
    /// The samples, row by row and interleaved, with any linearization table applied.
    pub data: Vec<u16>,
    /// The samples of a floating-point DNG before they were rounded into [`Raw::data`], on its
    /// scale: these go below 0 and past [`Raw::white`] where the file does. [`Raw::develop`]
    /// takes `data`; [`Raw::render_linear`] and what is built on it take these, so set this to `None`
    /// after changing `data`.
    pub floats: Option<Vec<f32>>,
    /// The colour filter, from the active area's top-left corner; `None` for linear RGB
    /// or monochrome.
    pub cfa: Option<Cfa>,
    /// The sensor's active area, in stored pixels.
    pub active_area: Rect,
    /// The default crop, inside the active area and relative to its corner.
    pub crop: Rect,
    /// Black levels, relative to the active area's corner.
    pub black: Black,
    /// White level per sample. Where the file states none, the level its highlights clipped at, or
    /// the most its bits hold where none did.
    pub white: [f32; 3],
    /// The camera's neutral (as-shot white) per camera channel.
    pub neutral: [f32; 3],
    /// XYZ (under D65) to camera colour, when the file has a colour matrix.
    pub xyz_to_cam: Option<[[f32; 3]; 3]>,
    /// The colour profile's hue/saturation/value map, blended for the shot, when it has one.
    pub hue_sat_map: Option<HueSatMap>,
    /// The colour profile's look table, applied after the hue/saturation map.
    pub look_table: Option<HueSatMap>,
    /// The colour profile's tone curve: linear (input, output) points from (0, 0) to (1, 1).
    pub tone_curve: Option<Vec<[f32; 2]>>,
    /// The exposure to develop at, in EV: BaselineExposure plus the profile's
    /// BaselineExposureOffset. Set it before [`Raw::develop`] to override what the file
    /// asks for: `0.0` develops as LibRaw and rawler do. A Blackmagic camera's is held to +1,
    /// as they declare +2 to +4 EV on data already well exposed.
    pub exposure: f32,
    /// Whether developing recovers highlights: `false`, as decoded, cuts every colour where the
    /// first one clips; `true` keeps what the others measured past that, makes the clipped ones
    /// up from them and rolls the result off below white, which darkens highlights a little.
    pub recover_highlights: bool,
    /// A lens distortion correction to apply after demosaicing (the DNG's
    /// WarpRectilinear opcode), if the file asks for one.
    pub warp: Option<Warp>,
    /// What the DNG has done to the picture after that correction (its OpcodeList3).
    pub late: Late,
    /// The colour profile that `xyz_to_cam`, the maps and the tone curve came from, when the file
    /// is a DNG with one: what changing the white balance works them out again from.
    pub profile: Option<ColorProfile>,
    /// Where the colours of [`Raw::xyz_to_cam`] come from.
    pub color_source: ColorSource,
    /// What the decoder already did to the samples, for an editor not to do again.
    pub corrected: Corrected,
    /// The noise of each colour's samples, when the file says (a DNG's NoiseProfile): the
    /// variance of a level `x`, 0 at black and 1 at white, is `scale * x + offset`, these two in
    /// that order.
    pub noise: Option<[[f32; 2]; 3]>,
    /// What the lens does to the picture, where a camera's own file says (Sony's and Fujifilm's).
    /// [`Raw::develop`] leaves it be; [`Editor`](crate::edit::Editor) corrects it.
    pub lens: Option<LensProfile>,
    /// EXIF orientation, 1 to 8.
    pub orientation: u16,
    /// True when the file is damaged and only part of the image could be read: the rest
    /// is filled with zeros, which develop to black. Worth telling the user.
    pub partial: bool,
    /// What the samples are: the sensor's own, or a picture the camera had already finished.
    /// Damage is [`Raw::partial`]'s to tell, whichever this is.
    pub source: Source,
    /// The camera and lens, the exposure and when the photo was taken.
    pub shot: Shot,
}

/// Where a picture's colours come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "edit", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "edit", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum ColorSource {
    /// Nowhere: the samples are taken as linear sRGB, or have no colour.
    #[default]
    None,
    /// A colour profile measured for the camera, in the file or given with it.
    Profile,
    /// The file's one matrix.
    Matrix,
    /// Fitted to the picture the camera made itself, which the file embeds, with its style.
    Preview,
    /// The typical camera of the maker, or of all of them.
    Maker,
    /// A profile this crate has for the camera's model, made of its measured spectral
    /// sensitivities.
    Measured,
}

/// What a decoder did to the samples because the file asked for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Corrected {
    /// Mended the bad pixels the file lists (FixBadPixelsConstant, FixBadPixelsList).
    pub bad_pixels: bool,
    /// Evened out the light over the picture (GainMap, FixVignetteRadial), by the time it is
    /// developed.
    pub vignetting: bool,
}

impl Raw {
    /// This image, or [`Error::Unsupported`] when it is a finished picture (a JPEG, or the one
    /// a High Efficiency NEF opens as) rather than the sensor's samples.
    pub fn require_sensor(self) -> Result<Self> {
        match self.source.is_sensor() {
            true => Ok(self),
            false => Err(Error::Unsupported(
                "file opens only as a finished picture, not as sensor data".into(),
            )),
        }
    }

    /// Refuses parts that disagree, which the decoders never make but a caller can, as every
    /// field is public: developing them would panic or never end.
    pub(crate) fn check(&self) -> Result<()> {
        let holds = |len: usize, sides: &[usize]| {
            let need = sides
                .iter()
                .try_fold(1usize, |n, &side| n.checked_mul(side));
            need.is_some_and(|n| n <= len)
        };
        if !matches!(self.cpp, 1 | 3) {
            return Err(Error::Inconsistent(
                "RAW image has neither one nor three samples per pixel".into(),
            ));
        }
        if !holds(self.data.len(), &[self.width, self.height, self.cpp]) {
            return Err(Error::Inconsistent(
                "RAW image has too few samples for its size".into(),
            ));
        }
        let samples = self.width * self.height * self.cpp;
        if self.floats.as_ref().is_some_and(|f| f.len() < samples) {
            return Err(Error::Inconsistent(
                "RAW image has too few floating-point samples for its size".into(),
            ));
        }
        // In 64 bits: a corner and a size can pass 32 together.
        let inside = |(x, y, w, h): Rect, width: u64, height: u64| {
            u64::from(x) + u64::from(w) <= width && u64::from(y) + u64::from(h) <= height
        };
        if !inside(self.active_area, self.width as u64, self.height as u64) {
            return Err(Error::Inconsistent(
                "RAW image is smaller than its active area".into(),
            ));
        }
        let (_, _, width, height) = self.active_area;
        if !inside(self.crop, width.into(), height.into()) {
            return Err(Error::Inconsistent(
                "RAW default crop leaves the active area".into(),
            ));
        }
        let (rows, cols) = self.black.repeat;
        if rows == 0 || cols == 0 || !holds(self.black.levels.len(), &[rows, cols, self.cpp]) {
            return Err(Error::Inconsistent(
                "RAW black levels do not fill their pattern".into(),
            ));
        }
        for map in [&self.hue_sat_map, &self.look_table].into_iter().flatten() {
            let [hue, saturation, value] = map.divisions;
            if hue < 1 || saturation < 2 || value < 1 || !holds(map.entries.len(), &map.divisions) {
                return Err(Error::Inconsistent(
                    "RAW colour map does not fill its divisions".into(),
                ));
            }
        }
        if self
            .tone_curve
            .as_ref()
            .is_some_and(|curve| curve.len() < 2)
        {
            return Err(Error::Inconsistent(
                "RAW tone curve has fewer than two points".into(),
            ));
        }
        if self.warp.as_ref().is_some_and(|warp| !warp.is_whole()) {
            return Err(Error::Inconsistent(
                "RAW lens correction has no coefficients".into(),
            ));
        }
        Ok(())
    }
}

/// What a lens does to a picture, at one focal length and aperture.
///
/// This crate brings no profiles: Lensfun's database is CC BY-SA 3.0, and LCP files that come
/// with Adobe's software are not for passing on. An app gives the file it has the right to.
#[derive(Clone, Debug, PartialEq)]
pub struct LensProfile {
    /// The lens, as the profile names it.
    pub name: String,
    /// By distance from the picture's centre in even steps from 0 to the corner, how many times
    /// farther out than it should be red, green and blue are.
    pub distortion: Option<[Vec<f32>; 3]>,
    /// By the same steps, the part of the light that is left.
    pub vignetting: Option<Vec<f32>>,
}

impl LensProfile {
    /// Whether its tables are long enough and their numbers sane.
    pub(crate) fn is_usable(&self) -> bool {
        let rises = |t: &Vec<f32>| {
            // Only which is farther out counts, not how far.
            let r = |i: usize| i as f32 * t[i];
            t.len() >= 2
                && t.iter().all(|v| (0.2..5.0).contains(v))
                && (1..t.len()).all(|i| r(i) > r(i - 1))
        };
        let lit = |t: &Vec<f32>| t.len() >= 2 && t.iter().all(|v| (0.02..50.0).contains(v));
        self.distortion.iter().flatten().all(rises) && self.vignetting.iter().all(lit)
    }
}

/// `values` at `at` steps, held to their ends.
#[cfg(any(feature = "edit", feature = "export"))]
pub(crate) fn between(values: &[f32], at: f64) -> f64 {
    let last = values.len() - 1;
    let at = at.clamp(0.0, last as f64);
    let i = (at as usize).min(last.saturating_sub(1));
    let (a, b) = (f64::from(values[i]), f64::from(values[(i + 1).min(last)]));
    a + (b - a) * (at - i as f64)
}

/// How many times larger to show a picture at the least, so that no edge of it is empty: every point of its
/// edge is found inside it. `half` is half its size, and `source(c, p)` where colour `c` of `p` comes from, both
/// from its middle.
#[cfg(any(feature = "edit", feature = "export"))]
pub(crate) fn filling(half: [f64; 2], source: impl Fn(usize, [f64; 2]) -> [f64; 2]) -> f64 {
    const POINTS: usize = 32;
    let inside = |p: [f64; 2], zoom: f64| {
        (0..3).all(|c| {
            let from = source(c, p.map(|v| v / zoom));
            (0..2).all(|k| from[k].abs() <= half[k] + 0.5)
        })
    };
    // A quarter of the edge stands for all: the profile is the same all round.
    let edge = (0..=POINTS).flat_map(|i| {
        let part = i as f64 / POINTS as f64;
        [[half[0], half[1] * part], [half[0] * part, half[1]]]
    });
    edge.fold(0.5, |least, p| {
        if inside(p, least) {
            return least;
        }
        let (mut out, mut fits) = (least, 2.0);
        for _ in 0..24 {
            let middle = (out + fits) / 2.0;
            if inside(p, middle) {
                fits = middle;
            } else {
                out = middle;
            }
        }
        fits
    })
}

/// Black levels: a repeating pattern plus per-row and per-column deltas.
#[derive(Clone, Debug)]
pub struct Black {
    /// The pattern's rows and columns (BlackLevelRepeatDim).
    pub repeat: (usize, usize),
    /// `rows * cols * cpp` levels, row by row, then column, then sample.
    pub levels: Vec<f32>,
    /// Added per active-area row (BlackLevelDeltaV); empty when absent.
    pub rows: Vec<f32>,
    /// Added per active-area column (BlackLevelDeltaH); empty when absent.
    pub cols: Vec<f32>,
}

impl Default for Black {
    /// Black at zero, for one sample a pixel or three.
    fn default() -> Self {
        Black {
            repeat: (1, 1),
            levels: vec![0.0; 3],
            rows: Vec::new(),
            cols: Vec::new(),
        }
    }
}

impl Black {
    /// The black level of sample `s` at active-area row `row`, column `col`.
    /// Not public: it trusts the pattern to be filled, which [`Raw::check`] sees to.
    pub(crate) fn at(&self, row: usize, col: usize, s: usize, cpp: usize) -> f32 {
        self.base(row, col, s, cpp) + self.cols.get(col).copied().unwrap_or(0.0)
    }

    /// [`Black::at`] without the column's delta: columns [`Black::repeat`] apart share it.
    pub(crate) fn base(&self, row: usize, col: usize, s: usize, cpp: usize) -> f32 {
        let (rr, rc) = self.repeat;
        let base = self.levels[((row % rr) * rc + col % rc) * cpp + s];
        base + self.rows.get(row).copied().unwrap_or(0.0)
    }

    /// [`Black::at`] along row `row`, a column to each of `out` from `from` on, without a
    /// division each.
    pub(crate) fn row(&self, row: usize, from: usize, s: usize, cpp: usize, out: &mut [f32]) {
        let mut done = self.repeat.1.min(out.len());
        for (col, o) in out[..done].iter_mut().enumerate() {
            *o = self.base(row, from + col, s, cpp);
        }
        while done < out.len() {
            let more = done.min(out.len() - done);
            out.copy_within(..more, done);
            done += more;
        }
        for (o, across) in out.iter_mut().zip(self.cols.iter().skip(from)) {
            *o += across;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    /// A lens's tables have a value for its middle and corner at least, and never fold the
    /// picture over itself.
    #[gtest]
    fn a_lens_profile_must_be_of_a_lens() {
        let bends = |t: &[f32]| {
            let profile = LensProfile {
                name: String::new(),
                distortion: Some([vec![1.0; 2], t.to_vec(), vec![1.0; 2]]),
                vignetting: None,
            };
            profile.is_usable()
        };
        let dims = |t: &[f32]| {
            let profile = LensProfile {
                name: String::new(),
                distortion: None,
                vignetting: Some(t.to_vec()),
            };
            profile.is_usable()
        };
        for (t, good) in [
            (&[1.0, 1.0][..], true),
            (&[1.0], false),
            (&[], false),
            (&[1.0, 0.1], false),
            (&[1.0, 1.5, 0.7], false),
            (&[1.0, 5.0], false),
            (&[1.0, f32::NAN], false),
            // Thrice as far out in thirds: 2/3, then 0.7 and at last less again.
            (&[1.0, 2.0, 1.05, 1.0], true),
            (&[1.0, 2.0, 1.0, 1.0], false),
            (&[1.0, 2.0, 0.9, 1.0], false),
        ] {
            expect_that!(bends(t), eq(good), "{t:?}");
        }
        for (t, good) in [
            (&[1.0, 0.03][..], true),
            (&[1.0], false),
            (&[1.0, 0.01], false),
            (&[50.0, 1.0], false),
        ] {
            expect_that!(dims(t), eq(good), "{t:?}");
        }
    }

    #[gtest]
    fn floats_must_fill_the_image_too() {
        let (_, file) = crate::dng::tests::seed_files().swap_remove(0);
        let mut raw = crate::decode(&file).unwrap();
        let samples = raw.width * raw.height * raw.cpp;
        for (n, good) in [(samples, true), (samples - 1, false), (samples + 1, true)] {
            raw.floats = Some(vec![0.0; n]);
            expect_that!(raw.check().is_ok(), eq(good), "{n} of {samples}");
        }
    }

    /// Three samples to a pixel need three floats.
    #[gtest]
    fn floats_must_fill_every_plane() {
        let (_, file) = crate::dng::tests::seed_files().swap_remove(0);
        let mut raw = crate::decode(&file).unwrap();
        let pixels = raw.width * raw.height;
        (raw.cpp, raw.cfa) = (3, None);
        raw.data = vec![0; pixels * 3];
        raw.black = Black::default();
        for (n, good) in [(pixels * 3, true), (pixels * 3 - 1, false), (pixels, false)] {
            raw.floats = Some(vec![0.0; n]);
            expect_that!(raw.check().is_ok(), eq(good), "{n} of {pixels} x 3");
        }
    }
}
