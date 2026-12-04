use crate::{Axis, LayoutGeometry, NodeId};
#[cfg(not(feature = "grid"))]
use crate::{Graph, LayoutError, Options, WorkControl};

/// Two nodes in a declared row (horizontal) or column (vertical), in authored order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Alignment {
    /// Leading node in the aligned pair.
    pub first: NodeId,
    /// Following node in the aligned pair.
    pub next: NodeId,
    /// Axis along which `first` and `next` are aligned.
    pub axis: Axis,
}

/// Authored placement hints and width-adaptation policy for a four-sided grid.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct GridOptions<'a> {
    /// Explicit pairwise row/column alignments that take precedence over edge placement hints.
    pub alignments: &'a [Alignment],
    /// Junction links are processed after declared alignments and spine links.
    pub junctions: &'a [NodeId],
    /// Direct children anchoring group ports, in edge and endpoint order. Empty leaves all
    /// ports unanchored. Anchored junctions retain their interior wires.
    pub group_ports: &'a [[Option<GroupPortAnchor>; 2]],
    /// Allow overwide scopes to fold rows and stack linked sibling groups.
    pub allow_folds: bool,
    /// Reports painted width, excluding fixed viewport padding. The result must be finite and
    /// at least the geometry's width. The work budget covers one visit per node, group, edge,
    /// and route point before the callback is invoked.
    pub painted_width: Option<&'a dyn Fn(&LayoutGeometry) -> f64>,
}

impl Default for GridOptions<'_> {
    fn default() -> Self {
        Self {
            alignments: &[],
            junctions: &[],
            group_ports: &[],
            allow_folds: true,
            painted_width: None,
        }
    }
}

/// The authored child behind a group endpoint. A junction also keeps its interior wire.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupPortAnchor {
    /// A regular service node inside the group that anchors the border port.
    Service(NodeId),
    /// A junction node inside the group that retains its interior wire to the border port.
    Junction(NodeId),
}

impl GroupPortAnchor {
    #[cfg(feature = "grid")]
    pub(crate) fn node(self) -> NodeId {
        match self {
            Self::Service(n) | Self::Junction(n) => n,
        }
    }
}

/// An edge's interior junction wires in source-to-target order. An absent wire is empty.
#[derive(Debug)]
pub struct JunctionWires {
    /// Input edge identifier owning these interior wires.
    pub edge: crate::EdgeId,
    /// Source-side (`[0]`) and target-side (`[1]`) interior junction polylines.
    pub points: [Vec<crate::RoutePoint>; 2],
}

/// Solved grid geometry together with interior wires for junction-anchored group ports.
#[derive(Debug)]
pub struct GroupPortLayout {
    /// Solved node, group, and edge geometry in drawing coordinates.
    pub geometry: LayoutGeometry,
    /// Only edges with an interior junction wire, in input order and in the geometry's coordinates.
    pub junction_wires: Vec<JunctionWires>,
}

#[cfg(not(feature = "grid"))]
/// Lays out measured nodes and nested groups on a grid and routes their physical ports.
/// Declared alignments take precedence over edge placement preferences. Geometry is in
/// input order and uses drawing units. Captured ranks are local grid indices.
pub fn layout(
    _graph: &Graph,
    _grid_options: GridOptions<'_>,
    _options: &Options,
    control: &mut impl WorkControl,
) -> Result<GroupPortLayout, LayoutError> {
    control.check()?;
    Err(LayoutError::Unsupported(
        "grid layout without the `grid` feature",
    ))
}
