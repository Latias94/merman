use super::operation::DetourBudget;
use super::pen::Pen;
use super::section::SectionPainter;
use super::step::{
    ALIGN_EPS, aligned, at, caption_crossbar, outward, position, push_knot, steep_crossbar,
    sweep_curve,
};
use super::*;
use crate::route_types::{Axis, Endpoint, KnotKind, SVG_LENGTH_ACCURACY, sweep_handle_fraction};
use RoutePaintMode::{Solved, Strict};
use kurbo::{BezPath, ParamCurve, ParamCurveArclen, PathEl, Rect, Shape, Vec2};

const UNMETERED: RoutePaintWork<'static> = RoutePaintWork::unmetered();

fn svg_path(
    points: &[RoutePoint],
    sides: (Side, Side),
    style: RouteStyle,
    markers: (Marker, Marker),
    curve_terminals: CurveTerminals,
    stitches: &[BorderStitch],
    clearance: Option<EdgeClearance<'_>>,
) -> Result<PaintedRoute, RoutePaintError> {
    svg_with_scratch(
        points,
        sides,
        style,
        markers,
        curve_terminals,
        stitches,
        clearance,
        &mut RoutePaintScratch::default(),
    )
}

#[allow(clippy::too_many_arguments)]
fn svg_with_scratch(
    points: &[RoutePoint],
    sides: (Side, Side),
    style: RouteStyle,
    markers: (Marker, Marker),
    curve_terminals: CurveTerminals,
    stitches: &[BorderStitch],
    clearance: Option<EdgeClearance<'_>>,
    scratch: &mut RoutePaintScratch,
) -> Result<PaintedRoute, RoutePaintError> {
    RoutePaintRequest {
        points,
        sides,
        style,
        markers,
        curve_terminals,
        stitches,
        clearance,
    }
    .paint_svg(scratch, Strict, UNMETERED)
}

fn may_use_rounded_crossbar(
    points: &[RoutePoint],
    sides: (Side, Side),
    markers: (Marker, Marker),
    scratch: &mut RoutePaintScratch,
) -> bool {
    step::may_use_rounded_crossbar(points, sides, markers, scratch, UNMETERED).unwrap()
}

#[cfg(feature = "resources")]
#[test]
fn solved_svg_and_commands_debit_clearance_visits_and_preserve_typed_limits() {
    use crate::Error;
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId};
    use merman_model::OperationPhase;

    let shapes = Clearance::new(vec![(
        Rect::new(-8.0, -40.0, 80.0, 60.0),
        ObstacleOwner::Node(0),
    )])
    .unwrap();
    let guard = shapes.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 0.5);
    let policy = RenderResourcePolicy::unbounded_for_trusted_input();
    let phase = OperationPhase::Emit;
    for style in [RouteStyle::Linear, RouteStyle::Curved] {
        let points = [h(0.0, 0.0), h(100.0, 30.0)];
        let plain = RoutePaintRequest {
            points: &points,
            sides: (Side::Right, Side::Left),
            style,
            markers: (Marker::default(), Marker::default()),
            curve_terminals: CurveTerminals::Smooth,
            stitches: &[],
            clearance: None,
        };
        let inspected = RoutePaintRequest {
            clearance: Some(guard),
            ..plain
        };
        let metered_svg = |request: RoutePaintRequest<'_>, meter| {
            let work = RoutePaintWork::new(meter, phase);
            request
                .paint_svg(&mut RoutePaintScratch::default(), Solved, work)
                .map_err(|error| work.map_error(error, Some("edge")))
        };
        let plain_meter = OperationWorkMeter::new(policy);
        let inspected_meter = OperationWorkMeter::new(policy);
        let expected = metered_svg(plain, &plain_meter).unwrap();
        let actual = metered_svg(inspected, &inspected_meter).unwrap();
        assert_eq!(actual.d, expected.d);
        assert!(inspected_meter.used() > plain_meter.used(), "{style:?}");
        let capped_svg = OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, plain_meter.used())
                .unwrap(),
        );
        assert!(matches!(
            metered_svg(inspected, &capped_svg),
            Err(Error::ResourceLimitExceeded { .. })
        ));

        let command = RouteCommand::MoveTo(Point::new(-1.0, -1.0));
        let mut commands = vec![command];
        let push = |item, commands: &mut Vec<_>| {
            commands.push(item);
            Ok::<_, Infallible>(())
        };
        let plain_meter = OperationWorkMeter::new(policy);
        plain
            .paint_commands(
                &mut RoutePaintScratch::default(),
                Solved,
                &mut commands,
                push,
                RoutePaintWork::new(&plain_meter, phase),
            )
            .unwrap();
        commands.truncate(1);
        let capped_commands = OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, plain_meter.used())
                .unwrap(),
        );
        let work = RoutePaintWork::new(&capped_commands, phase);
        let error = inspected
            .paint_commands(
                &mut RoutePaintScratch::default(),
                Solved,
                &mut commands,
                push,
                work,
            )
            .unwrap_err();
        assert!(matches!(
            error,
            RouteCommandError::Geometry(error)
                if matches!(work.map_error(error, Some("edge")), Error::ResourceLimitExceeded { .. })
        ));
        assert_eq!(commands, [command]);
    }
}

#[test]
fn invalid_clearance_geometry_is_rejected_even_without_obstacles() {
    let clearance = Clearance::default();
    for (translation, stroke) in [
        (Vec2::new(f64::NAN, 0.0), 0.0),
        (Vec2::new(0.0, f64::INFINITY), 0.0),
        (Vec2::ZERO, -1.0),
        (Vec2::ZERO, f64::NAN),
    ] {
        let guard = clearance.for_edge(
            0,
            (Endpoint::Node(0), Endpoint::Node(1)),
            translation,
            stroke,
        );
        let request = RoutePaintRequest {
            points: &[h(0.0, 0.0), h(100.0, 0.0)],
            sides: (Side::Right, Side::Left),
            style: RouteStyle::Linear,
            markers: Default::default(),
            curve_terminals: CurveTerminals::Fixed,
            stitches: &[],
            clearance: Some(guard),
        };
        assert!(matches!(
            request.paint_svg(&mut RoutePaintScratch::default(), Strict, UNMETERED),
            Err(RoutePaintError::InvalidGeometry)
        ));
        assert_eq!(
            guard.blocks_line(Point::ORIGIN, Point::new(100.0, 0.0)),
            Err(RoutePaintError::InvalidGeometry)
        );
        assert_eq!(
            guard.collect_candidates_multi(&[Rect::ZERO], &mut Vec::new()),
            Err(RoutePaintError::InvalidGeometry)
        );
        assert!(matches!(
            guard.with_node_outset(1.0),
            Err(RoutePaintError::InvalidGeometry)
        ));
    }
    let guard = clearance.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 0.0);
    for outset in [-1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            guard.with_node_outset(outset),
            Err(RoutePaintError::InvalidGeometry)
        ));
    }
}

#[test]
fn coincident_knots_preserve_contour_departures_and_gap_boundaries() {
    for (a, b, expected) in [
        (
            KnotKind::Free,
            KnotKind::ContourDeparture,
            KnotKind::ContourDeparture,
        ),
        (
            KnotKind::ContourDeparture,
            KnotKind::Free,
            KnotKind::ContourDeparture,
        ),
        (
            KnotKind::ContourDeparture,
            KnotKind::GapBoundary,
            KnotKind::GapBoundary,
        ),
        (
            KnotKind::GapBoundary,
            KnotKind::ContourDeparture,
            KnotKind::GapBoundary,
        ),
    ] {
        let point = h(10.0, 20.0);
        let mut knots = vec![RoutePoint { kind: a, ..point }];
        push_knot(&mut knots, RoutePoint { kind: b, ..point });
        assert_eq!(
            knots,
            [RoutePoint {
                kind: expected,
                ..point
            }]
        );
    }
}

#[test]
fn route_capacity_overflow_returns_allocation_failure() {
    let mut points: Vec<RoutePoint> = Vec::new();
    assert_eq!(
        UNMETERED.reserve_route(&mut points, usize::MAX),
        Err(RoutePaintError::ShaftAllocationFailed)
    );
    assert!(points.is_empty());
}

#[test]
fn serialized_lines_skip_knots_that_round_to_the_same_point() {
    let mut svg = String::new();
    let mut segments = Vec::new();
    let mut pen = Pen::new(
        Point::ORIGIN,
        false,
        true,
        RouteOutput::<Infallible>::Svg(&mut svg),
        Some(&mut segments),
        UNMETERED,
    );
    pen.start_path(4, RouteStyle::Step).unwrap();
    pen.line(Point::new(3.0, 0.0)).unwrap();
    pen.line(Point::new(3.0, 0.000_000_5)).unwrap();
    pen.line(Point::new(3.0, 4.0)).unwrap();
    assert_eq!(pen.length, Some(7.0));
    pen.finish().unwrap();
    assert_eq!(svg, "M0,0L3,0L3,4");
    assert_eq!(segments.len(), 2);
}

#[test]
fn typed_shaft_bounds_include_the_emitted_line_endpoint() {
    let points = [h(0.0, 0.0), h(15.999_999_5, 0.0)];
    let request = || RoutePaintRequest {
        points: &points,
        sides: (Side::Right, Side::Left),
        style: RouteStyle::Linear,
        markers: (Marker::default(), Marker::default()),
        curve_terminals: CurveTerminals::Fixed,
        stitches: &[],
        clearance: None,
    };
    let mut scratch = RoutePaintScratch::default();
    scratch.record_segments();
    let mut commands = Vec::new();
    let bounds = request()
        .paint_commands(
            &mut scratch,
            Strict,
            &mut commands,
            |command, commands| {
                commands.push(command);
                Ok::<_, Infallible>(())
            },
            UNMETERED,
        )
        .unwrap();
    let end = Point::new(16.0, 0.0);
    assert_eq!(commands.last(), Some(&RouteCommand::LineTo(end)));
    assert_eq!(scratch.segments().last().unwrap().end(), end);
    assert_eq!(bounds.max_x, end.x);
    let svg = request()
        .paint_svg(&mut scratch, Strict, UNMETERED)
        .unwrap();
    assert_eq!(svg.d, "M0,0L16,0");
    assert_eq!(svg.bounds, bounds);
}

#[test]
fn svg_and_commands_use_the_same_snapped_curves_and_arcs() {
    let points = [
        h(0.0, 3.999_999_8),
        h(47.999_999_8, 3.999_999_8),
        v(47.999_999_8, 60.000_000_2),
    ];
    for style in [RouteStyle::Curved, RouteStyle::Rounded(7.999_999_8)] {
        let request = RoutePaintRequest {
            points: &points,
            sides: (Side::Right, Side::Top),
            style,
            markers: Default::default(),
            curve_terminals: CurveTerminals::Smooth,
            stitches: &[],
            clearance: None,
        };
        let mut scratch = RoutePaintScratch::default();
        let svg = request.paint_svg(&mut scratch, Strict, UNMETERED).unwrap();
        let mut commands = Vec::new();
        let bounds = request
            .paint_commands(
                &mut scratch,
                Strict,
                &mut commands,
                |command, commands| {
                    commands.push(command);
                    Ok::<_, Infallible>(())
                },
                UNMETERED,
            )
            .unwrap();
        assert_eq!(bounds, svg.bounds);
        assert_eq!(bounds.min_y, 4.0);
        assert_eq!(bounds.max_x, 48.0);
        assert_eq!(bounds.max_y, 60.0);
        let letters = svg.d.bytes().filter(u8::is_ascii_uppercase);
        let typed = commands.into_iter().map(|command| match command {
            RouteCommand::MoveTo(_) => b'M',
            RouteCommand::LineTo(_) => b'L',
            RouteCommand::CubicTo { .. } => b'C',
            RouteCommand::QuarterArcTo { radius, .. } => {
                assert_eq!(radius, 8.0);
                b'A'
            }
        });
        assert!(letters.eq(typed), "{style:?}: {}", svg.d);
    }
}

fn v(x: f64, y: f64) -> RoutePoint {
    RoutePoint::new(x, y, Axis::Vertical)
}
fn h(x: f64, y: f64) -> RoutePoint {
    RoutePoint::new(x, y, Axis::Horizontal)
}

#[test]
fn touching_unmarked_ports_have_two_commands_in_both_sinks() {
    for delta in [0.0, 5e-10, 5e-7] {
        let points = [h(0., 0.), h(delta, 0.)];
        let request = RoutePaintRequest {
            points: &points,
            sides: (Side::Right, Side::Left),
            style: RouteStyle::Curved,
            markers: Default::default(),
            curve_terminals: CurveTerminals::Smooth,
            stitches: &[],
            clearance: None,
        };
        let mut scratch = RoutePaintScratch::default();
        let mut commands = Vec::new();
        let bounds = request
            .paint_commands(
                &mut scratch,
                Strict,
                &mut commands,
                |command, commands| {
                    commands.push(command);
                    Ok::<_, Infallible>(())
                },
                UNMETERED,
            )
            .unwrap();
        let svg = request.paint_svg(&mut scratch, Strict, UNMETERED).unwrap();
        assert_eq!(svg.d, "M0,0L0,0");
        assert_eq!(svg.bounds, bounds);
        assert_eq!(
            commands,
            [
                RouteCommand::MoveTo(Point::ORIGIN),
                RouteCommand::LineTo(Point::ORIGIN)
            ]
        );
    }
}

#[test]
fn exact_marker_runway_survives_large_coordinate_roundoff() {
    let x = 1e12;
    let mark = marker(0.3, 8.2);
    let end = x + 2.0 * mark.trim + mark.depth;
    assert!(end - mark.trim - (x + mark.trim) < mark.depth);
    let path = svg_path(
        &[h(x, 0.), h(end, 0.)],
        (Side::Right, Side::Left),
        RouteStyle::Curved,
        (mark, mark),
        CurveTerminals::Smooth,
        &[],
        None,
    )
    .unwrap();
    assert_eq!(path.bounds.min_x, x + mark.trim);
    assert_eq!(path.bounds.max_x, end - mark.trim);
}

