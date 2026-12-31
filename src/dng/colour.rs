//! A DNG's colour: its matrices blended for the shot, its neutral, and its profile's maps and
//! tone curve; and the same of a camera profile in a file of its own (DCP).

use super::{BASELINE_EXPOSURE_OFFSET, UNIQUE_CAMERA_MODEL, gain_table};
use crate::develop::color::{self, HueSatMap, IDENTITY};
use crate::metadata::Value;
use crate::tiff::write::{Directory, signed, unsigned};
use crate::tiff::{Ifd, Tiff};
use crate::{Error, GainTableMap, Raw, Result};

pub(crate) const COLOR_MATRIX: [u16; 3] = [50721, 50722, 52531];
pub(crate) const CAMERA_CALIBRATION: [u16; 3] = [50723, 50724, 52530];
pub(crate) const ANALOG_BALANCE: u16 = 50727;
pub(crate) const AS_SHOT_NEUTRAL: u16 = 50728;
pub(crate) const AS_SHOT_WHITE_XY: u16 = 50729;
pub(crate) const CALIBRATION_ILLUMINANT: [u16; 3] = [50778, 50779, 52529];
/// The light itself, where the illuminant is 255, "other".
pub(crate) const ILLUMINANT_DATA: [u16; 3] = [52533, 52534, 52535];
pub(crate) const CAMERA_CALIBRATION_SIGNATURE: u16 = 50931;
pub(crate) const PROFILE_CALIBRATION_SIGNATURE: u16 = 50932;
pub(crate) const PROFILE_NAME: u16 = 50936;
pub(crate) const FORWARD_MATRIX: [u16; 3] = [50964, 50965, 52532];
pub(crate) const PROFILE_HUE_SAT_MAP_DIMS: u16 = 50937;
pub(crate) const PROFILE_HUE_SAT_MAP_DATA: [u16; 3] = [50938, 50939, 52537];
pub(crate) const PROFILE_HUE_SAT_MAP_ENCODING: u16 = 51107;
pub(crate) const PROFILE_TONE_CURVE: u16 = 50940;
pub(crate) const PROFILE_LOOK_TABLE_DIMS: u16 = 50981;
pub(crate) const PROFILE_LOOK_TABLE_DATA: u16 = 50982;
pub(crate) const PROFILE_LOOK_TABLE_ENCODING: u16 = 51108;
/// Hue/saturation map divisions refused beyond: Adobe's profiles use a few thousand.
pub(crate) const MAX_MAP_DIVISIONS: usize = 1 << 20;

pub(crate) type Matrix = [[f32; 3]; 3];

pub(crate) fn matrix(values: &[f64]) -> Option<Matrix> {
    (values.len() == 9)
        .then(|| std::array::from_fn(|r| std::array::from_fn(|c| values[r * 3 + c] as f32)))
}

/// A tone curve's (input, output) points.
pub(crate) type Points = Vec<[f32; 2]>;

/// The profile's look table and tone curve, when each is usable.
pub(crate) fn look_and_tone(
    tiff: &Tiff,
    ifd0: &Ifd,
) -> Result<(Option<HueSatMap>, Option<Points>)> {
    let look = match map_shape(
        tiff,
        ifd0,
        PROFILE_LOOK_TABLE_DIMS,
        PROFILE_LOOK_TABLE_ENCODING,
    )? {
        Some((divisions, srgb_value)) => map_entries(
            tiff,
            ifd0,
            PROFILE_LOOK_TABLE_DATA,
            divisions.iter().product(),
        )?
        .map(|entries| HueSatMap {
            divisions,
            srgb_value,
            entries,
        }),
        None => None,
    };
    // At least two points, rising strictly in x from 0 to 1, all finite.
    let tone = tiff.get(ifd0, PROFILE_TONE_CURVE)?.and_then(|v| {
        let (points, rest) = v.as_chunks::<2>();
        let points: Vec<[f32; 2]> = points.iter().map(|p| p.map(|x| x as f32)).collect();
        let usable = rest.is_empty()
            && points.len() >= 2
            && points.iter().flatten().all(|x| x.is_finite())
            && points.windows(2).all(|w| w[0][0] < w[1][0])
            && points[0][0] == 0.0
            && points[points.len() - 1][0] == 1.0;
        usable.then_some(points)
    });
    Ok((look, tone))
}

/// One colour calibration: its light's chromaticity and colour temperature, its ColorMatrix,
/// CameraCalibration and ForwardMatrix, and its hue/saturation map's entries.
#[derive(Clone, Debug, PartialEq)]
struct Calibration {
    xy: [f32; 2],
    kelvin: f32,
    cm: Matrix,
    cc: Matrix,
    fm: Option<Matrix>,
    map: Option<Vec<[f32; 3]>>,
}

/// A camera's colour profile, a DNG's own or one from a DCP file: how its colours are matched to
/// real ones under one to three lights, so that they can be again when the white balance is
/// changed, and how the picture is then rendered.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorProfile {
    name: Option<String>,
    camera: Option<String>,
    calibrations: Vec<Calibration>,
    analog_balance: [f32; 3],
    /// What the calibrations of single cameras are matched with.
    signature: String,
    /// The hue/saturation maps' divisions and whether their value is encoded.
    shape: Option<([usize; 3], bool)>,
    look_table: Option<HueSatMap>,
    tone_curve: Option<Points>,
    pub(crate) exposure_offset: f32,
    gains: Option<GainTableMap>,
}

/// The light a picture was taken in, as told to a [`ColorProfile`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Light {
    /// By what the camera makes of white.
    Neutral([f32; 3]),
    /// By its chromaticity.
    Xy([f32; 2]),
}

/// A [`ColorProfile`] for one light.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Lit {
    pub xy: [f32; 2],
    pub neutral: [f32; 3],
    pub xyz_to_cam: Matrix,
    pub hue_sat_map: Option<HueSatMap>,
}

/// The CIE 1931 colour matching functions at a wavelength in nanometres, by the fit of Wyman,
/// Sloan and Shirley ("Simple Analytic Approximations to the CIE XYZ Color Matching Functions",
/// JCGT 2, 2013): near enough that illuminant A's spectrum comes to 2889 K, not 2856.
fn matching(nm: f64) -> [f64; 3] {
    let lobe = |at: f64, below: f64, above: f64| {
        let t = (nm - at) * if nm < at { below } else { above };
        (-0.5 * t * t).exp()
    };
    [
        0.362 * lobe(442.0, 0.0624, 0.0374) + 1.056 * lobe(599.8, 0.0264, 0.0323)
            - 0.065 * lobe(501.1, 0.0490, 0.0382),
        0.821 * lobe(568.8, 0.0213, 0.0247) + 0.286 * lobe(530.9, 0.0613, 0.0322),
        1.217 * lobe(437.0, 0.0845, 0.0278) + 0.681 * lobe(459.0, 0.0385, 0.0725),
    ]
}

