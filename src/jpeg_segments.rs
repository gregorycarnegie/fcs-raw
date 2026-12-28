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

/// The segments up to the start of the scan, that one included.
pub fn segments(jpeg: &[u8]) -> (out: Vec<Segment>)
    ensures
        forall|i: int| 0 <= i < out.len() ==> placed(#[trigger] out[i], jpeg@),
        forall|i: int, j: int| 0 <= i < j < out.len() ==>
            (#[trigger] out[i]).end + 4 <= (#[trigger] out[j]).start,
{
    let mut out: Vec<Segment> = Vec::new();
    if jpeg.len() < 2 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return out;
    }
    let mut at: usize = 2;
    while jpeg.len() - at >= 4 && jpeg[at] == 0xFF
        invariant
            2 <= at <= jpeg.len(),
            forall|i: int| 0 <= i < out.len() ==> placed(#[trigger] out[i], jpeg@),
            forall|i: int| 0 <= i < out.len() ==> (#[trigger] out[i]).end <= at,
            forall|i: int, j: int| 0 <= i < j < out.len() ==>
                (#[trigger] out[i]).end + 4 <= (#[trigger] out[j]).start,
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
            out.push(Segment { marker, start: at + 4, end });
            at = end;
            if marker == 0xDA {
                return out;
            }
        }
    }
    out
}

/// The segments after the first scan's, and where the picture ends, after its last scan: what
/// follows is another file's.
pub fn after_scan(jpeg: &[u8]) -> (r: Option<(Vec<Segment>, usize)>)
    ensures
        r matches Some((out, e)) ==> {
            &&& 4 <= e <= jpeg.len() && jpeg[e - 2] == 0xFF && jpeg[e - 1] == 0xD9
            &&& forall|i: int| 0 <= i < out.len() ==>
                placed(#[trigger] out[i], jpeg@) && out[i].end + 2 <= e
            &&& forall|i: int, j: int| 0 <= i < j < out.len() ==>
                (#[trigger] out[i]).end + 4 <= (#[trigger] out[j]).start
        },
{
    let all = segments(jpeg);
    if all.is_empty() {
        return None;
    }
    let scan = all[all.len() - 1];
    if scan.marker != 0xDA {
        return None;
    }
    let mut out: Vec<Segment> = Vec::new();
    let mut at = scan.end;
    while jpeg.len() - at >= 2
        invariant
            6 <= at <= jpeg.len(),
            forall|i: int| 0 <= i < out.len() ==>
                placed(#[trigger] out[i], jpeg@) && out[i].end <= at,
            forall|i: int, j: int| 0 <= i < j < out.len() ==>
                (#[trigger] out[i]).end + 4 <= (#[trigger] out[j]).start,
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
            out.push(Segment { marker, start: at + 4, end });
            at = end;
        }
    }
    None
}

} // verus!
