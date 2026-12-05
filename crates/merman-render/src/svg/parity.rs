use super::pipeline::{
    ScopedCssPostprocessor, SvgPipeline, SvgPostprocessExecution, SvgPostprocessMetadata,
};
use crate::environment::{RenderSession, RoutedTextMeasurer, TextMeasurementPhase};
use crate::family::FamilyExecutionView;
use crate::text::TextMeasurer;
use crate::{Error, Result};
use merman_model::OperationPhase;
use merman_render_core::root_svg;
use merman_render_core::svg_css::{SvgDiagramIdProjection, SvgId};

#[cfg(all(
    feature = "diagram-architecture",
    any(feature = "layout-cytoscape", feature = "layout-shoal-flat")
))]
mod architecture;
#[cfg(feature = "diagram-block")]
mod block;
#[cfg(feature = "diagram-c4")]
mod c4;
#[cfg(feature = "diagram-class")]
mod class;
#[cfg(all(feature = "diagram-class", feature = "layout-shoal-flat"))]
pub(crate) use class::class_canonical_marker;
#[cfg(all(test, feature = "all-diagrams"))]
mod css;
#[cfg(feature = "diagram-cynefin")]
mod cynefin;
#[cfg(feature = "diagram-er")]
mod er;
#[cfg(all(feature = "diagram-er", feature = "layout-shoal-flat"))]
pub(crate) use er::er_canonical_marker;
#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
mod flowchart;
#[cfg(all(test, feature = "diagram-flowchart", feature = "layout-shoal"))]
pub(crate) use flowchart::flowchart_marker_metrics;
#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
pub(crate) use flowchart::{FlowchartEdgeStylePlan, FlowchartNodeLayoutView};
#[cfg(feature = "diagram-gantt")]
mod gantt;
#[cfg(all(test, feature = "diagram-info"))]
mod info;
#[cfg(feature = "diagram-journey")]
mod journey;
#[cfg(feature = "diagram-mindmap")]
mod mindmap;
#[cfg(test)]
mod path_bounds;
#[cfg(feature = "diagram-pie")]
mod pie;
#[cfg(feature = "diagram-quadrant-chart")]
mod quadrantchart;
#[cfg(feature = "diagram-requirement")]
mod requirement;
#[cfg(all(
    test,
    any(
        feature = "diagram-agentflow",
        feature = "diagram-class",
        feature = "diagram-er",
        feature = "diagram-flowchart",
        feature = "diagram-state",
        feature = "diagram-swimlane",
        feature = "diagram-usecase"
    )
))]
mod roughjs_common;
#[cfg(feature = "diagram-sequence")]
mod sequence;
#[cfg(feature = "diagram-state")]
mod state;
#[cfg(all(feature = "diagram-state", feature = "layout-shoal-flat"))]
pub(crate) use state::state_canonical_marker;
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        dead_code,
        unused_imports,
        reason = "Shared rendering utilities have different callers in each diagram selection."
    )
)]
pub(crate) mod theme;
#[cfg(feature = "diagram-timeline")]
mod timeline;
#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        dead_code,
        unused_imports,
        reason = "Shared rendering utilities have different callers in each diagram selection."
    )
)]
use merman_render_core::svg_output::timing;
#[cfg(feature = "diagram-usecase")]
mod usecase;
#[cfg(test)]
mod util;
#[cfg(feature = "diagram-zenuml")]
mod zenuml;
pub use merman_render_core::svg_bounds::{
    SvgEmittedBoundsContributor, SvgEmittedBoundsDebug, debug_svg_emitted_bounds,
};
pub use merman_render_core::svg_css::sanitize_svg_id;

#[derive(Debug, Clone)]
pub struct SvgRenderOptions {
    /// Adds extra space around the computed viewBox.
    pub viewbox_padding: f64,
    /// Optional diagram id used for Mermaid-like marker ids and scoped styles.
    ///
    /// Callers embedding multiple SVGs in one host document must provide ids that remain unique
    /// after Merman normalizes them for XML and CSS.
    pub diagram_id: Option<String>,
}

impl Default for SvgRenderOptions {
    fn default() -> Self {
        Self {
            viewbox_padding: 8.0,
            diagram_id: None,
        }
    }
}

const SVG_DIAGRAM_ID_SCAN_CHECKPOINT_BYTES: usize = 4 * 1024;

#[derive(Clone, Copy)]
struct SvgDiagramIdSanitizationPlan<'a> {
    trimmed: &'a str,
    output_bytes: usize,
    uses_fallback: bool,
}

fn checkpoint_svg_diagram_id_scan(
    session: &RenderSession,
    next_checkpoint: &mut usize,
    scanned_bytes: usize,
) -> Result<()> {
    if scanned_bytes < *next_checkpoint {
        return Ok(());
    }
    session.checkpoint(OperationPhase::Emit)?;
    *next_checkpoint = scanned_bytes
        .checked_add(SVG_DIAGRAM_ID_SCAN_CHECKPOINT_BYTES)
        .ok_or_else(|| {
            Error::from(session.work_meter().terminate_svg_byte_count_overflow(
                crate::resources::ResourceLimitPhase::SvgOutput,
                OperationPhase::Emit,
            ))
        })?;
    Ok(())
}

fn controlled_trim_svg_diagram_id<'a>(raw: &'a str, session: &RenderSession) -> Result<&'a str> {
    let mut first = None;
    let mut end = 0usize;
    let mut next_checkpoint = 0usize;
    for (offset, ch) in raw.char_indices() {
        checkpoint_svg_diagram_id_scan(session, &mut next_checkpoint, offset)?;
        if !ch.is_whitespace() {
            first.get_or_insert(offset);
            end = offset + ch.len_utf8();
        }
    }
    session.checkpoint(OperationPhase::Emit)?;
    Ok(first.map_or("", |first| &raw[first..end]))
}

fn plan_svg_diagram_id_sanitization<'a>(
    raw: &'a str,
    session: &RenderSession,
) -> Result<SvgDiagramIdSanitizationPlan<'a>> {
    let trimmed = controlled_trim_svg_diagram_id(raw, session)?;
    if trimmed.is_empty() {
        return Ok(SvgDiagramIdSanitizationPlan {
            trimmed,
            output_bytes: "m-untitled".len(),
            uses_fallback: true,
        });
    }

    let sanitize_char = |ch: char| {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            ch
        } else {
            '-'
        }
    };
    let mut chars = trimmed.char_indices();
    let (_, first_raw) = chars.next().expect("non-empty trimmed diagram id");
    let first = sanitize_char(first_raw);
    let mut output_bytes = 0usize;
    let mut first_output = None;
    let mut previous_was_dash = false;
    let mut append = |ch: char| -> Result<()> {
        if ch == '-' && previous_was_dash {
            return Ok(());
        }
        previous_was_dash = ch == '-';
        first_output.get_or_insert(ch);
        output_bytes = output_bytes.checked_add(1).ok_or_else(|| {
            Error::from(session.work_meter().terminate_svg_byte_count_overflow(
                crate::resources::ResourceLimitPhase::SvgOutput,
                OperationPhase::Emit,
            ))
        })?;
        Ok(())
    };

    if !first.is_ascii_alphabetic() {
        append('m')?;
        if first != '-' {
            append('-')?;
        }
    }
    append(first)?;

    let mut next_checkpoint = SVG_DIAGRAM_ID_SCAN_CHECKPOINT_BYTES;
    for (offset, ch) in chars {
        checkpoint_svg_diagram_id_scan(session, &mut next_checkpoint, offset)?;
        append(sanitize_char(ch))?;
    }
    if previous_was_dash {
        output_bytes -= 1;
    }
    let uses_fallback = output_bytes == 0 || (output_bytes == 1 && first_output == Some('m'));
    if uses_fallback {
        output_bytes = "m-untitled".len();
    }
    session.checkpoint(OperationPhase::Emit)?;
    Ok(SvgDiagramIdSanitizationPlan {
        trimmed,
        output_bytes,
        uses_fallback,
    })
}

