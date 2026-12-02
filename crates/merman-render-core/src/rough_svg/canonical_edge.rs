use crate::resources::OperationWorkMeter;
use crate::route_types::{MIN_MARKER_LEAD, Marker};
use kurbo::Point;
use roughr::PathSegment;
use roughr::core::{Op, OpSet, OpType, OptionsBuilder, RoughRandomness};
use roughr::work::WorkError;

use super::{controlled, ops_to_svg_path_d};

pub fn constrained_rough_edge_path(
    path: &str,
    markers: (Marker, Marker),
    meter: &OperationWorkMeter,
    randomness: &RoughRandomness,
) -> crate::Result<String> {
    let stroke =
        constrained_rough_edge_stroke(path, markers, meter, randomness, false, None, false)?;
    Ok(ops_to_svg_path_d(&stroke))
}

/// Paints an SVG shaft inside the clearance reserved for its sketch stroke.
pub fn constrained_rough_edge_path_in_corridor(
    path: &str,
    markers: (Marker, Marker),
    meter: &OperationWorkMeter,
    randomness: &RoughRandomness,
    clearance: f64,
) -> crate::Result<String> {
    let stroke = constrained_rough_edge_stroke(
        path,
        markers,
        meter,
        randomness,
        false,
        Some(clearance),
        false,
    )?;
    Ok(ops_to_svg_path_d(&stroke))
}

/// Produce the SVG shaft and the same centerlines for caption ownership and bounds checks.
pub fn constrained_rough_edge_with_geometry(
    path: &str,
    markers: (Marker, Marker),
    meter: &OperationWorkMeter,
    randomness: &RoughRandomness,
) -> crate::Result<(String, kurbo::BezPath)> {
    rough_edge_geometry(path, markers, meter, randomness, None, false)
}

/// Leave a sketchable interior on legacy routes while keeping marker tangents pinned.
pub fn constrained_rough_edge_with_short_shaft_split(
    path: &str,
    markers: (Marker, Marker),
    meter: &OperationWorkMeter,
    randomness: &RoughRandomness,
) -> crate::Result<(String, kurbo::BezPath)> {
    rough_edge_geometry(path, markers, meter, randomness, None, true)
}

/// Paint a sketch within the one-sided centerline clearance reserved by layout.
pub fn constrained_rough_edge_in_corridor(
    path: &str,
    markers: (Marker, Marker),
    meter: &OperationWorkMeter,
    randomness: &RoughRandomness,
    clearance: f64,
) -> crate::Result<(String, kurbo::BezPath)> {
    rough_edge_geometry(path, markers, meter, randomness, Some(clearance), false)
}

fn rough_edge_geometry(
    path: &str,
    markers: (Marker, Marker),
    meter: &OperationWorkMeter,
    randomness: &RoughRandomness,
    clearance: Option<f64>,
    split_short_shafts: bool,
) -> crate::Result<(String, kurbo::BezPath)> {
    use crate::number_format::canonicalize_number;
    use kurbo::PathEl;

    let mut stroke = constrained_rough_edge_stroke(
        path,
        markers,
        meter,
        randomness,
        true,
        clearance,
        split_short_shafts,
    )?;
    meter.charge_emit_work(stroke.ops.len())?;
    let invalid = || crate::Error::InvalidModel {
        message: "invalid rough edge geometry".into(),
    };
    let mut elements = Vec::new();
    elements
        .try_reserve_exact(stroke.ops.len())
        .map_err(|_| crate::Error::InvalidModel {
            message: "could not allocate rough edge geometry".into(),
        })?;
    let count = stroke.ops.len();
    for (index, op) in stroke.ops.iter_mut().enumerate() {
        let interior = (4..count.saturating_sub(4)).contains(&index);
        for (component, coordinate) in op.data.iter_mut().enumerate() {
            if !coordinate.is_finite() {
                return Err(invalid());
            }
            if interior && op.op == OpType::BCurveTo && component < 4 && coordinate.abs() < 1e12 {
                *coordinate = (*coordinate * 100.0).round() / 100.0;
            }
            *coordinate = canonicalize_number(*coordinate);
        }
        let item = match (&op.op, op.data.as_slice()) {
            (OpType::Move, &[x, y]) => PathEl::MoveTo(Point::new(x, y)),
            (OpType::LineTo, &[x, y]) => PathEl::LineTo(Point::new(x, y)),
            (OpType::BCurveTo, &[x1, y1, x2, y2, x3, y3]) => {
                PathEl::CurveTo(Point::new(x1, y1), Point::new(x2, y2), Point::new(x3, y3))
            }
            _ => return Err(invalid()),
        };
        elements.push(item);
    }
    Ok((
        ops_to_svg_path_d(&stroke),
        kurbo::BezPath::from_vec(elements),
    ))
}

