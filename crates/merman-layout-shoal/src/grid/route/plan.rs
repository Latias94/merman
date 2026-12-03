//! Plan edge occurrences, local legs, and their order within scopes.

use super::*;

#[derive(Clone, Copy)]
pub(super) struct End {
    pub(super) site: usize,
    pub(super) inner: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Part {
    pub(super) edge: usize,
    pub(super) from: End,
    pub(super) to: End,
    pub(super) labels: [Option<Size>; 3],
    pub(super) card_skip: Option<CardSkip>,
    pub(super) loop_tier: usize,
    pub(super) loop_runway: f64,
}

impl Part {
    pub(super) fn plain(edge: usize, from: End, to: End) -> Self {
        Self {
            edge,
            from,
            to,
            labels: [None; 3],
            card_skip: None,
            loop_tier: 0,
            loop_runway: 0.0,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Slot {
    pub(super) scope: usize,
    pub(super) index: usize,
}

pub(super) struct Plan {
    pub(super) sites: Vec<Site>,
    pub(super) scopes: Vec<Vec<Part>>,
    pub(super) paths: Vec<Vec<Slot>>,
    pub(super) junction_wires: Vec<(EdgeId, [Option<Slot>; 2])>,
    pub(super) track_spacing: f64,
}

#[derive(Clone, Copy)]
struct BorderEdge {
    ends: [usize; 2],
    ports: usize,
}

/// Spend the border ports once in input order, independently of the route candidate's order.
pub(crate) struct BorderPlan {
    edges: Vec<BorderEdge>,
    pub(super) truncated: Vec<TruncatedRoute>,
}

impl BorderPlan {
    pub(crate) fn new(
        hierarchy: &Hierarchy,
        projections: &[Projection],
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let mut edges = reserve_batch(projections.len(), work)?;
        let mut truncated = Vec::new();
        let mut left = options.caps.max_border_ports;
        for (edge, projection) in projections.iter().enumerate() {
            work.visit(1)?;
            let scope = projection.scope;
            let scope_item = hierarchy.node_count + scope;
            let transit = |item: usize| {
                if item == scope_item {
                    0
                } else {
                    hierarchy.scopes[hierarchy.parent[item]].depth - hierarchy.scopes[scope].depth
                }
            };
            let mut ends = projection.ends;
            let needed = transit(ends[0])
                .checked_add(transit(ends[1]))
                .ok_or(WorkError::ArithmeticOverflow)?;
            let ports = if needed <= left {
                left -= needed;
                needed
            } else {
                for (end, item) in ends.iter_mut().zip(projection.items) {
                    *end = item.unwrap_or(*end);
                }
                push(
                    &mut truncated,
                    TruncatedRoute {
                        edge: EdgeId(edge as u32),
                        source: hierarchy.endpoint(ends[0]),
                        target: hierarchy.endpoint(ends[1]),
                    },
                )?;
                0
            };
            edges.push(BorderEdge { ends, ports });
        }
        Ok(Self { edges, truncated })
    }
}

fn side_toward(from: Rect, to: Point, preferred: Side) -> Side {
    let [dx, dy] = [to.x - from.center().x, to.y - from.center().y];
    let clearance = [from.width * 0.5, from.height * 0.5];
    let (axis, sign) = normal(preferred);
    if [dx, dy][axis] * sign as f64 >= clearance[axis] {
        return preferred;
    }
    if dx.abs() - clearance[0] >= dy.abs() - clearance[1] {
        if dx >= 0.0 { Side::Right } else { Side::Left }
    } else if dy >= 0.0 {
        Side::Bottom
    } else {
        Side::Top
    }
}

fn anchor(graph: &Graph, drawing: &LayoutOutput, item: usize) -> Point {
    let body = rect(drawing, item);
    let y = graph
        .nodes
        .get(item)
        .and_then(|n| n.anchor_y)
        .map_or(body.center().y, |o| body.y + o);
    Point {
        x: body.center().x,
        y,
    }
}

impl Plan {
    fn new(ctx: &Routing<'_>, work: &mut Work<'_>) -> LayoutResult<Self> {
        let (scopes, edges) = (ctx.hierarchy.scopes.len(), ctx.graph.edges.len());
        let mut scope_parts = reserve_batch(scopes, work)?;
        scope_parts.resize_with(scopes, Vec::new);
        let mut paths = reserve_batch(edges, work)?;
        paths.resize_with(edges, Vec::new);
        Ok(Self {
            sites: Vec::new(),
            scopes: scope_parts,
            paths,
            junction_wires: Vec::new(),
            track_spacing: track_spacing(ctx.options),
        })
    }

    fn site(&mut self, site: Site, inner: bool) -> LayoutResult<End> {
        let id = self.sites.len();
        push(&mut self.sites, site)?;
        Ok(End { site: id, inner })
    }

    fn leg(&mut self, scope: usize, part: Part) -> LayoutResult<Slot> {
        let index = self.scopes[scope].len();
        push(&mut self.scopes[scope], part)?;
        Ok(Slot { scope, index })
    }

    fn edge(
        &mut self,
        ctx: &Routing<'_>,
        (projection, sides): ProjectedPorts,
        border: BorderEdge,
        edge: usize,
        gutters: &Gutters<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let spec = &ctx.graph.edges[edge];
        let h = ctx.hierarchy;
        let scope = projection.scope;
        let card_grid = matches!(gutters, Gutters::CardGrid { .. });
        let scope_item = h.node_count + scope;
        let BorderEdge { ends, ports } = border;
        let steps_capacity = ports.checked_add(1).ok_or(WorkError::ArithmeticOverflow)?;
        let mut steps = reserve_batch(steps_capacity, work)?;
        let hints = [spec.source_port, spec.target_port];
        let markers = [spec.start_marker, spec.end_marker];
        let runways = measured_runways(spec, ctx.card_profile);
        let widths = spec.port_widths();
        let mut terminals = [End {
            site: 0,
            inner: false,
        }; 2];
        let anchors = ends.map(|item| anchor(ctx.graph, ctx.drawing, item));
        let group_ports = match gutters {
            Gutters::Architecture(_, ports) => ports.get(edge).copied().unwrap_or_default(),
            Gutters::CardGrid { .. } => [None; 2],
        };
        let mut wires = [None; 2];
        for (end, (&item, &side)) in ends.iter().zip(&sides).enumerate() {
            work.visit(1)?;
            let from_bounds = Bounds::of(rect(ctx.drawing, item));
            let [from, other] = [anchors[end], anchors[1 - end]];
            let inner = item == scope_item;
            let group_port = group_ports[end].filter(|_| item == projection.ends[end]);
            let child = group_port.map(|p| anchor(ctx.graph, ctx.drawing, p.node().0 as usize));
            let offset = match hints[end] {
                PortSideHint::FixedOffset { offset, .. } if item == projection.ends[end] => {
                    Some(offset)
                }
                _ => None,
            };
            let (axis, sign) = normal(side);
            let band = [from_bounds.x, from_bounds.y][1 - axis];
            let target_cross = cross(side, other);
            let aligned_dist = if !inner && item < h.node_count && sides[1 - end] == opposite(side)
            {
                let delta = [other.x - from.x, other.y - from.y][axis] * sign as f64;
                let aligned = (target_cross - cross(side, from)).abs() <= 1.0;
                let same_band = card_grid
                    && h.parent[item] != scope
                    && (band[0]..=band[1]).contains(&target_cross);
                ((aligned || same_band) && delta > 0.0).then_some(delta)
            } else {
                None
            };
            let mut site = Site::new(
                item,
                side,
                cross(side, child.unwrap_or(other)),
                target_cross,
                if inner { scope } else { h.parent[item] },
            );
            site.offset = offset;
            site.inner = inner;
            site.marker = markers[end];
            site.runway = runways[end];
            site.port_width = widths[end];
            site.aligned_dist = aligned_dist;
            site.target_depth = ([from.x - other.x, from.y - other.y][axis]).abs();
            if matches!(group_port, Some(GroupPortAnchor::Junction(_))) {
                site.contact = Contact::WiredGroup;
            }
            terminals[end] = self.site(site, inner)?;
            if let (Some(GroupPortAnchor::Junction(node)), Some(center)) = (group_port, child) {
                let group = item - h.node_count;
                let jsite = Site {
                    owner: node.0 as usize,
                    offset: None,
                    inner: false,
                    marker: MarkerMetrics::default(),
                    runway: 0.0,
                    port_width: 0.0,
                    at: center,
                    scope: group,
                    contact: Contact::JunctionCenter,
                    ..self.sites[terminals[end].site]
                };
                let junction = self.site(jsite, false)?;
                let boundary = End {
                    inner: true,
                    ..terminals[end]
                };
                let (from, to) = if end == 0 {
                    (junction, boundary)
                } else {
                    (boundary, junction)
                };
                wires[end] = Some(self.leg(group, Part::plain(edge, from, to))?);
            }
        }
        if wires.iter().any(Option::is_some) {
            push(&mut self.junction_wires, (EdgeId(edge as u32), wires))?;
        }
        let mut incoming = 0;
        let mut contacts = terminals;
        for (end, (&item, &terminal_side)) in ends.iter().zip(&sides).enumerate() {
            let from_bounds = Bounds::of(rect(ctx.drawing, item));
            let [from, other] = [anchors[end], anchors[1 - end]];
            let mut terminal = terminals[end];
            let card_terminal = (card_grid && item < h.node_count).then_some(terminal.site);
            let mut owner = if terminal.inner {
                scope
            } else {
                h.parent[item]
            };
            if end == 1 {
                incoming = steps.len();
            }
            while owner != scope {
                work.visit(1)?;
                let group = h.node_count + owner;
                let group_rect = rect(ctx.drawing, group);
                let side = side_toward(group_rect, other, terminal_side);
                let (mut projected_contact, mut cross_band) = (None, false);
                let preferred = if terminal_side.axis() != side.axis() {
                    let (t_axis, t_sign) = normal(terminal_side);
                    [from_bounds.x, from_bounds.y][t_axis][usize::from(t_sign > 0)]
                        + t_sign as f64
                            * ctx.metrics.terminal_lead(markers[end].length, runways[end])
                } else if card_terminal.is_some() && side == terminal_side {
                    let trans = 1 - normal(side).0;
                    let band = [from_bounds.x, from_bounds.y][trans];
                    let target_cross = cross(side, other);
                    if !(band[0]..=band[1]).contains(&target_cross)
                        && let [first, .., last] = gutters.tracks(owner)[trans]
                        && *first <= *last
                        && {
                            let clamped = target_cross.clamp(*first, *last);
                            (target_cross < band[0] && clamped <= band[0])
                                || (target_cross > band[1] && clamped >= band[1])
                        }
                        && (sides[0] == opposite(sides[1])
                            || (*first..=*last).contains(&target_cross))
                    {
                        cross_band = true;
                        let peer = ends[1 - end];
                        if peer < h.node_count
                            && !terminals[1 - end].inner
                            && h.parent[peer] == scope
                        {
                            projected_contact = Some((terminals[1 - end].site, [*first, *last]));
                            target_cross.clamp(*first, *last)
                        } else {
                            let [o_lo, o_hi] =
                                [Bounds::of(group_rect).x, Bounds::of(group_rect).y][trans];
                            let overlaps = projection.items[1 - end].is_some_and(|peer_top| {
                                peer_top >= h.node_count && {
                                    let pb = Bounds::of(rect(ctx.drawing, peer_top));
                                    let [p_lo, p_hi] = [pb.x, pb.y][trans];
                                    o_lo < p_hi && p_lo < o_hi
                                }
                            });
                            if overlaps {
                                cross(side, from).midpoint(target_cross)
                            } else {
                                target_cross
                            }
                            .clamp(*first, *last)
                        }
                    } else {
                        projected_contact =
                            card_terminal.map(|t| (t, [f64::NEG_INFINITY, f64::INFINITY]));
                        cross(side, from)
                    }
                } else {
                    cross(side, from)
                };
                let mut border =
                    Site::new(group, side, preferred, cross(side, other), h.parent[group]);
                border.inner = true;
                border.projected_contact = projected_contact;
                border.cross_band = cross_band;
                let outer = self.site(border, true)?;
                let (from, to) = if end == 0 {
                    (terminal, outer)
                } else {
                    (outer, terminal)
                };
                steps.push(self.leg(owner, Part::plain(edge, from, to))?);
                terminal = End {
                    inner: false,
                    ..outer
                };
                owner = h.parent[group];
            }
            contacts[end] = terminal;
        }
        let [from, to] = contacts;
        let card_skip = if card_grid && !from.inner && !to.inner {
            let ends = contacts.map(|e| {
                (
                    rect(ctx.drawing, self.sites[e.site].owner),
                    self.sites[e.site].side,
                )
            });
            CardSkip::between(ends, gutters.tracks(scope), work)?
        } else {
            None
        };
        if ctx.card_profile == Some(CardGridGeometryProfile::Classic)
            && let Some(dir) = card_skip.and_then(CardSkip::classic_perimeter_direction)
        {
            for end in contacts {
                self.sites[end.site].perimeter_nudge = Some(dir);
            }
        }
        steps.push(self.leg(
            scope,
            Part {
                edge,
                from,
                to,
                labels: [spec.label, spec.start_label, spec.end_label],
                card_skip,
                loop_tier: 0,
                loop_runway: 0.0,
            },
        )?);
        steps[incoming..].reverse();
        self.paths[edge] = steps;
        Ok(())
    }

    fn order_card_skip_ports(&mut self, work: &mut Work<'_>) -> LayoutResult<()> {
        for parts in &self.scopes {
            work.visit(parts.len() + 1)?;
            if !parts.iter().any(|part| part.card_skip.is_some()) {
                continue;
            }
            let mut traffic = [0usize; 4];
            for part in parts {
                work.visit(1)?;
                for end in [part.from, part.to].into_iter().filter(|end| end.inner) {
                    traffic[self.sites[end.site].side as usize] += 1;
                }
            }
            for part in parts {
                work.visit(1)?;
                if let Some(skip) = part.card_skip {
                    let faces = if self.sites[part.from.site].side.axis() == Axis::Horizontal {
                        [Side::Top, Side::Bottom]
                    } else {
                        [Side::Left, Side::Right]
                    };
                    // Seat the long edge outside the short branches on the side with fewer
                    // border continuations. Both ends need to agree before choosing their lanes.
                    if let Some(dir) =
                        skip.perimeter_direction(faces.map(|side| traffic[side as usize]))
                    {
                        for end in [part.from, part.to] {
                            self.sites[end.site].perimeter_nudge = Some(dir);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn tier_loops(
        &mut self,
        node_count: usize,
        classic_cards: bool,
        metrics: Metrics,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let mut loops = Vec::new();
        for parts in &mut self.scopes {
            loops.clear();
            for (index, part) in parts.iter().enumerate() {
                work.visit(1)?;
                let [a, b] = [self.sites[part.from.site], self.sites[part.to.site]];
                if a.owner == b.owner
                    && a.side == b.side
                    && !part.from.inner
                    && !part.to.inner
                    && (!classic_cards || a.owner < node_count)
                {
                    push(&mut loops, ((a.owner, a.side as u8), part.edge, index))?;
                }
            }
            work.charge_sort(loops.len())?;
            loops.sort_unstable();
            for cluster in loops
                .chunk_by(|a, b| a.0 == b.0)
                .filter(|cluster| cluster.len() > 1)
            {
                let mut runway = 0.0_f64;
                for &(_, _, index) in cluster {
                    work.visit(1)?;
                    let part = parts[index];
                    for end in [part.from, part.to] {
                        let site = self.sites[end.site];
                        runway = runway.max(metrics.terminal_lead(site.reach, site.runway));
                    }
                }
                for (tier, &(_, _, index)) in cluster.iter().enumerate() {
                    work.visit(1)?;
                    parts[index].loop_tier = tier;
                    parts[index].loop_runway = runway;
                }
            }
        }
        Ok(())
    }

    pub(super) fn mark_straight_entries(
        &mut self,
        node_count: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let part = |slot: &Slot| self.scopes[slot.scope][slot.index];
        let dir = |s: Site, e: End| normal(s.side).1 * if e.inner { -1 } else { 1 };
        'paths: for path in &self.paths {
            work.visit(1)?;
            let [first, .., last] = path.as_slice() else {
                continue;
            };
            let (from, to) = (
                self.sites[part(first).from.site],
                self.sites[part(last).to.site],
            );
            let sign = normal(from.side).1;
            if from.owner >= node_count
                || to.owner >= node_count
                || from.side.axis() != Axis::Vertical
                || to.side != opposite(from.side)
                || (from.at.x - to.at.x).abs() > SNAP_EPS
                || (to.at.y - from.at.y) * sign as f64 <= 0.0
            {
                continue;
            }
            for slot in path {
                work.visit(1)?;
                let p = part(slot);
                for (end, s) in [(p.from, sign), (p.to, -sign)] {
                    let site = self.sites[end.site];
                    if site.side.axis() != Axis::Vertical
                        || dir(site, end) != s
                        || (site.owner >= node_count
                            && (site.preferred - from.at.x).abs() > SNAP_EPS)
                    {
                        continue 'paths;
                    }
                }
            }
            for slot in path {
                work.visit(1)?;
                let p = part(slot);
                for end in [p.from, p.to] {
                    let site = &mut self.sites[end.site];
                    if site.owner >= node_count && site.side == Side::Top {
                        site.straight = true;
                    }
                }
            }
        }
        Ok(())
    }
}

impl Plan {
    pub(super) fn build(
        ctx: &Routing<'_>,
        edges: &[ProjectedPorts],
        borders: &BorderPlan,
        gutters: &Gutters<'_>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let order = match gutters {
            Gutters::CardGrid { edge_order, .. } => *edge_order,
            Gutters::Architecture(..) => &[],
        };
        let mut plan = Self::new(ctx, work)?;
        for (slot, _) in edges.iter().enumerate() {
            work.visit(1)?;
            let edge = order.get(slot).copied().unwrap_or(slot);
            plan.edge(ctx, edges[edge], borders.edges[edge], edge, gutters, work)?;
        }
        if ctx.native_cards() {
            plan.order_card_skip_ports(work)?;
        }
        Ok(plan)
    }
}

/// Give branches sharing a fan face the gutter in order of transverse distance, while
/// retaining their original slots among unrelated routes in the scope.
pub(super) fn fan_order(
    parts: &[Part],
    sites: &[Site],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<usize>> {
    let mut fans = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        work.visit(1)?;
        let a = sites[part.from.site];
        let b = sites[part.to.site];
        if a.side != opposite(b.side) || a.lane.degree == b.lane.degree {
            continue;
        }
        let [hub, branch] = if a.lane.degree > b.lane.degree {
            [a, b]
        } else {
            [b, a]
        };
        if hub.lane.degree >= 3 && !hub.inner && !branch.inner {
            let distance = (cross(hub.side, hub.at) - cross(hub.side, branch.at)).abs();
            push(&mut fans, ((hub.owner, hub.side as u8), index, distance))?;
        }
    }
    if fans.len() < 2 {
        return Ok(Vec::new());
    }
    work.charge_sort(fans.len())?;
    fans.sort_unstable_by_key(|&(key, index, _)| (key, index));
    work.charge(parts.len())?;
    let mut order = reserved(parts.len())?;
    order.extend(0..parts.len());
    let mut slots = Vec::new();
    let mut start = 0;
    while start < fans.len() {
        let key = fans[start].0;
        let mut end = start;
        slots.clear();
        while let Some(&(face, index, _)) = fans.get(end) {
            work.visit(1)?;
            if face != key {
                break;
            }
            push(&mut slots, index)?;
            end += 1;
        }
        work.charge_sort(end - start)?;
        fans[start..end].sort_unstable_by(|a, b| a.2.total_cmp(&b.2).then(a.1.cmp(&b.1)));
        work.visit(slots.len())?;
        for (&slot, &(_, index, _)) in slots.iter().zip(&fans[start..end]) {
            order[slot] = index;
        }
        start = end;
    }
    Ok(order)
}

pub(super) fn caption_corridors(
    plan: &Plan,
    node_count: usize,
    metrics: Metrics,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<[Option<f64>; 4]>> {
    work.charge(node_count)?;
    let mut corridors = filled(node_count, [None::<f64>; 4])?;
    for part in plan.scopes.iter().flatten() {
        work.visit(1)?;
        let Some(label) = part.labels[0] else {
            continue;
        };
        let [a, b] = [plan.sites[part.from.site], plan.sites[part.to.site]];
        if a.owner >= node_count
            || b.owner >= node_count
            || a.side != opposite(b.side)
            || cross(a.side, a.at) != cross(a.side, b.at)
        {
            continue;
        }
        for [leaf, hub] in [[a, b], [b, a]] {
            if hub.lane.degree >= 3 && leaf.lane.degree == 1 {
                let (axis, sign) = normal(leaf.side);
                let needed = [leaf.at.x, leaf.at.y][axis] * sign as f64
                    + metrics.fan_caption_run([label.width, label.height][axis]);
                let slot = &mut corridors[hub.owner][hub.side as usize];
                *slot = Some(slot.map_or(needed, |old| old.max(needed)));
            }
        }
    }
    Ok(corridors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;

    #[test]
    fn route_plan_checks_and_admits_step_capacity_before_building_sites() {
        struct Denied;
        impl WorkControl for Denied {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }
            fn charge(&mut self, _: usize) -> Result<(), WorkError> {
                Err(WorkError::Interrupted)
            }
        }

        let graph = Graph {
            nodes: vec![NodeSpec::new(Size::default(), 0)],
            edges: vec![crate::EdgeSpec::new(NodeId(0).into(), NodeId(0).into())],
            ..Default::default()
        };
        let options = Options::default();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let hierarchy = Hierarchy::new(&graph, &mut work).unwrap();
        let projection = hierarchy.project([NodeId(0).into(); 2], &mut work).unwrap();
        let ctx = Routing {
            graph: &graph,
            hierarchy: &hierarchy,
            drawing: &LayoutOutput::default(),
            metrics: Metrics::new(&options),
            options: &options,
            card_profile: None,
        };
        let mut plan = Plan::new(&ctx, &mut work).unwrap();
        let mut denied = Denied;
        let mut work = Work::new(&mut denied);
        for (ports, error) in [
            (usize::MAX, WorkError::ArithmeticOverflow),
            (0, WorkError::Interrupted),
        ] {
            assert_eq!(
                plan.edge(
                    &ctx,
                    (projection, [Side::Right; 2]),
                    BorderEdge {
                        ends: projection.ends,
                        ports
                    },
                    0,
                    &Gutters::Architecture(&[Vec::new(), Vec::new()], &[]),
                    &mut work
                ),
                Err(error.into()),
            );
            assert!(plan.sites.is_empty());
            assert!(plan.paths[0].is_empty());
        }
    }
}
