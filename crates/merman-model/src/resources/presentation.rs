//! Pure full-data and paired-context accounting.

use super::*;
#[cfg(feature = "diagram-railroad")]
use crate::families::railroad::{
    MAX_RAILROAD_EXPR_DEPTH, RailroadAstNode, RailroadDiagramModel, RailroadNestingDepthExceeded,
};
use crate::presentation::{PresentationContext, PresentationDiagram, RenderSemanticModel};

/// Applies absolute construction limits before family depth accounting builds graph indexes.
/// The preliminary check uses the same item/text totals; it does not charge an operation ledger.
#[allow(
    unused_variables,
    reason = "Construction checkpoints inside depth indexes depend on the selected families."
)]
pub(crate) fn check_presentation_construction(
    model: &RenderSemanticModel,
    context: &PresentationContext,
    policy: &InputResourcePolicy,
    control: &crate::OperationControl,
) -> crate::OperationControlResult<Result<(), InputResourceLimitExceeded>> {
    #[cfg(feature = "diagram-state")]
    if let RenderSemanticModel::State(state) = model {
        let mut complexity = state.frozen_counts();
        complexity.text_bytes = complexity
            .text_bytes
            .saturating_add(context.retained_text_bytes_for_model(model));
        if let Err(error) = policy.check_model_complexity(complexity) {
            return Ok(Err(error));
        }
        complexity.nesting_depth = state.nesting_depth(Some(control))?;
        return Ok(policy.check_model_complexity(complexity));
    }

    let mut complexity = match model {
        #[cfg(any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-agentflow"
        ))]
        RenderSemanticModel::Flowchart(model) => {
            FlowchartComplexity::without_depth(model).as_model_complexity()
        }
        #[cfg(feature = "diagram-class")]
        RenderSemanticModel::Class(model) => {
            let mut complexity = ClassComplexity::topology_without_depth(&model.topology_view())
                .as_model_complexity();
            complexity.text_bytes = ModelComplexity::from_serializable(model.model())
                .text_bytes
                .saturating_add(model.presentation().retained_bytes());
            complexity
        }
        #[cfg(feature = "diagram-railroad")]
        RenderSemanticModel::Railroad(model) => {
            let mut visited = 0usize;
            let result = railroad_complexity(model, MAX_RAILROAD_EXPR_DEPTH, || {
                if visited.is_multiple_of(COMPLEXITY_CHECKPOINT_STRIDE) {
                    control.checkpoint()?;
                }
                visited = visited.wrapping_add(1);
                Ok::<(), crate::OperationCancelled>(())
            })?;
            match result {
                Ok(complexity) => complexity,
                Err(error) => {
                    return Ok(Err(InputResourceLimitExceeded {
                        phase: InputResourceLimitPhase::Model,
                        limit: InputResourceLimitId::MaxModelNestingDepth.as_str(),
                        actual: error.depth,
                        max: error.max_depth,
                        profile: policy.profile(),
                        explicit_overrides: policy
                            .explicit_overrides()
                            .map(|(id, value)| InputResourceLimitOverride { id, value })
                            .collect(),
                    }));
                }
            }
        }
        _ => model_complexity_from_render_model(model),
    };
    complexity.text_bytes = complexity
        .text_bytes
        .saturating_add(context.retained_text_bytes_for_model(model));
    if let Err(error) = policy.check_model_complexity(complexity) {
        return Ok(Err(error));
    }
    let nesting_depth: Option<usize> = match model {
        #[cfg(any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-agentflow"
        ))]
        RenderSemanticModel::Flowchart(model) => Some(
            family::flowchart_subgraph_depth_with_control(model, Some(control))?,
        ),
        #[cfg(feature = "diagram-class")]
        RenderSemanticModel::Class(model) => Some(family::class_namespace_depth_with_control(
            model.topology_view().effective_namespaces(),
            Some(control),
        )?),
        _ => None,
    };
    if let Some(depth) = nesting_depth {
        complexity.nesting_depth = depth;
        Ok(policy.check_model_complexity(complexity))
    } else {
        Ok(Ok(()))
    }
}

