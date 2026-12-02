//! Mermaid CSS/style helpers shared by layout and SVG parity code.

mod declaration_winner;
mod html_text;
#[cfg(feature = "native-typography")]
#[doc(hidden)]
pub mod native_typography;
mod typography;
pub use declaration_winner::{CssCascadedValue, CssDeclarationWinner, parse_authored_style};
pub use html_text::{
    HtmlTextGeometry, HtmlTextGeometryDeclarations, HtmlTextProperty, HtmlTextSpacing,
};
pub use typography::{TextStyleCascade, root_dependent_font_size, source_font_size_after_style};

use cssparser::{
    BasicParseErrorKind, Delimiter, Delimiters, ParseError, Parser, SourcePosition, Token,
    parse_important,
};
use merman_model::text::is_xml_1_0_char;

/// A declaration value that is invalid for the requested CSS length property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidCssLength;

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedStyleDeclaration<'a> {
    property: String,
    property_source: &'a str,
    source_value: &'a str,
    value: &'a str,
    important: bool,
    analysis: CssValueAnalysis,
}

impl<'a> ParsedStyleDeclaration<'a> {
    pub fn property(&self) -> &str {
        &self.property
    }

    /// Returns the property spelling borrowed from the declaration after source normalization.
    pub const fn property_source(&self) -> &'a str {
        self.property_source
    }

    pub const fn property_css(&self) -> &'a str {
        self.property_source
    }

    /// Returns the declaration value including a trailing `!important`, if present.
    pub const fn source_value(&self) -> &'a str {
        self.source_value
    }

    pub const fn value(&self) -> &'a str {
        self.value
    }

    pub const fn important(&self) -> bool {
        self.important
    }

    pub const fn analysis(&self) -> &CssValueAnalysis {
        &self.analysis
    }

    pub fn inherits_property_value(&self) -> bool {
        self.analysis.inherits_property_value()
    }

    pub const fn is_single_component_value(&self) -> bool {
        self.analysis.is_single_component()
    }

    pub fn svg_number_or_px(&self) -> Option<f64> {
        self.analysis.svg_number_or_px()
    }

    pub fn html_box_length_px(&self) -> Result<Option<f64>, InvalidCssLength> {
        self.analysis.html_box_length_px(self.value)
    }

    pub fn svg_rect_length_px(&self) -> Result<Option<f64>, InvalidCssLength> {
        self.analysis.svg_rect_length_px(self.value)
    }

    pub fn resolve_font_size_px(&self, context: CssFontSizeContext) -> Option<f64> {
        self.analysis.resolve_font_size_px(context)
    }

    pub fn font_size_is_literal_zero(&self) -> bool {
        css_font_size_value_is_zero(self.value, &self.analysis)
    }

    pub fn font_size_is_negative_literal(&self) -> bool {
        if !self.is_single_component_value() {
            return false;
        }
        let mut parser = Parser::new(self.value);
        let numeric_size = match parser.next() {
            Ok(Token::Number { .. } | Token::Percentage { .. }) => true,
            Ok(Token::Dimension { unit, .. }) => is_css_length_unit(unit),
            _ => false,
        };
        numeric_size && parse_css_number_prefix(self.value).is_some_and(|value| value < 0.0)
    }
}

pub fn parse_style_declaration(raw: &str) -> Option<ParsedStyleDeclaration<'_>> {
    parse_style_declaration_with_policy(raw, CssValuePolicy::MermaidSourceStyle)
}

pub fn parse_html_label_style_declaration(raw: &str) -> Option<ParsedStyleDeclaration<'_>> {
    parse_style_declaration_with_policy(raw, CssValuePolicy::HtmlLabelMeasurement)
}

fn parse_style_declaration_with_policy(
    raw: &str,
    policy: CssValuePolicy,
) -> Option<ParsedStyleDeclaration<'_>> {
    if policy != CssValuePolicy::HtmlLabelMeasurement && !raw.chars().all(is_xml_1_0_char) {
        return None;
    }
    let raw = strip_optional_css_terminator(raw);
    if raw.is_empty() {
        return None;
    }

    let mut parser = Parser::new(raw);
    let property_start = parser.position();
    let property = parser.expect_ident_cloned().ok()?;
    let property_source = parser.slice(property_start..parser.position());
    let (property, property_source) = if policy == CssValuePolicy::MermaidSourceStyle {
        // Mermaid trims Unicode whitespace next to the declaration colon. CSS tokenization
        // treats some of those characters as part of the identifier.
        let trimmed = trim_css_component_source(property_source);
        if trimmed.len() == property_source.len() {
            (property, property_source)
        } else {
            let mut normalized = Parser::new(trimmed);
            let property = normalized.expect_ident_cloned().ok()?;
            if !normalized.is_exhausted() {
                return None;
            }
            (property, trimmed)
        }
    } else {
        (property, property_source)
    };
    if property == "--"
        || property.eq_ignore_ascii_case("-moz-binding")
        || !property.chars().all(is_xml_1_0_char)
    {
        return None;
    }
    parser.expect_colon().ok()?;
    let value_start = parser.position();
    let (value_end, analysis, important) =
        parse_css_value_from_parser(&mut parser, value_start, policy).ok()?;
    let source_value = trim_css_component_source(parser.slice(value_start..parser.position()));
    let value = trim_css_component_source(parser.slice(value_start..value_end));
    if value.is_empty() {
        return None;
    }

    let property = property.to_string();
    let property = if property.starts_with("--") {
        property
    } else {
        property.to_ascii_lowercase()
    };
    Some(ParsedStyleDeclaration {
        property,
        property_source,
        source_value,
        value,
        important,
        analysis,
    })
}

pub fn parse_safe_style_decl(s: &str) -> Option<(&str, &str)> {
    let parsed = parse_style_declaration(s)?;
    Some((parsed.property_source(), parsed.source_value()))
}

pub fn is_safe_css_font_family_value(value: &str) -> bool {
    // Preserve existing dynamic host values. Literal font names have their own CSS grammar:
    // markup punctuation inside a complete quoted name belongs to the terminal XML writer.
    (css_value_is_safe(value, CssValuePolicy::MermaidSourceStyle) && !value.contains(':'))
        || literal_css_font_family_list_is_valid(value)
}

#[derive(Debug)]
pub struct ParsedCssFontFamilyValue<'a> {
    pub value: &'a str,
    pub important: bool,
    literal_family_list: bool,
}

/// Checks the list, priority, and function boundaries without evaluating host-dependent fonts.
pub fn parse_css_font_family_value(value: &str) -> Option<ParsedCssFontFamilyValue<'_>> {
    parse_css_font_family_value_inner(value, false)
}

fn parse_css_font_family_value_inner(
    value: &str,
    static_only: bool,
) -> Option<ParsedCssFontFamilyValue<'_>> {
    if !value.chars().all(is_xml_1_0_char) {
        return None;
    }
    let value = trim_css_component_source(value);
    if !static_only && value.chars().any(char::is_control) {
        return None;
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum FamilyName {
        Missing,
        Identifiers,
        Quoted,
        Host,
        WideKeyword,
    }

    let mut parser = Parser::new(value);
    let value_start = parser.position();
    let mut family = FamilyName::Missing;
    let mut family_count = 0usize;
    let mut literal_family_list = true;
    loop {
        let state = parser.state();
        let start = parser.position();
        let token = parser.next_including_whitespace_and_comments().cloned();
        let source = parser.slice(start..parser.position());
        match token {
            Ok(token) if !css_token_has_explicit_end(&token, source) => return None,
            Ok(Token::WhiteSpace(_)) => {}
            Ok(Token::Comment(_)) if static_only => {}
            Ok(Token::Ident(name))
                if !matches!(family, FamilyName::Quoted | FamilyName::WideKeyword) =>
            {
                if (!static_only && name.eq_ignore_ascii_case("default"))
                    || !name.chars().all(is_xml_1_0_char)
                {
                    return None;
                }
                if crate::text::is_css_wide_keyword(&name) {
                    if static_only || family != FamilyName::Missing || family_count != 0 {
                        return None;
                    }
                    family = FamilyName::WideKeyword;
                    literal_family_list = false;
                } else if family != FamilyName::Host {
                    family = FamilyName::Identifiers;
                }
            }
            Ok(Token::QuotedString(name))
                if matches!(family, FamilyName::Missing | FamilyName::Host) =>
            {
                if (static_only && name.is_empty()) || !name.chars().all(is_xml_1_0_char) {
                    return None;
                }
                if family != FamilyName::Host {
                    family = FamilyName::Quoted;
                }
            }
            Ok(token @ Token::Function(_)) if !static_only && family != FamilyName::WideKeyword => {
                let mut has_dynamic_reference_function = false;
                validate_css_component(
                    &mut parser,
                    start,
                    token,
                    CssValuePolicy::HostFontSyntax,
                    0,
                    &mut has_dynamic_reference_function,
                )
                .ok()?;
                // A host function may supply a name or list, but cannot repair an outer item.
                family = FamilyName::Host;
                literal_family_list = false;
            }
            Ok(Token::Comma)
                if !matches!(family, FamilyName::Missing | FamilyName::WideKeyword) =>
            {
                family_count += 1;
                family = FamilyName::Missing;
            }
            Ok(Token::Delim('!') | Token::Semicolon)
                if !static_only && family != FamilyName::Missing =>
            {
                let important = source == "!";
                if important {
                    parser.reset(&state);
                    parser.try_parse(cssparser::parse_important).ok()?;
                }
                loop {
                    match parser.next_including_whitespace_and_comments() {
                        Ok(Token::WhiteSpace(_) | Token::Semicolon) => {}
                        Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                            break;
                        }
                        _ => return None,
                    }
                }
                return Some(ParsedCssFontFamilyValue {
                    value: trim_css_component_source(parser.slice(value_start..start)),
                    important,
                    literal_family_list,
                });
            }
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                return (family != FamilyName::Missing).then_some(ParsedCssFontFamilyValue {
                    value,
                    important: false,
                    literal_family_list,
                });
            }
            _ => return None,
        }
    }
}

