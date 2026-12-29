//! Each maker's settings, from notes built here in the maker's own layout.

use super::super::read;
use super::super::tests::{camera_with, directory, text};
use super::*;
use crate::camera::{MAKE, MODEL};
use crate::dng::tests::Field as Entry;
use googletest::prelude::*;

const SOFTWARE: u16 = 0x0131;

/// Where a note's offsets count from.
enum From {
    File,
    Note,
}

/// What a camera of `make`, `model` and `software` says, its note `head` and then `note`, and
/// `exif` beside it.
fn said_with(
    [make, model, software]: [&str; 3],
    exif: Vec<Entry>,
    (head, from): (&[u8], From),
    note: &[Entry],
) -> CameraNotes {
    let main = vec![
        text(MAKE, make),
        text(MODEL, model),
        text(SOFTWARE, software),
    ];
    let file = camera_with(main, exif, |at| {
        let base = match from {
            From::File => at,
            From::Note => 0,
        };
        [head, &directory(base + head.len(), note)].concat()
    });
    read(&file).unwrap().camera
}

fn short(tag: u16, v: u32) -> Entry {
    Entry(tag, 3, vec![v])
}

fn bytes(tag: u16, data: &[u8]) -> Entry {
    Entry(tag, 7, data.iter().map(|&b| b.into()).collect())
}

/// Each number of `tag` gives the mode beside it, and any other none.
fn modes(said: impl Fn(u32) -> CameraNotes, known: &[(&[u32], FocusMode)]) {
    for (numbers, mode) in known {
        for &n in *numbers {
            expect_that!(said(n).focus.mode, some(eq(*mode)), "{n}");
        }
    }
    expect_that!(said(99).focus.mode, none());
}

fn area(x: f64, y: f64, width: f64, height: f64, in_focus: Option<bool>) -> FocusArea {
    FocusArea {
        x,
        y,
        width,
        height,
        in_focus,
    }
}

fn style_of(note: CameraNotes) -> Option<String> {
    note.style?.name
}

use FocusMode::*;

fn canon(model: &str, note: &[Entry]) -> CameraNotes {
    said_with(["Canon", model, ""], vec![], (b"", From::File), note)
}

#[gtest]
fn canon_focus_and_styles() {
    let mode = |v| {
        let mut settings = vec![0; 30];
        (settings[7], settings[22]) = (v, 0xFFFF);
        canon("Canon EOS 5D", &[Entry(0x01, 3, settings)])
    };
    let known: [(&[u32], _); 4] = [
        (&[0, 4, 256], Single),
        (&[1, 5, 257, 519], Continuous),
        (&[2, 258], Automatic),
        (&[3, 6], Manual),
    ];
    modes(mode, &known);
    expect_that!(mode(0).lens_id, none());
    // What is not known, or not said.
    let style = |v| {
        canon(
            "Canon EOS 5D",
            &[Entry(0xA0, 3, [vec![1; 10], vec![v]].concat())],
        )
        .style
    };
    for none_of in [0, 0xFF, 0xFFFF] {
        expect_that!(style(none_of), none());
    }
    let odd = style(0x77).unwrap();
    expect_that!((odd.name, odd.number), eq(&(None, Some(0x77))));
}

#[gtest]
fn the_first_canons_count_where_others_number_the_file() {
    let count =
        |model, numbers: [u32; 3]| canon(model, &[Entry(0x93, 3, numbers.to_vec())]).shutter_count;
    for model in ["Canon EOS-1D", "Canon EOS-1Ds Mark II"] {
        expect_that!(count(model, [28, 1, 4464]), some(eq(70_000)), "{model}");
    }
    expect_that!(count("Canon EOS 5D", [28, 1, 4464]), none());
    for none_of in [[28, 0, 0], [28, 0, 0xFFFF], [28, 0xFFFF, 0xFFFF]] {
        expect_that!(count("Canon EOS-1D", none_of), none());
    }
}

/// The older list has one size for all its areas, and PowerShots count down.
#[gtest]
fn canon_areas_of_both_kinds() {
    let n = 18;
    let ramp = |by: u32| (0..n).map(move |i| i * by);
    let old: Vec<u32> = [n, n, 0, 0, 1000, 500, 100, 50]
        .into_iter()
        .chain(ramp(10))
        .chain(ramp(5))
        .chain([1 << 3, 1 << 1])
        .collect();
    let areas =
        |model, list: &[u32], tag| canon(model, &[Entry(tag, 3, list.to_vec())]).focus.areas;
    let lit = Some(true);
    expect_that!(
        areas("Canon EOS 5D", &old, 0x12),
        elements_are![
            eq(&area(0.53, 0.47, 0.1, 0.1, lit)),
            eq(&area(0.67, 0.5 - 85.0 / 500.0, 0.1, 0.1, lit))
        ]
    );
    let shot = areas("Canon PowerShot G9", &old, 0x12);
    expect_that!(shot[0], eq(&area(0.53, 0.53, 0.1, 0.1, lit)));
    // Only the areas that count, and those left of and above the middle.
    let new = |valid: u32, bits| {
        let list = [
            &[0, 2, 2, valid, 1000, 500, 1000, 500][..],
            &[200, 100, 50, 25],
        ];
        let list = [&list.concat()[..], &[65436, 100, 65486, 50, bits]].concat();
        areas("Canon EOS R", &list, 0x3C)
    };
    expect_that!(
        new(2, 0b11),
        elements_are![
            eq(&area(0.4, 0.6, 0.2, 0.1, lit)),
            eq(&area(0.6, 0.4, 0.1, 0.05, lit))
        ]
    );
    expect_that!(new(1, 0b11), len(eq(1)));
    expect_that!(new(2, 0), is_empty());
    let sizes = |w, h| {
        areas(
            "Canon EOS R",
            &[0, 2, 1, 1, 1000, 500, w, h, 9, 9, 9, 9, 1],
            0x26,
        )
    };
    expect_that!(sizes(1000, 500), len(eq(1)));
    expect_that!(sizes(0, 500), is_empty());
    expect_that!(sizes(1000, 0), is_empty());
}

fn nikon(model: &str, note: &[Entry]) -> CameraNotes {
    said_with(
        ["NIKON CORPORATION", model, ""],
        vec![],
        (b"", From::File),
        note,
    )
}

