//! Locates Mermaid frontmatter and decodes its YAML fields.

use crate::scan::controlled::{
    ControlledScanCheckpoints, find_ascii_pattern_controlled, find_line_break_controlled,
    push_str_controlled,
};
use merman_model::config::CompatibilityPolicy;
use merman_model::text::is_ecmascript_whitespace;
use merman_model::{OperationControl, OperationControlResult};
#[cfg(feature = "yaml")]
use serde_json::{Map, Value};
use std::borrow::Cow;

#[cfg(feature = "yaml")]
mod config;
#[cfg(feature = "yaml")]
pub use config::{
    DecodedFrontmatter, FrontmatterFields, decode_frontmatter_controlled,
    frontmatter_config_namespaces, frontmatter_config_routes, parse_frontmatter_yaml_fields,
    parse_frontmatter_yaml_fields_controlled,
};
#[cfg(feature = "yaml-editor")]
pub use config::{decode_frontmatter_with_evidence_controlled, parse_frontmatter_order_json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrontmatterByteSpan {
    pub start: usize,
    pub end: usize,
}

/// Source-backed frontmatter bounds found without materializing a dedented body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrontmatterBlockLocation<'a> {
    pub full: FrontmatterByteSpan,
    pub body: FrontmatterByteSpan,
    pub indent: &'a str,
    pub stripped: &'a str,
}

#[derive(Debug, Clone)]
pub struct FrontmatterBlock<'a> {
    pub full: FrontmatterByteSpan,
    pub body: FrontmatterByteSpan,
    pub indent: &'a str,
    pub dedented_body: Cow<'a, str>,
    pub stripped: &'a str,
}

/// Splits an optional frontmatter block using a private, non-cancellable parse control.
pub fn split_frontmatter_block(input: &str) -> Option<FrontmatterBlock<'_>> {
    let control = OperationControl::new();
    split_frontmatter_block_controlled(input, &control)
        .expect("a private parse control cannot be cancelled")
}

/// Parses frontmatter fields with caller-owned nesting and materialization budgets.
#[cfg(feature = "yaml")]
pub fn parse_frontmatter_yaml_fields_bounded_controlled(
    input: &str,
    max_input_bytes: usize,
    max_nesting_depth: usize,
    max_materialized_bytes: usize,
    control: &OperationControl,
) -> OperationControlResult<Result<Map<String, Value>, String>> {
    let parsed = crate::yaml::parse_yaml_value_with_limits_controlled(
        input,
        max_input_bytes,
        max_nesting_depth,
        max_materialized_bytes,
        control,
    )?;
    Ok(frontmatter_fields_from_yaml_value(parsed))
}

/// Applies the frontmatter object rule to a raw or source-captured YAML value.
#[cfg(feature = "yaml")]
fn frontmatter_fields_from_yaml_value(
    parsed: Result<Value, String>,
) -> Result<Map<String, Value>, String> {
    match parsed? {
        Value::Object(map) => Ok(map),
        other => {
            merman_model::json::drop_value_nonrecursive(other);
            Ok(Map::new())
        }
    }
}

