//! What each maker's container says of its photo, read whole and in parts: the seed files, with
//! the metadata and the preview a camera writes put into them here.

use super::tests::{directory, text};
use super::*;
use crate::camera::{MAKE, MODEL};
use crate::codecs::jpeg_strips::tests::jpeg;
use crate::dng::tests::Field as Entry;
use crate::inspect::{Encoding, PreviewColor, inspect, inspect_from};
use crate::jpeg_file::tests::segment;
use crate::tiff::tags::{EXIF_IFD, ORIENTATION};
use googletest::prelude::*;
use std::io::Cursor;

const PACKET: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4"/></rdf:RDF></x:xmpmeta>"#;

fn seed(name: &str) -> Vec<u8> {
    let mut all = crate::seeds::all_seeds().into_iter();
    all.find(|s| s.0 == name).unwrap().1
}

/// A TIFF of `main`, `exif` and `gps`.
pub(super) fn tiff(main: &[Entry], exif: &[Entry], gps: &[Entry]) -> Vec<u8> {
    let main = |a, b| {
        let places = [Entry(EXIF_IFD, 4, vec![a]), Entry(0x8825, 4, vec![b])];
        directory(8, &[main, &places].concat())
    };
    let at = 8 + main(0, 0).len();
    let exif = directory(at, exif);
    let next = at + exif.len();
    let main = main(at as u32, next as u32);
    [b"II*\0\x08\0\0\0", &main[..], &exif, &directory(next, gps)].concat()
}

/// The EXIF of a camera of `make`, turned a quarter, that took this at f/2.8.
fn exif(make: &str) -> Vec<u8> {
    let main = [
        text(MAKE, make),
        text(MODEL, "One"),
        Entry(ORIENTATION, 3, vec![6]),
    ];
    let shot = [
        Entry(0x829D, 5, vec![28, 10]),
        Entry(0x920A, 5, vec![35, 1]),
        Entry(0xA001, 3, vec![1]),
    ];
    tiff(&main, &shot, &[])
}

/// A 16 x 8 JPEG with `make`'s EXIF and an XMP packet.
fn picture(make: &str) -> Vec<u8> {
    let own = jpeg(16, 8, true, 0, 7);
    let about = segment(0xE1, &[&b"Exif\0\0"[..], &exif(make)].concat());
    let packet = [&b"http://ns.adobe.com/xap/1.0/\0"[..], PACKET.as_bytes()].concat();
    [&own[..2], &about, &segment(0xE1, &packet), &own[2..]].concat()
}

fn le32(v: usize) -> [u8; 4] {
    (v as u32).to_le_bytes()
}

fn be32(v: usize) -> [u8; 4] {
    (v as u32).to_be_bytes()
}

fn le_at(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes(*bytes[at..].first_chunk().unwrap()) as usize
}

/// Checks that a file reads the same whole and in parts, and gives what it says.
fn told(file: &[u8]) -> (crate::Inspection, Metadata) {
    let whole = inspect(file).unwrap();
    expect_that!(inspect_from(Cursor::new(file)), ok(eq(&whole)));
    let all = read(file).unwrap();
    let mut parts = read_from(Cursor::new(file)).unwrap();
    // The pictures are not read, but are as listed.
    for (part, whole) in parts.tags.iter_mut().zip(&all.tags) {
        if part.value == Value::Unread {
            part.value = whole.value.clone();
        }
    }
    expect_that!(parts, eq(&all));
    // Every tag is where it is said to be.
    for tag in all.tags.iter().filter(|t| t.value != Value::Unread) {
        expect_that!(tag.offset + tag.value.len(), le(file.len()), "{tag:?}");
    }
    (whole, all)
}

