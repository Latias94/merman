//! Supplies the selected route and operation environment to the graph renderer.

use crate::{DiagramFamilyId, Result, er::ErRoutes, model::ErDiagramLayout};
use merman_model::{families::er::ErDiagramModel, presentation::PresentationConfig};
use merman_render_core::{root_svg::RootedSvg, text::TextMeasurer};
#[cfg(not(feature = "layout-shoal-flat"))]
use merman_render_graph::er::render_er_diagram_svg_model as write_er_svg;
#[cfg(feature = "layout-shoal-flat")]
use merman_render_graph::er::render_er_diagram_svg_model_with_title_overlays as write_er_svg;
#[cfg(feature = "layout-shoal-flat")]
use merman_render_graph::er::{ErCanonicalEdge, ErCssBinding};
use merman_render_graph::er::{ErEntityThemePlan, ErSvgContext, ErSvgRoute};
use merman_theme_contract::v2::{Paint, Texture};

use super::super::SvgExecution;

#[cfg(feature = "layout-shoal-flat")]
mod canonical;

#[cfg(feature = "layout-shoal-flat")]
fn er_canonical_edge_painter<'a>(
    routes: &'a crate::graph_layout::canonical::CanonicalRoutes,
    binding: &'a ErCssBinding,
    work_meter: &'a crate::resources::OperationWorkMeter,
) -> impl for<'points> Fn(
    &merman_render_core::LayoutEdge,
    kurbo::Vec2,
    &merman_render_core::rough_svg::RoughRandomness,
    &'points mut merman_render_core::route_paint::CanonicalPaintScratch,
) -> Result<ErCanonicalEdge<'points>>
+ 'a {
    move |edge, translation, randomness, scratch| {
        let painted = canonical::paint_edge(
            routes,
            edge,
            translation,
            binding,
            work_meter,
            randomness,
            scratch,
        )?;
        Ok(ErCanonicalEdge {
            d: painted.d,
            points: painted.points,
            bounds: painted.bounds,
        })
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "Layout, route metadata, and the resolved terminal theme have distinct owners."
)]
pub(crate) fn render_er_diagram_svg_model(
    layout: &ErDiagramLayout,
    routes: &ErRoutes,
    model: &ErDiagramModel,
    entity_theme: &ErEntityThemePlan,
    effective_config: &PresentationConfig,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: &SvgExecution<'_>,
) -> Result<RootedSvg> {
    with_er_svg_context(entity_theme, routes, options, |context, _title_overlays| {
        write_er_svg(
            layout.svg_layout(),
            model,
            entity_theme,
            effective_config,
            diagram_title,
            measurer,
            context,
            #[cfg(feature = "layout-shoal-flat")]
            _title_overlays.0,
            #[cfg(feature = "layout-shoal-flat")]
            _title_overlays.1,
        )
    })
}

#[cfg(feature = "layout-shoal-flat")]
type ErTitleCutouts<'a> = (&'a [kurbo::Rect], &'a rustc_hash::FxHashSet<String>);
#[cfg(not(feature = "layout-shoal-flat"))]
type ErTitleCutouts<'a> = ();

fn with_er_svg_context<T>(
    entity_theme: &ErEntityThemePlan,
    routes: &ErRoutes,
    options: &SvgExecution<'_>,
    visit: impl FnOnce(&ErSvgContext<'_>, ErTitleCutouts<'_>) -> Result<T>,
) -> Result<T> {
    let diagram_id = options.diagram_id_or("merman");
    let binding = entity_theme.css_binding();
    let work_meter = options.work_meter();
    #[cfg(feature = "layout-shoal-flat")]
    let canonical_painter;
    #[cfg(feature = "layout-shoal-flat")]
    let empty_struck = rustc_hash::FxHashSet::default();
    #[cfg(feature = "layout-shoal-flat")]
    let title_cutouts: ErTitleCutouts<'_>;
    #[cfg(not(feature = "layout-shoal-flat"))]
    let title_cutouts: ErTitleCutouts<'_> = ();
    let route = match routes {
        ErRoutes::Prepared(plan) => {
            #[cfg(feature = "layout-shoal-flat")]
            {
                title_cutouts = (&[], &empty_struck);
            }
            ErSvgRoute::Prepared(plan)
        }
        #[cfg(feature = "layout-shoal-flat")]
        ErRoutes::Canonical(routes) => {
            canonical_painter = er_canonical_edge_painter(routes, binding, work_meter);
            title_cutouts = (&routes.title_cutouts, &routes.struck_group_titles);
            ErSvgRoute::Canonical(&canonical_painter)
        }
    };
    let rough_randomness =
        options.rough_randomness(binding.render_settings.hand_drawn_seed, "render.er.roughjs");
    let session = options.family.session();
    let canvas_background = session.canvas_background().or_else(|| {
        options
            .native_family_theme()
            .and_then(|theme| match theme.roles.canvas {
                Paint::Solid(color) => Some(color),
                Paint::LinearGradient(_) => None,
            })
    });
    let canvas_has_texture = canvas_background.is_none_or(|color| color.channels()[3] != 0)
        && session.native_theme().is_some_and(|theme| {
            theme
                .resolved()
                .canvas()
                .textures
                .iter()
                .any(|texture| !matches!(texture, Texture::None))
        });
    let context = ErSvgContext {
        diagram_id,
        viewport: options.root_viewport(DiagramFamilyId::ER, diagram_id),
        canvas_background,
        canvas_has_texture,
        route,
        work_meter,
        rough_randomness: &rough_randomness,
        include_edges: options.debug.include_edges,
        viewbox_padding: options.viewbox_padding,
    };
    visit(&context, title_cutouts)
}

#[cfg(feature = "native-compact")]
pub(crate) fn with_native_compact_scene<T>(
    artifact: &crate::family::ErFamilyArtifact<'_>,
    metadata: &merman_model::presentation::PresentationMetadata,
    execution: &SvgExecution<'_>,
    _include_interactions: bool,
    visit: impl FnOnce(
        &merman_render_core::paint_scene::PaintScene<'_>,
        merman_render_core::paint_scene::SceneEdgeLayers<'_>,
        merman_render_core::svg_css::SvgId<'_>,
    ) -> Result<T>,
) -> Result<T> {
    use merman_render_graph::er::{ErCompactRequest, with_native_compact_scene};

    let theme = artifact.entity_theme();
    let debug = execution.debug;
    let standard_debug = debug.include_edges
        && debug.include_nodes
        && debug.include_clusters
        && !debug.include_cluster_debug_markers
        && !debug.include_edge_id_labels
        && !debug.include_timing_diagnostics
        && debug.flowchart_edge_trace.is_none();
    with_er_svg_context(
        theme,
        artifact.routes(),
        execution,
        |context, _title_cutouts| {
            with_native_compact_scene(
                ErCompactRequest {
                    layout: artifact.pair().layout().svg_layout(),
                    model: artifact.render_model(),
                    entity_theme: theme,
                    config: &metadata.effective_config,
                    diagram_title: metadata.title.as_deref(),
                    native_theme: execution.native_family_theme(),
                    standard_debug,
                    trusted_theme_css: execution.family.session().allows_trusted_theme_css(),
                    #[cfg(feature = "layout-shoal-flat")]
                    title_cutouts: _title_cutouts.0,
                },
                execution.text_measurer(),
                context,
                visit,
            )
        },
    )
}
