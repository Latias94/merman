use euclid::{
    default::{Box2D, Point2D, Transform2D, Vector2D},
    point2, vec2,
};
use merman_render_core::{
    Bounds, Result,
    number_format::canonicalize_number,
    resources::OperationWorkMeter,
    svg_bounds::svg_path_bounds_from_d,
    text::{TextMeasurer, TextStyle},
    theme_svg::viewport::{TitleExtents, ViewportSolver},
};

#[derive(Clone, Copy, Default)]
pub(in crate::gitgraph) struct LabelTransform {
    pub(super) rotation: Option<(f64, Point2D<f64>)>,
    pub(super) translation: Vector2D<f64>,
}

impl LabelTransform {
    pub(super) fn translate(translation: Vector2D<f64>) -> Self {
        Self {
            translation,
            ..Self::default()
        }
    }

    pub(super) fn rotate(degrees: f64, pivot: Point2D<f64>, translation: Vector2D<f64>) -> Self {
        Self {
            rotation: Some((degrees, pivot)),
            translation,
        }
    }

    fn emitted_rotation(self) -> Option<(f64, f64, f64, f64)> {
        self.rotation.map(|(degrees, pivot)| {
            let pivot = pivot.map(canonicalize_number);
            let radians = degrees * std::f64::consts::PI / 180.0;
            let (cos, sin) = (radians.cos(), radians.sin());
            // Match the evaluation order of the Classic SVG bbox for rotate, then translate.
            let e = pivot.x - pivot.x * cos + pivot.y * sin;
            let f = pivot.y - pivot.x * sin - pivot.y * cos;
            (cos, sin, e, f)
        })
    }

    fn apply_to_emitted(self) -> impl Fn(Point2D<f64>) -> Point2D<f64> {
        let translate = self.translation.map(canonicalize_number);
        let rotate = self.emitted_rotation();
        move |point| {
            let point = if let Some((cos, sin, e, f)) = rotate {
                point2(
                    (cos * point.x + -sin * point.y) + e,
                    (sin * point.x + cos * point.y) + f,
                )
            } else {
                point
            };
            point + translate
        }
    }

    #[cfg(feature = "native-compact")]
    pub(in crate::gitgraph) fn scene_effects(
        self,
    ) -> Result<Option<merman_render_core::paint_scene::SceneGroupEffects>> {
        use merman_render_core::paint_scene::{
            SceneGroupEffects, SceneGroupTransform, positioned::unsupported,
        };

        let finite = |value: f64| (value as f32).is_finite();
        if !self.translation.to_array().into_iter().all(finite)
            || self.rotation.is_some_and(|(degrees, pivot)| {
                !finite(degrees) || !pivot.to_array().into_iter().all(finite)
            })
        {
            return Err(unsupported("GitGraph label transform"));
        }
        let [x, y] = self.translation.map(canonicalize_number).to_array();
        if self.rotation.is_none() && x == 0.0 && y == 0.0 {
            return Ok(None);
        }
        let (cos, sin, e, f) = self.emitted_rotation().unwrap_or((1.0, 0.0, 0.0, 0.0));
        let translation = [e + x, f + y];
        if !translation.into_iter().all(finite) {
            return Err(unsupported("GitGraph label transform"));
        }
        Ok(Some(SceneGroupEffects {
            transform: Some(SceneGroupTransform {
                columns: [[cos, sin], [-sin, cos]],
                translation,
            }),
            ..Default::default()
        }))
    }

    fn apply_to_classic_ink(self) -> Transform2D<f64> {
        let Some((degrees, pivot)) = self.rotation else {
            return Transform2D::translation(self.translation.x, self.translation.y);
        };
        Transform2D::rotation(euclid::Angle::degrees(degrees))
            .pre_translate(vec2(-pivot.x, -pivot.y))
            .then_translate(pivot.to_vector() + self.translation)
    }
}

enum PaintBounds<'a> {
    Classic {
        shapes: Option<Bounds>,
        extra: Option<Bounds>,
    },
    Native(ViewportSolver<'a>),
}

pub(in crate::gitgraph) struct GitGraphViewport<'a> {
    paint: PaintBounds<'a>,
    work: &'a OperationWorkMeter,
}

impl<'a> GitGraphViewport<'a> {
    pub(super) fn new(work: &'a OperationWorkMeter, native: bool) -> Self {
        let paint = if native {
            PaintBounds::Native(ViewportSolver::new(work))
        } else {
            PaintBounds::Classic {
                shapes: None,
                extra: None,
            }
        };
        Self { paint, work }
    }

