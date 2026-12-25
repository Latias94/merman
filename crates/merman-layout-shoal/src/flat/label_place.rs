//! Place short measured labels in the original gap after routing has finished.

use super::curve::{
    ARC_STEPS, Anchor, ArcTable, OPTICAL_FRACTIONS, anchor, arc_samples, parameter,
};
use super::route_scene::{Clearance, Scene, contour_contact};
use super::{Component, Drawing, canonical_size};
use crate::geom::Bounds;
use crate::work::{LayoutResult, Work, push, reserved};
use crate::{
    Direction, EdgeSpec, Graph, KnotKind, MarkerMetrics, NodeSpec, Options, Point, PortSideHint,
    RoutePoint, RoutingStyle, ShapeContourHint, Side, Size, Spacing,
};

pub(super) const MAX_LABELS_IN_GAP: u8 = 4;
pub(super) const MAX_LABELS: usize = 512;

#[derive(Clone, Copy, Debug)]
pub(super) struct InlineLabel {
    pub(super) edge: usize,
    /// Index of the upper occupied rank, before label sublayers are inserted.
    pub(super) gap: u32,
    pub(super) competing: bool,
}

pub(super) struct GapPolicy<'a> {
    pub(super) spacing: Spacing,
    pub(super) restored: &'a [u32],
    pub(super) nodes: &'a [NodeSpec],
    pub(super) reversed: &'a [bool],
    pub(super) routing: RoutingStyle,
}

fn label_padding(spacing: Spacing) -> f64 {
    (spacing.edge * 0.35).max(2.0)
}

fn along_label_padding(spacing: Spacing) -> f64 {
    (spacing.edge * 0.2).clamp(2.0, 3.0)
}

fn marker_lengths(edge: &EdgeSpec) -> [f64; 2] {
    [edge.start_marker.length, edge.end_marker.length]
}

impl GapPolicy<'_> {
    pub(super) fn admits(
        &self,
        size: Size,
        edge: &EdgeSpec,
        direction: Direction,
        edge_index: usize,
        from: u32,
    ) -> bool {
        let [start, end] = marker_lengths(edge);
        let depth = canonical_size(direction, size).height;
        if size.width <= 0.0
            || size.height <= 0.0
            || size.width > 120.0
            || size.height > (self.spacing.rank * 0.75).min(30.0)
        {
            return false;
        }
        if depth + 2.0 * along_label_padding(self.spacing) + start + end < self.spacing.rank {
            return true;
        }
        // A diamond shoulder can give a curved departure room inside its measured box.
        // Admit the attempt when the label alone fits the gap. Placement still checks the
        // actual contour, marker boxes, neighboring ink, and fallback label tier.
        depth < self.spacing.rank
            && self.routing == RoutingStyle::Curved
            && !self.reversed[edge_index]
            && edge.start_marker == MarkerMetrics::default()
            && edge.source_port == PortSideHint::Auto
            && matches!(
                self.nodes[from as usize].contour,
                ShapeContourHint::Diamond | ShapeContourHint::OffsetDiamond { .. }
            )
    }
}

fn inset_contact(
    contact: RoutePoint,
    local: usize,
    side: Side,
    drawing: &Drawing,
    component: &Component,
    direction: Direction,
) -> RoutePoint {
    let (at, _) = contour_contact(drawing, component, direction, local, side, contact);
    RoutePoint {
        x: at.x,
        y: at.y,
        ..contact
    }
}

const ANCHOR_COUNT: usize = OPTICAL_FRACTIONS.len() + 3;

struct MeasuredRoute {
    shaft: f64,
    longest: (f64, f64, [RoutePoint; 2]),
}

