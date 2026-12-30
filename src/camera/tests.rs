type Entry = (u16, u16, u32, u32);

/// A little-endian TIFF whose IFD0 holds a `w`x`h` CFA raw of `bits`, coded `compression`,
/// in one strip. `tail(at)` gives more entries and the bytes to put at `at`, after the strip.
fn camera_file(
    make: &str,
    compression: u32,
    (w, h, bits): (u32, u32, u32),
    strip: &[u8],
    tail: impl Fn(u32) -> (Vec<Entry>, Vec<u8>),
) -> Vec<u8> {
    let make = format!("{make}\0");
    let make_at = 8 + 2 + 12 * (8 + tail(0).0.len() as u32) + 4;
    let strip_at = make_at + make.len() as u32;
    let (extra, bytes) = tail(strip_at + strip.len() as u32);
    let mut entries = vec![
        (IMAGE_WIDTH, 4, 1, w),
        (IMAGE_LENGTH, 4, 1, h),
        (BITS_PER_SAMPLE, 3, 1, bits),
        (COMPRESSION, 3, 1, compression),
        (PHOTOMETRIC, 3, 1, CFA),
        (MAKE, 2, make.len() as u32, make_at),
        (STRIP_OFFSETS, 4, 1, strip_at),
        (STRIP_BYTE_COUNTS, 4, 1, strip.len() as u32),
    ];
    entries.extend(extra);
    entries.sort_by_key(|e| e.0);
    let mut file = b"II*\0\x08\0\0\0".to_vec();
    file.extend(directory(&entries));
    file.extend(make.as_bytes());
    file.extend(strip);
    file.extend(bytes);
    file
}

/// A CR2: "CR" at byte 8, and its fourth directory's lossless JPEG of 8x4 two-component
/// samples, one slice 16 wide.
fn cr2_file() -> Vec<u8> {
    cr2_filtered(1)
}

/// [`cr2_file`] whose filter is `filter`.
fn cr2_filtered(filter: u32) -> Vec<u8> {
    let samples: Vec<u16> = (0..64).map(|i| 1000 + i % 16 * 6).collect();
    cr2_of(
        filter,
        &crate::codecs::jpeg::tests::encode(&samples, 8, 2, 12, 1),
    )
}

/// A CR2 whose raw is `stream`.
fn cr2_of(filter: u32, stream: &[u8]) -> Vec<u8> {
    let mut file = b"II*\0\x10\0\0\0CR\x02\0\0\0\0\0".to_vec();
    // Directories at 16, 34, 52 and 70, each pointing at the next; Make and data after.
    file.extend(directory(&[(MAKE, 2, 6, 124)]));
    file.extend(directory(&[(IMAGE_WIDTH, 4, 1, 1)]));
    file.extend(directory(&[(IMAGE_WIDTH, 4, 1, 1)]));
    file.extend(directory(&[
        (COMPRESSION, 3, 1, OLD_JPEG),
        (STRIP_OFFSETS, 4, 1, 130),
        (STRIP_BYTE_COUNTS, 4, 1, stream.len() as u32),
        (cr2::CR2_FILTER, 4, 1, filter),
    ]));
    for (next_at, next) in [(30, 34u32), (48, 52), (66, 70)] {
        file[next_at..next_at + 4].copy_from_slice(&next.to_le_bytes());
    }
    file.extend(b"Canon\0");
    file.extend(stream);
    file
}

fn no_tail(_: u32) -> (Vec<Entry>, Vec<u8>) {
    (vec![], vec![])
}

/// An EXIF directory at `at` whose maker note is `note`.
fn exif_note(at: u32, note: &[u8]) -> (Vec<Entry>, Vec<u8>) {
    let mut bytes = directory(&[(MAKER_NOTE, 7, note.len() as u32, at + 18)]);
    bytes.extend(note);
    (vec![(EXIF_IFD, 4, 1, at)], bytes)
}

/// Hasselblad's files give their colour in DNG's tags: a flat grey one, with those of
/// `neutral` and `matrix`.
fn dng_coloured_file(neutral: bool, matrix: bool) -> Vec<u8> {
    let strip = [100u16; 64 * 64].map(u16::to_le_bytes);
    camera_file(
        "Hasselblad",
        UNCOMPRESSED,
        (64, 64, 16),
        strip.as_flattened(),
        |at| {
            let mut entries = Vec::new();
            if neutral {
                entries.push((AS_SHOT_NEUTRAL, 5, 3, at));
            }
            if matrix {
                entries.push((COLOR_MATRIX[0], 10, 9, at + 24));
            }
            let tenths = [5, 10, 8, 9, -3, 0, -5, 13, 2, -1, 3, 8];
            let bytes = tenths.iter().flat_map(|v: &i32| [*v, 10]);
            (entries, bytes.flat_map(i32::to_le_bytes).collect())
        },
    )
}

#[gtest]
fn dngs_colour_tags_in_a_camera_file_are_used() {
    let decode =
        |neutral, matrix| decode_within(&dng_coloured_file(neutral, matrix), 1 << 20).unwrap();
    let neither = decode(false, false);
    expect_that!(neither.neutral, eq([1.0; 3]));
    let both = decode(true, true);
    expect_that!(both.neutral, eq([0.5, 1.0, 0.8]));
    let file = dng_coloured_file(true, true);
    let tiff = Tiff::new(&file).unwrap();
    let (matrix, ..) = colour(&tiff, &tiff.ifd(tiff.first_ifd).unwrap()).unwrap();
    expect_that!(matrix, some(anything()));
    expect_that!(both.xyz_to_cam, eq(matrix));
    // The white balance alone goes with the matrix the file would have had without it, and a
    // matrix alone, for a shot whose light is unknown, is left.
    let neutral = decode(true, false);
    expect_that!(neutral.neutral, eq([0.5, 1.0, 0.8]));
    expect_that!(neutral.xyz_to_cam, eq(neither.xyz_to_cam));
    let matrix = decode(false, true);
    expect_that!(matrix.neutral, eq(neither.neutral));
    expect_that!(matrix.xyz_to_cam, eq(neither.xyz_to_cam));
}

/// A High Efficiency NEF of a 64x32 raw, orientation 6, whose embedded JPEG is `jpeg`. Its raw
/// is only the codestream's first markers, then bytes no decoder would take.
pub(crate) fn high_efficiency_file(jpeg: &[u8]) -> Vec<u8> {
    let strip = [[0xFF, 0x10, 0xFF, 0x50].as_slice(), &[0; 64]].concat();
    camera_file("NIKON", NIKON, (64, 32, 14), &strip, |at| {
        let entries = vec![
            (ORIENTATION, 3, 1, 6),
            (JPEG_OFFSET, 4, 1, at),
            (JPEG_LENGTH, 4, 1, jpeg.len() as u32),
        ];
        (entries, jpeg.to_vec())
    })
}

/// Two rows of a small raw (sNEF): each two pixels' lumas, Cb and Cr.
const SMALL_ROWS: [[u16; 4]; 4] = [
    [1000, 500, 2048, 2048],
    [400, 100, 2148, 2148],
    [0, 4095, 2048, 2048],
    [100, 100, 2048, 2048],
];

/// A small raw `w` wide of `SMALL_ROWS`, which its directory calls a mosaic with a black level.
fn small_nef(w: u32) -> Vec<u8> {
    let strip: Vec<u8> = SMALL_ROWS
        .as_flattened()
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|&[a, b]| [a as u8, (a >> 8 | b << 4) as u8, (b >> 4) as u8])
        .collect();
    let mut note = b"Nikon\0\x02\x10\0\0II*\0\x08\0\0\0".to_vec();
    note.extend(directory(&[
        (NIKON_BLACK_LEVEL, 3, 4, 38),
        (NIKON_NEF_COMPRESSION, 3, 1, SMALL_RAW),
    ]));
    note.extend([768u16; 4].map(u16::to_le_bytes).as_flattened());
    camera_file("NIKON", NIKON, (w, 2, 12), &strip, |at| {
        let (mut entries, bytes) = exif_note(at, &note);
        entries.push((CFA_REPEAT_PATTERN_DIM, 3, 2, 0x0002_0002));
        entries.push((CFA_PATTERN, 1, 4, 0x0201_0100));
        (entries, bytes)
    })
}

/// One file per maker codec, for the fuzzer's seeds.
pub(crate) fn fuzz_seeds() -> Vec<(&'static str, Vec<u8>)> {
    let nikon_file = |(w, h): (u32, u32)| {
        let (strip, header) = crate::camera::nikon::tests::fuzz_strip((w * h) as i32);
        // Big-endian, as its compression header is: one entry, the header at 26.
        let mut note = b"Nikon\0\x02\x10\0\0MM\0*\0\0\0\x08\0\x01".to_vec();
        note.extend(NIKON_COMPRESSION_HEADER.to_be_bytes());
        note.extend(7u16.to_be_bytes());
        note.extend((header.len() as u32).to_be_bytes());
        note.extend(26u32.to_be_bytes());
        note.extend([0; 4]);
        note.extend(&header);
        camera_file("NIKON", NIKON, (w, h, 12), &strip, |at| {
            exif_note(at, &note)
        })
    };
    let pentax_file = |h: u32, step| {
        let (strip, table) = crate::camera::pentax::tests::fuzz_strip(h as usize, step);
        // Big-endian, as the K10D's table is: one entry, the table 28 bytes into the note.
        let mut note = b"PENTAX \0MM\0\x01".to_vec();
        note.extend(PENTAX_HUFFMAN.to_be_bytes());
        note.extend(7u16.to_be_bytes());
        note.extend((table.len() as u32).to_be_bytes());
        note.extend(28u32.to_be_bytes());
        note.extend([0; 4]);
        note.extend(&table);
        camera_file("PENTAX", PENTAX, (64, h, 12), &strip, |at| {
            exif_note(at, &note)
        })
    };
    let [(v1, starts), (v2, _), (v3, _)] = crate::camera::samsung::tests::fuzz_strips();
    // Each takes its maker's path only so: Olympus when shorter than packed 12-bit
    // samples, Hasselblad when its scan reads as pairs.
    let olympus_file = |h: u32, step| {
        let strip = crate::camera::olympus::tests::fuzz_strip(h as usize, step);
        assert!(strip.len() < 64 * h as usize * 3 / 2);
        camera_file("OLYMPUS", UNCOMPRESSED, (64, h, 12), &strip, no_tail)
    };
    let hasselblad_file = |w: u16, h: u16| {
        let strip = crate::camera::hasselblad::tests::fuzz_strip(w, h);
        assert!(hasselblad::pairs_scan(&strip).is_some());
        let size = (w.into(), h.into(), 16);
        camera_file("Hasselblad", LOSSLESS_JPEG, size, &strip, no_tail)
    };
    let lossless: Vec<u16> = (0..128).map(|i| 1500 + i % 16 * 4).collect();
    // Panasonic's tags in IFD0 of an "IIU" file: its size, depth, format and codec.
    let mut rw2 = b"IIU\0\x08\0\0\0".to_vec();
    let pana_at = 8 + 2 + 12 * 6 + 4;
    rw2.extend(directory(&[
        (PANA_WIDTH, 3, 1, 28),
        (PANA_HEIGHT, 3, 1, 4),
        (PANA_BITS, 3, 1, 12),
        (PANA_COMPRESSION, 3, 1, PANA_COMPRESSED),
        (STRIP_OFFSETS, 4, 1, pana_at),
        (PANA_FORMAT, 3, 1, 4),
    ]));
    rw2.extend([0; 2 * 4 * 16]);
    vec![
        ("sony_lossless.arw", arw6_file(14, None).0),
        ("nikon.nef", nikon_file((6, 4))),
        ("nikon_small.nef", small_nef(4)),
        ("pentax.pef", pentax_file(16, 3)),
        ("olympus.orf", olympus_file(16, 3)),
        // Long enough to be read in pieces.
        ("nikon_long.nef", nikon_file((64, 64))),
        ("pentax_long.pef", pentax_file(48, 37)),
        ("olympus_long.orf", olympus_file(80, 37)),
        ("hasselblad_long.3fr", hasselblad_file(64, 32)),
        (
            "panasonic_v8.rw2",
            crate::camera::panasonic::tests::fuzz_file(),
        ),
        (
            "nikon_he.nef",
            high_efficiency_file(&jpeg(64, 32, true, 0, 1)),
        ),
        (
            "samsung_v1.srw",
            camera_file("SAMSUNG", SAMSUNG_PACKED, (16, 4, 12), &v1, |at| {
                let table = starts.iter().flat_map(|s| s.to_le_bytes()).collect();
                (vec![(SAMSUNG_ROWS, 4, 1, at)], table)
            }),
        ),
        (
            "samsung_v2.srw",
            camera_file("SAMSUNG", SAMSUNG_CODED, (20, 20, 12), &v2, no_tail),
        ),
        (
            "samsung_v3.srw",
            camera_file("SAMSUNG", PACKBITS, (64, 4, 12), &v3, no_tail),
        ),
        (
            "kodak.dcr",
            camera_file(
                "Kodak",
                KODAK,
                (32, 8, 12),
                &crate::camera::kodak::tests::fuzz_strip(),
                no_tail,
            ),
        ),
        ("hasselblad.3fr", hasselblad_file(8, 4)),
        (
            "leaf.mos",
            camera_file(
                "Leaf",
                LOSSLESS_JPEG,
                (16, 8, 12),
                &crate::codecs::jpeg::tests::encode(&lossless, 16, 1, 12, 1),
                no_tail,
            ),
        ),
        (
            "sony_blocks.arw",
            camera_file("SONY", SONY, (32, 8, 12), &[0x55; 256], no_tail),
        ),
        ("panasonic.rw2", rw2),
        ("canon.cr2", cr2_file()),
        (
            "kodak_dc50.kdc",
            camera_file(
                "Kodak",
                RADC,
                (756, 504, 8),
                &radc::tests::flat_stream(),
                |at| {
                    let rate = [152u32, 100].iter().flat_map(|v| v.to_le_bytes()).collect();
                    (vec![(COMPRESSED_BITS_PER_PIXEL, 5, 1, at)], rate)
                },
            ),
        ),
    ]
}

