use cssparser::{
    AtRuleParser, BasicParseErrorKind, CowRcStr, Delimiter, ParseError, ParseErrorKind, Parser,
    ParserState, QualifiedRuleParser, StyleSheetParser, ToCss, Token,
};
use std::borrow::Cow;
use std::fmt;

use super::attr::is_unsafe_render_resource_url_value;
use crate::mermaid_style::{css_token_has_explicit_end, parse_closed_css_block};
use crate::resources::OperationWorkMeter;
use crate::svg_css::id_suffix::{
    IdSuffixIndex, collect_tag_ids, lower_id_suffix_selectors, lower_selector_list,
};
use crate::svg_css::postprocess::PostprocessWork;
use crate::svg_scan::{
    SvgTagScanner, checkpoint_loop, decode_xml_style_text_with_checkpoints, find_with_checkpoints,
    start_tag_name,
};
#[cfg(feature = "svg-validation")]
use crate::svg_validation::{CssReferenceScope, SvgResourceClosureBuilder};

const CSS_NESTING_HARD_LIMIT: u8 = 64;

#[derive(Debug, PartialEq)]
pub(super) enum NativeFontSizeValue {
    Unchanged,
    Invalid,
    Normalized(String),
}

/// usvg omits some CSS length units and scales absolute keywords by the parent size.
/// Resolve context-free CSS sizes using the same parser and baseline as text measurement.
/// Presentation attributes reject declaration-only priority and trailing semicolons.
pub(super) fn prepare_native_font_size_value(
    value: &str,
    presentation_attribute: bool,
) -> NativeFontSizeValue {
    use NativeFontSizeValue::{Invalid, Normalized, Unchanged};
    let declaration = format!("font-size:{value}");
    let Some(parsed) = crate::mermaid_style::parse_style_declaration(&declaration) else {
        return Unchanged;
    };
    if presentation_attribute && parsed.value() != value.trim() {
        return Unchanged;
    }
    let mut keyword = Parser::new(parsed.value());
    let single_ident = keyword.expect_ident().is_ok() && keyword.is_exhausted();
    // Ignored literals must not replace an earlier valid size in usvg's CSS cascade.
    if parsed.font_size_is_negative_literal()
        || (single_ident && crate::mermaid_style::css_font_size_value_override(value).is_none())
    {
        return Invalid;
    }
    let size = if parsed.font_size_is_literal_zero() {
        0.0
    } else if let Some(size) = parsed.analysis().context_free_font_size_px() {
        size
    } else {
        return Unchanged;
    };
    let size = if size == 0.0 { 0.0 } else { size };
    let canonical = if parsed.important() {
        format!("{size}px!important")
    } else {
        format!("{size}px")
    };
    if value == canonical {
        Unchanged
    } else {
        Normalized(canonical)
    }
}

#[derive(Clone, Copy)]
pub(super) enum NativeFontSizeDeclaration {
    Other,
    Known(bool),
    Barrier,
}

pub(super) fn native_font_size_declaration(
    property: &str,
    value: &str,
) -> NativeFontSizeDeclaration {
    use NativeFontSizeDeclaration::{Barrier, Known, Other};
    if property.eq_ignore_ascii_case("font") || property.eq_ignore_ascii_case("all") {
        return Barrier;
    }
    if !property.eq_ignore_ascii_case("font-size") {
        return Other;
    }
    match crate::mermaid_style::css_font_size_value_override(value) {
        Some(value)
            if value.ownership() == crate::mermaid_style::CssFontSizeOwnership::Unverified =>
        {
            Barrier
        }
        Some(value) => Known(value.important()),
        None => Other,
    }
}

/// usvg keeps the first repeated inline property. Retain the actual CSS font-size winner
/// before handing it a normalized size; declarations for other properties stay in order.
pub(super) fn join_with_native_font_size_winner<'a>(
    declarations: impl Iterator<Item = (&'a str, NativeFontSizeDeclaration)> + Clone,
    separator: &str,
) -> String {
    let mut winner: Option<(usize, bool)> = None;
    for (index, (_, priority)) in declarations.clone().enumerate() {
        match priority {
            NativeFontSizeDeclaration::Barrier => {
                winner = None;
                break;
            }
            NativeFontSizeDeclaration::Known(important)
                if winner.is_none_or(|(_, previous)| important || !previous) =>
            {
                winner = Some((index, important));
            }
            _ => {}
        }
    }
    let retained = declarations
        .enumerate()
        .filter_map(|(index, (text, priority))| {
            let shadowed = matches!(priority, NativeFontSizeDeclaration::Known(_))
                && winner.is_some_and(|(winner, _)| winner != index);
            (!shadowed).then_some(text)
        });
    let (count, bytes) = retained.clone().fold((0usize, 0), |(count, bytes), text| {
        (count + 1, bytes + text.len())
    });
    let mut output = String::with_capacity(bytes + count.saturating_sub(1) * separator.len());
    for (index, text) in retained.enumerate() {
        if index != 0 {
            output.push_str(separator);
        }
        output.push_str(text);
    }
    output
}

/// Single-pass `<style>` element rewriter combining resvg CSS sanitization and ID suffix
/// selector lowering in one XML scan (plus a lazy ID scan only when `$=` emerges after decoding
/// XML entities, comments, or CDATA), one CSS parse per stylesheet, and one output buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyleElementRewriter {
    sanitize_resvg_css: bool,
    lower_id_suffix_selectors: bool,
}

impl StyleElementRewriter {
    pub const fn resvg_safe() -> Self {
        Self {
            sanitize_resvg_css: true,
            lower_id_suffix_selectors: true,
        }
    }

    pub const fn sanitize_only() -> Self {
        Self {
            sanitize_resvg_css: true,
            lower_id_suffix_selectors: false,
        }
    }

    pub const fn lower_id_suffixes_only() -> Self {
        Self {
            sanitize_resvg_css: false,
            lower_id_suffix_selectors: true,
        }
    }

    pub fn rewrite<'a>(
        self,
        svg: Cow<'a, str>,
        work_meter: &OperationWorkMeter,
    ) -> crate::Result<Cow<'a, str>> {
        let execution = PostprocessWork(work_meter);
        execution.preflight_svg_byte_count(svg.len())?;
        execution.checkpoint()?;
        if !self.sanitize_resvg_css {
            if !self.lower_id_suffix_selectors {
                return Ok(svg);
            }
            return lower_id_suffix_selectors(svg, work_meter);
        }

        let mut checkpoint = || execution.checkpoint();
        let need_id_suffix = self.lower_id_suffix_selectors
            && find_with_checkpoints(&svg, "$=", &mut checkpoint)?.is_some();

        let mut scanner = SvgTagScanner::new(&svg);
        let mut ids = Vec::new();
        let mut styles = Vec::new();
        while let Some(tag) = scanner.next_with_checkpoints(&mut checkpoint)? {
            if need_id_suffix && start_tag_name(tag.raw()).is_some() {
                collect_tag_ids(tag.raw(), &mut ids, &mut checkpoint)?;
            }
            if tag.is_self_closing()
                || !start_tag_name(tag.raw())
                    .and_then(|name| name.rsplit(':').next())
                    .is_some_and(|name| name.eq_ignore_ascii_case("style"))
            {
                continue;
            }
            let Some(close) = scanner.matching_end_with_checkpoints(tag, &mut checkpoint)? else {
                break;
            };
            styles.push((tag.end(), close.start(), close.end()));
        }
        if styles.is_empty() {
            execution.checkpoint()?;
            return Ok(svg);
        }
        let mut id_index = if need_id_suffix {
            Some(IdSuffixIndex::new(ids, execution)?)
        } else {
            None
        };

        let mut out = String::with_capacity(svg.len());
        let mut cursor = 0usize;
        for (content_start, close_start, close_end) in styles {
            execution.preflight_svg_byte_count(out.len().saturating_add(content_start - cursor))?;
            out.push_str(&svg[cursor..content_start]);
            if let Some(logical_css) = decode_xml_style_text_with_checkpoints(
                &svg[content_start..close_start],
                &mut checkpoint,
            )? {
                let logical_css = normalize_stylesheet_line_endings(&logical_css, &mut checkpoint)?;
                if self.lower_id_suffix_selectors
                    && id_index.is_none()
                    && find_with_checkpoints(&logical_css, "$=", &mut checkpoint)?.is_some()
                {
                    let mut id_scanner = SvgTagScanner::new(&svg);
                    let mut ids = Vec::new();
                    while let Some(tag) = id_scanner.next_with_checkpoints(&mut checkpoint)? {
                        if start_tag_name(tag.raw()).is_some() {
                            collect_tag_ids(tag.raw(), &mut ids, &mut checkpoint)?;
                        }
                    }
                    id_index = Some(IdSuffixIndex::new(ids, execution)?);
                }
                let lowerer = id_index
                    .as_ref()
                    .map(|ids| IdSuffixLowerer { ids, execution });
                let sanitized =
                    sanitize_css_with_lowerer(&logical_css, lowerer, out.len(), execution)?;
                append_xml_escaped_style_text(
                    &mut out,
                    &sanitized,
                    close_end - close_start,
                    &mut checkpoint,
                    &mut |bytes| execution.preflight_svg_byte_count(bytes),
                )?;
            }
            execution
                .preflight_svg_byte_count(out.len().saturating_add(close_end - close_start))?;
            out.push_str(&svg[close_start..close_end]);
            cursor = close_end;
        }
        execution.preflight_svg_byte_count(out.len().saturating_add(svg.len() - cursor))?;
        out.push_str(&svg[cursor..]);
        execution.checkpoint()?;
        Ok(Cow::Owned(out))
    }
}

fn sanitize_css_with_lowerer(
    css: &str,
    lowerer: Option<IdSuffixLowerer<'_, '_>>,
    emitted_svg_bytes: usize,
    execution: PostprocessWork<'_>,
) -> crate::Result<String> {
    execution.checkpoint()?;
    let mut checkpoint_error = None;
    let (result, terminal_error) = {
        let mut probe = || match execution.checkpoint() {
            Ok(()) => true,
            Err(error) => {
                checkpoint_error = Some(error);
                false
            }
        };
        let mut control = CssParseControl::new(&mut probe);
        let rewritten = process_stylesheet_with_control_and_lowerer(
            css,
            CssProcessingMode::Sanitize,
            lowerer,
            Some((execution, emitted_svg_bytes)),
            &mut control,
        );
        (rewritten, control.terminal_error.take())
    };
    if let Some(error) = terminal_error {
        return Err(error);
    }
    if let Some(error) = checkpoint_error {
        return Err(error);
    }
    execution.checkpoint()?;
    Ok(result.unwrap_or_default())
}

