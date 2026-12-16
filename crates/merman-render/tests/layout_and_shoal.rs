//! Consolidated Shoal, Dagre, ELK, placement, and geometry integration tests for `merman-render`.

#[allow(dead_code)]
mod common;

#[path = "architecture_layout_test.rs"]
mod architecture_layout_test;

#[path = "class_edge_label_cutout_test.rs"]
mod class_edge_label_cutout_test;

#[path = "class_layout_test.rs"]
mod class_layout_test;

#[path = "class_shoal_terminals_test.rs"]
mod class_shoal_terminals_test;

#[path = "elk_cross_family_semantics_test.rs"]
mod elk_cross_family_semantics_test;

#[path = "elk_mermaid_12_1_semantics_test.rs"]
mod elk_mermaid_12_1_semantics_test;

#[path = "elk_work_budget_test.rs"]
mod elk_work_budget_test;

#[path = "er_layout_test.rs"]
mod er_layout_test;

#[path = "er_relationship_wrapping_test.rs"]
mod er_relationship_wrapping_test;

#[path = "flowchart_layout_test.rs"]
mod flowchart_layout_test;

#[path = "flowchart_shoal.rs"]
mod flowchart_shoal;

#[path = "flowchart_shoal_fill.rs"]
mod flowchart_shoal_fill;

#[path = "kanban_adaptive_layout_test.rs"]
mod kanban_adaptive_layout_test;

#[path = "kanban_html_wrapping_test.rs"]
mod kanban_html_wrapping_test;

#[path = "layout_snapshots_test.rs"]
mod layout_snapshots_test;

#[path = "mindmap_elk_layout_test.rs"]
mod mindmap_elk_layout_test;

#[path = "requirement_html_wrapping_test.rs"]
mod requirement_html_wrapping_test;

#[path = "requirement_layout_test.rs"]
mod requirement_layout_test;

#[path = "requirement_shoal_fit_width_test.rs"]
mod requirement_shoal_fit_width_test;

#[path = "shoal_compound_s104_test.rs"]
mod shoal_compound_s104_test;

#[path = "shoal_diagram_titles.rs"]
mod shoal_diagram_titles;

#[path = "shoal_er_requirement_hand_drawn_test.rs"]
mod shoal_er_requirement_hand_drawn_test;

#[path = "shoal_hollow_relationship_markers.rs"]
mod shoal_hollow_relationship_markers;

#[path = "shoal_layered_fit_width.rs"]
mod shoal_layered_fit_width;

#[path = "shoal_placement.rs"]
mod shoal_placement;

#[path = "shoal_relationship_label_cutout_test.rs"]
mod shoal_relationship_label_cutout_test;

#[path = "shoal_stress_invariants_test.rs"]
mod shoal_stress_invariants_test;

#[path = "shoal_stress_state_test.rs"]
mod shoal_stress_state_test;

#[path = "shoal_theme_routing_test.rs"]
mod shoal_theme_routing_test;

#[path = "state_elk_layout_test.rs"]
mod state_elk_layout_test;

#[path = "state_layout_test.rs"]
mod state_layout_test;

#[path = "swimlane_fit_width_regression_test.rs"]
mod swimlane_fit_width_regression_test;

#[path = "swimlane_layout_test.rs"]
mod swimlane_layout_test;

#[path = "swimlane_shoal_decision_test.rs"]
mod swimlane_shoal_decision_test;

#[path = "swimlane_shoal_pool_columns_test.rs"]
mod swimlane_shoal_pool_columns_test;
