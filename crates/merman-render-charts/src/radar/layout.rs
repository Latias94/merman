use merman_model::OperationPhase;
use merman_model::families::radar::RadarDiagramModel;
use merman_render_core::{
    Bounds, LayoutPoint, Result,
    resources::OperationWorkMeter,
    text::{DeterministicTextMeasurer, TextMeasurer},
};

use crate::geometry_limits::{nonnegative_svg_number, require_geometry, svg_number};

use super::config::RadarLayoutSettings;
use super::model::{
    RadarAxisLayout, RadarCurveLayout, RadarDiagramLayout, RadarGraticuleShapeLayout,
    RadarLegendItemLayout,
};
use super::theme::RadarTypographyThemePlan;

pub(super) const AXIS_LABEL_GAP: f64 = 4.0;
pub(super) const LEGEND_SWATCH_SIZE: f64 = 12.0;
pub(super) const LEGEND_TEXT_OFFSET: f64 = 16.0;
const LEGEND_ROW_PITCH: f64 = 20.0;
const MAX_TICKS: f64 = 32.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RadarLayoutWork {
    axes: usize,
    graticule_shapes: usize,
    graticule_points: usize,
    curve_scans: usize,
    curve_entry_scans: usize,
    curve_shapes: usize,
    curve_points: usize,
    legend_items: usize,
}

impl RadarLayoutWork {
    fn from_model(
        model: &RadarDiagramModel,
        ticks: usize,
        work_meter: &OperationWorkMeter,
    ) -> Result<Self> {
        let axes = model.axes.len();
        let curves = model.curves.len();
        let mut work = Self {
            axes,
            graticule_shapes: ticks,
            graticule_points: if model.options.graticule.trim() == "polygon" {
                ticks.saturating_mul(axes)
            } else {
                0
            },
            curve_scans: curves,
            curve_entry_scans: 0,
            curve_shapes: 0,
            curve_points: 0,
            legend_items: if model.options.show_legend { curves } else { 0 },
        };
        for curve in &model.curves {
            work_meter.checkpoint(OperationPhase::Layout)?;
            work.curve_entry_scans = work.curve_entry_scans.saturating_add(curve.entries.len());
            if curve.entries.len() == axes {
                work.curve_shapes = work.curve_shapes.saturating_add(1);
                work.curve_points = work.curve_points.saturating_add(axes);
            }
        }
        Ok(work)
    }

    fn total(self) -> usize {
        [
            self.axes,
            self.graticule_shapes,
            self.graticule_points,
            self.curve_scans,
            self.curve_entry_scans,
            self.curve_shapes,
            self.curve_points,
            self.legend_items,
        ]
        .into_iter()
        .fold(0usize, usize::saturating_add)
    }
}

struct RadarTicks {
    value: f64,
    iterations: usize,
}

impl RadarTicks {
    fn new(value: f64) -> Result<Self> {
        require_geometry(
            value.is_finite() && value <= MAX_TICKS,
            "Radar ticks (expected a finite count up to 32)",
        )?;
        Ok(Self {
            value,
            iterations: value.max(0.0).ceil() as usize,
        })
    }
}

fn fmt_number(v: f64) -> String {
    ryu_js::Buffer::new().format(v).to_owned()
}

fn relative_radius(value: f64, min: f64, max: f64, radius: f64) -> f64 {
    // Preserve Mermaid's operation order for ordinary scales.
    if value.is_nan() || min.is_nan() || max.is_nan() {
        return f64::NAN;
    }
    let clipped = value.max(min).min(max);
    let span = max - min;
    if span == 0.0 {
        return 0.0;
    }
    let scaled = radius * (clipped - min);
    if !min.is_finite() || !max.is_finite() || (span.is_finite() && scaled.is_finite()) {
        scaled / span
    } else if span.is_finite() {
        radius * ((clipped - min) / span)
    } else {
        radius * ((clipped / 2.0 - min / 2.0) / (max / 2.0 - min / 2.0))
    }
}

fn polar_xy(radius: f64, angle: f64) -> LayoutPoint {
    LayoutPoint {
        x: radius * angle.cos(),
        y: radius * angle.sin(),
    }
}

pub(super) struct RadarCubicSegment {
    pub(super) control1: LayoutPoint,
    pub(super) control2: LayoutPoint,
    pub(super) end: LayoutPoint,
}

