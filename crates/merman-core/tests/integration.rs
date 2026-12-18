//! Consolidated integration test harness for `merman-core`.

#[path = "agentflow_position_contract.rs"]
mod agentflow_position_contract;

#[path = "appearance_resolution.rs"]
mod appearance_resolution;

#[path = "block_lifecycle.rs"]
mod block_lifecycle;

#[path = "block_numeric_parity_test.rs"]
mod block_numeric_parity_test;

#[path = "bounded_lifecycle.rs"]
mod bounded_lifecycle;

#[path = "c4_numeric_parity_test.rs"]
mod c4_numeric_parity_test;

#[path = "class_aggregation_boundary_parity_test.rs"]
mod class_aggregation_boundary_parity_test;

#[path = "class_ignored_statement.rs"]
mod class_ignored_statement;

#[path = "class_member_sanitization_order_parity_test.rs"]
mod class_member_sanitization_order_parity_test;

#[path = "class_method_signature_parity_test.rs"]
mod class_method_signature_parity_test;

#[path = "deep_lifecycle.rs"]
mod deep_lifecycle;

#[path = "editor_semantic_facts.rs"]
mod editor_semantic_facts;

#[path = "er_attribute_style_test.rs"]
mod er_attribute_style_test;

#[path = "er_keyword_endpoint_parity_test.rs"]
mod er_keyword_endpoint_parity_test;

#[path = "eventmodeling_contract.rs"]
mod eventmodeling_contract;

#[path = "family_resource_limits_test.rs"]
mod family_resource_limits_test;

#[path = "flowchart_bpmn_registry.rs"]
mod flowchart_bpmn_registry;

#[path = "flowchart_interaction_order_parity_test.rs"]
mod flowchart_interaction_order_parity_test;

#[path = "flowchart_label_sources.rs"]
mod flowchart_label_sources;

#[path = "flowchart_style_order_test.rs"]
mod flowchart_style_order_test;

#[path = "gantt_task_boundary_parity_test.rs"]
mod gantt_task_boundary_parity_test;

#[path = "grammar_carrier_lifecycle.rs"]
mod grammar_carrier_lifecycle;

#[path = "jison_accessibility_parity.rs"]
mod jison_accessibility_parity;

#[path = "jison_text_normalization_parity_test.rs"]
mod jison_text_normalization_parity_test;

#[path = "journey_scalar_parity_test.rs"]
mod journey_scalar_parity_test;

#[path = "kanban_config_bounds.rs"]
mod kanban_config_bounds;

#[path = "lean_input.rs"]
mod lean_input;

#[path = "managed_semantic_json.rs"]
mod managed_semantic_json;

#[path = "mermaid_13_input.rs"]
mod mermaid_13_input;

#[path = "nesting_depth_limits.rs"]
mod nesting_depth_limits;

#[path = "numeric_display_parity_test.rs"]
mod numeric_display_parity_test;

#[path = "packet_numeric_parity_test.rs"]
mod packet_numeric_parity_test;

#[path = "parse_projection_contract.rs"]
mod parse_projection_contract;

#[path = "popular_numeric_grammar_parity_test.rs"]
mod popular_numeric_grammar_parity_test;

#[path = "public_parse_config.rs"]
mod public_parse_config;

#[path = "quadrant_value_ingestion_parity_test.rs"]
mod quadrant_value_ingestion_parity_test;

#[path = "radar_numeric_parity_test.rs"]
mod radar_numeric_parity_test;

#[path = "sankey_value_ingestion_parity_test.rs"]
mod sankey_value_ingestion_parity_test;

#[path = "semantic_editor_snapshot.rs"]
mod semantic_editor_snapshot;

#[path = "semantic_request_contract.rs"]
mod semantic_request_contract;

#[path = "sequence_actor_continuation_parity_test.rs"]
mod sequence_actor_continuation_parity_test;

#[path = "sequence_autonumber_overflow_parity_test.rs"]
mod sequence_autonumber_overflow_parity_test;

#[path = "sequence_menu_text_parity_test.rs"]
mod sequence_menu_text_parity_test;

#[path = "sequence_text_normalization_parity_test.rs"]
mod sequence_text_normalization_parity_test;

#[path = "snapshots.rs"]
mod snapshots;

#[path = "source_presentation.rs"]
mod source_presentation;

#[path = "state_keyword_scope_test.rs"]
mod state_keyword_scope_test;

#[path = "state_note_alias_parity_test.rs"]
mod state_note_alias_parity_test;

#[path = "state_whitespace_parity_test.rs"]
mod state_whitespace_parity_test;

#[path = "usecase_contract.rs"]
mod usecase_contract;

#[path = "wardley_numeric_parity_test.rs"]
mod wardley_numeric_parity_test;

#[path = "xychart_numeric_parity_test.rs"]
mod xychart_numeric_parity_test;

#[path = "xychart_numeric_whitespace_parity_test.rs"]
mod xychart_numeric_whitespace_parity_test;

#[path = "zenuml_grammar_test.rs"]
mod zenuml_grammar_test;