/// Checks the preview, and that it comes out as it went in.
fn shows(file: &[u8], inspection: &crate::Inspection, picture: &[u8]) {
    let [preview] = inspection.previews.as_slice() else {
        panic!("{:?}", inspection.previews);
    };
    expect_that!((preview.width, preview.height), eq((16, 8)));
    expect_that!(preview.orientation, some(eq(6)));
    expect_that!(preview.color, eq(PreviewColor::Srgb));
    expect_that!(preview.encoding, eq(Encoding::Jpeg));
    expect_that!(
        (preview.len(), preview.is_empty()),
        eq((picture.len(), false))
    );
    expect_that!(preview.extract(file), ok(eq(picture)));
}

fn rating(metadata: &Metadata) -> Option<&FieldValue> {
    metadata.editorial.get(Field::Rating)
}

fn listed(metadata: &Metadata, directory: &str) -> Vec<(u32, usize)> {
    let own = metadata.tags.iter().filter(|t| t.directory == directory);
    own.map(|t| (t.id, t.count)).collect()
}

/// Every seed, in parts as whole.
#[gtest]
fn metadata_is_the_same_read_in_parts() {
    for (name, file) in crate::seeds::all_seeds() {
        let (_, all) = told(&file);
        expect_that!(all.shot, eq(&crate::Shot::of(&file)), "{name}");
    }
}

#[gtest]
fn a_raf_says_it_in_its_preview() {
    let mut file = seed("compressed.raf");
    let picture = picture("FUJIFILM");
    let at = file.len();
    file[84..88].copy_from_slice(&be32(at));
    file[88..92].copy_from_slice(&be32(picture.len()));
    file.extend(&picture);
    // A table of one more tag.
    let table = [&be32(1)[..], &[1, 0x10, 0, 4, 0, 1, 0, 2]].concat();
    let at = file.len();
    file[92..96].copy_from_slice(&be32(at));
    file[96..100].copy_from_slice(&be32(table.len()));
    file.extend(&table);
    let (inspection, all) = told(&file);
    shows(&file, &inspection, &picture);
    expect_that!(inspection.orientation, eq(6));
    expect_that!(inspection.shot.aperture, some(eq(2.8)));
    expect_that!(all.focal_length, some(eq(35.0)));
    expect_that!(rating(&all), some(eq(&FieldValue::Number(4))));
    expect_that!(listed(&all, "RAF"), elements_are![eq(&(0x110, 4))]);
    expect_that!(listed(&all, "RAF/IFD0"), not(is_empty()));
}

/// An X3F with `more` sections of a kind and their bytes.
fn x3f(more: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut file = seed("merrill.x3f");
    let old = le_at(&file, file.len() - 4);
    let n = le_at(&file, old + 8);
    let mut entries = file[old + 12..old + 12 + 12 * n].to_vec();
    let head = file[old..old + 8].to_vec();
    for (kind, section) in more {
        entries.extend([le32(file.len()), le32(section.len()), **kind].concat());
        file.extend(section);
    }
    let at = file.len();
    file.extend([&head[..], &le32(n + more.len()), &entries, &le32(at)].concat());
    file
}

