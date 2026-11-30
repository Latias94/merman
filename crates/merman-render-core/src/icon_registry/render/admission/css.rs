//! Strict CSS component syntax for icon paint, with fragment targets recorded during the walk.

use super::LocalIds;
use crate::mermaid_style::parse_closed_css_block;
use crate::{Error, Result};
use cssparser::{BasicParseErrorKind, ParseError, ParseErrorKind, Parser, Token};

const MAX_NESTING: u8 = 64;
const CHECKPOINT_INTERVAL: usize = 256;

type CssResult<T> = std::result::Result<T, ParseError<CssError>>;

enum CssError {
    Checkpoint(Error),
    UnclosedBlock,
}

pub(super) fn admit(
    value: &str,
    declarations: bool,
    ids: &mut LocalIds,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<bool> {
    checkpoint()?;
    let mut input = Parser::new(value);
    let mut admission = CssAdmission { ids, checkpoint };
    let verdict = if declarations {
        admission.declarations(&mut input)
    } else {
        let mut tokens = 0;
        admission.components(&mut input, ValueKind::Attribute, 0, &mut tokens)
    };
    let admitted = match verdict {
        Ok(()) => true,
        Err(ParseError {
            kind: ParseErrorKind::Custom(CssError::Checkpoint(error)),
            ..
        }) => return Err(error),
        Err(_) => false,
    };
    checkpoint()?;
    Ok(admitted)
}

struct CssAdmission<'a> {
    ids: &'a mut LocalIds,
    checkpoint: &'a mut dyn FnMut() -> Result<()>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ValueKind {
    Attribute,
    Declaration,
    Nested,
}

impl CssAdmission<'_> {
    fn declarations(&mut self, input: &mut Parser<'_>) -> CssResult<()> {
        let mut tokens = 0;
        while let Some(token) = self.next(input, &mut tokens)? {
            match token {
                Token::Semicolon => continue,
                Token::Ident(property) if is_safe_property(&property) => {}
                _ => return Err(ParseError::unexpected_token()),
            }
            if !matches!(self.next(input, &mut tokens)?, Some(Token::Colon)) {
                return Err(ParseError::unexpected_token());
            }
            self.components(input, ValueKind::Declaration, 0, &mut tokens)?;
        }
        Ok(())
    }

    fn components(
        &mut self,
        input: &mut Parser<'_>,
        kind: ValueKind,
        depth: u8,
        tokens: &mut usize,
    ) -> CssResult<()> {
        let mut has_value = false;
        while let Some(token) = self.next(input, tokens)? {
            match token {
                Token::Semicolon if kind == ValueKind::Declaration => break,
                Token::Delim('!') if kind == ValueKind::Declaration && has_value => {
                    let priority = self.next(input, tokens)?;
                    if !matches!(priority, Some(Token::Ident(name)) if name.eq_ignore_ascii_case("important"))
                        || !matches!(self.next(input, tokens)?, Some(Token::Semicolon) | None)
                    {
                        return Err(ParseError::unexpected_token());
                    }
                    break;
                }
                Token::UnquotedUrl(value) => {
                    if !self.ids.reference_fragment(&value) {
                        return Err(ParseError::unexpected_token());
                    }
                }
                Token::Function(name) if name.eq_ignore_ascii_case("url") => {
                    parse_closed_css_block(
                        input,
                        |nested| {
                            let Some(Token::QuotedString(value)) = self.next(nested, tokens)?
                            else {
                                return Err(ParseError::unexpected_token());
                            };
                            if self.next(nested, tokens)?.is_some()
                                || !self.ids.reference_fragment(&value)
                            {
                                return Err(ParseError::unexpected_token());
                            }
                            Ok(())
                        },
                        CssError::UnclosedBlock,
                    )?;
                }
                Token::Function(_) | Token::ParenthesisBlock => {
                    if depth >= MAX_NESTING
                        || matches!(token, Token::Function(ref name) if !is_icon_paint_function(name))
                    {
                        return Err(ParseError::unexpected_token());
                    }
                    parse_closed_css_block(
                        input,
                        |nested| {
                            let mut nested_tokens = 0;
                            self.components(
                                nested,
                                ValueKind::Nested,
                                depth + 1,
                                &mut nested_tokens,
                            )
                        },
                        CssError::UnclosedBlock,
                    )?;
                }
                Token::AtKeyword(_)
                | Token::CurlyBracketBlock
                | Token::SquareBracketBlock
                | Token::Colon
                | Token::Semicolon
                | Token::Delim('!' | '\\')
                | Token::CDO
                | Token::CDC => return Err(ParseError::unexpected_token()),
                token if token.is_parse_error() => return Err(ParseError::unexpected_token()),
                _ => {}
            }
            has_value = true;
        }
        if kind == ValueKind::Declaration && !has_value {
            return Err(ParseError::unexpected_token());
        }
        Ok(())
    }

    fn next<'i>(
        &mut self,
        input: &mut Parser<'i>,
        tokens: &mut usize,
    ) -> CssResult<Option<Token<'i>>> {
        loop {
            let start = input.position();
            let token = match input.next_including_whitespace_and_comments() {
                Ok(token) => token.clone(),
                Err(error) if matches!(error.kind, BasicParseErrorKind::EndOfInput) => {
                    return Ok(None);
                }
                Err(error) => return Err(error.into()),
            };
            if tokens.is_multiple_of(CHECKPOINT_INTERVAL) {
                self.checkpoint()?;
            }
            *tokens += 1;
            let raw = input.slice_from(start);
            match &token {
                Token::WhiteSpace(_) => continue,
                Token::Comment(content) => {
                    // On an implicit EOF close the tokenizer returns the rest as comment text.
                    if raw.len() != content.len() + "/*".len() + "*/".len() {
                        return Err(ParseError::unexpected_token());
                    }
                    continue;
                }
                Token::QuotedString(_) if !self.has_unescaped_close(raw, raw.as_bytes()[0])? => {
                    return Err(ParseError::unexpected_token());
                }
                Token::UnquotedUrl(_) if !self.has_unescaped_close(raw, b')')? => {
                    return Err(ParseError::unexpected_token());
                }
                Token::Ident(name)
                | Token::Hash(name)
                | Token::IDHash(name)
                | Token::Dimension { unit: name, .. }
                    if name.ends_with('\u{FFFD}') && raw.ends_with('\\') =>
                {
                    return Err(ParseError::unexpected_token());
                }
                _ => return Ok(Some(token)),
            }
        }
    }

    fn checkpoint(&mut self) -> CssResult<()> {
        (self.checkpoint)().map_err(|error| ParseError::custom(CssError::Checkpoint(error)))
    }

    fn has_unescaped_close(&mut self, raw: &str, close: u8) -> CssResult<bool> {
        let Some((&last, before)) = raw.as_bytes().split_last() else {
            return Ok(false);
        };
        if last != close || before.is_empty() {
            return Ok(false);
        }
        // A single string or URL token can contain a long escape suffix. Keep polling
        // during the scan since the shared token predicate has no checkpoint callback.
        let mut escaped = false;
        for (index, _) in before
            .iter()
            .rev()
            .take_while(|&&byte| byte == b'\\')
            .enumerate()
        {
            if index != 0 && index.is_multiple_of(CHECKPOINT_INTERVAL) {
                self.checkpoint()?;
            }
            escaped = !escaped;
        }
        Ok(!escaped)
    }
}

