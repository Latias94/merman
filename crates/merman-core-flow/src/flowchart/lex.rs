#[cfg(feature = "editor-facts")]
use super::ast::FlowchartClickEditorEvidence;
use super::{
    ClassAssignStmt, ClassDefStmt, ClickAction, ClickStmt, LexError, LinkStylePos, LinkStyleStmt,
    StyleStmt, TitleKind,
};
use merman_model::{SourceSpan, text::is_ecmascript_whitespace};

use super::tokens::LabeledText;
use std::borrow::Cow;

pub(super) fn parse_node_label_text_for_shape<'a>(
    shape: &str,
    raw: &'a str,
) -> Result<LabeledText<Cow<'a, str>>, LexError> {
    let (head, tail, kind) = split_label_text(raw)?;
    let unquoted = if raw.starts_with('"') { tail } else { raw };
    if !unquoted.is_empty() {
        match shape {
            // flow.jison `<ellipseText>` matches one char at a time, so `<*>\s*\~\~[\~]+\s*`
            // intercepts any unquoted `~~~` run.
            "ellipse" if unquoted.contains("~~~") => {
                return Err(LexError::new(
                    "Invalid text label: unquoted ellipse label cannot contain `~~~`",
                ));
            }
            // flow.jison `<trapText>` splits tokens at `/` and `\`, allowing `<*>\s*\~\~[\~]+\s*`
            // to intercept `\s*~~~` immediately after any slash or backslash.
            "trapezoid" | "inv_trapezoid" | "lean_right" | "lean_left"
                if unquoted.split(['/', '\\']).skip(1).any(|segment| {
                    segment
                        .trim_start_matches(is_ecmascript_whitespace)
                        .starts_with("~~~")
                }) =>
            {
                return Err(LexError::new(
                    "Invalid text label: unquoted label cannot start a segment with `~~~`",
                ));
            }
            _ => {}
        }
    }
    Ok(join_label(raw, head, tail, kind))
}

pub(super) fn parse_node_label_text(raw: &str) -> Result<LabeledText, LexError> {
    let (head, tail, kind) = split_label_text(raw)?;
    Ok(join_label(raw, head, tail, kind).map_text(Cow::into_owned))
}

fn join_label<'a>(
    raw: &str,
    head: &'a str,
    tail: &'a str,
    kind: TitleKind,
) -> LabeledText<Cow<'a, str>> {
    let trim = super::text::trim_flowdb_label_text;
    let span = |slice| super::text::borrowed_span(raw, slice);
    let trimmed_head = trim(head);
    let trimmed_tail = trim(tail);
    let text = if trimmed_tail.is_empty() {
        Cow::Borrowed(trimmed_head)
    } else if trimmed_head.is_empty() {
        Cow::Borrowed(trimmed_tail)
    } else {
        let left = head.trim_start_matches(super::is_ecmascript_trim_char);
        let right = tail.trim_end_matches(super::is_ecmascript_trim_char);
        let mut joined = String::with_capacity(left.len() + right.len());
        joined.push_str(left);
        joined.push_str(right);
        Cow::Owned(joined)
    };
    // With a TEXT tail, the selection spans the closing string delimiter between the two pieces.
    let (head, tail) = (trimmed_head, trimmed_tail);
    let selection = match (head.is_empty(), tail.is_empty()) {
        (_, true) => span(head),
        (true, false) => span(tail),
        (false, false) => SourceSpan::new(span(head).start, span(tail).end),
    };
    LabeledText {
        text,
        selection: Some(selection),
        kind,
        span: None,
    }
}

fn split_label_text(raw: &str) -> Result<(&str, &str, TitleKind), LexError> {
    if raw.is_empty() {
        return Err(LexError::new("Flowchart label payload cannot be empty"));
    }
    if !raw.starts_with('"') {
        validate_unquoted_label_text(raw)?;
        return Ok((raw, "", TitleKind::Text));
    }

    let (head, kind, quoted_len) = super::text::parse_quoted_prefix(raw)?;
    let tail = &raw[quoted_len..];
    // The quoted prefix ends outside every string state, so a quote here can only open a second
    // string token after TEXT, which the Jison `text` rule rejects.
    if tail.contains('"') {
        return Err(LexError::new(
            "Invalid string token sequence in flowchart label",
        ));
    }

    validate_unquoted_label_text(tail)?;

    Ok((head, tail, kind))
}

fn validate_unquoted_label_text(raw: &str) -> Result<(), LexError> {
    let text = super::text::trim_flowdb_label_text(raw);

    // Mermaid Jison-based flowchart lexer treats these as structural tokens (PS/PE/SQE/etc)
    // and will throw parse errors if they appear inside TEXT.
    if text.contains(['"', '(', ')', '[', ']', '{', '}', '|']) {
        return Err(LexError::new(
            "Invalid text label: contains structural characters; quote it to use them",
        ));
    }
    if raw
        .trim_start_matches(is_ecmascript_whitespace)
        .starts_with("~~~")
    {
        return Err(LexError::new(
            "Invalid text label: unquoted label cannot start with `~~~`",
        ));
    }
    if contains_bound_at(raw) {
        return Err(LexError::new(
            "Invalid text label: unquoted `@` must be preceded by whitespace",
        ));
    }
    Ok(())
}

fn contains_bound_at(raw: &str) -> bool {
    raw.char_indices().any(|(index, ch)| {
        ch == '@'
            && raw[..index]
                .chars()
                .next_back()
                .is_none_or(|previous| !super::is_ecmascript_trim_char(previous))
    })
}

pub(super) fn parse_edge_text(raw: &str) -> std::result::Result<LabeledText, LexError> {
    if raw.is_empty() {
        return Err(LexError::new(
            "Flowchart edge label payload cannot be empty",
        ));
    }

    if raw.starts_with('"') {
        return parse_node_label_text(raw);
    }
    if raw.contains('"') {
        return Err(LexError::new(
            "Invalid edge label: quoted strings cannot be mixed with unquoted text",
        ));
    }

    let (text, kind) = super::parse_edge_label_text(raw);
    let payload = super::text::trim_flowdb_label_text(raw);
    Ok(LabeledText {
        text,
        kind,
        span: None,
        selection: Some(super::text::borrowed_span(raw, payload)),
    })
}

