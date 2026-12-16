//! Stateful lexer for State diagrams and source-relative editor events.

use crate::scan::{ScanStep, TokenScanner, consume_line_ending, is_ecmascript_inline_whitespace};
use merman_model::SourceSpan;
use merman_model::text::is_ecmascript_whitespace;
use std::collections::VecDeque;
use std::ops::Range;

/// One spanned token or recoverable lexing failure.
pub type StateLexicalEvent = Result<(usize, StateToken, usize), StateLexicalError>;

/// A direction token and its value selection for editor projection.
#[derive(Debug, Clone)]
pub struct StateDirection {
    pub(super) value: String,
    #[cfg(any(test, feature = "editor-facts"))]
    pub selection: SourceSpan,
}

/// Lexer tokens in the byte coordinates of the supplied State source.
#[derive(Debug, Clone)]
pub enum StateToken {
    Newline,
    Sd,
    Id(String),
    StyledId((String, String)),
    EdgeState,
    Descr(String),
    Arrow,
    StructStart,
    StructStop,
    As,
    Note,
    LeftOf,
    RightOf,
    NoteText(String),
    StateDescr(String),
    CompositState(String),
    Fork(String),
    Join(String),
    Choice(String),
    Concurrent,
    HideEmptyDescription,
    ScaleWidth,
    ClassDef,
    ClassDefId(String),
    ClassDefStyleOpts(String),
    Class,
    ClassEntityIds(String),
    StyleClass(String),
    Style,
    StyleIds(String),
    StyleDefStyleOpts(String),
    Direction(StateDirection),
    AccTitle(String),
    AccDescr(String),
    AccDescrMultiline(String),
    Click,
    Href,
    StringLit(String),
}

/// A recoverable lexing failure, optionally with an exact source span.
#[derive(Debug, Clone)]
pub struct StateLexicalError {
    pub message: String,
    pub span: Option<SourceSpan>,
}

impl StateLexicalError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            span: None,
        }
    }

    fn with_span(message: impl Into<String>, span: SourceSpan) -> Self {
        Self {
            message: message.into(),
            span: Some(span),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Default,
    Struct,
    State,
    StateId,
    StateAfterAlias,
}

fn note_block_terminator_range(input: &str) -> Option<(usize, usize)> {
    let mut line_start = 0usize;
    for line_with_ending in input.split_inclusive('\n') {
        let line_end = line_start + line_with_ending.trim_end_matches(['\r', '\n']).len();
        if line_start > 0 {
            let line = &input[line_start..line_end];
            let leading = line.len() - line.trim_start_matches(is_ecmascript_whitespace).len();
            let content = &line[leading..];
            if content
                .get(.."end note".len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("end note"))
            {
                let marker_start = line_start + leading;
                return Some((marker_start, marker_start + "end note".len()));
            }
        }
        line_start += line_with_ending.len();
    }
    None
}

type StereotypeToken = fn(String) -> StateToken;

const STATE_STEREOTYPES: [(&[u8], StereotypeToken); 6] = [
    (b"<<fork>>", StateToken::Fork),
    (b"<<join>>", StateToken::Join),
    (b"<<choice>>", StateToken::Choice),
    (b"[[fork]]", StateToken::Fork),
    (b"[[join]]", StateToken::Join),
    (b"[[choice]]", StateToken::Choice),
];

struct StateLineLookahead {
    end: usize,
    last_stereotypes: [Option<usize>; STATE_STEREOTYPES.len()],
    next_brace: Range<usize>,
}

impl StateLineLookahead {
    fn new(input: &str, start: usize) -> Self {
        let rest = &input[start..];
        let line_len = rest.find(['\r', '\n']).unwrap_or(rest.len());
        let line = &rest.as_bytes()[..line_len];
        let end = start + line_len;
        let mut last_stereotypes = [None; STATE_STEREOTYPES.len()];
        for (offset, byte) in line.iter().enumerate() {
            if !matches!(byte, b'<' | b'[') {
                continue;
            }
            for ((marker, _), last) in STATE_STEREOTYPES.iter().zip(&mut last_stereotypes) {
                if line[offset..]
                    .get(..marker.len())
                    .is_some_and(|candidate| candidate.eq_ignore_ascii_case(marker))
                {
                    *last = Some(start + offset);
                }
            }
        }
        Self {
            end,
            last_stereotypes,
            next_brace: Self::find_brace(input, start, end),
        }
    }

    fn find_brace(input: &str, start: usize, end: usize) -> Range<usize> {
        let Some(offset) = input[start..end].find('{') else {
            return end..end;
        };
        let brace = start + offset;
        let trimmed_end = start
            + input[start..brace]
                .trim_end_matches(is_ecmascript_whitespace)
                .len();
        trimmed_end..brace
    }

    fn unexpected_text_before_brace(&mut self, input: &str, start: usize) -> Option<SourceSpan> {
        if start > self.next_brace.end {
            self.next_brace = Self::find_brace(input, start, self.end);
        }
        (start < self.next_brace.end && self.next_brace.end < self.end)
            .then(|| SourceSpan::new(start, self.next_brace.start.max(start)))
    }
}

pub(super) struct Lexer<'input> {
    input: &'input str,
    pos: usize,
    pending: VecDeque<(usize, StateToken, usize)>,
    modes: Vec<Mode>,
    emitted_eof_newline: bool,
    direction_scan_end: usize,
    after_root_alias_newline: bool,
    no_end_note_from: Option<usize>,
    state_line_lookahead: Option<StateLineLookahead>,
    #[cfg(test)]
    note_terminator_scans: usize,
    #[cfg(test)]
    state_line_scans: usize,
}

impl<'input> Lexer<'input> {
    pub(super) fn new(input: &'input str) -> Self {
        Self {
            input,
            pos: 0,
            pending: VecDeque::new(),
            modes: vec![Mode::Default],
            emitted_eof_newline: false,
            direction_scan_end: 0,
            after_root_alias_newline: false,
            no_end_note_from: None,
            state_line_lookahead: None,
            #[cfg(test)]
            note_terminator_scans: 0,
            #[cfg(test)]
            state_line_scans: 0,
        }
    }

    fn emit_token(&mut self, token: (usize, StateToken, usize)) -> StateLexicalEvent {
        Ok(token)
    }

