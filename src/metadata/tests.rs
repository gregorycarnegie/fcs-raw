//! Maker notes, tags and changed copies, from files built here.

use super::update::{Redact, updated};
use super::xmp::{Property, ns};
use super::*;
use crate::camera::{MAKE, MODEL};
use crate::dng::tests::{Field as Entry, cfa_dng};
use crate::jpeg_file;
use crate::tiff::tags::{EXIF_IFD, MAKER_NOTE};
use googletest::prelude::*;
use proptest::prelude::*;
use rstest::rstest;

/// A little-endian directory at `base` of its file, its values after it.
pub(super) fn directory(base: usize, fields: &[Entry]) -> Vec<u8> {
    let mut fields = fields.to_vec();
    fields.sort_by_key(|f| f.0);
    let mut out = (fields.len() as u16).to_le_bytes().to_vec();
    let mut values: Vec<u8> = Vec::new();
    for Entry(tag, kind, v) in &fields {
        let width = match kind {
            1 | 2 | 7 => 1,
            3 => 2,
            _ => 4,
        };
        let mut data: Vec<u8> = v
            .iter()
            .flat_map(|v| v.to_le_bytes()[..width].to_vec())
            .collect();
        let count = v.len() as u32 / if *kind == 5 || *kind == 10 { 2 } else { 1 };
        if data.len() > 4 {
            let at = base + 2 + fields.len() * 12 + 4 + values.len();
            values.extend(&data);
            data = (at as u32).to_le_bytes().to_vec();
        }
        data.resize(4, 0);
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(data);
    }
    out.extend([0; 4]);
    out.extend(values);
    out
}

pub(super) fn text(tag: u16, text: &str) -> Entry {
    let bytes = text.bytes().chain([0]);
    Entry(tag, 2, bytes.map(u32::from).collect())
}

/// A TIFF of `make`'s `model` with a maker note: `head`, then a directory of `note` whose offsets
/// count from the file's start.
fn camera(make: &str, model: &str, head: &[u8], note: &[Entry]) -> Vec<u8> {
    let own = |base| [head, &directory(base + head.len(), note)].concat();
    camera_with([text(MAKE, make), text(MODEL, model)].into(), vec![], own)
}

/// A TIFF of those fields in its main and Exif directories, with the maker note that `note` makes
/// of its place in the file.
pub(super) fn camera_with(
    main: Vec<Entry>,
    exif: Vec<Entry>,
    note: impl Fn(usize) -> Vec<u8>,
) -> Vec<u8> {
    let main = |at| directory(8, &[&main[..], &[Entry(EXIF_IFD, 4, vec![at])]].concat());
    let exif_at = 8 + main(0).len();
    let exif = |note: Vec<u8>| {
        let note = note.into_iter().map(u32::from).collect();
        // The note's tag comes last here, and so do its bytes.
        directory(
            exif_at,
            &[&exif[..], &[Entry(MAKER_NOTE, 7, note)]].concat(),
        )
    };
    let note_at = exif_at + exif(vec![0; 5]).len() - 5;
    [
        b"II*\0\x08\0\0\0",
        &main(exif_at as u32)[..],
        &exif(note(note_at)),
    ]
    .concat()
}

fn notes(make: &str, model: &str, head: &[u8], note: &[Entry]) -> CameraNotes {
    read(&camera(make, model, head, note)).unwrap().camera
}

/// A camera that counts from zero has done so; one that says nothing has not.
#[gtest]
fn a_zero_is_not_a_missing_value() {
    let zero = notes("NIKON", "D1", b"", &[Entry(0xA7, 4, vec![0])]);
    expect_that!(zero.vendor, some(eq(Vendor::Nikon)));
    expect_that!(zero.shutter_count, some(eq(0)));
    let silent = notes("NIKON", "D1", b"", &[Entry(0x01, 4, vec![0])]);
    expect_that!(silent.shutter_count, none());
    expect_that!(silent.focus, eq(&Focus::default()));
    // Nor is what the camera writes for "not known" a number.
    let unknown = notes("NIKON", "D1", b"", &[Entry(0xA7, 4, vec![u32::MAX])]);
    expect_that!(unknown.shutter_count, none());
}

