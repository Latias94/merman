//! Route each scope against its immediate walls, then stitch contacts at group faces.

mod captions;
mod comb;
mod gutters;
mod occupancy;
mod plan;
mod ports;
mod scope;
mod seats;
mod stitch;
#[cfg(test)]
mod tests;

pub(crate) use plan::BorderPlan;
pub(crate) use seats::spread_card_ports;

use gutters::{CardSkip, GutterSpan, card_channel, gutter_route, simple_candidate};
use occupancy::{
    Clearance, LoopGuard, PARALLEL_RUN, RouteClaim, RunwayCheck, ScopeOccupancy, SearchMode,
    TrackCheck, TrackClaim, lane_bounds,
};
use plan::{End, Part, Plan, caption_corridors};
use scope::{LoopContact, clear, dogleg, leaves, same_loop_contact};
use seats::{Contact, FaceLane, Site, cross, opposite};
use stitch::{add_point, copy_points, knot, position, with_contacts};

use super::*;
use crate::card_grid::{CardGridGeometryProfile, track_spacing};
use crate::geom::Bounds;
use crate::ortho::{OrthoRequest, OrthoRouter, OrthoSegment};
use crate::{
    BorderStitch, EdgeGeometry, EdgeId, MarkerMetrics, NodeSpec, RoutePoint, TruncatedRoute,
};

const SNAP_EPS: f64 = 1e-9;
const NO_GRID_CHANNEL: LayoutError =
    LayoutError::Unroutable("no clear orthogonal channel in grid scope");
const NO_CARD_LANE: LayoutError =
    LayoutError::Unroutable("no separated orthogonal channel in card-grid scope");

struct Routing<'a> {
    graph: &'a Graph,
    hierarchy: &'a Hierarchy,
    drawing: &'a LayoutOutput,
    metrics: Metrics,
    options: &'a Options,
    card_profile: Option<CardGridGeometryProfile>,
}

impl Routing<'_> {
    fn native_cards(&self) -> bool {
        self.card_profile
            .is_some_and(CardGridGeometryProfile::is_native)
    }

    fn bounds(&self, scope: usize) -> Rect {
        self.drawing.groups.get(scope).map_or(
            Rect {
                width: self.drawing.bounds.width,
                height: self.drawing.bounds.height,
                ..Rect::default()
            },
            |g| g.rect,
        )
    }

    fn title(&self, group: usize) -> Option<Rect> {
        let at = self.drawing.groups.get(group)?.title_center?;
        let s = self.graph.groups[group].title?;
        Some(Rect {
            x: at.x - s.width / 2.0,
            y: at.y - s.height / 2.0,
            width: s.width,
            height: s.height,
        })
    }
}

pub(crate) enum Gutters<'a> {
    Architecture(&'a [Vec<f64>; 2], &'a [[Option<GroupPortAnchor>; 2]]),
    CardGrid {
        tracks: &'a [[Vec<f64>; 2]],
        profile: CardGridGeometryProfile,
        edge_order: &'a [usize],
        congested: &'a mut Option<(usize, usize)>,
    },
}

impl Gutters<'_> {
    fn tracks(&self, scope: usize) -> [&[f64]; 2] {
        match *self {
            Self::Architecture(axes, _) => axes,
            Self::CardGrid { tracks, .. } => &tracks[scope],
        }
        .each_ref()
        .map(Vec::as_slice)
    }

    fn congested(&mut self, scope: usize, routes: usize) {
        if let Self::CardGrid { congested, .. } = self {
            **congested = Some((scope, routes));
        }
    }
}

/// Route against a scope's walls and use its placement gutters when visibility is exhausted.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    graph: &Graph,
    hierarchy: &Hierarchy,
    edges: &[ProjectedPorts],
    borders: &BorderPlan,
    metrics: Metrics,
    options: &Options,
    drawing: &mut LayoutOutput,
    mut gutters: Gutters<'_>,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<JunctionWires>> {
    let card_profile = match &gutters {
        Gutters::CardGrid { profile, .. } => Some(*profile),
        Gutters::Architecture(..) => None,
    };
    let ctx = Routing {
        graph,
        hierarchy,
        drawing,
        metrics,
        options,
        card_profile,
    };
    let mut plan = Plan::build(&ctx, edges, borders, &gutters, work)?;
    let scope_routers = seats::prepare(
        graph,
        hierarchy,
        metrics,
        options,
        drawing,
        card_profile,
        &mut plan,
        work,
    )?;
    plan.tier_loops(
        hierarchy.node_count,
        card_profile == Some(CardGridGeometryProfile::Classic),
        metrics,
        work,
    )?;
    let ctx = Routing {
        drawing,
        graph,
        hierarchy,
        metrics,
        options,
        card_profile,
    };
    let (routed, has_captions) =
        scope::route_scopes(&ctx, &plan, scope_routers, &mut gutters, work)?;
    let stitch::Stitched {
        routes,
        stitches,
        mut junction_wires,
    } = stitch::assemble(&ctx, &plan, routed, edges, has_captions, &mut gutters, work)?;
    let architecture_channels = card_profile.is_none();
    drawing.edges = routes;
    drawing.border_stitches = stitches;
    let origin = stitch::normalize(graph, drawing, work)?;
    for p in junction_wires
        .iter_mut()
        .flat_map(|w| w.points.iter_mut())
        .flatten()
    {
        work.visit(1)?;
        p.x -= origin.x;
        p.y -= origin.y;
    }
    if architecture_channels
        && options.bus_routing
        && options.routing == crate::RoutingStyle::Orthogonal
        && edges.len() >= crate::ortho::comb::MIN_DEGREE
    {
        let ctx = Routing {
            graph,
            hierarchy,
            drawing,
            metrics,
            options,
            card_profile,
        };
        for (edge, points) in comb::plan(&ctx, &plan, origin, work)? {
            drawing.edges[edge].points = points;
            drawing.edges[edge].shared_bus = true;
        }
    }
    let mut truncated = reserve_batch(borders.truncated.len(), work)?;
    truncated.extend_from_slice(&borders.truncated);
    drawing.truncated_routes = truncated;
    Ok(junction_wires)
}