    fn emit_result(&mut self, result: StateLexicalEvent) -> StateLexicalEvent {
        result
    }

    fn mode(&self) -> Mode {
        *self.modes.last().unwrap_or(&Mode::Default)
    }

    fn push_mode(&mut self, m: Mode) {
        self.modes.push(m);
    }

    fn pop_mode(&mut self) {
        if self.modes.len() > 1 {
            self.modes.pop();
        }
    }

    fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.pos).copied()
    }

    fn starts_with(&self, s: &str) -> bool {
        let hay = self.input.as_bytes();
        let pat = s.as_bytes();
        hay.get(self.pos..)
            .is_some_and(|tail| tail.starts_with(pat))
    }

    fn starts_with_ci(&self, s: &str) -> bool {
        let hay = self.input.as_bytes();
        let pat = s.as_bytes();
        hay.len() >= self.pos + pat.len()
            && hay[self.pos..self.pos + pat.len()].eq_ignore_ascii_case(pat)
    }

    fn starts_with_word_ci(&self, s: &str) -> bool {
        if !self.starts_with_ci(s) {
            return false;
        }
        let after = self.pos + s.len();
        if after >= self.input.len() {
            return true;
        }
        let next = self.input[after..].chars().next();
        next.is_some_and(|ch| {
            is_ecmascript_whitespace(ch) || matches!(ch, '{' | '}' | '[' | ']' | '"' | ':' | ';')
        })
    }

    fn starts_with_directive_ws_ci(&self, s: &str) -> bool {
        self.starts_with_ci(s)
            && self.input[self.pos + s.len()..]
                .chars()
                .next()
                .is_none_or(is_ecmascript_whitespace)
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.input[self.pos..].chars().next() {
            if !is_ecmascript_inline_whitespace(ch) {
                break;
            }
            self.pos += ch.len_utf8();
        }
    }

    fn skip_all_ws(&mut self) {
        while let Some(ch) = self.input[self.pos..].chars().next() {
            if !is_ecmascript_whitespace(ch) {
                break;
            }
            self.pos += ch.len_utf8();
        }
    }

    fn read_to_newline(&mut self) -> String {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if matches!(b, b'\r' | b'\n') {
                break;
            }
            self.pos += 1;
        }
        self.input[start..self.pos].to_string()
    }

    fn lex_newline(&mut self) -> Option<(usize, StateToken, usize)> {
        let start = self.pos;
        self.pos = consume_line_ending(self.input, self.pos)?;
        while let Some(end) = consume_line_ending(self.input, self.pos) {
            self.pos = end;
        }
        if matches!(self.mode(), Mode::State | Mode::StateId) {
            self.pop_mode();
        }
        Some((start, StateToken::Newline, self.pos))
    }

    fn skip_comment(&mut self) -> bool {
        if self.starts_with("%%") {
            let _ = self.read_to_newline();
            return true;
        }
        if self.peek() == Some(b'#') {
            let _ = self.read_to_newline();
            return true;
        }
        false
    }

    fn lex_string_lit(&mut self) -> Option<StateLexicalEvent> {
        if self.peek()? != b'"' {
            return None;
        }
        let start = self.pos;
        self.pos += 1;
        let body_start = self.pos;
        while let Some(b) = self.peek() {
            if b == b'"' {
                break;
            }
            self.pos += 1;
        }
        if self.peek() != Some(b'"') {
            return Some(Err(StateLexicalError::new(
                "Unterminated string literal; missing '\"'",
            )));
        }
        let body = self.input[body_start..self.pos].to_string();
        self.pos += 1;
        Some(Ok((start, StateToken::StringLit(body), self.pos)))
    }

    fn lex_sd_header(&mut self) -> Option<(usize, StateToken, usize)> {
        let start = self.pos;
        for keyword in ["stateDiagram-v2", "stateDiagram"] {
            if !self.starts_with_ci(keyword) {
                continue;
            }
            let suffix = &self.input[start + keyword.len()..];
            let rest = suffix.trim_start_matches(is_ecmascript_whitespace);
            if rest.len() == suffix.len() {
                continue;
            }
            self.pos = self.input.len() - rest.len();
            return Some((start, StateToken::Sd, self.pos));
        }
        None
    }

    fn lex_direction(&mut self) -> Option<StateLexicalEvent> {
        let start = self.pos;
        if start < self.direction_scan_end || !matches!(self.mode(), Mode::Default | Mode::Struct) {
            return None;
        }
        let rest = &self.input[start..];
        // Match the complete ordered Jison rules before consuming an identifier.
        let prefix_end = rest
            .find(['\n', '\r', '\u{2028}', '\u{2029}'])
            .unwrap_or(rest.len());
        for direction in ["TB", "BT", "RL", "LR"] {
            let value_end = rest[..prefix_end]
                .char_indices()
                .rev()
                .find_map(|(offset, _)| {
                    let candidate = &rest[offset..];
                    if !candidate
                        .get(.."direction".len())?
                        .eq_ignore_ascii_case("direction")
                    {
                        return None;
                    }
                    let suffix = &candidate["direction".len()..];
                    let value = suffix.trim_start_matches(is_ecmascript_whitespace);
                    if value.len() == suffix.len()
                        || !value.get(..2)?.eq_ignore_ascii_case(direction)
                    {
                        return None;
                    }
                    Some(rest.len() - value.len() + 2)
                });
            if let Some(value_end) = value_end {
                self.pos = start + value_end;
                let tail = &self.input[self.pos..];
                self.pos += tail.find('\n').unwrap_or(tail.len());
                return Some(Ok((
                    start,
                    StateToken::Direction(StateDirection {
                        value: direction.to_string(),
                        #[cfg(any(test, feature = "editor-facts"))]
                        selection: SourceSpan::new(start + value_end - 2, start + value_end),
                    }),
                    self.pos,
                )));
            }
        }
        // Avoid rescanning a line for each state identifier after a failed match.
        self.direction_scan_end = start + prefix_end;
        None
    }

    fn lex_accessibility(&mut self) -> Option<StateLexicalEvent> {
        let start = self.pos;
        for keyword in ["accTitle", "accDescr"] {
            if !self.starts_with_ci(keyword) {
                continue;
            }
            let suffix =
                self.input[start + keyword.len()..].trim_start_matches(is_ecmascript_whitespace);
            if let Some(body) = suffix.strip_prefix(':') {
                let body = body.trim_start_matches(is_ecmascript_whitespace);
                self.pos = self.input.len() - body.len();
                let value = self.read_to_newline();
                let value = value.trim_matches(is_ecmascript_whitespace).to_string();
                let token = if keyword == "accTitle" {
                    StateToken::AccTitle(value)
                } else {
                    StateToken::AccDescr(value)
                };
                return Some(Ok((start, token, self.pos)));
            }
            if keyword == "accDescr"
                && let Some(body) = suffix.strip_prefix('{')
            {
                let body = body.trim_start_matches(is_ecmascript_whitespace);
                let Some(end_rel) = body.find('}') else {
                    self.pos = self.input.len();
                    // Jison emits the remaining body, then one empty value at EOF.
                    // Both assignments occur; the final empty description wins.
                    self.pending.push_back((
                        self.pos,
                        StateToken::AccDescrMultiline(String::new()),
                        self.pos,
                    ));
                    return Some(Ok((
                        start,
                        StateToken::AccDescrMultiline(body.to_string()),
                        self.pos,
                    )));
                };
                self.pos = self.input.len() - body.len() + end_rel + 1;
                // The opening rule consumes all whitespace. A closing brace before any
                // payload does not emit acc_descr_multiline_value or assign the common DB.
                if end_rel == 0 {
                    return None;
                }
                return Some(Ok((
                    start,
                    StateToken::AccDescrMultiline(body[..end_rel].to_string()),
                    self.pos,
                )));
            }
        }
        None
    }

    fn lex_stmt_line(&mut self) -> Option<StateLexicalEvent> {
        let start = self.pos;

        // Unqualified Jison rules apply only in INITIAL, not exclusive struct mode.
        if self.mode() == Mode::Default {
            if self.starts_with_ci("hide empty description") {
                self.pos += "hide empty description".len();
                let _ = self.read_to_newline();
                return Some(Ok((start, StateToken::HideEmptyDescription, self.pos)));
            }

            if self.starts_with_word_ci("scale") {
                self.pos += "scale".len();
                self.skip_ws();

                let width_start = self.pos;
                while let Some(b) = self.peek() {
                    if b.is_ascii_digit() {
                        self.pos += 1;
                        continue;
                    }
                    break;
                }
                if self.pos == width_start {
                    return Some(Err(StateLexicalError::new(
                        "Expected a width number after 'scale'",
                    )));
                }
                if self.input[width_start..self.pos].parse::<usize>().is_err() {
                    return Some(Err(StateLexicalError::new(
                        "Invalid width number after 'scale'",
                    )));
                }

                self.skip_ws();
                if !self.starts_with_word_ci("width") {
                    return Some(Err(StateLexicalError::new(
                        "Expected 'width' after `scale <n>`",
                    )));
                }
                self.pos += "width".len();
                let _ = self.read_to_newline();
                return Some(Ok((start, StateToken::ScaleWidth, self.pos)));
            }

            if self.starts_with_word_ci("click") {
                self.pos += "click".len();
                return Some(Ok((start, StateToken::Click, self.pos)));
            }
            if self.starts_with_word_ci("href") {
                self.pos += "href".len();
                return Some(Ok((start, StateToken::Href, self.pos)));
            }
        }

        if self.starts_with_word_ci("note") {
            let kw_end = self.pos + "note".len();
            self.pos = kw_end;
            self.skip_ws();

            // Floating note: note "text" as id
            if self.peek() == Some(b'"') {
                let Some(Ok((lit_start, StateToken::StringLit(text), lit_end))) =
                    self.lex_string_lit()
                else {
                    return Some(Err(StateLexicalError::new(
                        "Unterminated note string; missing '\"'",
                    )));
                };
                // Upstream `<FLOATING_NOTE>\s*"as"\s*` precedes `[^"]*`, and `""` emits no NOTE_TEXT.
                if text.is_empty()
                    || text
                        .trim_start_matches(is_ecmascript_whitespace)
                        .get(..2)
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("as"))
                {
                    return Some(Err(StateLexicalError::with_span(
                        "Invalid floating note text",
                        SourceSpan::new(lit_start, lit_end),
                    )));
                }
                self.skip_ws();
                if !self.starts_with_word_ci("as") {
                    return Some(Err(StateLexicalError::new(
                        "Expected 'as' in floating note statement",
                    )));
                }
                let as_start = self.pos;
                self.pos += "as".len();
                self.skip_ws();
                let id_start = self.pos;
                let id = self
                    .read_to_newline()
                    .trim_matches(is_ecmascript_whitespace)
                    .to_string();

                self.pending.push_back((start, StateToken::Note, kw_end));
                self.pending
                    .push_back((kw_end, StateToken::NoteText(text), as_start));
                self.pending.push_back((as_start, StateToken::As, id_start));
                self.pending
                    .push_back((id_start, StateToken::Id(id), self.pos));
                return self.pending.pop_front().map(Ok);
            }

            // Positioned note: note left of|right of ID : text
            // Jison quoted literals `"left of"` / `"right of"` carry a trailing ASCII word boundary `\b`.
            let ends_ascii_word = |offset: usize| {
                self.input
                    .as_bytes()
                    .get(offset)
                    .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_')
            };
            let pos_start = self.pos;
            let pos_tok =
                if self.starts_with_ci("left of") && ends_ascii_word(self.pos + "left of".len()) {
                    self.pos += "left of".len();
                    StateToken::LeftOf
                } else if self.starts_with_ci("right of")
                    && ends_ascii_word(self.pos + "right of".len())
                {
                    self.pos += "right of".len();
                    StateToken::RightOf
                } else {
                    return Some(Err(StateLexicalError::new(
                        "Expected 'left of' or 'right of' after 'note'",
                    )));
                };

            self.skip_ws();
            let id_start = self.pos;
            while let Some(ch) = self.input[self.pos..].chars().next() {
                if ch == ':' || ch == '\n' || is_ecmascript_whitespace(ch) || ch == '-' {
                    break;
                }
                self.pos += ch.len_utf8();
            }
            let id_end = self.pos;
            if id_end == id_start {
                return Some(Err(StateLexicalError::with_span(
                    "Expected a state id after note position",
                    SourceSpan::new(pos_start, id_end),
                )));
            }
            let id = self.input[id_start..self.pos].to_string();

            self.skip_ws();
            let text_start = self.pos;
            // Upstream `<NOTE_TEXT>\s*":"[^:\n;]+` requires a non-empty payload without `:` or `;`.
            // If it does not match (for example `note left of A :\n  body\nend note`), fall back to
            // `<NOTE_TEXT>[\s\S]*?\n\s*"end note"`.
            let single_line = if self.peek() == Some(b':') {
                let after_colon = self.pos + 1;
                let line_end = self.input[after_colon..]
                    .find(['\r', '\n'])
                    .map_or(self.input.len(), |offset| after_colon + offset);
                let raw = &self.input[after_colon..line_end];
                (!raw.is_empty() && !raw.contains([':', ';'])).then(|| {
                    self.pos = line_end;
                    raw.trim_matches(is_ecmascript_whitespace).to_string()
                })
            } else {
                None
            };
            let text = if let Some(text) = single_line {
                text
            } else {
                let Some(rest) = self.input.get(self.pos..) else {
                    return Some(Err(StateLexicalError::new(
                        "Internal lexer error: invalid UTF-8 boundary",
                    )));
                };
                let terminator = if self.no_end_note_from.is_some_and(|start| self.pos >= start) {
                    None
                } else {
                    #[cfg(test)]
                    {
                        self.note_terminator_scans += 1;
                    }
                    note_block_terminator_range(rest)
                };
                let Some((marker_start, marker_end)) = terminator else {
                    self.no_end_note_from.get_or_insert(self.pos);
                    return Some(Err(StateLexicalError::new(
                        "Unterminated note block; missing 'end note'",
                    )));
                };
                // NOTE_TEXT trims the complete payload, preserving internal indentation.
                let t = rest[..marker_start]
                    .trim_matches(is_ecmascript_whitespace)
                    .to_string();
                self.pos += marker_end;
                t
            };

            self.pending.push_back((start, StateToken::Note, kw_end));
            self.pending.push_back((pos_start, pos_tok, id_start));
            self.pending
                .push_back((id_start, StateToken::Id(id), id_end));
            self.pending
                .push_back((text_start, StateToken::NoteText(text), self.pos));
            return self.pending.pop_front().map(Ok);
        }

        if self.starts_with_directive_ws_ci("classDef") {
            let kw_end = self.pos + "classDef".len();
            self.pos = kw_end;
            self.skip_ws();
            let id_start = self.pos;
            while let Some(b) = self.peek() {
                if b.is_ascii_alphanumeric() || b == b'_' {
                    self.pos += 1;
                    continue;
                }
                break;
            }
            let id_end = self.pos;
            let id = self.input[id_start..id_end].to_string();
            // Upstream `<CLASSDEF>DEFAULT\s+` emits `DEFAULT_CLASSDEF_ID` which has no grammar rule,
            // and `<CLASSDEF>\w+\s+` requires ECMAScript whitespace (including newlines) after `\w+`.
            if id.is_empty() {
                return Some(Ok((start, StateToken::ClassDef, kw_end)));
            }
            if !self.input[self.pos..]
                .chars()
                .next()
                .is_some_and(is_ecmascript_whitespace)
            {
                let _ = self.read_to_newline();
                return Some(Err(StateLexicalError::with_span(
                    "Invalid classDef name",
                    SourceSpan::new(id_start, self.pos),
                )));
            }
            if id.eq_ignore_ascii_case("default") {
                let _ = self.read_to_newline();
                return Some(Err(StateLexicalError::with_span(
                    "Reserved classDef name 'default'",
                    SourceSpan::new(id_start, id_end),
                )));
            }
            self.skip_all_ws();
            let raw = self
                .read_to_newline()
                .trim_matches(is_ecmascript_whitespace)
                .to_string();

            self.pending
                .push_back((start, StateToken::ClassDef, kw_end));
            self.pending
                .push_back((id_start, StateToken::ClassDefId(id), id_end));
            self.pending
                .push_back((id_end, StateToken::ClassDefStyleOpts(raw), self.pos));
            return self.pending.pop_front().map(Ok);
        }

        if self.starts_with_directive_ws_ci("class") {
            let kw_end = self.pos + "class".len();
            self.pos = kw_end;
            self.skip_all_ws();
            let ids_start = self.pos;
            let mut ids_end = self.pos;
            loop {
                let word_start = self.pos;
                while let Some(b) = self.peek() {
                    if b.is_ascii_alphanumeric() || b == b'_' {
                        self.pos += 1;
                        continue;
                    }
                    break;
                }
                if self.pos == word_start {
                    break;
                }
                ids_end = self.pos;
                let after_word = self.pos;
                self.skip_ws();
                if self.peek() == Some(b',') {
                    self.pos += 1;
                    self.skip_all_ws();
                    continue;
                }
                self.pos = after_word;
                break;
            }
            let ids = self.input[ids_start..ids_end]
                .trim_matches(is_ecmascript_whitespace)
                .to_string();
            self.skip_ws();
            let style = self
                .read_to_newline()
                .trim_matches(is_ecmascript_whitespace)
                .to_string();

            self.pending.push_back((start, StateToken::Class, kw_end));
            if !ids.is_empty() {
                self.pending
                    .push_back((ids_start, StateToken::ClassEntityIds(ids), ids_end));
                self.pending
                    .push_back((ids_end, StateToken::StyleClass(style), self.pos));
            }
            return self.pending.pop_front().map(Ok);
        }

        if self.starts_with_directive_ws_ci("style") {
            let kw_end = self.pos + "style".len();
            self.pos = kw_end;
            self.skip_ws();
            let ids_start = self.pos;
            while let Some(b) = self.peek() {
                if b.is_ascii_alphanumeric() || b == b'_' || b == b',' {
                    self.pos += 1;
                    continue;
                }
                break;
            }
            let ids_end = self.pos;
            let ids = self.input[ids_start..ids_end].to_string();
            self.skip_ws();
            let raw = self
                .read_to_newline()
                .trim_matches(is_ecmascript_whitespace)
                .to_string();

            self.pending.push_back((start, StateToken::Style, kw_end));
            if !ids.is_empty() {
                self.pending
                    .push_back((ids_start, StateToken::StyleIds(ids), ids_end));
                self.pending
                    .push_back((ids_end, StateToken::StyleDefStyleOpts(raw), self.pos));
            }
            return self.pending.pop_front().map(Ok);
        }

        if self.starts_with_word_ci("state") {
            self.pos += "state".len();
            self.push_mode(Mode::State);
            return None;
        }

        None
    }

    fn lex_state_mode_token(&mut self) -> Option<StateLexicalEvent> {
        self.skip_ws();
        let start = self.pos;

        if self.mode() == Mode::StateId {
            let body_start = self.pos;
            while let Some(b) = self.peek() {
                // Upstream STATE_ID uses processId() to put an inline %% suffix back.
                if matches!(b, b'\r' | b'\n' | b'{') || self.starts_with("%%") {
                    break;
                }
                self.pos += 1;
            }
            let raw = &self.input[body_start..self.pos];
            let leading = raw.len() - raw.trim_start_matches(is_ecmascript_whitespace).len();
            let trimmed = raw.trim_matches(is_ecmascript_whitespace);
            let id_start = body_start + leading;
            let id_end = id_start + trimmed.len();
            let id = self.input[id_start..id_end].to_string();
            self.pop_mode(); // StateId
            self.pop_mode(); // State
            if self.mode() == Mode::Default {
                self.push_mode(Mode::StateAfterAlias);
            }
            return Some(Ok((id_start, StateToken::Id(id), id_end)));
        }

        self.peek()?;

        if self.peek() == Some(b'"') {
            self.pos += 1;
            let body_start = self.pos;
            while let Some(b) = self.peek() {
                if b == b'"' {
                    break;
                }
                self.pos += 1;
            }
            if self.peek() != Some(b'"') {
                return Some(Err(StateLexicalError::new(
                    "Unterminated state description string; missing '\"'",
                )));
            }
            let body = self.input[body_start..self.pos].to_string();
            self.pos += 1;
            return Some(Ok((start, StateToken::StateDescr(body), self.pos)));
        }

        if self.starts_with_word_ci("as") {
            self.pos += "as".len();
            self.push_mode(Mode::StateId);
            return Some(Ok((start, StateToken::As, self.pos)));
        }

        // The ordered STATE rules greedily match through their marker, then return to
        // the enclosing mode so a trailing comment or statement keeps its own context.
        let input = self.input;
        if !input.is_char_boundary(start) {
            return Some(Err(StateLexicalError::new(
                "Internal lexer error: invalid UTF-8 boundary",
            )));
        }
        if self
            .state_line_lookahead
            .as_ref()
            .is_none_or(|line| start >= line.end)
        {
            self.state_line_lookahead = Some(StateLineLookahead::new(input, start));
            #[cfg(test)]
            {
                self.state_line_scans += 1;
            }
        }
        let line = self.state_line_lookahead.as_ref().unwrap();
        for ((marker, token), last) in STATE_STEREOTYPES.into_iter().zip(line.last_stereotypes) {
            if let Some(marker_start) = last.filter(|&offset| offset >= start) {
                let base = input[start..marker_start]
                    .trim_matches(is_ecmascript_whitespace)
                    .to_string();
                self.pos = marker_start + marker.len();
                self.pop_mode();
                return Some(Ok((start, token(base), self.pos)));
            }
        }

        // Otherwise treat it as a composite state ID: read only the identifier token.
        let Some(id) = self.read_composite_id() else {
            self.pop_mode();
            return Some(Err(StateLexicalError::new("Expected a state id")));
        };
        self.pop_mode();

        // Mermaid accepts `state <id>` with a `{ ... }` block that starts on the next line:
        //
        //   state Foo
        //   {
        //     ...
        //   }
        //
        // Treat the intervening whitespace/newlines as insignificant and advance to the `{` so the
        // parser sees `CompositState` followed immediately by a `Block`.
        let end = self.pos;
        let mut look = self.pos;
        while let Some(ch) = self.input[look..].chars().next() {
            if !is_ecmascript_inline_whitespace(ch) {
                break;
            }
            look += ch.len_utf8();
        }
        if let Some(span) = self
            .state_line_lookahead
            .as_mut()
            .and_then(|line| line.unexpected_text_before_brace(input, look))
        {
            return Some(Err(StateLexicalError::with_span(
                "State name must be a single word",
                span,
            )));
        }
        if consume_line_ending(self.input, look).is_some() {
            let mut scan = look;
            loop {
                if let Some(end) = consume_line_ending(self.input, scan) {
                    scan = end;
                    continue;
                }
                let Some(ch) = self.input[scan..].chars().next() else {
                    break;
                };
                if is_ecmascript_inline_whitespace(ch) {
                    scan += ch.len_utf8();
                    continue;
                }
                break;
            }
            if self.input.as_bytes().get(scan) == Some(&b'{') {
                self.pos = scan;
            }
        }

        Some(Ok((start, StateToken::CompositState(id), end)))
    }

    fn lex_id(&mut self) -> Option<(usize, StateToken, usize)> {
        let start = self.pos;
        let mut end = self.pos;
        while let Some(ch) = self.input[end..].chars().next() {
            if ch == ':' || ch == '\n' || is_ecmascript_whitespace(ch) || ch == '-' || ch == '{' {
                break;
            }
            end += ch.len_utf8();
        }
        if end == start {
            return None;
        }
        self.pos = end;
        Some((
            start,
            StateToken::Id(self.input[start..end].to_string()),
            self.pos,
        ))
    }

    fn lex_descr(&mut self) -> Option<(usize, StateToken, usize)> {
        let start = self.pos;
        if self.peek()? != b':' {
            return None;
        }
        // Upstream `<INITIAL,struct>\s*":"(?:[^:\n;]|":"[^:\n;])+` requires at least one body
        // character and disallows consecutive colons (`::`) or a trailing bare colon.
        let body_start = start + 1;
        let bytes = self.input.as_bytes();
        let mut cur = body_start;
        while let Some(&b) = bytes.get(cur) {
            if matches!(b, b'\r' | b'\n' | b';') {
                break;
            }
            if b == b':' {
                let Some(&next) = bytes.get(cur + 1) else {
                    break;
                };
                if matches!(next, b'\r' | b'\n' | b';' | b':') {
                    break;
                }
                cur += 1;
                cur += self.input[cur..].chars().next()?.len_utf8();
                continue;
            }
            cur += self.input[cur..].chars().next()?.len_utf8();
        }
        if cur == body_start {
            return None;
        }
        self.pos = cur;
        let body = self.input[body_start..self.pos]
            .trim_matches(is_ecmascript_whitespace)
            .to_string();
        Some((start, StateToken::Descr(body), self.pos))
    }

    fn read_composite_id(&mut self) -> Option<String> {
        let start = self.pos;
        let mut end = start;
        while let Some(ch) = self.input[end..].chars().next() {
            if is_ecmascript_whitespace(ch) || ch == '{' {
                break;
            }
            end += ch.len_utf8();
        }
        if end == start {
            return None;
        }
        self.pos = end;
        Some(self.input[start..end].to_string())
    }

    fn read_plain_id(&mut self) -> Option<String> {
        let start = self.pos;
        let mut end = self.pos;
        while let Some(ch) = self.input[end..].chars().next() {
            if ch == ':' || ch == '\n' || is_ecmascript_whitespace(ch) || ch == '-' || ch == '{' {
                break;
            }
            end += ch.len_utf8();
        }
        if end == start {
            return None;
        }
        self.pos = end;
        Some(self.input[start..end].to_string())
    }

    fn lex_styled_id(&mut self) -> Option<(usize, StateToken, usize)> {
        let start = self.pos;

        if self.starts_with("[*]:::") {
            self.pos += "[*]:::".len();
            let class_id = self.read_plain_id()?;
            return Some((
                start,
                StateToken::StyledId(("[*]".to_string(), class_id)),
                self.pos,
            ));
        }

        // Look ahead: <id>:::<classId>
        let save = self.pos;
        let Some(id) = self.read_plain_id() else {
            self.pos = save;
            return None;
        };
        if !self.starts_with(":::") {
            self.pos = save;
            return None;
        }
        self.pos += 3;
        let Some(class_id) = self.read_plain_id() else {
            self.pos = save;
            return None;
        };
        Some((start, StateToken::StyledId((id, class_id)), self.pos))
    }
}

