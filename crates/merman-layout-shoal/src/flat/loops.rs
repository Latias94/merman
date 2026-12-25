//! Single source of truth for flat self-loop geometry: pre-layout side selection,
//! node-size and margin reservation, and post-layout path and label placement.

use super::corridor::{
    NO_CORRIDOR, Obstacles, Owner, RouteWalls, advance, centered_bounds, corridor_path, finite,
    norm_bits, on_normal_line, projection, route_point, write_route,
};
use super::ports::{Port, PortRunway, face_anchor_offset, measured_face_span, on_face, resolve};
use super::route_scene::{along_side, point};
use super::{Component, Drawing, Loop, canonical_size, to_canonical_port};
use crate::geom::Bounds;
use crate::work::{LayoutResult, Work, filled, push, reserved};
use crate::{
    Axis, Direction, EdgeGeometry, EdgeSpec, Graph, LayoutError, NodeSpec, Options, Point,
    PortSideHint, Rect, RoutingStyle, Side, Size, Spacing, WorkError,
};

const MIN_ARM_SPAN: f64 = 10.0;
const PRECISION: LayoutError =
    LayoutError::Precision("self-loop clearance exceeds finite coordinates");

#[derive(Clone, Copy, Default)]
struct LoopFace {
    count: usize,
    width: f64,
    reach: f64,
}

#[derive(Clone, Copy, Default)]
struct NodeLoops {
    count: usize,
    auto_count: usize,
    faces: [LoopFace; 4],
    explicit_faces: [usize; 4],
    incident: [usize; 2],
    has_auto: bool,
    prefer_vertical: bool,
    flip_primary: bool,
}

const SINGLE_SIDE_LOOP_CAP: usize = 3;

fn auto_loop_sides(prefer_vertical: bool, flip_primary: bool) -> (Side, Side) {
    let primary = if prefer_vertical {
        if flip_primary {
            Side::Top
        } else {
            Side::Bottom
        }
    } else if flip_primary {
        Side::Left
    } else {
        Side::Right
    };
    let secondary = match primary {
        Side::Right => Side::Left,
        Side::Left => Side::Right,
        Side::Bottom => Side::Top,
        Side::Top => Side::Bottom,
    };
    (primary, secondary)
}

fn auto_loop_side(slot_index: usize, prefer_vertical: bool, flip_primary: bool) -> Side {
    let (primary, secondary) = auto_loop_sides(prefer_vertical, flip_primary);
    if slot_index < SINGLE_SIDE_LOOP_CAP {
        primary
    } else {
        secondary
    }
}

/// Shared per-face contact span geometry used by both pre-layout reservation and post-layout seeding.
#[derive(Clone, Copy, Debug)]
struct FaceLoopSpan {
    anchor_offset: f64,
    span: f64,
    safe: f64,
    arm_room: f64,
}

impl FaceLoopSpan {
    fn compute(
        node: &NodeSpec,
        direction: Direction,
        side: Side,
        face_len: f64,
        marker_half_width: f64,
        corner_clearance: f64,
    ) -> Self {
        let anchor_offset = face_anchor_offset(node, side, direction).unwrap_or(0.0);
        let extent = (face_len * 0.5 - anchor_offset.abs()).max(0.0);
        let measured = measured_face_span(node, side.axis());
        let span = measured.unwrap_or(face_len).min(2.0 * extent);
        let inset = corner_clearance.min(face_len * 0.25);
        let safe = (extent - marker_half_width - inset).max(0.0);
        // A measured span already excludes the contour corners. The minimum arm
        // spread may use that span while keeping the ink inside the box extent.
        let arm_room = if measured.is_some() {
            (extent - marker_half_width.max(inset)).max(0.0)
        } else {
            safe
        };
        Self {
            anchor_offset: if anchor_offset == 0.0 {
                0.0
            } else {
                anchor_offset
            },
            span,
            safe,
            arm_room: arm_room.min(span * 0.5),
        }
    }

    fn usable(self) -> f64 {
        2.0 * self.safe.min(self.span * 0.5)
    }

    fn needs_shared_stem(
        self,
        (count, marker_width): (usize, f64),
        hints: [PortSideHint; 2],
        spacing: &Spacing,
    ) -> bool {
        // Distinct contacts on a crowded face would put neighboring marker ink in the shafts.
        hints == [PortSideHint::Auto; 2]
            && count > 1
            && marker_width > 0.0
            && self.usable() < (2 * count - 1) as f64 * marker_width.max(spacing.min_port_pitch)
    }

    fn contact_offset(self, nth: usize, side_total: usize) -> f64 {
        if side_total <= 1 {
            let nominal = (self.span * 0.25).min(self.safe);
            nominal.max(self.arm_room.min(MIN_ARM_SPAN * 0.5))
        } else {
            (self.span * 0.5).min(self.safe) * (2 * nth + 1) as f64 / (2 * side_total - 1) as f64
        }
    }
}

/// Shared concentric-ring parameters used by both pre-layout margin reservation and
/// post-layout `coincident_loop_path`.
#[derive(Clone, Copy, Debug)]
struct CoincidentMetrics {
    step: f64,
    base_radius: f64,
    stacked: bool,
}

impl CoincidentMetrics {
    fn new(side_total: usize, depth: f64, spacing: &Spacing) -> Self {
        let stacked = side_total > 1;
        let step = spacing
            .port_pitch
            .max(spacing.edge)
            .max(spacing.loop_gap)
            .max(8.0);
        let base_radius = spacing
            .loop_gap
            .max(spacing.edge)
            .max(spacing.port_pitch / 2.0)
            .max(MIN_ARM_SPAN * 0.5)
            .max(if stacked { 8.0 } else { depth / 4.0 });
        Self {
            step,
            base_radius,
            stacked,
        }
    }

    fn radius(self, nth: usize) -> LayoutResult<f64> {
        if self.stacked {
            finite(self.base_radius + nth as f64 * self.step)
        } else {
            Ok(self.base_radius)
        }
    }

    fn lead_gap(self, runway: f64, radius: f64, spacing: &Spacing) -> f64 {
        if runway == 0.0 && spacing.edge == 0.0 {
            radius
        } else {
            spacing.edge
        }
    }

    fn fork_inset(self, nth: usize, side_total: usize) -> LayoutResult<f64> {
        if self.stacked {
            finite((side_total - 1 - nth) as f64 * self.step)
        } else {
            Ok(0.0)
        }
    }

    fn min_outer_from_lead(self, nth: usize, side_total: usize) -> LayoutResult<f64> {
        if self.stacked {
            finite((side_total - 1) as f64 * self.step + self.base_radius + nth as f64 * self.step)
        } else {
            Ok(self.base_radius)
        }
    }

    fn slot_outer_front(
        self,
        nth: usize,
        count: usize,
        runway: f64,
        depth: f64,
        spacing: &Spacing,
    ) -> LayoutResult<f64> {
        let radius = self.radius(nth)?;
        let lead = finite(runway + self.lead_gap(runway, radius, spacing))?;
        let min_outer = finite(lead + self.min_outer_from_lead(nth, count)?)?;
        Ok(min_outer.max(depth))
    }
}

