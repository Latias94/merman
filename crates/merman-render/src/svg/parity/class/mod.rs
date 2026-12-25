//! Supplies Class layout routes and operation context to the graph SVG writer.

use super::SvgExecution;
use crate::{DiagramFamilyId, Result, class::ClassRoutes, family::ClassFamilyArtifact};
use merman_model::presentation::PresentationConfig;
use merman_render_core::{root_svg::RootedSvg, text::TextMeasurer};
#[cfg(not(feature = "layout-shoal-flat"))]
use merman_render_graph::class::render_class_diagram_svg_model_with_config as write_class_svg;
#[cfg(feature = "layout-shoal-flat")]
use merman_render_graph::class::render_class_diagram_svg_with_title_overlays as write_class_svg;
use merman_render_graph::class::{ClassSvgContext, ClassSvgRoute};

#[cfg(feature = "layout-shoal-flat")]
pub(crate) use merman_render_graph::class::class_canonical_marker;
#[cfg(feature = "layout-shoal-flat")]
use merman_render_graph::class::{ClassCanonicalEdge, ClassCanonicalRoutes};

#[cfg(feature = "layout-shoal-flat")]
type ClassTitleCutouts<'a> = (&'a [kurbo::Rect], &'a rustc_hash::FxHashSet<String>);
#[cfg(not(feature = "layout-shoal-flat"))]
type ClassTitleCutouts<'a> = ();

pub(super) fn render(
    artifact: &ClassFamilyArtifact<'_>,
    effective_config: &PresentationConfig,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: &SvgExecution<'_>,
) -> Result<RootedSvg> {
    with_class_svg_context(artifact, options, |context, title_cutouts| {
        #[cfg(not(feature = "layout-shoal-flat"))]
        let _ = title_cutouts;
        write_class_svg(
            artifact.pair().layout(),
            artifact.pair().semantic(),
            artifact.render_plan(),
            effective_config,
            diagram_title,
            measurer,
            context,
            #[cfg(feature = "layout-shoal-flat")]
            title_cutouts.0,
            #[cfg(feature = "layout-shoal-flat")]
            title_cutouts.1,
        )
    })
}

fn with_class_svg_context<T>(
    artifact: &ClassFamilyArtifact<'_>,
    options: &SvgExecution<'_>,
    visit: impl FnOnce(ClassSvgContext<'_>, ClassTitleCutouts<'_>) -> Result<T>,
) -> Result<T> {
    let diagram_id = options.diagram_id_or("merman");
    let work_meter = options.work_meter();
    #[cfg(feature = "layout-shoal-flat")]
    let paint;
    #[cfg(feature = "layout-shoal-flat")]
    let canonical;
    #[cfg(feature = "layout-shoal-flat")]
    let empty_struck = rustc_hash::FxHashSet::default();
    #[cfg(feature = "layout-shoal-flat")]
    let title_cutouts: ClassTitleCutouts<'_>;
    let route = match artifact.routes() {
        ClassRoutes::Prepared(plan) => {
            #[cfg(feature = "layout-shoal-flat")]
            {
                title_cutouts = (&[], &empty_struck);
            }
            ClassSvgRoute::Prepared(plan)
        }
        #[cfg(feature = "layout-shoal-flat")]
        ClassRoutes::Canonical(routes) => {
            paint = |edge: &merman_render_core::LayoutEdge,
                     translation,
                     stroke_outset,
                     style,
                     scratch: &mut merman_render_core::route_paint::CanonicalPaintScratch| {
                let painted = routes.paint_with_scratch(
                    edge,
                    translation,
                    stroke_outset,
                    style,
                    work_meter,
                    scratch,
                )?;
                Ok(ClassCanonicalEdge {
                    path: painted.path,
                    marker_points: painted.marker_points,
                    data_points: painted.data_points,
                    markers: painted.markers,
                })
            };
            canonical = ClassCanonicalRoutes {
                paint: &paint,
                #[cfg(not(feature = "rough-svg"))]
                rough_stroke: |_, _, _, _| Err(crate::family::missing_rough_svg("class")),
                #[cfg(feature = "rough-svg")]
                rough_stroke: merman_render_core::rough_svg::constrained_rough_edge_path,
            };
            title_cutouts = (&routes.title_cutouts, &routes.struck_group_titles);
            ClassSvgRoute::Canonical(&canonical)
        }
    };
    let render_plan = artifact.render_plan();
    let context = ClassSvgContext {
        diagram_id,
        viewport: options.root_viewport(DiagramFamilyId::CLASS, diagram_id),
        work_meter,
        math_renderer: options.math_renderer(),
        timing: options.timing(),
        hand_drawn_seed: options.rough_randomness(
            render_plan
                .hand_drawn_seed()
                .unwrap_or(options.seed() as f64),
            "render.class.roughjs",
        ),
        route,
    };
    visit(
        context,
        #[cfg(feature = "layout-shoal-flat")]
        title_cutouts,
        #[cfg(not(feature = "layout-shoal-flat"))]
        (),
    )
}

#[cfg(all(
    feature = "native-compact",
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal-flat",
        feature = "layout-grid",
        feature = "layout-layered"
    )
))]
pub(crate) fn with_native_compact_scene<T>(
    artifact: &ClassFamilyArtifact<'_>,
    metadata: &merman_model::presentation::PresentationMetadata,
    execution: &SvgExecution<'_>,
    include_interactions: bool,
    visit: impl FnOnce(
        &merman_render_core::paint_scene::PaintScene<'_>,
        merman_render_core::paint_scene::SceneEdgeLayers<'_>,
        merman_render_core::svg_css::SvgId<'_>,
    ) -> Result<T>,
) -> Result<T> {
    let session = execution.family.session();
    let debug = execution.debug;
    let options = merman_render_graph::class::ClassCompactOptions {
        native: execution.native_family_theme(),
        native_canvas: session
            .native_theme()
            .map(|theme| theme.resolved().canvas()),
        canvas_background: session.canvas_background(),
        standard_debug: debug.include_edges
            && debug.include_nodes
            && debug.include_clusters
            && !debug.include_cluster_debug_markers
            && !debug.include_edge_id_labels
            && !debug.include_timing_diagnostics
            && debug.flowchart_edge_trace.is_none(),
        trusted_theme_css: session.allows_trusted_theme_css(),
        include_interactions,
    };
    with_class_svg_context(artifact, execution, |context, title_cutouts| {
        #[cfg(not(feature = "layout-shoal-flat"))]
        let _ = title_cutouts;
        merman_render_graph::class::with_native_compact_scene(
            merman_render_graph::class::ClassCompactRequest {
                layout: artifact.pair().layout(),
                model: artifact.pair().semantic(),
                plan: artifact.render_plan(),
                config: &metadata.effective_config,
                title: metadata.title.as_deref(),
                options,
                #[cfg(feature = "layout-shoal-flat")]
                title_cutouts: title_cutouts.0,
            },
            execution.text_measurer(),
            &context,
            visit,
        )
    })
}
