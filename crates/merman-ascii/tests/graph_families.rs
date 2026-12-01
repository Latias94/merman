//! Consolidated integration test harness for graph-based ASCII diagram families.

#[allow(dead_code)]
mod support;

#[cfg(feature = "diagram-flowchart")]
#[path = "adaptive_graph.rs"]
mod adaptive_graph;

#[cfg(feature = "diagram-agentflow")]
#[path = "agentflow_model.rs"]
mod agentflow_model;

#[cfg(feature = "diagram-architecture")]
#[path = "architecture_model.rs"]
mod architecture_model;

#[cfg(feature = "diagram-block")]
#[path = "block_model.rs"]
mod block_model;

#[cfg(feature = "diagram-c4")]
#[path = "c4_model.rs"]
mod c4_model;

#[cfg(feature = "diagram-flowchart")]
#[path = "compound_endpoint_readability.rs"]
mod compound_endpoint_readability;

#[cfg(feature = "diagram-flowchart")]
#[path = "compound_geometry.rs"]
mod compound_geometry;

#[cfg(feature = "diagram-flowchart")]
#[path = "compound_readability.rs"]
mod compound_readability;

#[cfg(feature = "diagram-flowchart")]
#[path = "flowchart_model.rs"]
mod flowchart_model;

#[cfg(feature = "diagram-flowchart")]
#[path = "flowchart_subgraph_endpoints.rs"]
mod flowchart_subgraph_endpoints;

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-state",
    feature = "diagram-swimlane"
))]
#[path = "graph_fallback.rs"]
mod graph_fallback;

#[cfg(any(feature = "diagram-state", feature = "diagram-swimlane"))]
#[path = "graph_family_viewports.rs"]
mod graph_family_viewports;

#[cfg(feature = "diagram-flowchart")]
#[path = "graph_fixture.rs"]
mod graph_fixture;

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-state",
    feature = "diagram-swimlane"
))]
#[path = "graph_layout_quality.rs"]
mod graph_layout_quality;

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-state"))]
#[path = "group_titles.rs"]
mod group_titles;

#[cfg(feature = "diagram-flowchart")]
#[path = "presentation_floor.rs"]
mod presentation_floor;

#[cfg(any(feature = "diagram-architecture", feature = "diagram-agentflow"))]
#[path = "reading_records.rs"]
mod reading_records;

#[cfg(feature = "diagram-requirement")]
#[path = "requirement_model.rs"]
mod requirement_model;

#[cfg(feature = "diagram-flowchart")]
#[path = "scene_planning_corpus.rs"]
mod scene_planning_corpus;

#[cfg(feature = "diagram-flowchart")]
#[path = "shape_terminals.rs"]
mod shape_terminals;

#[cfg(feature = "diagram-state")]
#[path = "state_model.rs"]
mod state_model;

#[cfg(feature = "diagram-usecase")]
#[path = "usecase_model.rs"]
mod usecase_model;
