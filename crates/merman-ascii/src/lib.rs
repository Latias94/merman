#![forbid(unsafe_code)]
#![warn(missing_docs)]
//! ASCII and Unicode output for 35 Mermaid families. With `all-diagrams`, 34 families render
//! diagrams and `Info` produces structured text. Narrow viewports can request a readable
//! fallback on demand in `Plain` mode. See the [ASCII support matrix](https://github.com/Latias94/merman/blob/main/docs/rendering/ASCII_SUPPORT_MATRIX.md).
//!
//! Pass canonical or full data from `merman-model` together with the caller's operation
//! control, runtime context and resource policy. A single operation covers the primary
//! layout and any requested fallback.
//!
//! Inspect the compiled adapters before presenting terminal output options to a user.
//!
//! ```rust
//! # #[cfg(feature = "all-diagrams")]
//! # {
//! use merman_ascii::{ascii_diagrammatic_diagram_types, ascii_supported_diagram_types};
//!
//! let supported = ascii_supported_diagram_types();
//! let diagrams = ascii_diagrammatic_diagram_types();
//! assert_eq!((supported.len(), diagrams.len()), (35, 34));
//! assert!(supported.contains(&"info") && !diagrams.contains(&"info"));
//! # }
//! ```

#[cfg(test)]
extern crate self as merman_ascii;
#[cfg(all(
    test,
    any(
        feature = "diagram-flowchart",
        feature = "diagram-swimlane",
        feature = "diagram-sequence",
        feature = "diagram-mindmap",
        feature = "diagram-tree-view"
    )
))]
#[path = "../tests/support/full_model.rs"]
mod full_test_support;

mod capability;
mod output;

pub use capability::{
    ascii_capabilities, ascii_diagrammatic_diagram_types, ascii_supported_diagram_types,
};
pub use merman_ascii_core::{
    ASCII_OUTPUT_SCHEMA_VERSION, ASCII_RESOURCE_LIMIT_COUNT, ASCII_RESOURCE_LIMIT_DESCRIPTORS,
    AsciiCapability, AsciiCapabilityEvidence, AsciiCharset, AsciiColorMode, AsciiColorRole,
    AsciiColorTheme, AsciiDiagram, AsciiDirection, AsciiError, AsciiEvidenceKind, AsciiExtent,
    AsciiFallbackReason, AsciiGraphPresentation, AsciiGraphRoutingSpace, AsciiLayoutProfile,
    AsciiOptionParseError, AsciiOutputEncoding, AsciiOverflowPolicy, AsciiPrimaryProjection,
    AsciiProjection, AsciiRenderOptions, AsciiResourceLimitCause, AsciiResourceLimitDescriptor,
    AsciiResourceLimitExceeded, AsciiResourceLimitId, AsciiResourceLimitOverrideError,
    AsciiResourceLimitPhase, AsciiResourcePolicy, AsciiRgb, AsciiSemanticCoverage,
    AsciiSourceContext, AsciiSupportLevel, AsciiTerminalPalette, AsciiTrimPolicy,
    AsciiViewportPolicy, MAX_ASCII_DOCUMENT_CELLS_RESOURCE_LIMIT_ID,
    MAX_ASCII_GRAPHEME_BYTES_RESOURCE_LIMIT_ID, MAX_ASCII_GRID_CELLS_RESOURCE_LIMIT_ID,
    MAX_ASCII_LAYOUT_WORK_UNITS_RESOURCE_LIMIT_ID, MAX_ASCII_NESTING_DEPTH_RESOURCE_LIMIT_ID,
    MAX_ASCII_OUTPUT_BYTES_RESOURCE_LIMIT_ID, OverflowPolicy, Result, TerminalWidthProfile,
    ascii_resource_profile_value, normalize_terminal_diagnostic, normalize_terminal_text,
};
pub use output::{
    AsciiFallbackCapability, AsciiOutput, AsciiOutputMetadata, AsciiOutputOutcome,
    AsciiOutputReport, FallbackMetadata, Lossiness,
};

use merman_ascii_core::output::PrimaryDocument;
#[cfg(any(
    test,
    feature = "diagram-agentflow",
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-requirement"
))]
use merman_ascii_core::safe_text;
use merman_ascii_core::{color, layout_selection, operation, options, resource};
#[cfg(test)]
use merman_ascii_core::{error, text};
use merman_model::runtime::OperationContext;
use merman_model::{ParsedSemanticDiagram, SemanticDiagramModel};
use output::dispatch;

/// Stateless terminal renderer that projects Mermaid models to ASCII or Unicode text.
#[derive(Debug, Clone, Default)]
pub struct AsciiRenderer {
    options: AsciiRenderOptions,
}

