//! Consolidated integration test harness for `merman-bindings-core`.

#[path = "edge_geometry.rs"]
mod edge_geometry;

#[path = "host_render_contract.rs"]
mod host_render_contract;

#[path = "kanban_adaptation.rs"]
mod kanban_adaptation;

#[path = "native_fonts.rs"]
mod native_fonts;

#[path = "prepared_source.rs"]
mod prepared_source;

#[path = "semantic_presentation_boundary.rs"]
mod semantic_presentation_boundary;

#[path = "shoal_preview.rs"]
mod shoal_preview;
