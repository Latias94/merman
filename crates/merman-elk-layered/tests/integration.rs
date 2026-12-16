//! Consolidated integration test harness for `merman-elk-layered`.

#[path = "component_packing_precision.rs"]
mod component_packing_precision;

#[path = "elk_0_12_0.rs"]
mod elk_0_12_0;

#[path = "elk_sequenced_inline.rs"]
mod elk_sequenced_inline;

#[path = "execution_boundary.rs"]
mod execution_boundary;

#[path = "hierarchy_model_order_work.rs"]
mod hierarchy_model_order_work;

#[path = "imported_label_semantics.rs"]
mod imported_label_semantics;

#[path = "model_order_scoring_semantics.rs"]
mod model_order_scoring_semantics;

#[path = "outside_node_labels.rs"]
mod outside_node_labels;
