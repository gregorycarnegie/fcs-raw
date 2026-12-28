//! Changing a file in place, checked by tools/verus: whatever the file claims of itself, a change
//! to one part of it leaves every other part known as it was, to the byte.
// Verus reads plain arithmetic.
#![allow(clippy::manual_is_multiple_of)]

#[cfg(verus_only)]
use crate::tiff::reads::word_value;
use std::ops::Range;
use vstd::prelude::*;

verus! {

/// Whether the two have a place in common.
pub open spec fn meet(p: Range<usize>, q: Range<usize>) -> bool {
    p.start < q.end && q.start < p.end
}

/// Whether the bytes at `p` are in `new` what they were in `old`.
pub open spec fn kept(old: Seq<u8>, new: Seq<u8>, p: Range<usize>) -> bool {
    old.len() <= new.len() && forall|k: int| p.start <= k < p.end && k < old.len() ==>
        #[trigger] new[k] == old[k]
}

/// Whether one of `parts` has the place `k`.
pub open spec fn known(parts: Seq<Range<usize>>, k: int) -> bool {
    exists|i: int| 0 <= i < parts.len() && (#[trigger] parts[i]).start <= k < parts[i].end
}

/// A TIFF being changed in place: what was in it stays where it was, but for what is replaced.
pub struct Patch {
    pub bytes: Vec<u8>,
    /// Where each part of it is that this crate knows of, the header first.
    pub used: Vec<Range<usize>>,
}

impl Patch {
    /// Whether `range` is no other part's: of those known only one meets it, and that is it.
    pub open spec fn alone(self, range: Range<usize>) -> bool {
        &&& forall|i: int| 0 <= i < self.used.len() && meet(#[trigger] self.used[i], range) ==>
            self.used[i] == range
        &&& forall|i: int, j: int| 0 <= i < j < self.used.len() ==>
            !(meet(#[trigger] self.used[i], range) && meet(#[trigger] self.used[j], range))
    }

    /// Whether every part known of `before` but `range` has its bytes still, and is still known.
    pub open spec fn others_kept(self, before: Self, range: Range<usize>) -> bool {
        forall|i: int| 0 <= i < before.used.len() && #[trigger] before.used[i] != range ==>
            kept(before.bytes@, self.bytes@, before.used[i])
                && self.used@.contains(before.used[i])
    }

    pub fn is_alone(&self, range: &Range<usize>) -> (r: bool)
        ensures
            r == self.alone(*range),
    {
        let mut found = false;
        let mut i: usize = 0;
        while i < self.used.len()
            invariant
                i <= self.used.len(),
                forall|j: int| 0 <= j < i && meet(#[trigger] self.used[j], *range) ==>
                    self.used[j] == *range,
                forall|j: int, k: int| 0 <= j < k < i ==>
                    !(meet(#[trigger] self.used[j], *range) && meet(#[trigger] self.used[k], *range)),
                found <==> exists|j: int| 0 <= j < i && meet(#[trigger] self.used[j], *range),
            decreases self.used.len() - i,
        {
            let (start, end) = (self.used[i].start, self.used[i].end);
            if start < range.end && range.start < end {
                if found || start != range.start || end != range.end {
                    assert(meet(self.used[i as int], *range));
                    return false;
                }
                found = true;
            }
            i += 1;
        }
        true
    }

    /// Zeros what was in `range`, if it was there alone.
    pub fn clear(&mut self, range: Range<usize>)
        ensures
            final(self).bytes.len() == old(self).bytes.len(),
            final(self).others_kept(*old(self), range),
            forall|k: int| 0 <= k < old(self).bytes.len() ==> #[trigger] final(self).bytes[k]
                == if old(self).alone(range) && range.start <= k < range.end { 0 } else { old(self).bytes[k] },
    {
        if !self.is_alone(&range) {
            proof {
                assert forall|i: int| 0 <= i < old(self).used.len() implies
                    self.used@.contains(#[trigger] old(self).used[i]) by {
                    assert(self.used@[i] == old(self).used[i]);
                }
            }
            return;
        }
        let mut k = range.start;
        while k < range.end && k < self.bytes.len()
            invariant
                range.start <= k,
                k <= range.end || k == range.start,
                self.used == old(self).used,
                self.bytes.len() == old(self).bytes.len(),
                forall|j: int| 0 <= j < self.bytes.len() ==> #[trigger] self.bytes[j]
                    == if range.start <= j < k { 0 } else { old(self).bytes[j] },
            decreases self.bytes.len() - k,
        {
            self.bytes[k] = 0;
            k += 1;
        }
        let ghost before = self.used@;
        let mut i: usize = 0;
        while i < self.used.len()
            invariant_except_break
                i <= self.used.len(),
                self.used@ == before,
            invariant
                before == old(self).used@,
                self.bytes.len() == old(self).bytes.len(),
                forall|j: int| 0 <= j < self.bytes.len() ==> #[trigger] self.bytes[j]
                    == if range.start <= j < range.end { 0 } else { old(self).bytes[j] },
                old(self).alone(range),
            ensures
                forall|j: int| 0 <= j < before.len() && #[trigger] before[j] != range ==>
                    self.used@.contains(before[j]),
            decreases self.used.len() - i,
        {
            if self.used[i].start == range.start && self.used[i].end == range.end {
                self.used.remove(i);
                proof {
                    assert forall|j: int| 0 <= j < before.len() && #[trigger] before[j] != range
                        implies self.used@.contains(before[j]) by {
                        if j < i {
                            assert(self.used@[j] == before[j]);
                        } else {
                            assert(self.used@[j - 1] == before[j]);
                        }
                    }
                }
                break;
            }
            i += 1;
            proof {
                assert forall|j: int| 0 <= j < before.len() implies
                    self.used@.contains(#[trigger] before[j]) by {
                    assert(self.used@[j] == before[j]);
                }
            }
        }
    }

    /// Adds `data` at the end, at an even place; where that is.
    pub fn append(&mut self, data: &[u8]) -> (at: usize)
        ensures
            at % 2 == 0,
            old(self).bytes.len() <= at <= old(self).bytes.len() + 1,
            final(self).bytes.len() == at + data.len(),
            forall|k: int| 0 <= k < old(self).bytes.len() ==>
                #[trigger] final(self).bytes[k] == old(self).bytes[k],
            final(self).bytes@.subrange(at as int, at + data.len()) == data@,
            final(self).used@ == old(self).used@.push(at..(at + data.len()) as usize),
    {
        if self.bytes.len() % 2 != 0 {
            self.bytes.push(0);
        }
        let at = self.bytes.len();
        self.bytes.extend_from_slice(data);
        proof {
            assert(self.bytes@.subrange(at as int, at + data.len()) =~= data@);
        }
        let end = self.bytes.len();
        self.used.push(at..end);
        at
    }

    /// Puts `data` where the values at `was` were, if they fit and were there alone, and at the end
    /// otherwise; where that is.
    pub fn replace(&mut self, was: Option<Range<usize>>, data: &[u8]) -> (at: usize)
        ensures
            old(self).bytes.len() <= final(self).bytes.len(),
            at + data.len() <= final(self).bytes.len(),
            final(self).bytes@.subrange(at as int, at + data.len()) == data@,
            was matches Some(r) ==> final(self).others_kept(*old(self), r),
            was is None ==> forall|k: int| 0 <= k < old(self).bytes.len() ==>
                #[trigger] final(self).bytes[k] == old(self).bytes[k],
    {
        let Some(range) = was else {
            return self.append(data);
        };
        let at = range.start;
        let fits = at <= range.end && range.end <= self.bytes.len() && data.len() <= range.end - at
            && self.is_alone(&range);
        self.clear(range.start..range.end);
        if !fits {
            let ghost cleared = *self;
            let at = self.append(data);
            proof {
                assert forall|i: int| 0 <= i < old(self).used.len() && #[trigger] old(self).used[i] != range
                    implies self.used@.contains(old(self).used[i]) by {
                    let j = choose|j: int| 0 <= j < cleared.used.len() && cleared.used@[j] == old(self).used[i];
                    assert(self.used@[j] == old(self).used[i]);
                }
            }
            return at;
        }
        let ghost cleared = *self;
        let mut k: usize = 0;
        while k < data.len()
            invariant
                k <= data.len(),
                at + data.len() <= range.end <= self.bytes.len(),
                self.used == cleared.used,
                self.bytes.len() == cleared.bytes.len(),
                forall|j: int| 0 <= j < k ==> self.bytes[at + j] == #[trigger] data[j],
                forall|j: int| 0 <= j < self.bytes.len() && !(at <= j < at + data.len()) ==>
                    #[trigger] self.bytes[j] == cleared.bytes[j],
            decreases data.len() - k,
        {
            self.bytes[at + k] = data[k];
            k += 1;
        }
        self.used.push(at..at + data.len());
        proof {
            assert(self.bytes@.subrange(at as int, at + data.len()) =~= data@);
            assert forall|i: int| 0 <= i < old(self).used.len() && #[trigger] old(self).used[i] != range
                implies self.used@.contains(old(self).used[i])
                    && kept(old(self).bytes@, self.bytes@, old(self).used[i]) by {
                let j = choose|j: int| 0 <= j < cleared.used.len() && cleared.used@[j] == old(self).used[i];
                assert(self.used@[j] == old(self).used[i]);
                assert(!meet(old(self).used[i], range));
            }
        }
        at
    }

    /// Writes `value` as the number of `width` bytes, two or four, at `at`: false if it does not fit
    /// there, and then nothing has changed.
    pub fn write_word(&mut self, at: usize, value: usize, width: usize, little: bool) -> (done: bool)
        ensures
            final(self).used == old(self).used,
            final(self).bytes.len() == old(self).bytes.len(),
            forall|k: int| 0 <= k < old(self).bytes.len() && !(done && at <= k < at + width) ==>
                #[trigger] final(self).bytes[k] == old(self).bytes[k],
            done ==> at + width <= old(self).bytes.len()
                && word_value(final(self).bytes@, at as int, width as int, little) == value,
    {
        let len = self.bytes.len();
        if at > len || width > len - at {
            return false;
        }
        proof {
            reveal_with_fuel(word_value, 5);
        }
        if width == 2 && value <= 0xFFFF {
            let (high, low) = ((value / 256) as u8, (value % 256) as u8);
            self.bytes[at] = if little { low } else { high };
            self.bytes[at + 1] = if little { high } else { low };
            true
        } else if width == 4 && value <= 0xFFFF_FFFF {
            let (top, rest) = (value / 0x1_0000, value % 0x1_0000);
            let (a, b) = ((top / 256) as u8, (top % 256) as u8);
            let (c, d) = ((rest / 256) as u8, (rest % 256) as u8);
            self.bytes[at] = if little { d } else { a };
            self.bytes[at + 1] = if little { c } else { b };
            self.bytes[at + 2] = if little { b } else { c };
            self.bytes[at + 3] = if little { a } else { d };
            true
        } else {
            false
        }
    }

    /// Takes entry `i` out of the `n` of the directory at `at`: those after it move up, and the
    /// offset of the next directory with them. Its count is still to be changed. False if it has no
    /// such entry or does not lie in the file, and then nothing has changed.
    pub fn close_up(&mut self, at: usize, n: usize, i: usize) -> (done: bool)
        ensures
            final(self).used == old(self).used,
            final(self).bytes.len() == old(self).bytes.len(),
            done ==> i < n && at + 2 + n * 12 + 4 <= old(self).bytes.len(),
            forall|k: int| 0 <= k < old(self).bytes.len() ==> #[trigger] final(self).bytes[k]
                == if !done || k < at + 2 + i * 12 || k >= at + 2 + n * 12 + 4 {
                    old(self).bytes[k]
                } else if k < at + 2 + n * 12 + 4 - 12 {
                    old(self).bytes[k + 12]
                } else {
                    0
                },
    {
        let len = self.bytes.len();
        if i >= n || n > 0xFFFF || len < 6 + n * 12 || at > len - (6 + n * 12) {
            return false;
        }
        let (from, end) = (at + 2 + i * 12, at + 6 + n * 12);
        let mut k = from;
        while k < end
            invariant
                from <= k <= end <= self.bytes.len(),
                from + 16 <= end,
                self.used == old(self).used,
                self.bytes.len() == old(self).bytes.len(),
                forall|j: int| 0 <= j < self.bytes.len() ==> #[trigger] self.bytes[j]
                    == if j < from || j >= k {
                        old(self).bytes[j]
                    } else if j < end - 12 {
                        old(self).bytes[j + 12]
                    } else {
                        0
                    },
            decreases end - k,
        {
            self.bytes[k] = if k < end - 12 { self.bytes[k + 12] } else { 0 };
            k += 1;
        }
        true
    }

    /// Zeros every byte that is in none of `parts`, which are in the order they start in and are
    /// then all that is known: false if they are not in order, and then nothing has changed.
    pub fn keep_only(&mut self, parts: Vec<Range<usize>>) -> (done: bool)
        ensures
            !done ==> *final(self) == *old(self),
            done ==> final(self).used == parts,
            final(self).bytes.len() == old(self).bytes.len(),
            done ==> forall|k: int| 0 <= k < old(self).bytes.len() ==> #[trigger] final(self).bytes[k]
                == if known(parts@, k) { old(self).bytes[k] } else { 0 },
    {
        let mut i: usize = 1;
        while i < parts.len()
            invariant
                1 <= i,
                *self == *old(self),
                forall|j: int, l: int| 0 <= j <= l < i && l < parts.len() ==>
                    (#[trigger] parts[j]).start <= (#[trigger] parts[l]).start,
            decreases parts.len() - i,
        {
            if parts[i].start < parts[i - 1].start {
                return false;
            }
            i += 1;
        }
        let len = self.bytes.len();
        // Everything before `at` is done, and no part before the `i`th reaches past it.
        let mut at: usize = 0;
        i = 0;
        while at < len
            invariant
                i <= parts.len(),
                at <= len,
                len == self.bytes.len(),
                len == old(self).bytes.len(),
                forall|j: int, l: int| 0 <= j <= l < parts.len() ==>
                    (#[trigger] parts[j]).start <= (#[trigger] parts[l]).start,
                forall|j: int| 0 <= j < i ==> (#[trigger] parts[j]).end <= at || at == len,
                forall|k: int| at <= k < len ==> #[trigger] self.bytes[k] == old(self).bytes[k],
                forall|k: int| 0 <= k < at ==> #[trigger] self.bytes[k]
                    == if known(parts@, k) { old(self).bytes[k] } else { 0 },
            decreases (len - at) + (parts.len() - i),
        {
            if i < parts.len() && parts[i].start <= at {
                let end = if parts[i].end < len { parts[i].end } else { len };
                if at < end {
                    assert forall|k: int| at <= k < end implies known(parts@, k) by {
                        assert(parts[i as int].start <= k < parts[i as int].end);
                    }
                    at = end;
                }
                i += 1;
            } else {
                assert(!known(parts@, at as int));
                self.bytes[at] = 0;
                at += 1;
            }
        }
        self.used = parts;
        true
    }
}

} // verus!
