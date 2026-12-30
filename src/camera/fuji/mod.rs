//! Fujifilm's RAF: a header naming a JPEG preview, a table of tagged values (sizes, crop,
//! filter) and the raw section, which in all but the oldest files is a TIFF whose
//! directory 0xF000 describes the samples. The oldest hold bare 16-bit samples, most of them
//! from SuperCCD sensors, whose photosites lie on a grid turned 45 degrees.

mod raf_lines;
mod rafc;

use crate::camera::{self, Image, White, balance};
use crate::develop::fit;
use crate::tiff::Tiff;
use crate::{Cfa, Error, Raw, Result};

const MAGIC: &[u8] = b"FUJIFILMCCD-RAW ";

/// Where the header places the JPEG preview.
const PREVIEW: usize = 84;
const RAW_SIZE: u16 = 0x100;
const CROP_ORIGIN: u16 = 0x110;
const CROP_SIZE: u16 = 0x111;
const SENSOR_SIZE: u16 = 0x121;
const LAYOUT: u16 = 0x130;
const XTRANS: u16 = 0x131;
const BLACK: u16 = 0x4000;

pub(crate) const RAF_DIRECTORY: u16 = 0xF000;
const RAF_WIDTH: u16 = 0xF001;
const RAF_HEIGHT: u16 = 0xF002;
const RAF_BITS: u16 = 0xF003;
/// How samples are packed: 1 most significant bit first in little-endian 32-bit words, 0 least
/// significant first (measured on 30 files).
const RAF_PACKING: u16 = 0xF006;
const RAF_OFFSET: u16 = 0xF007;
const RAF_LENGTH: u16 = 0xF008;
const RAF_BLACK: u16 = 0xF00A;
/// The gains of green, red and blue; and in older files' table, of green, red, green and blue.
const RAF_BALANCE: u16 = 0xF00E;
const OLD_BALANCE: u16 = 0x2FF0;

const ORIENTATION: u16 = 274;

