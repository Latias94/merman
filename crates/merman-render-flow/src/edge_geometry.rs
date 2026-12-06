//! Flow edge paint geometry after the layout endpoints have been resolved.

use merman_render_core::{
    LayoutPoint,
    svg_edge_parity::{
        curve::CurveGeometry,
        edge_path::{
            line_with_offset_points, maybe_fix_corners, rounded_line_with_marker_offsets_points,
        },
    },
};

use crate::edge_svg::arrow_types_for_edge;

mod basis;
mod curve_path;
mod endpoint;
mod rect_clip;

#[cfg(any(feature = "layout-grid", feature = "layout-layered"))]
pub(crate) use endpoint::{EndpointQuery, intersect_for_layout_shape_with_query};
pub use endpoint::{
    FlowchartEndpointContext, force_intersect_for_layout_shape, intersect_for_layout_shape,
};
pub use rect_clip::EdgeClipRect;

/// The provider's original points and the exact root-local translation for the singleton fallback.
pub struct LegacyEdgePointProjection<'a> {
    pub points: &'a [LayoutPoint],
    pub translation: (f64, f64),
    pub origin: (f64, f64),
}

/// The line data after Flow's corner preparation and marker offsets.
pub struct LegacyEdgeCurve<'a> {
    line_data: Vec<LayoutPoint>,
    interpolate: &'a str,
}

impl<'a> LegacyEdgeCurve<'a> {
    /// Prepares a clipped route once the caller has retained the original and clipped label paths.
    pub fn prepare(
        points_for_render: &mut Vec<LayoutPoint>,
        interpolate: &'a str,
        is_cluster_edge: bool,
        singleton_fallback: Option<LegacyEdgePointProjection<'_>>,
        edge_type: Option<&str>,
    ) -> Self {
        let is_basis = !matches!(
            interpolate,
            "linear"
                | "natural"
                | "bumpX"
                | "bumpY"
                | "catmullRom"
                | "step"
                | "stepAfter"
                | "stepBefore"
                | "cardinal"
                | "monotoneX"
                | "monotoneY"
                | "rounded"
        );
        if is_basis && is_cluster_edge {
            basis::maybe_remove_redundant_cluster_run_point(points_for_render);
        }

        if let Some(fallback) = singleton_fallback
            && points_for_render.len() == 1
        {
            // Avoid a degenerate move for clipped cluster-adjacent edges.
            points_for_render.clear();
            points_for_render.extend(fallback.points.iter().map(|point| LayoutPoint {
                x: point.x + fallback.translation.0 - fallback.origin.0,
                y: point.y + fallback.translation.1 - fallback.origin.1,
            }));
        }

        Self::from_clipped_points(points_for_render, interpolate, false, edge_type)
    }

    /// Keeps the original route for the caller while preparing its independent SVG shaft.
    pub(crate) fn from_clipped_points(
        points_for_render: &[LayoutPoint],
        interpolate: &'a str,
        skip_corner_fix: bool,
        edge_type: Option<&str>,
    ) -> Self {
        let is_rounded = interpolate == "rounded";
        let mut line_data: Vec<LayoutPoint> = points_for_render
            .iter()
            .filter(|p| !p.y.is_nan())
            .cloned()
            .collect();

        // Mermaid's rendering-elements/edges.js applies fixCorners before the D3 line
        // generator. The rounded generator has its own corner preparation.
        if !is_rounded && !skip_corner_fix {
            maybe_fix_corners(&mut line_data);
        }

        // See Mermaid's utils/lineWithOffset.ts for the marker setback rules.
        let (start_marker, end_marker) = arrow_types_for_edge(edge_type);
        let line_data = if is_rounded {
            rounded_line_with_marker_offsets_points(&line_data, start_marker, end_marker)
        } else {
            line_with_offset_points(&line_data, start_marker, end_marker)
        };
        Self {
            line_data,
            interpolate,
        }
    }

    /// Emits the curve and measures its serialized bounds, with optional Neo centerline length.
    pub fn into_geometry(self, rounded_radius: f64, measure_length: bool) -> CurveGeometry {
        curve_path::curve_path_geometry(
            &self.line_data,
            self.interpolate,
            rounded_radius,
            measure_length,
        )
    }

    /// Gives the compact Dagre caller the same post-offset points without serializing a path.
    #[cfg(all(
        any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
        feature = "layout-dagre"
    ))]
    pub fn into_linear_points(self) -> Option<Vec<LayoutPoint>> {
        (self.interpolate == "linear").then_some(self.line_data)
    }

    /// Both supported ELK curves emit a line for a shaft without corners. Agentflow's cutter
    /// can retain additional collinear port contacts even for a two-point provider section.
    #[cfg(all(
        any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
        feature = "layout-elk",
        feature = "native-compact"
    ))]
    pub(crate) fn into_straight_elk_points(self, agentflow: bool) -> Option<Vec<LayoutPoint>> {
        let straight = self.line_data.len() == 2
            || agentflow
                && self.line_data.windows(3).all(|points| {
                    let incoming =
                        kurbo::Vec2::new(points[1].x - points[0].x, points[1].y - points[0].y);
                    let outgoing =
                        kurbo::Vec2::new(points[2].x - points[1].x, points[2].y - points[1].y);
                    // Match the straight-segment admission of the rounded curve emitter.
                    let (before, after) = (incoming.hypot(), outgoing.hypot());
                    before < 1e-5 || after < 1e-5 || {
                        let angle = ((incoming / before).dot(outgoing / after))
                            .clamp(-1.0, 1.0)
                            .acos();
                        angle < 1e-5 || (std::f64::consts::PI - angle).abs() < 1e-5
                    }
                });
        (matches!(self.interpolate, "rounded" | "linear") && straight).then_some(self.line_data)
    }
}
