use crate::context::CompletionQuery;
use crate::snapshot::{DocumentSnapshot, FenceSnapshot};
use crate::structure::{FrontmatterOpening, is_frontmatter_space, range_from_span};
use crate::types::{Position, Range};
use merman_analysis::{ByteSpan, FenceTextIndexSource};
use merman_core::{EditorExpectedSyntaxKind, diagram_header_facts};
use merman_model::config::MermaidThemeId;
use merman_model::family::{DiagramFamilyId, diagram_type_family_id};
use merman_model::text::is_ecmascript_whitespace;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

const COMMON_TEMPLATE_DETAIL: &str = "diagram template";

#[derive(Debug, Clone, Copy)]
struct CompletionCandidateSpec {
    label: &'static str,
    detail: &'static str,
    snippet: Option<&'static str>,
}

impl CompletionCandidateSpec {
    const fn keyword(label: &'static str, detail: &'static str) -> Self {
        Self {
            label,
            detail,
            snippet: None,
        }
    }

    const fn snippet(label: &'static str, detail: &'static str, snippet: &'static str) -> Self {
        Self {
            label,
            detail,
            snippet: Some(snippet),
        }
    }
}

const FLOWCHART_OPERATOR_ITEMS: &[CompletionCandidateSpec] = &[
    CompletionCandidateSpec::keyword("-->", "edge operator"),
    CompletionCandidateSpec::keyword("---", "edge operator"),
    CompletionCandidateSpec::keyword("-.->", "edge operator"),
    CompletionCandidateSpec::keyword("==>", "edge operator"),
    CompletionCandidateSpec::snippet("-->|label|", "labeled edge operator", "-->|${1:label}|"),
    CompletionCandidateSpec::keyword("--o", "circle-ended edge operator"),
];
const FLOWCHART_DIRECTION_ITEMS: &[CompletionCandidateSpec] = &[
    CompletionCandidateSpec::keyword("TB", "top to bottom"),
    CompletionCandidateSpec::keyword("TD", "top down"),
    CompletionCandidateSpec::keyword("BT", "bottom to top"),
    CompletionCandidateSpec::keyword("LR", "left to right"),
    CompletionCandidateSpec::keyword("RL", "right to left"),
];
const CARDINAL_DIRECTION_ITEMS: &[CompletionCandidateSpec] = &[
    CompletionCandidateSpec::keyword("TB", "top to bottom"),
    CompletionCandidateSpec::keyword("BT", "bottom to top"),
    CompletionCandidateSpec::keyword("LR", "left to right"),
    CompletionCandidateSpec::keyword("RL", "right to left"),
];
const BLOCK_DIRECTION_ITEMS: &[CompletionCandidateSpec] = &[
    CompletionCandidateSpec::keyword("right", "right"),
    CompletionCandidateSpec::keyword("left", "left"),
    CompletionCandidateSpec::keyword("up", "up"),
    CompletionCandidateSpec::keyword("down", "down"),
    CompletionCandidateSpec::keyword("x", "horizontal"),
    CompletionCandidateSpec::keyword("y", "vertical"),
];

pub const COMPLETION_TRIGGER_CHARACTERS: &[char] =
    &['\n', '-', '>', '%', '[', '(', '{', '/', '\\', '@', ':'];

#[derive(Clone, Copy)]
enum FrontmatterField {
    Config,
    Snippet(&'static str, &'static str),
    Choice(&'static str, &'static [&'static str]),
}

impl FrontmatterField {
    fn label(self) -> &'static str {
        match self {
            Self::Config => "config:",
            Self::Snippet(label, _) | Self::Choice(label, _) => label,
        }
    }

    fn snippet(self) -> Cow<'static, str> {
        match self {
            Self::Config => Cow::Owned(format!("config:\n  {}", THEME_FIELD.snippet())),
            Self::Snippet(_, snippet) => Cow::Borrowed(snippet),
            Self::Choice(label, values) => Cow::Owned(choice_snippet(label, values)),
        }
    }
}

fn choice_snippet(label: &str, values: &[&str]) -> String {
    format!("{label} ${{1|{}|}}", values.join(","))
}

const THEME_FIELD: FrontmatterField = FrontmatterField::Choice("theme:", MermaidThemeId::NAMES);
const FRONTMATTER_ROOT_ITEMS: &[FrontmatterField] = &[
    FrontmatterField::Config,
    FrontmatterField::Snippet("title:", "title: ${1:Diagram title}"),
    FrontmatterField::Snippet("displayMode:", "displayMode: ${1:compact}"),
];
const FRONTMATTER_CONFIG_ITEMS: &[FrontmatterField] = &[
    THEME_FIELD,
    FrontmatterField::Snippet(
        "themeVariables:",
        "themeVariables:\n  ${1:primaryColor}: \"${2:#f4f4f4}\"",
    ),
    FrontmatterField::Snippet("look:", "look: ${1|classic,neo,handDrawn|}"),
    FrontmatterField::Choice("layout:", &["dagre", "elk", "grid", "layered", "shoal"]),
];