use super::*;
use crate::camera::finish::{filter_of, other_readings};
use crate::camera::kodak::{KODAK_BLACK_LEVELS, KODAK_CURVE, KODAK_IFD};
use crate::camera::leaf::{LEAF_DATA, unfold_rows};
use crate::camera::nikon::{
    NIKON_BLACK_LEVEL, NIKON_COLOR_BALANCE, NIKON_COMPRESSION_HEADER, NIKON_NEF_COMPRESSION,
    NRW_COLOR_BALANCE, SMALL_RAW, interleaved,
};
use crate::camera::olympus::{
    EPSON_BLACK_LEVEL, OLYMPUS_BLACK_LEVEL, OLYMPUS_BLACK_LEVEL2, OLYMPUS_CAMERA_SETTINGS,
    OLYMPUS_IMAGE_PROCESSING, OLYMPUS_PREVIEW_LENGTH, OLYMPUS_PREVIEW_START, OLYMPUS_THUMBNAIL,
    OLYMPUS_VALID_BITS,
};
use crate::camera::panasonic::{
    PANA_BITS, PANA_BLACK, PANA_BORDERS, PANA_COMPRESSED, PANA_COMPRESSION, PANA_DATA, PANA_FORMAT,
    PANA_HEIGHT, PANA_WIDTH,
};
use crate::camera::pentax::{PENTAX_BLACK_LEVEL, PENTAX_HUFFMAN};
use crate::camera::samsung::{SAMSUNG_BLACK_LEVEL, SAMSUNG_KEY};
use crate::camera::sony::{DNG_PRIVATE_DATA, SR2_BLACK_LEVEL, SR2_KEY, SR2_LENGTH, SR2_OFFSET};
use crate::codecs::jpeg::lossless_frame;
use crate::codecs::jpeg_strips::tests::jpeg;
use crate::dng::colour::COLOR_MATRIX;
use crate::pinned::{chance, pinned, sum};
use googletest::prelude::*;
use rstest::rstest;

/// A directory of `(tag, kind, count, value)` entries, little-endian.
pub(crate) fn directory(entries: &[(u16, u16, u32, u32)]) -> Vec<u8> {
    let mut out = (entries.len() as u16).to_le_bytes().to_vec();
    for &(tag, kind, count, value) in entries {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(value.to_le_bytes());
    }
    out.extend([0; 4]);
    out
}

/// A TIFF whose IFD0 points at an EXIF directory holding `note` (at byte 44) as its
/// maker note.
pub(crate) fn with_maker_note(note: &[u8]) -> Vec<u8> {
    let mut file = b"II*\0\x08\0\0\0".to_vec();
    file.extend(directory(&[(EXIF_IFD, 4, 1, 26)]));
    file.extend(directory(&[(MAKER_NOTE, 7, note.len() as u32, 44)]));
    file.extend(note);
    file
}

/// Black as each maker's own directory states it.
#[gtest]
fn maker_notes_give_black() {
    let decoded = |make: &str, tail: &dyn Fn(u32) -> (Vec<Entry>, Vec<u8>)| {
        let file = camera_file(make, UNCOMPRESSED, (4, 4, 16), &[0; 32], tail);
        decode_within(&file, 1 << 20).unwrap().black.levels
    };
    let words = |v: &[u32]| v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
    // One entry a directory: 18 bytes, after a header of 10 whose offsets it shares.
    let mut pentax = b"PENTAX \0II".to_vec();
    pentax.extend(directory(&[(PENTAX_BLACK_LEVEL, 4, 4, 28)]));
    pentax.extend(words(&[64, 63, 62, 61]));
    expect_that!(
        decoded("PENTAX", &|at| exif_note(at, &pentax)),
        eq(&[64.0, 63.0, 62.0, 61.0])
    );
    // Two entries: 30 bytes. A level below its key is no black.
    let mut samsung = directory(&[(SAMSUNG_KEY, 4, 5, 30), (SAMSUNG_BLACK_LEVEL, 4, 4, 50)]);
    samsung.extend(words(&[305, 72, 737, 456, 282, 433, 201, 736, 584]));
    expect_that!(
        decoded("SAMSUNG", &|at| exif_note(at, &samsung)),
        eq(&[128.0, 129.0, 0.0, 128.0])
    );
    // Kodak's own directory, which IFD0 places.
    let [top, bottom] = KODAK_BLACK_LEVELS;
    expect_that!(
        decoded("Canon", &|at| (
            vec![(KODAK_IFD, 4, 1, at)],
            directory(&[(top, 3, 1, 176), (bottom, 3, 1, 179)])
        )),
        eq(&[177.5; 4])
    );
    // Epson's offsets count from the file's start; the note is at 44, its directory at 52.
    let mut epson = b"EPSON\0\x01\0".to_vec();
    epson.extend(directory(&[(EPSON_BLACK_LEVEL, 4, 4, 70)]));
    epson.extend(words(&[61, 64, 63, 60]));
    let file = with_maker_note(&epson);
    let tiff = Tiff::new(&file).unwrap();
    expect_that!(
        olympus::black(&tiff, &tiff.ifd(8).unwrap()),
        some(eq([61.0, 64.0, 63.0, 60.0]))
    );
}

#[gtest]
fn olympus_notes_give_black_and_preview_either_way_they_are_written() {
    let jpeg = [0xFF, 0xD8, 0xFF, 0xD9];
    // Newer: offsets from the note's start, directories by offset, black at 12 bits
    // for samples of 14.
    let mut note = b"OLYMPUS\0II\x03\0".to_vec();
    note.extend(directory(&[
        (OLYMPUS_CAMERA_SETTINGS, 13, 1, 42),
        (OLYMPUS_IMAGE_PROCESSING, 13, 1, 72),
    ]));
    note.extend(directory(&[
        (OLYMPUS_PREVIEW_START, 4, 1, 110),
        (OLYMPUS_PREVIEW_LENGTH, 4, 1, 4),
    ]));
    note.extend(directory(&[
        (OLYMPUS_BLACK_LEVEL2, 3, 4, 102),
        (OLYMPUS_VALID_BITS, 3, 2, 14),
    ]));
    note.extend([255u16, 254, 253, 252].iter().flat_map(|v| v.to_le_bytes()));
    note.extend(jpeg);
    let file = with_maker_note(&note);
    let tiff = Tiff::new(&file).unwrap();
    let ifd0 = tiff.ifd(8).unwrap();
    expect_that!(
        olympus::black(&tiff, &ifd0),
        some(eq([1020.0, 1016.0, 1012.0, 1008.0]))
    );
    expect_that!(olympus::preview(&tiff, &ifd0), some(eq(&jpeg[..])));
    // The preview may lie past the note's own end, and counts from its start all the same.
    let settings = directory(&[
        (OLYMPUS_PREVIEW_START, 4, 1, 60),
        (OLYMPUS_PREVIEW_LENGTH, 4, 1, 4),
    ]);
    let short = [
        b"OLYMPUS\0II\x03\0",
        &directory(&[(OLYMPUS_CAMERA_SETTINGS, 13, 1, 30)])[..],
        &settings,
    ];
    let file = [with_maker_note(&short.concat()), jpeg.to_vec()].concat();
    let tiff = Tiff::new(&file).unwrap();
    expect_that!(olympus::preview(&tiff, &ifd0), some(eq(&jpeg[..])));
    // The same under OM System's name, whose directory starts four bytes later.
    let mut later = b"OM SYSTEM\0\0\0II\x04\0".to_vec();
    later.extend(directory(&[(OLYMPUS_IMAGE_PROCESSING, 13, 1, 34)]));
    later.extend(directory(&[(OLYMPUS_BLACK_LEVEL2, 3, 1, 254)]));
    let file = with_maker_note(&later);
    let tiff = Tiff::new(&file).unwrap();
    expect_that!(olympus::black(&tiff, &ifd0), some(eq([254.0; 4])));
    // Cut short, the note gives nothing.
    let file = with_maker_note(&note[..50]);
    let tiff = Tiff::new(&file).unwrap();
    expect_that!(olympus::black(&tiff, &ifd0), none());
    expect_that!(olympus::preview(&tiff, &ifd0), none());

    // Older: offsets from the file's start, directories written in place, black as the
    // samples hold it. The note starts at 44, its directory at 52.
    let mut note = b"OLYMP\0\x02\0".to_vec();
    note.extend(directory(&[
        (OLYMPUS_BLACK_LEVEL, 3, 4, 112),
        (OLYMPUS_CAMERA_SETTINGS, 7, 30, 82),
    ]));
    note.extend(directory(&[
        (OLYMPUS_PREVIEW_START, 4, 1, 120),
        (OLYMPUS_PREVIEW_LENGTH, 4, 1, 4),
    ]));
    note.extend([63u16, 64, 65, 66].iter().flat_map(|v| v.to_le_bytes()));
    note.extend(jpeg);
    let file = with_maker_note(&note);
    let tiff = Tiff::new(&file).unwrap();
    let ifd0 = tiff.ifd(8).unwrap();
    expect_that!(
        olympus::black(&tiff, &ifd0),
        some(eq([63.0, 64.0, 65.0, 66.0]))
    );
    expect_that!(olympus::preview(&tiff, &ifd0), some(eq(&jpeg[..])));
    // Without one, the thumbnail.
    let mut note = b"OLYMP\0\x02\0".to_vec();
    note.extend(directory(&[(OLYMPUS_THUMBNAIL, 7, 5, 70)]));
    note.extend([0xFF, 0xD8, 0xFF, 0xD9, 0]);
    let file = with_maker_note(&note);
    let tiff = Tiff::new(&file).unwrap();
    expect_that!(
        olympus::preview(&tiff, &ifd0),
        some(eq(&[0xFF, 0xD8, 0xFF, 0xD9, 0][..]))
    );
}

/// Black, stated as 32, by the lowest bit the samples use.
#[rstest]
#[case::all_twelve(0x0808, 32.0)]
#[case::twelve_held_high(0x1010, 512.0)]
#[case::ten_with_halves(0x2020, 2048.0)]
#[case::ten_held_high(0x4040, 2048.0)]
fn olympus_black_is_held_as_high_as_the_samples(#[case] sample: u16, #[case] black: f32) {
    let mut note = b"OLYMP\0\x02\0".to_vec();
    note.extend(directory(&[(OLYMPUS_BLACK_LEVEL, 3, 1, 32)]));
    let strip = [sample; 16].map(u16::to_le_bytes).concat();
    let file = camera_file("OLYMPUS", UNCOMPRESSED, (4, 4, 16), &strip, |at| {
        exif_note(at, &note)
    });
    let raw = decode_within(&file, 1 << 20).unwrap();
    assert_eq!(raw.black.levels, [black; 4]);
}

#[gtest]
fn two_fields_are_put_back_in_row_order() {
    // Rows 0, 2, 4, then 1, 3, of two samples each.
    let stored = [0, 0, 2, 2, 4, 4, 1, 1, 3, 3];
    expect_that!(
        interleaved(&stored, 2, 5),
        eq(&vec![0, 0, 1, 1, 2, 2, 3, 3, 4, 4])
    );
}

proptest::proptest! {
    #[test]
    fn lsb_first_rows_round_trip(
        bits in 10u32..=16,
        raw in proptest::collection::vec(proptest::num::u16::ANY, 1..40),
    ) {
        let samples: Vec<u16> = raw.iter().map(|&s| s & ((1 << bits) - 1) as u16).collect();
        let mut bytes = Vec::new();
        let (mut acc, mut have) = (0u64, 0);
        for &s in &samples {
            acc |= u64::from(s) << have;
            have += bits;
            while have >= 8 {
                bytes.push(acc as u8);
                acc >>= 8;
                have -= 8;
            }
        }
        if have > 0 {
            bytes.push(acc as u8);
        }
        let got = Packing::Lsb.unpack_row(&bytes, samples.len(), bits);
        proptest::prop_assert_eq!(got, Some(samples.clone()));
        if bits == 12 {
            // The same bytes with a pad after every 15.
            let mut padded: Vec<u8> = bytes.chunks(15).flat_map(|c| {
                let mut c = c.to_vec();
                c.resize(16, 0xEE);
                c
            }).collect();
            padded.resize(Packing::LsbPadded.row_bytes(samples.len(), 12).unwrap(), 0xEE);
            let got = Packing::LsbPadded.unpack_row(&padded, samples.len(), 12);
            proptest::prop_assert_eq!(got, Some(samples.clone()));
            // Most significant first, padded the same way.
            let msb: Vec<u8> = samples
                .chunks(2)
                .flat_map(|p| {
                    let (a, b) = (p[0], p.get(1).copied().unwrap_or(0));
                    [(a >> 4) as u8, ((a & 15) << 4 | b >> 8) as u8, b as u8]
                })
                .collect::<Vec<u8>>()
                .chunks(15)
                .flat_map(|c| {
                    let mut c = c.to_vec();
                    c.resize(16, 0xEE);
                    c
                })
                .collect();
            let got = Packing::MsbPadded.unpack_row(&msb, samples.len(), 12);
            proptest::prop_assert_eq!(got, Some(samples));
        }
    }
}

