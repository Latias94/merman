use crate::snapshot::{DocumentSnapshot, FenceSnapshot};
use crate::types::{DocumentUri, Position, Range};
use merman_analysis::{ByteSpan, FenceTextIndexSource, SourceMap};
use merman_core::{
    EditorExpectedSyntaxKind, EditorRenamePolicy, EditorSemanticKind, EditorSemanticSymbol,
    preprocess::locate_frontmatter_block_controlled,
};
use merman_model::family::{DiagramFamilyId, diagram_type_family_id};
use merman_model::text::is_ecmascript_whitespace;
use merman_model::{OperationControl, SourceSpan};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
struct OutlineItem {
    name: String,
    detail: Option<String>,
    kind: EditorSemanticKind,
    fact_source: FenceTextIndexSource,
    span: ByteSpan,
    selection: ByteSpan,
    children: Vec<OutlineItem>,
}

impl OutlineItem {
    fn to_document_symbol(&self, source_map: &SourceMap) -> Option<EditorDocumentSymbol> {
        let range = range_from_span(source_map, self.span)?;
        let selection_range = range_from_span(source_map, self.selection)?;

        Some(EditorDocumentSymbol {
            name: self.name.clone(),
            detail: self.detail.clone(),
            kind: self.kind,
            fact_source: self.fact_source,
            range,
            selection_range,
            children: self
                .children
                .iter()
                .filter_map(|child| child.to_document_symbol(source_map))
                .collect(),
        })
    }

    fn hover_markdown(
        &self,
        fence_index: usize,
        diagram_type: Option<&str>,
    ) -> EditorMarkupContent {
        let mut value = format!("### {}\n\n", markdown_plain_text(&self.name));
        if let Some(detail) = &self.detail {
            value.push_str(&markdown_plain_text(detail));
            value.push_str("\n\n");
        }
        if let Some(kind) = diagram_type {
            value.push_str(&format!("Diagram: {}\n", markdown_plain_text(kind)));
        }
        value.push_str(&format!("Scope: fence {}\n", fence_index + 1));

        EditorMarkupContent { value }
    }
}

fn markdown_plain_text(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    let mut pending_space = false;
    for char in value.chars() {
        if matches!(char, '\r' | '\n') {
            pending_space = true;
            continue;
        }
        if pending_space && !escaped.is_empty() && !escaped.ends_with(' ') {
            escaped.push(' ');
        }
        pending_space = false;
        if is_markdown_control(char) {
            escaped.push('\\');
        }
        escaped.push(char);
    }
    escaped
}

fn is_markdown_control(char: char) -> bool {
    matches!(
        char,
        '\\' | '`'
            | '*'
            | '_'
            | '{'
            | '}'
            | '['
            | ']'
            | '('
            | ')'
            | '#'
            | '+'
            | '-'
            | '.'
            | '!'
            | '~'
            | '|'
            | '>'
    )
}

pub fn document_symbols(snapshot: &DocumentSnapshot) -> Vec<EditorDocumentSymbol> {
    snapshot
        .fences()
        .iter()
        .filter(|fence| !fence.text_index().source().is_unavailable())
        .map(outline_for_fence)
        .filter_map(|item| item.to_document_symbol(snapshot.source_map()))
        .collect()
}

pub fn search_document_symbols(
    snapshot: &DocumentSnapshot,
    query: &str,
) -> Vec<EditorSymbolInformation> {
    let query = query.trim();
    let query = if query.is_empty() {
        None
    } else {
        Some(query.to_lowercase())
    };
    let mut symbols = Vec::new();
    for fence in snapshot.fences() {
        if fence.text_index().source().is_unavailable() {
            continue;
        }
        let outline = outline_for_fence(fence);
        collect_document_symbol_matches(snapshot, &outline, None, query.as_deref(), &mut symbols);
    }

    sort_symbol_information(&mut symbols);
    symbols
}

pub fn selection_ranges(
    snapshot: &DocumentSnapshot,
    positions: &[Position],
) -> Vec<Option<EditorSelectionRange>> {
    if let [position] = positions {
        return vec![selection_range(snapshot, *position)];
    }

    let mut outlines = HashMap::new();
    positions
        .iter()
        .copied()
        .map(|position| {
            let fence = snapshot.fence_at_position(position)?;
            let offset = snapshot.byte_offset_for_position(position)?;
            let outline_item = offset
                .checked_sub(fence.body_range().start)
                .and_then(|relative| {
                    outlines
                        .entry(fence.index())
                        .or_insert_with(|| OutlineSelectionIndex::new(outline_symbols(fence)))
                        .item_at(relative)
                });
            selection_range_with_outline(snapshot, fence, offset, outline_item)
        })
        .collect()
}

