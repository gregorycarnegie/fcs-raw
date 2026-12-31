//! Times and places changed in copies, wherever a file says them.

use super::*;
use crate::Result;
use crate::dng::tests::Field as Entry;
use crate::jpeg_file;
use crate::metadata::iptc::tests::record;
use crate::metadata::tests::{directory, text, with_segment};
use crate::metadata::{credentials, updated};
use googletest::prelude::*;
use proptest::prelude::*;
use rstest::rstest;

fn at(text: &str) -> Moment {
    text.parse().unwrap()
}

#[gtest]
fn a_time_reads_as_it_is_written() {
    for text in [
        "2026-12-31T23:59:59",
        "2024-02-29T00:00:00.25",
        "2026-12-31T23:59:59.250-03:30",
        "0001-01-01T00:00:00+14:00",
        "2016-12-31T23:59:60+00:00",
    ] {
        expect_that!(at(text).to_string(), eq(text));
    }
    expect_that!(at("2026-12-31T23:59:59Z").offset, some(eq(0)));
    for bad in [
        "",
        "2026-12-31",
        "2026-12-31 23:59:59",
        "2026-02-29T00:00:00",
        "2026-13-01T00:00:00",
        "2026-00-01T00:00:00",
        "2026-04-31T00:00:00",
        "2026-04-00T00:00:00",
        "0000-01-01T00:00:00",
        "2026-12-31T24:00:00",
        "2026-12-31T23:60:00",
        "2026-12-31T23:59:59.",
        "2026-12-31T23:59:59+1",
        "2026-12-31T23:59:59+25:00",
        "+026-12-31T23:59:59",
        "2026-12-31T23:59:5é",
    ] {
        expect_that!(Moment::from_str(bad), err(anything()), "{bad}");
    }
}

#[gtest]
#[rstest]
#[case("2026-12-31T23:59:59.25+01:00", 1, "2027-01-01T00:00:00.25+01:00")]
#[case("2024-02-28T23:00:00", 3600, "2024-02-29T00:00:00")]
#[case("2023-02-28T23:00:00", 3600, "2023-03-01T00:00:00")]
#[case("2000-02-28T12:00:00", 86400, "2000-02-29T12:00:00")]
#[case("1900-02-28T12:00:00", 86400, "1900-03-01T12:00:00")]
#[case("1970-01-01T00:00:00", -1, "1969-12-31T23:59:59")]
#[case("2027-01-01T00:30:00", -3600, "2026-12-31T23:30:00")]
fn a_time_moves_over_days_and_years(#[case] from: &str, #[case] by: i64, #[case] to: &str) {
    expect_that!(at(from).shifted(by).unwrap(), eq(&at(to)));
    expect_that!(at(to).shifted(-by).unwrap(), eq(&at(from)));
}

#[gtest]
fn a_time_moves_no_further_than_years_go() {
    expect_that!(at("9999-12-31T23:59:59").shifted(1), err(anything()));
    expect_that!(at("0001-01-01T00:00:00").shifted(-1), err(anything()));
    expect_that!(at("2026-01-01T00:00:00").shifted(i64::MAX), err(anything()));
    expect_that!(at("2026-01-01T00:00:00").shifted(i64::MIN), err(anything()));
}

proptest! {
    #[test]
    fn a_day_has_one_number(n in -719_162i64..2_932_896) {
        let (y, m, d) = day(n);
        prop_assert_eq!(days(y, m, d), n);
        prop_assert!((1..=12).contains(&m) && (1..=31).contains(&d) && (1..=9999).contains(&y));
    }
}

/// A TIFF of EXIF with the times, in either byte order's place for them, and a place.
fn exif(zone: bool) -> Vec<u8> {
    let mut shot = vec![
        text(0x9003, "2026:12:31 23:30:00"),
        text(0x9004, "2026:12:31 23:30:00"),
        text(0x9291, "25"),
    ];
    if zone {
        shot.insert(2, text(0x9011, "+01:00"));
    }
    let letter = |tag, c| text(tag, c);
    let gps = [
        letter(1, "N"),
        Entry(2, 5, vec![52, 1, 30, 1, 0, 1]),
        letter(3, "E"),
        Entry(4, 5, vec![13, 1, 15, 1, 0, 1]),
        Entry(13, 5, vec![7, 1]),
    ];
    crate::metadata::containers::tiff(&[text(0x010F, "Maker")], &shot, &gps)
}