#[gtest]
fn canon_settings_are_read() {
    let mut settings = vec![0; 30];
    settings[7] = 1;
    settings[22] = 61182;
    let style = [vec![0; 10], vec![0x86]].concat();
    // Two areas of three, 100 by 50 in a picture of 1000 by 500: the second was in focus.
    let areas = [
        &[0, 2, 3, 2, 1000, 500, 1000, 500][..],
        &[100; 3],
        &[50; 3],
        &[0, 250, 0],
        &[0, 125, 0],
        &[0b10],
    ]
    .concat();
    let note = notes(
        "Canon",
        "Canon EOS R5",
        b"",
        &[
            Entry(0x01, 3, settings),
            text(0x07, "Firmware Version 1.5.2"),
            Entry(0xA0, 3, style),
            Entry(0x26, 3, areas),
            Entry(0x4018, 4, vec![16, 0, 3, 7]),
        ],
    );
    expect_that!(note.firmware, some(eq("1.5.2")));
    expect_that!(note.focus.mode, some(eq(FocusMode::Continuous)));
    let lens = note.lens_id.unwrap();
    expect_that!(lens.numbers, elements_are![eq(&61182)]);
    // One number for many lenses.
    expect_that!(lens.names().len(), gt(1));
    let style = note.style.unwrap();
    expect_that!(style.name, some(eq("Monochrome")));
    let [area] = note.focus.areas.as_slice() else {
        panic!("{:?}", note.focus);
    };
    expect_that!((area.x, area.y), eq((0.75, 0.25)));
    expect_that!((area.width, area.height), eq((0.1, 0.1)));
    expect_that!(
        note.tone,
        elements_are![
            eq(&ToneSetting::AutoLightingOptimizer(Level::Off)),
            eq(&ToneSetting::HighlightTonePriority(Level::Other(7))),
        ]
    );
}

#[gtest]
fn fujifilm_settings_are_read() {
    let head = b"FUJIFILM\x0C\0\0\0";
    // Its offsets count from the note's start.
    let fields = [
        Entry(0x1401, 3, vec![0x600]),
        Entry(0x1438, 3, vec![0x8007]),
        Entry(0x1403, 3, vec![400]),
        Entry(0x1021, 3, vec![1]),
    ];
    let note = notes("FUJIFILM", "X-T3", head, &fields);
    expect_that!(note.style.unwrap().name, some(eq("Classic Chrome")));
    expect_that!(note.shutter_count, some(eq(7)));
    expect_that!(
        note.tone,
        elements_are![eq(&ToneSetting::DynamicRange(400))]
    );
    expect_that!(note.focus.mode, some(eq(FocusMode::Manual)));
}

#[gtest]
fn a_correction_becomes_a_profile_only_where_it_can_be_one() {
    let mut own = Correction::default();
    expect_that!(own.profile("a"), none());
    own.distortion = vec![(0.0, 1.0), (1.0, 0.9)];
    own.red = vec![(0.0, 1.0), (1.0, 1.001)];
    let profile = own.profile("a").unwrap();
    let [red, green, blue] = profile.distortion.unwrap();
    expect_that!(green[32], approx_eq(0.95));
    expect_that!(red[64], approx_eq(0.9 * 1.001));
    expect_that!(blue, eq(&green));
    expect_that!(profile.vignetting, none());
    own.distortion = vec![(0.0, f64::NAN), (1.0, 0.9)];
    expect_that!(own.profile("a"), none());
}

/// Tags nobody knows are listed as they are: types, terms of a fraction and bytes.
#[gtest]
fn unknown_tags_keep_their_exact_values() {
    let fields = [
        Entry(0xEEEE, 5, vec![2, 4, 1, 0]),
        Entry(0xEEEF, 10, vec![-3i32 as u32, 9]),
        Entry(0xEEF0, 7, vec![0, 255, 1, 2, 3]),
        Entry(0xEEF1, 99, vec![1]),
        text(0xEEF2, "Ünï"),
    ];
    let file = [b"II*\0\x08\0\0\0", &directory(8, &fields)[..]].concat();
    let tags = read(&file).unwrap().tags;
    let value = |id: u32| tags.iter().find(|t| t.id == id).unwrap();
    expect_that!(
        value(0xEEEE).value,
        eq(&Value::Rational(vec![(2, 4), (1, 0)]))
    );
    expect_that!(
        value(0xEEEF).value,
        eq(&Value::SignedRational(vec![(-3, 9)]))
    );
    expect_that!(
        value(0xEEF0).value,
        eq(&Value::Undefined(vec![0, 255, 1, 2, 3]))
    );
    expect_that!(value(0xEEF1).value, eq(&Value::Unread));
    expect_that!(value(0xEEF1).kind, eq(99));
    expect_that!(value(0xEEF2).text(), some(eq("Ünï")));
    let place = value(0xEEF0).offset;
    expect_that!(file[place..place + 5], eq([0, 255, 1, 2, 3]));
}

const SERIAL: &str = "SER1234567";
const PRIVATE: u16 = 0xEEEE;

