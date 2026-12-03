//! Place the Shoal Block grid and reserve routing room before resolving final contours.

use std::f64::consts::TAU;
use std::hash::{BuildHasherDefault, DefaultHasher};
use std::sync::Arc;

use super::{
    BlockEdgeMarkerGeometry, BlockEdgeMarkerTheme, BlockLayoutPolicy, BlockRectangleKind,
    BlockShapeBoundary, BlockShapeGeometry, BlockTypographyThemePlan, MeasuredBlockEdge,
    SHOAL_LONG_TRACK_CLEARANCE, SHOAL_MIN_NODE_CLEARANCE, SHOAL_ROUGH_SHAFT_OUTSET, SizedBlock,
    allocation_failed, calculate_block_position, filled_columns, try_push, try_vec,
};
use indexmap::IndexMap;
use merman_model::families::block::{BlockEdge, BlockEdgeThickness};
use merman_render_core::{
    Error, Result,
    layout_work::OperationLayoutWorkControl,
    resources::OperationWorkMeter,
    route_types::{MIN_MARKER_LEAD, Marker, Side},
};
use merman_theme_contract::v2::EdgeStyle;

#[path = "elastic_demand.rs"]
mod demand;
#[path = "elastic_placement.rs"]
mod placement;

use demand::{Caption, GapUse, HorizontalRun};

type GridMap<K, V> = IndexMap<K, V, BuildHasherDefault<DefaultHasher>>;
type GapUses = GridMap<Gap, Vec<GapUse>>;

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
    stroke: f64,
    native_radii: Option<(f64, f64)>,
    marker_theme: BlockEdgeMarkerTheme,
    policy: BlockLayoutPolicy,
    orthogonal: bool,
}

#[doc(hidden)]
pub fn block_frame_inset(radius: f64, margin: f64) -> f64 {
    (1.0 - std::f64::consts::FRAC_1_SQRT_2) * radius + margin
}

