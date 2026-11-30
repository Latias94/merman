use super::UsecaseEdgePlan;
#[cfg(feature = "layout-shoal")]
use kurbo::{BezPath, Point, Rect, Vec2};
#[cfg(any(feature = "layout-grid", feature = "layout-layered"))]
use merman_render_core::resources::OperationWorkMeter;
use merman_render_core::{
    Bounds, Error, LayoutPoint, Result, number_format::canonical_number as number,
    route_types::Marker, svg_output::SvgOutput, theme_svg::marker::CanonicalMarkerSpec,
    xml::escape_attr,
};
use merman_theme_contract::v2::MarkerStyle;
#[cfg(any(feature = "layout-grid", feature = "layout-layered"))]
use std::borrow::Cow;

pub(super) const RELATIONSHIP_DASH: u8 = 3;
const ARROW_SIZE: f64 = 8.0;
const GLYPH_SIZE: f64 = 10.0;

#[derive(Clone, Copy)]
pub(super) struct ThemedArrow {
    spec: CanonicalMarkerSpec,
    stem_radius: Option<f64>,
}

impl ThemedArrow {
    pub(super) fn routing(self) -> Marker {
        let mut marker = self.spec.routing();
        if let Some(radius) = self.stem_radius {
            marker.depth = marker.depth.max(stem_back(radius));
        }
        marker
    }

    pub(super) fn bounds(self, tip: [f64; 2], direction: [f64; 2]) -> Option<Bounds> {
        let head = self.spec.bounds(tip, direction)?;
        let Some(radius) = self.stem_radius else {
            return Some(head);
        };
        let [dx, dy] = direction;
        let length = dx.hypot(dy);
        let (u, v) = (dx / length, dy / length);
        let corners = [radius, stem_back(radius)].into_iter().flat_map(|back| {
            [-radius, radius].map(move |across| {
                (
                    tip[0] - u * back - v * across,
                    tip[1] - v * back + u * across,
                )
            })
        });
        Bounds::from_points(head.corner_points().into_iter().chain(corners))
    }

    pub(super) fn write_definition(
        self,
        out: &mut impl SvgOutput,
        id: &str,
        ink: &str,
    ) -> Result<()> {
        let marker_start = out.len();
        self.spec.write_definition(out, id, ink)?;
        if let Some(radius) = self.stem_radius {
            // Insert the dependency's solid stroke behind the shared arrowhead, in the same
            // marker so it follows both the arrow orientation and caption cutouts.
            let header = out.as_str()[marker_start..]
                .find('>')
                .map(|position| position + 1)
                .ok_or_else(|| Error::InvalidModel {
                    message: "missing Usecase marker element".into(),
                })?;
            out.observe_scanned_work(header)?;
            let scale = ARROW_SIZE / GLYPH_SIZE;
            let x = |setback| number(GLYPH_SIZE - setback / scale);
            let width = number(2.0 * radius / scale);
            let from = x(stem_back(radius));
            let to = x(radius);
            let ink = escape_attr(ink);
            let stem = format!(
                r#"<path d="M{from} 5H{to}" fill="none" stroke="{ink}" stroke-width="{width}" stroke-linecap="butt" stroke-dasharray="none"/>"#
            );
            let insertion = marker_start + header;
            out.replace_range(insertion..insertion, &stem)?;
        }
        Ok(())
    }
}

fn stem_back(radius: f64) -> f64 {
    // Cover a full dash gap with overlap, while the front stays behind the apex.
    f64::from(RELATIONSHIP_DASH) + 2.0 * radius
}

impl UsecaseEdgePlan {
    pub(super) fn themed_arrow(&self, start: bool, style: MarkerStyle) -> Option<ThemedArrow> {
        if self.marker_name(start) != Some("arrow_point") {
            return None;
        }
        let spec = CanonicalMarkerSpec::new(style, ARROW_SIZE, self.stroke_width())?;
        let stem_radius =
            (self.solid_marker_stem && style == MarkerStyle::Open).then(|| spec.routing().trim);
        Some(ThemedArrow { spec, stem_radius })
    }