/// The white of an IlluminantData tag: a chromaticity, or a spectrum seen from 360 to 830 nm,
/// linear between its samples and level past them.
fn white_of_data(data: &[u8], little: bool) -> Option<[f32; 3]> {
    let word = |at: usize| -> Option<u32> {
        let b = data.get(at..at + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };
    let ratio = |at: usize| -> Option<f64> {
        let (n, d) = (word(at)?, word(at + 4)?);
        (d != 0).then(|| f64::from(n) / f64::from(d))
    };
    let kind = data.get(..2)?;
    let kind = if little { kind[0] } else { kind[1] };
    let xy = if kind == 0 {
        [ratio(2)? as f32, ratio(10)? as f32]
    } else {
        let n = word(2)? as usize;
        let (from, step) = (ratio(6)?, ratio(14)?);
        // A spectrum by the nanometre is under 500 samples.
        if !(2..=1 << 14).contains(&n) || step <= 0.0 {
            return None;
        }
        let power = (0..n)
            .map(|i| ratio(22 + i * 8))
            .collect::<Option<Vec<_>>>()?;
        let mut xyz = [0.0f64; 3];
        for nm in 360..=830 {
            let at = ((f64::from(nm) - from) / step).clamp(0.0, (n - 1) as f64);
            let i = (at as usize).min(n - 2);
            let light = power[i] + (power[i + 1] - power[i]) * (at - i as f64);
            let seen = matching(f64::from(nm));
            (0..3).for_each(|k| xyz[k] += light * seen[k]);
        }
        color::xyz_to_xy(xyz.map(|v| v as f32))?
    };
    (xy[0] > 0.0 && xy[1] > 0.0 && xy[0] + xy[1] < 1.0).then(|| color::xy_to_xyz(xy))
}

/// A hue/saturation map's or look table's divisions (tag `dims`) and value encoding (tag
/// `encoding`), when they make a usable table.
pub(crate) fn map_shape(
    tiff: &Tiff,
    ifd0: &Ifd,
    dims: u16,
    encoding: u16,
) -> Result<Option<([usize; 3], bool)>> {
    let dims = match tiff.get(ifd0, dims)?.as_deref() {
        Some(&[h, s]) => [h, s, 1.0],
        Some(&[h, s, v]) => [h, s, v],
        _ => return Ok(None),
    }
    .map(|d| d as usize);
    let usable = dims[0] >= 1
        && dims[1] >= 2
        && dims[2] >= 1
        && dims[0]
            .checked_mul(dims[1])
            .and_then(|n| n.checked_mul(dims[2]))
            .is_some_and(|n| n <= MAX_MAP_DIVISIONS);
    let srgb = tiff.uint_or(ifd0, encoding, 0)? == 1;
    Ok(usable.then_some((dims, srgb)))
}

/// A map table of `divisions` entries, when it has them all and every one is finite with
/// non-negative scales.
pub(crate) fn map_entries(
    tiff: &Tiff,
    ifd0: &Ifd,
    tag: u16,
    divisions: usize,
) -> Result<Option<Vec<[f32; 3]>>> {
    let fine = |e: &[f32; 3]| e.iter().all(|x| x.is_finite()) && e[1] >= 0.0 && e[2] >= 0.0;
    Ok(tiff
        .get(ifd0, tag)?
        .filter(|v| v.len() == divisions * 3)
        .map(|v| -> Vec<[f32; 3]> {
            let (entries, _) = v.as_chunks::<3>();
            entries.iter().map(|e| e.map(|x| x as f32)).collect()
        })
        .filter(|entries| entries.iter().all(fine)))
}

/// Three positive values, or `None`.
pub(crate) fn positive(values: Option<Vec<f64>>) -> Option<[f32; 3]> {
    values
        .filter(|v| v.len() == 3 && v.iter().all(|&x| x > 0.0))
        .map(|v| [v[0] as f32, v[1] as f32, v[2] as f32])
}

/// Puts `map` in a DNG's first directory, as the profile's look table or as its one
/// hue/saturation map.
pub(crate) fn write_map(out: &mut Directory, map: Option<&HueSatMap>, look: bool) {
    let (dims, data, encoding) = match look {
        true => (
            PROFILE_LOOK_TABLE_DIMS,
            PROFILE_LOOK_TABLE_DATA,
            PROFILE_LOOK_TABLE_ENCODING,
        ),
        false => (
            PROFILE_HUE_SAT_MAP_DIMS,
            PROFILE_HUE_SAT_MAP_DATA[0],
            PROFILE_HUE_SAT_MAP_ENCODING,
        ),
    };
    if let Some(map) = map {
        write_shape(out, dims, encoding, (map.divisions, map.srgb_value));
        out.set(data, Value::Float(map.entries.as_flattened().to_vec()));
    }
}

fn write_shape(out: &mut Directory, dims: u16, encoding: u16, shape: ([usize; 3], bool)) {
    out.set(dims, Value::Long(shape.0.map(|d| d as u32).to_vec()));
    out.set(encoding, Value::Long(vec![shape.1.into()]));
}

impl ColorProfile {
    /// Puts the profile in a DNG's first directory, but for its look table and tone curve, which
    /// a [`Raw`] has too. The second part of the least DNG version that a reader must know.
    pub(crate) fn write(&self, out: &mut Directory) -> Result<u8> {
        let mut version = 4;
        for (i, c) in self.calibrations.iter().enumerate() {
            out.set(COLOR_MATRIX[i], signed(c.cm.as_flattened()));
            out.set(CAMERA_CALIBRATION[i], signed(c.cc.as_flattened()));
            if let Some(fm) = &c.fm {
                out.set(FORWARD_MATRIX[i], signed(fm.as_flattened()));
            }
            // A light with a number of its own, or else its chromaticity.
            let known = (17..=23).find(|&n| {
                let xy = color::white_of(n).and_then(color::xyz_to_xy);
                xy == Some(c.xy)
            });
            out.short(CALIBRATION_ILLUMINANT[i], &[known.unwrap_or(255) as u16]);
            if known.is_none() {
                let parts = c.xy.map(|v| (f64::from(v) * 1e9).round() as u32);
                let words = [parts[0], 1_000_000_000, parts[1], 1_000_000_000];
                let data = words.iter().flat_map(|v| v.to_le_bytes());
                let data = [0, 0].into_iter().chain(data).collect();
                out.set(ILLUMINANT_DATA[i], Value::Undefined(data));
            }
            // A third light, and gain tables, are for the readers that know them.
            if known.is_none() && i < 2 {
                version = 6;
            }
            if let (Some(map), Some(shape)) = (&c.map, self.shape) {
                let [dims, encoding] = [PROFILE_HUE_SAT_MAP_DIMS, PROFILE_HUE_SAT_MAP_ENCODING];
                write_shape(out, dims, encoding, shape);
                let data = Value::Float(map.as_flattened().to_vec());
                out.set(PROFILE_HUE_SAT_MAP_DATA[i], data);
            }
        }
        out.set(ANALOG_BALANCE, unsigned(&self.analog_balance)?);
        out.set(BASELINE_EXPOSURE_OFFSET, signed(&[self.exposure_offset]));
        if let Some(name) = &self.name {
            out.text(PROFILE_NAME, name);
        }
        if !self.signature.is_empty() {
            // Kept only where the two were the same.
            out.text(CAMERA_CALIBRATION_SIGNATURE, &self.signature);
            out.text(PROFILE_CALIBRATION_SIGNATURE, &self.signature);
        }
        if let Some(gains) = &self.gains {
            let (tag, data) = gains.written();
            out.set(tag, Value::Undefined(data));
        }
        Ok(version)
    }

    /// The profile the directory `ifd0` of a DNG or DCP describes; `None` without a colour
    /// matrix. A calibration under a light it does not say is used only when there is no other,
    /// and is read as D65's (Adobe's linear DNG exports).
    pub(crate) fn read(tiff: &Tiff, ifd0: &Ifd) -> Result<Option<Self>> {
        let read = |tag| -> Result<Option<Matrix>> {
            Ok(tiff.get(ifd0, tag)?.as_deref().and_then(matrix))
        };
        let words = |tag| {
            let bytes = tiff.bytes_of(ifd0, tag).ok().flatten()?;
            let text = bytes.split(|&b| b == 0).next()?;
            let text = String::from_utf8_lossy(text).trim().to_owned();
            (!text.is_empty()).then_some(text)
        };
        let shape = map_shape(
            tiff,
            ifd0,
            PROFILE_HUE_SAT_MAP_DIMS,
            PROFILE_HUE_SAT_MAP_ENCODING,
        )?;
        let signature = words(PROFILE_CALIBRATION_SIGNATURE).unwrap_or_default();
        // Measured of one camera against another than the profile's, they would not help.
        let own = words(CAMERA_CALIBRATION_SIGNATURE).unwrap_or_default() == signature;
        let (mut known, mut unknown) = (Vec::new(), Vec::new());
        for i in 0..3 {
            let Some(cm) = read(COLOR_MATRIX[i])? else {
                continue;
            };
            let light = tiff.uint_or(ifd0, CALIBRATION_ILLUMINANT[i], 0)?;
            let white = match light {
                255 => tiff
                    .bytes_of(ifd0, ILLUMINANT_DATA[i])?
                    .and_then(|data| white_of_data(data, tiff.little)),
                _ => color::white_of(light),
            };
            let seen = white.unwrap_or(color::D65);
            let calibration = Calibration {
                xy: color::xyz_to_xy(seen).unwrap_or(color::D65_XY),
                kelvin: color::temperature(seen),
                cm,
                cc: read(CAMERA_CALIBRATION[i])?
                    .filter(|_| own)
                    .unwrap_or(IDENTITY),
                fm: read(FORWARD_MATRIX[i])?,
                map: match shape {
                    Some((d, _)) => {
                        map_entries(tiff, ifd0, PROFILE_HUE_SAT_MAP_DATA[i], d.iter().product())?
                    }
                    None => None,
                },
            };
            let list = if white.is_some() {
                &mut known
            } else {
                &mut unknown
            };
            list.push(calibration);
        }
        let mut calibrations = known;
        if calibrations.is_empty() {
            calibrations.extend(unknown.into_iter().next());
        }
        // A third needs a light of its own.
        if let [a, b, c] = &calibrations[..]
            && (a.xy == c.xy || b.xy == c.xy)
        {
            calibrations.pop();
        }
        if calibrations.is_empty() {
            return Ok(None);
        }
        let (look_table, tone_curve) = look_and_tone(tiff, ifd0)?;
        let offset = tiff.get(ifd0, BASELINE_EXPOSURE_OFFSET)?;
        Ok(Some(Self {
            name: words(PROFILE_NAME),
            camera: words(UNIQUE_CAMERA_MODEL),
            calibrations,
            analog_balance: tiff
                .get(ifd0, ANALOG_BALANCE)
                .ok()
                .flatten()
                .filter(|v| v.len() == 3)
                .map_or([1.0; 3], |v| [v[0] as f32, v[1] as f32, v[2] as f32]),
            signature,
            shape,
            look_table,
            tone_curve,
            exposure_offset: match offset.as_deref() {
                Some(&[v, ..]) if v.is_finite() => v.clamp(-16.0, 16.0) as f32,
                _ => 0.0,
            },
            gains: gain_table::read(tiff, &[ifd0]),
        }))
    }

    /// The profile measured for the camera a file names, of those this crate has.
    #[cfg(feature = "edit")]
    pub(crate) fn measured(make: &str, model: &str, version: u32) -> Option<Self> {
        let (maker, name, colours, forward) = super::measured::of(make, model)?;
        let skin = version > 1;
        // In daylight skin stays as it is: a map that changes nothing, to blend with.
        let map = |light| match light {
            17 => super::measured::skin(),
            _ => vec![[0.0, 1.0, 1.0]; super::measured::SKIN_DIVISIONS.iter().product()],
        };
        let of = |m: &[i16; 9]| matrix(&m.map(|v| f64::from(v) / 1e4));
        let calibrations = [17, 21].into_iter().zip(colours.iter().zip(forward));
        let calibrations = calibrations.filter_map(|(light, (colour, forward))| {
            let white = color::white_of(light)?;
            Some(Calibration {
                xy: color::xyz_to_xy(white)?,
                kelvin: color::temperature(white),
                cm: of(colour)?,
                cc: IDENTITY,
                fm: of(forward),
                map: skin.then(|| map(light)),
            })
        });
        Some(Self {
            name: Some(format!(
                "{maker} {name}, rawtoaces-data{}",
                if skin { ", warm skin" } else { "" }
            )),
            camera: Some(model.to_owned()),
            calibrations: calibrations.collect(),
            analog_balance: [1.0; 3],
            signature: String::new(),
            shape: skin.then_some((super::measured::SKIN_DIVISIONS, false)),
            look_table: None,
            tone_curve: None,
            exposure_offset: 0.0,
            gains: None,
        })
    }

    /// The camera profile in a DCP file.
    pub fn from_dcp(bytes: &[u8]) -> Result<Self> {
        let not = || Error::Unrecognized("not a DCP camera profile".into());
        // A TIFF but for its magic number, "CR".
        let little = match bytes.get(..4).ok_or_else(not)? {
            b"IIRC" => true,
            b"MMCR" => false,
            _ => return Err(not()),
        };
        let tiff = Tiff::like(bytes, little).ok_or_else(not)?;
        let ifd = tiff.ifd(tiff.first_ifd)?;
        Self::read(&tiff, &ifd)?.ok_or_else(|| "DCP camera profile has no colour matrix".into())
    }

    /// The profile's name for itself.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The one camera model it is for, as a DNG's UniqueCameraModel names it.
    pub fn camera(&self) -> Option<&str> {
        self.camera.as_deref()
    }

    /// A hash of what its file says, and of nothing worked out from that, which may improve.
    #[cfg(feature = "edit")]
    pub(crate) fn fingerprint(&self) -> String {
        let mut hash = crate::edit::Fingerprint::default();
        hash.text(self.name().unwrap_or_default());
        hash.text(self.camera().unwrap_or_default());
        hash.text(&self.signature);
        hash.floats(&self.analog_balance);
        hash.floats(&[self.exposure_offset]);
        for c in &self.calibrations {
            hash.floats(&c.xy);
            hash.matrix(Some(&c.cm));
            hash.matrix(Some(&c.cc));
            hash.matrix(c.fm.as_ref());
            hash.floats(c.map.as_deref().unwrap_or_default().as_flattened());
        }
        hash.text(&format!("{:?}", self.shape));
        hash.map(self.look_table());
        hash.floats(self.tone_curve().unwrap_or_default().as_flattened());
        hash.bytes(&self.gains.as_ref().map_or(Vec::new(), |g| g.written().1));
        hash.done()
    }

    /// Its look table, which gives the picture a style rather than true colour.
    pub fn look_table(&self) -> Option<&HueSatMap> {
        self.look_table.as_ref()
    }

    /// Its tone curve, as [`Raw::tone_curve`].
    pub fn tone_curve(&self) -> Option<&[[f32; 2]]> {
        self.tone_curve.as_deref()
    }

    /// Its spatially varying gains (ProfileGainTableMap).
    pub fn gain_table_map(&self) -> Option<&GainTableMap> {
        self.gains.as_ref()
    }

    pub(crate) fn set_gains(&mut self, gains: GainTableMap) {
        self.gains = Some(gains);
    }

    /// How many lights its colours were matched under: one to three.
    pub fn illuminants(&self) -> usize {
        self.calibrations.len()
    }

    /// Whether the profile may be used for the camera of `raw`: it names none, or that one, by
    /// its model or its make and model.
    pub fn fits(&self, raw: &Raw) -> bool {
        let plain = |s: &str| -> String {
            let kept = s.chars().filter(|c| c.is_alphanumeric());
            kept.flat_map(char::to_lowercase).collect()
        };
        let Some(camera) = self.camera.as_deref().map(plain) else {
            return true;
        };
        let of = |s: &Option<String>| s.as_deref().map(plain).unwrap_or_default();
        let (make, model) = (of(&raw.shot.make), of(&raw.shot.model));
        // `NIKON CORPORATION` is `Nikon` to Adobe, whose names start with the make.
        let brand = raw
            .shot
            .make
            .as_deref()
            .and_then(|m| m.split_whitespace().next());
        let brand = brand.map(plain).unwrap_or_default();
        let own = raw
            .profile
            .as_ref()
            .and_then(|p| p.camera.as_deref())
            .map(plain);
        own.as_ref() == Some(&camera)
            || !model.is_empty() && [model.clone(), make + &model, brand + &model].contains(&camera)
    }

    /// This profile for a camera whose own, in its DNG, is `own`: with the analogue balance and
    /// calibration of that one camera, where they were measured against the same reference.
    pub(crate) fn for_camera(&self, own: &ColorProfile) -> Self {
        let mut profile = self.clone();
        profile.analog_balance = own.analog_balance;
        if self.signature == own.signature {
            for c in &mut profile.calibrations {
                c.cc = own.blend(&own.weights(c.xy, c.kelvin), |c| c.cc);
            }
        }
        profile
    }

    /// How much of each calibration to take for light of chromaticity `xy` and `kelvin`. Two are
    /// blended by inverse temperature, as the specification says. It leaves three to the
    /// reader: here each counts by the inverse square of its distance in `xy`, so that a light
    /// they were made under is its own calibration's alone.
    fn weights(&self, xy: [f32; 2], kelvin: f32) -> [f32; 3] {
        match &self.calibrations[..] {
            [_] => [1.0, 0.0, 0.0],
            [one, two] => {
                let g = color::weight(kelvin, one.kelvin, two.kelvin);
                [g, 1.0 - g, 0.0]
            }
            all => {
                let far: [f32; 3] = std::array::from_fn(|i| {
                    let [x, y] = all[i].xy;
                    (x - xy[0]).powi(2) + (y - xy[1]).powi(2)
                });
                if let Some(at) = far.iter().position(|&d| d < 1e-10) {
                    return std::array::from_fn(|i| f32::from(u8::from(i == at)));
                }
                let sum: f32 = far.iter().map(|d| 1.0 / d).sum();
                far.map(|d| 1.0 / d / sum)
            }
        }
    }

    /// The calibrations' matrices blended by `weights`.
    fn blend(&self, weights: &[f32; 3], of: impl Fn(&Calibration) -> Matrix) -> Matrix {
        let mut parts = self.calibrations.iter().zip(weights);
        let part = |(c, &w): (&Calibration, &f32)| of(c).map(|row| row.map(|v| v * w));
        let first = parts.next().map_or(IDENTITY, part);
        parts.map(part).fold(first, |sum, m| {
            std::array::from_fn(|r| std::array::from_fn(|c| sum[r][c] + m[r][c]))
        })
    }

    /// XYZ to camera in light of chromaticity `xy`, AnalogBalance times CameraCalibration, and
    /// the calibrations' weights.
    fn at(&self, xy: [f32; 2]) -> (Matrix, Matrix, [f32; 3]) {
        let weights = self.weights(xy, color::temperature(color::xy_to_xyz(xy)));
        let abcc = color::mul(
            &color::diag(self.analog_balance),
            &self.blend(&weights, |c| c.cc),
        );
        (
            color::mul(&abcc, &self.blend(&weights, |c| c.cm)),
            abcc,
            weights,
        )
    }

    /// The light the camera makes `neutral` of: the one whose XYZ the matrix blended for it
    /// takes there. Thirty steps from D50, far more than it takes to settle; shorter ones after
    /// them where matrices far apart have it swing between two lights.
    fn xy_of(&self, neutral: [f32; 3]) -> [f32; 2] {
        let mut xy = color::D50_XY;
        for step in 0..60 {
            let Some(next) = color::inverse(&self.at(xy).0)
                .and_then(|m| color::xyz_to_xy(color::apply(&m, neutral)))
            else {
                break;
            };
            if step < 30 {
                xy = next;
            } else if (0..2).all(|k| (next[k] - xy[k]).abs() < 1e-6) {
                break;
            } else {
                xy = [0, 1].map(|k| xy[k] + (next[k] - xy[k]) / 3.0);
            }
        }
        xy
    }

    /// The profile in light `light`; `None` for one the camera makes no positive neutral of.
    ///
    /// Colour is mapped as chapter 6 of the DNG specification maps it. The ForwardMatrix is used
    /// when every calibration has one; otherwise the matrix is adapted (Bradford) from the
    /// light to D65. The hue/saturation maps are blended alike.
    pub(crate) fn lit(&self, light: Light) -> Option<Lit> {
        let (xy, neutral) = match light {
            Light::Neutral(neutral) => (self.xy_of(neutral), neutral),
            Light::Xy(xy) => {
                let neutral = color::apply(&self.at(xy).0, color::xy_to_xyz(xy));
                (xy, neutral)
            }
        };
        neutral
            .iter()
            .all(|&v| v > 0.0)
            .then(|| self.lit_as(xy, neutral))
    }

    /// The profile in light of chromaticity `xy`, white coming out of the camera as `neutral`.
    fn lit_as(&self, xy: [f32; 2], neutral: [f32; 3]) -> Lit {
        let (xyz_to_cam, abcc, weights) = self.at(xy);
        // With a ForwardMatrix, camera to XYZ (D50) is FM * D * inverse(AB * CC), D scaling the
        // reference neutral to one; the inverse, taking D65 XYZ, is XYZ (D65) to camera.
        let forward = self.calibrations.iter().all(|c| c.fm.is_some()).then(|| {
            let fm = self.blend(&weights, |c| c.fm.unwrap_or(IDENTITY));
            let back = color::inverse(&abcc)?;
            let reference = color::apply(&back, neutral);
            if reference.iter().any(|&r| r <= 0.0) {
                return None;
            }
            let to_d50 = color::mul(
                &color::mul(&fm, &color::diag(reference.map(|r| 1.0 / r))),
                &back,
            );
            Some(color::mul(
                &color::inverse(&to_d50)?,
                &color::adapt(color::D65, color::D50),
            ))
        });
        let xyz_to_cam = forward.flatten().unwrap_or_else(|| {
            color::mul(&xyz_to_cam, &color::adapt(color::D65, color::xy_to_xyz(xy)))
        });
        // Every calibration's map, or else the first there is.
        let maps: Option<Vec<_>> = self.calibrations.iter().map(|c| c.map.as_ref()).collect();
        let entries = match maps {
            Some(maps) => Some(
                (0..maps[0].len())
                    .map(|i| {
                        let mut parts = maps.iter().zip(weights).map(|(m, w)| m[i].map(|v| v * w));
                        let first = parts.next().unwrap_or_default();
                        parts.fold(first, |sum, e| std::array::from_fn(|k| sum[k] + e[k]))
                    })
                    .collect(),
            ),
            None => self.calibrations.iter().find_map(|c| c.map.clone()),
        };
        let hue_sat_map = self
            .shape
            .zip(entries)
            .map(|((divisions, srgb_value), entries)| HueSatMap {
                divisions,
                srgb_value,
                entries,
            });
        Lit {
            xy,
            neutral,
            xyz_to_cam,
            hue_sat_map,
        }
    }
}

/// XYZ (D65) to camera, the camera neutral and the hue/saturation map of `profile`, the shot's
/// light found from AsShotNeutral or given by AsShotWhiteXY. A shot without either is read as
/// lit by D65.
fn shot(
    tiff: &Tiff,
    ifd0: &Ifd,
    profile: Option<&ColorProfile>,
) -> Result<(Option<Matrix>, [f32; 3], Option<HueSatMap>)> {
    let as_shot = positive(tiff.get(ifd0, AS_SHOT_NEUTRAL)?);
    let Some(profile) = profile else {
        return Ok((None, as_shot.unwrap_or([1.0; 3]), None));
    };
    let light = match as_shot {
        Some(neutral) => Some(Light::Neutral(neutral)),
        None => tiff
            .get(ifd0, AS_SHOT_WHITE_XY)?
            .filter(|v| v.len() == 2 && v[1] > 0.0)
            .map(|v| Light::Xy([v[0] as f32, v[1] as f32])),
    };
    let lit = light
        .and_then(|light| profile.lit(light))
        .or_else(|| profile.lit(Light::Xy(color::D65_XY)))
        // Its matrix makes no neutral even of D65: used all the same, unbalanced.
        .unwrap_or_else(|| profile.lit_as(color::D65_XY, [1.0; 3]));
    Ok((Some(lit.xyz_to_cam), lit.neutral, lit.hue_sat_map))
}

/// A file's colour as [`shot`] gives it, and the profile it came from.
#[allow(clippy::type_complexity)]
pub(crate) fn colour(
    tiff: &Tiff,
    ifd0: &Ifd,
) -> Result<(
    Option<Matrix>,
    [f32; 3],
    Option<HueSatMap>,
    Option<ColorProfile>,
)> {
    let profile = ColorProfile::read(tiff, ifd0)?;
    let (matrix, neutral, map) = shot(tiff, ifd0, profile.as_ref())?;
    Ok((matrix, neutral, map, profile))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::dng::tests::{Field, build, d65_identity, image_fields};
    use googletest::prelude::*;
    use rstest::rstest;

    /// A 1 x 1 DNG with `extra`, as a DCP when `dcp`.
    fn file(extra: Vec<Field>, dcp: bool) -> Vec<u8> {
        let mut fields = image_fields(1, 1, 8, 1, 34892, 1);
        fields.extend(extra);
        let mut file = build(fields, &[vec![1]], false, true);
        if dcp {
            file[2..4].copy_from_slice(b"RC");
        }
        file
    }

    fn matrix_of(tag: u16, diagonal: [i32; 3]) -> Field {
        let mut v = vec![];
        for i in 0..9 {
            v.extend([
                if i % 4 == 0 {
                    diagonal[i / 4] as u32
                } else {
                    0
                },
                1000,
            ]);
        }
        Field(tag, 10, v)
    }

    fn text(tag: u16, text: &str) -> Field {
        let bytes = text.bytes().chain([0]);
        Field(tag, 2, bytes.map(u32::from).collect())
    }

    fn light(i: usize, code: u32) -> Field {
        Field(CALIBRATION_ILLUMINANT[i], 3, vec![code])
    }

    fn read(extra: Vec<Field>) -> ColorProfile {
        let file = file(extra, false);
        let tiff = Tiff::new(&file).unwrap();
        let ifd = tiff.ifd(tiff.first_ifd).unwrap();
        ColorProfile::read(&tiff, &ifd).unwrap().unwrap()
    }

    /// A camera profile's file.
    pub(crate) fn fuzz_seed() -> Vec<u8> {
        let matrices = [0, 1].map(|i| matrix_of(COLOR_MATRIX[i], [900, 1000, 800]));
        let lights = [light(0, 17), light(1, 21)];
        file([matrices, lights].concat(), true)
    }

    #[gtest]
    fn a_dcp_is_read_by_itself() {
        let fields = vec![
            matrix_of(COLOR_MATRIX[0], [900, 1000, 800]),
            light(0, 21),
            text(PROFILE_NAME, "Camera Standard"),
            text(UNIQUE_CAMERA_MODEL, "Nikon Z 6"),
        ];
        let profile = ColorProfile::from_dcp(&file(fields.clone(), true)).unwrap();
        expect_that!(profile.name(), some(eq("Camera Standard")));
        expect_that!(profile.camera(), some(eq("Nikon Z 6")));
        expect_that!(profile.illuminants(), eq(1));
        expect_that!(
            (profile.look_table(), profile.tone_curve()),
            eq((None, None))
        );
        let curve = [0.0f32, 0.0, 0.5, 0.7, 1.0, 1.0].map(f32::to_bits);
        let look = [vec![0f32; 1], vec![1.0; 2], vec![0.0; 1], vec![1.0; 2]].concat();
        let more = [
            &fields[..],
            &[
                Field(PROFILE_TONE_CURVE, 11, curve.to_vec()),
                Field(PROFILE_LOOK_TABLE_DIMS, 4, vec![1, 2, 1]),
                Field(
                    PROFILE_LOOK_TABLE_DATA,
                    11,
                    look.into_iter().map(f32::to_bits).collect(),
                ),
            ],
        ];
        let styled = ColorProfile::from_dcp(&file(more.concat(), true)).unwrap();
        let curve = [[0.0, 0.0], [0.5, 0.7], [1.0, 1.0]];
        expect_that!(styled.tone_curve(), some(eq(&curve[..])));
        let look = styled.look_table().map(|t| t.divisions);
        expect_that!(look, some(eq([1, 2, 1])));
        expect_that!(
            ColorProfile::from_dcp(&file(fields, false)),
            err(anything())
        );
        expect_that!(ColorProfile::from_dcp(&file(vec![], true)), err(anything()));
        expect_that!(ColorProfile::from_dcp(b"II"), err(anything()));
    }

    #[rstest]
    #[case::as_adobe_names_it("NIKON CORPORATION", "NIKON Z 6", true)]
    #[case::by_make_and_model("Nikon", "Z 6", true)]
    #[case::another("NIKON CORPORATION", "NIKON Z 7", false)]
    #[case::unknown("", "", false)]
    fn a_profile_is_for_its_own_camera(
        #[case] make: &str,
        #[case] model: &str,
        #[case] fits: bool,
    ) {
        let mut raw = crate::decode(&file(d65_identity(), false)).unwrap();
        (raw.shot.make, raw.shot.model) = (Some(make.into()), Some(model.into()));
        let named = |name| read([d65_identity(), vec![text(UNIQUE_CAMERA_MODEL, name)]].concat());
        assert_that!(named("Nikon Z 6").fits(&raw), eq(fits));
        // One that names no camera serves any.
        assert_that!(read(d65_identity()).fits(&raw), eq(true));
    }

    /// Only a calibration measured against the profile's own reference camera counts.
    #[rstest]
    #[case::neither_signed(None, None, 2.0)]
    #[case::the_same(Some("com.a"), Some("com.a"), 2.0)]
    #[case::another(Some("com.a"), Some("com.b"), 1.0)]
    #[case::one_signed(Some("com.a"), None, 1.0)]
    fn a_calibration_counts_by_its_signature(
        #[case] camera: Option<&str>,
        #[case] profile: Option<&str>,
        #[case] red: f32,
    ) {
        let mut fields = vec![
            matrix_of(COLOR_MATRIX[0], [1000; 3]),
            matrix_of(CAMERA_CALIBRATION[0], [2000, 1000, 1000]),
            light(0, 21),
        ];
        fields.extend(camera.map(|s| text(CAMERA_CALIBRATION_SIGNATURE, s)));
        fields.extend(profile.map(|s| text(PROFILE_CALIBRATION_SIGNATURE, s)));
        let lit = read(fields).lit(Light::Xy(color::D65_XY)).unwrap();
        assert_that!(lit.neutral[0], near(red * color::D65[0], 1e-4));
    }

    /// So does one that a camera's DNG has, for another profile of the same reference.
    #[gtest]
    fn a_profile_takes_the_calibration_of_its_camera() {
        let own = |cc, signature: &str| {
            read(vec![
                matrix_of(COLOR_MATRIX[0], [1000; 3]),
                matrix_of(CAMERA_CALIBRATION[0], cc),
                light(0, 21),
                text(CAMERA_CALIBRATION_SIGNATURE, signature),
                text(PROFILE_CALIBRATION_SIGNATURE, signature),
            ])
        };
        let camera = own([2000, 1000, 1000], "com.a");
        let red = |p: ColorProfile| p.for_camera(&camera).calibrations[0].cc[0][0];
        expect_that!(red(own([1000; 3], "com.a")), eq(2.0));
        expect_that!(red(own([1000; 3], "com.b")), eq(1.0));
    }

    #[gtest]
    fn a_dcp_may_be_big_endian() {
        let mut fields = image_fields(1, 1, 8, 1, 34892, 1);
        fields.extend([matrix_of(COLOR_MATRIX[0], [900, 1000, 800]), light(0, 21)]);
        let mut file = build(fields, &[vec![1]], false, false);
        file[2..4].copy_from_slice(b"CR");
        let profile = ColorProfile::from_dcp(&file).unwrap();
        expect_that!(profile.illuminants(), eq(1));
    }

    fn three(third: Vec<Field>) -> ColorProfile {
        let mut fields = vec![
            matrix_of(COLOR_MATRIX[0], [1000; 3]),
            matrix_of(COLOR_MATRIX[1], [2000; 3]),
            matrix_of(COLOR_MATRIX[2], [3000; 3]),
            light(0, 17),
            light(1, 21),
        ];
        fields.extend(third);
        read(fields)
    }

    #[gtest]
    fn a_third_light_counts_most_near_itself() {
        let profile = three(vec![light(2, 23)]);
        expect_that!(profile.illuminants(), eq(3));
        let first = |xy| profile.at(xy).0[0][0];
        let a = color::xyz_to_xy(color::white_of(17).unwrap()).unwrap();
        expect_that!(first(a), near(1.0, 1e-4));
        expect_that!(first(color::D65_XY), near(2.0, 1e-4));
        expect_that!(first(color::D50_XY), near(3.0, 1e-4));
        let between = [0, 1].map(|k| (color::D65_XY[k] + color::D50_XY[k]) / 2.0);
        expect_that!(first(between), all![gt(2.3), lt(2.6)]);
        // One under a light there already is adds nothing to go by.
        expect_that!(three(vec![light(2, 21)]).illuminants(), eq(2));
    }

    #[gtest]
    fn a_light_of_its_own_is_a_chromaticity_or_a_spectrum() {
        let words = |v: &[u32]| -> Vec<u8> { v.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let xy = [vec![0, 0], words(&[3457, 10000, 3585, 10000])].concat();
        let white = white_of_data(&xy, true).unwrap();
        expect_that!(color::temperature(white), near(5000.0, 15.0));
        expect_that!(white_of_data(&xy[..17], true), none());
        // Equal energy is at a third each, by CIE.
        let flat = [vec![1, 0], words(&[2, 360, 1, 470, 1, 1, 1, 1, 1])].concat();
        let [x, y] = color::xyz_to_xy(white_of_data(&flat, true).unwrap()).unwrap();
        expect_that!(x, near(1.0 / 3.0, 3e-3));
        expect_that!(y, near(1.0 / 3.0, 3e-3));
        // Planck's law at 2856 K is illuminant A.
        let mut planck = words(&[48, 360, 1, 10, 1]);
        for i in 0..48 {
            let nm = 360.0 + 10.0 * f64::from(i);
            let power = (560.0 / nm).powi(5) * ((1.4388e7 / 2856.0 / 560.0f64).exp() - 1.0)
                / ((1.4388e7 / 2856.0 / nm).exp() - 1.0);
            planck.extend(words(&[(power * 1e6) as u32, 1_000_000]));
        }
        let a = white_of_data(&[vec![1, 0], planck].concat(), true).unwrap();
        expect_that!(color::temperature(a), near(2856.0, 40.0));
        // And as the third calibration's.
        let data = Field(
            ILLUMINANT_DATA[2],
            7,
            xy.iter().map(|&b| b.into()).collect(),
        );
        expect_that!(three(vec![light(2, 255), data]).illuminants(), eq(3));
        expect_that!(three(vec![light(2, 255)]).illuminants(), eq(2));
    }

    #[gtest]
    fn neutrals_and_lights_go_back_and_forth_under_both_calibrations() {
        let profile = read(vec![
            matrix_of(COLOR_MATRIX[0], [900, 1100, 700]),
            matrix_of(COLOR_MATRIX[1], [700, 1000, 900]),
            light(0, 17),
            light(1, 21),
        ]);
        for xy in [
            [0.4476, 0.4074],
            [0.38, 0.38],
            [0.3127, 0.329],
            [0.29, 0.30],
        ] {
            let lit = profile.lit(Light::Xy(xy)).unwrap();
            let back = profile.lit(Light::Neutral(lit.neutral)).unwrap();
            expect_that!(back.xy[0], near(xy[0], 1e-4));
            expect_that!(back.xy[1], near(xy[1], 1e-4));
        }
    }

    /// What no light is: colours of no light, and spectra without two samples a step apart.
    #[gtest]
    fn a_light_that_is_none_is_refused() {
        let words = |v: &[u32]| -> Vec<u8> { v.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let xy = |x: u32, y: u32| {
            let data = [vec![0, 0], words(&[x, 10, y, 10])].concat();
            white_of_data(&data, true).is_some()
        };
        for (x, y, good) in [
            (3, 3, true),
            (4, 5, true),
            (0, 3, false),
            (3, 0, false),
            (5, 5, false),
            (7, 7, false),
        ] {
            expect_that!(xy(x, y), eq(good), "{x} {y}");
        }
        let spectrum = |n: u32, step: u32| {
            let powers = vec![1; 2 * n as usize];
            let data = [vec![1, 0], words(&[n, 360, 1, step, 1]), words(&powers)].concat();
            white_of_data(&data, true).is_some()
        };
        expect_that!(
            (spectrum(2, 470), spectrum(1, 470), spectrum(2, 0)),
            eq((true, false, false))
        );
        // Between samples a line, before the first and after the last level: only the reds here.
        let lit = |from: u32| {
            let data = [vec![1, 0], words(&[3, from, 1, 50, 1, 0, 1, 0, 1, 1, 1])].concat();
            color::xyz_to_xy(white_of_data(&data, true).unwrap()).unwrap()
        };
        expect_that!(lit(550)[0], gt(0.6));
        expect_that!(lit(260)[0], near(1.0 / 3.0, 3e-3));
        // By hand: half-way up a step from 400 to 500 nm, power rises by a hundredth a nanometre.
        let mut xyz = [0.0; 3];
        for nm in 360..=830 {
            let power = (f64::from(nm - 400) / 100.0).clamp(0.0, 1.0);
            let seen = matching(f64::from(nm));
            (0..3).for_each(|k| xyz[k] += power * seen[k]);
        }
        let want = color::xyz_to_xy(xyz.map(|v| v as f32)).unwrap();
        let data = [vec![1, 0], words(&[2, 400, 1, 100, 1, 0, 1, 1, 1])].concat();
        let got = color::xyz_to_xy(white_of_data(&data, true).unwrap()).unwrap();
        expect_that!(got[0], near(want[0], 1e-5));
        expect_that!(got[1], near(want[1], 1e-5));
    }

    /// Three values, all of them positive.
    #[test]
    fn three_positive_values_are_taken() {
        assert_eq!(positive(Some(vec![1.0, 2.0, 3.0])), Some([1.0, 2.0, 3.0]));
        for odd in [
            vec![1.0, 2.0],
            vec![1.0; 4],
            vec![1.0, 0.0, 3.0],
            vec![1.0, -1.0, 3.0],
        ] {
            assert_eq!(positive(Some(odd)), None);
        }
        assert_eq!(positive(None), None);
    }

    /// A profile says what version its reader must know: the later one for a light without a
    /// number among the first two. It has signatures only where it has one.
    #[test]
    fn a_profile_is_written_for_readers_that_know_its_lights() {
        for (odd, version) in [(None, 4), (Some(0), 6), (Some(1), 6), (Some(2), 4)] {
            for signature in ["", "com.a"] {
                let mut profile = three(vec![light(2, 23)]);
                if let Some(i) = odd {
                    profile.calibrations[i].xy = [0.3, 0.31];
                }
                profile.signature = signature.into();
                let mut out = Directory::default();
                assert_eq!(profile.write(&mut out).unwrap(), version, "{odd:?}");
                let signed = out.0.contains_key(&CAMERA_CALIBRATION_SIGNATURE);
                assert_eq!(signed, !signature.is_empty());
            }
        }
    }

    /// An exposure offset that is no number is none.
    #[test]
    fn an_endless_offset_is_none() {
        for (n, d, want) in [(1, 2, 0.5), (90, 1, 16.0), (1, 0, 0.0), (0, 0, 0.0)] {
            let offset = Field(BASELINE_EXPOSURE_OFFSET, 10, vec![n, d]);
            let profile = read([d65_identity(), vec![offset]].concat());
            assert_eq!(profile.exposure_offset, want, "{n}/{d}");
        }
    }

    /// White of the camera is D50's by a ForwardMatrix, which is what tells its scale.
    #[cfg(feature = "edit")]
    #[gtest]
    fn measured_colours_have_a_white() {
        for (make, model) in [("Canon", "EOS R5"), ("FUJIFILM", "X-T4"), ("ARRI", "D21")] {
            let profile = ColorProfile::measured(make, model, 1).unwrap();
            expect_that!(profile.calibrations, len(eq(2)));
            for calibration in &profile.calibrations {
                let white = color::apply(&calibration.fm.unwrap(), [1.0; 3]);
                let near = |v| near(v, 2e-3);
                expect_that!(white, elements_are![near(0.9642), near(1.0), near(0.8251)]);
            }
        }
    }

    /// Version 2 of every camera's measured colours changes skin, in warm light, and nothing else.
    #[cfg(feature = "edit")]
    #[gtest]
    fn warm_skin_alone_is_changed() {
        let xy = |kelvin: f32| {
            // On the Planckian locus: Kim et al.'s cubic, from 1667 to 4000 K.
            let t = 1000.0 / kelvin;
            let x = ((-0.266_123_9 * t - 0.234_358_9) * t + 0.877_695_6) * t + 0.179_910;
            let y = ((-0.954_947_6 * x - 1.374_185_9) * x + 2.091_37) * x - 0.167_488_67;
            Light::Xy([x, y])
        };
        let cameras = crate::dng::measured::cameras();
        expect_that!(cameras.clone().count(), eq(52));
        for (make, model) in cameras {
            let [one, two] = [1, 2].map(|v| ColorProfile::measured(make, model, v).unwrap());
            let map = |light| {
                let [one, two] = [&one, &two].map(|p| p.lit(light).unwrap());
                assert!(one.hue_sat_map.is_none());
                expect_that!(two.xyz_to_cam, eq(one.xyz_to_cam), "{model}");
                two.hue_sat_map.unwrap()
            };
            let (bulb, dusk, day) = (
                map(xy(2700.0)),
                map(xy(3900.0)),
                map(Light::Xy(color::D65_XY)),
            );
            // Of hue, saturation and value, linear ProPhoto RGB: how far it turns, and how much
            // more saturated it gets.
            let change = |map: &HueSatMap, hue: f32, saturation: f32, value: f32| {
                let (h, s, v) = color::hsv(map.apply(color::rgb_of(hue / 60.0, saturation, value)));
                expect_that!(v, near(value, 1e-5));
                let turn = (h * 60.0 - hue + 180.0).rem_euclid(360.0) - 180.0;
                [turn, s / saturation.max(1e-6)]
            };
            // Pale skin and deep, as light as day or nearly black: the same.
            for value in [0.02, 0.3, 0.9] {
                for (saturation, much) in [(0.32, [3.90, 1.17]), (0.5, [2.13, 1.10])] {
                    let [turn, more] = change(&bulb, 20.0, saturation, value);
                    expect_that!(turn, near(much[0], 0.01), "{model}");
                    expect_that!(more, near(much[1], 0.002), "{model}");
                    let [some, _] = change(&dusk, 20.0, saturation, value);
                    expect_that!(some, all![gt(0.3 * turn), lt(0.7 * turn)], "{model}");
                    let [none, same] = change(&day, 20.0, saturation, value);
                    expect_that!(none, near(0.0, 0.01), "{model}");
                    expect_that!(same, near(1.0, 1e-3), "{model}");
                }
            }
            // Grey, and what is as warm as skin but stronger; then the other hues.
            let warm = [(20.0, 0.0), (20.0, 0.76), (30.0, 0.88), (42.0, 0.9)];
            let others = (3..24).map(|n| (n as f32 * 15.0, 0.4));
            for (hue, saturation) in warm.into_iter().chain(others) {
                let rgb = color::rgb_of(hue / 60.0, saturation, 0.4);
                for (got, was) in bulb.apply(rgb).iter().zip(rgb) {
                    expect_that!(*got, near(was, 1e-5), "{model} {hue} {saturation}");
                }
            }
        }
    }

    /// Colours keep their order through the map, so that no shading of a face turns back on itself.
    #[cfg(feature = "edit")]
    #[gtest]
    fn warm_skin_is_changed_smoothly() {
        let map = HueSatMap {
            divisions: crate::dng::measured::SKIN_DIVISIONS,
            srgb_value: false,
            entries: crate::dng::measured::skin(),
        };
        let of = |hue: f32, saturation: f32| {
            let (h, s, _) = color::hsv(map.apply(color::rgb_of(hue / 60.0, saturation, 0.5)));
            (h * 60.0, s)
        };
        for a in 1..99 {
            for b in 1..99 {
                let (hue, saturation) = (b as f32 * 0.5, a as f32 / 100.0);
                let here = of(hue, saturation);
                expect_that!(of(hue + 0.5, saturation).0 - here.0, all![gt(0.3), lt(0.7)]);
                expect_that!(
                    of(hue, saturation + 0.01).1 - here.1,
                    all![gt(0.006), lt(0.014)]
                );
            }
        }
    }
}