#[gtest]
fn nikon_settings_are_read() {
    let mode = |t: &str| nikon("NIKON D90", &[text(0x07, t)]).focus.mode;
    let known = [
        ("AF-S  ", Single),
        ("AF-C", Continuous),
        ("AF-F", Continuous),
        ("AF-A", Automatic),
        ("Manual", Manual),
        ("MF", Manual),
    ];
    for (t, want) in known {
        expect_that!(mode(t), some(eq(want)));
    }
    expect_that!(mode("?"), none());
    let control = |head: &[u8], tag| {
        let name = [head, b"VIVID\0", &[0; 20]].concat();
        style_of(nikon("NIKON D90", &[bytes(tag, &name)]))
    };
    expect_that!(control(b"0100", 0x23), some(eq("VIVID")));
    expect_that!(control(b"0310xxxx", 0xBD), some(eq("VIVID")));
    let note = nikon(
        "NIKON D90",
        &[
            short(0x22, 9),
            Entry(0x37, 4, vec![12]),
            Entry(0xA7, 4, vec![34]),
            bytes(0x88, &[0, 6, 0, 0]),
        ],
    );
    expect_that!(
        note.tone,
        elements_are![eq(&ToneSetting::ActiveDLighting(Level::Step(2)))]
    );
    expect_that!(
        (note.mechanical_count, note.shutter_count, note.focus.point),
        eq((Some(12), Some(34), Some(6)))
    );
    let unknown = nikon("NIKON D90", &[Entry(0x37, 4, vec![u32::MAX])]);
    expect_that!(unknown.mechanical_count, none());
}

/// The bytes a camera would write, by Dave Coffin's description of how it hides them, worked
/// out apart from this crate.
#[gtest]
fn nikon_lenses_are_read_where_they_are_hidden() {
    let lens = |model, serial: &str, data: &[u8]| {
        let count = Entry(0xA7, 4, vec![if serial == "3000123" { 70000 } else { 5 }]);
        let kind = Entry(0x83, 1, vec![14]);
        nikon(model, &[text(0x1D, serial), bytes(0x98, data), count, kind]).lens_id
    };
    let f = |first: u32| {
        some(eq(LensId {
            system: LensSystem::NikonF,
            numbers: (first..first + 7).chain([14]).collect(),
        }))
    };
    let plain = |version: &[u8]| [version, &(5..40).collect::<Vec<u8>>()].concat();
    expect_that!(lens("NIKON D70", "1", &plain(b"0100")), f(7));
    expect_that!(lens("NIKON D70", "1", &plain(b"0101")), f(12));
    expect_that!(lens("NIKON D70", "1", &plain(b"0700")), none());
    // Without a chip.
    expect_that!(
        lens("NIKON D70", "1", &[&b"0100"[..], &[0; 20]].concat()),
        none()
    );
    // By its serial number and its count of photos; the D50 and the D200 by numbers of their own.
    let hidden = |version: &[u8], data: &[u8]| [version, data].concat();
    let d3 = [
        110, 230, 237, 129, 180, 140, 239, 219, 82, 114, 33, 101, 64, 208, 219, 119, 134, 78, 165,
        185, 60, 36, 247, 51, 26,
    ];
    expect_that!(lens("NIKON D3", "3000123", &hidden(b"0204", &d3)), f(13));
    expect_that!(lens("NIKON D3", "3000123", &hidden(b"0203", &d3)), f(12));
    let d200 = [
        186, 186, 209, 5, 104, 216, 107, 7, 222, 182, 181, 201, 4, 124, 247, 99, 50, 226, 201, 253,
        16, 80, 179, 63, 166,
    ];
    expect_that!(lens("NIKON D200", "NO= 1", &hidden(b"0201", &d200)), f(12));
    let d50 = [
        122, 8, 139, 241, 92, 170, 209, 15, 22, 44, 23, 237, 192, 134, 85, 243, 98, 224, 115, 217,
        20, 82, 105, 151, 142,
    ];
    expect_that!(lens("NIKON D50", "NO= 1", &hidden(b"0202", &d50)), f(12));
    // A Z: its lens's own number, or without one an older lens's on the adapter.
    let z = [
        107, 224, 234, 137, 189, 134, 228, 215, 95, 123, 38, 124, 91, 201, 196, 110, 147, 88, 178,
        161, 37, 62, 236, 47, 7, 116, 118, 13, 57, 250, 80, 59, 187, 208, 122, 185, 141, 246, 244,
        135, 175, 108, 190, 165, 42, 50,
    ];
    let own = lens("NIKON Z 6", "3000123", &hidden(b"0800", &z)).unwrap();
    expect_that!(
        (own.system, own.numbers),
        eq(&(LensSystem::NikonZ, vec![11]))
    );
    let adapted = [
        107, 224, 234, 137, 189, 134, 228, 215, 95, 123, 38, 124, 91, 201, 196, 110, 147, 88, 178,
        161, 37, 62, 236, 47, 7, 116, 118, 13, 57, 250, 80, 59, 187, 208, 122, 185, 141, 246, 244,
        135, 175, 108, 190, 165, 33, 50,
    ];
    expect_that!(
        lens("NIKON Z 6", "3000123", &hidden(b"0801", &adapted)),
        f(7)
    );
}

fn nikon_focus(info: &[u8]) -> Focus {
    nikon("NIKON D850", &[bytes(0xB7, info)]).focus
}

