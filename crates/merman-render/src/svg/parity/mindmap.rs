use merman_model::{family::DiagramFamilyId, presentation::PresentationConfig};
use merman_render_core::root_svg::RootedSvg;
use merman_render_graph::mindmap::{MindmapSvgContext, render_mindmap_diagram_svg_for_target};

use super::SvgExecution;
use crate::{Result, family::MindmapFamilyArtifact};

#[cfg(feature = "native-compact")]
#[allow(dead_code)]
pub(crate) fn with_native_compact_scene<T>(
    artifact: &MindmapFamilyArtifact<'_>,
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
        return Err(unsupported("mindmap-diagnostics"));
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
        (None, Some(Paint::LinearGradient(_))) => return Err(unsupported("mindmap-canvas-paint")),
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
        return Err(unsupported("mindmap-canvas-texture"));
    }

    let diagram_id = options.diagram_id_or("mindmap");
    merman_render_graph::mindmap::with_native_compact_scene(
        artifact.semantic(),
        &metadata.effective_config,
        artifact.layout(),
        &MindmapSvgContext {
            diagram_id,
            viewport: options.root_viewport(DiagramFamilyId::MINDMAP, diagram_id),
            text_measurer: options.text_measurer(),
            math_renderer: options.math_renderer(),
            work_meter: options.work_meter(),
            timing: options.timing(),
        },
        metadata.title.as_deref(),
        canvas,
        session.allows_trusted_theme_css(),
        visit,
    )
}

pub(super) fn render_mindmap(
    artifact: &MindmapFamilyArtifact<'_>,
    config: &PresentationConfig,
    title: Option<&str>,
    options: &SvgExecution<'_>,
) -> Result<RootedSvg> {
    let diagram_id = options.diagram_id_or("mindmap");
    render_mindmap_diagram_svg_for_target(
        artifact.semantic(),
        config,
        artifact.layout(),
        MindmapSvgContext {
            diagram_id,
            viewport: options.root_viewport(DiagramFamilyId::MINDMAP, diagram_id),
            text_measurer: options.text_measurer(),
            math_renderer: options.math_renderer(),
            work_meter: options.work_meter(),
            timing: options.timing(),
        },
        title,
        options.generation == crate::svg::SvgGeneration::Full,
    )
}
