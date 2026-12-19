//! Bounded YAML parsing and source-order capture for preprocessed text.

#[cfg(feature = "yaml-editor")]
mod editor;
mod grid;
mod ordered;
mod scalar;

pub use crate::grid_config::{
    GridPlacementFieldSource, GridPlacementOccurrenceSource, GridPlacementSource,
    GridPlacementsSource,
};
#[doc(hidden)]
pub use crate::grid_config::{
    GridSource, GridSourceError, GridSourceOrigin, merge_source_grid, sanitize_grid_section,
    validate_configured_grid,
};
pub use crate::grid_coordinate::InlineGridNonfinite;
#[cfg(feature = "yaml-editor")]
pub use editor::{
    YamlConfigKeyEvidence, YamlConfigReplacement, YamlInsertOrder, YamlInsertOrderRequest,
};

#[cfg(feature = "yaml-editor")]
use crate::SourceConfigPath;
#[cfg(feature = "yaml-editor")]
use editor::{ConfigSlot, InsertOrderCapture, YamlKeySource, yaml_key_span_is_rewrite_safe};
#[cfg(feature = "yaml-editor")]
use granit_parser::StructureStyle;
use granit_parser::{Event, Parser, ScalarStyle, Span};
use grid::GridYamlScope;
use merman_model::json::{
    JSON_OBJECT_ENTRY_CHARGE_BYTES, JSON_VALUE_CHARGE_BYTES, clone_value_nonrecursive,
    drop_value_nonrecursive,
};
use merman_model::{
    MAX_DIAGRAM_NESTING_DEPTH, OperationControl, OperationControlResult, SourceSpan,
};
use scalar::{YamlNonfiniteNumber, scalar_to_value, yaml_nonfinite_number, yaml_string_value};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::mem::size_of;
use std::ops::Range;

const YAML_MATERIALIZATION_MIN_BYTES: usize = 64 * 1024;
const YAML_MATERIALIZATION_INPUT_MULTIPLIER: usize = 16;
pub const YAML_PARSER_MAX_INPUT_BYTES: usize = 4 * 1024 * 1024;
/// Default total materialized byte budget shared across inline YAML blocks in one diagram.
pub const DEFAULT_SHARED_INLINE_YAML_BUDGET_BYTES: usize = 1024 * 1024;
/// Covers `serde_json`'s decimal integer and finite binary64 spellings.
const YAML_NUMBER_TEXT_BYTES: usize = 32;
/// Mappings up to this size scan `entries` linearly for duplicate keys before promoting to a `HashSet`.
const SMALL_MAPPING_LINEAR_LIMIT: usize = 16;

fn mermaid_inline_yaml(input: &str) -> String {
    if input.contains('\n') {
        format!("{input}\n")
    } else {
        format!("{{\n{input}\n}}")
    }
}

/// Parses Mermaid inline YAML with the diagram nesting limit and the YAML parser budgets.
pub fn parse_mermaid_inline_yaml_controlled(
    input: &str,
    control: &OperationControl,
) -> OperationControlResult<Result<Value, String>> {
    let parsed = parse_mermaid_inline_yaml_with_collection_text_controlled(input, &[], control)?;
    Ok(parsed.map(|(value, _)| value))
}

/// Parses Mermaid inline YAML and captures ordered JSON for selected top-level collections.
pub fn parse_mermaid_inline_yaml_with_collection_text_controlled(
    input: &str,
    collection_text_keys: &[&'static str],
    control: &OperationControl,
) -> OperationControlResult<Result<(Value, YamlCollectionText), String>> {
    let captured = parse_yaml_with_capture_controlled(
        &mermaid_inline_yaml(input),
        MAX_DIAGRAM_NESTING_DEPTH,
        collection_text_keys,
        control,
    )?;
    Ok(captured
        .value
        .map(|value| (value, captured.collection_text)))
}

/// Parsed single-document YAML node retaining source key order, repeated keys,
/// exact authored numeric text, and literal-block multiline flags for `yaml` diagrams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YamlTreeNode {
    Null,
    Bool(bool),
    Number(String),
    String { value: String, multiline: bool },
    Object(Vec<(String, YamlTreeNode)>),
    Array(Vec<YamlTreeNode>),
}

impl Drop for YamlTreeNode {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            YamlTreeNode::Object(entries) => {
                stack.extend(std::mem::take(entries).into_iter().map(|(_, v)| v));
            }
            YamlTreeNode::Array(items) => {
                stack.extend(std::mem::take(items));
            }
            _ => return,
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                YamlTreeNode::Object(entries) => {
                    stack.extend(std::mem::take(entries).into_iter().map(|(_, v)| v));
                }
                YamlTreeNode::Array(items) => {
                    stack.extend(std::mem::take(items));
                }
                _ => {}
            }
        }
    }
}

/// Parses a single YAML document into [`YamlTreeNode`] using bounded iterative construction,
/// enforcing `YAML_PARSER_MAX_INPUT_BYTES`, `max_nesting_depth`, `budget`, and cancellation.
pub fn parse_yaml_tree_controlled(
    input: &str,
    max_nesting_depth: usize,
    budget: &mut YamlInlineBudget,
    control: &OperationControl,
) -> OperationControlResult<Result<Option<YamlTreeNode>, String>> {
    control.checkpoint()?;
    if input.len() > YAML_PARSER_MAX_INPUT_BYTES {
        return Ok(Err(format!(
            "YAML input exceeds maximum size of {YAML_PARSER_MAX_INPUT_BYTES} bytes"
        )));
    }
    enum Frame {
        Seq(Vec<YamlTreeNode>),
        Map {
            entries: Vec<(String, YamlTreeNode)>,
            pending_key: Option<String>,
        },
    }
    fn node_as_key(mut node: YamlTreeNode) -> String {
        match &mut node {
            YamlTreeNode::Null => "null".to_owned(),
            YamlTreeNode::Bool(v) => v.to_string(),
            YamlTreeNode::Number(t) => std::mem::take(t),
            YamlTreeNode::String { value, .. } => std::mem::take(value),
            YamlTreeNode::Object(_) => "[object]".to_owned(),
            YamlTreeNode::Array(_) => "[array]".to_owned(),
        }
    }
    let options = granit_parser::options! {
        emit_comments: false,
    };
    let mut parser = Parser::new_from_str_with_options(input, options);
    let mut stack: Vec<Frame> = Vec::new();
    let mut root: Option<YamlTreeNode> = None;
    let mut doc_count = 0usize;
    let mut remaining = budget.remaining_bytes;
    let mut index = 0usize;
    let push_value = |stack: &mut Vec<Frame>,
                      root: &mut Option<YamlTreeNode>,
                      node: YamlTreeNode|
     -> Result<(), String> {
        match stack.last_mut() {
            None => {
                if root.is_some() {
                    return Err("YAML diagrams support a single document only".to_owned());
                }
                *root = Some(node);
            }
            Some(Frame::Seq(items)) => items.push(node),
            Some(Frame::Map {
                entries,
                pending_key,
            }) => {
                if let Some(key) = pending_key.take() {
                    entries.push((key, node));
                } else {
                    *pending_key = Some(node_as_key(node));
                }
            }
        }
        Ok(())
    };

    while let Some(next) = parser.next_event() {
        if index.is_multiple_of(64) {
            control.checkpoint()?;
        }
        index += 1;
        let (event, _span) = match next {
            Ok(pair) => pair,
            Err(err) => {
                budget.remaining_bytes = remaining;
                return Ok(Err(err.to_string()));
            }
        };
        let step: Result<(), String> = (|| match event {
            Event::DocumentStart { .. } => {
                doc_count += 1;
                if doc_count > 1 {
                    return Err("YAML diagrams support a single document only".to_owned());
                }
                Ok(())
            }
            Event::StreamStart { .. } | Event::StreamEnd { .. } | Event::DocumentEnd { .. } => {
                Ok(())
            }
            Event::Alias { .. } => {
                if budget.reject_anchors {
                    Err("YAML aliases are not supported in this context".to_owned())
                } else {
                    Err("YAML aliases are not supported in YAML diagrams".to_owned())
                }
            }
            Event::SequenceStart { anchor_id, .. } => {
                if anchor_id != 0 && budget.reject_anchors {
                    return Err("YAML anchors are not supported in this context".to_owned());
                }
                if stack.len() >= max_nesting_depth {
                    return Err(format!(
                        "YAML nesting depth exceeds maximum of {max_nesting_depth}"
                    ));
                }
                charge_yaml_arena(&mut remaining, size_of::<Frame>() + JSON_VALUE_CHARGE_BYTES)?;
                stack.push(Frame::Seq(Vec::new()));
                Ok(())
            }
            Event::MappingStart { anchor_id, .. } => {
                if anchor_id != 0 && budget.reject_anchors {
                    return Err("YAML anchors are not supported in this context".to_owned());
                }
                if stack.len() >= max_nesting_depth {
                    return Err(format!(
                        "YAML nesting depth exceeds maximum of {max_nesting_depth}"
                    ));
                }
                charge_yaml_arena(&mut remaining, size_of::<Frame>() + JSON_VALUE_CHARGE_BYTES)?;
                stack.push(Frame::Map {
                    entries: Vec::new(),
                    pending_key: None,
                });
                Ok(())
            }
            Event::SequenceEnd { .. } => match stack.pop() {
                Some(Frame::Seq(items)) => {
                    push_value(&mut stack, &mut root, YamlTreeNode::Array(items))
                }
                _ => Err("unexpected YAML sequence end".to_owned()),
            },
            Event::MappingEnd { .. } => match stack.pop() {
                Some(Frame::Map {
                    mut entries,
                    pending_key,
                }) => {
                    if let Some(key) = pending_key {
                        entries.push((key, YamlTreeNode::Null));
                    }
                    push_value(&mut stack, &mut root, YamlTreeNode::Object(entries))
                }
                _ => Err("unexpected YAML mapping end".to_owned()),
            },
            Event::Scalar {
                value: raw,
                style,
                anchor_id,
                tag,
                ..
            } => {
                if anchor_id != 0 && budget.reject_anchors {
                    return Err("YAML anchors are not supported in this context".to_owned());
                }
                charge_yaml_arena(&mut remaining, JSON_VALUE_CHARGE_BYTES)?;
                let multiline = matches!(style, ScalarStyle::Literal { .. });
                let mut probe_remaining = remaining;
                let value = scalar_to_value(&raw, style, tag.as_deref(), &mut probe_remaining)?;
                remaining = probe_remaining;
                let node = match value {
                    Value::Null => YamlTreeNode::Null,
                    Value::Bool(v) => YamlTreeNode::Bool(v),
                    Value::Number(num) => {
                        let text = if matches!(style, ScalarStyle::Plain { .. })
                            && yaml_nonfinite_number(&raw).is_none()
                        {
                            charge_yaml_arena(&mut remaining, raw.len())?;
                            raw.into_owned()
                        } else {
                            let formatted = num.to_string();
                            charge_yaml_arena(&mut remaining, formatted.len())?;
                            formatted
                        };
                        YamlTreeNode::Number(text)
                    }
                    Value::String(s) => YamlTreeNode::String {
                        value: s,
                        multiline,
                    },
                    Value::Array(_) | Value::Object(_) => unreachable!(),
                };
                push_value(&mut stack, &mut root, node)
            }
            _ => Ok(()),
        })();
        if let Err(err) = step {
            budget.remaining_bytes = remaining;
            return Ok(Err(err));
        }
    }
    budget.remaining_bytes = remaining;
    if !stack.is_empty() {
        return Ok(Err("unterminated YAML collection".to_owned()));
    }
    control.checkpoint()?;
    Ok(Ok(root))
}

