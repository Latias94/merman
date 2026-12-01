use super::{anchors, frame, hints, previous_frame};
use crate::graph_layout::ir::{Axis, Direction, MeasuredGraph, SolvedGraph};
use crate::graph_layout::shoal_bridge::{self, GroupDirectionHint};
use crate::layout_frame::GraphPlacement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::{
    DiagramFamilyId, Error, LayoutAdaptation, LayoutAdaptationObservation, LayoutExecution, Result,
};
use merman_layout_shoal::{LayoutScratch, RankConstraint, ShapeContourHint};
use merman_render_core::graph_layout::shoal::{
    Constraints as BridgeConstraints, Placement, WidthPolicy, project_input, project_output,
};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct Constraints<'a> {
    pub(crate) flow_relative_nodes: &'a [(usize, Axis)],
    pub(crate) width_turn_groups: &'a [GroupDirectionHint],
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
    /// Locks the solve to a previously settled flow direction without re-trying cross-axis turns.
    ///
    /// Under `FitWidth`, this preserves spacing tightening, group tightening, and rank folding
    /// (`WidthPolicy::FitWidth { allow_turn: false, .. }`) while transforming upright port spans,
    /// flow-relative contours, and horizontal child groups to match `adaptive::turn_down`. Callers
    /// supply `edge_ports` already expressed in the locked direction.
    pub(crate) locked_direction: Option<Direction>,
}

fn direction_axis(direction: Direction) -> Axis {
    match direction {
        Direction::Down | Direction::Up => Axis::Vertical,
        Direction::Right | Direction::Left => Axis::Horizontal,
    }
}

fn align_node_flow(node: &mut merman_layout_shoal::NodeSpec, direction: Direction) {
    let axis = direction_axis(direction);
    if node
        .flow_relative_axis
        .is_some_and(|measured| measured != axis)
    {
        std::mem::swap(&mut node.size.width, &mut node.size.height);
        std::mem::swap(&mut node.port_span, &mut node.perpendicular_port_span);
        if let ShapeContourHint::Rounded { rx, ry } = &mut node.contour {
            std::mem::swap(rx, ry);
        }
        if let ShapeContourHint::OffsetDiamond { x, y } = &mut node.contour {
            std::mem::swap(x, y);
        }
        node.flow_relative_axis = Some(axis);
    }
}

fn opposite_direction(direction: Direction) -> Direction {
    match direction {
        Direction::Down => Direction::Up,
        Direction::Up => Direction::Down,
        Direction::Right => Direction::Left,
        Direction::Left => Direction::Right,
    }
}

