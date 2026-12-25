//! Geometry and occurrence indices used to paint routed edges.

/// Per-segment integration tolerance for an SVG centerline measurement.
pub const SVG_LENGTH_ACCURACY: f64 = 1.0e-6;

/// Straight shaft beyond a marker setback, in drawing units.
#[cfg(feature = "layout-shoal")]
pub use merman_layout_shoal::MIN_MARKER_LEAD;
#[cfg(not(feature = "layout-shoal"))]
pub const MIN_MARKER_LEAD: f64 = 6.0;

#[cfg(feature = "layout-shoal")]
pub use merman_layout_shoal::{Axis, KnotKind, RoutePoint, Side, sweep_handle_fraction};

#[cfg(not(feature = "layout-shoal"))]
pub use fallback::{Axis, KnotKind, RoutePoint, Side, sweep_handle_fraction};

/// The marker's setback and footprint in drawing units, measured before routing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Marker {
    pub trim: f64,
    pub depth: f64,
    pub width: f64,
}

/// Dense index in the graph's node or group array. Textual IDs belong to the family.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Endpoint {
    Node(u32),
    Group(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BorderStitch {
    pub edge: usize,
    pub point: u32,
    pub group: u32,
    pub side: Side,
}

#[cfg(not(feature = "layout-shoal"))]
mod fallback {
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Axis {
        Horizontal,
        Vertical,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Side {
        Top,
        Right,
        Bottom,
        Left,
    }

    impl Side {
        pub fn axis(self) -> Axis {
            match self {
                Self::Top | Self::Bottom => Axis::Vertical,
                Self::Left | Self::Right => Axis::Horizontal,
            }
        }
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub enum KnotKind {
        #[default]
        Free,
        GapBoundary,
        ContourDeparture,
        SmoothSweep,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct RoutePoint {
        pub x: f64,
        pub y: f64,
        pub axis: Axis,
        pub kind: KnotKind,
    }

    impl RoutePoint {
        pub const fn new(x: f64, y: f64, axis: Axis) -> Self {
            Self {
                x,
                y,
                axis,
                kind: KnotKind::Free,
            }
        }
    }

    pub fn sweep_handle_fraction(across: f64, along: f64) -> f64 {
        let ratio = across.abs() / along.abs().max(1.0);
        (4.0 / (1.15 * ratio + 6.4)).clamp(0.25, 0.46)
    }
}