struct AsciiRenderRequest<'a> {
    viewport: AsciiViewportPolicy,
    control: &'a merman_model::OperationControl,
    context: &'a OperationContext,
    resources: AsciiResourcePolicy,
}

enum AsciiInput<'a> {
    Canonical(&'a SemanticDiagramModel),
    Borrowed(&'a AsciiDiagram<'a>),
}

impl<'a> AsciiRenderRequest<'a> {
    const fn new(
        viewport: AsciiViewportPolicy,
        control: &'a merman_model::OperationControl,
        context: &'a OperationContext,
        resources: AsciiResourcePolicy,
    ) -> Self {
        Self {
            viewport,
            control,
            context,
            resources,
        }
    }
}

impl AsciiRenderer {
    /// Creates an [`AsciiRenderer`] after validating `options`.
    ///
    /// # Errors
    ///
    /// Returns an error if `options` fails validation.
    pub fn new(options: AsciiRenderOptions) -> Result<Self> {
        options.validate()?;
        Ok(Self { options })
    }

    /// Returns the validated render options used by this renderer.
    pub fn options(&self) -> &AsciiRenderOptions {
        &self.options
    }

    /// Renders a typed model using caller-owned operation control, runtime context, and resources.
    ///
    /// This convenience entrypoint projects the canonical report down to text. It never creates
    /// a replacement operation, deadline, runtime context, or resource policy.
    ///
    /// Detached models use their model-kind identity. In particular, the shared Flowchart
    /// payload requires `diagram-flowchart`; use a parser-owned value with [`Self::render_parsed`]
    /// to preserve Swimlane's distinct language identity.
    pub fn render_model(
        &self,
        model: &AsciiDiagram<'_>,
        control: &merman_model::OperationControl,
        context: &OperationContext,
        resources: AsciiResourcePolicy,
    ) -> Result<String> {
        let config = merman_model::MermaidConfig::empty_object();
        self.render_model_report(
            model,
            AsciiSourceContext {
                diagram_type: model.kind(),
                config: &config,
                semantic_config: &config,
                title: None,
            },
            AsciiViewportPolicy::unrestricted(),
            control,
            context,
            resources,
        )
        .map(AsciiOutput::into_text)
    }

    /// Renders a typed model and returns logical extent/projection/overflow metadata.
    pub fn render_model_report(
        &self,
        model: &AsciiDiagram<'_>,
        source: AsciiSourceContext<'_>,
        viewport: AsciiViewportPolicy,
        control: &merman_model::OperationControl,
        context: &OperationContext,
        resources: AsciiResourcePolicy,
    ) -> Result<AsciiOutput> {
        self.render_report(
            AsciiInput::Borrowed(model),
            source,
            AsciiRenderRequest::new(viewport, control, context, resources),
        )
    }

    fn render_report(
        &self,
        input: AsciiInput<'_>,
        metadata: AsciiSourceContext<'_>,
        request: AsciiRenderRequest<'_>,
    ) -> Result<AsciiOutput> {
        let AsciiRenderRequest {
            viewport,
            control,
            context,
            resources,
        } = request;
        viewport.validate()?;
        let render_ledger = resource::ResourceContext::new(resources);
        let graph_planning = operation::GraphPlanningBudget::for_presentation_and_policy(
            self.options.graph_presentation,
            resources,
        );
        let execution = operation::AsciiExecution::new(control, &resources)
            .with_unix_millis(context.unix_millis())
            .with_viewport(viewport)
            .with_render_ledger(&render_ledger)
            .with_graph_planning(&graph_planning);
        let requested_policies = self.options.resolve_policies();
        let capability = capability::capability_for_diagram_type(metadata.diagram_type);
        execution.checkpoint(merman_model::OperationPhase::Admission)?;
        dispatch::validate_local_handler(metadata.diagram_type)?;
        layout_selection::validate_viewport(self.options.layout_profile, viewport)?;
        dispatch::validate_primary_request(capability, &requested_policies)?;
        dispatch::validate_fallback_request(capability, &requested_policies, viewport)?;
        let prepared;
        let model = match input {
            AsciiInput::Canonical(model) => {
                prepared = output::prepare_model(model, metadata, execution)?;
                &prepared
            }
            AsciiInput::Borrowed(model) => model,
        };
        if !matches!(model, AsciiDiagram::Unsupported(_)) {
            dispatch::validate_model_identity(model.kind(), metadata.diagram_type)?;
        }
        let selected = layout_selection::select(
            self.options,
            viewport,
            execution,
            |options, candidate_execution| {
                let policies = options.resolve_policies();
                dispatch::render_primary(
                    model,
                    merman_ascii_core::output::FamilyContext {
                        policies: &policies,
                        execution: candidate_execution,
                        local_time_zone: context.local_time_zone(),
                        source: metadata,
                    },
                )
            },
        )?;
        self.finish_report(
            model,
            metadata,
            viewport,
            execution,
            selected,
            context.local_time_zone(),
        )
    }

