//! Finished pictures as files: JPEG, PNG, TIFF and JPEG XL, with their colour profile and as much
//! of the photo's metadata as is asked for.
//!
//! ```no_run
//! use fcs_raw::edit::{Control, DevelopParams, Editor, View};
//! use fcs_raw::export::{Codec, Export, Picture};
//! use fcs_raw::ColorSpace;
//!
//! let bytes = std::fs::read("photo.cr3")?;
//! let editor = Editor::new(fcs_raw::decode(&bytes)?);
//! let view = View::fit(2048).space(ColorSpace::DisplayP3);
//! let image = editor.render_rgb8(&DevelopParams::default(), &view, &Control::default())?;
//! let about = fcs_raw::metadata::read(&bytes)?;
//! let jpeg = Export::new(Codec::Jpeg { quality: 90 })
//!     .metadata(&about)
//!     .encode(&Picture::rgb8(&image, view.space))?;
//! std::fs::write("photo.jpg", jpeg)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! **Depth.** A file has the depth its samples are given in: nothing is widened or narrowed on the
//! way. A JPEG has room for 8 bits only, and is refused 16.
//!
//! **Orientation.** The file says that it is upright, and its pixels are. What an
//! [`Editor`](crate::edit::Editor) renders already is; [`Raw::develop`](crate::Raw::develop) leaves
//! that to do, so give [`Picture::orientation`] what [`Raw::orientation`](crate::Raw::orientation)
//! says. Sizes and thumbnail are the new picture's, never the raw file's.
//!
//! **What is lossless.** All but JPEG: samples come back as they were given.
//!
//! **HDR.** [`ColorSpace::Rec2100Pq`] and [`ColorSpace::Rec2100Hlg`] go into 16-bit PNG, TIFF and
//! JPEG XL. A JPEG holds the picture for other displays and what makes it HDR beside it:
//!
//! ```no_run
//! # use fcs_raw::edit::{Control, DevelopParams, Editor, View};
//! # use fcs_raw::export::{Codec, Export, Picture};
//! # use fcs_raw::ColorSpace;
//! # let editor = Editor::new(fcs_raw::decode(&std::fs::read("photo.cr3")?)?);
//! let (mut params, control) = (DevelopParams::default(), Control::default());
//! let view = View::fit(2048).space(ColorSpace::DisplayP3);
//! let image = editor.render_rgb8(&params, &view, &control)?;
//! // Linear light has no tone curve to brighten it: exposure sets how bright the HDR picture is.
//! params.exposure += 1.5;
//! let light = editor.render_linear(&params, &view.space(ColorSpace::LinearRec2020), &control)?;
//! let jpeg = Export::new(Codec::Jpeg { quality: 90 })
//!     .encode(&Picture::rgb8(&image, ColorSpace::DisplayP3).hdr(&light))?;
//! let pq = light.into_space(ColorSpace::Rec2100Pq).to_rgb16();
//! let png = Export::new(Codec::Png).encode(&Picture::rgb16(&pq, ColorSpace::Rec2100Pq))?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod dng;
mod exr;
mod gain_map;
mod ljpeg;
mod png;

use crate::develop::color::{self, held};
use crate::develop::hdr;
use crate::dng::SAMPLE_FORMAT;
pub use dng::Dng;

use crate::metadata::{
    Keep, Metadata, Redact, Regions, Rendered, Value, Xmp, extended, resolution,
};
use crate::tiff::tags as tag;
use crate::tiff::write::{self, Directory};
use crate::{ColorSpace, Error, IccProfile, Result, Rgb8, Rgb16, RgbF32, orient};
use gain_map::{GainMap, Hdr};
use jpeg_encoder::{ChromaSubsamplingMethod, ColorType, Encoder, SamplingFactor};
use miniz_oxide::deflate::compress_to_vec_zlib;
use rayon::prelude::*;
use std::borrow::Cow;
use zune_jpeg::zune_core::bit_depth::BitDepth;
use zune_jpeg::zune_core::colorspace as zune;
use zune_jpeg::zune_core::options::EncoderOptions;
use zune_jpegxl::JxlSimpleEncoder;

