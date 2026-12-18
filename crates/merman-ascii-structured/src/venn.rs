mod reading {
    include!("pie/reading.rs");
}
mod label {
    include!("pie/label.rs");
}
use crate::{
    AsciiColorRole as Role, AsciiRenderOptions, Result, canvas::Canvas, operation::AsciiExecution,
};
use label::label;
use merman_ascii_core::{
    output::{FallbackContext, FamilyContext, RenderedPrimary},
    primitives::{Bar, CellPoint, Direction, Glyphs, format_value},
};
use merman_model::{OperationPhase, families::venn::VennDiagramModel as Model};
pub fn render_primary(model: &Model, ctx: FamilyContext<'_>) -> Result<RenderedPrimary> {
    crate::render_venn_model(model, &ctx.policies.options, &ctx.execution)
        .map(RenderedPrimary::diagrammatic)
}
pub fn render_fallback(model: &Model, ctx: FallbackContext<'_>) -> Result<String> {
    let mut doc = ctx.reading()?;
    if let Some(title) = model.title.as_deref().or(ctx.family.source.title) {
        doc.title(title)?;
    }
    for subset in &model.subsets {
        let sets = subset.sets.join(" + ");
        let name = subset.label.as_deref().unwrap_or(&sets);
        doc.line(&format!("{name}  {}", format_value(subset.size)))?;
        if name != sets {
            doc.indented(1, &sets)?;
        }
    }
    for note in &model.text_nodes {
        doc.line(note.label.as_deref().unwrap_or(&note.id))?;
        if !note.sets.is_empty() {
            doc.indented(1, &note.sets.join(" + "))?;
        }
    }
    reading::finish(doc, ctx.family, ctx.max_width)
}
pub(super) fn render_venn_diagram(
    model: &Model,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let resources = execution.new_resource_context(OperationPhase::Layout);
    let heading = model.title.as_deref().unwrap_or_default();
    let title = label(
        heading
            .strip_prefix('"')
            .and_then(|text| text.strip_suffix('"'))
            .unwrap_or(heading),
        options,
        &resources,
    )?;
    let header = usize::from(title.width() > 0);
    let mut columns = Vec::new();
    let mut lookup = std::collections::HashMap::new();
    let mut rows = Vec::new();
    let mut left = 6;
    let mut maximum = 0.0_f64;
    let mut digits = 1;
    let mut current = 0;
    let subsets = model
        .subsets
        .iter()
        .map(|subset| (&subset.sets, subset.label.as_deref(), Some(subset.size)));
    let notes = model.text_nodes.iter().map(|note| {
        (
            &note.sets,
            Some(note.label.as_deref().unwrap_or(&note.id)),
            None,
        )
    });
    for (sets, caption, size) in subsets.chain(notes) {
        resources.charge_layout_work(sets.len() + 1)?;
        let mut positions = Vec::new();
        for set in sets {
            let name = label(set, options, &resources)?;
            let position = *lookup.entry(set.as_str()).or_insert_with(|| {
                let center = current + name.width() / 2;
                current += name.width() + 3;
                columns.push((current - name.width() - 3, name));
                center
            });
            positions.push(position);
        }
        let name = match caption {
            Some(text) => label(text, options, &resources)?,
            None => label(&sets.join(" + "), options, &resources)?,
        };
        left = left.max(name.width());
        let number = size.map(format_value).unwrap_or_default();
        maximum = maximum.max(size.unwrap_or_default());
        digits = digits.max(number.len());
        rows.push((name, positions, number, size));
    }
    let matrix = left + 3;
    let size = matrix + current;
    let fixed = size + digits + 2;
    let capacity = execution
        .max_width()
        .unwrap_or(80)
        .saturating_sub(fixed)
        .clamp(6, 28);
    let width = (fixed + capacity).max(title.width());
    let height = header + 1 + rows.len();
    resources.charge_layout_work_product(width, height)?;
    let mut canvas = Canvas::try_with_controlled_resources(
        width,
        height,
        options.terminal_width_profile,
        &resources,
    )?;
    canvas.write_text_role(0, 0, title.as_str(), Role::Title)?;
    canvas.write_text_role(0, header, "Region", Role::Section)?;
    for (offset, name) in columns {
        canvas.write_text_role(matrix + offset, header, name.as_str(), Role::Section)?;
    }
    canvas.write_text_role(size, header, "Size", Role::Section)?;
    let glyphs = Glyphs::new(options);
    for row in header..=header + rows.len() {
        for column in [left + 1, size - 2] {
            canvas.try_set_role(column, row, glyphs.vertical, Role::ChartAxis)?;
        }
    }
    for (index, (name, positions, number, value)) in rows.into_iter().enumerate() {
        let row = header + 1 + index;
        let role = Role::ChartSeries(index);
        canvas.write_text_role(0, row, name.as_str(), Role::Text)?;
        if let (Some(first), Some(last)) = (positions.iter().min(), positions.iter().max()) {
            for offset in *first..*last {
                canvas.try_set_role(matrix + offset, row, glyphs.horizontal, role)?;
            }
            for offset in positions {
                canvas.try_set_role(matrix + offset, row, glyphs.markers[0], role)?;
            }
        }
        let Some(value) = value else {
            continue;
        };
        Bar {
            direction: Direction::Horizontal,
            capacity,
            maximum,
            fractional: true,
            role,
        }
        .draw(
            &mut canvas,
            CellPoint { x: size, y: row },
            value.max(0.0),
            options,
            &resources,
        )?;
        canvas.write_text_role(
            size + capacity + 2 + digits - number.len(),
            row,
            &number,
            Role::Text,
        )?;
    }
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
}