/// A DNG with a caption, serial numbers, a place, a maker note, a tag nobody knows and `extra`.
fn dng(extra: &[Entry]) -> (Vec<u8>, Vec<u16>) {
    let make = |exif: usize, gps: usize| {
        let mut fields = vec![
            text(0x010E, "Old"),
            text(MAKE, "Maker"),
            text(MODEL, "One"),
            Entry(EXIF_IFD, 4, vec![exif as u32]),
            Entry(crate::inspect::GPS_IFD, 4, vec![gps as u32]),
            text(0xC62F, SERIAL),
            Entry(PRIVATE, 7, vec![9, 8, 7, 6, 5]),
        ];
        fields.extend_from_slice(extra);
        cfa_dng(12, true, fields)
    };
    let gps = [
        text(1, "N"),
        Entry(2, 5, vec![51, 1, 30, 1, 0, 1]),
        text(3, "W"),
        Entry(4, 5, vec![0, 1, 7, 1, 0, 1]),
    ];
    let gps_at = make(0, 0).0.len();
    let exif_at = gps_at + directory(gps_at, &gps).len();
    let (mut file, samples) = make(exif_at, gps_at);
    file.extend(directory(gps_at, &gps));
    // The note's offsets count from the file's start.
    let exif = |note: Vec<u8>| {
        let note = note.into_iter().map(u32::from).collect();
        directory(
            exif_at,
            &[
                Entry(0x8827, 3, vec![400]),
                text(0xA431, SERIAL),
                Entry(MAKER_NOTE, 7, note),
            ],
        )
    };
    // The serial number is before it, in 11 bytes; the note after, by its tag.
    let note_at = exif_at + exif(vec![0; 5]).len() - SERIAL.len() - 1 - 5;
    file.extend(exif(directory(note_at, &[text(1, "a note's text")])));
    // What no tag places.
    file.extend(SERIAL.bytes());
    (file, samples)
}

fn says(caption: &str) -> impl Fn(&mut Xmp) -> crate::Result<()> {
    move |xmp| {
        let mut e = Editorial::from_xmp(xmp);
        e.set(Field::Caption, caption);
        e.set(Field::Keywords, vec!["道".to_owned(), "b".to_owned()]);
        e.write_to(xmp)
    }
}

/// Programs that copy EXIF into XMP put the same in several namespaces.
#[gtest]
fn a_redacted_packet_has_no_identifier_in_any_known_namespace() {
    let names = [
        (ns::DC, "identifier"),
        (ns::XMP, "Identifier"),
        (ns::XMP_MM, "DocumentID"),
        (ns::TIFF, "HostComputer"),
        (ns::EXIF, "ImageUniqueID"),
        (ns::EXIF_EX, "BodySerialNumber"),
        (ns::AUX, "OwnerName"),
        (ns::CAMERA_RAW, "RawFileName"),
    ];
    let name = |xmp: &mut Xmp| {
        for (space, name) in names {
            xmp.set(Property::text(space, name, SERIAL));
        }
        Ok(())
    };
    let out = updated(&jpeg(), name, Redact::ALL).unwrap();
    expect_false!(holds(&out, SERIAL));
    expect_that!(read(&out).unwrap().xmp, none());
}

/// A change of one field in each kind of file: another's languages, what this crate does not know
/// and a preview stay, and a field that is there twice is there once.
#[cfg(feature = "export")]
#[rstest]
#[case::jpeg(crate::export::Codec::Jpeg { quality: 90 })]
#[case::tiff(crate::export::Codec::Tiff { compress: true })]
#[case::dng(crate::export::Codec::Png)] // which stands for the DNG here
#[gtest]
fn a_change_leaves_the_rest_in_every_kind_of_file(#[case] codec: crate::export::Codec) {
    use crate::export::{Codec, Export, Picture};
    const PACKET: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF
        xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description
        xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:xmp="http://ns.adobe.com/xap/1.0/"
        xmlns:own="http://example.com/own/" own:Plain="a &lt; b" xmp:Label="Red">
        <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Straße</rdf:li>
        <rdf:li xml:lang="ja">道</rdf:li><rdf:li xml:lang="ar">طريق</rdf:li></rdf:Alt></dc:title>
        <own:Parts><rdf:Seq><rdf:li rdf:parseType="Resource"><own:x>1</own:x></rdf:li>
        </rdf:Seq></own:Parts></rdf:Description><rdf:Description
        xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Label="Blue"/></rdf:RDF></x:xmpmeta>"#;
    let image = crate::Rgb8 {
        width: 8,
        height: 8,
        pixels: (0..192).collect(),
    };
    let packet = Entry(0x02BC, 1, PACKET.bytes().map(u32::from).collect());
    let picture = Picture::rgb8(&image, crate::ColorSpace::Srgb);
    let old = Xmp::parse(PACKET.as_bytes()).unwrap();
    let file = match codec {
        Codec::Png => dng(&[packet]).0,
        // `updated` itself puts the packet in, as `Export` would not take what is unknown.
        codec => {
            let file = Export::new(codec).encode(&picture).unwrap();
            let all = old.clone();
            let put = |xmp: &mut Xmp| {
                *xmp = all;
                Ok(())
            };
            updated(&file, put, Redact::default()).unwrap()
        }
    };
    let label = |xmp: &mut Xmp| {
        let mut said = Editorial::from_xmp(xmp);
        said.set(Field::Label, "Green");
        said.write_to(xmp)
    };
    let out = updated(&file, label, Redact::default()).unwrap();
    let xmp = read(&out).unwrap().xmp.unwrap();
    let labels = xmp.properties.iter().filter(|p| p.name == "Label");
    let labels: Vec<_> = labels.map(|p| p.as_text()).collect();
    expect_that!(labels, eq(&[Some("Green")]));
    for (space, name) in [
        (ns::DC, "title"),
        ("http://example.com/own/", "Plain"),
        ("http://example.com/own/", "Parts"),
    ] {
        expect_that!(xmp.get(space, name), eq(old.get(space, name)));
    }
    let decoded = |file: &[u8]| crate::decode(file).map(|raw| raw.data);
    expect_that!(decoded(&out), eq(&decoded(&file)));
}

