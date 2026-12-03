//! Choose terminal pairs and join the resulting spans at the reserved runs.

use super::ports::{face_contacts, retry_contacts};
use super::separation;
use super::{
    Anchor, BlockDiagramLayout, BlockDiagramRenderModel, BlockEdgeMarkerGeometry,
    BlockLayoutPolicy, BlockShapeBoundary, EdgePlacement, LayoutLabel, ObstacleOwner,
    OperationLayoutWorkControl, Point, Rect, Reservations, Result, RouteClearance, RoutePoint,
    SIDES, Side, SolvedRequest, Terminal, Vec2, Wall, WallSearch, across_coordinate, contact_work,
    containment, face_span, intersects, knot_point, label_box, minimum_pitch, normal, opposite,
    parallel_spacing, shape_box,
};
use merman_layout_shoal::ortho::OrthogonalSpan;

#[derive(Clone, Copy)]
pub(super) struct LabelPass(pub(super) [Anchor; 2]);

impl LabelPass {
    pub(super) fn candidates(label: &LayoutLabel, [a, b]: [Point; 2], margin: f64) -> [Self; 2] {
        let rect = label_box(label);
        let pair = |a, b| -> Self {
            Self([a, b].map(|(x, y, side): (_, _, Side)| {
                (RoutePoint::gap_boundary(x, y, side.axis()), side)
            }))
        };
        let horizontal = pair(
            ((rect.x0 - margin).next_down(), label.y, Side::Left),
            (
                (rect.x0 + rect.width() + margin).next_up(),
                label.y,
                Side::Right,
            ),
        );
        let vertical = pair(
            (label.x, (rect.y0 - margin).next_down(), Side::Top),
            (
                label.x,
                (rect.y0 + rect.height() + margin).next_up(),
                Side::Bottom,
            ),
        );
        let orient = |mut pass: Self, forward: bool| {
            if !forward {
                pass.0.reverse();
            }
            pass
        };
        [orient(horizontal, a.x <= b.x), orient(vertical, a.y <= b.y)]
    }

    pub(super) fn clear(
        self,
        walls: WallSearch<'_>,
        placement: EdgePlacement,
        clearance: RouteClearance,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        let bridge = self.bridge();
        if !bridge.is_finite() {
            return Ok(false);
        }
        walls.clear(
            bridge,
            clearance.node,
            |wall| {
                let pad = clearance.wall_pad(wall.owner, placement.bodies);
                wall.owner != ObstacleOwner::EdgeLabel(placement.occurrence)
                    && intersects(bridge, wall.rect.inflate(pad, pad))
            },
            work,
        )
    }

    pub(super) fn bridge(self) -> Rect {
        Rect::from_points(knot_point(self.0[0].0), knot_point(self.0[1].0))
    }
}

pub(super) struct Request {
    pub(super) placement: EdgePlacement,
    pub(super) ends: [Terminal; 2],
    pub(super) label: Option<LabelPass>,
}

