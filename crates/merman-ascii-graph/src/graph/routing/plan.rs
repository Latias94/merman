use super::super::charset::GraphCharset;
use super::super::layout::{CanvasCoord, GraphLayout, NodeLayout};
use super::super::model::{
    AsciiGraph, AsciiGraphEdge, GraphEdgeMarker, GraphEdgeStroke, GraphEdgeStyle,
};
use super::label::{
    RoutedLabelDescriptor, RoutedLabelPlacement, routed_label_placement_for_descriptor,
};
use super::path::StepDirection;
use crate::canvas::CanvasColor;
use crate::color::{AsciiColorRole, AsciiRgb};
use crate::error::{AsciiError, Result};
use crate::resource::{AsciiResourceLimitPhase, ResourceContext};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

mod attachment;
pub(super) use attachment::{EndpointGeometry, NodeAttachment, NodeAttachments};
mod marker;
pub(super) use marker::MarkerFootprint;
pub(super) mod orthogonal;

#[derive(Debug, Clone, Copy)]
pub(super) struct EdgeRouteRequest<'a> {
    pub(super) graph: &'a AsciiGraph,
    pub(super) graph_layout: &'a GraphLayout,
    pub(super) edges: &'a [AsciiGraphEdge],
    pub(super) from: &'a NodeLayout,
    pub(super) to: &'a NodeLayout,
    pub(super) edge_index: usize,
    pub(super) edge: &'a AsciiGraphEdge,
    pub(super) charset: &'a GraphCharset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RoutePlan {
    pub(super) cells: Vec<PlannedRouteCell>,
    pub(super) labels: Vec<PlannedRouteLabel>,
    pub(super) style: GraphEdgeStyle,
    pub(super) diagram_type: &'static str,
    anchors: MarkerAnchors,
    pub(super) attachments: Option<NodeAttachments>,
    start_marker: GraphEdgeMarker,
    end_marker: GraphEdgeMarker,
    terminal_markers: [Option<marker::TerminalMarker>; 2],
    suppressed_cells: HashSet<PlannedCellId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MarkerAnchor {
    cell: PlannedCellId,
    point_direction: StepDirection,
}