pub(crate) fn is_raf(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

fn be32(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// The header's table: a count, then tag, size and value, all big-endian.
fn tags(table: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = Vec::new();
    let mut at = 4;
    let n = be32(table, 0).unwrap_or(0).min(1024);
    while out.len() < n {
        let Some(head) = table.get(at..at + 4) else {
            break;
        };
        let tag = u16::from_be_bytes([head[0], head[1]]);
        let size = usize::from(u16::from_be_bytes([head[2], head[3]]));
        let Some(value) = table.get(at + 4..at + 4 + size) else {
            break;
        };
        out.push((tag, value));
        at += 4 + size;
    }
    out
}

/// The file's table.
pub(crate) fn table(bytes: &[u8]) -> Option<Vec<(u16, &[u8])>> {
    let (at, len) = (be32(bytes, 92)?, be32(bytes, 96)?);
    Some(tags(bytes.get(at..at.checked_add(len)?)?))
}

/// The camera's neutral in an older file's table.
fn old_balance(tags: &[(u16, &[u8])]) -> Option<[f32; 3]> {
    let (_, v) = tags.iter().find(|(t, _)| *t == OLD_BALANCE)?;
    let &[g, r, _, b, ..] = v.as_chunks::<2>().0 else {
        return None;
    };
    balance::neutral([r, g, b].map(|v| u16::from_be_bytes(v).into()))
}

/// A tag holding two big-endian u16s.
fn pair(tags: &[(u16, &[u8])], tag: u16) -> Option<(u32, u32)> {
    let (_, v) = tags.iter().find(|(t, _)| *t == tag)?;
    let v = v.get(..4)?;
    Some((
        u32::from(u16::from_be_bytes([v[0], v[1]])),
        u32::from(u16::from_be_bytes([v[2], v[3]])),
    ))
}

/// The orientation in a JPEG's EXIF, or 1.
pub(crate) fn jpeg_orientation(jpeg: &[u8]) -> u32 {
    Tiff::of_jpeg(jpeg)
        .and_then(|tiff| {
            let ifd0 = tiff.ifd(tiff.first_ifd).ok()?;
            tiff.uint(&ifd0, ORIENTATION).ok()
        })
        .unwrap_or(1)
}

/// The preview, a whole JPEG.
pub(crate) fn preview(bytes: &[u8]) -> Option<&[u8]> {
    let (off, len) = (be32(bytes, PREVIEW)?, be32(bytes, PREVIEW + 4)?);
    bytes.get(off..off.checked_add(len)?)
}

/// The EXIF of the preview.
pub(crate) fn exif(bytes: &[u8]) -> Option<Tiff<'_>> {
    Tiff::of_jpeg(bytes.get(be32(bytes, PREVIEW)?..)?)
}

pub(crate) fn decode_within(bytes: &[u8], max_pixels: usize) -> Result<Raw> {
    let bad = || "Fujifilm RAF header is damaged";
    let section = |at: usize| -> Option<&[u8]> {
        let (off, len) = (be32(bytes, at)?, be32(bytes, at + 4)?);
        bytes.get(off..off.checked_add(len)?)
    };
    let preview = section(PREVIEW).filter(|j| j.starts_with(&[0xFF, 0xD8]));
    let table = tags(section(92).ok_or_else(bad)?);
    // A file cut short keeps what it has of its raw section: the decoders read the rest as
    // damage (compressed stripes come back partial).
    let raw = be32(bytes, 100)
        .zip(be32(bytes, 104))
        .and_then(|(off, len)| bytes.get(off..off.saturating_add(len).min(bytes.len())))
        .ok_or_else(bad)?;
    let previews: Vec<&[u8]> = preview.into_iter().collect();
    let mut fitting = fit::Previews::new(&previews, &[], "Fujifilm");
    fitting.as_shot = old_balance(&table);
    let orientation = preview.map_or(1, jpeg_orientation);
    if !matches!(raw.get(..2), Some(b"II" | b"MM")) {
        // The camera's name follows the magic and version.
        let tiles = if bytes.get(28..41) == Some(b"DBP for GX680") {
            8
        } else {
            1
        };
        // The F700 stores twice the samples its section's length claims, to the file's end.
        let rest = be32(bytes, 100).and_then(|o| bytes.get(o..)).unwrap_or(raw);
        let (image, wide) = bare(raw, rest, &table, tiles, max_pixels)?;
        let mut raw = camera::finish_fitted(image, &fitting, orientation);
        if let Some(wide) = wide {
            widen(&mut raw, wide);
        }
        return Ok(raw);
    }
    let tiff = Tiff::new(raw).ok_or_else(bad)?;
    let ifd0 = tiff.ifd(tiff.first_ifd)?;
    let dir = tiff.ifd(tiff.uint(&ifd0, RAF_DIRECTORY)? as usize)?;
    let (w, h) = (
        tiff.uint(&dir, RAF_WIDTH)? as usize,
        tiff.uint(&dir, RAF_HEIGHT)? as usize,
    );
    if w == 0 || h == 0 || w.saturating_mul(h) > max_pixels {
        return Err(Error::size("Fujifilm RAW", w, h, max_pixels));
    }
    let bits = tiff.uint(&dir, RAF_BITS)?;
    let (off, len) = (
        tiff.uint(&dir, RAF_OFFSET)? as usize,
        tiff.uint(&dir, RAF_LENGTH)? as usize,
    );
    let samples = raw
        .get(off..off.saturating_add(len).min(raw.len()))
        .ok_or("Fujifilm RAW data lies outside the file")?;
    let xtrans = table.iter().any(|(t, _)| *t == XTRANS);
    let short = samples.len() < w * h * bits as usize / 8;
    let samples = || -> Result<(Vec<u16>, bool)> {
        if short && samples.starts_with(b"IS") {
            compressed_layout(&table, xtrans)?;
            rafc::decode(samples, w, h, bits, xtrans)
        } else if short {
            Err(Error::Unsupported(
                "Fujifilm RAF data is compressed in a way fcs-raw does not read".into(),
            ))
        } else if samples.len() < w * h * 2 && matches!(bits, 12 | 14) {
            let packing = match tiff.uint_or(&dir, RAF_PACKING, 0)? {
                1 => camera::Packing::Msb32,
                _ => camera::Packing::Lsb,
            };
            let stride = crate::geometry::row_bytes(w, bits as usize).unwrap_or(0);
            let data = camera::unpack_as(samples, w, h, bits, packing, stride, "Fujifilm")?;
            Ok((data, false))
        } else {
            Ok((
                camera::unpack_choose(samples, w, h, bits, "Fujifilm", !xtrans)?,
                false,
            ))
        }
    };
    if let Some([g, r, b, ..]) = tiff.get(&dir, RAF_BALANCE)?.as_deref() {
        fitting.as_shot = balance::neutral([*r, *g, *b]);
    }
    // The preview the raw is fitted to decodes alongside it.
    let (data, ()) = rayon::join(samples, || fitting.prefetch());
    let (data, partial) = data?;
    let crop = crop_of(&table, w, h);
    // As stated: beyond the crop may lie more of the picture, or zeros (F550EXR, X-T5 at 16:9).
    let black = tiff.get(&dir, RAF_BLACK)?.and_then(|mut v| {
        v.truncate(4);
        camera::four(v)
    });
    // X-Trans: the 6x6 pattern from the sensor's corner, stored last cell first.
    let cfa = table.iter().find(|(t, _)| *t == XTRANS).and_then(|(_, p)| {
        let reversed: Vec<u8> = p.iter().rev().copied().collect();
        Cfa::new(6, 6, &reversed)
    });
    let image = Image {
        width: w,
        height: h,
        data,
        cfa,
        hint: filter(&table).and_then(|f| camera::bayer(f.try_into().ok()?)),
        area: (0, 0, w as u32, h as u32),
        crop,
        black,
        white: White::Bits(bits),
    };
    let raw = camera::finish_fitted(image, &fitting, orientation);
    Ok(Raw { partial, ..raw })
}

/// The filter the table states, from the sensor's corner and stored last cell first. Each
/// cell's low two bits name its colour; 1 and 3 are both green.
fn filter(table: &[(u16, &[u8])]) -> Option<Vec<u8>> {
    let (_, l) = table.iter().find(|(t, _)| *t == LAYOUT)?;
    Some(
        l.iter()
            .rev()
            .map(|&c| if c & 3 == 3 { 1 } else { c & 3 })
            .collect(),
    )
}

/// The compressor fixes where the colours lie: one X-Trans arrangement, or a Bayer pattern
/// with its greens on the anti-diagonal (RGGB or BGGR; swapping red and blue only relabels).
fn compressed_layout(table: &[(u16, &[u8])], xtrans: bool) -> Result<()> {
    let find = |tag| table.iter().find(|(t, _)| *t == tag).map(|(_, v)| *v);
    let fits = if xtrans {
        find(XTRANS).is_some_and(|l| {
            l.iter()
                .rev()
                .copied()
                .eq(rafc::XTRANS.iter().flatten().map(|&c| c as u8))
        })
    } else {
        filter(table).is_none_or(|f| matches!(f.as_slice(), [0, 1, 1, 2] | [2, 1, 1, 0]))
    };
    if fits {
        Ok(())
    } else {
        Err(Error::Unsupported(
            "Fujifilm compressed RAF has a colour layout fcs-raw does not read".into(),
        ))
    }
}

/// The crop the table gives, or the whole frame.
fn crop_of(table: &[(u16, &[u8])], w: usize, h: usize) -> crate::geometry::Rect {
    let full = (0, 0, w as u32, h as u32);
    match (pair(table, CROP_ORIGIN), pair(table, CROP_SIZE)) {
        (Some((y, x)), Some((ch, cw))) => {
            crate::geometry::default_crop(w as u32, h as u32, x, y, cw, ch).unwrap_or(full)
        }
        _ => full,
    }
}

/// Samples stored as `tiles` columns of tiles, each whole tile after the last, put back in
/// rows. The DBP for GX680 stores eight (688 wide), as LibRaw reads it; no other file in the
/// corpus does, and neither its samples nor its table told it apart from them.
fn untile(data: Vec<u16>, w: usize, h: usize, tiles: usize) -> Vec<u16> {
    if tiles <= 1 || !w.is_multiple_of(tiles) {
        return data;
    }
    let tw = w / tiles;
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x / tw) * tw * h + y * tw + x % tw))
        .map(|i| data[i])
        .collect()
}

/// How a SuperCCD's samples are stored: a stored row to each of the sensor's rows, two
/// stored rows to one (most compacts), or two stored columns to one (the S2 Pro).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lines {
    Rows,
    Pairs,
    Columns,
}

