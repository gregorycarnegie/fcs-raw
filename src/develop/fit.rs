//! Colour for camera files that carry no colour matrix, fitted to the camera's own
//! rendering of the shot: the JPEG preview nearly every RAW file embeds. A 3x3 matrix from
//! the camera's channels to linear sRGB is fitted by least squares over a coarse grid of
//! cells, so white balance, colour and exposure come out close to what the camera rendered,
//! from the file itself rather than from a table of cameras.

use crate::codecs::jpeg_strips;
use crate::develop::DEFAULT_TONE_CURVE;
use crate::develop::color::{self, Matrix};
use crate::{Cfa, Raw, Rgb8};
use rayon::prelude::*;
use std::sync::OnceLock;
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::{colorspace::ColorSpace, options::DecoderOptions};

/// Cells across and down the image that the fit compares.
const GRID: (usize, usize) = (48, 32);

/// Previews narrower than this are a last resort: their cells blur across edges.
const SMALL: usize = 300;

/// What the fit decides: a colour matrix and neutral for [`Raw`], and its exposure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fitted {
    pub xyz_to_cam: Matrix,
    pub neutral: [f32; 3],
    pub exposure: f32,
}

/// The previews a raw's colour is fitted to: JPEG streams, the smallest of at least
/// [`SMALL`] pixels across first as it decodes fastest, then uncompressed RGB thumbnails.
/// Each is decoded and averaged once, however many readings of the raw's filter are fitted
/// against it; the first JPEG can be done ahead, while the raw itself decodes.
pub(crate) struct Previews<'a> {
    jpegs: Vec<&'a [u8]>,
    thumbnails: &'a [Rgb8],
    /// The maker's typical matrix.
    pub(crate) prior: &'static Matrix,
    /// The camera's neutral as the file states it, for a preview without colour or none.
    pub(crate) as_shot: Option<[f32; 3]>,
    /// Each preview averaged for a raw that is taller than wide, and for one that is not.
    seen: Vec<[OnceLock<Option<Seen>>; 2]>,
}

impl<'a> Previews<'a> {
    /// `make` as the file says it, empty where it does not.
    pub(crate) fn new(jpegs: &[&'a [u8]], thumbnails: &'a [Rgb8], make: &str) -> Self {
        let mut sized: Vec<(usize, &[u8])> = jpegs
            .iter()
            .filter_map(|&jpeg| Some((crate::rendered::size(jpeg)?.0, jpeg)))
            .collect();
        sized.sort_by_key(|&(w, _)| (w < SMALL, if w < SMALL { usize::MAX - w } else { w }));
        let jpegs: Vec<&[u8]> = sized.into_iter().take(3).map(|(_, jpeg)| jpeg).collect();
        Self {
            seen: (0..jpegs.len() + thumbnails.len())
                .map(|_| Default::default())
                .collect(),
            jpegs,
            thumbnails,
            prior: prior_of(make),
            as_shot: None,
        }
    }

    /// Decode the first JPEG that decodes, which a fit tries first, to have it ready when
    /// the raw is, which is taken to be no taller than wide.
    pub(crate) fn prefetch(&self) {
        (0..self.jpegs.len()).find(|&k| self.seen(k, true).is_some());
    }

    fn seen(&self, k: usize, landscape: bool) -> Option<&Seen> {
        let look = || {
            let untone = inverse_tone(&DEFAULT_TONE_CURVE);
            match k.checked_sub(self.jpegs.len()) {
                None => seen_jpeg(self.jpegs[k], landscape, &untone),
                Some(t) => Some(seen(&self.thumbnails[t], landscape, &untone)),
            }
        };
        self.seen[k][usize::from(landscape)]
            .get_or_init(look)
            .as_ref()
    }

    /// How many previews there are to fit to.
    pub(crate) fn len(&self) -> usize {
        self.seen.len()
    }

    /// Fit `raw`, in any reading of its filter, to preview `k`, when that decodes and fits.
    /// Returned with how far the fit is off, relative to the image's energy. One far from the
    /// camera's stated neutral is wrong, but for full colour, which may be balanced already.
    /// `taken` keeps the raw's averages from one reading of its filter to the next.
    pub(crate) fn fit(&self, raw: &Raw, k: usize, taken: &mut Taken) -> Option<(Fitted, f32)> {
        if raw.cpp == 1 && raw.cfa.is_none() {
            return None;
        }
        let landscape = raw.crop.2 >= raw.crop.3;
        fit_seen(
            raw,
            self.seen(k, landscape)?,
            taken,
            self.prior,
            self.as_shot,
        )
        .filter(|(f, _)| raw.cpp == 3 || self.as_shot.is_none_or(|n| alike(f.neutral, n)))
    }
}

/// A raw's cells by the 2x2 filter it was read with and the area they cover.
pub(crate) type Taken = Vec<(Option<[u8; 4]>, Area, Vec<Option<[f32; 3]>>)>;

/// White balance for a file without a usable preview: by the camera's neutral `as_shot`, or
/// else (or for full colour, which may be balanced already) the grey world, balanced so the
/// image's mean is grey; then `prior`, but for full colour, taken as sRGB (Kodak's YCbCr dumps).
pub(crate) fn unseen(raw: &Raw, prior: &Matrix, as_shot: Option<[f32; 3]>) -> Option<Fitted> {
    let (_, _, w, h) = raw.crop;
    let cells = raw_cells(raw, crop_area(raw, w as usize, h as usize), GRID)?;
    let mut sum = [0.0f64; 3];
    for c in cells.iter().flatten() {
        (0..3).for_each(|k| sum[k] += f64::from(c[k]));
    }
    if let Some(neutral) = as_shot.filter(|_| raw.cpp == 1) {
        sum = neutral.map(f64::from);
    }
    let top = sum.iter().copied().fold(0.0, f64::max);
    if top <= 0.0 || sum.iter().any(|&s| s <= 0.0) {
        return None;
    }
    let neutral = sum.map(|s| (s / top) as f32);
    Some(Fitted {
        xyz_to_cam: color::xyz_to_cam_for(if raw.cpp == 3 {
            &color::IDENTITY
        } else {
            prior
        })?,
        neutral,
        exposure: 0.0,
    })
}

/// How previews are decoded.
fn preview_options() -> DecoderOptions {
    DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGB)
        .set_max_width(16_384)
        .set_max_height(16_384)
}

/// A preview JPEG decoded to RGB, or `None` when it does not decode.
fn decode_preview(jpeg: &[u8]) -> Option<Rgb8> {
    let mut decoder = JpegDecoder::new_with_options(std::io::Cursor::new(jpeg), preview_options());
    decoder.decode_headers().ok()?;
    let (width, height) = decoder.dimensions()?;
    let pixels = decoder.decode().ok()?;
    (pixels.len() == width * height * 3).then_some(Rgb8 {
        width,
        height,
        pixels,
    })
}

/// A region of the active area: left, top, width, height.
type Area = (usize, usize, usize, usize);

/// The crop, narrowed to `aspect_w`:`aspect_h` about its centre, its corner kept on the
/// filter's even rows and columns.
fn crop_area(raw: &Raw, aspect_w: usize, aspect_h: usize) -> Area {
    let (cx, cy, cw, ch) = raw.crop;
    let (cx, cy, cw, ch) = (cx as usize, cy as usize, cw as usize, ch as usize);
    let (w, h) = if cw * aspect_h > ch * aspect_w {
        (ch * aspect_w / aspect_h.max(1), ch)
    } else {
        (cw, cw * aspect_h / aspect_w.max(1))
    };
    let (x, y) = (cx + (cw - w) / 2, cy + (ch - h) / 2);
    (x & !1, y & !1, w, h)
}

/// The places of a filter quad.
const QUAD: [(usize, usize); 4] = [(0, 0), (0, 1), (1, 0), (1, 1)];

/// Of the samples at one place of a cell's quads: their sum, the largest, and how many are 0.
#[derive(Clone, Copy, Default)]
struct Tally {
    sum: u64,
    most: u16,
    zeros: u32,
}

/// Take in a row's samples at the two places it has of a cell's quads. A `u32` holds the sum of
/// a row: the quads of a wide cell are taken further apart.
fn tally<'a>(places: &mut [Tally], pairs: impl Iterator<Item = &'a [u16; 2]>) {
    let (mut sum, mut most, mut zeros) = ([0u32; 2], [0u16; 2], [0u32; 2]);
    for pair in pairs {
        for x in 0..2 {
            sum[x] += u32::from(pair[x]);
            most[x] = most[x].max(pair[x]);
            zeros[x] += u32::from(pair[x] == 0);
        }
    }
    for (x, place) in places.iter_mut().enumerate() {
        place.sum += u64::from(sum[x]);
        place.most = place.most.max(most[x]);
        place.zeros += zeros[x];
    }
}

