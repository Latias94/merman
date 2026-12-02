//! Stateful Class lexer with source-relative token spans.

use crate::scan::{
    ScanStep, TokenScanner, consume_line_ending, is_ecmascript_inline_whitespace,
    is_mermaid_unicode_text,
};
use merman_model::SourceSpan;
use merman_model::text::{GenericTypesPlan, is_ecmascript_whitespace};
use std::collections::VecDeque;

fn class_generic_suffix_len(input: &str) -> Option<usize> {
    GenericTypesPlan::closed_group_len(input)
        // Preserve Jison's single-pair token when the source has no closed nested list.
        .or_else(|| input[1..].find('~').map(|close| close + 2))
}

/// A Class token in the lexical event stream.
#[derive(Debug, Clone)]
pub enum Tok {
    Newline,

    ClassDiagram,

    Direction(String),

    ClassKw,
    NamespaceKw,

    Note,
    NoteFor,

    CssClass,
    StyleKw,
    ClassDefKw,
    ClickKw,
    LinkKw,
    CallbackKw,
    HrefKw,
    CallKw,

    StructStart,
    StructStop,

    SquareStart,
    SquareStop,

    AnnotationStart,
    AnnotationStop,

    StyleSeparator,
    Comma,

    Ext,
    Dep,
    Comp,
    Agg,
    Lollipop,
    Line,
    DottedLine,

    Label(String),
    Str(String),
    Name(String),
    Member(String),
    RestOfLine(String),
    LinkTarget(String),
    CallbackName(String),
    CallbackArgs(String),

    AccTitle(String),
    AccDescr(String),
    AccDescrMultiline(String),
}

/// Lexical constructs whose value slot can be restored by an editor.
#[cfg(feature = "editor-facts")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClassLexicalExpectation {
    Direction,
    CallbackArguments,
}

/// A lexical failure, with the exact span of the rejected input or missing value.
#[derive(Debug, Clone)]
pub struct LexError {
    pub message: String,
    pub span: SourceSpan,
    #[cfg(feature = "editor-facts")]
    pub expectation: Option<ClassLexicalExpectation>,
}

impl LexError {
    fn new(message: impl Into<String>, span: SourceSpan) -> Self {
        Self {
            message: message.into(),
            span,
            #[cfg(feature = "editor-facts")]
            expectation: None,
        }
    }

    #[cfg(feature = "editor-facts")]
    fn expecting(mut self, expectation: ClassLexicalExpectation) -> Self {
        self.expectation = Some(expectation);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Default,
    AfterClass,
    ClassBody,
    LineNeedId,
    ClassDefNeedId,
    ClassDefAfterId,
    LineRest,
    ClickNeedId,
    ClickAfterId,
    ClickNeedCallbackName,
    ClickAfterCallbackName,
}

pub(super) struct Lexer<'input> {
    input: &'input str,
    pos: usize,
    pending: VecDeque<(usize, Tok, usize)>,
    mode: Mode,
    missing_close_paren_from: Option<usize>,
}

/// A spanned token or recoverable lexical error.
pub type ClassLexicalEvent = Result<(usize, Tok, usize), LexError>;

/// Whether a replacement identifier requires Class's quoted-name form.
#[cfg(feature = "editor-facts")]
pub fn editor_name_requires_backticks(name: &str) -> Option<bool> {
    if name.is_empty()
        || !name.chars().all(|ch| {
            if ch.is_ascii() {
                ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')
            } else {
                !is_ecmascript_whitespace(ch) && !ch.is_control()
            }
        })
    {
        return None;
    }

    // Backticks admit non-ASCII names outside the pinned UNICODE_TEXT ranges. Use the
    // lexer itself to distinguish those names and reserved tokens from an ordinary Name.
    let mut lexer = Lexer::new(name);
    let unquoted = matches!(
        lexer.next(),
        Some(Ok((0, Tok::Name(value), end))) if end == name.len() && value == name
    ) && lexer.next().is_none();
    Some(!unquoted)
}

