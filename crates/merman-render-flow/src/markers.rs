//! Mermaid base and colored marker definitions shared by the three Flow SVG producers.

use std::fmt;

use merman_model::families::flowchart::render_graph::RenderEdge as FlowEdge;

use merman_render_core::svg_edge_parity::edge_path::neo_marker_mask_offset;
use merman_render_core::{
    number_format::canonical_number as number,
    svg_edge_parity::markers::{BaseEdgeMarkerKind, hierarchy_edge_marker_body},
    theme_svg::{
        marker::{CanonicalMarkerSpec, arrow_path},
        write_color,
    },
    xml::{escape_attr, escape_attr_display},
};
use merman_theme_contract::v2::{Color, MarkerStyle};

mod plan;

pub use plan::{FlowchartEdgeMarkers, FlowchartMarkerEmissionPlan, FlowchartMarkerSurface};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlowchartMarkerBase {
    PointStart,
    PointEnd,
    CircleStart,
    CircleEnd,
    CrossStart,
    CrossEnd,
    OpenArrowStart,
    OpenArrowEnd,
    HollowCircleStart,
    HollowCircleEnd,
}

impl FlowchartMarkerBase {
    pub const fn id_suffix(self) -> &'static str {
        match self {
            Self::PointStart => "pointStart",
            Self::PointEnd => "pointEnd",
            Self::CircleStart => "circleStart",
            Self::CircleEnd => "circleEnd",
            Self::CrossStart => "crossStart",
            Self::CrossEnd => "crossEnd",
            Self::OpenArrowStart => "openArrowStart",
            Self::OpenArrowEnd => "openArrowEnd",
            Self::HollowCircleStart => "hollowCircleStart",
            Self::HollowCircleEnd => "hollowCircleEnd",
        }
    }

    pub const fn supports_margin(self) -> bool {
        !matches!(
            self,
            Self::OpenArrowStart
                | Self::OpenArrowEnd
                | Self::HollowCircleStart
                | Self::HollowCircleEnd
        )
    }

    pub(crate) fn point_start(self) -> Option<bool> {
        match self {
            Self::PointStart => Some(true),
            Self::PointEnd => Some(false),
            _ => None,
        }
    }

    fn usage_bit(self, margin: bool) -> u32 {
        1 << (self as u32 * 2 + u32::from(margin))
    }
}

pub fn flowchart_edge_marker_end_base(edge: &FlowEdge) -> Option<FlowchartMarkerBase> {
    match edge.edge_type.as_deref() {
        Some("double_arrow_point") => Some(FlowchartMarkerBase::PointEnd),
        Some("double_arrow_circle") => Some(FlowchartMarkerBase::CircleEnd),
        Some("double_arrow_cross") => Some(FlowchartMarkerBase::CrossEnd),
        Some("arrow_point") => Some(FlowchartMarkerBase::PointEnd),
        Some("arrow_cross") => Some(FlowchartMarkerBase::CrossEnd),
        Some("arrow_circle") => Some(FlowchartMarkerBase::CircleEnd),
        Some("arrow_open_head") => Some(FlowchartMarkerBase::OpenArrowEnd),
        Some("arrow_hollow_circle") => Some(FlowchartMarkerBase::HollowCircleEnd),
        Some("arrow_open") => None,
        _ => Some(FlowchartMarkerBase::PointEnd),
    }
}

pub fn flowchart_edge_marker_start_base(edge: &FlowEdge) -> Option<FlowchartMarkerBase> {
    match edge.edge_type.as_deref() {
        Some("double_arrow_point") => Some(FlowchartMarkerBase::PointStart),
        Some("double_arrow_circle") => Some(FlowchartMarkerBase::CircleStart),
        Some("double_arrow_cross") => Some(FlowchartMarkerBase::CrossStart),
        _ => None,
    }
}

const AGENTFLOW_HIERARCHY_MARKERS: [(&str, &str); 2] = [
    ("hierarchyEnd", hierarchy_edge_marker_body(false)),
    ("hierarchyStart", hierarchy_edge_marker_body(true)),
];

