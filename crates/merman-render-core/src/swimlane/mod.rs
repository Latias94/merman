//! Measured Mermaid Swimlane layout, routing, and projection.

mod bounds;
pub mod config;
mod direction;
mod flat;
mod geometry;
pub mod lanes;
mod projection;
mod routing;
mod sugiyama;
#[cfg(test)]
mod tests;
mod work_budget;
pub mod working;

pub use flat::{MeasuredNode, layout_compound, layout_flat};
pub use projection::{SwimlaneLayoutParts, project_layout};

use crate::{Result, resources::OperationWorkMeter};
use std::{cmp::Ordering, sync::Arc};

pub type OutlineSizeResolver = fn(&str) -> Option<(f64, f64)>;

/// Compare identifiers by their UTF-16 code units.
///
/// This matches JavaScript's relational string ordering while remaining independent of host
/// locale and bundled collation data. Every Swimlane algorithmic tie-break uses this comparator so
/// hash-map iteration order cannot affect cycle removal, layering, or lane ordering.
fn deterministic_identifier_cmp(left: &str, right: &str) -> Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

/// Runs the Mermaid Swimlane passes on an admitted, measured working graph.
///
/// The caller supplies lane ids and edge slots in its projected order and performs source
/// admission before preparation. The solver retains the order of `original_edges`.
pub fn solve(
    working: &mut working::WorkingLayout,
    config: config::SwimlaneConfig,
    outline_size: Option<OutlineSizeResolver>,
    work_meter: Arc<OperationWorkMeter>,
) -> Result<()> {
    solve_measured(
        working,
        config,
        outline_size,
        direction::PostProcessMode::Shared,
        work_meter,
    )
}

/// Runs legacy Flow Swimlane layout with its Mermaid 12.4 terminal straightening pass.
pub fn solve_legacy_flow(
    working: &mut working::WorkingLayout,
    config: config::SwimlaneConfig,
    outline_size: Option<OutlineSizeResolver>,
    work_meter: Arc<OperationWorkMeter>,
) -> Result<()> {
    solve_measured(
        working,
        config,
        outline_size,
        direction::PostProcessMode::LegacyFlow,
        work_meter,
    )
}

fn solve_measured(
    working: &mut working::WorkingLayout,
    config: config::SwimlaneConfig,
    outline_size: Option<OutlineSizeResolver>,
    post_process_mode: direction::PostProcessMode,
    work_meter: Arc<OperationWorkMeter>,
) -> Result<()> {
    let reversed = sugiyama::run_checked(working, config)?;
    for edge in &mut working.original_edges {
        edge.reversed_for_layout = reversed.contains(&edge.id);
    }
    bounds::assign_canonical_group_bounds(working);
    let mut work_budget = work_budget::LayoutWorkBudget::for_operation(work_meter);
    routing::route(working, &mut work_budget, outline_size)?;
    direction::post_process(working, &mut work_budget, post_process_mode)?;

    projection::validate_geometry(working)
}

pub fn source_layout_work_units(nodes: usize, edges: usize) -> usize {
    // Source-item passes include projection and occurrence-identity preparation.
    nodes
        .saturating_mul(4)
        .saturating_add(edges.saturating_mul(5))
}

pub fn admit_layout_work(
    work_meter: &OperationWorkMeter,
    source_work: usize,
    visible_edges: usize,
) -> Result<()> {
    // Routing can compare each visible route with every earlier one. Also allow for a pair pass
    // in direction post-processing, which charges its inspected candidates separately.
    let route_pairs = work_budget::unordered_pair_count(visible_edges);
    let core_work = source_work.saturating_add(route_pairs);
    work_meter.preflight(core_work.saturating_add(route_pairs))?;
    work_meter.charge(core_work)?;
    Ok(())
}

#[cfg(test)]
mod geometry_tests {
    use super::{config::SwimlaneConfig, solve, solve_legacy_flow, working::*};
    use crate::{
        Error, SwimlaneDirection,
        resources::{OperationWorkMeter, RenderResourcePolicy},
    };

    fn node(id: &str, parent: Option<&str>, kind: WorkingNodeKind) -> WorkingNode {
        WorkingNode {
            id: id.into(),
            label: id.into(),
            label_type: "text".into(),
            shape: "rect".into(),
            producer_lane_role: None,
            kind,
            parent_id: parent.map(str::to_owned),
            top_lane_id: None,
            requested_dir: None,
            padding: 20.0,
            x: 0.0,
            y: 0.0,
            width: 60.0,
            height: 20.0,
            label_width: 0.0,
            label_height: 0.0,
            layer: 0,
            order: 0,
            content_top: None,
            title_rect: None,
        }
    }

    fn layout(
        direction: SwimlaneDirection,
        nodes: impl IntoIterator<Item = WorkingNode>,
        links: &[(&str, &str)],
    ) -> WorkingLayout {
        let edges: Vec<_> = links
            .iter()
            .map(|&(from, to)| WorkingEdge {
                id: format!("{from}_{to}"),
                from: from.into(),
                to: to.into(),
                reference_id: format!("{from}_{to}"),
                label_node_id: None,
                reversed_for_layout: false,
                points: Vec::new(),
            })
            .collect();
        let mut layout = WorkingLayout {
            direction,
            nodes: nodes
                .into_iter()
                .map(|node| (node.id.clone(), node))
                .collect(),
            graph_edges: edges.clone(),
            original_edges: edges,
            top_lane_order: Vec::new(),
        };
        layout.refresh_top_lane_ids();
        layout
    }

