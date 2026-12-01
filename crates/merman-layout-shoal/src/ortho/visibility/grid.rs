//! Intersect only the free runs that actually meet. Adjacent intersections on
//! a run share a link. Storage is linear in the runs and capped vertices.

mod packed;

use super::{Bounds, Obstacles};
use crate::model::{Axis, Point};
use crate::ortho::{OrthoSegment, axis_id, reset, sort};
use crate::work::{LayoutError, LayoutResult, Work, WorkError, push};
use packed::PackedGrid;
use std::{cmp::Ordering, ops::Range};

#[derive(Clone, Copy)]
pub(in crate::ortho) struct Node {
    pub at: Point,
    // Left, right, top, bottom, in drawing coordinates.
    adjacent: [usize; 4],
    pub runs: [usize; 2],
}

impl Node {
    // Neither a vector index nor a packed vertex key can reach this sentinel.
    const NO_VERTEX: usize = usize::MAX;

    fn new(at: Point, runs: [usize; 2], adjacent: [Option<usize>; 4]) -> Self {
        Self {
            at,
            adjacent: adjacent.map(|id| id.unwrap_or(Self::NO_VERTEX)),
            runs,
        }
    }

    pub(in crate::ortho) fn neighbors(self) -> impl Iterator<Item = (usize, usize)> {
        self.adjacent
            .into_iter()
            .enumerate()
            .filter(|&(_, id)| id != Self::NO_VERTEX)
    }

    #[cfg(test)]
    pub(in crate::ortho) fn neighbor_slots(self) -> [Option<usize>; 4] {
        self.adjacent
            .map(|id| (id != Self::NO_VERTEX).then_some(id))
    }
}

struct Crossing {
    at: Point,
    runs: [usize; 2],
}

pub(in crate::ortho) struct GridQuery<'a> {
    pub bounds: Bounds,
    pub guarded: bool,
    pub anchors: [Point; 2],
    pub rays: &'a mut [OrthoSegment],
    pub cap: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ortho) enum GridBuild {
    Ready([usize; 2]),
    MissingTerminal,
    ExceedsCap,
}

