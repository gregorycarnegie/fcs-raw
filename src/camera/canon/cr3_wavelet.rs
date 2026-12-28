//! CR3's 5/3 synthesis (section 8 of the format description): one level of rows then columns,
//! in parallel. tools/verus checks its lines: every read and every write lies in its slice
//! whatever geometry it is handed, and a line whose bands are too short for it is left as it
//! was. Arithmetic wraps, as release
//! builds do; valid files never come near the `i32` limits.
// Verus takes neither range patterns nor `?`; it reads plain comparisons and matches.
#![allow(
    clippy::manual_range_contains,
    clippy::question_mark,
    clippy::too_many_arguments
)]

#[cfg(not(verus_only))]
use rayon::prelude::*;
use vstd::prelude::*;

verus! {

/// Even-sample step `l - ((a + b + 2) >> 2)`.
fn update(l: i32, a: i32, b: i32) -> i32 {
    l.wrapping_sub(a.wrapping_add(b).wrapping_add(2) >> 2u32)
}

/// Odd-sample step `h + ((a + b) >> 1)`.
fn predict(h: i32, a: i32, b: i32) -> i32 {
    h.wrapping_add(a.wrapping_add(b) >> 1u32)
}

/// The line's own high-pass value `j` (its `n` values from `start`), the last past the end,
/// 0 with none.
fn high_at(high: &[i32], start: usize, n: usize, j: usize) -> i32
    requires
        start + n <= high.len(),
{
    if j < n {
        high[start + j]
    } else if n > 0 {
        high[start + n - 1]
    } else {
        0
    }
}

/// The high-pass value before `i`: before the first, the first stored (the left
/// neighbour's when `start` skips it).
fn high_before(high: &[i32], first: usize, stored: usize, start: usize, n: usize, i: usize) -> i32
    requires
        start + n <= high.len(),
        first + stored <= high.len(),
{
    if i == 0 {
        if stored > 0 {
            high[first]
        } else {
            0
        }
    } else {
        high_at(high, start, n, i - 1)
    }
}

/// Even output `i`, of high-pass values whose first `skip` are the left neighbour's.
fn even(low: &[i32], high: &[i32], skip: usize, i: usize) -> i32
    requires
        i < low.len(),
        skip <= high.len(),
{
    let n = high.len() - skip;
    update(
        low[i],
        high_before(high, 0, high.len(), skip, n, i),
        high_at(high, skip, n, i),
    )
}

/// One line: the whole of `out` from its low-pass and high-pass values, the first of these
/// the left neighbour's when `left`. Mirrored at an edge with no neighbour, continued from
/// the neighbour's coefficients where they are stored. Nothing is written when the low-pass
/// values are fewer than the even outputs or a left neighbour's value is missing.
pub fn line(low: &[i32], high: &[i32], left: bool, out: &mut [i32])
    ensures
        final(out).len() == old(out).len(),
{
    let (m, lw, hw) = (out.len(), low.len(), high.len());
    let skip: usize = if left {
        1
    } else {
        0
    };
    if m == 0 || lw < m - m / 2 || hw < skip {
        return;
    }
    let n = hw - skip;
    let mut here = even(low, high, skip, 0);
    let mut i: usize = 0;
    while i < m / 2
        invariant
            out.len() == m,
            m == old(out).len(),
            lw == low.len(),
            lw >= m - m / 2,
            n == high.len() - skip,
            skip <= high.len(),
            i <= m / 2,
        decreases m / 2 - i,
    {
        let ghost start = i;
        // Between the first and the last, a loop without the edges' tests.
        while i < m / 2 && i + 1 < lw && i + 1 < n
            invariant
                out.len() == m,
                m == old(out).len(),
                lw == low.len(),
                n == high.len() - skip,
                skip <= high.len(),
                start <= i <= m / 2,
            decreases m / 2 - i,
        {
            let h = high[skip + i];
            let next = update(low[i + 1], h, high[skip + i + 1]);
            out[2 * i] = here;
            out[2 * i + 1] = predict(h, here, next);
            here = next;
            i += 1;
        }
        if i < m / 2 {
            let next = if 2 * i + 2 < m {
                even(low, high, skip, i + 1)
            } else {
                here
            };
            out[2 * i] = here;
            out[2 * i + 1] = predict(high_at(high, skip, n, i), here, next);
            here = next;
            i += 1;
        }
    }
    if m % 2 == 1 {
        out[m - 1] = here;
    }
}

/// The high rows above and below low row `i`, of `top` low rows and `bottom` high ones,
/// mirrored at the ends.
#[allow(unused_variables)] // `top` is for the proof.
pub fn beside(i: usize, top: usize, bottom: usize) -> (r: (usize, usize))
    requires
        i < top,
        top <= bottom + 1,
        bottom > 0,
    ensures
        r.0 < bottom,
        r.1 < bottom,
{
    let below = if i < bottom {
        i
    } else {
        bottom - 1
    };
    (if i > 0 {
        i - 1
    } else {
        below
    }, below)
}

/// An even output row from its low row and the high rows beside it; nothing unless all are
/// as long.
pub fn even_row(low: &[i32], above: &[i32], below: &[i32], out: &mut [i32])
    ensures
        final(out).len() == old(out).len(),
{
    let w = out.len();
    if low.len() != w || above.len() != w || below.len() != w {
        return;
    }
    let mut x: usize = 0;
    while x < w
        invariant
            out.len() == w,
            w == old(out).len(),
            low.len() == w,
            above.len() == w,
            below.len() == w,
        decreases w - x,
    {
        out[x] = update(low[x], above[x], below[x]);
        x += 1;
    }
}

/// An odd output row from its high row and the even rows beside it; nothing unless all are as
/// long.
pub fn odd_row(high: &[i32], above: &[i32], below: &[i32], out: &mut [i32])
    ensures
        final(out).len() == old(out).len(),
{
    let w = out.len();
    if high.len() != w || above.len() != w || below.len() != w {
        return;
    }
    let mut x: usize = 0;
    while x < w
        invariant
            out.len() == w,
            w == old(out).len(),
            high.len() == w,
            above.len() == w,
            below.len() == w,
        decreases w - x,
    {
        out[x] = predict(high[x], above[x], below[x]);
        x += 1;
    }
}

} // verus!

