//! Developing a [`Raw`] into 8-bit sRGB or 16 bits of a [`ColorSpace`]: black and white levels,
//! white balance, demosaic, the default crop, camera to output colour and the transfer curve.

pub(crate) mod cmyg;
pub(crate) mod color;
pub(crate) mod demosaic;
pub(crate) mod fit;
pub(crate) mod hdr;

use crate::dng::opcodes;
use crate::{Error, Raw, Result};
use rayon::prelude::*;
use std::ops::Range;
use wide::{f32x8, f64x4, i32x8, u16x8};

/// The tone curve for a DNG's mosaic whose profile has none, fitted to Adobe's rendering
/// rather than copied from it: 183 raw.pixls.us files, each of another camera, through Adobe
/// DNG Converter 19.1, their untoned development against the preview it embedded. In linear
/// ProPhoto, the largest and smallest channels of cells of 4x4 preview pixels, near grey and
/// flat, as pairs (the tone keeps hue); medians in 12 bins even in the square root, every
/// scene weighing the same. Scenes held out of the fit come 2.9 sRGB levels from Adobe's on
/// average, against 13.4 with [`DEFAULT_TONE_CURVE`].
pub(crate) const DNG_TONE_CURVE: [[f32; 2]; 14] = [
    [0.0, 0.0],
    [0.005_71, 0.001_75],
    [0.020_33, 0.012_16],
    [0.045_93, 0.056_41],
    [0.084_99, 0.145_87],
    [0.136_55, 0.281_04],
    [0.206_14, 0.446_86],
    [0.288_60, 0.597_07],
    [0.378_76, 0.718_11],
    [0.487_04, 0.818_22],
    [0.615_94, 0.894_49],
    [0.738_56, 0.938_69],
    [0.921_14, 0.969_10],
    [1.0, 1.0],
];

/// The tone curve for the camera makers' own formats, most of whose colour is fitted to the
/// camera's preview through it. Cameras render brighter than Adobe: over 683 models this comes
/// a median 7.8 levels from their previews and [`DNG_TONE_CURVE`] 8.4. Fitted the same way to
/// one Canon scene; its shoulder above 0.45 is the spline's.
pub(crate) const DEFAULT_TONE_CURVE: [[f32; 2]; 11] = [
    [0.0, 0.0],
    [0.003_18, 0.001_43],
    [0.018_30, 0.018_65],
    [0.039_12, 0.062_52],
    [0.082_07, 0.195_35],
    [0.135_79, 0.353_51],
    [0.202_14, 0.485_80],
    [0.273_54, 0.663_42],
    [0.386_36, 0.835_02],
    [0.451_70, 0.883_58],
    [1.0, 1.0],
];

/// An 8-bit sRGB image, interleaved RGB, row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgb8 {
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// `width * height * 3` bytes.
    pub pixels: Vec<u8>,
}

/// The colours a picture's samples stand for: [`Raw::develop16_in`], [`RgbF32`]. Whole samples
/// outside the space are clipped to it; floats are not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ColorSpace {
    /// sRGB, as [`Raw::develop16`] gives.
    Srgb,
    /// Display P3: wider than sRGB, with its white and transfer curve.
    DisplayP3,
    /// ProPhoto (ROMM) RGB, white at D50, without a transfer curve: wide enough to edit in before
    /// converting to another space. It is still the toned picture; for the scene's own light,
    /// see [`Raw::render_linear`].
    LinearProPhoto,
    /// Adobe RGB (1998), white at D65, with its transfer curve, a power of 563/256.
    AdobeRgb,
    /// sRGB without its transfer curve.
    LinearSrgb,
    /// Display P3 without its transfer curve.
    LinearDisplayP3,
    /// ITU-R BT.2020's primaries, white at D65, without a transfer curve.
    LinearRec2020,
    /// ACEScg (AP1), white near D60, linear.
    AcesCg,
    /// ACES2065-1 (AP0), white near D60, linear: it holds every colour there is.
    Aces2065_1,
    /// ITU-R BT.2100 PQ, for HDR displays: BT.2020's primaries and SMPTE ST 2084's curve. Light of
    /// 1 is counted as 203 cd/m², the reference white of BT.2408, and 49.3 as its top of 10,000.
    /// Whole samples want 10 bits or more.
    Rec2100Pq,
    /// ITU-R BT.2100 HLG, for HDR displays: BT.2020's primaries and a curve that older displays show
    /// too. Light of 1 comes to 203 cd/m² on its display of 1000, which 4.9 is the top of.
    Rec2100Hlg,
}

impl ColorSpace {
    /// Linear sRGB to this space's linear light, its white adapted by Bradford.
    pub(crate) fn srgb_to(self) -> color::Matrix {
        let aces = color::xy_to_xyz(color::ACES_XY);
        match self {
            Self::Srgb | Self::LinearSrgb => color::IDENTITY,
            Self::DisplayP3 | Self::LinearDisplayP3 => color::p3_from_srgb(),
            Self::LinearProPhoto => color::prophoto_from_srgb(),
            Self::AdobeRgb => color::rgb_from_srgb(color::ADOBE_RGB, color::D65),
            Self::LinearRec2020 | Self::Rec2100Pq | Self::Rec2100Hlg => {
                color::rgb_from_srgb(color::REC_2020, color::D65)
            }
            Self::AcesCg => color::rgb_from_srgb(color::AP1, aces),
            Self::Aces2065_1 => color::rgb_from_srgb(color::AP0, aces),
        }
    }

    /// Whether whole samples are proportional to light, not encoded by a transfer curve.
    pub fn is_linear(self) -> bool {
        !matches!(self, Self::Srgb | Self::DisplayP3 | Self::AdobeRgb) && !self.is_hdr()
    }

    /// Whether whole samples can say that something is brighter than white.
    pub fn is_hdr(self) -> bool {
        matches!(self, Self::Rec2100Pq | Self::Rec2100Hlg)
    }

    /// Its primaries and its transfer curve by their numbers in ITU-T H.273 (CICP), as AVIF, PNG and
    /// JPEG XL files name them; `None` for a space that has none there.
    pub fn cicp(self) -> Option<(u8, u8)> {
        Some(match self {
            Self::Srgb => (1, 13),
            Self::LinearSrgb => (1, 8),
            Self::DisplayP3 => (12, 13),
            Self::LinearDisplayP3 => (12, 8),
            Self::LinearRec2020 => (9, 8),
            Self::Rec2100Pq => (9, 16),
            Self::Rec2100Hlg => (9, 18),
            Self::LinearProPhoto | Self::AdobeRgb | Self::AcesCg | Self::Aces2065_1 => return None,
        })
    }

    /// The chromaticities of its red, green and blue.
    pub(crate) fn primaries(self) -> [[f32; 2]; 3] {
        match self {
            Self::Srgb | Self::LinearSrgb => color::SRGB,
            Self::DisplayP3 | Self::LinearDisplayP3 => color::DISPLAY_P3,
            Self::LinearProPhoto => color::PROPHOTO,
            Self::AdobeRgb => color::ADOBE_RGB,
            Self::LinearRec2020 | Self::Rec2100Pq | Self::Rec2100Hlg => color::REC_2020,
            Self::AcesCg => color::AP1,
            Self::Aces2065_1 => color::AP0,
        }
    }

    /// The chromaticity of its white.
    pub fn white(self) -> [f32; 2] {
        match self {
            Self::LinearProPhoto => color::D50_XY,
            Self::AcesCg | Self::Aces2065_1 => color::ACES_XY,
            _ => color::D65_XY,
        }
    }

    /// A colour's linear light as this space's whole samples count it, 0 to 1; what is outside the
    /// space ends there, and NaN is 0.
    pub(crate) fn encode_rgb(self, p: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Rec2100Pq => p.map(hdr::pq),
            Self::Rec2100Hlg => hdr::hlg(p),
            _ => p.map(|v| self.encode(color::held(v, 0.0, 1.0))),
        }
    }

    /// [`ColorSpace::encode_rgb`] undone.
    #[cfg(feature = "export")]
    pub(crate) fn decode_rgb(self, p: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Rec2100Pq => p.map(hdr::from_pq),
            Self::Rec2100Hlg => hdr::from_hlg(p),
            _ => p.map(|v| self.decode(v)),
        }
    }

    /// Linear light in [0, 1] as the whole samples of a space that is not HDR count it.
    pub(crate) fn encode(self, v: f32) -> f32 {
        match self {
            Self::Srgb | Self::DisplayP3 => color::srgb_encode(v),
            Self::AdobeRgb => v.powf(256.0 / 563.0),
            _ => v,
        }
    }

    /// [`ColorSpace::encode`] undone.
    pub(crate) fn decode(self, v: f32) -> f32 {
        match self {
            Self::Srgb | Self::DisplayP3 => color::srgb_decode(v),
            Self::AdobeRgb => v.powf(563.0 / 256.0),
            _ => v,
        }
    }
}

