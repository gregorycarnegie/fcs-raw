//! The settings a picture is developed by: what is asked for on top of what its file says,
//! versioned so that a saved edit opens in later releases and gives the same picture.

use super::WhiteBalance;
use super::curve::Curve;
use super::mask::Mask;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};

/// The version [`DevelopParams`] are written in.
pub const PARAMS_VERSION: u32 = 1;

/// Settings to develop a picture by. The default leaves everything to the file: `None` and
/// `file` values are looked up in the [`Raw`](crate::Raw) at every render and never copied here, so an edit saved
/// says only what was changed.
///
/// Numbers without a unit run from -1 to 1 (or from 0), 0 changing nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct DevelopParams {
    /// The version these were made for: [`PARAMS_VERSION`].
    pub version: u32,
    /// Whose colours the picture gets.
    pub rendering: Rendering,
    /// The name of the DCP profile the edit was made with, which must then be the one given to
    /// the [`Editor`](super::Editor): it is not saved with the edit.
    pub profile: Option<String>,
    /// The exposure 0 EV stands for, in EV: `None` for the file's own (`Raw::exposure`).
    pub baseline_exposure: Option<f32>,
    /// Exposure over the baseline, in EV: -16 to 16.
    pub exposure: f32,
    /// The light to balance white for.
    pub white_balance: WhiteBalance,
    /// What is done to the sensor's samples.
    pub sensor: SensorParams,
    /// Lens corrections.
    pub optics: OpticsParams,
    /// Noise and sharpness.
    pub detail: DetailParams,
    /// Light and dark.
    pub tone: ToneParams,
    /// Curves, applied after the display mapping.
    pub curves: CurveParams,
    /// Colour.
    pub color: ColorParams,
    /// How the scene's light becomes the display's.
    pub display: Display,
    /// Crop, rotation and perspective.
    pub frame: FrameParams,
    /// Changes to parts of the picture, applied together.
    pub local: Vec<LocalEdit>,
}

impl Default for DevelopParams {
    fn default() -> Self {
        Self {
            version: PARAMS_VERSION,
            rendering: Rendering::default(),
            profile: None,
            baseline_exposure: None,
            exposure: 0.0,
            white_balance: WhiteBalance::default(),
            sensor: SensorParams::default(),
            optics: OpticsParams::default(),
            detail: DetailParams::default(),
            tone: ToneParams::default(),
            curves: CurveParams::default(),
            color: ColorParams::default(),
            display: Display::default(),
            frame: FrameParams::default(),
            local: Vec::new(),
        }
    }
}

/// Whose colours a picture gets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Rendering {
    /// As decoded: a profile's colours, look and tone curve where the file or the caller has one,
    /// and otherwise colours matched to the file's preview.
    #[default]
    File,
    /// Measured colour, without a look: the profile's matrices and hue/saturation map, or the
    /// typical matrix of the maker's cameras, which the camera's picture style has no part in.
    Calibrated,
    /// Measured colour, without a look or a tone curve.
    Neutral,
    /// Colours matched to the file's preview, picture style and all; the file's own where there
    /// is no preview to match.
    PreviewMatched,
}

/// What is done to the sensor's samples.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct SensorParams {
    /// Replace samples that stand out from every neighbour of their colour.
    pub hot_pixels: bool,
    /// Even out the two greens of a Bayer sensor, which differ on some.
    pub green_balance: bool,
    /// How colour is made up between the samples.
    pub demosaic: Demosaic,
    /// What is done where the sensor clipped.
    pub highlights: Highlights,
}

/// A demosaic.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Demosaic {
    /// The one [`Raw::develop`](crate::Raw::develop) uses.
    #[default]
    Fast,
    /// More detail and fewer false colours, slower: LMMSE for Bayer, and one pass of
    /// directions chosen by homogeneity for X-Trans.
    Detail,
    /// As `Detail`, with X-Trans's directions refined twice more.
    DetailThreePass,
}

/// What is done with colours of which some clipped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Highlights {
    /// Cut every colour where the first clips: whites stay white.
    #[default]
    Clip,
    /// Make up those that clipped from the pixel's others, as `Raw::recover_highlights`.
    Pixel,
    /// Make up those that clipped from the pixel's others and the colour of its surroundings.
    Spatial,
}