/// A one-directory Sony TIFF around an ARW6 strip of one 64 x 48 tile, and the strip.
fn arw6_file(bits: u32, white: Option<u32>) -> (Vec<u8>, Vec<u8>) {
    use crate::camera::sony::arw6_testenc::{Qis, arw6_strip, one_tile_quantised};
    let (tile, _) = one_tile_quantised(64, 48, 0, Qis::REAL);
    let strip = arw6_strip(&[(0, 0, 64, 48, tile)]);
    let n = 9 + u32::from(white.is_some());
    let black_at = 8 + 2 + 12 * n + 4;
    let (make_at, data_at) = (black_at + 8, black_at + 14);
    let mut entries = vec![
        (IMAGE_WIDTH, 4, 1, 64),
        (IMAGE_LENGTH, 4, 1, 48),
        (BITS_PER_SAMPLE, 3, 1, bits),
        (COMPRESSION, 3, 1, ARW6),
        (PHOTOMETRIC, 3, 1, CFA),
        (MAKE, 2, 6, make_at),
        (STRIP_OFFSETS, 4, 1, data_at),
        (STRIP_BYTE_COUNTS, 4, 1, strip.len() as u32),
        (SONY_BLACK_LEVEL, 3, 4, black_at),
    ];
    entries.extend(white.map(|w| (WHITE_LEVEL, 4, 1, w)));
    entries.sort_by_key(|e| e.0);
    let mut file = b"II*\0\x08\0\0\0".to_vec();
    file.extend(directory(&entries));
    file.extend([512u16; 4].iter().flat_map(|v| v.to_le_bytes()));
    file.extend(b"SONY\0\0");
    file.extend(&strip);
    (file, strip)
}

#[gtest]
fn a_dc50_decodes_its_whole_sensor_whatever_its_tags_say() {
    let stream = radc::tests::flat_stream();
    let file = camera_file("Kodak", RADC, (756, 504, 8), &stream, |at| {
        let rate = [243u32, 100].iter().flat_map(|v| v.to_le_bytes()).collect();
        let filter = u32::from_le_bytes([1, 0, 2, 1]);
        let entries = vec![
            (CFA_REPEAT_PATTERN_DIM, 3, 2, 2 | 2 << 16),
            (CFA_PATTERN, 1, 4, filter),
            (COMPRESSED_BITS_PER_PIXEL, 5, 1, at),
        ];
        (entries, rate)
    });
    let raw = decode_within(&file, 1 << 20).unwrap();
    expect_that!((raw.width, raw.height), eq((768, 512)));
    expect_that!(raw.white, eq([16383.0; 3]));
    expect_true!(raw.data.iter().all(|&v| v == 3022));
}

#[gtest]
fn a_panasonic_guess_that_reads_nothing_is_refused() {
    // Found by the fuzzer: format 3, uncompressed, too short for any reading; the empty
    // guess scored best and its image indexed past the end.
    let mut file = b"IIU\0\x08\0\0\0".to_vec();
    file.extend(directory(&[
        (PANA_WIDTH, 3, 1, 28),
        (PANA_HEIGHT, 3, 1, 4),
        (PANA_BITS, 3, 1, 12),
        (STRIP_OFFSETS, 4, 1, 8 + 2 + 12 * 5 + 4),
        (PANA_FORMAT, 3, 1, 3),
    ]));
    file.extend([0x55; 16]);
    let error = decode_within(&file, 1 << 20).err().map(|e| e.to_string());
    expect_that!(error, some(contains_substring("ends early")));
}

/// The dark left border is picture, not masked pixels to measure black from.
#[rstest]
#[case::format_2(2, 0.0)]
#[case::format_3(3, 15.0)]
#[case::format_4(4, 15.0)]
#[case::format_5(5, 0.0)]
fn panasonics_black_is_as_stated_above_its_formats_floor(#[case] format: u32, #[case] floor: f32) {
    let mut file = b"IIU\0\x08\0\0\0".to_vec();
    file.extend(directory(&[
        (PANA_WIDTH, 3, 1, 28),
        (PANA_HEIGHT, 3, 1, 4),
        (PANA_BORDERS[1], 3, 1, 8),
        (PANA_BORDERS[2], 3, 1, 4),
        (PANA_BORDERS[3], 3, 1, 28),
        (PANA_BITS, 3, 1, 12),
        (PANA_BLACK[0], 3, 1, 126),
        (PANA_BLACK[1], 3, 1, 128),
        (PANA_BLACK[2], 3, 1, 127),
        (PANA_FORMAT, 3, 1, format),
        (PANA_DATA, 4, 1, 8 + 2 + 12 * 11 + 4),
    ]));
    file.extend([0; 1024]);
    let raw = decode_within(&file, 1 << 20).unwrap();
    assert_that!(raw.active_area, eq((8, 0, 20, 4)));
    let levels = [126.0, 128.0, 128.0, 127.0].map(|v| v + floor);
    assert_that!(raw.black.levels, eq(&levels));
}

/// By the curve in Kodak's own directory, whose last value is their white.
#[gtest]
fn companded_lossless_jpeg_is_expanded() {
    let samples: Vec<u16> = (0..32).collect();
    let stream = crate::codecs::jpeg::tests::encode(&samples, 8, 1, 12, 1);
    let curve: Vec<u16> = (0..30).map(|v| v * v).collect();
    let file = camera_file("Canon", LOSSLESS_JPEG, (8, 4, 12), &stream, |at| {
        let mut own = directory(&[(KODAK_CURVE, 3, 30, at + 18)]);
        own.extend(curve.iter().flat_map(|v| v.to_le_bytes()));
        (vec![(KODAK_IFD, 4, 1, at)], own)
    });
    let raw = decode_within(&file, 1 << 20).unwrap();
    let want: Vec<u16> = (0..32).map(|v| v.min(29) * v.min(29)).collect();
    expect_that!(raw.data, eq(&want));
    expect_that!(raw.white, eq([841.0; 3]));
}

/// Four photos merged: red, green, green and blue at each pixel.
#[gtest]
fn an_arq_is_full_colour() {
    let strip: Vec<u8> = (0..6u16)
        .flat_map(|p| [1000 + p, 2000 + p, 2010 + p, 0x1234 + p])
        .flat_map(u16::to_le_bytes)
        .collect();
    let arq = |strip: &[u8]| {
        let file = camera_file("SONY", UNCOMPRESSED, (3, 2, 14), strip, |_| {
            (vec![(SAMPLES_PER_PIXEL, 3, 1, 4)], vec![])
        });
        decode_within(&file, 1 << 20)
    };
    let raw = arq(&strip).unwrap();
    expect_that!((raw.width, raw.height, raw.cpp), eq((3, 2, 3)));
    let want: Vec<u16> = (0..6)
        .flat_map(|p| [1000 + p, 2005 + p, 0x1234 + p])
        .collect();
    expect_that!(raw.data, eq(&want));
    expect_that!(
        arq(&strip[..47]).unwrap_err().to_string(),
        contains_substring("shorter")
    );
}

/// By its number, or from the samples, whose greens here are told on the other diagonal.
#[rstest]
#[case(1, [0, 1, 1, 2])]
#[case(3, [1, 2, 0, 1])]
#[case(2, [1, 0, 2, 1])]
fn a_cr2_states_its_filter(#[case] filter: u32, #[case] want: [u8; 4]) {
    let raw = decode_within(&cr2_filtered(filter), 1 << 20).unwrap();
    assert_eq!(raw.cfa, Some(Cfa::bayer(want)));
}

/// Which gives way to the samples' own where the camera is known to state another's.
#[rstest]
#[case::trusted("SONY", "", [0, 1, 1, 2])]
#[case::nikons("NIKON", "NIKON D90\0", [0, 1, 1, 2])]
#[case::a_coolpix("NIKON", "COOLPIX P6000\0", [1, 0, 2, 1])]
#[case::samsungs("SAMSUNG", "", [1, 0, 2, 1])]
fn a_stated_filter_is_used(#[case] make: &str, #[case] model: &str, #[case] want: [u8; 4]) {
    let file = camera_file(make, UNCOMPRESSED, (4, 4, 16), &[0; 32], |at| {
        let entries = vec![
            (MODEL, 2, model.len() as u32, at),
            (CFA_REPEAT_PATTERN_DIM, 3, 2, 2 << 16 | 2),
            (CFA_PATTERN, 1, 4, 0x0201_0100),
        ];
        (entries, model.as_bytes().to_vec())
    });
    let raw = decode_within(&file, 1 << 20).unwrap();
    assert_eq!(raw.cfa, Some(Cfa::bayer(want)));
}

#[rstest]
#[case([0, 1, 1, 2], true)]
#[case([2, 1, 1, 0], true)]
#[case([1, 0, 2, 1], true)]
#[case([1, 2, 0, 1], true)]
#[case::greens_in_a_row([1, 1, 0, 2], false)]
#[case::greens_in_a_column([0, 1, 2, 1], false)]
#[case::no_blue([0, 1, 1, 0], false)]
fn a_bayer_filters_greens_are_on_a_diagonal(#[case] cfa: [u8; 4], #[case] is: bool) {
    assert_eq!(bayer(cfa), is.then_some(cfa));
}

#[gtest]
fn cr2_slice_widths_that_wrap_around_are_refused() {
    let stream = crate::codecs::jpeg::tests::encode(&[100; 16], 4, 1, 12, 1);
    let file = b"II*\0\x08\0\0\0"
        .iter()
        .copied()
        .chain(directory(&[]))
        .collect::<Vec<_>>();
    let tiff = Tiff::new(&file).unwrap();
    let ifd0 = tiff.ifd(8).unwrap();
    // 1e20 saturates to usize::MAX; adding 5 wraps to 4, the frame's own width.
    let error = cr2::lossless(&tiff, &ifd0, &stream, &[1.0, 1e20, 5.0], 1 << 20);
    expect_that!(
        error.err().map(|e| e.to_string()),
        some(contains_substring("too wide"))
    );
    // The frame's own 16 samples, over a limit of 15.
    let error = cr2::lossless(&tiff, &ifd0, &stream, &[], 15).err();
    expect_true!(matches!(error, Some(Error::TooLarge(_))));
}

#[rstest]
#[case::within_the_eight_rows_kept_over(8, 32 * 8, Error::TooLarge)]
#[case::just_over(8, 32 * 16 - 1, Error::TooLarge)]
#[case::no_rows(0, 32 * 16, Error::Damaged)]
fn a_size_is_refused_as_too_large_by_the_limit_it_broke(
    #[case] h: u32,
    #[case] max_pixels: usize,
    #[case] kind: fn(String) -> Error,
) {
    let file = camera_file("SONY", 32767, (32, h, 12), &[0x55; 256], |_| {
        (vec![], vec![])
    });
    let error = decode_within(&file, max_pixels).unwrap_err();
    assert_that!(
        error,
        eq(&kind(format!("SONY RAW has unsupported size 32x{h}")))
    );
}

#[gtest]
fn a_high_efficiency_nef_opens_as_its_full_size_jpeg() -> crate::Result<()> {
    // The camera's JPEG lacks the raw's border.
    let picture = jpeg(60, 30, true, 0, 7);
    let raw = decode_within(&high_efficiency_file(&picture), 1 << 20)?;
    expect_that!((raw.width, raw.height), eq((60, 30)));
    expect_that!(raw.orientation, eq(6));
    let want = crate::rendered::jpeg(&picture, 1 << 20)?.develop()?;
    expect_that!(raw.develop()?.pixels, eq(&want.pixels));
    // Up to a tenth of either side.
    for (w, h, full) in [
        (58, 30, true),
        (60, 29, true),
        (57, 30, false),
        (60, 28, false),
    ] {
        let file = high_efficiency_file(&jpeg(w, h, true, 0, 7));
        expect_that!(decode_within(&file, 1 << 20).is_ok(), eq(full), "{w}x{h}");
    }
    Ok(())
}

#[rstest]
#[case::a_thumbnail(jpeg(16, 8, true, 0, 7), 1 << 20, Error::Unsupported, "no full-size JPEG")]
#[case::too_short(jpeg(64, 16, true, 0, 7), 1 << 20, Error::Unsupported, "no full-size JPEG")]
#[case::over_the_limit(jpeg(64, 32, true, 0, 7), 100, Error::TooLarge, "unsupported size")]
fn a_high_efficiency_nef_without_a_usable_jpeg_is_refused(
    #[case] jpeg: Vec<u8>,
    #[case] max_pixels: usize,
    #[case] kind: fn(String) -> Error,
    #[case] why: &str,
) {
    let error = decode_within(&high_efficiency_file(&jpeg), max_pixels).unwrap_err();
    assert_that!(error, eq(&kind(error.to_string())));
    assert_that!(error.to_string(), contains_substring(why));
}

/// An SRF of `samples`, said to be `w` x `h` and of `model`.
fn srf_file((w, h): (u32, u32), model: &str, samples: &[u16]) -> Vec<u8> {
    let mut file = srf::tests::file(samples, 0x2468_ace0);
    let names = format!("SONY\0{model}\0");
    let make_at = 8 + 2 + 12 * 4 + 4;
    let mut head = b"II*\0\x08\0\0\0".to_vec();
    head.extend(directory(&[
        (IMAGE_WIDTH, 4, 1, w),
        (IMAGE_LENGTH, 4, 1, h),
        (MAKE, 2, 5, make_at),
        (MODEL, 2, model.len() as u32 + 1, make_at + 5),
    ]));
    head.extend(names.as_bytes());
    file[..head.len()].copy_from_slice(&head);
    file
}

