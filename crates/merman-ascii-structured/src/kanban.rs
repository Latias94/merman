use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: merman_model::families::kanban::KanbanTerminalView<'_>,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    visual(model, options, &ctx.execution).map(RenderedPrimary::diagrammatic)
}

use merman_ascii_core::{
    canvas::Canvas,
    primitives::{Card, CellPoint, Grid, label},
};
struct Lane<'a> {
    title: &'a str,
    subtitle: String,
    cards: Vec<KanbanTerminalNode<'a>>,
}
fn lanes<'a>(
    model: KanbanTerminalView<'a>,
    resources: &crate::resource::ResourceContext,
) -> Result<Vec<Lane<'a>>> {
    resources.charge_layout_work(model.nodes().len())?;
    let mut lanes = Vec::new();
    let mut groups = HashMap::new();
    for node in model.nodes() {
        resources.charge_layout_work(node.id.len() + node.label.len())?;
        for field in [
            node.assigned,
            node.priority,
            node.ticket,
            node.parent_id,
            node.icon,
        ]
        .into_iter()
        .flatten()
        {
            resources.charge_layout_work(field.len())?;
        }
        if node.id.is_empty() {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type: "kanban",
                feature: "empty node ids",
            });
        }
        if node.is_group {
            if groups.insert(node.id, lanes.len()).is_some() {
                return Err(AsciiError::UnsupportedFeature {
                    diagram_type: "kanban",
                    feature: "duplicate group ids",
                });
            }
            lanes.push(Lane {
                title: node.label,
                subtitle: badges(&node),
                cards: Vec::new(),
            });
        }
    }
    let mut other = Vec::new();
    for node in model.nodes().filter(|node| !node.is_group) {
        if let Some(&index) = node.parent_id.and_then(|id| groups.get(id)) {
            lanes[index].cards.push(node);
        } else {
            other.push(node);
        }
    }
    if lanes.is_empty() || !other.is_empty() {
        lanes.push(Lane {
            title: "Unassigned",
            subtitle: String::new(),
            cards: other,
        });
    }
    Ok(lanes)
}
fn badges(node: &KanbanTerminalNode<'_>) -> String {
    [
        node.assigned
            .map(|name| format!("@{}", name.trim_start_matches('@'))),
        node.priority.map(str::to_owned),
        node.icon.map(|icon| format!("[{icon}]")),
        node.ticket
            .map(|ticket| format!("#{}", ticket.trim_start_matches('#'))),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
}

pub fn render_fallback(model: KanbanTerminalView<'_>, ctx: FallbackContext<'_>) -> Result<String> {
    let resources = ctx
        .family
        .execution
        .new_resource_context(merman_model::OperationPhase::Layout);
    let mut doc = ctx.reading()?;
    for lane in lanes(model, &resources)? {
        let mut section = doc.section(&format!("{} ({})", lane.title, lane.cards.len()))?;
        if !lane.subtitle.is_empty() {
            section.item(&lane.subtitle)?;
        }
        for node in lane.cards {
            section.item(format!("{} {}", node.label, badges(&node)).trim_end())?;
        }
    }
    doc.finish()
}

fn visual(
    model: KanbanTerminalView<'_>,
    options: &AsciiRenderOptions,
    execution: &AsciiExecution<'_>,
) -> Result<String> {
    let resources = execution.new_resource_context(merman_model::OperationPhase::Layout);
    let lanes = lanes(model, &resources)?;
    let natural = lanes.len().saturating_mul(29).saturating_sub(1).min(115);
    // The lane frame and padded card each use four columns. Leave two for a wide glyph.
    let minimum = if lanes.iter().any(|lane| !lane.cards.is_empty()) {
        10
    } else {
        8
    };
    let available = execution
        .max_width()
        .unwrap_or(natural)
        .clamp(minimum, natural);
    let grid = Grid::new(lanes.len(), 18, available, 1, None, &resources)?;
    let mut columns = Vec::new();
    let mut height = 0;
    for band in lanes.chunks(grid.columns) {
        let mut bottom = height;
        for (index, lane) in band.iter().enumerate() {
            let cell = grid.cell(index, 1, &resources)?;
            let title = format!("{} ({})", lane.title, lane.cards.len());
            let mut cards = Vec::new();
            let mut rows = 0;
            for node in &lane.cards {
                let badge = badges(node);
                let card = Card {
                    body: &[node.label],
                    badge: (!badge.is_empty()).then_some(&badge),
                    ..Default::default()
                }
                .layout_padded(cell.width - 4, options, &resources)?;
                rows = resources.checked_grid_add(rows, card.height())?;
                resources.grid_extent(grid.width, rows)?;
                cards.push(card);
            }
            let frame = Card {
                title: Some(&title),
                subtitle: (!lane.subtitle.is_empty()).then_some(&lane.subtitle),
                title_in_border: label::width(&title, options) + 4 <= cell.width,
                body: &vec![""; rows],
                ..Default::default()
            }
            .layout(cell.width, options, &resources)?;
            bottom = bottom.max(resources.checked_grid_add(height, frame.height())?);
            columns.push((cell.x, height, frame, rows, cards));
        }
        height = resources.checked_grid_add(bottom, 1)?;
    }
    execution.admit_primary_extent(grid.width, height - 1, options.terminal_width_profile)?;
    let mut canvas = Canvas::try_with_controlled_resources(
        grid.width,
        height - 1,
        options.terminal_width_profile,
        &resources,
    )?;
    for (x, y, frame, rows, cards) in columns {
        frame.draw(&mut canvas, CellPoint { x, y }, &resources)?;
        let mut top = y + frame.height() - rows - 1;
        for card in cards {
            card.draw(&mut canvas, CellPoint { x: x + 2, y: top }, &resources)?;
            top += card.height();
        }
    }
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
}

use crate::Result;
use crate::error::AsciiError;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::resource::AsciiResourceLimitPhase;
use crate::safe_text::{BudgetedTextDocument, push_wrapped_field};
use merman_model::families::kanban::{KanbanTerminalNode, KanbanTerminalView};
use std::collections::{HashMap, HashSet};

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_kanban_diagram(
    model: KanbanTerminalView<'_>,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let layout_resources = execution.new_resource_context(merman_model::OperationPhase::Layout);
    let mut document = BudgetedTextDocument::from_resources(layout_resources, options);
    let mut group_ids = HashSet::new();
    let mut children_by_parent: HashMap<&str, Vec<usize>> = HashMap::new();
    document
        .resources_mut()
        .charge_layout_work(model.nodes().len())?;
    for node in model.nodes() {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        document.preflight_text_work(node.id)?;
        if node.id.is_empty() {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type: "kanban",
                feature: "empty node ids",
            });
        }
    }
    group_ids
        .try_reserve(model.nodes().len())
        .map_err(|_| layout_allocation_error())?;
    for group in model.nodes().filter(|node| node.is_group) {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        document.preflight_text_work(group.id)?;
        if let Some(parent_id) = group.parent_id {
            document.preflight_text_work(parent_id)?;
        }
        // Mermaid's kanbanDb.ts addNode appends occurrences, including repeated card IDs.
        // Only group IDs must be unique here: getData resolves children by parentId alone.
        if !group_ids.insert(group.id) {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type: "kanban",
                feature: "duplicate group ids",
            });
        }
    }

    document
        .resources_mut()
        .charge_layout_work(model.nodes().len())?;
    children_by_parent
        .try_reserve(model.nodes().len())
        .map_err(|_| layout_allocation_error())?;
    for (node_index, node) in model.nodes().enumerate().filter(|(_, node)| !node.is_group) {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        document.resources_mut().charge_layout_work(1)?;
        if let Some(parent_id) = node.parent_id {
            document.preflight_text_work(parent_id)?;
            if group_ids.contains(parent_id) {
                let children = children_by_parent.entry(parent_id).or_default();
                children
                    .try_reserve(1)
                    .map_err(|_| layout_allocation_error())?;
                children.push(node_index);
            }
        }
    }

    execution.rebind_resource_context(document.resources_mut(), merman_model::OperationPhase::Emit);

    let has_groups = !group_ids.is_empty();
    for group in model.nodes().filter(|node| node.is_group) {
        execution.checkpoint(merman_model::OperationPhase::Emit)?;
        document.resources_mut().charge_layout_work(1)?;
        document.push_wrapped_prefixed_line_with("", "", SUMMARY_WRAP_WIDTH, |line| {
            push_node_text(line, group, group.parent_id)
        })?;
        if let Some(children) = children_by_parent.get(group.id) {
            for child in children {
                let child = model.node(*child).ok_or_else(layout_allocation_error)?;
                execution.checkpoint(merman_model::OperationPhase::Emit)?;
                document.resources_mut().charge_layout_work(1)?;
                document.push_wrapped_prefixed_line_with(
                    "  - ",
                    "    ",
                    SUMMARY_WRAP_WIDTH,
                    |line| push_node_text(line, child, None),
                )?;
            }
        }
    }

    if has_groups {
        let mut emitted_unassigned_heading = false;
        for node in model.nodes().filter(|node| !node.is_group) {
            execution.checkpoint(merman_model::OperationPhase::Emit)?;
            let parent_id = node.parent_id;
            if parent_id.is_some_and(|parent_id| group_ids.contains(parent_id)) {
                continue;
            }
            if !emitted_unassigned_heading {
                document.push_line("Unassigned")?;
                emitted_unassigned_heading = true;
            }
            document.resources_mut().charge_layout_work(1)?;
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| push_node_text(line, node, parent_id),
            )?;
        }
    } else {
        for node in model.nodes() {
            execution.checkpoint(merman_model::OperationPhase::Emit)?;
            if !node.is_group {
                document.resources_mut().charge_layout_work(1)?;
                document.push_wrapped_prefixed_line_with(
                    "- ",
                    "  ",
                    SUMMARY_WRAP_WIDTH,
                    |line| push_node_text(line, node, node.parent_id),
                )?;
            }
        }
    }

    document.finish_with_execution(execution)
}