fn literal_css_font_family_list_is_valid(value: &str) -> bool {
    parse_css_font_family_value(value)
        .is_some_and(|parsed| parsed.literal_family_list && !parsed.important)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CssFontFamilyOwnership {
    Inherited,
    SourceOwned,
    Unverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CssFontFamilyOverride {
    important: bool,
    ownership: CssFontFamilyOwnership,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CssFontSizeOwnership {
    Inherited,
    SourceOwned,
    Unverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CssFontSizeOverride {
    important: bool,
    ownership: CssFontSizeOwnership,
}

impl CssFontSizeOverride {
    pub const fn important(self) -> bool {
        self.important
    }

    pub const fn ownership(self) -> CssFontSizeOwnership {
        self.ownership
    }
}

impl CssFontFamilyOverride {
    pub const fn ownership(self) -> CssFontFamilyOwnership {
        self.ownership
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StyleDeclarationBoundary<'a> {
    raw: &'a str,
}

impl<'a> StyleDeclarationBoundary<'a> {
    pub const fn raw(self) -> &'a str {
        self.raw
    }
}

pub fn css_font_family_ownership<'a>(
    declarations: impl IntoIterator<Item = &'a str>,
) -> CssFontFamilyOwnership {
    css_font_family_winner(declarations).map_or(CssFontFamilyOwnership::Inherited, |winner| {
        winner.ownership()
    })
}

pub fn css_font_family_override(declaration_list: &str) -> Option<CssFontFamilyOverride> {
    css_font_family_winner([declaration_list])
}

fn css_font_family_winner<'a>(
    declarations: impl IntoIterator<Item = &'a str>,
) -> Option<CssFontFamilyOverride> {
    let mut winner = None;
    for declaration_list in declarations {
        visit_style_declaration_boundaries(declaration_list, |boundary| {
            match parse_style_declaration(boundary.raw()) {
                Some(declaration) => observe_css_font_family_ownership(&mut winner, &declaration),
                None => {
                    let metadata = declaration_metadata_for_fallback(boundary.raw());
                    if metadata.affects_font_family
                        && winner.is_none_or(|current| metadata.important || !current.important)
                    {
                        winner = Some(CssFontFamilyOverride {
                            important: metadata.important,
                            ownership: CssFontFamilyOwnership::Unverified,
                        });
                    }
                }
            }
        });
    }
    winner
}

pub fn css_font_size_override(declaration_list: &str) -> Option<CssFontSizeOverride> {
    let mut winner = None;
    visit_style_declaration_boundaries(declaration_list, |boundary| match parse_style_declaration(
        boundary.raw(),
    ) {
        Some(declaration) => observe_css_font_size_ownership(&mut winner, &declaration),
        None => {
            let metadata = declaration_metadata_for_fallback(boundary.raw());
            if metadata.affects_font_size
                && winner.is_none_or(|current| metadata.important || !current.important)
            {
                winner = Some(CssFontSizeOverride {
                    important: metadata.important,
                    ownership: CssFontSizeOwnership::Unverified,
                });
            }
        }
    });
    winner
}

/// Classifies one configured size without treating malformed priority as a source owner.
///
/// The declaration scanner conservatively retains host CSS outside the safe emission subset,
/// including comments. Check only the value/priority boundary here; do not evaluate host CSS.
pub fn css_font_size_value_override(value: &str) -> Option<CssFontSizeOverride> {
    if !value.chars().all(is_xml_1_0_char) {
        return None;
    }
    let mut parser = Parser::new(value);
    let value_start = parser.position();
    let (_, analysis, _) =
        parse_css_value_from_parser(&mut parser, value_start, CssValuePolicy::HostFontSyntax)
            .ok()?;
    (analysis.component_count != 0)
        .then(|| css_font_size_override(&format!("font-size:{value}")))
        .flatten()
}

#[inline(always)]
pub fn visit_parsed_style_declarations<'a>(
    declaration_list: &'a str,
    mut visit: impl FnMut(ParsedStyleDeclaration<'a>),
) {
    visit_style_declaration_boundaries(declaration_list, |boundary| {
        if let Some(declaration) = parse_style_declaration(boundary.raw()) {
            visit(declaration);
        }
    });
}

/// Visits CSS declaration boundaries with the same parser used by the style ownership helpers.
///
/// The callback returns whether parsing should continue. Callers that enforce a declaration cap can
/// stop immediately after the first over-limit declaration without maintaining another CSS scanner.
/// Untrusted callers must enforce a byte ceiling before entry; checkpoints occur at declaration
/// boundaries because `cssparser` does not expose token-progress callbacks.
#[inline(always)]
pub fn visit_style_declaration_boundaries_with_checkpoints<'a, E>(
    declaration_list: &'a str,
    checkpoint: &mut (impl FnMut() -> Result<(), E> + ?Sized),
    visit: impl FnMut(StyleDeclarationBoundary<'a>) -> Result<bool, E>,
) -> Result<(), E> {
    visit_declaration_boundaries(declaration_list, Delimiter::Semicolon, checkpoint, visit)
}

/// Mermaid directives allow top-level commas between CSS declarations. Commas inside CSS
/// functions, strings, and escaped tokens still belong to the declaration value.
#[inline(always)]
pub fn visit_comma_separated_style_declarations<'a, E>(
    declaration_list: &'a str,
    checkpoint: &mut (impl FnMut() -> Result<(), E> + ?Sized),
    visit: impl FnMut(StyleDeclarationBoundary<'a>) -> Result<bool, E>,
) -> Result<(), E> {
    visit_declaration_boundaries(
        declaration_list,
        Delimiter::Comma | Delimiter::Semicolon,
        checkpoint,
        visit,
    )
}

#[inline(always)]
fn visit_declaration_boundaries<'a, E>(
    declaration_list: &'a str,
    delimiters: Delimiters,
    checkpoint: &mut (impl FnMut() -> Result<(), E> + ?Sized),
    mut visit: impl FnMut(StyleDeclarationBoundary<'a>) -> Result<bool, E>,
) -> Result<(), E> {
    let error: std::cell::Cell<Option<E>> = std::cell::Cell::new(None);
    let mut dyn_checkpoint = || -> Result<(), ()> {
        match checkpoint() {
            Ok(()) => Ok(()),
            Err(err) => {
                error.set(Some(err));
                Err(())
            }
        }
    };
    let mut dyn_visit = |boundary: StyleDeclarationBoundary<'a>| -> Result<bool, ()> {
        match visit(boundary) {
            Ok(keep_going) => Ok(keep_going),
            Err(err) => {
                error.set(Some(err));
                Err(())
            }
        }
    };
    match visit_declaration_boundaries_dyn(
        declaration_list,
        delimiters,
        &mut dyn_checkpoint,
        &mut dyn_visit,
    ) {
        Ok(()) => Ok(()),
        Err(()) => Err(error
            .into_inner()
            .expect("visit_declaration_boundaries_dyn failed without error")),
    }
}

#[inline(never)]
fn visit_declaration_boundaries_dyn<'a>(
    declaration_list: &'a str,
    delimiters: Delimiters,
    checkpoint: &mut dyn FnMut() -> Result<(), ()>,
    visit: &mut dyn FnMut(StyleDeclarationBoundary<'a>) -> Result<bool, ()>,
) -> Result<(), ()> {
    let mut parser = Parser::new(declaration_list);
    while !parser.is_exhausted() {
        checkpoint()?;
        let start = parser.position();
        let _ = parser.parse_until_after(delimiters, |_declaration| Ok::<_, ParseError<()>>(()));
        let raw = parser.slice(start..parser.position()).trim();
        if raw.is_empty() {
            continue;
        }
        if !visit(StyleDeclarationBoundary { raw })? {
            break;
        }
    }
    checkpoint()?;
    Ok(())
}

/// Resolves a sequence whose items are already individual CSS declarations.
///
/// Unlike [`css_font_family_ownership`], this preserves the writer's fail-closed behavior for a
/// malformed item that smuggles in an extra semicolon-delimited declaration.
pub fn css_font_family_declaration_ownership<'a>(
    declarations: impl IntoIterator<Item = &'a str>,
) -> CssFontFamilyOwnership {
    css_font_family_ownership_from_parsed(
        declarations.into_iter().filter_map(parse_style_declaration),
    )
}

/// Resolves a sequence whose items are already individual CSS declarations.
///
/// Class labels use this for parent style attributes before the declaration list is embedded in
/// the terminal fragment. Malformed items are ignored, matching the existing font-family helper
/// instead of allowing a partial declaration to claim the typed value.
pub fn css_font_size_declaration_ownership<'a>(
    declarations: impl IntoIterator<Item = &'a str>,
) -> CssFontSizeOwnership {
    let mut winner = None;
    for declaration in declarations.into_iter().filter_map(parse_style_declaration) {
        observe_css_font_size_ownership(&mut winner, &declaration);
    }
    winner.map_or(CssFontSizeOwnership::Inherited, |winner| winner.ownership())
}

fn css_font_family_ownership_from_parsed<'a>(
    declarations: impl IntoIterator<Item = ParsedStyleDeclaration<'a>>,
) -> CssFontFamilyOwnership {
    let mut winner = None;
    for declaration in declarations {
        observe_css_font_family_ownership(&mut winner, &declaration);
    }
    winner.map_or(CssFontFamilyOwnership::Inherited, |winner| {
        winner.ownership()
    })
}

fn observe_css_font_family_ownership(
    winner: &mut Option<CssFontFamilyOverride>,
    declaration: &ParsedStyleDeclaration<'_>,
) {
    let ownership = match declaration.property() {
        "font-family" => {
            if declaration.inherits_property_value() {
                Some(CssFontFamilyOwnership::Inherited)
            } else if declaration.analysis().has_dynamic_reference_function()
                || matches!(
                    declaration.analysis().single_ident(),
                    Some("initial" | "revert" | "revert-layer")
                )
            {
                Some(CssFontFamilyOwnership::Unverified)
            } else if is_static_css_font_family_list(declaration.value()) {
                Some(CssFontFamilyOwnership::SourceOwned)
            } else {
                None
            }
        }
        "font" => {
            if declaration.inherits_property_value() {
                Some(CssFontFamilyOwnership::Inherited)
            } else if declaration.analysis().has_dynamic_reference_function()
                || matches!(
                    declaration.analysis().single_ident(),
                    Some(
                        "initial"
                            | "revert"
                            | "revert-layer"
                            | "caption"
                            | "icon"
                            | "menu"
                            | "message-box"
                            | "small-caption"
                            | "status-bar"
                    )
                )
                || !declaration.is_single_component_value()
            {
                Some(CssFontFamilyOwnership::Unverified)
            } else {
                None
            }
        }
        "all" if declaration.inherits_property_value() => Some(CssFontFamilyOwnership::Inherited),
        "all"
            if declaration.analysis().has_dynamic_reference_function()
                || matches!(
                    declaration.analysis().single_ident(),
                    Some("initial" | "revert" | "revert-layer")
                ) =>
        {
            Some(CssFontFamilyOwnership::Unverified)
        }
        "all" => None,
        _ => return,
    };
    let Some(ownership) = ownership else {
        return;
    };
    if !declaration.important() && winner.is_some_and(|current| current.important) {
        return;
    }
    *winner = Some(CssFontFamilyOverride {
        important: declaration.important(),
        ownership,
    });
}

