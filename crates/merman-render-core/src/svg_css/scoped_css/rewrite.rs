use super::PostprocessWork;
use crate::mermaid_style::css_token_has_explicit_end;
use crate::svg_output::{SvgOutput, XmlTextOutput};
use crate::{Error, Result};
use cssparser::{
    AtRuleParser, BasicParseErrorKind, CowRcStr, Delimiter, ParseError, ParseErrorKind, Parser,
    ParserState, QualifiedRuleParser, SourcePosition, StyleSheetParser, Token,
};
use merman_model::OperationPhase;
use std::fmt::{self, Write as _};
use std::ops::Range;

const SCOPED_CSS_CHECKPOINT_BATCH: usize = 64;
const SCOPED_CSS_NESTING_HARD_LIMIT: u8 = 64;
const SCOPED_CSS_CHECKPOINT_BYTES: usize = 2_048;

#[cfg(test)]
pub(super) fn projected_css_bytes(
    css: &str,
    scope: Option<&str>,
    execution: PostprocessWork<'_>,
) -> Result<usize> {
    serialize_css(css, scope, None, 0, usize::MAX, execution)
}

#[cfg(test)]
pub(super) fn materialize_css(
    css: &str,
    scope: Option<&str>,
    output: &mut String,
    execution: PostprocessWork<'_>,
) -> Result<()> {
    serialize_css(css, scope, Some(output), 0, usize::MAX, execution).map(|_| ())
}

pub(super) fn materialize_css_budgeted(
    css: &str,
    scope: Option<&str>,
    output: &mut String,
    fixed_svg_bytes: usize,
    max_svg_bytes: usize,
    execution: PostprocessWork<'_>,
) -> Result<usize> {
    serialize_css(
        css,
        scope,
        Some(output),
        fixed_svg_bytes,
        max_svg_bytes,
        execution,
    )
}

fn serialize_css(
    css: &str,
    scope: Option<&str>,
    output: Option<&mut String>,
    fixed_svg_bytes: usize,
    max_svg_bytes: usize,
    execution: PostprocessWork<'_>,
) -> Result<usize> {
    let mut sink = CssTextSink {
        output,
        execution,
        fixed_svg_bytes,
        max_svg_bytes,
        bytes: Some(0),
        exceeded_budget: false,
        scanned_bytes: 0,
        terminal: None,
    };
    let result = write_scoped_css(css, scope, &mut XmlTextOutput::new(&mut sink), execution);
    if let Some(error) = sink.terminal {
        return Err(error);
    }
    result?;
    sink.bytes
        .ok_or_else(|| execution.svg_byte_count_overflow())
}

/// Streams XML-escaped CSS directly into `output` within `max_svg_bytes` in a single pass.
/// Once the budget is exceeded, writes stop immediately while exact byte counting continues so
/// callers still receive deterministic syntax validation and exact `MaxSvgBytes` actual counts.
struct CssTextSink<'work, 'output> {
    output: Option<&'output mut String>,
    execution: PostprocessWork<'work>,
    fixed_svg_bytes: usize,
    max_svg_bytes: usize,
    bytes: Option<usize>,
    exceeded_budget: bool,
    scanned_bytes: usize,
    terminal: Option<Error>,
}

impl fmt::Write for CssTextSink<'_, '_> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        self.bytes = self.bytes.and_then(|bytes| bytes.checked_add(value.len()));
        if self.terminal.is_some() || self.exceeded_budget {
            return Ok(());
        }
        let within_budget = self
            .bytes
            .and_then(|bytes| self.fixed_svg_bytes.checked_add(bytes))
            .is_some_and(|total| total <= self.max_svg_bytes);
        if !within_budget {
            self.exceeded_budget = true;
            return Ok(());
        }
        if let Some(output) = &mut self.output {
            let needed = output.len().saturating_add(value.len());
            if needed > output.capacity() {
                let target =
                    needed.max(output.capacity().saturating_mul(2).min(self.max_svg_bytes));
                if let Err(error) = output.try_reserve_exact(target - output.len()) {
                    self.terminal = Some(Error::svg_postprocess(
                        "scoped-css",
                        format!("failed to allocate scoped SVG: {error}"),
                    ));
                    return Ok(());
                }
            }
            output.push_str(value);
        }
        Ok(())
    }
}