#[cfg(test)]
#[test]
fn compact_edge_keeps_exact_contacts_and_matches_its_painted_geometry() {
    use crate::resources::RenderResourcePolicy;
    use kurbo::{BezPath, ParamCurve, PathSeg};
    use roughr::core::{RoughJsSeed, RoughMathRandom};

    let meter = OperationWorkMeter::new(RenderResourcePolicy::constrained());
    let randomness = RoughRandomness::new(RoughJsSeed::new(7.0), RoughMathRandom::new(3));
    let route = "M3.1234 5.7891L12.1234 5.7891L20.4321 5.7891L20.4321 40.9765L35.7654 40.9765L45.7654 40.9765";
    let (svg, geometry) =
        constrained_rough_edge_with_geometry(route, Default::default(), &meter, &randomness)
            .unwrap();
    assert_eq!(BezPath::from_svg(&svg).unwrap(), geometry);
    let start = geometry.segments().next().unwrap();
    let end = geometry.segments().last().unwrap();
    assert_eq!(start.start(), Point::new(3.1234, 5.7891));
    assert_eq!(end.end(), Point::new(45.7654, 40.9765));
    for (segment, y) in [(start, 5.7891), (end, 40.9765)] {
        let PathSeg::Line(line) = segment else {
            panic!("expected a straight terminal shaft");
        };
        assert_eq!([line.p0.y, line.p1.y], [y; 2]);
    }
}

#[cfg(test)]
#[test]
fn sketched_long_run_stays_within_the_reserved_corridor() {
    use crate::resources::RenderResourcePolicy;
    use kurbo::{BezPath, Shape};
    use roughr::core::{RoughJsSeed, RoughMathRandom};

    let meter = OperationWorkMeter::new(RenderResourcePolicy::constrained());
    let randomness = RoughRandomness::new(RoughJsSeed::new(7.0), RoughMathRandom::new(3));
    let route = "M0 20 L10 20 L5010 20 L5020 20";
    let extent = |path: BezPath| {
        let bounds = path.bounding_box();
        (20.0 - bounds.y0).max(bounds.y1 - 20.0)
    };
    let (_, unbounded) =
        constrained_rough_edge_with_geometry(route, Default::default(), &meter, &randomness)
            .unwrap();
    assert!(extent(unbounded) > 1.5);
    let (svg, limited) =
        constrained_rough_edge_in_corridor(route, Default::default(), &meter, &randomness, 1.5)
            .unwrap();
    assert_eq!(BezPath::from_svg(&svg).unwrap(), limited);
    assert!(extent(limited) <= 1.5);

    let svg = constrained_rough_edge_path_in_corridor(
        route,
        Default::default(),
        &meter,
        &randomness,
        1.0,
    )
    .unwrap();
    assert!(extent(BezPath::from_svg(&svg).unwrap()) <= 1.0);
}

