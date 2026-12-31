//! What goes along with an exported picture, tag by tag.

use super::super::Gps;
use super::*;
use crate::metadata::xmp::Property;
use crate::tiff::write::Held;
use googletest::prelude::*;
use std::collections::BTreeMap;

const SIZE: Rendered = Rendered {
    regions: None,
    size: (30, 20),
    srgb: true,
    raw: false,
};

/// The values of a directory, and of those in it by their tag.
fn values(d: &Directory) -> BTreeMap<u16, Value> {
    let of = d.0.iter().filter_map(|(id, held)| match held {
        Held::Values(v) => Some((*id, v.clone())),
        _ => None,
    });
    of.collect()
}

fn inner(d: &Directory, tag: u16) -> Option<BTreeMap<u16, Value>> {
    match d.0.get(&tag)? {
        Held::Directories(all) => Some(values(&all[0])),
        _ => None,
    }
}

fn tag(directory: &str, namespace: Namespace, id: u32, value: Value) -> Tag {
    Tag {
        directory: directory.to_owned(),
        namespace,
        id,
        name: None,
        kind: 0,
        count: 1,
        value,
        offset: 0,
    }
}

fn ascii(s: &str) -> Value {
    Value::Ascii([s.as_bytes(), b"\0"].concat())
}

fn bytes(n: usize) -> Value {
    Value::Undefined(vec![7; n])
}

#[gtest]
fn an_exposure_is_one_over_a_whole_number_where_it_can_be() {
    for (v, is) in [
        (0.001, (1, 1000)),
        (1.0 / 249.9, (1, 250)),
        (0.25, (1, 4)),
        (0.29, (2900, 10_000)), // near a quarter and a third, but neither
        (1.0 / 4.03, (2481, 10_000)),
        (1.0 / 4.01, (1, 4)),
        (0.3, (3000, 10_000)),
        (1.0 / 3.0, (3333, 10_000)),
        (2.5, (25_000, 10_000)),
    ] {
        expect_that!(fraction(v), eq(is), "{v}");
    }
}

/// Every picture has these, whatever else is known.
#[gtest]
fn exif_has_what_it_must() {
    let blank = Metadata::default();
    let (main, xmp) = blank.carried(Keep::All, Redact::default(), SIZE).unwrap();
    expect_that!(xmp, none());
    let v = values(&main);
    expect_that!(v[&0x011A], eq(&Value::Rational(vec![(72, 1)])));
    expect_that!(v[&0x011B], eq(&Value::Rational(vec![(72, 1)])));
    expect_that!(v[&0x0128], eq(&Value::Short(vec![2])));
    expect_that!(v[&ORIENTATION], eq(&Value::Short(vec![1])));
    let exif = inner(&main, EXIF_IFD).unwrap();
    expect_that!(exif[&COLOR_SPACE], eq(&Value::Short(vec![1])));
    expect_that!(exif[&PIXEL_X], eq(&Value::Long(vec![30])));
    expect_that!(exif[&PIXEL_Y], eq(&Value::Long(vec![20])));
    expect_true!(inner(&main, GPS_IFD).is_none());
    let (main, _) = blank
        .carried(Keep::Nothing, Redact::default(), SIZE)
        .unwrap();
    expect_true!(main.0.is_empty());
}

