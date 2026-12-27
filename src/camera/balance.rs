//! The white balance the camera chose, where its maker stores it. The preview shows it anyway,
//! but for a photo taken in black and white. Where each is comes from ExifTool's published tag
//! names, and was checked against the balance of the preview on 1,000 files: within 2% at the
//! median for every maker.

use super::{kodak, leaf, maker_note_ifd, nikon, olympus, pentax, samsung, sony};
use crate::tiff::tags::KDC_IFD;
use crate::tiff::{Ifd, Tiff};

/// Canon's ColorData, whose place for the balance its length tells.
pub(crate) const CANON_COLOR_DATA: u16 = 0x4001;
/// Canon's multiple exposure: its own length, then whether the photo is one.
pub(crate) const CANON_MULTI_EXPOSURE: u16 = 0x4021;
pub(crate) const NIKON_BALANCE: u16 = 0x000c;
pub(crate) const PANA_BALANCE: [u16; 3] = [0x24, 0x25, 0x26];
/// The Digilux 2's, which gives no green: 256.
pub(crate) const PANA_RED_BLUE: [u16; 2] = [0x11, 0x12];
pub(crate) const PENTAX_BALANCE: u16 = 0x201;
pub(crate) const SAMSUNG_BALANCE: u16 = 0xa021;
pub(crate) const SONY_BALANCE: u16 = 0x7313;
pub(crate) const SONY_BALANCE_GRBG: u16 = 0x7303;
pub(crate) const OLYMPUS_BALANCE: u16 = 0x100;
pub(crate) const OLYMPUS_RED_BLUE: [u16; 2] = [0x1017, 0x1018];
/// The white balance a Kodak KDC was set to: 1 fluorescent, 2 tungsten, 3 daylight, 6 shade,
/// each with its gains, or automatic.
pub(crate) const KDC_WHITE_BALANCE: u16 = 0xfa0d;
pub(crate) const KDC_BALANCE: u16 = 0xfa25;

/// The camera's neutral, green at one, under the gains of red, green and blue.
pub(crate) fn neutral(gains: [f64; 3]) -> Option<[f32; 3]> {
    let sound = gains.iter().all(|&g| g.is_finite() && g > 0.0);
    sound.then(|| gains.map(|g| (gains[1] / g) as f32))
}

/// The gains of a list by filter position, red, green, green and blue.
fn rggb(v: &[f64]) -> Option<[f64; 3]> {
    Some([*v.first()?, *v.get(1)?, *v.get(3)?])
}

