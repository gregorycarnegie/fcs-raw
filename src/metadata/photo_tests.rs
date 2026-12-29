//! EXIF's fields and the ways of saying them.

use super::containers::tiff;
use super::photo::minutes;
use super::photo::{IPTC_RECORDS, XMP_PACKET};
use super::tests::{directory, text};
use super::xmp::{Property, ns};
use super::*;
use crate::camera::{MAKE, MODEL};
use crate::dng::tests::Field as Entry;
use googletest::prelude::*;

fn short(tag: u16, v: u32) -> Entry {
    Entry(tag, 3, vec![v])
}

/// A program tells a folder's photos from its other files by this.
#[rstest::rstest]
#[case::nothing(b"")]
#[case::text(b"not a photo")]
#[case::a_png(b"\x89PNG\r\n\x1A\n\0\0\0\rIHDR")]
fn what_is_no_photo_is_refused(#[case] bytes: &[u8]) {
    assert!(matches!(read(bytes), Err(crate::Error::Unrecognized(_))));
    let streamed = read_from(std::io::Cursor::new(bytes));
    assert!(matches!(streamed, Err(crate::Error::Unrecognized(_))));
}

/// What a file of those tags says.
fn says(main: &[Entry], exif: &[Entry], gps: &[Entry]) -> Metadata {
    read(&tiff(main, exif, gps)).unwrap()
}

/// EXIF's bits: 0 for the light, 1 and 2 for its return, 3 and 4 for the mode, 5 for no flash
/// and 6 for red eyes.
#[gtest]
fn a_flash_is_told_by_its_bits() {
    let of = |bits| {
        let f = Flash(bits);
        (
            f.fired(),
            f.returned(),
            f.automatic(),
            f.present(),
            f.red_eye(),
        )
    };
    expect_that!(of(0), eq((false, None, None, true, false)));
    expect_that!(of(0b1), eq((true, None, None, true, false)));
    expect_that!(of(0b10), eq((false, None, None, true, false)));
    expect_that!(of(0b101), eq((true, Some(false), None, true, false)));
    expect_that!(of(0b111), eq((true, Some(true), None, true, false)));
    expect_that!(of(0b1000), eq((false, None, Some(false), true, false)));
    expect_that!(of(0b10000), eq((false, None, Some(false), true, false)));
    expect_that!(of(0b11001), eq((true, None, Some(true), true, false)));
    expect_that!(of(0b100000), eq((false, None, None, false, false)));
    expect_that!(of(0b1000001), eq((true, None, None, true, true)));
}

