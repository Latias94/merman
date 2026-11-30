//! Shared Mermaid edge marker offsets and corner preparation.

use kurbo::{PathSeg, Point, Vec2};

use crate::resources::OperationWorkMeter;

mod fix_corners;
pub use fix_corners::maybe_fix_corners;
mod painted_shaft;
pub use painted_shaft::PaintedShaft;

/// Returns a marker's SVG reference and the tangent pointing out of the shaft.
#[doc(hidden)]
pub fn outward_marker_contact(segment: PathSeg, start: bool) -> Option<(Point, Vec2)> {
    use kurbo::ParamCurve;

    let (a, b) = (segment.start(), segment.end());
    let [first, last] = match segment {
        PathSeg::Line(_) => [b, a],
        PathSeg::Quad(quad) => [quad.p1; 2],
        PathSeg::Cubic(cubic) => [cubic.p1, cubic.p2],
    };
    let (reference, toward_shaft) = if start {
        (a, [first, last, b])
    } else {
        (b, [last, first, a])
    };
    toward_shaft
        .into_iter()
        .find(|&point| point != reference)
        .map(|point| (reference, reference - point))
}

#[doc(hidden)]
pub type ShaftContacts = [Option<(Point, Vec2)>; 2];

/// The first and last usable marker tangents of a painted shaft.
#[doc(hidden)]
pub fn shaft_contacts(segments: impl IntoIterator<Item = PathSeg>) -> ShaftContacts {
    let mut contacts = [None; 2];
    for segment in segments {
        if contacts[0].is_none() {
            contacts[0] = outward_marker_contact(segment, true);
        }
        if let Some(contact) = outward_marker_contact(segment, false) {
            contacts[1] = Some(contact);
        }
    }
    contacts
}

/// Mirrors Mermaid `edges.js`'s static Neo marker mask, independently of path clipping.
/// Class, State, ER, and Requirement markers have no entry in `markerOffsets2`.
pub fn write_neo_edge_mask(
    out: &mut String,
    path_length: f64,
    arrow_type_start: Option<&str>,
    arrow_type_end: Option<&str>,
    dashed: bool,
    line_hop_applied: bool,
) {
    let _ = write_neo_mask(
        out,
        path_length,
        [arrow_type_start, arrow_type_end],
        dashed,
        line_hop_applied,
        None,
    );
}

/// Admit the length-dependent dash expansion before building a style attribute.
#[doc(hidden)]
pub fn write_metered_neo_edge_mask(
    out: &mut String,
    path_length: f64,
    arrows: [Option<&str>; 2],
    dashed: bool,
    line_hop_applied: bool,
    work: &OperationWorkMeter,
) -> crate::Result<()> {
    write_neo_mask(
        out,
        path_length,
        arrows,
        dashed,
        line_hop_applied,
        Some(work),
    )
}

fn write_neo_mask(
    out: &mut String,
    path_length: f64,
    arrows: [Option<&str>; 2],
    dashed: bool,
    line_hop_applied: bool,
    work: Option<&OperationWorkMeter>,
) -> crate::Result<()> {
    use std::fmt::Write as _;

    const DASH_PAIR: &str = "2 2 ";
    let [start_offset, end_offset] = arrows.map(neo_marker_mask_offset);
    let middle_length = if line_hop_applied {
        (path_length - start_offset - end_offset).max(0.0)
    } else {
        path_length - start_offset - end_offset
    };
    let pairs = (middle_length / 4.0).floor();
    let pairs = if dashed && pairs.is_finite() {
        pairs.max(0.0) as usize
    } else {
        0
    };
    if pairs > 0
        && let Some(work) = work
    {
        let bytes = pairs.saturating_mul(DASH_PAIR.len());
        work.check_svg_append(out.len(), bytes)?;
        work.charge_emit_work(bytes)?;
        out.try_reserve(bytes)
            .map_err(|_| crate::Error::LayoutAllocationFailed {
                backend: "SVG edge dash mask",
            })?;
    }

    out.push_str("stroke-dasharray: 0 ");
    let _ = write!(
        out,
        "{} ",
        crate::number_format::canonical_number(start_offset)
    );
    if dashed {
        for _ in 0..pairs {
            out.push_str(DASH_PAIR);
        }
    } else {
        let _ = write!(
            out,
            "{} ",
            crate::number_format::canonical_number(middle_length)
        );
    }
    let _ = write!(
        out,
        "{}; stroke-dashoffset: 0;",
        crate::number_format::canonical_number(end_offset)
    );
    Ok(())
}

