//! Block self-loops with tight corner arcs and exterior lanes for small outlines.

use std::{
    collections::hash_map::Entry,
    f64::consts::{PI, TAU},
    fmt::Write as _,
};

use kurbo::{Arc, ParamCurve, Point, Rect, Vec2};
use merman_layout_shoal::{RoutePoint, Side};
use merman_render_core::{
    Bounds, number_format::canonical_number as number, route_paint::ObstacleOwner,
    route_types::Marker,
};

use super::{
    BlockDiagramLayout, BlockDiagramRenderModel, BlockEdgeMarkerGeometry, BlockLoopFootprint,
    BlockLoopPorts, BlockOrthogonalRoute, BlockShapeBoundary, BlockShapeGeometry, EdgePlacement,
    HashMap, LayoutLabel, LayoutPoint, OperationLayoutWorkControl, Request, Result, RouteClearance,
    RouteStyle, Terminal, Wall, across_coordinate, contact_work, face_span, intersects, knot_point,
    label_box, layout_point, marker_bounds, normal, route_paint, shape_box, to_point,
};

const BASE_RADIUS: f64 = BlockLoopFootprint::RADIUS;
const RADIUS_PITCH: f64 = BlockLoopFootprint::RADIUS_PITCH;
const CONTACT_STEPS: usize = 24;
// Every cardinal extremum is a section boundary, so each section fits its endpoint box.
const SECTION_ANGLE: f64 = PI / 8.0;
const CORNERS: [[Side; 2]; 4] = [
    [Side::Top, Side::Right],
    [Side::Right, Side::Bottom],
    [Side::Bottom, Side::Left],
    [Side::Left, Side::Top],
];
// Move the center in from one face, or from both at an unequal depth to leave room for an arrow.
const TUCKS: [[f64; 2]; 7] = [
    [0.0, 0.0],
    [0.5, 0.0],
    [0.0, 0.5],
    [0.75, 0.0],
    [0.0, 0.75],
    [0.75, 0.375],
    [0.375, 0.75],
];

pub(super) struct LoopPlan {
    pub(super) route: BlockOrthogonalRoute,
    pub(super) points: Vec<LayoutPoint>,
    pub(super) caption: Option<LayoutLabel>,
    marker_walls: Vec<Wall>,
    shaft_walls: Vec<Wall>,
}

impl LoopPlan {
    pub(super) fn marker_walls(&self) -> &[Wall] {
        &self.marker_walls
    }

    pub(super) fn walls(
        &self,
        occurrence: usize,
        caption_outset: f64,
    ) -> impl Iterator<Item = Wall> + '_ {
        self.marker_walls
            .iter()
            .chain(&self.shaft_walls)
            .copied()
            .chain(
                self.caption
                    .as_ref()
                    .map(|label| Wall::label(label, occurrence).outset(caption_outset)),
            )
    }
}

#[derive(PartialEq)]
struct CornerRequest {
    preferred: f64,
    markers: [Option<[f64; 4]>; 2],
    caption_size: Option<[f64; 2]>,
    stroke: f64,
}

#[derive(Clone, Copy, Default)]
struct ExteriorLane {
    placed: usize,
    next_outset: f64,
}

#[derive(Default)]
struct NodeLoops {
    outline_work: usize,
    corners: [Option<Point>; 4],
    placed_corner_arcs: usize,
    exterior: [ExteriorLane; 4],
    failed_corner: Option<CornerRequest>,
}