pub fn completion_for_snapshot(snapshot: &DocumentSnapshot, position: Position) -> CompletionList {
    let Some(query) = CompletionQuery::from_snapshot(snapshot, position) else {
        return CompletionList {
            is_incomplete: false,
            fact_source: None,
            items: Vec::new(),
        };
    };

    let text = query.fence.text();
    let cursor = query.cursor_offset - query.fence.body_range().start;
    if cursor == 0 && text.starts_with('\u{feff}') {
        return CompletionList {
            is_incomplete: false,
            fact_source: Some(query.source),
            items: Vec::new(),
        };
    }
    if let Some(opening) = FrontmatterOpening::at_start(text)
        && opening
            .closed_span(query.fence)
            .is_none_or(|span| cursor <= span.end)
    {
        return CompletionList {
            is_incomplete: false,
            fact_source: Some(query.source),
            items: frontmatter_body_items(&query, opening, cursor),
        };
    }

    let prefix = query.prefix;
    let rest_of_line = &text[cursor..physical_line_end(text, cursor)];
    let at_line_end = rest_of_line.chars().all(is_frontmatter_space);
    let mut items = Vec::new();
    let expected_syntax = query.expected_syntax.map(|expected| expected.kind);
    let parser_backed = query.source.is_parser_backed();
    let header_prefix = (query.header_position
        && at_line_end
        && prefix
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
    .then_some(prefix);
    let offer_operator = expected_syntax == Some(EditorExpectedSyntaxKind::FlowchartOperator);
    let direction_kind = expected_syntax.filter(|kind| {
        matches!(
            kind,
            EditorExpectedSyntaxKind::FlowchartDirectionValue
                | EditorExpectedSyntaxKind::CardinalDirectionValue
                | EditorExpectedSyntaxKind::BlockDirectionValue
        )
    });
    let offer_shape = matches!(
        expected_syntax,
        Some(EditorExpectedSyntaxKind::ShapeValue | EditorExpectedSyntaxKind::ShapeTrigger)
    );
    let offer_class_names =
        parser_backed && expected_syntax == Some(EditorExpectedSyntaxKind::ClassName);
    let offer_styles =
        parser_backed && expected_syntax == Some(EditorExpectedSyntaxKind::StyleValue);
    let offer_interactions =
        parser_backed && expected_syntax == Some(EditorExpectedSyntaxKind::InteractionAction);
    let offer_nodes = matches!(
        expected_syntax,
        Some(EditorExpectedSyntaxKind::NodeIdentifier | EditorExpectedSyntaxKind::IdList)
    );

    if let Some(prefix) = header_prefix {
        let range = query.prefix_range();
        items.extend(diagram_header_items(prefix, range));
        if text[cursor..]
            .trim_matches(is_ecmascript_whitespace)
            .is_empty()
        {
            items.extend(template_items(prefix, range));
        }
    }

    if offer_operator {
        items.extend(operator_items(query.operator_range()));
    }

    items.extend(frontmatter_start_items(
        &query,
        cursor,
        header_prefix.is_some_and(|prefix| starts_with_ignore_ascii_case("flowchart", prefix)),
    ));

    if let Some(direction_kind) = direction_kind {
        items.extend(direction_items(&query, direction_kind));
    }

    if at_line_end {
        items.extend(directive_items(&query));
    }

    if offer_shape {
        items.extend(shape_items(&query));
    }

    if offer_class_names {
        items.extend(class_name_items(
            query.fence,
            query.document_uri(),
            query.class_name_range(),
        ));
    }

    if offer_styles {
        items.extend(style_snippet_items(query.style_range()));
    }

    if offer_interactions {
        items.extend(interaction_snippet_items(query.interaction_range()));
    }

    if offer_nodes {
        items.extend(node_items(
            query.fence,
            query.document_uri(),
            query.expected_node_range(),
        ));
    }

    CompletionList {
        is_incomplete: false,
        fact_source: Some(query.source),
        items,
    }
}

fn parser_available(diagram_type: &str) -> bool {
    merman_core::diagram_family_capabilities()
        .iter()
        .any(|family| family.diagram_type == diagram_type && family.has_semantic_parser)
}

fn diagram_header_items(prefix: &str, range: Option<Range>) -> Vec<CompletionItem> {
    diagram_header_facts()
        .iter()
        .filter(|fact| {
            starts_with_ignore_ascii_case(fact.label, prefix) && parser_available(fact.diagram_type)
        })
        .map(|fact| {
            keyword_completion(
                fact.label,
                fact.detail,
                range,
                None,
                CompletionDataKind::DiagramHeader,
            )
        })
        .collect()
}

fn starts_with_ignore_ascii_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

fn operator_items(range: Option<Range>) -> Vec<CompletionItem> {
    FLOWCHART_OPERATOR_ITEMS
        .iter()
        .map(|candidate| {
            if let Some(snippet) = candidate.snippet {
                snippet_completion(
                    candidate.label,
                    candidate.detail,
                    range,
                    snippet,
                    CompletionDataKind::Operator,
                )
            } else {
                keyword_completion(
                    candidate.label,
                    candidate.detail,
                    range,
                    None,
                    CompletionDataKind::Operator,
                )
            }
        })
        .collect()
}

fn directive_items(query: &CompletionQuery<'_>) -> Vec<CompletionItem> {
    let prefix = query.prefix;
    let source = query.fence.text();
    if is_directive_text(prefix)
        || query.expected_syntax.is_some_and(|expected| {
            expected.kind == EditorExpectedSyntaxKind::Payload
                || (expected.kind == EditorExpectedSyntaxKind::Directive
                    && source.get(expected.span.start..).is_some_and(|text| {
                        is_directive_text(text.trim_start_matches(is_frontmatter_space))
                    }))
        })
    {
        return Vec::new();
    }

    let family = query
        .fence
        .diagram_type()
        .filter(|diagram_type| parser_available(diagram_type))
        .and_then(diagram_type_family_id);
    let standalone = matches!(
        family,
        Some(DiagramFamilyId::MINDMAP | DiagramFamilyId::KANBAN)
    );
    let mut items = Vec::new();
    if standalone && prefix.starts_with("::") && starts_with_ignore_ascii_case("::icon(", prefix) {
        items.push(snippet_completion(
            "::icon(name)",
            "node icon directive",
            query.prefix_range(),
            "::icon(${1:logos:github-icon})",
            CompletionDataKind::Directive,
        ));
    }
    if let Some(receiver) = prefix.strip_suffix(":::")
        && (if standalone {
            receiver.is_empty()
        } else {
            !receiver.is_empty()
                && !receiver.ends_with(':')
                && matches!(
                    family,
                    Some(
                        DiagramFamilyId::FLOWCHART
                            | DiagramFamilyId::AGENTFLOW
                            | DiagramFamilyId::CLASS
                            | DiagramFamilyId::ER
                            | DiagramFamilyId::STATE
                            | DiagramFamilyId::SWIMLANE
                            | DiagramFamilyId::USECASE
                    )
                )
        })
    {
        items.push(snippet_completion(
            ":::className",
            "class shorthand",
            query.suffix_range(":::"),
            ":::${1:className}",
            CompletionDataKind::Directive,
        ));
    }
    if prefix == "%" {
        items.push(snippet_completion(
            "%% comment",
            "comment",
            query.prefix_range(),
            "%% ${1:comment}",
            CompletionDataKind::Directive,
        ));
    }
    items
}

fn is_directive_text(text: &str) -> bool {
    text.starts_with("%%")
        || text.split_once([':', '{']).is_some_and(|(key, _)| {
            ["accTitle", "accDescr"]
                .iter()
                .any(|name| key.trim_end().eq_ignore_ascii_case(name))
        })
}

fn direction_items(
    query: &CompletionQuery<'_>,
    kind: EditorExpectedSyntaxKind,
) -> Vec<CompletionItem> {
    let values = direction_candidates(kind);
    if let Some(range) = query.direction_value_range() {
        return values
            .iter()
            .map(|candidate| {
                keyword_completion(
                    candidate.label,
                    candidate.detail,
                    Some(range),
                    None,
                    CompletionDataKind::Direction,
                )
            })
            .collect();
    }

    values
        .iter()
        .map(|candidate| {
            keyword_completion(
                &format!("direction {}", candidate.label),
                candidate.detail,
                query.prefix_range(),
                None,
                CompletionDataKind::Direction,
            )
        })
        .collect()
}

fn direction_candidates(kind: EditorExpectedSyntaxKind) -> &'static [CompletionCandidateSpec] {
    match kind {
        EditorExpectedSyntaxKind::FlowchartDirectionValue => FLOWCHART_DIRECTION_ITEMS,
        EditorExpectedSyntaxKind::CardinalDirectionValue => CARDINAL_DIRECTION_ITEMS,
        EditorExpectedSyntaxKind::BlockDirectionValue => BLOCK_DIRECTION_ITEMS,
        EditorExpectedSyntaxKind::Directive
        | EditorExpectedSyntaxKind::Frontmatter
        | EditorExpectedSyntaxKind::IdList
        | EditorExpectedSyntaxKind::NodeIdentifier
        | EditorExpectedSyntaxKind::ClassName
        | EditorExpectedSyntaxKind::FlowchartOperator
        | EditorExpectedSyntaxKind::ShapeValue
        | EditorExpectedSyntaxKind::ShapeTrigger
        | EditorExpectedSyntaxKind::StyleValue
        | EditorExpectedSyntaxKind::InteractionAction
        | EditorExpectedSyntaxKind::Payload => &[],
    }
}

