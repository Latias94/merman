/// Index in [`Graph::nodes`].
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NodeId(pub u32);

/// Index in [`Graph::groups`].
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GroupId(pub u32);

/// Index of an edge occurrence in [`Graph::edges`].
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EdgeId(pub u32);

/// Edge endpoint referencing either a concrete node or a compound group border.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Endpoint {
    /// Concrete node endpoint.
    Node(NodeId),
    /// Compound container border endpoint.
    Group(GroupId),
}

impl From<NodeId> for Endpoint {
    fn from(id: NodeId) -> Self {
        Self::Node(id)
    }
}

impl From<GroupId> for Endpoint {
    fn from(id: GroupId) -> Self {
        Self::Group(id)
    }
}

/// Primary layout flow direction in drawing coordinates.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Direction {
    /// Top-to-bottom (`TB` / `TD`).
    #[default]
    Down,
    /// Bottom-to-top (`BT`).
    Up,
    /// Left-to-right (`LR`).
    Right,
    /// Right-to-left (`RL`).
    Left,
}

impl Direction {
    pub(crate) fn axis(self) -> Axis {
        match self {
            Self::Down | Self::Up => Axis::Vertical,
            Self::Left | Self::Right => Axis::Horizontal,
        }
    }
}

/// Physical face of an axis-aligned node or group rectangle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    /// Top face (minimum `y`).
    Top,
    /// Right face (maximum `x`).
    Right,
    /// Bottom face (maximum `y`).
    Bottom,
    /// Left face (minimum `x`).
    Left,
}

/// Principal coordinate axis in drawing space.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Axis {
    /// Vertical (`y`) axis.
    Vertical,
    /// Horizontal (`x`) axis.
    Horizontal,
}

impl Side {
    /// Axis of the normal to this face in drawing coordinates.
    pub fn axis(self) -> Axis {
        match self {
            Self::Top | Self::Bottom => Axis::Vertical,
            Self::Left | Self::Right => Axis::Horizontal,
        }
    }
}

/// Two-dimensional width and height in drawing units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    /// Horizontal extent in drawing units.
    pub width: f64,
    /// Vertical extent in drawing units.
    pub height: f64,
}

/// Two-dimensional point in drawing coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    /// Horizontal coordinate.
    pub x: f64,
    /// Vertical coordinate.
    pub y: f64,
}

/// Top-left corner and outer dimensions in the final drawing axes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    /// Left edge `x` coordinate.
    pub x: f64,
    /// Top edge `y` coordinate.
    pub y: f64,
    /// Horizontal extent in drawing units.
    pub width: f64,
    /// Vertical extent in drawing units.
    pub height: f64,
}

impl Rect {
    /// Returns the geometric center point of this rectangle.
    pub fn center(self) -> Point {
        Point {
            x: self.x + self.width * 0.5,
            y: self.y + self.height * 0.5,
        }
    }
}

/// Per-side padding insets in drawing units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    /// Top inset.
    pub top: f64,
    /// Right inset.
    pub right: f64,
    /// Bottom inset.
    pub bottom: f64,
    /// Left inset.
    pub left: f64,
}

/// Hint attached to a [`RoutePoint`] describing painter curve-tangent constraints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KnotKind {
    /// Unconstrained waypoint.
    #[default]
    Free,
    /// A curve turning onto a track must stay inside this end of the available gap.
    GapBoundary,
    /// A terminal sweep can lean outward from its analytically measured contour.
    ContourDeparture,
    /// A curved sweep that should stay a smooth S-curve rather than turning into a crossbar.
    SmoothSweep,
}

/// `axis` is the travel axis of the incoming leg, or of the departing leg at the first
/// point. A curved leg can move along both coordinates while its endpoint tangents share an axis.
/// Group contacts are recorded separately by `BorderStitch`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoutePoint {
    /// Horizontal coordinate in drawing units.
    pub x: f64,
    /// Vertical coordinate in drawing units.
    pub y: f64,
    /// Travel axis of the incoming leg (or departing leg for the first knot).
    pub axis: Axis,
    /// Curve-tangent constraint kind for this waypoint.
    pub kind: KnotKind,
}

impl RoutePoint {
    /// Creates a [`KnotKind::Free`] route point at `(x, y)` with travel `axis`.
    pub const fn new(x: f64, y: f64, axis: Axis) -> Self {
        Self {
            x,
            y,
            axis,
            kind: KnotKind::Free,
        }
    }

    /// Creates a [`KnotKind::GapBoundary`] route point at `(x, y)` with travel `axis`.
    pub const fn gap_boundary(x: f64, y: f64, axis: Axis) -> Self {
        Self {
            kind: KnotKind::GapBoundary,
            ..Self::new(x, y, axis)
        }
    }

    /// Creates a [`KnotKind::SmoothSweep`] route point at `(x, y)` with travel `axis`.
    pub const fn smooth_sweep(x: f64, y: f64, axis: Axis) -> Self {
        Self {
            kind: KnotKind::SmoothSweep,
            ..Self::new(x, y, axis)
        }
    }
}

/// Along-axis handle fraction for an offset cubic. Keeping it below half orders the controls.
pub fn sweep_handle_fraction(across: f64, along: f64) -> f64 {
    let ratio = across.abs() / along.abs().max(1.0);
    (4.0 / (1.15 * ratio + 6.4)).clamp(0.25, 0.46)
}

