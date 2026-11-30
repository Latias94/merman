//! Bounded YAML parsing and source-order capture for preprocessed text.

#[cfg(feature = "yaml-editor")]
mod editor;
#[path = "grid_config.rs"]
pub(crate) mod grid_config;

pub use grid_config::{
    GridPlacementFieldSource, GridPlacementOccurrenceSource, GridPlacementSource,
    GridPlacementsSource,
};
#[doc(hidden)]
pub use grid_config::{
    GridSource, GridSourceError, GridSourceOrigin, merge_source_grid, sanitize_grid_section,
    validate_configured_grid,
};

#[cfg(feature = "yaml-editor")]
use crate::SourceConfigPath;
use crate::grid_coordinate::GridCoordinateField;
#[cfg(feature = "yaml-editor")]
use editor::ConfigSlot;
#[cfg(feature = "yaml-editor")]
use granit_parser::StructureStyle;
use granit_parser::{Event, Parser, ScalarStyle, Span, Tag};
use merman_model::json::{
    JSON_OBJECT_ENTRY_CHARGE_BYTES, JSON_VALUE_CHARGE_BYTES, clone_value_nonrecursive,
    drop_value_nonrecursive,
};
use merman_model::{
    MAX_DIAGRAM_NESTING_DEPTH, OperationControl, OperationControlResult, SourceSpan,
};
use serde_json::{Map, Number, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::mem::size_of;
use std::ops::Range;
#[cfg(feature = "yaml-editor")]
use std::sync::Arc;

const YAML_MATERIALIZATION_MIN_BYTES: usize = 64 * 1024;
const YAML_MATERIALIZATION_INPUT_MULTIPLIER: usize = 16;
const YAML_PARSER_MAX_INPUT_BYTES: usize = 4 * 1024 * 1024;
/// Covers `serde_json`'s decimal integer and finite binary64 spellings.
const YAML_NUMBER_TEXT_BYTES: usize = 32;
#[cfg(feature = "yaml-editor")]
const YAML_KEY_PATH_SEGMENT_BYTES: usize = size_of::<String>() + 4 * size_of::<usize>();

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

#[cfg(feature = "yaml-editor")]
#[derive(Debug)]
pub struct YamlConfigKeyEvidence {
    pub path: SourceConfigPath,
    pub span: Option<std::ops::Range<usize>>,
    pub rewrite_safe: bool,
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

/// Numeric values that cannot be represented in the decoded inline JSON object.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default)]
pub struct InlineGridNonfinite {
    row: Option<YamlNonfiniteNumber>,
    column: Option<YamlNonfiniteNumber>,
}

impl InlineGridNonfinite {
    pub fn get(self, field: GridCoordinateField) -> Option<f64> {
        match field {
            GridCoordinateField::Row => self.row,
            GridCoordinateField::Column => self.column,
        }
        .map(YamlNonfiniteNumber::as_f64)
    }
}

#[derive(Default)]
struct Capture<'a> {
    collection_text_keys: &'a [&'static str],
    root_key_order: Option<&'a mut Vec<String>>,
    inline_grid_nonfinite: Option<&'a mut InlineGridNonfinite>,
    grid_placements: bool,
    #[cfg(all(test, feature = "yaml-editor"))]
    ordered_document: Option<&'a mut String>,
    #[cfg(feature = "yaml-editor")]
    insert_order: Option<InsertOrderCapture<'a>>,
    #[cfg(feature = "yaml-editor")]
    keys: bool,
}

/// Selects the ordered roots to project for a proposed insertion.
#[cfg(feature = "yaml-editor")]
pub struct YamlInsertOrderRequest<'a> {
    /// Source keys and destination names in the caller's precedence order.
    pub routes: &'a [(&'static str, &'static str)],
    /// Root key whose presence makes the insertion unnecessary.
    pub insert_key: &'static str,
    pub max_bytes: usize,
    pub max_depth: usize,
}

/// Order evidence for a YAML document that admits insertion of the requested key.
#[cfg(feature = "yaml-editor")]
#[derive(Debug, Clone, PartialEq)]
pub enum YamlInsertOrder {
    /// The document is appendable and contains none of the requested routes.
    NoRoutes,
    /// The selected routes were projected into ordered JSON.
    Captured(Arc<str>),
    /// The selected routes exceeded the projection budget.
    ExceededBudget,
}

#[cfg(feature = "yaml-editor")]
#[derive(Debug, Clone, PartialEq)]
pub struct YamlConfigReplacement {
    pub value_span: SourceSpan,
    pub ordered_config: Arc<str>,
    pub compatibility: YamlInsertOrder,
}

#[cfg(feature = "yaml-editor")]
struct InsertOrderCapture<'a> {
    request: YamlInsertOrderRequest<'a>,
    output: &'a mut Option<YamlInsertOrder>,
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