#[test]
fn route_parameters_reject_non_finite_and_negative_values() {
    let points = [h(0., 0.), h(50., 0.)];
    let request = RoutePaintRequest {
        points: &points,
        sides: (Side::Right, Side::Left),
        style: RouteStyle::Curved,
        markers: Default::default(),
        curve_terminals: CurveTerminals::Smooth,
        stitches: &[],
        clearance: None,
    };
    let mut scratch = RoutePaintScratch::default();
    for invalid in [-1., f64::NAN, f64::INFINITY] {
        for bad in [
            RoutePaintRequest {
                style: RouteStyle::Rounded(invalid),
                ..request
            },
            RoutePaintRequest {
                markers: (
                    Marker {
                        width: invalid,
                        ..Default::default()
                    },
                    Marker::default(),
                ),
                ..request
            },
        ] {
            assert!(matches!(
                bad.paint_svg(&mut scratch, Strict, UNMETERED),
                Err(RoutePaintError::InvalidGeometry)
            ));
        }
    }
}

#[test]
fn on_axis_curved_and_rounded_shafts_detour_around_foreign_nodes() {
    let points = [h(0., 0.), h(100., 0.)];
    let node = Rect::new(40., -5., 60., 5.);
    let tree = Clearance::new(vec![(node, ObstacleOwner::Node(2))]).unwrap();
    let guard = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.);
    for style in [RouteStyle::Curved, RouteStyle::Rounded(8.)] {
        let painted = svg_path(
            &points,
            (Side::Right, Side::Left),
            style,
            (marker(2., 8.), marker(2., 8.)),
            CurveTerminals::Smooth,
            &[],
            Some(guard),
        )
        .unwrap();
        let shaft = segments(&painted);
        assert!(shaft.len() > 1, "{}", painted.d);
        assert!(!samples_inside(&painted, node.inflate(1., 1.)));
        assert_eq!(shaft.first().unwrap().end(), Point::new(10., 0.));
        assert_eq!(shaft.last().unwrap().start(), Point::new(90., 0.));
    }
}

#[test]
fn solved_route_relaxes_outsets_before_soft_obstacles() {
    let points = [h(0., 0.), h(100., 0.)];
    let node = Rect::new(-5., 1., 5., 8.);
    let label = Rect::new(45., -4., 55., 4.);
    let tree = Clearance::new(vec![
        (node, ObstacleOwner::Node(2)),
        (label, ObstacleOwner::EdgeLabel(1)),
    ])
    .unwrap();
    let guard = tree
        .for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 2.)
        .with_node_outset(4.)
        .unwrap();
    let request = RoutePaintRequest {
        points: &points,
        sides: (Side::Right, Side::Left),
        style: RouteStyle::Curved,
        markers: Default::default(),
        curve_terminals: CurveTerminals::Smooth,
        stitches: &[],
        clearance: Some(guard),
    };
    let mut scratch = RoutePaintScratch::default();
    assert!(matches!(
        request.paint_svg(&mut scratch, Strict, UNMETERED),
        Err(RoutePaintError::NoClearDetour)
    ));
    let path = request.paint_svg(&mut scratch, Solved, UNMETERED).unwrap();
    assert!(!samples_inside(&path, node));
    assert!(!samples_inside(&path, label), "{}", path.d);
}

fn marker(trim: f64, depth: f64) -> Marker {
    Marker {
        trim,
        depth,
        width: 10.0,
    }
}

#[test]
fn measured_centerline_matches_the_serialized_path_with_the_same_tolerance() {
    let points = [
        v(1024.1, 3.37),
        v(1024.1, 39.1),
        v(-13.41, 102.7),
        v(-13.41, 160.13),
    ];
    let sides = (Side::Bottom, Side::Top);
    let markers = (Marker::default(), marker(4.0, 10.0));
    let mut scratch = RoutePaintScratch::default();
    let mut paint = |style, measure| {
        if measure {
            scratch.measure_length();
        }
        let path = svg_with_scratch(
            &points,
            sides,
            style,
            markers,
            CurveTerminals::Smooth,
            &[],
            None,
            &mut scratch,
        )
        .unwrap();
        (path, scratch.measured_length())
    };
    for style in [RouteStyle::Curved, RouteStyle::Step, RouteStyle::Linear] {
        let (painted, length) = paint(style, true);
        let parsed = BezPath::from_svg(&painted.d).unwrap();
        assert_eq!(
            length,
            Some(parsed.perimeter(SVG_LENGTH_ACCURACY)),
            "{style:?}"
        );
        assert_eq!(paint(style, false).1, None);
    }
    assert_eq!(paint(RouteStyle::Rounded(6.0), true).1, None);
}

fn segments(p: &PaintedRoute) -> Vec<PathSeg> {
    let path = BezPath::from_svg(&p.d).unwrap();
    let b = path.bounding_box();
    for (actual, expected) in [
        (p.bounds.min_x, b.x0),
        (p.bounds.min_y, b.y0),
        (p.bounds.max_x, b.x1),
        (p.bounds.max_y, b.y1),
    ] {
        assert!(
            (actual - expected).abs() < 1e-8,
            "{actual} vs {expected}, {}",
            p.d
        );
    }
    path.segments().collect()
}

fn samples_inside(path: &PaintedRoute, obstacle: kurbo::Rect) -> bool {
    BezPath::from_svg(&path.d)
        .unwrap()
        .segments()
        .any(|segment| {
            (0..=4096).any(|i| {
                let p = segment.eval(i as f64 / 4096.);
                p.x > obstacle.x0 + 1e-6
                    && p.x < obstacle.x1 - 1e-6
                    && p.y > obstacle.y0 + 1e-6
                    && p.y < obstacle.y1 - 1e-6
            })
        })
}

#[test]
fn track_curves_stay_between_pinned_gap_boundaries() {
    let pinned = |mut point: RoutePoint| {
        point.kind = KnotKind::GapBoundary;
        point
    };
    let route = [
        v(0., 0.),
        pinned(v(0., 24.)),
        v(0., 50.),
        h(100., 50.),
        pinned(v(100., 72.)),
        v(100., 140.),
    ];
    let path = svg_path(
        &route,
        (Side::Bottom, Side::Top),
        RouteStyle::Curved,
        (Marker::default(), marker(4., 10.)),
        CurveTerminals::Smooth,
        &[],
        None,
    )
    .unwrap();
    let segments = segments(&path);
    let curves: Vec<_> = segments
        .iter()
        .filter_map(|segment| match segment {
            PathSeg::Cubic(curve) => Some(*curve),
            _ => None,
        })
        .collect();
    assert_eq!(curves.len(), 2);
    assert_eq!(curves[0].p0, Point::new(0., 24.));
    assert_eq!(curves[0].p3, curves[1].p0);
    assert_eq!(curves[1].p3, Point::new(100., 72.));
    assert!(segments.last().unwrap().arclen(1e-8) >= 10.);
}

#[test]
fn smooth_departure_preserves_the_solved_turn_start_and_marked_shaft() {
    let path = svg_path(
        &[v(0., 0.), v(0., 12.), v(90., 30.), v(90., 50.)],
        (Side::Bottom, Side::Top),
        RouteStyle::Curved,
        (Marker::default(), marker(4., 10.)),
        CurveTerminals::Smooth,
        &[],
        None,
    )
    .unwrap();
    let [
        PathSeg::Line(start),
        PathSeg::Cubic(curve),
        PathSeg::Line(end),
    ] = segments(&path)[..]
    else {
        panic!("{}", path.d);
    };
    assert_eq!((start.p0, start.p1), (Point::ZERO, Point::new(0., 12.)));
    assert_eq!(curve.p0, start.p1);
    assert_eq!(curve.p1.x, curve.p0.x);
    assert_eq!(curve.p3, Point::new(90., 30.));
    assert_eq!((end.p0, end.p1), (curve.p3, Point::new(90., 46.)));
}

#[test]
fn a_long_straight_approach_stays_outside_the_terminal_curve() {
    let path = svg_path(
        &[v(100., 0.), v(100., 12.), v(0., 54.), v(0., 450.)],
        (Side::Bottom, Side::Top),
        RouteStyle::Curved,
        (Marker::default(), marker(4., 10.)),
        CurveTerminals::Smooth,
        &[],
        None,
    )
    .unwrap();
    let [
        PathSeg::Line(_),
        PathSeg::Cubic(curve),
        PathSeg::Line(shaft),
    ] = segments(&path)[..]
    else {
        panic!("{}", path.d);
    };
    assert_eq!(curve.p3, Point::new(0., 54.));
    assert_eq!(shaft.p1, Point::new(0., 446.));
}

#[test]
fn wide_corners_clear_foreign_labels_without_changing_the_other_turn_or_stitches() {
    let points = [
        h(0., 5.),
        h(10., 5.),
        v(10., 80.),
        h(190., 80.),
        v(190., 10.),
        h(200., 10.),
    ];
    let stitches = [
        BorderStitch {
            edge: 0,
            group: 0,
            point: 1,
            side: Side::Right,
        },
        BorderStitch {
            edge: 0,
            group: 1,
            point: 4,
            side: Side::Left,
        },
    ];
    let obstacle = kurbo::Rect::new(158., 20., 188., 71.);
    let delta = Vec2::new(732., -127.);
    let markers = (Marker::default(), Marker::default());
    let endpoints = (Endpoint::Node(3), Endpoint::Node(7));
    let tree = Clearance::new(vec![(obstacle + delta, ObstacleOwner::EdgeLabel(1))]).unwrap();
    for style in [RouteStyle::Curved, RouteStyle::Rounded(40.)] {
        let paint = |guard| {
            svg_path(
                &points,
                (Side::Right, Side::Left),
                style,
                markers,
                CurveTerminals::Fixed,
                &stitches,
                guard,
            )
            .unwrap()
        };
        let original = paint(None);
        assert!(samples_inside(&original, obstacle));
        let result = paint(Some(tree.for_edge(0, endpoints, delta, 1.5)));
        assert!(
            !samples_inside(&result, obstacle.inflate(1.5, 1.5)),
            "{}",
            result.d
        );
        let curves = |path: &PaintedRoute| -> Vec<_> {
            segments(path)
                .into_iter()
                .filter(|s| !matches!(s, PathSeg::Line(_)))
                .collect()
        };
        assert_eq!(curves(&original)[0], curves(&result)[0]);
        assert!(curves(&result).len() >= 2);
        for stitch in &stitches {
            assert!(
                segments(&result)
                    .iter()
                    .any(|leg| leg.end() == position(points[stitch.point as usize]))
            );
        }
        assert_eq!(
            original.d,
            paint(Some(tree.for_edge(1, endpoints, delta, 1.5))).d
        );
    }
}

#[test]
fn only_the_unsafe_sweep_changes_and_foreign_node_and_group_title_ownership_are_distinct() {
    let points = [h(0., 0.), h(10., 0.), h(110., 50.), h(120., 50.)];
    let obstacle = kurbo::Rect::new(25., 0.75, 35., 5.);
    fn paint(points: &[RoutePoint], guard: Option<EdgeClearance<'_>>) -> PaintedRoute {
        svg_path(
            points,
            (Side::Right, Side::Left),
            RouteStyle::Curved,
            (Marker::default(), Marker::default()),
            CurveTerminals::Fixed,
            &[],
            guard,
        )
        .unwrap()
    }
    let original = paint(&points, None);
    assert!(samples_inside(&original, obstacle));
    for (owner, endpoints, protected) in [
        (
            ObstacleOwner::Node(4),
            (Endpoint::Node(4), Endpoint::Node(5)),
            false,
        ),
        (
            ObstacleOwner::Node(4),
            (Endpoint::Node(3), Endpoint::Node(5)),
            true,
        ),
        (
            ObstacleOwner::GroupTitle(4),
            (Endpoint::Group(4), Endpoint::Node(5)),
            true,
        ),
    ] {
        let tree = Clearance::new(vec![(obstacle, owner)]).unwrap();
        let result = paint(&points, Some(tree.for_edge(1, endpoints, Vec2::ZERO, 0.)));
        assert_eq!(samples_inside(&result, obstacle), !protected);
        assert_eq!(result.d == original.d, !protected);
        assert!(result.d.contains('C'));
        assert_eq!(segments(&result).first(), segments(&original).first());
        assert_eq!(segments(&result).last(), segments(&original).last());
    }
}

#[test]
fn a_blocked_sweep_and_chord_detour_without_moving_stitches_or_markers() {
    let points = [h(0., 0.), h(20., 0.), h(120., 60.), h(140., 60.)];
    let stitches = [1, 2].map(|point| BorderStitch {
        edge: 0,
        group: point,
        point,
        side: Side::Left,
    });
    let obstacles = [
        kurbo::Rect::new(45., 10., 95., 50.),
        kurbo::Rect::new(116., -2., 124., 6.),
        kurbo::Rect::new(16., 54., 24., 66.),
    ];
    let tree = Clearance::new(
        obstacles
            .into_iter()
            .map(|rect| (rect, ObstacleOwner::EdgeLabel(1)))
            .collect(),
    )
    .unwrap();
    let markers = (marker(3., 8.), marker(2., 9.));
    let path = svg_path(
        &points,
        (Side::Right, Side::Left),
        RouteStyle::Curved,
        markers,
        CurveTerminals::Fixed,
        &stitches,
        Some(tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.)),
    )
    .unwrap();
    assert_eq!(path.d.matches('M').count(), 1);
    for obstacle in obstacles {
        assert!(
            !samples_inside(&path, obstacle.inflate(1., 1.)),
            "{}",
            path.d
        );
    }
    let segments = segments(&path);
    assert_eq!(segments[0].start(), Point::new(3., 0.));
    assert_eq!(segments[0].end(), Point::new(11., 0.));
    for stitch in stitches {
        let port = position(points[stitch.point as usize]);
        assert!(
            segments
                .windows(2)
                .any(|pair| pair[0].end() == port && pair[1].start() == port)
        );
    }
    assert_eq!(segments.last().unwrap().start(), Point::new(129., 60.));
    assert_eq!(segments.last().unwrap().end(), Point::new(138., 60.));
}