fn properties(list: &[(&str, &str)]) -> Vec<u8> {
    let (mut places, mut words) = (Vec::new(), Vec::new());
    for word in list.iter().flat_map(|(name, value)| [name, value]) {
        places.extend(le32(words.len() / 2));
        words.extend(word.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    }
    let head = [&b"SECp"[..], &[0, 0, 2, 0], &le32(list.len()), &[0; 12]].concat();
    [head, places, words].concat()
}

#[gtest]
fn an_x3f_says_it_in_its_preview_or_its_properties() {
    let picture = picture("SIGMA");
    let kind = [&b"SECi"[..], &[0, 0, 2, 0], &le32(2), &le32(0x12), &[0; 12]].concat();
    let file = x3f(&[(b"IMA2", [&kind[..], &picture].concat())]);
    let (inspection, all) = told(&file);
    shows(&file, &inspection, &picture);
    expect_that!(inspection.shot.make.as_deref(), some(eq("SIGMA")));
    expect_that!(all.focal_length, some(eq(35.0)));
    expect_that!(rating(&all), some(eq(&FieldValue::Number(4))));

    let list = [
        ("CAMMANUF", "SIGMA"),
        ("FLENGTH", "50"),
        ("FLEQ35MM", "85"),
        ("EXPCOMP", "-0.7"),
        ("CAMSERIAL", " 1003 "),
        ("FIRMVERS", "1.0"),
    ];
    let (inspection, all) = told(&x3f(&[(b"PROP", properties(&list))]));
    expect_that!(inspection.shot.make.as_deref(), some(eq("SIGMA")));
    expect_that!(
        (all.focal_length, all.focal_length_35mm),
        eq((Some(50.0), Some(85.0)))
    );
    expect_that!(all.exposure_bias, some(eq(-0.7)));
    expect_that!(all.body_serial.as_deref(), some(eq("1003")));
    expect_that!(all.camera.firmware.as_deref(), some(eq("1.0")));
    let first = &all.tags[all.tags.len() - 6];
    expect_that!((&*first.directory, first.id), eq(("PROP", 0)));
    expect_that!(first.name.as_deref(), some(eq("CAMMANUF")));
    let shutter = |list: &[_]| told(&x3f(&[(b"PROP", properties(list))])).0.shot.shutter;
    let read = ("EXPTIME", "20940");
    expect_that!(shutter(&[read]), some(eq(0.02094)));
    expect_that!(shutter(&[read, ("SHUTTER", "0.006")]), some(eq(0.006)));
    let blank = [("FLENGTH", "0"), ("FLEQ35MM", "0"), ("CAMSERIAL", "")];
    let (_, all) = told(&x3f(&[(b"PROP", properties(&blank))]));
    expect_that!((all.focal_length, all.focal_length_35mm), eq((None, None)));
    expect_that!(all.body_serial, none());
}

#[gtest]
fn a_crw_says_it_in_its_records() {
    let picture = picture("Canon");
    let built = |angle: usize| {
        let mut file = seed("canon.crw");
        let old = 26 + le_at(&file, file.len() - 4);
        let mut list = file[old + 2..file.len() - 4].to_vec();
        file.truncate(old);
        for entry in list.as_chunks::<10>().0 {
            if entry[..2] == 0x1810u16.to_le_bytes() {
                let info = 26 + le_at(entry, 6);
                file[info + 12..info + 16].copy_from_slice(&le32(angle));
            }
        }
        // A heap in the heap, of the camera's names.
        let names = b"Canon\0Canon EOS D30\0";
        let mut inner = names.to_vec();
        inner.extend(
            [
                &[1, 0][..],
                &0x080Au16.to_le_bytes(),
                &le32(names.len()),
                &le32(0),
            ]
            .concat(),
        );
        inner.extend(le32(names.len()));
        for (tag, data) in [(0x2007u16, &picture), (0x300A, &inner)] {
            list.extend(
                [
                    &tag.to_le_bytes()[..],
                    &le32(data.len()),
                    &le32(file.len() - 26),
                ]
                .concat(),
            );
            file.extend(data);
        }
        let at = file.len() - 26;
        file.extend(((list.len() / 10) as u16).to_le_bytes());
        file.extend(list);
        file.extend(le32(at));
        file
    };
    for (angle, orientation) in [(0, 1), (90, 6), (180, 3), (270, 8)] {
        expect_that!(inspect(&built(angle)).unwrap().orientation, eq(orientation));
    }
    let file = built(90);
    let (inspection, all) = told(&file);
    shows(&file, &inspection, &picture);
    expect_that!(inspection.shot.model.as_deref(), some(eq("Canon EOS D30")));
    expect_that!(listed(&all, "CIFF"), contains(eq(&(0x2007, picture.len()))));
}

/// The camera overwrites the first byte of its preview.
#[gtest]
fn an_mrw_says_it_in_its_header() {
    let picture = picture("KONICA MINOLTA");
    let about = |at: usize| {
        let main = [
            text(MAKE, "KONICA MINOLTA"),
            Entry(ORIENTATION, 3, vec![8]),
            Entry(0x201, 4, vec![at as u32]),
            Entry(0x202, 4, vec![picture.len() as u32]),
        ];
        tiff(&main, &[Entry(0x920A, 5, vec![28, 1])], &[])
    };
    let mut block = about(about(0).len());
    block.push(0);
    block.extend(&picture[1..]);
    let mut file = seed("minolta.mrw");
    let end = 8 + u32::from_be_bytes(*file[4..].first_chunk().unwrap()) as usize;
    file.splice(
        end..end,
        [&b"\0TTW"[..], &be32(block.len()), &block].concat(),
    );
    let len = end + block.len();
    file[4..8].copy_from_slice(&be32(len));
    let (inspection, all) = told(&file);
    shows(&file, &inspection, &picture);
    expect_that!(inspection.orientation, eq(8));
    expect_that!(all.focal_length, some(eq(28.0)));
    expect_that!(listed(&all, "TTW/IFD0"), not(is_empty()));
}

#[gtest]
fn an_iiq_says_it_in_its_own_directory() {
    let built = |flip: usize| {
        let mut file = seed("phaseone.iiq");
        let old = 8 + le_at(&file, 16);
        let n = le_at(&file, old);
        let mut entries = file[old + 8..old + 8 + 16 * n].to_vec();
        let mut held = |tag: usize, size: usize, value: [u8; 4]| {
            entries.extend([le32(tag), le32(1), le32(size), value].concat());
        };
        held(0x100, 4, le32(flip));
        held(0x403, 4, 80f32.to_le_bytes());
        held(0x402, 4, (-0.5f32).to_le_bytes());
        for (tag, words) in [
            (0x102, "GX000123"),
            (0x203, "Capture 12"),
            (0x301, "P45, 5.1"),
            (0x412, "80mm f/2.8"),
        ] {
            held(tag, words.len() + 1, le32(file.len() - 8));
            file.extend(words.bytes().chain([0]));
        }
        let at = file.len() - 8;
        file[16..20].copy_from_slice(&le32(at));
        file.extend([&le32(entries.len() / 16)[..], &[0; 4], &entries].concat());
        file
    };
    for (flip, orientation) in [(0, 1), (1, 6), (2, 3), (3, 8)] {
        expect_that!(inspect(&built(flip)).unwrap().orientation, eq(orientation));
    }
    let (inspection, all) = told(&built(0));
    expect_that!(inspection.previews, is_empty());
    expect_that!(
        (all.focal_length, all.exposure_bias),
        eq((Some(80.0), Some(-0.5)))
    );
    expect_that!(all.body_serial.as_deref(), some(eq("GX000123")));
    expect_that!(all.software.as_deref(), some(eq("Capture 12")));
    expect_that!(all.camera.firmware.as_deref(), some(eq("P45, 5.1")));
    let value = |id| {
        all.tags
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.value.clone())
    };
    // Up to four bytes are in the entry itself.
    expect_that!(
        value(0x403),
        some(eq(Value::Undefined(80f32.to_le_bytes().into())))
    );
    expect_that!(
        value(0x412),
        some(eq(Value::Undefined(b"80mm f/2.8\0".into())))
    );
}