#[derive(Debug, Clone, Copy)]
enum FlowchartMarkerPaint {
    None,
    Stroke,
    StrokeAndFill,
}

impl FlowchartMarkerPaint {
    fn color_scan_count(self) -> usize {
        match self {
            Self::None | Self::Stroke => 1,
            Self::StrokeAndFill => 2,
        }
    }

    fn push(self, out: &mut impl fmt::Write, color: &str, mode: FlowchartMarkerVariantMode) {
        let normalized = (mode == FlowchartMarkerVariantMode::AdaptiveInk)
            .then(|| Color::parse(color).ok())
            .flatten();
        let mut paint = |attribute| {
            if let Some(color) = normalized {
                let _ = out.write_char(' ');
                let _ = write_color(out, attribute, color, 1.0);
            } else {
                let _ = write!(out, r#" {attribute}="{}""#, escape_attr_display(color));
            }
        };
        match self {
            Self::None => {}
            Self::Stroke => paint("stroke"),
            Self::StrokeAndFill => {
                paint("stroke");
                paint("fill");
            }
        }
    }
}

/// The bounded shaft width for a scaled point marker. The default keeps the original geometry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlowchartPointMarkerWidth(
    #[cfg(any(feature = "canonical-edge-paint", test))] Option<u32>,
);

impl FlowchartPointMarkerWidth {
    const BASE_STROKE_WIDTH: f32 = 3.0;
    const MAX_STROKE_WIDTH: f32 = 4.0 * Self::BASE_STROKE_WIDTH;

    #[cfg(any(feature = "canonical-edge-paint", test))]
    pub(crate) fn new(width: f32) -> Self {
        if width.is_finite() && width > Self::BASE_STROKE_WIDTH {
            Self(Some(width.min(Self::MAX_STROKE_WIDTH).to_bits()))
        } else {
            Self::default()
        }
    }

    #[cfg(any(feature = "canonical-edge-paint", test))]
    pub(crate) fn themed(width: f32) -> Self {
        if width.is_finite() && width >= 0.0 && width != Self::BASE_STROKE_WIDTH {
            Self(Some((width + 0.0).to_bits()))
        } else {
            Self::default()
        }
    }

    fn stroke_width(self) -> f32 {
        #[cfg(any(feature = "canonical-edge-paint", test))]
        if let Some(width) = self.0 {
            return f32::from_bits(width);
        }
        Self::BASE_STROKE_WIDTH
    }

    fn scale(self) -> f64 {
        let width = self
            .stroke_width()
            .clamp(Self::BASE_STROKE_WIDTH, Self::MAX_STROKE_WIDTH);
        f64::from(width) / f64::from(Self::BASE_STROKE_WIDTH)
    }
}

pub(crate) fn themed_point_marker(
    style: MarkerStyle,
    width: FlowchartPointMarkerWidth,
) -> Option<CanonicalMarkerSpec> {
    CanonicalMarkerSpec::new(style, 8.0 * width.scale(), f64::from(width.stroke_width()))
}

#[derive(Debug, Clone, Copy)]
pub struct FlowchartMarkerShapeSpec {
    base: FlowchartMarkerBase,
    margin: bool,
    marker_class: &'static str,
    shape: &'static str,
    paint: FlowchartMarkerPaint,
    pub viewport: FlowchartMarkerViewport,
}

#[derive(Debug, Clone, Copy)]
pub struct FlowchartMarkerViewport {
    pub view_box: [f64; 2],
    pub reference: [f64; 2],
    pub size: [f64; 2],
}

