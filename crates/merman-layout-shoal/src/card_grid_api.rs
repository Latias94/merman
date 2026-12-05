#[cfg(not(feature = "card-grid"))]
use crate::{Graph, LayoutError, NodeSpec, WorkControl};
use crate::{LayoutGeometry, NodeId, Options, Size};
use std::num::NonZeroU32;

#[cfg(feature = "grid")]
pub(crate) const TITLE_INSET: f64 = 10.0;

/// Radius for painting native card-grid routes requested with [`crate::RoutingStyle::Curved`].
pub const CURVED_CORNER_RADIUS: f64 = 5.0;

#[cfg(feature = "grid")]
pub(crate) fn track_spacing(options: &Options) -> f64 {
    options.spacing.min_port_pitch.max(8.0)
}

/// Geometry used for the card grid and its border connections.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CardGridGeometryProfile {
    /// Keep the geometry of the Classic Mermaid adapter.
    Classic,
    /// Use Merman's native card-grid geometry and clearance rules.
    #[default]
    Native,
    /// Reserve extra space for the painted sketch centerline.
    NativeHandDrawn,
}

impl CardGridGeometryProfile {
    pub(crate) fn is_native(self) -> bool {
        self != Self::Classic
    }

    #[cfg(feature = "grid")]
    pub(crate) fn boundary_turn(self, separation: f64) -> f64 {
        if self.is_native() {
            separation.min(crate::MIN_MARKER_LEAD)
        } else {
            separation
        }
    }

    /// Maximum displacement of the sketched centerline from its guarded route.
    pub fn sketch_clearance(self) -> f64 {
        if self == Self::NativeHandDrawn {
            1.5
        } else {
            0.0
        }
    }

    /// Required clearance from any nonterminal card before painting the shaft.
    pub fn node_clearance(self, separation: f64) -> f64 {
        if self.is_native() {
            4.0 + self.sketch_clearance()
        } else {
            separation / 2.0
        }
    }
}

/// Optional column limits and packing preferences for cards and child boundaries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CardGridOptions {
    /// Maximum number of card columns per scope, when constrained.
    pub card_columns: Option<NonZeroU32>,
    /// Maximum number of child boundary columns per scope, when constrained.
    pub boundary_columns: Option<NonZeroU32>,
    pub(crate) preferred: [bool; 2],
    pub(crate) compact_mixed_scopes: bool,
    pub(crate) profile: CardGridGeometryProfile,
    pub(crate) check_port_spans: bool,
}

impl CardGridOptions {
    /// Creates [`CardGridOptions`] with optional explicit card and boundary column limits.
    pub fn with_column_limits(
        card_columns: Option<NonZeroU32>,
        boundary_columns: Option<NonZeroU32>,
    ) -> Self {
        Self {
            card_columns,
            boundary_columns,
            ..Self::default()
        }
    }

    /// Treats selected counts as row targets, subject to the available width.
    pub fn prefer_columns(mut self, cards: bool, boundaries: bool) -> Self {
        self.preferred = [
            cards && self.card_columns.is_some(),
            boundaries && self.boundary_columns.is_some(),
        ];
        self
    }

    /// Allows automatic natural rows to flank a single leaf boundary when it saves space.
    pub fn compact_mixed_scopes(mut self, compact: bool) -> Self {
        self.compact_mixed_scopes = compact;
        self
    }

    /// Opt into the geometry contract of the renderer's selected paint profile.
    pub fn with_geometry_profile(mut self, profile: CardGridGeometryProfile) -> Self {
        self.profile = profile;
        self
    }

    /// Reports insufficient port spans so the caller can remeasure cards before routing.
    pub fn with_port_span_checks(mut self, check: bool) -> Self {
        self.check_port_spans = check;
        self
    }
}

/// Solved card-grid candidate geometry together with its estimated painted width.
#[derive(Debug)]
pub struct CardGridCandidate {
    /// Solved node, boundary, and edge geometry in drawing coordinates.
    pub geometry: LayoutGeometry,
    /// Estimated painted width including marker and shaft outsets.
    pub painted_width: f64,
}

/// Result of laying out renderer-owned card contours.
#[derive(Debug)]
pub enum CardGridLayout {
    /// Placement and routing succeeded with the returned candidate.
    Placed(CardGridCandidate),
    /// The owner must remeasure these cards before routing. Width is the usable top/bottom
    /// port span, and height is the usable left/right port span.
    NeedsPortSpan {
        /// Cards whose faces need wider usable port spans, paired with required `(width, height)`.
        spans: Vec<(NodeId, Size)>,
        /// Adjusted [`CardGridOptions`] to pass on the next layout attempt after remeasuring.
        retry: CardGridOptions,
        /// Optional fallback candidate at a wider column count when available.
        wider: Option<CardGridCandidate>,
    },
}

#[cfg(not(feature = "card-grid"))]
/// Places cards in authored order and child boundaries in their own rows. A width budget
/// can reduce the number of columns at any depth. Geometry is returned in input order.
/// Captured ranks are local row indices.
pub fn layout(
    _graph: &Graph,
    _options: &Options,
    _hints: CardGridOptions,
    control: &mut impl WorkControl,
) -> Result<CardGridLayout, LayoutError> {
    control.check()?;
    Err(LayoutError::Unsupported(
        "card-grid layout without the `card-grid` feature",
    ))
}

/// A card-grid session that reports the disabled solver on use.
#[cfg(not(feature = "card-grid"))]
pub struct CardGridSession<'a> {
    _graph: &'a mut Graph,
}

#[cfg(not(feature = "card-grid"))]
impl<'a> CardGridSession<'a> {
    /// Creates a session borrowing the caller's graph.
    pub fn new(graph: &'a mut Graph, _options: &Options) -> Self {
        Self { _graph: graph }
    }

    /// Reports that the card-grid solver is disabled.
    pub fn resize_node(
        &mut self,
        _id: NodeId,
        _geometry: NodeSpec,
        control: &mut impl WorkControl,
    ) -> Result<(), LayoutError> {
        control.check()?;
        Err(LayoutError::Unsupported(
            "card-grid layout without the `card-grid` feature",
        ))
    }

    /// Reports that the card-grid solver is disabled.
    pub fn layout(
        &mut self,
        _hints: CardGridOptions,
        control: &mut impl WorkControl,
    ) -> Result<CardGridLayout, LayoutError> {
        control.check()?;
        Err(LayoutError::Unsupported(
            "card-grid layout without the `card-grid` feature",
        ))
    }
}