    fn assert_invalid_geometry(layout: &WorkingLayout, config: SwimlaneConfig, expected: &str) {
        for solver in [solve, solve_legacy_flow] {
            let error = solver(
                &mut layout.clone(),
                config,
                None,
                OperationWorkMeter::new(RenderResourcePolicy::interactive()).into(),
            )
            .unwrap_err();
            assert!(
                matches!(&error, Error::InvalidModel { message } if message.contains(expected)),
                "{error:?}"
            );
        }
    }

    fn two_rank_layout(direction: SwimlaneDirection) -> WorkingLayout {
        let mut layout = layout(
            direction,
            [
                node("A", Some("lane"), WorkingNodeKind::Content),
                node("B", Some("lane"), WorkingNodeKind::Content),
                node("lane", None, WorkingNodeKind::Group),
            ],
            &[("A", "B")],
        );
        layout.top_lane_order = vec!["lane".into()];
        layout
    }

    #[test]
    fn swimlane_solvers_propagate_coordinate_assignment_errors() {
        let layout = layout(
            SwimlaneDirection::Tb,
            [node("A", None, WorkingNodeKind::Content)],
            &[],
        );
        let config = SwimlaneConfig {
            node_gap: 1.2e308,
            ..SwimlaneConfig::from_config(&Default::default())
        };
        assert_invalid_geometry(&layout, config, "lane gap");
    }

    #[test]
    fn swimlane_solvers_reject_overflowing_top_lane_bounds() {
        let mut layout = layout(
            SwimlaneDirection::Tb,
            [
                node("first", None, WorkingNodeKind::Group),
                node("second", None, WorkingNodeKind::Group),
                node("A", Some("first"), WorkingNodeKind::Content),
                node("B", Some("second"), WorkingNodeKind::Content),
            ],
            &[],
        );
        layout.top_lane_order = vec!["first".into(), "second".into()];
        let config = SwimlaneConfig {
            node_gap: 5e307,
            ..SwimlaneConfig::from_config(&Default::default())
        };
        assert_invalid_geometry(&layout, config, "node `first` has non-finite geometry");
    }

    #[test]
    fn swimlane_solvers_reject_overflow_after_lr_direction_transform() {
        let layout = two_rank_layout(SwimlaneDirection::Lr);
        let config = SwimlaneConfig {
            layer_gap: 7e307,
            ..SwimlaneConfig::from_config(&Default::default())
        };
        assert_invalid_geometry(&layout, config, "node `B` has non-finite geometry");
    }

    #[test]
    fn swimlane_does_not_accumulate_rank_spacing_after_the_last_layer() {
        let mut layout = two_rank_layout(SwimlaneDirection::Tb);
        let config = SwimlaneConfig {
            layer_gap: 9.1e307,
            ..SwimlaneConfig::from_config(&Default::default())
        };
        solve(
            &mut layout,
            config,
            None,
            OperationWorkMeter::new(RenderResourcePolicy::interactive()).into(),
        )
        .unwrap();
        assert_eq!(layout.nodes["B"].layer, 1);
        assert_eq!(layout.nodes["B"].y, config.layer_gap);
    }
}

#[cfg(test)]
mod work_tests {
    use super::{OperationWorkMeter, admit_layout_work, deterministic_identifier_cmp};
    use crate::Error;
    use crate::resources::{RenderResourcePolicy, ResourceLimitId};
    use merman_model::OperationControl;

    #[test]
    fn identifier_order_is_stable_utf16_code_unit_order() {
        let mut ids = [
            "B", "a", "A", "b", "a.1", "a-1", "a_1", "Z", "z", "é", "e", "中", "\u{e000}", "😀",
            "🧪",
        ];
        ids.sort_by(|left, right| deterministic_identifier_cmp(left, right));
        assert_eq!(
            ids,
            [
                "A", "B", "Z", "a", "a-1", "a.1", "a_1", "b", "e", "z", "é", "中", "😀", "🧪",
                "\u{e000}",
            ]
        );
    }

    #[test]
    fn core_layout_cost_accounts_routing_pairs_once() {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        // Four nodes plus five source edges consume 41 linear units. The three visible edges
        // contribute three unordered route pairs.
        admit_layout_work(&meter, super::source_layout_work_units(4, 5), 3).unwrap();
        assert_eq!(meter.used(), 44);
    }

    #[test]
    fn preflight_reserves_direction_pairs_without_charging_them_to_core() {
        let policy = RenderResourcePolicy::interactive()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 36)
            .unwrap();
        let meter = OperationWorkMeter::new(policy);
        let error =
            admit_layout_work(&meter, super::source_layout_work_units(4, 3), 3).unwrap_err();
        let Error::ResourceLimitExceeded(limit) = error else {
            panic!("expected a layout work ceiling");
        };
        assert_eq!((limit.actual, limit.max), (37, 36));
        assert_eq!(meter.used(), 0);
    }

    #[test]
    fn layout_admission_observes_cancellation_after_source_preflight() {
        let control = OperationControl::new();
        let meter = OperationWorkMeter::new_with_control(
            RenderResourcePolicy::interactive(),
            control.clone(),
        );
        let source_work = super::source_layout_work_units(4, 5);
        meter.preflight(source_work).unwrap();
        control.cancel();

        assert!(matches!(
            admit_layout_work(&meter, source_work, 1),
            Err(Error::Cancelled(_))
        ));
        assert_eq!(meter.used(), 0);
    }

    #[test]
    fn swimlane_layout_work_estimates_saturate() {
        assert_eq!(super::source_layout_work_units(usize::MAX, 0), usize::MAX);
        assert_eq!(super::source_layout_work_units(0, usize::MAX), usize::MAX);
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        admit_layout_work(&meter, 31, usize::MAX).unwrap();
        assert_eq!(meter.used(), usize::MAX);
    }
}
