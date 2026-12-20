use super::{
    FlowDroppedSubgraphMember, FlowEdge, FlowEdgeDefaults, FlowEdgeMarker, FlowEdgeStroke,
    FlowEdgeVisibility, FlowNode, FlowNodeProvenance, FlowSubgraph, FlowSubgraphVertexStyle,
    FlowchartEdgeName, FlowchartLabelSourceOwner, FlowchartModel, FlowchartRenderLabelSources,
    FlowchartSubgraphStyles,
};
use crate::grid::{GridPlacementOwner, GridPlacementSpec};
use crate::resources::{InputResourceLimitId, InputResourceLimitPhase};
use crate::warnings::DiagramWarningFact;
use crate::{OperationControl, OperationLedgerError, OperationPhase, SourceSpan};
use std::sync::Arc;

/// A dense vertex slot, or a name-only endpoint after the last real vertex.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub u32);

/// The ordinal in the full semantic edge stream, including duplicate public IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EdgeId(pub u32);

/// The canonical subgraph declaration ordinal, not a render or completion order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubgraphId(pub u32);

/// A UTF-8 span in the owning graph's source or transformed text arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextRef {
    start: u32,
    len: u32,
    transformed: bool,
    ascii: bool,
}

impl TextRef {
    fn new(start: usize, text: &str, transformed: bool) -> Self {
        Self::try_new(start, text, transformed)
            .expect("flowchart text exceeds the arena address range")
    }

    fn try_new(start: usize, text: &str, transformed: bool) -> Option<Self> {
        let end = u32::try_from(start.checked_add(text.len())?).ok()?;
        let start = start as u32;
        Some(Self {
            start,
            len: end - start,
            transformed,
            ascii: text.is_ascii(),
        })
    }

    /// Describes the stored bytes only. This does not certify any sanitization policy.
    pub const fn is_plain_ascii(self) -> bool {
        self.ascii
    }
}

/// Owns the parse source and one contiguous buffer for derived text.
#[derive(Debug, Clone)]
pub struct TextArena {
    source: Arc<str>,
    transformed: String,
}