impl SvgOutput for CssTextSink<'_, '_> {
    fn push_str(&mut self, value: &str) {
        let _ = self.write_str(value);
    }

    fn push(&mut self, value: char) {
        let _ = self.write_char(value);
    }

    fn len(&self) -> usize {
        self.output
            .as_deref()
            .map_or_else(|| self.bytes.unwrap_or(usize::MAX), String::len)
    }

    fn as_str(&self) -> &str {
        self.output.as_deref().map_or("", String::as_str)
    }

    fn replace_range(&mut self, _range: Range<usize>, _replacement: &str) -> Result<()> {
        Err(Error::svg_postprocess(
            "scoped-css",
            "scoped CSS serialization only appends",
        ))
    }

    fn checkpoint(&mut self) -> Result<()> {
        match &self.terminal {
            Some(error) => Err(clone_sink_error(error)),
            None => Ok(()),
        }
    }

    fn observe_scanned_work(&mut self, bytes: usize) -> Result<()> {
        self.checkpoint()?;
        self.scanned_bytes += bytes;
        if self.scanned_bytes >= SCOPED_CSS_CHECKPOINT_BYTES {
            self.scanned_bytes = 0;
            if let Err(error) = self.execution.0.checkpoint(OperationPhase::Postprocess) {
                let err: Error = error.into();
                self.terminal = Some(clone_sink_error(&err));
                return Err(err);
            }
        }
        Ok(())
    }
}

fn clone_sink_error(error: &Error) -> Error {
    match error {
        Error::Cancelled(cancelled) => Error::Cancelled(*cancelled),
        Error::ResourceLimitExceeded(limit) => Error::ResourceLimitExceeded(limit.clone()),
        Error::SvgPostprocess { pass, message } => {
            Error::svg_postprocess(pass.clone(), message.clone())
        }
        other => Error::svg_postprocess("scoped-css", other.to_string()),
    }
}

struct ScopedCssCadence<'a> {
    execution: PostprocessWork<'a>,
    iterations: usize,
}

impl<'a> ScopedCssCadence<'a> {
    const fn new(execution: PostprocessWork<'a>) -> Self {
        Self {
            execution,
            iterations: 0,
        }
    }

    fn checkpoint(&self) -> Result<()> {
        self.execution.checkpoint()
    }

    fn tick(&mut self) -> Result<()> {
        if self.iterations.is_multiple_of(SCOPED_CSS_CHECKPOINT_BATCH) {
            self.checkpoint()?;
        }
        self.iterations = self.iterations.wrapping_add(1);
        Ok(())
    }