pub(super) fn parse_rect_border_label(raw: &str) -> (&'static str, &str, usize) {
    // Mermaid supports a special "rect" variant via `[|borders:...|Label]`.
    // The `[|` token is recognized lexically before FlowDB trim. Leading whitespace therefore
    // keeps this on the ordinary square-label path and is not allowed to synthesize a rect.
    let Some(rest) = raw.strip_prefix('|') else {
        return ("square", raw, 0);
    };
    let Some((prefix, label)) = rest.split_once('|') else {
        return ("square", raw, 0);
    };
    if prefix.starts_with("borders:") {
        let offset = 1 + prefix.len() + 1;
        return ("rect", label, offset);
    }
    ("square", raw, 0)
}

fn split_first_word(s: &str) -> Option<(&str, &str)> {
    // Strip only a CRLF carriage return so trailing whitespace style components (e.g.
    // `style A fill:red, ;`) remain visible to style validation.
    let s = s.strip_suffix('\r').unwrap_or(s);
    let trimmed = s.trim_start_matches(is_ecmascript_whitespace);
    if trimmed.is_empty() {
        return None;
    }
    let first_len = trimmed
        .find(is_ecmascript_whitespace)
        .unwrap_or(trimmed.len());
    let first = &trimmed[..first_len];
    let rest = &trimmed[first_len..];
    Some((first, rest))
}

struct StyleSeparators<'a> {
    source: &'a str,
    cursor: usize,
    depth: usize,
    unclosed: [bool; 2],
    font_family: bool,
}

impl<'a> StyleSeparators<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            cursor: 0,
            depth: 0,
            unclosed: [false; 2],
            font_family: style_property(source)
                .is_some_and(|property| property.eq_ignore_ascii_case("font-family")),
        }
    }
}

impl Iterator for StyleSeparators<'_> {
    type Item = (usize, u8);

    fn next(&mut self) -> Option<Self::Item> {
        let bytes = self.source.as_bytes();
        let mut escaped = false;
        while let Some(&byte) = bytes.get(self.cursor) {
            let index = self.cursor;
            self.cursor += 1;
            if matches!(byte, b'\n' | b';') {
                self.cursor = bytes.len();
                return Some((index, byte));
            }
            if std::mem::take(&mut escaped) {
                continue;
            }
            if byte == b',' && self.depth == 0 {
                let property = style_property(&self.source[self.cursor..]);
                if !self.font_family || property.is_some() {
                    self.font_family = property
                        .is_some_and(|property| property.eq_ignore_ascii_case("font-family"));
                    return Some((index, byte));
                }
            }
            match byte {
                b'\\' => escaped = true,
                b'(' => self.depth += 1,
                b')' => self.depth = self.depth.saturating_sub(1),
                b'\'' | b'"' => {
                    let slot = usize::from(byte == b'"');
                    if self.unclosed[slot]
                        || byte == b'\''
                            && self.source[..index]
                                .chars()
                                .next_back()
                                .is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_'))
                    {
                        continue;
                    }
                    // Let an unmatched quote remain literal so subsequent declarations and
                    // statements can still be recognized. Each matched string is skipped once.
                    if let Some(end) = closing_style_quote(&bytes[self.cursor..], byte) {
                        self.cursor += end + 1;
                    } else {
                        self.unclosed[slot] = true;
                    }
                }
                _ => {}
            }
        }
        None
    }
}

fn style_property(source: &str) -> Option<&str> {
    let horizontal = |ch| !matches!(ch, '\r' | '\n') && is_ecmascript_whitespace(ch);
    let source = source.trim_start_matches(horizontal);
    let bytes = source.as_bytes();
    if !bytes
        .first()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'-' | b'_'))
    {
        return None;
    }
    let end = bytes
        .iter()
        .position(|byte| !byte.is_ascii_alphanumeric() && !matches!(byte, b'-' | b'_'))?;
    source[end..]
        .trim_start_matches(horizontal)
        .starts_with(':')
        .then_some(&source[..end])
}

fn unescape_style_commas(source: &str) -> String {
    if !source.contains("\\,") {
        return source.to_owned();
    }
    let mut result = String::with_capacity(source.len());
    let mut escaped = false;
    for ch in source.chars() {
        if std::mem::take(&mut escaped) {
            if ch == ',' {
                result.pop();
            }
        } else {
            escaped = ch == '\\';
        }
        result.push(ch);
    }
    result
}

fn closing_style_quote(bytes: &[u8], delimiter: u8) -> Option<usize> {
    let mut escaped = false;
    for (index, &byte) in bytes.iter().enumerate() {
        match (delimiter, escaped, byte) {
            // The double-quoted directive payload accepts escaped line endings. Keep
            // the escape active through the LF of a continued CRLF.
            (b'"', true, b'\r') if bytes.get(index + 1) == Some(&b'\n') => continue,
            (b'"', true, b'\n') => {}
            (_, _, b'\r' | b'\n') => return None,
            _ => {}
        }
        if !std::mem::take(&mut escaped) {
            if byte == delimiter {
                return Some(index);
            }
            escaped = byte == b'\\';
        }
    }
    None
}

pub(super) fn style_statement_end(s: &str) -> usize {
    StyleSeparators::new(s)
        .find(|&(_, byte)| byte != b',')
        .map_or(s.len(), |(index, _)| index)
}

fn parse_styles_list(
    s: &str,
    preserve_spacing: bool,
    followed_by_semicolon: bool,
) -> Result<Vec<String>, LexError> {
    validate_style_tokens(s, followed_by_semicolon)?;
    // FlowDB checks the authored prefix of linkStyle tokens when adding `fill:none`.
    // `style` and `classDef` keep the existing trimmed representation.
    let mut start = 0;
    let mut saw_comma = false;
    let mut out = Vec::new();
    for (index, byte) in StyleSeparators::new(s) {
        if byte != b',' {
            break;
        }
        let declaration = &s[start..index];
        // flow.jison `stylesOpt: style | stylesOpt COMMA style` admits `SPACE` as a
        // `styleComponent`, so only a strictly empty slice before/after a comma is invalid.
        if !saw_comma && declaration.is_empty() {
            return Err(LexError::new(
                "Invalid style statement: leading comma in style list",
            ));
        }
        saw_comma = true;
        start = index + 1;
        let value = if preserve_spacing {
            declaration
        } else {
            declaration.trim_matches(is_ecmascript_whitespace)
        };
        if !value.trim_matches(is_ecmascript_whitespace).is_empty() {
            out.push(unescape_style_commas(value));
        }
    }
    let tail = &s[start..];
    if saw_comma && tail.strip_suffix('\r').unwrap_or(tail).is_empty() {
        return Err(LexError::new(
            "Invalid style statement: trailing comma in style list",
        ));
    }
    let tail_value = if preserve_spacing {
        tail
    } else {
        tail.trim_matches(is_ecmascript_whitespace)
    };
    if !tail_value.trim_matches(is_ecmascript_whitespace).is_empty() {
        out.push(unescape_style_commas(tail_value));
    }
    Ok(out)
}

