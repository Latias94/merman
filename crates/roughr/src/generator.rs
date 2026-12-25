use std::fmt::{Display, Write};
use std::ops::MulAssign;

use crate::core::{
    _c, Drawable, FillStyle, OpSet, OpSetType, OpType, Options, OptionsBuilder, PathInfo,
    RoughJsSeed, RoughMathRandom, RoughRandomness,
};
use crate::curve_points::{curve_to_bezier, points_on_bezier_curves};
use crate::geometry::{convert_bezier_quadratic_to_cubic, BezierQuadratic};
use crate::points_on_path::{
    normalized_path_with_control, normalized_segments, points_on_normalized_segments,
    points_on_normalized_segments_with_control,
};
use crate::renderer::{
    bezier_cubic, bezier_quadratic, curve, ellipse_with_params, generate_ellipse_params, line,
    linear_path, pattern_fill_arc, pattern_fill_polygons, rectangle, solid_fill_polygon,
    svg_normalized_segments, svg_normalized_segments_with_control, ArcParams, ArcRenderParams,
};
use crate::work::{WorkControl, WorkError};
use crate::SvgPathSegment;
use euclid::default::Point2D;
use euclid::Trig;
use num_traits::{Float, FromPrimitive};
use svgtypes::{PathParser, PathSegment};

pub struct Generator {
    default_options: Options,
}

impl Default for Generator {
    fn default() -> Self {
        Self {
            default_options: OptionsBuilder::default()
                .randomness(RoughRandomness::new(
                    RoughJsSeed::new(345.0),
                    RoughMathRandom::new(345),
                ))
                .build()
                .expect("failed to build default options"),
        }
    }
}

impl Generator {
    pub fn line_with_control<F: Float + Trig + FromPrimitive>(
        &self,
        x1: F,
        y1: F,
        x2: F,
        y2: F,
        options: &Option<Options>,
        control: &mut impl WorkControl,
    ) -> Result<Drawable<F>, WorkError> {
        let mut resolved = options
            .clone()
            .unwrap_or_else(|| self.default_options.clone());
        let outline = crate::renderer::line_with_control(x1, y1, x2, y2, &mut resolved, control)?;
        Ok(self.d("line", &[outline], options))
    }

    pub fn rectangle_with_control<F: Float + Trig + FromPrimitive>(
        &self,
        x: F,
        y: F,
        width: F,
        height: F,
        options: &Option<Options>,
        control: &mut impl WorkControl,
    ) -> Result<Drawable<F>, WorkError> {
        let mut options = options
            .clone()
            .unwrap_or_else(|| self.default_options.clone());
        let mut paths = Vec::new();
        let outline =
            crate::renderer::rectangle_with_control(x, y, width, height, &mut options, control)?;
        if options.fill.is_some() {
            control.charge(4)?;
            let mut polygons = vec![vec![
                Point2D::new(x, y),
                Point2D::new(x + width, y),
                Point2D::new(x + width, y + height),
                Point2D::new(x, y + height),
            ]];
            paths.push(if options.fill_style == Some(FillStyle::Solid) {
                crate::renderer::solid_fill_polygon_with_control(&polygons, &mut options, control)?
            } else {
                crate::renderer::hachure_fill_polygons_with_control(
                    &mut polygons,
                    &mut options,
                    control,
                )?
            });
        }
        if options.stroke.is_some() {
            paths.push(outline);
        }
        Ok(Drawable {
            shape: "rectangle".into(),
            options,
            sets: paths,
        })
    }

    pub fn ellipse_with_control<F: Float + Trig + FromPrimitive>(
        &self,
        x: F,
        y: F,
        width: F,
        height: F,
        options: &Option<Options>,
        control: &mut impl WorkControl,
    ) -> Result<Drawable<F>, WorkError> {
        let mut options = options
            .clone()
            .unwrap_or_else(|| self.default_options.clone());
        let mut paths = Vec::new();
        let params = crate::renderer::generate_ellipse_params_with_control(
            width,
            height,
            &mut options,
            control,
        )?;
        let outline = crate::renderer::ellipse_with_params_with_control(
            x,
            y,
            &mut options,
            &params,
            control,
        )?;
        if options.fill.is_some() {
            paths.push(if options.fill_style == Some(FillStyle::Solid) {
                let mut fill = crate::renderer::ellipse_with_params_with_control(
                    x,
                    y,
                    &mut options,
                    &params,
                    control,
                )?
                .opset;
                fill.op_set_type = OpSetType::FillPath;
                fill
            } else {
                crate::renderer::hachure_fill_polygons_with_control(
                    &mut [outline.estimated_points],
                    &mut options,
                    control,
                )?
            });
        }
        if options.stroke.is_some() {
            paths.push(outline.opset);
        }
        Ok(Drawable {
            shape: "ellipse".into(),
            options,
            sets: paths,
        })
    }

