use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::quadrant_chart::QuadrantChartDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    crate::render_quadrant_chart_model(model, options, &ctx.execution)
        .map(RenderedPrimary::structured)
}

pub fn render_fallback(
    _model: &merman_model::families::quadrant_chart::QuadrantChartDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    (ctx.legacy)()
}

use crate::Result;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::safe_text::{
    BudgetedTextDocument, BudgetedWrappedText, push_document_field, push_line_field,
    push_optional_document_field, push_wrapped_field,
};
use merman_model::OperationPhase;
use merman_model::families::quadrant_chart::{QuadrantChartDiagramModel, QuadrantChartStyles};

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_quadrant_chart_diagram(
    model: &QuadrantChartDiagramModel,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let layout_resources = execution.new_resource_context(OperationPhase::Layout);
    let mut document = BudgetedTextDocument::from_resources(layout_resources, options);
    execution.checkpoint(OperationPhase::Layout)?;
    execution.rebind_resource_context(document.resources_mut(), OperationPhase::Emit);

    push_optional_document_field(&mut document, "title", model.title.as_deref())?;
    push_optional_document_field(&mut document, "accTitle", model.acc_title.as_deref())?;
    push_optional_document_field(&mut document, "accDescr", model.acc_descr.as_deref())?;

    document.push_line_with(|line| {
        line.push_str("xAxis")?;
        push_line_field(line, " ", "left", &model.axes.x_axis_left_text)?;
        push_line_field(line, " ", "right", &model.axes.x_axis_right_text)
    })?;
    document.push_line_with(|line| {
        line.push_str("yAxis")?;
        push_line_field(line, " ", "bottom", &model.axes.y_axis_bottom_text)?;
        push_line_field(line, " ", "top", &model.axes.y_axis_top_text)
    })?;

    push_document_field(&mut document, "quadrant1", &model.quadrants.quadrant1_text)?;
    push_document_field(&mut document, "quadrant2", &model.quadrants.quadrant2_text)?;
    push_document_field(&mut document, "quadrant3", &model.quadrants.quadrant3_text)?;
    push_document_field(&mut document, "quadrant4", &model.quadrants.quadrant4_text)?;

    if !model.points.is_empty() {
        document.push_line("points")?;
        for point in &model.points {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| {
                    push_wrapped_field(line, "", "text", &point.text)?;
                    line.push_str(" x=")?;
                    write_f64(line, point.x)?;
                    line.push_str(" y=")?;
                    write_f64(line, point.y)?;
                    if let Some(quadrant) = classify_quadrant(point.x, point.y) {
                        line.push_str(" quadrant=")?;
                        line.push_str(quadrant)?;
                    }
                    if let Some(class_name) = point.class_name.as_deref() {
                        push_wrapped_field(line, " ", "className", class_name)?;
                    }
                    push_styles(line, &point.styles)
                },
            )?;
        }
    }

    if !model.classes.is_empty() {
        document.push_line("classes")?;
        for (name, styles) in &model.classes {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| {
                    push_wrapped_field(line, "", "name", name)?;
                    push_styles(line, styles)
                },
            )?;
        }
    }

    document.finish_with_execution(execution)
}

fn classify_quadrant(x: f64, y: f64) -> Option<&'static str> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some(match (x >= 0.5, y >= 0.5) {
        (true, true) => "Q1",
        (false, true) => "Q2",
        (false, false) => "Q3",
        (true, false) => "Q4",
    })
}

fn push_styles(line: &mut BudgetedWrappedText<'_>, styles: &QuadrantChartStyles) -> Result<()> {
    if let Some(radius) = styles.radius {
        line.push_str(" radius=")?;
        write_f64(line, radius)?;
    }
    if let Some(color) = styles.color.as_deref() {
        push_wrapped_field(line, " ", "color", color)?;
    }
    if let Some(stroke_color) = styles.stroke_color.as_deref() {
        push_wrapped_field(line, " ", "strokeColor", stroke_color)?;
    }
    if let Some(stroke_width) = styles.stroke_width.as_deref() {
        push_wrapped_field(line, " ", "strokeWidth", stroke_width)?;
    }
    Ok(())
}

