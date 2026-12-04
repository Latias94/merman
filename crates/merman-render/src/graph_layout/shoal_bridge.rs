//! Connects shared Shoal geometry to the render operation's solve stage.

use super::ir::MeasuredGraph;
use crate::Result;
use crate::layout_work::OperationLayoutWorkControl;
use merman_layout_shoal as shoal;
pub(crate) use merman_render_core::graph_layout::shoal::{NodeHint, OrderHint, Placement};
use merman_render_core::graph_layout::shoal::{project_input, project_output};

#[cfg(all(
    test,
    feature = "diagram-flowchart",
    feature = "layout-dagre",
    feature = "layout-elk"
))]
use super::ir::{Endpoint, Marker, Size};
#[cfg(all(
    test,
    feature = "diagram-flowchart",
    feature = "layout-dagre",
    feature = "layout-elk"
))]
#[path = "kernel_bench.rs"]
mod kernel_bench;

#[derive(Clone, Copy, Default)]
pub(crate) struct ScopeHints<'a> {
    pub(crate) split_incoming_ports: &'a [usize],
    pub(crate) width_turn_groups: &'a [GroupDirectionHint],
    pub(crate) adaptive_centered_titles: bool,
    pub(crate) strict_lane_routing: bool,
    pub(crate) locked_direction: Option<shoal::Direction>,
}

#[derive(Clone, Copy)]
pub(crate) struct GroupDirectionHint {
    pub(crate) ordinal: u32,
    pub(crate) width_turn_direction: shoal::Direction,
    pub(crate) flow_relative_children_follow_parent: bool,
}

#[allow(
    dead_code,
    reason = "The shared layered placement solver calls this bridge."
)]
pub(crate) fn solve(
    measured: &MeasuredGraph,
    placement: Placement<'_>,
    hints: ScopeHints<'_>,
    scratch: &mut shoal::LayoutScratch,
    work: &mut OperationLayoutWorkControl,
) -> Result<super::ir::SolvedGraph> {
    solve_with(
        measured,
        placement,
        hints,
        scratch,
        work,
        |measured, graph, options, scratch, work| {
            let solved = crate::layout_work::measure_layout_solve!(
                shoal::layout_geometry_with_control(graph, options, scratch, work)
            )
            .map_err(|error| work.map_shoal_error(error))?;
            project_output(measured, solved, work)
        },
    )
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-agentflow"))]
pub(crate) fn solve_arena(
    measured: &MeasuredGraph,
    placement: Placement<'_>,
    hints: ScopeHints<'_>,
    scratch: &mut shoal::LayoutScratch,
    work: &mut OperationLayoutWorkControl,
) -> Result<merman_render_core::graph_layout::shoal::ArenaSolvedGraph> {
    solve_with(
        measured,
        placement,
        hints,
        scratch,
        work,
        |measured, graph, options, scratch, work| {
            let solved = crate::layout_work::measure_layout_solve!(
                shoal::layout_geometry_arena_with_control(graph, options, scratch, work)
            )
            .map_err(|error| work.map_shoal_error(error))?;
            merman_render_core::graph_layout::shoal::project_arena_output(measured, solved, work)
        },
    )
}

fn solve_with<T>(
    measured: &MeasuredGraph,
    mut placement: Placement<'_>,
    hints: ScopeHints<'_>,
    scratch: &mut shoal::LayoutScratch,
    work: &mut OperationLayoutWorkControl,
    project: impl FnOnce(
        &MeasuredGraph,
        &shoal::Graph,
        &shoal::Options,
        &mut shoal::LayoutScratch,
        &mut OperationLayoutWorkControl,
    ) -> Result<T>,
) -> Result<T> {
    let mut options = placement.options_for(measured);
    options.group_policy.adaptive_centered_titles = hints.adaptive_centered_titles;
    options.strict_lane_routing = hints.strict_lane_routing;
    let locked_ports = if hints.locked_direction.is_some() {
        // Explicit ports supplied by a retry already belong to the locked direction.
        let ports = std::mem::take(&mut placement.constraints.edge_ports);
        if !ports.is_empty() && ports.len() != measured.edges.len() {
            return Err(crate::Error::InvalidModel {
                message: "Shoal port hints do not match measured edge occurrences".into(),
            });
        }
        ports
    } else {
        &[]
    };
    let mut graph = project_input(measured, &placement, work)?;
    if !hints.split_incoming_ports.is_empty() {
        work.charge_adapter(hints.split_incoming_ports.len())?;
        for &index in hints.split_incoming_ports {
            work.charge_adapter(0)?;
            let node = graph
                .nodes
                .get_mut(index)
                .ok_or_else(|| crate::Error::InvalidModel {
                    message: "Shoal split port hint does not match a measured node occurrence"
                        .into(),
                })?;
            node.split_incoming_ports = true;
        }
    }
    if !hints.width_turn_groups.is_empty() {
        work.charge_adapter(hints.width_turn_groups.len())?;
        for hint in hints.width_turn_groups {
            work.charge_adapter(0)?;
            let group = graph.groups.get_mut(hint.ordinal as usize).ok_or_else(|| {
                crate::Error::InvalidModel {
                    message:
                        "Shoal width-turn direction does not match a measured group occurrence"
                            .into(),
                }
            })?;
            group.width_turn_direction = Some(hint.width_turn_direction);
            group.flow_relative_children_follow_parent = hint.flow_relative_children_follow_parent;
        }
    }
    if let Some(direction) = hints.locked_direction {
        shoal::turn_graph_to_direction(&mut graph, &mut options, direction, work)
            .map_err(|error| work.map_shoal_error(error))?;
        work.charge_adapter(locked_ports.len())?;
        for (edge, &(source, target)) in graph.edges.iter_mut().zip(locked_ports) {
            work.charge_adapter(0)?;
            edge.source_port = source;
            edge.target_port = target;
        }
    }
    #[cfg(all(
        test,
        feature = "diagram-flowchart",
        feature = "layout-dagre",
        feature = "layout-elk"
    ))]
    kernel_bench::capture(measured, options);
    project(measured, &graph, &options, scratch, work)
}
