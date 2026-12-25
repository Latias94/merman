//! Shared line-hop override collection for grid, layered, and swimlane edge renderers.

use std::collections::HashMap;

#[cfg(any(feature = "layout-layered", feature = "diagram-er"))]
use merman_render_core::svg_edge_parity::line_hops::LineHopStyle;
#[cfg(feature = "diagram-er")]
use merman_render_core::svg_edge_parity::line_hops::{LineHopConfig, line_hop_overrides};
use merman_render_core::{
    Error, LayoutEdge, Result, resources::OperationWorkMeter,
    svg_edge_parity::line_hops::LineHopEdge,
};

#[cfg(feature = "layout-grid")]
use merman_render_core::graph_layout::mermaid_grid::{
    GridLineHops, GridPaint,
    routing::paint::{GridPaintedEdge, grid_line_hop_overrides},
};
#[cfg(feature = "layout-layered")]
use merman_render_core::svg_edge_parity::layered_route;

/// Parameterized backend strategy for computing SVG line-hop override paths.
pub(crate) enum LineHopPass<'a> {
    #[cfg(feature = "layout-grid")]
    Grid {
        edges: &'a [LayoutEdge],
        settings: GridPaint,
    },
    #[cfg(feature = "layout-layered")]
    Layered {
        edges: &'a [LayoutEdge],
        style: Option<LineHopStyle>,
    },
    #[cfg(feature = "diagram-er")]
    Swimlane {
        edges: Vec<LineHopEdge<'a>>,
        style: LineHopStyle,
    },
}

/// Optional per-edge curve and arrow-setback specification supplied to [`line_hop_paths`].
#[derive(Clone, Copy, Default)]
#[cfg_attr(
    not(any(feature = "layout-grid", feature = "layout-layered")),
    allow(dead_code)
)]
pub(crate) struct EdgeHopSpec {
    pub curve: Option<&'static str>,
    pub arrow_type_start: Option<&'static str>,
    pub arrow_type_end: Option<&'static str>,
}

/// Computes line-hop SVG override paths keyed by edge ID for grid, layered, or swimlane passes.
pub(crate) fn line_hop_paths<'a>(
    pass: LineHopPass<'a>,
    #[cfg_attr(
        not(any(feature = "layout-grid", feature = "layout-layered")),
        allow(unused_variables)
    )]
    spec: impl Fn(&'a LayoutEdge) -> Result<EdgeHopSpec>,
    work: &OperationWorkMeter,
) -> Result<HashMap<&'a str, String>> {
    match pass {
        #[cfg(feature = "layout-grid")]
        LineHopPass::Grid { edges, settings } => {
            if settings.line_hops == GridLineHops::Disabled {
                return Ok(HashMap::new());
            }
            work.charge_emit_work(edges.len())?;
            let mut painted = Vec::new();
            painted
                .try_reserve_exact(edges.len())
                .map_err(|_| Error::layout_allocation_failed("grid"))?;
            for edge in edges.iter().filter(|edge| edge.points.len() >= 2) {
                let edge_spec = spec(edge)?;
                painted.push(GridPaintedEdge {
                    geometry: LineHopEdge {
                        id: &edge.id,
                        points: &edge.points,
                        curve: edge_spec.curve.or(Some(settings.curve)),
                        arrow_type_start: edge_spec.arrow_type_start,
                        arrow_type_end: edge_spec.arrow_type_end,
                    },
                    corner_radius: Some(settings.corner_radius),
                    // The shared pass uses this only when no curve is supplied.
                    original_path: "",
                });
            }
            let overrides = grid_line_hop_overrides(settings.line_hops, &painted, work)?;
            collect_override_map(
                overrides,
                |index| painted[index].geometry.id,
                "grid",
                true,
                work,
            )
        }
        #[cfg(feature = "layout-layered")]
        LineHopPass::Layered { edges, style } => {
            let Some(style) = style else {
                return Ok(HashMap::new());
            };
            work.charge_emit_work(edges.len())?;
            let mut inputs = Vec::new();
            inputs
                .try_reserve_exact(edges.len())
                .map_err(|_| Error::layout_allocation_failed("layered"))?;
            for edge in edges.iter().filter(|edge| edge.points.len() >= 2) {
                let edge_spec = spec(edge)?;
                inputs.push(LineHopEdge {
                    id: &edge.id,
                    points: &edge.points,
                    curve: edge_spec.curve,
                    arrow_type_start: edge_spec.arrow_type_start,
                    arrow_type_end: edge_spec.arrow_type_end,
                });
            }
            let overrides = layered_route::line_hops(&inputs, style, work)?;
            collect_override_map(overrides, |index| inputs[index].id, "layered", true, work)
        }
        #[cfg(feature = "diagram-er")]
        LineHopPass::Swimlane { edges, style } => {
            let overrides = line_hop_overrides(
                &edges,
                LineHopConfig {
                    jump_radius: 6.0,
                    jump_style: style,
                },
                |_| true,
                work,
            )?;
            collect_override_map(overrides, |index| edges[index].id, "swimlane", false, work)
        }
    }
}

fn collect_override_map<'a>(
    overrides: Vec<(usize, String)>,
    edge_id: impl Fn(usize) -> &'a str,
    backend: &'static str,
    charge_paths: bool,
    work: &OperationWorkMeter,
) -> Result<HashMap<&'a str, String>> {
    let mut paths = HashMap::new();
    paths
        .try_reserve(overrides.len())
        .map_err(|_| Error::layout_allocation_failed(backend))?;
    for (index, path) in overrides {
        if charge_paths {
            work.charge_emit_work(path.len())?;
        }
        paths.insert(edge_id(index), path);
    }
    Ok(paths)
}
