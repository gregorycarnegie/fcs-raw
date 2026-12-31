//! What a file says of its photo, beyond [`Shot`](crate::Shot): typed fields, the maker note's,
//! and every tag as it is stored.
//!
//! ```no_run
//! let bytes = std::fs::read("photo.nef")?;
//! let metadata = fcs_raw::metadata::read(&bytes)?;
//! println!("{:?} mm, {:?} frames", metadata.focal_length, metadata.camera.shutter_count);
//! for tag in &metadata.tags {
//!     println!("{} {:#06x} {:?}", tag.directory, tag.id, tag.value);
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! A field is `None` where the file does not say, or says it in a way this crate does not read:
//! never a zero in place of that. The tags are always there to look at.

#[cfg(feature = "metadata")]
mod capabilities;
#[cfg(feature = "metadata")]
mod carry;
#[cfg(feature = "metadata")]
mod chunked;
#[cfg(test)]
#[cfg(feature = "metadata")]
mod containers;
#[cfg(feature = "metadata")]
mod credentials;
#[cfg(feature = "metadata")]
mod editorial;
#[cfg(feature = "metadata")]
pub(crate) mod extended;
#[cfg(feature = "metadata")]
mod history;
#[cfg(feature = "metadata")]
mod iptc;
#[cfg(feature = "metadata")]
mod iptc_places;
#[cfg(feature = "metadata")]
mod jpeg_parts;
mod maker;
#[cfg(feature = "metadata")]
mod photo;
#[cfg(test)]
#[cfg(feature = "metadata")]
mod photo_tests;
#[cfg(all(feature = "metadata", feature = "edit"))]
mod recipe;
#[cfg(feature = "metadata")]
mod regions;
#[cfg(feature = "metadata")]
mod revise;
#[cfg(feature = "metadata")]
mod sidecar;
#[cfg(feature = "metadata")]
mod spans;
mod tags;
#[cfg(test)]
#[cfg(feature = "metadata")]
pub(crate) mod tests;
#[cfg(feature = "metadata")]
mod update;
pub mod xmp;

#[cfg(feature = "metadata")]
pub use {
    capabilities::{Capabilities, MetadataPlace, capabilities},
    carry::Keep,
    credentials::credentials,
    editorial::{Artwork, Conflict, Editorial, Field, FieldValue, Licensor, Origin, Owner, Place},
    history::HistoryEvent,
    iptc::IptcRecord,
    maker::{
        CameraNotes, Correction, Focus, FocusArea, FocusMode, LensId, LensSystem, Level, Style,
        ToneSetting,
    },
    photo::{
        BalanceMode, Direction, Distance, ExposureProgram, Flash, Gps, Metadata, Metering, Moment,
        read, read_from,
    },
    regions::{Region, RegionKind, Regions},
    revise::{CredentialsChange, GpsChange, TimeChange, Update},
    sidecar::Sidecar,
    tags::{Namespace, Tag, Vendor},
    update::{Redact, updated},
    xmp::Xmp,
};

#[cfg(feature = "export")]
pub(crate) use carry::{Rendered, resolution};
pub use tags::Value;
pub(crate) use tags::latin;

use crate::LensProfile;
use crate::inspect::Format;
use tags::{Directory, Role};

/// A number as XMP writes EXIF's: `48/6`, or as it is.
pub(crate) fn ratio(text: &str) -> Option<f64> {
    let (a, b) = text.split_once('/').unwrap_or((text, "1"));
    let (a, b): (f64, f64) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    Some(a / b).filter(|v| v.is_finite())
}

/// The name of a profile made of lens data that version 0.2 could not read. Edits made with that
/// go without: `OpticsParams::lens_data`.
pub(crate) const LENS_DATA_2: &str = "camera's lens data";

/// The corrections a camera's own raw file holds for its lens, as a profile.
pub(crate) fn lens(bytes: &[u8], format: Format) -> Option<LensProfile> {
    if !matches!(format, Format::Tiff | Format::Raf) {
        return None;
    }
    let directories = tags::directories(bytes, format);
    let fields = Fields(&directories);
    let tables = maker::tables(&fields).profile("");
    tables.or_else(|| maker::polynomials(&fields).profile(LENS_DATA_2))
}

/// A file's directories, asked by what they are for.
pub(crate) struct Fields<'a>(pub &'a [Directory<'a>]);

impl<'a> Fields<'a> {
    pub fn all(&self, role: Role) -> impl Iterator<Item = &'a Directory<'a>> {
        self.0.iter().filter(move |d| d.role == role)
    }

    /// The bytes of the first of `role`'s to have `tag`.
    pub fn bytes(&self, role: Role, tag: u16) -> Option<&'a [u8]> {
        self.all(role)
            .find_map(|d| d.tiff.bytes_of(&d.ifd, tag).ok()?)
    }

    /// `tag`'s text, unless it is blank.
    pub fn text(&self, role: Role, tag: u16) -> Option<String> {
        words(self.bytes(role, tag)?)
    }

    pub fn numbers(&self, role: Role, tag: u16) -> Option<Vec<f64>> {
        self.all(role).find_map(|d| d.tiff.get(&d.ifd, tag).ok()?)
    }

    pub fn number(&self, role: Role, tag: u16) -> Option<f64> {
        let first = self.numbers(role, tag)?.first().copied();
        first.filter(|v| v.is_finite())
    }
}

/// `bytes` as text, unless it is blank or a stand-in for that (`----`).
pub(crate) fn words(bytes: &[u8]) -> Option<String> {
    let text = latin(bytes);
    let text = text.trim();
    let some = text.chars().any(char::is_alphanumeric);
    some.then(|| text.to_owned())
}