pub(super) fn round_curve_segments(
    points: &[LayoutPoint],
    tension: f64,
    (center_x, center_y): (f64, f64),
) -> impl Iterator<Item = Result<RadarCubicSegment>> + '_ {
    let n = points.len();
    (0..n).map(move |i| {
        let p0 = &points[(i + n - 1) % n];
        let p1 = &points[i];
        let p2 = &points[(i + 1) % n];
        let p3 = &points[(i + 2) % n];

        // Mermaid's radar renderer uses a simple Catmull-Rom conversion:
        // - `cp1 = p1 + (p2 - p0) * tension`
        // - `cp2 = p2 - (p3 - p1) * tension`
        let cp1 = LayoutPoint {
            x: p1.x + (p2.x - p0.x) * tension,
            y: p1.y + (p2.y - p0.y) * tension,
        };
        let cp2 = LayoutPoint {
            x: p2.x - (p3.x - p1.x) * tension,
            y: p2.y - (p3.y - p1.y) * tension,
        };
        require_geometry(
            [
                (cp1.x, center_x, [p0.x, p1.x, p2.x]),
                (cp1.y, center_y, [p0.y, p1.y, p2.y]),
                (cp2.x, center_x, [p1.x, p2.x, p3.x]),
                (cp2.y, center_y, [p1.y, p2.y, p3.y]),
            ]
            .into_iter()
            .all(|(coordinate, center, inputs)| {
                (svg_number(coordinate) && svg_number(center + coordinate))
                    || inputs.into_iter().any(|input| !input.is_finite())
            }),
            "Radar curve control points",
        )?;

        Ok(RadarCubicSegment {
            control1: cp1,
            control2: cp2,
            end: p2.clone(),
        })
    })
}

fn closed_round_curve_path(
    points: &[LayoutPoint],
    tension: f64,
    center: (f64, f64),
) -> Result<String> {
    let Some(first) = points.first() else {
        return Ok(String::new());
    };
    let mut out = format!("M{},{}", fmt_number(first.x), fmt_number(first.y));
    for segment in round_curve_segments(points, tension, center) {
        let RadarCubicSegment {
            control1,
            control2,
            end,
        } = segment?;
        out.push_str(&format!(
            " C{},{} {},{} {},{}",
            fmt_number(control1.x),
            fmt_number(control1.y),
            fmt_number(control2.x),
            fmt_number(control2.y),
            fmt_number(end.x),
            fmt_number(end.y)
        ));
    }
    out.push_str(" Z");
    Ok(out)
}

/// Lays out a Radar model under the cumulative work meter owned by the render operation.
pub fn layout_radar_diagram_typed_with_work_meter(
    model: &RadarDiagramModel,
    effective_config: &serde_json::Value,
    work_meter: &OperationWorkMeter,
) -> Result<RadarDiagramLayout> {
    let mut layout = layout_radar_geometry(model, effective_config, work_meter)?;
    if !layout.legend_items.is_empty() {
        fit_radar_legend(
            &mut layout,
            &RadarTypographyThemePlan::classic(effective_config),
            &DeterministicTextMeasurer::default(),
            work_meter,
        )?;
    }
    Ok(layout)
}