impl MarkerAnchor {
    pub(super) const fn new(cell: PlannedCellId, point_direction: StepDirection) -> Self {
        Self {
            cell,
            point_direction,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MarkerAnchors {
    start: MarkerAnchor,
    end: MarkerAnchor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MarkerEndpoint {
    Start,
    End,
}

impl MarkerEndpoint {
    pub(super) const ALL: [Self; 2] = [Self::Start, Self::End];

    pub(super) const fn index(self) -> usize {
        match self {
            Self::Start => 0,
            Self::End => 1,
        }
    }
}

pub(super) const MAX_MARKER_CANDIDATES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MarkerTerminalTail {
    cells: [PlannedCellId; MAX_MARKER_CANDIDATES],
    len: usize,
}

impl MarkerTerminalTail {
    const fn empty() -> Self {
        Self {
            cells: [PlannedCellId(0); MAX_MARKER_CANDIDATES],
            len: 0,
        }
    }

    fn with_appended(mut self, cell: PlannedCellId) -> Option<Self> {
        let slot = self.cells.get_mut(self.len)?;
        *slot = cell;
        self.len += 1;
        Some(self)
    }

    fn as_slice(&self) -> &[PlannedCellId] {
        &self.cells[..self.len]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MarkerCandidate {
    pub(super) cell: PlannedCellId,
    pub(super) coord: CanvasCoord,
    pub(super) point_direction: StepDirection,
    terminal_tail: MarkerTerminalTail,
}

impl MarkerCandidate {
    pub(super) fn is_primary(&self) -> bool {
        self.terminal_tail.as_slice().is_empty()
    }

    pub(super) fn terminal_tail(&self) -> &[PlannedCellId] {
        self.terminal_tail.as_slice()
    }

    pub(super) fn follows_terminal_predecessor(self, predecessor: Self) -> bool {
        let Some((last, prefix)) = self.terminal_tail.as_slice().split_last() else {
            return false;
        };
        *last == predecessor.cell
            && prefix == predecessor.terminal_tail.as_slice()
            && self.point_direction == predecessor.point_direction
            && marker_candidate_is_immediately_inward(
                predecessor.coord,
                self.coord,
                self.point_direction,
            )
    }
}

impl MarkerAnchors {
    pub(super) const fn new(start: MarkerAnchor, end: MarkerAnchor) -> Self {
        Self { start, end }
    }
}

impl RoutePlan {
    pub(super) fn new(
        cells: Vec<PlannedRouteCell>,
        labels: Vec<PlannedRouteLabel>,
        anchors: MarkerAnchors,
    ) -> Self {
        Self {
            cells,
            labels,
            style: GraphEdgeStyle::default(),
            diagram_type: "flowchart",
            anchors,
            attachments: None,
            start_marker: GraphEdgeMarker::Open,
            end_marker: GraphEdgeMarker::Open,
            terminal_markers: [None; 2],
            suppressed_cells: HashSet::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn resolve_node_attachments(
        self,
        from: &NodeLayout,
        to: &NodeLayout,
        charset: &GraphCharset,
        resources: &ResourceContext,
    ) -> Result<Option<Self>> {
        self.resolve_endpoint_attachments(
            EndpointGeometry::node(from),
            EndpointGeometry::node(to),
            charset,
            resources,
        )
    }

    pub(super) fn resolve_endpoint_attachments(
        mut self,
        from_geometry: EndpointGeometry<'_>,
        to_geometry: EndpointGeometry<'_>,
        charset: &GraphCharset,
        resources: &ResourceContext,
    ) -> Result<Option<Self>> {
        let from = from_geometry.layout;
        let to = to_geometry.layout;
        let start_coord = self.marker_coord(self.anchors.start, self.diagram_type)?;
        let end_coord = self.marker_coord(self.anchors.end, self.diagram_type)?;
        let Some(start) =
            from_geometry.resolve(start_coord, self.anchors.start.point_direction, charset)
        else {
            return Ok(None);
        };
        let Some(end) = to_geometry.resolve(end_coord, self.anchors.end.point_direction, charset)
        else {
            return Ok(None);
        };
        let needs_contour_lowering = [from.shape, to.shape].iter().any(|shape| {
            super::super::shape::GraphNodeShapeSemantics::new(*shape)
                .needs_contour_terminal_lowering()
        });
        let mut coordinate_index = if needs_contour_lowering {
            Some(self.terminal_coordinate_index(resources)?)
        } else {
            None
        };
        if let Some(index) = coordinate_index.as_mut()
            && (!self.lower_contour_terminal(
                MarkerEndpoint::Start,
                from,
                start,
                index,
                charset,
                resources,
            )? || !self.lower_contour_terminal(
                MarkerEndpoint::End,
                to,
                end,
                index,
                charset,
                resources,
            )?)
        {
            return Ok(None);
        }
        if [(start, self.anchors.start), (end, self.anchors.end)]
            .into_iter()
            .any(|(attachment, anchor)| {
                let berth = self.cells[anchor.cell.index()].coord;
                attachment.contact.x.abs_diff(berth.x) + attachment.contact.y.abs_diff(berth.y) > 1
            })
            && coordinate_index.is_none()
        {
            coordinate_index = Some(self.terminal_coordinate_index(resources)?);
        }
        for (attachment, anchor) in [(start, self.anchors.start), (end, self.anchors.end)] {
            if !self.terminal_is_continuous(
                attachment,
                anchor,
                coordinate_index.as_ref(),
                resources,
            )? {
                return Ok(None);
            }
        }
        self.attachments = Some(NodeAttachments { start, end });
        // A shape contact belongs to the contour. Only shapes with orthogonal borders
        // replace it with a connector; sloped vertices keep their original glyph.
        let start_berth = self.cells[self.anchors.start.cell.index()].coord;
        let end_berth = self.cells[self.anchors.end.cell.index()].coord;
        let mut start_occurrences = 0;
        let mut end_occurrences = 0;
        for index in 0..self.cells.len() {
            resources.checkpoint()?;
            resources.charge_layout_work(1)?;
            let coord = self.cells[index].coord;
            start_occurrences += usize::from(coord == start_berth);
            end_occurrences += usize::from(coord == end_berth);
            let attachment = if coord == start.contact {
                start
            } else if coord == end.contact {
                end
            } else {
                continue;
            };
            if let Some(connector) = attachment.connector {
                if self.cells[index].kind == PlannedRouteCellKind::EdgeLine {
                    self.cells[index].ch = connector;
                }
                continue;
            }
            for endpoint in [MarkerEndpoint::Start, MarkerEndpoint::End] {
                let anchor = match endpoint {
                    MarkerEndpoint::Start => self.anchors.start,
                    MarkerEndpoint::End => self.anchors.end,
                };
                if anchor.cell.index() != index {
                    continue;
                }
                let neighbor = marker_relocation_step(coord, anchor.point_direction, resources)?;
                resources.charge_layout_work(self.cells.len())?;
                let mut neighbors = self
                    .cells
                    .iter()
                    .enumerate()
                    .filter(|(_, cell)| Some(cell.coord) == neighbor);
                let Some((neighbor_index, _)) = neighbors.next() else {
                    return Ok(None);
                };
                if neighbors.next().is_some() {
                    return Ok(None);
                }
                match endpoint {
                    MarkerEndpoint::Start => {
                        self.anchors.start.cell = PlannedCellId(neighbor_index)
                    }
                    MarkerEndpoint::End => self.anchors.end.cell = PlannedCellId(neighbor_index),
                }
            }
            self.suppressed_cells
                .try_reserve(1)
                .map_err(|_| AsciiError::AllocationFailed {
                    phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
                })?;
            self.suppressed_cells.insert(PlannedCellId(index));
        }
        if start_occurrences > 1 || end_occurrences > 1 {
            return Ok(None);
        }
        for (attachment, anchor) in [(start, self.anchors.start), (end, self.anchors.end)] {
            if !self.terminal_is_continuous(
                attachment,
                anchor,
                coordinate_index.as_ref(),
                resources,
            )? {
                return Ok(None);
            }
        }
        Ok(Some(self))
    }

    fn terminal_coordinate_index(
        &self,
        resources: &ResourceContext,
    ) -> Result<HashMap<CanvasCoord, Option<PlannedCellId>>> {
        resources.charge_layout_work(self.cells.len())?;
        let mut index = HashMap::default();
        index
            .try_reserve(self.cells.len())
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
            })?;
        for (cell_index, cell) in self.cells.iter().enumerate() {
            resources.checkpoint()?;
            index
                .entry(cell.coord)
                .and_modify(|existing| *existing = None)
                .or_insert(Some(PlannedCellId(cell_index)));
        }
        Ok(index)
    }

    fn lower_contour_terminal(
        &mut self,
        endpoint: MarkerEndpoint,
        node: &NodeLayout,
        attachment: NodeAttachment,
        index: &mut HashMap<CanvasCoord, Option<PlannedCellId>>,
        charset: &GraphCharset,
        resources: &ResourceContext,
    ) -> Result<bool> {
        if !super::super::shape::GraphNodeShapeSemantics::new(node.shape)
            .needs_contour_terminal_lowering()
        {
            return Ok(true);
        }
        let anchor = match endpoint {
            MarkerEndpoint::Start => self.anchors.start,
            MarkerEndpoint::End => self.anchors.end,
        };
        let prototype = self.cells[anchor.cell.index()];
        let bounding_contact = match attachment.outward {
            StepDirection::Left => CanvasCoord {
                x: node.x,
                y: attachment.contact.y,
            },
            StepDirection::Right => CanvasCoord {
                x: node.right(),
                y: attachment.contact.y,
            },
            StepDirection::Up => CanvasCoord {
                x: attachment.contact.x,
                y: node.y,
            },
            StepDirection::Down => CanvasCoord {
                x: attachment.contact.x,
                y: node.bottom(),
            },
        };
        let distance = bounding_contact.x.abs_diff(attachment.contact.x)
            + bounding_contact.y.abs_diff(attachment.contact.y);
        let line = match attachment.outward {
            StepDirection::Left | StepDirection::Right => charset.horizontal,
            StepDirection::Up | StepDirection::Down => charset.vertical,
        };
        let Some(first_exterior) =
            marker_relocation_step(attachment.contact, anchor.point_direction, resources)?
        else {
            return Ok(false);
        };
        let mut coord = attachment.contact;
        for _ in 0..distance {
            resources.checkpoint()?;
            let Some(next) = marker_relocation_step(coord, anchor.point_direction, resources)?
            else {
                return Ok(false);
            };
            coord = next;
            resources.charge_layout_work(1)?;
            if let Some(existing) = index.get(&coord) {
                let Some(cell_id) = existing else {
                    return Ok(false);
                };
                let cell = &mut self.cells[cell_id.index()];
                if cell.kind != PlannedRouteCellKind::EdgeLine
                    && super::cell::route_char_directions(cell.ch)
                        != super::cell::route_char_directions(line)
                {
                    return Ok(false);
                }
                cell.ch = line;
                cell.kind = PlannedRouteCellKind::RouteCell;
                cell.directions = 0;
            } else {
                self.cells
                    .try_reserve(1)
                    .map_err(|_| AsciiError::AllocationFailed {
                        phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
                    })?;
                index
                    .try_reserve(1)
                    .map_err(|_| AsciiError::AllocationFailed {
                        phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
                    })?;
                let cell_id = PlannedCellId(self.cells.len());
                self.cells.push(PlannedRouteCell {
                    coord,
                    ch: line,
                    kind: PlannedRouteCellKind::RouteCell,
                    directions: 0,
                    ..prototype
                });
                index.insert(coord, Some(cell_id));
            }
        }
        if !self.terminal_is_continuous(attachment, anchor, Some(index), resources)? {
            return Ok(false);
        }
        if let Some(cell_id) = index.get(&first_exterior).copied().flatten() {
            match endpoint {
                MarkerEndpoint::Start => self.anchors.start.cell = cell_id,
                MarkerEndpoint::End => self.anchors.end.cell = cell_id,
            }
        } else if distance > 0 {
            return Ok(false);
        }
        Ok(true)
    }

    fn terminal_is_continuous(
        &self,
        attachment: NodeAttachment,
        anchor: MarkerAnchor,
        index: Option<&HashMap<CanvasCoord, Option<PlannedCellId>>>,
        resources: &ResourceContext,
    ) -> Result<bool> {
        use super::cell::{DIR_DOWN, DIR_LEFT, DIR_RIGHT, DIR_UP, route_char_directions};
        let berth = self.cells[anchor.cell.index()];
        let distance = attachment.contact.x.abs_diff(berth.coord.x)
            + attachment.contact.y.abs_diff(berth.coord.y);
        if distance == 0 {
            return Ok(true);
        }
        let axis = match attachment.outward {
            StepDirection::Left | StepDirection::Right => DIR_LEFT | DIR_RIGHT,
            StepDirection::Up | StepDirection::Down => DIR_UP | DIR_DOWN,
        };
        if route_char_directions(berth.ch) & axis != axis {
            return Ok(false);
        }
        if distance == 1 {
            return Ok(true);
        }
        let Some(index) = index else { return Ok(false) };
        let mut coord = attachment.contact;
        for _ in 0..distance {
            resources.checkpoint()?;
            resources.charge_layout_work(1)?;
            let Some(next) = marker_relocation_step(coord, anchor.point_direction, resources)?
            else {
                return Ok(false);
            };
            coord = next;
            let Some(cell_id) = index.get(&coord).copied().flatten() else {
                return Ok(false);
            };
            if route_char_directions(self.cells[cell_id.index()].ch) & axis != axis {
                return Ok(false);
            }
        }
        Ok(true)
    }

    #[cfg(test)]
    pub(super) fn new_without_markers_for_test(
        cells: Vec<PlannedRouteCell>,
        labels: Vec<PlannedRouteLabel>,
    ) -> Self {
        let placeholder = MarkerAnchor::new(PlannedCellId(0), StepDirection::Right);
        Self::new(cells, labels, MarkerAnchors::new(placeholder, placeholder))
    }

    pub(super) fn with_style(mut self, style: GraphEdgeStyle) -> Self {
        self.style = style;
        for cell in &mut self.cells {
            cell.paint = cell.paint.with_edge_style(cell.kind, style);
        }
        for label in &mut self.labels {
            label.paint = label.paint.with_color(style.label);
        }
        self
    }

    pub(super) fn try_with_stroke(
        mut self,
        stroke: GraphEdgeStroke,
        charset: &GraphCharset,
        diagram_type: &'static str,
    ) -> Result<Self> {
        for cell in &mut self.cells {
            let directions = match cell.kind {
                PlannedRouteCellKind::RouteCell if cell.directions != 0 => cell.directions,
                PlannedRouteCellKind::EdgeLine | PlannedRouteCellKind::RouteCell => {
                    super::cell::route_char_directions(cell.ch)
                }
                PlannedRouteCellKind::EdgeArrow => continue,
            };
            if directions != 0 {
                cell.directions = directions;
                cell.ch = match cell.kind {
                    PlannedRouteCellKind::EdgeLine => {
                        super::cell::edge_line_stroke_char(stroke, cell.ch, charset.unicode)
                    }
                    PlannedRouteCellKind::RouteCell => {
                        super::cell::stroke_route_char(stroke, directions, charset.unicode)
                    }
                    PlannedRouteCellKind::EdgeArrow => unreachable!(),
                };
            }
            cell.stroke = stroke;
            cell.unicode = charset.unicode;
        }
        self.diagram_type = diagram_type;
        Ok(self)
    }

    #[cfg(test)]
    pub(super) fn with_markers(
        mut self,
        start_marker: GraphEdgeMarker,
        end_marker: GraphEdgeMarker,
        charset: &GraphCharset,
        diagram_type: &'static str,
    ) -> Result<Self> {
        self = self.with_marker_requests(start_marker, end_marker, diagram_type)?;
        let start_coord = self.marker_coord(self.anchors.start, diagram_type)?;
        let end_coord = self.marker_coord(self.anchors.end, diagram_type)?;
        if start_marker != GraphEdgeMarker::Open
            && end_marker != GraphEdgeMarker::Open
            && start_coord == end_coord
        {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type,
                feature: "routes too short for independent endpoint markers",
            });
        }

        self.materialize_marker_at(
            MarkerEndpoint::Start,
            MarkerCandidate {
                cell: self.anchors.start.cell,
                coord: start_coord,
                point_direction: self.anchors.start.point_direction,
                terminal_tail: MarkerTerminalTail::empty(),
            },
            charset,
            diagram_type,
        )?;
        self.materialize_marker_at(
            MarkerEndpoint::End,
            MarkerCandidate {
                cell: self.anchors.end.cell,
                coord: end_coord,
                point_direction: self.anchors.end.point_direction,
                terminal_tail: MarkerTerminalTail::empty(),
            },
            charset,
            diagram_type,
        )?;
        Ok(self)
    }

    pub(super) fn with_marker_requests(
        mut self,
        start_marker: GraphEdgeMarker,
        end_marker: GraphEdgeMarker,
        diagram_type: &'static str,
    ) -> Result<Self> {
        if start_marker != GraphEdgeMarker::Open {
            self.marker_coord(self.anchors.start, diagram_type)?;
        }
        if end_marker != GraphEdgeMarker::Open {
            self.marker_coord(self.anchors.end, diagram_type)?;
        }
        self.start_marker = start_marker;
        self.end_marker = end_marker;
        Ok(self)
    }

    pub(super) fn requests_marker(&self, endpoint: MarkerEndpoint) -> bool {
        match endpoint {
            MarkerEndpoint::Start => self.start_marker != GraphEdgeMarker::Open,
            MarkerEndpoint::End => self.end_marker != GraphEdgeMarker::Open,
        }
    }

    /// The requested marker and its glyph at the retained terminal direction.
    pub(super) fn marker_spec(
        &self,
        endpoint: MarkerEndpoint,
        charset: &GraphCharset,
    ) -> (GraphEdgeMarker, char) {
        let marker = match endpoint {
            MarkerEndpoint::Start => self.start_marker,
            MarkerEndpoint::End => self.end_marker,
        };
        (
            marker,
            marker_char(
                marker,
                point_char(self.marker_point_direction(endpoint), charset),
                charset,
            ),
        )
    }

    pub(super) fn materialized_marker_cell(
        &self,
        endpoint: MarkerEndpoint,
        diagram_type: &'static str,
    ) -> Result<Option<&PlannedRouteCell>> {
        let (marker, anchor) = match endpoint {
            MarkerEndpoint::Start => (self.start_marker, self.anchors.start),
            MarkerEndpoint::End => (self.end_marker, self.anchors.end),
        };
        if marker == GraphEdgeMarker::Open {
            return Ok(None);
        }
        let cell = self
            .cells
            .get(anchor.cell.0)
            .ok_or(AsciiError::UnsupportedFeature {
                diagram_type,
                feature: "routes with missing endpoint marker cells",
            })?;
        if self.is_cell_suppressed(anchor.cell) || cell.kind != PlannedRouteCellKind::EdgeArrow {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type,
                feature: "routes with unmaterialized endpoint markers",
            });
        }
        Ok(Some(cell))
    }

    pub(super) fn marker_candidates(
        &self,
        endpoint: MarkerEndpoint,
        diagram_type: &'static str,
        resources: &mut ResourceContext,
    ) -> Result<Option<Vec<MarkerCandidate>>> {
        let (marker, anchor) = match endpoint {
            MarkerEndpoint::Start => (self.start_marker, self.anchors.start),
            MarkerEndpoint::End => (self.end_marker, self.anchors.end),
        };
        if marker == GraphEdgeMarker::Open {
            return Ok(Some(Vec::new()));
        }

        let primary_candidate = self.terminal_candidate(endpoint, diagram_type)?;
        if self.terminal_marker(endpoint).is_some() {
            resources.charge_layout_work(1)?;
            let mut candidates = Vec::new();
            candidates
                .try_reserve_exact(1)
                .map_err(|_| super::layout_allocation_failed())?;
            candidates.push(primary_candidate);
            return Ok(Some(candidates));
        }
        let primary = self.cells[primary_candidate.cell.0];

        let mut coordinate_index = HashMap::<CanvasCoord, Option<PlannedCellId>>::default();
        coordinate_index
            .try_reserve(self.cells.len())
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
            })?;
        for (index, cell) in self.cells.iter().enumerate() {
            resources.charge_layout_work(1)?;
            coordinate_index
                .entry(cell.coord)
                .and_modify(|existing| *existing = None)
                .or_insert(Some(PlannedCellId(index)));
        }

        if marker_candidate_has_perpendicular_neighbor(
            primary.coord,
            anchor.point_direction,
            &coordinate_index,
        ) {
            return Ok(None);
        }

        let mut candidates = Vec::new();
        candidates
            .try_reserve(self.cells.len().min(MAX_MARKER_CANDIDATES))
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
            })?;
        candidates.push(primary_candidate);

        let other_anchor = match endpoint {
            MarkerEndpoint::Start => self.anchors.end,
            MarkerEndpoint::End => self.anchors.start,
        };
        let mut predecessor = primary_candidate;
        for _ in 0..self.cells.len() {
            if candidates.len() >= MAX_MARKER_CANDIDATES {
                break;
            }
            resources.charge_layout_work(1)?;
            let Some(next_coord) =
                marker_relocation_step(predecessor.coord, anchor.point_direction, resources)?
            else {
                break;
            };
            let Some(candidate_id) = coordinate_index.get(&next_coord).copied().flatten() else {
                break;
            };
            if candidate_id == other_anchor.cell || self.is_cell_suppressed(candidate_id) {
                break;
            }
            let candidate_cell = self.cells[candidate_id.0];
            if marker_candidate_has_perpendicular_neighbor(
                candidate_cell.coord,
                anchor.point_direction,
                &coordinate_index,
            ) {
                break;
            }
            let Some(terminal_tail) = predecessor.terminal_tail.with_appended(predecessor.cell)
            else {
                break;
            };
            let candidate = MarkerCandidate {
                cell: candidate_id,
                coord: candidate_cell.coord,
                point_direction: anchor.point_direction,
                terminal_tail,
            };
            if !candidate.follows_terminal_predecessor(predecessor) {
                break;
            }
            candidates
                .try_reserve(1)
                .map_err(|_| AsciiError::AllocationFailed {
                    phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
                })?;
            candidates.push(candidate);
            predecessor = candidate;
        }

        Ok(Some(candidates))
    }

    pub(super) fn terminal_candidate(
        &self,
        endpoint: MarkerEndpoint,
        diagram_type: &'static str,
    ) -> Result<MarkerCandidate> {
        let anchor = match endpoint {
            MarkerEndpoint::Start => self.anchors.start,
            MarkerEndpoint::End => self.anchors.end,
        };
        let coord = self.marker_coord(anchor, diagram_type)?;
        Ok(MarkerCandidate {
            cell: anchor.cell,
            coord,
            point_direction: anchor.point_direction,
            terminal_tail: MarkerTerminalTail::empty(),
        })
    }

    pub(super) const fn marker_point_direction(&self, endpoint: MarkerEndpoint) -> StepDirection {
        match endpoint {
            MarkerEndpoint::Start => self.anchors.start.point_direction,
            MarkerEndpoint::End => self.anchors.end.point_direction,
        }
    }

    pub(super) fn materialize_marker_at(
        &mut self,
        endpoint: MarkerEndpoint,
        candidate: MarkerCandidate,
        charset: &GraphCharset,
        diagram_type: &'static str,
    ) -> Result<()> {
        if candidate.terminal_tail().contains(&candidate.cell) {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type,
                feature: "endpoint marker suppression includes selected berth",
            });
        }
        for suppressed in candidate.terminal_tail() {
            if self.cells.get(suppressed.0).is_none() {
                return Err(AsciiError::UnsupportedFeature {
                    diagram_type,
                    feature: "routes with missing suppressed terminal cells",
                });
            }
        }
        if self.cells.get(candidate.cell.0).is_none() {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type,
                feature: "routes with missing endpoint marker cells",
            });
        }
        if self.is_cell_suppressed(candidate.cell) {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type,
                feature: "endpoint marker selected on a suppressed terminal cell",
            });
        }
        self.suppressed_cells
            .try_reserve(candidate.terminal_tail().len())
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
            })?;
        self.suppressed_cells
            .extend(candidate.terminal_tail().iter().copied());

        let marker = match endpoint {
            MarkerEndpoint::Start => {
                self.anchors.start = MarkerAnchor::new(candidate.cell, candidate.point_direction);
                self.start_marker
            }
            MarkerEndpoint::End => {
                self.anchors.end = MarkerAnchor::new(candidate.cell, candidate.point_direction);
                self.end_marker
            }
        };
        self.materialize_marker(
            MarkerAnchor::new(candidate.cell, candidate.point_direction),
            marker,
            charset,
            diagram_type,
        )
    }

    pub(super) fn append_endpoint_labels(
        &mut self,
        descriptors: [Option<RoutedLabelDescriptor>; 2],
        diagram_type: &'static str,
        resources: &ResourceContext,
    ) -> Result<()> {
        if descriptors == [None; 2] {
            return Ok(());
        }
        self.labels
            .retain(|label| label.anchor.endpoint().is_none());
        for (endpoint, descriptor) in MarkerEndpoint::ALL.into_iter().zip(descriptors) {
            let Some(descriptor) = descriptor else {
                continue;
            };
            let berth = self.terminal_candidate(endpoint, diagram_type)?;
            let direction = berth.point_direction;
            let mut coord = berth.coord;
            // On a vertical stem the label can sit beside the first row after the marker.
            if matches!(direction, StepDirection::Up | StepDirection::Down)
                && self.requests_marker(endpoint)
                && let Some(next) = marker_relocation_step(coord, direction, resources)?
            {
                resources.charge_layout_work(self.cells.len())?;
                if self.active_cells().any(|(_, cell)| {
                    cell.coord == next && cell.kind == PlannedRouteCellKind::RouteCell
                }) {
                    coord = next;
                }
            }
            let x = if direction == StepDirection::Right {
                coord.x.saturating_sub(descriptor.width() - 1)
            } else {
                coord.x
            };
            let y = if direction == StepDirection::Down {
                coord.y.saturating_sub(descriptor.line_count() - 1)
            } else {
                coord.y
            };
            let mut label = PlannedRouteLabel::new(
                descriptor,
                RoutedLabelPlacement::new(x, y, descriptor.width()),
            );
            label.paint = label.paint.with_color(self.style.label);
            label.anchor = LabelAnchor::Endpoint {
                endpoint,
                coord,
                direction,
            };
            self.labels
                .try_reserve(1)
                .map_err(|_| crate::graph::routing::layout_allocation_failed())?;
            self.labels.push(label);
        }
        Ok(())
    }

    fn marker_coord(
        &self,
        anchor: MarkerAnchor,
        diagram_type: &'static str,
    ) -> Result<CanvasCoord> {
        self.cells
            .get(anchor.cell.0)
            .map(|cell| cell.coord)
            .ok_or(AsciiError::UnsupportedFeature {
                diagram_type,
                feature: "routes with missing endpoint marker cells",
            })
    }

    fn materialize_marker(
        &mut self,
        anchor: MarkerAnchor,
        marker: GraphEdgeMarker,
        charset: &GraphCharset,
        diagram_type: &'static str,
    ) -> Result<()> {
        if marker == GraphEdgeMarker::Open {
            return Ok(());
        }
        let cell = self
            .cells
            .get_mut(anchor.cell.0)
            .ok_or(AsciiError::UnsupportedFeature {
                diagram_type,
                feature: "routes with missing endpoint marker cells",
            })?;
        cell.ch = marker_char(marker, point_char(anchor.point_direction, charset), charset);
        cell.kind = PlannedRouteCellKind::EdgeArrow;
        cell.paint = PlannedRoutePaint::role(AsciiColorRole::EdgeArrow)
            .with_edge_style(PlannedRouteCellKind::EdgeArrow, self.style);
        Ok(())
    }

    pub(super) fn active_cells(&self) -> impl Iterator<Item = (PlannedCellId, &PlannedRouteCell)> {
        self.cells.iter().enumerate().filter_map(|(index, cell)| {
            let cell_id = PlannedCellId(index);
            (!self.is_cell_suppressed(cell_id)).then_some((cell_id, cell))
        })
    }

    pub(super) fn is_cell_suppressed(&self, cell: PlannedCellId) -> bool {
        self.suppressed_cells.contains(&cell)
    }

    #[cfg(test)]
    pub(super) fn canvas_extent(&self) -> (usize, usize) {
        let resources = ResourceContext::new(crate::resource::AsciiResourcePolicy::for_profile(
            merman_model::resources::ResourceProfile::UnboundedForTrustedInput,
        ));
        self.canvas_extent_with_resources(&resources)
            .expect("test route geometry must remain representable")
    }

    pub(super) fn canvas_extent_with_resources(
        &self,
        resources: &ResourceContext,
    ) -> Result<(usize, usize)> {
        let (mut width, mut height) = self.body_extent_with_resources(resources)?;
        for label in &self.labels {
            let label_width =
                resources.checked_grid_add(label.placement.x(), label.placement.width())?;
            let label_height =
                resources.checked_grid_add(label.placement.y(), label.line_count().max(1))?;
            width = width.max(label_width);
            height = height.max(label_height);
        }
        Ok((width, height))
    }

    pub(super) fn body_extent_with_resources(
        &self,
        resources: &ResourceContext,
    ) -> Result<(usize, usize)> {
        let mut width = 0;
        let mut height = 0;

        for (_, cell) in self.active_cells() {
            width = width.max(resources.checked_grid_add(cell.coord.x, 1)?);
            height = height.max(resources.checked_grid_add(cell.coord.y, 1)?);
        }
        for marker in self.terminal_markers.iter().flatten() {
            let footprint = marker.footprint;
            width = width.max(resources.checked_grid_add(footprint.left.x, footprint.width)?);
            height = height.max(resources.checked_grid_add(footprint.left.y, 1)?);
        }
        Ok((width, height))
    }
}