/// Control points of the ordinary axis-tangent sweep, in source-to-target order.
#[doc(hidden)]
pub fn sweep_controls(from: Point, to: RoutePoint, scale: f64) -> [Point; 4] {
    let end = Point { x: to.x, y: to.y };
    let delta = Point {
        x: end.x - from.x,
        y: end.y - from.y,
    };
    let (run, span) = match to.axis {
        Axis::Vertical => (delta.y, delta.x),
        Axis::Horizontal => (delta.x, delta.y),
    };
    let handle = run * sweep_handle_fraction(span, run) * scale;
    let (x, y) = match to.axis {
        Axis::Vertical => (0.0, handle),
        Axis::Horizontal => (handle, 0.0),
    };
    [
        from,
        Point {
            x: from.x + x,
            y: from.y + y,
        },
        Point {
            x: end.x - x,
            y: end.y - y,
        },
        end,
    ]
}

/// Minimum arm of either turn on a rounded crossbar.
#[doc(hidden)]
pub const MIN_CROSSBAR_ARM: f64 = 8.0;

/// Exclusive along-axis limit for a rounded crossbar, or zero outside its cross-axis range.
#[doc(hidden)]
pub fn steep_sweep_run_limit(across: f64) -> f64 {
    let across = across.abs();
    // Keep ordinary diagonals, parallel bundles, and long fan spans as distributed curves.
    if across > 48.0 && across <= 960.0 {
        across / 2.2
    } else {
        0.0
    }
}

/// Normal-mode marker ownership ignores the side, but not the endpoint or contact position.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PortContact<E> {
    /// Node or group owning the contact.
    pub endpoint: E,
    /// Exact coordinates with either sign of zero normalized.
    pub coordinates: [u64; 2],
}

impl<E> PortContact<E> {
    /// Key a contact in the obstacle inventory's coordinate space.
    pub fn new(endpoint: E, x: f64, y: f64) -> Self {
        Self {
            endpoint,
            coordinates: [x, y].map(|value| if value == 0.0 { 0 } else { value.to_bits() }),
        }
    }
}

/// Find the offset leg in a monotone rank corridor with straight approaches, if any.
#[doc(hidden)]
pub fn adjacent_sweep_leg(points: &[RoutePoint]) -> Option<Option<[RoutePoint; 2]>> {
    let [first, .., last] = points else {
        return None;
    };
    let axis = first.axis;
    let axes = |point: RoutePoint| match axis {
        Axis::Vertical => (point.y, point.x),
        Axis::Horizontal => (point.x, point.y),
    };
    let direction = (axes(*last).0 - axes(*first).0).signum();
    let mut offset = None;
    for pair in points.windows(2) {
        let [from, to] = [pair[0], pair[1]];
        let ((a, x), (b, y)) = (axes(from), axes(to));
        if from.axis != axis
            || to.axis != axis
            || from.kind == KnotKind::ContourDeparture
            || to.kind == KnotKind::ContourDeparture
            || (from.kind == KnotKind::SmoothSweep && to.kind == KnotKind::SmoothSweep)
            || ![a, b, x, y].into_iter().all(f64::is_finite)
            || (b - a) * direction <= 0.0
        {
            return None;
        }
        if x != y && offset.replace([from, to]).is_some() {
            return None;
        }
    }
    Some(offset)
}

/// Rounded crossbar candidate for one marker-trimmed offset leg.
#[doc(hidden)]
pub struct RoundedCrossbar {
    /// The two unrounded apices used to admit a candidate before smoothing.
    pub apices: [Point; 2],
    /// Maximum arm length at both turns.
    pub arm: f64,
    along: Point,
    across: Point,
}

impl RoundedCrossbar {
    /// Produce one of the painter's crossbar candidates, in its search order.
    pub fn new(from: Point, to: RoutePoint, fraction: f64) -> Option<Self> {
        let (run, span) = match to.axis {
            Axis::Vertical => (to.y - from.y, to.x - from.x),
            Axis::Horizontal => (to.x - from.x, to.y - from.y),
        };
        if run.abs() < 2.0 * MIN_CROSSBAR_ARM || run.abs() >= steep_sweep_run_limit(span) {
            return None;
        }
        let arm = (run.abs() * fraction.min(1.0 - fraction))
            .min(span.abs() / 2.0)
            .min(24.0);
        if arm < MIN_CROSSBAR_ARM {
            return None;
        }
        let (apices, along, across) = match to.axis {
            Axis::Vertical => (
                [from.x, to.x].map(|x| Point {
                    x,
                    y: from.y + run * fraction,
                }),
                Point {
                    x: 0.0,
                    y: run.signum(),
                },
                Point {
                    x: span.signum(),
                    y: 0.0,
                },
            ),
            Axis::Horizontal => (
                [from.y, to.y].map(|y| Point {
                    x: from.x + run * fraction,
                    y,
                }),
                Point {
                    x: run.signum(),
                    y: 0.0,
                },
                Point {
                    x: 0.0,
                    y: span.signum(),
                },
            ),
        };
        Some(Self {
            apices,
            arm,
            along,
            across,
        })
    }

    /// Controls of the two quarter-circle approximations, before SVG snapping.
    pub fn corners(&self, scale: f64) -> [[Point; 4]; 2] {
        let [first, last] = self.apices;
        let arm = self.arm * scale;
        let handle = 0.552_284_749_830_793_6 * arm;
        let turn = |corner: Point, incoming: Point, outgoing: Point| {
            let axis = |at, before, after| {
                let start = at - before * arm;
                let end = at + after * arm;
                [start, start + before * handle, end - after * handle, end]
            };
            let xs = axis(corner.x, incoming.x, outgoing.x);
            let ys = axis(corner.y, incoming.y, outgoing.y);
            std::array::from_fn(|index| Point {
                x: xs[index],
                y: ys[index],
            })
        };
        [
            turn(first, self.along, self.across),
            turn(last, self.across, self.along),
        ]
    }
}