pub fn neo_marker_mask_offset(arrow_type: Option<&str>) -> f64 {
    match arrow_type {
        Some("arrow_point" | "arrow_open_head") => 4.0,
        Some("arrow_hollow_circle") => 8.0,
        Some("arrow_cross" | "arrow_circle") => 12.5,
        _ => 0.0,
    }
}

pub fn marker_offset_for(arrow_type: Option<&str>) -> Option<f64> {
    match arrow_type {
        Some("arrow_point") => Some(4.0),
        Some("dependency") => Some(6.0),
        Some("lollipop") => Some(13.5),
        Some("aggregation" | "extension" | "composition") => Some(17.25),
        _ => None,
    }
}

pub fn line_with_offset_points(
    input: &[crate::LayoutPoint],
    arrow_type_start: Option<&str>,
    arrow_type_end: Option<&str>,
) -> Vec<crate::LayoutPoint> {
    let mut out = Vec::with_capacity(input.len());
    line_with_offset_points_into(input, arrow_type_start, arrow_type_end, &mut out);
    out
}

pub fn line_with_offset_points_into(
    input: &[crate::LayoutPoint],
    arrow_type_start: Option<&str>,
    arrow_type_end: Option<&str>,
    out: &mut Vec<crate::LayoutPoint>,
) {
    fn calculate_delta_and_angle(
        a: &crate::LayoutPoint,
        b: &crate::LayoutPoint,
    ) -> (f64, f64, f64) {
        let delta_x = b.x - a.x;
        let delta_y = b.y - a.y;
        let angle = (delta_y / delta_x).atan();
        (angle, delta_x, delta_y)
    }

    out.clear();
    out.reserve(input.len());
    if input.len() < 2 {
        out.extend(input.iter().cloned());
        return;
    }

    let start = &input[0];
    let end = &input[input.len() - 1];

    let x_direction_is_left = start.x < end.x;
    let y_direction_is_down = start.y < end.y;
    let extra_room = 1.0;

    let start_marker_height = marker_offset_for(arrow_type_start);
    let end_marker_height = marker_offset_for(arrow_type_end);

    for (i, p) in input.iter().enumerate() {
        let mut ox = 0.0;
        let mut oy = 0.0;

        if i == 0 {
            if let Some(h) = start_marker_height {
                let (angle, delta_x, delta_y) = calculate_delta_and_angle(&input[0], &input[1]);
                ox = h * angle.cos() * if delta_x >= 0.0 { 1.0 } else { -1.0 };
                oy = h * angle.sin().abs() * if delta_y >= 0.0 { 1.0 } else { -1.0 };
            }
        } else if i == input.len() - 1
            && let Some(h) = end_marker_height
        {
            let (angle, delta_x, delta_y) =
                calculate_delta_and_angle(&input[input.len() - 1], &input[input.len() - 2]);
            ox = h * angle.cos() * if delta_x >= 0.0 { 1.0 } else { -1.0 };
            oy = h * angle.sin().abs() * if delta_y >= 0.0 { 1.0 } else { -1.0 };
        }

        if let Some(h) = end_marker_height {
            let diff_x = (p.x - end.x).abs();
            let diff_y = (p.y - end.y).abs();
            if diff_x < h && diff_x > 0.0 && diff_y < h {
                let mut adjustment = h + extra_room - diff_x;
                adjustment *= if !x_direction_is_left { -1.0 } else { 1.0 };
                ox -= adjustment;
            }
        }
        if let Some(h) = start_marker_height {
            let diff_x = (p.x - start.x).abs();
            let diff_y = (p.y - start.y).abs();
            if diff_x < h && diff_x > 0.0 && diff_y < h {
                let mut adjustment = h + extra_room - diff_x;
                adjustment *= if !x_direction_is_left { -1.0 } else { 1.0 };
                ox += adjustment;
            }
        }

        if let Some(h) = end_marker_height {
            let diff_y = (p.y - end.y).abs();
            let diff_x = (p.x - end.x).abs();
            if diff_y < h && diff_y > 0.0 && diff_x < h {
                let mut adjustment = h + extra_room - diff_y;
                adjustment *= if !y_direction_is_down { -1.0 } else { 1.0 };
                oy -= adjustment;
            }
        }
        if let Some(h) = start_marker_height {
            let diff_y = (p.y - start.y).abs();
            let diff_x = (p.x - start.x).abs();
            if diff_y < h && diff_y > 0.0 && diff_x < h {
                let mut adjustment = h + extra_room - diff_y;
                adjustment *= if !y_direction_is_down { -1.0 } else { 1.0 };
                oy += adjustment;
            }
        }

        out.push(crate::LayoutPoint {
            x: p.x + ox,
            y: p.y + oy,
        });
    }
}

