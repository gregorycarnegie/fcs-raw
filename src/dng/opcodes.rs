//! DNG opcode lists (DNG specification 1.6, chapter 7): fixes the camera asks a reader to
//! apply. OpcodeList1 works on the stored samples, OpcodeList2 on the samples mapped to
//! linear 0..1 over the active area, OpcodeList3 on the demosaiced image. What list 3 has
//! before its warp is applied here before demosaicing, to each sample's colour plane, as
//! slowly varying gains commute with it; its warp waits for [`Warper`] after demosaicing, and
//! what follows the warp, whose places are the corrected image's, for [`Late`].

use crate::raw::Corrected;
use crate::{Black, Cfa, Error, Result};
use rayon::prelude::*;
use std::ops::Range;
use wide::{f32x8, f64x4, i32x8};

const WARP_RECTILINEAR: u32 = 1;
const WARP_FISHEYE: u32 = 2;
const FIX_VIGNETTE_RADIAL: u32 = 3;
const FIX_BAD_PIXELS_CONSTANT: u32 = 4;
const FIX_BAD_PIXELS_LIST: u32 = 5;
const TRIM_BOUNDS: u32 = 6;
const MAP_TABLE: u32 = 7;
const MAP_POLYNOMIAL: u32 = 8;
const GAIN_MAP: u32 = 9;
const DELTA_PER_ROW: u32 = 10;
const DELTA_PER_COLUMN: u32 = 11;
const SCALE_PER_ROW: u32 = 12;
const SCALE_PER_COLUMN: u32 = 13;
const WARP_RECTILINEAR_2: u32 = 14;

/// The opcodes read in each list, by list number.
fn supported(list: usize, id: u32) -> bool {
    match id {
        FIX_VIGNETTE_RADIAL | MAP_TABLE | MAP_POLYNOMIAL | GAIN_MAP | TRIM_BOUNDS => true,
        DELTA_PER_ROW | DELTA_PER_COLUMN | SCALE_PER_ROW | SCALE_PER_COLUMN => true,
        FIX_BAD_PIXELS_CONSTANT | FIX_BAD_PIXELS_LIST => list == 1,
        WARP_RECTILINEAR | WARP_FISHEYE | WARP_RECTILINEAR_2 => list == 3,
        _ => false,
    }
}

/// One opcode: its id and parameters.
pub(crate) struct Opcode<'a> {
    id: u32,
    params: &'a [u8],
}

/// The opcodes of list `n` (1 to 3) this reads, skipping optional ones it does not and
/// refusing required ones.
pub(crate) fn parse(list: &[u8], n: usize) -> Result<Vec<Opcode<'_>>> {
    let truncated = || format!("DNG OpcodeList{n} is truncated");
    // DJI drones write an empty list: no count, no opcodes.
    if list.is_empty() {
        return Ok(Vec::new());
    }
    let mut r = Reader { b: list, at: 0 };
    let count = r.u32().ok_or_else(truncated)?;
    let mut out = Vec::new();
    // An optional WarpRectilinear2 stands for the older warp right after it.
    let mut stood_for = false;
    // Each opcode takes at least 16 bytes, so a crafted count runs out of list quickly.
    for _ in 0..count {
        let (id, _version, flags, len) = (r.u32(), r.u32(), r.u32(), r.u32());
        let (Some(id), Some(flags), Some(len)) = (id, flags, len) else {
            return Err(truncated().into());
        };
        let params = r.take(len as usize).ok_or_else(truncated)?;
        let skip = stood_for && matches!(id, WARP_RECTILINEAR | WARP_FISHEYE);
        stood_for = id == WARP_RECTILINEAR_2 && flags & 1 == 1;
        if skip {
            continue;
        }
        if supported(n, id) {
            out.push(Opcode { id, params });
        } else if flags & 1 == 0 {
            return Err(Error::Unsupported(format!(
                "DNG OpcodeList{n} has required opcode {id}, which is not supported"
            )));
        }
    }
    Ok(out)
}

/// The list 3 of `warp`, or `older` for those that do not know its kind, and what follows it, none of
/// which a reader may leave out; and the second part of the DNG version that has all of it.
pub(crate) fn list3(warp: Option<&Warp>, older: Option<&Warp>, late: &Late) -> (Vec<u8>, u8) {
    let mut ops: Vec<(u32, Vec<u8>)> = Vec::new();
    for warp in warp.into_iter().chain(older) {
        let mut params = (warp.planes.len() as u32).to_be_bytes().to_vec();
        let mut put = |values: &[f64]| values.iter().for_each(|v| params.extend(v.to_be_bytes()));
        let id = match &warp.radial {
            Radial::Even => {
                warp.planes.iter().for_each(|p| put(p));
                WARP_RECTILINEAR
            }
            Radial::Fisheye => {
                warp.planes.iter().for_each(|p| put(&p[..4]));
                WARP_FISHEYE
            }
            Radial::Powers { terms, ranges, .. } => {
                for ((plane, terms), range) in warp.planes.iter().zip(terms).zip(ranges) {
                    put(terms);
                    put(&plane[4..]);
                    put(range);
                }
                WARP_RECTILINEAR_2
            }
        };
        put(&warp.centre);
        if let Radial::Powers { reciprocal, .. } = warp.radial {
            params.extend(u32::from(reciprocal).to_be_bytes());
        }
        ops.push((id, params));
    }
    ops.extend(late.0.iter().map(|(id, params, _)| (*id, params.clone())));
    let mut out = (ops.len() as u32).to_be_bytes().to_vec();
    let mut least = 3;
    for (id, params) in ops {
        let version = if id == WARP_RECTILINEAR_2 { 6 } else { 3 };
        // One that an older stands in for may be passed over.
        let optional = version == 6 && older.is_some();
        if !optional {
            least = version.max(least);
        }
        for word in [
            id,
            0x0100_0000 | u32::from(version) << 16,
            u32::from(optional),
            params.len() as u32,
        ] {
            out.extend(word.to_be_bytes());
        }
        out.extend(params);
    }
    (out, least)
}

/// What `lists` do to the samples, besides what waits for the demosaic.
pub(crate) fn corrected(lists: [&Vec<Opcode>; 3]) -> Corrected {
    let any = |ids: &[u32]| {
        lists
            .iter()
            .any(|l| l.iter().any(|op| ids.contains(&op.id)))
    };
    Corrected {
        bad_pixels: any(&[FIX_BAD_PIXELS_CONSTANT, FIX_BAD_PIXELS_LIST]),
        vignetting: any(&[FIX_VIGNETTE_RADIAL, GAIN_MAP]),
    }
}

/// Big-endian reads, as opcode lists are whatever the file's byte order.
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let v = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(v)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_be_bytes(self.take(8)?.try_into().ok()?))
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }
}

/// The samples an opcode list works on.
pub(crate) struct Stage<'a, T = u16> {
    pub data: &'a mut [T],
    /// Stored width, in pixels.
    pub width: usize,
    pub cpp: usize,
    /// The stage within the stored image: x, y, width, height.
    pub area: (usize, usize, usize, usize),
    /// For list 3 on a filter array: each sample's plane is its colour.
    pub cfa: Option<Cfa>,
    /// Black and white, mapping samples to 0..1; without them, stored values over 65535.
    pub levels: Option<(&'a Black, [f32; 3])>,
}

impl<T: Sample> Stage<'_, T> {
    fn index(&self, y: usize, x: usize, s: usize) -> usize {
        ((self.area.1 + y) * self.width + self.area.0 + x) * self.cpp + s
    }

    /// Applies opcodes that change each sample by itself: one pass over the rows, each row
    /// taken through all of them in turn.
    fn run(&mut self, ops: &mut Vec<RowOp<T>>) {
        let ops = std::mem::take(ops);
        let (ax, ay, w, h) = self.area;
        let cpp = self.cpp;
        if ops.is_empty() {
            return;
        }
        self.data
            .par_chunks_mut((self.width * self.cpp).max(1))
            .skip(ay)
            .take(h)
            .enumerate()
            .for_each(|(y, row)| {
                let row = &mut row[ax * cpp..][..w * cpp];
                ops.iter().for_each(|op| op(y, 0, row));
            });
    }

    /// `f` over the samples of the area an opcode's first eight values give, a run of one
    /// row's samples of one plane at a time (told the plane and the row).
    fn each_in_area<'f>(
        &self,
        r: &mut Reader,
        f: impl Fn(usize, usize, Samples<T>) + Sync + 'f,
    ) -> Option<RowOp<'f, T>>
    where
        Self: 'f,
    {
        let [
            top,
            left,
            bottom,
            right,
            plane,
            planes,
            row_pitch,
            col_pitch,
        ] = [(); 8].map(|_| r.u32().map(|v| v as usize));
        let (_, _, w, h) = self.area;
        let area = (top?..bottom?.min(h), left?..right?.min(w));
        let planes = plane?..plane?.saturating_add(planes?);
        let pitches = (row_pitch?.max(1), col_pitch?.max(1));
        Some(self.each_of(area, pitches, planes, f))
    }

    /// As [`Stage::each_in_area`], given the rows and columns, how far apart they are, and
    /// the planes.
    fn each_of<'f>(
        &self,
        (rows, cols): (Range<usize>, Range<usize>),
        (row_pitch, col_pitch): (usize, usize),
        planes: Range<usize>,
        f: impl Fn(usize, usize, Samples<T>) + Sync + 'f,
    ) -> RowOp<'f, T>
    where
        Self: 'f,
    {
        let (cpp, cfa, levels) = (self.cpp, self.cfa, self.levels);
        // Columns this many pitches apart repeat both the filter and the black pattern.
        let repeats = |n: usize| {
            let across = |c: usize| n.saturating_mul(col_pitch).is_multiple_of(c);
            across(cfa.map_or(1, |c| c.size().0)) && across(levels.map_or(1, |(b, _)| b.repeat.1))
        };
        let period = (1..cols.len().max(2))
            .find(|&n| repeats(n))
            .unwrap_or(cols.len().max(1));
        let step = period.saturating_mul(col_pitch);
        Box::new(move |y, from, row| {
            if !rows.contains(&y) || !(y - rows.start).is_multiple_of(row_pitch) {
                return;
            }
            let end = cols.end.min(from + row.len() / cpp);
            for first in cols.clone().step_by(col_pitch).take(period) {
                // On to the first of its columns that `row` has.
                let first = first + from.saturating_sub(first).div_ceil(step.max(1)) * step;
                if first >= end {
                    continue;
                }
                for s in 0..cpp {
                    let p = cfa.map_or(s, |c| usize::from(c.at(y, first)));
                    if planes.contains(&p) {
                        let samples = Samples {
                            row: &mut row[s..],
                            from,
                            columns: (first..end).step_by(step),
                            cpp,
                            black: levels.map(|(b, _)| b.base(y, first, s, cpp)),
                            white: levels.map_or(65535.0, |(_, white)| white[s]),
                            deltas: levels.map_or(&[], |(b, _)| &b.cols),
                        };
                        f(p - planes.start, y, samples);
                    }
                }
            }
        })
    }
}