pub fn selection_range(
    snapshot: &DocumentSnapshot,
    position: Position,
) -> Option<EditorSelectionRange> {
    let fence = snapshot.fence_at_position(position)?;
    let absolute_offset = snapshot.byte_offset_for_position(position)?;
    let outline_item = outline_symbol_at_offset(fence, absolute_offset);
    selection_range_with_outline(snapshot, fence, absolute_offset, outline_item)
}

fn selection_range_with_outline(
    snapshot: &DocumentSnapshot,
    fence: &FenceSnapshot,
    absolute_offset: usize,
    outline_item: Option<&EditorSemanticSymbol>,
) -> Option<EditorSelectionRange> {
    let mut spans = Vec::new();

    if let Some(relative_offset) = absolute_offset.checked_sub(fence.body_range().start)
        && let Some(item) = fence.text_index().semantic_item_at_offset(relative_offset)
    {
        push_selection_span(
            &mut spans,
            absolute_offset,
            absolute_source_span(fence, item.selection),
        );
        push_selection_span(
            &mut spans,
            absolute_offset,
            absolute_source_span(fence, item.span),
        );
    }

    if let Some(item) = outline_item {
        push_selection_span(
            &mut spans,
            absolute_offset,
            absolute_source_span(fence, item.selection),
        );
        push_selection_span(
            &mut spans,
            absolute_offset,
            absolute_source_span(fence, item.span),
        );
    }

    push_selection_span(&mut spans, absolute_offset, {
        let body_range = fence.body_range();
        ByteSpan {
            start: body_range.start,
            end: body_range.end,
        }
    });
    push_selection_span(&mut spans, absolute_offset, {
        let document_range = fence.document_range();
        ByteSpan {
            start: document_range.start,
            end: document_range.end,
        }
    });

    spans_to_selection_range(snapshot.source_map(), fence.text_index().source(), spans)
}

pub fn folding_ranges(snapshot: &DocumentSnapshot) -> Vec<EditorFoldingRange> {
    let mut ranges = Vec::new();

    for fence in snapshot.fences() {
        if fence.fence_delimiter().is_some() {
            push_folding_span(
                &mut ranges,
                snapshot.source_map(),
                fence.text_index().source(),
                trim_folding_span(snapshot.text(), {
                    let document_range = fence.document_range();
                    ByteSpan {
                        start: document_range.start,
                        end: document_range.end,
                    }
                }),
            );
        }

        if let Some(opening) = FrontmatterOpening::at_start(fence.text())
            && let Some(span) = opening.closed_span(fence)
        {
            push_folding_span(
                &mut ranges,
                snapshot.source_map(),
                fence.text_index().source(),
                absolute_span(fence, span),
            );
        }

        for child in outline_children(fence) {
            push_folding_span(
                &mut ranges,
                snapshot.source_map(),
                child.fact_source,
                trim_folding_span(snapshot.text(), child.span),
            );
        }
    }

    ranges.sort_by(|left, right| compare_range(&left.range, &right.range));
    ranges.dedup_by(|left, right| left.range == right.range);
    ranges
}

pub(super) struct FrontmatterOpening<'a> {
    pub(super) indent: &'a str,
    pub(super) body_start: usize,
    start: usize,
}

impl<'a> FrontmatterOpening<'a> {
    pub(super) fn at_start(source: &'a str) -> Option<Self> {
        let text = source.strip_prefix('\u{feff}').unwrap_or(source);
        let marker = text.trim_start_matches(is_frontmatter_space);
        let after_marker = marker
            .strip_prefix("---")?
            .trim_start_matches(is_frontmatter_space);
        let body = after_marker
            .strip_prefix("\r\n")
            .or_else(|| after_marker.strip_prefix(['\r', '\n']))?;

        Some(Self {
            indent: &text[..text.len() - marker.len()],
            body_start: source.len() - body.len(),
            start: source.len() - text.len(),
        })
    }

    pub(super) fn closed_span(&self, fence: &FenceSnapshot) -> Option<ByteSpan> {
        let source = fence.text();
        let end = if let Some(expected) = fence
            .text_index()
            .expected_syntax()
            .iter()
            .find(|expected| expected.kind == EditorExpectedSyntaxKind::Frontmatter)
        {
            expected.span.end
        } else {
            let location = locate_frontmatter_block_controlled(
                &source[self.start..],
                &OperationControl::new(),
            )
            .ok()??;
            self.start + location.full.end
        };
        let frontmatter = source
            .get(self.start..end)?
            .trim_end_matches(is_ecmascript_whitespace);
        Some(ByteSpan {
            start: self.start,
            end: self.start + frontmatter.len(),
        })
    }
}

