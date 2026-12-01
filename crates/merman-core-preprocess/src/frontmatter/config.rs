//! Frontmatter decoding from fenced source to fields and construct-local evidence.

use super::{
    FrontmatterBlockLocation, FrontmatterByteSpan, dedent_frontmatter_body_controlled,
    find_physical_line_ending_controlled, frontmatter_fields_from_yaml_value,
    frontmatter_has_prefix_controlled, locate_frontmatter_block_controlled,
};
#[cfg(feature = "yaml-editor")]
use crate::config_order::{JSON_ESCAPE_EXPANSION, MAX_CONFIG_REWRITE_DEPTH, ordered_yaml_json};
#[cfg(feature = "yaml-editor")]
use crate::directives::MAX_DIRECTIVE_CONFIG_PARSE_BYTES;
use crate::scan::controlled::ControlledScanCheckpoints;
use crate::yaml::GridPlacementsSource;
#[cfg(feature = "yaml-editor")]
use crate::yaml::{
    YamlConfigKeyEvidence, YamlConfigReplacement, YamlInsertOrder, YamlInsertOrderRequest,
};
use crate::{MappedSource, SourceEdit};
use merman_model::SourceSpan;
use merman_model::config::MermaidConfig;
use merman_model::family::FAMILY_CATALOG;
#[cfg(feature = "yaml-editor")]
use merman_model::json::ordered::OrderedJson;
use merman_model::json::{clone_value_nonrecursive, drop_value_nonrecursive};
use merman_model::{MAX_DIAGRAM_NESTING_DEPTH, OperationControl, OperationControlResult};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

/// One frontmatter block. Ranges address the input to this reader, before outer source mapping.
pub struct DecodedFrontmatter<'a> {
    pub full: FrontmatterByteSpan,
    pub result: Result<FrontmatterFields, String>,
    /// Scanner error range in the input to this decoder.
    pub error_span: Option<SourceSpan>,
    /// Grid placement order and key ranges in this decoder's input.
    pub grid_placements: Option<GridPlacementsSource>,
    #[cfg(feature = "yaml-editor")]
    pub body: FrontmatterByteSpan,
    #[cfg(feature = "yaml-editor")]
    pub keys: Vec<YamlConfigKeyEvidence>,
    #[cfg(feature = "yaml-editor")]
    pub rewrite_safe: bool,
    #[cfg(feature = "yaml-editor")]
    pub insert_order: Option<YamlInsertOrder>,
    #[cfg(feature = "yaml-editor")]
    pub config_replacement: Option<YamlConfigReplacement>,
    pub indent: &'a str,
}

pub struct FrontmatterFields {
    pub fields: Map<String, Value>,
    pub title: Option<String>,
    pub display_mode: Option<String>,
}

impl FrontmatterFields {
    pub fn config(&self) -> Option<&Value> {
        self.fields
            .get("config")
            .filter(|value| frontmatter_truthy(value))
    }

    /// Projects Merman's root-level compatibility fields, then merges Mermaid's `config` value.
    pub fn project_config_values(&self) -> MermaidConfig {
        let mut config = MermaidConfig::empty_object();
        for (namespace, value) in routed_frontmatter_values(|key| self.fields.get(key)) {
            config.set_value(namespace, clone_value_nonrecursive(value));
        }
        self.merge_explicit_config(config)
    }

    /// Moves routed values into the projected config when the caller can discard the original fields.
    pub fn take_config_values(&mut self) -> MermaidConfig {
        let control = OperationControl::new();
        self.take_config_values_controlled(&control)
            .expect("a private frontmatter control cannot be cancelled")
    }