/// The kind of file to make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Codec {
    /// 8 bits, with losses: `quality` from 1 to 100. Under 90, colour is kept at half the
    /// resolution. Grey, or red, green and blue, at most 65,535 pixels to a side.
    Jpeg {
        /// How much to keep.
        quality: u8,
    },
    /// 8 or 16 bits of grey, or of red, green and blue.
    Png,
    /// 8 or 16 bits of grey, of red, green and blue, or of four inks, or 32-bit floats of
    /// [linear light](Picture::linear), up to 4 GiB.
    Tiff {
        /// Whether to deflate it, without losses. Every current program reads that.
        compress: bool,
    },
    /// 8 or 16 bits of red, green and blue, without losses, in a [`ColorSpace`]: it names its
    /// colours in its own way, which has no room for a device's profile.
    JpegXl,
    /// OpenEXR, for programs that compose pictures: [linear light](Picture::linear) in floats, without losses
    /// but for the rounding of `half`. It says what its primaries are, and nothing of the photo's
    /// metadata, which it has no agreed place for.
    OpenExr {
        /// Whether to round to floats of 16 bits, which most such programs work with: 11 bits of each number,
        /// up to 65,504. They are 32 bits long otherwise.
        half: bool,
    },
}

/// How finely a JPEG keeps colour, which the eye sees less finely than light. An edge between two strong
/// colours, such as red text, shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Chroma {
    /// For every pixel (4:4:4).
    Full,
    /// For every two beside each other (4:2:2).
    HalfWidth,
    /// For every four in a square (4:2:0).
    Half,
}

/// A picture's samples, row by row, those of a pixel together.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum Samples<'a> {
    /// 8 bits each.
    Eight(&'a [u8]),
    /// 16 bits each.
    Sixteen(&'a [u16]),
    /// Linear light in 32-bit floats: 1 is white, and more is brighter.
    Light(&'a [f32]),
}

/// A picture to be saved, and what its samples mean.
#[derive(Clone, Debug)]
pub struct Picture<'a> {
    width: usize,
    height: usize,
    samples: Samples<'a>,
    orientation: u16,
    space: Option<ColorSpace>,
    profile: IccProfile,
    hdr: Option<&'a RgbF32>,
}

impl<'a> Picture<'a> {
    fn of(size: (usize, usize), samples: Samples<'a>, space: ColorSpace) -> Self {
        Self {
            width: size.0,
            height: size.1,
            samples,
            orientation: 1,
            space: Some(space),
            profile: IccProfile::of(space),
            hdr: None,
        }
    }

    /// `image`, whose samples are of `space`: the one it was rendered in.
    pub fn rgb8(image: &'a Rgb8, space: ColorSpace) -> Self {
        let samples = Samples::Eight(&image.pixels);
        Self::of((image.width, image.height), samples, space)
    }

    /// [`Picture::rgb8`] in 16 bits.
    pub fn rgb16(image: &'a Rgb16, space: ColorSpace) -> Self {
        let samples = Samples::Sixteen(&image.pixels);
        Self::of((image.width, image.height), samples, space)
    }

    /// `image` as the light it is, brighter than white and out of its space too, for a TIFF of floats or
    /// [`Codec::OpenExr`]. [`Editor::render_linear`](crate::edit::Editor::render_linear) gives the
    /// scene's, before any tone curve.
    pub fn linear(image: &'a RgbF32) -> Self {
        let samples = Samples::Light(&image.pixels);
        Self {
            profile: IccProfile::linear(image.space),
            ..Self::of((image.width, image.height), samples, image.space)
        }
    }

    /// Samples of the device `profile` is of, as [`IccTransform`](crate::IccTransform) makes them.
    pub fn device(width: usize, height: usize, samples: Samples<'a>, profile: &IccProfile) -> Self {
        Self {
            width,
            height,
            samples,
            orientation: 1,
            space: None,
            profile: profile.clone(),
            hdr: None,
        }
    }

    /// Has a JPEG look like `hdr` on a display that can: light where 1 is this picture's white and
    /// more is brighter, of the same photo at the same size. It is kept as a gain map (ISO 21496-1
    /// and Ultra HDR) that programs without HDR pass over. Only [`Codec::Jpeg`] holds one.
    pub fn hdr(mut self, hdr: &'a RgbF32) -> Self {
        self.hdr = Some(hdr);
        self
    }

    /// Turns the picture upright as it is saved, by an EXIF `orientation`.
    pub fn orientation(mut self, orientation: u16) -> Self {
        self.orientation = orientation;
        self
    }
}

/// How to save a picture.
#[derive(Clone, Debug)]
pub struct Export<'a> {
    codec: Codec,
    metadata: Option<&'a Metadata>,
    keep: Keep,
    redact: Redact,
    profile: bool,
    regions: Option<&'a Regions>,
    chroma: Option<Chroma>,
    progressive: bool,
}