/// The neutral a TIFF-based file states, from its directories (IFD0 first) and maker note.
/// shortcut: none for Canon's CRW and PowerShot CR2, Nikon's Coolpix and Epson, whose
/// black-and-white photos balance by their average; add one when it matters.
pub(crate) fn as_shot(tiff: &Tiff, ifds: &[Ifd]) -> Option<[f32; 3]> {
    let ifd0 = ifds.first()?;
    let get = |tiff: &Tiff, ifd: &Ifd, tag| tiff.get(ifd, tag).ok().flatten();
    let gains = if tiff.u16_at(2) == Some(0x55) {
        let gain = |tag| tiff.uint(ifd0, tag).ok();
        match PANA_BALANCE.map(gain) {
            [Some(r), Some(g), Some(b)] => [r, g, b].map(f64::from),
            _ => {
                let [r, b] = PANA_RED_BLUE.map(gain);
                [r?, 256, b?].map(f64::from)
            }
        }
    } else if let Some((note, ifd)) = nikon::note(tiff, ifd0) {
        let v = get(&note, &ifd, NIKON_BALANCE)?;
        [*v.first()?, 1.0, *v.get(1)?]
    } else if let Some((note, ifd)) = pentax::note(tiff, ifd0) {
        rggb(&get(&note, &ifd, PENTAX_BALANCE)?)?
    } else if let Some((note, ifd)) = olympus::note_of(tiff, ifd0) {
        let newer = olympus::sub_directory(&note, &ifd, olympus::OLYMPUS_IMAGE_PROCESSING)
            .and_then(|p| get(&note, &p, OLYMPUS_BALANCE));
        let [r, b] = match newer.as_deref() {
            Some([r, b, ..]) => [*r, *b],
            _ => {
                let [r, b] = OLYMPUS_RED_BLUE.map(|tag| get(&note, &ifd, tag));
                [*r?.first()?, *b?.first()?]
            }
        };
        [r, 256.0, b]
    } else if let Some(v) = ifds.iter().find_map(|ifd| get(tiff, ifd, SONY_BALANCE)) {
        rggb(&v)?
    } else if let Some((tag, v)) = sony::private(tiff, ifd0, &[SONY_BALANCE, SONY_BALANCE_GRBG]) {
        match tag {
            SONY_BALANCE => rggb(&v)?,
            _ => [v[1], v[0], v[2]],
        }
    } else if let Some(v) = samsung::unmasked(tiff, ifd0, SAMSUNG_BALANCE) {
        rggb(&v)?
    } else if let Some(neutral) = maker_note_ifd(tiff, ifd0).and_then(|note| canon(tiff, &note)) {
        return Some(neutral);
    } else if let Some(gains) = leaf::gains(tiff, ifd0).or_else(|| kodak::gains(tiff, ifd0)) {
        gains
    } else {
        let kdc = tiff.ifd(tiff.uint(ifd0, KDC_IFD).ok()? as usize).ok()?;
        let tag = match tiff.uint_or(&kdc, KDC_WHITE_BALANCE, 0) {
            Ok(1) => 0xfa28,
            Ok(2) => 0xfa27,
            Ok(3) => 0xfa29,
            Ok(6) => 0xfa2a,
            _ => KDC_BALANCE,
        };
        get(tiff, &kdc, tag)?.try_into().ok()?
    };
    neutral(gains)
}

