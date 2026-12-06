use std::fmt::Write as _;
use std::ops::Range;

use merman_render_core::number_format::canonical_number as fmt;

use super::{PIE_MARGIN_PX, PieDiagramLayout, PieLegendPosition, PieSliceLayout};

fn pie_polar_xy(radius: f64, angle: f64) -> [f64; 2] {
    [radius * angle.cos(), radius * angle.sin()]
}

fn pie_path_round(value: f64) -> f64 {
    // d3-shape's default pathRound(3) uses Math.round, including negative half ties.
    let scaled = value * 1000.0;
    let lower = scaled.floor();
    let rounded = if scaled - lower >= 0.5 {
        lower + 1.0
    } else {
        lower
    };
    rounded / 1000.0
}

pub(super) enum PiePathCommand {
    MoveTo([f64; 2]),
    LineTo([f64; 2]),
    ArcTo {
        radius: f64,
        large_arc: bool,
        clockwise: bool,
        end: [f64; 2],
    },
    Close,
}

fn append_pie_arc(
    emit: &mut impl FnMut(PiePathCommand),
    radius: f64,
    start_angle: f64,
    end_angle: f64,
) {
    let start = pie_polar_xy(radius, start_angle);
    let mut delta = (end_angle - start_angle).abs();
    let mut arc = |end, large_arc| {
        emit(PiePathCommand::ArcTo {
            radius: pie_path_round(radius),
            large_arc,
            clockwise: end_angle > start_angle,
            end,
        });
    };
    let rounded_start = start.map(pie_path_round);

    // d3-path's circle threshold is independent of d3-shape's full-circle branch.
    if delta > std::f64::consts::TAU - 1e-6 {
        arc(start.map(|value| pie_path_round(-value)), true);
        arc(rounded_start, true);
    } else if delta > 1e-6 {
        let end = pie_polar_xy(radius, end_angle).map(pie_path_round);
        // d3-path 3.1.1 splits a large arc whose endpoints coincide after rounding.
        // Each donut ring must make this decision using its own radius.
        if delta >= std::f64::consts::PI && rounded_start == end {
            delta /= 2.0;
            arc(
                pie_polar_xy(radius, start_angle + delta).map(pie_path_round),
                delta >= std::f64::consts::PI,
            );
        }
        arc(end, delta >= std::f64::consts::PI);
    }
}

fn append_pie_circle(emit: &mut impl FnMut(PiePathCommand), radius: f64, clockwise: bool) {
    let top = [0.0, pie_path_round(-radius)];
    let radius = pie_path_round(radius);
    emit(PiePathCommand::MoveTo(top));
    for end in [[0.0, radius], top] {
        emit(PiePathCommand::ArcTo {
            radius,
            large_arc: true,
            clockwise,
            end,
        });
    }
}

pub fn pie_slice_class(highlight: &str, label: &str) -> &'static str {
    if highlight == "hover" {
        "pieCircle highlightedOnHover"
    } else if highlight == label {
        "pieCircle highlighted"
    } else {
        "pieCircle"
    }
}

pub fn pie_slice_path(slice: &PieSliceLayout, radius: f64, inner_radius: f64) -> String {
    native_pie_slice_path(slice, radius, inner_radius, 0.0)
}

pub fn native_pie_slice_path(
    slice: &PieSliceLayout,
    radius: f64,
    inner_radius: f64,
    gap: f64,
) -> String {
    let mut d = String::new();
    pie_slice_commands(slice, radius, inner_radius, gap, |command| match command {
        PiePathCommand::MoveTo([x, y]) => {
            let _ = write!(d, "M{},{}", fmt(x), fmt(y));
        }
        PiePathCommand::LineTo([x, y]) => {
            let _ = write!(d, "L{},{}", fmt(x), fmt(y));
        }
        PiePathCommand::ArcTo {
            radius,
            large_arc,
            clockwise,
            end: [x, y],
        } => {
            let r = fmt(radius);
            let _ = write!(
                d,
                "A{r},{r},0,{},{},{},{}",
                u8::from(large_arc),
                u8::from(clockwise),
                fmt(x),
                fmt(y)
            );
        }
        PiePathCommand::Close => d.push('Z'),
    });
    d
}

pub(super) fn pie_slice_commands(
    slice: &PieSliceLayout,
    radius: f64,
    inner_radius: f64,
    gap: f64,
    mut emit: impl FnMut(PiePathCommand),
) {
    if slice.is_full_circle {
        append_pie_circle(&mut emit, radius, true);
        if inner_radius > 0.0 {
            append_pie_circle(&mut emit, inner_radius, false);
        }
        emit(PiePathCommand::Close);
        return;
    }
    let start = slice.start_angle - std::f64::consts::FRAC_PI_2;
    let end = slice.end_angle - std::f64::consts::FRAC_PI_2;
    let (outer, inner) = pie_sector_angles(start..end, radius, inner_radius, gap);
    emit(PiePathCommand::MoveTo(
        pie_polar_xy(radius, outer.start).map(pie_path_round),
    ));
    append_pie_arc(&mut emit, radius, outer.start, outer.end);
    if inner_radius > 0.0 {
        emit(PiePathCommand::LineTo(
            pie_polar_xy(inner_radius, inner.end).map(pie_path_round),
        ));
        append_pie_arc(&mut emit, inner_radius, inner.end, inner.start);
    } else {
        emit(PiePathCommand::LineTo([0.0, 0.0]));
    }
    emit(PiePathCommand::Close);
}

fn pie_sector_angles(
    angles: Range<f64>,
    radius: f64,
    inner_radius: f64,
    gap: f64,
) -> (Range<f64>, Range<f64>) {
    if gap == 0.0 {
        return (angles.clone(), angles);
    }
    let middle = angles.start.midpoint(angles.end);
    let half_span = (angles.end - angles.start) / 2.0;
    // Preserve a narrow slice by leaving at least half its original outer arc.
    let half_gap = (gap / 2.0).min(radius * (half_span / 2.0).sin());
    if half_gap == 0.0 {
        return (angles.clone(), angles);
    }
    // Convert each half-gap to an angular inset at its ring, as in D3's arc padding.
    // A narrow inner arc collapses to its midpoint, while the outer sector remains visible.
    let inset = |ring_radius: f64| {
        let offset = (half_gap / ring_radius.max(half_gap)).asin();
        let padded_span = (half_span - offset).max(0.0);
        middle - padded_span..middle + padded_span
    };
    (inset(radius), inset(inner_radius))
}

pub fn pie_group_offset(
    layout: &PieDiagramLayout,
    legend_position: PieLegendPosition,
    content_width: f64,
) -> (f64, f64) {
    let x = if legend_position == PieLegendPosition::Left {
        (content_width - (layout.center_x * 2.0 + PIE_MARGIN_PX)).max(0.0)
    } else {
        0.0
    };
    let y = if legend_position == PieLegendPosition::Top {
        layout.legend_step_y * ((layout.legend_items.len() as f64) + 1.0)
    } else {
        0.0
    };
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::{fmt, pie_path_round};

    #[test]
    fn pie_path_rounding_uses_javascript_negative_half_ties() {
        for (value, expected) in [
            (0.0005, "0.001"),
            (-0.0005, "0"),
            (0.0015, "0.002"),
            (-0.0015, "-0.001"),
            (1.2345, "1.235"),
            (-1.2345, "-1.234"),
        ] {
            assert_eq!(fmt(pie_path_round(value)).to_string(), expected, "{value}");
        }
    }
}