pub fn rounded_line_with_marker_offsets_points(
    input: &[crate::LayoutPoint],
    arrow_type_start: Option<&str>,
    arrow_type_end: Option<&str>,
) -> Vec<crate::LayoutPoint> {
    let mut out = input.to_vec();
    if input.len() < 2 {
        return out;
    }

    if let Some(offset) = marker_offset_for(arrow_type_start) {
        let p1 = &input[0];
        let p2 = &input[1];
        let angle = (p2.y - p1.y).atan2(p2.x - p1.x);
        out[0].x = p1.x + offset * angle.cos();
        out[0].y = p1.y + offset * angle.sin();
    }

    let n = input.len();
    if let Some(offset) = marker_offset_for(arrow_type_end) {
        let p1 = &input[n - 1];
        let p2 = &input[n - 2];
        let angle = (p1.y - p2.y).atan2(p1.x - p2.x);
        out[n - 1].x = p1.x - offset * angle.cos();
        out[n - 1].y = p1.y - offset * angle.sin();
    }

    out
}

/// The shared renderer resolves a Usecase Dagre edge through flowchart.curve; ELK supplies
/// rounded for routed sections and linear when a provider returns no sections.
pub fn render_path(
    points: &mut Vec<crate::LayoutPoint>,
    kind: &str,
    start_marker: Option<&str>,
    end_marker: Option<&str>,
) -> String {
    use super::curve;
    let points = if kind == "rounded" {
        rounded_line_with_marker_offsets_points(points, start_marker, end_marker)
    } else {
        maybe_fix_corners(points);
        line_with_offset_points(points, start_marker, end_marker)
    };
    curve::interpolated_path_d(&points, kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LayoutPoint;

    #[test]
    fn neo_dash_growth_observes_the_svg_budget_before_appending() {
        use crate::resources::{RenderResourcePolicy, ResourceLimitId};

        let work = OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgBytes, 256)
                .unwrap(),
        );
        let mut style = String::from("fill:none;");
        let error =
            write_metered_neo_edge_mask(&mut style, 400.0, [None, None], true, false, &work)
                .unwrap_err();
        assert!(
            matches!(error, crate::Error::ResourceLimitExceeded(details) if details.limit == "max_svg_bytes")
        );
        assert_eq!(style, "fill:none;");
    }

    #[test]
    fn marker_contacts_use_the_first_distinct_control_at_each_reference() {
        use kurbo::{CubicBez, Line, PathSeg, Point, Vec2};

        let start = Point::new(1.0, 2.0);
        let end = Point::new(9.0, 5.0);
        let cubic = PathSeg::Cubic(CubicBez::new(start, start, Point::new(5.0, 2.0), end));
        assert_eq!(
            outward_marker_contact(cubic, true),
            Some((start, Vec2::new(-4.0, 0.0)))
        );
        assert_eq!(
            outward_marker_contact(cubic, false),
            Some((end, Vec2::new(4.0, 3.0)))
        );
        for start_of_shaft in [true, false] {
            assert_eq!(
                outward_marker_contact(PathSeg::Line(Line::new(start, start)), start_of_shaft),
                None
            );
        }
    }

    #[test]
    fn ordinary_marker_offsets_match_fixed_horizontal_endpoints() {
        let input = [
            LayoutPoint { x: -20.0, y: 5.0 },
            LayoutPoint { x: 80.0, y: 5.0 },
        ];
        for (marker, expected_start_x, expected_end_x) in [
            (Some("arrow_point"), -16.0, 76.0),
            (Some("dependency"), -14.0, 74.0),
            (Some("lollipop"), -6.5, 66.5),
            (Some("aggregation"), -2.75, 62.75),
            (Some("extension"), -2.75, 62.75),
            (Some("composition"), -2.75, 62.75),
            (Some("arrow_circle"), -20.0, 80.0),
            (Some("arrow_open_head"), -20.0, 80.0),
            (Some("arrow_hollow_circle"), -20.0, 80.0),
            (None, -20.0, 80.0),
        ] {
            let output = line_with_offset_points(&input, marker, marker);
            assert_eq!(output.len(), 2);
            assert_eq!((output[0].x, output[0].y), (expected_start_x, 5.0));
            assert_eq!((output[1].x, output[1].y), (expected_end_x, 5.0));
        }
    }

    #[test]
    fn bpmn_marker_clearance_belongs_to_the_neo_mask_table() {
        let mut style = String::new();
        write_neo_edge_mask(
            &mut style,
            40.0,
            Some("arrow_hollow_circle"),
            Some("arrow_open_head"),
            false,
            false,
        );
        assert_eq!(style, "stroke-dasharray: 0 8 28 4; stroke-dashoffset: 0;");
    }

    #[test]
    fn ordinary_marker_offsets_keep_diagonal_endpoint_directions() {
        for (input, expected) in [
            ([(0.0, 0.0), (60.0, 80.0)], [(3.6, 4.8), (49.65, 66.2)]),
            ([(60.0, 80.0), (0.0, 0.0)], [(56.4, 75.2), (10.35, 13.8)]),
            ([(0.0, 80.0), (60.0, 0.0)], [(3.6, 75.2), (49.65, 13.8)]),
            ([(60.0, 0.0), (0.0, 80.0)], [(56.4, 4.8), (10.35, 66.2)]),
        ] {
            let input = input.map(|(point_x, point_y)| LayoutPoint {
                x: point_x,
                y: point_y,
            });
            let output = line_with_offset_points(&input, Some("dependency"), Some("composition"));
            assert_eq!(output.len(), expected.len());
            for (point, (expected_x, expected_y)) in output.iter().zip(expected) {
                assert!((point.x - expected_x).abs() < 1e-12, "{output:?}");
                assert!((point.y - expected_y).abs() < 1e-12, "{output:?}");
            }
        }
    }

    #[test]
    fn ordinary_marker_offsets_keep_short_stubs_and_overlapping_adjustments() {
        for (input, expected) in [
            (
                [(0.0, 0.0), (5.0, 0.0), (95.0, 0.0), (100.0, 0.0)],
                [(6.0, 0.0), (7.0, 0.0), (81.75, 0.0), (82.75, 0.0)],
            ),
            (
                [(100.0, 0.0), (95.0, 0.0), (5.0, 0.0), (0.0, 0.0)],
                [(94.0, 0.0), (93.0, 0.0), (18.25, 0.0), (17.25, 0.0)],
            ),
            (
                [(0.0, 0.0), (0.0, 5.0), (0.0, 95.0), (0.0, 100.0)],
                [(0.0, 6.0), (0.0, 7.0), (0.0, 81.75), (0.0, 82.75)],
            ),
            (
                [(0.0, 100.0), (0.0, 95.0), (0.0, 5.0), (0.0, 0.0)],
                [(0.0, 94.0), (0.0, 93.0), (0.0, 18.25), (0.0, 17.25)],
            ),
            (
                [(0.0, 0.0), (5.0, 0.0), (6.0, 0.0), (10.0, 0.0)],
                [(-2.25, 0.0), (-6.25, 0.0), (-8.25, 0.0), (-7.25, 0.0)],
            ),
        ] {
            let input = input.map(|(point_x, point_y)| LayoutPoint {
                x: point_x,
                y: point_y,
            });
            let mut output = Vec::new();
            line_with_offset_points_into(
                &input,
                Some("dependency"),
                Some("composition"),
                &mut output,
            );
            assert_eq!(output.len(), expected.len());
            for (point, (expected_x, expected_y)) in output.iter().zip(expected) {
                assert!((point.x - expected_x).abs() < 1e-12, "{output:?}");
                assert!((point.y - expected_y).abs() < 1e-12, "{output:?}");
            }
        }
    }

    #[test]
    fn ordinary_marker_offsets_reuse_output_for_empty_single_and_coincident_points() {
        let mut output = Vec::with_capacity(8);
        output.push(LayoutPoint { x: 100.0, y: 200.0 });
        let original_pointer = output.as_ptr();
        let original_capacity = output.capacity();

        line_with_offset_points_into(&[], Some("dependency"), Some("composition"), &mut output);
        assert!(output.is_empty());

        let single = [LayoutPoint { x: -0.0, y: 7.0 }];
        line_with_offset_points_into(
            &single,
            Some("dependency"),
            Some("composition"),
            &mut output,
        );
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].x.to_bits(), (-0.0_f64).to_bits());
        assert_eq!(output[0].y, 7.0);

        let coincident = [
            LayoutPoint { x: 2.0, y: 3.0 },
            LayoutPoint { x: 2.0, y: 3.0 },
        ];
        line_with_offset_points_into(
            &coincident,
            Some("dependency"),
            Some("composition"),
            &mut output,
        );
        assert_eq!(output.len(), 2);
        assert!(
            output
                .iter()
                .all(|point| point.x.is_nan() && point.y.is_nan())
        );

        line_with_offset_points_into(&coincident, None, Some("unknown"), &mut output);
        assert_eq!(output.len(), 2);
        for point in &output {
            assert_eq!((point.x, point.y), (2.0, 3.0));
        }

        line_with_offset_points_into(&single, None, None, &mut output);
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].x.to_bits(), (-0.0_f64).to_bits());
        assert_eq!(output[0].y, 7.0);
        assert_eq!(output.as_ptr(), original_pointer);
        assert_eq!(output.capacity(), original_capacity);
    }
}