/// Previous-frame rank and cross-axis tie-break hint for incremental editor stability.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrderHint {
    /// Local rank from the previous accepted layout frame.
    pub rank: i32,
    /// Cross-axis sort key within the rank from the previous accepted layout frame.
    pub cross_key: f64,
}

/// Measured geometry of a surviving node in the previous editor frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionHint {
    /// Center in physical drawing axes, relative to the minimum of the previous component's real
    /// node boxes. Supply it only when the component coordinate frame is still applicable.
    pub center: Point,
    /// Node dimensions in the previous accepted frame.
    pub size: Size,
    /// Stable signature of its incident edge occurrences, using the caller's persistent identities.
    pub incident_signature: Option<u64>,
}

/// Footprint of an endpoint marker (arrowhead, crow's foot, diamond) used for port and runway spacing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MarkerMetrics {
    /// Distance from the contour contact to the back of the marker along its port normal.
    pub length: f64,
    /// Maximum lateral width of the marker perpendicular to its port normal.
    pub width: f64,
}

/// Minimum straight shaft beyond a marker's reference point, in drawing units.
pub const MIN_MARKER_LEAD: f64 = 6.0;

/// Clearance between neighboring ink footprints when a port face has room for them.
pub const PORT_INK_GAP: f64 = 4.0;

impl MarkerMetrics {
    pub(crate) fn runway_bound(self) -> f64 {
        self.length + self.length.max(MIN_MARKER_LEAD)
    }
}

/// Analytic outline centered in a measured node box.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ShapeContourHint {
    /// Axis-aligned rectangle filling the entire node box.
    #[default]
    Rectangle,
    /// Axis-aligned rounded rectangle with corner radii `(rx, ry)`.
    Rounded {
        /// Horizontal corner radius.
        rx: f64,
        /// Vertical corner radius.
        ry: f64,
    },
    /// Pill/stadium shape with semicircular caps along the shorter side.
    Stadium,
    /// Centered diamond inscribed in the node box.
    Diamond,
    /// The center of a translated diamond in box-local coordinates.
    OffsetDiamond {
        /// Horizontal diamond-center offset from the box center.
        x: f64,
        /// Vertical diamond-center offset from the box center.
        y: f64,
    },
    /// Ellipse inscribed in the node box.
    Ellipse,
    /// Centered horizontal hexagon with flat top/bottom faces inset by `shoulder` from each apex.
    Hexagon {
        /// Horizontal distance from each side apex to the top/bottom flat corners.
        shoulder: f64,
    },
    /// Convex quadrilateral or left-notched polygon inscribed in the node box
    /// (parallelograms, trapezoids, triangles, and odd/flag shapes).
    Slanted {
        /// Inward horizontal inset of the top-left corner from the left box edge.
        top_left: f32,
        /// Inward horizontal inset of the top-right corner from the right box edge.
        top_right: f32,
        /// Inward horizontal inset of the bottom-left corner from the left box edge.
        bottom_left: f32,
        /// Inward horizontal inset of the bottom-right corner from the right box edge.
        bottom_right: f32,
    },
}

