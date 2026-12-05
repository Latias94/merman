//! Flow Swimlane source preparation and compatibility adapters.

pub mod config;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
mod prepare;
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
mod source;

pub use merman_render_core::swimlane::{SwimlaneLayoutParts, lanes, working};
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
pub use prepare::{normalize_direction, synthetic_node};
#[cfg(all(
    feature = "layout-shoal-flat",
    any(feature = "diagram-flowchart", feature = "diagram-swimlane")
))]
pub use source::{CanonicalFlowSwimlaneInput, layout_canonical_flow_swimlane};
#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
pub use source::{FlowSwimlaneLayout, FlowSwimlaneLayoutRequest, layout_flow_swimlane};

use crate::bpmn::BpmnShape;
use merman_render_core::{Result, resources::OperationWorkMeter, swimlane as kernel};
use std::sync::Arc;

pub fn bpmn_outline_size(shape: &str) -> Option<(f64, f64)> {
    BpmnShape::resolve(shape).and_then(BpmnShape::fixed_outline_size)
}

/// Runs legacy Flow Swimlane layout with its Mermaid 12.4 terminal straightening pass.
pub fn solve_legacy_flow(
    working: &mut working::WorkingLayout,
    config: config::SwimlaneConfig,
    work_meter: Arc<OperationWorkMeter>,
) -> Result<()> {
    kernel::solve_legacy_flow(working, config, Some(bpmn_outline_size), work_meter)
}

#[cfg(test)]
mod tests {
    use super::bpmn_outline_size;

    #[test]
    fn bpmn_outline_policy_keeps_fixed_and_measured_shapes_distinct() {
        assert_eq!(bpmn_outline_size("bpmn-start"), Some((36.0, 36.0)));
        assert_eq!(bpmn_outline_size("bpmn-end"), Some((36.0, 36.0)));
        assert_eq!(bpmn_outline_size("bpmn-data"), Some((36.0, 50.0)));
        assert_eq!(bpmn_outline_size("bpmn-activity"), None);
        assert_eq!(bpmn_outline_size("bpmn-annotation"), None);
        assert_eq!(bpmn_outline_size("rect"), None);
    }
}