    /// Controlled variant of [`Self::take_config_values`].
    pub fn take_config_values_controlled(
        &mut self,
        control: &OperationControl,
    ) -> OperationControlResult<MermaidConfig> {
        control.checkpoint()?;
        let mut config = MermaidConfig::empty_object();
        let routes = frontmatter_config_routes();
        let mut has_routed = false;
        if self.fields.len() < routes.len() {
            let route_index = frontmatter_config_route_index();
            let mut matched = Vec::new();
            for (index, key) in self.fields.keys().enumerate() {
                if index != 0 && index.is_multiple_of(64) {
                    control.checkpoint()?;
                }
                if let Some(&entry) = route_index.get(key.as_str()) {
                    matched.push(entry);
                }
            }
            if matched.len() > 1 {
                matched.sort_unstable_by_key(|&(order, _, _)| order);
            }
            for (index, &(_, key, namespace)) in matched.iter().enumerate() {
                if index != 0 && index.is_multiple_of(64) {
                    control.checkpoint()?;
                }
                let value = self
                    .fields
                    .get_mut(key)
                    .expect("matched frontmatter key exists");
                config.set_value(namespace, std::mem::take(value));
                has_routed = true;
            }
        } else {
            for (index, &(key, namespace)) in routes.iter().enumerate() {
                if index != 0 && index.is_multiple_of(64) {
                    control.checkpoint()?;
                }
                let Some(value) = self.fields.get_mut(key) else {
                    continue;
                };
                config.set_value(namespace, std::mem::take(value));
                has_routed = true;
            }
        }
        if !has_routed {
            let Some(explicit) = self.config() else {
                return Ok(config);
            };
            if let Value::Object(map) = explicit
                && can_move_config_object_verbatim(map, control)?
            {
                let moved = self
                    .fields
                    .remove("config")
                    .expect("checked frontmatter config exists");
                return Ok(MermaidConfig::from_value(moved));
            }
        }
        self.merge_explicit_config_controlled(config, control)
    }

    fn merge_explicit_config(&self, mut config: MermaidConfig) -> MermaidConfig {
        if let Some(value) = self.config() {
            config.deep_merge(value);
        }
        config
    }

    fn merge_explicit_config_controlled(
        &self,
        mut config: MermaidConfig,
        control: &OperationControl,
    ) -> OperationControlResult<MermaidConfig> {
        if let Some(value) = self.config() {
            config.deep_merge_controlled(value, control)?;
        }
        Ok(config)
    }
}

/// Decodes a frontmatter block using the standard YAML limits.
pub fn decode_frontmatter_controlled<'a>(
    input: &'a str,
    control: &OperationControl,
) -> OperationControlResult<Option<DecodedFrontmatter<'a>>> {
    decode_frontmatter_impl(
        input,
        #[cfg(feature = "yaml-editor")]
        false,
        control,
    )
}

/// Also captures key ranges and insertion order from the same YAML parse.
#[cfg(feature = "yaml-editor")]
pub fn decode_frontmatter_with_evidence_controlled<'a>(
    input: &'a str,
    control: &OperationControl,
) -> OperationControlResult<Option<DecodedFrontmatter<'a>>> {
    decode_frontmatter_impl(input, true, control)
}