    fn step(&mut self) -> std::result::Result<(), ParseError<Error>> {
        self.tick().map_err(ParseError::custom)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CssComponents {
    Values,
    Selector,
    Declarations,
}

fn consume_css_components<'i>(
    input: &mut Parser<'i>,
    source: &'i str,
    expected_close: Option<u8>,
    components: CssComponents,
    depth: u8,
    cadence: &mut ScopedCssCadence<'_>,
) -> std::result::Result<(), ParseError<Error>> {
    let selector_list = components == CssComponents::Selector && expected_close.is_none();
    let mut declaration_start = true;
    let mut has_selector_compound = false;
    let mut follows_combinator = false;
    loop {
        cadence.step()?;
        let token_start = input.position();
        let token = match input.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                if let Some(expected_close) = expected_close
                    && source
                        .as_bytes()
                        .get(input.position().byte_index())
                        .copied()
                        != Some(expected_close)
                {
                    return Err(ParseError::custom(Error::svg_postprocess(
                        "scoped-css",
                        "invalid scoped CSS: unclosed block or function",
                    )));
                }
                if selector_list && (!has_selector_compound || follows_combinator) {
                    return Err(invalid_scoped_css(
                        "empty selector or missing selector after combinator",
                    ));
                }
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };

        if !css_token_has_explicit_end(&token, input.slice_from(token_start)) {
            return Err(invalid_scoped_css("unclosed token or unfinished escape"));
        }
        if token.is_parse_error()
            || (components == CssComponents::Selector
                && matches!(
                    token,
                    Token::Semicolon
                        | Token::AtKeyword(_)
                        | Token::CurlyBracketBlock
                        | Token::CDO
                        | Token::CDC
                ))
            || (selector_list && matches!(token, Token::ParenthesisBlock))
        {
            return Err(invalid_scoped_css("invalid token"));
        }
        if components == CssComponents::Selector
            && matches!(token, Token::Delim('&'))
            && source
                .as_bytes()
                .get(input.position().byte_index())
                .is_some_and(|&next| {
                    next.is_ascii_alphanumeric() || matches!(next, b'-' | b'_' | b'\\' | 0x80..)
                })
        {
            // Expanding the anchor must keep the root ID in a separate token.
            return Err(invalid_scoped_css(
                "identifier immediately after the root anchor",
            ));
        }
        if components == CssComponents::Declarations
            && (matches!(token, Token::CurlyBracketBlock)
                || (declaration_start && matches!(token, Token::AtKeyword(_))))
        {
            return Err(invalid_scoped_css("nested rule in a declaration list"));
        }
        if declaration_start
            && matches!(&token, Token::AtKeyword(name) if name.eq_ignore_ascii_case("scope"))
        {
            return Err(invalid_scoped_css("unsupported @scope rule"));
        }
        match token {
            Token::WhiteSpace(_) | Token::Comment(_) => continue,
            Token::Semicolon | Token::CurlyBracketBlock => declaration_start = true,
            _ => declaration_start = false,
        }

        if selector_list {
            match token {
                Token::Comma => {
                    if !has_selector_compound || follows_combinator {
                        return Err(invalid_scoped_css(
                            "empty selector or missing selector after combinator",
                        ));
                    }
                    has_selector_compound = false;
                }
                Token::Delim('|') => {
                    // A column relationship does not establish ancestry in the SVG tree.
                    return Err(invalid_scoped_css(
                        "unsupported column or namespace selector",
                    ));
                }
                Token::Delim(combinator @ ('+' | '~' | '>')) => {
                    if follows_combinator || (!has_selector_compound && combinator != '>') {
                        return Err(invalid_scoped_css(
                            "invalid leading or repeated selector combinator",
                        ));
                    }
                    follows_combinator = true;
                }
                _ => {
                    has_selector_compound = true;
                    follows_combinator = false;
                }
            }
        }

        let expected_close = match token {
            Token::Function(_) | Token::ParenthesisBlock => Some(b')'),
            Token::SquareBracketBlock => Some(b']'),
            Token::CurlyBracketBlock => Some(b'}'),
            _ => None,
        };
        if let Some(expected_close) = expected_close {
            let nested_depth = descend_scoped_css(depth)?;
            let nested_components = if components == CssComponents::Selector {
                CssComponents::Selector
            } else {
                CssComponents::Values
            };
            input.parse_nested_block(|nested| {
                consume_css_components(
                    nested,
                    source,
                    Some(expected_close),
                    nested_components,
                    nested_depth,
                    cadence,
                )
            })?;
        }
    }
}

fn invalid_scoped_css(message: &str) -> ParseError<Error> {
    ParseError::custom(Error::svg_postprocess(
        "scoped-css",
        format!("invalid scoped CSS: {message}"),
    ))
}

fn descend_scoped_css(depth: u8) -> std::result::Result<u8, ParseError<Error>> {
    depth
        .checked_add(1)
        .filter(|depth| *depth <= SCOPED_CSS_NESTING_HARD_LIMIT)
        .ok_or_else(|| {
            ParseError::custom(Error::svg_postprocess(
                "scoped-css",
                format!(
                    "scoped CSS nesting exceeds the hard limit of {SCOPED_CSS_NESTING_HARD_LIMIT}"
                ),
            ))
        })
}

fn write_scoped_css<W: fmt::Write>(
    css: &str,
    scope: Option<&str>,
    output: &mut W,
    execution: PostprocessWork<'_>,
) -> Result<()> {
    let mut input = Parser::new(css);
    let mut cadence = ScopedCssCadence::new(execution);
    write_scoped_rule_list(&mut input, css, scope, output, 0, &mut cadence)
        .map_err(map_scoped_css_parse_error)?;
    cadence.checkpoint()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopedAtRuleKind {
    Forbidden,
    Group,
    Keyframes,
    Unsupported,
}

struct ScopedAtRulePrelude<'i> {
    name: CowRcStr<'i>,
    end: SourcePosition,
    kind: ScopedAtRuleKind,
}