fn materialize_svg_diagram_id(
    plan: SvgDiagramIdSanitizationPlan<'_>,
    session: &RenderSession,
) -> Result<String> {
    if session
        .resource_policy()
        .value(crate::resources::ResourceLimitId::MaxSvgBytes)
        .is_some()
    {
        session.work_meter().preflight_svg_byte_count(
            plan.output_bytes,
            crate::resources::ResourceLimitPhase::SvgOutput,
            OperationPhase::Emit,
        )?;
    }
    let mut output = String::new();
    output
        .try_reserve_exact(plan.output_bytes)
        .map_err(|error| Error::InvalidModel {
            message: format!("failed to allocate normalized SVG diagram id: {error}"),
        })?;
    if plan.uses_fallback {
        output.push_str("m-untitled");
        return Ok(output);
    }

    let sanitize_char = |ch: char| {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            ch
        } else {
            '-'
        }
    };
    let mut chars = plan.trimmed.char_indices();
    let (_, first_raw) = chars.next().expect("non-fallback diagram id is non-empty");
    let first = sanitize_char(first_raw);
    let mut previous_was_dash = false;
    let push = |ch: char, output: &mut String, previous_was_dash: &mut bool| {
        if ch == '-' && *previous_was_dash {
            return;
        }
        *previous_was_dash = ch == '-';
        output.push(ch);
    };

    if !first.is_ascii_alphabetic() {
        output.push('m');
        if first != '-' {
            output.push('-');
            previous_was_dash = true;
        }
    }
    push(first, &mut output, &mut previous_was_dash);
    let mut next_checkpoint = SVG_DIAGRAM_ID_SCAN_CHECKPOINT_BYTES;
    for (offset, ch) in chars {
        checkpoint_svg_diagram_id_scan(session, &mut next_checkpoint, offset)?;
        push(sanitize_char(ch), &mut output, &mut previous_was_dash);
    }
    while output.ends_with('-') {
        output.pop();
    }
    session.checkpoint(OperationPhase::Emit)?;
    if output.len() != plan.output_bytes {
        return Err(Error::InvalidModel {
            message: format!(
                "SVG diagram id byte projection drifted: projected {} bytes but materialized {}",
                plan.output_bytes,
                output.len()
            ),
        });
    }
    Ok(output)
}

pub(crate) fn normalize_svg_render_options(
    request: &SvgRenderOptions,
    session: &RenderSession,
) -> Result<SvgRenderOptions> {
    let diagram_id = request
        .diagram_id
        .as_deref()
        .map(|raw| plan_svg_diagram_id_sanitization(raw, session))
        .transpose()?
        .map(|plan| materialize_svg_diagram_id(plan, session))
        .transpose()?;
    Ok(SvgRenderOptions {
        viewbox_padding: request.viewbox_padding,
        diagram_id,
    })
}

pub(super) type SvgDiagramId<'a> = SvgId<'a>;

pub use merman_render_core::svg_edge_parity::trace::{
    FlowchartEdgeTrace, FlowchartEdgeTraceCollector, FlowchartEdgeTracePoint,
};

/// An opaque flowchart trace request created by [`SvgDebugOptions::with_flowchart_edge_trace`].
#[derive(Debug, Clone)]
pub struct FlowchartEdgeTraceRequest {
    edge_id: String,
    collector: FlowchartEdgeTraceCollector,
}

/// Diagnostic visibility controls kept separate from production render requests.
#[derive(Debug, Clone)]
pub struct SvgDebugOptions {
    pub include_edges: bool,
    pub include_nodes: bool,
    pub include_clusters: bool,
    pub include_cluster_debug_markers: bool,
    pub include_edge_id_labels: bool,
    pub include_timing_diagnostics: bool,
    /// Optional caller-owned trace collection request.
    ///
    /// Use [`SvgDebugOptions::with_flowchart_edge_trace`] to construct a non-empty request. The
    /// field remains publicly updateable so existing `SvgDebugOptions { ..Default::default() }`
    /// callers keep their normal Rust struct-update ergonomics.
    pub flowchart_edge_trace: Option<FlowchartEdgeTraceRequest>,
}

impl Default for SvgDebugOptions {
    fn default() -> Self {
        Self {
            include_edges: true,
            include_nodes: true,
            include_clusters: true,
            include_cluster_debug_markers: false,
            include_edge_id_labels: false,
            include_timing_diagnostics: false,
            flowchart_edge_trace: None,
        }
    }
}

impl SvgDebugOptions {
    /// Captures diagnostics for one edge in caller-owned memory.
    ///
    /// This replaces the former implicit current-working-directory trace file. Hosts that want a
    /// file must drain `collector` after rendering and perform their own checked I/O.
    pub fn with_flowchart_edge_trace(
        mut self,
        edge_id: impl Into<String>,
        collector: FlowchartEdgeTraceCollector,
    ) -> Self {
        self.flowchart_edge_trace = Some(FlowchartEdgeTraceRequest {
            edge_id: edge_id.into(),
            collector,
        });
        self
    }

    pub(crate) fn flowchart_edge_trace(&self) -> Option<(&str, &FlowchartEdgeTraceCollector)> {
        self.flowchart_edge_trace
            .as_ref()
            .map(|trace| (trace.edge_id.as_str(), &trace.collector))
    }
}

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        dead_code,
        reason = "Shared SVG execution support is used by the selected family emitters."
    )
)]
pub(crate) struct SvgExecution<'a> {
    request: &'a SvgRenderOptions,
    pub(crate) generation: super::SvgGeneration,
    family: FamilyExecutionView<'a>,
    text_measurer: RoutedTextMeasurer<'a>,
    validated_diagram_id: Option<SvgId<'a>>,
    diagram_id_projection: SvgDiagramIdProjection<'a>,
    timing: timing::RenderTiming,
    pub(crate) debug: &'a SvgDebugOptions,
}

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        dead_code,
        reason = "Shared SVG execution support is used by the selected family emitters."
    )
)]
impl<'a> SvgExecution<'a> {
    fn new(
        request: &'a SvgRenderOptions,
        debug: &'a SvgDebugOptions,
        family: FamilyExecutionView<'a>,
    ) -> Result<Self> {
        let session = family.session();
        let timing = if debug.include_timing_diagnostics {
            timing::RenderTiming::enabled(
                session
                    .operation_context()
                    .require_timing()
                    .map_err(Error::from)?,
            )
        } else {
            timing::RenderTiming::disabled()
        };
        let validated_diagram_id = request
            .diagram_id
            .as_deref()
            .map(|id| {
                SvgId::new(id).ok_or_else(|| Error::InvalidModel {
                    message: "SVG execution requires a normalized diagram ID".to_owned(),
                })
            })
            .transpose()?;
        let execution = Self {
            request,
            generation: super::SvgGeneration::Full,
            family,
            text_measurer: session
                .controlled_text_measurer(TextMeasurementPhase::SvgBBox, OperationPhase::Emit),
            validated_diagram_id,
            diagram_id_projection: SvgDiagramIdProjection::new(session.work_meter().as_ref()),
            timing,
            debug,
        };
        Ok(execution)
    }

