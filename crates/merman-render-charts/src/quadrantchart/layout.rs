use merman_model::families::quadrant_chart::{
    QuadrantChartDiagramModel, QuadrantChartPointModel, QuadrantChartStyles,
};
use merman_render_core::Result;
use merman_render_core::mermaid_style::resolve_explicit_css_absolute_font_size_px;

use crate::geometry_limits::{
    invalid_literal_length, nonnegative_svg_number, require_geometry, svg_number,
};

use super::model::{
    QuadrantChartAxisLabelData, QuadrantChartBorderLineData, QuadrantChartDiagramLayout,
    QuadrantChartPointData, QuadrantChartQuadrantData, QuadrantChartTextData,
};
use super::{QuadrantChartCssBinding, QuadrantChartLayoutSettings};

struct QuadrantChartPointBinding<'a> {
    radius: f64,
    fill: &'a str,
    stroke_color: &'a str,
    stroke_width: &'a str,
}

fn point_class_styles<'a>(
    model: &'a QuadrantChartDiagramModel,
    point: &QuadrantChartPointModel,
) -> Option<&'a QuadrantChartStyles> {
    point
        .class_name
        .as_deref()
        .and_then(|class_name| model.classes.get(class_name))
}

fn point_source_fill<'a>(
    point: &'a QuadrantChartPointModel,
    class_styles: Option<&'a QuadrantChartStyles>,
) -> Option<&'a str> {
    point
        .styles
        .color
        .as_deref()
        .or_else(|| class_styles.and_then(|class_style| class_style.color.as_deref()))
}

fn scale_linear(domain: (f64, f64), range: (f64, f64), v: f64) -> f64 {
    let (d0, d1) = domain;
    let (r0, r1) = range;
    if d1 == d0 {
        return r0;
    }
    let t = (v - d0) / (d1 - d0);
    r0 * (1.0 - t) + r1 * t
}

fn point_binding<'a>(
    point: &'a QuadrantChartPointModel,
    class_styles: Option<&'a QuadrantChartStyles>,
    default_radius: f64,
    point_ink: &'a str,
) -> QuadrantChartPointBinding<'a> {
    QuadrantChartPointBinding {
        radius: point
            .styles
            .radius
            .or_else(|| class_styles.and_then(|style| style.radius))
            .unwrap_or(default_radius),
        fill: point_source_fill(point, class_styles).unwrap_or(point_ink),
        stroke_color: point
            .styles
            .stroke_color
            .as_deref()
            .or_else(|| class_styles.and_then(|style| style.stroke_color.as_deref()))
            .unwrap_or(point_ink),
        stroke_width: point
            .styles
            .stroke_width
            .as_deref()
            .or_else(|| class_styles.and_then(|style| style.stroke_width.as_deref()))
            .unwrap_or("0px"),
    }
}

/// Builds Quadrant Chart geometry from resolved settings and paints.
///
/// An absent or empty native ink palette uses the resolved Mermaid point fill.
pub fn layout_quadrantchart_diagram_typed(
    model: &QuadrantChartDiagramModel,
    diagram_title: Option<&str>,
    cfg: &QuadrantChartLayoutSettings,
    theme: &QuadrantChartCssBinding,
    native_point_inks: Option<&[String]>,
) -> Result<QuadrantChartDiagramLayout> {
    layout_quadrantchart_diagram_measured(model, diagram_title, cfg, theme, native_point_inks, None)
}

type LabelMeasureFn<'a> = &'a dyn Fn(&str, f64, bool) -> (f64, f64);