#[test]
fn a_fixed_sweep_point_inside_a_foreign_box_returns_an_error() {
    let points = [h(0., 0.), h(20., 0.), h(120., 60.), h(140., 60.)];
    let tree = Clearance::new(vec![(
        kurbo::Rect::new(18., -2., 22., 2.),
        ObstacleOwner::GroupTitle(0),
    )])
    .unwrap();
    let result = svg_path(
        &points,
        (Side::Right, Side::Left),
        RouteStyle::Curved,
        (marker(3., 8.), marker(2., 9.)),
        CurveTerminals::Fixed,
        &[],
        Some(tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.)),
    );
    assert!(matches!(result, Err(RoutePaintError::NoClearDetour)));
}

#[cfg(feature = "layout-shoal")]
#[test]
fn solved_exterior_sweep_keeps_its_stitch_and_terminal_shaft() {
    let points = [
        v(68., 0.),
        v(68., 34.),
        v(68., 41.),
        RoutePoint::gap_boundary(34., 82., Axis::Vertical),
        v(34., 110.),
        h(0., 110.),
        v(0., 152.),
        v(0., 164.),
    ];
    let stitches = [BorderStitch {
        edge: 0,
        point: 1,
        group: 0,
        side: Side::Bottom,
    }];
    let tree = Clearance::default();
    let endpoints = (Endpoint::Node(0), Endpoint::Node(1));
    let offset = Vec2::new(800., -200.);
    let request = RoutePaintRequest {
        points: &points,
        sides: (Side::Bottom, Side::Top),
        style: RouteStyle::Curved,
        markers: (Marker::default(), marker(4., 8.)),
        curve_terminals: CurveTerminals::Smooth,
        stitches: &stitches,
        clearance: Some(tree.for_edge(0, endpoints, offset, 1.)),
    };
    let mut scratch = RoutePaintScratch::default();
    let original = request.paint_svg(&mut scratch, Strict, UNMETERED).unwrap();
    scratch.measure_length();
    scratch.record_segments();
    let simplified = request.paint_svg(&mut scratch, Solved, UNMETERED).unwrap();
    let pieces = segments(&simplified);
    assert_eq!(pieces, scratch.segments());
    assert_eq!(
        scratch.measured_length(),
        Some(
            BezPath::from_svg(&simplified.d)
                .unwrap()
                .perimeter(SVG_LENGTH_ACCURACY)
        )
    );
    let [
        PathSeg::Line(through_border),
        PathSeg::Line(guard),
        PathSeg::Cubic(sweep),
        PathSeg::Line(shaft),
    ] = pieces.as_slice()
    else {
        panic!("{}", simplified.d);
    };
    assert_eq!(through_border.p1, position(points[1]));
    assert_eq!(guard.p1, position(points[2]));
    assert_eq!(sweep.p0.x, sweep.p1.x);
    assert_eq!(sweep.p2.x, sweep.p3.x);
    assert_eq!(shaft.p0.x, shaft.p1.x);
    assert_eq!(shaft.p1, Point::new(0., 160.));
    assert!(shaft.length() >= 8.);

    for obstacle in [Rect::new(50., 64., 51., 66.), Rect::new(56., 64., 57., 68.)] {
        let tree = Clearance::new(vec![(obstacle + offset, ObstacleOwner::GroupTitle(1))]).unwrap();
        let guarded = RoutePaintRequest {
            clearance: Some(tree.for_edge(0, endpoints, offset, 1.)),
            ..request
        }
        .paint_svg(&mut scratch, Solved, UNMETERED)
        .unwrap();
        assert_eq!(guarded.d, original.d);
        assert!(!samples_inside(&guarded, obstacle.inflate(1., 1.)));
    }
    assert_eq!(
        RoutePaintRequest {
            clearance: None,
            ..request
        }
        .paint_svg(&mut scratch, Solved, UNMETERED)
        .unwrap()
        .d,
        original.d
    );

    let crowded = Clearance::new(vec![
        (
            Rect::new(30., 70., 39., 100.) + offset,
            ObstacleOwner::EdgeLabel(0),
        );
        600
    ])
    .unwrap();
    let budget_limited = RoutePaintRequest {
        clearance: Some(crowded.for_edge(0, endpoints, offset, 1.)),
        ..request
    };
    assert_eq!(
        budget_limited
            .paint_svg(&mut scratch, Solved, UNMETERED)
            .unwrap()
            .d,
        original.d
    );
}

#[cfg(feature = "layout-shoal")]
#[test]
fn solved_curves_drop_only_small_free_jogs() {
    let tree = Clearance::default();
    let guard = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.);
    let mut scratch = RoutePaintScratch::default();
    for (join, cubics) in [
        (v(6., 50.), 0),
        (v(8., 50.), 2),
        (RoutePoint::gap_boundary(6., 50., Axis::Vertical), 2),
    ] {
        let route = RoutePaintRequest {
            points: &[v(0., 0.), v(0., 20.), join, v(0., 80.), v(0., 100.)],
            sides: (Side::Bottom, Side::Top),
            style: RouteStyle::Curved,
            markers: (marker(3., 8.), marker(4., 8.)),
            curve_terminals: CurveTerminals::Smooth,
            stitches: &[],
            clearance: Some(guard),
        }
        .paint_svg(&mut scratch, Solved, UNMETERED)
        .unwrap();
        assert_eq!(route.d.matches('C').count(), cubics, "{}", route.d);
        if cubics == 0 {
            assert_eq!(route.d, "M0,3L0,96");
        }
    }
}

#[test]
fn solved_route_recovers_from_a_same_face_sibling_at_its_contact() {
    let points = [h(0., 0.), h(36., 22.), h(100., 22.)];
    let endpoints = (Endpoint::Node(0), Endpoint::Node(1));
    let sibling = Marker {
        trim: 2.,
        depth: 10.,
        width: 14.,
    };
    let body = Rect::new(18., 5., 30., 16.);
    let tree = Clearance::new(vec![
        marker_obstacle(1, endpoints.0, h(0., 3.), Side::Right, sibling).unwrap(),
        (body, ObstacleOwner::Node(2)),
    ])
    .unwrap();
    let request = RoutePaintRequest {
        points: &points,
        sides: (Side::Right, Side::Left),
        style: RouteStyle::Curved,
        markers: (Marker::default(), marker(2., 9.)),
        curve_terminals: CurveTerminals::Smooth,
        stitches: &[],
        clearance: Some(
            tree.for_edge(0, endpoints, Vec2::ZERO, 1.)
                .with_terminal_contacts((points[0], points[2])),
        ),
    };
    let mut scratch = RoutePaintScratch::default();
    assert!(matches!(
        request.paint_svg(&mut scratch, Strict, UNMETERED),
        Err(RoutePaintError::NoClearDetour)
    ));
    scratch.record_segments();
    scratch.measure_length();
    let path = request.paint_svg(&mut scratch, Solved, UNMETERED).unwrap();
    assert!(!samples_inside(&path, body.inflate(1., 1.)), "{}", path.d);
    assert_eq!(scratch.segments()[0].start(), Point::ORIGIN);
    let last = scratch.segments().last().unwrap();
    assert_eq!(last.start(), Point::new(89., 22.));
    assert_eq!(last.end(), Point::new(98., 22.));
    assert!(scratch.measured_length().is_some_and(|n| n > 98.));
}

#[test]
fn solved_route_skips_a_trapped_knot_and_preserves_the_stitch_and_command_prefix() {
    let points = [h(0., 0.), h(20., 8.), h(60., 25.), h(130., 25.)];
    let stitches = [BorderStitch {
        edge: 0,
        point: 2,
        group: 0,
        side: Side::Right,
    }];
    let body = Rect::new(17., 4., 23., 12.);
    let tree = Clearance::new(vec![(body, ObstacleOwner::Node(2))]).unwrap();
    let request = RoutePaintRequest {
        points: &points,
        sides: (Side::Right, Side::Left),
        style: RouteStyle::Curved,
        markers: (marker(2., 8.), marker(3., 9.)),
        curve_terminals: CurveTerminals::Smooth,
        stitches: &stitches,
        clearance: Some(tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.)),
    };
    let mut scratch = RoutePaintScratch::default();
    assert!(matches!(
        request.paint_svg(&mut scratch, Strict, UNMETERED),
        Err(RoutePaintError::NoClearDetour)
    ));
    let path = request.paint_svg(&mut scratch, Solved, UNMETERED).unwrap();
    assert!(!samples_inside(&path, body.inflate(1., 1.)), "{}", path.d);
    let prefix = RouteCommand::MoveTo(Point::new(-7., -9.));
    let mut commands = vec![prefix];
    request
        .paint_commands(
            &mut scratch,
            Solved,
            &mut commands,
            |command, commands| {
                commands.push(command);
                Ok::<_, Infallible>(())
            },
            UNMETERED,
        )
        .unwrap();
    assert_eq!(commands[0], prefix);
    assert_eq!(commands[1], RouteCommand::MoveTo(Point::new(2., 0.)));
    assert!(commands[2..].contains(&RouteCommand::LineTo(position(points[2]))));
    assert_eq!(
        commands[2..]
            .iter()
            .filter(|c| matches!(c, RouteCommand::MoveTo(_)))
            .count(),
        0
    );
    assert_eq!(
        commands.last(),
        Some(&RouteCommand::LineTo(Point::new(127., 25.)))
    );

    let mut commands = vec![prefix];
    let error = request.paint_commands(
        &mut scratch,
        Solved,
        &mut commands,
        |command, commands| {
            commands.push(command);
            Err("output limit")
        },
        UNMETERED,
    );
    assert_eq!(error.unwrap_err(), RouteCommandError::Sink("output limit"));
    assert_eq!(commands, [prefix]);
}

#[test]
fn solved_route_propagates_an_exhausted_detour_budget() {
    let points = [h(0., 0.), h(240., 60.)];
    let obstacle = Rect::new(80., -2., 170., 62.);
    let tree = Clearance::new(vec![(obstacle, ObstacleOwner::EdgeLabel(1)); 5000]).unwrap();
    let request = RoutePaintRequest {
        points: &points,
        sides: (Side::Right, Side::Left),
        style: RouteStyle::Curved,
        markers: (Marker::default(), Marker::default()),
        curve_terminals: CurveTerminals::Smooth,
        stitches: &[],
        clearance: Some(tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.)),
    };
    assert!(matches!(
        request.paint_svg(&mut RoutePaintScratch::default(), Solved, UNMETERED),
        Err(RoutePaintError::DetourBudgetExceeded)
    ));
}

#[test]
fn coincident_marker_contacts_preserve_the_shaft_and_other_obstacles() {
    let points = [h(0., 0.), h(12., 0.), h(120., 30.), h(140., 30.)];
    let offset = Vec2::new(1024., -256.);
    let layout_contact = |p: RoutePoint| RoutePoint {
        x: p.x + offset.x,
        y: p.y + offset.y,
        ..p
    };
    let contacts = (layout_contact(points[0]), layout_contact(points[3]));
    let endpoints = (Endpoint::Node(4), Endpoint::Group(1));
    let marker = Marker {
        trim: 2.,
        depth: 10.,
        width: 16.,
    };
    let bound = |port, side| marker_bounds(port, side, marker).unwrap();
    let port = contacts.0;
    let marker_for =
        |endpoint, contact| ObstacleOwner::Marker(1, TerminalContact::new(endpoint, contact));
    let adjacent = RoutePoint {
        y: port.y + 1.,
        ..port
    };
    let co_terminal = Clearance::new(vec![
        (bound(port, Side::Right), marker_for(endpoints.0, port)),
        (
            bound(port, Side::Top),
            marker_for(endpoints.0, v(port.x, port.y)),
        ),
    ])
    .unwrap();
    for style in [RouteStyle::Curved, RouteStyle::Step] {
        let paint = |clearance: Option<&Clearance>| {
            svg_path(
                &points,
                (Side::Right, Side::Left),
                style,
                (Marker::default(), Marker::default()),
                CurveTerminals::Smooth,
                &[],
                clearance.map(|tree| {
                    tree.for_edge(0, endpoints, offset, 1.)
                        .with_terminal_contacts(contacts)
                }),
            )
        };
        for (rect, owner) in [
            (
                bound(adjacent, Side::Right),
                marker_for(endpoints.0, adjacent),
            ),
            (
                bound(port, Side::Right),
                marker_for(Endpoint::Node(5), port),
            ),
            (bound(port, Side::Right), ObstacleOwner::GroupTitle(1)),
        ] {
            let tree = Clearance::new(vec![(rect, owner)]).unwrap();
            assert!(
                matches!(paint(Some(&tree)), Err(RoutePaintError::NoClearDetour)),
                "{style:?} through {owner:?}"
            );
        }
        assert_eq!(paint(Some(&co_terminal)).unwrap().d, paint(None).unwrap().d);
    }
}