    #[cfg(test)]
    fn unthemed_for_test(
        request: &'a SvgRenderOptions,
        debug: &'a SvgDebugOptions,
        session: &'a RenderSession,
        family_id: crate::DiagramFamilyId,
    ) -> Result<Self> {
        Self::new(
            request,
            debug,
            FamilyExecutionView::for_test(
                session,
                family_id,
                crate::layout_backend::GraphLayoutBackend::Native,
            ),
        )
    }

    pub(super) fn diagram_id_or<'execution>(
        &'execution self,
        fallback: &'static str,
    ) -> SvgDiagramId<'execution> {
        self.project_svg_id(self.validated_diagram_id.unwrap_or_else(|| {
            SvgId::new(fallback).expect("built-in fallback SVG diagram ID must be valid")
        }))
    }

    fn project_svg_id<'execution>(&'execution self, id: SvgId<'execution>) -> SvgId<'execution> {
        id.with_projection(&self.diagram_id_projection)
    }

    pub(super) fn has_explicit_diagram_id(&self) -> bool {
        self.validated_diagram_id.is_some()
    }

    fn root_viewport<'execution>(
        &self,
        family: crate::DiagramFamilyId,
        diagram_id: SvgDiagramId<'execution>,
    ) -> root_svg::RootViewportContext<'execution> {
        let viewport = root_svg::RootViewportContext::new(family, diagram_id)
            .with_fit_width(self.family.fit_width());
        match self.family.session().native_theme() {
            Some(theme) => viewport
                .with_canvas_padding(theme.resolved().canvas().padding_px)
                .with_isolated_typography(),
            None => viewport,
        }
    }

    fn finish_diagram_id_projection(&self) -> Result<()> {
        self.diagram_id_projection.finish()
    }

    pub(crate) fn text_measurer(&self) -> &dyn TextMeasurer {
        &self.text_measurer
    }

    pub(crate) const fn family_id(&self) -> crate::DiagramFamilyId {
        self.family.family_id()
    }

    #[allow(dead_code, reason = "Used by enabled diagram families.")]
    pub(crate) fn native_family_theme(&self) -> Option<&crate::theme::FamilyTheme> {
        self.family.native_theme()
    }

    pub(crate) fn text_measurer_for(&self, phase: TextMeasurementPhase) -> RoutedTextMeasurer<'_> {
        self.family
            .session()
            .controlled_text_measurer(phase, OperationPhase::Emit)
    }

    pub(crate) fn math_renderer(&self) -> Option<&(dyn crate::math::MathRenderer + Send + Sync)> {
        self.family.session().math_renderer()
    }

    pub(crate) fn icon_registry(&self) -> Option<&super::icon_registry::IconRegistry> {
        self.family.session().icon_registry()
    }

    pub(crate) fn unix_ms(&self) -> i64 {
        self.family.session().unix_millis()
    }

    pub(crate) fn local_time_zone(&self) -> &merman_model::time::LocalTimeZone {
        self.family.session().local_time_zone()
    }

    #[cfg(any(
        test,
        feature = "diagram-agentflow",
        feature = "diagram-class",
        feature = "diagram-flowchart",
        feature = "diagram-state",
        feature = "diagram-swimlane"
    ))]
    pub(crate) fn seed(&self) -> u64 {
        self.family.session().render_seed().get()
    }

    #[cfg(any(
        feature = "diagram-agentflow",
        feature = "diagram-class",
        feature = "diagram-er",
        feature = "diagram-flowchart",
        feature = "diagram-requirement",
        feature = "diagram-state",
        feature = "diagram-swimlane",
        feature = "diagram-usecase"
    ))]
    pub(crate) fn rough_randomness(
        &self,
        configured_seed: f64,
        owner_domain: &str,
    ) -> roughr::core::RoughRandomness {
        merman_render_core::rough_svg::operation_randomness(
            self.family.session().operation_context(),
            configured_seed,
            owner_domain,
        )
    }

    pub(crate) fn timing(&self) -> timing::RenderTiming {
        self.timing
    }

    pub(crate) fn work_meter(&self) -> &crate::resources::OperationWorkMeter {
        self.family.session().work_meter().as_ref()
    }

    /// Replays a terminal observed while an SVG ID was being projected.
    ///
    /// Family emitters call this at bounded loop boundaries so an early SVG-byte rejection or
    /// cancellation stops the tail of a high-fanout render instead of waiting for finalization.
    #[cfg(any(test, all(feature = "diagram-usecase", feature = "layout-shoal-flat")))]
    pub(crate) fn checkpoint_emit(&self) -> Result<()> {
        self.work_meter()
            .checkpoint(OperationPhase::Emit)
            .map_err(Into::into)
    }
}

impl std::ops::Deref for SvgExecution<'_> {
    type Target = SvgRenderOptions;

    fn deref(&self) -> &Self::Target {
        self.request
    }
}

#[cfg(all(
    test,
    any(
        all(feature = "diagram-state", feature = "layout-elk"),
        all(
            feature = "diagram-requirement",
            any(feature = "layout-dagre", feature = "layout-shoal-flat")
        ),
    )
))]
pub(crate) fn with_test_svg_execution<T>(
    family_id: crate::DiagramFamilyId,
    request: &SvgRenderOptions,
    run: impl FnOnce(&SvgExecution<'_>) -> T,
) -> T {
    let session = crate::environment::RenderEnvironment::deterministic()
        .begin_session()
        .expect("create test render session");
    let debug = SvgDebugOptions::default();
    let execution = SvgExecution::unthemed_for_test(request, &debug, &session, family_id)
        .expect("default test SVG execution does not request timing");
    run(&execution)
}

#[cfg_attr(
    not(any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    )),
    allow(
        unused_variables,
        reason = "Only Flowchart-derived families supply edge paint geometry."
    )
)]
pub(crate) fn edge_geometry_family_artifact(
    family: &crate::family::BuiltinFamilyArtifact,
    metadata: &merman_model::presentation::PresentationMetadata,
    family_execution: FamilyExecutionView<'_>,
) -> Result<Vec<crate::model::EdgePaintGeometry>> {
    let request = SvgRenderOptions::default();
    let debug = SvgDebugOptions::default();
    let execution = SvgExecution::new(&request, &debug, family_execution)?;
    match family {
        #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
        crate::family::BuiltinFamilyArtifact::Flowchart(artifact) => {
            flowchart::flowchart_edge_geometry(artifact, metadata, &execution)
        }
        #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
        crate::family::BuiltinFamilyArtifact::Swimlane(artifact) => {
            flowchart::swimlane_edge_geometry(artifact, metadata, &execution)
        }
        #[cfg(all(
            feature = "diagram-swimlane",
            any(feature = "layout-grid", feature = "layout-layered")
        ))]
        crate::family::BuiltinFamilyArtifact::SwimlaneFlowchart(artifact) => {
            flowchart::flowchart_edge_geometry(artifact, metadata, &execution)
        }
        #[cfg(feature = "diagram-agentflow")]
        crate::family::BuiltinFamilyArtifact::Agentflow { flow, .. } => {
            flowchart::flowchart_edge_geometry(flow, metadata, &execution)
        }
        _ => Ok(Vec::new()),
    }
}