fn shape_items(query: &CompletionQuery<'_>) -> Vec<CompletionItem> {
    merman_core::editor::flowchart_shape_names()
        .map(|shape| shape_completion(shape, &format!("{shape} shape"), query))
        .collect()
}

fn node_items(
    fence: &FenceSnapshot,
    document_uri: &str,
    range: Option<Range>,
) -> Vec<CompletionItem> {
    fence
        .text_index()
        .node_ids()
        .map(|id| CompletionItem {
            label: id.clone(),
            kind: CompletionItemKind::Variable,
            detail: Some("node identifier".to_string()),
            data: Some(CompletionResolveData {
                kind: CompletionDataKind::NodeIdentifier,
                label: id.clone(),
            }),
            insert_text: Some(id.clone()),
            insert_text_format: CompletionInsertTextFormat::PlainText,
            text_edit: range.map(|range| CompletionTextEdit {
                range,
                new_text: id.clone(),
            }),
            label_details: Some(CompletionItemLabelDetails {
                description: Some(document_uri.to_string()),
                detail: Some(format!("fence {}", fence.index() + 1)),
            }),
        })
        .collect()
}

fn class_name_items(
    fence: &FenceSnapshot,
    document_uri: &str,
    range: Option<Range>,
) -> Vec<CompletionItem> {
    fence
        .text_index()
        .class_names()
        .map(|name| CompletionItem {
            label: name.clone(),
            kind: CompletionItemKind::Class,
            detail: Some("class name".to_string()),
            data: Some(CompletionResolveData {
                kind: CompletionDataKind::ClassName,
                label: name.clone(),
            }),
            insert_text: Some(name.clone()),
            insert_text_format: CompletionInsertTextFormat::PlainText,
            text_edit: range.map(|range| CompletionTextEdit {
                range,
                new_text: name.clone(),
            }),
            label_details: Some(CompletionItemLabelDetails {
                description: Some(document_uri.to_string()),
                detail: Some(format!("fence {}", fence.index() + 1)),
            }),
        })
        .collect()
}