impl NodeLoops {
    fn new(
        shape: &BlockShapeGeometry,
        body: Rect,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<Self>> {
        let limit = body.width().min(body.height()) / 2.0;
        if !body.is_finite() || !limit.is_finite() || limit <= 0.0 {
            return Ok(None);
        }
        let outline_work = work.checked_mul(2, contact_work(shape))?;
        work.charge_adapter(outline_work)?;
        Ok(contains(shape, body.center()).then(|| Self {
            outline_work,
            ..Self::default()
        }))
    }
}

pub(super) fn place(
    placements: &[EdgePlacement],
    model: &BlockDiagramRenderModel,
    layout: &BlockDiagramLayout,
    (bounds, frames): (&[Rect], &[Rect]),
    walls: &[Wall],
    (route_clearance, style): (RouteClearance, RouteStyle),
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<(EdgePlacement, LoopPlan)>> {
    work.charge_adapter(placements.len())?;
    let loop_count = placements
        .iter()
        .filter(|placement| placement.is_loop())
        .count();
    if loop_count == 0 {
        return Ok(Vec::new());
    }
    let mut ports: HashMap<usize, BlockLoopPorts> = work.try_hash_map(loop_count)?;
    for placement in placements.iter().filter(|placement| placement.is_loop()) {
        let edge = &model.edges[placement.occurrence];
        ports
            .entry(placement.bodies[0] as usize)
            .or_default()
            .add(routing_metrics(placement.markers(edge)));
    }
    work.charge_adapter(placements.len())?;
    let mut plans = work.try_vec_with_capacity(loop_count)?;
    let mut nodes: HashMap<usize, Option<NodeLoops>> = work.try_hash_map(ports.len())?;
    let mut scratch = route_paint::RoutePaintScratch::default();
    let margin = route_clearance.margin;
    for &placement in placements.iter().filter(|placement| placement.is_loop()) {
        let index = placement.bodies[0] as usize;
        let (shape, body) = (&layout.shape_geometries[index], bounds[index]);
        let node = match nodes.entry(index) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(NodeLoops::new(shape, body, work)?),
        };
        let Some(node) = node else { continue };
        let ports = ports[&index];
        let edge = &model.edges[placement.occurrence];
        let label = layout.edges[placement.index]
            .label
            .as_ref()
            .filter(|label| label.width > 0.0 && label.height > 0.0);
        let markers = placement.markers(edge);
        let clearance = LoopClearance {
            placement,
            shape,
            body,
            frame: placement.shared_enclosure.map(|body| frames[body as usize]),
            outline_work: node.outline_work,
            walls,
            earlier: &plans,
            route_clearance,
            stroke: BlockLoopFootprint::stroke(edge.thickness, margin)
                .max(placement.stroke_width / 2.0),
            style,
        };
        let ordered = ports.count > 1
            && matches!(shape.boundary, BlockShapeBoundary::Rectangle { width, height, radius, .. }
                if width.min(height) >= ports.span(margin) + 2.0 * radius);
        let orthogonal = matches!(
            style,
            RouteStyle::Step | RouteStyle::StepBefore | RouteStyle::StepAfter
        );
        let plan = if orthogonal {
            plan_exterior_loop(
                &mut node.exterior,
                ports,
                label,
                markers,
                &clearance,
                &mut scratch,
                work,
            )?
        } else if ordered {
            let exterior = plan_exterior_loop(
                &mut node.exterior,
                ports,
                label,
                markers,
                &clearance,
                &mut scratch,
                work,
            )?;
            match exterior {
                Some(plan) => Some(plan),
                None => plan_corner_loop(node, label, markers, &clearance, work)?,
            }
        } else {
            let corner = plan_corner_loop(node, label, markers, &clearance, work)?;
            match corner {
                Some(plan) => Some(plan),
                None => plan_exterior_loop(
                    &mut node.exterior,
                    ports,
                    label,
                    markers,
                    &clearance,
                    &mut scratch,
                    work,
                )?,
            }
        };
        if let Some(plan) = plan {
            plans.push((placement, plan));
        }
    }
    Ok(plans)
}

fn routing_metrics(markers: [Option<BlockEdgeMarkerGeometry>; 2]) -> [Marker; 2] {
    markers.map(|marker| marker.map(|marker| marker.routing).unwrap_or_default())
}

fn plan_corner_loop(
    node: &mut NodeLoops,
    label: Option<&LayoutLabel>,
    markers: [Option<BlockEdgeMarkerGeometry>; 2],
    clearance: &LoopClearance<'_>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<LoopPlan>> {
    let LoopClearance {
        shape,
        body,
        outline_work,
        stroke,
        ..
    } = *clearance;
    let limit = body.width().min(body.height()) / 2.0;
    let preferred = (BASE_RADIUS + RADIUS_PITCH * node.placed_corner_arcs as f64).min(limit);
    let base = BASE_RADIUS.min(limit);
    // The full circumference bounds the shaft, including its marker chords.
    let required_length =
        BlockLoopFootprint::compact_length(routing_metrics(markers), label.is_some());
    if preferred * TAU < required_length {
        return Ok(None);
    }
    let request = CornerRequest {
        preferred,
        markers: markers.map(|marker| {
            marker.map(|marker| {
                let m = marker.routing;
                [marker.front, m.trim, m.depth, m.width]
            })
        }),
        caption_size: label.map(|label| [label.width, label.height]),
        stroke,
    };
    // Earlier loops only add obstacles. Identical corner candidates cannot become clear.
    if node.failed_corner.as_ref() == Some(&request) {
        return Ok(None);
    }

    let inner = body.center();
    let radii = [
        preferred,
        preferred.midpoint(base),
        base,
        base * 0.8,
        base * 0.6,
    ];
    let radii = radii.into_iter().enumerate().filter_map(|(index, radius)| {
        (radius * TAU >= required_length && (index == 0 || radius < radii[index - 1]))
            .then_some(radius)
    });
    let open = radii
        .clone()
        .flat_map(|radius| TUCKS.map(|tuck| (radius, tuck)));
    // When both neighboring faces are obstructed, refine the two-axis tuck between
    // half and three-quarters of the radius. The marker can fit in the space between
    // two coarse seats even when neither of those seats clears the adjacent walls.
    let tight = radii.flat_map(|radius| {
        (3..=5).flat_map(move |level| {
            let tuck = 0.75 - 2.0_f64.powi(-level);
            [(radius, [0.5, tuck]), (radius, [tuck, 0.5])]
        })
    });
    for (radius, tuck) in open.chain(tight) {
        for (index, sides) in CORNERS.into_iter().enumerate() {
            let normals = sides.map(normal);
            let diagonal = (normals[0] + normals[1]).normalize();
            let corner = match node.corners[index] {
                Some(corner) => corner,
                None => {
                    let extreme = inner
                        + Vec2::new(
                            diagonal.x.signum() * body.width() / 2.0,
                            diagonal.y.signum() * body.height() / 2.0,
                        );
                    work.charge_adapter(work.checked_mul(outline_work, CONTACT_STEPS)?)?;
                    let corner = extreme.lerp(
                        inner,
                        contour_parameter(|t| contains(shape, extreme.lerp(inner, t))),
                    );
                    node.corners[index] = Some(corner);
                    corner
                }
            };
            let center = corner - (normals[0] * tuck[0] + normals[1] * tuck[1]) * radius;
            let half_circle = Arc::new(center, (radius, radius), diagonal.atan2(), PI, 0.0);
            work.charge_adapter(work.checked_mul(outline_work, 2)?)?;
            if contains(shape, half_circle.start()) || !contains(shape, half_circle.end()) {
                continue;
            }
            work.charge_adapter(work.checked_mul(outline_work, 2 * CONTACT_STEPS)?)?;
            let a = contour_parameter(|t| contains(shape, half_circle.eval(-t)));
            let b = contour_parameter(|t| contains(shape, half_circle.eval(t)));
            let arc = half_circle.subsegment(-a..b);
            let across = normals[1] - normals[0];
            if (arc.start() - corner).dot(across) >= 0.0 || (arc.end() - corner).dot(across) <= 0.0
            {
                continue;
            }
            // The reverse direction can put the larger marker in the open approach.
            for (arc, sides) in [(arc, sides), (arc.reversed(), [sides[1], sides[0]])] {
                if let Some(plan) =
                    finish_loop(arc, sides, corner, label, markers, clearance, work)?
                {
                    node.placed_corner_arcs += 1;
                    return Ok(Some(plan));
                }
                if markers.iter().all(Option::is_none) {
                    break;
                }
            }
        }
    }
    node.failed_corner = Some(request);
    Ok(None)
}

fn plan_exterior_loop(
    lanes: &mut [ExteriorLane; 4],
    ports: BlockLoopPorts,
    label: Option<&LayoutLabel>,
    markers: [Option<BlockEdgeMarkerGeometry>; 2],
    clearance: &LoopClearance<'_>,
    scratch: &mut route_paint::RoutePaintScratch,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<LoopPlan>> {
    let LoopClearance {
        placement,
        shape,
        body,
        outline_work,
        route_clearance,
        stroke,
        style,
        ..
    } = *clearance;
    let margin = route_clearance.margin;
    let radius = match style {
        RouteStyle::Rounded(radius) => radius,
        _ => 0.0,
    };
    let pitch = ports.pitch(margin);
    // Two face contacts and up to four outline probes per marker.
    let per_corner = work.checked_mul(outline_work, 1 + 4 * markers.iter().flatten().count())?;
    'corners: for (lane, sides) in lanes.iter_mut().zip(CORNERS) {
        work.charge_adapter(per_corner)?;
        let normals = sides.map(normal);
        let footprint = BlockLoopFootprint::new(
            routing_metrics(markers),
            label.is_some(),
            margin,
            stroke,
            lane.next_outset,
        );
        let ends = std::array::from_fn(|slot| {
            let side = sides[slot];
            let shape_bounds = shape_box(shape);
            let [lo, hi] = face_span(shape_bounds, side);
            let toward_corner = across_coordinate(Point::ORIGIN + normals[1 - slot], side);
            let face_radius = match &shape.boundary {
                BlockShapeBoundary::Rectangle { radius, .. } => *radius,
                _ => 0.0,
            };
            let room = (hi - lo - 2.0 * (face_radius + ports.inset(margin))).max(0.0);
            let slots = 1 + ((room / pitch) as usize).min(ports.count - 1);
            if lane.placed >= slots {
                return None;
            }
            // Move both ports away from the corner by one full ink pitch per lane.
            let offset = ((slots - 1) as f64 / 2.0 - lane.placed as f64) * pitch;
            let across = across_coordinate(Point::new(shape.allocated.x, shape.allocated.y), side)
                + toward_corner * offset;
            let outward = normals[slot];
            let stroke_outset = (body.x1 - shape_bounds.x1).max(0.0);
            let contact = to_point(&shape.face_contact(side, across)?) + outward * stroke_outset;
            let marker = markers[slot];
            let reference = contact + outward * marker.map_or(0.0, |marker| marker.routing.trim);
            if marker
                .is_some_and(|marker| !marker_clears_outline(shape, marker, reference, outward))
            {
                return None;
            }
            let anchor = Terminal::on_runway(contact, body, side, 0.0, footprint.outset, false);
            Some(Terminal {
                contact: RoutePoint::new(contact.x, contact.y, side.axis()),
                anchor: RoutePoint::new(anchor.x, anchor.y, side.axis()),
                side,
                reference,
                marker,
                inward: false,
            })
        });
        let [Some(a), Some(b)] = ends else { continue };
        let ends = [a, b];
        let contacts = ends.each_ref().map(|end| knot_point(end.contact));
        let [a_contact, b_contact] = contacts;
        if (b_contact - a_contact).dot(normals[1]) <= 0.0
            || (a_contact - b_contact).dot(normals[0]) <= 0.0
        {
            continue;
        }
        let [a_turn, b_turn] = ends.each_ref().map(|end| knot_point(end.anchor));
        let far_turn = if normals[0].x == 0.0 {
            Point::new(b_turn.x, a_turn.y)
        } else {
            Point::new(a_turn.x, b_turn.y)
        };
        if !a_turn.is_finite() || !b_turn.is_finite() {
            continue;
        }
        let approaches = [a_turn - normals[0] * radius, b_turn - normals[1] * radius];
        let leads: [Rect; 2] = std::array::from_fn(|slot| {
            Rect::from_points(contacts[slot], approaches[slot]).inflate(stroke, stroke)
        });
        let marker_boxes = ends.each_ref().map(Terminal::marker_bounds);
        if marker_boxes
            .into_iter()
            .zip([leads[1], leads[0]])
            .any(|(marker, lead)| marker.is_some_and(|marker| intersects(marker, lead)))
            || marker_boxes[0]
                .zip(marker_boxes[1])
                .is_some_and(|(a, b)| intersects(a, b))
        {
            continue;
        }

        // Each outer strip covers its straight arm and both adjacent rounded corners.
        let outer =
            approaches.map(|lead| Rect::from_points(lead, far_turn).inflate(stroke, stroke));
        let outer_extent = outer[0].union(outer[1]);
        if !outer_extent.is_finite() || !clearance.clear(outer_extent, &outer, true, None, work)? {
            continue;
        }
        let mut extent = outer_extent;
        for (slot, end) in ends.iter().enumerate() {
            let lead = leads[slot];
            let marker = marker_boxes[slot];
            let ink = marker.map_or(lead, |marker| lead.union(marker));
            let sections = [lead, marker.unwrap_or(lead)];
            let sections = &sections[..1 + usize::from(marker.is_some())];
            if !ink.is_finite() || !clearance.clear(ink, sections, true, Some(end), work)? {
                continue 'corners;
            }
            extent = extent.union(ink);
        }
        let caption = if let Some(label) = label {
            // Keep even a wide caption beyond both rails so it leaves the port corridors open.
            let diagonal = normals[0] + normals[1];
            let gap = footprint.caption_gap;
            let caption = LayoutLabel {
                x: far_turn.x + diagonal.x * (label.width / 2.0 + gap),
                y: far_turn.y + diagonal.y * (label.height / 2.0 + gap),
                ..*label
            };
            let rect = label_box(&caption);
            if !rect.is_finite() || !clearance.clear(rect, &[], false, None, work)? {
                continue;
            }
            Some(caption)
        } else {
            None
        };

        let inner = [
            ends[0].anchor,
            RoutePoint::new(far_turn.x, far_turn.y, sides[1].axis()),
            ends[1].anchor,
        ];
        let request = Request {
            placement,
            ends,
            label: None,
        };
        let mut marker_walls = work.try_vec_with_capacity(2)?;
        marker_walls.extend(request.marker_walls().into_iter().flatten());
        let solved = request.solve([&inner, &[]], work)?;
        work.charge_adapter(solved.points.len())?;
        let Some(route) = solved.paint(style, None, scratch, None, work)? else {
            continue;
        };
        let reach = caption
            .as_ref()
            .map_or(extent, |label| extent.union(label_box(label)));
        // The next lane's bends lie beyond this lane and its label, with room for stroke.
        let reach = (reach.x1 - body.x1)
            .max(body.x0 - reach.x0)
            .max(reach.y1 - body.y1)
            .max(body.y0 - reach.y0);
        lane.next_outset = footprint.next_outset(reach);
        lane.placed += 1;
        let mut points = work.try_vec_with_capacity(solved.points.len())?;
        points.extend(
            solved
                .points
                .into_iter()
                .map(|p| layout_point(knot_point(p))),
        );
        let mut shaft_walls = work.try_vec_with_capacity(4)?;
        shaft_walls.extend(leads.into_iter().chain(outer).map(|rect| Wall {
            rect,
            owner: ObstacleOwner::EdgeLabel(placement.occurrence),
        }));
        return Ok(Some(LoopPlan {
            route,
            points,
            caption,
            marker_walls,
            shaft_walls,
        }));
    }
    Ok(None)
}

fn contains(shape: &BlockShapeGeometry, p: Point) -> bool {
    if let BlockShapeBoundary::Polygon {
        points,
        translation,
    } = &shape.boundary
    {
        let local = p - Vec2::new(
            shape.allocated.x + translation.x,
            shape.allocated.y + translation.y,
        );
        let mut winding = 0;
        for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
            let (a, b) = (to_point(a), to_point(b));
            let cross = (b - a).cross(local - a);
            if cross == 0.0 && (local - a).dot(local - b) <= 0.0 {
                return false;
            }
            if a.y <= local.y && local.y < b.y && cross > 0.0 {
                winding += 1;
            } else if b.y <= local.y && local.y < a.y && cross < 0.0 {
                winding -= 1;
            }
        }
        return winding != 0;
    }
    shape
        .face_contact(Side::Top, p.x)
        .is_some_and(|top| p.y > top.y)
        && shape
            .face_contact(Side::Bottom, p.x)
            .is_some_and(|bottom| p.y < bottom.y)
}

