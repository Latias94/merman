use super::{anchors, frame, hints, previous_frame};
use crate::graph_layout::ir::{Axis, MeasuredGraph, SolvedGraph};
use crate::graph_layout::shoal_bridge;
use crate::layout_frame::GraphPlacement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::{
    DiagramFamilyId, Error, LayoutAdaptation, LayoutAdaptationObservation, LayoutExecution, Result,
};
use merman_layout_shoal::{LayoutScratch, RankConstraint};
use merman_render_core::graph_layout::shoal::{
    Constraints as BridgeConstraints, Placement, WidthPolicy,
};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct Constraints<'a> {
    pub(crate) flow_relative_nodes: &'a [(usize, Axis)],
    pub(crate) width_turn_group_directions: &'a [(u32, merman_layout_shoal::Direction)],
    pub(crate) split_incoming_ports: &'a [usize],
    pub(crate) edge_ports: &'a [(
        merman_layout_shoal::PortSideHint,
        merman_layout_shoal::PortSideHint,
    )],
    pub(crate) rank_constraints: &'a [RankConstraint],
    pub(crate) lane_order: &'a [u32],
    pub(crate) lane_boundaries: &'a [u32],
    pub(crate) capture_ranks: bool,
    pub(crate) allow_turn: bool,
    pub(crate) viewport_x_outset: f64,
    pub(crate) adaptive_centered_titles: bool,
    pub(crate) flush_top_left_titles: bool,
}

/// IDs are supplied in measured node and group order so persisted hints survive reindexing.
pub(crate) fn solve<'id>(
    graph: &MeasuredGraph,
    node_ids: impl ExactSizeIterator<Item = &'id str> + Clone,
    group_ids: impl ExactSizeIterator<Item = &'id str> + Clone,
    execution: Option<&LayoutExecution<'_>>,
    constraints: Constraints<'_>,
    work: &mut OperationLayoutWorkControl,
) -> Result<(SolvedGraph, GraphPlacement)> {
    let projected = BridgeConstraints {
        flow_relative_nodes: constraints.flow_relative_nodes,
        edge_ports: constraints.edge_ports,
        rank_constraints: constraints.rank_constraints,
        lane_order: constraints.lane_order,
        lane_boundaries: constraints.lane_boundaries,
        capture_ranks: constraints.capture_ranks,
        flush_top_left_titles: constraints.flush_top_left_titles,
        ..Default::default()
    };
    let scope_hints = shoal_bridge::ScopeHints {
        split_incoming_ports: constraints.split_incoming_ports,
        width_turn_group_directions: constraints.width_turn_group_directions,
        adaptive_centered_titles: constraints.adaptive_centered_titles,
    };
    let Some(execution) = execution else {
        let solved = shoal_bridge::solve(
            graph,
            Placement {
                constraints: projected,
                ..Placement::default()
            },
            scope_hints,
            &mut LayoutScratch::with_max_retained_bytes(0),
            work,
        )?;
        return Ok((solved, GraphPlacement::default()));
    };
    let fit_width = execution.adaptation == LayoutAdaptation::FitWidth;
    let viewport_outset = 2.0 * constraints.viewport_x_outset;
    let observe = |solved: &SolvedGraph| {
        fit_width.then(|| {
            LayoutAdaptationObservation::fit_width(
                execution.container_width,
                solved.bounds.width + viewport_outset,
            )
        })
    };
    let width = if fit_width {
        WidthPolicy::FitWidth {
            max_width: (execution.container_width - viewport_outset).max(1.0),
            allow_turn: constraints.allow_turn,
            turn_breakpoint: 640.0,
            fold_wide_ranks: execution.fold_wide_ranks,
        }
    } else {
        WidthPolicy::Natural
    };
    let family = execution.family_id().as_str();
    let previous = previous_frame(execution);
    let capture = execution.capture_shoal_frame;
    if (capture || previous.is_some())
        && (node_ids.len() != graph.nodes.len() || group_ids.len() != graph.groups.len())
    {
        return Err(Error::InvalidModel {
            message: "Shoal frame identities do not match the measured graph".into(),
        });
    }
    let anchors = if graph.groups.is_empty()
        && (capture
            || previous.is_some_and(|frame| frame.nodes.values().any(|n| n.position.is_some())))
    {
        Some(anchors::Components::new(
            graph,
            constraints.rank_constraints,
            node_ids.clone(),
            work,
        )?)
    } else {
        None
    };
    let hints = if let Some(previous) = previous {
        hints(
            graph,
            node_ids.clone(),
            group_ids.clone(),
            previous,
            anchors.as_ref(),
            work,
        )?
    } else {
        Vec::new()
    };
    let reuse_components = !fit_width && anchors.is_some();
    let placement = Placement {
        width,
        spacing: spacing_for(graph, execution),
        capture_ranks: capture,
        reuse_components,
        hints: &hints,
        incident_signatures: anchors
            .as_ref()
            .map_or(&[], anchors::Components::signatures),
        constraints: projected,
    };
    if !capture
        && execution.previous_shoal_frame.is_none()
        && placement.constraints.lane_order.is_empty()
        && let Some(pool) = execution.family.session().shoal_scratch()
    {
        let solved = pool
            .solve(|scratch| shoal_bridge::solve(graph, placement, scope_hints, scratch, work))?;
        let placement = GraphPlacement {
            adaptation: observe(&solved),
            frame: None,
        };
        return Ok((solved, placement));
    }
    let mut scratch = if reuse_components {
        execution.shoal_preview_scratch(previous)
    } else {
        LayoutScratch::with_max_retained_bytes(0)
    };
    let solved = shoal_bridge::solve(graph, placement, scope_hints, &mut scratch, work)?;
    let placement = GraphPlacement {
        adaptation: observe(&solved),
        frame: if capture {
            let mut frame = frame(graph, &solved, node_ids, group_ids, family, anchors, work)?;
            if scratch.retained_bytes() != 0 {
                frame.scratch = Some(Arc::new(Mutex::new(Some(scratch))));
            }
            Some(Arc::new(frame))
        } else {
            None
        },
    };
    Ok((solved, placement))
}