fn observe_css_font_size_ownership(
    winner: &mut Option<CssFontSizeOverride>,
    declaration: &ParsedStyleDeclaration<'_>,
) {
    let ownership = match declaration.property() {
        "font-size" => font_size_value_ownership(declaration),
        "font" => {
            if declaration.inherits_property_value() {
                Some(CssFontSizeOwnership::Inherited)
            } else if declaration.analysis().has_dynamic_reference_function()
                || matches!(
                    declaration.analysis().single_ident(),
                    Some(
                        "initial"
                            | "revert"
                            | "revert-layer"
                            | "caption"
                            | "icon"
                            | "menu"
                            | "message-box"
                            | "small-caption"
                            | "status-bar"
                    )
                )
                || !declaration.is_single_component_value()
            {
                Some(CssFontSizeOwnership::Unverified)
            } else {
                None
            }
        }
        "all" if declaration.inherits_property_value() => Some(CssFontSizeOwnership::Inherited),
        "all"
            if matches!(
                declaration.analysis().single_ident(),
                Some("initial" | "revert" | "revert-layer")
            ) =>
        {
            Some(CssFontSizeOwnership::Unverified)
        }
        "all" => None,
        _ => return,
    };
    let Some(ownership) = ownership else {
        return;
    };
    if !declaration.important() && winner.is_some_and(|current| current.important) {
        return;
    }
    *winner = Some(CssFontSizeOverride {
        important: declaration.important(),
        ownership,
    });
}

fn font_size_value_ownership(
    declaration: &ParsedStyleDeclaration<'_>,
) -> Option<CssFontSizeOwnership> {
    if declaration.inherits_property_value() {
        return Some(CssFontSizeOwnership::Inherited);
    }
    if declaration.analysis().depends_on_root_font_size()
        || declaration.analysis().has_dynamic_reference_function()
        || matches!(
            declaration.analysis().single_ident(),
            Some("initial" | "revert" | "revert-layer")
        )
    {
        return Some(CssFontSizeOwnership::Unverified);
    }
    if !declaration.is_single_component_value() {
        return None;
    }
    match declaration.analysis().scalar.as_ref() {
        Some(CssScalar::Number(value)) if *value == 0.0 => Some(CssFontSizeOwnership::SourceOwned),
        Some(
            CssScalar::Percentage(value)
            | CssScalar::Px(value)
            | CssScalar::AbsoluteLengthPx(value)
            | CssScalar::Em(value)
            | CssScalar::Rem(value),
        ) if value.is_finite() && *value >= 0.0 => Some(CssFontSizeOwnership::SourceOwned),
        Some(CssScalar::AbsoluteLengthPx(value)) if *value > 0.0 => {
            // Conversion to pixels can overflow even when the authored coefficient is finite.
            Some(CssFontSizeOwnership::Unverified)
        }
        Some(CssScalar::Ident(keyword))
            if matches!(
                keyword.as_str(),
                "xx-small"
                    | "x-small"
                    | "small"
                    | "medium"
                    | "large"
                    | "x-large"
                    | "xx-large"
                    | "xxx-large"
                    | "smaller"
                    | "larger"
                    | "math"
            ) =>
        {
            Some(CssFontSizeOwnership::SourceOwned)
        }
        None => {
            // The scalar representation covers measurable units only. Inspect the existing
            // CSS token to distinguish other lengths from definitely invalid literal values.
            let mut parser = Parser::new(declaration.value());
            match parser.next().ok()? {
                Token::Dimension { unit, .. } if is_css_length_unit(unit) => {
                    // An unrepresentable numeric token is not a definitely invalid value.
                    // Retain uncertainty instead of treating underflow as inheritance or zero.
                    parse_css_number_prefix(declaration.value())
                        .is_none_or(|value| value >= 0.0)
                        .then_some(CssFontSizeOwnership::Unverified)
                }
                Token::Percentage { .. } => {
                    // Check the coefficient before percentage normalization can erase a
                    // finite negative value's sign through underflow.
                    parse_css_number_prefix(declaration.value())
                        .is_none_or(|value| value >= 0.0)
                        .then_some(CssFontSizeOwnership::Unverified)
                }
                // Expression resolution remains the receiving host's responsibility.
                Token::Function(_) => Some(CssFontSizeOwnership::Unverified),
                _ => None,
            }
        }
        Some(CssScalar::Number(_) | CssScalar::Ident(_)) => None,
        Some(
            CssScalar::Percentage(_)
            | CssScalar::Px(_)
            | CssScalar::AbsoluteLengthPx(_)
            | CssScalar::Em(_)
            | CssScalar::Rem(_),
        ) => None,
    }
}

pub fn is_static_css_font_family_list(value: &str) -> bool {
    parse_css_font_family_value_inner(value, true).is_some()
}

#[inline(always)]
pub fn visit_style_declaration_boundaries<'a>(
    declaration_list: &'a str,
    mut visit: impl FnMut(StyleDeclarationBoundary<'a>),
) {
    let mut noop_checkpoint = || Ok(());
    let mut dyn_visit = |boundary: StyleDeclarationBoundary<'a>| -> Result<bool, ()> {
        visit(boundary);
        Ok(true)
    };
    let _ = visit_declaration_boundaries_dyn(
        declaration_list,
        Delimiter::Semicolon,
        &mut noop_checkpoint,
        &mut dyn_visit,
    );
}

fn declaration_has_trailing_important(parser: &mut Parser<'_>) -> bool {
    while !parser.is_exhausted() {
        let state = parser.state();
        let Ok(token) = parser.next() else {
            return false;
        };
        if matches!(token, Token::Delim('!')) {
            parser.reset(&state);
            return parser.try_parse(parse_important).is_ok() && parser.is_exhausted();
        }
    }
    false
}

#[derive(Debug, Clone, Copy, Default)]
struct FontDeclarationFallbackMetadata {
    affects_font_family: bool,
    affects_font_size: bool,
    important: bool,
}

fn declaration_metadata_for_fallback(raw: &str) -> FontDeclarationFallbackMetadata {
    let raw = raw.strip_suffix(';').unwrap_or(raw).trim();
    let mut parser = Parser::new(raw);
    let Ok(property) = parser.expect_ident_cloned() else {
        return FontDeclarationFallbackMetadata::default();
    };
    if parser.expect_colon().is_err() {
        return FontDeclarationFallbackMetadata::default();
    }
    let property = property.as_ref();
    FontDeclarationFallbackMetadata {
        affects_font_family: property.eq_ignore_ascii_case("font-family")
            || property.eq_ignore_ascii_case("font")
            || property.eq_ignore_ascii_case("all"),
        affects_font_size: property.eq_ignore_ascii_case("font-size")
            || property.eq_ignore_ascii_case("font")
            || property.eq_ignore_ascii_case("all"),
        important: declaration_has_trailing_important(&mut parser),
    }
}

pub fn is_resource_free_css_value(value: &str) -> bool {
    css_value_is_safe(value, CssValuePolicy::PortableTheme)
}

/// Checks a CSS value before emitting it inside a renderer-owned declaration.
pub fn is_safe_css_interpolation_value(value: &str) -> bool {
    if value.trim().is_empty() {
        return value.chars().all(is_xml_1_0_char);
    }
    if !css_value_source_is_safe(value) {
        return false;
    }

    let mut parser = Parser::new(value);
    let value_start = parser.position();
    parse_css_value_from_parser(&mut parser, value_start, CssValuePolicy::MermaidSourceStyle)
        .is_ok()
}

pub fn is_label_style_key(key: &str) -> bool {
    let key = key.trim().to_ascii_lowercase();
    matches!(
        key.as_str(),
        "color"
            | "font-size"
            | "font-family"
            | "font-weight"
            | "font-style"
            | "text-decoration"
            | "text-align"
            | "text-transform"
            | "line-height"
            | "letter-spacing"
            | "word-spacing"
            | "text-shadow"
            | "text-overflow"
            | "white-space"
            | "word-wrap"
            | "word-break"
            | "overflow-wrap"
            | "hyphens"
    )
}

/// Context for the admitted CSS font-size subset, with a 16px browser-default medium.
///
/// `em`/percentages follow the computed parent, including zero. `rem` uses the explicit
/// document-root argument; callers without a document root retain their documented approximation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CssFontSizeContext {
    inherited_px: f64,
    root_px: f64,
    medium_px: f64,
}

impl CssFontSizeContext {
    pub fn new(inherited_px: f64, root_px: f64) -> Self {
        Self {
            inherited_px: inherited_px.max(0.0),
            root_px: root_px.max(0.0),
            medium_px: 16.0,
        }
    }

    pub fn uniform(font_size_px: f64) -> Self {
        Self::new(font_size_px, font_size_px)
    }

    #[cfg(test)]
    pub fn with_medium_px(mut self, medium_px: f64) -> Self {
        self.medium_px = medium_px.max(1.0);
        self
    }
}

pub fn resolve_mermaid_font_size_px(raw: &str, context: CssFontSizeContext) -> Option<f64> {
    parse_css_value(raw, CssValuePolicy::MermaidSourceStyle)?
        .analysis
        .resolve_font_size_px(context)
}

/// Resolves nonnegative absolute CSS lengths and the legacy unitless numeric form.
///
/// CSS tokens own unit case/escaping and numeric precision. Relative lengths, keywords,
/// and functions need a separate context or host and are intentionally not resolved here.
pub fn parse_css_absolute_length_px(raw: &str) -> Option<f64> {
    parse_css_value(raw, CssValuePolicy::MermaidSourceStyle)?
        .analysis
        .absolute_length_or_number_px()
}

pub fn resolve_mermaid_absolute_font_size_px(raw: &str) -> Option<f64> {
    parse_css_absolute_length_px(raw)
}

/// Resolves CSS absolute dimension tokens, excluding legacy unitless configuration numbers.
pub fn resolve_explicit_css_absolute_font_size_px(raw: &str) -> Option<f64> {
    let parsed = parse_css_value(raw, CssValuePolicy::MermaidSourceStyle)?;
    if !matches!(
        parsed.analysis.scalar,
        Some(CssScalar::Px(_) | CssScalar::AbsoluteLengthPx(_))
    ) {
        return None;
    }
    parsed.analysis.absolute_length_or_number_px()
}

pub fn parse_svg_number_or_px(raw: &str) -> Option<f64> {
    parse_css_value(raw, CssValuePolicy::MermaidSourceStyle)?
        .analysis
        .svg_number_or_px()
}

/// Recognizes literal zero font sizes without applying the positive measurement fallback.
/// Functions and unknown units remain unresolved rather than being evaluated here.
pub fn css_font_size_is_zero(raw: &str) -> bool {
    let Some(parsed) = parse_css_value(raw, CssValuePolicy::MermaidSourceStyle) else {
        return false;
    };
    css_font_size_value_is_zero(parsed.value, &parsed.analysis)
}