fn style_snippet_items(range: Option<Range>) -> Vec<CompletionItem> {
    vec![
        snippet_completion(
            "fill/stroke style",
            "style properties",
            range,
            "fill:${1:#eef},stroke:${2:#447},stroke-width:${3:1px}",
            CompletionDataKind::Style,
        ),
        snippet_completion(
            "text style",
            "style properties",
            range,
            "color:${1:#222},font-size:${2:14px},font-weight:${3|normal,bold|}",
            CompletionDataKind::Style,
        ),
        snippet_completion(
            "dashed stroke style",
            "style properties",
            range,
            "stroke-dasharray:${1:5 5},stroke:${2:#447},stroke-width:${3:2px}",
            CompletionDataKind::Style,
        ),
    ]
}

fn interaction_snippet_items(range: Option<Range>) -> Vec<CompletionItem> {
    vec![
        snippet_completion(
            "href link action",
            "interaction action",
            range,
            "href \"${1:https://example.com}\" \"${2:Tooltip}\" ${3|_blank,_self|}",
            CompletionDataKind::Interaction,
        ),
        snippet_completion(
            "callback action",
            "interaction action",
            range,
            "call ${1:callback}(${2:arg})",
            CompletionDataKind::Interaction,
        ),
    ]
}

fn frontmatter_edit_range(query: &CompletionQuery<'_>, start: usize, end: usize) -> Option<Range> {
    let body_start = query.fence.body_range().start;
    range_from_span(
        query.snapshot.source_map(),
        ByteSpan {
            start: body_start + start,
            end: body_start + end,
        },
    )
}

fn frontmatter_start_items(
    query: &CompletionQuery<'_>,
    cursor: usize,
    offer_templates: bool,
) -> Vec<CompletionItem> {
    let text = query.fence.text();
    let before = &text[..cursor];
    if before.contains(['\r', '\n']) {
        return Vec::new();
    }
    let before = before.strip_prefix('\u{feff}').unwrap_or(before);
    let raw_prefix = before.trim_start_matches(is_frontmatter_space);
    let indent = &before[..before.len() - raw_prefix.len()];
    let prefix = raw_prefix.trim_end_matches(is_frontmatter_space);
    let delimiter = !prefix.is_empty() && "---".starts_with(prefix);
    let line_end = physical_line_end(text, cursor);
    let suffix_blank = text[cursor..line_end].chars().all(is_frontmatter_space);
    let offer_config =
        prefix.is_empty() || (suffix_blank && (delimiter || "config".starts_with(prefix)));
    let offer_template = (offer_templates || delimiter)
        && text[cursor..]
            .trim_matches(is_ecmascript_whitespace)
            .is_empty()
        && parser_available("flowchart-v2");
    if !offer_config && !offer_template {
        return Vec::new();
    }
    let end = if suffix_blank { line_end } else { cursor };
    let start = cursor - raw_prefix.len();
    let range = frontmatter_edit_range(query, start, end);
    let ending = frontmatter_line_ending(text, 0, line_end);
    let trailing = &text[start + prefix.len()..end];
    let block = format!("---\n{}\n---", FrontmatterField::Config.snippet());
    let mut items = Vec::new();
    if offer_config {
        let mut snippet = format_frontmatter_snippet(&block, indent, ending, trailing);
        if !suffix_blank || line_end == text.len() {
            snippet.push_str(ending);
        }
        if !suffix_blank {
            snippet.push_str(indent);
        }
        items.push(snippet_completion(
            "config:",
            "frontmatter config block",
            range,
            &snippet,
            CompletionDataKind::Frontmatter,
        ));
    }
    if offer_template {
        let template = block + "\n${2:flowchart TD}\n  ${3:A} --> ${4:B}";
        items.push(snippet_completion(
            "frontmatter config template",
            COMMON_TEMPLATE_DETAIL,
            range,
            &format_frontmatter_snippet(&template, indent, ending, trailing),
            CompletionDataKind::Template,
        ));
    }
    items
}

fn frontmatter_body_items(
    query: &CompletionQuery<'_>,
    opening: FrontmatterOpening<'_>,
    cursor: usize,
) -> Vec<CompletionItem> {
    let text = query.fence.text();
    let Some(before_cursor) = text.get(opening.body_start..cursor) else {
        return Vec::new();
    };
    let line_start = opening.body_start
        + before_cursor
            .rfind(['\r', '\n'])
            .map_or(0, |offset| offset + 1);
    let line_end = physical_line_end(text, cursor);
    let raw_prefix = &text[line_start..cursor];
    let (indent, key) = frontmatter_line(raw_prefix, opening.indent);
    let Some(candidates) = frontmatter_key_candidates(
        &text[opening.body_start..line_start],
        opening.indent,
        indent,
    ) else {
        return Vec::new();
    };

    let start = cursor - key.len();
    if let Some(items) = frontmatter_value_items(query, candidates, start, cursor, line_end) {
        return items;
    }
    let prefix = key.trim_end_matches(is_frontmatter_space);
    if !prefix.bytes().all(|byte| byte.is_ascii_alphabetic())
        || !text[cursor..line_end].chars().all(is_frontmatter_space)
    {
        return Vec::new();
    }

    let range = frontmatter_edit_range(query, start, line_end);
    let physical_indent = &text[line_start..start];
    let indent = if physical_indent.starts_with(opening.indent) {
        Cow::Borrowed(physical_indent)
    } else {
        Cow::Owned(format!("{}{physical_indent}", opening.indent))
    };
    let ending = frontmatter_line_ending(text, line_start, line_end);
    let trailing = &text[start + prefix.len()..line_end];
    candidates
        .iter()
        .filter(|field| field.label().starts_with(prefix))
        .map(|field| {
            snippet_completion(
                field.label(),
                "frontmatter field",
                range,
                &format_frontmatter_snippet(&field.snippet(), &indent, ending, trailing),
                CompletionDataKind::Frontmatter,
            )
        })
        .collect()
}

