use super::{
    AsciiColorRole as Role, ChartChars, ChartDocument, ResourceContext, Result, TerminalChartPlan,
    XyChartView, format_data_number,
};
use crate::xychart::plot::TerminalDisclosurePlan;

pub(super) enum TitleOwner {
    Chart,
    XAxis,
    YAxis,
}
pub(super) fn push_title_display_line(
    out: &mut ChartDocument<'_>,
    owner: TitleOwner,
    value: &str,
) -> Result<()> {
    let mut line = out.line();
    let role = match owner {
        TitleOwner::Chart => Role::Title,
        _ => Role::ChartAxis,
    };
    out.write_text(&mut line, value, role)?;
    out.push(line)
}
pub(super) fn disclosure_row_count(
    _model: &XyChartView<'_>,
    plan: &TerminalChartPlan<'_>,
    _chars: ChartChars,
    disclosure: TerminalDisclosurePlan,
    resources: &ResourceContext,
) -> Result<usize> {
    resources.checked_grid_add(
        usize::from(disclosure.band_domain),
        if disclosure.values {
            plan.series.len()
        } else {
            0
        },
    )
}
pub(super) fn push_value_disclosure_lines(
    out: &mut ChartDocument<'_>,
    model: &XyChartView<'_>,
    plan: &TerminalChartPlan<'_>,
    chars: ChartChars,
    disclosure: TerminalDisclosurePlan,
) -> Result<()> {
    if disclosure.band_domain {
        let mut line = out.line();
        for (index, name) in plan.category_labels.iter().enumerate() {
            if index > 0 {
                line.try_push_spaces(2)?;
            }
            out.write_text(&mut line, name, Role::ChartAxis)?;
        }
        out.push(line)?;
    }
    if disclosure.values {
        for series in &plan.series {
            let mut line = out.line();
            let role = Role::ChartSeries(series.series_index);
            line.try_push_role_char(chars.series_symbol(series), role)?;
            let labels = &model.plots[series.series_index].point_labels;
            for (index, datum) in series.data.iter().enumerate() {
                line.try_push_spaces(2)?;
                let name = labels
                    .get(index)
                    .filter(|name| !name.is_empty())
                    .map_or_else(|| plan.sample_x_label(datum, index), String::as_str);
                out.write_text(&mut line, name, Role::Text)?;
                line.try_push_spaces(1)?;
                out.write_text(
                    &mut line,
                    &datum.value.map_or_else(|| "-".into(), format_data_number),
                    role,
                )?;
            }
            for note in labels.iter().skip(series.data.len()) {
                line.try_push_spaces(2)?;
                out.write_text(&mut line, note, Role::Text)?;
            }
            out.push(line)?;
        }
    }
    Ok(())
}