#[cfg(all(test, feature = "yaml-editor"))]
fn parse_yaml_ordered_document_controlled(
    input: &str,
    max_bytes: usize,
    max_nesting_depth: usize,
    control: &OperationControl,
) -> OperationControlResult<Option<String>> {
    let mut ordered_document = String::new();
    let captured = parse_yaml_controlled(
        input,
        max_bytes,
        max_nesting_depth,
        max_bytes,
        Capture {
            ordered_document: Some(&mut ordered_document),
            ..Capture::default()
        },
        control,
    )?;
    Ok(captured.value.ok().map(|value| {
        drop_value_nonrecursive(value);
        ordered_document
    }))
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
    let scan = scan_yaml_events_controlled(input, &mut builder, control)?;
    #[cfg(feature = "yaml-editor")]
    let mut scan = scan;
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
        scan = scan_yaml_events_controlled(input, &mut builder, control)?;
        builder.rewrite_safe = false;
    }
    if let Err(error) = scan {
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
        if index % 64 == 0 {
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
    let mut value = builder.finish_controlled(control)?;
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
    if matches!(style, ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted) {
        let source = input.get(range.clone())?;
        let quote = match style {
            ScalarStyle::SingleQuoted => '\'',
            ScalarStyle::DoubleQuoted => '"',
            ScalarStyle::Plain | ScalarStyle::Literal | ScalarStyle::Folded => unreachable!(),
        };
        if !source.starts_with(quote) || !source.ends_with(quote) || source.len() < 2 {
            return None;
        }
        range.start = range.start.saturating_add(quote.len_utf8());
        range.end = range.end.saturating_sub(quote.len_utf8());
    }
    input.get(range.clone()).map(|_| range)
}

#[cfg(feature = "yaml-editor")]
fn yaml_key_span_is_rewrite_safe(
    input: &str,
    span: Span,
    style: ScalarStyle,
    decoded: &str,
) -> bool {
    yaml_key_span(input, span, style)
        .and_then(|range| input.get(range))
        .is_some_and(|source| source == decoded)
}

#[derive(Clone, Copy)]
enum GridYamlScope {
    Ignore,
    Root,
    InlineRoot,
    Config,
    GridSection,
    Placements,
    Placement,
    Occurrence,
    Coordinate,
}

impl GridYamlScope {
    fn captures_key(self, key: &str) -> bool {
        match self {
            Self::GridSection => key == "placements",
            Self::Placements | Self::Placement | Self::Occurrence => true,
            _ => false,
        }
    }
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
        grid_root_scope: GridYamlScope,
        #[cfg(feature = "yaml-editor")] capture_keys: bool,
    ) -> Self {
        let input_budget = default_materialization_budget(input);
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
            remaining_arena_bytes: input_budget.saturating_mul(2).saturating_add(frame_bytes),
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
            Event::StreamStart | Event::StreamEnd | Event::DocumentStart(..) => Ok(()),
            Event::DocumentEnd => {
                #[cfg(feature = "yaml-editor")]
                if self.frontmatter_appendable && !span.is_empty() {
                    self.frontmatter_appendable = false;
                }
                Ok(())
            }
            #[cfg(feature = "yaml-editor")]
            Event::Comment(_, _) => {
                self.rewrite_safe = false;
                Ok(())
            }
            Event::Alias(anchor_id) => {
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
                self.complete_node(
                    node,
                    role,
                    0,
                    None,
                    #[cfg(feature = "yaml-editor")]
                    false,
                )
            }
            Event::Scalar(raw, style, anchor_id, tag) => {
                #[cfg(feature = "yaml-editor")]
                if self.frontmatter_appendable
                    && matches!(style, ScalarStyle::Literal | ScalarStyle::Folded)
                    && span.end.byte_offset() == Some(input.len())
                {
                    self.frontmatter_appendable = false;
                }
                #[cfg(feature = "yaml-editor")]
                if anchor_id != 0
                    || tag.is_some()
                    || matches!(style, ScalarStyle::Literal | ScalarStyle::Folded)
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
                        None => style == ScalarStyle::Plain,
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
                self.complete_node(
                    node,
                    role,
                    anchor_id,
                    grid_key_span,
                    #[cfg(feature = "yaml-editor")]
                    true,
                )
            }
            Event::SequenceStart(_, anchor_id, _tag) => {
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
            Event::MappingStart(_style, anchor_id, _tag) => {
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
                        keys: HashSet::new(),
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
            end_event @ (Event::SequenceEnd | Event::MappingEnd) => {
                let frame = self
                    .stack
                    .pop()
                    .ok_or_else(|| "unexpected YAML collection end".to_string())?;
                let node = match (end_event, frame.container) {
                    (Event::SequenceEnd, Container::Sequence(items)) => YamlNode::Sequence(items),
                    (
                        Event::MappingEnd,
                        Container::Mapping {
                            entries,
                            keys: _,
                            pending_key: _,
                        },
                    ) => YamlNode::Mapping(entries),
                    (Event::SequenceEnd, _) | (Event::MappingEnd, _) => {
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
                self.complete_node(
                    node,
                    frame.role,
                    frame.anchor_id,
                    None,
                    #[cfg(feature = "yaml-editor")]
                    true,
                )
            }
            _ => Err("unsupported YAML parser event".to_string()),
        }
    }

    #[cfg(feature = "yaml-editor")]
    fn take_capture(&mut self) -> (Vec<YamlConfigKeyEvidence>, bool) {
        (std::mem::take(&mut self.key_evidence), self.rewrite_safe)
    }

    #[cfg(feature = "yaml-editor")]
    fn path_for_role(&self, role: &Role) -> Option<SourceConfigPath> {
        if !self.capture_keys {
            return None;
        }
        match role {
            Role::MappingValue(MappingKey::String { path, .. }) => path.clone(),
            Role::Root => Some(SourceConfigPath::root()),
            // Collection-valued mapping keys are discarded by materialization. Their descendants
            // must not publish paths as if they belonged to the surrounding object.
            Role::MappingKey => None,
            Role::SequenceItem | Role::MappingValue(MappingKey::Ignored) => None,
        }
    }

    fn grid_scope_for_role(&self, role: &Role) -> GridYamlScope {
        use GridYamlScope as Grid;

        if matches!(self.grid_root_scope, Grid::Ignore) {
            return Grid::Ignore;
        }
        let parent = self
            .stack
            .last()
            .map_or(Grid::Ignore, |frame| frame.grid_scope);
        match (parent, role) {
            (_, Role::Root) => self.grid_root_scope,
            (Grid::Placement, Role::SequenceItem) => Grid::Occurrence,
            (parent, Role::MappingValue(MappingKey::String { name, .. })) => {
                match (parent, name.as_str()) {
                    (Grid::Root, "config") => Grid::Config,
                    (Grid::Config, "grid") => Grid::GridSection,
                    (Grid::GridSection, "placements") => Grid::Placements,
                    (Grid::Placements, _) => Grid::Placement,
                    (Grid::Placement | Grid::Occurrence | Grid::InlineRoot, "row" | "column") => {
                        Grid::Coordinate
                    }
                    _ => Grid::Ignore,
                }
            }
            _ => Grid::Ignore,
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
        #[cfg(feature = "yaml-editor")] source_addressable: bool,
    ) -> Result<(), String> {
        if anchor_id != 0 {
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
                let key =
                    node_to_mapping_key(&self.arena[node.0], &mut self.remaining_arena_bytes)?;
                #[cfg(feature = "yaml-editor")]
                if self.stack.len() > 1
                    && let Some(slot) = &mut self.config_slot
                    && (!source_addressable
                        || !matches!(&key, MappingKey::String { name, rewrite_safe: true, .. } if name != "<<"))
                {
                    slot.reject_open_slot();
                }
                #[cfg(feature = "yaml-editor")]
                let mut key = key;
                #[cfg(feature = "yaml-editor")]
                if self.capture_keys {
                    let parent_path = self.stack.last().and_then(|frame| frame.path.clone());
                    match (&mut key, source_addressable, parent_path) {
                        (
                            MappingKey::String {
                                name,
                                span,
                                rewrite_safe,
                                path,
                            },
                            true,
                            Some(parent_path),
                        ) => {
                            if reserve_yaml_slot(
                                &mut self.remaining_key_evidence_bytes,
                                &mut self.key_evidence,
                                YAML_KEY_PATH_SEGMENT_BYTES.saturating_add(name.len()),
                            )
                            .is_some()
                            {
                                let key_path = parent_path.child(name.clone());
                                self.key_evidence.push(YamlConfigKeyEvidence {
                                    path: key_path.clone(),
                                    span: span.clone(),
                                    rewrite_safe: *rewrite_safe,
                                });
                                *path = Some(key_path);
                            } else {
                                self.capture_keys = false;
                                self.key_evidence = Vec::new();
                                self.rewrite_safe = false;
                            }
                            if name.as_str() == "<<" || !*rewrite_safe {
                                self.rewrite_safe = false;
                            }
                        }
                        (MappingKey::Ignored, true, _) | (_, false, _) => {
                            self.rewrite_safe = false;
                        }
                        (MappingKey::String { .. }, true, None) => {}
                    }
                }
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
                        if let Err(error) = reserve_yaml_arena_slot(
                            &mut self.remaining_arena_bytes,
                            entries,
                            yaml_hash_entry_bytes::<String>().saturating_add(name.len()),
                        ) {
                            return Err(if keys.contains(&name) {
                                "duplicated mapping key".to_owned()
                            } else {
                                error
                            });
                        }
                        if !keys.insert(name.clone()) {
                            return Err("duplicated mapping key".to_string());
                        }
                        entries.push((name, node));
                    }
                    MappingKey::Ignored => {}
                }
                Ok(())
            }
        }
    }

    fn finish_controlled(
        &self,
        control: &OperationControl,
    ) -> OperationControlResult<Result<Value, String>> {
        if !self.stack.is_empty() {
            return Ok(Err("incomplete YAML document".to_string()));
        }

        let Some(root) = self.root else {
            return Ok(Ok(Value::Null));
        };
        materialize_yaml_controlled(
            &self.arena,
            root,
            self.max_nesting_depth,
            self.materialization_budget,
            control,
        )
    }

    /// Runs only after successful materialization. Entries and fields copy disjoint materialized
    /// object keys, occurrences correspond to materialized mapping nodes, and no vector reserves
    /// for skipped items. Each alias use is charged independently by materialization.
    fn grid_placements_source(
        &self,
        control: &OperationControl,
    ) -> OperationControlResult<Option<GridPlacementsSource>> {
        let Some(root) = self.root else {
            return Ok(None);
        };
        let Some((_, config)) = self.mapping_member(root, "config", control)? else {
            return Ok(None);
        };
        let Some((_, grid)) = self.mapping_member(config, "grid", control)? else {
            return Ok(None);
        };
        let Some((slot, placements)) = self.mapping_member(grid, "placements", control)? else {
            return Ok(None);
        };
        let mut source = GridPlacementsSource {
            key_span: self.grid_key_span(grid, slot),
            entries: Vec::new(),
        };
        for (slot, (id, node)) in self.mapping_entries(placements).iter().enumerate() {
            if slot.is_multiple_of(64) {
                control.checkpoint()?;
            }
            let mut occurrences = Vec::new();
            match &self.arena[node.0] {
                YamlNode::Mapping(_) => {
                    occurrences.push(self.grid_occurrence(*node, None, control)?);
                }
                YamlNode::Sequence(items) => {
                    for (index, item) in items.iter().copied().enumerate() {
                        if index.is_multiple_of(64) {
                            control.checkpoint()?;
                        }
                        if matches!(self.arena[item.0], YamlNode::Mapping(_)) {
                            occurrences.push(self.grid_occurrence(item, Some(index), control)?);
                        }
                    }
                }
                YamlNode::Scalar { .. } => {}
            }
            source.entries.push(GridPlacementSource {
                id: id.clone(),
                key_span: self.grid_key_span(placements, slot),
                occurrences,
            });
        }
        Ok(Some(source))
    }

    fn grid_occurrence(
        &self,
        node: NodeId,
        index: Option<usize>,
        control: &OperationControl,
    ) -> OperationControlResult<GridPlacementOccurrenceSource> {
        let mut fields = Vec::new();
        for (slot, (name, value)) in self.mapping_entries(node).iter().enumerate() {
            if slot.is_multiple_of(64) {
                control.checkpoint()?;
            }
            fields.push(GridPlacementFieldSource {
                name: name.clone(),
                key_span: self.grid_key_span(node, slot),
                nonfinite: match name.as_str() {
                    "row" | "column" => self
                        .grid_nonfinite_scalars
                        .get(value)
                        .copied()
                        .map(YamlNonfiniteNumber::as_f64),
                    _ => None,
                },
            });
        }
        Ok(GridPlacementOccurrenceSource { index, fields })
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

    fn grid_key_span(&self, node: NodeId, slot: usize) -> Option<Range<usize>> {
        let spans = self.grid_key_spans.get(&node)?;
        let index = spans
            .binary_search_by_key(&slot, |(entry, _)| *entry)
            .ok()?;
        Some(spans[index].1.clone())
    }

    fn capture_collection_text(
        &self,
        allowed_keys: &[&'static str],
        remaining_bytes: &mut usize,
        control: &OperationControl,
    ) -> OperationControlResult<Option<YamlCollectionText>> {
        let mut text = YamlCollectionText::new();
        if allowed_keys.is_empty() {
            return Ok(Some(text));
        }
        let Some(YamlNode::Mapping(entries)) = self.root.map(|root| &self.arena[root.0]) else {
            return Ok(Some(text));
        };
        for (index, (key, node)) in entries.iter().enumerate() {
            if index.is_multiple_of(64) {
                control.checkpoint()?;
            }
            if matches!(
                self.arena[node.0],
                YamlNode::Sequence(_) | YamlNode::Mapping(_)
            ) {
                for (index, &allowed) in allowed_keys.iter().enumerate() {
                    if index != 0 && index.is_multiple_of(64) {
                        control.checkpoint()?;
                    }
                    if allowed == key.as_str() {
                        // Preserve authored order through aliases and nested objects.
                        let Some(json) =
                            self.project_ordered_json(*node, remaining_bytes, control)?
                        else {
                            return Ok(None);
                        };
                        text.insert(allowed, json);
                        break;
                    }
                }
            }
        }
        Ok(Some(text))
    }

    fn project_ordered_json(
        &self,
        root: NodeId,
        remaining_bytes: &mut usize,
        control: &OperationControl,
    ) -> OperationControlResult<Option<String>> {
        let mut output = String::new();
        if !append_ordered_yaml_json(
            &self.arena,
            JsonTask::Visit(root),
            &mut output,
            *remaining_bytes,
            self.max_nesting_depth.saturating_add(1),
            control,
        )? {
            return Ok(None);
        }
        *remaining_bytes -= output.len();
        Ok(Some(output))
    }

    #[cfg(feature = "yaml-editor")]
    fn config_replacement_controlled(
        &self,
        input: &str,
        request: YamlInsertOrderRequest<'_>,
        fields: &Map<String, Value>,
        control: &OperationControl,
    ) -> OperationControlResult<Option<YamlConfigReplacement>> {
        let Some(slot) = &self.config_slot else {
            return Ok(None);
        };
        let Some(value_span) = slot.span_controlled(input, control)? else {
            return Ok(None);
        };
        if !fields
            .get(request.insert_key)
            .is_some_and(|value| value.is_object() || value.is_null())
        {
            return Ok(None);
        }
        let Some(root) = self.root else {
            return Ok(None);
        };
        let Some((_, node)) = self.mapping_member(root, request.insert_key, control)? else {
            return Ok(None);
        };
        let max_bytes = request
            .max_bytes
            .min(crate::directives::MAX_DIRECTIVE_CONFIG_PARSE_BYTES);
        let mut ordered_config = String::new();
        if !append_ordered_yaml_json(
            &self.arena,
            JsonTask::Visit(node),
            &mut ordered_config,
            max_bytes,
            request.max_depth.saturating_sub(1),
            control,
        )? {
            return Ok(None);
        }
        let compatibility = self.compatibility_order_controlled(
            YamlInsertOrderRequest {
                max_bytes: max_bytes - ordered_config.len(),
                ..request
            },
            fields,
            control,
        )?;
        if compatibility == YamlInsertOrder::ExceededBudget {
            return Ok(None);
        }
        Ok(Some(YamlConfigReplacement {
            value_span,
            ordered_config: ordered_config.into(),
            compatibility,
        }))
    }

    #[cfg(feature = "yaml-editor")]
    fn compatibility_order_controlled(
        &self,
        request: YamlInsertOrderRequest<'_>,
        fields: &Map<String, Value>,
        control: &OperationControl,
    ) -> OperationControlResult<YamlInsertOrder> {
        for (index, (key, _)) in request.routes.iter().enumerate() {
            if index.is_multiple_of(64) {
                control.checkpoint()?;
            }
            if fields.contains_key(*key) {
                return Ok(match self.frontmatter_insert_order(request, control)? {
                    Some(json) => YamlInsertOrder::Captured(json.into()),
                    None => YamlInsertOrder::ExceededBudget,
                });
            }
        }
        Ok(YamlInsertOrder::NoRoutes)
    }

    #[cfg(feature = "yaml-editor")]
    fn frontmatter_insert_order(
        &self,
        request: YamlInsertOrderRequest<'_>,
        control: &OperationControl,
    ) -> OperationControlResult<Option<String>> {
        let Some(YamlNode::Mapping(entries)) = self.root.map(|root| &self.arena[root.0]) else {
            return Ok(None);
        };
        let mut roots = BTreeMap::new();
        for (index, (key, node)) in entries.iter().enumerate() {
            if index.is_multiple_of(64) {
                control.checkpoint()?;
            }
            roots.insert(key.as_str(), *node);
        }
        let mut projected: Vec<(&str, NodeId)> = Vec::new();
        let mut projected_indices: BTreeMap<&str, usize> = BTreeMap::new();
        let mut minimum_bytes = 2usize;
        for (index, &(source, namespace)) in request.routes.iter().enumerate() {
            if index.is_multiple_of(64) {
                control.checkpoint()?;
            }
            let Some(&node) = roots.get(source) else {
                continue;
            };
            if let Some(&previous) = projected_indices.get(namespace) {
                projected[previous].1 = node;
            } else {
                // Count two key quotes, a colon, the shortest value, and any comma.
                minimum_bytes = minimum_bytes
                    .saturating_add(namespace.len())
                    .saturating_add(4 + usize::from(!projected.is_empty()));
                if minimum_bytes > request.max_bytes {
                    return Ok(None);
                }
                projected_indices.insert(namespace, projected.len());
                projected.push((namespace, node));
            }
        }
        let mut json = String::from("{");
        let written = append_ordered_yaml_json(
            &self.arena,
            JsonTask::Mapping(JsonMappingEntries::Projected(projected.iter()), false),
            &mut json,
            request.max_bytes,
            request.max_depth,
            control,
        )?;
        Ok(written.then_some(json))
    }

    fn take_inline_root_fields(
        &mut self,
        mut order: Option<&mut Vec<String>>,
        nonfinite: Option<&mut InlineGridNonfinite>,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        let mut found = InlineGridNonfinite::default();
        let capture_nonfinite = nonfinite.is_some() && !self.grid_nonfinite_scalars.is_empty();
        if (order.is_some() || capture_nonfinite)
            && let Some(YamlNode::Mapping(entries)) = self.root.map(|root| &mut self.arena[root.0])
        {
            if let Some(order) = &mut order {
                order.reserve(entries.len());
            }
            for (index, (key, value)) in entries.drain(..).enumerate() {
                if index.is_multiple_of(64) {
                    control.checkpoint()?;
                }
                if capture_nonfinite && let Some(&value) = self.grid_nonfinite_scalars.get(&value) {
                    match GridCoordinateField::from_key(&key) {
                        Some(GridCoordinateField::Row) => found.row = Some(value),
                        Some(GridCoordinateField::Column) => found.column = Some(value),
                        None => {}
                    }
                }
                if let Some(order) = &mut order {
                    order.push(key);
                }
            }
        }
        if let Some(nonfinite) = nonfinite {
            *nonfinite = found;
        }
        Ok(())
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

enum JsonTask<'a> {
    Visit(NodeId),
    Sequence(std::slice::Iter<'a, NodeId>, bool),
    Mapping(JsonMappingEntries<'a>, bool),
}

enum JsonMappingEntries<'a> {
    Source(std::slice::Iter<'a, (String, NodeId)>),
    #[cfg(feature = "yaml-editor")]
    Projected(std::slice::Iter<'a, (&'a str, NodeId)>),
}

impl<'a> Iterator for JsonMappingEntries<'a> {
    type Item = (&'a str, NodeId);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Source(entries) => entries.next().map(|(key, node)| (key.as_str(), *node)),
            #[cfg(feature = "yaml-editor")]
            Self::Projected(entries) => entries.next().copied(),
        }
    }
}

fn append_ordered_yaml_json<'a>(
    arena: &'a [YamlNode],
    first: JsonTask<'a>,
    output: &mut String,
    max_bytes: usize,
    max_depth: usize,
    control: &OperationControl,
) -> OperationControlResult<bool> {
    let mut tasks = vec![first];
    let mut steps = 0usize;
    while let Some(task) = tasks.pop() {
        if tasks.len() >= max_depth
            && matches!(&task, JsonTask::Mapping(..) | JsonTask::Sequence(..))
        {
            return Ok(false);
        }
        if steps.is_multiple_of(64) {
            control.checkpoint()?;
        }
        steps += 1;
        match task {
            JsonTask::Visit(node) => match &arena[node.0] {
                YamlNode::Scalar {
                    value: Value::String(value),
                    ..
                } => {
                    if !append_json_string(output, value, max_bytes, control)? {
                        return Ok(false);
                    }
                }
                YamlNode::Scalar { value, .. } => {
                    output.push_str(&value.to_string());
                }
                YamlNode::Sequence(items) => {
                    output.push('[');
                    tasks.push(JsonTask::Sequence(items.iter(), false));
                }
                YamlNode::Mapping(entries) => {
                    output.push('{');
                    tasks.push(JsonTask::Mapping(
                        JsonMappingEntries::Source(entries.iter()),
                        false,
                    ));
                }
            },
            JsonTask::Sequence(mut items, comma) => {
                if let Some(item) = items.next() {
                    if comma {
                        output.push(',');
                    }
                    tasks.push(JsonTask::Sequence(items, true));
                    tasks.push(JsonTask::Visit(*item));
                } else {
                    output.push(']');
                }
            }
            JsonTask::Mapping(mut entries, comma) => {
                if let Some((key, value)) = entries.next() {
                    if comma {
                        output.push(',');
                    }
                    if !append_json_string(output, key, max_bytes, control)? {
                        return Ok(false);
                    }
                    output.push(':');
                    tasks.push(JsonTask::Mapping(entries, true));
                    tasks.push(JsonTask::Visit(value));
                } else {
                    output.push('}');
                }
            }
        }
        if output.len() > max_bytes {
            return Ok(false);
        }
    }
    control.checkpoint()?;
    Ok(true)
}

fn append_json_string(
    output: &mut String,
    mut text: &str,
    max_bytes: usize,
    control: &OperationControl,
) -> OperationControlResult<bool> {
    const CHUNK_BYTES: usize = 4 * 1024;
    if max_bytes.saturating_sub(output.len()) < 2 {
        return Ok(false);
    }
    output.push('"');
    while !text.is_empty() {
        let end = text.floor_char_boundary(CHUNK_BYTES);
        let (chunk, remaining) = text.split_at(end);
        let quoted = serde_json::to_string(chunk).expect("strings are serializable to JSON");
        let escaped = &quoted[1..quoted.len() - 1];
        if escaped.len() >= max_bytes - output.len() {
            return Ok(false);
        }
        output.push_str(escaped);
        if !remaining.is_empty() {
            control.checkpoint()?;
        }
        text = remaining;
    }
    output.push('"');
    Ok(true)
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

#[cfg(feature = "yaml-editor")]
struct YamlKeySource {
    span: Option<std::ops::Range<usize>>,
    rewrite_safe: bool,
}

enum Container {
    Sequence(Vec<NodeId>),
    Mapping {
        entries: Vec<(String, NodeId)>,
        keys: HashSet<String>,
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
        span: Option<std::ops::Range<usize>>,
        #[cfg(feature = "yaml-editor")]
        rewrite_safe: bool,
        #[cfg(feature = "yaml-editor")]
        path: Option<SourceConfigPath>,
    },
    Ignored,
}

fn node_to_mapping_key(node: &YamlNode, remaining: &mut usize) -> Result<MappingKey, String> {
    let YamlNode::Scalar {
        value,
        #[cfg(feature = "yaml-editor")]
        key_source,
    } = node
    else {
        return Ok(MappingKey::Ignored);
    };
    let name = match value {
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
        span: key_source.as_ref().and_then(|source| source.span.clone()),
        #[cfg(feature = "yaml-editor")]
        rewrite_safe: matches!(value, Value::String(_))
            && key_source.as_ref().is_none_or(|source| source.rewrite_safe),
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
    arena: &[YamlNode],
    root: NodeId,
    max_nesting_depth: usize,
    materialization_budget: usize,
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
                    drop_materialized_values(values);
                    return Ok(Err(format!(
                        "config nesting exceeds {max_nesting_depth} levels after resolving YAML aliases"
                    )));
                }

                let yaml_node = &arena[node.0];
                materialized_bytes =
                    materialized_bytes.saturating_add(yaml_node_materialized_cost(yaml_node));
                if materialized_bytes > materialization_budget {
                    drop_materialized_values(values);
                    return Ok(Err(
                        "YAML aliases expand beyond the safe materialization budget".to_string(),
                    ));
                }

                match yaml_node {
                    YamlNode::Scalar { value, .. } => {
                        values.push(clone_value_nonrecursive(value));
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
                let YamlNode::Mapping(entries) = &arena[node.0] else {
                    drop_materialized_values(values);
                    drop_materialized_values(children);
                    return Ok(Err("invalid YAML materialization state".to_string()));
                };
                let mut map = Map::with_capacity(len);
                let mut children = children.into_iter();
                for (index, (key, _)) in entries.iter().enumerate() {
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
                    map.insert(key.clone(), value);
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

#[derive(Clone, Copy, Debug)]
enum YamlNonfiniteNumber {
    NaN,
    Infinity,
    NegativeInfinity,
}

impl YamlNonfiniteNumber {
    fn as_f64(self) -> f64 {
        match self {
            Self::NaN => f64::NAN,
            Self::Infinity => f64::INFINITY,
            Self::NegativeInfinity => f64::NEG_INFINITY,
        }
    }
}

fn yaml_nonfinite_number(raw: &str) -> Option<YamlNonfiniteNumber> {
    // Mermaid's js-yaml JSON schema resolves these exact spellings.
    match raw {
        ".nan" | ".NaN" | ".NAN" => Some(YamlNonfiniteNumber::NaN),
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => {
            Some(YamlNonfiniteNumber::Infinity)
        }
        "-.inf" | "-.Inf" | "-.INF" => Some(YamlNonfiniteNumber::NegativeInfinity),
        _ => None,
    }
}

fn yaml_string_value(raw: &str, remaining: &mut usize) -> Result<Value, String> {
    charge_yaml_arena(remaining, raw.len())?;
    Ok(Value::String(raw.to_owned()))
}

fn scalar_to_value(
    raw: &str,
    style: ScalarStyle,
    tag: Option<&Tag>,
    remaining: &mut usize,
) -> Result<Value, String> {
    if let Some(tag) = tag {
        if let Some(core_suffix) = tag.core_suffix() {
            return scalar_to_tagged_value(raw, core_suffix, remaining);
        }
        if tag.parts() == ("", "!") {
            return yaml_string_value(raw, remaining);
        }
    }

    if style != ScalarStyle::Plain {
        return yaml_string_value(raw, remaining);
    }

    if is_yaml_null(raw) {
        return Ok(Value::Null);
    }
    if let Some(value) = parse_yaml_bool(raw) {
        return Ok(Value::Bool(value));
    }
    if let Some(number) = parse_yaml_int(raw) {
        return Ok(Value::Number(number));
    }
    if let Some(number) = parse_yaml_float(raw) {
        return Ok(Value::Number(number));
    }

    yaml_string_value(raw, remaining)
}

fn scalar_to_tagged_value(
    raw: &str,
    core_suffix: &str,
    remaining: &mut usize,
) -> Result<Value, String> {
    match core_suffix {
        "null" if is_yaml_null(raw) || raw.is_empty() => Ok(Value::Null),
        "bool" => parse_yaml_bool(raw)
            .map(Value::Bool)
            .ok_or_else(|| format!("invalid YAML bool scalar: {raw:?}")),
        "int" => parse_yaml_int(raw)
            .map(Value::Number)
            .ok_or_else(|| format!("invalid YAML integer scalar: {raw:?}")),
        "float" if yaml_nonfinite_number(raw).is_some() => Ok(Value::Null),
        "float" => parse_yaml_float(raw)
            .map(Value::Number)
            .ok_or_else(|| format!("invalid YAML float scalar: {raw:?}")),
        _ => yaml_string_value(raw, remaining),
    }
}

fn is_yaml_null(raw: &str) -> bool {
    matches!(raw, "" | "~" | "null" | "Null" | "NULL")
}

fn parse_yaml_bool(raw: &str) -> Option<bool> {
    match raw {
        "true" | "True" | "TRUE" => Some(true),
        "false" | "False" | "FALSE" => Some(false),
        _ => None,
    }
}

fn parse_yaml_int(raw: &str) -> Option<Number> {
    let (negative, body) = match raw.as_bytes().first()? {
        b'-' => (true, &raw[1..]),
        b'+' => (false, &raw[1..]),
        _ => (false, raw),
    };
    if body.is_empty() {
        return None;
    }

    if body == "0" {
        return Some(Number::from(0));
    }

    if let Some(digits) = body.strip_prefix("0b") {
        return parse_nondecimal_int(digits, 2, negative);
    }
    if let Some(digits) = body.strip_prefix("0o") {
        return parse_nondecimal_int(digits, 8, negative);
    }
    if let Some(digits) = body.strip_prefix("0x") {
        return parse_nondecimal_int(digits, 16, negative);
    }

    if !body.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    parse_decimal_int(body, negative)
}

fn parse_yaml_float(raw: &str) -> Option<Number> {
    let body = raw.strip_prefix(['-', '+']).unwrap_or(raw);
    match body.as_bytes().first()? {
        b'0'..=b'9' => {}
        b'.' if body.len() == raw.len() => {}
        _ => return None,
    }

    Number::from_f64(raw.parse().ok()?)
}

fn parse_decimal_int(body: &str, negative: bool) -> Option<Number> {
    let unsigned = body.parse::<u128>().ok()?;
    if negative {
        let signed = i128::try_from(unsigned).ok()?.checked_neg()?;
        if let Ok(value) = i64::try_from(signed) {
            Some(Number::from(value))
        } else {
            Number::from_f64(signed as f64)
        }
    } else if let Ok(value) = u64::try_from(unsigned) {
        Some(Number::from(value))
    } else {
        Number::from_f64(unsigned as f64)
    }
}

fn parse_nondecimal_int(digits: &str, radix: u32, negative: bool) -> Option<Number> {
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_digit(radix)) {
        return None;
    }
    let unsigned = u128::from_str_radix(digits, radix).ok()?;
    if negative {
        let signed = i128::try_from(unsigned).ok()?.checked_neg()?;
        if let Ok(value) = i64::try_from(signed) {
            Some(Number::from(value))
        } else {
            Number::from_f64(signed as f64)
        }
    } else if let Ok(value) = u64::try_from(unsigned) {
        Some(Number::from(value))
    } else {
        Number::from_f64(unsigned as f64)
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

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn ordered_document_honors_the_callers_output_budget() {
        let input = format!("data: &text \"{}\"\ncopy: *text\n", "\t".repeat(2048));
        let control = OperationControl::new();
        let parse =
            |budget| parse_yaml_ordered_document_controlled(&input, budget, 16, &control).unwrap();
        let expected = format!(
            r#"{{"data":"{value}","copy":"{value}"}}"#,
            value = "\\t".repeat(2048)
        );
        assert!(parse(5120).is_none());
        assert_eq!(parse(expected.len()), Some(expected));
    }

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn ordered_document_keeps_empty_aliases_at_the_materialization_depth_limit() {
        let control = OperationControl::new();
        let parse =
            |source| parse_yaml_ordered_document_controlled(source, 4096, 2, &control).unwrap();
        assert_eq!(
            parse("base: &base []\ntitle: [*base]"),
            Some(r#"{"base":[],"title":[[]]}"#.to_owned())
        );
        assert!(parse("base: &base [1]\ntitle: [*base]").is_none());
    }

    #[cfg(feature = "yaml-editor")]
    fn capture_yaml(input: &str) -> YamlValueCapture {
        parse_yaml_controlled(
            input,
            YAML_PARSER_MAX_INPUT_BYTES,
            16,
            default_materialization_budget(input),
            Capture {
                keys: true,
                ..Capture::default()
            },
            &OperationControl::new(),
        )
        .expect("a private parse control cannot be cancelled")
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
            builder.finish_controlled(&control).unwrap(),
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
    fn inline_grid_nonfinite_projects_resolved_root_scalars_in_the_value_decode() {
        let control = OperationControl::new();
        let input = "z: &num .NAN, b: &text '.nan', row: *num, column: *text, a: {row: -.inf}";
        let mut order = Vec::new();
        let mut nonfinite = InlineGridNonfinite::default();
        let value = parse_mermaid_inline_yaml_with_root_fields_controlled(
            input,
            Some(&mut order),
            Some(&mut nonfinite),
            &control,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            value,
            parse_mermaid_inline_yaml_controlled(input, &control)
                .unwrap()
                .unwrap()
        );
        assert_eq!(order, ["z", "b", "row", "column", "a"]);
        assert!(nonfinite.get(GridCoordinateField::Row).unwrap().is_nan());
        assert_eq!(nonfinite.get(GridCoordinateField::Column), None);

        let input = "row: !!str .nan, column: !!float '-.Inf'";
        let value = parse_mermaid_inline_yaml_with_root_fields_controlled(
            input,
            None,
            Some(&mut nonfinite),
            &control,
        )
        .unwrap()
        .unwrap();
        assert_eq!(value["column"], "-.Inf");
        assert_eq!(nonfinite.get(GridCoordinateField::Row), None);
        assert_eq!(
            nonfinite.get(GridCoordinateField::Column),
            Some(f64::NEG_INFINITY)
        );
    }

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn yaml_insert_order_distinguishes_absence_and_budget_exhaustion() {
        let routes = [
            ("legacy", "flowchart"),
            ("journey", "journey"),
            ("flowchart", "flowchart"),
        ];
        let control = OperationControl::new();
        let parse = |input, max_bytes| {
            parse_yaml_frontmatter_capture_controlled(
                input,
                16,
                &[],
                Some(YamlInsertOrderRequest {
                    routes: &routes,
                    insert_key: "config",
                    max_bytes,
                    max_depth: 16,
                }),
                &control,
            )
            .unwrap()
        };
        let source = concat!(
            "metadata: &options {z: [one, two], a: 2}\n",
            "flowchart: *options\n",
            "journey: {width: 10}\n",
            "legacy: {stale: 0}\n",
        );
        let expected = r#"{"flowchart":{"z":["one","two"],"a":2},"journey":{"width":10}}"#;
        let (captured, order) = parse(source, expected.len());
        let value = captured.value.unwrap();
        assert_eq!(value["metadata"], value["flowchart"]);
        assert_eq!(order, Some(YamlInsertOrder::Captured(expected.into())));
        let (captured, order) = parse(source, expected.len() - 1);
        assert_eq!(captured.value.unwrap(), value);
        assert_eq!(order, Some(YamlInsertOrder::ExceededBudget));

        assert_eq!(parse("", 0).1, Some(YamlInsertOrder::NoRoutes));
        assert_eq!(
            parse("title: title\n", 0).1,
            Some(YamlInsertOrder::NoRoutes)
        );
        assert_eq!(parse("config: null\n", expected.len()).1, None);
        assert_eq!(parse("{legacy: 1}\n", expected.len()).1, None);
    }

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn yaml_capture_checks_cancellation_while_skipping_selector_entries() {
        let mut builder = Capture::default().value_builder("", 16, 4096);
        builder.arena.push(YamlNode::Sequence(Vec::new()));
        builder
            .arena
            .push(YamlNode::Mapping(vec![("present".into(), NodeId(0))]));
        builder.root = Some(NodeId(1));

        let control = OperationControl::new();
        control.cancel_after_checkpoints(1);
        assert!(
            builder
                .capture_collection_text(&["absent"; 129], &mut 4096, &control)
                .is_err()
        );

        let control = OperationControl::new();
        control.cancel_after_checkpoints(3);
        let routes = [("absent", "unused"); 129];
        assert!(
            builder
                .frontmatter_insert_order(
                    YamlInsertOrderRequest {
                        routes: &routes,
                        insert_key: "config",
                        max_bytes: 4096,
                        max_depth: 16,
                    },
                    &control,
                )
                .is_err()
        );
    }

    #[test]
    fn ordered_json_string_chunks_preserve_utf8_and_observe_cancellation() {
        let value = "界\n\"\\".repeat(3000);
        let mut output = String::new();
        let expected = serde_json::to_string(&value).unwrap();
        assert!(
            append_json_string(
                &mut output,
                &value,
                expected.len(),
                &OperationControl::new()
            )
            .unwrap()
        );
        assert_eq!(output, serde_json::to_string(&value).unwrap());

        let control = OperationControl::new();
        control.cancel_after_checkpoints(1);
        output.clear();
        assert!(append_json_string(&mut output, &value, expected.len(), &control).is_err());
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

    fn capture_grid_yaml(input: &str) -> YamlValueCapture {
        let captured = parse_yaml_frontmatter_capture_controlled(
            input,
            16,
            &[],
            #[cfg(feature = "yaml-editor")]
            None,
            &OperationControl::new(),
        )
        .unwrap();
        #[cfg(feature = "yaml-editor")]
        let (captured, _) = captured;
        captured
    }

    #[test]
    fn grid_yaml_coordinates_distinguish_nonfinite_numbers_from_strings() {
        for (spelling, expected) in [
            (".nan", Some(f64::NAN)),
            (".NaN", Some(f64::NAN)),
            (".NAN", Some(f64::NAN)),
            (".inf", Some(f64::INFINITY)),
            ("+.Inf", Some(f64::INFINITY)),
            ("-.INF", Some(f64::NEG_INFINITY)),
            ("'.nan'", None),
            (r#"".inf""#, None),
            ("!!str .nan", None),
            ("! .nan", None),
            ("+.nan", None),
            (".n_an", None),
            (".nAn", None),
            ("null", None),
            ("-3", None),
        ] {
            let input =
                format!("config:\n  grid:\n    placements:\n      A:\n        row: {spelling}\n");
            let captured = capture_grid_yaml(&input);
            assert_eq!(captured.value, parse_yaml_value(&input, 16), "{spelling}");
            let source = captured.grid_placements.unwrap();
            let field = &source.entries[0].occurrences[0].fields[0];
            assert_eq!(
                field.nonfinite.map(f64::to_bits),
                expected.map(f64::to_bits),
                "{spelling}"
            );
        }
    }

    #[test]
    fn grid_yaml_aliases_keep_nonfinite_coordinate_provenance() {
        let captured = capture_grid_yaml(
            r#"
scalar: &nonfinite .NaN
quoted: &text '.nan'
defaults: &placement {column: -.Inf, row: *nonfinite}
ordinary: {row: *nonfinite, column: *text}
config:
  grid:
    placements:
      A: *placement
      B: [{row: *nonfinite, column: *text, note: *nonfinite}]
      C: {<<: *placement, row: 3}
"#,
        );
        let value = captured.value.unwrap();
        assert_eq!(value["ordinary"], json!({"row": ".NaN", "column": ".nan"}));

        let entries = captured.grid_placements.unwrap().entries;
        let fields = &entries[0].occurrences[0].fields;
        assert_eq!(fields[0].name, "column");
        assert_eq!(fields[0].nonfinite, Some(f64::NEG_INFINITY));
        assert_eq!(fields[1].name, "row");
        assert!(fields[1].nonfinite.is_some_and(f64::is_nan));
        assert!(fields.iter().all(|field| field.key_span.is_none()));

        let slot = &entries[1].occurrences[0];
        assert_eq!(slot.index, Some(0));
        assert!(slot.fields[0].nonfinite.is_some_and(f64::is_nan));
        assert!(
            slot.fields[1..]
                .iter()
                .all(|field| field.nonfinite.is_none())
        );

        let fields = &entries[2].occurrences[0].fields;
        assert_eq!(fields[0].name, "<<");
        assert!(fields.iter().all(|field| field.nonfinite.is_none()));
        let literal_merge_key = &value["config"]["grid"]["placements"]["C"];
        assert_eq!(literal_merge_key["row"], 3);
        assert!(literal_merge_key.get("column").is_none());
    }

    #[test]
    fn grid_yaml_occurrences_use_the_materialized_alias_budget() {
        let input = concat!(
            "row: &row {row: 1}\n",
            "config: {grid: {placements: {A: *row, B: [null, *row, *row]}}}\n",
        );
        let bytes = 25 * JSON_VALUE_CHARGE_BYTES
            + 10 * JSON_OBJECT_ENTRY_CHARGE_BYTES
            + size_of::<Vec<Value>>()
            + 37;
        let control = OperationControl::new();
        let parse = |budget| {
            parse_yaml_controlled(
                input,
                YAML_PARSER_MAX_INPUT_BYTES,
                16,
                budget,
                Capture {
                    grid_placements: true,
                    ..Capture::default()
                },
                &control,
            )
            .unwrap()
        };
        let captured = parse(bytes - 1);
        assert!(
            matches!(captured.value, Err(message) if message.contains("safe materialization budget"))
        );
        assert!(captured.grid_placements.is_none());

        let captured = parse(bytes);
        assert!(captured.value.is_ok());
        let entries = captured.grid_placements.unwrap().entries;
        assert_eq!(entries[0].id, "A");
        assert_eq!(entries[0].occurrences[0].index, None);
        assert_eq!(entries[1].id, "B");
        assert_eq!(entries[1].occurrences.len(), 2);
        for (occurrence, index) in entries[1].occurrences.iter().zip(1..) {
            assert_eq!(occurrence.index, Some(index));
            assert_eq!(occurrence.fields[0].name, "row");
            assert!(occurrence.fields[0].key_span.is_none());
        }
    }

    #[test]
    fn grid_yaml_tagged_nonfinite_floats_are_scoped_to_direct_coordinates() {
        let captured = capture_grid_yaml(
            "config: {grid: {placements: {A: {row: !!float '.nan', column: !!float +.Inf}}}}",
        );
        assert!(captured.value.is_ok());
        let source = captured.grid_placements.unwrap();
        let fields = &source.entries[0].occurrences[0].fields;
        assert!(fields[0].nonfinite.is_some_and(f64::is_nan));
        assert_eq!(fields[1].nonfinite, Some(f64::INFINITY));

        for (input, expected) in [
            (
                "outside: !!float .nan\nconfig: {grid: {placements: {A: {row: 1}}}}",
                None,
            ),
            (
                "outside: &tagged !!float '-.Inf'\nconfig: {grid: {placements: {A: {row: *tagged}}}}",
                Some(f64::NEG_INFINITY),
            ),
        ] {
            let captured = capture_grid_yaml(input);
            assert_eq!(captured.value, parse_yaml_value(input, 16));
            assert_eq!(captured.value.unwrap().get("outside"), Some(&Value::Null));
            let source = captured.grid_placements.unwrap();
            assert_eq!(
                source.entries[0].occurrences[0].fields[0].nonfinite,
                expected
            );
        }
        let input = "config: {grid: {placements: {A: {row: !!float +.nan}}}}";
        let captured = capture_grid_yaml(input);
        assert_eq!(captured.value, parse_yaml_value(input, 16));
        assert!(
            captured
                .value
                .unwrap_err()
                .contains("invalid YAML float scalar")
        );
        assert!(captured.grid_placements.is_none());
    }

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn comment_capture_limit_preserves_semantic_values_and_resource_limits() {
        let mut input = String::from("key: # first comment\n");
        input.push_str(&"# buffered comment\n".repeat(128));
        input.push_str("next:\n  value: true\n");
        assert_eq!(
            parse_yaml_value(&input, 16).expect("comments do not change YAML values"),
            json!({ "key": null, "next": { "value": true } })
        );

        for (depth, budget) in [(16, 64 * 1024), (1, 64 * 1024), (16, 8)] {
            let control = OperationControl::new();
            let expected =
                parse_yaml_value_with_limits_controlled(&input, 4096, depth, budget, &control)
                    .expect("active control");
            let captured = parse_yaml_controlled(
                &input,
                4096,
                depth,
                budget,
                Capture {
                    keys: true,
                    ..Capture::default()
                },
                &control,
            )
            .expect("active control");

            assert_eq!(captured.value, expected, "depth={depth}, budget={budget}");
            assert!(
                captured.keys.is_empty(),
                "partial evidence must be discarded"
            );
            assert!(
                !captured.rewrite_safe,
                "comments must not be lost by a rewrite"
            );
        }
    }

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn comment_capture_limit_does_not_hide_later_yaml_syntax_errors() {
        let mut input = String::from("key: # first comment\n");
        input.push_str(&"# buffered comment\n".repeat(128));
        input.push_str("next: [\n");
        let expected = parse_yaml_value(&input, 16).expect_err("unclosed sequence");
        let captured = capture_yaml(&input);

        assert_eq!(captured.value, Err(expected));
        assert!(captured.keys.is_empty());
        assert!(!captured.rewrite_safe);
    }

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn yaml_key_evidence_budget_drops_the_prefix_without_changing_values() {
        let input = "title: demo\nsequence:\n  mirrorActors: false\n";
        let expected = capture_yaml(input);
        assert_eq!(expected.keys.len(), 3);
        assert!(expected.rewrite_safe);

        let control = OperationControl::new();
        let mut insert_order = None;
        let capture = Capture {
            keys: true,
            insert_order: Some(InsertOrderCapture {
                request: YamlInsertOrderRequest {
                    routes: &[("sequence", "sequence")],
                    insert_key: "config",
                    max_bytes: 256,
                    max_depth: 16,
                },
                output: &mut insert_order,
            }),
            ..Capture::default()
        };
        let mut builder = capture.value_builder(input, 16, default_materialization_budget(input));
        builder.remaining_key_evidence_bytes =
            size_of::<YamlConfigKeyEvidence>() + YAML_KEY_PATH_SEGMENT_BYTES + "title".len();
        assert!(
            scan_yaml_events_controlled(input, &mut builder, &control)
                .unwrap()
                .is_ok()
        );
        assert_eq!(builder.remaining_key_evidence_bytes, 0);
        let captured = project_yaml_capture(input, builder, capture, &control).unwrap();
        assert_eq!(captured.value, expected.value);
        assert!(captured.keys.is_empty());
        assert!(!captured.rewrite_safe);
        assert_eq!(
            insert_order,
            Some(YamlInsertOrder::Captured(
                r#"{"sequence":{"mirrorActors":false}}"#.into()
            ))
        );
    }

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn key_evidence_does_not_flatten_mapping_paths_through_sequences() {
        let captured = capture_yaml(
            r#"
config:
  - lazyLoadedDiagrams: true
plain:
  lazyLoadedDiagrams: false
"#,
        );
        captured.value.expect("yaml parses");

        assert!(
            captured
                .keys
                .iter()
                .any(|key| key.path.matches(&["plain", "lazyLoadedDiagrams"]))
        );
        assert!(!captured.keys.iter().any(|key| {
            key.path.matches(&["config", "lazyLoadedDiagrams"])
                || key.path.matches(&["lazyLoadedDiagrams"])
        }));
    }

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn complex_mapping_keys_do_not_publish_descendant_config_paths() {
        let captured = capture_yaml(
            r#"
config:
  ? { flowchart: { htmlLabels: false } }
  : ignored
plain:
  htmlLabels: true
"#,
        );
        captured.value.expect("yaml parses");

        assert!(
            captured
                .keys
                .iter()
                .any(|key| key.path.matches(&["plain", "htmlLabels"]))
        );
        assert!(!captured.keys.iter().any(|key| {
            key.path.matches(&["config", "flowchart"])
                || key.path.matches(&["config", "flowchart", "htmlLabels"])
        }));
        assert!(!captured.rewrite_safe);
    }

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn alias_keys_and_values_do_not_publish_anchor_provenance_at_the_use_site() {
        let captured = capture_yaml(
            r#"
name: &key lazyLoadedDiagrams
? *key
: true
defaults: &defaults
  htmlLabels: false
config: *defaults
"#,
        );
        captured.value.expect("yaml aliases parse");

        assert!(captured.keys.iter().any(|key| key.path.matches(&["name"])));
        assert!(
            captured
                .keys
                .iter()
                .any(|key| key.path.matches(&["defaults", "htmlLabels"]))
        );
        assert!(
            captured
                .keys
                .iter()
                .any(|key| key.path.matches(&["config"]))
        );
        assert!(!captured.keys.iter().any(|key| {
            key.path.matches(&["lazyLoadedDiagrams"]) || key.path.matches(&["config", "htmlLabels"])
        }));
        assert!(!captured.rewrite_safe);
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
}