fn measure_route(
    route: &[RoutePoint],
    ends: [RoutePoint; 2],
    style: RoutingStyle,
    [start_marker, end_marker]: [f64; 2],
    arcs: &mut Vec<ArcTable>,
    work: &mut Work<'_>,
) -> LayoutResult<Option<MeasuredRoute>> {
    let mut total = 0.0;
    let mut longest = (0.0, 0.0, ends);
    arcs.clear();
    for (i, leg) in route.windows(2).enumerate() {
        let a = if i == 0 { ends[0] } else { leg[0] };
        let b = if i + 2 == route.len() {
            ends[1]
        } else {
            leg[1]
        };
        let curved = style == RoutingStyle::Curved && a.x != b.x && a.y != b.y;
        work.visit(1)?;
        let size = if curved {
            work.visit(ARC_STEPS)?;
            let arc = arc_samples(a, b, style);
            push(arcs, arc)?;
            arc[ARC_STEPS]
        } else {
            (b.x - a.x).hypot(b.y - a.y)
        };
        if size > longest.0 {
            longest = (size, total, [a, b]);
        }
        total += size;
    }
    let shaft = total - start_marker - end_marker;
    if shaft <= 0.0 || !shaft.is_finite() {
        return Ok(None);
    }
    Ok(Some(MeasuredRoute { shaft, longest }))
}

fn primary_anchor(
    route: &[RoutePoint],
    ends: [RoutePoint; 2],
    style: RoutingStyle,
    start_marker: f64,
    shaft: f64,
    arcs: &[ArcTable],
    work: &mut Work<'_>,
) -> LayoutResult<Option<Anchor>> {
    let fraction = OPTICAL_FRACTIONS[0];
    let target = fraction * shaft + start_marker;
    let mut start = 0.0;
    let mut samples = arcs.iter();
    for (i, leg) in route.windows(2).enumerate() {
        let a = if i == 0 { ends[0] } else { leg[0] };
        let b = if i + 2 == route.len() {
            ends[1]
        } else {
            leg[1]
        };
        let curved = style == RoutingStyle::Curved && a.x != b.x && a.y != b.y;
        work.visit(1)?;
        let arc = curved.then(|| samples.next().expect("one sample table per curved leg"));
        let size = arc.map_or_else(|| (b.x - a.x).hypot(b.y - a.y), |arc| arc[ARC_STEPS]);
        let distance = target - start;
        if size > 0.0 && (0.0..=size).contains(&distance) {
            let t = if let Some(arc) = arc {
                parameter(arc, distance)
            } else {
                distance / size
            };
            return Ok(Some(anchor(a, b, t, style, fraction)));
        }
        start += size;
    }
    Ok(None)
}

impl Label<'_> {
    fn fill_anchors(
        &self,
        style: RoutingStyle,
        measured: MeasuredRoute,
        contour_limits: Option<[f64; 2]>,
        arcs: &[ArcTable],
        first_anchor: Option<Option<Anchor>>,
        work: &mut Work<'_>,
    ) -> LayoutResult<[Option<Anchor>; ANCHOR_COUNT]> {
        let route = self.route;
        let ends = self.ends;
        let start_marker = self.markers[0];
        let mut anchors = [None; ANCHOR_COUNT];
        if let Some(first) = first_anchor {
            anchors[0] = first;
        }
        let MeasuredRoute {
            shaft,
            longest: (size, start, [a, b]),
            ..
        } = measured;
        anchors[ANCHOR_COUNT - 1] = Some(anchor(
            a,
            b,
            0.5,
            style,
            ((start + size * 0.5 - start_marker) / shaft).clamp(0.0, 1.0),
        ));
        let mut start = 0.0;
        let mut samples = arcs.iter();
        let skip_first = first_anchor.is_some();
        for (i, leg) in route.windows(2).enumerate() {
            let a = if i == 0 { ends[0] } else { leg[0] };
            let b = if i + 2 == route.len() {
                ends[1]
            } else {
                leg[1]
            };
            let curved = style == RoutingStyle::Curved && a.x != b.x && a.y != b.y;
            work.visit(1)?;
            let arc = curved.then(|| samples.next().expect("one sample table per curved leg"));
            let size = arc.map_or_else(|| (b.x - a.x).hypot(b.y - a.y), |arc| arc[ARC_STEPS]);
            let start_slot = usize::from(skip_first);
            for (slot, &fraction) in anchors[start_slot..OPTICAL_FRACTIONS.len()]
                .iter_mut()
                .zip(&OPTICAL_FRACTIONS[start_slot..])
            {
                let distance = fraction * shaft + start_marker - start;
                if slot.is_none() && size > 0.0 && (0.0..=size).contains(&distance) {
                    let t = if let Some(arc) = arc {
                        parameter(arc, distance)
                    } else {
                        distance / size
                    };
                    *slot = Some(anchor(a, b, t, style, fraction));
                }
            }
            if let (Some(arc), Some(limits)) = (arc, contour_limits) {
                for (slot, y) in anchors[OPTICAL_FRACTIONS.len()..ANCHOR_COUNT - 1]
                    .iter_mut()
                    .zip(limits)
                {
                    if slot.is_none() && a.y < y && y < b.y {
                        // An optical midpoint outside the gap can be closer to this
                        // boundary than any of the regularly spaced candidates.
                        let (mut low, mut high) = (0.0_f64, 1.0);
                        for _ in 0..ARC_STEPS {
                            work.visit(1)?;
                            let t = low.midpoint(high);
                            if anchor(a, b, t, style, 0.0).at.y < y {
                                low = t;
                            } else {
                                high = t;
                            }
                        }
                        let t = low.midpoint(high);
                        let sample = t * ARC_STEPS as f64;
                        let i = (sample as usize).min(ARC_STEPS - 1);
                        let length = (arc[i + 1] - arc[i]).mul_add(sample - i as f64, arc[i]);
                        *slot = Some(anchor(
                            a,
                            b,
                            t,
                            style,
                            (start + length - start_marker) / shaft,
                        ));
                    }
                }
            }
            start += size;
        }
        Ok(anchors)
    }
}

