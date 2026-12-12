//! Source-backed related locations, actionable help hints, and diagram-header typo suggestions.
//!
//! Enriches structured [`ParseDiagnostic`] values before preprocessed spans are remapped back
//! into original user source coordinates so every primary and related span shares the exact same
//! source mapping.

use crate::{
    OperationControl, OperationControlResult, ParseDiagnostic, ParseDiagnosticRelated, SourceSpan,
};

const MAX_CONTEXT_SCAN_BYTES: usize = 256 * 1024;
const CHECKPOINT_STRIDE_BYTES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockSyntax {
    Flowchart,
    Sequence,
    Block,
    Braces,
    None,
}

fn block_syntax_for_diagram(diagram_type: &str) -> BlockSyntax {
    let lower = diagram_type.to_ascii_lowercase();
    if lower.starts_with("flowchart")
        || lower == "graph"
        || lower.starts_with("swimlane")
        || lower.starts_with("agentflow")
    {
        BlockSyntax::Flowchart
    } else if lower.starts_with("sequence") {
        BlockSyntax::Sequence
    } else if lower.starts_with("block") {
        BlockSyntax::Block
    } else if lower.starts_with("state")
        || lower.starts_with("class")
        || lower.starts_with("er")
        || lower.starts_with("architecture")
        || lower == "zenuml"
    {
        BlockSyntax::Braces
    } else {
        BlockSyntax::None
    }
}

/// Enriches a [`ParseDiagnostic`] with source-backed related opener spans and actionable help
/// text when the parser has not already supplied them.
pub(crate) fn enrich_parse_diagnostic_controlled(
    diagram_type: &str,
    source: &str,
    mut diagnostic: ParseDiagnostic,
    control: &OperationControl,
) -> OperationControlResult<ParseDiagnostic> {
    control.checkpoint()?;
    if source.is_empty() || source.len() > MAX_CONTEXT_SCAN_BYTES {
        return Ok(diagnostic);
    }
    if !diagnostic.related().is_empty() && diagnostic.help().is_some() {
        return Ok(diagnostic);
    }

    let error_span = diagnostic.span();
    if let Some(span) = error_span
        && (span.start > source.len()
            || span.end > source.len()
            || !source.is_char_boundary(span.start)
            || !source.is_char_boundary(span.end))
    {
        return Ok(diagnostic);
    }
    let error_offset = error_span.map(|span| span.start).unwrap_or(source.len());
    let Some(tail) = source.get(error_offset..) else {
        return Ok(diagnostic);
    };
    let near_eof = tail.trim().is_empty();
    let msg_lower = diagnostic.message().to_ascii_lowercase();
    let block_syntax = block_syntax_for_diagram(diagram_type);
    let explicitly_expects_block_close = msg_lower.contains("expected \"end\"")
        || msg_lower.contains("expected end")
        || msg_lower.contains("expected \"}\"")
        || msg_lower.contains("expected `}`")
        || msg_lower.contains("eof inside");

    // 1. When the parser explicitly expects a block closer, prioritize block-opener tracking over
    // inline delimiter heuristics so free text or punctuation never shadows the unclosed block.
    if block_syntax != BlockSyntax::None && explicitly_expects_block_close {
        let block_scan = scan_block_openers(source, error_offset, block_syntax, control)?;
        if let Some(opener) = block_scan.openers.last() {
            apply_block_opener_enrichment(&mut diagnostic, error_span, opener);
            return Ok(diagnostic);
        }
    }

    // 2. Check for an unclosed quote or inline delimiter (`[`, `(`, `{`) on the failing line for
    // diagram families with structured inline delimiters (excluding free-text sequence messages).
    if matches!(
        block_syntax,
        BlockSyntax::Flowchart | BlockSyntax::Block | BlockSyntax::Braces
    ) && let Some((related, help)) =
        find_unclosed_inline_delimiter(source, error_offset, block_syntax, control)?
    {
        let overlaps_primary = error_span
            .is_some_and(|span| span.start <= related.span.start && related.span.end <= span.end);
        if diagnostic.related().is_empty() && !overlaps_primary {
            diagnostic = diagnostic.with_related(related.message, related.span);
        }
        if diagnostic.help().is_none() {
            diagnostic = diagnostic.with_help(help);
        }
        return Ok(diagnostic);
    }

    // 3. Check block-level openers (`subgraph`/`end`, `loop`/`alt`/`opt`/`par`/`rect`/`box`/`end`,
    // `block`/`end`, or `{`/`}` in state/class/er/architecture/zenuml).
    if block_syntax != BlockSyntax::None {
        let block_scan = scan_block_openers(source, error_offset, block_syntax, control)?;
        let expects_close = near_eof
            || explicitly_expects_block_close
            || msg_lower.contains("end of input")
            || msg_lower.contains("unclosed");

        if expects_close && let Some(opener) = block_scan.openers.last() {
            apply_block_opener_enrichment(&mut diagnostic, error_span, opener);
            return Ok(diagnostic);
        }

        // Check for a stray/unmatched `end` or `}` at the error span.
        if block_scan.openers.is_empty()
            && let Some(span) = error_span
            && let Some(token_slice) = source.get(span.start..span.end)
        {
            let trimmed = token_slice.trim();
            let stray = match block_syntax {
                BlockSyntax::Flowchart | BlockSyntax::Sequence | BlockSyntax::Block => {
                    trimmed.eq_ignore_ascii_case("end")
                }
                BlockSyntax::Braces => trimmed == "}",
                BlockSyntax::None => false,
            };
            if stray && diagnostic.help().is_none() {
                diagnostic = diagnostic.with_help(format!(
                    "Remove this unmatched `{trimmed}` or add the missing opening block header."
                ));
                return Ok(diagnostic);
            }
        }
    }

    Ok(diagnostic)
}

