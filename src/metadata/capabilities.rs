//! What can be done with a file, for a program to offer no more than that.

use super::{Redact, Xmp, updated};
use crate::inspect::{Format, Source, Warning, inspect};
use crate::{Error, Result, metadata};

/// What this crate can do with a file: [`capabilities`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Capabilities {
    /// What an edit starts from; `None` where nothing is found to start from. Of a
    /// [`Source::Rendered`] or a [`Source::EmbeddedJpeg`], such as a Nikon High Efficiency
    /// file's, that is a finished picture: its white balance, highlights and noise are the
    /// camera's work, and an edit can only go on from there. [`Source::is_sensor`] tells.
    pub source: Option<Source>,
    /// Whether [`decode`](crate::decode) is to be tried. That can still find the picture damaged:
    /// then it fails, or gives what is there with [`Raw::partial`](crate::Raw::partial).
    pub opens: bool,
    /// Whether its samples can be saved as a DNG: those of a sensor, not a finished picture.
    pub dng: bool,
    /// Where changes to its metadata go, and edits with them.
    pub metadata: MetadataPlace,
}

/// Where what is newly said of a photo can be written.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MetadataPlace {
    /// In a changed copy of the file: [`updated`]. One with something to redact can still be
    /// refused, where it cannot be told that nothing is left.
    Copy,
    /// In a copy too, once it is said what becomes of the file's Content Credentials:
    /// [`CredentialsChange`](super::CredentialsChange).
    SignedCopy,
    /// In a [`Sidecar`](super::Sidecar) only, and why, for people to read.
    Sidecar(String),
}

/// What can be done with the file `bytes`, found without decoding its picture. An error is for one
/// that is not a photo's at all.
pub fn capabilities(bytes: &[u8]) -> Result<Capabilities> {
    let found = inspect(bytes)?;
    let refused = |w: &Warning| matches!(w, Warning::Unsupported(_));
    let opens = found.source.is_some() && !found.warnings.iter().any(refused);
    let signed = !found.bzip2 && metadata::credentials(bytes).is_some();
    let metadata = match signed && super::update::is_changeable(bytes, Format::of(bytes)) {
        true => MetadataPlace::SignedCopy,
        // Trying is what tells.
        false => match updated(bytes, |_: &mut Xmp| Ok(()), Redact::default()) {
            Ok(_) => MetadataPlace::Copy,
            Err(Error::Unsupported(why) | Error::Damaged(why)) => MetadataPlace::Sidecar(why),
            Err(e) => MetadataPlace::Sidecar(e.to_string()),
        },
    };
    Ok(Capabilities {
        source: found.source,
        opens,
        dng: opens && found.source.is_some_and(Source::is_sensor),
        metadata,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::tests::high_efficiency_file;
    use crate::codecs::jpeg_strips::tests::jpeg;
    use googletest::prelude::*;

    /// What is said can be done can be, of every format, and what cannot cannot.
    #[gtest]
    fn what_is_said_of_each_format_is_so() {
        for (name, bytes) in crate::seeds::all_seeds() {
            let can = capabilities(&bytes).unwrap();
            let raw = crate::decode(&bytes);
            expect_that!(can.opens, eq(raw.is_ok()), "{name}");
            let Ok(raw) = raw else { continue };
            expect_that!(can.source, some(eq(raw.source)), "{name}");
            expect_that!(can.dng, eq(raw.source.is_sensor()), "{name}");
            let copy = updated(&bytes, |_| Ok(()), Redact::default());
            let is = matches!(can.metadata, MetadataPlace::Copy);
            expect_that!(is, eq(copy.is_ok()), "{name}");
        }
    }

    /// The JPEG that a High Efficiency NEF opens as is nowhere taken for the sensor's samples.
    #[gtest]
    fn a_high_efficiency_preview_is_no_sensors() {
        let file = high_efficiency_file(&jpeg(64, 32, true, 0, 1));
        let can = capabilities(&file).unwrap();
        expect_that!(can.source, some(eq(Source::EmbeddedJpeg)));
        expect_false!(can.source.unwrap().is_sensor());
        expect_true!(can.opens);
        expect_false!(can.dng);
        expect_that!(can.metadata, matches_pattern!(MetadataPlace::Sidecar(_)));
        let raw = crate::decode(&file).unwrap();
        expect_that!(raw.source, eq(Source::EmbeddedJpeg));
        // It has no filter to undo and no camera's colours, and is white where the camera had it.
        expect_that!((raw.cfa.is_none(), raw.xyz_to_cam), eq((true, None)));
        #[cfg(feature = "export")]
        expect_that!(crate::export::Dng::new().encode(&raw), err(anything()));
    }
}
