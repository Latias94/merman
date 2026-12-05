//! Shared Mermaid graph emission for Flowchart, Agentflow, and Swimlane.

#[cfg(feature = "canonical-edge-paint")]
mod axis_routes;
mod emit;
mod plan;
mod step_badges;

#[cfg(feature = "canonical-edge-paint")]
pub use axis_routes::{AxisRoutes, RouteTopology};
#[cfg(feature = "layout-shoal-flat")]
pub use axis_routes::{FlowchartRouteArena, FlowchartSvgEdgeGeometry, FlowchartSvgEdges};
pub(crate) use emit::{FlowchartClusterPass, FlowchartGraph, FlowchartGraphTimings};
pub use plan::{
    FlowchartHierarchyInputs, FlowchartHierarchyPlan, FlowchartNodeRootOrder,
    FlowchartNodeRootSchedule, FlowchartRootOffsets, flowchart_checked_sort_work,
};
pub use step_badges::{StepBadgePlacement, StepBadges};