/// A change to the samples of one row of the stage, given its number, the first column there is
/// of it, and those from there on.
pub(crate) type RowOp<'a, T> = Box<dyn Fn(usize, usize, &mut [T]) + Sync + 'a>;

/// Samples of one plane in a row that share a black level but for their columns' deltas.
struct Samples<'a, T, C = std::iter::StepBy<Range<usize>>> {
    /// The row from the plane's sample at column `from` on, a pixel every `cpp`.
    row: &'a mut [T],
    from: usize,
    columns: C,
    cpp: usize,
    /// `None` maps stored values over 65535.
    black: Option<f32>,
    white: f32,
    deltas: &'a [f32],
}

impl<T: Sample, C: Iterator<Item = usize>> Samples<'_, T, C> {
    /// Applies `f`, given a sample's column and its value mapped to 0..1.
    fn change(self, f: impl Fn(usize, f32) -> f32) {
        let black = self.black.unwrap_or(0.0);
        let change = |x: usize, v: &mut T, black: f32| {
            let range = (self.white - black).max(1.0);
            *v = T::put(black + f(x, (v.get() - black) / range) * range);
        };
        if self.deltas.is_empty() {
            self.columns
                .for_each(|x| change(x, &mut self.row[(x - self.from) * self.cpp], black));
        } else {
            self.columns.for_each(|x| {
                let delta = self.deltas.get(x).copied().unwrap_or(0.0);
                change(x, &mut self.row[(x - self.from) * self.cpp], black + delta);
            });
        }
    }
}

impl<T: Sample> Samples<'_, T> {
    /// Multiplies each by its column's gain, `down` of the way from `above` to `below`.
    fn gain(self, above: &[f32], below: &[f32], down: f32) {
        let mut ahead = self.columns.clone();
        let (first, second) = (ahead.next(), ahead.next());
        let mut done = 0;
        // A filter array's every other column, eight at a time and lane for lane as below.
        if let Some(x) = first
            && second == Some(x + 2)
            && self.cpp == 1
            && self.deltas.is_empty()
        {
            let s = f32x8::splat;
            let black = self.black.unwrap_or(0.0);
            let range = (self.white - black).max(1.0);
            let (black, range) = (s(black), s(range));
            let runs = self.row[x - self.from..].as_chunks_mut::<16>().0.iter_mut();
            let gains = above[x..]
                .as_chunks::<16>()
                .0
                .iter()
                .zip(below[x..].as_chunks::<16>().0);
            for (run, (above, below)) in runs.zip(gains).take(self.columns.len() / 8) {
                let every =
                    |g: &[f32; 16]| f32x8::from(std::array::from_fn::<f32, 8, _>(|i| g[2 * i]));
                let (above, below) = (every(above), every(below));
                let v = f32x8::from(std::array::from_fn::<f32, 8, _>(|i| run[2 * i].get()));
                let v = (v - black) / range * (above + (below - above) * s(down));
                let v = T::put8(black + v * range);
                for i in 0..8 {
                    run[2 * i] = v[i];
                }
                done += 8;
            }
        }
        let rest = Samples {
            columns: self.columns.clone().skip(done),
            row: self.row,
            from: self.from,
            cpp: self.cpp,
            black: self.black,
            white: self.white,
            deltas: self.deltas,
        };
        rest.change(|x, v| v * (above[x] + (below[x] - above[x]) * down));
    }
}

/// What an image is stored as while opcodes change it: 16-bit integers, or the floats of a
/// floating-point DNG, which keep what is below black and above white.
pub(crate) trait Sample: Copy + PartialEq + Send + Sync {
    /// The part of white a delta of 1 is: Adobe's SDK counts those of integers in 16 bits.
    const DELTA: f32;
    fn get(self) -> f32;
    fn put(v: f32) -> Self;
    fn put8(v: f32x8) -> [Self; 8];
    /// The mean of `n` samples that sum to `sum`.
    fn mean(sum: f64, n: u32) -> Self;
}

impl Sample for u16 {
    const DELTA: f32 = 1.0 / 65535.0;

    fn get(self) -> f32 {
        f32::from(self)
    }

    fn put(v: f32) -> Self {
        nearest(v)
    }

    fn put8(v: f32x8) -> [Self; 8] {
        let s = f32x8::splat;
        let v = v.max(s(0.0)).min(s(65535.0));
        let whole = v.trunc_int();
        let up = (v - whole.round_float())
            .simd_ge(s(0.5))
            .select(s(1.0), s(0.0));
        (whole + up.trunc_int()).to_array().map(|v| v as u16)
    }

    fn mean(sum: f64, n: u32) -> Self {
        (sum as u64 / u64::from(n)) as u16
    }
}

impl Sample for f32 {
    const DELTA: f32 = 1.0;

    fn get(self) -> f32 {
        self
    }

    fn put(v: f32) -> Self {
        v
    }

    fn put8(v: f32x8) -> [Self; 8] {
        v.to_array()
    }

    fn mean(sum: f64, n: u32) -> Self {
        (sum / f64::from(n)) as f32
    }
}

/// `v` rounded, halves up, and held to 0..=65535; NaN is 0. (As `round` then `clamp`, but
/// `round` is a library call where the CPU is only known to have SSE2.)
#[expect(clippy::manual_clamp)]
fn nearest(v: f32) -> u16 {
    let v = v.max(0.0).min(65535.0);
    let whole = v as i32;
    (whole + i32::from(v - whole as f32 >= 0.5)) as u16
}

/// A lens distortion correction (WarpRectilinear): per plane, radial `kr0..kr3` then
/// tangential `kt0, kt1`, about an optical centre given as a fraction of the image.
#[derive(Clone, Debug, PartialEq)]
pub struct Warp {
    /// One set of six coefficients per plane, or one for all. What the first four count for is
    /// [`Warp::radial`]'s to say.
    pub planes: Vec<[f64; 6]>,
    /// The optical centre: across, then down, as a fraction of the width and height.
    pub centre: [f64; 2],
    /// How a pixel's distance from the centre is scaled.
    pub radial: Radial,
}

/// What a [`Warp`] scales a pixel's distance `r` from the centre by, 1 at the farthest corner.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum Radial {
    /// `k0 + k1 r^2 + k2 r^4 + k3 r^6`, of a plane's first four coefficients (WarpRectilinear).
    #[default]
    Even,
    /// `(k0 t + k1 t^3 + k2 t^5 + k3 t^7) / r`, `t` the arc tangent of `r` (WarpFisheye), without
    /// the tangential part.
    Fisheye,
    /// Fifteen coefficients to every power of `r` from 0 on, per plane, in place of the four
    /// (WarpRectilinear2).
    Powers {
        /// One set per plane, as many as [`Warp::planes`].
        terms: Vec<[f64; 15]>,
        /// `r` is held to a plane's own two before it is raised.
        ranges: Vec<[f64; 2]>,
        /// Whether to divide by the sum instead.
        reciprocal: bool,
    },
}

impl Warp {
    /// The scale of [`Radial`] for plane `c`, `r2` being `r` squared.
    fn scale(&self, c: usize, r2: f64) -> f64 {
        let [k0, k1, k2, k3, ..] = self.planes[c];
        match &self.radial {
            Radial::Even => k0 + r2 * (k1 + r2 * (k2 + r2 * k3)),
            Radial::Fisheye => {
                let r = r2.sqrt();
                let t = r.atan();
                let t2 = t * t;
                let bent = t * (k0 + t2 * (k1 + t2 * (k2 + t2 * k3)));
                if r > 1e-9 { bent / r } else { k0 }
            }
            Radial::Powers {
                terms,
                ranges,
                reciprocal,
            } => {
                let [least, most] = ranges[c];
                let r = r2.sqrt().max(least).min(most);
                let sum = terms[c].iter().rev().fold(0.0, |sum, k| sum * r + k);
                if *reciprocal { 1.0 / sum } else { sum }
            }
        }
    }

    /// Where the lens put what belongs at `at` for channel `c`, in pixels of an image `w` x `h`: the
    /// one place [`Warper::lands`] works out many of.
    pub(crate) fn source(&self, c: usize, [x, y]: [f64; 2], w: f64, h: f64) -> [f64; 2] {
        let c = c.min(self.planes.len() - 1);
        let [.., t0, t1] = self.planes[c];
        let (cx, cy) = (self.centre[0] * w, self.centre[1] * h);
        let corners = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)];
        let far = corners.map(|(x, y)| (x - cx).hypot(y - cy));
        let far = far.into_iter().fold(0.0, f64::max);
        if !(far.is_finite() && far > 0.0) {
            return [x, y];
        }
        let (dx, dy) = ((x - cx) / far, (y - cy) / far);
        let r2 = dx * dx + dy * dy;
        let radial = self.scale(c, r2);
        [
            cx + far * (dx * radial + 2.0 * t0 * dx * dy + t1 * (r2 + 2.0 * dx * dx)),
            cy + far * (dy * radial + t0 * (r2 + 2.0 * dy * dy) + 2.0 * t1 * dx * dy),
        ]
    }

    /// Whether there are coefficients, as many as the planes need.
    pub(crate) fn is_whole(&self) -> bool {
        let terms = match &self.radial {
            Radial::Powers { terms, ranges, .. } => terms.len().min(ranges.len()),
            _ => self.planes.len(),
        };
        !self.planes.is_empty() && terms == self.planes.len()
    }
}

/// What a list asks for besides changing samples in place.
#[derive(Default)]
pub(crate) struct Asked {
    /// The warp to apply after demosaicing.
    pub warp: Option<Warp>,
    /// The rectangle to trim the image to: top, left, bottom, right.
    pub trim: Option<[u32; 4]>,
    /// What follows list 3's warp.
    pub late: Late,
}

/// Opcodes that change each pixel of the demosaiced and corrected image by itself, its colours
/// the planes, in 0..1. With each, what the image's samples count a delta in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Late(Vec<(u32, Vec<u8>, f32)>);

impl Late {
    /// The FixVignetteRadial of `terms` about `centre`.
    #[cfg(feature = "export")]
    pub(crate) fn vignette(terms: [f64; 5], centre: [f64; 2]) -> Self {
        let all = terms.into_iter().chain(centre);
        let params = all.flat_map(f64::to_be_bytes).collect();
        Self(vec![(FIX_VIGNETTE_RADIAL, params, 1.0)])
    }