fn apply_block_opener_enrichment(
    diagnostic: &mut ParseDiagnostic,
    error_span: Option<SourceSpan>,
    opener: &BlockOpener,
) {
    let overlaps_primary = error_span
        .is_some_and(|span| span.start <= opener.span.start && opener.span.end <= span.end);
    if diagnostic.related().is_empty() && !overlaps_primary {
        let updated = std::mem::replace(diagnostic, ParseDiagnostic::new("")).with_related(
            format!("unclosed `{}` opened here", opener.label),
            opener.span,
        );
        *diagnostic = updated;
    }
    if diagnostic.help().is_none() {
        let updated = std::mem::replace(diagnostic, ParseDiagnostic::new("")).with_help(format!(
            "Add a matching `{}` to close this `{}` block.",
            opener.closer, opener.label
        ));
        *diagnostic = updated;
    }
}

#[derive(Debug)]
struct BlockOpener {
    label: &'static str,
    closer: &'static str,
    span: SourceSpan,
}

struct BlockScanResult {
    openers: Vec<BlockOpener>,
}

fn scan_block_openers(
    source: &str,
    limit: usize,
    syntax: BlockSyntax,
    control: &OperationControl,
) -> OperationControlResult<BlockScanResult> {
    let mut openers = Vec::new();
    let prefix = &source[..floor_char_boundary(source, limit)];
    let mut offset = 0usize;
    let mut next_checkpoint = CHECKPOINT_STRIDE_BYTES;

    if syntax == BlockSyntax::Braces {
        let bytes = prefix.as_bytes();
        let mut i = 0usize;
        let mut in_quote = false;
        let mut escaped = false;
        while i < bytes.len() {
            if i >= next_checkpoint {
                control.checkpoint()?;
                next_checkpoint = i + CHECKPOINT_STRIDE_BYTES;
            }
            let b = bytes[i];
            if in_quote {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_quote = false;
                }
                i += 1;
                continue;
            }
            if b == b'%' && bytes.get(i + 1) == Some(&b'%') {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            match b {
                b'"' => in_quote = true,
                b'{' => openers.push(BlockOpener {
                    label: "{",
                    closer: "}",
                    span: SourceSpan::new(i, i + 1),
                }),
                b'}' => {
                    openers.pop();
                }
                _ => {}
            }
            i += 1;
        }
        return Ok(BlockScanResult { openers });
    }

    for line in prefix.split_inclusive('\n') {
        if offset >= next_checkpoint {
            control.checkpoint()?;
            next_checkpoint = offset + CHECKPOINT_STRIDE_BYTES;
        }
        let line_len = line.len();
        let line_no_comment = strip_line_comment(line);
        for (stmt_rel_start, stmt_text) in split_semicolon_statements(line_no_comment) {
            let trimmed_start = stmt_text.len() - stmt_text.trim_start_matches([' ', '\t']).len();
            let content = &stmt_text[trimmed_start..];
            let content = content.trim_end();
            if let Some((word, word_len)) = leading_ascii_keyword(content) {
                let word_start = offset + stmt_rel_start + trimmed_start;
                let word_span = SourceSpan::new(word_start, word_start + word_len);
                if word.eq_ignore_ascii_case("end") {
                    openers.pop();
                } else if let Some(label) = match_block_opener_keyword(syntax, word) {
                    openers.push(BlockOpener {
                        label,
                        closer: "end",
                        span: word_span,
                    });
                }
            }
        }
        offset += line_len;
    }

    Ok(BlockScanResult { openers })
}

