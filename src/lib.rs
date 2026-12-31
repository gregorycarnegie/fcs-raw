//! Camera RAW decoding in safe Rust, with its parsers and bit-level code machine-checked:
//! Verus proves the readers that touch untrusted bytes (`tiff::reads`, `bits`, and the
//! `lines` beside each format) and Lean proves the geometry they are given (`geometry`).
//!
//! It reads DNG (`dng`) and the camera makers' own formats (`camera`); `develop` turns
//! either into an sRGB picture.
//!
//! ```no_run
//! let bytes = std::fs::read("photo.dng")?;
//! let raw = fcs_raw::decode(&bytes)?;
//! let image = raw.develop()?; // 8-bit sRGB (`develop16` for 16-bit); rotate by `raw.orientation`
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Decoding and developing are always there. The features `edit`, `export`, `icc`, `jxl` (reading
//! JPEG XL, alone and in DNGs) and `metadata` are on by default, and add the rest.
#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]
// Helpers of a part left out by its feature; CI looks for dead code with every part in.
#![cfg_attr(
    not(all(feature = "edit", feature = "export", feature = "jxl")),
    allow(dead_code)
)]

mod bits;
mod camera;
mod codecs;
mod develop;
mod dng;
#[cfg(feature = "edit")]
pub mod edit;
#[cfg(feature = "export")]
pub mod export;
mod geometry;
#[cfg(feature = "icc")]
mod icc;
mod inspect;
mod jpeg_file;
mod jpeg_segments;
#[cfg(feature = "metadata")]
pub mod metadata;
#[cfg(not(feature = "metadata"))]
mod metadata;
mod orient;
#[cfg(test)]
mod pinned;
mod raster;
mod raw;
mod rendered;
#[cfg(test)]
mod seeds;
mod shot;
mod tiff;
mod xml;

#[cfg(fuzzing)]
#[doc(hidden)]
pub use bits::chains::ONE_PASS;
pub use develop::color::HueSatMap;
pub use develop::demosaic::Cfa;
pub use develop::{ColorSpace, Rgb8, Rgb16, RgbF32};
pub use dng::colour::ColorProfile;
pub use dng::gain_table::GainTableMap;
pub use dng::opcodes::{Late, Radial, Warp};
pub use geometry::Rect;
#[cfg(feature = "icc")]
pub use icc::{IccProfile, IccTransform, Intent};
pub use inspect::{
    Encoding, Format, Inspection, MAX_FILE, Preview, PreviewColor, Source, Warning, inspect,
    inspect_from,
};
pub use raw::{Black, ColorSource, Corrected, LensProfile, MAX_PIXELS, Raw};
pub use shot::Shot;

use camera::canon::{cr3, crw};
use camera::{arri, fuji, headerless, light, minolta, phaseone, sigma};
use codecs::bzip2;

/// Decode a RAW file's full-resolution image, refusing images over [`MAX_PIXELS`].
pub fn decode(bytes: &[u8]) -> Result<Raw> {
    decode_within(bytes, MAX_PIXELS)
}

/// Decode a RAW file's full-resolution image, refusing images over `max_pixels`: a DNG, or
/// a camera maker's own format. A RAW file compressed with bzip2 opens too, and so does a finished
/// picture: a JPEG, a Casio CAM file, a PNG, a TIFF or a JPEG XL ([`Source::Rendered`]).
pub fn decode_within(bytes: &[u8], max_pixels: usize) -> Result<Raw> {
    // Every decoder's `w.saturating_mul(h) > max_pixels` then refuses a product that saturates,
    // and a few samples or bytes per pixel still fit in a usize.
    let max_pixels = max_pixels.min(usize::MAX / 16);
    if bzip2::is_bzip2(bytes) {
        return decode_within(&unzipped(bytes, max_pixels.saturating_mul(4))?, max_pixels);
    }
    let format = Format::of(bytes);
    let raw = decode_image(bytes, format, max_pixels)?;
    Ok(Raw {
        shot: Shot::of(bytes),
        // The camera has corrected its own pictures.
        lens: metadata::lens(bytes, format).filter(|_| raw.source.is_sensor()),
        ..raw
    })
}

