//! Flow Swimlane source preparation and compatibility adapters.

pub mod config;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
mod prepare;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
mod source;

pub use merman_render_core::swimlane::{MeasuredNode, SwimlaneLayoutParts, lanes, working};
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
pub use prepare::{normalize_direction, synthetic_node};
#[cfg(all(
    feature = "layout-shoal",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
pub use source::{CanonicalFlowSwimlaneInput, layout_canonical_flow_swimlane};
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
pub use source::{FlowSwimlaneLayout, FlowSwimlaneLayoutRequest, layout_flow_swimlane};

use crate::bpmn::BpmnShape;
use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    LayoutEdge, LayoutNode, Result, SwimlaneDirection,
    config::ConfigLookup,
    resources::OperationWorkMeter,
    swimlane::{self as kernel, OutlineSizeResolver},
};
use std::sync::Arc;

const BPMN_OUTLINE_SIZE: OutlineSizeResolver =
    |shape| BpmnShape::resolve(shape).and_then(BpmnShape::fixed_outline_size);

pub fn layout_flat(
    measured: &[(&LayoutNode, &str)],
    edges: &[LayoutEdge],
    config: &PresentationConfig,
    use_bpmn_drawn_size: bool,
    work_meter: Arc<OperationWorkMeter>,
) -> Result<SwimlaneLayoutParts> {
    kernel::layout_flat(
        measured,
        edges,
        config,
        use_bpmn_drawn_size.then_some(BPMN_OUTLINE_SIZE),
        work_meter,
    )
}

pub fn layout_compound(
    measured: &[MeasuredNode<'_>],
    edges: &[LayoutEdge],
    direction: SwimlaneDirection,
    config: &(impl ConfigLookup + ?Sized),
    spacing: (f64, f64),
    use_bpmn_drawn_size: bool,
    work_meter: Arc<OperationWorkMeter>,
) -> Result<SwimlaneLayoutParts> {
    kernel::layout_compound(
        measured,
        edges,
        direction,
        config,
        spacing,
        use_bpmn_drawn_size.then_some(BPMN_OUTLINE_SIZE),
        work_meter,
    )
}

/// Runs the Mermaid Swimlane passes on an admitted, measured working graph.
///
/// The caller supplies lane ids and edge slots in its projected order and performs source
/// admission before preparation. The solver retains the order of `original_edges`.
pub fn solve(
    working: &mut working::WorkingLayout,
    config: config::SwimlaneConfig,
    use_bpmn_drawn_size: bool,
    work_meter: Arc<OperationWorkMeter>,
) -> Result<()> {
    kernel::solve(
        working,
        config,
        use_bpmn_drawn_size.then_some(BPMN_OUTLINE_SIZE),
        work_meter,
    )
}

/// Runs legacy Flow Swimlane layout with its Mermaid 12.4 terminal straightening pass.
pub fn solve_legacy_flow(
    working: &mut working::WorkingLayout,
    config: config::SwimlaneConfig,
    work_meter: Arc<OperationWorkMeter>,
) -> Result<()> {
    kernel::solve_legacy_flow(working, config, Some(BPMN_OUTLINE_SIZE), work_meter)
}

#[cfg(test)]
mod tests {
    use super::BPMN_OUTLINE_SIZE;

    #[test]
    fn bpmn_outline_policy_keeps_fixed_and_measured_shapes_distinct() {
        assert_eq!(BPMN_OUTLINE_SIZE("bpmn-start"), Some((36.0, 36.0)));
        assert_eq!(BPMN_OUTLINE_SIZE("bpmn-end"), Some((36.0, 36.0)));
        assert_eq!(BPMN_OUTLINE_SIZE("bpmn-data"), Some((36.0, 50.0)));
        assert_eq!(BPMN_OUTLINE_SIZE("bpmn-activity"), None);
        assert_eq!(BPMN_OUTLINE_SIZE("bpmn-annotation"), None);
        assert_eq!(BPMN_OUTLINE_SIZE("rect"), None);
    }
}