/// Nokia's and Microsoft's phones have several, for the kinds of light.
#[gtest]
fn a_redacted_dng_keeps_its_other_camera_profiles() {
    let matrix = [9, 10, 0, 1, 0, 1, 0, 1, 1, 1, 0, 1, 0, 1, 0, 1, 1, 1];
    let table = directory(
        8,
        &[text(0xC6F8, "Halogen"), Entry(0xC621, 10, matrix.to_vec())],
    );
    let profile = [b"IIRC\x08\0\0\0", &table[..]].concat();
    let at = dng(&[Entry(0xC6F5, 4, vec![0])]).0.len();
    let mut file = dng(&[Entry(0xC6F5, 4, vec![at as u32])]).0;
    file.extend(&profile);
    let out = updated(&file, says("A longer caption"), Redact::ALL).unwrap();
    let place = read(&out)
        .unwrap()
        .tags
        .into_iter()
        .find(|t| t.id == 0xC6F5);
    expect_that!(place.unwrap().value, eq(&Value::Long(vec![at as u32])));
    expect_that!(out[at..at + profile.len()], eq(&profile[..]));
}

/// All of its table stays, and nothing after it that is not its own.
#[gtest]
fn a_redacted_dng_keeps_no_more_than_a_profile() {
    let mut table = directory(8, &[Entry(0xC65A, 3, vec![17]), Entry(0xC65B, 3, vec![21])]);
    let end = table.len();
    table[end - 4..].fill(7);
    let profile = [b"IIRC\x08\0\0\0", &table[..]].concat();
    let at = dng(&[Entry(0xC6F5, 4, vec![0])]).0.len();
    let mut file = dng(&[Entry(0xC6F5, 4, vec![at as u32])]).0;
    file.extend(&profile);
    file.extend([9; 64]);
    let out = updated(&file, |_| Ok(()), Redact::ALL).unwrap();
    let (own, more) = out[at..].split_at(profile.len());
    expect_that!(own, eq(&profile[..]));
    expect_that!(more[..64], each(eq(&0)));
}

/// Blackmagic's DNGs name no maker, and have no XMP until they are given some.
#[gtest]
fn xmp_only_adds_to_what_the_directories_say_of_the_shot() {
    let mut xmp = Xmp::default();
    xmp.set(Property::text(ns::TIFF, "Make", "Maker"));
    xmp.set(Property::text(ns::TIFF, "Model", "Two"));
    let packet = xmp.to_packet().unwrap().bytes().map(u32::from).collect();
    let fields = [text(MODEL, "One"), Entry(0x02BC, 1, packet)];
    let file = [b"II*\0\x08\0\0\0", &directory(8, &fields)[..]].concat();
    let shot = crate::Shot::of(&file);
    expect_that!(shot.make, some(eq("Maker")));
    expect_that!(shot.model, some(eq("One")));
}

#[rstest]
#[case::longer("A longer caption: Ünï 道")]
#[case::shorter("C")]
#[gtest]
fn a_changed_dng_keeps_all_else(#[case] caption: &str) {
    let (file, samples) = dng(&[]);
    let before = read(&file).unwrap();
    expect_that!(before.body_serial, some(eq(SERIAL)));
    expect_true!(before.gps.is_some());
    expect_that!(before.editorial.text(Field::Caption), some(eq("Old")));
    let out = updated(&file, says(caption), Redact::default()).unwrap();
    let after = read(&out).unwrap();
    expect_that!(after.editorial.text(Field::Caption), some(eq(caption)));
    expect_that!(after.conflicts, is_empty());
    expect_that!(crate::decode(&out).unwrap().data, eq(&samples));
    // Every other tag, where it was: a maker note's offsets still lead where they did.
    for tag in before.tags.iter().filter(|t| t.id != 0x010E) {
        let kept = after
            .tags
            .iter()
            .find(|t| (t.id, &t.directory) == (tag.id, &tag.directory));
        let kept = kept.unwrap_or_else(|| panic!("{tag:?} is gone"));
        expect_that!(kept.value, eq(&tag.value));
        if tag.value.len() > 4 {
            expect_that!(kept.offset, eq(tag.offset));
        }
    }
    let note = after.tags.iter().find(|t| t.directory.ends_with("Note"));
    expect_that!(note.and_then(Tag::text), some(eq("a note's text")));
    // The same again changes nothing.
    let again = updated(&out, says(caption), Redact::default()).unwrap();
    expect_true!(again == out);
}