impl GridBuild {
    fn from_terminals(terminals: [Option<usize>; 2]) -> Self {
        match terminals {
            [Some(source), Some(target)] => Self::Ready([source, target]),
            _ => Self::MissingTerminal,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EventKind {
    Start,
    Vertical,
    End,
}

#[derive(Clone, Copy)]
struct Event {
    x: f64,
    kind: EventKind,
    line: usize,
}

impl Event {
    fn order(&self, other: &Self) -> Ordering {
        self.x
            .total_cmp(&other.x)
            .then_with(|| self.kind.cmp(&other.kind))
            .then_with(|| self.line.cmp(&other.line))
    }

    fn append(events: &mut Vec<Self>, line: usize, segment: OrthoSegment) -> LayoutResult<()> {
        if segment.axis == Axis::Horizontal {
            for (x, kind) in [
                (segment.min, EventKind::Start),
                (segment.max, EventKind::End),
            ] {
                push(events, Self { x, kind, line })?;
            }
            Ok(())
        } else {
            push(
                events,
                Self {
                    x: segment.fixed,
                    kind: EventKind::Vertical,
                    line,
                },
            )
        }
    }
}

#[derive(Default, Eq, PartialEq)]
enum CrossingCache {
    #[default]
    Empty,
    Ready,
    ExceedsCap,
}

#[derive(Default)]
pub(in crate::ortho) struct Grid {
    pub nodes: Vec<Node>,
    scope: Option<(Bounds, bool, usize)>,
    scoped_lines: Vec<OrthoSegment>,
    scoped_events: Vec<Event>,
    // A reused scope only has to test intersections involving a terminal ray.
    scoped_crossings: Vec<usize>,
    scoped_spans: Vec<Range<usize>>,
    crossing_cache: CrossingCache,
    // Maps a cached run to its current sweep index. A ray can extend the run.
    scoped_ids: Vec<Option<usize>>,
    pub lines: Vec<OrthoSegment>,
    origins: Vec<Option<usize>>,
    ray_horizontals: Vec<usize>,
    blocked: Vec<[f64; 2]>,
    ray_events: Vec<Event>,
    tails: Vec<Option<usize>>,
    active: ActiveRuns,
    packed: PackedGrid,
}

impl Grid {
    pub(in crate::ortho) fn build(
        &mut self,
        corridors: &[OrthoSegment],
        obstacles: &Obstacles,
        query: GridQuery<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<GridBuild> {
        self.nodes.clear();
        self.packed.active = false;
        let scope = (query.bounds, query.guarded, query.cap);
        let repeated = self.scope == Some(scope);
        if !repeated {
            self.prepare_scope(corridors, obstacles, scope, work)?;
        }
        if self.crossing_cache == CrossingCache::ExceedsCap {
            return Ok(GridBuild::ExceedsCap);
        }
        let unchanged = self.merge_rays(query.rays, work)?;
        let horizontal = self
            .lines
            .partition_point(|line| line.axis == Axis::Horizontal);
        if self.can_pack(horizontal, query.rays.len(), query.cap) {
            return self.build_packed(horizontal, query.anchors, query.cap, work);
        }
        self.build_swept(horizontal, query, repeated && unchanged, work)
    }

    fn build_swept(
        &mut self,
        horizontal: usize,
        query: GridQuery<'_>,
        reuse_crossings: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<GridBuild> {
        reset(&mut self.tails, horizontal, None, work)?;
        if reuse_crossings {
            if self.crossing_cache == CrossingCache::Empty {
                self.prepare_crossings(query.cap, work)?;
            }
            if self.crossing_cache == CrossingCache::ExceedsCap {
                return Ok(GridBuild::ExceedsCap);
            }
            return self.build_cached(horizontal, query.anchors, query.cap, work);
        }
        sort(&mut self.ray_events, Event::order, work)?;
        self.active.reset(horizontal, work)?;
        let mut terminals = [None; 2];
        let horizontals = &self.lines[..horizontal];
        let mut scoped = self.scoped_events.iter().copied();
        let mut rays = self.ray_events.iter().copied().peekable();
        let mut next_scoped = None;
        loop {
            while next_scoped.is_none() {
                let Some(event) = scoped.next() else {
                    break;
                };
                if let Some(line) = self.scoped_ids[event.line] {
                    next_scoped = Some(Event { line, ..event });
                } else {
                    work.visit(1)?;
                }
            }
            let next = if rays
                .peek()
                .is_some_and(|ray| next_scoped.is_none_or(|event| ray.order(&event).is_lt()))
            {
                rays.next()
            } else {
                next_scoped.take()
            };
            let Some(event) = next else {
                break;
            };
            work.visit(1)?;
            if event.kind != EventKind::Vertical {
                self.active
                    .set(event.line, event.kind == EventKind::Start, work)?;
                continue;
            }
            let line = self.lines[event.line];
            work.visit(horizontal.checked_ilog2().unwrap_or(0) as usize + 1)?;
            let mut cursor = horizontals.partition_point(|h| h.fixed < line.min);
            let mut above = None;
            while let Some(h) = self.active.next(cursor, work)? {
                let y = horizontals[h].fixed;
                if y > line.max {
                    break;
                }
                if !Self::connect(
                    &mut self.nodes,
                    &mut self.tails[h],
                    &mut above,
                    Crossing {
                        at: Point { x: event.x, y },
                        runs: [h, event.line],
                    },
                    &mut terminals,
                    query.anchors,
                    query.cap,
                )? {
                    return Ok(GridBuild::ExceedsCap);
                }
                cursor = h + 1;
            }
        }
        Ok(GridBuild::from_terminals(terminals))
    }

    pub(in crate::ortho) fn node_index(&self, key: usize) -> usize {
        if self.packed.active {
            PackedGrid::ordinal(key)
        } else {
            key
        }
    }

    pub(in crate::ortho) fn len(&self) -> usize {
        if self.packed.active {
            self.packed.count
        } else {
            self.nodes.len()
        }
    }

    pub(in crate::ortho) fn node(&self, key: usize) -> Node {
        if self.packed.active {
            self.packed.vertex(self, key, false)
        } else {
            self.nodes[key]
        }
    }

    pub(in crate::ortho) fn expand(&self, key: usize, work: &mut Work<'_>) -> LayoutResult<Node> {
        if self.packed.active {
            // Materialize a neighborhood only when the search settles its vertex.
            work.visit(1)?;
            Ok(self.packed.vertex(self, key, true))
        } else {
            Ok(self.nodes[key])
        }
    }

    fn build_cached(
        &mut self,
        horizontal: usize,
        anchors: [Point; 2],
        cap: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<GridBuild> {
        let mut terminals = [None; 2];
        let horizontals = &self.lines[..horizontal];
        for (v, line) in self.lines.iter().enumerate().skip(horizontal) {
            work.visit(1)?;
            let mut above = None;
            let mut connect = |h: usize| {
                Self::connect(
                    &mut self.nodes,
                    &mut self.tails[h],
                    &mut above,
                    Crossing {
                        at: Point {
                            x: line.fixed,
                            y: horizontals[h].fixed,
                        },
                        runs: [h, v],
                    },
                    &mut terminals,
                    anchors,
                    cap,
                )
            };
            let crosses = |h: usize| {
                let h = horizontals[h];
                // Match the x event order of the sweep, including signed zero.
                !line.fixed.total_cmp(&h.min).is_lt()
                    && !line.fixed.total_cmp(&h.max).is_gt()
                    && (line.min..=line.max).contains(&h.fixed)
            };
            if let Some(original) = self.origins[v] {
                let mut cached = self.scoped_crossings[self.scoped_spans[original].clone()]
                    .iter()
                    .map(|&h| self.scoped_ids[h].expect("unchanged cached horizontal"))
                    .peekable();
                for &h in &self.ray_horizontals {
                    work.visit(1)?;
                    if !crosses(h) {
                        continue;
                    }
                    while cached.peek().is_some_and(|&old| old < h) {
                        work.visit(1)?;
                        if !connect(cached.next().expect("peeked crossing"))? {
                            return Ok(GridBuild::ExceedsCap);
                        }
                    }
                    if !connect(h)? {
                        return Ok(GridBuild::ExceedsCap);
                    }
                }
                for h in cached {
                    work.visit(1)?;
                    if !connect(h)? {
                        return Ok(GridBuild::ExceedsCap);
                    }
                }
            } else {
                work.visit(horizontal.checked_ilog2().unwrap_or(0) as usize + 1)?;
                let first = horizontals.partition_point(|h| h.fixed < line.min);
                for (h, _) in horizontals
                    .iter()
                    .enumerate()
                    .skip(first)
                    .take_while(|(_, h)| h.fixed <= line.max)
                {
                    work.visit(1)?;
                    if crosses(h) && !connect(h)? {
                        return Ok(GridBuild::ExceedsCap);
                    }
                }
            }
        }
        Ok(GridBuild::from_terminals(terminals))
    }

    fn connect(
        nodes: &mut Vec<Node>,
        tail: &mut Option<usize>,
        above: &mut Option<usize>,
        Crossing { at, runs }: Crossing,
        terminals: &mut [Option<usize>; 2],
        anchors: [Point; 2],
        cap: usize,
    ) -> LayoutResult<bool> {
        if nodes.len() == cap {
            return Ok(false);
        }
        let id = nodes.len();
        if id == nodes.capacity() {
            nodes
                .try_reserve(1)
                .map_err(|_| LayoutError::AllocationLimit)?;
        }
        let left = tail.replace(id);
        nodes.push(Node::new(at, runs, [left, None, *above, None]));
        if let Some(left) = left {
            nodes[left].adjacent[1] = id;
        }
        if let Some(top) = above.replace(id) {
            nodes[top].adjacent[3] = id;
        }
        for (i, anchor) in anchors.into_iter().enumerate() {
            if at == anchor {
                terminals[i] = Some(id);
            }
        }
        Ok(true)
    }

    fn merge_rays(&mut self, rays: &mut [OrthoSegment], work: &mut Work<'_>) -> LayoutResult<bool> {
        sort(rays, line_order, work)?;
        self.lines.clear();
        self.origins.clear();
        self.ray_horizontals.clear();
        self.ray_events.clear();
        let max_lines = self
            .scoped_lines
            .len()
            .checked_add(rays.len())
            .ok_or(WorkError::ArithmeticOverflow)?;
        reset(&mut self.scoped_ids, self.scoped_lines.len(), None, work)?;
        self.lines
            .try_reserve(max_lines)
            .map_err(|_| LayoutError::AllocationLimit)?;
        self.origins
            .try_reserve(max_lines)
            .map_err(|_| LayoutError::AllocationLimit)?;

        let mut scoped = self.scoped_lines.iter().copied().enumerate().peekable();
        let mut rays = rays.iter().copied().peekable();
        let mut runs = std::iter::from_fn(|| {
            if rays.peek().is_some_and(|ray| {
                scoped
                    .peek()
                    .is_none_or(|(_, line)| line_order(ray, line).is_lt())
            }) {
                rays.next().map(|line| (line, None))
            } else {
                scoped.next().map(|(id, line)| (line, Some(id)))
            }
        })
        .peekable();
        let mut unchanged = true;
        while let Some((mut line, mut scoped)) = runs.next() {
            work.visit(1)?;
            while let Some(&(next, next_scoped)) = runs.peek() {
                if !join(&mut line, next) {
                    break;
                }
                runs.next();
                if next_scoped.is_some() {
                    unchanged &= scoped.is_none();
                    scoped = scoped.or(next_scoped);
                }
                work.visit(1)?;
            }
            if scoped.is_some_and(|id| !line_order(&line, &self.scoped_lines[id]).is_eq()) {
                unchanged = false;
                scoped = None;
            }
            let id = self.lines.len();
            self.lines.push(line);
            self.origins.push(scoped);
            // Unchanged runs retain their relative order in the cached events. A run
            // joined to any ray replaces all of its old events with at most two new ones.
            if let Some(scoped) = scoped {
                self.scoped_ids[scoped] = Some(id);
            } else {
                Event::append(&mut self.ray_events, id, line)?;
                if line.axis == Axis::Horizontal {
                    push(&mut self.ray_horizontals, id)?;
                }
            }
        }
        Ok(unchanged)
    }

    fn prepare_scope(
        &mut self,
        corridors: &[OrthoSegment],
        obstacles: &Obstacles,
        (bounds, guarded, cap): (Bounds, bool, usize),
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        self.scope = None;
        self.packed.clear_scope();
        self.crossing_cache = CrossingCache::Empty;
        self.scoped_lines.clear();
        for &line in corridors {
            work.visit(1)?;
            let (along, across) = bounds.project(line.axis);
            let min = line.min.max(along[0]);
            let max = line.max.min(along[1]);
            if across[0] <= line.fixed && line.fixed <= across[1] && min < max {
                push(&mut self.scoped_lines, OrthoSegment { min, max, ..line })?;
            }
        }
        self.frame(obstacles, bounds, guarded, work)?;
        merge(&mut self.scoped_lines, work)?;
        self.scoped_events.clear();
        for (id, &line) in self.scoped_lines.iter().enumerate() {
            work.visit(1)?;
            Event::append(&mut self.scoped_events, id, line)?;
        }
        sort(&mut self.scoped_events, Event::order, work)?;
        work.charge(0)?;
        self.scope = Some((bounds, guarded, cap));
        Ok(())
    }

    fn prepare_crossings(&mut self, cap: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        let horizontal = self
            .scoped_lines
            .partition_point(|line| line.axis == Axis::Horizontal);
        let lines = &self.scoped_lines[..horizontal];
        reset(&mut self.scoped_spans, self.scoped_lines.len(), 0..0, work)?;
        self.scoped_crossings.clear();
        self.active.reset(horizontal, work)?;
        for event in &self.scoped_events {
            work.visit(1)?;
            if event.kind != EventKind::Vertical {
                self.active
                    .set(event.line, event.kind == EventKind::Start, work)?;
                continue;
            }
            let v = self.scoped_lines[event.line];
            let start = self.scoped_crossings.len();
            work.visit(horizontal.checked_ilog2().unwrap_or(0) as usize + 1)?;
            let mut first = lines.partition_point(|h| h.fixed < v.min);
            while let Some(h) = self.active.next(first, work)? {
                if lines[h].fixed > v.max {
                    break;
                }
                if self.scoped_crossings.len() == cap {
                    work.finish()?;
                    self.crossing_cache = CrossingCache::ExceedsCap;
                    return Ok(());
                }
                push(&mut self.scoped_crossings, h)?;
                first = h + 1;
            }
            self.scoped_spans[event.line] = start..self.scoped_crossings.len();
        }
        work.finish()?;
        self.crossing_cache = CrossingCache::Ready;
        Ok(())
    }

    fn frame(
        &mut self,
        obstacles: &Obstacles,
        bounds: Bounds,
        guarded: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let ([min, max], across) = bounds.project(axis);
            for fixed in across {
                self.blocked.clear();
                if guarded {
                    for &r in &obstacles.rects {
                        work.visit(1)?;
                        let ([a, b], [lo, hi]) = r.project(axis);
                        if lo < fixed && fixed < hi && a < max && min < b {
                            push(&mut self.blocked, [a, b])?;
                        }
                    }
                    sort(&mut self.blocked, |a, b| a[0].total_cmp(&b[0]), work)?;
                }
                let mut start = min;
                for [a, b] in self.blocked.iter().copied().chain([[max, max]]) {
                    work.visit(1)?;
                    if start < a {
                        push(
                            &mut self.scoped_lines,
                            OrthoSegment {
                                axis,
                                fixed,
                                min: start,
                                max: a,
                            },
                        )?;
                    }
                    start = start.max(b);
                }
            }
        }
        Ok(())
    }
}

fn line_order(a: &OrthoSegment, b: &OrthoSegment) -> Ordering {
    axis_id(a.axis)
        .cmp(&axis_id(b.axis))
        .then_with(|| a.fixed.total_cmp(&b.fixed))
        .then_with(|| a.min.total_cmp(&b.min))
        .then_with(|| a.max.total_cmp(&b.max))
}

fn join(line: &mut OrthoSegment, next: OrthoSegment) -> bool {
    if line.axis == next.axis && line.fixed == next.fixed && next.min <= line.max {
        line.max = line.max.max(next.max);
        true
    } else {
        false
    }
}

fn merge(lines: &mut Vec<OrthoSegment>, work: &mut Work<'_>) -> LayoutResult<()> {
    sort(lines, line_order, work)?;
    let mut written = 0usize;
    for read in 0..lines.len() {
        work.visit(1)?;
        let next = lines[read];
        if let Some(i) = written.checked_sub(1)
            && join(&mut lines[i], next)
        {
            continue;
        }
        lines[written] = next;
        written += 1;
    }
    lines.truncate(written);
    Ok(())
}

#[derive(Default)]
struct ActiveRuns {
    small: u128,
    words: Vec<u128>,
    tree: Vec<bool>,
    base: usize,
}

impl ActiveRuns {
    const WORD: usize = u128::BITS as usize;

    fn reset(&mut self, runs: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        self.small = 0;
        self.base = 0;
        let words = runs.div_ceil(Self::WORD);
        if words <= 1 {
            self.words.clear();
        } else {
            reset(&mut self.words, words, 0, work)?;
        }
        // Find a successor in the current word with one mask. Only when it is
        // exhausted do we search the summary of nonempty words.
        if words > Self::WORD {
            let base = words
                .checked_next_power_of_two()
                .ok_or(WorkError::ArithmeticOverflow)?;
            let cells = base.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?;
            reset(&mut self.tree, cells, false, work)?;
            self.base = base;
        }
        Ok(())
    }

    fn set(&mut self, index: usize, value: bool, work: &mut Work<'_>) -> LayoutResult<()> {
        if self.words.is_empty() {
            return self.set_nonempty(index, value, work);
        }
        work.visit(1)?;
        let bucket = index / Self::WORD;
        let word = &mut self.words[bucket];
        let was_empty = *word == 0;
        set_bit(word, index % Self::WORD, value);
        if was_empty != (*word == 0) {
            self.set_nonempty(bucket, value, work)?;
        }
        Ok(())
    }

    fn set_nonempty(&mut self, index: usize, value: bool, work: &mut Work<'_>) -> LayoutResult<()> {
        if self.base == 0 {
            work.visit(1)?;
            set_bit(&mut self.small, index, value);
            Ok(())
        } else {
            set(&mut self.tree, self.base + index, value, work)
        }
    }

    fn next(&self, from: usize, work: &mut Work<'_>) -> LayoutResult<Option<usize>> {
        if self.words.is_empty() {
            return self.next_nonempty(from, work);
        }
        work.visit(1)?;
        let bucket = from / Self::WORD;
        let Some(&word) = self.words.get(bucket) else {
            return Ok(None);
        };
        if let Some(offset) = next_bit(word, from % Self::WORD) {
            return Ok(Some(bucket * Self::WORD + offset));
        }
        Ok(self
            .next_nonempty(bucket + 1, work)?
            .map(|next| next * Self::WORD + self.words[next].trailing_zeros() as usize))
    }

    fn next_nonempty(&self, from: usize, work: &mut Work<'_>) -> LayoutResult<Option<usize>> {
        if self.base == 0 {
            work.visit(1)?;
            Ok(next_bit(self.small, from))
        } else {
            next_active(&self.tree, self.base, from, work)
        }
    }
}

fn set_bit(word: &mut u128, index: usize, value: bool) {
    let bit = 1_u128 << index;
    *word = (*word & !bit) | (u128::from(value) << index);
}

fn next_bit(word: u128, from: usize) -> Option<usize> {
    if from >= ActiveRuns::WORD {
        return None;
    }
    let tail = word >> from;
    (tail != 0).then(|| from + tail.trailing_zeros() as usize)
}

fn set(
    active: &mut [bool],
    mut index: usize,
    value: bool,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    active[index] = value;
    while index > 1 {
        work.visit(1)?;
        index /= 2;
        let any = active[index * 2] || active[index * 2 + 1];
        if active[index] == any {
            break;
        }
        active[index] = any;
    }
    Ok(())
}

fn next_active(
    active: &[bool],
    base: usize,
    from: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Option<usize>> {
    if from >= base {
        return Ok(None);
    }
    let mut index = base + from;
    if active[index] {
        return Ok(Some(from));
    }
    while index > 1 {
        work.visit(1)?;
        if index.is_multiple_of(2) && active[index + 1] {
            index += 1;
            while index < base {
                work.visit(1)?;
                index *= 2;
                if !active[index] {
                    index += 1;
                }
            }
            return Ok(Some(index - base));
        }
        index /= 2;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;

    #[test]
    fn both_active_sets_find_the_same_next_run_across_word_boundaries() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut small = ActiveRuns::default();
        let mut tree = ActiveRuns::default();
        small.reset(128, &mut work).unwrap();
        tree.reset(129, &mut work).unwrap();
        for (index, value) in [(0, true), (63, true), (64, true), (127, true), (64, false)] {
            small.set(index, value, &mut work).unwrap();
            tree.set(index, value, &mut work).unwrap();
            for from in 0..=129 {
                assert_eq!(small.next(from, &mut work), tree.next(from, &mut work));
            }
        }
        tree.reset(128, &mut work).unwrap();
        assert_eq!(tree.next(0, &mut work), Ok(None));

        tree.reset(16_385, &mut work).unwrap();
        for index in [127, 512, 16_384] {
            tree.set(index, true, &mut work).unwrap();
        }
        assert_eq!(tree.next(128, &mut work), Ok(Some(512)));
        tree.set(512, false, &mut work).unwrap();
        assert_eq!(tree.next(128, &mut work), Ok(Some(16_384)));
        assert_eq!(tree.next(16_385, &mut work), Ok(None));
    }
}