/// A bare raw section: 16-bit samples, sized by the table. On a turned (SuperCCD) sensor,
/// which byte 1 of the layout tag marks by bit 3 clear (so in all 16 of the corpus, and
/// set in its two others), they come back as upright RGB.
fn bare(
    raw: &[u8],
    rest: &[u8],
    table: &[(u16, &[u8])],
    tiles: usize,
    max_pixels: usize,
) -> Result<(Image, Option<Image>)> {
    let (h, w) = pair(table, RAW_SIZE).ok_or("Fujifilm RAF gives no raw size")?;
    let (w, h) = (w as usize, h as usize);
    let turned = is_turned(table);
    if w == 0 || h == 0 || w.saturating_mul(h) > max_pixels {
        // A refusal names the size it would come out at.
        return Err(match pair(table, SENSOR_SIZE).filter(|_| turned) {
            Some((lh, lw)) if w > 0 && h > 0 => {
                let (w, h) = upright_size(lw as usize / 2, lh as usize);
                Error::TooLarge(format!("Fujifilm RAW has unsupported size {w}x{h}"))
            }
            _ => Error::size("Fujifilm RAW", w, h, max_pixels),
        });
    }
    let data = untile(
        camera::unpack_choose(raw, w, h, 16, "Fujifilm", false)?,
        w,
        h,
        tiles,
    );
    // Black per filter position: the masked borders around these frames are fills.
    let black = table.iter().find(|(t, _)| *t == BLACK).and_then(|(_, v)| {
        let at = |i: usize| {
            Some(f32::from(u16::from_be_bytes([
                *v.get(2 * i)?,
                *v.get(2 * i + 1)?,
            ])))
        };
        Some([at(0)?, at(1)?, at(2)?, at(3)?])
    });
    if !turned {
        let crop = crop_of(table, w, h);
        return Ok((
            Image {
                width: w,
                height: h,
                black,
                data,
                // RGGB from the corner, as LibRaw reads both in the corpus (S5500, S200EXR, whose
                // samples mislead the guess).
                cfa: Some(Cfa::bayer([0, 1, 1, 2])),
                hint: None,
                area: (0, 0, w as u32, h as u32),
                crop,
                white: White::Bits(16),
            },
            None,
        ));
    }
    let (lh, lw) = pair(table, SENSOR_SIZE).ok_or("Fujifilm SuperCCD RAF gives no sensor size")?;
    // SuperCCD SR (F700): each site's second, less sensitive photodiode fills alternate rows.
    // The file holds both (twice the rows the table gives, little-endian). LibRaw keeps only
    // the main photodiodes; we merge in the second for highlights the main one clipped.
    let level = |parity: usize| -> u64 {
        (parity..h)
            .step_by(2 * 7)
            .flat_map(|y| data[y * w..(y + 1) * w].iter().step_by(5))
            .map(|&v| u64::from(v))
            .sum()
    };
    let black = black.map_or(0.0, |b| b.iter().sum::<f32>() / 4.0);
    let fit = || "Fujifilm SuperCCD RAF's sizes do not fit its samples";
    let turn = |data: &[u16]| upright(data, w, h, lw as usize / 2, lh as usize, black);
    if 4 * level(1) < level(0) {
        let (main, second) =
            photodiodes(rest, w, h).ok_or("Fujifilm SuperCCD SR RAF data ends early")?;
        let wide = turn(&merged(&main, &second, w, black, 2)).ok_or_else(fit)?;
        return Ok((turn(&main).ok_or_else(fit)?, Some(wide)));
    }
    Ok((turn(&data).ok_or_else(fit)?, None))
}

/// `raw`, fitted to the preview from the main photodiodes alone, given `wide`'s samples with
/// the second's highlights: exposed so its mid-tones land where they did, the highlights the
/// main ones clipped rolling off above the knee instead. (Fitting `wide` itself would set
/// the recovered highlights against the preview's tone-compressed ones and darken it all.)
fn widen(raw: &mut Raw, wide: Image) {
    let (White::Stated(white), true) = (wide.white, wide.data.len() == raw.data.len()) else {
        return;
    };
    raw.exposure += (white / raw.white[0]).log2();
    raw.white = [white; 3];
    raw.data = wide.data;
}

/// SuperCCD SR's `w x h` main and second photodiodes: the even and odd rows of `2h`
/// little-endian rows.
fn photodiodes(rest: &[u8], w: usize, h: usize) -> Option<(Vec<u16>, Vec<u16>)> {
    let both = rest.get(..w.checked_mul(h)?.checked_mul(4)?)?;
    let words: Vec<u16> = both
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect();
    let rows = |parity: usize| -> Vec<u16> {
        words
            .chunks_exact(w)
            .skip(parity)
            .step_by(2)
            .flatten()
            .copied()
            .collect()
    };
    Some((rows(0), rows(1)))
}

/// The main photodiodes, with highlights from the second, `k` times less sensitive.
///
/// Measured on the F700: the second sits at the same site and is linear, but `k` depends on
/// the site's colour (12.9, 15.3 and 17.2), which repeats every four rows and `cols` columns
/// (two as the F700 stores them), so it is measured per class from the main photodiode's mid-tones. The main one compresses
/// above about 82% of its clip, so the second takes over between 50% and 75%. Fujifilm sold
/// the sensor as four times the range: values are held to four times the main clip, which
/// keeps them in 16 bits and the main photodiode's precision whole.
pub(crate) fn merged(main: &[u16], second: &[u16], w: usize, black: f32, cols: usize) -> Vec<u16> {
    let clip = f32::from(main.iter().copied().max().unwrap_or(0)) - black;
    let class = |i: usize| (i / w % 4) * cols + i % w % cols;
    let mut ratios = vec![Vec::<f32>::new(); 4 * cols];
    for (i, (&m, &s)) in main.iter().zip(second).enumerate() {
        let (m, s) = (f32::from(m) - black, f32::from(s) - black);
        if (0.1 * clip..0.5 * clip).contains(&m) && s > 0.0 {
            ratios[class(i)].push(m / s);
        }
    }
    // A class with too few mid-tones to measure keeps its main photodiode alone.
    let middle = |r: &mut Vec<f32>| {
        (r.len() >= 256).then(|| {
            let mid = r.len() / 2;
            *r.select_nth_unstable_by(mid, f32::total_cmp).1
        })
    };
    let k: Vec<Option<f32>> = ratios.iter_mut().map(middle).collect();
    let (from, to, top) = (0.5 * clip, 0.75 * clip, 4.0 * clip + black);
    main.iter()
        .zip(second)
        .enumerate()
        .map(|(i, (&m, &s))| {
            let mf = f32::from(m) - black;
            let Some(k) = k[class(i)].filter(|_| mf > from) else {
                return m;
            };
            let t = ((mf - from) / (to - from)).min(1.0);
            let wide = (f32::from(s) - black) * k;
            ((1.0 - t) * mf + t * wide + black)
                .clamp(0.0, top.min(65535.0))
                .round() as u16
        })
        .collect()
}

