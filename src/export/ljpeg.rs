//! Lossless JPEG (ITU-T T.81, process 14) for a DNG's tiles: each sample less the one before it of
//! its component, which is the predictor every reader of DNG knows, by Huffman codes made for the
//! tile.

/// How many bits a difference takes: none to 16.
const SIZES: usize = 17;

/// A code for each size: its bits, and how many.
type Codes = [(u32, u32); SIZES];

/// The codes for sizes that occur `counts` times, and the table's segment, as T.81's annex K.2 makes
/// them: none longer than 16 bits, and none of ones alone.
fn table(counts: &[u32; SIZES]) -> (Codes, Vec<u8>) {
    // The last is a size nobody uses, for the code of ones alone to be its.
    let mut weights = [0u64; SIZES + 1];
    weights
        .iter_mut()
        .zip(counts)
        .for_each(|(w, &n)| *w = n.into());
    weights[SIZES] = 1;
    let mut lengths = [0usize; SIZES + 1];
    // Which sizes are under the same branch as each.
    let mut under: Vec<Vec<usize>> = (0..=SIZES).map(|i| vec![i]).collect();
    loop {
        let least = |but: Option<usize>| {
            let left = (0..=SIZES).filter(|&i| weights[i] > 0 && Some(i) != but);
            // Of equals the later, so that the unused one is deepest.
            left.min_by_key(|&i| (weights[i], usize::MAX - i))
        };
        let Some(a) = least(None) else { break };
        let Some(b) = least(Some(a)) else { break };
        weights[b] += std::mem::take(&mut weights[a]);
        let moved = std::mem::take(&mut under[a]);
        under[b].extend(moved);
        under[b].iter().for_each(|&i| lengths[i] += 1);
    }
    let mut bits = [0u8; SIZES + 1];
    lengths.iter().for_each(|&n| bits[n] += 1);
    if bits[17] > 0 {
        // So many sizes have codes of 17 bits only with one code of each length before them. The
        // annex's way with that pair: one takes their branch, the other a new one off 15 bits.
        (bits[15], bits[16]) = (0, 4);
    }
    let last = (1..17).rev().find(|&i| bits[i] > 0).unwrap_or(1);
    bits[last] -= 1;

    let mut order: Vec<usize> = (0..SIZES).filter(|&i| counts[i] > 0).collect();
    order.sort_by_key(|&i| (lengths[i], i));
    let mut codes = [(0, 0); SIZES];
    let (mut code, mut next) = (0, order.iter());
    for (length, &count) in (1..17).zip(&bits[1..]) {
        for _ in 0..count {
            if let Some(&size) = next.next() {
                codes[size] = (code, length);
            }
            code += 1;
        }
        code <<= 1;
    }
    let mut out = vec![0];
    out.extend(&bits[1..17]);
    out.extend(order.iter().map(|&i| i as u8));
    (codes, out)
}

fn segment(out: &mut Vec<u8>, marker: u8, body: &[u8]) {
    out.extend([0xFF, marker]);
    out.extend((body.len() as u16 + 2).to_be_bytes());
    out.extend(body);
}

/// The 16-bit `samples` in rows of `width`, `parts` components side by side, which divide it.
pub(super) fn encode(samples: &[u16], width: usize, parts: usize) -> Vec<u8> {
    let height = samples.len() / width;
    let mut differences = Vec::with_capacity(samples.len());
    let mut counts = [0; SIZES];
    for (y, row) in samples.chunks(width).enumerate() {
        for (x, &v) in row.iter().enumerate() {
            let before = match (x < parts, y) {
                (false, _) => row[x - parts],
                (true, 0) => 1 << 15,
                (true, _) => samples[(y - 1) * width + x],
            };
            let d = v.wrapping_sub(before) as i16;
            differences.push(d);
            counts[size(d) as usize] += 1;
        }
    }
    let (codes, table) = table(&counts);

    let mut out = Vec::with_capacity(samples.len());
    out.extend([0xFF, 0xD8]);
    let [high, low] = (height as u16).to_be_bytes();
    let [wide, narrow] = ((width / parts) as u16).to_be_bytes();
    let mut frame = vec![16, high, low, wide, narrow, parts as u8];
    let mut scan = vec![parts as u8];
    for i in 0..parts as u8 {
        frame.extend([i, 0x11, 0]);
        scan.extend([i, 0]);
    }
    scan.extend([1, 0, 0]);
    segment(&mut out, 0xC3, &frame);
    segment(&mut out, 0xC4, &table);
    segment(&mut out, 0xDA, &scan);
    let (mut held, mut n) = (0u64, 0);
    let mut put = |out: &mut Vec<u8>, bits: u32, count: u32| {
        held = held << count | u64::from(bits);
        n += count;
        while n >= 8 {
            n -= 8;
            let byte = (held >> n) as u8;
            out.push(byte);
            if byte == 0xFF {
                out.push(0);
            }
        }
    };
    for d in differences {
        let size = size(d);
        let (code, length) = codes[size as usize];
        // -32768 is told by its size alone.
        let extra = if size == 16 { 0 } else { size };
        let bits = i32::from(d) - i32::from(d < 0);
        let bits = bits as u32 & ((1 << extra) - 1);
        put(&mut out, code << extra | bits, length + extra);
    }
    // The last byte is filled with ones.
    put(&mut out, 0x7F, 7);
    out.extend([0xFF, 0xD9]);
    out
}

/// The bits a difference takes.
fn size(d: i16) -> u32 {
    u16::BITS - d.unsigned_abs().leading_zeros()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codecs::jpeg::decode_lossless;
    use googletest::prelude::*;
    use proptest::prelude::*;

    fn back(jpeg: &[u8]) -> Vec<u16> {
        decode_lossless(jpeg, 0..=usize::MAX, false).unwrap()
    }

    /// Each size more often than all before it together: the rarest codes would be 17 bits long
    /// without a limit.
    #[gtest]
    fn no_code_is_too_long_or_ones_alone() {
        let counts = std::array::from_fn(|i| 3u32.pow(i as u32));
        let (codes, segment) = table(&counts);
        expect_that!(codes[0].1, eq(16));
        // The most often used is as short as can be.
        expect_that!(codes[16].1, eq(1));
        let mut room = 1 << 16;
        for (code, length) in codes {
            expect_that!(length, all![ge(1), le(16)]);
            expect_that!(code + 1, lt(1 << length));
            room -= 1 << (16 - length);
        }
        expect_that!(room, ge(1));
        expect_that!(segment, len(eq(17 + SIZES)));
        for (i, a) in codes.iter().enumerate() {
            for b in &codes[..i] {
                let short = a.1.min(b.1);
                expect_that!(a.0 >> (a.1 - short), not(eq(b.0 >> (b.1 - short))));
            }
        }
    }

    proptest! {
        #[test]
        fn samples_come_back(
            parts in 1..=4usize,
            columns in 1..9usize,
            rows in 1..9usize,
            kind in 0..3usize,
            seed in any::<u32>(),
        ) {
            let width = parts * columns;
            let noise = crate::codecs::jpeg::tests::pseudo_random(width * rows + 1, u16::MAX);
            let samples: Vec<u16> = (0..width * rows)
                .map(|i| match kind {
                    0 => 700,
                    1 => noise[i].wrapping_add(seed as u16),
                    // Differences of just -32768 among them.
                    _ => [0, 0x8000, 1, 0xFFFF][noise[i] as usize % 4],
                })
                .collect();
            prop_assert_eq!(back(&encode(&samples, width, parts)), samples);
        }
    }
}