/// The picture of a JPEG, PNG, JPEG XL or TIFF with that EXIF, some XMP and, in a JPEG, records.
fn file(kind: &str, zone: bool, packet: &str) -> Vec<u8> {
    let exif = exif(zone);
    match kind {
        "jpeg" => {
            let plain = crate::codecs::jpeg_strips::tests::jpeg(16, 8, true, 0, 7);
            let records = [
                record(1, 90, b"\x1B%G"),
                record(2, 55, b"20261231"),
                record(2, 60, b"233000+0100"),
            ];
            let records = crate::metadata::iptc::written(&records);
            let blocks = crate::metadata::iptc::with_blocks(&[], &records);
            let file = with_segment(&plain, 0xED, &[jpeg_file::PHOTOSHOP, &blocks]);
            let file = with_segment(&file, 0xE1, &[jpeg_file::XMP, packet.as_bytes()]);
            with_segment(&file, 0xE1, &[jpeg_file::EXIF, &exif])
        }
        "png" => {
            let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
            let mut put = |name, parts: &[&[u8]]| {
                crate::raster::chunk(&mut out, name, parts).unwrap();
            };
            put(b"IHDR", &[&[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]]);
            put(b"tEXt", &[b"Comment\0by somebody"]);
            put(b"eXIf", &[&exif]);
            put(
                b"iTXt",
                &[crate::raster::PNG_XMP, &[0; 4], packet.as_bytes()],
            );
            // A deflate stream of one stored block: no filter, and a sample.
            put(
                b"IDAT",
                &[&[0x78, 1, 1, 2, 0, 0xFD, 0xFF, 0, 200, 0, 0xCA, 0, 0xC9]],
            );
            put(b"IEND", &[]);
            out
        }
        _ => unreachable!("{kind}"),
    }
}

const TIMES: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:exif="http://ns.adobe.com/exif/1.0/" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" exif:DateTimeOriginal="2020-01-01T00:00:00Z" xmp:CreateDate="2026-12-31T23:30:00.25" photoshop:DateCreated="2026-12-31T23:30:00.25+01:00" exif:GPSLatitude="52,30N" exif:GPSLongitude="13,15E" exif:GPSSpeed="7/1"/></rdf:RDF></x:xmpmeta>"#;

fn changed(file: &[u8], make: impl FnOnce(&mut Update)) -> Result<Metadata> {
    let mut update = Update::default();
    make(&mut update);
    let out = update.apply(file, |_| Ok(()))?;
    let (old, new) = (crate::decode(file)?, crate::decode(&out)?);
    assert_eq!(old.data, new.data);
    read(&out)
}

#[gtest]
#[rstest]
fn a_clock_is_put_right(#[values("jpeg", "png")] kind: &str) {
    let file = file(kind, false, TIMES);
    // Nothing asked for, nothing done but to write XMP again as it is.
    let same = changed(&file, |_| {}).unwrap();
    let old = read(&file).unwrap();
    expect_that!((&same.taken, &same.gps), eq((&old.taken, &old.gps)));

    let new = changed(&file, |u| u.time = TimeChange::Shift(3600)).unwrap();
    // The fraction stays, and an offset that is not known still is not.
    let to = "2027-01-01T00:30:00.25";
    expect_that!(new.taken.unwrap().to_string(), eq(to));
    expect_that!(
        new.digitized.unwrap().to_string(),
        eq("2027-01-01T00:30:00")
    );
    let xmp = new.xmp.unwrap();
    // One that said something else moves as far; those that agreed, with it.
    let said = |space, name| xmp.text(space, name);
    expect_that!(
        said(ns::EXIF, "DateTimeOriginal"),
        some(eq("2020-01-01T01:00:00+00:00"))
    );
    expect_that!(said(ns::XMP, "CreateDate"), some(eq(to)));
    let created = "2027-01-01T00:30:00.25+01:00";
    expect_that!(said(ns::PHOTOSHOP, "DateCreated"), some(eq(created)));
    // What is said of the place is not of the clock.
    expect_that!(new.gps, eq(&old.gps));
    expect_that!(new.shot.make, some(eq("Maker")));
}