fn marker_relocation_step(
    coord: CanvasCoord,
    point_direction: StepDirection,
    resources: &ResourceContext,
) -> Result<Option<CanvasCoord>> {
    Ok(match point_direction {
        StepDirection::Up => Some(CanvasCoord {
            x: coord.x,
            y: resources.checked_grid_add(coord.y, 1)?,
        }),
        StepDirection::Right => coord
            .x
            .checked_sub(1)
            .map(|x| CanvasCoord { x, y: coord.y }),
        StepDirection::Down => coord
            .y
            .checked_sub(1)
            .map(|y| CanvasCoord { x: coord.x, y }),
        StepDirection::Left => Some(CanvasCoord {
            x: resources.checked_grid_add(coord.x, 1)?,
            y: coord.y,
        }),
    })
}

fn marker_candidate_is_immediately_inward(
    predecessor: CanvasCoord,
    candidate: CanvasCoord,
    point_direction: StepDirection,
) -> bool {
    match point_direction {
        StepDirection::Up => {
            predecessor.x == candidate.x && predecessor.y.checked_add(1) == Some(candidate.y)
        }
        StepDirection::Right => {
            predecessor.y == candidate.y && predecessor.x.checked_sub(1) == Some(candidate.x)
        }
        StepDirection::Down => {
            predecessor.x == candidate.x && predecessor.y.checked_sub(1) == Some(candidate.y)
        }
        StepDirection::Left => {
            predecessor.y == candidate.y && predecessor.x.checked_add(1) == Some(candidate.x)
        }
    }
}