/// Low rows of a [`Level`] done together.
#[cfg(not(verus_only))]
pub const RUN: usize = 8;

/// Work space that jobs hand on to one another: made anew for each, a job's time goes in waiting
/// for the allocator that every core asks at once.
#[cfg(not(verus_only))]
#[derive(Default)]
pub struct Spare(std::sync::Mutex<Vec<[Vec<i32>; 3]>>);

#[cfg(not(verus_only))]
impl Spare {
    pub fn with(&self, job: impl FnOnce(&mut [Vec<i32>; 3])) {
        let held = || self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut mine = held().pop().unwrap_or_default();
        job(&mut mine);
        held().push(mine);
    }
}

/// The most rows of a band that a level holds on to: the last it did, the next, only looked at,
/// and two more low ones where the coarser level is at its end and the other bands are not.
#[cfg(not(verus_only))]
const KEPT: usize = 4;

/// Rows of a band, of which the first may have been let go.
#[cfg(not(verus_only))]
#[derive(Default)]
pub struct Rows {
    width: usize,
    /// The number of the first row held.
    first: usize,
    /// The number after the last.
    pub end: usize,
    /// The rows, after `free` values.
    data: Vec<i32>,
    free: usize,
}

#[cfg(not(verus_only))]
impl Rows {
    pub fn new(width: usize) -> Self {
        Self {
            width,
            data: vec![0; KEPT * width],
            free: KEPT * width,
            ..Self::default()
        }
    }

    pub fn row(&self, i: usize) -> &[i32] {
        &self.data[self.free + (i - self.first) * self.width..][..self.width]
    }

    pub fn push(&mut self, row: &[i32]) {
        self.data.extend_from_slice(row);
        self.end += 1;
    }

    /// `n` more rows, of zeros.
    fn more(&mut self, n: usize) -> &mut [i32] {
        let held = self.data.len();
        self.data.resize(held + n * self.width, 0);
        self.end += n;
        &mut self.data[held..]
    }

    /// Let go of the rows before `i`.
    pub fn forget(&mut self, i: usize) {
        let n = i.clamp(self.first, self.end) - self.first;
        self.first += n;
        self.free += n * self.width;
    }

    /// Go on to the rows of `ahead`, which follow these, `KEPT` at most, and leave it to read on.
    pub fn take(&mut self, ahead: &mut Rows) {
        let held = &self.data[self.free..];
        ahead.free -= held.len();
        ahead.data[ahead.free..][..held.len()].copy_from_slice(held);
        ahead.first = self.first;
        std::mem::swap(self, ahead);
        ahead.free = KEPT * self.width;
        ahead.data.resize(ahead.free, 0);
        (ahead.first, ahead.end) = (self.end, self.end);
    }
}

/// One level of 2-D synthesis, rows then columns, as its bands' rows come in.
#[cfg(not(verus_only))]
pub struct Level {
    /// LL, HL, LH and HH.
    pub bands: [Rows; 4],
    left: bool,
    /// The samples it gives: columns and rows.
    size: (usize, usize),
    /// The low rows done.
    pub done: usize,
}