/// Film digitized years later keeps that day when only the day of the photo is set, and a shift moves both. Times
/// that a file has beside its EXIF, as TIFF/EP does, follow, and are not put where there were none.
#[gtest]
fn a_day_of_digitizing_is_its_own() {
    let plain = crate::codecs::jpeg_strips::tests::jpeg(16, 8, true, 0, 7);
    let of = |first: &[Entry]| {
        let shot = [
            text(0x9003, "1987:05:06 10:00:00"),
            text(0x9004, "2026:12:31 23:30:00"),
        ];
        let exif = crate::metadata::containers::tiff(first, &shot, &[]);
        with_segment(&plain, 0xE1, &[jpeg_file::EXIF, &exif])
    };
    let make = text(0x010F, "Maker");
    let beside = of(&[make.clone(), text(0x9003, "1987:05:06 10:00:00")]);
    for (file, said) in [(of(&[make]), 0), (beside, 1)] {
        let first = |m: &Metadata| {
            let all = m.tags.iter();
            let all = all.filter(|t| t.directory == "IFD0" && t.id == 0x9003);
            all.map(|t| t.value.clone()).collect::<Vec<_>>()
        };
        expect_that!(first(&read(&file).unwrap()), len(eq(said)));
        let new = changed(&file, |u| {
            u.time = TimeChange::Set(at("1986-01-02T03:04:05"))
        });
        let new = new.unwrap();
        expect_that!(first(&new), len(eq(said)));
        let set = Value::Ascii(b"1986:01:02 03:04:05\0".to_vec());
        expect_that!(first(&new), each(eq(&set)));
        expect_eq!(new.taken.unwrap().to_string(), "1986-01-02T03:04:05");
        let digitized = |m: Option<Moment>| m.unwrap().to_string();
        expect_eq!(digitized(new.digitized), "2026-12-31T23:30:00");
        let new = changed(&file, |u| u.time = TimeChange::Shift(3600)).unwrap();
        expect_eq!(new.taken.unwrap().to_string(), "1987-05-06T11:00:00");
        expect_eq!(digitized(new.digitized), "2027-01-01T00:30:00");
    }
}

#[gtest]
fn records_follow_the_clock() {
    let file = file("jpeg", true, TIMES);
    let said = |m: &Metadata| {
        let of = m.sources.iter().find(|(o, _)| *o == Origin::Iptc);
        of.and_then(|(_, e)| Some(e.text(Field::Created)?.to_owned()))
    };
    expect_that!(
        said(&read(&file).unwrap()),
        some(eq("2026-12-31T23:30:00+01:00"))
    );
    let new = changed(&file, |u| u.time = TimeChange::Shift(-86400)).unwrap();
    expect_that!(said(&new), some(eq("2026-12-30T23:30:00+01:00")));
    expect_that!(new.iptc_digest, some(eq(true)));
    let new = changed(&file, |u| u.time = TimeChange::Clear).unwrap();
    expect_that!(said(&new), none());
}

#[gtest]
#[rstest]
fn a_time_is_set_with_its_offset_or_cleared(#[values("jpeg", "png")] kind: &str) {
    let file = file(kind, true, TIMES);
    let new = changed(&file, |u| {
        u.time = TimeChange::Set(at("2025-05-06T07:08:09-03:30"));
    });
    let new = new.unwrap();
    // It has no fraction.
    let to = "2025-05-06T07:08:09-03:30";
    expect_that!(new.taken.unwrap().to_string(), eq(to));
    expect_that!(new.digitized.unwrap().to_string(), eq(to));
    let xmp = new.xmp.unwrap();
    expect_that!(xmp.text(ns::EXIF, "DateTimeOriginal"), some(eq(to)));
    expect_that!(xmp.text(ns::PHOTOSHOP, "DateCreated"), some(eq(to)));
    expect_that!(new.conflicts, is_empty());

    // The offset alone, and one that nobody knows.
    let new = changed(&file, |u| u.offset = Some(-60)).unwrap();
    expect_that!(
        new.taken.unwrap().to_string(),
        eq("2026-12-31T23:30:00.25-01:00")
    );
    let new = changed(&file, |u| {
        u.time = TimeChange::Set(at("2025-05-06T07:08:09"))
    })
    .unwrap();
    expect_that!(new.taken.unwrap().to_string(), eq("2025-05-06T07:08:09"));

    let new = changed(&file, |u| u.time = TimeChange::Clear).unwrap();
    expect_that!((new.taken, new.digitized), eq((None, None)));
    let xmp = new.xmp.unwrap();
    expect_that!(xmp.text(ns::EXIF, "DateTimeOriginal"), none());
    expect_that!(xmp.text(ns::PHOTOSHOP, "DateCreated"), none());
    // A place is not a time.
    expect_that!(new.gps, some(anything()));
    expect_that!(changed(&file, |u| u.offset = Some(1440)), err(anything()));
}