pub(super) fn holds(file: &[u8], text: &str) -> bool {
    file.windows(text.len()).any(|w| w == text.as_bytes())
}

#[gtest]
fn a_redacted_dng_has_no_place_or_serial_left() {
    let (file, samples) = dng(&[]);
    expect_true!(holds(&file, SERIAL));
    let out = updated(&file, |_| Ok(()), Redact::ALL).unwrap();
    expect_false!(holds(&out, SERIAL));
    expect_false!(holds(&out, "note's"));
    let after = read(&out).unwrap();
    expect_that!(after.gps, none());
    expect_that!(after.body_serial, none());
    expect_false!(after.tags.iter().any(|t| t.namespace == Namespace::Gps));
    expect_that!(after.shot.iso, some(eq(400)));
    expect_that!(after.editorial.text(Field::Caption), some(eq("Old")));
    expect_that!(crate::decode(&out).unwrap().data, eq(&samples));

    // The place alone leaves the serial number.
    let place = Redact {
        location: true,
        ..Default::default()
    };
    let after = read(&updated(&file, |_| Ok(()), place).unwrap()).unwrap();
    expect_that!(after.gps, none());
    expect_that!(after.body_serial, some(eq(SERIAL)));

    // And the serial number the place.
    let camera = Redact {
        identifiers: true,
        ..Default::default()
    };
    let after = read(&updated(&file, |_| Ok(()), camera).unwrap()).unwrap();
    expect_that!(after.gps, some(anything()));
    expect_that!(after.body_serial, none());
}

/// Where readers look for it: after EXIF, which must come first, and any JFIF before that.
#[gtest]
fn new_xmp_goes_after_exif() {
    let out = updated(&jpeg(), says("New"), Redact::default()).unwrap();
    let kinds = jpeg_file::segments(&out);
    expect_true!(out[kinds[0].start..].starts_with(jpeg_file::EXIF));
    expect_true!(out[kinds[1].start..].starts_with(jpeg_file::XMP));
}

#[gtest]
fn what_cannot_be_done_safely_is_refused() {
    let refused = |file: &[u8], redact| {
        let got = updated(file, says("a"), redact);
        matches!(
            got,
            Err(crate::Error::Unsupported(_) | crate::Error::Damaged(_))
        )
    };
    // A serial number where nothing says there is one.
    let (file, _) = dng(&[text(0xEEEF, SERIAL)]);
    expect_true!(refused(&file, Redact::ALL));
    expect_false!(refused(&file, Redact::default()));
    // XMP that does not read must not be lost.
    let (file, _) = dng(&[Entry(0x02BC, 1, b"<x:xmpmeta".map(u32::from).to_vec())]);
    expect_true!(refused(&file, Redact::default()));
    // Raw files that are not DNGs.
    expect_true!(refused(
        &camera("NIKON", "D1", b"", &[Entry(1, 4, vec![0])]),
        Redact::default()
    ));
}

/// A JPEG with EXIF, a comment, IPTC, a profile, `mpf`'s directory of pictures, and one after it.
pub(super) fn jpeg() -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8];
    let mut add = |marker, name: &[u8], body: &[u8]| {
        let len = (name.len() + body.len() + 2) as u16;
        out.extend([0xFF, marker]);
        out.extend(len.to_be_bytes());
        out.extend(name);
        out.extend(body);
    };
    let fields = [text(0x010E, "Old"), text(0xC62F, SERIAL)];
    let exif = [b"II*\0\x08\0\0\0", &directory(8, &fields)[..]].concat();
    add(jpeg_file::APP1, jpeg_file::EXIF, &exif);
    let record = iptc::tests::record(2, 120, b"Old");
    let records = iptc::updated(&[], &iptc::editorial(&[record]));
    let blocks = iptc::with_blocks(&[], &records);
    add(jpeg_file::APP13, jpeg_file::PHOTOSHOP, &blocks);
    add(jpeg_file::APP2, jpeg_file::ICC, b"\x01\x01profile");
    // Two pictures: the first's length and the second's place are to be filled in.
    let mut pictures = [b"II*\0\x08\0\0\0", &directory(8, &[])[..]].concat();
    let entries: Vec<u32> = vec![0; 32];
    pictures = [&pictures[..8], &directory(8, &[Entry(0xB002, 7, entries)])].concat();
    add(jpeg_file::APP2, b"MPF\0", &pictures);
    add(0xFE, b"", SERIAL.as_bytes());
    add(0xC0, b"", &[8, 0, 8, 0, 8, 1, 1, 0x11, 0]);
    add(jpeg_file::SOS, b"", &[1, 1, 0, 0, 63, 0]);
    out.extend([1, 2, 0xFF, 0, 3, 0xFF, 0xD9]);
    let at = out.windows(4).position(|w| w == b"MPF\0").unwrap() + 4;
    let entry = at + 8 + 2 + 12 + 4;
    let (first, second) = (out.len() as u32, (out.len() - at) as u32);
    out[entry + 4..entry + 8].copy_from_slice(&first.to_le_bytes());
    out[entry + 16 + 8..entry + 16 + 12].copy_from_slice(&second.to_le_bytes());
    out.extend(b"\xFF\xD8second");
    out
}

