use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkError {
    Interrupted,
    InvalidGeometry,
    ArithmeticOverflow,
    UnsupportedFill,
}

impl std::fmt::Display for WorkError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Interrupted => "rough generation interrupted",
            Self::InvalidGeometry => "nonfinite or nonadvancing rough geometry",
            Self::ArithmeticOverflow => "rough generation work overflow",
            Self::UnsupportedFill => "unsupported controlled rough fill style",
        })
    }
}

impl std::error::Error for WorkError {}

pub trait WorkControl {
    fn charge(&mut self, units: usize) -> Result<(), WorkError>;
}

pub(crate) struct UnlimitedWork;

impl WorkControl for UnlimitedWork {
    fn charge(&mut self, _units: usize) -> Result<(), WorkError> {
        Ok(())
    }
}

pub(crate) struct WorkBudget(pub(crate) usize);

impl WorkControl for WorkBudget {
    fn charge(&mut self, units: usize) -> Result<(), WorkError> {
        self.0 = self.0.checked_sub(units).ok_or(WorkError::Interrupted)?;
        Ok(())
    }
}

pub(crate) fn finite<F: num_traits::Float>(values: &[F]) -> Result<(), WorkError> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(WorkError::InvalidGeometry)
    }
}

pub(crate) fn advance<F: num_traits::Float>(value: F, increment: F) -> Result<F, WorkError> {
    let next = value + increment;
    if next.is_finite() && next > value {
        Ok(next)
    } else {
        Err(WorkError::InvalidGeometry)
    }
}

