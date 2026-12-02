use euclid::default::Size2D;
use kurbo::{PathSeg, Rect, Shape};
use merman_model::families::c4::C4DiagramModel;
use merman_render_core::{Bounds, LayoutPoint};
use merman_theme_contract::v2::Color;

use super::{
    C4BoundaryLayout, C4DiagramLayout, C4LayoutSettings, C4RelLayout, C4ShapeLayout,
    C4TextBlockLayout,
};

/// The placed C4 facts used by SVG emission when the facade selects Shoal.
#[derive(Debug)]
pub struct C4RoutedGeometry {
    pub boundary_titles: Vec<Option<C4RoutedBoundaryTitle>>,
    pub relations: Vec<C4RoutedRelation>,
}

#[derive(Debug)]
pub struct C4RoutedBoundaryTitle {
    pub bounds: Rect,
    pub struck: bool,
}

#[derive(Debug)]
pub struct C4RoutedRelation {
    pub id: String,
    pub path: String,
    pub points: Vec<LayoutPoint>,
    pub label_origin: Option<LayoutPoint>,
    /// SVG-only endpoint reference for a caption placed outside the drawing.
    pub label_reference: Option<Box<C4TextBlockLayout>>,
    pub shaft_cutout: Option<Rect>,
}

/// A shaft run as painted, with its tight bounds for spatial queries.
#[doc(hidden)]
#[derive(Debug)]
pub struct C4ShaftSegment {
    pub path: PathSeg,
    pub bounds: Rect,
}

impl C4ShaftSegment {
    #[inline]
    pub fn new(path: PathSeg) -> Self {
        Self {
            bounds: path.bounding_box(),
            path,
        }
    }
}

/// Shaft geometry shared by the Shoal label index and SVG paint.
#[doc(hidden)]
#[derive(Debug)]
pub struct C4PaintedShaft {
    pub bounds: Rect,
    pub segments: Vec<C4ShaftSegment>,
    pub markers: [Option<Rect>; 2],
}

/// Borrowed routes and their optional recorded paint, indexed in relation order.
#[doc(hidden)]
pub struct C4ShoalSvgRoutes<'a> {
    pub(super) routes: &'a C4RoutedGeometry,
    pub(super) shafts: Option<&'a [C4PaintedShaft]>,
    pub(super) viewport_padding: Option<[f64; 2]>,
    pub(super) canvas_background: Option<Color>,
}

impl<'a> C4ShoalSvgRoutes<'a> {
    pub const fn new(routes: &'a C4RoutedGeometry, shafts: &'a [C4PaintedShaft]) -> Self {
        Self {
            routes,
            shafts: Some(shafts),
            viewport_padding: None,
            canvas_background: None,
        }
    }

    pub const fn with_viewport_padding(mut self, padding: Option<[f64; 2]>) -> Self {
        self.viewport_padding = padding;
        self
    }

    pub const fn with_canvas_background(mut self, background: Option<Color>) -> Self {
        self.canvas_background = background;
        self
    }
}

impl<'a> From<&'a C4RoutedGeometry> for C4ShoalSvgRoutes<'a> {
    fn from(routes: &'a C4RoutedGeometry) -> Self {
        Self {
            routes,
            shafts: None,
            viewport_padding: None,
            canvas_background: None,
        }
    }
}

impl C4DiagramLayout {
    /// Projects placed geometry into the existing public layout shape.
    #[allow(
        clippy::too_many_arguments,
        reason = "C4 layout keeps its measured and placed inputs explicit."
    )]
    pub fn from_routed(
        model: &C4DiagramModel,
        config: &C4LayoutSettings,
        bounds: Bounds,
        ink_size: Size2D<f64>,
        container: Size2D<f64>,
        screen_available_width: Option<f64>,
        boundaries: Vec<C4BoundaryLayout>,
        shapes: Vec<C4ShapeLayout>,
        rels: Vec<C4RelLayout>,
    ) -> Self {
        Self {
            bounds: Some(bounds),
            width: ink_size.width + 2.0 * config.diagram_margin_x,
            height: ink_size.height + 2.0 * config.diagram_margin_y,
            container_width: container.width,
            container_height: container.height,
            screen_available_width,
            c4_type: model.c4_type.clone(),
            title: model.title.clone(),
            use_max_width: config.use_max_width,
            boundaries,
            shapes,
            rels,
        }
    }
}