    pub fn circle_with_control<F: Float + Trig + FromPrimitive>(
        &self,
        x: F,
        y: F,
        diameter: F,
        options: &Option<Options>,
        control: &mut impl WorkControl,
    ) -> Result<Drawable<F>, WorkError> {
        let mut result = self.ellipse_with_control(x, y, diameter, diameter, options, control)?;
        result.shape = "circle".into();
        Ok(result)
    }

    pub fn path_with_control<F>(
        &self,
        path: &str,
        options: &Option<Options>,
        control: &mut impl WorkControl,
    ) -> Result<Drawable<F>, WorkError>
    where
        F: Float + Trig + FromPrimitive + MulAssign + Display,
    {
        let mut options = options
            .clone()
            .unwrap_or_else(|| self.default_options.clone());
        let mut paths = Vec::new();
        control.charge(1)?;
        crate::renderer::validate_options(&options)?;
        if !path.is_empty() {
            let (simplified, distance) = path_sampling(&options);
            let segments = normalized_path_with_control(path, control)?;
            let direct_fill =
                if options.fill.is_some() && options.fill_style == Some(FillStyle::Solid) {
                    control.charge(segments.len())?;
                    has_single_subpath(&segments)
                } else {
                    false
                };
            let mut sets = if !direct_fill || (simplified && options.stroke.is_some()) {
                points_on_normalized_segments_with_control(
                    &segments,
                    Some(_c(1.0)),
                    Some(distance),
                    control,
                )?
            } else {
                Vec::new()
            };

            let outline = if direct_fill {
                let (fill, outline) = solid_path_ops(&mut options, |options| {
                    svg_normalized_segments_with_control(&segments, options, control)
                })?;
                paths.push(fill);
                Some(outline)
            } else if options.fill.is_some() {
                paths.push(if options.fill_style == Some(FillStyle::Solid) {
                    crate::renderer::solid_fill_polygon_with_control(&sets, &mut options, control)?
                } else {
                    crate::renderer::hachure_fill_polygons_with_control(
                        &mut sets,
                        &mut options,
                        control,
                    )?
                });
                None
            } else {
                None
            };
            if options.stroke.is_some() {
                if simplified {
                    for set in &sets {
                        control.charge(1)?;
                        paths.push(crate::renderer::linear_path_with_control(
                            set,
                            false,
                            &mut options,
                            control,
                        )?);
                    }
                } else {
                    paths.push(match outline {
                        Some(outline) => outline,
                        None => {
                            svg_normalized_segments_with_control(&segments, &mut options, control)?
                        }
                    });
                }
            }
        }
        Ok(Drawable {
            shape: "path".into(),
            options,
            sets: paths,
        })
    }

    fn d<T, F>(&self, name: T, op_sets: &[OpSet<F>], options: &Option<Options>) -> Drawable<F>
    where
        T: Into<String>,
        F: Float + Trig + FromPrimitive,
    {
        Drawable {
            shape: name.into(),
            options: options
                .clone()
                .unwrap_or_else(|| self.default_options.clone()),
            sets: Vec::from_iter(op_sets.iter().cloned()),
        }
    }

    pub fn line<F>(&self, x1: F, y1: F, x2: F, y2: F, options: &Option<Options>) -> Drawable<F>
    where
        F: Float + Trig + FromPrimitive,
    {
        self.d(
            "line",
            &[line(
                x1,
                y1,
                x2,
                y2,
                &mut options
                    .clone()
                    .unwrap_or_else(|| self.default_options.clone()),
            )],
            options,
        )
    }

    pub fn rectangle<F>(
        &self,
        x: F,
        y: F,
        width: F,
        height: F,
        options: &Option<Options>,
    ) -> Drawable<F>
    where
        F: Float + Trig + FromPrimitive,
    {
        let mut paths = vec![];
        let mut options = options
            .clone()
            .unwrap_or_else(|| self.default_options.clone());
        let outline = rectangle(x, y, width, height, &mut options);
        if options.fill.is_some() {
            let points = vec![
                Point2D::new(x, y),
                Point2D::new(x + width, y),
                Point2D::new(x + width, y + height),
                Point2D::new(x, y + height),
            ];
            if options.fill_style == Some(FillStyle::Solid) {
                paths.push(solid_fill_polygon(&vec![points], &mut options));
            } else {
                paths.push(pattern_fill_polygons(vec![points], &mut options));
            }
        }
        if options.stroke.is_some() {
            paths.push(outline);
        }

        self.d("rectangle", &paths, &Some(options))
    }

    pub fn ellipse<F>(
        &self,
        x: F,
        y: F,
        width: F,
        height: F,
        options: &Option<Options>,
    ) -> Drawable<F>
    where
        F: Float + Trig + FromPrimitive,
    {
        let mut paths = vec![];
        let mut options = options
            .clone()
            .unwrap_or_else(|| self.default_options.clone());
        let ellipse_params = generate_ellipse_params(width, height, &mut options);
        let ellipse_response = ellipse_with_params(x, y, &mut options, &ellipse_params);
        if options.fill.is_some() {
            if options.fill_style == Some(FillStyle::Solid) {
                let mut shape = ellipse_with_params(x, y, &mut options, &ellipse_params).opset;
                shape.op_set_type = OpSetType::FillPath;
                paths.push(shape);
            } else {
                paths.push(pattern_fill_polygons(
                    vec![ellipse_response.estimated_points],
                    &mut options,
                ));
            }
        }
        if options.stroke.is_some() {
            paths.push(ellipse_response.opset);
        }
        self.d("ellipse", &paths, &Some(options))
    }