/// The file's own tags count before the summary, unless blank, and only those that still hold.
#[gtest]
fn tags_go_along_that_still_hold() {
    let mut m = Metadata::default();
    m.shot.make = Some("Summary".into());
    m.shot.model = Some("Found elsewhere".into());
    m.shot.shutter = Some(0.0);
    m.shot.aperture = Some(f64::INFINITY);
    m.shot.iso = Some(65535);
    m.focal_length = Some(50.0);
    m.body_serial = Some("12345".into());
    let exif = "IFD0/Exif";
    m.tags = vec![
        tag("IFD0", Namespace::Tiff, 0x010F, ascii("First")),
        tag("IFD1", Namespace::Tiff, 0x010F, ascii("Preview's")),
        tag("IFD0", Namespace::Tiff, 0x0110, ascii("  ")),
        tag(
            "IFD0",
            Namespace::Tiff,
            0x829A,
            Value::Rational(vec![(1, 9)]),
        ),
        tag(exif, Namespace::Tiff, 0x829A, Value::Rational(vec![(1, 8)])),
        tag(
            exif,
            Namespace::Maker(super::super::Vendor::Canon),
            0x9207,
            bytes(2),
        ),
        tag(exif, Namespace::Tiff, 0x9208, bytes(0)),
        tag(exif, Namespace::Tiff, 0x9209, bytes(LONGEST)),
        tag(exif, Namespace::Tiff, 0x9205, bytes(LONGEST + 1)),
        tag(
            exif,
            Namespace::Tiff,
            0x9286,
            Value::Undefined(b"UNICODE\0a\0".to_vec()),
        ),
        tag(exif, Namespace::Tiff, 0xA420, ascii("unique")),
        tag(exif, Namespace::Tiff, 0x927C, bytes(3)),
        tag(exif, Namespace::Tiff, 0x1_829A, bytes(3)),
    ];
    let of = |m: &Metadata, redact| {
        let (main, _) = m.carried(Keep::All, redact, SIZE).unwrap();
        (values(&main), inner(&main, EXIF_IFD).unwrap())
    };
    let (main, exif) = of(&m, Redact::default());
    expect_that!(main[&0x010F], eq(&ascii("First")));
    expect_that!(main[&0x0110], eq(&ascii("Found elsewhere")));
    expect_that!(exif[&0x829A], eq(&Value::Rational(vec![(1, 8)])));
    expect_that!(exif[&0x920A], eq(&Value::Rational(vec![(500_000, 10_000)])));
    expect_that!(exif[&0x8827], eq(&Value::Short(vec![65535])));
    expect_that!(exif[&0x9209], eq(&bytes(LONGEST)));
    expect_that!(exif[&0xA420], eq(&ascii("unique")));
    expect_that!(exif[&0xA431], eq(&ascii("12345")));
    for none in [0x829D, 0x9205, 0x9207, 0x9208, 0x9286, 0x927C, 0x8832] {
        expect_false!(exif.contains_key(&none), "{none:#x}");
    }
    let camera = Redact {
        identifiers: true,
        ..Redact::default()
    };
    let (_, exif) = of(&m, camera);
    expect_false!(exif.contains_key(&0xA420) || exif.contains_key(&0xA431));
    expect_that!(exif[&0x829A], eq(&Value::Rational(vec![(1, 8)])));
    m.shot.iso = Some(65536);
    let (_, exif) = of(&m, Redact::default());
    expect_that!(exif[&0x8832], eq(&Value::Long(vec![65536])));
    expect_that!(exif[&0x8827], eq(&Value::Short(vec![65535])));
    expect_that!(exif[&0x8830], eq(&Value::Short(vec![2])));
}