impl TokenScanner for Lexer<'_> {
    type Event = StateLexicalEvent;

    fn scan_step(&mut self) -> ScanStep<Self::Event> {
        if let Some(item) = self.pending.pop_front() {
            return ScanStep::Emit(self.emit_token(item));
        }
        let after_root_alias_newline = std::mem::take(&mut self.after_root_alias_newline);

        // STATE_ID can emit an empty identifier before a comment, newline or EOF.
        if self.mode() == Mode::StateId
            && let Some(tok) = self.lex_state_mode_token()
        {
            return ScanStep::Emit(self.emit_result(tok));
        }

        if self.pos >= self.input.len() {
            if self.emitted_eof_newline {
                return ScanStep::End;
            }
            self.emitted_eof_newline = true;
            return ScanStep::Emit(self.emit_token((self.pos, StateToken::Newline, self.pos)));
        }
        if self.mode() == Mode::Default {
            // INITIAL keyword and quoted-string rules precede greedy directions.
            for (keyword, token) in [("click", StateToken::Click), ("href", StateToken::Href)] {
                if self.starts_with_ci(keyword)
                    && self
                        .input
                        .as_bytes()
                        .get(self.pos + keyword.len())
                        .is_none_or(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_')
                {
                    let start = self.pos;
                    self.pos += keyword.len();
                    return ScanStep::Emit(self.emit_token((start, token, self.pos)));
                }
            }
            if self.peek() == Some(b'"')
                && self.input[self.pos + 1..].contains('"')
                && let Some(token) = self.lex_string_lit()
            {
                return ScanStep::Emit(self.emit_result(token));
            }
            if self.starts_with_ci("default")
                && self
                    .input
                    .as_bytes()
                    .get(self.pos + 7)
                    .is_none_or(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_')
            {
                let start = self.pos;
                self.pos += 7;
                return ScanStep::Emit(Err(StateLexicalError::with_span(
                    "Unexpected reserved state keyword default",
                    SourceSpan::new(start, self.pos),
                )));
            }
        }

        if self.mode() == Mode::Default
            && let Some(direction) = self.lex_direction()
        {
            return ScanStep::Emit(self.emit_result(direction));
        }

        // Whitespace is a lexer rule, not preprocessing: INITIAL directions see
        // its original cursor, while struct whitespace precedes directions.
        let before_whitespace = self.pos;
        if after_root_alias_newline
            && self.input[self.pos..]
                .chars()
                .next()
                .is_some_and(is_ecmascript_inline_whitespace)
        {
            // INITIAL's \s+ may include later LF when the token starts with inline blanks.
            // A token starting with LF still belongs to the earlier NL rule.
            let suffix = &self.input[self.pos..];
            self.pos += suffix.len() - suffix.trim_start_matches(is_ecmascript_whitespace).len();
        } else {
            self.skip_ws();
        }
        if self.pos != before_whitespace {
            return ScanStep::Skip;
        }
        // A root alias retains STATE's hidden newline before INITIAL can open its block.
        // Inside struct, a block must stay on the alias line: struct has no `{` rule.
        if self.mode() == Mode::StateAfterAlias
            && let Some(end) = consume_line_ending(self.input, self.pos)
        {
            self.pos = end;
            self.pop_mode();
            self.after_root_alias_newline = true;
            return ScanStep::Skip;
        }
        if let Some(nl) = self.lex_newline() {
            return ScanStep::Emit(self.emit_token(nl));
        }
        if self.skip_comment() {
            return ScanStep::Skip;
        }

        if let Some(sd) = self.lex_sd_header() {
            return ScanStep::Emit(self.emit_token(sd));
        }

        // In struct mode these explicit rules precede directions; in INITIAL they follow them.
        // Require the upstream whitespace suffix so punctuation does not change rule priority.
        if self.mode() == Mode::Struct
            && ["classDef", "class", "style", "state"]
                .into_iter()
                .any(|keyword| {
                    self.starts_with_ci(keyword)
                        && self.input[self.pos + keyword.len()..]
                            .chars()
                            .next()
                            .is_some_and(is_ecmascript_whitespace)
                })
            && let Some(token) = self.lex_stmt_line()
        {
            return ScanStep::Emit(self.emit_result(token));
        }

        if self.mode() == Mode::Struct
            && let Some(dir) = self.lex_direction()
        {
            return ScanStep::Emit(self.emit_result(dir));
        }

        // Accessibility rules are unqualified in Jison; exclusive struct/STATE
        // modes instead parse these names as ordinary state identifiers.
        if self.mode() == Mode::Default {
            let before_accessibility = self.pos;
            if let Some(acc) = self.lex_accessibility() {
                return ScanStep::Emit(self.emit_result(acc));
            }
            if self.pos != before_accessibility {
                return ScanStep::Skip;
            }
        }
        if self.pos >= self.input.len() {
            return ScanStep::Skip;
        }

        if !matches!(
            self.mode(),
            Mode::State | Mode::StateId | Mode::StateAfterAlias
        ) && let Some(tok) = self.lex_stmt_line()
        {
            return ScanStep::Emit(self.emit_result(tok));
        }

        if self.mode() == Mode::State
            && let Some(tok) = self.lex_state_mode_token()
        {
            return ScanStep::Emit(self.emit_result(tok));
        }

        let start = self.pos;
        if self.starts_with("-->") {
            self.pos += 3;
            return ScanStep::Emit(self.emit_token((start, StateToken::Arrow, self.pos)));
        }

        if self.mode() == Mode::Struct && self.starts_with("--") {
            self.pos += 2;
            return ScanStep::Emit(self.emit_token((start, StateToken::Concurrent, self.pos)));
        }

        if self.starts_with("[*]") && !self.starts_with("[*]:::") {
            self.pos += 3;
            return ScanStep::Emit(self.emit_token((start, StateToken::EdgeState, self.pos)));
        }

        if self.peek() == Some(b'{') {
            self.pos += 1;
            if matches!(self.mode(), Mode::State | Mode::StateAfterAlias) {
                self.pop_mode();
            }
            self.push_mode(Mode::Struct);
            return ScanStep::Emit(self.emit_token((start, StateToken::StructStart, self.pos)));
        }

        if self.peek() == Some(b'}') {
            self.pos += 1;
            if self.mode() == Mode::Struct {
                self.pop_mode();
            }
            return ScanStep::Emit(self.emit_token((start, StateToken::StructStop, self.pos)));
        }

        if let Some(tok) = self.lex_string_lit() {
            return ScanStep::Emit(self.emit_result(tok));
        }

        if let Some(tok) = self.lex_styled_id() {
            return ScanStep::Emit(self.emit_token(tok));
        }

        if let Some(tok) = self.lex_descr() {
            return ScanStep::Emit(self.emit_token(tok));
        }

        if let Some(tok) = self.lex_id() {
            return ScanStep::Emit(self.emit_token(tok));
        }

        let bad = self
            .input
            .get(self.pos..)
            .and_then(|s| s.chars().next())
            .unwrap_or('?');
        self.pos += bad.len_utf8().max(1);
        ScanStep::Emit(Err(StateLexicalError::new(format!(
            "Unexpected character '{bad}'"
        ))))
    }
}

#[cfg(test)]
impl Iterator for Lexer<'_> {
    type Item = <Self as TokenScanner>::Event;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_token()
    }
}

