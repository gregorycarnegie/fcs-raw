//! Kodak's RADC (compression 32867), the lossy coding of the DC40 and DC50. Four rows of the
//! sensor at a time come as three components, green and two of colour, each at half the
//! sensor's width and scaled by its own gain. A component is coded two lines at a time, from
//! the right, in cells of two by two: predicted from the line above and the site to the
//! right, or that and a correction, or outright.
//!
//! Written for fcs-raw from `kodak_radc_load_raw` of dcraw 9.28 (Dave Coffin, copyright
//! 1997-2018, <https://www.dechifro.org/dcraw/>), whose terms leave everything but its Foveon
//! code "free for all uses". The codes, the scaling and the tone curve's points are its.

use crate::Result;
use crate::bits::msb::Bits;

/// The one sensor both cameras have, whatever size their tags say (756x504 on the DC50).
pub(crate) const WIDTH: usize = 768;
pub(crate) const HEIGHT: usize = 512;
/// The top of the tone curve.
pub(crate) const WHITE: f32 = 16383.0;

/// A component's sites to a line.
const HALF: usize = WIDTH / 2;

/// Prefix codes as their lengths and symbols, in the order of the codes, one table after
/// another: a table ends where its codes have used up every bit pattern. Tables 0 to 8 say
/// how a cell is coded, the table being the last cell's own answer; 9 how many cells are
/// left as predicted; 10 a correction to a whole cell, and 11 to 17 one to each site.
#[rustfmt::skip]
const CODES: &[(u32, i8)] = &[
    (1, 1), (2, 3), (3, 4), (4, 2), (5, 7), (6, 5), (7, 6), (7, 8),
    (1, 0), (2, 1), (3, 3), (4, 4), (5, 2), (6, 7), (7, 6), (8, 5), (8, 8),
    (2, 1), (2, 3), (3, 0), (3, 2), (3, 4), (4, 6), (5, 5), (6, 7), (6, 8),
    (2, 0), (2, 1), (2, 3), (3, 2), (4, 4), (5, 6), (6, 7), (7, 5), (7, 8),
    (2, 1), (2, 4), (3, 0), (3, 2), (3, 3), (4, 7), (5, 5), (6, 6), (6, 8),
    (2, 3), (3, 1), (3, 2), (3, 4), (3, 5), (3, 6), (4, 7), (5, 0), (5, 8),
    (2, 3), (2, 6), (3, 0), (3, 1), (4, 4), (4, 5), (4, 7), (5, 2), (5, 8),
    (2, 4), (2, 7), (3, 3), (3, 6), (4, 1), (4, 2), (4, 5), (5, 0), (5, 8),
    (2, 6), (3, 1), (3, 3), (3, 5), (3, 7), (3, 8), (4, 0), (5, 2), (5, 4),
    (2, 0), (2, 1), (3, 2), (3, 3), (4, 4), (4, 5), (5, 6), (5, 7), (4, 8),
    (1, 0), (2, 2), (2, -2),
    (1, -3), (1, 3),
    (2, -17), (2, -5), (2, 5), (2, 17),
    (2, -7), (2, 2), (2, 9), (2, 18),
    (2, -18), (2, -9), (2, -2), (2, 7),
    (2, -28), (2, 28), (3, -49), (3, -9), (3, 9), (4, 49), (5, -79), (5, 79),
    (2, -1), (2, 13), (2, 26), (3, 39), (4, -16), (5, 55), (6, -37), (6, 76),
    (2, -26), (2, -13), (2, 1), (3, -39), (4, 16), (5, -55), (6, -76), (6, 37),
];
/// How many cells a run leaves as predicted.
const RUN: usize = 9;
/// A correction to a whole cell.
const NUDGE: usize = 10;

/// What a cell's symbol says when it is not the table of its corrections.
const PREDICTED: usize = 0;
const OUTRIGHT: usize = 8;