    /// Ready to run on rows of an image of `width` x `height`: see [`RowOp`]. Damaged ones were
    /// refused when read.
    pub(crate) fn of(&self, width: usize, height: usize) -> Vec<RowOp<'_, f32>> {
        let stage = Stage {
            data: &mut [],
            width,
            cpp: 3,
            area: (0, 0, width, height),
            cfa: None,
            levels: Some((&FULL, [1.0; 3])),
        };
        let ops = self.0.iter();
        ops.filter_map(|(id, params, delta)| row_op(&stage, &Opcode { id: *id, params }, *delta))
            .collect()
    }
}

/// Black at zero, for values already in 0..1.
static FULL: std::sync::LazyLock<Black> = std::sync::LazyLock::new(Black::default);

/// [`apply`] to `floats` where there are some, else to `data`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_either(
    ops: &[Opcode],
    data: &mut [u16],
    floats: &mut Option<Vec<f32>>,
    width: usize,
    cpp: usize,
    area: (usize, usize, usize, usize),
    cfa: Option<Cfa>,
    levels: Option<(&Black, [f32; 3])>,
) -> Result<Asked> {
    if let Some(data) = floats {
        let data = &mut data[..];
        return apply(
            ops,
            &mut Stage {
                data,
                width,
                cpp,
                area,
                cfa,
                levels,
            },
        );
    }
    apply(
        ops,
        &mut Stage {
            data,
            width,
            cpp,
            area,
            cfa,
            levels,
        },
    )
}

/// The change to rows that `op` is, where it is one that takes each sample by itself. `None` for
/// other opcodes and damaged parameters. `delta` is the part of white that a delta of 1 is.
fn row_op<'a, T: Sample + 'a>(
    stage: &Stage<'a, T>,
    op: &Opcode,
    delta: f32,
) -> Option<RowOp<'a, T>> {
    let mut r = Reader {
        b: op.params,
        at: 0,
    };
    match op.id {
        GAIN_MAP => gain_map(stage, &mut r),
        FIX_VIGNETTE_RADIAL => vignette(stage, &mut r),
        MAP_TABLE => {
            let mut table_at = r.clone_at(32)?;
            let n = table_at.u32()? as usize;
            let table: Vec<u16> = (0..n).map_while(|_| table_at.u16()).collect();
            if table.len() != n || n == 0 {
                return None;
            }
            stage.each_in_area(&mut r, move |_, _, samples| {
                samples.change(|_, v| {
                    let i = (v * 65535.0).round().clamp(0.0, (n - 1) as f32) as usize;
                    f32::from(table[i]) / 65535.0
                })
            })
        }
        MAP_POLYNOMIAL => {
            let mut c = r.clone_at(32)?;
            let degree = c.u32().filter(|&d| d <= 8)? as usize;
            let k: Vec<f64> = (0..=degree).map_while(|_| c.f64()).collect();
            if k.len() != degree + 1 {
                return None;
            }
            stage.each_in_area(&mut r, move |_, _, samples| {
                samples.change(|_, v| {
                    let v = f64::from(v);
                    k.iter()
                        .rev()
                        .fold(0.0, |acc, &c| acc * v + c)
                        .clamp(0.0, 1.0) as f32
                })
            })
        }
        DELTA_PER_ROW | DELTA_PER_COLUMN | SCALE_PER_ROW | SCALE_PER_COLUMN => {
            let mut head = r.clone_at(0)?;
            let [top, left, bottom, right, _, _, down, across] =
                [(); 8].map(|_| head.u32().map(|v| v as usize));
            let by_row = matches!(op.id, DELTA_PER_ROW | SCALE_PER_ROW);
            let (from, to, pitch) = match by_row {
                true => (top?, bottom?, down?),
                false => (left?, right?, across?),
            };
            let pitch = pitch.max(1);
            let n = head.u32()? as usize;
            if n != to.saturating_sub(from).div_ceil(pitch) {
                return None;
            }
            let by: Vec<f32> = (0..n).map_while(|_| head.f32()).collect();
            if by.len() != n || by.iter().any(|v| !v.is_finite()) {
                return None;
            }
            let scales = matches!(op.id, SCALE_PER_ROW | SCALE_PER_COLUMN);
            stage.each_in_area(&mut r, move |_, y, samples| {
                samples.change(|x, v| {
                    let by = by[(if by_row { y } else { x } - from) / pitch];
                    if scales { v * by } else { v + by * delta }
                })
            })
        }
        _ => None,
    }
}

/// The warp of `op`, or `None` if it is damaged.
fn warp_of(op: &Opcode) -> Option<Warp> {
    let mut r = Reader {
        b: op.params,
        at: 0,
    };
    let n = r.u32().filter(|n| (1..=4).contains(n))?;
    let (mut planes, mut terms, mut ranges) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..n {
        let mut k = [0.0; 6];
        match op.id {
            WARP_RECTILINEAR_2 => {
                let mut powers = [0.0; 15];
                for v in powers.iter_mut().chain(&mut k[4..]) {
                    *v = r.f64()?;
                }
                terms.push(powers);
                ranges.push([r.f64()?, r.f64()?]);
            }
            WARP_FISHEYE => {
                for v in &mut k[..4] {
                    *v = r.f64()?;
                }
            }
            _ => {
                for v in &mut k {
                    *v = r.f64()?;
                }
            }
        }
        planes.push(k);
    }
    let centre = [r.f64()?, r.f64()?];
    let radial = match op.id {
        WARP_FISHEYE => Radial::Fisheye,
        WARP_RECTILINEAR_2 => Radial::Powers {
            terms: terms.clone(),
            ranges: ranges.clone(),
            reciprocal: r.u32()? != 0,
        },
        _ => Radial::Even,
    };
    let mut values = planes.iter().flatten().chain(terms.iter().flatten());
    let finite = values.all(|v| v.is_finite())
        && centre
            .iter()
            .chain(ranges.iter().flatten())
            .all(|v| v.is_finite());
    let warp = Warp {
        planes,
        centre,
        radial,
    };
    (finite && ranges.iter().all(|r| r[0] <= r[1])).then_some(warp)
}

/// Applies `ops` to `stage`, giving what is left to do after it.
/// shortcut: of several warps in one list only the last is applied; chain them if files need it.
pub(crate) fn apply<T: Sample>(ops: &[Opcode], stage: &mut Stage<T>) -> Result<Asked> {
    let mut asked = Asked::default();
    // Opcodes read but not yet applied, so that neighbours share a pass over the image.
    let mut pending = Vec::new();
    for op in ops {
        let bad = || format!("DNG opcode {} has damaged parameters", op.id);
        let mut r = Reader {
            b: op.params,
            at: 0,
        };
        if asked.trim.is_some() {
            return Err(Error::Unsupported(
                "DNG opcodes after TrimBounds are not supported".into(),
            ));
        }
        match op.id {
            TRIM_BOUNDS => {
                let [top, left, bottom, right] = [(); 4].map(|_| r.u32());
                let trim = [
                    top.ok_or_else(bad)?,
                    left.ok_or_else(bad)?,
                    bottom.ok_or_else(bad)?,
                    right.ok_or_else(bad)?,
                ];
                let (w, h) = (stage.area.2 as u32, stage.area.3 as u32);
                if trim[0] >= trim[2] || trim[1] >= trim[3] || trim[2] > h || trim[3] > w {
                    return Err(bad().into());
                }
                asked.trim = Some(trim);
            }
            FIX_BAD_PIXELS_CONSTANT => {
                let constant = r.u32().ok_or_else(bad)?;
                stage.run(&mut pending);
                let (w, h) = (stage.area.2, stage.area.3);
                let mut mask = Mask::new(w, h);
                if u16::try_from(constant).is_ok() {
                    let constant = T::put(constant as f32);
                    let marks = mask.bits.par_chunks_mut(mask.words);
                    marks.enumerate().for_each(|(y, row)| {
                        let samples = &stage.data[stage.index(y, 0, 0)..][..w * stage.cpp];
                        for (bits, run) in row.iter_mut().zip(samples.chunks(64 * stage.cpp)) {
                            // Few runs hold any, and this test is a vector one.
                            if run.iter().fold(false, |any, &v| any | (v == constant)) {
                                for (x, pixel) in run.chunks_exact(stage.cpp).enumerate() {
                                    *bits |= u64::from(pixel.contains(&constant)) << x;
                                }
                            }
                        }
                    });
                }
                fix_pixels(stage, &mask);
            }
            FIX_BAD_PIXELS_LIST => {
                stage.run(&mut pending);
                let _phase = r.u32().ok_or_else(bad)?;
                let (points, rects) = (r.u32().ok_or_else(bad)?, r.u32().ok_or_else(bad)?);
                let (w, h) = (stage.area.2, stage.area.3);
                let mut mask = Mask::new(w, h);
                for _ in 0..points {
                    let (y, x) = (
                        r.u32().ok_or_else(bad)? as usize,
                        r.u32().ok_or_else(bad)? as usize,
                    );
                    if y < h && x < w {
                        mask.set(y, x);
                    }
                }
                for _ in 0..rects {
                    let [t, l, b, rr] = [(); 4].map(|_| r.u32().map(|v| v as usize));
                    let (t, l, b, rr) = (
                        t.ok_or_else(bad)?,
                        l.ok_or_else(bad)?,
                        b.ok_or_else(bad)?,
                        rr.ok_or_else(bad)?,
                    );
                    for y in t..b.min(h) {
                        (l..rr.min(w)).for_each(|x| mask.set(y, x));
                    }
                }
                fix_pixels(stage, &mask);
            }
            WARP_RECTILINEAR | WARP_FISHEYE | WARP_RECTILINEAR_2 => {
                asked.warp = Some(warp_of(op).ok_or_else(bad)?);
            }
            // What follows the warp is told where in the corrected image to act.
            _ if asked.warp.is_some() => {
                let rgb = Stage {
                    data: &mut [0.0f32; 0][..],
                    width: stage.area.2,
                    cpp: 3,
                    area: (0, 0, stage.area.2, stage.area.3),
                    cfa: None,
                    levels: None,
                };
                let _ = row_op(&rgb, op, T::DELTA).ok_or_else(bad)?;
                asked.late.0.push((op.id, op.params.to_vec(), T::DELTA));
            }
            _ => pending.push(row_op(stage, op, T::DELTA).ok_or_else(bad)?),
        }
    }
    stage.run(&mut pending);
    Ok(asked)
}

impl<'a> Reader<'a> {
    /// A reader of the same bytes from `at`.
    fn clone_at(&self, at: usize) -> Option<Reader<'a>> {
        (at <= self.b.len()).then_some(Reader { b: self.b, at })
    }
}