#[gtest]
fn every_field_comes_from_its_tag() {
    let main = [
        text(MAKE, "Acme"),
        text(MODEL, "One"),
        text(0x010E, "A caption"),
        text(0x0131, "1.2"),
        text(0x0132, "2026:12:29 10:00:00"),
        text(0x013B, "Ann; Bo"),
        text(0x8298, "All mine"),
        short(0x4746, 4),
        // Windows's own title and keywords, in UTF-16.
        Entry(0x9C9B, 1, vec![84, 0, 0, 0]),
        Entry(0x9C9E, 1, vec![97, 0, 59, 0, 98, 0, 0, 0]),
    ];
    let exif = [
        text(0x9003, "2026:12:27 12:34:56"),
        text(0x9004, "2026:12:28 12:34:56"),
        text(0x9291, "25"),
        text(0x9292, "7x"),
        text(0x9011, "+05:30"),
        text(0x9012, "-03:30"),
        text(0x9010, "Z"),
        Entry(0x920A, 5, vec![50, 1]),
        short(0xA405, 75),
        Entry(0x9204, 10, vec![-2i32 as u32, 3]),
        short(0x8822, 3),
        short(0x9207, 5),
        short(0x9209, 0x19),
        short(0xA403, 1),
        Entry(0x9206, 5, vec![5, 2]),
        text(0xA431, "BODY1"),
        text(0xA435, "LENS1"),
    ];
    let m = says(&main, &exif, &[]);
    expect_that!(
        (m.focal_length, m.focal_length_35mm),
        eq((Some(50.0), Some(75.0)))
    );
    expect_that!(m.exposure_bias, some(near(-2.0 / 3.0, 1e-9)));
    expect_that!(m.program, some(eq(ExposureProgram::AperturePriority)));
    expect_that!(m.metering, some(eq(Metering::Pattern)));
    expect_that!(m.flash, some(eq(Flash(0x19))));
    expect_that!(m.white_balance, some(eq(BalanceMode::Manual)));
    expect_that!(m.subject_distance, some(eq(Distance::Metres(2.5))));
    let shown = |t: &Option<Moment>| t.as_ref().unwrap().to_string();
    expect_that!(shown(&m.taken), eq("2026-12-27T12:34:56.25+05:30"));
    // A fraction that is no number says nothing.
    expect_that!(shown(&m.digitized), eq("2026-12-28T12:34:56-03:30"));
    expect_that!(shown(&m.modified), eq("2026-12-29T10:00:00+00:00"));
    expect_that!(m.artist.as_deref(), some(eq("Ann; Bo")));
    expect_that!(m.copyright.as_deref(), some(eq("All mine")));
    expect_that!(m.description.as_deref(), some(eq("A caption")));
    expect_that!(m.software.as_deref(), some(eq("1.2")));
    expect_that!(m.body_serial.as_deref(), some(eq("BODY1")));
    expect_that!(m.lens_serial.as_deref(), some(eq("LENS1")));
    let e = &m.editorial;
    expect_that!(e.text(Field::Title), some(eq("T")));
    expect_that!(e.text(Field::Caption), some(eq("A caption")));
    expect_that!(e.text(Field::Rights), some(eq("All mine")));
    expect_that!(e.list(Field::Creators), eq(&vec!["Ann", "Bo"]));
    expect_that!(e.list(Field::Keywords), eq(&vec!["a", "b"]));
    expect_that!(e.number(Field::Rating), some(eq(4)));
    expect_that!(
        e.text(Field::Created),
        some(eq("2026-12-27T12:34:56.25+05:30"))
    );
}

#[gtest]
fn values_that_say_nothing_are_not_given() {
    let exif = [
        text(0x9003, "2026:12:27 12:34:56"),
        Entry(0x920A, 5, vec![0, 1]),
        short(0xA405, 0),
        Entry(0x9204, 10, vec![100, 1]),
        short(0x8822, 0),
        short(0x9207, 0),
        short(0xA403, 2),
        text(0xA435, "0000"),
    ];
    let m = says(&[short(0x4746, 9)], &exif, &[]);
    expect_that!(
        (m.focal_length, m.focal_length_35mm, m.exposure_bias),
        eq((None, None, None))
    );
    expect_that!(
        (m.program, m.metering, m.white_balance),
        eq((None, None, None))
    );
    expect_that!((&m.lens_serial, &m.gps), eq((&None, &None)));
    expect_that!(m.editorial.number(Field::Rating), none());
    let numbers = |v: u32| {
        let m = says(
            &[],
            &[short(0x8822, v), short(0x9207, v), short(0xA403, v)],
            &[],
        );
        (m.program, m.metering, m.white_balance)
    };
    use ExposureProgram as P;
    expect_that!(
        numbers(1),
        eq((
            Some(P::Manual),
            Some(Metering::Average),
            Some(BalanceMode::Manual)
        ))
    );
    expect_that!(
        numbers(77),
        eq((Some(P::Other(77)), Some(Metering::Other(77)), None))
    );
    expect_that!(
        says(&[], &[short(0xA403, 0)], &[]).white_balance,
        some(eq(BalanceMode::Auto))
    );
    let distance = |a, b| says(&[], &[Entry(0x9206, 5, vec![a, b])], &[]).subject_distance;
    expect_that!((distance(0, 1), distance(1, 0)), eq((None, None)));
    expect_that!(distance(u32::MAX, 1), some(eq(Distance::Infinity)));
}

