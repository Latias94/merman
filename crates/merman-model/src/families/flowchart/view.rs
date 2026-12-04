use super::{
    FlowEdge, FlowEdgeMarker, FlowEdgeStroke, FlowEdgeVisibility, FlowNode, FlowNodeProvenance,
    FlowSubgraph, FlowchartLabelSourceOwner, FlowchartModel, IndexedFlowEdge, IndexedFlowEdgeName,
    IndexedFlowNode, IndexedFlowSubgraph, IndexedFlowchart, NodeId, SubgraphId, TextArena, TextRef,
};
use crate::SourceSpan;
use std::fmt;

/// A borrowed list of CSS declarations, classes, or member names.
#[derive(Debug, Clone, Copy)]
pub enum FlowchartTextList<'a> {
    Indexed(&'a TextArena, &'a [TextRef]),
    Legacy(&'a [String]),
}

impl<'a> FlowchartTextList<'a> {
    pub fn len(self) -> usize {
        match self {
            Self::Indexed(_, values) => values.len(),
            Self::Legacy(values) => values.len(),
        }
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    pub fn get(self, index: usize) -> Option<&'a str> {
        match self {
            Self::Indexed(text, values) => text.resolve(values.get(index).copied()),
            Self::Legacy(values) => values.get(index).map(String::as_str),
        }
    }

    pub fn iter(self) -> impl ExactSizeIterator<Item = &'a str> + DoubleEndedIterator {
        (0..self.len()).map(move |index| self.get(index).expect("index within text list"))
    }
}

/// A public edge spelling that need not be materialized until it is emitted.
///
/// Different generated descriptors can have the same spelling when endpoint names
/// contain underscores. Compare public identity by spelling, not by the descriptor.
#[derive(Debug, Clone, Copy)]
pub enum FlowchartEdgeName<'a> {
    Borrowed(&'a str),
    Generated {
        from: &'a str,
        to: &'a str,
        suffix: u32,
    },
}

impl FlowchartEdgeName<'_> {
    pub(super) fn into_owned(self) -> String {
        match self {
            Self::Borrowed(name) => name.to_owned(),
            Self::Generated { from, to, suffix } => {
                use std::fmt::Write;

                let digits = suffix.checked_ilog10().unwrap_or(0) as usize + 1;
                let mut name = String::with_capacity(4 + from.len() + to.len() + digits);
                write!(name, "L_{from}_{to}_{suffix}").expect("writing to a String cannot fail");
                name
            }
        }
    }
}

impl fmt::Display for FlowchartEdgeName<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Borrowed(name) => formatter.write_str(name),
            Self::Generated { from, to, suffix } => write!(formatter, "L_{from}_{to}_{suffix}"),
        }
    }
}

/// Shared read-only access to parser-owned or legacy Flowchart facts.
#[derive(Debug, Clone, Copy)]
pub enum FlowchartGraphView<'a> {
    Indexed(&'a IndexedFlowchart),
    Legacy(&'a FlowchartModel),
}

impl<'a> From<&'a IndexedFlowchart> for FlowchartGraphView<'a> {
    fn from(graph: &'a IndexedFlowchart) -> Self {
        Self::Indexed(graph)
    }
}

impl<'a> From<&'a FlowchartModel> for FlowchartGraphView<'a> {
    fn from(model: &'a FlowchartModel) -> Self {
        Self::Legacy(model)
    }
}