fn css_font_size_value_is_zero(value: &str, analysis: &CssValueAnalysis) -> bool {
    // Inspect the admitted numeric mantissa so tiny nonzero values cannot underflow to zero.
    if !analysis.is_single_component()
        || value
            .bytes()
            .take_while(|byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.'))
            .any(|byte| byte.is_ascii_digit() && byte != b'0')
    {
        return false;
    }
    let mut parser = Parser::new(value);
    match parser.next() {
        Ok(Token::Number { .. } | Token::Percentage { .. }) => true,
        Ok(Token::Dimension { unit, .. }) => is_css_length_unit(unit),
        _ => false,
    }
}

fn is_css_length_unit(unit: &str) -> bool {
    [
        "px", "cm", "mm", "q", "in", "pt", "pc", "em", "rem", "ex", "rex", "cap", "rcap", "ch",
        "rch", "ic", "ric", "lh", "rlh", "vw", "vh", "vi", "vb", "vmin", "vmax", "svw", "svh",
        "svi", "svb", "svmin", "svmax", "lvw", "lvh", "lvi", "lvb", "lvmin", "lvmax", "dvw", "dvh",
        "dvi", "dvb", "dvmin", "dvmax", "cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax",
    ]
    .iter()
    .any(|length_unit| unit.eq_ignore_ascii_case(length_unit))
}

pub fn strip_css_important(raw: &str) -> &str {
    let raw = strip_optional_css_terminator(raw);
    parse_css_value(raw, CssValuePolicy::MermaidSourceStyle)
        .map(|parsed| parsed.value)
        .unwrap_or(raw)
}

pub fn is_supported_css_font_weight_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "normal" | "bold" | "bolder" | "lighter"
    ) || value
        .trim()
        .parse::<u16>()
        .is_ok_and(|weight| (1..=1000).contains(&weight))
}

pub fn is_supported_css_font_style_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "normal" | "italic" | "oblique"
    )
}

pub fn is_supported_css_color_value(value: &str) -> bool {
    merman_model::css_color::parse(value.trim()).is_some()
}

pub fn is_safe_browser_css_color_value(value: &str) -> bool {
    if is_supported_css_color_value(value) {
        return true;
    }

    let value = value.trim();
    if [
        "currentcolor",
        "inherit",
        "initial",
        "unset",
        "revert",
        "revert-layer",
    ]
    .into_iter()
    .any(|keyword| value.eq_ignore_ascii_case(keyword))
    {
        return true;
    }

    if !value
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("var("))
    {
        return false;
    }
    parse_style_declaration(&format!("color:{value}"))
        .is_some_and(|declaration| declaration.property() == "color" && !declaration.important())
}

#[derive(Debug, Clone, PartialEq)]
enum CssScalar {
    Number(f64),
    Percentage(f64),
    Px(f64),
    AbsoluteLengthPx(f64),
    Em(f64),
    Rem(f64),
    Ident(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CssValueAnalysis {
    scalar: Option<CssScalar>,
    component_count: usize,
    has_dynamic_reference_function: bool,
}

impl CssValueAnalysis {
    fn html_box_length_px(&self, source: &str) -> Result<Option<f64>, InvalidCssLength> {
        use CssScalar::*;

        if !self.is_single_component() {
            return Err(InvalidCssLength);
        }
        match self.scalar.as_ref() {
            Some(Number(value)) if *value == 0.0 => Ok(Some(0.0)),
            Some(Px(value)) if value.is_finite() && *value >= 0.0 => Ok(Some(*value)),
            Some(Percentage(value) | AbsoluteLengthPx(value) | Em(value) | Rem(value))
                if value.is_finite() && *value >= 0.0 =>
            {
                Ok(None)
            }
            Some(Ident(value))
                if matches!(
                    value.as_str(),
                    "auto"
                        | "min-content"
                        | "max-content"
                        | "fit-content"
                        | "stretch"
                        | "inherit"
                        | "initial"
                        | "unset"
                        | "revert"
                        | "revert-layer"
                ) =>
            {
                Ok(None)
            }
            None => match Parser::new(source).next() {
                Ok(Token::Dimension { unit, value, .. })
                    if is_css_length_unit(unit) && *value >= 0.0 =>
                {
                    Ok(None)
                }
                Ok(Token::Function(name))
                    if ["calc", "min", "max", "clamp", "fit-content", "var", "env"]
                        .iter()
                        .any(|function| name.eq_ignore_ascii_case(function)) =>
                {
                    Ok(None)
                }
                _ => Err(InvalidCssLength),
            },
            _ => Err(InvalidCssLength),
        }
    }

    pub fn svg_rect_length_px(&self, source: &str) -> Result<Option<f64>, InvalidCssLength> {
        if let Some(value) = self.absolute_length_or_number_px() {
            Ok(Some(value))
        } else if matches!(self.single_ident(), Some("auto" | "initial" | "unset")) {
            Ok(Some(0.0))
        } else {
            self.html_box_length_px(source)
        }
    }

    /// A positive rem size needs a document-root size that diagram configuration cannot supply.
    pub fn depends_on_root_font_size(&self) -> bool {
        self.is_single_component()
            && matches!(self.scalar, Some(CssScalar::Rem(value)) if value.is_finite() && value > 0.0)
    }

    pub fn font_size_depends_on_root(raw: &str) -> bool {
        // Admission observes browser tokens even when emission safety rejects source comments.
        // This is dependency detection only, not permission to measure or emit the value.
        let raw = raw.trim().strip_suffix(';').unwrap_or(raw.trim()).trim();
        let mut parser = Parser::new(raw);
        let root_dependent = matches!(parser.next(), Ok(Token::Dimension { value, unit, .. })
            if unit.eq_ignore_ascii_case("rem") && value.is_finite() && *value > 0.0);
        root_dependent
            && (parser.is_exhausted()
                || (parser.try_parse(parse_important).is_ok() && parser.is_exhausted()))
    }

    pub fn inherits_property_value(&self) -> bool {
        matches!(self.single_ident(), Some("inherit" | "unset"))
    }

    pub const fn is_single_component(&self) -> bool {
        self.component_count == 1
    }

    pub fn single_ident(&self) -> Option<&str> {
        if !self.is_single_component() {
            return None;
        }
        match self.scalar.as_ref()? {
            CssScalar::Ident(value) => Some(value.as_str()),
            CssScalar::Number(_)
            | CssScalar::Percentage(_)
            | CssScalar::Px(_)
            | CssScalar::AbsoluteLengthPx(_)
            | CssScalar::Em(_)
            | CssScalar::Rem(_) => None,
        }
    }

    pub const fn has_dynamic_reference_function(&self) -> bool {
        self.has_dynamic_reference_function
    }

    pub fn svg_number_or_px(&self) -> Option<f64> {
        if !self.is_single_component() {
            return None;
        }
        let value = match self.scalar.as_ref()? {
            CssScalar::Number(value) | CssScalar::Px(value) => *value,
            CssScalar::Percentage(_)
            | CssScalar::AbsoluteLengthPx(_)
            | CssScalar::Em(_)
            | CssScalar::Rem(_)
            | CssScalar::Ident(_) => return None,
        };
        (value.is_finite() && value >= 0.0).then_some(value)
    }

    pub fn resolve_font_size_px(&self, context: CssFontSizeContext) -> Option<f64> {
        if !self.is_single_component() {
            return None;
        }
        let value = match self.scalar.as_ref()? {
            CssScalar::Number(value)
            | CssScalar::Px(value)
            | CssScalar::AbsoluteLengthPx(value) => *value,
            CssScalar::Percentage(factor) if *factor >= 0.0 => context.inherited_px * factor,
            CssScalar::Em(scale) if *scale >= 0.0 => context.inherited_px * scale,
            CssScalar::Rem(scale) if *scale >= 0.0 => context.root_px * scale,
            CssScalar::Percentage(_) | CssScalar::Em(_) | CssScalar::Rem(_) => return None,
            CssScalar::Ident(keyword) => match keyword.as_str() {
                "xx-small" => context.medium_px * (9.0 / 16.0),
                "x-small" => context.medium_px * (10.0 / 16.0),
                "small" => context.medium_px * (13.0 / 16.0),
                "medium" | "initial" => context.medium_px,
                "large" => context.medium_px * (18.0 / 16.0),
                "x-large" => context.medium_px * 1.5,
                "xx-large" => context.medium_px * 2.0,
                "xxx-large" => context.medium_px * 3.0,
                "smaller" => context.inherited_px * (5.0 / 6.0),
                "larger" => context.inherited_px * 1.2,
                "inherit" | "unset" => context.inherited_px,
                _ => return None,
            },
        };
        (value.is_finite() && value >= 0.0).then_some(value)
    }

    /// Resolves CSS absolute sizes without borrowing an inherited or document-root size.
    /// Nonzero unitless numbers remain invalid CSS even though SVG attributes accept them.
    pub fn context_free_font_size_px(&self) -> Option<f64> {
        match self.scalar.as_ref()? {
            CssScalar::Px(_) | CssScalar::AbsoluteLengthPx(_) => {
                self.absolute_length_or_number_px()
            }
            CssScalar::Ident(keyword)
                if matches!(
                    keyword.as_str(),
                    "xx-small"
                        | "x-small"
                        | "small"
                        | "medium"
                        | "large"
                        | "x-large"
                        | "xx-large"
                        | "xxx-large"
                ) =>
            {
                self.resolve_font_size_px(CssFontSizeContext::uniform(16.0))
            }
            _ => None,
        }
    }

    pub fn absolute_length_or_number_px(&self) -> Option<f64> {
        if !self.is_single_component() {
            return None;
        }
        let value = match self.scalar.as_ref()? {
            CssScalar::Number(value)
            | CssScalar::Px(value)
            | CssScalar::AbsoluteLengthPx(value) => *value,
            _ => return None,
        };
        (value.is_finite() && value >= 0.0).then_some(value)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct ParsedCssValue<'a> {
    value: &'a str,
    analysis: CssValueAnalysis,
}

fn parse_css_value(raw: &str, policy: CssValuePolicy) -> Option<ParsedCssValue<'_>> {
    if !css_value_source_is_safe(raw) {
        return None;
    }
    let raw = strip_optional_css_terminator(raw);

    let mut parser = Parser::new(raw);
    let value_start = parser.position();
    let (value_end, analysis, _) =
        parse_css_value_from_parser(&mut parser, value_start, policy).ok()?;
    let value = trim_css_component_source(parser.slice(value_start..value_end));
    (!value.is_empty()).then_some(ParsedCssValue { value, analysis })
}

fn parse_css_value_from_parser<'i>(
    parser: &mut Parser<'i>,
    value_start: SourcePosition,
    policy: CssValuePolicy,
) -> Result<(SourcePosition, CssValueAnalysis, bool), ParseError<()>> {
    let mut component_count = 0;
    let mut scalar = None;
    let mut has_dynamic_reference_function = false;
    let mut important_at = None;
    loop {
        let token_start = parser.position();
        let state = parser.state();
        let token = match parser.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                return finish_css_value(
                    parser,
                    value_start,
                    important_at.unwrap_or_else(|| parser.position()),
                    CssValueAnalysis {
                        scalar,
                        component_count,
                        has_dynamic_reference_function,
                    },
                    important_at.is_some(),
                    policy,
                );
            }
            Err(error) => return Err(error.into()),
        };

        if matches!(token, Token::WhiteSpace(_)) {
            continue;
        }
        let token_source = parser.slice(token_start..parser.position());
        if policy.allows_comments() && matches!(token, Token::Comment(_)) {
            if !css_token_has_explicit_end(&token, token_source) {
                return Err(ParseError::custom(()));
            }
            continue;
        }
        if important_at.is_some() {
            return Err(ParseError::custom(()));
        }