/// The site under a cell of the turned grid: the sensor's row and column, or with two
/// stored rows to one, the stored row and column (see [`upright`]).
fn site(lines: Lines, fw: usize, hh: usize, row: isize, col: isize) -> Option<(usize, usize)> {
    let fw = fw as isize;
    let ((r, c), (rows, cols)) = match lines {
        Lines::Rows => {
            let c = col + fw - 1 - row;
            ((col - (c + 1).div_euclid(2), c), (hh, 2 * fw as usize))
        }
        _ => {
            let r = row + col - (fw - 1);
            ((r, col - (r + 1).div_euclid(2)), (2 * hh, fw as usize))
        }
    };
    (r >= 0 && c >= 0 && (r as usize) < rows && (c as usize) < cols)
        .then_some((r as usize, c as usize))
}

/// The size [`upright`] gives a sensor of `2 * fw` sites by `hh` rows.
pub(crate) fn upright_size(fw: usize, hh: usize) -> (usize, usize) {
    let side = |n: usize| (n.saturating_sub(1) as f64 / std::f64::consts::FRAC_1_SQRT_2) as usize;
    (side(fw), side(hh))
}

/// Whether the header's table says the samples are a SuperCCD's, turned 45 degrees.
fn is_turned(table: &[(u16, &[u8])]) -> bool {
    let layout = table.iter().find(|(t, _)| *t == LAYOUT);
    layout
        .and_then(|(_, v)| v.get(1))
        .is_some_and(|b| b & 8 == 0)
}

/// Whether decoding gives full colour a pixel: a SuperCCD's samples, which are put upright.
pub(crate) fn is_linear(bytes: &[u8]) -> bool {
    let place = |at| Some((be32(bytes, at)?, be32(bytes, at + 4)?));
    let section = |(at, len): (usize, usize)| bytes.get(at..at.checked_add(len)?);
    let bare = place(100)
        .and_then(|(at, _)| bytes.get(at..at.checked_add(2)?))
        .is_some_and(|b| !matches!(b, b"II" | b"MM"));
    bare && place(92)
        .and_then(section)
        .is_some_and(|table| is_turned(&tags(table)))
}

