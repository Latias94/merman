//! Boundary-local card placement and straight-first orthogonal routing for C4 diagrams.

mod place;
#[cfg(test)]
mod tests;

use crate::grid::{Hierarchy, Metrics, Projection, rect, reserve_batch, route};
use crate::validate;
use crate::work::{Work, filled, reserved};
use crate::{
    Graph, LayoutError, LayoutGeometry, LayoutOutput, NodeId, Options, PortSideHint, Rect, Side,
    Size, WorkControl,
};

pub(crate) const TITLE_INSET: f64 = 10.0;

pub(crate) fn track_spacing(options: &Options) -> f64 {
    options.spacing.min_port_pitch.max(8.0)
}

/// Geometry used for the card grid and its border connections.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CardGridGeometryProfile {
    /// Keep the geometry of the Classic Mermaid adapter.
    Classic,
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
    pub card_columns: Option<usize>,
    pub boundary_columns: Option<usize>,
    preferred: [bool; 2],
    compact_mixed_scopes: bool,
    profile: Option<CardGridGeometryProfile>,
}

impl CardGridOptions {
    pub fn with_column_limits(
        card_columns: Option<usize>,
        boundary_columns: Option<usize>,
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

    /// Allows automatic natural rows to flank a single leaf boundary when it saves space.
    pub fn compact_mixed_scopes(mut self, compact: bool) -> Self {
        self.compact_mixed_scopes = compact;
        self
    }

    /// Opt into the geometry contract of the renderer's selected paint profile.
    pub fn with_geometry_profile(mut self, profile: CardGridGeometryProfile) -> Self {
        self.profile = Some(profile);
        self
    }

    fn geometry_profile(self) -> CardGridGeometryProfile {
        self.profile.unwrap_or_default()
    }
}

/// Places each boundary's cards on a compact grid in authored order. Nested boundaries occupy
/// their own rows after the cards. A requested width can reduce the number of columns at every depth.
/// Geometry remains in input order. Captured ranks are local row indices.
pub fn layout_with_control(
    graph: &Graph,
    options: &Options,
    control: &mut impl WorkControl,
) -> Result<LayoutGeometry, LayoutError> {
    layout_with_hints(graph, options, CardGridOptions::default(), control)
}

/// Places a card grid with caller-supplied row limits. `None` uses the aspect target.
pub fn layout_with_hints(
    graph: &Graph,
    options: &Options,
    hints: CardGridOptions,
    control: &mut impl WorkControl,
) -> Result<LayoutGeometry, LayoutError> {
    let CardGridLayout::Placed(geometry) = layout(graph, options, hints, false, control)? else {
        unreachable!("port span checks are disabled")
    };
    Ok(geometry)
}

/// Result of laying out renderer-owned card contours.
#[doc(hidden)]
pub enum CardGridLayout {
    Placed(LayoutGeometry),
    /// The owner must remeasure these cards before routing. Width is the usable top/bottom
    /// port span, and height is the usable left/right port span.
    NeedsPortSpan(Vec<(NodeId, Size)>),
}

/// Lays out cards, returning any missing native port spans to the contour owner before routing.
#[doc(hidden)]
pub fn layout_with_port_capacity(
    graph: &Graph,
    options: &Options,
    hints: CardGridOptions,
    control: &mut impl WorkControl,
) -> Result<CardGridLayout, LayoutError> {
    layout(graph, options, hints, true, control)
}

fn layout(
    graph: &Graph,
    options: &Options,
    hints: CardGridOptions,
    check_port_capacity: bool,
    control: &mut impl WorkControl,
) -> Result<CardGridLayout, LayoutError> {
    let mut work = Work::new(control);
    work.check()?;
    validate::options(options)?;
    if !graph.lane_order.is_empty() {
        return Err(LayoutError::Unsupported("swimlanes on a card grid"));
    }
    let mut hierarchy = Hierarchy::new(graph, &mut work)?;
    place::group_items(&mut hierarchy, &mut work)?;
    let mut metrics = Metrics::new(options);
    let projections = hierarchy.edges(graph, &mut metrics, &mut work)?;
    let borders = route::BorderPlan::new(&hierarchy, &projections, options, &mut work)?;
    let demands = place::caption_demands(
        graph,
        &hierarchy,
        &projections,
        metrics,
        options,
        hints,
        &mut work,
    )?;
    let mut edges = reserve_batch(projections.len(), &mut work)?;
    let mut expansion = Vec::new();
    let mut edge_order = Vec::new();
    let mut order_attempt: u8 = 0;
    loop {
        let (mut drawing, gutters) = place::place(
            graph,
            &hierarchy,
            &projections,
            &demands,
            metrics,
            options,
            hints,
            &expansion,
            &mut work,
        )?;

        work.charge(projections.len())?;
        edges.clear();
        for (edge, &projection) in graph.edges.iter().zip(&projections) {
            work.visit(1)?;
            let mut sides = facing(projection, &hierarchy, &drawing, hints.geometry_profile());
            for (side, hint) in sides.iter_mut().zip([edge.source_port, edge.target_port]) {
                if let PortSideHint::Side(fixed) | PortSideHint::FixedOffset { side: fixed, .. } =
                    hint
                {
                    *side = fixed;
                }
            }
            edges.push((projection, sides));
        }
        if hints
            .profile
            .is_some_and(CardGridGeometryProfile::is_native)
        {
            let needs = route::spread_card_ports(
                graph,
                &drawing,
                &mut edges,
                &edge_order,
                options,
                check_port_capacity,
                &mut work,
            )?;
            if !needs.is_empty() {
                work.finish()?;
                return Ok(CardGridLayout::NeedsPortSpan(needs));
            }
        }
        let mut congested = None;
        match route::draw(
            graph,
            &hierarchy,
            &edges,
            &borders,
            metrics,
            options,
            &mut drawing,
            route::Gutters::CardGrid {
                tracks: &gutters,
                profile: hints.profile,
                edge_order: &edge_order,
                congested: &mut congested,
            },
            &mut work,
        ) {
            Ok(_) => {
                work.finish()?;
                return Ok(CardGridLayout::Placed(drawing.into()));
            }
            Err(error) => {
                let Some((scope, routes)) = congested else {
                    return Err(error);
                };
                if expansion.is_empty() {
                    work.charge(hierarchy.scopes.len())?;
                    expansion = filled(hierarchy.scopes.len(), 0.0)?;
                }
                let lane = track_spacing(options);
                let capacity = lane * routes as f64;
                if !capacity.is_finite() {
                    return Err(LayoutError::Precision(
                        "card-grid gutter capacity exceeds finite precision",
                    ));
                }
                let current = &mut expansion[scope];
                if *current >= capacity {
                    if order_attempt < 3 && projections.len() > 1 {
                        // A gutter cannot free a face already blocked by a turn. Reassign
                        // automatic ports and route with deterministic canonical orders
                        // (ascending unordered endpoints, descending unordered endpoints,
                        // and reversed declaration order) so dense BiRel rows stay order-resilient.
                        let mut found_next = false;
                        while order_attempt < 3 {
                            let stage = order_attempt;
                            order_attempt += 1;
                            work.charge(projections.len())?;
                            let mut candidate: Vec<usize> = reserved(projections.len())?;
                            candidate.extend(0..projections.len());
                            match stage {
                                0 => {
                                    work.sort(&mut candidate, |&a, &b| {
                                        let [au, av] = projections[a].ends;
                                        let [bu, bv] = projections[b].ends;
                                        (au.min(av), au.max(av), au, av, a).cmp(&(
                                            bu.min(bv),
                                            bu.max(bv),
                                            bu,
                                            bv,
                                            b,
                                        ))
                                    })?;
                                }
                                1 => {
                                    work.sort(&mut candidate, |&a, &b| {
                                        let [au, av] = projections[a].ends;
                                        let [bu, bv] = projections[b].ends;
                                        (bu.min(bv), bu.max(bv), bu, bv, a).cmp(&(
                                            au.min(av),
                                            au.max(av),
                                            au,
                                            av,
                                            b,
                                        ))
                                    })?;
                                }
                                _ => {
                                    candidate.reverse();
                                }
                            }
                            let is_initial = candidate.iter().copied().eq(0..projections.len());
                            let is_same = candidate == edge_order;
                            if !is_initial && !is_same {
                                edge_order = candidate;
                                found_next = true;
                                break;
                            }
                        }
                        if !found_next {
                            return Err(error);
                        }
                        work.charge(expansion.len())?;
                        expansion.fill(0.0);
                        continue;
                    }
                    return Err(error);
                }
                // Start with one extra lane and double the reserve up to one lane
                // per routed span. Parents get the updated bounds through placement.
                *current = crate::grid::checked_gap(
                    *current,
                    (*current + current.max(lane)).min(capacity),
                    lane,
                )?;
            }
        }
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
