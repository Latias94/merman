//! Supplies operation and canonical route data to the Usecase SVG provider.

use super::SvgExecution;
#[cfg(feature = "layout-shoal-flat")]
use crate::model::Bounds;
use crate::{Result, usecase::UsecasePreparedArtifact};
use merman_model::{
    families::usecase::UsecaseDiagramModel, family::DiagramFamilyId,
    presentation::PresentationConfig,
};
use merman_render_core::{root_svg::RootedSvg, text::TextMeasurer};
use merman_render_graph::usecase::{
    UsecaseSvgContext, render_usecase_diagram_svg_model as render_usecase,
};

#[cfg(feature = "layout-shoal-flat")]
mod canonical;

#[cfg(feature = "native-compact")]
pub(crate) fn with_native_compact_scene<T>(
    prepared: &UsecasePreparedArtifact,
    model: &UsecaseDiagramModel,
    metadata: &merman_model::presentation::PresentationMetadata,
    options: &SvgExecution<'_>,
    visit: impl FnOnce(
        &merman_render_core::paint_scene::PaintScene<'_>,
        merman_render_core::paint_scene::SceneEdgeLayers<'_>,
        merman_render_core::svg_css::SvgId<'_>,
    ) -> Result<T>,
) -> Result<T> {
    use merman_render_core::paint_scene::positioned::unsupported;
    use merman_theme_contract::v2::{Paint, Texture};

    let debug = options.debug;
    if !debug.include_nodes
        || !debug.include_edges
        || !debug.include_clusters
        || debug.include_cluster_debug_markers
        || debug.include_edge_id_labels
        || debug.include_timing_diagnostics
        || debug.flowchart_edge_trace.is_some()
    {
        return Err(unsupported("usecase-diagnostics"));
    }
    let session = options.family.session();
    let canvas = match (
        session.canvas_background(),
        options
            .native_family_theme()
            .map(|theme| &theme.roles.canvas),
    ) {
        (Some(color), _) => Some(color),
        (None, Some(Paint::Solid(color))) => Some(*color),
        (None, None) => None,
        (None, Some(Paint::LinearGradient(_))) => return Err(unsupported("usecase-canvas-paint")),
    };
    if canvas.is_some_and(|color| color.channels()[3] != 0)
        && session.native_theme().is_some_and(|theme| {
            theme
                .resolved()
                .canvas()
                .textures
                .iter()
                .any(|texture| !matches!(texture, Texture::None))
        })
    {
        return Err(unsupported("usecase-canvas-texture"));
    }

    let diagram_id = options.diagram_id_or("usecase");
    let config = &metadata.effective_config;
    #[cfg(feature = "layout-shoal-flat")]
    let paint_edges = |bounds: &mut Bounds| {
        canonical::prepare_edges(prepared, config.as_value(), bounds, options)
    };
    let context = UsecaseSvgContext::new(
        diagram_id,
        options.root_viewport(DiagramFamilyId::USECASE, diagram_id),
        options.work_meter(),
        session.operation_context(),
        options.native_family_theme(),
        options.icon_registry(),
    )
    .with_canvas_background(canvas);
    #[cfg(feature = "layout-shoal-flat")]
    let context = if let Some(canonical) = prepared.canonical_svg(&paint_edges) {
        context.with_canonical(canonical)
    } else {
        context
    };
    merman_render_graph::usecase::with_native_compact_scene(
        merman_render_graph::usecase::UsecaseCompactRequest {
            prepared: &prepared.prepared,
            model,
            config,
            diagram_title: metadata.title.as_deref(),
            trusted_theme_css: session.allows_trusted_theme_css(),
        },
        options.text_measurer(),
        &context,
        visit,
    )
}

pub(super) fn render_usecase_diagram_svg_model(
    prepared: &UsecasePreparedArtifact,
    model: &UsecaseDiagramModel,
    config: &PresentationConfig,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: &SvgExecution<'_>,
) -> Result<RootedSvg> {
    let diagram_id = options.diagram_id_or("usecase");
    #[cfg(feature = "layout-shoal-flat")]
    let paint_edges = |bounds: &mut Bounds| {
        canonical::prepare_edges(prepared, config.as_value(), bounds, options)
    };
    let context = UsecaseSvgContext::new(
        diagram_id,
        options.root_viewport(DiagramFamilyId::USECASE, diagram_id),
        options.work_meter(),
        options.family.session().operation_context(),
        options.native_family_theme(),
        options.icon_registry(),
    );
    #[cfg(feature = "layout-shoal-flat")]
    let context = if let Some(canonical) = prepared.canonical_svg(&paint_edges) {
        context.with_canonical(canonical)
    } else {
        context
    };
    render_usecase(
        &prepared.prepared,
        model,
        config,
        diagram_title,
        measurer,
        &context,
    )
}