#[cfg(test)]
fn parse_yaml_value(input: &str, max_nesting_depth: usize) -> Result<Value, String> {
    let control = OperationControl::new();
    parse_yaml_value_controlled(input, max_nesting_depth, &control)
        .expect("a private parse control cannot be cancelled")
}

pub fn parse_yaml_value_controlled(
    input: &str,
    max_nesting_depth: usize,
    control: &OperationControl,
) -> OperationControlResult<Result<Value, String>> {
    parse_yaml_value_with_limits_controlled(
        input,
        YAML_PARSER_MAX_INPUT_BYTES,
        max_nesting_depth,
        default_materialization_budget(input),
        control,
    )
}

fn default_materialization_budget(input: &str) -> usize {
    input
        .len()
        .saturating_mul(YAML_MATERIALIZATION_INPUT_MULTIPLIER)
        .max(YAML_MATERIALIZATION_MIN_BYTES)
}

pub struct YamlValueCapture {
    pub value: Result<Value, String>,
    /// Location of a scanner error in the YAML input, when available.
    pub error_span: Option<SourceSpan>,
    pub collection_text: YamlCollectionText,
    pub grid_placements: Option<GridPlacementsSource>,
    #[cfg(feature = "yaml-editor")]
    pub keys: Vec<YamlConfigKeyEvidence>,
    #[cfg(feature = "yaml-editor")]
    pub rewrite_safe: bool,
    #[cfg(feature = "yaml-editor")]
    pub config_replacement: Option<YamlConfigReplacement>,
}

/// Ordered JSON text for requested top-level collection fields.
pub type YamlCollectionText = BTreeMap<&'static str, String>;

/// Shared per-diagram materialization budget and anchor policy for inline Mermaid YAML blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YamlInlineBudget {
    pub remaining_bytes: usize,
    pub reject_anchors: bool,
}

impl YamlInlineBudget {
    pub const fn new(remaining_bytes: usize, reject_anchors: bool) -> Self {
        Self {
            remaining_bytes,
            reject_anchors,
        }
    }

    /// Creates a shared budget sized with [`DEFAULT_SHARED_INLINE_YAML_BUDGET_BYTES`].
    pub const fn default_shared(reject_anchors: bool) -> Self {
        Self::new(DEFAULT_SHARED_INLINE_YAML_BUDGET_BYTES, reject_anchors)
    }

    /// Creates a shared budget scaled from the enclosing diagram source length and clamped
    /// between the minimum block budget and [`YAML_PARSER_MAX_INPUT_BYTES`].
    pub fn for_source_len(source_len: usize, reject_anchors: bool) -> Self {
        let budget = source_len
            .saturating_mul(YAML_MATERIALIZATION_INPUT_MULTIPLIER)
            .clamp(YAML_MATERIALIZATION_MIN_BYTES, YAML_PARSER_MAX_INPUT_BYTES);
        Self::new(budget, reject_anchors)
    }
}

#[derive(Default)]
struct Capture<'a> {
    collection_text_keys: &'a [&'static str],
    root_key_order: Option<&'a mut Vec<String>>,
    inline_grid_nonfinite: Option<&'a mut InlineGridNonfinite>,
    grid_placements: bool,
    reject_anchors: bool,
    spent_bytes: Option<&'a mut usize>,
    #[cfg(all(test, feature = "yaml-editor"))]
    ordered_document: Option<&'a mut String>,
    #[cfg(feature = "yaml-editor")]
    insert_order: Option<InsertOrderCapture<'a>>,
    #[cfg(feature = "yaml-editor")]
    keys: bool,
}