    fn is_native(&self) -> bool {
        matches!(self.paint, PaintBounds::Native(_))
    }

    fn include(&mut self, bounds: Bounds, stroke_outset: f64) -> Result<()> {
        match &mut self.paint {
            PaintBounds::Native(solver) => solver.include(bounds, stroke_outset),
            PaintBounds::Classic { shapes, .. } => {
                self.work.charge_emit_work(1)?;
                let width = (bounds.max_x - bounds.min_x).abs();
                let height = (bounds.max_y - bounds.min_y).abs();
                if !(width < 1e-9 && height < 1e-9) {
                    accumulate(shapes, bounds);
                }
                Ok(())
            }
        }
    }

    pub(super) fn rect(
        &mut self,
        origin: Point2D<f64>,
        size: Vector2D<f64>,
        transform: LabelTransform,
        stroke_outset: f64,
    ) -> Result<()> {
        let origin = origin.map(canonicalize_number);
        let end = origin + size.map(canonicalize_number);
        self.include(
            bounds_of_box(Box2D::new(origin, end), transform),
            stroke_outset,
        )
    }

    pub(super) fn circle(
        &mut self,
        center: Point2D<f64>,
        radius: f64,
        transform: LabelTransform,
        stroke_outset: f64,
    ) -> Result<()> {
        let mut center = center.map(canonicalize_number);
        let radius = canonicalize_number(radius);
        if self.is_native() {
            center = transform.apply_to_emitted()(center);
            return self.include(
                Bounds::from_center(center.x, center.y, 2.0 * radius, 2.0 * radius),
                stroke_outset,
            );
        }
        let delta = vec2(radius, radius);
        self.include(
            bounds_of_box(Box2D::new(center - delta, center + delta), transform),
            0.0,
        )
    }

    pub(super) fn branch_line(
        &mut self,
        ends: [Point2D<f64>; 2],
        stroke_outset: f64,
    ) -> Result<()> {
        self.line(ends, stroke_outset)?;
        if let PaintBounds::Classic { extra, .. } = &mut self.paint {
            // The legacy root also included the unrounded layout endpoints.
            accumulate(extra, bounds_of_points(ends));
        }
        Ok(())
    }

    pub(super) fn line(&mut self, ends: [Point2D<f64>; 2], stroke_outset: f64) -> Result<()> {
        let [start, end] = ends.map(|point| point.map(canonicalize_number));
        let bounds = if self.is_native() && stroke_outset > 0.0 {
            if start == end {
                return Ok(());
            }
            // These lines use the SVG default butt cap.
            let normal = right_normal(end - start) * stroke_outset;
            bounds_of_points([start + normal, start - normal, end + normal, end - normal])
        } else {
            bounds_of_points([start, end])
        };
        self.include(bounds, 0.0)
    }

    pub(super) fn arrow(&mut self, d: &str, stroke_outset: f64) -> Result<()> {
        // Layout serializes routes as SVG path data. Account for both passes before reading it.
        self.work.charge_emit_work(d.len().saturating_mul(2))?;
        if d.match_indices(['z', 'Z']).any(|(index, _)| {
            d[index + 1..]
                .trim_start_matches([' ', '\r', '\n', '\t', ','])
                .as_bytes()
                .first()
                .is_some_and(|byte| !byte.is_ascii_alphabetic())
        }) {
            // A close command cannot accept implicit arguments, which would stall the parser.
            return Ok(());
        }
        if let Some(path) = svg_path_bounds_from_d(d) {
            self.include(
                Bounds {
                    min_x: path.min_x,
                    min_y: path.min_y,
                    max_x: path.max_x,
                    max_y: path.max_y,
                },
                stroke_outset,
            )?;
        }
        Ok(())
    }

    pub(super) fn tag(
        &mut self,
        points: [Point2D<f64>; 6],
        transform: LabelTransform,
        stroke_outset: f64,
    ) -> Result<()> {
        let points = points.map(|point| point.map(canonicalize_number));
        let bounds = if self.is_native() {
            stroked_tag_bounds(points.map(transform.apply_to_emitted()), stroke_outset)
        } else {
            // The Classic scanner rotates the polygon's local bounding box.
            bounds_of_box(Box2D::from_points(points), transform)
        };
        self.include(bounds, 0.0)
    }

