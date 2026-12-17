//! Mermaid 13 `c4-beta` block syntax parser populating the shared [`C4Db`].
//!
//! Grammar reference: `@mermaid-js/diagram-c4` `beta/{tokens,parser,build}.js`:
//! - `diagram:  NEWLINE* "c4-beta" kind? (NEWLINE statement?)*`
//! - `element:  elemKind id STRING (STRING STRING?)? ("instances" STRING)? TAG* body?`
//! - `relation: (STEP ":")? id arrow id (":" STRING STRING?)? TAG*`
//!
//! Unlike legacy PlantUML-style C4 macros, `c4-beta` places `description` before `technology` and
//! supports `\` escapes inside both `"..."` and `'...'` quoted strings. Populating [`C4Db`]
//! directly preserves authored spans and escaped quotes while reusing C4's layout, rendering, and
//! ASCII pipelines.

use super::db::{C4Arg, C4Db};
#[cfg(feature = "editor-facts")]
use super::parse::Observer;
use super::parse::{C4ParseOutcome, c4_parse_issue};
use super::{C4Diagnostic, C4Result};
#[cfg(feature = "editor-facts")]
use super::{C4EntityOccurrence, C4Observation};
use merman_core_preprocess::scan::LineCursor;
use merman_model::{
    MAX_DIAGRAM_NESTING_DEPTH, MermaidConfig, OperationControl, OperationControlResult, SourceSpan,
};
use std::collections::HashSet;