pub fn model_complexity_from_render_model(model: &RenderSemanticModel) -> ModelComplexity {
    match model {
        RenderSemanticModel::Error(model) => ModelComplexity::from_serializable(model),
        RenderSemanticModel::CustomJson(model) => {
            let mut complexity = ModelComplexity::from_json(model.value());
            complexity.text_bytes = complexity
                .text_bytes
                .saturating_add(model.model_name().len());
            complexity
        }
        #[cfg(feature = "diagram-mindmap")]
        RenderSemanticModel::Mindmap(model) => {
            MindmapComplexity::from_model(model).as_model_complexity()
        }
        #[cfg(feature = "diagram-state")]
        RenderSemanticModel::State(model) => model.model_complexity(),
        #[cfg(feature = "diagram-sequence")]
        RenderSemanticModel::Sequence(model) => {
            SequenceComplexity::from_model(model).as_model_complexity()
        }
        #[cfg(feature = "diagram-zenuml")]
        RenderSemanticModel::Zenuml(model) => {
            ZenumlComplexity::from_model(model).as_model_complexity()
        }
        #[cfg(any(
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-agentflow"
        ))]
        RenderSemanticModel::Flowchart(model) => {
            FlowchartComplexity::from_model(model).as_model_complexity()
        }
        #[cfg(feature = "diagram-architecture")]
        RenderSemanticModel::Architecture(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-class")]
        RenderSemanticModel::Class(model) => {
            let mut complexity = ClassComplexity::topology_from_model(model).as_model_complexity();
            complexity.text_bytes = ModelComplexity::from_serializable(model.model())
                .text_bytes
                .saturating_add(model.presentation().retained_bytes());
            complexity
        }
        #[cfg(feature = "diagram-c4")]
        RenderSemanticModel::C4(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-cynefin")]
        RenderSemanticModel::Cynefin(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-railroad")]
        RenderSemanticModel::Railroad(model) => {
            match railroad_complexity(model, usize::MAX, || Ok::<_, std::convert::Infallible>(())) {
                Ok(result) => result.expect("expression depth fits usize"),
                Err(never) => match never {},
            }
        }
        #[cfg(feature = "diagram-kanban")]
        RenderSemanticModel::Kanban(model) => model_complexity_from_kanban(model),
        #[cfg(feature = "diagram-gantt")]
        RenderSemanticModel::Gantt(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-pie")]
        RenderSemanticModel::Pie(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-packet")]
        RenderSemanticModel::Packet(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-timeline")]
        RenderSemanticModel::Timeline(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-journey")]
        RenderSemanticModel::Journey(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-requirement")]
        RenderSemanticModel::Requirement(model) => ModelComplexity::from_requirement(model),
        #[cfg(feature = "diagram-sankey")]
        RenderSemanticModel::Sankey(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-radar")]
        RenderSemanticModel::Radar(model) => model_complexity_from_radar(model),
        #[cfg(feature = "diagram-info")]
        RenderSemanticModel::Info(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-treemap")]
        RenderSemanticModel::Treemap(model) => {
            TreemapComplexity::from_render_model(model).as_model_complexity()
        }
        #[cfg(feature = "diagram-block")]
        RenderSemanticModel::Block(model) => model.model_complexity(),
        #[cfg(feature = "diagram-er")]
        RenderSemanticModel::Er(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-quadrant-chart")]
        RenderSemanticModel::QuadrantChart(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-xychart")]
        RenderSemanticModel::XyChart(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-git-graph")]
        RenderSemanticModel::GitGraph(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-tree-view")]
        RenderSemanticModel::TreeView(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-json")]
        RenderSemanticModel::Json(model) => model.model_complexity(),
        #[cfg(feature = "diagram-ishikawa")]
        RenderSemanticModel::Ishikawa(model) => {
            IshikawaComplexity::from_model(model).as_model_complexity()
        }
        #[cfg(feature = "diagram-event-modeling")]
        RenderSemanticModel::EventModeling(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-venn")]
        RenderSemanticModel::Venn(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-wardley")]
        RenderSemanticModel::Wardley(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-usecase")]
        RenderSemanticModel::Usecase(model) => ModelComplexity::from_serializable(model),
        #[cfg(feature = "diagram-agentflow")]
        RenderSemanticModel::Agentflow(model) => ModelComplexity::from_serializable(model),
    }
}

#[cfg(feature = "diagram-railroad")]
fn railroad_complexity<E>(
    model: &RailroadDiagramModel,
    max_depth: usize,
    mut checkpoint: impl FnMut() -> Result<(), E>,
) -> Result<Result<ModelComplexity, RailroadNestingDepthExceeded>, E> {
    let mut counts = ModelComplexity::new(model.rules.len(), 0, 1);
    for text in [&model.acc_title, &model.acc_descr, &model.title]
        .into_iter()
        .flatten()
    {
        counts.text_bytes = counts.text_bytes.saturating_add(text.len());
    }
    for rule in &model.rules {
        checkpoint()?;
        counts.text_bytes = counts.text_bytes.saturating_add(rule.name.len());
    }
    let validation = model.try_visit_expressions(max_depth, |node, depth| {
        checkpoint()?;
        let (tag, text_len, list_len) = match node {
            RailroadAstNode::Terminal { value, .. } => ("terminal", value.len(), None),
            RailroadAstNode::NonTerminal { name, .. } => ("nonterminal", name.len(), None),
            RailroadAstNode::Special { text, .. } => ("special", text.len(), None),
            RailroadAstNode::Sequence { elements, .. } => ("sequence", 0, Some(elements.len())),
            RailroadAstNode::Choice { alternatives, .. } => ("choice", 0, Some(alternatives.len())),
            RailroadAstNode::Optional { .. } => ("optional", 0, None),
            RailroadAstNode::Repetition { .. } => ("repetition", 0, None),
        };
        counts.text_bytes = counts
            .text_bytes
            .saturating_add(tag.len())
            .saturating_add(text_len);
        counts.items = counts.items.saturating_add(list_len.unwrap_or_default());
        counts.nesting_depth = counts
            .nesting_depth
            .max(depth + usize::from(list_len.is_some()));
        Ok(())
    })?;
    counts.items = counts.items.max(1);
    Ok(validation.map(|()| counts))
}

#[cfg(all(test, feature = "diagram-railroad"))]
mod railroad_tests {
    use super::*;

    #[test]
    fn railroad_iterative_complexity_matches_serialized_shape() {
        for value in [
            serde_json::json!({}),
            serde_json::json!({"rules": [{"name": "empty", "definition": {
                "type": "sequence", "elements": []
            }}]}),
            serde_json::json!({"accTitle": "A", "accDescr": "description", "title": "Rules", "rules": [{
                "name": "first", "definition": {"type": "choice", "alternatives": [
                    {"type": "nonterminal", "name": "second"},
                    {"type": "optional", "element": {"type": "repetition", "min": 1, "max": null,
                        "element": {"type": "terminal", "value": "λ"},
                        "separator": {"type": "special", "text": "∎"}}}
                ]}
            }, {"name": "second", "definition": {"type": "terminal", "value": "item"}}]}),
        ] {
            let model: RailroadDiagramModel = serde_json::from_value(value).unwrap();
            let expected = ModelComplexity::from_serializable(&model);
            assert_eq!(
                model_complexity_from_render_model(&RenderSemanticModel::Railroad(model)),
                expected
            );
        }
    }
}

/// Counts full model data and its retained family context, without changing metadata accounting.
pub fn model_complexity_from_presentation(diagram: &PresentationDiagram) -> ModelComplexity {
    let mut complexity = model_complexity_from_render_model(diagram.model());
    complexity.text_bytes = complexity.text_bytes.saturating_add(
        diagram
            .render_context()
            .retained_text_bytes_for_model(diagram.model()),
    );
    complexity
}

#[cfg(all(test, feature = "diagram-state"))]
mod state_construction_tests {
    use super::*;
    use crate::{OperationControl, OperationPhase, families::state::StateDiagramRenderModel};
    use serde_json::json;

    #[test]
    fn frozen_state_admits_items_and_text_before_entering_controlled_parent_depth() {
        const DEPTH: usize = 32;
        let nodes = (0..=DEPTH)
            .rev()
            .map(|slot| {
                serde_json::from_value(json!({
                    "id": format!("S{slot}"),
                    "shape": "roundedWithTitle",
                    "isGroup": true,
                    "parentId": slot.checked_sub(1).map(|parent| format!("S{parent}")),
                }))
                .unwrap()
            })
            .collect();
        let state = StateDiagramRenderModel {
            nodes,
            ..Default::default()
        };
        let counts = state.frozen_counts();
        let model = RenderSemanticModel::State(state);
        let exact = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(InputResourceLimitId::MaxModelItems, counts.items)
            .unwrap()
            .with_limit(InputResourceLimitId::MaxModelTextBytes, counts.text_bytes)
            .unwrap()
            .with_limit(InputResourceLimitId::MaxModelNestingDepth, DEPTH)
            .unwrap();

        for (id, actual) in [
            (InputResourceLimitId::MaxModelItems, counts.items),
            (InputResourceLimitId::MaxModelTextBytes, counts.text_bytes),
        ] {
            let policy = exact
                .with_limit(id, actual - 1)
                .unwrap()
                .with_limit(InputResourceLimitId::MaxModelNestingDepth, 1)
                .unwrap();
            let control = OperationControl::new();
            control.cancel_after_checkpoints(0);
            let error = check_presentation_construction(
                &model,
                &PresentationContext::None,
                &policy,
                &control,
            )
            .unwrap()
            .unwrap_err();
            assert_eq!(error.limit, id.as_str());
            assert_eq!(error.actual, actual);
            assert!(!control.is_cancelled());
        }

        let control = OperationControl::new().for_phase(OperationPhase::Parse);
        control.cancel_after_checkpoints(12);
        let cancelled =
            check_presentation_construction(&model, &PresentationContext::None, &exact, &control)
                .unwrap_err();
        assert_eq!(cancelled.phase, OperationPhase::Parse);
        assert!(
            check_presentation_construction(
                &model,
                &PresentationContext::None,
                &exact,
                &OperationControl::new(),
            )
            .unwrap()
            .is_ok()
        );
        let below = exact
            .with_limit(InputResourceLimitId::MaxModelNestingDepth, DEPTH - 1)
            .unwrap();
        let error = check_presentation_construction(
            &model,
            &PresentationContext::None,
            &below,
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap_err();
        assert_eq!(error.limit, "max_model_nesting_depth");
        assert_eq!(error.actual, DEPTH);
    }
}

#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-class")))]
mod construction_tests {
    use super::*;
    use crate::OperationControl;
    use serde_json::json;

    fn indexed_models() -> Vec<RenderSemanticModel> {
        vec![
            #[cfg(feature = "diagram-flowchart")]
            RenderSemanticModel::Flowchart(
                serde_json::from_value(json!({
                    "nodes": [], "edges": [], "subgraphs": [
                        {"id": "Outer", "title": "Outer", "nodes": ["Inner", "Inner"]},
                        {"id": "Inner", "title": "Inner", "nodes": []}
                    ]
                }))
                .unwrap(),
            ),
            #[cfg(feature = "diagram-class")]
            RenderSemanticModel::Class(crate::families::class::ClassDiagram::new(
                serde_json::from_value(json!({
                    "type": "classDiagram", "direction": "TB", "classes": {},
                    "namespaces": {
                        "Outer": {"id": "Outer", "explicit": true},
                        "Outer.Inner": {"id": "Outer.Inner", "parent": "Outer", "explicit": true}
                    },
                    "constants": {
                        "lineType": {"line": 0, "dottedLine": 1},
                        "relationType": {"none": -1, "aggregation": 0, "extension": 1,
                            "composition": 2, "dependency": 3, "lollipop": 4}
                    }
                }))
                .unwrap(),
                &crate::MermaidConfig::from_value(
                    json!({"class": {"hierarchicalNamespaces": true}}),
                ),
            )),
        ]
    }

    #[test]
    fn construction_preflight_preserves_counts_limits_and_error_priority() {
        for model in indexed_models() {
            let expected = model_complexity_from_render_model(&model);
            assert!(expected.items >= 2);
            assert!(expected.text_bytes >= 2);
            assert_eq!(expected.nesting_depth, 2, "{}", model.kind());
            let exact = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
                .with_limit(InputResourceLimitId::MaxModelItems, expected.items)
                .unwrap()
                .with_limit(InputResourceLimitId::MaxModelTextBytes, expected.text_bytes)
                .unwrap()
                .with_limit(
                    InputResourceLimitId::MaxModelNestingDepth,
                    expected.nesting_depth,
                )
                .unwrap();
            assert!(
                check_presentation_construction(
                    &model,
                    &PresentationContext::None,
                    &exact,
                    &OperationControl::new(),
                )
                .unwrap()
                .is_ok()
            );
            for (id, actual) in [
                (InputResourceLimitId::MaxModelItems, expected.items),
                (InputResourceLimitId::MaxModelTextBytes, expected.text_bytes),
                (
                    InputResourceLimitId::MaxModelNestingDepth,
                    expected.nesting_depth,
                ),
            ] {
                let policy = exact.with_limit(id, actual - 1).unwrap();
                let control = OperationControl::new();
                if id != InputResourceLimitId::MaxModelNestingDepth {
                    // The next depth-index checkpoint must remain unreached on cheap rejection.
                    control.cancel_after_checkpoints(0);
                }
                let rejected = check_presentation_construction(
                    &model,
                    &PresentationContext::None,
                    &policy,
                    &control,
                )
                .unwrap()
                .unwrap_err();
                assert_eq!(
                    rejected,
                    policy.check_model_complexity(expected).unwrap_err()
                );
            }
            let policy = exact
                .with_limit(InputResourceLimitId::MaxModelItems, 1)
                .unwrap()
                .with_limit(InputResourceLimitId::MaxModelTextBytes, 1)
                .unwrap()
                .with_limit(InputResourceLimitId::MaxModelNestingDepth, 1)
                .unwrap();
            assert_eq!(
                check_presentation_construction(
                    &model,
                    &PresentationContext::None,
                    &policy,
                    &OperationControl::new(),
                )
                .unwrap()
                .unwrap_err()
                .limit,
                "max_model_items"
            );
        }
    }

    #[test]
    fn construction_depth_indexes_observe_cancellation() {
        for model in indexed_models() {
            let control = OperationControl::new();
            control.cancel_after_checkpoints(2);
            assert!(
                check_presentation_construction(
                    &model,
                    &PresentationContext::None,
                    &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
                    &control,
                )
                .is_err(),
                "{}",
                model.kind()
            );
        }
    }
}
