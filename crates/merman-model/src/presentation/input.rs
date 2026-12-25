//! Checked immutable presentation input, independent of source construction.

use crate::family::{DiagramFamilyId, diagram_type_presentation_family_id};
use crate::resources::{InputResourceLimitExceeded, InputResourcePolicy};
use crate::{MermaidConfig, OperationControl, OperationControlResult};

use super::{
    PresentationConfig, PresentationConfigError, PresentationContext, PresentationMetadata,
    RenderSemanticModel,
};

/// Caller-authored configuration and identity for a model-to-output operation.
#[derive(Debug, Clone)]
pub struct AuthoredPresentationMetadata {
    pub diagram_type: String,
    pub config: MermaidConfig,
    pub effective_config: MermaidConfig,
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PresentationDataError {
    #[error(transparent)]
    Config(#[from] PresentationConfigError),
    #[error(transparent)]
    ResourceLimit(#[from] InputResourceLimitExceeded),
    #[error("model `{model_kind}` does not represent diagram type `{diagram_type}`")]
    ModelKind {
        model_kind: &'static str,
        diagram_type: String,
    },
    #[error("{context_kind} output facts cannot be paired with a {model_kind} model")]
    ContextKind {
        context_kind: &'static str,
        model_kind: &'static str,
    },
    #[error("{family} presentation context is invalid: {message}")]
    FamilyContext {
        family: &'static str,
        message: &'static str,
    },
}

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
use crate::families::flowchart::render_graph::RenderGraph;

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
#[derive(Debug)]
struct PreparedFlowchart {
    // The constructor supplies one representation. Only explicit consumers of the
    // other representation pay for its conversion, once across all clones.
    graph: std::sync::OnceLock<RenderGraph>,
    complexity: crate::resources::ModelComplexity,
    context_bytes: usize,
    public: std::sync::OnceLock<RenderSemanticModel>,
}

#[derive(Debug, Clone)]
#[allow(
    clippy::large_enum_variant,
    reason = "Keep non-Flowchart presentations inline without another allocation."
)]
enum PresentationModel {
    Full(RenderSemanticModel),
    #[cfg(any(
        feature = "diagram-flowchart",
        feature = "diagram-swimlane",
        feature = "diagram-agentflow"
    ))]
    Flowchart(std::sync::Arc<PreparedFlowchart>),
}

/// Immutable full model, metadata, resolved output family, and paired context declarations.
///
/// This type validates data relationships. It does not authenticate its producer or certify that
/// source preprocessing, parsing, or configuration admission ran. Core's closed parsed-result
/// wrapper retains that distinct guarantee. Output owners still perform their actual admission.
#[derive(Debug, Clone)]
pub struct PresentationDiagram {
    metadata: PresentationMetadata,
    model: PresentationModel,
    context: PresentationContext,
    family_id: Option<DiagramFamilyId>,
}

impl PresentationDiagram {
    /// Constructs an ordinary caller-authored model with no inferred source ownership.
    pub fn try_new(
        metadata: AuthoredPresentationMetadata,
        model: RenderSemanticModel,
        context: PresentationContext,
        construction_policy: &InputResourcePolicy,
        control: &OperationControl,
    ) -> OperationControlResult<Result<Self, PresentationDataError>> {
        control.checkpoint()?;
        let effective_config = match PresentationConfig::from_config_controlled(
            metadata.effective_config,
            construction_policy,
            control,
        )? {
            Ok(config) => config,
            Err(error) => return Ok(Err(error.into())),
        };
        Self::try_from_frozen(
            PresentationMetadata {
                diagram_type: metadata.diagram_type,
                config: metadata.config,
                effective_config,
                title: metadata.title,
            },
            model,
            context,
            construction_policy,
            control,
        )
    }

