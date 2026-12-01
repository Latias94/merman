use super::MeasuredState;
use crate::graph_layout::ir::{Direction, MeasuredGraph, SolvedGraph};
use crate::graph_layout::placement::layered;
use crate::graph_layout::shoal_bridge::{self, NodeHint, OrderHint, Placement, ScopeHints};
use crate::layout_frame::{GraphPlacement, ShoalFrameNode};
use crate::layout_work::OperationLayoutWorkControl;
use crate::{Error, LayoutExecution, Result, ShoalLayoutFrame};
use merman_layout_shoal::{LayoutScratch, Spacing};
use merman_render_core::graph_layout::shoal::Constraints;
use merman_theme_contract::v2::Density;
use rustc_hash::FxHashMap;
use std::collections::BTreeMap;
use std::sync::Arc;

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
                allow_turn: true,
                viewport_x_outset,
                ..Default::default()
            },
            work,
        );
    }

    // Region packing applies to compound Native Natural layouts. Their frame retains order hints.
    let family = execution.family_id().as_str();
    let previous = execution
        .previous_shoal_frame
        .as_deref()
        .filter(|frame| frame.family == family && !frame.nodes.is_empty());
    let hints = previous
        .map(|frame| preview_hints(input, frame, work))
        .transpose()?
        .unwrap_or_default();
    let capture = execution.capture_shoal_frame;
    let placement = Placement {
        spacing: spacing(&input.graph, execution),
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
    let frame = capture
        .then(|| capture_frame(input, &solved, family, work))
        .transpose()?;
    Ok((
        solved,
        GraphPlacement {
            frame,
            adaptation: None,
        },
    ))
}

fn spacing(graph: &MeasuredGraph, execution: &LayoutExecution<'_>) -> Option<(f64, f64, f64)> {
    let config = execution.presentation_config?;
    let defaults = Spacing::default();
    let scale = execution
        .native_family_theme()
        .map_or(1.0, |theme| match theme.form.density {
            Density::Compact => 0.85,
            Density::Balanced => 1.0,
            Density::Airy => 1.2,
        });
    let resolve = |paths: [&str; 3], measured, default| {
        if paths
            .iter()
            .any(|path| config.explicit_config_owns_path(path))
        {
            measured
        } else {
            default * scale
        }
    };
    let node = resolve(
        ["nodeSpacing", "state.nodeSpacing", "flowchart.nodeSpacing"],
        graph.node_spacing,
        defaults.node,
    );
    let rank = resolve(
        ["rankSpacing", "state.rankSpacing", "flowchart.rankSpacing"],
        graph.rank_spacing,
        defaults.rank,
    );
    Some((node, rank, node.max(rank)))
}

fn preview_hints(
    input: &MeasuredState<'_>,
    previous: &ShoalLayoutFrame,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<Option<NodeHint>>> {
    let comparisons = previous.nodes.len().ilog2() as usize + 1;
    work.charge_adapter(work.checked_mul(input.leaves.len(), comparisons)?)?;
    work.charge_adapter(previous.groups.len())?;
    let mut previous_groups: FxHashMap<_, _> = work.try_hash_map(previous.groups.len())?;
    for (index, id) in previous.groups.iter().enumerate() {
        work.charge_adapter(id.len())?;
        previous_groups.insert(id.as_str(), index);
    }
    let mut parents = work.try_vec_with_capacity(input.groups.len())?;
    for group in &input.groups {
        let id = group.node.id.as_str();
        work.charge_adapter(id.len())?;
        parents.push(previous_groups.get(id).copied());
    }
    let mut hints = work.try_vec_with_capacity(input.leaves.len())?;
    for ((_, leaf), measured) in input.leaves.iter().zip(&input.graph.nodes) {
        work.charge_adapter(leaf.id.len())?;
        let hint = previous.nodes.get(&leaf.id).and_then(|node| {
            let same_parent = match (measured.parent, node.parent) {
                (None, None) => true,
                (Some(group), Some(previous_group)) => {
                    parents[group as usize] == Some(previous_group as usize)
                }
                _ => false,
            };
            same_parent.then(|| NodeHint {
                order: OrderHint {
                    rank: i32::try_from(node.rank).unwrap_or(i32::MAX),
                    cross_key: node.cross_key,
                },
                direction: node.direction.into(),
                position: None,
            })
        });
        hints.push(hint);
    }
    Ok(hints)
}

fn capture_frame(
    input: &MeasuredState<'_>,
    solved: &SolvedGraph,
    family: &str,
    work: &mut OperationLayoutWorkControl,
) -> Result<Arc<ShoalLayoutFrame>> {
    if solved.node_ranks.len() != input.leaves.len() {
        return Err(Error::InvalidModel {
            message: "Shoal omitted the requested node ranks".into(),
        });
    }
    let comparisons = input.leaves.len().checked_ilog2().unwrap_or(0) as usize + 1;
    work.charge_adapter(work.checked_mul(input.leaves.len(), comparisons)?)?;
    let mut groups = work.try_vec_with_capacity(input.groups.len())?;
    for group in &input.groups {
        work.charge_adapter(group.node.id.len())?;
        groups.push(group.node.id.clone());
    }
    let mut nodes = BTreeMap::new();
    for (((_, leaf), measured), (&rank, rect)) in input
        .leaves
        .iter()
        .zip(&input.graph.nodes)
        .zip(solved.node_ranks.iter().zip(&solved.nodes))
    {
        work.charge_adapter(leaf.id.len())?;
        let direction = measured.parent.map_or(solved.direction, |group| {
            solved.groups[group as usize].direction
        });
        let center = rect.center();
        let cross_key = match direction {
            Direction::Down | Direction::Up => center.x,
            Direction::Right | Direction::Left => center.y,
        };
        nodes.insert(
            leaf.id.clone(),
            ShoalFrameNode {
                parent: measured.parent,
                rank,
                cross_key,
                direction: direction.into(),
                position: None,
            },
        );
    }
    Ok(Arc::new(ShoalLayoutFrame {
        family: family.to_owned(),
        groups,
        nodes,
        scratch: None,
    }))
}
