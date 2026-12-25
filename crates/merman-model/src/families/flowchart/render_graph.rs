//! Immutable rows shared by indexed presentations and caller-authored models.
//!
//! Text spans own a handle to their arena so a prepared diagram can outlive the
//! parser without self-references. The optional endpoint column is available
//! only for parser rows, whose node IDs are unique by construction. Authored
//! models keep the adapters' normal duplicate and missing endpoint checks.
use super::*;
use std::ops::Deref;

/// A source span, a fixed semantic spelling, or text supplied by an adapter.
#[derive(Clone)]
pub enum RenderText {
    Span(Arc<TextArena>, TextRef),
    Static(&'static str),
    // A String capacity word would also enlarge every optional span.
    Owned(Box<str>),
}
impl std::fmt::Debug for RenderText {
    #[inline]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.as_str(), f)
    }
}
impl RenderText {
    #[inline]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Span(text, reference) => text.get(*reference),
            Self::Static(value) => value,
            Self::Owned(value) => value,
        }
    }
}
impl From<String> for RenderText {
    fn from(s: String) -> Self {
        Self::Owned(s.into_boxed_str())
    }
}
impl From<&str> for RenderText {
    fn from(s: &str) -> Self {
        Self::Owned(s.into())
    }
}
impl Deref for RenderText {
    type Target = str;
    #[inline]
    fn deref(&self) -> &str {
        self.as_str()
    }
}
impl AsRef<str> for RenderText {
    #[inline]
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}
impl std::borrow::Borrow<str> for RenderText {
    #[inline]
    fn borrow(&self) -> &str {
        self.as_str()
    }
}
impl std::fmt::Display for RenderText {
    #[inline]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_str().fmt(f)
    }
}
impl<T: AsRef<str> + ?Sized> PartialEq<T> for RenderText {
    #[inline]
    fn eq(&self, other: &T) -> bool {
        self.as_str() == other.as_ref()
    }
}
impl PartialEq<RenderText> for &str {
    #[inline]
    fn eq(&self, other: &RenderText) -> bool {
        *self == other.as_str()
    }
}
impl Eq for RenderText {}
impl std::hash::Hash for RenderText {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_str().hash(state)
    }
}
impl Serialize for RenderText {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RenderNode {
    pub id: RenderText,
    #[serde(default, skip_serializing_if = "FlowNodeProvenance::is_authored")]
    pub provenance: FlowNodeProvenance,
    pub label: Option<RenderText>,
    #[serde(default, rename = "labelType")]
    pub label_type: Option<RenderText>,
    #[serde(rename = "layoutShape")]
    pub layout_shape: Option<RenderText>,
    #[serde(default)]
    pub shape: Option<RenderText>,
    #[serde(default)]
    pub icon: Option<RenderText>,
    #[serde(default)]
    pub form: Option<RenderText>,
    #[serde(default)]
    pub pos: Option<RenderText>,
    #[serde(default)]
    pub img: Option<RenderText>,
    #[serde(default)]
    pub constraint: Option<RenderText>,
    #[serde(default, rename = "assetWidth")]
    pub asset_width: Option<f64>,
    #[serde(default, rename = "assetHeight")]
    pub asset_height: Option<f64>,
    #[serde(default)]
    pub classes: Vec<String>,
    #[serde(default)]
    pub styles: Vec<String>,
    #[serde(default)]
    pub link: Option<RenderText>,
    #[serde(default, rename = "linkTarget")]
    pub link_target: Option<RenderText>,
    #[serde(default, rename = "haveCallback")]
    pub have_callback: bool,
}
impl From<FlowNode> for RenderNode {
    fn from(value: FlowNode) -> Self {
        Self {
            id: Into::into(value.id),
            provenance: value.provenance,
            label: value.label.map(Into::into),
            label_type: value.label_type.map(Into::into),
            layout_shape: value.layout_shape.map(Into::into),
            shape: value.shape.map(Into::into),
            icon: value.icon.map(Into::into),
            form: value.form.map(Into::into),
            pos: value.pos.map(Into::into),
            img: value.img.map(Into::into),
            constraint: value.constraint.map(Into::into),
            asset_width: value.asset_width,
            asset_height: value.asset_height,
            classes: value.classes,
            styles: value.styles,
            link: value.link.map(Into::into),
            link_target: value.link_target.map(Into::into),
            have_callback: value.have_callback,
        }
    }
}
impl From<RenderNode> for FlowNode {
    fn from(value: RenderNode) -> Self {
        Self {
            id: String::from(value.id),
            provenance: value.provenance,
            label: value.label.map(String::from),
            label_type: value.label_type.map(String::from),
            layout_shape: value.layout_shape.map(String::from),
            shape: value.shape.map(String::from),
            icon: value.icon.map(String::from),
            form: value.form.map(String::from),
            pos: value.pos.map(String::from),
            img: value.img.map(String::from),
            constraint: value.constraint.map(String::from),
            asset_width: value.asset_width,
            asset_height: value.asset_height,
            classes: value.classes,
            styles: value.styles,
            link: value.link.map(String::from),
            link_target: value.link_target.map(String::from),
            have_callback: value.have_callback,
        }
    }
}
impl<'de> Deserialize<'de> for RenderNode {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        FlowNode::deserialize(d).map(Into::into)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RenderEdge {
    pub id: RenderText,
    pub from: RenderText,
    pub to: RenderText,
    pub label: Option<RenderText>,
    #[serde(default, rename = "labelType")]
    pub label_type: Option<RenderText>,
    #[serde(default, rename = "type")]
    pub edge_type: Option<RenderText>,
    #[serde(default)]
    pub arrow: RenderText,
    #[serde(default, rename = "startMarker")]
    pub start_marker: FlowEdgeMarker,
    #[serde(default, rename = "endMarker")]
    pub end_marker: FlowEdgeMarker,
    #[serde(default, rename = "isUserDefinedId")]
    pub is_user_defined_id: bool,
    #[serde(default)]
    pub stroke: Option<RenderText>,
    #[serde(default, rename = "strokeKind")]
    pub stroke_kind: FlowEdgeStroke,
    #[serde(default)]
    pub visibility: FlowEdgeVisibility,
    #[serde(default)]
    pub interpolate: Option<RenderText>,
    #[serde(default)]
    pub classes: Vec<String>,
    #[serde(default)]
    pub style: Vec<String>,
    #[serde(default)]
    pub animate: Option<bool>,
    #[serde(default)]
    pub animation: Option<RenderText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    pub length: usize,
}
impl From<FlowEdge> for RenderEdge {
    fn from(value: FlowEdge) -> Self {
        Self {
            id: Into::into(value.id),
            from: Into::into(value.from),
            to: Into::into(value.to),
            label: value.label.map(Into::into),
            label_type: value.label_type.map(Into::into),
            edge_type: value.edge_type.map(Into::into),
            arrow: Into::into(value.arrow),
            start_marker: value.start_marker,
            end_marker: value.end_marker,
            is_user_defined_id: value.is_user_defined_id,
            stroke: value.stroke.map(Into::into),
            stroke_kind: value.stroke_kind,
            visibility: value.visibility,
            interpolate: value.interpolate.map(Into::into),
            classes: value.classes,
            style: value.style,
            animate: value.animate,
            animation: value.animation.map(Into::into),
            step: value.step,
            length: value.length,
        }
    }
}
impl From<RenderEdge> for FlowEdge {
    fn from(value: RenderEdge) -> Self {
        Self {
            id: String::from(value.id),
            from: String::from(value.from),
            to: String::from(value.to),
            label: value.label.map(String::from),
            label_type: value.label_type.map(String::from),
            edge_type: value.edge_type.map(String::from),
            arrow: String::from(value.arrow),
            start_marker: value.start_marker,
            end_marker: value.end_marker,
            is_user_defined_id: value.is_user_defined_id,
            stroke: value.stroke.map(String::from),
            stroke_kind: value.stroke_kind,
            visibility: value.visibility,
            interpolate: value.interpolate.map(String::from),
            classes: value.classes,
            style: value.style,
            animate: value.animate,
            animation: value.animation.map(String::from),
            step: value.step,
            length: value.length,
        }
    }
}
impl<'de> Deserialize<'de> for RenderEdge {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        FlowEdge::deserialize(d).map(Into::into)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RenderGraph {
    #[serde(default)]
    pub keyword: String,
    #[serde(default, rename = "accDescr")]
    pub acc_descr: Option<String>,
    #[serde(default, rename = "accTitle")]
    pub acc_title: Option<String>,
    #[serde(default, rename = "classDefs")]
    pub class_defs: IndexMap<String, Vec<String>>,
    #[serde(default)]
    pub direction: Option<String>,
    #[serde(default, rename = "edgeDefaults")]
    pub edge_defaults: Option<FlowEdgeDefaults>,
    #[serde(default, rename = "vertexCalls")]
    pub vertex_calls: Vec<RenderText>,
    pub nodes: Vec<RenderNode>,
    pub edges: Vec<RenderEdge>,
    #[serde(default)]
    pub subgraphs: Vec<FlowSubgraph>,
    #[serde(skip)]
    pub label_sources: FlowchartRenderLabelSources,
    #[serde(
        default,
        rename = "droppedSubGraphMembers",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub dropped_subgraph_members: Vec<FlowDroppedSubgraphMember>,
    #[serde(skip)]
    pub subgraph_vertex_styles: FlowchartSubgraphStyles,
    #[serde(default)]
    pub tooltips: FxHashMap<String, String>,
    #[serde(
        default,
        rename = "warningFacts",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub warning_facts: Vec<DiagramWarningFact>,
    #[serde(skip)]
    pub(crate) indexed_endpoints: Option<Vec<[u32; 2]>>,
    #[serde(skip)]
    pub(crate) node_index: ValidatedIndex,
}
impl From<FlowchartModel> for RenderGraph {
    fn from(value: FlowchartModel) -> Self {
        Self {
            keyword: value.keyword,
            acc_descr: value.acc_descr,
            acc_title: value.acc_title,
            class_defs: value.class_defs,
            direction: value.direction,
            edge_defaults: value.edge_defaults,
            vertex_calls: value.vertex_calls.into_iter().map(Into::into).collect(),
            nodes: value.nodes.into_iter().map(Into::into).collect(),
            edges: value.edges.into_iter().map(Into::into).collect(),
            subgraphs: value.subgraphs,
            label_sources: value.label_sources,
            dropped_subgraph_members: value.dropped_subgraph_members,
            subgraph_vertex_styles: value.subgraph_vertex_styles,
            tooltips: value.tooltips,
            warning_facts: value.warning_facts,
            indexed_endpoints: None,
            node_index: Default::default(),
        }
    }
}
impl From<RenderGraph> for FlowchartModel {
    fn from(value: RenderGraph) -> Self {
        Self {
            keyword: value.keyword,
            acc_descr: value.acc_descr,
            acc_title: value.acc_title,
            class_defs: value.class_defs,
            direction: value.direction,
            edge_defaults: value.edge_defaults,
            vertex_calls: value.vertex_calls.into_iter().map(String::from).collect(),
            nodes: value.nodes.into_iter().map(Into::into).collect(),
            edges: value.edges.into_iter().map(Into::into).collect(),
            subgraphs: value.subgraphs,
            label_sources: value.label_sources,
            dropped_subgraph_members: value.dropped_subgraph_members,
            subgraph_vertex_styles: value.subgraph_vertex_styles,
            tooltips: value.tooltips,
            warning_facts: value.warning_facts,
        }
    }
}
impl<'de> Deserialize<'de> for RenderGraph {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        FlowchartModel::deserialize(d).map(Into::into)
    }
}
impl From<RenderText> for String {
    fn from(value: RenderText) -> String {
        match value {
            RenderText::Owned(s) => s.into_string(),
            other => other.as_str().to_owned(),
        }
    }
}
impl RenderNode {
    #[inline]
    pub fn is_subgraph_anchor(&self) -> bool {
        matches!(self.provenance, FlowNodeProvenance::SubgraphAnchor)
    }
}
impl RenderEdge {
    #[inline]
    pub fn is_valid_step(step: f64) -> bool {
        FlowEdge::is_valid_step(step)
    }
}
impl RenderGraph {
    #[inline]
    pub fn step_count(&self) -> f64 {
        self.edges
            .iter()
            .filter_map(|e| e.step)
            .filter(|v| FlowEdge::is_valid_step(*v))
            .fold(0.0, f64::max)
    }
}

/// A clone has mutable rows again. Only freezing can re-enable numeric lookups.
#[derive(Debug, Default)]
pub(crate) struct ValidatedIndex(Option<RenderNodeIndex>);

impl Clone for ValidatedIndex {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// Lookup shared by node painting and document ID emission. The DOM ordinal is
/// the first vertex call, including repeats of previously registered vertices.
#[derive(Debug, Clone)]
pub struct RenderNodeIndex(FxHashMap<RenderText, NodeSlot>);

#[derive(Debug, Clone, Copy)]
struct NodeSlot {
    position: usize,
    first_call: Option<usize>,
}

impl RenderNodeIndex {
    #[inline]
    pub fn dom_ordinal(&self, id: &str) -> Option<&usize> {
        self.0.get(id)?.first_call.as_ref()
    }
}

impl RenderGraph {
    /// Mutable adapter rows can be reordered or extended before freezing.
    /// Retain dense routing only when every endpoint still names its exact slot.
    #[cfg(feature = "presentation-data")]
    pub(crate) fn validate_indices(
        &mut self,
        control: &crate::OperationControl,
    ) -> crate::OperationControlResult<()> {
        self.node_index.0 = None;
        let Some(pairs) = self.indexed_endpoints.take() else {
            return Ok(());
        };
        if pairs.len() != self.edges.len() {
            return Ok(());
        }
        for (edge, &[from, to]) in self.edges.iter().zip(&pairs) {
            control.checkpoint()?;
            if !self
                .nodes
                .get(from as usize)
                .is_some_and(|node| node.id == edge.from)
                || !self
                    .nodes
                    .get(to as usize)
                    .is_some_and(|node| node.id == edge.to)
            {
                return Ok(());
            }
        }
        let mut nodes = FxHashMap::with_capacity_and_hasher(self.nodes.len(), Default::default());
        for (position, node) in self.nodes.iter().enumerate() {
            control.checkpoint()?;
            if nodes
                .insert(
                    node.id.clone(),
                    NodeSlot {
                        position,
                        first_call: None,
                    },
                )
                .is_some()
            {
                return Ok(());
            }
        }
        for (ordinal, id) in self.vertex_calls.iter().enumerate() {
            control.checkpoint()?;
            let Some(node) = nodes.get_mut(id.as_str()) else {
                return Ok(());
            };
            node.first_call.get_or_insert(ordinal);
        }
        self.node_index.0 = Some(RenderNodeIndex(nodes));
        self.indexed_endpoints = Some(pairs);
        Ok(())
    }

    #[inline]
    pub fn indexed_endpoints(&self) -> Option<&[[u32; 2]]> {
        self.node_index.0.as_ref()?;
        self.indexed_endpoints
            .as_deref()
            .filter(|pairs| pairs.len() == self.edges.len())
    }

    #[inline]
    pub fn indexed_node(&self, id: &str) -> Option<&RenderNode> {
        let slot = self.node_index.0.as_ref()?.0.get(id)?;
        self.nodes.get(slot.position)
    }

    #[inline]
    pub fn indexed_node_position(&self, id: &str) -> Option<usize> {
        Some(self.node_index.0.as_ref()?.0.get(id)?.position)
    }

    #[inline]
    pub fn dom_index(&self) -> Option<&RenderNodeIndex> {
        if self.vertex_calls.is_empty() {
            return None;
        }
        self.node_index.0.as_ref()
    }
}