    /// Checks explicitly declared frozen data without reconstructing a producer's history.
    ///
    /// Construction budgets bound validation scratch before family indexes are allocated. They
    /// are independent of later output admission. A source producer with already-admitted data
    /// may select an unbounded construction policy without granting any source authority here.
    pub fn try_from_frozen(
        metadata: PresentationMetadata,
        model: RenderSemanticModel,
        context: PresentationContext,
        construction_policy: &InputResourcePolicy,
        control: &OperationControl,
    ) -> OperationControlResult<Result<Self, PresentationDataError>> {
        control.checkpoint()?;
        let custom = matches!(model, RenderSemanticModel::CustomJson(_));
        if !custom && !model.matches_diagram_type(&metadata.diagram_type) {
            return Ok(Err(PresentationDataError::ModelKind {
                model_kind: model.kind(),
                diagram_type: metadata.diagram_type,
            }));
        }
        if let Some(context_kind) = context.model_kind()
            && context_kind != model.kind()
        {
            return Ok(Err(PresentationDataError::ContextKind {
                context_kind,
                model_kind: model.kind(),
            }));
        }
        if let Err(error) = crate::resources::check_presentation_construction(
            &model,
            &context,
            construction_policy,
            control,
        )? {
            return Ok(Err(error.into()));
        }
        control.checkpoint()?;
        if let Err(error) = validate_family_context(&model, &context, control)? {
            return Ok(Err(error));
        }
        let family_id = if custom {
            None
        } else {
            diagram_type_presentation_family_id(
                &metadata.diagram_type,
                metadata.effective_config.get_str("layout"),
            )
        };
        control.checkpoint()?;
        let model = match model {
            #[cfg(any(
                feature = "diagram-flowchart",
                feature = "diagram-swimlane",
                feature = "diagram-agentflow"
            ))]
            RenderSemanticModel::Flowchart(flow) => {
                let complexity =
                    crate::resources::FlowchartComplexity::from_model(&flow).as_model_complexity();
                let context_bytes = context
                    .flowchart_render_context()
                    .map_or(0, |ctx| ctx.retained_bytes_for_model(&flow));
                PresentationModel::Flowchart(std::sync::Arc::new(PreparedFlowchart {
                    graph: Default::default(),
                    complexity,
                    context_bytes,
                    public: RenderSemanticModel::Flowchart(flow).into(),
                }))
            }
            other => PresentationModel::Full(other),
        };
        Ok(Ok(Self {
            metadata,
            model,
            context,
            family_id,
        }))
    }

    pub fn metadata(&self) -> &PresentationMetadata {
        &self.metadata
    }

    /// Freezes the parser's indexed rows without first allocating a compatibility model.
    #[cfg(any(
        feature = "diagram-flowchart",
        feature = "diagram-swimlane",
        feature = "diagram-agentflow"
    ))]
    #[doc(hidden)]
    pub fn try_from_render_graph(
        metadata: PresentationMetadata,
        mut graph: RenderGraph,
        context: crate::families::flowchart::FlowchartRenderContext,
        policy: &InputResourcePolicy,
        control: &OperationControl,
    ) -> OperationControlResult<Result<Self, PresentationDataError>> {
        control.checkpoint()?;
        if !crate::family::render_model_kind_supports_diagram_type(
            "flowchart",
            &metadata.diagram_type,
        ) {
            return Ok(Err(PresentationDataError::ModelKind {
                model_kind: "flowchart",
                diagram_type: metadata.diagram_type,
            }));
        }
        let mut complexity =
            crate::resources::FlowchartComplexity::from_render_graph(&graph).as_model_complexity();
        let model_text_bytes = complexity.text_bytes;
        let context_bytes = context.retained_bytes_for_graph(&graph);
        complexity.text_bytes = model_text_bytes.saturating_add(context_bytes);
        if let Err(err) = policy.check_model_complexity(complexity) {
            return Ok(Err(err.into()));
        }
        complexity.nesting_depth =
            crate::resources::FlowchartComplexity::render_graph_depth(&graph, control)?;
        if let Err(err) = policy.check_model_complexity(complexity) {
            return Ok(Err(err.into()));
        }
        control.checkpoint()?;
        graph.validate_indices(control)?;
        complexity.text_bytes = model_text_bytes;
        if let Err(message) = context.validate_for_graph_controlled(&graph, control)? {
            return Ok(Err(PresentationDataError::FamilyContext {
                family: "flowchart",
                message,
            }));
        }
        let family_id = diagram_type_presentation_family_id(
            &metadata.diagram_type,
            metadata.effective_config.get_str("layout"),
        );
        control.checkpoint()?;
        Ok(Ok(Self {
            metadata,
            model: PresentationModel::Flowchart(std::sync::Arc::new(PreparedFlowchart {
                graph: graph.into(),
                complexity,
                context_bytes,
                public: Default::default(),
            })),
            context: PresentationContext::Flowchart(context),
            family_id,
        }))
    }
    #[cfg(all(
        feature = "compat-json",
        any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-agentflow"
        )
    ))]
    pub(super) fn indexed_render_graph(&self) -> Option<&RenderGraph> {
        match &self.model {
            PresentationModel::Flowchart(flow) if flow.public.get().is_none() => flow.graph.get(),
            _ => None,
        }
    }

    #[cfg(any(
        feature = "diagram-flowchart",
        feature = "diagram-swimlane",
        feature = "diagram-agentflow"
    ))]
    #[doc(hidden)]
    pub fn render_graph(&self) -> Option<&RenderGraph> {
        match &self.model {
            PresentationModel::Flowchart(flow) => Some(flow.graph.get_or_init(|| {
                let Some(RenderSemanticModel::Flowchart(model)) = flow.public.get() else {
                    unreachable!("authored presentations retain their original model")
                };
                model.clone().into()
            })),
            _ => None,
        }
    }
    #[doc(hidden)]
    pub fn model_kind(&self) -> &'static str {
        match &self.model {
            PresentationModel::Full(model) => model.kind(),
            #[cfg(any(
                feature = "diagram-flowchart",
                feature = "diagram-swimlane",
                feature = "diagram-agentflow"
            ))]
            PresentationModel::Flowchart(_) => "flowchart",
        }
    }
    #[doc(hidden)]
    pub fn with_effective_config(mut self, config: PresentationConfig) -> Self {
        self.metadata.effective_config = config;
        if self.family_id.is_some() {
            self.family_id = diagram_type_presentation_family_id(
                &self.metadata.diagram_type,
                self.metadata.effective_config.get_str("layout"),
            );
        }
        #[cfg(feature = "diagram-state")]
        if self.metadata.effective_config.get_str("layout") == Some("shoal")
            && let PresentationModel::Full(RenderSemanticModel::State(state)) = &mut self.model
        {
            state.apply_shoal_pseudostates();
        }
        self
    }
    /// Counts semantic model data only, excluding presentation-owned context.
    #[doc(hidden)]
    pub fn model_complexity(&self) -> crate::resources::ModelComplexity {
        match &self.model {
            PresentationModel::Full(model) => {
                crate::resources::model_complexity_from_render_model(model)
            }
            #[cfg(any(
                feature = "diagram-flowchart",
                feature = "diagram-swimlane",
                feature = "diagram-agentflow"
            ))]
            PresentationModel::Flowchart(flow) => flow.complexity,
        }
    }

    pub fn model(&self) -> &RenderSemanticModel {
        match &self.model {
            PresentationModel::Full(model) => model,
            #[cfg(any(
                feature = "diagram-flowchart",
                feature = "diagram-swimlane",
                feature = "diagram-agentflow"
            ))]
            PresentationModel::Flowchart(flow) => flow.public.get_or_init(|| {
                RenderSemanticModel::Flowchart(
                    flow.graph
                        .get()
                        .expect("indexed presentation")
                        .clone()
                        .into(),
                )
            }),
        }
    }

    pub fn render_context(&self) -> &PresentationContext {
        &self.context
    }

    pub const fn family_id(&self) -> Option<DiagramFamilyId> {
        self.family_id
    }

    pub fn retained_render_context_bytes(&self) -> usize {
        #[cfg(any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-agentflow"
        ))]
        if let PresentationModel::Flowchart(flow) = &self.model {
            return flow.context_bytes;
        }
        self.context.retained_text_bytes_for_model(self.model())
    }

    pub fn into_parts(
        self,
    ) -> (
        PresentationMetadata,
        RenderSemanticModel,
        PresentationContext,
    ) {
        let model = match self.model {
            PresentationModel::Full(model) => model,
            #[cfg(any(
                feature = "diagram-flowchart",
                feature = "diagram-swimlane",
                feature = "diagram-agentflow"
            ))]
            PresentationModel::Flowchart(flow) => match std::sync::Arc::try_unwrap(flow) {
                Ok(flow) => flow.public.into_inner().unwrap_or_else(|| {
                    RenderSemanticModel::Flowchart(
                        flow.graph
                            .into_inner()
                            .expect("indexed presentation")
                            .into(),
                    )
                }),
                Err(flow) => flow.public.get().cloned().unwrap_or_else(|| {
                    RenderSemanticModel::Flowchart(
                        flow.graph
                            .get()
                            .expect("indexed presentation")
                            .clone()
                            .into(),
                    )
                }),
            },
        };
        (self.metadata, model, self.context)
    }
}

