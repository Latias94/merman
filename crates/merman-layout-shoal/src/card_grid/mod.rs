//! Boundary-local card placement and straight-first orthogonal routing for C4 diagrams.

mod place;
#[cfg(test)]
pub(crate) mod tests;

use crate::geom::{Bounds, group_lead_side, include_node_outsets};
use crate::grid::{Hierarchy, Metrics, Projection, rect, reserve_batch, route};
use crate::validate;
use crate::work::{LayoutResult, Work, count_u32, filled, push};
use crate::{
    Axis, ComponentPacking, Endpoint, Graph, LayoutError, LayoutGeometry, LayoutOutput, NodeId,
    NodeSpec, Options, Point, PortSideHint, Rect, Side, Size, WidthPolicy, WorkControl, WorkError,
};
use std::num::NonZeroU32;

pub(crate) const TITLE_INSET: f64 = 10.0;

/// Radius for painting native card-grid routes requested with [`crate::RoutingStyle::Curved`].
pub const CURVED_CORNER_RADIUS: f64 = 5.0;

pub(crate) fn track_spacing(options: &Options) -> f64 {
    options.spacing.min_port_pitch.max(8.0)
}

fn fit_width_target(options: &Options) -> f64 {
    match options.width_policy {
        WidthPolicy::FitWidth(crate::FitWidthOptions { max_width, .. }) => max_width,
        WidthPolicy::Natural => match options.component_packing() {
            ComponentPacking::FitWidth { max_width } => max_width,
            _ => f64::INFINITY,
        },
    }
}

fn painted_width(
    graph: &Graph,
    drawing: &LayoutOutput,
    profile: CardGridGeometryProfile,
    work: &mut Work<'_>,
) -> LayoutResult<f64> {
    // Routing has normalized the occupied extent. Add ink that can extend past
    // the solved boxes and knots, retaining the overhang on each side separately.
    work.charge(graph.fit_width_node_outsets.len())?;
    let [mut left, mut right] = include_node_outsets(
        [0.0, drawing.bounds.width],
        &drawing.nodes,
        &graph.fit_width_node_outsets,
    );
    let mut truncated = drawing.truncated_routes.iter().peekable();
    let position = |p: crate::RoutePoint| Point { x: p.x, y: p.y };
    for (id, (route, spec)) in drawing.edges.iter().zip(&graph.edges).enumerate() {
        work.visit(1)?;
        let endpoints = if truncated
            .peek()
            .is_some_and(|route| route.edge.0 as usize == id)
        {
            let route = truncated.next().unwrap();
            [route.source, route.target]
        } else {
            [spec.source, spec.target]
        };
        let shaft_outset = spec.shaft_width * 0.5 + profile.sketch_clearance();
        if shaft_outset > 0.0 {
            for knot in &route.points {
                work.visit(1)?;
                left = left.min(knot.x - shaft_outset);
                right = right.max(knot.x + shaft_outset);
            }
        }
        let last = route.points.len() - 1;
        for (endpoint, (terminal, neighbor, side, marker)) in endpoints.into_iter().zip([
            (0, 1, route.ports.0, spec.start_marker),
            (last, last - 1, route.ports.1, spec.end_marker),
        ]) {
            let at = position(route.points[terminal]);
            let side = if matches!(endpoint, Endpoint::Group(_)) {
                group_lead_side(side, at, position(route.points[neighbor]))
            } else {
                side
            };
            if let Some(ink) = Bounds::marker_footprint(at, side, marker) {
                left = left.min(ink.x[0]);
                right = right.max(ink.x[1]);
            }
        }
    }
    let width = right - left;
    if width.is_finite() {
        Ok(width)
    } else {
        Err(LayoutError::Precision("non-finite painted layout width"))
    }
}

/// Geometry used for the card grid and its border connections.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CardGridGeometryProfile {
    /// Keep the geometry of the Classic Mermaid adapter.
    Classic,
    /// Use Merman's native card-grid geometry and clearance rules.
    #[default]
    Native,
    /// Reserve extra space for the painted sketch centerline.
    NativeHandDrawn,
}

impl CardGridGeometryProfile {
    pub(crate) fn is_native(self) -> bool {
        self != Self::Classic
    }

    pub(crate) fn boundary_turn(self, separation: f64) -> f64 {
        if self.is_native() {
            separation.min(crate::MIN_MARKER_LEAD)
        } else {
            separation
        }
    }

    /// Maximum displacement of the sketched centerline from its guarded route.
    pub fn sketch_clearance(self) -> f64 {
        if self == Self::NativeHandDrawn {
            1.5
        } else {
            0.0
        }
    }