#[test]
fn both_markers_keep_their_full_depth_on_all_sides_and_styles() {
    let markers = (marker(3.0, 18.0), marker(7.0, 23.0));
    for (s, t) in [
        (Side::Bottom, Side::Top),
        (Side::Top, Side::Bottom),
        (Side::Right, Side::Left),
        (Side::Left, Side::Right),
    ] {
        let n = outward(s);
        let axis = if n.x == 0.0 {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        let a = Point::new(-24.25, 7.75);
        let b = a + n * 120.0 + Vec2::new(-n.y, n.x) * 80.0;
        for style in [
            RouteStyle::Curved,
            RouteStyle::Rounded(15.0),
            RouteStyle::Linear,
            RouteStyle::StepBefore,
            RouteStyle::StepAfter,
            RouteStyle::Step,
        ] {
            let path = svg_path(
                &[at(a, axis), at(b, axis)],
                (s, t),
                style,
                markers,
                CurveTerminals::Fixed,
                &[],
                None,
            )
            .unwrap();
            let segs = segments(&path);
            let (start, end) = (segs[0], *segs.last().unwrap());
            assert_eq!(start.start(), a + n * 3.0);
            assert_eq!(end.end(), b - n * 7.0);
            assert!(
                matches!((start, end), (PathSeg::Line(_), PathSeg::Line(_))),
                "{}",
                path.d
            );
            for (seg, depth) in [(start, 18.0), (end, 23.0)] {
                let shaft = seg.end() - seg.start();
                assert!(shaft.dot(n) >= depth && shaft.cross(n) == 0.0, "{}", path.d);
            }
        }
    }
}

#[test]
fn vertical_and_horizontal_sweeps_use_the_arrival_axis_and_adaptive_handles() {
    let m = Marker::default();
    for (pts, sides, along, across) in [
        (
            [v(0.0, 0.0), v(2000.0, 60.0)],
            (Side::Bottom, Side::Top),
            Vec2::new(0., 48.),
            2000.,
        ),
        (
            [h(0.0, 0.0), h(80.0, 40.0)],
            (Side::Right, Side::Left),
            Vec2::new(68., 0.),
            40.,
        ),
    ] {
        let path = svg_path(
            &pts,
            sides,
            RouteStyle::Curved,
            (m, m),
            CurveTerminals::Fixed,
            &[],
            None,
        )
        .unwrap();
        let [
            PathSeg::Line(start),
            PathSeg::Cubic(curve),
            PathSeg::Line(end),
        ] = segments(&path)[..]
        else {
            panic!("{}", path.d);
        };
        let handle = along * sweep_handle_fraction(across, along.hypot());
        assert_eq!(curve.p0, start.p1);
        assert_eq!(curve.p3, end.p0);
        assert_eq!(curve.p1, curve.p0 + handle);
        assert_eq!(curve.p2, curve.p3 - handle);
    }
}

#[test]
fn a_steep_sweep_uses_a_clear_rounded_crossbar() {
    let points = [h(0., 0.), h(80., 200.)];
    let obstacle = kurbo::Rect::new(34., 80., 46., 120.);
    let clearance = Clearance::new(vec![(obstacle, ObstacleOwner::GroupTitle(0))]).unwrap();
    let paint = |clearance: Option<&Clearance>| {
        svg_path(
            &points,
            (Side::Right, Side::Left),
            RouteStyle::Curved,
            (Marker::default(), Marker::default()),
            CurveTerminals::Smooth,
            &[],
            clearance.map(|tree| {
                tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.)
            }),
        )
        .unwrap()
    };
    let painted = paint(Some(&clearance));
    let [
        PathSeg::Line(start),
        PathSeg::Cubic(first),
        PathSeg::Line(crossbar),
        PathSeg::Cubic(second),
        PathSeg::Line(end),
    ] = segments(&painted)[..]
    else {
        panic!("{}", painted.d);
    };
    assert_eq!(start.p0, Point::ORIGIN);
    assert_eq!(end.p1, Point::new(80., 200.));
    assert_eq!(crossbar.p0.x, crossbar.p1.x);
    assert_eq!((first.p0, first.p3), (start.p1, crossbar.p0));
    assert_eq!((second.p0, second.p3), (crossbar.p1, end.p0));
    assert!(!samples_inside(&painted, obstacle.inflate(1., 1.)));

    let outside = kurbo::Rect::new(12., -2., 15., 2.);
    let blocked = Clearance::new(vec![(outside, ObstacleOwner::GroupTitle(0))]).unwrap();
    let fallback = paint(Some(&blocked));
    assert_eq!(fallback.d, paint(None).d);
    assert!(!samples_inside(&fallback, outside.inflate(1., 1.)));
}

#[test]
fn crossbar_preflight_checks_the_sweep_after_marker_trimming() {
    let sides = (Side::Right, Side::Left);
    let mut scratch = RoutePaintScratch::default();
    let plain = (Marker::default(), Marker::default());
    assert!(!may_use_rounded_crossbar(
        &[h(0., 0.), h(200., 60.)],
        sides,
        plain,
        &mut scratch,
    ));

    let mut points = [h(0., 0.), h(110., 200.)];
    assert!(!may_use_rounded_crossbar(
        &points,
        sides,
        plain,
        &mut scratch
    ));
    let marker = Marker {
        depth: 10.,
        trim: 5.,
        width: 5.,
    };
    assert!(may_use_rounded_crossbar(
        &points,
        sides,
        (marker, marker),
        &mut scratch,
    ));
    points[0].kind = KnotKind::ContourDeparture;
    assert!(!may_use_rounded_crossbar(
        &points,
        sides,
        (marker, marker),
        &mut scratch,
    ));
}

#[cfg(all(feature = "layout-shoal", feature = "resources"))]
#[test]
fn fan_500_certificates_skip_all_tree_walks_and_keep_guarded_geometry() {
    use merman_layout_shoal as shoal;

    for fan_in in [false, true] {
        let marker = Marker {
            trim: 4.0,
            depth: 12.619_429_464_123_963,
            width: 14.0,
        };
        let mut graph = shoal::Graph::default();
        graph.nodes = (0..500)
            .map(|id| {
                let mut node = shoal::NodeSpec::new(
                    shoal::Size {
                        width: 56.0,
                        height: 37.0,
                    },
                    id,
                );
                node.port_span = Some(0.0);
                node
            })
            .collect();
        graph.edges = (1..500)
            .map(|id| {
                let ends = if fan_in { [id, 0] } else { [0, id] }.map(shoal::NodeId);
                let mut edge = shoal::EdgeSpec::new(ends[0].into(), ends[1].into());
                edge.end_marker = shoal::MarkerMetrics {
                    length: marker.trim + marker.depth,
                    width: marker.width,
                };
                edge.set_marker_runways([0.0, marker.trim + marker.depth]);
                edge
            })
            .collect();
        let mut options = shoal::Options::default();
        options.spacing.node = 140.0;
        options.spacing.rank = 75.0;
        let layout = shoal::layout(&graph, &options).unwrap();
        let ends = |index: usize| {
            if fan_in {
                (Endpoint::Node(index as u32 + 1), Endpoint::Node(0))
            } else {
                (Endpoint::Node(0), Endpoint::Node(index as u32 + 1))
            }
        };
        let mut obstacles: Vec<_> = layout
            .nodes
            .iter()
            .enumerate()
            .map(|(id, rect)| {
                (
                    Rect::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height),
                    ObstacleOwner::Node(id as u32),
                )
            })
            .collect();
        obstacles.extend(
            layout
                .edges
                .iter()
                .enumerate()
                .filter_map(|(index, route)| {
                    marker_obstacle(
                        index,
                        ends(index).1,
                        *route.points.last().unwrap(),
                        route.ports.1,
                        marker,
                    )
                }),
        );
        ClearanceStats::take();
        let tree = Clearance::new(obstacles).unwrap();
        let mut scratch = RoutePaintScratch::default();
        let mut certified_direct = 0;
        let mut certified_crossbar = 0;
        let mut bvh_queries = 0;
        for (index, route) in layout.edges.iter().enumerate() {
            assert!(
                route.corridor_clearance > 1.0,
                "{fan_in}, {index}: {route:?}"
            );
            let markers = (Marker::default(), marker);
            let probe = may_use_rounded_crossbar(&route.points, route.ports, markers, &mut scratch);
            let mode = if probe {
                assert!(
                    UNMETERED
                        .centered_crossbar_is_certified(&route.points, route.ports, &scratch, 1e-6)
                        .unwrap()
                );
                RoutePaintMode::CertifiedCenteredCrossbar
            } else {
                RoutePaintMode::CertifiedSweep
            };
            let bare = RoutePaintRequest {
                points: &route.points,
                sides: route.ports,
                style: RouteStyle::Curved,
                markers,
                curve_terminals: CurveTerminals::Smooth,
                stitches: &[],
                clearance: None,
            };
            let guard = tree
                .for_edge(index, ends(index), Vec2::ZERO, 1.0)
                .with_terminal_contacts((route.points[0], *route.points.last().unwrap()));
            let reference = RoutePaintRequest {
                clearance: Some(guard),
                ..bare
            };
            let baseline = reference
                .paint_svg(&mut scratch, Strict, UNMETERED)
                .unwrap();
            let stats = ClearanceStats::take();
            assert_eq!(stats.bvh_builds, usize::from(index == 0));
            bvh_queries += stats.bvh_queries;
            let fast = bare.paint_svg(&mut scratch, mode, UNMETERED).unwrap();
            let stats = ClearanceStats::take();
            assert_eq!((stats.bvh_builds, stats.bvh_queries), (0, 0));
            certified_direct += stats.certified_direct;
            certified_crossbar += stats.certified_crossbar;
            assert_eq!(fast.d, baseline.d, "{fan_in}, {index}");
            assert!(
                segments(&fast).into_iter().all(|segment| match segment {
                    PathSeg::Line(line) => !guard.blocks_line(line.p0, line.p1).unwrap(),
                    PathSeg::Cubic(curve) => !guard.blocks_cubic(curve).unwrap(),
                    PathSeg::Quad(_) => false,
                }),
                "{fan_in}, {index}: {}",
                fast.d
            );
            ClearanceStats::take();
        }
        assert_eq!(certified_direct + certified_crossbar, 499);
        assert!(certified_crossbar > 0);
        assert!(bvh_queries >= 499);
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn an_obstacle_touching_only_a_crossbar_corner_keeps_the_guarded_candidate_order() {
    let points = [v(0.0, 0.0), v(200.0, 80.0)];
    let plain = RoutePaintRequest {
        points: &points,
        sides: (Side::Bottom, Side::Top),
        style: RouteStyle::Curved,
        markers: (Marker::default(), Marker::default()),
        curve_terminals: CurveTerminals::Smooth,
        stitches: &[],
        clearance: None,
    };
    let mut scratch = RoutePaintScratch::default();
    let fast = plain
        .paint_svg(
            &mut scratch,
            RoutePaintMode::CertifiedCenteredCrossbar,
            UNMETERED,
        )
        .unwrap();
    let wall = Rect::new(6.0, 32.0, 9.0, 34.0);
    assert!(samples_inside(&fast, wall));
    assert!(!samples_inside(
        &plain.paint_svg(&mut scratch, Strict, UNMETERED).unwrap(),
        wall
    ));
    for owner in [
        ObstacleOwner::EdgeLabel(1),
        ObstacleOwner::Node(2),
        ObstacleOwner::Marker(
            1,
            TerminalContact::new(Endpoint::Node(0), v(0.5, 0.0)).on_side(Side::Bottom),
        ),
    ] {
        ClearanceStats::take();
        let tree = Clearance::new(vec![(wall, owner)]).unwrap();
        let guard = tree
            .for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 3.0)
            .with_terminal_contacts((points[0], points[1]));
        let guarded = RoutePaintRequest {
            clearance: Some(guard),
            ..plain
        };
        let actual = guarded.paint_svg(&mut scratch, Solved, UNMETERED).unwrap();
        let stats = ClearanceStats::take();
        assert_eq!(stats.bvh_builds, 1);
        assert!(stats.bvh_queries > 0);
        assert_ne!(actual.d, fast.d);
        assert!(!samples_inside(&actual, wall.inflate(3.0, 3.0)));
    }
}

#[test]
fn crossbar_preflight_matches_painted_geometry_at_the_eligibility_limits() {
    let clearance = Clearance::default();
    let guard = clearance.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.);
    let sides = (Side::Bottom, Side::Top);
    let markers = (Marker::default(), Marker::default());
    let mut scratch = RoutePaintScratch::default();
    for (run, width, expected_crossbar) in [
        (15., 49., false),
        (16., 48., false),
        (16., 49., true),
        (31., 70., true),
        (32., 70., false),
        (144., 960., true),
        (144., 961., false),
    ] {
        let points = [v(0., 0.), v(width, run)];
        assert_eq!(
            may_use_rounded_crossbar(&points, sides, markers, &mut scratch),
            expected_crossbar,
            "preflight for {width} by {run}"
        );
        let painted = svg_path(
            &points,
            sides,
            RouteStyle::Curved,
            markers,
            CurveTerminals::Smooth,
            &[],
            Some(guard),
        )
        .unwrap();
        let segments = segments(&painted);
        assert!(
            segments
                .iter()
                .any(|segment| matches!(segment, PathSeg::Cubic(_)))
        );
        assert_eq!(
            segments.iter().any(|segment| matches!(segment,
                PathSeg::Line(line) if line.p0.y == line.p1.y && line.p0.x != line.p1.x
            )),
            expected_crossbar,
            "{}",
            painted.d
        );
    }
}

#[test]
fn a_steep_crossbar_keeps_an_attached_caption() {
    let end = h(80., 200.);
    let label = kurbo::Rect::new(34., 96., 46., 104.);
    let title = kurbo::Rect::new(36., 130., 44., 140.);
    let tree = Clearance::new(vec![(title, ObstacleOwner::GroupTitle(0))]).unwrap();
    let guard = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.);
    let sweep = sweep_curve(Point::ORIGIN, end, false, 1.0);
    assert!(clearance::cubic_enters(sweep, label));
    assert!(!guard.blocks_cubic(sweep).unwrap());
    let mut candidates = Vec::new();
    assert!(
        steep_crossbar(Point::ORIGIN, end, guard, &mut candidates)
            .unwrap()
            .is_some()
    );
    let captioned = guard.with_label_bounds(Some(label));
    assert!(
        steep_crossbar(Point::ORIGIN, end, captioned, &mut candidates)
            .unwrap()
            .is_none()
    );
}