fn validate_family_context(
    model: &RenderSemanticModel,
    context: &PresentationContext,
    control: &OperationControl,
) -> OperationControlResult<Result<(), PresentationDataError>> {
    control.checkpoint()?;
    match (model, context) {
        #[cfg(feature = "diagram-agentflow")]
        (RenderSemanticModel::Agentflow(model), _) => {
            if let Err(message) = model.validate_grid_placements_controlled(control)? {
                return Ok(Err(PresentationDataError::FamilyContext {
                    family: "agentflow",
                    message,
                }));
            }
        }
        #[cfg(any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-agentflow"
        ))]
        (RenderSemanticModel::Flowchart(model), context) => {
            let validation = match context.flowchart_render_context() {
                Some(context) => context.validate_for_model_controlled(model, control)?,
                None => match model
                    .label_sources
                    .validate_for_model_controlled(model, control)?
                {
                    Ok(()) => model
                        .subgraph_vertex_styles
                        .validate_for_model_controlled(model, control)?,
                    Err(message) => Err(message),
                },
            };
            if let Err(message) = validation {
                return Ok(Err(PresentationDataError::FamilyContext {
                    family: "flowchart",
                    message,
                }));
            }
        }
        #[cfg(feature = "diagram-class")]
        (RenderSemanticModel::Class(model), PresentationContext::Class(facts)) => {
            if let Err(message) = facts.validate_for_model_controlled(model, control)? {
                return Ok(Err(PresentationDataError::FamilyContext {
                    family: "class",
                    message,
                }));
            }
        }
        _ => {}
    }
    control.checkpoint()?;
    Ok(Ok(()))
}

