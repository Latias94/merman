use super::Marker;
use super::contour::ShapePortProfile;
use super::ir::{
    Axis, BorderStitch, Endpoint, KnotKind, MeasuredGraph, Rect, RoutePoint, Side, SolvedGraph,
};
use super::route_paint::{
    self, ObstacleOwner, PaintedRoute, RoutePaintMode, RoutePaintWork, RouteStyle,
};
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{LayoutLabel, LayoutPoint};
use crate::resources::OperationWorkMeter;
use crate::{Error, Result};
use kurbo::Vec2;
use merman_model::OperationPhase;
use merman_render_core::graph_layout::axis_clearance::AxisClearance;
pub(crate) use merman_render_core::route_paint::CanonicalPaintScratch;
use rustc_hash::{FxHashMap, FxHashSet};
use std::ops::Range;

#[cfg(any(
    feature = "diagram-class",
    feature = "diagram-er",
    feature = "diagram-requirement",
    feature = "diagram-state"
))]
pub(crate) fn theme_routing_style(
    edge_style: Option<merman_theme_contract::v2::EdgeStyle>,
) -> super::ir::RoutingStyle {
    edge_style
        .map_or(RouteStyle::Curved, RouteStyle::from_theme)
        .routing_style()
}

#[derive(Debug)]
struct AxisPath {
    occurrence: usize,
    endpoints: (Endpoint, Endpoint),
    contacts: (RoutePoint, RoutePoint),
    sides: (Side, Side),
    markers: (Marker, Marker),
    label_bounds: Option<kurbo::Rect>,
    has_terminal_labels: bool,
    knots: Vec<(Axis, KnotKind)>,
    stitches: Range<usize>,
    corridor_clearance: f64,
}

#[derive(Debug)]
pub(crate) struct CanonicalRoutes {
    #[allow(dead_code, reason = "C4 retains placement on its own family artifact.")]
    pub(crate) placement: crate::layout_frame::GraphPlacement,
    paths: FxHashMap<String, AxisPath>,
    stitches: Vec<BorderStitch>,
    stitch_contacts: Vec<RoutePoint>,
    side_reaches: FxHashMap<(u64, u8), f64>,
    clearance: AxisClearance,
    #[cfg(any(
        feature = "diagram-class",
        feature = "diagram-er",
        feature = "diagram-state"
    ))]
    pub(crate) title_cutouts: Vec<kurbo::Rect>,
    #[cfg(any(
        feature = "diagram-class",
        feature = "diagram-er",
        feature = "diagram-state"
    ))]
    pub(crate) struck_group_titles: FxHashSet<String>,
}

fn side_reach_key(endpoint: Endpoint, side: Side) -> (u64, u8) {
    let ep = match endpoint {
        Endpoint::Node(id) => u64::from(id),
        Endpoint::Group(id) => (1u64 << 32) | u64::from(id),
    };
    let s = match side {
        Side::Top => 0,
        Side::Right => 1,
        Side::Bottom => 2,
        Side::Left => 3,
    };
    (ep, s)
}

#[derive(Clone, Copy)]
pub(crate) enum CaptionClearance<'a> {
    #[allow(
        dead_code,
        reason = "Architecture and C4 supply their own clearance geometry."
    )]
    Avoid,
    /// The routing box can contain space reserved for separate visible shapes and titles.
    #[allow(dead_code, reason = "Architecture supplies a painted node inventory.")]
    AvoidWithPaintedNodes(&'a [PaintedNodeBounds]),
    /// The family clips the painted shafts behind captions after route painting.
    #[cfg(feature = "diagram-c4")]
    Cutout,
}

impl CaptionClearance<'_> {
    fn avoids_captions(self) -> bool {
        match self {
            Self::Avoid | Self::AvoidWithPaintedNodes(_) => true,
            #[cfg(feature = "diagram-c4")]
            Self::Cutout => false,
        }
    }
}

pub(crate) struct PaintedNodeBounds {
    pub(crate) shape: kurbo::Rect,
    pub(crate) title: Option<kurbo::Rect>,
}

pub(crate) struct RouteContours<'a> {
    pub(crate) solved: &'a SolvedGraph,
    pub(crate) profiles: &'a [ShapePortProfile],
}

