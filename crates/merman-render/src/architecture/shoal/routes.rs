use crate::Result;
use crate::architecture_metrics::extend_bounds;
use crate::graph_layout::canonical::{CanonicalPaintedEdge, CanonicalRoutes, RouteContours};
use crate::graph_layout::route_paint::{
    CanonicalPaintScratch, CurveTerminals, RoutePaintMode, RoutePaintRequest, RoutePaintWork,
    RouteStyle, group_lead_side,
};
use crate::layout_frame::GraphPlacement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{LayoutEdge, LayoutPoint};
use crate::resources::OperationWorkMeter;
use kurbo::Vec2;
use merman_layout_shoal::grid::JunctionWires;
use merman_layout_shoal::{RoutePoint, Side};
use merman_model::OperationPhase;
use rustc_hash::FxHashMap;

#[derive(Debug)]
struct EdgeWires {
    points: [Vec<RoutePoint>; 2],
    sides: [(Side, Side); 2],
}

#[derive(Debug)]
pub(crate) struct ArchitectureRoutes {
    canonical: CanonicalRoutes,
    wires: FxHashMap<String, EdgeWires>,
    corner_limit: f64,
}

impl ArchitectureRoutes {
    pub(super) fn new(
        canonical: CanonicalRoutes,
        contours: RouteContours<'_>,
        edges: &[LayoutEdge],
        junction_wires: Vec<JunctionWires>,
        (group_radius, corner_limit): (f64, f64),
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        work.charge_adapter(junction_wires.len())?;
        let mut wires = work.try_hash_map(junction_wires.len())?;
        for JunctionWires { edge, mut points } in junction_wires {
            let index = edge.0 as usize;
            let route = &contours.solved.edges[index];
            let id = &edges[index].id;
            work.charge_adapter(id.len())?;
            // Use the very same visible contour contact as the canonical outer shaft and marker.
            let contact = |endpoint, side, port, neighbor| {
                contours
                    .terminal(endpoint, side, port, neighbor, |_| group_radius)
                    .0
            };
            let (source, target) = route.ports;
            let mut sides = [(source, source), (target, target)];
            if let [.., neighbor, port] = points[0].as_mut_slice() {
                sides[0].1 = group_lead_side(source, *port, *neighbor);
                *port = contact(route.source, source, route.points[0], route.points[1]);
            }
            if let [port, neighbor, ..] = points[1].as_mut_slice() {
                sides[1].0 = group_lead_side(target, *port, *neighbor);
                *port = contact(
                    route.target,
                    target,
                    route.points[route.points.len() - 1],
                    route.points[route.points.len() - 2],
                );
            }
            wires.insert(id.clone(), EdgeWires { points, sides });
        }
        Ok(Self {
            canonical,
            wires,
            corner_limit,
        })
    }

    pub(super) fn placement(&self) -> &GraphPlacement {
        &self.canonical.placement
    }

    pub(crate) fn junction_wire_ends(&self, edge_id: &str) -> [bool; 2] {
        self.wires.get(edge_id).map_or([false; 2], |wires| {
            wires.points.each_ref().map(|points| !points.is_empty())
        })
    }

    pub(crate) fn paint_with_borrowed_points<'points>(
        &self,
        edge: &LayoutEdge,
        translation: Vec2,
        stroke_outset: f64,
        style: RouteStyle,
        work: &OperationWorkMeter,
        scratch: &'points mut CanonicalPaintScratch,
    ) -> Result<CanonicalPaintedEdge<&'points [LayoutPoint]>> {
        let mut continuation = String::new();
        let mut bounds = None;
        let paint = RoutePaintWork::new(work, OperationPhase::Emit);
        if let Some(wires) = self.wires.get(&edge.id) {
            // Keep corner rounding within the clearance already checked by the grid router.
            let wire_style = match style {
                RouteStyle::Rounded(radius) => RouteStyle::Rounded(radius.min(self.corner_limit)),
                _ => RouteStyle::Linear,
            };
            for (points, sides) in wires.points.iter().zip(wires.sides) {
                if points.is_empty() {
                    continue;
                }
                let points = if translation == Vec2::ZERO {
                    points.as_slice()
                } else {
                    scratch.points.clear();
                    paint.charge(points.len())?;
                    paint.try_reserve(&mut scratch.points, points.len())?;
                    scratch.points.extend(points.iter().map(|point| RoutePoint {
                        x: point.x + translation.x,
                        y: point.y + translation.y,
                        ..*point
                    }));
                    scratch.points.as_slice()
                };
                let wire = RoutePaintRequest {
                    points,
                    sides,
                    style: wire_style,
                    markers: Default::default(),
                    curve_terminals: CurveTerminals::Fixed,
                    stitches: &[],
                    clearance: None,
                }
                .paint_svg(&mut scratch.route, RoutePaintMode::Strict, paint)
                .map_err(|error| paint.map_error(error, Some(&edge.id)))?;
                paint.charge(wire.d.len().div_ceil(32))?;
                continuation.try_reserve(wire.d.len()).map_err(|_| {
                    paint.map_error(
                        merman_render_core::route_paint::RoutePaintError::ShaftAllocationFailed,
                        Some(&edge.id),
                    )
                })?;
                continuation.push_str(&wire.d);
                extend_bounds(&mut bounds, wire.bounds);
            }
        }

        let mut painted = self.canonical.paint_with_borrowed_points(
            edge,
            translation,
            stroke_outset,
            style,
            work,
            scratch,
        )?;
        if let Some(wire_bounds) = bounds {
            // Preserve the outer subpath's marker references and trimmed shaft.
            paint.charge(continuation.len().div_ceil(32))?;
            painted
                .path
                .d
                .try_reserve(continuation.len())
                .map_err(|_| {
                    paint.map_error(
                        merman_render_core::route_paint::RoutePaintError::ShaftAllocationFailed,
                        Some(&edge.id),
                    )
                })?;
            painted.path.d.push_str(&continuation);
            let bounds = &mut painted.path.bounds;
            bounds.min_x = bounds.min_x.min(wire_bounds.min_x);
            bounds.min_y = bounds.min_y.min(wire_bounds.min_y);
            bounds.max_x = bounds.max_x.max(wire_bounds.max_x);
            bounds.max_y = bounds.max_y.max(wire_bounds.max_y);
        }
        Ok(painted)
    }
}
