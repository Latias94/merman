use super::{anchors, frame, hints, previous_frame};
use crate::graph_layout::ir::{Direction, MeasuredGraph, SolvedGraph};
use crate::graph_layout::shoal_bridge::{self, GroupDirectionHint};
use crate::layout_frame::GraphPlacement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::{
    DiagramFamilyId, Error, LayoutAdaptation, LayoutAdaptationObservation, LayoutExecution, Result,
};
use merman_layout_shoal::{Axis, LayoutScratch, RankConstraint};
use merman_model::presentation::PresentationConfig;
use merman_render_core::config::{config_f64, json_f64, json_value_is_truthy};
use merman_render_core::graph_layout::ResolvedMetric;
use merman_render_core::graph_layout::shoal::{
    Constraints as BridgeConstraints, Placement, WidthPolicy, project_input, project_output,
};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct Constraints<'a> {
    pub(crate) flow_relative_nodes: &'a [(usize, Axis)],
    pub(crate) width_turn_groups: &'a [GroupDirectionHint],
    pub(crate) fixed_group_padding: &'a [u32],
    pub(crate) split_incoming_ports: &'a [usize],
    pub(crate) edge_ports: &'a [(
        merman_layout_shoal::PortSideHint,
        merman_layout_shoal::PortSideHint,
    )],
    pub(crate) edge_shaft_widths: &'a [f64],
    pub(crate) rank_constraints: &'a [RankConstraint],
    pub(crate) lane_order: &'a [u32],
    pub(crate) lane_boundaries: &'a [u32],
    pub(crate) capture_ranks: bool,
    pub(crate) allow_turn: bool,
    pub(crate) viewport_x_outset: f64,
    pub(crate) fit_width_node_outsets: &'a [[f64; 2]],
    /// Family default when the candidate flows vertically and rank spacing is implicit.
    pub(crate) default_vertical_rank_spacing: Option<f64>,
    /// Family-owned compatibility resolution of authored node and rank spacing.
    pub(crate) authored_spacing: Option<[Option<f64>; 2]>,
    /// Final node and rank gaps when the family owns defaults and provenance together.
    pub(crate) resolved_spacing: Option<[ResolvedMetric; 2]>,
    pub(crate) adaptive_centered_titles: bool,
    pub(crate) flush_top_left_titles: bool,
    /// Locks the solve to a previously settled flow direction without re-trying cross-axis turns.
    ///
    /// Under `FitWidth`, this preserves spacing tightening, group tightening, and rank folding
    /// (`WidthPolicy::FitWidth { allow_turn: false, .. }`) while delegating cross-axis direction
    /// rotation to `merman_layout_shoal::turn_graph_to_direction`. Callers supply `edge_ports`
    /// already expressed in the locked direction.
    pub(crate) locked_direction: Option<Direction>,
}