impl RouteContours<'_> {
    fn group(&self, id: u32, side: Side, port: RoutePoint, radius: f64) -> RoutePoint {
        if radius == 0.0 {
            return port;
        }
        let rect = self.solved.groups[id as usize].rect;
        ShapePortProfile::rounded_rectangle(rect.width, rect.height, radius, radius).contact(
            &rect_center(rect),
            side,
            port,
        )
    }

    pub(crate) fn terminal(
        &self,
        endpoint: Endpoint,
        side: Side,
        port: RoutePoint,
        neighbor: RoutePoint,
        group_corner_radius: impl FnOnce(u32) -> f64,
    ) -> (RoutePoint, Side) {
        match endpoint {
            Endpoint::Node(id) => {
                let index = id as usize;
                let center = rect_center(self.solved.nodes[index]);
                (self.profiles[index].contact(&center, side, port), side)
            }
            Endpoint::Group(id) => (
                self.group(id, side, port, group_corner_radius(id)),
                route_paint::group_lead_side(side, port, neighbor),
            ),
        }
    }
}

fn rect_center(rect: Rect) -> LayoutPoint {
    let center = rect.center();
    LayoutPoint {
        x: center.x,
        y: center.y,
    }
}

pub(crate) struct CanonicalPaintedEdge<Points = Vec<LayoutPoint>> {
    pub(crate) path: PaintedRoute,
    pub(crate) marker_points: [LayoutPoint; 4],
    pub(crate) data_points: Points,
    pub(crate) markers: (Marker, Marker),
}

impl CanonicalPaintedEdge<()> {
    fn with_data_points<Points>(self, data_points: Points) -> CanonicalPaintedEdge<Points> {
        CanonicalPaintedEdge {
            path: self.path,
            marker_points: self.marker_points,
            data_points,
            markers: self.markers,
        }
    }
}

fn layout_points(points: &[RoutePoint]) -> impl ExactSizeIterator<Item = LayoutPoint> + '_ {
    points.iter().map(|p| LayoutPoint { x: p.x, y: p.y })
}

fn missing_paint_geometry(edge_id: &str) -> Error {
    Error::InvalidModel {
        message: format!("Edge `{edge_id}` has no canonical paint geometry"),
    }
}