/// Locates an optional frontmatter block without allocating a dedented body.
pub fn locate_frontmatter_block_controlled<'a>(
    input: &'a str,
    control: &OperationControl,
) -> OperationControlResult<Option<FrontmatterBlockLocation<'a>>> {
    let mut checkpoints = ControlledScanCheckpoints::new(control)?;
    let indent_end = frontmatter_indent_end_controlled(input, &mut checkpoints)?;
    let indent = &input[..indent_end];
    if !input[indent_end..].starts_with("---") {
        checkpoints.finish()?;
        return Ok(None);
    }

    // Match Mermaid's greedy opening whitespace and lazy body without regex backtracking.
    let after_opening_fence = indent_end + 3;
    let mut last_opening = None;
    let mut previous_opening_end = None;
    for (offset, ch) in input[after_opening_fence..].char_indices() {
        checkpoints.scanned(ch.len_utf8())?;
        if !is_ecmascript_whitespace(ch) {
            break;
        }
        let position = after_opening_fence + offset;
        if let Some(end) = frontmatter_line_break_end(input, position) {
            previous_opening_end = last_opening.replace((position, end)).map(|(_, end)| end);
        }
    }
    let Some((opening_break, body_start)) = last_opening else {
        checkpoints.finish()?;
        return Ok(None);
    };

    let mut search_start = body_start;
    let (body_start, body_end, end) = loop {
        let Some((body_end, next_line_start)) =
            find_physical_line_ending_controlled(input, search_start, &mut checkpoints)?
        else {
            if let Some(previous_end) = previous_opening_end
                && let Some(end) = frontmatter_closing_end_controlled(
                    input,
                    opening_break,
                    indent,
                    &mut checkpoints,
                )?
            {
                break (previous_end, opening_break, end);
            }
            checkpoints.finish()?;
            return Ok(None);
        };
        if let Some(end) =
            frontmatter_closing_end_controlled(input, body_end, indent, &mut checkpoints)?
        {
            break (body_start, body_end, end);
        }
        search_start = next_line_start;
    };
    checkpoints.finish()?;
    Ok(Some(FrontmatterBlockLocation {
        full: FrontmatterByteSpan { start: 0, end },
        body: FrontmatterByteSpan {
            start: body_start,
            end: body_end,
        },
        indent,
        stripped: &input[end..],
    }))
}

/// Locates the fenced block for a selected input contract. Only the returned full range is
/// frontmatter; in particular, callers must retain any preamble before that range.
pub fn locate_versioned_frontmatter_controlled<'a>(
    input: &'a str,
    policy: CompatibilityPolicy,
    control: &OperationControl,
) -> OperationControlResult<Option<FrontmatterBlockLocation<'a>>> {
    if !policy.is_mermaid_13() {
        return locate_frontmatter_block_controlled(input, control);
    }
    let mut checkpoints = ControlledScanCheckpoints::new(control)?;
    let Some((start, fence)) = frontmatter_preamble_end(input, &mut checkpoints)? else {
        checkpoints.finish()?;
        return Ok(None);
    };
    let Some((_, body_start)) = fence_line_end(input, fence, &mut checkpoints)? else {
        checkpoints.finish()?;
        return Ok(None);
    };
    let indent = &input[start..fence];
    let mut line_start = body_start;
    let mut body_end = body_start;
    while line_start < input.len() {
        if frontmatter_has_prefix_controlled(&input[line_start..], indent, &mut checkpoints)?
            && let Some((_, end)) =
                fence_line_end(input, line_start + indent.len(), &mut checkpoints)?
        {
            checkpoints.finish()?;
            return Ok(Some(FrontmatterBlockLocation {
                full: FrontmatterByteSpan { start, end },
                body: FrontmatterByteSpan {
                    start: body_start,
                    end: body_end,
                },
                indent,
                stripped: &input[end..],
            }));
        }
        let Some((end, next)) =
            find_physical_line_ending_controlled(input, line_start, &mut checkpoints)?
        else {
            break;
        };
        body_end = end;
        line_start = next;
    }
    checkpoints.finish()?;
    Ok(None)
}

#[cfg(feature = "yaml")]
fn decode_fenced_frontmatter<'a>(
    input: &'a str,
    capture_keys: bool,
    control: &OperationControl,
) -> OperationControlResult<Option<DecodedFrontmatter<'a>>> {
    #[cfg(feature = "yaml-editor")]
    if capture_keys {
        return decode_frontmatter_with_evidence_controlled(input, control);
    }
    let _ = capture_keys;
    decode_frontmatter_controlled(input, control)
}

