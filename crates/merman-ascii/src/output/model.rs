//! Canonical model preparation and complexity admission for terminal output.

use crate::operation::AsciiExecution;
#[cfg(any(
    feature = "diagram-git-graph",
    all(
        test,
        any(
            feature = "diagram-class",
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-sequence",
            feature = "diagram-architecture",
            feature = "diagram-gantt"
        )
    )
))]
use crate::resource::{AsciiResourceLimitId, ResourceContext};
use crate::{AsciiDiagram, AsciiSourceContext, Result};
use merman_model::SemanticDiagramModel;
#[cfg(any(
    feature = "diagram-class",
    feature = "diagram-git-graph",
    all(
        test,
        any(
            feature = "diagram-class",
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-sequence",
            feature = "diagram-architecture",
            feature = "diagram-gantt"
        )
    )
))]
use merman_model::resources::ModelComplexity;

pub(crate) fn prepare_model<'a>(
    model: &'a SemanticDiagramModel,
    source: AsciiSourceContext<'a>,
    execution: AsciiExecution<'_>,
) -> Result<AsciiDiagram<'a>> {
    execution.checkpoint(merman_model::OperationPhase::Semantic)?;
    Ok(match model {
        #[cfg(feature = "diagram-agentflow")]
        SemanticDiagramModel::Agentflow(model) => AsciiDiagram::Agentflow(model),
        #[cfg(feature = "diagram-architecture")]
        SemanticDiagramModel::Architecture(model) => AsciiDiagram::Architecture(model),
        #[cfg(feature = "diagram-block")]
        SemanticDiagramModel::Block(model) => AsciiDiagram::Block(model),
        #[cfg(feature = "diagram-c4")]
        SemanticDiagramModel::C4(model) => AsciiDiagram::C4(model),
        #[cfg(feature = "diagram-class")]
        SemanticDiagramModel::Class(model) => {
            super::dispatch::validate_model_identity("class", source.diagram_type)?;
            let resources = execution.new_resource_context(merman_model::OperationPhase::Semantic);
            // Admit the authored graph before deriving topology maps and copied ids. The
            // later full preflight also accounts for the derived view, but cannot protect
            // this allocation boundary retroactively.
            for node in model.classes.values() {
                resources.checkpoint()?;
                if let Some(callback) = &node.callback {
                    const CALLBACK_VALUE_DEPTH: usize = 4;
                    resources.check_nesting_depth(CALLBACK_VALUE_DEPTH - 1)?;
                    for value in callback.values() {
                        let complexity = merman_model::resources::try_json_value_complexity(
                            value,
                            CALLBACK_VALUE_DEPTH,
                            |progress| resources.check_nesting_depth(progress.container_depth),
                        )?;
                        resources.check_nesting_depth(complexity.container_depth)?;
                    }
                }
            }
            let authored =
                ModelComplexity::try_from_serializable_with_checkpoint(model, |progress| {
                    resources.check_nesting_depth(progress.nesting_depth)
                })?;
            resources.check_nesting_depth(authored.nesting_depth)?;
            resources.check(
                crate::resource::AsciiResourceLimitId::MaxOutputBytes,
                authored.text_bytes,
            )?;
            AsciiDiagram::Class(Box::new(model.topology_with_admission(
                source.semantic_config,
                &execution.cloned_control(),
                |units| resources.charge_layout_work(units),
            )?))
        }
        #[cfg(feature = "diagram-cynefin")]
        SemanticDiagramModel::Cynefin(model) => AsciiDiagram::Cynefin(model),
        #[cfg(feature = "diagram-er")]
        SemanticDiagramModel::Er(model) => AsciiDiagram::Er(model),
        #[cfg(feature = "diagram-event-modeling")]
        SemanticDiagramModel::EventModeling(model) => AsciiDiagram::EventModeling(model),
        #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
        SemanticDiagramModel::Flowchart(model) => AsciiDiagram::Flowchart(model),
        #[cfg(feature = "diagram-gantt")]
        SemanticDiagramModel::Gantt(model) => AsciiDiagram::Gantt(
            merman_model::families::gantt::GanttTerminalView::from_model(
                model,
                source.semantic_config,
            ),
        ),
        #[cfg(feature = "diagram-git-graph")]
        SemanticDiagramModel::GitGraph(model) => AsciiDiagram::GitGraph(model),
        #[cfg(feature = "diagram-info")]
        SemanticDiagramModel::Info(model) => AsciiDiagram::Info(model),
        #[cfg(feature = "diagram-ishikawa")]
        SemanticDiagramModel::Ishikawa(model) => AsciiDiagram::Ishikawa(model),
        #[cfg(feature = "diagram-journey")]
        SemanticDiagramModel::Journey(model) => AsciiDiagram::Journey(model),
        #[cfg(feature = "diagram-json")]
        SemanticDiagramModel::Json(model) => AsciiDiagram::Json(model),
        #[cfg(feature = "diagram-kanban")]
        SemanticDiagramModel::Kanban(model) => AsciiDiagram::Kanban(
            merman_model::families::kanban::KanbanTerminalView::from_model(model),
        ),
        #[cfg(feature = "diagram-mindmap")]
        SemanticDiagramModel::Mindmap(model) => AsciiDiagram::Mindmap(
            merman_model::families::mindmap::MindmapTerminalView::from_semantic(
                model,
                source.semantic_config,
            ),
        ),
        #[cfg(feature = "diagram-packet")]
        SemanticDiagramModel::Packet(model) => AsciiDiagram::Packet(model),
        #[cfg(feature = "diagram-pie")]
        SemanticDiagramModel::Pie(model) => AsciiDiagram::Pie(model),
        #[cfg(feature = "diagram-quadrant-chart")]
        SemanticDiagramModel::QuadrantChart(model) => AsciiDiagram::QuadrantChart(model),
        #[cfg(feature = "diagram-radar")]
        SemanticDiagramModel::Radar(model) => AsciiDiagram::Radar(model),
        #[cfg(feature = "diagram-railroad")]
        SemanticDiagramModel::Railroad(model) => AsciiDiagram::Railroad(model),
        #[cfg(feature = "diagram-requirement")]
        SemanticDiagramModel::Requirement(model) => AsciiDiagram::Requirement(model),
        #[cfg(feature = "diagram-sankey")]
        SemanticDiagramModel::Sankey(model) => AsciiDiagram::Sankey(model),
        #[cfg(feature = "diagram-sequence")]
        SemanticDiagramModel::Sequence(model) => AsciiDiagram::Sequence(model),
        #[cfg(feature = "diagram-state")]
        SemanticDiagramModel::State(model) => AsciiDiagram::State(
            merman_model::families::state::StateTerminalView::from_semantic(model),
        ),
        #[cfg(feature = "diagram-timeline")]
        SemanticDiagramModel::Timeline(model) => AsciiDiagram::Timeline(model),
        #[cfg(feature = "diagram-tree-view")]
        SemanticDiagramModel::TreeView(model) => AsciiDiagram::TreeView(model),
        #[cfg(feature = "diagram-treemap")]
        SemanticDiagramModel::Treemap(model) => AsciiDiagram::Treemap(model),
        #[cfg(feature = "diagram-usecase")]
        SemanticDiagramModel::Usecase(model) => AsciiDiagram::Usecase(model),
        #[cfg(feature = "diagram-venn")]
        SemanticDiagramModel::Venn(model) => AsciiDiagram::Venn(model),
        #[cfg(feature = "diagram-wardley")]
        SemanticDiagramModel::Wardley(model) => AsciiDiagram::Wardley(model),
        #[cfg(feature = "diagram-xychart")]
        SemanticDiagramModel::XyChart(model) => AsciiDiagram::XyChart {
            model,
            display: merman_model::families::xy_chart::XyChartDisplayPolicy::from_config(
                source.semantic_config,
            ),
        },
        #[cfg(feature = "diagram-zenuml")]
        SemanticDiagramModel::Zenuml(model) => AsciiDiagram::Zenuml(model),
        _ => AsciiDiagram::Unsupported(source.diagram_type),
    })
}

