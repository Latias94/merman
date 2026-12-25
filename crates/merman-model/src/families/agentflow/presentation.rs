use super::{
    AgentflowAuthoredStyles, AgentflowConnector, AgentflowContainment, AgentflowDiagnostic,
    AgentflowDiagramModel, AgentflowEdge, AgentflowEdgeSemantic, AgentflowNode, AgentflowSubGraph,
    AgentflowVertexKind, normalized_render_shape,
};
use super::{AgentflowEdgeAttributes, AgentflowNodeAttributes};
use crate::families::flowchart::FlowEdgeDefaults;
use crate::grid::{GridInlinePlacements, GridPlacementOwner};
use crate::{OperationControl, OperationControlResult};
use indexmap::IndexMap;
use serde::ser::{SerializeMap, SerializeStruct};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;
use std::collections::HashMap;

/// Computed identifiers needed only by the Flowchart-backed renderer.
#[derive(Debug, Clone, Default)]
pub struct AgentflowVisuals {
    node_dom_indices: HashMap<String, usize>,
    grid_placements: GridInlinePlacements,
}

impl AgentflowVisuals {
    /// Freezes the complete set of family-assigned DOM ordinals without rebuilding the graph.
    pub fn from_node_dom_indices(node_dom_indices: HashMap<String, usize>) -> Self {
        Self {
            node_dom_indices,
            ..Self::default()
        }
    }

    /// Installs the validated placements owned by the canonical family slots.
    #[doc(hidden)]
    pub fn with_grid_placements(mut self, placements: GridInlinePlacements) -> Self {
        self.grid_placements = placements;
        self
    }

    #[doc(hidden)]
    pub fn grid_placements(&self) -> &GridInlinePlacements {
        &self.grid_placements
    }
}

/// One canonical graph plus operation-requested rendering state.
#[derive(Debug, Clone)]
pub struct AgentflowDiagramRenderModel {
    pub model: AgentflowDiagramModel,
    pub visuals: AgentflowVisuals,
}

impl std::ops::Deref for AgentflowDiagramRenderModel {
    type Target = AgentflowDiagramModel;

    fn deref(&self) -> &Self::Target {
        &self.model
    }
}

impl std::ops::DerefMut for AgentflowDiagramRenderModel {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.model
    }
}

impl Serialize for AgentflowDiagramRenderModel {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let fields = 8
            + usize::from(self.title.is_some())
            + usize::from(self.acc_title.is_some())
            + usize::from(self.acc_descr.is_some());
        let mut record = serializer.serialize_struct("AgentflowDiagramRenderModel", fields)?;
        record.serialize_field(
            "presentation",
            &FullPresentation {
                authored: &self.model.authored,
                visuals: &self.visuals,
            },
        )?;
        record.serialize_field("direction", &self.direction)?;
        record.serialize_field("diagnostics", &self.diagnostics)?;
        record.serialize_field("warningFacts", &self.warning_facts)?;
        record.serialize_field("vertices", &self.vertices)?;
        record.serialize_field("edges", &self.edges)?;
        record.serialize_field("subGraphs", &self.sub_graphs)?;
        record.serialize_field("connectors", &self.connectors)?;
        if let Some(title) = &self.title {
            record.serialize_field("title", title)?;
        }
        if let Some(title) = &self.acc_title {
            record.serialize_field("accTitle", title)?;
        }
        if let Some(description) = &self.acc_descr {
            record.serialize_field("accDescr", description)?;
        }
        record.end()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FullModelWire {
    #[serde(default)]
    presentation: FullPresentationWire,
    direction: String,
    #[serde(default)]
    diagnostics: Vec<AgentflowDiagnostic>,
    #[serde(default)]
    warning_facts: Vec<crate::warnings::DiagramWarningFact>,
    #[serde(default)]
    vertices: Vec<AgentflowNode>,
    #[serde(default)]
    edges: Vec<AgentflowEdge>,
    #[serde(default)]
    sub_graphs: Vec<AgentflowSubGraph>,
    #[serde(default)]
    connectors: Vec<AgentflowConnector>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default, rename = "accTitle")]
    acc_title: Option<String>,
    #[serde(default, rename = "accDescr")]
    acc_descr: Option<String>,
}

