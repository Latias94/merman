//! Consolidated integration test harness for `merman`.

#![recursion_limit = "256"]

#[path = "auto_profile.rs"]
mod auto_profile;

#[path = "c4_typed_render.rs"]
mod c4_typed_render;

#[path = "diagnostic_readability_and_related.rs"]
mod diagnostic_readability_and_related;

#[path = "diagram_theme_layering.rs"]
mod diagram_theme_layering;

#[path = "direct_export.rs"]
mod direct_export;

#[path = "directive_and_line_measurer_facade.rs"]
mod directive_and_line_measurer_facade;

#[path = "draw_list.rs"]
mod draw_list;

#[path = "draw_list_extended_families.rs"]
mod draw_list_extended_families;

#[path = "draw_list_graph_families.rs"]
mod draw_list_graph_families;

#[path = "draw_list_math.rs"]
mod draw_list_math;

#[cfg(feature = "native-compact")]
#[path = "native_compact/contracts.rs"]
#[allow(dead_code)]
mod native_compact_contracts;

#[path = "draw_list_prewave_contracts.rs"]
mod draw_list_prewave_contracts;

#[path = "draw_list_wave1_families.rs"]
mod draw_list_wave1_families;

#[path = "draw_list_wave2_families.rs"]
mod draw_list_wave2_families;

#[path = "draw_list_wave3_families.rs"]
mod draw_list_wave3_families;

#[path = "draw_list_wave4_families.rs"]
mod draw_list_wave4_families;

#[path = "draw_list_wave5_families.rs"]
mod draw_list_wave5_families;

#[path = "edge_geometry_output.rs"]
mod edge_geometry_output;

#[path = "facade_render_svg.rs"]
mod facade_render_svg;

#[cfg(all(feature = "analysis", feature = "editor"))]
#[path = "feature_surface_smoke.rs"]
mod feature_surface_smoke;

#[path = "flowchart_elk_render.rs"]
mod flowchart_elk_render;

#[path = "gitgraph_typography_test.rs"]
mod gitgraph_typography_test;

#[path = "grid_public_surface.rs"]
mod grid_public_surface;

#[path = "icon_registry_calibration_contract.rs"]
mod icon_registry_calibration_contract;

#[path = "kanban_adaptation.rs"]
mod kanban_adaptation;

#[path = "large_vector_dimensions.rs"]
mod large_vector_dimensions;

#[path = "layered_public_surface.rs"]
mod layered_public_surface;

#[path = "layout_model_resource.rs"]
mod layout_model_resource;

#[path = "native_export_residuals.rs"]
mod native_export_residuals;

#[path = "native_open_markers.rs"]
mod native_open_markers;

#[path = "native_requirement_typography.rs"]
mod native_requirement_typography;

#[path = "native_sequence_note_bounds.rs"]
mod native_sequence_note_bounds;

#[path = "prepared_redraw_contract.rs"]
mod prepared_redraw_contract;

#[cfg(all(feature = "svg", feature = "layout-dagre"))]
#[path = "prepared_render.rs"]
mod prepared_render;

#[cfg(all(
    feature = "svg",
    feature = "layout-shoal",
    feature = "diagram-flowchart",
    feature = "diagram-pie",
    feature = "native-compact"
))]
#[path = "layout_preference_contract.rs"]
mod layout_preference_contract;

#[path = "renderer_ergonomics.rs"]
mod renderer_ergonomics;

#[path = "resvg_producer_paint.rs"]
mod resvg_producer_paint;

#[cfg(feature = "parity-svg")]
#[path = "resvg_safe_typography.rs"]
mod resvg_safe_typography;

#[path = "semantic_only.rs"]
mod semantic_only;

#[path = "semantic_presentation_boundary.rs"]
mod semantic_presentation_boundary;

#[path = "sequence_layout_export.rs"]
mod sequence_layout_export;

#[path = "shadow_primitive_regression.rs"]
mod shadow_primitive_regression;

#[path = "static_svg.rs"]
mod static_svg;

#[path = "svg_background.rs"]
mod svg_background;

#[path = "swimlane_label_identity.rs"]
mod swimlane_label_identity;

#[path = "swimlane_typed_render.rs"]
mod swimlane_typed_render;

#[path = "theme_canvas_background.rs"]
mod theme_canvas_background;

#[path = "theme_operation_isolation.rs"]
mod theme_operation_isolation;

#[path = "theme_renderability_smoke.rs"]
mod theme_renderability_smoke;

#[path = "timeline_typography_test.rs"]
mod timeline_typography_test;

#[path = "xychart_typed_render.rs"]
mod xychart_typed_render;

#[path = "zed_editor_contract.rs"]
mod zed_editor_contract;

#[path = "zenuml_typed_render.rs"]
mod zenuml_typed_render;