/// [`raw_cells`] where every quad of a cell has the colours and levels of its first: `gx` x `gy`
/// cells of `cw` x `ch` from (`ax`, `ay`), a quad every `step`. Samples are added up as they are,
/// a place of the quad at a time, and scaled after.
fn filter_cells(
    raw: &Raw,
    cfa: Cfa,
    (x0, y0): (usize, usize),
    (ax, ay, cw, ch): Area,
    (gx, gy): (usize, usize),
    step: usize,
) -> Vec<Option<[f32; 3]>> {
    let row_of_cells = |j: usize| {
        let top = ay + j * ch;
        let mut cells = vec![[Tally::default(); 4]; gx];
        let quads = (ch - 1).div_ceil(step);
        for y in (top..top + ch - 1).step_by(step) {
            for dy in 0..2 {
                let row = &raw.data[(y0 + y + dy) * raw.width + x0 + ax..][..gx * cw];
                for (cell, row) in cells.iter_mut().zip(row.chunks_exact(cw)) {
                    let places = &mut cell[2 * dy..][..2];
                    if step == 2 {
                        tally(places, row.as_chunks().0.iter());
                    } else {
                        tally(places, row.chunks(step).filter_map(|c| c.first_chunk()));
                    }
                }
            }
        }
        let n = (quads * (cw - 1).div_ceil(step)) as f32;
        cells.into_iter().enumerate().map(move |(i, places)| {
            let (mut sum, mut count) = ([0.0f32; 3], [0.0f32; 3]);
            let (mut clipped, mut zeros) = (false, 0);
            for ((dy, dx), place) in QUAD.into_iter().zip(places) {
                let (y, x) = (top + dy, ax + i * cw + dx);
                let black = raw.black.at(y, x, 0, 1);
                let span = (raw.white[0] - black).max(1.0);
                let c = usize::from(cfa.at(y, x));
                sum[c] += (place.sum as f64 / f64::from(n) - f64::from(black)) as f32 / span;
                count[c] += 1.0;
                clipped |= (f32::from(place.most) - black) / span > 0.95;
                zeros += if black > 0.0 { place.zeros } else { 0 };
            }
            (!clipped && 2.0 * zeros as f32 <= 4.0 * n && count.iter().all(|&n| n > 0.0))
                .then(|| [0, 1, 2].map(|c| sum[c] / count[c]))
        })
    };
    (0..gy)
        .into_par_iter()
        .flat_map_iter(row_of_cells)
        .collect()
}

/// Each cell's mean of every camera channel, black 0 and white 1; `None` for a cell that
/// nears clipping, as clipped samples no longer measure colour, or that is mostly zeros under
/// a black level above them: what a damaged file is filled with (a stray zero is a dead
/// pixel and counts as it always has).
fn raw_cells(
    raw: &Raw,
    (ax, ay, aw, ah): Area,
    (gx, gy): (usize, usize),
) -> Option<Vec<Option<[f32; 3]>>> {
    let (x0, y0) = (raw.active_area.0 as usize, raw.active_area.1 as usize);
    let (cw, ch) = (aw / gx, ah / gy);
    if cw < 2 || ch < 2 {
        return None;
    }
    // About a thousand filter quads a cell, on even rows and columns.
    let step = ((cw * ch / 4000) as f64).sqrt().max(1.0) as usize * 2;
    let cpp = raw.cpp;
    // A place's black level and its span to white.
    let levels = |y: usize, x: usize, s: usize| {
        let black = raw.black.at(y, x, s, cpp);
        (black, (raw.white[s] - black).max(1.0))
    };
    // The sample, black 0 and white 1, and whether it is a zero under the black level.
    let sample = |y: usize, x: usize, s: usize, (black, span): (f32, f32)| -> (f32, bool) {
        let v = raw.data[((y0 + y) * raw.width + x0 + x) * cpp + s];
        ((f32::from(v) - black) / span, v == 0 && black > 0.0)
    };
    // Whether every quad of a cell has the same colours and levels.
    let (rows, cols) = raw.black.repeat;
    let (across, down) = raw.cfa.map_or((1, 1), |cfa| cfa.size());
    let steady = raw.black.rows.is_empty()
        && raw.black.cols.is_empty()
        && [rows, cols, across, down]
            .iter()
            .all(|&n| step.is_multiple_of(n));
    if let (Some(cfa), true) = (raw.cfa, steady) {
        return Some(filter_cells(
            raw,
            cfa,
            (x0, y0),
            (ax, ay, cw, ch),
            (gx, gy),
            step,
        ));
    }
    // Cells are independent, and each sums in the same order on whichever thread takes it.
    let cells = (0..gx * gy)
        .into_par_iter()
        .map(|cell| {
            let (i, j) = (cell % gx, cell / gx);
            let (left, top) = (ax + i * cw, ay + j * ch);
            let mut sum = [0.0f32; 3];
            let mut count = [0u32; 3];
            let (mut clipped, mut zeros) = (false, 0u32);
            for y in (top..top + ch - 1).step_by(step) {
                for x in (left..left + cw - 1).step_by(step) {
                    let mut add = |c: usize, (v, zero): (f32, bool)| {
                        clipped |= v > 0.95;
                        zeros += u32::from(zero);
                        sum[c] += v;
                        count[c] += 1;
                    };
                    match raw.cfa {
                        Some(cfa) => {
                            for (dy, dx) in QUAD {
                                let (y, x) = (y + dy, x + dx);
                                add(usize::from(cfa.at(y, x)), sample(y, x, 0, levels(y, x, 0)));
                            }
                        }
                        None => (0..3).for_each(|s| add(s, sample(y, x, s, levels(y, x, s)))),
                    }
                }
            }
            (!clipped && 2 * zeros <= count.iter().sum() && count.iter().all(|&n| n > 0))
                .then(|| [0, 1, 2].map(|c| sum[c] / count[c] as f32))
        })
        .collect();
    Some(cells)
}

/// The preview without the black bars some cameras pad their thumbnails with.
fn trim_bars(p: &Rgb8) -> Area {
    let dark_row = |y: usize| {
        p.pixels[y * p.width * 3..(y + 1) * p.width * 3]
            .iter()
            .all(|&v| v <= 8)
    };
    let dark_col = |x: usize| {
        (0..p.height).all(|y| {
            p.pixels[(y * p.width + x) * 3..][..3]
                .iter()
                .all(|&v| v <= 8)
        })
    };
    let top = (0..p.height / 4).take_while(|&y| dark_row(y)).count();
    let bottom = (0..p.height / 4)
        .take_while(|&y| dark_row(p.height - 1 - y))
        .count();
    let left = (0..p.width / 4).take_while(|&x| dark_col(x)).count();
    let right = (0..p.width / 4)
        .take_while(|&x| dark_col(p.width - 1 - x))
        .count();
    (left, top, p.width - left - right, p.height - top - bottom)
}

/// Each cell's linear mean, the tone curve undone; `None` where the preview clipped or is
/// too dark to say anything.
fn preview_cells(
    p: &Rgb8,
    (ax, ay, aw, ah): Area,
    (gx, gy): (usize, usize),
    untone: &(impl Fn([f32; 3]) -> [f32; 3] + Sync),
) -> Vec<Option<[f32; 3]>> {
    let linear = linear();
    (0..gy)
        .into_par_iter()
        .flat_map_iter(|j| {
            let (y0, y1) = (ay + j * ah / gy, ay + (j + 1) * ah / gy);
            let mut cells = Cells::default();
            for y in y0..y1 {
                cells.add(&p.pixels[(y * p.width + ax) * 3..][..aw * 3], gx, &linear);
            }
            cells.means(gx, aw, y1 - y0, untone)
        })
        .collect()
}

/// What a preview's levels stand for, linear.
fn linear() -> [f32; 256] {
    std::array::from_fn(|v| srgb_decode(v as f32 / 255.0))
}

/// A row of cells being averaged.
#[derive(Default)]
struct Cells {
    /// Each cell's channels added up,
    sums: Vec<[f32; 3]>,
    /// and how many of its pixels near clipping.
    clipped: Vec<usize>,
}

impl Cells {
    /// Be `gx` cells, if not so already.
    fn make(&mut self, gx: usize) {
        self.sums.resize(gx, [0.0; 3]);
        self.clipped.resize(gx, 0);
    }

    /// Take in a row of pixels, cut into `gx` cells.
    fn add(&mut self, row: &[u8], gx: usize, linear: &[f32; 256]) {
        self.make(gx);
        let across = row.len() / 3;
        let cells = self.sums.iter_mut().zip(&mut self.clipped);
        for (i, (sum, clipped)) in cells.enumerate() {
            let cell = &row[i * across / gx * 3..(i + 1) * across / gx * 3];
            let ([mut r, mut g, mut b], mut near) = (*sum, 0);
            for px in cell.as_chunks::<3>().0 {
                near += usize::from(px[0].max(px[1]).max(px[2]) >= 250);
                r += linear[usize::from(px[0])];
                g += linear[usize::from(px[1])];
                b += linear[usize::from(px[2])];
            }
            *sum = [r, g, b];
            *clipped += near;
        }
    }