fn decode_frontmatter_impl<'a>(
    input: &'a str,
    #[cfg(feature = "yaml-editor")] capture_keys: bool,
    control: &OperationControl,
) -> OperationControlResult<Option<DecodedFrontmatter<'a>>> {
    control.checkpoint()?;
    let Some(location) = locate_frontmatter_block_controlled(input, control)? else {
        return Ok(None);
    };
    let body = &input[location.body.start..location.body.end];
    #[cfg(not(feature = "yaml-editor"))]
    let capture_keys = false;
    let yaml_input =
        dedented_frontmatter_yaml_input_controlled(body, location.indent, capture_keys, control)?;
    control.checkpoint()?;
    #[cfg(feature = "yaml-editor")]
    let (mut captured, insert_order) = {
        let insert_order_request = capture_keys.then(|| YamlInsertOrderRequest {
            routes: frontmatter_config_routes(),
            insert_key: "config",
            max_bytes: JSON_ESCAPE_EXPANSION * MAX_DIRECTIVE_CONFIG_PARSE_BYTES,
            max_depth: MAX_CONFIG_REWRITE_DEPTH,
        });
        crate::yaml::parse_yaml_frontmatter_capture_controlled(
            yaml_input.text(),
            MAX_DIAGRAM_NESTING_DEPTH,
            &["title", "displayMode"],
            insert_order_request,
            control,
        )?
    };
    #[cfg(not(feature = "yaml-editor"))]
    let mut captured = crate::yaml::parse_yaml_frontmatter_capture_controlled(
        yaml_input.text(),
        MAX_DIAGRAM_NESTING_DEPTH,
        &["title", "displayMode"],
        control,
    )?;
    #[cfg(feature = "yaml-editor")]
    let keys = captured
        .keys
        .into_iter()
        .map(|mut key| {
            // The outer source edit map is applied by the caller.
            let mapped = key.span.take().and_then(|span| {
                map_frontmatter_yaml_span_to_preprocessed_source(
                    &yaml_input,
                    location.body.start,
                    span,
                )
            });
            let (span, exact) = mapped.map_or((None, false), |(span, exact)| {
                (Some(span.start..span.end), exact)
            });
            key.span = span;
            key.rewrite_safe &= exact;
            key
        })
        .collect();
    #[cfg(feature = "yaml-editor")]
    let config_replacement = captured
        .config_replacement
        .take()
        .and_then(|mut replacement| {
            let span = yaml_input.try_map_enclosing_span_to_body(replacement.value_span)?;
            let start = location.body.start.checked_add(span.start)?;
            let end = location.body.start.checked_add(span.end)?;
            replacement.value_span = SourceSpan::new(start, end);
            Some(replacement)
        });

    let error_span = match captured.error_span {
        Some(span) => {
            let mapped = frontmatter_source_mapping(&yaml_input, body, location, control)?;
            mapped
                .as_ref()
                .unwrap_or(&yaml_input)
                .try_map_span_to_body(span)
                .map(|span| {
                    SourceSpan::new(
                        location.body.start + span.start,
                        location.body.start + span.end,
                    )
                })
        }
        None => None,
    };
    let result = match frontmatter_fields_from_yaml_value(captured.value) {
        Ok(fields) => {
            if let Err(cancelled) = control.checkpoint() {
                drop_value_nonrecursive(Value::Object(fields));
                return Err(cancelled);
            }
            let title = frontmatter_text(
                fields.get("title"),
                captured.collection_text.remove("title"),
            );
            let display_mode = frontmatter_text(
                fields.get("displayMode"),
                captured.collection_text.remove("displayMode"),
            );
            Ok(FrontmatterFields {
                fields,
                title,
                display_mode,
            })
        }
        Err(message) => Err(message),
    };
    let mut grid_placements = captured.grid_placements;
    if let Some(placements) = &mut grid_placements
        && let Err(cancelled) =
            map_grid_placement_spans_controlled(placements, &yaml_input, body, location, control)
    {
        if let Ok(fields) = result {
            drop_value_nonrecursive(Value::Object(fields.fields));
        }
        return Err(cancelled);
    }
    Ok(Some(DecodedFrontmatter {
        full: location.full,
        #[cfg(feature = "yaml-editor")]
        body: location.body,
        indent: location.indent,
        #[cfg(feature = "yaml-editor")]
        keys,
        #[cfg(feature = "yaml-editor")]
        rewrite_safe: captured.rewrite_safe,
        #[cfg(feature = "yaml-editor")]
        insert_order,
        #[cfg(feature = "yaml-editor")]
        config_replacement,
        grid_placements,
        result,
        error_span,
    }))
}

fn routed_frontmatter_values<T>(
    lookup: impl Fn(&str) -> Option<T>,
) -> impl Iterator<Item = (&'static str, T)> {
    frontmatter_config_routes()
        .iter()
        .filter_map(move |&(key, namespace)| lookup(key).map(|value| (namespace, value)))
}

fn frontmatter_config_route_index()
-> &'static HashMap<&'static str, (usize, &'static str, &'static str)> {
    static INDEX: OnceLock<HashMap<&'static str, (usize, &'static str, &'static str)>> =
        OnceLock::new();
    INDEX.get_or_init(|| {
        let routes = frontmatter_config_routes();
        let mut map = HashMap::with_capacity(routes.len());
        for (order, &(key, namespace)) in routes.iter().enumerate() {
            debug_assert_ne!(key, "config", "explicit config must not appear in routes");
            let previous = map.insert(key, (order, key, namespace));
            debug_assert!(
                previous.is_none(),
                "frontmatter route key `{key}` must be unique"
            );
        }
        map
    })
}