fn explicit_port_side(port: PortSideHint) -> Option<Side> {
    match port {
        PortSideHint::Side(side) | PortSideHint::FixedOffset { side, .. } => Some(side),
        PortSideHint::Auto => None,
    }
}

fn explicit_loop_side(canonical: [PortSideHint; 2]) -> Option<Side> {
    match (
        explicit_port_side(canonical[0]),
        explicit_port_side(canonical[1]),
    ) {
        (Some(sa), Some(sb)) if sa == sb => Some(sa),
        (Some(side), None) | (None, Some(side)) => Some(side),
        _ => None,
    }
}

fn coincident_fixed_offset(canonical: [PortSideHint; 2], side: Side) -> Option<f64> {
    match canonical {
        [
            PortSideHint::FixedOffset {
                side: sa,
                offset: oa,
            },
            PortSideHint::FixedOffset {
                side: sb,
                offset: ob,
            },
        ] if sa == side && sb == side && oa == ob => Some(if oa == 0.0 { 0.0 } else { oa }),
        _ => None,
    }
}

/// Slide directions for loop labels perpendicular to `side`: index 0 moves toward negative
/// canonical coordinates (`Top` / `Left`) and wins distance ties in `Obstacles::shortest_slide`.
fn label_slide_sides(side: Side) -> [Side; 2] {
    if side.axis() == Axis::Horizontal {
        [Side::Top, Side::Bottom]
    } else {
        [Side::Left, Side::Right]
    }
}

/// Exact `(neg_extent, pos_extent)` transverse reach around the shared anchor produced by
/// `place_coincident_loop_label_at_front` + `loop_label` (`Obstacles::shortest_slide`).
///
/// Label 0 is seated centered on the anchor (`[-h0/2, +h0/2]`). Each subsequent positive-area
/// label slides to whichever side requires the shorter shift, breaking ties toward
/// `label_slide_sides()[0]` (negative canonical direction). For two coincident tall labels
/// `(h0, h1)`, this reserves `(h0 / 2 + h1, h0 / 2)` instead of under-reserving the slide side.
fn coincident_label_extents(labels: impl IntoIterator<Item = (f64, f64)>) -> (f64, f64) {
    let mut neg = 0.0_f64;
    let mut pos = 0.0_f64;
    let mut has_area_stack = false;
    for (along, across) in labels {
        if across <= 0.0 {
            continue;
        }
        if along <= 0.0 {
            neg = neg.max(across * 0.5);
            pos = pos.max(across * 0.5);
            continue;
        }
        if !has_area_stack {
            neg = neg.max(across * 0.5);
            pos = pos.max(across * 0.5);
            has_area_stack = true;
        } else {
            let half = across * 0.5;
            if pos + half < neg + half {
                pos += across;
            } else {
                neg += across;
            }
        }
    }
    (neg, pos)
}