impl<'de> Deserialize<'de> for AgentflowDiagramRenderModel {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = FullModelWire::deserialize(deserializer)?;
        let mut visuals = AgentflowVisuals::default();
        let nodes = wire
            .presentation
            .nodes
            .into_iter()
            .map(|(id, node)| {
                if let Some(index) = node.dom_index {
                    visuals.node_dom_indices.insert(id.clone(), index);
                }
                (id, node.authored)
            })
            .collect();
        Ok(Self {
            model: AgentflowDiagramModel {
                authored: AgentflowAuthoredStyles {
                    nodes,
                    edges: wire.presentation.edges,
                    subgraph_classes: wire.presentation.subgraph_classes,
                    subgraph_label_types: wire.presentation.subgraph_label_types,
                    class_defs: wire.presentation.class_defs,
                    edge_defaults: wire.presentation.edge_defaults,
                    tooltips: wire.presentation.tooltips,
                },
                direction: wire.direction,
                diagnostics: wire.diagnostics,
                warning_facts: wire.warning_facts,
                vertices: wire.vertices,
                edges: wire.edges,
                sub_graphs: wire.sub_graphs,
                connectors: wire.connectors,
                title: wire.title,
                acc_title: wire.acc_title,
                acc_descr: wire.acc_descr,
            },
            visuals,
        })
    }
}

#[derive(Default, Deserialize)]
struct FullPresentationWire {
    #[serde(default)]
    nodes: HashMap<String, FullNodeWire>,
    #[serde(default)]
    edges: HashMap<String, AgentflowEdgeAttributes>,
    #[serde(default)]
    subgraph_classes: HashMap<String, Vec<String>>,
    #[serde(default)]
    subgraph_label_types: HashMap<String, String>,
    #[serde(default)]
    class_defs: IndexMap<String, Vec<String>>,
    #[serde(default)]
    edge_defaults: Option<FlowEdgeDefaults>,
    #[serde(default)]
    tooltips: HashMap<String, String>,
}

#[derive(Deserialize)]
struct FullNodeWire {
    #[serde(default)]
    dom_index: Option<usize>,
    #[serde(flatten)]
    authored: AgentflowNodeAttributes,
}

struct FullPresentation<'a> {
    authored: &'a AgentflowAuthoredStyles,
    visuals: &'a AgentflowVisuals,
}

impl Serialize for FullPresentation<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut record = serializer.serialize_struct("AgentflowPresentation", 7)?;
        record.serialize_field(
            "nodes",
            &FullNodes {
                authored: self.authored,
                visuals: self.visuals,
            },
        )?;
        record.serialize_field("edges", &self.authored.edges)?;
        record.serialize_field("subgraph_classes", &self.authored.subgraph_classes)?;
        record.serialize_field("subgraph_label_types", &self.authored.subgraph_label_types)?;
        record.serialize_field("class_defs", &self.authored.class_defs)?;
        record.serialize_field("edge_defaults", &self.authored.edge_defaults)?;
        record.serialize_field("tooltips", &self.authored.tooltips)?;
        record.end()
    }
}

struct FullNodes<'a> {
    authored: &'a AgentflowAuthoredStyles,
    visuals: &'a AgentflowVisuals,
}

impl Serialize for FullNodes<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut nodes = serializer.serialize_map(Some(self.authored.nodes.len()))?;
        for (id, node) in &self.authored.nodes {
            nodes.serialize_entry(
                id,
                &FullNode {
                    authored: node,
                    dom_index: self.visuals.node_dom_indices.get(id).copied(),
                },
            )?;
        }
        nodes.end()
    }
}

struct FullNode<'a> {
    authored: &'a AgentflowNodeAttributes,
    dom_index: Option<usize>,
}

impl Serialize for FullNode<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut record = serializer.serialize_struct("NodePresentation", 7)?;
        record.serialize_field("dom_index", &self.dom_index)?;
        record.serialize_field("label_type", &self.authored.label_type)?;
        record.serialize_field("classes", &self.authored.classes)?;
        record.serialize_field("styles", &self.authored.styles)?;
        record.serialize_field("link", &self.authored.link)?;
        record.serialize_field("link_target", &self.authored.link_target)?;
        record.serialize_field("have_callback", &self.authored.have_callback)?;
        record.end()
    }
}

