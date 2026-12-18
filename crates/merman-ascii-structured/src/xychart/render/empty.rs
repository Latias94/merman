use super::{
    AsciiExecution, AsciiRenderOptions, ChartOrientation, ResourceContext, Result, XyChartView,
    axis_title,
};
use crate::safe_text::BudgetedTextDocument;

pub(super) fn render(
    model: &XyChartView<'_>,
    _orientation: ChartOrientation,
    options: &AsciiRenderOptions,
    resources: ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let mut doc = BudgetedTextDocument::from_resources(resources, options);
    if let Some(title) = model.title.as_deref().filter(|_| model.display.show_title) {
        doc.push_line(title)?;
    }
    for axis in [&model.x_axis, &model.y_axis] {
        let title = axis_title(axis);
        if !title.is_empty() {
            doc.push_line(title)?;
        }
    }
    for series in &model.plots {
        doc.push_line(
            series
                .title
                .as_deref()
                .unwrap_or_else(|| crate::xychart::plot::plot_type_name(series.plot_type)),
        )?;
    }
    doc.push_line("No samples")?;
    doc.finish_with_execution(execution)
}