#[gtest]
fn an_f828_srf_is_decrypted_and_its_four_colours_made_three() {
    let (w, h) = (3400, 4);
    // Emerald and red over blue and green; the masked columns are half 490, half 510.
    let samples: Vec<u16> = (0..w * h)
        .map(|i| match (i / w, i % w) {
            (y, 3293..3343) => 490 + 20 * (y as u16 / 2),
            (y, x) => [[800, 2500], [1200, 3000]][y % 2][x % 2],
        })
        .collect();
    let size = (w as u32, h as u32);
    let raw = decode_within(&srf_file(size, "DSC-F828", &samples), 1 << 24).unwrap();
    expect_that!((raw.width, raw.height, raw.cpp), eq((w, h, 3)));
    expect_that!(raw.crop, eq((6, 0, 3287, 4)));
    // Red 2000, green (2500 + 300) / 2 and blue 700 over black, on the pedestal of 256.
    expect_that!(raw.data[(w + 10) * 3..][..3], eq([2256, 1656, 956]));
    // Only the F828 is known to be coded so.
    expect_true!(decode_within(&srf_file(size, "DSC-F717", &samples), 1 << 24).is_err());
    // A size that overflows is refused under any cap.
    let size = (0xFFFF_FFFE, 0xFFFF_FFFF);
    let file = srf_file(size, "DSC-F828", &samples);
    expect_true!(crate::decode_within(&file, usize::MAX).is_err());
}

#[rstest]
#[case::white_from_its_tag(Some(15360), 30720.0)]
#[case::white_at_the_top_of_fourteen_bits(None, 32766.0)]
fn arw6_levels_are_doubled_to_its_samples_units(#[case] white: Option<u32>, #[case] want: f32) {
    let (file, strip) = arw6_file(14, white);
    let tiff = Tiff::new(&file).unwrap();
    let (image, _) = tiff_image(&tiff, &chain(&tiff).unwrap(), "SONY", 1 << 20).unwrap();
    assert_that!(image.black, some(eq([1024.0; 4])));
    assert_that!(image.white, eq(White::Stated(want)));
    assert_that!(image.data, eq(&arw6::decode(&strip, 64, 48).unwrap()));
}

#[gtest]
fn arw6_at_twelve_bits_is_refused() {
    let (file, _) = arw6_file(12, None);
    let tiff = Tiff::new(&file).unwrap();
    let ifds = chain(&tiff).unwrap();
    expect_that!(tiff_image(&tiff, &ifds, "SONY", 1 << 20).is_err(), eq(true));
}

#[rstest]
fn a_film_scan_is_taken_as_rgb(#[values(8, 16)] bits: u16) {
    let (w, h) = (4u32, 2u32);
    let samples: Vec<u16> = (0..w * h * 3).map(|i| (i * 7 + 3) as u16).collect();
    let pixels: Vec<u8> = if bits == 8 {
        samples.iter().map(|&s| s as u8).collect()
    } else {
        samples
            .iter()
            .flat_map(|&s| (s * 300).to_le_bytes())
            .collect()
    };
    let (bps_at, make_at, data_at) = (122u32, 128u32, 134u32);
    let entries: [(u16, u16, u32, u32); 9] = [
        (IMAGE_WIDTH, 4, 1, w),
        (IMAGE_LENGTH, 4, 1, h),
        (BITS_PER_SAMPLE, 3, 3, bps_at),
        (COMPRESSION, 3, 1, 1),
        (PHOTOMETRIC, 3, 1, 2),
        (MAKE, 2, 6, make_at),
        (STRIP_OFFSETS, 4, 1, data_at),
        (SAMPLES_PER_PIXEL, 3, 1, 3),
        (STRIP_BYTE_COUNTS, 4, 1, pixels.len() as u32),
    ];
    let mut file = b"II*\0\x08\0\0\0\x09\0".to_vec();
    for (tag, kind, count, value) in entries {
        file.extend(tag.to_le_bytes());
        file.extend(kind.to_le_bytes());
        file.extend(count.to_le_bytes());
        file.extend(value.to_le_bytes());
    }
    file.extend([0; 4]);
    file.extend([bits, bits, bits].iter().flat_map(|b| b.to_le_bytes()));
    file.extend(b"Nikon\0");
    file.extend(&pixels);
    let tiff = Tiff::new(&file).unwrap();
    let ifds = chain(&tiff).unwrap();
    let image = nikon::scan(&tiff, &ifds, 1 << 20).unwrap();
    let scale = if bits == 8 { 257 } else { 300 };
    let want: Vec<u16> = samples.iter().map(|&s| s * scale).collect();
    assert_that!(image.data, eq(&want));
    assert_that!((image.width, image.height), eq((4, 2)));
    assert_that!(nikon::scan(&tiff, &ifds, 7).is_err(), eq(true));
    let short = Tiff::new(&file[..file.len() - 1]).unwrap();
    assert_that!(nikon::scan(&short, &ifds, 1 << 20).is_err(), eq(true));
    file[18] = 0;
    let narrow = Tiff::new(&file).unwrap();
    let error = nikon::scan(&narrow, &chain(&narrow).unwrap(), 1 << 20).err();
    assert_that!(error.unwrap().to_string(), ends_with("size 0x2"));
}

#[rstest]
fn words_are_read_in_whichever_order_keeps_them_smooth(#[values(true, false)] le: bool) {
    let (w, h) = (16, 8);
    // Levels past 12 bits, as Sony's 12-bit files have.
    let samples: Vec<u16> = (0..w * h)
        .map(|i| (3000 + (i % w) * 37 + (i / w) * 11) as u16)
        .collect();
    let bytes: Vec<u8> = samples
        .iter()
        .flat_map(|&s| if le { s.to_le_bytes() } else { s.to_be_bytes() })
        .collect();
    assert_that!(
        unpack_guess(&bytes, w, h, 12, "Test").unwrap(),
        eq(&samples)
    );
}

#[gtest]
fn rows_packed_in_little_endian_words_are_unpacked() {
    let (w, h) = (16usize, 8usize);
    let samples: Vec<u16> = (0..w * h)
        .map(|i| (300 + (i % w) * 53 + (i / w) * 7) as u16 & 0xFFF)
        .collect();
    let msb: Vec<u8> = samples
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|&[a, b]| [(a >> 4) as u8, ((a & 15) << 4 | b >> 8) as u8, b as u8])
        .collect();
    let swapped: Vec<u8> = msb
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[a, b, c, d]| [d, c, b, a])
        .collect();
    expect_that!(
        unpack_guess(&swapped, w, h, 12, "Test").unwrap(),
        eq(&samples)
    );
}

#[gtest]
fn noise_is_refused_as_compressed() {
    // splitmix64: no structure between samples two apart, unlike a linear generator.
    let bytes: Vec<u8> = (0..16 * 8 * 2u64)
        .map(|i| {
            let mut x = i.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (x ^ (x >> 31)) as u8
        })
        .collect();
    expect_that!(
        unpack_guess(&bytes, 16, 8, 16, "Test"),
        err(displays_as(contains_substring("compressed")))
    );
}

#[gtest]
fn twelve_bit_rows_packed_either_way_are_unpacked() {
    let (w, h) = (16usize, 8usize);
    let samples: Vec<u16> = (0..w * h)
        .map(|i| (300 + (i % w) * 53 + (i / w) * 7) as u16 & 0xFFF)
        .collect();
    let msb: Vec<u8> = samples
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|&[a, b]| [(a >> 4) as u8, ((a & 15) << 4 | b >> 8) as u8, b as u8])
        .collect();
    let lsb: Vec<u8> = samples
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|&[a, b]| [a as u8, ((a >> 8) | (b & 15) << 4) as u8, (b >> 4) as u8])
        .collect();
    expect_that!(unpack_guess(&msb, w, h, 12, "Test").unwrap(), eq(&samples));
    expect_that!(unpack_guess(&lsb, w, h, 12, "Test").unwrap(), eq(&samples));
}

#[gtest]
fn the_greens_are_found_on_their_diagonal() {
    // Greens of 500 on one diagonal, following the scene together; red and blue far
    // apart on the other, each with noise of its own.
    for (cfa, hint, want) in [
        ([500u16, 100, 900, 500], None, [1, 0, 2, 1]),
        ([100, 500, 500, 900], None, [0, 1, 1, 2]),
        // A hint with the same greens decides red and blue; one without is ignored.
        ([500, 100, 900, 500], Some([1, 2, 0, 1]), [1, 2, 0, 1]),
        ([100, 500, 500, 900], Some([2, 1, 1, 0]), [2, 1, 1, 0]),
        ([100, 500, 500, 900], Some([1, 2, 0, 1]), [0, 1, 1, 2]),
    ] {
        let (w, h) = (8, 8);
        let data = (0..w * h)
            .map(|i| {
                let (y, x) = (i / w, i % w);
                let level = cfa[(y & 1) * 2 + (x & 1)];
                let scene = ((y / 2 * 3 + x / 2 * 5) % 17) as u16;
                level
                    + if level == 500 {
                        scene
                    } else {
                        (i * 7 % 11) as u16
                    }
            })
            .collect();
        let image = Image {
            width: w,
            height: h,
            data,
            cfa: None,
            hint,
            area: (0, 0, 8, 8),
            crop: (0, 0, 8, 8),
            black: None,
            white: White::Bits(16),
        };
        expect_that!(filter_of(&image), eq(want));
    }
}

#[gtest]
fn the_a100s_size_comes_from_minoltas_prd_block() {
    let block = |name: &[u8; 4], data: &[u8]| {
        let mut b = name.to_vec();
        b.extend((data.len() as u32).to_le_bytes());
        b.extend(data);
        b
    };
    let mut prd = b"21870002".to_vec();
    for v in [6u16, 10, 4, 8] {
        prd.extend(v.to_le_bytes());
    }
    let inner = [block(b"\0TTW", &[7; 5]), block(b"\0PRD", &prd)].concat();
    let blocks = block(b"\0MRI", &inner);
    // IFD0: SubIFDs pointing at the samples, DNGPrivateData pointing at the blocks.
    let (blocks_at, data_at) = (8 + 2 + 2 * 12 + 4, 8 + 2 + 2 * 12 + 4 + blocks.len());
    let mut file = b"II*\0\x08\0\0\0\x02\0".to_vec();
    for (tag, kind, value) in [
        (SUB_IFDS, 4u16, data_at as u32),
        (DNG_PRIVATE_DATA, 1, blocks_at as u32),
    ] {
        file.extend(tag.to_le_bytes());
        file.extend(kind.to_le_bytes());
        file.extend(if kind == 1 { 4u32 } else { 1 }.to_le_bytes());
        file.extend(value.to_le_bytes());
    }
    file.extend([0; 4]);
    file.extend(&blocks);
    // All-zero codes read as no change: a flat frame.
    file.extend([0xff; 64]);
    let tiff = Tiff::new(&file).unwrap();
    let ifd0 = tiff.ifd(8).unwrap();
    let image = sony::a100(&tiff, &ifd0, 1 << 20).unwrap();
    expect_that!(
        (image.width, image.height, image.data.len()),
        eq((10, 6, 60))
    );
    expect_that!(sony::a100(&tiff, &ifd0, 59).is_err(), eq(true));
    expect_that!(sony::a100(&tiff, &ifd0, 60).is_ok(), eq(true));
    let rows = file.windows(8).position(|w| w == b"21870002").unwrap() + 8;
    file[rows] = 0;
    let error = sony::a100(&Tiff::new(&file).unwrap(), &ifd0, 60).err();
    expect_that!(error.unwrap().to_string(), ends_with("size 10x0"));
}

#[gtest]
fn leaf_entries_give_filter_rotation_and_folding() {
    let entry = |name: &str, value: &[u8]| {
        let mut e = b"PKTS\0\0\0\x01".to_vec();
        let mut n = name.as_bytes().to_vec();
        n.resize(40, 0);
        e.extend(n);
        e.extend((value.len() as u32).to_be_bytes());
        e.extend(value);
        e
    };
    for (angle, rotation, rows) in [
        ("90\0", Some(6), 1),
        ("180\0", Some(3), 0),
        ("270\0", Some(8), 2),
        ("0\0", None, 0),
    ] {
        let mut blob = entry("CaptProf_mosaic_pattern", b"2\n0\n1\n3\0");
        blob.extend(entry("ImgProf_rotation_angle", angle.as_bytes()));
        blob.extend(entry("Rows_data", &[0, 0, 0, rows]));
        // One directory holding the blob as an ASCII tag.
        let mut file = b"II*\0\x08\0\0\0".to_vec();
        file.extend(directory(&[(LEAF_DATA, 2, blob.len() as u32, 26)]));
        file.extend(&blob);
        let tiff = Tiff::new(&file).unwrap();
        let ifd0 = tiff.ifd(8).unwrap();
        expect_that!(leaf::filter(&tiff, &ifd0), some(eq([1, 2, 0, 1])));
        expect_that!(leaf::rotation(&tiff, &ifd0), eq(rotation));
        expect_that!(leaf::folded(&tiff, &ifd0), eq(rows != 0));
        expect_that!(leaf::entry(&tiff, &ifd0, b"Rows"), none());
    }
}

#[rstest]
fn folded_rows_are_put_in_order(#[values(5, 6)] h: usize) {
    let w = 3;
    let stored: Vec<u16> = (0..w * h).map(|i| (i / w) as u16).collect();
    let out = unfold_rows(&stored, w, h);
    let rows: Vec<u16> = out.iter().step_by(w).copied().collect();
    let want: Vec<u16> = if h == 5 {
        vec![0, 2, 4, 3, 1]
    } else {
        vec![0, 2, 4, 5, 3, 1]
    };
    assert_that!(rows, eq(&want));
}