/// The image of a file of `format`, without what it says of the shot.
fn decode_image(bytes: &[u8], format: Format, max_pixels: usize) -> Result<Raw> {
    match format {
        Format::Dng => dng::decode_within(bytes, max_pixels),
        Format::Raf => fuji::decode_within(bytes, max_pixels),
        Format::Iiq => phaseone::decode_within(bytes, max_pixels),
        Format::Ari => arri::decode_within(bytes, max_pixels),
        Format::Mrw => minolta::decode_within(bytes, max_pixels),
        Format::Crw => crw::decode_within(bytes, max_pixels),
        Format::X3f => sigma::decode_within(bytes, max_pixels),
        Format::Cr3 => cr3::decode_within(bytes, max_pixels),
        Format::Lri => light::decode_within(bytes, max_pixels),
        // A Raspberry Pi JPEG carries its sensor's samples after the picture.
        Format::Jpeg => headerless::decode_within(bytes, max_pixels)
            .or_else(|_| rendered::jpeg(bytes, max_pixels)),
        Format::Cam => rendered::cam(bytes, max_pixels),
        Format::Png => raster::png(bytes, max_pixels),
        // Two bytes tell a stream alone, and samples may start with them.
        Format::Jxl => raster::jxl(bytes, max_pixels)
            .or_else(|e| headerless::decode_within(bytes, max_pixels).map_err(|_| e)),
        Format::Tiff if raster::is_finished_tiff(bytes) => raster::tiff(bytes, max_pixels),
        Format::Tiff => camera::decode_within(bytes, max_pixels),
        Format::Headerless => headerless::decode_within(bytes, max_pixels),
    }
}

/// The RAW file someone compressed with bzip2; one level only, so streams cannot nest.
fn unzipped(bytes: &[u8], limit: usize) -> Result<Vec<u8>> {
    let inner = bzip2::decompress(bytes, limit)?;
    match bzip2::is_bzip2(&inner) {
        true => Err(Error::Unsupported(
            "bzip2 stream holds another bzip2 stream".into(),
        )),
        false => Ok(inner),
    }
}

/// Why a file could not be decoded or developed, each with a message that says more.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// Not a RAW file, or not of a format this crate knows.
    Unrecognized(String),
    /// A format this crate knows, written in a way it does not read.
    Unsupported(String),
    /// Over the limit given to [`decode_within`], or too large to work on. The size is the
    /// file's own claim, so a damaged file can come back as this too.
    TooLarge(String),
    /// Cut short, corrupt, or against its own format: what a plain message becomes.
    Damaged(String),
    /// A [`Raw`] whose fields disagree, given to [`Raw::develop`], or settings no picture can be
    /// made by.
    Inconsistent(String),
    /// Given up because the caller asked for that: see [`edit::Control`].
    Cancelled(String),
    /// A file could not be read or written.
    Io(String),
    /// A file is not as it was when it was read: another program has changed it.
    Changed(String),
}

impl Error {
    /// Refuses the size of `what`: over `max_pixels`, or else one no such file has.
    pub(crate) fn size(what: &str, w: usize, h: usize, max_pixels: usize) -> Self {
        let message = format!("{what} has unsupported size {w}x{h}");
        if w.saturating_mul(h) > max_pixels {
            Self::TooLarge(message)
        } else {
            Self::Damaged(message)
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Unrecognized(message)
        | Self::Unsupported(message)
        | Self::TooLarge(message)
        | Self::Damaged(message)
        | Self::Inconsistent(message)
        | Self::Cancelled(message)
        | Self::Io(message)
        | Self::Changed(message)) = self;
        f.write_str(message)
    }
}

impl std::error::Error for Error {}

impl From<&str> for Error {
    fn from(message: &str) -> Self {
        Self::Damaged(message.to_owned())
    }
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::Damaged(message)
    }
}

/// The result of decoding.
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use rstest::rstest;

    #[rstest]
    #[case::empty(3, 0, 8, Error::Damaged)]
    #[case::at_the_limit(4, 2, 8, Error::Damaged)]
    #[case::over_it(3, 3, 8, Error::TooLarge)]
    #[case::past_counting(usize::MAX, 2, 8, Error::TooLarge)]
    fn a_refused_size_is_too_large_only_over_the_limit(
        #[case] w: usize,
        #[case] h: usize,
        #[case] max_pixels: usize,
        #[case] kind: fn(String) -> Error,
    ) {
        let want = kind(format!("A RAW has unsupported size {w}x{h}"));
        assert_that!(Error::size("A RAW", w, h, max_pixels), eq(&want));
    }

    #[rstest]
    #[case::nothing(b"", Error::Unrecognized)]
    #[case::text(b"not a photo", Error::Unrecognized)]
    #[case::a_cut_jpeg(b"\xFF\xD8\xFF", Error::Damaged)]
    #[case::a_cut_bzip2(b"BZh9\x31\x41\x59\x26\x53\x59", Error::Damaged)]
    fn other_files_and_damaged_ones_are_told_apart(
        #[case] bytes: &[u8],
        #[case] kind: fn(String) -> Error,
    ) {
        let error = decode(bytes).unwrap_err();
        assert_that!(error, eq(&kind(error.to_string())));
    }
}