pub(crate) fn render_builtin_family_artifact(
    family: &crate::family::BuiltinFamilyArtifact,
    metadata: &merman_model::presentation::PresentationMetadata,
    family_execution: FamilyExecutionView<'_>,
    options: &SvgRenderOptions,
    debug: &SvgDebugOptions,
    generation: super::SvgGeneration,
) -> Result<(String, bool, Option<f64>)> {
    let mut execution = SvgExecution::new(options, debug, family_execution)?;
    execution.generation = generation;
    let rooted_svg = render_builtin_family_artifact_raw(family, metadata, &execution);
    finish_family_svg(rooted_svg, &execution, &metadata.effective_config)
}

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
    super::pipeline::validate_native_compact_svg(&svg, session)?;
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
            use sequence::compact::{SequenceCompactError, with_sequence_compact_scene};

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
                    profile: super::SvgOutputProfile::NativeCompact,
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
            flowchart::with_native_compact_flowchart_scene(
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
        crate::family::BuiltinFamilyArtifact::Class(artifact) => class::with_native_compact_scene(
            artifact,
            metadata,
            &execution,
            include_interactions,
            visit,
        ),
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
        crate::family::BuiltinFamilyArtifact::State(artifact) => state::with_native_compact_scene(
            artifact,
            metadata,
            &execution,
            include_interactions,
            visit,
        ),
        #[cfg(feature = "diagram-er")]
        crate::family::BuiltinFamilyArtifact::Er(artifact) => er::with_native_compact_scene(
            artifact,
            metadata,
            &execution,
            include_interactions,
            visit,
        ),
        #[cfg(feature = "diagram-kanban")]
        crate::family::BuiltinFamilyArtifact::Kanban(pair) => {
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config)?;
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
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config)?;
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
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config)?;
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
            let canvas = compact_structured_canvas(&execution, &metadata.effective_config)?;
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
        feature = "diagram-xychart"
    )
))]
fn compact_structured_canvas(
    execution: &SvgExecution<'_>,
    config: &merman_model::presentation::PresentationConfig,
) -> Result<Option<merman_render_core::paint_scene::SceneColor>> {
    use merman_render_core::{
        config::mermaid_config_diagram_look,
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
    if let Some(css) = config.get_str("themeCSS") {
        meter.charge_emit_work(css.len())?;
        if !matches!(css.trim(), "" | "{ /* ERROR: Unbalanced CSS */ }") {
            return Err(if session.allows_trusted_theme_css() {
                unsupported("authored theme CSS")
            } else {
                Error::UntrustedThemeCss
            });
        }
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

#[cfg(all(
    feature = "diagram-architecture",
    any(feature = "layout-cytoscape", feature = "layout-shoal-flat")
))]
#[inline(never)]
pub(crate) fn render_architecture_family_artifact(
    artifact: &crate::family::ArchitectureFamilyArtifact,
    metadata: &merman_model::presentation::PresentationMetadata,
    family_execution: FamilyExecutionView<'_>,
    options: &SvgRenderOptions,
    debug: &SvgDebugOptions,
) -> Result<(String, bool, Option<f64>)> {
    // Keep the deep-group Architecture path out of the heterogeneous dispatcher so it fits in
    // the renderer's supported low-stack worker budget.
    let execution = SvgExecution::new(options, debug, family_execution)?;
    let rooted_svg = architecture::render(artifact, metadata, &execution);
    finish_family_svg(rooted_svg, &execution, &metadata.effective_config)
}

fn finish_family_svg(
    rooted_svg: Result<root_svg::RootedSvg>,
    execution: &SvgExecution<'_>,
    effective_config: &merman_model::presentation::PresentationConfig,
) -> Result<(String, bool, Option<f64>)> {
    use merman_theme_contract::v2::Paint;

    execution.finish_diagram_id_projection()?;
    let rooted_svg = rooted_svg?;
    let session = execution.family.session();
    let meter = execution.work_meter();
    let background = session.canvas_background();
    let diagram_id = execution.validated_diagram_id;
    let rooted_svg = if let Some(theme) = session.native_theme() {
        let resolved = theme.resolved();
        let roles = &resolved.family(rooted_svg.family().as_str()).roles;
        let background = background.map(Paint::Solid);
        let paint = background.as_ref().unwrap_or(&roles.canvas);
        let textures = if matches!(paint, Paint::Solid(color) if color.channels()[3] == 0) {
            &[][..]
        } else {
            &resolved.canvas().textures
        };
        apply_root_canvas(
            rooted_svg,
            paint,
            textures,
            roles.stroke_guide,
            diagram_id,
            meter,
        )?
    } else if let Some(background) = background {
        let paint = Paint::Solid(background);
        apply_root_canvas(rooted_svg, &paint, &[], background, diagram_id, meter)?
    } else {
        rooted_svg
    };
    let viewport_width = rooted_svg
        .view_box()
        .map(|view_box| merman_render_core::number_format::canonicalize_number(view_box.width));
    let svg = rooted_svg.into_string_for(execution.family_id())?;
    let (svg, output_mutated) = apply_theme_css(svg, effective_config, session)?;
    Ok((svg, output_mutated, viewport_width))
}

fn apply_root_canvas(
    rooted_svg: root_svg::RootedSvg,
    paint: &merman_theme_contract::v2::Paint,
    textures: &[merman_theme_contract::v2::Texture],
    guide: merman_theme_contract::v2::Color,
    diagram_id: Option<SvgId<'_>>,
    work_meter: &crate::resources::OperationWorkMeter,
) -> Result<root_svg::RootedSvg> {
    rooted_svg.prepend_body(work_meter, |mut out, root_id, view_box| {
        let scope = match diagram_id {
            Some(id) => id,
            None => SvgId::new(root_id).ok_or_else(|| Error::InvalidModel {
                message: "SVG canvas requires a normalized diagram ID".to_owned(),
            })?,
        };
        let viewport =
            view_box.map(|bounds| [bounds.min_x, bounds.min_y, bounds.width, bounds.height]);
        let _ = crate::theme::canvas_svg::write_canvas(
            &mut out, scope, viewport, paint, textures, guide,
        );
        Ok(())
    })
}