#[cfg(not(verus_only))]
impl Level {
    /// Of low-pass and high-pass rows of these widths, giving `ow` x `m` samples.
    pub fn new((lw, hw): (usize, usize), left: bool, (ow, m): (usize, usize)) -> Self {
        Self {
            bands: [lw, hw, lw, hw].map(Rows::new),
            left,
            size: (ow, m),
            done: 0,
        }
    }

    /// Up to which low row the rows held let it go: each needs the next, of every band.
    pub fn ready(&self) -> usize {
        let (top, bottom) = (self.size.1.div_ceil(2), self.size.1 / 2);
        let [ll, hl, lh, hh] = self.bands.each_ref().map(|b| b.end);
        let (low, high) = (ll.min(hl), lh.min(hh));
        let end = match low >= top && high >= bottom {
            true => top,
            false => low.min(high).saturating_sub(1),
        };
        end.max(self.done)
    }

    /// The low rows before `end` are done: let go of what the next do not need.
    pub fn finish(&mut self, end: usize) {
        self.done = end;
        let bands = self.bands.iter_mut();
        bands.for_each(|b| b.forget(end.saturating_sub(1)));
    }

    /// The samples the low rows `ready` give, onto the end of `out`.
    pub fn samples(
        &mut self,
        spare: &Spare,
        scale: &(impl Fn(usize, usize, &mut [i32]) + Sync),
        out: &mut Rows,
    ) {
        let (ow, m) = self.size;
        let (done, end) = (self.done, self.ready());
        out.more((2 * end).min(m) - (2 * done).min(m))
            .par_chunks_mut(2 * RUN * ow)
            .enumerate()
            .for_each(|(c, out)| {
                spare.with(|[buffer, ..]| self.run(buffer, done + c * RUN, scale, out));
            });
        self.finish(end);
    }

    /// The output rows of low rows `first` on, up to `RUN` of them, as many as fill `out`.
    /// `scale` dequantises a row, given the number of its band and its own.
    pub fn run(
        &self,
        buffer: &mut Vec<i32>,
        first: usize,
        scale: &impl Fn(usize, usize, &mut [i32]),
        out: &mut [i32],
    ) {
        let ((lw, hw), (ow, m)) = ((self.bands[0].width, self.bands[1].width), self.size);
        let (top, bottom) = (m.div_ceil(2), m / 2);
        buffer.resize((2 * RUN + 4) * ow + lw + hw, 0);
        let (coefficients, buffer) = buffer.split_at_mut(lw + hw);
        let (l, h) = coefficients.split_at_mut(lw);
        let mut across = |low: usize, high: usize, i: usize, out: &mut [i32]| {
            for (band, row) in [(low, &mut *l), (high, &mut *h)] {
                row.copy_from_slice(self.bands[band].row(i));
                scale(band, i, row);
            }
            line(l, h, self.left, out);
        };
        // The rows' own synthesis: the low ones from `first`, one past the run, and the high
        // ones from `above`.
        let (lows, rest) = buffer.split_at_mut((RUN + 1) * ow);
        let (highs, after) = rest.split_at_mut((RUN + 2) * ow);
        let count = out.len().div_ceil(2 * ow);
        for (i, out) in (first..top.min(first + count + 1)).zip(lows.chunks_exact_mut(ow)) {
            across(0, 1, i, out);
        }
        let above = first.saturating_sub(1);
        for (i, out) in (above..bottom.min(first + count + 1)).zip(highs.chunks_exact_mut(ow)) {
            across(2, 3, i, out);
        }
        let low = |i: usize| &lows[(i - first) * ow..][..ow];
        let high = |i: usize| &highs[(i - above) * ow..][..ow];
        let even = |i: usize, out: &mut [i32]| {
            if bottom == 0 {
                return out.copy_from_slice(low(i));
            }
            let (a, b) = beside(i, top, bottom);
            even_row(low(i), high(a), high(b), out);
        };
        for (k, pair) in out.chunks_mut(2 * ow).enumerate() {
            even(first + k, &mut pair[..ow]);
        }
        if first + count < top {
            even(first + count, after);
        }
        for i in first..bottom.min(first + count) {
            let (before, rest) = out.split_at_mut((2 * (i - first) + 1) * ow);
            let (odd, below) = rest.split_at_mut(ow);
            let here = &before[2 * (i - first) * ow..];
            let next = match below.get(..ow) {
                Some(next) => next,
                None if i + 1 < top => after,
                None => here,
            };
            odd_row(high(i), here, next, odd);
        }
    }
}