/// Returns `true` when moving `map` directly into `MermaidConfig` produces the exact same
/// result as `MermaidConfig::empty_object().deep_merge_controlled(&Value::Object(map))`.
///
/// Under Mermaid's `assignWithDepth(2)`:
/// - `null` members are ignored at depths 0 and 1, while preserved verbatim at depth >= 2;
/// - arrays of length > 1 deduplicate JSON primitives at depths 0 and 1, while arrays of
///   length <= 1 and any depth >= 2 subtree are assigned verbatim by `shallow_assign`.
fn can_move_config_object_verbatim(
    map: &Map<String, Value>,
    control: &OperationControl,
) -> OperationControlResult<bool> {
    let mut visited = 0usize;
    for value in map.values() {
        if visited.is_multiple_of(64) {
            control.checkpoint()?;
        }
        visited = visited.saturating_add(1);
        match value {
            Value::Null => return Ok(false),
            Value::Array(items) if items.len() > 1 => return Ok(false),
            Value::Object(section) => {
                for nested in section.values() {
                    if visited.is_multiple_of(64) {
                        control.checkpoint()?;
                    }
                    visited = visited.saturating_add(1);
                    match nested {
                        Value::Null => return Ok(false),
                        Value::Array(items) if items.len() > 1 => return Ok(false),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Ok(true)
}

/// Root-level compatibility keys in assignment order, before the explicit `config` merge.
pub fn frontmatter_config_routes() -> &'static [(&'static str, &'static str)] {
    static ROUTES: OnceLock<Vec<(&'static str, &'static str)>> = OnceLock::new();
    ROUTES.get_or_init(|| {
        let mut aliases: Vec<_> = FAMILY_CATALOG
            .iter()
            .flat_map(|family| {
                family.variants.iter().filter_map(|variant| {
                    variant.frontmatter_alias_order.map(|order| {
                        let namespace = family
                            .config
                            .expect("config aliases require a family namespace")
                            .namespace;
                        (order, (variant.id, namespace))
                    })
                })
            })
            .collect();
        aliases.sort_by_key(|(order, _)| *order);
        aliases
            .into_iter()
            .map(|(_, route)| route)
            .chain(
                frontmatter_config_namespaces()
                    .iter()
                    .map(|&key| (key, key)),
            )
            .collect()
    })
}

pub fn frontmatter_config_namespaces() -> &'static [&'static str] {
    static NAMESPACES: OnceLock<Vec<&'static str>> = OnceLock::new();
    NAMESPACES
        .get_or_init(|| {
            let mut namespaces: Vec<_> = FAMILY_CATALOG
                .iter()
                .filter_map(|family| {
                    family
                        .config
                        .map(|config| (config.frontmatter_order, config.namespace))
                })
                .collect();
            namespaces.sort_by_key(|(order, _)| *order);
            namespaces
                .into_iter()
                .map(|(_, namespace)| namespace)
                .collect()
        })
        .as_slice()
}

enum FrontmatterYamlInput<'a> {
    Plain(Cow<'a, str>),
    Mapped(Box<MappedSource<'a>>),
}

impl FrontmatterYamlInput<'_> {
    fn text(&self) -> &str {
        match self {
            Self::Plain(text) => text.as_ref(),
            Self::Mapped(source) => source.text(),
        }
    }

    fn try_map_span_to_body(&self, span: SourceSpan) -> Option<SourceSpan> {
        match self {
            Self::Plain(_) => Some(span),
            Self::Mapped(source) => source.try_map_span(span),
        }
    }

    #[cfg(feature = "yaml-editor")]
    fn try_map_enclosing_span_to_body(&self, span: SourceSpan) -> Option<SourceSpan> {
        match self {
            Self::Plain(_) => Some(span),
            Self::Mapped(source) => source.try_map_enclosing_span(span),
        }
    }
}

#[cfg(feature = "yaml-editor")]
fn map_frontmatter_yaml_span_to_preprocessed_source(
    yaml_input: &FrontmatterYamlInput<'_>,
    body_start: usize,
    span: std::ops::Range<usize>,
) -> Option<(SourceSpan, bool)> {
    let parser_span = SourceSpan::new(span.start, span.end);
    let exact = yaml_input.try_map_span_to_body(parser_span);
    let body_span = exact.or_else(|| yaml_input.try_map_enclosing_span_to_body(parser_span))?;
    Some((
        SourceSpan::new(
            body_start.checked_add(body_span.start)?,
            body_start.checked_add(body_span.end)?,
        ),
        exact.is_some(),
    ))
}

fn frontmatter_source_mapping<'a>(
    yaml_input: &FrontmatterYamlInput<'_>,
    body: &'a str,
    location: FrontmatterBlockLocation<'a>,
    control: &OperationControl,
) -> OperationControlResult<Option<FrontmatterYamlInput<'a>>> {
    if !location.indent.is_empty() && matches!(yaml_input, FrontmatterYamlInput::Plain(_)) {
        dedented_frontmatter_yaml_input_controlled(body, location.indent, true, control).map(Some)
    } else {
        Ok(None)
    }
}

fn map_grid_placement_spans_controlled(
    placements: &mut GridPlacementsSource,
    yaml_input: &FrontmatterYamlInput<'_>,
    body: &str,
    location: FrontmatterBlockLocation<'_>,
    control: &OperationControl,
) -> OperationControlResult<()> {
    let mapped = frontmatter_source_mapping(yaml_input, body, location, control)?;
    let source = mapped.as_ref().unwrap_or(yaml_input);
    for (index, span) in placements.key_spans_mut().enumerate() {
        if index.is_multiple_of(64) {
            control.checkpoint()?;
        }
        *span = span.take().and_then(|range| {
            let span = source.try_map_span_to_body(SourceSpan::new(range.start, range.end))?;
            Some(
                location.body.start.checked_add(span.start)?
                    ..location.body.start.checked_add(span.end)?,
            )
        });
    }
    Ok(())
}

fn dedented_frontmatter_yaml_input_controlled<'a>(
    body: &'a str,
    indent: &str,
    capture_mapping: bool,
    control: &OperationControl,
) -> OperationControlResult<FrontmatterYamlInput<'a>> {
    if !capture_mapping {
        return dedent_frontmatter_body_controlled(body, indent, control)
            .map(FrontmatterYamlInput::Plain);
    }
    if indent.is_empty() {
        control.checkpoint()?;
        return Ok(FrontmatterYamlInput::Plain(Cow::Borrowed(body)));
    }

    let mut source = MappedSource::new_controlled(body, true, control)?;
    let mut checkpoints = ControlledScanCheckpoints::new(control)?;
    let mut edits = Vec::new();
    let mut line_start = 0usize;
    loop {
        let line_ending = find_physical_line_ending_controlled(body, line_start, &mut checkpoints)?;
        let (line_end, next_line_start) = line_ending.unwrap_or((body.len(), body.len()));
        let line = &body[line_start..line_end];
        if frontmatter_has_prefix_controlled(line, indent, &mut checkpoints)? {
            edits.push(SourceEdit::delete(line_start..line_start + indent.len()));
        }
        if line_ending.is_none() || next_line_start == body.len() {
            break;
        }
        line_start = next_line_start;
    }
    checkpoints.finish()?;
    source.apply_edits(edits, control)?;
    Ok(FrontmatterYamlInput::Mapped(Box::new(source)))
}