#[allow(
    unused_variables,
    reason = "Dispatch inputs depend on the selected diagram families."
)]
fn render_builtin_family_artifact_raw(
    family: &crate::family::BuiltinFamilyArtifact,
    metadata: &merman_model::presentation::PresentationMetadata,
    options: &SvgExecution<'_>,
) -> Result<root_svg::RootedSvg> {
    use crate::family::BuiltinFamilyArtifact;

    let measurer = options.text_measurer();
    let effective_config = &metadata.effective_config;
    let title = metadata.title.as_deref();

    match family {
        BuiltinFamilyArtifact::Error(artifact) => {
            let diagram_id = options.diagram_id_or("merman");
            crate::error::render_error_diagram_svg(
                artifact.pair().layout(),
                artifact.typography_theme(),
                diagram_id,
                &options.root_viewport(crate::DiagramFamilyId::ERROR, diagram_id),
                options.work_meter(),
            )
        }
        #[cfg(all(
            feature = "diagram-architecture",
            any(feature = "layout-cytoscape", feature = "layout-shoal-flat")
        ))]
        BuiltinFamilyArtifact::Architecture(artifact) => {
            architecture::render(artifact, metadata, options)
        }
        #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
        BuiltinFamilyArtifact::Flowchart(artifact) => {
            flowchart::render_flowchart_svg_artifact(artifact, metadata, options)
        }
        #[cfg(feature = "diagram-agentflow")]
        BuiltinFamilyArtifact::Agentflow { flow, .. } => {
            flowchart::render_flowchart_svg_artifact(flow, metadata, options)
        }
        #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
        BuiltinFamilyArtifact::Swimlane(artifact) => {
            flowchart::render_swimlane_svg_artifact(artifact, metadata, options)
        }
        #[cfg(all(
            feature = "diagram-swimlane",
            any(feature = "layout-grid", feature = "layout-layered")
        ))]
        BuiltinFamilyArtifact::SwimlaneFlowchart(artifact) => {
            flowchart::render_flowchart_svg_artifact(artifact, metadata, options)
        }
        #[cfg(feature = "diagram-cynefin")]
        BuiltinFamilyArtifact::Cynefin(artifact) => cynefin::render_cynefin_diagram_svg_model(
            artifact.pair().layout(),
            artifact.pair().semantic(),
            title,
            artifact.style(),
            options,
        ),
        #[cfg(feature = "diagram-wardley")]
        BuiltinFamilyArtifact::Wardley(artifact) => {
            use merman_render_charts::wardley::{
                WardleySvgContext, render_wardley_svg_with_measured_text,
            };

            let diagram_id = options.diagram_id_or("wardley");
            let context = WardleySvgContext {
                diagram_id,
                viewport: options.root_viewport(crate::DiagramFamilyId::WARDLEY, diagram_id),
                work_meter: options.work_meter(),
                has_host_canvas: options.family.session().canvas_background().is_some(),
            };
            let layout_measurer = options
                .family
                .session()
                .controlled_text_measurer(TextMeasurementPhase::Layout, OperationPhase::Emit);
            render_wardley_svg_with_measured_text(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                &context,
                &layout_measurer,
            )
        }
        #[cfg(feature = "diagram-railroad")]
        BuiltinFamilyArtifact::Railroad(artifact) => {
            let diagram_id = options.diagram_id_or("railroad");
            crate::railroad::render_railroad_svg(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                diagram_id,
                &options.root_viewport(crate::DiagramFamilyId::RAILROAD, diagram_id),
                options.work_meter(),
                measurer,
            )
        }
        #[cfg(feature = "diagram-mindmap")]
        BuiltinFamilyArtifact::Mindmap(artifact) => {
            mindmap::render_mindmap(artifact, effective_config, title, options)
        }
        #[cfg(feature = "diagram-state")]
        BuiltinFamilyArtifact::State(artifact) => state::render_state_diagram_svg_model(
            artifact.pair().layout(),
            artifact.pair().semantic(),
            artifact.label_sidecar(),
            artifact.routes(),
            artifact.style(),
            effective_config,
            title,
            measurer,
            options,
        ),
        #[cfg(feature = "diagram-class")]
        BuiltinFamilyArtifact::Class(artifact) => {
            class::render(artifact, effective_config, title, measurer, options)
        }
        #[cfg(feature = "diagram-sequence")]
        BuiltinFamilyArtifact::Sequence(pair) => {
            sequence::render_sequence_diagram_svg_model_with_config(
                pair.layout(),
                pair.semantic(),
                effective_config,
                measurer,
                options,
            )
        }
        #[cfg(feature = "diagram-zenuml")]
        BuiltinFamilyArtifact::Zenuml(artifact) => zenuml::render_zenuml_diagram_svg_model(
            artifact.pair().layout(),
            artifact.pair().semantic(),
            &if effective_config.get_bool("sequence.useMaxWidth") == Some(false) {
                serde_json::json!({"sequence": {"useMaxWidth": false}})
            } else {
                serde_json::Value::Null
            },
            title,
            artifact.style(),
            options,
        ),
        #[cfg(feature = "diagram-kanban")]
        BuiltinFamilyArtifact::Kanban(pair) => {
            use crate::kanban::{KanbanSvgContext, render_kanban_diagram_svg};

            let diagram_id = options.diagram_id_or("merman");
            render_kanban_diagram_svg(
                pair.layout(),
                effective_config,
                &KanbanSvgContext {
                    diagram_id,
                    viewport: options.root_viewport(crate::DiagramFamilyId::KANBAN, diagram_id),
                    work_meter: options.work_meter(),
                },
            )
        }
        #[cfg(feature = "diagram-gantt")]
        BuiltinFamilyArtifact::Gantt(artifact) => gantt::render_gantt_diagram_svg_model(
            artifact.pair().layout(),
            artifact.pair().semantic(),
            artifact.style(),
            artifact.task_source_indices(),
            effective_config,
            options,
        ),
        #[cfg(feature = "diagram-pie")]
        BuiltinFamilyArtifact::Pie(artifact) => pie::render_pie_svg_artifact(
            artifact.pair().layout(),
            artifact.pair().semantic(),
            artifact.appearance(),
            effective_config,
            options,
        ),
        #[cfg(feature = "diagram-packet")]
        BuiltinFamilyArtifact::Packet(artifact) => {
            let diagram_id = options.diagram_id_or("merman");
            crate::packet::render_packet_svg(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                title,
                diagram_id,
                &options.root_viewport(crate::DiagramFamilyId::PACKET, diagram_id),
                options.work_meter(),
            )
        }
        #[cfg(feature = "diagram-timeline")]
        BuiltinFamilyArtifact::Timeline(artifact) => timeline::render_timeline_diagram_svg_model(
            artifact.pair().layout(),
            artifact.style(),
            options,
        ),
        #[cfg(feature = "diagram-journey")]
        BuiltinFamilyArtifact::Journey(artifact) => journey::render_journey_diagram_svg_model(
            artifact.pair().layout(),
            artifact.pair().semantic(),
            artifact.style(),
            title,
            options,
        ),
        #[cfg(feature = "diagram-requirement")]
        BuiltinFamilyArtifact::Requirement(artifact) => {
            requirement::render_requirement_diagram_svg_model(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.paint_theme(),
                effective_config,
                title,
                measurer,
                options,
            )
        }
        #[cfg(feature = "diagram-usecase")]
        BuiltinFamilyArtifact::Usecase(pair) => usecase::render_usecase_diagram_svg_model(
            pair.layout(),
            pair.semantic(),
            effective_config,
            title,
            measurer,
            options,
        ),
        #[cfg(feature = "diagram-sankey")]
        BuiltinFamilyArtifact::Sankey(artifact) => {
            let diagram_id = options.diagram_id_or("sankey");
            merman_render_charts::sankey::render_sankey_diagram_svg(
                artifact.pair().layout(),
                artifact.style(),
                diagram_id,
                options.has_explicit_diagram_id(),
                &options.root_viewport(crate::DiagramFamilyId::SANKEY, diagram_id),
                options.work_meter(),
                options.text_measurer(),
            )
        }
        #[cfg(feature = "diagram-radar")]
        BuiltinFamilyArtifact::Radar(artifact) => {
            let diagram_id = options.diagram_id_or("radar");
            crate::radar::render_radar_svg(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                &if effective_config.get_bool("radar.useMaxWidth") == Some(false) {
                    serde_json::json!({"radar": {"useMaxWidth": false}})
                } else {
                    serde_json::Value::Null
                },
                title,
                &crate::radar::RadarSvgContext {
                    diagram_id,
                    viewport: options.root_viewport(crate::DiagramFamilyId::RADAR, diagram_id),
                    work_meter: options.work_meter(),
                },
            )
        }
        #[cfg(feature = "diagram-info")]
        BuiltinFamilyArtifact::Info(artifact) => {
            let diagram_id = options.diagram_id_or("merman");
            crate::info::render_info_svg(
                artifact.pair().layout(),
                artifact.typography_theme(),
                diagram_id,
                &options.root_viewport(crate::DiagramFamilyId::INFO, diagram_id),
                options.work_meter(),
            )
        }
        #[cfg(feature = "diagram-treemap")]
        BuiltinFamilyArtifact::Treemap(artifact) => {
            let diagram_id = options.diagram_id_or("treemap");
            let computed_length = options.text_measurer_for(TextMeasurementPhase::ComputedLength);
            crate::treemap::render_treemap_diagram_svg(
                artifact.pair().layout(),
                artifact.style(),
                diagram_id,
                &options.root_viewport(crate::DiagramFamilyId::TREEMAP, diagram_id),
                options.work_meter(),
                options.text_measurer(),
                &computed_length,
            )
        }
        #[cfg(feature = "diagram-venn")]
        BuiltinFamilyArtifact::Venn(artifact) => {
            let diagram_id = options.diagram_id_or("venn");
            merman_render_charts::venn::render_venn_svg(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                title,
                &merman_render_charts::venn::VennSvgContext {
                    diagram_id,
                    viewport: options.root_viewport(crate::DiagramFamilyId::VENN, diagram_id),
                    work_meter: options.work_meter(),
                    operation: options.family.session().operation_context(),
                },
            )
        }
        #[cfg(feature = "diagram-block")]
        BuiltinFamilyArtifact::Block(artifact) => block::render_block_diagram_svg_model_with_theme(
            artifact.pair().layout(),
            artifact.pair().semantic(),
            artifact.node_bindings(),
            artifact.edge_routes(),
            artifact.typography_theme(),
            artifact.prepared_labels(),
            options,
        ),
        #[cfg(feature = "diagram-er")]
        BuiltinFamilyArtifact::Er(artifact) => er::render_er_diagram_svg_model(
            artifact.pair().layout(),
            artifact.routes(),
            artifact.render_model(),
            artifact.entity_theme(),
            effective_config,
            title,
            measurer,
            options,
        ),
        #[cfg(feature = "diagram-quadrant-chart")]
        BuiltinFamilyArtifact::QuadrantChart(artifact) => {
            quadrantchart::render_quadrantchart_diagram_svg(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.point_theme(),
                &if effective_config
                    .get_path(&["quadrantChart", "$ref"])
                    .is_none()
                    && effective_config.get_bool("quadrantChart.useMaxWidth") == Some(false)
                {
                    serde_json::json!({"quadrantChart": {"useMaxWidth": false}})
                } else {
                    serde_json::Value::Null
                },
                options,
            )
        }
        #[cfg(feature = "diagram-xychart")]
        BuiltinFamilyArtifact::XyChart(artifact) => {
            use merman_render_charts::xychart::{
                XyChartSvgContext, render_xychart_svg_with_measurer,
            };

            let diagram_id = options.diagram_id_or("xychart");
            let context = XyChartSvgContext {
                diagram_id,
                viewport: options.root_viewport(crate::DiagramFamilyId::XY_CHART, diagram_id),
                work_meter: options.work_meter(),
                native_theme: options.native_family_theme(),
                canvas_background: options.family.session().canvas_background(),
                export_backdrop: options.family.session().export_backdrop(),
            };
            render_xychart_svg_with_measurer(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.style(),
                &context,
                measurer,
            )
        }
        #[cfg(feature = "diagram-git-graph")]
        BuiltinFamilyArtifact::GitGraph(artifact) => {
            use merman_render_graph::gitgraph::{
                GitGraphSvgContext, render_gitgraph_diagram_svg_model,
            };

            let diagram_id = options.diagram_id_or("merman");
            let context = GitGraphSvgContext {
                diagram_id,
                viewport: options.root_viewport(crate::DiagramFamilyId::GIT_GRAPH, diagram_id),
                work_meter: options.work_meter(),
            };
            render_gitgraph_diagram_svg_model(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.typography_theme(),
                effective_config,
                title,
                measurer,
                &context,
            )
        }
        #[cfg(feature = "diagram-tree-view")]
        BuiltinFamilyArtifact::TreeView(artifact) => {
            use crate::tree_view::{TreeViewSvgContext, render_tree_view_diagram_svg_model};

            let diagram_id = options.diagram_id_or("treeView");
            render_tree_view_diagram_svg_model(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.theme(),
                effective_config,
                &TreeViewSvgContext {
                    diagram_id,
                    viewport: options.root_viewport(crate::DiagramFamilyId::TREE_VIEW, diagram_id),
                    icon_registry: options.icon_registry(),
                    work_meter: options.work_meter(),
                    require_portable: options.family.session().portability_requirement()
                        == crate::theme::ThemePortabilityRequirement::RequirePortable,
                },
            )
        }
        #[cfg(feature = "diagram-ishikawa")]
        BuiltinFamilyArtifact::Ishikawa(artifact) => {
            let diagram_id = options.diagram_id_or("ishikawa");
            merman_render_structured::ishikawa::render_ishikawa_diagram_svg(
                artifact.pair().layout(),
                artifact.text_theme(),
                diagram_id,
                &options.root_viewport(crate::DiagramFamilyId::ISHIKAWA, diagram_id),
                options.work_meter(),
                options.family.session().operation_context(),
            )
        }
        #[cfg(feature = "diagram-event-modeling")]
        BuiltinFamilyArtifact::EventModeling(artifact) => {
            use crate::eventmodeling::{EventModelingSvgContext, render_eventmodeling_diagram_svg};

            let diagram_id = options.diagram_id_or("eventmodeling");
            render_eventmodeling_diagram_svg(
                artifact.pair().layout(),
                artifact.pair().semantic(),
                artifact.prepared(),
                &EventModelingSvgContext {
                    diagram_id,
                    viewport: options
                        .root_viewport(crate::DiagramFamilyId::EVENT_MODELING, diagram_id),
                    work_meter: options.work_meter(),
                },
            )
        }
        #[cfg(feature = "diagram-c4")]
        BuiltinFamilyArtifact::C4(artifact) => {
            use merman_render_core::config::json_bool;
            use serde_json::Value;

            let margin = |key| {
                effective_config
                    .get_path(&["c4", key])
                    .filter(|value| value.is_number() || value.is_string())
            };
            let svg_config = serde_json::json!({
                "look": effective_config.get_str("look"),
                "theme": effective_config.get_str("theme"),
                "handDrawnSeed": effective_config.get("handDrawnSeed").and_then(Value::as_number),
                "c4": {
                    "diagramMarginX": margin("diagramMarginX"),
                    "diagramMarginY": margin("diagramMarginY"),
                },
                "themeVariables": {
                    "background": effective_config.get_str("themeVariables.background"),
                    "useGradient": effective_config.get_path(&["themeVariables", "useGradient"]).and_then(json_bool),
                    "gradientStart": effective_config.get_str("themeVariables.gradientStart"),
                    "gradientStop": effective_config.get_str("themeVariables.gradientStop"),
                    "primaryBorderColor": effective_config.get_str("themeVariables.primaryBorderColor"),
                    "secondaryBorderColor": effective_config.get_str("themeVariables.secondaryBorderColor"),
                },
            });
            c4::render(artifact, &svg_config, title, options)
        }
    }
}

