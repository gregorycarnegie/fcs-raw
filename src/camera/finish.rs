//! From a format's samples to a finished [`Raw`]: its filter, black, white, and the colour
//! fitted to the embedded preview.

use super::{Image, White};
use crate::develop::{DEFAULT_TONE_CURVE, demosaic::Cfa, fit};
use crate::geometry::Rect;
use crate::raw::{Black, ColorSource, Raw};
use crate::{Shot, Source};
use rayon::prelude::*;

/// A 2x2 filter given at the sensor's corner, as seen from `(x, y)`.
pub(crate) fn shifted(cfa: [u8; 4], x: u32, y: u32) -> [u8; 4] {
    let (dx, dy) = ((x & 1) as usize, (y & 1) as usize);
    [0, 1, 2, 3].map(|p| cfa[(((p >> 1) + dy) & 1) * 2 + (((p & 1) + dx) & 1)])
}

/// Black per filter position from the masked columns left of `area` (or the rows above
/// it). Which of them are masked is read from the samples, not the maker note's borders,
/// which some cameras set past the first exposed columns: the run of columns from the edge
/// that stay at the darkest level, less one at each end where the sensor bleeds. Where the edge
/// itself is bright (the EOS-1D Mark III, the Digital Rebel), the first such run past it. Lines
/// of zeros were never written.
pub(crate) fn masked_black(data: &[u16], width: usize, (ax, ay, aw, ah): Rect) -> Option<[f32; 4]> {
    let (ax, ay, aw, ah) = (ax as usize, ay as usize, aw as usize, ah as usize);
    let mean = |pixels: &mut dyn Iterator<Item = usize>| {
        let (sum, n) = pixels.fold((0u64, 0u64), |(s, n), i| (s + u64::from(data[i]), n + 1));
        sum as f64 / n.max(1) as f64
    };
    let col_means: Vec<f64> = (0..ax)
        .map(|x| mean(&mut (ay..ay + ah).step_by(4).map(|y| y * width + x)))
        .collect();
    let row_means: Vec<f64> = (0..ay)
        .map(|y| mean(&mut (ax..ax + aw).step_by(4).map(|x| y * width + x)))
        .collect();
    let dark_run = |means: &[f64], past_edge: bool| {
        let written = means.iter().copied().filter(|&m| m > 0.0);
        let lo = written.fold(f64::INFINITY, f64::min);
        let dark = |m: f64| m > 0.0 && m <= lo + (lo * 0.02).max(16.0);
        let mut at = 0;
        means.chunk_by(|&a, &b| dark(a) == dark(b)).find_map(|run| {
            let start = at;
            at += run.len();
            (dark(run[0]) && run.len() >= 6 && (start == 0 || past_edge)).then(|| start + 1..at - 1)
        })
    };
    let (cols, rows) = [false, true].into_iter().find_map(|past_edge| {
        dark_run(&col_means, past_edge)
            .map(|cols| (cols, ay..ay + ah))
            .or_else(|| Some((ax..ax + aw, dark_run(&row_means, past_edge)?)))
    })?;
    let mut sum = [0u64; 4];
    let mut n = [0u64; 4];
    for y in rows {
        for x in cols.clone() {
            // Positions counted from the area's corner, as Black holds them.
            let p = ((y + ay) & 1) * 2 + ((x + ax) & 1);
            sum[p] += u64::from(data[y * width + x]);
            n[p] += 1;
        }
    }
    (n.iter().all(|&c| c > 0)).then(|| [0, 1, 2, 3].map(|p| sum[p] as f32 / n[p] as f32))
}

