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
    ctx.execution
        .checkpoint(merman_model::OperationPhase::Layout)?;
    let resources = ctx
        .execution
        .new_resource_context(merman_model::OperationPhase::Layout);
    if !has_samples(model, &resources)? {
        let view = XyChartView::new(model, display);
        render::validate_xychart_model(&view)?;
        let ascii = if options.charset == crate::AsciiCharset::Ascii {
            render::ascii_model(&view, options, &resources)?
        } else {
            None
        };
        let model = ascii.as_ref().unwrap_or(model);
        let mut doc = ctx.reading(ctx.execution.max_width().unwrap_or(80))?;
        if display.show_title
            && let Some(title) = model.title.as_deref().or(ctx.source.title)
        {
            doc.title(title)?;
        }
        empty_body(model, &resources, |line| doc.line(line))?;
        let mut primary = RenderedPrimary::reading(doc)?;
        if options.color_mode == merman_ascii_core::AsciiColorMode::Html {
            primary.text = crate::safe_text::encode_safe_html_document(&primary.text, &resources)?;
        }
        return Ok(primary);
    }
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
    let resources = ctx
        .family
        .execution
        .new_resource_context(merman_model::OperationPhase::Semantic);
    if !has_samples(model, &resources)? {
        empty_body(model, &resources, |line| doc.line(line))?;
        return reading::finish(doc, ctx.family, ctx.max_width);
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
    reading::finish(doc, ctx.family, ctx.max_width)
}

fn has_samples(
    model: &XyChartDiagramModel,
    resources: &crate::resource::ResourceContext,
) -> crate::Result<bool> {
    for series in &model.plots {
        resources.charge_layout_work(1)?;
        if plot::effective_sample_count(series) > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn empty_body(
    model: &XyChartDiagramModel,
    resources: &crate::resource::ResourceContext,
    mut line: impl FnMut(&str) -> crate::Result<()>,
) -> crate::Result<()> {
    use merman_model::families::xy_chart::XyChartAxisModel;
    for (name, axis) in [("X", &model.x_axis), ("Y", &model.y_axis)] {
        let title = render::axis_title(axis);
        let mut row = merman_ascii_core::resource::CheckedOutput::new(resources);
        row.write_fmt(format_args!("{name} axis"))?;
        if !title.is_empty() {
            row.write_fmt(format_args!(" {title}"))?;
        }
        match axis {
            XyChartAxisModel::Band { categories, .. } if !categories.is_empty() => {
                for (index, category) in categories.iter().enumerate() {
                    resources.charge_layout_work(category.len() + 1)?;
                    row.push_str(if index == 0 { ": " } else { ", " })?;
                    row.push_str(category)?;
                }
            }
            XyChartAxisModel::Linear { min, max, .. } if min.is_some() || max.is_some() => {
                let bound = |value: Option<f64>| {
                    value.map_or_else(|| "?".to_string(), plot::format_data_number)
                };
                row.write_fmt(format_args!(": {}..{}", bound(*min), bound(*max)))?;
            }
            _ if title.is_empty() => continue,
            _ => {}
        }
        line(&row.finish())?;
    }
    for series in &model.plots {
        line(
            series
                .title
                .as_deref()
                .unwrap_or_else(|| plot::plot_type_name(series.plot_type)),
        )?;
        for note in &series.point_labels {
            line(note)?;
        }
    }
    line("No samples")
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