fn apply_theme_css(
    svg: String,
    effective_config: &(impl crate::config::ConfigLookup + ?Sized),
    session: &RenderSession,
) -> Result<(String, bool)> {
    const UNBALANCED_CSS_ERROR: &str = "{ /* ERROR: Unbalanced CSS */ }";

    let Some(theme_css) = effective_config
        .get("themeCSS")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|css| !css.is_empty() && *css != UNBALANCED_CSS_ERROR)
    else {
        return Ok((svg, false));
    };

    if !session.allows_trusted_theme_css() {
        return Err(Error::UntrustedThemeCss);
    }
    let metadata = SvgPostprocessMetadata::from_svg_with_execution(
        &svg,
        SvgPostprocessExecution::new(session),
    )?;
    let pipeline = SvgPipeline::parity()
        .with_postprocessor(ScopedCssPostprocessor::new(theme_css).with_existing_style_merge());
    pipeline
        .process_to_string_with_metadata(&svg, &metadata, session)
        .map(|svg| (svg, true))
}

#[cfg(test)]
mod operation_time_tests {
    use super::*;

    #[test]
    fn svg_execution_uses_the_operation_session_time() {
        let session = crate::environment::RenderEnvironment::deterministic()
            .with_runtime_policy(
                merman_model::runtime::RuntimePolicy::deterministic().with_fixed_unix_millis(1_000),
            )
            .begin_session()
            .expect("begin render session");
        let request = SvgRenderOptions::default();
        let debug = SvgDebugOptions::default();
        let execution = SvgExecution::unthemed_for_test(
            &request,
            &debug,
            &session,
            crate::DiagramFamilyId::ERROR,
        )
        .expect("SVG execution");

        assert_eq!(execution.unix_ms(), session.unix_millis());
    }
}