    /// Required clearance from any nonterminal card before painting the shaft.
    pub fn node_clearance(self, separation: f64) -> f64 {
        if self.is_native() {
            4.0 + self.sketch_clearance()
        } else {
            separation / 2.0
        }
    }
}

/// Optional column limits and packing preferences for cards and child boundaries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CardGridOptions {
    /// Maximum number of card columns per scope, when constrained.
    pub card_columns: Option<NonZeroU32>,
    /// Maximum number of child boundary columns per scope, when constrained.
    pub boundary_columns: Option<NonZeroU32>,
    preferred: [bool; 2],
    compact_mixed_scopes: bool,
    profile: CardGridGeometryProfile,
    check_port_spans: bool,
}

impl CardGridOptions {
    /// Creates [`CardGridOptions`] with optional explicit card and boundary column limits.
    pub fn with_column_limits(
        card_columns: Option<NonZeroU32>,
        boundary_columns: Option<NonZeroU32>,
    ) -> Self {
        Self {
            card_columns,
            boundary_columns,
            ..Self::default()
        }
    }

    /// Treats selected counts as row targets, subject to the available width.
    pub fn prefer_columns(mut self, cards: bool, boundaries: bool) -> Self {
        self.preferred = [
            cards && self.card_columns.is_some(),
            boundaries && self.boundary_columns.is_some(),
        ];
        self
    }

    fn column_preferences(self) -> [bool; 2] {
        let [cards, boundaries] = self.preferred;
        [
            cards && self.card_columns.is_some(),
            boundaries && self.boundary_columns.is_some(),
        ]
    }

    fn limit_columns(&mut self, limit: usize) -> LayoutResult<()> {
        let limit = NonZeroU32::new(count_u32(limit)?).expect("positive column limit");
        self.card_columns = Some(self.card_columns.unwrap_or(limit).min(limit));
        self.boundary_columns = Some(self.boundary_columns.unwrap_or(limit).min(limit));
        Ok(())
    }

    /// Allows automatic natural rows to flank a single leaf boundary when it saves space.
    pub fn compact_mixed_scopes(mut self, compact: bool) -> Self {
        self.compact_mixed_scopes = compact;
        self
    }

    /// Opt into the geometry contract of the renderer's selected paint profile.
    pub fn with_geometry_profile(mut self, profile: CardGridGeometryProfile) -> Self {
        self.profile = profile;
        self
    }

    /// Reports insufficient port spans so the caller can remeasure cards before routing.
    pub fn with_port_span_checks(mut self, check: bool) -> Self {
        self.check_port_spans = check;
        self
    }
}

/// Solved card-grid candidate geometry together with its estimated painted width.
#[derive(Debug)]
pub struct CardGridCandidate {
    /// Solved node, boundary, and edge geometry in drawing coordinates.
    pub geometry: LayoutGeometry,
    /// Estimated painted width including marker and shaft outsets.
    pub painted_width: f64,
}

/// Result of laying out renderer-owned card contours.
#[derive(Debug)]
pub enum CardGridLayout {
    /// Placement and routing succeeded with the returned candidate.
    Placed(CardGridCandidate),
    /// The owner must remeasure these cards before routing. Width is the usable top/bottom
    /// port span, and height is the usable left/right port span.
    NeedsPortSpan {
        /// Cards whose faces need wider usable port spans, paired with required `(width, height)`.
        spans: Vec<(NodeId, Size)>,
        /// Adjusted [`CardGridOptions`] to pass on the next layout attempt after remeasuring.
        retry: CardGridOptions,
        /// Optional fallback candidate at a wider column count when available.
        wider: Option<CardGridCandidate>,
    },
}

/// Places cards in authored order and child boundaries in their own rows. A width budget
/// can reduce the number of columns at any depth. Geometry is returned in input order.
/// Captured ranks are local row indices.
pub fn layout(
    graph: &Graph,
    options: &Options,
    hints: CardGridOptions,
    control: &mut impl WorkControl,
) -> Result<CardGridLayout, LayoutError> {
    let mut work = Work::new(control);
    work.check()?;
    let mut prepared = prepare(graph, options, hints.profile, &mut work)?;
    place_prepared(graph, options, hints, &mut prepared, &mut work)
}

/// Retains the card hierarchy while the owner remeasures ports between attempts.
pub struct CardGridSession<'a> {
    graph: &'a mut Graph,
    options: Options,
    prepared: Option<Prepared>,
}

impl<'a> CardGridSession<'a> {
    /// Creates a reusable card-grid layout session borrowing `graph` and cloning `options`.
    pub fn new(graph: &'a mut Graph, options: &Options) -> Self {
        Self {
            graph,
            options: *options,
            prepared: None,
        }
    }

