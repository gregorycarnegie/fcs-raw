//! The walk over a JPEG file's marker segments, checked by tools/verus: every segment lies in the
//! file, after the one before it, and the walk ends whatever lengths the file claims.
// Verus takes neither range patterns nor `?`; it reads plain comparisons and matches.
#![allow(clippy::manual_range_contains, clippy::question_mark)]

use vstd::prelude::*;

pub(crate) const SOS: u8 = 0xDA;

verus! {

/// One marker segment before the scan: its marker, and where its body starts and ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub marker: u8,
    pub start: usize,
    pub end: usize,
}

/// Whether `s` is a segment of the file: its marker and length before its body.
pub open spec fn placed(s: Segment, jpeg: Seq<u8>) -> bool {
    &&& 6 <= s.start <= s.end <= jpeg.len()
    &&& jpeg[s.start - 4] == 0xFF
    &&& jpeg[s.start - 3] == s.marker
    &&& s.end - s.start + 2 == jpeg[s.start - 2] * 256 + jpeg[s.start - 1]
}

/// Whether no segment starts from `from` up to `to`: each 0xFF there is before another, filling, or
/// before a 0 or a restart's number, in coded data.
pub open spec fn quiet(jpeg: Seq<u8>, from: int, to: int) -> bool {
    forall|k: int| from <= k < to && #[trigger] jpeg[k] == 0xFF ==>
        jpeg[k + 1] == 0 || jpeg[k + 1] == 0xFF || 0xD0 <= jpeg[k + 1] <= 0xD7
}

/// Where segment `i` could start at the earliest: after the one before it, or the file's mark.
pub open spec fn after(out: Seq<Segment>, i: int) -> int {
    if i <= 0 { 2 } else { out[i - 1].end as int }
}

/// Whether `out` are segments of the file in their order, with no other before or between them.
pub open spec fn are_all(jpeg: Seq<u8>, out: Seq<Segment>) -> bool {
    &&& forall|i: int| 0 <= i < out.len() ==> placed(#[trigger] out[i], jpeg)
    &&& forall|i: int, j: int| 0 <= i < j < out.len() ==>
        (#[trigger] out[i]).end + 4 <= (#[trigger] out[j]).start
    &&& forall|i: int| 0 <= i < out.len() ==>
        quiet(jpeg, #[trigger] after(out, i), out[i].start - 4)
}

/// Whether `out` are all the segments of a picture that ends at `end`, after the mark of that.
pub open spec fn is_whole(jpeg: Seq<u8>, out: Seq<Segment>, end: int) -> bool {
    &&& are_all(jpeg, out)
    &&& 4 <= end <= jpeg.len() && jpeg[end - 2] == 0xFF && jpeg[end - 1] == 0xD9
    &&& after(out, out.len() as int) <= end - 2
    &&& quiet(jpeg, after(out, out.len() as int), end - 2)
}

/// One more segment, after what holds none.
proof fn one_more(jpeg: Seq<u8>, out: Seq<Segment>, s: Segment)
    requires
        are_all(jpeg, out),
        placed(s, jpeg),
        after(out, out.len() as int) <= s.start - 4,
        quiet(jpeg, after(out, out.len() as int), s.start - 4),
    ensures
        are_all(jpeg, out.push(s)),
{
    let new = out.push(s);
    assert forall|i: int| 0 <= i < new.len() implies
        quiet(jpeg, #[trigger] after(new, i), new[i].start - 4) by {
        assert(after(new, i) == after(out, i));
    }
    assert forall|i: int, j: int| 0 <= i < j < new.len() implies
        (#[trigger] new[i]).end + 4 <= (#[trigger] new[j]).start by {
        if j == out.len() && i + 1 < j {
            assert(out[i].end + 4 <= out[j - 1].start);
        }
    }
}

/// The segments up to the start of the scan, that one included.
pub fn segments(jpeg: &[u8]) -> (out: Vec<Segment>)
    ensures
        are_all(jpeg@, out@),
{
    let mut out: Vec<Segment> = Vec::new();
    if jpeg.len() < 2 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return out;
    }
    let mut at: usize = 2;
    while jpeg.len() - at >= 4 && jpeg[at] == 0xFF
        invariant
            2 <= at <= jpeg.len(),
            are_all(jpeg@, out@),
            after(out@, out.len() as int) <= at,
            quiet(jpeg@, after(out@, out.len() as int), at as int),
        decreases jpeg.len() - at,
    {
        let marker = jpeg[at + 1];
        if marker == 0xFF {
            at += 1; // a fill byte
        } else {
            // Its own two bytes are counted in it.
            let len = jpeg[at + 2] as usize * 256 + jpeg[at + 3] as usize;
            if len < 2 || len > jpeg.len() - at - 2 {
                return out;
            }
            let end = at + 2 + len;
            let s = Segment { marker, start: at + 4, end };
            proof {
                one_more(jpeg@, out@, s);
            }
            out.push(s);
            at = end;
            if marker == 0xDA {
                return out;
            }
        }
    }
    out
}

/// All the segments of the picture, those after its first scan too, and where it ends, after its
/// last scan: what follows is another file's.
pub fn whole(jpeg: &[u8]) -> (r: Option<(Vec<Segment>, usize)>)
    ensures
        r matches Some((out, end)) ==> is_whole(jpeg@, out@, end as int),
{
    let mut out = segments(jpeg);
    if out.is_empty() {
        return None;
    }
    let scan = out[out.len() - 1];
    if scan.marker != 0xDA {
        return None;
    }
    let mut at = scan.end;
    while jpeg.len() - at >= 2
        invariant
            6 <= at <= jpeg.len(),
            are_all(jpeg@, out@),
            after(out@, out.len() as int) <= at,
            quiet(jpeg@, after(out@, out.len() as int), at as int),
        decreases jpeg.len() - at,
    {
        if jpeg[at] != 0xFF {
            at += 1;
            continue;
        }
        let marker = jpeg[at + 1];
        if marker == 0xD9 {
            return Some((out, at + 2));
        }
        if marker == 0xFF {
            at += 1; // a fill byte
        } else if marker == 0 || (marker >= 0xD0 && marker <= 0xD7) {
            at += 2; // coded data
        } else {
            if jpeg.len() - at < 4 {
                return None;
            }
            let len = jpeg[at + 2] as usize * 256 + jpeg[at + 3] as usize;
            if len < 2 || len > jpeg.len() - at - 2 {
                return None;
            }
            let end = at + 2 + len;
            let s = Segment { marker, start: at + 4, end };
            proof {
                one_more(jpeg@, out@, s);
            }
            out.push(s);
            at = end;
        }
    }
    None
}

} // verus!
