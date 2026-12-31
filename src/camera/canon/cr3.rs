//! Canon's CR3: an ISO base media file whose largest CRX track holds the sensor image,
//! split into four colour planes and one or two tiles. Each tile plane is coded directly
//! (lossless RAW) or after three levels of an integer 5/3 wavelet (C-RAW), by an adaptive
//! Rice coder with a run mode. Written from the libcrx format description (SPEC.md,
//! <https://github.com/kamenlevi/libcrx>, Apache-2.0) and checked against LibRaw's output; no
//! decoder's source was read.

use crate::camera::canon::cr3_lines::{Lines, qp_values};
use crate::camera::canon::cr3_wavelet::{Level, RUN, Rows, Spare};
use crate::camera::canon::timed_records::record;
use crate::camera::{self, Image, White, balance};
use crate::develop::fit;
use crate::tiff::Tiff;
use crate::{Cfa, Error, Raw, Result, Shot};
use rayon::prelude::*;

pub(crate) const XMP_UUID: [u8; 16] = [
    0xBE, 0x7A, 0xCF, 0xCB, 0x97, 0xA9, 0x42, 0xE8, 0x9C, 0x71, 0x99, 0x94, 0x91, 0xE3, 0xAF, 0xAC,
];
pub(crate) const CANON_UUID: [u8; 16] = [
    0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48,
];
/// The box that holds the 1620-pixel preview, eight bytes in.
pub(crate) const PREVIEW_UUID: [u8; 16] = [
    0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d, 0x16,
];
const ORIENTATION: u16 = 274;
const CANON_SENSOR_INFO: u16 = 0x00e0;
const LEVELS: usize = 3;

pub(crate) fn is_cr3(bytes: &[u8]) -> bool {
    bytes.get(4..12) == Some(b"ftypcrx ")
}

/// The boxes in `bytes`, as (type, payload).
pub(crate) fn boxes(bytes: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut at = 0usize;
    std::iter::from_fn(move || {
        let head = bytes.get(at..at + 8)?;
        let kind: [u8; 4] = head[4..8].try_into().ok()?;
        let (size, h) = match u32::from_be_bytes(head[..4].try_into().ok()?) {
            0 => (bytes.len() - at, 8),
            1 => (
                usize::try_from(u64::from_be_bytes(
                    bytes.get(at + 8..at + 16)?.try_into().ok()?,
                ))
                .ok()?,
                16,
            ),
            s => (s as usize, 8),
        };
        let payload = bytes
            .get(at + h..at.checked_add(size)?)
            .filter(|_| size >= h)?;
        at += size;
        Some((kind, payload))
    })
}

fn child<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(bytes).find(|(k, _)| k == kind).map(|(_, p)| p)
}

fn path<'a>(bytes: &'a [u8], kinds: &[&[u8; 4]]) -> Option<&'a [u8]> {
    kinds.iter().try_fold(bytes, |b, k| child(b, k))
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Each track's sample entry (its `CRAW` payload, if any) and its sample's bytes.
fn tracks(file: &[u8]) -> Vec<(Option<&[u8]>, &[u8])> {
    let Some(moov) = child(file, b"moov") else {
        return Vec::new();
    };
    boxes(moov)
        .filter(|(k, _)| k == b"trak")
        .filter_map(|(_, trak)| {
            let stbl = path(trak, &[b"mdia", b"minf", b"stbl"])?;
            let craw = child(child(stbl, b"stsd")?.get(8..)?, b"CRAW");
            let stsz = child(stbl, b"stsz")?;
            let size = match be32(stsz, 4)? {
                0 => be32(stsz, 12)?,
                s => s,
            } as usize;
            let at = match child(stbl, b"co64") {
                Some(co) => {
                    usize::try_from(u64::from_be_bytes(co.get(8..16)?.try_into().ok()?)).ok()?
                }
                None => be32(child(stbl, b"stco")?, 8)? as usize,
            };
            Some((craw, file.get(at..at.checked_add(size)?)?))
        })
        .collect()
}

/// The preview JPEG apart from the tracks, whose own is as large as the image.
fn preview(file: &[u8]) -> Option<&[u8]> {
    let (_, held) = boxes(file).find(|(k, u)| k == b"uuid" && u.starts_with(&PREVIEW_UUID))?;
    child(held.get(24..)?, b"PRVW")?.get(16..)
}

/// Its JPEGs: the preview, and the tracks' full-size one.
pub(crate) fn jpegs(file: &[u8]) -> Vec<&[u8]> {
    let tracks = tracks(file);
    let full = tracks.iter().filter(|(craw, _)| {
        craw.is_some_and(|c| c.get(82..).is_some_and(|c| child(c, b"CMP1").is_none()))
    });
    full.map(|&(_, sample)| sample)
        .chain(preview(file))
        .collect()
}

/// Where each track's sample is: its offset and length, and whether it is a picture.
pub(crate) fn sample_places(file: &[u8]) -> Vec<(usize, usize, bool)> {
    let start = file.as_ptr() as usize;
    let tracks = tracks(file).into_iter();
    let places = tracks.map(|(craw, s)| (s.as_ptr() as usize - start, s.len(), craw.is_some()));
    places.collect()
}

/// CMP1, the image header.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Header {
    v2: bool,
    width: usize,
    height: usize,
    tile_width: usize,
    /// Where red sits: 0 RGGB, 1 GRBG, 2 GBRG, 3 BGGR.
    layout: u8,
    levels: usize,
    headers: usize,
}

fn header(cmp1: &[u8]) -> Result<Header> {
    let short = "CR3 image header is truncated";
    let v2 = match be16(cmp1, 4).ok_or(short)? {
        0x100 => false,
        0x200 => true,
        v => {
            return Err(Error::Unsupported(format!(
                "CR3 codec version {v:#x} is not supported"
            )));
        }
    };
    let field = |at| be32(cmp1, at).map(|v| v as usize).ok_or(short);
    let (width, height, tile_width, tile_height) = (field(8)?, field(12)?, field(16)?, field(20)?);
    let [bits, planes, kind, _] = cmp1
        .get(24..28)
        .ok_or(short)?
        .try_into()
        .map_err(|_| short)?;
    let extended = cmp1.get(32).ok_or(short)? >> 7;
    let levels = usize::from(kind & 15);
    if bits != 14 || planes >> 4 != 4 || kind >> 4 != 0 || extended != 0 || !matches!(levels, 0 | 3)
    {
        return Err(Error::Unsupported(format!(
            "CR3 coding ({bits} bits, planes {planes:#x}, type {kind:#x}) is not supported"
        )));
    }
    if tile_height != height
        || tile_width == 0
        || tile_width > width
        || (width | height | tile_width) % 2 != 0
        || width.div_ceil(tile_width) > 2
    {
        return Err(
            format!("CR3 tiles of {tile_width}x{tile_height} do not fit {width}x{height}").into(),
        );
    }
    Ok(Header {
        v2,
        width,
        height,
        tile_width,
        layout: planes & 3,
        levels,
        headers: field(28)?,
    })
}

/// One subband's bitstream and its quantisation: v1's q, or v2's (qbase, qmult).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Band<'a> {
    data: &'a [u8],
    q: u32,
    qbase: u32,
    qmult: u32,
}

/// A tile's QP table (v2) and its four planes' subbands.
#[derive(Debug, Default, PartialEq)]
struct Tile<'a> {
    qp: &'a [u8],
    planes: Vec<Vec<Band<'a>>>,
}

/// A tile before its data is cut out: (QP table size, extra bytes), and per plane its
/// subbands' (size, unused tail bytes, band).
type Pending<'a> = ((usize, usize), Vec<Vec<(usize, usize, Band<'a>)>>);

/// Read the codestream headers at the start of `sample` and cut its data into subbands.
fn tiles<'a>(sample: &'a [u8], h: &Header) -> Result<Vec<Tile<'a>>> {
    let bad = "CR3 codestream headers are malformed";
    let heads = sample.get(..h.headers).ok_or(bad)?;
    let mut layout: Vec<Pending> = Vec::new();
    let mut at = 0;
    while at + 4 <= heads.len() {
        let marker = be16(heads, at).ok_or(bad)?;
        let len = usize::from(be16(heads, at + 2).ok_or(bad)?);
        if marker == 0 {
            break;
        }
        let head = heads.get(at..at + 4 + len).ok_or(bad)?;
        let size = be32(head, 4).ok_or(bad)? as usize;
        match marker {
            0xff01 | 0xff11 => {
                let qp = if marker == 0xff11 && len == 16 {
                    (
                        be32(head, 12).ok_or(bad)? as usize,
                        usize::from(be16(head, 16).ok_or(bad)?),
                    )
                } else {
                    (0, 0)
                };
                layout.push((qp, Vec::new()));
            }
            0xff02 | 0xff12 => {
                if head.get(8).ok_or(bad)? & 0b110 != 0 {
                    return Err(Error::Unsupported(
                        "CR3 rounded-bits planes are not supported".into(),
                    ));
                }
                layout.last_mut().ok_or(bad)?.1.push(Vec::new());
            }
            0xff03 | 0xff13 => {
                let (q, qbase, qmult, tail) = if marker == 0xff03 {
                    let packed = be32(head, 8).ok_or(bad)?;
                    if packed >> 27 & 1 != 0 {
                        return Err(Error::Unsupported(
                            "CR3 partial subbands are not supported".into(),
                        ));
                    }
                    (packed >> 19 & 0xff, 0, 0, (packed & 0x7ffff) as usize)
                } else {
                    if be16(head, 8).ok_or(bad)? & 0xfff != 0 {
                        return Err(bad.into());
                    }
                    (
                        0,
                        be32(head, 12).ok_or(bad)?,
                        u32::from(be16(head, 10).ok_or(bad)?),
                        usize::from(be16(head, 16).ok_or(bad)?),
                    )
                };
                let band = Band {
                    data: &[],
                    q,
                    qbase,
                    qmult,
                };
                let planes = &mut layout.last_mut().ok_or(bad)?.1;
                planes.last_mut().ok_or(bad)?.push((size, tail, band));
            }
            _ => return Err(format!("CR3 codestream header {marker:#x} is unknown").into()),
        }
        at += 4 + len;
    }
    let bands = if h.levels == 0 { 1 } else { 1 + 3 * LEVELS };
    if layout.len() != h.width.div_ceil(h.tile_width)
        || layout
            .iter()
            .any(|(_, planes)| planes.len() != 4 || planes.iter().any(|p| p.len() != bands))
    {
        return Err(bad.into());
    }
    let mut at = h.headers;
    let mut take = |n: usize| -> Result<&'a [u8]> {
        let bytes = sample
            .get(at..at.saturating_add(n))
            .ok_or("CR3 image data is truncated")?;
        at += n;
        Ok(bytes)
    };
    let mut out = Vec::with_capacity(layout.len());
    for ((qp, extra), planes) in layout {
        let qp = take(qp)?;
        take(extra)?;
        let mut tile = Tile {
            qp,
            planes: Vec::new(),
        };
        for bands in planes {
            let mut plane = Vec::with_capacity(bands.len());
            for (size, tail, band) in bands {
                let data = take(size)?;
                let data = data.get(..size.saturating_sub(tail)).unwrap_or_default();
                plane.push(Band { data, ..band });
            }
            tile.planes.push(plane);
        }
        out.push(tile);
    }
    Ok(out)
}