    /// Updates only measured geometry. Authored order, memberships, and wire specs stay fixed.
    pub fn resize_node(
        &mut self,
        id: NodeId,
        geometry: NodeSpec,
        control: &mut impl WorkControl,
    ) -> Result<(), LayoutError> {
        control.charge(1)?;
        let node = self
            .graph
            .nodes
            .get_mut(id.0 as usize)
            .ok_or(LayoutError::InvalidInput("unknown card node"))?;
        let resized = NodeSpec {
            size: geometry.size,
            contour: geometry.contour,
            port_span: geometry.port_span,
            perpendicular_port_span: geometry.perpendicular_port_span,
            anchor_y: geometry.anchor_y,
            ..*node
        };
        validate::node(&resized)?;
        if resized.size.width < node.size.width || resized.size.height < node.size.height {
            self.prepared = None;
        }
        *node = resized;
        Ok(())
    }

    /// Runs (or retries) card-grid placement and routing using the retained prepared hierarchy.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if the graph or options are invalid, swimlanes are present,
    /// allocation fails, or `control` interrupts execution.
    pub fn layout(
        &mut self,
        hints: CardGridOptions,
        control: &mut impl WorkControl,
    ) -> Result<CardGridLayout, LayoutError> {
        let mut work = Work::new(control);
        work.check()?;
        if self
            .prepared
            .as_ref()
            .is_none_or(|prepared| prepared.profile != hints.profile)
        {
            self.prepared = Some(prepare(
                self.graph,
                &self.options,
                hints.profile,
                &mut work,
            )?);
        }
        place_prepared(
            self.graph,
            &self.options,
            hints,
            self.prepared.as_mut().unwrap(),
            &mut work,
        )
    }
}

struct Prepared {
    profile: CardGridGeometryProfile,
    hierarchy: Hierarchy,
    metrics: Metrics,
    projections: Vec<Projection>,
    borders: route::BorderPlan,
    demands: Vec<Vec<place::CaptionDemand>>,
    edges: Vec<(Projection, [Side; 2])>,
}

fn prepare(
    graph: &Graph,
    options: &Options,
    profile: CardGridGeometryProfile,
    work: &mut Work<'_>,
) -> LayoutResult<Prepared> {
    validate::options(options)?;
    validate::graph(graph, work)?;
    if !graph.lane_order.is_empty() {
        return Err(LayoutError::Unsupported("swimlanes on a card grid"));
    }
    let mut hierarchy = Hierarchy::new(graph, work)?;
    place::group_items(&mut hierarchy, work)?;
    let mut metrics = Metrics::new(options);
    let projections = hierarchy.edges_for_cards(graph, &mut metrics, profile, work)?;
    let borders = route::BorderPlan::new(&hierarchy, &projections, options, work)?;
    let demands = place::caption_demands(
        graph,
        &hierarchy,
        &projections,
        metrics,
        options,
        profile,
        work,
    )?;
    let edges = reserve_batch(projections.len(), work)?;
    Ok(Prepared {
        profile,
        hierarchy,
        metrics,
        projections,
        borders,
        demands,
        edges,
    })
}