/// Decodes frontmatter under the selected version and anchor policy, with original input ranges.
#[cfg(feature = "yaml")]
pub fn decode_versioned_frontmatter_controlled<'a>(
    input: &'a str,
    policy: CompatibilityPolicy,
    reject_anchors: bool,
    capture_keys: bool,
    control: &OperationControl,
) -> OperationControlResult<Option<DecodedFrontmatter<'a>>> {
    if !policy.is_mermaid_13() && !reject_anchors {
        return decode_fenced_frontmatter(input, capture_keys, control);
    }
    let Some(location) = locate_versioned_frontmatter_controlled(input, policy, control)? else {
        return Ok(None);
    };
    let body = &input[location.body.start..location.body.end];
    let without_fields = |result, error_span| DecodedFrontmatter {
        full: location.full,
        result,
        error_span,
        grid_placements: None,
        #[cfg(feature = "yaml-editor")]
        body: location.body,
        #[cfg(feature = "yaml-editor")]
        keys: Vec::new(),
        #[cfg(feature = "yaml-editor")]
        rewrite_safe: error_span.is_none(),
        #[cfg(feature = "yaml-editor")]
        insert_order: (capture_keys && error_span.is_none())
            .then_some(crate::yaml::YamlInsertOrder::NoRoutes),
        #[cfg(feature = "yaml-editor")]
        config_replacement: None,
        indent: location.indent,
    };
    if reject_anchors {
        if body.len() > crate::yaml::YAML_PARSER_MAX_INPUT_BYTES {
            return Ok(Some(without_fields(
                Err(format!(
                    "YAML input exceeds the safe parser budget of {} bytes",
                    crate::yaml::YAML_PARSER_MAX_INPUT_BYTES
                )),
                Some(merman_model::SourceSpan::new(
                    location.body.start,
                    location.body.end,
                )),
            )));
        }
        let yaml = dedent_frontmatter_body_controlled(body, location.indent, control)?;
        if crate::yaml::contains_yaml_anchor_controlled(&yaml, control)? {
            return Ok(Some(without_fields(
                Err("YAML anchors and aliases are not supported in this context".to_owned()),
                Some(merman_model::SourceSpan::new(
                    location.body.start,
                    location.body.end,
                )),
            )));
        }
    }
    if !policy.is_mermaid_13() {
        return decode_fenced_frontmatter(input, capture_keys, control);
    }

    let fenced = &input[location.full.start..location.full.end];
    let terminated = if fenced.ends_with(['\r', '\n']) {
        Cow::Borrowed(fenced)
    } else if fenced.len() > crate::yaml::YAML_PARSER_MAX_INPUT_BYTES {
        return Ok(Some(without_fields(
            Err(format!(
                "YAML input exceeds the safe parser budget of {} bytes",
                crate::yaml::YAML_PARSER_MAX_INPUT_BYTES
            )),
            Some(merman_model::SourceSpan::new(
                location.body.start,
                location.body.end,
            )),
        )));
    } else {
        let mut checkpoints = ControlledScanCheckpoints::new(control)?;
        let mut terminated = String::with_capacity(fenced.len() + 1);
        push_str_controlled(&mut terminated, fenced, &mut checkpoints)?;
        terminated.push('\n');
        checkpoints.finish()?;
        Cow::Owned(terminated)
    };
    let Some(decoded) = decode_fenced_frontmatter(&terminated, capture_keys, control)? else {
        return Ok(Some(without_fields(
            Ok(FrontmatterFields {
                fields: Map::new(),
                title: None,
                display_mode: None,
            }),
            None,
        )));
    };
    let offset = location.full.start;
    let rebase = |span: merman_model::SourceSpan| {
        merman_model::SourceSpan::new(offset + span.start, offset + span.end)
    };
    let mut grid_placements = decoded.grid_placements;
    if let Some(placements) = &mut grid_placements {
        for span in placements.key_spans_mut().flatten() {
            span.start += offset;
            span.end += offset;
        }
    }
    Ok(Some(DecodedFrontmatter {
        full: location.full,
        result: decoded.result,
        error_span: decoded.error_span.map(rebase),
        grid_placements,
        #[cfg(feature = "yaml-editor")]
        body: FrontmatterByteSpan {
            start: offset + decoded.body.start,
            end: offset + decoded.body.end,
        },
        #[cfg(feature = "yaml-editor")]
        keys: decoded
            .keys
            .into_iter()
            .map(|mut key| {
                if let Some(span) = &mut key.span {
                    span.start += offset;
                    span.end += offset;
                }
                key
            })
            .collect(),
        #[cfg(feature = "yaml-editor")]
        rewrite_safe: decoded.rewrite_safe,
        #[cfg(feature = "yaml-editor")]
        insert_order: decoded.insert_order,
        #[cfg(feature = "yaml-editor")]
        config_replacement: decoded.config_replacement.map(|mut replacement| {
            replacement.value_span = rebase(replacement.value_span);
            replacement
        }),
        indent: location.indent,
    }))
}