/// GainMap: gains on a grid over the image (in fractions of its height and width),
/// interpolated between grid points and held at the grid's edges.
fn gain_map<'a, T: Sample + 'a>(stage: &Stage<'a, T>, r: &mut Reader) -> Option<RowOp<'a, T>> {
    let mut m = r.clone_at(32)?;
    let (points_v, points_h) = (m.u32()? as usize, m.u32()? as usize);
    let (spacing_v, spacing_h, origin_v, origin_h) = (m.f64()?, m.f64()?, m.f64()?, m.f64()?);
    let map_planes = m.u32()? as usize;
    let n = points_v.checked_mul(points_h)?.checked_mul(map_planes)?;
    let gains: Vec<f32> = (0..n).map_while(|_| m.f32()).collect();
    if n == 0 || gains.len() != n || gains.iter().any(|g| !g.is_finite()) {
        return None;
    }
    let (_, _, w, h) = stage.area;
    // Grid position and the weight of the next point, along one axis.
    let along = |pos: f64, origin: f64, spacing: f64, points: usize| -> (usize, f32) {
        let f = if spacing > 0.0 {
            (pos - origin) / spacing
        } else {
            0.0
        };
        let f = f.clamp(0.0, (points - 1) as f64);
        let i = (f as usize).min(points.saturating_sub(2));
        (i, (f - i as f64) as f32)
    };
    // Pixel centres, as fractions of the image: each row's and column's place on the grid.
    let down: Vec<(usize, f32)> = (0..h)
        .map(|y| along((y as f64 + 0.5) / h as f64, origin_v, spacing_v, points_v))
        .collect();
    let across: Vec<(usize, f32)> = (0..w)
        .map(|x| along((x as f64 + 0.5) / w as f64, origin_h, spacing_h, points_h))
        .collect();
    // The gains along each row of the grid that some row of the image lies by, column by column,
    // for each plane that a pixel or filter can have.
    let planes = map_planes.min(stage.cpp.max(4));
    let mut near = vec![false; points_v];
    for &(v, _) in &down {
        near[v] = true;
        near[(v + 1).min(points_v - 1)] = true;
    }
    let lines: Vec<Vec<f32>> = (0..points_v * planes)
        .into_par_iter()
        .map(|k| {
            let (v, plane) = (k / planes, k % planes);
            let row = &gains[v * points_h * map_planes..];
            let at = |h: usize| row[h.min(points_h - 1) * map_planes + plane];
            let gain = |&(h, f): &(usize, f32)| at(h) + (at(h + 1) - at(h)) * f;
            let across = across.iter().filter(|_| near[v]);
            across.map(gain).collect()
        })
        .collect();
    stage.each_in_area(r, move |plane, y, samples| {
        let (v, down) = down[y];
        let line = |v: usize| &lines[v.min(points_v - 1) * planes + plane.min(map_planes - 1)];
        samples.gain(line(v), line(v + 1), down);
    })
}

/// FixVignetteRadial: a gain of 1 + k0 r^2 + k1 r^4 + ... + k4 r^10, r the distance from
/// the optical centre over the distance to the farthest corner.
fn vignette<'a, T: Sample + 'a>(stage: &Stage<'a, T>, r: &mut Reader) -> Option<RowOp<'a, T>> {
    let k = [(); 5].map(|_| r.f64());
    let k = [k[0]?, k[1]?, k[2]?, k[3]?, k[4]?];
    let (cx, cy) = (r.f64()?, r.f64()?);
    let (_, _, w, h) = stage.area;
    let (cx, cy) = (cx * w as f64, cy * h as f64);
    let far = [
        (0.0, 0.0),
        (w as f64, 0.0),
        (0.0, h as f64),
        (w as f64, h as f64),
    ]
    .iter()
    .map(|(x, y)| (x - cx).hypot(y - cy))
    .fold(0.0, f64::max);
    if !far.is_finite() || far <= 0.0 || k.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let across: Vec<f64> = (0..w).map(|x| (x as f64 + 0.5 - cx).powi(2)).collect();
    Some(
        stage.each_of((0..h, 0..w), (1, 1), 0..usize::MAX, move |_, y, samples| {
            let down = (y as f64 + 0.5 - cy).powi(2);
            samples.change(|x, v| {
                let r2 = (across[x] + down) / (far * far);
                let gain = 1.0 + r2 * (k[0] + r2 * (k[1] + r2 * (k[2] + r2 * (k[3] + r2 * k[4]))));
                v * gain as f32
            });
        }),
    )
}

/// A bit for every pixel of the stage, each row starting a word.
struct Mask {
    words: usize,
    bits: Vec<u64>,
}

impl Mask {
    fn new(w: usize, h: usize) -> Self {
        let words = w.div_ceil(64).max(1);
        let bits = vec![0; words * h];
        Self { words, bits }
    }

    fn set(&mut self, y: usize, x: usize) {
        self.bits[y * self.words + x / 64] |= 1 << (x % 64);
    }

    fn has(&self, y: usize, x: usize) -> bool {
        self.bits[y * self.words + x / 64] >> (x % 64) & 1 == 1
    }

    /// The set columns of row `y`, in order.
    fn row(&self, y: usize) -> impl Iterator<Item = usize> + '_ {
        let words = self.bits[y * self.words..][..self.words].iter();
        words
            .enumerate()
            .filter(|&(_, &bits)| bits != 0)
            .flat_map(|(i, &bits)| {
                (0..64)
                    .filter(move |b| bits >> b & 1 == 1)
                    .map(move |b| i * 64 + b)
            })
    }
}

/// Replaces each masked pixel with the mean of its unmasked same-colour neighbours (two
/// away across and down, else diagonally).
fn fix_pixels<T: Sample>(stage: &mut Stage<T>, mask: &Mask) {
    let (_, _, w, h) = stage.area;
    // Only unmasked samples are read and only masked ones written, so all are worked out
    // before any is.
    let fixed: Vec<(usize, T)> = (0..h)
        .into_par_iter()
        .flat_map_iter(|y| mask.row(y).map(move |x| (y, x)))
        .flat_map_iter(|(y, x)| (0..stage.cpp).map(move |s| (y, x, s)))
        .filter_map(|(y, x, s)| {
            [
                [(0, -2), (0, 2), (-2, 0), (2, 0)],
                [(-2, -2), (-2, 2), (2, -2), (2, 2)],
            ]
            .iter()
            .find_map(|ring| {
                let (sum, n) = ring
                    .iter()
                    .filter_map(|&(dy, dx)| {
                        let (yy, xx) = (y.checked_add_signed(dy)?, x.checked_add_signed(dx)?);
                        (yy < h && xx < w && !mask.has(yy, xx))
                            .then(|| f64::from(stage.data[stage.index(yy, xx, s)].get()))
                    })
                    .fold((0.0, 0), |(sum, n), v| (sum + v, n + 1));
                (n > 0).then(|| (stage.index(y, x, s), T::mean(sum, n)))
            })
        })
        .collect();
    for (i, v) in fixed {
        stage.data[i] = v;
    }
}

/// Part of an image, row by row: of each row its red, then its green, then its blue.
#[derive(Clone, Copy)]
pub(crate) struct Part<'a> {
    pub data: &'a [f32],
    /// Its first column and row, and how many columns it has.
    pub x: usize,
    pub y: usize,
    pub w: usize,
}

/// Where some of a row's pixels are taken from, per channel.
#[derive(Default)]
pub(crate) struct Landings([Landing; 3]);

/// Of eight pixels at a time, the last eight filled up: the column and row of the sample up and
/// to the left of each one's place, and how far across and down past it that is.
#[derive(Default)]
struct Landing {
    whole: Vec<[i32x8; 2]>,
    past: Vec<[f32x8; 2]>,
}

/// The demosaiced RGB image corrected for distortion, a row at a time: each pixel taken,
/// between its four nearest, from where the lens put it.
pub(crate) struct Warper<'a> {
    w: usize,
    h: usize,
    warp: &'a Warp,
    /// The centre and the distance from it to the farthest corner, in pixels.
    centre: (f64, f64),
    far: f64,
    /// Which channel's plane each one's matches, bit for bit (so it lands where that one does):
    /// itself or one before.
    like: [usize; 3],
    /// Each column's distance from the centre across, as a fraction of `far`, then the last
    /// one's again to fill up eight.
    across: Vec<f64>,
}

impl<'a> Warper<'a> {
    /// `None` when the image or its centre leaves no distance to scale by: it stays as it is.
    pub(crate) fn new(w: usize, h: usize, warp: &'a Warp) -> Option<Self> {
        let (cx, cy) = (warp.centre[0] * w as f64, warp.centre[1] * h as f64);
        let far = [
            (0.0, 0.0),
            (w as f64, 0.0),
            (0.0, h as f64),
            (w as f64, h as f64),
        ]
        .iter()
        .map(|(x, y)| (x - cx).hypot(y - cy))
        .fold(0.0, f64::max);
        if w == 0 || h == 0 || !far.is_finite() || far <= 0.0 {
            return None;
        }
        let of = |c: usize| c.min(warp.planes.len() - 1);
        let same = |b: usize, c: usize| {
            let planes = |c: usize| warp.planes[of(c)].map(f64::to_bits);
            planes(b) == planes(c)
                && match &warp.radial {
                    Radial::Powers { terms, .. } => terms[of(b)] == terms[of(c)],
                    _ => true,
                }
        };
        let like = |c: usize| (0..c).find(|&b| same(b, c)).unwrap_or(c);
        Some(Warper {
            w,
            h,
            warp,
            centre: (cx, cy),
            far,
            like: [0, 1, 2].map(like),
            across: (0..w + 7)
                .map(|x| (x.min(w - 1) as f64 + 0.5 - cx) / far)
                .collect(),
        })
    }