fn place_prepared(
    graph: &Graph,
    options: &Options,
    mut hints: CardGridOptions,
    prepared: &mut Prepared,
    work: &mut Work<'_>,
) -> LayoutResult<CardGridLayout> {
    let Prepared {
        profile,
        hierarchy,
        metrics,
        projections,
        borders,
        demands,
        edges,
    } = prepared;
    let (profile, metrics) = (*profile, *metrics);
    let mut retry = CongestionRetry::default();
    let max_width = fit_width_target(options);
    let mut best: Option<CardGridCandidate> = None;
    let mut last_unroutable: Option<LayoutError> = None;
    loop {
        let place::Placement {
            mut drawing,
            gutters,
            columns,
        } = place::place(
            graph,
            hierarchy,
            projections,
            demands,
            metrics,
            options,
            hints,
            &retry.expansion,
            work,
        )?;

        work.charge(projections.len())?;
        edges.clear();
        for (edge, &projection) in graph.edges.iter().zip(projections.iter()) {
            work.visit(1)?;
            let mut sides = facing(projection, hierarchy, &drawing, profile);
            for (side, hint) in sides.iter_mut().zip([edge.source_port, edge.target_port]) {
                if let PortSideHint::Side(fixed) | PortSideHint::FixedOffset { side: fixed, .. } =
                    hint
                {
                    *side = fixed;
                }
            }
            edges.push((projection, sides));
        }
        let needs = if profile.is_native() {
            route::spread_card_ports(
                graph,
                &drawing,
                edges,
                &retry.edge_order,
                options,
                hints.check_port_spans,
                work,
            )?
        } else if hints.check_port_spans {
            classic_port_spans(graph, &drawing, edges, options, work)?
        } else {
            Vec::new()
        };
        if needs.is_empty() {
            let mut congested = None;
            match route::draw(
                graph,
                hierarchy,
                edges,
                borders,
                metrics,
                options,
                &mut drawing,
                route::Gutters::CardGrid {
                    tracks: &gutters,
                    profile,
                    edge_order: &retry.edge_order,
                    congested: &mut congested,
                },
                work,
            ) {
                Ok(_) => {
                    let width = if max_width.is_finite() {
                        painted_width(graph, &drawing, profile, work)?
                    } else {
                        drawing.bounds.width
                    };
                    if width <= max_width {
                        work.finish()?;
                        return Ok(CardGridLayout::Placed(CardGridCandidate {
                            geometry: drawing.into(),
                            painted_width: width,
                        }));
                    }
                    if best
                        .as_ref()
                        .is_none_or(|candidate| width < candidate.painted_width)
                    {
                        best = Some(CardGridCandidate {
                            geometry: drawing.into(),
                            painted_width: width,
                        });
                    }
                }
                Err(error) => {
                    if let Some((scope, routes)) = congested
                        && retry.advance(
                            scope,
                            routes,
                            hierarchy.scopes.len(),
                            projections,
                            track_spacing(options),
                            work,
                        )?
                    {
                        continue;
                    }
                    if !matches!(error, LayoutError::Unroutable(_)) {
                        return Err(error);
                    }
                    if best.is_none() {
                        if !max_width.is_finite() || columns <= 1 {
                            return Err(error);
                        }
                        last_unroutable = Some(error);
                    }
                }
            }
        } else {
            if best.is_some() {
                hints.limit_columns(columns)?;
            }
            work.finish()?;
            return Ok(CardGridLayout::NeedsPortSpan {
                spans: needs,
                retry: hints,
                wider: best,
            });
        }
        if columns <= 1 {
            let Some(candidate) = best else {
                return Err(last_unroutable.expect(
                    "narrowing ended with neither a routed layout nor an unroutable error",
                ));
            };
            work.finish()?;
            return Ok(CardGridLayout::Placed(candidate));
        }
        hints.limit_columns(columns - 1)?;
        retry.reset(work)?;
    }
}

