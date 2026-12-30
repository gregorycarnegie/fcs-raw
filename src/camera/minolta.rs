//! Minolta's MRW: a header of tagged blocks (PRD gives the sizes and packing, TTW is a
//! TIFF with the EXIF), then the samples, big-endian at the sensor's full size.

use crate::camera::headerless::expand8;
use crate::camera::{self, Image, Packing, White, balance, maker_note_ifd};
use crate::develop::fit;
use crate::tiff::{Ifd, Tiff};
use crate::{Cfa, Error, Raw, Result};

const MAGIC: &[u8] = b"\0MRM";
const ORIENTATION: u16 = 274;
const JPEG_OFFSET: u16 = 0x201;
const JPEG_LENGTH: u16 = 0x202;
/// The maker note's preview: where it starts and its length, or itself.
const PREVIEW_START: u16 = 0x88;
const PREVIEW_LENGTH: u16 = 0x89;
const PREVIEW: u16 = 0x81;

pub(crate) fn is_mrw(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

fn be16(b: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes(
        b.get(at..at + 2)?.try_into().ok()?,
    )))
}

fn be32(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// A header block: its three-letter name and its body.
type Block<'a> = ([u8; 3], &'a [u8]);

/// The header's blocks, and where the samples start.
fn blocks(bytes: &[u8]) -> Option<(Vec<Block<'_>>, usize)> {
    let data = be32(bytes, 4)?.checked_add(8)?;
    let mut out = Vec::new();
    let mut at = 8;
    while at + 8 <= data && out.len() < 64 {
        let name = bytes.get(at + 1..at + 4)?.try_into().ok()?;
        let len = be32(bytes, at + 4)?;
        let body = bytes.get(at + 8..(at + 8).checked_add(len)?)?;
        out.push((name, body));
        at += 8 + len;
    }
    Some((out, data))
}

/// The header's TIFF, which holds the EXIF.
pub(crate) fn exif(bytes: &[u8]) -> Option<Tiff<'_>> {
    let (blocks, _) = blocks(bytes)?;
    let (_, ttw) = blocks.iter().find(|(name, _)| name == b"TTW")?;
    Tiff::new(ttw)
}

/// The preview, from the header's TIFF: the maker note's, else IFD0's. The cameras overwrite its
/// first byte (with 0 or 2), so it comes with that put back.
fn preview(ttw: &Tiff, ifd0: &Ifd) -> Option<Vec<u8>> {
    let jpeg = placed_preview(ttw, ifd0)?;
    (jpeg.get(1..3)? == [0xD8, 0xFF]).then(|| [&[0xFF], &jpeg[1..]].concat())
}

/// The preview as the file has it.
pub(crate) fn stored_preview(bytes: &[u8]) -> Option<&[u8]> {
    let ttw = exif(bytes)?;
    placed_preview(&ttw, &ttw.ifd(ttw.first_ifd).ok()?)
}

fn placed_preview<'a>(ttw: &Tiff<'a>, ifd0: &Ifd) -> Option<&'a [u8]> {
    let placed = |ifd: &Ifd, start, len| {
        let [at, len] = [start, len].map(|tag| ttw.uint(ifd, tag).ok().map(|v| v as usize));
        ttw.bytes.get(at?..at?.checked_add(len?)?)
    };
    let noted = maker_note_ifd(ttw, ifd0).and_then(|note| {
        placed(&note, PREVIEW_START, PREVIEW_LENGTH)
            .or_else(|| ttw.bytes_of(&note, PREVIEW).ok().flatten())
    });
    noted.or_else(|| placed(ifd0, JPEG_OFFSET, JPEG_LENGTH))
}

/// The camera's neutral, from the gains of the filter's four positions after four bytes that
/// give their scale.
fn as_shot(wbg: &[u8], filter: [u8; 4]) -> Option<[f32; 3]> {
    let mut gains = [0.0; 3];
    for (k, c) in filter.into_iter().enumerate() {
        gains[usize::from(c)] = be16(wbg, 4 + 2 * k)? as f64;
    }
    balance::neutral(gains)
}