fn match_block_opener_keyword(syntax: BlockSyntax, word: &str) -> Option<&'static str> {
    match syntax {
        BlockSyntax::Flowchart => word.eq_ignore_ascii_case("subgraph").then_some("subgraph"),
        BlockSyntax::Block => word.eq_ignore_ascii_case("block").then_some("block"),
        BlockSyntax::Sequence => {
            if word.eq_ignore_ascii_case("loop") {
                Some("loop")
            } else if word.eq_ignore_ascii_case("alt") {
                Some("alt")
            } else if word.eq_ignore_ascii_case("opt") {
                Some("opt")
            } else if word.eq_ignore_ascii_case("par") {
                Some("par")
            } else if word.eq_ignore_ascii_case("critical") {
                Some("critical")
            } else if word.eq_ignore_ascii_case("break") {
                Some("break")
            } else if word.eq_ignore_ascii_case("rect") {
                Some("rect")
            } else if word.eq_ignore_ascii_case("box") {
                Some("box")
            } else {
                None
            }
        }
        BlockSyntax::Braces | BlockSyntax::None => None,
    }
}

fn find_unclosed_inline_delimiter(
    source: &str,
    error_offset: usize,
    block_syntax: BlockSyntax,
    control: &OperationControl,
) -> OperationControlResult<Option<(ParseDiagnosticRelated, String)>> {
    control.checkpoint()?;
    let safe_offset = floor_char_boundary(source, error_offset);
    // Anchor on the line containing `error_offset`; if `error_offset` is at EOF right after a
    // newline, inspect the last non-empty line before it.
    let mut line_start = source[..safe_offset].rfind('\n').map_or(0, |pos| pos + 1);
    let mut line_end = source[safe_offset..]
        .find('\n')
        .map_or(source.len(), |rel| safe_offset + rel);
    if source[line_start..line_end].trim().is_empty() && line_start > 0 {
        let mut cursor = line_start - 1;
        while cursor > 0 {
            let prev_start = source[..cursor].rfind('\n').map_or(0, |pos| pos + 1);
            if !source[prev_start..cursor].trim().is_empty() {
                line_start = prev_start;
                line_end = cursor;
                break;
            }
            if prev_start == 0 {
                break;
            }
            cursor = prev_start - 1;
        }
    }

    let raw_line = strip_line_comment(&source[line_start..line_end]);
    // In brace-block families (state/class/er/architecture/zenuml), free-text descriptions after
    // `:` (for example `s1 : text with [0`) are not structured inline node delimiters.
    let line = if block_syntax == BlockSyntax::Braces {
        strip_unquoted_colon_tail(raw_line)
    } else {
        raw_line
    };
    let bytes = line.as_bytes();
    let mut quote_open: Option<usize> = None;
    let mut escaped = false;
    let mut delimiters: Vec<(u8, usize)> = Vec::new();
    let mut saw_asymmetric_flag = false;

    for (i, &b) in bytes.iter().enumerate() {
        if i % CHECKPOINT_STRIDE_BYTES == 0 {
            control.checkpoint()?;
        }
        if quote_open.is_some() {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                quote_open = None;
            }
            continue;
        }
        match b {
            b'"' => quote_open = Some(line_start + i),
            b'>' => saw_asymmetric_flag = true,
            b'[' | b'(' => delimiters.push((b, line_start + i)),
            // Only treat `{` as an inline node delimiter outside brace-block diagram families
            // (where `{` opens a multi-line composite state / class / ER block).
            b'{' if block_syntax != BlockSyntax::Braces => delimiters.push((b, line_start + i)),
            b']' => {
                if delimiters.last().is_some_and(|(open, _)| *open == b'[') {
                    delimiters.pop();
                } else if saw_asymmetric_flag {
                    // Flowchart asymmetric flag node: `A>Label]`
                    saw_asymmetric_flag = false;
                }
            }
            b')' => {
                if delimiters.last().is_some_and(|(open, _)| *open == b'(') {
                    delimiters.pop();
                }
            }
            b'}' if block_syntax != BlockSyntax::Braces
                && delimiters.last().is_some_and(|(open, _)| *open == b'{') =>
            {
                delimiters.pop();
            }
            _ => {}
        }
    }

    if let Some(open_pos) = quote_open {
        return Ok(Some((
            ParseDiagnosticRelated::new(
                "unclosed string literal opened here",
                SourceSpan::new(open_pos, open_pos + 1),
            ),
            "Add a closing `\"` to terminate this quoted string.".to_owned(),
        )));
    }

    if let Some((open, open_pos)) = delimiters.pop() {
        let (open_str, close_str) = match open {
            b'[' => ("[", "]"),
            b'(' => ("(", ")"),
            b'{' => ("{", "}"),
            _ => return Ok(None),
        };
        return Ok(Some((
            ParseDiagnosticRelated::new(
                format!("unclosed `{open_str}` opened here"),
                SourceSpan::new(open_pos, open_pos + 1),
            ),
            format!("Add a matching `{close_str}` to close this `{open_str}`."),
        )));
    }

    Ok(None)
}