/// Lens corrections.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct OpticsParams {
    /// Correct distortion and lateral colour, by the file's own data or else the lens profile
    /// given to the editor.
    pub distortion: bool,
    /// Correct darkened corners by the lens profile, unless the file's own gains were applied
    /// as it was decoded.
    pub vignetting: bool,
    /// Distortion to take out besides, positive for a barrel's: -1 to 1, a tenth of the
    /// half diagonal at 1.
    pub barrel: f32,
    /// Lateral colour to take out besides: how much larger red's image is than green's, in
    /// thousandths, then blue's. -10 to 10.
    pub red_blue_scale: [f32; 2],
    /// Light to add to the corners besides, in EV: -4 to 4.
    pub corners: f32,
    /// Purple and green fringes to take out along bright edges, 0 to 1.
    pub defringe: f32,
}

impl Default for OpticsParams {
    fn default() -> Self {
        Self {
            distortion: true,
            vignetting: true,
            barrel: 0.0,
            red_blue_scale: [0.0; 2],
            corners: 0.0,
            defringe: 0.0,
        }
    }
}

/// Noise and sharpness.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct DetailParams {
    /// Noise to take out of brightness, in the sensor's linear light: 0 to 1.
    pub luminance_noise: f32,
    /// Noise to take out of colour: 0 to 1.
    pub color_noise: f32,
    /// Smooth false colours of fine patterns after the demosaic.
    pub color_filter: bool,
    /// Sharpening of what the lens and sensor blurred, before anything is resized.
    pub capture: Sharpen,
    /// Sharpening for display or print, of the pixels at the size they are rendered.
    pub output: Sharpen,
}

/// An unsharp mask of brightness.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sharpen {
    /// How much of the detail to add again: 0 to 3.
    pub amount: f32,
    /// The size of the detail, as a Gaussian's deviation in pixels: 0.3 to 3.
    pub radius: f32,
}

impl Default for Sharpen {
    fn default() -> Self {
        Self {
            amount: 0.0,
            radius: 0.8,
        }
    }
}

/// Light and dark, before the display mapping.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ToneParams {
    /// Contrast about middle grey.
    pub contrast: f32,
    /// Bright areas, their detail kept.
    pub highlights: f32,
    /// Dark areas, their detail kept.
    pub shadows: f32,
    /// The brightest tones.
    pub whites: f32,
    /// The darkest tones.
    pub blacks: f32,
    /// Contrast of fine structure, a hundredth of the picture across.
    pub texture: f32,
    /// Contrast of large structure, a twentieth of the picture across.
    pub clarity: f32,
    /// Haze to take out; less than 0 adds it.
    pub dehaze: f32,
}

/// Curves from and to values in 0..1 of the picture as sRGB's transfer curve encodes them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct CurveParams {
    /// Applied to all three channels first.
    pub parametric: ParametricCurve,
    /// Applied to all three channels.
    pub master: Curve,
    /// Applied to red, green and blue.
    pub channels: [Curve; 3],
}

/// A curve by how much four ranges of tones are raised.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ParametricCurve {
    /// About 7/8.
    pub highlights: f32,
    /// About 5/8.
    pub lights: f32,
    /// About 3/8.
    pub darks: f32,
    /// About 1/8.
    pub shadows: f32,
}

/// Colour, after the display mapping, in Oklab.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct ColorParams {
    /// Saturation of every colour: -1 is grey, 1 twice it.
    pub saturation: f32,
    /// Saturation of dull colours, skin's less.
    pub vibrance: f32,
    /// Reds, oranges, yellows, greens, aquas, blues, purples and magentas, by hue.
    pub mixer: [Mix; 8],
    /// Tints of the dark tones, the middle ones, the bright ones, and all.
    pub grading: Grading,
}

/// A change to colours of about one hue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Mix {
    /// Hue, 45 degrees at 1: towards the next of [`ColorParams::mixer`].
    pub hue: f32,
    /// Saturation.
    pub saturation: f32,
    /// Lightness.
    pub luminance: f32,
}