#[test]
fn offset_cubics_have_ordered_handles_in_each_flow_direction() {
    for (axis, sides) in [
        (Axis::Vertical, (Side::Bottom, Side::Top)),
        (Axis::Vertical, (Side::Top, Side::Bottom)),
        (Axis::Horizontal, (Side::Right, Side::Left)),
        (Axis::Horizontal, (Side::Left, Side::Right)),
    ] {
        let sign = if matches!(sides.0, Side::Top | Side::Left) {
            -1.0
        } else {
            1.0
        };
        let point = |along, across| match axis {
            Axis::Vertical => v(across, sign * along),
            Axis::Horizontal => h(sign * along, across),
        };
        let progress = |p: Point| match axis {
            Axis::Vertical => sign * p.y,
            Axis::Horizontal => sign * p.x,
        };
        let mut previous = 0.48;
        for ratio in [0.5, 1.0, 2.0, 4.0, 8.0, 20.0] {
            let marker = Marker::default();
            let points = [point(0.0, 0.0), point(112.0, ratio * 100.0)];
            let painted = svg_path(
                &points,
                sides,
                RouteStyle::Curved,
                (marker, marker),
                CurveTerminals::Fixed,
                &[],
                None,
            )
            .unwrap();
            let [PathSeg::Line(_), PathSeg::Cubic(curve), PathSeg::Line(_)] =
                segments(&painted)[..]
            else {
                panic!("{}", painted.d);
            };
            let [start, first, second, end] =
                [curve.p0, curve.p1, curve.p2, curve.p3].map(progress);
            let fraction = (first - start) / (end - start);
            assert!(first <= second, "{sides:?}, ratio {ratio}: {}", painted.d);
            assert!((0.25 - 1e-9..=previous + 1e-9).contains(&fraction));
            previous = fraction;
        }
    }
}

#[test]
fn rounded_quarters_share_short_legs_and_wide_turns_use_both_handles() {
    let points = [v(0.0, 0.0), v(0.0, 30.0), h(16.0, 30.0), v(16.0, 90.0)];
    let m = Marker::default();
    let paint = |style| {
        svg_path(
            &points,
            (Side::Bottom, Side::Top),
            style,
            (m, m),
            CurveTerminals::Fixed,
            &[],
            None,
        )
        .unwrap()
    };
    let rounded = paint(RouteStyle::Rounded(50.0));
    assert!(
        rounded.d.contains("L0,22A8,8 0 0,0 8,30A8,8 0 0,1 16,38"),
        "{}",
        rounded.d
    );
    segments(&rounded);
    let wide = paint(RouteStyle::Curved);
    let curves: Vec<_> = BezPath::from_svg(&wide.d)
        .unwrap()
        .elements()
        .iter()
        .filter_map(|e| {
            if let PathEl::CurveTo(a, b, c) = *e {
                Some((a, b, c))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(curves.len(), 2);
    assert_eq!(curves[0].2, Point::new(8.0, 30.0));
    assert!((curves[0].0.y - (6.0 + 0.62 * 24.0)).abs() < 1e-12);
    assert!((curves[0].1.x - (8.0 - 0.62 * 8.0)).abs() < 1e-12);
    segments(&wide);
}

#[test]
fn a_captioned_step_between_borders_uses_one_clear_crossbar() {
    use kurbo::Rect;

    let points = [
        v(0., 0.),
        v(0., 10.),
        h(20., 10.),
        v(20., 45.),
        v(36., 75.),
        v(36., 90.),
    ];
    let unblocked = Clearance::default();
    let neighboring_label = (Rect::new(4., 39., 12., 45.), ObstacleOwner::EdgeLabel(1));
    let one_side_blocked = Clearance::new(vec![neighboring_label]).unwrap();
    let both_sides_blocked = Clearance::new(vec![
        neighboring_label,
        (Rect::new(4., 19., 12., 25.), ObstacleOwner::GroupTitle(4)),
    ])
    .unwrap();
    fn guard(clearance: &Clearance) -> EdgeClearance<'_> {
        clearance
            .for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 0.)
            .with_label_bounds(Some(Rect::new(-12., 28., 48., 36.)))
    }
    let mut svg = String::new();
    let pen = Pen::new(
        position(points[0]),
        true,
        false,
        RouteOutput::<Infallible>::Svg(&mut svg),
        None,
        UNMETERED,
    );
    let mut painter = SectionPainter {
        pen,
        style: RouteStyle::StepAfter,
        clearance: Some(guard(&unblocked)),
        budget: &mut DetourBudget::new(UNMETERED, false),
    };
    let mut route = Vec::new();
    let mut body = Vec::new();
    let mut spline_points = Vec::new();
    let mut batches = Vec::new();
    let mut buffers = section::SectionBuffers {
        route: &mut route,
        body: &mut body,
        spline_points: &mut spline_points,
        batches: &mut batches,
    };
    painter
        .draw_section(&points, (None, None), &mut buffers, None)
        .unwrap();
    painter.pen.finish().unwrap();
    assert_eq!(svg, "M0,0L0,42L36,42L36,90");
    let fallback = caption_crossbar(&points, RouteStyle::StepAfter, guard(&one_side_blocked))
        .unwrap()
        .unwrap();
    assert_eq!((fallback[1].y, fallback[2].y), (22.0, 22.0));
    assert!(
        caption_crossbar(&points, RouteStyle::StepBefore, guard(&both_sides_blocked))
            .unwrap()
            .is_none()
    );
    let target_lane_only = guard(&unblocked).with_label_bounds(Some(Rect::new(29., 28., 43., 36.)));
    let attached = caption_crossbar(&points, RouteStyle::StepAfter, target_lane_only)
        .unwrap()
        .unwrap();
    assert_eq!((attached[1].y, attached[2].y), (22.0, 22.0));

    for label in [
        Rect::new(f64::NAN, 28., 43., 36.),
        Rect::new(16., 28., 24., 36.),
        Rect::new(22., 28., 37., 36.),
    ] {
        assert!(
            caption_crossbar(
                &points,
                RouteStyle::StepAfter,
                guard(&unblocked).with_label_bounds(Some(label)),
            )
            .unwrap()
            .is_none()
        );
    }
}

#[test]
fn steps_move_only_the_internal_crossbar_and_keep_u_turns_outside() {
    let m = marker(4.0, 10.0);
    let paint = |p: &[RoutePoint], sides, style| {
        svg_path(p, sides, style, (m, m), CurveTerminals::Fixed, &[], None).unwrap()
    };
    let sides = (Side::Bottom, Side::Top);
    let z = [v(0.0, 0.0), v(0.0, 50.0), h(100.0, 50.0), v(100.0, 100.0)];
    let u = [v(0.0, 0.0), v(0.0, 140.0), h(100.0, 140.0), v(100.0, 100.0)];
    for (style, y) in [
        (RouteStyle::Step, 50.0),
        (RouteStyle::StepBefore, 16.0),
        (RouteStyle::StepAfter, 84.0),
    ] {
        for p in [&z[..], &[z[0], z[3]]] {
            let path = paint(p, sides, style);
            assert!(
                segments(&path)
                    .into_iter()
                    .any(|s| s.start() == Point::new(0.0, y) && s.end() == Point::new(100.0, y)),
                "{}",
                path.d
            );
        }
        let path = paint(&u, (Side::Bottom, Side::Bottom), style);
        assert!(segments(&path).into_iter().any(
            |s| s.start() == Point::new(0.0, 140.0) && s.end() == Point::new(100.0, 140.0)
        ));
    }
    let internal = [v(0.0, 0.0), v(0.0, 20.0), v(60.0, 60.0), v(60.0, 100.0)];
    assert!(
        paint(&internal, sides, RouteStyle::StepBefore)
            .d
            .contains("L60,30")
    );

    // Moving a step crossbar must be declined when the relocated shaft would hit an obstacle
    // or when the section starts/ends at a compound border stitch.
    let obstacle = Clearance::new(vec![(
        kurbo::Rect::new(-10.0, 55.0, 10.0, 75.0),
        ObstacleOwner::Node(99),
    )])
    .unwrap();
    let blocked = svg_path(
        &z,
        sides,
        RouteStyle::StepAfter,
        (m, m),
        CurveTerminals::Fixed,
        &[],
        Some(obstacle.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.0)),
    )
    .unwrap();
    assert!(
        segments(&blocked)
            .into_iter()
            .any(|s| s.start() == Point::new(0.0, 50.0) && s.end() == Point::new(100.0, 50.0)),
        "StepAfter must keep Shoal's clear y=50 crossbar when y=84 hits an obstacle: {}",
        blocked.d
    );
    let stitched_route = [
        v(0.0, 0.0),
        v(0.0, 20.0),
        v(0.0, 40.0),
        h(100.0, 40.0),
        v(100.0, 100.0),
    ];
    let stitch = BorderStitch {
        edge: 0,
        point: 1,
        group: 0,
        side: Side::Bottom,
    };
    let stitched = svg_path(
        &stitched_route,
        sides,
        RouteStyle::StepAfter,
        (m, m),
        CurveTerminals::Fixed,
        &[stitch],
        None,
    )
    .unwrap();
    assert!(
        segments(&stitched)
            .into_iter()
            .any(|s| s.start() == Point::new(0.0, 40.0) && s.end() == Point::new(100.0, 40.0)),
        "StepAfter must preserve stitched compound corridor crossbars: {}",
        stitched.d
    );
}

#[test]
fn straight_route_styles_detour_around_blocked_offset_legs() {
    let points = [v(0.0, 0.0), v(100.0, 100.0)];
    let tree = Clearance::new(vec![(
        kurbo::Rect::new(45.0, 12.0, 55.0, 88.0),
        ObstacleOwner::GroupTitle(0),
    )])
    .unwrap();
    let guard = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.0);
    for style in [
        RouteStyle::Step,
        RouteStyle::StepBefore,
        RouteStyle::StepAfter,
        RouteStyle::Linear,
    ] {
        let route = svg_path(
            &points,
            (Side::Bottom, Side::Top),
            style,
            (marker(4.0, 10.0), marker(4.0, 10.0)),
            CurveTerminals::Fixed,
            &[],
            Some(guard),
        )
        .unwrap();
        let segments = segments(&route);
        assert!(
            segments.iter().all(|segment| {
                matches!(segment, PathSeg::Line(_))
                    && (!style.stepped() || aligned(segment.start(), segment.end()))
                    && !guard.blocks_line(segment.start(), segment.end()).unwrap()
            }),
            "{style:?}: {}",
            route.d
        );
        assert_eq!(segments[0].start(), Point::new(0.0, 4.0));
        assert_eq!(segments[0].end(), Point::new(0.0, 14.0));
        assert_eq!(segments.last().unwrap().start(), Point::new(100.0, 86.0));
        assert_eq!(segments.last().unwrap().end(), Point::new(100.0, 96.0));
    }
}

#[test]
fn linear_preserves_an_interior_diagonal_and_discards_duplicate_contacts() {
    let points = [
        v(0.0, 0.0),
        v(0.0, 0.0),
        v(0.0, 20.0),
        h(70.0, 45.0),
        h(120.0, 45.0),
        h(120.0, 45.0),
    ];
    let request = || RoutePaintRequest {
        points: &points,
        sides: (Side::Bottom, Side::Left),
        style: RouteStyle::Linear,
        markers: (marker(4.0, 12.0), marker(2.0, 8.0)),
        curve_terminals: CurveTerminals::Fixed,
        stitches: &[],
        clearance: None,
    };
    let mut scratch = RoutePaintScratch::default();
    let mut commands = Vec::new();
    let bounds = request()
        .paint_commands(
            &mut scratch,
            Strict,
            &mut commands,
            |command, commands| {
                commands.push(command);
                Ok::<_, Infallible>(())
            },
            UNMETERED,
        )
        .unwrap();
    assert_eq!(
        commands,
        [
            RouteCommand::MoveTo(Point::new(0.0, 4.0)),
            RouteCommand::LineTo(Point::new(0.0, 16.0)),
            RouteCommand::LineTo(Point::new(0.0, 20.0)),
            RouteCommand::LineTo(Point::new(70.0, 45.0)),
            RouteCommand::LineTo(Point::new(110.0, 45.0)),
            RouteCommand::LineTo(Point::new(118.0, 45.0)),
        ]
    );
    assert_eq!(
        bounds,
        Bounds {
            min_x: 0.0,
            min_y: 4.0,
            max_x: 118.0,
            max_y: 45.0,
        }
    );
    let svg = request()
        .paint_svg(&mut scratch, Strict, UNMETERED)
        .unwrap();
    assert_eq!(svg.d, "M0,4L0,16L0,20L70,45L110,45L118,45");
    assert_eq!(svg.bounds, bounds);
}

#[test]
fn command_sink_failure_stops_at_the_failed_command_and_resets_scratch() {
    let points = [h(0.0, 0.0), h(20.0, 0.0), h(80.0, 40.0)];
    let request = || RoutePaintRequest {
        points: &points,
        sides: (Side::Right, Side::Left),
        style: RouteStyle::Linear,
        markers: (Marker::default(), Marker::default()),
        curve_terminals: CurveTerminals::Fixed,
        stitches: &[],
        clearance: None,
    };
    let mut scratch = RoutePaintScratch::default();
    scratch.measure_length();
    let expected = request()
        .paint_svg(&mut scratch, Strict, UNMETERED)
        .unwrap();
    assert!(scratch.measured_length().is_some());

    scratch.measure_length();
    let mut offered = Vec::new();
    let result = request().paint_commands(
        &mut scratch,
        Strict,
        &mut Vec::<()>::new(),
        |command, _| {
            offered.push(command);
            match command {
                RouteCommand::MoveTo(_) => Ok(()),
                _ => Err(command),
            }
        },
        UNMETERED,
    );
    let failed = RouteCommand::LineTo(Point::new(LEAD, 0.0));
    assert_eq!(result, Err(RouteCommandError::Sink(failed)));
    assert_eq!(offered, [RouteCommand::MoveTo(Point::ORIGIN), failed]);
    assert_eq!(scratch.measured_length(), None);

    let recovered = request()
        .paint_svg(&mut scratch, Strict, UNMETERED)
        .unwrap();
    assert_eq!(recovered.d, expected.d);
    assert_eq!(recovered.bounds, expected.bounds);
    assert_eq!(scratch.measured_length(), None);
}

