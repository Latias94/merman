//! Internal operation ownership for the public rendering facade.

#[cfg(any(feature = "svg", feature = "compat-json"))]
use merman_model::presentation::PresentationDiagram;
#[cfg(feature = "lean-presentation")]
use merman_model::presentation::PresentationMetadata;

#[cfg(feature = "lean-presentation")]
use crate::render::prepared::{OperationPreparedSource, PreparedSource, PreparedSourceState};
use crate::render::{RenderError, ResourceLimitCause, ResourceLimitExceeded};
#[cfg(feature = "lean-presentation")]
use merman_core::MermaidEngine;
use merman_core::{ParseOptions, SemanticParser};
use merman_model::{
    OperationControl, OperationControlResult, OperationLedgerError, OperationPhase,
    OperationResourceLimitExceeded, ParsedSemanticDiagram, SemanticDiagramModel, SemanticMetadata,
    resources::{InputResourceLimitExceeded, InputResourcePolicy, ModelComplexity},
    runtime::{OperationContext, RuntimePolicy},
};
#[cfg(test)]
use merman_model::{
    OperationResourceDomain, OperationResourceOverride, OperationResourceProvenance,
};
#[derive(Debug)]
pub(crate) struct Operation {
    pub(crate) control: OperationControl,
    pub(crate) context: OperationContext,
    resources: InputResourcePolicy,
}

impl Operation {
    pub(crate) fn begin(
        runtime: &RuntimePolicy,
        source: &str,
        control: OperationControl,
        resources: InputResourcePolicy,
    ) -> Result<Self, RenderError> {
        Self::begin_source_bytes(runtime, source.len(), control, resources)
    }

    fn begin_source_bytes(
        runtime: &RuntimePolicy,
        source_bytes: usize,
        control: OperationControl,
        resources: InputResourcePolicy,
    ) -> Result<Self, RenderError> {
        checkpoint(&control, OperationPhase::Admission)?;
        if let Err(error) = resources.check_source_byte_count(source_bytes) {
            return Err(terminate_input_resource_error(
                &control,
                OperationPhase::Admission,
                error,
            ));
        }
        let context = runtime.begin_operation().map_err(RenderError::from)?;
        checkpoint(&control, OperationPhase::Admission)?;
        Ok(Self {
            control: control.with_input_resource_policy(resources),
            context,
            resources,
        })
    }

    pub(crate) fn parse_semantic(
        self,
        parser: &SemanticParser,
        source: &str,
        options: ParseOptions,
        allow_missing_diagram: bool,
    ) -> Result<Option<SemanticArtifact>, RenderError> {
        checkpoint(&self.control, OperationPhase::Parse)?;
        let parsed = if allow_missing_diagram {
            parser.parse_detected_semantic_model_in_context_sync(
                source,
                options,
                &self.control,
                &self.context,
            )
        } else {
            parser.parse_diagram_with_options_controlled_in_context_sync(
                source,
                options,
                &self.control,
                &self.context,
            )
        };
        let parsed = self.parse_result(parsed)?;
        let Some(parsed) = parsed else {
            return Ok(None);
        };
        self.admit_model(
            merman_model::resources::model_complexity_from_semantic_model(&parsed.model),
        )?;
        Ok(Some(SemanticArtifact {
            parsed: Box::new(parsed),
            operation: self.into_execution(),
        }))
    }

    #[cfg(feature = "lean-presentation")]
    pub(crate) fn resume_prepared(
        runtime: &RuntimePolicy,
        prepared: &PreparedSource,
        control: OperationControl,
        resources: InputResourcePolicy,
    ) -> Result<PresentationArtifact, RenderError> {
        let operation =
            Self::begin_source_bytes(runtime, prepared.source_bytes(), control, resources)?;
        operation.admit_model(prepared.model_complexity())?;
        Ok(PresentationArtifact {
            prepared: OperationPreparedSource::Retained(prepared.clone()),
            operation: operation.into_execution(),
        })
    }