/// Colour by tone. Split toning is `shadows` and `highlights` alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Grading {
    /// Dark tones.
    pub shadows: Tint,
    /// Middle tones.
    pub midtones: Tint,
    /// Bright tones.
    pub highlights: Tint,
    /// All of them.
    pub global: Tint,
    /// Where dark meets bright: less than 0 gives more to the bright tones.
    pub balance: f32,
}

/// A colour to add.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tint {
    /// Its hue in Oklab, in degrees: 29 is red, 110 yellow, 142 green, 264 blue.
    pub hue: f32,
    /// How much of it: 0 to 1.
    pub saturation: f32,
    /// Lightness.
    pub luminance: f32,
}

/// How the scene's light becomes the display's, 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum Display {
    /// The rendering's own tone curve, brighter light than it goes to rolled off below white.
    #[default]
    Rendering,
    /// None: cut at white.
    Linear,
    /// A film-like curve.
    Filmic(Filmic),
    /// After AgX (Troy Sobotka): colours are drawn together, taken through a curve of the
    /// logarithm of each and drawn apart, so bright ones fade slowly to white. Bright colours
    /// wider than sRGB come out within it.
    Agx,
    /// Close to ACES 1.0's rendering for SDR displays, by Narkowicz's fit, in ACEScg.
    Aces,
}

/// A film-like curve, from the logarithm of light to the display's encoded value. Middle grey is
/// what the rendering's own tone curve shows as 18%, so that this comes out about as bright.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Filmic {
    /// The slope at middle grey: 1 to 5.
    pub contrast: f32,
    /// How suddenly the dark end levels off: 0.5 to 5.
    pub toe: f32,
    /// How suddenly the bright end does: 0.5 to 5.
    pub shoulder: f32,
    /// The light that becomes black, in EV about middle grey: -16 to -2.
    pub black: f32,
    /// The light that becomes white: 1 to 16.
    pub white: f32,
    /// How much of their colour highlights lose on the way to white: 0 to 1.
    pub desaturation: f32,
}

impl Default for Filmic {
    fn default() -> Self {
        Self {
            contrast: 2.2,
            toe: 1.5,
            shoulder: 1.5,
            black: -8.0,
            white: 4.0,
            desaturation: 0.5,
        }
    }
}

/// Crop, rotation and perspective.
///
/// Four frames follow each other. The *sensor's* is the active area's, in stored pixels; lens
/// corrections are about its centre. The *upright* one is the default crop after them, turned
/// by the EXIF orientation: 0 to 1 across and down it are what masks are placed in, so they
/// stay on their subject whatever the crop. The *straightened* one is as large, the picture in
/// it first put in perspective and then turned about its centre. The crop is a part of that,
/// and is what is rendered.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct FrameParams {
    /// Degrees to turn the picture by, clockwise: -180 to 180.
    pub angle: f32,
    /// Perspective: how much smaller the picture's top is made than its bottom, -1 to 1.
    pub vertical: f32,
    /// How much smaller its left is made than its right.
    pub horizontal: f32,
    /// The crop: left, top, width and height as fractions of the straightened frame. `None` for
    /// as much as has picture everywhere, in the picture's own proportions.
    pub crop: Option<[f32; 4]>,
    /// The orientation to use, 1 to 8 as EXIF counts them; `None` for the file's.
    pub orientation: Option<u16>,
}

impl Default for FrameParams {
    fn default() -> Self {
        Self {
            angle: 0.0,
            vertical: 0.0,
            horizontal: 0.0,
            crop: None,
            orientation: None,
        }
    }
}

/// A change to part of a picture.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct LocalEdit {
    /// Which part, and how much of the change each pixel gets.
    pub mask: Mask,
    /// Exposure, in EV.
    pub exposure: f32,
    /// Added to the global ones.
    pub tone: ToneParams,
    /// Warmer (more than 0) or cooler, by a third of a stop of red against blue at 1.
    pub warmth: f32,
    /// More magenta (more than 0) or greener, by a third of a stop of green.
    pub tint: f32,
    /// Saturation.
    pub saturation: f32,
}