fn frontmatter_preamble_end(
    input: &str,
    checkpoints: &mut ControlledScanCheckpoints<'_>,
) -> OperationControlResult<Option<(usize, usize)>> {
    let eof = input.len();
    let mut cursor = if input.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let mut line_start = cursor;
    let mut close = 0;
    let mut next_open = 0;
    let mut cached_line_end = 0;
    while cursor < eof {
        let offset = cursor + frontmatter_indent_end_controlled(&input[cursor..], checkpoints)?;
        let rest = &input[offset..];
        if cursor == line_start && rest.starts_with("---") {
            return Ok(Some((line_start, offset)));
        }
        if rest.starts_with("%%{") {
            let body_start = offset + 3;
            if close < body_start {
                close = find_ascii_pattern_controlled(input, body_start, b"}%%", checkpoints)?
                    .unwrap_or(eof);
            }
            if next_open < body_start {
                next_open = find_ascii_pattern_controlled(input, body_start, b"%%{", checkpoints)?
                    .unwrap_or(eof);
            }
            if close < next_open {
                cursor = close + 3;
                continue;
            }
            if cached_line_end <= offset {
                cached_line_end = find_physical_line_ending_controlled(input, offset, checkpoints)?
                    .map_or(eof, |(_, end)| end);
            }
            if next_open < cached_line_end {
                cursor = next_open;
                continue;
            }
        }
        let end = if rest.starts_with("%%") {
            find_physical_line_ending_controlled(input, offset, checkpoints)?.map(|(_, end)| end)
        } else {
            frontmatter_line_break_end(input, offset)
        };
        let Some(end) = end else {
            return Ok(None);
        };
        cursor = end;
        line_start = end;
    }
    Ok(None)
}

fn fence_line_end(
    input: &str,
    fence: usize,
    checkpoints: &mut ControlledScanCheckpoints<'_>,
) -> OperationControlResult<Option<(usize, usize)>> {
    if !input[fence..].starts_with("---") {
        return Ok(None);
    }
    let after = fence + 3;
    let end = after + frontmatter_indent_end_controlled(&input[after..], checkpoints)?;
    Ok(if end == input.len() {
        Some((end, end))
    } else {
        frontmatter_line_break_end(input, end).map(|next| (end, next))
    })
}

/// Splits an optional frontmatter block while observing cooperative cancellation.
pub fn split_frontmatter_block_controlled<'a>(
    input: &'a str,
    control: &OperationControl,
) -> OperationControlResult<Option<FrontmatterBlock<'a>>> {
    let Some(location) = locate_frontmatter_block_controlled(input, control)? else {
        return Ok(None);
    };
    let body = &input[location.body.start..location.body.end];
    let dedented_body = dedent_frontmatter_body_controlled(body, location.indent, control)?;
    control.checkpoint()?;
    Ok(Some(FrontmatterBlock {
        full: location.full,
        body: location.body,
        indent: location.indent,
        dedented_body,
        stripped: location.stripped,
    }))
}

pub fn find_physical_line_ending_controlled(
    input: &str,
    start: usize,
    checkpoints: &mut ControlledScanCheckpoints<'_>,
) -> OperationControlResult<Option<(usize, usize)>> {
    let Some(offset) = find_line_break_controlled(input, start, checkpoints)? else {
        return Ok(None);
    };
    let bytes = input.as_bytes();
    let has_crlf = bytes[offset] == b'\r' && bytes.get(offset + 1) == Some(&b'\n');
    if has_crlf {
        checkpoints.scanned(1)?;
    }
    Ok(Some((offset, offset + 1 + usize::from(has_crlf))))
}