/// Find a contour from its exterior, keeping borderline points out of the fill.
fn contour_parameter(mut inside: impl FnMut(f64) -> bool) -> f64 {
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    for _ in 0..CONTACT_STEPS {
        let mid = lo.midpoint(hi);
        if inside(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    lo
}

struct LoopEnd {
    contact: Point,
    reference: Point,
    fraction: f64,
    marker_box: Option<Rect>,
}

impl LoopEnd {
    fn new(
        arc: Arc,
        start: bool,
        marker: Option<BlockEdgeMarkerGeometry>,
        shape: &BlockShapeGeometry,
    ) -> Option<Self> {
        let at = if start { 0.0 } else { 1.0 };
        let contact = arc.eval(at);
        let Some(marker) = marker else {
            return Some(Self {
                contact,
                reference: contact,
                fraction: at,
                marker_box: None,
            });
        };
        // Leave one drawing unit past the trim so SVG orients the marker along this chord.
        let chord = marker.routing.trim + 1.0;
        let half_angle_sine = chord / (2.0 * arc.radii.x);
        if half_angle_sine >= 1.0 {
            return None;
        }
        let fraction = 2.0 * half_angle_sine.asin() / arc.sweep_angle.abs();
        let fraction = if start { fraction } else { 1.0 - fraction };
        if !(0.0..1.0).contains(&fraction) {
            return None;
        }
        let lead = arc.eval(fraction);
        let outward = (lead - contact).normalize();
        let reference = contact + outward * marker.routing.trim;
        let terminal_box = marker_bounds(marker, reference, outward);
        if !terminal_box.is_finite() || !marker_clears_outline(shape, marker, reference, outward) {
            return None;
        }
        Some(Self {
            contact,
            reference,
            fraction,
            marker_box: Some(terminal_box),
        })
    }
}

fn marker_clears_outline(
    shape: &BlockShapeGeometry,
    marker: BlockEdgeMarkerGeometry,
    reference: Point,
    outward: Vec2,
) -> bool {
    let across = Vec2::new(-outward.y, outward.x) * (marker.routing.width / 2.0);
    let back = reference + outward * marker.routing.depth;
    // Point markers taper to the known contact. Circle and cross markers stand off from it.
    let front_is_clear = if marker.front > 0.0 {
        !contains(shape, reference)
    } else if marker.canonical().is_some() {
        // A filled canonical point is already on the contour; ignore float noise there.
        !contains(shape, reference + outward * 1e-9)
    } else {
        let front = reference - outward * marker.front;
        !contains(shape, front - across) && !contains(shape, front + across)
    };
    front_is_clear && !contains(shape, back - across) && !contains(shape, back + across)
}

struct LoopClearance<'a> {
    placement: EdgePlacement,
    shape: &'a BlockShapeGeometry,
    body: Rect,
    frame: Option<Rect>,
    outline_work: usize,
    walls: &'a [Wall],
    earlier: &'a [(EdgePlacement, LoopPlan)],
    route_clearance: RouteClearance,
    stroke: f64,
    style: RouteStyle,
}

impl LoopClearance<'_> {
    fn clear(
        &self,
        extent: Rect,
        sections: &[Rect],
        allow_contact: bool,
        approach: Option<&Terminal>,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        if self
            .frame
            .is_some_and(|frame| !super::containment::encloses(frame, extent))
        {
            return Ok(false);
        }
        work.charge_adapter(self.earlier.len())?;
        let earlier_walls = self
            .earlier
            .iter()
            .flat_map(|(placement, plan)| plan.walls(placement.occurrence, 0.0));
        for wall in self.walls.iter().copied().chain(earlier_walls) {
            work.charge_adapter(1)?;
            match wall.owner {
                ObstacleOwner::Node(node) if allow_contact && node == self.placement.bodies[0] => {
                    continue;
                }
                ObstacleOwner::EdgeLabel(edge) | ObstacleOwner::Marker(edge, _)
                    if edge == self.placement.occurrence =>
                {
                    continue;
                }
                _ => {}
            }
            if approach.is_some_and(|end| wall.text_behind(self.placement.bodies[0], end)) {
                continue;
            }
            // Sections already include shaft stroke or the complete marker footprint.
            let pad = match wall.owner {
                ObstacleOwner::Node(node) if !self.placement.bodies.contains(&node) => {
                    self.route_clearance.node_outset(0.0)
                }
                _ => self.route_clearance.margin,
            };
            let blocked = wall.rect.inflate(pad, pad);
            if intersects(extent, blocked) {
                work.charge_adapter(sections.len())?;
                if sections.is_empty() || sections.iter().any(|&rect| intersects(rect, blocked)) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

fn finish_loop(
    arc: Arc,
    sides: [Side; 2],
    corner: Point,
    label: Option<&LayoutLabel>,
    markers: [Option<BlockEdgeMarkerGeometry>; 2],
    clearance: &LoopClearance<'_>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<LoopPlan>> {
    let LoopClearance {
        shape,
        body,
        outline_work,
        ..
    } = *clearance;
    work.charge_adapter(work.checked_mul(outline_work, 10)?)?;
    let (Some(a), Some(b)) = (
        LoopEnd::new(arc, true, markers[0], shape),
        LoopEnd::new(arc, false, markers[1], shape),
    ) else {
        return Ok(None);
    };
    let metrics = routing_metrics(markers);
    let radius = arc.radii.x;
    if a.fraction >= b.fraction
        || [&a, &b]
            .into_iter()
            .zip(metrics)
            .zip(sides)
            .any(|((end, marker), side)| {
                let [lo, hi] = face_span(shape_box(shape), side);
                let corner_inset = clearance.route_clearance.margin.min((hi - lo) / 4.0);
                (end.contact - corner).hypot() < corner_inset + marker.width / 2.0
            })
        || a.marker_box
            .zip(b.marker_box)
            .is_some_and(|(a, b)| intersects(a, b))
    {
        return Ok(None);
    }
    let shaft = arc.subsegment(a.fraction..b.fraction);
    let length = radius * shaft.sweep_angle.abs()
        + (shaft.start() - a.reference).hypot()
        + (shaft.end() - b.reference).hypot();
    let covered = metrics.iter().map(|marker| marker.depth).sum::<f64>();
    if length - covered < BlockLoopFootprint::visible_length(label.is_some()) {
        return Ok(None);
    }

    let start_angle = shaft.start_angle;
    let end_angle = start_angle + shaft.sweep_angle;
    let first = (start_angle.min(end_angle) / SECTION_ANGLE).floor() as i32 + 1;
    let last = (start_angle.max(end_angle) / SECTION_ANGLE).ceil() as i32;
    let section_points = (first..last).map(|section| {
        shaft.eval((f64::from(section) * SECTION_ANGLE - start_angle) / shaft.sweep_angle)
    });
    let section_count = usize::try_from(last.saturating_sub(first).max(0))
        .map_err(|_| work.record_arithmetic_overflow())?;
    let mut points = work.try_vec_with_capacity(work.checked_add(section_count, 4)?)?;
    if a.marker_box.is_some() {
        points.push(a.reference);
    }
    points.push(shaft.start());
    if shaft.sweep_angle > 0.0 {
        points.extend(section_points);
    } else {
        points.extend(section_points.rev());
    }
    points.push(shaft.end());
    if b.marker_box.is_some() {
        points.push(b.reference);
    }
    work.charge_adapter(work.checked_mul(outline_work, points.len())?)?;
    if points.iter().any(|&p| !p.is_finite() || contains(shape, p)) {
        return Ok(None);
    }
    let mut occupied = work.try_vec_with_capacity(work.checked_add(points.len(), 2)?)?;
    occupied.extend(points.windows(2).map(|pair| {
        Rect::from_points(pair[0], pair[1]).inflate(clearance.stroke, clearance.stroke)
    }));
    let marker_boxes = [a.marker_box, b.marker_box];
    let shaft_count = occupied.len();
    occupied.extend(marker_boxes.into_iter().flatten());
    let extent = occupied.iter().copied().reduce(|a, b| a.union(b)).unwrap();
    if !extent.is_finite() || !clearance.clear(extent, &occupied, true, None, work)? {
        return Ok(None);
    }

    let caption = if let Some(label) = label {
        let Some(caption) = seat_caption(label, shaft, sides, body.union(extent), clearance, work)?
        else {
            return Ok(None);
        };
        Some(caption)
    } else {
        None
    };

    let EdgePlacement {
        occurrence, bodies, ..
    } = clearance.placement;
    let mut marker_walls = work.try_vec_with_capacity(2)?;
    marker_walls.extend(
        marker_boxes
            .into_iter()
            .zip([&a, &b])
            .zip(sides)
            .filter_map(|((rect, end), side)| {
                let contact = RoutePoint::new(end.contact.x, end.contact.y, side.axis());
                Some(Wall::marker(rect?, occurrence, bodies[0], contact))
            }),
    );
    let mut shaft_walls = work.try_vec_with_capacity(shaft_count)?;
    shaft_walls.extend(occupied.into_iter().take(shaft_count).map(|rect| Wall {
        rect,
        // Shaft reservations use the same owner as facing-lane shafts.
        owner: ObstacleOwner::EdgeLabel(occurrence),
    }));
    points[0] = a.contact;
    let last = points.len() - 1;
    points[last] = b.contact;
    let mut layout_points = work.try_vec_with_capacity(points.len())?;
    layout_points.extend(points.into_iter().map(layout_point));
    Ok(Some(LoopPlan {
        route: BlockOrthogonalRoute {
            path: loop_path(shaft, &a, &b),
            bounds: Bounds {
                min_x: extent.x0,
                min_y: extent.y0,
                max_x: extent.x1,
                max_y: extent.y1,
            },
            marker_refs: [a.reference, b.reference].map(layout_point),
            markers: (metrics[0], metrics[1]),
        },
        points: layout_points,
        caption,
        marker_walls,
        shaft_walls,
    }))
}

fn loop_path(shaft: Arc, a: &LoopEnd, b: &LoopEnd) -> String {
    let mut path = format!("M{},{}", number(a.reference.x), number(a.reference.y));
    if a.marker_box.is_some() {
        let p = shaft.start();
        let _ = write!(path, "L{},{}", number(p.x), number(p.y));
    }
    let radius = number(shaft.radii.x);
    let p = shaft.end();
    let large = u8::from(shaft.sweep_angle.abs() > PI);
    let sweep = u8::from(shaft.sweep_angle > 0.0);
    let _ = write!(
        path,
        "A{radius},{radius} 0 {large},{sweep} {},{}",
        number(p.x),
        number(p.y)
    );
    if b.marker_box.is_some() {
        let _ = write!(path, "L{},{}", number(b.reference.x), number(b.reference.y));
    }
    path
}

fn seat_caption(
    label: &LayoutLabel,
    shaft: Arc,
    sides: [Side; 2],
    extent: Rect,
    clearance: &LoopClearance<'_>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<LayoutLabel>> {
    let [a, b] = sides.map(normal);
    let [vertical, horizontal] = if a.x == 0.0 { [a, b] } else { [b, a] };
    let apex = shaft.eval(0.5);
    let half_label = Vec2::new(label.width / 2.0, label.height / 2.0);
    let half_extent = Vec2::new(extent.width() / 2.0, extent.height() / 2.0);
    for slide in [0.0, -1.0, 1.0] {
        for n in [(a + b).normalize(), vertical, horizontal] {
            let abs = Vec2::new(n.x.abs(), n.y.abs());
            let tangent = Vec2::new(-n.y, n.x);
            let across = Vec2::new(abs.y, abs.x);
            let offset = (extent.center() - apex).dot(n)
                + (half_extent + half_label).dot(abs)
                + clearance.route_clearance.margin.max(4.0);
            let point = apex + n * offset + tangent * (half_label.dot(across) * slide);
            let caption = LayoutLabel {
                x: point.x,
                y: point.y,
                ..*label
            };
            let rect = label_box(&caption);
            if rect.is_finite() && clearance.clear(rect, &[], false, None, work)? {
                return Ok(Some(caption));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc as Shared;

    use kurbo::{BezPath, ParamCurveArclen, PathSeg, Shape};
    use merman_model::families::block::BlockEdge;

    use super::super::{BlockEdgeMarkerTheme, edge_marker_geometry};
    use super::*;
    use crate::block::{BlockAllocatedBounds, BlockRectangleKind, BlockShapeBoundary};
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};

    fn work() -> OperationLayoutWorkControl {
        OperationLayoutWorkControl::new(Shared::new(OperationWorkMeter::new(
            RenderResourcePolicy::constrained(),
        )))
    }

    fn placement(occurrence: usize) -> EdgePlacement {
        EdgePlacement {
            occurrence,
            index: occurrence,
            bodies: [0, 0],
            enclosing_slot: None,
            shared_enclosure: None,
            exterior_composites: [None; 2],
            marker_theme: BlockEdgeMarkerTheme::CLASSIC,
            stroke_width: 1.0,
        }
    }

    fn shape(width: f64, height: f64, boundary: BlockShapeBoundary) -> BlockShapeGeometry {
        BlockShapeGeometry {
            id: "A".into(),
            allocated: BlockAllocatedBounds {
                x: 0.0,
                y: 0.0,
                width,
                height,
            },
            boundary,
        }
    }

    #[test]
    fn a_concave_polygon_notch_remains_outside_the_loop_outline() {
        let mut odd = shape(
            40.0,
            32.0,
            BlockShapeBoundary::Polygon {
                points: [
                    (-20.0, -16.0),
                    (-12.0, 0.0),
                    (-20.0, 16.0),
                    (20.0, 16.0),
                    (20.0, -16.0),
                ]
                .map(|(x, y)| LayoutPoint { x, y })
                .into(),
                translation: LayoutPoint { x: 4.0, y: -2.0 },
            },
        );
        odd.allocated.x = 30.0;
        odd.allocated.y = 50.0;
        let origin = Vec2::new(34.0, 48.0);
        assert!(!contains(&odd, Point::new(-16.0, 0.0) + origin));
        assert!(!contains(&odd, Point::new(-16.0, 8.0) + origin));
        assert!(contains(&odd, Point::new(-16.0, 12.0) + origin));
        assert!(contains(&odd, Point::new(-8.0, 0.0) + origin));
    }

    #[test]
    fn block_self_loop_keeps_four_pixels_between_ink_and_foreign_node() {
        let shape = shape(
            60.0,
            48.0,
            BlockShapeBoundary::Rectangle {
                width: 60.0,
                height: 48.0,
                radius: 6.0,
                kind: BlockRectangleKind::Basic,
            },
        );
        let body = shape_box(&shape);
        let own = Wall {
            rect: body,
            owner: ObstacleOwner::Node(0),
        };
        let mut work = work();
        let mut plan = |walls: &[Wall]| {
            let mut node = NodeLoops::new(&shape, body, &mut work).unwrap().unwrap();
            let clearance = LoopClearance {
                placement: placement(0),
                frame: None,
                shape: &shape,
                body,
                outline_work: node.outline_work,
                walls,
                earlier: &[],
                route_clearance: RouteClearance::new(2.0, false),
                stroke: 0.5,
                style: RouteStyle::Rounded(BASE_RADIUS),
            };
            let plan = plan_corner_loop(&mut node, None, [None; 2], &clearance, &mut work)
                .unwrap()
                .expect("another corner is open");
            BezPath::from_svg(&plan.route.path).unwrap()
        };
        let initial = plan(&[own]).bounding_box();
        let near_x = initial.x1 + 3.5;
        let walls = [
            own,
            Wall {
                rect: Rect::new(near_x, -100.0, near_x + 20.0, 100.0),
                owner: ObstacleOwner::Node(1),
            },
        ];
        let retained_ink = plan(&walls).bounding_box().x1 + 0.5;
        assert!(near_x - retained_ink >= 4.0);
    }

    #[test]
    fn crowded_loop_keeps_a_visible_arc_and_a_chord_aligned_marker() {
        let shape = shape(
            48.24,
            37.0,
            BlockShapeBoundary::Rectangle {
                width: 48.24,
                height: 37.0,
                radius: 6.0,
                kind: BlockRectangleKind::Basic,
            },
        );
        let body = shape_box(&shape);
        let mut walls = vec![Wall {
            rect: body,
            owner: ObstacleOwner::Node(0),
        }];
        for x in [-56.24, 0.0, 56.24] {
            for y in [-45.0, 0.0, 45.0] {
                if x != 0.0 || y != 0.0 {
                    walls.push(Wall {
                        rect: body + Vec2::new(x, y),
                        owner: ObstacleOwner::Node(1),
                    });
                }
            }
        }
        let edge = BlockEdge {
            arrow_type_end: Some("arrow_point".into()),
            ..BlockEdge::default()
        };
        let mut work = work();
        let mut node = NodeLoops::new(&shape, body, &mut work).unwrap().unwrap();
        let clearance = LoopClearance {
            placement: placement(0),
            frame: None,
            shape: &shape,
            body,
            outline_work: node.outline_work,
            walls: &walls,
            earlier: &[],
            route_clearance: RouteClearance::new(2.0, false),
            stroke: BlockLoopFootprint::stroke(edge.thickness, 2.0),
            style: RouteStyle::Rounded(BASE_RADIUS),
        };
        let plan = plan_corner_loop(
            &mut node,
            None,
            [true, false].map(|start| edge_marker_geometry(&edge, start)),
            &clearance,
            &mut work,
        )
        .unwrap()
        .expect("an inset corner arc fits the eight-unit grid gaps");

        let path = BezPath::from_svg(&plan.route.path).unwrap();
        let mut segments = path.segments();
        assert!(matches!(segments.next(), Some(PathSeg::Cubic(_))));
        let Some(PathSeg::Line(chord)) = segments.last() else {
            panic!("the marker requires a straight terminal chord");
        };
        let tip = chord.p1 + (chord.p1 - chord.p0).normalize() * 4.0;
        let contact = plan.points.last().unwrap();
        assert!((tip - Point::new(contact.x, contact.y)).hypot() < 1e-8);
        assert!(
            path.segments()
                .map(|segment| segment.arclen(1e-6))
                .sum::<f64>()
                > 16.0
        );
        let extent = &plan.route.bounds;
        for wall in plan.shaft_walls.iter().chain(&plan.marker_walls) {
            assert!(wall.rect.x0 >= extent.min_x && wall.rect.x1 <= extent.max_x);
            assert!(wall.rect.y0 >= extent.min_y && wall.rect.y1 <= extent.max_y);
            assert!(
                walls[1..]
                    .iter()
                    .all(|block| !intersects(wall.rect, block.rect.inflate(2.0, 2.0)))
            );
        }
    }

    #[test]
    fn repeated_loops_clear_the_real_outline_and_each_others_captions() {
        let circle = BlockShapeBoundary::Circle {
            radius: 24.0,
            width_attribute: 48.0,
            height_attribute: 48.0,
        };
        let diamond = BlockShapeBoundary::Polygon {
            points: [(0.0, -24.0), (24.0, 0.0), (0.0, 24.0), (-24.0, 0.0)]
                .into_iter()
                .map(|(x, y)| LayoutPoint { x, y })
                .collect(),
            translation: LayoutPoint { x: 0.0, y: 0.0 },
        };
        for boundary in [circle, diamond] {
            let shape = shape(48.0, 48.0, boundary);
            let body = shape_box(&shape);
            let label = LayoutLabel {
                x: 0.0,
                y: 0.0,
                width: 28.0,
                height: 12.0,
            };
            let edge = BlockEdge {
                arrow_type_end: Some("arrow_point".into()),
                ..BlockEdge::default()
            };
            let mut walls = vec![Wall {
                rect: body,
                owner: ObstacleOwner::Node(0),
            }];
            let mut work = work();
            let mut node = NodeLoops::new(&shape, body, &mut work).unwrap().unwrap();
            for index in 0..3 {
                let clearance = LoopClearance {
                    placement: placement(index),
                    frame: None,
                    shape: &shape,
                    body,
                    outline_work: node.outline_work,
                    walls: &walls,
                    earlier: &[],
                    route_clearance: RouteClearance::new(2.0, false),
                    stroke: BlockLoopFootprint::stroke(edge.thickness, 2.0),
                    style: RouteStyle::Rounded(BASE_RADIUS),
                };
                let plan = plan_corner_loop(
                    &mut node,
                    Some(&label),
                    [true, false].map(|start| edge_marker_geometry(&edge, start)),
                    &clearance,
                    &mut work,
                )
                .unwrap()
                .expect("a clear corner remains for each self-loop");
                for p in [plan.points.first().unwrap(), plan.points.last().unwrap()] {
                    let outline = shape.intersect(p);
                    assert!((p.x - outline.x).hypot(p.y - outline.y) < 1e-4);
                }
                let caption = plan.caption.unwrap();
                let caption_box = label_box(&caption);
                for wall in walls
                    .iter()
                    .chain(&plan.shaft_walls)
                    .chain(&plan.marker_walls)
                {
                    assert!(!intersects(caption_box, wall.rect));
                }
                let shaft_box = BezPath::from_svg(&plan.route.path).unwrap().bounding_box();
                assert!(!intersects(caption_box, shaft_box));
                walls.extend(plan.shaft_walls);
                walls.extend(plan.marker_walls);
                walls.push(Wall::label(&caption, index));
            }
        }
    }
}