pub(super) fn layout_radar_geometry(
    model: &RadarDiagramModel,
    effective_config: &serde_json::Value,
    work_meter: &OperationWorkMeter,
) -> Result<RadarDiagramLayout> {
    work_meter.checkpoint(OperationPhase::Layout)?;
    work_meter
        .policy()
        .check_model_complexity(merman_model::resources::model_complexity_from_radar(model))?;
    let _ = (
        model.acc_title.as_deref(),
        model.acc_descr.as_deref(),
        model.title.as_deref(),
    );

    let cfg = RadarLayoutSettings::from_effective_config(effective_config);
    let width = cfg.width;
    let height = cfg.height;
    let margin_left = cfg.margin_left;
    let margin_right = cfg.margin_right;
    let margin_top = cfg.margin_top;
    let margin_bottom = cfg.margin_bottom;
    let axis_scale_factor = cfg.axis_scale_factor;
    let axis_label_factor = cfg.axis_label_factor;
    let curve_tension = cfg.curve_tension;

    for (field, value) in [
        ("Radar width", width),
        ("Radar height", height),
        ("Radar marginLeft", margin_left),
        ("Radar marginRight", margin_right),
        ("Radar marginTop", margin_top),
        ("Radar marginBottom", margin_bottom),
        ("Radar axisScaleFactor", axis_scale_factor),
        ("Radar axisLabelFactor", axis_label_factor),
    ] {
        require_geometry(nonnegative_svg_number(value), field)?;
    }
    require_geometry(svg_number(curve_tension), "Radar curveTension")?;
    let graticule = model.options.graticule.trim();
    require_geometry(matches!(graticule, "circle" | "polygon"), "Radar graticule")?;

    let svg_width = width + margin_left + margin_right;
    let svg_height = height + margin_top + margin_bottom;
    require_geometry(
        svg_width > 0.0 && svg_height > 0.0 && svg_number(svg_width) && svg_number(svg_height),
        "Radar viewport",
    )?;

    let center_x = margin_left + width / 2.0;
    let center_y = margin_top + height / 2.0;
    let base_radius = (width / 2.0).min(height / 2.0);
    let radius = base_radius;
    let axis_radius = base_radius * axis_scale_factor;
    let axis_label_radius = base_radius * axis_label_factor;
    require_geometry(
        nonnegative_svg_number(axis_radius) && nonnegative_svg_number(axis_label_radius),
        "Radar axis radii",
    )?;

    let title_y = -center_y;

    let axis_count = model.axes.len();
    let ticks = RadarTicks::new(model.options.ticks)?;
    let layout_work = RadarLayoutWork::from_model(model, ticks.iterations, work_meter)?;
    work_meter.charge(layout_work.total())?;
    let mut axes: Vec<RadarAxisLayout> = Vec::new();
    if axis_count > 0 {
        for (i, axis) in model.axes.iter().enumerate() {
            work_meter.checkpoint(OperationPhase::Layout)?;
            let angle = -std::f64::consts::FRAC_PI_2
                + (i as f64) * (std::f64::consts::TAU / (axis_count as f64));
            let line = polar_xy(axis_radius, angle);
            let label = polar_xy(axis_label_radius, angle);
            require_geometry(
                [
                    line.x + center_x,
                    line.y + center_y,
                    label.x + center_x,
                    label.y + center_y,
                ]
                .into_iter()
                .all(svg_number),
                "Radar axis positions",
            )?;
            axes.push(RadarAxisLayout {
                label: axis.label.clone(),
                angle,
                line_x2: line.x,
                line_y2: line.y,
                label_x: label.x,
                label_y: label.y,
            });
        }
    }

    let mut graticules: Vec<RadarGraticuleShapeLayout> = Vec::new();
    for t in 1..=ticks.iterations {
        work_meter.checkpoint(OperationPhase::Layout)?;
        let radius = base_radius * (t as f64) / ticks.value;
        let preserve_subnormal_overflow = ticks.value.is_subnormal() && !radius.is_finite();
        require_geometry(
            preserve_subnormal_overflow || nonnegative_svg_number(radius),
            "Radar graticule radius",
        )?;
        if graticule == "polygon" {
            let points = if axis_count == 0 {
                Vec::new()
            } else {
                let mut points = Vec::with_capacity(axis_count);
                for axis_index in 0..axis_count {
                    work_meter.checkpoint(OperationPhase::Layout)?;
                    let angle = -std::f64::consts::FRAC_PI_2
                        + (axis_index as f64) * (std::f64::consts::TAU / (axis_count as f64));
                    let point = polar_xy(radius, angle);
                    require_geometry(
                        preserve_subnormal_overflow
                            || (svg_number(center_x + point.x) && svg_number(center_y + point.y)),
                        "Radar graticule bounds",
                    )?;
                    points.push(point);
                }
                points
            };
            graticules.push(RadarGraticuleShapeLayout {
                kind: "polygon".to_string(),
                r: None,
                points,
            });
        } else {
            require_geometry(
                preserve_subnormal_overflow
                    || [
                        center_x - radius,
                        center_x + radius,
                        center_y - radius,
                        center_y + radius,
                    ]
                    .into_iter()
                    .all(svg_number),
                "Radar graticule bounds",
            )?;
            graticules.push(RadarGraticuleShapeLayout {
                kind: "circle".to_string(),
                r: Some(radius),
                points: Vec::new(),
            });
        }
    }

    let mut inferred_max = f64::NEG_INFINITY;
    for c in &model.curves {
        work_meter.checkpoint(OperationPhase::Layout)?;
        for v in &c.entries {
            work_meter.checkpoint(OperationPhase::Layout)?;
            inferred_max = if inferred_max.is_nan() || v.is_nan() {
                f64::NAN
            } else {
                inferred_max.max(*v)
            };
        }
    }
    let max_value = model.options.max.unwrap_or(inferred_max);
    let min_value = model.options.min;

    let mut curves: Vec<RadarCurveLayout> = Vec::new();
    for (curve_idx, curve) in model.curves.iter().enumerate() {
        work_meter.checkpoint(OperationPhase::Layout)?;
        if curve.entries.len() != axis_count {
            continue;
        }
        let mut points: Vec<LayoutPoint> = Vec::new();
        if axis_count > 0 {
            for (i, &entry) in curve.entries.iter().enumerate() {
                work_meter.checkpoint(OperationPhase::Layout)?;
                let angle = -std::f64::consts::FRAC_PI_2
                    + (i as f64) * (std::f64::consts::TAU / (axis_count as f64));
                let radius = relative_radius(entry, min_value, max_value, base_radius);
                let nonfinite_source =
                    !entry.is_finite() || !min_value.is_finite() || !max_value.is_finite();
                require_geometry(
                    nonnegative_svg_number(radius) || (nonfinite_source && !radius.is_finite()),
                    "Radar projected curve radius",
                )?;
                points.push(polar_xy(radius, angle));
            }
        }
        let path_d = if graticule == "polygon" {
            String::new()
        } else {
            closed_round_curve_path(&points, curve_tension, (center_x, center_y))?
        };
        curves.push(RadarCurveLayout {
            label: curve.label.clone(),
            class_index: curve_idx as i64,
            points,
            path_d,
        });
    }

    let mut legend_items: Vec<RadarLegendItemLayout> = Vec::new();
    if model.options.show_legend {
        let base_x = ((width / 2.0 + margin_right) * 3.0) / 4.0;
        let base_y = (-(height / 2.0 + margin_top) * 3.0) / 4.0;
        for (i, c) in model.curves.iter().enumerate() {
            work_meter.checkpoint(OperationPhase::Layout)?;
            legend_items.push(RadarLegendItemLayout {
                label: c.label.clone(),
                class_index: i as i64,
                x: base_x,
                y: base_y + (i as f64) * LEGEND_ROW_PITCH,
            });
        }
    }

    Ok(RadarDiagramLayout {
        bounds: Some(Bounds {
            min_x: 0.0,
            min_y: 0.0,
            max_x: svg_width,
            max_y: svg_height,
        }),
        svg_width,
        svg_height,
        center_x,
        center_y,
        radius,
        axis_label_factor,
        title_y,
        axes,
        graticules,
        curves,
        legend_items,
    })
}

