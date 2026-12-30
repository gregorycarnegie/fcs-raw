//! Phase One (and Leaf) IIQ: a TIFF holding a thumbnail, and at byte 8 Phase One's own
//! block, "IIII" and "CwaR", whose directory gives sizes, margins and the samples. Format
//! 0 stores them as 16-bit words; formats 3 ("IIQ L") and 5 ("IIQ S") as rows of
//! variable-length differences, 5 square-root companded; format 6 ("IIQ Sv2") as rows of
//! quantised differences; format 8 as format 3's rows, of 16-bit samples.
//!
//! Format semantics from public descriptions, checked bit for bit against LibRaw's output;
//! no code is taken from another decoder. Format 6 was worked out from LibRaw's output
//! alone, bit for bit on the corpus's eight IIQ Sv2 files.

pub(crate) mod lines;

use crate::camera::phaseone::lines::{row, sv2_row};
use crate::camera::{self, Image, White, balance};
use crate::develop::fit;
use crate::{Error, Raw, Result};
use rayon::prelude::*;

const BASE: usize = 8;
const MAGIC: &[u8] = b"IIIICwaR";

const FLIP: u32 = 0x100;
/// The gains of red, green and blue.
const BALANCE: u32 = 0x107;
const RAW_WIDTH: u32 = 0x108;
const RAW_HEIGHT: u32 = 0x109;
const LEFT: u32 = 0x10a;
const TOP: u32 = 0x10b;
const WIDTH: u32 = 0x10c;
const HEIGHT: u32 = 0x10d;
const FORMAT: u32 = 0x10e;
const DATA: u32 = 0x10f;
const LENS: u32 = 0x412;
const ROWS: u32 = 0x21c;
const BLACK: u32 = 0x21d;

pub(crate) fn is_iiq(bytes: &[u8]) -> bool {
    bytes.get(BASE..BASE + MAGIC.len()) == Some(MAGIC)
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// The directory: tag, then the value (a size and offset for data over four bytes).
pub(crate) struct Directory<'a> {
    bytes: &'a [u8],
    /// Tag, size and offset, or the value itself in the offset's place.
    entries: Vec<(u32, u32, u32)>,
}

impl<'a> Directory<'a> {
    pub fn read(bytes: &'a [u8]) -> Option<Self> {
        let at = BASE.checked_add(le32(bytes, BASE + 8)? as usize)?;
        let n = le32(bytes, at)?.min(4096) as usize;
        let entries = (0..n)
            .map(|i| {
                let e = at + 8 + 16 * i;
                Some((le32(bytes, e)?, le32(bytes, e + 8)?, le32(bytes, e + 12)?))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Directory { bytes, entries })
    }

    pub fn value(&self, tag: u32) -> Option<u32> {
        self.entries.iter().find(|e| e.0 == tag).map(|e| e.2)
    }

    /// A tag's data, which starts its offset past the block.
    pub fn data(&self, tag: u32) -> Option<&'a [u8]> {
        let &(_, size, at) = self.entries.iter().find(|e| e.0 == tag)?;
        let at = BASE.checked_add(at as usize)?;
        self.bytes.get(at..at.checked_add(size as usize)?)
    }
}

impl<'a> Directory<'a> {
    /// Every tag and its data, which one of up to four bytes has in its entry.
    pub fn records(&self) -> impl Iterator<Item = (u32, &'a [u8])> {
        let first = le32(self.bytes, BASE + 8).map_or(0, |at| BASE + at as usize + 8);
        self.entries
            .iter()
            .enumerate()
            .map(move |(i, &(tag, size, _))| {
                let field = first + 16 * i + 12;
                let held = self.bytes.get(field..field + size.min(4) as usize);
                let data = if size <= 4 { held } else { self.data(tag) };
                (tag, data.unwrap_or_default())
            })
    }
}

/// The camera's neutral.
fn as_shot(dir: &Directory) -> Option<[f32; 3]> {
    let (gains, _) = dir.data(BALANCE)?.as_chunks::<4>();
    let [r, g, b] = gains.first_chunk()?.map(f32::from_le_bytes);
    balance::neutral([r, g, b].map(f64::from))
}