#[cfg(test)]
mod tests {
    use super::{Lexer, SourceSpan, StateToken};

    #[test]
    fn state_unclosed_note_run_preserves_each_error_and_newline_span() {
        let line = "note left of a\n";
        let source = line.repeat(5_000);
        let mut lexer = Lexer::new(&source);
        for index in 0..5_000 {
            let error = lexer.next().unwrap().unwrap_err();
            assert_eq!(error.message, "Unterminated note block; missing 'end note'");
            assert_eq!(error.span, None);
            assert!(matches!(
                lexer.next().unwrap().unwrap(),
                (start, StateToken::Newline, end)
                    if start == (index + 1) * line.len() - 1 && end == start + 1
            ));
        }
        assert_eq!(lexer.note_terminator_scans, 1);
        assert!(
            matches!(lexer.next().unwrap().unwrap(), (start, StateToken::Newline, end)
            if start == source.len() && end == start)
        );
        assert!(lexer.next().is_none());
    }

    #[test]
    fn state_note_terminator_preserves_payload_spans_and_recovery() {
        let source = "note left of a\r\n  one\r\n    two\r\n  EnD NoTe\r\nnote left of b\n";
        let text_end = source.find("EnD NoTe").unwrap() + "EnD NoTe".len();
        let mut lexer = Lexer::new(source);
        assert!(matches!(
            lexer.next().unwrap().unwrap(),
            (0, StateToken::Note, 4)
        ));
        assert!(matches!(
            lexer.next().unwrap().unwrap(),
            (5, StateToken::LeftOf, 13)
        ));
        assert!(
            matches!(lexer.next().unwrap().unwrap(), (13, StateToken::Id(id), 14) if id == "a")
        );
        assert!(
            matches!(lexer.next().unwrap().unwrap(), (14, StateToken::NoteText(text), end)
            if text == "one\r\n    two" && end == text_end)
        );
        assert!(
            matches!(lexer.next().unwrap().unwrap(), (start, StateToken::Newline, end)
            if start == text_end && end == text_end + 2)
        );
        assert_eq!(
            lexer.next().unwrap().unwrap_err().message,
            "Unterminated note block; missing 'end note'"
        );
    }

