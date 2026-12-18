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
    primitives::{Glyphs, format_value},
};
use merman_model::{OperationPhase, families::sankey::SankeyDiagramModel as Model};
pub fn render_primary(model: &Model, ctx: FamilyContext<'_>) -> Result<RenderedPrimary> {
    crate::render_sankey_model(model, &ctx.policies.options, &ctx.execution)
        .map(RenderedPrimary::diagrammatic)
}
pub fn render_fallback(model: &Model, ctx: FallbackContext<'_>) -> Result<String> {
    let mut doc = ctx.reading()?;
    if let Some(title) = ctx.family.source.title {
        doc.title(title)?;
    }
    for link in &model.graph.links {
        doc.line(&format!(
            "{} -> {}  {}",
            link.source,
            link.target,
            amount(link)
        ))?;
    }
    if model.graph.links.is_empty() {
        for node in &model.graph.nodes {
            doc.line(&node.id)?;
        }
    }
    reading::finish(doc, ctx.family, ctx.max_width)
}
pub(super) fn render_sankey_diagram(
    model: &Model,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let resources = execution.new_resource_context(OperationPhase::Layout);

    let graph = &model.graph;
    let mut ids = std::collections::HashMap::new();
    let mut names = Vec::new();
    for id in graph.nodes.iter().map(|node| node.id.as_str()).chain(
        graph
            .links
            .iter()
            .flat_map(|link| [link.source.as_str(), link.target.as_str()]),
    ) {
        resources.charge_layout_work(id.len() + 1)?;
        if let std::collections::hash_map::Entry::Vacant(entry) = ids.entry(id) {
            entry.insert(names.len());
            names.push(id);
        }
    }
    let count = names.len();
    resources.charge_layout_work_product(count, 9)?;
    let mut outgoing = vec![Vec::new(); count];
    let mut degree = vec![0usize; count];
    let mut inbound = vec![0.0_f64; count];
    let mut outbound = inbound.clone();
    let mut digits = 1;
    for (index, link) in graph.links.iter().enumerate() {
        resources.charge_layout_work(1)?;
        let source = ids[link.source.as_str()];
        let target = ids[link.target.as_str()];
        let value = link.value.as_f64().unwrap_or_default();
        let text = amount(link);
        digits = digits.max(text.len());
        outgoing[source].push((target, index, text));
        degree[target] += 1;
        inbound[target] += value;
        outbound[source] += value;
    }
    let mut queue = std::collections::VecDeque::new();
    for (index, &remaining) in degree.iter().enumerate() {
        if remaining == 0 {
            queue.push_back(index);
        }
    }
    let mut ranks = vec![0usize; count];
    let mut visited = vec![false; count];
    let mut cursor = 0;
    let mut layers = Vec::new();
    for _ in 0..count {
        resources.charge_layout_work(1)?;
        let index = if let Some(index) = queue.pop_front() {
            index
        } else {
            while visited[cursor] {
                cursor += 1;
            }
            cursor
        };
        visited[index] = true;
        let rank = ranks[index];
        if layers.len() <= rank {
            layers.resize_with(rank + 1, Vec::new);
        }
        layers[rank].push(index);
        for (target, _, _) in &outgoing[index] {
            resources.charge_layout_work(1)?;
            if visited[*target] {
                continue;
            }
            ranks[*target] = ranks[*target].max(rank + 1);
            degree[*target] -= 1;
            if degree[*target] == 0 {
                queue.push_back(*target);
            }
        }
    }
    let mut labels = Vec::new();
    let mut rows = vec![0; count];
    let mut columns = Vec::new();
    let mut width = 0;
    let mut height = 1;
    for (index, &name) in names.iter().enumerate() {
        labels.push(label(
            &format!(
                "{name} ({})",
                format_value(inbound[index].max(outbound[index]))
            ),
            options,
            &resources,
        )?);
    }
    for layer in &layers {
        let longest = layer
            .iter()
            .map(|&index| labels[index].width())
            .max()
            .unwrap_or(0);
        let mut row = 0;
        for &index in layer {
            rows[index] = row;
            row += outgoing[index].len().max(1) * 2;
        }
        height = height.max(row - 1);
        columns.push((width, longest));
        width = resources.checked_grid_add(width, longest + digits + 11)?;
    }
    width = width.saturating_sub(digits + 11).max(1);
    let mut intervals = vec![(usize::MAX, 0); count];
    for (source, edges) in outgoing.iter().enumerate() {
        resources.charge_layout_work(edges.len() + 1)?;
        for (lane, (target, _, _)) in edges.iter().enumerate() {
            if ranks[*target] == ranks[source] + 1 {
                let channel = rows[source] + 2 * lane;
                let (start, end) = &mut intervals[*target];
                *start = (*start).min(channel).min(rows[*target]);
                *end = (*end).max(channel).max(rows[*target]);
            }
        }
    }
    let mut clarify = vec![false; layers.len()];
    for (rank, layer) in layers.iter().enumerate() {
        let mut covered = None;
        for &node in layer {
            let (start, end) = intervals[node];
            if start == usize::MAX {
                continue;
            }
            if covered.is_some_and(|last| start <= last) {
                clarify[rank] = true;
                break;
            }
            covered = Some(end);
        }
    }
    let mut returns = Vec::new();
    if clarify.contains(&true) {
        returns.push(label("Flows:", options, &resources)?);
    }
    for (source, edges) in outgoing.iter().enumerate() {
        for (target, index, number) in edges {
            if clarify[ranks[*target]] || ranks[*target] != ranks[source] + 1 {
                let link = &graph.links[*index];
                let line = label(
                    &format!("{}  ->  {}  ({number})", link.source, link.target),
                    options,
                    &resources,
                )?;
                width = width.max(line.width());
                returns.push(line);
            }
        }
    }
    let full_height = resources.checked_grid_add(height, returns.len())?;
    resources.grid_extent(width, full_height)?;
    resources.charge_layout_work_product(width, full_height)?;
    let mut canvas = Canvas::try_with_controlled_resources(
        width,
        full_height,
        options.terminal_width_profile,
        &resources,
    )?;
    let glyphs = Glyphs::new(options);
    let arrow = if glyphs.horizontal == '-' { '>' } else { '►' };
    for (source, edges) in outgoing.iter().enumerate() {
        let (col, span) = columns[ranks[source]];
        let row = rows[source];
        canvas.write_text_role(
            col,
            row,
            labels[source].as_str(),
            Role::ChartSeries(ranks[source]),
        )?;
        let branch = col + span + 2;
        for (lane, (target, _, number)) in edges.iter().enumerate() {
            if ranks[*target] != ranks[source] + 1 {
                continue;
            }
            let merge = columns[ranks[*target]].0 - 3;
            let channel = row + 2 * lane;
            let dest = rows[*target];
            resources
                .charge_layout_work(channel.abs_diff(dest) + channel - row + merge - branch + 6)?;
            let charset = options.structural_charset();
            let mut join = |column, at, mask| {
                canvas.merge_box_mask_role(column, at, mask, charset, Role::EdgeLine)
            };
            join(branch - 1, row, 10)?;
            for at in row..=channel {
                let north = if at > row { 1 } else { 8 };
                let south = if at < channel { 4 } else { 2 };
                join(branch, at, north | south)?;
            }
            for column in branch + 1..merge {
                join(column, channel, 10)?;
            }
            for at in channel.min(dest)..=channel.max(dest) {
                let north = if at > channel.min(dest) { 1 } else { 0 };
                let south = if at < channel.max(dest) { 4 } else { 0 };
                let west = if at == channel { 8 } else { 0 };
                let east = if at == dest { 2 } else { 0 };
                join(merge, at, north | south | west | east)?;
            }
            canvas.try_set_role(merge + 1, dest, arrow, Role::EdgeArrow)?;
            canvas.write_text_role(branch + 2, channel, &format!(" {number} "), Role::EdgeLabel)?;
        }
    }
    for (index, line) in returns.iter().enumerate() {
        canvas.write_text_role(0, height + index, line.as_str(), Role::EdgeLabel)?;
    }
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
}
fn amount(link: &merman_model::families::sankey::SankeyLink) -> String {
    link.value
        .as_f64()
        .map_or_else(|| "-".to_owned(), format_value)
}