/// A picture in 32-bit floats, interleaved RGB, row by row: always linear light of its space's
/// primaries, whether or not [`ColorSpace::is_linear`]; the transfer curve is applied as it is
/// made whole. Values below 0 are colours outside the space, and values above 1 are brighter
/// than white.
#[derive(Clone, Debug, PartialEq)]
pub struct RgbF32 {
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// `width * height * 3` samples.
    pub pixels: Vec<f32>,
    /// The primaries and white of the samples.
    pub space: ColorSpace,
}

impl RgbF32 {
    /// The samples in another space, none of them clipped.
    pub fn into_space(mut self, space: ColorSpace) -> Self {
        if space.srgb_to() != self.space.srgb_to() {
            let back = color::inverse(&self.space.srgb_to()).unwrap_or(color::IDENTITY);
            let to = color::mul(&space.srgb_to(), &back);
            let pixels = self.pixels.par_chunks_mut(3 << 12);
            pixels.for_each(|run| {
                for p in run.as_chunks_mut::<3>().0 {
                    *p = color::apply(&to, *p);
                }
            });
        }
        Self { space, ..self }
    }

    /// Whole samples: clipped to what the space holds, through its transfer curve, NaN as 0.
    fn whole<T: Copy + Send + Default>(&self, level: impl Fn(f32) -> T + Sync) -> Vec<T> {
        let mut out = vec![T::default(); self.pixels.len()];
        let runs = out.par_chunks_mut(3 << 12);
        runs.zip(self.pixels.par_chunks(3 << 12))
            .for_each(|(out, run)| {
                let out = out.as_chunks_mut::<3>().0;
                for (o, p) in out.iter_mut().zip(run.as_chunks::<3>().0) {
                    *o = self.space.encode_rgb(*p).map(&level);
                }
            });
        out
    }

    /// As 8-bit samples of its space.
    pub fn to_rgb8(&self) -> Rgb8 {
        Rgb8 {
            width: self.width,
            height: self.height,
            pixels: self.whole(|v| (v * 255.0 + 0.5) as u8),
        }
    }

    /// As 16-bit samples of its space.
    pub fn to_rgb16(&self) -> Rgb16 {
        Rgb16 {
            width: self.width,
            height: self.height,
            pixels: self.whole(|v| (v * 65535.0 + 0.5) as u16),
        }
    }
}

/// A 16-bit image, interleaved RGB, row by row: [`Rgb8`] in finer steps, for editing. sRGB
/// unless [`Raw::develop16_in`] was asked for another space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgb16 {
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// `width * height * 3` samples, white at 65535.
    pub pixels: Vec<u16>,
}

impl Raw {
    /// Develop into 8-bit sRGB, not yet oriented: apply [`Raw::orientation`] to display it.
    /// Rows go to rayon's pool, which an app developing many images at once shares.
    pub fn develop(&self) -> Result<Rgb8> {
        let curve: &[u8; color::CURVE_SIZE] = &color::SRGB_CURVE;
        let top = f32x8::splat((color::CURVE_SIZE - 1) as f32);
        let (width, height, pixels) = self.render(&color::IDENTITY, |v| {
            // NaN becomes 0 or stays itself, and either looks up entry 0.
            let v = v.fast_max(f32x8::ZERO).fast_min(f32x8::ONE);
            let at = (v * top + f32x8::splat(0.5)).fast_trunc_int();
            at.to_array()
                .map(|at| curve[at as usize % color::CURVE_SIZE])
        })?;
        Ok(Rgb8 {
            width,
            height,
            pixels,
        })
    }

    /// [`Raw::develop`] into 16-bit sRGB: the same picture and transfer curve, in finer steps.
    pub fn develop16(&self) -> Result<Rgb16> {
        self.develop16_in(ColorSpace::Srgb)
    }

