//! Bind route endpoints to node and group faces and size their terminal leads.

use super::*;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum Contact {
    #[default]
    Seated,
    JunctionCenter,
    WiredGroup,
}

#[derive(Clone, Copy, Default)]
pub(super) struct FaceLane {
    pub(super) ordinal: usize,
    pub(super) degree: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Site {
    pub(super) owner: usize,
    pub(super) side: Side,
    pub(super) preferred: f64,
    pub(super) tie_preferred: f64,
    pub(super) offset: Option<f64>,
    pub(super) preserve_seat: bool,
    pub(super) inner: bool,
    pub(super) marker: MarkerMetrics,
    pub(super) runway: f64,
    pub(super) port_width: f64,
    pub(super) reach: f64,
    pub(super) at: Point,
    pub(super) lane: FaceLane,
    pub(super) aligned_dist: Option<f64>,
    pub(super) perimeter_nudge: Option<f64>,
    pub(super) target_depth: f64,
    pub(super) projected_contact: Option<(usize, [f64; 2])>,
    pub(super) cross_band: bool,
    pub(super) straight: bool,
    pub(super) scope: usize,
    pub(super) contact: Contact,
}

impl Site {
    pub(super) fn new(
        owner: usize,
        side: Side,
        preferred: f64,
        tie_preferred: f64,
        scope: usize,
    ) -> Self {
        Self {
            owner,
            side,
            preferred,
            tie_preferred,
            offset: None,
            preserve_seat: false,
            inner: false,
            marker: MarkerMetrics::default(),
            runway: 0.0,
            port_width: 0.0,
            reach: 0.0,
            at: Point::default(),
            lane: FaceLane::default(),
            aligned_dist: None,
            perimeter_nudge: None,
            target_depth: 0.0,
            projected_contact: None,
            cross_band: false,
            straight: false,
            scope,
            contact: Contact::Seated,
        }
    }

