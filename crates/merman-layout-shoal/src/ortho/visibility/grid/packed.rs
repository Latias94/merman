//! Reuse the scoped crossings as adjacency masks. Terminal rays contribute a
//! separate, small set of runs so unchanged masks keep their original indices.

use super::{CrossingCache, EventKind, Grid, GridBuild, Node};
use crate::model::Point;
use crate::ortho::reset;
use crate::work::{LayoutError, LayoutResult, Work};

const WORD: usize = u128::BITS as usize;
const WORDS: usize = 4;
const RUN_LIMIT: usize = WORDS * WORD;
const RAY_LIMIT: usize = u32::BITS as usize;
const RUN_BITS: usize = RUN_LIMIT.ilog2() as usize;
const RUN_INDEX: usize = RUN_LIMIT - 1;
// Search adds an axis bit to the vertex key. Keep it representable on wasm32.
const PACKED_VERTEX_LIMIT: usize = 1 << (31 - 2 * RUN_BITS);
const MIN_SCOPED_RUNS: usize = 24;

#[derive(Clone, Copy, Default)]
struct RunMask([u128; WORDS]);

impl RunMask {
    fn set(&mut self, run: usize, present: bool) {
        let mask = 1 << (run % WORD);
        let word = &mut self.0[run / WORD];
        *word = (*word & !mask) | if present { mask } else { 0 };
    }

    fn before(self, end: usize) -> Self {
        let mut words = [0_u128; WORDS];
        let full = (end / WORD).min(WORDS);
        for (dst, &src) in words[..full].iter_mut().zip(&self.0[..full]) {
            *dst = src;
        }
        let rem = end % WORD;
        if full < WORDS && rem != 0 {
            words[full] = self.0[full] & (u128::MAX >> (WORD - rem));
        }
        Self(words)
    }

    fn between(self, first: usize, end: usize) -> Self {
        let a = self.before(first).0;
        let b = self.before(end).0;
        Self(std::array::from_fn(|i| b[i] & !a[i]))
    }

    fn count(self) -> usize {
        self.0.iter().map(|w| w.count_ones() as usize).sum()
    }

    fn previous(self, end: usize) -> Option<usize> {
        let words = self.before(end).0;
        for i in (0..WORDS).rev() {
            if words[i] != 0 {
                return Some((i + 1) * WORD - 1 - words[i].leading_zeros() as usize);
            }
        }
        None
    }

    fn next(self, start: usize) -> Option<usize> {
        if start >= RUN_LIMIT {
            return None;
        }
        let first_word = start / WORD;
        let first_bits = self.0[first_word] >> (start % WORD);
        if first_bits != 0 {
            return Some(start + first_bits.trailing_zeros() as usize);
        }
        for (i, &word) in self.0.iter().enumerate().skip(first_word + 1) {
            if word != 0 {
                return Some(i * WORD + word.trailing_zeros() as usize);
            }
        }
        None
    }

    fn intersect(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] & other.0[i]))
    }

    fn contains(self, run: usize) -> bool {
        self.0[run / WORD] & (1 << (run % WORD)) != 0
    }

    fn byte(self, offset: usize) -> u64 {
        ((self.0[offset / WORD] >> (offset % WORD)) & 255) as u64
    }

    fn insert_byte(&mut self, offset: usize, value: u64) {
        self.0[offset / WORD] |= u128::from(value & 255) << (offset % WORD);
    }
}

// A bit at 8 * x + y moves to 8 * y + x. Each swap exchanges one
// pair of the row and column index bits.
fn transpose(mut square: u64) -> u64 {
    for (shift, mask) in [
        (7, 0x00aa_00aa_00aa_00aa),
        (14, 0x0000_cccc_0000_cccc),
        (28, 0x0000_0000_f0f0_f0f0),
    ] {
        let swapped = (square ^ (square >> shift)) & mask;
        square ^= swapped ^ (swapped << shift);
    }
    square
}

#[derive(Clone, Copy, Default)]
struct RunPosition {
    // Counts (or indices, for the corresponding kind) in sweep order.
    scoped: usize,
    ray: usize,
    retained: bool,
}

impl RunPosition {
    fn rays_before(self) -> u32 {
        ((1_u64 << self.ray) - 1) as u32
    }

    fn rays_through(self) -> u32 {
        ((1_u64 << (self.ray + usize::from(!self.retained))) - 1) as u32
    }
}