    pub(super) fn legacy_marker_name(&self, start: bool, style: MarkerStyle) -> Option<&str> {
        self.marker_name(start)
            .filter(|name| *name != "arrow_point" || style == MarkerStyle::Classic)
    }

    pub(super) fn trim_themed_arrows(&self, points: &mut [LayoutPoint], style: MarkerStyle) {
        if points.len() < 2 || style == MarkerStyle::Classic {
            return;
        }
        let last = points.len() - 1;
        for (start, index, next) in [(true, 0, 1), (false, last, last - 1)] {
            let Some(spec) = self.themed_arrow(start, style) else {
                continue;
            };
            let dx = points[next].x - points[index].x;
            let dy = points[next].y - points[index].y;
            let length = dx.hypot(dy);
            if length > 0.0 {
                let ratio = (spec.routing().trim / length).min(0.5);
                points[index].x += dx * ratio;
                points[index].y += dy * ratio;
            }
        }
    }

    #[cfg(any(feature = "layout-grid", feature = "layout-layered"))]
    pub(super) fn points_with_themed_trim<'a>(
        &self,
        points: &'a [LayoutPoint],
        style: MarkerStyle,
        work: &OperationWorkMeter,
    ) -> Result<Cow<'a, [LayoutPoint]>> {
        if style != MarkerStyle::Open
            || (self.marker_name(true) != Some("arrow_point")
                && self.marker_name(false) != Some("arrow_point"))
        {
            return Ok(Cow::Borrowed(points));
        }
        work.charge_emit_work(points.len())?;
        let mut points = points.to_vec();
        self.trim_themed_arrows(&mut points, style);
        Ok(Cow::Owned(points))
    }
}

#[cfg(feature = "layout-shoal")]
pub struct UsecaseMarker {
    pub(super) shape: UsecaseMarkerShape,
}

#[cfg(feature = "layout-shoal")]
pub(super) enum UsecaseMarkerShape {
    Themed(ThemedArrow),
    Named(NamedMarker),
}

#[cfg(feature = "layout-shoal")]
impl UsecaseMarker {
    pub(super) fn for_edge(
        plan: &UsecaseEdgePlan,
        start: bool,
        neo: bool,
        style: MarkerStyle,
    ) -> Option<Self> {
        let shape = if let Some(marker) = plan.themed_arrow(start, style) {
            UsecaseMarkerShape::Themed(marker)
        } else {
            UsecaseMarkerShape::Named(NamedMarker::new(
                plan.marker_name(start)?,
                start,
                neo && !plan.animated,
            )?)
        };
        Some(Self { shape })
    }

    pub(super) fn is_extension(&self) -> bool {
        matches!(&self.shape, UsecaseMarkerShape::Named(marker) if marker.is_extension())
    }

    pub fn metrics(&self) -> Marker {
        match &self.shape {
            UsecaseMarkerShape::Themed(marker) => marker.routing(),
            UsecaseMarkerShape::Named(marker) => marker.metrics(),
        }
    }

    pub(super) fn contact_radius(&self) -> f64 {
        let metrics = self.metrics();
        (metrics.trim + metrics.depth).hypot(metrics.width / 2.0)
    }

