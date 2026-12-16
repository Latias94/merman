//! Bounded Mermaid `%%{...}%%` directive scanning, decoding, and stripping.
//!
//! This module provides a stable public surface for host applications that inspect or rewrite
//! Mermaid init directives without depending directly on internal preprocessing crates.

use merman_model::OperationControl;
#[cfg(feature = "source-config")]
use merman_model::OperationControlResult;
#[cfg(feature = "source-config")]
use serde_json::Value;
#[cfg(feature = "source-config")]
use std::borrow::Cow;

pub use merman_core_preprocess::directives::{
    DirectiveBlock, DirectiveRecoveryMode, MAX_DIRECTIVE_CONFIG_PARSE_BYTES,
    directive_blocks_controlled, normalize_directive_quotes_controlled,
};

/// Finds directive blocks in `input` using default unbounded [`OperationControl`].
pub fn directive_blocks(input: &str, recovery: DirectiveRecoveryMode) -> Vec<DirectiveBlock> {
    directive_blocks_controlled(input, recovery, &OperationControl::new())
        .expect("default OperationControl does not cancel")
}

/// A decoded Mermaid directive keyword and optional JSON5/literal argument value.
#[cfg(feature = "source-config")]
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedDirective {
    /// Directive keyword (for example `"init"`, `"wrap"`, or `"theme"`).
    pub ty: String,
    /// Decoded JSON5 object/array or string argument, when present.
    pub args: Option<Value>,
}

/// Result of decoding one raw directive body (without its surrounding `%%{` and `}%%`).
#[cfg(feature = "source-config")]
#[derive(Debug, Clone, PartialEq)]
pub struct DirectiveParseOutcome {
    pub directive: Option<DecodedDirective>,
    pub error: Option<String>,
}

/// One scanned directive block together with its decoded payload or parse diagnostic.
#[cfg(feature = "source-config")]
#[derive(Debug, Clone, PartialEq)]
pub struct DirectiveEntry {
    pub block: DirectiveBlock,
    pub directive: Option<DecodedDirective>,
    pub error: Option<String>,
}

/// Decodes one directive body using Mermaid's bounded JSON5 parser under `control`.
#[cfg(feature = "source-config")]
pub fn decode_directive_controlled(
    raw: &str,
    control: &OperationControl,
) -> OperationControlResult<DirectiveParseOutcome> {
    let capture = merman_core_preprocess::directives::decode_directive_controlled(raw, control)?;
    Ok(DirectiveParseOutcome {
        directive: capture.directive.map(|decoded| DecodedDirective {
            ty: decoded.ty,
            args: decoded.args,
        }),
        error: capture.error,
    })
}

/// Decodes one directive body using Mermaid's bounded JSON5 parser with default control.
#[cfg(feature = "source-config")]
pub fn decode_directive(raw: &str) -> DirectiveParseOutcome {
    decode_directive_controlled(raw, &OperationControl::new())
        .expect("default OperationControl does not cancel")
}

/// Scans and decodes all `%%{...}%%` directive blocks in `input` under `control`.
#[cfg(feature = "source-config")]
pub fn parse_directives_controlled(
    input: &str,
    recovery: DirectiveRecoveryMode,
    control: &OperationControl,
) -> OperationControlResult<Vec<DirectiveEntry>> {
    let blocks = directive_blocks_controlled(input, recovery, control)?;
    let mut entries = Vec::with_capacity(blocks.len());
    for block in blocks {
        control.checkpoint()?;
        let outcome = if block.complete {
            decode_directive_controlled(&input[block.raw.clone()], control)?
        } else {
            DirectiveParseOutcome {
                directive: None,
                error: Some("unterminated directive block".to_owned()),
            }
        };
        entries.push(DirectiveEntry {
            block,
            directive: outcome.directive,
            error: outcome.error,
        });
    }
    Ok(entries)
}

/// Scans and decodes all `%%{...}%%` directive blocks in `input` in strict mode.
#[cfg(feature = "source-config")]
pub fn parse_directives(input: &str) -> Vec<DirectiveEntry> {
    parse_directives_controlled(
        input,
        DirectiveRecoveryMode::Strict,
        &OperationControl::new(),
    )
    .expect("default OperationControl does not cancel")
}

/// Returns `input` with the given scanner-produced directive blocks removed under `control`.
///
/// # Panics
///
/// `blocks` must belong to `input` and have sorted, non-overlapping UTF-8 ranges.
#[cfg(feature = "source-config")]
pub fn remove_directive_blocks_controlled<'a>(
    input: &'a str,
    blocks: &[DirectiveBlock],
    control: &OperationControl,
) -> OperationControlResult<Cow<'a, str>> {
    merman_core_preprocess::directives::remove_directive_blocks_controlled(input, blocks, control)
}

/// Returns `input` with the given scanner-produced directive blocks removed.
///
/// # Panics
///
/// `blocks` must belong to `input` and have sorted, non-overlapping UTF-8 ranges.
#[cfg(feature = "source-config")]
pub fn remove_directive_blocks<'a>(input: &'a str, blocks: &[DirectiveBlock]) -> Cow<'a, str> {
    remove_directive_blocks_controlled(input, blocks, &OperationControl::new())
        .expect("default OperationControl does not cancel")
}

/// Removes all `%%{...}%%` directive blocks from `input` in strict mode under `control`.
#[cfg(feature = "source-config")]
pub fn strip_directives_controlled<'a>(
    input: &'a str,
    control: &OperationControl,
) -> OperationControlResult<Cow<'a, str>> {
    let blocks = directive_blocks_controlled(input, DirectiveRecoveryMode::Strict, control)?;
    remove_directive_blocks_controlled(input, &blocks, control)
}

/// Removes all `%%{...}%%` directive blocks from `input` in strict mode.
#[cfg(feature = "source-config")]
pub fn strip_directives(input: &str) -> Cow<'_, str> {
    strip_directives_controlled(input, &OperationControl::new())
        .expect("default OperationControl does not cancel")
}