    #[test]
    fn state_same_line_declaration_run_preserves_every_token_span() {
        let declaration = "state a ";
        let source = declaration.repeat(10_000);
        let mut lexer = Lexer::new(&source);
        for index in 0..10_000 {
            assert!(matches!(
                lexer.next().unwrap().unwrap(),
                (start, StateToken::CompositState(id), end)
                    if id == "a" && start == index * declaration.len() + 6 && end == start + 1
            ));
        }
        assert_eq!(lexer.state_line_scans, 1);
        assert!(
            matches!(lexer.next().unwrap().unwrap(), (start, StateToken::Newline, end)
            if start == source.len() && end == start)
        );
        assert!(lexer.next().is_none());
    }

    #[test]
    fn state_line_lookahead_preserves_stereotype_priority_and_brace_spans() {
        let source = "state a <<choice>> <<FoRk>> <<fork>> state b [[JoIn]]\r\nstate c <<choice>>\nstate d { state e extra\u{feff} { } }\nstate f\r\n { }";
        let mut lexer = Lexer::new(source);
        let fork_end = source.find("<<fork>>").unwrap() + "<<fork>>".len();
        assert!(
            matches!(lexer.next().unwrap().unwrap(), (6, StateToken::Fork(id), end)
            if id == "a <<choice>> <<FoRk>>" && end == fork_end)
        );
        let join_start = source.find("b [[JoIn]]").unwrap();
        assert!(
            matches!(lexer.next().unwrap().unwrap(), (start, StateToken::Join(id), end)
            if id == "b" && start == join_start && end == join_start + "b [[JoIn]]".len())
        );
        assert!(matches!(
            lexer.next().unwrap().unwrap().1,
            StateToken::Newline
        ));
        let choice_start = source.find("c <<choice>>").unwrap();
        assert!(
            matches!(lexer.next().unwrap().unwrap(), (start, StateToken::Choice(id), end)
            if id == "c" && start == choice_start && end == choice_start + "c <<choice>>".len())
        );
        assert!(matches!(
            lexer.next().unwrap().unwrap().1,
            StateToken::Newline
        ));
        let composite_start = source.find("d {").unwrap();
        assert!(
            matches!(lexer.next().unwrap().unwrap(), (start, StateToken::CompositState(id), end)
            if id == "d" && start == composite_start && end == start + 1)
        );
        assert!(
            matches!(lexer.next().unwrap().unwrap(), (start, StateToken::StructStart, end)
            if start == composite_start + 2 && end == start + 1)
        );
        let bad_start = source.find("extra").unwrap();
        let error = lexer.next().unwrap().unwrap_err();
        assert_eq!(error.message, "State name must be a single word");
        assert_eq!(
            error.span,
            Some(SourceSpan::new(bad_start, bad_start + "extra".len()))
        );

        let rest = lexer.collect::<Result<Vec<_>, _>>().unwrap();
        let next_line_start = source.find("f\r\n").unwrap();
        assert!(rest.windows(2).any(|tokens| matches!(tokens,
            [(start, StateToken::CompositState(id), end), (brace, StateToken::StructStart, brace_end)]
                if id == "f" && *start == next_line_start && *end == start + 1
                    && *brace == start + "f\r\n ".len() && *brace_end == brace + 1
        )));
    }