fn frontmatter_indent_end_controlled(
    line: &str,
    checkpoints: &mut ControlledScanCheckpoints<'_>,
) -> OperationControlResult<usize> {
    let mut end = 0usize;
    for (idx, ch) in line.char_indices() {
        checkpoints.scanned(ch.len_utf8())?;
        if ch == '\n' || ch == '\r' || !is_ecmascript_whitespace(ch) {
            break;
        }
        end = idx + ch.len_utf8();
    }
    Ok(end)
}

fn frontmatter_line_break_end(input: &str, position: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    match bytes.get(position).copied()? {
        b'\r' => Some(position + 1 + usize::from(bytes.get(position + 1) == Some(&b'\n'))),
        b'\n' if position == 0 || bytes[position - 1] != b'\r' => Some(position + 1),
        _ => None,
    }
}

fn frontmatter_closing_end_controlled(
    input: &str,
    preceding_line_break: usize,
    indent: &str,
    checkpoints: &mut ControlledScanCheckpoints<'_>,
) -> OperationControlResult<Option<usize>> {
    let Some(fence_start) = frontmatter_line_break_end(input, preceding_line_break) else {
        return Ok(None);
    };
    if !frontmatter_has_prefix_controlled(&input[fence_start..], indent, checkpoints)? {
        return Ok(None);
    }
    let fence_end = fence_start + indent.len();
    if !input[fence_end..].starts_with("---") {
        return Ok(None);
    }
    let whitespace_start = fence_end + 3;
    let mut end = None;
    for (offset, ch) in input[whitespace_start..].char_indices() {
        checkpoints.scanned(ch.len_utf8())?;
        if !is_ecmascript_whitespace(ch) {
            break;
        }
        if let Some(break_end) = frontmatter_line_break_end(input, whitespace_start + offset) {
            end = Some(break_end);
        }
    }
    Ok(end)
}

pub fn frontmatter_has_prefix_controlled(
    text: &str,
    prefix: &str,
    checkpoints: &mut ControlledScanCheckpoints<'_>,
) -> OperationControlResult<bool> {
    if text.len() < prefix.len() {
        return Ok(false);
    }
    for (actual, expected) in text.as_bytes()[..prefix.len()]
        .iter()
        .zip(prefix.as_bytes())
    {
        checkpoints.scanned(1)?;
        if actual != expected {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn dedent_frontmatter_body_controlled<'a>(
    body: &'a str,
    indent: &str,
    control: &OperationControl,
) -> OperationControlResult<Cow<'a, str>> {
    if indent.is_empty() {
        control.checkpoint()?;
        return Ok(Cow::Borrowed(body));
    }

    let mut checkpoints = ControlledScanCheckpoints::new(control)?;
    let mut out = String::with_capacity(body.len());
    let mut line_start = 0usize;
    loop {
        let line_ending = find_physical_line_ending_controlled(body, line_start, &mut checkpoints)?;
        let (line_end, next_line_start) = line_ending.unwrap_or((body.len(), body.len()));
        let line = &body[line_start..line_end];
        let content = if frontmatter_has_prefix_controlled(line, indent, &mut checkpoints)? {
            &line[indent.len()..]
        } else {
            line
        };
        push_str_controlled(&mut out, content, &mut checkpoints)?;
        if line_end == body.len() {
            break;
        }
        push_str_controlled(&mut out, &body[line_end..next_line_start], &mut checkpoints)?;
        if next_line_start == body.len() {
            break;
        }
        line_start = next_line_start;
    }
    checkpoints.finish()?;
    Ok(Cow::Owned(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locator_stops_after_the_closing_fence() {
        let body = "flowchart TD\r\n".to_owned() + &"A-->B\r\n".repeat(10_000);
        let source = format!("---\r\ntitle: Example\r\n---\r\n{body}");
        let control = OperationControl::new();
        control.cancel_after_checkpoints(3);
        let block = locate_frontmatter_block_controlled(&source, &control)
            .unwrap()
            .unwrap();
        assert_eq!(block.stripped, body);
        assert_eq!(&source[block.body.start..block.body.end], "title: Example");
    }
}
