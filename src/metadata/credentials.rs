//! Content Credentials (C2PA): where files keep them. They are neither checked nor written here:
//! that takes the signers' certificates.

use crate::camera::canon::cr3::boxes;
use crate::inspect::Format;
use crate::jpeg_file;
use crate::raster;
use crate::tiff::Tiff;

/// The TIFF tag for them.
pub(super) const TAG: u16 = 0xCD41;
/// A PNG's chunk of them.
pub(super) const CHUNK: &[u8; 4] = b"caBX";
/// XMP's namespace and name for where they are when not in the file.
pub(super) const TERMS: &str = "http://purl.org/dc/terms/";
pub(super) const PROVENANCE: &str = "provenance";
/// The box of an MP4 or CR3 that holds them.
const UUID: [u8; 16] = [
    0xD8, 0xFE, 0xC3, 0xD6, 0x1B, 0x0E, 0x48, 0x3C, 0x92, 0x97, 0x58, 0x28, 0x87, 0x7E, 0xC4, 0x81,
];
const APP11: u8 = 0xEB;

/// Whether `held`, the inside of a `jumb` box, is of the kind C2PA's are: its description box comes
/// first, and in that the kind.
pub(super) fn is_theirs(held: &[u8]) -> bool {
    let first = boxes(held).next();
    first.is_some_and(|(name, about)| name == *b"jumd" && about.starts_with(b"c2pa"))
}

/// What a JPEG's segment holds of a `jumb` box: the box's number, the part's, and what follows.
fn part(body: &[u8]) -> Option<([u8; 2], u32, &[u8])> {
    let (head, rest) = body.strip_prefix(b"JP")?.split_first_chunk::<6>()?;
    let [a, b, number @ ..] = *head;
    Some(([a, b], u32::from_be_bytes(number), rest))
}

/// The numbers of a JPEG's boxes that are C2PA's.
pub(super) fn numbers(jpeg: &[u8]) -> Vec<[u8; 2]> {
    let all = jpeg_file::segments(jpeg).into_iter();
    let bodies = all
        .filter(|s| s.marker == APP11)
        .map(|s| &jpeg[s.start..s.end]);
    let first = bodies.filter_map(part).filter(|(_, n, rest)| {
        // Its first part has all that tells: it need not have the whole box.
        *n == 1 && rest.get(4..8) == Some(b"jumb") && rest.get(12..20) == Some(b"jumdc2pa")
    });
    first.map(|(number, ..)| number).collect()
}

/// Whether the JPEG segment `body` of kind `marker` is a part of one of the boxes `numbers`.
pub(super) fn is_part(marker: u8, body: &[u8], numbers: &[[u8; 2]]) -> bool {
    marker == APP11 && part(body).is_some_and(|(number, ..)| numbers.contains(&number))
}

/// The Content Credentials (C2PA) in a file, for a program that can check them: the whole `jumb` box
/// of its manifests. `None` where there are none, or none this crate finds. That some are here says
/// nothing of whether they are true, or still agree with the file.
///
/// They are found in JPEG, PNG, TIFF, DNG, JPEG XL and CR3 files, and in the RAW files that are
/// TIFFs. A change to a copy has to say what becomes of them:
/// [`CredentialsChange`](super::CredentialsChange). No [`Export`](crate::export::Export) has them.
pub fn credentials(bytes: &[u8]) -> Option<Vec<u8>> {
    let whole = |held: &[u8]| {
        let size = u32::try_from(held.len() + 8).unwrap_or(1).to_be_bytes();
        [&size, b"jumb", held].concat()
    };
    match Format::of(bytes) {
        Format::Jpeg => {
            let own = *numbers(bytes).first()?;
            let mut out = Vec::new();
            for s in jpeg_file::segments(bytes) {
                let body = &bytes[s.start..s.end];
                if s.marker != APP11 {
                    continue;
                }
                // Each part starts with the box's length and name again.
                match part(body) {
                    Some((number, 1, rest)) if number == own => out.extend(rest),
                    Some((number, _, rest)) if number == own => out.extend(rest.get(8..)?),
                    _ => {}
                }
            }
            Some(out)
        }
        Format::Png => {
            let found = raster::chunks(bytes).find(|(_, name, _)| name == CHUNK);
            found.map(|(_, _, body)| body.to_vec())
        }
        Format::Jxl | Format::Cr3 => boxes(bytes).find_map(|(name, held)| match &name {
            b"jumb" if is_theirs(held) => Some(whole(held)),
            // The box says what it is for and where more is before that begins.
            b"uuid" => held.strip_prefix(&UUID).and_then(|held| {
                let at = held.windows(4).position(|w| w == b"jumb")?;
                Some(held[at.checked_sub(4)?..].to_vec())
            }),
            _ => None,
        }),
        Format::Dng | Format::Tiff => {
            let tiff = Tiff::new(bytes)?;
            let ifd = tiff.ifd(tiff.first_ifd).ok()?;
            let held = tiff.bytes_of(&ifd, TAG).ok()??;
            Some(held.to_vec())
        }
        _ => None,
    }
}
