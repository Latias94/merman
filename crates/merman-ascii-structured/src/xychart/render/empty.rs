use super::{
    AsciiExecution, AsciiRenderOptions, ChartOrientation, ResourceContext, Result, XyChartView,
};
use crate::safe_text::BudgetedTextDocument;

pub(super) fn render(
    model: &XyChartView<'_>,
    _orientation: ChartOrientation,
    options: &AsciiRenderOptions,
    resources: ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let mut doc = BudgetedTextDocument::from_resources(resources.scoped(), options);
    if let Some(title) = model.title.as_deref().filter(|_| model.display.show_title) {
        doc.push_line(title)?;
    }
    crate::xychart::empty_body(model, &resources, |line| doc.push_line(line))?;
    doc.finish_with_execution(execution)
}