    /// Where the pixels at columns `xs` of row `y` land, and the columns and rows of the image
    /// they are taken from.
    pub(crate) fn lands(
        &self,
        y: usize,
        xs: Range<usize>,
        lands: &mut Landings,
    ) -> [Range<usize>; 2] {
        let (cx, cy) = self.centre;
        let s = f64x4::splat;
        let far = s(self.far);
        let dy = s((y as f64 + 0.5 - cy) / self.far);
        let count = xs.len().div_ceil(8);
        let mut ends = [(i32x8::splat(i32::MAX), i32x8::ZERO); 2];
        for (c, land) in lands.0.iter_mut().enumerate() {
            if self.like[c] != c {
                continue;
            }
            let planes = &self.warp.planes;
            let [k0, k1, k2, k3, t0, t1] = planes[c];
            land.whole.clear();
            land.past.clear();
            // A coordinate held to the image, in whole samples and what is past them.
            let place = |v: f64x4, count: usize| {
                let last = s((count - 1) as f64);
                let v = v.simd_lt(f64x4::ZERO).select(f64x4::ZERO, v);
                let v = v.simd_gt(last).select(last, v);
                // NaN is at 0, and past it by NaN.
                let whole = v.floor();
                let whole = whole.simd_ge(f64x4::ZERO).select(whole, f64x4::ZERO);
                // From 2^52 on a float's last bit is worth 1.
                let bits = (whole + s(4_503_599_627_370_496.0)).to_bits().to_array();
                (
                    bits.map(|b| b as i32),
                    (v - whole).to_array().map(|v| v as f32),
                )
            };
            for dx in self.across[xs.start..]
                .as_chunks::<8>()
                .0
                .iter()
                .take(count)
            {
                let [near, far] = [0, 4].map(|k| {
                    let dx = f64x4::from([dx[k], dx[k + 1], dx[k + 2], dx[k + 3]]);
                    let r2 = dx * dx + dy * dy;
                    let radial = match self.warp.radial {
                        Radial::Even => s(k0) + r2 * (s(k1) + r2 * (s(k2) + r2 * s(k3))),
                        _ => f64x4::from(r2.to_array().map(|r2| self.warp.scale(c, r2))),
                    };
                    let sx = dx * radial + s(2.0 * t0) * dx * dy + s(t1) * (r2 + s(2.0) * dx * dx);
                    let sy = dy * radial + s(t0) * (r2 + s(2.0) * dy * dy) + s(2.0 * t1) * dx * dy;
                    // Back from where the pixel centre lands to sample indices.
                    [
                        place(s(cx) + sx * far - s(0.5), self.w),
                        place(s(cy) + sy * far - s(0.5), self.h),
                    ]
                });
                let whole = [0, 1].map(|k| {
                    let ([a, b, c, d], [e, f, g, h]) = (near[k].0, far[k].0);
                    i32x8::from([a, b, c, d, e, f, g, h])
                });
                let past = [0, 1].map(|k| {
                    let ([a, b, c, d], [e, f, g, h]) = (near[k].1, far[k].1);
                    f32x8::from([a, b, c, d, e, f, g, h])
                });
                for ((least, most), at) in ends.iter_mut().zip(whole) {
                    (*least, *most) = (least.min(at), most.max(at));
                }
                land.whole.push(whole);
                land.past.push(past);
            }
        }
        let [xs, ys] = ends.map(|(least, most)| {
            let least = least.to_array().into_iter().min().unwrap_or(0);
            let most = most.to_array().into_iter().max().unwrap_or(0);
            least as usize..most as usize + 2
        });
        [xs.start..xs.end.min(self.w), ys.start..ys.end.min(self.h)]
    }

    /// The pixels that land at `lands`, `from` holding those of the image that
    /// [`Warper::lands`] named: their red, then their green, then their blue.
    pub(crate) fn row(&self, lands: &Landings, from: Part<'_>, out: &mut [f32]) {
        let last = i32x8::splat((from.data.len() / (3 * from.w) - 1) as i32);
        let (left, top) = (i32x8::splat(from.x as i32), i32x8::splat(from.y as i32));
        let (one, right) = (i32x8::splat(1), i32x8::splat(from.w as i32 - 1));
        let step = i32x8::splat(3 * from.w as i32);
        let columns = out.len() / 3;
        for (c, out) in out.chunks_exact_mut(columns).enumerate() {
            let land = &lands.0[self.like[c]];
            let data = &from.data[c * from.w..];
            let at = |i: i32x8| {
                let i = i.to_array();
                f32x8::from(std::array::from_fn::<f32, 8, _>(|l| data[i[l] as usize]))
            };
            let landings = land.whole.iter().zip(&land.past);
            for (out, (&[x, y], &[fx, fy])) in out.chunks_mut(8).zip(landings) {
                // The four samples around each pixel, those past an edge standing for the edge's.
                let (x, y) = (x - left, y - top);
                let next = (x + one).min(right);
                let (above, below) = (y * step, (y + one).min(last) * step);
                let (a, b) = (at(above + x), at(above + next));
                let (c, d) = (at(below + x), at(below + next));
                let top = a + (b - a) * fx;
                let bottom = c + (d - c) * fx;
                let v = (top + (bottom - top) * fy).to_array();
                match out.first_chunk_mut::<8>() {
                    Some(out) => *out = v,
                    None => out.copy_from_slice(&v[..out.len()]),
                }
            }
        }
    }
}

