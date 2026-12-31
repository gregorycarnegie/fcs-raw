//! What a file says of the shot: the camera and lens, the exposure and when it was taken.

use crate::camera::canon::{cr3, crw};
use crate::camera::{MAKE, MODEL, fuji, maker_note_ifd, minolta, nikon, olympus, phaseone};
use crate::camera::{arri, light, sigma, text};
use crate::dng::UNIQUE_CAMERA_MODEL;
use crate::metadata::xmp::{Xmp, ns};
use crate::metadata::{ratio, words as plain};
use crate::raster;
use crate::tiff::tags::EXIF_IFD;
use crate::tiff::{Ifd, Tiff};

const DATE_TIME: u16 = 0x0132;
const EXPOSURE_TIME: u16 = 0x829a;
const F_NUMBER: u16 = 0x829d;
const XMP_PACKET: u16 = 0x02BC;
const ISO: u16 = 0x8827;
/// Where an ISO past 65535 is, which [`ISO`]'s two bytes cannot hold.
const RECOMMENDED_EXPOSURE_INDEX: u16 = 0x8832;
const ISO_SPEED: u16 = 0x8833;
/// TIFF/EP's; the ISO, in Kodak's DCS files.
const EXPOSURE_INDEX: u16 = 0x9215;
const DATE_TIME_ORIGINAL: u16 = 0x9003;
/// The f-number as APEX counts it, all that some Leica M cameras give.
const APERTURE_VALUE: u16 = 0x9202;
const FOCAL_LENGTH: u16 = 0x920A;
/// Shortest and longest focal length, then the widest f-number at each.
const LENS_SPECIFICATION: u16 = 0xa432;
const LENS_MODEL: u16 = 0xa434;

const PANASONIC_ISO: u16 = 0x17;
const CANON_LENS_MODEL: u16 = 0x95;
/// The ISO is the second of its two values: zeros outside the camera's normal range.
const NIKON_ISO: u16 = 0x02;
/// The ISO in twelfths of a stop is the first of its bytes, 60 at ISO 100.
const NIKON_ISO_INFO: u16 = 0x25;
/// As [`LENS_SPECIFICATION`].
const NIKON_LENS: u16 = 0x84;
const OLYMPUS_EQUIPMENT: u16 = 0x2010;
const OLYMPUS_LENS_MODEL: u16 = 0x0203;

/// How a photo was taken, as its file says: whatever is missing or blank there is `None`.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Shot {
    /// The camera's maker, as the camera writes it (`NIKON CORPORATION`).
    pub make: Option<String>,
    /// The camera's model, as the camera writes it (`Canon EOS R5`).
    pub model: Option<String>,
    /// The lens's model, or its focal lengths and widest f-numbers where the file has no name
    /// for it (`18-55mm f/3.5-5.6`).
    pub lens: Option<String>,
    /// The ISO sensitivity.
    pub iso: Option<u32>,
    /// The exposure time in seconds.
    pub shutter: Option<f64>,
    /// The f-number.
    pub aperture: Option<f64>,
    /// When the photo was taken by the camera's clock, whose time zone is not given:
    /// `2026-12-31T23:59:59`.
    pub taken: Option<String>,
}

impl Shot {
    /// What the RAW file `bytes` says, whichever format it is.
    pub(crate) fn of(bytes: &[u8]) -> Self {
        let shot = if crw::is_crw(bytes) {
            crw::shot(bytes)
        } else if sigma::is_x3f(bytes) {
            sigma::shot(bytes)
        } else if cr3::is_cr3(bytes) {
            cr3::shot(bytes)
        } else if fuji::is_raf(bytes) {
            fuji::exif(bytes).and_then(|tiff| Self::of_tiff(&tiff))
        } else if minolta::is_mrw(bytes) {
            minolta::exif(bytes).and_then(|tiff| Self::of_tiff(&tiff))
        } else if arri::is_ari(bytes) {
            Some(arri::shot(bytes))
        } else if light::is_lri(bytes) {
            Some(light::shot(bytes))
        } else {
            Tiff::of_jpeg(bytes)
                .or_else(|| raster::exif(bytes))
                .or_else(|| Tiff::new(bytes))
                .and_then(|tiff| Self::of_tiff(&tiff))
        };
        let shot = shot.unwrap_or_default();
        let real = |v: &f64| v.is_finite() && *v > 0.0;
        Self {
            iso: shot.iso.filter(|&v| v > 0),
            shutter: shot.shutter.filter(real),
            aperture: shot.aperture.filter(real),
            ..shot
        }
    }