    #[test]
    fn composite_ids_preserve_punctuation_and_utf8_token_spans() {
        for id in ["A-B", "A:B", "外部-状態:組"] {
            for newline in ["\n", "\r\n"] {
                let source = format!("stateDiagram-v2{newline}state {id} {{{newline}}}{newline}");
                let tokens = Lexer::new(&source)
                    .collect::<Result<Vec<_>, _>>()
                    .expect("composite tokens");
                let composites: Vec<_> = tokens
                    .iter()
                    .filter_map(|(start, token, end)| match token {
                        StateToken::CompositState(value) => Some((*start, value.as_str(), *end)),
                        _ => None,
                    })
                    .collect();
                let start = source.find(id).unwrap();
                assert_eq!(composites, [(start, id, start + id.len())], "{source:?}");
            }
        }
    }

    #[test]
    fn ordinary_ids_keep_transition_and_description_boundaries() {
        let tokens = Lexer::new("stateDiagram-v2\nA-->B:x:y")
            .map(|event| event.expect("ordinary transition token").1)
            .collect::<Vec<_>>();
        assert!(matches!(
            tokens.as_slice(),
            [
                StateToken::Sd,
                StateToken::Id(source),
                StateToken::Arrow,
                StateToken::Id(target),
                StateToken::Descr(description),
                StateToken::Newline,
            ] if source == "A" && target == "B" && description == "x:y"
        ));

        let events: Vec<_> = Lexer::new("stateDiagram-v2\nA-B --> C\n").collect();
        assert!(events.iter().any(Result::is_err));
        assert!(
            !events
                .iter()
                .any(|event| { matches!(event, Ok((_, StateToken::Id(id), _)) if id == "A-B") })
        );
    }

