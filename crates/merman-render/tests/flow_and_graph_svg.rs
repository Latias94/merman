//! Consolidated Flow and Graph family SVG/typography integration tests for `merman-render`.

#[allow(dead_code)]
mod common;

#[path = "agentflow_svg_test.rs"]
mod agentflow_svg_test;

#[path = "architecture_service_title_bounds_test.rs"]
mod architecture_service_title_bounds_test;

#[path = "architecture_shared_svg_test.rs"]
mod architecture_shared_svg_test;

#[path = "architecture_svg_test.rs"]
mod architecture_svg_test;

#[path = "c4_numeric_parity_test.rs"]
mod c4_numeric_parity_test;

#[path = "c4_relation_geometry_test.rs"]
mod c4_relation_geometry_test;

#[path = "c4_source_text_test.rs"]
mod c4_source_text_test;

#[path = "c4_svg_test.rs"]
mod c4_svg_test;

#[path = "class_er_sketch_paths_test.rs"]
mod class_er_sketch_paths_test;

#[cfg(feature = "layout-dagre")]
#[path = "class_generic_style_parity_test.rs"]
mod class_generic_style_parity_test;

#[path = "class_grid_test.rs"]
mod class_grid_test;

#[cfg(feature = "layout-dagre")]
#[path = "class_html_typography_test.rs"]
mod class_html_typography_test;

#[path = "class_layered_test.rs"]
mod class_layered_test;

#[path = "class_mermaid12_dom_test.rs"]
mod class_mermaid12_dom_test;

#[path = "class_note_theme.rs"]
mod class_note_theme;

#[path = "class_prepared_resources_test.rs"]
mod class_prepared_resources_test;

#[path = "class_relation_surface_test.rs"]
mod class_relation_surface_test;

#[cfg(feature = "layout-dagre")]
#[path = "class_source_color_parity_test.rs"]
mod class_source_color_parity_test;

#[path = "class_svg_test.rs"]
mod class_svg_test;

#[path = "class_svg_typography_test.rs"]
mod class_svg_typography_test;

#[path = "er_class_order_parity_test.rs"]
mod er_class_order_parity_test;

#[path = "er_grid_test.rs"]
mod er_grid_test;

#[path = "er_html_label_overflow_test.rs"]
mod er_html_label_overflow_test;

#[path = "er_layered_test.rs"]
mod er_layered_test;

#[path = "er_mermaid12_markers_test.rs"]
mod er_mermaid12_markers_test;

#[path = "er_native_typography_test.rs"]
mod er_native_typography_test;

#[path = "er_subgraph_theme_test.rs"]
mod er_subgraph_theme_test;

#[path = "er_svg_test.rs"]
mod er_svg_test;

#[path = "er_swimlane_test.rs"]
mod er_swimlane_test;

#[path = "er_swimlane_theme_modes_test.rs"]
mod er_swimlane_theme_modes_test;

#[cfg(feature = "layout-dagre")]
#[path = "er_text_stage_consumers_test.rs"]
mod er_text_stage_consumers_test;

#[path = "er_typography_test.rs"]
mod er_typography_test;

#[cfg(feature = "layout-dagre")]
#[path = "flowchart_accessibility_asset_dimensions_test.rs"]
mod flowchart_accessibility_asset_dimensions_test;

#[cfg(feature = "layout-dagre")]
#[path = "flowchart_bpmn_mermaid_12_3_test.rs"]
mod flowchart_bpmn_mermaid_12_3_test;

#[cfg(all(feature = "layout-dagre", feature = "rough-svg"))]
#[path = "flowchart_bpmn_theme.rs"]
mod flowchart_bpmn_theme;

#[path = "flowchart_circle_mermaid_12_2_test.rs"]
mod flowchart_circle_mermaid_12_2_test;

#[path = "flowchart_cluster_clipping_test.rs"]
mod flowchart_cluster_clipping_test;

#[cfg(feature = "layout-elk")]
#[path = "flowchart_cluster_theme_test.rs"]
mod flowchart_cluster_theme_test;

#[path = "flowchart_compact_node_geometry.rs"]
mod flowchart_compact_node_geometry;

#[path = "flowchart_container_palette_test.rs"]
mod flowchart_container_palette_test;

#[path = "flowchart_label_geometry_test.rs"]
mod flowchart_label_geometry_test;

#[path = "flowchart_marker_theme.rs"]
mod flowchart_marker_theme;

#[path = "flowchart_mermaid12_dom_test.rs"]
mod flowchart_mermaid12_dom_test;

#[path = "flowchart_mermaid12_styles_test.rs"]
mod flowchart_mermaid12_styles_test;

#[cfg(feature = "layout-elk")]
#[path = "flowchart_stacked_rectangle_svg_test.rs"]
mod flowchart_stacked_rectangle_svg_test;