/// TIFF/EP gives the offset in whole hours.
#[gtest]
fn offsets_are_read_in_each_form() {
    for (text, want) in [
        ("Z", Some(0)),
        (" +01:00 ", Some(60)),
        ("-09:45", Some(-585)),
        ("+14:59", Some(899)),
        ("+15:00", None),
        ("+01:60", None),
        ("01:00", None),
        ("+0100", None),
        ("", None),
    ] {
        expect_that!(minutes(text), eq(want), "{text}");
    }
    let taken = |hours: i32| {
        let exif = [
            text(0x9003, "2026:12:27 12:34:56"),
            Entry(0x882A, 9, vec![hours as u32]),
        ];
        says(&[], &exif, &[]).taken.unwrap().offset
    };
    expect_that!(
        (taken(-5), taken(14), taken(15)),
        eq((Some(-300), Some(840), None))
    );
}

fn place(letters: [&str; 2], degrees: [u32; 2]) -> Vec<Entry> {
    vec![
        text(1, letters[0]),
        Entry(2, 5, vec![degrees[0], 1, 30, 1, 36, 1]),
        text(3, letters[1]),
        Entry(4, 5, vec![degrees[1], 1, 15, 1, 0, 1]),
    ]
}

#[gtest]
fn a_place_is_read_with_its_sides() {
    let at = |letters, degrees| {
        let gps = says(&[], &[], &place(letters, degrees))
            .gps
            .unwrap_or_default();
        (gps.latitude, gps.longitude)
    };
    expect_that!(at(["N", "E"], [51, 7]), eq((Some(51.51), Some(7.25))));
    expect_that!(at(["S", "w"], [51, 7]), eq((Some(-51.51), Some(-7.25))));
    // Past a pole, and without a letter.
    expect_that!(at(["N", "E"], [90, 180]), eq((None, None)));
    expect_that!(at(["?", "E"], [51, 7]), eq((None, Some(7.25))));
    expect_that!(at(["N", "?"], [51, 7]), eq((Some(51.51), None)));
    expect_that!(at(["X", "X"], [51, 7]), eq((None, None)));

    let full = [
        text(0x09, "A"),
        short(0x05, 1),
        Entry(0x06, 5, vec![25, 2]),
        text(0x10, "M"),
        Entry(0x11, 5, vec![270, 1]),
        Entry(0x07, 5, vec![9, 1, 5, 1, 725, 100]),
        text(0x1D, "2026:12:27"),
    ];
    let m = says(&[], &[], &[&place(["N", "E"], [51, 7])[..], &full].concat());
    expect_that!(
        m.editorial.get(Field::Position),
        some(eq(&FieldValue::Point(51.51, 7.25)))
    );
    let gps = m.gps.unwrap();
    expect_that!((gps.fix, gps.altitude), eq((Some(true), Some(-12.5))));
    let direction = gps.direction.unwrap();
    expect_that!(
        (direction.degrees, direction.magnetic),
        eq((270.0, Some(true)))
    );
    expect_that!(gps.date.as_deref(), some(eq("2026-12-27")));
    expect_that!(gps.time.as_deref(), some(eq("09:05:07.25")));

    // Without a fix it may be where the camera last was, which nobody says it is.
    let lost = says(
        &[],
        &[],
        &[&place(["N", "E"], [51, 7])[..], &[text(0x09, "V")]].concat(),
    );
    expect_that!(lost.editorial.get(Field::Position), none());
    let height = |side: u32| {
        let gps = [short(0x05, side), Entry(0x06, 5, vec![5, 1])];
        says(&[], &[], &gps).gps.unwrap().altitude
    };
    expect_that!(
        (height(0), height(3), height(2)),
        eq((Some(5.0), Some(-5.0), Some(5.0)))
    );
}