impl Spacing {
    pub(super) fn new(
        padding: f64,
        edge_spacing: f64,
        native_radii: Option<(f64, f64)>,
        typography: &BlockTypographyThemePlan,
    ) -> Self {
        let stroke = typography
            .css_binding()
            .edge_stroke_width_px
            .unwrap_or(2.0)
            .max(0.0);
        Self {
            padding,
            pitch: edge_spacing.max(stroke + 6.0),
            margin: stroke.max(super::SHOAL_CAPTION_OUTSET),
            stroke,
            native_radii,
            marker_theme: typography.edge_marker_theme(),
            policy: typography.layout_policy(),
            orthogonal: typography
                .native()
                .is_some_and(|style| style.form.edge_style == EdgeStyle::Orthogonal),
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
    circle_diameter: f64,
}

impl Cell {
    fn span(self, axis: Axis) -> [u64; 2] {
        match axis {
            // Nonnegative finite Number positions sort numerically by their bit patterns.
            Axis::Column => self.columns.map(f64::to_bits),
            Axis::Row => [self.row as u64, self.row as u64 + 1],
        }
    }

    fn fit_circle(
        &mut self,
        block: &SizedBlock,
        shape: &BlockShapeGeometry,
        required: f64,
    ) -> bool {
        let radius = match shape.boundary {
            BlockShapeBoundary::Circle { radius, .. } => radius,
            BlockShapeBoundary::DoubleCircle { outer_radius, .. } => outer_radius,
            _ => return false,
        };
        if required <= 2.0 * radius {
            return false;
        }
        self.circle_diameter = self.circle_diameter.max(required);
        for (current, size) in self.port_growth.iter_mut().zip([block.width, block.height]) {
            *current = current.max(required - size);
        }
        true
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
    column_origin: f64,
    column_step: f64,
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
    fn measure_row_room(&mut self, padding: f64) -> Result<()> {
        // Accumulate each band from padding and blank rows so equal authored
        // gaps stay equal when a shape changes the positioned row coordinates.
        self.row_room = try_vec(self.rows.len())?;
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
        Ok(())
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
        let mut cells = try_vec(records.len())?;
        cells.resize(records.len(), Cell::default());
        let mut scopes = try_vec(records.len())?;
        scopes.resize_with(records.len(), Scope::default);
        let mut grid = Self {
            order: try_vec(records.len())?,
            cells,
            scopes,
        };
        let mut stack = try_vec(records.len())?;
        stack.push(root);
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
                    try_push(&mut scope.rows, Row::default())?;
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
                    circle_diameter: 0.0,
                };
                scope.column_end = scope.column_end.max(columns[1]);
                if child_block.block_type != "space" {
                    try_push(&mut row.bodies, child)?;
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
                    diagonal_turn: false,
                }));
            }
            let band = if let Some(cut) = scope.nearby_row_cut(first.row) {
                Some(Channel {
                    gap: Gap::row(parent, cut),
                    across: columns.map(f64::to_bits),
                    room: scope.row_room[cut],
                    kind: ChannelKind::Bypass,
                    caption_run: None,
                    diagonal_turn: false,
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
                diagonal_turn: true,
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
            diagonal_turn: false,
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
            if let Some(room) = self.column_room(&scope.rows[first..=last], cut, records, work)? {
                return Ok(Some(Channel {
                    gap: Gap::column(parent, cut),
                    across: [first as u64, last as u64 + 1],
                    room,
                    kind: ChannelKind::Bypass,
                    caption_run: None,
                    diagonal_turn: false,
                }));
            }
        }
        self.side_channel(parent, Side::Right, records, work)
    }

    fn column_room(
        &self,
        rows: &[Row],
        cut: f64,
        records: &[SizedBlock],
        work: &OperationWorkMeter,
    ) -> Result<Option<f64>> {
        let mut left_edge = f64::NEG_INFINITY;
        let mut right_edge = f64::INFINITY;
        for row in rows {
            work.charge(search_work(row.bodies.len()))?;
            let split = row
                .bodies
                .partition_point(|&body| self.cells[body].columns[0] < cut);
            if let Some(&body) = split.checked_sub(1).and_then(|i| row.bodies.get(i)) {
                if self.cells[body].columns[1] > cut {
                    return Ok(None);
                }
                left_edge = left_edge.max(outward_edge(&records[body], Side::Right));
            }
            if let Some(&body) = row.bodies.get(split) {
                right_edge = right_edge.min(-outward_edge(&records[body], Side::Left));
            }
        }
        // Intersect the open bands of all rows. Spaces contribute their authored width.
        let room = right_edge - left_edge;
        Ok(room.is_finite().then_some(room))
    }

    fn diagonal_cuts(
        &self,
        siblings: [usize; 2],
        records: &[SizedBlock],
        work: &OperationWorkMeter,
    ) -> Result<Vec<(Gap, f64)>> {
        let [first, last] = siblings.map(|index| self.cells[index]);
        let parent = first.parent;
        let scope = &self.scopes[parent];
        let [left, right] = if first.columns[0] < last.columns[0] {
            [first, last]
        } else {
            [last, first]
        };
        let [lo, hi] = [left.columns[1], right.columns[0]];
        if !(0.0 < lo && lo <= hi && hi < scope.column_end) {
            return Ok(Vec::new());
        }
        let rows = &scope.rows[first.row + 1..last.row];
        let mut cuts = try_vec(2)?;
        cuts.extend([lo.to_bits(), hi.to_bits()]);
        for row in rows {
            work.charge(2 * search_work(row.bodies.len()))?;
            let first = row
                .bodies
                .partition_point(|&body| self.cells[body].columns[1] < lo);
            let end = row
                .bodies
                .partition_point(|&body| self.cells[body].columns[0] <= hi);
            work.charge(end - first)?;
            for &body in &row.bodies[first..end] {
                for cut in self.cells[body].columns {
                    if (lo..=hi).contains(&cut) {
                        try_push(&mut cuts, cut.to_bits())?;
                    }
                }
            }
        }
        // Candidate cuts are real slot boundaries, even for very large authored spans.
        work.charge(cuts.len().saturating_mul(search_work(cuts.len())))?;
        cuts.sort_unstable();
        cuts.dedup();
        let mut candidates = try_vec(cuts.len())?;
        for cut in cuts.into_iter().map(f64::from_bits) {
            work.charge(1)?;
            if let Some(room) = self.column_room(rows, cut, records, work)? {
                candidates.push((Gap::column(parent, cut), room));
            }
        }
        Ok(candidates)
    }

    fn diagonal_gutter(
        &self,
        diagonal: &mut DiagonalChannel,
        reservations: &mut GapReservations,
        records: &[SizedBlock],
        minimum: f64,
        work: &OperationWorkMeter,
    ) -> Result<Option<(Gap, f64)>> {
        if diagonal.candidates.is_none() {
            diagonal.candidates = Some(self.diagonal_cuts(diagonal.siblings, records, work)?);
        }
        let candidates = diagonal.candidates.as_deref().unwrap_or_default();
        if candidates.len() <= 1 {
            return Ok(candidates.first().copied());
        }
        let [first, last] = diagonal.siblings.map(|index| self.cells[index]);
        let [left, right] = if first.columns[0] < last.columns[0] {
            [first, last]
        } else {
            [last, first]
        };
        let [lo, hi] = [left.columns[1], right.columns[0]];
        let across = [first.row as u64 + 1, last.row as u64];
        let rows = self.scopes[first.parent].rows.len();
        let mut best = None;
        for &(gap, room) in candidates {
            work.charge(1)?;
            let cut = f64::from_bits(gap.cut);
            let (load, tracks) = reservations.load(gap, across, rows, work)?;
            let score = (
                load,
                room < minimum,
                (cut - lo).min(hi - cut).to_bits(),
                tracks,
                demand::drawing_key(-room),
                gap.cut,
            );
            if best.is_none_or(|(old, _, _)| score < old) {
                best = Some((score, gap, room));
            }
        }
        Ok(best.map(|(_, gap, room)| (gap, room)))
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
                    diagonal_turn: false,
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
    ) -> Result<EdgeChannels> {
        let siblings @ [a, b] = match self.meeting(ends, work)? {
            ScopeMeeting::Siblings(siblings) => siblings,
            ScopeMeeting::Containment { frame, child } => {
                // The inner route needs a visible run between the ancestor wall and
                // its content. Grow the leading gap of that scope, below its title.
                let room = outward_edge(&records[frame], Side::Left)
                    - outward_edge(&records[child], Side::Left);
                let mut bands = try_vec(1)?;
                bands.push(Channel {
                    gap: Gap::column(frame, 0.0),
                    across: self.cells[child].span(Axis::Row),
                    room,
                    kind: ChannelKind::Containment(ends[usize::from(frame == ends[0])]),
                    caption_run: None,
                    diagonal_turn: false,
                });
                return Ok(EdgeChannels {
                    bands,
                    diagonal: None,
                    exterior_row: false,
                    containment_apron: Some(ContainmentApron {
                        frame,
                        branch: child,
                        count: 0,
                        runway: 0.0,
                        pitch: 0.0,
                    }),
                });
            }
        };
        let order = |index: usize| (self.cells[index].row, self.cells[index].body_index);
        let ordered = if order(a) <= order(b) { [a, b] } else { [b, a] };
        let primary = self.channel(ends, ordered, records, work)?;
        let mut bands = try_vec(usize::from(primary.is_some()))?;
        bands.extend(primary);
        let [first, last] = ordered.map(|index| self.cells[index]);
        let [a, b] = [a, b].map(|index| self.cells[index]);
        let overlap = a.columns[0] < b.columns[1] && b.columns[0] < a.columns[1];
        let diagonal_collapsed_turn = primary
            .as_ref()
            .is_some_and(|channel| channel.diagonal_turn && channel.room <= 0.0);
        let exterior_row = (primary.is_none()
            && ((first.row == last.row
                && first.columns[1] <= last.columns[0]
                && last.body_index - first.body_index > 1)
                || (!overlap && first.row != last.row)))
            || diagonal_collapsed_turn;
        let diagonal = (!overlap && a.row.abs_diff(b.row) >= 2).then_some(DiagonalChannel {
            siblings: ordered,
            candidates: None,
        });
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
                        try_push(&mut bands, band)?;
                    }
                }
                node = self.cells[node].parent;
            }
        }
        Ok(EdgeChannels {
            exterior_row: exterior_row && (bands.is_empty() || diagonal_collapsed_turn),
            bands,
            diagonal,
            containment_apron: None,
        })
    }

    fn horizontal_run(
        &self,
        channel: Channel,
        pair: [usize; 2],
        records: &[SizedBlock],
    ) -> HorizontalRun {
        let [a, b] = pair.map(|index| &records[index]);
        let fixed = channel.kind == ChannelKind::Direct && channel.caption_run.is_none();
        let scope = &self.scopes[channel.gap.scope];
        let columns = channel.across.map(f64::from_bits);
        let column_x = |column: f64| scope.column_origin + column * scope.column_step;
        let [left, right] = columns.map(column_x);
        let within_band = |x: f64| x.max(left).min(right);
        if fixed {
            let center = within_band(a.x.midpoint(b.x));
            HorizontalRun::new([center; 2], false)
        } else {
            let [first, last] = if a.x <= b.x { [a, b] } else { [b, a] };
            let start = within_band(first.x);
            let end = within_band(last.x);
            if start < end {
                HorizontalRun::new([start, end], true)
            } else {
                // A bypass at an ancestor may have both endpoints in its one cell.
                HorizontalRun::new([left, right], true)
            }
        }
    }

    fn reserve_diagonal(
        &self,
        diagonal: &mut Option<DiagonalChannel>,
        mut demand: EdgeDemand,
        records: &[SizedBlock],
        reservations: &mut GapReservations,
        work: &OperationWorkMeter,
    ) -> Result<Option<[Gap; 3]>> {
        let Some(channel) = diagonal else {
            return Ok(None);
        };
        let Some((gutter, room)) =
            self.diagonal_gutter(channel, reservations, records, demand.gutter_minimum, work)?
        else {
            // An empty candidate set remains empty until the grid is reflowed.
            *diagonal = None;
            return Ok(None);
        };
        let siblings = channel.siblings;
        let [first, last] = siblings.map(|index| self.cells[index]);
        let caption = demand.caption.take();
        let mut usage = demand.usage(
            gutter,
            [first.row as u64 + 1, last.row as u64],
            None,
            (room, true),
            (0.0, demand.gutter_minimum),
        );
        usage.shared_gutter_minimum = demand.shared_gutter_minimum;
        reservations.push(gutter, usage, work)?;
        let scope = &self.scopes[first.parent];
        let cut_x = scope.column_origin + f64::from_bits(gutter.cut) * scope.column_step;
        let [a, b] = siblings.map(|index| records[index].x);
        let runs = [(cut_x - a).abs(), (b - cut_x).abs()];
        let caption_slot = usize::from(runs[1] >= runs[0]);
        if let Some([width, _]) = caption {
            reserve(
                &mut reservations.growth,
                gutter,
                width + 2.0 * demand.clearance - runs[caption_slot],
                work,
            )?;
        }
        let rows = [first.row + 1, last.row].map(|cut| Gap::row(first.parent, cut));
        for (slot, (x, gap)) in [a, b].into_iter().zip(rows).enumerate() {
            let mut leg = demand;
            if slot == caption_slot {
                leg.caption = caption;
            }
            reservations.push(
                gap,
                leg.usage(
                    gap,
                    [0; 2],
                    Some(HorizontalRun::new([x, cut_x], true)),
                    (scope.row_room[gap.cut as usize], true),
                    (0.0, leg.turn_runway),
                ),
                work,
            )?;
        }
        Ok(Some([gutter, rows[0], rows[1]]))
    }

    fn reserve_loop(
        &self,
        node: usize,
        pocket: LoopPocket,
        records: &[SizedBlock],
        gaps: &mut GridMap<Gap, f64>,
        work: &OperationWorkMeter,
    ) -> Result<()> {
        let cell = self.cells[node];
        let [block, parent] = [node, cell.parent].map(|index| &records[index]);
        if self.loop_enclosure(node, records).is_some() {
            let right = self
                .local_gap(node, Side::Right, records)
                .unwrap_or_else(|| {
                    (
                        Gap::column(cell.parent, cell.columns[1]),
                        outward_edge(parent, Side::Right) - outward_edge(block, Side::Right),
                    )
                });
            let top = self.local_gap(node, Side::Top, records).unwrap_or_else(|| {
                let frame_room = outward_edge(parent, Side::Top) - outward_edge(block, Side::Top);
                let title = if parent.label_width > 0.0 && parent.label_height > 0.0 {
                    (self.scopes[cell.parent].top_inset + parent.label_height) / 2.0
                } else {
                    0.0
                };
                (Gap::row(cell.parent, cell.row), frame_room - title)
            });
            reserve(gaps, right.0, pocket.width - right.1, work)?;
            reserve(gaps, top.0, pocket.height - top.1, work)?;
            return Ok(());
        }
        let right = self.side_channel(node, Side::Right, records, work)?;
        if let Some(band) = right {
            reserve(gaps, band.gap, pocket.width - band.room, work)?;
        }
        if let Some(band) = self.side_channel(node, Side::Top, records, work)? {
            let height = if right.is_some() {
                pocket.height
            } else {
                pocket.row_only
            };
            reserve(gaps, band.gap, height - band.room, work)?;
        }
        Ok(())
    }

    fn loop_enclosure(&self, node: usize, records: &[SizedBlock]) -> Option<usize> {
        let parent = self.cells[node].parent;
        (self.cells[parent].depth > 0 && records[parent].block_type == "composite")
            .then_some(parent)
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq, PartialOrd, Ord)]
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