    fn needs_interior_clearance(self) -> bool {
        self.inner || self.contact == Contact::WiredGroup
    }
}

pub(super) fn opposite(side: Side) -> Side {
    match side {
        Side::Top => Side::Bottom,
        Side::Right => Side::Left,
        Side::Bottom => Side::Top,
        Side::Left => Side::Right,
    }
}

pub(super) fn cross(side: Side, p: Point) -> f64 {
    if side.axis() == Axis::Vertical {
        p.x
    } else {
        p.y
    }
}

fn node_seat(node: &NodeSpec, body: Rect, side: Side, direction: Direction) -> [f64; 3] {
    let trans = 1 - normal(side).0;
    let bounds = Bounds::of(body);
    let [lo, hi] = [bounds.x, bounds.y][trans];
    let center = if trans == 1 {
        body.y + node.anchor_y.unwrap_or(body.height / 2.0)
    } else {
        body.center().x
    };
    let span = if side.axis() == direction.axis() {
        node.port_span
    } else {
        node.perpendicular_port_span.or(node.port_span)
    };
    let half = span.unwrap_or(hi - lo) / 2.0;
    [(center - half).max(lo), center, (center + half).min(hi)]
}

#[derive(Clone, Copy, Default)]
struct CardPortLoad {
    counts: [usize; 4],
    marked: [usize; 4],
    marker_width: f64,
}

impl CardPortLoad {
    fn fits(self, side: Side, span: f64, spacing: f64, added: Option<bool>) -> bool {
        let index = side as usize;
        let count = self.counts[index] + usize::from(added.is_some());
        let pitch = if self.marked[index] != 0 || added == Some(true) {
            spacing.max(self.marker_width)
        } else {
            spacing
        };
        count.saturating_sub(1) as f64 * pitch <= span + SNAP_EPS
    }
}

/// Move automatic card contacts when the preferred face lacks room for separated leads.
/// Resolve faces before planning any boundary stitches or terminal runways.
pub(crate) fn spread_card_ports(
    graph: &Graph,
    drawing: &LayoutOutput,
    edges: &mut [(Projection, [Side; 2])],
    edge_order: &[usize],
    options: &Options,
    check_capacity: bool,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<(NodeId, Size)>> {
    if edges.is_empty() {
        return Ok(Vec::new());
    }
    let spacing = track_spacing(options);
    work.charge(graph.nodes.len())?;
    let mut loads = filled(graph.nodes.len(), CardPortLoad::default())?;
    let widths = |edge: &crate::EdgeSpec| {
        if check_capacity {
            edge.port_widths()
        } else {
            [0.0; 2]
        }
    };
    for (edge, &(projection, sides)) in graph.edges.iter().zip(edges.iter()) {
        work.visit(2)?;
        for ((item, side), width) in projection.ends.into_iter().zip(sides).zip(widths(edge)) {
            if let Some(load) = loads.get_mut(item) {
                let index = side as usize;
                load.counts[index] += 1;
                load.marked[index] += usize::from(width > 0.0);
                load.marker_width = load.marker_width.max(width);
            }
        }
    }
    // Reserve the preferred faces before moving any overflow. Later occurrences yield
    // first, and authored sides and offsets retain their places.
    // Keep the track-based assignment when the measured marker runways already fit it.
    for reserve_markers in [false, true] {
        if reserve_markers && !check_capacity {
            return Ok(Vec::new());
        }
        for i in (0..edges.len()).rev() {
            let index = edge_order.get(i).copied().unwrap_or(i);
            let edge = &graph.edges[index];
            let (projection, sides) = &mut edges[index];
            let widths = widths(edge);
            for (end, (side, hint)) in sides
                .iter_mut()
                .zip([edge.source_port, edge.target_port])
                .enumerate()
            {
                work.visit(1)?;
                let item = projection.ends[end];
                let Some(load) = loads.get_mut(item) else {
                    continue;
                };
                let current = *side as usize;
                if hint != PortSideHint::Auto || load.counts[current] <= 1 {
                    continue;
                }
                let body = drawing.nodes[item];
                let mut room = *load;
                if !reserve_markers {
                    room.marker_width = 0.0;
                }
                let fits = |side, added| {
                    let [lo, _, hi] = node_seat(&graph.nodes[item], body, side, graph.direction);
                    room.fits(side, hi - lo, spacing, added)
                };
                if fits(*side, None) {
                    continue;
                }
                let marked = widths[end] > 0.0;
                let center = body.center();
                let peer = rect(drawing, projection.ends[1 - end]).center();
                for candidate in alternate_card_faces(*side, center, peer, load.counts) {
                    work.visit(1)?;
                    if fits(candidate, Some(marked)) {
                        let next = candidate as usize;
                        load.counts[current] -= 1;
                        load.counts[next] += 1;
                        load.marked[current] -= usize::from(marked);
                        load.marked[next] += usize::from(marked);
                        *side = candidate;
                        break;
                    }
                }
            }
        }
    }

    let mut needs = Vec::new();
    for (item, load) in loads.into_iter().enumerate() {
        work.visit(1)?;
        let body = drawing.nodes[item];
        let marks = load
            .marked
            .map(|n| if n > 0 { load.marker_width } else { 0.0 });
        let mut spans = Size::default();
        for side in [Side::Top, Side::Right, Side::Bottom, Side::Left] {
            let [lo, _, hi] = node_seat(&graph.nodes[item], body, side, graph.direction);
            if load.fits(side, hi - lo, spacing, None) {
                continue;
            }
            let index = side as usize;
            let pitch = native_card_pitch(options, marks[index]);
            let [before, after] =
                card_face_insets(side, marks, [lo, hi], face_range(body, side), pitch);
            let need = load.counts[index].saturating_sub(1) as f64 * pitch + before + after;
            if !need.is_finite() {
                return Err(PRECISION);
            }
            match side.axis() {
                Axis::Vertical => spans.width = spans.width.max(need),
                Axis::Horizontal => spans.height = spans.height.max(need),
            }
        }
        if spans != Size::default() {
            let id = u32::try_from(item).map_err(|_| WorkError::ArithmeticOverflow)?;
            push(&mut needs, (NodeId(id), spans))?;
        }
    }
    Ok(needs)
}

fn alternate_card_faces(side: Side, center: Point, peer: Point, counts: [usize; 4]) -> [Side; 3] {
    let (toward, delta) = match side.axis() {
        Axis::Horizontal => (
            if peer.y > center.y {
                Side::Bottom
            } else {
                Side::Top
            },
            peer.y - center.y,
        ),
        Axis::Vertical => (
            if peer.x > center.x {
                Side::Right
            } else {
                Side::Left
            },
            peer.x - center.x,
        ),
    };
    let mut alternate = [toward, opposite(toward), opposite(side)];
    if delta.abs() <= SNAP_EPS && counts[alternate[0] as usize] > counts[alternate[1] as usize] {
        alternate.swap(0, 1);
    }
    alternate
}

fn site_order(sites: &[Site], work: &mut Work<'_>) -> LayoutResult<Vec<usize>> {
    let mut indices = reserve_batch(sites.len(), work)?;
    indices.extend(
        sites
            .iter()
            .enumerate()
            .filter_map(|(i, s)| (s.contact != Contact::JunctionCenter).then_some(i)),
    );
    sort_sites(sites, &mut indices, work)?;
    Ok(indices)
}

fn sort_sites(sites: &[Site], indices: &mut [usize], work: &mut Work<'_>) -> LayoutResult<()> {
    work.sort(indices, |&a, &b| {
        let (u, v) = (&sites[a], &sites[b]);
        (u.owner, u.side as u8)
            .cmp(&(v.owner, v.side as u8))
            .then_with(|| u.preferred.total_cmp(&v.preferred))
            .then_with(|| u.tie_preferred.total_cmp(&v.tie_preferred))
            .then(a.cmp(&b))
    })
}

fn native_card_pitch(options: &Options, marker_width: f64) -> f64 {
    options
        .spacing
        .port_pitch
        .max(marker_width)
        .max(track_spacing(options))
}

fn face_range(body: Rect, side: Side) -> [f64; 2] {
    let bounds = Bounds::of(body);
    [bounds.x, bounds.y][1 - normal(side).0]
}

fn card_face_insets(
    side: Side,
    marked: [f64; 4],
    [lo, hi]: [f64; 2],
    [face_lo, face_hi]: [f64; 2],
    pitch: f64,
) -> [f64; 2] {
    if marked[side as usize] == 0.0 {
        return [0.0; 2];
    }
    let [before, after] = if side.axis() == Axis::Vertical {
        [Side::Left, Side::Right]
    } else {
        [Side::Top, Side::Bottom]
    };
    let inset = |m: f64, margin: f64| {
        if m > 0.0 {
            (pitch.max(m) - margin).max(0.0)
        } else {
            0.0
        }
    };
    [
        inset(marked[before as usize], lo - face_lo),
        inset(marked[after as usize], face_hi - hi),
    ]
}

fn card_face_room(
    side: Side,
    marked: [f64; 4],
    [lo, hi]: [f64; 2],
    face: [f64; 2],
    slots: f64,
    pitch: f64,
) -> [f64; 2] {
    if marked[side as usize] == 0.0 {
        return [lo, hi];
    }
    let [b, a] = card_face_insets(side, marked, [lo, hi], face, pitch);
    let spare = (hi - lo - slots * pitch).max(0.0);
    let scale = if b + a > spare { spare / (b + a) } else { 1.0 };
    [b.mul_add(scale, lo), (-a).mul_add(scale, hi)]
}

#[derive(Clone, Copy)]
struct GroupSlots {
    range: [f64; 2],
    count: usize,
    pitch: f64,
    split: Option<(usize, f64, f64)>,
}

impl GroupSlots {
    fn beside(self, gap: (f64, f64), preferred: impl Iterator<Item = f64>) -> Self {
        let [lo, hi] = self.range;
        let (left_hi, right_lo) = (gap.0.min(hi), gap.1.max(lo));
        let cap = |avail: f64| {
            if avail < 0.0 {
                0
            } else if self.pitch > 0.0 {
                ((avail / self.pitch).floor() as usize)
                    .saturating_add(1)
                    .min(self.count)
            } else {
                self.count
            }
        };
        let (left, right) = (cap(left_hi - lo), cap(hi - right_lo));
        let want = preferred.filter(|&x| x < gap.0.midpoint(gap.1)).count();
        let split = if left == 0 && right == 0 {
            if left_hi - lo >= hi - right_lo {
                self.count
            } else {
                0
            }
        } else {
            want.max(self.count.saturating_sub(right)).min(left)
        };
        Self {
            split: Some((split, left_hi.max(lo), right_lo.min(hi))),
            ..self
        }
    }

    fn at(self, preferred: f64, rank: usize, last: f64) -> f64 {
        let [lo, hi] = self.range;
        let (lo, hi, count, rank) = match self.split {
            Some((split, left_hi, _)) if rank < split => (lo, left_hi, split, rank),
            Some((split, _, right_lo)) => (right_lo, hi, self.count - split, rank - split),
            None => (lo, hi, self.count, rank),
        };
        let span = count.saturating_sub(1) as f64;
        let pitch = self.pitch.min((hi - lo).max(0.0) / span.max(1.0));
        let high = hi - (span - rank as f64) * pitch;
        let low = if rank == 0 {
            lo
        } else {
            (last + pitch).max(lo)
        };
        let low = low.min(high);
        if low <= high {
            preferred.clamp(low, high)
        } else {
            preferred
        }
    }
}

impl Routing<'_> {
    pub(super) fn seat(&self, owner: usize, side: Side, inner: bool) -> [f64; 3] {
        let body = rect(self.drawing, owner);
        if let Some(node) = self.graph.nodes.get(owner) {
            return node_seat(node, body, side, self.graph.direction);
        }
        let trans = 1 - normal(side).0;
        let [lo, hi] = [Bounds::of(body).x, Bounds::of(body).y][trans];
        let inset = self
            .options
            .spacing
            .corner_clearance
            .max(self.metrics.separation)
            .min((hi - lo) / 2.0);
        let mut range = [lo + inset, hi - inset];
        if inner
            && matches!(side, Side::Left | Side::Right)
            && let Some(title) = self.title(owner - self.hierarchy.node_count)
        {
            let clear = self.metrics.separation;
            if is_top_title(self.graph.groups[owner - self.hierarchy.node_count].title_position) {
                range[0] = range[0].max(title.y + title.height + clear);
            } else {
                range[1] = range[1].min(title.y - clear);
            }
        }
        if range[0] > range[1] {
            range = [lo.midpoint(hi); 2];
        }
        [range[0], lo.midpoint(hi), range[1]]
    }

    fn border_title_gap(&self, owner: usize, side: Side, inner: bool) -> Option<(f64, f64)> {
        if !inner || owner < self.hierarchy.node_count || !matches!(side, Side::Top | Side::Bottom)
        {
            return None;
        }
        let id = owner - self.hierarchy.node_count;
        let title = self.title(id)?;
        if is_top_title(self.graph.groups[id].title_position) != (side == Side::Top) {
            return None;
        }
        let clear = self.metrics.separation;
        Some((title.x - clear, title.x + title.width + clear))
    }

    fn ports(
        &self,
        indices: &mut [usize],
        sites: &mut [Site],
        card_grid: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let mut cursor = 0;
        let mut card = None;
        let mut marked = [0.0_f64; 4];
        while cursor < indices.len() {
            let first = sites[indices[cursor]];
            let on_node = first.owner < self.hierarchy.node_count;
            let on_card = card_grid && on_node;
            if on_card && card != Some(first.owner) {
                card = Some(first.owner);
                marked.fill(0.0);
                for &i in &indices[cursor..] {
                    work.visit(1)?;
                    let s = sites[i];
                    if s.owner != first.owner {
                        break;
                    }
                    marked[s.side as usize] = marked[s.side as usize].max(s.port_width);
                }
            }
            let (mut next, mut inner, mut reach, mut marker_width, mut count) =
                (cursor, false, 0.0_f64, 0.0_f64, 0usize);
            while let Some(&i) = indices.get(next) {
                let s = sites[i];
                if next > cursor {
                    work.visit(1)?;
                    if s.owner != first.owner || s.side != first.side {
                        break;
                    }
                }
                inner |= s.needs_interior_clearance();
                reach = reach.max(s.marker.length);
                marker_width = marker_width.max(s.port_width);
                count += usize::from(s.offset.is_none());
                next += 1;
            }
            let body = rect(self.drawing, first.owner);
            let [lo, center, hi] = self.seat(first.owner, first.side, inner);
            let mut nest_card_face = on_card && first.scope != self.hierarchy.root();
            if on_card
                && self.card_profile != Some(CardGridGeometryProfile::Classic)
                && !nest_card_face
                && count > 1
                && (first.preferred - center).abs() > 1.0
            {
                work.visit(next - cursor)?;
                // Collinear branches approaching the same face from the same side need
                // depth-ordered seats even on an ungrouped card.
                nest_card_face = indices[cursor..next].iter().all(|&i| {
                    sites[i].offset.is_some()
                        || (sites[i].preferred - first.preferred).abs() <= SNAP_EPS
                });
            }
            if on_node && count >= 2 {
                work.visit(next - cursor)?;
                let nearest = indices[cursor..next]
                    .iter()
                    .filter_map(|&i| {
                        sites[i]
                            .offset
                            .is_none()
                            .then_some(sites[i].aligned_dist.map(|d| (d, sites[i].preferred)))
                            .flatten()
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                let mut nudged = false;
                if let Some((min_dist, min_pref)) = nearest {
                    work.visit(next - cursor)?;
                    for &i in &indices[cursor..next] {
                        let s = &mut sites[i];
                        if s.offset.is_none()
                            && let Some(dist) = s.aligned_dist
                            && dist > min_dist + 1.0
                            && (s.preferred - min_pref).abs() <= 1.0
                        {
                            let dir = s.perimeter_nudge.unwrap_or_else(|| {
                                if center <= cross(first.side, self.bounds(s.scope).center()) {
                                    1.0
                                } else {
                                    -1.0
                                }
                            });
                            s.preferred = center + dir * 2.0;
                            s.aligned_dist = None;
                            nudged = true;
                        }
                    }
                }
                if nudged || nest_card_face {
                    let turn = |s: Site| {
                        if s.preferred - center < -1.0 {
                            -1
                        } else if s.preferred - center > 1.0 {
                            1
                        } else {
                            0
                        }
                    };
                    work.sort(&mut indices[cursor..next], |&a, &b| {
                        let [u, v] = [sites[a], sites[b]];
                        let nested = if nest_card_face {
                            let [oa, ob] = [turn(u), turn(v)];
                            oa.cmp(&ob).then_with(|| match oa {
                                -1 => u.target_depth.total_cmp(&v.target_depth),
                                1 => v.target_depth.total_cmp(&u.target_depth),
                                _ => std::cmp::Ordering::Equal,
                            })
                        } else {
                            std::cmp::Ordering::Equal
                        };
                        nested
                            .then_with(|| u.preferred.total_cmp(&v.preferred))
                            .then_with(|| u.tie_preferred.total_cmp(&v.tie_preferred))
                            .then(a.cmp(&b))
                    })?;
                }
            }
            let (axis, sign) = normal(first.side);
            let bounds = Bounds::of(body);
            let [face_lo, face_hi] = [bounds.x, bounds.y][1 - axis];
            let face_center = face_lo.midpoint(face_hi);
            let span = count.saturating_sub(1) as f64;
            let marker_pitch = if on_card {
                marked[first.side as usize]
            } else if self.card_profile == Some(CardGridGeometryProfile::Classic) {
                0.0
            } else {
                marker_width
            };
            let measured_pitch = if self.native_cards() {
                native_card_pitch(self.options, marker_pitch)
            } else {
                self.options.spacing.port_pitch.max(marker_pitch)
            };
            let [lo, hi] = if on_card {
                card_face_room(
                    first.side,
                    marked,
                    [lo, hi],
                    [face_lo, face_hi],
                    span,
                    measured_pitch,
                )
            } else {
                [lo, hi]
            };
            let pitch = measured_pitch.min((hi - lo).max(0.0) / span.max(1.0));
            let mut anchored_start = None;
            if on_node && count >= 1 {
                work.visit(next - cursor)?;
                let (mut anchor, mut aligned_count, mut rank) = (None, 0usize, 0usize);
                for &i in &indices[cursor..next] {
                    let s = sites[i];
                    if s.offset.is_some() {
                        continue;
                    }
                    let target = if nest_card_face && s.aligned_dist.is_some() {
                        Some(s.preferred)
                    } else if (s.preferred - center).abs() <= 1.0 {
                        Some(center)
                    } else {
                        None
                    };
                    if let Some(t) = target {
                        anchor = Some((rank, t));
                        aligned_count += 1;
                    }
                    rank += 1;
                }
                if aligned_count == 1
                    && let Some((slot, target)) = anchor
                {
                    let cand = target - slot as f64 * pitch;
                    if cand >= lo && cand + span * pitch <= hi {
                        anchored_start = Some(cand);
                    }
                }
            }
            let start = anchored_start.unwrap_or_else(|| {
                (center - span * pitch / 2.0).clamp(lo, (hi - span * pitch).max(lo))
            });
            let mut group_slots = GroupSlots {
                range: [lo, hi],
                count,
                pitch: if self.card_profile == Some(CardGridGeometryProfile::Classic) {
                    self.options.spacing.port_pitch
                } else {
                    measured_pitch
                },
                split: None,
            };
            let title_gap = self.border_title_gap(first.owner, first.side, inner);
            if let Some(gap) = title_gap {
                work.visit(next - cursor)?;
                group_slots = group_slots.beside(
                    gap,
                    indices[cursor..next]
                        .iter()
                        .filter_map(|&i| sites[i].offset.is_none().then_some(sites[i].preferred)),
                );
            }
            let fixed_at = |offset| {
                let at = face_center + offset;
                if at < face_lo || at > face_hi {
                    Err(if on_node {
                        PRECISION
                    } else {
                        LayoutError::Unroutable("fixed grid group port lies outside its face")
                    })
                } else {
                    Ok(at)
                }
            };
            let fixed_count = next - cursor - count;
            let preserve_seat =
                fixed_count > 0 && self.card_profile != Some(CardGridGeometryProfile::Classic);
            let mut free_slots = if preserve_seat && count > 0 {
                let mut fixed = reserve_batch(fixed_count, work)?;
                for &i in &indices[cursor..next] {
                    work.visit(1)?;
                    if let Some(offset) = sites[i].offset {
                        fixed.push(fixed_at(offset)?);
                    }
                }
                Some(ports::FreeSlots::new(
                    [lo, hi],
                    title_gap,
                    fixed,
                    count,
                    measured_pitch,
                    work,
                )?)
            } else {
                None
            };
            let (mut rank, mut last) = (0usize, lo - pitch);
            for (ordinal, &i) in indices[cursor..next].iter().enumerate() {
                work.visit(1)?;
                let site = &mut sites[i];
                let cross = if let Some(offset) = site.offset {
                    fixed_at(offset)?
                } else {
                    let at = if first.owner >= self.hierarchy.node_count {
                        group_slots.at(site.preferred, rank, last)
                    } else {
                        start + rank as f64 * pitch
                    };
                    let at = match &mut free_slots {
                        Some(slots) => slots.seat(at, work)?,
                        None => at,
                    };
                    rank += 1;
                    last = at;
                    at
                };
                site.preserve_seat = preserve_seat;
                let mut along = [bounds.x, bounds.y][axis][usize::from(sign > 0)];
                if let Some(node) = self.graph.nodes.get(first.owner) {
                    let inset = node
                        .contour
                        .inset_at(node.size, first.side, cross - face_center);
                    if inset.is_finite() {
                        along -= sign as f64
                            * inset.clamp(0.0, [body.width, body.height][axis].max(0.0));
                    }
                }
                site.at = if axis == 0 {
                    Point { x: along, y: cross }
                } else {
                    Point { x: cross, y: along }
                };
                // Card marker runways are indexed per terminal. Extending a plain lead for
                // somebody else's marker can make it overshoot a narrow header bypass.
                site.reach = if self.native_cards() {
                    site.marker.length
                } else {
                    reach
                };
                site.lane = FaceLane {
                    ordinal,
                    degree: next - cursor,
                };
            }
            cursor = next;
        }
        Ok(())
    }

    pub(super) fn lead(&self, site: Site, inside: bool) -> LayoutResult<(RoutePoint, Side)> {
        let side = if inside {
            opposite(site.side)
        } else {
            site.side
        };
        let bounds = Bounds::of(rect(self.drawing, site.owner));
        let (axis, sign) = normal(side);
        let face = [bounds.x, bounds.y][axis][usize::from(normal(site.side).1 > 0)];
        let mut at = [site.at.x, site.at.y];
        let sep = self.metrics.separation;
        let clearance = if inside && site.marker.length == 0.0 {
            self.card_profile
                .map_or(sep, |profile| profile.boundary_turn(sep))
        } else {
            sep
        };
        let d = (site.reach + clearance).max(site.runway);
        let next = if sign > 0 {
            (face + clearance).max(at[axis] + d)
        } else {
            (face - clearance).min(at[axis] - d)
        };
        let direction = sign as f64;
        checked_gap(at[axis] * direction, next * direction, d)?;
        at[axis] = next;
        Ok((knot(point(at), side.axis()), side))
    }

    fn align_card_side_exits(
        &self,
        plan: &mut Plan,
        routers: &mut Vec<Option<OrthoRouter>>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let sep = self.metrics.separation;
        for (scope, parts) in plan.scopes.iter().enumerate() {
            work.visit(parts.len() + 1)?;
            for part in parts {
                let (card, exit) = match (part.from.inner, part.to.inner) {
                    (false, true) => (part.from, part.to),
                    (true, false) => (part.to, part.from),
                    _ => continue,
                };
                let (mut terminal, border) = (plan.sites[card.site], plan.sites[exit.site]);
                if terminal.owner >= self.hierarchy.node_count
                    || terminal.lane.degree != 1
                    || terminal.offset.is_some()
                    || terminal.marker.length > 0.0
                    || terminal.runway > 0.0
                    || terminal.side != border.side
                    || terminal.side.axis() != Axis::Horizontal
                    || border
                        .projected_contact
                        .is_none_or(|(site, _)| site != card.site)
                    || (border.at.x - terminal.at.x).abs() > self.metrics.margin()
                    || (border.at.y - terminal.at.y).abs() <= SNAP_EPS
                {
                    continue;
                }
                let [lo, _, hi] = self.seat(terminal.owner, terminal.side, false);
                let y = border.at.y;
                if y < lo + sep || y > hi - sep {
                    continue;
                }
                let body = rect(self.drawing, terminal.owner);
                let node = &self.graph.nodes[terminal.owner];
                let (_, sign) = normal(terminal.side);
                let contour = node
                    .contour
                    .inset_at(node.size, terminal.side, y - body.center().y);
                terminal.at.x = Bounds::of(body).x[usize::from(sign > 0)]
                    - sign as f64 * contour.clamp(0.0, body.width);
                terminal.at.y = y;
                let (a, b) = (self.lead(terminal, false)?.0, self.lead(border, true)?.0);
                if leaves(terminal.side, a, b)
                    && let Some(segment) = OrthoSegment::between(a, b)
                    && self
                        .scope_router(routers, scope, work)?
                        .channel(segment, Some(self.bounds(scope)), work)?
                        .is_some()
                {
                    plan.sites[card.site] = terminal;
                }
            }
        }
        Ok(())
    }

    /// An occluded horizontal Architecture terminal can try an open perpendicular group perimeter.
    fn prefer_terminal_perimeter(
        &self,
        plan: &mut Plan,
        group_sites: &[usize],
        routers: &mut Vec<Option<OrthoRouter>>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let h = self.hierarchy;
        let sep = self.metrics.separation;
        let (mut face_uses, mut changed) = (Vec::new(), false);
        for path in &plan.paths {
            work.visit(1)?;
            let [first, .., last] = path.as_slice() else {
                continue;
            };
            let (first, last) = (
                plan.scopes[first.scope][first.index],
                plan.scopes[last.scope][last.index],
            );
            let terminals = [plan.sites[first.from.site], plan.sites[last.to.site]];
            if terminals[0].scope == terminals[1].scope
                || terminals.iter().any(|s| s.owner >= h.node_count)
            {
                continue;
            }
            for (site, border) in terminals.into_iter().zip([first.to.site, last.from.site]) {
                work.visit(1)?;
                let (portal, scope) = (plan.sites[border], site.scope);
                if scope == h.root()
                    || portal.owner != h.node_count + scope
                    || portal.side != site.side
                    || site.side.axis() != Axis::Horizontal
                    || h.scopes[scope].items.len() < 2
                {
                    continue;
                }
                let frame = self.bounds(scope);
                let bounds = Bounds::of(frame);
                let (lead, _) = self.lead(site, false)?;
                let (_, sign) = normal(site.side);
                let face = bounds.x[usize::from(sign > 0)];
                if (face - lead.x) * sign as f64 <= 0.0 {
                    continue;
                }
                let Some(straight) = OrthoSegment::between(
                    lead,
                    knot(Point { x: face, y: lead.y }, Axis::Horizontal),
                ) else {
                    continue;
                };
                if face_uses.is_empty() {
                    work.charge(self.graph.groups.len())?;
                    face_uses = filled(self.graph.groups.len(), [0usize; 4])?;
                    for &i in group_sites {
                        work.visit(1)?;
                        let s = plan.sites[i];
                        face_uses[s.owner - h.node_count][s.side as usize] += 1;
                    }
                }
                if face_uses[scope][portal.side as usize] < 2
                    || self
                        .scope_router(routers, scope, work)?
                        .channel(straight, Some(frame), work)?
                        .is_some()
                {
                    continue;
                }
                let parent = Bounds::of(self.bounds(portal.scope));
                let nearer = if lead.y <= frame.center().y {
                    Side::Top
                } else {
                    Side::Bottom
                };
                for side in [nearer, opposite(nearer)] {
                    if face_uses[scope][side as usize] != 0
                        || self.border_title_gap(portal.owner, side, true).is_some()
                    {
                        continue;
                    }
                    let [lo, _, hi] = self.seat(portal.owner, side, true);
                    let (_, sign) = normal(side);
                    let y = bounds.y[usize::from(sign > 0)];
                    if !(lo..=hi).contains(&lead.x) || (y - lead.y) * sign as f64 <= sep {
                        continue;
                    }
                    let contact = Point { x: lead.x, y };
                    let Some(perim) = OrthoSegment::between(lead, knot(contact, Axis::Vertical))
                    else {
                        continue;
                    };
                    if self
                        .scope_router(routers, scope, work)?
                        .channel(perim, Some(frame), work)?
                        .is_none()
                    {
                        continue;
                    }
                    let outside = Point {
                        y: y + sign as f64 * sep,
                        ..contact
                    };
                    if !self
                        .scope_router(routers, portal.scope, work)?
                        .area_is_clear(
                            Bounds::between(contact, outside),
                            parent,
                            Some(frame),
                            work,
                        )?
                    {
                        continue;
                    }
                    let portal = &mut plan.sites[border];
                    face_uses[scope][portal.side as usize] -= 1;
                    face_uses[scope][side as usize] += 1;
                    portal.side = side;
                    portal.preferred = lead.x;
                    portal.tie_preferred = lead.x;
                    changed = true;
                    break;
                }
            }
        }
        Ok(changed)
    }
}

fn snap_collinear_sites(
    ctx: &Routing<'_>,
    sites: &mut [Site],
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    let fits = |site: Site, cand: f64| {
        let trans = 1 - normal(site.side).0;
        let (body, scope) = (
            Bounds::of(rect(ctx.drawing, site.owner)),
            Bounds::of(ctx.bounds(site.scope)),
        );
        let ([flo, fhi], [slo, shi]) = ([body.x, body.y][trans], [scope.x, scope.y][trans]);
        cand >= flo.max(slo) && cand <= fhi.min(shi)
    };
    for axis in [Axis::Vertical, Axis::Horizontal] {
        let mut indices = reserve_batch(sites.len(), work)?;
        for (i, s) in sites.iter().enumerate() {
            work.visit(1)?;
            if s.side.axis() == axis && s.contact != Contact::JunctionCenter {
                indices.push(i);
            }
        }
        if indices.len() < 2 {
            continue;
        }
        work.charge_sort(indices.len())?;
        indices.sort_unstable_by(|&a, &b| {
            cross(sites[a].side, sites[a].at)
                .total_cmp(&cross(sites[b].side, sites[b].at))
                .then(a.cmp(&b))
        });
        let mut anchor = cross(sites[indices[0]].side, sites[indices[0]].at);
        for &i in &indices[1..] {
            work.visit(1)?;
            let v = cross(sites[i].side, sites[i].at);
            if !sites[i].preserve_seat && (v - anchor).abs() <= SNAP_EPS && fits(sites[i], anchor) {
                if axis == Axis::Vertical {
                    sites[i].at.x = anchor;
                } else {
                    sites[i].at.y = anchor;
                }
            } else {
                anchor = v;
            }
        }
    }
    Ok(())
}

fn adapt_auto_titles(
    graph: &Graph,
    sites: &[Site],
    indices: &[usize],
    [inset, clear]: [f64; 2],
    options: &Options,
    drawing: &mut LayoutOutput,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    work.visit(indices.len())?;
    let mut top_faces = indices
        .chunk_by(|&a, &b| (sites[a].owner, sites[a].side) == (sites[b].owner, sites[b].side))
        .filter(|face| sites[face[0]].side == Side::Top)
        .peekable();
    for (group_id, (spec, geom)) in graph.groups.iter().zip(&mut drawing.groups).enumerate() {
        work.visit(1)?;
        let owner = graph.nodes.len() + group_id;
        let face = top_faces
            .next_if(|f| sites[f[0]].owner == owner)
            .unwrap_or_default();
        let (Some(title), Some(current)) = (spec.title, geom.title_center) else {
            continue;
        };
        if spec.title_position != TitlePosition::TopAuto {
            continue;
        }
        let left = geom.rect.x + inset + title.width / 2.0;
        let right = (geom.rect.x + geom.rect.width - inset - title.width / 2.0).max(left);
        let candidates = [left, right, geom.rect.center().x.clamp(left, right)];
        let (x0, x1) = (geom.rect.x, geom.rect.x + geom.rect.width);
        let inset = options
            .spacing
            .corner_clearance
            .max(clear)
            .min((x1 - x0) / 2.0);
        work.visit(face.len())?;
        let slots = GroupSlots {
            range: [x0 + inset, x1 - inset],
            count: face.iter().filter(|&&i| sites[i].offset.is_none()).count(),
            pitch: options.spacing.port_pitch,
            split: None,
        };
        let seats = if face.iter().any(|&i| sites[i].straight) {
            let pref = || {
                face.iter()
                    .filter_map(|&i| sites[i].offset.is_none().then_some(sites[i].preferred))
            };
            work.visit(face.len() * candidates.len())?;
            Some(candidates.map(|x| {
                let start = x - title.width / 2.0;
                slots.beside((start - clear, start + title.width + clear), pref())
            }))
        } else {
            None
        };
        let (mut scores, mut natural, mut last, mut rank) = (
            [(0usize, 0usize, 0.0_f64); 3],
            slots.range[0],
            [slots.range[0]; 3],
            0,
        );
        let (half, face_center) = (title.width / 2.0 + clear, geom.rect.center().x);
        for &i in face {
            work.visit(1)?;
            let s = sites[i];
            let at = s.offset.map_or_else(
                || {
                    natural = slots.at(s.preferred, rank, natural);
                    natural
                },
                |off| face_center + off,
            );
            for (idx, (detours, hits, shift)) in scores.iter_mut().enumerate() {
                if let Some(seats) = seats
                    && s.offset.is_none()
                {
                    last[idx] = seats[idx].at(s.preferred, rank, last[idx]);
                    let blocked = (s.preferred - candidates[idx]).abs() + SNAP_EPS < half;
                    *detours += usize::from(
                        s.straight && (blocked || (last[idx] - s.preferred).abs() > SNAP_EPS),
                    );
                }
                let shortfall = half - (at - candidates[idx]).abs();
                if shortfall > 0.0 {
                    *hits += 1;
                    *shift += shortfall;
                }
            }
            rank += usize::from(s.offset.is_none());
        }
        let best = candidates
            .into_iter()
            .zip(scores)
            .min_by(|(_, a), (_, b)| {
                a.0.cmp(&b.0)
                    .then(a.1.cmp(&b.1))
                    .then_with(|| a.2.total_cmp(&b.2))
            })
            .expect("three title anchors")
            .0;
        geom.title_center = Some(Point { x: best, ..current });
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare(
    graph: &Graph,
    hierarchy: &Hierarchy,
    metrics: Metrics,
    options: &Options,
    drawing: &mut LayoutOutput,
    card_profile: Option<CardGridGeometryProfile>,
    plan: &mut Plan,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<OrthoRouter>>> {
    let card_grid = card_profile.is_some();
    let native_cards = card_profile.is_some_and(CardGridGeometryProfile::is_native);
    let boundary_channels = card_grid && !graph.groups.is_empty();
    let architecture_channels = !card_grid;
    let mut indices = site_order(&plan.sites, work)?;
    let mut group_start = 0;
    let adapt_titles = options.group_policy.adaptive_title_clearance && {
        work.visit(graph.groups.len())?;
        graph
            .groups
            .iter()
            .any(|g| g.title_position == TitlePosition::TopAuto && g.title.is_some())
    };
    if adapt_titles || boundary_channels || architecture_channels {
        work.visit(indices.len().max(1).ilog2() as usize + 1)?;
        group_start = indices.partition_point(|&i| plan.sites[i].owner < hierarchy.node_count);
        Routing {
            graph,
            hierarchy,
            drawing,
            metrics,
            options,
            card_profile,
        }
        .ports(
            &mut indices[..group_start],
            &mut plan.sites,
            card_grid,
            work,
        )?;
        if boundary_channels {
            let groups = &mut indices[group_start..];
            let mut changed = false;
            for &i in groups.iter() {
                work.visit(1)?;
                let site = plan.sites[i];
                if let Some((terminal, [lo, hi])) = site.projected_contact
                    && lo <= hi
                {
                    let pref = cross(site.side, plan.sites[terminal].at).clamp(lo, hi);
                    changed |= pref != site.preferred;
                    plan.sites[i].preferred = pref;
                }
            }
            if changed {
                sort_sites(&plan.sites, groups, work)?;
            }
        }
    }
    if adapt_titles {
        plan.mark_straight_entries(hierarchy.node_count, work)?;
        let inset = if native_cards {
            crate::card_grid::TITLE_INSET
        } else if card_grid {
            metrics.margin()
        } else {
            metrics.title_inset()
        };
        adapt_auto_titles(
            graph,
            &plan.sites,
            &indices[group_start..],
            [inset, metrics.separation],
            options,
            drawing,
            work,
        )?;
    }
    let ctx = Routing {
        graph,
        hierarchy,
        drawing,
        metrics,
        options,
        card_profile,
    };
    let mut scope_routers = Vec::new();
    if architecture_channels
        && group_start < indices.len()
        && ctx.prefer_terminal_perimeter(plan, &indices[group_start..], &mut scope_routers, work)?
    {
        sort_sites(&plan.sites, &mut indices[group_start..], work)?;
    }
    ctx.ports(
        &mut indices[group_start..],
        &mut plan.sites,
        card_grid,
        work,
    )?;
    if native_cards && boundary_channels {
        ctx.align_card_side_exits(plan, &mut scope_routers, work)?;
    }
    snap_collinear_sites(&ctx, &mut plan.sites, work)?;
    Ok(scope_routers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;
    use crate::grid::route::tests::grid_node;

    #[test]
    fn node_and_group_fixed_seats_are_reserved_before_free_ports() {
        let graph = Graph {
            nodes: vec![grid_node(0, 100.0, 120.0)],
            groups: vec![GroupSpec::new(0)],
            ..Default::default()
        };
        let options = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let hierarchy = Hierarchy::new(&graph, &mut work).unwrap();
        let body = Rect {
            width: 100.0,
            height: 120.0,
            ..Rect::default()
        };
        let drawing = LayoutOutput {
            geometry: crate::LayoutGeometry {
                nodes: vec![body],
                groups: vec![crate::GroupGeometry {
                    effective_padding: Default::default(),
                    parent: None,
                    rect: Rect { x: 150.0, ..body },
                    title_center: None,
                    title_struck: false,
                    effective_direction: graph.direction,
                }],
                bounds: Size {
                    width: 300.0,
                    height: 120.0,
                },
                ..Default::default()
            },
            ..Default::default()
        };
        for profile in [None, Some(CardGridGeometryProfile::Native)] {
            let ctx = Routing {
                graph: &graph,
                hierarchy: &hierarchy,
                drawing: &drawing,
                metrics: Metrics::new(&options),
                options: &options,
                card_profile: profile,
            };
            for owner in [0, 1] {
                for fixed_first in [true, false] {
                    let free = Site {
                        port_width: 40.0,
                        ..Site::new(owner, Side::Right, 60.0, 60.0, hierarchy.root())
                    };
                    let fixed = Site {
                        offset: Some(0.0),
                        ..free
                    };
                    let mut sites = if fixed_first {
                        [fixed, free]
                    } else {
                        [free, fixed]
                    };
                    ctx.ports(&mut [0, 1], &mut sites, profile.is_some(), &mut work)
                        .unwrap();
                    let (fixed, free) = if fixed_first {
                        (sites[0], sites[1])
                    } else {
                        (sites[1], sites[0])
                    };
                    assert_eq!(fixed.at.y, 60.0);
                    let distance = (free.at.y - fixed.at.y).abs();
                    assert!(distance >= 40.0, "{distance}");
                }
            }
        }
    }

    #[test]
    fn site_order_admits_its_full_batch_before_provisioning_indices() {
        struct DenyBatch(u64);
        impl WorkControl for DenyBatch {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }
            fn charge(&mut self, units: u64) -> Result<(), WorkError> {
                assert_eq!(units, self.0);
                Err(WorkError::Interrupted)
            }
        }

        let sites = [Site::new(0, Side::Right, 0.0, 0.0, 0); 16];
        assert_eq!(
            site_order(&sites, &mut Work::new(&mut DenyBatch(sites.len() as u64))),
            Err(WorkError::Interrupted.into()),
        );
        assert_eq!(
            reserve_batch::<usize>(
                isize::MAX as usize / size_of::<usize>(),
                &mut Work::new(&mut DenyBatch(
                    (isize::MAX as usize / size_of::<usize>()) as u64
                ))
            ),
            Err(WorkError::Interrupted.into()),
        );
        assert_eq!(
            reserve_batch::<usize>(usize::MAX, &mut Work::new(&mut DenyBatch(u64::MAX))),
            Err(WorkError::ArithmeticOverflow.into()),
        );
    }

    #[test]
    fn snap_collinear_sites_preserves_owning_face_and_scope_bounds() {
        let graph = Graph {
            nodes: vec![
                NodeSpec::new(
                    Size {
                        width: 40.0,
                        height: 20.0,
                    },
                    0,
                ),
                NodeSpec::new(
                    Size {
                        width: 40.0,
                        height: 20.0,
                    },
                    1,
                ),
            ],
            ..Graph::default()
        };
        let options = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let hierarchy = Hierarchy::new(&graph, &mut work).unwrap();
        let metrics = Metrics::new(&options);
        let drawing = LayoutOutput {
            geometry: crate::LayoutGeometry {
                nodes: vec![
                    Rect {
                        x: 60.0,
                        y: 0.0,
                        width: 40.0,
                        height: 20.0,
                    },
                    Rect {
                        x: 100.0,
                        y: 60.0,
                        width: 40.0,
                        height: 20.0,
                    },
                ],
                bounds: Size {
                    width: 200.0,
                    height: 120.0,
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let context = Routing {
            graph: &graph,
            hierarchy: &hierarchy,
            drawing: &drawing,
            metrics,
            options: &options,
            card_profile: None,
        };
        let make_site = |owner: usize, side: Side, at: Point| {
            let mut s = Site::new(owner, side, cross(side, at), cross(side, at), 0);
            s.at = at;
            s
        };
        let mut sites = [
            make_site(
                0,
                Side::Bottom,
                Point {
                    x: 100.0 - 5e-10,
                    y: 20.0,
                },
            ),
            make_site(1, Side::Top, Point { x: 100.0, y: 60.0 }),
            make_site(
                1,
                Side::Top,
                Point {
                    x: 100.0 + 4e-10,
                    y: 60.0,
                },
            ),
        ];
        snap_collinear_sites(&context, &mut sites, &mut work).unwrap();
        assert_eq!(sites[1].at.x, 100.0, "must not snap outside owning face");
        assert_eq!(
            sites[2].at.x, 100.0,
            "in-bounds neighbor should still snap cleanly to the valid anchor"
        );
    }
}