#[gtest]
fn a_cr3_says_it_in_its_boxes() {
    use crate::camera::canon::cr3::{CANON_UUID, PREVIEW_UUID, XMP_UUID};
    let boxed = |kind: &[u8; 4], body: &[u8]| [&be32(body.len() + 8), kind, body].concat();
    let own = |fields: &[Entry]| [b"II*\0\x08\0\0\0", &directory(8, fields)[..]].concat();
    let main = own(&[
        text(MAKE, "Canon"),
        text(MODEL, "Canon EOS R5"),
        Entry(ORIENTATION, 3, vec![6]),
    ]);
    let shot = own(&[Entry(0x920A, 5, vec![24, 1])]);
    let mut settings = vec![0; 30];
    settings[22] = 61182;
    let note = own(&[Entry(0x01, 3, settings)]);
    let gps = own(&[
        text(0x09, "V"),
        text(0x10, "T"),
        Entry(0x11, 5, vec![90, 1]),
    ]);
    let kinds: [(&[u8; 4], _); 4] = [
        (b"CMT1", main),
        (b"CMT2", shot),
        (b"CMT3", note),
        (b"CMT4", gps),
    ];
    let boxes = kinds.map(|(kind, body)| boxed(kind, &body)).concat();
    let about = boxed(b"uuid", &[&CANON_UUID[..], &boxes].concat());
    let picture = picture("Canon");
    let held = [&[0; 16][..], &picture].concat();
    let held = [&PREVIEW_UUID[..], &[0; 8], &boxed(b"PRVW", &held)].concat();
    let packet = boxed(b"uuid", &[&XMP_UUID[..], PACKET.as_bytes()].concat());

    // The state is in a track beside the image: a record that holds one that holds a note.
    let record = |body: &[u8], head: &[u8]| {
        let len = (4 + head.len() + body.len()) as u32;
        [&len.to_le_bytes()[..], head, body].concat()
    };
    let mut state = vec![0; 2805];
    state[2801..2804].copy_from_slice(&[0x72, 0x11, 0x01]);
    let state = own(&[Entry(0x0D, 7, state)]);
    let state = record(&state, &[0x7C, 0x92, 0, 0]);
    let state = record(&state, &[9, 0, 0, 0, 0, 0, 0, 0]);
    let track = |at: usize| {
        let size = [&[0; 4][..], &be32(state.len()), &be32(1)].concat();
        let place = [&[0; 4][..], &be32(1), &[0; 4], &be32(at)].concat();
        let table = [
            boxed(b"stsd", &[0; 8]),
            boxed(b"stsz", &size),
            boxed(b"co64", &place),
        ];
        let table = boxed(b"minf", &boxed(b"stbl", &table.concat()));
        boxed(b"trak", &boxed(b"mdia", &table))
    };
    let more = track(0).len() + about.len() + packet.len() + held.len() + 8;
    let track = track(seed("canon.cr3").len() + more);
    let about = [about, track].concat();

    // At the end of its first box, so that the samples come that much later.
    let mut file = seed("canon.cr3");
    let find = |file: &[u8], what: &[u8]| file.windows(4).position(|w| w == what).unwrap();
    let moov = find(&file, b"moov") - 4;
    let len = u32::from_be_bytes(*file[moov..].first_chunk().unwrap()) as usize;
    let place = find(&file, b"co64") + 4 + 8 + 4;
    let samples = u32::from_be_bytes(*file[place..].first_chunk().unwrap()) as usize;
    file[place..place + 4].copy_from_slice(&be32(samples + about.len()));
    file[moov..moov + 4].copy_from_slice(&be32(len + about.len()));
    file.splice(moov + len..moov + len, about);
    file.extend([packet, boxed(b"uuid", &held), state].concat());
    crate::decode(&file).unwrap();
    let (inspection, all) = told(&file);
    shows(&file, &inspection, &picture);
    expect_that!(inspection.orientation, eq(6));
    expect_that!(all.focal_length, some(eq(24.0)));
    expect_that!(rating(&all), some(eq(&FieldValue::Number(4))));
    expect_that!(
        all.camera.lens_id.unwrap().numbers,
        elements_are![eq(&61182)]
    );
    expect_that!(all.camera.shutter_count, some(eq(70_002)));
    let gps = all.gps.unwrap();
    expect_that!(gps.fix, some(eq(false)));
    let direction = gps.direction.unwrap();
    expect_that!(
        (direction.degrees, direction.magnetic),
        eq((90.0, Some(false)))
    );
}

#[gtest]
fn a_jpeg_and_what_is_compressed_whole_say_it_too() {
    let picture = picture("Acme");
    let (inspection, all) = told(&picture);
    expect_that!(
        (inspection.orientation, inspection.size),
        eq((6, Some((16, 8))))
    );
    expect_that!(all.focal_length, some(eq(35.0)));
    expect_that!(rating(&all), some(eq(&FieldValue::Number(4))));
}
