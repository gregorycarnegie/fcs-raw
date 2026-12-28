//! A DNG's gain tables (ProfileGainTableMap and ProfileGainTableMap2): how phones store the
//! local tone mapping of their pictures. Each place of a grid over the image has a table of
//! gains, looked up by how bright a pixel is.

use crate::tiff::{Ifd, Tiff};

pub(crate) const PROFILE_GAIN_TABLE_MAP: u16 = 52525;
const PROFILE_GAIN_TABLE_MAP_2: u16 = 52544;

/// The gains refused beyond: a Pixel 8 Pro's map has 790,000.
const MAX_GAINS: usize = 1 << 24;

/// Spatially varying gains that depend on a pixel's brightness, in linear ProPhoto RGB after
/// the baseline exposure.
#[derive(Clone, Debug, PartialEq)]
pub struct GainTableMap {
    /// The grid's rows and columns, then the gains in each place's table.
    points: [usize; 3],
    /// Down, then across, as fractions of the image's height and width.
    spacing: [f64; 2],
    origin: [f64; 2],
    /// Of red, green, blue and the least and most of them, to make up the brightness.
    weights: [f32; 5],
    gamma: f32,
    gains: Vec<f32>,
}

/// The map of the first of `directories` with one, version 2 before version 1. One that is
/// damaged counts for nothing: it is a look, not the image.
pub(super) fn read(tiff: &Tiff, directories: &[&Ifd]) -> Option<GainTableMap> {
    let find = |tag, parse: fn(&[u8], bool) -> Option<GainTableMap>| {
        directories.iter().find_map(|ifd| {
            let bytes = tiff.bytes_of(ifd, tag).ok()??;
            // The file's byte order is not said to be the map's, but is in every one seen.
            parse(bytes, tiff.little).or_else(|| parse(bytes, !tiff.little))
        })
    };
    find(PROFILE_GAIN_TABLE_MAP_2, |bytes, little| {
        parse(bytes, little, true)
    })
    .or_else(|| {
        find(PROFILE_GAIN_TABLE_MAP, |bytes, little| {
            parse(bytes, little, false)
        })
    })
}

fn parse(bytes: &[u8], little: bool, second: bool) -> Option<GainTableMap> {
    let mut at = 0;
    let mut take = |n: usize| {
        let b = bytes.get(at..at + n)?;
        at += n;
        // The value's bits, whatever its width.
        let push = |v: u64, b: &u8| v << 8 | u64::from(*b);
        Some(match little {
            true => b.iter().rev().fold(0, push),
            false => b.iter().fold(0, push),
        })
    };
    let float = |v: u64| f32::from_bits(v as u32);
    let (rows, columns) = (take(4)? as usize, take(4)? as usize);
    let mut grid = [0.0; 4];
    for v in &mut grid {
        *v = f64::from_bits(take(8)?);
    }
    let count = take(4)? as usize;
    let mut weights = [0.0; 5];
    for v in &mut weights {
        *v = float(take(4)?);
    }
    let n = rows.checked_mul(columns)?.checked_mul(count)?;
    if n == 0 || n > MAX_GAINS {
        return None;
    }
    let (kind, gamma, least, most) = match second {
        true => (take(4)?, float(take(4)?), float(take(4)?), float(take(4)?)),
        false => (3, 1.0, 0.0, 1.0),
    };
    let width = [1, 2, 2, 4].get(kind as usize).copied()?;
    if bytes.len() < (if second { 80 } else { 64 }) + n * width {
        return None;
    }
    let mut gains = Vec::with_capacity(n);
    for _ in 0..n {
        let v = take(width)?;
        gains.push(match kind {
            0 => least + (most - least) * v as f32 / 255.0,
            1 => least + (most - least) * v as f32 / 65535.0,
            2 => half(v as u16),
            _ => float(v),
        });
    }
    let map = GainTableMap {
        points: [rows, columns, count],
        spacing: [grid[0], grid[1]],
        origin: [grid[2], grid[3]],
        weights,
        gamma,
        gains,
    };
    let usable = grid.iter().all(|v| v.is_finite())
        && weights.iter().all(|v| v.is_finite())
        && (0.125..=8.0).contains(&gamma)
        && map.gains.iter().all(|g| (0.0..1e6).contains(g));
    usable.then_some(map)
}

