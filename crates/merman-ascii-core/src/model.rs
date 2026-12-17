//! Borrowed inputs for the terminal backend, independent of graphical preparation.

use merman_model::{MermaidConfig, SemanticMetadata};
use serde::{Serialize, Serializer};

/// Declared identity and configuration used by terminal interpretation and fallback.
///
/// Independent model consumers own these values. Source workflows pass their admitted metadata;
/// constructing this view does not certify that source parsing or configuration admission ran.
#[derive(Debug, Clone, Copy)]
pub struct AsciiSourceContext<'a> {
    pub diagram_type: &'a str,
    /// Caller-declared authored configuration retained by complete fallback.
    pub config: &'a MermaidConfig,
    /// Caller-declared effective semantic policy, before graphical theme materialization.
    pub semantic_config: &'a MermaidConfig,
    pub title: Option<&'a str>,
}

impl<'a> From<&'a SemanticMetadata> for AsciiSourceContext<'a> {
    fn from(metadata: &'a SemanticMetadata) -> Self {
        Self {
            diagram_type: &metadata.diagram_type,
            config: &metadata.config,
            semantic_config: &metadata.semantic_config,
            title: metadata.title.as_deref(),
        }
    }
}

/// Borrows one family's canonical or explicit full data for terminal output.
///
/// Canonical parsing and explicit full hosts feed the same family adapters. The
/// Class variant owns only its derived topology when constructed from canonical
/// data; its authored model remains borrowed. Other variants never own a model.
#[derive(Debug)]
#[non_exhaustive]
pub enum AsciiDiagram<'a> {
    #[cfg(feature = "diagram-agentflow")]
    Agentflow(&'a merman_model::families::agentflow::AgentflowDiagramModel),
    #[cfg(feature = "diagram-architecture")]
    Architecture(&'a merman_model::families::architecture::ArchitectureDiagramModel),
    #[cfg(feature = "diagram-block")]
    Block(&'a merman_model::families::block::BlockDiagramModel),
    #[cfg(feature = "diagram-c4")]
    C4(&'a merman_model::families::c4::C4DiagramModel),
    #[cfg(feature = "diagram-class")]
    Class(Box<merman_model::families::class::ClassTopologyView<'a>>),
    #[cfg(feature = "diagram-cynefin")]
    Cynefin(&'a merman_model::families::cynefin::CynefinDiagramModel),
    #[cfg(feature = "diagram-er")]
    Er(&'a merman_model::families::er::ErDiagramModel),
    #[cfg(feature = "diagram-event-modeling")]
    EventModeling(&'a merman_model::families::event_modeling::EventModelingDiagramModel),
    #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
    Flowchart(&'a merman_model::families::flowchart::FlowchartModel),
    #[cfg(feature = "diagram-gantt")]
    Gantt(merman_model::families::gantt::GanttTerminalView<'a>),
    #[cfg(feature = "diagram-git-graph")]
    GitGraph(&'a merman_model::families::git_graph::GitGraphDiagramModel),
    #[cfg(feature = "diagram-info")]
    Info(&'a merman_model::families::info::InfoDiagramModel),
    #[cfg(feature = "diagram-ishikawa")]
    Ishikawa(&'a merman_model::families::ishikawa::IshikawaDiagramModel),
    #[cfg(feature = "diagram-journey")]
    Journey(&'a merman_model::families::journey::JourneyDiagramModel),
    #[cfg(feature = "diagram-json")]
    Json(&'a merman_model::families::json::JsonDiagramModel),
    #[cfg(feature = "diagram-kanban")]
    Kanban(merman_model::families::kanban::KanbanTerminalView<'a>),
    #[cfg(feature = "diagram-mindmap")]
    Mindmap(merman_model::families::mindmap::MindmapTerminalView<'a>),
    #[cfg(feature = "diagram-packet")]
    Packet(&'a merman_model::families::packet::PacketDiagramModel),
    #[cfg(feature = "diagram-pie")]
    Pie(&'a merman_model::families::pie::PieDiagramModel),
    #[cfg(feature = "diagram-quadrant-chart")]
    QuadrantChart(&'a merman_model::families::quadrant_chart::QuadrantChartDiagramModel),
    #[cfg(feature = "diagram-radar")]
    Radar(&'a merman_model::families::radar::RadarDiagramModel),
    #[cfg(feature = "diagram-railroad")]
    Railroad(&'a merman_model::families::railroad::RailroadDiagramModel),
    #[cfg(feature = "diagram-requirement")]
    Requirement(&'a merman_model::families::requirement::RequirementDiagramModel),
    #[cfg(feature = "diagram-sankey")]
    Sankey(&'a merman_model::families::sankey::SankeyDiagramModel),
    #[cfg(feature = "diagram-sequence")]
    Sequence(&'a merman_model::families::sequence::SequenceDiagramModel),
    #[cfg(feature = "diagram-state")]
    State(merman_model::families::state::StateTerminalView<'a>),
    #[cfg(feature = "diagram-timeline")]
    Timeline(&'a merman_model::families::timeline::TimelineDiagramModel),
    #[cfg(feature = "diagram-tree-view")]
    TreeView(&'a merman_model::families::tree_view::TreeViewDiagramModel),
    #[cfg(feature = "diagram-treemap")]
    Treemap(&'a merman_model::families::treemap::TreemapDiagramModel),
    #[cfg(feature = "diagram-usecase")]
    Usecase(&'a merman_model::families::usecase::UsecaseDiagramModel),
    #[cfg(feature = "diagram-venn")]
    Venn(&'a merman_model::families::venn::VennDiagramModel),
    #[cfg(feature = "diagram-wardley")]
    Wardley(&'a merman_model::families::wardley::WardleyDiagramModel),
    #[cfg(feature = "diagram-xychart")]
    XyChart {
        model: &'a merman_model::families::xy_chart::XyChartDiagramModel,
        display: merman_model::families::xy_chart::XyChartDisplayPolicy,
    },
    #[cfg(feature = "diagram-zenuml")]
    Zenuml(&'a merman_model::families::zenuml::ZenumlDiagramModel),
    /// Retains an unsupported host family's identity for normal capability admission.
    Unsupported(&'a str),
}

impl<'a> AsciiDiagram<'a> {
    pub fn kind(&self) -> &str {
        match self {
            #[cfg(feature = "diagram-agentflow")]
            Self::Agentflow(_) => "agentflow",
            #[cfg(feature = "diagram-architecture")]
            Self::Architecture(_) => "architecture",
            #[cfg(feature = "diagram-block")]
            Self::Block(_) => "block",
            #[cfg(feature = "diagram-c4")]
            Self::C4(_) => "c4",
            #[cfg(feature = "diagram-class")]
            Self::Class(_) => "class",
            #[cfg(feature = "diagram-cynefin")]
            Self::Cynefin(_) => "cynefin",
            #[cfg(feature = "diagram-er")]
            Self::Er(_) => "er",
            #[cfg(feature = "diagram-event-modeling")]
            Self::EventModeling(_) => "eventmodeling",
            #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
            Self::Flowchart(_) => "flowchart",
            #[cfg(feature = "diagram-gantt")]
            Self::Gantt(_) => "gantt",
            #[cfg(feature = "diagram-git-graph")]
            Self::GitGraph(_) => "gitGraph",
            #[cfg(feature = "diagram-info")]
            Self::Info(_) => "info",
            #[cfg(feature = "diagram-ishikawa")]
            Self::Ishikawa(_) => "ishikawa",
            #[cfg(feature = "diagram-journey")]
            Self::Journey(_) => "journey",
            #[cfg(feature = "diagram-json")]
            Self::Json(_) => "json",
            #[cfg(feature = "diagram-kanban")]
            Self::Kanban(_) => "kanban",
            #[cfg(feature = "diagram-mindmap")]
            Self::Mindmap(_) => "mindmap",
            #[cfg(feature = "diagram-packet")]
            Self::Packet(_) => "packet",
            #[cfg(feature = "diagram-pie")]
            Self::Pie(_) => "pie",
            #[cfg(feature = "diagram-quadrant-chart")]
            Self::QuadrantChart(_) => "quadrantChart",
            #[cfg(feature = "diagram-radar")]
            Self::Radar(_) => "radar",
            #[cfg(feature = "diagram-railroad")]
            Self::Railroad(_) => "railroad",
            #[cfg(feature = "diagram-requirement")]
            Self::Requirement(_) => "requirement",
            #[cfg(feature = "diagram-sankey")]
            Self::Sankey(_) => "sankey",
            #[cfg(feature = "diagram-sequence")]
            Self::Sequence(_) => "sequence",
            #[cfg(feature = "diagram-state")]
            Self::State(_) => "state",
            #[cfg(feature = "diagram-timeline")]
            Self::Timeline(_) => "timeline",
            #[cfg(feature = "diagram-tree-view")]
            Self::TreeView(_) => "treeView",
            #[cfg(feature = "diagram-treemap")]
            Self::Treemap(_) => "treemap",
            #[cfg(feature = "diagram-usecase")]
            Self::Usecase(_) => "usecase",
            #[cfg(feature = "diagram-venn")]
            Self::Venn(_) => "venn",
            #[cfg(feature = "diagram-wardley")]
            Self::Wardley(_) => "wardley",
            #[cfg(feature = "diagram-xychart")]
            Self::XyChart { .. } => "xychart",
            #[cfg(feature = "diagram-zenuml")]
            Self::Zenuml(_) => "zenuml",
            Self::Unsupported(kind) => kind,
        }
    }
}

impl Serialize for AsciiDiagram<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            #[cfg(feature = "diagram-agentflow")]
            Self::Agentflow(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-architecture")]
            Self::Architecture(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-block")]
            Self::Block(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-c4")]
            Self::C4(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-class")]
            Self::Class(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-cynefin")]
            Self::Cynefin(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-er")]
            Self::Er(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-event-modeling")]
            Self::EventModeling(model) => model.serialize(serializer),
            #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
            Self::Flowchart(model) => {
                #[derive(Serialize)]
                struct Projection<'a> {
                    #[serde(flatten)]
                    model: &'a merman_model::families::flowchart::FlowchartModel,
                    #[serde(rename = "subgraphVertexStyles")]
                    subgraph_vertex_styles:
                        &'a merman_model::families::flowchart::FlowchartSubgraphStyles,
                    #[serde(rename = "subgraphExplicitDirections")]
                    subgraph_explicit_directions: SubgraphExplicitDirections<'a>,
                    #[serde(
                        rename = "labelSources",
                        skip_serializing_if = "merman_model::families::flowchart::FlowchartRenderLabelSources::is_empty"
                    )]
                    label_sources:
                        &'a merman_model::families::flowchart::FlowchartRenderLabelSources,
                }
                Projection {
                    model,
                    subgraph_vertex_styles: &model.subgraph_vertex_styles,
                    subgraph_explicit_directions: SubgraphExplicitDirections(&model.subgraphs),
                    label_sources: &model.label_sources,
                }
                .serialize(serializer)
            }
            #[cfg(feature = "diagram-gantt")]
            Self::Gantt(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-git-graph")]
            Self::GitGraph(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-info")]
            Self::Info(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-ishikawa")]
            Self::Ishikawa(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-journey")]
            Self::Journey(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-json")]
            Self::Json(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-kanban")]
            Self::Kanban(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-mindmap")]
            Self::Mindmap(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-packet")]
            Self::Packet(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-pie")]
            Self::Pie(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-quadrant-chart")]
            Self::QuadrantChart(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-radar")]
            Self::Radar(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-railroad")]
            Self::Railroad(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-requirement")]
            Self::Requirement(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-sankey")]
            Self::Sankey(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-sequence")]
            Self::Sequence(model) => {
                #[derive(Serialize)]
                struct Projection<'a> {
                    #[serde(flatten)]
                    model: merman_model::families::sequence::SequenceCompatibilityProjection<'a>,
                    #[serde(rename = "actorLifecycles")]
                    actor_lifecycles:
                        &'a Option<Vec<merman_model::families::sequence::SequenceActorLifecycle>>,
                }
                Projection {
                    model: model.compatibility_projection("sequence"),
                    actor_lifecycles: &model.actor_lifecycles,
                }
                .serialize(serializer)
            }
            #[cfg(feature = "diagram-state")]
            Self::State(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-timeline")]
            Self::Timeline(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-tree-view")]
            Self::TreeView(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-treemap")]
            Self::Treemap(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-usecase")]
            Self::Usecase(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-venn")]
            Self::Venn(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-wardley")]
            Self::Wardley(model) => model.serialize(serializer),
            #[cfg(feature = "diagram-xychart")]
            Self::XyChart { model, display } => {
                #[derive(Serialize)]
                struct Projection<'a> {
                    #[serde(flatten)]
                    model: &'a merman_model::families::xy_chart::XyChartDiagramModel,
                    display: &'a merman_model::families::xy_chart::XyChartDisplayPolicy,
                }
                Projection { model, display }.serialize(serializer)
            }
            #[cfg(feature = "diagram-zenuml")]
            Self::Zenuml(model) => model.serialize(serializer),
            Self::Unsupported(kind) => {
                let _ = serializer;
                Err(serde::ser::Error::custom(format_args!(
                    "unsupported terminal family: {kind}"
                )))
            }
        }
    }
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
struct SubgraphExplicitDirections<'a>(&'a [merman_model::families::flowchart::FlowSubgraph]);

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
impl Serialize for SubgraphExplicitDirections<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for subgraph in self.0 {
            sequence.serialize_element(&subgraph.has_explicit_dir)?;
        }
        sequence.end()
    }
}