fn apply_locked_direction(
    projected: &mut merman_layout_shoal::Graph,
    options: &mut merman_layout_shoal::Options,
    direction: Direction,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    merman_layout_shoal::turn_graph_to_direction(projected, options, direction, work)
        .map_err(|error| work.map_shoal_error(error))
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
    let edge_ports = placement.constraints.edge_ports;
    if !edge_ports.is_empty() && edge_ports.len() != graph.edges.len() {
        return Err(Error::InvalidModel {
            message: "Shoal port hints do not match measured edge occurrences".into(),
        });
    }
    let mut options = placement.options_for(graph);
    scope_hints.configure(&mut options);
    // Project with Auto edge ports first so `turn_graph_to_direction` does not double-rotate
    // caller-supplied `edge_ports` that are already expressed in `direction`.
    let mut placement_without_ports = placement;
    placement_without_ports.constraints.edge_ports = &[];
    let mut projected = project_input(graph, &placement_without_ports, work)?;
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
    if !edge_ports.is_empty() {
        work.charge_adapter(edge_ports.len())?;
        for (edge, &(source, target)) in projected.edges.iter_mut().zip(edge_ports) {
            work.charge_adapter(0)?;
            edge.source_port = source;
            edge.target_port = target;
        }
    }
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
        edge_shaft_widths: constraints.edge_shaft_widths,
        fit_width_node_outsets: constraints.fit_width_node_outsets,
        rank_constraints: constraints.rank_constraints,
        fixed_group_padding: constraints.fixed_group_padding,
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
        capture_group_insets: execution
            .is_some_and(|run| run.family_id() == DiagramFamilyId::STATE),
        strict_lane_routing: execution.is_some_and(|e| e.native_family_theme().is_some())
            && !constraints.lane_order.is_empty(),
        ..Default::default()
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
    let host_width = execution.container_width;
    let viewport_outset = 2.0 * constraints.viewport_x_outset;
    let content_budget = (host_width - viewport_outset).max(f64::MIN_POSITIVE);
    let observe = |solved: &SolvedGraph, work: &mut OperationLayoutWorkControl| {
        if !fit_width {
            return Ok(None);
        }
        let outsets = constraints.fit_width_node_outsets;
        if !outsets.is_empty() {
            work.charge_adapter(outsets.len())?;
        }
        let content_width = merman_layout_shoal::geom::width_with_node_outsets(
            solved.bounds.width,
            &solved.nodes,
            outsets,
        );
        let painted_width = if solved.nodes.is_empty() && solved.groups.is_empty() {
            0.0
        } else {
            content_width + viewport_outset
        };
        if !painted_width.is_finite() {
            return Err(work.record_arithmetic_overflow().into());
        }
        Ok::<_, Error>(Some(LayoutAdaptationObservation::fit_width(
            host_width,
            painted_width,
        )))
    };
    let width = if fit_width {
        WidthPolicy::fit_width_for_host(
            host_width,
            content_budget,
            locked_direction.is_none() && constraints.allow_turn,
            640.0,
            execution.fold_wide_ranks,
        )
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
    let spacing = spacing_for(graph, execution, &constraints);
    let scope_hints = shoal_bridge::ScopeHints {
        preserve_node_spacing_in_fit_width: spacing.is_some_and(|s| s.preserve_node_spacing),
        preserve_rank_spacing_in_fit_width: spacing.is_some_and(|s| s.preserve_rank_spacing),
        preserve_group_padding_in_fit_width: spacing.is_some_and(|s| s.preserve_group_padding),
        turned_vertical_rank_spacing: spacing.and_then(|s| s.turned_vertical_rank_spacing),
        ..scope_hints
    };
    let placement = Placement {
        width,
        spacing: spacing.map(|s| s.gaps),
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
            adaptation: observe(&solved, work)?,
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
        adaptation: observe(&solved, work)?,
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

#[derive(Clone, Copy)]
struct LayoutSpacing {
    gaps: (f64, f64, f64),
    preserve_node_spacing: bool,
    preserve_rank_spacing: bool,
    preserve_group_padding: bool,
    turned_vertical_rank_spacing: Option<f64>,
}

fn spacing_for(
    graph: &MeasuredGraph,
    execution: &LayoutExecution<'_>,
    constraints: &Constraints<'_>,
) -> Option<LayoutSpacing> {
    let config = execution.presentation_config?;
    let family = execution.family_id();
    if let Some([node, rank]) = constraints.resolved_spacing {
        let component = match family {
            DiagramFamilyId::FLOWCHART | DiagramFamilyId::AGENTFLOW => node.value,
            DiagramFamilyId::SWIMLANE => graph.component_spacing,
            _ => node.value.max(rank.value),
        };
        return Some(LayoutSpacing {
            gaps: (node.value, rank.value, component),
            preserve_node_spacing: node.explicit,
            preserve_rank_spacing: rank.explicit,
            preserve_group_padding: owns_group_padding(config, family),
            turned_vertical_rank_spacing: None,
        });
    }
    let sections: &[&str] = match family {
        DiagramFamilyId::FLOWCHART | DiagramFamilyId::AGENTFLOW => &["flowchart"],
        DiagramFamilyId::CLASS | DiagramFamilyId::STATE | DiagramFamilyId::REQUIREMENT => {
            &["", "state", "flowchart"]
        }
        DiagramFamilyId::ER => &["er"],
        DiagramFamilyId::USECASE => &["", "usecase"],
        _ => return None,
    };
    let spacing = merman_layout_shoal::Spacing::default();
    let native = execution.native_family_theme();
    let scale = native.map_or(1.0, |theme| {
        use merman_theme_contract::v2::Density;
        match theme.form.density {
            Density::Compact => 0.85,
            Density::Balanced => 1.0,
            Density::Airy => 1.2,
        }
    });
    let keys = ["nodeSpacing", "rankSpacing"];
    let [node, rank] = if let Some(authored) = constraints.authored_spacing {
        authored
    } else if native.is_none() && execution.adaptation == LayoutAdaptation::None {
        // Keep the measured compatibility values for the exact Classic path.
        std::array::from_fn(|i| {
            let owned = if family == DiagramFamilyId::AGENTFLOW {
                authored_gap(config, family, keys[i]).is_some()
            } else {
                sections
                    .iter()
                    .any(|section| owns_gap(config, section, keys[i]))
            };
            owned.then_some([graph.node_spacing, graph.rank_spacing][i])
        })
    } else {
        keys.map(|key| authored_gap(config, family, key))
    };
    let vertical_default = constraints
        .default_vertical_rank_spacing
        .filter(|_| rank.is_none())
        .map(|gap| gap * scale);
    let vertical = matches!(
        constraints.locked_direction.unwrap_or(graph.direction),
        Direction::Down | Direction::Up
    );
    let (vertical_rank, turned_vertical_rank_spacing) = if vertical {
        (vertical_default, None)
    } else {
        (None, vertical_default)
    };
    let preserve_node_spacing = node.is_some();
    let preserve_rank_spacing = rank.is_some() || vertical_rank.is_some();
    let node = node.unwrap_or(spacing.node * scale);
    let rank = rank.or(vertical_rank).unwrap_or(spacing.rank * scale);
    let component_is_node_gap = matches!(
        family,
        DiagramFamilyId::FLOWCHART | DiagramFamilyId::AGENTFLOW
    );
    Some(LayoutSpacing {
        gaps: (
            node,
            rank,
            if component_is_node_gap {
                node
            } else {
                node.max(rank)
            },
        ),
        preserve_node_spacing,
        preserve_rank_spacing,
        preserve_group_padding: owns_group_padding(config, family),
        turned_vertical_rank_spacing,
    })
}

fn owns_gap(config: &PresentationConfig, section: &str, key: &str) -> bool {
    if section.is_empty() {
        config.explicit_config_owns_path(key)
    } else {
        config.explicit_config_owns_path(&format!("{section}.{key}"))
    }
}

fn authored_gap(config: &PresentationConfig, family: DiagramFamilyId, key: &str) -> Option<f64> {
    let raw = |section: &str| {
        if section.is_empty() {
            config.get(key)
        } else {
            config.get(section)?.get(key)
        }
    };
    let compat_gap = |section| {
        let value = raw(section)?;
        (value.as_f64() != Some(0.0)).then_some((section, json_f64(value)?))
    };
    let (section, value) = match family {
        DiagramFamilyId::FLOWCHART => compat_gap("flowchart"),
        DiagramFamilyId::ER => compat_gap("er"),
        DiagramFamilyId::AGENTFLOW => ["", "agentflow"]
            .into_iter()
            .find_map(|section| {
                let value = raw(section)?;
                json_value_is_truthy(value).then_some((section, value))
            })
            .and_then(|(section, value)| Some((section, json_f64(value)?))),
        DiagramFamilyId::CLASS | DiagramFamilyId::STATE => {
            ["", "state"].into_iter().find_map(|section| {
                let value = json_f64(raw(section)?)?;
                (value != 0.0).then_some((section, value))
            })
        }
        DiagramFamilyId::USECASE => ["", "usecase"].into_iter().find_map(|section| {
            let value = raw(section)?.as_f64()?;
            (value.is_finite() && value >= 0.0).then_some((section, value))
        }),
        _ => None,
    }?;
    owns_gap(config, section, key).then_some(value)
}

fn owns_group_padding(config: &PresentationConfig, family: DiagramFamilyId) -> bool {
    let owns = |path: &[&str]| {
        config_f64(config, path).is_some() && config.explicit_config_owns_path(&path.join("."))
    };
    let title_margin = |side| owns(&["flowchart", "subGraphTitleMargin", side]);
    match family {
        DiagramFamilyId::CLASS => {
            owns(&["class", "padding"]) || title_margin("top") || title_margin("bottom")
        }
        DiagramFamilyId::STATE => owns(&["state", "padding"]),
        DiagramFamilyId::FLOWCHART | DiagramFamilyId::AGENTFLOW => {
            title_margin("top") || title_margin("bottom")
        }
        DiagramFamilyId::USECASE => {
            config.explicit_config_owns_path("flowchart.subGraphTitleMargin.top")
                && config
                    .get_path(&["flowchart", "subGraphTitleMargin", "top"])
                    .and_then(serde_json::Value::as_f64)
                    .is_some_and(|margin| margin.is_finite() && margin >= 0.0)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::RenderEnvironment;
    use crate::family::FamilyExecutionView;
    use crate::graph_layout::ir::{
        Endpoint, Marker, MeasuredEdge, MeasuredGroup, MeasuredNode, RoutingStyle, Size,
        TitlePosition,
    };
    use crate::layout_backend::GraphLayoutBackend;
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId};
    use crate::{LayoutAdaptation, LayoutOptions};
    use merman_layout_shoal::{GroupId, Insets, PortSideHint, ShapeContourHint, Side};

    #[test]
    fn classic_shoal_preserves_owned_agentflow_spacing() {
        let graph = MeasuredGraph {
            direction: Direction::Down,
            routing: RoutingStyle::Orthogonal,
            node_spacing: 112.0,
            rank_spacing: 136.0,
            component_spacing: 50.0,
            inherit_crossed_group_direction: true,
            nodes: Vec::new(),
            groups: Vec::new(),
            edges: Vec::new(),
        };
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let options =
            LayoutOptions::headless_svg_defaults().with_adaptation(LayoutAdaptation::None);
        let family = FamilyExecutionView::for_test(
            &session,
            DiagramFamilyId::AGENTFLOW,
            GraphLayoutBackend::Shoal,
        );
        let defaults = merman_layout_shoal::Spacing::default();
        for (raw, expected) in [
            (
                serde_json::json!({"agentflow": {"nodeSpacing": 112, "rankSpacing": 136}}),
                (true, true),
            ),
            (
                serde_json::json!({"nodeSpacing": 112, "agentflow": {"rankSpacing": 136}}),
                (true, true),
            ),
            (
                serde_json::json!({"flowchart": {"rankSpacing": 136}, "agentflow": {"nodeSpacing": 112}}),
                (true, false),
            ),
            (serde_json::json!({}), (false, false)),
        ] {
            let config = crate::test_support::presentation_config(raw);
            let execution = LayoutExecution::new(&options, family, Some(&config));
            let spacing = spacing_for(&graph, &execution, &Constraints::default()).unwrap();
            let (node_owned, rank_owned) = expected;
            let node = if node_owned {
                graph.node_spacing
            } else {
                defaults.node
            };
            let rank = if rank_owned {
                graph.rank_spacing
            } else {
                defaults.rank
            };
            assert_eq!(spacing.gaps, (node, rank, node));
            assert_eq!(
                (spacing.preserve_node_spacing, spacing.preserve_rank_spacing),
                expected
            );
        }
    }

    #[test]
    fn locked_direction_cross_axis_swaps_port_spans_aligns_flow_and_turns_groups() {
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        OperationLayoutWorkControl::scope(meter, |work| {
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

            apply_locked_direction(&mut flat, &mut options, Direction::Down, work)?;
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

            // Compound graph: horizontal child groups turn with/opposite root; vertical stays
            // vertical; explicit width_turn_direction takes precedence.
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
            apply_locked_direction(&mut compound, &mut options, Direction::Down, work)?;
            assert_eq!(compound.groups[0].direction, Some(Direction::Down));
            assert_eq!(compound.groups[1].direction, Some(Direction::Up));
            assert_eq!(compound.groups[2].direction, Some(Direction::Up));
            assert_eq!(compound.groups[3].direction, Some(Direction::Right));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn locked_direction_down_to_right_transposes_swimlane_padding_and_preserves_locked_edge_ports()
    {
        // Unit check: Down -> Right swimlane shell padding maps (top, bottom, left, right)
        // semantically onto (left, right, top, bottom) and swaps title/min_size.
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        OperationLayoutWorkControl::scope(meter, |work| {
            let mut lane = merman_layout_shoal::GroupSpec::new(0);
            lane.title = Some(Size {
                width: 90.0,
                height: 24.0,
            });
            lane.min_size = Size {
                width: 140.0,
                height: 60.0,
            };
            lane.padding = Insets {
                top: 10.0,
                right: 20.0,
                bottom: 30.0,
                left: 40.0,
            };
            let mut graph = merman_layout_shoal::Graph::default();
            graph.direction = Direction::Down;
            graph.groups = vec![lane];
            graph.lane_order = vec![GroupId(0)];
            let mut options = merman_layout_shoal::Options::default();

            apply_locked_direction(&mut graph, &mut options, Direction::Right, work)?;
            assert_eq!(graph.direction, Direction::Right);
            assert_eq!(graph.groups[0].direction, Some(Direction::Right));
            assert_eq!(
                graph.groups[0].title,
                Some(Size {
                    width: 24.0,
                    height: 90.0,
                })
            );
            assert_eq!(
                graph.groups[0].min_size,
                Size {
                    width: 60.0,
                    height: 140.0,
                }
            );
            assert_eq!(
                graph.groups[0].padding,
                Insets {
                    top: 40.0,
                    right: 30.0,
                    bottom: 20.0,
                    left: 10.0,
                }
            );
            Ok(())
        })
        .unwrap();

        // Integration check: `solve` with `locked_direction: Some(Direction::Right)` on a
        // Down-authored swimlane preserves caller-supplied `edge_ports` already expressed in the
        // locked `Right` direction without double-rotating them.
        let node_size = Size {
            width: 80.0,
            height: 40.0,
        };
        let graph = MeasuredGraph {
            direction: Direction::Down,
            routing: RoutingStyle::Orthogonal,
            node_spacing: 40.0,
            rank_spacing: 48.0,
            component_spacing: 50.0,
            inherit_crossed_group_direction: true,
            nodes: vec![
                MeasuredNode::new(node_size, 0, Some(0)),
                MeasuredNode::new(node_size, 1, Some(0)),
                MeasuredNode::new(node_size, 2, Some(1)),
            ],
            groups: vec![
                MeasuredGroup {
                    seq: 0,
                    parent: None,
                    direction: None,
                    padding: kurbo::Insets::new(12.0, 10.0, 18.0, 22.0),
                    min_size: Size {
                        width: 100.0,
                        height: 60.0,
                    },
                    title: Some(Size {
                        width: 64.0,
                        height: 20.0,
                    }),
                    title_position: TitlePosition::TopCenter,
                },
                MeasuredGroup {
                    seq: 1,
                    parent: None,
                    direction: None,
                    padding: kurbo::Insets::new(12.0, 10.0, 18.0, 22.0),
                    min_size: Size {
                        width: 100.0,
                        height: 60.0,
                    },
                    title: Some(Size {
                        width: 64.0,
                        height: 20.0,
                    }),
                    title_position: TitlePosition::TopCenter,
                },
            ],
            edges: vec![
                MeasuredEdge {
                    source: Endpoint::Node(0),
                    target: Endpoint::Node(1),
                    min_rank_span: 1,
                    weight: 1.0,
                    label: None,
                    start_label: None,
                    end_label: None,
                    start_marker: Marker::default(),
                    end_marker: Marker::default(),
                },
                MeasuredEdge {
                    source: Endpoint::Node(1),
                    target: Endpoint::Node(2),
                    min_rank_span: 1,
                    weight: 1.0,
                    label: None,
                    start_label: None,
                    end_label: None,
                    start_marker: Marker::default(),
                    end_marker: Marker::default(),
                },
            ],
        };
        let node_ids = ["A", "B", "C"];
        let group_ids = ["Lane0", "Lane1"];
        let locked_ports = [
            (
                PortSideHint::Side(Side::Right),
                PortSideHint::Side(Side::Left),
            ),
            (PortSideHint::Auto, PortSideHint::Auto),
        ];
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let (solved, _) = OperationLayoutWorkControl::scope(meter, |work| {
            solve(
                &graph,
                node_ids.iter().copied(),
                group_ids.iter().copied(),
                None,
                Constraints {
                    edge_ports: &locked_ports,
                    lane_order: &[0, 1],
                    locked_direction: Some(Direction::Right),
                    ..Default::default()
                },
                work,
            )
        })
        .unwrap();
        assert_eq!(solved.direction, Direction::Right);
        assert_eq!(solved.edges[0].ports, (Side::Right, Side::Left));
        assert!(
            solved.nodes[1].x > solved.nodes[0].x,
            "Right-locked swimlane must advance same-lane flow along +X ({} > {})",
            solved.nodes[1].x,
            solved.nodes[0].x
        );
    }

    #[test]
    fn locked_direction_deep_nested_namespaces_is_linearly_metered_and_cancellable() {
        let build_nested = |depth: usize| {
            let mut graph = merman_layout_shoal::Graph::default();
            graph.direction = Direction::Right;
            graph.groups = (0..depth)
                .map(|i| {
                    let mut group = merman_layout_shoal::GroupSpec::new(i as u32);
                    group.parent = i.checked_sub(1).map(|p| GroupId(p as u32));
                    group
                })
                .collect();
            let mut leaf = merman_layout_shoal::NodeSpec::new(
                Size {
                    width: 80.0,
                    height: 36.0,
                },
                0,
            );
            leaf.parent = Some(GroupId((depth - 1) as u32));
            graph.nodes = vec![leaf];
            graph
        };

        let measure_turn = |depth: usize| {
            let mut graph = build_nested(depth);
            let mut options = merman_layout_shoal::Options::default();
            let meter = Arc::new(OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input(),
            ));
            OperationLayoutWorkControl::scope(Arc::clone(&meter), |work| {
                apply_locked_direction(&mut graph, &mut options, Direction::Down, work)
            })
            .unwrap();
            assert_eq!(graph.direction, Direction::Down);
            meter.used()
        };

        let used_64 = measure_turn(64);
        let used_256 = measure_turn(256);
        assert!(
            used_64 > 0 && used_256 > used_64,
            "expected positive metered work growing with depth (64 -> {used_64}, 256 -> {used_256})"
        );
        // Memoized `authored_directions` scales linearly (~4x for 4x depth); an O(depth^2)
        // ancestor walk would exceed 12x.
        assert!(
            used_256 <= used_64 * 6,
            "deep nested namespace locked-direction turn must stay linear in depth (64 -> {used_64}, 256 -> {used_256})"
        );

        // A budget below the observed turn cost must cancel cleanly with ResourceLimitExceeded.
        let mut graph = build_nested(256);
        let mut options = merman_layout_shoal::Options::default();
        let tight_limit = (used_256 / 2).max(1);
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, tight_limit)
                .unwrap(),
        ));
        let err = OperationLayoutWorkControl::scope(meter, |work| {
            apply_locked_direction(&mut graph, &mut options, Direction::Down, work)
        })
        .unwrap_err();
        assert!(
            matches!(err, Error::ResourceLimitExceeded { .. }),
            "expected ResourceLimitExceeded under tight work budget ({tight_limit}), got {err:?}"
        );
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
            let (solved, _) = OperationLayoutWorkControl::scope(meter, |work| {
                solve(
                    &graph,
                    node_ids.iter().copied(),
                    std::iter::empty(),
                    Some(&execution),
                    Constraints {
                        locked_direction,
                        ..Default::default()
                    },
                    work,
                )
            })
            .unwrap();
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