impl GainTableMap {
    /// The tag that holds it and its value, little-endian.
    pub(super) fn written(&self) -> (u16, Vec<u8>) {
        let mut out = Vec::with_capacity(80 + self.gains.len() * 4);
        out.extend((self.points[0] as u32).to_le_bytes());
        out.extend((self.points[1] as u32).to_le_bytes());
        let grid = self.spacing.iter().chain(&self.origin);
        out.extend(grid.flat_map(|v| v.to_le_bytes()));
        out.extend((self.points[2] as u32).to_le_bytes());
        out.extend(self.weights.iter().flat_map(|v| v.to_le_bytes()));
        let plain = self.gamma == 1.0;
        if !plain {
            // Of 32-bit floats; the least and most are for whole numbers.
            out.extend(3u32.to_le_bytes());
            out.extend([self.gamma, 0.0, 1.0].iter().flat_map(|v| v.to_le_bytes()));
        }
        out.extend(self.gains.iter().flat_map(|v| v.to_le_bytes()));
        match plain {
            true => (PROFILE_GAIN_TABLE_MAP, out),
            false => (PROFILE_GAIN_TABLE_MAP_2, out),
        }
    }
}

/// An IEEE half float.
fn half(v: u16) -> f32 {
    let (e, m) = (i32::from(v >> 10 & 31), f32::from(v & 1023) / 1024.0);
    let size = match e {
        0 => m * 2f32.powi(-14),
        31 => f32::NAN,
        e => (1.0 + m) * 2f32.powi(e - 15),
    };
    if v >> 15 == 1 { -size } else { size }
}

