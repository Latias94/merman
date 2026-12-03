//! Arena-backed AVL index with an in-order link per row for allocation-free range scans.

use std::num::NonZeroUsize;
use std::ops::Bound::{self, Excluded, Included, Unbounded};
use std::{cell::Cell, cmp::Ordering};

use super::{Line, Ordinate, OrthoSegment, push};
use crate::work::{LayoutResult, Work};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowId(NonZeroUsize);

impl RowId {
    fn at(index: usize) -> Self {
        Self(NonZeroUsize::new(index + 1).expect("row index fits in usize"))
    }

    fn index(self) -> usize {
        self.0.get() - 1
    }
}

type Link = Option<RowId>;

const LEFT: usize = 0;
const RIGHT: usize = 1;

struct Row {
    fixed: Ordinate,
    line: Line,
    children: [Link; 2],
    next: Link,
    height: u8,
}

impl Row {
    fn new(fixed: Ordinate, line: Line, next: Link) -> Self {
        Self {
            fixed,
            line,
            children: [None; 2],
            next,
            height: 1,
        }
    }
}

#[derive(Default)]
pub(super) struct Lines {
    rows: Vec<Row>,
    root: Link,
    revision: u64,
    starts: [Cell<Option<RangeStart>>; 32],
}

#[derive(Clone, Copy)]
struct RangeStart {
    revision: u64,
    lower: Bound<Ordinate>,
    first: Link,
}

impl Lines {
    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn row(&self, id: RowId) -> &Row {
        &self.rows[id.index()]
    }

    fn row_mut(&mut self, id: RowId) -> &mut Row {
        &mut self.rows[id.index()]
    }

    pub(super) fn push_sorted(&mut self, fixed: Ordinate, line: Line) -> LayoutResult<()> {
        push(&mut self.rows, Row::new(fixed, line, None))
    }

    pub(super) fn finish_sorted(&mut self) {
        let len = self.len();
        self.root = self.build_sorted(0, len, len);
    }

    fn build_sorted(&mut self, start: usize, end: usize, len: usize) -> Link {
        if start == end {
            return None;
        }
        let middle = start + (end - start) / 2;
        let id = RowId::at(middle);
        let left = self.build_sorted(start, middle, len);
        let right = self.build_sorted(middle + 1, end, len);
        let height = 1 + self.height(left).max(self.height(right));
        let row = self.row_mut(id);
        row.children = [left, right];
        row.next = (middle + 1 < len).then(|| RowId::at(middle + 1));
        row.height = height;
        Some(id)
    }

    pub(super) fn get(&self, key: Ordinate, work: &mut Work<'_>) -> LayoutResult<Option<&Line>> {
        Ok(self
            .range((Included(key), Included(key)), work)?
            .next()
            .map(|(_, line)| line))
    }

    fn find(&self, key: Ordinate) -> Link {
        let mut current = self.root;
        while let Some(id) = current {
            let row = self.row(id);
            current = match key.cmp(&row.fixed) {
                Ordering::Equal => return Some(id),
                Ordering::Less => row.children[LEFT],
                Ordering::Greater => row.children[RIGHT],
            };
        }
        None
    }