fn frontmatter_value_items(
    query: &CompletionQuery<'_>,
    fields: &[FrontmatterField],
    start: usize,
    cursor: usize,
    line_end: usize,
) -> Option<Vec<CompletionItem>> {
    let text = query.fence.text();
    let (key, after_colon) = text[start..cursor].split_once(':')?;
    let key = key
        .trim_end_matches(is_frontmatter_space)
        .trim_matches(['\'', '"']);
    let values = fields.iter().find_map(|field| match field {
        FrontmatterField::Choice(label, values) if label.strip_suffix(':') == Some(key) => {
            Some(*values)
        }
        _ => None,
    })?;

    let value = after_colon.trim_start_matches(is_frontmatter_space);
    let quote = value.chars().next().filter(|ch| matches!(ch, '\'' | '"'));
    let prefix = quote.map_or(value, |quote| &value[quote.len_utf8()..]);
    let is_value_byte = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    if !prefix.bytes().all(is_value_byte) {
        return Some(Vec::new());
    }
    let token_end = cursor
        + text[cursor..line_end]
            .bytes()
            .take_while(|byte| is_value_byte(*byte))
            .count();
    let suffix = &text[token_end..line_end];
    let suffix = quote
        .and_then(|quote| suffix.strip_prefix(quote))
        .unwrap_or(suffix);
    if !suffix.is_empty()
        && (!suffix.starts_with(is_frontmatter_space)
            || !matches!(
                suffix
                    .trim_start_matches(is_frontmatter_space)
                    .chars()
                    .next(),
                None | Some('#')
            ))
    {
        return Some(Vec::new());
    }
    let range = frontmatter_edit_range(query, cursor - prefix.len(), token_end);
    let separator = if value.len() == after_colon.len() && quote.is_none() {
        " "
    } else {
        ""
    };
    Some(
        values
            .iter()
            .filter(|value| value.starts_with(prefix))
            .map(|value| {
                keyword_completion(
                    value,
                    "frontmatter value",
                    range,
                    Some(&format!("{separator}{value}")),
                    CompletionDataKind::Frontmatter,
                )
            })
            .collect(),
    )
}

fn frontmatter_line<'a>(line: &'a str, fence_indent: &str) -> (usize, &'a str) {
    let line = line.strip_prefix(fence_indent).unwrap_or(line);
    let content = line.trim_start_matches(' ');
    (line.len() - content.len(), content)
}

fn frontmatter_key_candidates(
    previous: &str,
    fence_indent: &str,
    indent: usize,
) -> Option<&'static [FrontmatterField]> {
    let mut root_indent = None;
    let mut in_config = false;
    let mut child_indent = None;
    for line in previous.split(['\r', '\n']) {
        let (depth, content) = frontmatter_line(line, fence_indent);
        if content.trim_matches(is_frontmatter_space).is_empty() || content.starts_with('#') {
            continue;
        }
        let root = *root_indent.get_or_insert(depth);
        if depth < root {
            return None;
        }
        if depth == root {
            let (key, value) = block_mapping_entry(content)?;
            in_config = matches!(key, "config" | "'config'" | "\"config\"")
                && (value.is_empty() || value.starts_with('#'));
            child_indent = None;
        } else if in_config && child_indent.is_none() {
            in_config = block_mapping_entry(content).is_some();
            child_indent = Some(depth);
        }
    }

    let root = root_indent.unwrap_or(0);
    if indent == root {
        Some(FRONTMATTER_ROOT_ITEMS)
    } else if indent > root && in_config && child_indent.is_none_or(|child| indent == child) {
        Some(FRONTMATTER_CONFIG_ITEMS)
    } else {
        None
    }
}

fn block_mapping_entry(line: &str) -> Option<(&str, &str)> {
    if line.starts_with(['[', '{', '?'])
        || line
            .strip_prefix('-')
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(is_frontmatter_space))
    {
        return None;
    }
    let (key, value) = line.split_once(':')?;
    (value.is_empty() || value.starts_with(is_frontmatter_space)).then(|| {
        (
            key.trim_end_matches(is_frontmatter_space),
            value.trim_start_matches(is_frontmatter_space),
        )
    })
}

fn physical_line_end(text: &str, cursor: usize) -> usize {
    text[cursor..]
        .find(['\r', '\n'])
        .map_or(text.len(), |length| cursor + length)
}

fn frontmatter_line_ending(text: &str, line_start: usize, line_end: usize) -> &'static str {
    let after_line = &text[line_end..];
    let before_line = &text[..line_start];
    if after_line.starts_with("\r\n") || (after_line.is_empty() && before_line.ends_with("\r\n")) {
        "\r\n"
    } else if after_line.starts_with('\r') || (after_line.is_empty() && before_line.ends_with('\r'))
    {
        "\r"
    } else {
        "\n"
    }
}