impl TextArena {
    pub fn new(source: Arc<str>) -> Self {
        Self {
            source,
            transformed: String::new(),
        }
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// Reuses a source span when `text` is borrowed from the original parser input.
    ///
    /// The input may predate creation of the arena's `Arc<str>`. In that case only the
    /// corresponding span in the arena is checked, without comparing the whole input.
    pub fn capture(&mut self, source: &str, text: &str) -> TextRef {
        if text.is_empty() {
            return TextRef::new(0, text, false);
        }
        if let Some(start) = slice_offset(&self.source, text) {
            return TextRef::new(start, text, false);
        }
        if !std::ptr::eq(source, self.source.as_ref())
            && let Some(start) = slice_offset(source, text)
            && self.source.get(start..start + text.len()) == Some(text)
        {
            return TextRef::new(start, text, false);
        }
        self.push(text)
    }

    pub fn push(&mut self, text: &str) -> TextRef {
        let reference = TextRef::new(self.transformed.len(), text, true);
        self.transformed.push_str(text);
        reference
    }

    #[inline]
    pub fn get(&self, reference: TextRef) -> &str {
        let text = if reference.transformed {
            self.transformed.as_str()
        } else {
            &self.source
        };
        let start = reference.start as usize;
        &text[start..start + reference.len as usize]
    }

    pub(super) fn resolve(&self, reference: Option<TextRef>) -> Option<&str> {
        reference.map(|reference| self.get(reference))
    }

    fn owned(&self, reference: TextRef) -> String {
        self.get(reference).to_owned()
    }

    fn owned_optional(&self, reference: Option<TextRef>) -> Option<String> {
        self.resolve(reference).map(str::to_owned)
    }

    fn owned_list(&self, references: &[TextRef]) -> Vec<String> {
        references
            .iter()
            .map(|&reference| self.owned(reference))
            .collect()
    }
}

fn slice_offset(source: &str, text: &str) -> Option<usize> {
    let start = text.as_ptr().addr().checked_sub(source.as_ptr().addr())?;
    let end = start.checked_add(text.len())?;
    (end <= source.len()).then_some(start)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowLabelKind {
    Text,
    String,
    Markdown,
}

impl FlowLabelKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::String => "string",
            Self::Markdown => "markdown",
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct IndexedFlowLabelSources {
    pub render: Option<TextRef>,
    pub svg: Option<TextRef>,
}

#[derive(Debug, Clone, Copy, Default)]
pub enum IndexedFlowNodeLink {
    #[default]
    None,
    Callback,
    Url {
        href: TextRef,
        target: Option<TextRef>,
    },
    UrlAndCallback {
        href: TextRef,
        target: Option<TextRef>,
    },
    /// An empty authored URL can be discarded while its target survives.
    TargetOnly {
        target: TextRef,
        have_callback: bool,
    },
}

impl IndexedFlowNodeLink {
    pub(super) fn resolve(self, text: &TextArena) -> (Option<&str>, Option<&str>, bool) {
        let (href, target, callback) = self.references();
        (text.resolve(href), text.resolve(target), callback)
    }

    fn references(self) -> (Option<TextRef>, Option<TextRef>, bool) {
        match self {
            Self::None => (None, None, false),
            Self::Callback => (None, None, true),
            Self::Url { href, target } | Self::UrlAndCallback { href, target } => (
                Some(href),
                target,
                matches!(self, Self::UrlAndCallback { .. }),
            ),
            Self::TargetOnly {
                target,
                have_callback,
            } => (None, Some(target), have_callback),
        }
    }
}

#[derive(Debug, Clone)]
pub struct IndexedFlowNode {
    pub id: TextRef,
    pub provenance: FlowNodeProvenance,
    pub label: Option<TextRef>,
    pub label_type: Option<FlowLabelKind>,
    pub layout_shape: Option<TextRef>,
    pub shape: Option<TextRef>,
    pub icon: Option<TextRef>,
    pub form: Option<TextRef>,
    pub pos: Option<TextRef>,
    pub img: Option<TextRef>,
    pub constraint: Option<TextRef>,
    pub asset_width: Option<f64>,
    pub asset_height: Option<f64>,
    pub pin: Option<(f64, f64)>,
    pub classes: Vec<TextRef>,
    pub styles: Vec<TextRef>,
    pub link: IndexedFlowNodeLink,
    pub label_sources: IndexedFlowLabelSources,
    /// First actual FlowDB vertex call, or `u32::MAX` when no call created this node.
    pub first_dom_ordinal: u32,
}

#[derive(Debug, Clone, Copy)]
pub enum IndexedFlowEdgeName {
    Authored(TextRef),
    /// The exact decimal suffix chosen by FlowDB, not the edge's semantic ordinal.
    Generated(u32),
}

#[derive(Debug, Clone)]
pub struct IndexedFlowEdge {
    pub id: IndexedFlowEdgeName,
    pub from: NodeId,
    pub to: NodeId,
    pub label: Option<TextRef>,
    pub label_type: Option<FlowLabelKind>,
    pub label_sources: IndexedFlowLabelSources,
    pub edge_type: Option<TextRef>,
    pub arrow: TextRef,
    pub start_marker: FlowEdgeMarker,
    pub end_marker: FlowEdgeMarker,
    pub stroke_kind: FlowEdgeStroke,
    pub visibility: FlowEdgeVisibility,
    pub interpolate: Option<TextRef>,
    pub classes: Vec<TextRef>,
    pub style: Vec<TextRef>,
    pub animate: Option<bool>,
    pub animation: Option<TextRef>,
    pub step: Option<f64>,
    pub length: usize,
    pub semantic_edge_ordinal: EdgeId,
    /// First occurrence of the exact public edge ID, not a theme paint ordinal.
    pub first_dom_ordinal: u32,
}

impl IndexedFlowEdge {
    pub const fn compatibility_stroke(&self) -> &'static str {
        if matches!(self.visibility, FlowEdgeVisibility::Invisible) {
            return "invisible";
        }
        match self.stroke_kind {
            FlowEdgeStroke::Normal => "normal",
            FlowEdgeStroke::Dotted => "dotted",
            FlowEdgeStroke::Thick => "thick",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct IndexedFlowEdgeDefaults {
    pub interpolate: Option<TextRef>,
    pub style: Vec<TextRef>,
}

#[derive(Debug, Clone)]
pub struct IndexedFlowSubgraph {
    pub declaration_ordinal: SubgraphId,
    pub id: TextRef,
    pub title: TextRef,
    pub dir: Option<TextRef>,
    pub has_explicit_dir: bool,
    pub label_type: Option<FlowLabelKind>,
    pub label_sources: IndexedFlowLabelSources,
    pub classes: Vec<TextRef>,
    pub styles: Vec<TextRef>,
    pub nodes: Vec<TextRef>,
    /// Opaque authored YAML metadata. Projected graph fields and labels use `TextRef`.
    pub metadata: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default)]
pub struct IndexedFlowSubgraphVertexStyle {
    pub classes: Vec<TextRef>,
    pub styles: Vec<TextRef>,
}

#[derive(Debug, Clone)]
pub struct IndexedFlowDroppedSubgraphMember {
    pub node: TextRef,
    pub kept_by: TextRef,
    pub dropped_from: TextRef,
}

#[derive(Debug, Clone, Copy)]
pub struct IndexedFlowWarningFact {
    pub rule_id: TextRef,
    pub message: TextRef,
    pub span: Option<SourceSpan>,
    pub fix_span: Option<SourceSpan>,
}

/// Dense parser-owned Flowchart facts. Only the compatibility projection materializes strings
/// for names, fields, and generated edge IDs.
#[derive(Debug, Clone)]
pub struct IndexedFlowchart {
    pub text: TextArena,
    pub keyword: TextRef,
    pub direction: Option<TextRef>,
    pub acc_title: Option<TextRef>,
    pub acc_descr: Option<TextRef>,
    pub class_defs: Vec<(TextRef, Vec<TextRef>)>,
    pub edge_defaults: Option<IndexedFlowEdgeDefaults>,
    pub nodes: Vec<IndexedFlowNode>,
    pub edges: Vec<IndexedFlowEdge>,
    pub subgraphs: Vec<IndexedFlowSubgraph>,
    /// Name-only slots for edge endpoints whose IDs did not become FlowDB vertices.
    pub dangling_endpoints: Vec<TextRef>,
    /// Every real vertex call, with repetitions preserved for Dagre replay.
    pub vertex_calls: Vec<NodeId>,
    pub subgraph_vertex_styles: Vec<(SubgraphId, IndexedFlowSubgraphVertexStyle)>,
    pub dropped_subgraph_members: Vec<IndexedFlowDroppedSubgraphMember>,
    pub tooltips: Vec<(TextRef, TextRef)>,
    pub warning_facts: Vec<IndexedFlowWarningFact>,
    /// Admitted inline placements in canonical owner slots, without duplicate ID strings.
    pub grid_placements: Vec<(GridPlacementOwner, GridPlacementSpec)>,
    /// Completion-order calls can resolve to the same canonical declaration.
    pub subgraph_declaration_owners: Vec<SubgraphId>,
}

const MAX_GENERATED_BYTES: usize = if usize::BITS > 32 {
    u32::MAX as usize
} else {
    isize::MAX as usize
};

#[cold]
fn name_capacity_error(control: &OperationControl, requested: u64) -> OperationLedgerError {
    let policy = control.input_resource_policy();
    control.terminate_resource_overflow(
        InputResourceLimitId::MaxModelTextBytes.as_str(),
        OperationPhase::Semantic,
        InputResourceLimitPhase::Model.as_str(),
        requested,
        MAX_GENERATED_BYTES as u64,
        crate::OperationResourceProvenance::new(
            crate::OperationResourceDomain::Input,
            policy.map(|policy| policy.profile()),
            policy
                .into_iter()
                .flat_map(|policy| policy.explicit_overrides())
                .map(|(id, value)| crate::OperationResourceOverride {
                    id: id.as_str(),
                    value: value as u64,
                }),
        ),
    )
}

impl IndexedFlowchart {
    pub fn new(text: TextArena, keyword: TextRef) -> Self {
        Self {
            text,
            keyword,
            direction: None,
            acc_title: None,
            acc_descr: None,
            class_defs: Vec::new(),
            edge_defaults: None,
            nodes: Vec::new(),
            edges: Vec::new(),
            subgraphs: Vec::new(),
            dangling_endpoints: Vec::new(),
            vertex_calls: Vec::new(),
            subgraph_vertex_styles: Vec::new(),
            dropped_subgraph_members: Vec::new(),
            tooltips: Vec::new(),
            warning_facts: Vec::new(),
            grid_placements: Vec::new(),
            subgraph_declaration_owners: Vec::new(),
        }
    }

    /// Resolves both dense vertex slots and endpoints without a vertex declaration.
    pub fn node_name(&self, id: NodeId) -> &str {
        let slot = id.0 as usize;
        self.text.get(if slot < self.nodes.len() {
            self.nodes[slot].id
        } else {
            self.dangling_endpoints[slot - self.nodes.len()]
        })
    }

    /// Returns the exact public ID without allocating its generated spelling.
    pub fn edge_name(&self, edge: &IndexedFlowEdge) -> FlowchartEdgeName<'_> {
        match edge.id {
            IndexedFlowEdgeName::Authored(id) => FlowchartEdgeName::Borrowed(self.text.get(id)),
            IndexedFlowEdgeName::Generated(suffix) => FlowchartEdgeName::Generated {
                from: self.node_name(edge.from),
                to: self.node_name(edge.to),
                suffix,
            },
        }
    }

    /// Admit generated names before allocating their shared, u32-addressed arena.
    /// A short input can repeat a long endpoint many times.
    fn generated_name_bytes(
        &self,
        control: &OperationControl,
    ) -> Result<usize, OperationLedgerError> {
        let mut bytes = 0usize;
        for edge in &self.edges {
            control.terminal_checkpoint_at(OperationPhase::Semantic)?;
            if let FlowchartEdgeName::Generated { from, to, suffix } = self.edge_name(edge) {
                let digits = suffix.checked_ilog10().unwrap_or(0) as usize + 1;
                bytes = bytes
                    .checked_add(from.len())
                    .and_then(|n| n.checked_add(to.len()))
                    .and_then(|n| n.checked_add(4 + digits))
                    .ok_or_else(|| name_capacity_error(control, u64::MAX))?;
            }
        }
        let items = self
            .nodes
            .len()
            .checked_add(self.edges.len())
            .and_then(|n| n.checked_add(self.subgraphs.len()));
        crate::operation::ModelMaterializationBudget::new(control).charge(
            control,
            items,
            Some(bytes),
        )?;
        if bytes > MAX_GENERATED_BYTES {
            return Err(name_capacity_error(control, bytes as u64));
        }
        Ok(bytes)
    }

    /// Freeze dense endpoints and source spans for the graphical consumers.
    pub fn into_render_graph(
        self,
        control: &OperationControl,
    ) -> Result<super::render_graph::RenderGraph, OperationLedgerError> {
        use super::render_graph::{RenderEdge, RenderGraph, RenderNode, RenderText};
        use std::fmt::Write;
        let bytes = self.generated_name_bytes(control)?;
        let mut generated = String::new();
        let mut ids = Vec::new();
        generated
            .try_reserve_exact(bytes)
            .map_err(|_| name_capacity_error(control, bytes as u64))?;
        ids.try_reserve_exact(self.edges.len())
            .map_err(|_| name_capacity_error(control, bytes as u64))?;
        for edge in &self.edges {
            control.terminal_checkpoint_at(OperationPhase::Semantic)?;
            ids.push(match edge.id {
                IndexedFlowEdgeName::Authored(id) => id,
                IndexedFlowEdgeName::Generated(_) => {
                    let start = generated.len();
                    write!(generated, "{}", self.edge_name(edge))
                        .map_err(|_| name_capacity_error(control, bytes as u64))?;
                    TextRef::try_new(start, &generated[start..], true)
                        .ok_or_else(|| name_capacity_error(control, generated.len() as u64))?
                }
            });
        }
        let generated = Arc::new(TextArena {
            source: Arc::from(""),
            transformed: generated,
        });
        let mut label_sources = FlowchartRenderLabelSources::default();
        let (subgraphs, subgraph_vertex_styles) = self.project_subgraphs(&mut label_sources);
        let text = Arc::new(self.text);
        let span = |id| RenderText::Span(Arc::clone(&text), id);
        let labels = |labels: &mut FlowchartRenderLabelSources,
                      owner: FlowchartLabelSourceOwner<'_>,
                      sources: IndexedFlowLabelSources| {
            if let Some(id) = sources.render {
                labels.insert_text(owner, span(id), false);
            }
            if let Some(id) = sources.svg {
                labels.insert_text(owner, span(id), true);
            }
        };
        let name = |id: NodeId| {
            let i = id.0 as usize;
            span(if i < self.nodes.len() {
                self.nodes[i].id
            } else {
                self.dangling_endpoints[i - self.nodes.len()]
            })
        };
        let kind = |k: FlowLabelKind| RenderText::Static(k.as_str());
        let nodes = self
            .nodes
            .iter()
            .map(|n| {
                let id = text.get(n.id);
                if let Some(pin) = n.pin {
                    label_sources.insert_node_pin(id.to_owned(), pin);
                }
                labels(
                    &mut label_sources,
                    FlowchartLabelSourceOwner::Node(id),
                    n.label_sources,
                );
                let (link, link_target, have_callback) = n.link.references();
                RenderNode {
                    id: span(n.id),
                    provenance: n.provenance,
                    label: n.label.map(span),
                    label_type: n.label_type.map(kind),
                    layout_shape: n.layout_shape.map(span),
                    shape: n.shape.map(span),
                    icon: n.icon.map(span),
                    form: n.form.map(span),
                    pos: n.pos.map(span),
                    img: n.img.map(span),
                    constraint: n.constraint.map(span),
                    asset_width: n.asset_width,
                    asset_height: n.asset_height,
                    classes: text.owned_list(&n.classes),
                    styles: text.owned_list(&n.styles),
                    link: link.map(span),
                    link_target: link_target.map(span),
                    have_callback,
                }
            })
            .collect();
        let edges = self
            .edges
            .iter()
            .zip(ids)
            .map(|(e, id)| {
                labels(
                    &mut label_sources,
                    FlowchartLabelSourceOwner::Edge(e.semantic_edge_ordinal.0 as usize),
                    e.label_sources,
                );
                let authored = matches!(e.id, IndexedFlowEdgeName::Authored(_));
                RenderEdge {
                    id: if authored {
                        span(id)
                    } else {
                        RenderText::Span(Arc::clone(&generated), id)
                    },
                    from: name(e.from),
                    to: name(e.to),
                    label: e.label.map(span),
                    label_type: e.label_type.map(kind),
                    edge_type: e.edge_type.map(span),
                    arrow: span(e.arrow),
                    start_marker: e.start_marker,
                    end_marker: e.end_marker,
                    is_user_defined_id: authored,
                    stroke: Some(RenderText::Static(e.compatibility_stroke())),
                    stroke_kind: e.stroke_kind,
                    visibility: e.visibility,
                    interpolate: e.interpolate.map(span),
                    classes: text.owned_list(&e.classes),
                    style: text.owned_list(&e.style),
                    animate: e.animate,
                    animation: e.animation.map(span),
                    step: e.step,
                    length: e.length,
                }
            })
            .collect();
        Ok(RenderGraph {
            node_index: Default::default(),
            indexed_endpoints: Some(self.edges.iter().map(|e| [e.from.0, e.to.0]).collect()),
            keyword: text.owned(self.keyword),
            acc_descr: text.owned_optional(self.acc_descr),
            acc_title: text.owned_optional(self.acc_title),
            class_defs: self
                .class_defs
                .iter()
                .map(|(id, styles)| (text.owned(*id), text.owned_list(styles)))
                .collect(),
            direction: text.owned_optional(self.direction),
            edge_defaults: self
                .edge_defaults
                .as_ref()
                .map(|defaults| FlowEdgeDefaults {
                    interpolate: text.owned_optional(defaults.interpolate),
                    style: text.owned_list(&defaults.style),
                }),
            vertex_calls: self.vertex_calls.iter().map(|&id| name(id)).collect(),
            nodes,
            edges,
            subgraphs,
            label_sources,
            dropped_subgraph_members: self
                .dropped_subgraph_members
                .iter()
                .map(|member| FlowDroppedSubgraphMember {
                    node: text.owned(member.node),
                    kept_by: text.owned(member.kept_by),
                    dropped_from: text.owned(member.dropped_from),
                })
                .collect(),
            subgraph_vertex_styles,
            tooltips: self
                .tooltips
                .iter()
                .map(|&(id, value)| (text.owned(id), text.owned(value)))
                .collect(),
            warning_facts: self
                .warning_facts
                .iter()
                .map(|fact| DiagramWarningFact {
                    rule_id: text.owned(fact.rule_id),
                    message: text.owned(fact.message),
                    span: fact.span,
                    fix_span: fact.fix_span,
                })
                .collect(),
        })
    }

    pub fn to_flowchart_model(&self) -> FlowchartModel {
        let text = &self.text;
        let mut label_sources = FlowchartRenderLabelSources::default();
        let nodes = self
            .nodes
            .iter()
            .map(|node| {
                let id = text.get(node.id);
                if let Some(pin) = node.pin {
                    label_sources.insert_node_pin(id.to_owned(), pin);
                }
                self.project_label_sources(
                    FlowchartLabelSourceOwner::Node(id),
                    node.label_sources,
                    &mut label_sources,
                );
                let (link, link_target, have_callback) = node.link.resolve(text);
                FlowNode {
                    id: id.to_owned(),
                    provenance: node.provenance,
                    label: text.owned_optional(node.label),
                    label_type: project_label_kind(node.label_type),
                    layout_shape: text.owned_optional(node.layout_shape),
                    shape: text.owned_optional(node.shape),
                    icon: text.owned_optional(node.icon),
                    form: text.owned_optional(node.form),
                    pos: text.owned_optional(node.pos),
                    img: text.owned_optional(node.img),
                    constraint: text.owned_optional(node.constraint),
                    asset_width: node.asset_width,
                    asset_height: node.asset_height,
                    classes: text.owned_list(&node.classes),
                    styles: text.owned_list(&node.styles),
                    link: link.map(str::to_owned),
                    link_target: link_target.map(str::to_owned),
                    have_callback,
                }
            })
            .collect();
        let edges = self
            .edges
            .iter()
            .map(|edge| {
                self.project_label_sources(
                    FlowchartLabelSourceOwner::Edge(edge.semantic_edge_ordinal.0 as usize),
                    edge.label_sources,
                    &mut label_sources,
                );
                FlowEdge {
                    id: self.edge_name(edge).into_owned(),
                    from: self.node_name(edge.from).to_owned(),
                    to: self.node_name(edge.to).to_owned(),
                    label: text.owned_optional(edge.label),
                    label_type: project_label_kind(edge.label_type),
                    edge_type: text.owned_optional(edge.edge_type),
                    arrow: text.owned(edge.arrow),
                    start_marker: edge.start_marker,
                    end_marker: edge.end_marker,
                    is_user_defined_id: matches!(edge.id, IndexedFlowEdgeName::Authored(_)),
                    stroke: Some(edge.compatibility_stroke().to_owned()),
                    stroke_kind: edge.stroke_kind,
                    visibility: edge.visibility,
                    interpolate: text.owned_optional(edge.interpolate),
                    classes: text.owned_list(&edge.classes),
                    style: text.owned_list(&edge.style),
                    animate: edge.animate,
                    animation: text.owned_optional(edge.animation),
                    step: edge.step,
                    length: edge.length,
                }
            })
            .collect();
        let (subgraphs, subgraph_vertex_styles) = self.project_subgraphs(&mut label_sources);
        FlowchartModel {
            keyword: text.owned(self.keyword),
            acc_descr: text.owned_optional(self.acc_descr),
            acc_title: text.owned_optional(self.acc_title),
            class_defs: self
                .class_defs
                .iter()
                .map(|(id, styles)| (text.owned(*id), text.owned_list(styles)))
                .collect(),
            direction: text.owned_optional(self.direction),
            edge_defaults: self
                .edge_defaults
                .as_ref()
                .map(|defaults| FlowEdgeDefaults {
                    interpolate: text.owned_optional(defaults.interpolate),
                    style: text.owned_list(&defaults.style),
                }),
            vertex_calls: self
                .vertex_calls
                .iter()
                .map(|&id| self.node_name(id).to_owned())
                .collect(),
            nodes,
            edges,
            subgraphs,
            label_sources,
            dropped_subgraph_members: self
                .dropped_subgraph_members
                .iter()
                .map(|member| FlowDroppedSubgraphMember {
                    node: text.owned(member.node),
                    kept_by: text.owned(member.kept_by),
                    dropped_from: text.owned(member.dropped_from),
                })
                .collect(),
            subgraph_vertex_styles,
            tooltips: self
                .tooltips
                .iter()
                .map(|&(id, value)| (text.owned(id), text.owned(value)))
                .collect(),
            warning_facts: self
                .warning_facts
                .iter()
                .map(|fact| DiagramWarningFact {
                    rule_id: text.owned(fact.rule_id),
                    message: text.owned(fact.message),
                    span: fact.span,
                    fix_span: fact.fix_span,
                })
                .collect(),
        }
    }

    fn project_subgraphs(
        &self,
        label_sources: &mut FlowchartRenderLabelSources,
    ) -> (Vec<FlowSubgraph>, FlowchartSubgraphStyles) {
        let text = &self.text;
        let subgraphs = self
            .subgraphs
            .iter()
            .map(|group| {
                let id = text.get(group.id);
                self.project_label_sources(
                    FlowchartLabelSourceOwner::Subgraph(group.declaration_ordinal.0 as usize, id),
                    group.label_sources,
                    label_sources,
                );
                FlowSubgraph {
                    id: id.to_owned(),
                    title: text.owned(group.title),
                    dir: text.owned_optional(group.dir),
                    has_explicit_dir: group.has_explicit_dir,
                    label_type: project_label_kind(group.label_type),
                    classes: text.owned_list(&group.classes),
                    styles: text.owned_list(&group.styles),
                    nodes: text.owned_list(&group.nodes),
                    metadata: group.metadata.clone(),
                }
            })
            .collect();
        let mut subgraph_vertex_styles = FlowchartSubgraphStyles::default();
        for (ordinal, style) in &self.subgraph_vertex_styles {
            let ordinal = ordinal.0 as usize;
            subgraph_vertex_styles.insert(
                text.owned(self.subgraphs[ordinal].id),
                ordinal,
                FlowSubgraphVertexStyle {
                    classes: text.owned_list(&style.classes),
                    styles: text.owned_list(&style.styles),
                },
            );
        }

        (subgraphs, subgraph_vertex_styles)
    }

    fn project_label_sources(
        &self,
        owner: FlowchartLabelSourceOwner<'_>,
        sources: IndexedFlowLabelSources,
        labels: &mut FlowchartRenderLabelSources,
    ) {
        if let Some(source) = self.text.owned_optional(sources.render) {
            match owner {
                FlowchartLabelSourceOwner::Node(id) => labels.insert_node(id.to_owned(), source),
                FlowchartLabelSourceOwner::Edge(ordinal) => labels.insert_edge(ordinal, source),
                FlowchartLabelSourceOwner::Subgraph(ordinal, id) => {
                    labels.insert_subgraph(id.to_owned(), ordinal, Some(source));
                }
            }
        }
        if let Some(source) = self.text.owned_optional(sources.svg) {
            labels.insert_svg_text(owner, source);
        }
    }
}

fn project_label_kind(kind: Option<FlowLabelKind>) -> Option<String> {
    kind.map(|kind| kind.as_str().to_owned())
}

#[cfg(test)]
#[path = "indexed_tests.rs"]
mod tests;
