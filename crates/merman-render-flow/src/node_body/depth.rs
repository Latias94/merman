//! Native node depth silhouettes shared by viewport preparation and SVG emission.

#[cfg(feature = "canonical-edge-paint")]
use kurbo::Size;
use kurbo::{BezPath, Rect, Shape};
use merman_render_core::{
    LayoutNode, Result, resources::OperationWorkMeter, svg_output::SvgOutput, theme_svg::elevation,
};
use merman_theme_contract::v2::Elevation;

use crate::{
    document::FlowchartDocumentId, node_geometry::FlowchartRectangleGeometry,
    shapes::FlowchartShape, style::node::PreparedNodeSelection,
    svg_label::FlowchartSvgLabelSidecar,
};
#[cfg(feature = "canonical-edge-paint")]
use crate::{
    node_geometry::{
        DoubleCircleGeometry, HexagonGeometry, LeanGeometry, LeanKind, StadiumGeometry, contour,
        fork_join_bar,
    },
    theme::FlowchartCompatibilityBinding,
};

#[cfg(feature = "canonical-edge-paint")]
use super::{
    CylinderBody, basic, rectangle,
    shapes::{PersonGeometry, organic_silhouette},
    subroutine,
};

#[cfg(feature = "canonical-edge-paint")]
pub(crate) struct CanonicalSilhouette<'a> {
    pub(crate) compatibility: &'a FlowchartCompatibilityBinding,
    pub(crate) label_size: Size,
    pub(crate) padding: f64,
    pub(crate) source: Option<&'a merman_model::families::flowchart::render_graph::RenderNode>,
}

pub(crate) fn native_node_silhouette(
    node: &LayoutNode,
    shape: FlowchartShape,
    selection: &PreparedNodeSelection,
    svg_labels: Option<&FlowchartSvgLabelSidecar>,
    swimlane: bool,
    #[cfg(feature = "canonical-edge-paint")] canonical: Option<CanonicalSilhouette<'_>>,
) -> Option<BezPath> {
    use FlowchartShape as S;

    let width = node.width;
    let height = node.height;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    #[cfg(feature = "canonical-edge-paint")]
    if let Some(geometry) = &canonical
        && !matches!(shape, S::Process | S::RoundedRectangle)
    {
        return geometry.silhouette(shape, node);
    }
    match shape {
        S::Process | S::RoundedRectangle => {
            let rect = svg_labels
                .and_then(|labels| {
                    FlowchartRectangleGeometry::from_sidecar(labels, &node.id, swimlane)
                })
                .unwrap_or_else(|| FlowchartRectangleGeometry::from_layout_node(node))
                .shape;
            #[cfg(feature = "canonical-edge-paint")]
            if let Some(geometry) = canonical
                && geometry.compatibility.look.is_hand_drawn()
            {
                let compatibility = geometry.compatibility;
                if shape == S::RoundedRectangle && compatibility.rounded_rect_radius_truthy {
                    let path = rectangle::rounded_rect_path_data(
                        rect.width(),
                        rect.height(),
                        &compatibility.rounded_rect_radius,
                    );
                    if let Ok(outline) = BezPath::from_svg(&path) {
                        return Some(outline);
                    }
                }
                return Some(Rect::from_center_size((0.0, 0.0), rect.size()).to_path(0.05));
            }
            let radius = selection.source_radii[0]
                .or_else(|| selection.native_radius.map(f64::from))
                .unwrap_or(0.0);
            Some(rect.to_rounded_rect(radius).to_path(0.05))
        }
        S::Stadium => Some(
            Rect::from_center_size((0.0, 0.0), (width, height))
                .to_rounded_rect(height / 2.0)
                .to_path(0.05),
        ),
        S::Circle | S::DoubleCircle => {
            Some(kurbo::Circle::new((0.0, 0.0), width.min(height) / 2.0).to_path(0.05))
        }
        S::Diamond => {
            let (dx, dy) = (width / 2.0, height / 2.0);
            let mut path = BezPath::new();
            path.move_to((0.5, -dy));
            path.line_to((0.5 + dx, 0.0));
            path.line_to((0.5, dy));
            path.line_to((0.5 - dx, 0.0));
            path.close_path();
            Some(path)
        }
        _ => None,
    }
}