    /// What IFD0, its EXIF directory and the maker note in that say.
    pub(crate) fn of_tiff(tiff: &Tiff) -> Option<Self> {
        let ifd0 = tiff.ifd(tiff.first_ifd).ok()?;
        let exif = tiff
            .uint(&ifd0, EXIF_IFD)
            .and_then(|at| tiff.ifd(at as usize))
            .unwrap_or_default();
        let mut shot = Self::read(&[(tiff, &exif), (tiff, &ifd0)]);
        let canon = shot.make.as_deref().is_some_and(|m| m.starts_with("Canon"));
        if let Some((note, ifd)) = nikon::note(tiff, &ifd0) {
            let value = |tag, i: usize| {
                let v = note.get(&ifd, tag).ok()??;
                v.get(i).copied().filter(|&v| v > 0.0)
            };
            let info = || Some((value(NIKON_ISO_INFO, 0)? / 12.0 - 5.0).exp2() * 100.0);
            let iso = value(NIKON_ISO, 1).or_else(info);
            shot.iso = shot.iso.or(iso.map(|v| v.round() as u32));
            shot.lens = shot.lens.or_else(|| lens_range(&note, &ifd, NIKON_LENS));
        } else if let Some((note, ifd)) = olympus::note_of(tiff, &ifd0) {
            let equipment = olympus::sub_directory(&note, &ifd, OLYMPUS_EQUIPMENT);
            shot.lens = shot
                .lens
                .or_else(|| words(&note, &equipment?, OLYMPUS_LENS_MODEL));
        } else if canon && let Some(note) = maker_note_ifd(tiff, &ifd0) {
            shot.lens = shot.lens.or_else(|| words(tiff, &note, CANON_LENS_MODEL));
        } else if phaseone::is_iiq(tiff.bytes) {
            shot.lens = shot.lens.or_else(|| phaseone::lens(tiff.bytes));
        } else if tiff.u16_at(2) == Some(0x55) {
            shot.iso = shot.iso.or(tiff.uint(&ifd0, PANASONIC_ISO).ok());
        } else if shot.make.as_deref().is_some_and(|m| m.starts_with("NIKON"))
            && let Some(note) = maker_note_ifd(tiff, &ifd0)
        {
            // The D1's note is a plain directory, without a TIFF of its own.
            let iso = tiff.get(&note, NIKON_ISO).ok().flatten();
            let iso = iso.and_then(|v| v.get(1).copied()).map(|v| v as u32);
            shot.iso = shot.iso.or(iso);
            shot.lens = shot.lens.or_else(|| lens_range(tiff, &note, NIKON_LENS));
        } else if shot.make.is_none()
            && let Ok(Some(packet)) = tiff.bytes_of(&ifd0, XMP_PACKET)
            && let Ok(xmp) = Xmp::parse(packet)
        {
            // Leaf's MOS has nothing in its directories; other files lack only the maker.
            let said = Self::of_xmp(&xmp);
            shot = Self {
                make: said.make,
                model: shot.model.or(said.model),
                lens: shot.lens.or(said.lens),
                iso: shot.iso.or(said.iso),
                shutter: shot.shutter.or(said.shutter),
                aperture: shot.aperture.or(said.aperture),
                taken: shot.taken.or(said.taken),
            };
        }
        let make = shot
            .make
            .as_deref()
            .unwrap_or_default()
            .to_ascii_uppercase();
        if make.contains("KODAK") {
            shot.iso = shot.iso.or(tiff.uint(&ifd0, EXPOSURE_INDEX).ok());
        }
        // Only now, as a maker note's name for the lens is better.
        shot.lens = shot
            .lens
            .or_else(|| lens_range(tiff, &exif, LENS_SPECIFICATION));
        Some(shot)
    }