/// The neutral in Canon's maker note.
pub(crate) fn canon(tiff: &Tiff, note: &Ifd) -> Option<[f32; 3]> {
    // The camera merges a multiple exposure's photos already balanced.
    let multiple = tiff.get(note, CANON_MULTI_EXPOSURE).ok().flatten();
    if multiple.is_some_and(|m| m.get(1).is_some_and(|&on| on != 0.0)) {
        return Some([1.0; 3]);
    }
    let data = tiff.get(note, CANON_COLOR_DATA).ok()??;
    let at = match data.len() {
        582 => 25,
        653 => 24,
        674..=1602 => 63,
        1816..=1824 => 71,
        2024 | 3656 => 85,
        3778..=4528 => 105,
        _ => return None,
    };
    neutral(rggb(data.get(at..)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::sony::{DNG_PRIVATE_DATA, SR2_KEY, SR2_LENGTH, SR2_OFFSET, srf};
    use crate::camera::tests::{directory, with_maker_note};
    use googletest::prelude::*;

    const NEUTRAL: [f32; 3] = [0.5, 1.0, 0.8];

    fn shorts(v: &[u16]) -> Vec<u8> {
        v.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// The neutral of a file whose first directory is at 8, with the one at `more` too.
    fn read(file: &[u8], more: Option<usize>) -> Option<[f32; 3]> {
        let tiff = Tiff::new(file).unwrap();
        let at = [Some(8), more].into_iter().flatten();
        as_shot(
            &tiff,
            &at.map(|at| tiff.ifd(at).unwrap()).collect::<Vec<_>>(),
        )
    }

    /// That of a file with this maker note, which starts at 44.
    fn noted(start: &[u8], entries: &[(u16, u16, u32, u32)], values: &[u8]) -> Option<[f32; 3]> {
        read(
            &with_maker_note(&[start, &directory(entries), values].concat()),
            None,
        )
    }

    /// Each list as its maker orders it: red is gained 2, blue 1.25.
    #[gtest]
    fn each_makers_balance_is_read() {
        let rggb = shorts(&[2048, 1024, 1024, 1280]);
        // Two rationals fill 16 bytes past the note's own TIFF: a header of 8 and a directory
        // of 18.
        let ratios = [20u32, 10, 125, 100].map(u32::to_le_bytes);
        expect_that!(
            noted(
                b"Nikon\0\x02\0\0\0II*\0\x08\0\0\0",
                &[(NIKON_BALANCE, 5, 2, 26)],
                ratios.as_flattened()
            ),
            some(eq(NEUTRAL))
        );
        expect_that!(
            noted(b"PENTAX \0II", &[(PENTAX_BALANCE, 3, 4, 28)], &rggb),
            some(eq(NEUTRAL))
        );
        // Olympus's red and blue against 256: in its own directory at 30, or in the note.
        let red_blue = 320 << 16 | 512;
        expect_that!(
            noted(
                b"OLYMPUS\0II\x03\0",
                &[(olympus::OLYMPUS_IMAGE_PROCESSING, 13, 1, 30)],
                &directory(&[(OLYMPUS_BALANCE, 3, 2, red_blue)])
            ),
            some(eq(NEUTRAL))
        );
        let [red, blue] = OLYMPUS_RED_BLUE;
        expect_that!(
            noted(
                b"OLYMP\0\x02\0",
                &[(red, 3, 2, 512), (blue, 3, 2, 320)],
                &[]
            ),
            some(eq(NEUTRAL))
        );
        // Samsung's, under its key.
        let mut masked = [7u32, 8, 9, 10, 2055, 1032, 1033, 1290]
            .map(u32::to_le_bytes)
            .concat();
        masked.extend([0; 4]);
        expect_that!(
            noted(
                b"",
                &[
                    (samsung::SAMSUNG_KEY, 4, 4, 30),
                    (SAMSUNG_BALANCE, 4, 4, 46)
                ],
                &masked
            ),
            some(eq(NEUTRAL))
        );
        let panasonic = PANA_BALANCE
            .into_iter()
            .zip([512, 256, 320])
            .map(|(tag, gain)| (tag, 3, 1, gain));
        let panasonic = directory(&panasonic.collect::<Vec<_>>());
        expect_that!(
            read(&[b"IIU\0\x08\0\0\0", &panasonic[..]].concat(), None),
            some(eq(NEUTRAL))
        );
        // Older ones give red and blue alone.
        let [red, blue] = PANA_RED_BLUE;
        let older = directory(&[(red, 3, 1, 512), (blue, 3, 1, 320)]);
        expect_that!(
            read(&[b"IIU\0\x08\0\0\0", &older[..]].concat(), None),
            some(eq(NEUTRAL))
        );
        expect_that!(noted(b"", &[(1, 3, 1, 1)], &[]), none());
    }

    /// A Kodak's own directory, at 26: what it was set to, and the balance under `tag`, at 56.
    fn kodak(own: u16, (set_tag, set): (u16, u32), tag: u16, value: [u32; 6]) -> Vec<u8> {
        [
            &b"II*\0\x08\0\0\0"[..],
            &directory(&[(own, 4, 1, 26)]),
            &directory(&[(set_tag, 3, 1, set), (tag, 5, 3, 56)]),
            &value.map(u32::to_le_bytes).concat(),
        ]
        .concat()
    }

    #[rstest::rstest]
    #[case(0, KDC_BALANCE)]
    #[case(1, 0xfa28)]
    #[case(2, 0xfa27)]
    #[case(3, 0xfa29)]
    #[case(6, 0xfa2a)]
    fn a_kdcs_balance_is_the_one_it_was_set_to(#[case] set: u32, #[case] tag: u16) {
        let gains = [2, 1, 1, 1, 5, 4];
        let file = |set| kodak(KDC_IFD, (KDC_WHITE_BALANCE, set), tag, gains);
        assert_eq!(read(&file(set), None), Some(NEUTRAL));
        assert_eq!(read(&file((set + 1) % 7), None), None);
    }

    /// What a neutral reads, not what it is gained.
    #[rstest::rstest]
    #[case(0, 0x848, Some(NEUTRAL))]
    #[case(5, 0x84d, Some(NEUTRAL))]
    #[case(4, 0x84d, None)]
    #[case(6, 0x84e, None)]
    fn a_dcs_states_its_neutral(
        #[case] set: u32,
        #[case] tag: u16,
        #[case] want: Option<[f32; 3]>,
    ) {
        let (own, set_tag) = (crate::camera::kodak::KODAK_IFD, 0x3fc);
        let file = kodak(own, (set_tag, set), tag, [1, 2, 1, 1, 4, 5]);
        assert_eq!(read(&file, None), want);
    }

    #[gtest]
    fn a_leafs_neutral_is_a_line_each_of_green_red_green_and_blue() {
        let file = |text: &[u8]| {
            let mut entry = [&b"PKTS\0\0\0\x01NeutObj_neutrals"[..], &[0; 24]].concat();
            entry.extend((text.len() as u32).to_be_bytes());
            entry.extend(text);
            let at = directory(&[(leaf::LEAF_DATA, 7, entry.len() as u32, 26)]);
            [b"II*\0\x08\0\0\0", &at[..], &entry].concat()
        };
        expect_that!(
            read(&file(b"4000\n2000\n4000\n3200\0"), None),
            some(eq(NEUTRAL))
        );
        expect_that!(read(&file(b"4000\n2000\n4000\0"), None), none());
    }

    #[gtest]
    fn sonys_balance_is_read_plain_or_encrypted() {
        let rggb = shorts(&[2048, 1024, 1024, 1280]);
        let plain = [
            &b"II*\0\x08\0\0\0"[..],
            &directory(&[(1, 3, 1, 1)]),
            &directory(&[(SONY_BALANCE, 8, 4, 44)]),
            &rggb,
        ]
        .concat();
        expect_that!(read(&plain, Some(26)), some(eq(NEUTRAL)));
        // The key's directory at 26, and the encrypted one at 68.
        for (tag, values) in [
            (SONY_BALANCE, rggb),
            (SONY_BALANCE_GRBG, shorts(&[1024, 2048, 1280, 1024])),
        ] {
            let mut locked = directory(&[(tag, 8, 4, 86)]);
            locked.extend(values);
            srf::unlock(&mut locked, 0x1234_5678);
            let file = [
                &b"II*\0\x08\0\0\0"[..],
                &directory(&[(DNG_PRIVATE_DATA, 1, 4, 26)]),
                &directory(&[
                    (SR2_OFFSET, 4, 1, 68),
                    (SR2_LENGTH, 4, 1, locked.len() as u32),
                    (SR2_KEY, 7, 4, 0x1234_5678),
                ]),
                &locked,
            ];
            expect_that!(read(&file.concat(), None), some(eq(NEUTRAL)));
        }
    }

    #[rstest::rstest]
    #[case(582, Some(25))]
    #[case(653, Some(24))]
    #[case(1313, Some(63))]
    #[case(1820, Some(71))]
    #[case(2024, Some(85))]
    #[case(3656, Some(85))]
    #[case(3973, Some(105))]
    #[case(700_000, None)]
    #[case(40, None)]
    fn canons_balance_is_where_its_datas_length_says(
        #[case] len: usize,
        #[case] at: Option<usize>,
    ) {
        let mut data = vec![0; len];
        if let Some(at) = at {
            data[at..at + 4].copy_from_slice(&[2048, 1024, 1024, 1280]);
        }
        let data = shorts(&data);
        let len = len as u32;
        let plain = noted(b"", &[(CANON_COLOR_DATA, 3, len, 62)], &data);
        assert_eq!(plain, at.map(|_| NEUTRAL));
        // One photo, or several merged: two entries, 30 bytes, then the exposures' two.
        for (on, want) in [(0u32, plain), (1, Some([1.0; 3]))] {
            let values = [&20u32.to_le_bytes()[..], &on.to_le_bytes(), &data].concat();
            let entries = [
                (CANON_COLOR_DATA, 3, len, 82),
                (CANON_MULTI_EXPOSURE, 4, 2, 74),
            ];
            assert_eq!(noted(b"", &entries, &values), want);
        }
    }

    #[gtest]
    fn a_gain_of_nothing_is_no_balance() {
        expect_that!(neutral([2.0, 1.0, 1.25]), some(eq(NEUTRAL)));
        expect_that!(neutral([0.0, 1.0, 1.0]), none());
        expect_that!(neutral([1.0, f64::NAN, 1.0]), none());
        expect_that!(neutral([1.0, 1.0, f64::INFINITY]), none());
    }
}