pub(crate) fn sort_by<T: Clone>(
    values: &mut [T],
    mut compare: impl FnMut(&T, &T) -> Ordering,
    control: &mut impl WorkControl,
) -> Result<(), WorkError> {
    for chunk in values.chunks_mut(32) {
        control.charge(
            chunk
                .len()
                .checked_mul(32)
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        chunk.sort_by(&mut compare);
    }
    if values.len() <= 32 {
        return Ok(());
    }
    let mut scratch = Vec::new();
    for value in values.iter() {
        control.charge(1)?;
        scratch.push(value.clone());
    }
    let mut width = 32usize;
    while width < values.len() {
        let stride = width.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?;
        for start in (0..values.len()).step_by(stride) {
            let middle = start.saturating_add(width).min(values.len());
            let end = start.saturating_add(stride).min(values.len());
            let (mut left, mut right) = (start, middle);
            for output in &mut scratch[start..end] {
                control.charge(1)?;
                let index = if left < middle
                    && (right == end || compare(&values[left], &values[right]) != Ordering::Greater)
                {
                    let index = left;
                    left += 1;
                    index
                } else {
                    let index = right;
                    right += 1;
                    index
                };
                *output = values[index].clone();
            }
            for (output, value) in values[start..end].iter_mut().zip(&scratch[start..end]) {
                control.charge(1)?;
                *output = value.clone();
            }
        }
        width = stride;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{
        FillStyle, OpSetType, Options, OptionsBuilder, RoughJsSeed, RoughMathRandom,
        RoughRandomness,
    };
    use crate::generator::Generator;
    use crate::renderer::{self, ArcParams, ArcRenderParams};
    use euclid::default::Point2D;

    struct Counter {
        maximum: usize,
        used: usize,
        rejected: usize,
    }

    impl Counter {
        fn new(maximum: usize) -> Self {
            Self {
                maximum,
                used: 0,
                rejected: 0,
            }
        }
    }

    impl WorkControl for Counter {
        fn charge(&mut self, units: usize) -> Result<(), WorkError> {
            let next = self
                .used
                .checked_add(units)
                .ok_or(WorkError::ArithmeticOverflow)?;
            if next > self.maximum {
                self.rejected += 1;
                return Err(WorkError::Interrupted);
            }
            self.used = next;
            Ok(())
        }
    }

    fn options(seed: f64, style: FillStyle) -> Options {
        OptionsBuilder::default()
            .randomness(RoughRandomness::new(
                RoughJsSeed::new(seed),
                RoughMathRandom::new(7),
            ))
            .fill(crate::Srgba::new(0.2, 0.3, 0.4, 1.0))
            .stroke(crate::Srgba::new(0.0, 0.0, 0.0, 1.0))
            .fill_style(style)
            .hachure_gap(6.0)
            .roughness(0.7)
            .build()
            .unwrap()
    }

    #[test]
    fn legacy_svg_path_keeps_fixed_head_finite_line_operations_and_randomness() {
        for seed in [0.0, 1.0, -1.0] {
            let mut expected_options = options(seed, FillStyle::Solid);
            expected_options.roughness = Some(0.0);
            let mut actual_options = options(seed, FillStyle::Solid);
            actual_options.roughness = Some(0.0);
            let mut expected = Vec::new();
            for _ in 0..2 {
                let diverge = f64::from(0.2_f32) + expected_options.random() * f64::from(0.2_f32);
                for _ in 0..10 {
                    expected_options.random();
                }
                expected.push(crate::core::Op {
                    op: crate::core::OpType::Move,
                    data: vec![0.0, 0.0],
                });
                expected.push(crate::core::Op {
                    op: crate::core::OpType::BCurveTo,
                    data: vec![1e155 * diverge, 0.0, 2.0 * 1e155 * diverge, 0.0, 1e155, 0.0],
                });
            }
            let actual =
                crate::renderer::svg_path::<f64>("M0 0 L1e155 0".into(), &mut actual_options);
            assert!(
                actual.ops == expected,
                "fixed HEAD line differs for seed={seed}"
            );
            assert!(actual
                .ops
                .iter()
                .flat_map(|operation| &operation.data)
                .all(|value| value.is_finite()));
            assert_eq!(
                actual_options.random(),
                expected_options.random(),
                "following HEAD PRNG differs for seed={seed}"
            );
        }
    }

    #[test]
    fn controlled_generation_preserves_operations_and_following_random_streams() {
        let generator = Generator::default();
        for seed in [0.0, 1.0, -1.0] {
            for style in [FillStyle::Hachure, FillStyle::CrossHatch, FillStyle::Solid] {
                for primitive in 0..4 {
                    let original = Some(options(seed, style));
                    let controlled = Some(options(seed, style));
                    let mut counter = Counter::new(usize::MAX);
                    let expected = match primitive {
                        0 => generator.line(0.0, 0.0, 40.0, 20.0, &original),
                        1 => generator.rectangle(0.0, 0.0, 40.0, 20.0, &original),
                        2 => generator.circle(20.0, 20.0, 40.0, &original),
                        _ => generator.path::<f64>("M0 0 C0 20 40 20 40 0 Z".into(), &original),
                    };
                    let actual = match primitive {
                        0 => generator.line_with_control(
                            0.0,
                            0.0,
                            40.0,
                            20.0,
                            &controlled,
                            &mut counter,
                        ),
                        1 => generator.rectangle_with_control(
                            0.0,
                            0.0,
                            40.0,
                            20.0,
                            &controlled,
                            &mut counter,
                        ),
                        2 => generator.circle_with_control(
                            20.0,
                            20.0,
                            40.0,
                            &controlled,
                            &mut counter,
                        ),
                        _ => generator.path_with_control::<f64>(
                            "M0 0 C0 20 40 20 40 0 Z",
                            &controlled,
                            &mut counter,
                        ),
                    }
                    .unwrap();
                    assert!(
                        actual.sets == expected.sets,
                        "seed={seed}, style={style}, primitive={primitive}"
                    );
                    assert!(counter.used > 0);
                    let expected_next = generator.line::<f64>(1.0, 2.0, 30.0, 40.0, &original);
                    let actual_next = generator.line::<f64>(1.0, 2.0, 30.0, 40.0, &controlled);
                    assert!(
                        actual_next.sets == expected_next.sets,
                        "following PRNG: seed={seed}, style={style}, primitive={primitive}"
                    );
                }
            }
        }
    }

    #[test]
    fn controlled_generation_bounds_sampling_subdivision_scanlines_and_line_ops() {
        for stage in 0..4 {
            let mut counter = Counter::new(512);
            let mut options = options(1.0, FillStyle::Hachure);
            let result = match stage {
                0 => Generator::default()
                    .circle_with_control(0.0, 0.0, 10_000.0, &Some(options), &mut counter)
                    .map(|_| ()),
                1 => {
                    let segments = crate::points_on_path::normalized_path_with_control(
                        "M0 0 C0 1000000 1000000 1000000 1000000 0 Z",
                        &mut counter,
                    )
                    .unwrap();
                    crate::points_on_path::points_on_normalized_segments_with_control::<f64>(
                        &segments,
                        Some(1.0),
                        Some(0.85),
                        &mut counter,
                    )
                    .map(|_| ())
                }
                2 => Generator::default()
                    .rectangle_with_control(0.0, 0.0, 1000.0, 1000.0, &Some(options), &mut counter)
                    .map(|_| ()),
                _ => {
                    let points: Vec<_> = (0..256)
                        .map(|index| Point2D::new(index as f64, 0.0))
                        .collect();
                    crate::renderer::linear_path_with_control(
                        &points,
                        false,
                        &mut options,
                        &mut counter,
                    )
                    .map(|_| ())
                }
            };
            assert_eq!(result, Err(WorkError::Interrupted), "stage={stage}");
            assert!(counter.used > 0 && counter.used <= 512);
            assert_eq!(counter.rejected, 1);
        }
    }

    #[test]
    fn controlled_generation_rejects_nonfinite_and_nonadvancing_geometry() {
        let mut counter = Counter::new(10_000);
        let generator = Generator::default();
        assert!(matches!(
            generator.circle_with_control(
                0.0,
                0.0,
                f64::MAX,
                &Some(options(1.0, FillStyle::Hachure)),
                &mut counter
            ),
            Err(WorkError::InvalidGeometry)
        ));
        let mut options = options(1.0, FillStyle::Hachure);
        assert!(matches!(
            crate::renderer::line_with_control(0.0, 0.0, 1e155, 0.0, &mut options, &mut counter),
            Err(WorkError::InvalidGeometry)
        ));
        options.hachure_angle = Some(-90.0);
        options.hachure_gap = Some(0.1);
        let mut polygons = vec![vec![
            Point2D::new(0.0, 1e16),
            Point2D::new(10.0, 1e16),
            Point2D::new(10.0, 1e16 + 10.0),
            Point2D::new(0.0, 1e16 + 10.0),
        ]];
        assert!(matches!(
            crate::renderer::hachure_fill_polygons_with_control(
                &mut polygons,
                &mut options,
                &mut counter
            ),
            Err(WorkError::InvalidGeometry)
        ));
        assert!(matches!(
            crate::renderer::line_with_control(0.0, 0.0, f64::NAN, 0.0, &mut options, &mut counter),
            Err(WorkError::InvalidGeometry)
        ));
    }

    #[test]
    fn invalid_dash_and_zigzag_periods_produce_empty_fills_or_geometry_errors() {
        let generator = Generator::default();
        for style in [FillStyle::Dashed, FillStyle::ZigZagLine] {
            for value in [0.0, f32::INFINITY, f32::NAN, f32::MAX, 1e-20] {
                let mut options = options(1.0, style);
                options.dash_offset = Some(value);
                options.dash_gap = Some(value);
                options.zigzag_offset = Some(value);
                let options = Some(options);
                let fallback = generator.rectangle::<f32>(0.0, 0.0, 100.0, 100.0, &options);
                assert_eq!(fallback.sets.len(), 2);
                assert_eq!(fallback.sets[0].op_set_type, OpSetType::FillSketch);
                assert!(
                    fallback.sets[0].ops.is_empty(),
                    "style={style}, value={value}"
                );
                assert!(!fallback.sets[1].ops.is_empty());

                let controlled = generator.rectangle_with_control::<f32>(
                    0.0,
                    0.0,
                    100.0,
                    100.0,
                    &options,
                    &mut Counter::new(10_000),
                );
                assert!(
                    matches!(controlled, Err(WorkError::InvalidGeometry)),
                    "style={style}, value={value}"
                );
            }
        }
    }

    #[test]
    fn positive_dash_and_zigzag_periods_keep_repeat_counts_and_random_streams() {
        let generator = Generator::default();
        for (style, expected_ops) in [(FillStyle::Dashed, 100), (FillStyle::ZigZagLine, 320)] {
            let mut options = options(1.0, style);
            options.hachure_angle = Some(-90.0);
            options.hachure_gap = Some(20.0);
            options.dash_offset = Some(10.0);
            options.dash_gap = Some(10.0);
            options.zigzag_offset = Some(5.0);
            let mut expected_randomness = options.clone();
            let options = Some(options);

            let mut legacy = generator.rectangle::<f64>(0.0, 0.0, 100.0, 100.0, &options);
            let mut counter = Counter::new(10_000);
            let mut controlled = generator
                .rectangle_with_control::<f64>(0.0, 0.0, 100.0, 100.0, &options, &mut counter)
                .unwrap();

            assert_eq!(legacy.sets[0].ops.len(), expected_ops);
            assert_eq!(controlled.sets, legacy.sets);
            for _ in 0..(4 + expected_ops / 4) {
                crate::renderer::line(0.0_f64, 0.0, 10.0, 0.0, &mut expected_randomness);
            }
            let next = expected_randomness.random();
            assert_eq!(legacy.options.random(), next);
            assert_eq!(controlled.options.random(), next);
        }
    }

    #[test]
    fn arc_sampling_rejects_oversized_or_invalid_step_counts() {
        let arc = quarter_arc(0.0_f64, 100.0);
        let render = ArcRenderParams {
            arc,
            rough_closure: true,
        };
        for steps in [1e12, 0.0, f32::NAN] {
            let mut options = options(1.0, FillStyle::Hachure);
            options.roughness = Some(0.0);
            options.curve_step_count = Some(steps);
            let drawable = Generator::default().arc(arc, &Some(options.clone()));
            assert_eq!(drawable.sets.len(), 2);
            assert!(
                drawable.sets.iter().all(|set| set.ops.is_empty()),
                "steps={steps}"
            );

            let mut counter = Counter::new(usize::MAX);
            assert_eq!(
                renderer::arc_with_control(render, &mut options, &mut counter),
                Err(WorkError::InvalidGeometry)
            );
            assert_eq!(
                renderer::pattern_fill_arc_with_control(arc, &mut options, &mut counter),
                Err(WorkError::InvalidGeometry)
            );
            assert_eq!(counter.used, 0);
        }
    }

    #[test]
    fn arc_sampling_charges_estimated_points_before_sampling() {
        let arc = quarter_arc(0.0_f64, 100.0);
        let render = ArcRenderParams {
            arc,
            rough_closure: true,
        };
        let mut options = options(1.0, FillStyle::Hachure);
        options.roughness = Some(0.0);
        let mut counter = Counter::new(4);
        assert_eq!(
            renderer::arc_with_control(render, &mut options, &mut counter),
            Err(WorkError::Interrupted)
        );
        assert_eq!(
            renderer::pattern_fill_arc_with_control(arc, &mut options, &mut counter),
            Err(WorkError::Interrupted)
        );
        assert_eq!(counter.used, 0);
        assert_eq!(counter.rejected, 2);
    }

    fn quarter_arc<F: num_traits::Float + num_traits::FloatConst>(
        x: F,
        diameter: F,
    ) -> ArcParams<F> {
        ArcParams {
            x,
            y: F::zero(),
            width: diameter,
            height: diameter,
            start: F::zero(),
            stop: F::FRAC_PI_2(),
            closed: true,
        }
    }

    fn assert_invalid_hachure_arc<
        F: num_traits::Float + num_traits::FromPrimitive + euclid::Trig,
    >(
        arc: ArcParams<F>,
    ) {
        let mut options = options(1.0, FillStyle::Hachure);
        options.roughness = Some(0.0);
        let drawable = Generator::default().arc(arc, &Some(options.clone()));
        assert_eq!(drawable.sets.len(), 2);
        assert_eq!(drawable.sets[0].op_set_type, OpSetType::FillSketch);
        assert!(drawable.sets.iter().all(|set| set.ops.is_empty()));

        let mut counter = Counter::new(10_000);
        let render = ArcRenderParams {
            arc,
            rough_closure: true,
        };
        assert!(matches!(
            renderer::arc_with_control(render, &mut options, &mut counter),
            Err(WorkError::InvalidGeometry)
        ));
        assert!(matches!(
            renderer::pattern_fill_arc_with_control(arc, &mut options, &mut counter),
            Err(WorkError::InvalidGeometry)
        ));
    }

    #[test]
    fn hachure_arc_rejects_nonfinite_centers_radii_and_vertices() {
        assert_invalid_hachure_arc(quarter_arc(f32::NAN, 100.0));
        assert_invalid_hachure_arc(quarter_arc(f64::NAN, 100.0));
        assert_invalid_hachure_arc(quarter_arc(0.0_f64, f64::INFINITY));
        assert_invalid_hachure_arc(quarter_arc(f32::MAX, f32::MAX));
    }

    fn assert_invalid_arc_fill<F: num_traits::Float + num_traits::FromPrimitive + euclid::Trig>(
        arc: ArcParams<F>,
        mut options: Options,
    ) {
        let drawable = Generator::default().arc(arc, &Some(options.clone()));
        assert_eq!(drawable.sets[0].op_set_type, OpSetType::FillSketch);
        assert!(drawable.sets[0].ops.is_empty());
        assert!(!drawable.sets[1].ops.is_empty());

        let fill =
            renderer::pattern_fill_arc_with_control(arc, &mut options, &mut Counter::new(100_000));
        assert!(matches!(fill, Err(WorkError::InvalidGeometry)));
    }

    #[test]
    fn zigzag_arc_rejects_scanlines_that_cannot_advance() {
        let mut options = options(1.0, FillStyle::ZigZag);
        options.roughness = Some(0.0);
        options.hachure_angle = Some(-90.0);
        options.hachure_gap = Some(1.0);
        let arc_f32 = ArcParams {
            y: (1_u32 << 28) as f32,
            ..quarter_arc(0.0_f32, 256.0)
        };
        let arc_f64 = ArcParams {
            y: (1_u64 << 56) as f64,
            ..quarter_arc(0.0_f64, 256.0)
        };
        assert_invalid_arc_fill(arc_f32, options.clone());
        assert_invalid_arc_fill(arc_f64, options);
    }

    #[test]
    fn dotted_arc_rejects_nan_fill_weight() {
        let mut options = options(1.0, FillStyle::Dots);
        options.roughness = Some(0.0);
        options.fill_weight = Some(f32::NAN);
        assert_invalid_arc_fill(quarter_arc(0.0_f32, 256.0), options.clone());
        assert_invalid_arc_fill(quarter_arc(0.0_f64, 256.0), options);
    }

    #[test]
    fn pattern_arc_limits_infallible_scanline_work() {
        let mut options = options(1.0, FillStyle::Hachure);
        options.roughness = Some(0.0);
        options.hachure_angle = Some(-90.0);
        options.hachure_gap = Some(0.1);
        let arc = quarter_arc(0.0_f64, 200_000.0);
        let drawable = Generator::default().arc(arc, &Some(options.clone()));
        assert_eq!(drawable.sets[0].op_set_type, OpSetType::FillSketch);
        assert!(drawable.sets[0].ops.is_empty());
        assert!(!drawable.sets[1].ops.is_empty());

        let fill =
            renderer::pattern_fill_arc_with_control(arc, &mut options, &mut Counter::new(1_000));
        assert_eq!(fill, Err(WorkError::Interrupted));
    }

    #[test]
    fn controlled_arc_fills_all_pattern_styles() {
        let arc = quarter_arc(0.0_f64, 60.0);
        for style in [
            FillStyle::Hachure,
            FillStyle::CrossHatch,
            FillStyle::Dots,
            FillStyle::Dashed,
            FillStyle::ZigZag,
            FillStyle::ZigZagLine,
        ] {
            let mut options = options(1.0, style);
            let mut legacy_options = options.clone();
            let fill = renderer::pattern_fill_arc_with_control(
                arc,
                &mut options,
                &mut Counter::new(100_000),
            )
            .unwrap();
            let legacy = renderer::pattern_fill_arc(
                arc.x,
                arc.y,
                arc.width,
                arc.height,
                arc.start,
                arc.stop,
                &mut legacy_options,
            );
            assert_eq!(fill.op_set_type, OpSetType::FillSketch);
            assert!(!fill.ops.is_empty(), "style={style}");
            assert_eq!(fill, legacy);
            assert_eq!(options.random(), legacy_options.random());
        }
    }

    #[test]
    fn zigzag_line_rejects_nan_gap_in_both_controlled_entrypoints() {
        let mut options = options(1.0, FillStyle::ZigZagLine);
        options.hachure_gap = Some(f32::NAN);
        let mut polygons = vec![rectangle_points()];
        assert!(matches!(
            renderer::hachure_fill_polygons_with_control(
                &mut polygons,
                &mut options,
                &mut Counter::new(10_000)
            ),
            Err(WorkError::InvalidGeometry)
        ));
        assert!(matches!(
            Generator::default().rectangle_with_control(
                0.0_f64,
                0.0,
                100.0,
                100.0,
                &Some(options),
                &mut Counter::new(10_000)
            ),
            Err(WorkError::InvalidGeometry)
        ));
    }

    #[test]
    fn zigzag_line_retry_keeps_the_configured_gap() {
        let mut options = options(1.0, FillStyle::ZigZagLine);
        options.hachure_gap = Some(20.0);
        options.zigzag_offset = Some(5.0);
        let mut polygons = vec![rectangle_points()];
        let mut fresh_options = options.clone();

        let interrupted = renderer::hachure_fill_polygons_with_control(
            &mut polygons,
            &mut options,
            &mut Counter::new(0),
        );
        assert_eq!(interrupted, Err(WorkError::Interrupted));
        assert_eq!(options.hachure_gap, Some(20.0));

        let retried = renderer::hachure_fill_polygons_with_control(
            &mut polygons,
            &mut options,
            &mut Counter::new(10_000),
        )
        .unwrap();
        let fresh = renderer::hachure_fill_polygons_with_control(
            &mut [rectangle_points()],
            &mut fresh_options,
            &mut Counter::new(10_000),
        )
        .unwrap();
        assert!(!retried.ops.is_empty());
        assert_eq!(retried, fresh);
        assert_eq!(options.hachure_gap, Some(20.0));
        assert_eq!(options.random(), fresh_options.random());
    }

    fn rectangle_points() -> Vec<Point2D<f64>> {
        vec![
            Point2D::new(0.0, 0.0),
            Point2D::new(100.0, 0.0),
            Point2D::new(100.0, 100.0),
            Point2D::new(0.0, 100.0),
        ]
    }

    #[test]
    fn controlled_sort_preserves_stable_ties_and_stops_between_chunks() {
        let input: Vec<_> = (0..96).map(|index| (index % 5, index)).collect();
        let mut expected = input.clone();
        expected.sort_by_key(|value| value.0);
        let mut actual = input.clone();
        sort_by(
            &mut actual,
            |left, right| left.0.cmp(&right.0),
            &mut Counter::new(usize::MAX),
        )
        .unwrap();
        assert_eq!(actual, expected);
        let mut counter = Counter::new(1024);
        assert_eq!(
            sort_by(
                &mut input.clone(),
                |left, right| left.0.cmp(&right.0),
                &mut counter
            ),
            Err(WorkError::Interrupted)
        );
        assert_eq!(counter.used, 1024);
        assert_eq!(counter.rejected, 1);
    }
}
