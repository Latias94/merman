use crate::work::{LayoutResult, Work, push};

const BUCKETS: usize = u128::BITS as usize;
const BUCKET_SHIFT: u32 = f64::MANTISSA_DIGITS - BUCKETS.ilog2() - 1;
type Priority = (u64, u64, usize);

struct Entry {
    key: Priority,
    child: Option<usize>,
    sibling: Option<usize>,
}

/// Pairing heaps partitioned by the primary priority key.
pub(super) struct PriorityQueue {
    entries: Vec<Entry>,
    roots: [usize; BUCKETS],
    occupied: u128,
    free: Option<usize>,
    base: u64,
}

impl Default for PriorityQueue {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            roots: [0; BUCKETS],
            occupied: 0,
            free: None,
            base: 0,
        }
    }
}

impl PriorityQueue {
    pub(super) fn reset(&mut self, base: u64) {
        self.entries.clear();
        self.occupied = 0;
        self.free = None;
        self.base = base;
    }

    pub(super) fn push(&mut self, key: Priority, work: &mut Work<'_>) -> LayoutResult<()> {
        work.visit(1)?;
        let entry = Entry {
            key,
            child: None,
            sibling: None,
        };
        let index = if let Some(index) = self.free {
            self.free = self.entries[index].sibling;
            self.entries[index] = entry;
            index
        } else {
            let index = self.entries.len();
            push(&mut self.entries, entry)?;
            index
        };
        // The shift splits a doubling of the estimate into BUCKETS bands.
        // Saturation keeps the bucket index monotone in the original key.
        // The heap within each band compares all three fields of the key.
        let bucket =
            ((key.0.saturating_sub(self.base) >> BUCKET_SHIFT).min((BUCKETS - 1) as u64)) as usize;
        let mask = 1 << bucket;
        let root = (self.occupied & mask != 0).then_some(self.roots[bucket]);
        self.roots[bucket] = self.meld(root, index, work)?;
        self.occupied |= mask;
        Ok(())
    }

    pub(super) fn pop(&mut self, work: &mut Work<'_>) -> LayoutResult<Option<Priority>> {
        if self.occupied == 0 {
            return Ok(None);
        }
        work.visit(1)?;
        let bucket = self.occupied.trailing_zeros() as usize;
        let winner = self.roots[bucket];
        // Merge adjacent children, then fold the resulting heaps from right to left.
        let mut next = self.entries[winner].child;
        let mut pairs = None;
        while let Some(left) = next {
            let merged = if let Some(right) = self.entries[left].sibling {
                next = self.entries[right].sibling;
                self.meld(Some(left), right, work)?
            } else {
                next = None;
                left
            };
            self.entries[merged].sibling = pairs;
            pairs = Some(merged);
        }
        let mut root = None;
        while let Some(pair) = pairs {
            pairs = self.entries[pair].sibling;
            root = Some(self.meld(root, pair, work)?);
        }
        if let Some(root) = root {
            self.roots[bucket] = root;
        } else {
            self.occupied &= !(1 << bucket);
        }
        self.entries[winner].sibling = self.free;
        self.free = Some(winner);
        Ok(Some(self.entries[winner].key))
    }

    fn meld(
        &mut self,
        first: Option<usize>,
        second: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<usize> {
        let Some(first) = first else {
            return Ok(second);
        };
        work.visit(1)?;
        let (low, high) = if self.entries[first].key <= self.entries[second].key {
            (first, second)
        } else {
            (second, first)
        };
        self.entries[high].sibling = self.entries[low].child;
        self.entries[low].child = Some(high);
        Ok(low)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;
    use std::{cmp::Reverse, collections::BinaryHeap};

    #[test]
    fn exact_keys_remain_ordered_during_interleaved_pushes_and_pops() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut queue = PriorityQueue::default();
        let base = 250.0_f64.to_bits();
        queue.reset(base);
        let mut reference = BinaryHeap::new();
        for i in 0usize..700 {
            let boundary = base + ((i % BUCKETS) as u64 * (1 << BUCKET_SHIFT));
            let estimate = match i % 7 {
                0 => f64::INFINITY.to_bits(),
                1 => base,
                2 => boundary - 1,
                3 => boundary,
                4 => boundary + 1,
                _ => (((i * 113) % 900) as f64).to_bits(),
            };
            let key = (estimate, ((i % 31) as f64).to_bits(), i % 61);
            queue.push(key, &mut work).unwrap();
            reference.push(Reverse(key));
            if i % 3 == 0 {
                assert_eq!(queue.pop(&mut work).unwrap().map(Reverse), reference.pop());
            }
        }
        while let Some(expected) = reference.pop() {
            assert_eq!(queue.pop(&mut work).unwrap().map(Reverse), Some(expected));
        }
        assert_eq!(queue.pop(&mut work).unwrap(), None);
    }
}