#[cfg(all(
    test,
    any(
        feature = "diagram-agentflow",
        feature = "diagram-class",
        feature = "diagram-er",
        feature = "diagram-flowchart",
        feature = "diagram-requirement",
        feature = "diagram-state",
        feature = "diagram-swimlane",
        feature = "diagram-usecase"
    )
))]
mod operation_rough_seed_tests {
    use super::*;

    #[test]
    fn svg_execution_preserves_truthy_javascript_number_seeds() {
        let session = crate::environment::RenderEnvironment::deterministic()
            .begin_session()
            .expect("begin render session");
        let request = SvgRenderOptions::default();
        let debug = SvgDebugOptions::default();
        let execution = SvgExecution::unthemed_for_test(
            &request,
            &debug,
            &session,
            crate::DiagramFamilyId::ERROR,
        )
        .expect("SVG execution");

        for seed in [
            serde_json::json!(-1),
            serde_json::json!(1.75),
            serde_json::json!(4_294_967_297_u64),
        ] {
            let seed = seed.as_f64().expect("numeric seed");
            assert_eq!(
                execution
                    .rough_randomness(seed, "render.test.roughjs")
                    .seed()
                    .number(),
                seed
            );
        }
    }

    #[test]
    fn svg_execution_resolves_falsy_seed_and_shared_math_random_stream() {
        let session = crate::environment::RenderEnvironment::deterministic()
            .begin_session()
            .expect("begin render session");
        let request = SvgRenderOptions::default();
        let debug = SvgDebugOptions::default();
        let execution = SvgExecution::unthemed_for_test(
            &request,
            &debug,
            &session,
            crate::DiagramFamilyId::ERROR,
        )
        .expect("SVG execution");

        for seed in [0.0, -0.0] {
            assert_eq!(
                execution
                    .rough_randomness(seed, "render.test.roughjs")
                    .seed()
                    .number(),
                execution.seed() as f64
            );
        }

        let randomness = execution.rough_randomness(0.0, "render.test.roughjs");
        assert_eq!(
            randomness.math_random().initial_seed(),
            session
                .operation_context()
                .derive_u64("render.test.roughjs", 0)
        );
        assert_ne!(
            randomness.math_random().initial_seed(),
            execution
                .rough_randomness(0.0, "render.other.roughjs")
                .math_random()
                .initial_seed()
        );
    }
}

#[cfg(test)]
mod diagram_id_projection_tests {
    use super::*;
    use crate::resources::{RenderResourcePolicy, ResourceLimitId};
    use merman_render_core::svg_css::{scoped_drop_shadow, scoped_svg_url};