/// Where the second picture is by the directory of pictures.
fn second(file: &[u8]) -> &[u8] {
    let at = file.windows(4).position(|w| w == b"MPF\0").unwrap() + 4;
    let word = |i: usize| {
        let bytes = file[at + 26 + i..].first_chunk().unwrap();
        u32::from_le_bytes(*bytes) as usize
    };
    assert_eq!(word(4), at + word(24));
    &file[at + word(24)..]
}

#[gtest]
fn a_changed_jpeg_says_it_everywhere_and_keeps_its_picture() {
    let file = jpeg();
    expect_that!(second(&file), eq(b"\xFF\xD8second"));
    let caption = "A longer caption: Ünï 道";
    let out = updated(&file, says(caption), Redact::default()).unwrap();
    let after = read(&out).unwrap();
    expect_that!(after.conflicts, is_empty());
    let captions: Vec<_> = after
        .sources
        .iter()
        .map(|(_, e)| e.text(Field::Caption).unwrap())
        .collect();
    expect_that!(captions, eq(&[caption; 3]));
    let scan = b"\x01\x02\xFF\0\x03\xFF\xD9";
    expect_true!(out.windows(scan.len()).any(|w| w == scan));
    expect_that!(after.icc, some(eq(b"profile")));
    expect_that!(second(&out), eq(b"\xFF\xD8second"));
    expect_true!(holds(&out, SERIAL));
    let again = updated(&out, says(caption), Redact::default()).unwrap();
    expect_true!(again == out);
}

/// `jpeg`, with `segment` after its first two bytes.
pub(super) fn with_segment(jpeg: &[u8], marker: u8, parts: &[&[u8]]) -> Vec<u8> {
    let segment = jpeg_file::tests::segment(marker, &parts.concat());
    [&jpeg[..2], &segment, &jpeg[2..]].concat()
}

/// The name of the further segments in [`split`].
const SPLIT: &str = "0123456789ABCDEF0123456789ABCDEF";

/// A JPEG whose XMP is `main`, and goes on in further segments with `more`.
fn split(main: Vec<Property>, more: Vec<Property>) -> Vec<u8> {
    let mut main = Xmp { properties: main };
    main.set(Property::text(ns::XMP_NOTE, "HasExtendedXMP", SPLIT));
    let more = Xmp { properties: more }.to_sidecar().unwrap();
    let parts: Vec<&[u8]> = more.as_bytes().chunks(60_000).collect();
    // Without its directory of pictures, which would have to be moved.
    let mut file = updated(&jpeg(), |_| Ok(()), Redact::ALL).unwrap();
    let mut at = more.len();
    for part in parts.iter().rev() {
        at -= part.len();
        let numbers = [more.len() as u32, at as u32].map(u32::to_be_bytes);
        let head = [SPLIT.as_bytes(), numbers.as_flattened()].concat();
        let body: [&[u8]; 3] = [jpeg_file::EXTENDED_XMP, &head, part];
        file = with_segment(&file, jpeg_file::APP1, &body);
    }
    let main = main.to_packet().unwrap();
    with_segment(&file, jpeg_file::APP1, &[jpeg_file::XMP, main.as_bytes()])
}