#[derive(Clone, Copy, Default)]
struct Run {
    scoped: RunMask,
    rays: u32,
    position: RunPosition,
    // The first vertex ordinal on a vertical run in the original sweep order.
    first: usize,
}

impl Run {
    fn insert(&mut self, other: RunPosition) {
        if other.retained {
            self.scoped.set(other.scoped, true);
        } else {
            self.rays |= 1 << other.ray;
        }
    }

    fn contains(self, other: RunPosition) -> bool {
        if other.retained {
            self.scoped.contains(other.scoped)
        } else {
            self.rays & (1 << other.ray) != 0
        }
    }

    fn rank(self, other: RunPosition) -> usize {
        self.scoped.before(other.scoped).count()
            + (self.rays & other.rays_before()).count_ones() as usize
    }
}

#[derive(Default)]
pub(super) struct PackedGrid {
    scoped: Vec<RunMask>,
    scoped_horizontal: Option<usize>,
    retained: [RunMask; 2],
    runs: Vec<Run>,
    rays: [[usize; RAY_LIMIT]; 2],
    horizontal: usize,
    pub(super) count: usize,
    pub(super) active: bool,
}

impl PackedGrid {
    pub(super) fn clear_scope(&mut self) {
        self.scoped_horizontal = None;
    }

    pub(super) fn reset_retained(&mut self) {
        self.retained = [RunMask::default(); 2];
    }

    pub(super) fn mark_retained(&mut self, origin: usize, scoped_horizontal: usize) {
        let axis = usize::from(origin >= scoped_horizontal);
        let slot = origin - axis * scoped_horizontal;
        if slot < RUN_LIMIT {
            self.retained[axis].set(slot, true);
        }
    }

    fn key(&self, h: usize, v: usize) -> usize {
        let column = self.runs[v];
        let ordinal = column.first + column.rank(self.runs[h].position);
        (ordinal << (2 * RUN_BITS)) | ((v - self.horizontal) << RUN_BITS) | h
    }

    pub(super) fn ordinal(key: usize) -> usize {
        key >> (2 * RUN_BITS)
    }

    fn adjacent(
        &self,
        scoped_ids: &[Option<usize>],
        run: usize,
        along: usize,
        axis: usize,
    ) -> [Option<usize>; 2] {
        let runs = self.runs[run];
        let position = self.runs[along].position;
        let offset = axis * self.scoped_horizontal.expect("prepared scoped runs");
        let scoped_id = |i| scoped_ids[offset + i];
        let before = runs.scoped.previous(position.scoped).and_then(scoped_id);
        let after = runs
            .scoped
            .next(position.scoped + usize::from(position.retained))
            .and_then(scoped_id);
        let low = runs.rays & position.rays_before();
        let high = runs.rays & !position.rays_through();
        let previous_ray =
            (low != 0).then(|| self.rays[axis][RAY_LIMIT - 1 - low.leading_zeros() as usize]);
        let next_ray = (high != 0).then(|| self.rays[axis][high.trailing_zeros() as usize]);
        [
            before.into_iter().chain(previous_ray).max(),
            after.into_iter().chain(next_ray).min(),
        ]
    }

    pub(super) fn vertex(&self, grid: &Grid, key: usize, with_neighbors: bool) -> Node {
        let h = key & RUN_INDEX;
        let v = ((key >> RUN_BITS) & RUN_INDEX) + self.horizontal;
        let adjacent = if with_neighbors {
            let [left, right] = self.adjacent(&grid.scoped_ids, h, v, 1);
            let [up, down] = self.adjacent(&grid.scoped_ids, v, h, 0);
            [
                left.map(|n| self.key(h, n)),
                right.map(|n| self.key(h, n)),
                up.map(|n| self.key(n, v)),
                down.map(|n| self.key(n, v)),
            ]
        } else {
            [None; 4]
        };
        Node::new(
            Point {
                x: grid.lines[v].fixed,
                y: grid.lines[h].fixed,
            },
            [h, v],
            adjacent,
        )
    }
}

impl Grid {
    pub(super) fn can_pack(&self, horizontal: usize, rays: usize, cap: usize) -> bool {
        if self.scoped_lines.len() < MIN_SCOPED_RUNS
            || !(MIN_SCOPED_RUNS..=PACKED_VERTEX_LIMIT).contains(&cap)
            || horizontal > RUN_LIMIT
            || self.lines.len() - horizontal > RUN_LIMIT
            || rays > RAY_LIMIT
        {
            return false;
        }
        let scoped_horizontal = self.scoped_horizontal;
        scoped_horizontal <= RUN_LIMIT && self.scoped_lines.len() - scoped_horizontal <= RUN_LIMIT
    }