    pub fn paint_bounds(&self, reference: &LayoutPoint, shoulder: &LayoutPoint) -> Rect {
        let reference = Point::new(reference.x, reference.y);
        let shoulder = Point::new(shoulder.x, shoulder.y);
        match &self.shape {
            UsecaseMarkerShape::Themed(marker) => marker
                .bounds(
                    [reference.x, reference.y],
                    [reference.x - shoulder.x, reference.y - shoulder.y],
                )
                .map_or_else(
                    || Rect::from_points(reference, reference),
                    |b| Rect::new(b.min_x, b.min_y, b.max_x, b.max_y),
                ),
            UsecaseMarkerShape::Named(marker) => marker.paint_bounds(reference, shoulder),
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Point,
    Circle,
    Cross,
    Extension,
}

#[cfg(feature = "layout-shoal")]
/// The explicitly named terminals and the classic arrow used with Shoal routing.
pub(super) struct NamedMarker {
    kind: Kind,
    start: bool,
    width: f64,
    height: f64,
    pub(super) stroke_width: f64,
    pub(super) ref_x: f64,
    footprint: Rect,
}

#[cfg(feature = "layout-shoal")]
impl NamedMarker {
    fn new(name: &str, start: bool, neo: bool) -> Option<Self> {
        let (kind, width, height, stroke_width) = match (name, neo, start) {
            ("arrow_point", false, _) => (Kind::Point, 8.0, 8.0, 0.8),
            ("arrow_point", true, true) => (Kind::Point, 11.5, 14.0, 0.0),
            ("arrow_point", true, false) => (Kind::Point, 10.5, 14.0 * 10.5 / 11.5, 0.0),
            ("arrow_circle", false, _) => (Kind::Circle, 11.0, 11.0, 1.1),
            ("arrow_circle", true, _) => (Kind::Circle, 14.0, 14.0, 0.0),
            ("arrow_cross", false, _) => (Kind::Cross, 9.0, 9.0, 2.0),
            ("arrow_cross", true, _) => (Kind::Cross, 10.4, 10.4, 2.0),
            ("extension", false, _) => (Kind::Extension, 17.0, 12.0, 1.0),
            ("extension", true, _) => (Kind::Extension, 8.0, 12.0, 2.0),
            _ => return None,
        };
        let stroke_radius = stroke_width / 2.0;
        let ref_x = match (kind, start) {
            (Kind::Extension, true) => width,
            (Kind::Extension, false) => 0.0,
            _ => width / 2.0,
        };
        Some(Self {
            kind,
            start,
            width,
            height,
            stroke_width,
            ref_x,
            footprint: Rect::new(0.0, 0.0, width, height).inflate(stroke_radius, stroke_radius),
        })
    }

    pub(super) fn name(&self) -> &'static str {
        match self.kind {
            Kind::Point => "point",
            Kind::Circle => "circle",
            Kind::Cross => "cross",
            Kind::Extension => "extension",
        }
    }

    pub(super) fn ref_y(&self) -> f64 {
        self.height / 2.0
    }

    pub(super) fn dimensions(&self) -> (f64, f64) {
        (self.footprint.width(), self.footprint.height())
    }

    pub(super) fn radius(&self) -> Option<f64> {
        (self.kind == Kind::Circle).then_some(self.width / 2.0)
    }

    pub(super) fn path(&self) -> BezPath {
        let mut path = BezPath::new();
        let (back, tip) = if self.start {
            (self.width, 0.0)
        } else {
            (0.0, self.width)
        };
        if self.kind == Kind::Cross {
            path.move_to((back, 0.0));
            path.line_to((tip, self.height));
            path.move_to((back, self.height));
            path.line_to((tip, 0.0));
        } else {
            path.move_to((back, 0.0));
            path.line_to((tip, self.ref_y()));
            path.line_to((back, self.height));
            path.close_path();
        }
        path
    }

    pub(super) fn is_extension(&self) -> bool {
        self.kind == Kind::Extension
    }

    fn metrics(&self) -> Marker {
        let before = self.ref_x - self.footprint.x0;
        let after = self.footprint.x1 - self.ref_x;
        let (trim, depth) = if self.start {
            (before, after)
        } else {
            (after, before)
        };
        Marker {
            trim,
            depth,
            width: self.footprint.height(),
        }
    }

    fn paint_bounds(&self, reference: Point, shoulder: Point) -> Rect {
        let along = if self.start {
            shoulder - reference
        } else {
            reference - shoulder
        }
        .normalize();
        let across = Vec2::new(-along.y, along.x);
        let mut bounds = Rect::from_points(reference, reference);
        for x in [self.footprint.x0, self.footprint.x1] {
            for y in [self.footprint.y0, self.footprint.y1] {
                let point = reference + along * (x - self.ref_x) + across * (y - self.ref_y());
                bounds = bounds.union_pt(point);
            }
        }
        bounds
    }
}