#[derive(Clone, Copy, Hash, PartialEq, Eq, PartialOrd, Ord)]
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
    diagonal_turn: bool,
}

struct EdgeChannels {
    bands: Vec<Channel>,
    diagonal: Option<DiagonalChannel>,
    exterior_row: bool,
    containment_apron: Option<ContainmentApron>,
}

struct ContainmentApron {
    frame: usize,
    branch: usize,
    count: usize,
    runway: f64,
    pitch: f64,
}

struct DiagonalChannel {
    siblings: [usize; 2],
    candidates: Option<Vec<(Gap, f64)>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChannelKind {
    Direct,
    Bypass,
    Containment(usize),
}

#[derive(Clone, Copy)]
struct EdgeDemand {
    caption: Option<[f64; 2]>,
    pitch: f64,
    clearance: f64,
    runway: f64,
    turn_runway: f64,
    gutter_minimum: f64,
    shared_gutter_minimum: f64,
}

impl EdgeDemand {
    fn usage(
        self,
        gap: Gap,
        across: [u64; 2],
        horizontal: Option<HorizontalRun>,
        (room, needs_room): (f64, bool),
        (runway, minimum): (f64, f64),
    ) -> GapUse {
        GapUse {
            across,
            horizontal,
            room,
            needs_room,
            caption: self.caption.map(|size| Caption {
                length: size[gap.axis.cross() as usize],
                cross_size: size[gap.axis as usize],
            }),
            runway,
            minimum,
            pitch: self.pitch,
            shared_gutter_minimum: 0.0,
        }
    }
}

#[derive(Default)]
struct GapReservations {
    growth: GridMap<Gap, f64>,
    uses: GapUses,
    loads: GridMap<Gap, TrackLoad>,
}

impl GapReservations {
    fn push(&mut self, gap: Gap, usage: GapUse, work: &OperationWorkMeter) -> Result<()> {
        work.charge(1)?;
        if let Some(load) = self.loads.get_mut(&gap) {
            load.add(usage.across, work)?;
        }
        self.uses.try_reserve(1).map_err(allocation_failed)?;
        try_push(self.uses.entry(gap).or_default(), usage)
    }