struct ScopedCssRuleParser<'scope, 'source, 'output, 'cadence, 'execution, W> {
    source: &'source str,
    scope: Option<&'scope str>,
    output: &'output mut W,
    depth: u8,
    cadence: &'cadence mut ScopedCssCadence<'execution>,
}

impl<'i, 'execution, W: fmt::Write> AtRuleParser<'i>
    for ScopedCssRuleParser<'_, 'i, '_, '_, 'execution, W>
{
    type Prelude = ScopedAtRulePrelude<'i>;
    type AtRule = Option<SourcePosition>;
    type Error = Error;

    fn parse_prelude(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::Prelude, ParseError<Self::Error>> {
        if name.eq_ignore_ascii_case("scope") {
            return Err(invalid_scoped_css("unsupported @scope rule"));
        }
        consume_css_components(
            input,
            self.source,
            None,
            CssComponents::Values,
            self.depth,
            self.cadence,
        )?;
        let kind = if ["keyframes", "-webkit-keyframes"]
            .iter()
            .any(|keyword| name.eq_ignore_ascii_case(keyword))
        {
            ScopedAtRuleKind::Keyframes
        } else if ["media", "supports", "layer", "container", "starting-style"]
            .iter()
            .any(|keyword| name.eq_ignore_ascii_case(keyword))
            || (self.scope.is_none() && name.eq_ignore_ascii_case("document"))
        {
            ScopedAtRuleKind::Group
        } else if ["import", "namespace", "charset"]
            .iter()
            .any(|keyword| name.eq_ignore_ascii_case(keyword))
        {
            ScopedAtRuleKind::Forbidden
        } else {
            ScopedAtRuleKind::Unsupported
        };
        Ok(ScopedAtRulePrelude {
            name,
            end: input.position(),
            kind,
        })
    }

    fn rule_without_block(
        &mut self,
        prelude: Self::Prelude,
        start: &ParserState,
    ) -> std::result::Result<Self::AtRule, ()> {
        match prelude.kind {
            ScopedAtRuleKind::Forbidden => {
                return Ok(
                    (self.scope.is_none() && prelude.name.eq_ignore_ascii_case("import"))
                        .then(|| start.position()),
                );
            }
            ScopedAtRuleKind::Group if prelude.name.eq_ignore_ascii_case("layer") => {}
            _ => return Err(()),
        }
        if self.source.as_bytes().get(prelude.end.byte_index()) != Some(&b';') {
            return Err(());
        }
        if self.scope.is_some() {
            let header = &self.source[start.position().byte_index()..prelude.end.byte_index()];
            write!(self.output, "{header};").map_err(|_| ())?;
        }
        Ok(None)
    }

    fn parse_block(
        &mut self,
        prelude: Self::Prelude,
        start: &ParserState,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::AtRule, ParseError<Self::Error>> {
        let Some(scope) = self.scope else {
            let depth = descend_scoped_css(self.depth)?;
            if prelude.kind == ScopedAtRuleKind::Group {
                write_scoped_rule_list(input, self.source, None, self.output, depth, self.cadence)?;
            } else {
                consume_css_components(
                    input,
                    self.source,
                    None,
                    CssComponents::Values,
                    depth,
                    self.cadence,
                )?;
            }
            require_source_close(input, self.source, b'}')?;
            return Ok(prelude
                .name
                .eq_ignore_ascii_case("import")
                .then(|| start.position()));
        };
        // Retain the original at-keyword spelling, including CSS escapes.
        let header = &self.source[start.position().byte_index()..prelude.end.byte_index()];
        match prelude.kind {
            ScopedAtRuleKind::Forbidden | ScopedAtRuleKind::Unsupported => {
                consume_css_components(
                    input,
                    self.source,
                    None,
                    CssComponents::Values,
                    self.depth,
                    self.cadence,
                )?;
                require_source_close(input, self.source, b'}')?;
            }
            ScopedAtRuleKind::Keyframes => {
                write_css(self.output, header)?;
                write_css(self.output, "{")?;
                let body_start = input.position();
                consume_css_components(
                    input,
                    self.source,
                    None,
                    CssComponents::Values,
                    self.depth,
                    self.cadence,
                )?;
                write_css(self.output, input.slice_from(body_start))?;
                require_source_close(input, self.source, b'}')?;
                write_css(self.output, "}")?;
            }
            ScopedAtRuleKind::Group => {
                write_css(self.output, header)?;
                write_css(self.output, "{")?;
                let nested_depth = descend_scoped_css(self.depth)?;
                write_scoped_rule_list(
                    input,
                    self.source,
                    Some(scope),
                    self.output,
                    nested_depth,
                    self.cadence,
                )?;
                require_source_close(input, self.source, b'}')?;
                write_css(self.output, "}")?;
            }
        }
        Ok(None)
    }
}

impl<'i, 'execution, W: fmt::Write> QualifiedRuleParser<'i>
    for ScopedCssRuleParser<'_, 'i, '_, '_, 'execution, W>
{
    type Prelude = &'i str;
    type QualifiedRule = Option<SourcePosition>;
    type Error = Error;

    fn parse_prelude(
        &mut self,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::Prelude, ParseError<Self::Error>> {
        let start = input.position();
        consume_css_components(
            input,
            self.source,
            None,
            CssComponents::Selector,
            self.depth,
            self.cadence,
        )?;
        Ok(input.slice_from(start))
    }

    fn parse_block(
        &mut self,
        selector: Self::Prelude,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::QualifiedRule, ParseError<Self::Error>> {
        let body_start = input.position();
        let depth = if self.scope.is_none() {
            descend_scoped_css(self.depth)?
        } else {
            self.depth
        };
        consume_css_components(
            input,
            self.source,
            None,
            CssComponents::Declarations,
            depth,
            self.cadence,
        )?;
        require_source_close(input, self.source, b'}')?;
        if let Some(scope) = self.scope {
            let body = input.slice_from(body_start);
            write_selector_list(selector, body, scope, self.output, self.depth, self.cadence)
                .map_err(ParseError::custom)?;
            write_css(self.output, " {")?;
            write_css(self.output, body)?;
            write_css(self.output, "}")?;
        }
        Ok(None)
    }
}

fn write_scoped_rule_list<'i, W: fmt::Write>(
    input: &mut Parser<'i>,
    source: &'i str,
    scope: Option<&str>,
    output: &mut W,
    depth: u8,
    cadence: &mut ScopedCssCadence<'_>,
) -> std::result::Result<(), ParseError<Error>> {
    cadence.step()?;
    if depth >= SCOPED_CSS_NESTING_HARD_LIMIT {
        return Err(ParseError::custom(Error::svg_postprocess(
            "scoped-css",
            format!(
                "scoped CSS rule nesting exceeds the hard limit of {SCOPED_CSS_NESTING_HARD_LIMIT}"
            ),
        )));
    }
    let mut parser = ScopedCssRuleParser {
        source,
        scope,
        output,
        depth,
        cadence,
    };
    // The outer unscoped list copies the source, except for imports. Recursion into
    // its groups validates their contents without emitting a second copy.
    let retain_unscoped = scope.is_none() && depth == 0;
    let mut retained_start = input.position();
    let mut rules = StyleSheetParser::new(input, &mut parser);
    loop {
        // The stylesheet iterator skips comments between rules, including EOF recovery.
        let has_rule = loop {
            rules.parser.cadence.step()?;
            let start = rules.input.state();
            let token = match rules.input.next_including_whitespace_and_comments() {
                Ok(token) => token.clone(),
                Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => break false,
                Err(error) => return Err(error.into()),
            };
            match token {
                Token::WhiteSpace(_) | Token::CDO | Token::CDC => {}
                Token::Comment(_) => {
                    if !css_token_has_explicit_end(&token, rules.input.slice_from(start.position()))
                    {
                        return Err(invalid_scoped_css("unclosed comment"));
                    }
                }
                Token::AtKeyword(name) if name.eq_ignore_ascii_case("charset") => {
                    let statement = rules.input.parse_until_before(
                        Delimiter::Semicolon | Delimiter::CurlyBracketBlock,
                        |prelude| {
                            consume_css_components(
                                prelude,
                                source,
                                None,
                                CssComponents::Values,
                                depth,
                                rules.parser.cadence,
                            )
                        },
                    );
                    statement?;
                    rules.input.expect_semicolon()?;
                }
                _ => {
                    rules.input.reset(&start);
                    break true;
                }
            }
        };
        if !has_rule {
            break;
        }
        let Some(rule) = rules.next() else { break };
        if let Some(import_start) = rule.map_err(|(error, _, _)| error)?
            && retain_unscoped
        {
            write_css(
                rules.parser.output,
                rules.input.slice(retained_start..import_start),
            )?;
            retained_start = rules.input.position();
        }
    }
    if retain_unscoped {
        write_css(rules.parser.output, rules.input.slice_from(retained_start))?;
    }
    Ok(())
}

fn require_source_close<'i>(
    input: &Parser<'i>,
    source: &'i str,
    expected_close: u8,
) -> std::result::Result<(), ParseError<Error>> {
    if source
        .as_bytes()
        .get(input.position().byte_index())
        .copied()
        == Some(expected_close)
    {
        Ok(())
    } else {
        Err(ParseError::custom(Error::svg_postprocess(
            "scoped-css",
            "invalid scoped CSS: unclosed rule block",
        )))
    }
}

fn write_selector_list<W: fmt::Write>(
    selector: &str,
    body: &str,
    scope: &str,
    output: &mut W,
    depth: u8,
    cadence: &mut ScopedCssCadence<'_>,
) -> Result<()> {
    let mut safe_root_declarations = None;
    let mut input = Parser::new(selector);
    let mut part = 0..0;
    loop {
        cadence.step().map_err(map_scoped_css_parse_error)?;
        let token = match input.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                write_selector_part(
                    &selector[part],
                    body,
                    scope,
                    &mut safe_root_declarations,
                    output,
                    depth,
                    cadence,
                )?;
                return Ok(());
            }
            Err(error) => return Err(map_scoped_css_parse_error(error.into())),
        };
        let token_end = input.position().byte_index();
        match token {
            Token::WhiteSpace(_) => {
                if part.is_empty() {
                    part = token_end..token_end;
                }
                continue;
            }
            Token::Comma => {
                write_selector_part(
                    &selector[part],
                    body,
                    scope,
                    &mut safe_root_declarations,
                    output,
                    depth,
                    cadence,
                )?;
                output.write_str(", ").map_err(scoped_css_write_error)?;
                part = token_end..token_end;
                continue;
            }
            Token::Function(_) | Token::ParenthesisBlock => {
                let nested_depth = descend_scoped_css(depth).map_err(map_scoped_css_parse_error)?;
                input
                    .parse_nested_block(|nested| {
                        consume_css_components(
                            nested,
                            selector,
                            Some(b')'),
                            CssComponents::Selector,
                            nested_depth,
                            cadence,
                        )
                    })
                    .map_err(map_scoped_css_parse_error)?;
            }
            Token::SquareBracketBlock => {
                let nested_depth = descend_scoped_css(depth).map_err(map_scoped_css_parse_error)?;
                input
                    .parse_nested_block(|nested| {
                        consume_css_components(
                            nested,
                            selector,
                            Some(b']'),
                            CssComponents::Selector,
                            nested_depth,
                            cadence,
                        )
                    })
                    .map_err(map_scoped_css_parse_error)?;
            }
            _ => {}
        }
        // Whitespace inside an escape belongs to the token, including at the end of a selector.
        part.end = input.position().byte_index();
    }
}