    fn finish_report(
        &self,
        model: &AsciiDiagram<'_>,
        metadata: AsciiSourceContext<'_>,
        viewport: AsciiViewportPolicy,
        execution: operation::AsciiExecution<'_>,
        selected: layout_selection::SelectedLayout,
        local_time_zone: &merman_model::time::LocalTimeZone,
    ) -> Result<AsciiOutput> {
        let capability = capability::capability_for_diagram_type(metadata.diagram_type);
        let policies = self
            .options
            .with_layout_profile(selected.profile)
            .resolve_policies();
        let fallback_capability = capability.is_some_and(|capability| {
            capability.supports_fallback_encoding(policies.output.encoding)
        });
        let mut output_context = output::OutputBuildContext {
            color_mode: policies.output.color_mode,
            profile: policies.output.terminal_width_profile,
            layout_profile: selected.profile,
            policy: viewport,
            execution,
        };
        let requested_profile = self.options.layout_profile;
        let compact_attempted = selected.compact_attempted;
        let annotate = |mut output: AsciiOutput| {
            output.requested_layout_profile = requested_profile;
            output.requested_graph_presentation = self.options.graph_presentation;
            output.compact_attempted = compact_attempted;
            output
        };
        let fallback = |extent, reading, reason| {
            let family = merman_ascii_core::output::FamilyContext {
                policies: &policies,
                execution,
                local_time_zone,
                source: metadata,
            };
            output::build_family_fallback(model, family, extent, reading, reason, output_context)
                .map(annotate)
        };
        let (primary, facts) = match selected.candidate {
            layout_selection::LayoutCandidate::PlanningMiss(error) => {
                let Some(reason) = error.graph_planning_fallback_reason() else {
                    return Err(error);
                };
                return fallback(None, None, reason);
            }
            layout_selection::LayoutCandidate::Measured { output, facts } => (output, facts),
            layout_selection::LayoutCandidate::Overflow(primary_extent) => {
                if viewport.overflow == OverflowPolicy::Error {
                    return Err(AsciiError::WidthOverflow {
                        max_width: viewport.max_width.expect("overflow requires a width bound"),
                        actual_width: primary_extent.width,
                        profile: policies.output.terminal_width_profile,
                    });
                }
                return fallback(
                    Some(primary_extent),
                    None,
                    AsciiFallbackReason::PrimaryOverflow,
                );
            }
        };
        let projection = facts.projection;
        let deferred_document = facts.document == PrimaryDocument::Deferred;

        let primary_extent = primary.metrics().extent;
        let overflowed = viewport
            .max_width
            .is_some_and(|max_width| primary_extent.width > max_width);
        if overflowed && viewport.overflow == OverflowPolicy::Fallback {
            if !fallback_capability {
                return Err(AsciiError::FallbackUnavailable {
                    diagram_type: metadata.diagram_type.to_string(),
                    max_width: viewport.max_width.expect("fallback requires a width bound"),
                    actual_width: primary_extent.width,
                });
            }
            let reading = (projection == AsciiProjection::StructuredText).then_some(primary);
            return fallback(
                Some(primary_extent),
                reading,
                AsciiFallbackReason::PrimaryOverflow,
            );
        }
        if deferred_document {
            output_context.policy = viewport.trim(AsciiTrimPolicy::Preserve);
            // Reading documents use candidate-local cell storage and shared work.
            // Commit only the selected document, after any width replacement has been decided.
            primary.admit_document(execution)?;
        }
        let mut output =
            output::build_output(metadata.diagram_type, primary, projection, output_context)?;
        output.fallback.capability = if fallback_capability {
            output::AsciiFallbackCapability::Available
        } else {
            output::AsciiFallbackCapability::Unsupported
        };
        Ok(annotate(output))
    }

    /// Renders canonical semantics without graphical or compatibility-JSON preparation.
    ///
    /// Admission uses the parsed logical family, so enabling the shared Flowchart implementation
    /// for Swimlane does not admit Flowchart source, or vice versa.
    pub fn render_parsed(
        &self,
        parsed: &ParsedSemanticDiagram,
        control: &merman_model::OperationControl,
        context: &OperationContext,
        resources: AsciiResourcePolicy,
    ) -> Result<String> {
        self.render_parsed_report(
            parsed,
            AsciiViewportPolicy::unrestricted(),
            control,
            context,
            resources,
        )
        .map(AsciiOutput::into_text)
    }