pub(super) fn is_frontmatter_space(ch: char) -> bool {
    !matches!(ch, '\r' | '\n') && is_ecmascript_whitespace(ch)
}

pub(super) fn diagram_header_span(fence: &FenceSnapshot) -> Option<ByteSpan> {
    let source = fence.text();
    let mut start = match FrontmatterOpening::at_start(source) {
        Some(opening) => opening.closed_span(fence)?.end,
        None => 0,
    };
    for line in source[start..].split_inclusive(['\r', '\n']) {
        let content = line.trim_matches(is_ecmascript_whitespace);
        if !content.is_empty() && !content.starts_with("%%") {
            let start =
                start + line.len() - line.trim_start_matches(is_ecmascript_whitespace).len();
            return Some(ByteSpan {
                start,
                end: start + content.len(),
            });
        }
        start += line.len();
    }
    None
}

fn trim_folding_span(text: &str, mut span: ByteSpan) -> ByteSpan {
    while span.end > span.start {
        let previous = text.as_bytes()[span.end - 1];
        if !matches!(previous, b'\n' | b'\r') {
            break;
        }
        span.end -= 1;
    }
    span
}

pub fn hover(snapshot: &DocumentSnapshot, position: Position) -> Option<EditorHover> {
    let fence = snapshot.fence_at_position(position)?;
    if fence.text_index().source().is_unavailable() {
        return None;
    }
    let relative_offset = fence_relative_offset(snapshot, fence, position)?;
    if is_ecmascript_whitespace(fence.text().get(relative_offset..)?.chars().next()?) {
        return None;
    }
    let (item, diagram_type) =
        if let Some(item) = fence.text_index().semantic_item_at_offset(relative_offset) {
            (
                outline_item_from_semantic(fence, item),
                fence.diagram_type(),
            )
        } else if diagram_header_span(fence).is_some_and(|span| span.contains(relative_offset)) {
            (outline_root(fence), None)
        } else {
            return None;
        };

    Some(EditorHover {
        contents: item.hover_markdown(fence.index(), diagram_type),
        fact_source: item.fact_source,
        range: range_from_span(snapshot.source_map(), item.selection),
    })
}

pub fn goto_definition(snapshot: &DocumentSnapshot, position: Position) -> Option<EditorLocation> {
    let fence = snapshot.fence_at_position(position)?;
    let offset = fence_relative_offset(snapshot, fence, position)?;
    let item = fence.text_index().reference_item_at_offset(offset)?;
    let span = absolute_span(fence, fence.text_index().definition_span_for_item(item)?);
    let range = range_from_span(snapshot.source_map(), span)?;
    Some(EditorLocation {
        uri: snapshot.uri().clone(),
        fact_source: fence.text_index().source(),
        range,
    })
}

pub fn references(
    snapshot: &DocumentSnapshot,
    position: Position,
    include_declaration: bool,
) -> Option<Vec<EditorLocation>> {
    let fence = snapshot.fence_at_position(position)?;
    let offset = fence_relative_offset(snapshot, fence, position)?;
    let item = fence.text_index().reference_item_at_offset(offset)?;
    let mut locations = fence
        .text_index()
        .reference_spans_for_item(item)
        .into_iter()
        .filter_map(|span| {
            let span = absolute_span(fence, span);
            range_from_span(snapshot.source_map(), span).map(|range| EditorLocation {
                uri: snapshot.uri().clone(),
                fact_source: fence.text_index().source(),
                range,
            })
        })
        .collect::<Vec<_>>();

    if !include_declaration
        && let Some(range) = fence
            .text_index()
            .definition_span_for_item(item)
            .and_then(|span| range_from_span(snapshot.source_map(), absolute_span(fence, span)))
    {
        locations.retain(|location| location.range != range);
    }

    locations.sort_by(|a, b| compare_range(&a.range, &b.range));
    Some(locations)
}

pub fn prepare_rename(
    snapshot: &DocumentSnapshot,
    position: Position,
) -> Option<EditorPrepareRename> {
    let fence = snapshot.fence_at_position(position)?;
    let offset = fence_relative_offset(snapshot, fence, position)?;
    let item = fence.text_index().reference_item_at_offset(offset)?;
    if !rename_group_allows(fence, item, EditorRenamePolicy::is_renameable) {
        return None;
    }
    let selection = absolute_source_span(fence, item.selection);
    let range = range_from_span(snapshot.source_map(), selection)?;
    let placeholder = snapshot
        .text()
        .get(selection.start..selection.end)?
        .to_string();
    Some(EditorPrepareRename {
        fact_source: fence.text_index().source(),
        range,
        placeholder,
    })
}