fn classic_port_spans(
    graph: &Graph,
    drawing: &LayoutOutput,
    edges: &[(Projection, [Side; 2])],
    options: &Options,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<(NodeId, Size)>> {
    if edges.is_empty() {
        return Ok(Vec::new());
    }
    work.charge(graph.nodes.len())?;
    let mut faces = filled(graph.nodes.len(), [(0usize, 0.0_f64); 4])?;
    for (edge, &(projection, sides)) in graph.edges.iter().zip(edges) {
        work.visit(2)?;
        let hints = [edge.source_port, edge.target_port];
        let widths = edge.port_widths();
        for (end, item) in projection.ends.into_iter().enumerate() {
            if let Some(card) = faces.get_mut(item) {
                let (count, width) = &mut card[sides[end] as usize];
                *count += usize::from(!matches!(hints[end], PortSideHint::FixedOffset { .. }));
                *width = width.max(widths[end]);
            }
        }
    }
    let mut needs = Vec::new();
    for (item, faces) in faces.into_iter().enumerate() {
        work.visit(4)?;
        let body = drawing.nodes[item];
        let node = &graph.nodes[item];
        let mut spans = Size::default();
        for side in [Side::Top, Side::Right, Side::Bottom, Side::Left] {
            let (count, width) = faces[side as usize];
            if count < 2 {
                continue;
            }
            let need = (count - 1) as f64 * options.spacing.port_pitch.max(width);
            if !need.is_finite() {
                return Err(LayoutError::Precision(
                    "card port span exceeds finite precision",
                ));
            }
            let (extent, center, requested) = match side.axis() {
                Axis::Vertical => (body.width, body.width / 2.0, &mut spans.width),
                Axis::Horizontal => (
                    body.height,
                    node.anchor_y.unwrap_or(body.height / 2.0),
                    &mut spans.height,
                ),
            };
            let half_span = if side.axis() == graph.direction.axis() {
                node.port_span
            } else {
                node.perpendicular_port_span.or(node.port_span)
            }
            .unwrap_or(extent)
                / 2.0;
            let available = (center + half_span).min(extent) - (center - half_span).max(0.0);
            if need > available + 1e-9 {
                *requested = requested.max(need);
            }
        }
        if spans != Size::default() {
            let id = u32::try_from(item).map_err(|_| WorkError::ArithmeticOverflow)?;
            push(&mut needs, (NodeId(id), spans))?;
        }
    }
    Ok(needs)
}

#[derive(Default)]
struct CongestionRetry {
    expansion: Vec<f64>,
    edge_order: Vec<usize>,
    order_attempt: u8,
}

impl CongestionRetry {
    fn clear_expansion(&mut self, work: &mut Work<'_>) -> LayoutResult<()> {
        work.charge(self.expansion.len())?;
        self.expansion.fill(0.0);
        Ok(())
    }

    fn reset(&mut self, work: &mut Work<'_>) -> LayoutResult<()> {
        self.edge_order.clear();
        self.order_attempt = 0;
        self.clear_expansion(work)
    }

    fn advance(
        &mut self,
        scope: usize,
        routes: usize,
        scopes: usize,
        projections: &[Projection],
        lane: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        if self.expansion.is_empty() {
            work.charge(scopes)?;
            self.expansion = filled(scopes, 0.0)?;
        }
        let capacity = 2.0 * lane * routes as f64;
        if !capacity.is_finite() {
            return Err(LayoutError::Precision(
                "card-grid gutter capacity exceeds finite precision",
            ));
        }
        let current = &mut self.expansion[scope];
        if *current < capacity {
            *current = crate::grid::checked_gap(
                *current,
                (*current + current.max(lane)).min(capacity),
                lane,
            )?;
            return Ok(true);
        }
        while self.order_attempt < 3 && projections.len() > 1 {
            let stage = self.order_attempt;
            self.order_attempt += 1;
            let mut candidate = reserve_batch(projections.len(), work)?;
            candidate.extend(0..projections.len());
            let key = |index: usize| {
                let [from, to] = projections[index].ends;
                (from.min(to), from.max(to), from, to)
            };
            match stage {
                0 => work.sort(&mut candidate, |&first, &next| {
                    key(first).cmp(&key(next)).then(first.cmp(&next))
                })?,
                1 => work.sort(&mut candidate, |&first, &next| {
                    key(next).cmp(&key(first)).then(first.cmp(&next))
                })?,
                _ => candidate.reverse(),
            }
            if !candidate.iter().copied().eq(0..projections.len()) && candidate != self.edge_order {
                self.edge_order = candidate;
                self.clear_expansion(work)?;
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn facing(
    projection: Projection,
    hierarchy: &Hierarchy,
    drawing: &LayoutOutput,
    profile: CardGridGeometryProfile,
) -> [Side; 2] {
    match projection.items {
        [Some(a), Some(b)] if a != b => {
            let a_is_group = a >= hierarchy.node_count;
            let b_is_group = b >= hierarchy.node_count;
            let (a, b) = (rect(drawing, a), rect(drawing, b));
            let (s, t) = (a.center(), b.center());
            let horiz = if s.x <= t.x {
                [Side::Right, Side::Left]
            } else {
                [Side::Left, Side::Right]
            };
            let vert = if s.y <= t.y {
                [Side::Bottom, Side::Top]
            } else {
                [Side::Top, Side::Bottom]
            };
            match (
                a.x < b.x + b.width && b.x < a.x + a.width,
                a.y < b.y + b.height && b.y < a.y + a.height,
            ) {
                (true, false) => vert,
                (false, true) => horiz,
                (false, false) if profile.is_native() && a_is_group != b_is_group => {
                    if a_is_group {
                        [horiz[0], vert[1]]
                    } else {
                        [vert[0], horiz[1]]
                    }
                }
                _ if s.y < t.y => [vert[0], horiz[1]],
                _ => [horiz[0], vert[1]],
            }
        }
        [None, Some(child)] => {
            [inner_face(rect(drawing, projection.ends[0]), rect(drawing, child)); 2]
        }
        [Some(child), None] => {
            [inner_face(rect(drawing, projection.ends[1]), rect(drawing, child)); 2]
        }
        _ => [Side::Right; 2],
    }
}

/// Connecting to a containing boundary uses an inward lead on the nearest physical face.
fn inner_face(b: Rect, c: Rect) -> Side {
    [
        (c.x - b.x, Side::Left),
        (b.y + b.height - c.y - c.height, Side::Bottom),
        (b.x + b.width - c.x - c.width, Side::Right),
        (c.y - b.y, Side::Top),
    ]
    .into_iter()
    .min_by(|a, b| a.0.total_cmp(&b.0))
    .expect("four boundary faces")
    .1
}