/// The coded bits, and for each table the length and symbol of the code every byte begins with.
struct Reader<'a> {
    bits: Bits<'a>,
    tables: Vec<(u32, i8)>,
    /// The low bits an outright value lacks.
    dropped: u32,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], dropped: u32) -> Self {
        let every_byte = |&(len, symbol)| std::iter::repeat_n((len, symbol), 256usize >> len);
        Reader {
            bits: Bits::new(data),
            tables: CODES.iter().flat_map(every_byte).collect(),
            dropped,
        }
    }

    fn symbol(&mut self, table: usize) -> i32 {
        let next = usize::from(self.bits.peek16() >> 8);
        let (len, symbol) = self.tables[table * 256 + next];
        self.bits.consume(len);
        symbol.into()
    }

    /// A value given outright, the middle of those its bits leave open.
    fn outright(&mut self) -> i32 {
        let high = self.bits.take(8 - self.dropped);
        ((high << 1 | 1) << (self.dropped - 1)) as i32
    }
}

/// One component. Every line has a site more than the sensor, to predict the last from.
struct Component {
    green: bool,
    gain: i32,
    /// The line above the pair, at the pair's gain.
    above: [i32; HALF + 1],
    pair: [[i32; HALF + 1]; 2],
}

impl Component {
    fn new(green: bool) -> Self {
        Component {
            green,
            gain: 16,
            above: [2048; HALF + 1],
            pair: [[0; HALF + 1]; 2],
        }
    }

    /// Take `gain` for the lines to come, and put the line above them on its scale.
    fn rescale(&mut self, gain: i32) {
        let ratio = ((0x100_0000 / self.gain + 0x7ff) >> 12) * gain;
        // Two bits fewer for a great ratio, as the camera's 32-bit sums had it.
        let shift = if ratio > 65564 { 10 } else { 12 };
        let (ratio, half) = (ratio << (12 - shift), (1 << (shift - 1)) - 1);
        for v in &mut self.above {
            *v = short(v.wrapping_mul(ratio).wrapping_add(half) >> shift);
        }
        self.gain = gain;
    }

    /// What the sites above and to the right suggest for column `x` of `line`.
    fn predicted(&self, line: usize, x: usize) -> i32 {
        let above = if line == 0 {
            &self.above
        } else {
            &self.pair[0]
        };
        let right = self.pair[line][x + 1];
        if self.green {
            (above[x + 1] + 2 * above[x] + right) / 4
        } else {
            (above[x] + right) / 2
        }
    }

    /// Set the cell at `col`, each site by `value` from what is predicted for it.
    fn cell(&mut self, col: usize, mut value: impl FnMut(i32) -> i32) {
        for line in 0..2 {
            for x in [col + 1, col] {
                self.pair[line][x] = short(value(self.predicted(line, x)));
            }
        }
    }

    /// Read the next two lines.
    fn read_pair(&mut self, reader: &mut Reader) {
        for line in &mut self.pair {
            line[HALF] = self.gain << 7;
        }
        let gain = self.gain;
        let (mut table, mut col) = (1, HALF);
        while col > 0 {
            table = reader.symbol(table) as usize;
            match table {
                PREDICTED => col = self.read_run(reader, col),
                OUTRIGHT => {
                    col -= 2;
                    self.cell(col, |_| reader.outright() * gain);
                }
                _ => {
                    col -= 2;
                    self.cell(col, |near| reader.symbol(table + NUDGE) * 16 + near);
                }
            }
        }
    }

    /// Cells left as predicted, every second one of a run corrected as a whole: from `col`
    /// leftwards, to the column returned. A run of nine is eight, and another run.
    fn read_run(&mut self, reader: &mut Reader, mut col: usize) -> usize {
        loop {
            // The last cell needs no count.
            let run = if col > 2 { reader.symbol(RUN) + 1 } else { 1 };
            for cell in 0..run.min(8) {
                if col == 0 {
                    break;
                }
                col -= 2;
                self.cell(col, |near| near);
                if cell % 2 == 1 {
                    let nudge = reader.symbol(NUDGE) * 16;
                    for line in &mut self.pair {
                        for v in &mut line[col..col + 2] {
                            *v = short(*v + nudge);
                        }
                    }
                }
            }
            if run != 9 {
                return col;
            }
        }
    }

    /// The level of a site of the pair, off the gain's scale.
    fn level(&self, line: usize, x: usize) -> u16 {
        (self.pair[line][x] * 16 / self.gain).clamp(0, 65535) as u16
    }