impl ShapeContourHint {
    /// Distance inward from a box face to the outline at a transverse port offset.
    /// Returns zero when the transverse line misses the outline.
    pub fn inset_at(self, size: Size, side: Side, across_offset: f64) -> f64 {
        let (width, height) = (size.width * 0.5, size.height * 0.5);
        let (across, along) = match side.axis() {
            Axis::Vertical => (width, height),
            Axis::Horizontal => (height, width),
        };
        if !across.is_finite()
            || !along.is_finite()
            || !across_offset.is_finite()
            || across <= 0.0
            || along <= 0.0
        {
            return 0.0;
        }
        let (cross_shift, along_shift) = match (self, side) {
            (Self::OffsetDiamond { x, y }, Side::Top) => (x, y),
            (Self::OffsetDiamond { x, y }, Side::Bottom) => (x, -y),
            (Self::OffsetDiamond { x, y }, Side::Left) => (y, x),
            (Self::OffsetDiamond { x, y }, Side::Right) => (y, -x),
            _ => (0.0, 0.0),
        };
        if !cross_shift.is_finite() || !along_shift.is_finite() {
            return 0.0;
        }
        let offset = (across_offset - cross_shift).abs();
        if !offset.is_finite() || offset > across {
            return 0.0;
        }
        let (radius, depth) = match self {
            Self::Rectangle => return 0.0,
            Self::Diamond | Self::OffsetDiamond { .. } => {
                let inset = (offset / across) * along + along_shift;
                return if inset.is_finite() {
                    inset.clamp(-along, 2.0 * along)
                } else {
                    0.0
                };
            }
            Self::Hexagon { shoulder } => {
                if !shoulder.is_finite() || shoulder <= 0.0 {
                    return 0.0;
                }
                let s = shoulder.min(width);
                let inset = match side.axis() {
                    Axis::Vertical => {
                        let flat = width - s;
                        if offset <= flat {
                            0.0
                        } else {
                            ((offset - flat) / s) * height
                        }
                    }
                    Axis::Horizontal => (offset / height) * s,
                };
                return if inset.is_finite() {
                    inset.clamp(0.0, 2.0 * along)
                } else {
                    0.0
                };
            }
            Self::Slanted {
                top_left,
                top_right,
                bottom_left,
                bottom_right,
            } => {
                let (top_left, top_right, bottom_left, bottom_right) = (
                    f64::from(top_left),
                    f64::from(top_right),
                    f64::from(bottom_left),
                    f64::from(bottom_right),
                );
                if ![top_left, top_right, bottom_left, bottom_right]
                    .into_iter()
                    .all(|v| v.is_finite() && v >= 0.0)
                {
                    return 0.0;
                }
                let inset = match side {
                    Side::Left => {
                        let t = ((across_offset + height) / (2.0 * height)).clamp(0.0, 1.0);
                        top_left + (bottom_left - top_left) * t
                    }
                    Side::Right => {
                        let t = ((across_offset + height) / (2.0 * height)).clamp(0.0, 1.0);
                        top_right + (bottom_right - top_right) * t
                    }
                    Side::Top => {
                        let left_edge = -width + top_left;
                        let right_edge = width - top_right;
                        if across_offset < left_edge && top_left > bottom_left {
                            ((left_edge - across_offset) / (top_left - bottom_left))
                                * (2.0 * height)
                        } else if across_offset > right_edge && top_right > bottom_right {
                            ((across_offset - right_edge) / (top_right - bottom_right))
                                * (2.0 * height)
                        } else {
                            0.0
                        }
                    }
                    Side::Bottom => {
                        let left_edge = -width + bottom_left;
                        let right_edge = width - bottom_right;
                        if across_offset < left_edge && bottom_left > top_left {
                            ((left_edge - across_offset) / (bottom_left - top_left))
                                * (2.0 * height)
                        } else if across_offset > right_edge && bottom_right > top_right {
                            ((across_offset - right_edge) / (bottom_right - top_right))
                                * (2.0 * height)
                        } else {
                            0.0
                        }
                    }
                };
                return if inset.is_finite() {
                    inset.clamp(0.0, 2.0 * along)
                } else {
                    0.0
                };
            }
            Self::Ellipse => (across, along),
            Self::Stadium => (width.min(height), width.min(height)),
            Self::Rounded { rx, ry } => match side.axis() {
                Axis::Vertical => (rx.min(across), ry.min(along)),
                Axis::Horizontal => (ry.min(across), rx.min(along)),
            },
        };
        let corner = offset - (across - radius);
        if !radius.is_finite()
            || !depth.is_finite()
            || radius <= 0.0
            || depth <= 0.0
            || corner <= 0.0
        {
            0.0
        } else {
            let ratio = (corner / radius).min(1.0);
            // Rationalizing the subtraction preserves small offsets near the flat run.
            depth * (ratio * ratio / (1.0 + ((1.0 - ratio) * (1.0 + ratio)).sqrt()))
        }
    }
}

/// Port attachment constraint on a node or group endpoint.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PortSideHint {
    /// Choose the best physical face automatically from flow direction and geometry.
    #[default]
    Auto,
    /// Constrain the port to a specific physical face while letting Shoal choose its offset.
    Side(Side),
    /// Offset from the physical face center, positive toward the right or bottom.
    FixedOffset {
        /// Physical face on which the port is anchored.
        side: Side,
        /// Signed offset from the face center in drawing units.
        offset: f64,
    },
}

/// Placement anchor for a compound container's title box.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TitlePosition {
    /// Place along the top edge and allow automatic horizontal shifting away from stitches.
    TopAuto,
    /// Top-left corner of the group container.
    TopLeft,
    /// Centered along the top edge of the group container.
    #[default]
    TopCenter,
    /// Top-right corner of the group container.
    TopRight,
    /// Bottom-left corner of the group container.
    BottomLeft,
    /// Centered along the bottom edge of the group container.
    BottomCenter,
    /// Bottom-right corner of the group container.
    BottomRight,
}