fn append_xml_escaped_style_text<E>(
    out: &mut String,
    sanitized: &str,
    close_len: usize,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    admit: &mut impl FnMut(usize) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    let mut error = None;
    let mut check_dyn = || match checkpoint() {
        Ok(()) => true,
        Err(err) => {
            error = Some(err);
            false
        }
    };
    let mut admit_error = None;
    let mut admit_dyn = |bytes| match admit(bytes) {
        Ok(()) => true,
        Err(err) => {
            admit_error = Some(err);
            false
        }
    };
    if append_xml_escaped_style_text_dyn(out, sanitized, close_len, &mut check_dyn, &mut admit_dyn)
    {
        Ok(())
    } else if let Some(err) = error.or(admit_error) {
        Err(err)
    } else {
        Ok(())
    }
}

fn append_xml_escaped_style_text_dyn(
    out: &mut String,
    sanitized: &str,
    close_len: usize,
    checkpoint: &mut dyn FnMut() -> bool,
    admit: &mut dyn FnMut(usize) -> bool,
) -> bool {
    let mut encoded_len = 0usize;
    for (index, character) in sanitized.chars().enumerate() {
        if index.is_multiple_of(64) && !checkpoint() {
            return false;
        }
        if !crate::xml::is_xml_1_0_char(character) {
            continue;
        }
        encoded_len = encoded_len.saturating_add(match character {
            '&' => 5,
            '<' | '>' => 4,
            _ => character.len_utf8(),
        });
    }
    if !admit(
        out.len()
            .saturating_add(encoded_len)
            .saturating_add(close_len),
    ) {
        return false;
    }
    for (index, character) in sanitized.chars().enumerate() {
        if index.is_multiple_of(64) && !checkpoint() {
            return false;
        }
        if !crate::xml::is_xml_1_0_char(character) {
            continue;
        }
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(character),
        }
    }
    true
}

pub fn sanitize_style_elements<'a, E>(
    svg: Cow<'a, str>,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    admit: &mut impl FnMut(usize) -> std::result::Result<(), E>,
) -> std::result::Result<Cow<'a, str>, E> {
    let mut check_error = None;
    let mut admit_error = None;
    let mut check_dyn = || match checkpoint() {
        Ok(()) => true,
        Err(err) => {
            check_error = Some(err);
            false
        }
    };
    let mut admit_dyn = |bytes| match admit(bytes) {
        Ok(()) => true,
        Err(err) => {
            admit_error = Some(err);
            false
        }
    };
    match sanitize_style_elements_dyn(svg, &mut check_dyn, &mut admit_dyn) {
        Some(rewritten) => Ok(rewritten),
        None => Err(check_error
            .or(admit_error)
            .expect("aborted style sanitization records an error")),
    }
}

fn bool_checkpoint<'a>(
    checkpoint: &'a mut dyn FnMut() -> bool,
) -> impl FnMut() -> std::result::Result<(), ()> + 'a {
    move || if checkpoint() { Ok(()) } else { Err(()) }
}

fn sanitize_style_elements_dyn<'a>(
    svg: Cow<'a, str>,
    checkpoint: &mut dyn FnMut() -> bool,
    admit: &mut dyn FnMut(usize) -> bool,
) -> Option<Cow<'a, str>> {
    if !checkpoint() {
        return None;
    }
    let mut output = None;
    let mut scanner = SvgTagScanner::new(&svg);
    let mut cursor = 0;
    loop {
        let Some(open) = scanner
            .next_with_checkpoints(&mut bool_checkpoint(checkpoint))
            .ok()?
        else {
            break;
        };
        if open.is_self_closing()
            || !start_tag_name(open.raw())
                .and_then(|name| name.rsplit(':').next())
                .is_some_and(|name| name.eq_ignore_ascii_case("style"))
        {
            continue;
        }
        let Some(close) = scanner
            .matching_end_with_checkpoints(open, &mut bool_checkpoint(checkpoint))
            .ok()?
        else {
            break;
        };
        let content_start = open.end();
        let close_end = close.end();
        let out = output.get_or_insert_with(|| String::with_capacity(svg.len()));
        if !admit(out.len().saturating_add(content_start - cursor)) {
            return None;
        }
        out.push_str(&svg[cursor..content_start]);
        let decoded = decode_xml_style_text_with_checkpoints(
            &svg[content_start..close.start()],
            &mut bool_checkpoint(checkpoint),
        )
        .ok()?;
        if let Some(logical_css) = decoded {
            let logical_css =
                normalize_stylesheet_line_endings(&logical_css, &mut bool_checkpoint(checkpoint))
                    .ok()?;
            let sanitized =
                sanitize_css_with_checkpoints(&logical_css, &mut bool_checkpoint(checkpoint))
                    .ok()?;
            if !append_xml_escaped_style_text_dyn(
                out,
                &sanitized,
                close_end - close.start(),
                checkpoint,
                admit,
            ) {
                return None;
            }
        }
        if !admit(out.len().saturating_add(close_end - close.start())) {
            return None;
        }
        out.push_str(&svg[close.start()..close_end]);
        cursor = close_end;
    }
    let Some(mut out) = output else {
        if !checkpoint() {
            return None;
        }
        return Some(svg);
    };
    if !admit(out.len().saturating_add(svg.len() - cursor)) {
        return None;
    }
    out.push_str(&svg[cursor..]);
    if !checkpoint() {
        return None;
    }
    Some(Cow::Owned(out))
}

#[cfg(test)]
fn sanitize_style_elements_with_checkpoints<E>(
    svg: &str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<String, E> {
    sanitize_style_elements(Cow::Borrowed(svg), checkpoint, &mut |_| Ok(())).map(Cow::into_owned)
}

fn normalize_stylesheet_line_endings<'a, E>(
    css: &'a str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<Cow<'a, str>, E> {
    let mut error = None;
    let mut check_dyn = || match checkpoint() {
        Ok(()) => true,
        Err(err) => {
            error = Some(err);
            false
        }
    };
    match normalize_stylesheet_line_endings_dyn(css, &mut check_dyn) {
        Some(normalized) => Ok(normalized),
        None => Err(error.expect("aborted line-ending normalization records an error")),
    }
}

fn normalize_stylesheet_line_endings_dyn<'a>(
    css: &'a str,
    checkpoint: &mut dyn FnMut() -> bool,
) -> Option<Cow<'a, str>> {
    let mut normalized = None;
    let mut retained_start = 0;
    for (index, byte) in css.bytes().enumerate() {
        if index.is_multiple_of(64) && !checkpoint() {
            return None;
        }
        if byte != b'\r' {
            continue;
        }

        let output = normalized.get_or_insert_with(|| String::with_capacity(css.len()));
        output.push_str(&css[retained_start..index]);
        output.push('\n');
        retained_start = index + 1;
        if css.as_bytes().get(retained_start) == Some(&b'\n') {
            retained_start += 1;
        }
    }
    if !checkpoint() {
        return None;
    }

    let Some(mut normalized) = normalized else {
        return Some(Cow::Borrowed(css));
    };
    normalized.push_str(&css[retained_start..]);
    Some(Cow::Owned(normalized))
}

#[cfg(test)]
pub(crate) fn sanitize_css(css: &str) -> String {
    process_stylesheet(css, CssProcessingMode::Sanitize).unwrap_or_default()
}