#[rstest]
fn greens_are_told_by_their_shared_level(#[values(false, true)] transposed: bool) {
    // Red and blue follow the scene exactly, each green has noise of its own: the
    // correlations point at red and blue, the levels at the greens.
    let (w, h) = (16, 16);
    let data = (0..w * h)
        .map(|i| {
            let (y, x) = (i / w, i % w);
            let scene = ((y / 2 * 3 + x / 2 * 5) % 17) as u16 * 10;
            let site = (y & 1) * 2 + ((x + usize::from(transposed)) & 1);
            match site {
                0 | 3 => 700 + (i * 7 % 13) as u16,
                1 => 200 + scene,
                _ => 450 + scene * 2,
            }
        })
        .collect();
    let image = Image {
        width: w,
        height: h,
        data,
        cfa: None,
        hint: None,
        area: (0, 0, w as u32, h as u32),
        crop: (0, 0, w as u32, h as u32),
        black: None,
        white: White::Bits(16),
    };
    let want = if transposed {
        [0, 1, 1, 2]
    } else {
        [1, 0, 2, 1]
    };
    assert_that!(filter_of(&image), eq(want));
}

#[gtest]
fn a_stated_filters_greens_are_not_doubted() {
    let guess = [1, 0, 2, 1];
    expect_that!(other_readings(guess, true), eq(&vec![[1, 2, 0, 1]]));
    let all = [[0, 1, 1, 2], [2, 1, 1, 0], [1, 2, 0, 1]];
    expect_that!(other_readings(guess, false), eq(&all.to_vec()));
}

#[gtest]
fn masked_columns_give_black_per_filter_position() {
    let (w, h) = (40usize, 6usize);
    // Masked columns 0..10 read 60 + position; exposed ones from 10 read 1000, though
    // the area is said to start at column 16, row 1.
    let mut data = vec![1000u16; w * h];
    for y in 0..h {
        for x in 0..10 {
            data[y * w + x] = 60 + (((y + 1) & 1) * 2 + (x & 1)) as u16;
        }
    }
    expect_that!(
        masked_black(&data, w, (16, 1, 24, 5)),
        some(eq([60.0, 61.0, 62.0, 63.0]))
    );
}

#[gtest]
fn masked_columns_past_a_bright_edge_give_black() {
    let (w, h) = (40usize, 16usize);
    // A column never written, a bright one, eight masked (the outer two lighter), a brighter
    // dark run, then the picture; rows never written above it.
    let mut data = vec![1000u16; w * h];
    for y in 0..h {
        data[y * w] = 0;
        data[y * w + 2..][..8].copy_from_slice(&[268, 260, 260, 260, 260, 260, 260, 268]);
        data[y * w + 10..][..8].fill(300);
    }
    data[..8 * w].fill(0);
    expect_that!(masked_black(&data, w, (20, 8, 20, 8)), some(eq([260.0; 4])));
    // Masked rows at the edge are trusted before such columns.
    data[..8 * w].fill(512);
    expect_that!(masked_black(&data, w, (20, 8, 20, 8)), some(eq([512.0; 4])));
    // Five are too few.
    let mut data = vec![1000u16; w * h];
    (0..h).for_each(|y| data[y * w + 2..][..5].fill(260));
    expect_that!(masked_black(&data, w, (20, 0, 20, 16)), none());
}

/// Nikon's older Coolpix store the even rows, then the odd.
#[rstest]
#[case("NIKON", "E8800\0", [1, 3, 2, 4])]
#[case("NIKON", "NIKON D90\0", [1, 2, 3, 4])]
#[case("SONY", "E8800\0", [1, 2, 3, 4])]
fn an_older_coolpix_keeps_its_rows_in_two_fields(
    #[case] make: &str,
    #[case] model: &str,
    #[case] want: [u16; 4],
) {
    let strip = [1u16, 2, 3, 4]
        .map(|v| [v.to_le_bytes(); 4].concat())
        .concat();
    let file = camera_file(make, UNCOMPRESSED, (4, 4, 16), &strip, |at| {
        let entries = vec![(MODEL, 2, model.len() as u32, at)];
        (entries, model.as_bytes().to_vec())
    });
    let raw = decode_within(&file, 1 << 20).unwrap();
    assert_eq!([0, 1, 2, 3].map(|y| raw.data[y * 4]), want);
}

#[gtest]
fn masked_rows_serve_when_no_columns_are() {
    let (w, h) = (12usize, 20usize);
    let mut data = vec![900u16; w * h];
    data[..8 * w].fill(50);
    expect_that!(masked_black(&data, w, (0, 10, 12, 10)), some(eq([50.0; 4])));
    // No margin, nothing masked to measure.
    expect_that!(masked_black(&data, w, (0, 0, 12, 20)), none());
}

#[gtest]
fn a_filter_is_seen_from_an_offset_corner() {
    let rggb = [0, 1, 1, 2];
    expect_that!(shifted(rggb, 0, 0), eq(rggb));
    expect_that!(shifted(rggb, 1, 0), eq([1, 0, 2, 1]));
    expect_that!(shifted(rggb, 0, 1), eq([1, 2, 0, 1]));
    expect_that!(shifted(rggb, 3, 5), eq([2, 1, 1, 0]));
}

#[gtest]
fn a_lossless_frame_header_is_read() {
    let stream = crate::codecs::jpeg::tests::encode(&[1, 2, 3, 4, 5, 6, 7, 8], 2, 2, 12, 1);
    expect_that!(lossless_frame(&stream), some(eq((2, 2, 2, 1))));
    // Canon's mRAW: 2x2 luma per MCU, so 3 rows x 1 column of MCUs of 6 samples.
    let mraw = crate::codecs::jpeg::tests::encode_sampled(
        &[9; 18],
        1,
        4,
        15,
        crate::codecs::jpeg::Luma::Canon,
    );
    expect_that!(lossless_frame(&mraw), some(eq((3, 1, 6, 4))));
}

#[gtest]
fn sraw_luma_lands_in_raster_order_with_chroma_shared() {
    // Two 2x2 MCUs side by side: grey, then one with Cr above neutral by 100.
    let mcus = [10, 20, 30, 40, 16384, 16384, 50, 60, 70, 80, 16384, 16484];
    let (rgb, w, h) = ycc_rgb(&mcus, 2, 1, 4, &crate::camera::ycc::JPEG);
    expect_that!((w, h), eq((4, 2)));
    let red: Vec<u16> = rgb.iter().step_by(3).copied().collect();
    let green: Vec<u16> = rgb.iter().skip(1).step_by(3).copied().collect();
    let lift = 140;
    expect_that!(green[..2], eq([10, 20]));
    expect_that!(
        red,
        eq(&[10, 20, 50 + lift, 60 + lift, 30, 40, 70 + lift, 80 + lift])
    );
}

/// The version of a Canon's colour data gives its sRAW's chroma scale and black.
#[rstest]
#[case::the_40d(3, [1200, 881, 1100], Some([512.0; 4]))]
#[case::the_50d(6, [2118, 289, 1709], None)]
#[case::the_60d(9, [2118, 289, 1709], None)]
#[case::the_6d(10, [1200, 881, 1100], None)]
fn sraw_chroma_goes_by_the_colour_datas_version(
    #[case] version: u32,
    #[case] want: [u16; 3],
    #[case] black: Option<[f32; 4]>,
) {
    use crate::codecs::jpeg::{Luma, tests::encode_sampled};
    let mcu = [1000, 1000, 1000, 1000, 16484, 16584];
    let stream = encode_sampled(&mcu, 1, 4, 15, Luma::Canon);
    let file = with_maker_note(&directory(&[(balance::CANON_COLOR_DATA, 3, 1, version)]));
    let tiff = Tiff::new(&file).unwrap();
    let image = cr2::lossless(&tiff, &tiff.ifd(8).unwrap(), &stream, &[], 1 << 20).unwrap();
    assert_eq!((image.width, image.height, image.black), (2, 2, black));
    for px in image.data.as_chunks::<3>().0 {
        assert!(
            px.iter()
                .zip(want)
                .all(|(got, want)| got.abs_diff(want) <= 1),
            "{px:?}"
        );
    }
}

#[gtest]
fn only_a_whole_rgb_picture_of_eight_megapixels_or_less_is_a_thumbnail() {
    let wide = 1 << 12;
    // One directory: how many it gives, of a picture this large in these samples.
    let count = |w: u32, h: u32, compression: u32, photometric: u32, samples: u32| {
        let len = w * h * 3;
        let mut file = b"II*\0\x08\0\0\0".to_vec();
        file.extend(directory(&[
            (IMAGE_WIDTH, 4, 1, w),
            (IMAGE_LENGTH, 4, 1, h),
            (BITS_PER_SAMPLE, 3, 3, 122),
            (COMPRESSION, 3, 1, compression),
            (PHOTOMETRIC, 3, 1, photometric),
            (STRIP_OFFSETS, 4, 1, 128),
            (SAMPLES_PER_PIXEL, 3, 1, samples),
            (STRIP_BYTE_COUNTS, 4, 1, len),
        ]));
        file.resize(122, 0);
        file.extend([8, 0, 8, 0, 8, 0]);
        file.resize(128 + len as usize, 7);
        let tiff = Tiff::new(&file).unwrap();
        thumbnails(&tiff, &[tiff.ifd(8).unwrap()]).len()
    };
    expect_that!(count(2, 1, UNCOMPRESSED, 2, 3), eq(1));
    expect_that!(count(wide, 1 << 11, UNCOMPRESSED, 2, 3), eq(1));
    expect_that!(count(wide, (1 << 11) + 1, UNCOMPRESSED, 2, 3), eq(0));
    expect_that!(count(0, 2, UNCOMPRESSED, 2, 3), eq(0));
    expect_that!(count(2, 0, UNCOMPRESSED, 2, 3), eq(0));
    expect_that!(count(2, 1, LOSSLESS_JPEG, 2, 3), eq(0));
    expect_that!(count(2, 1, UNCOMPRESSED, 1, 3), eq(0));
    expect_that!(count(2, 1, UNCOMPRESSED, 2, 4), eq(0));
}

#[gtest]
fn ycc_tiles_are_placed_and_cut_at_the_image_edge() {
    use crate::codecs::jpeg::{Luma, tests::encode_sampled};
    // Tiles of 4x4 luma (2x2 MCUs of 2x2) for an image 6 wide: the second tile's right
    // column of MCUs lies past the edge.
    let first: Vec<u16> = (0..24).map(|v| 100 + v).collect();
    let second: Vec<u16> = (0..24).map(|v| 200 + v).collect();
    let mut bytes = encode_sampled(&first, 2, 4, 15, Luma::Sony);
    let at = bytes.len();
    bytes.extend(encode_sampled(&second, 2, 4, 15, Luma::Sony));
    let tiff = Tiff {
        bytes: &bytes,
        little: true,
        first_ifd: 0,
        shift: 0,
    };
    let layout = Layout {
        tile_w: 4,
        tile_h: 4,
        across: 2,
        height: 4,
        offsets: vec![0.0, at as f64],
        counts: vec![at as f64, (bytes.len() - at) as f64],
    };
    let (mcus, luma) = ycc_tiles(&tiff, &layout, 6, 4).unwrap();
    expect_that!(luma, eq(4));
    // MCU rows of three: two from the first tile, one from the second.
    expect_that!(
        mcus[..18],
        eq(&[first[..12].to_vec(), second[..6].to_vec()].concat()[..])
    );
    expect_that!(
        mcus[18..],
        eq(&[first[12..].to_vec(), second[12..18].to_vec()].concat()[..])
    );
}

#[gtest]
fn a_sony_small_raw_is_full_colour() {
    use crate::codecs::jpeg::{Luma, tests::encode_sampled};
    // Two by two grey MCUs of 2x2 luma.
    let mcus = [1000, 2000, 3000, 4000].map(|y| [y, y + 1, y + 2, y + 3, 16384, 16384]);
    let strip = encode_sampled(mcus.as_flattened(), 2, 4, 15, Luma::Sony);
    let mut file = camera_file("SONY", LOSSLESS_JPEG, (4, 4, 15), &strip, |_| {
        (vec![], vec![])
    });
    let photometric = |v| directory(&[(PHOTOMETRIC, 3, 1, v)])[2..14].to_vec();
    let entry = photometric(CFA);
    let at = file.windows(12).position(|w| w == entry).unwrap();
    file[at..at + 12].copy_from_slice(&photometric(YCBCR));
    let raw = decode_within(&file, 1 << 20).unwrap();
    expect_that!((raw.width, raw.height, raw.cpp), eq((4, 4, 3)));
    let red: Vec<u16> = raw.data.iter().step_by(3).copied().collect();
    let rows = [
        [1000, 1001, 2000, 2001],
        [1002, 1003, 2002, 2003],
        [3000, 3001, 4000, 4001],
        [3002, 3003, 4002, 4003],
    ];
    expect_that!(red, eq(rows.as_flattened()));
}

#[gtest]
fn full_colour_samples_develop_without_a_filter() {
    let (w, h) = (4, 2);
    let image = Image {
        width: w,
        height: h,
        data: (0..w * h * 3).map(|v| v as u16 * 100).collect(),
        cfa: None,
        hint: Some([0, 1, 1, 2]),
        area: (0, 0, w as u32, h as u32),
        crop: (0, 0, w as u32, h as u32),
        black: None,
        white: White::Bits(16),
    };
    let raw = finish(image, &[], 1);
    expect_that!((raw.cpp, raw.cfa.is_none()), eq((3, true)));
    expect_that!(raw.white[0], eq(2300.0));
    expect_that!(raw.black.at(1, 3, 2, 3), eq(0.0));
}

