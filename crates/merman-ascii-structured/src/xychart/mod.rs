mod reading {
    include!("../pie/reading.rs");
}
use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::xy_chart::XyChartDiagramModel,
    display: XyChartDisplayPolicy,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    crate::render_xychart_model(
        model,
        display,
        options,
        ctx.policies.layout.xychart,
        &ctx.execution,
    )
    .map(RenderedPrimary::diagrammatic)
}

pub fn render_fallback(
    model: &merman_model::families::xy_chart::XyChartDiagramModel,
    _display: XyChartDisplayPolicy,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    let mut doc = ctx.reading()?;
    if let Some(title) = model.title.as_deref().or(ctx.family.source.title) {
        doc.title(title)?;
    }
    for axis in [&model.x_axis, &model.y_axis] {
        let title = render::axis_title(axis);
        if !title.is_empty() {
            doc.line(title)?;
        }
    }
    for (index, series) in model.plots.iter().enumerate() {
        let name = series
            .title
            .as_deref()
            .unwrap_or_else(|| plot::plot_type_name(series.plot_type));
        let mut section = doc.section(&format!("{}  {}", index + 1, name))?;
        for (point, (category, value)) in series.data.iter().enumerate() {
            let number = value.map_or_else(|| "-".into(), plot::format_data_number);
            let note = series.point_labels.get(point).map_or("", String::as_str);
            section.item(format!("{category}  {number}  {note}").trim_end())?;
        }
        if series.data.is_empty() {
            for (point, &value) in series.values.iter().enumerate() {
                let category = match &model.x_axis {
                    merman_model::families::xy_chart::XyChartAxisModel::Band {
                        categories, ..
                    } => categories.get(point),
                    _ => None,
                };
                let position = (point + 1).to_string();
                let name = category.map_or(position.as_str(), String::as_str);
                let note = series.point_labels.get(point).map_or("", String::as_str);
                section.item(
                    format!("{name}  {}  {note}", plot::format_data_number(value)).trim_end(),
                )?;
            }
        }
        for note in series.point_labels.iter().skip(if series.data.is_empty() {
            series.values.len()
        } else {
            series.data.len()
        }) {
            section.item(note)?;
        }
    }
    if model.plots.is_empty() {
        doc.line("No samples")?;
    }
    reading::finish(doc, ctx.family, ctx.max_width)
}

mod plot;
mod render;

pub(crate) use render::render_xychart_diagram_with_resolved_policy;

use merman_model::families::xy_chart::{XyChartDiagramModel, XyChartDisplayPolicy};

#[derive(Clone, Copy)]
pub(crate) struct XyChartView<'a> {
    semantic: &'a XyChartDiagramModel,
    display: XyChartDisplayPolicy,
}

impl<'a> XyChartView<'a> {
    pub(crate) const fn new(
        semantic: &'a XyChartDiagramModel,
        display: XyChartDisplayPolicy,
    ) -> Self {
        Self { semantic, display }
    }
}

impl std::ops::Deref for XyChartView<'_> {
    type Target = XyChartDiagramModel;

    fn deref(&self) -> &Self::Target {
        self.semantic
    }
}