impl CanonicalRoutes {
    pub(crate) fn from_solved<'id>(
        graph: &MeasuredGraph,
        solved: &SolvedGraph,
        profiles: &[ShapePortProfile],
        group_corner_radius: impl Fn(u32) -> f64,
        edge_ids: impl ExactSizeIterator<Item = &'id str>,
        captions: CaptionClearance<'_>,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        let invalid = |message: &str| Error::InvalidModel {
            message: message.into(),
        };
        if edge_ids.len() != solved.edges.len()
            || graph.edges.len() != solved.edges.len()
            || profiles.len() != solved.nodes.len()
            || matches!(captions, CaptionClearance::AvoidWithPaintedNodes(nodes) if nodes.len() != solved.nodes.len())
        {
            return Err(invalid(
                "Canonical geometry does not match the family bindings",
            ));
        }
        work.charge_adapter(work.checked_add(edge_ids.len(), solved.border_stitches.len())?)?;
        let mut paths = work.try_hash_map(edge_ids.len())?;
        let mut stitch_contacts = work.try_vec_with_capacity(solved.border_stitches.len())?;
        let ObstacleInventory {
            mut obstacles,
            #[cfg(any(
                feature = "diagram-class",
                feature = "diagram-er",
                feature = "diagram-state"
            ))]
            title_cutouts,
        } = obstacle_inventory(solved, captions, work)?;
        let contours = RouteContours { solved, profiles };
        let contact = |endpoint, side, point, neighbor| {
            contours.terminal(endpoint, side, point, neighbor, &group_corner_radius)
        };
        let mut next_stitch = 0;
        for (occurrence, ((id, edge), measured)) in
            edge_ids.zip(&solved.edges).zip(&graph.edges).enumerate()
        {
            work.charge_adapter(work.checked_add(edge.points.len(), id.len())?)?;
            let [first, .., last] = edge.points.as_slice() else {
                return Err(invalid("Missing canonical path terminals"));
            };
            let (from, start_side) = contact(edge.source, edge.ports.0, *first, edge.points[1]);
            let (to, end_side) = contact(
                edge.target,
                edge.ports.1,
                *last,
                edge.points[edge.points.len() - 2],
            );
            let start_stitch = next_stitch;
            for stitch in &solved.border_stitches[start_stitch..] {
                if stitch.edge != occurrence {
                    break;
                }
                let &port = edge
                    .points
                    .get(stitch.point as usize)
                    .ok_or_else(|| invalid("Missing canonical group stitch"))?;
                stitch_contacts.push(contours.group(
                    stitch.group,
                    stitch.side,
                    port,
                    group_corner_radius(stitch.group),
                ));
                next_stitch += 1;
            }
            let path = AxisPath {
                occurrence,
                endpoints: (edge.source, edge.target),
                contacts: (from, to),
                sides: (start_side, end_side),
                markers: (measured.start_marker, measured.end_marker),
                label_bounds: edge.label.as_ref().map(label_bounds),
                has_terminal_labels: edge.start_label.is_some() || edge.end_label.is_some(),
                knots: {
                    let mut knots = work.try_vec_with_capacity(edge.points.len())?;
                    knots.extend(edge.points.iter().map(|p| (p.axis, p.kind)));
                    knots
                },
                stitches: start_stitch..next_stitch,
                corridor_clearance: if (from, to) == (*first, *last) {
                    edge.corridor_clearance
                } else {
                    0.0
                },
            };
            if captions.avoids_captions() {
                work.charge_adapter(2)?;
                obstacles.extend(
                    [
                        (edge.source, from, start_side, measured.start_marker),
                        (edge.target, to, end_side, measured.end_marker),
                    ]
                    .into_iter()
                    .filter_map(|(endpoint, port, side, marker)| {
                        route_paint::marker_obstacle(occurrence, endpoint, port, side, marker)
                    }),
                );
            }
            let mut owned_id = String::new();
            owned_id
                .try_reserve(id.len())
                .map_err(|_| Error::LayoutAllocationFailed { backend: "shoal" })?;
            owned_id.push_str(id);
            if paths.insert(owned_id, path).is_some() {
                return Err(invalid("Duplicate canonical route identifier"));
            }
        }
        let mut side_reaches: FxHashMap<(u64, u8), f64> = FxHashMap::default();
        for path in paths.values() {
            for (endpoint, side, marker) in [
                (path.endpoints.0, path.sides.0, path.markers.0),
                (path.endpoints.1, path.sides.1, path.markers.1),
            ] {
                let reach = route_paint::smooth_marker_reach(marker);
                if reach > 0.0 {
                    let key = side_reach_key(endpoint, side);
                    if let Some(existing) = side_reaches.get_mut(&key) {
                        *existing = existing.max(reach);
                    } else {
                        side_reaches
                            .try_reserve(1)
                            .map_err(|_| Error::LayoutAllocationFailed { backend: "shoal" })?;
                        side_reaches.insert(key, reach);
                    }
                }
            }
        }
        let mut stitches = work.try_vec_with_capacity(solved.border_stitches.len())?;
        stitches.extend_from_slice(&solved.border_stitches);
        Ok(Self {
            placement: Default::default(),
            paths,
            stitches,
            stitch_contacts,
            side_reaches,
            clearance: AxisClearance::new(obstacles),
            #[cfg(any(
                feature = "diagram-class",
                feature = "diagram-er",
                feature = "diagram-state"
            ))]
            title_cutouts,
            #[cfg(any(
                feature = "diagram-class",
                feature = "diagram-er",
                feature = "diagram-state"
            ))]
            struck_group_titles: FxHashSet::default(),
        })
    }

    #[cfg(any(
        feature = "diagram-class",
        feature = "diagram-er",
        feature = "diagram-state"
    ))]
    pub(crate) fn record_struck_group_titles<'a>(
        &mut self,
        solved: &SolvedGraph,
        group_ids: impl Iterator<Item = &'a str>,
    ) {
        self.struck_group_titles.clear();
        for (group, id) in solved.groups.iter().zip(group_ids) {
            if group.title_struck {
                self.struck_group_titles.insert(id.to_owned());
            }
        }
    }

    #[cfg(any(feature = "diagram-requirement", feature = "diagram-usecase"))]
    pub(crate) fn paint(
        &self,
        edge: &crate::model::LayoutEdge,
        translation: Vec2,
        stroke_outset: f64,
        style: RouteStyle,
        work: &OperationWorkMeter,
    ) -> Result<CanonicalPaintedEdge> {
        self.paint_with_scratch(
            edge,
            translation,
            stroke_outset,
            style,
            work,
            &mut CanonicalPaintScratch::default(),
        )
    }

    #[cfg(any(
        feature = "diagram-class",
        feature = "diagram-requirement",
        feature = "diagram-usecase"
    ))]
    pub(crate) fn paint_with_scratch(
        &self,
        edge: &crate::model::LayoutEdge,
        translation: Vec2,
        stroke_outset: f64,
        style: RouteStyle,
        work: &OperationWorkMeter,
        scratch: &mut CanonicalPaintScratch,
    ) -> Result<CanonicalPaintedEdge> {
        self.paint_points_in_phase(
            &edge.id,
            edge.points.iter().map(|p| (p.x, p.y)),
            translation,
            (stroke_outset, stroke_outset),
            style,
            (work, OperationPhase::Emit),
            scratch,
        )
    }

    #[cfg(feature = "diagram-c4")]
    #[expect(
        clippy::too_many_arguments,
        reason = "Route identity and coordinates can come from different layout representations."
    )]
    pub(crate) fn paint_points_with_clearance(
        &self,
        edge_id: &str,
        coordinates: impl ExactSizeIterator<Item = (f64, f64)>,
        translation: Vec2,
        outsets: (f64, f64),
        style: RouteStyle,
        work: &OperationWorkMeter,
        scratch: &mut CanonicalPaintScratch,
    ) -> Result<CanonicalPaintedEdge> {
        self.paint_points_in_phase(
            edge_id,
            coordinates,
            translation,
            outsets,
            style,
            (work, OperationPhase::Layout),
            scratch,
        )
    }

    #[cfg(any(
        feature = "diagram-c4",
        feature = "diagram-class",
        feature = "diagram-requirement",
        feature = "diagram-usecase"
    ))]
    #[expect(
        clippy::too_many_arguments,
        reason = "Route identity and coordinates can come from different layout representations."
    )]
    fn paint_points_in_phase(
        &self,
        edge_id: &str,
        coordinates: impl ExactSizeIterator<Item = (f64, f64)>,
        translation: Vec2,
        outsets: (f64, f64),
        style: RouteStyle,
        (work, phase): (&OperationWorkMeter, OperationPhase),
        scratch: &mut CanonicalPaintScratch,
    ) -> Result<CanonicalPaintedEdge> {
        let paint = RoutePaintWork::new(work, phase);
        let route = self.fill_paint_points(
            edge_id,
            coordinates,
            translation,
            &mut scratch.points,
            paint,
        )?;
        let painted = self.paint_geometry(
            edge_id,
            route,
            translation,
            outsets,
            style,
            (work, phase),
            scratch,
        )?;
        let mut data_points = Vec::new();
        paint.charge(scratch.points.len())?;
        paint.reserve(&mut data_points, scratch.points.len())?;
        data_points.extend(layout_points(&scratch.points));
        Ok(painted.with_data_points(data_points))
    }

    /// Paints an edge whose data points are consumed before the next edge is painted.
    #[cfg(any(feature = "diagram-architecture", feature = "diagram-state"))]
    pub(crate) fn paint_with_borrowed_points<'points>(
        &self,
        edge: &crate::model::LayoutEdge,
        translation: Vec2,
        stroke_outset: f64,
        style: RouteStyle,
        work: &OperationWorkMeter,
        scratch: &'points mut CanonicalPaintScratch,
    ) -> Result<CanonicalPaintedEdge<&'points [LayoutPoint]>> {
        let (painted, _) =
            self.paint_into_scratch(edge, translation, stroke_outset, style, work, scratch)?;
        Ok(painted)
    }

    #[cfg(any(
        feature = "diagram-architecture",
        feature = "diagram-er",
        feature = "diagram-state"
    ))]
    pub(crate) fn paint_into_scratch<'points>(
        &self,
        edge: &crate::model::LayoutEdge,
        translation: Vec2,
        stroke_outset: f64,
        style: RouteStyle,
        work: &OperationWorkMeter,
        scratch: &'points mut CanonicalPaintScratch,
    ) -> Result<(
        CanonicalPaintedEdge<&'points [LayoutPoint]>,
        &'points mut route_paint::RoutePaintScratch,
    )> {
        let phase = OperationPhase::Emit;
        let paint = RoutePaintWork::new(work, phase);
        let route = self.fill_paint_points(
            &edge.id,
            edge.points.iter().map(|p| (p.x, p.y)),
            translation,
            &mut scratch.points,
            paint,
        )?;
        let painted = self.paint_geometry(
            &edge.id,
            route,
            translation,
            (stroke_outset, stroke_outset),
            style,
            (work, phase),
            scratch,
        )?;
        scratch.data_points.clear();
        paint.charge(scratch.points.len())?;
        paint.reserve(&mut scratch.data_points, scratch.points.len())?;
        scratch.data_points.extend(layout_points(&scratch.points));
        Ok((
            painted.with_data_points(scratch.data_points.as_slice()),
            &mut scratch.route,
        ))
    }

    // Specialize only point preparation for each source iterator.
    fn fill_paint_points(
        &self,
        edge_id: &str,
        coordinates: impl ExactSizeIterator<Item = (f64, f64)>,
        translation: Vec2,
        points: &mut Vec<RoutePoint>,
        work: RoutePaintWork<'_>,
    ) -> Result<&AxisPath> {
        let route = self
            .paths
            .get(edge_id)
            .filter(|route| route.knots.len() == coordinates.len())
            .ok_or_else(|| missing_paint_geometry(edge_id))?;
        points.clear();
        work.charge(coordinates.len())?;
        work.reserve(points, coordinates.len())?;
        points.extend(
            coordinates
                .zip(&route.knots)
                .map(|((x, y), &(axis, kind))| RoutePoint {
                    x: x + translation.x,
                    y: y + translation.y,
                    axis,
                    kind,
                }),
        );
        Ok(route)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The shared painter takes route identity and prepared metadata separately."
    )]
    fn paint_geometry(
        &self,
        edge_id: &str,
        route: &AxisPath,
        translation: Vec2,
        (stroke_outset, node_outset): (f64, f64),
        style: RouteStyle,
        (work, phase): (&OperationWorkMeter, OperationPhase),
        scratch: &mut CanonicalPaintScratch,
    ) -> Result<CanonicalPaintedEdge<()>> {
        let paint = RoutePaintWork::new(work, phase);
        let translated = |p: RoutePoint| RoutePoint {
            x: p.x + translation.x,
            y: p.y + translation.y,
            ..p
        };
        let points = &mut scratch.points;
        let [start, .., end] = points.as_mut_slice() else {
            return Err(missing_paint_geometry(edge_id));
        };
        let contacts = (translated(route.contacts.0), translated(route.contacts.1));
        (*start, *end) = contacts;
        let stitches = &self.stitches[route.stitches.clone()];
        paint.charge(stitches.len())?;
        for (stitch, &contact) in stitches
            .iter()
            .zip(&self.stitch_contacts[route.stitches.clone()])
        {
            points[stitch.point as usize] = translated(contact);
        }
        let (start_ref, start_lead) =
            route_paint::marker_lead(contacts.0, route.sides.0, route.markers.0);
        let (end_ref, end_lead) =
            route_paint::marker_lead(contacts.1, route.sides.1, route.markers.1);
        let (start_reach, end_reach) = if style == RouteStyle::Curved {
            (
                self.side_reaches
                    .get(&side_reach_key(route.endpoints.0, route.sides.0))
                    .copied()
                    .unwrap_or(0.0),
                self.side_reaches
                    .get(&side_reach_key(route.endpoints.1, route.sides.1))
                    .copied()
                    .unwrap_or(0.0),
            )
        } else {
            (0.0, 0.0)
        };
        let synced_lead = start_reach > route_paint::smooth_marker_reach(route.markers.0)
            || end_reach > route_paint::smooth_marker_reach(route.markers.1);
        let clearance = if style == RouteStyle::Curved
            && !synced_lead
            && route.corridor_clearance > stroke_outset.max(node_outset)
            && stitches.is_empty()
            && !paint.may_use_rounded_crossbar(
                points,
                route.sides,
                route.markers,
                &mut scratch.route,
            )? {
            None
        } else {
            Some(
                self.clearance
                    .resolve_with_phase(work, phase, || Ok(Vec::new()))?
                    .for_edge(
                        route.occurrence,
                        route.endpoints,
                        -translation,
                        stroke_outset,
                    )
                    .with_node_outset(node_outset)
                    .map_err(|error| paint.map_error(error, Some(edge_id)))?
                    .with_terminal_contacts(route.contacts)
                    .with_label_bounds(route.label_bounds.map(|label| label + translation))
                    .with_terminal_labels(route.has_terminal_labels),
            )
        };
        let path = route_paint::RoutePaintRequest {
            points,
            sides: route.sides,
            style,
            markers: route.markers,
            curve_terminals: if start_reach > 0.0 || end_reach > 0.0 {
                route_paint::CurveTerminals::SmoothWithReach(start_reach, end_reach)
            } else {
                route_paint::CurveTerminals::Smooth
            },
            stitches,
            clearance,
        }
        .paint_svg(&mut scratch.route, RoutePaintMode::Solved, paint)
        .map_err(|error| paint.map_error(error, Some(edge_id)))?;
        Ok(CanonicalPaintedEdge {
            path,
            marker_points: [start_ref, start_lead, end_lead, end_ref],
            data_points: (),
            markers: route.markers,
        })
    }
}

