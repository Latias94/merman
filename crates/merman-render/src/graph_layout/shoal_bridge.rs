//! Connects shared Shoal geometry to the render operation's solve stage.

use super::ir::MeasuredGraph;
use crate::Result;
use crate::layout_work::OperationLayoutWorkControl;
use merman_layout_shoal as shoal;
pub(crate) use merman_render_core::graph_layout::shoal::{NodeHint, OrderHint, Placement};
use merman_render_core::graph_layout::shoal::{
    project_input, project_output, project_output_with_group_insets,
};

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
    pub(crate) preserve_node_spacing_in_fit_width: bool,
    pub(crate) preserve_rank_spacing_in_fit_width: bool,
    pub(crate) preserve_group_padding_in_fit_width: bool,
    pub(crate) turned_vertical_rank_spacing: Option<f64>,
    pub(crate) strict_lane_routing: bool,
    pub(crate) capture_group_insets: bool,
}

impl ScopeHints<'_> {
    pub(crate) fn configure(self, options: &mut shoal::Options) {
        options.group_policy.adaptive_centered_titles = self.adaptive_centered_titles;
        options.preserve_node_spacing_in_fit_width = self.preserve_node_spacing_in_fit_width;
        options.preserve_rank_spacing_in_fit_width = self.preserve_rank_spacing_in_fit_width;
        options.preserve_group_padding_in_fit_width = self.preserve_group_padding_in_fit_width;
        options.turned_vertical_rank_spacing = self.turned_vertical_rank_spacing;
        options.strict_lane_routing = self.strict_lane_routing;
    }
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
    let mut options = placement.options_for(measured);
    hints.configure(&mut options);
    #[cfg(all(
        test,
        feature = "diagram-flowchart",
        feature = "layout-dagre",
        feature = "layout-elk"
    ))]
    kernel_bench::capture(measured, options);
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
    if hints.capture_group_insets
        && !graph.groups.is_empty()
        && matches!(options.width_policy, shoal::WidthPolicy::FitWidth { .. })
    {
        let (solved, insets) = crate::layout_work::measure_layout_solve!(
            shoal::LayoutGeometry::fit_width_with_group_insets(&graph, &options, scratch, work)
        )
        .map_err(|error| work.map_shoal_error(error))?;
        return project_output_with_group_insets(measured, solved, &insets, work);
    }
    let solved = crate::layout_work::measure_layout_solve!(shoal::layout_geometry_with_control(
        &graph, &options, scratch, work
    ))
    .map_err(|error| work.map_shoal_error(error))?;
    project_output(measured, solved, work)
}
