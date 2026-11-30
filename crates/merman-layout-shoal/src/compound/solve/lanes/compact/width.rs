//! Reclaim one unused apron margin from an already routed width fallback.

use super::hierarchy::LaneMembership;
use crate::geom::Bounds;
use crate::work::{LayoutResult, Work, filled, push};
use crate::{
    Axis, Endpoint, Graph, LayoutError, LayoutOutput, MIN_MARKER_LEAD, MarkerMetrics, Options,
    Point, PortSideHint, RoutePoint, Side, Spacing, WidthPolicy, WorkError,
};

pub(super) fn runway(distance: f64, spacing: &Spacing) -> LayoutResult<f64> {
    finite(distance.max(MIN_MARKER_LEAD) + spacing.edge * 0.5)
}

pub(super) fn apron_padding(lead: f64, spacing: &Spacing) -> LayoutResult<f64> {
    finite(runway(lead, spacing)? + spacing.edge.max(1.0))
}

fn finite(value: f64) -> LayoutResult<f64> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(WorkError::ArithmeticOverflow.into())
    }
}

fn point(RoutePoint { x, y, .. }: RoutePoint) -> Point {
    Point { x, y }
}

struct Cut {
    group: usize,
    between: f64,
    width: f64,
}

impl Cut {
    fn x(&self, x: f64) -> f64 {
        if x > self.between { x - self.width } else { x }
    }
}