fn is_safe_property(property: &str) -> bool {
    let property = property.to_ascii_lowercase();
    if property.starts_with("--") || property == "-moz-binding" {
        return false;
    }
    let property = ["-webkit-", "-moz-", "-ms-", "-o-"]
        .iter()
        .find_map(|prefix| property.strip_prefix(*prefix))
        .unwrap_or(&property);
    property != "behavior" && property != "animation" && !property.starts_with("animation-")
}

fn is_icon_paint_function(name: &str) -> bool {
    // Keep Iconify's browser paint and transforms, including CSS angle units. The resvg
    // declaration policy would also reject those units and locally scoped marker values.
    [
        "blur",
        "brightness",
        "calc",
        "circle",
        "clamp",
        "color",
        "color-mix",
        "contrast",
        "drop-shadow",
        "ellipse",
        "grayscale",
        "hsl",
        "hsla",
        "hue-rotate",
        "hwb",
        "inset",
        "invert",
        "lab",
        "lch",
        "light-dark",
        "matrix",
        "matrix3d",
        "max",
        "min",
        "oklab",
        "oklch",
        "opacity",
        "path",
        "polygon",
        "rgb",
        "rgba",
        "rotate",
        "rotatex",
        "rotatey",
        "rotatez",
        "saturate",
        "scale",
        "scalex",
        "scaley",
        "sepia",
        "skew",
        "skewx",
        "skewy",
        "translate",
        "translatex",
        "translatey",
    ]
    .iter()
    .any(|function| name.eq_ignore_ascii_case(function))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icon_registry::icon_id_scope_for_test;

    fn admits(value: &str, declarations: bool) -> bool {
        let mut ids = LocalIds::new(icon_id_scope_for_test("icon-scope"), 0).unwrap();
        admit(value, declarations, &mut ids, &mut || Ok(())).unwrap()
    }

    #[test]
    fn checks_inline_declarations_and_unsafe_property_names() {
        for value in [
            "fill red",
            "fill: /* no value */;",
            "fill:red !important blue",
            "fill:red; BEHAVIOR:none",
            r"-moz-bind\69 ng:none",
            "-webkit-animation-name:none",
            "--paint:red",
        ] {
            assert!(!admits(value, true), "{value}");
        }
        assert!(admits(
            "/* native paint */ fill:rgb(0 0 0) ! /* priority */ important; transform:rotate(15deg) scale(1 2); font-family:'Example; Sans',sans-serif;",
            true,
        ));
    }

    #[test]
    fn rejects_missing_closers_in_declarations_and_presentation_values() {
        for value in [
            "fill:rgb(0 0 0",
            "stroke-width:calc((1 + 2)",
            "font-family:'Example",
            r"font-family:'Example\'",
            "fill:red /* unfinished",
            "fill:red /*/",
            "fill:url('#unlisted'",
            "fill:url(#unlisted",
        ] {
            assert!(!admits(value, true), "{value}");
        }
        for value in ["rgb(0 0 0", "url(#unlisted", "red; blue"] {
            assert!(!admits(value, false), "{value}");
        }
        assert!(admits("rgb(0 0 0) /* fallback */", false));
        assert!(admits(r"font-family:'Example\''", true));
    }
}
