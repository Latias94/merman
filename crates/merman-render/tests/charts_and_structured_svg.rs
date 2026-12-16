//! Consolidated Chart and Structured family SVG integration tests for `merman-render`.

#[allow(dead_code)]
mod common;

#[path = "block_html_text_test.rs"]
mod block_html_text_test;

#[path = "block_svg_test.rs"]
mod block_svg_test;

#[path = "cynefin_svg_test.rs"]
mod cynefin_svg_test;

#[path = "gantt_native_typography_test.rs"]
mod gantt_native_typography_test;

#[path = "gantt_svg_test.rs"]
mod gantt_svg_test;

#[path = "info_error_svg_test.rs"]
mod info_error_svg_test;

#[path = "ishikawa_svg_test.rs"]
mod ishikawa_svg_test;

#[path = "journey_scalar_parity_test.rs"]
mod journey_scalar_parity_test;

#[path = "journey_svg_test.rs"]
mod journey_svg_test;

#[path = "kanban_metadata_prepared_test.rs"]
mod kanban_metadata_prepared_test;

#[path = "kanban_parser_parity_test.rs"]
mod kanban_parser_parity_test;

#[path = "kanban_svg_test.rs"]
mod kanban_svg_test;

#[path = "packet_error_svg_test.rs"]
mod packet_error_svg_test;

#[path = "packet_numeric_parity_test.rs"]
mod packet_numeric_parity_test;

#[path = "packet_svg_test.rs"]
mod packet_svg_test;

#[path = "pie_svg_test.rs"]
mod pie_svg_test;

#[path = "quadrantchart_svg_test.rs"]
mod quadrantchart_svg_test;

#[path = "radar_numeric_parity_test.rs"]
mod radar_numeric_parity_test;

#[path = "radar_svg_test.rs"]
mod radar_svg_test;

#[path = "railroad_svg_test.rs"]
mod railroad_svg_test;

#[path = "sankey_svg_test.rs"]
mod sankey_svg_test;

#[path = "timeline_svg_test.rs"]
mod timeline_svg_test;

#[path = "timeline_weight_test.rs"]
mod timeline_weight_test;

#[path = "tree_view_svg_test.rs"]
mod tree_view_svg_test;

#[path = "treemap_literal_text_test.rs"]
mod treemap_literal_text_test;

#[path = "treemap_svg_test.rs"]
mod treemap_svg_test;

#[path = "venn_svg_test.rs"]
mod venn_svg_test;

#[path = "wardley_numeric_parity_test.rs"]
mod wardley_numeric_parity_test;

#[path = "wardley_svg_test.rs"]
mod wardley_svg_test;

#[path = "xychart_literal_text_test.rs"]
mod xychart_literal_text_test;

#[path = "xychart_svg_test.rs"]
mod xychart_svg_test;