    fn pack_scope(&mut self, cap: usize, work: &mut Work<'_>) -> LayoutResult<()> {
        let graph = &mut self.packed;
        let horizontal = self.scoped_horizontal;
        reset(
            &mut graph.scoped,
            self.scoped_lines.len(),
            RunMask::default(),
            work,
        )?;
        let mut active = RunMask::default();
        let lines = &self.scoped_lines[..horizontal];
        let mut crossings = 0;
        for event in &self.scoped_events {
            work.visit(1)?;
            if event.kind == EventKind::Vertical {
                let line = self.scoped_lines[event.line];
                work.visit(2 * search_steps(horizontal))?;
                let first = lines.partition_point(|h| h.fixed < line.min);
                let end = lines.partition_point(|h| h.fixed <= line.max);
                let column = active.between(first, end);
                crossings += column.count();
                if crossings > cap {
                    // Terminal runs can add crossings to this scope. They cannot
                    // remove a crossing between the already merged static runs.
                    work.finish()?;
                    self.crossing_cache = CrossingCache::ExceedsCap;
                    return Ok(());
                }
                graph.scoped[event.line] = column;
            } else {
                active.set(event.line, event.kind == EventKind::Start);
            }
        }
        // Turn the vertical sweep into horizontal adjacency eight rows and
        // columns at a time. The charge covers each fixed-size transpose.
        let (rows, columns) = graph.scoped.split_at_mut(horizontal);
        for (row, rows) in rows.chunks_mut(8).enumerate() {
            for (column, columns) in columns.chunks(8).enumerate() {
                work.visit(1)?;
                let bits = columns
                    .iter()
                    .enumerate()
                    .fold(0, |bits, (i, run)| bits | (run.byte(row * 8) << (i * 8)));
                let transposed = transpose(bits);
                for (i, run) in rows.iter_mut().enumerate() {
                    run.insert_byte(column * 8, transposed >> (i * 8));
                }
            }
        }
        work.finish()?;
        graph.scoped_horizontal = Some(horizontal);
        Ok(())
    }