impl Request {
    pub(super) fn short_straight(
        placement: EdgePlacement,
        mut ends: [Terminal; 2],
        bounds: [Rect; 2],
        walls: WallSearch<'_>,
        reserved: &Reservations,
        clearance: RouteClearance,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<Self>> {
        let [a, b] = ends.each_ref().map(|end| knot_point(end.contact));
        let direction = normal(ends[0].direction());
        let length = (b - a).dot(direction);
        let occupied = BlockEdgeMarkerGeometry::straight_gap(
            ends.each_ref()
                .map(|end| end.marker.map(|marker| marker.routing).unwrap_or_default()),
        );
        // Face computations round independently. Compare at the scale of the endpoints
        // so a nominal 8 px gap can admit 8 px of ink without accepting a real overlap.
        let magnitude = |point: Point| point.to_vec2().dot(direction).abs();
        let tolerance = 4.0 * f64::EPSILON * magnitude(a).max(magnitude(b)).max(1.0);
        if length <= 0.0
            || length + tolerance < occupied
            || (ends[1].reference - ends[0].reference).dot(direction) <= 0.0
        {
            return Ok(None);
        }
        // A straight gap needs space for the marker ink without the leads used to turn.
        for end in &mut ends {
            end.anchor = end.contact;
        }
        let shaft = Rect::from_points(a, b);
        let ink = ends.each_ref().map(Terminal::marker_bounds);
        if let Some(outer) = placement.enclosing_slot {
            let inside = bounds[outer].inflate(tolerance, tolerance);
            if ink
                .into_iter()
                .flatten()
                .any(|rect| !containment::encloses(inside, rect))
                || ink[outer].is_some_and(|rect| marker_enters(rect, bounds[1 - outer], tolerance))
            {
                return Ok(None);
            }
        } else if ink
            .into_iter()
            .zip(bounds.into_iter().rev())
            .any(|(marker, peer)| marker.is_some_and(|rect| marker_enters(rect, peer, tolerance)))
        {
            return Ok(None);
        }
        let [from, to] = placement.bodies;
        let margin = clearance.margin;
        let node_pad = clearance.node_outset(placement.stroke_width / 2.0);
        let footprint = ink
            .into_iter()
            .flatten()
            .fold(shaft, |bounds, rect| bounds.union(rect));
        if !walls.clear(
            footprint,
            node_pad,
            |wall| {
                if matches!(wall.owner, ObstacleOwner::Node(node) if node == from || node == to)
                    || wall.text_behind(from, &ends[0])
                    || wall.text_behind(to, &ends[1])
                {
                    return false;
                }
                let obstacle = wall.rect.inflate(margin, margin);
                let pad = if matches!(wall.owner, ObstacleOwner::Node(_)) {
                    node_pad
                } else {
                    margin
                };
                intersects(shaft, wall.rect.inflate(pad, pad))
                    || ink.iter().flatten().any(|&rect| intersects(rect, obstacle))
            },
            work,
        )? || !reserved.clear_box(shaft.inflate(margin, margin), work)?
            || !reserved.clear(&ends[0], from, margin, placement.stroke_width, work)?
            || !reserved.clear(&ends[1], to, margin, placement.stroke_width, work)?
        {
            return Ok(None);
        }
        Ok(Some(Self {
            placement,
            ends,
            label: None,
        }))
    }

    pub(super) fn score(&self) -> f64 {
        score(&self.ends[0], &self.ends[1], self.label)
    }

    pub(super) fn marker_walls(&self) -> [Option<Wall>; 2] {
        std::array::from_fn(|slot| {
            let end = &self.ends[slot];
            let rect = end.marker_bounds()?;
            Some(Wall::marker(
                rect,
                self.placement.occurrence,
                self.placement.bodies[slot],
                end.contact,
            ))
        })
    }

    pub(super) fn clear(
        &self,
        walls: WallSearch<'_>,
        reserved: &Reservations,
        clearance: RouteClearance,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        let [a, b] = &self.ends;
        let [from, to] = self.placement.bodies;
        let clearance = clearance.for_stroke(self.placement.stroke_width);
        let margin = clearance.margin;
        let pitch = parallel_spacing(margin);
        if !clear_pair(a, b, margin)
            || !a.clear(walls, [from, to], clearance, pitch, work)?
            || !b.clear(walls, [to, from], clearance, pitch, work)?
            || !reserved.clear(a, from, margin, self.placement.stroke_width, work)?
            || !reserved.clear(b, to, margin, self.placement.stroke_width, work)?
        {
            return Ok(false);
        }
        self.label.map_or(Ok(true), |label| {
            let bridge = label.bridge().inflate(margin, margin);
            Ok(label.clear(walls, self.placement, clearance, work)?
                && label_clears_markers(bridge, a, b)
                && reserved.clear_box(bridge, work)?)
        })
    }

    pub(super) fn spans(&self) -> impl Iterator<Item = OrthogonalSpan> {
        let [a, b] = &self.ends;
        let end = b.anchor();
        let (first_end, second) =
            self.label
                .map_or((end, None), |LabelPass([entry, departure])| {
                    (
                        entry,
                        Some(OrthogonalSpan {
                            start: departure,
                            end,
                        }),
                    )
                });
        std::iter::once(OrthogonalSpan {
            start: a.anchor(),
            end: first_end,
        })
        .chain(second)
    }

    pub(super) fn solve(
        self,
        inner: [&[RoutePoint]; 2],
        work: &OperationLayoutWorkControl,
    ) -> Result<SolvedRequest> {
        let [a, b] = self.ends.each_ref().map(|end| end.contact);
        let len = work.checked_add(inner[0].len(), inner[1].len())?;
        let mut points = work.try_vec_with_capacity(work.checked_add(len, 2)?)?;
        points.push(a);
        points.extend_from_slice(inner[0]);
        points.extend_from_slice(inner[1]);
        points.push(b);
        points.dedup_by(|a, b| a.x == b.x && a.y == b.y);
        Ok(SolvedRequest {
            request: self,
            points,
            reserved_shaft: false,
        })
    }
}

fn marker_enters(marker: Rect, body: Rect, tolerance: f64) -> bool {
    let overlap = marker.intersect(body);
    overlap.width() > tolerance && overlap.height() > tolerance
}

pub(super) fn clear_pair(a: &Terminal, b: &Terminal, margin: f64) -> bool {
    if knot_point(a.contact) == knot_point(b.contact)
        || knot_point(a.anchor) == knot_point(b.anchor)
    {
        return false;
    }
    let a_marker = a.marker_bounds();
    let b_marker = b.marker_bounds();
    a_marker.is_none_or(|a_mark| {
        let halo = a_mark.inflate(margin, margin);
        !intersects(b.lead_bounds(), halo)
            && b_marker.is_none_or(|b_mark| !intersects(halo, b_mark))
    }) && b_marker.is_none_or(|b_mark| !intersects(a.lead_bounds(), b_mark.inflate(margin, margin)))
}

pub(super) fn label_clears_markers(bridge: Rect, a: &Terminal, b: &Terminal) -> bool {
    [a, b]
        .into_iter()
        .filter_map(Terminal::marker_bounds)
        .all(|marker| !intersects(bridge, marker))
}

fn backtracking_ends((a, a_side): Anchor, (b, b_side): Anchor) -> usize {
    let between = knot_point(b) - knot_point(a);
    usize::from(between.dot(normal(a_side)) < 0.0) + usize::from(between.dot(normal(b_side)) > 0.0)
}

fn has_clear_elbow(
    (a, a_side): Anchor,
    (b, b_side): Anchor,
    walls: WallSearch<'_>,
    margin: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<bool> {
    let [a, b] = [a, b].map(knot_point);
    for elbow in [Point::new(a.x, b.y), Point::new(b.x, a.y)] {
        if (elbow - a).dot(normal(a_side)) < 0.0 || (elbow - b).dot(normal(b_side)) < 0.0 {
            continue;
        }
        let legs = [Rect::from_points(a, elbow), Rect::from_points(elbow, b)];
        if walls.clear(
            legs[0].union(legs[1]),
            margin,
            |wall| {
                let halo = wall.rect.inflate(margin, margin);
                legs.iter().any(|&leg| intersects(leg, halo))
            },
            work,
        )? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn span_score(a: Anchor, b: Anchor) -> f64 {
    let (a_point, b_point) = (a.0, b.0);
    let between = knot_point(b_point) - knot_point(a_point);
    // Favor the ports facing one another when several pairs have the same runway.
    between.x.abs() + between.y.abs() + 40.0 * backtracking_ends(a, b) as f64
}

fn score(a: &Terminal, b: &Terminal, label: Option<LabelPass>) -> f64 {
    let leads = (knot_point(a.anchor) - knot_point(a.contact)).hypot()
        + (knot_point(b.anchor) - knot_point(b.contact)).hypot();
    leads
        + match label {
            Some(LabelPass([entry, departure])) => {
                span_score(a.anchor(), entry)
                    + (knot_point(entry.0) - knot_point(departure.0)).hypot()
                    + span_score(departure, b.anchor())
            }
            None => span_score(a.anchor(), b.anchor()),
        }
}

fn facing_sides(deltas: [Vec2; 2], bounds: [Rect; 2], labeled: bool) -> [Option<Side>; 2] {
    let scaled = std::array::from_fn::<_, 2, _>(|slot| {
        let Vec2 { x, y } = deltas[slot];
        let bounds = bounds[slot];
        Vec2::new(x / bounds.width().max(1.0), y / bounds.height().max(1.0))
    });
    // Unlabeled edges use one facing axis across the gap. Both outlines contribute
    // to its choice so a short or narrow peer can still take a straight runway.
    let horizontal = scaled[0].x.abs() + scaled[1].x.abs() > scaled[0].y.abs() + scaled[1].y.abs();
    scaled.map(|delta| {
        if delta == Vec2::ZERO {
            return None;
        }
        let horizontal = if labeled {
            delta.x.abs() > delta.y.abs()
        } else {
            horizontal
        };
        Some(match (horizontal, delta.x < 0.0, delta.y < 0.0) {
            (true, true, _) => Side::Left,
            (true, false, _) => Side::Right,
            (false, _, true) => Side::Top,
            (false, _, false) => Side::Bottom,
        })
    })
}

#[derive(Clone, Copy, Default)]
pub(super) struct FaceConstraints {
    pub(super) forbidden: [u8; 2],
    pub(super) preferred: [Option<(Side, f64)>; 2],
}

pub(super) struct RequestSelector<'a> {
    pub(super) model: &'a BlockDiagramRenderModel,
    pub(super) layout: &'a BlockDiagramLayout,
    pub(super) bounds: &'a [Rect],
    pub(super) frames: &'a [Rect],
    pub(super) group_title_wall: &'a [Option<Rect>],
    pub(super) clearance: RouteClearance,
    pub(super) policy: BlockLayoutPolicy,
}

pub(super) enum PortSearch<'a> {
    Draft(&'a Reservations),
    Retry(&'a Reservations),
    Repair(&'a Reservations),
}

impl RequestSelector<'_> {
    pub(super) fn choose(
        &self,
        placement: EdgePlacement,
        label: Option<&LayoutLabel>,
        walls: WallSearch<'_>,
        search: PortSearch<'_>,
        constraints: FaceConstraints,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<Request>> {
        let Self {
            model,
            layout,
            bounds,
            frames,
            group_title_wall,
            clearance,
            policy,
        } = *self;
        let clearance = clearance.for_stroke(placement.stroke_width);
        let margin = clearance.margin;
        let native = policy.prefers_row_ports();
        let (reserved, retry, repairing) = match search {
            PortSearch::Draft(fixed) => (native.then_some(fixed), false, false),
            PortSearch::Retry(reserved) => (Some(reserved), true, false),
            PortSearch::Repair(reserved) => (Some(reserved), true, true),
        };
        let EdgePlacement {
            occurrence,
            bodies,
            enclosing_slot,
            ..
        } = placement;
        let walls = walls.with_exterior(placement, bounds);
        let frame = placement.enclosure().map(|body| frames[body as usize]);
        let soft_frame = frame
            .is_none()
            .then(|| placement.shared_enclosure.map(|body| frames[body as usize]))
            .flatten();
        if let (Some(frame), Some(label)) = (frame, label)
            && !containment::encloses(frame, label_box(label).inflate(margin, margin))
        {
            return Ok(None);
        }
        let markers = placement.markers(&model.edges[occurrence]);
        let centers = bodies.map(|i| {
            let shape = &layout.shape_geometries[i as usize];
            Point::new(shape.allocated.x, shape.allocated.y)
        });
        let targets = label.map_or([centers[1], centers[0]], |label| {
            [Point::new(label.x, label.y); 2]
        });
        let bounds = bodies.map(|node| bounds[node as usize]);
        let face_preference = if label.is_some() {
            bounds
        } else {
            bodies.map(|body| {
                let slot = &layout.shape_geometries[body as usize].allocated;
                Rect::from_center_size((slot.x, slot.y), (slot.width, slot.height))
            })
        };
        let facing = if frame.is_some() {
            [None; 2]
        } else if native
            && label.is_none()
            && (face_preference[0].y1 < face_preference[1].y0
                || face_preference[1].y1 < face_preference[0].y0)
        {
            // A diagonal between separate rows enters the row corridor directly.
            // A side port would first send it down a column beside an endpoint.
            [0, 1].map(|slot| {
                Some(if centers[slot].y < targets[slot].y {
                    Side::Bottom
                } else {
                    Side::Top
                })
            })
        } else {
            facing_sides(
                [targets[0] - centers[0], targets[1] - centers[1]],
                face_preference,
                label.is_some(),
            )
        };
        let try_contact =
            |slot: usize, side, across, work: &mut OperationLayoutWorkControl| -> Result<_> {
                let node = bodies[slot];
                let shape = &layout.shape_geometries[node as usize];
                work.charge_adapter(contact_work(shape))?;
                let terminal = Terminal::new(
                    shape,
                    bounds[slot],
                    side,
                    markers[slot],
                    margin,
                    Some(across),
                    enclosing_slot == Some(slot),
                );
                if let Some(mut terminal) = terminal
                    && terminal.fit_runway(
                        bounds[slot],
                        walls,
                        [node, bodies[1 - slot]],
                        clearance,
                        parallel_spacing(margin),
                        work,
                    )?
                    && frame.is_none_or(|frame| frame.contains(knot_point(terminal.anchor)))
                    && reserved.map_or(Ok(true), |reserved| {
                        reserved.clear(&terminal, node, margin, placement.stroke_width, work)
                    })?
                {
                    Ok(Some(terminal))
                } else {
                    Ok(None)
                }
            };
        // In an unconstrained draft, clear facing centers without a reversal have
        // the best possible rank. Other faces cannot improve that pair.
        if native
            && !retry
            && label.is_none()
            && soft_frame.is_none()
            && placement.exterior_composites == [None; 2]
            && constraints.forbidden == [0; 2]
            && let [Some(start), Some(finish)] = facing
            && let Some(a) = try_contact(0, start, across_coordinate(centers[0], start), work)?
            && let Some(b) = try_contact(1, finish, across_coordinate(centers[1], finish), work)?
        {
            work.charge_adapter(1)?;
            if clear_pair(&a, &b, margin) && backtracking_ends(a.anchor(), b.anchor()) == 0 {
                return Ok(Some(Request {
                    placement,
                    ends: [a, b],
                    label: None,
                }));
            }
        }
        let mut label_passes = [None; 2];
        let mut label_pass_count = 0usize;
        if let Some(label) = label {
            for pass in LabelPass::candidates(label, centers, margin) {
                if frame.is_none_or(|frame| containment::encloses(frame, pass.bridge()))
                    && pass.clear(walls, placement, clearance, work)?
                    && reserved.map_or(Ok(true), |reserved| {
                        reserved.clear_box(pass.bridge().inflate(margin, margin), work)
                    })?
                {
                    label_passes[label_pass_count] = Some(pass);
                    label_pass_count += 1;
                }
            }
        } else {
            label_pass_count = 1;
        }
        if label_pass_count == 0 {
            return Ok(None);
        }
        let label_passes = &label_passes[..label_pass_count];
        let mut ends = [Vec::new(), Vec::new()];
        for (slot, node) in bodies.into_iter().enumerate() {
            let shape = &layout.shape_geometries[node as usize];
            let marker = markers[slot];
            let inward = enclosing_slot == Some(slot);
            let half_width = marker.map_or(0.0, |marker| marker.routing.width / 2.0);
            let stroke_clearance = separation::pair_min_clearance(
                placement.stroke_width,
                placement.stroke_width,
                margin,
            );
            let min_port_pitch = minimum_pitch(margin).max(stroke_clearance);
            let inset = (half_width + margin).max(min_port_pitch / 2.0);
            let pitch = (2.0 * half_width + margin).max(min_port_pitch);
            let title = if retry || inward {
                group_title_wall[node as usize].map(|rect| rect.inflate(margin, margin))
            } else {
                None
            };
            for side in SIDES {
                if (constraints.forbidden[slot] & (1u8 << (side as u8))) != 0 {
                    continue;
                }
                let face = face_span(shape_box(shape), side);
                let offset_draft = native && !retry && facing[slot] == Some(side);
                let offsets = (retry || offset_draft)
                    .then_some(())
                    .into_iter()
                    .flat_map(|_| retry_contacts(face, inset, pitch));
                // A wide caption can cover every inset port while leaving a flat shoulder free.
                let shoulders = match (&shape.boundary, repairing) {
                    (BlockShapeBoundary::Rectangle { radius, .. }, true) => {
                        let lo = (face[0] + radius).next_up();
                        let hi = (face[1] - radius).next_down();
                        (lo <= hi).then_some([lo, hi])
                    }
                    _ => None,
                };
                // A narrow curved outline can have a usable port beside its text even
                // when the center and all evenly spaced retries are covered by that text.
                let beside_text = title.map(|rect| {
                    let [lo, hi] = face_span(rect, side);
                    [(lo - half_width).next_down(), (hi + half_width).next_up()]
                });
                let center = across_coordinate(centers[slot], side);
                let projection = frame
                    .map(|_| across_coordinate(targets[slot], side))
                    .or_else(|| {
                        constraints.preferred[slot]
                            .filter(|&(pref_side, _)| pref_side == side)
                            .map(|(_, coord)| coord)
                    });
                let mut found = false;
                for across in face_contacts(center, projection, offsets, shoulders, beside_text) {
                    // One clear draft contact is enough. Other movable endpoints on the
                    // same face are spread and checked together before routing.
                    if offset_draft && found {
                        break;
                    }
                    if let Some(terminal) = try_contact(slot, side, across, work)? {
                        let mut elbows = [true; 2];
                        for (clear, pass) in elbows.iter_mut().zip(label_passes) {
                            if let Some(pass) = pass {
                                *clear = has_clear_elbow(
                                    terminal.anchor(),
                                    pass.0[slot],
                                    walls,
                                    margin,
                                    work,
                                )?;
                            }
                        }
                        work.try_reserve_vec(&mut ends[slot], 1)?;
                        ends[slot].push((terminal, elbows));
                        found = true;
                    }
                }
            }
        }
        let [starts, finishes] = &ends;
        // One retry samples a fixed stencil on each face. Charge even the pairs
        // discarded before scoring so crowded faces cannot bypass the work budget.
        work.charge_adapter(work.checked_mul(
            work.checked_mul(starts.len(), finishes.len())?,
            label_passes.len(),
        )?)?;
        let check_exterior_elbow =
            native && label.is_none() && placement.exterior_composites.iter().any(Option::is_some);
        let mut pair: Option<(_, f64, [usize; 2], Option<LabelPass>)> = None;
        for (a, (start, start_elbows)) in starts.iter().enumerate() {
            for (b, (end, end_elbows)) in finishes.iter().enumerate() {
                if !clear_pair(start, end, margin) {
                    continue;
                }
                let anchors = [start.anchor(), end.anchor()];
                let escapes = soft_frame.map_or(0, |frame| {
                    anchors
                        .iter()
                        .filter(|&&(anchor, _)| !frame.contains(knot_point(anchor)))
                        .count()
                });
                let away = facing
                    .into_iter()
                    .zip([start.side, end.side])
                    .filter(|&(facing, side)| facing.is_some_and(|facing| facing != side))
                    .count();
                let back_faces = if native && label.is_none() {
                    facing
                        .into_iter()
                        .zip([start.side, end.side])
                        .filter(|&(facing, side)| facing == Some(opposite(side)))
                        .count()
                } else {
                    0
                };
                let blocked_exit = check_exterior_elbow
                    && !has_clear_elbow(anchors[0], anchors[1], walls, margin, work)?;
                for (p, &label) in label_passes.iter().enumerate() {
                    if label.is_some_and(|pass| {
                        !label_clears_markers(pass.bridge().inflate(margin, margin), start, end)
                    }) {
                        continue;
                    }
                    // Facing contacts are useful only when their runways do not pass
                    // one another. Otherwise the straight painter loses its diagonal.
                    let backtracking =
                        label.is_none() && backtracking_ends(anchors[0], anchors[1]) > 0;
                    let detours = usize::from(!start_elbows[p]) + usize::from(!end_elbows[p]);
                    let rank = (
                        back_faces,
                        blocked_exit,
                        backtracking,
                        escapes,
                        detours,
                        away,
                    );
                    let cost = score(start, end, label);
                    if pair.as_ref().is_none_or(|(previous, price, ..)| {
                        rank.cmp(previous)
                            .then_with(|| cost.total_cmp(price))
                            .is_lt()
                    }) {
                        pair = Some((rank, cost, [a, b], label));
                    }
                }
            }
        }
        Ok(pair.map(|(_, _, [a, b], label)| {
            let [mut starts, mut finishes] = ends;
            let ends = [starts.swap_remove(a).0, finishes.swap_remove(b).0];
            Request {
                placement,
                ends,
                label,
            }
        }))
    }
}