    #[cfg(feature = "lean-presentation")]
    pub(crate) fn parse_presentation(
        self,
        engine: &MermaidEngine,
        source: &str,
        parse_options: ParseOptions,
        allow_missing_diagram: bool,
    ) -> Result<Option<PresentationArtifact>, RenderError> {
        checkpoint(&self.control, OperationPhase::Parse)?;
        let parsed = if allow_missing_diagram {
            engine.parse_detected_render_model_in_context_sync(
                source,
                parse_options,
                &self.control,
                &self.context,
            )
        } else {
            engine.parse_diagram_for_render_model_controlled_in_context_sync(
                source,
                parse_options,
                &self.control,
                &self.context,
            )
        };
        let parsed = self.parse_result(parsed)?;
        let Some(parsed) = parsed else {
            return Ok(None);
        };
        let complexity =
            merman_model::resources::model_complexity_from_presentation(parsed.presentation());
        self.admit_model(complexity)?;
        let prepared = PreparedSourceState::new(
            parsed,
            self.context.clone(),
            parse_options,
            source.len(),
            complexity,
        );
        Ok(Some(PresentationArtifact {
            prepared: OperationPreparedSource::Fresh(Box::new(prepared)),
            operation: self.into_execution(),
        }))
    }

    fn parse_result<T>(
        &self,
        parsed: OperationControlResult<merman_core::Result<T>>,
    ) -> Result<T, RenderError> {
        match parsed {
            Ok(Ok(parsed)) => Ok(parsed),
            failed => {
                checkpoint(&self.control, OperationPhase::Parse)?;
                failed
                    .map_err(RenderError::Cancelled)?
                    .map_err(RenderError::from)
            }
        }
    }

    fn admit_model(&self, complexity: ModelComplexity) -> Result<(), RenderError> {
        checkpoint(&self.control, OperationPhase::Semantic)?;
        if let Err(error) = self.resources.check_model_complexity(complexity) {
            checkpoint(&self.control, OperationPhase::Semantic)?;
            return Err(terminate_input_resource_error(
                &self.control,
                OperationPhase::Semantic,
                error,
            ));
        }
        checkpoint(&self.control, OperationPhase::Semantic)
    }

    fn into_execution(self) -> OperationExecution {
        OperationExecution {
            control: self.control,
            #[cfg(any(
                feature = "svg",
                feature = "ascii",
                feature = "lean-draw-list",
                feature = "lean-compact-svg"
            ))]
            context: self.context,
        }
    }
}

pub(crate) fn checkpoint(
    control: &OperationControl,
    phase: OperationPhase,
) -> Result<(), RenderError> {
    control
        .terminal_checkpoint_at(phase)
        .map_err(operation_terminal_error)
}

fn terminate_input_resource_error(
    control: &OperationControl,
    phase: OperationPhase,
    error: InputResourceLimitExceeded,
) -> RenderError {
    let projected = ResourceLimitExceeded::from_input(error.clone());
    let operation_error = OperationResourceLimitExceeded::from_input(phase, error.clone());
    let terminal = control.terminate_input_resource_limit(phase, error);
    if terminal == OperationLedgerError::ResourceLimitExceeded(operation_error) {
        return RenderError::ResourceLimitExceeded(projected);
    }
    operation_terminal_error(terminal)
}

pub(crate) fn operation_terminal_error(error: OperationLedgerError) -> RenderError {
    match error {
        OperationLedgerError::Cancelled(error) => RenderError::Cancelled(error),
        OperationLedgerError::ResourceLimitExceeded(error) => {
            RenderError::ResourceLimitExceeded(ResourceLimitExceeded {
                id: error.id,
                phase: error.resource_phase,
                actual: error.consumed.saturating_add(error.requested),
                maximum: error.limit,
                cause: ResourceLimitCause::Ceiling,
                provenance: Some(error.provenance),
                detail_resource: None,
            })
        }
        OperationLedgerError::ArithmeticOverflow {
            id,
            resource_phase,
            actual,
            maximum,
            provenance,
            ..
        } => RenderError::ResourceLimitExceeded(ResourceLimitExceeded {
            id,
            phase: resource_phase,
            actual,
            maximum,
            cause: ResourceLimitCause::ArithmeticOverflow,
            provenance: Some(provenance),
            detail_resource: None,
        }),
    }
}

/// Operation state that remains relevant after parsing has completed.
#[derive(Debug)]
pub(crate) struct OperationExecution {
    pub(crate) control: OperationControl,
    #[cfg(any(
        feature = "svg",
        feature = "ascii",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub(crate) context: OperationContext,
}