    /// [`Raw::develop16`] into another colour space. The samples carry no profile: a file they
    /// are saved to must name the space.
    pub fn develop16_in(&self, space: ColorSpace) -> Result<Rgb16> {
        if space.is_hdr() {
            let (width, height, pixels) = self.render(&space.srgb_to(), |v| v.to_array())?;
            return Ok(RgbF32 {
                width,
                height,
                pixels,
                space,
            }
            .to_rgb16());
        }
        let curve = &color::SRGB_CURVE_16;
        let encoded = |v: f32x8| v.to_array().map(|v| color::srgb16(curve, v));
        let (width, height, pixels) = match space {
            ColorSpace::Srgb => self.render(&color::IDENTITY, encoded),
            ColorSpace::DisplayP3 => self.render(&color::p3_from_srgb(), encoded),
            ColorSpace::AdobeRgb => self.render(&space.srgb_to(), |v| {
                let level = |v: f32| (space.encode(v.clamp(0.0, 1.0)) * 65535.0).round() as u16;
                v.to_array().map(level)
            }),
            _ => self.render(&space.srgb_to(), |v| {
                // NaN is 0.
                v.to_array()
                    .map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16)
            }),
        }?;
        Ok(Rgb16 {
            width,
            height,
            pixels,
        })
    }

    /// The developed picture's width, height and samples, each made by `level` from the linear
    /// colour `from_srgb` takes linear sRGB to, eight at a time.
    fn render<T: Copy + Default + Send>(
        &self,
        from_srgb: &color::Matrix,
        level: impl Fn(f32x8) -> [T; 8] + Sync,
    ) -> Result<(usize, usize, Vec<T>)> {
        self.check()?;
        let (ax, ay, aw, ah) = self.active_area;
        let (ax, ay, aw, ah) = (ax as usize, ay as usize, aw as usize, ah as usize);
        let cpp = self.cpp;
        let lift = self.exposure.exp2();
        let mul = balance(self.neutral);
        // Recovering highlights, the colour with the greatest gain clips at 1 and the others
        // below it, so all the sensor measured is kept; the exposure, after that, makes up for it.
        let most = mul.iter().copied().fold(1.0, f32::max);
        let coloured = self.cfa.is_some() || self.cpp == 3;
        let (mul, lift, recovered) = match self.recover_highlights && coloured && most > 1.0 {
            true => (mul.map(|g| g / most), 1.0, Some(lift * most)),
            false => (mul, lift, None),
        };
        // Sample `s` of each pixel at columns `xs` of the active area's row `y`, linear, balanced
        // by `gains` (which repeat along the row) and clipped at white so highlights that clipped in one channel
        // stay neutral instead of turning magenta, then exposed at BaselineExposure.
        let levels = |y: usize, xs: Range<usize>, s: usize, gains: &[f32], out: &mut [f32]| {
            // The row's black levels go into `out` first, then each becomes its sample's level.
            self.black.row(y, xs.start, s, cpp, out);
            let eights: Vec<f32x8> = (0..gains.len())
                .map(|k| {
                    let gain = |l| gains[(xs.start + k * 8 + l) % gains.len()];
                    f32x8::from(std::array::from_fn::<f32, 8, _>(gain))
                })
                .collect();
            let src =
                &self.data[((ay + y) * self.width + ax) * cpp..][..aw * cpp][xs.start * cpp..];
            let white = self.white[s];
            let (outs, rest) = out.as_chunks_mut::<8>();
            let done = outs.len() * 8;
            for ((o, v), k) in outs
                .iter_mut()
                .zip(src.chunks_exact(8 * cpp))
                .zip(eights.iter().cycle())
            {
                let v = match v.as_array::<8>() {
                    Some(v) => u16x8::from(*v),
                    None => u16x8::from(std::array::from_fn::<u16, 8, _>(|l| v[l * cpp + s])),
                };
                let (v, b) = (i32x8::from_u16x8(v).round_float(), f32x8::from(*o));
                let range = (f32x8::splat(white) - b).max(f32x8::splat(1.0));
                let z = color::clamp8((v - b) / range * *k, 0.0, 1.0);
                *o = exposed8(z, lift).to_array();
            }
            for (x, o) in (done..).zip(rest) {
                let (v, b) = (f32::from(src[x * cpp + s]), *o);
                let range = (white - b).max(1.0);
                let gain = gains[(xs.start + x) % gains.len()];
                *o = exposed(((v - b) / range * gain).clamp(0.0, 1.0), lift);
            }
        };
        // The columns `xs` of row `y` of the mosaic.
        let mosaic = |y: usize, xs: Range<usize>, out: &mut [f32]| {
            if let Some(cfa) = self.cfa {
                let gains: Vec<f32> = (0..cfa.size().0)
                    .map(|x| mul[usize::from(cfa.at(y, x))])
                    .collect();
                levels(y, xs, 0, &gains, out);
            }
        };
        let bayer = self.cfa.and_then(|cfa| cfa.as_bayer());
        let directional = bayer.map(|b| demosaic::Directional::new(aw, ah, b, mosaic));
        let difference = match (self.cfa, bayer) {
            (Some(cfa), None) => {
                let row = |y: usize, out: &mut [f32]| mosaic(y, 0..aw, out);
                Some(demosaic::Difference::new(aw, ah, cfa, row))
            }
            _ => None,
        };
        let lines = || match (&directional, &difference) {
            (Some(m), _) => Some(m.lines()),
            (_, Some(d)) => Some(d.lines()),
            _ => None,
        };
        // The red of the pixels at columns `xs` of a row of the area, then their green, then their
        // blue: demosaiced, or the samples themselves. The demosaic by difference makes whole rows.
        type Lines = Option<demosaic::Lines>;
        let fill = |y: usize, xs: Range<usize>, lines: &mut Lines, row: &mut [f32]| {
            let w = xs.len();
            match (&directional, &difference, lines) {
                (Some(m), _, Some(lines)) => m.row(y, xs, lines, row),
                (_, Some(d), Some(lines)) => d.row(y, lines, row),
                _ if cpp == 3 => {
                    for (s, out) in row.chunks_exact_mut(w).enumerate() {
                        levels(y, xs.clone(), s, &mul[s..=s], out);
                    }
                }
                _ => {
                    levels(y, xs, 0, &[1.0], &mut row[..w]);
                    row.copy_within(..w, w);
                    row.copy_within(..w, 2 * w);
                }
            }
            let Some(lift) = recovered else { return };
            let (red, rest) = row.split_at_mut(w);
            let (green, blue) = rest.split_at_mut(w);
            for ((r, g), b) in red.iter_mut().zip(green).zip(blue) {
                [*r, *g, *b] = rebuilt([*r, *g, *b], mul).map(|v| exposed(v, lift));
            }
        };
        let warper = self
            .warp
            .as_ref()
            .and_then(|warp| opcodes::Warper::new(aw, ah, warp));

        let to_srgb = color::srgb_from_camera(self.xyz_to_cam.as_ref());
        // With a profile's hue/saturation map, look table or tone curve: camera to linear
        // ProPhoto, each of them in that order, then the output's colour.
        let profiled =
            self.hue_sat_map.is_some() || self.look_table.is_some() || self.tone_curve.is_some();
        let tone = self.tone_curve.as_deref().map(color::tone_table);
        let profile = |mut c: [f32; 3]| {
            for map in [&self.hue_sat_map, &self.look_table].into_iter().flatten() {
                c = map.apply(c);
            }
            match &tone {
                Some(table) => color::rgb_tone(table, c),
                None => c,
            }
        };
        let lattice = profiled.then(|| color::Lattice::new(profile));
        let to_prophoto = color::prophoto_from_srgb();
        let into = color::mul(&to_prophoto, &to_srgb);
        let back = color::inverse(&to_prophoto).unwrap_or(color::IDENTITY);
        let back = color::mul(from_srgb, &back);
        let direct = color::mul(from_srgb, &to_srgb);
        let (cx, cy, cw, ch) = self.crop;
        let (cx, cy, cw, ch) = (cx as usize, cy as usize, cw as usize, ch as usize);
        let mut pixels = vec![T::default(); cw * ch * 3];
        // A row's colour: from its red, green and blue to the output's.
        let encode = |planes: [&[f32]; 3], out: &mut [T]| {
            let [r, g, b] = planes.map(|p| p.as_chunks::<8>());
            let (outs8, outs_rest) = out.as_chunks_mut::<24>();
            // Eight pixels at a time, lane for lane the arithmetic below.
            for (((r, g), b), o) in r.0.iter().zip(g.0).zip(b.0).zip(outs8) {
                let v = [r, g, b].map(|p| f32x8::from(*p));
                let rgb = match &lattice {
                    Some(lattice) => color::apply8(&back, lattice.apply8(color::apply8(&into, v))),
                    None => color::apply8(&direct, v),
                };
                let rgb = rgb.map(&level);
                for (l, o) in o.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                    *o = std::array::from_fn(|k| rgb[k][l]);
                }
            }
            for (x, o) in outs_rest.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let px = [r.1[x], g.1[x], b.1[x]];
                let rgb = match &lattice {
                    Some(lattice) => color::apply(&back, lattice.apply(color::apply(&into, px))),
                    None => color::apply(&direct, px),
                };
                *o = rgb.map(|v| level(f32x8::splat(v))[0]);
            }
        };
        let late = self.late.of(aw, ah);
        // shortcut: balanced and exposed already, which its gains commute with but its curves do
        // not; run it on camera colour if files with curves there turn up.
        // What follows the warp, to the red, green and blue of row `y` from column `x` on.
        let finish = |y: usize, x: usize, line: &mut [f32], pixels: &mut Vec<f32>| {
            if late.is_empty() {
                return;
            }
            let w = line.len() / 3;
            pixels.clear();
            pixels.extend((0..w * 3).map(|i| line[i % 3 * w + i / 3]));
            late.iter().for_each(|op| op(y, x, pixels));
            for (i, v) in pixels.iter().enumerate() {
                line[i % 3 * w + i / 3] = *v;
            }
        };
        let bands = pixels.par_chunks_mut((cw * 3 * BAND).max(1)).enumerate();
        let Some(warper) = &warper else {
            bands.for_each_init(
                || (vec![0.0f32; aw * 3], lines(), Vec::new()),
                |(line, lines, pixels), (k, band)| {
                    for (y, out) in (cy + k * BAND..).zip(band.chunks_exact_mut(cw * 3)) {
                        fill(y, 0..aw, lines, line);
                        finish(y, 0, line, pixels);
                        encode([0, 1, 2].map(|c| &line[c * aw + cx..][..cw]), out);
                    }
                },
            );
            return Ok((cw, ch, pixels));
        };
        // A warp reads anywhere in the image, but tiles of its rows only near one another: each
        // has made just the part of the image it reads. One that reads too much for that needs
        // the image whole, as does the demosaic that makes whole rows.
        let make_whole = || -> Result<Vec<f32>> {
            // The warp counts samples in 32 bits.
            if i32::try_from(aw * 3 * ah).is_err() {
                return Err(Error::TooLarge("RAW image is too large to warp".into()));
            }
            let mut whole = vec![0.0f32; aw * 3 * ah];
            whole
                .par_chunks_mut(aw * 3 * BAND)
                .enumerate()
                .for_each_init(lines, |lines, (k, band)| {
                    for (y, row) in (k * BAND..).zip(band.chunks_exact_mut(aw * 3)) {
                        fill(y, 0..aw, lines, row);
                    }
                });
            Ok(whole)
        };
        let develop = |whole: Option<Vec<f32>>, pixels: &mut [T]| {
            pixels
                .par_chunks_mut((cw * 3 * BAND).max(1))
                .enumerate()
                .try_for_each_init(
                    || {
                        let lands: [opcodes::Landings; BAND] =
                            std::array::from_fn(|_| <_>::default());
                        let line = [0.0f32; TILE * 3];
                        (lands, lines(), Vec::new(), line, Vec::new())
                    },
                    |(lands, lines, part, line, pixels), (k, band)| {
                        for left in (0..cw).step_by(TILE) {
                            let xs = cx + left..cx + cw.min(left + TILE);
                            let rows = band.chunks_exact_mut(cw * 3).zip(&mut *lands);
                            let mut from = [(usize::MAX, 0); 2];
                            for (y, (_, lands)) in (cy + k * BAND..).zip(rows) {
                                let lands = warper.lands(y, xs.clone(), lands);
                                for ((start, end), b) in from.iter_mut().zip(lands) {
                                    (*start, *end) = (b.start.min(*start), b.end.max(*end));
                                }
                            }
                            let [across, down] = from.map(|(start, end)| start..end);
                            // The demosaic starts at an even column.
                            let across = across.start / 2 * 2..across.end;
                            let from = if let Some(whole) = &whole {
                                opcodes::Part {
                                    data: whole,
                                    x: 0,
                                    y: 0,
                                    w: aw,
                                }
                            } else {
                                let w = across.len();
                                if w * down.len() > PART {
                                    return None;
                                }
                                part.resize(w * down.len() * 3, 0.0f32);
                                if let Some(lines) = lines {
                                    lines.reset();
                                }
                                for (y, row) in down.clone().zip(part.chunks_exact_mut(w * 3)) {
                                    fill(y, across.clone(), lines, row);
                                }
                                opcodes::Part {
                                    data: part,
                                    x: across.start,
                                    y: down.start,
                                    w,
                                }
                            };
                            let w = xs.len();
                            let rows = band.chunks_exact_mut(cw * 3).zip(&*lands);
                            for (y, (out, lands)) in (cy + k * BAND..).zip(rows) {
                                let line = &mut line[..w * 3];
                                warper.row(lands, from, line);
                                finish(y, xs.start, line, pixels);
                                encode(
                                    [0, 1, 2].map(|c| &line[c * w..][..w]),
                                    &mut out[left * 3..][..w * 3],
                                );
                            }
                        }
                        Some(())
                    },
                )
        };
        if develop(
            difference.is_some().then(make_whole).transpose()?,
            &mut pixels,
        )
        .is_none()
        {
            develop(Some(make_whole()?), &mut pixels);
        }
        Ok((cw, ch, pixels))
    }
}