/// The next line of a band through the proved decoder (camera/canon/cr3_lines.rs): its coefficients.
fn next_line<'b>(lines: &'b mut Lines, base: bool) -> Result<&'b [i32]> {
    let decoded = if base { lines.base() } else { lines.high() };
    if decoded.is_none() {
        return Err("CR3 run passes the end of its line".into());
    }
    if lines.bits.overran() {
        return Err("CR3 subband is truncated".into());
    }
    Ok(&lines.cur[1..=lines.width])
}

/// A band's rows as they are read, ahead of the synthesis.
struct Coded<'a> {
    lines: Lines<'a>,
    /// Whether it is the base band.
    base: bool,
    height: usize,
    ahead: Rows,
}

impl<'a> Coded<'a> {
    fn new(data: &'a [u8], base: bool, width: usize, height: usize) -> Option<Self> {
        Some(Self {
            lines: Lines::new(data, width)?,
            base,
            height,
            ahead: Rows::new(width),
        })
    }

    /// Read on to row `to` or the last; `None` when damaged.
    fn read(&mut self, to: usize) -> Option<()> {
        while self.ahead.end < to.min(self.height) {
            let line = next_line(&mut self.lines, self.base).ok()?;
            self.ahead.push(line);
        }
        Some(())
    }
}

/// The quantiser step for a q parameter (section 7.1).
fn step(q: u32) -> i32 {
    const T: [i32; 6] = [40, 45, 51, 57, 64, 72];
    let (i, e) = ((q % 6) as usize, q / 6);
    if e < 6 {
        T[i] >> (6 - e)
    } else {
        T[i].wrapping_shl(e - 6)
    }
}

/// A v2 tile's QP map: one value per 8 x 2 samples of a tile plane (section 7.3).
struct QpMap {
    values: Vec<i32>,
    width: usize,
    height: usize,
}

impl QpMap {
    fn new(data: &[u8], w: usize, h: usize) -> Result<Self> {
        let (width, height) = (w.div_ceil(8), h.div_ceil(2));
        let (mut values, overran) = qp_values(data, width, height)
            .ok_or_else(|| Error::TooLarge("CR3 QP map is too large".into()))?;
        if overran {
            return Err("CR3 QP table is truncated".into());
        }
        values.iter_mut().for_each(|v| *v = v.wrapping_add(4));
        if values.iter().any(|&v| v < 0) {
            return Err("CR3 QP map is negative".into());
        }
        Ok(Self {
            values,
            width,
            height,
        })
    }

    /// The parameters of row `y` of a band at level `l` (0 finest): of the map's row, or the
    /// averages of 2 or 4 (C division), rows past the end repeating the last.
    fn row(&self, l: usize, y: usize) -> impl Fn(usize) -> u32 {
        let rows: [&[i32]; 4] = std::array::from_fn(|i| {
            let y = ((y << l) + (i >> (2 - l))).min(self.height - 1);
            &self.values[y * self.width..][..self.width]
        });
        // Of one row four times, or two twice, the average is the same.
        move |x| (rows.iter().map(|r| i64::from(r[x])).sum::<i64>() >> 2) as u32
    }
}

/// The width a stage's samples need for its coefficients at a right seam: the coefficients
/// to reconstruct `m` samples there (section 4.2, rule 1): half of an odd `m` rounded up, or half
/// of an even one and one more.
fn need(m: usize) -> usize {
    m / 2 + 1
}

/// Per level (finest first): the high-pass width (with a left seam's extra column), the
/// low-pass width, and the samples the level's synthesis produces.
fn widths(w: usize, left: bool, right: bool) -> [(usize, usize, usize); LEVELS] {
    let mut n = [w; LEVELS + 1];
    for l in 1..=LEVELS {
        n[l] = n[l - 1].div_ceil(2);
    }
    let mut out = [(0, 0, 0); LEVELS];
    if !right {
        for l in 0..LEVELS {
            out[l] = (n[l] / 2 + usize::from(left), n[l].div_ceil(2), n[l]);
        }
        return out;
    }
    // The least fixed point of section 4.2's need, produce and chain rules.
    let mut produce: [usize; LEVELS] = std::array::from_fn(|l| n[l]);
    loop {
        let needs = produce.map(need);
        let mut changed = false;
        for l in 1..LEVELS {
            if needs[l - 1] > produce[l] {
                produce[l] = needs[l - 1];
                changed = true;
            }
        }
        if !changed {
            for l in 0..LEVELS {
                let low = if l + 1 < LEVELS {
                    2 * needs[l + 1] - 1
                } else {
                    needs[l]
                };
                let made = if l == 0 { w } else { 2 * needs[l] - 1 };
                out[l] = (needs[l] + usize::from(left), low, made);
            }
            return out;
        }
    }
}

/// A sample as the raw stores it, from its value about the middle.
fn stored(v: i32) -> u16 {
    // Clamped first, that the sum needs no care and eight go at once.
    (v.clamp(-8192, 8191) + 8192) as u16
}

/// A lossless tile plane into its `rows`, and how many of them were good.
fn lossless(data: &[u8], w: usize, rows: Vec<&mut [u16]>) -> usize {
    let Some(mut lines) = Lines::new(data, w) else {
        return 0;
    };
    let count = rows.len();
    for (y, row) in rows.into_iter().enumerate() {
        // Values are 14-bit samples less 8192: a line straying outside is where damage
        // began, though the data runs out only later.
        let Some(line) = next_line(&mut lines, true)
            .ok()
            // Every value looked at, damaged or not: eight at a time.
            .filter(|line| {
                line.iter()
                    .fold(true, |ok, v| ok & (-8192..8192).contains(v))
            })
        else {
            return y;
        };
        for (out, &v) in row.iter_mut().zip(line) {
            *out = stored(v);
        }
    }
    count
}

/// The tiles of a lossless image into `data`, each `spans` columns of every plane from its first;
/// and how many rows of each are good.
fn planes(data: &mut [u16], h: &Header, tiles: &[Tile], spans: &[(usize, usize)]) -> Vec<usize> {
    // Every plane of every tile is coded apart: all decode in parallel. A pair of image rows
    // first holds a row of each plane of each tile, one after another.
    let mut parts: Vec<Vec<Vec<&mut [u16]>>> = spans
        .iter()
        .map(|_| (0..4).map(|_| Vec::with_capacity(h.height / 2)).collect())
        .collect();
    for mut pair in data.chunks_exact_mut(2 * h.width) {
        for (planes, &(_, tw)) in parts.iter_mut().zip(spans) {
            for plane in planes {
                let (row, rest) = pair.split_at_mut(tw);
                plane.push(row);
                pair = rest;
            }
        }
    }
    let tiles = tiles.par_iter().zip(parts).zip(spans);
    let good: Vec<usize> = tiles
        .map(|((tile, parts), &(_, tw))| {
            let planes = tile.planes.par_iter().zip(parts);
            let good = planes.map(|(bands, rows)| lossless(bands[0].data, tw, rows));
            good.min().unwrap_or(0)
        })
        .collect();
    // Each plane to its sites. Damage: a tile is zero from its first lost row, in every
    // plane alike.
    data.par_chunks_exact_mut(2 * h.width)
        .enumerate()
        .for_each_init(
            || vec![0; 2 * h.width],
            |planes, (y, pair)| {
                planes.copy_from_slice(pair);
                let (top, bottom) = pair.split_at_mut(h.width);
                let mut planes = &planes[..];
                for (&(x0, tw), &good) in spans.iter().zip(&good) {
                    let (tile, rest) = planes.split_at(4 * tw);
                    planes = rest;
                    let rows = [&mut *top, &mut *bottom].map(|row| &mut row[2 * x0..][..2 * tw]);
                    let (a, b) = tile.split_at(2 * tw);
                    let halves = if h.layout & 2 == 0 { [a, b] } else { [b, a] };
                    for (row, half) in rows.into_iter().zip(halves) {
                        if y >= good {
                            row.fill(0);
                            continue;
                        }
                        let (a, b) = half.split_at(tw);
                        let (a, b) = if h.layout & 1 == 0 { (a, b) } else { (b, a) };
                        let sites = row.as_chunks_mut::<2>().0.iter_mut();
                        sites
                            .zip(a.iter().zip(b))
                            .for_each(|(o, (&a, &b))| *o = [a, b]);
                    }
                }
            },
        );
    good
}

/// How a band's coefficients are scaled: by a step for all of it, or one for each QP.
enum Quant {
    Whole(i32),
    /// Those of the first QPs; and how to work out any.
    ByQp(Box<[i32; 64]>, (u32, u32)),
}

impl Quant {
    fn new(band: &Band, v2: bool) -> Self {
        let by = (band.qbase, band.qmult);
        match v2 {
            true => Self::ByQp(
                Box::new(std::array::from_fn(|qp| Self::step(by, qp as u32))),
                by,
            ),
            false => Self::Whole(step(band.q)),
        }
    }

    fn step((qbase, qmult): (u32, u32), qp: u32) -> i32 {
        let s = i64::from(step(qp));
        (i64::from(qbase) + ((s * i64::from(qmult)) >> 3)).clamp(1, 0x168000) as i32
    }

    /// Dequantise row `y` of the band, at level `l` (0 finest), its first `extra` the neighbour's.
    // shortcut: a right seam's extra columns take the last map column, not the last own
    // column's (section 7.3); they differ only for a two-tile v2 file, and none is known.
    fn scale(&self, map: Option<&QpMap>, l: usize, extra: usize, y: usize, row: &mut [i32]) {
        let times = |part: &mut [i32], by: i32| {
            part.iter_mut().for_each(|v| *v = v.wrapping_mul(by));
        };
        let (steps, by, map) = match (self, map) {
            (Self::Whole(by), _) => return times(row, *by),
            (Self::ByQp(steps, by), Some(map)) => (steps, by, map),
            _ => return,
        };
        let (qp, last) = (map.row(l, y), map.width - 1);
        let step = |x: usize| {
            let qp = qp(x.min(last));
            let known = steps.get(qp as usize).copied();
            known.unwrap_or_else(|| Self::step(*by, qp))
        };
        let (neighbour, own) = row.split_at_mut(extra);
        times(neighbour, step(0));
        for (x, part) in own.chunks_mut(4 >> l).enumerate() {
            times(part, step(x));
        }
    }
}

/// How a C-RAW's tile is dequantised.
struct Scales {
    /// Of each plane's bands, in the order they are coded.
    quants: Vec<Vec<Quant>>,
    map: Option<QpMap>,
    /// Whether a tile is on its left, so the high-pass bands' first column is its neighbour's.
    left: bool,
}

