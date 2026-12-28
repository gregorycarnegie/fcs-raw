//! Samsung's compressed SRW codecs.

mod lines;

use crate::bits::rows::Fault as RowFault;
use crate::camera::{four, maker_note, note_preview, pentax};
use crate::tiff::{Ifd, Tiff};
use crate::{Error, Result};
use lines::Fault;
use rayon::prelude::*;

/// The maker note's directory for its own preview.
const PREVIEW_IFD: u16 = 0x35;

/// What the note adds to the levels it holds, and its black per filter position so masked.
pub(crate) const SAMSUNG_KEY: u16 = 0xa020;
pub(crate) const SAMSUNG_BLACK_LEVEL: u16 = 0xa028;

/// The maker note's directory; its offsets count from the note's start.
fn note<'a>(tiff: &Tiff<'a>, ifd0: &Ifd) -> Option<(Tiff<'a>, Ifd)> {
    let (at, _) = maker_note(tiff, ifd0)?;
    let note = Tiff {
        bytes: tiff.bytes.get(at..)?,
        little: tiff.little,
        first_ifd: 0,
        shift: 0,
    };
    let ifd = note.ifd(0).ok()?;
    Some((note, ifd))
}

/// The levels the note holds under `tag`, without the key added to them.
pub(crate) fn unmasked(tiff: &Tiff, ifd0: &Ifd, tag: u16) -> Option<Vec<f64>> {
    let (note, ifd) = note(tiff, ifd0)?;
    let key = note.get(&ifd, SAMSUNG_KEY).ok()??;
    let levels = note.get(&ifd, tag).ok()??;
    Some(
        levels
            .iter()
            .zip(key)
            .map(|(v, k)| (v - k).max(0.0))
            .collect(),
    )
}

/// Samsung's black per filter position, at the samples' depth.
pub(crate) fn black(tiff: &Tiff, ifd0: &Ifd) -> Option<[f32; 4]> {
    four(unmasked(tiff, ifd0, SAMSUNG_BLACK_LEVEL)?)
}

/// The maker note's JPEG, 640 or 1616 pixels across where the other directories have only
/// the full-size one and a thumbnail.
pub(crate) fn preview<'a>(tiff: &Tiff<'a>, ifd0: &Ifd) -> Option<&'a [u8]> {
    let (note, ifd) = note(tiff, ifd0)?;
    note_preview(&note, &ifd, PREVIEW_IFD)
}

/// Compression 32770 with a table of row starts. Each row is coded alone, from its start
/// in `data`, in Phase One's bit order. Sixteen columns at a time: a direction bit, then
/// four 2-bit changes to four bit lengths (3: a new 4-bit length, 2: one shorter, 1: one
/// longer), then sixteen signed differences, the eight even columns first. The lengths
/// serve the even columns of the group's first and second halves, then the odd ones; they
/// start at 7 in the first two rows and 4 after. A difference adds to a sample above (the
/// row above for even columns, two above for odd) or, the direction bit clear, to the
/// previous group's last even or odd sample, 128 at a row's start. Last, each 2x2 block's
/// top-right and bottom-left samples trade places.
///
/// The rows' differences are read on every core, then placed from the top down.
pub(crate) fn decode_v1(data: &[u8], starts: &[u32], w: usize, h: usize) -> Result<Vec<u16>> {
    let starts = starts.get(..h).ok_or_else(|| fault(Fault::Table))?;
    let n = lines::area(w, h).ok_or_else(|| fault(Fault::Size))?;
    let mut out = vec![0u16; n];
    if n == 0 {
        return Ok(out);
    }
    let groups = w.div_ceil(16);
    let mut ups = vec![false; groups * h];
    let bad = out
        .par_chunks_exact_mut(w)
        .zip(ups.par_chunks_exact_mut(groups))
        .zip(starts)
        .enumerate()
        .find_map_first(|(y, ((row, ups), &start))| {
            let coded = data.get(start as usize..).ok_or(Fault::Outside);
            coded.and_then(|c| lines::v1_row(c, y < 2, row, ups)).err()
        });
    if let Some(f) = bad {
        return Err(fault(f));
    }
    for (y, ups) in ups.chunks_exact(groups).enumerate() {
        let (above, rows) = out.split_at_mut(y * w);
        let mut above = above.rchunks_exact(w);
        let above = [(); 2].map(|()| above.next().unwrap_or_default());
        lines::v1_place(above, &mut rows[..w], ups);
    }
    out.par_chunks_exact_mut(2 * w).for_each(|pair| {
        let (top, bottom) = pair.split_at_mut(w);
        let blocks = top.as_chunks_mut::<2>().0.iter_mut();
        for ([_, a], [b, _]) in blocks.zip(bottom.as_chunks_mut::<2>().0) {
            std::mem::swap(a, b);
        }
    });
    Ok(out)
}