pub fn parse_frontmatter_yaml_fields(input: &str) -> Result<Map<String, Value>, String> {
    let control = OperationControl::new();
    parse_frontmatter_yaml_fields_controlled(input, &control)
        .expect("a private parse control cannot be cancelled")
}

/// Parses frontmatter YAML fields while observing cooperative cancellation.
pub fn parse_frontmatter_yaml_fields_controlled(
    input: &str,
    control: &OperationControl,
) -> OperationControlResult<Result<Map<String, Value>, String>> {
    let parsed =
        crate::yaml::parse_yaml_value_controlled(input, MAX_DIAGRAM_NESTING_DEPTH, control)?;
    Ok(frontmatter_fields_from_yaml_value(parsed))
}

fn frontmatter_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|value| value != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn frontmatter_text(value: Option<&Value>, collection: Option<String>) -> Option<String> {
    match value.filter(|value| frontmatter_truthy(value))? {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        Value::Null => None,
        Value::Array(_) | Value::Object(_) => collection,
    }
}

/// Reads bounded order evidence emitted by the frontmatter decoder.
#[cfg(feature = "yaml-editor")]
pub fn parse_frontmatter_order_json(json: &str) -> Option<OrderedJson> {
    if json.len() > JSON_ESCAPE_EXPANSION * MAX_DIRECTIVE_CONFIG_PARSE_BYTES {
        return None;
    }
    ordered_yaml_json(json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frontmatter_value_projection_replaces_aliases_before_merging_explicit_config() {
        let input = concat!(
            "---\n",
            "flowchart: {keep: canonical, items: [a, {z: 1}]}\n",
            "flowchart-elk: {elkOnly: true}\n",
            "flowchart-v2: {v2Only: true}\n",
            "agentflow: {keep: repeated route}\n",
            "config:\n",
            "  flowchart: {items: [a, {z: 1}, b], curve: linear}\n",
            "  fontFamily: Test Font\n",
            "  gantt: {displayMode: configured}\n",
            "displayMode: root\n",
            "---\n",
        );
        let mut fields = decode_frontmatter_controlled(input, &OperationControl::new())
            .unwrap()
            .unwrap()
            .result
            .unwrap();
        let borrowed = fields.project_config_values();
        assert_eq!(
            borrowed.as_value(),
            &json!({
                "agentflow": {"keep": "repeated route"},
                "flowchart": {"keep": "canonical", "items": ["a", {"z": 1}, {"z": 1}, "b"], "curve": "linear"},
                "fontFamily": "Test Font",
                "gantt": {"displayMode": "configured"},
            })
        );
        assert_eq!(fields.display_mode.as_deref(), Some("root"));
        assert_eq!(fields.fields["flowchart"]["items"], json!(["a", {"z": 1}]));
        let original = fields.fields["flowchart"]["keep"]
            .as_str()
            .unwrap()
            .as_ptr();
        let taken = fields.take_config_values();
        assert_eq!(
            serde_json::to_vec(taken.as_value()).unwrap(),
            serde_json::to_vec(borrowed.as_value()).unwrap(),
        );
        assert_eq!(taken.get_str("flowchart.keep").unwrap().as_ptr(), original);
    }

    #[test]
    fn frontmatter_config_routes_have_unique_keys_without_explicit_config() {
        let routes = frontmatter_config_routes();
        let index = frontmatter_config_route_index();
        assert_eq!(routes.len(), index.len());
        assert!(!index.contains_key("config"));
        assert_eq!(
            routes
                .iter()
                .filter(|&&(key, _)| key == "agentflow")
                .count(),
            1
        );
    }

    #[test]
    fn take_config_values_moves_clean_config_object_without_cloning() {
        let input = concat!(
            "---\n",
            "title: Zero Clone\n",
            "config:\n",
            "  theme: forest\n",
            "  flowchart:\n",
            "    curve: basis\n",
            "    subGraphTitleMargin:\n",
            "      top: null\n",
            "      tags: [dup, dup]\n",
            "  single: [only]\n",
            "---\n",
        );
        let mut fields = decode_frontmatter_controlled(input, &OperationControl::new())
            .unwrap()
            .unwrap()
            .result
            .unwrap();
        let borrowed = fields.project_config_values();
        let theme_ptr = fields.fields["config"]["theme"].as_str().unwrap().as_ptr();
        let curve_ptr = fields.fields["config"]["flowchart"]["curve"]
            .as_str()
            .unwrap()
            .as_ptr();

        let taken = fields.take_config_values();
        assert_eq!(taken.as_value(), borrowed.as_value());
        assert_eq!(taken.get_str("theme").unwrap().as_ptr(), theme_ptr);
        assert_eq!(
            taken.get_str("flowchart.curve").unwrap().as_ptr(),
            curve_ptr
        );
        assert_eq!(
            taken.get_dotted_path("flowchart.subGraphTitleMargin.top"),
            Some(&Value::Null)
        );
        assert_eq!(
            taken.get_dotted_path("flowchart.subGraphTitleMargin.tags"),
            Some(&json!(["dup", "dup"]))
        );
    }

    #[test]
    fn take_config_values_preserves_assign_with_depth_quirks_for_nulls_and_arrays() {
        for input in [
            "---\nconfig:\n  theme: null\n  flowchart:\n    padding: null\n    curve: linear\n---\n",
            "---\nconfig:\n  secure: [a, a, b]\n  flowchart:\n    tags: [1, 1.0, 2]\n---\n",
            "---\nconfig:\n  - theme: dark\n  - flowchart: { padding: 12 }\n---\n",
            "---\nconfig: true\n---\n",
        ] {
            let mut fields = decode_frontmatter_controlled(input, &OperationControl::new())
                .unwrap()
                .unwrap()
                .result
                .unwrap();
            let borrowed = fields.project_config_values();
            let taken = fields.take_config_values();
            assert_eq!(taken.as_value(), borrowed.as_value(), "{input:?}");
        }
    }

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn frontmatter_order_projection_keeps_winning_members_in_authored_order() {
        let input = concat!(
            "---\n",
            "sequence: {actorMargin: 12}\n",
            "flowchart: {z: true, a: false}\n",
            "flowchart-elk: {elkOnly: true}\n",
            "flowchart-v2: {v2Only: true}\n",
            "config: {flowchart: {fromConfig: true}, theme: dark}\n",
            "---\n",
        );
        let replacement =
            decode_frontmatter_with_evidence_controlled(input, &OperationControl::new())
                .unwrap()
                .unwrap()
                .config_replacement
                .unwrap();
        let YamlInsertOrder::Captured(order) = replacement.compatibility else {
            panic!("missing compatibility order");
        };
        assert_eq!(
            order.as_ref(),
            r#"{"flowchart":{"z":true,"a":false},"sequence":{"actorMargin":12}}"#
        );
        assert_eq!(
            parse_frontmatter_order_json(&replacement.ordered_config)
                .unwrap()
                .value["theme"],
            "dark"
        );
    }

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn config_replacement_range_stops_before_the_next_root_field() {
        for value in ["", "  ", " {}", " null", "\r\n    theme: dark"] {
            let input =
                format!("  ---\r\n  'config':{value}\r\n  # keep\r\n  title: 🚀\r\n  ---\r\n");
            let replacement =
                decode_frontmatter_with_evidence_controlled(&input, &OperationControl::new())
                    .unwrap()
                    .unwrap()
                    .config_replacement
                    .expect(value);
            let start = input.find("':").unwrap() + 2;
            assert_eq!(
                replacement.value_span,
                SourceSpan::new(start, start + value.len()),
                "{input:?}"
            );
        }
    }

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn config_replacement_does_not_discard_local_yaml_structure() {
        for value in [
            " &anchor {theme: dark}",
            " !!map {theme: dark}",
            "\n  theme: dark # local note",
            "\n  # local note\n  theme: dark",
            "\n  theme: |-\n    dark",
            "\n  ? [one, two]\n  : ignored",
            "\n  fontFamily: *font",
            "\n  items:\n    - true\n    -",
        ] {
            let input = format!("---\nfont: &font serif\nconfig:{value}\ntitle: Kept\n---\n");
            let decoded =
                decode_frontmatter_with_evidence_controlled(&input, &OperationControl::new())
                    .unwrap()
                    .unwrap();
            assert!(decoded.result.is_ok(), "{input:?}");
            assert!(decoded.config_replacement.is_none(), "{input:?}");
        }
    }

    #[test]
    fn grid_frontmatter_keeps_order_slots_and_indented_utf8_source_ranges() {
        let input = concat!(
            "\u{2003}---\r\n",
            "\u{2003}title: 🚀\r\n",
            "\u{2003}grid: { placements: { outside: {} } }\r\n",
            "\u{2003}config:\r\n",
            "\u{2003}  grid:\r\n",
            "\u{2003}    placements:\r\n",
            "\u{2003}      'z.🚀[1]': [null, { column: 0.5, 'row': -4 }, [], {}]\r\n",
            "\u{2003}      a: { row: 3, column: 2 }\r\n",
            "\u{2003}---\r\n",
            "flowchart LR\r\n"
        );
        let check = |decoded: DecodedFrontmatter<'_>| {
            let result = decoded.result.ok().unwrap();
            let placements = decoded.grid_placements.unwrap();
            assert_eq!(
                placements.key_span.unwrap().start,
                input.rfind("placements:").unwrap()
            );
            assert_eq!(
                placements
                    .entries
                    .iter()
                    .map(|entry| entry.id.as_str())
                    .collect::<Vec<_>>(),
                ["z.🚀[1]", "a"]
            );
            let entry = &placements.entries[0];
            assert_eq!(&input[entry.key_span.clone().unwrap()], "z.🚀[1]");
            let slots = &entry.occurrences;
            assert_eq!(
                slots.iter().map(|slot| slot.index).collect::<Vec<_>>(),
                [Some(1), Some(3)]
            );
            assert!(slots[1].fields.is_empty());
            let fields = &slots[0].fields;
            assert_eq!(
                fields
                    .iter()
                    .map(|field| field.name.as_str())
                    .collect::<Vec<_>>(),
                ["column", "row"]
            );
            assert_eq!(&input[fields[0].key_span.clone().unwrap()], "column");
            assert_eq!(&input[fields[1].key_span.clone().unwrap()], "row");
            assert_eq!(
                fields[1].key_span.as_ref().unwrap().start,
                input.find("'row'").unwrap() + 1
            );
            let values = &result.config().unwrap()["grid"]["placements"][&entry.id];
            assert_eq!(values[1]["column"], 0.5);
            assert!(values[0].is_null());
            assert_eq!(placements.entries[1].occurrences[0].index, None);
        };
        let control = OperationControl::new();
        check(
            decode_frontmatter_controlled(input, &control)
                .unwrap()
                .unwrap(),
        );
        #[cfg(feature = "yaml-editor")]
        check(
            decode_frontmatter_with_evidence_controlled(input, &control)
                .unwrap()
                .unwrap(),
        );
    }

    #[test]
    fn grid_frontmatter_alias_keeps_order_with_the_local_id_as_span_fallback() {
        let input = concat!(
            "---\n",
            "template: &placement { column: 1, row: 2 }\n",
            "config: {grid: {placements: {service: *placement}}}\n",
            "---\n",
            "flowchart LR\n"
        );
        let decoded = decode_frontmatter_controlled(input, &OperationControl::new())
            .unwrap()
            .unwrap();
        let entry = &decoded.grid_placements.unwrap().entries[0];
        assert_eq!(&input[entry.key_span.clone().unwrap()], "service");
        let fields = &entry.occurrences[0].fields;
        assert_eq!(
            fields
                .iter()
                .map(|field| field.name.as_str())
                .collect::<Vec<_>>(),
            ["column", "row"]
        );
        assert!(fields.iter().all(|field| field.key_span.is_none()));
        assert_eq!(
            decoded.result.ok().unwrap().config().unwrap()["grid"]["placements"]["service"]["row"],
            2
        );
    }

    #[test]
    fn grid_frontmatter_errors_publish_no_order_or_spans() {
        let raw = "---\nconfig: {grid: {placements: {A: {row: 1, row: 2}}}}\n---\nflowchart LR\n";
        let decoded = decode_frontmatter_controlled(raw, &OperationControl::new())
            .unwrap()
            .unwrap();
        assert!(decoded.result.is_err());
        assert!(decoded.grid_placements.is_none());
    }

    #[cfg(feature = "yaml-editor")]
    #[test]
    fn indented_frontmatter_keys_address_the_original_utf8_bytes() {
        let input = concat!(
            "\u{2003}---\r\n",
            "\u{2003}title: [🚀, café]\r\n",
            "\u{2003}config:\r\n",
            "\u{2003}  café: true\r\n",
            "\u{2003}---\r\n",
            "sequenceDiagram\r\n",
        );
        let control = OperationControl::new();
        let plain = decode_frontmatter_controlled(input, &control)
            .unwrap()
            .unwrap();
        let rich = decode_frontmatter_with_evidence_controlled(input, &control)
            .unwrap()
            .unwrap();
        assert!(plain.keys.is_empty());
        assert_eq!(plain.full, rich.full);
        assert_eq!(
            plain.result.unwrap().fields,
            rich.result.as_ref().unwrap().fields
        );
        assert_eq!(
            rich.result.unwrap().title.as_deref(),
            Some(r#"["🚀","café"]"#)
        );
        let key = rich
            .keys
            .iter()
            .find(|key| key.path.matches(&["config", "café"]))
            .unwrap();
        let span = key.span.clone().unwrap();
        assert_eq!(&input[span.clone()], "café");
        assert_eq!(span.start, input.rfind("café").unwrap());
        assert!(key.rewrite_safe);
    }
}