pub(crate) fn decode_within(bytes: &[u8], max_pixels: usize) -> Result<Raw> {
    let bad = || "Minolta MRW header is damaged";
    let (blocks, start) = blocks(bytes).ok_or_else(bad)?;
    let find = |name: &[u8; 3]| blocks.iter().find(|(n, _)| n == name).map(|(_, b)| *b);
    let prd = find(b"PRD").ok_or_else(bad)?;
    let field = |at| be16(prd, at).ok_or_else(bad);
    let (h, w, crop_h, crop_w) = (field(8)?, field(10)?, field(12)?, field(14)?);
    if w == 0 || h == 0 || w.saturating_mul(h) > max_pixels {
        return Err(Error::size("Minolta RAW", w, h, max_pixels));
    }
    let (bits, packing) = match prd.get(16..19) {
        Some(&[12, 12, 0x59]) => (12, Packing::Msb),
        Some(&[16, 12, 0x52]) => (16, Packing::Be16),
        _ => {
            return Err(Error::Unsupported(
                "Minolta MRW sample layout is not supported yet".into(),
            ));
        }
    };
    let samples = bytes.get(start..).ok_or_else(bad)?;
    let stride = if bits == 12 { w * 3 / 2 } else { w * 2 };
    let data = camera::unpack_as(samples, w, h, bits, packing, stride, "Minolta")?;
    // The filter, as the colour of the top-left two: 1 is red then green, 4 green then blue.
    let hint = match be16(prd, 22) {
        Some(1) => Some([0, 1, 1, 2]),
        Some(4) => Some([1, 2, 0, 1]),
        _ => None,
    };
    let full = (0, 0, w as u32, h as u32);
    let crop = (0, 0, crop_w.min(w) as u32, crop_h.min(h) as u32);
    let image = Image {
        width: w,
        height: h,
        data,
        cfa: None,
        hint,
        area: full,
        crop,
        black: None,
        white: White::Stated(4095.0),
    };
    let ttw = find(b"TTW").and_then(Tiff::new);
    let ifd0 = ttw.as_ref().and_then(|t| t.ifd(t.first_ifd).ok());
    let (orientation, preview) = match (&ttw, &ifd0) {
        (Some(t), Some(ifd)) => (t.uint_or(ifd, ORIENTATION, 1).unwrap_or(1), preview(t, ifd)),
        _ => (1, None),
    };
    let preview = preview.as_deref();
    let mut previews = fit::Previews::new(preview.as_slice(), &[], "");
    previews.as_shot = find(b"WBG").zip(hint).and_then(|(w, f)| as_shot(w, f));
    Ok(camera::finish_fitted(image, &previews, orientation))
}

/// The RD-175's MDC: no header this reads, known by its length. After 512 bytes come its
/// three CCDs' 768-byte lines, read out interleaved: six groups of 82 lines of the odd rows'
/// green then 82 of the red and blue, then six groups of 82 of the even rows' green, and the
/// last row of each apart. Measured against LibRaw's samples.
const RD175_LINE: usize = 768;
const RD175_ROWS: usize = 493;
const RD175_LEN: usize = 512 + 3 * RD175_LINE * 494;

/// File lines of sensor row `k`'s odd-row green, red and blue, and even-row green.
fn rd175_lines(k: usize) -> (usize, usize, usize) {
    if k < 492 {
        let (g, j) = (k % 6, k / 6);
        (g * 164 + j, g * 164 + 82 + j, 984 + g * 82 + j)
    } else {
        (1480, 1478, 1476)
    }
}