/// What a line fault means in a Samsung file.
fn fault(f: Fault) -> Error {
    match f {
        Fault::Table => "Samsung RAW row table is short",
        Fault::Outside => "Samsung RAW row lies outside the file",
        Fault::Short => "Samsung RAW data ends early",
        Fault::Size => return Error::TooLarge("Samsung RAW is too large".into()),
    }
    .into()
}

/// Compression 32772's code for each difference's bit length 0..=12: no table is stored in
/// the file, so these were measured, by fitting codes to LibRaw's output for the NX mini
/// until every sample of the image decoded. As (code, its length in bits).
const V2_CODES: [(u16, u8); 13] = [
    (0b11_0100, 6),
    (0b1_1011, 5),
    (0b1111, 4),
    (0b1100, 4),
    (0b000, 3),
    (0b10, 2),
    (0b01, 2),
    (0b001, 3),
    (0b1110, 4),
    (0b110_1010, 7),
    (0b1101_0110, 8),
    (0b1_1010_1110, 9),
    (0b11_0101_1110, 10),
];

/// Compression 32772: every sample a Huffman-coded difference ([`V2_CODES`], then the
/// difference's bits as lossless JPEG has them), most significant bit first. Each adds to
/// the sample two columns back; a row's first two to the first two of the row two above,
/// zero at the top. That is Pentax's coding under another table, and `pentax` reads it.
pub(crate) fn decode_v2(data: &[u8], w: usize, h: usize) -> Result<Vec<u16>> {
    let lut = lines::v2_lut(&V2_CODES).expect("each code fits its length");
    pentax::coded(data, w, h, &lut, h).map_err(|f| match f {
        RowFault::Code => "Samsung RAW has an invalid code".into(),
        RowFault::Short => fault(Fault::Short),
        RowFault::Size => fault(Fault::Size),
    })
}