#[gtest]
fn nikon_areas_are_where_each_version_has_them() {
    // Version, whether by contrast, the area's place, the point's and that of its sharpness.
    let layouts: [(&[u8; 4], usize, usize, Option<usize>); 4] = [
        (b"0100", 16, 7, Some(28)),
        (b"0101", 70, 68, Some(82)),
        (b"0300", 42, 56, None),
        (b"0400", 62, 90, Some(74)),
    ];
    for (version, place, primary, sharp) in layouts {
        let mut info = vec![0; 90];
        info[..4].copy_from_slice(version);
        info[4] = 1;
        // Filled in, for the two newest.
        info[7] = 1;
        let words = [6000u16, 4000, 1500, 3000, 600, 200].map(u16::to_le_bytes);
        info[place..place + 12].copy_from_slice(&words.concat());
        if let Some(sharp) = sharp {
            info[sharp] = 1;
        }
        if primary < 90 {
            info[primary] = 23;
        }
        let focus = nikon_focus(&info);
        let lit = sharp.map(|_| true);
        expect_that!(
            focus.areas,
            elements_are![eq(&area(0.25, 0.75, 0.1, 0.05, lit))],
            "{version:?}"
        );
        expect_that!(focus.point, eq((primary < 90).then_some(23)));
        // Nowhere, or in a picture of no size.
        for blank in [place..place + 2, place + 2..place + 4, place + 4..place + 8] {
            let mut info = info.clone();
            info[blank].fill(0);
            expect_that!(nikon_focus(&info).areas, is_empty());
        }
        // At the very left is a place.
        info[place + 4..place + 6].fill(0);
        expect_that!(nikon_focus(&info).areas, len(eq(1)));
        let newest = version[1] > b'1';
        info[4] = 0;
        expect_that!(nikon_focus(&info).areas.len(), eq(usize::from(newest)));
        info[7] = 0;
        expect_that!(nikon_focus(&info).areas, is_empty());
    }
    // By phase alone: a point and no place.
    let mut info = vec![0; 30];
    info[..8].copy_from_slice(b"0200\0\0\0\x05");
    let focus = nikon_focus(&info);
    expect_that!((focus.point, focus.areas.len()), eq((Some(5), 0)));
}

/// What the camera writes for `data`: each byte's cube, modulo 249.
fn sony_hidden(data: &[u8]) -> Vec<u8> {
    let cube = |&b: &u8| match b {
        249.. => b,
        _ => (u32::from(b).pow(3) % 249) as u8,
    };
    data.iter().map(cube).collect()
}

fn sony(model: &str, note: &[Entry]) -> CameraNotes {
    let head = (&b"SONY DSC \0\0\0"[..], From::File);
    said_with(["SONY", model, "ILCE-7M3 v3.10"], vec![], head, note)
}

#[gtest]
fn sony_settings_are_read() {
    let mode = |tag| move |v| sony("ILCE-7M3", &[short(tag, v)]);
    let known: [(&[u32], _); 5] = [
        (&[0], Manual),
        (&[2], Single),
        (&[3, 7], Continuous),
        (&[4], Automatic),
        (&[6], Direct),
    ];
    modes(mode(0x201B), &known);
    modes(mode(0xB04E), &known);
    // Older cameras leave a 0.
    let old = |v| {
        sony("DSLR-A100", &[short(0xB04E, v), bytes(0x0114, &[0; 8])])
            .focus
            .mode
    };
    expect_that!((old(0), old(2)), eq((None, Some(Single))));

    let level = |v| sony("ILCE-7M3", &[Entry(0xB025, 4, vec![v])]).tone;
    let levels = [
        (0, Level::Off),
        (1, Level::Standard),
        (2, Level::Auto),
        (3, Level::Auto),
        (8, Level::Step(1)),
        (12, Level::Step(5)),
        (16, Level::Step(1)),
        (23, Level::Step(8)),
        (40, Level::Other(40)),
    ];
    for (v, want) in levels {
        expect_that!(
            level(v),
            elements_are![eq(&ToneSetting::DynamicRangeOptimizer(want))]
        );
    }
    expect_that!(level(u32::MAX), is_empty());
    let style = |t| style_of(sony("ILCE-7M3", &[text(0xB020, t)]));
    expect_that!(style("Vivid"), some(eq("Vivid")));
    expect_that!((style("None"), style("Off")), eq(&(None, None)));
    expect_that!(
        sony("ILCE-7M3", &[short(0x201B, 2)]).firmware,
        some(eq("3.10"))
    );
}

#[gtest]
fn sony_areas_are_placed() {
    let focus = |place: [u32; 4], frame: [u16; 3]| {
        let frame = frame.map(u16::to_le_bytes).concat();
        let note = [Entry(0x2027, 3, place.into()), bytes(0x2037, &frame)];
        sony("ILCE-7M3", &note).focus.areas
    };
    let sized = focus([6000, 4000, 1500, 3000], [600, 200, 1]);
    expect_that!(sized, elements_are![eq(&area(0.25, 0.75, 0.1, 0.05, None))]);
    let bare = focus([6000, 4000, 1500, 3000], [600, 200, 0]);
    expect_that!(bare, elements_are![eq(&area(0.25, 0.75, 0.0, 0.0, None))]);
    expect_that!(focus([6000, 4000, 0, 0], [1; 3]), is_empty());
    expect_that!(focus([6000, 4000, 0, 2000], [1; 3]), len(eq(1)));
    expect_that!(focus([0, 4000, 1, 1], [1; 3]), is_empty());
    expect_that!(focus([6000, 0, 1, 1], [1; 3]), is_empty());
}

#[gtest]
fn sony_lenses_and_counts_are_read_where_they_are_hidden() {
    let e = |mount: u8, id: u16| {
        let data = [&[0; 8][..], &[mount], &id.to_le_bytes(), &[0; 4]].concat();
        let note = [bytes(0x940C, &sony_hidden(&data)), short(0xB027, 128)];
        sony("ILCE-7M3", &note).lens_id
    };
    let of = |system, n| {
        some(eq(LensId {
            system,
            numbers: vec![n],
        }))
    };
    expect_that!(e(4, 32789), of(LensSystem::SonyE, 32789));
    // Not known, or not an E-mount lens: what the plain tag says.
    expect_that!(e(4, 0), of(LensSystem::SonyA, 128));
    expect_that!(e(4, 0xFFFF), of(LensSystem::SonyA, 128));
    expect_that!(e(1, 32789), of(LensSystem::SonyA, 128));

    let mut data = vec![0; 0x120];
    data[0x105] = 2;
    data[0x107..0x109].copy_from_slice(&32784u16.to_le_bytes());
    // The three places the count can be.
    for (at, count) in [(0x32, 70_001u32), (0x3A, 80_002), (0x0A, 90_003)] {
        data[at..at + 4].copy_from_slice(&count.to_le_bytes());
    }
    let note = [bytes(0x9050, &sony_hidden(&data))];
    let first = sony("ILCE-7R", &note);
    expect_that!(first.lens_id, of(LensSystem::SonyE, 32784));
    expect_that!(first.shutter_count, some(eq(70_001)));
    expect_that!(sony("ILCE-7M3", &note).shutter_count, some(eq(80_002)));
    expect_that!(sony("ILCE-6700", &note).shutter_count, some(eq(90_003)));
    expect_that!(sony("ILCE-UNSEEN", &note).shutter_count, none());
    // The count may be the last there is.
    let ends = |n: usize| sony("ILCE-7R", &[bytes(0x9050, &sony_hidden(&data[..n]))]);
    expect_that!(ends(0x36).shutter_count, some(eq(70_001)));
    expect_that!(ends(0x35).shutter_count, none());
}

