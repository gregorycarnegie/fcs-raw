//! Tags of every type, and whose maker note is whose.

use super::*;
use crate::dng::tests::Field as Entry;
use crate::metadata::tests::{camera_with, directory, text};
use googletest::prelude::*;
use rstest::rstest;

fn read(file: &[u8]) -> Vec<Tag> {
    crate::metadata::read(file).unwrap().tags
}

#[gtest]
fn a_value_is_as_long_as_its_type_says() {
    let three = [
        (Value::Byte(vec![0; 3]), 3),
        (Value::Ascii(vec![0; 3]), 3),
        (Value::Undefined(vec![0; 3]), 3),
        (Value::SignedByte(vec![0; 3]), 3),
        (Value::Short(vec![0; 3]), 6),
        (Value::SignedShort(vec![0; 3]), 6),
        (Value::Long(vec![0; 3]), 12),
        (Value::SignedLong(vec![0; 3]), 12),
        (Value::Float(vec![0.0; 3]), 12),
        (Value::Rational(vec![(0, 0); 3]), 24),
        (Value::SignedRational(vec![(0, 0); 3]), 24),
        (Value::Double(vec![0.0; 3]), 24),
        (Value::Unread, 0),
    ];
    for (value, len) in three {
        expect_that!(value.len(), eq(len), "{value:?}");
    }
}

/// Eight bytes as two values of each type, in both byte orders.
#[gtest]
fn every_type_is_read_in_either_order() {
    // -2 and 3, of as many bytes as each has.
    let file = |little: bool, kind: u16, count: u32, data: &[u8]| {
        let n16 = |v: u16| {
            if little {
                v.to_le_bytes()
            } else {
                v.to_be_bytes()
            }
        };
        let n32 = |v: u32| {
            if little {
                v.to_le_bytes()
            } else {
                v.to_be_bytes()
            }
        };
        let mark: &[u8] = if little { b"II" } else { b"MM" };
        let mut value = if data.len() > 4 {
            n32(26).to_vec()
        } else {
            data.to_vec()
        };
        value.resize(4, 0);
        let parts: [&[u8]; 9] = [
            mark,
            &n16(42),
            &n32(8),
            &n16(1),
            &n16(0xC000),
            &n16(kind),
            &n32(count),
            &value,
            &[0; 4],
        ];
        [&parts.concat()[..], data].concat()
    };
    for little in [true, false] {
        let turned = |mut bytes: Vec<u8>, width: usize| {
            if !little {
                bytes.chunks_mut(width).for_each(<[u8]>::reverse);
            }
            bytes
        };
        let i16s = turned([(-2i16).to_le_bytes(), 3i16.to_le_bytes()].concat(), 2);
        let i32s = turned([(-2i32).to_le_bytes(), 3i32.to_le_bytes()].concat(), 4);
        let f32s = turned([(-0.5f32).to_le_bytes(), 3f32.to_le_bytes()].concat(), 4);
        let f64s = turned([(-0.1f64).to_le_bytes(), 3e9f64.to_le_bytes()].concat(), 8);
        for (kind, count, data, value, numbers) in [
            (
                6,
                2,
                vec![0xFE, 3],
                Value::SignedByte(vec![-2, 3]),
                vec![-2.0, 3.0],
            ),
            (8, 2, i16s, Value::SignedShort(vec![-2, 3]), vec![-2.0, 3.0]),
            (
                9,
                2,
                i32s.clone(),
                Value::SignedLong(vec![-2, 3]),
                vec![-2.0, 3.0],
            ),
            (
                10,
                1,
                i32s.clone(),
                Value::SignedRational(vec![(-2, 3)]),
                vec![-2.0 / 3.0],
            ),
            (
                5,
                1,
                i32s,
                Value::Rational(vec![(u32::MAX - 1, 3)]),
                vec![4294967294.0 / 3.0],
            ),
            (11, 2, f32s, Value::Float(vec![-0.5, 3.0]), vec![-0.5, 3.0]),
            (12, 2, f64s, Value::Double(vec![-0.1, 3e9]), vec![-0.1, 3e9]),
        ] {
            let bytes = file(little, kind, count, &data);
            let tiff = Tiff::new(&bytes).unwrap();
            let entry = tiff.ifd(tiff.first_ifd).unwrap().entries()[0];
            let read = super::value(&tiff, entry, data.len()).0;
            expect_that!(read, eq(&value), "{kind} {little}");
            // One byte more than there is room for.
            let unread = super::value(&tiff, entry, data.len() - 1).0;
            expect_that!(unread, eq(&Value::Unread));
            let tag = &self::read(&bytes)[0];
            expect_that!(tag.numbers(), some(eq(&numbers)));
        }
    }
}

