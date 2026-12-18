//! Consolidated integration test harness for structured, chart, and timeline ASCII diagram families.

#[allow(dead_code)]
mod support;

#[cfg(feature = "diagram-gantt")]
#[path = "gantt_timeline.rs"]
mod gantt_timeline;

#[cfg(feature = "diagram-git-graph")]
#[path = "git_graph_tracks.rs"]
mod git_graph_tracks;

#[cfg(all(
    feature = "diagram-gantt",
    feature = "diagram-git-graph",
    feature = "diagram-journey",
    feature = "diagram-kanban",
    feature = "diagram-mindmap",
    feature = "diagram-packet",
    feature = "diagram-timeline",
    feature = "diagram-tree-view"
))]
#[path = "new_family_models.rs"]
mod new_family_models;

#[cfg(feature = "diagram-packet")]
#[path = "packet_grid.rs"]
mod packet_grid;

#[cfg(feature = "diagram-packet")]
#[path = "packet_numeric_parity_test.rs"]
mod packet_numeric_parity_test;

#[cfg(feature = "diagram-pie")]
#[path = "pie_model.rs"]
mod pie_model;

#[cfg(all(feature = "diagram-journey", feature = "diagram-timeline"))]
#[path = "sectioned_structured_text.rs"]
mod sectioned_structured_text;

#[cfg(feature = "diagram-xychart")]
#[path = "xychart_model.rs"]
mod xychart_model;

#[cfg(all(
    feature = "diagram-git-graph",
    feature = "diagram-journey",
    feature = "diagram-kanban",
    feature = "diagram-mindmap",
    feature = "diagram-tree-view",
    feature = "diagram-packet",
    feature = "diagram-timeline",
    feature = "diagram-info",
    feature = "diagram-json",
    feature = "diagram-event-modeling",
    feature = "diagram-ishikawa",
    feature = "diagram-cynefin",
    feature = "diagram-railroad"
))]
#[path = "board_tree_projections.rs"]
mod board_tree_projections;

#[cfg(feature = "all-diagrams")]
#[path = "chart_projections.rs"]
mod chart_projections;