    /// What a packet of XMP says.
    fn of_xmp(xmp: &Xmp) -> Self {
        let text = |space, name| plain(xmp.text(space, name)?.as_bytes());
        let number = |name| text(ns::EXIF, name).and_then(|t| ratio(&t));
        let stops = |name| number(name).map(|v| v.clamp(-60.0, 60.0));
        Self {
            make: text(ns::TIFF, "Make"),
            model: text(ns::TIFF, "Model"),
            lens: text(ns::AUX, "Lens"),
            iso: number("ISOSpeedRatings").map(|v| v as u32),
            shutter: number("ExposureTime")
                .or_else(|| stops("ShutterSpeedValue").map(|v| (-v).exp2())),
            aperture: number("FNumber")
                .or_else(|| stops("ApertureValue").map(|v| (v / 2.0).exp2())),
            // A clock that was never set is at 0 or -1 seconds.
            taken: text(ns::EXIF, "DateTimeOriginal")
                .and_then(|t| date(&t))
                .filter(|t| !t.starts_with("1970") && !t.starts_with("2106-02-07")),
        }
    }

    /// What the first of `directories` to have each tag says.
    pub(crate) fn read(directories: &[(&Tiff, &Ifd)]) -> Self {
        let words = |tag| {
            let mut found = directories.iter();
            found.find_map(|(tiff, ifd)| words(tiff, ifd, tag))
        };
        let numbers = |tag| {
            let first =
                move |(tiff, ifd): &(&Tiff, &Ifd)| tiff.get(ifd, tag).ok()??.first().copied();
            directories.iter().filter_map(first)
        };
        let number = |tag| numbers(tag).find(|v| v.is_finite() && *v > 0.0);
        // 0 stops is f/1, but cameras also write it for a lens they cannot read: one without
        // a focal length, or with an f-number that is nonsense.
        let stops = || {
            let read = number(FOCAL_LENGTH).is_some() && numbers(F_NUMBER).next().is_none();
            let wide_open = || numbers(APERTURE_VALUE).find(|v| *v == 0.0);
            number(APERTURE_VALUE).or_else(|| wide_open().filter(|_| read))
        };
        Self {
            make: words(MAKE),
            model: words(MODEL).or_else(|| words(UNIQUE_CAMERA_MODEL)),
            lens: words(LENS_MODEL),
            iso: number(ISO)
                .filter(|&v| v < 65535.0)
                .or_else(|| number(RECOMMENDED_EXPOSURE_INDEX))
                .or_else(|| number(ISO_SPEED))
                .map(|v| v as u32),
            shutter: number(EXPOSURE_TIME),
            aperture: number(F_NUMBER).or_else(|| stops().map(|v| (v / 2.0).exp2())),
            taken: [DATE_TIME_ORIGINAL, DATE_TIME]
                .into_iter()
                .find_map(|tag| date(&words(tag)?)),
        }
    }
}

/// A tag's text, unless it is blank or a stand-in for that (Sony's `----`).
fn words(tiff: &Tiff, ifd: &Ifd, tag: u16) -> Option<String> {
    text(tiff, ifd, tag)
        .ok()
        .filter(|s| s.chars().any(char::is_alphanumeric))
}