#[gtest]
fn xmp_that_goes_on_in_further_segments_is_changed_too() {
    let label = Property::text(ns::XMP, "Label", "Red");
    let settings = |n: usize| Property::text(ns::CAMERA_RAW, "Settings", &"x".repeat(n));
    let city = Property::text(ns::PHOTOSHOP, "City", "Paris");
    let texts = |file: &[u8]| {
        let xmp = read(file).unwrap().xmp.unwrap();
        let text = |space, name| xmp.text(space, name).map(str::len);
        (
            text(ns::XMP, "Label"),
            text(ns::CAMERA_RAW, "Settings"),
            text(ns::PHOTOSHOP, "City"),
        )
    };
    let extended = |file: &[u8]| {
        let found = jpeg_file::named(file, jpeg_file::APP1, jpeg_file::EXTENDED_XMP);
        found.concat()
    };
    let relabel = |xmp: &mut Xmp| {
        xmp.set(Property::text(ns::XMP, "Label", "Yellow"));
        Ok(())
    };
    let small = split(vec![label.clone()], vec![settings(9), city.clone()]);
    let large = split(vec![label.clone()], vec![settings(90_000), city.clone()]);
    expect_that!(texts(&large), eq((Some(3), Some(90_000), Some(5))));

    // What a change leaves alone stays where it was, however long.
    let out = updated(&large, relabel, Redact::default()).unwrap();
    expect_that!(texts(&out), eq((Some(6), Some(90_000), Some(5))));
    expect_that!(extended(&out), eq(&extended(&large)));

    // What it takes out is gone, and the rest is kept, in one segment if it has room.
    let leave = |xmp: &mut Xmp| {
        expect_true!(xmp.remove(ns::PHOTOSHOP, "City"));
        Ok(())
    };
    let out = updated(&small, leave, Redact::default()).unwrap();
    expect_that!(texts(&out), eq((Some(3), Some(9), None)));
    expect_that!(extended(&out), is_empty());
    expect_false!(holds(&out, "Paris"));
    expect_false!(holds(&out, "HasExtendedXMP"));
    let out = updated(&large, leave, Redact::default()).unwrap();
    expect_that!(texts(&out), eq((Some(3), Some(90_000), None)));
    expect_false!(holds(&out, "Paris"));
    expect_false!(holds(&out, SPLIT));

    // What makes the first too long goes on too, beside what did.
    let longer = |xmp: &mut Xmp| {
        xmp.set(Property::text(ns::DC, "source", &"y".repeat(70_000)));
        Ok(())
    };
    for (file, settings) in [(&jpeg(), None), (&large, Some(90_000))] {
        let out = updated(file, longer, Redact::default()).unwrap();
        let after = read(&out).unwrap();
        let xmp = after.xmp.unwrap();
        expect_that!(xmp.text(ns::DC, "source").map(str::len), some(eq(70_000)));
        expect_that!(xmp.get(ns::XMP_NOTE, "HasExtendedXMP"), none());
        expect_false!(holds(&out, SPLIT));
        expect_that!(texts(&out).1, eq(settings));
        let picture = b"\x01\x02\xFF\0\x03";
        expect_true!(out.windows(5).any(|w| w == picture));
    }
    expect_that!(
        second(&updated(&jpeg(), longer, Redact::default()).unwrap()),
        eq(b"\xFF\xD8second")
    );

    // One whose further segments are not all there keeps what there is, or is refused.
    let at = large
        .windows(32)
        .rposition(|w| w == SPLIT.as_bytes())
        .unwrap();
    let mut torn = large.clone();
    torn[at + 39] ^= 1;
    let out = updated(&torn, relabel, Redact::default()).unwrap();
    expect_that!(extended(&out), eq(&extended(&torn)));
    expect_true!(updated(&torn, longer, Redact::default()).is_err());

    // A redacted copy keeps the rest too.
    let place = Redact {
        location: true,
        ..Default::default()
    };
    for (file, kept) in [(&small, Some(9)), (&large, Some(90_000))] {
        let out = updated(file, |_| Ok(()), place).unwrap();
        expect_that!(texts(&out), eq((Some(3), kept, None)));
        expect_false!(holds(&out, "Paris"));
    }
}

/// Metadata where only a hostile or careless writer puts it, all of it naming a place.
#[gtest]
fn a_redacted_file_has_no_place_left_anywhere() {
    let place = Redact {
        location: true,
        ..Default::default()
    };
    let city = Property::text(ns::PHOTOSHOP, "City", "Paris");
    let xmp = Xmp {
        properties: vec![city],
    };
    let packet = xmp.to_packet().unwrap();
    let bytes = |b: &[u8]| b.iter().map(|b| u32::from(*b)).collect::<Vec<_>>();
    let records = iptc::editorial(&[iptc::tests::record(2, 90, b"Paris!")]);
    let iptc_place = iptc::updated(&[], &records);
    // In EXIF's first directory, which TIFF files have it in.
    let fields = [
        Entry(0x02BC, 1, bytes(packet.as_bytes())),
        Entry(0x83BB, 7, bytes(&iptc_place)),
        Entry(0x8649, 1, bytes(b"8BIM Paris")),
    ];
    let exif = [b"II*\0\x08\0\0\0", &directory(8, &fields)[..]].concat();
    let mut file = with_segment(&jpeg(), jpeg_file::APP1, &[jpeg_file::EXIF, &exif]);
    // And between two scans.
    let scan = b"\x01\x02\xFF\0\x03";
    let at = file.windows(5).position(|w| w == scan).unwrap() + 5;
    let hidden: [&[u8]; 2] = [jpeg_file::XMP, packet.as_bytes()];
    let table = jpeg_file::tests::segment(0xC4, &[7; 20]);
    let between = [
        jpeg_file::tests::segment(jpeg_file::APP1, &hidden.concat()),
        jpeg_file::tests::segment(0xFE, b"Paris"),
        table.clone(),
        jpeg_file::tests::segment(jpeg_file::SOS, &[1, 1, 0, 0, 63, 0]),
        vec![4, 5],
    ];
    file.splice(at..at, between.concat());
    expect_true!(holds(&file, "Paris"));

    let out = updated(&file, |_| Ok(()), place).unwrap();
    expect_false!(holds(&out, "Paris"));
    // The picture's own segments stay.
    let end = [&table[..], &between[3], &[4, 5, 0xFF, 0xD9]].concat();
    expect_true!(out.ends_with(&end));

    // The same picture inside a DNG.
    let end = jpeg_file::whole(&file).unwrap().1;
    let inside = jpeg_file::tests::segment(0, &file[..end]);
    let (dng, _) = dng(&[]);
    let at = dng.len() as u32;
    let first = u32::from_le_bytes(*dng[4..].first_chunk().unwrap()) as usize;
    let n = usize::from(u16::from_le_bytes([dng[first], dng[first + 1]]));
    let next = first + 2 + n * 12;
    let mut dng = [dng, inside[4..].to_vec()].concat();
    let ifd = dng.len() as u32;
    dng[next..next + 4].copy_from_slice(&ifd.to_le_bytes());
    let preview = [
        Entry(0x0103, 3, vec![6]),
        Entry(0x0201, 4, vec![at]),
        Entry(0x0202, 4, vec![end as u32]),
    ];
    dng.extend(directory(dng.len(), &preview));
    expect_true!(holds(&dng, "Paris"));
    let out = updated(&dng, |_| Ok(()), place).unwrap();
    expect_false!(holds(&out, "Paris"));
    expect_true!(out.windows(table.len()).any(|w| w == table));
}