fn write_selector_part<W: fmt::Write>(
    selector: &str,
    body: &str,
    scope: &str,
    safe_root_declarations: &mut Option<bool>,
    output: &mut W,
    depth: u8,
    cadence: &mut ScopedCssCadence<'_>,
) -> Result<()> {
    if matches!(selector, ":root" | "svg") {
        output.write_str(scope).map_err(scoped_css_write_error)?;
        return Ok(());
    }

    let root_suffix = match safe_root_selector_suffix(selector, ":root", cadence)? {
        Some(suffix) => Some(suffix),
        None => safe_root_selector_suffix(selector, "svg", cadence)?,
    };
    if let Some(suffix) = root_suffix {
        output.write_str(scope).map_err(scoped_css_write_error)?;
        return write_expanded_selector(suffix, scope, output, depth, cadence);
    }

    let safe_root_declarations = if selector == "&" || selector == scope {
        match *safe_root_declarations {
            Some(safe) => safe,
            None => {
                let safe = has_only_safe_root_declarations(body, depth, cadence)?;
                *safe_root_declarations = Some(safe);
                safe
            }
        }
    } else {
        false
    };
    if !selector_is_already_namespaced(selector, scope, safe_root_declarations, depth, cadence)? {
        output.write_str(scope).map_err(scoped_css_write_error)?;
        output.write_char(' ').map_err(scoped_css_write_error)?;
    }
    write_expanded_selector(selector, scope, output, depth, cadence)
}