impl<'a> Export<'a> {
    /// As `codec`, with the picture's profile and nothing of the photo's metadata.
    pub fn new(codec: Codec) -> Self {
        Self {
            codec,
            metadata: None,
            keep: Keep::All,
            redact: Redact::default(),
            profile: true,
            regions: None,
            chroma: None,
            progressive: false,
        }
    }

    /// How finely a JPEG keeps colour. Unless this is called, that goes by its quality: [`Chroma::Full`]
    /// from 90 on, and else [`Chroma::Half`]. Other codecs keep all of it.
    pub fn chroma(mut self, chroma: Chroma) -> Self {
        self.chroma = Some(chroma);
        self
    }

    /// Whether a JPEG's picture is stored coarse first and then finer, for a web page to show at once.
    /// It loses no more, and takes longer to write and to open. Other codecs pass this over.
    pub fn progressive(mut self, progressive: bool) -> Self {
        self.progressive = progressive;
        self
    }

    /// With `regions`, such as faces and their names, placed on the picture as it will be saved:
    /// upright, and cropped as it is. [`Editor::regions`](crate::edit::Editor::regions) moves a
    /// photo's own there. The photo's own are never taken along by themselves, as a crop may have
    /// moved them; and none are written with [`Keep`] at less than all or anything to
    /// [redact](Export::redact), as they say who is in the picture.
    pub fn regions(mut self, regions: &'a Regions) -> Self {
        self.regions = Some(regions);
        self
    }

    /// With what `metadata` says of the photo as EXIF and XMP, but for what [`Export::keep`] and
    /// [`Export::redact`] leave out. A sidecar's fields come with it, once
    /// [added](Metadata::add_sidecar). A legacy IPTC record's do too, as XMP.
    pub fn metadata(mut self, metadata: &'a Metadata) -> Self {
        self.metadata = Some(metadata);
        self
    }

    /// How much of the metadata to take along: all, unless this is called.
    pub fn keep(mut self, keep: Keep) -> Self {
        self.keep = keep;
        self
    }

    /// What to leave out of what is kept: nothing, unless this is called.
    pub fn redact(mut self, redact: Redact) -> Self {
        self.redact = redact;
        self
    }

    /// Whether to embed the ICC profile, as is done unless this is called. Without it a picture
    /// is taken for sRGB. A JPEG XL file always names its colours.
    pub fn profile(mut self, embed: bool) -> Self {
        self.profile = embed;
        self
    }