    /// The pair's second line becomes the line above. Green's sites lie half a site further
    /// on in each line than in the one before, its first keeping the value it had.
    fn advance(&mut self) {
        let last = &self.pair[1];
        if self.green {
            self.above[1..].copy_from_slice(&last[..HALF]);
        } else {
            self.above = *last;
        }
    }
}

/// The camera kept these in 16 bits.
fn short(v: i32) -> i32 {
    i32::from(v as i16)
}

/// The sensor's samples, `WIDTH` by `HEIGHT`, green where row and column are both even or
/// both odd. `rate` is the file's CompressedBitsPerPixel, 2.43 at the finest setting.
pub(crate) fn decode(data: &[u8], rate: Option<f64>) -> Result<Vec<u16>> {
    let finest = rate.is_some_and(|r| (r * 100.0).round() == 243.0);
    let mut reader = Reader::new(data, if finest { 2 } else { 3 });
    let mut components = [true, false, false].map(Component::new);
    let mut out = vec![0u16; WIDTH * HEIGHT];
    for band in out.as_chunks_mut::<{ 4 * WIDTH }>().0 {
        let gains = [(); 3].map(|()| reader.bits.take(6) as i32);
        if gains.contains(&0) {
            return Err("Kodak RADC data has a gain of zero".into());
        }
        for (c, (component, gain)) in components.iter_mut().zip(gains).enumerate() {
            component.rescale(gain);
            // Green has two pairs of lines to a band, the colours one, on every second row.
            for pair in 0..if c == 0 { 2 } else { 1 } {
                component.read_pair(&mut reader);
                for line in 0..2 {
                    let (row, first) = match c {
                        0 => (pair * 2 + line, line),
                        _ => (line * 2 + c - 1, 2 - c),
                    };
                    let sites = band[row * WIDTH..][..WIDTH][first..].iter_mut().step_by(2);
                    for (x, v) in sites.enumerate() {
                        *v = component.level(line, x);
                    }
                }
                component.advance();
            }
        }
        if reader.bits.overran() {
            return Err("Kodak RADC data ends early".into());
        }
        band.as_chunks_mut::<WIDTH>()
            .0
            .iter_mut()
            .enumerate()
            .for_each(|(y, row)| undo_difference(row, 1 - y % 2));
    }
    out.iter_mut().for_each(|v| *v = tone(*v));
    Ok(out)
}

/// The colours, every second site of `row` from `first`, are kept as half their difference
/// from the greens beside them, over 2048.
fn undo_difference(row: &mut [u16; WIDTH], first: usize) {
    for x in (first..WIDTH).step_by(2) {
        let left = if x == 0 { 1 } else { x - 1 };
        let right = if x + 1 < WIDTH { x + 1 } else { x - 1 };
        let green = (i32::from(row[left]) + i32::from(row[right])) / 2;
        row[x] = ((i32::from(row[x]) - 2048) * 2 + green).clamp(0, 65535) as u16;
    }
}