    pub(super) fn range(
        &self,
        (lower, upper): (Bound<Ordinate>, Bound<Ordinate>),
        work: &mut Work<'_>,
    ) -> LayoutResult<impl Iterator<Item = (Ordinate, &Line)> + use<'_>> {
        let mut first = self.range_start(lower, work)?;
        Ok(std::iter::from_fn(move || {
            let row = self.row(first?);
            let in_range = match upper {
                Included(key) => row.fixed <= key,
                Excluded(key) => row.fixed < key,
                Unbounded => true,
            };
            if !in_range {
                return None;
            }
            first = row.next;
            Some((row.fixed, &row.line))
        }))
    }

    fn range_start(&self, lower: Bound<Ordinate>, work: &mut Work<'_>) -> LayoutResult<Link> {
        if self.root.is_none() {
            return Ok(None);
        }
        // Adjacent grid legs repeatedly start their range scans at the same ordinates.
        // Cache the first row, including misses, for this revision of the index.
        let bits = match lower {
            Included(key) | Excluded(key) => key.0.to_bits(),
            Unbounded => 0,
        };
        let mixed = bits.wrapping_mul(0x9e3779b97f4a7c15);
        let slot = &self.starts[((mixed ^ (mixed >> 32)) >> 59) as usize];
        work.visit(1)?;
        if let Some(entry) = slot.get()
            && entry.revision == self.revision
            && entry.lower == lower
        {
            return Ok(entry.first);
        }
        let mut current = self.root;
        let mut first = None;
        while let Some(id) = current {
            work.visit(1)?;
            let row = self.row(id);
            if lower == Included(row.fixed) {
                first = Some(id);
                break;
            }
            let in_range = match lower {
                Included(key) | Excluded(key) => row.fixed > key,
                Unbounded => true,
            };
            if in_range {
                first = Some(id);
                current = row.children[LEFT];
            } else {
                current = row.children[RIGHT];
            }
        }
        slot.set(Some(RangeStart {
            revision: self.revision,
            lower,
            first,
        }));
        Ok(first)
    }

    pub(super) fn insert(&mut self, leg: OrthoSegment) -> LayoutResult<()> {
        let fixed = Ordinate::new(leg.fixed);
        let previous = self.len();
        self.root = Some(self.insert_at(self.root, [None, None], fixed, leg)?);
        if self.len() != previous {
            self.invalidate_starts();
        }
        Ok(())
    }

    fn invalidate_starts(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        if self.revision == 0 {
            self.starts.fill_with(|| Cell::new(None));
        }
    }

    fn insert_at(
        &mut self,
        root: Link,
        [previous, next]: [Link; 2],
        fixed: Ordinate,
        leg: OrthoSegment,
    ) -> LayoutResult<RowId> {
        let Some(root) = root else {
            let id = RowId::at(self.len());
            push(&mut self.rows, Row::new(fixed, Line::new(leg), next))?;
            if let Some(previous) = previous {
                self.row_mut(previous).next = Some(id);
            }
            return Ok(id);
        };

        let row = self.row(root);
        let (side, neighbors) = match fixed.cmp(&row.fixed) {
            Ordering::Equal => {
                push(&mut self.row_mut(root).line.rest, [leg.min, leg.max])?;
                return Ok(root);
            }
            Ordering::Less => (LEFT, [previous, Some(root)]),
            Ordering::Greater => (RIGHT, [Some(root), next]),
        };
        let child = self.insert_at(row.children[side], neighbors, fixed, leg)?;
        self.row_mut(root).children[side] = Some(child);
        Ok(self.balance(root))
    }

    /// Undo in reverse insertion order so a removed row is always the last arena element.
    pub(super) fn undo_insert(&mut self, key: Ordinate) {
        let id = self.find(key).expect("staged row exists");
        if self.row_mut(id).line.rest.pop().is_some() {
            return;
        }
        debug_assert_eq!(id.index() + 1, self.len());
        let root = self.root.expect("staged row has a root");
        self.root = self.remove_at(root, id, None);
        self.rows.pop();
        self.invalidate_starts();
    }

    fn remove_at(&mut self, root: RowId, removed: RowId, previous: Link) -> Link {
        let [left, right] = self.row(root).children;
        let (side, before) = match self.row(removed).fixed.cmp(&self.row(root).fixed) {
            Ordering::Less => (LEFT, previous),
            Ordering::Greater => (RIGHT, Some(root)),
            Ordering::Equal => {
                let before = left
                    .map(|mut id| {
                        while let Some(next) = self.row(id).children[RIGHT] {
                            id = next;
                        }
                        id
                    })
                    .or(previous);
                if let Some(before) = before {
                    self.row_mut(before).next = self.row(removed).next;
                }
                return match (left, right) {
                    (None, child) | (child, None) => child,
                    (Some(left), Some(right)) => {
                        let (next_right, successor) = self.detach_first(right);
                        self.row_mut(successor).children = [Some(left), next_right];
                        Some(self.balance(successor))
                    }
                };
            }
        };
        let child = self.row(root).children[side].expect("staged row is in subtree");
        let replacement = self.remove_at(child, removed, before);
        self.row_mut(root).children[side] = replacement;
        Some(self.balance(root))
    }

    fn detach_first(&mut self, root: RowId) -> (Link, RowId) {
        let [left, right] = self.row(root).children;
        let Some(left) = left else {
            return (right, root);
        };
        let (replacement, first) = self.detach_first(left);
        self.row_mut(root).children[LEFT] = replacement;
        (Some(self.balance(root)), first)
    }

    fn height(&self, link: Link) -> u8 {
        link.map_or(0, |id| self.row(id).height)
    }

    fn update_height(&mut self, root: RowId) {
        let [left, right] = self.row(root).children;
        self.row_mut(root).height = 1 + self.height(left).max(self.height(right));
    }

    fn balance(&mut self, root: RowId) -> RowId {
        let children = self.row(root).children;
        let [left, right] = children.map(|child| self.height(child));
        let heavy = if left > right + 1 {
            LEFT
        } else if right > left + 1 {
            RIGHT
        } else {
            self.row_mut(root).height = 1 + left.max(right);
            return root;
        };
        let child = children[heavy].expect("heavy subtree exists");
        let branches = self.row(child).children;
        if self.height(branches[1 - heavy]) > self.height(branches[heavy]) {
            let promoted = self.rotate(child, 1 - heavy);
            self.row_mut(root).children[heavy] = Some(promoted);
        }
        self.rotate(root, heavy)
    }

    fn rotate(&mut self, root: RowId, heavy: usize) -> RowId {
        let promoted = self.row(root).children[heavy].expect("rotation child exists");
        self.row_mut(root).children[heavy] = self.row(promoted).children[1 - heavy];
        self.row_mut(promoted).children[1 - heavy] = Some(root);
        self.update_height(root);
        self.update_height(promoted);
        promoted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Axis;
    use crate::work::NoopWorkControl;

    fn check_subtree(lines: &Lines, root: Link, ordered: &mut Vec<f64>) -> u8 {
        let Some(root) = root else {
            return 0;
        };
        let row = lines.row(root);
        let left = check_subtree(lines, row.children[LEFT], ordered);
        ordered.push(row.fixed.0);
        let right = check_subtree(lines, row.children[RIGHT], ordered);
        assert!(left.abs_diff(right) <= 1);
        assert_eq!(row.height, 1 + left.max(right));
        row.height
    }

    #[test]
    fn rotations_and_reverse_insert_rollback_keep_the_tree_and_range_order() {
        const COUNT: u32 = 128;
        let keys = (0..COUNT).map(|slot| f64::from((slot * 73 + 19) % COUNT));
        let mut lines = Lines::default();
        let check = |lines: &Lines, size: usize| {
            let mut expected: Vec<_> = keys.clone().take(size).collect();
            expected.sort_unstable_by(f64::total_cmp);
            assert_eq!(lines.len(), expected.len());
            let mut ordered = Vec::new();
            check_subtree(lines, lines.root, &mut ordered);
            assert_eq!(ordered, expected);
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            let all = lines
                .range((Unbounded, Unbounded), &mut work)
                .unwrap()
                .map(|(key, _)| key.0);
            assert!(all.eq(expected.iter().copied()));
            let range = (Excluded(Ordinate::new(20.0)), Included(Ordinate::new(90.0)));
            for _ in 0..2 {
                let bounded = lines.range(range, &mut work).unwrap().map(|(key, _)| key.0);
                assert!(
                    bounded.eq(expected
                        .iter()
                        .copied()
                        .filter(|&key| key > 20.0 && key <= 90.0))
                );
            }
        };
        for (index, fixed) in keys.clone().enumerate() {
            lines
                .insert(OrthoSegment {
                    axis: Axis::Horizontal,
                    fixed,
                    min: -1.0,
                    max: 1.0,
                })
                .unwrap();
            check(&lines, index + 1);
        }
        let mut removed_internal_row = false;
        for (index, fixed) in keys.clone().enumerate().rev() {
            let key = Ordinate::new(fixed);
            let id = lines.find(key).unwrap();
            removed_internal_row |= lines.row(id).children.iter().all(Option::is_some);
            lines.undo_insert(key);
            check(&lines, index);
        }
        assert!(removed_internal_row);
    }
}