#[gtest]
fn a_redacted_jpeg_ends_with_its_picture() {
    let out = updated(&jpeg(), |_| Ok(()), Redact::ALL).unwrap();
    expect_false!(holds(&out, SERIAL));
    expect_false!(holds(&out, "second"));
    expect_true!(out.ends_with(&[3, 0xFF, 0xD9]));
    let after = read(&out).unwrap();
    expect_that!(after.editorial.text(Field::Caption), some(eq("Old")));
    expect_that!(after.icc, some(eq(b"profile")));
}

proptest! {
    /// Whatever a damaged file says, it is read or refused, and changing it does not panic.
    #[test]
    fn damaged_files_are_read_or_refused(
        which in 0..4usize,
        hits in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..12),
        cut in any::<prop::sample::Index>(),
        cuts in any::<bool>(),
    ) {
        let mut file = match which {
            0 => dng(&[]).0,
            1 => jpeg(),
            2 => camera("Canon", "Canon EOS R5", b"", &[
                Entry(0x01, 3, vec![5; 30]),
                Entry(0x26, 3, vec![3; 40]),
                Entry(0x4018, 4, vec![1; 5]),
            ]),
            _ => camera("SONY", "ILCE-7M3", b"SONY DSC \0\0\0", &[
                Entry(0x9050, 7, vec![7; 300]),
                Entry(0x940C, 7, vec![7; 30]),
                Entry(0x2027, 3, vec![7; 4]),
            ]),
        };
        // Most of a file is where a change does something: its first part.
        let head = file.len().min(700);
        for (at, byte) in hits {
            file[at.index(head)] = byte;
        }
        if cuts {
            file.truncate(cut.index(file.len()));
        }
        let _ = read(&file);
        let _ = updated(&file, says("a"), Redact::default());
        let _ = updated(&file, |_| Ok(()), Redact::ALL);
    }
}

/// A DNG, a JPEG and a camera's TIFF that say much, and a sidecar.
pub(crate) fn fuzz_seeds() -> Vec<(&'static str, Vec<u8>)> {
    let mut xmp = Xmp::default();
    says("A caption: Ünï 道")(&mut xmp).unwrap();
    #[cfg(feature = "edit")]
    xmp.set_recipe(&Default::default());
    let note = [text(0x95, "EF50mm f/1.8"), Entry(1, 3, vec![2, 1])];
    let label = |name| Property::text(ns::XMP, name, "Red");
    let own = [
        (
            "extended.jpg",
            split(vec![label("Label")], vec![label("More")]),
        ),
        ("photo.dng", dng(&[]).0),
        ("photo.jpg", jpeg()),
        ("photo.tif", camera("Canon", "Canon EOS R5", b"", &note)),
        ("photo.xmp", xmp.to_sidecar().unwrap().into_bytes()),
    ];
    [own.to_vec(), super::maker::tests::fuzz_seeds()].concat()
}

/// A packet goes in one segment up to the last byte there is, and in two for one more.
#[gtest]
fn a_packet_of_the_longest_segment_is_whole() {
    let place = Redact {
        location: true,
        ..Default::default()
    };
    let made = |n: usize| {
        let long = Property::text(ns::DC, "source", &"x".repeat(n));
        let file = split(vec![], vec![long]);
        let out = updated(&file, |_| Ok(()), place).unwrap();
        let packet = jpeg_file::named(&out, jpeg_file::APP1, jpeg_file::XMP)[0].len();
        let xmp = read(&out).unwrap().xmp.unwrap();
        expect_that!(xmp.text(ns::DC, "source").map(str::len), some(eq(n)));
        let more = jpeg_file::named(&out, jpeg_file::APP1, jpeg_file::EXTENDED_XMP);
        (packet, more.len())
    };
    let (packet, _) = made(1);
    let most = 1 + 0xFFFF - 2 - jpeg_file::XMP.len() - packet;
    expect_that!(made(most).1, eq(0));
    expect_that!(made(most + 1).1, eq(1));
}