/// Receivers that were never set give the epoch, and times that are none.
#[gtest]
fn a_time_needs_a_date_and_to_be_one() {
    let time = |h, m, s, date: &str| {
        let clock = Entry(0x07, 5, vec![h, 1, m, 1, s, 1]);
        let gps = [
            clock,
            text(0x1D, date),
            text(0x09, "A"),
            text(1, "N"),
            Entry(2, 5, vec![1, 1]),
        ];
        says(&[], &[], &gps).gps.unwrap().time
    };
    expect_that!(
        time(23, 59, 60, "2026:12:27").as_deref(),
        some(eq("23:59:60"))
    );
    expect_that!(time(24, 0, 0, "2026:12:27"), none());
    expect_that!(time(0, 60, 0, "2026:12:27"), none());
    expect_that!(time(0, 0, 61, "2026:12:27"), none());
    expect_that!(time(1, 2, 3, "1970:01:01"), none());
}

/// A sidecar given later takes the place of the one before.
#[gtest]
fn the_last_sidecar_counts() {
    let mut m = says(&[text(0x010E, "Old")], &[], &[]);
    let sidecar = |label: &str| {
        let mut xmp = Xmp::default();
        let mut said = Editorial::default();
        said.set(Field::Caption, label);
        said.write_to(&mut xmp).unwrap();
        xmp
    };
    m.add_sidecar(&sidecar("One"));
    m.add_sidecar(&sidecar("Two"));
    expect_that!(m.editorial.text(Field::Caption), some(eq("Two")));
    let origins: Vec<_> = m.sources.iter().map(|s| s.0).collect();
    expect_that!(origins, eq(&vec![Origin::Sidecar, Origin::Exif]));
}

/// XMP writes EXIF's numbers as fractions.
#[gtest]
fn fractions_are_read_as_numbers() {
    for (text, want) in [
        ("48/6", Some(8.0)),
        ("2.8", Some(2.8)),
        (" 1 / 4 ", Some(0.25)),
        ("1/0", None),
        ("f/4", None),
    ] {
        expect_that!(ratio(text), eq(want), "{text}");
    }
}

/// Every type a tag can have, in both byte orders, and how many bytes each takes.
#[gtest]
fn values_keep_their_types() {
    let wide = 0x3FF0_1234_5678_9ABCu64;
    for little in [true, false] {
        let two = |v: u16| {
            if little {
                v.to_le_bytes()
            } else {
                v.to_be_bytes()
            }
        };
        let four = |v: u32| {
            if little {
                v.to_le_bytes()
            } else {
                v.to_be_bytes()
            }
        };
        let eight = |v: u64| {
            if little {
                v.to_le_bytes()
            } else {
                v.to_be_bytes()
            }
        };
        let one = |tag: u16, kind: u16, count: u32, data: &[u8]| {
            let mut field = data.to_vec();
            field.resize(4, 0);
            [&two(tag)[..], &two(kind), &four(count), &field].concat()
        };
        let n = 7;
        let at = 8 + 2 + n * 12 + 4;
        let entries = [
            one(1, 6, 3, &[0xFF, 2, 0x80]),
            one(2, 8, 2, &[two(0xFFFE), two(3)].concat()),
            one(3, 9, 1, &four(-70_000i32 as u32)),
            one(4, 11, 1, &four(1.5f32.to_bits())),
            one(5, 12, 1, &four(at as u32)),
            one(6, 4, 1, &four(9)),
            one(7, 3, 2, &[two(5), two(6)].concat()),
        ];
        let magic = if little { b"II" } else { b"MM" };
        let head = [&magic[..], &two(42), &four(8), &two(n as u16)].concat();
        let file = [head, entries.concat(), vec![0; 4], eight(wide).to_vec()].concat();
        let tags = read(&file).unwrap().tags;
        let values: Vec<&Value> = tags.iter().map(|t| &t.value).collect();
        let want = [
            (Value::SignedByte(vec![-1, 2, -128]), 3),
            (Value::SignedShort(vec![-2, 3]), 4),
            (Value::SignedLong(vec![-70_000]), 4),
            (Value::Float(vec![1.5]), 4),
            (Value::Double(vec![f64::from_bits(wide)]), 8),
            (Value::Long(vec![9]), 4),
            (Value::Short(vec![5, 6]), 4),
        ];
        expect_that!(values.len(), eq(want.len()));
        for (got, (value, len)) in values.into_iter().zip(&want) {
            expect_that!(got, eq(value));
            expect_that!(got.len(), eq(*len));
        }
    }
    let pairs = [(0xEEEE, 5, 1), (0xEEEF, 10, u32::MAX)];
    let pairs = pairs.map(|(tag, kind, first)| Entry(tag, kind, vec![first, 4, 3, 2, 1, 1]));
    let tags = says(&pairs, &[], &[]).tags;
    let of = |id| {
        let tag = tags.iter().find(|t| t.id == id).unwrap();
        (tag.value.len(), tag.numbers())
    };
    expect_that!(of(0xEEEE), eq(&(24, Some(vec![0.25, 1.5, 1.0]))));
    expect_that!(of(0xEEEF), eq(&(24, Some(vec![-0.25, 1.5, 1.0]))));
}