fn bounds(rect: Rect) -> kurbo::Rect {
    kurbo::Rect::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height)
}

fn label_bounds(label: &LayoutLabel) -> kurbo::Rect {
    kurbo::Rect::from_center_size((label.x, label.y), (label.width, label.height))
}

#[derive(Default)]
struct ObstacleInventory {
    obstacles: Vec<(kurbo::Rect, ObstacleOwner)>,
    #[cfg(any(
        feature = "diagram-class",
        feature = "diagram-er",
        feature = "diagram-state"
    ))]
    title_cutouts: Vec<kurbo::Rect>,
}

fn obstacle_inventory(
    solved: &SolvedGraph,
    captions: CaptionClearance<'_>,
    work: &mut OperationLayoutWorkControl,
) -> Result<ObstacleInventory> {
    if solved.edges.is_empty() {
        return Ok(ObstacleInventory::default());
    }
    let mut shapes = work.checked_add(solved.nodes.len(), solved.groups.len())?;
    if matches!(captions, CaptionClearance::AvoidWithPaintedNodes(_)) {
        shapes = work.checked_add(shapes, solved.nodes.len())?;
    }
    work.charge_adapter(work.checked_add(shapes, solved.edges.len())?)?;
    let mut entries = Vec::new();
    let edge_slots = if captions.avoids_captions() {
        work.checked_mul(solved.edges.len(), 5)?
    } else {
        0
    };
    entries
        .try_reserve(work.checked_add(shapes, edge_slots)?)
        .map_err(|_| Error::LayoutAllocationFailed { backend: "shoal" })?;
    if let CaptionClearance::AvoidWithPaintedNodes(nodes) = captions {
        for (index, node) in nodes.iter().enumerate() {
            let owner = ObstacleOwner::Node(index as u32);
            entries.push((node.shape, owner));
            entries.extend(node.title.map(|title| (title, owner)));
        }
    } else {
        for (index, &node) in solved.nodes.iter().enumerate() {
            entries.push((bounds(node), ObstacleOwner::Node(index as u32)));
        }
    }
    #[cfg(any(
        feature = "diagram-class",
        feature = "diagram-er",
        feature = "diagram-state"
    ))]
    let mut title_cutouts = Vec::new();
    for (index, group) in solved.groups.iter().enumerate() {
        if let Some(title) = &group.title {
            entries.push((label_bounds(title), ObstacleOwner::GroupTitle(index as u32)));
            #[cfg(any(
                feature = "diagram-class",
                feature = "diagram-er",
                feature = "diagram-state"
            ))]
            if let Some(footprint) = merman_render_core::svg_output::cutout::title_footprint(title)
            {
                work.charge_adapter(1)?;
                title_cutouts
                    .try_reserve(1)
                    .map_err(|_| Error::LayoutAllocationFailed { backend: "shoal" })?;
                title_cutouts.push(footprint);
            }
        }
    }
    if captions.avoids_captions() {
        for (index, edge) in solved.edges.iter().enumerate() {
            for label in [&edge.label, &edge.start_label, &edge.end_label]
                .into_iter()
                .flatten()
            {
                entries.push((label_bounds(label), ObstacleOwner::EdgeLabel(index)));
            }
        }
    }
    Ok(ObstacleInventory {
        obstacles: entries,
        #[cfg(any(
            feature = "diagram-class",
            feature = "diagram-er",
            feature = "diagram-state"
        ))]
        title_cutouts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph_layout::ir::{Direction, MeasuredEdge, RoutingStyle, Size, SolvedEdge};
    use crate::resources::RenderResourcePolicy;
    use std::sync::Arc;

    #[test]
    fn terminal_captions_keep_the_solved_sweep_from_being_shortcut() {
        let point = |x, y| RoutePoint::new(x, y, Axis::Vertical);
        let points = [
            (0.0, 0.0),
            (0.0, 20.0),
            (6.0, 50.0),
            (0.0, 80.0),
            (0.0, 100.0),
        ];
        let caption = LayoutLabel {
            x: 0.0,
            y: 50.0,
            width: 2.0,
            height: 8.0,
        };
        let source = Endpoint::Node(0);
        let target = Endpoint::Node(1);
        let node_rect = |y| Rect {
            x: -10.0,
            y,
            width: 20.0,
            height: 20.0,
        };
        let node_profile = ShapePortProfile::rectangle(20.0, 20.0);
        let mut solved = SolvedGraph {
            nodes: vec![node_rect(-20.0), node_rect(100.0)],
            node_ranks: vec![],
            groups: vec![],
            edges: vec![SolvedEdge {
                source,
                target,
                points: points.map(|(x, y)| point(x, y)).to_vec(),
                ports: (Side::Bottom, Side::Top),
                label: None,
                start_label: None,
                end_label: None,
                corridor_clearance: 0.0,
                reversed_for_ranking: false,
            }],
            border_stitches: vec![],
            direction: Direction::Down,
            bounds: Size {
                width: 20.0,
                height: 140.0,
            },
        };
        let graph = MeasuredGraph {
            direction: Direction::Down,
            routing: RoutingStyle::Curved,
            node_spacing: 20.0,
            rank_spacing: 100.0,
            component_spacing: 20.0,
            inherit_crossed_group_direction: false,
            nodes: vec![],
            groups: vec![],
            edges: vec![MeasuredEdge {
                source,
                target,
                min_rank_span: 1,
                weight: 1.0,
                label: None,
                start_label: None,
                end_label: None,
                start_marker: Marker {
                    trim: 3.0,
                    depth: 8.0,
                    width: 10.0,
                },
                end_marker: Marker {
                    trim: 4.0,
                    depth: 8.0,
                    width: 10.0,
                },
            }],
        };
        let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
        let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
        let mut scratch = CanonicalPaintScratch::default();
        for (start, end) in [(false, false), (true, false), (false, true)] {
            solved.edges[0].start_label = start.then(|| caption.clone());
            solved.edges[0].end_label = end.then(|| caption.clone());
            let routes = CanonicalRoutes::from_solved(
                &graph,
                &solved,
                &[node_profile.clone(), node_profile.clone()],
                |_| 0.0,
                ["edge"].into_iter(),
                CaptionClearance::Avoid,
                &mut work,
            )
            .unwrap();
            let route = routes
                .fill_paint_points(
                    "edge",
                    points.into_iter(),
                    Vec2::ZERO,
                    &mut scratch.points,
                    RoutePaintWork::new(&meter, OperationPhase::Emit),
                )
                .unwrap();
            let painted = routes
                .paint_geometry(
                    "edge",
                    route,
                    Vec2::ZERO,
                    (0.5, 0.5),
                    RouteStyle::Curved,
                    (&meter, OperationPhase::Emit),
                    &mut scratch,
                )
                .unwrap();
            if start || end {
                assert!(painted.path.bounds.max_x >= 6.0, "{}", painted.path.d);
            } else {
                assert_eq!(painted.path.d, "M0,3L0,96");
            }
        }
    }
}