impl<'a> FlowchartGraphView<'a> {
    pub fn keyword(self) -> &'a str {
        match self {
            Self::Indexed(graph) => graph.text.get(graph.keyword),
            Self::Legacy(model) => &model.keyword,
        }
    }

    pub fn direction(self) -> Option<&'a str> {
        match self {
            Self::Indexed(graph) => graph.text.resolve(graph.direction),
            Self::Legacy(model) => model.direction.as_deref(),
        }
    }

    pub fn acc_title(self) -> Option<&'a str> {
        match self {
            Self::Indexed(graph) => graph.text.resolve(graph.acc_title),
            Self::Legacy(model) => model.acc_title.as_deref(),
        }
    }

    pub fn acc_descr(self) -> Option<&'a str> {
        match self {
            Self::Indexed(graph) => graph.text.resolve(graph.acc_descr),
            Self::Legacy(model) => model.acc_descr.as_deref(),
        }
    }

    pub fn node_count(self) -> usize {
        match self {
            Self::Indexed(graph) => graph.nodes.len(),
            Self::Legacy(model) => model.nodes.len(),
        }
    }

    pub fn edge_count(self) -> usize {
        match self {
            Self::Indexed(graph) => graph.edges.len(),
            Self::Legacy(model) => model.edges.len(),
        }
    }

    pub fn subgraph_count(self) -> usize {
        match self {
            Self::Indexed(graph) => graph.subgraphs.len(),
            Self::Legacy(model) => model.subgraphs.len(),
        }
    }

    pub fn node(self, index: usize) -> Option<FlowchartNodeView<'a>> {
        Some(match self {
            Self::Indexed(graph) => FlowchartNodeView::Indexed {
                graph,
                value: graph.nodes.get(index)?,
            },
            Self::Legacy(model) => FlowchartNodeView::Legacy {
                model,
                value: model.nodes.get(index)?,
            },
        })
    }

    pub fn edge(self, index: usize) -> Option<FlowchartEdgeView<'a>> {
        Some(match self {
            Self::Indexed(graph) => FlowchartEdgeView::Indexed {
                graph,
                value: graph.edges.get(index)?,
            },
            Self::Legacy(model) => FlowchartEdgeView::Legacy {
                model,
                ordinal: index,
                value: model.edges.get(index)?,
            },
        })
    }

    pub fn subgraph(self, index: usize) -> Option<FlowchartSubgraphView<'a>> {
        Some(match self {
            Self::Indexed(graph) => FlowchartSubgraphView::Indexed {
                graph,
                value: graph.subgraphs.get(index)?,
            },
            Self::Legacy(model) => FlowchartSubgraphView::Legacy {
                model,
                ordinal: index,
                value: model.subgraphs.get(index)?,
            },
        })
    }

    pub fn nodes(self) -> impl ExactSizeIterator<Item = FlowchartNodeView<'a>> {
        (0..self.node_count()).map(move |index| self.node(index).expect("index within nodes"))
    }

    pub fn edges(self) -> impl ExactSizeIterator<Item = FlowchartEdgeView<'a>> {
        (0..self.edge_count()).map(move |index| self.edge(index).expect("index within edges"))
    }

    pub fn subgraphs(self) -> impl ExactSizeIterator<Item = FlowchartSubgraphView<'a>> {
        (0..self.subgraph_count())
            .map(move |index| self.subgraph(index).expect("index within subgraphs"))
    }

    pub fn class_defs(self) -> impl ExactSizeIterator<Item = (&'a str, FlowchartTextList<'a>)> {
        let count = match self {
            Self::Indexed(graph) => graph.class_defs.len(),
            Self::Legacy(model) => model.class_defs.len(),
        };
        (0..count).map(move |index| match self {
            Self::Indexed(graph) => {
                let (name, styles) = &graph.class_defs[index];
                (
                    graph.text.get(*name),
                    FlowchartTextList::Indexed(&graph.text, styles),
                )
            }
            Self::Legacy(model) => {
                let (name, styles) = model
                    .class_defs
                    .get_index(index)
                    .expect("index within class definitions");
                (name.as_str(), FlowchartTextList::Legacy(styles))
            }
        })
    }

    pub fn edge_defaults(self) -> Option<(Option<&'a str>, FlowchartTextList<'a>)> {
        Some(match self {
            Self::Indexed(graph) => {
                let defaults = graph.edge_defaults.as_ref()?;
                (
                    graph.text.resolve(defaults.interpolate),
                    FlowchartTextList::Indexed(&graph.text, &defaults.style),
                )
            }
            Self::Legacy(model) => {
                let defaults = model.edge_defaults.as_ref()?;
                (
                    defaults.interpolate.as_deref(),
                    FlowchartTextList::Legacy(&defaults.style),
                )
            }
        })
    }

    pub fn vertex_calls(self) -> impl ExactSizeIterator<Item = &'a str> {
        let count = match self {
            Self::Indexed(graph) => graph.vertex_calls.len(),
            Self::Legacy(model) => model.vertex_calls.len(),
        };
        (0..count).map(move |index| match self {
            Self::Indexed(graph) => graph.node_name(graph.vertex_calls[index]),
            Self::Legacy(model) => model.vertex_calls[index].as_str(),
        })
    }

    pub fn tooltips(self) -> impl Iterator<Item = (&'a str, &'a str)> {
        let (indexed, legacy) = match self {
            Self::Indexed(graph) => (Some(graph), None),
            Self::Legacy(model) => (None, Some(model)),
        };
        indexed
            .into_iter()
            .flat_map(|graph| {
                graph
                    .tooltips
                    .iter()
                    .map(|&(id, value)| (graph.text.get(id), graph.text.get(value)))
            })
            .chain(legacy.into_iter().flat_map(|model| {
                model
                    .tooltips
                    .iter()
                    .map(|(id, value)| (id.as_str(), value.as_str()))
            }))
    }

    pub fn warning_facts(self) -> impl ExactSizeIterator<Item = FlowchartWarningView<'a>> {
        let count = match self {
            Self::Indexed(graph) => graph.warning_facts.len(),
            Self::Legacy(model) => model.warning_facts.len(),
        };
        (0..count).map(move |index| match self {
            Self::Indexed(graph) => {
                let fact = &graph.warning_facts[index];
                FlowchartWarningView {
                    rule_id: graph.text.get(fact.rule_id),
                    message: graph.text.get(fact.message),
                    span: fact.span,
                    fix_span: fact.fix_span,
                }
            }
            Self::Legacy(model) => {
                let fact = &model.warning_facts[index];
                FlowchartWarningView {
                    rule_id: &fact.rule_id,
                    message: &fact.message,
                    span: fact.span,
                    fix_span: fact.fix_span,
                }
            }
        })
    }

    /// Lists each dropped member as `(node, kept_by, dropped_from)`.
    pub fn dropped_subgraph_members(
        self,
    ) -> impl ExactSizeIterator<Item = (&'a str, &'a str, &'a str)> {
        let count = match self {
            Self::Indexed(graph) => graph.dropped_subgraph_members.len(),
            Self::Legacy(model) => model.dropped_subgraph_members.len(),
        };
        (0..count).map(move |index| match self {
            Self::Indexed(graph) => {
                let member = &graph.dropped_subgraph_members[index];
                (
                    graph.text.get(member.node),
                    graph.text.get(member.kept_by),
                    graph.text.get(member.dropped_from),
                )
            }
            Self::Legacy(model) => {
                let member = &model.dropped_subgraph_members[index];
                (
                    member.node.as_str(),
                    member.kept_by.as_str(),
                    member.dropped_from.as_str(),
                )
            }
        })
    }

    /// Legacy models do not retain subgraph completion order.
    pub fn subgraph_declaration_owners(self) -> Option<&'a [SubgraphId]> {
        match self {
            Self::Indexed(graph) => Some(&graph.subgraph_declaration_owners),
            Self::Legacy(_) => None,
        }
    }

    /// Visits retained vertex CSS sources separately from the groups' own CSS.
    pub fn subgraph_vertex_styles(
        self,
    ) -> impl Iterator<Item = (usize, &'a str, FlowchartTextList<'a>, FlowchartTextList<'a>)> {
        let (indexed, legacy) = match self {
            Self::Indexed(graph) => (Some(graph), None),
            Self::Legacy(model) => (None, Some(model)),
        };
        indexed
            .into_iter()
            .flat_map(|graph| {
                graph.subgraph_vertex_styles.iter().map(|(ordinal, style)| {
                    let ordinal = ordinal.0 as usize;
                    let id = graph.text.get(graph.subgraphs[ordinal].id);
                    (
                        ordinal,
                        id,
                        FlowchartTextList::Indexed(&graph.text, &style.classes),
                        FlowchartTextList::Indexed(&graph.text, &style.styles),
                    )
                })
            })
            .chain(legacy.into_iter().flat_map(|model| {
                model
                    .subgraph_vertex_styles
                    .iter()
                    .map(|(id, ordinal, style)| {
                        (
                            ordinal,
                            id,
                            FlowchartTextList::Legacy(&style.classes),
                            FlowchartTextList::Legacy(&style.styles),
                        )
                    })
            }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlowchartWarningView<'a> {
    pub rule_id: &'a str,
    pub message: &'a str,
    pub span: Option<SourceSpan>,
    pub fix_span: Option<SourceSpan>,
}

macro_rules! optional_text_fields {
    ($($field:ident),+ $(,)?) => {
        $(
            pub fn $field(self) -> Option<&'a str> {
                match self {
                    Self::Indexed { graph, value } => graph.text.resolve(value.$field),
                    Self::Legacy { value, .. } => value.$field.as_deref(),
                }
            }
        )+
    };
}

macro_rules! text_list_fields {
    ($($field:ident),+ $(,)?) => {
        $(
            pub fn $field(self) -> FlowchartTextList<'a> {
                match self {
                    Self::Indexed { graph, value } => FlowchartTextList::Indexed(&graph.text, &value.$field),
                    Self::Legacy { value, .. } => FlowchartTextList::Legacy(&value.$field),
                }
            }
        )+
    };
}