        if matches!(token, Token::Delim('!')) {
            if component_count == 0 {
                return Err(ParseError::custom(()));
            }
            parser.reset(&state);
            parse_important(parser)?;
            important_at = Some(token_start);
            continue;
        }

        let scalar_candidate = (component_count == 0)
            .then(|| parse_css_scalar(&token, token_source))
            .flatten();
        validate_css_component(
            parser,
            token_start,
            token,
            policy,
            0,
            &mut has_dynamic_reference_function,
        )?;
        component_count += 1;
        if component_count == 1 {
            scalar = scalar_candidate;
        } else {
            scalar = None;
        }
    }
}

fn finish_css_value<'i>(
    parser: &Parser<'i>,
    value_start: SourcePosition,
    value_end: SourcePosition,
    analysis: CssValueAnalysis,
    important: bool,
    policy: CssValuePolicy,
) -> Result<(SourcePosition, CssValueAnalysis, bool), ParseError<()>> {
    let source = parser.slice(value_start..parser.position());
    if !policy.allows_comments() && !css_value_source_is_safe(source) {
        return Err(ParseError::custom(()));
    }
    Ok((value_end, analysis, important))
}

fn parse_css_scalar(token: &Token<'_>, token_source: &str) -> Option<CssScalar> {
    match token {
        Token::Number { .. } => Some(CssScalar::Number(parse_css_number_prefix(token_source)?)),
        Token::Percentage { .. } => {
            let coefficient = parse_css_number_prefix(token_source)?;
            let factor = coefficient / 100.0;
            // Preserve the scalar parser's no-underflow contract through normalization too.
            // In particular, a negative nonzero coefficient must not become an admissible -0.
            (factor != 0.0 || coefficient == 0.0).then_some(CssScalar::Percentage(factor))
        }
        Token::Dimension { unit, .. } if unit.eq_ignore_ascii_case("px") => {
            Some(CssScalar::Px(parse_css_number_prefix(token_source)?))
        }
        Token::Dimension { unit, .. } if unit.eq_ignore_ascii_case("em") => {
            Some(CssScalar::Em(parse_css_number_prefix(token_source)?))
        }
        Token::Dimension { unit, .. } if unit.eq_ignore_ascii_case("rem") => {
            Some(CssScalar::Rem(parse_css_number_prefix(token_source)?))
        }
        Token::Dimension { unit, .. } => {
            let factor = match unit.to_ascii_lowercase().as_str() {
                "pt" => 96.0 / 72.0,
                "pc" => 16.0,
                "in" => 96.0,
                "cm" => 96.0 / 2.54,
                "mm" => 96.0 / 25.4,
                "q" => 96.0 / 101.6,
                _ => return None,
            };
            Some(CssScalar::AbsoluteLengthPx(
                parse_css_number_prefix(token_source)? * factor,
            ))
        }
        Token::Ident(value) => Some(CssScalar::Ident(value.to_ascii_lowercase())),
        _ => None,
    }
}

fn parse_css_number_prefix(raw: &str) -> Option<f64> {
    let bytes = raw.as_bytes();
    let mut end = 0;
    if bytes
        .get(end)
        .is_some_and(|byte| matches!(byte, b'+' | b'-'))
    {
        end += 1;
    }

    let integer_start = end;
    while bytes.get(end).is_some_and(u8::is_ascii_digit) {
        end += 1;
    }
    let mut has_digit = end > integer_start;
    if bytes.get(end) == Some(&b'.') {
        end += 1;
        let fraction_start = end;
        while bytes.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
        has_digit |= end > fraction_start;
    }
    if !has_digit {
        return None;
    }
    let mantissa_end = end;

    if bytes
        .get(end)
        .is_some_and(|byte| matches!(byte, b'e' | b'E'))
    {
        let exponent_marker = end;
        end += 1;
        if bytes
            .get(end)
            .is_some_and(|byte| matches!(byte, b'+' | b'-'))
        {
            end += 1;
        }
        let exponent_start = end;
        while bytes.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
        if end == exponent_start {
            end = exponent_marker;
        }
    }

    let value = raw[..end].parse::<f64>().ok()?;
    // A nonzero source magnitude must not underflow into a valid zero font size.
    if value == 0.0
        && bytes[..mantissa_end]
            .iter()
            .any(|byte| byte.is_ascii_digit() && *byte != b'0')
    {
        return None;
    }
    value.is_finite().then_some(value)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CssValuePolicy {
    MermaidSourceStyle,
    PortableTheme,
    HtmlLabelMeasurement,
    HostFontSyntax,
}

impl CssValuePolicy {
    fn allows_comments(self) -> bool {
        matches!(self, Self::HtmlLabelMeasurement | Self::HostFontSyntax)
    }
}

fn css_value_is_safe(value: &str, policy: CssValuePolicy) -> bool {
    parse_css_value(value, policy).is_some()
}

fn css_value_source_is_safe(value: &str) -> bool {
    !value.trim().is_empty()
        && !value.contains("/*")
        && !value.contains("*/")
        && value.chars().all(|ch| {
            is_xml_1_0_char(ch)
                && (!ch.is_control() || matches!(ch, '\n' | '\r' | '\t'))
                && !matches!(ch, '<' | '>' | '{' | '}')
        })
}

/// CSS Syntax supplies implicit terminators at EOF. Check the actual source spelling of
/// tokens whose completion matters when the value will be followed by another delimiter.
pub(crate) fn css_token_has_explicit_end(token: &Token<'_>, source: &str) -> bool {
    match token {
        Token::QuotedString(_) => {
            source.len() >= 2
                && source.starts_with(['\'', '"'])
                && css_source_ends_with_unescaped(source, char::from(source.as_bytes()[0]))
        }
        Token::Comment(_) => source.len() >= 4 && source.ends_with("*/"),
        Token::UnquotedUrl(_) => css_source_ends_with_unescaped(source, ')'),
        Token::Ident(_)
        | Token::AtKeyword(_)
        | Token::Hash(_)
        | Token::IDHash(_)
        | Token::Dimension { .. } => !ends_in_css_escape(source),
        Token::Delim('\\') => false,
        _ => true,
    }
}

fn css_source_ends_with_unescaped(source: &str, closing: char) -> bool {
    source
        .strip_suffix(closing)
        .is_some_and(|body| !ends_in_css_escape(body))
}

fn ends_in_css_escape(source: &str) -> bool {
    !source
        .bytes()
        .rev()
        .take_while(|byte| *byte == b'\\')
        .count()
        .is_multiple_of(2)
}

/// Removes surrounding whitespace while keeping an escaped character in the final token.
pub(crate) fn trim_css_component_source(source: &str) -> &str {
    let source = source.trim_start();
    let trimmed = source.trim_end();
    if ends_in_css_escape(trimmed)
        && let Some(escaped) = source[trimmed.len()..].chars().next()
        && !matches!(escaped, '\n' | '\r' | '\x0c')
    {
        return &source[..trimmed.len() + escaped.len_utf8()];
    }
    trimmed
}

fn strip_optional_css_terminator(source: &str) -> &str {
    let source = trim_css_component_source(source);
    source
        .strip_suffix(';')
        .filter(|body| !ends_in_css_escape(body))
        .map_or(source, trim_css_component_source)
}

/// Parses a just-opened block and verifies its closing delimiter without re-tokenizing its body.
/// The callback owns validation of the block contents. The parser can leave trailing trivia.
pub(crate) fn parse_closed_css_block<'i, T, E>(
    parser: &mut Parser<'i>,
    parse: impl FnOnce(&mut Parser<'i>) -> Result<T, ParseError<E>>,
    unclosed: E,
) -> Result<T, ParseError<E>> {
    let mut value: Option<T> = None;
    let mut custom_error: Option<ParseError<E>> = None;
    let mut parse = Some(parse);
    let mut dyn_parse = |nested: &mut Parser<'i>| -> Result<(), ParseError<()>> {
        let parse = parse
            .take()
            .expect("parse_closed_css_block invokes callback once");
        match parse(nested) {
            Ok(parsed) => {
                value = Some(parsed);
                Ok(())
            }
            Err(error) => {
                custom_error = Some(error);
                Err(ParseError::custom(()))
            }
        }
    };
    match parse_closed_css_block_dyn(parser, &mut dyn_parse) {
        Ok(true) => Ok(value.expect("parse_closed_css_block succeeded without value")),
        Ok(false) => Err(ParseError::custom(unclosed)),
        Err(error) => {
            if let Some(error) = custom_error {
                Err(error)
            } else {
                Err(match error.kind {
                    cssparser::ParseErrorKind::Basic(basic) => ParseError {
                        kind: cssparser::ParseErrorKind::Basic(basic),
                    },
                    cssparser::ParseErrorKind::Custom(()) => ParseError::custom(unclosed),
                })
            }
        }
    }
}

#[inline(never)]
fn parse_closed_css_block_dyn<'i>(
    parser: &mut Parser<'i>,
    parse: &mut dyn FnMut(&mut Parser<'i>) -> Result<(), ParseError<()>>,
) -> Result<bool, ParseError<()>> {
    let close_start = parser.parse_nested_block(|nested| -> Result<_, ParseError<()>> {
        parse(nested)?;
        match nested.next() {
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                Ok(nested.position())
            }
            Err(error) => Err(error.into()),
            Ok(_) => Err(ParseError::unexpected_token()),
        }
    })?;

    // A successful nested parser stopped at the matching delimiter or at EOF. Only
    // the first case advances the outer parser past one byte.
    Ok(matches!(parser.slice_from(close_start), ")" | "]" | "}"))
}

fn validate_css_component<'i>(
    parser: &mut Parser<'i>,
    token_start: SourcePosition,
    token: Token<'i>,
    policy: CssValuePolicy,
    depth: u8,
    has_dynamic_reference_function: &mut bool,
) -> Result<(), ParseError<()>> {
    const MAX_NESTING: u8 = 32;

    if token.is_parse_error()
        || !css_token_has_explicit_end(&token, parser.slice(token_start..parser.position()))
        || (matches!(token, Token::Comment(_)) && !policy.allows_comments())
        || (matches!(token, Token::Semicolon) && depth == 0)
    {
        return Err(ParseError::custom(()));
    }

    let host_font_syntax = policy == CssValuePolicy::HostFontSyntax;
    if !host_font_syntax
        && matches!(
            token,
            Token::UnquotedUrl(_)
                | Token::AtKeyword(_)
                | Token::Semicolon
                | Token::CurlyBracketBlock
                | Token::CDO
                | Token::CDC
                | Token::Delim('!')
        )
    {
        return Err(ParseError::custom(()));
    }

    match token {
        Token::Function(name) => {
            *has_dynamic_reference_function |=
                name.eq_ignore_ascii_case("var") || name.eq_ignore_ascii_case("env");
            if !host_font_syntax && function_is_forbidden(&name, policy) {
                return Err(ParseError::custom(()));
            }
        }
        Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {}
        _ => return Ok(()),
    }
    if depth >= MAX_NESTING {
        return Err(ParseError::custom(()));
    }
    parse_closed_css_block(
        parser,
        |nested| {
            consume_safe_component_values(nested, policy, depth + 1, has_dynamic_reference_function)
        },
        (),
    )
}