/// Rows to a job: a demosaic makes a few more, those its first ones read.
const BAND: usize = 32;

/// Columns to a tile of a warped image: what a tile reads then stays in a core's cache.
const TILE: usize = 128;

/// The most pixels of the image a tile has made for itself.
const PART: usize = 1 << 18;

/// Output level, as a fraction of white, below which a lift stays linear.
pub(crate) const KNEE: f32 = 0.75;

/// A balanced level in [0, 1] lifted by `lift` (2 to the exposure). A lift of one or less
/// is linear. A greater one is linear up to [`KNEE`], about 0.4 EV below white, then rolls
/// off so the sensor's white still lands on white instead of everything above
/// `1 / lift` clipping: m z / (1 + (m - 1) z) over the rest, z running from 0 at the knee
/// to 1 at white, its slope m at the knee matching the linear part's.
pub(crate) fn exposed(x: f32, lift: f32) -> f32 {
    let y = x * lift;
    if lift <= 1.0 || y <= KNEE {
        return y;
    }
    // In f64 and as 1 - (1 - z) / (1 + (m - 1) z), the same curve: at large lifts the
    // plain form rounds past white.
    let (x, lift, knee) = (f64::from(x), f64::from(lift), f64::from(KNEE));
    let start = knee / lift;
    let z = (x - start) / (1.0 - start);
    let m = (lift - knee) / (1.0 - knee);
    (1.0 - (1.0 - knee) * (1.0 - z) / (1.0 + (m - 1.0) * z)) as f32
}

/// [`exposed`] eight at a time, lane by lane the same arithmetic.
fn exposed8(x: f32x8, lift: f32) -> f32x8 {
    let y = x * f32x8::splat(lift);
    if lift <= 1.0 || y.simd_le(f32x8::splat(KNEE)).all() {
        return y;
    }
    let (xs, lift, knee) = (x.to_array(), f64::from(lift), f64::from(KNEE));
    let one = f64x4::splat(1.0);
    let start = knee / lift;
    let m = (lift - knee) / (1.0 - knee);
    let rolled = |from: usize| {
        let x = f64x4::from(std::array::from_fn::<f64, 4, _>(|l| {
            f64::from(xs[from + l])
        }));
        let z = (x - f64x4::splat(start)) / f64x4::splat(1.0 - start);
        let above = f64x4::splat(1.0 - knee) * (one - z) / (one + f64x4::splat(m - 1.0) * z);
        (one - above).to_array().map(|v| v as f32)
    };
    let ([a, b, c, d], [e, f, g, h]) = (rolled(0), rolled(4));
    let past = f32x8::from([a, b, c, d, e, f, g, h]);
    y.simd_le(f32x8::splat(KNEE)).select(y, past)
}

/// Shares of where a colour clips, from which it starts to count as clipped and at which it
/// has: some sensors stop at 0.93 of the white level their files give.
pub(crate) const CLIPPING: [f32; 2] = [0.85, 0.93];

/// Balanced `rgb`, whose colours clip at `clips`, with those that did made up from the rest: as
/// bright as the mean of the other two, or, where all clipped, as the brightest, for white.
/// Over 88 raw.pixls.us files clipped on purpose this comes 0.03 EV from the true brightness
/// where one colour clipped, against 0.20 when cut at white.
pub(crate) fn rebuilt(rgb: [f32; 3], clips: [f32; 3]) -> [f32; 3] {
    let [from, to] = CLIPPING;
    let clipped: [f32; 3] =
        std::array::from_fn(|c| ((rgb[c] / clips[c] - from) / (to - from)).clamp(0.0, 1.0));
    let made: [f32; 3] = std::array::from_fn(|c| {
        let others = (rgb[(c + 1) % 3] + rgb[(c + 2) % 3]) / 2.0;
        rgb[c] + clipped[c] * (others - rgb[c]).max(0.0)
    });
    let top = made.iter().copied().fold(0.0, f32::max);
    let all = clipped.iter().copied().fold(1.0, f32::min);
    made.map(|v| v + all * (top - v))
}

