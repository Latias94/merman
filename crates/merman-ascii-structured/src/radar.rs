mod reading {
    include!("pie/reading.rs");
}
mod label {
    include!("pie/label.rs");
}
use crate::{AsciiColorRole as Role, AsciiRenderOptions, Result, operation::AsciiExecution};
use label::label;
use merman_ascii_core::{
    output::{FallbackContext, FamilyContext, RenderedPrimary},
    primitives::{Bar, CellPoint, Column, Direction, Scale, Table, format_value},
};
use merman_model::{OperationPhase, families::radar::RadarDiagramModel as Model};
pub fn render_primary(model: &Model, ctx: FamilyContext<'_>) -> Result<RenderedPrimary> {
    crate::render_radar_model(model, &ctx.policies.options, &ctx.execution)
        .map(RenderedPrimary::diagrammatic)
}
fn axis_count(model: &Model, resources: &crate::resource::ResourceContext) -> Result<usize> {
    resources.charge_layout_work(model.curves.len())?;
    Ok(model.curves.iter().fold(model.axes.len(), |count, curve| {
        count.max(curve.entries.len())
    }))
}
fn axis_name(model: &Model, index: usize) -> std::borrow::Cow<'_, str> {
    match model.axes.get(index) {
        Some(axis) => caption(&axis.name, &axis.label).into(),
        None => format!("Axis {}", index + 1).into(),
    }
}
pub fn render_fallback(model: &Model, ctx: FallbackContext<'_>) -> Result<String> {
    let mut doc = ctx.reading()?;
    if let Some(title) = model.title.as_deref().or(ctx.family.source.title) {
        doc.title(title)?;
    }
    let resources = ctx
        .family
        .execution
        .new_resource_context(OperationPhase::Semantic);
    for index in 0..axis_count(model, &resources)? {
        let mut section = doc.section(&axis_name(model, index))?;
        for curve in &model.curves {
            section.detail(
                caption(&curve.name, &curve.label),
                &format_value(curve.entries.get(index).copied().unwrap_or(f64::NAN)),
            )?;
        }
    }
    reading::finish(doc, ctx.family, ctx.max_width)
}
pub(super) fn render_radar_diagram(
    model: &Model,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let resources = execution.new_resource_context(OperationPhase::Layout);
    let title = label(
        model.title.as_deref().unwrap_or_default(),
        options,
        &resources,
    )?;
    let header = usize::from(title.width() > 0);
    let count = model.curves.len();
    let height = axis_count(model, &resources)?;
    resources.grid_extent(count + 1, height + 1)?;
    resources.charge_layout_work_product(count + 1, height + 1)?;
    let mut names = Vec::new();
    let mut left = 4;
    for index in 0..height {
        let name = label(&axis_name(model, index), options, &resources)?;
        left = left.max(name.width());
        names.push(name);
    }
    let mut low = model.options.min;
    let mut high = f64::NEG_INFINITY;
    let mut digits = 1;
    let mut captions = Vec::new();
    let mut numbers = Vec::new();
    for curve in &model.curves {
        let name = label(caption(&curve.name, &curve.label), options, &resources)?;
        captions.push(name);
        let mut values = Vec::new();
        for index in 0..height {
            let value = curve.entries.get(index).copied().unwrap_or(f64::NAN);
            if value.is_finite() {
                if model.options.min == 0.0 {
                    low = low.min(value);
                }
                high = high.max(value);
            }
            let number = format_value(value);
            digits = digits.max(number.len());
            values.push(number);
        }
        numbers.push(values);
    }
    let high = model.options.max.unwrap_or(high.max(0.0));
    let scale = Scale::new(low, high);
    let available = execution.max_width().unwrap_or(80).saturating_sub(left) / count.max(1);
    let capacity = available.saturating_sub(digits + 3).clamp(5, 24).max(
        captions
            .iter()
            .map(|name| name.width())
            .max()
            .unwrap_or_default(),
    );
    let stride = capacity + digits + 3;
    let width = resources
        .checked_grid_add(left, resources.checked_grid_mul(stride, count)?)?
        .max(title.width());
    resources.grid_extent(width.max(title.width()), height + header + 2)?;
    let mut columns = vec![Column::text(if header == 0 { "Axis" } else { "" })];
    let blank = " ".repeat(capacity + 1);
    for index in 0..count {
        columns.push(Column::text(""));
        let mut column = Column::number("");
        column.role = Role::ChartSeries(index);
        columns.push(column);
    }
    let mut rows = Vec::new();
    let padding = " ".repeat(left.max(title.width().saturating_sub(stride * count)));
    if header > 0 {
        let mut headings = vec![padding.as_str()];
        for _ in 0..count {
            headings.extend([blank.as_str(), ""]);
        }
        rows.push(headings);
    }
    let mut separator = vec![padding.as_str()];
    for _ in 0..count {
        separator.extend([blank.as_str(), ""]);
    }
    rows.push(separator);
    for (index, name) in names.iter().enumerate() {
        let mut row = vec![name.as_str()];
        for curve in &numbers {
            row.push(&blank);
            row.push(curve[index].as_str());
        }
        rows.push(row);
    }
    let rows: Vec<_> = rows.iter().map(Vec::as_slice).collect();
    let mut canvas = Table {
        columns: &columns,
        rows: &rows,
        header_divider: false,
    }
    .render(width, options, &resources)?;
    canvas.write_text_role(0, 0, title.as_str(), Role::Title)?;
    canvas.write_text_role(0, header, "Axis", Role::Section)?;
    let divider = merman_ascii_core::primitives::Glyphs::new(options).horizontal;
    for col in 0..width {
        canvas.try_set_role(col, header + 1, divider, Role::GroupBorder)?;
    }
    let zero = scale.cell(0.0, capacity + 1);
    let mut start = padding.len() + 1;
    for (index, curve) in model.curves.iter().enumerate() {
        let role = Role::ChartSeries(index);
        canvas.write_text_role(start, header, captions[index].as_str(), role)?;
        for (axis, &value) in curve.entries.iter().enumerate() {
            if !value.is_finite() {
                continue;
            }
            let fraction = scale.fraction(value) - scale.fraction(0.0);
            let origin = CellPoint {
                x: start + zero.saturating_sub(usize::from(fraction < 0.0)),
                y: header + axis + 2,
            };
            let cells = if fraction < 0.0 {
                zero
            } else {
                capacity - zero
            };
            Bar {
                direction: Direction::Horizontal,
                capacity: cells,
                maximum: cells as f64 / capacity as f64,
                fractional: true,
                role,
            }
            .draw(&mut canvas, origin, fraction, options, &resources)?;
        }
        start += capacity + 3 + numbers[index].iter().map(String::len).max().unwrap_or(1);
    }
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
}
fn caption<'a>(name: &'a str, label: &'a str) -> &'a str {
    if label.is_empty() { name } else { label }
}