    fn load(
        &mut self,
        gap: Gap,
        across: [u64; 2],
        rows: usize,
        work: &OperationWorkMeter,
    ) -> Result<(usize, usize)> {
        let uses = self.uses.get(&gap).map_or(&[][..], Vec::as_slice);
        if !self.loads.contains_key(&gap) {
            work.charge(1)?;
            self.loads.try_reserve(1).map_err(allocation_failed)?;
            let mut load = TrackLoad {
                limit: rows.saturating_add(1),
                bins: GridMap::default(),
            };
            for usage in uses {
                load.add(usage.across, work)?;
            }
            self.loads.insert(gap, load);
        }
        Ok((self.loads[&gap].overlap(across, work)?, uses.len()))
    }
}

struct TrackLoad {
    limit: usize,
    bins: GridMap<usize, [usize; 2]>,
}

impl TrackLoad {
    fn add(&mut self, across: [u64; 2], work: &OperationWorkMeter) -> Result<()> {
        for (slot, endpoint) in across.into_iter().enumerate() {
            let mut bin = (endpoint as usize) + 1;
            while bin <= self.limit {
                work.charge(1)?;
                self.bins.try_reserve(1).map_err(allocation_failed)?;
                self.bins.entry(bin).or_default()[slot] += 1;
                let Some(next) = bin.checked_add(bin & bin.wrapping_neg()) else {
                    break;
                };
                bin = next;
            }
        }
        Ok(())
    }