#[cfg(all(test, feature = "diagram-railroad"))]
mod railroad_tests {
    use super::*;
    use crate::{
        SourceSpan,
        families::railroad::{
            MAX_RAILROAD_EXPR_DEPTH, RailroadAstNode, RailroadDiagramModel, RailroadRuleModel,
        },
        resources::{InputResourceLimitId, ResourceProfile},
    };

    #[test]
    fn railroad_frozen_construction_rejects_and_drops_overdeep_model() {
        let span = SourceSpan::new(0, 0);
        let terminal = RailroadAstNode::Terminal {
            value: "leaf".into(),
            span,
            selection: span,
        };
        let definition = (0..5_000).fold(terminal, |element, _| RailroadAstNode::Optional {
            element: Box::new(element),
            span,
        });
        let model = RenderSemanticModel::Railroad(RailroadDiagramModel {
            acc_title: None,
            acc_descr: None,
            title: None,
            rules: vec![RailroadRuleModel {
                name: "rule".into(),
                definition,
            }],
        });
        let result = PresentationDiagram::try_from_frozen(
            PresentationMetadata {
                diagram_type: "railroad".into(),
                config: MermaidConfig::empty_object(),
                effective_config: PresentationConfig::empty_object(),
                title: None,
            },
            model,
            PresentationContext::None,
            &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
            &OperationControl::new(),
        )
        .unwrap();
        assert!(
            matches!(result, Err(PresentationDataError::ResourceLimit(error))
            if error.limit == InputResourceLimitId::MaxModelNestingDepth.as_str()
                && error.max == MAX_RAILROAD_EXPR_DEPTH
                && error.actual == MAX_RAILROAD_EXPR_DEPTH + 1)
        );
    }
}

