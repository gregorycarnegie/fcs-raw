//! DNG files of a sensor's samples, or of linear light, with what their developing needs.

use super::{Data, Upright, ljpeg, small};
use crate::develop::color;
use crate::dng::colour::{AS_SHOT_NEUTRAL, COLOR_MATRIX};
use crate::dng::gain_table::PROFILE_GAIN_TABLE_MAP;
use crate::dng::layout::{DEFLATE, LOSSY_JPEG, ROWS_PER_STRIP, TILE_LENGTH};
use crate::dng::lens::{self, Fitted};
use crate::dng::opcodes::list3;
use crate::dng::{self, OPCODE_LISTS};
use crate::metadata::{Keep, Metadata, Redact, Regions, Rendered, Value};
use crate::tiff::tags as tag;
use crate::tiff::write::{self, Directory, Held, signed, unsigned};
use crate::{ColorSpace, Error, Raw, Result};
use miniz_oxide::deflate::compress_to_vec_zlib;
use rayon::prelude::*;
use std::borrow::Cow;

const PREVIEW_COLOR_SPACE: u16 = 50970;
const SRGB: usize = 2;
/// The longest side of a compressed tile: a multiple of 16, as TIFF wants, and of every number of
/// components in a tile's lossless JPEG.
const TILE: usize = 480;
/// The longest side of the preview in a DNG.
const PREVIEW: usize = 1024;

/// How to save a [`Raw`] as a DNG.
///
/// **What can be saved.** A sensor's samples behind a red, green and blue filter (Bayer's, X-Trans
/// or any other up to 6 x 6), a monochrome sensor's, and linear light of three colours: whole
/// samples as 16 bits, and those of [`Raw::floats`] as 32-bit floats. Not a finished picture, such
/// as a High Efficiency NEF opens as, nor a damaged file's, unless [`Raw::partial`] is cleared.
///
/// **What goes with them.** All that developing them needs: areas, black and white levels, the
/// neutral, the exposure, noise, the lens corrections of a DNG and every light of its colour
/// profile, with its maps, look, tone curve and gain tables. Or the one matrix there is. The
/// opcodes that came before the demosaic are in the samples already. A camera's own lens data
/// ([`Raw::lens`]) is taken along only when [`lens`](Self::lens) says so, as opcodes.
///
/// Samples are not compressed unless [`compressed`](Self::compressed) says so: a file is about twice
/// the size of a camera's own.
#[derive(Clone, Debug, Default)]
pub struct Dng<'a> {
    metadata: Option<&'a Metadata>,
    keep: Keep,
    redact: Redact,
    compressed: bool,
    lens: bool,
}

impl<'a> Dng<'a> {
    /// With nothing of the photo's metadata.
    pub fn new() -> Self {
        Self::default()
    }

    /// As [`Export::metadata`](super::Export::metadata). Edit recipes and other programs'
    /// settings for the raw file are kept, as they are still good.
    pub fn metadata(mut self, metadata: &'a Metadata) -> Self {
        self.metadata = Some(metadata);
        self
    }

    /// As [`Export::keep`](super::Export::keep).
    pub fn keep(mut self, keep: Keep) -> Self {
        self.keep = keep;
        self
    }

    /// As [`Export::redact`](super::Export::redact).
    pub fn redact(mut self, redact: Redact) -> Self {
        self.redact = redact;
        self
    }

    /// Whether to compress the samples, which loses nothing: whole samples in tiles of lossless
    /// JPEG (DNG 1.0), and floats in tiles of deflate (DNG 1.4).
    pub fn compressed(mut self, compressed: bool) -> Self {
        self.compressed = compressed;
        self
    }

    /// Whether to write a camera's own lens data ([`Raw::lens`]) as the opcodes nearest to it, which
    /// other programs then apply to every picture they make of the file: WarpRectilinear2 for the
    /// distortion and the lateral colour, with WarpRectilinear for programs older than DNG 1.6, and
    /// FixVignetteRadial for the light. What the samples have been
    /// corrected for already is left out, and so is data that they cannot follow to a two-thousandth of the
    /// way to the corner and a fortieth of the light: [`Dng::keeps_lens`] says whether it can.
    pub fn lens(mut self, lens: bool) -> Self {
        self.lens = lens;
        self
    }

    /// Whether what [`Raw::lens`] corrects in the picture of `raw` would be in the file:
    /// `false` where it has nothing to correct, too.
    pub fn keeps_lens(&self, raw: &Raw) -> bool {
        self.fitted(raw).is_some()
    }

    fn fitted(&self, raw: &Raw) -> Option<Fitted> {
        let fitted = lens::opcodes(raw).filter(|_| self.lens)?;
        (fitted.bend < 5e-4 && fitted.light < 0.025).then_some(fitted)
    }

    /// The file. It is decoded again before it is given: an error is also for one that would not
    /// open with the very samples of `raw`.
    pub fn encode(&self, raw: &Raw) -> Result<Vec<u8>> {
        raw.check()?;
        if !raw.source.is_sensor() {
            return Err(Error::Unsupported(
                "a finished picture is not saved as a DNG".into(),
            ));
        }
        if raw.partial {
            return Err(Error::Damaged(
                "part of the image is missing: a DNG would hide that".into(),
            ));
        }
        let bytes = self.file(raw)?;
        let again = dng::decode_within(&bytes, usize::MAX)?;
        match is_same(raw, &again) {
            true => Ok(bytes),
            false => Err(Error::Unsupported(
                "the image cannot be saved as a DNG without changing it".into(),
            )),
        }
    }