    /// What a file of `picture` has in it, for an encoder this crate has none of, such as those of
    /// `fcs-raw-codecs`. The [`Codec`] is passed over.
    pub fn parts<'p>(&self, picture: &'p Picture) -> Result<Parts<'p>> {
        if picture.hdr.is_some() {
            return Err(Error::Unsupported("only JPEG holds a gain map".into()));
        }
        let (picture, about) = self.prepared(picture)?;
        Ok(Parts {
            exif: about.exif()?,
            xmp: about.xmp,
            icc: about.icc,
            chroma: self.chroma,
            brightness: png::brightness(&picture),
            picture,
        })
    }

    /// `picture` upright, and what goes beside it.
    fn prepared<'p>(&self, picture: &'p Picture) -> Result<(Upright<'p>, About<'p>)> {
        let channels = picture.profile.channels();
        let turned = turned(picture, channels)?;
        let (width, height) = (turned.width, turned.height);
        if turned.bits() == 8 && picture.space.is_some_and(ColorSpace::is_hdr) {
            return Err(Error::Unsupported(
                "8 bits are too few for PQ or HLG: render in 16".into(),
            ));
        }
        let light = matches!(picture.samples, Samples::Light(_));
        let srgb = picture.space == Some(ColorSpace::Srgb) && !light;
        let nothing = Metadata::default();
        let about = self.metadata.or(self.regions.map(|_| &nothing));
        let (tags, xmp) = match about {
            Some(m) => {
                let new = Rendered {
                    size: (width, height),
                    srgb,
                    raw: false,
                    regions: self.regions,
                };
                m.carried(self.keep, self.redact, new)?
            }
            None => (Directory::default(), None),
        };
        let about = About {
            tags,
            xmp,
            icc: self.profile.then(|| picture.profile.bytes()),
        };
        Ok((turned, about))
    }

    /// The file. An error is for a picture `codec` cannot hold, or one whose samples do not fill
    /// its size.
    pub fn encode(&self, picture: &Picture) -> Result<Vec<u8>> {
        let (turned, about) = self.prepared(picture)?;
        let hdr = match (picture.hdr, self.codec) {
            (None, _) => None,
            (Some(hdr), Codec::Jpeg { .. }) => {
                let size = (hdr.width, hdr.height);
                let (width, height, pixels) = turn(size, picture.orientation, 3, &hdr.pixels)?;
                Some(Hdr {
                    width,
                    height,
                    pixels,
                    space: hdr.space,
                })
            }
            _ => return Err(Error::Unsupported("only JPEG holds a gain map".into())),
        };
        match self.codec {
            Codec::Jpeg { quality } => {
                let least = if quality < 90 {
                    Chroma::Half
                } else {
                    Chroma::Full
                };
                let kind = (quality, self.chroma.unwrap_or(least), self.progressive);
                jpeg(&turned, about, kind, hdr)
            }
            Codec::Png => png::encode(&turned, about),
            Codec::Tiff { compress } => tiff(&turned, about, compress),
            Codec::JpegXl => jpeg_xl(&turned, about),
            Codec::OpenExr { half } => exr::encode(&turned, half),
        }
    }
}

/// What goes in a file of a picture: see [`Export::parts`].
pub struct Parts<'a> {
    picture: Upright<'a>,
    exif: Option<Vec<u8>>,
    xmp: Option<String>,
    icc: Option<&'a [u8]>,
    chroma: Option<Chroma>,
    brightness: Option<(f64, f64)>,
}

impl Parts<'_> {
    /// Width and height in pixels, upright.
    pub fn size(&self) -> (usize, usize) {
        (self.picture.width, self.picture.height)
    }

    /// Samples to a pixel: 1 of grey, 3 of red, green and blue, 4 of inks.
    pub fn channels(&self) -> usize {
        self.picture.channels
    }

    /// All of them, upright, as many as the size says.
    pub fn samples(&self) -> Samples<'_> {
        match &self.picture.data {
            Data::Eight(all) => Samples::Eight(all),
            Data::Sixteen(all) => Samples::Sixteen(all),
            Data::Light(all) => Samples::Light(all),
        }
    }

    /// The space they are of; `None` for a device's, which only the profile tells.
    pub fn space(&self) -> Option<ColorSpace> {
        self.picture.space
    }

    /// The ICC profile, unless it is to be left out.
    pub fn icc(&self) -> Option<&[u8]> {
        self.icc
    }

    /// What of the photo's metadata is kept, as EXIF: a TIFF without a picture.
    pub fn exif(&self) -> Option<&[u8]> {
        self.exif.as_deref()
    }

    /// The same as an XMP packet.
    pub fn xmp(&self) -> Option<&str> {
        self.xmp.as_deref()
    }

    /// [`Export::chroma`], if it was called.
    pub fn chroma(&self) -> Option<Chroma> {
        self.chroma
    }

    /// The brightest pixel of a PQ picture and the mean of all, in cd/m²: CTA-861.3's MaxCLL and MaxFALL.
    pub fn brightness(&self) -> Option<(f64, f64)> {
        self.brightness
    }
}