/// The coded level as linear light, by straight lines between five points.
fn tone(v: u16) -> u16 {
    const POINTS: [(u32, u32); 6] = [
        (0, 0),
        (1280, 1344),
        (2320, 3616),
        (3328, 8000),
        (4095, 16383),
        (65535, 16383),
    ];
    let v = u32::from(v);
    let at = POINTS[1..5].iter().filter(|p| v > p.0).count();
    let ((x0, y0), (x1, y1)) = (POINTS[at], POINTS[at + 1]);
    let (rise, run) = (y1 - y0, x1 - x0);
    (y0 + ((v - x0) * rise * 2 + run) / (run * 2)) as u16
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use googletest::prelude::*;
    use rstest::rstest;

    /// `codes` over and over, a digit a bit, for `times` bands.
    fn bands(codes: &str, times: usize) -> Vec<u8> {
        let bits: Vec<u8> = codes.bytes().filter(|b| *b != b' ').collect();
        let bits: Vec<u8> = bits.repeat(times).iter().map(|b| b - b'0').collect();
        let byte = |b: &[u8]| (0..8).fold(0, |v, i| v << 1 | b.get(i).unwrap_or(&0));
        bits.chunks(8).map(byte).collect()
    }

    /// A band at a gain of 16 whose every cell is as predicted: a pair of lines is 24 runs
    /// of nine, each with four corrections of nothing.
    fn flat_band() -> String {
        let pair = format!("0 {}", "1111 0000 ".repeat(24));
        format!("{} {}", "010000".repeat(3), pair.repeat(4))
    }

    /// A whole sensor at the middle level, 2048.
    pub(crate) fn flat_stream() -> Vec<u8> {
        bands(&flat_band(), HEIGHT / 4)
    }

    #[gtest]
    fn a_stream_of_predictions_alone_is_flat_and_uses_every_byte() {
        let stream = flat_stream();
        expect_that!(stream.len(), eq(12_640));
        let samples = decode(&stream, None).unwrap();
        expect_that!(samples.len(), eq(WIDTH * HEIGHT));
        expect_true!(samples.iter().all(|&v| v == 3022));
        let short = decode(&stream[..12_639], None).err();
        expect_that!(
            short.map(|e| e.to_string()),
            some(contains_substring("ends early"))
        );
    }

    /// Bits at random take every kind of cell, gain and correction. The sums are of what
    /// dcraw 9.28's own function, compiled from its source, makes of the same bytes.
    #[rstest]
    #[case(Some(2.43), 1369, 0x6b20_8d9f_8531_0d2c)]
    #[case(Some(2.43), 1659, 0x1cfb_3940_d8b0_dcf1)]
    #[case(Some(1.52), 1044, 0xc06c_908f_0633_f0c4)]
    #[case(None, 1077, 0x1cf0_f45b_ad5c_3e84)]
    fn random_streams_decode_as_dcraw_decodes_them(
        #[case] rate: Option<f64>,
        #[case] seed: u32,
        #[case] expected: u64,
    ) {
        let mut x = seed;
        let stream: Vec<u8> = (0..72_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 24) as u8
            })
            .collect();
        let sum = decode(&stream, rate)
            .unwrap()
            .iter()
            .fold(0xcbf2_9ce4_8422_2325, |sum: u64, &v| {
                (sum ^ u64::from(v)).wrapping_mul(0x100_0000_01b3)
            });
        assert_eq!(sum, expected);
    }

    /// dcraw divides by the gain before; a gain of zero has no meaning.
    #[rstest]
    #[case::green(0)]
    #[case::first_colour(1)]
    #[case::second_colour(2)]
    fn a_gain_of_zero_is_refused(#[case] at: usize) {
        let mut band = flat_band();
        band.replace_range(at * 6..at * 6 + 6, "000000");
        let error = decode(&bands(&band, HEIGHT / 4), None).unwrap_err();
        assert!(error.to_string().contains("gain of zero"), "{error}");
    }

    /// What lets a symbol index the tables unchecked: every table answers all 256 bytes, and
    /// a cell's own answer names one of the first nine.
    #[gtest]
    fn every_table_is_full_and_every_cell_symbol_names_one() {
        let tables = Reader::new(&[], 3).tables;
        expect_that!(tables.len(), eq(18 * 256));
        let mut filled = 0;
        for (len, _) in CODES {
            // No code straddles two tables.
            let size = 256 >> len;
            expect_that!(filled % 256 + size, le(256));
            filled += size;
        }
        expect_true!(tables[..9 * 256].iter().all(|t| (0..=8).contains(&t.1)));
        expect_true!(tables[9 * 256..10 * 256].iter().all(|t| t.1 >= 0));
    }

    /// Levels past 16 bits are white, where dcraw wraps them round to dark.
    #[gtest]
    fn a_level_past_16_bits_is_the_most_there_is() {
        let mut component = Component::new(true);
        component.gain = 1;
        component.pair[1][7] = 32767;
        component.pair[0][7] = -1;
        expect_that!(component.level(1, 7), eq(65535));
        expect_that!(component.level(0, 7), eq(0));
        let mut row = [65535; WIDTH];
        undo_difference(&mut row, 1);
        expect_that!(row[1], eq(65535));
    }

    #[rstest]
    #[case(0, 0)]
    #[case(1280, 1344)]
    #[case(2320, 3616)]
    #[case(3328, 8000)]
    #[case(4095, 16383)]
    #[case(4096, 16383)]
    #[case(65535, 16383)]
    #[case::between(640, 672)]
    #[case::rounded(1281, 1346)]
    fn the_tone_curve_meets_its_points(#[case] level: u16, #[case] light: u16) {
        assert_eq!(tone(level), light);
    }
}
