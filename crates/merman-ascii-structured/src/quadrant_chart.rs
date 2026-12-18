mod reading {
    include!("pie/reading.rs");
}
mod points {
    include!("quadrant_chart/points.rs");
}
use points::Points;
mod label {
    include!("pie/label.rs");
}
use crate::{
    AsciiColorRole as Role, AsciiRenderOptions, Result, canvas::Canvas, operation::AsciiExecution,
};
use label::label;
use merman_ascii_core::{
    output::{FallbackContext, FamilyContext, RenderedPrimary},
    primitives::{CellPoint, CellRect, Glyphs},
};
use merman_model::{OperationPhase, families::quadrant_chart::QuadrantChartDiagramModel as Model};
pub fn render_primary(model: &Model, ctx: FamilyContext<'_>) -> Result<RenderedPrimary> {
    crate::render_quadrant_chart_model(model, &ctx.policies.options, &ctx.execution)
        .map(RenderedPrimary::diagrammatic)
}
pub fn render_fallback(model: &Model, ctx: FallbackContext<'_>) -> Result<String> {
    let mut doc = ctx.reading()?;
    if let Some(title) = model.title.as_deref().or(ctx.family.source.title) {
        doc.title(title)?;
    }
    let axes = &model.axes;
    let titles = &model.quadrants;
    for pair in [
        (&axes.x_axis_left_text, &axes.x_axis_right_text),
        (&axes.y_axis_bottom_text, &axes.y_axis_top_text),
    ] {
        if !pair.0.is_empty() || !pair.1.is_empty() {
            doc.line(&format!("{} to {}", pair.0, pair.1))?;
        }
    }
    for (index, title) in [
        &titles.quadrant1_text,
        &titles.quadrant2_text,
        &titles.quadrant3_text,
        &titles.quadrant4_text,
    ]
    .iter()
    .enumerate()
    {
        if !title.is_empty() {
            doc.line(&format!("Q{}  {title}", index + 1))?;
        }
    }
    for point in &model.points {
        doc.line(&format!("{} ({}, {})", point.text, point.x, point.y))?;
    }
    reading::finish(doc, ctx.family, ctx.max_width)
}
pub(super) fn render_quadrant_chart_diagram(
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
    let axes = &model.axes;
    let titles = &model.quadrants;
    let measure = |name: &str| label(name, options, &resources);
    let left = measure(&axes.x_axis_left_text)?;
    let right = measure(&axes.x_axis_right_text)?;
    let high = measure(&axes.y_axis_top_text)?;
    let low = measure(&axes.y_axis_bottom_text)?;
    let corners = [
        measure(&titles.quadrant2_text)?,
        measure(&titles.quadrant1_text)?,
        measure(&titles.quadrant3_text)?,
        measure(&titles.quadrant4_text)?,
    ];
    let half = (execution.max_width().unwrap_or(67).clamp(33, 101) - 1) / 2;
    let half = half
        .max(corners.iter().map(|name| name.width()).max().unwrap_or(0) + 4)
        .max(left.width())
        .max(right.width());
    let edge = 2 * half;
    let top = header + usize::from(high.width() > 0);
    let middle = top + 6;
    let bottom = top + 12;
    let footer =
        bottom + 1 + usize::from(low.width() > 0) + usize::from(left.width() + right.width() > 0);
    let glyphs = Glyphs::new(options);
    let mut points = Points::new(CellRect::new(1, top + 2, edge - 1, 9));
    for (index, point) in model.points.iter().enumerate() {
        points.add(
            measure(&point.text)?,
            point.x,
            point.y,
            Role::ChartSeries(index),
        );
    }
    points.arrange(
        glyphs.markers[0],
        vec![CellRect::new(half, top, 1, 13)],
        &resources,
    )?;
    let width = (edge + 1)
        .max(title.width())
        .max(low.width())
        .max(high.width())
        .max(points.legend.iter().map(String::len).max().unwrap_or(0));
    let mut canvas = Canvas::try_with_controlled_resources(
        width,
        footer + points.legend.len(),
        options.terminal_width_profile,
        &resources,
    )?;
    canvas.write_text_role(0, 0, title.as_str(), Role::Title)?;
    canvas.write_text_role(0, header, high.as_str(), Role::ChartAxis)?;
    canvas.write_text_role(0, bottom + 1, low.as_str(), Role::ChartAxis)?;
    canvas.write_text_role(0, footer - 1, left.as_str(), Role::ChartAxis)?;
    canvas.write_text_role(
        edge + 1 - right.width(),
        footer - 1,
        right.as_str(),
        Role::ChartAxis,
    )?;
    for col in [0, half, edge] {
        for row in top..=bottom {
            canvas.try_set_role(col, row, glyphs.vertical, Role::ChartAxis)?;
        }
    }
    let [tl, tr, bl, br] = glyphs.sharp;
    let [west, north, east, south] = glyphs.tees;
    for (row, joints) in [
        (top, [tl, north, tr]),
        (middle, [west, glyphs.cross, east]),
        (bottom, [bl, south, br]),
    ] {
        resources.charge_layout_work(edge)?;
        for col in 0..=edge {
            canvas.try_set_role(col, row, glyphs.horizontal, Role::ChartAxis)?;
        }
        for (col, joint) in [0, half, edge].into_iter().zip(joints) {
            canvas.try_set_role(col, row, joint, Role::ChartAxis)?;
        }
    }
    for (index, name) in corners.iter().enumerate() {
        let col = if index % 2 == 0 {
            2
        } else {
            edge - 1 - name.width()
        };
        let row = if index < 2 { top + 1 } else { bottom - 1 };
        canvas.write_text_role(col, row, name.as_str(), Role::Section)?;
    }
    points.draw(&mut canvas, footer)?;
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
}