/// The picture's own directory counts before a thumbnail's, and records need no blocks around.
#[gtest]
fn what_is_said_of_the_picture_counts() {
    let packet = |rating: &str| {
        let mut xmp = Xmp::default();
        xmp.set(Property::text(ns::XMP, "Rating", rating));
        let packet = xmp.to_packet().unwrap();
        Entry(XMP_PACKET, 1, packet.bytes().map(u32::from).collect())
    };
    let record = iptc::tests::record(2, 120, b"Sea");
    let records = iptc::updated(&[], &iptc::editorial(&[record]));
    let records = Entry(
        IPTC_RECORDS,
        7,
        records.into_iter().map(u32::from).collect(),
    );
    let mut file = tiff(&[packet("4"), records], &[], &[]);
    let entries = usize::from(u16::from_le_bytes([file[8], file[9]]));
    let at = file.len() as u32;
    file[10 + entries * 12..][..4].copy_from_slice(&at.to_le_bytes());
    file.extend(directory(file.len(), &[packet("1")]));
    let m = read(&file).unwrap();
    expect_that!(m.editorial.number(Field::Rating), some(eq(4)));
    expect_that!(m.editorial.text(Field::Caption), some(eq("Sea")));
}

/// A length of nothing is one that was not known.
#[gtest]
fn xmp_gives_the_focal_length_where_exif_does_not() {
    let of = |length: &str| {
        let mut xmp = Xmp::default();
        xmp.set(Property::text(ns::EXIF, "FocalLength", length));
        let packet = xmp.to_packet().unwrap();
        let packet = packet.bytes().map(u32::from).collect();
        says(&[Entry(XMP_PACKET, 1, packet)], &[], &[]).focal_length
    };
    expect_that!(of("50/1"), some(eq(50.0)));
    expect_that!(of("0/1"), none());
}

/// A Phase One's own directory has numbers for what the camera did not know.
#[gtest]
fn a_phase_one_tells_only_what_it_knows() {
    let of = |focal: f32, bias: f32| {
        let mut file = b"II*\0\0\0\0\0IIIICwaR".to_vec();
        for v in [
            12,
            2,
            0,
            0x0403,
            2,
            4,
            focal.to_bits(),
            0x0402,
            2,
            4,
            bias.to_bits(),
        ] {
            file.extend(u32::to_le_bytes(v));
        }
        let m = read(&file).unwrap();
        (m.focal_length, m.exposure_bias)
    };
    expect_that!(of(80.0, -1.5), eq((Some(80.0), Some(-1.5))));
    expect_that!(of(0.0, 99.0), eq((None, Some(99.0))));
    expect_that!(of(-1.0, 100.0), eq((None, None)));
    expect_that!(of(f32::INFINITY, -100.0), eq((None, None)));
}
