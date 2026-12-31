//! Saves fcs-raw's pictures as AVIF, lossy JPEG XL and WebP, which its own exporters do not write: their
//! encoders have `unsafe` code or C, which fcs-raw is kept free of.
//!
//! Everything else is as [`fcs_raw::export`] has it: the picture is turned upright, its colours are named,
//! and the photo's metadata goes along as far as [`Export::keep`] and [`Export::redact`] say.
//!
//! ```no_run
//! use fcs_raw::edit::{Control, DevelopParams, Editor, View};
//! use fcs_raw::export::{Codec, Export, Picture};
//! use fcs_raw::ColorSpace;
//! use fcs_raw_codecs::Lossy;
//!
//! let bytes = std::fs::read("photo.cr3")?;
//! let editor = Editor::new(fcs_raw::decode(&bytes)?);
//! let view = View::fit(2048).space(ColorSpace::DisplayP3);
//! let image = editor.render_rgb16(&DevelopParams::default(), &view, &Control::default())?;
//! let about = fcs_raw::metadata::read(&bytes)?;
//! // The codec given here is passed over.
//! let export = Export::new(Codec::Png).metadata(&about);
//! let avif = fcs_raw_codecs::encode(
//!     &export,
//!     &Picture::rgb16(&image, view.space),
//!     Lossy::avif(80),
//! )?;
//! std::fs::write("photo.avif", avif)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]
#![cfg_attr(
    not(any(feature = "avif", feature = "jxl", feature = "webp")),
    allow(dead_code)
)]

#[cfg(feature = "avif")]
mod avif;
#[cfg(feature = "jxl")]
mod jxl;
#[cfg(feature = "webp")]
mod webp;

#[cfg(feature = "webp")]
pub use webp::decode_webp;

use fcs_raw::export::{Export, Picture, Samples};
use fcs_raw::{Error, Result};

/// The kind of file to make. A quality is from 1 to 100, near a JPEG's of that number but not the same: a
/// JPEG XL loses more than that under 95, and an AVIF less from 90 on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Lossy {
    /// AVIF, which current browsers open: grey, or red, green and blue in any [`ColorSpace`] or a device's
    /// colours, PQ and HLG too, at most 65,535 pixels to a side.
    ///
    /// [`ColorSpace`]: fcs_raw::ColorSpace
    #[cfg(feature = "avif")]
    Avif {
        /// How much to keep.
        quality: u8,
        /// Bits to a sample: 10, which every program that opens AVIF reads, or 12.
        bits: u8,
        /// From 0, the smallest file, to 10, the soonest made.
        speed: u8,
    },
    /// JPEG XL: grey, or red, green and blue in a [`ColorSpace`](fcs_raw::ColorSpace) that has a
    /// [number](fcs_raw::ColorSpace::cicp), PQ and HLG too. Its colours are always named.
    #[cfg(feature = "jxl")]
    JpegXl {
        /// How much to keep.
        quality: u8,
    },
    /// WebP: 8 bits of red, green and blue, at most 16,383 pixels to a side.
    #[cfg(feature = "webp")]
    WebP {
        /// How much to keep: `None` for all, without any losses. With losses, WebP has colour at half the
        /// resolution always.
        quality: Option<u8>,
    },
}

impl Lossy {
    /// AVIF of 10 bits at a speed of 6.
    #[cfg(feature = "avif")]
    pub fn avif(quality: u8) -> Self {
        Self::Avif {
            quality,
            bits: 10,
            speed: 6,
        }
    }
}

/// The file of `picture` as `export` says, but as `lossy` and not by its own codec. An error is for a
/// picture such a file cannot hold.
pub fn encode(export: &Export, picture: &Picture, lossy: Lossy) -> Result<Vec<u8>> {
    let parts = export.parts(picture)?;
    if matches!(parts.samples(), Samples::Light(_)) {
        return Err(Error::Unsupported(
            "linear light is not written with losses: render in 16 bits".into(),
        ));
    }
    if parts.channels() == 4 {
        return Err(Error::Unsupported(
            "inks are not written with losses: use TIFF".into(),
        ));
    }
    match lossy {
        #[cfg(feature = "avif")]
        Lossy::Avif {
            quality,
            bits,
            speed,
        } => avif::encode(&parts, check(quality)?, bits, speed),
        #[cfg(feature = "jxl")]
        Lossy::JpegXl { quality } => jxl::encode(&parts, check(quality)?),
        #[cfg(feature = "webp")]
        Lossy::WebP { quality } => webp::encode(&parts, quality.map(check).transpose()?),
    }
}

fn check(quality: u8) -> Result<u8> {
    match quality {
        1..=100 => Ok(quality),
        _ => Err(Error::Inconsistent(format!(
            "quality {quality} is not from 1 to 100"
        ))),
    }
}