fn selector_is_already_namespaced(
    selector: &str,
    scope: &str,
    safe_root_declarations: bool,
    depth: u8,
    cadence: &mut ScopedCssCadence<'_>,
) -> Result<bool> {
    if selector == "&" || selector == scope {
        return Ok(safe_root_declarations);
    }
    let mut input = Parser::new(selector);
    cadence.step().map_err(map_scoped_css_parse_error)?;
    let suffix = match input.next() {
        Ok(Token::IDHash(selector_id)) => {
            let mut root = Parser::new(scope);
            if !matches!(root.next(), Ok(Token::IDHash(root_id)) if root_id == selector_id) {
                return Ok(false);
            }
            &selector[input.position().byte_index()..]
        }
        Ok(Token::Delim('&')) => &selector[input.position().byte_index()..],
        _ => return Ok(false),
    };
    if suffix.is_empty() {
        return Ok(safe_root_declarations);
    }
    if suffix_is_descendant(suffix, depth, cadence)? {
        return Ok(true);
    }
    is_safe_root_suffix(suffix, cadence)
}

fn suffix_is_descendant(
    suffix: &str,
    depth: u8,
    cadence: &mut ScopedCssCadence<'_>,
) -> Result<bool> {
    let mut input = Parser::new(suffix);
    let mut whitespace = false;
    loop {
        cadence.tick()?;
        let close = match input.next_including_whitespace_and_comments() {
            Ok(Token::WhiteSpace(_)) => {
                whitespace = true;
                continue;
            }
            Ok(Token::Comment(_)) => continue,
            Ok(Token::Delim('>')) => return Ok(true),
            Ok(Token::Delim('+' | '~' | '|')) | Err(_) => return Ok(false),
            Ok(_) if whitespace => return Ok(true),
            Ok(Token::Function(_) | Token::ParenthesisBlock) => b')',
            Ok(Token::SquareBracketBlock) => b']',
            Ok(_) => continue,
        };
        input
            .parse_nested_block(|nested| {
                consume_css_components(
                    nested,
                    suffix,
                    Some(close),
                    CssComponents::Selector,
                    descend_scoped_css(depth)?,
                    cadence,
                )
            })
            .map_err(map_scoped_css_parse_error)?;
    }
}