impl DevelopParams {
    /// These settings as JSON.
    pub fn to_json(&self) -> String {
        // Not a map with keys that are not text, nor a type that fails: nothing can go wrong.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Settings saved by this release or an earlier one, brought up to date. Refuses those of
    /// a later one and any it does not know, which the picture would come out without.
    pub fn from_json(json: &str) -> Result<Self> {
        let value = serde_json::from_str(json).map_err(unreadable)?;
        let params: Self = serde_json::from_value(migrated(value)?).map_err(unreadable)?;
        params.check()?;
        Ok(params)
    }

    /// These settings with those a preset names in their place: a preset is part of what
    /// [`DevelopParams::to_json`] writes, `{"tone":{"contrast":0.2}}` say. `null` resets one.
    pub fn with_preset(&self, json: &str) -> Result<Self> {
        let preset = serde_json::from_str(json).map_err(unreadable)?;
        let mut value = serde_json::to_value(self).map_err(unreadable)?;
        let plain = serde_json::to_value(Self::default()).map_err(unreadable)?;
        merge(&mut value, migrated(preset)?, Some(&plain));
        let params: Self = serde_json::from_value(value).map_err(unreadable)?;
        params.check()?;
        Ok(params)
    }

    /// Refuses values outside their ranges, those that are not numbers among them.
    pub fn check(&self) -> Result<()> {
        let mut wrong = None;
        let mut within = |name: &'static str, values: &[f32], least: f32, most: f32| {
            if values.iter().any(|v| !(least..=most).contains(v)) {
                wrong = Some(name);
            }
        };
        within(
            "version",
            &[self.version as f32],
            1.0,
            PARAMS_VERSION as f32,
        );
        within("exposure", &[self.exposure], -16.0, 16.0);
        within(
            "baseline_exposure",
            self.baseline_exposure.as_slice(),
            -16.0,
            16.0,
        );
        let o = &self.optics;
        within("optics.barrel", &[o.barrel], -1.0, 1.0);
        within("optics.red_blue_scale", &o.red_blue_scale, -10.0, 10.0);
        within("optics.corners", &[o.corners], -4.0, 4.0);
        within("optics.defringe", &[o.defringe], 0.0, 1.0);
        let d = &self.detail;
        within("detail", &[d.luminance_noise, d.color_noise], 0.0, 1.0);
        within(
            "detail.amount",
            &[d.capture.amount, d.output.amount],
            0.0,
            3.0,
        );
        within(
            "detail.radius",
            &[d.capture.radius, d.output.radius],
            0.3,
            3.0,
        );
        for tone in [&self.tone]
            .into_iter()
            .chain(self.local.iter().map(|l| &l.tone))
        {
            let values = [
                tone.contrast,
                tone.highlights,
                tone.shadows,
                tone.whites,
                tone.blacks,
                tone.texture,
                tone.clarity,
                tone.dehaze,
            ];
            within("tone", &values, -1.0, 1.0);
        }
        let p = &self.curves.parametric;
        within(
            "curves.parametric",
            &[p.highlights, p.lights, p.darks, p.shadows],
            -1.0,
            1.0,
        );
        let c = &self.color;
        within(
            "color",
            &[c.saturation, c.vibrance, c.grading.balance],
            -1.0,
            1.0,
        );
        for mix in &c.mixer {
            within(
                "color.mixer",
                &[mix.hue, mix.saturation, mix.luminance],
                -1.0,
                1.0,
            );
        }
        let g = &c.grading;
        for tint in [&g.shadows, &g.midtones, &g.highlights, &g.global] {
            within("color.grading", &[tint.hue], -360.0, 360.0);
            within("color.grading", &[tint.saturation], 0.0, 1.0);
            within("color.grading", &[tint.luminance], -1.0, 1.0);
        }
        if let Display::Filmic(f) = &self.display {
            within("display.filmic", &[f.contrast], 1.0, 5.0);
            within("display.filmic", &[f.toe, f.shoulder], 0.5, 5.0);
            within("display.filmic", &[f.black], -16.0, -2.0);
            within("display.filmic", &[f.white], 1.0, 16.0);
            within("display.filmic", &[f.desaturation], 0.0, 1.0);
        }
        let f = &self.frame;
        within("frame.angle", &[f.angle], -180.0, 180.0);
        within("frame", &[f.vertical, f.horizontal], -1.0, 1.0);
        if let Some([x, y, w, h]) = f.crop {
            within("frame.crop", &[x, y], 0.0, 1.0);
            within("frame.crop", &[w, h], 1e-4, 1.0);
            within("frame.crop", &[x + w, y + h], 0.0, 1.0 + 1e-6);
        }
        within(
            "frame.orientation",
            &[f32::from(f.orientation.unwrap_or(1))],
            1.0,
            8.0,
        );
        for l in &self.local {
            within("local.exposure", &[l.exposure], -16.0, 16.0);
            within("local", &[l.warmth, l.tint, l.saturation], -1.0, 1.0);
        }
        let curves = [&self.curves.master]
            .into_iter()
            .chain(&self.curves.channels);
        if curves.into_iter().any(|curve| !curve.is_usable()) {
            wrong = Some("curves");
        }
        if self.local.iter().any(|l| !l.mask.is_usable()) {
            wrong = Some("local.mask");
        }
        match wrong {
            Some(name) => Err(Error::Inconsistent(format!(
                "develop setting {name} is out of range"
            ))),
            None => Ok(()),
        }
    }
}