fn validate_style_tokens(s: &str, followed_by_semicolon: bool) -> Result<(), LexError> {
    let bytes = s.as_bytes();
    let mut cursor = 0usize;
    let mut depth = 0usize;
    let mut unclosed = [false; 2];
    let mut escaped = false;
    let mut in_node_string = false;

    while cursor < bytes.len() {
        let rest = &s[cursor..];
        let byte = bytes[cursor];
        if matches!(byte, b'\n' | b';') {
            break;
        }
        if std::mem::take(&mut escaped) {
            // Advance by full UTF-8 scalar width so `\红` or `\😀` never slices mid-character.
            cursor += rest.chars().next().map_or(0, char::len_utf8);
            in_node_string = true;
            continue;
        }
        match byte {
            b'\\' => {
                escaped = true;
                cursor += 1;
                in_node_string = true;
                continue;
            }
            b'(' => {
                depth += 1;
                cursor += 1;
                in_node_string = false;
                continue;
            }
            b')' => {
                if depth == 0 {
                    return Err(LexError::new("Unmatched `)` in flowchart style value"));
                }
                depth -= 1;
                cursor += 1;
                in_node_string = false;
                continue;
            }
            b'\'' | b'"' => {
                let slot = usize::from(byte == b'"');
                let apostrophe_in_word = byte == b'\''
                    && s[..cursor]
                        .chars()
                        .next_back()
                        .is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_'));
                if !unclosed[slot] && !apostrophe_in_word {
                    if let Some(end) = closing_style_quote(&bytes[cursor + 1..], byte) {
                        cursor += 1 + end + 1;
                        in_node_string = false;
                        continue;
                    }
                    unclosed[slot] = true;
                }
                cursor += 1;
                in_node_string = true;
                continue;
            }
            _ => {}
        }

        if rest.starts_with("ﬂ°") || rest.starts_with("¶ß") {
            return Err(LexError::new(
                "Invalid entity placeholder in flowchart style value",
            ));
        }

        if depth == 0
            && !in_node_string
            && let Some(kw) = style_forbidden_keyword_at(rest, followed_by_semicolon)
        {
            return Err(LexError::new(format!(
                "Unexpected flowchart keyword `{kw}` in style value"
            )));
        }

        let ch = rest.chars().next().unwrap();
        cursor += ch.len_utf8();
        if is_ecmascript_whitespace(ch) || matches!(ch, ',' | ':') {
            in_node_string = false;
        } else if ch == '#' {
            // `#` at token start is `BRKT`; inside a running NODE_STRING it stays in NODE_STRING.
            // Either way, leaving `in_node_string` unchanged matches Jison tokenization.
        } else if ch.is_ascii_digit() {
            // Standalone leading digits lex as `NUM`, ending before the first non-digit.
        } else {
            in_node_string = true;
        }
    }
    if depth != 0 {
        return Err(LexError::new("Unclosed `(` in flowchart style value"));
    }
    Ok(())
}

fn style_forbidden_keyword_at(rest: &str, followed_by_semicolon: bool) -> Option<&'static str> {
    let first = *rest.as_bytes().first()?;
    let ws_terminated = |suffix: &str| {
        suffix
            .chars()
            .next()
            .map_or(!followed_by_semicolon, is_ecmascript_whitespace)
    };
    match first {
        b'c' => {
            if rest.strip_prefix("click").is_some_and(ws_terminated) {
                return Some("click");
            }
            if rest.strip_prefix("call").is_some_and(ws_terminated) {
                return Some("call");
            }
            for kw in ["classDef", "class"] {
                if starts_with_word_kw(rest, kw) {
                    return Some(kw);
                }
            }
        }
        b'd' if starts_with_word_kw(rest, "default") => return Some("default"),
        b'e' if starts_with_word_kw(rest, "end") => return Some("end"),
        b'f' => {
            for kw in ["flowchart-elk", "flowchart"] {
                if starts_with_word_kw(rest, kw) {
                    return Some(kw);
                }
            }
        }
        b'g' if starts_with_word_kw(rest, "graph") => return Some("graph"),
        b'h' if rest.strip_prefix("href").is_some_and(ws_terminated) => {
            return Some("href");
        }
        b'i' if starts_with_word_kw(rest, "interpolate") => return Some("interpolate"),
        b'l' if starts_with_word_kw(rest, "linkStyle") => return Some("linkStyle"),
        b's' => {
            for kw in ["subgraph", "swimlane-beta"] {
                if starts_with_word_kw(rest, kw) {
                    return Some(kw);
                }
            }
        }
        b'v' if starts_with_word_kw(rest, "v") => return Some("v"),
        b'_' => {
            for kw in ["_self", "_blank", "_parent", "_top"] {
                if starts_with_word_kw(rest, kw) {
                    return Some(kw);
                }
            }
        }
        _ => {}
    }
    None
}

fn starts_with_word_kw(rest: &str, kw: &str) -> bool {
    rest.strip_prefix(kw).is_some_and(|suffix| {
        !suffix
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
    })
}

pub(super) fn parse_style_stmt(
    rest: &str,
    followed_by_semicolon: bool,
) -> std::result::Result<StyleStmt, LexError> {
    let Some((target, styles_raw)) = split_first_word(rest) else {
        return Err(LexError::new("Invalid style statement".to_string()));
    };
    let target_followed_by_semi = followed_by_semicolon && styles_raw.is_empty();
    if !super::Lexer::is_valid_id_string(target, target_followed_by_semi) {
        return Err(LexError::new("Invalid style target".to_string()));
    }
    let styles = parse_styles_list(styles_raw, false, followed_by_semicolon)?;
    if styles.is_empty() {
        return Err(LexError::new("Invalid style statement".to_string()));
    }
    Ok(StyleStmt {
        target: target.to_string(),
        target_span: None,
        styles,
        #[cfg(feature = "editor-facts")]
        styles_text: None,
        #[cfg(feature = "editor-facts")]
        styles_span: None,
        #[cfg(feature = "editor-facts")]
        editor_evidence: Default::default(),
    })
}

