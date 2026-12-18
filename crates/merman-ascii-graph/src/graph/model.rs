use super::label::{GraphNodeLabelPlan, PreparedGraphNodeText};
use crate::color::AsciiRgb;
use crate::error::{AsciiError, Result};
use crate::resource::AsciiResourceLimitPhase;
use crate::safe_text::LabelBreakPolicy;
use std::num::NonZeroUsize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GraphDirection {
    LeftRight,
    RightLeft,
    TopDown,
    BottomTop,
}

impl GraphDirection {
    pub(crate) fn canonical(self) -> Self {
        match self {
            Self::RightLeft => Self::LeftRight,
            Self::BottomTop => Self::TopDown,
            direction => direction,
        }
    }

    /// Converts an authored local direction into the coordinate space before the root output
    /// mirror is applied.
    pub(crate) const fn before_root_output_transform(self, root: Self) -> Self {
        match root {
            Self::RightLeft => match self {
                Self::LeftRight => Self::RightLeft,
                Self::RightLeft => Self::LeftRight,
                direction => direction,
            },
            Self::BottomTop => match self {
                Self::TopDown => Self::BottomTop,
                Self::BottomTop => Self::TopDown,
                direction => direction,
            },
            Self::LeftRight | Self::TopDown => self,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GraphRootPolicy {
    DeclaredFirst,
    IncomingEdges,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AsciiGraph {
    pub(super) diagram_type: &'static str,
    pub(super) direction: GraphDirection,
    pub(super) root_policy: GraphRootPolicy,
    node_label_policy: GraphNodeLabelPolicy,
    pub(super) nodes: Vec<AsciiGraphNode>,
    pub(super) edges: Vec<AsciiGraphEdge>,
    pub(super) groups: Vec<AsciiGraphGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AsciiGraphNode {
    pub(super) id: String,
    text: GraphNodeText,
    pub(super) shape: GraphNodeShape,
    pub(super) style: GraphNodeStyle,
    pub(super) semantics: GraphNodeSemantics,
}

#[derive(Debug, Clone)]
enum GraphNodeText {
    Unprepared {
        label: String,
        compartments: Option<GraphNodeCompartments>,
    },
    Prepared(PreparedGraphNodeText),
}

impl PartialEq for GraphNodeText {
    fn eq(&self, other: &Self) -> bool {
        self.label() == other.label() && self.compartments() == other.compartments()
    }
}

impl Eq for GraphNodeText {}

impl GraphNodeText {
    fn label(&self) -> &str {
        match self {
            Self::Unprepared { label, .. } => label,
            Self::Prepared(text) => text.label(),
        }
    }

    fn compartments(&self) -> Option<&GraphNodeCompartments> {
        match self {
            Self::Unprepared { compartments, .. } => compartments.as_ref(),
            Self::Prepared(text) => text.compartments(),
        }
    }

    fn prepared_label_plan(&self) -> Option<&GraphNodeLabelPlan> {
        match self {
            Self::Unprepared { .. } => None,
            Self::Prepared(text) => Some(text.plan()),
        }
    }
}

impl AsciiGraphNode {
    pub(super) fn new(
        id: String,
        label: String,
        shape: GraphNodeShape,
        style: GraphNodeStyle,
        semantics: GraphNodeSemantics,
    ) -> Self {
        Self::new_with_compartments(id, label, None, shape, style, semantics)
    }

    pub(super) fn new_with_compartments(
        id: String,
        label: String,
        compartments: Option<GraphNodeCompartments>,
        shape: GraphNodeShape,
        style: GraphNodeStyle,
        semantics: GraphNodeSemantics,
    ) -> Self {
        Self {
            id,
            text: GraphNodeText::Unprepared {
                label,
                compartments,
            },
            shape,
            style,
            semantics,
        }
    }

    pub(super) fn new_with_prepared_text(
        id: String,
        text: PreparedGraphNodeText,
        shape: GraphNodeShape,
        style: GraphNodeStyle,
        semantics: GraphNodeSemantics,
    ) -> Self {
        Self {
            id,
            text: GraphNodeText::Prepared(text),
            shape,
            style,
            semantics,
        }
    }

    pub(super) fn label(&self) -> &str {
        self.text.label()
    }

    pub(super) fn compartments(&self) -> Option<&GraphNodeCompartments> {
        self.text.compartments()
    }

    pub(super) fn prepared_label_plan(&self) -> Option<&GraphNodeLabelPlan> {
        self.text.prepared_label_plan()
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct GraphNodeSemantics {
    pub(crate) side_constraint: Option<GraphNodeSideConstraint>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum GraphNodeLabelPolicy {
    #[default]
    Preserve,
    WrapAt(NonZeroUsize),
}

impl GraphNodeLabelPolicy {
    const fn wrap_width(self) -> Option<usize> {
        match self {
            Self::Preserve => None,
            Self::WrapAt(width) => Some(width.get()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GraphNodeCompartments {
    pub(super) title: String,
    pub(super) sections: Vec<String>,
}

impl GraphNodeCompartments {
    pub(super) fn new(title: String, sections: Vec<String>) -> Self {
        Self { title, sections }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GraphNodeSideConstraint {
    pub(super) anchor_id: String,
    pub(super) side: GraphNodeSide,
}

impl GraphNodeSideConstraint {
    pub(crate) fn new(anchor_id: impl Into<String>, side: GraphNodeSide) -> Self {
        Self {
            anchor_id: anchor_id.into(),
            side,
        }
    }

    pub(crate) fn anchor_id(&self) -> &str {
        &self.anchor_id
    }

    pub(crate) const fn side(&self) -> GraphNodeSide {
        self.side
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GraphNodeSide {
    Left,
    Right,
}

impl GraphNodeSide {
    pub(crate) const fn reversed(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GraphNodeStyle {
    pub(super) text: Option<AsciiRgb>,
    pub(super) border: Option<AsciiRgb>,
    pub(super) background: Option<AsciiRgb>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GraphNodeShape {
    Rect,
    StateWithTitle,
    Rounded,
    Circle,
    Stadium,
    DoubleCircle,
    Diamond,
    Subroutine,
    Cylinder,
    LeanRight,
    LeanLeft,
    ManualInput,
    Datastore,
    BowTie,
    Document,
    StackedDocument,
    LinedDocument,
    TaggedDocument,
    StackedRect,
    LinedRect,
    TaggedRect,
    PaperTape,
    Text,
    Hexagon,
    Asymmetric,
    Trapezoid,
    TrapezoidAlt,
    StateStart,
    StateEnd,
    ForkJoinHorizontal,
    ForkJoinVertical,
    Choice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AsciiGraphEdge {
    pub(super) id: Option<String>,
    pub(super) is_user_defined_id: bool,
    pub(super) from: String,
    pub(super) to: String,
    pub(super) label: Option<String>,
    /// Labels owned by `from` and `to`, even when layout mirrors the route.
    pub(super) start_label: Option<String>,
    pub(super) end_label: Option<String>,
    pub(super) label_break_policy: LabelBreakPolicy,
    pub(super) stroke: GraphEdgeStroke,
    pub(super) start_marker: GraphEdgeMarker,
    pub(super) end_marker: GraphEdgeMarker,
    pub(super) length: usize,
    pub(super) style: GraphEdgeStyle,
    pub(super) source_port: Option<GraphEndpointPort>,
    pub(super) target_port: Option<GraphEndpointPort>,
}

/// A hard authored endpoint constraint, independent of graph ranking or arrow ownership.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct GraphEndpointPort {
    pub(crate) side: GraphPortSide,
    /// For a group contact, retain the service whose center fixes the boundary intercept.
    pub(crate) anchor: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum GraphPortSide {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GraphEdgeAttrs {
    pub(crate) id: Option<String>,
    pub(crate) is_user_defined_id: bool,
    pub(crate) label: Option<String>,
    pub(crate) start_label: Option<String>,
    pub(crate) end_label: Option<String>,
    pub(crate) stroke: GraphEdgeStroke,
    pub(crate) start_marker: GraphEdgeMarker,
    pub(crate) end_marker: GraphEdgeMarker,
    pub(crate) length: usize,
    pub(crate) style: GraphEdgeStyle,
    pub(crate) source_port: Option<GraphEndpointPort>,
    pub(crate) target_port: Option<GraphEndpointPort>,
}

impl Default for GraphEdgeAttrs {
    fn default() -> Self {
        Self {
            id: None,
            is_user_defined_id: false,
            label: None,
            start_label: None,
            end_label: None,
            stroke: GraphEdgeStroke::Normal,
            start_marker: GraphEdgeMarker::Open,
            end_marker: GraphEdgeMarker::Point,
            length: 1,
            style: GraphEdgeStyle::default(),
            source_port: None,
            target_port: None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GraphEdgeStyle {
    pub(super) line: Option<AsciiRgb>,
    pub(super) arrow: Option<AsciiRgb>,
    pub(super) label: Option<AsciiRgb>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AsciiGraphGroup {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) title_break_policy: LabelBreakPolicy,
    pub(super) wrap_title: bool,
    pub(super) kind: GraphGroupKind,
    pub(super) direction: Option<GraphDirection>,
    pub(super) nodes: Vec<String>,
    pub(super) style: GraphGroupStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GraphGroupKind {
    Container,
    Divider,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GraphGroupStyle {
    pub(super) border_title: bool,
    pub(super) title: Option<AsciiRgb>,
    pub(super) border: Option<AsciiRgb>,
    pub(super) background: Option<AsciiRgb>,
}

impl GraphGroupStyle {
    pub(crate) fn with_border_title(self) -> Self {
        Self {
            border_title: true,
            ..self
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GraphEdgeStroke {
    Normal,
    Dotted,
    Thick,
    Invisible,
}

impl GraphEdgeStroke {
    pub(crate) const fn is_visible(self) -> bool {
        !matches!(self, Self::Invisible)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum GraphEdgeMarker {
    Open,
    Point,
    Circle,
    Cross,
    /// A one-row symbol with a private berth, selected by the physical direction toward the node.
    #[cfg_attr(
        not(any(test, feature = "diagram-class", feature = "diagram-er")),
        expect(dead_code, reason = "Reserved for relation projections")
    )]
    Terminal {
        ascii: &'static GraphMarkerGlyphs,
        unicode: &'static GraphMarkerGlyphs,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct GraphMarkerGlyphs {
    /// Glyphs for a marker pointing toward a node on the left.
    pub(crate) left: &'static str,
    /// Glyphs for a marker pointing toward a node on the right.
    pub(crate) right: &'static str,
    /// Glyphs centred across a vertical stem pointing up.
    pub(crate) up: &'static str,
    /// Glyphs centred across a vertical stem pointing down.
    pub(crate) down: &'static str,
}

impl GraphEdgeMarker {
    pub(super) const fn glyphs(self, unicode: bool) -> Option<&'static GraphMarkerGlyphs> {
        match self {
            Self::Terminal {
                ascii,
                unicode: glyphs,
            } => Some(if unicode { glyphs } else { ascii }),
            _ => None,
        }
    }
}

impl AsciiGraph {
    pub(crate) fn new(direction: GraphDirection) -> Self {
        Self::new_for_diagram("flowchart", direction)
    }

    pub(crate) fn new_for_diagram(diagram_type: &'static str, direction: GraphDirection) -> Self {
        Self {
            diagram_type,
            direction,
            root_policy: GraphRootPolicy::DeclaredFirst,
            node_label_policy: GraphNodeLabelPolicy::Preserve,
            nodes: Vec::new(),
            edges: Vec::new(),
            groups: Vec::new(),
        }
    }

    pub(crate) fn try_reserve_projection(
        &mut self,
        nodes: usize,
        edges: usize,
        groups: usize,
    ) -> Result<()> {
        self.nodes
            .try_reserve(nodes)
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
            })?;
        self.edges
            .try_reserve(edges)
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
            })?;
        self.groups
            .try_reserve(groups)
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
            })?;
        Ok(())
    }

    pub(crate) fn diagram_type(&self) -> &'static str {
        self.diagram_type
    }

    pub(crate) fn wrap_node_labels_at(&mut self, width: NonZeroUsize) {
        self.node_label_policy = GraphNodeLabelPolicy::WrapAt(width);
    }

    pub(super) const fn node_label_wrap_width(&self) -> Option<usize> {
        self.node_label_policy.wrap_width()
    }

    pub(crate) fn use_incoming_edge_roots(&mut self) {
        self.root_policy = GraphRootPolicy::IncomingEdges;
    }

    #[cfg(test)]
    pub(crate) fn add_node(&mut self, id: impl Into<String>, label: impl Into<String>) {
        self.add_node_with_shape_and_style(
            id,
            label,
            GraphNodeShape::Rect,
            GraphNodeStyle::default(),
        );
    }

    #[cfg(test)]
    pub(crate) fn add_node_with_shape_and_style(
        &mut self,
        id: impl Into<String>,
        label: impl Into<String>,
        shape: GraphNodeShape,
        style: GraphNodeStyle,
    ) {
        self.add_node_with_semantics(id, label, shape, style, GraphNodeSemantics::default());
    }

    #[cfg(test)]
    pub(crate) fn add_node_with_semantics(
        &mut self,
        id: impl Into<String>,
        label: impl Into<String>,
        shape: GraphNodeShape,
        style: GraphNodeStyle,
        semantics: GraphNodeSemantics,
    ) {
        self.nodes.push(AsciiGraphNode::new(
            id.into(),
            label.into(),
            shape,
            style,
            semantics,
        ));
    }

    pub(crate) fn add_node_with_prepared_text(
        &mut self,
        id: impl Into<String>,
        text: PreparedGraphNodeText,
        shape: GraphNodeShape,
        style: GraphNodeStyle,
        semantics: GraphNodeSemantics,
    ) {
        self.nodes.push(AsciiGraphNode::new_with_prepared_text(
            id.into(),
            text,
            shape,
            style,
            semantics,
        ));
    }

    #[cfg(test)]
    pub(crate) fn add_edge(&mut self, from: impl Into<String>, to: impl Into<String>) {
        self.add_edge_with_attrs(from, to, GraphEdgeAttrs::default());
    }

    pub(crate) fn add_edge_with_attrs(
        &mut self,
        from: impl Into<String>,
        to: impl Into<String>,
        attrs: GraphEdgeAttrs,
    ) {
        self.add_edge_with_label_policy(from, to, attrs, LabelBreakPolicy::MermaidLabelBreaks);
    }

    pub(crate) fn add_edge_with_label_policy(
        &mut self,
        from: impl Into<String>,
        to: impl Into<String>,
        attrs: GraphEdgeAttrs,
        label_break_policy: LabelBreakPolicy,
    ) {
        self.edges.push(AsciiGraphEdge {
            id: attrs.id,
            is_user_defined_id: attrs.is_user_defined_id,
            label_break_policy,
            from: from.into(),
            to: to.into(),
            label: attrs.label,
            start_label: attrs.start_label,
            end_label: attrs.end_label,
            stroke: attrs.stroke,
            start_marker: attrs.start_marker,
            end_marker: attrs.end_marker,
            length: attrs.length.max(1),
            style: attrs.style,
            source_port: attrs.source_port,
            target_port: attrs.target_port,
        });
    }

    #[cfg(any(feature = "diagram-class", feature = "diagram-er"))]
    pub(crate) fn clear_edges(&mut self) {
        self.edges.clear();
    }

    pub(crate) fn add_group_with_style(
        &mut self,
        id: impl Into<String>,
        title: impl Into<String>,
        direction: Option<GraphDirection>,
        nodes: Vec<String>,
        style: GraphGroupStyle,
    ) {
        self.add_group_with_kind_and_style(
            id,
            title,
            direction,
            nodes,
            GraphGroupKind::Container,
            style,
        );
    }

    pub(crate) fn add_group_with_kind_and_style(
        &mut self,
        id: impl Into<String>,
        title: impl Into<String>,
        direction: Option<GraphDirection>,
        nodes: Vec<String>,
        kind: GraphGroupKind,
        style: GraphGroupStyle,
    ) {
        self.groups.push(AsciiGraphGroup {
            id: id.into(),
            title: title.into(),
            title_break_policy: LabelBreakPolicy::MermaidLabelBreaks,
            wrap_title: true,
            kind,
            direction,
            nodes,
            style,
        });
    }

    pub(crate) fn add_group_with_title_policy(
        &mut self,
        id: impl Into<String>,
        title: impl Into<String>,
        direction: Option<GraphDirection>,
        nodes: Vec<String>,
        style: GraphGroupStyle,
        title_break_policy: LabelBreakPolicy,
    ) {
        self.add_group_with_style(id, title, direction, nodes, style);
        if let Some(group) = self.groups.last_mut() {
            group.title_break_policy = title_break_policy;
        }
    }

    #[cfg(any(feature = "diagram-class", feature = "diagram-er"))]
    pub(crate) fn add_group_with_unwrapped_title(
        &mut self,
        id: String,
        title: String,
        direction: GraphDirection,
        nodes: Vec<String>,
    ) {
        self.add_group_with_title_policy(
            id,
            title,
            Some(direction),
            nodes,
            GraphGroupStyle::default(),
            LabelBreakPolicy::LiteralRows,
        );
        self.groups
            .last_mut()
            .expect("the group was just added")
            .wrap_title = false;
    }
}
