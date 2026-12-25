//! Paint a boundary-to-boundary axis route in the coordinate space supplied by its caller.

mod clearance;
mod operation;
mod pen;
mod section;
mod spline;
mod step;
#[cfg(test)]
mod tests;

#[cfg(all(feature = "layout-shoal", any(test, feature = "test-support")))]
#[doc(hidden)]
pub use clearance::ClearanceStats;
pub use clearance::{Clearance, EdgeClearance, ObstacleOwner, TerminalContact};
pub use operation::RoutePaintWork;
pub use step::{group_lead_side, marker_bounds, marker_lead, marker_obstacle, smooth_marker_reach};

use crate::route_types::{BorderStitch, Marker, RoutePoint, Side};
use crate::{Bounds, LayoutPoint};
use kurbo::{PathSeg, Point};
use pen::RouteOutput;
use std::convert::Infallible;

/// Straight shaft beyond the marker setback, in layout units (v13 `shared/svg/route.ts`).
pub use crate::route_types::MIN_MARKER_LEAD as LEAD;

/// D3 cubic spline curve family supported natively by canonical route painting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplineCurve {
    Cardinal,
    MonotoneX,
    MonotoneY,
    BumpX,
    BumpY,
    CatmullRom,
    Natural,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RouteStyle {
    Curved,
    Spline(SplineCurve),
    Rounded(f64),
    Step,
    StepBefore,
    StepAfter,
    Linear,
}

#[derive(Debug, Clone, Copy, Default)]
pub enum CurveTerminals {
    #[default]
    Fixed,
    Smooth,
    /// Smooth terminals with per-end minimum reach from the contact tip (`sideReach`).
    SmoothWithReach(f64, f64),
}

impl CurveTerminals {
    pub(crate) fn is_smooth(self) -> bool {
        matches!(self, Self::Smooth | Self::SmoothWithReach(_, _))
    }

    pub(crate) fn min_reaches(self) -> (f64, f64) {
        match self {
            Self::SmoothWithReach(start, end) => (start.max(0.0), end.max(0.0)),
            Self::Fixed | Self::Smooth => (0.0, 0.0),
        }
    }
}

impl RouteStyle {
    /// Selects the base shaft. Families that support sketch strokes paint them over a polyline.
    #[cfg(feature = "theme-geometry")]
    pub fn from_theme(style: merman_theme_contract::v2::EdgeStyle) -> Self {
        use merman_theme_contract::v2::EdgeStyle;

        match style {
            EdgeStyle::Curved => Self::Curved,
            EdgeStyle::Orthogonal => Self::Step,
            EdgeStyle::Straight | EdgeStyle::Sketch => Self::Linear,
        }
    }

    pub fn from_interpolate(name: &str, rounded_radius: f64) -> Self {
        match name {
            "rounded" => Self::Rounded(rounded_radius),
            "step" => Self::Step,
            "stepBefore" => Self::StepBefore,
            "stepAfter" => Self::StepAfter,
            "linear" => Self::Linear,
            "cardinal" => Self::Spline(SplineCurve::Cardinal),
            "monotoneX" => Self::Spline(SplineCurve::MonotoneX),
            "monotoneY" => Self::Spline(SplineCurve::MonotoneY),
            "bumpX" => Self::Spline(SplineCurve::BumpX),
            "bumpY" => Self::Spline(SplineCurve::BumpY),
            "catmullRom" => Self::Spline(SplineCurve::CatmullRom),
            "natural" => Self::Spline(SplineCurve::Natural),
            _ => Self::Curved,
        }
    }

    /// Returns `true` when `name` is one of the 12 standard Mermaid curve interpolators
    /// or Merman's `rounded` corner style, all painted natively by [`RoutePaintRequest`].
    pub fn is_known_interpolate(name: &str) -> bool {
        matches!(
            name,
            "basis"
                | "linear"
                | "rounded"
                | "step"
                | "stepBefore"
                | "stepAfter"
                | "cardinal"
                | "monotoneX"
                | "monotoneY"
                | "bumpX"
                | "bumpY"
                | "catmullRom"
                | "natural"
        )
    }

    #[cfg(feature = "layout-shoal")]
    pub fn routing_style(self) -> merman_layout_shoal::RoutingStyle {
        use merman_layout_shoal::RoutingStyle;

        match self {
            Self::Curved | Self::Spline(_) => RoutingStyle::Curved,
            Self::Rounded(_) | Self::Step | Self::StepBefore | Self::StepAfter => {
                RoutingStyle::Orthogonal
            }
            Self::Linear => RoutingStyle::Polyline,
        }
    }

    fn stepped(self) -> bool {
        matches!(self, Self::Step | Self::StepBefore | Self::StepAfter)
    }
}

#[derive(Debug, Clone)]
pub struct PaintedRoute {
    pub d: String,
    /// Centerline bounds of the emitted geometry, excluding stroke width, markers and effects.
    pub bounds: Bounds,
}

/// A final shaft command in the coordinate space supplied to the painter.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RouteCommand {
    MoveTo(Point),
    LineTo(Point),
    CubicTo {
        control1: Point,
        control2: Point,
        end: Point,
    },
    QuarterArcTo {
        radius: f64,
        clockwise: bool,
        end: Point,
    },
}

#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteCommandError<E> {
    Geometry(RoutePaintError),
    Sink(E),
}