fn authored_group_directions(
    graph: &merman_layout_shoal::Graph,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<Direction>> {
    let count = graph.groups.len();
    work.charge_adapter(count)?;
    let mut resolved = work.try_vec_with_capacity(count)?;
    resolved.extend(graph.groups.iter().map(|group| group.direction));
    for lane in &graph.lane_order {
        work.charge_adapter(1)?;
        if let Some(slot) = resolved.get_mut(lane.0 as usize) {
            *slot = Some(graph.direction);
        }
    }
    let mut output = work.try_vec_with_capacity(count)?;
    for start in 0..count {
        work.charge_adapter(1)?;
        let mut cursor = Some(start);
        let mut direction = graph.direction;
        for _ in 0..=count {
            let Some(index) = cursor else {
                break;
            };
            if let Some(explicit) = resolved.get(index).copied().flatten() {
                direction = explicit;
                break;
            }
            cursor = graph
                .groups
                .get(index)
                .and_then(|group| group.parent)
                .map(|parent| parent.0 as usize);
        }
        output.push(direction);
    }
    Ok(output)
}

fn apply_locked_direction(
    projected: &mut merman_layout_shoal::Graph,
    options: &mut merman_layout_shoal::Options,
    direction: Direction,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    let original = projected.direction;
    if direction == original {
        return Ok(());
    }
    let cross_axis = direction_axis(direction) != direction_axis(original);
    if !cross_axis {
        projected.direction = direction;
        return Ok(());
    }
    options.group_policy.inherit_crossed_direction = false;
    let flat = projected.groups.is_empty();
    let group_directions = if flat {
        Vec::new()
    } else {
        authored_group_directions(projected, work)?
    };
    let node_axis = |node: &merman_layout_shoal::NodeSpec| {
        direction_axis(
            node.parent
                .and_then(|id| group_directions.get(id.0 as usize).copied())
                .unwrap_or(original),
        )
    };
    projected.direction = direction;
    work.charge_adapter(projected.nodes.len())?;
    for node in &mut projected.nodes {
        work.charge_adapter(0)?;
        let primary = node.port_span;
        node.port_span = node.perpendicular_port_span.or(primary);
        node.perpendicular_port_span = primary.or_else(|| {
            node.port_span
                .filter(|_| node_axis(node) == direction_axis(original))
                .map(|_| {
                    let extent = match direction_axis(direction) {
                        Axis::Vertical => node.size.height,
                        Axis::Horizontal => node.size.width,
                    };
                    (extent - 2.0 * options.spacing.corner_clearance).max(0.0)
                })
        });
        if flat {
            align_node_flow(node, direction);
        }
    }
    let lanes = !projected.lane_order.is_empty();
    let opposite = opposite_direction(direction);
    work.charge_adapter(projected.groups.len())?;
    for group in &mut projected.groups {
        work.charge_adapter(0)?;
        if lanes && group.parent.is_none() {
            if let Some(title) = &mut group.title {
                std::mem::swap(&mut title.width, &mut title.height);
            }
            std::mem::swap(&mut group.min_size.width, &mut group.min_size.height);
            let merman_layout_shoal::Insets {
                top,
                right,
                bottom,
                left,
            } = group.padding;
            let (before, after) = if original == Direction::Right {
                (left, right)
            } else {
                (right, left)
            };
            group.padding = merman_layout_shoal::Insets {
                top: before,
                right: bottom,
                bottom: after,
                left: top,
            };
            group.direction = Some(direction);
            continue;
        }
        if let Some(width_turn) = group.width_turn_direction {
            group.direction = Some(width_turn);
        } else if let Some(group_dir) = group.direction
            && direction_axis(group_dir) == direction_axis(original)
        {
            group.direction = Some(if group_dir == original {
                direction
            } else {
                opposite
            });
        }
    }
    Ok(())
}

fn solve_with_optional_lock(
    graph: &MeasuredGraph,
    placement: Placement<'_>,
    scope_hints: shoal_bridge::ScopeHints<'_>,
    locked_direction: Option<Direction>,
    scratch: &mut LayoutScratch,
    work: &mut OperationLayoutWorkControl,
) -> Result<SolvedGraph> {
    let Some(direction) = locked_direction else {
        return shoal_bridge::solve(graph, placement, scope_hints, scratch, work);
    };
    let mut options = placement.options_for(graph);
    options.group_policy.adaptive_centered_titles = scope_hints.adaptive_centered_titles;
    let mut projected = project_input(graph, &placement, work)?;
    if !scope_hints.split_incoming_ports.is_empty() {
        work.charge_adapter(scope_hints.split_incoming_ports.len())?;
        for &index in scope_hints.split_incoming_ports {
            work.charge_adapter(0)?;
            let node = projected
                .nodes
                .get_mut(index)
                .ok_or_else(|| Error::InvalidModel {
                    message: "Shoal split port hint does not match a measured node occurrence"
                        .into(),
                })?;
            node.split_incoming_ports = true;
        }
    }
    if !scope_hints.width_turn_groups.is_empty() {
        work.charge_adapter(scope_hints.width_turn_groups.len())?;
        for hint in scope_hints.width_turn_groups {
            work.charge_adapter(0)?;
            let group = projected
                .groups
                .get_mut(hint.ordinal as usize)
                .ok_or_else(|| Error::InvalidModel {
                    message:
                        "Shoal width-turn direction does not match a measured group occurrence"
                            .into(),
                })?;
            group.width_turn_direction = Some(hint.width_turn_direction);
            group.flow_relative_children_follow_parent = hint.flow_relative_children_follow_parent;
        }
    }
    apply_locked_direction(&mut projected, &mut options, direction, work)?;
    let solved = crate::layout_work::measure_layout_solve!(
        merman_layout_shoal::layout_geometry_with_control(&projected, &options, scratch, work)
    )
    .map_err(|error| work.map_shoal_error(error))?;
    project_output(graph, solved, work)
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
    let locked_direction = constraints.locked_direction;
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
        width_turn_groups: constraints.width_turn_groups,
        adaptive_centered_titles: constraints.adaptive_centered_titles,
    };
    let Some(execution) = execution else {
        let solved = solve_with_optional_lock(
            graph,
            Placement {
                constraints: projected,
                ..Placement::default()
            },
            scope_hints,
            locked_direction,
            &mut LayoutScratch::with_max_retained_bytes(0),
            work,
        )?;
        return Ok((solved, GraphPlacement::default()));
    };
    let fit_width = execution.adaptation == LayoutAdaptation::FitWidth;
    let viewport_outset = 2.0 * constraints.viewport_x_outset;
    let max_width = (execution.container_width - viewport_outset).max(1.0);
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
            max_width,
            allow_turn: locked_direction.is_none() && constraints.allow_turn,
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
        let solved = pool.solve(|scratch| {
            solve_with_optional_lock(
                graph,
                placement,
                scope_hints,
                locked_direction,
                scratch,
                work,
            )
        })?;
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
    let solved = solve_with_optional_lock(
        graph,
        placement,
        scope_hints,
        locked_direction,
        &mut scratch,
        work,
    )?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::RenderEnvironment;
    use crate::family::FamilyExecutionView;
    use crate::graph_layout::ir::{
        Endpoint, Marker, MeasuredEdge, MeasuredNode, RoutingStyle, Size,
    };
    use crate::layout_backend::GraphLayoutBackend;
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};
    use crate::{LayoutAdaptation, LayoutOptions};

    #[test]
    fn locked_direction_cross_axis_swaps_port_spans_aligns_flow_and_turns_groups() {
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let mut work = OperationLayoutWorkControl::new(meter);

        // Flat graph: upright box swaps port spans; flow-relative bar swaps size & contour and
        // preserves its primary port span along the rotated contour.
        let mut upright = merman_layout_shoal::NodeSpec::new(
            Size {
                width: 120.0,
                height: 40.0,
            },
            0,
        );
        upright.port_span = Some(40.0);
        upright.perpendicular_port_span = Some(120.0);

        let mut bar = merman_layout_shoal::NodeSpec::new(
            Size {
                width: 10.0,
                height: 80.0,
            },
            1,
        );
        bar.port_span = Some(80.0);
        bar.perpendicular_port_span = Some(10.0);
        bar.flow_relative_axis = Some(Axis::Horizontal);
        bar.contour = ShapeContourHint::Rounded { rx: 2.0, ry: 5.0 };

        let mut flat = merman_layout_shoal::Graph::default();
        flat.direction = Direction::Right;
        flat.nodes = vec![upright, bar];
        let mut options = merman_layout_shoal::Options::default();
        options.group_policy.inherit_crossed_direction = true;

        apply_locked_direction(&mut flat, &mut options, Direction::Down, &mut work).unwrap();
        assert_eq!(flat.direction, Direction::Down);
        assert!(!options.group_policy.inherit_crossed_direction);
        assert_eq!(flat.nodes[0].port_span, Some(120.0));
        assert_eq!(flat.nodes[0].perpendicular_port_span, Some(40.0));
        assert_eq!(
            flat.nodes[1].size,
            Size {
                width: 80.0,
                height: 10.0
            }
        );
        assert_eq!(flat.nodes[1].port_span, Some(80.0));
        assert_eq!(flat.nodes[1].perpendicular_port_span, Some(10.0));
        assert_eq!(flat.nodes[1].flow_relative_axis, Some(Axis::Vertical));
        assert_eq!(
            flat.nodes[1].contour,
            ShapeContourHint::Rounded { rx: 5.0, ry: 2.0 }
        );

        // Compound graph: horizontal child groups turn with/opposite root; vertical stays vertical;
        // explicit width_turn_direction takes precedence.
        let mut same_h = merman_layout_shoal::GroupSpec::new(0);
        same_h.direction = Some(Direction::Right);
        let mut opp_h = merman_layout_shoal::GroupSpec::new(1);
        opp_h.direction = Some(Direction::Left);
        let mut vertical = merman_layout_shoal::GroupSpec::new(2);
        vertical.direction = Some(Direction::Up);
        let mut overridden = merman_layout_shoal::GroupSpec::new(3);
        overridden.direction = Some(Direction::Right);
        overridden.width_turn_direction = Some(Direction::Right);

        let mut compound = merman_layout_shoal::Graph::default();
        compound.direction = Direction::Right;
        compound.nodes = vec![upright];
        compound.groups = vec![same_h, opp_h, vertical, overridden];
        let mut options = merman_layout_shoal::Options::default();
        apply_locked_direction(&mut compound, &mut options, Direction::Down, &mut work).unwrap();
        assert_eq!(compound.groups[0].direction, Some(Direction::Down));
        assert_eq!(compound.groups[1].direction, Some(Direction::Up));
        assert_eq!(compound.groups[2].direction, Some(Direction::Up));
        assert_eq!(compound.groups[3].direction, Some(Direction::Right));
        work.finish().unwrap();
    }

    #[test]
    fn locked_direction_fit_width_preserves_spacing_tightening_and_rank_folding() {
        let size = Size {
            width: 110.0,
            height: 50.0,
        };
        let graph = MeasuredGraph {
            direction: Direction::Down,
            routing: RoutingStyle::Orthogonal,
            node_spacing: 44.0,
            rank_spacing: 48.0,
            component_spacing: 50.0,
            inherit_crossed_group_direction: true,
            nodes: (0..6)
                .map(|seq| MeasuredNode::new(size, seq, None))
                .collect(),
            groups: Vec::new(),
            edges: (1..6)
                .map(|target| MeasuredEdge {
                    source: Endpoint::Node(0),
                    target: Endpoint::Node(target),
                    min_rank_span: 1,
                    weight: 1.0,
                    label: None,
                    start_label: None,
                    end_label: None,
                    start_marker: Marker::default(),
                    end_marker: Marker::default(),
                })
                .collect(),
        };
        let node_ids = ["R", "A", "B", "C", "D", "E"];

        let run = |adaptation, locked_direction| {
            let session = RenderEnvironment::deterministic()
                .with_resource_policy(RenderResourcePolicy::unbounded_for_trusted_input())
                .begin_session()
                .unwrap();
            let options = LayoutOptions::headless_svg_defaults()
                .with_adaptation(adaptation)
                .with_container_size(340.0, 600.0);
            let family = FamilyExecutionView::for_test(
                &session,
                DiagramFamilyId::CLASS,
                GraphLayoutBackend::Shoal,
            );
            let execution = LayoutExecution::new(&options, family, None);
            let meter = Arc::new(OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input(),
            ));
            let mut work = OperationLayoutWorkControl::new(meter);
            let (solved, _) = solve(
                &graph,
                node_ids.iter().copied(),
                std::iter::empty(),
                Some(&execution),
                Constraints {
                    locked_direction,
                    ..Default::default()
                },
                &mut work,
            )
            .unwrap();
            work.finish().unwrap();
            solved
        };

        let natural = run(LayoutAdaptation::None, None);
        let adaptive = run(LayoutAdaptation::FitWidth, None);
        let locked = run(LayoutAdaptation::FitWidth, Some(Direction::Down));
        assert!(
            adaptive.bounds.width < natural.bounds.width,
            "expected FitWidth ({}) to narrow natural width ({})",
            adaptive.bounds.width,
            natural.bounds.width
        );
        assert!(
            (locked.bounds.width - adaptive.bounds.width).abs() < 1e-6,
            "locked FitWidth ({}) must preserve tightening/folding ({})",
            locked.bounds.width,
            adaptive.bounds.width
        );
    }
}