#[gtest]
#[rstest]
fn a_place_is_set_whole(#[values("jpeg", "png")] kind: &str) {
    let file = file(kind, true, TIMES);
    let old = read(&file).unwrap();
    let speed = |m: &Metadata| m.tags.iter().any(|t| t.id == 13);
    expect_true!(speed(&old));
    let mut gps = old.gps.clone().unwrap();
    gps.altitude = Some(-12.5);
    gps.direction = Some(Direction {
        degrees: 271.25,
        magnetic: Some(true),
    });
    (gps.date, gps.time) = (Some("2026-12-31".into()), Some("22:30:01.5".into()));
    gps.fix = Some(true);
    let new = changed(&file, |u| u.gps = GpsChange::Set(gps.clone())).unwrap();
    expect_that!(new.gps, some(eq(&gps)));
    // The place is the same, and so is how fast it was passed.
    expect_true!(speed(&new));
    let xmp = new.xmp.as_ref().unwrap();
    expect_that!(xmp.text(ns::EXIF, "GPSAltitude"), some(eq("12500/1000")));
    expect_that!(xmp.text(ns::EXIF, "GPSAltitudeRef"), some(eq("1")));
    expect_that!(
        xmp.text(ns::EXIF, "GPSTimeStamp"),
        some(eq("2026-12-31T22:30:01.5Z"))
    );
    expect_that!(new.taken, eq(&old.taken));

    let mut south = Gps::default();
    (south.latitude, south.longitude) = (Some(-33.856_8), Some(-70.5));
    let new = changed(&file, |u| u.gps = GpsChange::Set(south.clone())).unwrap();
    let is = new.gps.clone().unwrap();
    expect_that!(is.latitude.unwrap(), near(-33.856_8, 1e-7));
    expect_that!(is.longitude.unwrap(), near(-70.5, 1e-7));
    expect_that!((is.altitude, is.direction, is.date), eq((None, None, None)));
    expect_false!(speed(&new));
    expect_that!(new.conflicts, is_empty());

    // It is another place if only one of the two is.
    for (latitude, longitude) in [(0.0, 0.01), (0.01, 0.0)] {
        let mut beside = old.gps.clone().unwrap();
        beside.latitude = beside.latitude.map(|v| v + latitude);
        beside.longitude = beside.longitude.map(|v| v + longitude);
        let new = changed(&file, |u| u.gps = GpsChange::Set(beside)).unwrap();
        expect_false!(speed(&new));
    }

    let new = changed(&file, |u| u.gps = GpsChange::Clear).unwrap();
    expect_that!(new.gps, none());
    expect_that!(new.editorial.get(Field::Position), none());
    for bad in [
        (Some(91.0), Some(0.0)),
        (Some(0.0), Some(181.0)),
        (Some(1.0), None),
        (Some(f64::NAN), Some(1.0)),
    ] {
        let mut gps = Gps::default();
        (gps.latitude, gps.longitude) = bad;
        expect_that!(
            changed(&file, |u| u.gps = GpsChange::Set(gps)),
            err(anything())
        );
    }
}

/// A place that XMP's change moves is moved in EXIF too, or the two would say different things.
#[gtest]
fn a_position_changed_in_xmp_is_changed_in_exif() {
    let file = file("jpeg", true, TIMES);
    let say = |point: Option<(f64, f64)>| {
        let out = updated(
            &file,
            |xmp| {
                let mut said = super::super::Editorial::from_xmp(xmp);
                match point {
                    Some((a, b)) => said.set(Field::Position, FieldValue::Point(a, b)),
                    None => said.remove(Field::Position),
                }
                said.write_to(xmp)
            },
            Redact::default(),
        );
        read(&out.unwrap()).unwrap()
    };
    let new = say(Some((-1.5, 2.25)));
    expect_that!(new.gps.unwrap().latitude, some(near(-1.5, 1e-7)));
    expect_that!(new.conflicts, is_empty());
    expect_that!(say(None).gps, none());
}