#[cfg(feature = "layout-elk")]
#[path = "flowchart_step_svg_test.rs"]
mod flowchart_step_svg_test;

#[cfg(feature = "layout-dagre")]
#[path = "flowchart_structural_class_theme.rs"]
mod flowchart_structural_class_theme;

#[path = "flowchart_structural_edge_theme.rs"]
mod flowchart_structural_edge_theme;

#[path = "flowchart_structural_typography_measurement.rs"]
mod flowchart_structural_typography_measurement;

#[path = "flowchart_svg_label_measurement_contract_test.rs"]
mod flowchart_svg_label_measurement_contract_test;

#[cfg(feature = "layout-dagre")]
#[path = "flowchart_title_measurement_test.rs"]
mod flowchart_title_measurement_test;

#[path = "gitgraph_commit_label_typography_test.rs"]
mod gitgraph_commit_label_typography_test;

#[path = "gitgraph_label_clipping_test.rs"]
mod gitgraph_label_clipping_test;

#[path = "gitgraph_mermaid_12_3_regression_test.rs"]
mod gitgraph_mermaid_12_3_regression_test;

#[path = "gitgraph_svg_test.rs"]
mod gitgraph_svg_test;

#[path = "mindmap_grid_test.rs"]
mod mindmap_grid_test;

#[path = "mindmap_html_typography_test.rs"]
mod mindmap_html_typography_test;

#[path = "mindmap_layered_test.rs"]
mod mindmap_layered_test;

#[path = "mindmap_mermaid12_2_test.rs"]
mod mindmap_mermaid12_2_test;

#[path = "mindmap_mermaid12_3_test.rs"]
mod mindmap_mermaid12_3_test;

#[path = "mindmap_svg_test.rs"]
mod mindmap_svg_test;

#[path = "mindmap_theme_consumers_test.rs"]
mod mindmap_theme_consumers_test;

#[path = "requirement_grid_test.rs"]
mod requirement_grid_test;

#[path = "requirement_layered_test.rs"]
mod requirement_layered_test;

#[cfg(feature = "layout-dagre")]
#[path = "requirement_literal_rows_test.rs"]
mod requirement_literal_rows_test;

#[path = "requirement_mermaid12_paint_test.rs"]
mod requirement_mermaid12_paint_test;

#[path = "requirement_native_typography_test.rs"]
mod requirement_native_typography_test;

#[path = "requirement_svg_test.rs"]
mod requirement_svg_test;

#[path = "requirement_viewport_clipping_test.rs"]
mod requirement_viewport_clipping_test;

#[path = "sequence_geometry_test.rs"]
mod sequence_geometry_test;

#[path = "sequence_redeclaration_accessibility_test.rs"]
mod sequence_redeclaration_accessibility_test;

#[path = "sequence_theme_terminal_regressions.rs"]
mod sequence_theme_terminal_regressions;

#[path = "sequence_zenuml_svg_ids_test.rs"]
mod sequence_zenuml_svg_ids_test;

#[path = "state_adapter_semantics_test.rs"]
mod state_adapter_semantics_test;

#[path = "state_grid_test.rs"]
mod state_grid_test;

#[cfg(feature = "layout-dagre")]
#[path = "state_html_entity_projection_test.rs"]
mod state_html_entity_projection_test;

#[cfg(feature = "layout-dagre")]
#[path = "state_html_typography_test.rs"]
mod state_html_typography_test;

#[path = "state_layered_test.rs"]
mod state_layered_test;

#[path = "state_palette_test.rs"]
mod state_palette_test;

#[path = "state_preparation_test.rs"]
mod state_preparation_test;

#[cfg(feature = "layout-dagre")]
#[path = "state_svg_terminal_semantics_test.rs"]
mod state_svg_terminal_semantics_test;

#[path = "state_svg_test.rs"]
mod state_svg_test;

#[path = "state_viewport_interaction_test.rs"]
mod state_viewport_interaction_test;

#[path = "swimlane_cluster_theme_test.rs"]
mod swimlane_cluster_theme_test;

#[path = "swimlane_grid_test.rs"]
mod swimlane_grid_test;

#[path = "swimlane_preparation_regression_test.rs"]
mod swimlane_preparation_regression_test;

#[path = "swimlane_svg_test.rs"]
mod swimlane_svg_test;

#[path = "usecase_grid_test.rs"]
mod usecase_grid_test;

#[path = "usecase_layered_test.rs"]
mod usecase_layered_test;

#[path = "usecase_markdown_config_test.rs"]
mod usecase_markdown_config_test;

#[cfg(feature = "layout-dagre")]
#[path = "usecase_plain_text_projection_test.rs"]
mod usecase_plain_text_projection_test;

#[path = "zenuml_svg_test.rs"]
mod zenuml_svg_test;