/// Compression 32773's stream: a 14-byte header (option bits at byte 9, a starting value
/// at bytes 12-13), then rows in Phase One's bit order, each from the next 16-byte boundary.
/// A row runs in 16-column blocks, even columns then odd (the other way round on odd rows),
/// and blocks past the last whole one are not coded. A block may change the step every 64
/// columns, the predictor and the four bit lengths of its quarters; a difference is scaled
/// by the step and added to the predictor: the previous block's last sample of the colour,
/// or the mean of two of the colour's samples above (`V3_PICKS`). Samples are held to
/// `bits`.
///
/// A row's prediction needs only rows above it: one band is predicted while the next is read, a
/// pass to find where its rows start and then the rows on every core. All is proved in
/// camera/samsung/lines.rs.
pub(crate) fn decode_v3(data: &[u8], w: usize, h: usize, bits: u32) -> Result<Vec<u16>> {
    const BAND: usize = 64;
    let (opt, init, top) = lines::v3_header(data, bits).map_err(fault)?;
    let n = lines::area(w, h).ok_or_else(|| fault(Fault::Size))?;
    let mut out = vec![0u16; n];
    if n == 0 {
        return Ok(out);
    }
    let read = |at: usize, first: usize, (adds, modes): &mut (Vec<i32>, Vec<u8>)| {
        let rows = BAND.min(h.saturating_sub(first));
        let (starts, next) = lines::v3_starts(data, at, opt, w, first, rows)?;
        adds.resize(rows * w, 0);
        modes.resize(rows * w, 0);
        adds.par_chunks_exact_mut(w)
            .zip(modes.par_chunks_exact_mut(w))
            .zip(starts)
            .enumerate()
            .for_each(|(y, ((adds, modes), at))| {
                lines::v3_row(&data[at..], opt, first + y, adds, modes);
            });
        Ok(next)
    };
    let (mut band, mut next) = Default::default();
    let mut at = read(14, 0, &mut band).map_err(fault)?;
    for first in (0..h).step_by(BAND) {
        let (adds, modes) = &band;
        let (after, ()) = rayon::join(
            || read(at, first + BAND, &mut next),
            || lines::v3_place(&mut out, w, first, adds.len() / w, init, top, adds, modes),
        );
        at = after.map_err(fault)?;
        std::mem::swap(&mut band, &mut next);
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    /// Streams for the fuzzer's seeds, with the row starts only v1 has: v1 (16x4), v2
    /// (20x20) and v3 (64x4, 12 bits).
    pub(crate) fn fuzz_strips() -> [(Vec<u8>, Vec<u32>); 3] {
        let stored: Vec<u16> = (0..64).map(|i| 1000 + i * 7).collect();
        let v2: Vec<u16> = (0..400).map(|i| 3000 + i % 20 * 5).collect();
        [
            encode(&stored, 16, 4, &[1, 2, 3]),
            (encode_v2(&v2, 20), vec![]),
            (encode_v3(64, 4, 0, &[5, 9, 2]).0, vec![]),
        ]
    }

    use super::*;

    /// For predictors 0 to 6, the two columns (relative to the sample) whose mean it takes.
    const V3_PICKS: [[isize; 2]; 7] = [[-4, -4], [-2, -2], [-2, 0], [0, 0], [0, 2], [2, 2], [4, 4]];
    use googletest::prelude::*;
    use proptest::prelude::*;

    /// Bits first-first into little-endian 32-bit words, as [`Words`] reads them.
    #[derive(Default)]
    struct Bits(Vec<bool>);

    impl Bits {
        fn put(&mut self, n: u32, v: u32) {
            self.0.extend((0..n).rev().map(|i| v >> i & 1 == 1));
        }

        fn words(mut self) -> Vec<u8> {
            while !self.0.len().is_multiple_of(32) {
                self.0.push(false);
            }
            self.0
                .chunks(32)
                .flat_map(|w| {
                    w.iter()
                        .fold(0u32, |a, &b| a << 1 | u32::from(b))
                        .to_le_bytes()
                })
                .collect()
        }
    }

    /// Code `stored` (samples before the 2x2 swap) as the decoder reads it, choosing each
    /// group's direction and length changes from `choices`. Past the row a last group's
    /// differences are zeros.
    fn encode(stored: &[u16], w: usize, h: usize, choices: &[u8]) -> (Vec<u8>, Vec<u32>) {
        let mut pick = choices.iter().cycle().copied();
        let (mut data, mut starts) = (Vec::new(), Vec::new());
        for row in 0..h {
            starts.push(data.len() as u32);
            let mut bits = Bits::default();
            let mut len = [if row < 2 { 7u32 } else { 4 }; 4];
            for col in (0..w).step_by(16) {
                let up = row >= 2 && pick.next().unwrap() % 2 == 1;
                let diffs: Vec<i32> = (0..16)
                    .map(|c| {
                        if col + c >= w {
                            return 0;
                        }
                        let i = row * w + col + c;
                        let pred = match (up, c % 2 == 0) {
                            (true, true) => stored[i - w],
                            (true, false) => stored[i - 2 * w],
                            _ if col == 0 => 128,
                            (false, true) => stored[row * w + col - 2],
                            (false, false) => stored[row * w + col - 1],
                        };
                        i32::from(stored[i]) - i32::from(pred)
                    })
                    .collect();
                // The signed width each length class needs.
                let need = [0usize, 1, 2, 3].map(|k| {
                    (0..16)
                        .filter(|&c| (c & 1) << 1 | c >> 3 == k)
                        .map(|c| match diffs[c] {
                            0 => 0,
                            d => {
                                33 - d.unsigned_abs().leading_zeros()
                                    - u32::from(d < 0 && d.unsigned_abs().is_power_of_two())
                            }
                        })
                        .max()
                        .unwrap()
                });
                bits.put(1, u32::from(up));
                // All four changes come first, then the new lengths of those that set one.
                let mut fresh = Vec::new();
                for (l, n) in len.iter_mut().zip(need) {
                    let op = match pick.next().unwrap() % 4 {
                        0 if *l >= n && *l <= 15 => 0,
                        1 if *l + 1 >= n && *l < 15 => 1,
                        2 if *l > n => 2,
                        _ => 3,
                    };
                    bits.put(2, op);
                    match op {
                        3 => {
                            *l = (u32::from(pick.next().unwrap() % 3) + n).min(15);
                            fresh.push(*l);
                        }
                        2 => *l -= 1,
                        1 => *l += 1,
                        _ => {}
                    }
                }
                for l in fresh {
                    bits.put(4, l);
                }
                for c in (0..16).step_by(2).chain((1..16).step_by(2)) {
                    let n = len[(c & 1) << 1 | c >> 3];
                    if n > 0 {
                        bits.put(n, diffs[c] as u32 & ((1 << n) - 1));
                    }
                }
            }
            data.extend(bits.words());
        }
        (data, starts)
    }

    proptest! {
        #[test]
        fn rows_round_trip(
            w in 1usize..40,
            h in 1usize..6,
            seed in proptest::collection::vec(0u16..4096, 16),
            choices in proptest::collection::vec(any::<u8>(), 1..40),
        ) {
            let stored: Vec<u16> = (0..w * h)
                .map(|i| seed[i % 16].wrapping_add((i / 16 * 37) as u16) % 4096)
                .collect();
            let (data, starts) = encode(&stored, w, h, &choices);
            let mut want = stored.clone();
            for row in (0..h.saturating_sub(1)).step_by(2) {
                for col in (0..w - 1).step_by(2) {
                    want.swap(row * w + col + 1, (row + 1) * w + col);
                }
            }
            prop_assert_eq!(decode_v1(&data, &starts, w, h).unwrap(), want);
        }
    }

    /// Code samples as compression 32772 does, most significant bit first.
    fn encode_v2(samples: &[u16], w: usize) -> Vec<u8> {
        let mut bits = Vec::new();
        let mut put = |n: u32, v: u32| bits.extend((0..n).rev().map(|i| v >> i & 1 == 1));
        for (i, &v) in samples.iter().enumerate() {
            let (row, col) = (i / w, i % w);
            let pred = match (row < 2, col < 2) {
                (true, true) => 0,
                (false, true) => samples[i - 2 * w],
                _ => samples[i - 2],
            };
            let diff = i32::from(v) - i32::from(pred);
            let cat = 32 - diff.unsigned_abs().leading_zeros();
            let (code, len) = V2_CODES[cat as usize];
            put(u32::from(len), u32::from(code));
            put(
                cat,
                if diff < 0 {
                    (diff + (1 << cat) - 1) as u32
                } else {
                    diff as u32
                },
            );
        }
        bits.chunks(8)
            .map(|b| {
                b.iter()
                    .enumerate()
                    .fold(0u8, |a, (k, &x)| a | u8::from(x) << (7 - k))
            })
            .collect()
    }

    proptest! {
        #[test]
        fn coded_samples_round_trip(
            w in 2usize..12,
            h in 1usize..5,
            seed in proptest::collection::vec(0u16..4096, 1..30),
        ) {
            let samples: Vec<u16> = (0..w * h).map(|i| seed[i % seed.len()]).collect();
            prop_assert_eq!(decode_v2(&encode_v2(&samples, w), w, h).unwrap(), samples);
        }
    }

    #[gtest]
    fn short_v3_streams_are_refused() {
        expect_that!(
            decode_v3(&[0; 13], 16, 1, 12).unwrap_err().to_string(),
            contains_substring("ends early")
        );
        let (data, _) = encode_v3(64, 4, 0, &[5, 9, 2]);
        expect_that!(
            decode_v3(&data[..40], 64, 4, 12).unwrap_err().to_string(),
            contains_substring("ends early")
        );
    }

    #[gtest]
    fn unused_codes_and_short_data_are_refused() {
        // 1101011111 is the one 10-bit code no category has.
        expect_that!(
            decode_v2(&[0b1101_0111, 0b1100_0000], 2, 1)
                .unwrap_err()
                .to_string(),
            contains_substring("invalid code")
        );
        let data = encode_v2(&[3000; 400], 20);
        expect_that!(
            decode_v2(&data[..2], 20, 20).unwrap_err().to_string(),
            contains_substring("ends early")
        );
    }

    /// Code an image as compression 32773, choosing options, steps, predictors, lengths and
    /// differences from `pick`, and return the stream with the samples it decodes to.
    fn encode_v3(w: usize, h: usize, opt: u8, choices: &[u8]) -> (Vec<u8>, Vec<u16>) {
        let mut pick = choices.iter().cycle().map(|&c| u32::from(c));
        let init = 2000i64;
        let mut data = vec![0u8; 16];
        data[9] = opt;
        data[12..14].copy_from_slice(&(init as u16).to_le_bytes());
        let mut out = vec![0u16; w * h];
        for row in 0..h {
            let mut bits = Bits::default();
            let mut step = 0i64;
            let mut mode = 7usize;
            let mut history = [[if row < 2 { 7u32 } else { 4 }; 2]; 3];
            let mut len = [history[0][0]; 4];
            for tab in (0..(w + 1).saturating_sub(16)).step_by(16) {
                if opt & 4 == 0 && tab % 64 == 0 {
                    match pick.next().unwrap() % 4 {
                        1 if step >= 2 => {
                            bits.put(2, 1);
                            step -= 2;
                        }
                        2 => {
                            bits.put(2, 2);
                            step += 2;
                        }
                        3 => {
                            step = i64::from(pick.next().unwrap() % 4);
                            bits.put(2, 3);
                            bits.put(12, step as u32);
                        }
                        _ => bits.put(2, 0),
                    }
                }
                if opt & 2 != 0 {
                    let b = pick.next().unwrap() % 2;
                    bits.put(1, b);
                    mode = if b == 1 { 3 } else { 7 };
                } else if pick.next().unwrap() % 2 == 0 {
                    bits.put(1, 0);
                    mode = (pick.next().unwrap() % 8) as usize;
                    bits.put(3, mode as u32);
                } else {
                    bits.put(1, 1);
                }
                if opt & 1 != 0 || pick.next().unwrap() % 2 == 0 {
                    if opt & 1 == 0 {
                        bits.put(1, 0);
                    }
                    let mut fresh = Vec::new();
                    for (c, slot) in len.iter_mut().enumerate() {
                        let kind = ((row & 1) << 1 | (c & 1)) % 3;
                        let was = history[kind][0];
                        let code = match pick.next().unwrap() % 4 {
                            1 if was < 9 => 1,
                            2 if was > 2 => 2,
                            0 if (2..=9).contains(&was) => 0,
                            _ => 3,
                        };
                        bits.put(2, code);
                        *slot = match code {
                            0 => was,
                            1 => was + 1,
                            2 => was - 1,
                            _ => {
                                let l = 2 + pick.next().unwrap() % 7;
                                fresh.push(l);
                                l
                            }
                        };
                        history[kind] = [history[kind][1], *slot];
                    }
                    for l in fresh {
                        bits.put(4, l);
                    }
                } else if opt & 1 == 0 {
                    bits.put(1, 1);
                }
                for c in 0..16 {
                    let col = tab + ((c & 7) << 1 ^ c >> 3 ^ row & 1);
                    let pred = if mode == 7 || row < 2 {
                        if tab > 0 {
                            i64::from(out[row * w + tab - 2 + (col & 1)])
                        } else {
                            init
                        }
                    } else {
                        let base = if col & 1 == row & 1 {
                            ((row - 1) * w + col + 1 - 2 * (row & 1)) as isize
                        } else {
                            ((row - 2) * w + col) as isize
                        };
                        let [a, b] = V3_PICKS[mode].map(|d| {
                            usize::try_from(base + d)
                                .ok()
                                .and_then(|i| out.get(i))
                                .map_or(0, |&v| i64::from(v))
                        });
                        (a + b + 1) >> 1
                    };
                    // A difference that pulls toward the start value, within its length.
                    let n = len[c >> 2];
                    let half = 1i64 << (n - 1);
                    let scale = step * 2 + 1;
                    let noise = i64::from(pick.next().unwrap() % 3) - 1;
                    let d = ((init - pred) / scale + noise).clamp(-half, half - 1);
                    bits.put(n, (d & ((1 << n) - 1)) as u32);
                    out[row * w + col] = (pred + d * scale + step) as u16;
                }
            }
            data.extend(bits.words());
            data.resize(data.len().next_multiple_of(16), 0);
        }
        (data, out)
    }

    proptest! {
        #[test]
        fn blocks_round_trip(
            blocks in 1usize..6,
            extra in 0usize..3,
            h in 1usize..6,
            opt in 0u8..8,
            choices in proptest::collection::vec(any::<u8>(), 1..64),
        ) {
            let w = blocks * 16 + extra;
            let (data, want) = encode_v3(w, h, opt, &choices);
            prop_assert_eq!(decode_v3(&data, w, h, 12).unwrap(), want);
        }
    }

    #[gtest]
    fn damaged_tables_and_rows_are_refused() {
        let (data, starts) = encode(&[500; 64], 16, 4, &[0]);
        expect_that!(
            decode_v1(&data, &starts[..3], 16, 4)
                .unwrap_err()
                .to_string(),
            contains_substring("table is short")
        );
        expect_that!(
            decode_v1(&data, &[0, 0, 0, 99_999], 16, 4)
                .unwrap_err()
                .to_string(),
            contains_substring("outside")
        );
        expect_that!(
            decode_v1(&data[..4], &starts, 16, 4)
                .unwrap_err()
                .to_string(),
            contains_substring("ends early")
        );
    }
}
