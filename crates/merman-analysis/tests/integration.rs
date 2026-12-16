//! Consolidated integration test harness for `merman-analysis`.

#[path = "analyzer.rs"]
mod analyzer;

#[path = "config_contract.rs"]
mod config_contract;

#[path = "generation_compatibility_oracle.rs"]
mod generation_compatibility_oracle;

#[path = "payload_schema.rs"]
mod payload_schema;

#[path = "public_api.rs"]
mod public_api;

#[path = "source_positions.rs"]
mod source_positions;
