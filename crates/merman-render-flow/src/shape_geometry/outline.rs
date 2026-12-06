#[cfg(all(
    feature = "layout-shoal-flat",
    feature = "native-compact",
    any(feature = "diagram-agentflow", feature = "diagram-flowchart")
))]
use kurbo::ParamCurveNearest;
use kurbo::{Arc, CubicBez, Line, ParamCurve, Point, QuadBez, Rect, Shape, SvgArc, Vec2};

use super::{FlowchartShapeBoundary as Boundary, FlowchartShapeCommand as Command};

#[cfg(all(
    feature = "canonical-edge-paint",
    any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    )
))]
impl super::FlowchartShapeGeometry {
    pub(crate) fn painted_outer_bounds(
        &self,
        slot: Rect,
        work: merman_render_core::route_paint::RoutePaintWork<'_>,
    ) -> merman_render_core::Result<Rect> {
        use super::FlowchartDecorationPaint;

        let details = self
            .decorations
            .iter()
            .filter_map(|detail| match &detail.paint {
                FlowchartDecorationPaint::Stroke { geometry, .. }
                | FlowchartDecorationPaint::Fill { geometry }
                | FlowchartDecorationPaint::Layer { geometry } => Some(geometry),
                FlowchartDecorationPaint::Glyph { .. } => None,
            });
        self.boundary
            .iter()
            .chain(details)
            .try_fold(slot, |bounds, shape| {
                work.charge(shape.work_units())?;
                Ok(shape.bounds().map_or(bounds, |shape| bounds.union(shape)))
            })
    }
}

impl Boundary {
    #[cfg(all(
        feature = "native-compact",
        any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
        any(
            feature = "layout-dagre",
            feature = "layout-elk",
            feature = "layout-shoal-flat"
        )
    ))]
    pub(crate) fn part_count(&self) -> usize {
        match self {
            Self::Compound { parts } => parts.iter().map(Self::part_count).sum(),
            _ => 1,
        }
    }

    #[cfg(all(
        any(feature = "canonical-edge-paint", feature = "native-compact"),
        any(
            feature = "diagram-agentflow",
            feature = "diagram-flowchart",
            feature = "diagram-swimlane"
        )
    ))]
    pub(crate) fn work_units(&self) -> usize {
        match self {
            Self::Polygon { points } => 1 + points.len(),
            Self::Path { commands } => 1 + commands.len(),
            Self::Compound { parts } => 1 + parts.iter().map(Self::work_units).sum::<usize>(),
            Self::Rect { rx, ry, .. } if rx != ry => 1 + RECT_COMMANDS,
            _ => 1,
        }
    }

    pub(crate) fn bounds(&self) -> Option<Rect> {
        match self {
            Self::Rect { bounds, .. } => Some(bounds.rect()),
            Self::Circle { cx, cy, radius } => Some(ellipse_bounds(*cx, *cy, *radius, *radius)),
            Self::Ellipse { cx, cy, rx, ry } => Some(ellipse_bounds(*cx, *cy, *rx, *ry)),
            Self::Polygon { points } => points
                .iter()
                .copied()
                .map(point)
                .map(|point| Rect::from_points(point, point))
                .reduce(|bounds, next| bounds.union(next)),
            Self::Path { commands } => {
                let mut bounds = None::<Rect>;
                visit_segments(commands, |part| {
                    let extent = part.bounds();
                    bounds = Some(bounds.map_or(extent, |bounds| bounds.union(extent)));
                    false
                });
                bounds
            }
            Self::Compound { parts } => parts
                .iter()
                .filter_map(Self::bounds)
                .reduce(|bounds, next| bounds.union(next)),
        }
    }

    #[cfg(all(
        feature = "layout-shoal-flat",
        feature = "native-compact",
        any(feature = "diagram-agentflow", feature = "diagram-flowchart")
    ))]
    pub(crate) fn touches(&self, contact: Point, tolerance: f64) -> bool {
        match self {
            Self::Rect { bounds, rx, ry } => {
                let rect = bounds.rect();
                if *rx == 0.0 && *ry == 0.0 {
                    // Test the nearer horizontal face first using the original segment
                    // and distance calculation. Corners and side contacts still use
                    // the full outline when this segment doesn't admit the point.
                    let face = if (contact.y - rect.y0).abs() < (contact.y - rect.y1).abs() {
                        Line::new((rect.x0, rect.y0), (rect.x1, rect.y0))
                    } else {
                        Line::new((rect.x1, rect.y1), (rect.x0, rect.y1))
                    };
                    if Segment::Line(face).touches(contact, tolerance) {
                        return true;
                    }
                }
                visit_segments(&rectangle_commands(rect, *rx, *ry), |segment| {
                    segment.touches(contact, tolerance)
                })
            }
            Self::Circle { cx, cy, radius } => {
                (contact.distance(Point::new(*cx, *cy)) - radius).abs() <= tolerance
            }
            Self::Ellipse { cx, cy, rx, ry } => {
                let angle = ((contact.y - cy) / ry).atan2((contact.x - cx) / rx);
                contact.distance(Point::new(cx + rx * angle.cos(), cy + ry * angle.sin()))
                    <= tolerance
            }
            Self::Polygon { points } => {
                points
                    .iter()
                    .zip(points.iter().cycle().skip(1))
                    .any(|(&from, &to)| {
                        Segment::Line(Line::new(point(from), point(to))).touches(contact, tolerance)
                    })
            }
            Self::Path { commands } => {
                visit_segments(commands, |segment| segment.touches(contact, tolerance))
            }
            Self::Compound { parts } => parts.iter().any(|part| part.touches(contact, tolerance)),
        }
    }
}