#[test]
fn straight_routes_share_the_runway_and_empty_routes_have_no_paint_bounds() {
    let m = marker(3.0, 14.0);
    let paint = |p: &[RoutePoint]| {
        svg_path(
            p,
            (Side::Right, Side::Left),
            RouteStyle::Curved,
            (m, m),
            CurveTerminals::Fixed,
            &[],
            None,
        )
    };
    let path = paint(&[h(0.0, 0.0), h(18.0, 0.0), h(26.0, 0.0)]).unwrap();
    assert_eq!(path.d, "M3,0L23,0");
    assert!(paint(&[]).is_err());
    assert!(paint(&[h(0.0, 0.0); 2]).is_err());
    assert!(paint(&[h(0.0, 0.0), h(f64::NAN, 1.0)]).is_err());
    assert!(paint(&[h(0.0, 0.0), h(5.0, 0.0)]).is_err());
    assert!(paint(&[h(0.0, 0.0), h(19.0, 0.0)]).is_err());
    assert!(paint(&[h(-f64::MAX, 2.0), h(f64::MAX, 1.0)]).is_err());
}

#[test]
fn short_opposing_marker_leads_keep_the_sweep_forward() {
    let markers = (marker(2.0, 3.0), marker(2.0, 3.0));
    for (points, sides, across) in [
        ([h(0.0, 0.0), h(12.0, 0.0)], (Side::Right, Side::Left), 0.0),
        ([h(0.0, 0.0), h(12.0, 9.0)], (Side::Right, Side::Left), 9.0),
        ([h(12.0, 0.0), h(0.0, 9.0)], (Side::Left, Side::Right), 9.0),
    ] {
        let route = svg_path(
            &points,
            sides,
            RouteStyle::Curved,
            markers,
            CurveTerminals::Smooth,
            &[],
            None,
        )
        .unwrap();
        let path = BezPath::from_svg(&route.d).unwrap();
        let forward = if sides.0 == Side::Right { 1.0 } else { -1.0 };
        let first = path.segments().next().unwrap();
        let last = path.segments().last().unwrap();
        assert!((first.end().x - first.start().x) * forward >= markers.0.depth);
        assert!((last.end().x - last.start().x) * forward >= markers.1.depth);
        assert_eq!(path.segments().last().unwrap().end().y, across);
        assert!(
            path.segments().all(|segment| {
                (segment.end().x - segment.start().x) * forward > 0.0
                    && (0..10).all(|step| {
                        let at = f64::from(step) / 10.0;
                        (segment.eval(at + 0.1).x - segment.eval(at).x) * forward > 0.0
                    })
            }),
            "{}",
            route.d
        );
        assert!((route.bounds.min_x - 2.0).abs() < 1e-9);
        assert!((route.bounds.max_x - 10.0).abs() < 1e-9);
    }
}

#[test]
fn short_opposing_marker_steps_keep_the_terminal_legs_forward() {
    let markers = (marker(2.0, 3.0), marker(2.0, 3.0));
    let mut scratch = RoutePaintScratch::default();
    for (style, points, sides) in [
        (
            RouteStyle::Step,
            [h(0., 0.), h(4., 0.), v(4., 9.), h(12., 9.)],
            (Side::Right, Side::Left),
        ),
        (
            RouteStyle::StepBefore,
            [v(0., 0.), v(0., 8.), h(9., 8.), v(9., 12.)],
            (Side::Bottom, Side::Top),
        ),
        (
            RouteStyle::StepAfter,
            [h(12., 0.), h(8., 0.), v(8., 9.), h(0., 9.)],
            (Side::Left, Side::Right),
        ),
    ] {
        let normal = outward(sides.0);
        for points in [&[points[0], points[3]][..], points.as_slice()] {
            scratch.record_segments();
            let route = RoutePaintRequest {
                points,
                sides,
                style,
                markers,
                curve_terminals: CurveTerminals::Fixed,
                stitches: &[],
                clearance: None,
            }
            .paint_svg(&mut scratch, Solved, UNMETERED)
            .unwrap();
            let segments = scratch.segments();
            let first = segments.first().unwrap();
            let last = segments.last().unwrap();
            assert_eq!(first.start(), position(points[0]) + normal * markers.0.trim);
            assert_eq!(
                last.end(),
                position(*points.last().unwrap()) - normal * markers.1.trim
            );
            assert!((first.end() - first.start()).dot(normal) >= markers.0.depth);
            assert!((last.end() - last.start()).dot(normal) >= markers.1.depth);
            assert!(
                segments.iter().all(|segment| {
                    let (a, b) = (segment.start(), segment.end());
                    matches!(segment, PathSeg::Line(_))
                        && aligned(a, b)
                        && (b - a).dot(normal) >= 0.0
                }),
                "{style:?}: {}",
                route.d,
            );
        }
    }
}

#[test]
fn short_opposing_marker_crossbars_keep_rounded_and_fixed_curves_forward() {
    let markers = (marker(2.0, 3.0), marker(2.0, 3.0));
    for style in [RouteStyle::Rounded(8.0), RouteStyle::Curved] {
        for level in [4.0, 6.0, 8.0] {
            let points = [h(0., 0.), h(level, 0.), v(level, 9.), h(12., 9.)];
            let route = svg_path(
                &points,
                (Side::Right, Side::Left),
                style,
                markers,
                CurveTerminals::Fixed,
                &[],
                None,
            )
            .unwrap();
            let shaft = segments(&route);
            let first = shaft.first().unwrap();
            let last = shaft.last().unwrap();
            assert_eq!(first.start(), Point::new(2., 0.));
            assert_eq!(last.end(), Point::new(10., 9.));
            assert!(first.end().x - first.start().x >= markers.0.depth);
            assert!(last.end().x - last.start().x >= markers.1.depth);
            assert!(
                shaft.iter().all(|segment| {
                    (0..10).all(|step| {
                        let t = f64::from(step) / 10.0;
                        segment.eval(t + 0.1).x >= segment.eval(t).x - ALIGN_EPS
                    })
                }),
                "{style:?}, crossbar at {level}: {}",
                route.d,
            );
            assert!(
                shaft
                    .iter()
                    .any(|segment| matches!(segment, PathSeg::Cubic(_)))
            );
        }
    }
}

#[test]
fn solved_short_axis_shaft_recovers_when_only_a_soft_obstacle_blocks_it() {
    let points = [h(0., 0.), h(12., 0.)];
    let endpoints = (Endpoint::Node(0), Endpoint::Node(1));
    let blockers = [
        (Rect::new(5., -1., 7., 1.), ObstacleOwner::EdgeLabel(1)),
        marker_obstacle(1, Endpoint::Node(2), h(5., 0.), Side::Right, marker(0., 2.)).unwrap(),
    ];
    let mut scratch = RoutePaintScratch::default();
    for blocker in blockers {
        let tree = Clearance::new(vec![blocker]).unwrap();
        let guard = tree.for_edge(0, endpoints, Vec2::ZERO, 0.);
        for style in [
            RouteStyle::Linear,
            RouteStyle::Step,
            RouteStyle::StepBefore,
            RouteStyle::StepAfter,
        ] {
            let request = RoutePaintRequest {
                points: &points,
                sides: (Side::Right, Side::Left),
                style,
                markers: (marker(2., 5.), marker(2., 4.)),
                curve_terminals: CurveTerminals::Fixed,
                stitches: &[],
                clearance: Some(guard),
            };
            assert!(matches!(
                request.paint_svg(&mut scratch, Strict, UNMETERED),
                Err(RoutePaintError::NoClearDetour)
            ));
            let route = request.paint_svg(&mut scratch, Solved, UNMETERED).unwrap();
            assert_eq!(route.d, "M2,0L10,0", "{style:?}");
            let mut commands = Vec::new();
            request
                .paint_commands(
                    &mut scratch,
                    Solved,
                    &mut commands,
                    |command, commands| {
                        commands.push(command);
                        Ok::<_, Infallible>(())
                    },
                    UNMETERED,
                )
                .unwrap();
            assert_eq!(
                commands,
                [
                    RouteCommand::MoveTo(Point::new(2., 0.)),
                    RouteCommand::LineTo(Point::new(10., 0.)),
                ]
            );
            let impossible = RoutePaintRequest {
                markers: (marker(2., 9.), request.markers.1),
                ..request
            };
            assert!(matches!(
                impossible.paint_svg(&mut scratch, Solved, UNMETERED),
                Err(RoutePaintError::InvalidGeometry)
            ));
        }
    }
}

#[test]
fn opposing_unmarked_ports_can_share_a_perpendicular_span() {
    let route = svg_path(
        &[h(5.0, 0.0), h(5.0, 32.0)],
        (Side::Right, Side::Left),
        RouteStyle::Curved,
        (Marker::default(), Marker::default()),
        CurveTerminals::Smooth,
        &[],
        None,
    )
    .unwrap();
    assert_eq!(route.d, "M5,0L5,32");
}

#[test]
fn route_paint_scratch_reuses_both_buffers_after_an_invalid_route() {
    let paint = |points: &[RoutePoint], scratch: &mut RoutePaintScratch| {
        svg_with_scratch(
            points,
            (Side::Bottom, Side::Top),
            RouteStyle::Curved,
            (marker(3.0, 12.0), marker(3.0, 12.0)),
            CurveTerminals::Smooth,
            &[],
            None,
            scratch,
        )
    };
    let mut scratch = RoutePaintScratch::default();
    let points = [v(0.0, 0.0), v(24.0, 70.0)];
    let expected = paint(&points, &mut scratch).unwrap();
    let buffers = (scratch.knots.as_ptr(), scratch.body.as_ptr());
    assert!(matches!(
        paint(&[points[0], v(f64::NAN, 70.0)], &mut scratch),
        Err(RoutePaintError::InvalidGeometry)
    ));
    let actual = paint(&points, &mut scratch).unwrap();
    assert_eq!(actual.d, expected.d);
    assert_eq!(actual.bounds, expected.bounds);
    assert_eq!(buffers, (scratch.knots.as_ptr(), scratch.body.as_ptr()));
}

#[test]
fn straight_path_capacity_depends_on_simplified_points() {
    let paint = |points: &[RoutePoint]| {
        svg_path(
            points,
            (Side::Right, Side::Left),
            RouteStyle::Curved,
            (Marker::default(), Marker::default()),
            CurveTerminals::Smooth,
            &[],
            None,
        )
        .unwrap()
        .d
    };
    let points: Vec<_> = (0..4096).map(|x| h(f64::from(x), 0.0)).collect();
    let short = paint(&[points[0], points[4095]]);
    let long = paint(&points);
    assert_eq!(long, "M0,0L4095,0");
    assert_eq!(long.capacity(), short.capacity());
}

#[test]
fn step_expansion_reuses_the_knot_and_body_buffers() {
    let points = [h(0.0, 0.0), h(100.0, 80.0)];
    let paint = |scratch: &mut RoutePaintScratch| {
        svg_with_scratch(
            &points,
            (Side::Right, Side::Top),
            RouteStyle::StepBefore,
            (marker(3.0, 12.0), marker(4.0, 12.0)),
            CurveTerminals::Fixed,
            &[],
            None,
            scratch,
        )
        .unwrap()
    };
    let buffers = |scratch: &RoutePaintScratch| {
        let mut pointers = [scratch.knots.as_ptr(), scratch.body.as_ptr()];
        pointers.sort_unstable();
        pointers
    };
    let mut scratch = RoutePaintScratch::default();
    let expected = paint(&mut scratch);
    paint(&mut scratch);
    let pointers = buffers(&scratch);
    let actual = paint(&mut scratch);
    assert_eq!(actual.d, expected.d);
    assert_eq!(actual.bounds, expected.bounds);
    assert_eq!(buffers(&scratch), pointers);
}

#[test]
fn recorded_segments_match_the_serialized_shaft() {
    let route = [h(0., 0.), h(48., 0.), v(48., 64.), h(100., 64.)];
    let mut scratch = RoutePaintScratch::default();
    for style in [
        RouteStyle::Linear,
        RouteStyle::Curved,
        RouteStyle::Rounded(5.0),
        RouteStyle::StepAfter,
    ] {
        scratch.record_segments();
        let painted = svg_with_scratch(
            &route,
            (Side::Right, Side::Left),
            style,
            (marker(3., 12.), marker(3., 12.)),
            CurveTerminals::Fixed,
            &[],
            None,
            &mut scratch,
        )
        .unwrap();
        let parsed = segments(&painted);
        assert_eq!(parsed.len(), scratch.segments().len(), "{style:?}");
        for (expected, actual) in parsed.iter().zip(scratch.segments()) {
            for t in [0., 0.25, 0.5, 0.75, 1.] {
                assert!(
                    (expected.eval(t) - actual.eval(t)).hypot() < 1e-9,
                    "{style:?}"
                );
            }
        }
    }
}

#[test]
fn every_curve_passes_through_the_shared_group_port_in_one_subpath() {
    let route = [
        h(0., 0.),
        h(32., 0.),
        v(32., 20.),
        v(32., 92.),
        h(160., 92.),
    ];
    let stitch = BorderStitch {
        edge: 0,
        point: 2,
        group: 0,
        side: Side::Top,
    };
    let port = position(route[stitch.point as usize]);
    for style in [
        RouteStyle::Curved,
        RouteStyle::Rounded(80.),
        RouteStyle::StepBefore,
        RouteStyle::StepAfter,
        RouteStyle::Linear,
    ] {
        let markers = (marker(3., 12.), marker(3., 12.));
        let path = svg_path(
            &route,
            (Side::Right, Side::Left),
            style,
            markers,
            CurveTerminals::Fixed,
            &[stitch],
            None,
        )
        .unwrap();
        assert_eq!(path.d.matches('M').count(), 1, "{style:?}");
        let segments = segments(&path);
        assert!(
            segments
                .windows(2)
                .any(|pair| pair[0].end() == port && pair[1].start() == port),
            "{style:?}: {}",
            path.d
        );
    }
}

#[test]
fn tight_bounds_use_bezier_extrema_not_control_points() {
    let mut write = |_| Ok::<_, Infallible>(());
    let mut p = Pen::new(
        Point::new(-1.0, 0.0),
        false,
        false,
        RouteOutput::Commands(&mut write),
        None,
        UNMETERED,
    );
    p.start_path(2, RouteStyle::Curved).unwrap();
    p.cubic(
        Point::new(-1.0, 10.0),
        Point::new(3.0, 10.0),
        Point::new(3.0, 0.0),
    )
    .unwrap();
    assert_eq!(
        p.finish().unwrap(),
        Bounds {
            min_x: -1.0,
            min_y: 0.0,
            max_x: 3.0,
            max_y: 7.5
        }
    );
}