/// EXIF is made where a file has none, and nothing is where nothing is asked for.
#[gtest]
fn a_file_without_exif_gets_some() {
    let plain = crate::codecs::jpeg_strips::tests::jpeg(16, 8, true, 0, 7);
    let same = updated(&plain, |_| Ok(()), Redact::default()).unwrap();
    expect_true!(same == plain);
    let new = changed(&plain, |u| {
        u.time = TimeChange::Set(at("2025-05-06T07:08:09Z"))
    });
    expect_that!(
        new.unwrap().taken.unwrap().to_string(),
        eq("2025-05-06T07:08:09+00:00")
    );
    // There is nothing to move.
    let new = changed(&plain, |u| u.time = TimeChange::Shift(5)).unwrap();
    expect_that!((new.taken, new.tags.len()), eq((None, 0)));
}

/// A `jumb` box with a description of `kind`.
pub(crate) fn manifest(kind: &[u8; 4]) -> Vec<u8> {
    let about = [&[0, 0, 0, 30][..], b"jumd", kind, &[0; 12], b"\x03c2pa\0"].concat();
    let about = [&(about.len() as u32).to_be_bytes()[..], &about[4..]].concat();
    let data = b"\0\0\0\x0cjson\"by\"";
    let size = (about.len() + data.len() + 8) as u32;
    [&size.to_be_bytes()[..], b"jumb", &about, data].concat()
}

#[gtest]
#[rstest]
fn credentials_are_not_carried_into_a_copy_unasked(#[values("jpeg", "png")] kind: &str) {
    let plain = file(kind, true, TIMES);
    let own = manifest(b"c2pa");
    let signed = |box_: &[u8]| match kind {
        "jpeg" => {
            // In two parts, the second of which has the box's head again.
            let half = box_.len() / 2;
            let first = [b"JP\0\x01\0\0\0\x01", &box_[..half]].concat();
            let second = [b"JP\0\x01\0\0\0\x02", &box_[..8], &box_[half..]].concat();
            let file = with_segment(&plain, 0xEB, &[&second]);
            with_segment(&file, 0xEB, &[&first])
        }
        _ => {
            let mut chunk = Vec::new();
            crate::raster::chunk(&mut chunk, credentials::CHUNK, &[box_]).unwrap();
            [&plain[..33], &chunk, &plain[33..]].concat()
        }
    };
    let file = signed(&own);
    expect_that!(credentials(&plain), none());
    expect_that!(credentials(&file), some(eq(&own)));
    expect_that!(
        updated(&file, |_| Ok(()), Redact::default()),
        err(anything())
    );
    let out = |how| {
        let update = Update {
            credentials: how,
            ..Default::default()
        };
        update.apply(&file, |_| Ok(())).unwrap()
    };
    expect_that!(credentials(&out(CredentialsChange::Remove)), none());
    expect_that!(credentials(&out(CredentialsChange::Keep)), some(eq(&own)));
    // Who signed it is not to be told either.
    let clean = updated(&file, |_| Ok(()), Redact::ALL).unwrap();
    expect_that!(credentials(&clean), none());
    if kind == "jpeg" {
        // Boxes of other things are no credentials, and stay.
        let other = signed(&manifest(b"json"));
        expect_that!(credentials(&other), none());
        let kept = updated(&other, |_| Ok(()), Redact::default()).unwrap();
        expect_true!(crate::metadata::tests::holds(&kept, "jumd"));
    }
}

#[gtest]
fn a_dng_is_told_when_and_where() {
    // Its EXIF directory has room for no more, and it has no GPS.
    let main = |a| [text(0x010F, "Maker"), Entry(EXIF_IFD, 4, vec![a])];
    let at_exif = 8 + directory(8, &main(0)).len();
    let own = directory(at_exif, &[text(0x9003, "2026:12:31 23:30:00")]);
    let small = [
        b"II*\0\x08\0\0\0",
        &directory(8, &main(at_exif as u32))[..],
        &own,
    ]
    .concat();
    let mut patch = super::super::update::Patch::new(&small).unwrap();
    let mut update = Update {
        time: TimeChange::Shift(3600),
        offset: Some(60),
        ..Default::default()
    };
    let mut gps = Gps::default();
    (gps.latitude, gps.longitude) = (Some(1.0), Some(2.0));
    update.gps = GpsChange::Set(gps);
    let revision = update.revision(&small).unwrap();
    super::super::update::revise(&mut patch, &revision).unwrap();
    let new = read(&patch.bytes).unwrap();
    expect_that!(
        new.taken.unwrap().to_string(),
        eq("2027-01-01T00:30:00+01:00")
    );
    expect_that!(new.gps.unwrap().longitude, some(near(2.0, 1e-9)));
}
