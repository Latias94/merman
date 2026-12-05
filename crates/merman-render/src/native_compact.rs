//! Shared compact scene output dispatch.

use crate::{Error, Result};
#[cfg(feature = "native-compact")]
use crate::{
    family::FamilyExecutionView,
    svg::{SvgDebugOptions, SvgExecution, SvgRenderOptions},
};
use merman_render_core::svg_css::SvgId;

#[cfg(feature = "native-compact")]
pub(crate) fn render_native_compact_family_artifact(
    family: &crate::family::BuiltinFamilyArtifact,
    metadata: &merman_model::presentation::PresentationMetadata,
    family_execution: FamilyExecutionView<'_>,
    options: &SvgRenderOptions,
    debug: &SvgDebugOptions,
) -> Result<(String, f64)> {
    let session = family_execution.session();
    let (svg, viewport_width) = with_native_compact_family_scene(
        family,
        metadata,
        family_execution,
        options,
        debug,
        false,
        |scene, layers, id| {
            let svg = merman_render_core::paint_scene::write_svg_with_edge_layers(
                scene,
                id,
                session.work_meter(),
                layers,
            )?;
            let width = merman_render_core::number_format::canonicalize_number(
                scene.viewport.view_box.width,
            );
            Ok((svg, width))
        },
    )?;
    // `SceneSvgWriter` emits closed-vocabulary typed XML, enforces `BoundedSvgOutput` byte
    // ceilings, and checks every emitted element against `preflight_svg_element_count`.
    // Keep the full `quick_xml` round-trip cross-check in debug/test builds while matching
    // `MermaidV12Parity`'s identity pipeline in release builds.
    #[cfg(debug_assertions)]
    crate::svg::pipeline::validate_native_compact_svg(&svg, session)?;
    Ok((svg, viewport_width))
}

#[cfg(feature = "native-compact")]
pub(crate) fn with_native_compact_family_scene<T>(
    family: &crate::family::BuiltinFamilyArtifact,
    metadata: &merman_model::presentation::PresentationMetadata,
    family_execution: FamilyExecutionView<'_>,
    options: &SvgRenderOptions,
    debug: &SvgDebugOptions,
    include_interactions: bool,
    visit: impl FnOnce(
        &merman_render_core::paint_scene::PaintScene<'_>,
        merman_render_core::paint_scene::SceneEdgeLayers<'_>,
        SvgId<'_>,
    ) -> Result<T>,
) -> Result<T> {
    let _ = (&metadata, &include_interactions, &visit);
    let execution = SvgExecution::new(options, debug, family_execution)?;
    let result = match family {
        #[cfg(feature = "diagram-sequence")]
        crate::family::BuiltinFamilyArtifact::Sequence(pair) => {
            use crate::svg::parity::sequence::compact::{
                SequenceCompactError, with_sequence_compact_scene,
            };

            with_sequence_compact_scene(
                pair.layout(),
                pair.semantic(),
                &metadata.effective_config,
                &execution,
                visit,
            )
            .map_err(|error| match error {
                SequenceCompactError::Render(error) => error,
                SequenceCompactError::Unsupported(reason) => Error::UnsupportedSvgOutputProfile {
                    profile: crate::svg::SvgOutputProfile::NativeCompact,
                    reason,
                },
            })
        }
        #[cfg(all(
            feature = "diagram-flowchart",
            any(
                feature = "layout-dagre",
                feature = "layout-elk",
                feature = "layout-shoal-flat"
            )
        ))]
        crate::family::BuiltinFamilyArtifact::Flowchart(artifact) => {
            crate::svg::parity::flowchart::with_native_compact_flowchart_scene(
                artifact,
                metadata,
                &execution,
                include_interactions,
                visit,
            )
        }
        #[cfg(all(
            feature = "diagram-class",
            any(
                feature = "layout-dagre",
                feature = "layout-elk",
                feature = "layout-shoal-flat",
                feature = "layout-grid",
                feature = "layout-layered"
            )
        ))]
        crate::family::BuiltinFamilyArtifact::Class(artifact) => {
            crate::svg::parity::class::with_native_compact_scene(
                artifact,
                metadata,
                &execution,
                include_interactions,
                visit,
            )
        }
        #[cfg(all(
            feature = "diagram-state",
            any(
                feature = "layout-dagre",
                feature = "layout-elk",
                feature = "layout-shoal-flat",
                feature = "layout-grid",
                feature = "layout-layered"
            )
        ))]
        crate::family::BuiltinFamilyArtifact::State(artifact) => {
            crate::svg::parity::state::with_native_compact_scene(
                artifact,
                metadata,
                &execution,
                include_interactions,
                visit,
            )
        }
        #[cfg(feature = "diagram-er")]
        crate::family::BuiltinFamilyArtifact::Er(artifact) => {
            crate::svg::parity::er::with_native_compact_scene(
                artifact,
                metadata,
                &execution,
                include_interactions,
                visit,
            )
        }
        _ => Err(crate::family::compact_family_unavailable()),
    };
    execution.finish_diagram_id_projection()?;
    result
}