    fn file(&self, raw: &Raw) -> Result<Vec<u8>> {
        let picture = raw.develop()?;
        let size = (picture.width, picture.height);
        // The samples stay where they are, and so does what is said of parts of them.
        let own = self.metadata.and_then(|m| m.xmp.as_ref());
        let own = own.map(Regions::from_xmp);
        let (mut main, xmp) = match self.metadata {
            Some(m) => m.carried(
                self.keep,
                self.redact,
                Rendered {
                    size,
                    srgb: false,
                    raw: true,
                    regions: own.as_ref().filter(|r| !r.list.is_empty()),
                },
            )?,
            None => Default::default(),
        };
        if let Some(xmp) = xmp {
            main.set(0x02BC, Value::Byte(xmp.into_bytes()));
        }
        let (small, width, height) = small(
            &Upright {
                width: size.0,
                height: size.1,
                channels: 3,
                data: Data::Eight(Cow::Borrowed(&picture.pixels)),
                space: Some(ColorSpace::Srgb),
            },
            PREVIEW,
            90,
        )
        .ok_or("DNG preview could not be made")?;
        main.long(dng::NEW_SUBFILE_TYPE, &[1])?;
        main.long(tag::IMAGE_WIDTH, &[width])?;
        main.long(tag::IMAGE_LENGTH, &[height])?;
        main.short(tag::BITS_PER_SAMPLE, &[8; 3]);
        main.short(tag::COMPRESSION, &[7]);
        // YCbCr, each of the three at full size.
        main.short(tag::PHOTOMETRIC, &[6]);
        main.short(0x0212, &[1, 1]);
        main.short(tag::SAMPLES_PER_PIXEL, &[3]);
        main.long(ROWS_PER_STRIP, &[height])?;
        main.short(dng::PLANAR_CONFIGURATION, &[1]);
        main.data(tag::STRIP_OFFSETS, tag::STRIP_BYTE_COUNTS, vec![&small])?;
        main.long(PREVIEW_COLOR_SPACE, &[SRGB])?;
        main.short(tag::ORIENTATION, &[raw.orientation]);

        let (make, model) = (raw.shot.make.as_deref(), raw.shot.model.as_deref());
        let own = raw.profile.as_ref().and_then(|p| p.camera());
        let name = match (own, make, model) {
            (Some(own), ..) => own.to_owned(),
            // Many models start with the maker's name already.
            (_, Some(make), Some(model)) if !model.starts_with(make) => format!("{make} {model}"),
            (.., model) => model.unwrap_or("Unknown").to_owned(),
        };
        main.text(dng::UNIQUE_CAMERA_MODEL, &name);
        let fitted = self.fitted(raw);
        let brighter = fitted.as_ref().map_or(0.0, |f| f.exposure);
        let mut version = colours(raw, brighter, &mut main)?;
        let parts = if self.compressed {
            tiles(raw)
        } else {
            strips(raw)
        };
        let list3 = match &fitted {
            Some(f) => Some(list3(Some(&f.warp), Some(&f.older), &f.late)),
            None => raw.warp.as_ref().map(|w| list3(Some(w), None, &raw.late)),
        };
        let mut sensor = sensor(raw, &parts, list3, &mut version)?;
        // The first version's place is with the samples.
        if let Some(gains) = main.0.remove(&PROFILE_GAIN_TABLE_MAP) {
            sensor.0.insert(PROFILE_GAIN_TABLE_MAP, gains);
        }
        // What the file may have in it, and what a reader must know.
        for (tag, version) in [(dng::DNG_VERSION, 7), (dng::DNG_VERSION + 1, version)] {
            main.set(tag, Value::Byte(vec![1, version, 0, 0]));
        }
        main.0
            .insert(tag::SUB_IFDS, Held::Directories(vec![sensor]));
        write::file(&[main])
    }
}

/// Whether `again` has the samples of `raw`, to the bit, in the same places.
fn is_same(raw: &Raw, again: &Raw) -> bool {
    let count = raw.width * raw.height * raw.cpp;
    let same = match (&raw.floats, &again.floats) {
        (Some(old), Some(new)) => {
            let bits = |v: &f32| v.to_bits();
            old[..count].iter().map(bits).eq(new.iter().map(bits))
        }
        (None, None) => raw.data[..count] == again.data,
        _ => false,
    };
    let placed = (
        raw.width,
        raw.height,
        raw.cpp,
        raw.active_area,
        raw.crop,
        raw.cfa,
    ) == (
        again.width,
        again.height,
        again.cpp,
        again.active_area,
        again.crop,
        again.cfa,
    );
    same && placed
}

/// The samples as they are, in strips and how they are stored.
fn strips(raw: &Raw) -> Stored {
    let count = raw.width * raw.height * raw.cpp;
    let row = raw.width * raw.cpp;
    let bytes = if raw.floats.is_some() { 4 } else { 2 };
    let rows = ((1 << 20) / (row * bytes)).clamp(1, raw.height);
    let parts = match &raw.floats {
        Some(floats) => floats[..count]
            .chunks(rows * row)
            .map(|s| s.iter().flat_map(|v| v.to_le_bytes()).collect())
            .collect(),
        None => raw.data[..count]
            .chunks(rows * row)
            .map(|s| s.iter().flat_map(|v| v.to_le_bytes()).collect())
            .collect(),
    };
    Stored {
        parts,
        tile: None,
        rows,
    }
}