    fn overlap(&self, [start, end]: [u64; 2], work: &OperationWorkMeter) -> Result<usize> {
        let count = |slot: usize, mut prefix: usize| -> Result<usize> {
            let mut total = 0;
            while prefix != 0 {
                work.charge(1)?;
                total += self.bins.get(&prefix).map_or(0, |counts| counts[slot]);
                prefix &= prefix - 1;
            }
            Ok(total)
        };
        Ok(count(0, end as usize)? - count(1, (start as usize) + 1)?)
    }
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

#[derive(Default)]
struct ExteriorPortDemand {
    count: usize,
    marker_width: f64,
    node_outset: f64,
}

impl ExteriorPortDemand {
    fn span(&self, spacing: &Spacing) -> f64 {
        let pitch = spacing.pitch.max(self.marker_width + spacing.margin);
        let inset = (self.marker_width / 2.0 + spacing.margin)
            .max(self.node_outset)
            .max(pitch / 2.0);
        2.0 * inset + self.count.saturating_sub(1) as f64 * pitch
    }
}

fn reserve(
    gaps: &mut GridMap<Gap, f64>,
    gap: Gap,
    extra: f64,
    work: &OperationWorkMeter,
) -> Result<()> {
    if extra.is_finite() && extra > 0.0 {
        work.charge(1)?;
        gaps.try_reserve(1).map_err(allocation_failed)?;
        let current = gaps.entry(gap).or_default();
        *current = current.max(extra);
    }
    Ok(())
}

fn search_work(len: usize) -> usize {
    1 + len.max(1).ilog2() as usize
}

fn reserve_stroke_gaps(
    grid: &Grid,
    records: &[SizedBlock],
    margin: f64,
    gaps: &mut GridMap<Gap, f64>,
    work: &OperationWorkMeter,
) -> Result<GridMap<usize, f64>> {
    work.charge(grid.order.len())?;
    let mut scope_outsets = GridMap::default();
    for &parent in &grid.order {
        let scope = &grid.scopes[parent];
        work.charge(scope.rows.len())?;
        let mut scope_max = 0.0_f64;
        let mut prev_row = None;
        for (row_index, row) in scope.rows.iter().enumerate() {
            work.charge(row.bodies.len())?;
            let mut row_max = 0.0_f64;
            let mut previous: Option<usize> = None;
            for &index in row
                .bodies
                .iter()
                .filter(|&&index| records[index].id != "root")
            {
                let current = &records[index];
                row_max = row_max.max(current.stroke_outset);
                if let Some(previous) = previous {
                    let gap_outset = records[previous].stroke_outset + current.stroke_outset;
                    if gap_outset > 0.0 {
                        let room = axis_room(&records[previous], current, Axis::Column);
                        reserve(
                            gaps,
                            Gap::column(parent, grid.cells[index].columns[0]),
                            gap_outset + margin - room,
                            work,
                        )?;
                    }
                }
                previous = Some(index);
            }
            if previous.is_none() {
                continue;
            }
            scope_max = scope_max.max(row_max);
            if let Some(previous_max) = prev_row {
                let gap_outset = previous_max + row_max;
                if gap_outset > 0.0 {
                    reserve(
                        gaps,
                        Gap::row(parent, row_index),
                        gap_outset + margin - scope.row_room[row_index],
                        work,
                    )?;
                }
            }
            prev_row = Some(row_max);
        }
        if scope_max > 0.0 {
            scope_outsets.try_reserve(1).map_err(allocation_failed)?;
            scope_outsets.insert(parent, scope_max);
        }
    }
    Ok(scope_outsets)
}

pub(super) fn place(
    root: usize,
    records: &mut [SizedBlock],
    edges: &[BlockEdge],
    measured: &[MeasuredBlockEdge],
    spacing: Spacing,
    geometry: impl Fn(usize, &SizedBlock) -> Result<BlockShapeGeometry>,
    work: &Arc<OperationWorkMeter>,
) -> Result<Vec<f64>> {
    OperationLayoutWorkControl::scope(Arc::clone(work), |control| {
        control.with_direct_meter(|work| {
            place_grid(root, records, edges, measured, spacing, geometry, work)
        })
    })
}

fn place_grid(
    root: usize,
    records: &mut [SizedBlock],
    edges: &[BlockEdge],
    measured: &[MeasuredBlockEdge],
    spacing: Spacing,
    geometry: impl Fn(usize, &SizedBlock) -> Result<BlockShapeGeometry>,
    work: &OperationWorkMeter,
) -> Result<Vec<f64>> {
    let mut grid = Grid::new(root, records, work)?;
    placement::place(root, records, &mut grid, spacing.padding, work)?;
    let mut reservations = GapReservations::default();
    let scope_stroke_outset = reserve_stroke_gaps(
        &grid,
        records,
        spacing.margin,
        &mut reservations.growth,
        work,
    )?;
    if measured.is_empty() {
        if !reservations.growth.is_empty() {
            placement::reflow(root, records, &grid, reservations.growth, work)?;
        }
        return Ok(Vec::new());
    }
    let native_clearance = spacing
        .policy
        .uses_native_corridors()
        .then_some(2.0 * spacing.margin);
    let sketch_outset = if spacing.policy.uses_rough_shaft() {
        SHOAL_ROUGH_SHAFT_OUTSET
    } else {
        0.0
    };
    let loop_clearance = spacing.margin.max(SHOAL_MIN_NODE_CLEARANCE) + sketch_outset;
    let mut channels = GridMap::<[usize; 2], EdgeChannels>::default();
    let mut loops = GridMap::<usize, LoopDemand>::default();
    let mut exterior_ports = GridMap::<usize, ExteriorPortDemand>::default();
    let mut face_ports = GridMap::<(usize, u8), ExteriorPortDemand>::default();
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
            loops.try_reserve(1).map_err(allocation_failed)?;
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
                &mut reservations.growth,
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
            let loop_outset = loop_clearance
                + scope_stroke_outset
                    .get(&grid.cells[a].parent)
                    .copied()
                    .unwrap_or_default()
                    .max(records[a].stroke_outset);
            demand.exterior = reach.map(|reach| reach + loop_outset + spacing.margin);
            continue;
        }
        let pair = [a.min(b), a.max(b)];
        let has_composite = pair
            .into_iter()
            .any(|node| records[node].block_type == "composite");
        let marker_gap = BlockEdgeMarkerGeometry::straight_gap(markers);
        channels.try_reserve(1).map_err(allocation_failed)?;
        let EdgeChannels {
            bands,
            diagonal,
            exterior_row,
            containment_apron,
        } = match channels.entry(pair) {
            indexmap::map::Entry::Occupied(entry) => entry.into_mut(),
            indexmap::map::Entry::Vacant(entry) => {
                entry.insert(grid.channels(pair, records, work)?)
            }
        };
        let clearance = 2.0 * spacing.margin;
        let [start, end] =
            terminals.map(|marker| marker.map_or(MIN_MARKER_LEAD, BlockEdgeMarkerGeometry::runway));
        let stroke = match authored.thickness {
            BlockEdgeThickness::Normal => spacing.stroke,
            BlockEdgeThickness::Thick => 2.0 * spacing.stroke,
        };
        let pitch = spacing.pitch.max(marker_width + spacing.margin);
        // A long track must be able to move a full separation from the middle of
        // its gutter while clearing the wall on either side with its painted stroke.
        let wall_stroke_outset = bands
            .iter()
            .map(|channel| {
                scope_stroke_outset
                    .get(&channel.gap.scope)
                    .copied()
                    .unwrap_or_default()
            })
            .fold(
                records[a].stroke_outset.max(records[b].stroke_outset),
                f64::max,
            );
        let node_outset = spacing.margin.max(SHOAL_MIN_NODE_CLEARANCE + stroke / 2.0)
            + sketch_outset
            + wall_stroke_outset;
        if let Some(apron) = containment_apron {
            apron.count += 1;
            apron.runway = apron.runway.max(start + end + 2.0 * node_outset);
            apron.pitch = apron.pitch.max(pitch);
        }
        if *exterior_row {
            for (node, marker) in edge.endpoints.into_iter().zip(markers) {
                exterior_ports.try_reserve(1).map_err(allocation_failed)?;
                let ports = exterior_ports.entry(node).or_default();
                ports.count += 1;
                ports.marker_width = ports.marker_width.max(marker.width);
                ports.node_outset = ports.node_outset.max(node_outset);
            }
        } else {
            let [from, to] = edge.endpoints.map(|node| &records[node]);
            let horizontal = (to.x - from.x).abs() >= (to.y - from.y).abs();
            let sides = if horizontal {
                if from.x <= to.x {
                    [Side::Right, Side::Left]
                } else {
                    [Side::Left, Side::Right]
                }
            } else if from.y <= to.y {
                [Side::Bottom, Side::Top]
            } else {
                [Side::Top, Side::Bottom]
            };
            for ((node, marker), side) in edge.endpoints.into_iter().zip(markers).zip(sides) {
                if records[node].block_type == "composite" {
                    continue;
                }
                work.charge(1)?;
                face_ports.try_reserve(1).map_err(allocation_failed)?;
                let ports = face_ports.entry((node, side as u8)).or_default();
                ports.count += 1;
                ports.marker_width = ports.marker_width.max(marker.width);
                ports.node_outset = ports.node_outset.max(node_outset);
            }
        }
        let gutter_outset = node_outset + SHOAL_LONG_TRACK_CLEARANCE;
        let mut demand = EdgeDemand {
            caption: edge.caption,
            pitch,
            clearance,
            runway: start + end + clearance + 2.0 * wall_stroke_outset,
            turn_runway: start.max(end) + clearance + 2.0 * wall_stroke_outset,
            gutter_minimum: (pitch + clearance + stroke + 2.0 * wall_stroke_outset).ceil(),
            shared_gutter_minimum: 2.0 * gutter_outset,
        };
        let diagonal = if native_clearance.is_some() {
            grid.reserve_diagonal(diagonal, demand, records, &mut reservations, work)?
        } else {
            None
        };
        if diagonal.is_some() {
            demand.caption = None;
        }
        work.charge(bands.len())?;
        for &channel in bands.iter().filter(|channel| channel.room.is_finite()) {
            if diagonal.is_some_and(|gaps| gaps.contains(&channel.gap)) {
                continue;
            }
            if let (ChannelKind::Containment(inner), Some([_, height])) =
                (channel.kind, demand.caption)
            {
                let cross = Axis::Row as usize;
                let growth = (height + 4.0 * spacing.margin - records[inner].height).max(0.0);
                let current = &mut grid.cells[inner].port_growth[cross];
                *current = current.max(growth);
                grows_ports |= growth > 0.0;
            }
            // The bypass band supplies crosswise clearance. Grow the run itself only when its
            // existing span is too short for the measured caption.
            if let (Some((gap, length)), Some(caption)) = (channel.caption_run, demand.caption) {
                reserve(
                    &mut reservations.growth,
                    gap,
                    caption[gap.axis as usize] + 2.0 * spacing.margin - length,
                    work,
                )?;
            }
            let collapsed = channel.room <= 0.0
                || (spacing.padding == 0.0 && channel.room < 2.0 * spacing.margin);
            if channel.kind != ChannelKind::Bypass
                && channel.caption_run.is_none()
                && demand.caption.is_none()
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
                    marker_gap + 2.0 * spacing.margin + 2.0 * wall_stroke_outset
                } else if !has_composite
                    && markers.iter().any(|marker| marker.depth > MIN_MARKER_LEAD)
                {
                    start + end + 2.0 * spacing.margin + 2.0 * wall_stroke_outset
                } else if (has_composite && marker_gap > spacing.padding)
                    || wall_stroke_outset > 0.0
                {
                    marker_gap + 2.0 * wall_stroke_outset
                } else {
                    0.0
                };
                reserve(
                    &mut reservations.growth,
                    channel.gap,
                    minimum_gap - channel.room,
                    work,
                )?;
            }
            let horizontal = (native_clearance.is_some() && channel.gap.axis == Axis::Row)
                .then(|| grid.horizontal_run(channel, pair, records));
            let needs_room = channel.kind == ChannelKind::Bypass
                || demand.caption.is_some()
                || (collapsed && channel.caption_run.is_some());
            let runway = if native_clearance.is_some() && channel.diagonal_turn {
                // Markers on different columns can turn in the same band. Their
                // combined runway is a floor for blocked diagonals.
                let minimum = if channel.kind == ChannelKind::Bypass {
                    demand.runway
                } else {
                    demand.turn_runway
                };
                (0.0, minimum)
            } else if native_clearance.is_none()
                || channel.caption_run.is_none()
                || (channel.kind == ChannelKind::Bypass && channel.gap.axis == Axis::Row)
            {
                (demand.runway, 0.0)
            } else {
                (0.0, demand.turn_runway)
            };
            reservations.push(
                channel.gap,
                demand.usage(
                    channel.gap,
                    channel.across,
                    horizontal,
                    (channel.room, needs_room),
                    runway,
                ),
                work,
            )?;
        }
    }
    let GapReservations {
        growth: mut gaps,
        uses,
        ..
    } = reservations;
    work.charge(channels.len())?;
    for apron in channels
        .values()
        .filter_map(|channel| channel.containment_apron.as_ref())
        .filter(|apron| apron.count > 0)
    {
        let scope = &grid.scopes[apron.frame];
        let row = grid.cells[apron.branch].row;
        let tracks = if apron.count == 1 {
            0
        } else {
            apron.count.div_ceil(2)
        };
        let depth = apron.runway + tracks as f64 * apron.pitch;
        for cut in [row, row + 1] {
            let room = if cut == 0 || cut == scope.rows.len() {
                let side = if cut == 0 { Side::Top } else { Side::Bottom };
                let mut room = outward_edge(&records[apron.frame], side)
                    - outward_edge(&records[apron.branch], side);
                if cut == 0
                    && records[apron.frame].label_height > 0.0
                    && records[apron.frame].label_width > 0.0
                {
                    room -= (scope.top_inset + records[apron.frame].label_height) / 2.0;
                }
                room
            } else {
                scope.row_room[cut]
            };
            reserve(&mut gaps, Gap::row(apron.frame, cut), depth - room, work)?;
        }
    }
    work.charge(exterior_ports.len())?;
    for (node, ports) in exterior_ports {
        // An exterior row bypass has unlimited track depth, but still needs
        // enough room on the endpoint faces to reach those tracks.
        let span = ports.span(&spacing);
        let block = &records[node];
        if ports.count > 1 && matches!(block.block_type.as_str(), "circle" | "doublecircle") {
            grows_ports |=
                grid.cells[node].fit_circle(block, &geometry(node, block)?, span.next_up());
        }
        let growth = (span - records[node].width).max(0.0);
        let current = &mut grid.cells[node].port_growth[Axis::Column as usize];
        *current = current.max(growth);
        grows_ports |= growth > 0.0;
    }
    for ((node, side), ports) in face_ports {
        work.charge(1)?;
        if ports.count > 1 {
            let block = &records[node];
            let span = ports.span(&spacing).next_up();
            if matches!(block.block_type.as_str(), "circle" | "doublecircle") {
                let shape = geometry(node, block)?;
                grows_ports |= grid.cells[node].fit_circle(block, &shape, span);
            } else {
                let across = if side == Side::Top as u8 || side == Side::Bottom as u8 {
                    Axis::Column
                } else {
                    Axis::Row
                };
                let face = [block.width, block.height][across as usize];
                let growth = (span - face).max(0.0);
                let current = &mut grid.cells[node].port_growth[across as usize];
                *current = current.max(growth);
                grows_ports |= growth > 0.0;
            }
        }
    }
    for (gap, mut uses) in uses {
        reserve(
            &mut gaps,
            gap,
            demand::required_extra(gap.axis, &mut uses, native_clearance, work)?,
            work,
        )?;
    }
    work.charge(loops.len().saturating_mul(search_work(loops.len())))?;
    for (node, demand) in loops.sorted_unstable_by(|a, _, b, _| a.cmp(b)) {
        work.charge(1)?;
        let block = &records[node];
        let shape = geometry(node, block)?;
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
        let diameter = demand
            .ports
            .span(spacing.margin)
            .max(2.0 * demand.required_radius);
        let circle_grew = grid.cells[node].fit_circle(block, &shape, diameter.next_up());
        grows_ports |= circle_grew;
        let enclosure = grid.loop_enclosure(node, records);
        let needs_exterior = spacing.orthogonal
            || circle_grew
            || body_width.min(body_height) / 2.0 < demand.required_radius
            || tight_text
            || (rectangle.is_some() && count > 1);
        if needs_exterior || enclosure.is_some() {
            let inset = if let Some(parent) = enclosure {
                let frame = geometry(parent, &records[parent])?;
                let radius = match frame.boundary {
                    BlockShapeBoundary::Rectangle { radius, .. } => radius,
                    _ => 0.0,
                };
                let inset = block_frame_inset(radius, spacing.margin);
                let cell = grid.cells[node];
                for (side, gap) in [
                    (Side::Left, Gap::column(parent, cell.columns[0])),
                    (Side::Bottom, Gap::row(parent, cell.row + 1)),
                ] {
                    let room = outward_edge(&records[parent], side) - outward_edge(block, side);
                    reserve(&mut gaps, gap, inset - room, work)?;
                }
                inset - spacing.margin
            } else {
                0.0
            };
            let [width, height] = demand.exterior.map(|reach| reach + inset);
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
        }
        if !needs_exterior {
            continue;
        }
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
    if !gaps.is_empty() || grows_ports {
        placement::reflow(root, records, &grid, gaps, work)?;
    }
    if !grows_ports {
        return Ok(Vec::new());
    }
    work.charge(grid.cells.len())?;
    let mut diameters = try_vec(grid.cells.len())?;
    diameters.extend(grid.cells.iter().map(|cell| cell.circle_diameter));
    Ok(diameters)
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::resources::RenderResourcePolicy;

    #[test]
    fn adjacent_block_rows_use_one_metered_maximum_per_row() {
        let columns = 512;
        let block = |id: String| SizedBlock {
            id,
            block_type: "square".into(),
            children: Vec::new(),
            columns: 1.0,
            width_in_columns: 1.0,
            width: 20.0,
            height: 20.0,
            label_width: 0.0,
            label_height: 0.0,
            stroke_outset: 3.0,
            x: 0.0,
            y: 0.0,
        };
        let mut root = block("root".into());
        root.block_type = "composite".into();
        root.columns = columns as f64;
        root.children.extend(1..=2 * columns);
        let mut records = vec![root];
        records.extend((1..=2 * columns).map(|index| block(format!("n{index}"))));
        records[1].stroke_outset = 14.0;
        records[2 * columns].stroke_outset = 19.0;

        let meter = || OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let setup = meter();
        let mut grid = Grid::new(0, &records, &setup).unwrap();
        placement::place(0, &mut records, &mut grid, 0.0, &setup).unwrap();
        let work = meter();
        let mut gaps = GridMap::default();
        let outsets = reserve_stroke_gaps(&grid, &records, 2.0, &mut gaps, &work).unwrap();
        assert_eq!(outsets[&0], 19.0);
        assert_eq!(gaps[&Gap::row(0, 1)], 35.0);
        assert!((2 * columns..=7 * columns).contains(&work.used()));
    }
}
