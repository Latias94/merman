//! Preserve the direct YAML helper signatures in artifacts without source configuration.

use crate::{OperationControl, OperationControlResult, SourceCapability};
use serde_json::{Map, Value};

/// Returns an unsupported-capability error unless `source-config` is enabled.
pub fn parse_frontmatter_yaml_fields(_input: &str) -> Result<Map<String, Value>, String> {
    Err(SourceCapability::SourceConfig.to_string())
}

/// Returns an unsupported-capability error while observing cooperative cancellation.
pub fn parse_frontmatter_yaml_fields_controlled(
    input: &str,
    control: &OperationControl,
) -> OperationControlResult<Result<Map<String, Value>, String>> {
    control.checkpoint()?;
    Ok(parse_frontmatter_yaml_fields(input))
}

/// Returns an unsupported-capability error while observing cooperative cancellation.
pub fn parse_frontmatter_yaml_fields_bounded_controlled(
    input: &str,
    _max_input_bytes: usize,
    _max_nesting_depth: usize,
    _max_materialized_bytes: usize,
    control: &OperationControl,
) -> OperationControlResult<Result<Map<String, Value>, String>> {
    parse_frontmatter_yaml_fields_controlled(input, control)
}