    pub fn circle<F>(&self, x: F, y: F, diameter: F, options: &Option<Options>) -> Drawable<F>
    where
        F: Float + Trig + FromPrimitive,
    {
        let mut shape = self.ellipse(x, y, diameter, diameter, options);
        shape.shape = "circle".into();
        shape
    }

    pub fn linear_path<F>(
        &self,
        points: &[Point2D<F>],
        close: bool,
        options: &Option<Options>,
    ) -> Drawable<F>
    where
        F: Float + Trig + FromPrimitive,
    {
        let mut options = options
            .clone()
            .unwrap_or_else(|| self.default_options.clone());
        self.d(
            "linear_path",
            &[linear_path(points, close, &mut options)],
            &Some(options),
        )
    }

    pub fn arc<F>(&self, arc: ArcParams<F>, options: &Option<Options>) -> Drawable<F>
    where
        F: Float + Trig + FromPrimitive,
    {
        let mut options = options
            .clone()
            .unwrap_or_else(|| self.default_options.clone());
        let mut paths = vec![];
        let outline = crate::renderer::arc(
            ArcRenderParams {
                arc,
                rough_closure: true,
            },
            &mut options,
        );
        if arc.closed && options.fill.is_some() {
            if options.fill_style == Some(FillStyle::Solid) {
                options.disable_multi_stroke = Some(true);
                let mut shape = crate::renderer::arc(
                    ArcRenderParams {
                        arc,
                        rough_closure: false,
                    },
                    &mut options,
                );
                shape.op_set_type = OpSetType::FillPath;
                paths.push(shape);
            } else {
                paths.push(pattern_fill_arc(
                    arc.x,
                    arc.y,
                    arc.width,
                    arc.height,
                    arc.start,
                    arc.stop,
                    &mut options,
                ));
            }
        }
        if options.stroke.is_some() {
            paths.push(outline);
        }
        self.d("arc", &paths, &Some(options))
    }

    pub fn bezier_quadratic<F>(
        &self,
        start: Point2D<F>,
        cp: Point2D<F>,
        end: Point2D<F>,
        options: &Option<Options>,
    ) -> Drawable<F>
    where
        F: Float + Trig + FromPrimitive + MulAssign + Display,
    {
        let mut paths = vec![];
        let mut options = options
            .clone()
            .unwrap_or_else(|| self.default_options.clone());

        let outline = bezier_quadratic(start, cp, end, &mut options);

        if options.fill.is_some() {
            // The fill algorithms expect at least 4 points of a cubic curve, else they panic
            let cubic = convert_bezier_quadratic_to_cubic(BezierQuadratic { start, cp, end });
            let crv = vec![cubic.start, cubic.cp1, cubic.cp2, cubic.end];

            let poly_points = points_on_bezier_curves(
                &crv,
                _c(10.0),
                Some(_c::<F>(1.0) + _c::<F>(options.roughness.unwrap_or(0.0)) / _c(2.0)),
            );
            if options.fill_style == Some(FillStyle::Solid) {
                paths.push(solid_fill_polygon(&vec![poly_points], &mut options));
            } else {
                paths.push(pattern_fill_polygons(&mut vec![poly_points], &mut options));
            }
        }

        if options.stroke.is_some() {
            paths.push(outline);
        }

        self.d("curve", &paths, &Some(options))
    }

    pub fn bezier_cubic<F>(
        &self,
        start: Point2D<F>,
        cp1: Point2D<F>,
        cp2: Point2D<F>,
        end: Point2D<F>,
        options: &Option<Options>,
    ) -> Drawable<F>
    where
        F: Float + Trig + FromPrimitive + MulAssign + Display,
    {
        let mut paths = vec![];
        let mut options = options
            .clone()
            .unwrap_or_else(|| self.default_options.clone());

        let outline = bezier_cubic(start, cp1, cp2, end, &mut options);

        if options.fill.is_some() {
            let crv = vec![start, cp1, cp2, end];

            let poly_points = points_on_bezier_curves(
                &crv,
                _c(10.0),
                Some(_c::<F>(1.0) + _c::<F>(options.roughness.unwrap_or(0.0)) / _c(2.0)),
            );
            if options.fill_style == Some(FillStyle::Solid) {
                paths.push(solid_fill_polygon(&vec![poly_points], &mut options));
            } else {
                paths.push(pattern_fill_polygons(&mut vec![poly_points], &mut options));
            }
        }

        if options.stroke.is_some() {
            paths.push(outline);
        }

        self.d("curve", &paths, &Some(options))
    }

