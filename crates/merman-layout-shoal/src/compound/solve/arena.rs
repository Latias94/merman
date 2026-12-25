use super::Frame;
use crate::work::{LayoutResult, Work};
use crate::{LayoutError, WorkError};
use std::num::NonZeroU64;

/// The generation lets an assembled drawing keep a frame identity after its slot is recycled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::compound) struct FrameId(NonZeroU64);

impl FrameId {
    fn index(self) -> usize {
        self.0.get() as u32 as usize
    }
}

#[allow(clippy::large_enum_variant)]
enum Slot {
    Open(Option<u32>),
    Occupied {
        id: FrameId,
        frame: Frame,
        memoized: bool,
    },
}

#[derive(Default)]
pub(in crate::compound) struct FrameArena {
    slots: Vec<Slot>,
    free: Option<u32>,
    generation: u32,
}

impl FrameArena {
    pub(in crate::compound) fn insert(
        &mut self,
        frame: Frame,
        work: &mut Work<'_>,
    ) -> LayoutResult<FrameId> {
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(WorkError::ArithmeticOverflow)?;
        let index = match self.free {
            Some(index) => index,
            None => u32::try_from(self.slots.len()).map_err(|_| WorkError::ArithmeticOverflow)?,
        };
        let id =
            FrameId(NonZeroU64::new((u64::from(generation) << 32) | u64::from(index)).unwrap());
        let occupied = Slot::Occupied {
            id,
            frame,
            memoized: false,
        };
        if self.free.is_some() {
            work.charge(1)?;
            let slot = &mut self.slots[id.index()];
            let Slot::Open(next) = slot else {
                unreachable!("free frame slot is occupied")
            };
            self.free = *next;
            *slot = occupied;
        } else {
            let moved = if self.slots.len() == self.slots.capacity() {
                self.slots.len()
            } else {
                0
            };
            work.charge(moved.checked_add(1).ok_or(WorkError::ArithmeticOverflow)?)?;
            self.slots
                .try_reserve(1)
                .map_err(|_| LayoutError::AllocationLimit)?;
            self.slots.push(occupied);
        }
        self.generation = generation;
        Ok(id)
    }

    pub(in crate::compound) fn get(&self, id: FrameId) -> &Frame {
        match &self.slots[id.index()] {
            Slot::Occupied {
                id: live, frame, ..
            } if *live == id => frame,
            _ => panic!("frame handle is no longer live"),
        }
    }

    pub(super) fn mark_memoized(&mut self, id: FrameId) {
        let Slot::Occupied { memoized, .. } = &mut self.slots[id.index()] else {
            unreachable!("cannot memoize an open slot")
        };
        *memoized = true;
    }

    pub(super) fn release(&mut self, id: FrameId) {
        debug_assert!(
            matches!(self.slots[id.index()], Slot::Occupied { id: live, .. } if live == id)
        );
        self.slots[id.index()] = Slot::Open(self.free);
        self.free = Some(id.index() as u32);
    }

    /// Called after assembly (or a failed pass). Only the memo still needs live frames.
    pub(in crate::compound) fn release_transient(&mut self, levels: &[Option<FrameId>]) {
        for &id in levels.iter().flatten() {
            if matches!(
                self.slots[id.index()],
                Slot::Occupied {
                    memoized: false,
                    ..
                }
            ) {
                self.release(id);
            }
        }
    }

    pub(in crate::compound) fn view<'a>(&'a self, levels: &'a [Option<FrameId>]) -> FrameView<'a> {
        FrameView {
            arena: self,
            levels,
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::compound) struct FrameView<'a> {
    arena: &'a FrameArena,
    levels: &'a [Option<FrameId>],
}

impl<'a> FrameView<'a> {
    pub(in crate::compound) fn get(self, level: usize) -> Option<&'a Frame> {
        self.levels[level].map(|id| self.arena.get(id))
    }

    pub(in crate::compound) fn iter(self) -> impl Iterator<Item = &'a Frame> {
        self.levels
            .iter()
            .flatten()
            .map(move |&id| self.arena.get(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compound::solve::{LevelMemo, MAX_MEMO_PER_LEVEL};
    use crate::{NoopWorkControl, Size, WorkControl};

    fn frame(width: usize) -> Frame {
        Frame {
            bounds: Size {
                width: width as f64,
                height: 1.0,
            },
            items: Vec::new(),
            item_ranks: Vec::new(),
            title: None,
            legs: Vec::new(),
            ports: Vec::new(),
            stats: Default::default(),
            lane_shells: Vec::new(),
            editor_choice: false,
        }
    }

    #[test]
    fn memo_eviction_and_transient_release_recycle_slots_without_reusing_identity() {
        let mut memo = LevelMemo::new(1).unwrap();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let first = memo
            .insert(0, vec![0], frame(0), usize::MAX, false, &mut work)
            .unwrap();
        for key in 1..=MAX_MEMO_PER_LEVEL {
            memo.insert(
                0,
                vec![key as u64],
                frame(key),
                usize::MAX,
                false,
                &mut work,
            )
            .unwrap();
        }
        assert_eq!(memo.get(0, &[0], usize::MAX, &mut work).unwrap(), None);
        let retained = memo.get(0, &[1], usize::MAX, &mut work).unwrap().unwrap();
        let transient = memo.arena.insert(frame(10), &mut work).unwrap();
        assert_eq!(first.index(), transient.index());
        assert_ne!(first, transient);

        memo.arena
            .release_transient(&[Some(retained), Some(transient)]);
        assert_eq!(
            memo.get(0, &[1], usize::MAX, &mut work).unwrap(),
            Some(retained)
        );
        assert_eq!(memo.arena.get(retained).bounds.width, 1.0);
        let replacement = memo.arena.insert(frame(11), &mut work).unwrap();
        assert_eq!(replacement.index(), transient.index());
        assert_ne!(replacement, transient);
        assert_eq!(memo.arena.slots.len(), MAX_MEMO_PER_LEVEL + 1);
    }

    #[test]
    fn denied_frame_admission_leaves_the_arena_untouched() {
        struct Denied;
        impl WorkControl for Denied {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }

            fn charge(&mut self, _: u64) -> Result<(), WorkError> {
                Err(WorkError::Interrupted)
            }
        }

        let mut arena = FrameArena::default();
        let mut denied_control = Denied;
        let mut denied = Work::new(&mut denied_control);
        assert_eq!(
            arena.insert(frame(1), &mut denied),
            Err(WorkError::Interrupted.into())
        );
        assert_eq!(arena.slots.capacity(), 0);
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let first = arena.insert(frame(1), &mut work).unwrap();
        arena.release(first);
        assert_eq!(
            arena.insert(frame(2), &mut denied),
            Err(WorkError::Interrupted.into())
        );
        let second = arena.insert(frame(3), &mut work).unwrap();
        assert_eq!(first.index(), second.index());
        assert_eq!(arena.get(second).bounds.width, 3.0);
    }
}