/// Whether an adjacent token would absorb part of a renamed, unquoted Class name.
#[cfg(feature = "editor-facts")]
pub fn editor_name_needs_separator(name: &str, suffix: &str) -> bool {
    if suffix.chars().next().is_some_and(char::is_alphanumeric) {
        return true;
    }
    let operator = if suffix.starts_with("--") {
        "--"
    } else if suffix.starts_with("..") {
        ".."
    } else {
        return false;
    };
    // Only the adjacent line token is needed to expose a trailing `o` becoming aggregation
    // or a trailing `-` joining the line. Keep the complete candidate as the first Name.
    let mut probe = String::with_capacity(name.len() + operator.len());
    probe.push_str(name);
    probe.push_str(operator);
    !matches!(
        Lexer::new(&probe).next(),
        Some(Ok((0, Tok::Name(value), end))) if end == name.len() && value == name
    )
}

impl<'input> Lexer<'input> {
    pub(super) fn new(input: &'input str) -> Self {
        Self {
            input,
            pos: 0,
            pending: VecDeque::new(),
            mode: Mode::Default,
            missing_close_paren_from: None,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.input[self.pos..].chars().next()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.input[self.pos..].chars().next() {
            if !is_ecmascript_inline_whitespace(ch) {
                break;
            }
            self.pos += ch.len_utf8();
        }
    }

    fn starts_with(&self, s: &str) -> bool {
        self.input[self.pos..].starts_with(s)
    }

    fn starts_with_word(&self, s: &str) -> bool {
        if !self.starts_with(s) {
            return false;
        }
        let after = self.pos + s.len();
        if after >= self.input.len() {
            return true;
        }
        let next = self.input[after..].chars().next();
        next.is_some_and(|ch| {
            is_ecmascript_whitespace(ch) || matches!(ch, '{' | '}' | '[' | ']' | '"' | '`' | ':')
        })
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

    fn lex_newline(&mut self) -> Option<(usize, Tok, usize)> {
        let start = self.pos;
        self.pos = consume_line_ending(self.input, self.pos)?;
        // Jison emits one NEWLINE for whitespace through its final physical line ending.
        // A skipped lexical construct between line endings must keep them separate.
        let after_line_ending = self.pos;
        for (offset, ch) in self.input[after_line_ending..].char_indices() {
            if !is_ecmascript_whitespace(ch) {
                break;
            }
            if matches!(ch, '\r' | '\n') {
                self.pos = after_line_ending + offset + ch.len_utf8();
            }
        }
        if matches!(
            self.mode,
            Mode::AfterClass | Mode::ClassDefNeedId | Mode::ClickNeedId | Mode::ClickAfterId
        ) {
            self.mode = Mode::Default;
        }
        Some((start, Tok::Newline, self.pos))
    }

    fn lex_comment(&mut self) -> bool {
        if self.starts_with("%%") {
            let _ = self.read_to_newline();
            return true;
        }
        false
    }

    fn lex_accessibility(&mut self) -> Option<ScanStep<ClassLexicalEvent>> {
        if self.mode != Mode::Default {
            return None;
        }
        let start = self.pos;
        let (description, suffix) =
            if let Some(suffix) = self.input[start..].strip_prefix("accTitle") {
                (false, suffix)
            } else {
                (true, self.input[start..].strip_prefix("accDescr")?)
            };
        let suffix = suffix.trim_start_matches(is_ecmascript_whitespace);
        if description && let Some(body) = suffix.strip_prefix('{') {
            let opening = self.input.len() - suffix.len();
            let body = body.trim_start_matches(is_ecmascript_whitespace);
            let Some(end_rel) = body.find('}') else {
                self.pos = self.input.len();
                return Some(ScanStep::Emit(Err(LexError::new(
                    "Unterminated accDescr block; missing '}'",
                    SourceSpan::new(opening, opening + 1),
                ))));
            };
            self.pos = self.input.len() - body.len() + end_rel + 1;
            if end_rel == 0 {
                return Some(ScanStep::Skip);
            }
            return Some(ScanStep::Emit(Ok((
                start,
                Tok::AccDescrMultiline(
                    body[..end_rel]
                        .trim_matches(is_ecmascript_whitespace)
                        .to_string(),
                ),
                self.pos,
            ))));
        }
        let body = suffix
            .strip_prefix(':')?
            .trim_start_matches(is_ecmascript_whitespace);
        self.pos = self.input.len() - body.len();
        let end = body.find('\n').unwrap_or(body.len());
        let value = body[..end]
            .trim_matches(is_ecmascript_whitespace)
            .to_string();
        self.pos += end;
        let token = if description {
            Tok::AccDescr(value)
        } else {
            Tok::AccTitle(value)
        };
        Some(ScanStep::Emit(Ok((start, token, self.pos))))
    }

    fn lex_keyword(&mut self) -> Option<(usize, Tok, usize)> {
        let start = self.pos;
        if self.starts_with_word("classDiagram-v2") {
            self.pos += "classDiagram-v2".len();
            return Some((start, Tok::ClassDiagram, self.pos));
        }
        if self.starts_with_word("classDiagram") {
            self.pos += "classDiagram".len();
            return Some((start, Tok::ClassDiagram, self.pos));
        }

        if self.starts_with_word("namespace") {
            self.pos += "namespace".len();
            return Some((start, Tok::NamespaceKw, self.pos));
        }
        if self.starts_with_word("class") {
            self.pos += "class".len();
            self.mode = Mode::AfterClass;
            return Some((start, Tok::ClassKw, self.pos));
        }

        if self.starts_with("note for") {
            self.pos += "note for".len();
            return Some((start, Tok::NoteFor, self.pos));
        }
        if self.starts_with_word("note") {
            self.pos += "note".len();
            return Some((start, Tok::Note, self.pos));
        }

        if self.starts_with_word("cssClass") {
            self.pos += "cssClass".len();
            return Some((start, Tok::CssClass, self.pos));
        }
        if self.starts_with_word("style") {
            self.pos += "style".len();
            self.mode = Mode::LineNeedId;
            return Some((start, Tok::StyleKw, self.pos));
        }
        if self.starts_with_word("classDef") {
            self.pos += "classDef".len();
            self.mode = Mode::ClassDefNeedId;
            return Some((start, Tok::ClassDefKw, self.pos));
        }
        if self.starts_with_word("click") {
            self.pos += "click".len();
            self.mode = Mode::ClickNeedId;
            return Some((start, Tok::ClickKw, self.pos));
        }
        if self.starts_with_word("link") {
            self.pos += "link".len();
            return Some((start, Tok::LinkKw, self.pos));
        }
        if self.starts_with_word("callback") {
            self.pos += "callback".len();
            return Some((start, Tok::CallbackKw, self.pos));
        }
        if self.starts_with_word("href") {
            self.pos += "href".len();
            return Some((start, Tok::HrefKw, self.pos));
        }

        None
    }

    fn lex_direction(&mut self) -> Option<std::result::Result<(usize, Tok, usize), LexError>> {
        let start = self.pos;
        if !self.starts_with_word("direction") {
            return None;
        }
        self.pos += "direction".len();
        self.skip_ws();
        let direction_start = self.pos;
        while let Some(ch) = self.input[self.pos..].chars().next() {
            if is_ecmascript_whitespace(ch) || ch == ';' {
                break;
            }
            self.pos += ch.len_utf8();
        }
        let direction_end = self.pos;
        let _ = self.read_to_newline();
        let direction = &self.input[direction_start..direction_end];
        let selection = SourceSpan::new(direction_start, direction_end);
        let dir = if direction == "TB" {
            "TB"
        } else if direction == "BT" {
            "BT"
        } else if direction == "LR" {
            "LR"
        } else if direction == "RL" {
            "RL"
        } else {
            let error = LexError::new("invalid class direction", selection);
            #[cfg(feature = "editor-facts")]
            let error = error.expecting(ClassLexicalExpectation::Direction);
            return Some(Err(error));
        };
        Some(Ok((start, Tok::Direction(dir.to_string()), self.pos)))
    }

    fn lex_link_target(&mut self) -> Option<(usize, Tok, usize)> {
        let start = self.pos;
        for t in ["_self", "_blank", "_parent", "_top"] {
            if self.starts_with_word(t) {
                self.pos += t.len();
                return Some((start, Tok::LinkTarget(t.to_string()), self.pos));
            }
        }
        None
    }

    fn lex_click_call(&mut self) -> Option<(usize, Tok, usize)> {
        if self.mode != Mode::ClickAfterId {
            return None;
        }
        if self.starts_with_word("call") {
            let start = self.pos;
            self.pos += "call".len();
            self.mode = Mode::ClickNeedCallbackName;
            return Some((start, Tok::CallKw, self.pos));
        }
        None
    }

    fn lex_callback_name(&mut self) -> Option<(usize, Tok, usize)> {
        if self.mode != Mode::ClickNeedCallbackName {
            return None;
        }
        self.skip_ws();
        let start = self.pos;
        let bytes = self.input.as_bytes();
        let mut end = self.pos;
        while end < self.input.len() {
            let b = bytes[end];
            if b.is_ascii_whitespace() || b == b'\n' || b == b'(' {
                break;
            }
            end += 1;
        }
        if end == self.pos {
            return None;
        }
        let s = self.input[self.pos..end].to_string();
        self.pos = end;
        self.mode = Mode::ClickAfterCallbackName;
        Some((start, Tok::CallbackName(s), self.pos))
    }

    fn lex_callback_args(&mut self) -> Option<std::result::Result<(usize, Tok, usize), LexError>> {
        if self.mode != Mode::ClickAfterCallbackName {
            return None;
        }
        let start = self.pos;
        if self.peek()? != b'(' {
            return None;
        }
        self.pos += 1;
        let end_rel = if self
            .missing_close_paren_from
            .is_some_and(|from| self.pos >= from)
        {
            None
        } else {
            self.input[self.pos..].find(')')
        };
        let Some(end_rel) = end_rel else {
            self.missing_close_paren_from.get_or_insert(self.pos);
            self.mode = Mode::Default;
            let error = LexError::new(
                "Unterminated callback arguments; missing ')'",
                SourceSpan::new(start, self.pos),
            );
            #[cfg(feature = "editor-facts")]
            let error = error.expecting(ClassLexicalExpectation::CallbackArguments);
            return Some(Err(error));
        };
        let args = self.input[self.pos..self.pos + end_rel].trim().to_string();
        self.pos = self.pos + end_rel + 1;
        self.mode = Mode::ClickAfterId;
        Some(Ok((start, Tok::CallbackArgs(args), self.pos)))
    }

    fn lex_rest_of_line(&mut self) -> Option<(usize, Tok, usize)> {
        if self.mode != Mode::LineRest {
            return None;
        }
        let start = self.pos;
        let s = self.read_to_newline();
        self.mode = Mode::Default;
        Some((start, Tok::RestOfLine(s.trim().to_string()), self.pos))
    }

    fn lex_punct(&mut self) -> Option<(usize, Tok, usize)> {
        let start = self.pos;
        match self.peek()? {
            b'{' => {
                self.pos += 1;
                if self.mode == Mode::AfterClass {
                    self.mode = Mode::ClassBody;
                }
                Some((start, Tok::StructStart, self.pos))
            }
            b'}' => {
                self.pos += 1;
                if self.mode == Mode::ClassBody {
                    self.mode = Mode::Default;
                }
                Some((start, Tok::StructStop, self.pos))
            }
            b'[' => {
                self.pos += 1;
                Some((start, Tok::SquareStart, self.pos))
            }
            b']' => {
                self.pos += 1;
                Some((start, Tok::SquareStop, self.pos))
            }
            b'<' => {
                if self.input[self.pos..].starts_with("<<") {
                    self.pos += 2;
                    return Some((start, Tok::AnnotationStart, self.pos));
                }
                if self.input[self.pos..].starts_with("<|") {
                    self.pos += 2;
                    return Some((start, Tok::Ext, self.pos));
                }
                self.pos += 1;
                Some((start, Tok::Dep, self.pos))
            }
            b'>' => {
                if self.input[self.pos..].starts_with(">>") {
                    self.pos += 2;
                    return Some((start, Tok::AnnotationStop, self.pos));
                }
                self.pos += 1;
                Some((start, Tok::Dep, self.pos))
            }
            b'|' => {
                if self.input[self.pos..].starts_with("|>") {
                    self.pos += 2;
                    return Some((start, Tok::Ext, self.pos));
                }
                None
            }
            b'(' => {
                if self.input[self.pos..].starts_with("()") {
                    self.pos += 2;
                    return Some((start, Tok::Lollipop, self.pos));
                }
                None
            }
            b'*' => {
                self.pos += 1;
                Some((start, Tok::Comp, self.pos))
            }
            b'o' => {
                let next = self.input.as_bytes().get(self.pos + 1).copied();
                // The aggregation rule wins ties with ALPHA's ASCII `\w+` rule.
                // A longer ASCII word keeps its `o`; quoted and Unicode names do not.
                if next.is_none_or(|byte| !byte.is_ascii_alphanumeric() && byte != b'_') {
                    self.pos += 1;
                    Some((start, Tok::Agg, self.pos))
                } else {
                    None
                }
            }
            b'.' => {
                if self.input[self.pos..].starts_with("..") {
                    self.pos += 2;
                    Some((start, Tok::DottedLine, self.pos))
                } else {
                    None
                }
            }
            b'-' => {
                if self.input[self.pos..].starts_with("--") {
                    self.pos += 2;
                    Some((start, Tok::Line, self.pos))
                } else {
                    None
                }
            }
            b':' => {
                if self.input[self.pos..].starts_with(":::") {
                    self.pos += 3;
                    Some((start, Tok::StyleSeparator, self.pos))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn lex_label(&mut self) -> Option<(usize, Tok, usize)> {
        let start = self.pos;
        if self.peek()? != b':' {
            return None;
        }
        if self.input[self.pos..].starts_with(":::") {
            return None;
        }
        self.pos += 1;
        let s = self.read_to_newline();
        Some((start, Tok::Label(format!(":{}", s)), self.pos))
    }

    fn lex_str(&mut self) -> Option<std::result::Result<(usize, Tok, usize), LexError>> {
        let start = self.pos;
        if self.peek()? != b'"' {
            return None;
        }
        self.pos += 1;
        let Some(rel_end) = self.input[self.pos..].find('"') else {
            return Some(Err(LexError::new(
                "Unterminated string literal; missing '\"'",
                SourceSpan::new(start, self.pos),
            )));
        };
        let s = self.input[self.pos..self.pos + rel_end].to_string();
        self.pos = self.pos + rel_end + 1;
        Some(Ok((start, Tok::Str(s), self.pos)))
    }

    fn lex_name(&mut self) -> Option<std::result::Result<(usize, Tok, usize), LexError>> {
        if self.mode == Mode::ClassBody {
            return None;
        }
        let start = self.pos;
        let quoted = self.peek()? == b'`';
        let mut s = if quoted {
            self.pos += 1;
            let rel_end = self.input[self.pos..]
                .find('`')
                .unwrap_or(self.input.len() - self.pos);
            let s = self.input[self.pos..self.pos + rel_end].to_string();
            self.pos = (self.pos + rel_end + 1).min(self.input.len());
            s
        } else {
            let bytes = self.input.as_bytes();
            let mut end = self.pos;
            let mut scanned_generic = false;
            while end < self.input.len() {
                let b = bytes[end];
                if b == b'~' {
                    let suffix = &self.input[end..];
                    let len = if scanned_generic {
                        suffix[1..].find('~').map(|close| close + 2)
                    } else {
                        scanned_generic = true;
                        class_generic_suffix_len(suffix)
                    };
                    if let Some(len) = len {
                        end += len;
                        continue;
                    }
                }
                if b.is_ascii_whitespace()
                    || b == b'\n'
                    || b == b'{'
                    || b == b'}'
                    || b == b'['
                    || b == b']'
                    || b == b'"'
                    || b == b','
                {
                    break;
                }
                if b == b':' {
                    break;
                }
                if b == b'<' || b == b'>' {
                    break;
                }
                if b == b'*' || (b == b'(' && bytes.get(end + 1) == Some(&b')')) {
                    break;
                }
                // Jison recognizes aggregation when `o` starts a new ALPHA token,
                // including after punctuation, Unicode text or a generic suffix.
                if b == b'o' && end > self.pos {
                    let previous = bytes[end - 1];
                    if !previous.is_ascii_alphanumeric()
                        && previous != b'_'
                        && (bytes[end + 1..].starts_with(b"--")
                            || bytes[end + 1..].starts_with(b".."))
                    {
                        break;
                    }
                }
                if b == b'.' && end + 1 < bytes.len() && bytes[end + 1] == b'.' {
                    break;
                }
                if b == b'-' && end + 1 < bytes.len() && bytes[end + 1] == b'-' {
                    break;
                }
                if !b.is_ascii() {
                    let ch = self.input[end..].chars().next()?;
                    if !is_mermaid_unicode_text(ch) {
                        break;
                    }
                    end += ch.len_utf8();
                    continue;
                }
                end += 1;
            }
            if end == start {
                return None;
            }
            self.pos = end;
            self.input[start..end].to_string()
        };
        if s.is_empty() || s.starts_with('~') {
            let name_start = start + usize::from(quoted);
            return Some(Err(LexError::new(
                "Expected a class name before the generic type",
                SourceSpan::new(name_start, (name_start + 1).min(self.pos)),
            )));
        }

        // Both quoted and unquoted className productions accept a separate GENERICTYPE token.
        let after_name = self.pos;
        self.skip_ws();
        if (quoted || !s.contains('~'))
            && self.peek() == Some(b'~')
            && let Some(len) = class_generic_suffix_len(&self.input[self.pos..])
        {
            let end = self.pos + len;
            s.push_str(&self.input[self.pos..end]);
            self.pos = end;
        } else {
            self.pos = after_name;
        }
        if self.mode == Mode::LineNeedId {
            self.mode = Mode::LineRest;
        }
        if self.mode == Mode::ClassDefNeedId {
            self.mode = Mode::ClassDefAfterId;
        }
        if self.mode == Mode::ClickNeedId {
            self.mode = Mode::ClickAfterId;
        }
        Some(Ok((start, Tok::Name(s), self.pos)))
    }

    fn lex_member(&mut self) -> Option<std::result::Result<(usize, Tok, usize), LexError>> {
        if self.mode != Mode::ClassBody {
            return None;
        }
        if self.peek() == Some(b'}') {
            return None;
        }
        if self.peek() == Some(b'{') {
            let start = self.pos;
            self.pos += 1;
            return Some(Err(LexError::new(
                "Unexpected '{' inside class body",
                SourceSpan::new(start, self.pos),
            )));
        }
        let start = self.pos;
        while let Some(b) = self.peek() {
            if matches!(b, b'{' | b'}' | b'\r' | b'\n') {
                break;
            }
            self.pos += 1;
        }
        let s = &self.input[start..self.pos];
        Some(Ok((start, Tok::Member(s.to_string()), self.pos)))
    }

    fn emit(
        &mut self,
        token: (usize, Tok, usize),
    ) -> ScanStep<std::result::Result<(usize, Tok, usize), LexError>> {
        ScanStep::Emit(Ok(token))
    }

    fn emit_result(
        &mut self,
        token: std::result::Result<(usize, Tok, usize), LexError>,
    ) -> ScanStep<std::result::Result<(usize, Tok, usize), LexError>> {
        ScanStep::Emit(token)
    }
}

impl TokenScanner for Lexer<'_> {
    type Event = ClassLexicalEvent;

    fn scan_step(&mut self) -> ScanStep<Self::Event> {
        if let Some(tok) = self.pending.pop_front() {
            return self.emit(tok);
        }

        self.skip_ws();
        if self.pos >= self.input.len() {
            if self.mode == Mode::ClassBody {
                self.mode = Mode::Default;
                return ScanStep::Emit(Err(LexError::new(
                    "EOF inside class body",
                    SourceSpan::new(self.pos, self.pos),
                )));
            }
            return ScanStep::End;
        }

        if self.mode == Mode::ClassDefAfterId {
            if self.peek() == Some(b',') {
                let start = self.pos;
                self.pos += 1;
                self.mode = Mode::ClassDefNeedId;
                return self.emit((start, Tok::Comma, self.pos));
            }
            self.mode = Mode::LineRest;
        }

        if self.lex_comment() {
            return ScanStep::Skip;
        }

        if let Some(tok) = self.lex_rest_of_line() {
            return self.emit(tok);
        }

        if let Some(tok) = self.lex_click_call() {
            return self.emit(tok);
        }

        if self.mode == Mode::ClassBody
            && let Some(end) = consume_line_ending(self.input, self.pos)
        {
            self.pos = end;
            return ScanStep::Skip;
        }

        if let Some(tok) = self.lex_callback_name() {
            return self.emit(tok);
        }

        if let Some(tok) = self.lex_link_target() {
            return self.emit(tok);
        }

        if let Some(tok) = self.lex_member() {
            return self.emit_result(tok);
        }

        if let Some(tok) = self.lex_newline() {
            return self.emit(tok);
        }

        if let Some(step) = self.lex_accessibility() {
            return step;
        }

        if let Some(tok) = self.lex_direction() {
            return self.emit_result(tok);
        }

        if let Some(tok) = self.lex_keyword() {
            return self.emit(tok);
        }

        if let Some(tok) = self.lex_callback_args() {
            return self.emit_result(tok);
        }

        if let Some(tok) = self.lex_punct() {
            return self.emit(tok);
        }

        if let Some(tok) = self.lex_label() {
            return self.emit(tok);
        }

        if let Some(tok) = self.lex_str() {
            return self.emit_result(tok);
        }

        if let Some(tok) = self.lex_name() {
            return self.emit_result(tok);
        }

        let start = self.pos;
        let _ = self.bump();
        ScanStep::Emit(Err(LexError::new(
            format!("Unexpected character at {start}"),
            SourceSpan::new(start, self.pos),
        )))
    }
}

#[cfg(any(test, feature = "editor-facts"))]
impl Iterator for Lexer<'_> {
    type Item = <Self as TokenScanner>::Event;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_token()
    }
}

#[cfg(test)]
mod tests {
    use super::Lexer;
    use crate::scan::collect_lexical_events;
    use merman_model::{CancelReason, OperationControl};

    #[test]
    fn cancellation_interrupts_skipped_comments_inside_a_class_body() {
        let input = format!(
            "classDiagram\nclass A {{\n{}}}\n",
            "%% comment\n".repeat(1_024)
        );
        let mut lexer = Lexer::new(&input);
        let control = OperationControl::new();
        control.cancel_after_checkpoints(1);
        let error = collect_lexical_events(&mut lexer, &control)
            .expect_err("skipped comments must observe cancellation before the closing brace");
        assert_eq!(error.reason, CancelReason::Requested);
        assert!(lexer.pos > 0 && lexer.pos < input.len());
    }

    #[test]
    fn unterminated_class_body_emits_its_eof_error_once() {
        let events: Vec<_> = Lexer::new("classDiagram\nclass A {\nmember\n")
            .take(16)
            .collect();
        assert!(events.len() < 16, "EOF must terminate after its diagnostic");
        assert_eq!(events.iter().filter(|event| event.is_err()).count(), 1);
    }

    #[test]
    fn unexpected_class_body_brace_is_consumed_before_recovery() {
        let events: Vec<_> = Lexer::new("classDiagram\nclass A {\n{\n}\nclass B\n")
            .take(32)
            .collect();
        assert!(
            events.len() < 32,
            "recovery must consume the rejected brace"
        );
        assert_eq!(events.iter().filter(|event| event.is_err()).count(), 1);
        assert!(
            events.iter().any(|event| {
                matches!(event, Ok((_, super::Tok::Name(name), _)) if name == "B")
            })
        );
    }

    #[test]
    fn class_callback_reports_only_the_first_opening_paren_on_a_run() {
        let prefix = "classDiagram\nclick a call f";
        let input = format!("{prefix}{}\nclass After\n", "(".repeat(500_000));
        let mut lexer = Lexer::new(&input);
        let events: Vec<_> = lexer.by_ref().collect();
        let errors: Vec<_> = events
            .iter()
            .filter_map(|event| event.as_ref().err())
            .collect();
        assert_eq!(errors.len(), 1);
        assert_eq!(
            errors[0].message,
            "Unterminated callback arguments; missing ')'"
        );
        assert_eq!(
            errors[0].span,
            super::SourceSpan::new(prefix.len(), prefix.len() + 1)
        );
        assert_eq!(lexer.missing_close_paren_from, Some(prefix.len() + 1));
        assert!(
            events.iter().any(
                |event| matches!(event, Ok((_, super::Tok::Name(name), _)) if name == "After")
            )
        );
    }

    #[test]
    fn class_callback_reuses_failed_suffix_search_after_multiline_arguments() {
        let line = "click a call f(\n";
        let prefix = "classDiagram\nclick a call f\n(value)\nclick a call f(\n other)\n";
        let input = format!("{prefix}{}class After\n", line.repeat(8_192));
        let mut lexer = Lexer::new(&input);
        let events: Vec<_> = lexer.by_ref().collect();
        let args: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Ok((_, super::Tok::CallbackArgs(args), _)) => Some(args.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(args, ["value", "other"]);
        let errors: Vec<_> = events
            .iter()
            .filter_map(|event| event.as_ref().err())
            .collect();
        assert_eq!(errors.len(), 8_192);
        let first = prefix.len() + line.len() - 2;
        for (index, error) in errors.into_iter().enumerate() {
            let start = first + index * line.len();
            assert_eq!(error.span, super::SourceSpan::new(start, start + 1));
            assert_eq!(
                error.message,
                "Unterminated callback arguments; missing ')'"
            );
        }
        assert_eq!(lexer.missing_close_paren_from, Some(first + 1));
    }
}