/// An upright picture, its samples as many as it says.
struct Upright<'a> {
    width: usize,
    height: usize,
    channels: usize,
    data: Data<'a>,
    space: Option<ColorSpace>,
}

enum Data<'a> {
    Eight(Cow<'a, [u8]>),
    Sixteen(Cow<'a, [u16]>),
    Light(Cow<'a, [f32]>),
}

/// What goes in a file beside its samples.
struct About<'a> {
    /// EXIF, empty for none.
    tags: Directory<'static>,
    xmp: Option<String>,
    icc: Option<&'a [u8]>,
}

impl About<'_> {
    fn exif(&self) -> Result<Option<Vec<u8>>> {
        let some = !self.tags.0.is_empty();
        some.then(|| write::file(std::slice::from_ref(&self.tags)))
            .transpose()
    }
}

impl Upright<'_> {
    fn bits(&self) -> u8 {
        match self.data {
            Data::Eight(_) => 8,
            Data::Sixteen(_) => 16,
            Data::Light(_) => 32,
        }
    }

    /// Row `y` as bytes, those of a sample in the order `order` puts them.
    fn row(&self, y: usize, order: fn(u16) -> [u8; 2]) -> Cow<'_, [u8]> {
        let run = self.width * self.channels;
        let at = y * run..(y + 1) * run;
        match &self.data {
            Data::Eight(all) => Cow::Borrowed(&all[at]),
            Data::Sixteen(all) => all[at].iter().flat_map(|&v| order(v)).collect(),
            Data::Light(all) => all[at].iter().flat_map(|v| v.to_le_bytes()).collect(),
        }
    }

    /// The rows in runs of about a megabyte, to be worked on side by side.
    fn runs(&self) -> Vec<std::ops::Range<usize>> {
        let row = self.width * self.channels * usize::from(self.bits() / 8);
        let rows = ((1 << 20) / row).clamp(1, self.height);
        let starts = (0..self.height).step_by(rows);
        starts.map(|y| y..(y + rows).min(self.height)).collect()
    }
}

/// Samples of a picture of `w` by `h`, upright, and its size then.
fn turn<T: Copy + Default>(
    (w, h): (usize, usize),
    orientation: u16,
    channels: usize,
    all: &[T],
) -> Result<(usize, usize, Cow<'_, [T]>)> {
    let expected = w.checked_mul(h).and_then(|n| n.checked_mul(channels));
    if expected != Some(all.len()) || all.is_empty() {
        return Err(Error::Inconsistent(format!(
            "{} samples do not fill {w}x{h} pixels of {channels}",
            all.len()
        )));
    }
    if !(2..=8).contains(&orientation) {
        return Ok((w, h, Cow::Borrowed(all)));
    }
    let (w, h, all) = orient::upright(w, h, channels, all.to_vec(), orientation);
    Ok((w, h, Cow::Owned(all)))
}

fn turned<'a>(picture: &Picture<'a>, channels: usize) -> Result<Upright<'a>> {
    let (size, orientation) = ((picture.width, picture.height), picture.orientation);
    let (width, height, data) = match picture.samples {
        Samples::Eight(all) => {
            let (w, h, all) = turn(size, orientation, channels, all)?;
            (w, h, Data::Eight(all))
        }
        Samples::Sixteen(all) => {
            let (w, h, all) = turn(size, orientation, channels, all)?;
            (w, h, Data::Sixteen(all))
        }
        Samples::Light(all) => {
            let (w, h, all) = turn(size, orientation, channels, all)?;
            if !all.iter().all(|v| v.is_finite()) {
                return Err(Error::Inconsistent("light is not a number".into()));
            }
            (w, h, Data::Light(all))
        }
    };
    Ok(Upright {
        width,
        height,
        channels,
        data,
        space: picture.space,
    })
}

