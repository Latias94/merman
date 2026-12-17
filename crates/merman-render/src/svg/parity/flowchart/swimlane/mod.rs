use super::*;

#[cfg(all(feature = "diagram-swimlane", feature = "native-compact"))]
#[allow(dead_code)]
pub(crate) fn with_native_compact_swimlane_scene<T>(
    artifact: &crate::family::FlowchartFamilyArtifact<SwimlaneLayout>,
    metadata: &merman_model::presentation::PresentationMetadata,
    options: &SvgExecution<'_>,
    include_interactions: bool,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
) -> Result<T> {
    let layout = artifact.pair().layout();
    let projected = adapt_swimlane_layout(layout);
    let request = artifact.svg_request(
        metadata,
        svg_layout(&projected),
        Some(swimlane_svg_layout(layout)),
    )?;
    with_compact_request(request, options, include_interactions, visit)
}

#[cfg(all(
    feature = "diagram-swimlane",
    feature = "native-compact",
    any(feature = "layout-grid", feature = "layout-layered")
))]
#[allow(dead_code)]
pub(crate) fn with_native_compact_swimlane_flowchart_scene<T>(
    artifact: &crate::family::FlowchartFamilyArtifact<FlowchartLayout>,
    metadata: &merman_model::presentation::PresentationMetadata,
    options: &SvgExecution<'_>,
    include_interactions: bool,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
) -> Result<T> {
    let request = artifact.svg_request(metadata, svg_layout(artifact.pair().layout()), None)?;
    with_compact_request(request, options, include_interactions, visit)
}

#[cfg(all(feature = "diagram-swimlane", feature = "native-compact"))]
use merman_render_core::paint_scene::{PaintScene, SceneEdgeLayers};

#[cfg(all(feature = "diagram-swimlane", feature = "native-compact"))]
fn with_compact_request<T>(
    request: merman_render_flow::svg::FlowchartSvgModelRequest<'_>,
    options: &SvgExecution<'_>,
    include_interactions: bool,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
) -> Result<T> {
    let debug = options.debug;
    let session = options.family.session();
    merman_render_flow::svg::with_swimlane_compact_scene(
        request,
        &svg_services(options),
        debug.include_edges
            && debug.include_nodes
            && debug.include_clusters
            && !debug.include_cluster_debug_markers
            && !debug.include_edge_id_labels
            && !debug.include_timing_diagnostics
            && debug.flowchart_edge_trace.is_none(),
        session.allows_trusted_theme_css(),
        include_interactions,
        session.native_math_fallback(),
        visit,
    )
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
pub(in crate::svg::parity) fn render_swimlane_svg_artifact(
    artifact: &crate::family::FlowchartFamilyArtifact<SwimlaneLayout>,
    metadata: &merman_model::presentation::PresentationMetadata,
    options: &SvgExecution<'_>,
) -> Result<root_svg::RootedSvg> {
    let layout = artifact.pair().layout();
    let flowchart_layout = adapt_swimlane_layout(layout);
    merman_render_flow::svg::render_parity(
        artifact.svg_request(
            metadata,
            svg_layout(&flowchart_layout),
            Some(swimlane_svg_layout(layout)),
        )?,
        &svg_services(options),
    )
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
pub(in crate::svg::parity) fn swimlane_edge_geometry(
    artifact: &crate::family::FlowchartFamilyArtifact<SwimlaneLayout>,
    metadata: &merman_model::presentation::PresentationMetadata,
    options: &SvgExecution<'_>,
) -> Result<Vec<crate::model::EdgePaintGeometry>> {
    let layout = artifact.pair().layout();
    let flowchart_layout = adapt_swimlane_layout(layout);
    merman_render_flow::svg::edge_geometry(
        artifact.svg_request(
            metadata,
            svg_layout(&flowchart_layout),
            Some(swimlane_svg_layout(layout)),
        )?,
        &svg_services(options),
    )
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
fn adapt_swimlane_layout(layout: &SwimlaneLayout) -> FlowchartLayout {
    let (nodes, edges, clusters) = merman_render_flow::svg::project_swimlane_layout(
        &layout.nodes,
        &layout.edges,
        &layout.lanes,
        layout.direction,
        layout.has_canonical_routes(),
    );

    let route_contract = crate::graph_layout::RouteContract::Swimlane;
    #[cfg(feature = "layout-shoal-flat")]
    let route_contract = layout
        .shoal
        .as_ref()
        .map_or(route_contract, |shoal| shoal.routes.clone());
    FlowchartLayout {
        nodes,
        shape_geometries: Vec::new(),
        edges,
        edge_owners: layout.edge_owners.clone(),
        clusters,
        bounds: layout.bounds.clone(),
        // Swimlane supplies its node schedule through the prepared node inventory.
        dom_node_order_by_root: Default::default(),
        route_contract,
        placement: Default::default(),
        uses_elk_adapter_dom: false,
    }
}
