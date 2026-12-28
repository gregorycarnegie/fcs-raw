//! The walks over legacy IPTC records and Photoshop's resource blocks, checked by tools/verus:
//! whatever lengths the file claims, every value lies in it, each part starts where the one
//! before it ends, and the walk stops.
// Verus reads plain comparisons and matches.
#![allow(clippy::manual_range_contains, clippy::manual_is_multiple_of)]

use vstd::prelude::*;

verus! {

/// A record: its two numbers, and where its value starts and ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub record: u8,
    pub dataset: u8,
    pub start: usize,
    pub end: usize,
}

/// A block: its number, where its data start and end, and where the next one starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub id: u16,
    pub start: usize,
    pub end: usize,
    pub next: usize,
}

/// The big-endian number in the bytes from `from` to `to`.
#[verifier::opaque]
pub open spec fn number(bytes: Seq<u8>, from: int, to: int) -> int
    decreases to - from,
{
    if to <= from {
        0
    } else {
        number(bytes, from, to - 1) * 256 + bytes[to - 1]
    }
}

/// The big-endian numbers of two and four bytes.
pub open spec fn two(bytes: Seq<u8>, at: int) -> int {
    bytes[at] * 256 + bytes[at + 1]
}

pub open spec fn four(bytes: Seq<u8>, at: int) -> int {
    two(bytes, at) * 0x1_0000 + two(bytes, at + 2)
}

/// Where record `i` starts: where the one before it ends.
pub open spec fn record_at(out: Seq<Record>, i: int) -> int {
    if i <= 0 { 0 } else { out[i - 1].end as int }
}

/// Where block `i` starts.
pub open spec fn block_at(out: Seq<Block>, i: int) -> int {
    if i <= 0 { 0 } else { out[i - 1].next as int }
}

/// Whether `r` is the record whose mark is at `at`: a length in two bytes, or, with the top bit
/// set, in as many more as the rest of those two count.
pub open spec fn is_record(r: Record, bytes: Seq<u8>, at: int) -> bool {
    let first = two(bytes, at + 3);
    let more = if first < 0x8000 { 0 } else { first - 0x8000 };
    &&& 0 <= at
    &&& at + 5 <= r.start <= r.end <= bytes.len()
    &&& bytes[at] == 0x1C
    &&& r.record == bytes[at + 1]
    &&& r.dataset == bytes[at + 2]
    &&& more <= 4
    &&& r.start == at + 5 + more
    &&& r.end - r.start == if first < 0x8000 { first } else { number(bytes, at + 5, at + 5 + more) }
}

