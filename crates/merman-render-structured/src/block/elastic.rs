//! Reserve routing room in the placed grid before resolving final shape contours.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::f64::consts::TAU;

use merman_model::families::block::{BlockEdge, BlockEdgeThickness};
use merman_render_core::{
    Result,
    resources::OperationWorkMeter,
    route_types::{MIN_MARKER_LEAD, Marker},
    svg_edge_parity::markers::BaseEdgeMarkerKind,
};

use super::{
    BlockCssThemeBinding, BlockEdgeMarkerGeometry, BlockRectangleKind, BlockShapeBoundary,
    BlockShapeGeometry, MeasuredBlockEdge, SizedBlock, calculate_block_position, filled_columns,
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
        self.marker_width.max(2.0 * margin) + margin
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
        let [start, end] = markers.map(marker_runway);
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

fn marker_runway(marker: Marker) -> f64 {
    marker.trim + marker.depth.max(MIN_MARKER_LEAD)
}

fn routing_markers(edge: &BlockEdge) -> [Marker; 2] {
    [true, false].map(|start| {
        let arrow = if start {
            &edge.arrow_type_start
        } else {
            &edge.arrow_type_end
        };
        BaseEdgeMarkerKind::from_arrow(arrow.as_deref(), start)
            .and_then(BlockEdgeMarkerGeometry::from_kind)
            .map(|marker| marker.routing)
            .unwrap_or_default()
    })
}

pub(super) struct Spacing {
    padding: f64,
    pitch: f64,
    margin: f64,
    native_radii: Option<(f64, f64)>,
}

impl Spacing {
    pub(super) fn new(
        padding: f64,
        edge_spacing: f64,
        css: &BlockCssThemeBinding,
        native_radii: Option<(f64, f64)>,
    ) -> Self {
        let stroke = css.edge_stroke_width_px.unwrap_or(2.0).max(0.0);
        Self {
            padding,
            pitch: edge_spacing.max(stroke + 6.0),
            margin: stroke.max(2.0),
            native_radii,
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

struct Row {
    top: f64,
    bottom: f64,
    bodies: Vec<usize>,
}

#[derive(Default)]
struct Scope {
    rows: Vec<Row>,
    row_room: Vec<f64>,
    column_end: f64,
}

impl Scope {
    fn measure_row_room(&mut self) {
        let (Some(first), Some(last)) = (self.rows.first(), self.rows.last()) else {
            return;
        };
        // Consecutive rows of authored spaces contribute to the same clear band.
        let mut bottom = first.top;
        for row in &self.rows {
            self.row_room.push(bottom);
            if !row.bodies.is_empty() {
                bottom = row.bottom;
            }
        }
        let mut top = last.bottom;
        for (row, room) in self.rows.iter().zip(&mut self.row_room).rev() {
            if !row.bodies.is_empty() {
                top = row.top;
            }
            *room = top - *room;
        }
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
                let top = child_block.y - child_block.height / 2.0;
                let bottom = child_block.y + child_block.height / 2.0;
                if previous_row != Some(row) {
                    scope.rows.push(Row {
                        top,
                        bottom,
                        bodies: Vec::new(),
                    });
                    previous_row = Some(row);
                }
                let row_index = scope.rows.len() - 1;
                let row = &mut scope.rows[row_index];
                row.top = row.top.min(top);
                row.bottom = row.bottom.max(bottom);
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
            scope.measure_row_room();
            stack.extend(block.children.iter().rev().copied());
        }
        Ok(grid)
    }

    // Lift endpoints to the direct children meeting in their nearest common container.
    fn siblings(
        &self,
        [mut a, mut b]: [usize; 2],
        work: &OperationWorkMeter,
    ) -> Result<Option<[usize; 2]>> {
        while a != b {
            work.charge(1)?;
            let [left, right] = [self.cells[a], self.cells[b]];
            if left.depth == right.depth && left.parent == right.parent {
                return Ok(Some([a, b]));
            }
            if left.depth >= right.depth {
                a = left.parent;
            }
            if right.depth >= left.depth {
                b = right.parent;
            }
        }
        // An edge to one's own container does not cross between its sibling slots.
        Ok(None)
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
        records: &[SizedBlock],
        padding: f64,
        work: &OperationWorkMeter,
    ) -> Result<Option<Channel>> {
        let Some([a, b]) = self.siblings(ends, work)? else {
            return Ok(None);
        };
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
                    bypass: false,
                    caption_run: None,
                }));
            }
            return Ok(scope.nearby_row_cut(first.row).map(|cut| Channel {
                gap: Gap::row(parent, cut),
                across: columns.map(f64::to_bits),
                room: scope.row_room[cut],
                bypass: true,
                caption_run: Some(horizontal_run),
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
                bypass: blocked,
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
            let cut = if right < scope.column_end {
                right
            } else if left > 0.0 {
                left
            } else {
                return Ok(None);
            };
            return Ok(Some(Channel {
                gap: Gap::column(parent, cut),
                across: [first.row as u64, last.row as u64 + 1],
                room: padding,
                bypass: true,
                caption_run: Some((Gap::row(parent, last.row), delta(Axis::Row))),
            }));
        }
        Ok(Some(Channel {
            gap: Gap::row(parent, last.row),
            across: overlap.map(f64::to_bits),
            room: axis_room(&records[a], &records[b], Axis::Row),
            bypass: false,
            caption_run: None,
        }))
    }

    fn reserve_loop(
        &self,
        node: usize,
        pocket: LoopPocket,
        padding: f64,
        records: &[SizedBlock],
        gaps: &mut BTreeMap<Gap, f64>,
    ) {
        let cell = self.cells[node];
        let scope = &self.scopes[cell.parent];
        let [left, right] = cell.columns;
        let right_cut = (right.is_finite() && right < scope.column_end).then_some(right);
        let above_cut = (cell.row > 0).then_some(cell.row);
        let column_cut = right_cut.or_else(|| (above_cut.is_none() && left > 0.0).then_some(left));
        let row_cut = above_cut.or_else(|| {
            (column_cut.is_none() && cell.row + 1 < scope.rows.len()).then_some(cell.row + 1)
        });
        if let Some(cut) = column_cut {
            let row = &scope.rows[cell.row];
            let room = if right_cut.is_some() {
                row.bodies
                    .get(cell.body_index + 1)
                    .map(|&next| axis_room(&records[node], &records[next], Axis::Column))
            } else {
                cell.body_index
                    .checked_sub(1)
                    .map(|prev| axis_room(&records[row.bodies[prev]], &records[node], Axis::Column))
            };
            reserve(
                gaps,
                Gap::column(cell.parent, cut),
                pocket.width - room.unwrap_or(padding),
            );
        }
        if let Some(cut) = row_cut {
            let height = if column_cut.is_none() {
                pocket.row_only
            } else {
                pocket.height
            };
            reserve(
                gaps,
                Gap::row(cell.parent, cut),
                height - scope.row_room[cut],
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Axis {
    Column,
    Row,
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
    bypass: bool,
    caption_run: Option<(Gap, f64)>,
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
    let mut active = BinaryHeap::new();
    let mut needed: f64 = 0.0;
    let mut tracks = 0;
    let mut room = f64::INFINITY;
    let mut caption: f64 = 0.0;
    let mut runway: f64 = 0.0;
    let mut pitch: f64 = 0.0;
    let mut needs_room = false;
    // Independent runs along the same gap share its width. Only overlapping runs need parallel tracks.
    for usage in uses {
        work.checkpoint(merman_model::OperationPhase::Layout)?;
        let [start, end] = usage.across;
        while active.peek().is_some_and(|&Reverse(end)| end <= start) {
            active.pop();
        }
        if active.is_empty() {
            if needs_room || tracks > 1 {
                needed = needed.max(caption + runway + tracks as f64 * pitch - room);
            }
            tracks = 0;
            room = f64::INFINITY;
            caption = 0.0;
            runway = 0.0;
            pitch = 0.0;
            needs_room = false;
        }
        active.push(Reverse(end));
        tracks = tracks.max(active.len());
        room = room.min(usage.room);
        caption = caption.max(usage.caption);
        runway = runway.max(usage.runway);
        pitch = pitch.max(usage.pitch);
        needs_room |= usage.needs_room;
    }
    if needs_room || tracks > 1 {
        needed = needed.max(caption + runway + tracks as f64 * pitch - room);
    }
    Ok(needed)
}

pub(super) fn expand(
    root: usize,
    records: &mut [SizedBlock],
    edges: &[BlockEdge],
    measured: &[MeasuredBlockEdge],
    spacing: Spacing,
    geometry: impl Fn(&SizedBlock) -> Result<BlockShapeGeometry>,
    work: &OperationWorkMeter,
) -> Result<()> {
    if measured.is_empty() {
        return Ok(());
    }
    let mut grid = Grid::new(root, records, work)?;
    let mut gaps = BTreeMap::new();
    let mut channels = HashMap::new();
    let mut uses = BTreeMap::<Gap, Vec<GapUse>>::new();
    let mut loops = BTreeMap::<usize, LoopDemand>::new();
    for edge in measured {
        work.charge(1)?;
        let [a, b] = edge.endpoints;
        let authored = &edges[edge.occurrence];
        let markers = routing_markers(authored);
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
                spacing.padding,
                records,
                &mut gaps,
            );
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
        let channel = match channels.entry(pair) {
            std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                *entry.insert(grid.channel(pair, records, spacing.padding, work)?)
            }
        };
        let Some(channel) = channel.filter(|channel| channel.room.is_finite()) else {
            continue;
        };
        // The bypass band supplies crosswise clearance. Grow the run itself only when its
        // existing span is too short for the measured caption.
        if let (Some((gap, length)), Some(caption)) = (channel.caption_run, edge.caption) {
            reserve(
                &mut gaps,
                gap,
                caption[gap.axis as usize] + 2.0 * spacing.margin - length,
            );
        }
        uses.entry(channel.gap).or_default().push(GapUse {
            across: channel.across,
            room: channel.room,
            needs_room: channel.bypass || edge.caption.is_some(),
            caption: edge
                .caption
                .map_or(0.0, |size| size[channel.gap.axis as usize]),
            runway: marker_runway(start) + marker_runway(end) + 2.0 * spacing.margin,
            pitch: spacing.pitch.max(marker_width + spacing.margin),
        });
    }
    for (gap, mut uses) in uses {
        reserve(&mut gaps, gap, required_extra(&mut uses, work)?);
    }
    let mut grows_ports = false;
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
        let tight_text = rectangle.is_some()
            && ((block.label_width > 0.0 && body_width - block.label_width < 2.0 * spacing.margin)
                || (block.label_height > 0.0
                    && body_height - block.label_height < 2.0 * spacing.margin));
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
            spacing.padding,
            records,
            &mut gaps,
        );
        if let Some(radius) = rectangle {
            let corner_room = if count == 1 { 0.0 } else { 2.0 * radius };
            let span = demand.ports.span(spacing.margin) + corner_room + spacing.margin;
            let growth = [block.width, block.height].map(|size| (span - size).max(0.0));
            grid.cells[node].port_growth = growth;
            grows_ports |= growth.into_iter().any(|extra| extra > 0.0);
        }
    }
    if gaps.is_empty() && !grows_ports {
        return Ok(());
    }
    placement::reflow(root, records, grid, gaps, work)
}