    pub fn curve<F>(&self, points: &[Point2D<F>], options: &Option<Options>) -> Drawable<F>
    where
        F: Float + Trig + FromPrimitive + MulAssign + Display,
    {
        let mut paths = vec![];
        let mut options = options
            .clone()
            .unwrap_or_else(|| self.default_options.clone());
        let outline = curve(points, &mut options);
        if options.fill.is_some() && points.len() >= 3 {
            let curve = curve_to_bezier(points, _c(0.0));
            if let Some(crv) = curve {
                let poly_points = points_on_bezier_curves(
                    &crv,
                    _c(10.0),
                    Some(_c::<F>(1.0) + _c::<F>(options.roughness.unwrap_or(0.0)) / _c(2.0)),
                );
                if options.fill_style == Some(FillStyle::Solid) {
                    paths.push(solid_fill_polygon(&vec![poly_points], &mut options));
                } else {
                    paths.push(pattern_fill_polygons(&mut vec![poly_points], &mut options));
                }
            }
        }

        if options.stroke.is_some() {
            paths.push(outline);
        }

        self.d("curve", &paths, &Some(options))
    }

    pub fn polygon<F>(&self, points: &[Point2D<F>], options: &Option<Options>) -> Drawable<F>
    where
        F: Float + Trig + FromPrimitive + MulAssign + Display,
    {
        let mut options = options
            .clone()
            .unwrap_or_else(|| self.default_options.clone());
        let mut paths = vec![];
        let outline = linear_path(points, true, &mut options);
        if options.fill.is_some() {
            if options.fill_style == Some(FillStyle::Solid) {
                paths.push(solid_fill_polygon(&vec![points.to_vec()], &mut options));
            } else {
                paths.push(pattern_fill_polygons(
                    &mut vec![points.to_vec()],
                    &mut options,
                ));
            }
        }
        if options.stroke.is_some() {
            paths.push(outline);
        }
        self.d("polygon", &paths, &Some(options))
    }

    pub fn path<F>(&self, d: String, options: &Option<Options>) -> Drawable<F>
    where
        F: Float + Trig + FromPrimitive + MulAssign + Display,
    {
        if d.is_empty() {
            self.d("path", &[], options)
        } else {
            let segments: Vec<_> = PathParser::from(d.as_str()).flatten().collect();
            self.path_from_normalized_segments(&normalized_segments(&segments), options)
        }
    }

    pub fn path_from_segments<F>(
        &self,
        segments: Vec<impl SvgPathSegment>,
        options: &Option<Options>,
    ) -> Drawable<F>
    where
        F: Float + Trig + FromPrimitive + MulAssign + Display,
    {
        if segments.is_empty() {
            self.d("path", &[], options)
        } else {
            self.path_from_normalized_segments(&normalized_segments(&segments), options)
        }
    }

    fn path_from_normalized_segments<F>(
        &self,
        segments: &[impl SvgPathSegment],
        options: &Option<Options>,
    ) -> Drawable<F>
    where
        F: Float + Trig + FromPrimitive + MulAssign + Display,
    {
        let mut options = options
            .clone()
            .unwrap_or_else(|| self.default_options.clone());
        let mut paths = Vec::new();
        let (simplified, distance) = path_sampling(&options);
        let direct_fill = options.fill.is_some()
            && options.fill_style == Some(FillStyle::Solid)
            && has_single_subpath(segments);
        let mut sets = if !direct_fill || (simplified && options.stroke.is_some()) {
            points_on_normalized_segments(segments, Some(_c(1.0)), Some(distance))
        } else {
            Vec::new()
        };

        let outline = if direct_fill {
            let (fill, outline) = solid_path_ops(&mut options, |options| {
                Ok(svg_normalized_segments(segments, options))
            })
            .expect("invalid solid path geometry");
            paths.push(fill);
            Some(outline)
        } else if options.fill.is_some() {
            if options.fill_style == Some(FillStyle::Solid) {
                paths.push(solid_fill_polygon(&sets, &mut options));
            } else {
                paths.push(pattern_fill_polygons(&mut sets, &mut options));
            }
            None
        } else {
            None
        };
        if options.stroke.is_some() {
            if simplified {
                paths.extend(sets.iter().map(|set| linear_path(set, false, &mut options)));
            } else {
                paths.push(
                    outline.unwrap_or_else(|| svg_normalized_segments(segments, &mut options)),
                );
            }
        }
        self.d("path", &paths, &Some(options))
    }