/// DSLRs count at one place, those after them in a part of what they were set to.
#[gtest]
fn older_sonys_count_in_their_settings() {
    let count = |model, settings: &[u8]| sony(model, &[bytes(0x20, settings)]).shutter_count;
    let at = |len: usize, places: &[(usize, u32)]| {
        let mut settings = vec![0; len];
        for (at, n) in places {
            settings[*at..at + 4].copy_from_slice(&n.to_le_bytes());
        }
        settings
    };
    let dslr = at(19154, &[(2118, 70_001)]);
    expect_that!(count("DSLR-A230", &dslr), some(eq(70_001)));
    expect_that!(count("DSLR-A200", &dslr), none());
    expect_that!(count("DSLR-A850", &at(19148, &[(2118, 7)])), some(eq(7)));
    expect_that!(count("DSLR-A850", &at(19148, &[])), none());
    let a900 = at(19148, &[(2118, 0x7300_8049)]);
    expect_that!(count("DSLR-A900", &a900), some(eq(32_841)));

    // Two parts: 1 at 12, and 0x0201 at 1000.
    let parts = [(0, 2), (4, 12 << 16 | 1), (8, 1000 << 16 | 0x0201)];
    let own = [&parts[..], &[(1293, 80_002), (1330, 90_003)]].concat();
    let own = at(20480, &own);
    expect_that!(count("NEX-3", &own), some(eq(80_002)));
    expect_that!(count("DSLR-A500", &own), some(eq(90_003)));
    expect_that!(count("NEX-3", &at(20480, &parts[..2])), none());
    expect_that!(count("NEX-3", &at(20479, &parts)), none());
    // Its part may be said to be past the end.
    let past = [(0, 1), (4, 0xFFFF << 16 | 0x0201)];
    expect_that!(count("NEX-3", &at(20480, &past)), none());
}

fn fuji(note: &[Entry]) -> CameraNotes {
    let size = vec![Entry(0xA002, 4, vec![6000]), Entry(0xA003, 4, vec![4000])];
    let head = (&b"FUJIFILM\x0C\0\0\0"[..], From::Note);
    let name = ["FUJIFILM", "X-T3", "Digital Camera X-T3 Ver4.10"];
    said_with(name, size, head, note)
}

#[gtest]
fn fujifilm_settings_are_read() {
    let mode = |manual, v| {
        fuji(&[short(0x1021, manual), Entry(0x102D, 4, vec![v])])
            .focus
            .mode
    };
    expect_that!(mode(0, 0x101), some(eq(Single)));
    expect_that!(mode(0, 0x102), some(eq(Continuous)));
    expect_that!(mode(0, 0x103), none());
    expect_that!(mode(1, 0x101), some(eq(Manual)));
    expect_that!(fuji(&[short(0x1438, 9)]).firmware, some(eq("4.10")));
    let grey = |v| style_of(fuji(&[short(0x1003, v)]));
    expect_that!(grey(0x501), some(eq("Acros + R Filter")));
    expect_that!(fuji(&[short(0x1003, 0x80)]).style, none());
    let at = |x, y, manual| {
        fuji(&[short(0x1021, manual), Entry(0x1023, 3, vec![x, y])])
            .focus
            .areas
    };
    expect_that!(
        at(1500, 3000, 0),
        elements_are![eq(&area(0.25, 0.75, 0.0, 0.0, None))]
    );
    expect_that!(at(0, 3000, 0), len(eq(1)));
    expect_that!(at(0, 0, 0), is_empty());
    expect_that!(at(1500, 3000, 1), is_empty());
    let priority = |by, strength: &[u32]| {
        let strength = strength.iter().map(|&v| short(0x1445, v));
        fuji(&strength.chain([short(0x1443, by)]).collect::<Vec<_>>()).tone
    };
    for (by, strength, want) in [
        (0, &[2][..], Level::Auto),
        (1, &[1], Level::Low),
        (1, &[2], Level::High),
        (1, &[], Level::On),
    ] {
        expect_that!(
            priority(by, strength),
            elements_are![eq(&ToneSetting::DynamicRangePriority(want))]
        );
    }
}

/// An OM System note of its two directories: the camera's and its settings.
fn olympus(own: &[Entry], settings: &[Entry]) -> CameraNotes {
    let head = b"OM SYSTEM\0\0\0II\x04\0";
    let main = vec![text(MAKE, "OM Digital Solutions"), text(MODEL, "OM-1")];
    let file = camera_with(main, vec![], |_| {
        let first = |at: [u32; 2]| {
            let fields = [Entry(0x2010, 4, vec![at[0]]), Entry(0x2020, 4, vec![at[1]])];
            directory(head.len(), &fields)
        };
        let at = head.len() + first([0; 2]).len();
        let own = directory(at, own);
        let next = at + own.len();
        let settings = directory(next, settings);
        [head, &first([at as u32, next as u32])[..], &own, &settings].concat()
    });
    read(&file).unwrap().camera
}

