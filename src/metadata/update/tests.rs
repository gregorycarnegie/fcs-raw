//! What a change writes over, what it must leave, and what a redacted copy has none of.

use super::*;
use crate::dng::tests::{Field as Entry, cfa_dng};
use crate::metadata::iptc::tests::record;
use crate::metadata::tests::{directory, holds, jpeg, text, with_segment};
use crate::metadata::xmp::ArrayKind;
use crate::metadata::{Tag, iptc_places, tags::Value};
use crate::tiff::tags::EXIF_IFD;
use googletest::prelude::*;
use rstest::rstest;

const PLACE: Redact = Redact {
    location: true,
    identifiers: false,
};
const CAMERA: Redact = Redact {
    location: false,
    identifiers: true,
};

/// A little-endian TIFF whose only directory has `fields`.
fn small(fields: &[Entry]) -> Vec<u8> {
    [b"II*\0\x08\0\0\0", &directory(8, fields)[..]].concat()
}

/// The value of a file's tag `id`, the first there is.
fn value(file: &[u8], id: u32) -> Option<Value> {
    let tags = read(file).unwrap().tags;
    tags.into_iter().find(|t| t.id == id).map(|t| t.value)
}

fn words(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// Of a picture inside a file the orientation stays, but no serial number; and EXIF in a segment
/// that is not EXIF's goes whole.
#[gtest]
fn a_picture_inside_keeps_its_orientation() {
    let exif = small(&[Entry(0x0112, 3, vec![6]), text(0xA431, "S1234567")]);
    let body = [jpeg_file::EXIF, &exif].concat();
    let segment = jpeg_file::tests::segment;
    let end = b"\xFF\xDA\0\x02\x09\xFF\xD9";
    let file = [
        &[0xFF, 0xD8][..],
        &segment(APP1, &body),
        &segment(0xE5, &body),
        end,
    ]
    .concat();
    let clean = redact_inside(&file, Redact::ALL).unwrap();
    expect_that!(clean.len(), eq(file.len()));
    expect_that!(
        value(&clean[12..12 + exif.len()], 0x0112),
        some(eq(&Value::Short(vec![6])))
    );
    expect_false!(holds(&clean, "S1234567"));
    let other = 6 + body.len() + 4;
    expect_that!(&clean[other..other + body.len()], each(eq(&0)));
}

/// A TIFF being changed is asked where there is room, and what else is there.
#[gtest]
fn a_patch_leaves_what_others_use() {
    // Two tags of the same six bytes, and one of its own.
    let mut file = [
        b"II*\0\x08\0\0\0",
        &directory(
            8,
            &[
                Entry(0x0100, 3, vec![8]),
                text(0x010E, "before"),
                text(0x0131, "thing"),
                text(0x013B, "other1"),
            ],
        )[..],
    ]
    .concat();
    let entry = |i: usize| 10 + 12 * i;
    let shared = file[entry(2) + 8..entry(2) + 12].to_vec();
    file[entry(3) + 8..entry(3) + 12].copy_from_slice(&shared);
    file[entry(3) + 4] = 6;
    let texts = |file: &[u8]| {
        let tags = read(file).unwrap().tags;
        let of = |id| tags.iter().find(|t| t.id == id).and_then(Tag::text);
        (of(0x010E), of(0x0131), of(0x013B))
    };
    let some = |a: &str, b: &str, c: &str| (Some(a.into()), Some(b.into()), Some(c.into()));
    expect_that!(texts(&file), eq(&some("before", "thing", "thing")));
    let len = file.len();
    // Shorter or as long: in its place, the rest of which is cleared.
    let mut patch = Patch::new(&file).unwrap();
    patch.set(0x010E, 2, b"after\0").unwrap();
    expect_that!(patch.bytes.len(), eq(len));
    expect_that!(texts(&patch.bytes), eq(&some("after", "thing", "thing")));
    patch.set(0x010E, 2, b"again.\0").unwrap();
    // One byte more than was left there: at the end, and what was is gone.
    expect_that!(texts(&patch.bytes), eq(&some("again.", "thing", "thing")));
    expect_that!(patch.bytes.len(), gt(len));
    expect_false!(holds(&patch.bytes, "after"));
    expect_that!(patch.bytes.len() % 2, eq(1));
    // What another tag has too stays for it.
    let mut patch = Patch::new(&file).unwrap();
    patch.set(0x0131, 2, b"new!!\0").unwrap();
    expect_that!(texts(&patch.bytes), eq(&some("before", "new!!", "thing")));
    // Up to four bytes are held in the entry.
    patch.set(0x010E, 2, b"abc\0").unwrap();
    expect_that!(texts(&patch.bytes), eq(&some("abc", "new!!", "thing")));
    expect_false!(holds(&patch.bytes, "before"));
    // A tag it had not moves the directory, in order.
    patch.set(0x0110, 2, b"in between\0").unwrap();
    patch.set(0x8298, 2, b"last\0").unwrap();
    patch.set(0x00FE, 4, &[1, 0, 0, 0]).unwrap();
    expect_that!(texts(&patch.bytes), eq(&some("abc", "new!!", "thing")));
    let tags = read(&patch.bytes).unwrap().tags;
    let ids: Vec<u32> = tags.iter().map(|t| t.id).collect();
    expect_that!(
        ids,
        eq(&vec![
            0x00FE, 0x0100, 0x010E, 0x0110, 0x0131, 0x013B, 0x8298
        ])
    );
}

/// What moved to the end of the file is known to be there, and an odd end is filled up first.
#[gtest]
fn a_patch_knows_what_it_added() {
    let mut patch = Patch::new(&small(&[text(0x0131, "x")])).unwrap();
    patch.bytes.push(9);
    let at = patch.append(b"abcde");
    expect_that!(at % 2, eq(0));
    expect_that!(patch.used.last(), some(eq(&(at..at + 5))));
    expect_that!(patch.append(b"f"), eq(at + 6));
    // Shares its last byte with none, its first with one.
    expect_true!(patch.is_alone(&(at + 5..at + 6)));
    patch.used.push(at + 4..at + 5);
    expect_false!(patch.is_alone(&(at..at + 5)));
    // The rest of it is another's.
    expect_false!(patch.is_alone(&(at..at + 4)));
    patch.clear(at..at + 5);
    expect_that!(&patch.bytes[at..at + 5], eq(b"abcde"));
    patch.used.pop();
    patch.clear(at..at + 5);
    expect_that!(&patch.bytes[at..at + 5], eq(&[0; 5]));
    expect_false!(patch.used.contains(&(at..at + 5)));
    expect_true!(patch.used.contains(&(at + 6..at + 7)));
    // The next directory's place goes along with a directory that moves.
    let mut file = small(&[text(0x0131, "x")]);
    let next = file.len() as u32;
    let end = 10 + 12;
    file[end..end + 4].copy_from_slice(&next.to_le_bytes());
    file.extend(directory(next as usize, &[text(0x010F, "second")]));
    let mut patch = Patch::new(&file).unwrap();
    patch.set(0x0110, 2, b"model\0").unwrap();
    expect_that!(patch.tables().unwrap(), len(eq(2)));
    expect_that!(value(&patch.bytes, 0x010F).is_some(), eq(true));
}

/// Both kinds of a field's tags say what it does, in either byte order.
#[gtest]
fn tags_follow_the_fields() {
    let xp = |tag, s: &str| Entry(tag, 1, words(s).into_iter().map(u32::from).collect());
    let file = small(&[
        text(DESCRIPTION, "old caption"),
        text(ARTIST, "old artist"),
        text(COPYRIGHT, "old rights"),
        Entry(STARS, 3, vec![2]),
        Entry(PERCENT, 3, vec![40]),
        xp(0x9C9B, "t\0"),
        xp(0x9C9C, "c\0"),
        xp(0x9C9D, "a\0"),
        xp(0x9C9E, "k\0"),
    ]);
    let list = |l: &[&str]| FieldValue::List(l.iter().map(|s| (*s).to_owned()).collect());
    let say = |f: Field, v: FieldValue| (f, Some(v));
    let mut patch = Patch::new(&file).unwrap();
    let altered = vec![
        say(Field::Title, "Title".into()),
        say(Field::Caption, "Caption".into()),
        say(Field::Creators, list(&["A", "B"])),
        say(Field::Keywords, list(&["k1", "k2"])),
        say(Field::Rights, "Rights".into()),
        say(Field::Rating, 5.into()),
        say(Field::Headline, "In no tag".into()),
    ];
    sync(&mut patch, &altered).unwrap();
    let ascii = |s: &str| some(eq(Value::Ascii([s.as_bytes(), b"\0"].concat())));
    let wide = |s: &str| some(eq(Value::Byte(words(&format!("{s}\0")))));
    let get = |id| value(&patch.bytes, id);
    expect_that!(get(0x010E), ascii("Caption"));
    expect_that!(get(0x013B), ascii("A; B"));
    expect_that!(get(0x8298), ascii("Rights"));
    expect_that!(get(0x4746), some(eq(&Value::Short(vec![5]))));
    expect_that!(get(0x4749), none());
    expect_that!(get(0x9C9B), wide("Title"));
    expect_that!(get(0x9C9C), wide("Caption"));
    expect_that!(get(0x9C9D), wide("A;B"));
    expect_that!(get(0x9C9E), wide("k1;k2"));
    // A field taken out takes its tags along; one the file has no tag for adds none.
    let gone: Altered = altered.into_iter().map(|(f, _)| (f, None)).collect();
    sync(&mut patch, &gone).unwrap();
    expect_that!(read(&patch.bytes).unwrap().tags, len(eq(0)));
    sync(&mut patch, &vec![say(Field::Caption, "new".into())]).unwrap();
    expect_that!(read(&patch.bytes).unwrap().tags, len(eq(0)));
    // Big-endian.
    let file = b"MM\0*\0\0\0\x08\0\x01\x47\x46\0\x03\0\0\0\x01\0\x02\0\0\0\0\0\0";
    let mut patch = Patch::new(file).unwrap();
    sync(&mut patch, &vec![say(Field::Rating, 4.into())]).unwrap();
    expect_that!(patch.bytes.len(), eq(file.len()));
    expect_that!(
        value(&patch.bytes, 0x4746),
        some(eq(&Value::Short(vec![4])))
    );
}

/// Properties by what each redaction leaves of them.
#[gtest]
fn a_redacted_packet_has_only_what_is_known_and_asked_for() {
    let all = [
        (ns::DC, "source", true, true),
        (ns::EXIF, "MakerNote", false, false),
        (ns::EXIF, "Flash", true, true),
        (ns::XMP, "MakerNote", true, true),
        ("http://example.org/", "Anything", false, false),
        (ns::EXIF, "GPSAltitude", false, true),
        (ns::EXIF, "GPSLatitude", false, true),
        (ns::IPTC_EXT, "LocationId", false, true),
        (ns::IPTC_EXT, "CountryCode", false, true),
        (ns::PHOTOSHOP, "City", false, true),
        (ns::AUX, "SerialNumber", true, false),
        (ns::AUX, "OwnerName", true, false),
        (ns::EXIF, "ImageUniqueID", true, false),
        (ns::AUX, "ImageNumber", true, false),
        (ns::CAMERA_RAW, "RawFileName", true, false),
        (ns::PHOTOSHOP, "DocumentAncestors", true, false),
    ];
    let of = |redact| {
        let properties = all.iter().map(|p| Property::text(p.0, p.1, "1")).collect();
        let mut xmp = Xmp { properties };
        redacted(&mut xmp, redact);
        xmp.properties
    };
    let names = |kept: fn(bool, bool) -> bool| -> Vec<Property> {
        let kept = all.iter().filter(|p| kept(p.2, p.3));
        kept.map(|p| Property::text(p.0, p.1, "1")).collect()
    };
    expect_that!(of(Redact::default()), eq(&names(|_, _| true)));
    expect_that!(of(PLACE), eq(&names(|place, _| place)));
    expect_that!(of(CAMERA), eq(&names(|_, camera| camera)));
    expect_that!(of(Redact::ALL), eq(&names(|place, camera| place && camera)));
    // Those inside others too, and what is said of them.
    let inner = vec![
        Property::text(ns::AUX, "SerialNumber", "7"),
        Property::text(ns::AUX, "Lens", "x"),
    ];
    let mut outer = Property::new(ns::DC, "relation", XmpValue::Struct(inner.clone()));
    outer.qualifiers = inner.clone();
    let list = Property::new(
        ns::DC,
        "contributor",
        XmpValue::Array(ArrayKind::Seq, vec![outer.clone()]),
    );
    let mut xmp = Xmp {
        properties: vec![outer, list],
    };
    redacted(&mut xmp, CAMERA);
    let left = format!("{:?}", xmp.properties);
    expect_that!(left.matches("SerialNumber").count(), eq(0));
    expect_that!(left.matches("\"Lens\"").count(), eq(4));
}

/// The numbers of the records left, by what is redacted.
#[gtest]
fn redacted_records_and_blocks() {
    let bytes = |records: &[iptc::IptcRecord]| -> Vec<u8> {
        let each = records.iter().flat_map(|r| {
            let head = [0x1C, r.record, r.dataset, 0, r.value.len() as u8];
            [&head[..], &r.value].concat()
        });
        each.collect()
    };
    let old = bytes(&[
        record(1, 26, b"e"),
        record(2, 25, b"key"),
        record(2, 26, b"PAR"),
        record(2, 27, b"Paris"),
        record(2, 90, b"Paris"),
        record(2, 199, b"x"),
        record(2, 200, b"thumb"),
        record(2, 202, b"thumb"),
        record(3, 10, b"own"),
        record(7, 10, b"own"),
    ]);
    let left = |redact| -> Vec<(u8, u8)> {
        let of = iptc::read(&records(&old, &vec![], redact)).into_iter();
        // Whatever is changed is marked as UTF-8.
        let of = of.filter(|r| (r.record, r.dataset) != (1, 90));
        of.map(|r| (r.record, r.dataset)).collect()
    };
    expect_that!(records(&old, &vec![], Redact::default()), eq(&old));
    expect_that!(left(PLACE), eq(&vec![(1, 26), (2, 25), (2, 199)]));
    let most = vec![(1, 26), (2, 25), (2, 26), (2, 27), (2, 90), (2, 199)];
    expect_that!(left(CAMERA), eq(&most));

    let other = b"8BIM\x03\xED\0\0\0\0\0\x02ab";
    let digest = b"8BIM\x04\x25\0\0\0\0\0\x02hh";
    let both = [&iptc::with_blocks(other, &old)[..], digest].concat();
    let none = Redact::default();
    // With nothing changed the digest is still right.
    expect_that!(blocks(&both, &vec![], none), eq(&both));
    expect_that!(blocks(other, &vec![], none), eq(&other.to_vec()));
    let keys = vec![(Field::Keywords, None)];
    let new = blocks(&both, &keys, none);
    expect_false!(holds(&new, "key"));
    expect_false!(holds(&new, "hh"));
    expect_true!(new.starts_with(other));
    let new = blocks(&both, &vec![], CAMERA);
    expect_that!(iptc_places::blocks(&new), len(eq(2)));
    expect_true!(new.starts_with(b"8BIM\x04\x04"));
    expect_that!(blocks(other, &vec![], CAMERA), len(eq(0)));
}

/// Finished pictures can be changed; a camera's raw file only has a sidecar.
#[rstest]
#[case::picture(2, b"II*\0", 0, true)]
#[case::big_endian_mark(2, b"MM\0*", 0, false)] // which its numbers do not follow
#[case::no_colours(99, b"II*\0", 0, false)]
#[case::sensor(32803, b"II*\0", 0, false)]
#[case::other_mark(2, b"IIU\0", 0, false)]
#[case::cr2(2, b"II*\0", 8, false)]
#[gtest]
fn only_a_picture_is_changed(
    #[case] color: u32,
    #[case] mark: &[u8],
    #[case] gap: usize,
    #[case] can: bool,
) {
    let fields = [
        Entry(0x0100, 3, vec![1]),
        Entry(0x0101, 3, vec![1]),
        Entry(0x0102, 3, vec![8]),
        Entry(0x0103, 3, vec![1]),
        Entry(0x0106, 3, vec![color]),
        Entry(0x0111, 4, vec![8]),
        Entry(0x0117, 4, vec![1]),
    ];
    let place = [8 + gap as u8, 0, 0, 0];
    let name = &b"CR\x02\0\0\0\0\0"[..gap];
    let file = [mark, &place, name, &directory(8 + gap, &fields)].concat();
    expect_that!(is_picture(&file), eq(can));
    if color != 99 {
        let new = updated(&file, |_| Ok(()), Redact::default());
        expect_that!(new.is_ok(), eq(can));
    }
}

/// XMP that is only filling is none, and one no change alters stays byte for byte.
#[gtest]
fn a_packet_is_written_only_for_a_reason() {
    let file = |xmp: &[u8]| {
        let xmp = Entry(XMP_TAG, 1, xmp.iter().map(|&b| b.into()).collect());
        cfa_dng(16, true, vec![xmp]).0
    };
    let same = |file: &[u8]| updated(file, |_| Ok(()), Redact::default()).unwrap() == *file;
    expect_true!(same(&cfa_dng(16, true, vec![]).0));
    for blank in [&b"      "[..], &[0; 6], b" \0 \0 \0"] {
        expect_true!(same(&file(blank)));
    }
    let mut xmp = Xmp::default();
    xmp.set(Property::text(ns::DC, "source", "x"));
    let packet = xmp.to_packet().unwrap();
    expect_true!(same(&file(packet.as_bytes())));
    // One that does not read is not written over, but with something to leave out it goes.
    let bad = file(b"<x:xmpmeta serial");
    expect_that!(
        updated(&bad, |_| Ok(()), Redact::default()),
        err(anything())
    );
    let clean = updated(&bad, |_| Ok(()), Redact::ALL).unwrap();
    expect_false!(holds(&clean, "serial"));
}

/// Records of a writer this crate cannot follow go when any would change.
#[gtest]
fn records_that_do_not_read_go_with_a_change() {
    let tag = |id, b: &[u8]| Entry(id, 7, b.iter().map(|&b| b.into()).collect());
    let file = |b: &[u8]| cfa_dng(16, true, vec![tag(IPTC_TAG, b)]).0;
    let caption = |x: &mut Xmp| {
        let mut said = Editorial::default();
        said.set(Field::Caption, "New one");
        said.write_to(x)
    };
    let odd = file(b"strange!");
    let new = updated(&odd, |_| Ok(()), Redact::default()).unwrap();
    expect_true!(holds(&new, "strange!"));
    let new = updated(&odd, caption, Redact::default()).unwrap();
    expect_false!(holds(&new, "strange!"));
    expect_that!(value(&new, 0x83BB), none());
    let new = updated(&odd, |_| Ok(()), CAMERA).unwrap();
    expect_false!(holds(&new, "strange!"));
    let good = file(b"\x1C\x02\x78\0\x03old");
    let new = updated(&good, caption, Redact::default()).unwrap();
    let Some(Value::Undefined(data)) = value(&new, 0x83BB) else {
        panic!("no records");
    };
    expect_that!(iptc::read(&data), contains(eq(&record(2, 120, b"New one"))));
}

/// Values of up to four bytes are in the entry, and what says it lies elsewhere has to.
#[gtest]
fn a_value_is_where_it_is_said_to_be() {
    let mut file = small(&[text(0x0131, "abc"), text(0x0132, "abcd")]);
    let patch = Patch::new(&file).unwrap();
    let entries = &patch.tables().unwrap()[0].1;
    expect_that!(patch.values(entries[0]).unwrap(), none());
    expect_that!(patch.values(entries[1]).unwrap(), some(eq(&(38..43))));
    // The directory's own bytes, and none after.
    expect_that!(patch.parts().unwrap()[1], eq(&(8..38)));
    file.pop();
    let patch = Patch::new(&file).unwrap();
    let entries = &patch.tables().unwrap()[0].1;
    expect_that!(patch.values(entries[1]), err(anything()));
}

/// An identifier found in the copy after all refuses it.
#[gtest]
fn an_identifier_that_is_left_is_told() {
    let file = |owner: &str, extra: &[u8]| {
        let base = 26;
        let main = directory(8, &[Entry(EXIF_IFD, 4, vec![base])]);
        let exif = directory(base as usize, &[text(0xA430, owner)]);
        [b"II*\0\x08\0\0\0", &main[..], &exif, extra].concat()
    };
    let ok = |owner: &str, after: &[u8]| verify(&file(owner, b""), after).is_ok();
    expect_false!(ok("Someone", b"..Someone.."));
    expect_false!(ok("Someone", &words("..Someone")));
    expect_true!(ok("Someone", b"..Somebody"));
    expect_false!(ok("abcdef", b"abcdef"));
    // Too short to be more than chance, and no number at all.
    expect_true!(ok("abcde", b"abcde"));
    expect_true!(ok("000000", b"000000"));
}

/// The kinds of a JPEG's segments that are not metadata stay.
#[gtest]
fn a_redacted_jpeg_keeps_what_its_colours_need() {
    let mut file = jpeg();
    file = with_segment(&file, 0xEE, &[b"Adobe\0\x64\0\0\0\0\x01"]);
    file = with_segment(&file, 0xEE, &[b"Other secret"]);
    file = with_segment(&file, 0xE0, &[b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"]);
    file = with_segment(&file, 0xE0, &[b"JFXX\0secret"]);
    file = with_segment(&file, 0xED, &[b"Unknown secret"]);
    let new = updated(&file, |_| Ok(()), CAMERA).unwrap();
    expect_true!(holds(&new, "Adobe\0"));
    expect_true!(holds(&new, "JFIF\0"));
    expect_false!(holds(&new, "secret"));
    // With nothing to leave out, all stay.
    let new = updated(&file, |_| Ok(()), Redact::default()).unwrap();
    expect_that!(new, eq(&file));
}

/// A directory whose end, where the next one's place is, the file lacks is not to be changed.
#[gtest]
fn a_directory_is_whole_to_its_end() {
    let file = small(&[Entry(0x0100, 3, vec![1]), Entry(0x0101, 3, vec![1])]);
    expect_that!(Patch::new(&file).is_ok(), eq(true));
    for cut in 1..=4 {
        let part = &file[..file.len() - cut];
        expect_that!(Patch::new(part).is_err(), eq(true), "{cut}");
    }
}

/// `main`, and those of `more` that each is chained to by the one before.
fn chained(main: &[Entry], more: &[&[Entry]]) -> Vec<u8> {
    let mut file = small(main);
    let mut at = 8;
    for fields in more {
        let next = file.len();
        let n = usize::from(u16::from_le_bytes([file[at], file[at + 1]]));
        let end = at + 2 + n * 12;
        file[end..end + 4].copy_from_slice(&(next as u32).to_le_bytes());
        file.extend(directory(next, fields));
        at = next;
    }
    file
}

/// Only what is of a picture has another after it.
#[gtest]
fn directories_of_pictures_are_followed() {
    let count = |second: &[Entry]| {
        let file = chained(&[], &[second, &[Entry(0x0100, 3, vec![1])]]);
        Patch::new(&file).unwrap().tables().unwrap().len()
    };
    for place in [STRIPS[0], TILES[0], JPEG_STREAM[0]] {
        expect_that!(count(&[Entry(place, 4, vec![8])]), eq(3), "{place:#x}");
    }
    expect_that!(count(&[Entry(0x0100, 3, vec![1])]), eq(2));
}

/// The rows of one strip as it is may be more than its length says; a compressed one's are not.
#[gtest]
fn a_strip_as_it_is_is_as_long_as_its_rows() {
    let long = |compression: u32| {
        let fields = [
            Entry(0x0100, 3, vec![5]),
            Entry(0x0101, 3, vec![4]),
            Entry(0x0102, 3, vec![8]),
            Entry(COMPRESSION, 3, vec![compression]),
            Entry(STRIPS[0], 4, vec![200]),
            Entry(0x0115, 3, vec![1]),
            Entry(STRIPS[1], 4, vec![7]),
        ];
        let mut file = small(&fields);
        file.resize(300, 0);
        let patch = Patch::new(&file).unwrap();
        patch.picture(&patch.tables().unwrap()[0])
    };
    expect_that!(long(1), elements_are![eq(&(200..220))]);
    expect_that!(long(7), elements_are![eq(&(200..207))]);
}

/// XMP and records of the first directory are for later, others' go at once.
#[gtest]
fn only_the_first_directorys_own_packet_is_left() {
    let xmp = |s: &str| Entry(XMP_TAG, 1, s.bytes().map(u32::from).collect());
    let file = chained(&[xmp("main packet")], &[&[xmp("other packet")]]);
    for (main, stays) in [(true, true), (false, false)] {
        let mut patch = Patch::new(&file).unwrap();
        redact_tiff(&mut patch, PLACE, main).unwrap();
        expect_that!(holds(&patch.bytes, "main packet"), eq(stays));
        expect_false!(holds(&patch.bytes, "other packet"));
    }
}

/// A packet that comes before EXIF is written there again.
#[gtest]
fn a_packet_stays_before_exif() {
    let mut xmp = Xmp::default();
    xmp.set(Property::text(ns::DC, "source", "x"));
    let packet = xmp.to_packet().unwrap();
    let file = with_segment(&jpeg(), APP1, &[jpeg_file::XMP, packet.as_bytes()]);
    let new = updated(&file, |_| Ok(()), Redact::default()).unwrap();
    expect_that!(new, eq(&file));
}