/// The longest side of an EXIF thumbnail, as DCF has it.
const THUMBNAIL: usize = 160;

/// The picture in sRGB, `most` pixels to its longer side, as a JPEG of its width and height;
/// `None` for a device's colours.
fn small(picture: &Upright, most: usize, quality: u8) -> Option<(Vec<u8>, usize, usize)> {
    let space = picture.space?;
    // A caller's crop can be empty.
    if picture.width == 0 || picture.height == 0 {
        return None;
    }
    let longest = picture.width.max(picture.height);
    let size = |side: usize| (side * most.min(longest) / longest).max(1);
    let (w, h) = (size(picture.width), size(picture.height));
    let back = color::inverse(&space.srgb_to())?;
    let mut out = vec![0; w * h * 3];
    out.par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, out) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                // The mean of the light in its place, of no more than 8 x 8 samples spread over it.
                let mut sum = [0.0; 3];
                let picks = |i: usize, small: usize, large: usize| {
                    let (from, to) = (i * large / small, (i + 1) * large / small);
                    (from..to).step_by(((to - from) / 8).max(1))
                };
                let mut count = 0.0;
                for sy in picks(y, h, picture.height) {
                    for sx in picks(x, w, picture.width) {
                        let at = (sy * picture.width + sx) * 3;
                        let of = |c: usize| match &picture.data {
                            Data::Eight(all) => f32::from(all[at + c]) / 255.0,
                            Data::Sixteen(all) => f32::from(all[at + c]) / 65535.0,
                            Data::Light(all) => all[at + c],
                        };
                        let light = match &picture.data {
                            Data::Light(_) => [0, 1, 2].map(of),
                            _ => space.decode_rgb([0, 1, 2].map(of)),
                        };
                        (0..3).for_each(|c| sum[c] += light[c]);
                        count += 1.0;
                    }
                }
                let light = color::apply(&back, sum.map(|v| v / count));
                let level = |v: f32| (color::srgb_encode(held(v, 0.0, 1.0)) * 255.0 + 0.5) as u8;
                *out = light.map(level);
            }
        });
    let mut jpeg = Vec::new();
    let encoder = Encoder::new(&mut jpeg, quality);
    let done = encoder.encode(&out, w as u16, h as u16, ColorType::Rgb);
    done.ok().map(|()| (jpeg, w, h))
}

/// `picture` as a JPEG of a quality, with its colour so fine, and coarse first or not.
fn jpeg(
    picture: &Upright,
    about: About,
    (quality, chroma, progressive): (u8, Chroma, bool),
    hdr: Option<Hdr>,
) -> Result<Vec<u8>> {
    let refused = |what: &str| Error::Unsupported(format!("JPEG {what}"));
    let Data::Eight(samples) = &picture.data else {
        return Err(refused("holds 8-bit samples only: render in 8 bits"));
    };
    let kind = match picture.channels {
        1 => ColorType::Luma,
        3 => ColorType::Rgb,
        _ => return Err(refused("of inks is not written: use TIFF")),
    };
    if !(1..=100).contains(&quality) {
        return Err(Error::Inconsistent(
            "JPEG quality is not from 1 to 100".into(),
        ));
    }
    let size = |v: usize| u16::try_from(v).map_err(|_| refused("has at most 65535 pixels a side"));
    let (width, height) = (size(picture.width)?, size(picture.height)?);
    let failed = |e: jpeg_encoder::EncodingError| Error::Unsupported(format!("JPEG: {e}"));
    let map = hdr.map(|hdr| GainMap::new(picture, &hdr, quality));
    let map = map.transpose()?;
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, quality);
    encoder.set_chroma_subsampling_method(ChromaSubsamplingMethod::Average);
    encoder.set_sampling_factor(match chroma {
        Chroma::Full => SamplingFactor::F_1_1,
        Chroma::HalfWidth => SamplingFactor::F_2_1,
        Chroma::Half => SamplingFactor::F_2_2,
    });
    encoder.set_progressive(progressive);
    // EXIF comes first of all, where readers look for it.
    if !about.tags.0.is_empty() {
        let small = small(picture, THUMBNAIL, 80);
        let mut chain = vec![about.tags];
        if let Some((small, ..)) = &small {
            let mut second = Directory::default();
            second.short(tag::COMPRESSION, &[6]);
            resolution(&mut second);
            second.data(0x0201, 0x0202, vec![small.as_slice()])?;
            chain.push(second);
        }
        encoder
            .add_exif_metadata(&write::file(&chain)?)
            .map_err(failed)?;
    }
    if about.xmp.is_some() || map.is_some() {
        let xmp = about.xmp.map(|xmp| Xmp::parse(xmp.as_bytes()));
        let xmp = xmp.transpose()?.unwrap_or_default();
        let added = map.as_ref().map(GainMap::in_xmp).unwrap_or_default();
        for body in extended::segments(xmp, &added)? {
            encoder.add_app_segment(1, body).map_err(failed)?;
        }
    }
    if map.is_some() {
        for body in GainMap::segments()? {
            encoder.add_app_segment(2, body).map_err(failed)?;
        }
    }
    if let Some(icc) = about.icc {
        encoder.add_icc_profile(icc).map_err(failed)?;
    }
    encoder
        .encode(samples, width, height, kind)
        .map_err(failed)?;
    if let Some(map) = map {
        map.follow(&mut out)?;
    }
    Ok(out)
}