/// The RD-175's samples as a GRBG mosaic twice each CCD's size, as LibRaw lays them: the
/// two greens' CCDs sit half a pixel apart diagonally; the third holds red on even columns
/// and blue on odd, doubled where its colour falls in the mosaic and its two neighbours
/// summed where it does not (greens doubled to match).
pub(crate) fn rd175(bytes: &[u8]) -> Option<Raw> {
    if bytes.len() != RD175_LEN {
        return None;
    }
    let line = |r: usize| &bytes[512 + r * RD175_LINE..][..RD175_LINE];
    // Column 0 of each line is not a sample.
    let (w, h) = (2 * (RD175_LINE - 1), 2 * RD175_ROWS);
    let mut data = vec![0u16; w * h];
    for k in 0..RD175_ROWS {
        let (odd, colours, even) = rd175_lines(k);
        let (g2, c, g1) = (line(odd), line(colours), line(even));
        let at = |d: &[u8], i: usize| u32::from(expand8(u16::from(d[i])));
        // At the edges the one neighbour that is a sample stands alone.
        let pick = |red: bool, col: usize| {
            (match (col.is_multiple_of(2) == red, col) {
                (true, _) => at(c, col),
                (false, 1) => at(c, 2),
                (false, _) if col + 1 == RD175_LINE => at(c, col - 1),
                _ => (at(c, col - 1) + at(c, col + 1)) / 2,
            }) as u16
        };
        for j in 0..RD175_LINE - 1 {
            let col = j + 1;
            let (top, bottom) = (2 * k * w + 2 * j, (2 * k + 1) * w + 2 * j);
            data[top] = at(g1, col) as u16;
            data[top + 1] = pick(true, col);
            data[bottom] = pick(false, col);
            data[bottom + 1] = at(g2, col) as u16;
        }
    }
    let full = (0, 0, w as u32, h as u32);
    let image = Image {
        width: w,
        height: h,
        data,
        cfa: Some(Cfa::bayer([1, 0, 2, 1])),
        hint: None,
        area: full,
        crop: full,
        black: Some([0.0; 4]),
        white: White::Stated(f32::from(expand8(255))),
    };
    Some(camera::finish(image, &[], 1))
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) fn fuzz_seeds() -> Vec<(&'static str, Vec<u8>)> {
        let mut bytes = header(8, 6, [12, 12, 0x59]);
        bytes.extend([0xAB, 0xC1, 0x23].repeat(24));
        vec![("minolta.mrw", bytes)]
    }

    use super::*;
    use crate::camera::tests::{directory, with_maker_note};
    use googletest::prelude::*;

    /// An MRW header with a PRD block for `w` x `h` samples in `layout`.
    fn header(w: u16, h: u16, layout: [u8; 3]) -> Vec<u8> {
        let mut prd = b"21860002".to_vec();
        for v in [h, w, h - 2, w - 4] {
            prd.extend(v.to_be_bytes());
        }
        prd.extend(layout);
        prd.extend([0, 0, 0, 0, 1]);
        let mut body = b"\0PRD".to_vec();
        body.extend((prd.len() as u32).to_be_bytes());
        body.extend(prd);
        let mut out = MAGIC.to_vec();
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
        out
    }

    #[gtest]
    fn the_rd175s_lines_are_put_in_their_rows() {
        // Every line holds its own number (mod 251) in each byte.
        let mut bytes = vec![0u8; 512];
        for r in 0..3 * 494 {
            bytes.extend([(r % 251) as u8; RD175_LINE]);
        }
        let raw = rd175(&bytes).unwrap();
        let w = raw.width;
        expect_that!((w, raw.height), eq((1534, 986)));
        let level = |line: usize| expand8((line % 251) as u16);
        for (k, (odd, colours, even)) in [
            (0, (0, 82, 984)),
            (7, (165, 247, 1067)),
            (492, (1480, 1478, 1476)),
        ] {
            let (top, bottom) = (2 * k * w + 10, (2 * k + 1) * w + 10);
            expect_that!(raw.data[top], eq(level(even)));
            expect_that!(raw.data[top + 1], eq(level(colours)));
            expect_that!(raw.data[bottom], eq(level(colours)));
            expect_that!(raw.data[bottom + 1], eq(level(odd)));
        }
        expect_that!(rd175(&bytes[1..]).is_none(), eq(true));
    }

    #[gtest]
    fn reads_the_blocks_up_to_the_samples() {
        let bytes = header(8, 6, [12, 12, 0x59]);
        let (blocks, start) = blocks(&bytes).unwrap();
        expect_that!(blocks.len(), eq(1));
        expect_that!(&blocks[0].0, eq(b"PRD"));
        expect_that!(start, eq(bytes.len()));
    }

    #[gtest]
    fn unpacks_twelve_bit_samples_most_significant_first() {
        let (w, h) = (8u16, 6u16);
        let mut bytes = header(w, h, [12, 12, 0x59]);
        // Pairs of samples 0xABC, 0x123 in three bytes.
        for _ in 0..(w as usize * h as usize / 2) {
            bytes.extend([0xAB, 0xC1, 0x23]);
        }
        let raw = decode_within(&bytes, 1 << 20).unwrap();
        expect_that!((raw.width, raw.height), eq((8, 6)));
        expect_that!(raw.data[..4], eq([0xABC, 0x123, 0xABC, 0x123]));
        // The crop PRD gives, from the corner.
        expect_that!(raw.crop, eq((0, 0, 4, 4)));
    }

    #[gtest]
    fn the_previews_first_byte_is_put_back() {
        let whole = [0xFF, 0xD8, 0xFF, 0xDB];
        // The header's TIFF with the note at 44, then the preview the note places or holds.
        let noted = |entries: &[(u16, u16, u32, u32)], jpeg: [u8; 4]| {
            let file = [with_maker_note(&directory(entries)), jpeg.to_vec(), vec![0]].concat();
            let ttw = Tiff::new(&file).unwrap();
            preview(&ttw, &ttw.ifd(8).unwrap())
        };
        let placed = [(PREVIEW_START, 4, 1, 74), (PREVIEW_LENGTH, 4, 1, 4)];
        let held = [(PREVIEW, 7, 5, 62)];
        let longer = [0xFF, 0xD8, 0xFF, 0xDB, 0];
        expect_that!(noted(&placed, [2, 0xD8, 0xFF, 0xDB]), some(eq(&whole)));
        expect_that!(noted(&held, [0, 0xD8, 0xFF, 0xDB]), some(eq(&longer)));
        expect_that!(noted(&held, whole), some(eq(&longer)));
        expect_that!(noted(&held, [0xFF, 0, 0xFF, 0xDB]), none());
        // IFD0's, where the note has none.
        let mut file = b"II*\0\x08\0\0\0".to_vec();
        file.extend(directory(&[
            (JPEG_OFFSET, 4, 1, 38),
            (JPEG_LENGTH, 4, 1, 4),
        ]));
        file.extend(whole);
        let ttw = Tiff::new(&file).unwrap();
        expect_that!(preview(&ttw, &ttw.ifd(8).unwrap()), some(eq(&whole)));
    }

    #[gtest]
    fn the_balance_is_in_the_filters_order() {
        let block = |gains: [u16; 4]| [vec![2; 4], gains.map(u16::to_be_bytes).concat()].concat();
        let want = || some(eq([0.5, 1.0, 0.8]));
        expect_that!(as_shot(&block([512, 256, 256, 320]), [0, 1, 1, 2]), want());
        expect_that!(as_shot(&block([256, 320, 512, 256]), [1, 2, 0, 1]), want());
        expect_that!(as_shot(&[2; 11], [0, 1, 1, 2]), none());
    }

    #[gtest]
    fn refuses_other_layouts_and_short_data() {
        expect_that!(
            decode_within(&header(8, 6, [10, 10, 0x59]), 1 << 20),
            err(anything())
        );
        expect_that!(
            decode_within(&header(8, 6, [16, 12, 0x52]), 1 << 20),
            err(anything())
        );
        expect_that!(decode_within(b"\0MRM\0\0\0\x40", 1 << 20), err(anything()));
    }

    /// Files of both layouts and every filter, and of blocks to and past their most.
    #[test]
    fn files_are_read_as_they_were() {
        use crate::pinned::{chance, pinned, sum};
        let mut lines = Vec::new();
        let block = |name: &[u8; 4], body: &[u8]| {
            [&name[..], &(body.len() as u32).to_be_bytes(), body].concat()
        };
        for (layout, len) in [([12, 12, 0x59], 72), ([16, 12, 0x52], 96)] {
            for filter in 0..=5 {
                for (empty, ttw) in [(0, true), (3, false), (62, true), (63, true)] {
                    let mut file = header(8, 6, layout);
                    let end = file.len();
                    file[end - 1] = filter;
                    for _ in 0..empty {
                        file.extend(block(b"\0PAD", &[]));
                    }
                    if ttw {
                        let tiff = [
                            &b"II*\0\x08\0\0\0"[..],
                            &directory(&[(ORIENTATION, 3, 1, 6)]),
                        ]
                        .concat();
                        file.extend(block(b"\0TTW", &tiff));
                    }
                    let size = (file.len() - 8) as u32;
                    file[4..8].copy_from_slice(&size.to_be_bytes());
                    // Noise, or samples whose greens are where red and green come first.
                    let sample = |i: usize| match (len, (i / 2 + i / 16) % 2) {
                        (96, 1) if filter < 3 => 1,
                        _ => chance(i) as u8,
                    };
                    file.extend((0..len).map(sample));
                    let told = decode_within(&file, 48).map(|raw| {
                        let data = sum(raw.data.iter().map(|&v| v.into()));
                        let filter = raw.cfa.map(|c| format!("{c:?}")[36..46].to_owned());
                        (
                            raw.width,
                            raw.height,
                            raw.crop,
                            raw.orientation,
                            filter,
                            data,
                        )
                    });
                    lines.push(format!("{}/{filter} {empty}{ttw} {told:?}", layout[0]));
                }
            }
        }
        let scan: Vec<u8> = (0..RD175_LEN).map(|i| chance(i) as u8).collect();
        let raw = rd175(&scan).unwrap();
        for (part, rows) in raw.data.chunks(raw.width * 100).enumerate() {
            lines.push(format!(
                "rd175 {part} {}",
                sum(rows.iter().map(|&v| v.into()))
            ));
        }
        assert!(rd175(&scan[1..]).is_none());
        pinned("minolta", &lines, |_| 0.0);
    }

    /// Without a preview, the gains of whichever filter there is balance the picture.
    #[gtest]
    fn the_gains_are_of_the_stated_filter() {
        let neutral = |filter: u8, gains: [u16; 4]| {
            let mut file = header(128, 96, [12, 12, 0x59]);
            let end = file.len();
            file[end - 1] = filter;
            file.extend([&b"\0WBG"[..], &[0, 0, 0, 12, 2, 2, 2, 2]].concat());
            file.extend(gains.map(u16::to_be_bytes).as_flattened());
            let len = (file.len() - 8) as u32;
            file[4..8].copy_from_slice(&len.to_be_bytes());
            file.extend([0xAB, 0xC1, 0x23].repeat(128 * 96 / 2));
            decode_within(&file, 1 << 20).unwrap().neutral
        };
        let one = neutral(1, [512, 256, 256, 320]);
        expect_that!(neutral(4, [256, 320, 512, 256]), eq(one));
        expect_that!(neutral(0, [512, 256, 256, 320]), not(eq(one)));
    }
}