fn safe_root_selector_suffix<'a>(
    selector: &'a str,
    root: &str,
    cadence: &mut ScopedCssCadence<'_>,
) -> Result<Option<&'a str>> {
    let Some(suffix) = selector.strip_prefix(root) else {
        return Ok(None);
    };
    if !is_safe_root_suffix(suffix, cadence)? {
        return Ok(None);
    }
    Ok(Some(suffix))
}

fn is_safe_root_suffix(suffix: &str, cadence: &mut ScopedCssCadence<'_>) -> Result<bool> {
    cadence.tick()?;
    if suffix.is_empty() {
        return Ok(true);
    }
    if !suffix.starts_with('[') {
        return Ok(false);
    }

    let Some(rest) = consume_attribute_qualifiers(suffix, cadence)? else {
        return Ok(false);
    };
    if rest.is_empty() || rest.starts_with('>') {
        return Ok(true);
    }
    if rest.chars().next().is_some_and(is_css_whitespace) {
        return Ok(!starts_with_sibling_or_comment(
            rest.trim_start_matches(is_css_whitespace),
        ));
    }
    Ok(false)
}

fn starts_with_sibling_or_comment(selector: &str) -> bool {
    selector.starts_with('+')
        || selector.starts_with('~')
        || selector.starts_with("||")
        || selector.starts_with('/')
}

