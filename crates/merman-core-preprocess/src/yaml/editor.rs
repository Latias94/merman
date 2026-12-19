//! Editor key-evidence, frontmatter config-slot replacement, and insertion-order capture.

use crate::SourceConfigPath;
use crate::scan::controlled::ControlledScanCheckpoints;
use granit_parser::{Event, ScalarStyle, Span};
use merman_model::{OperationControl, OperationControlResult, SourceSpan};
use std::mem::size_of;
use std::ops::Range;
use std::sync::Arc;

use super::{MappingKey, Role, YamlValueBuilder, reserve_yaml_slot, yaml_key_span};

const YAML_KEY_PATH_SEGMENT_BYTES: usize = size_of::<String>() + 4 * size_of::<usize>();

#[derive(Debug)]
pub struct YamlConfigKeyEvidence {
    pub path: SourceConfigPath,
    pub span: Option<Range<usize>>,
    pub rewrite_safe: bool,
}

/// Selects the ordered roots to project for a proposed insertion.
pub struct YamlInsertOrderRequest<'a> {
    /// Source keys and destination names in the caller's precedence order.
    pub routes: &'a [(&'static str, &'static str)],
    /// Root key whose presence makes the insertion unnecessary.
    pub insert_key: &'static str,
    pub max_bytes: usize,
    pub max_depth: usize,
}

/// Order evidence for a YAML document that admits insertion of the requested key.
#[derive(Debug, Clone, PartialEq)]
pub enum YamlInsertOrder {
    /// The document is appendable and contains none of the requested routes.
    NoRoutes,
    /// The selected routes were projected into ordered JSON.
    Captured(Arc<str>),
    /// The selected routes exceeded the projection budget.
    ExceededBudget,
}

#[derive(Debug, Clone, PartialEq)]
pub struct YamlConfigReplacement {
    pub value_span: SourceSpan,
    pub ordered_config: Arc<str>,
    pub compatibility: YamlInsertOrder,
}

pub(super) struct InsertOrderCapture<'a> {
    pub(super) request: YamlInsertOrderRequest<'a>,
    pub(super) output: &'a mut Option<YamlInsertOrder>,
}

pub(super) struct YamlKeySource {
    pub(super) span: Option<Range<usize>>,
    pub(super) rewrite_safe: bool,
}

pub(super) fn yaml_key_span_is_rewrite_safe(
    input: &str,
    span: Span,
    style: ScalarStyle,
    decoded: &str,
) -> bool {
    yaml_key_span(input, span, style)
        .and_then(|range| input.get(range))
        .is_some_and(|source| source == decoded)
}

impl YamlValueBuilder {
    pub(super) fn take_capture(&mut self) -> (Vec<YamlConfigKeyEvidence>, bool) {
        (std::mem::take(&mut self.key_evidence), self.rewrite_safe)
    }