/// The samples in compressed tiles.
fn tiles(raw: &Raw) -> Stored {
    // TIFF's tiles are whole at the edges too, in steps of 16; 48 divides by 3 as well.
    let side = |n: usize| n.next_multiple_of(48).min(TILE);
    let (wide, high) = (side(raw.width), side(raw.height));
    let (across, down) = (raw.width.div_ceil(wide), raw.height.div_ceil(high));
    let parts = (0..across * down).into_par_iter().map(|t| {
        let at = (t % across * wide, t / across * high);
        match &raw.floats {
            Some(floats) => {
                let tile = tile(floats, raw, at, (wide, high));
                compress_to_vec_zlib(&planes(&tile, wide * raw.cpp, float_step(raw)), 6)
            }
            None => {
                let tile = tile(&raw.data, raw, at, (wide, high));
                ljpeg::encode(&tile, wide * raw.cpp, step(raw))
            }
        }
    });
    Stored {
        parts: parts.collect(),
        tile: Some(wide),
        rows: high,
    }
}

/// How many samples back in a row is the one that a sample is told from, by what most readers know:
/// the nearest of its own colour in a mosaic, or in X-Trans, which has none so near, the best of what
/// a JPEG's four components allow.
fn step(raw: &Raw) -> usize {
    match raw.cfa.map(|cfa| cfa.size().0) {
        Some(6) => 3,
        Some(cols @ 1..=4) => cols,
        _ => raw.cpp,
    }
}

/// The samples of the tile that starts at `at`. Past the image's edges goes what costs the least:
/// samples like the ones they are told from.
fn tile<T: Copy>(
    all: &[T],
    raw: &Raw,
    (left, top): (usize, usize),
    (wide, high): (usize, usize),
) -> Vec<T> {
    let row = raw.width * raw.cpp;
    let wide = wide * raw.cpp;
    let step = step(raw);
    let mut out = Vec::with_capacity(wide * high);
    for y in top..top + high {
        let line = &all[y.min(raw.height - 1) * row..][..row][left * raw.cpp..];
        let line = match y < raw.height {
            true => &line[..line.len().min(wide)],
            false => &line[..line.len().min(step)],
        };
        out.extend_from_slice(line);
        let last = &line[line.len().saturating_sub(step)..];
        out.extend(last.iter().cycle().take(wide - line.len()));
    }
    out
}

/// [`step`] for floats, whose predictors look one pixel back, or two.
fn float_step(raw: &Raw) -> usize {
    if step(raw) == 2 { 2 } else { raw.cpp }
}

/// Floats in rows of `width` as TIFF's predictor for them has it: the bytes of each row in planes,
/// the highest first, and each less the one `step` before.
pub(super) fn planes(tile: &[f32], width: usize, step: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(tile.len() * 4);
    for row in tile.chunks(width) {
        let start = out.len();
        for shift in [24, 16, 8, 0] {
            out.extend(row.iter().map(|v| (v.to_bits() >> shift) as u8));
        }
        for i in (start + step..out.len()).rev() {
            out[i] = out[i].wrapping_sub(out[i - step]);
        }
    }
    out
}

/// The image's samples, cut up.
struct Stored {
    parts: Vec<Vec<u8>>,
    /// How wide the tiles are; `None` for strips as they are.
    tile: Option<usize>,
    /// How many rows a part has.
    rows: usize,
}