/// The whole of [`Warper`]'s image, given and returned interleaved.
#[cfg(test)]
pub(crate) fn warp(rgb: &[f32], w: usize, h: usize, warp: &Warp) -> Vec<f32> {
    let planes: Vec<f32> = (0..rgb.len())
        .map(|i| rgb[(i / (3 * w) * w + i % w) * 3 + i / w % 3])
        .collect();
    let Some(warper) = Warper::new(w, h, warp) else {
        return rgb.to_vec();
    };
    let mut out = vec![0.0; rgb.len()];
    out.par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(y, row)| {
            let mut lands = Landings::default();
            warper.lands(y, 0..w, &mut lands);
            let whole = Part {
                data: &planes,
                x: 0,
                y: 0,
                w,
            };
            let mut out = vec![0.0; row.len()];
            warper.row(&lands, whole, &mut out);
            for (i, v) in row.iter_mut().enumerate() {
                *v = out[i % 3 * w + i / 3];
            }
        });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use proptest::prelude::*;
    use rstest::rstest;

    /// Big-endian parameter bytes.
    #[derive(Default)]
    struct Params(Vec<u8>);

    impl Params {
        fn u(mut self, v: &[u32]) -> Self {
            v.iter().for_each(|v| self.0.extend(v.to_be_bytes()));
            self
        }
        fn d(mut self, v: &[f64]) -> Self {
            v.iter().for_each(|v| self.0.extend(v.to_be_bytes()));
            self
        }
        fn f(mut self, v: &[f32]) -> Self {
            v.iter().for_each(|v| self.0.extend(v.to_be_bytes()));
            self
        }
        fn h(mut self, v: &[u16]) -> Self {
            v.iter().for_each(|v| self.0.extend(v.to_be_bytes()));
            self
        }
    }

    /// A list of `(id, flags, params)`.
    fn list(ops: &[(u32, u32, &[u8])]) -> Vec<u8> {
        let mut out = (ops.len() as u32).to_be_bytes().to_vec();
        for (id, flags, params) in ops {
            for v in [*id, 0x0103_0000, *flags, params.len() as u32] {
                out.extend(v.to_be_bytes());
            }
            out.extend(*params);
        }
        out
    }

    /// Runs one opcode over `data` (`w` wide, one sample a pixel) as list `n` would.
    fn run(
        n: usize,
        id: u32,
        params: &[u8],
        data: &mut [u16],
        w: usize,
    ) -> crate::Result<Option<Warp>> {
        let bytes = list(&[(id, 0, params)]);
        let ops = parse(&bytes, n)?;
        let h = data.len() / w;
        let black = Black {
            repeat: (1, 1),
            levels: vec![100.0],
            ..Black::default()
        };
        apply(
            &ops,
            &mut Stage {
                data,
                width: w,
                cpp: 1,
                area: (0, 0, w, h),
                cfa: None,
                levels: (n > 1).then_some((&black, [1100.0; 3])),
            },
        )
        .map(|asked| asked.warp)
    }

    #[gtest]
    fn parse_keeps_what_it_reads_and_refuses_only_required_others() {
        let p = [0u8; 4];
        let bytes = list(&[(GAIN_MAP, 0, &p), (99, 1, &p), (WARP_RECTILINEAR, 1, &p)]);
        let ops = parse(&bytes, 3).unwrap();
        expect_that!(
            ops.iter().map(|o| o.id).collect::<Vec<_>>(),
            eq(&[GAIN_MAP, WARP_RECTILINEAR])
        );
        // A warp is only read in list 3; elsewhere a required one is refused.
        let warp = list(&[(WARP_RECTILINEAR, 0, &p)]);
        let refusal = |bytes: &[u8], n| parse(bytes, n).err().map(|e| e.to_string());
        expect_that!(
            refusal(&warp, 1),
            some(contains_substring("required opcode 1"))
        );
        expect_that!(
            refusal(&warp[..18], 3),
            some(contains_substring("truncated"))
        );
        expect_that!(parse(&[], 2).unwrap().len(), eq(0));
    }

    proptest! {
        /// Eight samples at a time come to what one does, whatever the numbers.
        #[test]
        fn gains_apply_alike_to_one_sample_and_to_eight(
            row in proptest::collection::vec(any::<u16>(), 40..80),
            gains in proptest::collection::vec((any::<f32>(), -1f32..3.0, any::<bool>()), 80),
            (black, white) in (0f32..5000.0, 0f32..70000.0),
            (first, end, down) in (0usize..9, 9usize..40, 0f32..=1.0),
        ) {
            let above: Vec<f32> = gains.iter().map(|g| if g.2 { g.0 } else { g.1 }).collect();
            let below: Vec<f32> = above.iter().rev().copied().collect();
            let samples = |row| Samples {
                row,
                from: 0,
                columns: (first..end).step_by(2),
                cpp: 1,
                black: Some(black),
                white,
                deltas: &[],
            };
            let (mut eight, mut one) = (row.clone(), row);
            samples(&mut eight).gain(&above, &below, down);
            samples(&mut one).change(|x, v| v * (above[x] + (below[x] - above[x]) * down));
            prop_assert_eq!(eight, one);
        }
    }

    #[gtest]
    fn gain_map_interpolates_between_its_points() {
        // Gains 1 at the left, 3 at the right, over the whole image; black 100, white 1100.
        let area = [0, 0, 2, 5, 0, 1, 1, 1];
        let params = Params::default()
            .u(&area)
            .u(&[1, 2])
            .d(&[1.0, 1.0, 0.0, 0.0])
            .u(&[1])
            .f(&[1.0, 3.0]);
        let mut data = vec![600; 10];
        run(2, GAIN_MAP, &params.0, &mut data, 5).unwrap();
        // Half white times the gain at each pixel centre (0.1 to 0.9 across): 1.2 to 2.8,
        // past white where it lands there.
        expect_that!(data[..5], eq([700, 900, 1100, 1300, 1500]));
        expect_that!(data[5..], eq([700, 900, 1100, 1300, 1500]));
    }

    #[gtest]
    fn map_polynomial_and_map_table_remap_levels() {
        let area = [0, 0, 1, 3, 0, 1, 1, 1];
        // 0.25 + 0.5 v on 0, 0.5, 1.
        let poly = Params::default().u(&area).u(&[1]).d(&[0.25, 0.5]);
        let mut data = vec![100, 600, 1100];
        run(2, MAP_POLYNOMIAL, &poly.0, &mut data, 3).unwrap();
        expect_that!(data, eq(&[350, 600, 850]));
        // In list 1 a table maps stored values, the last entry holding past its end.
        let table = Params::default().u(&area).u(&[3]).h(&[7, 9, 11]);
        let mut data = vec![0, 2, 40];
        run(1, MAP_TABLE, &table.0, &mut data, 3).unwrap();
        expect_that!(data, eq(&[7, 11, 11]));
    }

    #[gtest]
    fn vignette_gain_grows_with_the_radius() {
        // 1 + r^2 about the centre of a 5 x 3 image, 0.2 above black everywhere.
        let params = Params::default().d(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5]);
        let mut data = vec![300; 15];
        run(3, FIX_VIGNETTE_RADIAL, &params.0, &mut data, 5).unwrap();
        // The middle pixel's centre is the optical centre; the corner pixel's is 2 across
        // and 1 down from it, r^2 = 5 / 8.5 of the way to the corner.
        expect_that!(data[7], eq(300));
        expect_that!(data[0], eq(418));
    }

    #[gtest]
    fn bad_pixels_take_their_same_colour_neighbours() {
        let mut data: Vec<u16> = (0..25).map(|i| 10 + i).collect();
        data[12] = 0;
        run(
            1,
            FIX_BAD_PIXELS_CONSTANT,
            &Params::default().u(&[0, 0]).0,
            &mut data,
            5,
        )
        .unwrap();
        // The mean of 20, 24, 12 and 32 (two away each way).
        expect_that!(data[12], eq(22));
        let mut data: Vec<u16> = (0..25).map(|i| 10 + i).collect();
        // A point at (1, 1) and a rectangle over column 3 of rows 0 and 1.
        let params = Params::default().u(&[0, 1, 1, 1, 1, 0, 3, 2, 4]);
        run(1, FIX_BAD_PIXELS_LIST, &params.0, &mut data, 5).unwrap();
        // (1, 3) is in the rectangle, so (1, 1) has only (3, 1) left; (1, 3) only (3, 3).
        expect_that!(data[6], eq(26));
        expect_that!(data[3], eq((11 + 23) / 2));
        expect_that!(data[8], eq(28));
    }

    #[gtest]
    fn warp_reads_its_coefficients_and_an_identity_leaves_the_image() {
        let params = Params::default()
            .u(&[1])
            .d(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5]);
        let warp = run(3, WARP_RECTILINEAR, &params.0, &mut [0; 4], 2)
            .unwrap()
            .unwrap();
        expect_that!(warp.planes, eq(&[[1.0, 0.0, 0.0, 0.0, 0.0, 0.0]]));
        let rgb: Vec<f32> = (0..4 * 3 * 3).map(|i| i as f32).collect();
        expect_that!(super::warp(&rgb, 4, 3, &warp), eq(&rgb));
        // Halving the radius about the centre pulls every pixel from nearer it.
        let zoom = Warp {
            planes: vec![[0.5, 0.0, 0.0, 0.0, 0.0, 0.0]],
            radial: Radial::Even,
            centre: [0.5, 0.5],
        };
        let out = super::warp(&rgb, 4, 3, &zoom);
        expect_that!(out[0], gt(rgb[0]));
    }

    const AREA: [u32; 8] = [0, 0, 2, 4, 0, 1, 1, 1];

    #[rstest]
    // Over black at 100 and white at 1100, a tenth of 16 bits is 100.
    #[case::down(DELTA_PER_ROW, &[0.0, 6553.5], [1000, 1000, 1000, 1000, 1100, 1100, 1100, 1100])]
    #[case::across(DELTA_PER_COLUMN, &[0.0, 6553.5, 0.0, 6553.5], [1000, 1100, 1000, 1100, 1000, 1100, 1000, 1100])]
    #[case::scaled_down(SCALE_PER_ROW, &[1.0, 2.0], [1000, 1000, 1000, 1000, 1900, 1900, 1900, 1900])]
    #[case::scaled_across(SCALE_PER_COLUMN, &[1.0, 2.0, 0.0, 1.0], [1000, 1900, 100, 1000, 1000, 1900, 100, 1000])]
    fn rows_and_columns_are_moved_and_scaled(
        #[case] id: u32,
        #[case] by: &[f32],
        #[case] want: [u16; 8],
    ) {
        let params = Params::default().u(&AREA).u(&[by.len() as u32]).f(by).0;
        let mut data = [1000; 8];
        run(2, id, &params, &mut data, 4).unwrap();
        assert_that!(data, eq(want));
        // A count that is not the lines' is damage.
        let short = Params::default().u(&AREA).u(&[1]).f(&by[..1]).0;
        assert_that!(run(2, id, &short, &mut data, 4), err(anything()));
    }

    fn warped(id: u32, params: &[u8]) -> Warp {
        run(3, id, params, &mut [0; 8], 4).unwrap().unwrap()
    }

    #[gtest]
    fn a_fisheye_warp_scales_by_the_arc_tangent() {
        let k = [1.1, 0.2, -0.1, 0.05];
        let warp = warped(
            WARP_FISHEYE,
            &Params::default().u(&[1]).d(&k).d(&[0.5, 0.5]).0,
        );
        let (r, t) = (0.7f64, 0.7f64.atan());
        let want = (k[0] * t + k[1] * t.powi(3) + k[2] * t.powi(5) + k[3] * t.powi(7)) / r;
        expect_that!(warp.scale(0, r * r), near(want, 1e-12));
        // At the centre, what it comes to there.
        expect_that!(warp.scale(0, 0.0), near(k[0], 1e-12));
        expect_that!(warp.scale(0, 1e-16), near(k[0], 1e-6));
    }

    #[gtest]
    fn a_wide_warp_takes_every_power_in_its_range() {
        let mut k = [0.0; 15];
        (k[0], k[1], k[14]) = (1.0, 0.5, 0.25);
        let params = |reciprocal| {
            Params::default()
                .u(&[1])
                .d(&k)
                .d(&[0.0, 0.0, 0.1, 0.9, 0.5, 0.5])
                .u(&[reciprocal])
                .0
        };
        let warp = warped(WARP_RECTILINEAR_2, &params(0));
        let at = |r: f64| 1.0 + 0.5 * r + 0.25 * r.powi(14);
        expect_that!(warp.scale(0, 0.25), near(at(0.5), 1e-12));
        expect_that!(warp.scale(0, 0.0), near(at(0.1), 1e-12));
        expect_that!(warp.scale(0, 1.0), near(at(0.9), 1e-12));
        let warp = warped(WARP_RECTILINEAR_2, &params(1));
        expect_that!(warp.scale(0, 0.25), near(1.0 / at(0.5), 1e-12));
    }

    /// Warps the way the specification writes it, a pixel at a time.
    #[gtest]
    fn every_warp_takes_pixels_from_where_its_scale_says() {
        let (w, h) = (24usize, 16usize);
        let rgb: Vec<f32> = (0..w * h * 3).map(|i| (i / 3 % w) as f32).collect();
        for radial in [
            Radial::Even,
            Radial::Fisheye,
            Radial::Powers {
                terms: vec![std::array::from_fn(|i| if i < 2 { 0.9 } else { 0.0 })],
                ranges: vec![[0.0, 1.0]],
                reciprocal: true,
            },
        ] {
            let warp = Warp {
                planes: vec![[0.95, 0.03, 0.0, 0.0, 0.0, 0.0]],
                centre: [0.5, 0.5],
                radial,
            };
            let got = super::warp(&rgb, w, h, &warp);
            let far = (12.0f64).hypot(8.0);
            for (x, y) in [(3, 2), (20, 9), (12, 8)] {
                let (dx, dy) = ((x as f64 + 0.5 - 12.0) / far, (y as f64 + 0.5 - 8.0) / far);
                let from = 12.0 + dx * warp.scale(0, dx * dx + dy * dy) * far - 0.5;
                let from = from.clamp(0.0, w as f64 - 1.0);
                expect_that!(got[(y * w + x) * 3], near(from as f32, 1e-4));
            }
        }
    }

    #[gtest]
    fn an_optional_wide_warp_stands_for_the_older_one_after_it() {
        let old = Params::default().u(&[1]).d(&[1.0; 6]).d(&[0.5, 0.5]).0;
        let ids = |ops: &[(u32, u32, &[u8])]| -> Vec<u32> {
            let list = list(ops);
            parse(&list, 3).unwrap().iter().map(|op| op.id).collect()
        };
        let (wide, fish, rect) = (WARP_RECTILINEAR_2, WARP_FISHEYE, WARP_RECTILINEAR);
        let ops = |flags| [(wide, flags, &old[..]), (fish, 0, &old), (rect, 0, &old)];
        expect_that!(ids(&ops(1)), elements_are![eq(&wide), eq(&rect)]);
        expect_that!(ids(&ops(0)), elements_are![eq(&wide), eq(&fish), eq(&rect)]);
        let apart = [(wide, 1, &old[..]), (GAIN_MAP, 0, &[]), (rect, 0, &old)];
        expect_that!(
            ids(&apart),
            elements_are![eq(&wide), eq(&GAIN_MAP), eq(&rect)]
        );
    }

    #[gtest]
    fn a_trim_is_reported_and_ends_its_list() {
        let trim = Params::default().u(&[0, 1, 2, 3]).0;
        let of = |ops: &[(u32, u32, &[u8])]| {
            let list = list(ops);
            let mut stage = Stage {
                data: &mut [0u16; 8][..],
                width: 4,
                cpp: 1,
                area: (0, 0, 4, 2),
                cfa: None,
                levels: None,
            };
            apply(&parse(&list, 2).unwrap(), &mut stage).map(|asked| asked.trim)
        };
        expect_that!(of(&[(TRIM_BOUNDS, 0, &trim)]), ok(some(eq(&[0, 1, 2, 3]))));
        let outside = Params::default().u(&[0, 1, 3, 3]).0;
        expect_that!(of(&[(TRIM_BOUNDS, 0, &outside)]), err(anything()));
        let twice = [(TRIM_BOUNDS, 0, &trim[..]), (TRIM_BOUNDS, 0, &trim)];
        expect_that!(of(&twice), err(anything()));
    }

    #[gtest]
    fn what_follows_a_warp_acts_on_a_row_from_any_column() {
        let gains = Params::default().u(&[0, 0, 2, 6, 0, 3, 1, 1, 6]);
        let gains = gains.f(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]).0;
        let late = Late(vec![(SCALE_PER_COLUMN, gains, 1.0)]);
        let ops = late.of(6, 2);
        let mut whole = [0.5f32; 18];
        ops[0](0, 0, &mut whole);
        let mut part = [0.5f32; 9];
        ops[0](0, 2, &mut part);
        expect_that!(part[..], eq(&whole[6..15]));
        expect_that!(whole[15..], elements_are![eq(&3.0), eq(&3.0), eq(&3.0)]);
    }

    /// Parameters cut short, or with a number that is none, are damage.
    #[gtest]
    fn damaged_parameters_are_refused() {
        let ok = |id, params: Params| {
            let list = if matches!(id, WARP_RECTILINEAR | WARP_RECTILINEAR_2) {
                3
            } else {
                2
            };
            run(list, id, &params.0, &mut [500; 8], 4).is_ok()
        };
        let table = |n: u32, values: &[u16]| Params::default().u(&AREA).u(&[n]).h(values);
        expect_true!(ok(MAP_TABLE, table(2, &[1, 2])));
        expect_false!(ok(MAP_TABLE, table(3, &[1, 2])));
        expect_false!(ok(MAP_TABLE, table(0, &[])));
        let scales = |by: &[f32]| Params::default().u(&AREA).u(&[2]).f(by);
        expect_true!(ok(SCALE_PER_ROW, scales(&[1.0, 2.0])));
        expect_false!(ok(SCALE_PER_ROW, scales(&[1.0])));
        expect_false!(ok(SCALE_PER_ROW, scales(&[1.0, f32::NAN])));
        let warp = |k: f64, centre: f64| {
            let k = [1.0, 0.0, 0.0, 0.0, 0.0, k];
            Params::default().u(&[1]).d(&k).d(&[0.5, centre])
        };
        expect_true!(ok(WARP_RECTILINEAR, warp(0.0, 0.5)));
        expect_false!(ok(WARP_RECTILINEAR, warp(f64::INFINITY, 0.5)));
        expect_false!(ok(WARP_RECTILINEAR, warp(0.0, f64::NAN)));
        let wide = |term: f64, from: f64, to: f64| {
            let mut k = [0.0; 15];
            (k[0], k[14]) = (1.0, term);
            let k = Params::default().u(&[1]).d(&k).d(&[0.0, 0.0, from, to]);
            k.d(&[0.5, 0.5]).u(&[0])
        };
        expect_true!(ok(WARP_RECTILINEAR_2, wide(0.0, 0.0, 1.0)));
        expect_true!(ok(WARP_RECTILINEAR_2, wide(0.0, 1.0, 1.0)));
        expect_false!(ok(WARP_RECTILINEAR_2, wide(0.0, 1.0, 0.5)));
        expect_false!(ok(WARP_RECTILINEAR_2, wide(0.0, 0.0, f64::INFINITY)));
        expect_false!(ok(WARP_RECTILINEAR_2, wide(f64::NAN, 0.0, 1.0)));
        // Trims that leave nothing or reach past the image's 4 by 2.
        for (trim, good) in [
            ([0, 0, 2, 4], true),
            ([1, 3, 2, 4], true),
            ([1, 0, 1, 4], false),
            ([0, 2, 2, 2], false),
            ([0, 0, 3, 4], false),
            ([0, 0, 2, 5], false),
        ] {
            expect_that!(
                ok(TRIM_BOUNDS, Params::default().u(&trim)),
                eq(good),
                "{trim:?}"
            );
        }
    }

    /// As the specification writes a warp, with what the tangential terms do.
    #[gtest]
    fn a_warp_with_a_tilt_takes_pixels_from_where_the_formula_says() {
        let (k, t) = ([0.9, 0.05, 0.02, 0.01], [0.03, -0.02]);
        let warp = Warp {
            planes: vec![
                [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                [k[0], k[1], k[2], k[3], t[0], t[1]],
            ],
            centre: [0.4, 0.6],
            radial: Radial::Even,
        };
        let (w, h) = (30.0, 20.0);
        // The corner farthest from (12, 12) is at (30, 0).
        let far = 18f64.hypot(12.0);
        for at in [[25.0, 3.0], [2.0, 17.0], [12.0, 12.0]] {
            let (dx, dy) = ((at[0] - 12.0) / far, (at[1] - 12.0) / far);
            let r2 = dx * dx + dy * dy;
            let by = k[0] + k[1] * r2 + k[2] * r2.powi(2) + k[3] * r2.powi(3);
            let want = [
                12.0 + far * (dx * by + t[0] * 2.0 * dx * dy + t[1] * (r2 + 2.0 * dx * dx)),
                12.0 + far * (dy * by + t[1] * 2.0 * dx * dy + t[0] * (r2 + 2.0 * dy * dy)),
            ];
            // A plane there is none for goes by the last.
            for c in [1, 2] {
                let got = warp.source(c, at, w, h);
                expect_that!(got[0], near(want[0], 1e-9));
                expect_that!(got[1], near(want[1], 1e-9));
            }
            let same = warp.source(0, at, w, h);
            expect_that!(same[0], near(at[0], 1e-9));
        }
        expect_that!(warp.source(1, [0.0, 0.0], 0.0, 0.0), eq([0.0, 0.0]));
        // In one plane of a row, the fast way finds the same.
        let warp = Warp {
            centre: [0.5, 0.5],
            planes: warp.planes[1..].to_vec(),
            ..warp
        };
        let rgb: Vec<f32> = (0..24 * 16 * 3).map(|i| (i / 3 % 24) as f32).collect();
        let got = super::warp(&rgb, 24, 16, &warp);
        for (x, y) in [(3, 2), (20, 9), (12, 8)] {
            let at = warp.source(0, [x as f64 + 0.5, y as f64 + 0.5], 24.0, 16.0);
            let from = (at[0] - 0.5).clamp(0.0, 23.0) as f32;
            expect_that!(got[(y * 24 + x) * 3], near(from, 2e-4));
        }
    }

    /// Whole only with coefficients, and with a wide warp's terms and ranges for every plane.
    #[gtest]
    fn a_warp_is_whole_with_terms_for_every_plane() {
        let of = |planes: usize, terms: Option<(usize, usize)>| {
            let radial = terms.map_or(Radial::Even, |(terms, ranges)| Radial::Powers {
                terms: vec![[0.0; 15]; terms],
                ranges: vec![[0.0, 1.0]; ranges],
                reciprocal: false,
            });
            let planes = vec![[0.0; 6]; planes];
            let warp = Warp {
                planes,
                centre: [0.5; 2],
                radial,
            };
            warp.is_whole()
        };
        expect_that!(
            (of(1, None), of(3, None), of(0, None)),
            eq((true, true, false))
        );
        expect_that!(of(3, Some((3, 3))), eq(true));
        expect_that!(of(3, Some((2, 3))), eq(false));
        expect_that!(of(3, Some((3, 2))), eq(false));
        expect_that!(of(0, Some((0, 0))), eq(false));
    }

    /// A list written back says in which version each opcode came.
    #[gtest]
    fn a_wide_warp_is_written_as_of_dng_1_6() {
        let version = |radial| {
            let warp = Warp {
                planes: vec![[1.0; 6]],
                centre: [0.5; 2],
                radial,
            };
            let (bytes, _) = list3(Some(&warp), None, &Late::default());
            u32::from_be_bytes(bytes[8..12].try_into().unwrap())
        };
        let wide = Radial::Powers {
            terms: vec![[0.0; 15]],
            ranges: vec![[0.0, 1.0]],
            reciprocal: false,
        };
        expect_that!(version(Radial::Even), eq(0x0103_0000));
        expect_that!(version(wide), eq(0x0106_0000));
    }

    /// A fixed pixel among floating-point samples is the mean of its neighbours, not rounded.
    #[gtest]
    fn floats_are_mended_as_floats() {
        let params = Params::default().u(&[7, 1]).0;
        let bytes = list(&[(FIX_BAD_PIXELS_CONSTANT, 0, &params)]);
        // Of its colour are those two away: 1, 2, 2.5 and 2.5.
        let mut data = [0.0f32; 25];
        (data[2], data[10], data[14], data[22], data[12]) = (1.0, 2.0, 2.5, 2.5, 7.0);
        let mut stage = Stage {
            data: &mut data[..],
            width: 5,
            cpp: 1,
            area: (0, 0, 5, 5),
            cfa: None,
            levels: None,
        };
        apply(&parse(&bytes, 1).unwrap(), &mut stage).unwrap();
        expect_that!(data[12], eq(2.0));
        expect_that!(<f32 as Sample>::mean(5.0, 2), eq(2.5));
        expect_that!(<f32 as Sample>::put8(f32x8::splat(1.5)), eq([1.5; 8]));
    }
    /// Every opcode, on images of every kind, whole and damaged.
    #[test]
    fn opcodes_do_what_they_did() {
        use crate::pinned::{chance, gist, pinned, runs};
        let near = |i: usize, by: f64| 1.0 + by * (f64::from(chance(i)) / 4e9 - 0.5);
        let near32 = |i: usize| near(i, 0.8) as f32;
        let areas = [
            [0, 0, 100, 200, 0, 9, 1, 1],
            [1, 2, 11, 30, 0, 1, 1, 1],
            [3, 1, 9, 70, 1, 2, 2, 3],
            [0, 1, 13, 80, 1, 1, 2, 2],
            [1, 3, 12, 69, 0, 3, 3, 3],
        ];
        let mut ops: Vec<(String, u32, Vec<u8>)> = Vec::new();
        for (k, area) in areas.iter().enumerate() {
            let own = || Params::default().u(area);
            let maps = [(3, 4, 1), (1, 1, 1), (2, 5, 3), (4, 1, 2), (5, 6, 5)];
            for (v, h, planes) in maps {
                let n = (v * h * planes) as usize;
                let gains: Vec<f32> = (0..n).map(near32).collect();
                for (j, d) in [[0.3, 0.2, 0.1, 0.05], [0.0, 0.0, 0.2, 0.3]]
                    .iter()
                    .enumerate()
                {
                    let map = own().u(&[v, h]).d(d).u(&[planes]).f(&gains);
                    ops.push((format!("map{k}-{v}{h}{planes}-{j}"), GAIN_MAP, map.0));
                }
            }
            let table: Vec<u16> = (0..900).map(|i| (i * 70) as u16).collect();
            ops.push((format!("table{k}"), MAP_TABLE, own().u(&[900]).h(&table).0));
            let poly = own().u(&[3]).d(&[0.05, 0.5, -0.3, 0.6]);
            ops.push((format!("poly{k}"), MAP_POLYNOMIAL, poly.0));
            let lines = |from: u32, to: u32, pitch: u32| (to - from).div_ceil(pitch);
            for id in [
                DELTA_PER_ROW,
                SCALE_PER_ROW,
                DELTA_PER_COLUMN,
                SCALE_PER_COLUMN,
            ] {
                let n = match id {
                    DELTA_PER_ROW | SCALE_PER_ROW => lines(area[0], area[2], area[6]),
                    _ => lines(area[1], area[3], area[7]),
                };
                let by: Vec<f32> = (0..n as usize).map(|i| near32(i) * 0.5).collect();
                ops.push((format!("lines{k}-{id}"), id, own().u(&[n]).f(&by).0));
            }
        }
        let k: Vec<f64> = (0..5).map(|i| near(i, 0.9) - 1.1).collect();
        for (j, centre) in [[0.5, 0.5], [0.2, 0.9]].iter().enumerate() {
            let vignette = Params::default().d(&k).d(centre);
            ops.push((format!("vignette{j}"), FIX_VIGNETTE_RADIAL, vignette.0));
        }
        ops.push((
            "constant".into(),
            FIX_BAD_PIXELS_CONSTANT,
            Params::default().u(&[200, 0]).0,
        ));
        // Single pixels, two of them just outside; then areas, up to the corners.
        let points = [0, 0, 12, 69, 5, 66, 6, 64, 13, 0, 0, 70, 7, 63, 5, 5, 5, 7];
        let rects = [2, 3, 4, 9, 9, 60, 30, 90, 0, 40, 1, 41];
        let bad = Params::default().u(&[0, 9, 3]).u(&points).u(&rects);
        ops.push(("list".into(), FIX_BAD_PIXELS_LIST, bad.0));

        let stage = |cpp: usize, cfa: Option<Cfa>, black: Option<&Black>, op: &Opcode| {
            // An image with a border, its samples in the middle of their range.
            let (w, h) = (75, 17);
            let area = (3, 2, 70, 13);
            let of = |i: usize| match chance(i) % 11 {
                0 => 200,
                v => (v * 1000 + chance(i) % 1000) as u16,
            };
            let mut data: Vec<u16> = (0..w * h * cpp).map(of).collect();
            let mut floats: Vec<f32> = data.iter().map(|&v| f32::from(v) / 12000.0).collect();
            let levels = black.map(|b| (b, [12000.0, 11000.0, 13000.0]));
            let ones = black.map(|_| Black {
                repeat: (1, 1),
                levels: vec![0.01; cpp],
                ..Black::default()
            });
            let ones = ones.as_ref().map(|b| (b, [1.0; 3]));
            let ops = std::slice::from_ref(op);
            let whole = apply(
                ops,
                &mut Stage {
                    data: &mut data,
                    width: w,
                    cpp,
                    area,
                    cfa,
                    levels,
                },
            );
            let float = apply(
                ops,
                &mut Stage {
                    data: &mut floats,
                    width: w,
                    cpp,
                    area,
                    cfa,
                    levels: ones,
                },
            );
            let (Ok(_), Ok(_)) = (whole, float) else {
                return None;
            };
            let per = w * h * cpp / 3 + 1;
            let whole = gist(data.iter().map(|&v| f32::from(v) / 1000.0), per);
            Some(format!("{whole} {}", gist(floats, per)))
        };
        let x_trans = [1, 1, 0, 1, 1, 2, 1, 1, 2, 1, 1, 0, 2, 0, 1, 0, 2, 1];
        let x_trans = Cfa::new(6, 3, &x_trans);
        let black = |repeat: (usize, usize), cpp: usize, cols: usize| Black {
            repeat,
            levels: (0..repeat.0 * repeat.1 * cpp)
                .map(|i| 100.0 + 7.0 * i as f32)
                .collect(),
            rows: Vec::new(),
            cols: (0..cols).map(|x| (x % 5) as f32 * 3.0).collect(),
        };
        let (plain, three, across) = (
            black((2, 2), 1, 0),
            black((1, 1), 3, 0),
            black((1, 3), 1, 70),
        );
        let kinds = [
            ("grey", 1, None, None),
            ("bayer", 1, Some(Cfa::bayer([0, 1, 1, 2])), Some(&plain)),
            ("trans", 1, x_trans, Some(&across)),
            ("full", 3, None, Some(&three)),
        ];
        let mut lines = Vec::new();
        for (name, id, params) in &ops {
            for (kind, cpp, cfa, black) in kinds {
                let made = stage(cpp, cfa, black, &Opcode { id: *id, params });
                lines.push(format!("{name} {kind} {}", made.unwrap_or_default()));
                // The same from any column of a row on.
                let stage = Stage {
                    data: &mut [],
                    width: 70,
                    cpp,
                    area: (0, 0, 70, 13),
                    cfa,
                    levels: black.map(|b| (b, [12000.0, 11000.0, 13000.0])),
                };
                let Some(change) = row_op(&stage, &Opcode { id: *id, params }, 1.0) else {
                    continue;
                };
                for y in 0..13 {
                    let row: Vec<f32> = (0..70 * cpp).map(|i| chance(i + y) as f32 / 4e5).collect();
                    let mut whole = row.clone();
                    change(y, 0, &mut whole);
                    for from in [1, 2, 3, 17, 40, 69] {
                        let mut part = row[from * cpp..].to_vec();
                        change(y, from, &mut part);
                        let near = |(a, b): (&f32, &f32)| (a - b).abs() <= 1e-5 * a.abs();
                        let alike = part.iter().zip(&whole[from * cpp..]).all(near);
                        assert!(alike, "{name} {kind} {y} {from}");
                    }
                }
            }
            // Cut anywhere, and with a word of it changed.
            let is = |params: &[u8]| stage(1, None, None, &Opcode { id: *id, params }).is_some();
            let cut = (0..params.len().min(140)).map(|n| is(&params[..n]));
            lines.push(format!("{name} cut {}", runs(cut)));
            let odd = (0..params.len().min(120) / 4).flat_map(|i| {
                [0u32, 1, 9, 0x7FF8_0000, u32::MAX].map(|v| {
                    let mut params = params.clone();
                    params[4 * i..][..4].copy_from_slice(&v.to_be_bytes());
                    is(&params)
                })
            });
            lines.push(format!("{name} odd {}", runs(odd)));
        }
        pinned("opcodes", &lines, |_| 2e-6);
    }

    /// Every kind of warp, in every part of a picture: where a pixel comes from by itself, and in
    /// rows of eight.
    #[test]
    fn warps_take_pixels_from_where_they_did() {
        use crate::pinned::{chance, gist, pinned};
        let plane = |k: usize| {
            let v = |i: usize| (f64::from(chance(6 * k + i)) / 4e9 - 0.5) * 0.1;
            [1.0 + v(0), v(1), v(2), v(3), v(4), v(5)]
        };
        let radials = |n: usize| {
            let terms = |k: usize| {
                let v = |i: usize| (f64::from(chance(99 + 15 * k + i)) / 4e9 - 0.5) * 0.02;
                std::array::from_fn(|i| if i == 0 { 1.0 } else { v(i) })
            };
            [
                Radial::Even,
                Radial::Fisheye,
                Radial::Powers {
                    terms: (0..n).map(terms).collect(),
                    ranges: vec![[0.1, 0.8]; n],
                    reciprocal: n == 1,
                },
            ]
        };
        let mut lines = Vec::new();
        let (w, h) = (29, 19);
        let rgb: Vec<f32> = (0..w * h * 3).map(|i| chance(i) as f32 / 4e9).collect();
        for n in [1, 2, 3] {
            for (k, radial) in radials(n).into_iter().enumerate() {
                let warp = Warp {
                    planes: (0..n).map(plane).collect(),
                    centre: [0.4, 0.6],
                    radial,
                };
                let made = super::warp(&rgb, w, h, &warp);
                lines.push(format!("warp {n}-{k} {}", gist(made, w * h)));
                let from = [[0.0, 0.0], [20.0, 3.0], [29.0, 19.0]];
                let from = from.map(|at| [0, 1, 2].map(|c| warp.source(c, at, 29.0, 19.0)));
                lines.push(format!("source {n}-{k} {from:.5?}"));
                // The part of the picture that some of a row lands in.
                let warper = Warper::new(w, h, &warp).unwrap();
                let part = [(0, 0..9), (9, 8..29), (18, 24..29)]
                    .map(|(y, xs)| warper.lands(y, xs, &mut Landings::default()));
                lines.push(format!("lands {n}-{k} {part:?}"));
            }
        }
        pinned("warps", &lines, |_| 2e-5);
    }

    /// Each diagonal neighbour counts where those across and down are bad too.
    #[test]
    fn diagonal_neighbours_count_alike() {
        let list = [(0, 2), (2, 0), (2, 2), (2, 4), (4, 2)];
        let list = list.iter().flat_map(|&(y, x)| [y, x]).collect::<Vec<u32>>();
        let bad = Params::default().u(&[0, 5, 0]).u(&list).0;
        let mut data: Vec<u16> = (0..25).map(|i| 1000 + 8 * i * i).collect();
        let want = [0, 4, 20, 24]
            .map(|i| u32::from(data[i]))
            .iter()
            .sum::<u32>()
            / 4;
        run(1, FIX_BAD_PIXELS_LIST, &bad, &mut data, 5).unwrap();
        assert_eq!(u32::from(data[12]), want);
    }

    #[gtest]
    fn a_columns_black_is_its_own_in_every_sample() {
        let mut row = [10u16, 20, 30, 40, 50, 60];
        let samples = Samples {
            row: &mut row[1..],
            from: 4,
            columns: 4..6,
            cpp: 3,
            black: Some(0.0),
            white: 1000.0,
            deltas: &[0.0, 0.0, 0.0, 0.0, 5.0, 10.0],
        };
        // Twice what is above black.
        samples.change(|_, v| v * 2.0);
        expect_that!(row, eq([10, 35, 30, 40, 90, 60]));
    }

    /// Each row has its own gain, of the image it is in, whether a warp comes before or not.
    #[gtest]
    fn what_follows_a_warp_is_told_its_row() {
        let (w, h) = (8, 100);
        let gains: Vec<f32> = (0..h).map(|y| 0.2 + 0.008 * y as f32).collect();
        let size = [0, 0, h as u32, w as u32, 0, 3, 1, 1, h as u32];
        let params = Params::default().u(&size).f(&gains).0;
        let mut raw = crate::develop::tests::raw(3, None, vec![500; w * h * 3], w, h);
        raw.late = Late(vec![(SCALE_PER_ROW, params, 1.0)]);
        raw.crop = (0, 5, 8, 90);
        let plain = raw.develop().unwrap().pixels;
        raw.warp = Some(Warp {
            planes: vec![[1.0, 0.0, 0.0, 0.0, 0.0, 0.0]],
            radial: Radial::Even,
            centre: [0.5; 2],
        });
        let warped = raw.develop().unwrap().pixels;
        let most = plain.iter().zip(&warped).map(|(a, b)| a.abs_diff(*b)).max();
        expect_that!(most, some(le(1)));
        expect_that!(plain[0], lt(plain[plain.len() - 1] - 50));
    }

    /// A run that is nothing but the bad value is mended as well.
    #[gtest]
    fn a_row_of_bad_pixels_is_mended() {
        let mut data: Vec<u16> = (0..25).map(|i| 10 + i).collect();
        data[10..15].fill(0);
        let params = Params::default().u(&[0, 0]).0;
        run(1, FIX_BAD_PIXELS_CONSTANT, &params, &mut data, 5).unwrap();
        expect_that!(data[10..15], eq(&[20, 21, 22, 23, 24]));
    }
}