fn tiff(picture: &Upright, about: About, compress: bool) -> Result<Vec<u8>> {
    let (channels, bits) = (picture.channels, picture.bits());
    let runs = picture.runs();
    let strips: Vec<Vec<u8>> = runs
        .par_iter()
        .map(|rows| {
            let mut strip = Vec::new();
            for y in rows.clone() {
                let row = picture.row(y, u16::to_le_bytes);
                if !compress {
                    strip.extend_from_slice(&row);
                } else if let Data::Light(all) = &picture.data {
                    let run = picture.width * channels;
                    strip.extend(dng::planes(&all[y * run..][..run], run, channels));
                } else if bits == 8 {
                    // Each sample less the one before it of its colour (TIFF's predictor 2).
                    let last = |i: usize| i.checked_sub(channels).map_or(0, |i| row[i]);
                    strip.extend((0..row.len()).map(|i| row[i].wrapping_sub(last(i))));
                } else {
                    let row = row.as_chunks::<2>().0;
                    let at = |i: usize| u16::from_le_bytes(row[i]);
                    let last = |i: usize| i.checked_sub(channels).map_or(0, at);
                    let less =
                        (0..row.len()).flat_map(|i| at(i).wrapping_sub(last(i)).to_le_bytes());
                    strip.extend(less);
                }
            }
            match compress {
                true => compress_to_vec_zlib(&strip, 6),
                false => strip,
            }
        })
        .collect();
    let mut main = about.tags;
    // TIFF asks for one, also where no metadata is kept.
    resolution(&mut main);
    main.long(tag::IMAGE_WIDTH, &[picture.width])?;
    main.long(tag::IMAGE_LENGTH, &[picture.height])?;
    main.short(tag::BITS_PER_SAMPLE, &vec![bits.into(); channels]);
    main.short(tag::COMPRESSION, &[if compress { 8 } else { 1 }]);
    let photometric = match channels {
        1 => 1,
        3 => 2,
        _ => 5,
    };
    main.short(tag::PHOTOMETRIC, &[photometric]);
    main.short(tag::ORIENTATION, &[1]);
    main.short(tag::SAMPLES_PER_PIXEL, &[channels as u16]);
    main.long(0x0116, &[runs[0].len()])?;
    main.short(0x011C, &[1]);
    if compress {
        main.short(0x013D, &[if bits == 32 { 3 } else { 2 }]);
    }
    if bits == 32 {
        main.short(SAMPLE_FORMAT, &vec![3; channels]);
    }
    if let Some(xmp) = about.xmp {
        main.set(0x02BC, Value::Byte(xmp.into_bytes()));
    }
    if let Some(icc) = about.icc {
        main.set(0x8773, Value::Undefined(icc.to_vec()));
    }
    let strips = strips.iter().map(Vec::as_slice).collect();
    main.data(tag::STRIP_OFFSETS, tag::STRIP_BYTE_COUNTS, strips)?;
    write::file(&[main])
}