    pub(super) fn path_for_role(&self, role: &Role) -> Option<SourceConfigPath> {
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

    pub(super) fn record_mapping_key_evidence(
        &mut self,
        key: &mut MappingKey,
        source_addressable: bool,
    ) {
        if self.stack.len() > 1
            && let Some(slot) = &mut self.config_slot
            && (!source_addressable
                || !matches!(key, MappingKey::String { name, rewrite_safe: true, .. } if name != "<<"))
        {
            slot.reject_open_slot();
        }
        if !self.capture_keys {
            return;
        }
        let parent_path = self.stack.last().and_then(|frame| frame.path.clone());
        match (key, source_addressable, parent_path) {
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
}

pub(super) struct ConfigSlot {
    key_end: usize,
    value_end: Option<usize>,
    first_comment: Option<usize>,
    complete: bool,
    safe: bool,
}

impl ConfigSlot {
    pub(super) fn after_key(
        input: &str,
        span: Span,
        style: ScalarStyle,
        name: &str,
    ) -> Option<Self> {
        if span.start.col() != 0
            || span.start.line() != span.end.line()
            || !matches!(
                style,
                ScalarStyle::Plain { .. }
                    | ScalarStyle::SingleQuoted { .. }
                    | ScalarStyle::DoubleQuoted { .. }
            )
            || !yaml_key_span_is_rewrite_safe(input, span, style, name)
        {
            return None;
        }
        let key_end = span.end.byte_offset()?;
        Some(Self {
            key_end,
            value_end: None,
            first_comment: None,
            complete: false,
            safe: true,
        })
    }

    pub(super) fn observe(&mut self, event: &Event<'_>, span: Span, nested: bool) {
        if self.complete || !self.safe {
            return;
        }
        match event {
            Event::Comment { .. } => {
                if let Some(offset) = span.start.byte_offset() {
                    self.first_comment =
                        Some(self.first_comment.map_or(offset, |first| first.min(offset)));
                } else {
                    self.safe = false;
                }
                return;
            }
            Event::Alias { .. } => self.safe = false,
            Event::Scalar {
                style,
                anchor_id,
                tag,
                ..
            } => {
                self.safe &= *anchor_id == 0
                    && tag.is_none()
                    && !matches!(
                        style,
                        ScalarStyle::Literal { .. } | ScalarStyle::Folded { .. }
                    )
                    && !(nested && span.is_empty());
            }
            Event::SequenceStart { anchor_id, tag, .. }
            | Event::MappingStart { anchor_id, tag, .. } => {
                self.safe &= *anchor_id == 0 && tag.is_none();
            }
            Event::SequenceEnd { .. } | Event::MappingEnd { .. } => {}
            _ => return,
        }
        if !span.is_empty() {
            if let Some(end) = span.end.byte_offset() {
                self.value_end = Some(self.value_end.map_or(end, |previous| previous.max(end)));
            } else {
                self.safe = false;
            }
        }
    }

    pub(super) fn reject_open_slot(&mut self) {
        if !self.complete {
            self.safe = false;
        }
    }

    pub(super) fn finish(&mut self) {
        self.complete = true;
    }

    pub(super) fn span_controlled(
        &self,
        input: &str,
        control: &OperationControl,
    ) -> OperationControlResult<Option<SourceSpan>> {
        if !self.complete || !self.safe {
            return Ok(None);
        }
        let Some(after_key) = input.get(self.key_end..) else {
            return Ok(None);
        };
        let mut checkpoints = ControlledScanCheckpoints::new(control)?;
        let mut start = self.key_end;
        for byte in after_key.bytes() {
            checkpoints.scanned(1)?;
            match byte {
                b' ' | b'\t' => start += 1,
                b':' => break,
                _ => return Ok(None),
            }
        }
        if input.as_bytes().get(start) != Some(&b':') {
            return Ok(None);
        }
        start += 1;
        let mut end = self.value_end.unwrap_or(start);
        if start > end || self.first_comment.is_some_and(|offset| offset < end) {
            return Ok(None);
        }
        let Some(suffix) = input.get(end..) else {
            return Ok(None);
        };
        for byte in suffix.bytes() {
            checkpoints.scanned(1)?;
            match byte {
                b' ' | b'\t' => end += 1,
                b'\n' | b'\r' => break,
                _ => return Ok(None),
            }
        }
        checkpoints.finish()?;
        Ok(Some(SourceSpan::new(start, end)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::yaml::{
        Capture, NodeId, YAML_PARSER_MAX_INPUT_BYTES, YamlNode, YamlValueCapture,
        default_materialization_budget, parse_yaml_controlled,
        parse_yaml_frontmatter_capture_controlled, parse_yaml_value,
        parse_yaml_value_with_limits_controlled, project_yaml_capture, scan_yaml_events_controlled,
    };
    use merman_model::json::drop_value_nonrecursive;
    use serde_json::json;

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
    fn comment_capture_limit_preserves_semantic_values_and_resource_limits() {
        let overflow = granit_parser::Options::default().max_buffered_comment_events + 32;
        let mut input = String::from("key: # first comment\n");
        input.push_str(&"#\n".repeat(overflow));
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

    #[test]
    fn comment_capture_limit_does_not_hide_later_yaml_syntax_errors() {
        let overflow = granit_parser::Options::default().max_buffered_comment_events + 32;
        let mut input = String::from("key: # first comment\n");
        input.push_str(&"#\n".repeat(overflow));
        input.push_str("next: [\n");
        let expected = parse_yaml_value(&input, 16).expect_err("unclosed sequence");
        let captured = capture_yaml(&input);

        assert_eq!(captured.value, Err(expected));
        assert!(captured.keys.is_empty());
        assert!(!captured.rewrite_safe);
    }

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
}