/// What is not kept of a file's values is what goes over the most there is room for.
#[gtest]
fn values_are_kept_as_far_as_there_is_room() {
    // Many tags of the same values: more than are kept in all.
    let size = 16 << 20;
    let mut fields = vec![Entry(0xC000, 1, vec![1; 5])];
    fields.extend((1..6).map(|i| Entry(0xC000 + i, 1, vec![1])));
    let mut file = [b"II*\0\x08\0\0\0", &directory(8, &fields)[..]].concat();
    let at = file.len() as u32;
    for i in 0..5 {
        let entry = 10 + 12 * i;
        file[entry + 4..entry + 8].copy_from_slice(&(size as u32).to_le_bytes());
        file[entry + 8..entry + 12].copy_from_slice(&at.to_le_bytes());
    }
    file.resize(at as usize + size, 1);
    let lens: Vec<usize> = read(&file).iter().map(|t| t.value.len()).collect();
    expect_that!(lens, eq(&vec![size, size, size, size, 0, 0]));
}

/// The vendor told by the note's first bytes or by the make, and where its directory is.
#[rstest]
#[case("X", b"Nikon\0\x02\x10\0\0", 8, false, Vendor::Nikon)]
#[case("X", b"OLYMPUS\0II\x03\0", 12, true, Vendor::Olympus)]
#[case("X", b"OM SYSTEM\0\0\0II\x04\0", 16, true, Vendor::Olympus)]
#[case("X", b"OLYMP\0\x01\0", 8, false, Vendor::Olympus)]
#[case("X", b"EPSON\0\x01\0", 8, false, Vendor::Olympus)]
#[case("X", b"FUJIFILM\x0C\0\0\0", 12, true, Vendor::Fujifilm)]
#[case("X", b"Panasonic\0\0\0", 12, false, Vendor::Panasonic)]
#[case("X", b"SONY DSC \0\0\0", 12, false, Vendor::Sony)]
#[case("X", b"PENTAX \0II", 10, true, Vendor::Pentax)]
#[case("X", b"SAMSUNG\0II", 10, true, Vendor::Pentax)]
#[case("X", b"RICOH\0II", 8, true, Vendor::Pentax)]
#[case("X", b"RICOH\0\x01\0", 8, false, Vendor::Ricoh)]
#[case("X", b"Ricoh\0\0\0", 8, false, Vendor::Ricoh)]
#[case("X", b"AOC\0II", 6, false, Vendor::Pentax)]
#[case("X", b"AOC\0\0\0", 6, false, Vendor::Pentax)]
#[case("X", b"Apple iOS\0\0\x01II", 14, true, Vendor::Apple)]
#[case("X", b"LEICA\0\0\0", 8, false, Vendor::Panasonic)]
#[case("X", b"LEICA\0\x01\0", 8, true, Vendor::Leica)]
#[case("X", b"SIGMA\0\0\0\0\0", 10, false, Vendor::Sigma)]
#[case("X", b"FOVEON\0\0\0\0", 10, false, Vendor::Sigma)]
#[case("Canon", b"", 0, false, Vendor::Canon)]
#[case("SAMSUNG", b"", 0, true, Vendor::Samsung)]
#[case("Minolta", b"", 0, false, Vendor::Minolta)]
#[case("KONICA", b"", 0, false, Vendor::Minolta)]
#[case("NIKON", b"", 0, false, Vendor::Nikon)]
#[case("SONY", b"", 0, false, Vendor::Sony)]
#[case("Leica", b"", 0, false, Vendor::Leica)]
#[case("X", b"", 0, false, Vendor::Other)]
#[gtest]
fn a_note_is_its_vendors(
    #[case] make: &str,
    #[case] name: &[u8],
    #[case] skip: usize,
    #[case] own_offsets: bool,
    #[case] vendor: Vendor,
) {
    // A name shorter than the layout has zeros up to its directory.
    let mut head = name.to_vec();
    head.resize(skip, 0);
    let fields = [Entry(0x7F01, 3, vec![5]), text(0x7F02, "outside")];
    let file = camera_with(vec![text(camera::MAKE, make)], vec![], |at| {
        let base = if own_offsets { 0 } else { at };
        [&head[..], &directory(base + skip, &fields)].concat()
    });
    let tags = read(&file);
    let own: Vec<_> = tags
        .iter()
        .filter(|t| t.namespace == Namespace::Maker(vendor))
        .collect();
    expect_that!(own, len(eq(2)));
    expect_that!(own[0].value, eq(&Value::Short(vec![5])));
    expect_that!(own[1].text(), some(eq("outside")));
}