/// White-balance gains from the camera neutral, the smallest one, so no channel is
/// darkened and white clips in all channels together.
pub(crate) fn balance(neutral: [f32; 3]) -> [f32; 3] {
    let inv = neutral.map(|n| if n > 0.0 { 1.0 / n } else { 1.0 });
    let least = inv.iter().copied().fold(f32::INFINITY, f32::min);
    inv.map(|g| g / least)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::Black;
    use googletest::prelude::*;
    use proptest::prelude::*;
    use rstest::rstest;

    pub(crate) fn raw(
        cpp: usize,
        cfa: Option<[u8; 4]>,
        data: Vec<u16>,
        width: usize,
        height: usize,
    ) -> Raw {
        Raw {
            lens: None,
            width,
            height,
            cpp,
            data,
            cfa: cfa.map(crate::Cfa::bayer),
            active_area: (0, 0, width as u32, height as u32),
            crop: (0, 0, width as u32, height as u32),
            black: Black {
                repeat: (1, 1),
                levels: vec![0.0; cpp],
                ..Black::default()
            },
            white: [1000.0; 3],
            neutral: [1.0; 3],
            xyz_to_cam: None,
            hue_sat_map: None,
            look_table: None,
            tone_curve: None,
            exposure: 0.0,
            floats: None,
            recover_highlights: false,
            warp: None,
            late: Default::default(),
            profile: None,
            color_source: Default::default(),
            corrected: Default::default(),
            noise: None,
            orientation: 1,
            partial: false,
            source: crate::Source::Mosaic,
            shot: crate::Shot::default(),
        }
    }

    /// What `develop` and `develop16` gave before the editor was built beside them: a mosaic, an
    /// X-Trans one and full colour, with a matrix, a lift and a tone curve, by hash. Other systems'
    /// powers and logarithms round otherwise.
    #[cfg(windows)]
    #[rstest::rstest]
    #[case::bayer(1, 0, HASHES[0])]
    #[case::x_trans(1, 1, HASHES[1])]
    #[case::colour(3, 2, HASHES[2])]
    fn developing_gives_what_it_always_gave(
        #[case] cpp: usize,
        #[case] kind: usize,
        #[case] want: [u64; 3],
    ) {
        let (w, h) = (61, 47);
        let data = (0..w * h * cpp).map(|i| ((i * 7919 + i * i % 613) % 1000) as u16);
        let mut r = raw(cpp, None, data.collect(), w, h);
        let x_trans = [
            1, 1, 0, 1, 1, 2, 1, 1, 2, 1, 1, 0, 2, 0, 1, 0, 2, 1, 1, 1, 2, 1, 1, 0, 1, 1, 0, 1, 1,
            2, 0, 2, 1, 2, 0, 1,
        ];
        r.cfa = match kind {
            0 => Some(crate::Cfa::bayer([0, 1, 1, 2])),
            1 => crate::Cfa::new(6, 6, &x_trans),
            _ => None,
        };
        r.neutral = [0.5, 1.0, 0.7];
        r.xyz_to_cam =
            color::xyz_to_cam_for(&[[1.6, -0.5, -0.1], [-0.2, 1.5, -0.3], [0.0, -0.5, 1.5]]);
        r.exposure = 0.7;
        r.tone_curve = Some(DEFAULT_TONE_CURVE.to_vec());
        let hash = |bytes: &mut dyn Iterator<Item = u8>| {
            bytes.fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
            })
        };
        let sixteen = |r: &Raw, space| {
            let out = r.develop16_in(space).unwrap().pixels;
            hash(&mut out.into_iter().flat_map(u16::to_le_bytes))
        };
        let eight = hash(&mut r.develop().unwrap().pixels.into_iter());
        let wide = sixteen(&r, ColorSpace::LinearProPhoto);
        r.recover_highlights = true;
        let got = [eight, wide, sixteen(&r, ColorSpace::DisplayP3)];
        assert_that!(got, eq(want));
    }

    #[cfg(windows)]
    const HASHES: [[u64; 3]; 3] = [
        [0xf6a31d58e27e0962, 0x557ff670eff03850, 0xc098e1fcebab7a78],
        [0xb846427decf7f97f, 0x7cf7b10a6f21c46c, 0x2fc7743c77b1ada1],
        [0xddf9b24966928c51, 0xeec23f0d1e9a0326, 0x59ad72f5e9a04cf8],
    ];

    #[test]
    fn a_hue_sat_map_is_applied_between_camera_and_srgb() {
        let mut r = raw(3, None, vec![600, 300, 150], 1, 1);
        let plain = r.develop().unwrap().pixels;
        let map = |entry| crate::HueSatMap {
            divisions: [6, 2, 1],
            srgb_value: false,
            entries: vec![entry; 12],
        };
        // A map that changes nothing changes nothing.
        r.hue_sat_map = Some(map([0.0, 1.0, 1.0]));
        let same = r.develop().unwrap().pixels;
        for (a, b) in plain.iter().zip(&same) {
            assert_that!(a.abs_diff(*b), le(1));
        }
        // One that takes all saturation leaves grey.
        r.hue_sat_map = Some(map([0.0, 0.0, 1.0]));
        let grey = r.develop().unwrap().pixels;
        assert_that!(
            grey,
            elements_are![gt(&plain[1]), eq(&grey[0]), eq(&grey[0])]
        );
    }

    #[rstest]
    #[case::colour(3, None)]
    #[case::filter(1, Some([0, 1, 1, 2]))]
    #[case::monochrome(1, None)]
    fn one_ev_is_twice_the_light(#[case] cpp: usize, #[case] cfa: Option<[u8; 4]>) {
        let at = |level: u16, exposure: f32| {
            let mut r = raw(cpp, cfa, vec![level; 4 * cpp], 2, 2);
            r.exposure = exposure;
            r.develop().unwrap().pixels
        };
        assert_that!(at(180, 1.0), eq(&at(360, 0.0)));
        assert_that!(at(360, -1.0), eq(&at(180, 0.0)));
        // Lifted past the knee it rolls off: 0.7 of white reaches 0.961, not white.
        assert_that!(at(700, 1.0), each(eq(&251)));
        assert_that!(at(1000, 1.0), each(eq(&255)));
    }

    #[rstest]
    #[case::none(1.0)]
    #[case::a_lowering(0.5)]
    fn exposure_without_a_lift_is_linear(#[case] lift: f32) {
        for x in [0.0, 0.3, 0.75, 0.9, 1.0] {
            assert_that!(exposed(x, lift), eq(x * lift));
        }
    }

    #[gtest]
    fn a_lift_is_linear_below_the_knee_and_meets_white() {
        // One EV: linear to 0.375, then 0.7 reaches 0.75 + 0.25 * 2.6 / 3.08.
        expect_that!(exposed(0.3, 2.0), eq(0.6));
        expect_that!(exposed(0.375, 2.0), eq(0.75));
        expect_that!(exposed(0.7, 2.0), near(0.75 + 0.25 * 2.6 / 3.08, 1e-6));
        expect_that!(exposed(1.0, 2.0), near(1.0, 1e-6));
    }

    proptest! {
        #[test]
        fn a_lift_rolls_off_smoothly_to_white(ev in 0.01f32..16.0, x in 0.0f32..0.999) {
            let lift = ev.exp2();
            prop_assert!((exposed(1.0, lift) - 1.0).abs() < 1e-5);
            let (a, b) = (exposed(x, lift), exposed(x + 0.001, lift));
            prop_assert!(b >= a && b <= 1.0);
            // No kink at the knee: the slope just above it is the linear one.
            let start = KNEE / lift;
            let slope = (exposed(start + 1e-4 / lift, lift) - KNEE) / (1e-4 / lift);
            prop_assert!((slope / lift - 1.0).abs() < 0.01, "{slope} against {lift}");
        }
    }

    #[test]
    fn a_look_table_is_applied_like_a_map() {
        let mut r = raw(3, None, vec![600, 300, 150], 1, 1);
        r.look_table = Some(crate::HueSatMap {
            divisions: [6, 2, 1],
            srgb_value: false,
            entries: vec![[0.0, 0.0, 1.0]; 12],
        });
        let grey = r.develop().unwrap().pixels;
        assert_that!(
            grey,
            elements_are![eq(&grey[0]), eq(&grey[0]), eq(&grey[0])]
        );
    }

    #[test]
    fn a_tone_curve_is_applied_after_the_matrices() {
        // Grey at 0.18 through a curve that takes 0.18 to 0.5: sRGB 188 instead of 118.
        let mut r = raw(3, None, vec![180, 180, 180], 1, 1);
        assert_that!(r.develop().unwrap().pixels, each(eq(&118)));
        r.tone_curve = Some(vec![[0.0, 0.0], [0.18, 0.5], [1.0, 1.0]]);
        let toned = r.develop().unwrap().pixels;
        assert_that!(toned, each(all!(ge(&187), le(&189))));
    }

    #[test]
    fn white_and_black_reach_the_ends_of_the_range() {
        let image = raw(3, None, vec![1000, 1000, 1000, 0, 0, 0], 2, 1)
            .develop()
            .unwrap();
        assert_that!(
            image.pixels,
            elements_are![eq(&255), eq(&255), eq(&255), eq(&0), eq(&0), eq(&0)]
        );
    }

    #[gtest]
    fn black_level_and_white_balance_apply_per_channel() {
        let mut r = raw(3, None, vec![600, 350, 225], 1, 1);
        r.black.levels = vec![100.0, 100.0, 100.0];
        r.white = [1100.0; 3];
        // Neutral (0.5, 0.25, 0.125): gains 1, 2, 4, so (0.5, 0.25, 0.125) of range is grey.
        r.neutral = [1.0, 0.5, 0.25];
        let px = r.develop().unwrap().pixels;
        expect_that!(px[0], eq(px[1]));
        expect_that!(px[1], eq(px[2]));
    }

    #[gtest]
    fn a_flat_grey_mosaic_develops_to_flat_grey_inside_its_crop() {
        let mut r = raw(1, Some([0, 1, 1, 2]), vec![500; 8 * 6], 8, 6);
        r.crop = (2, 1, 4, 3);
        let image = r.develop().unwrap();
        expect_that!((image.width, image.height), eq((4, 3)));
        let first = image.pixels[0];
        expect_that!(image.pixels, each(eq(&first)));
        // Half of white, through the sRGB curve: about 188.
        expect_that!(first, all!(ge(187), le(189)));
    }

    #[test]
    fn an_active_area_outside_the_data_is_an_error() {
        let mut r = raw(1, None, vec![0; 4], 2, 2);
        r.active_area = (1, 1, 2, 2);
        assert!(r.develop().is_err());
    }

    #[test]
    fn three_samples_a_pixel_need_three_times_the_data() {
        let r = raw(3, None, vec![0; 4 * 3 * 3 - 1], 4, 3);
        assert!(r.develop().is_err());
    }

    #[test]
    fn linear_samples_come_from_the_active_area_and_crop() {
        // Linear levels whose sRGB values are known: 0 -> 0, 0.18 -> 118, 0.5 -> 188, 1 -> 255.
        let levels = [0.0, 0.18, 0.5, 1.0];
        let srgb = [0, 118, 188, 255];
        let pick = |y: usize, x: usize, s: usize| (y * 3 + x + s) % 4;
        // A 3x2 active area at (1, 1) of a 5x4 image; everything outside it reads 0.8.
        let mut data = vec![900u16; 5 * 4 * 3];
        for y in 0..2 {
            for x in 0..3 {
                for s in 0..3 {
                    data[((1 + y) * 5 + 1 + x) * 3 + s] =
                        (100.0 + levels[pick(y, x, s)] * 1000.0) as u16;
                }
            }
        }
        let mut r = raw(3, None, data, 5, 4);
        r.active_area = (1, 1, 3, 2);
        r.crop = (1, 0, 2, 2);
        r.black.levels = vec![100.0; 3];
        r.white = [1100.0; 3];
        let image = r.develop().unwrap();
        let expected: Vec<u8> = (0..2)
            .flat_map(|y| (1..3).flat_map(move |x| (0..3).map(move |s| srgb[pick(y, x, s)])))
            .collect();
        assert_that!((image.width, image.height), eq((2, 2)));
        assert_that!(image.pixels, eq(&expected));
    }

    #[gtest]
    fn white_balance_follows_the_filter_colour_of_each_sample() {
        // Neutral (0.5, 1, 0.25) means gains (2, 1, 4): a mosaic of red 0.1, green 0.2 and
        // blue 0.05 of white is a grey of 0.2 once balanced.
        let cfa = [0, 1, 1, 2];
        let (width, height) = (8, 6);
        let data = (0..width * height)
            .map(|i| [100, 200, 50][usize::from(cfa[((i / width) & 1) * 2 + ((i % width) & 1)])])
            .collect();
        let mut r = raw(1, Some(cfa), data, width, height);
        r.neutral = [0.5, 1.0, 0.25];
        let image = r.develop().unwrap();
        let first = image.pixels[0];
        expect_that!(image.pixels, each(eq(&first)));
        expect_that!(first, all!(ge(123), le(125)));
    }

    #[test]
    fn monochrome_samples_develop_to_grey() {
        let image = raw(1, None, vec![0, 500, 1000], 3, 1).develop().unwrap();
        assert_that!(image.pixels, eq(&[0, 0, 0, 188, 188, 188, 255, 255, 255]));
    }

    #[rstest]
    #[case::data_short_of_the_image(|r: &mut Raw| { r.data.pop(); }, false)]
    #[case::area_past_the_right(|r: &mut Raw| r.active_area = (2, 0, 3, 3), false)]
    #[case::area_past_the_bottom(|r: &mut Raw| r.active_area = (0, 1, 4, 3), false)]
    #[case::area_inside(|r: &mut Raw| { r.active_area = (1, 1, 2, 1); r.crop = (0, 0, 2, 1); }, true)]
    #[case::crop_past_the_right(|r: &mut Raw| r.crop = (1, 0, 4, 1), false)]
    #[case::crop_past_the_bottom(|r: &mut Raw| r.crop = (0, 1, 1, 3), false)]
    #[case::crop_inside(|r: &mut Raw| r.crop = (1, 1, 2, 1), true)]
    // Where a usize is 32 bits, these ends wrap round to 1.
    #[case::area_across_past_counting(|r: &mut Raw| r.active_area = (u32::MAX, 0, 2, 3), false)]
    #[case::area_down_past_counting(|r: &mut Raw| r.active_area = (0, u32::MAX, 4, 2), false)]
    #[case::crop_across_past_counting(|r: &mut Raw| r.crop = (u32::MAX, 0, 2, 3), false)]
    #[case::crop_down_past_counting(|r: &mut Raw| r.crop = (0, u32::MAX, 4, 2), false)]
    fn areas_and_crops_must_fit(#[case] change: fn(&mut Raw), #[case] fits: bool) {
        let mut r = raw(1, None, vec![0; 12], 4, 3);
        change(&mut r);
        assert_that!(r.develop().is_ok(), eq(fits));
    }

    #[test]
    fn eight_bit_levels_are_the_nearest_entry_of_the_curve() {
        // A white as long as the table: each sample is an entry's own linear level.
        let samples: Vec<u16> = (0..color::CURVE_SIZE as u16).collect();
        let mut r = raw(1, None, samples, color::CURVE_SIZE, 1);
        r.white = [(color::CURVE_SIZE - 1) as f32; 3];
        let green: Vec<u8> = r
            .develop()
            .unwrap()
            .pixels
            .chunks(3)
            .map(|p| p[1])
            .collect();
        assert!(green == color::SRGB_CURVE[..]);
    }

    #[gtest]
    fn sixteen_bits_tell_apart_what_eight_cannot() {
        // One row of eight at a time and one left over.
        let r = raw(1, None, vec![0, 500, 501, 1000, 0, 0, 0, 0, 501], 9, 1);
        let (coarse, fine) = (r.develop().unwrap(), r.develop16().unwrap());
        expect_that!((fine.width, fine.height), eq((9, 1)));
        expect_that!(coarse.pixels[3], eq(coarse.pixels[6]));
        // Linear 0.5 encodes to 0.735357 of full scale, 0.501 to 0.736022.
        let red: Vec<u16> = fine.pixels.iter().copied().step_by(3).collect();
        expect_that!(red, eq(&[0, 48192, 48235, 65535, 0, 0, 0, 0, 48235]));
    }

    /// White, a grey, then sRGB's red, green and blue: with nine pixels both of `render`'s loops
    /// make some, and with a tone curve (here a straight one) its other matrix does.
    #[rstest]
    #[case::direct(None)]
    #[case::profiled(Some(vec![[0.0, 0.0], [1.0, 1.0]]))]
    fn each_space_holds_the_same_colours(#[case] tone_curve: Option<Vec<[f32; 2]>>) {
        let five = [
            [1000; 3],
            [500; 3],
            [1000, 0, 0],
            [0, 1000, 0],
            [0, 0, 1000],
        ];
        let data = five.iter().cycle().skip(1).take(9).flatten().copied();
        let mut r = raw(3, None, data.collect(), 9, 1);
        r.tone_curve = tone_curve;
        // Worked out apart from this code, with the matrices of CSS Color 4.
        let p3 = [
            [65535, 65535, 65535],
            [48192, 48192, 48192],
            [60128, 13126, 9081],
            [30041, 64569, 19549],
            [0, 0, 62887],
        ];
        let prophoto = [
            [65535, 65535, 65535],
            [32768, 32768, 32768],
            [34686, 6446, 1106],
            [21637, 57243, 7711],
            [9212, 1846, 56718],
        ];
        for (space, want) in [
            (ColorSpace::DisplayP3, p3),
            (ColorSpace::LinearProPhoto, prophoto),
        ] {
            let got = r.develop16_in(space).unwrap();
            assert_that!((got.width, got.height), eq((9, 1)));
            let want = want.iter().cycle().skip(1).take(9).flatten();
            for (at, (g, w)) in got.pixels.iter().zip(want).enumerate() {
                assert!(g.abs_diff(*w) <= 64, "{space:?} sample {at}: {g}, not {w}");
            }
        }
        assert!(r.develop16_in(ColorSpace::Srgb) == r.develop16());
    }

    /// Linear levels of one colour, developed with highlights cut or recovered.
    fn highlight(rgb: [u16; 3], exposure: f32, recover: bool) -> [f32; 3] {
        let mut r = raw(3, None, rgb.to_vec(), 1, 1);
        r.neutral = [0.5, 1.0, 0.8];
        r.exposure = exposure;
        r.recover_highlights = recover;
        let encoded = r.develop16().unwrap().pixels;
        std::array::from_fn(|c| {
            let v = f32::from(encoded[c]) / 65535.0;
            ((v + 0.055) / 1.055).powf(2.4)
        })
    }

    #[gtest]
    fn a_clipped_green_is_made_up_from_red_and_blue() {
        // A grey of 1.2 once balanced, past where green clips.
        let rgb = [600, 1000, 960];
        expect_that!(highlight(rgb, -1.0, false), each(near(0.5, 1e-3)));
        let [r, g, b] = highlight([600, 1000, 800], -1.0, true);
        expect_that!([r, b], elements_are![near(0.6, 1e-3), near(0.5, 1e-3)]);
        expect_that!(g, near(0.55, 1e-3));
    }

    #[gtest]
    fn recovered_highlights_fit_below_white() {
        expect_that!(highlight([1000; 3], 0.0, true), each(near(1.0, 1e-3)));
        // Below the roll-off nothing changes.
        let dark = [200, 500, 300];
        let (cut, kept) = (highlight(dark, 0.0, false), highlight(dark, 0.0, true));
        for (c, k) in cut.into_iter().zip(kept) {
            expect_that!(k, near(c, 1e-4));
        }
        // What was white has room above it.
        let white = highlight([500, 840, 800], 0.0, true);
        expect_that!(white[0], near(exposed(0.5, 2.0), 1e-3));
        expect_that!(white[0], lt(0.95));
    }

    #[rstest]
    #[case::below([0.4, 0.4, 0.2], [0.4, 0.4, 0.2])]
    #[case::one([0.8, 0.5, 0.6], [0.8, 0.7, 0.6])]
    #[case::one_by_half([0.8, 0.445, 0.6], [0.8, 0.5725, 0.6])]
    #[case::one_brighter_already([0.3, 0.5, 0.2], [0.3, 0.5, 0.2])]
    #[case::two([1.0, 0.5, 0.6], [1.0, 0.8, 0.6])]
    #[case::all([1.0, 0.5, 0.75], [1.0, 1.0, 1.0])]
    #[case::all_by_half([1.0, 0.5, 0.6675], [1.0, 0.916_875, 0.854_375])]
    fn clipped_colours_are_rebuilt(#[case] rgb: [f32; 3], #[case] want: [f32; 3]) {
        for (got, want) in rebuilt(rgb, [1.0, 0.5, 0.75]).into_iter().zip(want) {
            assert_that!(got, near(want, 1e-5));
        }
    }

    /// Grey, or balanced without gains, no colour outlasts another.
    #[rstest]
    #[case::grey(1, [0.5, 1.0, 0.8])]
    #[case::no_gains(3, [1.0; 3])]
    fn with_nothing_past_white_recovery_changes_nothing(
        #[case] cpp: usize,
        #[case] neutral: [f32; 3],
    ) {
        let mut r = raw(cpp, None, vec![1000, 900, 910], 3 / cpp, 1);
        r.neutral = neutral;
        let cut = r.develop16().unwrap();
        r.recover_highlights = true;
        assert!(r.develop16().unwrap() == cut);
    }

    #[test]
    fn a_mosaics_highlights_are_recovered_too() {
        let level = |c: u8| [600, 1000, 960][usize::from(c)];
        let filter = [0, 1, 1, 2];
        let data = (0..64)
            .map(|i| level(filter[i / 8 % 2 * 2 + i % 2]))
            .collect();
        let mut r = raw(1, Some(filter), data, 8, 8);
        r.neutral = [0.5, 1.0, 0.8];
        r.exposure = -1.0;
        r.recover_highlights = true;
        // Grey at 0.6, linear, is 0.7976 encoded.
        for v in r.develop16().unwrap().pixels {
            assert!(v.abs_diff(52_272) < 60, "{v}");
        }
    }

    /// A green only P3 holds: sRGB clips it to its own green, P3 keeps the difference.
    #[test]
    fn a_wider_space_keeps_what_srgb_clips() {
        let mut r = raw(3, None, vec![0, 1000, 0], 1, 1);
        // A camera whose primaries are P3's.
        r.xyz_to_cam = color::xyz_to_cam_for(&color::inverse(&color::p3_from_srgb()).unwrap());
        assert_eq!(r.develop16().unwrap().pixels, [0, 65535, 0]);
        let p3 = r.develop16_in(ColorSpace::DisplayP3).unwrap().pixels;
        assert!(p3[0] < 40 && p3[1] > 65500 && p3[2] < 40, "{p3:?}");
    }

    #[rstest]
    #[case::linear(3, None, |_: &mut Raw| ())]
    #[case::bayer(1, Some([0, 1, 1, 2]), |_: &mut Raw| ())]
    #[case::toned(1, Some([0, 1, 1, 2]), |r: &mut Raw| r.tone_curve = Some(DEFAULT_TONE_CURVE.to_vec()))]
    #[case::warped(1, Some([0, 1, 1, 2]), |r: &mut Raw| r.warp = warp(1))]
    fn both_depths_give_the_same_picture(
        #[case] cpp: usize,
        #[case] cfa: Option<[u8; 4]>,
        #[case] change: fn(&mut Raw),
    ) {
        let data = (0..19 * 13 * cpp).map(|i| (i * 37 % 1000) as u16).collect();
        let mut r = raw(cpp, cfa, data, 19, 13);
        r.neutral = [0.5, 1.0, 0.75];
        change(&mut r);
        let (coarse, fine) = (r.develop().unwrap(), r.develop16().unwrap());
        assert_that!((fine.width, fine.height), eq((coarse.width, coarse.height)));
        assert_that!(fine.pixels.len(), eq(coarse.pixels.len()));
        for (c, f) in coarse.pixels.iter().zip(&fine.pixels) {
            // Half an 8-bit level is the rounding; the 8-bit curve's table adds a little.
            assert_that!((f32::from(*c) - f32::from(*f) / 257.0).abs(), lt(0.6));
        }
    }

    #[rstest]
    #[case::one_sample(1)]
    #[case::three_samples(3)]
    fn default_black_is_zero(#[case] cpp: usize) {
        let mut r = raw(cpp, None, vec![500; 12 * cpp], 4, 3);
        let zero = r.develop().unwrap();
        r.black = Black::default();
        assert_that!(r.develop().unwrap(), eq(&zero));
    }

    fn map(divisions: [usize; 3], entries: usize) -> Option<crate::HueSatMap> {
        Some(crate::HueSatMap {
            divisions,
            srgb_value: false,
            entries: vec![[0.0, 1.0, 1.0]; entries],
        })
    }

    fn warp(planes: usize) -> Option<crate::Warp> {
        Some(crate::Warp {
            planes: vec![[1.0, 0.0, 0.0, 0.0, 0.0, 0.0]; planes],
            radial: crate::Radial::Even,
            centre: [0.5; 2],
        })
    }

    #[rstest]
    #[case::no_samples_a_pixel(|r: &mut Raw| r.cpp = 0, "samples per pixel")]
    #[case::two_samples_a_pixel(|r: &mut Raw| r.cpp = 2, "samples per pixel")]
    #[case::four_samples_a_pixel(|r: &mut Raw| r.cpp = 4, "samples per pixel")]
    // Its size times three wraps round to 0.
    #[case::size_past_counting(|r: &mut Raw| (r.width, r.height) = (1 << (usize::BITS - 1), 2), "too few samples")]
    #[case::no_black_rows(|r: &mut Raw| r.black.repeat = (0, 1), "black levels")]
    #[case::no_black_columns(|r: &mut Raw| r.black.repeat = (1, 0), "black levels")]
    #[case::black_levels_short(|r: &mut Raw| { r.black.levels.pop(); }, "black levels")]
    #[case::black_pattern_past_counting(|r: &mut Raw| r.black.repeat = (1 << (usize::BITS - 1), 2), "black levels")]
    #[case::map_without_hues(|r: &mut Raw| r.hue_sat_map = map([0, 2, 1], 2), "colour map")]
    #[case::map_of_one_saturation(|r: &mut Raw| r.hue_sat_map = map([1, 1, 1], 2), "colour map")]
    #[case::map_without_values(|r: &mut Raw| r.hue_sat_map = map([1, 2, 0], 2), "colour map")]
    #[case::map_entries_short(|r: &mut Raw| r.hue_sat_map = map([2, 2, 2], 7), "colour map")]
    #[case::map_past_counting(|r: &mut Raw| r.hue_sat_map = map([1 << (usize::BITS - 1), 2, 1], 2), "colour map")]
    #[case::look_entries_short(|r: &mut Raw| r.look_table = map([2, 2, 2], 7), "colour map")]
    #[case::tone_curve_empty(|r: &mut Raw| r.tone_curve = Some(vec![]), "tone curve")]
    #[case::tone_curve_of_a_point(|r: &mut Raw| r.tone_curve = Some(vec![[0.0; 2]]), "tone curve")]
    #[case::warp_without_planes(|r: &mut Raw| r.warp = warp(0), "lens correction")]
    fn parts_that_disagree_are_refused(#[case] change: fn(&mut Raw), #[case] why: &str) {
        let mut r = raw(3, None, vec![500; 36], 4, 3);
        change(&mut r);
        let error = r.develop().unwrap_err();
        assert_that!(error, eq(&Error::Inconsistent(error.to_string())));
        assert_that!(error.to_string(), contains_substring(why));
    }

    #[rstest]
    #[case::the_smallest_map(|r: &mut Raw| r.hue_sat_map = map([1, 2, 1], 2))]
    #[case::the_smallest_look(|r: &mut Raw| r.look_table = map([1, 2, 1], 2))]
    #[case::the_shortest_tone_curve(|r: &mut Raw| r.tone_curve = Some(vec![[0.0; 2], [1.0; 2]]))]
    #[case::one_warp_plane(|r: &mut Raw| r.warp = warp(1))]
    fn the_least_of_each_part_develops(#[case] change: fn(&mut Raw)) {
        let mut r = raw(3, None, vec![500; 36], 4, 3);
        change(&mut r);
        assert_that!(r.develop(), ok(anything()));
    }

    #[gtest]
    fn gains_lift_every_channel_to_the_least_sensitive_one() {
        expect_that!(balance([2.0, 1.0, 0.5]), eq([1.0, 2.0, 4.0]));
        // A channel with no neutral gets no gain of its own.
        expect_that!(balance([0.0, 0.5, 1.0]), eq([1.0, 2.0, 1.0]));
    }

    /// Linear sRGB to each space, as published: ITU-R BT.2087's for BT.2020, the ACES project's for
    /// its two (adapted by Bradford from D65), and Adobe RGB's and Display P3's from CSS Color 4.
    #[rstest]
    #[case::display_p3(ColorSpace::LinearDisplayP3, [[0.8225, 0.1775, 0.0], [0.0332, 0.9668, 0.0], [0.0171, 0.0724, 0.9105]])]
    #[case::rec_2020(ColorSpace::LinearRec2020, [[0.6274, 0.3293, 0.0433], [0.0691, 0.9195, 0.0114], [0.0164, 0.0880, 0.8956]])]
    #[case::adobe_rgb(ColorSpace::AdobeRgb, [[0.7151, 0.2849, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0412, 0.9588]])]
    #[case::aces_cg(ColorSpace::AcesCg, [[0.6131, 0.3395, 0.0474], [0.0702, 0.9164, 0.0134], [0.0206, 0.1096, 0.8698]])]
    #[case::aces(ColorSpace::Aces2065_1, [[0.4396, 0.3830, 0.1774], [0.0898, 0.8134, 0.0968], [0.0175, 0.1115, 0.8710]])]
    #[gtest]
    fn spaces_have_their_published_matrices(
        #[case] space: ColorSpace,
        #[case] want: [[f32; 3]; 3],
    ) {
        for (row, want) in space.srgb_to().iter().zip(want) {
            for (got, want) in row.iter().zip(want) {
                expect_that!(*got, near(want, 6e-4));
            }
        }
    }

    /// White is white in every space whatever its own white, colours outside one are kept, and
    /// the way back gives what there was.
    #[rstest]
    #[gtest]
    fn whites_are_adapted_and_nothing_is_clipped(
        #[values(
            ColorSpace::LinearSrgb,
            ColorSpace::LinearDisplayP3,
            ColorSpace::LinearRec2020,
            ColorSpace::LinearProPhoto,
            ColorSpace::AdobeRgb,
            ColorSpace::AcesCg,
            ColorSpace::Aces2065_1,
            ColorSpace::Rec2100Pq,
            ColorSpace::Rec2100Hlg
        )]
        space: ColorSpace,
    ) {
        let pixels = vec![
            1.0, 1.0, 1.0, 3.0, 3.0, 3.0, 1.2, -0.3, 0.05, -0.1, 0.8, -0.2,
        ];
        let picture = RgbF32 {
            width: 4,
            height: 1,
            pixels,
            space: ColorSpace::Srgb,
        };
        let there = picture.clone().into_space(space);
        for (got, want) in there.pixels.iter().zip([1.0, 1.0, 1.0, 3.0, 3.0, 3.0]) {
            expect_that!(*got, near(want, 2e-3));
        }
        let back = there.into_space(ColorSpace::Srgb);
        for (got, want) in back.pixels.iter().zip(&picture.pixels) {
            expect_that!(*got, near(*want, 1e-4));
        }
    }

    /// Adobe RGB's power, and each curve undone by its inverse.
    #[gtest]
    fn transfer_curves_go_there_and_back() {
        expect_that!(ColorSpace::AdobeRgb.encode(0.18), near(0.4585, 5e-4));
        for space in [
            ColorSpace::Srgb,
            ColorSpace::AdobeRgb,
            ColorSpace::LinearSrgb,
        ] {
            for v in [0.0f32, 0.002, 0.18, 0.7, 1.0] {
                expect_that!(space.decode(space.encode(v)), near(v, 1e-5));
            }
        }
    }

    #[gtest]
    fn light_becomes_the_nearest_level() {
        let light = RgbF32 {
            width: 2,
            height: 1,
            pixels: vec![0.0, 0.25, 0.5, 1.0, -1.0, 2.0],
            space: ColorSpace::LinearSrgb,
        };
        expect_that!(light.to_rgb8().pixels, eq(&[0, 64, 128, 255, 0, 255]));
        let sixteen = light.to_rgb16().pixels;
        expect_that!(sixteen, eq(&[0, 16384, 32768, 65535, 0, 65535]));
    }

    /// White at 203 cd/m², light above it kept, and a finished picture ending at it.
    #[rstest]
    #[case(ColorSpace::Rec2100Pq, 0.5807, 0.7518)]
    #[case(ColorSpace::Rec2100Hlg, 0.75, 1.0)]
    #[gtest]
    fn hdr_spaces_count_light_above_white(
        #[case] space: ColorSpace,
        #[case] white: f32,
        #[case] bright: f32,
    ) {
        let light = RgbF32 {
            width: 2,
            height: 1,
            pixels: [1.0, 1000.0 / 203.0].map(|v| [v; 3]).concat(),
            space,
        };
        let level = |v: u16| f32::from(v) / 65535.0;
        let got = light.to_rgb16().pixels;
        expect_that!(level(got[0]), near(white, 1e-3));
        expect_that!(level(got[3]), near(bright, 1e-3));
        let mut raw = raw(3, None, vec![65535; 8 * 8 * 3], 8, 8);
        raw.white = [65535.0; 3];
        let got = raw.develop16_in(space).unwrap().pixels;
        expect_that!(level(got[100]), near(white, 2e-3));
    }

    /// The same picture in Adobe RGB, by way of a space that has all its colours.
    #[gtest]
    fn adobe_rgb_is_developed_into() {
        let data = (0..8 * 8 * 3).map(|i| 9000 + i * 37 % 6000).collect();
        let mut raw = raw(3, None, data, 8, 8);
        raw.white = [65535.0; 3];
        let wide = raw.develop16_in(ColorSpace::LinearProPhoto).unwrap();
        let light = RgbF32 {
            width: wide.width,
            height: wide.height,
            pixels: wide
                .pixels
                .iter()
                .map(|&v| f32::from(v) / 65535.0)
                .collect(),
            space: ColorSpace::LinearProPhoto,
        };
        let want = light.into_space(ColorSpace::AdobeRgb).to_rgb16();
        let got = raw.develop16_in(ColorSpace::AdobeRgb).unwrap();
        expect_that!(got.pixels, each(all![gt(1000), lt(60000)]));
        for (got, want) in got.pixels.iter().zip(&want.pixels) {
            expect_that!(got.abs_diff(*want), le(40), "{got} for {want}");
        }
    }

    /// Eight levels at a time are those one at a time, where they are lifted and where not.
    #[test]
    fn eight_levels_are_exposed_as_one_is() {
        for lift in [0.25, 0.9, 1.0, 1.01, 2.0, 30.0] {
            for from in 0..100 {
                let x: [f32; 8] = std::array::from_fn(|l| (from + 30 * l) as f32 / 309.0);
                let want = x.map(|x| exposed(x, lift));
                assert_eq!(exposed8(x.into(), lift).to_array(), want, "{lift} {from}");
            }
        }
    }

    /// Pictures of more than a band of rows and a tile of columns, warped, whose crops start
    /// inside: of a filter that is made whole first, of one that is not, and of colours.
    #[test]
    fn warped_crops_are_what_they_were() {
        use crate::pinned::{chance, gist, pinned};
        let mut lines = Vec::new();
        let (w, h) = (301, 107);
        let noise =
            |n: usize| -> Vec<u16> { (0..n).map(|i| chance(i / 5) as u16 % 1000).collect() };
        let six = *b"\x01\x01\x00\x01\x01\x02\x01\x01\x02\x01\x01\x00\x02\x00\x01\x00\x02\x01\x01\x01\x02\x01\x01\x00\x01\x01\x00\x01\x01\x02\x00\x02\x01\x02\x00\x01";
        let xtrans = crate::Cfa::new(6, 6, &six);
        for (name, cpp) in [("bayer", 1), ("other", 1), ("colours", 3)] {
            for (k, amount) in [0.0, 0.02, 2.5].into_iter().enumerate() {
                for crop in [(0, 0, 301, 107), (7, 5, 280, 90), (150, 60, 131, 40)] {
                    let mut raw = raw(
                        cpp,
                        (name == "bayer").then_some([0, 1, 1, 2]),
                        noise(w * h * cpp),
                        w,
                        h,
                    );
                    if name == "other" {
                        raw.cfa = xtrans;
                    }
                    raw.crop = crop;
                    raw.warp = Some(crate::Warp {
                        planes: vec![[1.0, amount, 0.0, 0.0, 0.01, 0.0]],
                        radial: crate::Radial::Even,
                        centre: [0.45, 0.55],
                    });
                    let made = raw.develop16().unwrap().pixels;
                    let rows = gist(made.iter().map(|&v| v.into()), crop.2 as usize * 3 * 10);
                    lines.push(format!("{name}-{k} {}x{} {rows}", crop.2, crop.3));
                }
            }
        }
        pinned("warped_crops", &lines, |_| 0.5);
    }

    /// A picture drawn together has the samples from inside, whichever column they start at.
    #[gtest]
    fn a_warp_reads_from_any_column() {
        let (w, h) = (40, 40);
        let data = (0..w * h * 3).map(|i| (i / 3 % w * 20) as u16).collect();
        let mut raw = raw(3, None, data, w, h);
        for k in 0..30 {
            let scale = 1.0 - f64::from(k) * 0.01;
            raw.warp = Some(crate::Warp {
                planes: vec![[scale, 0.0, 0.0, 0.0, 0.0, 0.0]],
                radial: crate::Radial::Even,
                centre: [0.5; 2],
            });
            let made = raw.develop16().unwrap().pixels;
            for x in 0..3 {
                let from = 19.5 + (x as f64 - 19.5) * scale;
                let want = color::srgb_encode(from as f32 * 0.02) * 65535.0;
                let got = f32::from(made[(20 * w + x) * 3]);
                expect_that!(got, near(want, 150.0), "{scale} {x}");
            }
        }
    }
}