fn unreadable(e: serde_json::Error) -> Error {
    Error::Damaged(format!("develop settings do not read: {e}"))
}

/// What takes saved settings from each version to the next, from version 1 on: whoever changes the
/// shape of [`DevelopParams`] raises [`PARAMS_VERSION`] and adds a step.
const MIGRATIONS: [Migration; PARAMS_VERSION as usize - 1] = [];

type Migration = fn(&mut serde_json::Map<String, serde_json::Value>);

/// Saved settings in the current version's shape. Those that name no version are read as this
/// one's: written by hand.
fn migrated(value: serde_json::Value) -> Result<serde_json::Value> {
    migrated_by(value, &MIGRATIONS)
}

fn migrated_by(mut value: serde_json::Value, steps: &[Migration]) -> Result<serde_json::Value> {
    let current = steps.len() as u64 + 1;
    let Some(map) = value.as_object_mut() else {
        return Err("develop settings are not a JSON object".into());
    };
    let version = match map.get("version") {
        None => current,
        Some(v) => v
            .as_u64()
            .ok_or("develop settings have no usable version")?,
    };
    if !(1..=current).contains(&version) {
        return Err(Error::Unsupported(format!(
            "develop settings are of version {version}, and this release reads 1 to {current}"
        )));
    }
    steps[version as usize - 1..]
        .iter()
        .for_each(|step| step(map));
    map.insert("version".into(), current.into());
    Ok(value)
}