/// Input specification for a measured node in [`Graph::nodes`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug)]
pub struct NodeSpec {
    /// Measured outer width and height of the node box.
    pub size: Size,
    /// Enclosing compound container, or `None` for a root-level node.
    pub parent: Option<GroupId>,
    /// Outline geometry used for route and label placement inside the measured box.
    pub contour: ShapeContourHint,
    /// Usable length centered on the face. Zero pins ports to the center.
    pub port_span: Option<f64>,
    /// Usable face length when a child flows perpendicular to the root direction.
    /// An unspecified length inherits `port_span`.
    pub perpendicular_port_span: Option<f64>,
    /// Position of a left/right anchor measured from the top of the box.
    pub anchor_y: Option<f64>,
    /// Allows automatic incoming ports on a compact circular terminal to use the top and
    /// bottom faces in horizontal layouts.
    pub split_incoming_ports: bool,
    /// Flow axis for which this rotatable box and its centered faces were measured.
    /// Responsive trials can transpose the box and its face spans for another local axis.
    pub flow_relative_axis: Option<Axis>,
    /// Authored sequence number used for deterministic tie-breaking.
    pub seq: u32,
    /// Optional previous-frame rank and cross-axis order hint.
    pub order_hint: Option<OrderHint>,
    /// Local flow direction of the previous frame, if known.
    pub order_hint_direction: Option<Direction>,
    /// Used alongside a matching `order_hint` and explicit `order_hint_direction`.
    pub position_hint: Option<PositionHint>,
    pub(crate) solver: SolverNodeMeta,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SolverNodeMeta {
    pub(crate) current_incident_signature: Option<u64>,
    pub(crate) internal_cross_key: Option<f64>,
    pub(crate) cross_only_order_hint: bool,
    pub(crate) boundary: Option<crate::flat::BoundaryRank>,
    pub(crate) pin: i8,
    pub(crate) group_proxy: bool,
    pub(crate) compound_contact: bool,
}

impl PartialEq for NodeSpec {
    fn eq(&self, other: &Self) -> bool {
        self.size == other.size
            && self.parent == other.parent
            && self.contour == other.contour
            && self.port_span == other.port_span
            && self.perpendicular_port_span == other.perpendicular_port_span
            && self.anchor_y == other.anchor_y
            && self.split_incoming_ports == other.split_incoming_ports
            && self.flow_relative_axis == other.flow_relative_axis
            && self.seq == other.seq
            && self.order_hint == other.order_hint
            && self.order_hint_direction == other.order_hint_direction
            && self.position_hint == other.position_hint
    }
}

impl NodeSpec {
    /// Creates a rectangular root-level [`NodeSpec`] with measured `size` and authored sequence `seq`.
    pub fn new(size: Size, seq: u32) -> Self {
        Self {
            size,
            parent: None,
            contour: ShapeContourHint::Rectangle,
            port_span: None,
            perpendicular_port_span: None,
            anchor_y: None,
            split_incoming_ports: false,
            flow_relative_axis: None,
            seq,
            order_hint: None,
            order_hint_direction: None,
            position_hint: None,
            solver: SolverNodeMeta::default(),
        }
    }

    /// Supplies an editor anchor and the current incident signature in the same identity domain.
    /// A node receives full anchor weight when its size and both known signatures match.
    pub fn set_position_hint(
        &mut self,
        hint: PositionHint,
        current_incident_signature: Option<u64>,
    ) {
        self.position_hint = Some(hint);
        self.solver.current_incident_signature = current_incident_signature;
    }

    /// Supplies the current incident signature when capturing a frame for component reuse.
    pub fn set_current_incident_signature(&mut self, signature: Option<u64>) {
        self.solver.current_incident_signature = signature;
    }

    pub(crate) fn effective_cross_key(&self) -> Option<f64> {
        self.solver
            .internal_cross_key
            .or(self.order_hint.map(|hint| hint.cross_key))
    }

    pub(crate) fn order_rank(&self) -> Option<i32> {
        if self.solver.cross_only_order_hint {
            return None;
        }
        self.order_hint.map(|hint| hint.rank)
    }

    pub(crate) fn allows_local_routing(&self) -> bool {
        !self.solver.group_proxy && self.solver.boundary.is_none() && !self.solver.compound_contact
    }

    pub(crate) fn editor_order_hint(&self) -> Option<OrderHint> {
        self.order_hint.filter(|_| {
            self.solver.boundary.is_none()
                && (!self.solver.group_proxy || self.solver.cross_only_order_hint)
        })
    }

    pub(crate) fn order_hint_in(&self, direction: Direction) -> Option<OrderHint> {
        self.order_hint.filter(|_| {
            self.order_hint_direction
                .is_none_or(|hint| hint == direction)
        })
    }

    pub(crate) fn position_hint_in(&self, direction: Direction, rank: u32) -> Option<(f64, bool)> {
        self.position_hint_in_band(direction, rank, 0, 0)
            .map(|(cross, unchanged, _)| (cross, unchanged))
    }

    pub(crate) fn position_hint_in_band(
        &self,
        direction: Direction,
        rank: u32,
        band_delta: i32,
        max_band_drift: u32,
    ) -> Option<(f64, bool, u32)> {
        let hint = self.position_hint?;
        if self.solver.pin != 0
            || self.order_hint_direction != Some(direction)
            || self.editor_order_hint().is_none()
            || !hint.center.x.is_finite()
            || !hint.center.y.is_finite()
            || !crate::validate::measured(hint.size)
        {
            return None;
        }
        let hint_rank = u32::try_from(self.order_rank()?).ok()?;
        let expected_rank = i64::from(hint_rank) + i64::from(band_delta);
        let drift = i64::from(rank).abs_diff(expected_rank);
        if drift > u64::from(max_band_drift) {
            return None;
        }
        let cross = match direction.axis() {
            Axis::Vertical => hint.center.x,
            Axis::Horizontal => hint.center.y,
        };
        let unchanged = hint.size == self.size
            && hint.incident_signature.is_some()
            && hint.incident_signature == self.solver.current_incident_signature;
        Some((cross, unchanged, drift as u32))
    }