/// The directory of the samples, `stored`,
/// with its third list of opcodes and the version that is of.
fn sensor<'a>(
    raw: &Raw,
    stored: &'a Stored,
    list3: Option<(Vec<u8>, u8)>,
    version: &mut u8,
) -> Result<Directory<'a>> {
    let mut out = Directory::default();
    let whole = |(x, y, w, h): crate::Rect| [x, y, w, h].map(|v| v as usize);
    out.long(dng::NEW_SUBFILE_TYPE, &[0])?;
    out.long(tag::IMAGE_WIDTH, &[raw.width])?;
    out.long(tag::IMAGE_LENGTH, &[raw.height])?;
    let bits = if raw.floats.is_some() { 32 } else { 16 };
    out.short(tag::BITS_PER_SAMPLE, &vec![bits; raw.cpp]);
    if raw.floats.is_some() {
        out.short(dng::SAMPLE_FORMAT, &vec![3; raw.cpp]);
    }
    let compression = match (stored.tile, &raw.floats) {
        (None, _) => tag::UNCOMPRESSED,
        (_, None) => tag::LOSSLESS_JPEG,
        (_, Some(_)) => {
            let predictor = tag::FLOAT_PREDICTORS[usize::from(float_step(raw) > raw.cpp)];
            out.short(dng::PREDICTOR, &[predictor as u16]);
            DEFLATE
        }
    };
    out.short(tag::COMPRESSION, &[compression as u16]);
    out.short(tag::SAMPLES_PER_PIXEL, &[raw.cpp as u16]);
    out.short(dng::PLANAR_CONFIGURATION, &[1]);
    match raw.cfa {
        Some(cfa) => {
            let (cols, rows) = cfa.size();
            out.short(tag::PHOTOMETRIC, &[tag::CFA as u16]);
            out.short(tag::CFA_REPEAT_PATTERN_DIM, &[rows as u16, cols as u16]);
            let pattern = (0..rows * cols).map(|i| cfa.at(i / cols, i));
            out.set(tag::CFA_PATTERN, Value::Byte(pattern.collect()));
        }
        None => out.short(tag::PHOTOMETRIC, &[LOSSY_JPEG as u16]),
    }
    let parts = stored.parts.iter().map(Vec::as_slice).collect();
    match stored.tile {
        Some(wide) => {
            out.long(tag::TILE_WIDTH, &[wide])?;
            out.long(TILE_LENGTH, &[stored.rows])?;
            out.data(tag::TILE_OFFSETS, tag::TILE_BYTE_COUNTS, parts)?;
        }
        None => {
            out.long(ROWS_PER_STRIP, &[stored.rows])?;
            out.data(tag::STRIP_OFFSETS, tag::STRIP_BYTE_COUNTS, parts)?;
        }
    }

    let [left, top, width, height] = whole(raw.active_area);
    out.long(dng::ACTIVE_AREA, &[top, left, top + height, left + width])?;
    let [x, y, w, h] = whole(raw.crop);
    out.long(tag::DEFAULT_CROP_ORIGIN, &[x, y])?;
    out.long(tag::DEFAULT_CROP_SIZE, &[w, h])?;
    let (rows, cols) = raw.black.repeat;
    out.short(dng::BLACK_LEVEL_REPEAT_DIM, &[rows as u16, cols as u16]);
    out.set(
        tag::BLACK_LEVEL,
        unsigned(&raw.black.levels[..rows * cols * raw.cpp])?,
    );
    for (tag, deltas) in [
        (dng::BLACK_LEVEL_DELTA_V, &raw.black.rows),
        (dng::BLACK_LEVEL_DELTA_H, &raw.black.cols),
    ] {
        if !deltas.is_empty() {
            out.set(tag, signed(deltas));
        }
    }
    let white = raw.white[..raw.cpp].iter().map(|v| v.round() as usize);
    out.long(tag::WHITE_LEVEL, &white.collect::<Vec<_>>())?;
    if let Some(noise) = raw.noise {
        let all = noise.iter().flatten().map(|&v| f64::from(v)).collect();
        out.set(dng::NOISE_PROFILE, Value::Double(all));
    }
    if let Some((list, least)) = list3 {
        *version = least.max(*version);
        out.set(OPCODE_LISTS[2], Value::Undefined(list));
    }
    Ok(out)
}