    /// The means of the `gx` cells of rows `across` pixels long, `down` of them.
    fn means(
        mut self,
        gx: usize,
        across: usize,
        down: usize,
        untone: impl Fn([f32; 3]) -> [f32; 3],
    ) -> Vec<Option<[f32; 3]>> {
        self.make(gx);
        let cells = self.sums.into_iter().zip(self.clipped).enumerate();
        cells
            .map(|(i, (sum, clipped))| {
                let n = (((i + 1) * across / gx - i * across / gx) * down).max(1);
                let mean = sum.map(|s| s / n as f32);
                (clipped * 20 < n && mean.iter().sum::<f32>() > 0.01).then(|| untone(mean))
            })
            .collect()
    }
}

fn srgb_decode(v: f32) -> f32 {
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// The inverse, on linear sRGB, of what developing does with the tone curve through `points`: it
/// is [`color::rgb_tone`]'s, in ProPhoto. Undone channel by channel, a blue sky turns purple.
fn inverse_tone(points: &[[f32; 2]]) -> impl Fn([f32; 3]) -> [f32; 3] + use<> {
    let table = color::tone_table(points);
    let n = table.len() - 1;
    let undone = move |y: f32| {
        let i = table.partition_point(|&t| t < y).clamp(1, n);
        let (a, b) = (table[i - 1], table[i]);
        let f = if b > a {
            ((y - a) / (b - a)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (i as f32 - 1.0 + f) / n as f32
    };
    let into = color::prophoto_from_srgb();
    let back = color::inverse(&into).unwrap_or(color::IDENTITY);
    move |rgb| {
        let toned = color::apply(&into, rgb);
        let (lo, hi) = toned
            .iter()
            .fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        let (from, to) = (undone(lo), undone(hi));
        // Every channel keeps its place between the least and the most.
        let slope = (to - from) / (hi - lo).max(f32::MIN_POSITIVE);
        color::apply(&back, toned.map(|v| from + slope * (v - lo)))
    }
}

/// A preview averaged over the grid, read the way round the raw's crop allows: the turns
/// to try, the shape of its picture, and its cells, `grid` across and down.
struct Seen {
    turns: &'static [u8],
    size: (usize, usize),
    grid: (usize, usize),
    cells: Vec<Option<[f32; 3]>>,
}

impl Seen {
    /// Of a picture of `size`, whose `cells` over a grid are asked for.
    fn new(
        (pw, ph): (usize, usize),
        landscape: bool,
        cells: impl FnOnce((usize, usize)) -> Vec<Option<[f32; 3]>>,
    ) -> Self {
        let (gx, gy) = GRID;
        // Both turns of a pair see the preview the same shape, so they share its cells.
        let (turns, size, grid): (&[u8], _, _) = if (pw >= ph) == landscape {
            (&[0, 2], (pw, ph), (gx, gy))
        } else {
            (&[1, 3], (ph, pw), (gy, gx))
        };
        Self {
            turns,
            size,
            grid,
            cells: cells(grid),
        }
    }
}

fn seen(preview: &Rgb8, landscape: bool, untone: &(impl Fn([f32; 3]) -> [f32; 3] + Sync)) -> Seen {
    let bars = trim_bars(preview);
    Seen::new((bars.2, bars.3), landscape, |grid| {
        preview_cells(preview, bars, grid, untone)
    })
}

/// [`seen`] of a preview JPEG. A large one is averaged a few rows at a time as they decode, while
/// they are in the cache: its pixels are never all in memory.
fn seen_jpeg(
    jpeg: &[u8],
    landscape: bool,
    untone: &(impl Fn([f32; 3]) -> [f32; 3] + Sync),
) -> Option<Seen> {
    seen_in_bands(jpeg, landscape, untone)
        .or_else(|| Some(seen(&decode_preview(jpeg)?, landscape, untone)))
}

/// [`seen_jpeg`] for one of which [`strips`] can make bands, and that has no bars to trim.
fn seen_in_bands(
    jpeg: &[u8],
    landscape: bool,
    untone: &(impl Fn([f32; 3]) -> [f32; 3] + Sync),
) -> Option<Seen> {
    /// A row of cells, and whether the edges the band has are dark: left, right, top, bottom.
    #[derive(Default)]
    struct Band(Cells, Option<[bool; 4]>);

    let options = preview_options();
    let mut decoder = JpegDecoder::new_with_options(std::io::Cursor::new(jpeg), options);
    decoder.decode_headers().ok()?;
    let (w, h) = decoder.dimensions()?;
    let linear = linear();
    let mut edges = [true, true, false, false];
    let mut all = Some(());
    let seen = Seen::new((w, h), landscape, |(gx, gy)| {
        let cuts: Vec<usize> = (0..=gy).map(|j| j * h / gy).collect();
        let bands = jpeg_strips::bands(jpeg, options, &cuts, |band: &mut Band, y, rows| {
            let edges = band.1.get_or_insert([true, true, false, false]);
            let dark = |px: &[u8]| px.iter().all(|&v| v <= 8);
            for (y, row) in (y..).zip(rows.chunks_exact(w * 3)) {
                band.0.add(row, gx, &linear);
                edges[0] &= dark(&row[..3]);
                edges[1] &= dark(&row[w * 3 - 3..]);
                edges[2] |= y == 0 && dark(row);
                edges[3] |= y == h - 1 && dark(row);
            }
        });
        let Some(bands) = bands else {
            all = None;
            return Vec::new();
        };
        let cells = bands
            .into_iter()
            .zip(cuts.windows(2))
            .flat_map(|(band, cut)| {
                if let Some([left, right, top, bottom]) = band.1 {
                    edges[0] &= left;
                    edges[1] &= right;
                    edges[2] |= top;
                    edges[3] |= bottom;
                }
                band.0.means(gx, w, cut[1] - cut[0], untone)
            });
        cells.collect()
    });
    all.filter(|()| edges == [false; 4]).map(|()| seen)
}

/// Fit to one averaged preview, trying each turn its shape allows. One without any colour (the
/// camera was set to black and white) gives the exposure alone.
fn fit_seen(
    raw: &Raw,
    seen: &Seen,
    taken: &mut Taken,
    prior: &Matrix,
    as_shot: Option<[f32; 3]>,
) -> Option<(Fitted, f32)> {
    let (gx, gy) = GRID;
    let area = crop_area(raw, seen.size.0, seen.size.1);
    let filter = raw.cfa.and_then(|cfa| cfa.as_bayer());
    let swapped = filter.map(|f| f.map(|c| 2 - c));
    let known = |f| taken.iter().position(|(by, of, _)| (*by, *of) == (f, area));
    // The same filter with red and blue the other way round has the same cells but for that.
    let (at, swap) = match (known(filter), known(swapped)) {
        (Some(at), _) => (at, false),
        (None, Some(at)) => (at, true),
        (None, None) => {
            taken.push((filter, area, raw_cells(raw, area, GRID)?));
            (taken.len() - 1, false)
        }
    };
    let cell = |k: usize| {
        let [r, g, b] = taken[at].2[k]?;
        Some(if swap { [b, g, r] } else { [r, g, b] })
    };
    let colourless = seen.cells.iter().flatten().all(is_grey);
    seen.turns
        .iter()
        .filter_map(|&turn| {
            let pairs: Vec<([f32; 3], [f32; 3])> = (0..gy)
                .flat_map(|j| (0..gx).map(move |i| (i, j)))
                .filter_map(|(i, j)| {
                    let (pi, pj) = match turn {
                        0 => (i, j),
                        1 => (gy - 1 - j, i),
                        2 => (gx - 1 - i, gy - 1 - j),
                        _ => (j, gx - 1 - i),
                    };
                    Some((cell(j * gx + i)?, seen.cells[pj * seen.grid.0 + pi]?))
                })
                .collect();
            match colourless {
                false => solve(&pairs, prior, LEAN),
                true => balanced(&pairs, prior, as_shot.filter(|_| raw.cpp == 1)),
            }
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .and_then(|(m, residual)| Some((fitted(&m)?, residual)))
}

/// A typical balanced-camera to linear sRGB matrix: the median over the camera DNGs of the
/// raw.pixls.us archive (169 files) of their matrices, rows scaled to sum to one. The fit
/// leans on it where a scene has too little colour to pin a matrix down.
const PRIOR: Matrix = [
    [1.465, -0.440, -0.025],
    [-0.217, 1.443, -0.226],
    [0.011, -0.562, 1.551],
];

/// The same per maker, as the camera's make starts: halfway from [`PRIOR`] to the median matrix
/// of the maker's cameras in rawtoaces-data (22 Canon, 11 Nikon, 11 Sony, 3 Fujifilm and one
/// Panasonic), least-squares fitted under D65 from their measured spectral sensitivities.
/// Whole, those oversaturate: halved they came closest to a ColorChecker in 31 photos, each
/// judged without its own model's data (median CIEDE2000 6.0, against 7.2 for `PRIOR`).
const MAKERS: [(&str, Matrix); 5] = [
    (
        "canon",
        [
            [1.712, -0.804, 0.092],
            [-0.186, 1.544, -0.358],
            [0.034, -0.600, 1.566],
        ],
    ),
    (
        "nikon",
        [
            [1.636, -0.602, -0.034],
            [-0.183, 1.533, -0.350],
            [0.039, -0.567, 1.528],
        ],
    ),
    (
        "sony",
        [
            [1.727, -0.683, -0.044],
            [-0.191, 1.564, -0.373],
            [0.033, -0.566, 1.533],
        ],
    ),
    (
        "fujifilm",
        [
            [1.501, -0.449, -0.052],
            [-0.199, 1.554, -0.355],
            [0.035, -0.560, 1.525],
        ],
    ),
    (
        "panasonic",
        [
            [1.726, -0.700, -0.026],
            [-0.239, 1.623, -0.384],
            [0.066, -0.650, 1.584],
        ],
    ),
];

/// The typical matrix of a camera of this make.
pub(crate) fn prior_of(make: &str) -> &'static Matrix {
    let make = make.to_ascii_lowercase();
    let known = MAKERS.iter().find(|(name, _)| make.starts_with(name));
    known.map_or(&PRIOR, |(_, matrix)| matrix)
}

/// How many times a fitted neutral may be the one the camera states. Of 1,250 files that
/// state one, all but seven came within half a stop: a DiMAGE 5 whose own preview is green, the
/// P20+'s four with a wrong filter, and two damaged files.
const APART: f32 = 1.5;

/// Whether two neutrals are the same white, near enough.
fn alike(a: [f32; 3], b: [f32; 3]) -> bool {
    let near = |c: usize| {
        let times = a[c] * b[1] / (a[1] * b[c]);
        times.max(1.0 / times) < APART
    };
    near(0) && near(2)
}

/// How hard the fit leans on its prior, against the camera data's own energy, as few scenes
/// hold enough colours to pin a matrix down. Of 1331 raw.pixls.us files, 0.1 brings 338 closer
/// to their cameras' published matrices than 0.05 did and 93 further away; more still draws
/// old CCD cameras, least like the prior, off their own colour.
const LEAN: f64 = 0.1;

/// The most it leans while judging how well a filter or a turn fits: harder, and wrong
/// filters begin to win (the DC120's, the P20+'s).
const LEAN_JUDGING: f64 = 0.05;

/// The 3x3 system `a x = b`, in f64.
fn solve3(a: [[f64; 3]; 3], b: [f64; 3]) -> Option<[f64; 3]> {
    let det = |m: [[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d = det(a);
    if d.abs() < 1e-18 || !d.is_finite() {
        return None;
    }
    // Cramer's rule: column k replaced by b.
    Some([0, 1, 2].map(|k| {
        let mut m = a;
        (0..3).for_each(|r| m[r][k] = b[r]);
        det(m) / d
    }))
}

/// Whether a colour's parts are equal, but for a JPEG's rounding.
fn is_grey(c: &[f32; 3]) -> bool {
    let (low, high) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    high - low <= 0.02 * high.max(0.02)
}

/// The matrix taking camera to a target without colour: `prior`, balanced by the camera's
/// `neutral` or else the mean, as bright as the target. The residual is none, as no reading of
/// the filter can be told from another.
fn balanced(
    pairs: &[([f32; 3], [f32; 3])],
    prior: &Matrix,
    neutral: Option<[f32; 3]>,
) -> Option<(Matrix, f32)> {
    if pairs.len() < 40 {
        return None;
    }
    let mean = || [0, 1, 2].map(|c| pairs.iter().map(|(r, _)| r[c]).sum::<f32>());
    let neutral = neutral.unwrap_or_else(mean);
    if neutral.iter().any(|&n| n <= 0.0) {
        return None;
    }
    let m = color::mul(prior, &color::diag(neutral.map(|n| 1.0 / n)));
    let light = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let (a, b) = pairs.iter().fold((0.0, 0.0), |(a, b), (r, t)| {
        let y = light(color::apply(&m, *r));
        (a + y * light(*t), b + y * y)
    });
    let lift = a / b;
    (lift.is_finite() && lift > 0.0).then(|| (m.map(|row| row.map(|v| v * lift)), 0.0))
}

/// The matrix taking camera to target, in two steps: white-balance gains through
/// `prior`, which a grey scene still pins down; then every coefficient, leaning on the
/// balanced prior by `lean`. Fitted again without the fifth of cells it fits worst
/// (edges, misregistration); returned with the relative residual of the fit that judges.
fn solve(pairs: &[([f32; 3], [f32; 3])], prior: &Matrix, lean: f64) -> Option<(Matrix, f32)> {
    if pairs.len() < 40 {
        return None;
    }
    let once = |pairs: &[&([f32; 3], [f32; 3])], lean: f64| -> Option<Matrix> {
        // Gains g: target_k = sum_c prior[k][c] g_c r_c.
        let (mut a, mut b) = ([[0.0f64; 3]; 3], [0.0f64; 3]);
        for (r, t) in pairs {
            for k in 0..3 {
                let row = [0, 1, 2].map(|c| f64::from(prior[k][c]) * f64::from(r[c]));
                for p in 0..3 {
                    b[p] += row[p] * f64::from(t[k]);
                    (0..3).for_each(|q| a[p][q] += row[p] * row[q]);
                }
            }
        }
        let gains = solve3(a, b)?;
        if gains.iter().any(|&g| g.is_nan() || g <= 0.0) {
            return None;
        }
        let prior = prior.map(|row| [0, 1, 2].map(|c| f64::from(row[c]) * gains[c]));
        // Every coefficient: (R'R + lean I) m_k = R't_k + lean prior_k.
        let mut rr = [[0.0f64; 3]; 3];
        let mut rt = [[0.0f64; 3]; 3];
        for (r, t) in pairs {
            for p in 0..3 {
                for q in 0..3 {
                    rr[p][q] += f64::from(r[p]) * f64::from(r[q]);
                    rt[q][p] += f64::from(r[p]) * f64::from(t[q]);
                }
            }
        }
        let lean = lean * (rr[0][0] + rr[1][1] + rr[2][2]) / 3.0;
        (0..3).for_each(|p| rr[p][p] += lean);
        let rows: Option<Vec<[f64; 3]>> = (0..3)
            .map(|k| solve3(rr, [0, 1, 2].map(|p| rt[k][p] + lean * prior[k][p])))
            .collect();
        let rows = rows?;
        Some([0, 1, 2].map(|k| rows[k].map(|v| v as f32)))
    };
    let err = |m: &Matrix, (r, t): &([f32; 3], [f32; 3])| {
        let o = color::apply(m, *r);
        (0..3).map(|k| (o[k] - t[k]).powi(2)).sum::<f32>()
    };
    let all: Vec<_> = pairs.iter().collect();
    let judging = lean.min(LEAN_JUDGING);
    let first = once(&all, judging)?;
    let mut ranked: Vec<_> = pairs.iter().map(|p| (err(&first, p), p)).collect();
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
    let kept: Vec<_> = ranked[..ranked.len() * 4 / 5]
        .iter()
        .map(|&(_, p)| p)
        .collect();
    let m = once(&kept, judging)?;
    let energy: f32 = kept
        .iter()
        .map(|(_, t)| t.iter().map(|v| v * v).sum::<f32>())
        .sum();
    let residual: f32 = kept.iter().map(|p| err(&m, p)).sum();
    Some((once(&kept, lean)?, residual / energy.max(1e-9)))
}

/// The matrix taking camera colour to linear sRGB, as [`Raw`] holds colour: the camera's
/// neutral is what the matrix takes to white, and the exposure makes up what white balance
/// scaled away (see `develop`, which balances by the neutral before the matrix).
fn fitted(m: &Matrix) -> Option<Fitted> {
    let neutral = color::apply(&color::inverse(m)?, [1.0; 3]);
    if neutral.iter().any(|&n| !(n.is_finite() && n > 0.0)) {
        return None;
    }
    let top = neutral.iter().copied().fold(0.0, f32::max);
    let to_srgb = color::mul(m, &color::diag(neutral));
    Some(Fitted {
        xyz_to_cam: color::xyz_to_cam_for(&to_srgb)?,
        neutral,
        exposure: (-top.log2()).clamp(-4.0, 4.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Black;
    use googletest::prelude::*;

    /// A flat-field `raw` whose cells are the camera colours `cam(i, j)`, on an RGGB filter.
    fn mosaic(width: usize, height: usize, cam: impl Fn(usize, usize) -> [f32; 3]) -> Raw {
        let cfa = [0, 1, 1, 2];
        let data = (0..width * height)
            .map(|p| {
                let (x, y) = (p % width, p / width);
                let c = cam(x * GRID.0 / width, y * GRID.1 / height)
                    [usize::from(cfa[(y & 1) * 2 + (x & 1)])];
                (c * 1000.0) as u16
            })
            .collect();
        Raw {
            lens: None,
            width,
            height,
            cpp: 1,
            data,
            cfa: Some(Cfa::bayer(cfa)),
            active_area: (0, 0, width as u32, height as u32),
            crop: (0, 0, width as u32, height as u32),
            black: Black {
                repeat: (1, 1),
                levels: vec![0.0],
                ..Black::default()
            },
            white: [1000.0; 3],
            neutral: [1.0; 3],
            xyz_to_cam: None,
            hue_sat_map: None,
            look_table: None,
            tone_curve: None,
            exposure: 0.0,
            floats: None,
            recover_highlights: false,
            warp: None,
            late: Default::default(),
            profile: None,
            color_source: Default::default(),
            corrected: Default::default(),
            noise: None,
            orientation: 1,
            partial: false,
            source: crate::Source::Mosaic,
            shot: crate::Shot::default(),
        }
    }

    /// Distinct, unclipped colours across the grid.
    fn scene(i: usize, j: usize) -> [f32; 3] {
        let h = (i * 7 + j * 13) % 29;
        [
            0.1 + 0.02 * (h % 7) as f32,
            0.15 + 0.03 * (h % 5) as f32,
            0.05 + 0.015 * (h % 11) as f32,
        ]
    }

    /// The preview a camera would render of `raw` (whose cells are `cam`) through `m`,
    /// rotated by `turn` quarter turns.
    fn render(raw: &Raw, cam: impl Fn(usize, usize) -> [f32; 3], m: &Matrix, turn: u8) -> Rgb8 {
        let (w, h) = (raw.width / 4, raw.height / 4);
        let encode = |v: f32| {
            let v = v.clamp(0.0, 1.0);
            let s = if v <= 0.003_130_8 {
                v * 12.92
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            };
            (s * 255.0 + 0.5) as u8
        };
        let at =
            |x: usize, y: usize| color::apply(m, cam(x * GRID.0 / w, y * GRID.1 / h)).map(encode);
        let (ow, oh) = if turn.is_multiple_of(2) {
            (w, h)
        } else {
            (h, w)
        };
        let mut pixels = Vec::with_capacity(ow * oh * 3);
        for oy in 0..oh {
            for ox in 0..ow {
                let (x, y) = match turn {
                    0 => (ox, oy),
                    1 => (oy, h - 1 - ox),
                    2 => (w - 1 - ox, h - 1 - oy),
                    _ => (w - 1 - oy, ox),
                };
                pixels.extend(at(x, y));
            }
        }
        Rgb8 {
            width: ow,
            height: oh,
            pixels,
        }
    }

    /// Cells of odd sizes, so that they start on every place of the filter, with every kind of
    /// sample that a cell is kept or refused for. Black levels by row, here of nothing, take the
    /// path that scales a sample at a time.
    #[rstest::rstest]
    #[case::every_quad((21, 17))]
    #[case::every_other_quad((133, 129))]
    fn cells_added_up_whole_match_those_scaled_a_sample_at_a_time(
        #[case] (cw, ch): (usize, usize),
    ) {
        let (gx, gy, x0, y0, ax, ay) = (3, 2, 3, 1, 2, 4);
        let (w, h) = (x0 + ax + gx * cw + 1, y0 + ay + gy * ch + 1);
        let levels = [0.0, 20.0, 30.0, 40.0];
        let mut raw = mosaic(w, h, |_, _| [0.0; 3]);
        for (p, v) in raw.data.iter_mut().enumerate() {
            let (x, y) = ((p % w).wrapping_sub(x0), (p / w).wrapping_sub(y0));
            let cell = y.wrapping_sub(ay) / ch * gx + x.wrapping_sub(ax) / cw;
            *v = match (cell, (y & 1) * 2 + (x & 1)) {
                (1, 1) => 1000,  // clipped
                (2, 0) => 950,   // as bright as is kept
                (2, 3) => 940,   // kept for the black level it has
                (3, 1) => 0,     // a quarter zeros, kept
                (4, 1..=3) => 0, // mostly zeros
                _ => 100 + (p * 7919 % 701) as u16,
            };
        }
        raw.active_area = (x0 as u32, y0 as u32, (w - x0) as u32, (h - y0) as u32);
        raw.black.repeat = (2, 2);
        raw.black.levels = levels.to_vec();
        let area = (ax, ay, gx * cw, gy * ch);
        let whole = raw_cells(&raw, area, (gx, gy)).unwrap();
        let mut apart = raw.clone();
        apart.black.rows = vec![0.0; h];
        let apart = raw_cells(&apart, area, (gx, gy)).unwrap();
        let kept: Vec<bool> = whole.iter().map(Option::is_some).collect();
        assert_eq!(kept, [true, false, true, true, false, true]);
        for (a, b) in whole.iter().zip(&apart) {
            assert_eq!(a.is_some(), b.is_some());
            for (a, b) in a.iter().flatten().zip(b.iter().flatten()) {
                assert!((a - b).abs() < 1e-4, "{a} for {b}");
            }
        }
        // A filter without blue has no colour to give.
        raw.cfa = Some(Cfa::bayer([0, 1, 1, 0]));
        let cells = raw_cells(&raw, area, (gx, gy)).unwrap();
        assert!(cells.iter().all(Option::is_none));
    }

    const CAMERA: Matrix = [[1.9, -0.6, -0.1], [-0.2, 1.5, -0.3], [0.05, -0.45, 2.1]];

    #[rstest::rstest]
    fn a_rendering_is_fitted_back_whichever_way_round(#[values(0, 1, 2, 3)] turn: u8) {
        let raw = mosaic(384, 256, scene);
        let preview = render(&raw, scene, &CAMERA, turn);
        // Recovered to within what leaning on the prior costs on this scene's colours.
        let (m, residual) = {
            let (fitted, _) = fit_seen(
                &raw,
                &seen(&preview, raw.crop.2 >= raw.crop.3, &|v| v),
                &mut Vec::new(),
                &PRIOR,
                None,
            )
            .unwrap();
            let to_srgb = color::srgb_from_camera(Some(&fitted.xyz_to_cam));
            // What develop does: balance by the neutral, lift by the exposure, then the matrix.
            let top = fitted.neutral.iter().copied().fold(0.0, f32::max);
            let gains = fitted.neutral.map(|n| top / n);
            let lift = fitted.exposure.exp2();
            let m = color::mul(&to_srgb, &color::diag(gains.map(|g| g * lift)));
            (m, 0.0)
        };
        let _ = residual;
        for (row, want) in m.iter().zip(CAMERA) {
            for (got, want) in row.iter().zip(want) {
                assert_that!(*got, near(want, 0.25));
            }
        }
    }

    #[gtest]
    fn a_makers_previews_fit_by_its_matrix() {
        let mosaic = mosaic(384, 256, scene);
        let full = Raw {
            cpp: 3,
            cfa: None,
            data: (0..256 * 384)
                .flat_map(|p| scene(p % 384 * GRID.0 / 384, p / 384 * GRID.1 / 256))
                .map(|v| (v * 1000.0) as u16)
                .collect(),
            black: Black {
                levels: vec![0.0; 3],
                ..mosaic.black.clone()
            },
            ..mosaic.clone()
        };
        let shown = [render(&mosaic, scene, &CAMERA, 0)];
        let sony = Previews::new(&[], &shown, "SONY");
        let seen = seen(&shown[0], true, &inverse_tone(&DEFAULT_TONE_CURVE));
        let by = |raw: &Raw, prior| fit_seen(raw, &seen, &mut Vec::new(), prior, None);
        for raw in [&mosaic, &full] {
            let fitted = sony.fit(raw, 0, &mut Vec::new());
            expect_that!(fitted, some(anything()));
            expect_that!(fitted, eq(by(raw, &MAKERS[2].1)));
            expect_that!(fitted, not(eq(by(raw, &PRIOR))));
        }
    }

    #[gtest]
    fn a_neutral_just_apart_is_not_alike() {
        for far in [[APART, 1.0, 1.0], [1.0, 1.0, APART]] {
            expect_that!(alike(far, [1.0; 3]), eq(false));
        }
    }

    #[gtest]
    fn a_fit_far_from_the_cameras_own_neutral_is_refused() {
        let raw = mosaic(384, 256, scene);
        let shown = [render(&raw, scene, &CAMERA, 0)];
        let fits = |raw: &Raw, as_shot| {
            let mut previews = Previews::new(&[], &shown, "");
            previews.as_shot = as_shot;
            previews.fit(raw, 0, &mut Vec::new())
        };
        let plain = fits(&raw, None);
        let [r, g, b] = plain.unwrap().0.neutral;
        let off = |stops: [f32; 2]| Some([r * stops[0].exp2(), g, b * stops[1].exp2()]);
        for near in [[0.5, -0.5], [-0.5, 0.5]] {
            expect_that!(fits(&raw, off(near)), eq(plain));
        }
        for far in [[0.7, 0.0], [-0.7, 0.0], [0.0, 0.7], [0.0, -0.7]] {
            expect_that!(fits(&raw, off(far)), none());
        }
    }

    #[rstest::rstest]
    fn the_filter_is_settled_on_the_first_preview_that_fits(
        #[values([0, 1, 1, 2], [2, 1, 1, 0])] hint: [u8; 4],
    ) {
        let raw = mosaic(384, 256, scene);
        let shown = [0, 0].map(|turn| render(&raw, scene, &CAMERA, turn));
        let mut previews = Previews::new(&[], &shown, "");
        let neutral = previews.fit(&raw, 0, &mut Vec::new()).unwrap().0.neutral;
        previews.as_shot = Some(neutral);
        let image = crate::camera::Image {
            width: raw.width,
            height: raw.height,
            data: raw.data,
            cfa: None,
            hint: Some(hint),
            area: raw.active_area,
            crop: raw.crop,
            black: None,
            white: crate::camera::White::Stated(raw.white[0]),
        };
        let found = crate::camera::finish_fitted(image, &previews, 1);
        assert_that!(found.cfa, eq(raw.cfa));
        assert_that!(found.neutral, eq(neutral));
        // The next, which may be slow to decode, is left alone.
        assert_that!(previews.seen[1].iter().all(|s| s.get().is_none()), eq(true));
    }

    #[gtest]
    fn averages_kept_from_other_readings_of_the_filter_fit_the_same() {
        let mut raw = mosaic(384, 256, scene);
        raw.black.repeat = (2, 2);
        raw.black.levels = vec![0.0, 3.0, 5.0, 7.0];
        let seen = seen(&render(&raw, scene, &CAMERA, 0), true, &|v| v);
        let mut taken = Vec::new();
        for filter in [[0, 1, 1, 2], [2, 1, 1, 0], [1, 0, 2, 1], [1, 2, 0, 1]] {
            raw.cfa = Some(Cfa::bayer(filter));
            let afresh = fit_seen(&raw, &seen, &mut Vec::new(), &PRIOR, None);
            expect_that!(fit_seen(&raw, &seen, &mut taken, &PRIOR, None), eq(afresh));
        }
        expect_that!(taken, len(eq(2)));
    }

    #[gtest]
    fn a_grey_scene_keeps_the_prior_and_balances_it() {
        // Greys at many levels under a warm light: nothing to fit colour from but the gains.
        let cam = |i: usize, j: usize| {
            let v = 0.05 + 0.6 * ((i * 7 + j * 13) % 29) as f32 / 29.0;
            [v * 0.5, v, v * 0.8]
        };
        let raw = mosaic(384, 256, cam);
        let grey = render(&raw, cam, &color::diag([2.0, 1.0, 1.25]), 0);
        let (fitted, _) = fit_seen(
            &raw,
            &seen(&grey, raw.crop.2 >= raw.crop.3, &|v| v),
            &mut Vec::new(),
            &PRIOR,
            None,
        )
        .unwrap();
        let to_srgb = color::srgb_from_camera(Some(&fitted.xyz_to_cam));
        for (row, prior) in to_srgb.iter().zip(PRIOR) {
            for (got, want) in row.iter().zip(prior) {
                expect_that!(*got, near(want, 0.1));
            }
        }
        expect_that!(fitted.neutral[0] / fitted.neutral[1], near(0.5, 0.02));
        expect_that!(fitted.neutral[2] / fitted.neutral[1], near(0.8, 0.02));
    }

    /// A camera set to black and white: its preview gives the exposure, its stated balance (or
    /// the mean) and its maker's matrix the colour.
    #[gtest]
    fn a_preview_without_colour_gives_the_exposure_alone() {
        const LIGHT: [f32; 3] = [0.2126, 0.7152, 0.0722];
        let raw = mosaic(384, 256, scene);
        let neutral = [0.5, 1.0, 0.8];
        let fit = |raw: &Raw, stops: f32, as_shot| {
            // Each output the light of the scene, balanced through the prior.
            let m = color::mul(&PRIOR, &color::diag(neutral.map(|n| stops.exp2() / n)));
            let light = [0, 1, 2].map(|c| (0..3).map(|r| LIGHT[r] * m[r][c]).sum::<f32>());
            let seen = seen(&render(raw, scene, &[light; 3], 0), true, &|v| v);
            fit_seen(raw, &seen, &mut Vec::new(), &PRIOR, as_shot).unwrap()
        };
        let same = |got: [f32; 3], want: [f32; 3]| {
            for (g, w) in got.iter().zip(want) {
                expect_that!(g / got[1], near(w / want[1], 0.01));
            }
        };
        let (fitted, residual) = fit(&raw, 0.0, Some(neutral));
        same(fitted.neutral, neutral);
        expect_that!(residual, eq(0.0));
        expect_that!(fitted.exposure, near(0.0, 0.03));
        let to_srgb = color::srgb_from_camera(Some(&fitted.xyz_to_cam));
        for (got, want) in to_srgb.iter().flatten().zip(PRIOR.iter().flatten()) {
            expect_that!(*got, near(*want, 0.001));
        }
        expect_that!(fit(&raw, 1.0, Some(neutral)).0.exposure, near(1.0, 0.03));
        let cells = (0..GRID.0 * GRID.1).map(|p| scene(p % GRID.0, p / GRID.0));
        let mean = cells.fold([0.0; 3], |a, c| [0, 1, 2].map(|k| a[k] + c[k]));
        same(fit(&raw, 0.0, None).0.neutral, mean);
        // Three samples a pixel may be balanced already: not by the stated neutral.
        let full = Raw {
            cpp: 3,
            cfa: None,
            data: raw.data.iter().flat_map(|&v| [v, v, v]).collect(),
            black: Black {
                levels: vec![0.0; 3],
                ..raw.black.clone()
            },
            ..raw.clone()
        };
        let (fitted, _) = fit(&full, 0.0, Some(neutral));
        same(fitted.neutral, [1.0; 3]);
        let to_srgb = color::srgb_from_camera(Some(&fitted.xyz_to_cam));
        for (got, want) in to_srgb.iter().flatten().zip(PRIOR.iter().flatten()) {
            expect_that!(*got, near(*want, 0.001));
        }
    }

    #[gtest]
    fn a_colourless_fit_needs_cells_and_light() {
        let pairs = [([0.2, 0.4, 0.3], [0.4; 3]); 40];
        let ones = Some([1.0; 3]);
        expect_that!(balanced(&pairs, &PRIOR, ones), some(anything()));
        expect_that!(balanced(&pairs[1..], &PRIOR, ones), none());
        expect_that!(balanced(&pairs, &PRIOR, Some([1.0, 0.0, 1.0])), none());
        let dark = [([0.2, 0.4, 0.3], [0.0; 3]); 40];
        expect_that!(balanced(&dark, &PRIOR, ones), none());
    }

    #[rstest::rstest]
    #[case::grey([0.5; 3], true)]
    #[case::rounded([0.5, 0.495, 0.5], true)]
    #[case::tinted([0.5, 0.5, 0.48], false)]
    #[case::faint([0.03, 0.028, 0.03], false)]
    #[case::nearly_black([0.0, 0.0003, 0.0], true)]
    #[case::dark_blue([0.0, 0.0, 0.001], false)]
    fn a_grey_is_told_from_a_tint(#[case] colour: [f32; 3], #[case] grey: bool) {
        assert_eq!(is_grey(&colour), grey);
    }

    #[gtest]
    fn the_neutral_is_what_the_matrix_takes_to_white() {
        let fitted = fitted(&CAMERA).unwrap();
        let white = color::apply(&CAMERA, fitted.neutral);
        expect_that!(white, each(near(1.0, 1e-4)));
        expect_that!(
            fitted.exposure,
            near(
                -fitted.neutral.iter().copied().fold(0.0, f32::max).log2(),
                1e-6
            )
        );
    }

    #[gtest]
    fn a_matrix_taking_white_off_the_positive_is_refused() {
        expect_that!(
            fitted(&[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]]),
            none()
        );
    }

    #[gtest]
    fn cells_a_damaged_file_zeroed_are_left_out() {
        let (w, h) = (96, 64);
        let mut raw = mosaic(w, h, |_, _| [0.3, 0.5, 0.2]);
        raw.black.levels = vec![10.0];
        raw.data[..w * 16].fill(0);
        let cells = raw_cells(&raw, (0, 0, w, h), (4, 4)).unwrap();
        expect_that!(cells[..4].iter().all(Option::is_none), eq(true));
        expect_that!(cells[4..].iter().all(Option::is_some), eq(true));
        // A stray zero is a dead pixel, not damage.
        raw.data[..w * 16].fill(300);
        raw.data[w * 2 + 2] = 0;
        let cells = raw_cells(&raw, (0, 0, w, h), (4, 4)).unwrap();
        expect_that!(cells.iter().all(Option::is_some), eq(true));
        raw.data[..w * 16].fill(0);
        // Under a black level of zero, a zero is a measurement, however levels are given.
        raw.black.levels = vec![0.0];
        for rows in [vec![], vec![0.0; h]] {
            raw.black.rows = rows;
            let cells = raw_cells(&raw, (0, 0, w, h), (4, 4)).unwrap();
            expect_that!(cells.iter().all(Option::is_some), eq(true));
        }
    }

    #[gtest]
    fn black_bars_are_trimmed() {
        let mut p = Rgb8 {
            width: 10,
            height: 8,
            pixels: vec![120; 10 * 8 * 3],
        };
        for x in 0..10 {
            for y in [0, 7] {
                p.pixels[(y * 10 + x) * 3..][..3].fill(2);
            }
        }
        expect_that!(trim_bars(&p), eq((0, 1, 10, 6)));
    }

    #[gtest]
    fn the_tone_curve_is_undone() {
        let points = [[0.0, 0.0], [0.25, 0.5], [1.0, 1.0]];
        let table = color::tone_table(&points);
        let untone = inverse_tone(&points);
        let into = color::prophoto_from_srgb();
        let back = color::inverse(&into).unwrap();
        for rgb in [
            [0.05, 0.05, 0.05],
            [0.6, 0.6, 0.6],
            [0.2, 0.3, 0.6],
            [0.5, 0.1, 0.3],
        ] {
            let toned = color::rgb_tone(&table, color::apply(&into, rgb));
            for (got, want) in untone(color::apply(&back, toned)).into_iter().zip(rgb) {
                expect_that!(got, near(want, 2e-3));
            }
        }
        // Lighter than the curve goes is its top.
        expect_that!(untone([1.2; 3]), each(near(1.0, 1e-3)));
    }

    #[gtest]
    fn a_cell_a_twentieth_clipped_or_nearly_black_says_nothing() {
        let mean = |light: f32, clipped, across: usize| {
            let cells = Cells {
                sums: vec![[light * across as f32, 0.0, 0.0]],
                clipped: vec![clipped],
            };
            cells.means(1, across, 1, |c| c)[0]
        };
        expect_that!(mean(0.5, 0, 20), some(eq([0.5, 0.0, 0.0])));
        expect_that!(mean(0.5, 1, 21), some(anything()));
        expect_that!(mean(0.5, 1, 20), none());
        expect_that!(mean(0.01, 0, 1), none());
    }

    #[gtest]
    fn without_a_preview_the_mean_or_the_cameras_balance_is_grey() {
        let raw = mosaic(384, 256, |_, _| [0.2, 0.4, 0.1]);
        let shot = Some([0.25, 0.5, 0.4]);
        expect_that!(
            unseen(&raw, &PRIOR, shot).unwrap().neutral,
            eq([0.5, 1.0, 0.8])
        );
        let fitted = unseen(&raw, &PRIOR, None).unwrap();
        expect_that!(
            fitted.neutral,
            elements_are![near(0.5, 1e-3), near(1.0, 1e-3), near(0.25, 1e-3)]
        );
        let matrix = |f: &Fitted| color::srgb_from_camera(Some(&f.xyz_to_cam));
        for (got, want) in matrix(&fitted).iter().flatten().zip(PRIOR.iter().flatten()) {
            expect_that!(*got, near(*want, 1e-2));
        }
        // Full colour may be balanced already.
        let full = Raw {
            cpp: 3,
            cfa: None,
            data: [200, 400, 100].repeat(raw.width * raw.height),
            black: Black {
                levels: vec![0.0; 3],
                ..raw.black
            },
            ..raw
        };
        let fitted = unseen(&full, &PRIOR, shot).unwrap();
        expect_that!(fitted.neutral[0], near(0.5, 1e-3));
        expect_that!(fitted.neutral[2], near(0.25, 1e-3));
        let identity = color::IDENTITY;
        for (got, want) in matrix(&fitted).iter().zip(&identity) {
            expect_that!(
                got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-2),
                eq(true)
            );
        }
    }

    #[gtest]
    fn a_known_maker_has_its_own_matrix() {
        expect_that!(prior_of("NIKON CORPORATION"), eq(&MAKERS[1].1));
        expect_that!(prior_of("SONY"), eq(&MAKERS[2].1));
        expect_that!(prior_of(""), eq(&PRIOR));
        // White stays white under each.
        for row in MAKERS.iter().flat_map(|(_, m)| m) {
            expect_that!(row.iter().sum::<f32>(), near(1.0, 2e-3));
        }
    }

    #[gtest]
    fn leaning_harder_moves_the_matrix_but_not_the_judgement() {
        let pairs: Vec<_> = (0..GRID.1)
            .flat_map(|j| (0..GRID.0).map(move |i| scene(i, j)))
            .map(|c| (c, color::apply(&CAMERA, c)))
            .collect();
        let off = |m: &Matrix| -> f32 {
            let balanced = color::srgb_from_camera(color::xyz_to_cam_for(m).as_ref());
            let entries = balanced.iter().flatten().zip(PRIOR.iter().flatten());
            entries.map(|(a, b)| (a - b).abs()).sum()
        };
        let (free, judged) = solve(&pairs, &PRIOR, LEAN_JUDGING).unwrap();
        let (held, judged_too) = solve(&pairs, &PRIOR, 10.0).unwrap();
        expect_that!(judged_too, eq(judged));
        // Nor does brightness.
        let bright: Vec<_> = pairs
            .iter()
            .map(|(c, t)| (c.map(|v| v * 2.0), t.map(|v| v * 2.0)))
            .collect();
        let (_, judged_bright) = solve(&bright, &PRIOR, LEAN_JUDGING).unwrap();
        expect_that!(judged, gt(0.0));
        expect_that!(judged_bright / judged, near(1.0, 1e-3));
        expect_that!(off(&held), lt(off(&free) / 2.0));
    }
    /// Noise as a JPEG that is long enough to be read in bands, with `dark` places black.
    #[cfg(feature = "export")]
    fn noise_jpeg(w: usize, h: usize, dark: impl Fn(usize, usize) -> bool) -> Vec<u8> {
        let pixels: Vec<u8> = (0..w * h)
            .flat_map(|p| {
                let lit = if dark(p % w, p / w) { 0 } else { 0x7F };
                let noise = crate::pinned::chance(p).to_be_bytes();
                [0, 1, 2].map(|c| (noise[c] & lit) + lit / 4)
            })
            .collect();
        let mut out = Vec::new();
        let mut encoder = jpeg_encoder::Encoder::new(&mut out, 97);
        encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
        let color = jpeg_encoder::ColorType::Rgb;
        encoder.encode(&pixels, w as u16, h as u16, color).unwrap();
        out
    }

    #[cfg(feature = "export")]
    #[gtest]
    fn a_preview_read_in_bands_is_seen_as_one_read_whole() {
        let (w, h) = (531, 403);
        type Dark = fn(usize, usize) -> bool;
        let edges: [(&str, bool, Dark); 8] = [
            ("none", true, |_, _| false),
            ("left", false, |x, _| x < 16),
            ("right", false, |x, _| x >= 512),
            ("top", false, |_, y| y < 16),
            ("bottom", false, |_, y| y >= 392),
            ("half the sides", true, |x, y| {
                !(16..512).contains(&x) && y < 200
            }),
            ("half the ends", true, |x, y| {
                !(16..392).contains(&y) && x < 200
            }),
            ("inside", true, |x, y| {
                (200..232).contains(&x) || (200..232).contains(&y)
            }),
        ];
        for (name, banded, dark) in edges {
            let jpeg = noise_jpeg(w, h, dark);
            let p = decode_preview(&jpeg).unwrap();
            expect_that!((p.width, p.height, p.pixels.len()), eq((w, h, w * h * 3)));
            for landscape in [true, false] {
                let whole = seen(&p, landscape, &|c| c);
                let bands = seen_in_bands(&jpeg, landscape, &|c| c);
                expect_that!(bands.is_some(), eq(banded), "{name}");
                let either = seen_jpeg(&jpeg, landscape, &|c| c).unwrap();
                for got in bands.iter().chain([&either]) {
                    expect_that!(got.size, eq(whole.size));
                    for (a, b) in got.cells.iter().zip(&whole.cells) {
                        expect_that!(a.is_some(), eq(b.is_some()));
                        for (a, b) in a.iter().flatten().zip(b.iter().flatten()) {
                            expect_that!(*a, near(*b, 1e-5));
                        }
                    }
                }
            }
        }
        let jpegs = [0, 1].map(|_| noise_jpeg(w, h, |_, _| false));
        let previews = Previews::new(&[&jpegs[0], &jpegs[1]], &[], "");
        previews.prefetch();
        let got = |k: usize, l: usize| previews.seen[k][l].get().is_some();
        expect_that!([got(0, 0), got(0, 1), got(1, 1)], eq([false, true, false]));
    }

    #[gtest]
    fn colour_is_fitted_as_it_was() {
        use crate::pinned::{chance, pinned, runs, sum};
        let mut lines = Vec::new();
        let shown = |c: &Option<[f32; 3]>| match c {
            Some([r, g, b]) => format!("{r:.5} {g:.5} {b:.5}"),
            None => "none".into(),
        };
        let mut raw = mosaic(8, 8, |_, _| [0.0; 3]);
        // What a preview shows of the crop.
        for crop in [(0, 0, 300, 200), (7, 10, 201, 303), (3, 5, 640, 427)] {
            raw.crop = crop;
            for (w, h) in [
                (3, 2),
                (4, 3),
                (1, 1),
                (160, 120),
                (570, 375),
                (2, 3),
                (0, 0),
            ] {
                let area = crop_area(&raw, w, h);
                lines.push(format!("crop {}x{}-{w}x{h} {area:?}", crop.2, crop.3));
            }
        }
        // Cells of every size and kind of level.
        let small = |raw: &Raw, w, h| raw_cells(raw, (0, 0, w, h), (2, 2)).is_some();
        let (w, h) = (640, 480);
        let mut raw = mosaic(w, h, |_, _| [0.0; 3]);
        for n in 1..9 {
            let some = (1..9).map(|m| small(&raw, n, m));
            lines.push(format!("least {n} {}", runs(some)));
        }
        for (p, v) in raw.data.iter_mut().enumerate() {
            // Zeros here and there, and light growing down the picture.
            let light = 100 + (p / w * 20 / h * 40) as u32;
            *v = if chance(p).is_multiple_of(9) {
                0
            } else {
                (light + chance(p) % 90) as u16
            };
        }
        type Levels = (&'static str, (usize, usize), &'static [f32], usize, usize);
        let levels: [Levels; 7] = [
            ("even", (1, 1), &[0.0], 0, 0),
            ("low", (1, 1), &[9.0], 0, 0),
            ("three", (3, 1), &[0.0, 30.0, 60.0], 0, 0),
            ("across", (1, 3), &[0.0, 30.0, 60.0], 0, 0),
            ("rows", (1, 1), &[0.0], h, 0),
            ("cols", (1, 1), &[0.0], 0, w),
            ("both", (1, 1), &[5.0], h, w),
        ];
        for (name, repeat, levels, rows, cols) in levels {
            raw.black = Black {
                repeat,
                levels: levels.to_vec(),
                rows: (0..rows).map(|y| (y % 7) as f32).collect(),
                cols: (0..cols).map(|x| (x % 5) as f32 * 9.0).collect(),
            };
            for (grid, area) in [
                ((2, 2), (0, 0, w, h)),
                ((2, 3), (10, 20, 601, 455)),
                ((9, 7), (2, 4, 630, 470)),
            ] {
                let cells = raw_cells(&raw, area, grid).unwrap();
                let some = runs(cells.iter().map(Option::is_some));
                let ends = [shown(&cells[0]), shown(&cells[cells.len() - 1])].join(" ");
                lines.push(format!("cells {name}-{}x{} {some} {ends}", grid.0, grid.1));
            }
        }
        raw.cfa = Some(Cfa::bayer([0, 1, 1, 0]));
        let cells = raw_cells(&raw, (0, 0, w, h), (2, 2)).unwrap();
        lines.push(format!(
            "cells blueless {}",
            runs(cells.iter().map(Option::is_some))
        ));
        // Bars of every width on every side.
        let (w, h) = (17, 13);
        for side in 0..4 {
            for n in 0..9 {
                let pixels = (0..w * h).flat_map(|p| {
                    let (x, y) = (p % w, p / w);
                    let from = [x, y, w - 1 - x, h - 1 - y][side];
                    // One light pixel ends a bar, wherever along it.
                    let lit = from >= n || (from + 1 == n && n % 2 == 0 && x + y == 9);
                    [if lit { 9 } else { 8 }, 0, 3]
                });
                let p = Rgb8 {
                    width: w,
                    height: h,
                    pixels: pixels.collect(),
                };
                lines.push(format!("bars {side}-{n} {:?}", trim_bars(&p)));
            }
        }
        // A preview's cells, some of it clipped, inside its bars.
        let (w, h) = (120, 90);
        let pixels = (0..w * h * 3).map(|i| {
            let bright = (i / 3 % w) as u32 * 2;
            (chance(i) % 60 + bright.min(200)) as u8
        });
        let p = Rgb8 {
            width: w,
            height: h,
            pixels: pixels.collect(),
        };
        for area in [(0, 0, w, h), (7, 5, 101, 77)] {
            let cells = preview_cells(&p, area, (6, 4), &|c| c);
            let some = runs(cells.iter().map(Option::is_some));
            lines.push(format!("preview {} {some}", area.0));
            for (i, c) in cells.iter().enumerate() {
                lines.push(format!("preview {}-{i} {}", area.0, shown(c)));
            }
        }
        // Tone taken back off, through curves that are flat somewhere too.
        for (name, points) in [
            ("default", DEFAULT_TONE_CURVE.to_vec()),
            ("late", vec![[0.0, 0.0], [0.3, 0.0], [1.0, 1.0]]),
            ("flat", vec![[0.0, 0.1], [0.3, 0.5], [0.6, 0.5], [1.0, 0.9]]),
        ] {
            let untone = inverse_tone(&points);
            for i in 0..=20 {
                let v = i as f32 / 20.0;
                let (grey, tint) = (untone([v; 3]), untone([v, v * 0.7, v * 0.4]));
                lines.push(format!(
                    "tone {name}-{i} {} {}",
                    shown(&Some(grey)),
                    shown(&Some(tint))
                ));
            }
        }
        // Matrices from few and many pairs, of colours the matrix does not quite explain.
        let pairs = |n: usize, seed: usize| -> Vec<([f32; 3], [f32; 3])> {
            let v = |i: usize| (chance(i + seed) % 1000) as f32 / 1000.0;
            (0..n)
                .map(|i| {
                    let c = [v(i * 6), v(i * 6 + 1), v(i * 6 + 2)];
                    let off = [3, 4, 5].map(|k| v(i * 6 + k) * 0.1);
                    let t = color::apply(&CAMERA, c);
                    (c, [0, 1, 2].map(|k| t[k] + off[k]))
                })
                .collect()
        };
        for n in [0, 39, 40, 41, 300] {
            for lean in [0.0, LEAN, 3.0] {
                let said =
                    solve(&pairs(n, 7), &PRIOR, lean).map(|(m, r)| format!("{r:.6} {m:.4?}"));
                lines.push(format!("solve {n}-{lean} {}", said.unwrap_or_default()));
            }
        }
        let away: Vec<_> = pairs(60, 9)
            .into_iter()
            .map(|(c, t)| (c, [-t[0], t[1], t[2]]))
            .collect();
        lines.push(format!(
            "solve away {}",
            solve(&away, &PRIOR, LEAN).is_some()
        ));
        for scale in [1e-7, 9.9e-7, 1.01e-6, 1e-5, 1e200] {
            let a = [[scale, 0.0, 0.0], [0.0, scale, 0.0], [0.0, 0.0, scale]];
            lines.push(format!(
                "solve3 {scale:e} {}",
                solve3(a, [1.0; 3]).is_some()
            ));
        }
        // A determinant just as small as is refused.
        let least = [[1e-18, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        lines.push(format!(
            "solve3 least {}",
            solve3(least, [1.0; 3]).is_some()
        ));
        lines.push(format!(
            "linear all {}",
            sum(linear().map(|v| (v * 1e6).round() as u32))
        ));
        // A mean that one channel is missing from is no neutral.
        let bare = mosaic(384, 256, |_, _| [0.2, 0.4, 0.0]);
        lines.push(format!(
            "unseen blueless {}",
            unseen(&bare, &PRIOR, None).is_some()
        ));
        pinned("fit", &lines, |_| 2e-5);
    }

    /// A filter guessed is given up for a reading that fits better, one stated for a reading that
    /// fits twice as well.
    #[gtest]
    fn a_stated_filter_gives_way_only_to_a_much_better_one() {
        let first = |scene: &dyn Fn(usize, usize) -> [f32; 3], noise: f32, hint| {
            let raw = mosaic(384, 256, scene);
            let off = |i: usize, j: usize| {
                let n = |s: usize| ((i * 31 + j * 17 + s * 7) % 11) as f32 / 11.0 - 0.5;
                std::array::from_fn(|c| scene(i, j)[c] * (1.0 + noise * n(c)))
            };
            let shown = [render(&raw, off, &CAMERA, 0)];
            let image = crate::camera::Image {
                width: raw.width,
                height: raw.height,
                data: raw.data,
                cfa: None,
                hint,
                area: raw.active_area,
                crop: raw.crop,
                black: None,
                white: crate::camera::White::Stated(raw.white[0]),
            };
            let made = crate::camera::finish_fitted(image, &Previews::new(&[], &shown, ""), 1);
            made.cfa.unwrap().at(0, 0)
        };
        let (blue, red) = (Some([2, 1, 1, 0]), Some([0, 1, 1, 2]));
        // The wrong filter fits four times as badly, then 1.4 times.
        for (noise, want) in [(0.25, [0, 0, 0]), (0.75, [0, 2, 0])] {
            let got = [None, blue, red].map(|hint| first(&scene, noise, hint));
            expect_that!(got, eq(want), "{noise}");
        }
        // Of two that fit as well the first is kept.
        let even = |i: usize, j: usize| [scene(i, j)[0], scene(i, j)[1], scene(i, j)[0]];
        expect_that!(first(&even, 0.25, None), eq(0));
    }
}
