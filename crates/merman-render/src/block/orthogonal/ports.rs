//! Reserve, order, and distribute termini on the faces of placed grid blocks.

use super::{
    BlockShapeGeometry, HashMap, LayoutLabel, ObstacleOwner, OperationLayoutWorkControl, Point,
    Rect, Request, Result, RouteClearance, Side, SolvedRequest, Spacing, Terminal, WallSearch,
    across_coordinate, contact_work, face_span, intersects, knot_point, label_box, minimum_pitch,
    normal, parallel_spacing, rect_bounds, runway, separation, shape_box,
};
use merman_layout_shoal::geom::BoundsIndex;

#[derive(Default)]
pub(super) struct Reservations {
    // Terminal leads and label bridges sit outside the spans sent to the router.
    boxes: BoundsIndex,
    ports: HashMap<(u32, u8), BoundsIndex>,
}

impl Reservations {
    pub(super) fn reserve_route(
        &mut self,
        route: &SolvedRequest,
        caption: Option<&LayoutLabel>,
        clearance: RouteClearance,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<()> {
        self.reserve(&route.request, clearance.margin, work)?;
        let stroke = route.request.placement.stroke_width / 2.0 + clearance.rough;
        for rect in route
            .shafts()
            .map(|shaft| shaft.rect.inflate(stroke, stroke))
            .chain(caption.map(label_box))
        {
            self.boxes
                .insert(rect_bounds(rect), work)
                .map_err(|error| work.map_shoal_error(error))?;
        }
        Ok(())
    }

    pub(super) fn clear(
        &self,
        end: &Terminal,
        node: u32,
        margin: f64,
        stroke_width: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        if let Some(ports) = self.ports.get(&(node, end.side as u8))
            && ports
                .any_overlap(end.port_band(margin, stroke_width), work)
                .map_err(|error| work.map_shoal_error(error))?
        {
            return Ok(false);
        }
        if !self.clear_box(end.lead_bounds().inflate(margin, margin), work)? {
            return Ok(false);
        }
        match end.marker_bounds() {
            Some(marker) => self.clear_box(marker.inflate(margin, margin), work),
            None => Ok(true),
        }
    }

    pub(super) fn clear_box(
        &self,
        rect: Rect,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        self.boxes
            .any_overlap(rect_bounds(rect), work)
            .map(|overlap| !overlap)
            .map_err(|error| work.map_shoal_error(error))
    }

    pub(super) fn reserve(
        &mut self,
        request: &Request,
        margin: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<()> {
        for (end, node) in request.ends.iter().zip(request.placement.bodies) {
            self.ports.try_reserve(1).map_err(|_| {
                work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit)
            })?;
            self.ports
                .entry((node, end.side as u8))
                .or_default()
                .insert(end.port_band(margin, request.placement.stroke_width), work)
                .map_err(|error| work.map_shoal_error(error))?;
        }
        let marker_rects = request.ends.iter().filter_map(Terminal::marker_bounds);
        let leads = request
            .ends
            .iter()
            .map(|end| end.lead_bounds().inflate(margin, margin));
        for rect in marker_rects.chain(leads).chain(
            request
                .label
                .map(|pass| pass.bridge().inflate(margin, margin)),
        ) {
            self.boxes
                .insert(rect_bounds(rect), work)
                .map_err(|error| work.map_shoal_error(error))?;
        }
        Ok(())
    }
}

struct FaceEndpoint {
    request: usize,
    slot: usize,
    node: u32,
    peer_node: u32,
    side: Side,
    peer_across: f64,
    peer_heading: merman_layout_shoal::Point,
    peer_distance: f64,
    nesting_rank: usize,
}

pub(super) fn spread_face_terminals(
    requests: &mut [Request],
    shapes: &[BlockShapeGeometry],
    bounds_by_node: &[Rect],
    walls: WallSearch<'_>,
    clearance: RouteClearance,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    let margin = clearance.margin;
    let count = work.checked_mul(requests.len(), 2)?;
    let levels = count.checked_ilog2().map_or(0, |n| n as usize + 1);
    work.charge_adapter(work.checked_mul(count, levels)?)?;
    let mut endpoints = work.try_vec_with_capacity(count)?;
    for (request, edge) in requests.iter().enumerate() {
        // An inset port must retain the lead that was checked inside its enclosure.
        if edge.placement.enclosure().is_some() {
            continue;
        }
        for (slot, end) in edge.ends.iter().enumerate() {
            let peer_node = edge.placement.bodies[1 - slot];
            let peer = &shapes[peer_node as usize].allocated;
            let peer = edge
                .label
                .map_or(Point::new(peer.x, peer.y), |pass| pass.bridge().center());
            let contact = knot_point(end.contact);
            let peer_across = across_coordinate(peer, end.side);
            let peer_distance = (peer - contact).dot(normal(end.side));
            let peer_offset = peer_across - across_coordinate(contact, end.side);
            let nesting_rank = if end.side == edge.ends[1 - slot].side && peer_offset > 0.0 {
                usize::MAX - request
            } else {
                request
            };
            endpoints.push(FaceEndpoint {
                request,
                slot,
                node: edge.placement.bodies[slot],
                peer_node,
                side: end.side,
                peer_across,
                peer_heading: merman_layout_shoal::Point {
                    x: peer_distance.max(0.0),
                    y: peer_offset,
                },
                peer_distance,
                nesting_rank,
            });
        }
    }
    endpoints.sort_unstable_by(|a, b| {
        (a.node, a.side as u8)
            .cmp(&(b.node, b.side as u8))
            .then_with(|| merman_layout_shoal::geom::compare_rays(a.peer_heading, b.peer_heading))
            .then_with(|| a.peer_across.total_cmp(&b.peer_across))
            // Equal projections order from nearer to farther along the outward normal.
            .then_with(|| a.peer_distance.total_cmp(&b.peer_distance))
            .then_with(|| {
                (a.peer_node, a.nesting_rank, a.request, a.slot).cmp(&(
                    b.peer_node,
                    b.nesting_rank,
                    b.request,
                    b.slot,
                ))
            })
    });
    let spacing = Spacing::default();
    for face in endpoints.chunk_by(|a, b| a.node == b.node && a.side == b.side) {
        let [first, _, ..] = face else { continue };
        let shape = &shapes[first.node as usize];
        let bounds = bounds_by_node[first.node as usize];
        let [lo, hi] = face_span(shape_box(shape), first.side);
        let widest = face
            .iter()
            .filter_map(|end| requests[end.request].ends[end.slot].marker)
            .map(|marker| marker.routing.width)
            .fold(0.0, f64::max);
        let thickest = face
            .iter()
            .map(|end| requests[end.request].placement.stroke_width.max(0.0))
            .fold(0.0, f64::max);
        let depth = face
            .iter()
            .map(|end| runway(requests[end.request].ends[end.slot].marker))
            .fold(0.0, f64::max);
        let required_pitch = (widest + margin)
            .max(minimum_pitch(margin))
            .max(separation::pair_min_clearance(thickest, thickest, margin));
        let end_inset = (widest / 2.0 + margin).max(required_pitch / 2.0);
        let room_per_side = (hi - lo - (face.len() - 1) as f64 * required_pitch) / 2.0;
        let inset = spacing.corner_clearance.min(room_per_side).max(end_inset);
        let (mut lo, mut hi) = (lo + inset, hi - inset);
        let span = hi - lo;
        if span < 0.0 || !span.is_finite() {
            continue;
        }
        let slots = 1 + ((span / required_pitch) as usize).min(face.len() - 1);
        let pitch = if slots == face.len() {
            spacing
                .port_pitch
                .max(required_pitch)
                .min(span / (slots - 1) as f64)
        } else {
            // Fill available slots at the minimum pitch. The remaining endpoints
            // keep their draft position and can retry once against the reserved ports.
            let center = lo + span / 2.0;
            let half = (slots - 1) as f64 * required_pitch / 2.0;
            lo = center - half;
            hi = center + half;
            required_pitch
        };
        let mut next = lo;
        for (rank, end) in face.iter().take(slots).enumerate() {
            let last = hi - pitch * (slots - 1 - rank) as f64;
            let across = end.peer_across.clamp(next.min(last), last);
            next = across + pitch;
            work.charge_adapter(contact_work(shape))?;
            let request = &requests[end.request];
            let marker = request.ends[end.slot].marker;
            if let Some(mut terminal) =
                Terminal::new(shape, bounds, end.side, marker, margin, Some(across), false)
            {
                terminal.align_runway(bounds, margin, depth);
                let placement = request.placement;
                if !terminal.fit_runway(
                    bounds,
                    walls.with_exterior(placement, bounds_by_node),
                    [end.node, placement.bodies[1 - end.slot]],
                    clearance.for_stroke(placement.stroke_width),
                    parallel_spacing(margin),
                    work,
                )? {
                    continue;
                }
                requests[end.request].ends[end.slot] = terminal;
            }
        }
    }
    Ok(())
}

pub(super) fn retry_contacts(
    bounds: [f64; 2],
    inset: f64,
    pitch: f64,
) -> impl Iterator<Item = f64> {
    let [lo, hi] = bounds;
    let center = lo + (hi - lo) / 2.0;
    let (lo, hi) = (lo + inset, hi - inset);
    [
        center,
        center - pitch,
        center + pitch,
        center - 2.0 * pitch,
        center + 2.0 * pitch,
        lo,
        hi,
    ]
    .into_iter()
    .filter(move |coord| (lo..=hi).contains(coord))
}

pub(super) fn face_contacts(
    center: f64,
    projection: Option<f64>,
    retry: impl Iterator<Item = f64>,
    shoulders: Option<[f64; 2]>,
    beside_text: Option<[f64; 2]>,
) -> impl Iterator<Item = f64> {
    // The center and peer projection, seven pitch samples, and two auxiliary pairs
    // can coincide. Keep only the occupied prefix so zero remains a valid contact.
    let mut tried = [0.0; 2 + 7 + 2 + 2];
    let mut tried_len = 0;
    std::iter::once(center)
        .chain(projection)
        .chain(retry)
        .chain(shoulders.into_iter().flatten())
        .chain(beside_text.into_iter().flatten())
        .filter(move |&across| {
            if tried[..tried_len].contains(&across) {
                return false;
            }
            tried[tried_len] = across;
            tried_len += 1;
            true
        })
}

// Cap bypass endpoints assigned to a face whose outward turn corridor is too narrow to carry
// all of them with positive ink clearance, spilling the excess to alternate faces before
// spreading and routing.
pub(super) fn spill_crowded_faces(
    requests: &[Request],
    bounds: &[Rect],
    corridor_walls: WallSearch<'_>,
    grid: &mut super::fallback::LazyGridEdges<'_>,
    margin: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<[u8; 2]>> {
    let mut spilled_forbidden = work.try_filled(requests.len(), [0u8; 2])?;
    if requests.len() >= 2 {
        let cap = work.checked_mul(requests.len(), 2)?;
        work.charge_adapter(work.checked_add(cap, bounds.len())?)?;
        let mut use_by_face = work.try_filled(bounds.len(), [0u8; 4])?;
        for request in requests
            .iter()
            .filter(|req| req.placement.enclosure().is_none())
        {
            for (&node, end) in request.placement.bodies.iter().zip(&request.ends) {
                let count = &mut use_by_face[node as usize][end.side as usize];
                *count = count.saturating_add(1);
            }
        }
        work.charge_adapter(cap)?;
        let mut blocked_ends = work.try_vec_with_capacity(cap)?;
        for (req_idx, request) in requests.iter().enumerate() {
            let shared: [bool; 2] = std::array::from_fn(|slot| {
                let node = request.placement.bodies[slot] as usize;
                let side = request.ends[slot].side as usize;
                use_by_face[node][side] >= 2
            });
            if shared == [false; 2]
                || request.placement.enclosure().is_some()
                || !grid.is_blocked(request.placement.occurrence, work)?
            {
                continue;
            }
            for (slot, end) in request.ends.iter().enumerate() {
                if !shared[slot] {
                    continue;
                }
                blocked_ends.push((
                    request.placement.bodies[slot],
                    end.side as u8,
                    req_idx,
                    slot,
                    end.side,
                ));
            }
        }
        let levels = blocked_ends
            .len()
            .checked_ilog2()
            .map_or(0, |n| n as usize + 1);
        work.charge_adapter(work.checked_mul(blocked_ends.len(), levels)?)?;
        blocked_ends.sort_unstable_by_key(|&(node, side_key, req_idx, slot, _)| {
            (node, side_key, req_idx, slot)
        });
        for face in blocked_ends.chunk_by(|a, b| a.0 == b.0 && a.1 == b.1) {
            if face.len() < 2 {
                continue;
            }
            let (node, _, _, _, side) = face[0];
            let b = bounds[node as usize];
            let max_runway = face
                .iter()
                .map(|&(_, _, req_idx, slot, _)| runway(requests[req_idx].ends[slot].marker))
                .fold(0.0, f64::max);
            let max_stroke = face
                .iter()
                .map(|&(_, _, req_idx, _, _)| requests[req_idx].placement.stroke_width.max(0.0))
                .fold(0.0, f64::max);
            let pair_clearance = separation::pair_min_clearance(max_stroke, max_stroke, margin);
            let wall_pad = margin.max(max_stroke / 2.0 + 0.5);
            let d_anchor = max_runway + margin;
            let max_reach = d_anchor + (face.len() as f64) * pair_clearance + wall_pad;
            let inset_span = |lo: f64, hi: f64| {
                if lo + margin < hi - margin {
                    (lo + margin, hi - margin)
                } else {
                    (lo, hi)
                }
            };
            let slab = match side {
                Side::Right => {
                    let (y0, y1) = inset_span(b.y0, b.y1);
                    Rect::new(b.x1, y0, b.x1 + max_reach, y1)
                }
                Side::Left => {
                    let (y0, y1) = inset_span(b.y0, b.y1);
                    Rect::new(b.x0 - max_reach, y0, b.x0, y1)
                }
                Side::Bottom => {
                    let (x0, x1) = inset_span(b.x0, b.x1);
                    Rect::new(x0, b.y1, x1, b.y1 + max_reach)
                }
                Side::Top => {
                    let (x0, x1) = inset_span(b.x0, b.x1);
                    Rect::new(x0, b.y0 - max_reach, x1, b.y0)
                }
            };
            let mut d_wall = f64::INFINITY;
            let _ = corridor_walls.clear(
                slab,
                0.0,
                |wall| {
                    if let ObstacleOwner::Node(body) = wall.owner
                        && body != node
                        && intersects(slab, wall.rect)
                    {
                        let dist = match side {
                            Side::Right => wall.rect.x0 - b.x1,
                            Side::Left => b.x0 - wall.rect.x1,
                            Side::Bottom => wall.rect.y0 - b.y1,
                            Side::Top => b.y0 - wall.rect.y1,
                        };
                        if dist >= 0.0 {
                            d_wall = d_wall.min(dist);
                        }
                    }
                    false
                },
                work,
            )?;
            if !d_wall.is_finite() {
                continue;
            }
            let tracks = if d_wall - margin < d_anchor {
                0
            } else {
                let corridor = (d_wall - wall_pad) - d_anchor;
                if corridor < 0.0 {
                    1
                } else {
                    1 + (corridor / pair_clearance).floor() as usize
                }
            };
            let capacity = tracks.saturating_mul(2);
            if face.len() > capacity {
                let keep_head = capacity / 2;
                let keep_tail = capacity - keep_head;
                let side_mask = 1u8 << (side as u8);
                for &(_, _, req_idx, slot, _) in &face[keep_head..face.len() - keep_tail] {
                    spilled_forbidden[req_idx][slot] |= side_mask;
                }
            }
        }
    }
    Ok(spilled_forbidden)
}
