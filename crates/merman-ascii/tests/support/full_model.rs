use merman_ascii::{AsciiDiagram, AsciiSourceContext};
use merman_model::presentation::{PresentationMetadata, RenderSemanticModel};

pub(crate) fn view(model: &RenderSemanticModel) -> AsciiDiagram<'_> {
    match model {
        #[cfg(feature = "diagram-agentflow")]
        RenderSemanticModel::Agentflow(model) => AsciiDiagram::Agentflow(model),
        #[cfg(feature = "diagram-architecture")]
        RenderSemanticModel::Architecture(model) => AsciiDiagram::Architecture(model),
        #[cfg(feature = "diagram-block")]
        RenderSemanticModel::Block(model) => AsciiDiagram::Block(&model.semantic),
        #[cfg(feature = "diagram-c4")]
        RenderSemanticModel::C4(model) => AsciiDiagram::C4(model),
        #[cfg(feature = "diagram-class")]
        RenderSemanticModel::Class(model) => AsciiDiagram::Class(Box::new(model.topology_view())),
        #[cfg(feature = "diagram-cynefin")]
        RenderSemanticModel::Cynefin(model) => AsciiDiagram::Cynefin(model),
        #[cfg(feature = "diagram-er")]
        RenderSemanticModel::Er(model) => AsciiDiagram::Er(model),
        #[cfg(feature = "diagram-event-modeling")]
        RenderSemanticModel::EventModeling(model) => AsciiDiagram::EventModeling(model),
        #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
        RenderSemanticModel::Flowchart(model) => AsciiDiagram::Flowchart(model),
        #[cfg(feature = "diagram-gantt")]
        RenderSemanticModel::Gantt(model) => AsciiDiagram::Gantt(
            merman_model::families::gantt::GanttTerminalView::from_render(model),
        ),
        #[cfg(feature = "diagram-git-graph")]
        RenderSemanticModel::GitGraph(model) => AsciiDiagram::GitGraph(model),
        #[cfg(feature = "diagram-info")]
        RenderSemanticModel::Info(model) => AsciiDiagram::Info(model),
        #[cfg(feature = "diagram-ishikawa")]
        RenderSemanticModel::Ishikawa(model) => AsciiDiagram::Ishikawa(model),
        #[cfg(feature = "diagram-journey")]
        RenderSemanticModel::Journey(model) => AsciiDiagram::Journey(model),
        #[cfg(feature = "diagram-json")]
        RenderSemanticModel::Json(model) => AsciiDiagram::Json(model),
        #[cfg(feature = "diagram-kanban")]
        RenderSemanticModel::Kanban(model) => AsciiDiagram::Kanban(
            merman_model::families::kanban::KanbanTerminalView::from_render(model),
        ),
        #[cfg(feature = "diagram-mindmap")]
        RenderSemanticModel::Mindmap(model) => AsciiDiagram::Mindmap(
            merman_model::families::mindmap::MindmapTerminalView::from_render(model),
        ),
        #[cfg(feature = "diagram-packet")]
        RenderSemanticModel::Packet(model) => AsciiDiagram::Packet(model),
        #[cfg(feature = "diagram-pie")]
        RenderSemanticModel::Pie(model) => AsciiDiagram::Pie(model),
        #[cfg(feature = "diagram-quadrant-chart")]
        RenderSemanticModel::QuadrantChart(model) => AsciiDiagram::QuadrantChart(model),
        #[cfg(feature = "diagram-radar")]
        RenderSemanticModel::Radar(model) => AsciiDiagram::Radar(model),
        #[cfg(feature = "diagram-railroad")]
        RenderSemanticModel::Railroad(model) => AsciiDiagram::Railroad(model),
        #[cfg(feature = "diagram-requirement")]
        RenderSemanticModel::Requirement(model) => AsciiDiagram::Requirement(model),
        #[cfg(feature = "diagram-sankey")]
        RenderSemanticModel::Sankey(model) => AsciiDiagram::Sankey(model),
        #[cfg(feature = "diagram-sequence")]
        RenderSemanticModel::Sequence(model) => AsciiDiagram::Sequence(model),
        #[cfg(feature = "diagram-state")]
        RenderSemanticModel::State(model) => AsciiDiagram::State(
            merman_model::families::state::StateTerminalView::from_render(model),
        ),
        #[cfg(feature = "diagram-timeline")]
        RenderSemanticModel::Timeline(model) => AsciiDiagram::Timeline(model),
        #[cfg(feature = "diagram-tree-view")]
        RenderSemanticModel::TreeView(model) => AsciiDiagram::TreeView(model),
        #[cfg(feature = "diagram-treemap")]
        RenderSemanticModel::Treemap(model) => AsciiDiagram::Treemap(&model.semantic),
        #[cfg(feature = "diagram-usecase")]
        RenderSemanticModel::Usecase(model) => AsciiDiagram::Usecase(model),
        #[cfg(feature = "diagram-venn")]
        RenderSemanticModel::Venn(model) => AsciiDiagram::Venn(model),
        #[cfg(feature = "diagram-wardley")]
        RenderSemanticModel::Wardley(model) => AsciiDiagram::Wardley(model),
        #[cfg(feature = "diagram-xychart")]
        RenderSemanticModel::XyChart(model) => AsciiDiagram::XyChart {
            model: &model.semantic,
            display: model.display,
        },
        #[cfg(feature = "diagram-zenuml")]
        RenderSemanticModel::Zenuml(model) => AsciiDiagram::Zenuml(model),
        _ => AsciiDiagram::Unsupported(model.kind()),
    }
}

pub(crate) fn source(metadata: &PresentationMetadata) -> AsciiSourceContext<'_> {
    AsciiSourceContext {
        diagram_type: &metadata.diagram_type,
        config: &metadata.config,
        semantic_config: metadata.effective_config.as_config(),
        title: metadata.title.as_deref(),
    }
}
