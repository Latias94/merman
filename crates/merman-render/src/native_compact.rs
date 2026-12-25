//! Shared compact scene output dispatch.

use crate::Result;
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
    #[cfg(all(debug_assertions, feature = "parity-svg"))]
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
                SequenceCompactError::Unsupported(reason) => {
                    crate::Error::UnsupportedSvgOutputProfile {
                        profile: crate::svg::SvgOutputProfile::NativeCompact,
                        reason,
                    }
                }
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
            feature = "diagram-agentflow",
            any(
                feature = "layout-dagre",
                feature = "layout-elk",
                feature = "layout-shoal-flat"
            )
        ))]
        crate::family::BuiltinFamilyArtifact::Agentflow { flow, .. } => {
            crate::svg::parity::flowchart::with_native_compact_flowchart_scene(
                flow,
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
        #[cfg(feature = "diagram-kanban")]
        crate::family::BuiltinFamilyArtifact::Kanban(pair) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("merman");
            merman_render_structured::kanban::with_kanban_compact_scene(
                pair.layout(),
                &metadata.effective_config,
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                include_interactions,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-packet")]
        crate::family::BuiltinFamilyArtifact::Packet(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("merman");
            merman_render_structured::packet::with_packet_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                metadata.title.as_deref(),
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-quadrant-chart")]
        crate::family::BuiltinFamilyArtifact::QuadrantChart(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("merman");
            merman_render_charts::quadrantchart::with_quadrantchart_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.point_theme(),
                &metadata.effective_config,
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-xychart")]
        crate::family::BuiltinFamilyArtifact::XyChart(artifact) => {
            use merman_render_charts::xychart::{XyChartSvgContext, with_xychart_compact_scene};
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("xychart");
            let context = XyChartSvgContext {
                diagram_id: id,
                viewport: execution.root_viewport(execution.family_id(), id),
                work_meter: execution.work_meter(),
                native_theme: execution.native_family_theme(),
                canvas_background: execution.family.session().canvas_background(),
                export_backdrop: execution.family.session().export_backdrop(),
            };
            with_xychart_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                &context,
                canvas,
                execution.text_measurer(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-pie")]
        crate::family::BuiltinFamilyArtifact::Pie(artifact) => {
            use merman_render_charts::pie::{
                PieNativeSvgContext, with_pie_compact_scene_with_native_context,
            };
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("merman");
            let session = execution.family.session();
            let native_context = PieNativeSvgContext {
                title_vertical_extents:
                    merman_render_core::text::svg_title_bbox_vertical_extents_px,
                canvas_background: session.canvas_background(),
                appearance_and_backdrop: session
                    .native_theme()
                    .map(|theme| (theme.resolved().appearance(), theme.export_backdrop())),
            };
            with_pie_compact_scene_with_native_context(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.appearance(),
                &metadata.effective_config,
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                Some(&native_context),
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-radar")]
        crate::family::BuiltinFamilyArtifact::Radar(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("radar");
            merman_render_charts::radar::with_radar_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                metadata.title.as_deref(),
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-railroad")]
        crate::family::BuiltinFamilyArtifact::Railroad(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("railroad");
            let prepared =
                artifact
                    .prepared_render()
                    .ok_or_else(|| crate::Error::InvalidModel {
                        message: "railroad render definitions were not prepared".to_owned(),
                    })?;
            merman_render_structured::railroad::with_railroad_compact_scene(
                prepared,
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-tree-view")]
        crate::family::BuiltinFamilyArtifact::TreeView(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("treeView");
            let require_portable = execution.family.session().portability_requirement()
                == crate::theme::ThemePortabilityRequirement::RequirePortable;
            merman_render_structured::tree_view::with_tree_view_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.theme(),
                &metadata.effective_config,
                require_portable,
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-treemap")]
        crate::family::BuiltinFamilyArtifact::Treemap(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("treemap");
            let computed_length = execution
                .text_measurer_for(crate::environment::TextMeasurementPhase::ComputedLength);
            merman_render_charts::treemap::with_treemap_compact_scene(
                artifact.pair().layout(),
                artifact.style(),
                execution.text_measurer(),
                &computed_length,
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-gantt")]
        crate::family::BuiltinFamilyArtifact::Gantt(artifact) => {
            use merman_render_structured::gantt::{GanttSvgContext, with_gantt_compact_scene};
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, false)?;
            let id = execution.diagram_id_or("merman");
            let context = GanttSvgContext {
                diagram_id: id,
                viewport: execution.root_viewport(execution.family_id(), id),
                local_time_zone: execution.local_time_zone(),
                unix_ms: execution.unix_ms(),
                work_meter: execution.work_meter(),
            };
            with_gantt_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                artifact.task_source_indices(),
                &metadata.effective_config,
                &context,
                canvas,
                execution.family.session().allows_trusted_theme_css(),
                execution.text_measurer(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-timeline")]
        crate::family::BuiltinFamilyArtifact::Timeline(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, false)?;
            let id = execution.diagram_id_or("merman");
            merman_render_structured::timeline::with_timeline_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                &metadata.effective_config,
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.family.session().allows_trusted_theme_css(),
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-git-graph")]
        crate::family::BuiltinFamilyArtifact::GitGraph(artifact) => {
            use merman_render_graph::gitgraph::{GitGraphSvgContext, with_gitgraph_compact_scene};
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, false)?;
            let id = execution.diagram_id_or("merman");
            let context = GitGraphSvgContext {
                diagram_id: id,
                viewport: execution.root_viewport(execution.family_id(), id),
                work_meter: execution.work_meter(),
            };
            with_gitgraph_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.typography_theme(),
                &metadata.effective_config,
                metadata.title.as_deref(),
                execution.text_measurer(),
                &context,
                canvas,
                execution.family.session().allows_trusted_theme_css(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-journey")]
        crate::family::BuiltinFamilyArtifact::Journey(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, false)?;
            let id = execution.diagram_id_or("merman");
            merman_render_structured::journey::with_journey_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                &metadata.effective_config,
                metadata.title.as_deref(),
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.family.session().allows_trusted_theme_css(),
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-c4")]
        crate::family::BuiltinFamilyArtifact::C4(artifact) => {
            let _canvas = compact_structured_canvas(&execution, &metadata.effective_config, false)?;
            crate::svg::parity::c4::with_native_compact_c4_scene(
                artifact,
                &metadata.effective_config,
                metadata.title.as_deref(),
                &execution,
                visit,
            )
        }
        #[cfg(feature = "diagram-swimlane")]
        crate::family::BuiltinFamilyArtifact::Swimlane(artifact) => {
            crate::svg::parity::flowchart::with_native_compact_swimlane_scene(
                artifact,
                metadata,
                &execution,
                include_interactions,
                visit,
            )
        }
        #[cfg(all(
            feature = "diagram-swimlane",
            any(feature = "layout-grid", feature = "layout-layered")
        ))]
        crate::family::BuiltinFamilyArtifact::SwimlaneFlowchart(artifact) => {
            crate::svg::parity::flowchart::with_native_compact_swimlane_flowchart_scene(
                artifact,
                metadata,
                &execution,
                include_interactions,
                visit,
            )
        }
        #[cfg(feature = "diagram-block")]
        crate::family::BuiltinFamilyArtifact::Block(artifact) => {
            crate::svg::parity::block::with_native_compact_block_scene(
                artifact, metadata, &execution, visit,
            )
        }
        #[cfg(feature = "diagram-mindmap")]
        crate::family::BuiltinFamilyArtifact::Mindmap(artifact) => {
            crate::svg::parity::mindmap::with_native_compact_scene(
                artifact, metadata, &execution, visit,
            )
        }
        #[cfg(all(feature = "diagram-architecture", feature = "layout-shoal-flat"))]
        crate::family::BuiltinFamilyArtifact::Architecture(artifact) => {
            crate::svg::parity::architecture::with_native_compact_scene(
                artifact, metadata, &execution, visit,
            )
        }
        #[cfg(feature = "diagram-requirement")]
        crate::family::BuiltinFamilyArtifact::Requirement(artifact) => {
            crate::svg::parity::requirement::with_native_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.paint_theme(),
                metadata,
                &execution,
                visit,
            )
        }
        #[cfg(feature = "diagram-usecase")]
        crate::family::BuiltinFamilyArtifact::Usecase(pair) => {
            crate::svg::parity::usecase::with_native_compact_scene(
                pair.layout(),
                pair.semantic(),
                metadata,
                &execution,
                visit,
            )
        }
        #[cfg(feature = "diagram-json")]
        crate::family::BuiltinFamilyArtifact::Json(pair) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, false)?;
            let id = execution.diagram_id_or("json");
            merman_render_structured::json::with_json_compact_scene(
                pair.layout(),
                pair.semantic(),
                &metadata.effective_config,
                execution.family.session().allows_trusted_theme_css(),
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-info")]
        crate::family::BuiltinFamilyArtifact::Info(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("merman");
            merman_render_structured::info::with_info_compact_scene(
                artifact.pair().layout(),
                artifact.typography_theme(),
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-cynefin")]
        crate::family::BuiltinFamilyArtifact::Cynefin(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("cynefin");
            merman_render_structured::cynefin::with_cynefin_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                id.semantic_str(),
                metadata.title.as_deref(),
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-event-modeling")]
        crate::family::BuiltinFamilyArtifact::EventModeling(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("eventmodeling");
            merman_render_structured::eventmodeling::with_eventmodeling_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.prepared(),
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-ishikawa")]
        crate::family::BuiltinFamilyArtifact::Ishikawa(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("ishikawa");
            merman_render_structured::ishikawa::with_ishikawa_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.text_theme(),
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-sankey")]
        crate::family::BuiltinFamilyArtifact::Sankey(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("sankey");
            merman_render_charts::sankey::with_sankey_compact_scene(
                artifact.pair().layout(),
                artifact.style(),
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-wardley")]
        crate::family::BuiltinFamilyArtifact::Wardley(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("wardley");
            merman_render_charts::wardley::with_wardley_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-venn")]
        crate::family::BuiltinFamilyArtifact::Venn(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("venn");
            merman_render_charts::venn::with_venn_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                metadata.title.as_deref(),
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        #[cfg(feature = "diagram-zenuml")]
        crate::family::BuiltinFamilyArtifact::Zenuml(artifact) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config, true)?;
            let id = execution.diagram_id_or("zenuml");
            merman_render_sequence::zenuml::with_zenuml_compact_scene(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                metadata.title.as_deref(),
                execution.text_measurer(),
                &execution.root_viewport(execution.family_id(), id),
                canvas,
                execution.work_meter(),
                |scene| visit(scene, Default::default(), id),
            )
        }
        _ => Err(crate::family::compact_family_unavailable()),
    };
    execution.finish_diagram_id_projection()?;
    result
}

#[cfg(all(
    feature = "native-compact",
    any(
        feature = "diagram-kanban",
        feature = "diagram-packet",
        feature = "diagram-quadrant-chart",
        feature = "diagram-xychart",
        feature = "diagram-pie",
        feature = "diagram-radar",
        feature = "diagram-railroad",
        feature = "diagram-tree-view",
        feature = "diagram-treemap",
        feature = "diagram-gantt",
        feature = "diagram-timeline",
        feature = "diagram-git-graph",
        feature = "diagram-journey",
        feature = "diagram-json",
        feature = "diagram-info",
        feature = "diagram-cynefin",
        feature = "diagram-event-modeling",
        feature = "diagram-ishikawa",
        feature = "diagram-sankey",
        feature = "diagram-wardley",
        feature = "diagram-venn",
        feature = "diagram-zenuml",
        feature = "diagram-c4"
    )
))]
fn compact_structured_canvas(
    execution: &SvgExecution<'_>,
    config: &merman_model::presentation::PresentationConfig,
    check_theme_css: bool,
) -> Result<Option<merman_render_core::paint_scene::SceneColor>> {
    use merman_model::OperationPhase;
    use merman_render_core::{
        config::{admit_compact_theme_css, mermaid_config_diagram_look},
        paint_scene::{SceneColor, positioned::unsupported},
    };
    use merman_theme_contract::v2::{Paint, Texture};

    let session = execution.family.session();
    let meter = execution.work_meter();
    meter.checkpoint(OperationPhase::Emit)?;
    let debug = execution.debug;
    if !debug.include_nodes
        || !debug.include_edges
        || !debug.include_clusters
        || debug.include_cluster_debug_markers
        || debug.include_edge_id_labels
        || debug.include_timing_diagnostics
        || debug.flowchart_edge_trace.is_some()
    {
        return Err(unsupported("family SVG diagnostics"));
    }
    if mermaid_config_diagram_look(config).as_str() != "classic" {
        return Err(unsupported("family SVG look"));
    }
    if check_theme_css {
        admit_compact_theme_css(
            config,
            session.allows_trusted_theme_css(),
            meter,
            "authored theme CSS",
        )?;
    }
    let background = session.canvas_background().map(Paint::Solid);
    let paint = background.as_ref().or_else(|| {
        execution
            .native_family_theme()
            .map(|theme| &theme.roles.canvas)
    });
    match paint {
        None => Ok(None),
        Some(Paint::Solid(color)) if color.channels()[3] == 0 => Ok(None),
        Some(Paint::Solid(color)) => {
            if session.native_theme().is_some_and(|theme| {
                theme
                    .resolved()
                    .canvas()
                    .textures
                    .iter()
                    .any(|texture| !matches!(texture, Texture::None))
            }) {
                return Err(unsupported("family canvas texture"));
            }
            let [red, green, blue, alpha] = color.channels().map(f64::from);
            Ok(Some(SceneColor {
                red,
                green,
                blue,
                alpha: alpha / 255.0,
            }))
        }
        Some(_) => Err(unsupported("family canvas paint")),
    }
}

#[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
use crate::{
    LayoutAdaptation, LayoutOptions,
    environment::{RenderSession, TextMeasurementPhase},
    scene_options::{SvgRenderOptions as SceneOptions, normalize_svg_render_options},
};
#[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
use merman_model::{OperationPhase, presentation::PresentationDiagram};
#[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
use merman_render_core::{
    paint_scene::{PaintScene, SceneEdgeLayers},
    svg_css::SvgDiagramIdProjection,
    svg_output::SvgOutputProfile,
};

#[cfg(any(feature = "lean-draw-list", feature = "lean-compact-svg"))]
fn unsupported_compact(reason: &'static str) -> crate::Error {
    crate::Error::UnsupportedSvgOutputProfile {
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
        return Err(crate::Error::PortabilityUnavailableForTarget {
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
        .ok_or_else(|| crate::Error::InvalidModel {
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
        LayoutAdaptation::FitWidth => return Err(crate::Error::InvalidAdaptationWidth),
    };
    // Output-only builds still validate scene options before reporting a missing family.
    #[cfg(not(any(
        all(feature = "lean-flowchart", feature = "layout-shoal-flat"),
        feature = "lean-sequence"
    )))]
    let _ = (&visit, metadata, &diagram_id, &layout_measurer, fit_width);
    let result = match parsed.model_kind() {
        #[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
        "flowchart" => {
            let model = parsed.render_graph().expect("paired Flowchart graph");
            if metadata
                .effective_config
                .get_str("layout")
                .is_some_and(|backend| backend != "shoal")
            {
                return Err(unsupported_compact("flowchart-requires-shoal"));
            }
            if !session.supports_capability(crate::RenderCapability::LayoutShoal) {
                return Err(crate::Error::MissingCapability {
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
                .ok_or_else(|| crate::Error::InvalidModel {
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
                session.allows_trusted_theme_css(),
                |scene, layers, id| visit(scene, layers, id, &session),
            )
        }
        #[cfg(all(feature = "lean-flowchart", not(feature = "layout-shoal-flat")))]
        "flowchart" => Err(crate::Error::MissingCapability {
            capability: crate::RenderCapability::LayoutShoal,
            diagram_type: metadata.diagram_type.clone(),
        }),
        #[cfg(feature = "lean-sequence")]
        "sequence" => {
            let merman_model::presentation::RenderSemanticModel::Sequence(model) = parsed.model()
            else {
                unreachable!()
            };
            if fit_width.is_some() && !layout.adaptation_if_supported {
                return Err(crate::Error::UnsupportedLayoutAdaptation {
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
                session.allows_trusted_theme_css(),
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

#[cfg(feature = "lean-draw-list")]
#[doc(hidden)]
pub fn render_lean_draw_list_binary(
    parsed: &PresentationDiagram,
    layout: &LayoutOptions,
    options: &SceneOptions,
    draw_list_options: &crate::draw_list::DrawListOptions,
    session: RenderSession,
) -> Result<Vec<u8>> {
    let family = parsed
        .family_id()
        .ok_or_else(|| unsupported_compact("diagram-family"))?;
    with_lean_family_scene(
        parsed,
        layout,
        options,
        session,
        |scene, layers, _, session| {
            crate::draw_list::encode_paint_scene_binary(
                family.as_str(),
                scene,
                layers,
                draw_list_options,
                session.work_meter(),
            )
        },
    )
}