/// A note that only happens to look like a directory is none.
#[gtest]
fn a_note_of_unknown_types_is_none() {
    let count = |make: &str, good: usize, bad: usize| {
        let mut fields: Vec<_> = (0..good as u16).map(|i| Entry(i + 1, 3, vec![1])).collect();
        fields.extend((0..bad as u16).map(|i| Entry(0x100 + i, 99, vec![1])));
        let file = camera_with(vec![text(camera::MAKE, make)], vec![], |at| {
            directory(at, &fields)
        });
        let tags = read(&file).into_iter();
        tags.filter(|t| matches!(t.namespace, Namespace::Maker(_)))
            .count()
    };
    // One in eight may be of another type where the make is known, and none where not.
    expect_that!(count("Canon", 7, 1), eq(8));
    expect_that!(count("Canon", 6, 1), eq(0));
    expect_that!(count("X", 7, 1), eq(0));
    expect_that!(count("X", 7, 0), eq(7));
    expect_that!(count("Canon", 0, 0), eq(0));
}

/// Adobe's converter keeps the note among other parts, with where it was; its offsets count from
/// there, in its own byte order.
#[rstest]
#[case(true)]
#[case(false)]
#[gtest]
fn a_note_adobe_kept_is_read(#[case] little: bool) {
    let was = 1000;
    let note = directory(was, &[text(0x7F02, "far away"), Entry(0x7F01, 3, vec![5])]);
    let mark: &[u8] = if little { b"II" } else { b"MM" };
    let body = [mark, &(was as u32).to_be_bytes()[..], &note].concat();
    let part = |name: &[u8], body: &[u8]| {
        let mut out = [name, &(body.len() as u32).to_be_bytes()[..], body].concat();
        if !body.len().is_multiple_of(2) {
            out.push(0);
        }
        out
    };
    let data = [
        &b"Adobe\0"[..],
        &part(b"Odd ", b"abcde"),
        &part(b"MakN", &body),
    ]
    .concat();
    let kept = Entry(
        DNG_PRIVATE_DATA,
        1,
        data.iter().map(|&b| b.into()).collect(),
    );
    let main = directory(8, &[text(camera::MAKE, "Canon"), kept]);
    let file = [b"II*\0\x08\0\0\0", &main[..]].concat();
    let tags = read(&file);
    let own: Vec<_> = tags
        .iter()
        .filter(|t| t.namespace == Namespace::Maker(Vendor::Canon))
        .collect();
    // Whichever order it is said to be in, the one that reads is taken.
    expect_that!(own, len(eq(2)));
    expect_that!(own[1].text(), some(eq("far away")));
    expect_that!(own[0].value, eq(&Value::Short(vec![5])));
    expect_that!(own[0].directory, eq("IFD0/DNGPrivateData/MakerNote"));
    let base = Tiff::new(&file).unwrap();
    expect_that!(adobe_note(&data, 0, &base).unwrap().2.little, eq(little));
    // One cut short is none.
    let cut = &data[..data.len() - 2];
    expect_true!(adobe_note(cut, 0, &Tiff::new(&file).unwrap()).is_none());
}

/// Pentax's, whatever the file's own order is.
#[gtest]
fn a_note_may_be_big_endian() {
    let note = b"PENTAX \0MM\0\x01\x7F\x01\0\x03\0\0\0\x01\0\x05\0\0\0\0\0\0";
    let make = vec![text(camera::MAKE, "PENTAX")];
    let tags = read(&camera_with(make, vec![], |_| note.to_vec()));
    let own = tags.iter().find(|t| t.id == 0x7F01).unwrap();
    expect_that!(own.namespace, eq(Namespace::Maker(Vendor::Pentax)));
    expect_that!(own.value, eq(&Value::Short(vec![5])));
}