pub(super) fn parse_classdef_stmt(
    rest: &str,
    followed_by_semicolon: bool,
) -> std::result::Result<ClassDefStmt, LexError> {
    let Some((ids_raw, styles_raw)) = split_first_word(rest) else {
        return Err(LexError::new("Invalid classDef statement".to_string()));
    };
    let ids_followed_by_semi = followed_by_semicolon && styles_raw.is_empty();
    if !super::Lexer::is_valid_id_string(ids_raw, ids_followed_by_semi) {
        return Err(LexError::new("Invalid classDef class name".to_string()));
    }
    let ids = ids_raw
        .split(',')
        .map(|s| s.trim_matches(is_ecmascript_whitespace).to_string())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return Err(LexError::new("Invalid classDef statement".to_string()));
    }
    let styles = parse_styles_list(styles_raw, false, followed_by_semicolon)?;
    if styles.is_empty() {
        return Err(LexError::new("Invalid classDef statement".to_string()));
    }
    Ok(ClassDefStmt {
        ids,
        #[cfg(feature = "editor-facts")]
        id_spans: Vec::new(),
        styles,
        #[cfg(feature = "editor-facts")]
        styles_text: None,
        #[cfg(feature = "editor-facts")]
        styles_span: None,
        #[cfg(feature = "editor-facts")]
        editor_evidence: Default::default(),
    })
}

pub(super) fn parse_class_assign_stmt(
    rest: &str,
    followed_by_semicolon: bool,
) -> std::result::Result<ClassAssignStmt, LexError> {
    // Strip only a CRLF carriage return; trailing horizontal whitespace before `;` or `\n` is
    // rejected by flow.jison `classStatement separator`.
    let rest = rest.strip_suffix('\r').unwrap_or(rest);
    let trimmed_start = rest.trim_start_matches(|ch| ch != '\n' && is_ecmascript_whitespace(ch));
    if trimmed_start.is_empty() {
        return Err(LexError::new("Invalid class statement".to_string()));
    }
    let target_len = trimmed_start
        .find(is_ecmascript_whitespace)
        .unwrap_or(trimmed_start.len());
    let targets_raw = &trimmed_start[..target_len];
    let after_targets = &trimmed_start[target_len..];
    let class_raw =
        after_targets.trim_start_matches(|ch| ch != '\n' && is_ecmascript_whitespace(ch));
    if after_targets.len() == class_raw.len() || class_raw.is_empty() {
        return Err(LexError::new("Invalid class statement".to_string()));
    }
    if !super::Lexer::is_valid_id_string(targets_raw, false)
        || !super::Lexer::is_valid_id_string(class_raw, followed_by_semicolon)
    {
        return Err(LexError::new("Invalid class statement".to_string()));
    }
    let targets = targets_raw
        .split(',')
        .map(|s| s.trim_matches(is_ecmascript_whitespace).to_string())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if targets.is_empty() {
        return Err(LexError::new("Invalid class statement".to_string()));
    }
    Ok(ClassAssignStmt {
        targets,
        #[cfg(feature = "editor-facts")]
        target_spans: Vec::new(),
        class_name: class_raw.to_string(),
        #[cfg(feature = "editor-facts")]
        class_name_span: None,
        #[cfg(feature = "editor-facts")]
        editor_evidence: Default::default(),
    })
}

pub(super) fn attach_style_stmt_spans(stmt: &mut StyleStmt, rest: &str, rest_start: usize) {
    let Some((target, _styles)) = split_first_word_with_span(rest, rest_start) else {
        return;
    };
    stmt.target_span = Some(target.span);
    #[cfg(feature = "editor-facts")]
    if let Some(styles) = trim_spanned_slice(_styles) {
        stmt.styles_text = Some(styles.text.to_string());
        stmt.styles_span = Some(styles.span);
    }
}

#[cfg(feature = "editor-facts")]
pub(super) fn attach_classdef_stmt_spans(stmt: &mut ClassDefStmt, rest: &str, rest_start: usize) {
    let Some((ids, styles)) = split_first_word_with_span(rest, rest_start) else {
        return;
    };
    stmt.id_spans = split_comma_value_spans(ids.text, ids.span.start);
    if let Some(styles) = trim_spanned_slice(styles) {
        stmt.styles_text = Some(styles.text.to_string());
        stmt.styles_span = Some(styles.span);
    }
}

#[cfg(feature = "editor-facts")]
pub(super) fn attach_class_assign_stmt_spans(
    stmt: &mut ClassAssignStmt,
    rest: &str,
    rest_start: usize,
) {
    let Some((targets, class_name)) = split_first_word_with_span(rest, rest_start) else {
        return;
    };
    stmt.target_spans = split_comma_value_spans(targets.text, targets.span.start);
    stmt.class_name_span = trim_spanned_slice(class_name).map(|class_name| class_name.span);
}

#[derive(Clone, Copy)]
struct SpannedSlice<'a> {
    #[cfg_attr(
        not(feature = "editor-facts"),
        allow(
            dead_code,
            reason = "The shared source slice retains text for optional editor span refinement."
        )
    )]
    text: &'a str,
    span: SourceSpan,
}

fn split_first_word_with_span(
    rest: &str,
    rest_start: usize,
) -> Option<(SpannedSlice<'_>, SpannedSlice<'_>)> {
    let trimmed = rest.trim_start_matches(is_ecmascript_whitespace);
    let leading = rest.len().saturating_sub(trimmed.len());
    if trimmed.is_empty() {
        return None;
    }

    let first_len = trimmed
        .find(is_ecmascript_whitespace)
        .unwrap_or(trimmed.len());

    let first_start = rest_start + leading;
    let rest_after_first_start = first_start + first_len;
    Some((
        SpannedSlice {
            text: &trimmed[..first_len],
            span: SourceSpan::new(first_start, rest_after_first_start),
        },
        SpannedSlice {
            text: &trimmed[first_len..],
            span: SourceSpan::new(rest_after_first_start, rest_start + rest.len()),
        },
    ))
}

#[cfg(feature = "editor-facts")]
fn trim_spanned_slice(slice: SpannedSlice<'_>) -> Option<SpannedSlice<'_>> {
    let text = slice.text.trim_start_matches(is_ecmascript_whitespace);
    let leading = slice.text.len().saturating_sub(text.len());
    let trimmed_len = text.trim_end_matches(is_ecmascript_whitespace).len();
    if trimmed_len == 0 {
        return None;
    }
    let start = slice.span.start + leading;
    Some(SpannedSlice {
        text: &text[..trimmed_len],
        span: SourceSpan::new(start, start + trimmed_len),
    })
}

#[cfg(feature = "editor-facts")]
fn split_comma_value_spans(text: &str, text_start: usize) -> Vec<SourceSpan> {
    let mut out = Vec::new();
    let mut value_start = 0usize;
    let bytes = text.as_bytes();

    for idx in 0..=bytes.len() {
        if idx != bytes.len() && bytes[idx] != b',' {
            continue;
        }

        let value = &text[value_start..idx];
        if let Some(value) = trim_spanned_slice(SpannedSlice {
            text: value,
            span: SourceSpan::new(text_start + value_start, text_start + idx),
        }) {
            out.push(value.span);
        }
        value_start = idx.saturating_add(1);
    }

    out
}

struct ClickParse<'a> {
    input: &'a str,
    end: usize,
    i: usize,
}

