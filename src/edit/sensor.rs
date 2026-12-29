//! From a [`Raw`]'s samples to camera colour, a rectangle at a time and either at full size or
//! made smaller: black and white levels, the camera's own white balance, bad pixels, uneven
//! greens and the demosaic. Nothing is clipped.

use super::hq;
use super::params::{Demosaic, SensorParams};
use crate::Raw;
use crate::develop::{balance, demosaic};
use std::ops::Range;

/// A rectangle of a picture, its corner and size in that picture's pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Block {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub data: Vec<[f32; 3]>,
}

impl Block {
    pub fn new(xs: Range<usize>, ys: Range<usize>) -> Self {
        Self {
            x: xs.start,
            y: ys.start,
            w: xs.len(),
            h: ys.len(),
            data: vec![[0.0; 3]; xs.len() * ys.len()],
        }
    }

    pub fn holds(&self, xs: &Range<usize>, ys: &Range<usize>) -> bool {
        self.x <= xs.start
            && xs.end <= self.x + self.w
            && self.y <= ys.start
            && ys.end <= self.y + self.h
    }

    /// The part of it at `xs` and `ys`, all of which it holds.
    pub fn part(&self, xs: Range<usize>, ys: Range<usize>) -> Self {
        let mut part = Self::default();
        self.copy(xs, ys, &mut part);
        part
    }

    /// [`Block::part`] in the room `part` has.
    pub fn copy(&self, xs: Range<usize>, ys: Range<usize>, part: &mut Self) {
        (part.x, part.y, part.w, part.h) = (xs.start, ys.start, xs.len(), ys.len());
        part.data.clear();
        for y in ys {
            let from = (y - self.y) * self.w + xs.start - self.x;
            part.data
                .extend_from_slice(&self.data[from..from + xs.len()]);
        }
    }

    pub fn bytes(&self) -> usize {
        self.data.len() * size_of::<[f32; 3]>()
    }
}

/// The most and least a sample can be, in units of white: what a file of floats has beyond is
/// taken as this, and what is not a number as black.
const MOST: f32 = 65536.0;

/// Pixels read on every side of what is asked for: a multiple of both patterns' periods, and past
/// what the farthest-reaching demosaic and the mending of its samples look at.
const AROUND: usize = 30;

/// The samples of a [`Raw`] as light.
pub(crate) struct Sensor<'a> {
    raw: &'a Raw,
    params: &'a SensorParams,
    /// What each channel is multiplied by for the camera's own white balance, the least of
    /// them 1: also where each clips.
    pub gains: [f32; 3],
}

impl<'a> Sensor<'a> {
    pub fn new(raw: &'a Raw, params: &'a SensorParams) -> Self {
        let coloured = raw.cfa.is_some() || raw.cpp == 3;
        Self {
            raw,
            params,
            gains: if coloured {
                balance(raw.neutral)
            } else {
                [1.0; 3]
            },
        }
    }

    /// How many pixels each way to make one of may be asked for: a filter's pattern at a time.
    pub fn bin_step(raw: &Raw) -> usize {
        match raw.cfa {
            None => 1,
            Some(cfa) if cfa.size() == (2, 2) => 2,
            // Each 3 x 3 pixels of an X-Trans filter have every colour.
            Some(cfa) if cfa.size() == (6, 6) => 3,
            Some(cfa) => cfa.size().0 * cfa.size().1,
        }
    }

    /// The size of the active area, `bin` pixels each way made one; the odd ones left at the end
    /// make none.
    pub fn size(raw: &Raw, bin: usize) -> (usize, usize) {
        let (_, _, w, h) = raw.active_area;
        ((w as usize / bin).max(1), (h as usize / bin).max(1))
    }