pub(super) fn fit_radar_legend(
    layout: &mut RadarDiagramLayout,
    typography: &RadarTypographyThemePlan,
    measurer: &dyn TextMeasurer,
    meter: &OperationWorkMeter,
) -> Result<()> {
    let (Some(first), Some(last)) = (layout.legend_items.first(), layout.legend_items.last())
    else {
        return Ok(());
    };
    let (x, y) = (first.x, first.y);
    let (center_x, center_y) = (layout.center_x, layout.center_y);
    let theme = typography.css_binding();
    let half_stroke = theme.axis_stroke_width.max(0.0) / 2.0;
    let left = (x - half_stroke).max(0.0);
    let top = y - half_stroke;
    let bottom = last.y + LEGEND_SWATCH_SIZE + half_stroke;
    meter.charge(layout.axes.len())?;
    let hits_spoke = layout.axes.iter().any(|axis| {
        if axis.line_x2 <= left {
            return false;
        }
        let entry_y = axis.line_y2 * (left / axis.line_x2);
        let end_y = axis.line_y2;
        entry_y.min(end_y) <= bottom && entry_y.max(end_y) >= top
    });
    let needs_room = hits_spoke
        || center_x + x < 0.0
        || center_x + x + LEGEND_TEXT_OFFSET >= layout.svg_width
        || center_y + y < 0.0
        || center_y + bottom > layout.svg_height;
    // Mermaid's classic SVG permits glyphs to overhang the root when their anchors fit.
    if !needs_room && typography.native_text_style().is_none() {
        return Ok(());
    }

    let legend_style = typography.text_style(theme.legend_font_size.css());
    let mut ink_width = LEGEND_SWATCH_SIZE;
    let mut ink_top: f64 = 0.0;
    let mut ink_bottom = LEGEND_SWATCH_SIZE;
    for item in &layout.legend_items {
        meter.charge(item.label.len().max(1))?;
        let metrics = measurer.measure(&item.label, &legend_style);
        let offset = measurer
            .measure_svg_raw_text_hanging_bbox_y_offset_px(&item.label, &legend_style)
            .filter(|value| value.is_finite())
            .unwrap_or(-legend_style.font_size / 4.0);
        require_geometry(
            nonnegative_svg_number(metrics.width)
                && nonnegative_svg_number(metrics.height)
                && svg_number(offset),
            "Radar legend text measurement",
        )?;
        ink_top = ink_top.min(offset);
        ink_bottom = ink_bottom.max(offset + metrics.height);
        ink_width = ink_width.max(LEGEND_TEXT_OFFSET + metrics.width);
    }
    let row_pitch = LEGEND_ROW_PITCH.max(ink_bottom - ink_top + AXIS_LABEL_GAP);
    if !needs_room
        && row_pitch == LEGEND_ROW_PITCH
        && center_x + x + ink_width <= layout.svg_width
        && center_y + y + ink_top >= 0.0
        && center_y + last.y + ink_bottom <= layout.svg_height
    {
        return Ok(());
    }

    let mut plot_right = layout.radius;
    if typography.show_grid() {
        for shape in &layout.graticules {
            meter.charge(shape.points.len().max(1))?;
            if let Some(radius) = shape.r {
                if svg_number(radius) {
                    plot_right = plot_right.max(radius);
                }
            } else {
                for point in &shape.points {
                    if svg_number(point.x) {
                        plot_right = plot_right.max(point.x);
                    }
                }
            }
        }
    }
    let axis_style = typography.text_style(theme.axis_label_font_size.css());
    for axis in &layout.axes {
        meter.charge(axis.label.len().max(1))?;
        let cosine = axis.angle.cos();
        let label_right = if cosine < -0.01 {
            0.0
        } else {
            let width = measurer.measure_svg_raw_text_bbox_width_px(&axis.label, &axis_style);
            if cosine > 0.01 { width } else { width / 2.0 }
        };
        plot_right = plot_right
            .max(axis.line_x2 + half_stroke)
            .max(axis.label_x + AXIS_LABEL_GAP * cosine + label_right);
    }
    let x = x.max(plot_right + LEGEND_TEXT_OFFSET);
    let y = y.max(-center_y - ink_top + AXIS_LABEL_GAP);
    meter.charge(layout.legend_items.len())?;
    for (index, item) in layout.legend_items.iter_mut().enumerate() {
        item.x = x;
        item.y = y + index as f64 * row_pitch;
    }
    let last_y = y + (layout.legend_items.len() - 1) as f64 * row_pitch;
    let right = center_x + x + ink_width + AXIS_LABEL_GAP;
    let bottom = center_y + last_y + ink_bottom + AXIS_LABEL_GAP;
    require_geometry(
        [x, y, last_y, right, bottom].into_iter().all(svg_number),
        "Radar legend bounds",
    )?;
    layout.svg_width = layout.svg_width.max(right);
    layout.svg_height = layout.svg_height.max(bottom);
    if let Some(bounds) = &mut layout.bounds {
        bounds.max_x = layout.svg_width;
        bounds.max_y = layout.svg_height;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        RadarDiagramLayout, RadarTicks, layout_radar_diagram_typed_with_work_meter, relative_radius,
    };
    use merman_model::families::radar::{RadarAxis, RadarCurve, RadarDiagramModel, RadarOptions};
    use merman_model::{OperationControl, OperationPhase};
    use merman_render_core::{
        Error, Result,
        resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId},
    };
    use serde_json::json;

    #[test]
    fn radar_layout_observes_cancellation_before_and_during_fractional_graticules() {
        let mut model = RadarDiagramModel::default();
        model.options.ticks = 2.5;
        for checkpoints in [0, 2] {
            let control = OperationControl::new();
            control.cancel_after_checkpoints(checkpoints);
            let meter = OperationWorkMeter::new_with_control(
                RenderResourcePolicy::unbounded_for_trusted_input(),
                control,
            );
            let error =
                layout_radar_diagram_typed_with_work_meter(&model, &json!({}), &meter).unwrap_err();
            assert!(matches!(
                error,
                Error::Cancelled(cancelled) if cancelled.phase == OperationPhase::Layout
            ));
            assert_eq!(meter.used(), if checkpoints == 0 { 0 } else { 3 });
        }
    }

    fn layout_radar_diagram_typed(
        model: &RadarDiagramModel,
        effective_config: &serde_json::Value,
    ) -> Result<RadarDiagramLayout> {
        layout_radar_diagram_typed_with_resource_policy(
            model,
            effective_config,
            RenderResourcePolicy::interactive(),
        )
    }

    fn layout_radar_diagram_typed_with_resource_policy(
        model: &RadarDiagramModel,
        effective_config: &serde_json::Value,
        resource_limits: RenderResourcePolicy,
    ) -> Result<RadarDiagramLayout> {
        let work_meter = OperationWorkMeter::new(resource_limits);
        layout_radar_diagram_typed_with_work_meter(model, effective_config, &work_meter)
    }

    fn radar_model_with_entries(entries: &[&[u64]]) -> RadarDiagramModel {
        RadarDiagramModel {
            axes: ["A", "B", "C"]
                .into_iter()
                .map(|name| RadarAxis {
                    name: name.to_owned(),
                    label: name.to_owned(),
                })
                .collect(),
            curves: entries
                .iter()
                .enumerate()
                .map(|(index, values)| RadarCurve {
                    name: format!("Curve{index}"),
                    label: format!("Curve {index}"),
                    entries: values.iter().map(|value| *value as f64).collect(),
                })
                .collect(),
            options: RadarOptions {
                ticks: 0.0,
                ..RadarOptions::default()
            },
            ..RadarDiagramModel::default()
        }
    }

    #[test]
    fn radar_skips_short_and_long_curves_without_changing_scale_or_legend_indices() {
        for graticule in ["circle", "polygon"] {
            for show_legend in [false, true] {
                let mut model = radar_model_with_entries(&[&[100, 1], &[1, 2, 3], &[1, 2, 3, 200]]);
                model.options.graticule = graticule.to_owned();
                model.options.show_legend = show_legend;
                let layout = layout_radar_diagram_typed(&model, &json!({})).unwrap();

                assert_eq!(layout.curves.len(), 1);
                assert_eq!(layout.curves[0].class_index, 1);
                assert_eq!(layout.curves[0].points.len(), 3);
                assert!((layout.curves[0].points[0].y + 1.5).abs() < 1e-9);
                assert_eq!(
                    layout
                        .legend_items
                        .iter()
                        .map(|item| item.class_index)
                        .collect::<Vec<_>>(),
                    if show_legend {
                        vec![0, 1, 2]
                    } else {
                        Vec::new()
                    }
                );
            }
        }
    }

    #[test]
    fn radar_keeps_legend_when_every_curve_is_skipped() {
        let model = radar_model_with_entries(&[&[1, 2], &[1, 2, 3, 4]]);
        let layout = layout_radar_diagram_typed(&model, &json!({})).unwrap();

        assert!(layout.curves.is_empty());
        assert_eq!(layout.legend_items.len(), 2);
        assert_eq!(layout.legend_items[1].class_index, 1);
    }

    #[test]
    fn radar_zero_span_uses_the_origin_and_finite_extremes_keep_their_scale() {
        for graticule in ["circle", "polygon"] {
            for (entries, min, max) in [([0, 0, 0], 0.0, None), ([5, 6, 7], 5.0, Some(5.0))] {
                let mut model = radar_model_with_entries(&[&entries]);
                model.options.graticule = graticule.to_owned();
                model.options.min = min;
                model.options.max = max;
                let layout = layout_radar_diagram_typed(&model, &json!({})).unwrap();
                assert!(
                    layout.curves[0]
                        .points
                        .iter()
                        .all(|p| p.x == 0.0 && p.y == 0.0)
                );
                assert!(!layout.curves[0].path_d.contains("NaN"));
            }
        }
        assert_eq!(relative_radius(1e308, 0.0, 1e308, 300.0), 300.0);
        assert_eq!(relative_radius(0.0, -1e308, 1e308, 300.0), 150.0);
    }

    #[test]
    fn radar_preserves_nonfinite_curve_geometry_from_source_numbers() {
        for (entry, min, max) in [
            (f64::NAN, 0.0, None),
            (1.0, f64::NEG_INFINITY, Some(3.0)),
            (1.0, 0.0, Some(f64::NEG_INFINITY)),
            (1.0, 0.0, Some(f64::NAN)),
        ] {
            let mut model = radar_model_with_entries(&[&[1, 2, 3]]);
            model.curves[0].entries[0] = entry;
            model.options.min = min;
            model.options.max = max;
            for graticule in ["circle", "polygon"] {
                model.options.graticule = graticule.to_owned();
                let layout = layout_radar_diagram_typed(&model, &json!({})).unwrap();
                let curve = &layout.curves[0];
                assert!(
                    curve
                        .points
                        .iter()
                        .all(|point| point.x.is_nan() && point.y.is_nan())
                );
                if graticule == "circle" {
                    assert!(curve.path_d.starts_with("MNaN,NaN CNaN,NaN"));
                }
            }
        }
    }

    #[test]
    fn radar_fractional_ticks_use_ceil_iterations_and_the_original_denominator() {
        for graticule in ["circle", "polygon"] {
            for (ticks, radii) in [
                (2.0, vec![150.0, 300.0]),
                (2.5, vec![120.0, 240.0, 360.0]),
                (0.1, vec![3000.0]),
                (0.0, Vec::new()),
            ] {
                let mut model = radar_model_with_entries(&[&[1, 2, 3]]);
                model.options.graticule = graticule.to_owned();
                model.options.ticks = ticks;
                let layout = layout_radar_diagram_typed(&model, &json!({})).unwrap();

                assert_eq!(layout.graticules.len(), radii.len());
                for (shape, radius) in layout.graticules.iter().zip(radii) {
                    assert_eq!(shape.kind, graticule);
                    if graticule == "polygon" {
                        assert_eq!(shape.points.len(), 3);
                        assert!((shape.points[0].y + radius).abs() < 1e-9);
                    } else {
                        assert_eq!(shape.r, Some(radius));
                    }
                }
            }
        }
    }

    #[test]
    fn radar_rejects_fractional_graticules_with_unrepresentable_radii_or_bounds() {
        let mut model = radar_model_with_entries(&[]);
        model.axes.push(RadarAxis {
            name: "D".into(),
            label: "D".into(),
        });
        model.options.show_legend = false;
        for graticule in ["circle", "polygon"] {
            model.options.graticule = graticule.into();
            for (size, ticks, field) in [
                (1e38, 0.1, "Radar graticule radius"),
                (3e38, 1.5, "Radar graticule bounds"),
            ] {
                model.options.ticks = ticks;
                let config = json!({"radar": {"width": size, "height": size}});
                let result = layout_radar_diagram_typed(&model, &config);
                assert!(
                    matches!(result, Err(Error::InvalidModel { message }) if message.contains(field)),
                    "{graticule}, size={size}, ticks={ticks}: expected {field} error"
                );
            }
        }
    }

    #[test]
    fn radar_tick_counts_remain_bounded() {
        for value in [f64::NAN, f64::NEG_INFINITY, f64::INFINITY, 1e308, 32.1] {
            assert!(
                matches!(RadarTicks::new(value), Err(Error::InvalidModel { .. })),
                "{value}"
            );
        }
        assert_eq!(RadarTicks::new(-1e308).unwrap().iterations, 0);
        assert_eq!(RadarTicks::new(0.0).unwrap().iterations, 0);
        assert_eq!(RadarTicks::new(0.1).unwrap().iterations, 1);
        assert_eq!(RadarTicks::new(32.0).unwrap().iterations, 32);
    }

    #[test]
    fn radar_rejects_invalid_dimensions_and_unrepresentable_control_points() {
        let model = radar_model_with_entries(&[&[1, 2, 3]]);
        for (field, value, error_field) in [
            ("curveTension", 1e308, "curveTension"),
            ("curveTension", 1e38, "curve control points"),
            ("width", -1.0, "width"),
            ("height", -1.0, "height"),
            ("marginTop", -1.0, "marginTop"),
        ] {
            let result = layout_radar_diagram_typed(&model, &json!({"radar": {(field): value}}));
            assert!(
                matches!(result, Err(Error::InvalidModel { message }) if message.contains(error_field))
            );
        }
    }

    #[test]
    fn radar_rejects_control_points_that_overflow_after_translation() {
        let mut model = radar_model_with_entries(&[&[1, 1, 1, 1]]);
        model.axes.push(RadarAxis {
            name: "D".to_owned(),
            label: "D".to_owned(),
        });
        model.options.show_legend = false;
        let config = json!({"radar": {"width": 3.2e38, "height": 3.2e38, "curveTension": 1.0}});
        let result = layout_radar_diagram_typed(&model, &config);
        assert!(
            matches!(result, Err(Error::InvalidModel { message }) if message.contains("curve control points"))
        );
    }

    #[test]
    fn radar_work_budget_counts_fractional_graticules_and_only_drawable_curve_geometry() {
        for (graticule, show_legend, expected_work) in [
            ("circle", false, 22),
            ("circle", true, 28),
            ("polygon", false, 31),
            ("polygon", true, 37),
        ] {
            let mut model = radar_model_with_entries(&[&[100, 1], &[1, 2, 3], &[1, 2, 3, 200]]);
            model.options.graticule = graticule.to_owned();
            model.options.ticks = 2.5;
            model.options.show_legend = show_legend;
            let exact = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, expected_work)
                .unwrap();
            let meter = OperationWorkMeter::new(exact);
            let layout =
                layout_radar_diagram_typed_with_work_meter(&model, &json!({}), &meter).unwrap();
            assert_eq!(meter.used(), expected_work);
            assert_eq!(layout.graticules.len(), 3);
            assert_eq!(layout.curves.len(), 1);

            let below = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, expected_work - 1)
                .unwrap();
            let error = layout_radar_diagram_typed_with_resource_policy(&model, &json!({}), below)
                .unwrap_err();
            let Error::ResourceLimitExceeded(error) = error else {
                panic!("expected Radar work limit");
            };
            assert_eq!(error.actual, expected_work);
        }
    }

    #[test]
    fn radar_legend_layout_uses_mermaid_step_y() {
        let model = RadarDiagramModel {
            title: Some("Radar".to_string()),
            axes: vec![
                RadarAxis {
                    name: "a".to_string(),
                    label: "A".to_string(),
                },
                RadarAxis {
                    name: "b".to_string(),
                    label: "B".to_string(),
                },
                RadarAxis {
                    name: "c".to_string(),
                    label: "C".to_string(),
                },
            ],
            curves: vec![
                RadarCurve {
                    name: "one".to_string(),
                    label: "One".to_string(),
                    entries: vec![1.0, 2.0, 3.0],
                },
                RadarCurve {
                    name: "two".to_string(),
                    label: "Two".to_string(),
                    entries: vec![3.0, 2.0, 1.0],
                },
            ],
            options: RadarOptions {
                show_legend: true,
                ticks: 3.0,
                min: 0.0,
                max: Some(3.0),
                graticule: "circle".to_string(),
            },
            ..Default::default()
        };

        let layout = layout_radar_diagram_typed(&model, &json!({})).unwrap();

        assert_eq!(layout.legend_items.len(), 2);
        assert_eq!(layout.legend_items[1].y - layout.legend_items[0].y, 20.0);
    }

    #[test]
    fn radar_work_budget_is_checked_before_the_layout_allocates_shapes() {
        let mut model = RadarDiagramModel::default();
        model.options.ticks = 3.0;
        let limits = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 2)
            .unwrap();

        let error = layout_radar_diagram_typed_with_resource_policy(&model, &json!({}), limits)
            .unwrap_err();

        let Error::ResourceLimitExceeded(error) = error else {
            panic!("expected resource limit error");
        };
        assert_eq!(error.limit, "max_layout_work_units");
        assert_eq!(error.actual, 3);
    }

    #[test]
    fn radar_polygon_work_is_aggregated_before_allocating_points() {
        let mut model = RadarDiagramModel {
            axes: vec![
                RadarAxis {
                    name: "a".to_string(),
                    label: "A".to_string(),
                },
                RadarAxis {
                    name: "b".to_string(),
                    label: "B".to_string(),
                },
            ],
            ..Default::default()
        };
        model.options.ticks = 3.0;
        model.options.graticule = "polygon".to_string();
        let limits = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 10)
            .unwrap();

        let error = layout_radar_diagram_typed_with_resource_policy(&model, &json!({}), limits)
            .unwrap_err();

        let Error::ResourceLimitExceeded(error) = error else {
            panic!("expected resource limit error");
        };
        assert_eq!(error.limit, "max_layout_work_units");
        assert_eq!(error.actual, 11);
    }

    #[test]
    fn radar_unbounded_typed_tick_counts_are_rejected_without_rewriting_the_model() {
        for ticks in [u64::MAX as f64, f64::INFINITY] {
            let mut model = RadarDiagramModel::default();
            model.options.ticks = ticks;
            let meter =
                OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
            let result = layout_radar_diagram_typed_with_work_meter(&model, &json!({}), &meter);
            assert!(
                matches!(result, Err(Error::InvalidModel { message }) if message.contains("ticks"))
            );
            assert_eq!(meter.used(), 0);
            assert_eq!(model.options.ticks.to_bits(), ticks.to_bits());
        }
    }
}