#[cfg(test)]
#[test]
fn legacy_sketch_pins_only_the_marker_leads_on_a_rounded_elbow_route() {
    use crate::resources::RenderResourcePolicy;
    use kurbo::{BezPath, Line, PathSeg};
    use roughr::core::{RoughJsSeed, RoughMathRandom};

    let meter = OperationWorkMeter::new(RenderResourcePolicy::constrained());
    let randomness = RoughRandomness::new(RoughJsSeed::new(7.0), RoughMathRandom::new(3));
    let route = "M0 0L26.5 0C32 0 36 4 36 10C36 16 46 20 53 20C59 20 64 20 70 20L200 20";
    let markers = (
        Marker {
            depth: 10.0,
            ..Default::default()
        },
        Marker {
            depth: 12.0,
            ..Default::default()
        },
    );
    let (svg, geometry) =
        constrained_rough_edge_with_short_shaft_split(route, markers, &meter, &randomness).unwrap();
    assert_eq!(BezPath::from_svg(&svg).unwrap(), geometry);
    let passes = geometry.segments().collect::<Vec<_>>();
    assert_eq!(passes.len(), 14);
    for (leads, start, end) in [
        (&passes[..2], Point::ORIGIN, Point::new(10.0, 0.0)),
        (
            &passes[12..],
            Point::new(188.0, 20.0),
            Point::new(200.0, 20.0),
        ),
    ] {
        assert_eq!(leads, [PathSeg::Line(Line::new(start, end)); 2]);
    }
    for (shafts, start, end) in [
        (&passes[2..4], Point::new(10.0, 0.0), Point::new(26.5, 0.0)),
        (
            &passes[10..12],
            Point::new(70.0, 20.0),
            Point::new(188.0, 20.0),
        ),
    ] {
        assert_ne!(shafts[0], shafts[1]);
        for shaft in shafts {
            let PathSeg::Cubic(curve) = shaft else {
                panic!("expected a sketched shaft, got {shaft:?}");
            };
            assert_eq!((curve.p0, curve.p3), (start, end));
            assert!(curve.p1.y != start.y || curve.p2.y != start.y);
        }
    }
}

fn constrained_rough_edge_stroke(
    path: &str,
    markers: (Marker, Marker),
    meter: &OperationWorkMeter,
    randomness: &RoughRandomness,
    compact: bool,
    clearance: Option<f64>,
    split_short_shafts: bool,
) -> crate::Result<OpSet<f64>> {
    controlled::generate(meter, merman_model::OperationPhase::Emit, |control| {
        let mut segments = roughr::points_on_path::normalized_path_with_control(path, control)?;
        if split_short_shafts {
            split_terminal_shafts(&mut segments, markers);
        }
        split_direct_shaft(&mut segments, markers, split_short_shafts);
        let mut options = OptionsBuilder::default()
            .randomness(randomness.clone())
            .roughness(0.3)
            .preserve_vertices(true)
            .build()
            .map_err(|_| WorkError::InvalidGeometry)?;
        let mut stroke = roughr::renderer::svg_normalized_segments_with_control(
            &segments,
            &mut options,
            control,
        )?;
        if let Some(clearance) = clearance {
            // Leave room for the hundredth-unit rounding of interior control points.
            constrain_wobble(&segments, &mut stroke, clearance - 0.01, control)?;
        }
        let (passes, _) = stroke.ops.as_chunks_mut::<2>();
        match segments.get(1) {
            Some(PathSegment::LineTo { .. }) => {
                for pass in passes.iter_mut().take(2) {
                    straighten_shaft(pass, compact)?;
                }
            }
            Some(PathSegment::CurveTo { x1, y1, .. }) => {
                for pass in passes.iter_mut().take(2) {
                    align_curve_start(pass, Point::new(*x1, *y1))?;
                }
            }
            _ => {}
        }
        match segments.last() {
            Some(PathSegment::LineTo { .. }) => {
                for pass in passes.iter_mut().rev().take(2) {
                    straighten_shaft(pass, compact)?;
                }
            }
            Some(PathSegment::CurveTo { x2, y2, .. }) => {
                for pass in passes.iter_mut().rev().take(2) {
                    align_curve_end(pass, Point::new(*x2, *y2))?;
                }
            }
            _ => {}
        }
        Ok(stroke)
    })
}

