//! Work admission for compound layout traversal, planning, and processor rounds.

use super::{PipelineResult, ProcessorKind, processor_work::local_graph_work_units};
use crate::compound::source_ported_cross_hierarchy_segment_count;
use crate::graph::LGraph;
#[cfg(test)]
use crate::work::NoopWorkControl;
use crate::work::{WorkControl, WorkError, checked_add, checked_mul, checked_sum};

pub(super) fn local_hierarchy_work_units(graph: &LGraph) -> Result<usize, WorkError> {
    Ok(checked_sum([
        local_graph_work_units(graph)?,
        graph.hierarchy_edges.len(),
        graph.cross_hierarchy_edges.len(),
    ])?
    .max(1))
}

/// Fold a hierarchy estimate while checking every admitted traversal-stack prefix.
///
/// Root-local work is computed without allocation so arithmetic overflow keeps its former
/// priority over a caller interruption. Child references are reserved as one unit each, checked
/// as a batch, and only then appended to the traversal stack. The final caller still charges one
/// complete tranche, so a failed preflight never advances the public budget.
fn preflight_hierarchy_fold_work_units<State>(
    graph: &LGraph,
    work_control: &mut dyn WorkControl,
    state: &mut State,
    mut discover_graph: impl FnMut(&LGraph, &mut State) -> Result<(), WorkError>,
    mut local_work_units: impl FnMut(&LGraph) -> Result<usize, WorkError>,
    mut admitted_work_units: impl FnMut(usize, &State) -> Result<usize, WorkError>,
) -> Result<usize, WorkError> {
    discover_graph(graph, state)?;
    let mut total = local_work_units(graph)?;
    work_control.check(admitted_work_units(total, state)?)?;

    let mut stack = Vec::new();
    reserve_hierarchy_children(
        graph,
        &mut stack,
        &mut total,
        work_control,
        state,
        &mut discover_graph,
        &mut admitted_work_units,
    )?;
    while let Some(current) = stack.pop() {
        let current_work = local_work_units(current)?;
        let remaining_work = current_work
            .checked_sub(1)
            .ok_or(WorkError::ArithmeticOverflow)?;
        total = checked_add(total, remaining_work)?;
        work_control.check(admitted_work_units(total, state)?)?;
        reserve_hierarchy_children(
            current,
            &mut stack,
            &mut total,
            work_control,
            state,
            &mut discover_graph,
            &mut admitted_work_units,
        )?;
    }
    admitted_work_units(total, state)
}

#[allow(clippy::too_many_arguments)]
fn reserve_hierarchy_children<'a, State>(
    graph: &'a LGraph,
    stack: &mut Vec<&'a LGraph>,
    total: &mut usize,
    work_control: &mut dyn WorkControl,
    state: &mut State,
    discover_graph: &mut impl FnMut(&LGraph, &mut State) -> Result<(), WorkError>,
    admitted_work_units: &mut impl FnMut(usize, &State) -> Result<usize, WorkError>,
) -> Result<(), WorkError> {
    let mut child_count = 0usize;
    for nested in graph
        .layerless_nodes
        .iter()
        .filter_map(|node| node.nested_graph.as_deref())
    {
        discover_graph(nested, state)?;
        child_count = checked_add(child_count, 1)?;
    }
    if child_count == 0 {
        return Ok(());
    }

    *total = checked_add(*total, child_count)?;
    work_control.check(admitted_work_units(*total, state)?)?;
    stack.reserve(child_count);
    stack.extend(
        graph
            .layerless_nodes
            .iter()
            .filter_map(|node| node.nested_graph.as_deref()),
    );
    Ok(())
}

fn preflight_hierarchy_work_units(
    graph: &LGraph,
    work_control: &mut dyn WorkControl,
    local_work_units: impl FnMut(&LGraph) -> Result<usize, WorkError>,
) -> Result<usize, WorkError> {
    preflight_hierarchy_fold_work_units(
        graph,
        work_control,
        &mut (),
        |_, ()| Ok(()),
        local_work_units,
        |total, ()| Ok(total),
    )
}

fn hierarchy_work_units_with_preflight(
    graph: &LGraph,
    work_control: &mut dyn WorkControl,
) -> Result<usize, WorkError> {
    preflight_hierarchy_work_units(graph, work_control, local_hierarchy_work_units)
}

#[cfg(test)]
pub(super) fn hierarchy_work_units(graph: &LGraph) -> Result<usize, WorkError> {
    let mut work_control = NoopWorkControl;
    hierarchy_work_units_with_preflight(graph, &mut work_control)
}

pub(super) fn local_hierarchy_arena_plan_work_units(graph: &LGraph) -> Result<usize, WorkError> {
    let nested_graph_count = graph
        .layerless_nodes
        .iter()
        .filter(|node| node.nested_graph.is_some())
        .count();

    // One discovery unit is reserved by `preflight_hierarchy_work_units`. The complete local
    // contribution covers the node scan, parent links, arena entry, algorithm binding, and
    // reusable graph slot without depending on hierarchy depth.
    checked_sum([4, graph.layerless_nodes.len(), nested_graph_count])
}