    #[cfg_attr(not(feature = "compound"), allow(dead_code))]
    pub(crate) fn align_flow(&mut self, direction: Direction) {
        let axis = direction.axis();
        if self
            .flow_relative_axis
            .is_some_and(|measured| measured != axis)
        {
            std::mem::swap(&mut self.size.width, &mut self.size.height);
            std::mem::swap(&mut self.port_span, &mut self.perpendicular_port_span);
            if let ShapeContourHint::Rounded { rx, ry } = &mut self.contour {
                std::mem::swap(rx, ry);
            }
            if let ShapeContourHint::OffsetDiamond { x, y } = &mut self.contour {
                std::mem::swap(x, y);
            }
            self.flow_relative_axis = Some(axis);
        }
    }
}

/// Input specification for a compound container (subgraph, cluster, boundary, or swimlane) in [`Graph::groups`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GroupSpec {
    /// Enclosing parent group, or `None` for a top-level group.
    pub parent: Option<GroupId>,
    /// Optional local flow direction overriding the enclosing scope.
    pub direction: Option<Direction>,
    /// Component packing for this scope under [`crate::WidthPolicy::Natural`].
    /// Defaults to [`crate::Options::packing`].
    pub packing: Option<crate::PackingPolicy>,
    /// Optional direction for this scope when FitWidth turns the root vertical.
    pub width_turn_direction: Option<Direction>,
    /// Align flow-relative child shapes to the enclosing scope while routing in this scope.
    #[doc(hidden)]
    pub flow_relative_children_follow_parent: bool,
    /// Minimum interior padding insets between the group border and its child content.
    pub padding: Insets,
    /// Keep this group's measured insets in compact FitWidth candidates.
    pub preserve_padding_in_fit_width: bool,
    /// Measured bounding size of the group's title label, if present.
    pub title: Option<Size>,
    /// Placement anchor for the group title.
    pub title_position: TitlePosition,
    /// Minimum outer dimensions enforced for the group rectangle.
    pub min_size: Size,
    /// Authored sequence number used for deterministic tie-breaking.
    pub seq: u32,
    /// On the swimlane grid, retain this root group's edge contacts at a zero-width boundary.
    /// A boundary-only lane must be untitled and have no items.
    pub lane_boundary_only: bool,
}

impl GroupSpec {
    /// Creates a default top-level [`GroupSpec`] with authored sequence `seq`.
    pub fn new(seq: u32) -> Self {
        Self {
            seq,
            ..Self::default()
        }
    }
}

/// Input specification for a directed edge occurrence in [`Graph::edges`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeSpec {
    /// Source node or group endpoint.
    pub source: Endpoint,
    /// Target node or group endpoint.
    pub target: Endpoint,
    /// Minimum rank separation between `source` and `target` along the flow axis.
    pub min_rank_span: u32,
    /// Priority weight for keeping this edge short and straight during ordering and placement.
    pub weight: f32,
    /// Measured bounding size of the middle edge label, if present.
    pub label: Option<Size>,
    /// Measured bounding size of the source-end label, if present.
    pub start_label: Option<Size>,
    /// Measured bounding size of the target-end label, if present.
    pub end_label: Option<Size>,
    /// Source-end marker footprint used for port clearance and straight lead runways.
    pub start_marker: MarkerMetrics,
    /// Target-end marker footprint used for port clearance and straight lead runways.
    pub end_marker: MarkerMetrics,
    /// Lateral shaft footprint for port spacing. Zero uses the marker footprints alone.
    pub shaft_width: f64,
    /// Port attachment hint on the source endpoint.
    pub source_port: PortSideHint,
    /// Port attachment hint on the target endpoint.
    pub target_port: PortSideHint,
    marker_runways: [f64; 2],
}

impl EdgeSpec {
    /// Creates an unlabelled unit-weight [`EdgeSpec`] from `source` to `target`.
    pub fn new(source: Endpoint, target: Endpoint) -> Self {
        Self {
            source,
            target,
            min_rank_span: 1,
            weight: 1.0,
            label: None,
            start_label: None,
            end_label: None,
            start_marker: MarkerMetrics::default(),
            end_marker: MarkerMetrics::default(),
            shaft_width: 0.0,
            source_port: PortSideHint::Auto,
            target_port: PortSideHint::Auto,
            marker_runways: [0.0; 2],
        }
    }

    /// Records the measured contact-to-turn distances for both marker footprints.
    /// Set this after assigning the marker metrics. Values must be finite and nonnegative;
    /// zero (or any value below the marker's minimum lead) derives a fallback from the footprint.
    pub fn set_marker_runways(&mut self, runways: [f64; 2]) {
        self.marker_runways = runways;
    }

    pub(crate) fn raw_marker_runways(&self) -> [f64; 2] {
        self.marker_runways
    }

    pub(crate) fn port_widths(&self) -> [f64; 2] {
        [self.start_marker.width, self.end_marker.width].map(|width| width.max(self.shaft_width))
    }

    pub(crate) fn marker_runways(&self) -> [f64; 2] {
        self.resolve_marker_runways(MarkerMetrics::runway_bound)
    }

    pub(crate) fn sweep_runways(&self) -> [f64; 2] {
        self.resolve_marker_runways(|marker| marker.length + MIN_MARKER_LEAD)
    }

    fn resolve_marker_runways(&self, fallback: impl Fn(MarkerMetrics) -> f64) -> [f64; 2] {
        let resolve = |marker: MarkerMetrics, measured: f64| {
            if marker == MarkerMetrics::default() {
                0.0
            } else if measured.is_finite() && measured >= marker.length.max(MIN_MARKER_LEAD) {
                measured
            } else {
                fallback(marker)
            }
        };
        [
            resolve(self.start_marker, self.marker_runways[0]),
            resolve(self.end_marker, self.marker_runways[1]),
        ]
    }
}

/// A layout dependency with no painted edge, contact, or route footprint.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RankConstraint {
    /// Upstream endpoint constrained to appear before `target`.
    pub source: Endpoint,
    /// Downstream endpoint constrained to appear at least `min_rank_span` ranks after `source`.
    pub target: Endpoint,
    /// Minimum rank delta between `source` and `target`.
    pub min_rank_span: u32,
}