/// Pre-layout self-loop side selection, rectangle-face sizing, and margin reservation.
pub(super) fn reserve_margins(
    components: &mut [Component],
    owner: &[u32],
    local: &[u32],
    pending_loops: &[(u32, usize)],
    graph: &Graph,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if pending_loops.is_empty() {
        return Ok(());
    }
    let s = options.spacing;
    let n = graph.nodes.len();
    work.charge(n)?;
    let mut bank_indices = filled(n, usize::MAX)?;
    let mut loop_banks = Vec::<(usize, NodeLoops)>::new();

    for &(edge_id, a) in pending_loops {
        work.visit(1)?;
        let spec = &graph.edges[edge_id as usize];
        let slot = &mut bank_indices[a];
        if *slot == usize::MAX {
            *slot = loop_banks.len();
            push(&mut loop_banks, (a, NodeLoops::default()))?;
        }
        let bank = &mut loop_banks[*slot].1;
        let canonical = [spec.source_port, spec.target_port]
            .map(|port| to_canonical_port(graph.direction, port));
        let default_side = if let Some(side) = explicit_loop_side(canonical) {
            bank.explicit_faces[side as usize] += 1;
            side
        } else {
            if canonical == [PortSideHint::Auto, PortSideHint::Auto] {
                bank.has_auto = true;
            }
            let side = auto_loop_side(bank.auto_count, false, false);
            bank.auto_count += 1;
            side
        };
        bank.count += 1;
        let face = &mut bank.faces[default_side as usize];
        face.count += 1;
        let [start, end] = spec.port_widths();
        face.width = face.width.max(start).max(end);
    }

    work.charge(pending_loops.len())?;
    let mut check_occupied_faces = false;
    for (id, bank) in &mut loop_banks {
        work.visit(1)?;
        let node = &graph.nodes[*id];
        let node_size = canonical_size(graph.direction, node.size);
        let mut prefer_vertical = false;
        if node_size.width > node_size.height {
            if node_size.height == 0.0 {
                // A zero-depth node has no lateral face on which to seat a loop.
                prefer_vertical = true;
            } else if bank.has_auto {
                let side_total = bank.faces[Side::Right as usize]
                    .count
                    .max(bank.faces[Side::Left as usize].count);
                if side_total > 1 {
                    let max_marker_w = bank.faces[Side::Right as usize]
                        .width
                        .max(bank.faces[Side::Left as usize].width);
                    let min_pitch = if max_marker_w > 0.0 {
                        max_marker_w.max(s.min_port_pitch)
                    } else {
                        2.0
                    };
                    let required_span = (2 * side_total - 1) as f64 * min_pitch;
                    let usable_h = FaceLoopSpan::compute(
                        node,
                        graph.direction,
                        Side::Right,
                        node_size.height,
                        max_marker_w * 0.5,
                        s.corner_clearance,
                    )
                    .usable();
                    let usable_w = FaceLoopSpan::compute(
                        node,
                        graph.direction,
                        Side::Bottom,
                        node_size.width,
                        max_marker_w * 0.5,
                        s.corner_clearance,
                    )
                    .usable();
                    prefer_vertical = usable_h < required_span && usable_w > usable_h;
                    check_occupied_faces |= prefer_vertical;
                }
            }
        }
        bank.count = 0;
        bank.auto_count = 0;
        bank.faces = [LoopFace::default(); 4];
        bank.prefer_vertical = prefer_vertical;
        bank.flip_primary = if prefer_vertical {
            bank.explicit_faces[Side::Top as usize] < bank.explicit_faces[Side::Bottom as usize]
        } else {
            bank.explicit_faces[Side::Left as usize] < bank.explicit_faces[Side::Right as usize]
        };
    }

    // Only an automatic bank that would move off a usable lateral face needs the scan.
    // Automatic ranked edges use flow faces. Explicit sides are in physical coordinates.
    if check_occupied_faces {
        for component in components.iter() {
            work.visit(component.ids.len())?;
            if !component.ids.iter().any(|&id| {
                loop_banks
                    .get(bank_indices[id as usize])
                    .is_some_and(|(id, bank)| {
                        bank.prefer_vertical
                            && canonical_size(graph.direction, graph.nodes[*id].size).height > 0.0
                    })
            }) {
                continue;
            }
            for link in &component.links {
                work.visit(1)?;
                let edge = &graph.edges[link.edge as usize];
                for (node, port) in [(link.from, edge.source_port), (link.to, edge.target_port)] {
                    let id = component.ids[node as usize] as usize;
                    if let Some((_, bank)) = loop_banks.get_mut(bank_indices[id])
                        && bank.prefer_vertical
                    {
                        let axis = explicit_port_side(to_canonical_port(graph.direction, port))
                            .map_or(Axis::Vertical, Side::axis);
                        bank.incident[usize::from(axis == Axis::Vertical)] += 1;
                    }
                }
            }
        }
        for (id, bank) in &mut loop_banks {
            work.visit(1)?;
            let [cross_ends, flow_ends] = bank.incident;
            if flow_ends != 0
                && flow_ends >= cross_ends
                && canonical_size(graph.direction, graph.nodes[*id].size).height > 0.0
            {
                bank.prefer_vertical = false;
                bank.flip_primary = bank.explicit_faces[Side::Left as usize]
                    < bank.explicit_faces[Side::Right as usize];
            }
        }
    }

    for &(edge_id, a) in pending_loops {
        work.visit(1)?;
        let c = &mut components[owner[a] as usize];
        let spec = &graph.edges[edge_id as usize];
        let from = local[a];
        let bank = &mut loop_banks[bank_indices[a]].1;
        let canonical = [spec.source_port, spec.target_port]
            .map(|port| to_canonical_port(graph.direction, port));
        let [start_w, end_w] = spec.port_widths();
        let edge_width = start_w.max(end_w);
        let side = if let Some(side) = explicit_loop_side(canonical) {
            side
        } else {
            let vertical =
                canonical == [PortSideHint::Auto, PortSideHint::Auto] && bank.prefer_vertical;
            let (primary, secondary) = auto_loop_sides(vertical, bank.flip_primary);
            let node = &c.nodes[from as usize];
            let node_size = canonical_size(graph.direction, node.size);
            let can_grow = node.contour == crate::ShapeContourHint::Rectangle
                && node.solver.boundary.is_none()
                && node.port_span.is_none()
                && node.perpendicular_port_span.is_none()
                && node.anchor_y.is_none();
            let primary_face = bank.faces[primary as usize];
            let secondary_face = bank.faces[secondary as usize];
            let primary_crowded = !can_grow && primary_face.count > 0 && {
                let p_next_w = primary_face.width.max(edge_width);
                let p_len = match primary.axis() {
                    Axis::Horizontal => node_size.height,
                    Axis::Vertical => node_size.width,
                };
                let p_span = FaceLoopSpan::compute(
                    node,
                    graph.direction,
                    primary,
                    p_len,
                    p_next_w * 0.5,
                    s.corner_clearance,
                );
                let s_next_w = secondary_face.width.max(edge_width);
                let s_len = match secondary.axis() {
                    Axis::Horizontal => node_size.height,
                    Axis::Vertical => node_size.width,
                };
                let s_span = FaceLoopSpan::compute(
                    node,
                    graph.direction,
                    secondary,
                    s_len,
                    s_next_w * 0.5,
                    s.corner_clearance,
                );
                p_span.needs_shared_stem((primary_face.count + 1, p_next_w), canonical, &s)
                    && !s_span.needs_shared_stem(
                        (secondary_face.count + 1, s_next_w),
                        canonical,
                        &s,
                    )
                    && s_span.contact_offset(0, secondary_face.count + 1) > 0.0
            };
            let side = if primary_face.count < SINGLE_SIDE_LOOP_CAP && !primary_crowded {
                primary
            } else if secondary_face.count < SINGLE_SIDE_LOOP_CAP {
                secondary
            } else if primary_face.count <= secondary_face.count {
                primary
            } else {
                secondary
            };
            bank.auto_count += 1;
            side
        };
        bank.count += 1;
        let face = &mut bank.faces[side as usize];
        face.count += 1;
        face.width = face.width.max(edge_width);
        let label = canonical_size(graph.direction, spec.label.unwrap_or_default());
        let label_span = match side.axis() {
            Axis::Horizontal => label.width,
            Axis::Vertical => label.height,
        };
        let [start, end] = spec.marker_runways();
        let marker_depth = spec.start_marker.length.max(spec.end_marker.length);
        let depth = (marker_depth + s.port_pitch.max(8.0))
            .max(s.edge)
            .max(start.max(end) + MIN_ARM_SPAN * 0.5);
        face.reach += depth + label_span + s.loop_gap;
        let reach = face.reach;
        match side {
            Side::Right => c.margin_right[from as usize] = reach,
            Side::Left => c.margin_left[from as usize] = reach,
            Side::Top => c.margin_top[from as usize] = reach,
            Side::Bottom => c.margin_bottom[from as usize] = reach,
        }
        if !reach.is_finite() {
            return Err(PRECISION);
        }
        push(
            &mut c.loops,
            Loop {
                edge: edge_id,
                node: from,
                side,
                reach,
            },
        )?;
    }

    work.charge(loop_banks.len())?;
    for &(id, bank) in &loop_banks {
        work.visit(1)?;
        if bank.count < 2 {
            continue;
        }
        let node = &mut components[owner[id] as usize].nodes[local[id] as usize];
        if node.contour != crate::ShapeContourHint::Rectangle
            || node.solver.boundary.is_some()
            || node.port_span.is_some()
            || node.perpendicular_port_span.is_some()
            || node.anchor_y.is_some()
        {
            continue;
        }
        // Raw rectangles without measured faces may grow to provide distinct explicit slots.
        // Renderers supply measured spans, so their painted outlines stay at the input size.
        let mut size = canonical_size(graph.direction, node.size);
        for side in [Side::Top, Side::Right, Side::Bottom, Side::Left] {
            let face = bank.faces[side as usize];
            if face.count == 0 {
                continue;
            }
            let pitch = if face.width > 0.0 {
                face.width.max(s.min_port_pitch)
            } else {
                2.0
            };
            let half_slots = (face.count as f64 - 0.5) * pitch;
            let runway = half_slots + face.width / 2.0;
            // The corner inset is limited to one quarter of the face. Solve for the
            // minimum span under that cap, then reserve the slots used by the loop painter.
            let corner_span = (2.0 * (runway + s.corner_clearance)).min(4.0 * runway);
            let slot_span = if face.count == 1 {
                4.0 * half_slots
            } else {
                2.0 * (half_slots + 5.0)
            };
            let length = match side.axis() {
                Axis::Horizontal => &mut size.height,
                Axis::Vertical => &mut size.width,
            };
            *length = length.max(finite(corner_span.max(slot_span))?);
        }
        node.size = canonical_size(graph.direction, size);
    }

    // Reserve the true concentric envelope (outward and asymmetric perpendicular label reach)
    // for coincident loops, including stacked `safe == 0.0` faces and coincident FixedOffsets.
    let mut coincident_entries = Vec::<(u32, usize, u64, f64, usize)>::new();
    let mut label_dims = Vec::<(f64, f64)>::new();
    for c in components.iter_mut() {
        if c.loops.is_empty() {
            continue;
        }
        coincident_entries.clear();
        for (k, l) in c.loops.iter().enumerate() {
            work.visit(1)?;
            let v = l.node as usize;
            let global_id = c.ids[v] as usize;
            let node = &c.nodes[v];
            let node_size = canonical_size(graph.direction, node.size);
            let face_len = match l.side.axis() {
                Axis::Horizontal => node_size.height,
                Axis::Vertical => node_size.width,
            };
            let bank = loop_banks[bank_indices[global_id]].1.faces[l.side as usize];
            let face_span = FaceLoopSpan::compute(
                node,
                graph.direction,
                l.side,
                face_len,
                bank.width * 0.5,
                s.corner_clearance,
            );
            let spec = &graph.edges[l.edge as usize];
            let canonical = [spec.source_port, spec.target_port]
                .map(|port| to_canonical_port(graph.direction, port));
            let anchor_offset = if let Some(offset) = coincident_fixed_offset(canonical, l.side) {
                Some(offset)
            } else if face_span.needs_shared_stem((bank.count, bank.width), canonical, &s)
                || (face_span.contact_offset(0, bank.count) == 0.0
                    && !matches!(canonical[0], PortSideHint::FixedOffset { .. })
                    && !matches!(canonical[1], PortSideHint::FixedOffset { .. }))
            {
                Some(face_span.anchor_offset)
            } else {
                None
            };
            if let Some(offset) = anchor_offset {
                push(
                    &mut coincident_entries,
                    (l.node, l.side as usize, norm_bits(offset), offset, k),
                )?;
            }
        }
        if coincident_entries.is_empty() {
            continue;
        }
        work.charge_sort(coincident_entries.len())?;
        coincident_entries
            .sort_unstable_by_key(|&(node, side, offset_bits, _, k)| (node, side, offset_bits, k));
        for group in coincident_entries.chunk_by(|a, b| (a.0, a.1, a.2) == (b.0, b.1, b.2)) {
            let count = group.len();
            let v = group[0].0 as usize;
            let side = c.loops[group[0].4].side;
            let anchor_offset = group[0].3;
            let node_size = canonical_size(graph.direction, c.nodes[v].size);
            let face_len = match side.axis() {
                Axis::Horizontal => node_size.height,
                Axis::Vertical => node_size.width,
            };
            let mut max_label_along = 0.0_f64;
            let mut max_radius = 0.0_f64;
            let mut outer_front = 0.0_f64;
            label_dims.clear();
            for (nth, &(_, _, _, _, k)) in group.iter().enumerate() {
                work.visit(1)?;
                let l = &c.loops[k];
                let spec = &graph.edges[l.edge as usize];
                let [start, end] = spec.marker_runways();
                let runway = start.max(end);
                let mut label_along = 0.0;
                if let Some(label) = spec.label {
                    let label = canonical_size(graph.direction, label);
                    let (along, across) = match side.axis() {
                        Axis::Horizontal => (label.width, label.height),
                        Axis::Vertical => (label.height, label.width),
                    };
                    label_along = along;
                    max_label_along = max_label_along.max(along);
                    push(&mut label_dims, (along, across))?;
                }
                let depth = (l.reach - label_along - s.loop_gap).max(0.0);
                let metrics = CoincidentMetrics::new(count, depth, &s);
                let radius = metrics.radius(nth).map_err(|_| PRECISION)?;
                max_radius = max_radius.max(radius);
                let front = metrics
                    .slot_outer_front(nth, count, runway, depth, &s)
                    .map_err(|_| PRECISION)?;
                outer_front = outer_front.max(front);
            }
            let total_reach = outer_front
                + if max_label_along > 0.0 {
                    s.loop_gap + max_label_along
                } else {
                    0.0
                };
            let half_face = face_len * 0.5;
            let (neg_label, pos_label) = coincident_label_extents(label_dims.iter().copied());
            let neg_reach = max_radius.max(neg_label);
            let pos_reach = max_radius.max(pos_label);
            let neg_bulge = (neg_reach - anchor_offset - half_face).max(0.0);
            let pos_bulge = (pos_reach + anchor_offset - half_face).max(0.0);
            let pad = |bulge: f64| {
                if bulge > 0.0 {
                    let raw = bulge + s.edge;
                    if s.edge == 0.0 { raw.next_up() } else { raw }
                } else {
                    0.0
                }
            };
            let neg_pad = pad(neg_bulge);
            let pos_pad = pad(pos_bulge);
            if !total_reach.is_finite() || !neg_pad.is_finite() || !pos_pad.is_finite() {
                return Err(PRECISION);
            }
            match side {
                Side::Right => c.margin_right[v] = c.margin_right[v].max(total_reach),
                Side::Left => c.margin_left[v] = c.margin_left[v].max(total_reach),
                Side::Top => c.margin_top[v] = c.margin_top[v].max(total_reach),
                Side::Bottom => c.margin_bottom[v] = c.margin_bottom[v].max(total_reach),
            }
            if side.axis() == Axis::Horizontal {
                if neg_pad > 0.0 {
                    c.margin_top[v] = c.margin_top[v].max(neg_pad);
                }
                if pos_pad > 0.0 {
                    c.margin_bottom[v] = c.margin_bottom[v].max(pos_pad);
                }
            } else {
                if neg_pad > 0.0 {
                    c.margin_left[v] = c.margin_left[v].max(neg_pad);
                }
                if pos_pad > 0.0 {
                    c.margin_right[v] = c.margin_right[v].max(pos_pad);
                }
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Post-layout self-loop seeding, concentric routing, and label placement
// ---------------------------------------------------------------------------

pub(super) fn seed_loops(
    drawing: &mut Drawing,
    c: &Component,
    graph: &Graph,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    if c.loops.is_empty() {
        return Ok(false);
    }
    work.charge(
        c.nodes
            .len()
            .checked_add(c.loops.len())
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    drawing
        .edges
        .try_reserve(c.loops.len())
        .map_err(|_| LayoutError::AllocationLimit)?;
    let mut totals = filled(c.nodes.len(), [(0usize, 0.0_f64); 4])?;
    for l in &c.loops {
        work.visit(1)?;
        let (count, width) = &mut totals[l.node as usize][l.side as usize];
        let edge = &graph.edges[l.edge as usize];
        *count += 1;
        let [start, end] = edge.port_widths();
        *width = width.max(start).max(end);
    }
    let mut counts = filled(c.nodes.len(), [0usize; 4])?;
    let mut has_end_labels = false;
    for l in &c.loops {
        work.visit(1)?;
        let (n, s) = (l.node as usize, l.side as usize);
        let spec = &graph.edges[l.edge as usize];
        let (total, width) = totals[n][s];
        let edge = loop_geometry(
            drawing.nodes[n],
            &c.nodes[n],
            l,
            (counts[n][s], total, width * 0.5),
            spec,
            graph.direction,
            options,
        )?;
        counts[n][s] += 1;
        drawing.edges.push((l.edge, edge));
        has_end_labels |= spec.start_label.is_some() || spec.end_label.is_some();
    }
    Ok(has_end_labels)
}

pub(super) fn loop_geometry(
    rect: Rect,
    node: &NodeSpec,
    l: &Loop,
    (nth, side_total, marker_half_width): (usize, usize, f64),
    spec: &EdgeSpec,
    dir: Direction,
    options: &Options,
) -> LayoutResult<EdgeGeometry> {
    let side = l.side;
    let (face_len, tangent) = match side.axis() {
        Axis::Horizontal => {
            let _ = finite(rect.y + rect.height)?;
            (rect.height, Axis::Vertical)
        }
        Axis::Vertical => {
            let _ = finite(rect.x + rect.width)?;
            (rect.width, Axis::Horizontal)
        }
    };
    let center = resolve(
        on_face(rect, side, 0.0)?,
        PortSideHint::Auto,
        node,
        rect,
        dir,
    )?
    .at;
    let face_span = FaceLoopSpan::compute(
        node,
        dir,
        side,
        face_len,
        marker_half_width,
        options.spacing.corner_clearance,
    );
    let hints = [spec.source_port, spec.target_port].map(|hint| to_canonical_port(dir, hint));
    let offset = if face_span.needs_shared_stem(
        (side_total, 2.0 * marker_half_width),
        hints,
        &options.spacing,
    ) {
        0.0
    } else {
        face_span.contact_offset(nth, side_total)
    };
    let shift = |d| -> LayoutResult<Point> {
        Ok(if tangent == Axis::Vertical {
            Point {
                y: finite(center.y + d)?,
                ..center
            }
        } else {
            Point {
                x: finite(center.x + d)?,
                ..center
            }
        })
    };
    let [a, b] = [shift(-offset)?, shift(offset)?];
    let label = spec.label.map(|s| canonical_size(dir, s));
    let label_span = label.map_or(0.0, |s| {
        if side.axis() == Axis::Horizontal {
            s.width
        } else {
            s.height
        }
    });
    let depth = (l.reach - label_span - options.spacing.loop_gap).max(0.0);
    let label_center = label
        .map(|_| advance(center, side, l.reach - label_span / 2.0))
        .transpose()?;
    let axis = side.axis();
    let mut points = reserved(4)?;
    points.extend([
        route_point(a, axis),
        route_point(advance(a, side, depth)?, axis),
        route_point(advance(b, side, depth)?, tangent),
        route_point(b, axis),
    ]);
    Ok(EdgeGeometry {
        points,
        ports: (side, side),
        label_center,
        start_label_center: None,
        end_label_center: None,
        shared_bus: false,
        corridor_clearance: 0.0,
        reversed_for_ranking: false,
    })
}

pub(super) fn loop_depth(edge: &EdgeGeometry) -> f64 {
    let (a, b) = (edge.points[0], edge.points[1]);
    if edge.ports.0.axis() == Axis::Horizontal {
        (b.x - a.x).abs()
    } else {
        (b.y - a.y).abs()
    }
}

pub(super) struct CoincidentGroups {
    slots: Vec<(usize, usize)>,
    groups: Vec<Option<usize>>,
    fronts: Vec<f64>,
}

impl CoincidentGroups {
    pub(super) fn detect(
        c: &Component,
        ports: &[([Port; 2], bool)],
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let mut slots = filled(c.loops.len(), (0usize, 1usize))?;
        let mut groups = filled(c.loops.len(), None::<usize>)?;
        let mut fronts = Vec::<f64>::new();
        if c.loops.len() >= 2 {
            let mut coincident = Vec::<(usize, u32, usize, u64, u64)>::new();
            for (k, &(pair, _)) in ports[c.links.len()..].iter().enumerate() {
                work.visit(1)?;
                if pair[0] == pair[1] {
                    let p = pair[0];
                    push(
                        &mut coincident,
                        (
                            k,
                            c.loops[k].node,
                            p.side as usize,
                            norm_bits(p.at.x),
                            norm_bits(p.at.y),
                        ),
                    )?;
                }
            }
            if coincident.len() >= 2 {
                work.charge_sort(coincident.len())?;
                coincident.sort_unstable_by_key(|&(k, node, side, x, y)| (node, side, x, y, k));
                for group in
                    coincident.chunk_by(|a, b| (a.1, a.2, a.3, a.4) == (b.1, b.2, b.3, b.4))
                {
                    let group_id = if group.len() > 1 {
                        let id = fronts.len();
                        push(&mut fronts, f64::NEG_INFINITY)?;
                        Some(id)
                    } else {
                        None
                    };
                    for (nth, &(k, ..)) in group.iter().enumerate() {
                        slots[k] = (nth, group.len());
                        groups[k] = group_id;
                    }
                }
            }
        }
        Ok(Self {
            slots,
            groups,
            fronts,
        })
    }

    pub(super) fn slot(&self, loop_idx: usize) -> (usize, usize) {
        self.slots[loop_idx]
    }

    pub(super) fn group(&self, loop_idx: usize) -> Option<usize> {
        self.groups[loop_idx]
    }

    pub(super) fn record_front(
        &mut self,
        gid: usize,
        port: Port,
        edge: &EdgeGeometry,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let side = port.side;
        let front = &mut self.fronts[gid];
        *front = front.max(projection(port.at, side));
        for &knot in &edge.points {
            work.visit(1)?;
            *front = front.max(projection(point(knot), side));
        }
        Ok(())
    }

    pub(super) fn front(&self, gid: usize) -> f64 {
        self.fronts[gid]
    }
}

fn ring(
    fork: Point,
    outer: Point,
    across: Side,
    radius: f64,
    stem_half: f64,
) -> LayoutResult<[Point; 6]> {
    Ok([
        advance(fork, across, -stem_half)?,
        advance(fork, across, -radius)?,
        advance(outer, across, -radius)?,
        advance(outer, across, radius)?,
        advance(fork, across, radius)?,
        advance(fork, across, stem_half)?,
    ])
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_slotted_loop(
    edge: &mut EdgeGeometry,
    ports: [Port; 2],
    spec: &EdgeSpec,
    depth: f64,
    slot: (usize, usize),
    spacing: &Spacing,
    routing: RoutingStyle,
    walls: &RouteWalls,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let [a, b] = ports;
    let [start_runway, end_runway] = PortRunway::for_edge(spec);
    if a == b {
        let path = coincident_loop_path(
            a,
            start_runway.shared(end_runway),
            depth,
            slot,
            spacing,
            routing,
            walls,
            max_ortho_grid_nodes,
            work,
        )?;
        return write_route(edge, ports, &path, work);
    }
    let gap = spacing.edge;
    let lead_gap = |runway: PortRunway| (depth - runway.preferred).clamp(0.0, gap);
    let start = start_runway.stub(a, lead_gap(start_runway), walls, work)?;
    let end = end_runway.stub(b, lead_gap(end_runway), walls, work)?;
    let depth = depth
        .max(projection(start, a.side) - projection(a.at, a.side))
        .max(projection(end, b.side) - projection(b.at, b.side));
    let mut via = [advance(a.at, a.side, depth)?, advance(b.at, b.side, depth)?];
    for p in &mut via {
        let (mut blocked, mut far) = (false, projection(*p, a.side));
        for &wall in &walls.0 {
            work.visit(1)?;
            blocked |= wall.x[0] < p.x && p.x < wall.x[1] && wall.y[0] < p.y && p.y < wall.y[1];
            far = far.max(along_side(wall, a.side).1);
        }
        if blocked {
            *p = on_normal_line(*p, a.side, finite(far + gap)?);
        }
    }
    let path = corridor_path(start, end, &via, walls, gap, max_ortho_grid_nodes, work)?;
    write_route(edge, ports, &path, work)
}

#[allow(clippy::too_many_arguments)]
fn coincident_loop_path(
    port: Port,
    runway: PortRunway,
    depth: f64,
    (nth, side_total): (usize, usize),
    spacing: &Spacing,
    routing: RoutingStyle,
    walls: &RouteWalls,
    max_ortho_grid_nodes: usize,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Point>> {
    let side = port.side;
    let across = match side.axis() {
        Axis::Horizontal => Side::Bottom,
        Axis::Vertical => Side::Right,
    };
    let metrics = CoincidentMetrics::new(side_total, depth, spacing);
    let radius = metrics.radius(nth)?;
    let gap = metrics.lead_gap(runway.preferred, radius, spacing);
    let lead = runway.stub(port, gap, walls, work)?;
    let (fork, outer) = if metrics.stacked {
        let fork_inset = metrics.fork_inset(nth, side_total)?;
        let fork = if fork_inset > 0.0 {
            advance(lead, side, fork_inset)?
        } else {
            lead
        };
        let min_outer = advance(lead, side, metrics.min_outer_from_lead(nth, side_total)?)?;
        let nominal = advance(port.at, side, depth)?;
        let outer = if projection(nominal, side) > projection(min_outer, side) {
            nominal
        } else {
            min_outer
        };
        (fork, outer)
    } else {
        let nominal = advance(port.at, side, depth)?;
        let outer = if projection(nominal, side) > projection(lead, side) {
            nominal
        } else {
            advance(lead, side, radius)?
        };
        (lead, outer)
    };
    let stem_half = if routing == RoutingStyle::Curved {
        1.5_f64.max(spacing.edge * 0.15).min(radius * 0.4)
    } else {
        0.0
    };
    let local = ring(fork, outer, across, radius, stem_half)?;
    let stems_clear = if stem_half > 0.0 {
        walls.clear_leg(port.at, local[0], work)? && walls.clear_leg(local[5], port.at, work)?
    } else {
        fork == lead || walls.clear_leg(lead, fork, work)?
    };
    if stems_clear && walls.clear_path(&local, work)? {
        work.charge(local.len())?;
        let mut path = reserved(local.len())?;
        path.extend(local);
        return Ok(path);
    }
    if stem_half > 0.0 {
        let axis_local = ring(fork, outer, across, radius, 0.0)?;
        if (fork == lead || walls.clear_leg(lead, fork, work)?)
            && walls.clear_path(&axis_local, work)?
        {
            work.charge(axis_local.len())?;
            let mut path = reserved(axis_local.len())?;
            path.extend(axis_local);
            return Ok(path);
        }
    }
    let count = walls
        .0
        .len()
        .checked_add(1)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(count)?;
    let mut blockers = reserved(count)?;
    let mut far = projection(lead, side);
    for &wall in &walls.0 {
        work.visit(1)?;
        far = far.max(along_side(wall, side).1);
        blockers.push(wall);
    }
    let mut shaft = Bounds::between(port.at, lead);
    if side.axis() == Axis::Horizontal {
        shaft.y = [finite(port.at.y.next_down())?, finite(port.at.y.next_up())?];
    } else {
        shaft.x = [finite(port.at.x.next_down())?, finite(port.at.x.next_up())?];
    }
    match side {
        Side::Right => shaft.x[0] = finite(shaft.x[0].next_down())?,
        Side::Left => shaft.x[1] = finite(shaft.x[1].next_up())?,
        Side::Top => shaft.y[1] = finite(shaft.y[1].next_up())?,
        Side::Bottom => shaft.y[0] = finite(shaft.y[0].next_down())?,
    }
    blockers.push(shaft);
    let fork_extra = metrics.fork_inset(nth, side_total)?;
    let exit = finite((far + spacing.edge + fork_extra).max(far.next_up()))?;
    let mut path = corridor_path(
        lead,
        on_normal_line(lead, side, exit),
        &[],
        &RouteWalls(blockers),
        spacing.edge,
        max_ortho_grid_nodes,
        work,
    )?;
    let mut used = 0;
    for p in &mut path {
        work.visit(1)?;
        used += 1;
        if projection(*p, side) >= exit {
            *p = on_normal_line(*p, side, exit);
            break;
        }
    }
    path.truncate(used);
    let fork = path.last().copied().ok_or(NO_CORRIDOR)?;
    let outer_dist = if metrics.stacked {
        finite(metrics.base_radius + (2 * nth) as f64 * metrics.step)?
    } else {
        radius
    };
    let closed = ring(fork, advance(fork, side, outer_dist)?, across, radius, 0.0)?;
    let extra = used
        .checked_add(closed.len() - 2)
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(extra)?;
    path.try_reserve_exact(extra)
        .map_err(|_| LayoutError::AllocationLimit)?;
    path.extend_from_slice(&closed[1..]);
    for i in (0..used - 1).rev() {
        path.push(path[i]);
    }
    Ok(path)
}

pub(super) fn loop_label(
    id: u32,
    at: Point,
    size: Size,
    side: Side,
    walls: &Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    if walls.fits(centered_bounds(at, size)?, Some(id), work)? {
        return Ok(at);
    }
    walls.shortest_slide(at, size, label_slide_sides(side), id, work)
}

pub(super) fn place_non_coincident_loop_labels(
    drawing: &mut Drawing,
    c: &Component,
    ports: &[([Port; 2], bool)],
    graph: &Graph,
    options: &Options,
    walls: &mut Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    for ((id, edge), &(pair, changed)) in drawing.edges[c.links.len()..]
        .iter_mut()
        .zip(&ports[c.links.len()..])
    {
        work.visit(1)?;
        let spec = &graph.edges[*id as usize];
        if pair[0] != pair[1]
            && let (Some(at), Some(size)) = (edge.label_center, spec.label)
        {
            let size = canonical_size(graph.direction, size);
            let mut side = edge.ports.0;
            let at = if changed && pair[0].side == pair[1].side {
                side = pair[0].side;
                let center = Point {
                    x: pair[0].at.x.midpoint(pair[1].at.x),
                    y: pair[0].at.y.midpoint(pair[1].at.y),
                };
                let half = if side.axis() == Axis::Horizontal {
                    size.width / 2.0
                } else {
                    size.height / 2.0
                };
                advance(
                    center,
                    side,
                    finite(loop_depth(edge) + options.spacing.loop_gap + half)?,
                )?
            } else {
                at
            };
            let p = loop_label(*id, at, size, side, walls, work)?;
            edge.label_center = Some(p);
            walls.add(Owner::Middle(*id), centered_bounds(p, size)?, work)?;
        }
    }
    Ok(())
}

pub(super) fn place_coincident_loop_label(
    id: u32,
    edge: &EdgeGeometry,
    ports: [Port; 2],
    size: Size,
    gap: f64,
    walls: &Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    let side = ports[0].side;
    let at = Point {
        x: ports[0].at.x.midpoint(ports[1].at.x),
        y: ports[0].at.y.midpoint(ports[1].at.y),
    };
    let mut front = projection(at, side);
    for &knot in &edge.points {
        work.visit(1)?;
        front = front.max(projection(point(knot), side));
    }
    place_coincident_loop_label_at_front(id, front, ports, size, gap, walls, work)
}

pub(super) fn place_coincident_loop_label_at_front(
    id: u32,
    front: f64,
    [a, b]: [Port; 2],
    size: Size,
    gap: f64,
    walls: &Obstacles,
    work: &mut Work<'_>,
) -> LayoutResult<Point> {
    let side = a.side;
    let at = Point {
        x: a.at.x.midpoint(b.at.x),
        y: a.at.y.midpoint(b.at.y),
    };
    let half = if side.axis() == Axis::Horizontal {
        size.width / 2.0
    } else {
        size.height / 2.0
    };
    loop_label(
        id,
        on_normal_line(at, side, finite(front + gap + half)?),
        size,
        side,
        walls,
        work,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MarkerMetrics, NodeId, NoopWorkControl, ShapeContourHint};

    fn size(width: f64, height: f64) -> Size {
        Size { width, height }
    }

    fn edge(a: u32, b: u32) -> EdgeSpec {
        EdgeSpec::new(NodeId(a).into(), NodeId(b).into())
    }

    fn label_rect(at: Point, s: Size) -> Rect {
        Rect {
            x: at.x - s.width * 0.5,
            y: at.y - s.height * 0.5,
            width: s.width,
            height: s.height,
        }
    }

    fn disjoint(a: Rect, b: Rect) -> bool {
        a.x + a.width <= b.x
            || b.x + b.width <= a.x
            || a.y + a.height <= b.y
            || b.y + b.height <= a.y
    }

    #[test]
    fn busy_flow_faces_keep_auto_loops_on_measured_side_spans() {
        let mut node = NodeSpec::new(size(150.0, 24.0), 1);
        node.port_span = Some(126.0);
        node.perpendicular_port_span = Some(18.0);
        let mut graph = Graph {
            nodes: vec![
                NodeSpec::new(size(40.0, 30.0), 0),
                node,
                NodeSpec::new(size(40.0, 30.0), 2),
            ],
            edges: vec![edge(0, 1), edge(1, 2)],
            ..Graph::default()
        };
        for _ in 0..3 {
            let mut relation = edge(1, 1);
            relation.end_marker = MarkerMetrics {
                length: 18.0,
                width: 18.0,
            };
            graph.edges.push(relation);
        }
        let options = Options::default();
        let components = crate::flat::validate::components(
            &graph,
            &options,
            &mut Work::new(&mut NoopWorkControl),
        )
        .unwrap();
        let measured = components[0].nodes[1];
        assert_eq!(measured.size, node.size);
        assert_eq!(measured.port_span, node.port_span);
        assert_eq!(
            measured.perpendicular_port_span,
            node.perpendicular_port_span
        );
        let output = crate::layout(&graph, &options).unwrap();
        let body = output.nodes[1];
        assert_eq!(body.height, node.size.height);
        for route in &output.edges[2..] {
            assert_eq!(route.ports.0, route.ports.1);
            assert_eq!(route.ports.0.axis(), Axis::Horizontal);
        }
        let [inner, _, outer] = &output.edges[2..] else {
            unreachable!()
        };
        let reach = |route: &EdgeGeometry| {
            route
                .points
                .iter()
                .map(|p| p.x)
                .fold(f64::NEG_INFINITY, f64::max)
        };
        assert_eq!(inner.points[0], outer.points[0]);
        assert!(reach(outer) > reach(inner));
    }

    #[test]
    fn isolated_auto_and_explicit_top_bottom_loops_reserve_rank_margins() {
        let options = Options::default();
        let node = NodeSpec::new(size(160.0, 24.0), 0);
        let mut graph = Graph {
            nodes: vec![node],
            ..Graph::default()
        };
        for _ in 0..4 {
            let mut relation = edge(0, 0);
            relation.end_marker = MarkerMetrics {
                length: 10.0,
                width: 18.0,
            };
            graph.edges.push(relation);
        }
        let check = |graph: &Graph| {
            let components = crate::flat::validate::components(
                graph,
                &options,
                &mut Work::new(&mut NoopWorkControl),
            )
            .unwrap();
            let component = &components[0];
            assert!(component.margin_top[0] > 0.0 && component.margin_bottom[0] > 0.0);
            assert!(
                component
                    .loops
                    .iter()
                    .all(|l| l.side.axis() == Axis::Vertical)
            );
        };
        check(&graph);

        graph.edges.truncate(3);
        // Up to 3 auto loops nest concentrically on the primary flank before spilling.
        let nested = crate::flat::validate::components(
            &graph,
            &options,
            &mut Work::new(&mut NoopWorkControl),
        )
        .unwrap();
        assert_eq!(nested[0].margin_top[0], 0.0);
        assert!(nested[0].margin_bottom[0] > 0.0);

        for (relation, side) in graph
            .edges
            .iter_mut()
            .zip([Side::Bottom, Side::Top, Side::Bottom])
        {
            relation.source_port = PortSideHint::Side(side);
            relation.target_port = PortSideHint::Side(side);
        }
        graph.nodes.push(NodeSpec::new(size(40.0, 30.0), 1));
        graph.edges.push(edge(0, 1));
        check(&graph);
    }

    #[test]
    fn two_coincident_tall_label_loops_reserve_asymmetric_slide_margin_against_adjacent_siblings() {
        let options = Options::default();

        // Case 1: Same-rank sibling to the left of a node carrying 2 coincident wide-label loops
        // on `Side::Bottom`. Label 0 sits centered (`[-40, +40]`); label 1 slides asymmetrically
        // left (`[-140, -40]`), reaching `h0/2 + h1 = 140` rather than symmetric `(h0 + h1 + gap)/2 = 94`.
        {
            let mut graph = Graph {
                direction: Direction::Down,
                nodes: vec![
                    NodeSpec::new(size(48.0, 24.0), 0),
                    NodeSpec::new(size(48.0, 24.0), 1),
                    NodeSpec::new(size(48.0, 24.0), 2),
                ],
                edges: vec![edge(0, 1), edge(0, 2)],
                ..Graph::default()
            };
            for label_w in [80.0, 100.0] {
                let mut l = edge(2, 2);
                l.source_port = PortSideHint::FixedOffset {
                    side: Side::Bottom,
                    offset: 0.0,
                };
                l.target_port = l.source_port;
                l.label = Some(size(label_w, 16.0));
                graph.edges.push(l);
            }
            let comps = super::super::validate::components(
                &graph,
                &options,
                &mut Work::new(&mut NoopWorkControl),
            )
            .unwrap();
            let node2_local = comps[0].ids.iter().position(|&id| id == 2).unwrap();
            let expected_neg_margin = (80.0 * 0.5 + 100.0 - 24.0) + options.spacing.edge;
            assert!(
                comps[0].margin_left[node2_local] >= expected_neg_margin - 1e-9,
                "asymmetric left slide margin under-reserved: {} < {expected_neg_margin}",
                comps[0].margin_left[node2_local]
            );

            let out = crate::layout(&graph, &options).unwrap();
            let sibling = out.nodes[1];
            let owner = out.nodes[2];
            assert!(
                sibling.x + sibling.width <= owner.x,
                "expected sibling left of loop owner: sibling={sibling:?}, owner={owner:?}"
            );
            let l0 = label_rect(out.edges[2].label_center.unwrap(), size(80.0, 16.0));
            let l1 = label_rect(out.edges[3].label_center.unwrap(), size(100.0, 16.0));
            assert!(disjoint(l0, l1), "loop labels overlapped: {l0:?} vs {l1:?}");
            for &node in &out.nodes {
                assert!(disjoint(l0, node), "label 0 collided with node {node:?}");
                assert!(disjoint(l1, node), "label 1 collided with node {node:?}");
            }
            // Label 1 must stay local on the reserved left band without being pushed past `sibling`.
            assert!(
                l1.x >= sibling.x + sibling.width - 1e-6,
                "label 1 was displaced past adjacent sibling: l1={l1:?}, sibling={sibling:?}"
            );
            for i in [2usize, 3usize] {
                for seg in out.edges[i].points.windows(2) {
                    let seg_b = Bounds::between(point(seg[0]), point(seg[1]));
                    for &node in &out.nodes {
                        assert!(
                            !Bounds::of(node).overlaps_strictly(seg_b),
                            "loop {i} segment {seg:?} collided with node {node:?}"
                        );
                    }
                }
            }
        }

        // Case 2: Wide upper-rank node overhanging 2 coincident tall-label loops on `Side::Right`
        // (`safe == 0.0` diamond). Label 1 slides asymmetrically upward (`h0/2 + h1 = 120`).
        {
            let mut diamond = NodeSpec::new(size(48.0, 24.0), 1);
            diamond.contour = ShapeContourHint::Diamond;
            diamond.port_span = Some(0.0);
            diamond.perpendicular_port_span = Some(0.0);
            let mut graph = Graph {
                direction: Direction::Down,
                nodes: vec![NodeSpec::new(size(280.0, 24.0), 0), diamond],
                edges: vec![edge(0, 1)],
                ..Graph::default()
            };
            for label_h in [60.0, 90.0] {
                let mut l = edge(1, 1);
                l.source_port = PortSideHint::Side(Side::Right);
                l.target_port = PortSideHint::Side(Side::Right);
                l.label = Some(size(24.0, label_h));
                graph.edges.push(l);
            }
            let comps = super::super::validate::components(
                &graph,
                &options,
                &mut Work::new(&mut NoopWorkControl),
            )
            .unwrap();
            let node1_local = comps[0].ids.iter().position(|&id| id == 1).unwrap();
            let expected_top_margin = (60.0 * 0.5 + 90.0 - 12.0) + options.spacing.edge;
            assert!(
                comps[0].margin_top[node1_local] >= expected_top_margin - 1e-9,
                "asymmetric top slide margin under-reserved: {} < {expected_top_margin}",
                comps[0].margin_top[node1_local]
            );

            let out = crate::layout(&graph, &options).unwrap();
            let upper = out.nodes[0];
            let l0 = label_rect(out.edges[1].label_center.unwrap(), size(24.0, 60.0));
            let l1 = label_rect(out.edges[2].label_center.unwrap(), size(24.0, 90.0));
            assert!(disjoint(l0, l1), "loop labels overlapped: {l0:?} vs {l1:?}");
            for &node in &out.nodes {
                assert!(disjoint(l0, node), "label 0 collided with node {node:?}");
                assert!(disjoint(l1, node), "label 1 collided with node {node:?}");
            }
            assert!(
                l1.y >= upper.y + upper.height - 1e-6,
                "label 1 pushed above upper-rank node: l1={l1:?}, upper={upper:?}"
            );
        }
    }

    #[test]
    fn coincident_loops_with_mixed_zero_and_nonzero_markers_reserve_drawn_outer_reach() {
        let mut options = Options::default();
        options.spacing.edge = 0.0;
        options.spacing.loop_gap = 0.0;

        let mut graph = Graph {
            direction: Direction::Down,
            nodes: vec![
                NodeSpec::new(size(48.0, 24.0), 0),
                NodeSpec::new(size(48.0, 24.0), 1),
                NodeSpec::new(size(48.0, 24.0), 2),
            ],
            edges: vec![edge(0, 1), edge(0, 2)],
            ..Graph::default()
        };
        for marker_len in [1.0, 0.0] {
            let mut l = edge(1, 1);
            l.source_port = PortSideHint::FixedOffset {
                side: Side::Right,
                offset: 0.0,
            };
            l.target_port = l.source_port;
            l.end_marker = MarkerMetrics {
                length: marker_len,
                width: 0.0,
            };
            graph.edges.push(l);
        }

        let comps = super::super::validate::components(
            &graph,
            &options,
            &mut Work::new(&mut NoopWorkControl),
        )
        .unwrap();
        let node1_local = comps[0].ids.iter().position(|&id| id == 1).unwrap();
        let reserved_right = comps[0].margin_right[node1_local];

        let out = crate::layout(&graph, &options).unwrap();
        let owner = out.nodes[1];
        let right_face = owner.x + owner.width;
        let drawn_reach = [2usize, 3usize]
            .into_iter()
            .flat_map(|i| out.edges[i].points.iter().map(|p| p.x - right_face))
            .fold(0.0_f64, f64::max);
        assert!(
            reserved_right >= drawn_reach - 1e-6,
            "coincident self-loop right margin under-reserved: reserved={reserved_right} < drawn={drawn_reach}"
        );
        for i in [2usize, 3usize] {
            for seg in out.edges[i].points.windows(2) {
                let seg_b = Bounds::between(point(seg[0]), point(seg[1]));
                for (nid, &node) in out.nodes.iter().enumerate() {
                    if nid == 1 {
                        continue;
                    }
                    assert!(
                        !Bounds::of(node).overlaps_strictly(seg_b),
                        "loop {i} segment {seg:?} collided with sibling node {nid} ({node:?})"
                    );
                }
            }
        }
    }
}