fn write_f64(line: &mut BudgetedWrappedText<'_>, value: f64) -> Result<()> {
    if value.is_nan() {
        line.push_str("NaN")
    } else if value.is_infinite() {
        line.push_str(if value.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        })
    } else {
        line.write_fmt(format_args!("{value}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::AsciiResourcePolicy;
    use merman_model::families::quadrant_chart::{
        QuadrantChartAxesModel, QuadrantChartPointModel, QuadrantChartQuadrantsModel,
    };
    use std::collections::BTreeMap;

    #[test]
    fn renders_axes_quadrants_points_and_classes() {
        let mut classes = BTreeMap::new();
        classes.insert(
            "vip".to_string(),
            QuadrantChartStyles {
                radius: Some(6.0),
                color: Some("#111".to_string()),
                ..Default::default()
            },
        );
        let model = QuadrantChartDiagramModel {
            title: Some("Road".to_string()),
            acc_title: Some("AccT".to_string()),
            acc_descr: Some("AccD".to_string()),
            axes: QuadrantChartAxesModel {
                x_axis_left_text: "Low".to_string(),
                x_axis_right_text: "High".to_string(),
                y_axis_bottom_text: "Small".to_string(),
                y_axis_top_text: "Large".to_string(),
            },
            quadrants: QuadrantChartQuadrantsModel {
                quadrant1_text: "Do".to_string(),
                quadrant2_text: "Plan".to_string(),
                quadrant3_text: "Drop".to_string(),
                quadrant4_text: "Delegate".to_string(),
            },
            points: vec![
                QuadrantChartPointModel {
                    text: "Alpha".to_string(),
                    x: 0.5,
                    y: 0.5,
                    class_name: Some("vip".to_string()),
                    styles: QuadrantChartStyles {
                        radius: Some(8.0),
                        color: Some("#ff0000".to_string()),
                        stroke_color: Some("#000000".to_string()),
                        stroke_width: Some("2px".to_string()),
                    },
                },
                QuadrantChartPointModel {
                    text: "Beta".to_string(),
                    x: 0.2,
                    y: 0.8,
                    class_name: None,
                    styles: QuadrantChartStyles::default(),
                },
                QuadrantChartPointModel {
                    text: "Gamma".to_string(),
                    x: 0.1,
                    y: 0.1,
                    class_name: None,
                    styles: QuadrantChartStyles::default(),
                },
                QuadrantChartPointModel {
                    text: "Delta".to_string(),
                    x: 0.9,
                    y: 0.2,
                    class_name: None,
                    styles: QuadrantChartStyles::default(),
                },
            ],
            classes,
        };
        let policy = AsciiResourcePolicy::default();
        let rendered = render_quadrant_chart_diagram(
            &model,
            &AsciiRenderOptions::ascii(),
            AsciiExecution::for_test(&policy),
        )
        .unwrap();

        assert!(rendered.contains("title(bytes=4)=\"Road\""), "{rendered}");
        assert!(
            rendered.contains("accTitle(bytes=4)=\"AccT\""),
            "{rendered}"
        );
        assert!(
            rendered.contains("accDescr(bytes=4)=\"AccD\""),
            "{rendered}"
        );
        assert!(
            rendered.contains("xAxis left(bytes=3)=\"Low\" right(bytes=4)=\"High\""),
            "{rendered}"
        );
        assert!(
            rendered.contains("yAxis bottom(bytes=5)=\"Small\" top(bytes=5)=\"Large\""),
            "{rendered}"
        );
        assert!(rendered.contains("quadrant1(bytes=2)=\"Do\""), "{rendered}");
        assert!(
            rendered.contains("quadrant2(bytes=4)=\"Plan\""),
            "{rendered}"
        );
        assert!(
            rendered.contains("quadrant3(bytes=4)=\"Drop\""),
            "{rendered}"
        );
        assert!(
            rendered.contains("quadrant4(bytes=8)=\"Delegate\""),
            "{rendered}"
        );
        assert!(rendered.contains("quadrant=Q1"), "{rendered}");
        assert!(rendered.contains("quadrant=Q2"), "{rendered}");
        assert!(rendered.contains("quadrant=Q3"), "{rendered}");
        assert!(rendered.contains("quadrant=Q4"), "{rendered}");
        assert!(
            rendered.contains("className(bytes=3)=\"vip\""),
            "{rendered}"
        );
        assert!(rendered.contains("radius=8"), "{rendered}");
        assert!(
            rendered.contains("color(bytes=7)=\"#ff0000\""),
            "{rendered}"
        );
        assert!(
            rendered.contains("strokeColor(bytes=7)=\"#000000\""),
            "{rendered}"
        );
        assert!(
            rendered.contains("strokeWidth(bytes=3)=\"2px\""),
            "{rendered}"
        );
        assert!(rendered.contains("\nclasses\n"), "{rendered}");
        assert!(rendered.contains("name(bytes=3)=\"vip\""), "{rendered}");
        assert!(rendered.contains("radius=6"), "{rendered}");
        assert!(rendered.contains("color(bytes=4)=\"#111\""), "{rendered}");
    }

    #[test]
    fn omits_quadrant_for_non_finite_points_and_escapes_text() {
        let model = QuadrantChartDiagramModel {
            title: None,
            acc_title: None,
            acc_descr: None,
            axes: QuadrantChartAxesModel {
                x_axis_left_text: String::new(),
                x_axis_right_text: String::new(),
                y_axis_bottom_text: String::new(),
                y_axis_top_text: String::new(),
            },
            quadrants: QuadrantChartQuadrantsModel {
                quadrant1_text: String::new(),
                quadrant2_text: String::new(),
                quadrant3_text: String::new(),
                quadrant4_text: String::new(),
            },
            points: vec![
                QuadrantChartPointModel {
                    text: "bad\x1b[31m".to_string(),
                    x: f64::NAN,
                    y: f64::INFINITY,
                    class_name: None,
                    styles: QuadrantChartStyles::default(),
                },
                QuadrantChartPointModel {
                    text: "neg".to_string(),
                    x: f64::NEG_INFINITY,
                    y: 0.5,
                    class_name: None,
                    styles: QuadrantChartStyles::default(),
                },
            ],
            classes: BTreeMap::new(),
        };
        let policy = AsciiResourcePolicy::default();
        let rendered = render_quadrant_chart_diagram(
            &model,
            &AsciiRenderOptions::ascii(),
            AsciiExecution::for_test(&policy),
        )
        .unwrap();

        assert!(rendered.contains("x=NaN"), "{rendered}");
        assert!(rendered.contains("y=Infinity"), "{rendered}");
        assert!(rendered.contains("x=-Infinity"), "{rendered}");
        assert!(!rendered.contains("quadrant="), "{rendered}");
        assert!(!rendered.contains("classes"), "{rendered}");
        assert!(!rendered.contains('\x1b'), "{rendered:?}");
    }
}