impl FlowchartMarkerShapeSpec {
    pub(crate) fn native_circle_viewport(self) -> Option<FlowchartMarkerViewport> {
        let start = match self.base {
            FlowchartMarkerBase::CircleStart => true,
            FlowchartMarkerBase::CircleEnd => false,
            _ => return None,
        };
        const DIAMETER: f64 = 10.0;
        let mut viewport = self.viewport;
        viewport.size = [DIAMETER; 2];
        if self.margin {
            // The shaft is masked near the node. Give it a pixel of overlap with the dot.
            let gap = neo_marker_mask_offset(Some("arrow_circle")) - DIAMETER + 1.0;
            viewport.reference[0] = if start { -gap } else { DIAMETER + gap };
        }
        Some(viewport)
    }
}

impl FlowchartMarkerViewport {
    fn view_box_scale(self) -> f64 {
        (self.size[0] / self.view_box[0]).min(self.size[1] / self.view_box[1])
    }

    #[cfg(any(feature = "canonical-edge-paint", feature = "rough-svg", test))]
    pub(crate) fn point_tip_outset(self, base: FlowchartMarkerBase) -> f64 {
        base.point_start().map_or(0.0, |start| {
            let x = if start {
                self.reference[0]
            } else {
                self.view_box[0] - self.reference[0]
            };
            x * self.view_box_scale()
        })
    }

    pub fn rotation_radius(self) -> f64 {
        // All built-in markers use a zero-origin viewBox and the SVG default
        // xMidYMid meet mapping. The default hidden overflow clips to this viewport.
        let scale = self.view_box_scale();
        let reference_x =
            self.reference[0] * scale + (self.size[0] - self.view_box[0] * scale) / 2.0;
        let reference_y =
            self.reference[1] * scale + (self.size[1] - self.view_box[1] * scale) / 2.0;
        // The farthest viewport corner bounds the marker under any path tangent rotation.
        reference_x
            .abs()
            .max((self.size[0] - reference_x).abs())
            .hypot(reference_y.abs().max((self.size[1] - reference_y).abs()))
    }
}

impl FlowchartMarkerShapeSpec {
    #[cfg(any(feature = "canonical-edge-paint", feature = "rough-svg", test))]
    pub(crate) fn viewport_for(
        self,
        point_width: FlowchartPointMarkerWidth,
    ) -> FlowchartMarkerViewport {
        let mut viewport = self.viewport;
        if point_width != FlowchartPointMarkerWidth::default()
            && let Some(start) = self.base.point_start()
        {
            let scale = point_width.scale();
            viewport.size = viewport.size.map(|size| size * scale);
            if self.margin {
                // The Neo shaft already masks a fixed run at each marker. Move the reference
                // back by the additional scaled run so the shaft meets the wider shoulders.
                let extra_run = neo_marker_mask_offset(Some("arrow_point")) * (scale - 1.0);
                let offset = extra_run / viewport.view_box_scale();
                viewport.reference[0] += if start { offset } else { -offset };
            }
        }
        viewport
    }
}

fn write_marker_shape(
    out: &mut impl fmt::Write,
    spec: &FlowchartMarkerShapeSpec,
    (style, canonical): (MarkerStyle, bool),
    point_width: FlowchartPointMarkerWidth,
) {
    if style != MarkerStyle::Classic
        && let Some(viewport) = spec.native_circle_viewport()
    {
        write_marker_viewport(out, viewport);
        let (_, shape) = spec.shape.split_once('>').expect("circle marker viewport");
        let _ = out.write_str(shape);
        return;
    }
    let path = arrow_path(style);
    let Some(start) = spec
        .base
        .point_start()
        .filter(|_| path.is_some() || point_width != FlowchartPointMarkerWidth::default())
    else {
        let _ = out.write_str(spec.shape);
        return;
    };
    if canonical && let Some(marker) = themed_point_marker(style, point_width) {
        marker.write_inherited_shape(out);
        return;
    }

    #[cfg(any(feature = "canonical-edge-paint", test))]
    let viewport = spec.viewport_for(point_width);
    #[cfg(not(any(feature = "canonical-edge-paint", test)))]
    let viewport = spec.viewport;
    write_marker_viewport(out, viewport);
    let Some(path) = path else {
        let (_, shape) = spec.shape.split_once('>').expect("point marker viewport");
        let _ = out.write_str(shape);
        return;
    };
    let [width, height] = viewport.view_box;
    let (translate, scale) = if start { (width, -width) } else { (0.0, width) };
    let _ = write!(
        out,
        r#"<path d="{path}" transform="matrix({} 0 0 {} {} 0)" class="arrowMarkerPath" style="stroke-width: 1; stroke-dasharray: 1, 0;"#,
        number(scale / 10.0),
        number(height / 10.0),
        number(translate),
    );
    if style == MarkerStyle::Open {
        let _ = out.write_str(" fill: none; stroke-linecap: round; stroke-linejoin: round;");
    }
    let _ = out.write_char('"');
}