/// The image's filter, from its metadata or else from its samples: the greens are the
/// diagonal whose neighbours correlate best (red and blue can match in level, as GITUP's
/// do, but not move together as closely). Which of the other two is red no longer matters
/// once the colour is fitted to the preview; without one it is a guess.
pub(crate) fn filter_of(image: &Image) -> [u8; 4] {
    let (ax, ay, aw, ah) = image.area;
    let (ax, ay, aw, ah) = (ax as usize, ay as usize, aw as usize, ah as usize);
    // Sums of a, b, a², b² and ab for each diagonal pair.
    let add = |s: &mut [u64; 5], a: u16, b: u16| {
        let (a, b) = (u64::from(a), u64::from(b));
        for (acc, v) in s.iter_mut().zip([a, b, a * a, b * b, a * b]) {
            *acc += v;
        }
    };
    let step = 2 * (ah / 128).max(1);
    let rows = ah.saturating_sub(1).div_ceil(step);
    let n = (rows * aw.saturating_sub(1).div_ceil(2)) as f64;
    let [main, anti] = (0..rows)
        .into_par_iter()
        .map(|k| {
            let row = |dy: usize| &image.data[(ay + k * step + dy) * image.width + ax..][..aw];
            let mut sums = [[0u64; 5]; 2];
            let quads = row(0)
                .as_chunks::<2>()
                .0
                .iter()
                .zip(row(1).as_chunks::<2>().0);
            for (&[a, b], &[c, d]) in quads {
                add(&mut sums[0], a, d);
                add(&mut sums[1], b, c);
            }
            sums
        })
        .reduce(
            || [[0; 5]; 2],
            |a, b| std::array::from_fn(|k| std::array::from_fn(|i| a[k][i] + b[k][i])),
        )
        .map(|sums| sums.map(|v| v as f64));
    let corr = |[a, b, aa, bb, ab]: [f64; 5]| {
        let cov = ab - a * b / n;
        cov / ((aa - a * a / n) * (bb - b * b / n))
            .sqrt()
            .max(f64::MIN_POSITIVE)
    };
    // Greens share a level where red and blue rarely do: a clear split of the diagonals'
    // levels decides first (Kodak's companded DCS 460, whose correlations tie).
    let close = |s: [f64; 5]| (s[0] - s[1]).abs() <= 0.03 * s[0].max(s[1]);
    let apart = |s: [f64; 5]| s[0].max(s[1]) > 1.25 * s[0].min(s[1]);
    let main_green = if close(main) && apart(anti) {
        true
    } else if close(anti) && apart(main) {
        false
    } else {
        corr(main) >= corr(anti)
    };
    let guess = if main_green {
        [1, 0, 2, 1]
    } else {
        [0, 1, 1, 2]
    };
    // A hint whose greens agree with the samples also says which of the others is red.
    match image.hint {
        Some(h) if (h[0] == 1) == (guess[0] == 1) => h,
        _ => guess,
    }
}

/// The white level of a mosaic whose file states none, from its rows, their brightest sample and
/// how many bits it has. Where highlights clipped it is that sample, as sensors fill well before
/// their bits do (an EOS 7D Mark II at 13583 of 16383). Where none did, that is no more than the
/// brightest thing in the photo, and as white would clip the colours that white balance lifts
/// past it: a dim sky turned teal.
fn unstated_white<'a>(rows: impl ParallelIterator<Item = &'a [u16]>, top: u16, bits: u32) -> f32 {
    let top = usize::from(top);
    // Some makers' samples go a little past the top of their bits: Panasonic's by 2, Sony's by 245.
    let holds = |bits: &u32| top <= (1 << bits) + (1 << bits) / 64;
    let known = Some(bits).filter(|b| (9..16).contains(b));
    let bits = known.into_iter().chain([12, 14]).find(holds).unwrap_or(16);
    let most = (1usize << bits) - 1;
    if top >= most * 9 / 10 {
        return top as f32;
    }
    // How many samples each of the brightest levels has.
    let from = top * 9 / 10;
    let none = || vec![0usize; top - from + 1];
    let tally = |mut counts: Vec<usize>, row: &[u16]| {
        for at in row.iter().filter_map(|&v| usize::from(v).checked_sub(from)) {
            counts[at] += 1;
        }
        counts
    };
    let add = |a: Vec<usize>, b: Vec<usize>| a.iter().zip(b).map(|(a, b)| a + b).collect();
    let counts = rows.fold(none, tally).reduce(none, add);
    // Clipped samples share a level at the very top: most of the bright ones, or many more than
    // the levels about it have.
    let near = &counts[top * 99 / 100 - from..];
    let most_at_one = near.iter().max().unwrap_or(&0);
    let levels = counts.iter().filter(|&&n| n > 0).count();
    let bright = counts.iter().sum::<usize>();
    let spike = most_at_one * 2 >= bright || most_at_one * levels >= bright * 4;
    match spike && near.iter().sum::<usize>() >= 30 {
        true => top as f32,
        false => most as f32,
    }
}

/// The filters to try besides `guess`: red and blue the other way round, and the greens on the
/// other diagonal. Not those for a `stated` filter, whose greens the samples agree with: they
/// would have the samples averaged again, a tenth of the time an RW2 takes.
pub(super) fn other_readings(guess: [u8; 4], stated: bool) -> Vec<[u8; 4]> {
    let bayers = [[0, 1, 1, 2], [2, 1, 1, 0], [1, 0, 2, 1], [1, 2, 0, 1]];
    let swapped = guess.map(|c| 2 - c);
    let other = |b: &[u8; 4]| *b != guess && (!stated || *b == swapped);
    bayers.into_iter().filter(other).collect()
}

/// The finished [`Raw`]: levels, filter and colour, of a make without a matrix of its own in
/// `fit`.
pub(crate) fn finish(image: Image, previews: &[&[u8]], orientation: u32) -> Raw {
    let previews = fit::Previews::new(previews, &[], "");
    finish_fitted(image, &previews, orientation)
}

