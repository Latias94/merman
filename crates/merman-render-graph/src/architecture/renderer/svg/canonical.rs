use merman_render_core::{
    Bounds, LayoutEdge, LayoutLabel, LayoutPoint, Result,
    resources::OperationWorkMeter,
    rough_svg::RoughRandomness,
    route_paint::{CanonicalPaintScratch, PaintedRoute},
    route_types::Marker,
};

use super::super::labels::SvgLine;

pub struct ArchitectureCanonicalGroup {
    pub parent: Option<u32>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub icon_origin: Option<LayoutPoint>,
}

pub struct ArchitecturePlacedText<'a> {
    pub lines: &'a [SvgLine],
    pub anchor: LayoutPoint,
    pub bounds: Bounds,
}

pub struct ArchitectureCanonicalEdge<'points> {
    pub path: PaintedRoute,
    pub data_points: &'points [LayoutPoint],
    pub marker_points: [LayoutPoint; 4],
    pub markers: (Marker, Marker),
    /// The clean shaft and the typed operations used to emit its rough replacement.
    pub sketch: Option<(String, kurbo::BezPath)>,
}

/// Views of the prepared groups and labels in semantic occurrence order, plus late route paint.
/// The same artifact must supply the layout and this sidecar for the duration of emission.
pub trait ArchitectureCanonicalSvg {
    fn group_count(&self) -> usize;
    fn group(&self, ordinal: usize) -> ArchitectureCanonicalGroup;
    fn service_title(&self, ordinal: usize) -> Option<ArchitecturePlacedText<'_>>;
    /// Diameter of the dot or rounded ends. A zero diameter hides the junction.
    /// The corresponding layout node supplies its full visible width and height.
    fn junction_diameter(&self, _ordinal: usize) -> Option<f64> {
        None
    }
    /// Whether each group terminal has a wire that reaches its authored junction.
    fn junction_wire_ends(&self, _edge_id: &str) -> [bool; 2] {
        [false; 2]
    }
    fn group_title(&self, ordinal: usize) -> Option<ArchitecturePlacedText<'_>>;
    fn group_title_row_widths(&self, _ordinal: usize) -> &[f64] {
        &[]
    }
    fn struck_heading(&self, _ordinal: usize) -> Option<Bounds> {
        None
    }
    fn edge_label(
        &self,
        ordinal: usize,
        label: Option<&LayoutLabel>,
    ) -> Option<ArchitecturePlacedText<'_>>;

    /// Paints the prepared route for the matching layout edge. The returned points borrow the
    /// writer's scratch buffer until that edge has been encoded.
    fn paint_edge<'points>(
        &self,
        edge: &LayoutEdge,
        work_meter: &OperationWorkMeter,
        randomness: Option<&RoughRandomness>,
        scratch: &'points mut CanonicalPaintScratch,
    ) -> Result<ArchitectureCanonicalEdge<'points>>;
}