pub fn rename(
    snapshot: &DocumentSnapshot,
    position: Position,
    new_name: &str,
) -> Result<Option<EditorWorkspaceEdit>, RenameError> {
    let fence = snapshot
        .fence_at_position(position)
        .ok_or(RenameError::OutsideFence)?;
    let offset =
        fence_relative_offset(snapshot, fence, position).ok_or(RenameError::NoRenameableSymbol)?;
    let item = fence
        .text_index()
        .reference_item_at_offset(offset)
        .ok_or(RenameError::NoRenameableSymbol)?;
    let class_name = fence.diagram_type().and_then(diagram_type_family_id)
        == Some(DiagramFamilyId::CLASS)
        && matches!(
            item.kind,
            EditorSemanticKind::Class | EditorSemanticKind::Namespace
        );
    if class_name {
        merman_core::editor::class_name_requires_backticks(new_name)
            .ok_or(RenameError::InvalidName)?;
    }
    if !rename_group_allows(fence, item, |policy| {
        if class_name && policy == EditorRenamePolicy::Identifier {
            true
        } else {
            policy.accepts(new_name)
        }
    }) {
        return Err(RenameError::InvalidName);
    }
    let family = fence.diagram_type().and_then(diagram_type_family_id);
    if family == Some(DiagramFamilyId::ER)
        && item.kind == EditorSemanticKind::Struct
        && new_name.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && er_rename_targets_initial_id_list(fence, item)
    {
        return Err(RenameError::InvalidName);
    }
    if family == Some(DiagramFamilyId::RADAR)
        && !merman_core::editor::is_valid_radar_identifier(new_name)
    {
        return Err(RenameError::InvalidName);
    }
    if family == Some(DiagramFamilyId::WARDLEY)
        && rename_has_unquoted_occurrence(fence, item)
        && !merman_core::editor::is_valid_wardley_bare_name(new_name)
    {
        return Err(RenameError::InvalidName);
    }
    if family == Some(DiagramFamilyId::BLOCK)
        && !merman_core::editor::is_valid_block_node_id(new_name)
    {
        return Err(RenameError::InvalidName);
    }
    if family == Some(DiagramFamilyId::REQUIREMENT)
        && !requirement_rename_accepts(fence, item, new_name)
    {
        return Err(RenameError::InvalidName);
    }
    let edit = rename_edits(snapshot, fence, item, new_name);
    if item.rename_policy == EditorRenamePolicy::FlowchartNodeId
        && item.name != new_name
        && let Some(changes) = edit
            .as_ref()
            .and_then(|edit| edit.changes.get(snapshot.uri()))
    {
        let (source, targets) = flowchart_rename_source(snapshot, fence, new_name, changes)
            .ok_or(RenameError::InvalidName)?;
        if !merman_core::editor::flowchart_rename_preserves_targets(
            &source, &item.name, new_name, &targets,
        ) {
            return Err(RenameError::InvalidName);
        }
    }
    Ok(edit)
}

fn rename_span_is_quoted(text: &str, start: usize, end: usize) -> bool {
    let before = start
        .checked_sub(1)
        .and_then(|idx| text.as_bytes().get(idx))
        .copied();
    let after = text.as_bytes().get(end).copied();
    matches!(
        (before, after),
        (Some(b'"'), Some(b'"')) | (Some(b'\''), Some(b'\''))
    )
}

fn rename_has_unquoted_occurrence(fence: &FenceSnapshot, item: &EditorSemanticSymbol) -> bool {
    let text = fence.text();
    fence
        .text_index()
        .reference_spans_for_item(item)
        .into_iter()
        .any(|span| !rename_span_is_quoted(text, span.start, span.end))
}

fn requirement_rename_accepts(
    fence: &FenceSnapshot,
    item: &EditorSemanticSymbol,
    new_name: &str,
) -> bool {
    let text = fence.text();
    let mut id_lists = fence
        .text_index()
        .expected_syntax()
        .iter()
        .filter(|expected| expected.kind == EditorExpectedSyntaxKind::IdList)
        .map(|expected| expected.span)
        .collect::<Vec<_>>();
    id_lists.sort_unstable_by_key(|span| span.end);

    for span in fence.text_index().reference_spans_for_item(item) {
        if rename_span_is_quoted(text, span.start, span.end) {
            continue;
        }
        if !merman_core::editor::is_valid_requirement_unquoted_name(new_name) {
            return false;
        }
        let in_id_list = id_lists
            .get(id_lists.partition_point(|list| list.end < span.end))
            .copied()
            .is_some_and(|list| list.start <= span.start && span.end <= list.end);
        if in_id_list && !merman_core::editor::is_valid_requirement_style_id(new_name) {
            return false;
        }
    }
    true
}