impl<'a> ClickParse<'a> {
    fn new(input: &'a str, body: SourceSpan) -> Self {
        Self {
            input,
            end: body.end,
            i: body.start,
        }
    }

    fn skip_ws(&mut self) {
        self.i = self.end
            - self
                .rest()
                .trim_start_matches(is_ecmascript_whitespace)
                .len();
    }

    fn peek(&self) -> Option<u8> {
        self.rest().as_bytes().first().copied()
    }

    fn take_word(&mut self) -> Option<String> {
        self.skip_ws();
        let word = self.rest().split(is_ecmascript_whitespace).next()?;
        self.i += word.len();
        (!word.is_empty()).then(|| word.to_string())
    }

    fn reject_direction(&self) -> Result<(), LexError> {
        let prefix = self
            .rest()
            .split(['\r', '\n', '\u{2028}', '\u{2029}'])
            .next()
            .unwrap_or_default();
        // Only the whitespace between `direction` and its value can cross the line.
        if let Some(matched) = super::lexer::match_direction(&self.input[self.i..], prefix) {
            let value_start = self.i + matched.offset;
            return Err(LexError::with_span(
                "unexpected direction in Flowchart click statement",
                SourceSpan::new(value_start, value_start + matched.direction.len()),
            ));
        }
        Ok(())
    }

    fn skip_initial_ws(&mut self) -> Result<(), LexError> {
        if self.rest().starts_with(is_ecmascript_whitespace) {
            // In Jison's INITIAL state the direction rules precede SPACE.
            self.reject_direction()?;
            self.skip_ws();
        }
        Ok(())
    }

    fn skip_click_separator(&mut self) -> Result<(), LexError> {
        // The click state consumes one separator after the target, as does the HREF rule.
        if let Some(separator) = self.rest().chars().next()
            && is_ecmascript_whitespace(separator)
        {
            self.i += separator.len_utf8();
        }
        self.skip_initial_ws()
    }

    fn take_quoted(&mut self) -> Result<Option<String>, LexError> {
        self.skip_initial_ws()?;
        if self.peek() != Some(b'"') {
            return Ok(None);
        }
        self.i += 1;
        let rest = self.rest();
        let Some((text, after_quote)) = rest.split_once('"') else {
            return Err(LexError::new(
                "Unterminated string in flowchart click statement",
            ));
        };
        if text.is_empty() {
            return Err(LexError::new("Empty string in flowchart click statement"));
        }
        self.i = self.end - after_quote.len();
        Ok(Some(text.to_string()))
    }

    fn rest(&self) -> &'a str {
        &self.input[self.i..self.end]
    }
}

#[cfg(feature = "editor-facts")]
fn click_following_span(parser: &ClickParse<'_>, boundary_end: usize) -> Option<SourceSpan> {
    (parser.i > boundary_end).then(|| {
        // Keep the completion slot after the first separator, including any
        // remaining spaces, without placing a byte span inside a UTF-8 character.
        let separator_len = parser.input[boundary_end..parser.i]
            .chars()
            .next()
            .map_or(0, char::len_utf8);
        SourceSpan::new(boundary_end + separator_len, parser.end)
    })
}

#[cfg(feature = "editor-facts")]
fn click_action_prefix(word: &str) -> bool {
    !word.is_empty() && ("href".starts_with(word) || "call".starts_with(word))
}

#[cfg(feature = "editor-facts")]
fn click_statement_error(
    message: impl Into<String>,
    evidence: FlowchartClickEditorEvidence,
) -> LexError {
    evidence
        .iter()
        .fold(LexError::new(message), |error, expected| {
            error.expecting(expected.kind, expected.span)
        })
}