/// The EXIF orientation for Phase One's flip, which counts quarter turns.
fn turned(dir: &Directory) -> u32 {
    match dir.value(FLIP) {
        Some(1) => 6,
        Some(2) => 3,
        Some(3) => 8,
        _ => 1,
    }
}

pub(crate) fn orientation(bytes: &[u8]) -> Option<u32> {
    Directory::read(bytes).map(|dir| turned(&dir))
}

/// Where the directory is, as far as it can be told from what is read: its header, then its
/// entries, then the data of those that place some.
pub(crate) fn header_parts(bytes: &[u8]) -> Vec<(usize, usize)> {
    let Some(at) = le32(bytes, BASE + 8).and_then(|at| BASE.checked_add(at as usize)) else {
        return Vec::new();
    };
    let mut out = vec![(at, 8 + 16 * 4096)];
    if let Some(dir) = Directory::read(bytes) {
        out.extend(dir.entries.iter().filter_map(|&(tag, size, value)| {
            let placed = size > 4 && !matches!(tag, DATA | ROWS);
            placed.then_some((BASE.checked_add(value as usize)?, size as usize))
        }));
    }
    out
}

/// The lens's name.
pub(crate) fn lens(bytes: &[u8]) -> Option<String> {
    let name = Directory::read(bytes)?.data(LENS)?;
    let name = String::from_utf8_lossy(name.split(|&b| b == 0).next()?);
    Some(name.trim().to_owned()).filter(|s| !s.is_empty())
}