macro_rules! copy_fields {
    ($($field:ident: $ty:ty),+ $(,)?) => {
        $(
            pub fn $field(self) -> $ty {
                match self {
                    Self::Indexed { value, .. } => value.$field,
                    Self::Legacy { value, .. } => value.$field,
                }
            }
        )+
    };
}

macro_rules! label_type {
    () => {
        pub fn label_type(self) -> Option<&'a str> {
            match self {
                Self::Indexed { value, .. } => value.label_type.map(|kind| kind.as_str()),
                Self::Legacy { value, .. } => value.label_type.as_deref(),
            }
        }
    };
}

#[derive(Debug, Clone, Copy)]
pub enum FlowchartNodeView<'a> {
    Indexed {
        graph: &'a IndexedFlowchart,
        value: &'a IndexedFlowNode,
    },
    Legacy {
        model: &'a FlowchartModel,
        value: &'a FlowNode,
    },
}

impl<'a> FlowchartNodeView<'a> {
    pub fn id(self) -> &'a str {
        match self {
            Self::Indexed { graph, value } => graph.text.get(value.id),
            Self::Legacy { value, .. } => &value.id,
        }
    }

    optional_text_fields!(label, layout_shape, shape, icon, form, pos, img, constraint);
    text_list_fields!(classes, styles);
    copy_fields!(
        provenance: FlowNodeProvenance,
        asset_width: Option<f64>,
        asset_height: Option<f64>,
    );
    label_type!();

    pub fn is_subgraph_anchor(self) -> bool {
        matches!(self.provenance(), FlowNodeProvenance::SubgraphAnchor)
    }

    pub fn render_label_source(self) -> Option<&'a str> {
        match self {
            Self::Indexed { graph, value } => graph.text.resolve(value.label_sources.render),
            Self::Legacy { model, value } => model.label_sources.node_source(&value.id),
        }
    }

    pub fn label_for_render(self) -> Option<&'a str> {
        self.render_label_source().or_else(|| self.label())
    }

    pub fn svg_text_source(self) -> Option<&'a str> {
        match self {
            Self::Indexed { graph, value } => graph.text.resolve(value.label_sources.svg),
            Self::Legacy { model, value } => model
                .label_sources
                .svg_text_source(FlowchartLabelSourceOwner::Node(&value.id)),
        }
    }

    pub fn link(self) -> (Option<&'a str>, Option<&'a str>, bool) {
        match self {
            Self::Indexed { graph, value } => value.link.resolve(&graph.text),
            Self::Legacy { value, .. } => (
                value.link.as_deref(),
                value.link_target.as_deref(),
                value.have_callback,
            ),
        }
    }

    /// Cached first vertex call. Legacy callers can reconstruct it from `vertex_calls`.
    pub fn first_dom_ordinal(self) -> Option<u32> {
        match self {
            Self::Indexed { value, .. } if value.first_dom_ordinal != u32::MAX => {
                Some(value.first_dom_ordinal)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum FlowchartEdgeView<'a> {
    Indexed {
        graph: &'a IndexedFlowchart,
        value: &'a IndexedFlowEdge,
    },
    Legacy {
        model: &'a FlowchartModel,
        ordinal: usize,
        value: &'a FlowEdge,
    },
}

impl<'a> FlowchartEdgeView<'a> {
    pub fn name(self) -> FlowchartEdgeName<'a> {
        match self {
            Self::Indexed { graph, value } => graph.edge_name(value),
            Self::Legacy { value, .. } => FlowchartEdgeName::Borrowed(&value.id),
        }
    }

    pub fn endpoints(self) -> (&'a str, &'a str) {
        match self {
            Self::Indexed { graph, value } => {
                (graph.node_name(value.from), graph.node_name(value.to))
            }
            Self::Legacy { value, .. } => (&value.from, &value.to),
        }
    }

    pub fn indexed_endpoints(self) -> Option<(NodeId, NodeId)> {
        match self {
            Self::Indexed { value, .. } => Some((value.from, value.to)),
            Self::Legacy { .. } => None,
        }
    }

    pub fn semantic_edge_ordinal(self) -> usize {
        match self {
            Self::Indexed { value, .. } => value.semantic_edge_ordinal.0 as usize,
            Self::Legacy { ordinal, .. } => ordinal,
        }
    }

    /// Cached first occurrence of this public ID, independent of paint order.
    pub fn first_dom_ordinal(self) -> Option<u32> {
        match self {
            Self::Indexed { value, .. } if value.first_dom_ordinal != u32::MAX => {
                Some(value.first_dom_ordinal)
            }
            _ => None,
        }
    }

    pub fn is_user_defined_id(self) -> bool {
        match self {
            Self::Indexed { value, .. } => matches!(value.id, IndexedFlowEdgeName::Authored(_)),
            Self::Legacy { value, .. } => value.is_user_defined_id,
        }
    }

    pub fn arrow(self) -> &'a str {
        match self {
            Self::Indexed { graph, value } => graph.text.get(value.arrow),
            Self::Legacy { value, .. } => &value.arrow,
        }
    }

    pub fn stroke(self) -> Option<&'a str> {
        match self {
            Self::Indexed { value, .. } => Some(value.compatibility_stroke()),
            Self::Legacy { value, .. } => value.stroke.as_deref(),
        }
    }

    optional_text_fields!(label, edge_type, interpolate, animation);
    text_list_fields!(classes, style);
    copy_fields!(
        start_marker: FlowEdgeMarker,
        end_marker: FlowEdgeMarker,
        stroke_kind: FlowEdgeStroke,
        visibility: FlowEdgeVisibility,
        animate: Option<bool>,
        step: Option<f64>,
        length: usize,
    );
    label_type!();

    pub fn render_label_source(self) -> Option<&'a str> {
        match self {
            Self::Indexed { graph, value } => graph.text.resolve(value.label_sources.render),
            Self::Legacy { model, ordinal, .. } => model.label_sources.edge_source(ordinal),
        }
    }

    pub fn label_for_render(self) -> Option<&'a str> {
        self.render_label_source().or_else(|| self.label())
    }

    pub fn svg_text_source(self) -> Option<&'a str> {
        match self {
            Self::Indexed { graph, value } => graph.text.resolve(value.label_sources.svg),
            Self::Legacy { model, ordinal, .. } => model
                .label_sources
                .svg_text_source(FlowchartLabelSourceOwner::Edge(ordinal)),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum FlowchartSubgraphView<'a> {
    Indexed {
        graph: &'a IndexedFlowchart,
        value: &'a IndexedFlowSubgraph,
    },
    Legacy {
        model: &'a FlowchartModel,
        ordinal: usize,
        value: &'a FlowSubgraph,
    },
}