/// Suggests the closest canonical Mermaid diagram header for an unrecognized input, if any.
pub(crate) fn suggest_diagram_header(text: &str) -> Option<&'static str> {
    let first_line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("%%"))?;
    let token: String = first_line
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .take(32)
        .collect();
    if token.len() < 3 {
        return None;
    }
    let token_lower = token.to_ascii_lowercase();

    let capabilities = crate::diagram_family_capabilities();
    let has_parser = |diagram_type: &str| {
        capabilities
            .iter()
            .any(|cap| cap.diagram_type == diagram_type && cap.has_semantic_parser)
    };

    let mut best: Option<(usize, &'static str)> = None;
    for fact in crate::diagram_header_facts() {
        if !has_parser(fact.diagram_type) {
            continue;
        }
        let keyword = fact.label.split_whitespace().next().unwrap_or(fact.label);
        let keyword_lower = keyword.to_ascii_lowercase();

        // Exact case-insensitive match (e.g. `sequencediagram` -> `sequenceDiagram`).
        if keyword_lower == token_lower {
            return Some(fact.label);
        }
        // Missing `-beta` suffix (e.g. `architecture` -> `architecture-beta`).
        if let Some(stem) = keyword_lower.strip_suffix("-beta")
            && stem == token_lower
        {
            return Some(fact.label);
        }

        let max_dist = if token_lower.len() >= 6 { 2 } else { 1 };
        let dist = damerau_levenshtein_bounded(&token_lower, &keyword_lower, max_dist);
        let dist_stem = keyword_lower
            .strip_suffix("-beta")
            .map(|stem| damerau_levenshtein_bounded(&token_lower, stem, max_dist))
            .unwrap_or(usize::MAX);
        let candidate_dist = dist.min(dist_stem);
        if candidate_dist <= max_dist && best.is_none_or(|(d, _)| candidate_dist < d) {
            best = Some((candidate_dist, fact.label));
        }
    }
    best.map(|(_, label)| label)
}

fn damerau_levenshtein_bounded(a: &str, b: &str, max_dist: usize) -> usize {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len().abs_diff(b.len()) > max_dist {
        return max_dist + 1;
    }
    let mut prev_prev = vec![0usize; b.len() + 1];
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        curr[0] = i;
        let mut row_min = curr[0];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut value = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                value = value.min(prev_prev[j - 2] + 1);
            }
            curr[j] = value;
            row_min = row_min.min(value);
        }
        if row_min > max_dist {
            return max_dist + 1;
        }
        std::mem::swap(&mut prev_prev, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

fn strip_line_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_quote = false;
    let mut escaped = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_quote = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_quote = true;
        } else if b == b'%' && bytes.get(i + 1) == Some(&b'%') {
            return &line[..i];
        }
        i += 1;
    }
    line
}