    /// Sample `s` of the pixels `xs` of row `y` of the active area, balanced: 1 is where the
    /// first channel clips.
    fn row(&self, y: usize, xs: Range<usize>, s: usize, out: &mut [f32]) {
        let raw = self.raw;
        let (ax, ay, ..) = raw.active_area;
        let cpp = raw.cpp;
        raw.black.row(y, xs.start, s, cpp, out);
        let at = ((ay as usize + y) * raw.width + ax as usize + xs.start) * cpp + s;
        let white = raw.white[s];
        let period = raw.cfa.map_or(1, |cfa| cfa.size().0);
        let gains: Vec<f32> = (0..period)
            .map(|x| self.gains[raw.cfa.map_or(s, |cfa| cfa.at(y, xs.start + x).into())])
            .collect();
        let level = |v: f32, black: f32, gain: f32| {
            let v = (v - black) / (white - black).max(1.0) * gain;
            // Not a number is black, not the darkest.
            if v.is_nan() {
                0.0
            } else {
                v.clamp(-MOST, MOST)
            }
        };
        let outs = out.iter_mut().zip(gains.iter().cycle());
        match &raw.floats {
            Some(floats) => {
                for ((o, gain), v) in outs.zip(floats[at..].iter().step_by(cpp)) {
                    *o = level(*v, *o, *gain);
                }
            }
            None => {
                for ((o, gain), v) in outs.zip(raw.data[at..].iter().step_by(cpp)) {
                    *o = level(f32::from(*v), *o, *gain);
                }
            }
        }
    }

    /// The mosaic at `xs` and `ys`, bad pixels mended and greens evened when asked for. Those
    /// near an edge of it that is not the picture's miss neighbours: ask for a few more.
    fn plane(&self, xs: &Range<usize>, ys: &Range<usize>) -> Vec<f32> {
        let (w, h) = (xs.len(), ys.len());
        let mut plane = vec![0.0; w * h];
        for (y, row) in ys.clone().zip(plane.chunks_exact_mut(w)) {
            self.row(y, xs.clone(), 0, row);
        }
        if self.params.hot_pixels {
            self.mend(&mut plane, xs, ys);
        }
        if self.params.green_balance {
            self.even(&mut plane, xs, ys);
        }
        plane
    }