impl<'a> FlowchartSubgraphView<'a> {
    pub fn id(self) -> &'a str {
        match self {
            Self::Indexed { graph, value } => graph.text.get(value.id),
            Self::Legacy { value, .. } => &value.id,
        }
    }

    pub fn title(self) -> &'a str {
        match self {
            Self::Indexed { graph, value } => graph.text.get(value.title),
            Self::Legacy { value, .. } => &value.title,
        }
    }

    pub fn declaration_ordinal(self) -> usize {
        match self {
            Self::Indexed { value, .. } => value.declaration_ordinal.0 as usize,
            Self::Legacy { ordinal, .. } => ordinal,
        }
    }

    pub fn metadata(self) -> Option<&'a serde_json::Value> {
        match self {
            Self::Indexed { value, .. } => value.metadata.as_ref(),
            Self::Legacy { value, .. } => value.metadata.as_ref(),
        }
    }

    optional_text_fields!(dir);
    text_list_fields!(classes, styles, nodes);
    copy_fields!(has_explicit_dir: bool);
    label_type!();

    pub fn render_title_source(self) -> Option<&'a str> {
        match self {
            Self::Indexed { graph, value } => graph.text.resolve(value.label_sources.render),
            Self::Legacy {
                model,
                ordinal,
                value,
            } => model.label_sources.subgraph_source(ordinal, &value.id),
        }
    }

    pub fn title_for_render(self) -> &'a str {
        self.render_title_source().unwrap_or_else(|| self.title())
    }

    pub fn svg_text_source(self) -> Option<&'a str> {
        match self {
            Self::Indexed { graph, value } => graph.text.resolve(value.label_sources.svg),
            Self::Legacy {
                model,
                ordinal,
                value,
            } => model
                .label_sources
                .svg_text_source(FlowchartLabelSourceOwner::Subgraph(ordinal, &value.id)),
        }
    }
}