pub(super) fn is_c4_beta_source(code: &str) -> bool {
    let trimmed = code.trim_start_matches('\u{feff}');
    for line in trimmed.lines() {
        let stripped = line.trim_start();
        if stripped.is_empty() || stripped.starts_with("%%") {
            continue;
        }
        return stripped.strip_prefix("c4-beta").is_some_and(|rest| {
            rest.chars()
                .next()
                .is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-')
        });
    }
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BetaElementKind {
    Person,
    SoftwareSystem,
    Container,
    Component,
    Group,
    DeploymentNode,
    InfrastructureNode,
}

impl BetaElementKind {
    fn parse(word: &str) -> Option<Self> {
        match word {
            "person" => Some(Self::Person),
            "softwareSystem" => Some(Self::SoftwareSystem),
            "container" => Some(Self::Container),
            "component" => Some(Self::Component),
            "group" => Some(Self::Group),
            "deploymentNode" => Some(Self::DeploymentNode),
            "infrastructureNode" => Some(Self::InfrastructureNode),
            _ => None,
        }
    }

    #[cfg(feature = "editor-facts")]
    fn detail(self) -> &'static str {
        match self {
            Self::Person => "c4 person",
            Self::SoftwareSystem => "c4 software system",
            Self::Container => "c4 container",
            Self::Component => "c4 component",
            Self::Group => "c4 group",
            Self::DeploymentNode => "c4 deployment node",
            Self::InfrastructureNode => "c4 infrastructure node",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BetaArrow {
    Right,
    Left,
    Both,
    Undirected,
}

#[derive(Debug, Clone)]
struct BetaElement {
    kind: BetaElementKind,
    id: String,
    id_span: SourceSpan,
    name: String,
    description: Option<String>,
    technology: Option<String>,
    instances: Option<String>,
    tags: Vec<String>,
    has_body: bool,
    children: Vec<usize>,
}

#[derive(Debug, Clone)]
struct BetaRelation {
    from: String,
    from_span: SourceSpan,
    to: String,
    to_span: SourceSpan,
    bidirectional: bool,
    description: Option<String>,
    technology: Option<String>,
    tags: Vec<String>,
    span: SourceSpan,
}

#[derive(Debug, Clone)]
struct BetaStyle {
    target: String,
    entries: Vec<(&'static str, String)>,
    span: SourceSpan,
}

struct LineScanner<'a> {
    src: &'a str,
    base: usize,
    pos: usize,
}

impl<'a> LineScanner<'a> {
    fn new(src: &'a str, base: usize) -> Self {
        Self { src, base, pos: 0 }
    }

    fn abs(&self, rel: usize) -> usize {
        self.base + rel
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.rest().chars().next() {
            if matches!(ch, ' ' | '\t' | '\r' | '\u{feff}') {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn at_eol(&mut self) -> bool {
        self.skip_ws();
        self.rest().is_empty() || self.rest().starts_with("%%")
    }

    fn peek_char(&mut self) -> Option<char> {
        self.skip_ws();
        if self.rest().starts_with("%%") {
            return None;
        }
        self.rest().chars().next()
    }

    fn peek_arrow(&mut self) -> Option<(BetaArrow, usize)> {
        self.skip_ws();
        let rest = self.rest();
        if rest.starts_with("<-->") {
            Some((BetaArrow::Both, 4))
        } else if rest.starts_with("-->") {
            Some((BetaArrow::Right, 3))
        } else if rest.starts_with("<--") {
            Some((BetaArrow::Left, 3))
        } else if rest.starts_with("---") {
            Some((BetaArrow::Undirected, 3))
        } else {
            None
        }
    }

    fn consume_arrow(&mut self) -> Option<(BetaArrow, SourceSpan)> {
        let (arrow, len) = self.peek_arrow()?;
        let start = self.pos;
        self.pos += len;
        Some((arrow, SourceSpan::new(self.abs(start), self.abs(self.pos))))
    }

    fn read_word(&mut self) -> Option<(&'a str, SourceSpan)> {
        self.skip_ws();
        if self.rest().starts_with("%%") {
            return None;
        }
        let start = self.pos;
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_alphanumeric() || ch == '_' || ch == '-' {
                // Stop before an arrow like `-->` or `---` when glued without whitespace.
                if ch == '-' && (self.rest().starts_with("-->") || self.rest().starts_with("---")) {
                    break;
                }
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        if self.pos == start {
            None
        } else {
            Some((
                &self.src[start..self.pos],
                SourceSpan::new(self.abs(start), self.abs(self.pos)),
            ))
        }
    }

    fn read_id(&mut self, what: &str) -> C4Result<(&'a str, SourceSpan)> {
        let Some((word, span)) = self.read_word() else {
            let at = self.abs(self.pos);
            return Err(C4Diagnostic::detected_insertion_point(
                format!("expected {what}"),
                at,
            ));
        };
        if is_reserved_statement_word(word) {
            return Err(C4Diagnostic::detected_exact(
                format!("`{word}` starts a statement and cannot be used as an id"),
                span,
            ));
        }
        Ok((word, span))
    }

    fn read_quoted(&mut self, what: &str) -> C4Result<(String, SourceSpan)> {
        self.skip_ws();
        let start = self.pos;
        let Some(quote) = self.rest().chars().next() else {
            return Err(C4Diagnostic::detected_insertion_point(
                format!("expected {what}"),
                self.abs(start),
            ));
        };
        if quote != '"' && quote != '\'' {
            return Err(C4Diagnostic::detected_exact(
                format!("expected {what}"),
                SourceSpan::new(self.abs(start), self.abs(start + quote.len_utf8())),
            ));
        }
        self.pos += quote.len_utf8();
        let mut out = String::new();
        while let Some(ch) = self.rest().chars().next() {
            self.pos += ch.len_utf8();
            if ch == quote {
                return Ok((out, SourceSpan::new(self.abs(start), self.abs(self.pos))));
            }
            if ch == '\\' {
                if let Some(escaped) = self.rest().chars().next() {
                    self.pos += escaped.len_utf8();
                    if escaped == 'n' {
                        out.push('\n');
                    } else {
                        out.push(escaped);
                    }
                    continue;
                }
                break;
            }
            out.push(ch);
        }
        Err(C4Diagnostic::detected_exact(
            format!("unclosed {quote}-quoted string"),
            SourceSpan::new(self.abs(start), self.abs(self.pos)),
        ))
    }

    fn read_tags(&mut self) -> C4Result<Vec<String>> {
        let mut tags = Vec::new();
        loop {
            self.skip_ws();
            if !self.rest().starts_with(":::") {
                break;
            }
            let start = self.pos;
            self.pos += 3;
            let name_start = self.pos;
            while let Some(ch) = self.rest().chars().next() {
                if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                    self.pos += ch.len_utf8();
                } else {
                    break;
                }
            }
            if self.pos == name_start {
                return Err(C4Diagnostic::detected_exact(
                    "expected tag name after `:::`",
                    SourceSpan::new(self.abs(start), self.abs(self.pos)),
                ));
            }
            tags.push(self.src[name_start..self.pos].to_string());
        }
        Ok(tags)
    }

    fn read_style_value(&mut self) -> Option<String> {
        self.skip_ws();
        let rest = self.rest();
        if rest.is_empty() || rest.starts_with("%%") {
            return None;
        }
        let start = self.pos;
        if rest.starts_with('#') {
            self.pos += 1;
            while let Some(ch) = self.rest().chars().next() {
                if ch.is_ascii_hexdigit() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            let hex_len = self.pos - start - 1;
            return matches!(hex_len, 3 | 4 | 6 | 8).then(|| self.src[start..self.pos].to_string());
        }
        let lower_prefix = ["rgba(", "rgb(", "hsla(", "hsl("]
            .into_iter()
            .find(|prefix| {
                rest.as_bytes()
                    .get(..prefix.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
            });
        if let Some(prefix) = lower_prefix {
            self.pos += prefix.len();
            while let Some(ch) = self.rest().chars().next() {
                self.pos += ch.len_utf8();
                if ch == ')' {
                    let value = &self.src[start..self.pos];
                    let inner = &value[prefix.len()..value.len() - 1];
                    let ok = !inner.is_empty()
                        && inner.chars().all(|c| {
                            c.is_ascii_alphanumeric()
                                || matches!(c, ' ' | '\t' | ',' | '.' | '%' | '/' | '+' | '-')
                        });
                    return ok.then(|| value.to_string());
                }
                if ch == '(' {
                    return None;
                }
            }
            return None;
        }
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return None;
        }
        Some(self.src[start..self.pos].to_string())
    }

    fn expect_eol(&mut self, hint: &str) -> C4Result<()> {
        if self.at_eol() {
            return Ok(());
        }
        let start = self.pos;
        let end = strip_beta_comment(self.rest()).trim_end().len() + start;
        Err(C4Diagnostic::detected_exact(
            format!(
                "unexpected trailing token `{}` ({hint})",
                &self.src[start..end]
            ),
            SourceSpan::new(self.abs(start), self.abs(end)),
        ))
    }
}

fn is_reserved_statement_word(word: &str) -> bool {
    matches!(
        word,
        "title" | "accTitle" | "accDescr" | "direction" | "legend" | "style"
    )
}

fn strip_beta_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            continue;
        }
        if ch == '%' && line[idx..].starts_with("%%") {
            return &line[..idx];
        }
    }
    line
}

fn is_valid_css_color(value: &str) -> bool {
    if let Some(hex) = value.strip_prefix('#') {
        return matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if value.eq_ignore_ascii_case("currentColor")
        || value.eq_ignore_ascii_case("transparent")
        || (!value.is_empty() && value.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return true;
    }
    ["rgba(", "rgb(", "hsla(", "hsl("]
        .into_iter()
        .any(|prefix| {
            value.len() > prefix.len()
                && value
                    .as_bytes()
                    .get(..prefix.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
                && value.ends_with(')')
        })
}

fn line_ends_with_lbrace(line: &str) -> bool {
    strip_beta_comment(line).trim_end().ends_with('{')
}

pub(super) fn parse_c4_beta_source(
    code: &str,
    config: &MermaidConfig,
    #[cfg(feature = "editor-facts")] capture_rich: bool,
    #[cfg(feature = "editor-facts")] mut observer: Option<&mut Observer<'_>>,
    control: &OperationControl,
) -> OperationControlResult<C4ParseOutcome> {
    control.checkpoint()?;
    let mut db = C4Db::new(config);
    #[cfg(feature = "editor-facts")]
    let mut observe = {
        if let Some(observer) = observer.as_deref_mut() {
            observer(C4Observation::CaptureStarted);
        }
        observer.filter(|_| capture_rich)
    };
    let mut issues = Vec::new();
    let mut c4_type: &'static str = "C4Context";
    let mut title: Option<String> = None;
    let mut acc_descr: Option<String> = None;
    let mut elements: Vec<BetaElement> = Vec::new();
    let mut root_elements: Vec<usize> = Vec::new();
    let mut relations: Vec<BetaRelation> = Vec::new();
    let mut styles: Vec<BetaStyle> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut error_depth: usize = 0;

    let mut lines = LineCursor::new(code);
    let mut saw_header = false;
    while let Some((raw, line_start)) = lines.next_line() {
        control.checkpoint()?;
        let line_no_bom = if line_start == 0 {
            raw.trim_start_matches('\u{feff}')
        } else {
            raw
        };
        let bom_len = raw.len() - line_no_bom.len();
        let line_base = line_start + bom_len;
        let trimmed = strip_beta_comment(line_no_bom).trim();
        if trimmed.is_empty() {
            continue;
        }
        let leading = line_no_bom.len() - line_no_bom.trim_start().len();
        let line_span = SourceSpan::new(line_base + leading, line_base + leading + trimmed.len());
        let mut scanner = LineScanner::new(line_no_bom, line_base);

        if !saw_header {
            saw_header = true;
            if let Some((word, _)) = scanner.read_word()
                && word == "c4-beta"
            {
                if let Some((kind, kind_span)) = scanner.read_word() {
                    match kind {
                        "context" => c4_type = "C4Context",
                        "container" => c4_type = "C4Container",
                        "component" => c4_type = "C4Component",
                        "dynamic" => c4_type = "C4Dynamic",
                        "deployment" => c4_type = "C4Deployment",
                        other => {
                            issues.push(c4_parse_issue(
                                C4Diagnostic::detected_exact(
                                    format!(
                                        "unknown c4-beta diagram kind `{other}`; expected `context`, `container`, `component`, `dynamic`, or `deployment`"
                                    ),
                                    kind_span,
                                ),
                                kind_span,
                            ));
                            continue;
                        }
                    }
                }
                if let Err(err) = scanner.expect_eol("put each statement on its own line") {
                    issues.push(c4_parse_issue(err, line_span));
                }
            } else {
                issues.push(c4_parse_issue(
                    C4Diagnostic::detected_exact("expected `c4-beta` header", line_span),
                    line_span,
                ));
            }
            continue;
        }

        if error_depth > 0 {
            if scanner.peek_char() == Some('}') {
                error_depth -= 1;
            } else if line_ends_with_lbrace(line_no_bom) {
                error_depth = error_depth.saturating_add(1);
            }
            continue;
        }

        if !open.is_empty() {
            if scanner.peek_char() == Some('}') {
                scanner.pos += 1;
                open.pop();
                if let Err(err) = scanner.expect_eol("put `}` on a line of its own") {
                    issues.push(c4_parse_issue(err, line_span));
                }
                continue;
            }
            match parse_element_line(
                &mut scanner,
                &open,
                &mut elements,
                &mut root_elements,
                #[cfg(feature = "editor-facts")]
                &mut observe,
            ) {
                Ok(Some(idx)) => open.push(idx),
                Ok(None) => {}
                Err(err) => {
                    issues.push(c4_parse_issue(err, line_span));
                    if line_ends_with_lbrace(line_no_bom) {
                        error_depth = error_depth.saturating_add(1);
                    }
                }
            }
            continue;
        }

        // Top-level statement.
        scanner.skip_ws();
        let start_pos = scanner.pos;
        if let Some(after_title) = strip_keyword_boundary(scanner.rest(), "title") {
            #[cfg(feature = "editor-facts")]
            if let Some(obs) = observe.as_deref_mut() {
                obs(C4Observation::DirectivePrefix("title"));
                let text = strip_beta_comment(after_title).trim();
                obs(C4Observation::Payload {
                    text,
                    span: line_span,
                    detail: "c4 title",
                    argument_name: None,
                });
            }
            title = Some(strip_beta_comment(after_title).trim().to_string());
            continue;
        }
        if let Some(after_acc_title) = scanner.rest().strip_prefix("accTitle") {
            let rest = after_acc_title.trim_start();
            if let Some(value) = rest.strip_prefix(':') {
                let text = strip_beta_comment(value).trim().to_string();
                #[cfg(feature = "editor-facts")]
                if let Some(obs) = observe.as_deref_mut() {
                    obs(C4Observation::DirectivePrefix("accTitle"));
                    obs(C4Observation::Payload {
                        text: &text,
                        span: line_span,
                        detail: "c4 accessibility title",
                        argument_name: None,
                    });
                }
                title = Some(text);
                continue;
            }
        }
        if let Some(after_acc_descr) = scanner.rest().strip_prefix("accDescr") {
            let rest = after_acc_descr.trim_start();
            if let Some(value) = rest.strip_prefix(':') {
                let text = strip_beta_comment(value).trim().to_string();
                #[cfg(feature = "editor-facts")]
                if let Some(obs) = observe.as_deref_mut() {
                    obs(C4Observation::DirectivePrefix("accDescr"));
                    obs(C4Observation::Payload {
                        text: &text,
                        span: line_span,
                        detail: "c4 accessibility description",
                        argument_name: None,
                    });
                }
                acc_descr = Some(text);
                continue;
            }
            if let Some(after_brace) = rest.strip_prefix('{') {
                let mut body = Vec::new();
                let mut closed = false;
                let after_brace_code = strip_beta_comment(after_brace);
                if let Some(end) = after_brace_code.find('}') {
                    body.push(after_brace_code[..end].trim().to_string());
                    closed = true;
                } else {
                    if !after_brace_code.trim().is_empty() {
                        body.push(after_brace_code.trim().to_string());
                    }
                    while let Some((next_raw, _)) = lines.next_line() {
                        control.checkpoint()?;
                        let next_clean = strip_beta_comment(next_raw.trim_end_matches('\r'));
                        if let Some(end) = next_clean.find('}') {
                            if !next_clean[..end].trim().is_empty() {
                                body.push(next_clean[..end].trim().to_string());
                            }
                            closed = true;
                            break;
                        }
                        if !next_clean.trim().is_empty() {
                            body.push(next_clean.trim().to_string());
                        }
                    }
                }
                if !closed {
                    issues.push(c4_parse_issue(
                        C4Diagnostic::detected_insertion_point(
                            "unterminated C4 accDescr block",
                            code.len(),
                        ),
                        line_span,
                    ));
                }
                let text = body.join("\n").trim().to_string();
                #[cfg(feature = "editor-facts")]
                if let Some(obs) = observe.as_deref_mut() {
                    obs(C4Observation::DirectivePrefix("accDescr"));
                    obs(C4Observation::Payload {
                        text: &text,
                        span: line_span,
                        detail: "c4 accessibility description",
                        argument_name: None,
                    });
                }
                acc_descr = Some(text);
                continue;
            }
        }

        if scanner.peek_char() == Some('}') {
            issues.push(c4_parse_issue(
                C4Diagnostic::detected_exact("unexpected `}` with no open block", line_span),
                line_span,
            ));
            continue;
        }
        if scanner.peek_char() == Some('{') {
            issues.push(c4_parse_issue(
                C4Diagnostic::detected_exact(
                    "unexpected `{`; a body starts at the end of an element line",
                    line_span,
                ),
                line_span,
            ));
            continue;
        }

        // Check relation with leading step number (`1: a --> b`) or `id arrow id`.
        let mut probe = LineScanner::new(line_no_bom, line_base);
        probe.pos = start_pos;
        let is_step_relation = if let Some((word, _)) = probe.read_word() {
            word.bytes().all(|b| b.is_ascii_digit()) && probe.peek_char() == Some(':')
        } else {
            false
        };
        let mut probe2 = LineScanner::new(line_no_bom, line_base);
        probe2.pos = start_pos;
        let is_arrow_relation = if let Some((word, _)) = probe2.read_word() {
            !is_reserved_statement_word(word) && probe2.peek_arrow().is_some()
        } else {
            false
        };

        if is_step_relation || is_arrow_relation {
            match parse_relation_line(
                &mut scanner,
                is_step_relation,
                line_span,
                #[cfg(feature = "editor-facts")]
                &mut observe,
            ) {
                Ok(rel) => relations.push(rel),
                Err(err) => issues.push(c4_parse_issue(err, line_span)),
            }
            continue;
        }

        let Some((first_word, first_span)) = scanner.read_word() else {
            issues.push(c4_parse_issue(
                C4Diagnostic::detected_exact(
                    format!("unsupported c4-beta statement: {trimmed}"),
                    line_span,
                ),
                line_span,
            ));
            continue;
        };

        if BetaElementKind::parse(first_word).is_some() {
            scanner.pos = start_pos;
            match parse_element_line(
                &mut scanner,
                &open,
                &mut elements,
                &mut root_elements,
                #[cfg(feature = "editor-facts")]
                &mut observe,
            ) {
                Ok(Some(idx)) => open.push(idx),
                Ok(None) => {}
                Err(err) => {
                    issues.push(c4_parse_issue(err, line_span));
                    if line_ends_with_lbrace(line_no_bom) {
                        error_depth = error_depth.saturating_add(1);
                    }
                }
            }
            continue;
        }

        match first_word {
            "direction" => {
                let Some((dir, dir_span)) = scanner.read_word() else {
                    issues.push(c4_parse_issue(
                        C4Diagnostic::detected_exact(
                            "expected `TB`, `BT`, `LR`, or `RL` after `direction`",
                            first_span,
                        ),
                        line_span,
                    ));
                    continue;
                };
                if !matches!(dir, "TB" | "BT" | "LR" | "RL") {
                    issues.push(c4_parse_issue(
                        C4Diagnostic::detected_exact(
                            format!("expected `TB`, `BT`, `LR`, or `RL`, got `{dir}`"),
                            dir_span,
                        ),
                        dir_span,
                    ));
                    continue;
                }
                #[cfg(feature = "editor-facts")]
                if let Some(obs) = observe.as_deref_mut() {
                    obs(C4Observation::DirectivePrefix("direction"));
                    obs(C4Observation::DirectionValue(dir_span));
                }
                if let Err(err) = scanner.expect_eol("put each statement on its own line") {
                    issues.push(c4_parse_issue(err, line_span));
                }
            }
            "legend" => {
                let Some((mode, mode_span)) = scanner.read_word() else {
                    issues.push(c4_parse_issue(
                        C4Diagnostic::detected_exact(
                            "expected `on` or `off` after `legend`",
                            first_span,
                        ),
                        line_span,
                    ));
                    continue;
                };
                if !matches!(mode, "on" | "off") {
                    issues.push(c4_parse_issue(
                        C4Diagnostic::detected_exact(
                            format!("expected `on` or `off`, got `{mode}`"),
                            mode_span,
                        ),
                        mode_span,
                    ));
                    continue;
                }
                if let Err(err) = scanner.expect_eol("put each statement on its own line") {
                    issues.push(c4_parse_issue(err, line_span));
                }
            }
            "style" => match parse_style_line(&mut scanner, line_span) {
                Ok(Some(style)) => styles.push(style),
                Ok(None) => {}
                Err(err) => issues.push(c4_parse_issue(err, line_span)),
            },
            other => {
                issues.push(c4_parse_issue(
                    C4Diagnostic::detected_exact(
                        format!("unknown c4-beta statement or element kind `{other}`"),
                        first_span,
                    ),
                    line_span,
                ));
                if line_ends_with_lbrace(line_no_bom) {
                    error_depth = error_depth.saturating_add(1);
                }
            }
        }
    }

    for idx in open.drain(..) {
        let elem = &elements[idx];
        issues.push(c4_parse_issue(
            C4Diagnostic::detected_exact(
                format!("unclosed body for `{}`; expected `}}`", elem.id),
                elem.id_span,
            ),
            elem.id_span,
        ));
    }

    db.set_c4_type(c4_type, config);
    if let Some(title) = title {
        db.set_title(&title, config);
    }
    if let Some(acc_descr) = acc_descr {
        db.set_acc_description(&acc_descr);
    }

    // Populate elements iteratively (parent before children) matching `buildModel`.
    let mut declared_ids: HashSet<String> = HashSet::new();
    let mut stack: Vec<(usize, Option<String>)> = root_elements
        .into_iter()
        .rev()
        .map(|idx| (idx, None))
        .collect();
    while let Some((idx, parent_scope)) = stack.pop() {
        control.checkpoint()?;
        let elem = &elements[idx];
        let mut child_scope = parent_scope.clone();
        if !declared_ids.insert(elem.id.clone()) {
            issues.push(c4_parse_issue(
                C4Diagnostic::detected_exact(
                    format!("duplicate c4-beta element id `{}`", elem.id),
                    elem.id_span,
                ),
                elem.id_span,
            ));
        } else {
            match insert_beta_element(&mut db, elem, parent_scope.as_deref()) {
                Ok(scope) => {
                    if let Some(scope) = scope {
                        child_scope = Some(scope);
                    }
                }
                Err(err) => issues.push(c4_parse_issue(err, elem.id_span)),
            }
        }
        for &child_idx in elem.children.iter().rev() {
            stack.push((child_idx, child_scope.clone()));
        }
    }

    for rel in relations {
        control.checkpoint()?;
        let mut missing = false;
        if !declared_ids.contains(&rel.from) {
            missing = true;
            issues.push(c4_parse_issue(
                C4Diagnostic::detected_exact(
                    format!(
                        "relation `{} --> {}` references unknown element `{}`",
                        rel.from, rel.to, rel.from
                    ),
                    rel.from_span,
                ),
                rel.from_span,
            ));
        }
        if !declared_ids.contains(&rel.to) {
            missing = true;
            issues.push(c4_parse_issue(
                C4Diagnostic::detected_exact(
                    format!(
                        "relation `{} --> {}` references unknown element `{}`",
                        rel.from, rel.to, rel.to
                    ),
                    rel.to_span,
                ),
                rel.to_span,
            ));
        }
        if missing {
            continue;
        }
        let rel_type = if rel.bidirectional { "birel" } else { "rel" };
        let mut args = vec![
            C4Arg::Text(rel.from),
            C4Arg::Text(rel.to),
            C4Arg::Text(rel.description.unwrap_or_default()),
            C4Arg::Text(rel.technology.unwrap_or_default()),
            C4Arg::Text(String::new()),
        ];
        if !rel.tags.is_empty() {
            args.push(C4Arg::Named {
                key: "tags".to_string(),
                value: rel.tags.join(","),
            });
        }
        if let Err(err) = db.add_rel(rel_type, &args) {
            issues.push(c4_parse_issue(err, rel.span));
        }
    }

    for style in styles {
        control.checkpoint()?;
        if style.entries.is_empty() {
            continue;
        }
        let mut args = Vec::with_capacity(style.entries.len() + 1);
        args.push(C4Arg::Text(style.target));
        for (key, value) in style.entries {
            args.push(C4Arg::Named {
                key: key.to_string(),
                value,
            });
        }
        if let Err(err) = db.update_el_style(&args) {
            issues.push(c4_parse_issue(err, style.span));
        }
    }

    issues.sort_by_key(|issue| issue.recovery_span.start);
    control.checkpoint()?;
    Ok(C4ParseOutcome { db, issues })
}

fn strip_keyword_boundary<'a>(rest: &'a str, keyword: &str) -> Option<&'a str> {
    let after = rest.strip_prefix(keyword)?;
    match after.chars().next() {
        None | Some(' ' | '\t' | '\r') => Some(after),
        Some('%') if after.starts_with("%%") => Some(after),
        Some(_) => None,
    }
}

fn parse_element_line(
    scanner: &mut LineScanner<'_>,
    open: &[usize],
    elements: &mut Vec<BetaElement>,
    root_elements: &mut Vec<usize>,
    #[cfg(feature = "editor-facts")] observe: &mut Option<&mut Observer<'_>>,
) -> C4Result<Option<usize>> {
    let Some((kind_word, kind_span)) = scanner.read_word() else {
        return Err(C4Diagnostic::detected_exact(
            "expected an element kind inside c4-beta body",
            SourceSpan::new(scanner.abs(scanner.pos), scanner.abs(scanner.pos)),
        ));
    };
    let Some(kind) = BetaElementKind::parse(kind_word) else {
        return Err(C4Diagnostic::detected_exact(
            format!(
                "expected an element kind or `}}`, got `{kind_word}`; a body holds elements only"
            ),
            kind_span,
        ));
    };
    let (id, id_span) = scanner.read_id("an element id")?;
    let (name, name_span) = scanner.read_quoted("a quoted element name")?;
    let mut description = None;
    let mut technology = None;
    if matches!(scanner.peek_char(), Some('"' | '\'')) {
        let (desc, _) = scanner.read_quoted("a quoted description")?;
        description = Some(desc);
        if matches!(scanner.peek_char(), Some('"' | '\'')) {
            let (tech, _) = scanner.read_quoted("a quoted technology")?;
            technology = Some(tech);
        }
    }
    let mut instances = None;
    let saved = scanner.pos;
    if let Some((word, _)) = scanner.read_word() {
        if word == "instances" {
            let (value, _) = scanner.read_quoted("a quoted instances count after `instances`")?;
            instances = Some(value);
        } else {
            scanner.pos = saved;
        }
    }
    let tags = scanner.read_tags()?;
    let mut has_body = false;
    let mut opens_block = false;
    if scanner.peek_char() == Some('{') {
        scanner.pos += 1;
        has_body = true;
        if scanner.peek_char() == Some('}') {
            scanner.pos += 1;
            scanner.expect_eol("put each statement on its own line")?;
        } else {
            scanner.expect_eol("start the body on the next line")?;
            if open.len() >= MAX_DIAGRAM_NESTING_DEPTH {
                return Err(C4Diagnostic::detected_exact(
                    format!("c4-beta nesting depth exceeds maximum of {MAX_DIAGRAM_NESTING_DEPTH}"),
                    id_span,
                ));
            }
            opens_block = true;
        }
    } else {
        scanner.expect_eol("put each statement on its own line")?;
    }

    #[cfg(feature = "editor-facts")]
    if let Some(obs) = observe.as_deref_mut() {
        obs(C4Observation::Entity {
            text: id,
            span: id_span,
            detail: kind.detail(),
            occurrence: C4EntityOccurrence::Definition,
        });
        obs(C4Observation::Payload {
            text: &name,
            span: name_span,
            detail: "c4 label",
            argument_name: None,
        });
    }
    #[cfg(not(feature = "editor-facts"))]
    let _ = name_span;

    let idx = elements.len();
    elements.push(BetaElement {
        kind,
        id: id.to_string(),
        id_span,
        name,
        description,
        technology,
        instances,
        tags,
        has_body,
        children: Vec::new(),
    });
    if let Some(&parent_idx) = open.last() {
        elements[parent_idx].children.push(idx);
    } else {
        root_elements.push(idx);
    }
    Ok(opens_block.then_some(idx))
}

fn parse_relation_line(
    scanner: &mut LineScanner<'_>,
    has_step: bool,
    line_span: SourceSpan,
    #[cfg(feature = "editor-facts")] observe: &mut Option<&mut Observer<'_>>,
) -> C4Result<BetaRelation> {
    if has_step {
        let _ = scanner.read_word();
        if scanner.peek_char() != Some(':') {
            return Err(C4Diagnostic::detected_exact(
                "expected `:` after step number",
                line_span,
            ));
        }
        scanner.pos += 1;
    }
    let (left, left_span) = scanner.read_id("a source element id")?;
    let Some((arrow, _)) = scanner.consume_arrow() else {
        return Err(C4Diagnostic::detected_exact(
            "expected a relation arrow such as `-->`, `<--`, `<-->`, or `---`",
            line_span,
        ));
    };
    let (right, right_span) = scanner.read_id("a target element id")?;
    let mut description = None;
    let mut technology = None;
    if scanner.peek_char() == Some(':') {
        scanner.pos += 1;
        let (desc, _) = scanner.read_quoted("a quoted relation label after `:`")?;
        description = Some(desc);
        if matches!(scanner.peek_char(), Some('"' | '\'')) {
            let (tech, _) = scanner.read_quoted("a quoted relation technology")?;
            technology = Some(tech);
        }
    }
    let tags = scanner.read_tags()?;
    scanner.expect_eol("put each statement on its own line")?;

    let ((from, from_span), (to, to_span)) = match arrow {
        BetaArrow::Left => ((right, right_span), (left, left_span)),
        BetaArrow::Right | BetaArrow::Both | BetaArrow::Undirected => {
            ((left, left_span), (right, right_span))
        }
    };
    #[cfg(feature = "editor-facts")]
    if let Some(obs) = observe.as_deref_mut() {
        obs(C4Observation::Entity {
            text: from,
            span: from_span,
            detail: "c4 relation source",
            occurrence: C4EntityOccurrence::Reference,
        });
        obs(C4Observation::Entity {
            text: to,
            span: to_span,
            detail: "c4 relation target",
            occurrence: C4EntityOccurrence::Reference,
        });
    }
    Ok(BetaRelation {
        from: from.to_string(),
        from_span,
        to: to.to_string(),
        to_span,
        bidirectional: arrow == BetaArrow::Both,
        description,
        technology,
        tags,
        span: line_span,
    })
}

fn parse_style_line(
    scanner: &mut LineScanner<'_>,
    line_span: SourceSpan,
) -> C4Result<Option<BetaStyle>> {
    let (target, _) = scanner.read_id("a style target id")?;
    let mut entries = Vec::new();
    loop {
        let (key, _) = scanner.read_id("a style key")?;
        if scanner.peek_char() != Some(':') {
            return Err(C4Diagnostic::detected_exact(
                "expected `:` in style entry `key:value`",
                line_span,
            ));
        }
        scanner.pos += 1;
        let Some(value) = scanner.read_style_value() else {
            // Upstream drops style lines with unreadable values as warnings, not parse errors.
            return Ok(None);
        };
        match key {
            "fill" if is_valid_css_color(&value) => entries.push(("bgColor", value)),
            "stroke" if is_valid_css_color(&value) => entries.push(("borderColor", value)),
            "color" if is_valid_css_color(&value) => entries.push(("fontColor", value)),
            "shape" if value == "cylinder" => entries.push(("shape", value)),
            _ => {}
        }
        if scanner.peek_char() == Some(',') {
            scanner.pos += 1;
        } else {
            break;
        }
    }
    scanner.expect_eol("put each statement on its own line")?;
    Ok(Some(BetaStyle {
        target: target.to_string(),
        entries,
        span: line_span,
    }))
}

fn insert_beta_element(
    db: &mut C4Db,
    elem: &BetaElement,
    parent_scope: Option<&str>,
) -> C4Result<Option<String>> {
    let has_ext = elem
        .tags
        .iter()
        .any(|tag| tag.eq_ignore_ascii_case("external"));
    let has_db = elem.tags.iter().any(|tag| {
        tag.eq_ignore_ascii_case("database")
            || tag.eq_ignore_ascii_case("db")
            || tag.eq_ignore_ascii_case("cylinder")
    });
    let has_queue = elem
        .tags
        .iter()
        .any(|tag| tag.eq_ignore_ascii_case("queue"));
    let tags_arg = (!elem.tags.is_empty()).then(|| C4Arg::Named {
        key: "tags".to_string(),
        value: elem.tags.join(","),
    });

    let is_boundary = elem.has_body
        || matches!(
            elem.kind,
            BetaElementKind::Group | BetaElementKind::DeploymentNode
        );
    if is_boundary {
        match elem.kind {
            BetaElementKind::SoftwareSystem | BetaElementKind::Group | BetaElementKind::Person => {
                let ty = match elem.kind {
                    BetaElementKind::SoftwareSystem => "SYSTEM",
                    BetaElementKind::Group => "group",
                    BetaElementKind::Person => "person",
                    _ => unreachable!(),
                };
                let mut args = vec![
                    C4Arg::Text(elem.id.clone()),
                    C4Arg::Text(elem.name.clone()),
                    C4Arg::Text(ty.to_string()),
                ];
                if let Some(tags) = tags_arg {
                    args.push(tags);
                }
                return db
                    .add_person_or_system_boundary(&args, parent_scope)
                    .map(Some);
            }
            BetaElementKind::Container | BetaElementKind::Component => {
                let ty = if elem.kind == BetaElementKind::Container {
                    "CONTAINER"
                } else {
                    "COMPONENT"
                };
                let mut args = vec![
                    C4Arg::Text(elem.id.clone()),
                    C4Arg::Text(elem.name.clone()),
                    C4Arg::Text(ty.to_string()),
                ];
                if let Some(tags) = tags_arg {
                    args.push(tags);
                }
                return db.add_container_boundary(&args, parent_scope).map(Some);
            }
            BetaElementKind::DeploymentNode | BetaElementKind::InfrastructureNode => {
                let ty = match (elem.technology.as_deref(), elem.instances.as_deref()) {
                    (Some(tech), Some(inst)) if !tech.is_empty() && !inst.is_empty() => {
                        format!("{tech} (x{inst})")
                    }
                    (Some(tech), _) if !tech.is_empty() => tech.to_string(),
                    (_, Some(inst)) if !inst.is_empty() => format!("x{inst}"),
                    _ => {
                        if elem.kind == BetaElementKind::InfrastructureNode {
                            "infrastructure".to_string()
                        } else {
                            "node".to_string()
                        }
                    }
                };
                let mut args = vec![
                    C4Arg::Text(elem.id.clone()),
                    C4Arg::Text(elem.name.clone()),
                    C4Arg::Text(ty),
                    C4Arg::Text(elem.description.clone().unwrap_or_default()),
                ];
                if let Some(tags) = tags_arg {
                    args.push(C4Arg::Text(String::new()));
                    args.push(tags);
                }
                return db
                    .add_deployment_node("node", &args, parent_scope)
                    .map(Some);
            }
        }
    }

    match elem.kind {
        BetaElementKind::Person => {
            let shape = if has_ext { "external_person" } else { "person" };
            let mut args = vec![
                C4Arg::Text(elem.id.clone()),
                C4Arg::Text(elem.name.clone()),
                C4Arg::Text(elem.description.clone().unwrap_or_default()),
            ];
            if let Some(tags) = tags_arg {
                args.push(tags);
            }
            db.add_person_or_system(shape, &args, parent_scope)?;
        }
        BetaElementKind::SoftwareSystem => {
            let shape = match (has_ext, has_db, has_queue) {
                (false, true, _) => "system_db",
                (false, false, true) => "system_queue",
                (false, false, false) => "system",
                (true, true, _) => "external_system_db",
                (true, false, true) => "external_system_queue",
                (true, false, false) => "external_system",
            };
            let mut args = vec![
                C4Arg::Text(elem.id.clone()),
                C4Arg::Text(elem.name.clone()),
                C4Arg::Text(elem.description.clone().unwrap_or_default()),
            ];
            if let Some(tags) = tags_arg {
                args.push(tags);
            }
            db.add_person_or_system(shape, &args, parent_scope)?;
        }
        BetaElementKind::Container | BetaElementKind::InfrastructureNode => {
            let shape = match (has_ext, has_db, has_queue) {
                (false, true, _) => "container_db",
                (false, false, true) => "container_queue",
                (false, false, false) => "container",
                (true, true, _) => "external_container_db",
                (true, false, true) => "external_container_queue",
                (true, false, false) => "external_container",
            };
            let mut args = vec![
                C4Arg::Text(elem.id.clone()),
                C4Arg::Text(elem.name.clone()),
                C4Arg::Text(elem.technology.clone().unwrap_or_default()),
                C4Arg::Text(elem.description.clone().unwrap_or_default()),
            ];
            if let Some(tags) = tags_arg {
                args.push(tags);
            }
            db.add_container(shape, &args, parent_scope)?;
        }
        BetaElementKind::Component => {
            let shape = match (has_ext, has_db, has_queue) {
                (false, true, _) => "component_db",
                (false, false, true) => "component_queue",
                (false, false, false) => "component",
                (true, true, _) => "external_component_db",
                (true, false, true) => "external_component_queue",
                (true, false, false) => "external_component",
            };
            let mut args = vec![
                C4Arg::Text(elem.id.clone()),
                C4Arg::Text(elem.name.clone()),
                C4Arg::Text(elem.technology.clone().unwrap_or_default()),
                C4Arg::Text(elem.description.clone().unwrap_or_default()),
            ];
            if let Some(tags) = tags_arg {
                args.push(tags);
            }
            db.add_component(shape, &args, parent_scope)?;
        }
        BetaElementKind::Group | BetaElementKind::DeploymentNode => unreachable!(),
    }
    Ok(None)
}