    pub fn ops_to_path<F>(drawing: OpSet<F>, fixed_decimals: Option<u32>) -> String
    where
        F: Float + FromPrimitive + Trig + Display,
    {
        let mut path = String::new();
        let decimals = fixed_decimals
            .filter(|digits| *digits <= 100)
            .map(|digits| digits as u8);
        let mut buffer = ryu_js::Buffer::new();
        let mut round = |value: F| {
            let Some((decimals, coordinate)) = decimals.zip(value.to_f64()) else {
                return value;
            };
            // RoughJS converts the fixed decimal back to a number before serializing it.
            let Ok(rounded) = buffer.format_to_fixed(coordinate, decimals).parse::<f64>() else {
                return value;
            };
            if rounded == 0.0 {
                return F::zero();
            }
            F::from_f64(rounded)
                .filter(|rounded| rounded.is_finite())
                .unwrap_or(value)
        };

        for item in drawing.ops {
            if !path.is_empty() {
                path.push(' ');
            }
            match item.op {
                OpType::Move => {
                    write!(
                        &mut path,
                        "M{} {}",
                        round(item.data[0]),
                        round(item.data[1])
                    )
                    .expect("Failed to write path string");
                }
                OpType::BCurveTo => {
                    write!(
                        &mut path,
                        "C{} {}, {} {}, {} {}",
                        round(item.data[0]),
                        round(item.data[1]),
                        round(item.data[2]),
                        round(item.data[3]),
                        round(item.data[4]),
                        round(item.data[5])
                    )
                    .expect("Failed to write path string");
                }
                OpType::LineTo => {
                    write!(
                        &mut path,
                        "L{} {}",
                        round(item.data[0]),
                        round(item.data[1])
                    )
                    .expect("Failed to write path string");
                }
            }
        }

        path
    }

    pub fn to_paths<F>(drawable: Drawable<F>) -> Vec<PathInfo>
    where
        F: Float + FromPrimitive + Trig + Display,
    {
        let sets = drawable.sets;
        let o = drawable.options;
        let mut path_infos = vec![];
        for drawing in sets {
            let path_info = match drawing.op_set_type {
                OpSetType::Path => PathInfo {
                    d: Self::ops_to_path(drawing, None),
                    stroke: o.stroke,
                    stroke_width: o.stroke_width,
                    fill: None,
                },
                OpSetType::FillPath => PathInfo {
                    d: Self::ops_to_path(drawing, None),
                    stroke: None,
                    stroke_width: Some(0.0f32),
                    fill: o.fill,
                },
                OpSetType::FillSketch => {
                    let fill_weight = if o.fill_weight.unwrap_or(0.0) < 0.0 {
                        o.stroke_width.unwrap_or(0.0) / 2.0
                    } else {
                        o.fill_weight.unwrap_or(0.0)
                    };
                    PathInfo {
                        d: Self::ops_to_path(drawing, None),
                        stroke: o.fill,
                        stroke_width: Some(fill_weight),
                        fill: None,
                    }
                }
            };
            path_infos.push(path_info);
        }
        path_infos
    }
}

fn path_sampling<F: Float + FromPrimitive>(options: &Options) -> (bool, F) {
    if let Some(value) = options
        .simplification
        .filter(|value| 0.0 < *value && *value < 1.0)
    {
        (true, _c::<F>(4.0) - _c::<F>(4.0) * _c::<F>(value))
    } else {
        (
            false,
            (_c::<F>(1.0) + _c::<F>(options.roughness.unwrap_or(1.0))) / _c::<F>(2.0),
        )
    }
}

fn has_single_subpath(segments: &[impl SvgPathSegment]) -> bool {
    !segments.is_empty()
        && !segments
            .iter()
            .skip(1)
            .any(|segment| matches!(segment.into_current(), PathSegment::MoveTo { .. }))
}

fn solid_path_ops<F: Float + Trig + FromPrimitive>(
    options: &mut Options,
    mut draw_path: impl FnMut(&mut Options) -> Result<OpSet<F>, WorkError>,
) -> Result<(OpSet<F>, OpSet<F>), WorkError> {
    // RoughJS draws the outline before the fill and shares the randomizer across both.
    let outline = draw_path(options)?;
    let mut fill_options = options.clone();
    fill_options.disable_multi_stroke = Some(true);
    fill_options.roughness = options.roughness.map(|roughness| {
        if roughness == 0.0 {
            0.0
        } else {
            roughness + 0.8
        }
    });
    let mut fill = draw_path(&mut fill_options)?;
    options.randomizer = fill_options.randomizer;
    fill.op_set_type = OpSetType::FillPath;
    let mut first = true;
    fill.ops
        .retain(|op| std::mem::take(&mut first) || op.op != OpType::Move);
    Ok((fill, outline))
}

#[cfg(test)]
mod tests {
    use svgtypes::{PathParser, PathSegment};

    use super::Generator;
    use crate::core::{
        Drawable, FillStyle, Op, OpSet, OpSetType, OpType, Options, OptionsBuilder, RoughJsSeed,
        RoughMathRandom, RoughRandomness,
    };
    use crate::renderer::ArcParams;
    use crate::work::{UnlimitedWork, WorkBudget, WorkError};

    fn zero_seed_solid_options() -> Options {
        zero_seed_solid_options_with_math_random(RoughMathRandom::new(7))
    }

    fn zero_seed_solid_options_with_math_random(math_random: RoughMathRandom) -> Options {
        OptionsBuilder::default()
            .randomness(RoughRandomness::new(RoughJsSeed::new(0.0), math_random))
            .fill(roughr_color())
            .fill_style(FillStyle::Solid)
            .stroke(roughr_color())
            .build()
            .expect("rectangle options")
    }