fn consume_attribute_qualifiers<'a>(
    mut selector: &'a str,
    cadence: &mut ScopedCssCadence<'_>,
) -> Result<Option<&'a str>> {
    while selector.starts_with('[') {
        let mut quote = None;
        let mut escaped = false;
        let mut end = None;
        let mut chars = selector.char_indices().skip(1).peekable();
        while let Some((index, character)) = chars.next() {
            cadence.tick()?;
            if escaped {
                escaped = false;
                continue;
            }
            if character == '\\' {
                escaped = true;
                continue;
            }
            if let Some(open_quote) = quote {
                if character == open_quote {
                    quote = None;
                }
                continue;
            }
            if matches!(character, '\'' | '"') {
                quote = Some(character);
            } else if character == '/' && chars.peek().is_some_and(|(_, next)| *next == '*') {
                return Ok(None);
            } else if character == ']' {
                end = Some(index + character.len_utf8());
                break;
            }
        }
        let Some(end) = end else {
            return Ok(None);
        };
        selector = &selector[end..];
    }
    Ok(Some(selector))
}

fn is_css_whitespace(character: char) -> bool {
    matches!(character, ' ' | '\n' | '\r' | '\t' | '\u{000C}')
}

fn write_expanded_selector<W: fmt::Write>(
    selector: &str,
    scope: &str,
    output: &mut W,
    depth: u8,
    cadence: &mut ScopedCssCadence<'_>,
) -> Result<()> {
    let mut input = Parser::new(selector);
    write_expanded_selector_parser(&mut input, scope, output, depth, cadence)
        .map_err(map_scoped_css_parse_error)
}

fn write_expanded_selector_parser<'i, W: fmt::Write>(
    input: &mut Parser<'i>,
    scope: &str,
    output: &mut W,
    depth: u8,
    cadence: &mut ScopedCssCadence<'_>,
) -> std::result::Result<(), ParseError<Error>> {
    loop {
        cadence.step()?;
        let token_start = input.position();
        let token = match input.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let token_end = input.position();
        match token {
            Token::Delim('&') => write_css(output, scope)?,
            Token::Function(_) | Token::ParenthesisBlock => {
                write_css(output, input.slice(token_start..token_end))?;
                let nested_depth = descend_scoped_css(depth)?;
                input.parse_nested_block(|nested| {
                    write_expanded_selector_parser(nested, scope, output, nested_depth, cadence)
                })?;
                write_css(output, ")")?;
            }
            Token::SquareBracketBlock => {
                write_css(output, input.slice(token_start..token_end))?;
                let nested_depth = descend_scoped_css(depth)?;
                input.parse_nested_block(|nested| {
                    write_expanded_selector_parser(nested, scope, output, nested_depth, cadence)
                })?;
                write_css(output, "]")?;
            }
            _ => write_css(output, input.slice(token_start..token_end))?,
        }
    }
}

fn has_only_safe_root_declarations(
    body: &str,
    depth: u8,
    cadence: &mut ScopedCssCadence<'_>,
) -> Result<bool> {
    let mut parser = Parser::new(body);
    while !parser.is_exhausted() {
        cadence.step().map_err(map_scoped_css_parse_error)?;
        if parser
            .try_parse(|declaration| declaration.expect_semicolon())
            .is_ok()
        {
            continue;
        }
        let allowed = parser.parse_until_after(Delimiter::Semicolon, |declaration| {
            cadence.step()?;
            let property = declaration.expect_ident_cloned()?;
            declaration.expect_colon()?;
            consume_css_components(
                declaration,
                body,
                None,
                CssComponents::Values,
                depth,
                cadence,
            )?;
            Ok(matches!(
                property.as_ref(),
                "font-family" | "font-size" | "fill"
            ))
        });
        match allowed {
            Ok(true) => {}
            Ok(false) => return Ok(false),
            Err(error) => return Err(map_scoped_css_parse_error(error)),
        }
    }
    Ok(true)
}

fn write_css(
    output: &mut impl fmt::Write,
    value: &str,
) -> std::result::Result<(), ParseError<Error>> {
    output
        .write_str(value)
        .map_err(|error| ParseError::custom(scoped_css_write_error(error)))
}

fn map_scoped_css_parse_error(error: ParseError<Error>) -> Error {
    match error.kind {
        ParseErrorKind::Custom(error) => error,
        ParseErrorKind::Basic(error) => {
            Error::svg_postprocess("scoped-css", format!("invalid scoped CSS: {error}"))
        }
    }
}

fn scoped_css_write_error(error: fmt::Error) -> Error {
    Error::svg_postprocess("scoped-css", format!("failed to write scoped CSS: {error}"))
}