/// The lens a tag gives as focal lengths and f-numbers, in words.
pub(crate) fn lens_range(tiff: &Tiff, ifd: &Ifd, tag: u16) -> Option<String> {
    let values = tiff.get(ifd, tag).ok()??;
    let range = |at: usize| {
        // Phones write 65535 for a length they do not know.
        let known = |i: usize| values.get(i).filter(|v| **v > 0.0 && **v < 65535.0);
        let tenths = |v: &f64| (v * 10.0).round() / 10.0;
        let from = tenths(known(at)?);
        let to = known(at + 1).map_or(from, tenths);
        Some(match from == to {
            true => from.to_string(),
            false => format!("{from}-{to}"),
        })
    };
    let lengths = range(0)?;
    Some(range(2).map_or(format!("{lengths}mm"), |f| format!("{lengths}mm f/{f}")))
}

/// A date and time in whichever way it is written, as `2026-12-31T23:59:59`; `None` for a
/// clock that was never set.
pub(crate) fn date(text: &str) -> Option<String> {
    let mut numbers = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<u32>().ok());
    let mut next = || numbers.next()?;
    let [year, month, day, hour, minute, second] =
        [next()?, next()?, next()?, next()?, next()?, next()?];
    let valid = (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hour < 24
        && minute < 60
        && second <= 60;
    valid.then(|| format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}"))
}