impl<E> From<RoutePaintError> for RouteCommandError<E> {
    fn from(error: RoutePaintError) -> Self {
        Self::Geometry(error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RoutePaintError {
    InvalidGeometry,
    NoClearDetour,
    DetourBudgetExceeded,
    ClearanceAllocationFailed,
    ShaftAllocationFailed,
    #[cfg(all(feature = "resources", not(feature = "layout-shoal")))]
    WorkRejected,
    #[cfg(feature = "layout-shoal")]
    Work(merman_layout_shoal::WorkError),
}

impl std::fmt::Display for RoutePaintError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::InvalidGeometry => "invalid canonical route geometry",
            Self::NoClearDetour => "no clear path between fixed route points",
            Self::DetourBudgetExceeded => "canonical route detour budget exceeded",
            Self::ClearanceAllocationFailed => "could not allocate the route clearance index",
            Self::ShaftAllocationFailed => "could not allocate painted route storage",
            #[cfg(all(feature = "resources", not(feature = "layout-shoal")))]
            Self::WorkRejected => "route paint work interrupted",
            #[cfg(feature = "layout-shoal")]
            Self::Work(error) => return error.fmt(formatter),
        })
    }
}

/// Temporary route points reusable across the edges of one operation.
#[derive(Default)]
pub struct RoutePaintScratch {
    knots: Vec<RoutePoint>,
    body: Vec<RoutePoint>,
    spline_points: Vec<Point>,
    measure_length: bool,
    measured_length: Option<f64>,
    record_segments: bool,
    segments: Vec<PathSeg>,
    candidates: Vec<section::SectionCandidates>,
    rough_centerline: Option<String>,
}

/// Per-operation buffers shared by a canonical route adapter and its SVG writer.
#[doc(hidden)]
#[derive(Default)]
pub struct CanonicalPaintScratch {
    pub points: Vec<RoutePoint>,
    pub route: RoutePaintScratch,
    pub data_points: Vec<LayoutPoint>,
}

impl RoutePaintScratch {
    /// Retains the canonical shaft for a family whose edge paint borrows its points from scratch.
    #[doc(hidden)]
    pub fn store_rough_centerline(&mut self, centerline: Option<String>) {
        self.rough_centerline = centerline;
    }

    #[doc(hidden)]
    pub fn take_rough_centerline(&mut self) -> Option<String> {
        self.rough_centerline.take()
    }

    /// Measures the next route through this scratch using the same segments written to SVG.
    pub fn measure_length(&mut self) {
        self.measure_length = true;
    }

    /// Returns the requested centerline length of the last successful paint, when measured.
    pub fn measured_length(&self) -> Option<f64> {
        self.measured_length
    }

    /// Retains the shaft segments of the next route alongside its SVG path.
    pub fn record_segments(&mut self) {
        self.record_segments = true;
    }

    /// The last painted shaft, in the same coordinate space as its path data.
    pub fn segments(&self) -> &[PathSeg] {
        &self.segments
    }

    /// Moves the recorded shaft to its operation-owned render artifact.
    #[doc(hidden)]
    pub fn take_segments(&mut self) -> Vec<PathSeg> {
        std::mem::take(&mut self.segments)
    }
}

/// Bound route inputs shared by the SVG formatter and typed command sink.
/// Endpoints are on their contours, with sides and markers in source-to-target order.
/// Marker trim measures outward from each contact to the shaft reference point.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct RoutePaintRequest<'a> {
    pub points: &'a [RoutePoint],
    pub sides: (Side, Side),
    pub style: RouteStyle,
    pub markers: (Marker, Marker),
    pub curve_terminals: CurveTerminals,
    pub stitches: &'a [BorderStitch],
    pub clearance: Option<EdgeClearance<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutePaintMode {
    /// Paint with the supplied style and clearance.
    Strict,
    /// Recover a solved route with guarded polyline detours if its first paint is blocked.
    Solved,
    /// Paint the certified nominal sweep without an obstacle inventory.
    #[doc(hidden)]
    CertifiedSweep,
    /// Paint a single offset using its already certified, full-radius centered crossbar.
    #[doc(hidden)]
    CertifiedCenteredCrossbar,
}

impl RoutePaintRequest<'_> {
    /// Paints the boundary contacts and marker-trimmed shaft in the caller's coordinates.
    pub fn paint_svg(
        self,
        scratch: &mut RoutePaintScratch,
        mode: RoutePaintMode,
        work: RoutePaintWork<'_>,
    ) -> Result<PaintedRoute, RoutePaintError> {
        let mut d = String::new();
        let bounds = self
            .paint_route(scratch, mode, work, |request, scratch, smooth, budget| {
                d.clear();
                request.paint_sectioned(
                    scratch,
                    RouteOutput::<Infallible>::Svg(&mut d),
                    smooth,
                    budget,
                )
            })
            .map_err(|error| match error {
                RouteCommandError::Geometry(error) => error,
                RouteCommandError::Sink(never) => match never {},
            })?;
        Ok(PaintedRoute { d, bounds })
    }

    /// Appends one route through an append-only sink and returns the emitted centerline bounds.
    /// If painting fails, the command buffer is truncated to its original length.
    pub fn paint_commands<T, E>(
        self,
        scratch: &mut RoutePaintScratch,
        mode: RoutePaintMode,
        commands: &mut Vec<T>,
        mut write: impl FnMut(RouteCommand, &mut Vec<T>) -> Result<(), E>,
        work: RoutePaintWork<'_>,
    ) -> Result<Bounds, RouteCommandError<E>> {
        let start = commands.len();
        let result = self.paint_route(scratch, mode, work, |request, scratch, smooth, budget| {
            commands.truncate(start);
            request.paint_sectioned(
                scratch,
                RouteOutput::Commands(&mut |command| write(command, commands)),
                smooth,
                budget,
            )
        });
        if result.is_err() {
            commands.truncate(start);
        }
        result
    }
}
