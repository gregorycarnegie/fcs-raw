//! What of a JPEG goes into a redacted copy, checked by tools/verus: of all its segments only those
//! that are the picture's or say what its colours are, and nothing from after its end.
// Verus takes neither range patterns nor `?`; it reads plain comparisons and matches.
#![allow(clippy::manual_range_contains, clippy::question_mark)]

use crate::jpeg_segments::{Segment, whole};
#[cfg(verus_only)]
use crate::jpeg_segments::{after, is_whole};
use vstd::prelude::*;
use vstd::slice::slice_subrange;

verus! {

/// Whether the body of `s` starts with `name`.
pub open spec fn starts(jpeg: Seq<u8>, s: Segment, name: Seq<u8>) -> bool {
    &&& s.start + name.len() <= s.end <= jpeg.len()
    &&& forall|k: int| 0 <= k < name.len() ==> jpeg[s.start + k] == #[trigger] name[k]
}

fn starts_with(jpeg: &[u8], s: &Segment, name: &[u8]) -> (r: bool)
    ensures
        r == starts(jpeg@, *s, name@),
{
    if s.end > jpeg.len() || s.start > s.end || name.len() > s.end - s.start {
        return false;
    }
    let mut k: usize = 0;
    while k < name.len()
        invariant
            k <= name.len(),
            s.start + name.len() <= s.end <= jpeg.len(),
            forall|j: int| 0 <= j < k ==> jpeg[s.start + j] == #[trigger] name[j],
        decreases name.len() - k,
    {
        if jpeg[s.start + k] != name[k] {
            return false;
        }
        k += 1;
    }
    true
}

/// "ICC_PROFILE", "JFIF" and "Adobe", the first two with the zero after them.
pub open spec fn icc() -> Seq<u8> {
    seq![0x49, 0x43, 0x43, 0x5F, 0x50, 0x52, 0x4F, 0x46, 0x49, 0x4C, 0x45, 0]
}

pub open spec fn jfif() -> Seq<u8> {
    seq![0x4A, 0x46, 0x49, 0x46, 0]
}

pub open spec fn adobe() -> Seq<u8> {
    seq![0x41, 0x64, 0x6F, 0x62, 0x65]
}

/// Whether a segment is the picture's, or says only what its colours are: of the application
/// segments a profile's, JFIF's first, without its thumbnail's, and Adobe's; and no comment.
pub open spec fn harmless(jpeg: Seq<u8>, s: Segment) -> bool {
    if s.marker == 0xE2 {
        starts(jpeg, s, icc())
    } else if s.marker == 0xE0 {
        starts(jpeg, s, jfif())
    } else if s.marker == 0xEE {
        starts(jpeg, s, adobe())
    } else {
        s.marker != 0xFE && !(0xE0 <= s.marker <= 0xEF)
    }
}

pub fn is_harmless(jpeg: &[u8], s: &Segment) -> (r: bool)
    ensures
        r == harmless(jpeg@, *s),
{
    if s.marker == 0xE2 {
        let name = [0x49u8, 0x43, 0x43, 0x5F, 0x50, 0x52, 0x4F, 0x46, 0x49, 0x4C, 0x45, 0];
        assert(name@ =~= icc());
        starts_with(jpeg, s, &name)
    } else if s.marker == 0xE0 {
        let name = [0x4Au8, 0x46, 0x49, 0x46, 0];
        assert(name@ =~= jfif());
        starts_with(jpeg, s, &name)
    } else if s.marker == 0xEE {
        let name = [0x41u8, 0x64, 0x6F, 0x62, 0x65];
        assert(name@ =~= adobe());
        starts_with(jpeg, s, &name)
    } else {
        s.marker != 0xFE && !(s.marker >= 0xE0 && s.marker <= 0xEF)
    }
}

/// Whether `k` is in the body of one of the first `n` segments that is not harmless.
pub open spec fn told(jpeg: Seq<u8>, all: Seq<Segment>, n: int, k: int) -> bool {
    exists|i: int| 0 <= i < n && !harmless(jpeg, #[trigger] all[i])
        && all[i].start <= k < all[i].end
}

/// Whether `out` is the file with zeros for the bodies of the segments that are not harmless and for
/// what is after the picture's end.
pub open spec fn is_blanked(jpeg: Seq<u8>, all: Seq<Segment>, end: int, out: Seq<u8>) -> bool {
    &&& is_whole(jpeg, all, end)
    &&& out.len() == jpeg.len()
    &&& forall|k: int| 0 <= k < jpeg.len() ==> #[trigger] out[k]
        == if k >= end || told(jpeg, all, all.len() as int, k) { 0 } else { jpeg[k] }
}

/// A picture as long as it was, with zeros for the bodies of all segments that are not harmless and
/// for what is after its end; and its segments. `None` if it has no end.
pub fn blanked(jpeg: &[u8]) -> (r: Option<(Vec<u8>, Vec<Segment>)>)
    ensures
        r matches Some((out, all)) ==> exists|end: int|
            #[trigger] is_blanked(jpeg@, all@, end, out@),
{
    let Some((all, end)) = whole(jpeg) else {
        return None;
    };
    let mut out: Vec<u8> = Vec::new();
    // The segment that the next byte is in or before.
    let mut i: usize = 0;
    while out.len() < jpeg.len()
        invariant
            is_whole(jpeg@, all@, end as int),
            i <= all.len(),
            out.len() <= jpeg.len(),
            forall|j: int| 0 <= j < i ==> (#[trigger] all[j]).end <= out.len(),
            forall|k: int| 0 <= k < out.len() ==> #[trigger] out[k]
                == if k >= end || told(jpeg@, all@, all.len() as int, k) { 0 } else { jpeg[k] },
        decreases (jpeg.len() - out.len()) + (all.len() - i),
    {
        let k = out.len();
        if i < all.len() && all[i].end <= k {
            i += 1;
            continue;
        }
        let gone = i < all.len() && all[i].start <= k && !is_harmless(jpeg, &all[i]);
        proof {
            if gone {
                assert(told(jpeg@, all@, all.len() as int, k as int));
            } else if told(jpeg@, all@, all.len() as int, k as int) {
                let j = choose|j: int| 0 <= j < all.len() && !harmless(jpeg@, #[trigger] all[j])
                    && all[j].start <= k < all[j].end;
                assert(j >= i);
                assert(j > i ==> all[i as int].end + 4 <= all[j].start);
            }
        }
        out.push(if gone || k >= end { 0 } else { jpeg[k] });
    }
    assert(is_blanked(jpeg@, all@, end as int, out@));
    let r = Some((out, all));
    assert(r matches Some((o, a)) && is_blanked(jpeg@, a@, end as int, o@));
    r
}

/// What the segments from `first` up to `n` leave of the file: what is before each, coded data or
/// filling, and those that are harmless.
pub open spec fn left(jpeg: Seq<u8>, all: Seq<Segment>, first: int, n: int) -> Seq<u8>
    decreases n - first,
{
    if n <= first {
        Seq::empty()
    } else {
        let s = all[n - 1];
        let from = if n - 1 == first { s.start - 4 } else { all[n - 2].end as int };
        left(jpeg, all, first, n - 1) + jpeg.subrange(from, s.start - 4)
            + if harmless(jpeg, s) { jpeg.subrange(s.start - 4, s.end as int) } else { Seq::empty() }
    }
}

/// Whether `out` is the file from its first scan to the picture's end, but for the segments that
/// are not harmless.
pub open spec fn is_tail(jpeg: Seq<u8>, all: Seq<Segment>, first: int, end: int, out: Seq<u8>) -> bool {
    &&& is_whole(jpeg, all, end)
    &&& 0 <= first < all.len() && all[first].marker == 0xDA
    &&& forall|j: int| 0 <= j < first ==> (#[trigger] all[j]).marker != 0xDA
    &&& out == left(jpeg, all, first, all.len() as int)
        + jpeg.subrange(after(all, all.len() as int), end)
}

/// The picture from its first scan on, that one's marker included, without the segments that are
/// not harmless or what follows its end. `None` if it has no end.
pub fn tail(jpeg: &[u8]) -> (r: Option<Vec<u8>>)
    ensures
        r matches Some(out) ==> exists|all: Seq<Segment>, first: int, end: int|
            #[trigger] is_tail(jpeg@, all, first, end, out@),
{
    let Some((all, end)) = whole(jpeg) else {
        return None;
    };
    let mut first: usize = 0;
    while first < all.len() && all[first].marker != 0xDA
        invariant
            first <= all.len(),
            forall|j: int| 0 <= j < first ==> (#[trigger] all[j]).marker != 0xDA,
        decreases all.len() - first,
    {
        first += 1;
    }
    if first >= all.len() {
        return None;
    }
    let mut out: Vec<u8> = Vec::new();
    let mut at = all[first].start - 4;
    let mut i = first;
    while i < all.len()
        invariant
            is_whole(jpeg@, all@, end as int),
            first <= i <= all.len(),
            first < all.len(),
            all[first as int].marker == 0xDA,
            forall|j: int| 0 <= j < first ==> (#[trigger] all[j]).marker != 0xDA,
            at == if i == first { all[first as int].start - 4 } else { all[i - 1].end as int },
            out@ == left(jpeg@, all@, first as int, i as int),
        decreases all.len() - i,
    {
        let s = all[i];
        out.extend_from_slice(slice_subrange(jpeg, at, s.start - 4));
        if is_harmless(jpeg, &s) {
            out.extend_from_slice(slice_subrange(jpeg, s.start - 4, s.end));
        }
        at = s.end;
        i += 1;
        assert(out@ =~= left(jpeg@, all@, first as int, i as int));
    }
    out.extend_from_slice(slice_subrange(jpeg, at, end));
    assert(out@ =~= left(jpeg@, all@, first as int, all.len() as int)
        + jpeg@.subrange(after(all@, all.len() as int), end as int));
    assert(is_tail(jpeg@, all@, first as int, end as int, out@));
    let r = Some(out);
    assert(r matches Some(o) && is_tail(jpeg@, all@, first as int, end as int, o@));
    r
}

} // verus!