pub(super) fn parse_click_stmt(
    input: &str,
    body: SourceSpan,
) -> std::result::Result<ClickStmt, LexError> {
    let mut p = ClickParse::new(input, body);
    p.skip_ws();
    let id_start = p.i;
    let Some(id) = p.take_word() else {
        return Err(LexError::new("Invalid click statement".to_string()));
    };
    let mut ids = Vec::new();
    #[cfg(feature = "editor-facts")]
    let mut id_spans = Vec::new();
    for (target, _span) in split_click_targets(&id, id_start) {
        ids.push(target.to_string());
        #[cfg(feature = "editor-facts")]
        id_spans.push(_span);
    }

    #[cfg(feature = "editor-facts")]
    let target_end = p.i;
    p.skip_click_separator()?;
    #[cfg(feature = "editor-facts")]
    let after_target = click_following_span(&p, target_end);
    let tooltip: Option<String>;
    let action: ClickAction;

    if p.rest().starts_with("href")
        && p.rest()
            .get(4..)
            .and_then(|rest| rest.chars().next())
            .is_none_or(is_ecmascript_whitespace)
    {
        #[cfg(feature = "editor-facts")]
        let action_start = p.i;
        let _ = p.take_word();
        #[cfg(feature = "editor-facts")]
        let action_end = p.i;
        #[cfg(feature = "editor-facts")]
        let action_span = SourceSpan::new(action_start, action_end);
        p.skip_click_separator()?;
        #[cfg(feature = "editor-facts")]
        let interaction_evidence = FlowchartClickEditorEvidence::new(
            Some(action_span),
            click_following_span(&p, action_end),
        );
        let Some(link) = p.take_quoted()? else {
            return Err({
                #[cfg(feature = "editor-facts")]
                {
                    click_statement_error(
                        "Invalid click statement",
                        #[cfg(feature = "editor-facts")]
                        interaction_evidence,
                    )
                }
                #[cfg(not(feature = "editor-facts"))]
                {
                    LexError::new("Invalid click statement")
                }
            });
        };
        let maybe_tt = p.take_quoted()?;
        let maybe_target = p.take_word();
        if maybe_target
            .as_deref()
            .is_some_and(|target| !matches!(target, "_self" | "_blank" | "_parent" | "_top"))
        {
            return Err({
                #[cfg(feature = "editor-facts")]
                {
                    click_statement_error(
                        "Invalid click target",
                        #[cfg(feature = "editor-facts")]
                        interaction_evidence,
                    )
                }
                #[cfg(not(feature = "editor-facts"))]
                {
                    LexError::new("Invalid click target")
                }
            });
        }
        tooltip = maybe_tt;
        action = ClickAction::Link {
            href: link,
            target: maybe_target,
        };
        p.skip_ws();
        if p.i != p.end {
            return Err({
                #[cfg(feature = "editor-facts")]
                {
                    click_statement_error(
                        "Unexpected content after click statement",
                        #[cfg(feature = "editor-facts")]
                        interaction_evidence,
                    )
                }
                #[cfg(not(feature = "editor-facts"))]
                {
                    LexError::new("Unexpected content after click statement")
                }
            });
        }
        return Ok(ClickStmt {
            ids,
            #[cfg(feature = "editor-facts")]
            id_spans,
            tooltip,
            action,
            #[cfg(feature = "editor-facts")]
            editor_evidence: Default::default(),
            #[cfg(feature = "editor-facts")]
            interaction_evidence,
            #[cfg(any(test, feature = "editor-facts"))]
            recovery_error: None,
        });
    }

    if p.rest().starts_with("call")
        && p.rest()
            .get(4..)
            .and_then(|rest| rest.chars().next())
            .is_none_or(is_ecmascript_whitespace)
    {
        #[cfg(feature = "editor-facts")]
        let action_start = p.i;
        let _ = p.take_word();
        #[cfg(feature = "editor-facts")]
        let action_end = p.i;
        p.skip_ws();
        #[cfg(feature = "editor-facts")]
        let interaction_evidence = FlowchartClickEditorEvidence::new(
            Some(SourceSpan::new(action_start, action_end)),
            click_following_span(&p, action_end),
        );
        let start = p.i;
        while let Some(ch) = p.rest().chars().next() {
            if is_ecmascript_whitespace(ch) || ch == '(' {
                break;
            }
            p.i += ch.len_utf8();
        }
        if p.i == start {
            return Err({
                #[cfg(feature = "editor-facts")]
                {
                    click_statement_error(
                        "Invalid click statement",
                        #[cfg(feature = "editor-facts")]
                        interaction_evidence,
                    )
                }
                #[cfg(not(feature = "editor-facts"))]
                {
                    LexError::new("Invalid click statement")
                }
            });
        }
        p.skip_ws();
        if p.peek() != Some(b'(') {
            return Err({
                #[cfg(feature = "editor-facts")]
                {
                    click_statement_error(
                        "Missing `(` after click callback name",
                        #[cfg(feature = "editor-facts")]
                        interaction_evidence,
                    )
                }
                #[cfg(not(feature = "editor-facts"))]
                {
                    LexError::new("Missing `(` after click callback name")
                }
            });
        }
        p.i += 1;
        let Some(close) = p.rest().find(')') else {
            return Err({
                #[cfg(feature = "editor-facts")]
                {
                    click_statement_error(
                        "Unterminated click callback arguments",
                        #[cfg(feature = "editor-facts")]
                        interaction_evidence,
                    )
                }
                #[cfg(not(feature = "editor-facts"))]
                {
                    LexError::new("Unterminated click callback arguments")
                }
            });
        };
        p.i += close + 1;

        tooltip = p.take_quoted()?;
        action = ClickAction::Callback;
        p.skip_ws();
        if p.i != p.end {
            return Err({
                #[cfg(feature = "editor-facts")]
                {
                    click_statement_error(
                        "Unexpected content after click statement",
                        #[cfg(feature = "editor-facts")]
                        interaction_evidence,
                    )
                }
                #[cfg(not(feature = "editor-facts"))]
                {
                    LexError::new("Unexpected content after click statement")
                }
            });
        }
        return Ok(ClickStmt {
            ids,
            #[cfg(feature = "editor-facts")]
            id_spans,
            tooltip,
            action,
            #[cfg(feature = "editor-facts")]
            editor_evidence: Default::default(),
            #[cfg(feature = "editor-facts")]
            interaction_evidence,
            #[cfg(any(test, feature = "editor-facts"))]
            recovery_error: None,
        });
    }

    if let Some(link) = p.take_quoted()? {
        #[cfg(feature = "editor-facts")]
        let interaction_evidence = FlowchartClickEditorEvidence::new(None, after_target);
        let maybe_tt = p.take_quoted()?;
        let maybe_target = p.take_word();
        if maybe_target
            .as_deref()
            .is_some_and(|target| !matches!(target, "_self" | "_blank" | "_parent" | "_top"))
        {
            return Err({
                #[cfg(feature = "editor-facts")]
                {
                    click_statement_error(
                        "Invalid click target",
                        #[cfg(feature = "editor-facts")]
                        interaction_evidence,
                    )
                }
                #[cfg(not(feature = "editor-facts"))]
                {
                    LexError::new("Invalid click target")
                }
            });
        }
        tooltip = maybe_tt;
        action = ClickAction::Link {
            href: link,
            target: maybe_target,
        };
        p.skip_ws();
        if p.i != p.end {
            return Err({
                #[cfg(feature = "editor-facts")]
                {
                    click_statement_error(
                        "Unexpected content after click statement",
                        #[cfg(feature = "editor-facts")]
                        interaction_evidence,
                    )
                }
                #[cfg(not(feature = "editor-facts"))]
                {
                    LexError::new("Unexpected content after click statement")
                }
            });
        }
        return Ok(ClickStmt {
            ids,
            #[cfg(feature = "editor-facts")]
            id_spans,
            tooltip,
            action,
            #[cfg(feature = "editor-facts")]
            editor_evidence: Default::default(),
            #[cfg(feature = "editor-facts")]
            interaction_evidence,
            #[cfg(any(test, feature = "editor-facts"))]
            recovery_error: None,
        });
    }

    #[cfg(feature = "editor-facts")]
    let function_start = p.i;
    // A bare callback name is an INITIAL token. `call` has its own name and argument states.
    p.reject_direction()?;
    let Some(_function_name) = p.take_word() else {
        return Err({
            #[cfg(feature = "editor-facts")]
            {
                click_statement_error(
                    "Invalid click statement",
                    FlowchartClickEditorEvidence::new(after_target, None),
                )
            }
            #[cfg(not(feature = "editor-facts"))]
            {
                LexError::new("Invalid click statement")
            }
        });
    };
    #[cfg(feature = "editor-facts")]
    let function_span = SourceSpan::new(function_start, p.i);
    #[cfg(feature = "editor-facts")]
    let interaction_evidence = if click_action_prefix(&_function_name) {
        FlowchartClickEditorEvidence::new(Some(function_span), None)
    } else {
        FlowchartClickEditorEvidence::new(None, after_target)
    };
    tooltip = p.take_quoted()?;
    action = ClickAction::Callback;
    p.skip_ws();
    if p.i != p.end {
        return Err({
            #[cfg(feature = "editor-facts")]
            {
                click_statement_error(
                    "Unexpected content after click statement",
                    #[cfg(feature = "editor-facts")]
                    interaction_evidence,
                )
            }
            #[cfg(not(feature = "editor-facts"))]
            {
                LexError::new("Unexpected content after click statement")
            }
        });
    }
    Ok(ClickStmt {
        ids,
        #[cfg(feature = "editor-facts")]
        id_spans,
        tooltip,
        action,
        #[cfg(feature = "editor-facts")]
        editor_evidence: Default::default(),
        #[cfg(feature = "editor-facts")]
        interaction_evidence,
        #[cfg(any(test, feature = "editor-facts"))]
        recovery_error: None,
    })
}