fn format_frontmatter_snippet(snippet: &str, indent: &str, ending: &str, trailing: &str) -> String {
    let mut lines = snippet.split('\n');
    let mut output = lines.next().unwrap_or_default().to_owned();
    output.push_str(trailing);
    for line in lines {
        output.push_str(ending);
        output.push_str(indent);
        output.push_str(line);
    }
    output
}

fn keyword_completion(
    label: &str,
    detail: &str,
    range: Option<Range>,
    replacement: Option<&str>,
    data_kind: CompletionDataKind,
) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        kind: CompletionItemKind::Keyword,
        detail: Some(detail.to_string()),
        data: Some(CompletionResolveData {
            kind: data_kind,
            label: label.to_string(),
        }),
        insert_text: Some(label.to_string()),
        insert_text_format: CompletionInsertTextFormat::PlainText,
        text_edit: range.map(|range| CompletionTextEdit {
            range,
            new_text: replacement.unwrap_or(label).to_string(),
        }),
        label_details: None,
    }
}

fn snippet_completion(
    label: &str,
    detail: &str,
    range: Option<Range>,
    snippet: &str,
    data_kind: CompletionDataKind,
) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        kind: CompletionItemKind::Snippet,
        detail: Some(detail.to_string()),
        data: Some(CompletionResolveData {
            kind: data_kind,
            label: label.to_string(),
        }),
        insert_text: Some(snippet.to_string()),
        insert_text_format: CompletionInsertTextFormat::Snippet,
        text_edit: range.map(|range| CompletionTextEdit {
            range,
            new_text: snippet.to_string(),
        }),
        label_details: None,
    }
}

fn template_items(prefix: &str, range: Option<Range>) -> Vec<CompletionItem> {
    let candidates = [
        (
            "flowchart-v2",
            "flowchart",
            "flowchart template",
            "flowchart ${1|TD,TB,BT,LR,RL|}\n  ${2:A}[${3:Start}] --> ${4:B}[${5:Next}]",
        ),
        (
            "sequence",
            "sequenceDiagram",
            "sequence template",
            "sequenceDiagram\n  participant ${1:A} as ${2:Alice}\n  participant ${3:B} as ${4:Bob}\n  ${1:A}->>${3:B}: ${5:Message}",
        ),
    ];
    candidates
        .into_iter()
        .filter(|(diagram_type, header, _, _)| {
            parser_available(diagram_type) && starts_with_ignore_ascii_case(header, prefix)
        })
        .map(|(_, _, label, snippet)| {
            snippet_completion(
                label,
                COMMON_TEMPLATE_DETAIL,
                range,
                snippet,
                CompletionDataKind::Template,
            )
        })
        .collect()
}

fn shape_completion(value: &str, detail: &str, query: &CompletionQuery<'_>) -> CompletionItem {
    let label = format!("@{{ shape: {value} }}");
    if let Some(edit) = query.shape_value_edit(value) {
        keyword_completion(
            &label,
            detail,
            Some(edit.range),
            Some(&edit.replacement),
            CompletionDataKind::Shape,
        )
    } else {
        keyword_completion(
            &label,
            detail,
            query.shape_trigger_range(),
            Some(&label),
            CompletionDataKind::Shape,
        )
    }
}