fn consume_safe_component_values<'i>(
    parser: &mut Parser<'i>,
    policy: CssValuePolicy,
    depth: u8,
    has_dynamic_reference_function: &mut bool,
) -> Result<(), ParseError<()>> {
    loop {
        let token_start = parser.position();
        let token = match parser.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => return Ok(()),
            Err(error) => return Err(error.into()),
        };

        validate_css_component(
            parser,
            token_start,
            token,
            policy,
            depth,
            has_dynamic_reference_function,
        )?;
    }
}

fn function_is_forbidden(name: &str, policy: CssValuePolicy) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "url"
            | "src"
            | "image"
            | "image-set"
            | "-webkit-image-set"
            | "cross-fade"
            | "-webkit-cross-fade"
            | "element"
            | "paint"
            | "expression"
    ) || (policy == CssValuePolicy::PortableTheme
        && matches!(name.as_str(), "var" | "env" | "attr"))
}

/// Serializes a resolved native-theme font stack for CSS.
pub fn font_family_css(families: &[String]) -> String {
    let mut css = String::new();
    for (index, family) in families.iter().enumerate() {
        if index != 0 {
            css.push_str(", ");
        }
        if matches!(
            family.as_str(),
            "serif" | "sans-serif" | "monospace" | "system-ui" | "cursive" | "fantasy"
        ) {
            css.push_str(family);
        } else {
            cssparser::serialize_string(family, &mut css)
                .expect("writing a CSS string to String cannot fail");
        }
    }
    css
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_font_sizes_keep_host_values_without_admitting_invalid_priority() {
        for value in [
            "",
            "/* comment */",
            "!important",
            "!important !important",
            "bogus",
            "bogus !important !important",
            "24px !important !important",
            "24px !other",
            "-4px",
            "25",
            "24furlong",
            "24px;fill:red",
        ] {
            assert!(css_font_size_value_override(value).is_none(), "{value}");
        }
        for value in [
            "24pt",
            "0px !important",
            "24pt !important",
            r"24p\74 !important",
            "/* host comment */24pt !important",
            "24pt /* comment */ ! important",
            "var(--size)",
            "calc(1em /* comment */ + 2px)",
            "var(--size, var(--fallback)) !important",
        ] {
            assert!(css_font_size_value_override(value).is_some(), "{value}");
        }
        assert_eq!(
            css_font_size_value_override("/* host comment */24pt !important")
                .map(CssFontSizeOverride::ownership),
            Some(CssFontSizeOwnership::Unverified)
        );
    }

    #[test]
    fn font_family_value_accepts_complete_literal_lists_with_quoted_metacharacters() {
        for value in [
            r#""A<B", monospace"#,
            r#""A>B", serif"#,
            r#""A&B", monospace"#,
            r#""A: B", serif"#,
            r#""A&amp;B", serif"#,
            r#""Comma, \"Quoted, Font\" Glyph", monospace"#,
            r"Open\, Sans, monospace",
            r#""字體 Ω", sans-serif"#,
            "Times New Roman, serif",
            "inherit",
        ] {
            assert!(is_safe_css_font_family_value(value), "{value}");
        }
    }

    #[test]
    fn font_family_value_rejects_injection_resources_and_incomplete_grammar() {
        for value in [
            "Arial;fill:red",
            "Arial } #victim { fill:red",
            "</style><svg>",
            r#""Known";}</style><svg>"#,
            "url(https://example.test/font.svg)",
            r"u\72l(https://example.test/font.svg)",
            "expression(alert(1))",
            "var(--font",
            "calc(12px",
            r#""A<B" Arial"#,
            r#"Known "A<B""#,
            r#""A<B",,Other"#,
            r#", "A<B""#,
            r#""A<B","#,
            r#""A<B"#,
            r#""A<B\""#,
            r#""A<B", inherit"#,
            r#""A<B", default"#,
            "Known/* comment */",
            "Known\0",
            "\"bad\u{1f}font\",serif",
        ] {
            assert!(!is_safe_css_font_family_value(value), "{value}");
        }
        // Font-specific parsing must not relax the generic inline/source admission boundary.
        assert!(parse_style_declaration(r#"font-family:"A<B",serif"#).is_none());
        assert!(!is_resource_free_css_value(r#""A<B""#));
    }

    #[test]
    fn font_family_value_preserves_existing_dynamic_host_functions() {
        for value in [
            "var(--font)",
            "var(--font, serif)",
            "env(host-font, monospace)",
            "attr(data-font)",
            "var(--font, calc(1px + 2px))",
        ] {
            assert!(is_safe_css_font_family_value(value), "{value}");
        }
    }

    #[test]
    fn font_value_parsers_reject_implicit_eof_endings() {
        for value in [r#""Open Sans"#, r"Open\", r#""Open\""#, "Open/*/"] {
            assert!(!is_safe_css_font_family_value(value), "{value:?}");
            assert!(parse_css_font_family_value(value).is_none(), "{value:?}");
            assert!(!is_static_css_font_family_list(value), "{value:?}");
        }
        for value in [
            "var(--font, var(--fallback)",
            r#"var(--font, "Open Sans)"#,
            r"var(--font\)",
        ] {
            assert!(parse_css_font_family_value(value).is_none(), "{value:?}");
            assert!(!is_safe_css_font_family_value(value), "{value:?}");
        }
        for value in [
            "calc(calc(1px)",
            r"var(--size\)",
            r"12px\",
            "12px !important /*/",
            "\u{c}12px",
        ] {
            assert!(css_font_size_value_override(value).is_none(), "{value:?}");
        }
        assert!(is_static_css_font_family_list(
            r#""Open Sans", /* note */ serif"#
        ));
    }

    #[test]
    fn parse_safe_style_decl_accepts_mermaid_style_values() {
        assert_eq!(
            parse_safe_style_decl("fill: rgba(232,232,232, 0.8)"),
            Some(("fill", "rgba(232,232,232, 0.8)"))
        );
        assert_eq!(
            parse_safe_style_decl("font-family: \"IBM Plex Sans\", Arial, sans-serif"),
            Some(("font-family", "\"IBM Plex Sans\", Arial, sans-serif"))
        );
        assert_eq!(
            parse_safe_style_decl("stroke-dasharray: 5,5"),
            Some(("stroke-dasharray", "5,5"))
        );
        let parsed =
            parse_style_declaration("FONT-SIZE: 24px !IMPORTANT;").expect("typed declaration");
        assert_eq!(parsed.property(), "font-size");
        assert_eq!(parsed.value(), "24px");
        assert_eq!(parsed.source_value(), "24px !IMPORTANT");
        assert!(parsed.important());
        assert!(parsed.is_single_component_value());
        let custom = parse_style_declaration("--BrandColor: #fff").expect("custom property");
        assert_eq!(custom.property(), "--BrandColor");
        let escaped = parse_style_declaration(r"f\69ll: #fff").expect("escaped property");
        assert_eq!(escaped.property(), "fill");
        let escaped_custom =
            parse_style_declaration(r"--brand\:accent: #fff").expect("escaped custom property");
        assert_eq!(escaped_custom.property(), "--brand:accent");
        assert_eq!(escaped_custom.value(), "#fff");
        assert_eq!(
            parse_safe_style_decl(r"--brand\:accent: #fff"),
            Some((r"--brand\:accent", "#fff"))
        );
        assert_eq!(parse_style_declaration("1fill: #fff"), None);
        assert_eq!(parse_style_declaration("fill: !important"), None);
        assert_eq!(
            parse_style_declaration("fill: red !important trailing"),
            None
        );
        assert_eq!(parse_style_declaration("fill: red !foo"), None);
    }

    #[test]
    fn mermaid_style_trims_property_spacing_before_validating_the_emitted_name() {
        let declaration = parse_style_declaration("letter-spacing\u{2003}:20px").unwrap();
        assert_eq!(declaration.property(), "letter-spacing");
        assert_eq!(declaration.property_css(), "letter-spacing");
        assert!(parse_style_declaration("-moz-binding\u{2003}:none").is_none());

        let escaped = parse_style_declaration(r"--sample\ :1").unwrap();
        assert_eq!(escaped.property(), "--sample ");
        assert_eq!(escaped.property_css(), r"--sample\ ");
    }

    #[test]
    fn browser_color_values_accept_host_variables_without_admitting_css_injection() {
        for value in [
            "#123456",
            "currentColor",
            "inherit",
            "var(--message-color)",
            "var(--message-color, rgb(15 23 42))",
        ] {
            assert!(is_safe_browser_css_color_value(value), "value={value}");
        }
        for value in [
            "var(--message-color);background:red",
            "url(https://example.test/paint.svg)",
            "expression(alert(1))",
            "calc(1px + 2px)",
        ] {
            assert!(!is_safe_browser_css_color_value(value), "value={value}");
        }
    }

    #[test]
    fn parsed_declarations_expose_structured_important_priority() {
        for raw in [
            "fill:red!important",
            "fill: red ! IMPORTANT",
            "fill: red !ImPoRtAnT;",
        ] {
            let parsed = parse_style_declaration(raw).expect("important declaration");
            assert!(parsed.important(), "raw={raw}");
            assert_eq!(parsed.value(), "red", "raw={raw}");
        }

        for raw in ["fill: red", "content: \"important!\""] {
            let parsed = parse_style_declaration(raw).expect("ordinary declaration");
            assert!(!parsed.important(), "raw={raw}");
        }
    }

    #[test]
    fn declaration_boundary_visitor_stops_at_the_requested_boundary() {
        let mut checkpoint_calls = 0usize;
        let mut checkpoint = || {
            checkpoint_calls = checkpoint_calls.saturating_add(1);
            Ok::<(), &'static str>(())
        };
        let mut properties = Vec::new();

        visit_style_declaration_boundaries_with_checkpoints(
            r#"fill:red;font-family:"a;b",sans-serif;stroke:blue"#,
            &mut checkpoint,
            |boundary| {
                let declaration =
                    parse_style_declaration(boundary.raw()).expect("valid declaration boundary");
                properties.push(declaration.property().to_owned());
                Ok(properties.len() < 2)
            },
        )
        .expect("boundary visitor succeeds");

        assert_eq!(properties, ["fill", "font-family"]);
        assert_eq!(checkpoint_calls, 3);
    }

    #[test]
    fn declaration_boundary_visitor_propagates_checkpoint_errors() {
        let mut checkpoint_calls = 0usize;
        let mut checkpoint = || {
            checkpoint_calls = checkpoint_calls.saturating_add(1);
            (checkpoint_calls < 2).then_some(()).ok_or("cancelled")
        };
        let mut visited = 0usize;

        let error = visit_style_declaration_boundaries_with_checkpoints(
            "fill:red;stroke:blue",
            &mut checkpoint,
            |_| {
                visited = visited.saturating_add(1);
                Ok(true)
            },
        )
        .expect_err("second checkpoint cancels parsing");

        assert_eq!(error, "cancelled");
        assert_eq!(checkpoint_calls, 2);
        assert_eq!(visited, 1);
    }

    #[test]
    fn font_family_ownership_follows_css_winner_priority() {
        assert_eq!(
            css_font_family_ownership(["font-family:First;font-family:inherit"]),
            CssFontFamilyOwnership::Inherited
        );
        assert_eq!(
            css_font_family_ownership(["font-family:First !important;font-family:inherit"]),
            CssFontFamilyOwnership::SourceOwned
        );
        assert_eq!(
            css_font_family_ownership([
                "font-family:First !important;font-family:unset !important"
            ]),
            CssFontFamilyOwnership::Inherited
        );
        assert_eq!(
            css_font_family_ownership(["font-family:var(--class-font)"]),
            CssFontFamilyOwnership::Unverified
        );
        assert_eq!(
            css_font_family_ownership(["font-family:env(class-font)"]),
            CssFontFamilyOwnership::Unverified
        );
        assert_eq!(
            css_font_family_ownership([r"font-family:v\61r(--class-font)"]),
            CssFontFamilyOwnership::Unverified
        );
        assert_eq!(
            css_font_family_ownership([r"font-family:e\6ev(class-font)"]),
            CssFontFamilyOwnership::Unverified
        );
        assert_eq!(
            css_font_family_ownership([r"font-family:i\6eherit"]),
            CssFontFamilyOwnership::Inherited
        );
        assert_eq!(
            css_font_family_ownership([r"font-family:u\6eset"]),
            CssFontFamilyOwnership::Inherited
        );
        assert_eq!(
            css_font_family_ownership([r#"font-family:"a;b",sans-serif"#]),
            CssFontFamilyOwnership::SourceOwned
        );
        assert_eq!(
            css_font_family_ownership([
                r#"font-family:"a;b",sans-serif !important;font-family:inherit"#
            ]),
            CssFontFamilyOwnership::SourceOwned
        );
        assert_eq!(
            css_font_family_ownership([
                r#"font-family:/* host comment */ var("!important");font-family:inherit"#
            ]),
            CssFontFamilyOwnership::Inherited
        );
        assert_eq!(
            css_font_family_ownership(["font:16px DescendantOwned"]),
            CssFontFamilyOwnership::Unverified
        );
        assert_eq!(
            css_font_family_ownership(["font:inherit"]),
            CssFontFamilyOwnership::Inherited
        );
        assert_eq!(
            css_font_family_ownership(["all:initial"]),
            CssFontFamilyOwnership::Unverified
        );
        assert_eq!(css_font_family_override("all:red"), None);
        assert_eq!(css_font_family_override("font:red"), None);
        assert_eq!(css_font_family_override("font:16px"), None);
        assert_eq!(
            css_font_family_ownership(["font:16px DescendantOwned !important;font-family:inherit"]),
            CssFontFamilyOwnership::Unverified
        );
        assert_eq!(
            css_font_family_ownership([
                "font:16px DescendantOwned !important;font-family:inherit !important"
            ]),
            CssFontFamilyOwnership::Inherited
        );
    }

    #[test]
    fn font_family_ownership_fails_closed_only_for_unreliable_font_declarations() {
        assert_eq!(
            css_font_family_ownership(["font-family:/* host comment */ Source"]),
            CssFontFamilyOwnership::Unverified
        );
        assert_eq!(
            css_font_family_ownership([
                "font-family:/* host comment */ Source;font-family:inherit !important"
            ]),
            CssFontFamilyOwnership::Inherited
        );
        assert_eq!(
            css_font_family_ownership([
                "font-family:/* host comment */ Source;font-family:Known !important"
            ]),
            CssFontFamilyOwnership::SourceOwned
        );
        assert_eq!(
            css_font_family_ownership(["font-family:/* host comment */ Source;font-family:Known"]),
            CssFontFamilyOwnership::SourceOwned
        );
        assert_eq!(
            css_font_family_ownership([
                "font-family:/* host comment */ Source !important;font-family:inherit"
            ]),
            CssFontFamilyOwnership::Unverified
        );
        assert_eq!(
            css_font_family_ownership([
                "font-family:/* host comment */ Source !important;font-family:unset !important"
            ]),
            CssFontFamilyOwnership::Inherited
        );
        assert_eq!(
            css_font_family_ownership([
                "color:url(https://example.test/paint.svg);font-family:Source"
            ]),
            CssFontFamilyOwnership::SourceOwned
        );
        assert_eq!(
            css_font_family_ownership(["color:url(https://example.test/paint.svg)"]),
            CssFontFamilyOwnership::Inherited
        );
    }

    #[test]
    fn font_size_ownership_tracks_valid_values_without_claiming_invalid_css() {
        use CssFontSizeOwnership::{Inherited, SourceOwned, Unverified};

        let ownership =
            |declarations| css_font_size_override(declarations).map(CssFontSizeOverride::ownership);
        for declarations in [
            "font-size:40px",
            "font-size:0",
            "font-size:0rem",
            "font-size:125%",
            "font-size:larger",
            "font-size:24pt",
            "font-size:0pt",
            r"font-size:12p\74",
        ] {
            assert_eq!(ownership(declarations), Some(SourceOwned), "{declarations}");
        }
        for declarations in [
            "font-size:var(--descendant-size)",
            "font-size:var(--negative-root-size, -1rem)",
            "font-size:calc(20px + 1vw)",
            "font-size:calc(-1rem)",
            "font-size:clamp(16px, 2vw, 32px)",
            "font-size:-0vw",
            "font-size:2vw",
            "font-size:1cap",
            "font-size:1rem",
            "font-size:1rlh",
            "font-size:1rex",
            "font-size:1rcap",
            "font-size:1rch",
            "font-size:1ric",
            "font-size:-0rlh",
            "font-size:1cqmin",
            "font-size:initial",
            "font:16px DescendantOwned",
            "font:caption",
            "all:initial",
            "font-size:/* host comment */40px",
            "font-size:/*host*/24pt",
            "font-size: /*host*/ 24pt",
        ] {
            assert_eq!(ownership(declarations), Some(Unverified), "{declarations}");
        }
        for declarations in ["font-size:inherit", "font:unset", "all:inherit"] {
            assert_eq!(ownership(declarations), Some(Inherited), "{declarations}");
        }
        for declarations in [
            "font-size:red",
            "font-size:24",
            "font-size:-2pt",
            "font-size:-1vw",
            "font-size:-1rem",
            "font-size:-1rlh",
            "font-size:-1rex",
            "font-size:-1rcap",
            "font-size:-1rch",
            "font-size:-1ric",
            "font-size:24furlong",
            "font-size:0futureunit",
            "font-size:24deg",
            "font-size:1fr",
            "font-size:\"24px\"",
            r"font-size:-2p\74",
            r"font-size:12f\72",
            "font:red",
            "font:16px",
            "all:red",
        ] {
            assert_eq!(ownership(declarations), None, "{declarations}");
        }
    }

    #[test]
    fn unrepresentable_numeric_font_sizes_keep_unverified_ownership() {
        for value in [
            "1e-400px",
            "1e-400pt",
            "1e-400%",
            "1e-322%",
            "1e400px",
            "1e308in",
            "-1e-400px",
        ] {
            let declarations = format!("font-size:32px !important;font-size:{value} !important");
            assert_eq!(
                css_font_size_override(&declarations).map(CssFontSizeOverride::ownership),
                Some(CssFontSizeOwnership::Unverified),
                "a legitimate numeric token must not silently restore 32px: {value}"
            );
        }
        assert_eq!(
            css_font_size_override("font-size:32px !important;font-size:-5e-324% !important")
                .map(CssFontSizeOverride::ownership),
            Some(CssFontSizeOwnership::SourceOwned),
            "a representable negative coefficient remains invalid even when division underflows"
        );
    }

    #[test]
    fn font_size_ownership_follows_source_order_and_important() {
        use CssFontSizeOwnership::{Inherited, SourceOwned, Unverified};

        assert_eq!(
            css_font_size_override("font-size:40px;font-size:inherit")
                .map(CssFontSizeOverride::ownership),
            Some(Inherited)
        );
        assert_eq!(
            css_font_size_override("font-size:40px !important;font-size:inherit")
                .map(CssFontSizeOverride::ownership),
            Some(SourceOwned)
        );
        assert_eq!(
            css_font_size_override("font-size:40px !important;font-size:inherit !important")
                .map(CssFontSizeOverride::ownership),
            Some(Inherited)
        );
        assert_eq!(
            css_font_size_override("font-size:/* host comment */40px !important;font-size:inherit")
                .map(CssFontSizeOverride::ownership),
            Some(CssFontSizeOwnership::Unverified)
        );
        for ignored in ["-2pt", "-1vw", "-1rem", "-1rlh", "24furlong"] {
            assert_eq!(
                css_font_size_override(&format!("font-size:40px;font-size:{ignored} !important"))
                    .map(CssFontSizeOverride::ownership),
                Some(SourceOwned),
                "{ignored} cannot replace a valid winner"
            );
            assert_eq!(
                css_font_size_override(&format!(
                    "font-size:{ignored} !important;font-size:inherit"
                ))
                .map(CssFontSizeOverride::ownership),
                Some(Inherited),
                "invalid {ignored} cannot reserve important precedence"
            );
        }
        assert_eq!(
            css_font_size_override("font-size:24pt !important;font-size:inherit")
                .map(CssFontSizeOverride::ownership),
            Some(SourceOwned)
        );
        for value in [
            "2vw",
            "1rem",
            "1rlh",
            "/*host*/24pt",
            "var(--size)",
            "calc(20px + 1vw)",
            "calc(-1rem)",
        ] {
            let winner =
                css_font_size_override(&format!("font-size:{value} !important;font-size:inherit"))
                    .expect("valid unmeasured sizes keep their authored precedence");
            assert_eq!(winner.ownership(), Unverified, "{value}");
            assert!(winner.important(), "{value}");
        }
    }

    #[test]
    fn pre_split_font_declarations_reject_embedded_extra_declarations() {
        let malformed = ["font-family:inherit;font-family:Source"];
        assert_eq!(
            css_font_family_ownership(malformed),
            CssFontFamilyOwnership::SourceOwned
        );
        assert_eq!(
            css_font_family_declaration_ownership(malformed),
            CssFontFamilyOwnership::Inherited
        );
    }

    #[test]
    fn css_numeric_parsing_uses_css_tokens_instead_of_suffix_trimming() {
        assert_eq!(parse_svg_number_or_px("12px"), Some(12.0));
        assert_eq!(parse_svg_number_or_px("12PX !important"), Some(12.0));
        assert_eq!(parse_svg_number_or_px("12"), Some(12.0));
        assert_eq!(parse_svg_number_or_px("12pxjunk"), None);
        assert_eq!(parse_svg_number_or_px("calc(10px + 2px)"), None);
        assert_eq!(parse_svg_number_or_px("12px trailing"), None);
        assert_eq!(parse_svg_number_or_px(r"12p\78"), Some(12.0));
        assert_eq!(
            parse_svg_number_or_px("123456789.125px"),
            Some(123456789.125)
        );

        let context = CssFontSizeContext::new(20.0, 16.0);
        assert_eq!(resolve_mermaid_font_size_px("125%", context), Some(25.0));
        assert_eq!(resolve_mermaid_font_size_px("1.5REM", context), Some(24.0));
        assert_eq!(
            resolve_mermaid_font_size_px(r"1.5r\65m", context),
            Some(24.0)
        );
        assert_eq!(
            resolve_mermaid_font_size_px("1.25em !important", context),
            Some(25.0)
        );
        assert_eq!(resolve_mermaid_font_size_px("medium", context), Some(16.0));
        assert_eq!(resolve_mermaid_font_size_px("small", context), Some(13.0));
        assert_eq!(
            resolve_mermaid_font_size_px("medium", context.with_medium_px(18.0),),
            Some(18.0)
        );
        assert_eq!(resolve_mermaid_font_size_px("0px", context), Some(0.0));
        assert_eq!(strip_css_important("600 !IMPORTANT"), "600");
        assert_eq!(strip_css_important("\"important!\""), "\"important!\"");
        assert_eq!(strip_css_important("red !foo"), "red !foo");
        assert_eq!(strip_css_important("!"), "!");
    }

    #[test]
    fn font_size_scalars_share_absolute_units_and_browser_medium_keywords() {
        let context = CssFontSizeContext::new(24.0, 18.0);
        for (raw, expected) in [
            ("xx-small", 9.0),
            ("x-small", 10.0),
            ("small", 13.0),
            ("medium", 16.0),
            ("large", 18.0),
            ("x-large", 24.0),
            ("xx-large", 32.0),
            ("xxx-large", 48.0),
            ("smaller", 20.0),
            ("larger", 28.8),
            (r"\6c arge", 18.0),
            ("1.5rem", 27.0),
            ("125%", 30.0),
            ("0px", 0.0),
            ("0em", 0.0),
            ("0%", 0.0),
        ] {
            let resolved = resolve_mermaid_font_size_px(raw, context);
            assert!(
                resolved.is_some_and(|value| (value - expected).abs() < 1e-10),
                "{raw}: {resolved:?}"
            );
        }
        for (raw, expected) in [
            ("32", 32.0),
            ("32px", 32.0),
            ("24pt", 32.0),
            ("2PC", 32.0),
            ("1in", 96.0),
            ("2.54cm", 96.0),
            ("25.4mm", 96.0),
            ("101.6q", 96.0),
            (r"24p\74 !important", 32.0),
            (r"24\70t", 32.0),
            ("-0pt", 0.0),
        ] {
            for resolved in [
                resolve_mermaid_absolute_font_size_px(raw),
                resolve_mermaid_font_size_px(raw, context),
            ] {
                assert!(
                    resolved.is_some_and(|value| (value - expected).abs() < 1e-10),
                    "{raw}: {resolved:?}"
                );
            }
        }
        for raw in [
            "1em",
            "1rem",
            "100%",
            "medium",
            "inherit",
            "calc(24pt)",
            "var(--size)",
        ] {
            assert_eq!(resolve_mermaid_absolute_font_size_px(raw), None, "{raw}");
        }
        for raw in [
            "-1px",
            "-2pt",
            "-1em",
            "-1e-1000px",
            "1e999px",
            "12fr",
            "24px trailing",
        ] {
            assert_eq!(resolve_mermaid_font_size_px(raw, context), None, "{raw}");
            assert_eq!(resolve_mermaid_absolute_font_size_px(raw), None, "{raw}");
        }
        for raw in ["1em", "150%", "smaller", "larger", "inherit"] {
            assert_eq!(
                resolve_mermaid_font_size_px(raw, CssFontSizeContext::new(0.0, 18.0)),
                Some(0.0),
                "{raw}"
            );
        }
        for raw in ["-1em", "-100%", "-1rem"] {
            assert_eq!(
                resolve_mermaid_font_size_px(raw, CssFontSizeContext::uniform(0.0)),
                None,
                "negative coefficients are invalid before multiplication: {raw}"
            );
        }
        for raw in ["-5e-324%", "5e-324%", "-1e-323%", "1e-323%"] {
            for parent_px in [0.0, 16.0] {
                assert_eq!(
                    resolve_mermaid_font_size_px(raw, CssFontSizeContext::uniform(parent_px)),
                    None,
                    "normalization must not erase a nonzero coefficient: {raw}"
                );
            }
        }
        assert_eq!(
            resolve_mermaid_font_size_px("1rem", CssFontSizeContext::new(0.0, 18.0)),
            Some(18.0)
        );
    }

    #[test]
    fn zero_font_sizes_keep_css_units_and_value_boundaries() {
        for value in [
            "0",
            "-0.0",
            "0px",
            "0PX !important",
            "0%",
            "0em",
            "0rem",
            "0pt",
            "0cap",
            "0rcap",
            "0dvh",
            "0cqmin",
            "0e9999px",
            r"0p\78",
        ] {
            assert!(css_font_size_is_zero(value), "{value}");
        }
        for value in [
            "1e-100px",
            "1e-1000px",
            "1px",
            "-1px",
            "0deg",
            "0fr",
            "0futureunit",
            "0px trailing",
            "0px; fill:red",
            "calc(0px)",
            "var(--size)",
            "inherit",
        ] {
            assert!(!css_font_size_is_zero(value), "{value}");
        }
    }

    #[test]
    fn parsed_values_expose_single_pass_scalar_admission() {
        let valid =
            parse_style_declaration("stroke-width: 2.5px !important").expect("valid stroke width");
        assert_eq!(valid.svg_number_or_px(), Some(2.5));

        let trailing = parse_style_declaration("stroke-width: 2.5px junk")
            .expect("safe but property-invalid value");
        assert!(!trailing.is_single_component_value());
        assert_eq!(trailing.svg_number_or_px(), None);

        let paint = parse_style_declaration("fill: red junk")
            .expect("safe but property-invalid paint value");
        assert!(!paint.is_single_component_value());

        let font = parse_style_declaration("font-size: 125%").expect("valid relative font size");
        assert_eq!(
            font.resolve_font_size_px(CssFontSizeContext::uniform(20.0)),
            Some(25.0)
        );
    }

    #[test]
    fn supported_font_weight_and_style_values() {
        for value in ["normal", "bold", "bolder", "lighter", "1", "700", "1000"] {
            assert!(is_supported_css_font_weight_value(value), "value={value}");
        }
        for value in ["banana", "0", "1001", "700.0"] {
            assert!(!is_supported_css_font_weight_value(value), "value={value}");
        }

        for value in ["normal", "italic", "oblique"] {
            assert!(is_supported_css_font_style_value(value), "value={value}");
        }
        assert!(!is_supported_css_font_style_value("sideways"));
    }

    #[test]
    fn parse_safe_style_decl_rejects_structural_injection_values() {
        for raw in [
            "fill: red;</style><svg>",
            "fill: red; stroke: blue",
            "fill: red} :not(&){background: green",
            "background: url(javascript:alert(1))",
            r"background: u\72l(//example.test/image.svg)",
            "width: expression(alert(1))",
            "fill: rgba(0, 0, 0, 0.2",
            "fill: red/*",
            "fill: red !important /* hidden */",
            "fill: red !important trailing",
            "fill: red !foo",
            "bad>key: red",
        ] {
            assert_eq!(parse_safe_style_decl(raw), None, "expected reject: {raw}");
        }
    }

    #[test]
    fn portable_theme_values_reject_host_and_resource_functions_after_css_decoding() {
        for raw in [
            r"u\72l(//example.test/theme.svg)",
            r"v\61r(--host-color)",
            "env(safe-area-inset-top)",
            "attr(data-theme color)",
            "src(local-font.woff2)",
            "linear-gradient(red, url(../paint.svg))",
        ] {
            assert!(!is_resource_free_css_value(raw), "expected reject: {raw}");
        }
        for raw in [
            "#123456",
            "rgba(0, 0, 0, 0.25)",
            "drop-shadow(0 1px 2px rgba(0, 0, 0, 0.2))",
        ] {
            assert!(is_resource_free_css_value(raw), "expected accept: {raw}");
        }
    }

    #[test]
    fn emitted_css_values_preserve_xml_legal_whitespace() {
        let value = "rgb(1\r\n2\t3)";
        assert!(is_safe_css_interpolation_value(value));
        assert!(is_resource_free_css_value(value));
        assert!(is_safe_css_interpolation_value("\t\r\n"));

        let declaration = format!("fill: {value}");
        assert_eq!(
            parse_style_declaration(&declaration).unwrap().value(),
            value
        );
    }

    #[test]
    fn emitted_css_values_reject_invalid_xml_scalars_before_trimming() {
        for value in ["bl\u{fffe}ue", "\u{c}blue", "blue\u{b}", "\u{c}"] {
            assert!(!is_safe_css_interpolation_value(value), "{value:?}");
            assert!(!is_resource_free_css_value(value), "{value:?}");
            assert!(
                parse_style_declaration(&format!("fill: {value}")).is_none(),
                "{value:?}"
            );
        }
    }

    #[test]
    fn emitted_css_values_require_explicit_token_and_block_endings() {
        for value in [
            r#""sample"#,
            r#""sample\""#,
            r"sample\",
            r"#abcd\",
            r"12px\",
            "sample\\\n",
            "calc(calc(1px)",
            r"calc(1px\)",
            "calc([1))",
        ] {
            assert!(!is_safe_css_interpolation_value(value), "{value:?}");
            assert!(!is_resource_free_css_value(value), "{value:?}");
            assert!(
                parse_style_declaration(&format!("--sample: {value}")).is_none(),
                "{value:?}"
            );
        }
        for value in [
            r#""sample\\""#,
            r"sample\\",
            r"sample\5c",
            r"sample\ ",
            "calc((1px + 2px) * 3)",
        ] {
            assert!(is_safe_css_interpolation_value(value), "{value:?}");
            assert!(is_resource_free_css_value(value), "{value:?}");
        }
        assert_eq!(
            parse_safe_style_decl(r"--sample\ : label\;;"),
            Some((r"--sample\ ", r"label\;"))
        );
        assert_eq!(
            parse_safe_style_decl(r"--sample: label\ "),
            Some(("--sample", r"label\ "))
        );
    }

    #[test]
    fn emitted_css_values_exclude_the_declaration_terminator() {
        assert!(!is_safe_css_interpolation_value("blue;"));
        assert_eq!(
            parse_style_declaration("fill: blue;").unwrap().value(),
            "blue"
        );
    }
}