impl RankConstraint {
    /// Creates a [`RankConstraint`] enforcing `rank(target) - rank(source) >= min_rank_span`.
    pub fn new(source: Endpoint, target: Endpoint, min_rank_span: u32) -> Self {
        Self {
            source,
            target,
            min_rank_span,
        }
    }
}

/// Each dense handle indexes its corresponding array. Parallel edges have distinct handles.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    /// Root layout flow direction.
    pub direction: Direction,
    /// Measured nodes indexed by [`NodeId`].
    pub nodes: Vec<NodeSpec>,
    /// Compound containers indexed by [`GroupId`].
    pub groups: Vec<GroupSpec>,
    /// Directed edge occurrences indexed by [`EdgeId`].
    pub edges: Vec<EdgeSpec>,
    /// Participate in layered rank and initial order. They have no `EdgeId` or output geometry.
    pub rank_constraints: Vec<RankConstraint>,
    /// Root groups that form swimlanes, in physical left-to-right or top-to-bottom order.
    /// Each root group must appear exactly once and every node must belong to a lane through
    /// its parent chain. Callers can assign loose items to a synthetic root group in this list.
    /// An empty list uses ordinary graph layout. A lane centers its measured title on the
    /// start side of the graph's flow and reserves at least that side's padding for the header.
    /// [`crate::WidthPolicy::FitWidth`] may turn the lane grid and transpose its header and minima.
    /// Nested groups use their usual direction, title placement and intermediate border contacts.
    /// Edges to a lane shell are routed against its final box and do not rank lane contents.
    pub lane_order: Vec<GroupId>,
    /// Additional painted outsets `[left, right]` in node order for FitWidth scoring.
    /// The caller subtracts any viewport padding already reserved at each side. Empty means
    /// the measured boxes suffice. This does not change node geometry or port spacing.
    pub fit_width_node_outsets: Vec<[f64; 2]>,
}

/// Solved route knots, port faces, and label centers for one input edge.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct EdgeGeometry<P = Vec<RoutePoint>> {
    /// In semantic source-to-target order, including both box-boundary contacts.
    pub points: P,
    /// Physical source and target attachment faces `(source_side, target_side)`.
    pub ports: (Side, Side),
    /// Solved center of the middle edge label, if [`EdgeSpec::label`] was supplied.
    pub label_center: Option<Point>,
    /// Solved center of the source-end label, if [`EdgeSpec::start_label`] was supplied.
    pub start_label_center: Option<Point>,
    /// Solved center of the target-end label, if [`EdgeSpec::end_label`] was supplied.
    pub end_label_center: Option<Point>,
    /// Stroke radius certified clear for the solved sweep and its eligible centered crossbar.
    /// Zero asks the painter to check obstacles. Applies to unchanged box contacts and runways.
    pub corridor_clearance: f64,
    pub(crate) shared_bus: bool,
    /// Whether this edge was temporarily reversed during acyclic ranking (knots remain in semantic order).
    pub reversed_for_ranking: bool,
}

/// Solved rectangle, title placement, and effective flow direction for one compound group.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct GroupGeometry {
    /// Enclosing group after parent-cycle repair.
    pub parent: Option<GroupId>,
    /// Outer bounding box of the container in drawing coordinates.
    pub rect: Rect,
    /// Physical insets of the selected layout, after width adaptation or a lane turn.
    pub effective_padding: Insets,
    /// Solved center of the container title box, if [`GroupSpec::title`] was supplied.
    pub title_center: Option<Point>,
    /// A route still passes through the title's footprint after automatic placement.
    pub title_struck: bool,
    /// Effective flow direction used to lay out this group's direct contents.
    pub effective_direction: Direction,
}

/// Record of an edge whose cross-boundary routing stopped at an ancestor group under the border-port budget.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TruncatedRoute {
    /// Input edge whose route was truncated.
    pub edge: EdgeId,
    /// Resolved source contact after applying the border-port budget.
    pub source: Endpoint,
    /// Resolved target contact after applying the border-port budget.
    pub target: Endpoint,
}

/// Record of an edge route knot that crosses an intermediate compound group's border.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BorderStitch {
    /// Input edge crossing the group border.
    pub edge: EdgeId,
    /// Index into the edge's [`EdgeGeometry::points`] in semantic source-to-target order.
    pub point: u32,
    /// Compound container whose border is crossed at `point`.
    pub group: GroupId,
    /// Physical face of `group` crossed by the route.
    pub side: Side,
}

/// Work attribution for the selected drawing. Routed crossings use flat polylines or the sampled compound routing style.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LayoutStats {
    /// Number of disconnected components solved.
    pub components: u32,
    /// Number of strongly connected components containing at least one cycle.
    pub scc_cyclic_count: u32,
    /// Number of edges reversed during feedback-arc breaking for acyclic ranking.
    pub reversed_edges: u32,
    /// Number of long-edge dummy nodes inserted across intermediate ranks.
    pub dummy_nodes: u32,
    /// Number of edges routed with a direct fallback instead of full layered/orthogonal refinement.
    pub direct_fallback_edges: u32,
    /// Number of pairwise edge crossings counted in the topological rank ordering.
    pub topological_crossings: u64,
    /// Number of geometric crossings counted on the routed edge paths.
    pub routed_crossings: u64,
    /// Number of intermediate border ports omitted due to the border-port budget cap.
    pub truncated_border_ports: u32,
}

/// All arrays use input order. The union of boxes, labels and points starts at `(0, 0)`.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutOutput {
    /// Solved node, group, and edge geometry.
    pub geometry: LayoutGeometry,
    /// Diagnostic counts and crossing statistics for the selected solve.
    pub stats: LayoutStats,
}