impl Scales {
    /// What dequantises a row of plane `p` at level `l` (0 finest), given the number of its band
    /// there and its own.
    fn of(&self, p: usize, l: usize) -> impl Fn(usize, usize, &mut [i32]) + Sync {
        let quants = &self.quants[p][first_band(l)..];
        move |i, y, row| {
            // A finer level's low-pass samples are the coarser one's, dequantised.
            if i > 0 || l == LEVELS - 1 {
                let extra = usize::from(self.left && i % 2 == 1);
                quants[i].scale(self.map.as_ref(), l, extra, y, row);
            }
        }
    }
}

/// Where the bands of level `l` (0 finest) are among a plane's, coded coarsest first: LL, HL, LH
/// and HH, a finer level's LL standing for the coarser one's last.
fn first_band(l: usize) -> usize {
    3 * (LEVELS - 1 - l)
}

/// A plane of a C-RAW's tile being read.
struct Reading<'a> {
    /// Its bands, in the order they are coded.
    bands: Vec<Coded<'a>>,
    /// The synthesis of each level but the finest, finest first, and the samples it gives.
    levels: Vec<(Level, Rows)>,
}

/// What reads a C-RAW's tile, down to the bands of the finest level: its planes, or `None` once
/// a band is damaged, for that spoils every row, so the tile is lost whole.
struct Reader<'a>(Option<Vec<Reading<'a>>>);

impl Reader<'_> {
    /// Read the bands as far as the first `to` low rows of the finest level need.
    fn read(&mut self, to: usize) {
        let whole = self.0.as_mut().and_then(|planes| {
            let bands = planes.par_iter_mut();
            let bands = bands.flat_map(|p| p.bands.par_iter_mut().with_max_len(1).enumerate());
            bands
                .map(|(i, band)| {
                    // LL and the first three are the coarsest level's. A row more than the
                    // level's share, for the last to look at; and one that is done with it.
                    let l = LEVELS - 1 - i.saturating_sub(1) / 3;
                    band.read((to >> l) + 2)
                })
                .collect::<Option<()>>()
        });
        if whole.is_none() {
            self.0 = None;
        }
    }

    /// The finest level's low-pass samples from what is read.
    fn coarse(&mut self, scales: &Scales, spare: &Spare) {
        let Some(planes) = &mut self.0 else { return };
        let planes = planes.par_iter_mut().enumerate();
        planes.for_each(|(p, Reading { bands, levels })| {
            for l in (1..LEVELS).rev() {
                let (finer, coarser) = levels.split_at_mut(l);
                let (level, out) = &mut finer[l - 1];
                let low = match coarser.first_mut() {
                    Some((_, samples)) => samples,
                    None => &mut bands[0].ahead,
                };
                level.bands[0].take(low);
                let highs = bands[first_band(l) + 1..].iter_mut();
                for (band, read) in level.bands[1..].iter_mut().zip(highs) {
                    band.take(&mut read.ahead);
                }
                level.samples(spare, &scales.of(p, l), out);
            }
        });
    }
}

/// What makes a C-RAW's tile of what is read.
struct Maker {
    /// Its first column in every plane, and how many it has.
    span: (usize, usize),
    /// The finest level of each plane; none of a damaged tile.
    levels: Vec<Level>,
}

impl Maker {
    /// Go on to the rows read.
    fn take(&mut self, reader: &mut Reader) {
        let Some(planes) = &mut reader.0 else {
            return self.levels.clear();
        };
        for (level, plane) in self.levels.iter_mut().zip(planes) {
            level.bands[0].take(&mut plane.levels[0].1);
            let highs = plane.bands[first_band(0) + 1..].iter_mut();
            for (band, read) in level.bands[1..].iter_mut().zip(highs) {
                band.take(&mut read.ahead);
            }
        }
    }

    /// The low rows `first` on straight to their sites, in `out` of as many pairs of the image's
    /// rows.
    fn finest(
        &self,
        h: &Header,
        scales: &Scales,
        first: usize,
        out: &mut [u16],
        [buffer, a, b]: &mut [Vec<i32>; 3],
    ) {
        let (x0, tw) = self.span;
        for (half, pair) in self.levels.as_chunks::<2>().0.iter().enumerate() {
            for (i, (level, lines)) in pair.iter().zip([&mut *a, &mut *b]).enumerate() {
                lines.resize(out.len() / (2 * h.width) * tw, 0);
                level.run(buffer, first, &scales.of(2 * half + i, 0), lines);
            }
            let (a, b) = if h.layout & 1 == 0 {
                (&*a, &*b)
            } else {
                (&*b, &*a)
            };
            let rows = out.chunks_exact_mut(h.width);
            let rows = rows.skip(half ^ usize::from(h.layout >> 1)).step_by(2);
            let lines = a.chunks_exact(tw).zip(b.chunks_exact(tw));
            for (row, (a, b)) in rows.zip(lines) {
                let sites = row[2 * x0..][..2 * tw].as_chunks_mut::<2>().0.iter_mut();
                sites
                    .zip(a.iter().zip(b))
                    .for_each(|(o, (&a, &b))| *o = [stored(a), stored(b)]);
            }
        }
    }
}

/// What reads a tile with `span` of the columns of planes `ph` rows high, with a tile on its left
/// or its right or neither, and what makes it.
fn halves<'a>(
    tile: &Tile<'a>,
    span: (usize, usize),
    ph: usize,
    (left, right): (bool, bool),
) -> (Reader<'a>, Maker) {
    let geo = widths(span.1, left, right);
    let mut m = [ph; LEVELS + 1];
    for l in 1..=LEVELS {
        m[l] = m[l - 1].div_ceil(2);
    }
    // Each band's width and rows.
    let mut parts = vec![(geo[LEVELS - 1].1, m[LEVELS])];
    for l in (0..LEVELS).rev() {
        let ((hw, lw, _), top, bottom) = (geo[l], m[l].div_ceil(2), m[l] / 2);
        parts.extend([(hw, top), (lw, bottom), (hw, bottom)]);
    }
    // widths() makes every level fit the next (seam_widths_fit_the_synthesis).
    let level = |l: usize| {
        let (hw, lw, ow) = geo[l];
        Level::new((lw, hw), left, (ow, m[l]))
    };
    let planes = tile.planes.iter().map(|bands| {
        let bands = bands.iter().zip(&parts).enumerate();
        let bands = bands.map(|(i, (b, &(width, rows)))| Coded::new(b.data, i == 0, width, rows));
        Some(Reading {
            bands: bands.collect::<Option<_>>()?,
            levels: (1..LEVELS)
                .map(|l| (level(l), Rows::new(geo[l].2)))
                .collect(),
        })
    });
    let maker = Maker {
        span,
        levels: tile.planes.iter().map(|_| level(0)).collect(),
    };
    (Reader(planes.collect()), maker)
}

/// Low rows of the finest level made at a time, a multiple of 4 for the coarser levels: enough to
/// go round the cores, and few enough that the bands' rows stay in the cache.
const STRIP: usize = 128;

/// The tiles of a C-RAW into `data`, an image of zeros, each `spans` columns of every plane from
/// its first; and how many rows of each are good.
fn wavelets(
    data: &mut [u16],
    h: &Header,
    tiles: &[Tile],
    spans: &[(usize, usize)],
) -> Result<Vec<usize>> {
    let ph = h.height / 2;
    let sides = |t: usize| (t > 0, t + 1 < tiles.len());
    let placed = tiles.iter().zip(spans).enumerate();
    let (mut readers, mut makers): (Vec<_>, Vec<_>) = placed
        .map(|(t, (tile, &span))| halves(tile, span, ph, sides(t)))
        .unzip();
    let read = |readers: &mut Vec<Reader>, to| readers.par_iter_mut().for_each(|r| r.read(to));
    let scales = |(t, tile): (usize, &Tile)| {
        let quants = |bands: &Vec<Band>| bands.iter().map(|b| Quant::new(b, h.v2)).collect();
        let map = || QpMap::new(tile.qp, spans[t].1, ph);
        Ok(Scales {
            quants: tile.planes.iter().map(quants).collect(),
            map: h.v2.then(map).transpose()?,
            left: sides(t).0,
        })
    };
    let ((), scales): ((), Result<Vec<Scales>>) = rayon::join(
        || read(&mut readers, STRIP),
        || tiles.par_iter().enumerate().map(scales).collect(),
    );
    let (scales, spare) = (scales?, Spare::default());
    let coarse = |readers: &mut Vec<Reader>| {
        let tiles = readers.par_iter_mut().zip(&scales);
        tiles.for_each(|(reader, scales)| reader.coarse(scales, &spare));
    };
    coarse(&mut readers);
    let (top, mut done) = (ph.div_ceil(2), 0);
    // An odd plane's last low row makes one row of it, not two.
    let from = |low: usize| (4 * low).min(h.height) * h.width;
    for next in (0..top).step_by(STRIP).map(|y| y + 2 * STRIP) {
        for (maker, reader) in makers.iter_mut().zip(&mut readers) {
            maker.take(reader);
        }
        // Every plane is as far on as another.
        let mut levels = makers.iter().flat_map(|m| &m.levels);
        let end = levels.next().map_or(done, Level::ready);
        // The next strip is read while this one is made: the coarser levels with the reading, for
        // a job that waits on others takes up a long one meanwhile.
        rayon::join(
            || {
                read(&mut readers, next);
                coarse(&mut readers);
            },
            || {
                data[from(done)..from(end)]
                    .par_chunks_mut(4 * RUN * h.width)
                    .enumerate()
                    .for_each(|(c, out)| {
                        spare.with(|work| {
                            for (maker, scales) in makers.iter().zip(&scales) {
                                maker.finest(h, scales, done + c * RUN, out, work);
                            }
                        });
                    });
            },
        );
        for level in makers.iter_mut().flat_map(|m| &mut m.levels) {
            level.finish(end);
        }
        done = end;
    }
    // A damaged tile is zero, the strips before its damage too.
    for maker in makers.iter().filter(|m| m.levels.is_empty()) {
        let (x0, tw) = maker.span;
        let rows = data.chunks_exact_mut(h.width);
        rows.for_each(|row| row[2 * x0..][..2 * tw].fill(0));
    }
    let good = makers
        .iter()
        .map(|m| if m.levels.is_empty() { 0 } else { ph });
    Ok(good.collect())
}

/// The XMP packet, in a box of its own beside `moov`.
pub(crate) fn xmp(bytes: &[u8]) -> Option<&[u8]> {
    boxes(bytes).find_map(|(kind, b)| b.strip_prefix(&XMP_UUID).filter(|_| &kind == b"uuid"))
}

/// Canon's metadata boxes: `CMT1` is a TIFF of IFD0's tags, `CMT2` of EXIF's and `CMT3` of
/// the maker note's.
pub(crate) fn metadata<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> Option<Tiff<'a>> {
    let (_, meta) =
        boxes(child(bytes, b"moov")?).find(|(k, u)| k == b"uuid" && u.starts_with(&CANON_UUID))?;
    Tiff::new(child(&meta[16..], kind)?)
}