fn hierarchy_arena_plan_work_units_with_preflight(
    graph: &LGraph,
    work_control: &mut dyn WorkControl,
) -> Result<usize, WorkError> {
    preflight_hierarchy_work_units(graph, work_control, local_hierarchy_arena_plan_work_units)
}

#[cfg(test)]
pub(super) fn hierarchy_arena_plan_work_units(graph: &LGraph) -> Result<usize, WorkError> {
    let mut work_control = NoopWorkControl;
    hierarchy_arena_plan_work_units_with_preflight(graph, &mut work_control)
}

fn compound_graph_round_work_units(graph_count: usize) -> Result<usize, WorkError> {
    let nested_graph_count = graph_count.saturating_sub(1);
    // Every round dispatches each graph once and moves every nested graph out of and back into its
    // parent exactly once. Reusable arena slots are allocated by the one-time plan tranche, so no
    // per-round slot initialization is charged here.
    checked_sum([graph_count, checked_mul(nested_graph_count, 2)?])
}

pub(super) fn local_compound_preprocess_work_units(graph: &LGraph) -> Result<usize, WorkError> {
    let mut segment_count = 0usize;
    let mut label_count = 0usize;
    for edge in &graph.hierarchy_edges {
        segment_count = checked_add(
            segment_count,
            source_ported_cross_hierarchy_segment_count(
                edge.source_node_id.as_str(),
                edge.target_node_id.as_str(),
                &edge.source_path,
                &edge.target_path,
            )?,
        )?;
        label_count = checked_add(label_count, edge.labels.len())?;
    }

    checked_sum([
        checked_mul(local_hierarchy_work_units(graph)?, 4)?,
        segment_count,
        label_count,
    ])
}

fn compound_preprocess_work_units_with_preflight(
    graph: &LGraph,
    work_control: &mut dyn WorkControl,
) -> Result<usize, WorkError> {
    preflight_hierarchy_work_units(graph, work_control, local_compound_preprocess_work_units)
}

pub(crate) fn charge_hierarchy_work(
    graph: &LGraph,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<()> {
    let work_units = hierarchy_work_units_with_preflight(graph, work_control)?;
    work_control.charge(work_units)?;
    Ok(())
}

pub(super) fn charge_hierarchy_arena_plan_work(
    graph: &LGraph,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<()> {
    let work_units = hierarchy_arena_plan_work_units_with_preflight(graph, work_control)?;
    work_control.charge(work_units)?;
    Ok(())
}

pub(super) fn charge_compound_graph_round_work(
    graph_count: usize,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<()> {
    let work_units = compound_graph_round_work_units(graph_count)?;
    work_control.check(work_units)?;
    work_control.charge(work_units)?;
    Ok(())
}

pub(super) fn charge_hierarchy_processor_work(
    graph: &LGraph,
    kind: ProcessorKind,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<()> {
    let work_units = hierarchy_processor_work_units_with_preflight(graph, kind, 0, work_control)?;
    work_control.charge(work_units)?;
    Ok(())
}

pub(super) fn hierarchy_processor_work_units_with_preflight(
    graph: &LGraph,
    kind: ProcessorKind,
    extra_base_copies: usize,
    work_control: &mut dyn WorkControl,
) -> Result<usize, WorkError> {
    let hierarchical_sweep = matches!(
        kind,
        ProcessorKind::LayerSweepCrossingMinimizerBarycenter
            | ProcessorKind::LayerSweepCrossingMinimizerOneSidedGreedySwitch
            | ProcessorKind::LayerSweepCrossingMinimizerTwoSidedGreedySwitch
    );
    let mut prefix = (1usize, 0usize);
    preflight_hierarchy_fold_work_units(
        graph,
        work_control,
        &mut prefix,
        |current, (max_thoroughness, edge_count)| {
            if hierarchical_sweep {
                *max_thoroughness = (*max_thoroughness).max(current.options.thoroughness.max(1));
                *edge_count = checked_add(*edge_count, current.edges.len())?;
            }
            Ok(())
        },
        local_hierarchy_work_units,
        |base, (max_thoroughness, edge_count)| {
            let processor_multiplier = if hierarchical_sweep {
                checked_mul(*max_thoroughness, (*edge_count).max(1))?
            } else {
                1
            };
            checked_mul(base, checked_add(processor_multiplier, extra_base_copies)?)
        },
    )
}

#[cfg(test)]
pub(super) fn hierarchy_processor_work_units(
    graph: &LGraph,
    kind: ProcessorKind,
) -> Result<usize, WorkError> {
    let mut work_control = NoopWorkControl;
    hierarchy_processor_work_units_with_preflight(graph, kind, 0, &mut work_control)
}

pub(super) fn charge_compound_preprocess_work(
    graph: &LGraph,
    work_control: &mut dyn WorkControl,
) -> PipelineResult<()> {
    let work_units = compound_preprocess_work_units_with_preflight(graph, work_control)?;
    work_control.charge(work_units)?;
    Ok(())
}
