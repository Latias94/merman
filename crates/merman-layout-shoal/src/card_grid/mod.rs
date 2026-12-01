//! Boundary-local card placement and straight-first orthogonal routing for C4 diagrams.

mod place;
#[cfg(test)]
mod tests;

use crate::grid::{Hierarchy, Metrics, Projection, rect, route};
use crate::validate;
use crate::work::{Work, reserved};
use crate::{
    Graph, LayoutError, LayoutGeometry, LayoutOutput, Options, PortSideHint, Rect, Side,
    WorkControl,
};

pub(crate) const TITLE_INSET: f64 = 10.0;

/// Optional column limits and packing preferences for cards and child boundaries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CardGridOptions {
    pub card_columns: Option<usize>,
    pub boundary_columns: Option<usize>,
    preferred: [bool; 2],
    compact_mixed_scopes: bool,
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

    /// Allows automatic natural rows to flank a single leaf boundary when it saves space.
    pub fn compact_mixed_scopes(mut self, compact: bool) -> Self {
        self.compact_mixed_scopes = compact;
        self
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
    let demands =
        place::caption_demands(graph, &hierarchy, &projections, metrics, options, &mut work)?;
    let (mut drawing, gutters) = place::place(
        graph,
        &hierarchy,
        &projections,
        &demands,
        metrics,
        options,
        hints,
        &mut work,
    )?;

    work.charge(projections.len())?;
    let mut edges = reserved(projections.len())?;
    for (edge, projection) in graph.edges.iter().zip(projections) {
        work.visit(1)?;
        let mut sides = facing(projection, &hierarchy, &drawing);
        for (side, hint) in sides.iter_mut().zip([edge.source_port, edge.target_port]) {
            if let PortSideHint::Side(fixed) | PortSideHint::FixedOffset { side: fixed, .. } = hint
            {
                *side = fixed;
            }
        }
        edges.push((projection, sides));
    }
    route::draw(
        graph,
        &hierarchy,
        &edges,
        metrics,
        options,
        &mut drawing,
        route::Gutters::CardGrid(&gutters),
        &mut work,
    )?;
    work.finish()?;
    Ok(drawing.into())
}

fn facing(projection: Projection, hierarchy: &Hierarchy, drawing: &LayoutOutput) -> [Side; 2] {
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
                (false, false) if a_is_group && !b_is_group => [horiz[0], vert[1]],
                (false, false) if !a_is_group && b_is_group => [vert[0], horiz[1]],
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