fn write_marker_viewport(out: &mut impl fmt::Write, viewport: FlowchartMarkerViewport) {
    let [width, height] = viewport.view_box;
    let [reference_x, reference_y] = viewport.reference;
    let [marker_width, marker_height] = viewport.size;
    let _ = write!(
        out,
        r#" viewBox="0 0 {} {}" refX="{}" refY="{}" markerUnits="userSpaceOnUse" markerWidth="{}" markerHeight="{}" orient="auto">"#,
        number(width),
        number(height),
        number(reference_x),
        number(reference_y),
        number(marker_width),
        number(marker_height),
    );
}

pub const CLASSIC_POINT_END_VIEW_BOX: [f64; 2] = [10.0, 10.0];

const FLOWCHART_MARKER_SHAPE_SPECS: [FlowchartMarkerShapeSpec; 12] = [
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::PointEnd,
        margin: false,
        marker_class: "marker",
        shape: BaseEdgeMarkerKind::PointEnd.shape_fragment(),
        paint: FlowchartMarkerPaint::StrokeAndFill,
        viewport: FlowchartMarkerViewport {
            view_box: CLASSIC_POINT_END_VIEW_BOX,
            reference: [5.0, 5.0],
            size: [8.0, 8.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::PointStart,
        margin: false,
        marker_class: "marker",
        shape: BaseEdgeMarkerKind::PointStart.shape_fragment(),
        paint: FlowchartMarkerPaint::StrokeAndFill,
        viewport: FlowchartMarkerViewport {
            view_box: [10.0, 10.0],
            reference: [4.5, 5.0],
            size: [8.0, 8.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::PointEnd,
        margin: true,
        marker_class: "marker",
        shape: BaseEdgeMarkerKind::PointEndMargin.shape_fragment(),
        paint: FlowchartMarkerPaint::StrokeAndFill,
        viewport: FlowchartMarkerViewport {
            view_box: [11.5, 14.0],
            reference: [11.5, 7.0],
            size: [10.5, 14.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::PointStart,
        margin: true,
        marker_class: "marker",
        shape: BaseEdgeMarkerKind::PointStartMargin.shape_fragment(),
        paint: FlowchartMarkerPaint::None,
        viewport: FlowchartMarkerViewport {
            view_box: [11.5, 14.0],
            reference: [1.0, 7.0],
            size: [11.5, 14.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::CircleEnd,
        margin: false,
        marker_class: "marker",
        shape: BaseEdgeMarkerKind::CircleEnd.shape_fragment(),
        paint: FlowchartMarkerPaint::Stroke,
        viewport: FlowchartMarkerViewport {
            view_box: [10.0, 10.0],
            reference: [11.0, 5.0],
            size: [11.0, 11.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::CircleStart,
        margin: false,
        marker_class: "marker",
        shape: BaseEdgeMarkerKind::CircleStart.shape_fragment(),
        paint: FlowchartMarkerPaint::Stroke,
        viewport: FlowchartMarkerViewport {
            view_box: [10.0, 10.0],
            reference: [-1.0, 5.0],
            size: [11.0, 11.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::CircleEnd,
        margin: true,
        marker_class: "marker",
        shape: BaseEdgeMarkerKind::CircleEndMargin.shape_fragment(),
        paint: FlowchartMarkerPaint::Stroke,
        viewport: FlowchartMarkerViewport {
            view_box: [10.0, 10.0],
            reference: [12.25, 5.0],
            size: [14.0, 14.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::CircleStart,
        margin: true,
        marker_class: "marker",
        shape: BaseEdgeMarkerKind::CircleStartMargin.shape_fragment(),
        paint: FlowchartMarkerPaint::Stroke,
        viewport: FlowchartMarkerViewport {
            view_box: [10.0, 10.0],
            reference: [-2.0, 5.0],
            size: [14.0, 14.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::CrossEnd,
        margin: false,
        marker_class: "marker cross",
        shape: BaseEdgeMarkerKind::CrossEnd.shape_fragment(),
        paint: FlowchartMarkerPaint::Stroke,
        viewport: FlowchartMarkerViewport {
            view_box: [11.0, 11.0],
            reference: [12.0, 5.2],
            size: [11.0, 11.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::CrossStart,
        margin: false,
        marker_class: "marker cross",
        shape: BaseEdgeMarkerKind::CrossStart.shape_fragment(),
        paint: FlowchartMarkerPaint::Stroke,
        viewport: FlowchartMarkerViewport {
            view_box: [11.0, 11.0],
            reference: [-1.0, 5.2],
            size: [11.0, 11.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::CrossEnd,
        margin: true,
        marker_class: "marker cross",
        shape: BaseEdgeMarkerKind::CrossEndMargin.shape_fragment(),
        paint: FlowchartMarkerPaint::Stroke,
        viewport: FlowchartMarkerViewport {
            view_box: [15.0, 15.0],
            reference: [17.7, 7.5],
            size: [12.0, 12.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::CrossStart,
        margin: true,
        marker_class: "marker cross",
        shape: BaseEdgeMarkerKind::CrossStartMargin.shape_fragment(),
        paint: FlowchartMarkerPaint::Stroke,
        viewport: FlowchartMarkerViewport {
            view_box: [15.0, 15.0],
            reference: [-3.5, 7.5],
            size: [12.0, 12.0],
        },
    },
];

const BPMN_MARKER_SHAPE_SPECS: [FlowchartMarkerShapeSpec; 4] = [
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::OpenArrowEnd,
        margin: false,
        marker_class: "marker openArrow",
        shape: r#" viewBox="0 0 12 12" refX="11" refY="6" markerUnits="userSpaceOnUse" markerWidth="12" markerHeight="12" orient="auto"><path d="M 1 1 L 11 6 L 1 11" class="arrowMarkerPath" style="stroke-width: 1.4; stroke-linecap: round; stroke-linejoin: round; stroke-dasharray: 1, 0; fill: none;""#,
        paint: FlowchartMarkerPaint::Stroke,
        viewport: FlowchartMarkerViewport {
            view_box: [12.0, 12.0],
            reference: [11.0, 6.0],
            size: [12.0, 12.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::OpenArrowStart,
        margin: false,
        marker_class: "marker openArrow",
        shape: r#" viewBox="0 0 12 12" refX="1" refY="6" markerUnits="userSpaceOnUse" markerWidth="12" markerHeight="12" orient="auto"><path d="M 11 1 L 1 6 L 11 11" class="arrowMarkerPath" style="stroke-width: 1.4; stroke-linecap: round; stroke-linejoin: round; stroke-dasharray: 1, 0; fill: none;""#,
        paint: FlowchartMarkerPaint::Stroke,
        viewport: FlowchartMarkerViewport {
            view_box: [12.0, 12.0],
            reference: [1.0, 6.0],
            size: [12.0, 12.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::HollowCircleStart,
        margin: false,
        marker_class: "marker hollowCircle",
        shape: r#" viewBox="0 0 10 10" refX="0" refY="5" markerUnits="userSpaceOnUse" markerWidth="10" markerHeight="10" orient="auto"><circle cx="5" cy="5" r="3.6" class="arrowMarkerPath" style="stroke-width: 1.4; stroke-dasharray: 1, 0; fill: none;""#,
        paint: FlowchartMarkerPaint::Stroke,
        viewport: FlowchartMarkerViewport {
            view_box: [10.0, 10.0],
            reference: [0.0, 5.0],
            size: [10.0, 10.0],
        },
    },
    FlowchartMarkerShapeSpec {
        base: FlowchartMarkerBase::HollowCircleEnd,
        margin: false,
        marker_class: "marker hollowCircle",
        shape: r#" viewBox="0 0 10 10" refX="10" refY="5" markerUnits="userSpaceOnUse" markerWidth="10" markerHeight="10" orient="auto"><circle cx="5" cy="5" r="3.6" class="arrowMarkerPath" style="stroke-width: 1.4; stroke-dasharray: 1, 0; fill: none;""#,
        paint: FlowchartMarkerPaint::Stroke,
        viewport: FlowchartMarkerViewport {
            view_box: [10.0, 10.0],
            reference: [10.0, 5.0],
            size: [10.0, 10.0],
        },
    },
];

pub fn flowchart_marker_shape_spec(
    base: FlowchartMarkerBase,
    margin: bool,
) -> &'static FlowchartMarkerShapeSpec {
    let margin = margin && base.supports_margin();
    FLOWCHART_MARKER_SHAPE_SPECS
        .iter()
        .chain(BPMN_MARKER_SHAPE_SPECS.iter())
        .find(|spec| spec.base == base && spec.margin == margin)
        .expect("Flowchart marker shape descriptor")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum FlowchartMarkerVariantMode {
    Source,
    AdaptiveInk,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FlowchartMarkerVariantKey {
    base: FlowchartMarkerBase,
    margin: bool,
    color_id: String,
    mode: FlowchartMarkerVariantMode,
    point_width: FlowchartPointMarkerWidth,
}

impl FlowchartMarkerVariantKey {
    fn color_scan_count(&self) -> usize {
        self.paint().color_scan_count()
    }

    fn paint(&self) -> FlowchartMarkerPaint {
        match self.mode {
            FlowchartMarkerVariantMode::AdaptiveInk
                if matches!(
                    self.base,
                    FlowchartMarkerBase::PointStart
                        | FlowchartMarkerBase::PointEnd
                        | FlowchartMarkerBase::CircleStart
                        | FlowchartMarkerBase::CircleEnd
                ) =>
            {
                FlowchartMarkerPaint::StrokeAndFill
            }
            FlowchartMarkerVariantMode::Source | FlowchartMarkerVariantMode::AdaptiveInk => {
                flowchart_marker_shape_spec(self.base, self.margin).paint
            }
        }
    }
}

fn base_marker_count(diagram_type: &str, bpmn_markers: bool) -> usize {
    FLOWCHART_MARKER_SHAPE_SPECS.len()
        + if bpmn_markers {
            BPMN_MARKER_SHAPE_SPECS.len()
        } else {
            0
        }
        + if diagram_type == "agentflow" {
            AGENTFLOW_HIERARCHY_MARKERS.len()
        } else {
            0
        }
}

/// Uses the same definition order for byte counting and emission.
fn push_base_markers(
    out: &mut impl fmt::Write,
    diagram_id: &str,
    diagram_type: &str,
    marker_style: (MarkerStyle, bool),
    bpmn_markers: bool,
    used_markers: Option<u32>,
) {
    if used_markers == Some(0) {
        return;
    }
    if used_markers.is_some() {
        let _ = out.write_str("<defs>");
    }
    let id = escape_attr(diagram_id);
    let ty = escape_attr(diagram_type);
    for spec in FLOWCHART_MARKER_SHAPE_SPECS {
        if used_markers.is_some_and(|used| used & spec.base.usage_bit(spec.margin) == 0) {
            continue;
        }
        let _ = write!(
            out,
            r#"<marker id="{}_{}-{}"#,
            id.as_str(),
            ty.as_str(),
            spec.base.id_suffix()
        );
        if spec.margin {
            let _ = out.write_str("-margin");
        }
        let _ = write!(out, r#"" class="{} {}""#, spec.marker_class, ty.as_str());
        write_marker_shape(
            out,
            &spec,
            marker_style,
            FlowchartPointMarkerWidth::default(),
        );
        let _ = out.write_str("/></marker>");
    }
    if diagram_type == "agentflow" && used_markers.is_none() {
        // Mermaid eagerly registers these after the ordinary marker set, even without
        // hierarchy edges. Keep them on the same namespace and resource-budget path.
        for (suffix, shape) in AGENTFLOW_HIERARCHY_MARKERS {
            let _ = write!(
                out,
                r#"<marker id="{id}_{ty}-{suffix}" class="marker hierarchy {ty}"{shape}"#,
            );
        }
    }
    if bpmn_markers {
        push_bpmn_markers(out, diagram_id, diagram_type, used_markers);
    }
    if used_markers.is_some() {
        let _ = out.write_str("</defs>");
    }
}

fn push_bpmn_markers(
    out: &mut impl fmt::Write,
    diagram_id: &str,
    diagram_type: &str,
    used_markers: Option<u32>,
) {
    for spec in BPMN_MARKER_SHAPE_SPECS {
        if used_markers.is_some_and(|used| used & spec.base.usage_bit(false) == 0) {
            continue;
        }
        let _ = write!(
            out,
            r#"<marker id="{}_{}-{}" class="{} {}"{}/></marker>"#,
            escape_attr_display(diagram_id),
            escape_attr_display(diagram_type),
            spec.base.id_suffix(),
            spec.marker_class,
            escape_attr_display(diagram_type),
            spec.shape,
        );
    }
}

#[inline]
fn write_flowchart_marker_id_xml(
    out: &mut impl fmt::Write,
    diagram_id: &str,
    diagram_type: &str,
    base: FlowchartMarkerBase,
    margin: bool,
    color_id: Option<&str>,
    point_width: FlowchartPointMarkerWidth,
) {
    let _ = write!(out, "{}", escape_attr_display(diagram_id));
    let _ = out.write_char('_');
    let _ = write!(out, "{}", escape_attr_display(diagram_type));
    let _ = out.write_char('-');
    let _ = out.write_str(base.id_suffix());
    if margin {
        let _ = out.write_str("-margin");
    }
    #[cfg(any(feature = "canonical-edge-paint", test))]
    if let Some(width) = point_width.0 {
        let _ = write!(out, "-width-{width:x}");
    }
    #[cfg(not(any(feature = "canonical-edge-paint", test)))]
    let _ = point_width;

    let Some(color_id) = color_id.filter(|id| !id.is_empty()) else {
        return;
    };
    let _ = out.write_char('_');
    let _ = out.write_str(color_id);
}

/// Writes one complete source or adaptive-ink marker using the caller's admitted paint.
fn push_colored_marker(
    out: &mut impl fmt::Write,
    diagram_id: &str,
    diagram_type: &str,
    key: &FlowchartMarkerVariantKey,
    color: Option<&str>,
    marker_style: (MarkerStyle, bool),
) {
    let spec = flowchart_marker_shape_spec(key.base, key.margin);

    let _ = out.write_str(r#"<marker id=""#);
    write_flowchart_marker_id_xml(
        out,
        diagram_id,
        diagram_type,
        key.base,
        key.margin,
        Some(key.color_id.as_str()),
        key.point_width,
    );
    let _ = write!(
        out,
        r#"" class="{} {}""#,
        spec.marker_class,
        escape_attr_display(diagram_type)
    );
    write_marker_shape(out, spec, marker_style, key.point_width);
    if let Some(color) = color {
        key.paint().push(out, color, key.mode);
    }
    let _ = out.write_str("/></marker>");
}