    fn roughr_color() -> palette::Srgba {
        palette::Srgba::new(0.0, 0.0, 0.0, 1.0)
    }

    fn parse_path(path: &str) -> Vec<PathSegment> {
        PathParser::from(path).collect::<Result<_, _>>().unwrap()
    }

    #[test]
    fn ellipse_and_circle_limit_samples_at_the_actual_angular_increment() {
        let generator = Generator::default();
        for (roughness, steps) in [(0.0, 20_000.0), (1.0, 70_000.0)] {
            let mut options = zero_seed_solid_options();
            options.roughness = Some(roughness);
            options.curve_step_count = Some(steps);
            let options = Some(options);

            for drawable in [
                generator.circle(0.0_f64, 0.0, 10.0, &options),
                generator.ellipse(0.0_f64, 0.0, 10.0, 15.0, &options),
            ] {
                assert_eq!(drawable.sets.len(), 2);
                assert!(drawable.sets.iter().all(|set| set.ops.is_empty()));
            }
            for result in [
                generator.circle_with_control(0.0_f64, 0.0, 10.0, &options, &mut WorkBudget(10)),
                generator.ellipse_with_control(
                    0.0_f64,
                    0.0,
                    10.0,
                    15.0,
                    &options,
                    &mut WorkBudget(10),
                ),
            ] {
                assert!(matches!(result, Err(WorkError::InvalidGeometry)));
            }
        }
    }

    #[test]
    fn empty_curve_returns_empty_operations() {
        let curve = Generator::default().curve::<f64>(&[], &None);
        assert_eq!(curve.sets.len(), 1);
        assert!(curve.sets[0].ops.is_empty());
    }

    #[test]
    fn single_subpath_solid_fill_preserves_small_cubics_and_merges_moves() {
        let path = "M0 0 C0 .1 .1 .1 .1 0 L.2 0";
        let generator = Generator::default();
        let mut options = zero_seed_solid_options();
        options.roughness = Some(0.0);
        let options = Some(options);
        let legacy = generator.path::<f64>(path.into(), &options);
        let from_segments = generator.path_from_segments::<f64>(parse_path(path), &options);
        let controlled = generator
            .path_with_control::<f64>(path, &options, &mut UnlimitedWork)
            .unwrap();

        for drawable in [legacy, from_segments, controlled] {
            let fill = &drawable.sets[0];
            assert_eq!(fill.op_set_type, OpSetType::FillPath);
            assert_eq!(fill.ops.len(), 3);
            assert_eq!(fill.ops[0].op, OpType::Move);
            assert_eq!(fill.ops[1].op, OpType::BCurveTo);
            assert_eq!(fill.ops[1].data, [0.0, 0.1, 0.1, 0.1, 0.1, 0.0]);
            assert_eq!(fill.ops[2].op, OpType::BCurveTo);
            assert_eq!(fill.ops[2].data[4..], [0.2, 0.0]);
        }
    }

    #[test]
    fn multi_subpath_solid_fill_keeps_separate_closed_polygons() {
        let path = "M0 0 L10 0 L0 10 Z M20 0 L30 0 L20 10 Z";
        let mut options = zero_seed_solid_options();
        options.roughness = Some(0.0);
        let drawable = Generator::default()
            .path_with_control::<f64>(path, &Some(options), &mut UnlimitedWork)
            .unwrap();
        assert_eq!(
            Generator::ops_to_path(drawable.sets[0].clone(), None),
            "M0 0 L10 0 L0 10 L0 0 M20 0 L30 0 L20 10 L20 0"
        );
    }

    #[test]
    fn path_simplification_only_applies_in_the_open_unit_interval() {
        let path = "M0 0 C0 10 10 10 10 0";
        let generator = Generator::default();
        let mut options = zero_seed_solid_options();
        options.fill = None;
        options.roughness = Some(0.0);
        options.simplification = None;
        let expected = generator.path::<f64>(path.into(), &Some(options.clone()));

        for value in [0.0, -0.5, 1.0, 1.5] {
            options.simplification = Some(value);
            let options = Some(options.clone());
            let legacy = generator.path::<f64>(path.into(), &options);
            let from_segments = generator.path_from_segments::<f64>(parse_path(path), &options);
            let controlled = generator
                .path_with_control::<f64>(path, &options, &mut UnlimitedWork)
                .unwrap();
            for drawable in [legacy, from_segments, controlled] {
                assert_eq!(drawable.sets, expected.sets, "simplification={value}");
            }
        }

        options.simplification = Some(0.5);
        assert_ne!(
            generator.path::<f64>(path.into(), &Some(options)).sets,
            expected.sets
        );
    }