#[test]
fn self_loop_with_one_ulp_drift_keeps_both_curved_and_rounded_corners() {
    let base_x = 37.78_f64;
    let drifted_x = base_x - 7.105_427_357_601_002e-15_f64;
    let points = [
        h(70.4, 104.25),
        h(base_x, 104.25),
        v(drifted_x, 126.75),
        h(70.4, 126.75),
    ];
    let markers = (Marker::default(), marker(4.0, 12.6194));

    let curved = svg_path(
        &points,
        (Side::Left, Side::Left),
        RouteStyle::Curved,
        markers,
        CurveTerminals::Smooth,
        &[],
        None,
    )
    .unwrap();
    let cubic_count = segments(&curved)
        .into_iter()
        .filter(|seg| matches!(seg, PathSeg::Cubic(_)))
        .count();
    assert!(
        cubic_count >= 2,
        "curved self-loop must curve both corners despite 1-ULP drift: {}",
        curved.d
    );

    let rounded = svg_path(
        &points,
        (Side::Left, Side::Left),
        RouteStyle::Rounded(6.0),
        markers,
        CurveTerminals::Fixed,
        &[],
        None,
    )
    .unwrap();
    assert!(
        rounded.d.matches('A').count() >= 2,
        "rounded self-loop must emit both corner arcs despite 1-ULP drift: {}",
        rounded.d
    );
}

#[test]
fn shared_shelf_midpoint_emits_no_sub_epsilon_line_micro_segments() {
    let points = [
        v(92.985_f64, 40.0),
        v(92.985_f64, 89.61942946412395),
        h(60.419_f64, 89.61942946412395),
        v(60.419_f64, 166.61942946412395),
        h(92.985_f64, 166.61942946412395),
        v(92.985_f64, 210.0),
    ];
    for style in [RouteStyle::Curved, RouteStyle::Rounded(10.0)] {
        let painted = svg_path(
            &points,
            (Side::Bottom, Side::Top),
            style,
            (Marker::default(), marker(4.0, 12.6194)),
            CurveTerminals::Smooth,
            &[],
            None,
        )
        .unwrap();
        for seg in segments(&painted) {
            if let PathSeg::Line(line) = seg {
                let len = (line.p1 - line.p0).hypot();
                assert!(
                    len > 1e-6,
                    "emitted degenerate {len:.3e} line micro-segment in {style:?}: {}",
                    painted.d
                );
            }
        }
    }
}

#[test]
fn pen_rejects_non_finite_lines_and_arcs_before_writing() {
    let mut svg = String::new();
    let mut pen = Pen::new(
        Point::ORIGIN,
        false,
        false,
        RouteOutput::<Infallible>::Svg(&mut svg),
        None,
        UNMETERED,
    );
    pen.start_path(2, RouteStyle::Rounded(4.0)).unwrap();
    for coordinate in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let point = Point::new(4.0, coordinate);
        let invalid = Err(RouteCommandError::Geometry(
            RoutePaintError::InvalidGeometry,
        ));
        assert_eq!(pen.line(point), invalid);
        assert_eq!(pen.quarter_arc(4.0, true, point), invalid);
        assert_eq!(
            pen.quarter_arc(coordinate, true, Point::new(4.0, 4.0)),
            invalid
        );
    }
    pen.line(Point::new(8.0, 0.0)).unwrap();
    pen.finish().unwrap();
    assert_eq!(svg, "M0,0L8,0");
}

#[test]
fn detours_do_not_enter_the_source_node_interior() {
    let points = [
        h(0.0, 0.0),
        h(30.0, 0.0),
        v(30.0, -70.0),
        h(6.0, -70.0),
        v(6.0, 30.0),
        h(100.0, 30.0),
    ];
    let source = Rect::new(-20.0, -10.0, 0.0, 10.0);
    let foreign = Rect::new(-5.0, -50.0, 15.0, -40.0);
    let tree = Clearance::new(vec![
        (source, ObstacleOwner::Node(0)),
        (foreign, ObstacleOwner::Node(2)),
    ])
    .unwrap();
    let path = svg_path(
        &points,
        (Side::Right, Side::Left),
        RouteStyle::Step,
        Default::default(),
        CurveTerminals::Fixed,
        &[],
        Some(tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.0)),
    )
    .unwrap();
    assert!(
        segments(&path).into_iter().all(|segment| {
            matches!(segment, PathSeg::Line(line) if [source, foreign.inflate(1.0, 1.0)]
            .into_iter()
            .all(|obstacle| !clearance::line_enters(line.p0, line.p1, obstacle)))
        }),
        "{}",
        path.d
    );
}

#[test]
fn rounded_path_clears_an_obstacle_at_the_unpainted_apex_in_strict_mode() {
    let points = [h(0.0, 0.0), h(50.0, 0.0), v(50.0, 90.0)];
    let obstacle = Rect::new(49.0, -1.0, 51.0, 1.0);
    let tree = Clearance::new(vec![(obstacle, ObstacleOwner::Node(2))]).unwrap();
    let path = svg_path(
        &points,
        (Side::Right, Side::Top),
        RouteStyle::Rounded(10.0),
        Default::default(),
        CurveTerminals::Fixed,
        &[],
        Some(tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 0.0)),
    )
    .unwrap();
    assert!(
        path.d.contains("A10,10") && !samples_inside(&path, obstacle),
        "{}",
        path.d
    );
}

#[test]
fn rounded_path_stays_orthogonal_after_a_lead_swallows_a_short_leg() {
    let path = svg_path(
        &[h(0.0, 0.0), h(4.0, 0.0), v(4.0, 60.0), h(100.0, 60.0)],
        (Side::Right, Side::Left),
        RouteStyle::Rounded(10.0),
        Default::default(),
        CurveTerminals::Fixed,
        &[],
        None,
    )
    .unwrap();
    assert!(path.d.contains('A'), "{}", path.d);
    assert!(segments(&path).into_iter().all(|segment| {
        !matches!(segment, PathSeg::Line(line) if line.p0.x != line.p1.x && line.p0.y != line.p1.y)
    }), "{}", path.d);
}

#[test]
fn blocked_corners_detour_or_recover_without_crossing_the_node() {
    let points = [h(0.0, 0.0), h(50.0, 0.0), v(50.0, 90.0)];
    let node = Rect::new(40.0, -3.0, 57.0, 30.0);
    let tree = Clearance::new(vec![(node, ObstacleOwner::Node(2))]).unwrap();
    let guard = tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 0.0);
    for style in [
        RouteStyle::Curved,
        RouteStyle::Rounded(12.0),
        RouteStyle::Rounded(0.0),
    ] {
        let request = RoutePaintRequest {
            points: &points,
            sides: (Side::Right, Side::Top),
            style,
            markers: Default::default(),
            curve_terminals: CurveTerminals::Fixed,
            stitches: &[],
            clearance: Some(guard),
        };
        let mut scratch = RoutePaintScratch::default();
        assert!(matches!(
            request.paint_svg(&mut scratch, Strict, UNMETERED),
            Err(RoutePaintError::NoClearDetour)
        ));
        let path = request.paint_svg(&mut scratch, Solved, UNMETERED).unwrap();
        assert!(!samples_inside(&path, node), "{style:?}: {}", path.d);
    }
}

#[test]
fn curved_and_rounded_check_straight_corner_approaches_and_fixed_marker_stubs() {
    let points = [h(0.0, 0.0), h(50.0, 0.0), v(50.0, 90.0)];
    let approach = Rect::new(16.0, -2.0, 22.0, 2.0);
    let terminal = Rect::new(49.0, 83.0, 51.0, 85.0);
    for style in [RouteStyle::Curved, RouteStyle::Rounded(10.0)] {
        for (obstacle, owner) in [
            (approach, ObstacleOwner::Node(2)),
            (terminal, ObstacleOwner::GroupTitle(0)),
        ] {
            let tree = Clearance::new(vec![(obstacle, owner)]).unwrap();
            let request = RoutePaintRequest {
                points: &points,
                sides: (Side::Right, Side::Top),
                style,
                markers: (marker(2., 8.), marker(2., 8.)),
                curve_terminals: CurveTerminals::Fixed,
                stitches: &[],
                clearance: Some(tree.for_edge(
                    0,
                    (Endpoint::Node(0), Endpoint::Node(1)),
                    Vec2::ZERO,
                    0.0,
                )),
            };
            let mut scratch = RoutePaintScratch::default();
            if obstacle == approach {
                let path = request.paint_svg(&mut scratch, Strict, UNMETERED).unwrap();
                assert!(!samples_inside(&path, approach), "{}", path.d);
            } else {
                for mode in [Strict, Solved] {
                    assert!(matches!(
                        request.paint_svg(&mut scratch, mode, UNMETERED),
                        Err(RoutePaintError::NoClearDetour)
                    ));
                }
            }
        }
    }
}

#[test]
fn rounded_recovery_keeps_arcs_when_only_the_terminal_stroke_outset_is_blocked() {
    let points = [h(0.0, 0.0), h(50.0, 0.0), v(50.0, 90.0)];
    let obstacle = Rect::new(3.0, 0.5, 7.0, 2.0);
    for owner in [ObstacleOwner::Node(2), ObstacleOwner::GroupTitle(0)] {
        let tree = Clearance::new(vec![(obstacle, owner)]).unwrap();
        let request = RoutePaintRequest {
            points: &points,
            sides: (Side::Right, Side::Top),
            style: RouteStyle::Rounded(10.0),
            markers: (marker(2.0, 8.0), marker(2.0, 8.0)),
            curve_terminals: CurveTerminals::Fixed,
            stitches: &[],
            clearance: Some(tree.for_edge(
                0,
                (Endpoint::Node(0), Endpoint::Node(1)),
                Vec2::ZERO,
                1.0,
            )),
        };
        let mut scratch = RoutePaintScratch::default();
        assert!(matches!(
            request.paint_svg(&mut scratch, Strict, UNMETERED),
            Err(RoutePaintError::NoClearDetour)
        ));
        let path = request.paint_svg(&mut scratch, Solved, UNMETERED).unwrap();
        assert!(
            path.d.contains('A') && !samples_inside(&path, obstacle),
            "{}",
            path.d
        );
    }
}

#[test]
fn rounded_interior_detour_rounds_the_rebuilt_turns_without_a_micro_jog() {
    let points = [v(0.0, 0.0), v(0.0, 40.0), h(100.0, 40.0), v(100.0, 90.0)];
    let label = Rect::new(10.002, 34.0, 55.0, 46.0);
    let tree = Clearance::new(vec![(label, ObstacleOwner::EdgeLabel(1))]).unwrap();
    let path = svg_path(
        &points,
        (Side::Bottom, Side::Top),
        RouteStyle::Rounded(10.0),
        Default::default(),
        CurveTerminals::Fixed,
        &[],
        Some(tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 0.0)),
    )
    .unwrap();
    assert_eq!(path.d.matches('A').count(), 2, "{}", path.d);
    assert!(!samples_inside(&path, label), "{}", path.d);
    let shaft = segments(&path);
    for segment in &shaft {
        if let PathSeg::Line(line) = segment {
            assert!((line.p1 - line.p0).hypot() >= 1.0, "{}", path.d);
        }
    }
    for pair in shaft.windows(2) {
        if let [PathSeg::Line(first), PathSeg::Line(second)] = pair {
            let (incoming, outgoing) = (first.p1 - first.p0, second.p1 - second.p0);
            assert!(
                incoming.cross(outgoing) == 0.0 && incoming.dot(outgoing) > 0.0,
                "{}",
                path.d
            );
        }
    }
}

#[test]
fn solved_short_runway_preserves_hard_obstacles_and_the_command_prefix() {
    let points = [h(0.0, 0.0), h(12.0, 0.0)];
    for owner in [ObstacleOwner::Node(2), ObstacleOwner::GroupTitle(0)] {
        let tree = Clearance::new(vec![(Rect::new(5., -1., 7., 1.), owner)]).unwrap();
        let request = RoutePaintRequest {
            points: &points,
            sides: (Side::Right, Side::Left),
            style: RouteStyle::Rounded(8.0),
            markers: (marker(2., 5.), marker(2., 4.)),
            curve_terminals: CurveTerminals::Fixed,
            stitches: &[],
            clearance: Some(tree.for_edge(
                0,
                (Endpoint::Node(0), Endpoint::Node(1)),
                Vec2::ZERO,
                2.0,
            )),
        };
        let mut scratch = RoutePaintScratch::default();
        let prefix = RouteCommand::MoveTo(Point::new(-7., -9.));
        let mut commands = vec![prefix];
        assert_eq!(
            request.paint_commands(
                &mut scratch,
                Solved,
                &mut commands,
                |command, sink| {
                    sink.push(command);
                    Ok::<_, Infallible>(())
                },
                UNMETERED
            ),
            Err(RouteCommandError::Geometry(RoutePaintError::NoClearDetour))
        );
        assert_eq!(commands, [prefix]);
        assert!(matches!(
            request.paint_svg(&mut scratch, Solved, UNMETERED),
            Err(RoutePaintError::NoClearDetour)
        ));
    }
}