pub fn parse_yaml_with_capture_controlled(
    input: &str,
    max_nesting_depth: usize,
    collection_text_keys: &[&'static str],
    control: &OperationControl,
) -> OperationControlResult<YamlValueCapture> {
    parse_yaml_controlled(
        input,
        YAML_PARSER_MAX_INPUT_BYTES,
        max_nesting_depth,
        default_materialization_budget(input),
        Capture {
            collection_text_keys,
            ..Capture::default()
        },
        control,
    )
}

#[cfg(feature = "yaml-editor")]
pub fn parse_yaml_frontmatter_capture_controlled(
    input: &str,
    max_nesting_depth: usize,
    collection_text_keys: &[&'static str],
    insert_order_request: Option<YamlInsertOrderRequest<'_>>,
    control: &OperationControl,
) -> OperationControlResult<(YamlValueCapture, Option<YamlInsertOrder>)> {
    let mut insert_order = None;
    let captured = parse_yaml_controlled(
        input,
        YAML_PARSER_MAX_INPUT_BYTES,
        max_nesting_depth,
        default_materialization_budget(input),
        Capture {
            collection_text_keys,
            grid_placements: true,
            keys: insert_order_request.is_some(),
            insert_order: insert_order_request.map(|request| InsertOrderCapture {
                request,
                output: &mut insert_order,
            }),
            ..Capture::default()
        },
        control,
    )?;
    Ok((captured, insert_order))
}

#[cfg(not(feature = "yaml-editor"))]
pub(crate) fn parse_yaml_frontmatter_capture_controlled(
    input: &str,
    max_nesting_depth: usize,
    collection_text_keys: &[&'static str],
    control: &OperationControl,
) -> OperationControlResult<YamlValueCapture> {
    parse_yaml_controlled(
        input,
        YAML_PARSER_MAX_INPUT_BYTES,
        max_nesting_depth,
        default_materialization_budget(input),
        Capture {
            collection_text_keys,
            grid_placements: true,
            ..Capture::default()
        },
        control,
    )
}

/// Parses Mermaid inline YAML and preserves the authored order of its root keys.
pub fn parse_mermaid_inline_yaml_with_root_order_controlled(
    input: &str,
    control: &OperationControl,
) -> OperationControlResult<Result<(Value, Vec<String>), String>> {
    let mut root_key_order = Vec::new();
    let value = parse_mermaid_inline_yaml_with_root_fields_controlled(
        input,
        Some(&mut root_key_order),
        None,
        control,
    )?;
    Ok(value.map(|value| (value, root_key_order)))
}

/// Projects requested inline evidence from the same bounded YAML decode as the JSON value.
#[doc(hidden)]
pub fn parse_mermaid_inline_yaml_with_root_fields_controlled(
    input: &str,
    root_key_order: Option<&mut Vec<String>>,
    inline_grid_nonfinite: Option<&mut InlineGridNonfinite>,
    control: &OperationControl,
) -> OperationControlResult<Result<Value, String>> {
    let input = mermaid_inline_yaml(input);
    let captured = parse_yaml_controlled(
        &input,
        YAML_PARSER_MAX_INPUT_BYTES,
        MAX_DIAGRAM_NESTING_DEPTH,
        default_materialization_budget(&input),
        Capture {
            root_key_order,
            inline_grid_nonfinite,
            ..Capture::default()
        },
        control,
    )?;
    Ok(captured.value)
}

/// Parses Mermaid inline YAML while charging a caller-owned shared diagram budget and
/// enforcing optional YAML anchor/alias rejection.
pub fn parse_mermaid_inline_yaml_with_budget_controlled(
    input: &str,
    root_key_order: Option<&mut Vec<String>>,
    inline_grid_nonfinite: Option<&mut InlineGridNonfinite>,
    budget: &mut YamlInlineBudget,
    control: &OperationControl,
) -> OperationControlResult<Result<Value, String>> {
    let parsed = parse_mermaid_inline_yaml_with_budget_impl(
        input,
        &[],
        root_key_order,
        inline_grid_nonfinite,
        budget,
        control,
    )?;
    Ok(parsed.map(|(value, _)| value))
}

/// Parses Mermaid inline YAML, captures ordered JSON for selected top-level collections,
/// charges a caller-owned shared diagram budget, and enforces optional anchor/alias rejection.
pub fn parse_mermaid_inline_yaml_with_collection_text_and_budget_controlled(
    input: &str,
    collection_text_keys: &[&'static str],
    budget: &mut YamlInlineBudget,
    control: &OperationControl,
) -> OperationControlResult<Result<(Value, YamlCollectionText), String>> {
    parse_mermaid_inline_yaml_with_budget_impl(
        input,
        collection_text_keys,
        None,
        None,
        budget,
        control,
    )
}

fn parse_mermaid_inline_yaml_with_budget_impl(
    input: &str,
    collection_text_keys: &[&'static str],
    root_key_order: Option<&mut Vec<String>>,
    inline_grid_nonfinite: Option<&mut InlineGridNonfinite>,
    budget: &mut YamlInlineBudget,
    control: &OperationControl,
) -> OperationControlResult<Result<(Value, YamlCollectionText), String>> {
    control.checkpoint()?;
    if budget.remaining_bytes == 0 {
        return Ok(Err(
            "YAML inline metadata exceeds the shared materialization budget".to_string(),
        ));
    }
    if input.len().saturating_add(4) > YAML_PARSER_MAX_INPUT_BYTES {
        budget.remaining_bytes = budget
            .remaining_bytes
            .saturating_sub(JSON_VALUE_CHARGE_BYTES);
        return Ok(Err(format!(
            "YAML input exceeds the safe parser budget of {YAML_PARSER_MAX_INPUT_BYTES} bytes"
        )));
    }
    if input.len() > budget.remaining_bytes {
        budget.remaining_bytes = 0;
        return Ok(Err(
            "YAML inline metadata exceeds the shared materialization budget".to_string(),
        ));
    }
    let wrapped = mermaid_inline_yaml(input);
    let per_block_budget = default_materialization_budget(&wrapped).min(budget.remaining_bytes);
    let mut spent_bytes = 0usize;
    let captured = parse_yaml_controlled(
        &wrapped,
        YAML_PARSER_MAX_INPUT_BYTES,
        MAX_DIAGRAM_NESTING_DEPTH,
        per_block_budget,
        Capture {
            collection_text_keys,
            root_key_order,
            inline_grid_nonfinite,
            reject_anchors: budget.reject_anchors,
            spent_bytes: Some(&mut spent_bytes),
            ..Capture::default()
        },
        control,
    )?;
    let charge = spent_bytes.max(JSON_VALUE_CHARGE_BYTES);
    budget.remaining_bytes = budget.remaining_bytes.saturating_sub(charge);
    Ok(captured
        .value
        .map(|value| (value, captured.collection_text)))
}

pub fn parse_yaml_value_with_limits_controlled(
    input: &str,
    max_input_bytes: usize,
    max_nesting_depth: usize,
    materialization_budget: usize,
    control: &OperationControl,
) -> OperationControlResult<Result<Value, String>> {
    Ok(parse_yaml_controlled(
        input,
        max_input_bytes,
        max_nesting_depth,
        materialization_budget,
        Capture::default(),
        control,
    )?
    .value)
}

fn parse_yaml_controlled(
    input: &str,
    max_input_bytes: usize,
    max_nesting_depth: usize,
    materialization_budget: usize,
    capture: Capture<'_>,
    control: &OperationControl,
) -> OperationControlResult<YamlValueCapture> {
    control.checkpoint()?;
    if input.len() > max_input_bytes {
        return Ok(YamlValueCapture {
            value: Err(format!(
                "YAML input exceeds the safe parser budget of {max_input_bytes} bytes"
            )),
            error_span: None,
            collection_text: YamlCollectionText::new(),
            grid_placements: None,
            #[cfg(feature = "yaml-editor")]
            keys: Vec::new(),
            #[cfg(feature = "yaml-editor")]
            rewrite_safe: false,
            #[cfg(feature = "yaml-editor")]
            config_replacement: None,
        });
    }
    #[cfg(feature = "yaml-editor")]
    let mut capture = capture;
    let mut builder = capture.value_builder(input, max_nesting_depth, materialization_budget);
    let initial_arena_bytes = builder.remaining_arena_bytes;
    let scan = scan_yaml_events_controlled(input, &mut builder, control)?;
    #[cfg(feature = "yaml-editor")]
    let mut scan = scan;
    #[cfg(feature = "yaml-editor")]
    let mut initial_arena_bytes = initial_arena_bytes;
    #[cfg(feature = "yaml-editor")]
    if capture.keys
        && matches!(
            &scan,
            Err(YamlEventScanError::Parser(error))
                if error.kind() == &granit_parser::ErrorKind::TooManyComments
        )
    {
        drop(builder);
        control.checkpoint()?;
        capture.keys = false;
        builder = capture.value_builder(input, max_nesting_depth, materialization_budget);
        initial_arena_bytes = builder.remaining_arena_bytes;
        scan = scan_yaml_events_controlled(input, &mut builder, control)?;
        builder.rewrite_safe = false;
    }
    if let Err(error) = scan {
        if let Some(spent) = capture.spent_bytes {
            *spent = initial_arena_bytes.saturating_sub(builder.remaining_arena_bytes);
        }
        #[cfg(feature = "yaml-editor")]
        let (keys, _) = builder.take_capture();
        let (message, error_span) = match error {
            YamlEventScanError::Parser(error) => {
                let span = error.marker().byte_offset().and_then(|offset| {
                    let length = input.get(offset..)?.chars().next().map_or(0, |character| {
                        if matches!(character, '\r' | '\n') {
                            0
                        } else {
                            character.len_utf8()
                        }
                    });
                    Some(SourceSpan::new(offset, offset + length))
                });
                (error.to_string(), span)
            }
            YamlEventScanError::Value(message) => (message, None),
        };
        return Ok(YamlValueCapture {
            value: Err(message),
            error_span,
            collection_text: YamlCollectionText::new(),
            grid_placements: None,
            #[cfg(feature = "yaml-editor")]
            keys,
            #[cfg(feature = "yaml-editor")]
            rewrite_safe: false,
            #[cfg(feature = "yaml-editor")]
            config_replacement: None,
        });
    }

    control.checkpoint()?;
    project_yaml_capture(
        #[cfg(feature = "yaml-editor")]
        input,
        builder,
        capture,
        control,
    )
}

impl Capture<'_> {
    fn value_builder(
        &self,
        input: &str,
        max_nesting_depth: usize,
        materialization_budget: usize,
    ) -> YamlValueBuilder {
        let grid_root_scope = if self.grid_placements {
            GridYamlScope::Root
        } else if self.inline_grid_nonfinite.is_some() {
            GridYamlScope::InlineRoot
        } else {
            GridYamlScope::Ignore
        };
        let builder = YamlValueBuilder::new(
            input,
            max_nesting_depth,
            materialization_budget,
            self.reject_anchors,
            grid_root_scope,
            #[cfg(feature = "yaml-editor")]
            self.keys,
        );
        #[cfg(feature = "yaml-editor")]
        let builder = {
            let mut builder = builder;
            builder.frontmatter_appendable = self.insert_order.is_some();
            if self.keys && input.len() <= crate::directives::MAX_DIRECTIVE_CONFIG_PARSE_BYTES {
                builder.frontmatter_config_key = self
                    .insert_order
                    .as_ref()
                    .map(|capture| capture.request.insert_key);
            }
            builder
        };
        builder
    }
}

enum YamlEventScanError {
    Parser(granit_parser::ScanError),
    Value(String),
}

/// Checks tokenized YAML for anchors and aliases before decoding frontmatter fields.
/// Syntax and resource errors remain the responsibility of the bounded field decoder.
pub(crate) fn contains_yaml_anchor_controlled(
    input: &str,
    control: &OperationControl,
) -> OperationControlResult<bool> {
    if input.len() > YAML_PARSER_MAX_INPUT_BYTES {
        return Ok(false);
    }
    let mut has_marker = false;
    for chunk in input
        .as_bytes()
        .chunks(crate::scan::controlled::CONTROLLED_SCAN_CHECKPOINT_BYTES)
    {
        control.checkpoint()?;
        if chunk.contains(&b'&') || chunk.contains(&b'*') {
            has_marker = true;
            break;
        }
    }
    if !has_marker {
        return Ok(false);
    }
    let mut parser =
        Parser::new_from_str_with_options(input, granit_parser::options! { emit_comments: false });
    let mut depth = 0usize;
    let mut index = 0usize;
    while let Some(Ok((event, _))) = parser.next_event() {
        if index.is_multiple_of(64) {
            control.checkpoint()?;
        }
        index += 1;
        match event {
            Event::Alias { .. } => return Ok(true),
            Event::Scalar {
                anchor_id: anchor, ..
            } if anchor != 0 => return Ok(true),
            Event::SequenceStart {
                anchor_id: anchor, ..
            }
            | Event::MappingStart {
                anchor_id: anchor, ..
            } => {
                if anchor != 0 {
                    return Ok(true);
                }
                depth += 1;
                if depth > MAX_DIAGRAM_NESTING_DEPTH {
                    return Ok(false);
                }
            }
            Event::SequenceEnd { .. } | Event::MappingEnd { .. } => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    control.checkpoint()?;
    Ok(false)
}

#[inline(never)]
fn scan_yaml_events_controlled(
    input: &str,
    builder: &mut YamlValueBuilder,
    control: &OperationControl,
) -> OperationControlResult<Result<(), YamlEventScanError>> {
    let options = granit_parser::options! {
        #[cfg(feature = "yaml-editor")]
        emit_comments: builder.capture_keys,
        #[cfg(not(feature = "yaml-editor"))]
        emit_comments: false,
    };
    let mut parser = Parser::new_from_str_with_options(input, options);
    let mut index = 0usize;
    while let Some(event) = parser.next_event() {
        if index.is_multiple_of(64) {
            control.checkpoint()?;
        }
        index += 1;
        let (event, span) = match event {
            Ok(event) => event,
            Err(error) => return Ok(Err(YamlEventScanError::Parser(error))),
        };
        if let Err(error) = builder.on_event(input, event, span) {
            return Ok(Err(YamlEventScanError::Value(error)));
        }
    }
    Ok(Ok(()))
}

#[inline(never)]
fn project_yaml_capture(
    #[cfg(feature = "yaml-editor")] input: &str,
    mut builder: YamlValueBuilder,
    capture: Capture<'_>,
    control: &OperationControl,
) -> OperationControlResult<YamlValueCapture> {
    #[cfg(feature = "yaml-editor")]
    let (keys, mut rewrite_safe) = builder.take_capture();
    let mut capture = capture;
    let spent_bytes = capture.spent_bytes.take();
    let take_values = !builder.needs_arena_after_materialize_controlled(&capture, control)?;
    let mut value = builder.finish_controlled(take_values, spent_bytes, control)?;
    #[cfg(feature = "yaml-editor")]
    let insert_order = capture.insert_order;
    #[cfg(feature = "yaml-editor")]
    let mut config_replacement = None;
    let captured = (|| {
        if !value.as_ref().is_ok_and(Value::is_object) {
            #[cfg(feature = "yaml-editor")]
            if let Some(insert_order) = insert_order
                && builder.frontmatter_appendable
                && input.is_empty()
                && builder.root.is_none()
                && matches!(&value, Ok(Value::Null))
            {
                *insert_order.output = Some(YamlInsertOrder::NoRoutes);
            }
            return Ok(Some((YamlCollectionText::new(), None)));
        }
        if take_values {
            if let Some(nonfinite) = capture.inline_grid_nonfinite {
                *nonfinite = InlineGridNonfinite::default();
            }
            return Ok(Some((YamlCollectionText::new(), None)));
        }
        let mut remaining_json_bytes = builder.materialization_budget;
        #[cfg(all(test, feature = "yaml-editor"))]
        if let Some(document) = capture.ordered_document
            && let Some(root) = builder.root
        {
            let Some(json) =
                builder.project_ordered_json(root, &mut remaining_json_bytes, control)?
            else {
                return Ok(None);
            };
            *document = json;
        }
        let Some(collection_text) = builder.capture_collection_text(
            capture.collection_text_keys,
            &mut remaining_json_bytes,
            control,
        )?
        else {
            return Ok(None);
        };
        #[cfg(feature = "yaml-editor")]
        if let Some(insert_order) = insert_order
            && let Ok(Value::Object(fields)) = &value
        {
            let request = insert_order.request;
            if fields.contains_key(request.insert_key) {
                config_replacement =
                    builder.config_replacement_controlled(input, request, fields, control)?;
            } else if builder.frontmatter_appendable {
                *insert_order.output =
                    Some(builder.compatibility_order_controlled(request, fields, control)?);
            }
        }
        let grid_placements = if capture.grid_placements
            && value
                .as_ref()
                .is_ok_and(|value| value.pointer("/config/grid/placements").is_some())
        {
            builder.grid_placements_source(control)?
        } else {
            None
        };
        builder.take_inline_root_fields(
            capture.root_key_order,
            capture.inline_grid_nonfinite,
            control,
        )?;
        Ok(Some((collection_text, grid_placements)))
    })();
    let (collection_text, grid_placements) = match captured {
        Ok(Some(captured)) => captured,
        Ok(None) => {
            let error = Err("YAML ordered JSON exceeds the safe projection budget".to_owned());
            if let Ok(discarded) = std::mem::replace(&mut value, error) {
                drop_value_nonrecursive(discarded);
            }
            #[cfg(feature = "yaml-editor")]
            {
                rewrite_safe = false;
            }
            (YamlCollectionText::new(), None)
        }
        Err(cancelled) => {
            if let Ok(value) = value {
                drop_value_nonrecursive(value);
            }
            return Err(cancelled);
        }
    };
    #[cfg(feature = "yaml-editor")]
    if value.is_err() {
        config_replacement = None;
    }
    Ok(YamlValueCapture {
        value,
        error_span: None,
        collection_text,
        grid_placements,
        #[cfg(feature = "yaml-editor")]
        keys,
        #[cfg(feature = "yaml-editor")]
        rewrite_safe,
        #[cfg(feature = "yaml-editor")]
        config_replacement,
    })
}

fn yaml_key_span(input: &str, span: Span, style: ScalarStyle) -> Option<Range<usize>> {
    let mut range = span.byte_range()?;
    if matches!(
        style,
        ScalarStyle::SingleQuoted { .. } | ScalarStyle::DoubleQuoted { .. }
    ) {
        let source = input.get(range.clone())?;
        let quote = match style {
            ScalarStyle::SingleQuoted { .. } => '\'',
            ScalarStyle::DoubleQuoted { .. } => '"',
            _ => unreachable!(),
        };
        if !source.starts_with(quote) || !source.ends_with(quote) || source.len() < 2 {
            return None;
        }
        range.start = range.start.saturating_add(quote.len_utf8());
        range.end = range.end.saturating_sub(quote.len_utf8());
    }
    input.get(range.clone()).map(|_| range)
}

fn yaml_arena_budget_error() -> String {
    "YAML arena exceeds the safe allocation budget".to_owned()
}

fn charge_yaml_arena(remaining: &mut usize, bytes: usize) -> Result<(), String> {
    *remaining = remaining
        .checked_sub(bytes)
        .ok_or_else(yaml_arena_budget_error)?;
    Ok(())
}

/// Charges for hash buckets and control bytes, including the minimum table for one entry.
fn yaml_hash_entry_bytes<T>() -> usize {
    4 * size_of::<T>() + 32
}

/// Prepays the owned payload and any requested vector growth before allocating either.
fn reserve_yaml_slot<T>(remaining: &mut usize, slots: &mut Vec<T>, payload: usize) -> Option<()> {
    let after_payload = remaining.checked_sub(payload)?;
    if slots.len() < slots.capacity() {
        *remaining = after_payload;
        return Some(());
    }
    let slot_bytes = size_of::<T>();
    let growth = slots
        .len()
        .max(4)
        .min(after_payload.checked_div(slot_bytes)?);
    if growth == 0 {
        return None;
    }
    *remaining = after_payload - growth * slot_bytes;
    slots.try_reserve_exact(growth).ok()
}

fn reserve_yaml_arena_slot<T>(
    remaining: &mut usize,
    slots: &mut Vec<T>,
    payload: usize,
) -> Result<(), String> {
    reserve_yaml_slot(remaining, slots, payload).ok_or_else(yaml_arena_budget_error)
}

struct YamlValueBuilder {
    stack: Vec<Frame>,
    arena: Vec<YamlNode>,
    root: Option<NodeId>,
    anchors: HashMap<usize, NodeId>,
    max_nesting_depth: usize,
    materialization_budget: usize,
    reject_anchors: bool,
    remaining_arena_bytes: usize,
    grid_root_scope: GridYamlScope,
    grid_key_spans: HashMap<NodeId, Vec<(usize, Range<usize>)>>,
    grid_nonfinite_scalars: HashMap<NodeId, YamlNonfiniteNumber>,
    #[cfg(feature = "yaml-editor")]
    capture_keys: bool,
    #[cfg(feature = "yaml-editor")]
    key_evidence: Vec<YamlConfigKeyEvidence>,
    #[cfg(feature = "yaml-editor")]
    remaining_key_evidence_bytes: usize,
    #[cfg(feature = "yaml-editor")]
    rewrite_safe: bool,
    #[cfg(feature = "yaml-editor")]
    frontmatter_appendable: bool,
    #[cfg(feature = "yaml-editor")]
    frontmatter_block_root: bool,
    #[cfg(feature = "yaml-editor")]
    frontmatter_config_key: Option<&'static str>,
    #[cfg(feature = "yaml-editor")]
    config_slot: Option<ConfigSlot>,
}

impl YamlValueBuilder {
    fn new(
        input: &str,
        max_nesting_depth: usize,
        materialization_budget: usize,
        reject_anchors: bool,
        grid_root_scope: GridYamlScope,
        #[cfg(feature = "yaml-editor")] capture_keys: bool,
    ) -> Self {
        let input_budget = default_materialization_budget(input);
        let arena_budget = materialization_budget.min(input_budget);
        let frame_depth = input
            .len()
            .min(max_nesting_depth)
            .min(MAX_DIAGRAM_NESTING_DEPTH);
        let frame_bytes = size_of::<Frame>() * frame_depth;
        Self {
            stack: Vec::new(),
            arena: Vec::new(),
            root: None,
            anchors: HashMap::new(),
            max_nesting_depth,
            materialization_budget,
            reject_anchors,
            remaining_arena_bytes: arena_budget.saturating_mul(2).saturating_add(frame_bytes),
            grid_root_scope,
            grid_key_spans: HashMap::new(),
            grid_nonfinite_scalars: HashMap::new(),
            #[cfg(feature = "yaml-editor")]
            capture_keys,
            #[cfg(feature = "yaml-editor")]
            key_evidence: Vec::new(),
            #[cfg(feature = "yaml-editor")]
            remaining_key_evidence_bytes: input_budget,
            #[cfg(feature = "yaml-editor")]
            rewrite_safe: true,
            #[cfg(feature = "yaml-editor")]
            frontmatter_appendable: false,
            #[cfg(feature = "yaml-editor")]
            frontmatter_block_root: false,
            #[cfg(feature = "yaml-editor")]
            frontmatter_config_key: None,
            #[cfg(feature = "yaml-editor")]
            config_slot: None,
        }
    }

    fn on_event(&mut self, input: &str, event: Event<'_>, span: Span) -> Result<(), String> {
        #[cfg(feature = "yaml-editor")]
        if let Some(slot) = &mut self.config_slot {
            slot.observe(&event, span, self.stack.len() > 1);
        }
        match event {
            Event::StreamStart { .. } | Event::StreamEnd { .. } | Event::DocumentStart { .. } => {
                Ok(())
            }
            Event::DocumentEnd { .. } => {
                #[cfg(feature = "yaml-editor")]
                if self.frontmatter_appendable && !span.is_empty() {
                    self.frontmatter_appendable = false;
                }
                Ok(())
            }
            #[cfg(feature = "yaml-editor")]
            Event::Comment { .. } => {
                self.rewrite_safe = false;
                Ok(())
            }
            Event::Alias { anchor_id, .. } => {
                if self.reject_anchors {
                    return Err("YAML aliases are not supported in this context".to_string());
                }
                #[cfg(feature = "yaml-editor")]
                {
                    self.rewrite_safe = false;
                }
                let role = self.reserve_role()?;
                let node = self
                    .anchors
                    .get(&anchor_id)
                    .copied()
                    .ok_or_else(|| "unsupported forward YAML alias".to_string())?;
                self.complete_node(node, role, 0, None, true)
            }
            Event::Scalar {
                value: raw,
                style,
                anchor_id,
                tag,
                ..
            } => {
                if self.reject_anchors && anchor_id != 0 {
                    return Err("YAML anchors are not supported in this context".to_string());
                }
                #[cfg(feature = "yaml-editor")]
                if self.frontmatter_appendable
                    && matches!(
                        style,
                        ScalarStyle::Literal { .. } | ScalarStyle::Folded { .. }
                    )
                    && span.end.byte_offset() == Some(input.len())
                {
                    self.frontmatter_appendable = false;
                }
                #[cfg(feature = "yaml-editor")]
                if anchor_id != 0
                    || tag.is_some()
                    || matches!(
                        style,
                        ScalarStyle::Literal { .. } | ScalarStyle::Folded { .. }
                    )
                {
                    self.rewrite_safe = false;
                }
                let role = self.reserve_role()?;
                let raw = raw.as_ref();
                let tag = tag.as_deref();
                #[cfg(feature = "yaml-editor")]
                if self.frontmatter_block_root
                    && self.stack.len() == 1
                    && matches!(role, Role::MappingKey)
                    && self.frontmatter_config_key == Some(raw)
                    && anchor_id == 0
                    && tag.is_none()
                {
                    self.config_slot = ConfigSlot::after_key(input, span, style, raw);
                }
                let nonfinite = if !matches!(self.grid_root_scope, GridYamlScope::Ignore) {
                    yaml_nonfinite_number(raw).filter(|_| match tag {
                        None => matches!(style, ScalarStyle::Plain { .. }),
                        Some(tag) => tag.core_suffix() == Some("float"),
                    })
                } else {
                    None
                };
                let value = if nonfinite.is_some()
                    && matches!(self.grid_scope_for_role(&role), GridYamlScope::Coordinate)
                {
                    yaml_string_value(raw, &mut self.remaining_arena_bytes)?
                } else {
                    scalar_to_value(raw, style, tag, &mut self.remaining_arena_bytes)?
                };
                let number_bytes = if value.is_number() {
                    YAML_NUMBER_TEXT_BYTES
                } else {
                    0
                };
                reserve_yaml_arena_slot(
                    &mut self.remaining_arena_bytes,
                    &mut self.arena,
                    number_bytes,
                )?;
                let grid_key_span = if matches!(role, Role::MappingKey)
                    && self
                        .stack
                        .last()
                        .is_some_and(|frame| frame.grid_scope.captures_key(raw))
                {
                    yaml_key_span(input, span, style)
                } else {
                    None
                };
                #[cfg(feature = "yaml-editor")]
                let key_source = self.capture_keys.then(|| YamlKeySource {
                    span: yaml_key_span(input, span, style),
                    rewrite_safe: yaml_key_span_is_rewrite_safe(input, span, style, raw),
                });
                let node = self.push_node(YamlNode::Scalar {
                    value,
                    #[cfg(feature = "yaml-editor")]
                    key_source,
                });
                if let Some(number) = nonfinite {
                    charge_yaml_arena(
                        &mut self.remaining_arena_bytes,
                        yaml_hash_entry_bytes::<(NodeId, YamlNonfiniteNumber)>(),
                    )?;
                    self.grid_nonfinite_scalars.insert(node, number);
                }
                self.complete_node(node, role, anchor_id, grid_key_span, false)
            }
            Event::SequenceStart {
                anchor_id,
                tag: _tag,
                ..
            } => {
                if self.reject_anchors && anchor_id != 0 {
                    return Err("YAML anchors are not supported in this context".to_string());
                }
                #[cfg(feature = "yaml-editor")]
                if anchor_id != 0 || _tag.is_some() {
                    self.rewrite_safe = false;
                }
                let role = self.reserve_role()?;
                let grid_scope = self.grid_scope_for_role(&role);
                #[cfg(feature = "yaml-editor")]
                let path = self.path_for_role(&role);
                self.push_frame(Frame {
                    container: Container::Sequence(Vec::new()),
                    role,
                    anchor_id,
                    grid_scope,
                    grid_key_spans: Vec::new(),
                    #[cfg(feature = "yaml-editor")]
                    path,
                })
            }
            Event::MappingStart {
                style: _style,
                anchor_id,
                tag: _tag,
                ..
            } => {
                if self.reject_anchors && anchor_id != 0 {
                    return Err("YAML anchors are not supported in this context".to_string());
                }
                #[cfg(feature = "yaml-editor")]
                if anchor_id != 0 || _tag.is_some() {
                    self.rewrite_safe = false;
                }
                let role = self.reserve_role()?;
                let grid_scope = self.grid_scope_for_role(&role);
                #[cfg(feature = "yaml-editor")]
                if matches!(role, Role::Root) {
                    let block_root = _style == StructureStyle::Block && span.start.col() == 0;
                    self.frontmatter_block_root = block_root && anchor_id == 0 && _tag.is_none();
                    self.frontmatter_appendable &= block_root;
                }
                #[cfg(feature = "yaml-editor")]
                let path = self.path_for_role(&role);
                self.push_frame(Frame {
                    container: Container::Mapping {
                        entries: Vec::new(),
                        keys: MappingKeys::Linear,
                        pending_key: None,
                    },
                    role,
                    anchor_id,
                    grid_scope,
                    grid_key_spans: Vec::new(),
                    #[cfg(feature = "yaml-editor")]
                    path,
                })
            }
            end_event @ (Event::SequenceEnd { .. } | Event::MappingEnd { .. }) => {
                let frame = self
                    .stack
                    .pop()
                    .ok_or_else(|| "unexpected YAML collection end".to_string())?;
                let node = match (end_event, frame.container) {
                    (Event::SequenceEnd { .. }, Container::Sequence(items)) => {
                        YamlNode::Sequence(items)
                    }
                    (
                        Event::MappingEnd { .. },
                        Container::Mapping {
                            entries,
                            keys: _,
                            pending_key: _,
                        },
                    ) => YamlNode::Mapping(entries),
                    (Event::SequenceEnd { .. }, _) | (Event::MappingEnd { .. }, _) => {
                        return Err("mismatched YAML collection end".to_string());
                    }
                    _ => unreachable!(),
                };
                reserve_yaml_arena_slot(&mut self.remaining_arena_bytes, &mut self.arena, 0)?;
                let node = self.push_node(node);
                if !frame.grid_key_spans.is_empty() {
                    charge_yaml_arena(
                        &mut self.remaining_arena_bytes,
                        yaml_hash_entry_bytes::<(NodeId, Vec<(usize, Range<usize>)>)>(),
                    )?;
                    self.grid_key_spans.insert(node, frame.grid_key_spans);
                }
                self.complete_node(node, frame.role, frame.anchor_id, None, false)
            }
            _ => Err("unsupported YAML parser event".to_string()),
        }
    }

    fn push_node(&mut self, node: YamlNode) -> NodeId {
        let id = NodeId(self.arena.len());
        self.arena.push(node);
        id
    }

    fn push_frame(&mut self, frame: Frame) -> Result<(), String> {
        if self.stack.len() >= self.max_nesting_depth {
            return Err(format!(
                "config nesting exceeds {} levels",
                self.max_nesting_depth
            ));
        }
        reserve_yaml_arena_slot(&mut self.remaining_arena_bytes, &mut self.stack, 0)?;
        self.stack.push(frame);
        Ok(())
    }

    fn reserve_role(&mut self) -> Result<Role, String> {
        let Some(parent) = self.stack.last_mut() else {
            if self.root.is_some() {
                return Err("multiple YAML documents are not supported".to_string());
            }
            return Ok(Role::Root);
        };

        match &mut parent.container {
            Container::Sequence(_) => Ok(Role::SequenceItem),
            Container::Mapping { pending_key, .. } => match pending_key.take() {
                Some(key) => Ok(Role::MappingValue(key)),
                None => Ok(Role::MappingKey),
            },
        }
    }

    fn complete_node(
        &mut self,
        node: NodeId,
        role: Role,
        anchor_id: usize,
        grid_key_span: Option<Range<usize>>,
        from_alias: bool,
    ) -> Result<(), String> {
        if anchor_id != 0 {
            if self.reject_anchors {
                return Err("YAML anchors are not supported in this context".to_string());
            }
            charge_yaml_arena(
                &mut self.remaining_arena_bytes,
                yaml_hash_entry_bytes::<(usize, NodeId)>(),
            )?;
            self.anchors.insert(anchor_id, node);
        }

        match role {
            Role::Root => {
                self.root = Some(node);
                Ok(())
            }
            Role::SequenceItem => {
                let Some(Frame {
                    container: Container::Sequence(items),
                    ..
                }) = self.stack.last_mut()
                else {
                    return Err("YAML sequence item had no parent sequence".to_string());
                };
                reserve_yaml_arena_slot(&mut self.remaining_arena_bytes, items, 0)?;
                items.push(node);
                Ok(())
            }
            Role::MappingKey => {
                let move_unanchored_key = !from_alias && anchor_id == 0;
                #[cfg(feature = "yaml-editor")]
                let mut key = node_to_mapping_key(
                    &mut self.arena[node.0],
                    move_unanchored_key,
                    &mut self.remaining_arena_bytes,
                )?;
                #[cfg(not(feature = "yaml-editor"))]
                let key = node_to_mapping_key(
                    &mut self.arena[node.0],
                    move_unanchored_key,
                    &mut self.remaining_arena_bytes,
                )?;
                #[cfg(feature = "yaml-editor")]
                self.record_mapping_key_evidence(&mut key, !from_alias);
                let Some(Frame {
                    container:
                        Container::Mapping {
                            entries,
                            pending_key,
                            ..
                        },
                    grid_key_spans,
                    ..
                }) = self.stack.last_mut()
                else {
                    return Err("YAML mapping key had no parent mapping".to_string());
                };
                if let Some(span) = grid_key_span
                    && matches!(key, MappingKey::String { .. })
                {
                    reserve_yaml_arena_slot(&mut self.remaining_arena_bytes, grid_key_spans, 0)?;
                    grid_key_spans.push((entries.len(), span));
                }
                *pending_key = Some(key);
                Ok(())
            }
            Role::MappingValue(key) => {
                #[cfg(feature = "yaml-editor")]
                if self.stack.len() == 1
                    && let Some(slot) = &mut self.config_slot
                    && matches!(&key, MappingKey::String { name, .. } if self.frontmatter_config_key == Some(name))
                {
                    slot.finish();
                }
                let Some(Frame {
                    container: Container::Mapping { entries, keys, .. },
                    ..
                }) = self.stack.last_mut()
                else {
                    return Err("YAML mapping value had no parent mapping".to_string());
                };
                match key {
                    MappingKey::String { name, .. } => {
                        let is_duplicate = match keys {
                            MappingKeys::Linear => {
                                entries.iter().any(|(existing, _)| existing == &name)
                            }
                            MappingKeys::Hashed(seen) => seen.contains(&name),
                        };
                        if is_duplicate {
                            return Err("duplicated mapping key".to_owned());
                        }
                        match keys {
                            MappingKeys::Linear if entries.len() < SMALL_MAPPING_LINEAR_LIMIT => {
                                reserve_yaml_arena_slot(
                                    &mut self.remaining_arena_bytes,
                                    entries,
                                    0,
                                )?;
                            }
                            MappingKeys::Linear => {
                                let mut hash_charge =
                                    yaml_hash_entry_bytes::<String>().saturating_add(name.len());
                                for (existing, _) in entries.iter() {
                                    hash_charge = hash_charge
                                        .saturating_add(yaml_hash_entry_bytes::<String>())
                                        .saturating_add(existing.len());
                                }
                                reserve_yaml_arena_slot(
                                    &mut self.remaining_arena_bytes,
                                    entries,
                                    hash_charge,
                                )?;
                                let mut seen = HashSet::with_capacity(entries.len() + 1);
                                for (existing, _) in entries.iter() {
                                    seen.insert(existing.clone());
                                }
                                seen.insert(name.clone());
                                *keys = MappingKeys::Hashed(seen);
                            }
                            MappingKeys::Hashed(seen) => {
                                reserve_yaml_arena_slot(
                                    &mut self.remaining_arena_bytes,
                                    entries,
                                    yaml_hash_entry_bytes::<String>().saturating_add(name.len()),
                                )?;
                                seen.insert(name.clone());
                            }
                        }
                        entries.push((name, node));
                    }
                    MappingKey::Ignored => {}
                }
                Ok(())
            }
        }
    }

    fn needs_arena_after_materialize_controlled(
        &self,
        capture: &Capture<'_>,
        control: &OperationControl,
    ) -> OperationControlResult<bool> {
        if !self.anchors.is_empty() || !self.stack.is_empty() {
            return Ok(true);
        }
        #[cfg(all(test, feature = "yaml-editor"))]
        if capture.ordered_document.is_some() {
            return Ok(true);
        }
        #[cfg(feature = "yaml-editor")]
        if capture.insert_order.is_some() {
            return Ok(true);
        }
        if capture.root_key_order.is_some() {
            return Ok(true);
        }
        if capture.inline_grid_nonfinite.is_some() && !self.grid_nonfinite_scalars.is_empty() {
            return Ok(true);
        }
        let Some(root) = self.root else {
            return Ok(false);
        };
        if !matches!(self.arena[root.0], YamlNode::Mapping(_)) {
            return Ok(false);
        }
        if self.has_collection_text_targets_controlled(capture.collection_text_keys, control)? {
            return Ok(true);
        }
        if capture.grid_placements && self.has_grid_placements_path_controlled(control)? {
            return Ok(true);
        }
        Ok(false)
    }

    fn has_collection_text_targets_controlled(
        &self,
        allowed_keys: &[&'static str],
        control: &OperationControl,
    ) -> OperationControlResult<bool> {
        if allowed_keys.is_empty() {
            return Ok(false);
        }
        let Some(YamlNode::Mapping(entries)) = self.root.map(|root| &self.arena[root.0]) else {
            return Ok(false);
        };
        for (index, (key, node)) in entries.iter().enumerate() {
            if index.is_multiple_of(64) {
                control.checkpoint()?;
            }
            if matches!(
                self.arena[node.0],
                YamlNode::Sequence(_) | YamlNode::Mapping(_)
            ) {
                for (key_index, &allowed) in allowed_keys.iter().enumerate() {
                    if key_index != 0 && key_index.is_multiple_of(64) {
                        control.checkpoint()?;
                    }
                    if allowed == key.as_str() {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    fn finish_controlled(
        &mut self,
        take_values: bool,
        spent_bytes: Option<&mut usize>,
        control: &OperationControl,
    ) -> OperationControlResult<Result<Value, String>> {
        if !self.stack.is_empty() {
            if let Some(spent) = spent_bytes {
                *spent = self.materialization_budget;
            }
            return Ok(Err("incomplete YAML document".to_string()));
        }

        let Some(root) = self.root else {
            return Ok(Ok(Value::Null));
        };
        materialize_yaml_controlled(
            &mut self.arena,
            root,
            self.max_nesting_depth,
            self.materialization_budget,
            take_values && self.anchors.is_empty(),
            spent_bytes,
            control,
        )
    }

    fn mapping_entries(&self, node: NodeId) -> &[(String, NodeId)] {
        match &self.arena[node.0] {
            YamlNode::Mapping(entries) => entries,
            _ => &[],
        }
    }

    fn mapping_member(
        &self,
        node: NodeId,
        key: &str,
        control: &OperationControl,
    ) -> OperationControlResult<Option<(usize, NodeId)>> {
        for (index, (name, child)) in self.mapping_entries(node).iter().enumerate() {
            if index.is_multiple_of(64) {
                control.checkpoint()?;
            }
            if name == key {
                return Ok(Some((index, *child)));
            }
        }
        Ok(None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct NodeId(usize);

enum YamlNode {
    Scalar {
        value: Value,
        #[cfg(feature = "yaml-editor")]
        key_source: Option<YamlKeySource>,
    },
    Sequence(Vec<NodeId>),
    Mapping(Vec<(String, NodeId)>),
}

struct Frame {
    container: Container,
    role: Role,
    anchor_id: usize,
    grid_scope: GridYamlScope,
    grid_key_spans: Vec<(usize, Range<usize>)>,
    #[cfg(feature = "yaml-editor")]
    path: Option<SourceConfigPath>,
}

enum MappingKeys {
    Linear,
    Hashed(HashSet<String>),
}

enum Container {
    Sequence(Vec<NodeId>),
    Mapping {
        entries: Vec<(String, NodeId)>,
        keys: MappingKeys,
        pending_key: Option<MappingKey>,
    },
}

enum Role {
    Root,
    SequenceItem,
    MappingKey,
    MappingValue(MappingKey),
}

enum MappingKey {
    String {
        name: String,
        #[cfg(feature = "yaml-editor")]
        span: Option<Range<usize>>,
        #[cfg(feature = "yaml-editor")]
        rewrite_safe: bool,
        #[cfg(feature = "yaml-editor")]
        path: Option<SourceConfigPath>,
    },
    Ignored,
}

fn node_to_mapping_key(
    node: &mut YamlNode,
    move_unanchored_key: bool,
    remaining: &mut usize,
) -> Result<MappingKey, String> {
    let YamlNode::Scalar {
        value,
        #[cfg(feature = "yaml-editor")]
        key_source,
    } = node
    else {
        return Ok(MappingKey::Ignored);
    };
    #[cfg(feature = "yaml-editor")]
    let rewrite_safe = matches!(value, Value::String(_))
        && key_source.as_ref().is_none_or(|source| source.rewrite_safe);
    #[cfg(feature = "yaml-editor")]
    let span = key_source.as_ref().and_then(|source| source.span.clone());
    let name = match value {
        Value::String(key) if move_unanchored_key => std::mem::take(key),
        Value::String(key) => {
            charge_yaml_arena(remaining, key.len())?;
            key.clone()
        }
        Value::Number(key) => {
            charge_yaml_arena(remaining, YAML_NUMBER_TEXT_BYTES)?;
            key.to_string()
        }
        other => {
            let key = match other {
                Value::Bool(true) => "true",
                Value::Bool(false) => "false",
                Value::Null => "null",
                _ => return Ok(MappingKey::Ignored),
            };
            charge_yaml_arena(remaining, key.len())?;
            key.to_owned()
        }
    };
    Ok(MappingKey::String {
        name,
        #[cfg(feature = "yaml-editor")]
        span,
        #[cfg(feature = "yaml-editor")]
        rewrite_safe,
        #[cfg(feature = "yaml-editor")]
        path: None,
    })
}

enum MaterializeTask {
    Visit { node: NodeId, depth: usize },
    CompleteSequence { len: usize },
    CompleteMapping { node: NodeId, len: usize },
}

fn materialize_yaml_controlled(
    arena: &mut [YamlNode],
    root: NodeId,
    max_nesting_depth: usize,
    materialization_budget: usize,
    take_values: bool,
    mut spent_bytes: Option<&mut usize>,
    control: &OperationControl,
) -> OperationControlResult<Result<Value, String>> {
    control.checkpoint()?;
    let mut tasks = vec![MaterializeTask::Visit {
        node: root,
        depth: 0,
    }];
    let mut values = Vec::new();
    let mut materialized_bytes = 0usize;
    let mut visited = 0usize;

    while let Some(task) = tasks.pop() {
        if visited.is_multiple_of(64)
            && let Err(cancelled) = control.checkpoint()
        {
            drop_materialized_values(values);
            return Err(cancelled);
        }
        visited = visited.saturating_add(1);
        match task {
            MaterializeTask::Visit { node, depth } => {
                if depth > max_nesting_depth {
                    if let Some(spent) = spent_bytes.as_deref_mut() {
                        *spent = materialized_bytes;
                    }
                    drop_materialized_values(values);
                    return Ok(Err(format!(
                        "config nesting exceeds {max_nesting_depth} levels after resolving YAML aliases"
                    )));
                }

                let yaml_node = &mut arena[node.0];
                materialized_bytes =
                    materialized_bytes.saturating_add(yaml_node_materialized_cost(yaml_node));
                if materialized_bytes > materialization_budget {
                    if let Some(spent) = spent_bytes.as_deref_mut() {
                        *spent = materialized_bytes;
                    }
                    drop_materialized_values(values);
                    return Ok(Err(
                        "YAML aliases expand beyond the safe materialization budget".to_string(),
                    ));
                }

                match yaml_node {
                    YamlNode::Scalar { value, .. } => {
                        let materialized = if take_values {
                            std::mem::take(value)
                        } else {
                            clone_value_nonrecursive(value)
                        };
                        values.push(materialized);
                    }
                    YamlNode::Sequence(items) => {
                        tasks.push(MaterializeTask::CompleteSequence { len: items.len() });
                        for (index, child) in items.iter().rev().enumerate() {
                            if index % 64 == 0
                                && let Err(cancelled) = control.checkpoint()
                            {
                                drop_materialized_values(values);
                                return Err(cancelled);
                            }
                            tasks.push(MaterializeTask::Visit {
                                node: *child,
                                depth: depth.saturating_add(1),
                            });
                        }
                    }
                    YamlNode::Mapping(entries) => {
                        tasks.push(MaterializeTask::CompleteMapping {
                            node,
                            len: entries.len(),
                        });
                        for (index, (_, child)) in entries.iter().rev().enumerate() {
                            if index % 64 == 0
                                && let Err(cancelled) = control.checkpoint()
                            {
                                drop_materialized_values(values);
                                return Err(cancelled);
                            }
                            tasks.push(MaterializeTask::Visit {
                                node: *child,
                                depth: depth.saturating_add(1),
                            });
                        }
                    }
                }
            }
            MaterializeTask::CompleteSequence { len } => {
                let start = values.len().saturating_sub(len);
                let items = values.split_off(start);
                values.push(Value::Array(items));
            }
            MaterializeTask::CompleteMapping { node, len } => {
                let start = values.len().saturating_sub(len);
                let children = values.split_off(start);
                let YamlNode::Mapping(entries) = &mut arena[node.0] else {
                    drop_materialized_values(values);
                    drop_materialized_values(children);
                    return Ok(Err("invalid YAML materialization state".to_string()));
                };
                let mut map = Map::with_capacity(len);
                let mut children = children.into_iter();
                for (index, (key, _)) in entries.iter_mut().enumerate() {
                    if index % 64 == 0
                        && let Err(cancelled) = control.checkpoint()
                    {
                        drop_materialized_values(values);
                        drop_materialized_values(children.collect());
                        drop_value_nonrecursive(Value::Object(map));
                        return Err(cancelled);
                    }
                    let Some(value) = children.next() else {
                        drop_materialized_values(values);
                        drop_materialized_values(children.collect());
                        drop_value_nonrecursive(Value::Object(map));
                        return Ok(Err("invalid YAML materialization state".to_string()));
                    };
                    let owned_key = if take_values {
                        std::mem::take(key)
                    } else {
                        key.clone()
                    };
                    map.insert(owned_key, value);
                }
                values.push(Value::Object(map));
            }
        }
    }

    if values.len() != 1 {
        drop_materialized_values(values);
        return Ok(Err("invalid YAML materialization state".to_string()));
    }
    if let Err(cancelled) = control.checkpoint() {
        drop_materialized_values(values);
        return Err(cancelled);
    }
    if let Some(spent) = spent_bytes {
        *spent = materialized_bytes;
    }
    Ok(Ok(values.pop().unwrap_or(Value::Null)))
}

fn yaml_node_materialized_cost(node: &YamlNode) -> usize {
    match node {
        YamlNode::Scalar {
            value: Value::String(value),
            ..
        } => JSON_VALUE_CHARGE_BYTES.saturating_add(value.len()),
        YamlNode::Scalar {
            value:
                Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_),
            ..
        } => JSON_VALUE_CHARGE_BYTES,
        YamlNode::Sequence(items) => JSON_VALUE_CHARGE_BYTES
            .saturating_add(size_of::<Vec<Value>>())
            .saturating_add(items.len().saturating_mul(JSON_VALUE_CHARGE_BYTES)),
        YamlNode::Mapping(entries) => entries.iter().fold(
            (2 * JSON_VALUE_CHARGE_BYTES)
                .saturating_add(entries.len().saturating_mul(JSON_OBJECT_ENTRY_CHARGE_BYTES)),
            |total, (key, _)| total.saturating_add(key.len()),
        ),
    }
}

fn drop_materialized_values(values: Vec<Value>) {
    for value in values {
        drop_value_nonrecursive(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::OperationCancelled;
    use serde_json::json;

    #[test]
    fn yaml_json_schema_preserves_numeric_lookalikes() {
        let input = concat!(
            "title: __0__\n",
            "values: [_1, 0_x_10, 1_000, 1.2_3, 0B10, 0O10, 0X10, 0b10, 0o10, -0x10, 0123, 1.2e3]\n",
            "fractions: [.5, -.5, +.5, -0.5]\n",
            "tagged: [! 12, ! true, ! null]\n",
        );
        assert_eq!(
            parse_yaml_value(input, 16).unwrap(),
            json!({
                "title": "__0__",
                "values": ["_1", "0_x_10", "1_000", "1.2_3", "0B10", "0O10", "0X10", 2, 8, -16, 123, 1200.0],
                "fractions": [0.5, "-.5", "+.5", -0.5],
                "tagged": ["12", "true", "null"]
            })
        );
        for input in [
            "value: !!int 1_000",
            "value: !!float 1.2_3",
            "value: !!float -.5",
        ] {
            assert!(parse_yaml_value(input, 16).is_err(), "{input}");
        }
    }

    #[test]
    fn inline_shape_data_uses_the_canonical_yaml_parser() {
        let value = parse_mermaid_inline_yaml_controlled(
            r#"shape: rounded, label: "End", flag: true"#,
            &OperationControl::new(),
        )
        .expect("active parse control")
        .expect("valid Mermaid inline shape data");
        assert_eq!(
            value,
            json!({"shape": "rounded", "label": "End", "flag": true})
        );
    }

    #[test]
    fn controlled_inline_shape_data_propagates_cancellation() {
        let control = OperationControl::new();
        control.cancel();

        assert!(matches!(
            parse_mermaid_inline_yaml_controlled("shape: rounded", &control),
            Err(OperationCancelled { .. })
        ));
    }

    #[test]
    fn inline_collection_text_preserves_authored_keys_through_aliases() {
        let input = "details: &details {z: 1, __proto__: 2, constructor: 3, prototype: 4, a: 5}\n\
                     ticket: *details";
        let (value, collection_text) = parse_mermaid_inline_yaml_with_collection_text_controlled(
            input,
            &["ticket"],
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(value["ticket"], value["details"]);
        assert_eq!(value["ticket"]["__proto__"], 2);
        assert_eq!(value["ticket"]["constructor"], 3);
        assert_eq!(value["ticket"]["prototype"], 4);
        assert_eq!(
            collection_text,
            YamlCollectionText::from([(
                "ticket",
                r#"{"z":1,"__proto__":2,"constructor":3,"prototype":4,"a":5}"#.to_owned(),
            )])
        );
    }

    #[test]
    fn shared_inline_yaml_budget_caps_distinct_alias_expanding_nodes() {
        let control = OperationControl::new();
        let mut budget = YamlInlineBudget::new(64 * 1024, false);
        let mut rejected = 0usize;
        for index in 0..500 {
            let input = format!(
                "id: {index}\n\
                 a: &a [\"xxxxxxxxxxxxxxxx\", \"yyyyyyyyyyyyyyyy\", \"zzzzzzzzzzzzzzzz\", \"wwwwwwwwwwwwwwww\"]\n\
                 b: &b [*a, *a, *a, *a]\n\
                 c: &c [*b, *b, *b, *b]\n\
                 d: [*c, *c]"
            );
            let parsed = parse_mermaid_inline_yaml_with_budget_controlled(
                &input,
                None,
                None,
                &mut budget,
                &control,
            )
            .expect("active control");
            if parsed.is_err() {
                rejected += 1;
            }
        }
        assert!(
            rejected > 450,
            "expected shared budget to reject most of 500 alias-expanding nodes, rejected={rejected}"
        );
        assert!(budget.remaining_bytes < 16 * 1024);
    }

    #[test]
    fn inline_yaml_budget_rejects_anchors_and_aliases_when_configured() {
        let control = OperationControl::new();
        for input in [
            "a: &anchor 1",
            "a: &anchor [1, 2]",
            "a: &anchor { k: v }",
            "a: *missing",
        ] {
            let mut budget = YamlInlineBudget::new(64 * 1024, true);
            let result = parse_mermaid_inline_yaml_with_budget_controlled(
                input,
                None,
                None,
                &mut budget,
                &control,
            )
            .expect("active control");
            assert!(result.is_err(), "expected anchor rejection for {input}");
        }
    }

    #[test]
    fn collection_text_shares_one_projection_budget() {
        let input = format!(
            "title: &lines [\"{}\"]\ndisplayMode: *lines\n",
            "\\n".repeat(1024)
        );
        let control = OperationControl::new();
        let parse = |keys| {
            parse_yaml_controlled(
                &input,
                YAML_PARSER_MAX_INPUT_BYTES,
                16,
                3072,
                Capture {
                    collection_text_keys: keys,
                    ..Capture::default()
                },
                &control,
            )
            .unwrap()
        };
        let single = parse(&["title"]);
        assert!(single.value.is_ok());
        assert_eq!(single.collection_text["title"].len(), 2052);

        let both = parse(&["title", "displayMode"]);
        assert!(matches!(both.value, Err(message) if message.contains("safe projection budget")));
        assert!(both.collection_text.is_empty());
    }

    #[test]
    fn controlled_yaml_parse_stops_before_consuming_events() {
        let control = OperationControl::new();
        control.cancel();

        let result = parse_yaml_value_controlled("value: 1\n", 16, &control);

        assert!(matches!(result, Err(OperationCancelled { .. })));
    }

    #[test]
    fn yaml_arena_precharges_scalar_storage_independently_of_json() {
        let input = "'label'";
        let control = OperationControl::new();
        let bytes = size_of::<YamlNode>() + "label".len();
        let json_bytes = JSON_VALUE_CHARGE_BYTES + "label".len();
        let mut builder = Capture::default().value_builder(input, 16, json_bytes);
        builder.remaining_arena_bytes = bytes - 1;
        assert!(matches!(
            scan_yaml_events_controlled(input, &mut builder, &control).unwrap(),
            Err(YamlEventScanError::Value(message)) if message.contains("safe allocation budget")
        ));
        assert_eq!(builder.arena.capacity(), 0);

        builder.remaining_arena_bytes = bytes;
        assert!(
            scan_yaml_events_controlled(input, &mut builder, &control)
                .unwrap()
                .is_ok()
        );
        assert_eq!(builder.remaining_arena_bytes, 0);
        assert_eq!(
            builder.finish_controlled(true, None, &control).unwrap(),
            Ok(json!("label"))
        );
    }

    #[test]
    fn yaml_arena_keeps_an_explicit_scalar_diagnostic() {
        let input = "!!bool invalid";
        let control = OperationControl::new();
        let mut builder = Capture::default().value_builder(input, 16, 0);
        builder.remaining_arena_bytes = 0;
        assert!(matches!(
            scan_yaml_events_controlled(input, &mut builder, &control).unwrap(),
            Err(YamlEventScanError::Value(message)) if message.contains("invalid YAML bool scalar")
        ));
    }

    #[test]
    fn root_key_order_keeps_authored_sequence_in_the_value_parse() {
        let control = OperationControl::new();
        let (value, order) = parse_mermaid_inline_yaml_with_root_order_controlled(
            "z: &items [first, second]\n'b': *items\na: 3",
            &control,
        )
        .unwrap()
        .unwrap();
        assert_eq!(order, ["z", "b", "a"]);
        assert_eq!(
            value,
            json!({"z": ["first", "second"], "b": ["first", "second"], "a": 3})
        );
    }

    #[test]
    fn parses_nested_yaml_without_recursion() {
        let value = parse_yaml_value(
            r#"
# Configuration metadata.
config:
  theme: base # Inline comment.
  flowchart:
    htmlLabels: true
  values: [1, 0x10, false, null]
"#,
            16,
        )
        .expect("yaml parses");

        assert_eq!(
            value,
            json!({
                "config": {
                    "theme": "base",
                    "flowchart": {
                        "htmlLabels": true
                    },
                    "values": [1, 16, false, null]
                }
            })
        );
    }

    #[test]
    fn folds_minimally_indented_quoted_scalar_continuations() {
        for input in ["title: \"one\n two\"", "title: 'one\n two'"] {
            let value = parse_yaml_value(input, 16).expect("quoted continuation parses");

            assert_eq!(value, json!({ "title": "one two" }));
        }
    }

    #[test]
    fn literal_scalar_chomping_ignores_indentation_only_line_at_eof() {
        for (indicator, expected) in [("|", "a\n"), ("|-", "a"), ("|+", "a\n")] {
            let input = format!("title: {indicator}\n  a\n  ");
            let value = parse_yaml_value(&input, 16).expect("literal scalar parses");

            assert_eq!(value, json!({ "title": expected }), "{indicator}");
        }
    }

    #[test]
    fn ignores_complex_mapping_keys() {
        let value = parse_yaml_value(
            r#"
? [non, string, key]
: ignored
plain: retained
"#,
            16,
        )
        .expect("yaml parses");

        assert_eq!(value, json!({ "plain": "retained" }));
    }

    #[test]
    fn aliases_share_parser_storage_but_materialize_independent_json_values() {
        let value = parse_yaml_value(
            r#"
base: &base
  theme: forest
  flowchart:
    htmlLabels: true
first: *base
second: *base
"#,
            16,
        )
        .expect("yaml aliases parse");

        assert_eq!(value["first"], value["base"]);
        assert_eq!(value["second"], value["base"]);
    }

    #[test]
    fn rejects_exponential_alias_materialization() {
        let mut yaml = String::from("a0: &a0 [x]\n");
        for level in 1..=18 {
            yaml.push_str(&format!(
                "a{level}: &a{level} [*a{}, *a{}]\n",
                level - 1,
                level - 1
            ));
        }
        yaml.push_str("root: *a18\n");

        let error = parse_yaml_value(&yaml, 64).unwrap_err();
        assert!(
            error.contains("safe materialization budget"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn caller_can_apply_a_stricter_yaml_materialization_budget() {
        let control = OperationControl::new();
        let input = "name: [one, two]\n";
        let bytes = 8 * JSON_VALUE_CHARGE_BYTES + 10 * size_of::<usize>() + 10;
        let parse = |budget| {
            parse_yaml_value_with_limits_controlled(input, 1024, 16, budget, &control)
                .expect("active control")
        };
        assert_eq!(parse(bytes), Ok(json!({ "name": ["one", "two"] })));
        let error = parse(bytes - 1).expect_err("the caller budget must reject materialization");
        assert!(error.contains("safe materialization budget"), "{error}");
    }

    #[test]
    fn caller_can_bound_the_third_party_yaml_parser_input() {
        let control = OperationControl::new();
        let result = parse_yaml_value_with_limits_controlled(
            "value: a-very-long-single-token\n",
            8,
            16,
            64 * 1024,
            &control,
        )
        .expect("active control");

        let error = result.expect_err("the parser-input budget must reject the token");
        assert!(error.contains("safe parser budget"));
    }

    #[test]
    fn alias_expansion_respects_the_same_nesting_limit_as_source_collections() {
        let mut yaml = String::from("a0: &a0 [x]\n");
        for level in 1..=8 {
            yaml.push_str(&format!("a{level}: &a{level} [*a{}]\n", level - 1));
        }
        yaml.push_str("root: *a8\n");

        let error = parse_yaml_value(&yaml, 4).unwrap_err();
        assert!(
            error.contains("after resolving YAML aliases"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn small_and_promoted_mappings_detect_duplicates_across_the_linear_threshold() {
        let mut small = String::new();
        for index in 0..SMALL_MAPPING_LINEAR_LIMIT {
            small.push_str(&format!("k{index}: {index}\n"));
        }
        let parsed = parse_yaml_value(&small, 16).expect("small linear map parses");
        assert_eq!(
            parsed.as_object().unwrap().len(),
            SMALL_MAPPING_LINEAR_LIMIT
        );

        let dup_small = format!("{small}k0: 999\n");
        assert_eq!(
            parse_yaml_value(&dup_small, 16).unwrap_err(),
            "duplicated mapping key"
        );

        let mut promoted = small.clone();
        for index in SMALL_MAPPING_LINEAR_LIMIT..(SMALL_MAPPING_LINEAR_LIMIT + 8) {
            promoted.push_str(&format!("k{index}: {index}\n"));
        }
        let parsed = parse_yaml_value(&promoted, 16).expect("promoted hashed map parses");
        assert_eq!(
            parsed.as_object().unwrap().len(),
            SMALL_MAPPING_LINEAR_LIMIT + 8
        );

        let dup_promoted_early = format!("{promoted}k3: 999\n");
        assert_eq!(
            parse_yaml_value(&dup_promoted_early, 16).unwrap_err(),
            "duplicated mapping key"
        );

        let dup_promoted_late = format!("{promoted}k20: 999\n");
        assert_eq!(
            parse_yaml_value(&dup_promoted_late, 16).unwrap_err(),
            "duplicated mapping key"
        );
    }

    #[test]
    fn zero_clone_arena_materialization_moves_strings_when_no_post_pass_reads_arena() {
        let control = OperationControl::new();
        let input =
            "title: Hello World\nconfig:\n  theme: forest\n  flowchart:\n    curve: basis\n";
        let capture = Capture {
            collection_text_keys: &["title", "displayMode"],
            grid_placements: true,
            ..Capture::default()
        };
        let mut builder = capture.value_builder(input, 16, default_materialization_budget(input));
        assert!(
            scan_yaml_events_controlled(input, &mut builder, &control)
                .unwrap()
                .is_ok()
        );
        assert!(
            !builder
                .needs_arena_after_materialize_controlled(&capture, &control)
                .unwrap(),
            "scalar title without grid.placements or anchors should take values zero-clone"
        );
        let root_id = builder.root.unwrap();
        let title_node = builder
            .mapping_member(root_id, "title", &control)
            .unwrap()
            .unwrap()
            .1;
        let title_ptr = match &builder.arena[title_node.0] {
            YamlNode::Scalar {
                value: Value::String(text),
                ..
            } => text.as_ptr(),
            _ => panic!("expected scalar string title"),
        };
        let value = builder
            .finish_controlled(true, None, &control)
            .unwrap()
            .unwrap();
        assert_eq!(value["title"].as_str().unwrap().as_ptr(), title_ptr);
        assert_eq!(value["config"]["theme"], "forest");
        assert_eq!(value["config"]["flowchart"]["curve"], "basis");

        // Collection title still preserves arena for ordered collection text capture.
        let collection_input = "title: [one, two]\nconfig: { theme: dark }\n";
        let mut collection_builder = capture.value_builder(
            collection_input,
            16,
            default_materialization_budget(collection_input),
        );
        assert!(
            scan_yaml_events_controlled(collection_input, &mut collection_builder, &control)
                .unwrap()
                .is_ok()
        );
        assert!(
            collection_builder
                .needs_arena_after_materialize_controlled(&capture, &control)
                .unwrap()
        );
    }
}