#[cfg(any(
    feature = "diagram-git-graph",
    all(
        test,
        any(
            feature = "diagram-class",
            feature = "diagram-flowchart",
            feature = "diagram-swimlane",
            feature = "diagram-sequence",
            feature = "diagram-architecture",
            feature = "diagram-gantt"
        )
    )
))]
pub(super) fn complexity(
    model: &AsciiDiagram<'_>,
    resources: &ResourceContext,
) -> Result<ModelComplexity> {
    #[allow(unused_variables)]
    let check_progress = |progress: ModelComplexity| -> Result<()> {
        resources.checkpoint()?;
        resources.check(AsciiResourceLimitId::MaxOutputBytes, progress.text_bytes)?;
        resources.check_usage(progress.items, 0)
    };
    resources.checkpoint()?;
    Ok(match model {
        #[cfg(feature = "diagram-agentflow")]
        AsciiDiagram::Agentflow(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-architecture")]
        AsciiDiagram::Architecture(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-block")]
        AsciiDiagram::Block(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-c4")]
        AsciiDiagram::C4(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-class")]
        AsciiDiagram::Class(model) => {
            merman_model::families::class::class_topology_complexity(model)
        }
        #[cfg(feature = "diagram-cynefin")]
        AsciiDiagram::Cynefin(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-er")]
        AsciiDiagram::Er(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-event-modeling")]
        AsciiDiagram::EventModeling(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
        AsciiDiagram::Flowchart(model) => {
            let mut complexity = merman_model::resources::FlowchartComplexity::from_model(model)
                .as_model_complexity();
            check_progress(complexity)?;
            // Subgraph metadata is opaque authored JSON and is omitted from the legacy
            // flowchart counters. The ASCII fallback still serializes it, so admit its
            // exact borrowed shape before invoking generic serde.
            for metadata in model
                .subgraphs
                .iter()
                .filter_map(|subgraph| subgraph.metadata.as_ref())
            {
                let base = complexity;
                let metadata =
                    ModelComplexity::try_from_json_with_checkpoint(metadata, |progress| {
                        check_progress(ModelComplexity::new(
                            base.items.saturating_add(progress.items),
                            base.text_bytes.saturating_add(progress.text_bytes),
                            base.nesting_depth.max(progress.nesting_depth),
                        ))
                    })?;
                complexity.items = complexity.items.saturating_add(metadata.items);
                complexity.text_bytes = complexity.text_bytes.saturating_add(metadata.text_bytes);
                complexity.nesting_depth = complexity.nesting_depth.max(metadata.nesting_depth);
            }
            let base = complexity;
            let vertex_styles = ModelComplexity::try_from_serializable_with_checkpoint(
                &model.subgraph_vertex_styles,
                |progress| {
                    check_progress(ModelComplexity::new(
                        base.items.saturating_add(progress.items),
                        base.text_bytes.saturating_add(progress.text_bytes),
                        base.nesting_depth.max(progress.nesting_depth),
                    ))
                },
            )?;
            complexity.items = complexity.items.saturating_add(vertex_styles.items);
            complexity.text_bytes = complexity
                .text_bytes
                .saturating_add(vertex_styles.text_bytes);
            complexity.nesting_depth = complexity.nesting_depth.max(vertex_styles.nesting_depth);
            complexity
        }
        #[cfg(feature = "diagram-gantt")]
        AsciiDiagram::Gantt(model) => model.complexity(),
        #[cfg(feature = "diagram-git-graph")]
        AsciiDiagram::GitGraph(model) => {
            return merman_ascii_structured::git_graph_complexity(model, resources);
        }
        #[cfg(feature = "diagram-info")]
        AsciiDiagram::Info(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-ishikawa")]
        AsciiDiagram::Ishikawa(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-journey")]
        AsciiDiagram::Journey(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-json")]
        AsciiDiagram::Json(model) => {
            return merman_ascii_structured::json_complexity(model, resources);
        }
        #[cfg(feature = "diagram-kanban")]
        AsciiDiagram::Kanban(model) => model.complexity(),
        #[cfg(feature = "diagram-mindmap")]
        AsciiDiagram::Mindmap(model) => model.complexity(),
        #[cfg(feature = "diagram-packet")]
        AsciiDiagram::Packet(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-pie")]
        AsciiDiagram::Pie(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-quadrant-chart")]
        AsciiDiagram::QuadrantChart(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-radar")]
        AsciiDiagram::Radar(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-railroad")]
        AsciiDiagram::Railroad(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-requirement")]
        AsciiDiagram::Requirement(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-sankey")]
        AsciiDiagram::Sankey(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-sequence")]
        AsciiDiagram::Sequence(model) => {
            merman_model::resources::SequenceComplexity::from_model(model).as_model_complexity()
        }
        #[cfg(feature = "diagram-state")]
        AsciiDiagram::State(model) => model.complexity(),
        #[cfg(feature = "diagram-timeline")]
        AsciiDiagram::Timeline(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-tree-view")]
        AsciiDiagram::TreeView(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-treemap")]
        AsciiDiagram::Treemap(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-usecase")]
        AsciiDiagram::Usecase(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-venn")]
        AsciiDiagram::Venn(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-wardley")]
        AsciiDiagram::Wardley(model) => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-xychart")]
        AsciiDiagram::XyChart { model, .. } => {
            ModelComplexity::try_from_serializable_with_checkpoint(model, check_progress)?
        }
        #[cfg(feature = "diagram-zenuml")]
        AsciiDiagram::Zenuml(model) => return super::zenuml::complexity(model, resources),
        _ => ModelComplexity::default(),
    })
}

#[cfg(all(test, feature = "diagram-class"))]
mod tests {
    use super::*;
    use crate::{AsciiError, AsciiResourcePolicy};
    use merman_model::{CancelReason, OperationControl, OperationPhase};
    use std::fmt::Write as _;

    #[test]
    fn class_complexity_scan_checkpoints_before_the_authored_byte_check() {
        let mut source = String::from("classDiagram\n");
        for index in 0..128 {
            writeln!(source, "class Node{index}").unwrap();
        }
        let parsed = merman_core::SemanticParser::new()
            .parse_diagram_sync(&source)
            .unwrap();
        let config = AsciiSourceContext::from(&parsed.metadata);
        let policy = AsciiResourcePolicy::default()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, 1)
            .unwrap();
        let control = OperationControl::new();
        let execution = AsciiExecution::new(&control, &policy);
        assert!(matches!(prepare_model(&parsed.model, config, execution),
            Err(AsciiError::ResourceLimitExceeded(details)) if details.limit == AsciiResourceLimitId::MaxOutputBytes));

        let control = OperationControl::new();
        control.cancel_after_checkpoints(128 + 3);
        let execution = AsciiExecution::new(&control, &policy);
        assert!(matches!(prepare_model(&parsed.model, config, execution),
            Err(AsciiError::Cancelled(cancelled))
            if cancelled.phase == OperationPhase::Semantic && cancelled.reason == CancelReason::Requested));
    }

    #[test]
    fn class_callback_depth_is_checked_before_the_full_tree_is_traversed() {
        use serde_json::{Map, Value};

        let mut parsed = merman_core::SemanticParser::new()
            .parse_diagram_sync("classDiagram\nclass Node\n")
            .unwrap();
        let SemanticDiagramModel::Class(model) = &mut parsed.model else {
            unreachable!();
        };
        let mut nested = Value::Null;
        for _ in 0..512 {
            nested = Value::Array(vec![nested]);
        }
        let mut callback = Map::new();
        callback.insert("nested".into(), nested);
        model.classes.get_mut("Node").unwrap().callback = Some(callback);

        let policy = AsciiResourcePolicy::default()
            .with_limit(AsciiResourceLimitId::MaxNestingDepth, 8)
            .unwrap();
        let control = OperationControl::new();
        let error = prepare_model(
            &parsed.model,
            AsciiSourceContext::from(&parsed.metadata),
            AsciiExecution::new(&control, &policy),
        )
        .unwrap_err();
        assert!(matches!(error, AsciiError::ResourceLimitExceeded(details)
            if details.limit == AsciiResourceLimitId::MaxNestingDepth
                && details.max == 8 && (9..72).contains(&details.actual)));
    }
}