fn push_node_text(
    line: &mut crate::safe_text::BudgetedWrappedText<'_>,
    node: KanbanTerminalNode<'_>,
    disclosed_parent: Option<&str>,
) -> Result<()> {
    push_wrapped_field(
        line,
        "",
        if node.is_group { "group" } else { "card" },
        node.label,
    )?;
    let metadata = [
        ("id", Some(node.id)),
        ("parent", disclosed_parent),
        ("ticket", node.ticket),
        ("priority", node.priority),
        ("assigned", node.assigned),
        ("icon", node.icon),
    ];
    let mut emitted = false;
    for (key, value) in metadata
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key, value)))
    {
        push_wrapped_field(line, if emitted { ", " } else { " [" }, key, value)?;
        emitted = true;
    }
    if emitted {
        line.push_str("]")?;
    }
    Ok(())
}

fn layout_allocation_error() -> AsciiError {
    AsciiError::AllocationFailed {
        phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::AsciiResourcePolicy;

    #[test]
    fn canonical_kanban_retains_authored_metadata_and_matches_full_terminal_output() {
        use merman_core::{MermaidEngine, ParseOptions, SemanticParser};
        use merman_model::SemanticDiagramModel;
        use merman_model::presentation::RenderSemanticModel;

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        for source in [
            "kanban\n  todo[Todo]\n    card[Caption]@{ ticket: MC-1, priority: high, assigned: owner, custom: [1, 2] }\n    ::icon(star)\n    :::highlight\n  done[Done]\n",
            "kanban\n  id11[Done]\n    id3[Update DB function]@{ ticket: MC-2037, assigned: knsv, priority: 'High' }\n  id12[Can't reproduce]\n    id3[Weird flickering in Firefox]\n",
            "kanban\n  todo[Todo]\n    card[First]@{ ticket: MC-1, custom: [1, 2] }\n    card[Second]@{ ticket: MC-2 }\n    todo[Card sharing its group ID]\n",
            "kanban\n  empty[Empty]\n",
            "kanban\n",
        ] {
            let canonical = SemanticParser::new().parse_diagram_sync(source).unwrap();
            let SemanticDiagramModel::Kanban(model) = &canonical.model else {
                panic!("Kanban model")
            };
            let view = KanbanTerminalView::from_model(model);
            assert_eq!(view.nodes().len(), model.nodes.len());
            for (node, canonical) in view.nodes().zip(&model.nodes) {
                assert!(std::ptr::eq(node.authored().unwrap(), canonical));
                assert_eq!(node.id, canonical.id);
            }
            assert!(view.node(model.nodes.len()).is_none());
            let full = MermaidEngine::new()
                .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
                .unwrap()
                .unwrap();
            let RenderSemanticModel::Kanban(full) = full.model() else {
                panic!("Kanban model")
            };
            let actual =
                render_kanban_diagram(view, &options, AsciiExecution::for_test(&policy)).unwrap();
            let expected = render_kanban_diagram(
                KanbanTerminalView::from_render(full),
                &options,
                AsciiExecution::for_test(&policy),
            )
            .unwrap();
            assert_eq!(actual, expected, "{source}");
        }
    }
}