fn marker_candidate_has_perpendicular_neighbor(
    coord: CanvasCoord,
    point_direction: StepDirection,
    coordinate_index: &HashMap<CanvasCoord, Option<PlannedCellId>>,
) -> bool {
    let neighbors = match point_direction {
        StepDirection::Up | StepDirection::Down => [
            coord
                .x
                .checked_sub(1)
                .map(|x| CanvasCoord { x, y: coord.y }),
            coord
                .x
                .checked_add(1)
                .map(|x| CanvasCoord { x, y: coord.y }),
        ],
        StepDirection::Left | StepDirection::Right => [
            coord
                .y
                .checked_sub(1)
                .map(|y| CanvasCoord { x: coord.x, y }),
            coord
                .y
                .checked_add(1)
                .map(|y| CanvasCoord { x: coord.x, y }),
        ],
    };

    neighbors
        .into_iter()
        .flatten()
        .any(|neighbor| coordinate_index.contains_key(&neighbor))
}

fn point_char(direction: StepDirection, charset: &GraphCharset) -> char {
    match direction {
        StepDirection::Up => charset.arrow_up,
        StepDirection::Right => charset.arrow_right,
        StepDirection::Down => charset.arrow_down,
        StepDirection::Left => charset.arrow_left,
    }
}

fn marker_char(marker: GraphEdgeMarker, point: char, charset: &GraphCharset) -> char {
    match marker {
        GraphEdgeMarker::Open | GraphEdgeMarker::Point | GraphEdgeMarker::Terminal { .. } => point,
        GraphEdgeMarker::Circle => charset.circle_marker,
        GraphEdgeMarker::Cross => charset.cross_marker,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PlannedRouteCell {
    pub(super) coord: CanvasCoord,
    pub(super) ch: char,
    pub(super) kind: PlannedRouteCellKind,
    pub(super) stroke: GraphEdgeStroke,
    pub(super) directions: u8,
    pub(super) unicode: bool,
    pub(super) paint: PlannedRoutePaint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct PlannedCellId(usize);

impl PlannedCellId {
    pub(super) const fn new(index: usize) -> Self {
        Self(index)
    }

    pub(super) const fn index(self) -> usize {
        self.0
    }
}

#[derive(Debug, Default)]
struct PlannedRouteCells {
    inner: Vec<PlannedRouteCell>,
}

impl PlannedRouteCells {
    fn new() -> Self {
        Self::default()
    }

    fn try_push(
        &mut self,
        resources: &mut ResourceContext,
        build: impl FnOnce() -> PlannedRouteCell,
    ) -> Result<PlannedCellId> {
        resources.charge_layout_work(1)?;
        self.inner
            .try_reserve(1)
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
            })?;
        let id = PlannedCellId(self.inner.len());
        self.inner.push(build());
        Ok(id)
    }

    fn into_vec(self) -> Vec<PlannedRouteCell> {
        self.inner
    }
}

#[cfg(test)]
fn unbounded_route_resources() -> ResourceContext {
    ResourceContext::new(crate::resource::AsciiResourcePolicy::for_profile(
        merman_model::resources::ResourceProfile::UnboundedForTrustedInput,
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlannedRouteCellKind {
    EdgeLine,
    RouteCell,
    EdgeArrow,
}

#[derive(Debug, Clone)]
pub(super) struct PlannedRouteLabel {
    pub(super) descriptor: RoutedLabelDescriptor,
    pub(super) placement: RoutedLabelPlacement,
    pub(super) paint: PlannedRoutePaint,
    pub(super) anchor: LabelAnchor,
}

impl PlannedRouteLabel {
    pub(super) fn new(
        descriptor: impl Into<RoutedLabelDescriptor>,
        placement: RoutedLabelPlacement,
    ) -> Self {
        let descriptor = descriptor.into();
        Self {
            descriptor,
            placement,
            paint: PlannedRoutePaint::role(AsciiColorRole::EdgeLabel),
            anchor: LabelAnchor::PlacementHint(CanvasCoord {
                x: placement.x(),
                y: placement.y(),
            }),
        }
    }

    fn with_host_segment(
        descriptor: RoutedLabelDescriptor,
        placement: RoutedLabelPlacement,
        start: CanvasCoord,
        end: CanvasCoord,
    ) -> Self {
        Self {
            anchor: LabelAnchor::Segment { start, end },
            ..Self::new(descriptor, placement)
        }
    }

    pub(super) const fn line_count(&self) -> usize {
        self.descriptor.line_count()
    }
}

impl PartialEq for PlannedRouteLabel {
    fn eq(&self, other: &Self) -> bool {
        self.descriptor == other.descriptor
            && self.placement == other.placement
            && self.paint == other.paint
    }
}

impl Eq for PlannedRouteLabel {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LabelAnchor {
    Segment {
        start: CanvasCoord,
        end: CanvasCoord,
    },
    Endpoint {
        endpoint: MarkerEndpoint,
        coord: CanvasCoord,
        direction: StepDirection,
    },
    PlacementHint(CanvasCoord),
}

impl LabelAnchor {
    pub(super) const fn endpoint(self) -> Option<MarkerEndpoint> {
        match self {
            Self::Endpoint { endpoint, .. } => Some(endpoint),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PlannedRoutePaint {
    pub(super) color: CanvasColor,
}

impl PlannedRoutePaint {
    pub(super) fn role(role: AsciiColorRole) -> Self {
        Self {
            color: CanvasColor::role(role),
        }
    }

    fn with_color(self, color: Option<AsciiRgb>) -> Self {
        match color {
            Some(color) => Self {
                color: CanvasColor::Direct(color),
            },
            None => self,
        }
    }

    fn with_edge_style(self, kind: PlannedRouteCellKind, style: GraphEdgeStyle) -> Self {
        match kind {
            PlannedRouteCellKind::EdgeArrow => self.with_color(style.arrow.or(style.line)),
            PlannedRouteCellKind::EdgeLine | PlannedRouteCellKind::RouteCell => {
                self.with_color(style.line)
            }
        }
    }
}

fn route_cell(x: usize, y: usize, ch: char) -> PlannedRouteCell {
    PlannedRouteCell {
        coord: CanvasCoord { x, y },
        ch,
        kind: PlannedRouteCellKind::RouteCell,
        stroke: GraphEdgeStroke::Normal,
        directions: 0,
        unicode: false,
        paint: PlannedRoutePaint::role(AsciiColorRole::EdgeLine),
    }
}

fn edge_line_cell(x: usize, y: usize, ch: char) -> PlannedRouteCell {
    PlannedRouteCell {
        coord: CanvasCoord { x, y },
        ch,
        kind: PlannedRouteCellKind::EdgeLine,
        stroke: GraphEdgeStroke::Normal,
        directions: 0,
        unicode: false,
        paint: PlannedRoutePaint::role(AsciiColorRole::EdgeLine),
    }
}

fn planned_label(
    descriptor: Option<RoutedLabelDescriptor>,
    start: CanvasCoord,
    end: CanvasCoord,
) -> Option<PlannedRouteLabel> {
    let descriptor = descriptor?;
    let placement = routed_label_placement_for_descriptor(start, end, descriptor)?;
    Some(PlannedRouteLabel::with_host_segment(
        descriptor, placement, start, end,
    ))
}

#[cfg(test)]
mod u6_tests {
    use super::*;
    use crate::resource::{AsciiResourceLimitId, AsciiResourcePolicy};
    use merman_model::resources::ResourceProfile;

    #[test]
    fn marker_relocation_reports_checked_grid_overflow() {
        let resources = ResourceContext::new(AsciiResourcePolicy::for_profile(
            ResourceProfile::UnboundedForTrustedInput,
        ));

        let error = marker_relocation_step(
            CanvasCoord {
                x: usize::MAX,
                y: 0,
            },
            StepDirection::Left,
            &resources,
        )
        .expect_err("marker relocation must not turn coordinate overflow into berth exhaustion");

        let AsciiError::ResourceLimitExceeded(details) = error else {
            panic!("expected a grid resource error, got {error:?}");
        };
        assert_eq!(details.limit, AsciiResourceLimitId::MaxGridCells);
        assert_eq!(details.actual, usize::MAX);
    }
}

#[cfg(test)]
mod tests;
