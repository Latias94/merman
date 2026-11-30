//! Supplies Class layout routes and operation context to the graph SVG writer.

use super::SvgExecution;
use crate::{DiagramFamilyId, Result, class::ClassRoutes, family::ClassFamilyArtifact};
use merman_model::presentation::PresentationConfig;
use merman_render_core::{root_svg::RootedSvg, text::TextMeasurer};
#[cfg(not(feature = "layout-shoal"))]
use merman_render_graph::class::render_class_diagram_svg_model_with_config as write_class_svg;
#[cfg(feature = "layout-shoal")]
use merman_render_graph::class::render_class_diagram_svg_with_title_cutouts as write_class_svg;
use merman_render_graph::class::{ClassSvgContext, ClassSvgRoute};

#[cfg(feature = "layout-shoal")]
pub(crate) use merman_render_graph::class::class_canonical_marker;
#[cfg(feature = "layout-shoal")]
use merman_render_graph::class::{ClassCanonicalEdge, ClassCanonicalRoutes};

pub(super) fn render(
    artifact: &ClassFamilyArtifact<'_>,
    effective_config: &PresentationConfig,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: &SvgExecution<'_>,
) -> Result<RootedSvg> {
    let diagram_id = options.diagram_id_or("merman");
    let work_meter = options.work_meter();
    #[cfg(feature = "layout-shoal")]
    let paint;
    #[cfg(feature = "layout-shoal")]
    let canonical;
    #[cfg(feature = "layout-shoal")]
    let title_cutouts: &[kurbo::Rect];
    let route = match artifact.routes() {
        ClassRoutes::Prepared(plan) => {
            #[cfg(feature = "layout-shoal")]
            {
                title_cutouts = &[];
            }
            ClassSvgRoute::Prepared(plan)
        }
        #[cfg(feature = "layout-shoal")]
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
                rough_stroke: merman_render_core::rough_svg::constrained_rough_edge_path,
            };
            title_cutouts = &routes.title_cutouts;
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
    write_class_svg(
        artifact.pair().layout(),
        artifact.pair().semantic(),
        render_plan,
        effective_config,
        diagram_title,
        measurer,
        context,
        #[cfg(feature = "layout-shoal")]
        title_cutouts,
    )
}