fn constrain_wobble(
    segments: &[PathSegment],
    stroke: &mut OpSet<f64>,
    clearance: f64,
    control: &mut impl roughr::work::WorkControl,
) -> Result<(), WorkError> {
    use kurbo::{Line, ParamCurve, ParamCurveNearest};

    if !clearance.is_finite() || clearance < 0.0 {
        return Err(WorkError::InvalidGeometry);
    }
    let mut current = Point::ORIGIN;
    let (passes, remainder) = stroke.ops.as_chunks_mut::<4>();
    let mut passes = passes.iter_mut();
    for &segment in segments {
        control.charge(1)?;
        let (end, controls) = match segment {
            PathSegment::MoveTo { x, y, .. } => {
                current = Point::new(x, y);
                continue;
            }
            PathSegment::LineTo { x, y, .. } => (Point::new(x, y), None),
            PathSegment::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
                ..
            } => (
                Point::new(x, y),
                Some([Point::new(x1, y1), Point::new(x2, y2)]),
            ),
            _ => return Err(WorkError::InvalidGeometry),
        };
        let line = Line::new(current, end);
        let Some([_, first, _, second]) = passes.next() else {
            return Err(WorkError::InvalidGeometry);
        };
        for curve in [first, second] {
            let [first_x, first_y, second_x, second_y, _, _] = curve.data.as_mut_slice() else {
                return Err(WorkError::InvalidGeometry);
            };
            // The Bernstein weights are nonnegative and sum to one. Keeping
            // the control offsets bounded keeps the whole cubic in the corridor.
            for (index, (x, y)) in [(first_x, first_y), (second_x, second_y)]
                .into_iter()
                .enumerate()
            {
                let at = Point::new(*x, *y);
                let reference = controls.map_or_else(
                    || {
                        if current == end {
                            current
                        } else {
                            line.eval(line.nearest(at, 0.0).t)
                        }
                    },
                    |points| points[index],
                );
                let delta = at - reference;
                let distance = delta.hypot();
                if distance > clearance {
                    let limited = reference + (clearance / distance) * delta;
                    (*x, *y) = (limited.x, limited.y);
                }
            }
        }
        current = end;
    }
    if passes.next().is_some() || !remainder.is_empty() {
        return Err(WorkError::InvalidGeometry);
    }
    Ok(())
}

fn shaft_line(point: Point) -> PathSegment {
    PathSegment::LineTo {
        abs: true,
        x: point.x,
        y: point.y,
    }
}

fn split_direct_shaft(
    segments: &mut Vec<PathSegment>,
    markers: (Marker, Marker),
    split_short_shafts: bool,
) {
    let [
        PathSegment::MoveTo {
            x: from_x,
            y: from_y,
            ..
        },
        PathSegment::LineTo {
            x: to_x, y: to_y, ..
        },
    ] = segments.as_slice()
    else {
        return;
    };
    let start = Point::new(*from_x, *from_y);
    let end = Point::new(*to_x, *to_y);
    let delta = end - start;
    let length = delta.hypot();
    let start_lead = MIN_MARKER_LEAD.max(markers.0.depth);
    let end_lead = MIN_MARKER_LEAD.max(markers.1.depth);
    if length == 0.0 || (!split_short_shafts && length <= start_lead + end_lead) {
        return;
    }
    let unit = delta / length;
    let scale = if split_short_shafts {
        (length / (start_lead + end_lead) * (2.0 / 3.0)).min(1.0)
    } else {
        1.0
    };
    segments[1] = shaft_line(start + unit * (start_lead * scale));
    segments.push(shaft_line(end - unit * (end_lead * scale)));
    segments.push(shaft_line(end));
}

fn split_terminal_shafts(segments: &mut Vec<PathSegment>, markers: (Marker, Marker)) {
    if segments.len() < 3 {
        return;
    }
    let split = |terminal: Point, interior: Point, marker: Marker| {
        let delta = interior - terminal;
        let length = delta.hypot();
        let lead = MIN_MARKER_LEAD.max(marker.depth);
        (length > lead * 1.5).then(|| shaft_line(terminal + delta / length * lead))
    };
    let start_lead = match segments.as_slice() {
        [
            PathSegment::MoveTo { x, y, .. },
            PathSegment::LineTo {
                x: end_x, y: end_y, ..
            },
            ..,
        ] => split(Point::new(*x, *y), Point::new(*end_x, *end_y), markers.0),
        _ => None,
    };
    let end_lead = match segments.as_slice() {
        [
            ..,
            PathSegment::MoveTo { x, y, .. }
            | PathSegment::LineTo { x, y, .. }
            | PathSegment::CurveTo { x, y, .. },
            PathSegment::LineTo {
                x: end_x, y: end_y, ..
            },
        ] => split(Point::new(*end_x, *end_y), Point::new(*x, *y), markers.1),
        _ => None,
    };
    if start_lead.is_none() && end_lead.is_none() {
        split_two_segment_shaft(segments, markers);
        return;
    }
    if let Some(lead) = end_lead {
        segments.insert(segments.len() - 1, lead);
    }
    if let Some(lead) = start_lead {
        segments.insert(1, lead);
    }
}