/// A photo of `bits` whose samples run evenly up to `brightest`, `more` of them there.
fn unstated(bits: u32, brightest: u16, more: usize) -> Image {
    let (w, h) = (64, 64);
    let mut data: Vec<u16> = (0..w * h)
        .map(|i| (i * usize::from(brightest) / (w * h - 1)) as u16)
        .collect();
    data[..more].fill(brightest);
    Image {
        width: w,
        height: h,
        data,
        cfa: Some(Cfa::bayer([0, 1, 1, 2])),
        hint: None,
        area: (0, 0, w as u32, h as u32),
        crop: (0, 0, w as u32, h as u32),
        black: None,
        white: White::Bits(bits),
    }
}

/// The brightest sample of a photo is the sensor's limit only where highlights clipped.
#[rstest]
#[case::dark(14, 4084, 0, 16383.0)]
#[case::dark_at_twelve_bits(12, 878, 0, 4095.0)]
#[case::a_few_bright_specks(14, 4084, 2, 16383.0)]
#[case::clipped_well_under_the_top(14, 13583, 200, 13583.0)]
#[case::clipped_in_a_dark_photo(14, 13583, 40, 13583.0)]
#[case::almost_at_the_top(14, 15000, 0, 15000.0)]
#[case::just_past_the_top(12, 4097, 0, 4097.0)]
#[case::twelve_bits_stored_in_sixteen(16, 838, 0, 4095.0)]
#[case::fourteen_stored_in_sixteen(16, 9810, 0, 16383.0)]
#[case::sixteen(16, 29248, 0, 65535.0)]
fn unstated_white_is_the_brightest_sample_or_the_top(
    #[case] bits: u32,
    #[case] brightest: u16,
    #[case] more: usize,
    #[case] want: f32,
) {
    let raw = finish(unstated(bits, brightest, more), &[], 1);
    assert_that!(raw.white, eq([want; 3]));
}

/// Without a preview to say how bright a photo is, its brightest sample still comes out as white.
#[gtest]
fn a_dark_photo_without_a_preview_is_as_bright_as_it_was() {
    let mut raw = finish(unstated(14, 4096, 0), &[], 1);
    expect_that!(raw.exposure, near(2.0, 0.001));
    let new = raw.develop().unwrap();
    (raw.white, raw.exposure) = ([4096.0; 3], 0.0);
    let old = raw.develop().unwrap();
    let mean = |p: &[u8]| p.iter().map(|&v| f32::from(v)).sum::<f32>() / p.len() as f32;
    expect_that!(mean(&new.pixels), near(mean(&old.pixels), 6.0));
}

/// Blue that white balance lifts past the brightest sample of a dim photo is not cut off there.
#[gtest]
fn a_dim_sky_keeps_its_blue() {
    let mut image = unstated(14, 0, 0);
    for (i, v) in image.data.iter_mut().enumerate() {
        // Red 1000, green 2000, blue 3000 on RGGB, and one speck brighter.
        *v = [1000, 2000, 2000, 3000][(i / 64 % 2) * 2 + i % 2];
    }
    image.data[0] = 3100;
    let mut raw = finish(image, &[], 1);
    raw.neutral = [0.5, 1.0, 0.5];
    raw.exposure = 1.0;
    raw.tone_curve = None;
    let sky = raw.develop().unwrap();
    let [r, g, b] = [0, 1, 2].map(|k| sky.pixels[(32 * sky.width + 32) * 3 + k]);
    // Balanced, red and green are even and blue is three times as bright: 1.73 as sRGB has it.
    expect_that!(r.abs_diff(g), le(2));
    expect_that!(f32::from(b) / f32::from(g), near(1.6, 0.15));
}

#[gtest]
fn a_filters_four_black_levels_repeat_two_by_two() {
    let image = Image {
        width: 4,
        height: 4,
        data: vec![100; 16],
        cfa: Some(Cfa::bayer([0, 1, 1, 2])),
        hint: None,
        area: (0, 0, 4, 4),
        crop: (0, 0, 4, 4),
        black: Some([1.0, 2.0, 3.0, 4.0]),
        white: White::Bits(16),
    };
    let raw = finish(image, &[], 1);
    let at = [(0, 0), (0, 1), (1, 0), (1, 1), (2, 3)].map(|(y, x)| raw.black.at(y, x, 0, 1));
    expect_that!(at, eq([1.0, 2.0, 3.0, 4.0, 2.0]));
}

#[gtest]
fn a_small_nef_is_linear_rgb_and_no_mosaic() {
    let raw = decode_within(&small_nef(4), 1 << 20).unwrap();
    assert_that!((raw.width, raw.height, raw.cpp), eq((4, 2, 3)));
    expect_that!(raw.cfa, none());
    expect_that!(raw.black.levels, eq(&vec![0.0; 3]));
    // Four times 65535 times the light sRGB's formula gives each value over 4095.
    for (x, v) in [(0, 12736), (1, 3618), (4, 0), (5, 65535), (6, 495)] {
        expect_that!(raw.data[x * 3..][..3], eq(&[v; 3]), "pixel {x}");
    }
    // Luma 400 with Cb and Cr 100 over their middle: 540.2, 294.2 and 577.2.
    for (&got, want) in raw.data[6..9].iter().zip([4117, 1623, 4611]) {
        expect_that!(got.abs_diff(want), le(3), "{got} for {want}");
    }
}

#[gtest]
fn a_small_nef_of_odd_width_or_cut_short_is_refused() {
    let refused = |w| decode_within(&small_nef(w), 1 << 20).map(|raw| raw.width);
    expect_that!(refused(3), err(pat!(Error::Unsupported(anything()))));
    expect_that!(refused(6), err(anything()));
}

#[gtest]
fn a_nef_whose_strip_is_cut_short_comes_back_partial() {
    let mut file = fuzz_seeds()
        .into_iter()
        .find_map(|(name, file)| (name == "nikon_long.nef").then_some(file))
        .unwrap();
    let whole = decode_within(&file, 1 << 20).unwrap();
    expect_that!(whole.partial, eq(false));
    // Halve the length its StripByteCounts entry (one LONG) gives.
    let entry = [STRIP_BYTE_COUNTS, 4, 1, 0].map(u16::to_le_bytes).concat();
    let at = file.windows(8).position(|w| w == entry).unwrap() + 8;
    let length = u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
    file[at..at + 4].copy_from_slice(&(length / 2).to_le_bytes());
    let cut = decode_within(&file, 1 << 20).unwrap();
    expect_that!(cut.partial, eq(true));
    expect_that!(cut.data[..64], eq(&whole.data[..64]));
}

/// The note's offsets count from its start, and a length past the file's end is cut to it.
#[rstest::rstest]
#[case(9)]
#[case(0x0404_0404)]
fn samsungs_maker_note_gives_its_preview(#[case] len: u32) {
    // One entry a directory: 18 bytes. The second's two, 30.
    let mut note = directory(&[(0x35, 4, 1, 18)]);
    note.extend(directory(&[
        (JPEG_OFFSET, 4, 1, 48),
        (JPEG_LENGTH, 4, 1, len),
    ]));
    note.extend(b"\xFF\xD8 a jpeg");
    note.truncate(48 + 9);
    let file = camera_file("SAMSUNG", UNCOMPRESSED, (4, 4, 16), &[0; 32], |at| {
        exif_note(at, &note)
    });
    let tiff = Tiff::new(&file).unwrap();
    let ifd0 = tiff.ifd(tiff.first_ifd).unwrap();
    assert_eq!(samsung::preview(&tiff, &ifd0), Some(&note[48..]));
}

#[test]
fn nikons_maker_note_gives_its_preview() {
    // The note's own TIFF: a header of 8 bytes, a directory of 18, then the preview's of 30.
    let mut note = b"Nikon\0\x02\x10\0\0II*\0\x08\0\0\0".to_vec();
    note.extend(directory(&[(0x11, 4, 1, 26)]));
    note.extend(directory(&[
        (JPEG_OFFSET, 4, 1, 56),
        (JPEG_LENGTH, 4, 1, 9),
    ]));
    note.extend(b"\xFF\xD8 a jpeg");
    let file = with_maker_note(&note);
    let tiff = Tiff::new(&file).unwrap();
    let ifd0 = tiff.ifd(tiff.first_ifd).unwrap();
    assert_eq!(nikon::preview(&tiff, &ifd0), Some(&note[66..]));
}

#[test]
fn a_plain_maker_note_is_a_directory_where_it_lies() {
    let file = with_maker_note(&directory(&[(0x96, 4, 1, 7)]));
    let tiff = Tiff::new(&file).unwrap();
    let ifd0 = tiff.ifd(tiff.first_ifd).unwrap();
    let note = crate::camera::maker_note_ifd(&tiff, &ifd0).unwrap();
    assert_eq!(tiff.uint(&note, 0x96).unwrap(), 7);
}

/// Where cameras up to about 2016 (`SONY_BLACK_LEVEL`) and the DSC-R1 keep it, at 14 bits.
#[rstest::rstest]
#[case::arw(SONY_BLACK_LEVEL, 3, 0, 16, [800.0, 801.0, 802.0, 803.0])]
#[case::packed_to_12_bits(SONY_BLACK_LEVEL, 3, 0, 12, [200.0, 200.25, 200.5, 200.75])]
#[case::r1(SR2_BLACK_LEVEL, 3, 0, 16, [800.0, 801.0, 802.0, 803.0])]
#[case::not_shorts(SONY_BLACK_LEVEL, 4, 0, 16, [0.0; 4])]
#[case::cut_short(SONY_BLACK_LEVEL, 3, 1, 16, [0.0; 4])]
fn sonys_black_is_read_from_its_encrypted_directory(
    #[case] tag: u16,
    #[case] kind: u16,
    #[case] past_end: u32,
    #[case] bits: u32,
    #[case] want: [f32; 4],
) {
    let strip = vec![5; (8 * 4 * bits / 8) as usize];
    let compression = if bits == 12 { SONY } else { UNCOMPRESSED };
    let file = camera_file("SONY", compression, (8, 4, bits), &strip, |at| {
        // A plain directory of 42 bytes, then the encrypted one: one entry, and its values
        // 18 bytes in, though their offset counts from the start of the file.
        let start = at + 42;
        let mut locked = directory(&[(tag, kind, 4, start + 18)]);
        locked.extend([800u16, 801, 802, 803].map(u16::to_le_bytes).as_flattened());
        srf::unlock(&mut locked, 0x1234_5678);
        let mut bytes = directory(&[
            (SR2_OFFSET, 4, 1, start),
            (SR2_LENGTH, 4, 1, locked.len() as u32 + past_end),
            (SR2_KEY, 7, 4, 0x1234_5678),
        ]);
        bytes.extend(locked);
        (vec![(DNG_PRIVATE_DATA, 1, 4, at)], bytes)
    });
    let raw = decode_within(&file, 1 << 20).unwrap();
    assert_eq!(raw.black.levels, want);
}

/// Its notes give 200 at 12 bits or 3208 at 16; samples are packed or fill 16-bit words.
#[rstest::rstest]
#[case(NRW_COLOR_BALANCE, b"NRW 0104", 32, 200, 12, 200.0)]
#[case(NRW_COLOR_BALANCE, b"NRW 0101", 32, 200, 16, 3200.0)]
#[case(NIKON_COLOR_BALANCE, b"0500", 54, 3208, 16, 3208.0)]
#[case(NIKON_COLOR_BALANCE, b"0502", 56, 3208, 12, 200.5)]
#[case::another_layout(NRW_COLOR_BALANCE, b"NRW 0100", 32, 200, 12, 0.0)]
#[case::a_dslrs(NIKON_COLOR_BALANCE, b"0217", 54, 3208, 12, 0.0)]
fn a_coolpixs_black_is_among_its_colour_balance(
    #[case] tag: u16,
    #[case] version: &[u8],
    #[case] at: usize,
    #[case] value: u16,
    #[case] stored: u32,
    #[case] want: f32,
) {
    let mut balance = [0; 64];
    balance[..version.len()].copy_from_slice(version);
    balance[at..at + 2].copy_from_slice(&value.to_le_bytes());
    let mut note = b"Nikon\0\x02\0\0\0II*\0\x08\0\0\0".to_vec();
    note.extend(directory(&[(tag, 7, 64, 26)]));
    note.extend(balance);
    let strip = vec![5; (8 * 4 * stored / 8) as usize];
    let file = camera_file("NIKON", UNCOMPRESSED, (8, 4, 12), &strip, |at| {
        exif_note(at, &note)
    });
    let raw = decode_within(&file, 1 << 20).unwrap();
    assert_eq!(raw.black.levels, [want; 4]);
}