pub(super) fn sanitize_css_with_checkpoints<E>(
    css: &str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<String, E> {
    Ok(run_with_css_control(checkpoint, None, |control| {
        process_stylesheet_with_control(css, CssProcessingMode::Sanitize, control)
    })?
    .unwrap_or_default())
}

#[cfg(test)]
pub(super) fn sanitize_css_value(value: &str) -> Option<String> {
    let mut parser = Parser::new(value);
    let mut probe = || true;
    let mut control = CssParseControl::new(&mut probe);
    rewrite_component_values(
        &mut parser,
        CssProcessingMode::Sanitize,
        CssNestingDepth::default(),
        &mut control,
    )
    .ok()
}

pub(super) fn sanitize_css_value_into_with_checkpoints<E>(
    value: &str,
    output: &mut String,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<bool, E> {
    sanitize_css_value_with_checkpoints(value, output, true, checkpoint)
}

pub(super) fn css_value_passes_sanitizer_with_checkpoints<E>(
    value: &str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<bool, E> {
    sanitize_css_value_with_checkpoints(value, &mut String::new(), false, checkpoint)
}

fn sanitize_css_value_with_checkpoints<E>(
    value: &str,
    output: &mut String,
    emit: bool,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<bool, E> {
    Ok(run_with_css_control(checkpoint, None, |control| {
        let mut parser = Parser::new(value);
        process_component_values(
            &mut parser,
            CssProcessingMode::Sanitize,
            CssNestingDepth::default(),
            control,
            output,
            emit,
        )
    })?
    .is_ok())
}

#[cfg(test)]
pub fn validate_resvg_css_stylesheet(css: &str) -> std::result::Result<(), String> {
    process_stylesheet(css, CssProcessingMode::Validate).map(|_| ())
}

pub fn validate_resvg_css_stylesheet_with_checkpoints<E>(
    css: &str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<(), CssValidationError<E>> {
    validate_css_with_checkpoints(css, checkpoint, None, validate_stylesheet)
}

#[cfg(test)]
pub fn validate_resvg_css_declaration_list(css: &str) -> std::result::Result<(), String> {
    let mut probe = || true;
    let mut control = CssParseControl::new(&mut probe);
    validate_declarations(css, &mut control)
}

pub fn validate_resvg_css_declaration_list_with_checkpoints<E>(
    css: &str,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<(), CssValidationError<E>> {
    validate_css_with_checkpoints(css, checkpoint, None, validate_declarations)
}

#[cfg(feature = "svg-validation")]
impl SvgResourceClosureBuilder {
    pub(crate) fn validate_css_urls<E>(
        &mut self,
        css: &str,
        scope: CssReferenceScope,
        checkpoint: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<bool, CssValidationError<E>> {
        let validate = match scope {
            CssReferenceScope::Concrete => validate_declarations,
            CssReferenceScope::ConditionalStylesheet => validate_stylesheet,
        };
        let mut saw_fragment = false;
        let mut observe_url = |url: &str| {
            saw_fragment |= self.observe_decoded_css_url(url, scope);
        };
        validate_css_with_checkpoints(css, checkpoint, Some(&mut observe_url), validate)?;
        Ok(saw_fragment)
    }
}

fn validate_stylesheet(css: &str, control: &mut CssParseControl<'_>) -> Result<(), String> {
    process_stylesheet_with_control(css, CssProcessingMode::Validate, control).map(|_| ())
}

fn validate_declarations(css: &str, control: &mut CssParseControl<'_>) -> Result<(), String> {
    let mut parser = Parser::new(css);
    rewrite_declaration_list(
        &mut parser,
        CssProcessingMode::Validate,
        CssNestingDepth::default(),
        control,
        false,
    )
    .map(|_| ())
    .map_err(format_parse_error)
}

fn validate_css_with_checkpoints<E>(
    css: &str,
    checkpoint: &mut impl FnMut() -> Result<(), E>,
    observe_url: Option<&mut dyn FnMut(&str)>,
    validate: fn(&str, &mut CssParseControl<'_>) -> Result<(), String>,
) -> Result<(), CssValidationError<E>> {
    run_with_css_control(checkpoint, observe_url, |control| validate(css, control))
        .map_err(CssValidationError::Checkpoint)?
        .map_err(CssValidationError::Invalid)
}

pub enum CssValidationError<E> {
    Invalid(String),
    Checkpoint(E),
}

fn run_with_css_control<T, I, E>(
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    mut observe_url: Option<&mut dyn FnMut(&str)>,
    run: impl FnOnce(&mut CssParseControl<'_>) -> std::result::Result<T, I>,
) -> std::result::Result<std::result::Result<T, I>, E> {
    checkpoint()?;
    let mut checkpoint_error = None;
    let result = {
        let mut probe = || match checkpoint() {
            Ok(()) => true,
            Err(error) => {
                checkpoint_error = Some(error);
                false
            }
        };
        let mut control = CssParseControl::new(&mut probe);
        if let Some(observe_url) = &mut observe_url {
            control.observe_url = Some(observe_url);
        }
        run(&mut control)
    };
    if let Some(error) = checkpoint_error {
        return Err(error);
    }
    checkpoint()?;
    Ok(result)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CssProcessingMode {
    Sanitize,
    Validate,
}

struct CssParseControl<'a> {
    checkpoint: &'a mut dyn FnMut() -> bool,
    observe_url: Option<&'a mut dyn FnMut(&str)>,
    iterations: usize,
    cancelled: bool,
    terminal_error: Option<crate::Error>,
}

impl<'a> CssParseControl<'a> {
    fn new(checkpoint: &'a mut dyn FnMut() -> bool) -> Self {
        Self {
            checkpoint,
            observe_url: None,
            iterations: 0,
            cancelled: false,
            terminal_error: None,
        }
    }

    fn observe_url(&mut self, url: &str) {
        if let Some(observe) = &mut self.observe_url {
            observe(url);
        }
    }

    fn abort_with_error(&mut self, error: crate::Error) {
        self.cancelled = true;
        self.terminal_error = Some(error);
    }

    fn step(&mut self) -> std::result::Result<(), ParseError<CssViolation>> {
        self.observe().map_err(ParseError::custom)
    }

    fn observe(&mut self) -> std::result::Result<(), CssViolation> {
        if self.cancelled {
            return Err(CssViolation::Cancelled);
        }

        self.iterations = self.iterations.saturating_add(1);
        let checkpoint_result = checkpoint_loop(self.iterations, &mut || {
            if (self.checkpoint)() { Ok(()) } else { Err(()) }
        });
        if checkpoint_result.is_err() {
            self.cancelled = true;
            return Err(CssViolation::Cancelled);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CssNestingDepth(u8);

impl CssNestingDepth {
    fn descend(self) -> std::result::Result<Self, ParseError<CssViolation>> {
        if self.0 >= CSS_NESTING_HARD_LIMIT {
            return Err(ParseError::custom(CssViolation::NestingLimit));
        }
        Ok(Self(self.0 + 1))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CssViolation {
    Animation,
    BadToken,
    Cancelled,
    CssVariable,
    Degrees,
    EmptyDeclaration,
    ExternalBinding,
    ExternalResourceFunction(String),
    MarkerReference,
    NestedRule,
    NestingLimit,
    RootSelector,
    UnclosedBlock,
    UnclosedToken,
    UnsafeUrl,
    UnsupportedAtRule(String),
}

impl fmt::Display for CssViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Animation => f.write_str("CSS animation is not part of the resvg-safe contract"),
            Self::BadToken => f.write_str("malformed CSS token"),
            Self::Cancelled => f.write_str("CSS processing was cancelled"),
            Self::CssVariable => f.write_str("CSS var() is not part of the resvg-safe contract"),
            Self::Degrees => {
                f.write_str("CSS angle units are not accepted by the resvg-safe contract")
            }
            Self::EmptyDeclaration => f.write_str("empty CSS declaration"),
            Self::ExternalBinding => {
                f.write_str("CSS -moz-binding is not part of the resvg-safe contract")
            }
            Self::ExternalResourceFunction(name) => {
                write!(f, "CSS {name}() is not part of the resvg-safe contract")
            }
            Self::MarkerReference => {
                f.write_str("CSS marker references are not part of the resvg-safe contract")
            }
            Self::NestedRule => {
                f.write_str("nested CSS rules are not part of the resvg-safe contract")
            }
            Self::NestingLimit => write!(
                f,
                "CSS nesting exceeds the resvg-safe hard limit of {CSS_NESTING_HARD_LIMIT}"
            ),
            Self::RootSelector => {
                f.write_str(":root rules are not part of the resvg-safe contract")
            }
            Self::UnclosedBlock => f.write_str("unclosed CSS block or function"),
            Self::UnclosedToken => f.write_str("unclosed CSS string, comment, or URL"),
            Self::UnsafeUrl => f.write_str("unsafe CSS URL"),
            Self::UnsupportedAtRule(name) => {
                write!(f, "@{name} is not part of the resvg-safe contract")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AtRuleBody {
    Declarations,
    RuleList,
}

#[derive(Debug)]
enum AtRulePrelude {
    Drop,
    Keep {
        name: String,
        prelude: String,
        body: AtRuleBody,
    },
}

#[derive(Clone, Copy)]
struct IdSuffixLowerer<'ids, 'work> {
    ids: &'ids IdSuffixIndex,
    execution: PostprocessWork<'work>,
}

struct ResvgCssRuleParser<'source, 'control, 'checkpoint, 'ids, 'work> {
    source: &'source str,
    mode: CssProcessingMode,
    depth: CssNestingDepth,
    id_suffix_lowerer: Option<IdSuffixLowerer<'ids, 'work>>,
    output_budget: Option<(PostprocessWork<'work>, usize)>,
    control: &'control mut CssParseControl<'checkpoint>,
}

impl ResvgCssRuleParser<'_, '_, '_, '_, '_> {
    fn preflight_additional_bytes(
        &mut self,
        additional: usize,
    ) -> std::result::Result<(), ParseError<CssViolation>> {
        if let Some((execution, emitted)) = self.output_budget
            && let Err(error) =
                execution.preflight_svg_byte_count(emitted.saturating_add(additional))
        {
            self.control.abort_with_error(error);
            return Err(ParseError::custom(CssViolation::Cancelled));
        }
        Ok(())
    }

    fn charge_emitted_bytes(
        &mut self,
        additional: usize,
    ) -> std::result::Result<(), ParseError<CssViolation>> {
        if let Some((execution, emitted)) = &mut self.output_budget {
            let next = emitted.saturating_add(additional);
            if let Err(error) = execution.preflight_svg_byte_count(next) {
                self.control.abort_with_error(error);
                return Err(ParseError::custom(CssViolation::Cancelled));
            }
            *emitted = next;
        }
        Ok(())
    }
}

impl<'i> AtRuleParser<'i> for ResvgCssRuleParser<'i, '_, '_, '_, '_> {
    type Prelude = AtRulePrelude;
    type AtRule = String;
    type Error = CssViolation;

    fn parse_prelude(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::Prelude, ParseError<Self::Error>> {
        let prelude = if self.mode == CssProcessingMode::Validate {
            validate_component_values(input, self.depth, self.control)?;
            String::new()
        } else {
            rewrite_component_values(input, self.mode, self.depth, self.control)?
        };
        let normalized_name = name.to_ascii_lowercase();
        let body = match normalized_name.as_str() {
            "font-face" | "page" => Some(AtRuleBody::Declarations),
            "container" | "document" | "layer" | "media" | "supports" => Some(AtRuleBody::RuleList),
            _ => None,
        };

        let explicitly_removed = matches!(
            normalized_name.as_str(),
            "import" | "keyframes" | "-webkit-keyframes"
        );
        if explicitly_removed || body.is_none() {
            if self.mode == CssProcessingMode::Validate {
                return Err(ParseError::custom(CssViolation::UnsupportedAtRule(
                    normalized_name,
                )));
            }
            return Ok(AtRulePrelude::Drop);
        }

        Ok(AtRulePrelude::Keep {
            name: if self.mode == CssProcessingMode::Sanitize {
                name.to_string()
            } else {
                String::new()
            },
            prelude,
            body: body.expect("checked above"),
        })
    }

    fn rule_without_block(
        &mut self,
        prelude: Self::Prelude,
        _start: &ParserState,
    ) -> std::result::Result<Self::AtRule, ()> {
        match prelude {
            AtRulePrelude::Drop => Ok(String::new()),
            AtRulePrelude::Keep { .. } => Err(()),
        }
    }

    fn parse_block(
        &mut self,
        prelude: Self::Prelude,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::AtRule, ParseError<Self::Error>> {
        let depth = self.depth.descend()?;
        let AtRulePrelude::Keep {
            name,
            prelude,
            body,
        } = prelude
        else {
            consume_component_values(input, depth, self.control)?;
            return Ok(String::new());
        };

        let body = match body {
            AtRuleBody::Declarations => {
                rewrite_declaration_list(input, self.mode, depth, self.control, false)?
            }
            AtRuleBody::RuleList => rewrite_rule_list(
                input,
                self.source,
                self.mode,
                depth,
                None,
                self.output_budget,
                self.control,
            )?,
        };
        if self.mode == CssProcessingMode::Validate {
            require_rule_close(input, self.source)?;
            return Ok(String::new());
        }
        let rule_len = 1usize
            .saturating_add(name.len())
            .saturating_add(prelude.len())
            .saturating_add(body.len())
            .saturating_add(2);
        self.preflight_additional_bytes(rule_len)?;
        Ok(format!("@{name}{prelude}{{{body}}}"))
    }
}

impl<'i> QualifiedRuleParser<'i> for ResvgCssRuleParser<'i, '_, '_, '_, '_> {
    type Prelude = Option<String>;
    type QualifiedRule = String;
    type Error = CssViolation;

    fn parse_prelude(
        &mut self,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::Prelude, ParseError<Self::Error>> {
        if self.mode == CssProcessingMode::Validate {
            let start = input.position();
            validate_component_values(input, self.depth, self.control)?;
            if selector_contains_root(input.slice_from(start), self.depth, self.control)
                .map_err(ParseError::custom)?
            {
                return Err(ParseError::custom(CssViolation::RootSelector));
            }
            return Ok(Some(String::new()));
        }

        let prelude = rewrite_component_values(input, self.mode, self.depth, self.control)?;
        if selector_contains_root(&prelude, self.depth, self.control).map_err(ParseError::custom)? {
            return Ok(None);
        }
        if self.depth.0 == 0
            && prelude.contains("$=")
            && let Some(lowerer) = self.id_suffix_lowerer
        {
            match lower_selector_list(&prelude, lowerer.ids, lowerer.execution) {
                Ok(lowered) => {
                    if lowered.trim().is_empty() {
                        return Ok(None);
                    }
                    self.preflight_additional_bytes(lowered.len())?;
                    return Ok(Some(lowered));
                }
                Err(error) => {
                    self.control.abort_with_error(error);
                    return Err(ParseError::custom(CssViolation::Cancelled));
                }
            }
        }
        Ok(Some(prelude))
    }

    fn parse_block(
        &mut self,
        prelude: Self::Prelude,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::QualifiedRule, ParseError<Self::Error>> {
        let depth = self.depth.descend()?;
        let Some(prelude) = prelude else {
            consume_component_values(input, depth, self.control)?;
            return Ok(String::new());
        };
        // Stop at the first top-level block in this declaration list. A selector and block
        // must never be interpreted as part of a declaration or recovered as a nested rule.
        let declarations = input.parse_until_before(Delimiter::CurlyBracketBlock, |body| {
            rewrite_declaration_list(body, self.mode, depth, self.control, true)
        })?;
        if !input.is_exhausted() {
            return Err(ParseError::custom(CssViolation::NestedRule));
        }
        if self.mode == CssProcessingMode::Validate {
            require_rule_close(input, self.source)?;
            return Ok(String::new());
        }
        let rule_len = prelude
            .len()
            .saturating_add(declarations.len())
            .saturating_add(2);
        self.preflight_additional_bytes(rule_len)?;
        Ok(format!("{prelude}{{{declarations}}}"))
    }
}

#[cfg(test)]
fn process_stylesheet(css: &str, mode: CssProcessingMode) -> std::result::Result<String, String> {
    let mut probe = || true;
    let mut control = CssParseControl::new(&mut probe);
    process_stylesheet_with_control(css, mode, &mut control)
}

fn process_stylesheet_with_control(
    css: &str,
    mode: CssProcessingMode,
    control: &mut CssParseControl<'_>,
) -> std::result::Result<String, String> {
    process_stylesheet_with_control_and_lowerer(css, mode, None, None, control)
}

fn process_stylesheet_with_control_and_lowerer(
    css: &str,
    mode: CssProcessingMode,
    id_suffix_lowerer: Option<IdSuffixLowerer<'_, '_>>,
    output_budget: Option<(PostprocessWork<'_>, usize)>,
    control: &mut CssParseControl<'_>,
) -> std::result::Result<String, String> {
    let mut input = Parser::new(css);
    rewrite_rule_list(
        &mut input,
        css,
        mode,
        CssNestingDepth::default(),
        id_suffix_lowerer,
        output_budget,
        control,
    )
    .map_err(format_parse_error)
}

fn rewrite_rule_list<'i>(
    input: &mut Parser<'i>,
    source: &'i str,
    mode: CssProcessingMode,
    depth: CssNestingDepth,
    id_suffix_lowerer: Option<IdSuffixLowerer<'_, '_>>,
    output_budget: Option<(PostprocessWork<'_>, usize)>,
    control: &mut CssParseControl<'_>,
) -> std::result::Result<String, ParseError<CssViolation>> {
    let mut parser = ResvgCssRuleParser {
        source,
        mode,
        depth,
        id_suffix_lowerer,
        output_budget,
        control,
    };
    let mut output = String::new();

    let mut rules = StyleSheetParser::new(input, &mut parser);
    loop {
        if mode == CssProcessingMode::Validate && !at_resvg_rule(rules.input, rules.parser.control)?
        {
            break;
        }
        let Some(rule) = rules.next() else { break };
        match rule {
            Ok(rule) => {
                rules.parser.charge_emitted_bytes(rule.len())?;
                output.push_str(&rule);
            }
            Err((error, _, _)) if is_cancelled_parse_error(&error) => return Err(error),
            Err((error, _, _)) if mode == CssProcessingMode::Validate => return Err(error),
            Err(_) => {}
        }
    }

    Ok(output)
}

fn at_resvg_rule(
    input: &mut Parser<'_>,
    control: &mut CssParseControl<'_>,
) -> std::result::Result<bool, ParseError<CssViolation>> {
    // StyleSheetParser skips comments and an initial @charset before invoking our rule parser.
    loop {
        control.step()?;
        let start = input.state();
        match input.next_including_whitespace_and_comments().cloned() {
            Ok(Token::WhiteSpace(_) | Token::CDO | Token::CDC) => {}
            Ok(token @ Token::Comment(_)) => {
                if !css_token_has_explicit_end(&token, input.slice_from(start.position())) {
                    return Err(ParseError::custom(CssViolation::UnclosedToken));
                }
            }
            Ok(Token::AtKeyword(name)) if name.eq_ignore_ascii_case("charset") => {
                return Err(ParseError::custom(CssViolation::UnsupportedAtRule(
                    name.to_string(),
                )));
            }
            Ok(_) => {
                input.reset(&start);
                return Ok(true);
            }
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                return Ok(false);
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn require_rule_close(
    input: &Parser<'_>,
    source: &str,
) -> std::result::Result<(), ParseError<CssViolation>> {
    if source.as_bytes().get(input.position().byte_index()) == Some(&b'}') {
        Ok(())
    } else {
        Err(ParseError::custom(CssViolation::UnclosedBlock))
    }
}

#[inline(never)]
fn rewrite_declaration_list(
    input: &mut Parser<'_>,
    mode: CssProcessingMode,
    depth: CssNestingDepth,
    control: &mut CssParseControl<'_>,
    qualified_rule: bool,
) -> std::result::Result<String, ParseError<CssViolation>> {
    let mut output = Vec::new();

    loop {
        control.step()?;
        let declaration_start = input.position();
        if input.is_exhausted() {
            if mode == CssProcessingMode::Validate {
                validate_component_values(input, depth, control)?;
                return Ok(String::new());
            }
            output.push((
                input.slice_from(declaration_start).to_owned(),
                NativeFontSizeDeclaration::Other,
            ));
            return Ok(join_with_native_font_size_winner(
                output
                    .iter()
                    .map(|(text, priority)| (text.as_str(), *priority)),
                "",
            ));
        }

        let declaration = input.parse_until_after(cssparser::Delimiter::Semicolon, |declaration| {
            let prefix_start = declaration.position();
            let property = match declaration.next()? {
                Token::Ident(property) => property.clone(),
                Token::AtKeyword(_) if qualified_rule => {
                    return Err(ParseError::custom(CssViolation::NestedRule));
                }
                _ => return Err(ParseError::unexpected_token()),
            };
            declaration.expect_colon()?;
            let value_start = declaration.position();

            if property.eq_ignore_ascii_case("-moz-binding") {
                return Err(ParseError::custom(CssViolation::ExternalBinding));
            }

            if is_animation_property(&property) {
                consume_component_values(declaration, depth, control)?;
                if mode == CssProcessingMode::Validate {
                    return Err(ParseError::custom(CssViolation::Animation));
                }
                return Ok(None);
            }

            if is_marker_reference_property(&property) {
                consume_component_values(declaration, depth, control)?;
                if mode == CssProcessingMode::Validate {
                    return Err(ParseError::custom(CssViolation::MarkerReference));
                }
                return Ok(None);
            }

            if mode == CssProcessingMode::Validate {
                validate_component_values(declaration, depth, control)?;
                // The only successful rewrite in Validate mode replaces a trailing escape
                // with U+FFFD. Both are non-whitespace, so the source answers this check.
                if declaration.slice_from(value_start).trim().is_empty() {
                    return Err(ParseError::custom(CssViolation::EmptyDeclaration));
                }
                return Ok(None);
            }

            let prefix = declaration.slice(prefix_start..value_start).to_owned();
            let mut value = rewrite_component_values(declaration, mode, depth, control)?;
            if value.trim().is_empty() {
                return Err(ParseError::custom(CssViolation::EmptyDeclaration));
            }
            if property.eq_ignore_ascii_case("font-size") {
                match prepare_native_font_size_value(&value, false) {
                    NativeFontSizeValue::Unchanged => {}
                    NativeFontSizeValue::Invalid => return Ok(None),
                    NativeFontSizeValue::Normalized(normalized) => value = normalized,
                }
            }
            let priority = native_font_size_declaration(&property, &value);
            Ok(Some((prefix, value, priority)))
        });
        match declaration {
            Ok(Some((mut prefix, value, priority))) => {
                prefix.push_str(&value);
                if input
                    .slice_from(declaration_start)
                    .trim_end()
                    .ends_with(';')
                {
                    prefix.push(';');
                }
                output.push((prefix, priority));
            }
            Ok(None) => {}
            Err(error)
                if matches!(
                    error.kind,
                    ParseErrorKind::Custom(CssViolation::Cancelled | CssViolation::NestedRule)
                ) =>
            {
                return Err(error);
            }
            Err(error) if mode == CssProcessingMode::Validate => return Err(error),
            Err(_) => {}
        }
    }
}

fn rewrite_component_values(
    input: &mut Parser<'_>,
    mode: CssProcessingMode,
    depth: CssNestingDepth,
    control: &mut CssParseControl<'_>,
) -> std::result::Result<String, ParseError<CssViolation>> {
    let mut output = String::new();
    process_component_values(input, mode, depth, control, &mut output, true)?;
    Ok(output)
}

fn validate_component_values(
    input: &mut Parser<'_>,
    depth: CssNestingDepth,
    control: &mut CssParseControl<'_>,
) -> std::result::Result<(), ParseError<CssViolation>> {
    process_component_values(
        input,
        CssProcessingMode::Validate,
        depth,
        control,
        &mut String::new(),
        false,
    )
}

#[inline(never)]
fn process_component_values(
    input: &mut Parser<'_>,
    mode: CssProcessingMode,
    depth: CssNestingDepth,
    control: &mut CssParseControl<'_>,
    output: &mut String,
    emit: bool,
) -> std::result::Result<(), ParseError<CssViolation>> {
    loop {
        control.step()?;
        let token_start = input.position();
        let token = match input.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                if emit {
                    output.push_str(input.slice_from(token_start));
                }
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        let token_end = input.position();
        let raw = input.slice(token_start..token_end);
        let explicit_end = css_token_has_explicit_end(&token, raw);
        if !explicit_end
            && (mode == CssProcessingMode::Validate
                || matches!(
                    token,
                    Token::QuotedString(_)
                        | Token::Comment(_)
                        | Token::UnquotedUrl(_)
                        | Token::Delim('\\')
                ))
        {
            return Err(ParseError::custom(CssViolation::UnclosedToken));
        }

        match token {
            Token::Dimension {
                value,
                int_value,
                has_sign,
                unit,
            } if unit.eq_ignore_ascii_case("deg") => {
                if mode == CssProcessingMode::Validate {
                    return Err(ParseError::custom(CssViolation::Degrees));
                }
                if emit {
                    Token::Number {
                        value,
                        int_value,
                        has_sign,
                    }
                    .to_css(output)
                    .expect("writing a CSS number to String cannot fail");
                }
            }
            Token::UnquotedUrl(url) => {
                if is_unsafe_render_resource_url_value(&url) {
                    return Err(ParseError::custom(CssViolation::UnsafeUrl));
                }
                control.observe_url(&url);
                if emit {
                    output.push_str(input.slice(token_start..token_end));
                }
            }
            Token::Function(name) => {
                if matches_external_image_function(&name) {
                    return Err(ParseError::custom(CssViolation::ExternalResourceFunction(
                        name.to_string(),
                    )));
                }
                if mode == CssProcessingMode::Validate && name.eq_ignore_ascii_case("var") {
                    return Err(ParseError::custom(CssViolation::CssVariable));
                }
                let nested_depth = depth.descend()?;
                if emit {
                    output.push_str(input.slice(token_start..token_end));
                }
                parse_closed_css_block(
                    input,
                    |nested| {
                        if name.eq_ignore_ascii_case("url") {
                            process_quoted_url(nested, mode, nested_depth, control, output, emit)
                        } else {
                            process_component_values(
                                nested,
                                mode,
                                nested_depth,
                                control,
                                output,
                                emit,
                            )
                        }
                    },
                    CssViolation::UnclosedBlock,
                )?;
                if emit {
                    output.push(')');
                }
            }
            Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                let nested_depth = depth.descend()?;
                if emit {
                    output.push_str(input.slice(token_start..token_end));
                }
                parse_closed_css_block(
                    input,
                    |nested| {
                        process_component_values(nested, mode, nested_depth, control, output, emit)
                    },
                    CssViolation::UnclosedBlock,
                )?;
                let close = match token {
                    Token::ParenthesisBlock => ')',
                    Token::SquareBracketBlock => ']',
                    Token::CurlyBracketBlock => '}',
                    _ => unreachable!(),
                };
                if emit {
                    output.push(close);
                }
            }
            token if token.is_parse_error() => {
                return Err(ParseError::custom(CssViolation::BadToken));
            }
            _ if !explicit_end => {
                // cssparser decodes an identifier's EOF escape as U+FFFD. Replaying the
                // backslash would instead escape a delimiter appended by the enclosing rule.
                // The decoded suffix distinguishes this from a literal paired backslash;
                // retaining the raw prefix also preserves dimension numeric precision.
                if emit {
                    output.push_str(&raw[..raw.len() - 1]);
                    output.push('\u{FFFD}');
                }
            }
            _ if emit => output.push_str(input.slice(token_start..token_end)),
            _ => {}
        }
    }
}

/// Matches decoded CSS functions outside the passive rendering contract.
pub fn matches_external_image_function(name: &str) -> bool {
    [
        "image-set",
        "-webkit-image-set",
        "image",
        "src",
        "cross-fade",
        "-webkit-cross-fade",
        "element",
        "-moz-element",
        "paint",
        "-webkit-canvas",
        "expression",
    ]
    .iter()
    .any(|forbidden| name.eq_ignore_ascii_case(forbidden))
}

fn process_quoted_url(
    input: &mut Parser<'_>,
    mode: CssProcessingMode,
    depth: CssNestingDepth,
    control: &mut CssParseControl<'_>,
    output: &mut String,
    emit: bool,
) -> std::result::Result<(), ParseError<CssViolation>> {
    control.step()?;
    let url_start = input.position();
    let url = input.expect_string_cloned()?;
    input.expect_exhausted()?;
    if is_unsafe_render_resource_url_value(&url) {
        return Err(ParseError::custom(CssViolation::UnsafeUrl));
    }

    let raw = input.slice_from(url_start);
    let mut raw_parser = Parser::new(raw);
    process_component_values(&mut raw_parser, mode, depth, control, output, emit)?;
    control.observe_url(&url);
    Ok(())
}

fn consume_component_values(
    input: &mut Parser<'_>,
    depth: CssNestingDepth,
    control: &mut CssParseControl<'_>,
) -> std::result::Result<(), ParseError<CssViolation>> {
    loop {
        control.step()?;
        let token = match input.next_including_whitespace() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        if matches!(
            token,
            Token::Function(_)
                | Token::ParenthesisBlock
                | Token::SquareBracketBlock
                | Token::CurlyBracketBlock
        ) {
            let nested_depth = depth.descend()?;
            input.parse_nested_block(|nested| {
                consume_component_values(nested, nested_depth, control)
            })?;
        }
    }
}

fn is_animation_property(property: &str) -> bool {
    property.eq_ignore_ascii_case("animation")
        || property
            .get(.."animation-".len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("animation-"))
}

fn is_marker_reference_property(property: &str) -> bool {
    ["marker", "marker-start", "marker-mid", "marker-end"]
        .iter()
        .any(|name| property.eq_ignore_ascii_case(name))
}

fn selector_contains_root(
    selector: &str,
    depth: CssNestingDepth,
    control: &mut CssParseControl<'_>,
) -> std::result::Result<bool, CssViolation> {
    let mut parser = Parser::new(selector);
    parser_contains_root_selector(&mut parser, depth, control).map_err(|error| match error.kind {
        cssparser::ParseErrorKind::Custom(violation) => violation,
        cssparser::ParseErrorKind::Basic(_) => CssViolation::BadToken,
    })
}

fn parser_contains_root_selector(
    input: &mut Parser<'_>,
    depth: CssNestingDepth,
    control: &mut CssParseControl<'_>,
) -> std::result::Result<bool, ParseError<CssViolation>> {
    let mut after_colon = false;
    loop {
        control.step()?;
        let token = match input.next_including_whitespace() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                return Ok(false);
            }
            Err(error) => return Err(error.into()),
        };
        match token {
            Token::Colon => after_colon = true,
            Token::Ident(name) if after_colon && name.eq_ignore_ascii_case("root") => {
                return Ok(true);
            }
            Token::Function(name) => {
                if after_colon && name.eq_ignore_ascii_case("root") {
                    return Ok(true);
                }
                let nested_depth = depth.descend()?;
                if input.parse_nested_block(|nested| {
                    parser_contains_root_selector(nested, nested_depth, control)
                })? {
                    return Ok(true);
                }
                after_colon = false;
            }
            Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                let nested_depth = depth.descend()?;
                if input.parse_nested_block(|nested| {
                    parser_contains_root_selector(nested, nested_depth, control)
                })? {
                    return Ok(true);
                }
                after_colon = false;
            }
            Token::WhiteSpace(_) => {}
            _ => after_colon = false,
        }
    }
}

fn is_cancelled_parse_error(error: &ParseError<CssViolation>) -> bool {
    matches!(&error.kind, ParseErrorKind::Custom(CssViolation::Cancelled))
}

fn format_parse_error(error: ParseError<CssViolation>) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg_scan::escape_xml_text_with_checkpoints;

    #[test]
    fn zero_font_sizes_use_native_units_without_claiming_host_sizes() {
        for value in ["0rem", "0cap", "0pt", "0ex", "0%", "0", r"0c\61p"] {
            assert_eq!(
                sanitize_css(&format!("text{{font-size:{value};}}")),
                "text{font-size:0px;}"
            );
        }
        assert_eq!(
            sanitize_css("text{FONT-SIZE:0rem !IMPORTANT;}"),
            "text{FONT-SIZE:0px!important;}"
        );
        for value in [
            "1rem",
            "0futureunit",
            "0 rem",
            "var(--size)",
            "calc(0px)",
            "1e-10000rem",
        ] {
            assert_eq!(
                prepare_native_font_size_value(value, false),
                NativeFontSizeValue::Unchanged,
                "{value}"
            );
        }
        assert_eq!(
            prepare_native_font_size_value("0rem !important", true),
            NativeFontSizeValue::Unchanged
        );
        assert_eq!(
            prepare_native_font_size_value("0rem;", true),
            NativeFontSizeValue::Unchanged
        );
        assert_eq!(
            prepare_native_font_size_value("0rem", true),
            NativeFontSizeValue::Normalized("0px".into())
        );
    }

    #[test]
    fn context_free_font_sizes_preserve_priority_and_attribute_grammar() {
        for value in ["127q", r"127\71 !IMPORTANT"] {
            let NativeFontSizeValue::Normalized(normalized) =
                prepare_native_font_size_value(value, false)
            else {
                panic!("expected a normalized absolute size for {value}");
            };
            let number = normalized
                .strip_suffix("!important")
                .unwrap_or(&normalized)
                .strip_suffix("px")
                .unwrap();
            assert!((number.parse::<f64>().unwrap() - 120.0).abs() < 1e-10);
            assert_eq!(normalized.ends_with("!important"), value.contains('!'));
        }
        for (value, expected) in [
            ("24pt", "32px"),
            ("xx-small", "9px"),
            ("LARGE", "18px"),
            (r"m\65 dium", "16px"),
        ] {
            assert_eq!(
                prepare_native_font_size_value(value, false),
                NativeFontSizeValue::Normalized(expected.into()),
                "{value}"
            );
        }
        for value in ["large !important", "large;", "127q !important", "127q;"] {
            assert_eq!(
                prepare_native_font_size_value(value, true),
                NativeFontSizeValue::Unchanged
            );
        }
        for value in [
            "24",
            "inherit",
            "unset",
            "initial",
            "larger",
            "smaller",
            "125%",
            "1rem",
            "1em",
            "1cap",
            "calc(24px)",
            "var(--size)",
            "1e-10000q",
        ] {
            assert_eq!(
                prepare_native_font_size_value(value, false),
                NativeFontSizeValue::Unchanged,
                "{value}"
            );
        }
    }

    #[test]
    fn invalid_literal_font_sizes_are_ignored_without_hiding_the_parent() {
        for value in [
            "-1", "-24pt", "-1rem", "-1cap", "-5e-324%", r"-2p\74", "potato", "auto",
        ] {
            assert_eq!(
                prepare_native_font_size_value(value, false),
                NativeFontSizeValue::Invalid,
                "{value}"
            );
            assert_eq!(
                sanitize_css(&format!(
                    "text{{font-size:24px;font-size:{value}!important;}}"
                )),
                "text{font-size:24px;}"
            );
        }
        for value in ["-0px", "-0cap", "-0%"] {
            assert_eq!(
                prepare_native_font_size_value(value, false),
                NativeFontSizeValue::Normalized("0px".into())
            );
        }
        for value in [
            "calc(-1px)",
            "var(--negative-size)",
            "-1futureunit",
            "-1e-10000px",
        ] {
            assert_eq!(
                prepare_native_font_size_value(value, false),
                NativeFontSizeValue::Unchanged,
                "{value}"
            );
        }
    }

    #[test]
    fn native_font_size_keeps_the_last_valid_winner_at_each_priority() {
        for (input, expected) in [
            (
                "font-size:0cap!important;font-size:24px!important;",
                "font-size:24px!important;",
            ),
            (
                "font-size:0cap!important;font-size:24px;",
                "font-size:0px!important;",
            ),
            ("font-size:24px;font-size:0rem;", "font-size:0px;"),
            ("font-size:0rem;font-size:24px;", "font-size:24px;"),
            (
                "font-size:24px;font-size:0 px;",
                "font-size:24px;font-size:0 px;",
            ),
            (
                "fill:red;font-size:0cap;stroke:blue;font-size:24px;",
                "fill:red;stroke:blue;font-size:24px;",
            ),
        ] {
            assert_eq!(
                sanitize_css(&format!("text{{{input}}}")),
                format!("text{{{expected}}}")
            );
        }
    }

    #[test]
    fn unverified_values_and_font_resets_block_native_longhand_deduplication() {
        for declarations in [
            "font-size:0px!important;font-size:bogus(1)!important;",
            "font-size:0px!important;font-size:var(--size)!important;",
            "font-size:24px!important;font:0px Cousine!important;font-size:24px!important;",
            "font-size:24px!important;all:initial!important;font-size:24px!important;",
        ] {
            let input = format!("text{{{declarations}}}");
            assert_eq!(sanitize_css(&input), input);
        }
    }

    fn nested_function(depth: usize, leaf: &str) -> String {
        format!("{}{}{}", "f(".repeat(depth), leaf, ")".repeat(depth))
    }

    fn nested_media(depth: usize, rule: &str) -> String {
        format!(
            "{}{}{}",
            "@media all{".repeat(depth),
            rule,
            "}".repeat(depth)
        )
    }

    #[test]
    fn style_element_sanitizer_preserves_logical_xml_css_strings() {
        let expected = r##"#root{font-family:"A&B",monospace;font-size:16px;fill:#123456;}"##;
        for serialized in [
            r##"#root{font-family:&quot;A&amp;B&quot;,monospace;font-size:16px;fill:#123456;}"##,
            r##"#root{font-family:"A&amp;B",monospace;font-size:16px;fill:#123456;}"##,
            r##"<![CDATA[#root{font-family:"A&B",monospace;font-size:16px;fill:#123456;}]]>"##,
        ] {
            let svg = format!("<svg><style>{serialized}</style></svg>");
            let output = sanitize_style_elements_with_checkpoints(&svg, &mut || {
                Ok::<(), std::convert::Infallible>(())
            })
            .unwrap();
            let document = roxmltree::Document::parse(&output)
                .expect("sanitized CSS must remain well-formed XML");
            let css = document
                .descendants()
                .find(|node| node.has_tag_name("style"))
                .and_then(|node| node.text())
                .unwrap();
            assert_eq!(css, expected);
            let twice = sanitize_style_elements_with_checkpoints(&output, &mut || {
                Ok::<(), std::convert::Infallible>(())
            })
            .unwrap();
            assert_eq!(
                twice, output,
                "XML references must be decoded only once per pass"
            );
        }
    }

    #[test]
    fn style_element_sanitizer_preserves_plain_raw_css_and_literal_entity_names() {
        for css in [
            r##"#root{font-family:monospace;fill:#123456;}"##,
            r##"#root{font-family:"Literal &quot;",monospace;fill:#abcdef;}"##,
        ] {
            let encoded = escape_xml_text_with_checkpoints(css, &mut || {
                Ok::<(), std::convert::Infallible>(())
            })
            .unwrap();
            let svg = format!("<svg><style>{encoded}</style></svg>");
            let output = sanitize_style_elements_with_checkpoints(&svg, &mut || {
                Ok::<(), std::convert::Infallible>(())
            })
            .unwrap();
            let document = roxmltree::Document::parse(&output).unwrap();
            assert_eq!(
                document
                    .descendants()
                    .find(|node| node.has_tag_name("style"))
                    .and_then(|node| node.text()),
                Some(css)
            );
        }
    }

    #[test]
    fn style_element_sanitizer_finds_xml_closing_tag_after_cdata_terminator_text() {
        let svg = r##"<svg><style><![CDATA[#root{font-family:"</style> A&B",monospace;fill:#123456;}]]></style><text>Keep</text></svg>"##;
        let output = sanitize_style_elements_with_checkpoints(svg, &mut || {
            Ok::<(), std::convert::Infallible>(())
        })
        .unwrap();
        let document = roxmltree::Document::parse(&output).unwrap();
        assert_eq!(
            document
                .descendants()
                .find(|node| node.has_tag_name("style"))
                .and_then(|node| node.text()),
            Some(r##"#root{font-family:"</style> A&B",monospace;fill:#123456;}"##)
        );
        assert!(
            document
                .descendants()
                .any(|node| node.has_tag_name("text") && node.text() == Some("Keep"))
        );
    }

    #[test]
    fn style_element_sanitizer_matches_the_qualified_xml_end_tag() {
        let svg = concat!(
            r#"<s:svg xmlns:s="http://www.w3.org/2000/svg"><s:style/><s:style>"#,
            "<![CDATA[.note{content:'</s:style>';opacity:.5;--sample:paint()}]]>",
            "</s:style ><s:g/></s:svg>",
        );
        let output = sanitize_style_elements(
            Cow::Borrowed(svg),
            &mut || Ok::<(), ()>(()),
            &mut |_| Ok(()),
        )
        .unwrap();
        assert_eq!(
            output,
            concat!(
                r#"<s:svg xmlns:s="http://www.w3.org/2000/svg"><s:style/><s:style>"#,
                ".note{content:'&lt;/s:style&gt;';opacity:.5;}</s:style ><s:g/></s:svg>",
            )
        );
    }

    #[test]
    fn style_element_sanitizer_admits_xml_expansion_before_retaining_it() {
        let css = format!(
            r##"#root{{font-family:"{}",monospace;fill:#123456;}}"##,
            "&".repeat(256)
        );
        let svg = format!("<svg><style><![CDATA[{css}]]></style></svg>");
        let mut observed = Vec::new();
        let result = sanitize_style_elements(
            Cow::Borrowed(&svg),
            &mut || Ok::<(), &'static str>(()),
            &mut |projected| {
                observed.push(projected);
                if projected > svg.len() {
                    Err("output ceiling")
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result, Err("output ceiling"));
        assert_eq!(observed[0], "<svg><style>".len());
        assert!(observed[1] > svg.len() + 3 * 256);
    }

    #[test]
    fn style_element_sanitizer_admission_excludes_future_removed_css() {
        let first = format!(
            r#"<style><![CDATA[#root{{font-family:"{}";}}]]></style>"#,
            "&".repeat(64)
        );
        let removed = format!(
            "<style>@keyframes removed{{from{{opacity:1}}}}.unused{{animation:{};}}</style>",
            "untrusted ".repeat(256)
        );
        let svg = format!("<svg>{first}{removed}</svg>");
        let mut max_observed = 0;
        let output = sanitize_style_elements(
            Cow::Borrowed(&svg),
            &mut || Ok::<(), &'static str>(()),
            &mut |projected| {
                max_observed = max_observed.max(projected);
                if projected > svg.len() {
                    Err("ceiling")
                } else {
                    Ok(())
                }
            },
        )
        .expect("future CSS removal must not be charged as retained output");
        assert!(output.len() < svg.len());
        assert_eq!(max_observed, output.len());
    }

    #[test]
    fn css_sanitize_removes_active_rules_and_declarations_after_tokenization() {
        let css = r#"@\69mport url(\"https://example.com/a.css\");@k\65yframes spin{to{opacity:1}}:r\6fot{--x:red}.a{a\6eimation:spin 1s;fill:red}"#;
        let out = sanitize_css(css);

        assert_eq!(out, ".a{fill:red}");
    }

    #[test]
    fn css_sanitize_rewrites_only_dimension_tokens() {
        let css = r##".a{transform:rotate(45deg) rotate(-10.5DEG);content:\"45deg\";background:url(#a45deg);--name:foo45deg;--near:90deg-foo}"##;
        let out = sanitize_css(css);

        assert!(out.contains("rotate(45) rotate(-10.5)"), "{out}");
        assert!(out.contains(r#"content:\"45deg\""#), "{out}");
        assert!(out.contains("url(#a45deg)"), "{out}");
        assert!(out.contains("--name:foo45deg"), "{out}");
        assert!(out.contains("--near:90deg-foo"), "{out}");
    }

    #[test]
    fn css_sanitize_drops_unsafe_urls_and_preserves_safe_image_sources() {
        let css = r##".bad{fill:u\72l(\"j\61vascript:alert(1)\");stroke:red}.fragment{fill:url(#paint)}.image{background:url(data:image/png;base64,AAAA)}"##;
        let out = sanitize_css(css);

        assert_eq!(
            out,
            r##".bad{stroke:red}.fragment{fill:url(#paint)}.image{background:url(data:image/png;base64,AAAA)}"##
        );
    }

    #[test]
    fn css_sanitize_drops_escaped_external_image_functions() {
        let css = r#".bad{background-image:im\61ge-set(\"https://example.test/x.png\" 1x);stroke:red}.also-bad{content:-webkit-image-set(\"https://example.test/y.png\" 1x);fill:blue}"#;
        let out = sanitize_css(css);

        assert_eq!(out, ".bad{stroke:red}.also-bad{fill:blue}");
        assert!(validate_resvg_css_stylesheet(css).is_err());
    }

    #[test]
    fn css_qualified_rule_blocks_reject_nested_items_and_keep_sibling_rules() {
        for body in [
            "fill:red;.inner{opacity:.5}",
            "fill:red;/* comment */@unknown sample;",
            "--sample:{blue};opacity:.5",
        ] {
            let css =
                format!(".before{{fill:red}}@media all{{.outer{{{body}}}.after{{stroke:blue}}}}");
            assert!(validate_resvg_css_stylesheet(&css).is_err(), "{body}");
            assert_eq!(
                sanitize_css(&css),
                ".before{fill:red}@media all{.after{stroke:blue}}",
                "{body}"
            );
        }

        let css = r#"@media all{.label{--sample:@note;content:"{ @note }";fill:rgb(1,2,3)}}"#;
        validate_resvg_css_stylesheet(css).unwrap();
        assert_eq!(sanitize_css(css), css);
    }

    #[test]
    fn css_passive_contract_checks_decoded_function_and_property_names() {
        for value in [
            r"Im\61ge()",
            "src()",
            "cross-fade()",
            "-webkit-cross-fade()",
            "element()",
            "-moz-element()",
            "paint()",
            "-webkit-canvas()",
            "expression()",
        ] {
            let css = format!(".label{{--sample:{value};fill:red}}");
            assert_eq!(sanitize_css(&css), ".label{fill:red}", "{value}");
            assert!(validate_resvg_css_stylesheet(&css).is_err(), "{value}");
            assert!(validate_resvg_css_declaration_list(&format!("--sample:{value}")).is_err());
        }

        let declaration = r"-MoZ-\62 inding:none";
        let css = format!(".label{{{declaration};fill:red}}");
        assert_eq!(sanitize_css(&css), ".label{fill:red}");
        assert!(validate_resvg_css_declaration_list(declaration).is_err());

        let inert = r#".label{--sample:-moz-binding;content:"image()"}"#;
        validate_resvg_css_stylesheet(inert).unwrap();
        assert_eq!(sanitize_css(inert), inert);
    }

    #[test]
    fn css_sanitize_removes_marker_references_that_cannot_be_preflighted() {
        let css = r##".edge{marker:url(#all);marker-start:url(#start);marker-mid:url(#mid);marker-end:url(#end);stroke:red}"##;

        assert_eq!(sanitize_css(css), ".edge{stroke:red}");
        assert!(validate_resvg_css_stylesheet(css).is_err());
        assert!(validate_resvg_css_declaration_list("marker-end:url(#end);stroke:red").is_err());
    }

    #[test]
    fn css_sanitize_drops_external_render_resources() {
        let css = r##".local{background:url(../image.png);stroke:red}.root{cursor:url("/tmp/cursor.svg"),auto;fill:blue}.remote{filter:url(https://example.com/filter.svg#blur);color:black}.fragment{fill:url(#paint)}.embedded{background:url(data:image/png;base64,AAAA)}.missing-comma{background:url(data:image/png);opacity:.5}.spaced{background:url("d a t a:image/png;base64,BBBB");opacity:.75}"##;

        let out = sanitize_css(css);

        assert!(!out.contains("../image.png"), "{out}");
        assert!(!out.contains("/tmp/cursor.svg"), "{out}");
        assert!(!out.contains("https://example.com"), "{out}");
        assert!(out.contains(".local{stroke:red}"), "{out}");
        assert!(out.contains(".root{fill:blue}"), "{out}");
        assert!(out.contains(".remote{color:black}"), "{out}");
        assert!(out.contains(".fragment{fill:url(#paint)}"), "{out}");
        assert!(
            out.contains(".embedded{background:url(data:image/png;base64,AAAA)}"),
            "{out}"
        );
        assert!(out.contains(".missing-comma{opacity:.5}"), "{out}");
        assert!(out.contains(".spaced{opacity:.75}"), "{out}");
        assert!(!out.contains("url(data:image/png)"), "{out}");
        assert!(!out.contains("d a t a:"), "{out}");
    }

    #[test]
    fn css_validation_rejects_non_terminal_constructs() {
        assert!(validate_resvg_css_stylesheet("@import 'a.css';").is_err());
        assert!(validate_resvg_css_stylesheet(".a{animation:spin 1s}").is_err());
        assert!(validate_resvg_css_stylesheet(".a{transform:rotate(45deg)}").is_err());
        assert!(validate_resvg_css_stylesheet(".a{fill:url(javascript:x)}").is_err());
        assert!(validate_resvg_css_stylesheet(".a{content:\"45deg\"}").is_ok());
    }

    #[test]
    fn css_validation_checks_all_prelude_tokens_before_root_selectors() {
        assert!(validate_resvg_css_stylesheet(r#".node\,x:is([title=":root"]){fill:red}"#).is_ok());
        assert_eq!(
            validate_resvg_css_stylesheet(r":is(:r\6f ot){fill:red}").unwrap_err(),
            ":root rules are not part of the resvg-safe contract"
        );
        assert_eq!(
            validate_resvg_css_stylesheet(r":is(:r\6f ot, 90deg){fill:red}").unwrap_err(),
            "CSS angle units are not accepted by the resvg-safe contract"
        );
    }

    #[test]
    fn css_validation_rejects_unresolved_css_variables() {
        for css in [
            ".a{fill:var(--ink)}",
            ".a{color:VAR(--ink, #ffffff)}",
            r".a{stroke:\76 ar(--edge)}",
        ] {
            let error = validate_resvg_css_stylesheet(css)
                .expect_err("unresolved var() must fail resvg-safe CSS validation");
            assert!(error.contains("CSS var()"), "{css}: {error}");
        }
        let decl_error = validate_resvg_css_declaration_list("fill:var(--ink)")
            .expect_err("inline var() must fail resvg-safe CSS validation");
        assert!(decl_error.contains("CSS var()"), "{decl_error}");
        assert!(validate_resvg_css_stylesheet(r#".a{content:"var(--ink)"}"#).is_ok());
    }

    #[test]
    fn css_validation_rejects_scope_and_unknown_statements() {
        for rule in [
            "@scope (.note){.label{fill:red}}",
            r"@sco\70 e (.note){.label{fill:red}}",
            "@notes local;",
        ] {
            let css = format!("@media all{{{rule}.label{{fill:blue}}}}");
            assert!(validate_resvg_css_stylesheet(&css).is_err(), "{rule}");
            assert_eq!(sanitize_css(&css), "@media all{.label{fill:blue}}");
        }
    }

    #[test]
    fn css_validation_requires_explicit_rule_and_token_boundaries() {
        for css in [
            ".note{fill:red;",
            "@media all{.note{fill:red;}",
            ".note{fill:red;}/* note",
            ".note{fill:red;/* note",
            ".note{fill:red]}",
        ] {
            assert!(validate_resvg_css_stylesheet(css).is_err(), "{css}");
        }
        assert!(validate_resvg_css_declaration_list("fill:red;/* note").is_err());
    }

    #[test]
    fn css_validation_checks_nested_values_without_rebuilding_rules() {
        let css = r##"@media all{.label[id$="-text"]{fill:url("#paint");transform:rotate(45)}}"##;
        assert!(
            process_stylesheet(css, CssProcessingMode::Validate)
                .unwrap()
                .is_empty()
        );
        assert_eq!(sanitize_css(css), css);

        for (value, expected_error) in [
            ("  ", "empty CSS declaration"),
            ("rotate(45deg)", "CSS angle units"),
            ("url(#paint", "unclosed CSS"),
        ] {
            let error = validate_resvg_css_declaration_list(&format!("fill:{value};opacity:.5"))
                .unwrap_err();
            assert!(error.contains(expected_error), "{value:?}: {error}");
        }
    }

    #[test]
    fn deg_component_rewrite_does_not_touch_strings_or_urls() {
        assert_eq!(
            sanitize_css_value(r##"rotate(.5deg) \"45deg\" url(#a45deg) foo45deg 90deg-foo"##)
                .as_deref(),
            Some(r##"rotate(0.5) \"45deg\" url(#a45deg) foo45deg 90deg-foo"##)
        );
    }

    #[test]
    fn css_sanitize_rejects_unclosed_component_value_blocks() {
        assert_eq!(sanitize_css_value("5rl('file:///{animatiEtroke:#333"), None);
        assert_eq!(sanitize_css_value("rotate(45deg"), None);
        assert_eq!(sanitize_css_value("outer((red)"), None);
    }

    #[test]
    fn css_sanitize_rejects_unclosed_component_value_tokens() {
        for value in [
            r#"""#,
            "'",
            r#""text}"#,
            "'text}",
            r#""text\""#,
            r#"'text\'"#,
            r#""text\"#,
            r#"'text\"#,
            r#""text\\"#,
            r#"'text\\"#,
            r#""text\22"#,
            r#"'text\27"#,
            "\"text\\\n",
            "red/*",
            "red/*/",
            "red/*comment}",
            "url(#paint",
            "url(#paint ",
            r#"url(#paint\)"#,
            r#"u\72l(#paint"#,
        ] {
            assert_eq!(sanitize_css_value(value), None, "{value:?}");
            let declaration = format!("content:{value}");
            let error = validate_resvg_css_declaration_list(&declaration)
                .expect_err("EOF-terminated tokens must fail validation");
            assert!(error.contains("unclosed CSS"), "{value:?}: {error}");

            let css = format!(".safe{{fill:red}}.a{{stroke:blue;{declaration}");
            let sanitized = sanitize_css(&css);
            assert_eq!(sanitized, ".safe{fill:red}.a{stroke:blue;}", "{value:?}");
            assert!(validate_resvg_css_stylesheet(&css).is_err(), "{value:?}");
            assert!(
                validate_resvg_css_stylesheet(&sanitized).is_ok(),
                "{value:?}"
            );
            assert_eq!(sanitize_css(&sanitized), sanitized, "{value:?}");
        }
        assert_eq!(sanitize_css(r#".a{b:"}"#), ".a{}");
    }

    #[test]
    fn css_sanitize_serializes_identifier_eof_escapes_without_changing_tokens() {
        for (value, expected) in [
            (r"\", "\u{FFFD}"),
            (r"x\", "x\u{FFFD}"),
            (r"x\\\", "x\\\\\u{FFFD}"),
            (r"\5c\", "\\5c\u{FFFD}"),
            (r"@x\", "@x\u{FFFD}"),
            (r"#x\", "#x\u{FFFD}"),
            (r"#1\", "#1\u{FFFD}"),
            (r"1.234567890123px\", "1.234567890123px\u{FFFD}"),
            (r"+001.2500e+02u\", "+001.2500e+02u\u{FFFD}"),
        ] {
            let mut original = Parser::new(value);
            let original_token = original.next().unwrap().clone();
            let mut serialized = Parser::new(expected);
            assert_eq!(
                serialized.next().unwrap(),
                &original_token,
                "EOF escape token semantics: {value:?}"
            );
            assert!(original.is_exhausted());
            assert!(serialized.is_exhausted());
            assert_eq!(
                sanitize_css_value(value).as_deref(),
                Some(expected),
                "{value:?}"
            );
            assert_eq!(sanitize_css_value(expected).as_deref(), Some(expected));

            let css = format!(".safe{{fill:red}}.a{{stroke:blue;content:{value}");
            let expected_css = format!(".safe{{fill:red}}.a{{stroke:blue;content:{expected}}}");
            let sanitized = sanitize_css(&css);
            assert_eq!(sanitized, expected_css, "{value:?}");
            assert_eq!(sanitize_css(&sanitized), sanitized, "{value:?}");
            assert!(
                validate_resvg_css_stylesheet(&sanitized).is_ok(),
                "{value:?}"
            );
            assert!(
                validate_resvg_css_declaration_list(&format!("content:{expected}")).is_ok(),
                "{value:?}"
            );
        }
    }

    #[test]
    fn css_sanitize_preserves_explicitly_closed_component_value_tokens() {
        for value in [
            r"x\\",
            r"x\5c",
            r"x\5c ",
            r"x\}",
            r"x\)\]",
            r"\31",
            r"\000031",
            r"\31 ",
            r"@x\\",
            r"#x\\",
            r"#1\\",
            r"1.234567890123px\\",
            r"+001.2500e+02u\5c",
            r#""""#,
            "''",
            r#""A\"B""#,
            r#"'A\'B'"#,
            r#""A\\""#,
            r#"'A\\'"#,
            r#""A\"""#,
            r#"'A\''"#,
            r#""A\22 B""#,
            r#"'A\27 B'"#,
            r#""Unicode \1F642 ""#,
            "\"A\\\r\nB\"",
            r#"/*before*/"A"/*after*/"#,
            "red/**/",
            "red/*comment*/",
            "url(#paint)",
            r#"url(#paint\))"#,
            r#"u\72l(#paint)"#,
            r##"url("#paint")"##,
            "url('#paint')",
        ] {
            assert_eq!(
                sanitize_css_value(value).as_deref(),
                Some(value),
                "{value:?}"
            );
            let css = format!(".a{{content:{value}}}");
            assert_eq!(sanitize_css(&css), css, "{value:?}");
            assert!(validate_resvg_css_stylesheet(&css).is_ok(), "{value:?}");
            assert!(
                validate_resvg_css_declaration_list(&format!("content:{value}")).is_ok(),
                "{value:?}"
            );
        }
    }

    #[test]
    fn css_sanitize_drops_rules_with_unclosed_string_preludes() {
        for rule in [
            r#".a[title="}]{}"#,
            ".a[title='}]{}",
            r#"@media "all{}"#,
            "@supports (font-family:'a){}",
        ] {
            let css = format!(".safe{{fill:red}}{rule}");
            assert_eq!(sanitize_css(&css), ".safe{fill:red}", "{rule}");
            assert!(validate_resvg_css_stylesheet(&css).is_err(), "{rule}");
        }
    }

    #[test]
    fn controlled_css_sanitize_stops_during_declaration_traversal() {
        let css = format!(".a{{{}}}", "fill:red;".repeat(512));
        let mut checkpoints = 0usize;
        let result = sanitize_css_with_checkpoints(&css, &mut || {
            checkpoints += 1;
            if checkpoints == 3 {
                Err("cancelled")
            } else {
                Ok(())
            }
        });

        assert_eq!(result, Err("cancelled"));
        assert_eq!(checkpoints, 3);
    }

    #[test]
    fn css_nesting_limit_is_inclusive_and_validation_reports_the_limit() {
        let exact = nested_function(CSS_NESTING_HARD_LIMIT.into(), "red");
        let over = nested_function(usize::from(CSS_NESTING_HARD_LIMIT) + 1, "red");

        assert_eq!(sanitize_css_value(&exact).as_deref(), Some(exact.as_str()));
        assert_eq!(sanitize_css_value(&over), None);
        assert!(validate_resvg_css_declaration_list(&format!("fill:{exact}")).is_ok());

        let error = validate_resvg_css_declaration_list(&format!("fill:{over}"))
            .expect_err("one nesting level past the hard limit must be rejected");
        assert!(error.contains("CSS nesting exceeds"), "{error}");
        assert!(
            error.contains(&CSS_NESTING_HARD_LIMIT.to_string()),
            "{error}"
        );
    }

    #[test]
    fn css_nesting_limit_bounds_rules_selectors_and_drop_traversal() {
        let exact_rule_value = nested_function(usize::from(CSS_NESTING_HARD_LIMIT) - 1, "red");
        let over_rule_value = nested_function(CSS_NESTING_HARD_LIMIT.into(), "red");
        let declarations =
            format!(".exact{{fill:{exact_rule_value}}}.over{{fill:{over_rule_value};stroke:blue}}");
        assert_eq!(
            sanitize_css(&declarations),
            format!(".exact{{fill:{exact_rule_value}}}.over{{stroke:blue}}")
        );

        let selector_exact = format!(
            "{}.exact-selector{}{{fill:red}}",
            ":is(".repeat(CSS_NESTING_HARD_LIMIT.into()),
            ")".repeat(CSS_NESTING_HARD_LIMIT.into())
        );
        let selector_over = format!(
            "{}.over-selector{}{{fill:red}}",
            ":is(".repeat(usize::from(CSS_NESTING_HARD_LIMIT) + 1),
            ")".repeat(usize::from(CSS_NESTING_HARD_LIMIT) + 1)
        );
        assert!(validate_resvg_css_stylesheet(&selector_exact).is_ok());
        let selector_error = validate_resvg_css_stylesheet(&selector_over)
            .expect_err("an over-limit selector function must be rejected");
        assert!(selector_error.contains("CSS nesting exceeds"));
        assert!(sanitize_css(&selector_over).is_empty());

        let media_exact = nested_media(CSS_NESTING_HARD_LIMIT.into(), "");
        let media_over = nested_media(usize::from(CSS_NESTING_HARD_LIMIT) + 1, "");
        assert!(validate_resvg_css_stylesheet(&media_exact).is_ok());
        let media_error = validate_resvg_css_stylesheet(&media_over)
            .expect_err("an over-limit grouping rule must be rejected");
        assert!(media_error.contains("CSS nesting exceeds"));
        assert_eq!(
            sanitize_css(&media_over).matches("@media").count(),
            usize::from(CSS_NESTING_HARD_LIMIT)
        );

        let deeply_nested = nested_function(4_096, "spin");
        let dropped = format!(
            ".animation{{animation:{deeply_nested};stroke:blue}}:root{{--x:{deeply_nested}}}@unknown x{{value:{deeply_nested}}}.safe{{fill:red}}"
        );
        assert_eq!(
            sanitize_css(&dropped),
            ".animation{stroke:blue}.safe{fill:red}"
        );
    }

    #[test]
    fn style_element_rewriter_sanitizes_and_lowers_id_suffixes_in_single_pass() {
        use crate::resources::{RenderResourcePolicy, ResourceLimitId};

        let work_meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let plain = r#"<svg><path id="a-end" d="M0 0L1 1"/></svg>"#;
        let unchanged = StyleElementRewriter::resvg_safe()
            .rewrite(Cow::Borrowed(plain), &work_meter)
            .unwrap();
        assert!(matches!(unchanged, Cow::Borrowed(value) if value == plain));

        let svg = concat!(
            r#"<svg><style>"#,
            r#"@keyframes spin{to{opacity:1}}"#,
            r#":root{--c:red}"#,
            r#"[id$='-missing']{fill:purple}"#,
            r#"defs [id$='-end'] path,[id$='-none'],.keep{animation:spin 1s;fill:transparent!important;stroke:red}"#,
            r#"</style><path id="b-end"/><path id="a-end"/></svg>"#,
        );
        let rewritten = StyleElementRewriter::resvg_safe()
            .rewrite(Cow::Borrowed(svg), &work_meter)
            .unwrap();
        assert!(!rewritten.contains("@keyframes"), "{rewritten}");
        assert!(!rewritten.contains("animation:"), "{rewritten}");
        assert!(!rewritten.contains("-missing"), "{rewritten}");
        assert!(!rewritten.contains("$="), "{rewritten}");
        assert!(
            rewritten.contains(
                r#"defs [id="a-end"] path,defs [id="b-end"] path,.keep{fill:transparent!important;stroke:red}"#
            ),
            "{rewritten}"
        );
        let css_start = rewritten.find("<style>").unwrap() + "<style>".len();
        let css_end = rewritten.find("</style>").unwrap();
        validate_resvg_css_stylesheet(&rewritten[css_start..css_end]).unwrap();

        // CSS var() must remain intact through rewriting so terminal validation rejects it loudly.
        let with_var =
            r#"<svg><style>[id$='-end']{color:var(--c)}</style><path id="a-end"/></svg>"#;
        let rewritten_var = StyleElementRewriter::resvg_safe()
            .rewrite(Cow::Borrowed(with_var), &work_meter)
            .unwrap();
        let var_start = rewritten_var.find("<style>").unwrap() + "<style>".len();
        let var_end = rewritten_var.find("</style>").unwrap();
        let var_err = validate_resvg_css_stylesheet(&rewritten_var[var_start..var_end])
            .expect_err("CSS var() must still fail terminal validation");
        assert!(var_err.contains("var()"), "{var_err}");

        let tight = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, rewritten.len() - 1)
            .unwrap();
        let error = StyleElementRewriter::resvg_safe()
            .rewrite(Cow::Borrowed(svg), &OperationWorkMeter::new(tight))
            .unwrap_err();
        assert!(
            matches!(error, crate::Error::ResourceLimitExceeded(_)),
            "{error}"
        );
    }

    #[test]
    fn style_element_rewriter_lowers_xml_encoded_and_split_id_suffix_selectors() {
        use crate::resources::RenderResourcePolicy;

        let work_meter =
            OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        for encoded in [
            r#"<svg><style>[id&#36;='-end']{fill:red}</style><path id="a-end"/></svg>"#,
            r#"<svg><style>[id$<!-- -->='-end']{fill:red}</style><path id="a-end"/></svg>"#,
            r#"<svg><style><![CDATA[[id$]]>='-end']{fill:red}</style><path id="a-end"/></svg>"#,
        ] {
            for rewriter in [
                StyleElementRewriter::resvg_safe(),
                StyleElementRewriter::lower_id_suffixes_only(),
            ] {
                let rewritten = rewriter
                    .rewrite(Cow::Borrowed(encoded), &work_meter)
                    .unwrap();
                assert!(
                    !rewritten.contains("$="),
                    "{rewriter:?} {encoded} -> {rewritten}"
                );
                assert!(
                    rewritten.contains(r#"[id="a-end"]{fill:red}"#),
                    "{rewriter:?} {encoded} -> {rewritten}"
                );
            }
        }
    }

    #[test]
    fn style_element_rewriter_enforces_cumulative_svg_byte_budget_across_lowered_rules() {
        use crate::resources::{RenderResourcePolicy, ResourceLimitId};

        let mut svg = String::from("<svg><style>");
        for _ in 0..40 {
            svg.push_str("[id$='-x']{fill:red}");
        }
        svg.push_str("</style>");
        for index in 0..40 {
            svg.push_str(&format!(
                r#"<path id="long-node-identifier-{index:04}-x"/>"#
            ));
        }
        svg.push_str("</svg>");
        // Input itself fits comfortably under the limit, while cumulative lowered rules exceed it.
        let limit = svg.len() + 2048;
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, limit)
            .unwrap();
        let error = StyleElementRewriter::resvg_safe()
            .rewrite(Cow::Borrowed(&svg), &OperationWorkMeter::new(policy))
            .unwrap_err();
        assert!(
            matches!(error, crate::Error::ResourceLimitExceeded(_)),
            "{error}"
        );
    }
}
