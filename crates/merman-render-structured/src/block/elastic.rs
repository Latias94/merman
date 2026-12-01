//! Place the Shoal Block grid and reserve routing room before resolving final contours.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::f64::consts::TAU;

use super::{
    BlockCssThemeBinding, BlockEdgeMarkerGeometry, BlockEdgeMarkerTheme, BlockRectangleKind,
    BlockShapeBoundary, BlockShapeGeometry, MeasuredBlockEdge, SizedBlock,
    calculate_block_position, filled_columns,
};
use merman_model::families::block::{BlockEdge, BlockEdgeThickness};
use merman_render_core::{
    Result,
    resources::OperationWorkMeter,
    route_types::{MIN_MARKER_LEAD, Marker, Side},
};

#[path = "elastic_placement.rs"]
mod placement;

/// Drawing-unit spacing for the two faces used by a bank of exterior self-loops.
#[doc(hidden)]
#[derive(Clone, Copy, Default)]
pub struct BlockLoopPorts {
    pub count: usize,
    marker_width: f64,
}

impl BlockLoopPorts {
    pub fn add(&mut self, [start, end]: [Marker; 2]) {
        self.count += 1;
        self.marker_width = self.marker_width.max(start.width).max(end.width);
    }

    pub fn pitch(self, margin: f64) -> f64 {
        // Keep neighboring marker boxes from rounding across their shared clearance boundary
        // when the marker has a fractional width. Placement and routing use the same pitch.
        (self.marker_width.max(2.0 * margin) + margin).ceil()
    }

    pub fn inset(self, margin: f64) -> f64 {
        self.pitch(margin) / 2.0 + margin
    }

    pub fn span(self, margin: f64) -> f64 {
        2.0 * self.inset(margin) + self.count.saturating_sub(1) as f64 * self.pitch(margin)
    }
}

/// Exterior loop dimensions shared by elastic placement and route construction.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct BlockLoopFootprint {
    pub outset: f64,
    pub caption_gap: f64,
    stroke: f64,
    margin: f64,
}

impl BlockLoopFootprint {
    pub const RADIUS: f64 = 10.0;
    pub const RADIUS_PITCH: f64 = 5.0;

    pub fn visible_length(has_caption: bool) -> f64 {
        if has_caption { 16.0 } else { 8.0 }
    }

    pub fn compact_length(markers: [Marker; 2], has_caption: bool) -> f64 {
        Self::visible_length(has_caption)
            + markers
                .into_iter()
                .map(|marker| marker.trim + marker.depth)
                .sum::<f64>()
    }

    pub fn stroke(thickness: BlockEdgeThickness, margin: f64) -> f64 {
        match thickness {
            BlockEdgeThickness::Normal => margin / 2.0,
            BlockEdgeThickness::Thick => margin,
        }
    }

    pub fn new(
        markers: [Marker; 2],
        has_caption: bool,
        margin: f64,
        stroke: f64,
        next_outset: f64,
    ) -> Self {
        let [start, end] = markers.map(|marker| marker.trim + marker.depth.max(MIN_MARKER_LEAD));
        let minimum =
            start.max(end) + 2.0 * Self::RADIUS + Self::visible_length(has_caption) + margin;
        Self {
            outset: next_outset.max(minimum),
            caption_gap: stroke + margin.max(4.0),
            stroke,
            margin,
        }
    }

    fn reach(self, caption: Option<[f64; 2]>) -> [f64; 2] {
        caption.map_or([self.outset + self.stroke; 2], |size| {
            size.map(|size| self.outset + self.caption_gap + size)
        })
    }

    pub fn next_outset(self, reach: f64) -> f64 {
        reach + Self::RADIUS + 2.0 * self.margin + Self::RADIUS_PITCH
    }
}

pub(super) struct Spacing {
    padding: f64,
    pitch: f64,
    margin: f64,
    native_radii: Option<(f64, f64)>,
    marker_theme: BlockEdgeMarkerTheme,
}

