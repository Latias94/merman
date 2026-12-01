//! Deterministic open-addressed set for canonical `(a, b)` edge pairs with `a < b`.

use crate::WorkError;
use crate::work::{LayoutResult, Work, filled};

/// Deterministic open-addressed storage. A zero key denotes an unoccupied slot, and
/// the load limit leaves free slots even immediately before growing.
struct PairTable<T> {
    slots: Vec<(u64, T)>,
    len: usize,
}

#[inline]
fn pair_hash(mut key: u64) -> usize {
    key ^= key >> 30;
    key = key.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    key ^= key >> 27;
    key = key.wrapping_mul(0x94d0_49bb_1331_11eb);
    key ^= key >> 31;
    key as usize
}

impl<T: Copy + Default> PairTable<T> {
    fn new() -> Self {
        Self {
            slots: Vec::new(),
            len: 0,
        }
    }

    #[inline]
    fn find_slot(slots: &[(u64, T)], key: u64, work: &mut Work<'_>) -> LayoutResult<usize> {
        let mask = slots.len() - 1;
        let mut index = pair_hash(key) & mask;
        let mut probes = 0;
        loop {
            let slot = slots[index].0;
            probes += 1;
            if slot == 0 || slot == key {
                work.visit(probes)?;
                return Ok(index);
            }
            // Bound each unmetered batch, even when many keys share a bucket.
            if probes == 8 {
                work.visit(probes)?;
                probes = 0;
            }
            index = (index + 1) & mask;
        }
    }

    #[cfg(test)]
    #[inline]
    fn get(&self, key: u64, work: &mut Work<'_>) -> LayoutResult<Option<T>> {
        if self.slots.is_empty() {
            return Ok(None);
        }
        let (slot, value) = self.slots[Self::find_slot(&self.slots, key, work)?];
        Ok((slot == key).then_some(value))
    }

    fn insert(
        &mut self,
        key: u64,
        value: T,
        initial_cap: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let cap = self.slots.len();
        if cap != 0 {
            let index = Self::find_slot(&self.slots, key, work)?;
            if self.slots[index].0 == key {
                self.slots[index].1 = value;
                return Ok(false);
            }
            // 68.75% of the power-of-two capacity.
            if self.len < (cap >> 1) + (cap >> 3) + (cap >> 4) {
                self.slots[index] = (key, value);
                self.len += 1;
                return Ok(true);
            }
        }
        self.grow(initial_cap, work)?;
        let index = Self::find_slot(&self.slots, key, work)?;
        self.slots[index] = (key, value);
        self.len += 1;
        Ok(true)
    }

    fn grow(&mut self, initial_cap: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        let new_cap = if self.slots.is_empty() {
            initial_cap
        } else {
            self.slots
                .len()
                .checked_mul(2)
                .ok_or(WorkError::ArithmeticOverflow)?
        };
        work.charge(new_cap)?;
        let mut next = filled(new_cap, (0, T::default()))?;
        for &(key, value) in &self.slots {
            work.visit(1)?;
            if key != 0 {
                let index = Self::find_slot(&next, key, work)?;
                next[index] = (key, value);
            }
        }
        self.slots = next;
        Ok(())
    }
}

/// Compact set for canonical `(a, b)` edge pairs with `a < b`.
pub(super) struct PairSet(PairTable<()>);

impl PairSet {
    pub(super) fn new() -> Self {
        Self(PairTable::new())
    }

    #[inline]
    pub(super) fn len(&self) -> usize {
        self.0.len
    }

    #[inline]
    fn encode((a, b): (u32, u32)) -> u64 {
        debug_assert!(a < b);
        (u64::from(a) << 32) | u64::from(b)
    }

    #[cfg(test)]
    #[inline]
    pub(super) fn contains(&self, pair: (u32, u32), work: &mut Work<'_>) -> LayoutResult<bool> {
        Ok(self.0.get(Self::encode(pair), work)?.is_some())
    }

    pub(super) fn insert(&mut self, pair: (u32, u32), work: &mut Work<'_>) -> LayoutResult<bool> {
        self.0.insert(Self::encode(pair), (), 64, work)
    }

    #[cfg(test)]
    pub(super) fn to_btree_set(&self) -> std::collections::BTreeSet<(u32, u32)> {
        self.0
            .slots
            .iter()
            .map(|&(key, ())| key)
            .filter(|&key| key != 0)
            .map(|key| ((key >> 32) as u32, key as u32))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;

    #[test]
    fn pair_set_inserts_deduplicates_and_grows() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut set = PairSet::new();
        for a in 0..16_u32 {
            for b in (a + 1)..16_u32 {
                assert!(set.insert((a, b), &mut work).unwrap());
                assert!(!set.insert((a, b), &mut work).unwrap());
                assert!(set.contains((a, b), &mut work).unwrap());
            }
        }
        assert_eq!(set.len(), 120);
        assert_eq!(set.to_btree_set().len(), 120);
    }
}
