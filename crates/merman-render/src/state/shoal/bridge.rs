use super::MeasuredState;
use crate::graph_layout::ir::SolvedGraph;
use crate::graph_layout::placement::{layered, placement_for_solved, previous_order_hints};
use crate::graph_layout::shoal_bridge::{self, Placement, ScopeHints};
use crate::layout_frame::GraphPlacement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::{LayoutExecution, Result};
use merman_layout_shoal::LayoutScratch;
use merman_render_core::graph_layout::shoal::Constraints;

pub(super) fn solve(
    input: &MeasuredState<'_>,
    execution: &LayoutExecution<'_>,
    viewport_x_outset: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<(SolvedGraph, GraphPlacement)> {
    if input.group_packing.is_empty() {
        return layered::solve(
            &input.graph,
            input.leaves.iter().map(|(_, node)| node.id.as_str()),
            input.groups.iter().map(|group| group.node.id.as_str()),
            Some(execution),
            layered::Constraints {
                split_incoming_ports: &input.terminal_nodes,
                flow_relative_nodes: &input.flow_relative_nodes,
                width_turn_groups: &input.width_turn_groups,
                fixed_group_padding: &input.fixed_group_padding,
                resolved_spacing: Some(input.spacing),
                allow_turn: true,
                viewport_x_outset,
                ..Default::default()
            },
            work,
        );
    }

    // Region packing applies to compound Native Natural layouts. Their frame retains order hints.
    let node_ids = input.leaves.iter().map(|(_, node)| node.id.as_str());
    let group_ids = input.groups.iter().map(|group| group.node.id.as_str());
    let hints = previous_order_hints(
        &input.graph,
        node_ids.clone(),
        group_ids.clone(),
        execution,
        work,
    )?;
    let capture = execution.capture_shoal_frame;
    let placement = Placement {
        spacing: None,
        capture_ranks: capture,
        hints: &hints,
        constraints: Constraints {
            group_packing: &input.group_packing,
            ..Default::default()
        },
        ..Default::default()
    };
    let scope = ScopeHints {
        split_incoming_ports: &input.terminal_nodes,
        ..Default::default()
    };
    let solve = |scratch: &mut LayoutScratch| {
        shoal_bridge::solve(&input.graph, placement, scope, scratch, work)
    };
    let solved = if !capture
        && execution.previous_shoal_frame.is_none()
        && let Some(pool) = execution.family.session().shoal_scratch()
    {
        pool.solve(solve)?
    } else {
        solve(&mut LayoutScratch::with_max_retained_bytes(0))?
    };
    let placement =
        placement_for_solved(&input.graph, &solved, node_ids, group_ids, execution, work)?;
    Ok((solved, placement))
}