/// What the colours are, `brighter` by some stops; the second part of the least DNG version that a reader must know.
fn colours(raw: &Raw, brighter: f32, out: &mut Directory) -> Result<u8> {
    let offset = raw.profile.as_ref().map_or(0.0, |p| p.exposure_offset);
    out.set(
        dng::BASELINE_EXPOSURE,
        signed(&[raw.exposure + brighter - offset]),
    );
    if raw.cpp == 1 && raw.cfa.is_none() {
        return Ok(4);
    }
    out.set(AS_SHOT_NEUTRAL, unsigned(&raw.neutral)?);
    let version = match &raw.profile {
        Some(profile) => profile.write(out)?,
        None => {
            // Without a matrix the samples are of sRGB's primaries.
            let matrix = raw
                .xyz_to_cam
                .or_else(|| color::xyz_to_cam_for(&color::IDENTITY));
            out.set(
                COLOR_MATRIX[0],
                signed(matrix.unwrap_or(color::IDENTITY).as_flattened()),
            );
            out.short(dng::colour::CALIBRATION_ILLUMINANT[0], &[21]);
            // The matrix is for balanced samples, as cameras' are developed. A DNG's would be
            // adapted to the shot's light besides, unless this says what they come to.
            let light = color::mul(&color::adapt(color::D65, color::D50), &color::XYZ_FROM_SRGB);
            let forward = color::mul(&light, &color::srgb_from_camera(raw.xyz_to_cam.as_ref()));
            let forward = signed(forward.as_flattened());
            out.set(dng::colour::FORWARD_MATRIX[0], forward);
            dng::colour::write_map(out, raw.hue_sat_map.as_ref(), false);
            4
        }
    };
    dng::colour::write_map(out, raw.look_table.as_ref(), true);
    // A file that says no curve is read with a stand-in for Adobe's; so that is not written, and
    // other programs use the one they have.
    let curve = raw.tone_curve.as_deref();
    if curve != dng::unsaid_curve(raw.cfa.is_some(), raw.look_table.is_some()) {
        let curve = curve.unwrap_or(&[[0.0, 0.0], [1.0, 1.0]]);
        let curve = Value::Float(curve.as_flattened().to_vec());
        out.set(dng::colour::PROFILE_TONE_CURVE, curve);
    }
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dng::colour::*;
    use crate::dng::opcodes::{Radial, Warp};
    use crate::dng::tests::{Field, cfa_dng};
    use crate::metadata::xmp::{Property, ns};
    use crate::raw::Black;
    use crate::{Cfa, Source, decode};
    use googletest::prelude::*;
    use rstest::rstest;

    fn matrix_of(tag: u16, diagonal: [u32; 3]) -> Field {
        let one = |i: usize| {
            [
                if i.is_multiple_of(4) {
                    diagonal[i / 4]
                } else {
                    30
                },
                1000,
            ]
        };
        Field(tag, 10, (0..9).flat_map(one).collect())
    }

    /// The bits of floats.
    fn floats(tag: u16, kind: u16, values: &[f32]) -> Field {
        let bits = values.iter().flat_map(|v| match kind {
            7 => v.to_le_bytes().map(u32::from).to_vec(),
            _ => vec![v.to_bits()],
        });
        Field(tag, kind, bits.collect())
    }

    /// A 6 x 4 mosaic with a colour profile of two lights, one of its own chromaticity.
    fn mosaic() -> Raw {
        let map = [
            [0.0, 1.0, 1.0],
            [6.0, 1.5, 0.5],
            [0.0, 1.0, 1.0],
            [-6.0, 0.5, 1.5],
        ];
        let mut gains = Field(52525, 7, Vec::new());
        for part in [
            [1u32, 2].map(u32::to_le_bytes).concat(),
            [1.0f64, 1.0, 0.0, 0.0].map(f64::to_le_bytes).concat(),
            2u32.to_le_bytes().to_vec(),
            [0.3f32, 0.3, 0.3, 0.1, 0.0, 1.0, 2.0, 1.5, 1.0]
                .map(f32::to_le_bytes)
                .concat(),
        ] {
            gains.2.extend(part.into_iter().map(u32::from));
        }
        let mut light = vec![0, 0];
        for v in [40u32, 100, 38, 100] {
            light.extend(v.to_le_bytes().map(u32::from));
        }
        let extra = vec![
            matrix_of(COLOR_MATRIX[0], [900, 1000, 800]),
            matrix_of(COLOR_MATRIX[1], [700, 1000, 900]),
            matrix_of(CAMERA_CALIBRATION[0], [1010, 1000, 990]),
            matrix_of(FORWARD_MATRIX[1], [600, 900, 700]),
            Field(CALIBRATION_ILLUMINANT[0], 3, vec![17]),
            Field(CALIBRATION_ILLUMINANT[1], 3, vec![255]),
            Field(ILLUMINANT_DATA[1], 7, light),
            Field(AS_SHOT_NEUTRAL, 5, vec![1, 2, 1, 1, 2, 3]),
            Field(ANALOG_BALANCE, 5, vec![11, 10, 1, 1, 9, 10]),
            Field(PROFILE_HUE_SAT_MAP_DIMS, 4, vec![2, 2, 1]),
            floats(PROFILE_HUE_SAT_MAP_DATA[0], 11, map.as_flattened()),
            floats(PROFILE_HUE_SAT_MAP_DATA[1], 11, map.as_flattened()),
            Field(PROFILE_LOOK_TABLE_DIMS, 4, vec![2, 2, 1]),
            floats(PROFILE_LOOK_TABLE_DATA, 11, map.as_flattened()),
            floats(PROFILE_TONE_CURVE, 11, &[0.0, 0.0, 0.2, 0.4, 1.0, 1.0]),
            Field(dng::BASELINE_EXPOSURE, 10, vec![1, 4]),
            Field(dng::BASELINE_EXPOSURE_OFFSET, 10, vec![1, 8]),
            Field(PROFILE_NAME, 2, b"Mine\0".map(u32::from).to_vec()),
            Field(
                dng::UNIQUE_CAMERA_MODEL,
                2,
                b"Acme One\0".map(u32::from).to_vec(),
            ),
            gains,
        ];
        let mut raw = decode(&cfa_dng(16, true, extra).0).unwrap();
        let profile = raw.profile.as_ref().unwrap();
        assert!(profile.illuminants() == 2 && profile.gain_table_map().is_some());
        raw.active_area = (1, 1, 5, 3);
        raw.crop = (1, 0, 3, 3);
        raw.cfa = Cfa::new(3, 1, &[2, 1, 0]);
        raw.black = Black {
            repeat: (2, 1),
            levels: vec![64.0, 65.25],
            rows: vec![0.5, -0.5, 0.0],
            cols: vec![1.0, 0.0, -2.0, 0.0, 0.25],
        };
        raw.white = [50000.0; 3];
        raw.noise = Some([[1e-4, 1e-7], [2e-4, 2e-7], [3e-4, 3e-7]]);
        raw.orientation = 6;
        raw
    }

    fn warp(radial: Radial) -> Warp {
        let tangential = match radial {
            Radial::Fisheye => 0.0,
            _ => 1e-3,
        };
        let even = [1.0, 0.01, -0.002, 0.0, tangential, -tangential];
        let four = match radial {
            Radial::Powers { .. } => [0.0; 4],
            _ => [1.0, 0.01, -0.002, 0.0],
        };
        let mut planes = vec![even; 3];
        planes
            .iter_mut()
            .for_each(|p| p[..4].copy_from_slice(&four));
        Warp {
            planes,
            centre: [0.5, 0.49],
            radial,
        }
    }

    /// All that decides the picture is the same, and so is the picture.
    fn reopens(raw: &Raw) -> Raw {
        let again = decode(&Dng::new().encode(raw).unwrap()).unwrap();
        assert!(raw.data == again.data || raw.floats.is_some());
        assert_eq!(raw.floats, again.floats);
        assert_eq!((raw.white, raw.neutral), (again.white, again.neutral));
        assert_eq!(raw.black.rows, again.black.rows);
        assert_eq!(raw.black.cols, again.black.cols);
        assert_eq!(raw.noise, again.noise);
        assert_eq!(raw.profile, again.profile);
        assert_eq!((&raw.warp, &raw.late), (&again.warp, &again.late));
        assert_eq!(raw.look_table, again.look_table);
        assert_eq!(
            (raw.exposure, raw.orientation),
            (again.exposure, again.orientation)
        );
        assert_eq!(raw.source, again.source);
        assert_eq!(raw.develop().unwrap(), again.develop().unwrap());
        again
    }

    /// The most two pictures differ by.
    fn off(old: &Raw, new: &Raw) -> u8 {
        let (old, new) = (old.develop().unwrap(), new.develop().unwrap());
        let all = old
            .pixels
            .iter()
            .zip(&new.pixels)
            .map(|(a, b)| a.abs_diff(*b));
        all.max().unwrap()
    }

    #[test]
    fn a_mosaic_reopens_with_all_that_makes_its_picture() {
        let mut raw = mosaic();
        reopens(&raw);
        let mut powers = [0.0; 15];
        (powers[0], powers[3]) = (1.0, 0.02);
        for radial in [
            Radial::Even,
            Radial::Fisheye,
            Radial::Powers {
                terms: vec![powers; 3],
                ranges: vec![[0.0, 1.0]; 3],
                reciprocal: true,
            },
        ] {
            raw.warp = Some(warp(radial));
            reopens(&raw);
        }
    }

    /// A picture made from the DNG is bent and lit as one from the camera's file, when asked for: and else
    /// it is as if there were no lens data.
    #[cfg(feature = "edit")]
    #[gtest]
    fn lens_data_goes_along_as_opcodes() {
        use crate::edit::{Control, DevelopParams, Editor, View};
        let (width, height) = (480, 320);
        let wave = |i: usize| {
            let (x, y) = ((i / 3 % width) as f32, (i / 3 / width) as f32);
            (120.0 + 60.0 * (x / 17.0).sin() * (y / 13.0).cos()) as u8
        };
        let grey = crate::Rgb8 {
            width,
            height,
            pixels: (0..width * height * 3).map(wave).collect(),
        };
        let mut raw = crate::rendered::linear(&grey, 1);
        raw.source = Source::LinearRaw;
        raw.crop = (8, 4, 464, 312);
        let table = |by: f32| {
            (0..33)
                .map(|i| 1.0 + by * (i as f32 / 32.0).powi(2))
                .collect()
        };
        raw.lens = Some(crate::LensProfile {
            name: String::new(),
            distortion: Some([-0.05, -0.04, -0.045].map(table)),
            vignetting: Some(table(-0.4).into_iter().map(|v: f32| v * 0.9).collect()),
        });
        let picture = |raw: &Raw| {
            let editor = Editor::new(raw);
            let (edit, view) = (DevelopParams::default(), View::full());
            editor
                .render(&edit, &view, &Control::default())
                .unwrap()
                .pixels
        };
        let own = picture(&raw);
        let furthest = [true, false].map(|lens| {
            let dng = Dng::new().lens(lens);
            expect_that!(dng.keeps_lens(&raw), eq(lens));
            let new = picture(&decode(&dng.encode(&raw).unwrap()).unwrap());
            let off = own.iter().zip(&new).map(|(a, b)| (a - b).abs());
            off.fold(0.0, f32::max)
        });
        expect_that!(furthest[0], lt(0.004));
        expect_that!(furthest[1], gt(0.1));
        // What the file has of its own stays, and nothing is made of nothing.
        raw.lens = None;
        expect_false!(Dng::new().lens(true).keeps_lens(&raw));
    }

    /// Every kind of samples, of more than one tile, and with an edge a pixel into the last.
    #[rstest]
    #[case::bayer(Some((2, 2)), 1, 7)]
    #[case::x_trans(Some((6, 6)), 1, 7)]
    #[case::four_wide(Some((4, 1)), 1, 7)]
    #[case::five_wide(Some((5, 1)), 1, 7)]
    #[case::grey(None, 1, 7)]
    #[case::linear(None, 3, 7)]
    #[case::bayer_floats(Some((2, 2)), 1, 8)]
    #[case::x_trans_floats(Some((6, 6)), 1, 8)]
    #[case::linear_floats(None, 3, 8)]
    #[googletest::test]
    fn compressed_samples_come_back(
        #[case] filter: Option<(usize, usize)>,
        #[case] cpp: usize,
        #[case] compression: u16,
        #[values((481, 490), (6, 4), (960, 48))] (width, height): (usize, usize),
    ) {
        let mut raw = mosaic();
        raw.cfa = filter.map(|(cols, rows)| {
            let colours: Vec<u8> = (0..cols * rows)
                .map(|i| ((i / cols + i % cols) % 3) as u8)
                .collect();
            Cfa::new(cols, rows, &colours).unwrap()
        });
        raw.cpp = cpp;
        raw.source = match (filter, cpp) {
            (Some(_), _) => raw.source,
            (_, 1) => Source::Monochrome,
            _ => Source::LinearRaw,
        };
        if filter.is_none() {
            (raw.xyz_to_cam, raw.hue_sat_map, raw.profile) = (None, None, None);
            (raw.look_table, raw.tone_curve) = (None, None);
        }
        raw.black = Black::default();
        (raw.width, raw.height) = (width, height);
        let whole = (0, 0, width as u32, height as u32);
        (raw.active_area, raw.crop) = (whole, whole);
        let noise = crate::codecs::jpeg::tests::pseudo_random(width * height * cpp, 300);
        let ramp = noise.iter().zip(0u32..);
        raw.data = ramp.map(|(&v, i)| 900 + v + (i % 977) as u16).collect();
        if compression == 8 {
            raw.floats = Some(raw.data.iter().map(|&v| f32::from(v) / 7.0).collect());
        }
        let plain = Dng::new().encode(&raw).unwrap();
        let file = Dng::new().compressed(true).encode(&raw).unwrap();
        if width > 6 {
            expect_that!(file.len(), lt(plain.len()));
        }
        let tiff = crate::tiff::Tiff::new(&file).unwrap();
        let ifd0 = tiff.ifd(tiff.first_ifd).unwrap();
        let at = tiff.get(&ifd0, tag::SUB_IFDS).unwrap().unwrap()[0] as usize;
        let sensor = tiff.ifd(at).unwrap();
        let told = tiff.get(&sensor, tag::COMPRESSION).unwrap().unwrap()[0];
        expect_that!(told, eq(f64::from(compression)));
    }

    #[test]
    fn floats_reopen_bit_for_bit() {
        let mut raw = mosaic();
        let scale = |v: &u16| f32::from(*v) * 1.37 - 20.5;
        raw.floats = Some(raw.data.iter().map(scale).collect());
        raw.data = Vec::new();
        let whole = raw.floats.iter().flatten().map(|v| v.round() as u16);
        raw.data = whole.collect();
        reopens(&raw);
    }

    #[googletest::test]
    fn one_matrix_or_none_does_for_other_cameras() {
        let mut raw = mosaic();
        raw.xyz_to_cam = Some([[0.9, 0.0, 0.1], [0.0, 1.0, 0.0], [0.05, 0.0, 0.8]]);
        raw.profile = None;
        let again = decode(&Dng::new().encode(&raw).unwrap()).unwrap();
        expect_eq!(again.hue_sat_map, raw.hue_sat_map);
        expect_that!(off(&raw, &again), le(1));

        // Linear sRGB, as a rendered DNG has.
        (raw.cpp, raw.cfa, raw.source) = (3, None, Source::LinearRaw);
        raw.data = raw.data.iter().flat_map(|&v| [v, v / 2, v / 3]).collect();
        raw.black = Black::default();
        (raw.xyz_to_cam, raw.hue_sat_map) = (None, None);
        (raw.look_table, raw.tone_curve) = (None, None);
        let again = decode(&Dng::new().encode(&raw).unwrap()).unwrap();
        expect_eq!(again.data, raw.data);
        expect_that!(off(&raw, &again), le(1));

        let mut mono = mosaic();
        (mono.cfa, mono.source, mono.profile) = (None, Source::Monochrome, None);
        (mono.neutral, mono.xyz_to_cam, mono.hue_sat_map) = ([1.0; 3], None, None);
        (mono.look_table, mono.tone_curve) = (None, None);
        reopens(&mono);
    }

    /// Settings for the raw file stay with it; the preview is not the file's main image.
    #[googletest::test]
    fn it_says_whose_photo_it_is() {
        let raw = mosaic();
        let mut about = Metadata::default();
        about.shot.make = Some("Acme".into());
        about.shot.iso = Some(200);
        let mut xmp = crate::metadata::Xmp::default();
        xmp.set(Property::text(ns::FCS_RAW, "Develop", "{}"));
        about.xmp = Some(xmp);
        let file = Dng::new().metadata(&about).encode(&raw).unwrap();
        let said = crate::metadata::read(&file).unwrap();
        expect_eq!(said.shot.iso, Some(200));
        expect_that!(
            said.xmp.unwrap().text(ns::FCS_RAW, "Develop"),
            some(eq("{}"))
        );
        // No curve was said, so none is.
        let mut raw = raw;
        let has_curve = |raw: &Raw| {
            let file = Dng::new().encode(raw).unwrap();
            let tiff = crate::tiff::Tiff::new(&file).unwrap();
            let ifd0 = tiff.ifd(tiff.u32_at(4).unwrap() as usize).unwrap();
            tiff.get(&ifd0, PROFILE_TONE_CURVE).unwrap().is_some()
        };
        expect_true!(has_curve(&raw));
        raw.tone_curve = Some(crate::develop::DNG_TONE_CURVE.to_vec());
        expect_false!(has_curve(&raw));
        let told = crate::inspect(&file).unwrap();
        expect_eq!((told.size, told.orientation), (Some((6, 4)), 6));
        expect_eq!(told.previews.len(), 1);
    }

    #[rstest]
    #[case::finished(|r: &mut Raw| r.source = Source::Rendered)]
    #[case::damaged(|r: &mut Raw| r.partial = true)]
    #[case::below_zero(|r: &mut Raw| r.black.levels[0] = -5.0)]
    #[case::too_few_samples(|r: &mut Raw| r.data.truncate(5))]
    fn what_a_dng_would_not_hold_is_refused(#[case] change: fn(&mut Raw)) {
        let mut raw = mosaic();
        change(&mut raw);
        assert!(Dng::new().encode(&raw).is_err());
    }

    #[googletest::test]
    fn it_leaves_out_what_is_not_to_be_said() {
        let raw = mosaic();
        let mut about = Metadata::default();
        about.shot.iso = Some(200);
        about.body_serial = Some("SN-1234".into());
        let said = |dng: Dng| {
            let file = dng.encode(&raw).unwrap();
            let said = crate::metadata::read(&file).unwrap();
            (said.shot.iso, said.body_serial.is_some())
        };
        let all = Dng::new().metadata(&about);
        expect_eq!(said(all.clone()), (Some(200), true));
        expect_eq!(said(all.clone().redact(Redact::ALL)), (Some(200), false));
        expect_eq!(said(all.clone().keep(Keep::All)), (Some(200), true));
        expect_eq!(said(all.keep(Keep::Nothing)), (None, false));
    }

    /// Its maker's name once, whether the model starts with it or not.
    #[rstest]
    #[case("One", "Acme One\0")]
    #[case("Acme One", "Acme One\0")]
    #[case("Acme", "Acme\0")]
    #[googletest::test]
    fn a_camera_is_named_whole(#[case] model: &str, #[case] name: &str) {
        let mut raw = mosaic();
        raw.profile = None;
        raw.shot.make = Some("Acme".into());
        raw.shot.model = Some(model.into());
        let file = Dng::new().encode(&raw).unwrap();
        let tiff = crate::tiff::Tiff::new(&file).unwrap();
        let ifd0 = tiff.ifd(tiff.first_ifd).unwrap();
        let bytes = tiff.bytes_of(&ifd0, dng::UNIQUE_CAMERA_MODEL).unwrap();
        expect_that!(bytes, some(eq(name.as_bytes())));
        // And both versions a reader looks for.
        for tag in [dng::DNG_VERSION, dng::DNG_VERSION + 1] {
            let version = tiff.get(&ifd0, tag).unwrap();
            expect_that!(version.map(|v| v[0]), some(eq(1.0)));
        }
    }

    /// Rows go in strips of about a megabyte, and the levels of each of the samples come back.
    #[googletest::test]
    fn samples_go_in_strips() {
        let mut raw = mosaic();
        (raw.cpp, raw.cfa, raw.source) = (3, None, Source::LinearRaw);
        (raw.width, raw.height) = (400, 1000);
        (raw.active_area, raw.crop) = ((0, 0, 400, 1000), (0, 0, 400, 1000));
        raw.data = (0..400 * 1000 * 3).map(|i| (i % 5003) as u16).collect();
        (raw.xyz_to_cam, raw.hue_sat_map, raw.profile) = (None, None, None);
        (raw.look_table, raw.tone_curve) = (None, None);
        raw.black = Black {
            repeat: (1, 2),
            levels: vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
            ..Black::default()
        };
        let file = Dng::new().encode(&raw).unwrap();
        let tiff = crate::tiff::Tiff::new(&file).unwrap();
        let ifd0 = tiff.ifd(tiff.first_ifd).unwrap();
        let at = tiff.get(&ifd0, tag::SUB_IFDS).unwrap().unwrap()[0] as usize;
        let sensor = tiff.ifd(at).unwrap();
        let get = |tag| tiff.get(&sensor, tag).unwrap().unwrap();
        expect_that!(get(ROWS_PER_STRIP), eq(&vec![436.0]));
        let lengths = [436, 436, 128].map(|rows| f64::from(rows * 2400));
        expect_that!(get(tag::STRIP_BYTE_COUNTS), eq(&lengths.to_vec()));
        let again = decode(&file).unwrap();
        expect_that!(again.black.repeat, eq((1, 2)));
        expect_that!(again.black.levels, eq(&raw.black.levels));
    }

    #[googletest::test]
    fn an_image_of_nothing_is_refused() {
        let mut raw = mosaic();
        for crop in [(0, 0, 0, 0), (0, 0, 0, 2), (2, 2, 2, 0)] {
            raw.crop = crop;
            expect_that!(Dng::new().encode(&raw).is_err(), eq(true), "{crop:?}");
        }
    }

    #[googletest::test]
    fn a_change_of_any_sample_or_place_is_seen() {
        let raw = mosaic();
        let sees = |change: fn(&mut Raw)| {
            let mut other = raw.clone();
            change(&mut other);
            !is_same(&raw, &other)
        };
        expect_false!(sees(|_| ()));
        expect_true!(sees(|r| r.data[23] ^= 1));
        expect_true!(sees(|r| r.crop.0 = 0));
        expect_true!(sees(|r| r.floats = Some(vec![0.0; 24])));
        let mut old = raw.clone();
        old.floats = Some(vec![0.0; 24]);
        let mut new = old.clone();
        expect_true!(is_same(&old, &new));
        new.floats = Some(vec![-0.0; 24]);
        expect_false!(is_same(&old, &new));
    }

    /// Losslessness does not show either, but size does.
    #[googletest::test]
    fn a_sample_is_told_from_the_nearest_of_its_colour() {
        let mut raw = mosaic();
        let mut of = |cfa| {
            raw.cfa = cfa;
            step(&raw)
        };
        expect_that!(of(Some(Cfa::bayer([0, 1, 1, 2]))), eq(2));
        expect_that!(of(Cfa::new(6, 6, &[1; 36])), eq(3));
        expect_that!(of(None), eq(1));
    }

    #[googletest::test]
    fn tiles_are_no_more_than_the_photo_needs() {
        let mut raw = mosaic();
        expect_that!(tiles(&raw).parts.len(), eq(1));
        // Below the photo go the first of its last row, over and over.
        raw.cfa = Some(Cfa::bayer([0, 1, 1, 2]));
        let (wide, high) = (48, 48);
        let last = (raw.height - 1) * raw.width;
        raw.data[last..][..4].copy_from_slice(&[7, 8, 9, 10]);
        let made = tile(&raw.data, &raw, (0, 0), (wide, high));
        expect_that!(made[raw.height * wide..][..4], eq(&[7, 8, 7, 8]));
    }
}
