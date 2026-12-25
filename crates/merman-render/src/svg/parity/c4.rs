use merman_model::family::DiagramFamilyId;
use merman_render_core::root_svg::RootedSvg;
#[cfg(feature = "native-compact")]
use merman_render_core::svg_css::SvgId;
use merman_render_graph::c4::{C4SvgContext, render_c4_diagram_svg_typed as render_c4};

use super::SvgExecution;
use crate::{Result, family::C4FamilyArtifact};

#[cfg(all(test, feature = "layout-shoal"))]
mod tests;

fn build_context<'a>(
    #[cfg_attr(not(feature = "layout-shoal-flat"), allow(unused_variables))]
    artifact: &'a C4FamilyArtifact<'_>,
    options: &'a SvgExecution<'a>,
) -> (merman_render_core::svg_css::SvgId<'a>, C4SvgContext<'a>) {
    let diagram_id = options.diagram_id_or("merman");
    let canvas_background = options.family.session().canvas_background();
    #[cfg(feature = "layout-shoal-flat")]
    let canvas_background = canvas_background.or_else(|| {
        artifact.shoal()?;
        match &options.native_family_theme()?.roles.canvas {
            merman_theme_contract::v2::Paint::Solid(color) => Some(*color),
            merman_theme_contract::v2::Paint::LinearGradient(_) => None,
        }
    });
    let context = C4SvgContext::new(
        diagram_id,
        options.root_viewport(DiagramFamilyId::C4, diagram_id),
        canvas_background,
        options.work_meter(),
        options.family.session().operation_context(),
    )
    .with_legacy_boundary_measurer(options.text_measurer());
    #[cfg(feature = "layout-shoal-flat")]
    let context = {
        let text_measurer = options.text_measurer();
        match artifact.shoal() {
            Some(geometry) => context
                .with_shoal(geometry.routed(), text_measurer)
                .with_rough_centerlines(geometry.rough_centerlines()),
            None => context,
        }
    };
    (diagram_id, context)
}

pub(super) fn render(
    artifact: &C4FamilyArtifact<'_>,
    effective_config: &serde_json::Value,
    diagram_title: Option<&str>,
    options: &SvgExecution<'_>,
) -> Result<RootedSvg> {
    let (_diagram_id, context) = build_context(artifact, options);
    render_c4(
        artifact.pair().layout(),
        artifact.pair().semantic(),
        effective_config,
        diagram_title,
        context,
    )
}

#[cfg(feature = "native-compact")]
pub(crate) fn with_native_compact_c4_scene<T>(
    artifact: &C4FamilyArtifact<'_>,
    effective_config: &merman_model::presentation::PresentationConfig,
    diagram_title: Option<&str>,
    options: &SvgExecution<'_>,
    visit: impl FnOnce(
        &merman_render_core::paint_scene::PaintScene<'_>,
        merman_render_core::paint_scene::SceneEdgeLayers<'_>,
        SvgId<'_>,
    ) -> Result<T>,
) -> Result<T> {
    let (diagram_id, context) = build_context(artifact, options);
    merman_render_graph::c4::with_c4_compact_scene(
        artifact.pair().layout(),
        artifact.pair().semantic(),
        effective_config,
        diagram_title,
        &context,
        options.family.session().allows_trusted_theme_css(),
        |scene| visit(scene, Default::default(), diagram_id),
    )
}