#[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
use crate::{
    LayoutAdaptation, LayoutOptions,
    environment::{RenderSession, TextMeasurementPhase},
    scene_options::{SvgRenderOptions as SceneOptions, normalize_svg_render_options},
};
#[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
use merman_model::{
    OperationPhase,
    presentation::{PresentationDiagram, RenderSemanticModel},
};
#[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
use merman_render_core::{
    paint_scene::{PaintScene, SceneEdgeLayers},
    svg_css::SvgDiagramIdProjection,
    svg_output::SvgOutputProfile,
};

#[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
fn unsupported_compact(reason: &'static str) -> Error {
    Error::UnsupportedSvgOutputProfile {
        profile: SvgOutputProfile::NativeCompact,
        reason,
    }
}

/// Builds a borrowing scene for a selected lean family. All preparation and projection share the
/// same operation session, ID accounting, measurement routes, and work meter.
#[doc(hidden)]
#[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
pub fn with_lean_family_scene<T>(
    parsed: &PresentationDiagram,
    layout: &LayoutOptions,
    options: &SceneOptions,
    session: RenderSession,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>, &RenderSession) -> Result<T>,
) -> Result<T> {
    session.checkpoint(OperationPhase::Layout)?;
    if session.portability_requirement()
        == crate::theme::ThemePortabilityRequirement::RequirePortable
    {
        return Err(Error::PortabilityUnavailableForTarget {
            target: "lean-scene",
        });
    }
    if session.native_theme().is_some() {
        return Err(unsupported_compact("native-theme"));
    }
    if layout.fold_wide_ranks || layout.capture_shoal_frame || layout.previous_shoal_frame.is_some()
    {
        return Err(unsupported_compact("shoal-layout-options"));
    }
    let metadata = parsed.metadata();
    let options = normalize_svg_render_options(options, &session)?;
    if !options.viewbox_padding.is_finite() || options.viewbox_padding < 0.0 {
        return Err(unsupported_compact("viewbox-padding"));
    }
    #[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
    let session = {
        let mut session = session;
        if parsed.family_id() == Some(crate::DiagramFamilyId::FLOWCHART) {
            session.use_shoal_text_widths();
        }
        session
    };
    let meter = session.work_meter();
    let projection = SvgDiagramIdProjection::new(meter.as_ref());
    let diagram_id = SvgId::new(options.diagram_id.as_deref().unwrap_or("merman"))
        .ok_or_else(|| Error::InvalidModel {
            message: "invalid normalized diagram ID".into(),
        })?
        .with_projection(&projection);
    let layout_measurer =
        session.controlled_text_measurer(TextMeasurementPhase::Layout, OperationPhase::Layout);
    let fit_width = match layout.adaptation {
        LayoutAdaptation::None => None,
        LayoutAdaptation::FitWidth
            if layout.container_width.is_finite() && layout.container_width > 0.0 =>
        {
            Some(layout.container_width)
        }
        LayoutAdaptation::FitWidth => return Err(Error::InvalidAdaptationWidth),
    };
    let result = match parsed.model() {
        #[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
        RenderSemanticModel::Flowchart(model) => {
            if metadata
                .effective_config
                .get_str("layout")
                .is_some_and(|backend| backend != "shoal")
            {
                return Err(unsupported_compact("flowchart-requires-shoal"));
            }
            if !session.supports_capability(crate::RenderCapability::LayoutShoal) {
                return Err(Error::MissingCapability {
                    capability: crate::RenderCapability::LayoutShoal,
                    diagram_type: metadata.diagram_type.clone(),
                });
            }
            let fit_width = if !cfg!(feature = "layout-shoal") && layout.adaptation_if_supported {
                None
            } else {
                fit_width
            };
            let context = parsed
                .render_context()
                .flowchart_render_context()
                .ok_or_else(|| Error::InvalidModel {
                    message: "missing flowchart render context".into(),
                })?;
            merman_render_flow::lean::with_compact_scene(
                model,
                context,
                metadata,
                &layout_measurer,
                diagram_id,
                meter,
                fit_width,
                options.viewbox_padding,
                session.canvas_background(),
                |scene, layers, id| visit(scene, layers, id, &session),
            )
        }
        #[cfg(all(feature = "lean-flowchart", not(feature = "layout-shoal-flat")))]
        RenderSemanticModel::Flowchart(_) => Err(Error::MissingCapability {
            capability: crate::RenderCapability::LayoutShoal,
            diagram_type: metadata.diagram_type.clone(),
        }),
        #[cfg(feature = "lean-sequence")]
        RenderSemanticModel::Sequence(model) => {
            if fit_width.is_some() && !layout.adaptation_if_supported {
                return Err(Error::UnsupportedLayoutAdaptation {
                    adaptation: "fit-width",
                    diagram_type: metadata.diagram_type.clone(),
                });
            }
            let emit_measurer = session
                .controlled_text_measurer(TextMeasurementPhase::SvgBBox, OperationPhase::Emit);
            merman_render_sequence::lean::with_compact_scene(
                model,
                metadata,
                &layout_measurer,
                &emit_measurer,
                diagram_id,
                meter,
                session.canvas_background(),
                |scene, layers, id| visit(scene, layers, id, &session),
            )
        }
        _ => Err(unsupported_compact("diagram-family")),
    };
    // Preserve a terminal ID/operation accounting error observed during the family's projection.
    projection.finish()?;
    session.checkpoint(OperationPhase::Emit)?;
    result
}