#[gtest]
fn olympus_settings_are_read() {
    let own = [
        Entry(0x0104, 4, vec![4353]),
        Entry(0x0201, 1, vec![0, 7, 0x24, 0x10, 0, 0]),
    ];
    let note = olympus(&own, &[Entry(0x0520, 3, vec![3, 0])]);
    expect_that!(note.firmware, some(eq("1.101")));
    expect_that!(
        note.lens_id,
        some(eq(LensId {
            system: LensSystem::FourThirds,
            numbers: vec![0, 0x24, 0x10]
        }))
    );
    expect_that!(style_of(note), some(eq("Muted")));
    let blank = olympus(
        &[Entry(0x0104, 4, vec![0]), Entry(0x0201, 1, vec![0; 6])],
        &[],
    );
    expect_that!((blank.firmware, blank.lens_id), eq(&(None, None)));

    let mode = |v: &[u32]| olympus(&own, &[Entry(0x0301, 3, v.to_vec())]).focus.mode;
    for (bits, want) in [
        (0x01, Single),
        (0x04, Continuous),
        (0x05, Continuous),
        (0x10, Manual),
        (0x11, Direct),
        (0x14, Direct),
    ] {
        expect_that!(mode(&[7, bits]), some(eq(want)), "{bits}");
    }
    expect_that!(mode(&[7, 0x40]), none());
    // Without the second, or with nothing in it, the first.
    for (first, want) in [(0, Single), (1, Continuous), (2, Continuous), (10, Manual)] {
        expect_that!(mode(&[first]), some(eq(want)));
        expect_that!(mode(&[first, 0]), some(eq(want)));
    }
    expect_that!((mode(&[7]), mode(&[])), eq((None, None)));
}

#[gtest]
fn olympus_areas_and_gradation_are_read() {
    let own = [Entry(0x0104, 4, vec![4353])];
    // From a fifth to two fifths across, three to four fifths down.
    let box_of = |v: [u8; 4]| u32::from_be_bytes(v);
    let list = Entry(
        0x0304,
        4,
        vec![
            box_of([51, 153, 102, 204]),
            box_of([51, 153, 51, 204]),
            box_of([51, 153, 102, 153]),
            0,
        ],
    );
    let areas = |more: &[Entry]| {
        olympus(&own, &[std::slice::from_ref(&list), more].concat())
            .focus
            .areas
    };
    let near = |got: Vec<FocusArea>, want: [f64; 4]| {
        assert_that!(got, len(eq(1)));
        let got = [got[0].x, got[0].y, got[0].width, got[0].height];
        for (g, w) in got.into_iter().zip(want) {
            expect_that!(g, near(w, 1e-9));
        }
    };
    near(areas(&[]), [0.3, 0.7, 0.2, 0.2]);
    let point = |x, y| Entry(0x0305, 5, vec![1, 1, x, 4, y, 4]);
    near(areas(&[point(1, 3)]), [0.25, 0.75, 0.2, 0.2]);
    near(areas(&[point(1, 5)]), [0.3, 0.7, 0.2, 0.2]);

    let minus = u32::MAX;
    let gradation = |v: &[u32]| olympus(&own, &[Entry(0x050F, 9, v.to_vec())]).tone;
    for (v, want) in [
        (&[minus, minus, 1, 0][..], Level::Low),
        (&[1, minus, 1, 0], Level::High),
        (&[0, minus, 1, 1], Level::Auto),
        (&[0, minus, 1, 0], Level::Off),
        (&[0, minus, 1], Level::Off),
    ] {
        expect_that!(
            gradation(v),
            elements_are![eq(&ToneSetting::Gradation(want))]
        );
    }
    expect_that!(gradation(&[0, 0, 0, 0]), is_empty());
}

fn panasonic(note: &[Entry]) -> CameraNotes {
    let head = (&b"Panasonic\0\0\0"[..], From::File);
    said_with(["Panasonic", "DC-S5", ""], vec![], head, note)
}

#[gtest]
fn panasonic_settings_are_read() {
    let firmware = |v: &[u8]| panasonic(&[bytes(0x02, v)]).firmware;
    expect_that!(firmware(b"0123"), some(eq("0123")));
    expect_that!(firmware(&[0, 1, 2, 0]), some(eq("1.2")));
    expect_that!(firmware(&[0, 1, 2, 3]), some(eq("1.2.3")));
    expect_that!((firmware(&[0; 4]), firmware(&[1, 2])), eq(&(None, None)));
    let style = |tag, v| style_of(panasonic(&[short(tag, v)]));
    expect_that!(style(0x89, 0), some(eq("Auto")));
    expect_that!(style(0x42, 10), some(eq("Nostalgic")));
    expect_that!(panasonic(&[short(0x42, 0)]).style, none());
    let known: [(&[u32], _); 4] = [
        (&[1, 4, 6], Single),
        (&[5, 7], Continuous),
        (&[8], Automatic),
        (&[2], Manual),
    ];
    modes(|v| panasonic(&[short(0x07, v)]), &known);
    expect_that!(
        panasonic(&[short(0x79, 2)]).tone,
        elements_are![eq(&ToneSetting::IntelligentDRange(Level::Standard))]
    );
}

#[gtest]
fn panasonic_areas_and_lenses_are_read() {
    let at = |tag, x, y| Entry(tag, 5, vec![x, 4, y, 4]);
    let areas = |note: &[Entry]| panasonic(note).focus.areas;
    expect_that!(
        areas(&[at(0x4D, 1, 3), at(0xDE, 2, 1)]),
        elements_are![eq(&area(0.25, 0.75, 0.5, 0.25, None))]
    );
    expect_that!(
        areas(&[at(0x4D, 1, 3)]),
        elements_are![eq(&area(0.25, 0.75, 0.0, 0.0, None))]
    );
    expect_that!(areas(&[at(0x4D, 1, 5)]), is_empty());
    expect_that!(areas(&[at(0x4D, 5, 1)]), is_empty());
    let lens = |make, tag, model| {
        let lens = panasonic(&[short(0xC4, make), short(tag, model)]).lens_id;
        lens.map(|l| l.numbers)
    };
    expect_that!(lens(2, 0xC5, 0x1024), some(eq(&vec![2, 0x24, 0x10])));
    expect_that!(lens(2, 0xE4, 0x1024), some(eq(&vec![2, 0x24, 0x10])));
    expect_that!(lens(0, 0xC5, 0x1024), some(eq(&vec![0, 0x24, 0x10])));
    expect_that!(lens(0, 0xC5, 0), none());
    expect_that!(lens(0xFFFF, 0xC5, 1), none());
    // In the raw directory.
    let exif = vec![short(0xC4, 2), short(0xC5, 0x1024)];
    let head = (&b"Panasonic\0\0\0"[..], From::File);
    let beside = said_with(["Panasonic", "DC-S5", ""], exif, head, &[short(0x07, 1)]);
    expect_that!(
        beside.lens_id.map(|l| l.numbers),
        some(eq(&vec![2, 0x24, 0x10]))
    );
}