pub(super) fn split_click_targets(
    text: &str,
    text_start: usize,
) -> impl Iterator<Item = (&str, SourceSpan)> {
    // Keep JavaScript split's empty entries so IDs and authored byte spans stay paired.
    let mut cursor = text_start;
    text.split(',').map(move |target| {
        let span = SourceSpan::new(cursor, cursor + target.len());
        cursor += target.len() + 1;
        (target, span)
    })
}

pub(super) fn parse_link_style_stmt(
    rest: &str,
    _rest_start: usize,
    followed_by_semicolon: bool,
) -> std::result::Result<LinkStyleStmt, LexError> {
    let mut p = ClickParse::new(rest, SourceSpan::new(0, rest.len()));
    p.skip_ws();
    let Some(pos_raw) = p.take_word() else {
        return Err(LexError::new("Invalid linkStyle statement".to_string()));
    };

    let positions = if pos_raw == "default" {
        vec![LinkStylePos::Default]
    } else {
        pos_raw
            .split(',')
            .map(|s| {
                let trimmed = s.trim_matches(is_ecmascript_whitespace);
                if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(LexError::new("Invalid linkStyle statement".to_string()));
                }
                if trimmed.len() > 1 && trimmed.starts_with('0') {
                    return Err(LexError::new(
                        "Invalid linkStyle statement: leading zeros in link index".to_string(),
                    ));
                }
                let idx = trimmed
                    .parse::<usize>()
                    .map_err(|_| LexError::new("Invalid linkStyle statement".to_string()))?;
                Ok(LinkStylePos::Index(idx))
            })
            .collect::<std::result::Result<Vec<_>, LexError>>()?
    };

    p.skip_ws();
    let mut interpolate: Option<String> = None;
    if p.rest().starts_with("interpolate")
        && p.rest()
            .get("interpolate".len()..)
            .and_then(|rest| rest.chars().next())
            .is_none_or(is_ecmascript_whitespace)
    {
        let _ = p.take_word();
        let curve = p.take_word().ok_or_else(|| {
            LexError::new("Invalid linkStyle statement: missing interpolate curve".to_string())
        })?;
        let curve_followed_by_semi =
            followed_by_semicolon && p.rest().trim_matches(is_ecmascript_whitespace).is_empty();
        if !super::Lexer::is_valid_alphanum(&curve, curve_followed_by_semi) {
            return Err(LexError::new(
                "Invalid linkStyle statement: invalid interpolate curve".to_string(),
            ));
        }
        interpolate = Some(curve);
    }

    // Mermaid's `linkStyle ... interpolate <curve> ...` still tokenizes the styles list without the
    // leading whitespace between the curve name and the first style token. Keep the authored
    // whitespace inside the list.
    p.skip_ws();
    let styles = parse_styles_list(p.rest(), true, followed_by_semicolon)?;
    if interpolate.is_none() && styles.is_empty() {
        return Err(LexError::new(
            "Invalid linkStyle statement: missing styles or interpolate curve".to_string(),
        ));
    }
    Ok(LinkStyleStmt {
        positions,
        interpolate,
        styles,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_click_body(body: &str) -> Result<ClickStmt, LexError> {
        parse_click_stmt(body, SourceSpan::new(0, body.len()))
    }

    #[test]
    fn markdown_labels_preserve_valid_payloads_and_plain_backticks() {
        for (raw, expected, expected_kind) in [
            (r#""`""ok`""#, "ok", TitleKind::Markdown),
            (r#""`ok`""""#, "ok", TitleKind::Markdown),
            (r#""`""ok`""""#, "ok", TitleKind::Markdown),
            ("\"\"\"ok\"", "ok", TitleKind::String),
            ("\"ok\"\"\"", "ok", TitleKind::String),
            (
                "\"`first\n [雪] {text} (round) | -->\nlast`\"",
                "first\n [雪] {text} (round) | -->\nlast",
                TitleKind::Markdown,
            ),
            (
                r#""`Path: C:\Temp\file\n`""#,
                r#"Path: C:\Temp\file\n"#,
                TitleKind::Markdown,
            ),
            ("\"` \n `\"", "", TitleKind::Markdown),
            (
                "\"first `code` last\"",
                "first `code` last",
                TitleKind::String,
            ),
            ("`first`", "`first`", TitleKind::Text),
        ] {
            for label in [parse_node_label_text(raw), parse_edge_text(raw)] {
                let label = label.expect("valid Jison label token");
                assert_eq!(label.text, expected, "{raw:?}");
                assert_eq!(label.kind, expected_kind, "{raw:?}");
            }
        }
    }

    #[test]
    fn string_labels_accept_a_trailing_text_run() {
        // Jison `text: STR | MD_STR | text textToken` concatenates TEXT after the string token.
        for (raw, expected, expected_kind, selection) in [
            (r#""foo"<br>bar"#, "foo<br>bar", TitleKind::String, (1, 12)),
            (r#""a" b"#, "a b", TitleKind::String, (1, 5)),
            (r#""a"b"#, "ab", TitleKind::String, (1, 4)),
            (r#""a"   b  c "#, "a   b  c", TitleKind::String, (1, 10)),
            (r#""a" "#, "a", TitleKind::String, (1, 2)),
            (r#"" " b"#, "b", TitleKind::String, (4, 5)),
            (r#""""a" b"#, "a b", TitleKind::String, (3, 7)),
            ("\"`a`\" b", "a b", TitleKind::Markdown, (2, 7)),
        ] {
            for label in [parse_node_label_text(raw), parse_edge_text(raw)] {
                let label = label.expect("valid Jison label token sequence");
                assert_eq!(label.text, expected, "{raw:?}");
                assert_eq!(label.kind, expected_kind, "{raw:?}");
                assert_eq!(
                    label.selection,
                    Some(SourceSpan::new(selection.0, selection.1)),
                    "{raw:?}"
                );
            }
        }
    }

    #[test]
    fn string_label_tails_reject_string_and_structural_tokens() {
        for (raw, message) in [
            (r#""a" "b""#, "Invalid string token sequence"),
            (r#""a" b""#, "Invalid string token sequence"),
            (r#""a" (b)"#, "contains structural characters"),
            (r#""a" b]"#, "contains structural characters"),
            (r#""a"@b"#, "unquoted `@`"),
        ] {
            for label in [parse_node_label_text(raw), parse_edge_text(raw)] {
                let error = label.expect_err("invalid Jison label token sequence");
                assert!(
                    error.message.contains(message),
                    "{raw:?}: {}",
                    error.message
                );
            }
        }
    }

    #[test]
    fn parse_click_stmt_parses_callback() {
        let stmt = parse_click_body("A callback").unwrap();
        assert_eq!(stmt.ids, vec!["A"]);
        assert!(stmt.tooltip.is_none());
        match stmt.action {
            ClickAction::Callback => {}
            _ => panic!("expected callback action"),
        }
    }

    #[test]
    fn parse_click_stmt_parses_call_callback_empty_args() {
        let stmt = parse_click_body("A call callback()").unwrap();
        assert_eq!(stmt.ids, vec!["A"]);
        assert!(stmt.tooltip.is_none());
        match stmt.action {
            ClickAction::Callback => {}
            _ => panic!("expected callback action"),
        }
    }

    #[test]
    fn parse_click_stmt_parses_call_callback_with_args() {
        let stmt = parse_click_body("A call callback(\"test0\", test1, test2)").unwrap();
        match stmt.action {
            ClickAction::Callback => {}
            _ => panic!("expected callback action"),
        }
    }

    #[test]
    fn parse_click_stmt_parses_link_and_tooltip_and_target() {
        let stmt = parse_click_body("A \"click.html\" \"tooltip\" _blank").unwrap();
        assert_eq!(stmt.tooltip.as_deref(), Some("tooltip"));
        match stmt.action {
            ClickAction::Link { href, target } => {
                assert_eq!(href, "click.html");
                assert_eq!(target.as_deref(), Some("_blank"));
            }
            _ => panic!("expected link action"),
        }
    }

    #[test]
    fn parse_click_stmt_accepts_ecmascript_whitespace_without_corrupting_utf8_spans() {
        for separator in [
            "\u{0009}", "\u{000a}", "\u{000b}", "\u{000c}", "\u{000d}", "\u{0020}", "\u{00a0}",
            "\u{1680}", "\u{2000}", "\u{2001}", "\u{2002}", "\u{2003}", "\u{2004}", "\u{2005}",
            "\u{2006}", "\u{2007}", "\u{2008}", "\u{2009}", "\u{200a}", "\u{2028}", "\u{2029}",
            "\u{202f}", "\u{205f}", "\u{3000}", "\u{feff}",
        ] {
            let prefix = "graph LR\nclick ";
            let source = format!(
                "{prefix}A{separator}href{separator}\"url\"{separator}\"tip\"{separator}_blank"
            );
            let stmt =
                parse_click_stmt(&source, SourceSpan::new(prefix.len(), source.len())).unwrap();
            assert_eq!(stmt.ids, vec!["A"]);
            assert_eq!(stmt.tooltip.as_deref(), Some("tip"));
            #[cfg(feature = "editor-facts")]
            assert_eq!(
                stmt.id_spans[0],
                SourceSpan::new(prefix.len(), prefix.len() + 1)
            );
            #[cfg(feature = "editor-facts")]
            let expected_payload = format!("\"url\"{separator}\"tip\"{separator}_blank");
            #[cfg(feature = "editor-facts")]
            for expected in stmt.interaction_evidence.iter() {
                let span = expected.span;
                let actual = source
                    .get(span.start..span.end)
                    .expect("interaction spans must stay on UTF-8 character boundaries");
                match expected.kind {
                    crate::flowchart::FlowchartExpectationKind::InteractionAction => {
                        #[cfg(feature = "editor-facts")]
                        assert_eq!(actual, "href")
                    }
                    crate::flowchart::FlowchartExpectationKind::Payload => {
                        assert_eq!(actual, expected_payload)
                    }
                    _ => panic!("unexpected click interaction evidence"),
                }
            }
        }
        assert!(parse_click_body("A\u{0085}href\u{0085}\"url\"").is_err());
    }

    #[test]
    fn parse_click_stmt_parses_href_link_and_tooltip_and_target() {
        let stmt = parse_click_body("A href \"click.html\" \"tooltip\" _blank").unwrap();
        assert_eq!(stmt.tooltip.as_deref(), Some("tooltip"));
        match stmt.action {
            ClickAction::Link { href, target } => {
                assert_eq!(href, "click.html");
                assert_eq!(target.as_deref(), Some("_blank"));
            }
            _ => panic!("expected link action"),
        }
    }

    #[test]
    fn click_direction_precedence_follows_jison_token_boundaries() {
        use super::super::{Lexer, Tok};

        for source in [
            "click A href \"direction LR\"",
            "click A \"direction LR\"",
            "click A call \t f(direction LR)",
            "click direction LR",
            "click A,direction href\u{00a0}\"direction\nLR\" \"tip\" _blank",
            "click A callback \"tip\u{2028}direction LR\"",
            "click A callback \"direction BR\"",
        ] {
            assert!(
                matches!(
                    Lexer::new(source).next(),
                    Some(Ok((_, Tok::ClickStmt(_), _)))
                ),
                "{source:?}"
            );
        }

        for (source, value) in [
            ("click A href \"url\" \"direction LR\"", "LR"),
            ("click A callback \"direction LR\"", "LR"),
            ("click A href  \"direction LR\"", "LR"),
            ("click A \"url\" \"direction RL\"", "RL"),
            ("click A call f() \"direction TD\"", "TD"),
            ("click A\u{3000}\u{00a0}call f(direction BT)", "BT"),
            (
                "click A href \"direction TB\" \"tip; direction\nRLfoo\"",
                "RL",
            ),
            ("click 雪 callbackdirection\n \u{00a0}LR", "LR"),
        ] {
            let Some(Err(error)) = Lexer::new(source).next() else {
                panic!("expected a direction error for {source:?}");
            };
            let span = error.span.expect("direction value span");
            assert_eq!(&source[span.start..span.end], value, "{source:?}");
        }
    }
}