#[cfg(feature = "canonical-edge-paint")]
impl CanonicalSilhouette<'_> {
    fn silhouette(&self, shape: FlowchartShape, node: &LayoutNode) -> Option<BezPath> {
        use FlowchartShape as S;

        let (width, height) = (node.width, node.height);
        let neo = self.compatibility.look.is_neo();
        let hand_drawn = self.compatibility.look.is_hand_drawn();
        let lean = |kind| {
            let geometry = LeanGeometry::from_bounds(kind, width, height);
            polygon(
                &geometry.points,
                (geometry.translate_x, geometry.translate_y),
            )
        };
        match shape {
            S::Stadium => {
                let geometry = StadiumGeometry { width, height };
                BezPath::from_svg(&basic::stadium_path(&geometry, hand_drawn)).ok()
            }
            S::Circle | S::DoubleCircle => {
                let diameter = width.min(height);
                let radius = if shape == S::DoubleCircle {
                    DoubleCircleGeometry::from_outer_diameter(diameter, neo).outer_radius
                } else {
                    diameter.max(1.0) / 2.0
                };
                Some(kurbo::Circle::new((0.0, 0.0), radius).to_path(0.05))
            }
            S::Diamond => {
                let (w, h) = (width.max(1.0), height.max(1.0));
                Some(polygon(&basic::diamond_points(w, h), (-w / 2.0, h / 2.0)))
            }
            S::ForkJoin => Some(fork_join_bar(width, height).to_path(0.05)),
            S::Cylinder => CylinderBody::vertical(width, height).silhouette(),
            S::LinedCylinder => CylinderBody::lined(width, height).0.silhouette(),
            S::HorizontalCylinder => CylinderBody::horizontal(
                self.label_size.width,
                self.label_size.height,
                self.padding,
                neo,
            )
            .0
            .silhouette(),
            S::Hexagon => {
                let hex = HexagonGeometry::from_bounds(width, height, neo);
                Some(polygon(&hex.points, (-hex.width / 2.0, hex.height / 2.0)))
            }
            S::LeanLeft => Some(lean(LeanKind::Left)),
            S::LeanRight => Some(lean(LeanKind::Right)),
            S::Trapezoid => Some(lean(LeanKind::Trapezoid)),
            S::InvertedTrapezoid => Some(lean(LeanKind::InvertedTrapezoid)),
            S::Subroutine => Some(subroutine::silhouette(width, height, hand_drawn).to_path(0.05)),
            S::Bang | S::Cloud => {
                organic_silhouette(shape == S::Cloud, self.label_size, self.padding)
            }
            S::Person => {
                PersonGeometry::from_sizes(Size::new(width, height), self.label_size, self.padding)
                    .silhouette(hand_drawn)
            }
            S::CrossedCircle | S::FilledCircle | S::FramedCircle | S::SmallCircle => {
                let radius = if shape == S::CrossedCircle {
                    crate::node_geometry::CROSSED_CIRCLE_RADIUS
                } else {
                    7.0
                };
                Some(kurbo::Circle::new((0.0, 0.0), radius).to_path(0.05))
            }
            S::CurvedTrapezoid
            | S::Delay
            | S::Document
            | S::Hourglass
            | S::LightningBolt
            | S::ManualFile
            | S::ManualInput
            | S::NotchedPentagon
            | S::NotchedRectangle
            | S::Odd
            | S::PaperTape
            | S::StackedDocument
            | S::StackedRectangle
            | S::Triangle => {
                use merman_render_core::graph_layout::contour::Outline;
                // These bodies use closed polygonal perimeters. Their measured port
                // contours already carry the painted translations and wave samples.
                let profile =
                    contour::from_paint_metrics(self.source?, node, self.padding, neo, None, None)
                        .ok()?;
                let Outline::Polygon(points) = profile.outline() else {
                    return None;
                };
                Some(polygon(points, (0.0, 0.0)))
            }
            _ => None,
        }
    }
}

#[cfg(feature = "canonical-edge-paint")]
fn polygon(points: &[(f64, f64)], (tx, ty): (f64, f64)) -> BezPath {
    let mut path = BezPath::new();
    let (first, rest) = points.split_first().expect("a silhouette has vertices");
    path.move_to((first.0 + tx, first.1 + ty));
    for &(x, y) in rest {
        path.line_to((x + tx, y + ty));
    }
    path.close_path();
    path
}

pub fn write_native_node_depth(
    out: &mut impl SvgOutput,
    filters: &mut elevation::DepthFilters,
    elevation: &Elevation,
    id: FlowchartDocumentId<'_>,
    silhouette: &BezPath,
    center: (f64, f64),
    work_meter: &OperationWorkMeter,
) -> Result<()> {
    work_meter.charge(silhouette.elements().len())?;
    let _ = filters.write_depth(out, elevation, &id.to_string(), silhouette, center);
    Ok(())
}
