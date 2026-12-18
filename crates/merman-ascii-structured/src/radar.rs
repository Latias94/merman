use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::radar::RadarDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    crate::render_radar_model(model, options, &ctx.execution).map(RenderedPrimary::structured)
}

pub fn render_fallback(
    _model: &merman_model::families::radar::RadarDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    (ctx.legacy)()
}

use crate::Result;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::safe_text::{
    BudgetedTextDocument, BudgetedWrappedText, push_optional_document_field, push_wrapped_field,
};
use merman_model::OperationPhase;
use merman_model::families::radar::RadarDiagramModel;

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_radar_diagram(
    model: &RadarDiagramModel,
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

    document.push_wrapped_prefixed_line_with("", "  ", SUMMARY_WRAP_WIDTH, |line| {
        line.push_str("options showLegend=")?;
        line.push_str(if model.options.show_legend {
            "true"
        } else {
            "false"
        })?;
        line.push_str(" ticks=")?;
        write_f64(line, model.options.ticks)?;
        line.push_str(" min=")?;
        write_f64(line, model.options.min)?;
        if let Some(max) = model.options.max {
            line.push_str(" max=")?;
            write_f64(line, max)?;
        }
        push_wrapped_field(line, " ", "graticule", &model.options.graticule)
    })?;

    if !model.axes.is_empty() {
        document.push_line("axes")?;
        for axis in &model.axes {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| {
                    push_wrapped_field(line, "", "name", &axis.name)?;
                    push_wrapped_field(line, " ", "label", &axis.label)
                },
            )?;
        }
    }

    if !model.curves.is_empty() {
        document.push_line("curves")?;
        for curve in &model.curves {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            if !curve.entries.is_empty() {
                document
                    .resources_mut()
                    .charge_layout_work(curve.entries.len())?;
            }
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| {
                    push_wrapped_field(line, "", "name", &curve.name)?;
                    push_wrapped_field(line, " ", "label", &curve.label)?;
                    line.push_str(" entries=[")?;
                    for (index, &value) in curve.entries.iter().enumerate() {
                        execution.checkpoint(OperationPhase::Emit)?;
                        if index > 0 {
                            line.push_str(", ")?;
                        }
                        if let Some(axis) = model.axes.get(index) {
                            line.write_fmt(format_args!("bytes={} ", axis.name.len()))?;
                            line.push_quoted_text(&axis.name)?;
                            line.push_str("=")?;
                        } else {
                            line.write_fmt(format_args!("[{index}]="))?;
                        }
                        write_f64(line, value)?;
                    }
                    line.push_str("]")
                },
            )?;
        }
    }

    document.finish_with_execution(execution)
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
    use merman_model::families::radar::{RadarAxis, RadarCurve, RadarOptions};

    #[test]
    fn renders_options_axes_and_curves_with_extra_entries() {
        let model = RadarDiagramModel {
            title: Some("Skills".to_string()),
            acc_title: Some("AccT".to_string()),
            acc_descr: Some("AccD".to_string()),
            axes: vec![
                RadarAxis {
                    name: "a".to_string(),
                    label: "Alpha".to_string(),
                },
                RadarAxis {
                    name: "b".to_string(),
                    label: "Beta".to_string(),
                },
            ],
            curves: vec![RadarCurve {
                name: "c1".to_string(),
                label: "Series 1".to_string(),
                entries: vec![2.0, 5.5, 9.0],
            }],
            options: RadarOptions {
                show_legend: false,
                ticks: 4.0,
                max: Some(10.0),
                min: 1.0,
                graticule: "polygon".to_string(),
            },
        };
        let policy = AsciiResourcePolicy::default();
        let rendered = render_radar_diagram(
            &model,
            &AsciiRenderOptions::ascii(),
            AsciiExecution::for_test(&policy),
        )
        .unwrap();

        assert!(rendered.contains("title(bytes=6)=\"Skills\""), "{rendered}");
        assert!(
            rendered.contains("accTitle(bytes=4)=\"AccT\""),
            "{rendered}"
        );
        assert!(
            rendered.contains("accDescr(bytes=4)=\"AccD\""),
            "{rendered}"
        );
        assert!(rendered.contains("showLegend=false"), "{rendered}");
        assert!(rendered.contains("ticks=4"), "{rendered}");
        assert!(rendered.contains("min=1"), "{rendered}");
        assert!(rendered.contains("max=10"), "{rendered}");
        assert!(
            rendered.contains("graticule(bytes=7)=\"polygon\""),
            "{rendered}"
        );
        assert!(rendered.contains("name(bytes=1)=\"a\""), "{rendered}");
        assert!(rendered.contains("label(bytes=5)=\"Alpha\""), "{rendered}");
        assert!(rendered.contains("name(bytes=2)=\"c1\""), "{rendered}");
        assert!(
            rendered.contains("label(bytes=8)=\"Series 1\""),
            "{rendered}"
        );
        assert!(rendered.contains("\"a\"=2"), "{rendered}");
        assert!(rendered.contains("\"b\"=5.5"), "{rendered}");
        assert!(rendered.contains("[2]=9"), "{rendered}");
    }

    #[test]
    fn renders_default_options_and_non_finite_values() {
        let model = RadarDiagramModel {
            curves: vec![RadarCurve {
                name: "c".to_string(),
                label: "Edge".to_string(),
                entries: vec![f64::NAN, f64::INFINITY, f64::NEG_INFINITY],
            }],
            options: RadarOptions {
                ticks: f64::NAN,
                ..Default::default()
            },
            ..Default::default()
        };
        let policy = AsciiResourcePolicy::default();
        let rendered = render_radar_diagram(
            &model,
            &AsciiRenderOptions::ascii(),
            AsciiExecution::for_test(&policy),
        )
        .unwrap();

        assert!(rendered.contains("showLegend=true"), "{rendered}");
        assert!(rendered.contains("ticks=NaN"), "{rendered}");
        assert!(rendered.contains("min=0"), "{rendered}");
        assert!(
            rendered.contains("graticule(bytes=6)=\"circle\""),
            "{rendered}"
        );
        assert!(!rendered.contains("max="), "{rendered}");
        assert!(!rendered.contains("axes"), "{rendered}");
        assert!(rendered.contains("[0]=NaN"), "{rendered}");
        assert!(rendered.contains("[1]=Infinity"), "{rendered}");
        assert!(rendered.contains("[2]=-Infinity"), "{rendered}");
    }
}