/// The file's own tags of a place stay to the bit, unless people have moved it since.
#[gtest]
fn a_place_is_the_files_unless_it_was_moved() {
    let third = Value::Rational(vec![(10, 1), (0, 1), (0, 1)]);
    let mut m = Metadata {
        gps: Some(Gps {
            latitude: Some(10.0),
            longitude: Some(-20.0),
            ..Gps::default()
        }),
        ..Metadata::default()
    };
    m.tags = vec![
        tag("IFD0/GPS", Namespace::Gps, 0, bytes(4)),
        tag("IFD0/GPS", Namespace::Gps, 2, third.clone()),
        tag("IFD0/GPS", Namespace::Gps, 0x1B, bytes(LONGEST)),
        tag("IFD0/GPS", Namespace::Gps, 0x1C, bytes(LONGEST + 1)),
        tag("IFD0/GPS", Namespace::Gps, 0x20, bytes(1)),
        tag("IFD0", Namespace::Tiff, 0x10, bytes(1)),
    ];
    let at = |m: &Metadata, north, east, redact, keep| {
        let mut m = m.clone();
        m.editorial
            .set(Field::Position, FieldValue::Point(north, east));
        let (main, _) = m.carried(keep, redact, SIZE).unwrap();
        inner(&main, GPS_IFD)
    };
    let (all, whole) = (Keep::All, Redact::default());
    let same = at(&m, 10.000_001, -20.000_001, whole, all).unwrap();
    expect_that!(same[&2], eq(&third));
    expect_that!(
        same.keys().copied().collect::<Vec<_>>(),
        eq(&vec![0, 2, 0x1B])
    );
    expect_that!(same[&0], eq(&Value::Byte(vec![2, 3, 0, 0])));
    for (north, east) in [(10.001, -20.0), (10.0, -20.001), (9.999, -20.0)] {
        let moved = at(&m, north, east, whole, all).unwrap();
        expect_that!(moved[&2], not(eq(&third)));
        expect_that!(
            moved.keys().copied().collect::<Vec<_>>(),
            eq(&vec![0, 1, 2, 3, 4])
        );
    }
    let signs = |north, east| {
        let gps = at(&m, north, east, whole, all).unwrap();
        (gps[&1].clone(), gps[&3].clone())
    };
    expect_that!(signs(0.0, 0.0), eq(&(ascii("N"), ascii("E"))));
    expect_that!(signs(-1.0, -1.0), eq(&(ascii("S"), ascii("W"))));
    // As far as a place may be off and be the same.
    let mut equator = m.clone();
    equator.gps.as_mut().unwrap().latitude = Some(0.0);
    let same = at(&equator, 1e-5, -20.0, whole, all).unwrap();
    expect_that!(same[&2], eq(&third));
    // The file's tags say no place that reads: what people say counts.
    let mut unread = m.clone();
    unread.gps = None;
    expect_that!(at(&unread, 10.0, -20.0, whole, all).unwrap().len(), eq(5));
    let mut silent = m.clone();
    silent.tags.clear();
    expect_that!(at(&silent, 10.0, -20.0, whole, all).unwrap().len(), eq(5));
    let place = Redact {
        location: true,
        identifiers: false,
    };
    expect_that!(at(&m, 1.0, 1.0, place, all), none());
    expect_that!(at(&m, 1.0, 1.0, whole, Keep::Rights), none());
    // The version alone is no place.
    m.tags.truncate(1);
    let (main, _) = m.carried(all, whole, SIZE).unwrap();
    expect_that!(inner(&main, GPS_IFD), none());
}

/// A program's settings are of use only with a raw picture, and what is unknown never goes.
#[gtest]
fn properties_go_along_that_still_hold() {
    let mut xmp = Xmp::default();
    for (space, name) in [
        (ns::CAMERA_RAW, "Exposure2012"),
        (ns::FCS_RAW, "Settings"),
        (ns::DC, "source"),
        (ns::TIFF, "Orientation"),
        ("urn:mine", "a"),
    ] {
        xmp.set(Property::text(space, name, "1"));
    }
    let m = Metadata {
        xmp: Some(xmp),
        ..Metadata::default()
    };
    let names = |raw| {
        let to = Rendered { raw, ..SIZE };
        let packet = m
            .carried(Keep::All, Redact::default(), to)
            .unwrap()
            .1
            .unwrap();
        let back = Xmp::parse(packet.as_bytes()).unwrap().properties;
        let mut names: Vec<_> = back.into_iter().map(|p| p.name).collect();
        names.sort();
        names
    };
    expect_that!(names(false), eq(&vec!["source"]));
    expect_that!(names(true), eq(&vec!["Exposure2012", "Settings", "source"]));
}

/// No time is no exposure; and a place that was read elsewhere than in EXIF is written.
#[gtest]
fn what_is_known_without_a_tag_goes_along_if_it_can_be_so() {
    let mut m = Metadata::default();
    let exif = |m: &Metadata| {
        let (main, _) = m.carried(Keep::All, Redact::default(), SIZE).unwrap();
        inner(&main, EXIF_IFD).unwrap_or_default()
    };
    for (seconds, there) in [(0.0, false), (0.5, true), (-1.0, false), (f32::NAN, false)] {
        m.shot.shutter = Some(seconds.into());
        expect_that!(exif(&m).contains_key(&0x829A), eq(there), "{seconds}");
    }
    m.gps = Some(Gps {
        latitude: Some(10.0),
        longitude: Some(-20.0),
        ..Gps::default()
    });
    m.tags = vec![tag("IFD0", Namespace::Tiff, 0x10, bytes(1))];
    m.editorial
        .set(Field::Position, FieldValue::Point(10.0, -20.0));
    let (main, _) = m.carried(Keep::All, Redact::default(), SIZE).unwrap();
    expect_that!(inner(&main, GPS_IFD).unwrap().len(), eq(5));
}