pub(crate) fn decode_within(bytes: &[u8], max_pixels: usize) -> Result<Raw> {
    let bad = || "Phase One RAW directory is damaged";
    let dir = Directory::read(bytes).ok_or_else(bad)?;
    let need = |tag| dir.value(tag).ok_or_else(bad);
    let (w, h) = (need(RAW_WIDTH)? as usize, need(RAW_HEIGHT)? as usize);
    if w < 8 || h == 0 || w.saturating_mul(h) > max_pixels {
        return Err(Error::size("Phase One RAW", w, h, max_pixels));
    }
    let samples = dir
        .data(DATA)
        .ok_or("Phase One RAW data lies outside the file")?;
    let format = need(FORMAT)?;
    let data = match format {
        0 => camera::unpack_as(samples, w, h, 16, camera::Packing::Le16, w * 2, "Phase One")?,
        3 | 5 | 6 | 8 => {
            let offsets = dir.data(ROWS).ok_or_else(bad)?;
            // 14-bit samples (format 8's are 16), which LibRaw and the black level count
            // in 16; format 5's under 256 are square roots, the rest (literals) as they are.
            let shift = if format == 8 { 0 } else { 2 };
            let mut out = vec![0u16; w * h];
            // Each row starts at its own offset: rows decode in parallel.
            out.par_chunks_exact_mut(w)
                .enumerate()
                .map(|(y, out)| -> Result<()> {
                    let at = le32(offsets, y * 4).ok_or_else(bad)? as usize;
                    let data = samples.get(at..).ok_or_else(bad)?;
                    let decoded = if format == 6 {
                        sv2_row(data, w)
                    } else {
                        row(data, w)
                    };
                    if decoded.len() != w {
                        return Err("Phase One row decoded to the wrong width".into());
                    }
                    for (o, &v) in out.iter_mut().zip(&decoded) {
                        let s = if format == 5 && v < 256 {
                            (f64::from(v) * f64::from(v) / 3.969 + 0.5) as u32
                        } else {
                            u32::from(v)
                        };
                        *o = (s << shift).min(0xffff) as u16;
                    }
                    Ok(())
                })
                .collect::<Vec<_>>()
                .into_iter()
                .collect::<Result<()>>()?;
            out
        }
        f => {
            return Err(Error::Unsupported(format!(
                "Phase One RAW format {f} is not supported yet"
            )));
        }
    };
    let full = (0, 0, w as u32, h as u32);
    let crop = match (
        dir.value(LEFT),
        dir.value(TOP),
        dir.value(WIDTH),
        dir.value(HEIGHT),
    ) {
        (Some(x), Some(y), Some(cw), Some(ch)) => {
            crate::geometry::default_crop(w as u32, h as u32, x, y, cw, ch).unwrap_or(full)
        }
        _ => full,
    };
    // The H 25 states none, and its margins are lighter than its picture's shadows.
    let black = dir.value(BLACK).map(|b| [b as f32; 4]);
    let image = Image {
        width: w,
        height: h,
        data,
        cfa: None,
        hint: None,
        area: full,
        crop,
        black,
        white: White::Stated(65535.0),
    };
    let orientation = turned(&dir);
    // The wrapping TIFF holds an RGB thumbnail to fit the colour to.
    let thumbnails = crate::tiff::Tiff::new(bytes)
        .and_then(|t| Some(camera::thumbnails(&t, &[t.ifd(t.first_ifd).ok()?])))
        .unwrap_or_default();
    let mut previews = fit::Previews::new(&[], &thumbnails, "");
    previews.as_shot = as_shot(&dir);
    Ok(camera::finish_fitted(image, &previews, orientation))
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) fn fuzz_seeds() -> Vec<(&'static str, Vec<u8>)> {
        let s = format!(
            "000000000000{}",
            format!("{:016b}{:016b}", 40000, 10000).repeat(4)
        );
        vec![("phaseone.iiq", iiq(3, &words(&s), 8))]
    }

    use super::*;
    use crate::bits::words::Words;
    use crate::camera::phaseone::lines::{SV2_LITERAL, sv2_range};
    use googletest::prelude::*;

    /// MSB-first bits packed into little-endian 32-bit words.
    fn words(bits: &str) -> Vec<u8> {
        let mut bits = bits.to_owned();
        while !bits.len().is_multiple_of(32) {
            bits.push('0');
        }
        (0..bits.len() / 32)
            .flat_map(|i| {
                u32::from_str_radix(&bits[i * 32..i * 32 + 32], 2)
                    .unwrap()
                    .to_le_bytes()
            })
            .collect()
    }

    #[gtest]
    fn rows_add_differences_per_parity_and_end_literal() {
        // Ten columns: eight coded, the last two (past the multiple of eight) literal.
        // Prefix "01" + "0" picks length 8 for even columns, "001" + "1" length 9 for odd.
        let mut s = String::from("010") + "0011";
        // Even columns +3 each (stored 3 - 1 + 128), odd +5 (stored 5 - 1 + 256).
        for _ in 0..4 {
            s += &format!("{:08b}", 3 - 1 + 128);
            s += &format!("{:09b}", 5 - 1 + 256);
        }
        s += &format!("{:016b}{:016b}", 1000, 2000);
        let got = row(&words(&s), 10);
        expect_that!(got, eq(&[3, 5, 6, 10, 9, 15, 12, 20, 1000, 2000]));
        // A "1" for both keeps both lengths for the next eight.
        let mut t = s[..s.len() - 32].to_owned() + "11";
        for _ in 0..4 {
            t += &format!("{:08b}", 128); // +1
            t += &format!("{:09b}", 256); // +1
        }
        let got = row(&words(&t), 16);
        expect_that!(got[8..], eq([13, 21, 14, 22, 15, 23, 16, 24]));
    }

    #[gtest]
    fn sv2_rows_scale_each_parity_s_field_and_end_literal() {
        // Header, flag, eight literals (the last two seed the parities), then 12 columns:
        // one coded block and four literal ones past the multiple of eight.
        let mut s = format!("{:032b}1", 0x0003_0001);
        for v in [10, 20, 30, 40, 50, 60, 1000, 2000] {
            s += &format!("{v:014b}");
        }
        // Even: range 8 ("000011"), odd: range 4 ("00010"); width 5 ("001").
        s += "00001100010001";
        for _ in 0..4 {
            // Even: field 17 scaled by 8 / 5 bits = x8 → 136 + 1 - 128 = +9.
            s += &format!("{:05b}", 17);
            // Odd: field 20 scaled by 4 / 5 bits = /2 → 10 + 1 - 8 = +3.
            s += &format!("{:05b}", 20);
        }
        for v in [7, 8, 9, 16383] {
            s += &format!("{v:014b}");
        }
        let got = sv2_row(&words(&s), 20);
        expect_that!(got[..8], eq([10, 20, 30, 40, 50, 60, 1000, 2000]));
        expect_that!(
            got[8..16],
            eq([1009, 2003, 1018, 2006, 1027, 2009, 1036, 2012])
        );
        expect_that!(got[16..], eq([7, 8, 9, 16383]));
    }

    #[gtest]
    fn sv2_ranges_step_name_and_turn_literal() {
        let range = |code: &str, last: u32| sv2_range(&mut Words::new(&words(code)), last);
        expect_that!(range("10", 7), eq(7));
        expect_that!(range("11", 7), eq(8));
        expect_that!(range("11", 11), eq(SV2_LITERAL));
        expect_that!(range("01", 7), eq(6));
        expect_that!(range("01", 1), eq(1));
        expect_that!(range("0010", 9), eq(6));
        expect_that!(range("0000011", 3), eq(10));
        // Six zeros need no closing one: the next bit picks.
        expect_that!(range("0000000", 3), eq(SV2_LITERAL));
        expect_that!(range("0000001", 3), eq(11));
    }

    /// An IIQ of one `w`-sample row in `format`, coded as `row` codes it.
    fn iiq(format: u32, row: &[u8], w: u32) -> Vec<u8> {
        let mut bytes = b"II*\0\0\0\0\0IIIICwaR".to_vec();
        let rel = |b: &Vec<u8>| (b.len() - BASE) as u32;
        bytes.extend(0u32.to_le_bytes()); // the directory's offset, set below
        let data = rel(&bytes);
        bytes.extend(row);
        let rows = rel(&bytes);
        bytes.extend(0u32.to_le_bytes());
        let dir = rel(&bytes);
        bytes[16..20].copy_from_slice(&dir.to_le_bytes());
        let entries = [
            (RAW_WIDTH, 4, w),
            (RAW_HEIGHT, 4, 1),
            (FORMAT, 4, format),
            (BLACK, 4, 0),
            (DATA, row.len() as u32, data),
            (ROWS, 4, rows),
        ];
        bytes.extend((entries.len() as u32).to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        for (tag, size, value) in entries {
            for v in [tag, 4, size, value] {
                bytes.extend(v.to_le_bytes());
            }
        }
        bytes
    }

    #[rstest::rstest]
    #[case::iiq_l(3, [65535, 40000])]
    #[case::sixteen_bit(8, [40000, 10000])]
    fn format_8_is_iiq_l_of_sixteen_bit_samples(#[case] format: u32, #[case] want: [u16; 2]) {
        // Five zeros and a "0" pick the literal length for each parity.
        let mut s = String::from("000000000000");
        for _ in 0..4 {
            s += &format!("{:016b}{:016b}", 40000, 10000);
        }
        let raw = decode_within(&iiq(format, &words(&s), 8), 1 << 20).unwrap();
        assert_that!(raw.data[..2], eq(want));
    }

    #[gtest]
    fn the_directory_names_the_lens() {
        // In a TIFF with no directories of its own, whose first is Phase One's own data.
        let file = |name: &[u8]| {
            let mut bytes = b"II*\0\0\0\0\0IIIICwaR".to_vec();
            for v in [12, 1, 0, LENS, 1, name.len() as u32, 36] {
                bytes.extend(u32::to_le_bytes(v));
            }
            [bytes, name.to_vec()].concat()
        };
        expect_that!(
            lens(&file(b"Schneider LS 80mm f/2.8\0\0x")).as_deref(),
            some(eq("Schneider LS 80mm f/2.8"))
        );
        expect_that!(lens(&file(b" \0")), none());
    }

    #[gtest]
    fn the_directory_gives_the_balance() {
        let shot = |gains: &[f32]| {
            let mut bytes = b"II*\0\0\0\0\0IIIICwaR".to_vec();
            for v in [12, 1, 0, BALANCE, 1, 4 * gains.len() as u32, 36] {
                bytes.extend(u32::to_le_bytes(v));
            }
            bytes.extend(gains.iter().flat_map(|g| g.to_le_bytes()));
            as_shot(&Directory::read(&bytes).unwrap())
        };
        expect_that!(shot(&[2.0, 1.0, 1.25]), some(eq([0.5, 1.0, 0.8])));
        expect_that!(shot(&[2.0, 1.0]), none());
    }

    #[gtest]
    fn reads_the_directory_and_refuses_damage() {
        expect_that!(is_iiq(b"II*\0\0\0\0\0IIIICwaR"), eq(true));
        expect_that!(is_iiq(b"II*\0\0\0\0\0IIII"), eq(false));
        // A directory past the end.
        let mut bytes = b"II*\0\0\0\0\0IIIICwaR".to_vec();
        bytes.extend(1000u32.to_le_bytes());
        expect_that!(decode_within(&bytes, 1 << 20), err(anything()));
    }

    /// Files of every format, their sizes and margins what they may be.
    #[test]
    fn files_of_every_format_are_read_as_they_were() {
        use crate::pinned::{chance, pinned, sum};
        let mut lines = Vec::new();
        let noise: Vec<u8> = (0..64).map(|i| (chance(i) % 256) as u8).collect();
        // Literals, which format 5 squares when small.
        let small = (0..16).fold(String::from("000000000000"), |s, i| {
            let v = [3, 100, 255, 256, 257, 0, 30, 9000][i % 8];
            s + if i == 8 { "11" } else { "" } + &format!("{v:016b}")
        });
        for format in 0..=9 {
            for (k, (row, w, most)) in [
                (words(&small), 16, 16),
                (words(&small), 16, 15),
                (words(&small), 8, 16),
                (words(&small), 7, 16),
                (noise.clone(), 16, 16),
                (noise[..32].to_vec(), 16, 16),
                (noise[..28].to_vec(), 16, 16),
            ]
            .into_iter()
            .enumerate()
            {
                for margins in [false, true] {
                    let mut file = iiq(format, &row, w);
                    if margins {
                        let more = [(LEFT, 2), (TOP, 0), (WIDTH, 6), (HEIGHT, 1), (LENS, 40)];
                        let at = le32(&file, BASE + 8).unwrap() as usize + BASE;
                        let count = le32(&file, at).unwrap() + more.len() as u32;
                        file[at..at + 4].copy_from_slice(&count.to_le_bytes());
                        for (tag, value) in more {
                            let size = if tag == LENS { 5 } else { 4 };
                            file.extend([tag, 4, size, value].map(u32::to_le_bytes).as_flattened());
                        }
                    }
                    let told = decode_within(&file, most).map(|raw| {
                        let data = sum(raw.data.iter().map(|&v| v.into()));
                        (raw.width, raw.crop, data, raw.data[..8].to_vec())
                    });
                    let parts = header_parts(&file);
                    lines.push(format!("{format}/{k} {margins} {parts:?} {told:?}"));
                }
            }
        }
        pinned("phaseone", &lines, |_| 0.0);
    }

    /// Samples as they are, a row of them after another.
    #[gtest]
    fn format_0_is_plain_samples() {
        let samples: Vec<u8> = (0..16u16).flat_map(|v| (v * 700).to_le_bytes()).collect();
        let mut file = iiq(0, &samples, 8);
        let entries = le32(&file, BASE + 8).unwrap() as usize + BASE + 8;
        assert_eq!(le32(&file, entries + 16), Some(RAW_HEIGHT));
        file[entries + 16 + 12] = 2;
        let raw = decode_within(&file, 16).unwrap();
        expect_that!(
            raw.data,
            eq(&(0..16).map(|v| v * 700).collect::<Vec<u16>>())
        );
    }
}