/// Canonical diagram meaning paired with the operation that admitted it.
///
/// This artifact has no presentation context, compatibility JSON, or graphical promotion API.
#[derive(Debug)]
pub struct SemanticArtifact {
    parsed: Box<ParsedSemanticDiagram>,
    operation: OperationExecution,
}

impl SemanticArtifact {
    pub fn metadata(&self) -> &SemanticMetadata {
        &self.parsed.metadata
    }

    pub fn model(&self) -> &SemanticDiagramModel {
        &self.parsed.model
    }

    pub fn diagram_type(&self) -> &str {
        &self.metadata().diagram_type
    }
    pub fn semantic_kind(&self) -> &'static str {
        merman_model::family::diagram_type_render_model_kind(self.diagram_type())
            .unwrap_or("unknown")
    }
    pub fn family_id(&self) -> Option<merman_model::family::DiagramFamilyId> {
        merman_model::family::diagram_type_family_id(self.diagram_type())
    }
    pub(crate) fn control(&self) -> &OperationControl {
        &self.operation.control
    }
    #[cfg(feature = "ascii")]
    pub(crate) fn into_parts(self) -> (ParsedSemanticDiagram, OperationExecution) {
        (*self.parsed, self.operation)
    }
}

/// A full Mermaid presentation artifact paired with its original operation.
///
/// This artifact retains the admitted configuration and can be handed off to a reusable
/// full source. It cannot be created by promoting an already parsed semantic artifact.
#[derive(Debug)]
#[cfg(feature = "lean-presentation")]
pub struct PresentationArtifact {
    prepared: OperationPreparedSource,
    operation: OperationExecution,
}

#[cfg(feature = "lean-presentation")]
impl PresentationArtifact {
    /// Returns metadata captured by the controlled parse operation.
    pub fn metadata(&self) -> &PresentationMetadata {
        self.prepared.metadata()
    }