    #[test]
    fn line_serializes_as_two_independent_cubic_strokes() {
        let mut options = zero_seed_solid_options();
        options.roughness = Some(0.0);
        let line = Generator::default().line::<f64>(1.0, 2.0, 11.0, 12.0, &Some(options));
        let paths = Generator::to_paths(line);

        assert_eq!(paths.len(), 1);
        assert!(matches!(
            parse_path(&paths[0].d).as_slice(),
            [
                PathSegment::MoveTo {
                    abs: true,
                    x: 1.0,
                    y: 2.0
                },
                PathSegment::CurveTo {
                    abs: true,
                    x: 11.0,
                    y: 12.0,
                    ..
                },
                PathSegment::MoveTo {
                    abs: true,
                    x: 1.0,
                    y: 2.0
                },
                PathSegment::CurveTo {
                    abs: true,
                    x: 11.0,
                    y: 12.0,
                    ..
                },
            ]
        ));
    }

    #[test]
    fn rectangle_serializes_valid_fill_and_outline_paths() {
        let mut options = zero_seed_solid_options();
        options.roughness = Some(0.0);
        let rectangle = Generator::default().rectangle::<f64>(0.0, 0.0, 20.0, 10.0, &Some(options));
        let paths = Generator::to_paths(rectangle);

        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0].d, "M0 0 L20 0 L20 10 L0 10");
        assert_eq!(parse_path(&paths[0].d).len(), 4);
        let outline = parse_path(&paths[1].d);
        assert_eq!(outline.len(), 16);
        assert!(outline.as_chunks::<2>().0.iter().all(|pair| matches!(
            pair,
            [
                PathSegment::MoveTo { abs: true, .. },
                PathSegment::CurveTo { abs: true, .. },
            ]
        )));
    }

    #[test]
    fn multi_stroke_drawable_serializes_moves_between_mixed_commands() {
        let ops = [
            (OpType::Move, vec![1.0, 2.0]),
            (OpType::LineTo, vec![3.0, 4.0]),
            (OpType::Move, vec![10.0, 20.0]),
            (OpType::BCurveTo, vec![11.0, 21.0, 12.0, 22.0, 13.0, 23.0]),
            (OpType::LineTo, vec![14.0, 24.0]),
        ];
        let drawable = Drawable::<f64> {
            shape: "multi_stroke".into(),
            options: zero_seed_solid_options(),
            sets: vec![OpSet {
                op_set_type: OpSetType::Path,
                ops: ops.into_iter().map(|(op, data)| Op { op, data }).collect(),
                size: None,
                path: None,
            }],
        };

        let paths = Generator::to_paths(drawable);
        assert_eq!(paths[0].d, "M1 2 L3 4 M10 20 C11 21, 12 22, 13 23 L14 24");
        assert_eq!(parse_path(&paths[0].d).len(), 5);
    }

    #[test]
    fn path_decimal_rounding_handles_large_precision_and_coordinates() {
        let drawing = OpSet::<f64> {
            op_set_type: OpSetType::Path,
            ops: vec![Op {
                op: OpType::Move,
                data: vec![1.234_567_891_6, -2.675_123_456_7],
            }],
            size: None,
            path: None,
        };
        for (decimals, expected) in [
            (0, "M1 -3"),
            (2, "M1.23 -2.68"),
            (9, "M1.234567892 -2.675123457"),
            (32, "M1.2345678916 -2.6751234567"),
            (100, "M1.2345678916 -2.6751234567"),
            (u32::MAX, "M1.2345678916 -2.6751234567"),
        ] {
            assert_eq!(
                Generator::ops_to_path(drawing.clone(), Some(decimals)),
                expected
            );
        }

        let drawing = OpSet::<f32> {
            op_set_type: OpSetType::Path,
            ops: vec![Op {
                op: OpType::Move,
                data: vec![f32::MAX, 0.123_456_79],
            }],
            size: None,
            path: None,
        };
        let original = Generator::ops_to_path(drawing.clone(), None);
        for decimals in [9, 32, u32::MAX] {
            assert_eq!(
                Generator::ops_to_path(drawing.clone(), Some(decimals)),
                original
            );
        }
    }

    #[test]
    fn path_decimal_rounding_matches_javascript_to_fixed_at_binary_boundaries() {
        let drawing = OpSet::<f64> {
            op_set_type: OpSetType::Path,
            ops: vec![
                Op {
                    op: OpType::Move,
                    data: vec![2.675, -2.675],
                },
                Op {
                    op: OpType::LineTo,
                    data: vec![1.005, -0.001],
                },
                Op {
                    op: OpType::BCurveTo,
                    data: vec![1.0, 1.25, 2.685, -1.125, 0.1, 0.2],
                },
            ],
            size: None,
            path: None,
        };
        assert_eq!(
            Generator::ops_to_path(drawing, Some(2)),
            "M2.67 -2.67 L1 0 C1 1.25, 2.69 -1.13, 0.1 0.2"
        );
    }

    #[test]
    fn degenerate_arc_has_empty_outline_and_fill() {
        let generator = Generator::default();
        for (start, stop) in [
            (0.0, 0.0),
            (1.0, 0.0),
            (0.0, f64::INFINITY),
            (0.0, f64::NAN),
        ] {
            for fill_style in [FillStyle::Solid, FillStyle::Hachure] {
                let mut options = zero_seed_solid_options();
                options.roughness = Some(0.0);
                options.fill_style = Some(fill_style);
                let drawable = generator.arc(
                    ArcParams {
                        x: 0.0,
                        y: 0.0,
                        width: 100.0,
                        height: 100.0,
                        start,
                        stop,
                        closed: true,
                    },
                    &Some(options),
                );
                assert_eq!(drawable.sets.len(), 2);
                assert!(drawable.sets.iter().all(|set| set.ops.is_empty()));
            }
        }
    }

    #[test]
    fn hachure_quarter_circle_reaches_intermediate_arc_perimeter() {
        let mut options = zero_seed_solid_options();
        options.roughness = Some(0.0);
        options.fill_style = Some(FillStyle::Hachure);
        options.curve_step_count = Some(8.0);
        options.hachure_angle = Some(-90.0);
        options.hachure_gap = Some(0.5);
        let drawable = Generator::default().arc(
            ArcParams {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 100.0,
                start: 0.0,
                stop: std::f64::consts::FRAC_PI_2,
                closed: true,
            },
            &Some(options),
        );
        let fill = &drawable.sets[0];
        assert_eq!(fill.op_set_type, OpSetType::FillSketch);
        for height in [10.0, 25.0, 40.0] {
            let boundary = fill.ops.iter().any(|op| {
                op.op == OpType::BCurveTo && op.data[5] == height && {
                    let radius = op.data[4].hypot(height);
                    (49.7..=50.5).contains(&radius) && op.data[4] + height > 50.0
                }
            });
            assert!(boundary, "missing curved fill boundary at y={height}");
        }
    }

    #[test]
    fn rectangle_advances_one_fallback_chain_then_emits_fill_before_stroke() {
        let generator = Generator::default();
        let drawable =
            generator.rectangle::<f64>(0.0, 0.0, 20.0, 10.0, &Some(zero_seed_solid_options()));

        assert_eq!(drawable.sets.len(), 2);
        assert_eq!(drawable.sets[0].op_set_type, OpSetType::FillPath);
        assert_eq!(drawable.sets[1].op_set_type, OpSetType::Path);

        let points = vec![vec![
            euclid::default::Point2D::new(0.0, 0.0),
            euclid::default::Point2D::new(20.0, 0.0),
            euclid::default::Point2D::new(20.0, 10.0),
            euclid::default::Point2D::new(0.0, 10.0),
        ]];
        let mut continuous = zero_seed_solid_options();
        let expected_stroke = crate::renderer::rectangle(0.0, 0.0, 20.0, 10.0, &mut continuous);
        let expected_fill = crate::renderer::solid_fill_polygon(&points, &mut continuous);
        assert_eq!(drawable.sets[0], expected_fill);
        assert_eq!(drawable.sets[1], expected_stroke);

        let mut reset = zero_seed_solid_options();
        let reset_fill = crate::renderer::solid_fill_polygon(&points, &mut reset);
        assert_ne!(drawable.sets[0], reset_fill);
    }

    #[test]
    fn separate_shapes_continue_one_shared_fallback_stream() {
        let generator = Generator::default();
        let shared = RoughMathRandom::new(7);
        let _first = generator.rectangle::<f64>(
            0.0,
            0.0,
            20.0,
            10.0,
            &Some(zero_seed_solid_options_with_math_random(shared.clone())),
        );
        let second = generator.rectangle::<f64>(
            30.0,
            0.0,
            20.0,
            10.0,
            &Some(zero_seed_solid_options_with_math_random(shared)),
        );
        let reset_second =
            generator.rectangle::<f64>(30.0, 0.0, 20.0, 10.0, &Some(zero_seed_solid_options()));

        assert_ne!(second.sets, reset_second.sets);
    }

    #[test]
    fn to_paths_produces_valid_svg_starting_with_move_to() {
        let generator = Generator::default();
        let options = Some(OptionsBuilder::default().seed(1_u64).build().unwrap());
        let drawables = [
            generator.line(10.0_f32, 10.0, 90.0, 40.0, &options),
            generator.rectangle(10.0_f32, 10.0, 80.0, 40.0, &options),
            generator.circle(50.0_f32, 50.0, 30.0, &options),
        ];
        for drawable in drawables {
            for info in Generator::to_paths(drawable) {
                let segments = parse_path(&info.d);
                assert!(
                    matches!(segments.first(), Some(PathSegment::MoveTo { .. })),
                    "path must start with a move-to: {:?}",
                    info.d
                );
            }
        }
    }

    #[test]
    fn ops_to_path_writes_each_move_as_a_new_subpath() {
        let generator = Generator::default();
        let options = Some(OptionsBuilder::default().seed(1_u64).build().unwrap());
        let drawable = generator.line(0.0_f32, 0.0, 100.0, 0.0, &options);
        let d = Generator::ops_to_path(drawable.sets[0].clone(), Some(2));
        let moves = parse_path(&d)
            .iter()
            .filter(|s| matches!(s, PathSegment::MoveTo { .. }))
            .count();
        assert_eq!(moves, 2, "{d:?}");
    }
}