    fn bounded_execution(maximum: usize) -> (RenderSession, SvgDebugOptions) {
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, maximum)
            .expect("valid SVG byte ceiling");
        let session = crate::environment::RenderEnvironment::deterministic()
            .with_resource_policy(policy)
            .begin_session()
            .expect("begin render session");
        let debug = SvgDebugOptions::default();
        (session, debug)
    }

    #[test]
    fn controlled_diagram_id_normalization_matches_the_public_sanitizer() {
        let session = crate::environment::RenderEnvironment::deterministic()
            .begin_session()
            .expect("begin render session");
        for raw in [
            "",
            "   ",
            "diagram",
            "merman-prepared-state-17",
            "merman-prepared-invalid",
            "merman.prepared---state-17",
            "merman-prepared-",
            "1diagram",
            "--",
            "a.b:c",
            "éclair",
            "  a---b  ",
            "m",
            "\u{2003}a:b\u{2003}",
        ] {
            let request = SvgRenderOptions {
                diagram_id: Some(raw.to_string()),
                ..SvgRenderOptions::default()
            };
            let normalized = normalize_svg_render_options(&request, &session)
                .expect("controlled normalization succeeds");
            assert_eq!(
                normalized.diagram_id.as_deref(),
                Some(sanitize_svg_id(raw).as_str()),
                "raw diagram id {raw:?}"
            );
        }
    }

    #[test]
    fn normalized_diagram_id_is_included_in_controlled_byte_preflight() {
        use crate::resources::{RenderResourcePolicy, ResourceLimitId};
        let request = SvgRenderOptions {
            diagram_id: Some("merman-prepared-state-17".into()),
            ..Default::default()
        };
        let normalized = sanitize_svg_id(request.diagram_id.as_deref().unwrap());
        for max in [normalized.len(), normalized.len() - 1] {
            let session = crate::environment::RenderEnvironment::deterministic()
                .with_resource_policy(
                    RenderResourcePolicy::unbounded_for_trusted_input()
                        .with_limit(ResourceLimitId::MaxSvgBytes, max)
                        .unwrap(),
                )
                .begin_session()
                .unwrap();
            match normalize_svg_render_options(&request, &session) {
                Ok(options) => {
                    assert_eq!(max, normalized.len());
                    assert_eq!(options.diagram_id.as_deref(), Some(normalized.as_str()));
                }
                Err(Error::ResourceLimitExceeded(limit)) => {
                    assert_eq!(max, normalized.len() - 1);
                    assert_eq!(limit.max, max);
                    assert_eq!(limit.actual, normalized.len());
                    assert_eq!(limit.limit, ResourceLimitId::MaxSvgBytes.as_str());
                }
                Err(error) => panic!("unexpected controlled diagram id failure: {error:?}"),
            }
        }
    }

    #[test]
    fn controlled_diagram_id_session_rejects_preexisting_cancellation() {
        let control = merman_model::OperationControl::new();
        control.cancel();
        let error = match crate::environment::RenderEnvironment::deterministic()
            .begin_session_with_control(control)
        {
            Err(error) => error,
            Ok(_) => panic!("pre-cancelled render session must fail closed"),
        };
        assert!(matches!(
            error,
            crate::environment::RenderEnvironmentError::Cancelled(cancelled)
                if cancelled.phase == OperationPhase::Layout
        ));
    }

    #[test]
    fn diagram_id_occurrences_enforce_exact_n_and_n_minus_one() {
        let request = SvgRenderOptions {
            diagram_id: Some("abc".to_string()),
            ..SvgRenderOptions::default()
        };

        let (session, debug) = bounded_execution(6);
        let execution = SvgExecution::unthemed_for_test(
            &request,
            &debug,
            &session,
            crate::DiagramFamilyId::ERROR,
        )
        .expect("SVG execution");
        let diagram_id = execution.diagram_id_or("fallback");
        assert_eq!(format!("{diagram_id}{diagram_id}"), "abcabc");
        execution
            .finish_diagram_id_projection()
            .expect("exact diagram-id contribution is admitted");

        let (session, debug) = bounded_execution(5);
        let execution = SvgExecution::unthemed_for_test(
            &request,
            &debug,
            &session,
            crate::DiagramFamilyId::ERROR,
        )
        .expect("SVG execution");
        let diagram_id = execution.diagram_id_or("fallback");
        assert_eq!(format!("{diagram_id}"), "abc");
        assert_eq!(format!("{diagram_id}"), "");
        let error = execution
            .finish_diagram_id_projection()
            .expect_err("N-1 must reject the second occurrence");
        let Error::ResourceLimitExceeded(details) = error else {
            panic!("expected SVG byte resource rejection");
        };
        assert_eq!(details.limit, "max_svg_bytes");
        assert_eq!(details.actual, 6);
        assert_eq!(details.max, 5);
        assert_eq!(
            details.phase,
            crate::resources::ResourceLimitPhase::SvgOutput
        );
    }

    #[test]
    fn diagram_id_projection_terminal_is_replayed_at_emit_boundaries() {
        let request = SvgRenderOptions {
            diagram_id: Some("abc".to_string()),
            ..SvgRenderOptions::default()
        };
        let (session, debug) = bounded_execution(2);
        let execution = SvgExecution::unthemed_for_test(
            &request,
            &debug,
            &session,
            crate::DiagramFamilyId::ERROR,
        )
        .expect("SVG execution");
        let diagram_id = execution.diagram_id_or("fallback");
        assert_eq!(format!("{diagram_id}"), "");

        let error = execution
            .checkpoint_emit()
            .expect_err("a failed ID projection must stop the next emit boundary");
        let Error::ResourceLimitExceeded(details) = error else {
            panic!("expected SVG byte resource rejection");
        };
        assert_eq!(details.limit, "max_svg_bytes");
        assert_eq!(details.actual, 3);
        assert_eq!(details.max, 2);
        assert_eq!(
            details.phase,
            crate::resources::ResourceLimitPhase::SvgOutput
        );
    }

    #[test]
    fn reusable_scoped_id_adapter_projects_each_output_occurrence() {
        let request = SvgRenderOptions {
            diagram_id: Some("abc".to_string()),
            ..SvgRenderOptions::default()
        };
        let (session, debug) = bounded_execution(5);
        let execution = SvgExecution::unthemed_for_test(
            &request,
            &debug,
            &session,
            crate::DiagramFamilyId::ERROR,
        )
        .expect("SVG execution");
        let marker_url = scoped_svg_url(execution.diagram_id_or("fallback"), "arrowhead");

        assert_eq!(format!("{marker_url}"), "url(#abc-arrowhead)");
        assert_eq!(format!("{marker_url}"), "url(#-arrowhead)");
        let error = execution
            .finish_diagram_id_projection()
            .expect_err("reusing a derived ID must charge the diagram ID again");
        let Error::ResourceLimitExceeded(details) = error else {
            panic!("expected SVG byte resource rejection");
        };
        assert_eq!(details.limit, "max_svg_bytes");
        assert_eq!(details.actual, 6);
        assert_eq!(details.max, 5);
    }

    #[test]
    fn repeated_drop_shadow_references_project_each_diagram_id_occurrence() {
        let request = SvgRenderOptions {
            diagram_id: Some("abc".to_string()),
            ..SvgRenderOptions::default()
        };
        let (session, debug) = bounded_execution(5);
        let execution = SvgExecution::unthemed_for_test(
            &request,
            &debug,
            &session,
            crate::DiagramFamilyId::ERROR,
        )
        .expect("SVG execution");
        let drop_shadow = scoped_drop_shadow(
            execution.diagram_id_or("fallback"),
            "url(#drop-shadow) url(#drop-shadow)",
        );

        assert_eq!(
            format!("{drop_shadow}"),
            "url(#abc-drop-shadow) url(#-drop-shadow)"
        );
        let error = execution
            .finish_diagram_id_projection()
            .expect_err("N-1 must reject the repeated themed URL reference");
        let Error::ResourceLimitExceeded(details) = error else {
            panic!("expected SVG byte resource rejection");
        };
        assert_eq!(details.limit, "max_svg_bytes");
        assert_eq!(details.actual, 6);
        assert_eq!(details.max, 5);
    }
}