fn pentax(note: &[Entry]) -> CameraNotes {
    let head = (&b"AOC\0II"[..], From::File);
    said_with(
        ["PENTAX", "PENTAX K-5", "PENTAX K-5 Ver 1.16"],
        vec![],
        head,
        note,
    )
}

#[gtest]
fn pentax_settings_are_read() {
    let known: [(&[u32], _); 4] = [
        (&[3, 0x8003], Manual),
        (&[16, 32, 272, 288], Single),
        (&[17, 33, 273], Continuous),
        (&[18, 274], Automatic),
    ];
    modes(|v| pentax(&[short(0x0D, v)]), &known);
    let point = |v| pentax(&[short(0x0E, v)]).focus.point;
    expect_that!(
        (point(0), point(1), point(65529), point(65530)),
        eq((None, Some(1), Some(65529), None))
    );
    // 0x00012345, hidden by 27 December 2026 at 12:34:56.
    let hidden = 0x0001_2345u32 ^ 0x07EA_0C1B ^ !0x0C22_3800;
    let note = pentax(&[
        short(0x4F, 256),
        bytes(0x3F, &[8, 30]),
        bytes(0x5D, &hidden.to_be_bytes()),
        bytes(0x06, &[7, 0xEA, 12, 27]),
        bytes(0x07, &[12, 34, 56]),
        bytes(0x69, &[1, 0, 0, 0]),
    ]);
    expect_that!(note.shutter_count, some(eq(0x12345)));
    expect_that!(note.firmware, some(eq("1.16")));
    expect_that!(
        note.lens_id.clone().map(|l| l.numbers),
        some(eq(&vec![8, 30]))
    );
    expect_that!(
        note.tone,
        elements_are![eq(&ToneSetting::HighlightCorrection(Level::On))]
    );
    expect_that!(style_of(note), some(eq("Standard")));
    expect_that!(pentax(&[bytes(0x3F, &[0, 0])]).lens_id, none());
}

#[gtest]
fn sigma_and_minolta_lenses_are_read() {
    let sigma = |lens: Entry| {
        let head = (&b"SIGMA\0\0\0\0\0"[..], From::File);
        let note = said_with(
            ["SIGMA", "SIGMA DP2", ""],
            vec![],
            head,
            &[lens, text(0x17, "1.02")],
        );
        expect_that!(note.firmware, some(eq("1.02")));
        note.lens_id.map(|l| l.numbers)
    };
    expect_that!(sigma(text(0x27, "8900")), some(eq(&vec![0x8900])));
    expect_that!(sigma(short(0x27, 0x145)), some(eq(&vec![0x145])));
    expect_that!(
        (sigma(short(0x27, 0)), sigma(text(0x27, "FFFF"))),
        eq(&(None, None))
    );
    let minolta = |v| {
        let name = ["KONICA MINOLTA", "DYNAX 7D", ""];
        let note = said_with(
            name,
            vec![],
            (b"", From::File),
            &[Entry(0x010C, 4, vec![v])],
        );
        note.lens_id.map(|l| l.numbers)
    };
    expect_that!(minolta(25), some(eq(&vec![25])));
    expect_that!((minolta(0xFFFF), minolta(u32::MAX)), eq(&(None, None)));
}

#[gtest]
fn a_lens_number_is_shown_as_its_maker_writes_it() {
    let shown = |system, numbers: &[u32]| {
        let numbers = numbers.to_vec();
        LensId { system, numbers }.to_string()
    };
    expect_that!(shown(LensSystem::NikonF, &[7, 0xA0, 14]), eq("07 A0 0E"));
    expect_that!(shown(LensSystem::Pentax, &[8, 30]), eq("8 30"));
}

/// By what cameras wrote, or else by the published list.
#[gtest]
fn a_lens_number_has_its_names() {
    let names = |system, numbers: &[u32]| {
        let numbers = numbers.to_vec();
        LensId { system, numbers }.names()
    };
    expect_that!(names(LensSystem::Canon, &[29]), eq(["EF50mm f/1.8 II"]));
    expect_that!(
        names(LensSystem::FourThirds, &[2, 38, 16]),
        eq(["Lumix G 25mm F1.7 Asph."])
    );
    expect_that!(names(LensSystem::Pentax, &[2, 38, 16]), is_empty());
    let mut known: Vec<_> = lenses::NAMES
        .iter()
        .chain(&lenses::LISTED)
        .map(|n| (format!("{:?}", n.0), n.1))
        .collect();
    known.sort();
    let all = known.len();
    known.dedup();
    expect_that!(known.len(), eq(all));
}