/// `value` with what `over` has in its place, objects a field at a time, and `null` standing for
/// what `plain` has.
fn merge(
    value: &mut serde_json::Value,
    over: serde_json::Value,
    plain: Option<&serde_json::Value>,
) {
    use serde_json::Value::{Null, Object};
    match (value, over) {
        (Object(value), Object(over)) => {
            for (key, over) in over {
                let plain = plain.and_then(|p| p.get(&key));
                merge(value.entry(key).or_insert(Null), over, plain);
            }
        }
        (value, Null) => *value = plain.cloned().unwrap_or(Null),
        (value, over) => *value = over,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use rstest::rstest;

    #[gtest]
    fn settings_go_there_and_back() {
        let mut p = DevelopParams {
            exposure: -0.7,
            white_balance: WhiteBalance::Temperature {
                kelvin: 4321.5,
                tint: 7.0,
            },
            display: Display::Filmic(Filmic::default()),
            ..DevelopParams::default()
        };
        p.curves.master = Curve(vec![[0.0, 0.0], [0.4, 0.5], [1.0, 1.0]]);
        p.frame.crop = Some([0.1, 0.2, 0.3, 0.4]);
        p.local.push(LocalEdit {
            exposure: 0.5,
            ..LocalEdit::default()
        });
        expect_that!(DevelopParams::from_json(&p.to_json()), ok(eq(&p)));
        // Nothing the file decides is written as a value.
        let plain = DevelopParams::default().to_json();
        expect_that!(plain, contains_substring(r#""baseline_exposure":null"#));
        expect_that!(plain, contains_substring(r#""white_balance":"as_shot""#));
    }

    #[gtest]
    fn a_preset_changes_only_what_it_names() {
        let mut p = DevelopParams::default();
        p.tone.shadows = 0.3;
        p.baseline_exposure = Some(1.0);
        let preset = r#"{"tone":{"contrast":0.2},"baseline_exposure":null}"#;
        let got = p.with_preset(preset).unwrap();
        expect_that!((got.tone.contrast, got.tone.shadows), eq((0.2, 0.3)));
        expect_that!(got.baseline_exposure, none());
        expect_that!(
            p.with_preset(r#"{"tone":null}"#).unwrap().tone,
            eq(ToneParams::default())
        );
        expect_that!(
            p.with_preset(r#"{"tone":{"contrats":0.2}}"#),
            err(anything())
        );
        expect_that!(p.with_preset("[1]"), err(anything()));
    }

    #[gtest]
    fn old_settings_are_brought_up_to_date_and_later_ones_refused() {
        // As version 2 will, should it rename a setting, and version 3 rescale it.
        let steps: [Migration; 2] = [
            |map| {
                if let Some(v) = map.remove("exposure") {
                    map.insert("ev".into(), v);
                }
            },
            |map| {
                let v = map.get("ev").and_then(serde_json::Value::as_f64);
                map.insert("ev".into(), (v.unwrap_or(0.0) * 2.0).into());
            },
        ];
        let read = |json| migrated_by(serde_json::from_str(json).unwrap(), &steps);
        let now = serde_json::json!({"version": 3, "ev": 3.0});
        expect_that!(read(r#"{"version":1,"exposure":1.5}"#), ok(eq(&now)));
        expect_that!(read(r#"{"version":2,"ev":1.5}"#), ok(eq(&now)));
        expect_that!(read(r#"{"version":3,"ev":3.0}"#), ok(eq(&now)));
        expect_that!(read(r#"{"ev":3.0}"#), ok(eq(&now)));
        for version in ["0", "4", "-1", "\"1\""] {
            let saved = format!(r#"{{"version":{version}}}"#);
            expect_that!(DevelopParams::from_json(&saved), err(anything()));
        }
        let later = DevelopParams::from_json(r#"{"version":2}"#).unwrap_err();
        expect_that!(later, eq(&Error::Unsupported(later.to_string())));
    }

    #[rstest]
    #[case::exposure(r#"{"version":1,"exposure":17}"#)]
    #[case::tone(r#"{"version":1,"tone":{"contrast":-1.1}}"#)]
    #[case::crop(r#"{"version":1,"frame":{"crop":[0.5,0,0.6,1]}}"#)]
    #[case::orientation(r#"{"version":1,"frame":{"orientation":9}}"#)]
    #[case::local(r#"{"version":1,"local":[{"tone":{"dehaze":2}}]}"#)]
    #[case::curve(r#"{"version":1,"curves":{"master":[[0,0],[0,1]]}}"#)]
    #[case::unknown(r#"{"version":1,"sharpness":1}"#)]
    #[case::not_json("exposure=1")]
    fn settings_out_of_range_are_refused(#[case] json: &str) {
        assert_that!(DevelopParams::from_json(json), err(anything()));
    }

    #[gtest]
    fn limits_are_checked_on_their_own() {
        let checked = |change: &dyn Fn(&mut DevelopParams)| {
            let mut p = DevelopParams::default();
            change(&mut p);
            p.check().is_ok()
        };
        let film = |black: f32| {
            checked(&|p| {
                p.display = Display::Filmic(Filmic {
                    black,
                    ..Filmic::default()
                });
            })
        };
        expect_that!(
            [-17.0, -16.0, -2.0, -1.0].map(film),
            eq([false, true, true, false])
        );
        let crop = |crop| checked(&|p| p.frame.crop = Some(crop));
        expect_that!(crop([0.5, 0.5, 0.5, 0.5]), eq(true));
        expect_that!(crop([0.0, 0.5, 0.5, 0.8]), eq(false));
        expect_that!(crop([0.5, 0.0, 0.8, 0.5]), eq(false));
    }
}