fn point([x, y]: [f64; 2]) -> Point {
    Point::new(x, y)
}

fn ellipse_bounds(cx: f64, cy: f64, rx: f64, ry: f64) -> Rect {
    Rect::new(cx - rx, cy - ry, cx + rx, cy + ry)
}

const RECT_COMMANDS: usize = 10;

#[cfg(any(
    all(feature = "lean-flowchart", feature = "layout-shoal-flat"),
    all(
        feature = "native-compact",
        any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
        any(
            feature = "layout-dagre",
            feature = "layout-elk",
            feature = "layout-shoal-flat"
        )
    )
))]
pub(crate) fn rectangle_commands(rect: Rect, rx: f64, ry: f64) -> [Command; RECT_COMMANDS] {
    let Rect { x0, y0, x1, y1 } = rect;
    [
        Command::moveto(x0 + rx, y0),
        Command::line(x1 - rx, y0),
        Command::arc(rx, ry, true, [x1, y0 + ry]),
        Command::line(x1, y1 - ry),
        Command::arc(rx, ry, true, [x1 - rx, y1]),
        Command::line(x0 + rx, y1),
        Command::arc(rx, ry, true, [x0, y1 - ry]),
        Command::line(x0, y0 + ry),
        Command::arc(rx, ry, true, [x0 + rx, y0]),
        Command::Close,
    ]
}

enum Segment {
    Line(Line),
    Quad(QuadBez),
    Cubic(CubicBez),
    Arc(SvgArc),
}

impl Segment {
    fn bounds(&self) -> Rect {
        match self {
            Self::Line(line) => line.bounding_box(),
            Self::Quad(curve) => curve.bounding_box(),
            Self::Cubic(curve) => curve.bounding_box(),
            Self::Arc(svg) => {
                let mut bounds = Rect::from_points(svg.from, svg.to);
                if let Some(arc) = Arc::from_svg_arc(svg) {
                    let (sin, cos) = arc.x_rotation.sin_cos();
                    let x = (-arc.radii.y * sin).atan2(arc.radii.x * cos);
                    let y = (arc.radii.y * cos).atan2(arc.radii.x * sin);
                    for angle in [x, x + std::f64::consts::PI, y, y + std::f64::consts::PI] {
                        let time = arc_time(arc, angle);
                        if (0.0..=1.0).contains(&time) {
                            bounds = bounds.union_pt(arc.eval(time));
                        }
                    }
                }
                bounds
            }
        }
    }

    #[cfg(all(
        feature = "layout-shoal-flat",
        feature = "native-compact",
        any(feature = "diagram-agentflow", feature = "diagram-flowchart")
    ))]
    fn touches(&self, point: Point, tolerance: f64) -> bool {
        if !self.bounds().inflate(tolerance, tolerance).contains(point) {
            return false;
        }
        let distance_sq = match self {
            Self::Line(line) => {
                if line.p0 == line.p1 {
                    line.p0.distance_squared(point)
                } else {
                    line.nearest(point, tolerance).distance_sq
                }
            }
            Self::Quad(curve) => curve.nearest(point, tolerance).distance_sq,
            Self::Cubic(curve) => curve.nearest(point, tolerance).distance_sq,
            Self::Arc(svg) => {
                let Some(arc) = Arc::from_svg_arc(svg) else {
                    return Self::Line(Line::new(svg.from, svg.to)).touches(point, tolerance);
                };
                let local =
                    kurbo::Affine::rotate(-arc.x_rotation) * (point - arc.center).to_point();
                let angle = (local.y / arc.radii.y).atan2(local.x / arc.radii.x);
                let endpoint_distance = svg
                    .from
                    .distance_squared(point)
                    .min(svg.to.distance_squared(point));
                let time = arc_time(arc, angle);
                if (0.0..=1.0).contains(&time) {
                    endpoint_distance.min(arc.eval(time).distance_squared(point))
                } else {
                    endpoint_distance
                }
            }
        };
        distance_sq <= tolerance * tolerance
    }
}

fn arc_time(arc: Arc, angle: f64) -> f64 {
    let direction = arc.sweep_angle.signum();
    ((angle - arc.start_angle) * direction).rem_euclid(std::f64::consts::TAU)
        / arc.sweep_angle.abs()
}

fn visit_segments(commands: &[Command], mut visitor: impl FnMut(Segment) -> bool) -> bool {
    let mut current = Point::ORIGIN;
    let mut start = current;
    for command in commands {
        let (segment, end) = match *command {
            Command::Move { to } => {
                current = point(to);
                start = current;
                continue;
            }
            Command::Line { to } => (Segment::Line(Line::new(current, point(to))), point(to)),
            Command::Quad { control, to } => (
                Segment::Quad(QuadBez::new(current, point(control), point(to))),
                point(to),
            ),
            Command::Cubic {
                control1,
                control2,
                to,
            } => (
                Segment::Cubic(CubicBez::new(
                    current,
                    point(control1),
                    point(control2),
                    point(to),
                )),
                point(to),
            ),
            Command::Arc {
                rx,
                ry,
                x_axis_rotation_deg,
                large_arc,
                sweep,
                to,
            } => (
                Segment::Arc(SvgArc {
                    from: current,
                    to: point(to),
                    radii: Vec2::new(rx, ry),
                    x_rotation: x_axis_rotation_deg.to_radians(),
                    large_arc,
                    sweep,
                }),
                point(to),
            ),
            Command::Close => (Segment::Line(Line::new(current, start)), start),
        };
        if visitor(segment) {
            return true;
        }
        current = end;
    }
    false
}