/// As [`finish`], to previews gathered (and perhaps decoded) already.
pub(crate) fn finish_fitted(image: Image, previews: &fit::Previews, orientation: u32) -> Raw {
    // Three samples a pixel are full colour (Canon's sRAW), with no filter to find.
    let cpp = if image.data.len() == image.width * image.height * 3 {
        3
    } else {
        1
    };
    let (guess, stated) = match image.cfa {
        _ if cpp == 3 => (None, true),
        Some(_) => (None, true),
        None => {
            let guess = filter_of(&image);
            (Some(guess), image.hint == Some(guess))
        }
    };
    // A file may state its sensor's filter all the same (Nikon's small raw).
    let cfa = image.cfa.or(guess.map(Cfa::bayer)).filter(|_| cpp == 1);
    let (ax, ay, aw, ah) = image.area;
    // With the photo's own brightest sample, where white is above it for want of a stated one.
    let (white, top) = match image.white {
        White::Stated(white) => (white, white),
        White::Bits(bits) => {
            let row = |y: u32| {
                let at = (y as usize * image.width + ax as usize) * cpp;
                &image.data[at..][..aw as usize * cpp]
            };
            let tops = (ay..ay + ah).into_par_iter();
            let tops = tops.map(|y| row(y).iter().fold(0, |top, &v| v.max(top)));
            let top = tops.max().unwrap_or(0);
            // shortcut: clipped or not, for a small raw. Colour made from its luma and chroma has
            // no level that clipped samples share; read the maker's own white for these.
            let white = match cpp {
                1 => unstated_white((ay..ay + ah).into_par_iter().map(row), top, bits),
                _ => f32::from(top),
            };
            (white, f32::from(top))
        }
    };
    let black = image.black.unwrap_or([0.0; 4]);
    let mut raw = Raw {
        lens: None,
        width: image.width,
        height: image.height,
        cpp,
        data: image.data,
        cfa,
        active_area: image.area,
        crop: image.crop,
        black: Black {
            repeat: if cpp == 3 { (1, 1) } else { (2, 2) },
            levels: if cpp == 3 {
                black[..3].to_vec()
            } else {
                black.to_vec()
            },
            ..Black::default()
        },
        white: [white.max(black.iter().copied().fold(0.0, f32::max) + 1.0); 3],
        neutral: [1.0; 3],
        xyz_to_cam: None,
        hue_sat_map: None,
        look_table: None,
        tone_curve: Some(DEFAULT_TONE_CURVE.to_vec()),
        exposure: 0.0,
        floats: None,
        recover_highlights: false,
        warp: None,
        late: Default::default(),
        profile: None,
        color_source: Default::default(),
        corrected: Default::default(),
        noise: None,
        orientation: if (1..=8).contains(&orientation) {
            orientation as u16
        } else {
            1
        },
        partial: false,
        source: if cpp == 3 {
            Source::LinearRaw
        } else {
            Source::Mosaic
        },
        shot: Shot::default(),
    };
    // A filter read from the samples is a guess: keep whichever reading fits the preview best.
    // A hint the greens agree with gives way only to a fit at least twice as good: Kodak's Z990
    // says RGGB of a BGGR sensor (fits 4x apart), while a monochrome preview (the P712's) fits
    // either within a percent.
    let margin = if stated { 2.0 } else { 1.0 };
    let others = guess.map_or(vec![], |guess| other_readings(guess, stated));
    let mut taken = Vec::new();
    // Every reading is tried on one preview before the next, which may be slow to decode.
    let fitted = (0..previews.len()).find_map(|k| {
        let mut fitted = previews.fit(&raw, k, &mut taken);
        for &other in &others {
            let keep = raw.cfa.replace(Cfa::bayer(other));
            match previews.fit(&raw, k, &mut taken) {
                Some(found) if fitted.is_none_or(|(_, residual)| found.1 * margin < residual) => {
                    fitted = Some(found)
                }
                _ => raw.cfa = keep,
            }
        }
        fitted
    });
    let fitted = fitted.map(|(f, _)| (f, ColorSource::Preview));
    let seen = fitted.is_some();
    if let Some((f, source)) = fitted.or_else(|| {
        let unseen = fit::unseen(&raw, previews.prior, previews.as_shot)?;
        Some((unseen, ColorSource::Maker))
    }) {
        raw.color_source = source;
        raw.xyz_to_cam = Some(f.xyz_to_cam);
        raw.neutral = f.neutral;
        raw.exposure = f.exposure;
    }
    if !seen {
        // No preview says how bright the photo is: its brightest sample is as bright as white.
        let black = raw.black.levels.iter().sum::<f32>() / raw.black.levels.len() as f32;
        raw.exposure += ((raw.white[0] - black) / (top - black).max(1.0))
            .log2()
            .max(0.0);
    }
    raw
}