/// Sony's tables start with how many values follow; Fujifilm's with a scale, then the places.
#[gtest]
fn stored_corrections_are_read() {
    let table = |tag, v: &[i32]| Entry(tag, 9, v.iter().map(|&v| v as u32).collect());
    let floats = |tag, v: &[f32]| Entry(tag, 11, v.iter().map(|v| v.to_bits()).collect());
    let of = |compensated: u32, tables: Vec<Entry>| {
        // In the raw directory: the second here.
        let main = vec![text(MAKE, "SONY"), text(MODEL, "ILCE-7M3")];
        let head = b"SONY DSC \0\0\0";
        let mut file = camera_with(main, vec![], |at| {
            [
                &head[..],
                &directory(at + head.len(), &[short(0x2011, compensated)]),
            ]
            .concat()
        });
        let next = file.len() as u32;
        let entries = usize::from(u16::from_le_bytes([file[8], file[9]]));
        file.splice(10 + entries * 12..14 + entries * 12, next.to_le_bytes());
        file.extend(directory(file.len(), &tables));
        read(&file).unwrap().camera.correction
    };
    let sony = || {
        vec![
            table(0x7037, &[3, 0, -8192, 16384]),
            table(0x7035, &[4, 0, 2_097_152, 0, -1_048_576]),
            table(0x7032, &[3, 0, 8192, 0]),
        ]
    };
    let got = of(0, sony());
    expect_that!(
        got.distortion,
        eq(&vec![(0.25, 1.0), (0.75, 0.5), (1.25, 2.0)])
    );
    expect_that!(got.red, eq(&vec![(0.5, 1.0), (1.5, 2.0)]));
    expect_that!(got.blue, eq(&vec![(0.5, 1.0), (1.5, 0.5)]));
    expect_that!(
        got.vignetting,
        eq(&vec![(0.25, 1.0), (0.75, 0.5), (1.25, 1.0)])
    );
    expect_that!(got.is_empty(), eq(false));
    expect_that!(of(1, sony()).vignetting, is_empty());
    let nothing = of(
        0,
        vec![table(0x7037, &[3, 0, 0, 0]), table(0x7035, &[2, 1, 1])],
    );
    expect_that!(nothing.is_empty(), eq(true));

    let got = of(
        0,
        vec![
            floats(0xF00B, &[1.0, 0.0, 0.5, 1.0, 0.0, 50.0, -25.0]),
            floats(0xF00F, &[1.0, 0.0, 1.0, 0.5, 0.25, -0.5, -0.25]),
            floats(0xF010, &[1.0, 0.0, 1.0, 100.0, 50.0]),
        ],
    );
    expect_that!(
        got.distortion,
        eq(&vec![(0.0, 1.0), (0.5, 1.5), (1.0, 0.75)])
    );
    expect_that!(got.red, eq(&vec![(0.0, 1.5), (1.0, 1.25)]));
    expect_that!(got.blue, eq(&vec![(0.0, 0.5), (1.0, 0.75)]));
    expect_that!(got.vignetting, eq(&vec![(0.0, 1.0), (1.0, 0.5)]));
    // Places that do not rise, or one alone.
    for places in [&[1.0, 0.5, 0.5, 1.0, 1.0][..], &[1.0, 0.5, 9.0]] {
        expect_that!(of(0, vec![floats(0xF00B, places)]).is_empty(), eq(true));
    }
}

/// A table's values at its middle, halfway and at its corner.
fn thirds(table: &[(f64, f64)]) -> [f64; 3] {
    [0, 32, 64].map(|i| table[i].1)
}

/// The lens data of real files, which the fuzzer starts from too.
const OLYMPUS_LENS: ([f32; 4], [f32; 6]) = (
    [-0.0828, 0.0093, -0.001, 1.0225],
    [6e-4, -5e-4, 2e-4, -2e-4, 1e-3, -6e-4],
);
const PANASONIC_LENS: [i32; 4] = [6406, 4817, -4749, 0];
const NIKON_LENS: [i32; 4] = [16945, -9825, 41438, 64914];

pub(in crate::metadata) fn fuzz_seeds() -> Vec<(&'static str, Vec<u8>)> {
    let (bent, sides) = OLYMPUS_LENS;
    let nikon = nikon_lens(b"0100", NIKON_LENS, &NIKON_WHOLE);
    vec![
        ("lens.orf", olympus_lens(&bent, &sides)),
        ("lens.rw2", panasonic_lens(1, [3648, 5472], PANASONIC_LENS)),
        ("lens.nef", nikon),
    ]
}

fn olympus_lens(bent: &[f32], sides: &[f32]) -> Vec<u8> {
    let floats = |tag, v: &[f32]| Entry(tag, 11, v.iter().map(|v| v.to_bits()).collect());
    let head = b"OM SYSTEM\0\0\0II\x04\0";
    let main = vec![text(MAKE, "OLYMPUS"), text(MODEL, "E-P7")];
    camera_with(main, vec![], |_| {
        let first = |at| directory(head.len(), &[Entry(0x2040, 4, vec![at])]);
        let at = head.len() + first(0).len();
        let own = [floats(0x150A, bent), floats(0x150C, sides)];
        [head, &first(at as u32)[..], &directory(at, &own)].concat()
    })
}

fn panasonic_lens(on: i32, [high, wide]: [u32; 2], [a, b, c, scale]: [i32; 4]) -> Vec<u8> {
    let v = [0, 0, 0, 0, b, scale, 0, on, a, 0, 0, c, 3288, 0, 0, 0];
    let data = v.iter().flat_map(|&v: &i32| (v as i16).to_le_bytes());
    let main = vec![
        text(MAKE, "Panasonic"),
        short(4, 8),
        short(5, 16),
        short(6, 8 + high),
        short(7, 16 + wide),
        Entry(0x0119, 7, data.map(u32::from).collect()),
    ];
    camera_with(main, vec![], |_| Vec::new())
}

/// A crop's kind, the sensor's size and the part of it used, and where that starts.
const NIKON_WHOLE: [u32; 7] = [11, 8288, 5520, 8288, 5520, 0, 0];

fn nikon_lens(version: &[u8], numbers: [i32; 4], crop: &[u32]) -> Vec<u8> {
    let mut block = [version, &[0; 12], &[4, 0, 0, 0]].concat();
    block.resize(84, 0);
    for (at, v) in [20, 28, 36, 64].into_iter().zip(numbers) {
        block[at..at + 4].copy_from_slice(&v.to_le_bytes());
        block[at + 4..at + 8].copy_from_slice(&0x10_0000i32.to_le_bytes());
    }
    let block = Entry(5, 7, block.into_iter().map(u32::from).collect());
    let head = b"Nikon\0\x01\x01\0\0II*\0\x08\0\0\0";
    let info = [&head[..], &directory(8, &[block])].concat();
    let main = vec![text(MAKE, "NIKON CORPORATION"), text(MODEL, "NIKON Z 7")];
    let crop = Entry(0x1B, 3, crop.to_vec());
    let mut file = camera_with(main, vec![], |at| {
        directory(at, std::slice::from_ref(&crop))
    });
    let next = file.len() as u32;
    let entries = usize::from(u16::from_le_bytes([file[8], file[9]]));
    file.splice(10 + entries * 12..14 + entries * 12, next.to_le_bytes());
    let info = Entry(0xC7D5, 7, info.into_iter().map(u32::from).collect());
    file.extend(directory(file.len(), &[info]));
    file
}

