//! A step of the walk over the records of CR3's timed metadata, checked by tools/verus: whatever
//! length the file claims, a record lies in it, and the next one starts further on.

use vstd::prelude::*;

verus! {

/// A record: its number, where its data start, and where they end and the next one starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub kind: u16,
    pub start: usize,
    pub end: usize,
}

/// The little-endian number of the two bytes at `at`.
pub open spec fn two(bytes: Seq<u8>, at: int) -> int {
    bytes[at] + bytes[at + 1] * 256
}

/// The length that the record at `at` says it has.
pub open spec fn length(bytes: Seq<u8>, at: int) -> int {
    two(bytes, at) + two(bytes, at + 2) * 0x1_0000
}

/// The record at `at`, of which `head` bytes come before its data: `None` for one that is damaged.
pub fn record(bytes: &[u8], at: usize, head: usize) -> (out: Option<Record>)
    requires
        head >= 6,
    ensures
        match out {
            Some(r) => {
                &&& at < at + head == r.start <= r.end <= bytes.len()
                &&& r.end - at == length(bytes@, at as int)
                &&& r.kind == two(bytes@, at + 4)
            },
            None => at + head > bytes.len() || length(bytes@, at as int) < head
                || length(bytes@, at as int) > bytes.len() - at,
        },
{
    if at > bytes.len() || bytes.len() - at < head {
        return None;
    }
    let len = bytes[at] as u64 + bytes[at + 1] as u64 * 0x100 + bytes[at + 2] as u64 * 0x1_0000
        + bytes[at + 3] as u64 * 0x100_0000;
    if len < head as u64 || len > (bytes.len() - at) as u64 {
        return None;
    }
    let kind = bytes[at + 4] as u16 + bytes[at + 5] as u16 * 256;
    Some(Record { kind, start: at + head, end: at + len as usize })
}

} // verus!