fn split_semicolon_statements(line: &str) -> Vec<(usize, &str)> {
    let bytes = line.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut in_quote = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if in_quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_quote = false;
            }
            continue;
        }
        match b {
            b'"' => in_quote = true,
            b';' => {
                parts.push((start, &line[start..i]));
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push((start, &line[start..]));
    parts
}

fn strip_unquoted_colon_tail(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_quote = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if in_quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_quote = false;
            }
            continue;
        }
        match b {
            b'"' => in_quote = true,
            b':' => return &line[..i],
            _ => {}
        }
    }
    line
}

fn leading_ascii_keyword(text: &str) -> Option<(&str, usize)> {
    let end = text.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
    if end == 0 {
        return None;
    }
    if text
        .as_bytes()
        .get(end)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
    {
        return None;
    }
    Some((&text[..end], end))
}

fn floor_char_boundary(s: &str, mut index: usize) -> usize {
    index = index.min(s.len());
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ParseDiagnosticSpanKind;

    #[test]
    fn suggests_closest_diagram_headers_for_typos_and_casing() {
        let has_parser = |diagram_type: &str| {
            crate::diagram_family_capabilities()
                .iter()
                .any(|cap| cap.diagram_type == diagram_type && cap.has_semantic_parser)
        };
        if has_parser("flowchart-v2") {
            assert_eq!(
                suggest_diagram_header("flowchar TD\nA-->B"),
                Some("flowchart TD")
            );
        }
        if has_parser("sequence") {
            assert_eq!(
                suggest_diagram_header("sequencediagram\nAlice->>Bob: Hi"),
                Some("sequenceDiagram")
            );
        }
        if has_parser("classDiagram") {
            assert_eq!(
                suggest_diagram_header("classdiagram\nclass A"),
                Some("classDiagram")
            );
        }
        if has_parser("architecture") {
            assert_eq!(
                suggest_diagram_header("architecture\nservice a"),
                Some("architecture-beta")
            );
        }
        if has_parser("gantt") {
            assert_eq!(suggest_diagram_header("gnatt\ntitle x"), Some("gantt"));
        } else {
            assert_eq!(suggest_diagram_header("gnatt\ntitle x"), None);
        }
        assert_eq!(suggest_diagram_header("completely unrelated text"), None);
    }

    #[test]
    fn mid_utf8_error_span_does_not_panic_and_skips_enrichment() {
        let src = "flowchart TD\n  subgraph 中文\n    A --> B\n";
        let mid_cjk = src.find('中').unwrap() + 1;
        assert!(!src.is_char_boundary(mid_cjk));
        let diag = ParseDiagnostic::new("custom parser error").with_span(
            SourceSpan::new(mid_cjk, mid_cjk + 1),
            ParseDiagnosticSpanKind::Exact,
        );
        let enriched =
            enrich_parse_diagnostic_controlled("flowchart-v2", src, diag, &OperationControl::new())
                .unwrap();
        assert!(enriched.related().is_empty());
        assert!(enriched.help().is_none());
    }

    #[test]
    fn sequence_message_brackets_do_not_shadow_unclosed_loop_and_semicolon_subgraph_is_tracked() {
        let seq_src = "sequenceDiagram\n  loop Heartbeat\n    A->>B: items[0\n";
        let seq_diag = ParseDiagnostic::new("unexpected end of input").with_span(
            SourceSpan::new(seq_src.len(), seq_src.len()),
            ParseDiagnosticSpanKind::InsertionPoint,
        );
        let seq_enriched = enrich_parse_diagnostic_controlled(
            "sequence",
            seq_src,
            seq_diag,
            &OperationControl::new(),
        )
        .unwrap();
        assert_eq!(seq_enriched.related().len(), 1);
        assert_eq!(
            &seq_src[seq_enriched.related()[0].span.start..seq_enriched.related()[0].span.end],
            "loop"
        );
        assert!(seq_enriched.help().is_some_and(|h| h.contains("`end`")));

        let flow_src = "flowchart TD; subgraph G; A --> B";
        let flow_diag = ParseDiagnostic::new("unexpected end of input; expected \"end\"")
            .with_span(
                SourceSpan::new(flow_src.len(), flow_src.len()),
                ParseDiagnosticSpanKind::InsertionPoint,
            );
        let flow_enriched = enrich_parse_diagnostic_controlled(
            "flowchart-v2",
            flow_src,
            flow_diag,
            &OperationControl::new(),
        )
        .unwrap();
        assert_eq!(flow_enriched.related().len(), 1);
        assert_eq!(
            &flow_src[flow_enriched.related()[0].span.start..flow_enriched.related()[0].span.end],
            "subgraph"
        );
    }

    #[test]
    fn enriches_unclosed_subgraph_with_opener_span_and_help() {
        let src = "flowchart TD\n  subgraph S1\n    A --> B\n";
        let diag = ParseDiagnostic::new("unexpected end of input; expected end").with_span(
            SourceSpan::new(src.len(), src.len()),
            ParseDiagnosticSpanKind::InsertionPoint,
        );
        let enriched =
            enrich_parse_diagnostic_controlled("flowchart-v2", src, diag, &OperationControl::new())
                .unwrap();
        assert_eq!(enriched.related().len(), 1);
        let rel = &enriched.related()[0];
        assert!(rel.message.contains("subgraph"));
        assert_eq!(&src[rel.span.start..rel.span.end], "subgraph");
        assert!(
            enriched
                .help()
                .is_some_and(|h| h.contains("`end`") && h.contains("`subgraph`"))
        );
    }

    #[test]
    fn enriches_unclosed_node_bracket_and_string() {
        let src = "flowchart TD\n  A[Start\n";
        let diag = ParseDiagnostic::new("unexpected end of input").with_span(
            SourceSpan::new(src.len(), src.len()),
            ParseDiagnosticSpanKind::InsertionPoint,
        );
        let enriched =
            enrich_parse_diagnostic_controlled("flowchart-v2", src, diag, &OperationControl::new())
                .unwrap();
        assert_eq!(enriched.related().len(), 1);
        let rel = &enriched.related()[0];
        assert_eq!(&src[rel.span.start..rel.span.end], "[");
        assert!(enriched.help().is_some_and(|h| h.contains("`]`")));

        let quoted = "flowchart TD\n  A[\"unterminated\n";
        let qdiag = ParseDiagnostic::new("unexpected end of input").with_span(
            SourceSpan::new(quoted.len(), quoted.len()),
            ParseDiagnosticSpanKind::InsertionPoint,
        );
        let qenriched = enrich_parse_diagnostic_controlled(
            "flowchart-v2",
            quoted,
            qdiag,
            &OperationControl::new(),
        )
        .unwrap();
        assert_eq!(qenriched.related().len(), 1);
        assert_eq!(
            &quoted[qenriched.related()[0].span.start..qenriched.related()[0].span.end],
            "\""
        );
    }

    #[test]
    fn enriches_unclosed_state_brace_and_sequence_loop() {
        let state_src = "stateDiagram-v2\n  state Outer {\n    [*] --> Inner\n";
        let sdiag = ParseDiagnostic::new("unexpected end of input; expected \"}\"").with_span(
            SourceSpan::new(state_src.len(), state_src.len()),
            ParseDiagnosticSpanKind::InsertionPoint,
        );
        let senriched = enrich_parse_diagnostic_controlled(
            "stateDiagram-v2",
            state_src,
            sdiag,
            &OperationControl::new(),
        )
        .unwrap();
        assert_eq!(senriched.related().len(), 1);
        assert_eq!(
            &state_src[senriched.related()[0].span.start..senriched.related()[0].span.end],
            "{"
        );

        let seq_src = "sequenceDiagram\n  loop Every minute\n    A->>B: ping\n";
        let seq_diag = ParseDiagnostic::new("unexpected end of input").with_span(
            SourceSpan::new(seq_src.len(), seq_src.len()),
            ParseDiagnosticSpanKind::InsertionPoint,
        );
        let seq_enriched = enrich_parse_diagnostic_controlled(
            "sequence",
            seq_src,
            seq_diag,
            &OperationControl::new(),
        )
        .unwrap();
        assert_eq!(seq_enriched.related().len(), 1);
        assert_eq!(
            &seq_src[seq_enriched.related()[0].span.start..seq_enriched.related()[0].span.end],
            "loop"
        );
    }
}