fn spacing_for(graph: &MeasuredGraph, execution: &LayoutExecution<'_>) -> Option<(f64, f64, f64)> {
    let config = execution.presentation_config?;
    let (sections, node_gap, rank_gap, component_is_node_gap): (&[&str], _, _, _) =
        match execution.family_id() {
            DiagramFamilyId::FLOWCHART | DiagramFamilyId::AGENTFLOW => {
                (&["flowchart"], "nodeSpacing", "rankSpacing", true)
            }
            DiagramFamilyId::CLASS | DiagramFamilyId::STATE | DiagramFamilyId::REQUIREMENT => (
                &["", "state", "flowchart"],
                "nodeSpacing",
                "rankSpacing",
                false,
            ),
            DiagramFamilyId::ER => (&["er"], "nodeSpacing", "rankSpacing", false),
            DiagramFamilyId::USECASE => (&["", "usecase"], "nodeSpacing", "rankSpacing", false),
            _ => return None,
        };
    let spacing = merman_layout_shoal::Spacing::default();
    let scale = execution.native_family_theme().map_or(1.0, |theme| {
        use merman_theme_contract::v2::Density;
        match theme.form.density {
            Density::Compact => 0.85,
            Density::Balanced => 1.0,
            Density::Airy => 1.2,
        }
    });
    let owns = |key| {
        sections.iter().any(|section| match *section {
            "" => config.explicit_config_owns_path(key),
            section => config.explicit_config_owns_path(&format!("{section}.{key}")),
        })
    };
    let node = if owns(node_gap) {
        graph.node_spacing
    } else {
        spacing.node * scale
    };
    let rank = if owns(rank_gap) {
        graph.rank_spacing
    } else {
        spacing.rank * scale
    };
    Some((
        node,
        rank,
        if component_is_node_gap {
            node
        } else {
            node.max(rank)
        },
    ))
}