    pub(super) fn build_packed(
        &mut self,
        horizontal: usize,
        anchors: [Point; 2],
        cap: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<GridBuild> {
        if self.packed.scoped_horizontal.is_none() {
            self.pack_scope(cap, work)?;
            if self.crossing_cache == CrossingCache::ExceedsCap {
                return Ok(GridBuild::ExceedsCap);
            }
        }
        let graph = &mut self.packed;
        let scoped_horizontal = graph.scoped_horizontal.expect("prepared scoped runs");
        let retained = graph.retained;
        graph.runs.clear();
        graph
            .runs
            .try_reserve(self.lines.len())
            .map_err(|_| LayoutError::AllocationLimit)?;
        let mut rays = [0; 2];
        for (axis, range) in [0..horizontal, horizontal..self.lines.len()]
            .into_iter()
            .enumerate()
        {
            let mut scoped = 0;
            for id in range {
                work.visit(1)?;
                let origin = self.origins[id];
                if let Some(origin) = origin {
                    scoped = origin - axis * scoped_horizontal;
                }
                graph.runs.push(Run {
                    scoped: origin.map_or(RunMask::default(), |origin| {
                        graph.scoped[origin].intersect(retained[1 - axis])
                    }),
                    position: RunPosition {
                        scoped,
                        ray: rays[axis],
                        retained: origin.is_some(),
                    },
                    ..Run::default()
                });
                if origin.is_some() {
                    scoped += 1;
                } else {
                    graph.rays[axis][rays[axis]] = id;
                    rays[axis] += 1;
                }
            }
        }
        // Merged runs are treated as rays. Their old pieces were masked out,
        // and the joined run is intersected once at its full new extent.
        let [ray_rows, ray_columns] = graph.rays;
        let (rows, columns) = self.lines.split_at(horizontal);
        let mut link = |h: usize, v: usize| {
            let [h_pos, v_pos] = [h, v].map(|i| graph.runs[i].position);
            graph.runs[h].insert(v_pos);
            graph.runs[v].insert(h_pos);
        };
        if rays[0] == 1 {
            let h = ray_rows[0];
            let line = self.lines[h];
            work.visit(search_steps(columns.len()))?;
            let first = columns.partition_point(|v| v.fixed.total_cmp(&line.min).is_lt());
            for (v, other) in columns.iter().enumerate().skip(first) {
                work.visit(1)?;
                if other.fixed.total_cmp(&line.max).is_gt() {
                    break;
                }
                if (other.min..=other.max).contains(&line.fixed) {
                    link(h, horizontal + v);
                }
            }
        } else if rays[0] > 1 {
            let r_rows = &ray_rows[..rays[0]];
            let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
            for &h in r_rows {
                let line = self.lines[h];
                min_x = min_x.min(line.min);
                max_x = max_x.max(line.max);
            }
            let min_y = self.lines[r_rows[0]].fixed;
            let max_y = self.lines[r_rows[rays[0] - 1]].fixed;
            let ray_steps = search_steps(rays[0]);
            work.visit(search_steps(columns.len()))?;
            let first = columns.partition_point(|v| v.fixed.total_cmp(&min_x).is_lt());
            for (v, other) in columns.iter().enumerate().skip(first) {
                work.visit(1)?;
                if other.fixed.total_cmp(&max_x).is_gt() {
                    break;
                }
                if other.max < min_y || other.min > max_y {
                    continue;
                }
                work.visit(ray_steps)?;
                let mut k = r_rows.partition_point(|&h| self.lines[h].fixed < other.min);
                while let Some(&h) = r_rows.get(k) {
                    let line = self.lines[h];
                    if line.fixed > other.max {
                        break;
                    }
                    work.visit(1)?;
                    if !other.fixed.total_cmp(&line.min).is_lt()
                        && !other.fixed.total_cmp(&line.max).is_gt()
                    {
                        link(h, horizontal + v);
                    }
                    k += 1;
                }
            }
        }
        if rays[1] == 1 {
            let v = ray_columns[0];
            let line = self.lines[v];
            work.visit(search_steps(rows.len()))?;
            let first = rows.partition_point(|h| h.fixed < line.min);
            for (h, other) in rows.iter().enumerate().skip(first) {
                work.visit(1)?;
                if other.fixed > line.max {
                    break;
                }
                if self.origins[h].is_some()
                    && !line.fixed.total_cmp(&other.min).is_lt()
                    && !line.fixed.total_cmp(&other.max).is_gt()
                {
                    link(h, v);
                }
            }
        } else if rays[1] > 1 {
            let r_cols = &ray_columns[..rays[1]];
            let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
            for &v in r_cols {
                let line = self.lines[v];
                min_y = min_y.min(line.min);
                max_y = max_y.max(line.max);
            }
            let min_x = self.lines[r_cols[0]].fixed;
            let max_x = self.lines[r_cols[rays[1] - 1]].fixed;
            let ray_steps = search_steps(rays[1]);
            work.visit(search_steps(rows.len()))?;
            let first = rows.partition_point(|h| h.fixed < min_y);
            for (h, other) in rows.iter().enumerate().skip(first) {
                work.visit(1)?;
                if other.fixed > max_y {
                    break;
                }
                if self.origins[h].is_none()
                    || other.max.total_cmp(&min_x).is_lt()
                    || other.min.total_cmp(&max_x).is_gt()
                {
                    continue;
                }
                work.visit(ray_steps)?;
                let mut k =
                    r_cols.partition_point(|&v| self.lines[v].fixed.total_cmp(&other.min).is_lt());
                while let Some(&v) = r_cols.get(k) {
                    let line = self.lines[v];
                    if line.fixed.total_cmp(&other.max).is_gt() {
                        break;
                    }
                    work.visit(1)?;
                    if (line.min..=line.max).contains(&other.fixed) {
                        link(h, v);
                    }
                    k += 1;
                }
            }
        }
        let mut count = 0;
        for run in &mut graph.runs[horizontal..] {
            work.visit(1)?;
            run.first = count;
            count += run.scoped.count() + run.rays.count_ones() as usize;
        }
        if count > cap {
            return Ok(GridBuild::ExceedsCap);
        }
        graph.count = count;
        graph.horizontal = horizontal;
        let mut terminals = [None; 2];
        for (terminal, at) in terminals.iter_mut().zip(anchors) {
            work.visit(search_steps(rows.len()) + search_steps(columns.len()))?;
            let h0 = rows.partition_point(|line| line.fixed < at.y);
            let v0 = columns.partition_point(|line| line.fixed < at.x);
            for (v, column) in columns.iter().enumerate().skip(v0) {
                work.visit(1)?;
                if column.fixed != at.x {
                    break;
                }
                for (h, row) in rows.iter().enumerate().skip(h0) {
                    work.visit(1)?;
                    if row.fixed != at.y {
                        break;
                    }
                    let v = v + horizontal;
                    if graph.runs[v].contains(graph.runs[h].position) {
                        *terminal = Some(graph.key(h, v));
                    }
                }
            }
        }
        graph.active = true;
        Ok(GridBuild::from_terminals(terminals))
    }
}

#[cfg(test)]
fn horizontal_runs(lines: &[crate::ortho::OrthoSegment]) -> usize {
    lines.partition_point(|line| line.axis == crate::model::Axis::Horizontal)
}

fn search_steps(len: usize) -> usize {
    len.checked_ilog2().unwrap_or(0) as usize + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;
    use crate::geom::Bounds;
    use crate::model::Axis;
    use crate::ortho::OrthoSegment;
    use crate::ortho::visibility::{GridQuery, Obstacles};
    use crate::work::WorkError;

    fn ordinals(result: GridBuild) -> GridBuild {
        match result {
            GridBuild::Ready(ids) => GridBuild::Ready(ids.map(PackedGrid::ordinal)),
            other => other,
        }
    }

    fn run(axis: Axis, fixed: f64, [min, max]: [f64; 2]) -> OrthoSegment {
        OrthoSegment {
            axis,
            fixed,
            min,
            max,
        }
    }

    #[test]
    fn packed_intersections_keep_sweep_order_and_neighbors_after_ray_merges() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let walls = Obstacles::new(&[], &[], 0.0, &mut work).unwrap();
        let bounds = Bounds {
            x: [-4.0, 150.0],
            y: [-4.0, 150.0],
        };
        let mut corridors = Vec::new();
        for axis in [Axis::Horizontal, Axis::Vertical] {
            for i in 0..142 {
                let p = f64::from(i);
                let start = f64::from(i % 9);
                corridors.push(run(axis, p, [start, start + 8.0]));
                if i % 14 == 0 {
                    corridors.push(run(axis, p, [124.0, 144.0]));
                }
            }
        }
        let mut packed = Grid::default();
        let mut swept = Grid::default();
        let cap = 4096;
        for (start, end) in [(0.0, 0.0), (-0.0, 126.0), (64.5, 138.0), (139.0, 0.0)] {
            let mut rays = [
                run(Axis::Horizontal, start, [0.0, 144.0]),
                run(Axis::Horizontal, end, [end, end]),
                run(Axis::Vertical, -0.0, [0.0, 141.0]),
                run(Axis::Vertical, end, [0.0, 144.0]),
            ];
            let mut swept_rays = rays;
            let anchors = [Point { x: -0.0, y: start }, Point { x: end, y: end }];
            let query = |rays| GridQuery {
                bounds,
                guarded: false,
                anchors,
                rays,
                cap,
            };
            let found = packed
                .build(&corridors, &walls, query(&mut rays), &mut work)
                .unwrap();
            assert!(packed.packed.active);
            swept.nodes.clear();
            swept
                .prepare_scope(&corridors, &walls, (bounds, false, cap), &mut work)
                .unwrap();
            swept.merge_rays(&mut swept_rays, &mut work).unwrap();
            let horizontal = horizontal_runs(&swept.lines);
            let expected = swept
                .build_swept(horizontal, query(&mut swept_rays), false, &mut work)
                .unwrap();
            assert_eq!(ordinals(found), expected);
            assert_eq!(packed.len(), swept.nodes.len());
            let mut nodes = swept.nodes.iter().enumerate();
            let graph = &packed.packed;
            for v in horizontal..graph.runs.len() {
                for h in 0..horizontal {
                    if graph.runs[v].contains(graph.runs[h].position) {
                        let key = graph.key(h, v);
                        let (index, node) = nodes.next().unwrap();
                        let actual = packed.expand(key, &mut work).unwrap();
                        assert_eq!(index, packed.node_index(key));
                        assert_eq!(actual.at.x.to_bits(), node.at.x.to_bits());
                        assert_eq!(actual.at.y.to_bits(), node.at.y.to_bits());
                        assert_eq!(actual.runs, node.runs);
                        assert_eq!(
                            actual
                                .neighbor_slots()
                                .map(|id| id.map(PackedGrid::ordinal)),
                            node.neighbor_slots()
                        );
                    }
                }
            }
            assert!(nodes.next().is_none());
        }
    }