#[cfg(all(test, feature = "diagram-flowchart"))]
#[test]
fn indexed_input_only_materializes_the_public_model_on_explicit_access() {
    use crate::families::flowchart::{FlowchartRenderContext, IndexedFlowchart, TextArena};
    let mut text = TextArena::new("flowchart LR".into());
    let keyword = text.push("flowchart");
    let mut graph = IndexedFlowchart::new(text, keyword);
    graph.direction = Some(graph.text.push("LR"));
    let expected = graph.to_flowchart_model();
    let frozen = graph.into_render_graph(&OperationControl::new()).unwrap();
    let control = OperationControl::new();
    let context = FlowchartRenderContext::from_render_graph_controlled(&frozen, &control).unwrap();
    let diagram = PresentationDiagram::try_from_render_graph(
        PresentationMetadata {
            diagram_type: "flowchart-v2".into(),
            config: MermaidConfig::empty_object(),
            effective_config: PresentationConfig::empty_object(),
            title: None,
        },
        frozen,
        context,
        &InputResourcePolicy::default(),
        &control,
    )
    .unwrap()
    .unwrap();
    let PresentationModel::Flowchart(flow) = &diagram.model else {
        panic!("expected indexed input")
    };
    assert_eq!(diagram.model_kind(), "flowchart");
    assert_eq!(
        crate::resources::model_complexity_from_presentation(&diagram),
        crate::resources::FlowchartComplexity::from_model(&expected).as_model_complexity()
    );
    let pure = diagram.model_complexity();
    assert_eq!(
        pure,
        crate::resources::FlowchartComplexity::from_model(&expected).as_model_complexity()
    );
    let policy = InputResourcePolicy::default()
        .with_limit(
            crate::resources::InputResourceLimitId::MaxModelTextBytes,
            pure.text_bytes - 1,
        )
        .unwrap();
    assert!(
        policy
            .check_model_complexity(diagram.model_complexity())
            .is_err()
    );
    assert!(flow.public.get().is_none());
    #[cfg(feature = "compat-json")]
    diagram
        .compatibility_json_controlled(&control)
        .unwrap()
        .unwrap();
    assert!(flow.public.get().is_none());
    let clone = diagram
        .clone()
        .with_effective_config(PresentationConfig::empty_object());
    assert!(flow.public.get().is_none());
    assert!(std::ptr::eq(diagram.model(), clone.model()));
    let (_, RenderSemanticModel::Flowchart(actual), _) = clone.into_parts() else {
        panic!("expected Flowchart")
    };
    assert_eq!(
        serde_json::to_vec(&actual).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
}

#[cfg(all(test, feature = "diagram-flowchart"))]
#[test]
fn authored_flowchart_retains_the_original_model_across_render_access() {
    use crate::families::flowchart::{IndexedFlowchart, TextArena};
    let mut text = TextArena::new("flowchart".into());
    let keyword = text.push("flowchart");
    let model = IndexedFlowchart::new(text, keyword).to_flowchart_model();
    let original = model.keyword.as_ptr();
    let diagram = PresentationDiagram::try_from_frozen(
        PresentationMetadata {
            diagram_type: "flowchart-v2".into(),
            config: MermaidConfig::empty_object(),
            effective_config: PresentationConfig::empty_object(),
            title: None,
        },
        RenderSemanticModel::Flowchart(model),
        PresentationContext::Flowchart(Default::default()),
        &InputResourcePolicy::default(),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap();
    let PresentationModel::Flowchart(flow) = &diagram.model else {
        panic!("expected Flowchart")
    };
    assert!(flow.public.get().is_some());
    let check_original = || {
        let RenderSemanticModel::Flowchart(model) = diagram.model() else {
            panic!("expected Flowchart")
        };
        assert_eq!(model.keyword.as_ptr(), original);
    };
    check_original();
    assert!(flow.graph.get().is_none());
    assert!(diagram.render_graph().is_some());
    check_original();
}