#[cfg(feature = "resources")]
#[test]
fn metered_detour_honors_the_operation_ceiling_past_4096_visits() {
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId};
    use merman_model::OperationPhase;
    let points = [h(0.0, 0.0), h(100.0, 0.0)];
    let obstacle = Rect::new(40.0, -5.0, 60.0, 5.0);
    let tree = Clearance::new(vec![(obstacle, ObstacleOwner::Node(2)); 4_200]).unwrap();
    let request = RoutePaintRequest {
        points: &points,
        sides: (Side::Right, Side::Left),
        style: RouteStyle::Curved,
        markers: Default::default(),
        curve_terminals: CurveTerminals::Smooth,
        stitches: &[],
        clearance: Some(tree.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 0.0)),
    };
    let phase = OperationPhase::Emit;
    let paint = |meter: &OperationWorkMeter| {
        let work = RoutePaintWork::new(meter, phase);
        request
            .paint_svg(&mut RoutePaintScratch::default(), Solved, work)
            .map_err(|error| work.map_error(error, None))
    };
    let unbounded = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
    let path = paint(&unbounded).unwrap();
    assert!(!samples_inside(&path, obstacle), "{}", path.d);
    assert!(unbounded.used() > 4096);
    for policy in [
        RenderResourcePolicy::constrained(),
        RenderResourcePolicy::interactive(),
    ] {
        let limited = OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 4096)
                .unwrap(),
        );
        assert!(
            matches!(paint(&limited), Err(crate::Error::ResourceLimitExceeded(limit)) if limit.max == 4096)
        );
        assert!(matches!(
            limited.control().terminal_checkpoint_at(OperationPhase::Layout),
            Err(merman_model::OperationLedgerError::ResourceLimitExceeded(error)) if error.phase == phase
        ));
    }
}

#[cfg(all(feature = "layout-shoal", feature = "resources"))]
#[test]
fn arrowed_500_node_stars_bound_paint_work_and_emit_deterministic_paths() {
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId};
    use merman_model::OperationPhase;

    const LEAVES: u32 = 499;
    const WORK_CEILING: usize = 80_000;
    let arrow = Marker {
        trim: 4.,
        depth: 13.,
        width: 12.,
    };
    let leaf_x = |leaf| f64::from(leaf) * 196.;
    let hub_x = leaf_x(LEAVES / 2);
    let sides = (Side::Bottom, Side::Top);
    let policy = RenderResourcePolicy::unbounded_for_trusted_input();
    let capped = policy
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, WORK_CEILING)
        .unwrap();
    let rect = |x, top, bottom| Rect::new(x - 75., top, x + 75., bottom);
    for (name, fan_in, target_y, markers) in [
        ("fan-out-500 -->", false, 76., (Marker::default(), arrow)),
        ("fan-in-500 <-->", true, 89., (arrow, arrow)),
    ] {
        let (leaf_y, leaf_side, hub_y) = if fan_in {
            (0., sides.0, target_y)
        } else {
            (target_y, sides.1, 0.)
        };
        let node_bounds = |x, y| {
            if y == 0. {
                rect(x, -45., 0.)
            } else {
                rect(x, y, y + 45.)
            }
        };
        let hub = Endpoint::Node(0);
        let mut obstacles = vec![(node_bounds(hub_x, hub_y), ObstacleOwner::Node(0))];
        if fan_in {
            obstacles.push(marker_obstacle(0, hub, v(hub_x, hub_y), sides.1, arrow).unwrap());
        }
        for leaf in 0..LEAVES {
            let leaf_node = leaf + 1;
            let x = leaf_x(leaf);
            obstacles.push((node_bounds(x, leaf_y), ObstacleOwner::Node(leaf_node)));
            obstacles.push(
                marker_obstacle(
                    leaf as usize,
                    Endpoint::Node(leaf_node),
                    v(x, leaf_y),
                    leaf_side,
                    arrow,
                )
                .unwrap(),
            );
        }
        let clearance = Clearance::new(obstacles).unwrap();
        let draw = |policy| {
            let meter = OperationWorkMeter::new(policy);
            let work = RoutePaintWork::new(&meter, OperationPhase::Emit);
            let mut scratch = RoutePaintScratch::default();
            let mut paths = Vec::new();
            for leaf in 0..LEAVES {
                let endpoint = Endpoint::Node(leaf + 1);
                let x = leaf_x(leaf);
                let ((from, to), endpoints) = if fan_in {
                    ((x, hub_x), (endpoint, hub))
                } else {
                    ((hub_x, x), (hub, endpoint))
                };
                let start = v(from, 0.);
                let end = v(to, target_y);
                let boundary = |x, y| RoutePoint {
                    kind: KnotKind::GapBoundary,
                    ..v(x, y)
                };
                let points = [
                    start,
                    boundary(from, if fan_in { 17. } else { 4. }),
                    boundary(to, target_y - 17.),
                    end,
                ];
                let guard = clearance
                    .for_edge(leaf as usize, endpoints, Vec2::ZERO, 1.)
                    .with_terminal_contacts((start, end));
                let painted = RoutePaintRequest {
                    points: &points,
                    sides,
                    markers,
                    style: RouteStyle::Curved,
                    curve_terminals: CurveTerminals::Smooth,
                    stitches: &[],
                    clearance: Some(guard),
                }
                .paint_svg(&mut scratch, Solved, work)
                .unwrap_or_else(|error| panic!("{name}, leaf {leaf}: {error}"));
                paths.push(painted.d);
            }
            (paths, meter.used())
        };
        let (paths, units) = draw(policy);
        assert!(
            (10_000..WORK_CEILING).contains(&units),
            "{name} consumed {units} units"
        );
        assert_eq!(
            paths.iter().filter(|path| path.contains('C')).count(),
            LEAVES as usize - 1
        );
        assert_eq!(draw(capped), (paths, units), "{name}");
    }
}

#[test]
fn all_twelve_mermaid_curves_and_rounded_emit_distinct_valid_paths() {
    let points = [
        v(100.0, 40.0),
        RoutePoint {
            kind: KnotKind::GapBoundary,
            ..v(100.0, 56.0)
        },
        RoutePoint {
            kind: KnotKind::GapBoundary,
            ..v(260.0, 144.0)
        },
        v(260.0, 160.0),
    ];
    let markers = (
        Marker::default(),
        Marker {
            trim: 4.0,
            depth: 8.0,
            width: 8.0,
        },
    );
    let curve_names = [
        "basis",
        "linear",
        "rounded",
        "step",
        "stepBefore",
        "stepAfter",
        "cardinal",
        "monotoneX",
        "monotoneY",
        "bumpX",
        "bumpY",
        "catmullRom",
        "natural",
    ];
    let mut seen = std::collections::BTreeMap::<String, &str>::new();
    let mut scratch = RoutePaintScratch::default();
    for name in curve_names {
        assert!(RouteStyle::is_known_interpolate(name), "{name}");
        let style = RouteStyle::from_interpolate(name, 8.0);
        let request = RoutePaintRequest {
            points: &points,
            sides: (Side::Bottom, Side::Top),
            style,
            markers,
            curve_terminals: CurveTerminals::Smooth,
            stitches: &[],
            clearance: None,
        };
        scratch.measure_length();
        scratch.record_segments();
        let painted = request
            .paint_svg(&mut scratch, Solved, UNMETERED)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(
            painted.bounds.min_x.is_finite()
                && painted.bounds.max_x.is_finite()
                && painted.bounds.min_y.is_finite()
                && painted.bounds.max_y.is_finite(),
            "{name} bounds must be finite"
        );
        assert!(
            !scratch.segments().is_empty(),
            "{name} must record path segments"
        );
        let mut commands = Vec::new();
        let cmd_bounds = request
            .paint_commands(
                &mut scratch,
                Solved,
                &mut commands,
                |cmd, out| {
                    out.push(cmd);
                    Ok::<_, std::convert::Infallible>(())
                },
                UNMETERED,
            )
            .unwrap_or_else(|error| panic!("{name} commands: {error:?}"));
        assert_eq!(cmd_bounds, painted.bounds, "{name} command/svg bounds");
        assert!(commands.len() >= 2, "{name} commands");
        if matches!(style, RouteStyle::Spline(_)) {
            assert!(
                painted.d.contains('C'),
                "{name} spline should emit cubic segments: {}",
                painted.d
            );
        }
        if let Some(prev) = seen.insert(painted.d.clone(), name) {
            panic!(
                "curve `{name}` collapsed to identical path as `{prev}`: {}",
                painted.d
            );
        }
    }
    assert_eq!(seen.len(), curve_names.len());
}

#[test]
fn spline_curves_respect_obstacle_clearance_and_recover_in_solved_mode() {
    let points = [v(0.0, 0.0), v(0.0, 20.0), v(120.0, 80.0), v(120.0, 100.0)];
    let obstacle = Rect::new(40.0, 30.0, 80.0, 70.0);
    let clearance = Clearance::new(vec![(obstacle, ObstacleOwner::Node(99))]).unwrap();
    let guard = clearance.for_edge(0, (Endpoint::Node(1), Endpoint::Node(2)), Vec2::ZERO, 1.0);
    let mut scratch = RoutePaintScratch::default();
    for name in [
        "cardinal",
        "monotoneX",
        "monotoneY",
        "bumpX",
        "bumpY",
        "catmullRom",
        "natural",
    ] {
        let request = RoutePaintRequest {
            points: &points,
            sides: (Side::Bottom, Side::Top),
            style: RouteStyle::from_interpolate(name, 8.0),
            markers: Default::default(),
            curve_terminals: CurveTerminals::Smooth,
            stitches: &[],
            clearance: Some(guard),
        };
        let strict = request.paint_svg(&mut scratch, Strict, UNMETERED);
        assert_eq!(
            strict.unwrap_err(),
            RoutePaintError::NoClearDetour,
            "{name} must detect blocking obstacle in strict mode"
        );
        let recovered = request
            .paint_svg(&mut scratch, Solved, UNMETERED)
            .unwrap_or_else(|error| panic!("{name} solved recovery failed: {error}"));
        assert!(
            recovered.bounds.min_x.is_finite() && recovered.bounds.max_x.is_finite(),
            "{name} recovered bounds must be finite"
        );
    }
}

#[test]
fn smooth_sweep_suppresses_paint_time_crossbar_and_side_reach_syncs_unmarked_lead() {
    // SmoothSweep leg steeper than steep_sweep_run_limit stays a single cubic S-curve.
    let crossed = [
        RoutePoint {
            kind: KnotKind::SmoothSweep,
            ..v(0.0, 0.0)
        },
        RoutePoint {
            kind: KnotKind::SmoothSweep,
            ..v(160.0, 40.0)
        },
    ];
    let clearance = Clearance::new(Vec::new()).unwrap();
    let guard = clearance.for_edge(0, (Endpoint::Node(0), Endpoint::Node(1)), Vec2::ZERO, 1.0);
    let mut scratch = RoutePaintScratch::default();
    let painted = RoutePaintRequest {
        points: &crossed,
        sides: (Side::Bottom, Side::Top),
        style: RouteStyle::Curved,
        markers: Default::default(),
        curve_terminals: CurveTerminals::Smooth,
        stitches: &[],
        clearance: Some(guard),
    }
    .paint_svg(&mut scratch, Solved, UNMETERED)
    .unwrap();
    assert_eq!(
        painted.d.matches('C').count(),
        1,
        "SmoothSweep must stay a single smooth S-curve: {}",
        painted.d
    );

    // SmoothWithReach gives an unmarked sibling a straight lead matching its marked neighbor.
    let direct = [v(0.0, 0.0), v(40.0, 60.0)];
    let unsynced = RoutePaintRequest {
        points: &direct,
        sides: (Side::Bottom, Side::Top),
        style: RouteStyle::Curved,
        markers: Default::default(),
        curve_terminals: CurveTerminals::Smooth,
        stitches: &[],
        clearance: None,
    }
    .paint_svg(&mut scratch, Strict, UNMETERED)
    .unwrap();
    let synced = RoutePaintRequest {
        points: &direct,
        sides: (Side::Bottom, Side::Top),
        style: RouteStyle::Curved,
        markers: Default::default(),
        curve_terminals: CurveTerminals::SmoothWithReach(14.0, 0.0),
        stitches: &[],
        clearance: None,
    }
    .paint_svg(&mut scratch, Strict, UNMETERED)
    .unwrap();
    assert!(
        !unsynced.d.contains('L') && synced.d.starts_with("M0,0L0,14C"),
        "expected synced 14px straight lead: unsynced={} synced={}",
        unsynced.d,
        synced.d
    );
}

#[test]
fn unobstructed_curved_self_loops_emit_smooth_teardrops() {
    // 4-knot U-loop on right flank -> smooth 2-cubic teardrop.
    let u_loop = [h(0., -8.), h(28., -8.), v(28., 8.), h(0., 8.)];
    let painted = svg_path(
        &u_loop,
        (Side::Right, Side::Right),
        RouteStyle::Curved,
        Default::default(),
        CurveTerminals::Smooth,
        &[],
        None,
    )
    .unwrap();
    let segs = segments(&painted);
    assert_eq!(segs.len(), 2, "expected 2-cubic teardrop: {}", painted.d);
    assert!(segs.iter().all(|s| matches!(s, PathSeg::Cubic(_))));

    // 8-knot coincident lollipop with separated stems -> smooth teardrop without 6 boxy bends.
    let lollipop = [
        h(0., -1.5),
        h(12., -1.5),
        v(12., -12.),
        h(36., -12.),
        v(36., 12.),
        h(12., 12.),
        v(12., 1.5),
        h(0., 1.5),
    ];
    let painted_lolli = svg_path(
        &lollipop,
        (Side::Right, Side::Right),
        RouteStyle::Curved,
        Default::default(),
        CurveTerminals::Smooth,
        &[],
        None,
    )
    .unwrap();
    let lolli_segs = segments(&painted_lolli);
    assert_eq!(
        lolli_segs.len(),
        2,
        "expected 2-cubic lollipop teardrop: {}",
        painted_lolli.d
    );
    assert!(lolli_segs.iter().all(|s| matches!(s, PathSeg::Cubic(_))));

    // Step routing keeps orthogonal segments and never uses teardrop curves.
    let ortho = svg_path(
        &u_loop,
        (Side::Right, Side::Right),
        RouteStyle::Step,
        Default::default(),
        CurveTerminals::Smooth,
        &[],
        None,
    )
    .unwrap();
    assert!(
        segments(&ortho)
            .iter()
            .all(|s| matches!(s, PathSeg::Line(_))),
        "orthogonal self-loop should stay orthogonal: {}",
        ortho.d
    );
}