/// The date `seconds` after 1970 began, as [`date`] writes it; `None` for a clock never set.
pub(crate) fn date_after_1970(seconds: u32) -> Option<String> {
    if seconds == 0 {
        return None;
    }
    let leap = |y: u32| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    let (mut day, time) = (seconds / 86400, seconds % 86400);
    let mut year = 1970;
    while day >= 365 + u32::from(leap(year)) {
        day -= 365 + u32::from(leap(year));
        year += 1;
    }
    let february = 28 + u32::from(leap(year));
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30] {
        if day < length {
            break;
        }
        day -= length;
        month += 1;
    }
    let (hour, minute, second) = (time / 3600, time / 60 % 60, time % 60);
    let day = day + 1;
    Some(format!(
        "{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::tests::directory;
    use crate::tiff::tags::MAKER_NOTE;
    use googletest::prelude::*;
    use rstest::rstest;

    /// A tag, its type and its value's bytes, little-endian.
    type Field = (u16, u16, Vec<u8>);

    fn string(tag: u16, text: &str) -> Field {
        (tag, 2, [text.as_bytes(), b"\0"].concat())
    }

    fn short(tag: u16, value: u16) -> Field {
        (tag, 3, value.to_le_bytes().to_vec())
    }

    fn long(tag: u16, value: u32) -> Field {
        (tag, 4, value.to_le_bytes().to_vec())
    }

    fn rationals(tag: u16, values: &[u32]) -> Field {
        (
            tag,
            5,
            values.iter().flat_map(|v| v.to_le_bytes()).collect(),
        )
    }

    /// The directory of `fields` at `at`, the values that do not fit in it following.
    fn placed(at: u32, fields: &[Field]) -> Vec<u8> {
        let mut values = Vec::new();
        let after = at + 2 + 12 * fields.len() as u32 + 4;
        let entries: Vec<_> = fields
            .iter()
            .map(|(tag, kind, value)| {
                let width = [1, 1, 1, 2, 4, 8, 1, 1][usize::from(*kind)];
                let count = value.len() as u32 / width;
                let mut inline = value.clone();
                if value.len() > 4 {
                    inline = (after + values.len() as u32).to_le_bytes().to_vec();
                    values.extend(value);
                }
                inline.resize(4, 0);
                let inline = u32::from_le_bytes(inline.try_into().unwrap());
                (*tag, *kind, count, inline)
            })
            .collect();
        [directory(&entries), values].concat()
    }

    /// A TIFF whose first directory is `main` and whose EXIF is `exif`, ending with the maker
    /// note that `note` writes at the offset it is given.
    fn tiff(main: &[Field], exif: &[Field], note: impl Fn(u32) -> Vec<u8>) -> Vec<u8> {
        let first = |at| placed(8, &[main, &[long(EXIF_IFD, at)]].concat());
        let at = 8 + first(0).len() as u32;
        let second = |note| placed(at, &[exif, &[(MAKER_NOTE, 7, note)]].concat());
        let end = at + second(note(0)).len() as u32;
        let note = note(end - note(0).len() as u32);
        [b"II*\0\x08\0\0\0".to_vec(), first(at), second(note)].concat()
    }

    fn no_note(_: u32) -> Vec<u8> {
        vec![0; 8]
    }

    fn make(name: &str) -> Vec<Field> {
        vec![string(MAKE, name)]
    }

    fn named(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    /// A shot with every field, and the TIFF that says it.
    fn full() -> (Shot, Vec<u8>) {
        let main = [
            string(DATE_TIME, "2027:01:01 00:00:00"),
            string(MAKE, "Canon"),
            string(MODEL, "Canon EOS R5 "),
        ];
        let exif = [
            rationals(EXPOSURE_TIME, &[1, 250]),
            rationals(F_NUMBER, &[28, 10]),
            short(ISO, 400),
            string(DATE_TIME_ORIGINAL, "2026:12:31 23:59:58"),
            string(LENS_MODEL, "RF50mm F1.2 L USM"),
        ];
        let shot = Shot {
            make: named("Canon"),
            model: named("Canon EOS R5"),
            lens: named("RF50mm F1.2 L USM"),
            iso: Some(400),
            shutter: Some(0.004),
            aperture: Some(2.8),
            taken: named("2026-12-31T23:59:58"),
        };
        (shot, tiff(&main, &exif, no_note))
    }

    fn jpeg(tiff: &[u8]) -> Vec<u8> {
        let segment = [b"Exif\0\0", tiff].concat();
        let mut jpeg = b"\xFF\xD8\xFF\xE0\0\x04ab\xFF\xE1".to_vec();
        jpeg.extend((segment.len() as u16 + 2).to_be_bytes());
        [jpeg, segment].concat()
    }

    fn raf(tiff: &[u8]) -> Vec<u8> {
        let mut file = b"FUJIFILMCCD-RAW ".to_vec();
        file.resize(84, b'0');
        file.extend(88u32.to_be_bytes());
        [file, jpeg(tiff)].concat()
    }

    fn mrw(tiff: &[u8]) -> Vec<u8> {
        let len = |n: usize| (n as u32).to_be_bytes().to_vec();
        let blocks = [
            b"\0PRD".to_vec(),
            len(2),
            b"ab".to_vec(),
            b"\0TTW".to_vec(),
            len(tiff.len()),
            tiff.to_vec(),
        ]
        .concat();
        [b"\0MRM".to_vec(), len(blocks.len()), blocks].concat()
    }

    #[rstest]
    #[case::tiff(|t: &[u8]| t.to_vec())]
    #[case::jpeg(jpeg)]
    #[case::raf(raf)]
    #[case::mrw(mrw)]
    fn every_container_gives_its_exif(#[case] wrap: fn(&[u8]) -> Vec<u8>) {
        let (shot, tiff) = full();
        assert_that!(Shot::of(&wrap(&tiff)), eq(&shot));
    }

    #[gtest]
    fn a_jpegs_exif_is_its_whole_segment_and_no_more() {
        let (_, tiff) = full();
        let file = [&jpeg(&tiff)[..], b"\xFF\xDA\0\x02"].concat();
        expect_that!(Tiff::of_jpeg(&file).unwrap().bytes, eq(&tiff[..]));
        // Nothing past the start of the picture is looked at.
        let late = [b"\xFF\xD8\xFF\xDA\0\x02", &jpeg(&tiff)[2..]].concat();
        expect_true!(Tiff::of_jpeg(&late).is_none());
    }

    #[gtest]
    fn a_decoded_file_says_how_it_was_taken() {
        let (shot, tiff) = full();
        let picture = crate::codecs::jpeg_strips::tests::jpeg(16, 8, true, 0, 7);
        let file = [&jpeg(&tiff), &picture[2..]].concat();
        expect_that!(crate::decode(&file).unwrap().shot, eq(&shot));
    }

    #[rstest]
    #[case::nothing(&[])]
    #[case::blanks(&[
        string(MAKE, "   "),
        string(MODEL, "----"),
        string(DATE_TIME, "0000:00:00 00:00:00"),
        rationals(EXPOSURE_TIME, &[0, 0]),
        rationals(F_NUMBER, &[0, 10]),
        short(ISO, 0),
    ])]
    fn what_a_file_does_not_say_is_none(#[case] fields: &[Field]) {
        assert_that!(Shot::of(&tiff(fields, &[], no_note)), eq(&Shot::default()));
    }

    #[gtest]
    fn other_tags_serve_where_the_usual_ones_do_not() {
        // The EXIF tags in the first directory; an ISO past two bytes; the f-number in stops.
        let main = [
            string(DATE_TIME, "2021-03-30 10:05:15"),
            rationals(EXPOSURE_TIME, &[2, 1]),
            short(ISO, 65535),
            long(RECOMMENDED_EXPOSURE_INDEX, 102_400),
            rationals(APERTURE_VALUE, &[4, 1]),
            string(UNIQUE_CAMERA_MODEL, "Pocket Cinema Camera"),
        ];
        let want = Shot {
            model: named("Pocket Cinema Camera"),
            iso: Some(102_400),
            shutter: Some(2.0),
            aperture: Some(4.0),
            taken: named("2021-03-30T10:05:15"),
            ..Shot::default()
        };
        expect_that!(Shot::of(&tiff(&main, &[], no_note)), eq(&want));
        // They serve too where EXIF's own are nonsense.
        let nonsense = [rationals(EXPOSURE_TIME, &[1, 0]), short(ISO, 0)];
        let main = [rationals(EXPOSURE_TIME, &[2, 1]), short(ISO, 100)];
        let shot = Shot::of(&tiff(&main, &nonsense, no_note));
        expect_that!((shot.iso, shot.shutter), eq((Some(100), Some(2.0))));
        let speed = [short(ISO, 65535), long(ISO_SPEED, 204_800)];
        let shot = Shot::of(&tiff(&[], &speed, no_note));
        expect_that!(shot.iso, eq(Some(204_800)));
    }

    #[rstest]
    #[case::f_1([0, 1], &[rationals(FOCAL_LENGTH, &[50, 1])], Some(1.0))]
    #[case::no_value([0, 0], &[rationals(FOCAL_LENGTH, &[50, 1])], None)]
    #[case::no_lens([0, 1], &[], None)]
    #[case::lens_unknown([0, 1], &[rationals(FOCAL_LENGTH, &[0, 1])], None)]
    #[case::f_number_unknown(
        [0, 1],
        &[rationals(FOCAL_LENGTH, &[50, 1]), rationals(F_NUMBER, &[0, 0])],
        None
    )]
    fn no_stops_are_f_1_for_a_lens_the_camera_knows(
        #[case] stops: [u32; 2],
        #[case] others: &[Field],
        #[case] want: Option<f64>,
    ) {
        let exif = [others, &[rationals(APERTURE_VALUE, &stops)]].concat();
        assert_that!(Shot::of(&tiff(&[], &exif, no_note)).aperture, eq(want));
    }

    /// A Nikon maker note of `fields`: a TIFF of its own, after ten bytes.
    fn nikon_note(fields: &[Field]) -> Vec<u8> {
        [
            b"Nikon\0\x02\x10\0\0II*\0\x08\0\0\0".to_vec(),
            placed(8, fields),
        ]
        .concat()
    }

    #[rstest]
    #[case::the_iso(&[(NIKON_ISO, 3, vec![0, 0, 200, 0]), (NIKON_ISO_INFO, 7, vec![72; 14])], 200)]
    #[case::below_the_range(&[(NIKON_ISO, 3, vec![0; 4]), (NIKON_ISO_INFO, 7, vec![48; 14])], 50)]
    fn nikons_note_gives_the_iso_and_lens(#[case] fields: &[Field], #[case] iso: u32) {
        let lens = rationals(NIKON_LENS, &[180, 10, 550, 10, 35, 10, 56, 10]);
        let fields = [fields, &[lens]].concat();
        let file = tiff(&make("NIKON"), &[], |_| nikon_note(&fields));
        let shot = Shot::of(&file);
        assert_that!(
            (shot.iso, shot.lens),
            eq(&(Some(iso), named("18-55mm f/3.5-5.6")))
        );
        // EXIF's own come first.
        let exif = [short(ISO, 640), string(LENS_MODEL, "A lens")];
        let shot = Shot::of(&tiff(&make("NIKON"), &exif, |_| nikon_note(&fields)));
        assert_that!((shot.iso, shot.lens), eq(&(Some(640), named("A lens"))));
    }

    #[gtest]
    fn canon_and_olympus_notes_name_the_lens() {
        let canon = |at| placed(at, &[string(CANON_LENS_MODEL, "EF50mm f/1.8")]);
        let range = rationals(LENS_SPECIFICATION, &[50, 1, 50, 1, 0, 0, 0, 0]);
        let lens = |maker, note: &dyn Fn(u32) -> Vec<u8>| {
            Shot::of(&tiff(&make(maker), std::slice::from_ref(&range), note)).lens
        };
        expect_that!(lens("Canon", &canon), eq(&named("EF50mm f/1.8")));
        // Another maker's note may mean something else by the tag.
        expect_that!(lens("Other", &canon), eq(&named("50mm")));
        let olympus = |_| {
            let equipment = 12 + directory(&[(0, 0, 0, 0)]).len() as u32;
            [
                b"OLYMPUS\0II\x03\0".to_vec(),
                placed(12, &[long(OLYMPUS_EQUIPMENT, equipment)]),
                placed(equipment, &[string(OLYMPUS_LENS_MODEL, "M.14-42mm")]),
            ]
            .concat()
        };
        expect_that!(lens("OLYMPUS", &olympus), eq(&named("M.14-42mm")));
    }

    #[gtest]
    fn panasonics_iso_is_in_its_first_directory() {
        let mut file = tiff(&[short(PANASONIC_ISO, 125)], &[], no_note);
        expect_that!(Shot::of(&file).iso, eq(None));
        file[2] = 0x55;
        expect_that!(Shot::of(&file).iso, eq(Some(125)));
    }

    #[rstest]
    #[case::zoom(&[24, 1, 70, 1, 28, 10, 28, 10], Some("24-70mm f/2.8"))]
    #[case::prime(&[43, 10, 43, 10, 18, 10, 18, 10], Some("4.3mm f/1.8"))]
    #[case::third_of_a_millimetre(&[25, 3, 25, 1, 2, 1, 4, 1], Some("8.3-25mm f/2-4"))]
    #[case::one_length(&[50, 1], Some("50mm"))]
    #[case::unknown_f_number(&[1, 1, 65535, 1, 0, 0, 0, 0], Some("1mm"))]
    #[case::unknown(&[0, 0, 0, 0, 28, 10, 28, 10], None)]
    #[case::none(&[0, 1, 0, 1, 28, 10, 28, 10], None)]
    fn a_lens_without_a_name_goes_by_its_range(#[case] values: &[u32], #[case] want: Option<&str>) {
        let file = tiff(&[], &[rationals(LENS_SPECIFICATION, values)], no_note);
        assert_that!(Shot::of(&file).lens.as_deref(), eq(want));
    }

    #[rstest]
    #[case("2016:09:10 18:15:31", Some("2016-09-10T18:15:31"))]
    #[case("2016-09-04T12:07:05", Some("2016-09-04T12:07:05"))]
    #[case("2021.01.11 11.18.19", Some("2021-01-11T11:18:19"))]
    #[case("2019- 3-26 13:44:16", Some("2019-03-26T13:44:16"))]
    #[case("2019:12:31 23:59:60", Some("2019-12-31T23:59:60"))]
    #[case("2019:01:01 23:59:61", None)]
    #[case("2019:01:01 23:60:00", None)]
    #[case("2019:01:01 24:00:00", None)]
    #[case("2019:13:01 00:00:00", None)]
    #[case("2019:01:32 00:00:00", None)]
    #[case("2019:01:00 00:00:00", None)]
    #[case("2019:01:01", None)]
    #[case("99999999999:01:01 00:00:00", None)]
    fn dates_are_read_however_they_are_written(#[case] text: &str, #[case] want: Option<&str>) {
        assert_that!(date(text).as_deref(), eq(want));
    }

    #[rstest]
    #[case(0, None)]
    #[case(1, Some("1970-01-01T00:00:01"))]
    #[case(31_535_999, Some("1970-12-31T23:59:59"))]
    #[case(31_536_000, Some("1971-01-01T00:00:00"))]
    #[case(951_782_400, Some("2000-02-29T00:00:00"))]
    #[case(1_078_012_799, Some("2004-02-28T23:59:59"))]
    #[case(1_078_099_200, Some("2004-03-01T00:00:00"))]
    #[case(1_104_537_599, Some("2004-12-31T23:59:59"))]
    #[case(1_228_574_022, Some("2008-12-06T14:33:42"))]
    #[case(4_107_542_400, Some("2100-03-01T00:00:00"))]
    fn seconds_count_from_1970(#[case] seconds: u32, #[case] want: Option<&str>) {
        assert_that!(date_after_1970(seconds).as_deref(), eq(want));
    }

    /// Leaf's way: a file's only word of the shot is a packet.
    #[gtest]
    fn a_packet_says_it_too() {
        use crate::metadata::xmp::Property;
        let of = |all: &[(&str, &str, &str)]| {
            let mut xmp = Xmp::default();
            for (space, name, value) in all {
                xmp.set(Property::text(space, name, value));
            }
            Shot::of_xmp(&xmp)
        };
        let whole = of(&[
            (ns::TIFF, "Make", "Leaf"),
            (ns::TIFF, "Model", "Aptus"),
            (ns::AUX, "Lens", "80 mm"),
            (ns::EXIF, "ISOSpeedRatings", "100"),
            (ns::EXIF, "ExposureTime", "1/125"),
            (ns::EXIF, "FNumber", "56/10"),
            (ns::EXIF, "ShutterSpeedValue", "1"),
            (ns::EXIF, "ApertureValue", "1"),
            (ns::EXIF, "DateTimeOriginal", "2008-01-02T03:04:05"),
        ]);
        let want = Shot {
            make: Some("Leaf".into()),
            model: Some("Aptus".into()),
            lens: Some("80 mm".into()),
            iso: Some(100),
            shutter: Some(1.0 / 125.0),
            aperture: Some(5.6),
            taken: Some("2008-01-02T03:04:05".into()),
        };
        expect_that!(whole, eq(&want));
        let stops = |shutter, aperture| {
            let all = [
                (ns::EXIF, "ShutterSpeedValue", shutter),
                (ns::EXIF, "ApertureValue", aperture),
            ];
            let of = of(&all);
            (of.shutter.unwrap(), of.aperture.unwrap())
        };
        expect_that!(stops("3/1", "4/1"), eq((0.125, 4.0)));
        expect_that!(stops("-2/1", "0/1"), eq((4.0, 1.0)));
        expect_that!(stops("-9999/1", "0/1").0, eq(60f64.exp2()));
        for unset in ["1970-01-01T00:00:00", "2106-02-07T06:28:15"] {
            expect_that!(of(&[(ns::EXIF, "DateTimeOriginal", unset)]).taken, none());
        }
    }
}