impl Spacing {
    pub(super) fn new(
        padding: f64,
        edge_spacing: f64,
        css: &BlockCssThemeBinding,
        native_radii: Option<(f64, f64)>,
        marker_theme: BlockEdgeMarkerTheme,
    ) -> Self {
        let stroke = css.edge_stroke_width_px.unwrap_or(2.0).max(0.0);
        Self {
            padding,
            pitch: edge_spacing.max(stroke + 6.0),
            margin: stroke.max(super::SHOAL_CAPTION_OUTSET),
            native_radii,
            marker_theme,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Cell {
    parent: usize,
    depth: usize,
    row: usize,
    columns: [f64; 2],
    body_index: usize,
    port_growth: [f64; 2],
}

impl Cell {
    fn span(self, axis: Axis) -> [u64; 2] {
        match axis {
            // Nonnegative finite Number positions sort numerically by their bit patterns.
            Axis::Column => self.columns.map(f64::to_bits),
            Axis::Row => [self.row as u64, self.row as u64 + 1],
        }
    }
}

#[derive(Default)]
struct Row {
    height: f64,
    top: f64,
    bodies: Vec<usize>,
}

#[derive(Default)]
struct Scope {
    rows: Vec<Row>,
    row_room: Vec<f64>,
    column_end: f64,
    column_width: f64,
    top_inset: f64,
}

fn spanned_width(span: f64, unit: f64, padding: f64) -> f64 {
    if span > 0.0 {
        span * unit + (span - 1.0) * padding
    } else {
        0.0
    }
}

impl Scope {
    fn measure_row_room(&mut self, padding: f64) {
        // Accumulate each band from padding and blank rows so equal authored
        // gaps stay equal when a shape changes the positioned row coordinates.
        self.row_room.resize(self.rows.len(), 0.0);
        let mut start = 0;
        let mut room = 0.0;
        for (index, row) in self.rows.iter().enumerate() {
            if index > 0 {
                room += padding;
            }
            if row.bodies.is_empty() {
                room += row.height;
            } else {
                self.row_room[start..=index].fill(room);
                start = index + 1;
                room = 0.0;
            }
        }
        self.row_room[start..].fill(room);
    }

    fn nearby_row_cut(&self, row: usize) -> Option<usize> {
        let above = (row > 0).then_some(row);
        let below = (row + 1 < self.rows.len()).then_some(row + 1);
        [below, above]
            .into_iter()
            .flatten()
            .max_by(|&a, &b| self.row_room[a].total_cmp(&self.row_room[b]))
    }
}

struct Grid {
    order: Vec<usize>,
    cells: Vec<Cell>,
    scopes: Vec<Scope>,
}

enum ScopeMeeting {
    Siblings([usize; 2]),
    Containment { frame: usize, child: usize },
}

impl Grid {
    fn new(root: usize, records: &[SizedBlock], work: &OperationWorkMeter) -> Result<Self> {
        work.charge(records.len())?;
        let mut grid = Self {
            order: Vec::new(),
            cells: vec![Cell::default(); records.len()],
            scopes: (0..records.len()).map(|_| Scope::default()).collect(),
        };
        let mut stack = vec![root];
        while let Some(parent) = stack.pop() {
            let block = &records[parent];
            work.charge(block.children.len())?;
            grid.order.push(parent);
            let scope = &mut grid.scopes[parent];
            let mut position = 0.0;
            let mut previous_row = None;
            for &child in &block.children {
                let child_block = &records[child];
                let (column, row) = calculate_block_position(block.columns, position)?;
                let span = filled_columns(child_block.width_in_columns, block.columns, position);
                position += span;
                if position > super::MAX_SHOAL_COLUMN {
                    return Err(merman_render_core::Error::InvalidModel {
                        message: "Block column position exceeds the exact integer range for Shoal"
                            .to_string(),
                    });
                }
                if previous_row != Some(row) {
                    scope.rows.push(Row::default());
                    previous_row = Some(row);
                }
                let row_index = scope.rows.len() - 1;
                let row = &mut scope.rows[row_index];
                let columns = [column, column + span];
                grid.cells[child] = Cell {
                    parent,
                    depth: grid.cells[parent].depth + 1,
                    row: row_index,
                    columns,
                    body_index: row.bodies.len(),
                    port_growth: [0.0; 2],
                };
                scope.column_end = scope.column_end.max(columns[1]);
                if child_block.block_type != "space" {
                    row.bodies.push(child);
                }
            }
            stack.extend(block.children.iter().rev().copied());
        }
        Ok(grid)
    }

    // Lift endpoints to the direct children meeting in their nearest common container.
    fn meeting(&self, ends: [usize; 2], work: &OperationWorkMeter) -> Result<ScopeMeeting> {
        let [mut a, mut b] = ends;
        let mut children = ends;
        while a != b {
            work.charge(1)?;
            let [left, right] = [self.cells[a], self.cells[b]];
            if left.depth == right.depth && left.parent == right.parent {
                return Ok(ScopeMeeting::Siblings([a, b]));
            }
            if left.depth >= right.depth {
                children[0] = a;
                a = left.parent;
            }
            if right.depth >= left.depth {
                children[1] = b;
                b = right.parent;
            }
        }
        Ok(ScopeMeeting::Containment {
            frame: a,
            child: children[usize::from(a == ends[0])],
        })
    }

    fn occupied_columns(
        &self,
        row: &Row,
        [left, right]: [f64; 2],
        work: &OperationWorkMeter,
    ) -> Result<Option<[f64; 2]>> {
        work.charge(2 * search_work(row.bodies.len()))?;
        let first = row
            .bodies
            .partition_point(|&body| self.cells[body].columns[1] <= left);
        let end = row
            .bodies
            .partition_point(|&body| self.cells[body].columns[0] < right);
        Ok((first < end).then(|| {
            [
                self.cells[row.bodies[first]].columns[0],
                self.cells[row.bodies[end - 1]].columns[1],
            ]
        }))
    }

    fn channel(
        &self,
        ends: [usize; 2],
        siblings: [usize; 2],
        records: &[SizedBlock],
        work: &OperationWorkMeter,
    ) -> Result<Option<Channel>> {
        let [a, b] = siblings;
        let order = |index: usize| (self.cells[index].row, self.cells[index].body_index);
        let [a, b] = if order(a) <= order(b) { [a, b] } else { [b, a] };
        let [first, last] = [self.cells[a], self.cells[b]];
        let parent = first.parent;
        let scope = &self.scopes[parent];
        let columns = [
            first.columns[0].min(last.columns[0]),
            first.columns[1].max(last.columns[1]),
        ];
        if !columns[1].is_finite()
            || first.columns[0] >= first.columns[1]
            || last.columns[0] >= last.columns[1]
        {
            return Ok(None);
        }
        let delta = |axis| match axis {
            Axis::Column => (records[ends[0]].x - records[ends[1]].x).abs(),
            Axis::Row => (records[ends[0]].y - records[ends[1]].y).abs(),
        };
        let horizontal_run = (
            Gap::column(parent, first.columns[0].max(last.columns[0])),
            delta(Axis::Column),
        );
        if first.row == last.row {
            if last.columns[0] < first.columns[1] {
                return Ok(None);
            }
            if last.body_index == first.body_index + 1 {
                return Ok(Some(Channel {
                    gap: Gap::column(parent, last.columns[0]),
                    across: first.span(Axis::Row),
                    room: axis_room(&records[a], &records[b], Axis::Column),
                    kind: ChannelKind::Direct,
                    caption_run: None,
                }));
            }
            let band = if let Some(cut) = scope.nearby_row_cut(first.row) {
                Some(Channel {
                    gap: Gap::row(parent, cut),
                    across: columns.map(f64::to_bits),
                    room: scope.row_room[cut],
                    kind: ChannelKind::Bypass,
                    caption_run: None,
                })
            } else {
                [
                    self.side_channel(a, Side::Bottom, records, work)?,
                    self.side_channel(a, Side::Top, records, work)?,
                ]
                .into_iter()
                .flatten()
                .max_by(|a, b| a.room.total_cmp(&b.room))
            };
            return Ok(band.map(|band| Channel {
                caption_run: Some(horizontal_run),
                ..band
            }));
        }

        let overlap = [
            first.columns[0].max(last.columns[0]),
            first.columns[1].min(last.columns[1]),
        ];
        if overlap[0] >= overlap[1] {
            let swept_columns = |from: Cell, to: Cell| {
                if from.columns[0] < to.columns[0] {
                    [from.columns[1], to.columns[1]]
                } else {
                    [to.columns[0], from.columns[0]]
                }
            };
            // A short diagonal with an open bend can keep the authored padding.
            let blocked = self
                .occupied_columns(&scope.rows[first.row], swept_columns(first, last), work)?
                .is_some()
                && self
                    .occupied_columns(&scope.rows[last.row], swept_columns(last, first), work)?
                    .is_some();
            return Ok(Some(Channel {
                gap: Gap::row(parent, last.row),
                across: columns.map(f64::to_bits),
                room: scope.row_room[last.row],
                kind: if blocked {
                    ChannelKind::Bypass
                } else {
                    ChannelKind::Direct
                },
                caption_run: Some(horizontal_run),
            }));
        }
        let mut corridor_columns = columns;
        let mut blocked = false;
        for row in &scope.rows[first.row + 1..last.row] {
            if let Some([left, right]) = self.occupied_columns(row, overlap, work)? {
                blocked = true;
                corridor_columns[0] = corridor_columns[0].min(left);
                corridor_columns[1] = corridor_columns[1].max(right);
            }
        }
        if blocked {
            let [left, right] = corridor_columns;
            let band =
                self.vertical_bypass(parent, [first.row, last.row], [left, right], records, work)?;
            return Ok(band.map(|band| Channel {
                caption_run: Some((Gap::row(parent, last.row), delta(Axis::Row))),
                ..band
            }));
        }
        Ok(Some(Channel {
            gap: Gap::row(parent, last.row),
            across: overlap.map(f64::to_bits),
            room: axis_room(&records[a], &records[b], Axis::Row),
            kind: ChannelKind::Direct,
            caption_run: None,
        }))
    }

    fn vertical_bypass(
        &self,
        parent: usize,
        [first, last]: [usize; 2],
        [left, right]: [f64; 2],
        records: &[SizedBlock],
        work: &OperationWorkMeter,
    ) -> Result<Option<Channel>> {
        let scope = &self.scopes[parent];
        for cut in [right, left] {
            if cut <= 0.0 || cut >= scope.column_end {
                continue;
            }
            let rows = &scope.rows[first..=last];
            let mut left_edge = f64::NEG_INFINITY;
            let mut right_edge = f64::INFINITY;
            for row in rows {
                work.charge(search_work(row.bodies.len()))?;
                let split = row
                    .bodies
                    .partition_point(|&body| self.cells[body].columns[0] < cut);
                if let Some(&body) = split.checked_sub(1).and_then(|i| row.bodies.get(i)) {
                    if self.cells[body].columns[1] > cut {
                        left_edge = f64::INFINITY;
                        break;
                    }
                    left_edge = left_edge.max(outward_edge(&records[body], Side::Right));
                }
                if let Some(&body) = row.bodies.get(split) {
                    right_edge = right_edge.min(-outward_edge(&records[body], Side::Left));
                }
            }
            // Intersect the open bands of all rows. Spaces contribute their authored width.
            let room = right_edge - left_edge;
            if room.is_finite() {
                return Ok(Some(Channel {
                    gap: Gap::column(parent, cut),
                    across: [first as u64, last as u64 + 1],
                    room,
                    kind: ChannelKind::Bypass,
                    caption_run: None,
                }));
            }
        }
        self.side_channel(parent, Side::Right, records, work)
    }

    fn local_gap(&self, node: usize, side: Side, records: &[SizedBlock]) -> Option<(Gap, f64)> {
        let cell = self.cells[node];
        let scope = &self.scopes[cell.parent];
        match side {
            Side::Top | Side::Bottom => {
                let cut = if side == Side::Top {
                    cell.row
                } else {
                    cell.row + 1
                };
                (cut > 0 && cut < scope.rows.len())
                    .then(|| (Gap::row(cell.parent, cut), scope.row_room[cut]))
            }
            Side::Left | Side::Right => {
                let row = &scope.rows[cell.row];
                let neighbor = if side == Side::Right {
                    row.bodies.get(cell.body_index + 1)
                } else {
                    cell.body_index
                        .checked_sub(1)
                        .and_then(|i| row.bodies.get(i))
                }?;
                let (cut, left, right) = if side == Side::Right {
                    (cell.columns[1], node, *neighbor)
                } else {
                    (cell.columns[0], *neighbor, node)
                };
                cut.is_finite().then(|| {
                    (
                        Gap::column(cell.parent, cut),
                        axis_room(&records[left], &records[right], Axis::Column),
                    )
                })
            }
        }
    }

    // A boundary with no local neighbor opens into the parent grid. Carry the
    // inset to the first cut that can move the obstacle in that direction.
    fn side_channel(
        &self,
        node: usize,
        side: Side,
        records: &[SizedBlock],
        work: &OperationWorkMeter,
    ) -> Result<Option<Channel>> {
        let start = outward_edge(&records[node], side);
        let mut current = node;
        while self.cells[current].depth > 0 {
            work.charge(1)?;
            let cell = self.cells[current];
            if let Some((gap, room)) = self.local_gap(current, side, records) {
                return Ok(Some(Channel {
                    gap,
                    across: cell.span(gap.axis.cross()),
                    room: room + (outward_edge(&records[current], side) - start),
                    kind: ChannelKind::Bypass,
                    caption_run: None,
                }));
            }
            current = cell.parent;
        }
        Ok(None)
    }

    fn channels(
        &self,
        ends: [usize; 2],
        records: &[SizedBlock],
        work: &OperationWorkMeter,
    ) -> Result<Vec<Channel>> {
        let siblings = match self.meeting(ends, work)? {
            ScopeMeeting::Siblings(siblings) => siblings,
            ScopeMeeting::Containment { frame, child } => {
                // The inner route needs a visible run between the ancestor wall and
                // its content. Grow the leading gap of that scope, below its title.
                let room = outward_edge(&records[frame], Side::Left)
                    - outward_edge(&records[child], Side::Left);
                return Ok(vec![Channel {
                    gap: Gap::column(frame, 0.0),
                    across: self.cells[child].span(Axis::Row),
                    room,
                    kind: ChannelKind::Containment(ends[usize::from(frame == ends[0])]),
                    caption_run: None,
                }]);
            }
        };
        let mut bands: Vec<_> = self
            .channel(ends, siblings, records, work)?
            .into_iter()
            .collect();
        let [a, b] = siblings.map(|index| self.cells[index]);
        let overlap = a.columns[0] < b.columns[1] && b.columns[0] < a.columns[1];
        for slot in 0..2 {
            let mut node = ends[slot];
            let peer = &records[ends[1 - slot]];
            let here = &records[node];
            let horizontal =
                a.row == b.row || (!overlap && (peer.x - here.x).abs() >= (peer.y - here.y).abs());
            let (forward, bypass) = if horizontal {
                (
                    if peer.x < here.x {
                        Side::Left
                    } else {
                        Side::Right
                    },
                    if peer.y <= here.y {
                        Side::Top
                    } else {
                        Side::Bottom
                    },
                )
            } else {
                (
                    if peer.y < here.y {
                        Side::Top
                    } else {
                        Side::Bottom
                    },
                    if peer.x < here.x {
                        Side::Left
                    } else {
                        Side::Right
                    },
                )
            };
            while node != siblings[slot] {
                work.charge(1)?;
                if self.local_gap(node, forward, records).is_some()
                    && let Some(band) = self.side_channel(node, bypass, records, work)?
                {
                    // An edge traversing several layers of the same band still uses one track.
                    work.charge(bands.len())?;
                    if let Some(existing) =
                        bands.iter_mut().find(|existing| existing.gap == band.gap)
                    {
                        existing.across[0] = existing.across[0].min(band.across[0]);
                        existing.across[1] = existing.across[1].max(band.across[1]);
                        existing.room = existing.room.min(band.room);
                        existing.kind = ChannelKind::Bypass;
                    } else {
                        bands.push(band);
                    }
                }
                node = self.cells[node].parent;
            }
        }
        Ok(bands)
    }

    fn reserve_loop(
        &self,
        node: usize,
        pocket: LoopPocket,
        records: &[SizedBlock],
        gaps: &mut BTreeMap<Gap, f64>,
        work: &OperationWorkMeter,
    ) -> Result<()> {
        let right = self.side_channel(node, Side::Right, records, work)?;
        if let Some(band) = right {
            reserve(gaps, band.gap, pocket.width - band.room);
        }
        if let Some(band) = self.side_channel(node, Side::Top, records, work)? {
            let height = if right.is_some() {
                pocket.height
            } else {
                pocket.row_only
            };
            reserve(gaps, band.gap, height - band.room);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Axis {
    Column,
    Row,
}

impl Axis {
    fn cross(self) -> Self {
        match self {
            Self::Column => Self::Row,
            Self::Row => Self::Column,
        }
    }
}

fn outward_edge(block: &SizedBlock, side: Side) -> f64 {
    match side {
        Side::Top => -block.y + block.height / 2.0,
        Side::Right => block.x + block.width / 2.0,
        Side::Bottom => block.y + block.height / 2.0,
        Side::Left => -block.x + block.width / 2.0,
    }
}

fn axis_room(first: &SizedBlock, last: &SizedBlock, axis: Axis) -> f64 {
    match axis {
        Axis::Column => (last.x - last.width / 2.0) - (first.x + first.width / 2.0),
        Axis::Row => (last.y - last.height / 2.0) - (first.y + first.height / 2.0),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Gap {
    scope: usize,
    axis: Axis,
    cut: u64,
}

impl Gap {
    fn column(scope: usize, before: f64) -> Self {
        Self {
            scope,
            axis: Axis::Column,
            cut: before.to_bits(),
        }
    }

    fn row(scope: usize, before: usize) -> Self {
        Self {
            scope,
            axis: Axis::Row,
            cut: before as u64,
        }
    }
}

#[derive(Clone, Copy)]
struct Channel {
    gap: Gap,
    across: [u64; 2],
    room: f64,
    kind: ChannelKind,
    caption_run: Option<(Gap, f64)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChannelKind {
    Direct,
    Bypass,
    Containment(usize),
}

struct GapUse {
    across: [u64; 2],
    room: f64,
    needs_room: bool,
    caption: f64,
    runway: f64,
    pitch: f64,
}

struct LoopPocket {
    width: f64,
    height: f64,
    row_only: f64,
}

#[derive(Default)]
struct LoopDemand {
    ports: BlockLoopPorts,
    required_radius: f64,
    next_outset: f64,
    exterior: [f64; 2],
}

fn reserve(gaps: &mut BTreeMap<Gap, f64>, gap: Gap, extra: f64) {
    if extra.is_finite() && extra > 0.0 {
        let current = gaps.entry(gap).or_default();
        *current = current.max(extra);
    }
}

fn search_work(len: usize) -> usize {
    1 + len.max(1).ilog2() as usize
}

fn required_extra(uses: &mut [GapUse], work: &OperationWorkMeter) -> Result<f64> {
    work.charge(uses.len().saturating_mul(search_work(uses.len())))?;
    uses.sort_unstable_by_key(|usage| usage.across);
    let mut active = BinaryHeap::<Reverse<(u64, usize)>>::new();
    let mut needed: f64 = 0.0;
    let mut tracks = 0;
    let mut room = f64::INFINITY;
    let mut caption: f64 = 0.0;
    let mut active_caption = 0.0;
    let mut runway: f64 = 0.0;
    let mut pitch: f64 = 0.0;
    let mut needs_room = false;
    // Independent runs along the same gap share its width. Only overlapping runs need parallel tracks.
    for (index, usage) in uses.iter().enumerate() {
        work.checkpoint(merman_model::OperationPhase::Layout)?;
        let [start, end] = usage.across;
        while let Some(&Reverse((end, previous))) = active.peek()
            && end <= start
        {
            active.pop();
            active_caption -= uses[previous].caption;
        }
        if active.is_empty() {
            if needs_room || tracks > 1 {
                needed = needed.max(caption + runway + tracks as f64 * pitch - room);
            }
            tracks = 0;
            room = f64::INFINITY;
            caption = 0.0;
            active_caption = 0.0;
            runway = 0.0;
            pitch = 0.0;
            needs_room = false;
        }
        active.push(Reverse((end, index)));
        tracks = tracks.max(active.len());
        room = room.min(usage.room);
        active_caption += usage.caption;
        caption = caption.max(active_caption);
        runway = runway.max(usage.runway);
        pitch = pitch.max(usage.pitch);
        needs_room |= usage.needs_room;
    }
    if needs_room || tracks > 1 {
        needed = needed.max(caption + runway + tracks as f64 * pitch - room);
    }
    Ok(needed)
}

pub(super) fn place(
    root: usize,
    records: &mut [SizedBlock],
    edges: &[BlockEdge],
    measured: &[MeasuredBlockEdge],
    spacing: Spacing,
    geometry: impl Fn(&SizedBlock) -> Result<BlockShapeGeometry>,
    work: &OperationWorkMeter,
) -> Result<()> {
    let mut grid = Grid::new(root, records, work)?;
    placement::place(root, records, &mut grid, spacing.padding, work)?;
    if measured.is_empty() {
        return Ok(());
    }
    let mut gaps = BTreeMap::new();
    let mut channels = HashMap::new();
    let mut uses = BTreeMap::<Gap, Vec<GapUse>>::new();
    let mut loops = BTreeMap::<usize, LoopDemand>::new();
    let mut grows_ports = false;
    for edge in measured {
        work.charge(1)?;
        let [a, b] = edge.endpoints;
        let authored = &edges[edge.occurrence];
        let terminals = [true, false]
            .map(|start| BlockEdgeMarkerGeometry::for_edge(authored, start, spacing.marker_theme));
        let markers =
            terminals.map(|marker| marker.map(|marker| marker.routing).unwrap_or_default());
        let [start, end] = markers;
        let marker_width = start.width.max(end.width);
        if a == b {
            let demand = loops.entry(a).or_default();
            let block = &records[a];
            let radius = (BlockLoopFootprint::RADIUS
                + BlockLoopFootprint::RADIUS_PITCH * demand.ports.count as f64)
                .min(block.width / 2.0)
                .min(block.height / 2.0)
                .max(1.0)
                + marker_width / 2.0
                + spacing.margin;
            let caption = edge
                .caption
                .map_or([0.0; 2], |size| size.map(|size| size + spacing.margin));
            grid.reserve_loop(
                a,
                LoopPocket {
                    width: radius + caption[0],
                    height: radius,
                    row_only: radius + caption[1],
                },
                records,
                &mut gaps,
                work,
            )?;
            demand.ports.add(markers);
            let has_caption = edge.caption.is_some();
            demand.required_radius = demand
                .required_radius
                .max(BlockLoopFootprint::compact_length(markers, has_caption) / TAU);
            let footprint = BlockLoopFootprint::new(
                markers,
                has_caption,
                spacing.margin,
                BlockLoopFootprint::stroke(authored.thickness, spacing.margin),
                demand.next_outset,
            );
            let reach = footprint.reach(edge.caption);
            demand.next_outset = footprint.next_outset(reach[0].max(reach[1]));
            // Leave a clear band between the painted envelope and the inflated walls.
            demand.exterior = reach.map(|reach| reach + 2.0 * spacing.margin);
            continue;
        }
        let pair = [a.min(b), a.max(b)];
        let has_composite = pair
            .into_iter()
            .any(|node| records[node].block_type == "composite");
        let marker_gap = BlockEdgeMarkerGeometry::straight_gap(markers);
        let bands = match channels.entry(pair) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(grid.channels(pair, records, work)?)
            }
        };
        work.charge(bands.len())?;
        for channel in bands.iter().filter(|channel| channel.room.is_finite()) {
            if let (ChannelKind::Containment(inner), Some([_, height])) =
                (channel.kind, edge.caption)
            {
                let cross = Axis::Row as usize;
                let growth = (height + 4.0 * spacing.margin - records[inner].height).max(0.0);
                let current = &mut grid.cells[inner].port_growth[cross];
                *current = current.max(growth);
                grows_ports |= growth > 0.0;
            }
            // The bypass band supplies crosswise clearance. Grow the run itself only when its
            // existing span is too short for the measured caption.
            if let (Some((gap, length)), Some(caption)) = (channel.caption_run, edge.caption) {
                reserve(
                    &mut gaps,
                    gap,
                    caption[gap.axis as usize] + 2.0 * spacing.margin - length,
                );
            }
            let collapsed = channel.room <= 0.0
                || (spacing.padding == 0.0 && channel.room < 2.0 * spacing.margin);
            if channel.kind != ChannelKind::Bypass
                && channel.caption_run.is_none()
                && edge.caption.is_none()
            {
                // A collapsed straight seam needs room for the markers and a visible shaft.
                // For an existing composite seam, preserve its width if the marker ink fits.
                let minimum_gap = if collapsed {
                    let across = channel.gap.axis.cross();
                    let span = (marker_width + 2.0 * spacing.margin).max(spacing.pitch);
                    for node in pair {
                        let block = &records[node];
                        let face = [block.width, block.height][across as usize];
                        let growth = (span.next_up() - face).max(0.0);
                        let current = &mut grid.cells[node].port_growth[across as usize];
                        *current = current.max(growth);
                        grows_ports |= growth > 0.0;
                    }
                    marker_gap + 2.0 * spacing.margin
                } else if has_composite && marker_gap > spacing.padding {
                    marker_gap
                } else {
                    0.0
                };
                reserve(&mut gaps, channel.gap, minimum_gap - channel.room);
            }
            uses.entry(channel.gap).or_default().push(GapUse {
                across: channel.across,
                room: channel.room,
                needs_room: channel.kind == ChannelKind::Bypass
                    || edge.caption.is_some()
                    || (collapsed && channel.caption_run.is_some()),
                caption: edge
                    .caption
                    .map_or(0.0, |size| size[channel.gap.axis as usize]),
                runway: terminals
                    .map(|marker| marker.map_or(MIN_MARKER_LEAD, BlockEdgeMarkerGeometry::runway))
                    .into_iter()
                    .sum::<f64>()
                    + 2.0 * spacing.margin,
                pitch: spacing.pitch.max(marker_width + spacing.margin),
            });
        }
    }
    for (gap, mut uses) in uses {
        reserve(&mut gaps, gap, required_extra(&mut uses, work)?);
    }
    for (node, demand) in loops {
        work.charge(1)?;
        let block = &records[node];
        let shape = geometry(block)?;
        let (x0, y0, x1, y1) = shape.rendered_extents();
        let [body_width, body_height] = [x1 - x0, y1 - y0];
        let count = demand.ports.count;
        let rectangle = match shape.boundary {
            BlockShapeBoundary::Rectangle { radius, kind, .. } => Some(
                spacing
                    .native_radii
                    .map_or(radius, |(node, group)| match kind {
                        BlockRectangleKind::Basic => node,
                        BlockRectangleKind::Composite => group,
                    }),
            ),
            _ => None,
        };
        let tight_text = match shape.boundary {
            BlockShapeBoundary::Circle { radius, .. } => {
                let diagonal = block.label_width.hypot(block.label_height);
                diagonal > 0.0 && radius - diagonal / 2.0 < spacing.margin
            }
            _ => [
                (body_width, block.label_width),
                (body_height, block.label_height),
            ]
            .into_iter()
            .any(|(body, text)| text > 0.0 && body - text < 2.0 * spacing.margin),
        };
        // The circumference can fit both marker chords and still leave no clear
        // approach past text at the outline. Repeated rectangular loops also need
        // straight faces for their ordered exterior lanes.
        let needs_exterior = body_width.min(body_height) / 2.0 < demand.required_radius
            || tight_text
            || (rectangle.is_some() && count > 1);
        if !needs_exterior {
            continue;
        }
        let [width, height] = demand.exterior;
        grid.reserve_loop(
            node,
            LoopPocket {
                width,
                height,
                row_only: height,
            },
            records,
            &mut gaps,
            work,
        )?;
        if let Some(radius) = rectangle {
            let corner_room = if count == 1 { 0.0 } else { 2.0 * radius };
            let span = demand.ports.span(spacing.margin) + corner_room + spacing.margin;
            let growth = [block.width, block.height].map(|size| (span - size).max(0.0));
            for (current, extra) in grid.cells[node].port_growth.iter_mut().zip(growth) {
                *current = current.max(extra);
            }
            grows_ports |= growth.into_iter().any(|extra| extra > 0.0);
        }
    }
    if gaps.is_empty() && !grows_ports {
        return Ok(());
    }
    placement::reflow(root, records, &grid, gaps, work)
}