#[derive(Clone, Copy)]
struct Label<'a> {
    edge: usize,
    route: &'a [RoutePoint],
    ends: [RoutePoint; 2],
    markers: [f64; 2],
    size: Size,
    gap: [f64; 2],
}

#[derive(Clone, Copy)]
struct Candidate {
    at: Point,
    bounds: Bounds,
    padded: Bounds,
    displacement: f64,
    bend: f64,
    ordinal: usize,
}

impl Candidate {
    fn key(self) -> (f64, f64, usize) {
        (self.displacement, self.bend, self.ordinal)
    }
}

#[derive(Clone, Copy)]
struct LabelBoxLimits {
    pad: f64,
    half_height: f64,
    top_limit: f64,
    bottom_limit: f64,
}

impl Label<'_> {
    fn evaluate_anchor(
        &self,
        (anchor, ordinal): (Anchor, usize),
        limits: LabelBoxLimits,
        best: &mut Option<(f64, Point, Bounds)>,
        alternatives: &mut Option<&mut Vec<Candidate>>,
        clearance: &mut Clearance,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if !clearance.visit(work)? {
            return Ok(false);
        }
        let at = anchor.at;
        let along = self.size.width * 0.5 * anchor.tangent.x.abs()
            + self.size.height * 0.5 * anchor.tangent.y.abs();
        // The box face below a clipped departure is already outside its outline.
        // Keep transverse clearance while the label approaches the optical center.
        let padded =
            Bounds::from_half_extents(at, self.size.width * 0.5 + limits.pad, limits.half_height);
        let displacement = (anchor.fraction - 0.5).abs();
        let bend = (along - anchor.bend_room).clamp(0.0, 12.0);
        let score = displacement * 32.0 + bend / 24.0;
        if !padded.finite()
            || !score.is_finite()
            || padded.y[0] < limits.top_limit
            || padded.y[1] > limits.bottom_limit
            || best.is_some_and(|winner| score >= winner.0)
            || !clearance.clear(padded, self.edge, work)?
        {
            return Ok(true);
        }
        let bounds = Bounds::centered(at, self.size);
        if bounds.x[0] < at.x && at.x < bounds.x[1] && bounds.y[0] < at.y && at.y < bounds.y[1] {
            if let Some(choices) = alternatives.as_deref_mut() {
                let item = Candidate {
                    at,
                    bounds,
                    padded,
                    displacement,
                    bend,
                    ordinal,
                };
                if choices
                    .iter()
                    .any(|other| other.at == at && other.key() <= item.key())
                {
                    return Ok(true);
                }
                choices.retain(|other| other.at != at);
                let slot = choices.partition_point(|other| other.key() < item.key());
                if slot < 4 {
                    choices.truncate(3);
                    choices.insert(slot, item);
                }
            } else {
                *best = Some((score, at, bounds));
            }
        }
        Ok(true)
    }

    fn choose(
        &self,
        clearance: &mut Clearance,
        options: &Options,
        arcs: &mut Vec<ArcTable>,
        cached_anchors: Option<&mut Option<[Option<Anchor>; ANCHOR_COUNT]>>,
        mut alternatives: Option<&mut Vec<Candidate>>,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<(Point, Bounds)>> {
        let pad = label_padding(options.spacing);
        let contour_departure = self.ends[0].kind == KnotKind::ContourDeparture;
        let along_pad = if contour_departure {
            along_label_padding(options.spacing).min(2.0)
        } else {
            along_label_padding(options.spacing)
        };
        let half_height = self.size.height * 0.5 + along_pad;
        let limits = LabelBoxLimits {
            pad,
            half_height,
            top_limit: self.gap[0].min(self.ends[0].y),
            bottom_limit: self.gap[1].max(self.ends[1].y),
        };
        let contour_limits = contour_departure.then_some([
            self.gap[0] + half_height + 0.02,
            self.gap[1] - half_height - 0.02,
        ]);
        let mut best = None::<(f64, Point, Bounds)>;

        if let Some(Some(all)) = cached_anchors.as_deref() {
            for (ordinal, anchor) in all.iter().copied().flatten().enumerate() {
                if !self.evaluate_anchor(
                    (anchor, ordinal),
                    limits,
                    &mut best,
                    &mut alternatives,
                    clearance,
                    work,
                )? {
                    return Ok(None);
                }
                if alternatives.is_none() && best.is_some_and(|(score, ..)| score == 0.0) {
                    break;
                }
            }
            return Ok(best.map(|(_, at, bounds)| (at, bounds)));
        }

        let Some(measured) = measure_route(
            self.route,
            self.ends,
            options.routing,
            self.markers,
            arcs,
            work,
        )?
        else {
            return Ok(None);
        };

        let mut evaluated_first = false;
        let mut first_anchor = None;
        if alternatives.is_none() {
            let primary = primary_anchor(
                self.route,
                self.ends,
                options.routing,
                self.markers[0],
                measured.shaft,
                arcs,
                work,
            )?;
            first_anchor = Some(primary);
            if let Some(anchor) = primary {
                evaluated_first = true;
                if !self.evaluate_anchor(
                    (anchor, 0),
                    limits,
                    &mut best,
                    &mut alternatives,
                    clearance,
                    work,
                )? {
                    return Ok(None);
                }
                // `score` is strictly non-negative, so a clear optical midpoint with zero bend
                // penalty cannot be improved by any later anchor or contour bisection.
                if best.is_some_and(|(score, ..)| score == 0.0) {
                    return Ok(best.map(|(_, at, bounds)| (at, bounds)));
                }
            }
        }

        let all = self.fill_anchors(
            options.routing,
            measured,
            contour_limits,
            arcs,
            first_anchor,
            work,
        )?;
        if let Some(slot) = cached_anchors {
            *slot = Some(all);
        }
        let skip = usize::from(evaluated_first);
        for (ordinal, anchor) in all.into_iter().flatten().enumerate().skip(skip) {
            if !self.evaluate_anchor(
                (anchor, ordinal),
                limits,
                &mut best,
                &mut alternatives,
                clearance,
                work,
            )? {
                return Ok(None);
            }
            if alternatives.is_none() && best.is_some_and(|(score, ..)| score == 0.0) {
                break;
            }
        }
        Ok(best.map(|(_, at, bounds)| (at, bounds)))
    }
}

