//! A JPEG file's marker segments: its size, profile and metadata, read without decoding it.

#[cfg(all(test, feature = "metadata"))]
pub(crate) use crate::jpeg_segments::whole;
pub(crate) use crate::jpeg_segments::{SOS, segments};

pub(crate) const APP1: u8 = 0xE1;
pub(crate) const APP2: u8 = 0xE2;
pub(crate) const APP13: u8 = 0xED;
pub(crate) const EXIF: &[u8] = b"Exif\0\0";
pub(crate) const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
/// A packet over one segment: the GUID of the main packet, the whole length and this part's
/// offset follow.
pub(crate) const EXTENDED_XMP: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
pub(crate) const ICC: &[u8] = b"ICC_PROFILE\0";
pub(crate) const PHOTOSHOP: &[u8] = b"Photoshop 3.0\0";

pub(crate) fn be32(bytes: &[u8], at: usize) -> Option<usize> {
    let word = bytes.get(at..at.checked_add(4)?)?.first_chunk()?;
    Some(u32::from_be_bytes(*word) as usize)
}

/// Whether `marker` starts a frame, whose header gives the size.
pub(crate) fn is_frame(marker: u8) -> bool {
    matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC)
}

/// Whether its frame is of a picture (baseline, extended or progressive), not the lossless
/// coding cameras keep a sensor's samples in.
pub(crate) fn is_picture(jpeg: &[u8]) -> bool {
    let frame = segments(jpeg).into_iter().find(|s| is_frame(s.marker));
    frame.is_some_and(|s| matches!(s.marker, 0xC0..=0xC2))
}

/// Width and height, from the frame header.
pub(crate) fn size(jpeg: &[u8]) -> Option<(usize, usize)> {
    let frame = segments(jpeg).into_iter().find(|s| is_frame(s.marker))?;
    let b = jpeg.get(frame.start..frame.end)?.get(1..5)?;
    let word = |i: usize| usize::from(u16::from_be_bytes([b[i], b[i + 1]]));
    Some((word(2), word(0))).filter(|&(w, h)| w > 0 && h > 0)
}

/// The bodies of the segments of `marker` that start with `name`, after it.
pub(crate) fn named<'a>(jpeg: &'a [u8], marker: u8, name: &'a [u8]) -> Vec<&'a [u8]> {
    segments(jpeg)
        .into_iter()
        .filter(|s| s.marker == marker)
        .filter_map(|s| jpeg[s.start..s.end].strip_prefix(name))
        .collect()
}

/// The ICC profile, whose parts each start with their number (from 1) and how many there are;
/// `None` unless every one is there once.
pub(crate) fn icc(jpeg: &[u8]) -> Option<Vec<u8>> {
    let mut parts: Vec<(u8, u8, &[u8])> = named(jpeg, APP2, ICC)
        .into_iter()
        .filter_map(|b| Some((*b.first()?, *b.get(1)?, b.get(2..)?)))
        .collect();
    parts.sort_by_key(|p| p.0);
    let whole = parts
        .iter()
        .zip(1..)
        .all(|(p, i)| p.0 == i && usize::from(p.1) == parts.len());
    (whole && !parts.is_empty()).then(|| parts.iter().flat_map(|p| p.2).copied().collect())
}