    /// Renders canonical data with declared metadata and reports extent, projection, and overflow.
    pub fn render_parsed_report(
        &self,
        parsed: &ParsedSemanticDiagram,
        viewport: AsciiViewportPolicy,
        control: &merman_model::OperationControl,
        context: &OperationContext,
        resources: AsciiResourcePolicy,
    ) -> Result<AsciiOutput> {
        self.render_report(
            AsciiInput::Canonical(&parsed.model),
            AsciiSourceContext::from(&parsed.metadata),
            AsciiRenderRequest::new(viewport, control, context, resources),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "diagram-flowchart")]
    use merman_model::families::flowchart::{
        FlowEdge, FlowEdgeMarker, FlowEdgeStroke, FlowEdgeVisibility, FlowNode, FlowSubgraph,
        FlowchartModel,
    };
    #[cfg(feature = "diagram-mindmap")]
    use merman_model::families::mindmap::{MindmapDiagramRenderModel, MindmapDiagramRenderNode};
    #[cfg(feature = "diagram-tree-view")]
    use merman_model::families::tree_view::{TreeViewDiagramModel, TreeViewNode};
    #[cfg(any(
        feature = "diagram-flowchart",
        feature = "diagram-mindmap",
        feature = "diagram-tree-view"
    ))]
    use merman_model::presentation::RenderSemanticModel;

    #[cfg(any(
        feature = "diagram-flowchart",
        feature = "diagram-mindmap",
        feature = "diagram-tree-view"
    ))]
    fn render_model(model: &RenderSemanticModel, options: &AsciiRenderOptions) -> Result<String> {
        render_model_with_resources(model, options, AsciiResourcePolicy::default())
    }

    #[cfg(any(
        feature = "diagram-flowchart",
        feature = "diagram-mindmap",
        feature = "diagram-tree-view"
    ))]
    fn render_model_with_resources(
        model: &RenderSemanticModel,
        options: &AsciiRenderOptions,
        resources: AsciiResourcePolicy,
    ) -> Result<String> {
        let context = merman_model::runtime::RuntimePolicy::deterministic()
            .begin_operation()
            .expect("deterministic test operation context");
        AsciiRenderer::new(*options)?.render_model(
            &full_test_support::view(model),
            &merman_model::OperationControl::new(),
            &context,
            resources,
        )
    }

    #[cfg(feature = "diagram-flowchart")]
    fn render_flowchart(model: &FlowchartModel, options: &AsciiRenderOptions) -> Result<String> {
        render_model(&RenderSemanticModel::Flowchart(model.clone()), options)
    }

    #[cfg(feature = "diagram-flowchart")]
    fn render_flowchart_with_resources(
        model: &FlowchartModel,
        options: &AsciiRenderOptions,
        resources: AsciiResourcePolicy,
    ) -> Result<String> {
        render_model_with_resources(
            &RenderSemanticModel::Flowchart(model.clone()),
            options,
            resources,
        )
    }

    #[cfg(feature = "diagram-flowchart")]
    fn empty_flowchart() -> FlowchartModel {
        FlowchartModel {
            keyword: "graph".to_string(),
            acc_descr: None,
            acc_title: None,
            class_defs: Default::default(),
            direction: None,
            edge_defaults: None,
            vertex_calls: Vec::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
            subgraphs: Vec::new(),
            dropped_subgraph_members: Vec::new(),
            subgraph_vertex_styles: Default::default(),
            label_sources: Default::default(),
            tooltips: Default::default(),
            warning_facts: Vec::new(),
        }
    }

    #[cfg(feature = "diagram-flowchart")]
    fn node(id: &str) -> FlowNode {
        FlowNode {
            id: id.to_string(),
            provenance: Default::default(),
            label: Some(id.to_string()),
            label_type: None,
            layout_shape: None,
            shape: None,
            icon: None,
            form: None,
            pos: None,
            img: None,
            constraint: None,
            asset_width: None,
            asset_height: None,
            classes: Vec::new(),
            styles: Vec::new(),
            link: None,
            link_target: None,
            have_callback: false,
        }
    }

    #[cfg(feature = "diagram-flowchart")]
    fn edge(from: &str, to: &str) -> FlowEdge {
        FlowEdge {
            id: format!("{from}-{to}"),
            from: from.to_string(),
            to: to.to_string(),
            label: None,
            label_type: None,
            edge_type: None,
            arrow: "-->".to_string(),
            start_marker: FlowEdgeMarker::None,
            end_marker: FlowEdgeMarker::Point,
            is_user_defined_id: false,
            stroke: None,
            stroke_kind: FlowEdgeStroke::Normal,
            visibility: FlowEdgeVisibility::Visible,
            interpolate: None,
            classes: Vec::new(),
            style: Vec::new(),
            animate: None,
            animation: None,
            step: None,
            length: 1,
        }
    }

    #[test]
    #[cfg(feature = "diagram-timeline")]
    fn clean_primary_reports_the_selected_projection_without_serializing_a_fallback() {
        use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};
        let renderer = AsciiRenderer::new(AsciiRenderOptions::ascii()).unwrap();
        let policies = renderer.options().resolve_policies();
        let viewport = AsciiViewportPolicy::with_max_width(4).overflow(OverflowPolicy::Fallback);
        let resources = AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, 4)
            .unwrap();
        let control = merman_model::OperationControl::new();
        let execution =
            operation::AsciiExecution::new(&control, &resources).with_viewport(viewport);
        let local_time_zone = merman_model::time::LocalTimeZone::utc();
        let config = merman_model::MermaidConfig::default();
        let source = AsciiSourceContext {
            diagram_type: "timeline",
            title: None,
            config: &config,
            semantic_config: &config,
        };
        let family = FamilyContext {
            policies: &policies,
            execution,
            local_time_zone: &local_time_zone,
            source,
        };
        let model = AsciiDiagram::Timeline(&Default::default());
        let selected =
            layout_selection::select(*renderer.options(), viewport, execution, |_, _| {
                Ok(RenderedPrimary::diagrammatic("A->B".into()))
            })
            .unwrap();
        let output = renderer
            .finish_report(
                &model,
                source,
                viewport,
                execution,
                selected,
                &local_time_zone,
            )
            .unwrap();
        assert_eq!(output.projection, AsciiProjection::Diagrammatic);
        assert_eq!(output.text, "A->B");
        assert!(!output.fallback.attempted);
        let fallback = FallbackContext {
            family,
            max_width: 2,
        };
        let mut doc = fallback.reading().unwrap();
        doc.line("abc").unwrap();
        let reading = RenderedPrimary::reading(doc).unwrap();
        assert_eq!(reading.text, "ab\nc");
        assert_eq!(reading.facts.projection, AsciiProjection::StructuredText);
        assert_eq!(reading.facts.document, PrimaryDocument::Deferred);
    }

    #[test]
    fn default_options_match_initial_reference_defaults() {
        let options = AsciiRenderOptions::default();
        assert_eq!(options.charset, AsciiCharset::Unicode);
        assert_eq!(
            options.terminal_width_profile,
            TerminalWidthProfile::Unicode
        );
        assert_eq!(options.default_direction, AsciiDirection::LeftRight);
        assert_eq!(options.color_mode, AsciiColorMode::Plain);
        assert_eq!(options.color_theme, AsciiColorTheme::default_light());
        assert_eq!(options.box_border_padding, 1);
        assert_eq!(options.graph_padding_x, 5);
        assert_eq!(options.graph_padding_y, 5);
        assert_eq!(options.flowchart_node_label_wrap_width, 40);
        assert_eq!(options.sequence_participant_spacing, 5);
        assert_eq!(options.sequence_message_spacing, 1);
        assert_eq!(options.sequence_self_message_width, 4);
        assert!(!options.sequence_mirror_actors);
        assert_eq!(options.xychart_vertical_plot_height, 5);
        assert_eq!(options.xychart_category_band_width, 3);
        assert_eq!(options.xychart_horizontal_plot_width, 10);
        assert!(!options.relation_summary_diagnostics);
    }

    #[test]
    fn options_builder_sets_color_mode_and_theme() {
        let edge_arrow = AsciiRgb::from_hex24(0x7aa2f7);
        let theme =
            AsciiColorTheme::default_dark().with_role(AsciiColorRole::EdgeArrow, edge_arrow);

        let options = AsciiRenderOptions::unicode()
            .with_color_mode(AsciiColorMode::TrueColor)
            .with_color_theme(theme);

        assert_eq!(options.color_mode, AsciiColorMode::TrueColor);
        assert_eq!(
            options.color_theme.color_for(AsciiColorRole::EdgeArrow),
            edge_arrow
        );
        assert_eq!(
            options
                .color_theme
                .color_for(AsciiColorRole::ChartSeries(9)),
            AsciiColorTheme::default_dark().color_for(AsciiColorRole::ChartSeries(1))
        );
    }

    #[test]
    fn options_builder_sets_terminal_width_profile() {
        let options =
            AsciiRenderOptions::unicode().with_terminal_width_profile(TerminalWidthProfile::Cjk);

        assert_eq!(options.terminal_width_profile, TerminalWidthProfile::Cjk);
    }

    #[test]
    fn options_builder_sets_sequence_mirror_actors() {
        let options = AsciiRenderOptions::unicode().with_sequence_mirror_actors(true);

        assert!(options.sequence_mirror_actors);
    }

    #[test]
    fn options_builder_sets_flowchart_node_label_wrap_width() {
        let options = AsciiRenderOptions::unicode().with_flowchart_node_label_wrap_width(24);

        assert_eq!(options.flowchart_node_label_wrap_width, 24);
    }

    #[test]
    fn options_builder_sets_xychart_plot_area_dimensions() {
        let options = AsciiRenderOptions::ascii()
            .with_xychart_vertical_plot_height(8)
            .with_xychart_category_band_width(4)
            .with_xychart_horizontal_plot_width(24);

        assert_eq!(options.xychart_vertical_plot_height, 8);
        assert_eq!(options.xychart_category_band_width, 4);
        assert_eq!(options.xychart_horizontal_plot_width, 24);
    }

    #[test]
    fn resource_policy_sets_typed_grid_cell_limit() {
        let mut resources = AsciiResourcePolicy::default();
        resources
            .apply_limit(AsciiResourceLimitId::MaxGridCells, 42)
            .unwrap();

        assert_eq!(
            resources.value(AsciiResourceLimitId::MaxGridCells),
            Some(42)
        );
    }

    #[test]
    fn options_builder_sets_relation_summary_diagnostics() {
        let options = AsciiRenderOptions::ascii().with_relation_summary_diagnostics(true);

        assert!(options.relation_summary_diagnostics);
    }

    #[test]
    fn validates_sequence_self_message_width() {
        let mut options = AsciiRenderOptions::default();
        options.sequence_self_message_width = 1;

        assert_eq!(
            options.validate(),
            Err(AsciiError::InvalidOption {
                field: "sequence_self_message_width",
                message: "must be at least 2",
            })
        );
    }

    #[test]
    fn validates_flowchart_node_label_wrap_width() {
        let mut options = AsciiRenderOptions::default();
        options.flowchart_node_label_wrap_width = 0;

        assert_eq!(
            options.validate(),
            Err(AsciiError::InvalidOption {
                field: "flowchart_node_label_wrap_width",
                message: "must be greater than 0",
            })
        );
    }

    #[test]
    fn validates_xychart_plot_area_dimensions() {
        let cases = [
            (
                {
                    let mut options = AsciiRenderOptions::default();
                    options.xychart_vertical_plot_height = 1;
                    options
                },
                "xychart_vertical_plot_height",
                "must be at least 2",
            ),
            (
                {
                    let mut options = AsciiRenderOptions::default();
                    options.xychart_category_band_width = 0;
                    options
                },
                "xychart_category_band_width",
                "must be greater than 0",
            ),
            (
                {
                    let mut options = AsciiRenderOptions::default();
                    options.xychart_horizontal_plot_width = 1;
                    options
                },
                "xychart_horizontal_plot_width",
                "must be at least 2",
            ),
        ];

        for (options, field, message) in cases {
            assert_eq!(
                options.validate(),
                Err(AsciiError::InvalidOption { field, message })
            );
        }
    }

    #[test]
    #[cfg(feature = "diagram-flowchart")]
    fn render_model_routes_basic_flowchart_to_graph_renderer() {
        let model = RenderSemanticModel::Flowchart(empty_flowchart());

        let rendered = render_model(&model, &AsciiRenderOptions::default()).unwrap();

        assert_eq!(rendered, "");
    }

    #[cfg(feature = "diagram-tree-view")]
    fn tree_view_model() -> TreeViewDiagramModel {
        TreeViewDiagramModel {
            acc_title: None,
            acc_descr: None,
            title: None,
            root: TreeViewNode {
                id: 0,
                level: -1,
                name: "/".to_string(),
                children: vec![TreeViewNode {
                    id: 1,
                    level: 0,
                    name: "Root".to_string(),
                    children: vec![
                        TreeViewNode {
                            id: 2,
                            level: 1,
                            name: "Child1".to_string(),
                            children: Vec::new(),
                            ..Default::default()
                        },
                        TreeViewNode {
                            id: 3,
                            level: 1,
                            name: "Child2".to_string(),
                            children: Vec::new(),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                }],
                ..Default::default()
            },
        }
    }

    #[cfg(feature = "diagram-mindmap")]
    fn mindmap_model() -> MindmapDiagramRenderModel {
        MindmapDiagramRenderModel {
            nodes: vec![
                MindmapDiagramRenderNode {
                    id: "0".to_string(),
                    dom_id: "node_0".to_string(),
                    label: "Root".to_string(),
                    label_type: String::new(),
                    is_group: false,
                    shape: "defaultMindmapNode".to_string(),
                    width: 40.0,
                    height: 24.0,
                    padding: 10.0,
                    css_classes: "mindmap-node section-root section--1".to_string(),
                    css_styles: Vec::new(),
                    look: "classic".to_string(),
                    icon: None,
                    x: None,
                    y: None,
                    level: 0,
                    node_id: "0".to_string(),
                    node_type: 0,
                    section: None,
                },
                MindmapDiagramRenderNode {
                    id: "1".to_string(),
                    dom_id: "node_1".to_string(),
                    label: "Child".to_string(),
                    label_type: String::new(),
                    is_group: false,
                    shape: "defaultMindmapNode".to_string(),
                    width: 40.0,
                    height: 24.0,
                    padding: 10.0,
                    css_classes: "mindmap-node section-0".to_string(),
                    css_styles: Vec::new(),
                    look: "classic".to_string(),
                    icon: None,
                    x: None,
                    y: None,
                    level: 1,
                    node_id: "1".to_string(),
                    node_type: 0,
                    section: None,
                },
            ],
            edges: Vec::new(),
        }
    }

    #[test]
    #[cfg(feature = "diagram-tree-view")]
    fn render_model_routes_tree_view_to_hierarchy_renderer() {
        let model = RenderSemanticModel::TreeView(tree_view_model());

        let rendered = render_model(&model, &AsciiRenderOptions::ascii()).unwrap();

        assert!(rendered.contains("Root"));
        assert!(rendered.contains("Child1"));
        assert!(rendered.contains("Child2"));
    }

    #[test]
    #[cfg(feature = "diagram-mindmap")]
    fn render_model_routes_mindmap_to_hierarchy_renderer() {
        let model = RenderSemanticModel::Mindmap(mindmap_model());

        let rendered = render_model(&model, &AsciiRenderOptions::ascii()).unwrap();

        assert!(rendered.contains("Root"));
        assert!(rendered.contains("Child"));
    }

    #[test]
    #[cfg(feature = "diagram-flowchart")]
    fn render_flowchart_renders_basic_left_right_chain() {
        let mut model = empty_flowchart();
        model.direction = Some("LR".to_string());
        model.nodes = vec![node("A"), node("B")];
        model.edges = vec![edge("A", "B")];

        let rendered = render_flowchart(&model, &AsciiRenderOptions::ascii()).unwrap();

        assert_eq!(
            rendered,
            "+---+     +---+\n| A |---->| B |\n+---+     +---+\n"
        );
    }

    #[test]
    #[cfg(feature = "diagram-flowchart")]
    fn render_flowchart_respects_grid_cell_limit() {
        let mut model = empty_flowchart();
        model.nodes = vec![node("A"), node("B")];
        model.edges = vec![edge("A", "B")];
        let options = AsciiRenderOptions::ascii();
        let mut resources = AsciiResourcePolicy::default();
        resources
            .apply_limit(AsciiResourceLimitId::MaxGridCells, 1)
            .unwrap();

        let err = render_flowchart_with_resources(&model, &options, resources).unwrap_err();

        assert!(matches!(
            err,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxGridCells
                    && details.actual > details.max
                    && details.max == 1
        ));
    }

    #[test]
    #[cfg(feature = "diagram-flowchart")]
    fn render_flowchart_renders_model_edge_labels() {
        let mut model = empty_flowchart();
        model.nodes = vec![node("A"), node("B")];
        model.edges = vec![FlowEdge {
            label: Some("label".to_string()),
            ..edge("A", "B")
        }];

        let rendered = render_flowchart(&model, &AsciiRenderOptions::ascii()).unwrap();

        assert_eq!(
            rendered,
            "+---+          +---+\n| A |--label-->| B |\n+---+          +---+\n"
        );
    }

    #[test]
    #[cfg(feature = "diagram-flowchart")]
    fn render_flowchart_supports_invisible_constraints_and_cross_markers() {
        let mut invisible = empty_flowchart();
        invisible.nodes = vec![node("A"), node("B")];
        invisible.edges = vec![FlowEdge {
            stroke: Some("invisible".to_string()),
            visibility: FlowEdgeVisibility::Invisible,
            ..edge("A", "B")
        }];

        let invisible_rendered =
            render_flowchart(&invisible, &AsciiRenderOptions::ascii()).unwrap();
        assert!(
            invisible_rendered.contains("| A |") && invisible_rendered.contains("| B |"),
            "invisible constraints should retain both positioned nodes:\n{invisible_rendered}"
        );
        assert!(
            !invisible_rendered.contains("| A |-") && !invisible_rendered.contains(">| B |"),
            "invisible constraints must not paint a terminal edge:\n{invisible_rendered}"
        );

        let mut cross = empty_flowchart();
        cross.nodes = vec![node("A"), node("B")];
        cross.edges = vec![FlowEdge {
            edge_type: Some("arrow_cross".to_string()),
            end_marker: FlowEdgeMarker::Cross,
            ..edge("A", "B")
        }];

        let cross_rendered = render_flowchart(&cross, &AsciiRenderOptions::ascii()).unwrap();
        assert!(
            cross_rendered.contains('x'),
            "cross marker should remain visible:\n{cross_rendered}"
        );
    }

    #[test]
    #[cfg(feature = "diagram-flowchart")]
    fn render_flowchart_renders_model_subgraphs() {
        let mut model = empty_flowchart();
        model.nodes = vec![node("A")];
        model.subgraphs = vec![FlowSubgraph {
            metadata: None,
            id: "cluster".to_string(),
            title: "cluster".to_string(),
            dir: None,
            has_explicit_dir: false,
            label_type: None,
            classes: Vec::new(),
            styles: Vec::new(),
            nodes: vec!["A".to_string()],
        }];

        let rendered = render_flowchart(&model, &AsciiRenderOptions::ascii()).unwrap();

        assert_eq!(
            rendered,
            concat!(
                "+-------+\n",
                "|cluster|\n",
                "|       |\n",
                "|       |\n",
                "| +---+ |\n",
                "| | A | |\n",
                "| +---+ |\n",
                "|       |\n",
                "+-------+\n",
            )
        );
    }

    #[test]
    #[cfg(feature = "diagram-flowchart")]
    fn render_flowchart_renders_model_multiline_subgraph_titles() {
        let mut model = empty_flowchart();
        model.nodes = vec![node("A")];
        model.subgraphs = vec![FlowSubgraph {
            metadata: None,
            id: "cluster".to_string(),
            title: "Line\nTwo".to_string(),
            dir: None,
            has_explicit_dir: false,
            label_type: None,
            classes: Vec::new(),
            styles: Vec::new(),
            nodes: vec!["A".to_string()],
        }];

        let rendered = render_flowchart(&model, &AsciiRenderOptions::ascii()).unwrap();

        assert_eq!(
            rendered,
            concat!(
                "+-------+\n",
                "| Line  |\n",
                "|       |\n",
                "| Two   |\n",
                "|       |\n",
                "|       |\n",
                "| +---+ |\n",
                "| | A | |\n",
                "| +---+ |\n",
                "|       |\n",
                "+-------+\n",
            )
        );
    }

    #[test]
    #[cfg(feature = "diagram-flowchart")]
    fn render_flowchart_rejects_unsupported_directions() {
        let mut model = empty_flowchart();
        model.direction = Some("XX".to_string());
        model.nodes = vec![node("A")];

        let err = render_flowchart(&model, &AsciiRenderOptions::ascii()).unwrap_err();

        assert_eq!(
            err,
            AsciiError::UnsupportedFeature {
                diagram_type: "flowchart",
                feature: "unsupported graph directions",
            }
        );
    }

    #[test]
    #[cfg(feature = "diagram-flowchart")]
    fn render_flowchart_rejects_edges_with_missing_endpoint_nodes() {
        let mut model = empty_flowchart();
        model.nodes = vec![node("A")];
        model.edges = vec![edge("A", "B")];

        let err = render_flowchart(&model, &AsciiRenderOptions::ascii()).unwrap_err();

        assert_eq!(
            err,
            AsciiError::UnsupportedFeature {
                diagram_type: "flowchart",
                feature: "edges with missing endpoint nodes",
            }
        );
    }

    #[test]
    #[cfg(feature = "diagram-flowchart")]
    fn large_compound_chains_keep_the_existing_strict_benchmark_admission() {
        use std::fmt::Write as _;
        let mut source = String::from("flowchart LR\n");
        for segment in 0..10 {
            writeln!(source, "subgraph S{}[Segment {}]", segment + 1, segment + 1).unwrap();
            for offset in 1..=20 {
                let node = segment * 20 + offset;
                writeln!(source, "L{node}[Node {node}]").unwrap();
                if offset > 1 {
                    writeln!(source, "L{} --> L{node}", node - 1).unwrap();
                }
            }
            source.push_str("end\n");
        }
        for segment in 0..9 {
            writeln!(
                source,
                "L{} --> L{}",
                segment * 20 + 1,
                (segment + 1) * 20 + 1
            )
            .unwrap();
        }
        let parsed = merman_core::SemanticParser::new()
            .parse_diagram_sync(&source)
            .unwrap();
        let context = merman_model::runtime::RuntimePolicy::deterministic()
            .begin_operation()
            .unwrap();
        let output = crate::AsciiRenderer::new(AsciiRenderOptions::ascii())
            .unwrap()
            .render_parsed_report(
                &parsed,
                crate::AsciiViewportPolicy::unrestricted(),
                &merman_model::OperationControl::new(),
                &context,
                AsciiResourcePolicy::unbounded(),
            )
            .expect("finite search allowances must retain directly routable strict chains");
        assert_eq!(output.projection, crate::AsciiProjection::Diagrammatic);
        for node in 1..=200 {
            assert!(output.text.contains(&format!("Node {node}")));
        }
    }
}