fn jpeg_xl(picture: &Upright, about: About) -> Result<Vec<u8>> {
    let Some(space) = picture.space else {
        return Err(Error::Unsupported(
            "JPEG XL is not written in a device's colours: use TIFF or PNG".into(),
        ));
    };
    let (depth, bytes) = match &picture.data {
        Data::Eight(all) => (BitDepth::Eight, Cow::Borrowed(&all[..])),
        Data::Sixteen(all) => {
            let bytes = all.par_iter().flat_map_iter(|v| v.to_ne_bytes());
            (BitDepth::Sixteen, Cow::Owned(bytes.collect()))
        }
        Data::Light(_) => {
            return Err(Error::Unsupported(
                "JPEG XL is not written in floats: render in 16 bits".into(),
            ));
        }
    };
    let threads = rayon::current_num_threads().min(255) as u8;
    let mut options =
        EncoderOptions::new(picture.width, picture.height, zune::ColorSpace::RGB, depth)
            .set_num_threads(threads);
    // How bright the highest number is.
    match space {
        ColorSpace::Rec2100Pq => options = options.set_intensity_target(hdr::PQ_PEAK),
        ColorSpace::Rec2100Hlg => options = options.set_intensity_target(hdr::HLG_PEAK),
        _ => {}
    }
    let point = |[x, y]: [f32; 2]| zune::SingleColorPrimary {
        x: x.into(),
        y: y.into(),
        z: 0.0,
    };
    let [red, green, blue] = space.primaries().map(point);
    let mut encoder = JxlSimpleEncoder::new(&bytes, options);
    encoder.set_color_primaries(zune::ColorPrimaries {
        red,
        green,
        blue,
        white_point: point(space.white()),
    });
    encoder.set_color_characteristics(match space {
        // 2.2 for Adobe's 563/256: at most a thirtieth of an 8-bit step apart.
        ColorSpace::AdobeRgb => zune::ColorCharacteristics::Gamma2p2,
        ColorSpace::Rec2100Pq => zune::ColorCharacteristics::PQ,
        ColorSpace::Rec2100Hlg => zune::ColorCharacteristics::HLG,
        _ if space.is_linear() => zune::ColorCharacteristics::Linear,
        _ => zune::ColorCharacteristics::sRGB,
    });
    let mut stream = Vec::new();
    encoder
        .encode(&mut stream)
        .map_err(|e| Error::Unsupported(format!("JPEG XL: {e:?}")))?;

    let mut out = Vec::with_capacity(stream.len() + 1024);
    let mut add = |name: &[u8; 4], parts: &[&[u8]]| {
        let len = 16 + parts.iter().map(|p| p.len()).sum::<usize>();
        // The long form of a box's length, which has room for any.
        out.extend(1u32.to_be_bytes());
        out.extend(name);
        out.extend((len as u64).to_be_bytes());
        parts.iter().for_each(|p| out.extend_from_slice(p));
    };
    if picture.bits() == 16 {
        // Level 10: a decoder needs more than 16 bits to undo this coding of 16-bit samples.
        add(b"jxll", &[&[10]]);
    }
    if let Some(exif) = about.exif()? {
        add(b"Exif", &[&[0; 4], &exif]);
    }
    if let Some(xmp) = &about.xmp {
        add(b"xml ", &[xmp.as_bytes()]);
    }
    add(b"jxlc", &[&stream]);
    let head = b"\0\0\0\x0CJXL \r\n\x87\n\0\0\0\x14ftypjxl \0\0\0\0jxl ";
    Ok([&head[..], &out].concat())
}

#[cfg(test)]
mod tests;