/// Geometry in input order, with the same coordinate origin as [`LayoutOutput`].
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutGeometry<P = Vec<RoutePoint>> {
    /// Solved outer rectangles indexed by [`NodeId`].
    pub nodes: Vec<Rect>,
    /// Local ranks in node input order when [`crate::Options::capture_node_ranks`] is enabled.
    /// Disconnected components and compound containers have their own rank origins.
    /// Direct contents of swimlanes share a rank origin even across disconnected components.
    pub node_ranks: Vec<u32>,
    /// Solved compound container geometry indexed by [`GroupId`].
    pub groups: Vec<GroupGeometry>,
    /// Solved edge routes and label centers indexed by [`EdgeId`].
    pub edges: Vec<EdgeGeometry<P>>,
    /// Edges truncated at ancestor borders under the border-port cap.
    pub truncated_routes: Vec<TruncatedRoute>,
    /// Intermediate group-border crossings recorded along routed edges.
    pub border_stitches: Vec<BorderStitch>,
    /// Effective root flow direction of the solved layout (may differ from input after a FitWidth turn).
    pub direction: Direction,
    /// Total bounding dimensions of the normalized drawing starting at `(0, 0)`.
    pub bounds: Size,
}

/// Per-solve route points in contiguous storage. Ranges are indexed in input edge order
/// through the corresponding [`EdgeGeometry::points`] field.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RouteArena(Vec<RoutePoint>);

impl RouteArena {
    /// Borrows the knots of a route in semantic source-to-target order.
    pub fn get(&self, range: std::ops::Range<usize>) -> Option<&[RoutePoint]> {
        self.0.get(range)
    }
}

/// Solved geometry whose edge records index a single immutable knot buffer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArenaLayoutGeometry {
    /// Node, group, and route metadata in input order.
    pub geometry: LayoutGeometry<std::ops::Range<usize>>,
    /// Coordinate and tangent data owned by this solve.
    pub routes: RouteArena,
}

impl<P> EdgeGeometry<P> {
    pub(crate) fn map_points<Q>(self, points: Q) -> EdgeGeometry<Q> {
        EdgeGeometry {
            points,
            ports: self.ports,
            label_center: self.label_center,
            start_label_center: self.start_label_center,
            end_label_center: self.end_label_center,
            corridor_clearance: self.corridor_clearance,
            shared_bus: self.shared_bus,
            reversed_for_ranking: self.reversed_for_ranking,
        }
    }
}

impl<P> LayoutGeometry<P> {
    pub(crate) fn map_edges<Q>(
        self,
        map: impl FnOnce(Vec<EdgeGeometry<P>>) -> crate::work::LayoutResult<Vec<EdgeGeometry<Q>>>,
    ) -> crate::work::LayoutResult<LayoutGeometry<Q>> {
        Ok(LayoutGeometry {
            nodes: self.nodes,
            node_ranks: self.node_ranks,
            groups: self.groups,
            edges: map(self.edges)?,
            truncated_routes: self.truncated_routes,
            border_stitches: self.border_stitches,
            direction: self.direction,
            bounds: self.bounds,
        })
    }
}

impl ArenaLayoutGeometry {
    pub(crate) fn new(
        geometry: LayoutGeometry<std::ops::Range<usize>>,
        points: Vec<RoutePoint>,
    ) -> Self {
        Self {
            geometry,
            routes: RouteArena(points),
        }
    }

    pub(crate) fn from_owned(
        geometry: LayoutGeometry,
        work: &mut crate::work::Work<'_>,
    ) -> crate::work::LayoutResult<Self> {
        use crate::work::reserved;
        work.charge(geometry.edges.len())?;
        let count = geometry.edges.iter().try_fold(0usize, |count, route| {
            count
                .checked_add(route.points.len())
                .ok_or(crate::WorkError::ArithmeticOverflow)
        })?;
        work.charge(count)?;
        let mut points = reserved(count)?;
        let geometry = geometry.map_edges(|edges| {
            let mut rows = reserved(edges.len())?;
            for edge in edges {
                work.visit(1)?;
                let start = points.len();
                for chunk in edge.points.chunks(512) {
                    work.check()?;
                    points.extend_from_slice(chunk);
                }
                let end = points.len();
                rows.push(edge.map_points(start..end));
            }
            Ok(rows)
        })?;
        Ok(Self::new(geometry, points))
    }

    #[cfg(test)]
    pub(crate) fn into_owned(
        self,
        work: &mut crate::work::Work<'_>,
    ) -> crate::work::LayoutResult<LayoutGeometry> {
        self.geometry.map_edges(|edges| {
            work.charge(edges.len())?;
            let mut rows = crate::work::reserved(edges.len())?;
            for edge in edges {
                let knots = &self.routes.0[edge.points.clone()];
                work.visit(knots.len())?;
                let mut points = crate::work::reserved(knots.len())?;
                points.extend_from_slice(knots);
                rows.push(edge.map_points(points));
            }
            Ok(rows)
        })
    }
}

impl From<LayoutOutput> for LayoutGeometry {
    fn from(output: LayoutOutput) -> Self {
        output.geometry
    }
}

impl std::ops::Deref for LayoutOutput {
    type Target = LayoutGeometry;

    fn deref(&self) -> &Self::Target {
        &self.geometry
    }
}

impl std::ops::DerefMut for LayoutOutput {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.geometry
    }
}