pub(super) fn layout_quadrantchart_diagram_measured(
    model: &QuadrantChartDiagramModel,
    diagram_title: Option<&str>,
    cfg: &QuadrantChartLayoutSettings,
    theme: &QuadrantChartCssBinding,
    native_point_inks: Option<&[String]>,
    measure: Option<LabelMeasureFn<'_>>,
) -> Result<QuadrantChartDiagramLayout> {
    cfg.validate()?;
    let title_text = model
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .or_else(|| {
            diagram_title
                .map(str::trim)
                .filter(|title| !title.is_empty())
        })
        .unwrap_or("");
    let show_title = !title_text.is_empty();

    let show_x_axis = !model.axes.x_axis_left_text.trim().is_empty()
        || !model.axes.x_axis_right_text.trim().is_empty();
    let show_y_axis = !model.axes.y_axis_top_text.trim().is_empty()
        || !model.axes.y_axis_bottom_text.trim().is_empty();

    let x_axis_position = if model.points.is_empty() {
        cfg.x_axis_position.as_str()
    } else {
        "bottom"
    };

    let dimensions = |text: &str, size: f64, title: bool| {
        if text.trim().is_empty() {
            (0.0, size)
        } else {
            measure.map_or((0.0, size), |measure| {
                let (width, height) = measure(text, size, title);
                (width, height.max(size))
            })
        }
    };
    let axis_dimensions = |labels: [&str; 2], size: f64| {
        labels
            .into_iter()
            .map(|text| dimensions(text, size, false))
            .fold((0.0_f64, size), |(width, height), (w, h)| {
                (width.max(w), height.max(h))
            })
    };
    let (x_label_width, x_label_height) = axis_dimensions(
        [&model.axes.x_axis_left_text, &model.axes.x_axis_right_text],
        cfg.x_axis_label_font_size,
    );
    let (y_label_width, y_label_height) = axis_dimensions(
        [&model.axes.y_axis_bottom_text, &model.axes.y_axis_top_text],
        cfg.y_axis_label_font_size,
    );
    let (title_width, title_height) = dimensions(title_text, cfg.title_font_size, true);
    let x_axis_space_calc = cfg.x_axis_label_padding * 2.0 + x_label_height;
    let x_axis_space_top = if x_axis_position == "top" && show_x_axis {
        x_axis_space_calc
    } else {
        0.0
    };
    let x_axis_space_bottom = if x_axis_position == "bottom" && show_x_axis {
        x_axis_space_calc
    } else {
        0.0
    };

    let y_axis_space_calc = cfg.y_axis_label_padding * 2.0 + y_label_height;
    let y_axis_space_left = if cfg.y_axis_position == "left" && show_y_axis {
        y_axis_space_calc
    } else {
        0.0
    };
    let y_axis_space_right = if cfg.y_axis_position == "right" && show_y_axis {
        y_axis_space_calc
    } else {
        0.0
    };

    let title_space_top = if show_title {
        title_height + cfg.title_padding * 2.0
    } else {
        0.0
    };

    let quadrant_left = cfg.quadrant_padding + y_axis_space_left;
    let quadrant_top = cfg.quadrant_padding + x_axis_space_top + title_space_top;
    let plot_min = (2.0 * cfg.quadrant_label_font_size)
        .max(cfg.quadrant_external_border_stroke_width + 1.0)
        .max(2.0);
    let chart_width = cfg
        .chart_width
        .max(
            cfg.quadrant_padding * 2.0
                + y_axis_space_left
                + y_axis_space_right
                + plot_min.max(x_label_width * 2.0),
        )
        .max(if show_title && measure.is_some() {
            title_width + 2.0 * cfg.title_padding
        } else {
            0.0
        });
    let chart_height = cfg.chart_height.max(
        cfg.quadrant_padding * 2.0
            + x_axis_space_top
            + x_axis_space_bottom
            + title_space_top
            + plot_min.max(y_label_width * 2.0),
    );
    let quadrant_width =
        chart_width - cfg.quadrant_padding * 2.0 - y_axis_space_left - y_axis_space_right;
    let quadrant_height = chart_height
        - cfg.quadrant_padding * 2.0
        - x_axis_space_top
        - x_axis_space_bottom
        - title_space_top;
    require_geometry(
        [chart_width, chart_height]
            .into_iter()
            .all(nonnegative_svg_number)
            && quadrant_width > 0.0
            && quadrant_height > 0.0
            && quadrant_width >= cfg.quadrant_external_border_stroke_width
            && quadrant_height >= cfg.quadrant_external_border_stroke_width,
        "Quadrant Chart plot bounds",
    )?;
    let quadrant_half_width = quadrant_width / 2.0;
    let quadrant_half_height = quadrant_height / 2.0;

    let mut quadrants: Vec<QuadrantChartQuadrantData> = vec![
        QuadrantChartQuadrantData {
            x: quadrant_left + quadrant_half_width,
            y: quadrant_top,
            width: quadrant_half_width,
            height: quadrant_half_height,
            fill: theme.quadrant1_fill.clone(),
            text: QuadrantChartTextData {
                text: model.quadrants.quadrant1_text.clone(),
                fill: theme.quadrant1_text_fill.clone(),
                x: 0.0,
                y: 0.0,
                font_size: cfg.quadrant_label_font_size,
                vertical_pos: "center".to_string(),
                horizontal_pos: "middle".to_string(),
                rotation: 0.0,
            },
        },
        QuadrantChartQuadrantData {
            x: quadrant_left,
            y: quadrant_top,
            width: quadrant_half_width,
            height: quadrant_half_height,
            fill: theme.quadrant2_fill.clone(),
            text: QuadrantChartTextData {
                text: model.quadrants.quadrant2_text.clone(),
                fill: theme.quadrant2_text_fill.clone(),
                x: 0.0,
                y: 0.0,
                font_size: cfg.quadrant_label_font_size,
                vertical_pos: "center".to_string(),
                horizontal_pos: "middle".to_string(),
                rotation: 0.0,
            },
        },
        QuadrantChartQuadrantData {
            x: quadrant_left,
            y: quadrant_top + quadrant_half_height,
            width: quadrant_half_width,
            height: quadrant_half_height,
            fill: theme.quadrant3_fill.clone(),
            text: QuadrantChartTextData {
                text: model.quadrants.quadrant3_text.clone(),
                fill: theme.quadrant3_text_fill.clone(),
                x: 0.0,
                y: 0.0,
                font_size: cfg.quadrant_label_font_size,
                vertical_pos: "center".to_string(),
                horizontal_pos: "middle".to_string(),
                rotation: 0.0,
            },
        },
        QuadrantChartQuadrantData {
            x: quadrant_left + quadrant_half_width,
            y: quadrant_top + quadrant_half_height,
            width: quadrant_half_width,
            height: quadrant_half_height,
            fill: theme.quadrant4_fill.clone(),
            text: QuadrantChartTextData {
                text: model.quadrants.quadrant4_text.clone(),
                fill: theme.quadrant4_text_fill.clone(),
                x: 0.0,
                y: 0.0,
                font_size: cfg.quadrant_label_font_size,
                vertical_pos: "center".to_string(),
                horizontal_pos: "middle".to_string(),
                rotation: 0.0,
            },
        },
    ];
    for q in &mut quadrants {
        q.text.x = q.x + q.width / 2.0;
        if model.points.is_empty() {
            q.text.y = q.y + q.height / 2.0;
            q.text.horizontal_pos = "middle".to_string();
        } else {
            q.text.y = q.y + cfg.quadrant_text_top_padding;
            q.text.horizontal_pos = "top".to_string();
        }
    }

    let draw_x_axis_labels_in_middle = !model.axes.x_axis_right_text.trim().is_empty();
    let draw_y_axis_labels_in_middle = !model.axes.y_axis_top_text.trim().is_empty();

    let mut axis_labels: Vec<QuadrantChartAxisLabelData> = Vec::new();
    if !model.axes.x_axis_left_text.trim().is_empty() && show_x_axis {
        axis_labels.push(QuadrantChartAxisLabelData {
            text: model.axes.x_axis_left_text.clone(),
            fill: theme.quadrant_x_axis_text_fill.clone(),
            x: quadrant_left
                + if draw_x_axis_labels_in_middle {
                    quadrant_half_width / 2.0
                } else {
                    0.0
                },
            y: if x_axis_position == "top" {
                cfg.x_axis_label_padding + title_space_top
            } else {
                cfg.x_axis_label_padding + quadrant_top + quadrant_height + cfg.quadrant_padding
            },
            font_size: cfg.x_axis_label_font_size,
            vertical_pos: if draw_x_axis_labels_in_middle {
                "center".to_string()
            } else {
                "left".to_string()
            },
            horizontal_pos: "top".to_string(),
            rotation: 0.0,
        });
    }
    if !model.axes.x_axis_right_text.trim().is_empty() && show_x_axis {
        axis_labels.push(QuadrantChartAxisLabelData {
            text: model.axes.x_axis_right_text.clone(),
            fill: theme.quadrant_x_axis_text_fill.clone(),
            x: quadrant_left
                + quadrant_half_width
                + if draw_x_axis_labels_in_middle {
                    quadrant_half_width / 2.0
                } else {
                    0.0
                },
            y: if x_axis_position == "top" {
                cfg.x_axis_label_padding + title_space_top
            } else {
                cfg.x_axis_label_padding + quadrant_top + quadrant_height + cfg.quadrant_padding
            },
            font_size: cfg.x_axis_label_font_size,
            vertical_pos: if draw_x_axis_labels_in_middle {
                "center".to_string()
            } else {
                "left".to_string()
            },
            horizontal_pos: "top".to_string(),
            rotation: 0.0,
        });
    }
    let x_axis_label_count = axis_labels.len();
    if !model.axes.y_axis_bottom_text.trim().is_empty() && show_y_axis {
        axis_labels.push(QuadrantChartAxisLabelData {
            text: model.axes.y_axis_bottom_text.clone(),
            fill: theme.quadrant_y_axis_text_fill.clone(),
            x: if cfg.y_axis_position == "left" {
                cfg.y_axis_label_padding
            } else {
                cfg.y_axis_label_padding + quadrant_left + quadrant_width + cfg.quadrant_padding
            },
            y: quadrant_top + quadrant_height
                - if draw_y_axis_labels_in_middle {
                    quadrant_half_height / 2.0
                } else {
                    0.0
                },
            font_size: cfg.y_axis_label_font_size,
            vertical_pos: if draw_y_axis_labels_in_middle {
                "center".to_string()
            } else {
                "left".to_string()
            },
            horizontal_pos: "top".to_string(),
            rotation: -90.0,
        });
    }
    if !model.axes.y_axis_top_text.trim().is_empty() && show_y_axis {
        axis_labels.push(QuadrantChartAxisLabelData {
            text: model.axes.y_axis_top_text.clone(),
            fill: theme.quadrant_y_axis_text_fill.clone(),
            x: if cfg.y_axis_position == "left" {
                cfg.y_axis_label_padding
            } else {
                cfg.y_axis_label_padding + quadrant_left + quadrant_width + cfg.quadrant_padding
            },
            y: quadrant_top + quadrant_half_height
                - if draw_y_axis_labels_in_middle {
                    quadrant_half_height / 2.0
                } else {
                    0.0
                },
            font_size: cfg.y_axis_label_font_size,
            vertical_pos: if draw_y_axis_labels_in_middle {
                "center".to_string()
            } else {
                "left".to_string()
            },
            horizontal_pos: "top".to_string(),
            rotation: -90.0,
        });
    }

    let half_external_border_width = cfg.quadrant_external_border_stroke_width / 2.0;
    let border_lines = vec![
        QuadrantChartBorderLineData {
            stroke_fill: theme.quadrant_external_border_stroke_fill.clone(),
            stroke_width: cfg.quadrant_external_border_stroke_width,
            x1: quadrant_left - half_external_border_width,
            y1: quadrant_top,
            x2: quadrant_left + quadrant_width + half_external_border_width,
            y2: quadrant_top,
        },
        QuadrantChartBorderLineData {
            stroke_fill: theme.quadrant_external_border_stroke_fill.clone(),
            stroke_width: cfg.quadrant_external_border_stroke_width,
            x1: quadrant_left + quadrant_width,
            y1: quadrant_top + half_external_border_width,
            x2: quadrant_left + quadrant_width,
            y2: quadrant_top + quadrant_height - half_external_border_width,
        },
        QuadrantChartBorderLineData {
            stroke_fill: theme.quadrant_external_border_stroke_fill.clone(),
            stroke_width: cfg.quadrant_external_border_stroke_width,
            x1: quadrant_left - half_external_border_width,
            y1: quadrant_top + quadrant_height,
            x2: quadrant_left + quadrant_width + half_external_border_width,
            y2: quadrant_top + quadrant_height,
        },
        QuadrantChartBorderLineData {
            stroke_fill: theme.quadrant_external_border_stroke_fill.clone(),
            stroke_width: cfg.quadrant_external_border_stroke_width,
            x1: quadrant_left,
            y1: quadrant_top + half_external_border_width,
            x2: quadrant_left,
            y2: quadrant_top + quadrant_height - half_external_border_width,
        },
        QuadrantChartBorderLineData {
            stroke_fill: theme.quadrant_internal_border_stroke_fill.clone(),
            stroke_width: cfg.quadrant_internal_border_stroke_width,
            x1: quadrant_left + quadrant_half_width,
            y1: quadrant_top + half_external_border_width,
            x2: quadrant_left + quadrant_half_width,
            y2: quadrant_top + quadrant_height - half_external_border_width,
        },
        QuadrantChartBorderLineData {
            stroke_fill: theme.quadrant_internal_border_stroke_fill.clone(),
            stroke_width: cfg.quadrant_internal_border_stroke_width,
            x1: quadrant_left + half_external_border_width,
            y1: quadrant_top + quadrant_half_height,
            x2: quadrant_left + quadrant_width - half_external_border_width,
            y2: quadrant_top + quadrant_half_height,
        },
    ];

    let native_point_inks = native_point_inks.filter(|inks| !inks.is_empty());
    let mut points: Vec<QuadrantChartPointData> = Vec::new();
    let mut painted_height = chart_height;
    for (point_index, p) in model.points.iter().enumerate() {
        let class_styles = point_class_styles(model, p);
        let point_ink = native_point_inks.map_or(theme.quadrant_point_fill.as_str(), |inks| {
            &inks[point_index % inks.len()]
        });
        let binding = point_binding(p, class_styles, cfg.point_radius, point_ink);
        require_geometry(
            nonnegative_svg_number(binding.radius) || binding.radius == f64::INFINITY,
            "Quadrant Chart point radius",
        )?;
        require_geometry(
            !invalid_literal_length(binding.stroke_width),
            "Quadrant Chart point stroke width",
        )?;
        let half_stroke = resolve_explicit_css_absolute_font_size_px(binding.stroke_width)
            .or_else(|| binding.stroke_width.trim().parse::<f64>().ok())
            .unwrap_or_default()
            / 2.0;
        let extent = if binding.radius.is_finite() {
            binding.radius + half_stroke
        } else {
            half_stroke
        };

        let x = scale_linear(
            (0.0, 1.0),
            (quadrant_left, quadrant_width + quadrant_left),
            p.x,
        );
        let y = scale_linear(
            (0.0, 1.0),
            (quadrant_height + quadrant_top, quadrant_top),
            p.y,
        );
        let (_, label_height) = dimensions(&p.text, cfg.point_label_font_size, false);
        let (label_y, label_baseline) =
            if cfg.point_labels_follow_radius && y.is_finite() && binding.radius.is_finite() {
                let offset = extent + cfg.point_text_padding;
                let below = y + offset;
                let above = y - offset;
                if below + label_height > chart_height - x_axis_space_bottom
                    && above >= quadrant_top + label_height
                {
                    (above, "bottom")
                } else {
                    painted_height = painted_height.max(below + label_height + x_axis_space_bottom);
                    (below, "top")
                }
            } else {
                let below = y + cfg.point_text_padding;
                if measure.is_some() && below.is_finite() {
                    painted_height = painted_height.max(below + label_height + x_axis_space_bottom);
                }
                (below, "top")
            };
        require_geometry(
            (!p.x.is_finite()
                || x.is_nan()
                || [x - extent, x + extent].into_iter().all(svg_number))
                && (!p.y.is_finite()
                    || y.is_nan()
                    || [y - extent, y + extent, label_y]
                        .into_iter()
                        .all(svg_number)),
            "Quadrant Chart point position",
        )?;
        points.push(QuadrantChartPointData {
            x,
            y,
            fill: binding.fill.to_owned(),
            radius: binding.radius,
            stroke_color: binding.stroke_color.to_owned(),
            stroke_width: binding.stroke_width.to_owned(),
            text: QuadrantChartTextData {
                text: p.text.clone(),
                fill: theme.quadrant_point_text_fill.clone(),
                x,
                y: label_y,
                font_size: cfg.point_label_font_size,
                vertical_pos: "center".to_string(),
                horizontal_pos: label_baseline.to_string(),
                rotation: 0.0,
            },
        });
    }
    if x_axis_space_bottom > 0.0 && painted_height > chart_height {
        for label in &mut axis_labels[..x_axis_label_count] {
            label.y += painted_height - chart_height;
        }
    }
    require_geometry(
        nonnegative_svg_number(painted_height)
            && axis_labels
                .iter()
                .all(|label| svg_number(label.x) && svg_number(label.y))
            && quadrants
                .iter()
                .all(|quadrant| svg_number(quadrant.text.x) && svg_number(quadrant.text.y))
            && border_lines.iter().all(|line| {
                [line.x1, line.y1, line.x2, line.y2]
                    .into_iter()
                    .all(svg_number)
            }),
        "Quadrant Chart label and border positions",
    )?;

    let title = if show_title {
        Some(QuadrantChartTextData {
            text: title_text.to_string(),
            fill: theme.quadrant_title_fill.clone(),
            font_size: cfg.title_font_size,
            horizontal_pos: "top".to_string(),
            vertical_pos: "center".to_string(),
            rotation: 0.0,
            y: cfg.title_padding,
            x: chart_width / 2.0,
        })
    } else {
        None
    };

    Ok(QuadrantChartDiagramLayout {
        width: chart_width,
        height: painted_height,
        title,
        quadrants,
        border_lines,
        points,
        axis_labels,
    })
}