/// The maker notes in the timed metadata's sample: records of a length, a kind and six bytes more,
/// of which kinds 7 to 9 hold more records, of a length, a tag and two bytes more, of which the
/// maker note's is a TIFF.
fn timed(sample: &[u8]) -> impl Iterator<Item = (u16, Tiff<'_>)> {
    fn records(bytes: &[u8], head: usize) -> impl Iterator<Item = (u16, &[u8])> {
        let mut at = 0;
        std::iter::from_fn(move || {
            let found = record(bytes, at, head)?;
            at = found.end;
            Some((found.kind, &bytes[found.start..found.end]))
        })
    }
    let held = records(sample, 12).filter(|(kind, _)| (7..=9).contains(kind));
    held.flat_map(|(kind, notes)| {
        let notes = records(notes, 8).filter(|&(tag, _)| tag == crate::tiff::tags::MAKER_NOTE);
        notes.filter_map(move |(_, note)| Some((kind, Tiff::new(note)?)))
    })
}

/// The maker notes that are beside the image and not in `CMT3`.
pub(crate) fn timed_notes(file: &[u8]) -> Vec<Tiff<'_>> {
    let tracks = tracks(file).into_iter();
    let notes = tracks.flat_map(|(_, sample)| timed(sample));
    notes.map(|(_, note)| note).collect()
}

/// The camera's neutral from the timed metadata's sample.
fn timed_balance(sample: &[u8]) -> Option<[f32; 3]> {
    let (_, note) = timed(sample).find(|&(kind, _)| kind == 8)?;
    balance::canon(&note, &note.ifd(note.first_ifd).ok()?)
}

/// What the metadata boxes say of the shot.
pub(crate) fn shot(bytes: &[u8]) -> Option<Shot> {
    let (exif, main) = (metadata(bytes, b"CMT2")?, metadata(bytes, b"CMT1")?);
    let first = |tiff: &Tiff| tiff.ifd(tiff.first_ifd).ok();
    Some(Shot::read(&[
        (&exif, &first(&exif)?),
        (&main, &first(&main)?),
    ]))
}