impl AgentflowDiagramRenderModel {
    pub(crate) fn validate_grid_placements_controlled(
        &self,
        control: &OperationControl,
    ) -> OperationControlResult<Result<(), &'static str>> {
        self.visuals.grid_placements.validate_owners_controlled(
            |owner| match owner {
                GridPlacementOwner::Vertex(slot) => {
                    self.vertices.get(slot).map(|node| node.id.as_str())
                }
                GridPlacementOwner::Subgraph(slot) => {
                    self.sub_graphs.get(slot).map(|graph| graph.id.as_str())
                }
                GridPlacementOwner::Connector(slot) => self
                    .connectors
                    .get(slot)
                    .map(|connector| connector.id.as_str()),
            },
            control,
        )
    }

    /// Projects the domain graph directly into the shared flow [`RenderGraph`] without
    /// materializing an intermediate [`FlowchartModel`] DTO.
    pub fn to_render_graph(
        &self,
    ) -> (
        crate::families::flowchart::render_graph::RenderGraph,
        crate::families::flowchart::FlowchartRenderContext,
    ) {
        use crate::families::flowchart::render_graph::{RenderEdge, RenderGraph, RenderText};
        use crate::families::flowchart::{
            FlowEdgeMarker, FlowEdgeStroke, FlowEdgeVisibility, FlowSubgraph,
            FlowchartRenderContext,
        };
        let authored = &self.model.authored;
        let mut nodes = Vec::with_capacity(self.vertices.len() + self.connectors.len());
        for node in &self.vertices {
            nodes.push(render_node(
                &node.id,
                node.label.as_deref().map(RenderText::from),
                normalized_render_shape(node.shape.as_deref()),
                node.vertex_kind,
                authored.nodes.get(&node.id),
            ));
        }
        for connector in &self.connectors {
            let label = connector.title.as_deref().unwrap_or(connector.id.as_str());
            nodes.push(render_node(
                &connector.id,
                Some(RenderText::from(label)),
                "roundedRect",
                AgentflowVertexKind::Connector,
                authored.nodes.get(&connector.id),
            ));
        }

        let containment = self.containment();
        let mut edges = Vec::with_capacity(self.edges.len());
        for (index, edge) in self.edges.iter().enumerate() {
            let Some((from, to)) = containment.rendered_edge_endpoints(edge) else {
                continue;
            };
            let (arrow, end_marker, stroke_kind) = match edge.edge_semantic {
                AgentflowEdgeSemantic::Sequence => {
                    ("-->", FlowEdgeMarker::Point, FlowEdgeStroke::Normal)
                }
                AgentflowEdgeSemantic::Reference => {
                    ("-.-", FlowEdgeMarker::None, FlowEdgeStroke::Dotted)
                }
                AgentflowEdgeSemantic::Failure => {
                    ("--x", FlowEdgeMarker::Cross, FlowEdgeStroke::Normal)
                }
            };
            let id = match edge.id.as_deref() {
                Some(id) => RenderText::from(id),
                None => RenderText::from(format!("edge-{index}")),
            };
            let presentation = authored.edges.get(id.as_str());
            edges.push(RenderEdge {
                id,
                from: RenderText::from(from),
                to: RenderText::from(to),
                label: edge.label.as_deref().map(RenderText::from),
                label_type: presentation
                    .and_then(|p| p.label_type.as_deref())
                    .map(RenderText::from),
                edge_type: Some(RenderText::from(edge.edge_type.as_str())),
                arrow: RenderText::Static(arrow),
                start_marker: FlowEdgeMarker::None,
                end_marker,
                is_user_defined_id: edge.is_user_defined_id,
                stroke: Some(RenderText::from(edge.stroke.as_str())),
                stroke_kind,
                visibility: FlowEdgeVisibility::Visible,
                interpolate: presentation
                    .and_then(|p| p.interpolate.as_deref())
                    .map(RenderText::from),
                classes: presentation.map_or_else(Vec::new, |p| p.classes.clone()),
                style: presentation.map_or_else(Vec::new, |p| p.styles.clone()),
                animate: presentation.and_then(|p| p.animate),
                animation: presentation
                    .and_then(|p| p.animation.as_deref())
                    .map(RenderText::from),
                step: None,
                length: edge.length.max(1),
            });
        }

        let subgraphs: Vec<FlowSubgraph> = self
            .sub_graphs
            .iter()
            .map(|graph| {
                // addNodeFromVertex overrides container CSS when the id also has a vertex record.
                let (classes, styles) = if let Some(vertex) = authored.nodes.get(&graph.id) {
                    (vertex.classes.clone(), vertex.styles.clone())
                } else if let Some(classes) = authored.subgraph_classes.get(&graph.id) {
                    (classes.clone(), Vec::new())
                } else {
                    (Vec::new(), Vec::new())
                };
                FlowSubgraph {
                    id: graph.id.clone(),
                    title: graph.title.clone().unwrap_or_default(),
                    dir: graph.direction.clone(),
                    has_explicit_dir: graph.direction.is_some(),
                    label_type: authored.subgraph_label_types.get(&graph.id).cloned(),
                    classes,
                    styles,
                    nodes: graph
                        .nodes
                        .iter()
                        .filter(|child| {
                            // Hidden containers never enter Agentflow's parent database. Project only
                            // admitted parent assignments so a backend cannot recreate a hidden parent.
                            containment.parents.get(child.as_str()).copied()
                                == Some(graph.id.as_str())
                        })
                        .cloned()
                        .collect(),
                    metadata: (!graph.metadata.is_empty())
                        .then(|| Value::Object(graph.metadata.clone())),
                }
            })
            .collect();

        #[allow(unused_mut)]
        let mut label_sources = crate::families::flowchart::FlowchartRenderLabelSources::default();
        #[cfg(feature = "html-entities")]
        {
            use crate::families::flowchart::{
                FlowchartLabelSourceOwner, flowchart_svg_text_source,
            };
            let record = |sources: &mut crate::families::flowchart::FlowchartRenderLabelSources,
                          owner,
                          text: &str,
                          kind: Option<&str>| {
                if kind != Some("markdown")
                    && let Some(source) = flowchart_svg_text_source(text, text)
                {
                    sources.insert_svg_text(owner, source);
                }
            };
            for node in &nodes {
                if let Some(label) = &node.label {
                    record(
                        &mut label_sources,
                        FlowchartLabelSourceOwner::Node(node.id.as_str()),
                        label.as_str(),
                        node.label_type.as_deref(),
                    );
                }
            }
            for (index, edge) in edges.iter().enumerate() {
                if let Some(label) = &edge.label {
                    record(
                        &mut label_sources,
                        FlowchartLabelSourceOwner::Edge(index),
                        label.as_str(),
                        edge.label_type.as_deref(),
                    );
                }
            }
            for (index, group) in subgraphs.iter().enumerate() {
                record(
                    &mut label_sources,
                    FlowchartLabelSourceOwner::Subgraph(index, &group.id),
                    &group.title,
                    group.label_type.as_deref(),
                );
            }
        }

        let collapsed = self
            .sub_graphs
            .iter()
            .filter(|graph| graph.metadata.get("view").and_then(Value::as_str) == Some("collapsed"))
            .map(|graph| graph.id.clone())
            .collect();
        let mut context = FlowchartRenderContext::new(
            label_sources.clone(),
            Default::default(),
            collapsed,
            &subgraphs,
        );
        context.set_node_dom_indices(
            self.visuals
                .node_dom_indices
                .iter()
                .map(|(id, index)| (id.clone(), *index)),
        );
        context.set_collapsed_replacements(
            containment
                .collapsed_replacements
                .iter()
                .map(|(id, ancestor)| ((*id).to_string(), (*ancestor).to_string())),
        );
        context.set_subgraph_color_ordinals(containment.color_ordinals(&self.sub_graphs));
        context.set_agentflow_grid_placements(
            self.visuals.grid_placements.clone(),
            self.vertices.len(),
        );

        let graph = RenderGraph {
            keyword: "agentflow-beta".into(),
            direction: Some(self.direction.clone()),
            acc_title: self.acc_title.clone(),
            acc_descr: self.acc_descr.clone(),
            class_defs: authored.class_defs.clone(),
            edge_defaults: authored.edge_defaults.clone(),
            vertex_calls: Vec::new(),
            nodes,
            edges,
            subgraphs,
            dropped_subgraph_members: Vec::new(),
            subgraph_vertex_styles: Default::default(),
            label_sources,
            tooltips: authored
                .tooltips
                .iter()
                .map(|(id, text)| (id.clone(), text.clone()))
                .collect(),
            warning_facts: Vec::new(),
            indexed_endpoints: None,
            node_index: Default::default(),
        };
        (graph, context)
    }

    /// Projects the domain graph into the shared flow layout model.
    ///
    /// Agentflow owns its semantic JSON and diagnostics, while Mermaid 12 uses the unified
    /// flow renderer for node geometry and ELK/Dagre routing. Keeping this adapter explicit
    /// prevents the compatibility model from silently acquiring Flowchart-only fields.
    pub fn to_flowchart_model(
        &self,
    ) -> (
        crate::families::flowchart::FlowchartModel,
        crate::families::flowchart::FlowchartRenderContext,
    ) {
        let (graph, context) = self.to_render_graph();
        (graph.into(), context)
    }

    /// Borrows the exact labels and kinds selected by the concrete Flowchart adapter.
    #[doc(hidden)]
    pub fn render_label_sources(&self) -> AgentflowRenderLabelSources<'_> {
        AgentflowRenderLabelSources {
            model: self,
            containment: self.containment(),
        }
    }
}