#[cfg(feature = "lean-compact-svg")]
#[doc(hidden)]
pub fn render_lean_compact_svg(
    parsed: &PresentationDiagram,
    layout: &LayoutOptions,
    options: &SceneOptions,
    session: RenderSession,
) -> Result<String> {
    with_lean_family_scene(
        parsed,
        layout,
        options,
        session,
        |scene, layers, id, session| {
            merman_render_core::paint_scene::write_svg_with_edge_layers(
                scene,
                id,
                session.work_meter(),
                layers,
            )
        },
    )
}

#[cfg(feature = "lean-draw-list")]
#[doc(hidden)]
pub fn render_lean_draw_list(
    parsed: &PresentationDiagram,
    layout: &LayoutOptions,
    options: &SceneOptions,
    draw_list_options: &crate::draw_list::DrawListOptions,
    session: RenderSession,
) -> Result<crate::draw_list::DrawList> {
    let family = parsed
        .family_id()
        .ok_or_else(|| unsupported_compact("diagram-family"))?;
    with_lean_family_scene(
        parsed,
        layout,
        options,
        session,
        |scene, layers, _, session| {
            crate::draw_list::DrawList::from_paint_scene_with_options(
                family.as_str(),
                scene,
                layers,
                draw_list_options,
                session.work_meter(),
            )
        },
    )
}