    #[test]
    fn cancelled_packed_scope_can_retry_at_the_same_vertex_cap() {
        struct StopAt(usize);
        impl crate::WorkControl for StopAt {
            fn check(&mut self) -> Result<(), WorkError> {
                self.0 = self.0.checked_sub(1).ok_or(WorkError::Interrupted)?;
                Ok(())
            }
            fn charge(&mut self, _: u64) -> Result<(), WorkError> {
                self.check()
            }
        }
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let walls = Obstacles::new(&[], &[], 0.0, &mut work).unwrap();
        let bounds = Bounds {
            x: [0.0, 63.0],
            y: [0.0, 63.0],
        };
        let corridors = [Axis::Horizontal, Axis::Vertical]
            .into_iter()
            .flat_map(|axis| (1..63).map(move |i| run(axis, f64::from(i), [0.0, 63.0])))
            .collect::<Vec<_>>();
        let build = |grid: &mut Grid, cap, work: &mut Work<'_>| {
            grid.build(
                &corridors,
                &walls,
                GridQuery {
                    bounds,
                    guarded: false,
                    anchors: [Point { x: 0.0, y: 0.0 }, Point { x: 63.0, y: 63.0 }],
                    rays: &mut [],
                    cap,
                },
                work,
            )
        };
        let mut grid = Grid::default();
        let cap = 64 * 64;
        assert_eq!(
            build(&mut grid, cap - 1, &mut work).unwrap(),
            GridBuild::ExceedsCap
        );
        assert!(grid.crossing_cache == CrossingCache::ExceedsCap);
        let expected = GridBuild::Ready([0, cap - 1]);
        for stop in [0, 2, 4, 6] {
            let mut control = StopAt(stop);
            let mut grid = Grid::default();
            assert_eq!(
                build(&mut grid, cap, &mut Work::new(&mut control)),
                Err(WorkError::Interrupted.into())
            );
            let terminals = build(&mut grid, cap, &mut work).unwrap();
            assert_eq!(ordinals(terminals), expected);
            assert_eq!(grid.len(), cap);
        }
    }

    #[test]
    fn packed_grid_handles_more_than_256_runs_per_axis_bit_identically_to_swept() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let walls = Obstacles::new(&[], &[], 0.0, &mut work).unwrap();
        let bounds = Bounds {
            x: [0.0, 320.0],
            y: [0.0, 320.0],
        };
        let mut corridors = Vec::new();
        for axis in [Axis::Horizontal, Axis::Vertical] {
            for i in 1..280 {
                let p = f64::from(i);
                let start = f64::from((i * 5) % 280);
                corridors.push(run(axis, p, [start, (start + 4.0).min(320.0)]));
            }
        }
        let mut packed = Grid::default();
        let mut swept = Grid::default();
        let cap = 4_096;
        let mut rays = [
            run(Axis::Horizontal, 10.5, [0.0, 320.0]),
            run(Axis::Horizontal, 270.5, [0.0, 320.0]),
            run(Axis::Vertical, 10.5, [0.0, 320.0]),
            run(Axis::Vertical, 270.5, [0.0, 320.0]),
        ];
        let mut swept_rays = rays;
        let anchors = [Point { x: 10.5, y: 10.5 }, Point { x: 270.5, y: 270.5 }];
        let query = |rays| GridQuery {
            bounds,
            guarded: false,
            anchors,
            rays,
            cap,
        };
        let found = packed
            .build(&corridors, &walls, query(&mut rays), &mut work)
            .unwrap();
        assert!(
            packed.packed.active,
            "expected >256 runs/axis to stay packed"
        );
        swept
            .prepare_scope(&corridors, &walls, (bounds, false, cap), &mut work)
            .unwrap();
        swept.merge_rays(&mut swept_rays, &mut work).unwrap();
        let horizontal = horizontal_runs(&swept.lines);
        assert!(horizontal > 256);
        let expected = swept
            .build_swept(horizontal, query(&mut swept_rays), false, &mut work)
            .unwrap();
        assert_eq!(ordinals(found), expected);
        assert_eq!(packed.len(), swept.nodes.len());
    }
}
