//! Consolidated theme, look, hand-drawn, HTML/SVG, and cross-family contract integration tests for `merman-render`.

#[allow(dead_code)]
mod common;

#[path = "edge_geometry_completeness.rs"]
mod edge_geometry_completeness;

#[path = "flow_layered_test.rs"]
mod flow_layered_test;

#[path = "hand_drawn_seed_svg_test.rs"]
mod hand_drawn_seed_svg_test;

#[path = "html_helper_attribute_scanning_test.rs"]
mod html_helper_attribute_scanning_test;

#[path = "icon_registry_contract.rs"]
mod icon_registry_contract;

#[path = "legacy_svg_definitions_test.rs"]
mod legacy_svg_definitions_test;

#[path = "look_svg_test.rs"]
mod look_svg_test;

#[path = "math_label_test.rs"]
mod math_label_test;

#[path = "mermaid_12_4_1_containment_cycle_test.rs"]
mod mermaid_12_4_1_containment_cycle_test;

#[path = "native_theme_dark_resvg.rs"]
mod native_theme_dark_resvg;

#[path = "native_theme_expressiveness.rs"]
mod native_theme_expressiveness;

#[path = "native_theme_schedules.rs"]
mod native_theme_schedules;

#[path = "parser_parity_render_test.rs"]
mod parser_parity_render_test;

#[path = "retired_svg_metadata_test.rs"]
mod retired_svg_metadata_test;

#[cfg(feature = "layout-dagre")]
#[path = "rough_rect_theme_color_test.rs"]
mod rough_rect_theme_color_test;

#[path = "svg_entity_decode_test.rs"]
mod svg_entity_decode_test;

#[path = "svg_fallback_transform_test.rs"]
mod svg_fallback_transform_test;

#[path = "svg_internal_id_test.rs"]
mod svg_internal_id_test;

#[path = "text_measurement_family_order.rs"]
mod text_measurement_family_order;

#[path = "text_stage_terminal_consumers_test.rs"]
mod text_stage_terminal_consumers_test;

#[path = "timing_capability_test.rs"]
mod timing_capability_test;