/// A CR2's slices, whole and not, its borders and its limits, as they were read.
#[test]
fn cr2s_are_put_together_as_they_were() {
    use crate::codecs::jpeg::{Luma, tests::encode, tests::encode_sampled};
    let mut lines = Vec::new();
    // Borders of nine values, and of eight, which are none.
    let notes = [9u32, 8].map(|n| {
        let mut note = directory(&[(cr2::CANON_SENSOR_INFO, 3, n, 62)]);
        let borders = [34u16, 200, 12, 1, 1, 6, 2, 190, 9];
        note.extend(borders.map(u16::to_le_bytes).as_flattened());
        with_maker_note(&note)
    });
    let mut one = |name: String, file: &[u8], stream: &[u8], slices: &[f64], most: usize| {
        let tiff = Tiff::new(file).unwrap();
        let ifd0 = tiff.ifd(8).unwrap();
        let told = cr2::lossless(&tiff, &ifd0, stream, slices, most).map(|i| {
            let data = sum(i.data.iter().map(|&v| v.into()));
            (i.width, i.height, i.area, i.black, i.crop, data)
        });
        lines.push(format!("{name} {told:?}"));
    };
    let samples: Vec<u16> = (0..2400).map(|i| 1000 + (chance(i) % 64) as u16).collect();
    let stream = encode(&samples, 100, 2, 12, 1);
    for (k, slices) in [
        &[][..],
        &[2.0, 64.0, 72.0],
        &[1.0, 80.0, 120.0],
        &[1.0, 63.0, 137.0],
        &[9.0, 20.0, 20.0],
        &[0.0, 200.0, 200.0],
        &[0.0, 0.0, 100.0],
        &[1.0, 0.0, 200.0],
        &[-1.0, 200.0, 100.0],
        &[63.0, 1.0, 137.0],
        &[64.0, 1.0, 136.0],
        &[1.0, 64.0, 0.0],
        &[0.0, 1.0, 0.0],
        &[1.0, 100.0, 107.0],
        &[1.0, 100.0],
    ]
    .into_iter()
    .enumerate()
    {
        for (n, file) in notes.iter().enumerate() {
            for most in [2400, 2399] {
                one(
                    format!("slices {k}/{n}/{most}"),
                    file,
                    &stream,
                    slices,
                    most,
                );
            }
        }
    }
    for luma in [2, 4] {
        let mcus: Vec<u16> = (0..6 * 5 * (luma + 2))
            .map(|i| 16000 + (chance(i) % 700) as u16)
            .collect();
        let stream = encode_sampled(&mcus, 6, luma, 15, Luma::Canon);
        let across = 6.0 * (luma + 2) as f64;
        for (k, slices) in [
            vec![],
            vec![0.0, 1.0, across],
            vec![1.0, across / 2.0, across / 2.0],
        ]
        .iter()
        .enumerate()
        {
            for most in [mcus.len(), mcus.len() - 1] {
                one(
                    format!("small {luma}/{k}/{most}"),
                    &notes[0],
                    &stream,
                    slices,
                    most,
                );
            }
        }
    }
    // A frame that claims a sample to every bit its data has, and more.
    let stream = encode(&[100; 64], 8, 1, 12, 1);
    let frame = stream.windows(2).position(|w| w == [0xFF, 0xC3]).unwrap();
    for more in 0..3 {
        let mut stream = stream.clone();
        let rows = (stream.len() - 1 + more) as u16;
        stream[frame + 5..][..2].copy_from_slice(&rows.to_be_bytes());
        one(format!("claims {more}"), &notes[0], &stream, &[], 1 << 20);
    }
    pinned("cr2", &lines, |_| 0.0);
}

/// Every maker's samples in every coding, as long as each way to pack them needs, a byte less and
/// one more, are read or refused as they were.
#[test]
fn every_makers_samples_are_read_as_they_were() {
    let makers = [
        "Canon",
        "NIKON",
        "SONY",
        "Panasonic",
        "OLYMPUS",
        "SAMSUNG",
        "PENTAX",
        "Kodak",
        "Hasselblad",
        "Leaf",
        "Phase One",
        "RICOH",
        "SEIKO EPSON",
        "Leica",
        "Minolta",
    ];
    let codings = [
        UNCOMPRESSED,
        OLD_JPEG,
        LOSSLESS_JPEG,
        8,
        262,
        SONY,
        32769,
        SAMSUNG_PACKED,
        SAMSUNG_CODED,
        PACKBITS,
        NIKON,
        KODAK,
        PENTAX,
    ];
    let of = |make: &&str| {
        let lines = codings.map(|coding| {
            let mut told = String::new();
            for (w, h) in [(32, 16), (18, 10)] {
                for bits in [8, 12, 14, 16] {
                    let n = (w * h) as usize;
                    let needs = n * bits as usize / 8;
                    for len in [
                        n,
                        n * 3 / 2 - 1,
                        n * 3 / 2,
                        needs - 1,
                        needs,
                        needs + 1,
                        2 * n - 1,
                        2 * n,
                    ] {
                        let noise = len % 2 == 1;
                        let of = |i| {
                            if noise {
                                chance(i) as u8
                            } else {
                                (i / 16) as u8 & 15
                            }
                        };
                        let strip: Vec<u8> = (0..len).map(of).collect();
                        let file = camera_file(make, coding, (w, h, bits), &strip, no_tail);
                        told += &crate::seeds::decoded(&file);
                    }
                }
            }
            format!("{} {coding} {told}", make.replace(' ', "_"))
        });
        lines.to_vec()
    };
    use rayon::prelude::*;
    let lines: Vec<String> = makers.par_iter().flat_map_iter(of).collect();
    pinned("makers", &lines, |_| 0.0);
}

/// What an entry of [`written`] holds.
#[derive(Clone)]
enum Held {
    Shorts(Vec<u16>),
    Longs(Vec<u32>),
    Bytes(Vec<u8>),
    /// The place of a directory of the file.
    Directory(usize),
    /// The place of these samples, after everything else; their count goes in a second entry.
    Strip(Vec<u8>),
}
use Held::{Bytes, Directory, Longs, Shorts, Strip};

/// A little-endian TIFF of `dirs`, the first `chained` of them one after another: each is followed
/// by its longer values, and all by `gap` and the strips.
fn written(dirs: &[Vec<(u16, Held)>], chained: usize, gap: &[u8]) -> Vec<u8> {
    let bytes_of = |held: &Held| match held {
        Shorts(v) => (3, v.len(), v.iter().flat_map(|v| v.to_le_bytes()).collect()),
        Longs(v) => (4, v.len(), v.iter().flat_map(|v| v.to_le_bytes()).collect()),
        Bytes(v) => (7, v.len(), v.clone()),
        Directory(_) | Strip(_) => (4, 1, vec![0; 4]),
    };
    let long = |held: &Held| {
        Some(bytes_of(held).2)
            .filter(|b| b.len() > 4)
            .map_or(0, |b| b.len())
    };
    let strips = |dir: &[(u16, Held)]| dir.iter().filter(|e| matches!(e.1, Strip(_))).count();
    let mut places = vec![8];
    for dir in dirs {
        let own = 2 + 12 * (dir.len() + strips(dir)) + 4;
        let end = places[places.len() - 1] + own + dir.iter().map(|e| long(&e.1)).sum::<usize>();
        places.push(end);
    }
    let mut strip_at = places[dirs.len()] + gap.len();
    let mut file = b"II*\0\x08\0\0\0".to_vec();
    let mut samples = gap.to_vec();
    for (k, dir) in dirs.iter().enumerate() {
        let count = dir.len() + strips(dir);
        let mut after = places[k] + 2 + 12 * count + 4;
        let (mut entries, mut values) = (Vec::new(), Vec::<u8>::new());
        for (tag, held) in dir {
            let (kind, n, bytes) = bytes_of(held);
            let value = match held {
                Directory(d) => places[*d] as u32,
                Strip(s) => {
                    entries.push((STRIP_BYTE_COUNTS, 4, 1, s.len() as u32));
                    samples.extend(s);
                    strip_at += s.len();
                    (strip_at - s.len()) as u32
                }
                _ if bytes.len() > 4 => {
                    values.extend(&bytes);
                    after += bytes.len();
                    (after - bytes.len()) as u32
                }
                _ => bytes.iter().rev().fold(0, |v, &b| v << 8 | u32::from(b)),
            };
            entries.push((*tag, kind, n as u32, value));
        }
        entries.sort_by_key(|e| e.0);
        let at = file.len() + 2 + 12 * count;
        file.extend(directory(&entries));
        if k + 1 < chained {
            file[at..at + 4].copy_from_slice(&(places[k + 1] as u32).to_le_bytes());
        }
        file.extend(values);
    }
    file.extend(samples);
    file
}

/// Files whose directories are of no mosaic, or say what few do, each with one thing of it changed,
/// are read or refused as they were.
#[test]
fn odd_files_are_read_as_they_were() {
    use crate::camera::kodak::{DC120, KDC_FILTER, KDC_HEIGHT, KDC_WIDTH};
    let mut lines = Vec::new();
    let mut one = |name: &str, file: &[u8], most: usize| {
        let told = decode_within(file, most).map(|raw| {
            let data = sum(raw.data.iter().map(|&v| v.into()));
            let first = raw.data[..raw.data.len().min(6)].to_vec();
            let filter = raw.cfa.map(|c| format!("{c:?}")[36..46].to_owned());
            let levels = (raw.black.levels, raw.white, raw.orientation);
            (
                raw.width,
                raw.height,
                raw.active_area,
                raw.crop,
                levels,
                filter,
                data,
                first,
            )
        });
        lines.push(format!("{} {told:?}", name.replace(' ', "_")));
    };
    let noise = |n: usize| -> Vec<u8> { (0..n).map(|i| chance(i) as u8).collect() };
    let named = |make: &str| (MAKE, Bytes([make.as_bytes(), &[0]].concat()));
    // A picture's directory: its size, coding, colours, samples and bits.
    let picture =
        |[w, h]: [u16; 2], coding: u16, colours: u16, samples: u16, bits: u16, strip: usize| {
            vec![
                (IMAGE_WIDTH, Shorts(vec![w])),
                (IMAGE_LENGTH, Shorts(vec![h])),
                (COMPRESSION, Shorts(vec![coding])),
                (PHOTOMETRIC, Shorts(vec![colours])),
                (SAMPLES_PER_PIXEL, Shorts(vec![samples])),
                (BITS_PER_SAMPLE, Shorts(vec![bits; samples.into()])),
                (STRIP_OFFSETS, Strip(noise(strip))),
            ]
        };
    // A film scanner's, and Kodak's companded ones: a good directory, and one a thing apart.
    let curve = |n: u16| {
        (
            GRAY_RESPONSE_CURVE,
            Shorts((0..n).map(|i| i * 3 + 7).collect()),
        )
    };
    for (make, good) in [
        ("Nikon", (1, 2, 3, 8, 6 * 4 * 3)),
        ("Nikon", (1, 2, 3, 16, 6 * 4 * 6)),
        ("Kodak", (1, 1, 1, 8, 6 * 4)),
    ] {
        let (coding, colours, samples, bits, len) = good;
        for (k, dir) in [
            picture([6, 4], coding, colours, samples, bits, len),
            picture([6, 4], coding, colours, samples, bits, len - 1),
            picture([6, 4], 5, colours, samples, bits, len),
            picture([6, 4], coding, colours ^ 3, samples, bits, len),
            picture([6, 4], coding, colours, 2, bits, len),
            picture([6, 4], coding, colours, samples, 4, len),
            picture([0, 4], coding, colours, samples, bits, len),
            picture([6, 0], coding, colours, samples, bits, len),
        ]
        .into_iter()
        .enumerate()
        {
            for (n, count) in [256, 255].into_iter().enumerate() {
                let small = picture([2, 2], coding, colours, samples, bits, 24);
                let first = vec![named(make), curve(count)];
                let file = written(&[first, small, dir.clone()], 3, &[]);
                for most in [24, 23] {
                    one(&format!("{make}{bits} {k}/{n}/{most}"), &file, most);
                }
            }
        }
    }
    // Kodak's KDC: its samples follow what comes last.
    let kdc = |[w, h]: [u16; 2], order: [usize; 3], pad: usize, long: usize| {
        let mut dirs = vec![
            vec![
                named("EASTMAN KODAK COMPANY"),
                (SUB_IFDS, Directory(order[0])),
                (KDC_IFD, Directory(order[1])),
                (EXIF_IFD, Directory(order[2])),
            ],
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ];
        dirs[order[0]] = vec![(IMAGE_WIDTH, Bytes(vec![1; 9]))];
        dirs[order[1]] = vec![
            (KDC_WIDTH, Shorts(vec![w])),
            (KDC_HEIGHT, Shorts(vec![h])),
            (KDC_FILTER, Bytes(b"GBRG".to_vec())),
        ];
        dirs[order[2]] = vec![(0x8827, Bytes(vec![2; long]))];
        let mut gap = vec![0xAB; if order[0] == 3 { 16 } else { 0 }];
        gap.resize(gap.len() + pad, 0xFF);
        let mut file = written(&dirs, 1, &gap);
        file.extend(noise(8 * 6 * 3 / 2));
        file
    };
    for (k, (order, long)) in [([3, 2, 1], 5), ([1, 2, 3], 40), ([1, 3, 2], 5)]
        .into_iter()
        .enumerate()
    {
        for pad in [0, 3] {
            for (size, most) in [([8, 6], 48), ([8, 6], 47), ([0, 6], 48), ([8, 0], 48)] {
                let file = kdc(size, order, pad, long);
                one(
                    &format!("KDC{k} {size:?}/{pad}/{most}").replace(", ", "x"),
                    &file,
                    most,
                );
            }
        }
    }
    // Kodak's DC120, told by its samples' number.
    let (w, h) = DC120;
    for (k, (bits, len)) in [(8, w * h), (8, w * h - 1), (8, w * h + 1), (16, w * h)]
        .into_iter()
        .enumerate()
    {
        let mut dir = picture([1280, 960], 1, CFA as u16, 1, bits, len);
        dir.push(named("Eastman Kodak Company"));
        one(&format!("DC120 {k}"), &written(&[dir], 1, &[]), 1 << 22);
    }
    // A mosaic of 8x4 16-bit samples and what its directory, and its EXIF, may say of it.
    let whole = |more: &[(u16, Held)], exif: &[(u16, Held)]| {
        let mut dir = picture([8, 4], 1, CFA as u16, 1, 16, 64);
        dir.extend_from_slice(&[named("Leica"), (EXIF_IFD, Directory(1))]);
        dir.extend_from_slice(more);
        written(&[dir, exif.to_vec()], 1, &[])
    };
    for (k, more) in [
        vec![
            (DEFAULT_CROP_ORIGIN, Longs(vec![1, 1])),
            (DEFAULT_CROP_SIZE, Longs(vec![6, 2])),
        ],
        vec![
            (DEFAULT_CROP_ORIGIN, Longs(vec![1])),
            (DEFAULT_CROP_SIZE, Longs(vec![6, 2])),
        ],
        vec![
            (DEFAULT_CROP_ORIGIN, Longs(vec![1, 1])),
            (DEFAULT_CROP_SIZE, Longs(vec![6])),
        ],
        vec![(DEFAULT_CROP_ORIGIN, Longs(vec![1, 1]))],
        vec![
            (BLACK_LEVEL, Shorts(vec![5, 6, 7, 8])),
            (WHITE_LEVEL, Shorts(vec![999])),
        ],
        vec![
            (BLACK_LEVEL, Shorts(vec![5])),
            (ORIENTATION, Shorts(vec![8])),
        ],
    ]
    .into_iter()
    .enumerate()
    {
        one(&format!("said {k}"), &whole(&more, &[]), 1 << 10);
    }
    for (k, filter) in [
        &[0u8, 2, 0, 2, 2, 1, 1, 0][..],
        &[2, 0, 2, 0, 2, 1, 1, 0],
        &[2, 0, 0, 2, 2, 1, 1, 0],
        &[0, 3, 0, 3, 2, 1, 1, 0],
        &[2, 0, 2, 0, 2, 1, 1, 0, 0],
        &[2, 0, 2, 0, 2, 1, 1],
        &[2, 0, 2, 0, 1, 0, 2, 1],
        &[2, 0, 2, 0, 1, 1, 0, 2],
    ]
    .into_iter()
    .enumerate()
    {
        let exif = [(EXIF_CFA_PATTERN, Bytes(filter.to_vec()))];
        one(&format!("exif {k}"), &whole(&[], &exif), 1 << 10);
    }
    // The earliest Nikons' header, of a strip too short to be packed, and one not.
    let (coded, header) = crate::camera::nikon::tests::fuzz_strip(32);
    let old = [&vec![0; 2110][..], &header].concat();
    // Its words are the file's, little-endian.
    let old: Vec<u8> = (0..old.len())
        .map(|i| old[if i < 2112 { i } else { i ^ 1 }])
        .collect();
    for (k, len) in [coded.len(), 47, 48, 49].into_iter().enumerate() {
        let mut dir = picture([8, 4], NIKON as u16, CFA as u16, 1, 12, 0);
        dir.pop();
        let mut strip = coded.clone();
        strip.resize(len, 0);
        dir.extend([
            (STRIP_OFFSETS, Strip(strip)),
            named("NIKON"),
            (EXIF_IFD, Directory(1)),
        ]);
        let note = directory(&[(
            crate::camera::nikon::NIKON_OLD_HEADER,
            7,
            old.len() as u32,
            0,
        )]);
        // The note's offsets are the file's: it is where the second directory's values start.
        let place = 8 + 2 + 12 * 10 + 4 + b"NIKON\0".len() as u32 + 2 + 12 + 4;
        let mut note = [&note[..], &old].concat();
        note[10..14].copy_from_slice(&(place + 18).to_le_bytes());
        let file = written(&[dir, vec![(MAKER_NOTE, Bytes(note))]], 1, &[]);
        one(&format!("D1X {k}"), &file, 1 << 10);
    }
    // Directories one after another, no more than sixteen of them, and one that follows itself.
    let file = written(&vec![vec![named("Leica")]; 20], 20, &[]);
    assert_eq!(chain(&Tiff::new(&file).unwrap()).unwrap().len(), 16);
    let mut file = written(&[vec![named("Leica")]], 1, &[]);
    file[22..26].copy_from_slice(&8u32.to_le_bytes());
    assert_eq!(chain(&Tiff::new(&file).unwrap()).unwrap().len(), 1);
    pinned("odd_files", &lines, |_| 0.0);
}