/// The XMP packet, and the rest of it when it was split over extended segments: `None` for the
/// rest unless its parts cover it exactly.
pub(crate) fn xmp(jpeg: &[u8]) -> Option<(&[u8], Option<Vec<u8>>)> {
    let main = *named(jpeg, APP1, XMP).first()?;
    let mut parts: Vec<(&[u8], usize, usize, &[u8])> = named(jpeg, APP1, EXTENDED_XMP)
        .into_iter()
        .filter_map(|b| {
            let word = |at: usize| Some(u32::from_be_bytes(*b.get(at..)?.first_chunk()?) as usize);
            Some((b.get(..32)?, word(32)?, word(36)?, b.get(40..)?))
        })
        // Only the one the main packet names: a file may keep an older one's.
        .filter(|p| main.windows(32).any(|w| w == p.0))
        .collect();
    parts.sort_by_key(|p| p.2);
    let mut rest = Vec::new();
    for (_, _, at, body) in &parts {
        if *at != rest.len() {
            return Some((main, None));
        }
        rest.extend_from_slice(body);
    }
    let whole = parts.first().is_some_and(|p| p.1 == rest.len());
    Some((main, whole.then_some(rest)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use googletest::prelude::*;

    pub(crate) fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
        let len = (body.len() as u16 + 2).to_be_bytes();
        [&[0xFF, marker], &len[..], body].concat()
    }

    fn file(parts: &[Vec<u8>]) -> Vec<u8> {
        [&[0xFF, 0xD8][..], &parts.concat(), &[0xFF, SOS, 0, 2, 9]].concat()
    }

    #[cfg(feature = "metadata")]
    #[gtest]
    fn a_picture_ends_after_its_last_scan() {
        // Coded data, a restart, a second scan after a table, and filling.
        let coded = [1, 0xFF, 0, 2, 0xFF, 0xD3, 3];
        let table = segment(0xC4, &[7, 0xFF, 0xD9]);
        let scan = [&[0xFF, 0xFF, SOS, 0, 2][..], &coded, &[0xFF, 0xD9]].concat();
        let jpeg = [file(&[]), coded.to_vec(), table, scan].concat();
        let more = [&jpeg[..], b"more"].concat();
        let (all, end) = whole(&more).unwrap();
        expect_that!(end, eq(jpeg.len()));
        let markers: Vec<u8> = all.iter().map(|s| s.marker).collect();
        expect_that!(markers, eq(&[SOS, 0xC4, SOS]));
        expect_that!(jpeg[all[1].start..all[1].end], eq([7, 0xFF, 0xD9]));
        for cut in 0..jpeg.len() {
            expect_that!(whole(&jpeg[..cut]), none());
        }
        // Longer than the file.
        expect_that!(segments(b"\xFF\xD8\xFF\xE1\0\x09abc"), is_empty());
    }

    #[gtest]
    fn a_profile_is_joined_in_order_only_when_whole() {
        let part = |n: u8, of: u8, body: &[u8]| segment(APP2, &[ICC, &[n, of], body].concat());
        let two = file(&[part(2, 2, b"def"), part(1, 2, b"abc")]);
        expect_that!(icc(&two), some(eq(&b"abcdef".to_vec())));
        expect_that!(icc(&file(&[part(1, 2, b"abc")])), none());
        expect_that!(icc(&file(&[])), none());
    }

    #[gtest]
    fn a_split_packet_is_joined_by_its_offsets() {
        let guid = [b'A'; 32];
        let part = |at: u32, body: &[u8]| {
            let head = [&guid[..], &6u32.to_be_bytes(), &at.to_be_bytes()].concat();
            segment(APP1, &[EXTENDED_XMP, &head, body].concat())
        };
        let main = segment(APP1, &[XMP, b"<x ", &guid, b"/>"].concat());
        let both = file(&[main.clone(), part(3, b"def"), part(0, b"abc")]);
        expect_that!(xmp(&both).unwrap().1, some(eq(&b"abcdef".to_vec())));
        // One that names another's has none.
        let other = segment(APP1, &[XMP, b"<x ", &[b'B'; 32], b"/>"].concat());
        let both = file(&[other, part(0, b"abc"), part(3, b"def")]);
        expect_that!(xmp(&both).unwrap().1, none());
        let missing = file(&[main, part(3, b"def")]);
        expect_that!(xmp(&missing).unwrap().1, none());
    }

    #[gtest]
    fn the_size_is_the_frames_and_cut_files_have_none() {
        let jpeg = file(&[segment(0xC0, &[8, 0, 16, 0, 32, 1, 1, 0x11, 0])]);
        expect_that!(size(&jpeg), some(eq((32, 16))));
        for cut in 0..12 {
            expect_that!(size(&jpeg[..cut]), none());
        }
    }

    /// Lossless coding is of a sensor's samples, and a picture has a size both ways.
    #[gtest]
    fn a_frame_tells_a_picture_and_its_size() {
        let of = |marker, w: u8, h: u8| {
            let jpeg = file(&[segment(marker, &[8, 0, h, 1, w, 1, 1, 0x11, 0])]);
            (is_picture(&jpeg), size(&jpeg))
        };
        expect_that!(of(0xC0, 2, 3), eq((true, Some((258, 3)))));
        expect_that!(of(0xC2, 2, 3).0, eq(true));
        expect_that!(of(0xC3, 2, 3), eq((false, Some((258, 3)))));
        expect_that!(of(0xC0, 2, 0).1, none());
        expect_that!(size(&file(&[segment(0xC0, &[8, 0, 3, 0, 0, 1])])), none());
        expect_that!(is_picture(&file(&[])), eq(false));
    }
}