const GAP_SIZE: usize = MAX_LABELS_IN_GAP as usize;
type Selection = [usize; GAP_SIZE];

struct JointSearch<'a> {
    choices: &'a [Vec<Candidate>],
    order: Selection,
    best: Option<(f64, f64, Selection)>,
    remaining: usize,
}

impl JointSearch<'_> {
    fn visit(
        &mut self,
        depth: usize,
        mut selected: Selection,
        cost: (f64, f64),
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if self.remaining == 0 {
            return Ok(false);
        }
        self.remaining -= 1;
        work.visit(1)?;
        if depth == self.choices.len() {
            let score = (cost.0, cost.1, selected);
            if self.best.is_none_or(|old| score < old) {
                self.best = Some(score);
            }
            return Ok(true);
        }
        let i = self.order[depth];
        for (slot, &item) in self.choices[i].iter().enumerate() {
            work.visit(1 + depth)?;
            let next = (cost.0 + item.displacement, cost.1 + item.bend);
            if self.best.is_some_and(|best| next > (best.0, best.1))
                || self.order[..depth].iter().any(|&j| {
                    let other = self.choices[j][selected[j]];
                    item.padded.overlaps(other.bounds) || other.padded.overlaps(item.bounds)
                })
            {
                continue;
            }
            selected[i] = slot;
            if !self.visit(depth + 1, selected, next, work)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn joint(
    group: &[usize],
    prepared: &[Label<'_>],
    cached_anchors: &mut [Option<[Option<Anchor>; ANCHOR_COUNT]>],
    clearance: &mut Clearance,
    options: &Options,
    arcs: &mut Vec<ArcTable>,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Vec<Candidate>>> {
    let mut choices = reserved(group.len())?;
    for &i in group {
        let mut candidates = reserved(4)?;
        prepared[i].choose(
            clearance,
            options,
            arcs,
            Some(&mut cached_anchors[i]),
            Some(&mut candidates),
            work,
        )?;
        if candidates.is_empty() || clearance.exhausted() {
            return Ok(None);
        }
        // The selection vector breaks score ties by edge occurrence and anchor ordinal.
        candidates.sort_unstable_by_key(|item| item.ordinal);
        choices.push(candidates);
    }
    let mut order = std::array::from_fn(|i| i);
    order[..group.len()].sort_unstable_by_key(|&i| (choices[i].len(), i));
    let mut search = JointSearch {
        choices: &choices,
        order,
        best: None,
        remaining: 128,
    };
    if !search.visit(0, [0; GAP_SIZE], (0., 0.), work)? {
        return Ok(None);
    }
    let Some((_, _, selected)) = search.best else {
        return Ok(None);
    };
    let mut assignment = reserved(group.len())?;
    for (list, slot) in choices.iter().zip(selected) {
        assignment.push(list[slot]);
    }
    Ok(Some(assignment))
}

pub(super) enum Placement {
    Placed,
    Restore(Vec<u32>),
    ReservedRank,
}

pub(super) fn place(
    drawing: &mut Drawing,
    labels: &[InlineLabel],
    gaps: &[[f64; 2]],
    graph: &Graph,
    component: &Component,
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Placement> {
    let Some(mut clearance) = Scene::for_inline_labels(drawing, graph, component, options, work)?
    else {
        return Ok(Placement::ReservedRank);
    };
    debug_assert_eq!(labels.len(), gaps.len());
    work.charge(labels.len())?;
    let mut placed = reserved(labels.len())?;
    let mut prepared = reserved(labels.len())?;
    let mut cached_anchors: Vec<Option<[Option<Anchor>; ANCHOR_COUNT]>> = reserved(labels.len())?;
    let mut blocked = Vec::new();
    let mut arcs = Vec::new();
    let prepare = |i: usize| {
        let edge = labels[i].edge;
        let gap = gaps[i];
        let (id, route) = &drawing.edges[edge];
        let spec = &graph.edges[*id as usize];
        let size = spec.label.expect("inline edge has a measured label");
        let link = component.links[edge];
        let ends = [
            inset_contact(
                route.points[0],
                link.from as usize,
                route.ports.0,
                drawing,
                component,
                graph.direction,
            ),
            inset_contact(
                *route.points.last().expect("a routed edge"),
                link.to as usize,
                route.ports.1,
                drawing,
                component,
                graph.direction,
            ),
        ];
        Label {
            edge,
            route: &route.points,
            ends,
            markers: marker_lengths(spec),
            size: canonical_size(graph.direction, size),
            gap,
        }
    };
    let mut retry = false;
    for (i, label) in labels.iter().enumerate() {
        let item = prepare(i);
        prepared.push(item);
        cached_anchors.push(None);
        let cache_slot = label.competing.then_some(&mut cached_anchors[i]);
        match item.choose(&mut clearance, options, &mut arcs, cache_slot, None, work)? {
            Some((at, bounds)) => {
                clearance.occupy(bounds, work)?;
                placed.push(Some(at));
            }
            None if clearance.exhausted() => return Ok(Placement::ReservedRank),
            None => {
                placed.push(None);
                push(&mut blocked, label.gap)?;
                retry |= label.competing;
            }
        }
    }
    if retry {
        // Edge occurrences from different gaps may be interleaved. Keep the
        // original greedy order and rebuild only the dynamic, committed set.
        work.charge_sort(blocked.len())?;
        blocked.sort_unstable();
        blocked.dedup();
        clearance.reset_placements();
        let mut pending = Vec::new();
        for (i, label) in labels.iter().enumerate() {
            work.visit(1 + blocked.len().ilog2() as usize)?;
            if blocked.binary_search(&label.gap).is_ok() {
                push(&mut pending, i)?;
            } else if let Some(at) = placed[i] {
                clearance.occupy(Bounds::centered(at, prepared[i].size), work)?;
            }
        }
        work.sort(&mut pending, |&i, &j| {
            (labels[i].gap, i).cmp(&(labels[j].gap, j))
        })?;
        blocked.clear();
        for group in pending.chunk_by(|&i, &j| labels[i].gap == labels[j].gap) {
            work.visit(group.len())?;
            if (2..=GAP_SIZE).contains(&group.len())
                && let Some(Some(assignment)) = work.compare_with_limit(Some(8192), |trial| {
                    joint(
                        group,
                        &prepared,
                        &mut cached_anchors,
                        &mut clearance,
                        options,
                        &mut arcs,
                        trial,
                    )
                })?
            {
                for (&i, item) in group.iter().zip(assignment) {
                    clearance.occupy(item.bounds, work)?;
                    placed[i] = Some(item.at);
                }
                continue;
            }
            blocked.push(labels[group[0]].gap);
        }
    }
    if !blocked.is_empty() {
        if placed.iter().all(Option::is_none) {
            return Ok(Placement::ReservedRank);
        }
        return Ok(Placement::Restore(blocked));
    }
    for (&InlineLabel { edge, .. }, at) in labels.iter().zip(placed) {
        drawing.edges[edge].1.label_center = at;
    }
    Ok(Placement::Placed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flat::Link;
    use crate::{Axis, EdgeGeometry, NodeId, NoopWorkControl, Rect};

    struct TrialBudget(u64);

    impl crate::WorkControl for TrialBudget {
        fn check(&mut self) -> Result<(), crate::WorkError> {
            Ok(())
        }
        fn charge(&mut self, _: u64) -> Result<(), crate::WorkError> {
            Ok(())
        }
        fn try_charge_optional(&mut self, units: u64, _: u64) -> Result<bool, crate::WorkError> {
            if let Some(left) = self.0.checked_sub(units) {
                self.0 = left;
                Ok(true)
            } else {
                Ok(false)
            }
        }
    }

    fn competing_gap(reverse: bool, budget: u64) -> (Placement, Drawing) {
        let mut graph = Graph::default();
        let mut component = Component::default();
        let mut drawing = Drawing::default();
        let mut paths = [(0., 0., 240.), (18., 92., 148.)];
        if reverse {
            paths.reverse();
        }
        for (edge, (x, top, bottom)) in paths.into_iter().enumerate() {
            let from = 2 * edge as u32;
            let to = from + 1;
            let mut spec = EdgeSpec::new(NodeId(from).into(), NodeId(to).into());
            spec.label = Some(Size {
                width: 14.,
                height: 8.,
            });
            graph.edges.push(spec);
            for y in [top - 4., bottom] {
                drawing.nodes.push(Rect {
                    x: x - 2.,
                    y,
                    width: 4.,
                    height: 4.,
                });
                graph.nodes.push(NodeSpec::new(
                    Size {
                        width: 4.,
                        height: 4.,
                    },
                    graph.nodes.len() as u32,
                ));
            }
            component.links.push(Link {
                from,
                to,
                edge: edge as u32,
                span: 1,
                weight: 1.,
            });
            drawing.edges.push((
                edge as u32,
                EdgeGeometry {
                    points: vec![
                        RoutePoint::new(x, top, Axis::Vertical),
                        RoutePoint::new(x, bottom, Axis::Vertical),
                    ],
                    ports: (Side::Bottom, Side::Top),
                    label_center: None,
                    start_label_center: None,
                    end_label_center: None,
                    shared_bus: false,
                    corridor_clearance: 0.,
                    reversed_for_ranking: false,
                },
            ));
        }
        component.nodes.clone_from(&graph.nodes);
        component.ids = (0..4).collect();
        let labels = [0, 1].map(|edge| InlineLabel {
            edge,
            gap: 0,
            competing: true,
        });
        let result = place(
            &mut drawing,
            &labels,
            &[[0., 240.]; 2],
            &graph,
            &component,
            &Options::default(),
            &mut Work::new(&mut TrialBudget(budget)),
        )
        .unwrap();
        (result, drawing)
    }

    #[test]
    fn competing_inline_labels_clear_the_gap_in_either_occurrence_order() {
        for reverse in [false, true] {
            let (result, drawing) = competing_gap(reverse, u64::MAX);
            assert!(matches!(result, Placement::Placed));
            let [a, b] = [0, 1].map(|i| drawing.edges[i].1.label_center.unwrap());
            assert!((a.y - b.y).abs() > 8. + along_label_padding(Options::default().spacing));
        }
    }

    #[test]
    fn declined_joint_search_restores_one_tier_without_publishing_partial_labels() {
        for _ in 0..2 {
            let (result, drawing) = competing_gap(false, 1);
            assert!(matches!(result, Placement::Restore(gaps) if gaps == [0]));
            assert!(
                drawing
                    .edges
                    .iter()
                    .all(|(_, edge)| edge.label_center.is_none())
            );
        }
    }

    #[test]
    fn scene_registers_contour_inset_marker_footprints_for_diamonds() {
        let mut diamond = NodeSpec::new(
            Size {
                width: 80.0,
                height: 80.0,
            },
            0,
        );
        diamond.contour = ShapeContourHint::Diamond;
        let target = NodeSpec::new(
            Size {
                width: 80.0,
                height: 40.0,
            },
            1,
        );
        let mut spec = EdgeSpec::new(NodeId(0).into(), NodeId(1).into());
        spec.start_marker = MarkerMetrics {
            length: 14.0,
            width: 12.0,
        };
        let graph = Graph {
            nodes: vec![diamond, target],
            edges: vec![spec],
            ..Graph::default()
        };
        let component = Component {
            ids: vec![0, 1],
            nodes: graph.nodes.clone(),
            links: vec![Link {
                from: 0,
                to: 1,
                edge: 0,
                span: 1,
                weight: 1.0,
            }],
            ..Component::default()
        };
        // Off-center departure at x = 20 on an 80x80 diamond centered at (0, 0) has
        // `contour_inset = 20`, placing the painted start marker along y = 20..34.
        let drawing = Drawing {
            nodes: vec![
                Rect {
                    x: -40.0,
                    y: -40.0,
                    width: 80.0,
                    height: 80.0,
                },
                Rect {
                    x: -40.0,
                    y: 100.0,
                    width: 80.0,
                    height: 40.0,
                },
            ],
            edges: vec![(
                0,
                EdgeGeometry {
                    points: vec![
                        RoutePoint::new(20.0, 40.0, Axis::Vertical),
                        RoutePoint::new(20.0, 100.0, Axis::Vertical),
                    ],
                    ports: (Side::Bottom, Side::Top),
                    label_center: None,
                    start_label_center: None,
                    end_label_center: None,
                    shared_bus: false,
                    corridor_clearance: 0.0,
                    reversed_for_ranking: false,
                },
            )],
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut clearance =
            Scene::for_inline_labels(&drawing, &graph, &component, &Options::default(), &mut work)
                .unwrap()
                .unwrap();
        let inside_inset_marker = Bounds::from_half_extents(Point { x: 20.0, y: 27.0 }, 3.0, 3.0);
        assert!(
            !clearance.clear(inside_inset_marker, 1, &mut work).unwrap(),
            "inset diamond marker footprint (y=20..34) must block overlapping labels"
        );
        let past_uninset_face = Bounds::from_half_extents(Point { x: 20.0, y: 47.0 }, 3.0, 3.0);
        assert!(
            clearance.clear(past_uninset_face, 0, &mut work).unwrap(),
            "un-inset box face band (y=40..54) must not hold a phantom marker"
        );
    }
}