/// Two rows of two tiles, of three by two MCUs, for an image of five by three of them.
#[gtest]
fn ycc_tiles_are_placed_in_rows() {
    use crate::codecs::jpeg::{Luma, tests::encode_sampled};
    let tiles: Vec<Vec<u16>> = (1..5)
        .map(|t| (0..36).map(|v| t * 100 + v).collect())
        .collect();
    let coded = tiles
        .iter()
        .map(|t| encode_sampled(t, 3, 4, 15, Luma::Sony));
    let coded: Vec<_> = coded.collect();
    let bytes = coded.concat();
    let tiff = Tiff {
        bytes: &bytes,
        little: true,
        first_ifd: 0,
        shift: 0,
    };
    let mut at = 0;
    let offsets = coded.iter().map(|t| {
        at += t.len();
        (at - t.len()) as f64
    });
    let mut layout = Layout {
        tile_w: 6,
        tile_h: 4,
        across: 2,
        height: 6,
        offsets: offsets.collect(),
        counts: coded.iter().map(|t| t.len() as f64).collect(),
    };
    let (mcus, luma) = ycc_tiles(&tiff, &layout, 10, 6).unwrap();
    let row = |t: usize, r: usize, n: usize| &tiles[t][r * 18..][..n * 6];
    let want = [
        row(0, 0, 3),
        row(1, 0, 2),
        row(0, 1, 3),
        row(1, 1, 2),
        row(2, 0, 3),
        row(3, 0, 2),
    ];
    expect_that!((mcus, luma), eq(&(want.concat(), 4)));
    layout.tile_w = 8;
    expect_that!(ycc_tiles(&tiff, &layout, 10, 6), err(anything()));
    (layout.tile_w, layout.tile_h) = (6, 2);
    expect_that!(ycc_tiles(&tiff, &layout, 10, 6), err(anything()));
    // Three components of MCUs of the stated size, but no shared chroma.
    (layout.tile_w, layout.tile_h) = (8, 4);
    let refused = ycc_tiles(&tiff, &layout, 10, 6).unwrap_err().to_string();
    expect_that!(refused, contains_substring("not subsampled"));
}

/// A small raw of a CR2 holds full colour, its whole frame does not.
#[gtest]
fn a_cr2_of_shared_chroma_is_linear() {
    use crate::codecs::jpeg::{Luma, tests::encode_sampled};
    let small = encode_sampled(&[1000; 24], 2, 2, 15, Luma::Canon);
    for (file, linear) in [(cr2_file(), false), (cr2_of(1, &small), true)] {
        let tiff = Tiff::new(&file).unwrap();
        let ifds = crate::camera::chain(&tiff).unwrap();
        expect_that!(is_linear(&tiff, &ifds), eq(linear));
    }
}

/// An ARW2's size is short of its strip by eight rows, unless the strip is what its size needs.
#[gtest]
fn a_refused_arws_rows_go_by_its_strip() {
    for (len, h) in [
        (256, 8),
        (384, 8),
        (287, 8),
        (288, 16),
        (255, 16),
        (300, 16),
    ] {
        let file = camera_file("SONY", 32767, (32, 8, 12), &vec![0x55; len], no_tail);
        let error = decode_within(&file, 32 * 8).unwrap_err();
        let said = format!("SONY RAW has unsupported size 32x{h}");
        expect_that!(error, eq(&Error::TooLarge(said)), "{len}");
    }
}

/// Only an Olympus keeps its rows in two fields for its byte order mark.
#[gtest]
fn a_mark_alone_does_not_say_two_fields() {
    let samples: Vec<u16> = (0..16).map(|i| 100 + i).collect();
    let strip = samples
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect::<Vec<_>>();
    let mut file = camera_file("Ricoh", UNCOMPRESSED, (4, 4, 16), &strip, no_tail);
    file[2..4].copy_from_slice(b"RS");
    let raw = decode_within(&file, 1 << 20).unwrap();
    expect_that!(raw.data, eq(&samples));
}

/// The levels of an H4D count from what its samples are lifted by.
#[gtest]
fn lifted_samples_lift_their_levels() {
    let strip = hasselblad::tests::own_table_strip(8, 4);
    let file = camera_file("Hasselblad", LOSSLESS_JPEG, (8, 4, 16), &strip, |_| {
        let levels = vec![(BLACK_LEVEL, 3, 1, 10), (WHITE_LEVEL, 3, 1, 4000)];
        (levels, vec![])
    });
    let raw = decode_within(&file, 1 << 20).unwrap();
    expect_that!(raw.black.levels, each(eq(&266.0)));
    expect_that!(raw.white, eq([4256.0; 3]));
}

/// A small raw's black is given at 14 bits.
#[gtest]
fn a_sony_small_raws_black_is_at_its_samples_depth() {
    use crate::codecs::jpeg::{Luma, tests::encode_sampled};
    let strip = encode_sampled(&[3000; 24], 2, 4, 15, Luma::Sony);
    let mut file = camera_file("SONY", LOSSLESS_JPEG, (4, 4, 15), &strip[..], |_| {
        (vec![(BLACK_LEVEL, 3, 1, 512)], vec![])
    });
    let photometric = |v| directory(&[(PHOTOMETRIC, 3, 1, v)])[2..14].to_vec();
    let entry = photometric(CFA);
    let at = file.windows(12).position(|w| w == entry).unwrap();
    file[at..at + 12].copy_from_slice(&photometric(YCBCR));
    let raw = decode_within(&file, 1 << 20).unwrap();
    expect_that!(raw.black.levels, eq(&[1024.0; 3]));
}

/// A CR2's slices are read straight into the image, but for narrow ones.
#[gtest]
fn wide_slices_are_read_in_place() {
    let samples: Vec<u16> = (0..2400).map(|i| 1000 + i % 64).collect();
    let stream = crate::codecs::jpeg::tests::encode(&samples, 100, 2, 12, 1);
    for (widths, read) in [([64, 136], true), ([63, 137], false)] {
        let data = cr2::in_slices(&stream, &widths, 200, 2400);
        expect_that!(data.is_some(), eq(read));
    }
}

#[gtest]
fn a_companded_tiff_of_no_width_is_refused() {
    let mut file = b"II*\0\x08\0\0\0".to_vec();
    file.extend(directory(&[
        (IMAGE_LENGTH, 4, 1, 4),
        (BITS_PER_SAMPLE, 3, 1, 8),
        (PHOTOMETRIC, 3, 1, 1),
    ]));
    let tiff = Tiff::new(&file).unwrap();
    let ifds = [tiff.ifd(8).unwrap()];
    let error = kodak::companded(&tiff, &ifds, 1 << 20).err().unwrap();
    expect_that!(error.to_string(), ends_with("size 0x4"));
}

/// Dark columns a little apart are one run of them, and two rows do not hold every colour.
#[gtest]
fn masked_columns_may_differ_a_little() {
    let (w, h) = (20usize, 40usize);
    let mut data = vec![1000u16; w * h];
    for (i, v) in data.iter_mut().enumerate().filter(|(i, _)| i % w < 8) {
        *v = 100 + 10 * (i % 2) as u16;
    }
    let black = |h| masked_black(&data, w, (8, 0, 12, h));
    expect_that!(black(40), some(eq([100.0, 110.0, 100.0, 110.0])));
    expect_that!(black(1), none());
}

/// Noise is more than a quarter as rough as it is bright, and seven tenths as distant samples
/// differ; and no rows are looked at that are not there.
#[gtest]
fn noise_is_rough_both_ways() {
    let of = |level: u16, near: u16, far: u16| {
        let v = [level, 0, level + near, 0, 0, 0, level, 0, level + far];
        let noise = looks_like_noise(&v, 3, 3);
        expect_that!(looks_like_noise(&v, 3, 30), eq(noise));
        noise
    };
    expect_that!(of(125, 63, 0), eq(false));
    expect_that!(of(63, 32, 0), eq(true));
    expect_that!(of(1, 89, 63), eq(false));
    expect_that!(of(1, 40, 28), eq(true));
}

/// Bands take their own tiles, in order, whatever each decodes to.
#[gtest]
fn bands_take_their_tiles() {
    let mut out = [0; 18];
    let decode = |t: usize| Ok(vec![t as u16; 2]);
    ycc::in_bands(&mut out, 6, 3, decode, |band, t, samples| {
        band[t % 3 * 2..][..2].copy_from_slice(&[t as u16, samples[0]]);
    })
    .unwrap();
    let want: Vec<u16> = (0..18).map(|i| i / 2).collect();
    expect_that!(out[..], eq(&want));
}

/// An older Olympus's file, of its own magic number, holds the even rows and then the odd.
#[gtest]
fn an_iirs_file_is_of_two_fields() {
    let mut strip = vec![0; 2048 + 12];
    strip[..12].fill(0x11);
    strip[2048..].fill(0x22);
    let mut file = camera_file("OLYMPUS", 1, (8, 2, 12), &strip, no_tail);
    file[2..4].copy_from_slice(b"RS");
    let raw = decode_within(&file, 1 << 10).unwrap();
    expect_that!(raw.data, eq(&[[0x111; 8], [0x222; 8]].concat()));
}