    /// Replaces samples that stand alone: half as bright again as every neighbour of their
    /// colour and twice as bright as what is right beside them, or as dark the other way.
    /// A star, which light spreads from, is neither.
    fn mend(&self, plane: &mut [f32], xs: &Range<usize>, ys: &Range<usize>) {
        let (w, h) = (xs.len(), ys.len());
        let at = |y: usize, x: usize| {
            self.raw
                .cfa
                .map_or(0, |cfa| cfa.at(ys.start + y, xs.start + x))
        };
        let reach = match self.raw.cfa {
            None => 1isize,
            Some(cfa) if cfa.size() == (2, 2) => 2,
            Some(_) => 3,
        };
        let mut mended = Vec::new();
        let mut near = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = plane[y * w + x];
                let own = at(y, x);
                near.clear();
                let mut beside = (f32::INFINITY, f32::NEG_INFINITY);
                // Most are ruled out by one neighbour.
                let mut stands = (true, true);
                'around: for dy in -reach..=reach {
                    for dx in -reach..=reach {
                        let (Some(yy), Some(xx)) =
                            (y.checked_add_signed(dy), x.checked_add_signed(dx))
                        else {
                            continue;
                        };
                        if (dy, dx) == (0, 0) || yy >= h || xx >= w {
                            continue;
                        }
                        let n = plane[yy * w + xx];
                        if dy.abs() + dx.abs() == 1 {
                            beside = (beside.0.min(n), beside.1.max(n));
                        }
                        if at(yy, xx) == own {
                            near.push(n);
                            stands.0 &= v > 1.5 * n + 0.01;
                            stands.1 &= v < 0.5 * n - 0.01;
                            if !stands.0 && !stands.1 {
                                break 'around;
                            }
                        }
                    }
                }
                let hot = stands.0 && v > 2.0 * beside.1;
                let dead = stands.1 && v < 0.5 * beside.0;
                if (hot || dead) && near.len() >= 3 {
                    near.sort_by(f32::total_cmp);
                    mended.push((y * w + x, near[near.len() / 2]));
                }
            }
        }
        for (i, v) in mended {
            plane[i] = v;
        }
    }

    /// Brings the greens of a Bayer filter's two rows together, each by up to a tenth: to the
    /// mean of what both are around it.
    fn even(&self, plane: &mut [f32], xs: &Range<usize>, ys: &Range<usize>) {
        const REACH: usize = 4;
        let Some(cfa) = self.raw.cfa.and_then(|cfa| cfa.as_bayer()) else {
            return;
        };
        let (w, h) = (xs.len(), ys.len());
        let green = |y: usize, x: usize| cfa[(ys.start + y) % 2 * 2 + (xs.start + x) % 2] == 1;
        // Sums down the columns, added to and taken from as the rows go by.
        let mut out = plane.to_vec();
        for y in 0..h {
            let rows = y.saturating_sub(REACH)..(y + REACH + 1).min(h);
            let mut columns = vec![[[0.0f32; 2]; 2]; w];
            for yy in rows {
                for (x, c) in columns.iter_mut().enumerate() {
                    if green(yy, x) {
                        let side = &mut c[(yy + y) % 2];
                        side[0] += plane[yy * w + x];
                        side[1] += 1.0;
                    }
                }
            }
            for x in (0..w).filter(|&x| green(y, x)) {
                let around = &columns[x.saturating_sub(REACH)..(x + REACH + 1).min(w)];
                let mean = |side: usize| {
                    let sum = around
                        .iter()
                        .fold([0.0; 2], |s, c| [s[0] + c[side][0], s[1] + c[side][1]]);
                    sum[0] / sum[1].max(1.0)
                };
                let (own, other) = (mean(0), mean(1));
                if own > 1e-4 && other > 1e-4 {
                    let by = ((own + other) / 2.0 / own).clamp(0.9, 1.1);
                    out[y * w + x] *= by;
                }
            }
        }
        plane.copy_from_slice(&out);
    }

    /// Camera colour at `xs` and `ys` of the active area `bin` pixels each way made one: the same
    /// whatever else is asked for with it.
    pub fn rgb(&self, bin: usize, xs: Range<usize>, ys: Range<usize>) -> Block {
        Block {
            data: self.tile(bin, xs.clone(), ys.clone()),
            x: xs.start,
            y: ys.start,
            w: xs.len(),
            h: ys.len(),
        }
    }

    fn tile(&self, bin: usize, xs: Range<usize>, ys: Range<usize>) -> Vec<[f32; 3]> {
        let raw = self.raw;
        let (_, _, aw, ah) = raw.active_area;
        let (aw, ah) = (aw as usize, ah as usize);
        if bin > 1 {
            return self.binned(bin, xs, ys);
        }
        let (w, h) = (xs.len(), ys.len());
        if raw.cpp == 3 || raw.cfa.is_none() {
            let mut out = vec![[0.0; 3]; w * h];
            let mut line = vec![0.0; w];
            for (y, row) in ys.zip(out.chunks_exact_mut(w)) {
                for s in 0..raw.cpp {
                    self.row(y, xs.clone(), s, &mut line);
                    for (o, v) in row.iter_mut().zip(&line) {
                        o[s] = *v;
                        if raw.cpp == 1 {
                            *o = [*v; 3];
                        }
                    }
                }
            }
            return out;
        }
        // More on every side, to the start of a pattern and inside the area.
        let wider = |r: &Range<usize>, most: usize| {
            r.start.saturating_sub(AROUND) / 6 * 6..(r.end + AROUND).min(most)
        };
        let (wide, high) = (wider(&xs, aw), wider(&ys, ah));
        let plane = self.plane(&wide, &high);
        let (pw, ph) = (wide.len(), high.len());
        let (left, top) = (xs.start - wide.start, ys.start - high.start);
        let Some(cfa) = raw.cfa else {
            return Vec::new();
        };
        let passes = match self.params.demosaic {
            Demosaic::Fast => 0,
            Demosaic::Detail => 1,
            Demosaic::DetailThreePass => 3,
        };
        if passes > 0 {
            let whole = match cfa.as_bayer() {
                Some(bayer) => hq::lmmse(&plane, pw, ph, bayer),
                None => hq::homogeneous(&plane, pw, ph, &cfa, passes),
            };
            let rows = whole.chunks_exact(pw).skip(top).take(h);
            return rows.flat_map(|row| &row[left..left + w]).copied().collect();
        }
        let mut out = vec![[0.0; 3]; w * h];
        let mut line = vec![0.0; pw * 3];
        let mut take = |row: &mut dyn FnMut(usize, &mut [f32])| {
            for (y, out) in out.chunks_exact_mut(w).enumerate() {
                row(top + y, &mut line);
                for (x, o) in out.iter_mut().enumerate() {
                    *o = [0, 1, 2].map(|c| line[c * pw + left + x]);
                }
            }
        };
        match cfa.as_bayer() {
            Some(bayer) => {
                let fill = |y: usize, xs: Range<usize>, out: &mut [f32]| {
                    out.copy_from_slice(&plane[y * pw..][xs]);
                };
                let d = demosaic::Directional::new(pw, ph, bayer, fill).unclipped();
                let mut lines = d.lines();
                take(&mut |y, line| d.row(y, 0..pw, &mut lines, line));
            }
            None => {
                let fill = |y: usize, out: &mut [f32]| out.copy_from_slice(&plane[y * pw..][..pw]);
                let d = demosaic::Difference::new(pw, ph, cfa, fill).unclipped();
                let mut lines = d.lines();
                take(&mut |y, line| d.row(y, &mut lines, line));
            }
        }
        out
    }

    /// Each pixel the mean of the samples of each colour in `bin` x `bin` pixels.
    fn binned(&self, bin: usize, xs: Range<usize>, ys: Range<usize>) -> Vec<[f32; 3]> {
        let raw = self.raw;
        let (_, _, aw, ah) = raw.active_area;
        let (w, h) = (xs.len(), ys.len());
        let columns = xs.start * bin..(xs.end * bin).min(aw as usize);
        let rows = ys.start * bin..(ys.end * bin).min(ah as usize);
        let mut sums = vec![[[0.0f32; 2]; 3]; w * h];
        let mut add = |y: usize, x: usize, c: usize, v: f32| {
            let sum = &mut sums[y / bin * w + x / bin][c];
            sum[0] += v;
            sum[1] += 1.0;
        };
        if raw.cpp == 1 {
            let wide = |r: &Range<usize>, most: usize| {
                r.start.saturating_sub(AROUND)..(r.end + AROUND).min(most)
            };
            let (across, down) = (wide(&columns, aw as usize), wide(&rows, ah as usize));
            let mended = self.params.hot_pixels;
            let whole = mended.then(|| self.plane(&across, &down));
            let (left, top) = (columns.start - across.start, rows.start - down.start);
            let mut line = vec![0.0; columns.len()];
            for (y, row) in rows.clone().enumerate() {
                match &whole {
                    Some(whole) => {
                        let from = (top + y) * across.len() + left;
                        line.copy_from_slice(&whole[from..from + columns.len()]);
                    }
                    None => self.row(row, columns.clone(), 0, &mut line),
                }
                let colours = raw.cfa.map(|cfa| {
                    let across = cfa.size().0;
                    (0..across)
                        .map(|x| usize::from(cfa.at(row, columns.start + x)))
                        .collect::<Vec<_>>()
                });
                for (x, v) in line.iter().enumerate() {
                    let c = colours.as_ref().map_or(0, |c| c[x % c.len()]);
                    add(y, x, c, *v);
                }
            }
        } else {
            let mut line = vec![0.0; columns.len()];
            for (y, row) in rows.enumerate() {
                for s in 0..3 {
                    self.row(row, columns.clone(), s, &mut line);
                    line.iter().enumerate().for_each(|(x, v)| add(y, x, s, *v));
                }
            }
        }
        let grey = raw.cpp == 1 && raw.cfa.is_none();
        // A pattern cut by the area's edge may lack a colour: its green then, a grey.
        let mean = |s: &[[f32; 2]; 3]| {
            let mean = s.map(|[sum, n]| sum / n.max(1.0));
            match grey {
                true => [mean[0]; 3],
                false => std::array::from_fn(|c| if s[c][1] > 0.0 { mean[c] } else { mean[1] }),
            }
        };
        sums.iter().map(mean).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{RGGB, scene, sensor};
    use super::*;
    use crate::Cfa;
    use googletest::prelude::*;

    /// A sample is mended for being past what its neighbours allow, not for being at it.
    #[gtest]
    fn a_sample_that_just_stands_out_is_left() {
        let raw = sensor(None, 5, 5, scene);
        let params = SensorParams::default();
        let own = Sensor::new(&raw, &params);
        let mended = |v: f32, around: f32, beside: f32| {
            let mut plane = vec![around; 25];
            for i in [7, 11, 13, 17] {
                plane[i] = beside;
            }
            plane[12] = v;
            own.mend(&mut plane, &(0..5), &(0..5));
            plane[12] != v
        };
        // Beside a grey sample are ones of its own colour, half as bright or twice.
        let at = 1.5 * 0.5 + 0.01;
        expect_that!(
            (mended(at, 0.5, 0.1), mended(1.0, 0.5, 0.1)),
            eq((false, true))
        );
        let at = 0.5 * 0.5 - 0.01;
        expect_that!(
            (mended(at, 0.5, 0.9), mended(0.1, 0.5, 0.9)),
            eq((false, true))
        );
    }

    /// Rows of next to no light are not brought to others'.
    #[gtest]
    fn greens_of_no_light_are_left() {
        let raw = sensor(Some(Cfa::bayer(RGGB)), 2, 2, scene);
        let params = SensorParams::default();
        let own = Sensor::new(&raw, &params);
        let evened = |one: f32, two: f32| {
            let mut plane = vec![0.5, one, two, 0.5];
            own.even(&mut plane, &(0..2), &(0..2));
            [plane[1], plane[2]]
        };
        expect_that!(evened(0.2, 0.21), each(near(0.205, 1e-6)));
        for pair in [[1e-4, 2e-4], [2e-4, 1e-4], [0.5, 0.0], [0.0, 0.5]] {
            expect_that!(evened(pair[0], pair[1]), eq(pair));
        }
    }

    /// Wherever it starts, a part is that of the whole.
    #[gtest]
    fn a_part_may_start_anywhere() {
        let params = SensorParams::default();
        for cfa in [Cfa::bayer(RGGB), super::super::tests::x_trans()] {
            let raw = sensor(Some(cfa), 80, 4, scene);
            let own = Sensor::new(&raw, &params);
            let whole = own.rgb(1, 0..80, 0..4);
            for x in 0..79 {
                let part = own.rgb(1, x..x + 1, 1..3);
                expect_that!(part.data, eq(&whole.part(x..x + 1, 1..3).data), "{x}");
            }
        }
    }

    /// One column of a Bayer filter has no blue.
    #[gtest]
    fn a_colour_that_is_not_there_is_as_green_is() {
        let raw = sensor(Some(Cfa::bayer(RGGB)), 1, 8, scene);
        let params = SensorParams::default();
        let made = Sensor::new(&raw, &params).rgb(2, 0..1, 0..4);
        for [red, green, blue] in made.data {
            expect_that!(blue, eq(green));
            expect_that!(red, not(eq(green)));
        }
    }
}