/// The records of `bytes`, up to the first that is damaged and at most `most`.
pub fn records(bytes: &[u8], most: usize) -> (out: Vec<Record>)
    ensures
        out.len() <= most,
        forall|i: int| 0 <= i < out.len() ==>
            is_record(out[i], bytes@, #[trigger] record_at(out@, i)),
{
    let mut out: Vec<Record> = Vec::new();
    let mut at: usize = 0;
    while bytes.len() - at >= 5 && bytes[at] == 0x1C && out.len() < most
        invariant
            at <= bytes.len(),
            out.len() <= most,
            at == record_at(out@, out.len() as int),
            forall|i: int| 0 <= i < out.len() ==>
                is_record(out[i], bytes@, #[trigger] record_at(out@, i)),
        decreases bytes.len() - at,
    {
        let first = bytes[at + 3] as usize * 256 + bytes[at + 4] as usize;
        let mut start = at + 5;
        let mut len = first;
        if first >= 0x8000 {
            let more = first - 0x8000;
            if more < 1 || more > 4 || more > bytes.len() - start {
                return out;
            }
            // In 64 bits: four bytes' number is one more than 32 hold.
            let mut long: u64 = 0;
            let mut k: usize = 0;
            proof {
                reveal_with_fuel(number, 1);
            }
            while k < more
                invariant
                    k <= more <= 4,
                    start + more <= bytes.len(),
                    long == number(bytes@, start as int, start + k),
                    k == 0 ==> long == 0,
                    k == 1 ==> long < 0x100,
                    k == 2 ==> long < 0x1_0000,
                    k == 3 ==> long < 0x100_0000,
                    k == 4 ==> long < 0x1_0000_0000,
                decreases more - k,
            {
                proof {
                    reveal_with_fuel(number, 2);
                }
                long = long * 256 + bytes[start + k] as u64;
                k += 1;
            }
            start += more;
            if long > (bytes.len() - start) as u64 {
                return out;
            }
            len = long as usize;
        }
        if len > bytes.len() - start {
            return out;
        }
        let end = start + len;
        let ghost before = out@;
        out.push(Record { record: bytes[at + 1], dataset: bytes[at + 2], start, end });
        proof {
            assert forall|i: int| 0 <= i < out.len() implies
                is_record(out[i], bytes@, #[trigger] record_at(out@, i)) by {
                assert(record_at(out@, i) == record_at(before, i));
            }
        }
        at = end;
    }
    out
}

/// Whether `b` is the block that starts at `at`: "8BIM", its number, a name with its length
/// before it, and the length of the data. Names and data are filled to an even length, which
/// some writers leave out of the last.
pub open spec fn is_block(b: Block, bytes: Seq<u8>, at: int) -> bool {
    let named = at + 6 + (bytes[at + 6] + 2) / 2 * 2;
    &&& 0 <= at
    &&& at + 12 <= b.start <= b.end <= b.next <= bytes.len()
    &&& bytes[at] == 0x38 && bytes[at + 1] == 0x42 && bytes[at + 2] == 0x49 && bytes[at + 3] == 0x4D
    &&& b.id == two(bytes, at + 4)
    &&& b.start == named + 4
    &&& b.end - b.start == four(bytes, named)
    &&& b.next == b.end + (b.end - b.start) % 2 || b.next == b.end == bytes.len()
}

/// The blocks of `bytes`, up to the first that is damaged.
pub fn blocks(bytes: &[u8]) -> (out: Vec<Block>)
    ensures
        forall|i: int| 0 <= i < out.len() ==>
            is_block(out[i], bytes@, #[trigger] block_at(out@, i)),
{
    let mut out: Vec<Block> = Vec::new();
    let mut at: usize = 0;
    while bytes.len() - at >= 7 && bytes[at] == 0x38 && bytes[at + 1] == 0x42
        && bytes[at + 2] == 0x49 && bytes[at + 3] == 0x4D
        invariant
            at <= bytes.len(),
            at == block_at(out@, out.len() as int),
            forall|i: int| 0 <= i < out.len() ==>
                is_block(out[i], bytes@, #[trigger] block_at(out@, i)),
        decreases bytes.len() - at,
    {
        let name = 6 + (bytes[at + 6] as usize + 2) / 2 * 2;
        if name > bytes.len() - at || bytes.len() - at - name < 4 {
            return out;
        }
        let named = at + name;
        let len = bytes[named] as u64 * 0x100_0000 + bytes[named + 1] as u64 * 0x1_0000
            + bytes[named + 2] as u64 * 0x100 + bytes[named + 3] as u64;
        let start = named + 4;
        if len > (bytes.len() - start) as u64 {
            return out;
        }
        let end = start + len as usize;
        let next = if len % 2 != 0 && end < bytes.len() { end + 1 } else { end };
        let id = bytes[at + 4] as u16 * 256 + bytes[at + 5] as u16;
        let ghost before = out@;
        out.push(Block { id, start, end, next });
        proof {
            assert forall|i: int| 0 <= i < out.len() implies
                is_block(out[i], bytes@, #[trigger] block_at(out@, i)) by {
                assert(block_at(out@, i) == block_at(before, i));
            }
        }
        at = next;
    }
    out
}

} // verus!