/// Operation-local label view; canonical labels are never copied for typography admission.
#[doc(hidden)]
pub struct AgentflowRenderLabelSources<'a> {
    model: &'a AgentflowDiagramRenderModel,
    containment: AgentflowContainment<'a>,
}

impl AgentflowRenderLabelSources<'_> {
    pub fn node_labels(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.model
            .vertices
            .iter()
            .map(|node| {
                (
                    node.label.as_deref().unwrap_or(&node.id),
                    self.model.authored.node_label_type(&node.id),
                )
            })
            .chain(self.model.connectors.iter().map(|node| {
                (
                    node.title.as_deref().unwrap_or(&node.id),
                    self.model.authored.node_label_type(&node.id),
                )
            }))
    }

    pub fn edge_labels(&self) -> impl Iterator<Item = Option<(&str, Option<&str>)>> {
        self.model.edges.iter().enumerate().map(|(index, edge)| {
            self.containment.rendered_edge_endpoints(edge)?;
            let label = edge.label.as_deref()?;
            let generated;
            let id = match edge.id.as_deref() {
                Some(id) => id,
                None => {
                    generated = format!("edge-{index}");
                    &generated
                }
            };
            Some((label, self.model.authored.edge_label_type(id)))
        })
    }

    pub fn subgraph_labels(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.model.sub_graphs.iter().map(|graph| {
            (
                graph.title.as_deref().unwrap_or_default(),
                self.model
                    .authored
                    .subgraph_label_types
                    .get(&graph.id)
                    .map(String::as_str),
            )
        })
    }
}