    /// Returns the stable family/model kind selected by the semantic parser.
    pub fn semantic_kind(&self) -> &'static str {
        self.prepared.semantic_kind()
    }

    /// Returns the typed Mermaid diagram id selected during preprocessing.
    pub fn diagram_type(&self) -> &str {
        &self.metadata().diagram_type
    }

    /// Returns the catalog-owned family selected after detection defaults and configuration
    /// effects were applied for this canonical operation.
    pub fn family_id(&self) -> Option<merman_model::family::DiagramFamilyId> {
        self.prepared.family_id()
    }

    /// Returns the admitted semantic/presentation model complexity for this artifact.
    pub fn model_complexity(&self) -> ModelComplexity {
        self.prepared.model_complexity()
    }

    #[cfg(any(feature = "svg", feature = "compat-json"))]
    pub(crate) fn parsed(&self) -> &PresentationDiagram {
        self.prepared.parsed()
    }

    pub(crate) fn control(&self) -> &OperationControl {
        &self.operation.control
    }

    /// Retains this successful parse without retaining its control, ledger, or output state.
    pub fn into_prepared_source(self) -> PreparedSource {
        self.prepared.retain()
    }

    #[cfg(any(
        feature = "svg",
        feature = "ascii",
        feature = "lean-draw-list",
        feature = "lean-compact-svg"
    ))]
    pub(crate) fn into_parts(self) -> (OperationPreparedSource, OperationExecution) {
        (self.prepared, self.operation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::resources::{InputResourceLimitId, InputResourceLimitPhase, ResourceProfile};

    #[test]
    #[cfg(any(
        feature = "diagram-block",
        feature = "diagram-journey",
        feature = "diagram-timeline",
        feature = "diagram-radar",
        feature = "diagram-wardley"
    ))]
    fn structured_model_resource_limits_replay_at_both_parse_boundaries() {
        use InputResourceLimitId as Limit;

        let cases: &[(&str, InputResourceLimitId, Option<u64>)] = &[
            #[cfg(feature = "diagram-block")]
            (
                "block\nA B\nclass A,B warm\nclass A hot\n",
                Limit::MaxModelItems,
                Some(3),
            ),
            #[cfg(feature = "diagram-block")]
            (
                "block\nA B\nclass A,B warm\nclass A hot\n",
                Limit::MaxModelTextBytes,
                Some(11),
            ),
            #[cfg(feature = "diagram-block")]
            ("block\nspace:3", Limit::MaxModelItems, Some(3)),
            #[cfg(feature = "diagram-journey")]
            (
                "journey\nsection Plan\nPay: 4: Ana\nShip: 5: Bob\n",
                Limit::MaxModelTextBytes,
                None,
            ),
            #[cfg(feature = "diagram-timeline")]
            (
                "timeline\nsection Plan\nPay: Go\nShip: Done\n",
                Limit::MaxModelTextBytes,
                None,
            ),
            #[cfg(feature = "diagram-radar")]
            (
                "radar-beta\naxis a, a, a\ncurve small{1}, named{a:2}\n",
                Limit::MaxModelItems,
                Some(9),
            ),
            #[cfg(feature = "diagram-radar")]
            (
                "radar-beta\naxis a\ncurve n[\"北\"]{1}\n",
                Limit::MaxModelTextBytes,
                Some(6),
            ),
            #[cfg(feature = "diagram-wardley")]
            (
                "wardley-beta\ncomponent Service [0.5, 0.5]\npipeline Service {\ncomponent API [0.5]\n}\n",
                Limit::MaxModelTextBytes,
                Some(22),
            ),
            #[cfg(feature = "diagram-wardley")]
            (
                "wardley-beta\ncomponent Service [0.5, 0.5]\npipeline Service {\ncomponent API [0.5]\n}\nAPI --> API\n",
                Limit::MaxModelTextBytes,
                Some(44),
            ),
        ];
        for &(source, id, early_actual) in cases {
            let actual = early_actual.unwrap_or_else(|| {
                let reference = SemanticParser::new().parse_diagram_sync(source).unwrap();
                let full =
                    merman_model::resources::model_complexity_from_semantic_model(&reference.model);
                let later_text_bytes = match &reference.model {
                    #[cfg(feature = "diagram-journey")]
                    SemanticDiagramModel::Journey(model) => {
                        ModelComplexity::from_serializable(&model.actors).text_bytes
                    }
                    #[cfg(feature = "diagram-timeline")]
                    SemanticDiagramModel::Timeline(model) => {
                        ModelComplexity::from_serializable(&model.direction).text_bytes
                    }
                    _ => 0,
                };
                (full.text_bytes - later_text_bytes) as u64
            });
            let maximum = actual - 1;
            let resources = InputResourcePolicy::for_profile(ResourceProfile::Constrained)
                .with_limit(id, maximum as usize)
                .unwrap();
            let new_operation = || {
                Operation::begin(
                    &RuntimePolicy::default(),
                    source,
                    OperationControl::new(),
                    resources,
                )
                .unwrap()
            };
            let complexity = match id {
                Limit::MaxModelItems => ModelComplexity::new(actual as usize, 0, 0),
                Limit::MaxModelTextBytes => ModelComplexity::new(0, actual as usize, 0),
                _ => unreachable!("expected a model materialization dimension"),
            };
            let RenderError::ResourceLimitExceeded(expected) =
                new_operation().admit_model(complexity).unwrap_err()
            else {
                panic!("model admission should reject the same charge");
            };
            let verify = |error| {
                let RenderError::ResourceLimitExceeded(details) = error else {
                    panic!("expected materialization limit for {source:?}, got {error:?}");
                };
                assert_eq!(details, expected, "{source:?}");
                assert_eq!(details.provenance, expected.provenance);
                assert_eq!(details.detail_resource, expected.detail_resource);
            };
            for allow_missing in [false, true] {
                verify(
                    new_operation()
                        .parse_semantic(
                            &SemanticParser::new(),
                            source,
                            ParseOptions::default(),
                            allow_missing,
                        )
                        .unwrap_err(),
                );
                #[cfg(feature = "lean-presentation")]
                verify(
                    new_operation()
                        .parse_presentation(
                            &MermaidEngine::new(),
                            source,
                            ParseOptions::default(),
                            allow_missing,
                        )
                        .unwrap_err(),
                );
            }
        }
    }

    #[test]
    fn parser_resource_terminal_preserves_prior_cancellation_and_overflow() {
        use merman_model::operation::ModelMaterializationBudget;

        let resources = InputResourcePolicy::for_profile(ResourceProfile::Constrained);
        for cancel_first in [false, true] {
            let control = OperationControl::new();
            let operation =
                Operation::begin(&RuntimePolicy::default(), "", control.clone(), resources)
                    .unwrap();
            if cancel_first {
                control.cancel();
            }
            let terminal = ModelMaterializationBudget::new(&operation.control)
                .charge(&operation.control, Some(0), None)
                .unwrap_err();
            let parser_error = merman_core::Error::diagram_parse_fallback("test", "parser stopped");
            let error = operation
                .parse_result::<()>(Ok(Err(parser_error)))
                .unwrap_err();
            if cancel_first {
                assert!(matches!(terminal, OperationLedgerError::Cancelled(_)));
                assert!(matches!(error, RenderError::Cancelled(_)));
            } else {
                assert_resource_error(
                    error,
                    "max_model_text_bytes",
                    InputResourceLimitPhase::Model.as_str(),
                    u64::MAX,
                    resources
                        .value(InputResourceLimitId::MaxModelTextBytes)
                        .unwrap() as u64,
                    ResourceLimitCause::ArithmeticOverflow,
                );
            }
        }
    }

    fn test_provenance(domain: OperationResourceDomain) -> OperationResourceProvenance {
        OperationResourceProvenance::new(
            domain,
            Some(merman_model::resources::ResourceProfile::Interactive),
            [OperationResourceOverride {
                id: "max_svg_bytes",
                value: 17,
            }],
        )
    }

    #[test]
    fn gantt_date_adjustment_hint_survives_facade_conversion() {
        let error = OperationLedgerError::ResourceLimitExceeded(OperationResourceLimitExceeded {
            id: "max_gantt_date_adjustment_steps",
            phase: OperationPhase::Parse,
            resource_phase: "layout_model",
            limit: 1_000_000,
            consumed: 1_000_000,
            requested: 1,
            provenance: test_provenance(OperationResourceDomain::Input),
        });
        let hint = "Shorten task durations or split the schedule into smaller Gantt diagrams.";
        assert!(error.to_string().contains(hint));
        assert!(operation_terminal_error(error).to_string().contains(hint));
    }

    #[test]
    fn facade_terminal_mapper_replays_original_target_resource_metadata() {
        let ceiling_control = OperationControl::new();
        ceiling_control.terminate_resource_limit(OperationResourceLimitExceeded {
            id: "max_svg_bytes",
            phase: OperationPhase::Postprocess,
            resource_phase: "svg_postprocess",
            limit: 17,
            consumed: 10,
            requested: 8,
            provenance: test_provenance(OperationResourceDomain::Render),
        });
        assert_resource_error(
            checkpoint(&ceiling_control, OperationPhase::Postprocess)
                .expect_err("the SVG ceiling must replay"),
            "max_svg_bytes",
            "svg_postprocess",
            18,
            17,
            ResourceLimitCause::Ceiling,
        );
        ceiling_control.cancel();
        assert_resource_error(
            checkpoint(&ceiling_control, OperationPhase::Emit)
                .expect_err("later cancellation must not replace the SVG ceiling"),
            "max_svg_bytes",
            "svg_postprocess",
            18,
            17,
            ResourceLimitCause::Ceiling,
        );

        let overflow_control = OperationControl::new();
        overflow_control.terminate_resource_overflow(
            "max_ascii_output_bytes",
            OperationPhase::Emit,
            "ascii_output",
            u64::from(u32::MAX),
            123,
            test_provenance(OperationResourceDomain::Ascii),
        );
        assert_resource_error(
            checkpoint(&overflow_control, OperationPhase::Layout)
                .expect_err("the ASCII overflow must replay"),
            "max_ascii_output_bytes",
            "ascii_output",
            u64::from(u32::MAX),
            123,
            ResourceLimitCause::ArithmeticOverflow,
        );
    }

    fn assert_resource_error(
        error: RenderError,
        id: &'static str,
        phase: &'static str,
        actual: u64,
        maximum: u64,
        cause: ResourceLimitCause,
    ) {
        assert!(matches!(
            error,
            RenderError::ResourceLimitExceeded(details)
                if details.id == id
                    && details.phase == phase
                    && details.actual == actual
                    && details.maximum == maximum
                    && details.cause == cause
        ));
    }
}
