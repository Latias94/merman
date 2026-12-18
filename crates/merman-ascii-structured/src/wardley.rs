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
use merman_model::{OperationPhase, families::wardley::WardleyDiagramModel as Model};
pub fn render_primary(model: &Model, ctx: FamilyContext<'_>) -> Result<RenderedPrimary> {
    crate::render_wardley_model(model, &ctx.policies.options, &ctx.execution)
        .map(RenderedPrimary::diagrammatic)
}
fn forces(model: &Model) -> impl Iterator<Item = (&str, &str, f64, f64)> {
    model
        .accelerators
        .iter()
        .map(|item| ("Accelerator", item.name.as_str(), item.x, item.y))
        .chain(
            model
                .deaccelerators
                .iter()
                .map(|item| ("Deaccelerator", item.name.as_str(), item.x, item.y)),
        )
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
    for stage in &model.axes.stages {
        resources.charge_layout_work(stage.len() + 1)?;
    }
    if !model.axes.stages.is_empty() {
        doc.line(&model.axes.stages.join(" -> "))?;
    }
    for (kind, name, x, y) in forces(model) {
        resources.charge_layout_work(name.len() + 1)?;
        doc.line(&format!("{kind} {name} ({x}%, {y}%)"))?;
    }
    for node in &model.nodes {
        doc.line(&format!(
            "{}  ({}%, {}%){}",
            node.label,
            node.x,
            node.y,
            if node.inertia == Some(true) {
                "  inertia"
            } else {
                ""
            }
        ))?;
    }
    for link in &model.links {
        doc.line(&format!(
            "{} -> {} {}",
            link.source,
            link.target,
            link.label.as_deref().unwrap_or_default()
        ))?;
    }
    for trend in &model.trends {
        doc.line(&format!("{} evolves to {}%", trend.node_id, trend.target_x))?;
    }
    for note in &model.notes {
        doc.line(&note.text)?;
    }
    for annotation in &model.annotations {
        if let Some(note) = &annotation.text {
            doc.line(note)?;
        }
    }
    reading::finish(doc, ctx.family, ctx.max_width)
}
pub(super) fn render_wardley_diagram(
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
    let glyphs = Glyphs::new(options);
    let ascii = glyphs.horizontal == '-';
    let measure = |text: &str| label(text, options, &resources);
    let defaults = ["Genesis", "Custom", "Product", "Commodity"];
    let count = if model.axes.stages.is_empty() {
        defaults.len()
    } else {
        model.axes.stages.len()
    };
    resources.charge_layout_work(count)?;
    let boundaries = &model.axes.stage_boundaries;
    let custom = boundaries.len() == count
        && boundaries.last() == Some(&1.0)
        && boundaries[0] > 0.0
        && boundaries.windows(2).all(|pair| pair[0] < pair[1]);
    let mut headings = Vec::new();
    let mut edge = execution.max_width().unwrap_or(73).clamp(45, 121) - 1;
    let mut start = 0.0;
    for index in 0..count {
        let name = measure(
            model
                .axes
                .stages
                .get(index)
                .map_or_else(|| defaults[index], String::as_str),
        )?;
        let end = if custom {
            boundaries[index]
        } else {
            (index + 1) as f64 / count as f64
        };
        edge = edge.max(((name.width() + 1) as f64 / (end - start)).ceil() as usize);
        headings.push((start, end, name));
        start = end;
    }
    resources.grid_extent(resources.checked_grid_add(edge, 1)?, 1)?;
    let axis = measure(
        model
            .axes
            .y_label
            .as_deref()
            .unwrap_or("Value Chain / Visibility"),
    )?;
    let top = header + 1;
    let bottom = top + 14;
    let mut points = Points::new(CellRect::new(1, top, edge - 1, bottom - top));
    let mut positions = std::collections::HashMap::new();
    let mut occupied = Vec::new();
    let mut inertia = Vec::new();
    for (index, node) in model.nodes.iter().enumerate() {
        let position = points.project(node.x / 100.0, node.y / 100.0);
        resources.charge_layout_work(node.id.len() + 1)?;
        positions.insert(node.id.as_str(), position);
        if node.inertia == Some(true) {
            let column = position.x + 1;
            occupied.push(CellRect::new(column, position.y, 1, 1));
            inertia.push((column, position.y));
        }
        let role = if node.class_name.as_deref() == Some("anchor") {
            Role::Section
        } else {
            Role::ChartSeries(index)
        };
        points.add(measure(&node.label)?, node.x / 100.0, node.y / 100.0, role);
    }
    let mut notes = Vec::new();
    for (kind, name, x, y) in forces(model) {
        resources.charge_layout_work(name.len() + 1)?;
        points.add(measure(name)?, x / 100.0, y / 100.0, Role::EdgeLabel);
        notes.push(measure(&format!("{kind} {name} ({x}%, {y}%)"))?);
    }
    for note in &model.notes {
        points.add(
            measure(&note.text)?,
            note.x / 100.0,
            note.y / 100.0,
            Role::MutedText,
        );
    }
    for annotation in &model.annotations {
        let key = format!("[{}]", annotation.number);
        for coord in &annotation.coordinates {
            points.add(
                measure(&key)?,
                coord.x / 100.0,
                coord.y / 100.0,
                Role::EdgeLabel,
            );
        }
        if let Some(text) = &annotation.text {
            notes.push(measure(&format!("{key} {text}"))?);
        }
    }
    let mut trends = Vec::new();
    for trend in &model.trends {
        resources.charge_layout_work(trend.node_id.len() + 1)?;
        if let Some(&origin) = positions.get(trend.node_id.as_str()) {
            let end = points.project(trend.target_x / 100.0, trend.target_y / 100.0);
            occupied.push(CellRect::new(
                origin.x.min(end.x),
                origin.y,
                origin.x.abs_diff(end.x) + 1,
                1,
            ));
            trends.push((origin, end));
        }
    }
    for link in &model.links {
        if let Some(text) = &link.label {
            notes.push(measure(&format!(
                "{} -> {}  {text}",
                link.source, link.target
            ))?);
        }
    }
    points.arrange(glyphs.markers[0], occupied, &resources)?;
    let width = (edge + 1)
        .max(title.width())
        .max(axis.width())
        .max(points.legend.iter().map(String::len).max().unwrap_or(0))
        .max(notes.iter().map(|note| note.width()).max().unwrap_or(0));
    let height = bottom + 2 + points.legend.len() + notes.len();
    resources.charge_layout_work_product(width, height)?;
    let mut canvas = Canvas::try_with_controlled_resources(
        width,
        height,
        options.terminal_width_profile,
        &resources,
    )?;
    canvas.write_text_role(0, 0, title.as_str(), Role::Title)?;
    canvas.write_text_role(0, header, axis.as_str(), Role::ChartAxis)?;
    for col in 0..=edge {
        canvas.try_set_role(col, bottom, glyphs.horizontal, Role::ChartAxis)?;
    }
    for (index, (start, end, name)) in headings.iter().enumerate() {
        let col = (start * edge as f64).round() as usize;
        let stage_width = (end * edge as f64).round() as usize - col;
        for row in top..bottom {
            canvas.try_set_role(
                col,
                row,
                glyphs.vertical,
                if index == 0 {
                    Role::ChartAxis
                } else {
                    Role::MutedText
                },
            )?;
        }
        canvas.try_set_role(
            col,
            bottom,
            if index == 0 {
                glyphs.sharp[2]
            } else {
                glyphs.tees[3]
            },
            Role::ChartAxis,
        )?;
        canvas.write_text_role(
            col + (stage_width - name.width()).div_ceil(2),
            bottom + 1,
            name.as_str(),
            Role::Section,
        )?;
    }
    canvas.try_set_role(edge, bottom, glyphs.arrows[2], Role::ChartAxis)?;
    for link in &model.links {
        resources.charge_layout_work(link.source.len() + link.target.len() + 1)?;
        let (Some(&origin), Some(&end)) = (
            positions.get(link.source.as_str()),
            positions.get(link.target.as_str()),
        ) else {
            continue;
        };
        let bend = origin.y.midpoint(end.y);
        resources.charge_layout_work(origin.y.abs_diff(end.y) + origin.x.abs_diff(end.x))?;
        for row in origin.y.min(end.y)..=origin.y.max(end.y) {
            let col = if (origin.y.min(bend)..=origin.y.max(bend)).contains(&row) {
                origin.x
            } else {
                end.x
            };
            canvas.try_set_role(col, row, glyphs.vertical, Role::EdgeLine)?;
        }
        if origin.x != end.x {
            for col in origin.x.min(end.x)..=origin.x.max(end.x) {
                let mark = if col == origin.x || col == end.x {
                    let up = if col == origin.x {
                        origin.y < bend
                    } else {
                        end.y < bend
                    };
                    glyphs.sharp[usize::from(up) * 2 + usize::from(col == origin.x.max(end.x))]
                } else if link.dashed && col % 2 == 0 {
                    ' '
                } else {
                    glyphs.horizontal
                };
                canvas.try_set_role(col, bend, mark, Role::EdgeLine)?;
            }
        }
    }
    for (origin, end) in trends {
        resources.charge_layout_work(origin.x.abs_diff(end.x) + 1)?;
        for col in origin.x.min(end.x)..=origin.x.max(end.x) {
            canvas.try_set_role(col, origin.y, glyphs.horizontal, Role::StatusEmphasis)?;
        }
        let arrow = match (end.x >= origin.x, ascii) {
            (true, true) => '>',
            (true, false) => '►',
            (false, true) => '<',
            (false, false) => '◄',
        };
        canvas.try_set_role(end.x, origin.y, arrow, Role::EdgeArrow)?;
    }
    for (col, row) in inertia {
        canvas.try_set_role(col, row, if ascii { '|' } else { '║' }, Role::Diagnostic)?;
    }
    points.draw(&mut canvas, bottom + 2)?;
    for (index, note) in notes.iter().enumerate() {
        canvas.write_text_role(
            0,
            bottom + 2 + points.legend.len() + index,
            note.as_str(),
            Role::MutedText,
        )?;
    }
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
}