    #[test]
    fn missing_state_id_leaves_the_error_state_before_recovery() {
        let events: Vec<_> = Lexer::new("stateDiagram-v2\nstate {\nA --> B\n}\n")
            .take(32)
            .collect();
        assert!(
            events.len() < 32,
            "recovery must leave the missing-id state"
        );
        assert_eq!(events.iter().filter(|event| event.is_err()).count(), 1);
        assert!(
            events
                .iter()
                .any(|event| { matches!(event, Ok((_, StateToken::Id(id), _)) if id == "B") })
        );
    }

    #[test]
    fn state_direction_rules_match_only_complete_statements_and_preserve_value_spans() {
        for (source, expected, offset) in [
            ("direction\tLR", "LR", 10),
            ("prefixdirection rlignored", "RL", 16),
            ("direction LR direction TB", "TB", 23),
            ("direction RL\r direction TB", "RL", 10),
            ("direction RL\u{2028} direction TB", "RL", 10),
            ("direction\nBT", "BT", 10),
        ] {
            let (start, token, end) = Lexer::new(source).next().unwrap().unwrap();
            let StateToken::Direction(direction) = token else {
                panic!("expected direction for {source:?}")
            };
            assert_eq!(direction.value, expected, "{source:?}");
            assert_eq!(
                direction.selection,
                SourceSpan::new(offset, offset + 2),
                "{source:?}"
            );
            assert_eq!((start, end), (0, source.len()), "{source:?}");
        }
        for source in [
            "direction",
            "direction --> X",
            "direction_name",
            "direction XX",
        ] {
            assert!(
                matches!(
                    Lexer::new(source).next().unwrap().unwrap().1,
                    StateToken::Id(_)
                ),
                "{source}"
            );
        }
    }

    #[test]
    fn state_descriptions_preserve_following_colons() {
        let input = "stateDiagram-v2\nmyState : status: active\n";
        let descriptions: Vec<_> = Lexer::new(input)
            .map(|event| event.expect("state token").1)
            .filter_map(|token| match token {
                StateToken::Descr(description) => Some(description),
                _ => None,
            })
            .collect();

        assert_eq!(descriptions, vec!["status: active"]);
    }
}