impl QuadrantChartDiagramLayout {
    pub(super) fn viewport_y_extents(&self) -> (f64, f64) {
        let height = self.height.max(1.0);
        let mut min_y: f64 = 0.0;
        let mut max_y = height;
        for point in &self.points {
            let label = &point.text;
            if label.text.is_empty() || !label.x.is_finite() || !label.y.is_finite() {
                continue;
            }
            if label.y < 0.0 {
                let ascent = if label.horizontal_pos == "bottom" {
                    label.font_size
                } else {
                    0.0
                };
                min_y = min_y.min(label.y - ascent);
            } else if label.y > height {
                let descent = if label.horizontal_pos == "top" {
                    label.font_size
                } else {
                    0.0
                };
                max_y = max_y.max(label.y + descent);
            }
        }
        (min_y, max_y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::families::quadrant_chart::{
        QuadrantChartAxesModel, QuadrantChartQuadrantsModel,
    };
    use merman_render_core::Error;
    use serde_json::json;

    fn chart_point() -> QuadrantChartDiagramModel {
        QuadrantChartDiagramModel {
            title: None,
            acc_title: None,
            acc_descr: None,
            quadrants: QuadrantChartQuadrantsModel {
                quadrant1_text: String::new(),
                quadrant2_text: String::new(),
                quadrant3_text: String::new(),
                quadrant4_text: String::new(),
            },
            axes: QuadrantChartAxesModel {
                x_axis_left_text: String::new(),
                x_axis_right_text: String::new(),
                y_axis_top_text: String::new(),
                y_axis_bottom_text: String::new(),
            },
            points: vec![QuadrantChartPointModel {
                text: "Point".into(),
                x: 0.5,
                y: 0.5,
                class_name: Some("pointClass".into()),
                styles: QuadrantChartStyles::default(),
            }],
            classes: Default::default(),
        }
    }

    #[test]
    fn quadrantchart_point_text_padding_is_signed_and_checks_the_resulting_position() {
        let model = chart_point();
        let config = json!({ "quadrantChart": { "pointTextPadding": -12 } });
        let mut settings = QuadrantChartLayoutSettings::from_effective_config(&config);
        let theme = QuadrantChartCssBinding::resolve(&config);
        for follow_radius in [false, true] {
            settings.point_labels_follow_radius = follow_radius;
            let layout =
                layout_quadrantchart_diagram_typed(&model, None, &settings, &theme, None).unwrap();
            let point = &layout.points[0];
            let radius = if follow_radius { point.radius } else { 0.0 };
            assert_eq!(point.text.y, point.y + (radius - 12.0));
        }
        for padding in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            settings.point_text_padding = padding;
            let error = layout_quadrantchart_diagram_typed(&model, None, &settings, &theme, None)
                .unwrap_err();
            assert!(error.to_string().contains("pointTextPadding"));
        }
        settings.point_text_padding = -1e39;
        let error =
            layout_quadrantchart_diagram_typed(&model, None, &settings, &theme, None).unwrap_err();
        assert!(error.to_string().contains("point position"));
    }

    #[test]
    fn quadrantchart_preserves_interpolated_nan_and_resolves_radius_before_validation() {
        let mut model = chart_point();
        model.points[0].x = 1e308;
        model.points[0].styles.radius = Some(5.0);
        model.classes.insert(
            "pointClass".into(),
            QuadrantChartStyles {
                radius: Some(6.0),
                ..Default::default()
            },
        );
        let config = json!({"quadrantChart": {"pointRadius": 1e39}});
        let settings = QuadrantChartLayoutSettings::from_effective_config(&config);
        let theme = QuadrantChartCssBinding::resolve(&config);
        let layout = layout_quadrantchart_diagram_typed(&model, None, &settings, &theme, None)
            .expect("point radius overrides the class and the unused config default");
        assert!(layout.points[0].x.is_nan());
        assert!(layout.points[0].text.x.is_nan());
        assert_eq!(layout.points[0].radius, 5.0);

        model.points[0].styles.radius = None;
        let layout = layout_quadrantchart_diagram_typed(&model, None, &settings, &theme, None)
            .expect("class radius overrides the unused config default");
        assert_eq!(layout.points[0].radius, 6.0);

        model.classes.clear();
        let result = layout_quadrantchart_diagram_typed(&model, None, &settings, &theme, None);
        assert!(
            matches!(result, Err(Error::InvalidModel { message }) if message.contains("point radius"))
        );
    }

    #[test]
    fn quadrantchart_checks_stroke_in_the_point_extent() {
        let mut model = chart_point();
        model.points[0].styles.radius = Some(3e38);
        let config = json!({});
        let settings = QuadrantChartLayoutSettings::from_effective_config(&config);
        let theme = QuadrantChartCssBinding::resolve(&config);
        assert!(layout_quadrantchart_diagram_typed(&model, None, &settings, &theme, None).is_ok());
        model.points[0].styles.stroke_width = Some("1e38px".into());
        let result = layout_quadrantchart_diagram_typed(&model, None, &settings, &theme, None);
        assert!(
            matches!(result, Err(Error::InvalidModel { message }) if message.contains("point position"))
        );
    }
}