    pub(super) fn label_ink(
        &mut self,
        measurer: &dyn TextMeasurer,
        text: &str,
        style: &TextStyle,
        origin: Point2D<f64>,
        width: f64,
        transform: LabelTransform,
    ) -> Result<()> {
        if text.trim().is_empty() || style.font_size <= 0.0 {
            return Ok(());
        }
        // Profiles without baseline metrics rely on the emitted label backgrounds.
        let Some(top) = measurer.measure_svg_raw_text_bbox_y_offset_px(text, style) else {
            return Ok(());
        };
        let height = measurer
            .measure_svg_raw_text_bbox_height_px(text, style)
            .max(0.0);
        let origin = if self.is_native() {
            origin.map(canonicalize_number)
        } else {
            origin
        };
        let ink = Box2D::new(
            point2(origin.x, origin.y + top),
            point2(origin.x + width, origin.y + top + height),
        );
        match &mut self.paint {
            PaintBounds::Native(solver) => solver.include(bounds_of_box(ink, transform), 0.0),
            PaintBounds::Classic { extra, .. } => {
                self.work.charge_emit_work(1)?;
                let ink = transform.apply_to_classic_ink().outer_transformed_box(&ink);
                accumulate(extra, bounds_of_points([ink.min, ink.max]));
                Ok(())
            }
        }
    }

    pub(super) fn finish(
        self,
        fallback: Bounds,
        title: Option<TitleExtents>,
        title_top_margin: f64,
    ) -> Result<(Bounds, Option<[f64; 2]>)> {
        let anchor;
        let bounds = match self.paint {
            PaintBounds::Native(mut solver) => {
                if solver.bounds().is_none() {
                    solver.include(fallback.clone(), 0.0)?;
                }
                anchor = title
                    .map(|ink| solver.place_title(ink, title_top_margin))
                    .transpose()?;
                solver.into_bounds().unwrap_or(fallback)
            }
            PaintBounds::Classic { shapes, extra } => {
                let mut bounds = shapes.unwrap_or(fallback);
                if let Some(extra) = extra {
                    extend(&mut bounds, extra);
                }
                anchor = title.map(|ink| {
                    let x = (bounds.min_x + bounds.max_x) / 2.0;
                    let y = -title_top_margin;
                    extend(
                        &mut bounds,
                        Bounds {
                            min_x: x - ink.left,
                            min_y: y - ink.ascent,
                            max_x: x + ink.right,
                            max_y: y + ink.descent,
                        },
                    );
                    [x, y]
                });
                bounds
            }
        };
        Ok((bounds, anchor))
    }
}

fn bounds_of_points<const N: usize>(points: [Point2D<f64>; N]) -> Bounds {
    Bounds::from_points(points.map(|point| (point.x, point.y))).expect("nonempty GitGraph geometry")
}

fn bounds_of_box(bounds: Box2D<f64>, transform: LabelTransform) -> Bounds {
    let Box2D { min, max, .. } = bounds;
    bounds_of_points(
        [min, point2(min.x, max.y), point2(max.x, min.y), max].map(transform.apply_to_emitted()),
    )
}

fn accumulate(bounds: &mut Option<Bounds>, candidate: Bounds) {
    if let Some(bounds) = bounds {
        extend(bounds, candidate);
    } else {
        *bounds = Some(candidate);
    }
}

fn extend(bounds: &mut Bounds, candidate: Bounds) {
    bounds.min_x = bounds.min_x.min(candidate.min_x);
    bounds.min_y = bounds.min_y.min(candidate.min_y);
    bounds.max_x = bounds.max_x.max(candidate.max_x);
    bounds.max_y = bounds.max_y.max(candidate.max_y);
}

fn right_normal(edge: Vector2D<f64>) -> Vector2D<f64> {
    vec2(edge.y, -edge.x) / edge.length()
}

fn stroked_tag_bounds(points: [Point2D<f64>; 6], outset: f64) -> Bounds {
    let mut bounds = bounds_of_points(points);
    // Both tag outlines use the same winding. Include the outer miter when it fits SVG's
    // default miter limit and the bevel endpoints otherwise.
    let mut prev = right_normal(points[0] - points[5]);
    for (index, point) in points.into_iter().enumerate() {
        let next = right_normal(points[(index + 1) % points.len()] - point);
        let miter = (prev + next) * (outset / (1.0 + prev.dot(next)));
        let join = if miter.square_length() <= (4.0 * outset).powi(2) {
            [point + miter; 2]
        } else {
            [point + prev * outset, point + next * outset]
        };
        extend(&mut bounds, bounds_of_points(join));
        prev = next;
    }
    bounds
}