fn reclaimable_padding(
    graph: &Graph,
    membership: &LaneMembership,
    drawing: &LayoutOutput,
    spacing: &Spacing,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<[f64; 2]>>> {
    let order = &graph.lane_order;
    work.charge(order.len())?;
    let mut aprons = filled(order.len(), Some([0.0_f64; 2]))?;
    for (spec, route) in graph.edges.iter().zip(&drawing.edges) {
        // Shell and nested-group contacts can depend on the midpoint of a resized box.
        work.visit(1)?;
        let [Endpoint::Node(source), Endpoint::Node(target)] = [spec.source, spec.target] else {
            return Ok(Vec::new());
        };
        let [from, to] = [spec.source, spec.target].map(|end| membership.item(graph, end));
        if from == to && source != target && route.reversed_for_ranking {
            // A same-lane return can reserve either side during placement.
            aprons[from] = None;
        } else if from.abs_diff(to) > 1
            && spec.start_label.is_none()
            && spec.end_label.is_none()
            && !graph.nodes[source.0 as usize].group_proxy
            && !graph.nodes[target.0 as usize].group_proxy
        {
            for ((lane, hint), lead) in [from, to]
                .into_iter()
                .zip([spec.source_port, spec.target_port])
                .zip(spec.marker_runways())
            {
                let Some(apron) = &mut aprons[lane] else {
                    continue;
                };
                let required = apron_padding(lead, spacing)?;
                let padding = graph.groups[order[lane].0 as usize].padding;
                for (i, (side, base)) in [(Side::Left, padding.left), (Side::Right, padding.right)]
                    .into_iter()
                    .enumerate()
                {
                    if match hint {
                        PortSideHint::Auto => true,
                        PortSideHint::Side(hint) | PortSideHint::FixedOffset { side: hint, .. } => {
                            hint == side
                        }
                    } {
                        apron[i] = apron[i].max(required - base);
                    }
                }
            }
        }
    }
    work.visit(order.len())?;
    if !aprons.iter().flatten().flatten().any(|&pad| pad > 0.0) {
        aprons.clear();
    }
    Ok(aprons)
}

// A cut can shorten a level span. All other ink moves rigidly with the lane walls,
// so it keeps its order and clearance against the rest of the routed drawing.
fn plan(
    graph: &Graph,
    membership: &LaneMembership,
    drawing: &LayoutOutput,
    spacing: &Spacing,
    overflow: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Cut>> {
    let aprons = reclaimable_padding(graph, membership, drawing, spacing, work)?;
    if aprons.is_empty() {
        return Ok(None);
    }
    let edge_gap = spacing.edge.max(1.0) * 0.5;
    let body_gap = edge_gap.max(spacing.node * 0.5);
    let mut ink = Vec::new();
    let mut blocked = Vec::new();
    let mut keep = |bounds: Bounds, gap: f64, rigid: bool| {
        if !bounds.finite() {
            return Err(LayoutError::InvalidInput("invalid swimlane footprint"));
        }
        if rigid {
            push(&mut blocked, [bounds.x[0] - gap, bounds.x[1] + gap])?;
        }
        push(&mut ink, bounds)
    };
    for &rect in &drawing.nodes {
        work.visit(1)?;
        keep(Bounds::of(rect), body_gap, true)?;
    }
    for (spec, route) in graph.edges.iter().zip(&drawing.edges) {
        work.visit(1)?;
        for &knot in &route.points {
            work.visit(1)?;
            keep(Bounds::between(point(knot), point(knot)), edge_gap, true)?;
        }
        for leg in route.points.windows(2) {
            work.visit(1)?;
            let [a, b] = [point(leg[0]), point(leg[1])];
            // A level shaft can cross the cut. Bends and slanted legs translate whole.
            keep(
                Bounds::between(a, b),
                edge_gap,
                a.y != b.y || leg[1].axis != Axis::Horizontal,
            )?;
        }
        for (center, size) in [
            (route.label_center, spec.label),
            (route.start_label_center, spec.start_label),
            (route.end_label_center, spec.end_label),
        ] {
            if let Some((center, size)) = center.zip(size) {
                work.visit(1)?;
                keep(Bounds::centered(center, size), edge_gap, true)?;
            }
        }
        let runways = spec.marker_runways();
        let terminals = [
            (
                spec.source,
                route.points.first(),
                route.ports.0,
                spec.start_marker,
            ),
            (
                spec.target,
                route.points.last(),
                route.ports.1,
                spec.end_marker,
            ),
        ];
        for ((endpoint, at, side, metrics), distance) in terminals.into_iter().zip(runways) {
            work.visit(1)?;
            if let (Endpoint::Node(node), Some(&at)) = (endpoint, at) {
                let Ok(length) = runway(distance.max(metrics.length), spacing) else {
                    return Ok(None);
                };
                let lead = MarkerMetrics { length, ..metrics };
                let bounds = Bounds::marker(point(at), side, lead);
                let node = drawing.nodes[node.0 as usize];
                // The contour may resolve the physical contact inside the node box.
                keep(bounds.union(Bounds::of(node)), edge_gap, true)?;
            }
        }
    }
    let groups = &graph.groups;
    let order = &graph.lane_order;
    for &id in order {
        work.visit(1)?;
        let group = id.0 as usize;
        if let Some((center, size)) = drawing.groups[group].title_center.zip(groups[group].title) {
            let [lo, hi] = Bounds::centered(center, size).x;
            push(&mut blocked, [lo - edge_gap, hi + edge_gap])?;
        }
    }
    work.charge_sort(blocked.len())?;
    blocked.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
    let mut openings = Vec::new();
    let mut reach = 0.0_f64;
    let content_width = drawing.bounds.width;
    for [low, high] in blocked.into_iter().chain([[content_width; 2]]) {
        work.visit(1)?;
        if reach < low {
            push(&mut openings, [reach, low.min(content_width)])?;
        }
        reach = reach.max(high);
        if reach >= content_width {
            break;
        }
    }
    if openings.is_empty() {
        return Ok(None);
    }

    let mut best = None::<Cut>;
    for (&id, apron) in order.iter().zip(aprons) {
        work.visit(1)?;
        let Some([left, right]) = apron else { continue };
        let group = id.0 as usize;
        let spec = &groups[group];
        if spec.lane_boundary_only {
            continue;
        }
        let rect = drawing.groups[group].rect;
        let title_floor = spec.title.map_or(0.0, |size| {
            size.width + 2.0 * spec.padding.left.max(spec.padding.right)
        });
        let limit = overflow.min(rect.width - spec.min_size.width.max(title_floor).max(1.0));
        let wall = rect.x + rect.width;
        for [start, end] in [[rect.x, rect.x + left], [wall - right, wall]] {
            if end <= start || limit <= 0.0 {
                continue;
            }
            work.visit(openings.len().ilog2() as usize + 1)?;
            let first = openings.partition_point(|gap| gap[1] <= start);
            for &[lo, hi] in &openings[first..] {
                work.visit(1)?;
                if lo >= end {
                    break;
                }
                let [from, to] = [lo.max(start), hi.min(end)];
                let width = limit.min(to - from);
                let between = from.midpoint(to);
                if width > best.as_ref().map_or(0.0, |cut| cut.width)
                    && content_width - width < content_width
                    && from < between
                    && between < to
                {
                    best = Some(Cut {
                        group,
                        between,
                        width,
                    });
                }
            }
        }
    }
    let Some(cut) = best else { return Ok(None) };
    let group = &drawing.groups[cut.group];
    if let Some((mut center, size)) = group.title_center.zip(groups[cut.group].title) {
        center.x = cut
            .x(group.rect.x)
            .midpoint(cut.x(group.rect.x + group.rect.width));
        let title = Bounds::centered(center, size);
        for mut bounds in ink {
            work.visit(1)?;
            bounds.x = bounds.x.map(|x| cut.x(x));
            if title.overlaps(bounds) {
                return Ok(None);
            }
        }
    }
    // Admit the complete translation before changing the settled drawing.
    work.visit(drawing.nodes.len())?;
    work.visit(drawing.groups.len())?;
    for route in &drawing.edges {
        work.visit(4)?;
        work.visit(route.points.len())?;
    }
    Ok(Some(cut))
}

pub(super) fn compact(
    graph: &Graph,
    membership: &LaneMembership,
    drawing: &mut LayoutOutput,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<bool> {
    let WidthPolicy::FitWidth { max_width, .. } = options.width_policy else {
        return Ok(false);
    };
    let overflow = drawing.bounds.width - max_width;
    let lanes = graph.lane_order.len();
    if overflow <= 0.0
        || drawing.direction.axis() != Axis::Vertical
        || !options.compact_ranks
        || lanes < 3
        || graph.groups.len() != lanes
        || drawing.edges.is_empty()
    {
        return Ok(false);
    }
    // The estimate is optional too. Keep the selected drawing when even this scan would
    // consume the remaining capacity. Its exact cost is one visit per settled route.
    let Some(budget) = work.compare_with_limit(Some(drawing.edges.len()), |trial| {
        // Count at most two parts per knot, three labels and two terminal leads per route.
        let mut parts = drawing.nodes.len().saturating_add(lanes);
        for route in &drawing.edges {
            trial.visit(1)?;
            parts = parts.saturating_add(route.points.len().saturating_mul(2).saturating_add(5));
        }
        let levels = parts.ilog2() as usize + 1;
        Ok(parts
            .saturating_mul(levels + 8)
            .saturating_add(lanes.saturating_mul(2 * (levels + 2))))
    })?
    else {
        return Ok(false);
    };
    let cut = match work.compare_with_limit(Some(budget), |trial| {
        plan(
            graph,
            membership,
            drawing,
            &options.spacing,
            overflow,
            trial,
        )
    }) {
        Ok(Some(cut)) => cut,
        Ok(None) | Err(LayoutError::AllocationLimit | LayoutError::InvalidInput(_)) => None,
        Err(error) => return Err(error),
    };
    let Some(cut) = cut else { return Ok(false) };
    for nodes in drawing.nodes.chunks_mut(128) {
        work.check()?;
        for rect in nodes {
            rect.x = cut.x(rect.x);
        }
    }
    for (id, group) in drawing.groups.iter_mut().enumerate() {
        if id.is_multiple_of(128) {
            work.check()?;
        }
        let left = cut.x(group.rect.x);
        if id == cut.group {
            let right = cut.x(group.rect.x + group.rect.width);
            group.rect.width = right - left;
            if let Some(title) = &mut group.title_center {
                title.x = left.midpoint(right);
            }
        } else if let Some(title) = &mut group.title_center {
            title.x = cut.x(title.x);
        }
        group.rect.x = left;
    }
    for route in &mut drawing.edges {
        for points in route.points.chunks_mut(128) {
            work.check()?;
            for knot in points {
                knot.x = cut.x(knot.x);
            }
        }
        for at in [
            &mut route.label_center,
            &mut route.start_label_center,
            &mut route.end_label_center,
        ]
        .into_iter()
        .flatten()
        {
            at.x = cut.x(at.x);
        }
        route.corridor_clearance = 0.0;
    }
    drawing.bounds.width -= cut.width;
    Ok(true)
}