/// Decode a CR3, refusing images over `max_pixels`.
pub(crate) fn decode_within(bytes: &[u8], max_pixels: usize) -> Result<Raw> {
    let tracks = tracks(bytes);
    let (h, sample) = tracks
        .iter()
        .filter_map(|&(craw, sample)| {
            let cmp1 = child(craw?.get(82..)?, b"CMP1")?;
            Some((header(cmp1), sample))
        })
        // The first of the largest: the R5 and R7 add a second (dual-pixel) track as large.
        .rev()
        .max_by_key(|(h, _)| h.as_ref().map_or(0, |h| h.width * h.height))
        .ok_or("CR3 has no CRX image track")?;
    let h = h?;
    if h.width * h.height > max_pixels {
        return Err(Error::TooLarge(format!(
            "CR3 image of {}x{} is too large",
            h.width, h.height
        )));
    }
    let tiles = tiles(sample, &h)?;
    let mut data = vec![0u16; h.width * h.height];
    let (pw, ph) = (h.width / 2, h.height / 2);
    // Each tile's left edge and width, in plane samples.
    let mut x0 = 0;
    let spans: Vec<(usize, usize)> = tiles
        .iter()
        .map(|_| {
            let tw = (h.tile_width / 2).min(pw - x0);
            x0 += tw;
            (x0 - tw, tw)
        })
        .collect();
    let previews: Vec<&[u8]> = tracks
        .iter()
        .map(|&(_, s)| s)
        .chain(preview(bytes))
        .filter(|s| s.starts_with(&[0xff, 0xd8]))
        .collect();
    let mut previews = fit::Previews::new(&previews, &[], "Canon");
    previews.as_shot = tracks.iter().find_map(|&(_, s)| timed_balance(s));
    // The preview the colour is fitted to decodes alongside.
    let decode = || match h.levels {
        0 => Ok(planes(&mut data, &h, &tiles, &spans)),
        _ => wavelets(&mut data, &h, &tiles, &spans),
    };
    let (good, ()) = rayon::join(decode, || previews.prefetch());
    let good = good?;
    // Whether damage cost any rows, and how far down the most whole tile reaches.
    let partial = good.iter().any(|&rows| rows < ph);
    let reach = 2 * good.iter().max().copied().unwrap_or(0);
    let mut cfa = [0u8; 4];
    for (p, colour) in [0u8, 1, 1, 2].into_iter().enumerate() {
        let dy = (p >> 1) ^ usize::from(h.layout >> 1);
        let dx = (p & 1) ^ usize::from(h.layout & 1);
        cfa[dy * 2 + dx] = colour;
    }
    let (width, height) = (h.width as u32, h.height as u32);
    let mut area = (0, 0, width, height);
    // The maker note's SensorInfo, as in a CR2.
    if let Some(note) = metadata(bytes, b"CMT3")
        && let Some(info) = note
            .ifd(note.first_ifd)
            .ok()
            .and_then(|ifd| note.get(&ifd, CANON_SENSOR_INFO).ok()?)
        && let [_, _, _, _, _, left, top, right, bottom, ..] = info[..]
    {
        let [left, top, right, bottom] = [left, top, right, bottom].map(|v| v as u32);
        area = crate::geometry::active_area(width, height, top, left, bottom + 1, right + 1)
            .unwrap_or(area);
    }
    let orientation = metadata(bytes, b"CMT1")
        .and_then(|t| t.uint_or(&t.ifd(t.first_ifd).ok()?, ORIENTATION, 1).ok())
        .unwrap_or(1);
    if reach <= area.1 as usize {
        return Err("CR3 subband is truncated: none of the image survives".into());
    }
    let black = camera::masked_black(&data, h.width, area);
    let image = Image {
        width: h.width,
        height: h.height,
        data,
        cfa: Some(Cfa::bayer(camera::shifted(cfa, area.0, area.1))),
        hint: None,
        area,
        crop: (0, 0, area.2, area.3),
        black,
        white: White::Bits(14), // the only depth read
    };
    let raw = camera::finish_fitted(image, &previews, orientation);
    Ok(Raw { partial, ..raw })
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) fn fuzz_seeds() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("canon.cr3", cr3(0, 14)),
            ("canon_tiles.cr3", two_tiles(false, 1)),
            ("canon_tiles_v2.cr3", two_tiles(true, 2)),
        ]
    }

    use super::*;
    use crate::camera::canon::cr3_lines::{
        Bits, ESCAPE, ESCAPE_BITS, QP_ESCAPE, adapt, blend, med, signed,
    };
    use crate::camera::canon::cr3_wavelet::line;
    use crate::pinned::pinned;
    use crate::seeds::digits;
    use googletest::prelude::*;
    use proptest::prelude::*;
    use rstest::rstest;

    /// Bytes from a string of bits, most significant first, padded with zeros.
    fn bits(s: &str) -> Vec<u8> {
        let b: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
        b.chunks(8)
            .map(|c| (0..8).fold(0, |v, i| v << 1 | u8::from(c.get(i) == Some(&b'1'))))
            .collect()
    }

    /// The Rice code of `code` at `k`, as bits (section 5.2, no escape).
    fn rice(code: u32, k: u32) -> String {
        let low = (0..k)
            .rev()
            .map(|i| if code >> i & 1 == 1 { '1' } else { '0' });
        "0".repeat((code >> k) as usize) + "1" + &low.collect::<String>()
    }

    /// The same, or past `escape` zeros its escape: that many, a one, and the code in `n` bits.
    fn rice_or_raw(code: u32, k: u32, escape: u32, n: usize) -> String {
        match code >> k {
            z if z < escape => rice(code, k),
            _ => "0".repeat(escape as usize) + "1" + &format!("{code:0n$b}"),
        }
    }

    fn unsigned(v: i32) -> u32 {
        if v >= 0 {
            2 * v as u32
        } else {
            (-2 * v - 1) as u32
        }
    }

    #[rstest]
    #[case("1", 0, 0)]
    #[case("001 10", 2, 10)]
    #[case("0000001 0", 1, 12)]
    fn rice_codes_read_as_the_spec_works_them(#[case] s: &str, #[case] k: u32, #[case] code: u32) {
        assert_that!(Bits::new(&bits(s)).code(k, ESCAPE, ESCAPE_BITS), eq(code));
    }

    #[gtest]
    fn rice_escape_reads_a_raw_value_across_bytes() {
        let s = "0".repeat(41) + "1" + "100000000000000000011";
        let data = bits(&s);
        let mut b = Bits::new(&data);
        expect_that!(b.code(3, ESCAPE, ESCAPE_BITS), eq(0x100003));
        expect_that!(b.overran(), eq(false));
        expect_that!(b.bits(8), eq(0));
        expect_that!(b.overran(), eq(true));
    }

    #[gtest]
    fn signs_adaptation_and_prediction_follow_the_spec_examples() {
        expect_that!([0, 1, 2, 3, 4].map(signed), eq([0, -1, 1, -2, 2]));
        expect_that!(
            [adapt(2, 10), adapt(1, 12), adapt(0, 0), adapt(3, 3)],
            eq([2, 3, 0, 2])
        );
        expect_that!(
            [med(10, 12, 11), med(10, 12, 13), med(12, 10, 9)],
            eq([11, 10, 12])
        );
        expect_that!([4, 16, 22, 26, 32, 40].map(step), eq([1, 4, 8, 12, 25, 64]));
    }

    #[rstest]
    #[case(0, "1110", 9, 3, 1)]
    #[case(8, "11011", 9, 8, 8)]
    #[case(0, "0", 9, 0, 0)]
    // Reaching the end of the line reads no extra bits and keeps the state.
    #[case(4, "111", 3, 3, 5)]
    fn runs_step_and_settle_their_state(
        #[case] s: usize,
        #[case] stream: &str,
        #[case] remaining: usize,
        #[case] n: usize,
        #[case] after: usize,
    ) {
        let data = bits(stream);
        let mut lines = Lines::new(&data, 9).unwrap();
        lines.s = s;
        assert_that!(lines.run(remaining), some(eq(n)));
        assert_that!(lines.s, eq(after));
    }

    #[gtest]
    fn first_base_line_decodes_the_worked_example() {
        let data = [0xE4];
        let mut lines = Lines::new(&data, 4).unwrap();
        expect_that!(next_line(&mut lines, true).unwrap(), eq(&[0, 0, 0, -1][..]));
    }

    #[gtest]
    fn later_base_lines_predict_run_and_blend() {
        // Line 1 [5, 5, 5, 7]: no run on the first line once the left is nonzero.
        let mut s = String::from("0") + &rice(10, 0);
        let mut k = adapt(0, 10).min(15);
        for r in [0, 0, 2] {
            s += &rice(unsigned(r), k);
            k = adapt(k, unsigned(r)).min(15);
        }
        // Line 2 [5, 5, 5, 6]: left, top and top-right agree at x = 0 (left pad = top), so a
        // run of 2, then the top predicts 5 at x = 2 (blended with 7 - 5), then MED gives 7.
        s += "1 1 0";
        let blended = (unsigned(0) + 4) >> 1;
        s += &rice(unsigned(0), k);
        k = adapt(k, blended).min(15);
        s += &rice(unsigned(-1), k);
        let data = bits(&s);
        let mut lines = Lines::new(&data, 4).unwrap();
        expect_that!(next_line(&mut lines, true).unwrap(), eq(&[5, 5, 5, 7][..]));
        expect_that!(next_line(&mut lines, true).unwrap(), eq(&[5, 5, 5, 6][..]));
    }

    #[gtest]
    fn high_pass_lines_run_zeros_and_shift_the_next_symbol() {
        // First line [0, 0, 3]: a run of 2 ends at the last pixel, which is shifted.
        let s = String::from("1 1 0") + &rice(unsigned(3) - 1, 0);
        let data = bits(&s);
        let mut lines = Lines::new(&data, 3).unwrap();
        expect_that!(next_line(&mut lines, false).unwrap(), eq(&[0, 0, 3][..]));
    }

    /// Section 4.2's table for three levels, by `w mod 8`: (H, L) extras, finest first.
    const EXTRAS: [[(usize, usize); 3]; 8] = [
        [(1, 1), (1, 1), (1, 1)],
        [(1, 0), (1, 0), (1, 0)],
        [(1, 2), (2, 2), (2, 1)],
        [(1, 1), (1, 2), (2, 1)],
        [(1, 1), (1, 2), (2, 1)],
        [(1, 0), (1, 1), (1, 1)],
        [(1, 2), (2, 1), (1, 1)],
        [(1, 1), (1, 1), (1, 1)],
    ];

    #[gtest]
    fn seam_widths_are_the_spec_table() {
        for w in 22..400 {
            let mut n = w;
            let got = widths(w, false, true);
            for (l, &(hw, lw, _)) in got.iter().enumerate() {
                let extras = (hw - n / 2, lw - n.div_ceil(2));
                expect_that!(extras, eq(EXTRAS[w % 8][l]), "w {w} level {}", l + 1);
                n = n.div_ceil(2);
            }
            // A left seam adds its column, whatever is on the right.
            let both = widths(w, true, true);
            expect_that!(both, eq(got.map(|(hw, lw, made)| (hw + 1, lw, made))));
        }
    }

    #[gtest]
    fn eos_r_tiles_have_the_worked_example_widths() {
        expect_that!(
            widths(1722, false, true),
            eq([(862, 863, 1722), (432, 433, 863), (217, 217, 433)])
        );
        expect_that!(
            widths(1722, true, false),
            eq([(862, 861, 1722), (431, 431, 861), (216, 216, 431)])
        );
    }

    /// One line of 5/3 analysis (section 8.1), mirrored at both ends: (low, high).
    fn analyse(x: &[i32]) -> (Vec<i32>, Vec<i32>) {
        let m = x.len();
        let at = |i: usize| x[if i < m { i } else { m - 2 }];
        let h: Vec<i32> = (0..m / 2)
            .map(|i| x[2 * i + 1] - ((x[2 * i] + at(2 * i + 2)) >> 1))
            .collect();
        let hv = |i: isize| -> i32 {
            if h.is_empty() {
                0
            } else {
                h[i.clamp(0, h.len() as isize - 1) as usize]
            }
        };
        let l = (0..m.div_ceil(2))
            .map(|i| x[2 * i] + ((hv(i as isize - 1) + hv(i as isize) + 2) >> 2))
            .collect();
        (l, h)
    }

    #[gtest]
    fn synthesis_inverts_the_worked_example() {
        let mut out = vec![0; 5];
        line(&[10, 12, 11], &[1, -2], false, &mut out);
        expect_that!(out, eq(&[9, 11, 12, 10, 12]));
        expect_that!(analyse(&out), eq(&(vec![10, 12, 11], vec![1, -2])));
    }

    #[gtest]
    fn a_seam_continues_the_whole_line() {
        let x: Vec<i32> = (0..20).map(|i| (i * i * 37 % 101) - 50).collect();
        let (l, h) = analyse(&x);
        // The left tile has the right's first coefficients; the right tile the left's last
        // high-pass one.
        let [(hw, lw, ow), ..] = widths(10, false, true);
        let mut left = vec![0; ow];
        line(&l[..lw], &h[..hw], false, &mut left);
        expect_that!(left, eq(&x[..10].to_vec()));
        let mut right = vec![0; 10];
        line(&l[5..], &h[4..], true, &mut right);
        expect_that!(right, eq(&x[10..].to_vec()));
    }

    proptest! {
        /// What the synthesis indexes by (cr3_wavelet refuses what does not fit): every level's low-pass line covers half its
        /// output, a left seam has its extra column, and each level's output is as wide as
        /// the next finer level's low-pass line.
        #[test]
        fn seam_widths_fit_the_synthesis(w in 0usize..=u32::MAX as usize, left: bool, right: bool) {
            let g = widths(w, left, right);
            for l in 0..LEVELS {
                let (hw, lw, ow) = g[l];
                prop_assert!(lw >= ow.div_ceil(2), "{:?}", g);
                prop_assert!(!left || hw >= 1, "{:?}", g);
                prop_assert!(l == 0 || g[l - 1].1 <= ow, "{:?}", g);
            }
        }

        #[test]
        fn synthesis_inverts_analysis_of_any_line(x in prop::collection::vec(-8192i32..8192, 2..70)) {
            let (l, h) = analyse(&x);
            let mut out = vec![0; x.len()];
            line(&l, &h, false, &mut out);
            prop_assert_eq!(out, x);
        }

        #[test]
        fn two_d_synthesis_inverts_columns_then_rows(
            (w, m, px) in (2usize..12, 2usize..70)
                .prop_flat_map(|(w, m)| (Just(w), Just(m), prop::collection::vec(-8192i32..8192, w * m))),
            // How many rows of each band come at a time, until they are all in.
            steps in prop::collection::vec(prop::array::uniform4(0usize..20), 1..5),
        ) {
            // Columns first: low rows then high rows.
            let mut cols = vec![0; w * m];
            for c in 0..w {
                let (l, h) = analyse(&(0..m).map(|r| px[r * w + c]).collect::<Vec<_>>());
                for (r, v) in l.into_iter().chain(h).enumerate() {
                    cols[r * w + c] = v;
                }
            }
            let (mut low, mut high) = (Vec::new(), Vec::new());
            for r in 0..m {
                let (l, h) = analyse(&cols[r * w..][..w]);
                low.push(l);
                high.push(h);
            }
            let top = m.div_ceil(2);
            let bands = [&low[..top], &high[..top], &low[top..], &high[top..]];
            let mut level = Level::new((w.div_ceil(2), w / 2), false, (w, m));
            let mut out = Rows::new(w);
            for step in steps.into_iter().chain([[m; 4]]) {
                for (n, (rows, band)) in step.into_iter().zip(level.bands.iter_mut().zip(bands)) {
                    band.iter().skip(rows.end).take(n).for_each(|row| rows.push(row));
                }
                level.samples(&Spare::default(), &|_, _, _| {}, &mut out);
            }
            let got: Vec<i32> = (0..out.end).flat_map(|y| out.row(y).to_vec()).collect();
            prop_assert_eq!(got, px);
        }
    }

    #[gtest]
    fn qp_maps_give_each_level_its_step() {
        // One cell: an escape to the raw code 44, so 22, and qp 26.
        let data = bits(&("0".repeat(23) + "1" + "00101100"));
        let map = QpMap::new(&data, 8, 2).unwrap();
        expect_that!((&map.values, map.width, map.height), eq((&vec![26], 1, 1)));
        expect_that!([0, 1, 2].map(|l| map.row(l, 0)(0)), eq([26; 3]));
        expect_that!(step(26), eq(12));
        let fault = |data: &[u8]| QpMap::new(data, 8, 2).err().map(|e| e.to_string());
        expect_that!(fault(&[]), some(contains_substring("truncated")));
        // The code 9, so -5 and qp -1; then 7, so -4 and 0.
        expect_that!(
            fault(&bits("0000000001")),
            some(contains_substring("negative"))
        );
        expect_that!(fault(&bits("00000001")), none());
    }

    fn map_of(width: usize, height: usize, values: &[&[i32]]) -> QpMap {
        QpMap {
            values: values.concat().iter().map(|v| v + 4).collect(),
            width,
            height,
        }
    }

    #[gtest]
    fn coarser_levels_average_the_rows_of_the_qp_map() {
        let map = map_of(
            2,
            5,
            &[&[0, 100], &[1, 101], &[6, 106], &[8, 108], &[40, 140]],
        );
        let rows = |l| [0, 1].map(|y| map.row(l, y)(0));
        // The last row stands in for those past the end.
        expect_that!([0, 1, 2].map(rows), eq([[4, 5], [4, 11], [7, 44]]));
        expect_that!(map.row(1, 1)(1), eq(111));
    }

    #[gtest]
    fn a_row_is_scaled_by_the_qp_over_each_part_of_it() {
        let band = Band {
            data: &[],
            q: 26,
            qbase: 3,
            qmult: 8,
        };
        // QPs of 26, whose step is 12, and past the table of steps.
        let map = map_of(2, 1, &[&[22, 66]]);
        let scaled = |v2, l, extra| {
            let mut row = [1; 9];
            Quant::new(&band, v2).scale(Some(&map), l, extra, 0, &mut row);
            row
        };
        let far = 3 + step(70);
        expect_that!(scaled(false, 0, 0), eq([12; 9]));
        expect_that!(
            scaled(true, 0, 0),
            eq([15, 15, 15, 15, far, far, far, far, far])
        );
        expect_that!(
            scaled(true, 1, 1),
            eq([15, 15, 15, far, far, far, far, far, far])
        );
    }

    /// A band of `values`, rows of `w`, coded with no runs: none of a high-pass band's may be 0.
    fn coded(values: &[i32], w: usize, base: bool) -> Vec<u8> {
        let (mut s, mut k) = (String::new(), 0);
        let mut above = vec![0; w + 2];
        let mut ks = vec![0; w + 1];
        for (y, row) in values.chunks(w).enumerate() {
            let mut line = vec![if base && y > 0 { above[1] } else { 0 }];
            line.extend(row);
            for (x, &v) in row.iter().enumerate() {
                let (a, b, d) = (line[x], above[x + 1], above[x + 2]);
                let last = x + 1 == w;
                let code = if !base {
                    let run = !last && a == 0 && b == 0 && d == 0;
                    s += if run { "0" } else { "" };
                    unsigned(v) - u32::from(run)
                } else if y == 0 {
                    s += if a == 0 { "0" } else { "" };
                    unsigned(v - a)
                } else {
                    let run = !last && a == b && a == d;
                    s += if run { "0" } else { "" };
                    unsigned(v - if run { b } else { med(a, b, above[x]) })
                };
                s += &rice_or_raw(code, k, ESCAPE, ESCAPE_BITS as usize);
                let blended = base && y > 0 && !last;
                let next = adapt(k, if blended { blend(code, d, b) } else { code });
                k = next.min(15);
                if !base {
                    if !last && ks[x + 1] > next + 1 {
                        k = next + 1;
                    }
                    ks[x] = k;
                }
            }
            line.push(line[w] + 1);
            above = if base {
                line
            } else {
                [&line[..=w], &[0]].concat()
            };
        }
        bits(&s)
    }

    #[rstest]
    fn lossless_tiles_land_side_by_side(#[values(0, 1, 2, 3)] layout: u8) {
        let (spans, ph) = ([(0, 5), (5, 3)], 3);
        let h = Header {
            v2: false,
            width: 16,
            height: 2 * ph,
            tile_width: 10,
            layout,
            levels: 0,
            headers: 0,
        };
        let value = |p: usize, x: usize, y: usize| (1000 * p + 100 * y + 7 * x) as i32 - 2000;
        let data = spans.map(|(x0, tw)| {
            [0, 1, 2, 3].map(|p| {
                let rows = (0..ph).flat_map(|y| (x0..x0 + tw).map(move |x| value(p, x, y)));
                coded(&rows.collect::<Vec<_>>(), tw, true)
            })
        });
        let tiles = data.each_ref().map(|planes| Tile {
            qp: &[],
            planes: planes
                .iter()
                .map(|data| vec![Band { data, ..band_of(0) }])
                .collect(),
        });
        let mut out = vec![0; h.width * h.height];
        assert_that!(planes(&mut out, &h, &tiles, &spans), eq(&vec![ph; 2]));
        for (i, &v) in out.iter().enumerate() {
            let (x, y) = (i % h.width, i / h.width);
            let p = ((y % 2) ^ usize::from(layout >> 1)) * 2 + ((x % 2) ^ usize::from(layout & 1));
            assert_that!(v, eq(stored(value(p, x / 2, y / 2))));
        }
    }

    /// A band of plane `p`, scaled as no other plane's.
    fn band_of(p: usize) -> Band<'static> {
        Band {
            data: &[],
            q: 20 + p as u32,
            qbase: 1 + p as u32,
            qmult: 8,
        }
    }

    /// A level's synthesis as the description has it: every row, then every column.
    fn whole_level(
        bands: [&[i32]; 4],
        (lw, hw): (usize, usize),
        left: bool,
        (ow, m): (usize, usize),
    ) -> Vec<i32> {
        let rows = |low: &[i32], high: &[i32], n: usize| -> Vec<Vec<i32>> {
            let row = |y: usize| {
                let mut out = vec![0; ow];
                line(&low[y * lw..][..lw], &high[y * hw..][..hw], left, &mut out);
                out
            };
            (0..n).map(row).collect()
        };
        let low = rows(bands[0], bands[1], m.div_ceil(2));
        let high = rows(bands[2], bands[3], m / 2);
        let mut out = vec![0; ow * m];
        for x in 0..ow {
            let [l, h] = [&low, &high].map(|r| r.iter().map(|r| r[x]).collect::<Vec<_>>());
            let mut column = vec![0; m];
            line(&l, &h, false, &mut column);
            (0..m).for_each(|y| out[y * ow + x] = column[y]);
        }
        out
    }

    /// A QP map, and each plane's bands.
    type CodedTile = (Vec<u8>, Vec<Vec<Vec<u8>>>);

    /// C-RAW tiles of coefficients made up as they go, over more strips than one: decoded, they
    /// are what each level's synthesis whole makes of them, on the sites the layout has.
    #[rstest]
    fn a_c_raw_is_made_strip_by_strip(
        #[values(false, true)] v2: bool,
        #[values(1, 2)] tiles: usize,
        #[values(0, 1, 2, 3)] layout: u8,
        // The second and third have a coarser level end a strip before the finer one does.
        #[values(2 * STRIP + 1, 2 * STRIP + 8, 2 * STRIP + 14, 3 * STRIP, 4 * STRIP + 23)]
        ph: usize,
    ) {
        let tw = 22;
        let h = Header {
            v2,
            width: 2 * tw * tiles,
            height: 2 * ph,
            tile_width: 2 * tw,
            layout,
            levels: LEVELS,
            headers: 0,
        };
        let mut seed = 1u32;
        let mut noise = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) % n
        };
        // Which QPs, about 26: a base band without runs, but for its width as [`coded`] has it.
        let (qw, qh) = (tw.div_ceil(8), ph.div_ceil(2));
        let mut want = vec![0; h.width * h.height];
        let mut data: Vec<CodedTile> = Vec::new();
        for t in 0..tiles {
            let (left, right) = (t > 0, t + 1 < tiles);
            let qps: Vec<i32> = (0..qw * qh).map(|_| 18 + noise(9) as i32).collect();
            let geo = widths(tw, left, right);
            let mut m = [ph; LEVELS + 1];
            (1..=LEVELS).for_each(|l| m[l] = m[l - 1].div_ceil(2));
            let mut planes = Vec::new();
            for p in 0..4 {
                let mut streams = Vec::new();
                let mut low = Vec::new();
                for l in (0..LEVELS).rev() {
                    let ((hw, lw, ow), n) = (geo[l], 1 << l);
                    let (top, bottom) = (m[l].div_ceil(2), m[l] / 2);
                    let mut band = |w: usize, rows: usize, base: bool, extra: usize| {
                        let values: Vec<i32> = (0..w * rows)
                            .map(|_| match base {
                                true => noise(400) as i32 - 200,
                                false => [-2, -1, 1, 2, 3][noise(5) as usize],
                            })
                            .collect();
                        streams.push(coded(&values, w, base));
                        let scaled = values.iter().enumerate().map(|(i, v)| {
                            let (x, y) = ((i % w).saturating_sub(extra), i / w);
                            let column = (x / (4 >> l)).min(qw - 1);
                            let qp = |i: usize| qps[(y * n + i).min(qh - 1) * qw + column] + 4;
                            let mean = (0..n).map(qp).sum::<i32>() / n as i32;
                            let own = band_of(p);
                            v * if v2 {
                                own.qbase as i32 + step(mean as u32)
                            } else {
                                step(own.q)
                            }
                        });
                        scaled.collect::<Vec<i32>>()
                    };
                    if l + 1 == LEVELS {
                        low = band(lw, top, true, 0);
                    }
                    let extra = usize::from(left);
                    let highs = [(hw, top, extra), (lw, bottom, 0), (hw, bottom, extra)];
                    let [hl, lh, hh] = highs.map(|(w, rows, extra)| band(w, rows, false, extra));
                    low = whole_level([&low, &hl, &lh, &hh], (lw, hw), left, (ow, m[l]));
                }
                let (dy, dx) = (
                    (p / 2) ^ usize::from(layout >> 1),
                    (p % 2) ^ usize::from(layout & 1),
                );
                for (i, &v) in low.iter().enumerate() {
                    let (x, y) = (2 * (t * tw + i % tw) + dx, 2 * (i / tw) + dy);
                    want[y * h.width + x] = stored(v);
                }
                planes.push(streams);
            }
            data.push((qp_coded(&qps, qw), planes));
        }
        let held = |data: &[CodedTile]| {
            let tiles: Vec<Tile> = data
                .iter()
                .map(|(qp, planes)| Tile {
                    qp,
                    planes: planes
                        .iter()
                        .enumerate()
                        .map(|(p, bands)| {
                            bands
                                .iter()
                                .map(|data| Band { data, ..band_of(p) })
                                .collect()
                        })
                        .collect(),
                })
                .collect();
            let spans: Vec<_> = (0..tiles.len()).map(|t| (t * tw, tw)).collect();
            let mut out = vec![0; h.width * h.height];
            let good = wavelets(&mut out, &h, &tiles, &spans);
            good.map(|good| (good, out))
        };
        let (good, out) = held(&data).unwrap();
        assert_that!(good, eq(&vec![ph; tiles]));
        let wrong = (0..out.len()).find(|&i| out[i] != want[i]);
        assert_that!(wrong.map(|i| (i % h.width, i / h.width)), none());
        // A band that ends early costs its tile, all of it, and no other.
        let last = data.last_mut().unwrap();
        let cut = last.1[2][9].len() * 3 / 4;
        last.1[2][9].truncate(cut);
        let (good, out) = held(&data).unwrap();
        let mut kept = vec![ph; tiles];
        kept[tiles - 1] = 0;
        assert_that!(good, eq(&kept));
        for row in want.chunks_exact_mut(h.width) {
            row[2 * tw * (tiles - 1)..].fill(0);
        }
        assert_that!(out == want, eq(true));
        // A QP map that does so costs the file.
        data[0].0.truncate(9);
        assert_that!(held(&data).is_err(), eq(v2));
    }

    /// A QP map of rows of `w`, coded.
    fn qp_coded(values: &[i32], w: usize) -> Vec<u8> {
        let (mut s, mut k) = (String::new(), 0u32);
        let mut above: Option<Vec<i32>> = None;
        for row in values.chunks(w) {
            let mut line = vec![above.as_ref().map_or(0, |a| a[1])];
            line.extend(row);
            for (x, &v) in row.iter().enumerate() {
                let pred = above
                    .as_ref()
                    .map_or(line[x], |a| med(line[x], a[x + 1], a[x]));
                let code = unsigned(v - pred);
                s += &rice_or_raw(code, k, QP_ESCAPE, 8);
                let blended = above.as_ref().filter(|_| x + 1 < w);
                k = adapt(k, blended.map_or(code, |a| blend(code, a[x + 2], a[x + 1]))).min(7);
            }
            above = Some(line);
        }
        bits(&s)
    }

    /// A first base-band line of nonzero `values`, with no runs (section 5.6).
    fn first_line(values: &[i32]) -> Vec<u8> {
        let (mut s, mut k, mut left) = (String::from("0"), 0, 0);
        for &v in values {
            let code = unsigned(v - left);
            s += &rice(code, k);
            k = adapt(k, code).min(15);
            left = v;
        }
        bits(&s)
    }

    fn boxed(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend(kind);
        out.extend(payload);
        out
    }

    /// A lossless 4x2 CR3 whose plane `p` is `[3 + p, 2 - p]` (one tile, one line a plane).
    fn cr3(layout: u8, bits_field: u8) -> Vec<u8> {
        let mut cmp1 = vec![0; 36];
        cmp1[4..6].copy_from_slice(&0x100u16.to_be_bytes());
        for (at, v) in [(8, 4u32), (12, 2), (16, 4), (20, 2), (28, 112)] {
            cmp1[at..at + 4].copy_from_slice(&v.to_be_bytes());
        }
        cmp1[24..27].copy_from_slice(&[bits_field, 0x40 | layout, 0]);
        let planes: Vec<Vec<u8>> = (0..4).map(|p| first_line(&[3 + p, 2 - p])).collect();
        let total: usize = planes.iter().map(Vec::len).sum();
        let mut sample = [0xff, 0x01, 0, 8].to_vec();
        sample.extend((total as u32).to_be_bytes());
        sample.extend([0; 4]);
        for (p, data) in planes.iter().enumerate() {
            let size = (data.len() as u32).to_be_bytes();
            sample.extend([0xff, 0x02, 0, 8]);
            sample.extend(size);
            sample.extend([(p as u8) << 4 | 8, 0, 0, 0]);
            sample.extend([0xff, 0x03, 0, 8]);
            sample.extend(size);
            sample.extend((4u32 << 19).to_be_bytes());
        }
        sample.extend([0; 4]);
        assert_eq!(sample.len(), 112);
        sample.extend(planes.concat());
        in_boxes(&cmp1, &sample, &[])
    }

    /// The file of an image header and its sample, with `more` in its moov.
    fn in_boxes(cmp1: &[u8], sample: &[u8], more: &[u8]) -> Vec<u8> {
        let mut craw = vec![0; 82];
        craw.extend(boxed(b"CMP1", cmp1));
        let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend(boxed(b"CRAW", &craw));
        let mut stsz = vec![0; 4];
        stsz.extend((sample.len() as u32).to_be_bytes());
        stsz.extend(1u32.to_be_bytes());
        let ftyp = boxed(b"ftyp", b"crx \0\0\0\x01crx isom");
        // The sample sits after ftyp, moov and mdat's header; moov's size does not depend
        // on the offset's value.
        let moov_of = |at: u64| {
            let mut co64 = vec![0, 0, 0, 0, 0, 0, 0, 1];
            co64.extend(at.to_be_bytes());
            let stbl = [
                boxed(b"stsd", &stsd),
                boxed(b"stsz", &stsz),
                boxed(b"co64", &co64),
            ]
            .concat();
            let trak = boxed(b"mdia", &boxed(b"minf", &boxed(b"stbl", &stbl)));
            boxed(b"moov", &[more, &boxed(b"trak", &trak)].concat())
        };
        let at = (ftyp.len() + moov_of(0).len() + 8) as u64;
        [ftyp, moov_of(at), boxed(b"mdat", sample)].concat()
    }

    /// An image header for `[w, h]` in tiles of `tile` across, its sample's headers `headers` long.
    fn cmp1_of(v2: bool, [w, h, tile, headers]: [u32; 4], kind: [u8; 3]) -> Vec<u8> {
        let mut cmp1 = vec![0; 36];
        cmp1[4] = 1 + u8::from(v2);
        for (at, v) in [(8, w), (12, h), (16, tile), (20, h), (28, headers)] {
            cmp1[at..at + 4].copy_from_slice(&v.to_be_bytes());
        }
        cmp1[24..27].copy_from_slice(&kind);
        cmp1
    }

    /// The headers of a sample's `tiles`: per plane its bands' sizes, each with three bytes unused.
    /// A second version's tiles have five bytes of QP and three of something else before them.
    fn heads_of(v2: bool, tiles: &[Vec<Vec<usize>>]) -> Vec<u8> {
        let mut out = Vec::new();
        let second = u8::from(v2) << 4;
        for (t, planes) in tiles.iter().enumerate() {
            let size = |n: usize| (n as u32).to_be_bytes();
            let all = size(planes.iter().flatten().sum());
            let tile = [&all[..], &[t as u8, 0, 0, 0]].concat();
            let table = [size(5), [0, 3, 0, 0]].concat();
            let tile = [&tile[..], if v2 { &table } else { &[] }].concat();
            out.extend([&[0xff, 1 | second, 0, tile.len() as u8], &tile[..]].concat());
            for (p, bands) in planes.iter().enumerate() {
                out.extend([0xff, 2 | second, 0, 8]);
                out.extend(size(bands.iter().sum()));
                out.extend([(p as u8) << 4 | 8, 0, 0, 0]);
                for (b, &n) in bands.iter().enumerate() {
                    let q = 4 + (p + b) as u32;
                    let how = if v2 {
                        [
                            &[b as u8 & 15, 0, 0, 7][..],
                            &q.to_be_bytes(),
                            &[0, 3, 0, 0],
                        ]
                        .concat()
                    } else {
                        (q << 19 | (b as u32 & 15) << 28 | 3).to_be_bytes().to_vec()
                    };
                    let band = [&size(n)[..], &how].concat();
                    out.extend([&[0xff, 3 | second, 0, band.len() as u8], &band[..]].concat());
                }
            }
        }
        out.extend([0; 4]);
        out
    }

    /// A lossless 32x12 CR3 of two tiles, 20 and 12 across, its left 4 columns masked, with its
    /// metadata: orientation 6, an ISO and the sensor's borders.
    fn two_tiles(v2: bool, layout: u8) -> Vec<u8> {
        let (spans, ph) = ([(0, 10), (10, 6)], 6);
        let value = |p: usize, x: usize, y: usize| match x {
            0 | 1 => (p + (x + y) % 3) as i32 - 7680,
            _ => (300 * p + 50 * y + 7 * x) as i32 - 5000,
        };
        let planes = spans.map(|(x0, tw)| {
            let plane = |p| {
                let rows = (0..ph).flat_map(|y| (x0..x0 + tw).map(move |x| value(p, x, y)));
                [coded(&rows.collect::<Vec<_>>(), tw, true), vec![0; 3]].concat()
            };
            [0, 1, 2, 3].map(plane)
        });
        let sizes = planes
            .each_ref()
            .map(|t| t.iter().map(|p| vec![p.len()]).collect());
        let mut sample = heads_of(v2, &sizes);
        let cmp1 = cmp1_of(
            v2,
            [32, 12, 20, sample.len() as u32],
            [14, 0x40 | layout, 0],
        );
        for tile in &planes {
            sample.extend([0; 8].iter().filter(|_| v2));
            sample.extend(tile.concat());
        }
        let tiff = |entry: [u8; 12], after: &[u8]| {
            [&b"II*\0\x08\0\0\0\x01\0"[..], &entry, &[0; 4], after].concat()
        };
        let borders = [0u16, 32, 12, 0, 0, 5, 1, 30, 10, 0, 0, 0, 0];
        let [tag, tag_high] = CANON_SENSOR_INFO.to_le_bytes();
        let meta = [
            &CANON_UUID[..],
            &boxed(b"CMT1", &tiff(*b"\x12\x01\x03\0\x01\0\0\0\x06\0\0\0", &[])),
            &boxed(
                b"CMT2",
                &tiff(*b"\x27\x88\x03\0\x01\0\0\0\x20\x03\0\0", &[]),
            ),
            &boxed(
                b"CMT3",
                &tiff(
                    [tag, tag_high, 3, 0, 13, 0, 0, 0, 26, 0, 0, 0],
                    borders.map(u16::to_le_bytes).as_flattened(),
                ),
            ),
        ]
        .concat();
        in_boxes(&cmp1, &sample, &boxed(b"uuid", &meta))
    }

    /// Each byte of the headers changed, they are read or refused as they were.
    #[test]
    fn headers_are_read_as_they_were() {
        let mut lines = Vec::new();
        let mut each = |name: &str, bytes: &[u8], read: &dyn Fn(&[u8]) -> String| {
            lines.push(format!("{name} whole {}", read(bytes)));
            for at in 0..bytes.len() {
                let mut bytes = bytes.to_vec();
                let own = bytes[at];
                let mut told = digits(&read(&bytes[..at]));
                for v in [
                    0,
                    1,
                    2,
                    4,
                    8,
                    16,
                    0x80,
                    0xff,
                    own ^ 1,
                    own ^ 2,
                    own.wrapping_add(4),
                ] {
                    bytes[at] = v;
                    told += &digits(&read(&bytes));
                }
                lines.push(format!("{name} {at} {told}"));
            }
        };
        for (name, v2, size, kind) in [
            ("one", false, [30, 8, 16, 90], [14, 0x41, 0]),
            ("two", true, [32, 6, 32, 90], [14, 0x42, 3]),
        ] {
            each(name, &cmp1_of(v2, size, kind), &|b| {
                format!("{:?}", header(b))
            });
        }
        for (name, v2, levels, tiles) in [
            ("tiles", false, 0, 2),
            ("tiles_v2", true, 0, 2),
            ("bands", false, 3, 1),
        ] {
            let bands = if levels == 0 { 1 } else { 10 };
            let plane = |p: usize| (0..bands).map(|b| 3 + p + b).collect::<Vec<_>>();
            let heads = heads_of(v2, &vec![(0..4).map(plane).collect(); tiles]);
            let h = Header {
                v2,
                width: 16 * tiles,
                height: 4,
                tile_width: 16,
                layout: 0,
                levels,
                headers: heads.len(),
            };
            each(name, &heads, &|heads| {
                let mut sample = heads.to_vec();
                sample.resize(h.headers, 0);
                sample.extend((0..400).map(|i| i as u8));
                format!("{:?}", super::tiles(&sample, &h))
            });
        }
        pinned("cr3_headers", &lines, |_| 0.0);
    }

    /// The file's borders, filter and black are those its boxes give, by where red sits.
    #[rstest]
    fn two_tiles_make_a_picture(#[values(false, true)] v2: bool, #[values(0, 1, 2, 3)] layout: u8) {
        let file = two_tiles(v2, layout);
        let raw = decode_within(&file, 32 * 12).unwrap();
        assert_eq!((raw.width, raw.partial, raw.orientation), (32, false, 6));
        assert_eq!(raw.active_area, (5, 1, 26, 10));
        // The first colour of the area's corner, at column 5 and row 1.
        let own = [[0, 1, 1, 2], [1, 0, 2, 1], [1, 2, 0, 1], [2, 1, 1, 0]][layout as usize];
        assert_eq!(raw.cfa, Some(Cfa::bayer([own[3], own[2], own[1], own[0]])));
        // The value of the plane's own sample at column 12 and row 4: the second tile's.
        let (dy, dx) = (usize::from(layout >> 1), usize::from(layout & 1));
        let at = |p: usize| raw.data[(8 + (p >> 1 ^ dy)) * 32 + 24 + (p & 1 ^ dx)];
        let want = |p: u16| 8192 - 5000 + 300 * p + 200 + 84;
        assert_eq!([0, 1, 2, 3].map(at), [0, 1, 2, 3].map(want));
    }

    #[gtest]
    fn the_first_of_the_largest_tracks_is_the_image() {
        let trak = |w, h| {
            let file = in_boxes(&cmp1_of(false, [w, h, w, 4], [14, 0x40, 0]), &[0; 40], &[]);
            boxed(b"trak", path(&file, &[b"moov", b"trak"]).unwrap())
        };
        for (sizes, want) in [
            ([(20, 2), (8, 8)], "8x8 "),
            ([(8, 8), (20, 2)], "8x8 "),
            ([(4, 16), (8, 8)], "4x16 "),
        ] {
            let moov = boxed(b"moov", &sizes.map(|(w, h)| trak(w, h)).concat());
            let file = [boxed(b"ftyp", b"crx "), moov, vec![0; 2000]].concat();
            let error = decode_within(&file, 1).unwrap_err().to_string();
            expect_that!(error, contains_substring(want));
        }
    }

    /// A box may give its size in eight bytes, or none: it is then the rest.
    #[gtest]
    fn boxes_have_sizes_of_every_kind() {
        let long = [
            &[0, 0, 0, 1][..],
            b"long",
            &[0, 0, 0, 0, 0, 0, 0, 19],
            b"abc",
        ]
        .concat();
        let rest = [&[0; 4][..], b"restdefg"].concat();
        let all = [boxed(b"some", b"xy"), long, rest].concat();
        let want: [([u8; 4], &[u8]); 3] =
            [(*b"some", b"xy"), (*b"long", b"abc"), (*b"rest", b"defg")];
        expect_that!(boxes(&all).collect::<Vec<_>>(), eq(&want.to_vec()));
        // No box is shorter than its own head.
        expect_that!(boxes(&[0, 0, 0, 7, 0, 0, 0, 0]).count(), eq(0));
        expect_that!(boxes(&[0, 0, 0, 8, 0, 0, 0, 0]).count(), eq(1));
    }

    #[gtest]
    fn the_preview_is_found_apart_from_the_tracks() {
        let jpeg = b"\xff\xd8 a preview";
        let held = [&[0; 16][..], jpeg].concat();
        let box_of = |uuid: [u8; 16]| {
            let body = [&uuid[..], &[0; 8], &boxed(b"PRVW", &held)].concat();
            [cr3(0, 14), boxed(b"uuid", &body)].concat()
        };
        expect_that!(preview(&box_of(PREVIEW_UUID)), some(eq(&jpeg[..])));
        expect_that!(preview(&box_of(CANON_UUID)), none());
        expect_that!(preview(&cr3(0, 14)), none());
    }

    #[gtest]
    fn the_timed_metadata_gives_the_balance() {
        // A TIFF whose one directory holds ColorData of 582 shorts, its balance 25 in.
        let mut note =
            b"II*\0\x08\0\0\0\x01\0\x01\x40\x03\0\x46\x02\0\0\x1a\0\0\0\0\0\0\0".to_vec();
        let mut data = [0u16; 582];
        data[25..29].copy_from_slice(&[2048, 1024, 1024, 1280]);
        note.extend(data.map(u16::to_le_bytes).as_flattened());
        let record = |kind: u16, head: usize, body: &[u8]| {
            let mut out = ((head + body.len()) as u32).to_le_bytes().to_vec();
            out.extend(kind.to_le_bytes());
            out.resize(head, 0);
            out.extend(body);
            out
        };
        let notes = [record(0x8769, 8, b"exif"), record(0x927c, 8, &note)].concat();
        let sample = [record(1, 12, b"time"), record(8, 12, &notes)].concat();
        expect_that!(timed_balance(&sample), some(eq([0.5, 1.0, 0.8])));
        expect_that!(timed_balance(&sample[..sample.len() - 1]), none());
        // A record too short for its own head ends them.
        expect_that!(
            timed_balance(&[&[4, 0, 0, 0][..], &sample].concat()),
            none()
        );
    }

    /// Each model counts its photos at its own place in the state, which is in the second of the
    /// notes beside the image here.
    #[cfg(feature = "metadata")]
    #[rstest]
    #[case("EOS R3", 4009)]
    #[case("EOS R5", 2801)]
    #[case("EOS R6", 2801)]
    #[case("EOS R6m2", 3369)]
    #[case("EOS R8", 3369)]
    #[case("EOS R50", 3369)]
    #[case("EOS R7", 3219)]
    #[case("EOS R10", 3219)]
    #[case("EOS R100", 2767)]
    #[case("EOS RP", 2400)]
    #[case("PowerShot G5 X Mark II", 2709)]
    fn the_timed_state_has_the_count(#[case] model: &str, #[case] at: usize) {
        // A TIFF of one entry of bytes after it.
        let tiff = |tag: u16, kind: u16, bytes: &[u8]| {
            let mut out = b"II*\0\x08\0\0\0\x01\0".to_vec();
            out.extend([tag, kind].map(u16::to_le_bytes).as_flattened());
            let numbers = [bytes.len() as u32, 26, 0];
            out.extend(numbers.map(u32::to_le_bytes).as_flattened());
            out.extend(bytes);
            out
        };
        let record = |kind: u16, head: usize, body: &[u8]| {
            let mut out = ((head + body.len()) as u32).to_le_bytes().to_vec();
            out.extend(kind.to_le_bytes());
            out.resize(head, 0);
            out.extend(body);
            out
        };
        let mut state = vec![0; 5000];
        state[at..at + 4].copy_from_slice(&12_345u32.to_le_bytes());
        let notes = [
            record(0x927c, 8, &tiff(0x4001, 1, &[0; 8])),
            record(0x927c, 8, &tiff(0x000D, 7, &state)),
        ];
        let model = tiff(0x0110, 2, format!("Canon {model}\0").as_bytes());
        let kept = [
            &CANON_UUID[..],
            &boxed(b"CMT1", &model),
            &boxed(b"CMT3", &tiff(0x0095, 2, b"Lens\0")),
        ]
        .concat();
        let sample = record(8, 12, &notes.concat());
        let file = in_boxes(&[0; 36], &sample, &boxed(b"uuid", &kept));
        let count = crate::metadata::read(&file).unwrap().camera.shutter_count;
        assert_that!(count, some(eq(12_345)));
    }

    #[gtest]
    fn the_metadata_boxes_say_how_it_was_taken() {
        // Each a TIFF of one entry: the maker, and the ISO.
        let tiff = |entry: &[u8]| [b"II*\0\x08\0\0\0\x01\0", entry, &[0; 4]].concat();
        let make = tiff(b"\x0f\x01\x02\0\x04\0\0\0EOS\0");
        let iso = tiff(b"\x27\x88\x03\0\x01\0\0\0\x20\x03\0\0");
        let meta = [
            &CANON_UUID[..],
            &boxed(b"CMT1", &make),
            &boxed(b"CMT2", &iso),
        ]
        .concat();
        let other = boxed(b"uuid", &[0; 24]);
        let moov = boxed(b"moov", &[other, boxed(b"uuid", &meta)].concat());
        let shot = Shot::of(&[boxed(b"ftyp", b"crx "), moov].concat());
        expect_that!(
            (shot.make.as_deref(), shot.iso),
            eq((Some("EOS"), Some(800)))
        );
    }

    #[gtest]
    fn a_band_whose_data_runs_out_is_lost() {
        let data = first_line(&[5, -3, 7]);
        let read = |data: &[u8], to| {
            let mut band = Coded::new(data, true, 3, 9).unwrap();
            band.read(to).map(|()| band.ahead.row(0).to_vec())
        };
        expect_that!(read(&data, 1), some(eq(&vec![5, -3, 7])));
        expect_that!(read(&data, 2), none());
        expect_that!(read(&[], 1), none());
        // A lossless value outside 14 bits is damage too, though the data has not run out.
        let plane = |values: &[i32]| {
            let (data, w) = (first_line(values), values.len());
            lossless(&data, w, vec![&mut vec![0; w]])
        };
        // Steps small enough for the Rice parameter to keep up.
        let ramp = |last: i32| [3, 9, 27, 81, 243, 729, 2187, 6000, last];
        expect_that!(plane(&ramp(8191)), eq(1));
        expect_that!(plane(&ramp(8192)), eq(0));
        expect_that!(plane(&ramp(-8192)), eq(1));
        expect_that!(plane(&ramp(-8193)), eq(0));
    }

    #[rstest]
    #[case(0, [[3, 4, 2, 1], [5, 6, 0, -1]])]
    #[case(1, [[4, 3, 1, 2], [6, 5, -1, 0]])]
    #[case(3, [[6, 5, -1, 0], [4, 3, 1, 2]])]
    fn planes_land_where_the_layout_puts_red(#[case] layout: u8, #[case] rows: [[i32; 4]; 2]) {
        let file = cr3(layout, 14);
        assert!(is_cr3(&file));
        let raw = decode_within(&file, 8).unwrap();
        let want: Vec<u16> = rows.concat().iter().map(|v| (8192 + v) as u16).collect();
        assert_that!((raw.width, raw.height, raw.data), eq(&(4, 2, want)));
    }

    #[gtest]
    fn a_cr3_whose_data_runs_out_comes_back_partial() {
        let mut file = cr3(0, 14);
        let whole = decode_within(&file, 16).unwrap();
        expect_that!(whole.partial, eq(false));
        // Twice the height, on the same data: a second line a plane that is not there.
        let cmp1 = file.windows(4).position(|w| w == b"CMP1").unwrap() + 4;
        for at in [12, 20] {
            file[cmp1 + at..][..4].copy_from_slice(&4u32.to_be_bytes());
        }
        let cut = decode_within(&file, 16).unwrap();
        expect_that!((cut.height, cut.partial), eq((4, true)));
        expect_that!(cut.data, eq(&[whole.data, vec![0; 8]].concat()));
    }

    #[rstest]
    #[case(cr3(0, 12), "not supported")]
    #[case(cr3(0, 14)[..100].to_vec(), "no CRX image track")]
    #[case({ let mut f = cr3(0, 14); let n = f.len(); f[n - 8..].fill(0); f }, "subband is truncated")]
    #[case({ let mut f = cr3(0, 14); f.pop(); f }, "no CRX image track")]
    #[case({ let mut f = cr3(0, 14); let at = f.windows(2).rposition(|w| w == [0xff, 0x03]).unwrap(); f[at + 1] = 0x7f; f }, "header 0xff7f is unknown")]
    fn bad_files_are_refused(#[case] file: Vec<u8>, #[case] message: &str) {
        assert_that!(
            decode_within(&file, 8).err().unwrap().to_string(),
            contains_substring(message)
        );
    }

    #[gtest]
    fn oversized_images_and_other_formats_are_refused() {
        expect_that!(
            decode_within(&cr3(0, 14), 7).err().unwrap().to_string(),
            contains_substring("too large")
        );
        expect_that!(is_cr3(b"\0\0\0\x18ftypheic"), eq(false));
    }

    #[gtest]
    fn a_sample_is_where_it_is_said_to_be() {
        for (name, file) in fuzz_seeds() {
            let places = sample_places(&file);
            expect_that!(places, not(is_empty()), "{name}");
            for ((at, len, picture), (_, sample)) in places.into_iter().zip(tracks(&file)) {
                expect_that!(&file[at..at + len], eq(sample), "{name}");
                expect_that!(picture, eq(true), "{name}");
            }
        }
    }
}