impl GainTableMap {
    /// The gain of linear ProPhoto `rgb`, exposed at the baseline, at `down` and `across` the
    /// active area as fractions of its height and width.
    pub(crate) fn gain(&self, down: f32, across: f32, rgb: [f32; 3]) -> f32 {
        let [rows, columns, count] = self.points;
        let along = |at: f32, k: usize, points: usize| {
            let f = match self.spacing[k] > 0.0 {
                true => ((f64::from(at) - self.origin[k]) / self.spacing[k]) as f32,
                false => 0.0,
            };
            let f = f.clamp(0.0, (points - 1) as f32);
            let i = f as usize;
            (i, (i + 1).min(points - 1), f - i as f32)
        };
        let (v0, v1, fv) = along(down, 0, rows);
        let (h0, h1, fh) = along(across, 1, columns);
        let [r, g, b] = rgb;
        let w = &self.weights;
        let bright =
            r * w[0] + g * w[1] + b * w[2] + r.min(g).min(b) * w[3] + r.max(g).max(b) * w[4];
        let bright = bright.clamp(0.0, 1.0);
        let bright = match self.gamma == 1.0 {
            true => bright,
            false => bright.powf(self.gamma),
        };
        // Not `count - 1`: the specification says so.
        let n = (bright * count as f32).min((count - 1) as f32);
        let (n0, fnn) = (n as usize, n - n as usize as f32);
        let n1 = (n0 + 1).min(count - 1);
        let table = |v: usize, h: usize| {
            let table = &self.gains[(v * columns + h) * count..][..count];
            table[n0] + (table[n1] - table[n0]) * fnn
        };
        let above = table(v0, h0) + (table(v0, h1) - table(v0, h0)) * fh;
        let below = table(v1, h0) + (table(v1, h1) - table(v1, h0)) * fh;
        above + (below - above) * fv
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::dng::tests::{Field, build, image_fields};
    use googletest::prelude::*;
    use rstest::rstest;

    fn header(points: [u32; 3], weights: [f32; 5]) -> Vec<u8> {
        let mut b: Vec<u8> = points[..2].iter().flat_map(|v| v.to_le_bytes()).collect();
        // One place at a quarter and one at three quarters each way.
        b.extend(
            [0.5f64, 0.5, 0.25, 0.25]
                .iter()
                .flat_map(|v| v.to_le_bytes()),
        );
        b.extend(points[2].to_le_bytes());
        b.extend(weights.iter().flat_map(|v| v.to_le_bytes()));
        b
    }

    fn floats(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[gtest]
    fn gains_vary_with_place_and_brightness() {
        let gains = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let bytes = [header([2, 2, 2], [0.0, 1.0, 0.0, 0.0, 0.0]), floats(&gains)].concat();
        let map = parse(&bytes, true, false).unwrap();
        // On the first place, by green: half of white is the second gain already.
        expect_that!(map.gain(0.25, 0.25, [9.0, 0.0, 9.0]), near(1.0, 1e-6));
        expect_that!(map.gain(0.25, 0.25, [0.0, 0.25, 0.0]), near(1.5, 1e-6));
        expect_that!(map.gain(0.0, 0.0, [0.0, 0.5, 0.0]), near(2.0, 1e-6));
        expect_that!(map.gain(1.0, 1.0, [0.0, 7.0, 0.0]), near(8.0, 1e-6));
        // Halfway between all four.
        expect_that!(map.gain(0.5, 0.5, [0.0; 3]), near(4.0, 1e-6));
        // Cut short, it is none; in the other byte order, nonsense.
        expect_that!(parse(&bytes[..bytes.len() - 1], true, false), none());
        expect_that!(parse(&bytes, false, false), none());
    }

    #[rstest]
    #[case::bytes(0, vec![0, 255])]
    #[case::words(1, vec![0, 0, 255, 255])]
    #[case::halves(2, vec![0x00, 0x38, 0x00, 0x42])]
    #[case::singles(3, floats(&[0.5, 3.0]))]
    fn version_2_stores_gains_four_ways(#[case] kind: u32, #[case] stored: Vec<u8>) {
        let head = header([1, 1, 2], [0.0, 0.0, 0.0, 0.0, 1.0]);
        let more = [kind.to_le_bytes().to_vec(), floats(&[2.0, 0.5, 3.0])].concat();
        let map = parse(&[head, more, stored].concat(), true, true).unwrap();
        assert_that!(map.gains, elements_are![eq(&0.5), eq(&3.0)]);
        // A gamma of 2 takes half of white to a quarter: halfway to the second gain.
        assert_that!(map.gain(0.5, 0.5, [0.5; 3]), near(1.75, 1e-6));
    }

    #[gtest]
    fn version_2_comes_before_version_1() {
        let one = [header([1, 1, 1], [1.0; 5]), floats(&[1.0])].concat();
        let head = header([1, 1, 1], [1.0; 5]);
        let two = [
            head,
            3u32.to_le_bytes().to_vec(),
            floats(&[1.0, 0.0, 1.0, 2.0]),
        ]
        .concat();
        let field = |tag, bytes: &[u8]| Field(tag, 7, bytes.iter().map(|&b| b.into()).collect());
        let gains = |extra: Vec<Field>| {
            let mut fields = image_fields(1, 1, 8, 1, 34892, 1);
            fields.extend(extra);
            let file = build(fields, &[vec![1]], false, true);
            let tiff = Tiff::new(&file).unwrap();
            let ifd = tiff.ifd(tiff.first_ifd).unwrap();
            read(&tiff, &[&ifd]).map(|map| map.gains[0])
        };
        let (one, two) = (
            field(PROFILE_GAIN_TABLE_MAP, &one),
            field(PROFILE_GAIN_TABLE_MAP_2, &two),
        );
        expect_that!(gains(vec![one.clone(), two.clone()]), some(eq(2.0)));
        expect_that!(gains(vec![one]), some(eq(1.0)));
        expect_that!(gains(vec![]), none());
    }

    #[gtest]
    fn halves_are_read_by_their_bits() {
        for (bits, is) in [
            (0x3C00, 1.0),
            (0xBC00, -1.0),
            (0x3800, 0.5),
            (0x4200, 3.0),
            (0x0400, 2f32.powi(-14)),
            (0x0200, 2f32.powi(-15)),
            (0x8001, -(2f32.powi(-24))),
            (0, 0.0),
        ] {
            expect_that!(half(bits), eq(is), "{bits:#x}");
        }
        expect_true!(half(0x7C00).is_nan());
    }

    /// Damage of each kind is refused, and either byte order read.
    #[gtest]
    fn a_damaged_map_is_none() {
        let one = |weight: f32, gain: f32| {
            let head = header([1, 1, 1], [weight; 5]);
            parse(&[head, floats(&[gain])].concat(), true, false).is_some()
        };
        expect_that!(one(1.0, 1.0), eq(true));
        expect_that!(one(f32::NAN, 1.0), eq(false));
        expect_that!(one(1.0, -1.0), eq(false));
        expect_that!(one(1.0, 1e6), eq(false));
        let two = |gamma: f32| {
            let more = [3u32.to_le_bytes().to_vec(), floats(&[gamma, 0.0, 1.0, 2.0])].concat();
            parse(&[header([1, 1, 1], [1.0; 5]), more].concat(), true, true)
        };
        expect_that!(two(0.1), none());
        expect_that!(two(8.5), none());
        // What is written is read again, by the version that has a gamma where there is one.
        for (gamma, tag) in [
            (1.0, PROFILE_GAIN_TABLE_MAP),
            (2.0, PROFILE_GAIN_TABLE_MAP_2),
        ] {
            let map = two(gamma).unwrap();
            let (is, bytes) = map.written();
            expect_that!(is, eq(tag));
            let back = parse(&bytes, true, tag == PROFILE_GAIN_TABLE_MAP_2);
            expect_true!(back == Some(map));
        }
        let empty = header([1, 0, 1], [1.0; 5]);
        expect_that!(parse(&empty, true, false), none());
        // A big-endian map in a little-endian file.
        let turned: Vec<u8> = [
            1u32.to_be_bytes().repeat(2),
            [0.5f64, 0.5, 0.25, 0.25]
                .iter()
                .flat_map(|v| v.to_be_bytes())
                .collect(),
            1u32.to_be_bytes().to_vec(),
            [1f32, 1.0, 1.0, 1.0, 1.0, 3.0]
                .iter()
                .flat_map(|v| v.to_be_bytes())
                .collect(),
        ]
        .concat();
        let mut fields = image_fields(1, 1, 8, 1, 34892, 1);
        let bytes = turned.iter().map(|&b| b.into()).collect();
        fields.push(Field(PROFILE_GAIN_TABLE_MAP, 7, bytes));
        let file = build(fields, &[vec![1]], false, true);
        let tiff = Tiff::new(&file).unwrap();
        let ifd = tiff.ifd(tiff.first_ifd).unwrap();
        let map = read(&tiff, &[&ifd]).unwrap();
        expect_that!(map.gains, elements_are![eq(&3.0)]);
    }

    /// Steps of nothing stay at the first place.
    #[gtest]
    fn a_map_without_spacing_has_one_place() {
        let mut bytes = [header([2, 1, 1], [1.0; 5]), floats(&[2.0, 4.0])].concat();
        let map = parse(&bytes, true, false).unwrap();
        expect_that!(map.gain(0.5, 0.5, [0.0; 3]), near(3.0, 1e-6));
        expect_that!(map.gain(0.375, 0.5, [0.0; 3]), near(2.5, 1e-6));
        bytes[8..16].fill(0);
        let map = parse(&bytes, true, false).unwrap();
        expect_that!(map.gain(0.9, 0.5, [0.0; 3]), near(2.0, 1e-6));
    }

    /// Gains of three rows and brightnesses, rising with all.
    pub(crate) fn sloped() -> GainTableMap {
        let gains: Vec<f32> = (0..18).map(|i| 1.0 + 0.1 * i as f32).collect();
        let head = header([3, 2, 3], [0.2, 0.3, 0.1, 0.0, 0.4]);
        parse(&[head, floats(&gains)].concat(), true, false).unwrap()
    }

    #[gtest]
    fn gains_run_through_every_row() {
        let map = sloped();
        // Rows at a quarter, three quarters and one and a quarter, six gains to each.
        for (down, want) in [
            (0.25, 1.0),
            (0.5, 1.3),
            (0.875, 1.75),
            (1.25, 2.2),
            (9.0, 2.2),
        ] {
            expect_that!(map.gain(down, 0.0, [0.0; 3]), near(want, 1e-5), "{down}");
        }
    }

    /// Bytes after the gains are nothing, and so many gains are the most there may be.
    #[gtest]
    fn a_map_is_as_large_as_it_says() {
        let of = |rows: u32, bytes: usize| {
            let head = header([rows, 1, 1], [1.0; 5]);
            let more = [0u32.to_le_bytes().to_vec(), floats(&[1.0, 1.0, 2.0])].concat();
            let map = parse(&[head, more, vec![255; bytes]].concat(), true, true);
            map.map(|map| map.gains.len())
        };
        expect_that!((of(3, 2), of(3, 3), of(3, 9)), eq((None, Some(3), Some(3))));
        expect_that!(of(1 << 24, 1 << 24), some(eq(1 << 24)));
        expect_that!(of((1 << 24) + 1, (1 << 24) + 1), none());
    }
}
