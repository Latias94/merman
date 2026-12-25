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
            [Some(s), Some(t)] => Self::Ready([s, t]),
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
            .then(self.kind.cmp(&other.kind))
            .then(self.line.cmp(&other.line))
    }

    fn append(events: &mut Vec<Self>, line: usize, seg: OrthoSegment) -> LayoutResult<()> {
        if seg.axis == Axis::Horizontal {
            push(
                events,
                Self {
                    x: seg.min,
                    kind: EventKind::Start,
                    line,
                },
            )?;
            push(
                events,
                Self {
                    x: seg.max,
                    kind: EventKind::End,
                    line,
                },
            )
        } else {
            push(
                events,
                Self {
                    x: seg.fixed,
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
    scoped_horizontal: usize,
    scoped_events: Vec<Event>,
    scoped_crossings: Vec<usize>,
    scoped_spans: Vec<Range<usize>>,
    crossing_cache: CrossingCache,
    scoped_ids: Vec<Option<usize>>,
    pub lines: Vec<OrthoSegment>,
    origins: Vec<Option<usize>>,
    ray_horizontals: Vec<usize>,
    blocked: [[Vec<[f64; 2]>; 2]; 2],
    ray_events: Vec<Event>,
    far_frame_events: Vec<Event>,
    tails: Vec<Option<usize>>,
    active: ActiveRuns,
    packed: PackedGrid,
    #[cfg(test)]
    scope_builds: usize,
}

impl Grid {
    pub(in crate::ortho) fn crossing_cache_exceeds_cap(&self) -> bool {
        self.crossing_cache == CrossingCache::ExceedsCap
    }

    #[cfg(test)]
    pub(in crate::ortho) fn scope_builds(&self) -> usize {
        self.scope_builds
    }

    /// Appends the clear border runs of `window` for sides strictly interior to `outer`.
    pub(in crate::ortho) fn collect_window_border_rays(
        &mut self,
        obstacles: &Obstacles,
        outer: Bounds,
        window: Bounds,
        guarded: bool,
        out: &mut Vec<OrthoSegment>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        for blocked in self.blocked.iter_mut().flatten() {
            blocked.clear();
        }
        if guarded {
            obstacles.frame_blockers(window, &mut self.blocked, work)?;
        }
        for (axis, blocked) in [Axis::Horizontal, Axis::Vertical]
            .into_iter()
            .zip(&mut self.blocked)
        {
            let ([min, max], across) = window.project(axis);
            let (_, outer_across) = outer.project(axis);
            for ((fixed, outer_fixed), blocked) in across.into_iter().zip(outer_across).zip(blocked)
            {
                if fixed == outer_fixed {
                    continue;
                }
                sort(blocked, |a, b| a[0].total_cmp(&b[0]), work)?;
                let mut start = min;
                for [a, b] in blocked.iter().copied().chain([[max, max]]) {
                    work.visit(1)?;
                    if start < a {
                        push(
                            out,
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
        let horizontal = self.lines.partition_point(|l| l.axis == Axis::Horizontal);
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
                let Some(ev) = scoped.next() else { break };
                if let Some(line) = self.scoped_ids[ev.line] {
                    next_scoped = Some(Event { line, ..ev });
                } else {
                    work.visit(1)?;
                }
            }
            let next = if rays
                .peek()
                .is_some_and(|r| next_scoped.is_none_or(|e| r.order(&e).is_lt()))
            {
                rays.next()
            } else {
                next_scoped.take()
            };
            let Some(ev) = next else { break };
            work.visit(1)?;
            if ev.kind != EventKind::Vertical {
                self.active
                    .set(ev.line, ev.kind == EventKind::Start, work)?;
                continue;
            }
            let line = self.lines[ev.line];
            work.visit(horizontal.checked_ilog2().unwrap_or(0) as usize + 1)?;
            let mut cursor = horizontals.partition_point(|h| h.fixed < line.min);
            let mut above = None;
            while let Some(h) = self.active.next(cursor, work)? {
                let y = horizontals[h].fixed;
                if y > line.max {
                    break;
                }
                if !connect(
                    &mut self.nodes,
                    &mut self.tails[h],
                    &mut above,
                    (Point { x: ev.x, y }, [h, ev.line]),
                    (&mut terminals, query.anchors, query.cap),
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
            let mut emit = |h: usize| {
                connect(
                    &mut self.nodes,
                    &mut self.tails[h],
                    &mut above,
                    (
                        Point {
                            x: line.fixed,
                            y: horizontals[h].fixed,
                        },
                        [h, v],
                    ),
                    (&mut terminals, anchors, cap),
                )
            };
            let crosses = |h: usize| {
                let h = horizontals[h];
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
                        if !emit(cached.next().expect("peeked crossing"))? {
                            return Ok(GridBuild::ExceedsCap);
                        }
                    }
                    if !emit(h)? {
                        return Ok(GridBuild::ExceedsCap);
                    }
                }
                for h in cached {
                    work.visit(1)?;
                    if !emit(h)? {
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
                    if crosses(h) && !emit(h)? {
                        return Ok(GridBuild::ExceedsCap);
                    }
                }
            }
        }
        Ok(GridBuild::from_terminals(terminals))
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
            if rays
                .peek()
                .is_some_and(|r| scoped.peek().is_none_or(|(_, l)| line_order(r, l).is_lt()))
            {
                rays.next().map(|l| (l, None))
            } else {
                scoped.next().map(|(id, l)| (l, Some(id)))
            }
        })
        .peekable();
        let mut unchanged = true;
        self.packed.reset_retained();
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
            if let Some(scoped) = scoped {
                self.scoped_ids[scoped] = Some(id);
                self.packed.mark_retained(scoped, self.scoped_horizontal);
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
        let mut sorted = true;
        let mut prev: Option<OrthoSegment> = None;
        for &line in corridors {
            work.visit(1)?;
            let (along, across) = bounds.project(line.axis);
            let (min, max) = (line.min.max(along[0]), line.max.min(along[1]));
            if across[0] <= line.fixed && line.fixed <= across[1] && min < max {
                let clipped = OrthoSegment { min, max, ..line };
                if let Some(p) = prev
                    && line_order(&p, &clipped).is_gt()
                {
                    sorted = false;
                }
                prev = Some(clipped);
                push(&mut self.scoped_lines, clipped)?;
            }
        }
        let frame_start = self.scoped_lines.len();
        self.frame(obstacles, bounds, guarded, work)?;
        if sorted {
            sort(&mut self.scoped_lines[frame_start..], line_order, work)?;
            self.lines.clear();
            self.lines
                .try_reserve(self.scoped_lines.len())
                .map_err(|_| LayoutError::AllocationLimit)?;
            let (mut i, mut j) = (0usize, frame_start);
            let total = self.scoped_lines.len();
            while i < frame_start || j < total {
                work.visit(1)?;
                let next = if i < frame_start
                    && (j == total
                        || line_order(&self.scoped_lines[i], &self.scoped_lines[j]).is_le())
                {
                    let seg = self.scoped_lines[i];
                    i += 1;
                    seg
                } else {
                    let seg = self.scoped_lines[j];
                    j += 1;
                    seg
                };
                if let Some(last) = self.lines.last_mut()
                    && join(last, next)
                {
                    continue;
                }
                self.lines.push(next);
            }
            std::mem::swap(&mut self.scoped_lines, &mut self.lines);
        } else {
            merge(&mut self.scoped_lines, work)?;
        }
        let horizontal = self
            .scoped_lines
            .partition_point(|l| l.axis == Axis::Horizontal);
        self.scoped_horizontal = horizontal;
        self.ray_events.clear();
        self.scoped_events.clear();
        self.far_frame_events.clear();
        // Clipped horizontal runs share frame coordinates. Their near starts
        // precede the sweep and their far ends follow it, each in run order.
        for (id, &line) in self.scoped_lines[..horizontal].iter().enumerate() {
            work.visit(1)?;
            let start = if line.min == bounds.x[0] {
                &mut self.scoped_events
            } else {
                &mut self.ray_events
            };
            push(
                start,
                Event {
                    x: line.min,
                    kind: EventKind::Start,
                    line: id,
                },
            )?;
            let end = if line.max == bounds.x[1] {
                &mut self.far_frame_events
            } else {
                &mut self.ray_events
            };
            push(
                end,
                Event {
                    x: line.max,
                    kind: EventKind::End,
                    line: id,
                },
            )?;
        }
        sort(&mut self.ray_events, Event::order, work)?;
        self.scoped_events
            .try_reserve(
                self.ray_events.len()
                    + (self.scoped_lines.len() - horizontal)
                    + self.far_frame_events.len(),
            )
            .map_err(|_| LayoutError::AllocationLimit)?;
        let (mut hi, mut vi) = (0usize, horizontal);
        let h_len = self.ray_events.len();
        let total_lines = self.scoped_lines.len();
        while hi < h_len || vi < total_lines {
            work.visit(1)?;
            let next = if hi < h_len
                && (vi == total_lines
                    || self.ray_events[hi]
                        .order(&Event {
                            x: self.scoped_lines[vi].fixed,
                            kind: EventKind::Vertical,
                            line: vi,
                        })
                        .is_le())
            {
                let ev = self.ray_events[hi];
                hi += 1;
                ev
            } else {
                let ev = Event {
                    x: self.scoped_lines[vi].fixed,
                    kind: EventKind::Vertical,
                    line: vi,
                };
                vi += 1;
                ev
            };
            self.scoped_events.push(next);
        }
        work.visit(self.far_frame_events.len())?;
        self.scoped_events.extend_from_slice(&self.far_frame_events);
        work.charge(0)?;
        self.scope = Some((bounds, guarded, cap));
        #[cfg(test)]
        {
            self.scope_builds += 1;
        }
        Ok(())
    }

    fn prepare_crossings(&mut self, cap: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        let horizontal = self
            .scoped_lines
            .partition_point(|l| l.axis == Axis::Horizontal);
        let lines = &self.scoped_lines[..horizontal];
        reset(&mut self.scoped_spans, self.scoped_lines.len(), 0..0, work)?;
        self.scoped_crossings.clear();
        self.active.reset(horizontal, work)?;
        for ev in &self.scoped_events {
            work.visit(1)?;
            if ev.kind != EventKind::Vertical {
                self.active
                    .set(ev.line, ev.kind == EventKind::Start, work)?;
                continue;
            }
            let v = self.scoped_lines[ev.line];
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
            self.scoped_spans[ev.line] = start..self.scoped_crossings.len();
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
        for blocked in self.blocked.iter_mut().flatten() {
            blocked.clear();
        }
        if guarded {
            obstacles.frame_blockers(bounds, &mut self.blocked, work)?;
        }
        for (axis, blocked) in [Axis::Horizontal, Axis::Vertical]
            .into_iter()
            .zip(&mut self.blocked)
        {
            let ([min, max], across) = bounds.project(axis);
            for (fixed, blocked) in across.into_iter().zip(blocked) {
                sort(blocked, |a, b| a[0].total_cmp(&b[0]), work)?;
                let mut start = min;
                for [a, b] in blocked.iter().copied().chain([[max, max]]) {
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

fn connect(
    nodes: &mut Vec<Node>,
    tail: &mut Option<usize>,
    above: &mut Option<usize>,
    (at, runs): (Point, [usize; 2]),
    (terminals, anchors, cap): (&mut [Option<usize>; 2], [Point; 2], usize),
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
    for (slot, anchor) in terminals.iter_mut().zip(anchors) {
        if at == anchor {
            *slot = Some(id);
        }
    }
    Ok(true)
}

pub(super) fn line_order(a: &OrthoSegment, b: &OrthoSegment) -> Ordering {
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
    words: Vec<u128>,
    summary: Vec<u128>,
}

impl ActiveRuns {
    const WORD: usize = u128::BITS as usize;

    fn reset(&mut self, runs: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        let words = runs.div_ceil(Self::WORD);
        reset(&mut self.words, words, 0, work)?;
        reset(&mut self.summary, words.div_ceil(Self::WORD), 0, work)
    }

    fn set(&mut self, index: usize, value: bool, work: &mut Work<'_>) -> LayoutResult<()> {
        work.visit(1)?;
        let bucket = index / Self::WORD;
        let word = &mut self.words[bucket];
        let mask = 1_u128 << (index % Self::WORD);
        *word = if value { *word | mask } else { *word & !mask };
        let sw = &mut self.summary[bucket / Self::WORD];
        let sm = 1_u128 << (bucket % Self::WORD);
        *sw = if *word != 0 { *sw | sm } else { *sw & !sm };
        Ok(())
    }

    fn next(&self, from: usize, work: &mut Work<'_>) -> LayoutResult<Option<usize>> {
        work.visit(1)?;
        let bucket = from / Self::WORD;
        let Some(&word) = self.words.get(bucket) else {
            return Ok(None);
        };
        if let Some(bit) = next_bit(word, from % Self::WORD) {
            return Ok(Some(bucket * Self::WORD + bit));
        }
        let next = bucket + 1;
        let (mut sb, mut sbit) = (next / Self::WORD, next % Self::WORD);
        while let Some(&sw) = self.summary.get(sb) {
            work.visit(1)?;
            if let Some(off) = next_bit(sw, sbit) {
                let target = sb * Self::WORD + off;
                return Ok(Some(
                    target * Self::WORD + self.words[target].trailing_zeros() as usize,
                ));
            }
            sb += 1;
            sbit = 0;
        }
        Ok(None)
    }
}

fn next_bit(word: u128, from: usize) -> Option<usize> {
    let tail = word >> from;
    (tail != 0).then(|| from + tail.trailing_zeros() as usize)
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