pub fn completion_documentation(data: &CompletionResolveData) -> String {
    match data.kind {
        CompletionDataKind::DiagramHeader => format!(
            "Starts a Mermaid `{}` diagram. Use it as the first statement in a plain Mermaid file or fenced Mermaid block.",
            data.label
        ),
        CompletionDataKind::Operator => format!(
            "Inserts the Mermaid `{}` relationship operator between diagram identifiers.",
            data.label
        ),
        CompletionDataKind::Direction => format!(
            "Sets the diagram direction with `{}` in the current Mermaid family and syntax context.",
            data.label
        ),
        CompletionDataKind::Directive => format!(
            "Inserts `{}` as a Mermaid directive or comment helper for the current fence.",
            data.label
        ),
        CompletionDataKind::Shape => format!(
            "Inserts Mermaid flowchart shape object syntax for `{}`.",
            data.label
        ),
        CompletionDataKind::ClassName => format!(
            "Reuses the `{}` class name already defined in the current Mermaid fence.",
            data.label
        ),
        CompletionDataKind::NodeIdentifier => format!(
            "Reuses the `{}` identifier already present in the current Mermaid fence.",
            data.label
        ),
        CompletionDataKind::Style => {
            format!("Inserts Mermaid style properties for `{}`.", data.label)
        }
        CompletionDataKind::Interaction => format!(
            "Inserts a Mermaid click/link/callback action for `{}`.",
            data.label
        ),
        CompletionDataKind::Frontmatter => format!(
            "Inserts Mermaid frontmatter configuration for `{}`.",
            data.label
        ),
        CompletionDataKind::Template => format!(
            "Inserts the `{}` Mermaid authoring template with editable placeholders.",
            data.label
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionList {
    pub is_incomplete: bool,
    pub fact_source: Option<FenceTextIndexSource>,
    pub items: Vec<CompletionItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionItem {
    pub label: String,
    pub kind: CompletionItemKind,
    pub detail: Option<String>,
    pub data: Option<CompletionResolveData>,
    pub insert_text: Option<String>,
    pub insert_text_format: CompletionInsertTextFormat,
    pub text_edit: Option<CompletionTextEdit>,
    pub label_details: Option<CompletionItemLabelDetails>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionItemKind {
    Keyword,
    Variable,
    Class,
    Snippet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionInsertTextFormat {
    PlainText,
    Snippet,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionTextEdit {
    pub range: Range,
    pub new_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionItemLabelDetails {
    pub description: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionDataKind {
    DiagramHeader,
    Operator,
    Direction,
    Directive,
    Shape,
    ClassName,
    NodeIdentifier,
    Style,
    Interaction,
    Frontmatter,
    Template,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionResolveData {
    pub kind: CompletionDataKind,
    pub label: String,
}

#[cfg(test)]
mod tests {
    use super::{
        CompletionDataKind, FLOWCHART_DIRECTION_ITEMS, FLOWCHART_OPERATOR_ITEMS,
        completion_for_snapshot,
    };
    use crate::document_analysis::analyze_document_snapshot_with_shared_text;
    use crate::types::{DocumentKind, DocumentUri, Position};
    use merman_analysis::{AnalysisRejection, Analyzer};
    use merman_core::{
        EditorSemanticCompleteness, ParsedEditorFacts, SemanticParseOutcome, SemanticParser,
        SemanticSnapshotCapture,
    };
    use std::sync::Arc;

    struct SnapshotHarness {
        analyzer: Analyzer,
    }

    impl SnapshotHarness {
        fn new() -> Self {
            Self {
                analyzer: Analyzer::new(),
            }
        }

        fn analyze(
            &self,
            uri: impl Into<DocumentUri>,
            version: i32,
            text: impl Into<Arc<str>>,
            kind: DocumentKind,
        ) -> Result<crate::DocumentSnapshot, AnalysisRejection> {
            analyze_document_snapshot_with_shared_text(
                &self.analyzer,
                uri,
                version,
                text.into(),
                kind,
            )
        }
    }

    #[test]
    fn markdown_outside_mermaid_fence_returns_no_completion() {
        let harness = SnapshotHarness::new();
        let snapshot = harness
            .analyze(
                "file:///tmp/readme.md",
                1,
                "# Notes\n\nplain prose\n".to_string(),
                DocumentKind::Markdown,
            )
            .expect("test source should be accepted");

        let completion = completion_for_snapshot(&snapshot, Position::new(2, 3));

        assert!(completion.items.is_empty());
    }

    #[test]
    fn source_start_offers_headers_and_templates() {
        let harness = SnapshotHarness::new();
        let snapshot = harness
            .analyze(
                "file:///tmp/example.mmd",
                1,
                "flow".to_string(),
                DocumentKind::Diagram,
            )
            .expect("test source should be accepted");

        let completion = completion_for_snapshot(&snapshot, Position::new(0, 4));

        assert!(
            completion
                .items
                .iter()
                .any(|item| item.data.as_ref().is_some_and(|data| {
                    data.kind == CompletionDataKind::DiagramHeader
                        && data.label.starts_with("flowchart")
                }))
        );
        assert!(
            completion
                .items
                .iter()
                .any(|item| item.data.as_ref().is_some_and(|data| {
                    data.kind == CompletionDataKind::Template && data.label == "flowchart template"
                }))
        );
        assert!(!completion.items.iter().any(|item| {
            item.data
                .as_ref()
                .is_some_and(|data| data.kind == CompletionDataKind::Frontmatter)
        }));
    }

    #[test]
    fn flowchart_completion_policy_contains_only_parser_accepted_syntax() {
        let parser = SemanticParser::new();
        let assert_complete = |source: &str| {
            let captured = parser.capture_diagram_snapshot_with_type_sync("flowchart-v2", source);
            let SemanticSnapshotCapture::Snapshot(snapshot) = captured else {
                panic!("completion source must parse: {source}\n{captured:?}");
            };
            assert!(
                matches!(snapshot.outcome(), SemanticParseOutcome::Parsed(_)),
                "completion source must construct valid semantics: {source}\n{:?}",
                snapshot.outcome(),
            );
            let ParsedEditorFacts::Available(facts) = snapshot.editor_facts() else {
                panic!("completion source must retain parser-backed facts: {source}");
            };
            assert_eq!(facts.completeness, EditorSemanticCompleteness::Complete);
        };

        for candidate in FLOWCHART_OPERATOR_ITEMS {
            let source = format!("flowchart TD\nA {} B\n", candidate.label);
            assert_complete(&source);
        }

        for candidate in FLOWCHART_DIRECTION_ITEMS {
            let source = format!("flowchart {}\nA --> B\n", candidate.label);
            assert_complete(&source);
        }
    }

    #[test]
    fn unsupported_diagram_body_context_returns_no_completion() {
        let harness = SnapshotHarness::new();
        let snapshot = harness
            .analyze(
                "file:///tmp/example.mmd",
                1,
                "flowchart TD\nunsupported".to_string(),
                DocumentKind::Diagram,
            )
            .expect("test source should be accepted");

        let completion = completion_for_snapshot(&snapshot, Position::new(1, "unsupported".len()));

        assert!(completion.items.is_empty());
    }

    #[test]
    fn parser_payload_context_returns_no_completion() {
        let harness = SnapshotHarness::new();
        let snapshot = harness
            .analyze(
                "file:///tmp/example.mmd",
                1,
                "sequenceDiagram\nAlice->Bob: Hello".to_string(),
                DocumentKind::Diagram,
            )
            .expect("test source should be accepted");

        let completion = completion_for_snapshot(&snapshot, Position::new(1, 18));

        assert!(completion.items.is_empty());
    }

    #[test]
    fn parser_expected_node_slot_reuses_known_entity_ids() {
        let harness = SnapshotHarness::new();
        let snapshot = harness
            .analyze(
                "file:///tmp/example.mmd",
                1,
                "flowchart TD\nA--> ".to_string(),
                DocumentKind::Diagram,
            )
            .expect("test source should be accepted");

        let completion = completion_for_snapshot(&snapshot, Position::new(1, 5));

        assert_eq!(
            completion
                .items
                .iter()
                .filter(|item| item
                    .data
                    .as_ref()
                    .is_some_and(|data| { data.kind == CompletionDataKind::NodeIdentifier }))
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec!["A"]
        );
    }

    #[test]
    fn parser_expected_flowchart_direction_edits_only_direction_value() {
        let text = "flowchart TD\nsubgraph group\ndirection L\nend\n";
        let harness = SnapshotHarness::new();
        let snapshot = harness
            .analyze(
                "file:///tmp/example.mmd",
                1,
                text.to_string(),
                DocumentKind::Diagram,
            )
            .expect("test source should be accepted");

        let completion = completion_for_snapshot(&snapshot, Position::new(2, "direction L".len()));

        let labels = completion
            .items
            .iter()
            .filter(|item| {
                item.data
                    .as_ref()
                    .is_some_and(|data| data.kind == CompletionDataKind::Direction)
            })
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(labels, vec!["TB", "TD", "BT", "LR", "RL"]);

        let item = completion
            .items
            .iter()
            .find(|item| item.label == "LR")
            .expect("LR direction completion");
        let edit = item.text_edit.as_ref().expect("direction text edit");
        assert_eq!(edit.new_text, "LR");
        assert_eq!(edit.range.start.line, 2);
        assert_eq!(edit.range.start.character, "direction ".len());
        assert_eq!(edit.range.end.line, 2);
        assert_eq!(edit.range.end.character, "direction L".len());
    }

    #[test]
    fn flowchart_variant_names_share_editor_owned_operator_policy() {
        let harness = SnapshotHarness::new();
        let completions = ["flowchart TD", "flowchart-elk TD"].map(|header| {
            let source = format!("{header}\nA ->");
            let snapshot = harness
                .analyze(
                    format!("file:///tmp/{}.mmd", header.replace(' ', "-")),
                    1,
                    source,
                    DocumentKind::Diagram,
                )
                .expect("flowchart variant should be accepted");

            completion_for_snapshot(&snapshot, Position::new(1, "A ->".len()))
                .items
                .into_iter()
                .filter(|item| {
                    item.data
                        .as_ref()
                        .is_some_and(|data| data.kind == CompletionDataKind::Operator)
                })
                .collect::<Vec<_>>()
        });

        assert_eq!(completions[0], completions[1]);
        assert_eq!(
            completions[0]
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec!["-->", "---", "-.->", "==>", "-->|label|", "--o"]
        );

        let labeled = completions[0]
            .iter()
            .find(|item| item.label == "-->|label|")
            .expect("editor-owned labeled edge candidate");
        assert_eq!(labeled.detail.as_deref(), Some("labeled edge operator"));
        assert_eq!(labeled.insert_text.as_deref(), Some("-->|${1:label}|"));
        assert_eq!(
            labeled.insert_text_format,
            super::CompletionInsertTextFormat::Snippet
        );
        assert_eq!(
            labeled
                .text_edit
                .as_ref()
                .map(|edit| edit.new_text.as_str()),
            Some("-->|${1:label}|")
        );
    }

    #[test]
    fn parser_expected_block_arrow_direction_uses_block_values() {
        let text = "block\n  blockArrow<[\"&nbsp;\"]>(r";
        let harness = SnapshotHarness::new();
        let snapshot = harness
            .analyze(
                "file:///tmp/example.mmd",
                1,
                text.to_string(),
                DocumentKind::Diagram,
            )
            .expect("test source should be accepted");

        let completion = completion_for_snapshot(
            &snapshot,
            Position::new(1, "  blockArrow<[\"&nbsp;\"]>(r".len()),
        );
        assert_eq!(
            completion.fact_source,
            Some(merman_analysis::FenceTextIndexSource::ParserRecovered)
        );

        let labels = completion
            .items
            .iter()
            .filter(|item| {
                item.data
                    .as_ref()
                    .is_some_and(|data| data.kind == CompletionDataKind::Direction)
            })
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(labels, vec!["right", "left", "up", "down", "x", "y"]);
        assert!(!labels.contains(&"LR"));
        assert!(!labels.contains(&"direction LR"));

        let item = completion
            .items
            .iter()
            .find(|item| item.label == "right")
            .expect("right direction completion");
        let edit = item.text_edit.as_ref().expect("direction text edit");
        assert_eq!(edit.new_text, "right");
        assert_eq!(edit.range.start.line, 1);
        assert_eq!(
            edit.range.start.character,
            "  blockArrow<[\"&nbsp;\"]>(".len()
        );
        assert_eq!(edit.range.end.line, 1);
        assert_eq!(
            edit.range.end.character,
            "  blockArrow<[\"&nbsp;\"]>(r".len()
        );
    }
}