fn split_two_segment_shaft(segments: &mut Vec<PathSegment>, markers: (Marker, Marker)) {
    let [
        PathSegment::MoveTo {
            x: from_x,
            y: from_y,
            ..
        },
        PathSegment::LineTo {
            x: via_x, y: via_y, ..
        },
        PathSegment::LineTo {
            x: to_x, y: to_y, ..
        },
    ] = segments.as_slice()
    else {
        return;
    };
    let start = Point::new(*from_x, *from_y);
    let via = Point::new(*via_x, *via_y);
    let end = Point::new(*to_x, *to_y);
    let first = (via - start).hypot();
    let last = (via - end).hypot();
    if first >= last && first > 0.0 {
        let fraction = (MIN_MARKER_LEAD.max(markers.0.depth) / first).min(0.5);
        segments.insert(1, shaft_line(start.lerp(via, fraction)));
    } else if last > 0.0 {
        let fraction = (MIN_MARKER_LEAD.max(markers.1.depth) / last).min(0.5);
        segments.insert(2, shaft_line(end.lerp(via, fraction)));
    }
}

fn straighten_shaft(pass: &mut [Op<f64>], compact: bool) -> Result<(), WorkError> {
    let [start, curve] = pass else {
        return Err(WorkError::InvalidGeometry);
    };
    if compact && start.op == OpType::Move && curve.op == OpType::LineTo && curve.data.len() == 2 {
        return Ok(());
    }
    let ([from_x, from_y], [first_x, first_y, second_x, second_y, end_x, end_y]) =
        (start.data.as_slice(), curve.data.as_mut_slice())
    else {
        return Err(WorkError::InvalidGeometry);
    };
    if start.op != OpType::Move || curve.op != OpType::BCurveTo {
        return Err(WorkError::InvalidGeometry);
    }
    if compact {
        curve.op = OpType::LineTo;
        (*first_x, *first_y) = (*end_x, *end_y);
        curve.data.truncate(2);
        return Ok(());
    }
    let start = Point::new(*from_x, *from_y);
    let end = Point::new(*end_x, *end_y);
    let first = start.lerp(end, 1.0 / 3.0);
    let second = start.lerp(end, 2.0 / 3.0);
    (*first_x, *first_y) = (first.x, first.y);
    (*second_x, *second_y) = (second.x, second.y);
    Ok(())
}

fn align_curve_start(pass: &mut [Op<f64>], control: Point) -> Result<(), WorkError> {
    let [start, curve] = pass else {
        return Err(WorkError::InvalidGeometry);
    };
    let [first_x, first_y, _, _, _, _] = curve.data.as_mut_slice() else {
        return Err(WorkError::InvalidGeometry);
    };
    if start.op != OpType::Move || curve.op != OpType::BCurveTo {
        return Err(WorkError::InvalidGeometry);
    }
    (*first_x, *first_y) = (control.x, control.y);
    Ok(())
}

fn align_curve_end(pass: &mut [Op<f64>], control: Point) -> Result<(), WorkError> {
    let [start, curve] = pass else {
        return Err(WorkError::InvalidGeometry);
    };
    let [_, _, second_x, second_y, _, _] = curve.data.as_mut_slice() else {
        return Err(WorkError::InvalidGeometry);
    };
    if start.op != OpType::Move || curve.op != OpType::BCurveTo {
        return Err(WorkError::InvalidGeometry);
    }
    (*second_x, *second_y) = (control.x, control.y);
    Ok(())
}