/// A SuperCCD's samples, `w` x `h` as stored, put upright. Its sensor, `2 * fw` sites by
/// `hh` rows, is centred in what is stored. Turned 45 degrees, each site is a cell of a
/// Bayer grid (GBRG, as LibRaw has it) `fw + hh` wide: for the sensor's row `r` and
/// column `c`, row `fw - 1 + r - c / 2` and column `r + (c + 1) / 2` (with two stored rows
/// to one, row `r` of the stored pair and column `c`: row `fw - 1 - c + r / 2` and column
/// `c + (r + 1) / 2`). Both measured from LibRaw's unrotated output. Each upright pixel is
/// sampled between cells, demosaiced from its 3x3 neighbours, one cell apart.
pub(crate) fn upright(
    data: &[u16],
    w: usize,
    h: usize,
    fw: usize,
    hh: usize,
    black: f32,
) -> Option<Image> {
    let lines = if w >= 2 * fw && h >= hh {
        Lines::Rows
    } else if w >= fw && h >= 2 * hh {
        Lines::Pairs
    } else if h >= fw && w >= 2 * hh {
        Lines::Columns
    } else {
        return None;
    };
    if fw == 0 || hh == 0 {
        return None;
    }
    // The stored frame's corner and size, and the sample at row `r`, column `c` of the
    // sensor (or of the stored pair).
    let (cw, ch) = match lines {
        Lines::Rows => (2 * fw, hh),
        Lines::Pairs => (fw, 2 * hh),
        Lines::Columns => (2 * hh, fw),
    };
    let (x0, y0) = ((w - cw) / 2, (h - ch) / 2);
    let at = |r: usize, c: usize| match lines {
        Lines::Columns => data[(y0 + c) * w + x0 + r],
        _ => data[(y0 + r) * w + x0 + c],
    };
    let cell = |row: isize, col: isize| -> Option<f32> {
        let (r, c) = site(lines, fw, hh, row, col)?;
        Some((f32::from(at(r, c)) - black).max(0.0))
    };
    let colour = |row: isize, col: isize| [[1, 2], [0, 1]][(row & 1) as usize][(col & 1) as usize];
    let rgb = |row: isize, col: isize| -> Option<[f32; 3]> {
        cell(row, col)?;
        let mut sum = [0.0f32; 3];
        let mut n = [0u32; 3];
        for dy in -1..=1 {
            for dx in -1..=1 {
                if let Some(v) = cell(row + dy, col + dx) {
                    let k = colour(row + dy, col + dx);
                    // A cell's own colour is its own value.
                    if (dy, dx) == (0, 0) {
                        sum[k] = v;
                        n[k] = u32::MAX;
                    } else if n[k] != u32::MAX {
                        sum[k] += v;
                        n[k] += 1;
                    }
                }
            }
        }
        Some(std::array::from_fn(|k| match n[k] {
            u32::MAX => sum[k],
            0 => 0.0,
            n => sum[k] / n as f32,
        }))
    };
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let (wo, ho) = upright_size(fw, hh);
    let mut out = Vec::with_capacity(wo * ho * 3);
    for v in 0..ho {
        for u in 0..wo {
            // Turned on its side, the sensor comes out mirrored: read its rows from the end.
            let u = if lines == Lines::Columns {
                wo - 1 - u
            } else {
                u
            };
            let row = (fw - 1) as f64 + (v as f64 - u as f64) * half;
            let col = (u + v) as f64 * half;
            let (r0, c0) = (row.floor(), col.floor());
            let (fr, fc) = ((row - r0) as f32, (col - c0) as f32);
            let mut px = [0.0f32; 3];
            let mut weight = 0.0;
            for (dr, dc, wgt) in [
                (0, 0, (1.0 - fr) * (1.0 - fc)),
                (0, 1, (1.0 - fr) * fc),
                (1, 0, fr * (1.0 - fc)),
                (1, 1, fr * fc),
            ] {
                if let Some(c) = rgb(r0 as isize + dr, c0 as isize + dc) {
                    px.iter_mut().zip(c).for_each(|(p, c)| *p += wgt * c);
                    weight += wgt;
                }
            }
            out.extend(px.map(|p| (p / weight.max(f32::EPSILON)).round() as u16));
        }
    }
    let peak = (y0..y0 + ch)
        .flat_map(|y| &data[y * w + x0..y * w + x0 + cw])
        .max()
        .copied()
        .unwrap_or(0);
    let white = ((1u32 << (16 - peak.leading_zeros())) - 1) as f32 - black;
    Some(Image {
        width: wo,
        height: ho,
        data: out,
        cfa: None,
        hint: None,
        area: (0, 0, wo as u32, ho as u32),
        crop: (0, 0, wo as u32, ho as u32),
        black: None,
        white: White::Stated(white),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) fn fuzz_seeds() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("compressed.raf", compressed_raf()),
            ("f700.raf", f700()),
            ("gx680.raf", gx680()),
            ("xtrans.raf", xtrans()),
        ]
    }

    use super::*;
    use crate::pinned::{chance, pinned, sum};
    use googletest::prelude::*;

    #[gtest]
    fn the_header_table_is_read_until_its_count() {
        let mut t = 3u32.to_be_bytes().to_vec();
        t.extend([0x01, 0x00, 0, 4, 0x0f, 0xae, 0x17, 0x80]);
        t.extend([0x01, 0x10, 0, 2, 7, 8]);
        // The third runs past the end and is dropped.
        t.extend([0x01, 0x11, 0, 9, 1]);
        let got = tags(&t);
        expect_that!(got.len(), eq(2));
        expect_that!(pair(&got, 0x100), some(eq((4014, 6016))));
        expect_that!(pair(&got, CROP_ORIGIN), none());
    }

    #[gtest]
    fn orientation_comes_from_the_previews_exif() {
        // A big-endian TIFF with one entry: orientation 6.
        let mut tiff = b"MM\0\x2a\0\0\0\x08\0\x01".to_vec();
        tiff.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0]);
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend(&tiff);
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend(((app1.len() + 2) as u16).to_be_bytes());
        jpeg.extend(&app1);
        jpeg.extend([0xFF, 0xDA, 0, 2]);
        expect_that!(jpeg_orientation(&jpeg), eq(6));
        expect_that!(jpeg_orientation(&[0xFF, 0xD8, 0xFF, 0xDA, 0, 2]), eq(1));
    }

    proptest::proptest! {
        /// Every site has the cell LibRaw puts it in (measured on an S3 Pro and an E550).
        #[test]
        fn sites_are_found_from_their_cells(fw in 2usize..60, hh in 2usize..60, a in 0usize..10_000, b in 0usize..10_000) {
            let (r, c) = (a % hh, b % (2 * fw));
            let (row, col) = (fw - 1 + r - c / 2, r + c.div_ceil(2));
            proptest::prop_assert_eq!(site(Lines::Rows, fw, hh, row as isize, col as isize), Some((r, c)));
            let (r, c) = (a % (2 * hh), b % fw);
            let (row, col) = (fw - 1 - c + r / 2, c + r.div_ceil(2));
            proptest::prop_assert_eq!(site(Lines::Pairs, fw, hh, row as isize, col as isize), Some((r, c)));
        }
    }

    #[gtest]
    fn cells_off_the_sensor_have_no_site() {
        // The turned grid's corner holds no site in either layout.
        expect_that!(site(Lines::Rows, 7, 5, 0, 0), none());
        expect_that!(site(Lines::Pairs, 7, 5, 0, 0), none());
        expect_that!(site(Lines::Pairs, 7, 5, 6, 0), some(eq((0, 0))));
        // On a row of the sensor, left of its first column.
        expect_that!(site(Lines::Rows, 7, 5, 10, 0), none());
    }

    #[gtest]
    fn tiles_are_put_back_in_rows() {
        // Two tiles of 2x3: the left one stored first.
        let stored = vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        expect_that!(
            untile(stored.clone(), 4, 3, 2),
            eq(&vec![1, 2, 7, 8, 3, 4, 9, 10, 5, 6, 11, 12])
        );
        // One tile is the image, and three do not make it up.
        for tiles in [0, 1, 3] {
            expect_that!(untile(stored.clone(), 4, 3, tiles), eq(&stored));
        }
    }

    #[rstest::rstest]
    #[case::rows(Lines::Rows, 2 * 40 + 6, 24 + 4)]
    #[case::pairs(Lines::Pairs, 40 + 6, 2 * 24 + 4)]
    #[case::columns(Lines::Columns, 2 * 24 + 4, 40 + 6)]
    fn an_even_sensor_comes_out_upright_and_even(
        #[case] lines: Lines,
        #[case] w: usize,
        #[case] h: usize,
    ) {
        let (fw, hh) = (40, 24);
        // A frame of 7 around the sensor, whose sites all read 1000 over a black of 100.
        let mut data = vec![7u16; w * h];
        let (cw, ch) = match lines {
            Lines::Rows => (2 * fw, hh),
            Lines::Pairs => (fw, 2 * hh),
            Lines::Columns => (2 * hh, fw),
        };
        let (x0, y0) = ((w - cw) / 2, (h - ch) / 2);
        for y in y0..y0 + ch {
            data[y * w + x0..y * w + x0 + cw].fill(1100);
        }
        let image = upright(&data, w, h, fw, hh, 100.0).unwrap();
        let (wo, ho) = (
            ((fw - 1) as f64 * 2f64.sqrt()) as usize,
            ((hh - 1) as f64 * 2f64.sqrt()) as usize,
        );
        assert_that!((image.width, image.height), eq((wo, ho)));
        assert_that!(image.data.iter().all(|&v| v == 1000), eq(true));
        assert_that!(image.white, eq(White::Stated(2047.0 - 100.0)));
    }

    /// A RAF without a preview: its header `table`, and its raw section's `entries` and samples.
    fn raf(table: &[u8], entries: &[(u16, u32)], samples: &[u8]) -> Vec<u8> {
        let count = entries.len() as u16 + 2;
        let at = 26 + 2 + 12 * u32::from(count) + 4;
        let places = [(RAF_OFFSET, at), (RAF_LENGTH, samples.len() as u32)];
        let directory = |entries: &[(u16, u32)]| {
            let mut out = (entries.len() as u16).to_le_bytes().to_vec();
            for (tag, value) in entries {
                out.extend(tag.to_le_bytes());
                out.extend([4, 0, 1, 0, 0, 0]);
                out.extend(value.to_le_bytes());
            }
            out.extend([0; 4]);
            out
        };
        let tiff = [
            b"II*\0\x08\0\0\0",
            &directory(&[(RAF_DIRECTORY, 26)])[..],
            &directory(&[entries, &places].concat()),
            samples,
        ]
        .concat();
        let mut file = MAGIC.to_vec();
        file.resize(84, b'0');
        let raw_at = 108 + table.len() as u32;
        for v in [0, 0, 108, table.len() as u32, raw_at, tiff.len() as u32] {
            file.extend(v.to_be_bytes());
        }
        [&file, table, &tiff].concat()
    }

    /// Which RAFs a SuperCCD's samples make: turned by the header's table, in no TIFF.
    #[gtest]
    fn a_turned_sensor_is_told_by_its_table() {
        let entry = |tag: u16, v: &[u8]| {
            let head = [tag.to_be_bytes(), (v.len() as u16).to_be_bytes()].concat();
            [&head[..], v].concat()
        };
        let of = |entries: &[Vec<u8>]| {
            [&(entries.len() as u32).to_be_bytes()[..], &entries.concat()].concat()
        };
        let other = entry(0x131, &[0, 0]);
        for (layout, turned) in [(0, true), (7, true), (8, false), (0xFF, false)] {
            let table = of(&[other.clone(), entry(LAYOUT, &[0, layout])]);
            expect_that!(is_turned(&tags(&table)), eq(turned), "{layout}");
            // The raw section here is a TIFF, which has a layout of its own.
            let file = raf(&table, &[], &[]);
            expect_that!(is_linear(&file), eq(false));
            let mut bare = file;
            let raw_at = 108 + table.len();
            bare[raw_at..raw_at + 2].copy_from_slice(&[0, 0]);
            expect_that!(is_linear(&bare), eq(turned));
        }
        expect_that!(is_turned(&tags(&of(&[other]))), eq(false));
        expect_that!(is_turned(&tags(&of(&[entry(LAYOUT, &[0])]))), eq(false));
    }

    /// A RAF holding rafc's two-stripe, 780x18 compressed test stream.
    fn compressed_raf() -> Vec<u8> {
        let size = [(RAF_WIDTH, 780), (RAF_HEIGHT, 18), (RAF_BITS, 14)];
        raf(&[0; 4], &size, &rafc::tests::compressed(14, false, None))
    }

    /// Black, filter and packing are as stated, not told from samples whose margin is empty.
    #[rstest::rstest]
    #[case::words_from_the_top(Some(1), false)]
    #[case::bits_from_the_bottom(Some(0), false)]
    #[case::unstated(None, false)]
    #[case::a_sample_to_a_word(Some(0), true)]
    fn samples_read_as_the_file_states(#[case] packing: Option<u32>, #[case] apart: bool) {
        // Right of eight empty columns, greens alike and red and blue apart.
        let want: Vec<u16> = (0..64)
            .map(|p| match (p % 16, (p / 16 % 2) * 2 + p % 2) {
                (0..8, _) => 0,
                (_, 0) => 3000,
                (_, 3) => 900,
                _ => 2000 + p % 16 * 40,
            })
            .collect();
        let samples: Vec<u8> = if apart {
            want.iter().flat_map(|v| v.to_le_bytes()).collect()
        } else if packing == Some(1) {
            let pairs = want.as_chunks::<2>().0.iter();
            let bytes = pairs.flat_map(|&[a, b]| [a >> 4, (a & 15) << 4 | b >> 8, b & 255]);
            let bytes: Vec<u8> = bytes.map(|b| b as u8).collect();
            let words = bytes.as_chunks::<4>().0.iter();
            words.flat_map(|&[a, b, c, d]| [d, c, b, a]).collect()
        } else {
            let pairs = want.as_chunks::<2>().0.iter();
            let bytes = pairs.flat_map(|&[a, b]| [a & 255, a >> 8 | (b & 15) << 4, b >> 4]);
            bytes.map(|b| b as u8).collect()
        };
        // The crop from row 0 and column 8, 4 rows of 8; the filter BGGR, its last cell first.
        let mut table = vec![0, 0, 0, 3];
        for (tag, value) in [
            (CROP_ORIGIN, [0, 0, 0, 8]),
            (CROP_SIZE, [0, 4, 0, 8]),
            (LAYOUT, [8, 9, 11, 10]),
        ] {
            table.extend(tag.to_be_bytes());
            table.extend([0, 4]);
            table.extend(value);
        }
        let mut entries = vec![(RAF_WIDTH, 16), (RAF_HEIGHT, 4), (RAF_BITS, 12)];
        entries.extend(packing.map(|p| (RAF_PACKING, p)));
        entries.push((RAF_BLACK, 256));
        let raw = decode_within(&raf(&table, &entries, &samples), 1 << 20).unwrap();
        assert_eq!(raw.data, want);
        assert_eq!(raw.crop, (8, 0, 8, 4));
        assert_eq!(raw.black.levels, [256.0; 4]);
        assert_eq!(raw.cfa, Some(Cfa::bayer([2, 1, 1, 0])));
        // Too few to be uncompressed.
        let cut = raf(&table, &entries, &samples[..95]);
        let error = decode_within(&cut, 1 << 20).unwrap_err().to_string();
        assert!(error.contains("is compressed"), "{error}");
    }

    #[gtest]
    fn a_compressed_raf_cut_short_comes_back_partial() {
        let file = compressed_raf();
        let whole = decode_within(&file, 1 << 20).unwrap();
        expect_that!(
            (whole.width, whole.height, whole.partial),
            eq((780, 18, false))
        );
        // Cut inside the second stripe: the first is kept, the image flagged.
        let cut = decode_within(&file[..file.len() - 40], 1 << 20).unwrap();
        expect_that!(cut.partial, eq(true));
        expect_that!(cut.data[..768], eq(&whole.data[..768]));
    }

    #[gtest]
    fn an_older_table_gives_the_balance() {
        let gains = [0, 100, 0, 200, 0, 100, 0, 50];
        expect_that!(
            old_balance(&[(XTRANS, &[1; 8]), (OLD_BALANCE, &gains)]),
            some(eq([0.5, 1.0, 2.0]))
        );
        expect_that!(old_balance(&[(OLD_BALANCE, &gains[..6])]), none());
    }

    #[gtest]
    fn only_raf_magic_is_taken() {
        expect_that!(is_raf(b"FUJIFILMCCD-RAW 0201"), eq(true));
        expect_that!(is_raf(b"FUJIFILM"), eq(false));
    }

    /// The table's X-Trans cells: the compressor's arrangement, stored last cell first.
    fn stored_xtrans() -> Vec<u8> {
        rafc::XTRANS
            .iter()
            .flatten()
            .rev()
            .map(|&c| c as u8)
            .collect()
    }

    #[rstest::rstest]
    #[case::the_compressors_xtrans(Some(stored_xtrans()), None, true)]
    #[case::xtrans_with_red_and_blue_swapped(
        Some(stored_xtrans().iter().map(|&c| [2, 1, 0][c as usize]).collect()),
        None,
        false
    )]
    #[case::bayer_unstated(None, None, true)]
    // Stored last cell first: these read RGGB, BGGR (green as 3), GRBG.
    #[case::rggb(None, Some(vec![2, 1, 1, 0]), true)]
    #[case::bggr(None, Some(vec![0, 3, 1, 2]), true)]
    #[case::grbg(None, Some(vec![1, 2, 0, 1]), false)]
    fn compressed_files_must_have_the_compressors_layout(
        #[case] xtrans: Option<Vec<u8>>,
        #[case] layout: Option<Vec<u8>>,
        #[case] fits: bool,
    ) {
        let mut table: Vec<(u16, &[u8])> = Vec::new();
        if let Some(x) = &xtrans {
            table.push((XTRANS, x));
        }
        if let Some(l) = &layout {
            table.push((LAYOUT, l));
        }
        assert_that!(
            compressed_layout(&table, xtrans.is_some()).is_ok(),
            eq(fits)
        );
    }

    #[gtest]
    fn superccd_sr_rows_alternate_main_and_second_photodiodes() {
        let rows: [[u16; 3]; 4] = [[1, 2, 3], [91, 92, 93], [4, 5, 6], [94, 95, 96]];
        let bytes: Vec<u8> = rows
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let want = (vec![1, 2, 3, 4, 5, 6], vec![91, 92, 93, 94, 95, 96]);
        expect_that!(photodiodes(&bytes, 3, 2), some(eq(&want)));
        expect_that!(photodiodes(&bytes[..bytes.len() - 1], 3, 2), none());
    }

    #[gtest]
    fn superccd_sr_highlights_come_from_the_second_photodiode() {
        // 16 x 4096 sites over black 100 (enough mid-tones in every class to measure): the second photodiode at 1/12 and 1/16
        // in a checkerboard, the main one clipping at 4100 (4000 above black).
        let (w, h, black) = (16usize, 4096usize, 100.0);
        let k = |i: usize| {
            if (i / w + i).is_multiple_of(2) {
                12.0
            } else {
                16.0
            }
        };
        // Multiples of 48, so both second photodiodes read them exactly.
        let light: Vec<f32> = (0..w * h).map(|i| (i * 37 % 400) as f32 * 48.0).collect();
        let main: Vec<u16> = light
            .iter()
            .map(|&l| (l.min(4000.0) + black) as u16)
            .collect();
        let second: Vec<u16> = light
            .iter()
            .enumerate()
            .map(|(i, &l)| (l / k(i) + black).round() as u16)
            .collect();
        let out = merged(&main, &second, w, black, 2);
        for (i, &l) in light.iter().enumerate() {
            let want = l.min(16000.0) + black;
            if l < 2000.0 {
                // Mid-tones are the main photodiode's, untouched.
                assert_that!(out[i], eq(main[i]));
            } else {
                // Highlights follow the light past the main clip, to four times it.
                assert_that!((f32::from(out[i]) - want).abs(), le(k(i)));
            }
        }
    }

    #[gtest]
    fn a_bare_section_is_sized_by_its_table() {
        let samples: Vec<u16> = (0..8 * 6).map(|i| 500 + i * 3).collect();
        let raw = samples.iter().flat_map(|v| v.to_le_bytes());
        let raw: Vec<u8> = raw.collect();
        let of = |[h, w]: [u16; 2], layout: u8, most| {
            let size = [h, w].map(u16::to_be_bytes);
            let table = [
                (RAW_SIZE, size.as_flattened()),
                (SENSOR_SIZE, &[0, 100, 0, 80][..]),
                (LAYOUT, &[0, layout]),
                (BLACK, &[0, 1, 0, 2, 0, 3, 1, 0]),
            ];
            bare(&raw, &[], &table, 1, most)
        };
        let (image, wide) = of([6, 8], 8, 48).unwrap();
        expect_that!((image.width, image.height), eq((8, 6)));
        expect_that!(image.data, eq(&samples));
        expect_that!(image.black, some(eq([1.0, 2.0, 3.0, 256.0])));
        expect_true!(image.cfa.is_some() && wide.is_none());
        let refused = |size, layout, most| of(size, layout, most).err().unwrap();
        // A turned one is refused by the size it would come out at, 40 x 100 put upright.
        let (w, h) = upright_size(40, 100);
        for (layout, name) in [(8, "8x6".to_owned()), (0, format!("{w}x{h}"))] {
            let error = refused([6, 8], layout, 47);
            expect_true!(matches!(error, Error::TooLarge(_)));
            expect_true!(error.to_string().ends_with(&name), "{error}");
        }
        for size in [[0, 8], [6, 0]] {
            for layout in [0, 8] {
                let error = refused(size, layout, 48);
                expect_true!(matches!(error, Error::Damaged(_)), "{error}");
            }
        }
    }

    /// A header's table of `entries`, and one more past those it counts.
    fn table_of(entries: &[(u16, &[u8])]) -> Vec<u8> {
        let mut table = (entries.len() as u32).to_be_bytes().to_vec();
        for (tag, value) in [entries, &[(CROP_SIZE, &[0, 1, 0, 1])]].concat() {
            table.extend(tag.to_be_bytes());
            table.extend((value.len() as u16).to_be_bytes());
            table.extend(value);
        }
        table
    }

    /// A RAF whose raw section is samples and nothing else.
    fn bare_raf(name: &[u8], table: &[u8], samples: impl Iterator<Item = u16>) -> Vec<u8> {
        let mut file = MAGIC.to_vec();
        file.resize(84, 0);
        file[28..][..name.len()].copy_from_slice(name);
        let samples: Vec<u8> = samples.flat_map(u16::to_le_bytes).collect();
        let (len, at) = (table.len() as u32, 108 + table.len() as u32);
        for v in [0, 0, 108, len, at, samples.len() as u32] {
            file.extend(v.to_be_bytes());
        }
        [&file, table, &samples].concat()
    }

    /// An F700's: a turned sensor with two photodiodes a site, the second a sixteenth as sensitive.
    fn f700() -> Vec<u8> {
        let (w, h) = (34, 130);
        let table = table_of(&[
            (RAW_SIZE, &[0, h as u8, 0, w as u8]),
            (SENSOR_SIZE, &[0, 128, 0, 32]),
            (LAYOUT, &[0, 0, 0, 0]),
            (BLACK, &[0, 90, 0, 100, 0, 100, 0, 110]),
            (OLD_BALANCE, &[1, 0, 2, 0, 1, 0, 1, 128]),
        ]);
        let light = |i: usize| (chance(i) % 12000) as f32;
        let samples = (0..2 * h).flat_map(move |y| {
            let of = move |x: usize| match (light(y / 2 * w + x), y % 2) {
                (l, 0) => l.min(4000.0) as u16 + 100,
                (l, _) => (l / 16.0) as u16 + 100,
            };
            (0..w).map(of)
        });
        bare_raf(b"FinePix F700", &table, samples)
    }

    /// A back's whose samples are in eight tiles.
    fn gx680() -> Vec<u8> {
        let table = table_of(&[
            (RAW_SIZE, &[0, 10, 0, 32]),
            (CROP_ORIGIN, &[0, 1, 0, 2]),
            (CROP_SIZE, &[0, 8, 0, 24]),
            (LAYOUT, &[8, 8, 0, 0]),
        ]);
        let samples = (0..320).map(|i| 500 + (chance(i) % 9000) as u16);
        bare_raf(b"DBP for GX680", &table, samples)
    }

    /// A RAF of X-Trans samples, whole, a sample to a word.
    fn xtrans() -> Vec<u8> {
        let cells = stored_xtrans();
        let table = table_of(&[
            (XTRANS, &cells),
            (CROP_ORIGIN, &[0, 1, 0, 2]),
            (CROP_SIZE, &[0, 9, 0, 15]),
        ]);
        let samples: Vec<u8> = (0..18 * 12)
            .flat_map(|i| (1000 + (chance(i) % 9000) as u16).to_le_bytes())
            .collect();
        let entries = [
            (RAF_WIDTH, 18),
            (RAF_HEIGHT, 12),
            (RAF_BITS, 14),
            (RAF_BLACK, 1000),
        ];
        raf(&table, &entries, &samples)
    }

    /// Sensors of every way to store them, with a margin and none, their samples by chance; and the
    /// two photodiodes of a site made one.
    #[test]
    fn turned_sensors_come_out_as_they_did() {
        let mut lines = Vec::new();
        let mut one = |fw: usize, hh: usize, [w, h]: [usize; 2]| {
            let data: Vec<u16> = (0..w * h).map(|i| chance(i) as u16 >> 3).collect();
            let image = upright(&data, w, h, fw, hh, 300.0);
            let told = image.map(|i| {
                let shown = sum(i.data.iter().map(|&v| v.into()));
                (
                    i.width,
                    i.height,
                    i.white,
                    i.crop,
                    shown,
                    i.data[..i.data.len().min(24)].to_vec(),
                )
            });
            let line = format!("sensor {fw}x{hh}in{w}x{h} {told:?}");
            if !lines.contains(&line) {
                lines.push(line);
            }
        };
        for (fw, hh) in [
            (0, 3),
            (3, 0),
            (1, 1),
            (2, 5),
            (5, 2),
            (7, 7),
            (9, 14),
            (14, 9),
        ] {
            let sizes = [[2 * fw, hh], [fw, 2 * hh], [2 * hh, fw]];
            for [w, h] in sizes {
                for (dx, dy) in [(0, 0), (1, 0), (2, 4), (5, 3)] {
                    if fw != hh || (dx, dy) != (0, 0) || [w, h] != sizes[2] {
                        one(fw, hh, [w + dx, h + dy]);
                    }
                }
            }
            for less in sizes.map(|[w, h]| [w.saturating_sub(1), h]) {
                if less != [2 * fw, hh] && less[0] > 0 && less[1] > 0 && fw > 9 {
                    one(fw, hh, less);
                }
            }
        }
        for (i, (w, cols, black, n)) in
            [(8, 2, 64.0, 9000), (9, 3, 0.0, 9000), (16, 2, 512.0, 6000)]
                .into_iter()
                .enumerate()
        {
            let light = |i: usize| (chance(i) % 40000) as f32;
            let main: Vec<u16> = (0..n)
                .map(|i| (light(i).min(12000.0) + black) as u16)
                .collect();
            let second: Vec<u16> = (0..n)
                .map(|i| (light(i) / (12 + chance(i + 7) % 5) as f32 + black) as u16)
                .collect();
            let out = merged(&main, &second, w, black, cols);
            lines.push(format!(
                "merged {i} {} {:?}",
                sum(out.iter().map(|&v| v.into())),
                &out[..64]
            ));
        }
        pinned("superccd", &lines, |_| 0.0);
    }

    #[gtest]
    fn the_second_photodiode_takes_over_by_degrees() {
        // Over black 100 with a clip of 4000: mid-tones 12 times the second's, some of which read
        // nothing there, then sites between half and all of the clip whose second says 4800.
        let mut sites = vec![(1300, 200); 4096];
        sites.extend([(1300, 100); 1024 * 6]);
        sites.extend([(2100, 500); 8]);
        sites.extend([(2600, 500); 8]);
        sites.extend([(3100, 500); 8]);
        sites.extend([(4100, 500); 8]);
        let (main, second): (Vec<u16>, Vec<u16>) = sites.into_iter().unzip();
        let out = merged(&main, &second, 2, 100.0, 2);
        let from = 4096 + 1024 * 6;
        let of = |k: usize| out[from + 8 * k..][..8].to_vec();
        expect_that!(out[..from], each(eq(&1300)));
        expect_that!(of(0), each(eq(&2100)));
        // Halfway from 2500 to 4800.
        expect_that!(of(1), each(eq(&3750)));
        expect_that!(of(2), each(eq(&4900)));
        expect_that!(of(3), each(eq(&4900)));
    }

    #[gtest]
    fn a_second_photodiode_is_told_by_a_quarter_of_the_light() {
        let (w, h) = (16u16, 32u16);
        let wide = |second: u16| {
            let rows =
                (0..2 * h).flat_map(|y| vec![if y % 2 == 0 { 400 } else { second }; w.into()]);
            let raw: Vec<u8> = rows.flat_map(u16::to_le_bytes).collect();
            let size = [h, w].map(u16::to_be_bytes);
            let table = [
                (RAW_SIZE, size.as_flattened()),
                (SENSOR_SIZE, &[0, 32, 0, 16][..]),
                (LAYOUT, &[0, 0]),
            ];
            bare(&raw, &raw, &table, 1, 1 << 20).unwrap().1.is_some()
        };
        expect_that!([99, 100, 133].map(wide), eq([true, false, false]));
    }

    /// A compressed Bayer file is no X-Trans one for having a table.
    #[gtest]
    fn a_tables_other_entries_are_no_xtrans_filter() {
        let size = [(RAF_WIDTH, 780), (RAF_HEIGHT, 18), (RAF_BITS, 14)];
        let stream = rafc::tests::compressed(14, false, None);
        let table = table_of(&[(CROP_SIZE, &[0, 18, 3, 0])]);
        let raw = decode_within(&raf(&table, &size, &stream), 1 << 20).unwrap();
        expect_that!((raw.width, raw.partial), eq((780, false)));
    }
}