/// What comes of the numbers was measured in those files' JPEGs.
#[gtest]
fn olympus_corrections_are_read() {
    let of = |bent: &[f32], sides: &[f32]| {
        let file = olympus_lens(bent, sides);
        read(&file).unwrap().camera.correction
    };
    let nothing = [0.0; 6];
    let got = of(&OLYMPUS_LENS.0, &OLYMPUS_LENS.1);
    expect_that!(
        thirds(&got.distortion),
        elements_are![near(1.0225, 1e-5), near(1.00191, 1e-5), near(0.94632, 1e-5)]
    );
    expect_that!(
        thirds(&got.red),
        elements_are![near(1.0006, 1e-5), near(1.00049, 1e-5), near(1.0003, 1e-5)]
    );
    expect_that!(
        thirds(&got.blue),
        elements_are![near(0.9998, 1e-5), near(1.00001, 1e-5), near(1.0002, 1e-5)]
    );
    expect_that!(of(&[0.0, 0.0, 0.0, 1.0], &nothing).is_empty(), eq(true));
    expect_that!(of(&[0.1, 0.0, 0.0], &[0.1; 4]).is_empty(), eq(true));
}

/// Panasonic's radius is of its whole sensor, and its numbers go the other way about.
#[gtest]
fn panasonic_corrections_are_read() {
    let of = |on: i32, size: [u32; 2], numbers: [i32; 4]| {
        let file = panasonic_lens(on, size, numbers);
        read(&file).unwrap().camera.correction.distortion
    };
    let whole = [3648, 5472];
    let real = PANASONIC_LENS;
    // The file's JPEG had moved its detail by 0.953 at half way.
    let got = thirds(&of(1, whole, real));
    expect_that!(
        got,
        elements_are![near(1.0, 1e-5), near(0.95221, 1e-5), near(0.85783, 1e-5)]
    );
    // A square of it reaches less far out.
    let square = thirds(&of(1, [3648, 3648], real));
    expect_that!(square[2], gt(got[2] + 0.02));
    expect_that!(of(1, whole, [0, 0, 0, 328])[64].1, near(1.01001, 1e-5));
    for (on, size, numbers) in [
        (0, whole, real),
        (1, [0, 5472], real),
        (1, [3648, 0], real),
        (1, whole, [0; 4]),
    ] {
        expect_that!(of(on, size, numbers), is_empty());
    }
    // A radius of nothing.
    let mut file = panasonic_lens(1, whole, real);
    let radius = 3288u16.to_le_bytes();
    let at = file.windows(2).position(|w| w == radius).unwrap();
    file[at..at + 2].fill(0);
    let none = read(&file).unwrap().camera.correction.distortion;
    expect_that!(none, is_empty());
}

/// Nikon's are in a small TIFF of their own, and are of the whole sensor.
#[gtest]
fn nikon_corrections_are_read() {
    let of = |version: &[u8], numbers: [i32; 4], crop: &[u32]| {
        let file = nikon_lens(version, numbers, crop);
        read(&file).unwrap().camera.correction.distortion
    };
    let (real, whole) = (NIKON_LENS, &NIKON_WHOLE);
    let got = of(b"0100", real, whole);
    expect_that!(
        thirds(&got),
        elements_are![
            near(0.93809, 1e-5),
            near(0.94811, 1e-5),
            near(0.98154, 1e-5)
        ]
    );
    expect_that!(of(b"0100", real, &whole[..5]), eq(&got));
    for crop in [&whole[..4], &[], &[11, 8288, 5520, 5408, 3600, 0, 0]] {
        expect_that!(of(b"0100", real, crop), is_empty());
    }
    expect_that!(of(b"0200", real, whole), is_empty());
    expect_that!(of(b"0100", [0; 4], whole), is_empty());
}

/// A profile takes the tables' values between their places, and keeps the ends' past them.
#[gtest]
fn corrections_become_a_profile() {
    let bends = vec![(0.25, 1.0), (0.75, 2.0), (1.0, 2.5)];
    let of = |distortion: &[_], red: &[_], vignetting: &[_]| {
        let all = Correction {
            distortion: distortion.to_vec(),
            red: red.to_vec(),
            blue: Vec::new(),
            vignetting: vignetting.to_vec(),
        };
        all.profile("lens")
    };
    let steps = |t: &[f32]| [0, 16, 32, 48, 56, 64].map(|i| t[i]);
    let bent = of(&bends, &[], &[]).unwrap();
    let [red, green, blue] = bent.distortion.unwrap();
    expect_that!(steps(&green), eq([1.0, 1.0, 1.5, 2.0, 2.25, 2.5]));
    expect_that!((&red, &blue), eq((&green, &green)));
    expect_that!(bent.vignetting, none());
    let fringed = of(&[], &bends, &[]).unwrap().distortion.unwrap();
    expect_that!(steps(&fringed[0]), eq([1.0, 1.0, 1.5, 2.0, 2.25, 2.5]));
    expect_that!(steps(&fringed[1]), eq([1.0; 6]));
    let dark = of(&[], &[], &bends).unwrap();
    expect_that!(dark.distortion, none());
    expect_that!(
        steps(&dark.vignetting.unwrap()),
        eq([1.0, 1.0, 1.5, 2.0, 2.25, 2.5])
    );
    expect_true!(of(&[], &[], &[]).is_none());
}

/// A newer list too short to hold an area is passed over for the older one.
#[gtest]
fn canon_areas_come_from_the_list_that_holds_some() {
    let old = Entry(0x12, 3, vec![1, 1, 0, 0, 1000, 500, 100, 50, 0, 0, 1]);
    let short = Entry(0x26, 3, vec![0, 2, 1, 1, 1000, 500, 9, 9]);
    let areas = canon("Canon EOS 5D", &[old, short]).focus.areas;
    expect_that!(
        areas,
        elements_are![eq(&area(0.5, 0.5, 0.1, 0.1, Some(true)))]
    );
}

#[gtest]
fn a_picture_of_no_size_has_no_place_in_it() {
    let areas = |w, h| {
        let size = vec![Entry(0xA002, 4, vec![w]), Entry(0xA003, 4, vec![h])];
        let head = (&b"FUJIFILM\x0C\0\0\0"[..], From::Note);
        let note = [short(0x1021, 0), Entry(0x1023, 3, vec![15, 30])];
        said_with(["FUJIFILM", "X-T3", ""], size, head, &note)
            .focus
            .areas
            .len()
    };
    expect_that!((areas(60, 40), areas(0, 40), areas(60, 0)), eq((1, 0, 0)));
}