fn er_rename_targets_initial_id_list(fence: &FenceSnapshot, item: &EditorSemanticSymbol) -> bool {
    let text = fence.text();
    let mut id_lists = fence
        .text_index()
        .expected_syntax()
        .iter()
        .filter(|expected| expected.kind == EditorExpectedSyntaxKind::IdList)
        .map(|expected| expected.span)
        .collect::<Vec<_>>();
    id_lists.sort_unstable_by_key(|span| span.end);

    fence
        .text_index()
        .reference_spans_for_item(item)
        .into_iter()
        .any(|span| {
            let Some(list) = id_lists
                .get(id_lists.partition_point(|list| list.end < span.end))
                .copied()
                .filter(|list| list.start <= span.start && span.end <= list.end)
            else {
                return false;
            };
            // Only `<style>` directives (`style` / `classDef`) accept leading ASCII digits in an
            // ER idList (`STYLE_TEXT`). INITIAL `class` and `:::` idLists cannot express a
            // digit-leading name (neither bare nor quoted).
            !er_id_list_is_style_context(text, list.start)
        })
}

fn er_id_list_is_style_context(source: &str, list_start: usize) -> bool {
    let Some(before) = source.get(..list_start) else {
        return false;
    };
    let trimmed = before.trim_end_matches(is_ecmascript_whitespace);
    ["style", "classDef"].into_iter().any(|keyword| {
        trimmed.len() >= keyword.len()
            && trimmed
                .get(trimmed.len() - keyword.len()..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(keyword))
            && trimmed.as_bytes()[..trimmed.len() - keyword.len()]
                .last()
                .is_none_or(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
    })
}

fn flowchart_rename_source(
    snapshot: &DocumentSnapshot,
    fence: &FenceSnapshot,
    name: &str,
    edits: &[EditorTextEdit],
) -> Option<(String, Vec<SourceSpan>)> {
    let source = fence.text();
    let mut edited = String::with_capacity(source.len());
    let mut targets = Vec::with_capacity(edits.len());
    let mut cursor = 0;
    for edit in edits {
        let start = fence_relative_offset(snapshot, fence, edit.range.start)?;
        edited.push_str(source.get(cursor..start)?);
        let name_start = edited.len() + edit.new_text.find(name)?;
        targets.push(SourceSpan::new(name_start, name_start + name.len()));
        edited.push_str(&edit.new_text);
        cursor = fence_relative_offset(snapshot, fence, edit.range.end)?;
    }
    edited.push_str(source.get(cursor..)?);
    Some((edited, targets))
}

fn rename_edits(
    snapshot: &DocumentSnapshot,
    fence: &FenceSnapshot,
    item: &EditorSemanticSymbol,
    new_name: &str,
) -> Option<EditorWorkspaceEdit> {
    let spans = fence.text_index().reference_spans_for_item(item);
    let family = fence.diagram_type().and_then(diagram_type_family_id);
    if family == Some(DiagramFamilyId::CLASS)
        && matches!(
            item.kind,
            EditorSemanticKind::Class | EditorSemanticKind::Namespace
        )
    {
        let selections = spans
            .into_iter()
            .map(|span| SourceSpan::new(span.start, span.end))
            .collect::<Vec<_>>();
        let edits = merman_core::editor::class_rename_edits(fence.text(), &selections, new_name)?
            .into_iter()
            .map(|(span, new_text)| {
                Some(EditorTextEdit {
                    fact_source: fence.text_index().source(),
                    range: range_from_span(
                        snapshot.source_map(),
                        absolute_source_span(fence, span),
                    )?,
                    new_text,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        if edits.is_empty() {
            return None;
        }
        let mut changes = HashMap::new();
        changes.insert(snapshot.uri().clone(), edits);
        return Some(EditorWorkspaceEdit {
            fact_source: fence.text_index().source(),
            changes,
        });
    }
    let er_name = item.kind == EditorSemanticKind::Struct && family == Some(DiagramFamilyId::ER);
    let er_boundaries = er_name.then(|| {
        fence
            .text_index()
            .semantic_items()
            .iter()
            .filter(|candidate| {
                candidate.kind == item.kind && candidate.role.contributes_references()
            })
            .map(|candidate| (candidate.selection.start, candidate.selection.end))
            .unzip::<_, _, HashSet<_>, HashSet<_>>()
    });
    let er_quoted = er_name.then(|| {
        fence
            .text_index()
            .semantic_items()
            .iter()
            .filter(|candidate| {
                candidate.kind == item.kind
                    && candidate.role.contributes_references()
                    && candidate.span != candidate.selection
            })
            .map(|candidate| candidate.selection.start)
            .collect::<HashSet<_>>()
    });
    let mut er_id_lists = if er_name {
        fence
            .text_index()
            .expected_syntax()
            .iter()
            .filter(|expected| expected.kind == EditorExpectedSyntaxKind::IdList)
            .map(|expected| expected.span)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    er_id_lists.sort_unstable_by_key(|span| span.end);
    let numeric_er_name = er_name && new_name.as_bytes().first().is_some_and(u8::is_ascii_digit);
    let mut edits = spans
        .into_iter()
        .map(|span| {
            let adjacent_er_name = er_boundaries.as_ref().is_some_and(|(starts, ends)| {
                ends.contains(&span.start) || starts.contains(&span.end)
            });
            let in_id_list = er_id_lists
                .get(er_id_lists.partition_point(|list| list.end < span.end))
                .is_some_and(|list| list.start <= span.start && span.end <= list.end);
            let needs_quotes = (adjacent_er_name || numeric_er_name && !in_id_list)
                && !er_quoted
                    .as_ref()
                    .is_some_and(|quoted| quoted.contains(&span.start));
            let new_text = if needs_quotes {
                format!("\"{new_name}\"")
            } else {
                item.rename_policy.replacement_text(
                    new_name,
                    fence.text().get(..span.start)?,
                    fence.text().get(span.end..)?,
                )
            };
            let span = absolute_span(fence, span);
            let range = range_from_span(snapshot.source_map(), span)?;
            Some(EditorTextEdit {
                fact_source: fence.text_index().source(),
                range,
                new_text,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    if edits.is_empty() {
        return None;
    }
    edits.sort_by(|a, b| compare_range(&a.range, &b.range));

    let mut changes = HashMap::new();
    changes.insert(snapshot.uri().clone(), edits);
    Some(EditorWorkspaceEdit {
        fact_source: fence.text_index().source(),
        changes,
    })
}

fn rename_group_allows(
    fence: &FenceSnapshot,
    item: &EditorSemanticSymbol,
    predicate: impl Fn(EditorRenamePolicy) -> bool,
) -> bool {
    fence
        .text_index()
        .semantic_items()
        .iter()
        .filter(|candidate| {
            candidate.role.contributes_references()
                && candidate.name == item.name
                && candidate.kind == item.kind
        })
        .all(|candidate| predicate(candidate.rename_policy))
}

fn outline_for_fence(fence: &FenceSnapshot) -> OutlineItem {
    let mut root = outline_root(fence);
    root.children = outline_children(fence);
    root
}

fn outline_root(fence: &FenceSnapshot) -> OutlineItem {
    OutlineItem {
        name: fence_name(fence),
        detail: fence_detail(fence),
        kind: fence.text_index().family_semantics().outline_kind(),
        fact_source: fence.text_index().source(),
        span: {
            let document_range = fence.document_range();
            ByteSpan {
                start: document_range.start,
                end: document_range.end,
            }
        },
        selection: absolute_span(
            fence,
            diagram_header_span(fence).unwrap_or(ByteSpan { start: 0, end: 0 }),
        ),
        children: Vec::new(),
    }
}

fn outline_children(fence: &FenceSnapshot) -> Vec<OutlineItem> {
    outline_symbols(fence)
        .map(|item| outline_item_from_semantic(fence, item))
        .collect()
}

fn outline_symbols(fence: &FenceSnapshot) -> impl Iterator<Item = &EditorSemanticSymbol> {
    fence
        .text_index()
        .semantic_items()
        .iter()
        .filter(|item| item.role.contributes_outline())
}

fn outline_symbol_at_offset(fence: &FenceSnapshot, offset: usize) -> Option<&EditorSemanticSymbol> {
    outline_symbols(fence).find(|item| absolute_source_span(fence, item.span).contains(offset))
}

struct OutlineSelectionIndex<'a> {
    changes: Vec<(usize, Option<&'a EditorSemanticSymbol>)>,
}

impl<'a> OutlineSelectionIndex<'a> {
    fn new(items: impl Iterator<Item = &'a EditorSemanticSymbol>) -> Self {
        let items: Vec<_> = items.collect();
        let mut endpoints = Vec::with_capacity(2 * items.len());
        for (priority, item) in items.iter().enumerate() {
            let SourceSpan { start, end } = item.span;
            if start > end {
                continue;
            }
            endpoints.push((start, priority, true));
            let exclusive_end = if start == end {
                end.checked_add(1)
            } else {
                Some(end)
            };
            if let Some(end) = exclusive_end {
                endpoints.push((end, priority, false));
            }
        }
        endpoints.sort_unstable();

        let mut changes = Vec::new();
        let mut active = BTreeSet::new();
        for group in endpoints.chunk_by(|left, right| left.0 == right.0) {
            for &(_, priority, starts) in group {
                if starts {
                    active.insert(priority);
                } else {
                    active.remove(&priority);
                }
            }
            changes.push((group[0].0, active.first().map(|&priority| items[priority])));
        }
        Self { changes }
    }

    fn item_at(&self, offset: usize) -> Option<&'a EditorSemanticSymbol> {
        let next = self.changes.partition_point(|&(start, _)| start <= offset);
        self.changes.get(next.checked_sub(1)?)?.1
    }
}

fn outline_item_from_semantic(fence: &FenceSnapshot, item: &EditorSemanticSymbol) -> OutlineItem {
    OutlineItem {
        name: item.name.clone(),
        detail: item.detail.clone(),
        kind: item.kind,
        fact_source: fence.text_index().source(),
        span: absolute_source_span(fence, item.span),
        selection: absolute_source_span(fence, item.selection),
        children: Vec::new(),
    }
}

fn collect_document_symbol_matches(
    snapshot: &DocumentSnapshot,
    item: &OutlineItem,
    container_name: Option<&str>,
    query: Option<&str>,
    symbols: &mut Vec<EditorSymbolInformation>,
) {
    if query.is_none_or(|query| document_symbol_matches(&item.name, query))
        && let Some(location) = document_symbol_location(snapshot, item)
    {
        symbols.push(EditorSymbolInformation {
            name: item.name.clone(),
            kind: item.kind,
            fact_source: item.fact_source,
            location,
            container_name: container_name.map(str::to_string),
        });
    }

    let container_name = Some(item.name.as_str());
    for child in &item.children {
        collect_document_symbol_matches(snapshot, child, container_name, query, symbols);
    }
}

fn document_symbol_matches(name: &str, query: &str) -> bool {
    name.to_lowercase().contains(query)
}

fn document_symbol_location(
    snapshot: &DocumentSnapshot,
    item: &OutlineItem,
) -> Option<EditorLocation> {
    let range = range_from_span(snapshot.source_map(), item.selection)?;
    Some(EditorLocation {
        uri: snapshot.uri().clone(),
        fact_source: item.fact_source,
        range,
    })
}

fn sort_symbol_information(symbols: &mut [EditorSymbolInformation]) {
    symbols.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.location.uri.as_str().cmp(right.location.uri.as_str()))
            .then_with(|| compare_range(&left.location.range, &right.location.range))
            .then_with(|| left.container_name.cmp(&right.container_name))
    });
}

fn fence_relative_offset(
    snapshot: &DocumentSnapshot,
    fence: &FenceSnapshot,
    position: Position,
) -> Option<usize> {
    snapshot
        .byte_offset_for_position(position)?
        .checked_sub(fence.body_range().start)
}

fn absolute_span(fence: &FenceSnapshot, span: ByteSpan) -> ByteSpan {
    ByteSpan {
        start: fence.body_range().start + span.start,
        end: fence.body_range().start + span.end,
    }
}

fn absolute_source_span(fence: &FenceSnapshot, span: SourceSpan) -> ByteSpan {
    absolute_span(
        fence,
        ByteSpan {
            start: span.start,
            end: span.end,
        },
    )
}

fn push_selection_span(spans: &mut Vec<ByteSpan>, offset: usize, span: ByteSpan) {
    if span.start >= span.end || !span.contains(offset) || spans.contains(&span) {
        return;
    }

    spans.push(span);
}

fn spans_to_selection_range(
    source_map: &SourceMap,
    fact_source: FenceTextIndexSource,
    spans: Vec<ByteSpan>,
) -> Option<EditorSelectionRange> {
    let mut parent = None;

    for span in spans.into_iter().rev() {
        let range = range_from_span(source_map, span)?;
        parent = Some(EditorSelectionRange {
            range,
            fact_source,
            parent: parent.map(Box::new),
        });
    }

    parent
}

fn push_folding_span(
    ranges: &mut Vec<EditorFoldingRange>,
    source_map: &SourceMap,
    fact_source: FenceTextIndexSource,
    span: ByteSpan,
) {
    let Some(range) = range_from_span(source_map, span) else {
        return;
    };
    if range.start.line >= range.end.line {
        return;
    }

    ranges.push(EditorFoldingRange {
        range,
        kind: EditorFoldingRangeKind::Region,
        fact_source,
    });
}

fn fence_name(fence: &FenceSnapshot) -> String {
    match fence.diagram_type() {
        Some(kind) => format!("{kind} diagram"),
        None => "Mermaid diagram".to_string(),
    }
}

fn fence_detail(fence: &FenceSnapshot) -> Option<String> {
    let prefixes = fence
        .text_index()
        .directive_prefixes()
        .cloned()
        .collect::<Vec<_>>();
    (!prefixes.is_empty()).then(|| format!("directives {}", prefixes.join(", ")))
}

pub(super) fn range_from_span(source_map: &SourceMap, span: ByteSpan) -> Option<Range> {
    source_map.span(span.start, span.end).ok().map(|span| {
        Range::new(
            Position::new(span.lsp_range.start.line, span.lsp_range.start.character),
            Position::new(span.lsp_range.end.line, span.lsp_range.end.character),
        )
    })
}

fn compare_range(left: &Range, right: &Range) -> std::cmp::Ordering {
    (
        left.start.line,
        left.start.character,
        left.end.line,
        left.end.character,
    )
        .cmp(&(
            right.start.line,
            right.start.character,
            right.end.line,
            right.end.character,
        ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorDocumentSymbol {
    pub name: String,
    pub detail: Option<String>,
    pub kind: EditorSemanticKind,
    pub fact_source: FenceTextIndexSource,
    pub range: Range,
    pub selection_range: Range,
    pub children: Vec<EditorDocumentSymbol>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorSelectionRange {
    pub range: Range,
    pub parent: Option<Box<EditorSelectionRange>>,
    pub fact_source: FenceTextIndexSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorFoldingRange {
    pub range: Range,
    pub kind: EditorFoldingRangeKind,
    pub fact_source: FenceTextIndexSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorFoldingRangeKind {
    Region,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorSymbolInformation {
    pub name: String,
    pub kind: EditorSemanticKind,
    pub fact_source: FenceTextIndexSource,
    pub location: EditorLocation,
    pub container_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorLocation {
    pub uri: DocumentUri,
    pub fact_source: FenceTextIndexSource,
    pub range: Range,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorHover {
    pub contents: EditorMarkupContent,
    pub fact_source: FenceTextIndexSource,
    pub range: Option<Range>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorMarkupContent {
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorPrepareRename {
    pub fact_source: FenceTextIndexSource,
    pub range: Range,
    pub placeholder: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorWorkspaceEdit {
    pub fact_source: FenceTextIndexSource,
    pub changes: HashMap<DocumentUri, Vec<EditorTextEdit>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorTextEdit {
    pub fact_source: FenceTextIndexSource,
    pub range: Range,
    pub new_text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameError {
    InvalidName,
    OutsideFence,
    NoRenameableSymbol,
}

impl fmt::Display for RenameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidName => "new name is not valid for this symbol's Mermaid grammar",
            Self::OutsideFence => "position is outside a Mermaid fence",
            Self::NoRenameableSymbol => "no renameable symbol at the requested position",
        };
        formatter.write_str(message)
    }
}

#[cfg(test)]
mod tests {
    use super::{EditorSemanticKind, EditorSemanticSymbol, OutlineSelectionIndex, SourceSpan};

    #[test]
    fn outline_selection_preserves_first_item_priority_for_overlaps() {
        let items = [
            ("point", 8, 8),
            ("nested", 5, 7),
            ("outer", 2, 10),
            ("crossing", 0, 4),
            ("same start", 2, 12),
            ("adjacent", 12, 13),
        ]
        .map(|(name, start, end)| {
            let span = SourceSpan::new(start, end);
            EditorSemanticSymbol::outline(name, None, EditorSemanticKind::Namespace, span, span)
        });
        let index = OutlineSelectionIndex::new(items.iter());
        let actual = (0..14)
            .map(|offset| index.item_at(offset).map(|item| item.name.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            actual,
            [
                Some("crossing"),
                Some("crossing"),
                Some("outer"),
                Some("outer"),
                Some("outer"),
                Some("nested"),
                Some("nested"),
                Some("outer"),
                Some("point"),
                Some("outer"),
                Some("same start"),
                Some("same start"),
                Some("adjacent"),
                None,
            ]
        );
    }
}