fn render_node(
    id: &str,
    label: Option<crate::families::flowchart::render_graph::RenderText>,
    shape: &'static str,
    kind: AgentflowVertexKind,
    presentation: Option<&AgentflowNodeAttributes>,
) -> crate::families::flowchart::render_graph::RenderNode {
    use crate::families::flowchart::render_graph::{RenderNode, RenderText};
    let mut classes = Vec::with_capacity(1 + presentation.map_or(0, |p| p.classes.len()));
    classes.push(kind.css_class().into());
    let (label_type, styles, link, link_target, have_callback) = match presentation {
        Some(pres) => {
            classes.extend(pres.classes.iter().cloned());
            (
                Some(
                    pres.label_type
                        .as_deref()
                        .map(RenderText::from)
                        .unwrap_or(RenderText::Static("text")),
                ),
                pres.styles.clone(),
                pres.link.as_deref().map(RenderText::from),
                pres.link_target.as_deref().map(RenderText::from),
                pres.have_callback,
            )
        }
        None => (None, Vec::new(), None, None, false),
    };
    RenderNode {
        id: RenderText::from(id),
        provenance: Default::default(),
        label,
        label_type,
        layout_shape: Some(RenderText::Static(shape)),
        shape: Some(RenderText::Static(shape)),
        icon: None,
        form: None,
        pos: None,
        img: None,
        constraint: None,
        asset_width: None,
        asset_height: None,
        classes,
        styles,
        link,
        link_target,
        have_callback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

    #[test]
    fn to_render_graph_matches_to_flowchart_model_projection() {
        let mut authored = AgentflowAuthoredStyles::default();
        authored.nodes.insert(
            "a".into(),
            AgentflowNodeAttributes {
                label_type: Some("markdown".into()),
                classes: vec!["highlight".into()],
                styles: vec!["fill:#fff".into()],
                link: Some("https://example.com".into()),
                link_target: Some("_blank".into()),
                have_callback: true,
            },
        );
        authored.edges.insert(
            "edge-0".into(),
            AgentflowEdgeAttributes {
                label_type: Some("text".into()),
                classes: vec!["fast".into()],
                styles: vec!["stroke:#111".into()],
                interpolate: Some("linear".into()),
                animate: Some(true),
                animation: Some("fast".into()),
            },
        );
        authored
            .subgraph_classes
            .insert("sg1".into(), vec!["group-cls".into()]);
        authored
            .subgraph_label_types
            .insert("sg1".into(), "text".into());
        authored
            .tooltips
            .insert("a".into(), "Node A tooltip".into());
        let mut collapsed_meta = Map::new();
        collapsed_meta.insert("view".into(), json!("collapsed"));

        let render_model = AgentflowDiagramRenderModel {
            model: AgentflowDiagramModel {
                authored,
                direction: "LR".into(),
                diagnostics: Vec::new(),
                warning_facts: Vec::new(),
                vertices: vec![
                    AgentflowNode {
                        id: "a".into(),
                        label: Some("Start & Go".into()),
                        shape: Some("diamond".into()),
                        vertex_kind: AgentflowVertexKind::Decision,
                        metadata: Map::new(),
                        parent_id: Some("sg1".into()),
                    },
                    AgentflowNode {
                        id: "b".into(),
                        label: Some("Hidden".into()),
                        shape: Some("unknown-shape".into()),
                        vertex_kind: AgentflowVertexKind::Action,
                        metadata: Map::new(),
                        parent_id: Some("sg2".into()),
                    },
                ],
                edges: vec![
                    AgentflowEdge {
                        start: "a".into(),
                        end: "b".into(),
                        id: None,
                        is_user_defined_id: false,
                        label: Some("next".into()),
                        edge_semantic: AgentflowEdgeSemantic::Sequence,
                        edge_type: "arrow_point".into(),
                        stroke: "normal".into(),
                        length: 2,
                        metadata: Map::new(),
                    },
                    AgentflowEdge {
                        start: "b".into(),
                        end: "c".into(),
                        id: Some("e-fail".into()),
                        is_user_defined_id: true,
                        label: None,
                        edge_semantic: AgentflowEdgeSemantic::Failure,
                        edge_type: "arrow_cross".into(),
                        stroke: "normal".into(),
                        length: 1,
                        metadata: Map::new(),
                    },
                ],
                sub_graphs: vec![
                    AgentflowSubGraph {
                        id: "sg1".into(),
                        title: Some("Group 1".into()),
                        nodes: vec!["a".into()],
                        sub_graph_type: "group".into(),
                        direction: Some("TB".into()),
                        metadata: Map::new(),
                    },
                    AgentflowSubGraph {
                        id: "sg2".into(),
                        title: Some("Collapsed".into()),
                        nodes: vec!["b".into()],
                        sub_graph_type: "group".into(),
                        direction: None,
                        metadata: collapsed_meta,
                    },
                ],
                connectors: vec![AgentflowConnector {
                    id: "c".into(),
                    title: Some("Connector".into()),
                    metadata: Map::new(),
                }],
                title: Some("Agent Title".into()),
                acc_title: Some("Acc Title".into()),
                acc_descr: Some("Acc Descr".into()),
            },
            visuals: AgentflowVisuals::from_node_dom_indices(HashMap::from([("a".into(), 0)])),
        };

        let (render_graph, render_ctx) = render_model.to_render_graph();
        let (flowchart_model, flowchart_ctx) = render_model.to_flowchart_model();

        assert_eq!(render_graph.nodes.len(), 3);
        assert_eq!(render_graph.nodes[0].shape.as_deref(), Some("diamond"));
        assert_eq!(render_graph.nodes[1].shape.as_deref(), Some("roundedRect"));
        assert_eq!(render_graph.edges.len(), 2);
        assert_eq!(render_graph.edges[0].to.as_str(), "sg2");
        assert_eq!(render_graph.edges[1].from.as_str(), "sg2");
        assert_eq!(render_graph.edges[1].arrow.as_str(), "--x");
        assert_eq!(
            serde_json::to_value(&render_graph).unwrap(),
            serde_json::to_value(&flowchart_model).unwrap(),
        );
        assert_eq!(
            render_ctx.node_dom_index("a"),
            flowchart_ctx.node_dom_index("a")
        );
        assert_eq!(
            render_ctx.collapsed_replacement("b"),
            flowchart_ctx.collapsed_replacement("b")
        );
    }
}
