//! Samsung's three compressed SRW line loops, checked by tools/verus: every sample read or
//! written lies in the image, the readers never leave the file, and nothing overflows; sums
//! wrap as the release build did.
// Verus takes neither range patterns nor `?`; it reads plain comparisons and matches.
#![allow(
    clippy::manual_range_contains,
    clippy::question_mark,
    clippy::manual_is_multiple_of
)]

use crate::bits::words::Words;
#[allow(unused_imports)]
use vstd::bits::*;
use vstd::prelude::*;

verus! {

/// Why the image could not be decoded.
#[derive(Debug, PartialEq, Eq)]
pub enum Fault {
    /// Fewer row starts than rows.
    Table,
    /// A row starting past the end of the file.
    Outside,
    /// The data ends before the image does.
    Short,
    /// Sizes too large to count.
    Size,
}

/// `n` copies of `v`.
fn filled<T: Copy>(n: usize, v: T) -> (out: Vec<T>)
    ensures
        out.len() == n,
        forall|i: int| 0 <= i < n ==> #[trigger] out[i] == v,
{
    let mut out = Vec::with_capacity(n);
    while out.len() < n
        invariant
            out.len() <= n,
            forall|i: int| 0 <= i < out.len() ==> #[trigger] out[i] == v,
        decreases n - out.len(),
    {
        out.push(v);
    }
    out
}

/// `w * h`, when it and a few rows' slack can be counted.
pub fn area(w: usize, h: usize) -> (a: Option<usize>)
    ensures
        a matches Some(a) ==> a == w * h && w <= usize::MAX / 8 && a <= usize::MAX - 64,
{
    if w > usize::MAX / 8 {
        return None;
    }
    let room = usize::MAX - 64;
    if w > 0 && h > room / w {
        return None;
    }
    proof {
        if w > 0 {
            assert(w * h <= room) by (nonlinear_arith) requires w > 0, h <= room / w;
        } else {
            assert(w * h == 0) by (nonlinear_arith) requires w == 0;
        }
    }
    Some(w * h)
}

/// The `n`-bit two's-complement number in the low bits of `v`.
fn signed(v: u32, n: u32) -> i32
    requires
        1 <= n <= 32,
{
    ((v << (32 - n)) as i32) >> (32 - n)
}

/// The next four 2-bit codes.
#[inline(always)]
fn codes(bits: &mut Words) -> (c: [u32; 4])
    requires
        old(bits).wf(),
    ensures
        final(bits).wf(),
        final(bits).data == old(bits).data,
{
    let v = bits.take(8);
    [v >> 6u32, v >> 4u32 & 3, v >> 2u32 & 3, v & 3]
}

/// The next four `n`-bit two's-complement numbers, read together where they fit.
#[inline(always)]
fn four(bits: &mut Words, n: u32) -> (v: [i32; 4])
    requires
        old(bits).wf(),
        n <= 32,
    ensures
        final(bits).wf(),
        final(bits).data == old(bits).data,
{
    if n == 0 {
        [0; 4]
    } else if n <= 8 {
        let v = bits.take(4 * n);
        [signed(v >> (3 * n), n), signed(v >> (2 * n), n), signed(v >> n, n), signed(v, n)]
    } else if n <= 16 {
        let a = bits.take(2 * n);
        let b = bits.take(2 * n);
        [signed(a >> n, n), signed(a, n), signed(b >> n, n), signed(b, n)]
    } else {
        let a = bits.take(n);
        let b = bits.take(n);
        let c = bits.take(n);
        let d = bits.take(n);
        [signed(a, n), signed(b, n), signed(c, n), signed(d, n)]
    }
}

/// A row of compression 32770 (see `samsung::decode_v1`) from its bytes: each sample's
/// difference into `row`, and each group's direction bit into `ups`. `top` for the first two.
pub fn v1_row(coded: &[u8], top: bool, row: &mut [u16], ups: &mut [bool]) -> (r: Result<(), Fault>)
    requires
        old(row).len() <= old(ups).len() * 16,
        old(row).len() <= usize::MAX / 8,
    ensures
        final(row).len() == old(row).len(),
        final(ups).len() == old(ups).len(),
{
    let w = row.len();
    let mut bits = Words::new(coded);
    let mut len = [if top { 7u32 } else { 4 }; 4];
    let mut group: usize = 0;
    while group * 16 < w
        invariant
            row.len() == w,
            w == old(row).len(),
            ups.len() == old(ups).len(),
            w <= ups.len() * 16,
            w <= usize::MAX / 8,
            group * 16 < w + 16,
            bits.wf(),
        decreases w + 16 - group * 16,
    {
        let col = group * 16;
        ups[group] = bits.take(1) == 1;
        let ops = codes(&mut bits);
        let mut k: usize = 0;
        while k < 4
            invariant
                bits.wf(),
            decreases 4 - k,
        {
            if ops[k] == 3 {
                len[k] = bits.take(4);
            } else if ops[k] == 2 {
                len[k] = len[k].wrapping_sub(1);
            } else if ops[k] == 1 {
                len[k] = len[k].wrapping_add(1);
            }
            k += 1;
        }
        // The eight even columns, then the eight odd, four of a length at a time.
        let mut k: usize = 0;
        while k < 4
            invariant
                row.len() == w,
                col < w,
                w <= usize::MAX / 8,
                bits.wf(),
            decreases 4 - k,
        {
            let diffs = four(&mut bits, if len[k] < 32 { len[k] } else { 32 });
            let first = col + (k % 2) * 8 + k / 2;
            let mut j: usize = 0;
            while j < 4
                invariant
                    row.len() == w,
                    first <= col + 9,
                    col < w,
                    w <= usize::MAX / 8,
                decreases 4 - j,
            {
                // A last group may run past the row.
                if first + 2 * j < w {
                    row[first + 2 * j] = diffs[j] as u16;
                }
                j += 1;
            }
            k += 1;
        }
        group += 1;
    }
    let read = bits.read();
    if read > coded.len() && read - coded.len() > 8 {
        return Err(Fault::Short);
    }
    Ok(())
}

/// [`v1_row`]'s differences into samples, given the rows one and two `above`, empty past the
/// top of the image.
pub fn v1_place(above: [&[u16]; 2], row: &mut [u16], ups: &[bool])
    requires
        old(row).len() <= ups.len() * 16,
        old(row).len() <= usize::MAX / 8,
    ensures
        final(row).len() == old(row).len(),
{
    let w = row.len();
    let [one, two] = above;
    let mut group: usize = 0;
    while group * 16 < w
        invariant
            row.len() == w,
            w == old(row).len(),
            w <= ups.len() * 16,
            w <= usize::MAX / 8,
            group * 16 < w + 16,
        decreases w + 16 - group * 16,
    {
        let col = group * 16;
        let end = if w - col < 16 { w } else { col + 16 };
        let mut i = col;
        if !ups[group] {
            let last = if col > 0 { [row[col - 2], row[col - 1]] } else { [128, 128] };
            while i < end
                invariant
                    row.len() == w,
                    end <= w,
                    w <= usize::MAX / 8,
                decreases end - i,
            {
                row[i] = row[i].wrapping_add(last[i % 2]);
                i += 1;
            }
        } else if one.len() == w && two.len() == w {
            while i < end
                invariant
                    row.len() == w,
                    one.len() == w,
                    two.len() == w,
                    end <= w,
                    w <= usize::MAX / 8,
                decreases end - i,
            {
                // Both read, that the choice is no branch.
                let (a, b) = (one[i], two[i]);
                row[i] = row[i].wrapping_add(if i % 2 == 0 { a } else { b });
                i += 1;
            }
        } else {
            while i < end
                invariant
                    row.len() == w,
                    end <= w,
                    w <= usize::MAX / 8,
                decreases end - i,
            {
                let from = if i % 2 == 0 { one } else { two };
                row[i] = row[i].wrapping_add(if i < from.len() { from[i] } else { 0 });
                i += 1;
            }
        }
        group += 1;
    }
}

/// Compression 32772's lookup on the next 12 bits, as `pentax` takes it: (code length,
/// difference length) from each length's (code, code length), or `None` for a code that does
/// not fit its length.
pub fn v2_lut(codes: &[(u16, u8)]) -> (lut: Option<Vec<(u8, u8)>>)
    ensures
        lut matches Some(l) ==> l.len() == 4096 && forall|i: int| 0 <= i < 4096
            ==> (#[trigger] l[i]).0 <= 12 && l[i].1 <= 15,
{
    let mut lut = filled(4096, (0u8, 0u8));
    let mut cat: usize = 0;
    while cat < codes.len()
        invariant
            lut.len() == 4096,
            forall|i: int| 0 <= i < 4096 ==> (#[trigger] lut[i]).0 <= 12 && lut[i].1 <= 15,
        decreases codes.len() - cat,
    {
        let (code, len) = codes[cat];
        if len > 12 || cat > 15 {
            return None;
        }
        let l = len as u32;
        let c = code as u32;
        if c >> l != 0 {
            return None;
        }
        let spare = 12 - l;
        proof {
            assert((c << spare) + (1u32 << spare) <= 4096) by (bit_vector)
                requires c >> l == 0, l <= 12, spare == 12 - l;
        }
        let first = (c << spare) as usize;
        let span = (1u32 << spare) as usize;
        let mut f = first;
        while f < first + span
            invariant
                lut.len() == 4096,
                forall|i: int| 0 <= i < 4096 ==> (#[trigger] lut[i]).0 <= 12 && lut[i].1 <= 15,
                len <= 12,
                cat <= 15,
                first + span <= 4096,
                first <= f <= first + span,
            decreases first + span - f,
        {
            lut.set(f, (len, cat as u8));
            f += 1;
        }
        cat += 1;
    }
    Some(lut)
}

/// The two columns (relative to the sample) whose mean predictor `mode` (0 to 6) takes.
fn picks(mode: usize) -> (r: (i32, i32))
    ensures
        -4 <= r.0 <= 4,
        -4 <= r.1 <= 4,
{
    if mode == 0 {
        (-4, -4)
    } else if mode == 1 {
        (-2, -2)
    } else if mode == 2 {
        (-2, 0)
    } else if mode == 3 {
        (0, 0)
    } else if mode == 4 {
        (0, 2)
    } else if mode == 5 {
        (2, 2)
    } else {
        (4, 4)
    }
}

/// The sample `d` columns from `base`, 0 off either end of `out`.
fn around(out: &[u16], base: usize, d: i32) -> (v: i32)
    requires
        -4 <= d <= 4,
    ensures
        0 <= v <= 65535,
{
    let i = if d < 0 {
        if base < (-d) as usize { return 0; }
        base - (-d) as usize
    } else {
        if base > usize::MAX - 4 { return 0; }
        base + d as usize
    };
    if i < out.len() { out[i] as i32 } else { 0 }
}

/// Compression 32773's header (see `samsung::decode_v3`): its option bits, starting value
/// and the largest sample `depth` bits hold.
pub fn v3_header(data: &[u8], depth: u32) -> (r: Result<(u8, i32, i32), Fault>)
    ensures
        r matches Ok((_, init, top)) ==> 0 <= init <= 65535 && 0 <= top <= 65535
            && 14 <= data.len() <= usize::MAX / 4,
{
    let k: u32 = if depth < 16 { depth } else { 16 };
    proof {
        assert(1 <= (1u32 << k) && (1u32 << k) <= 65536) by (bit_vector) requires k <= 16;
    }
    let top = ((1u32 << k) - 1) as i32;
    if data.len() < 14 {
        return Err(Fault::Short);
    }
    if data.len() > usize::MAX / 4 {
        return Err(Fault::Size);
    }
    Ok((data[9], data[12] as i32 + data[13] as i32 * 256, top))
}

/// What a row of compression 32773 carries from one block to the next.
struct Coding {
    step: i64,
    /// The predictor, 0 to 7.
    mode: usize,
    /// The last two lengths given to each of three kinds of quarter.
    history: [u32; 6],
    /// The bit lengths of the block's quarters.
    len: [u32; 4],
}

impl Coding {
    /// At the start of row `row`.
    fn new(row: usize) -> (c: Self)
        ensures
            c.mode <= 7,
    {
        let l = if row < 2 { 7u32 } else { 4 };
        Coding { step: 0, mode: 7, history: [l; 6], len: [l; 4] }
    }

    /// What the block at column `tab` changes, before its differences.
    #[inline(always)]
    fn block(&mut self, bits: &mut Words, opt: u8, row: usize, tab: usize)
        requires
            old(bits).wf(),
            old(self).mode <= 7,
        ensures
            final(bits).wf(),
            final(bits).data == old(bits).data,
            final(self).mode <= 7,
    {
        if opt & 4 == 0 && tab % 64 == 0 {
            let code = bits.take(2);
            self.step = if code == 0 {
                self.step
            } else if code == 1 {
                self.step.wrapping_sub(2)
            } else if code == 2 {
                self.step.wrapping_add(2)
            } else {
                bits.take(12) as i64
            };
        }
        if opt & 2 != 0 {
            self.mode = if bits.take(1) == 1 { 3 } else { 7 };
        } else if bits.take(1) == 0 {
            proof {
                assert((1u32 << 3u32) == 8) by (bit_vector);
            }
            self.mode = bits.take(3) as usize;
        }
        if opt & 1 != 0 || bits.take(1) == 0 {
            let codes = codes(bits);
            let mut c: usize = 0;
            while c < 4
                invariant
                    bits.wf(),
                    bits.data == old(bits).data,
                    self.mode <= 7,
                decreases 4 - c,
            {
                let kind = ((row % 2) * 2 + c % 2) % 3;
                let was = self.history[kind * 2];
                let now = if codes[c] == 0 {
                    was
                } else if codes[c] == 1 {
                    was.wrapping_add(1)
                } else if codes[c] == 2 {
                    was.wrapping_sub(1)
                } else {
                    bits.take(4)
                };
                self.len[c] = now;
                self.history[kind * 2] = self.history[kind * 2 + 1];
                self.history[kind * 2 + 1] = now;
                c += 1;
            }
        }
    }
}

/// A difference's length as the readers take it.
fn held(len: u32) -> (n: u32)
    ensures
        n <= 32,
{
    if len < 32 { len } else { 32 }
}

/// Where each of compression 32773's rows `first..first + rows`, `w` wide, starts in `data`, from
/// `at` on, and where the row after may: blocks say how long they are, and their differences are
/// passed over.
pub fn v3_starts(data: &[u8], at: usize, opt: u8, w: usize, first: usize, rows: usize) -> (r: Result<
    (Vec<usize>, usize),
    Fault,
>)
    requires
        data.len() <= usize::MAX / 4,
        w <= usize::MAX / 8,
        at <= data.len() + 16,
        first + rows <= usize::MAX,
    ensures
        r matches Ok((s, next)) ==> s.len() == rows && next <= data.len() + 16
            && forall|i: int| 0 <= i < rows ==> #[trigger] s[i] <= data.len(),
{
    let mut starts: Vec<usize> = Vec::new();
    let mut at = at;
    while starts.len() < rows
        invariant
            data.len() <= usize::MAX / 4,
            w <= usize::MAX / 8,
            starts.len() <= rows,
            first + rows <= usize::MAX,
            at <= data.len() + 16,
            forall|i: int| 0 <= i < starts.len() ==> #[trigger] starts[i] <= data.len(),
        decreases rows - starts.len(),
    {
        let row = first + starts.len();
        at = at + (16 - at % 16) % 16;
        if at > data.len() {
            return Err(Fault::Short);
        }
        let mut bits = Words::new(vstd::slice::slice_subrange(data, at, data.len()));
        let mut coding = Coding::new(row);
        let mut tab: usize = 0;
        while tab + 16 <= w
            invariant
                bits.wf(),
                data.len() <= usize::MAX / 4,
                w <= usize::MAX / 8,
                tab <= w,
                coding.mode <= 7,
            decreases w - tab,
        {
            coding.block(&mut bits, opt, row, tab);
            let [a, b, c, d] = coding.len;
            bits.skip(4 * (held(a) + held(b) + held(c) + held(d)));
            tab += 16;
        }
        starts.push(at);
        at += bits.read();
        if at > data.len() + 16 {
            return Err(Fault::Short);
        }
    }
    Ok((starts, at))
}

/// `v` where it lies within 17 bits, else the nearest that does: added to a sample, either takes
/// it past the same end.
fn within(v: i64) -> (r: i32)
    ensures
        -0x10000 <= r <= 0x10000,
{
    if v < -0x10000 { -0x10000 } else if v > 0x10000 { 0x10000 } else { v as i32 }
}

/// Compression 32773's row `row` from its bytes: what each sample adds to its prediction into
/// `adds`, and its block's predictor into `modes`, at the block's first sample.
pub fn v3_row(coded: &[u8], opt: u8, row: usize, adds: &mut [i32], modes: &mut [u8])
    requires
        old(adds).len() == old(modes).len(),
        old(adds).len() <= usize::MAX / 8,
    ensures
        final(adds).len() == old(adds).len(),
        final(modes).len() == old(modes).len(),
{
    let w = adds.len();
    let mut bits = Words::new(coded);
    let mut coding = Coding::new(row);
    let par = row % 2;
    let mut tab: usize = 0;
    while tab + 16 <= w
        invariant
            adds.len() == w,
            modes.len() == w,
            w == old(adds).len(),
            w == old(modes).len(),
            w <= usize::MAX / 8,
            bits.wf(),
            tab <= w,
            coding.mode <= 7,
            par <= 1,
        decreases w - tab,
    {
        coding.block(&mut bits, opt, row, tab);
        modes[tab] = coding.mode as u8;
        let (step, len) = (coding.step, coding.len);
        let scale = step.wrapping_mul(2).wrapping_add(1);
        let mut k: usize = 0;
        while k < 4
            invariant
                adds.len() == w,
                tab + 16 <= w,
                w <= usize::MAX / 8,
                bits.wf(),
                par <= 1,
            decreases 4 - k,
        {
            let diffs = four(&mut bits, held(len[k]));
            let mut j: usize = 0;
            while j < 4
                invariant
                    adds.len() == w,
                    tab + 16 <= w,
                    w <= usize::MAX / 8,
                    k < 4,
                    par <= 1,
                decreases 4 - j,
            {
                let (lo, hi) = ((k % 2) * 8 + 2 * j, k / 2);
                let lane = lo ^ hi ^ par;
                assert(lane < 16) by (bit_vector)
                    requires lane == lo ^ hi ^ par, lo <= 14, hi <= 1, par <= 1;
                adds[tab + lane] = within((diffs[j] as i64).wrapping_mul(scale).wrapping_add(step));
                j += 1;
            }
            k += 1;
        }
        tab += 16;
    }
}

/// The predictions of a block of row `row` that lies wholly after `near`, the first sample its
/// predictor `mode` (0 to 6) can take: sixteen at a time, and no branch on where they are.
#[inline(always)]
fn v3_above(out: &[u16], w: usize, row: usize, tab: usize, mode: usize) -> (p: [i32; 16])
    requires
        row >= 2,
        w >= 32,
        tab + 16 <= w,
        tab % 16 == 0,
        w <= usize::MAX / 8,
        row * w + w <= out.len(),
        row > 2 || tab >= 16,
    ensures
        forall|i: int| 0 <= i < 16 ==> 0 <= #[trigger] p[i] <= 65535,
{
    let (da, db) = picks(mode);
    assert((row - 1) * w + w == row * w && (row - 2) * w + 2 * w == row * w) by (nonlinear_arith)
        requires row >= 2;
    assert(row > 2 ==> (row - 2) * w >= w) by (nonlinear_arith);
    // Greens from the row above, a column over; red and blue from two up.
    let one = (row - 1) * w + tab + 1 - 2 * (row % 2);
    let two = (row - 2) * w + tab;
    let ga = slice_from(out, one, da);
    let gb = slice_from(out, one, db);
    let ra = slice_from(out, two, da);
    let rb = slice_from(out, two, db);
    let mut p = [0i32; 16];
    let par = row % 2;
    let mut c: usize = 0;
    while c < 16
        invariant
            ga.len() == 16,
            gb.len() == 16,
            ra.len() == 16,
            rb.len() == 16,
            forall|i: int| 0 <= i < 16 ==> 0 <= #[trigger] p[i] <= 65535,
        decreases 16 - c,
    {
        let g = ga[c] as u32 + gb[c] as u32 + 1;
        let r = ra[c] as u32 + rb[c] as u32 + 1;
        let v = if c % 2 == par { g } else { r };
        p[c] = (v / 2) as i32;
        c += 1;
    }
    p
}

/// Sixteen samples from `d` columns after `base` on.
#[inline(always)]
fn slice_from(out: &[u16], base: usize, d: i32) -> (s: &[u16])
    requires
        -4 <= d <= 4,
        base >= 4,
        base + 20 <= out.len(),
    ensures
        s.len() == 16,
{
    let from = if d < 0 { base - (-d) as usize } else { base + d as usize };
    vstd::slice::slice_subrange(out, from, from + 16)
}

/// `a` and `b` by turns.
#[inline(always)]
fn alternate(a: u16, b: u16) -> (p: [i32; 16]) {
    let mut p = [0i32; 16];
    let mut c: usize = 0;
    while c < 16
        decreases 16 - c,
    {
        p[c] = if c % 2 == 0 { a } else { b } as i32;
        c += 1;
    }
    p
}

/// Predicts compression 32773's rows `first..first + rows` of the `w`-wide `out` from what
/// [`v3_row`] read for them: each sample its prediction plus its addition, held to `top`.
#[allow(clippy::too_many_arguments)]
pub fn v3_place(
    out: &mut [u16],
    w: usize,
    first: usize,
    rows: usize,
    init: i32,
    top: i32,
    adds: &[i32],
    modes: &[u8],
)
    requires
        w * (first + rows) <= old(out).len(),
        first + rows <= usize::MAX,
        w <= usize::MAX / 8,
        adds.len() == rows * w,
        modes.len() == rows * w,
        0 <= init <= 65535,
        0 <= top <= 65535,
    ensures
        final(out).len() == old(out).len(),
{
    let ghost n = out.len();
    let mut k: usize = 0;
    while k < rows
        invariant
            out.len() == n,
            w * (first + rows) <= n,
            first + rows <= usize::MAX,
            w <= usize::MAX / 8,
            adds.len() == rows * w,
            modes.len() == rows * w,
            0 <= init <= 65535,
            0 <= top <= 65535,
            k <= rows,
        decreases rows - k,
    {
        let row = first + k;
        assert(k * w + w <= rows * w && row * w + w <= w * (first + rows)) by (nonlinear_arith)
            requires k < rows, row == first + k;
        let base = k * w;
        let mut tab: usize = 0;
        while tab + 15 < w
            invariant
                out.len() == n,
                row * w + w <= n,
                base + w <= rows * w,
                adds.len() == rows * w,
                modes.len() == rows * w,
                w <= usize::MAX / 8,
                tab <= w,
                tab % 16 == 0,
                0 <= init <= 65535,
                0 <= top <= 65535,
            decreases w - tab,
        {
            let mode = modes[base + tab] as usize;
            let left = mode == 7 || row < 2;
            if left || (w >= 32 && (row > 2 || tab >= 16)) {
                let preds: [i32; 16] = if !left {
                    v3_above(out, w, row, tab, mode)
                } else if tab > 0 {
                    alternate(out[row * w + tab - 2], out[row * w + tab - 1])
                } else {
                    [init; 16]
                };
                let add = vstd::slice::slice_subrange(adds, base + tab, base + tab + 16);
                // A slice of sixteen has no bounds left to check.
                let (_, rest) = out.split_at_mut(row * w + tab);
                let (block, _) = rest.split_at_mut(16);
                let mut c: usize = 0;
                while c < 16
                    invariant
                        add.len() == 16,
                        block.len() == 16,
                        0 <= top <= 65535,
                    decreases 16 - c,
                {
                    let v = preds[c].wrapping_add(add[c]);
                    let v = if v < 0 { 0 } else { v };
                    block[c] = (if v > top { top } else { v }) as u16;
                    c += 1;
                }
                tab += 16;
                continue;
            }
            // At the image's first samples, or in one too narrow to hold a block and its neighbours,
            // a sample at a time.
            let mut c: usize = 0;
            while c < 16
                invariant
                    row >= 2,
                    out.len() == n,
                    row * w + w <= n,
                    base + w <= rows * w,
                    adds.len() == rows * w,
                    modes.len() == rows * w,
                    tab + 16 <= w,
                    tab % 16 == 0,
                    w <= usize::MAX / 8,
                    0 <= init <= 65535,
                    0 <= top <= 65535,
                decreases 16 - c,
            {
                let (lo, hi, par) = ((c % 8) * 2, c / 8, row % 2);
                let lane = lo ^ hi ^ par;
                assert(lane < 16) by (bit_vector)
                    requires lane == lo ^ hi ^ par, lo <= 14, hi <= 1, par <= 1;
                let col = tab + lane;
                let pred: i32 = {
                    // A green's neighbours are in the row above, the next column over on
                    // even rows and the previous on odd ones; red and blue's two rows up.
                    assert((row - 1) * w + w == row * w && (row - 2) * w + 2 * w == row * w)
                        by (nonlinear_arith)
                        requires row >= 2;
                    let at = if col % 2 == row % 2 {
                        (row - 1) * w + col + 1 - 2 * (row % 2)
                    } else {
                        (row - 2) * w + col
                    };
                    let (da, db) = picks(mode);
                    (around(out, at, da) + around(out, at, db) + 1) >> 1u32
                };
                // The lossy modes overshoot: held to the bit depth, as LibRaw holds them.
                let v = pred.wrapping_add(adds[base + col]);
                out[row * w + col] = if v < 0 { 0 } else if v > top { top as u16 } else { v as u16 };
                c += 1;
            }
            tab += 16;
        }
        k += 1;
    }
}

} // verus!