/// Bytes that would be a byte order in another maker's note.
#[gtest]
fn a_note_is_not_told_by_what_is_in_it() {
    let fields: Vec<_> = (1..12).map(|i| Entry(i, 3, vec![0])).collect();
    let file = camera_with(vec![text(camera::MAKE, "Canon")], vec![], |at| {
        let mut note = directory(at, &fields);
        note[8..10].copy_from_slice(b"II");
        note
    });
    let own = Namespace::Maker(Vendor::Canon);
    let tags = read(&file);
    expect_that!(tags.iter().filter(|t| t.namespace == own).count(), eq(11));
}

#[gtest]
fn nikons_preview_directory_is_read() {
    let head = b"Nikon\0\x02\x10\0\0II*\0\x08\0\0\0";
    let file = camera_with(vec![], vec![], |_| {
        let own = |at: usize| directory(8, &[Entry(NIKON_PREVIEW, 4, vec![at as u32])]);
        let at = 8 + own(0).len();
        [
            &head[..],
            &own(at),
            &directory(at, &[Entry(0x7F01, 3, vec![5])]),
        ]
        .concat()
    });
    let tags = read(&file);
    let inner = tags.iter().find(|t| t.id == 0x7F01).unwrap();
    expect_that!(inner.namespace, eq(Namespace::Maker(Vendor::Nikon)));
    expect_that!(inner.value, eq(&Value::Short(vec![5])));
    expect_that!(inner.directory, ends_with("MakerNote/0x0011"));
}

/// Sixteen directories in a chain with sixteen others each are more than are listed, and one of
/// too many tags is not.
#[gtest]
fn so_many_directories_are_listed() {
    let listed = |chain: usize, subs: usize| {
        let mut file = b"II*\0\x08\0\0\0".to_vec();
        for i in 0..chain {
            // The last is its own neighbour's: one tag.
            let own =
                |at: usize| directory(file.len(), &[Entry(SUB_IFDS, 4, vec![at as u32; subs])]);
            let len = own(0).len();
            let mut ifd = own(8 + len * chain);
            let next = if i + 1 < chain { 8 + len * (i + 1) } else { 0 };
            ifd[14..18].copy_from_slice(&(next as u32).to_le_bytes());
            file.extend(ifd);
        }
        let end = file.len();
        file.extend(directory(end, &[Entry(0x7F01, 3, vec![5])]));
        let mut out = Vec::new();
        of_tiff(Tiff::new(&file).unwrap(), "", &mut out);
        out.len()
    };
    expect_that!(listed(15, 16), eq(255));
    expect_that!(listed(16, 16), eq(256));
    for (n, want) in [(MAX_ENTRIES, 1), (MAX_ENTRIES + 1, 0)] {
        let fields: Vec<_> = (0..n as u16).map(|i| Entry(i + 1000, 3, vec![1])).collect();
        let file = [b"II*\0\x08\0\0\0", &directory(8, &fields)[..]].concat();
        let mut out = Vec::new();
        of_tiff(Tiff::new(&file).unwrap(), "", &mut out);
        expect_that!(out.len(), eq(want));
    }
}

/// The makers' own lists count toward what is kept as directories' values do.
#[gtest]
fn records_are_kept_as_far_as_there_is_room() {
    let size = 20 << 20;
    let mut file = b"II\x1A\0\0\0".to_vec();
    file.resize(26 + size, 1);
    file.extend(4u16.to_le_bytes());
    for _ in 0..4 {
        file.extend(0x0805u16.to_le_bytes());
        file.extend((size as u32).to_le_bytes());
        file.extend([0; 4]);
    }
    file.extend((size as u32).to_le_bytes());
    let lens: Vec<_> = all(&file, Format::Crw, &[])
        .iter()
        .map(|t| (t.count, t.value.len()))
        .collect();
    expect_that!(
        lens,
        eq(&vec![(size, size), (size, size), (size, size), (size, 0)])
    );
}
