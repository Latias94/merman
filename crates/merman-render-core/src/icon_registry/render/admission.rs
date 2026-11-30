//! Admission for the assembled icon SVG, during its existing terminal XML walk.

use crate::{
    Error, Result, svg_safety::inline_raster_url, svg_xml::SvgXmlVisitor,
    xml_namespace::XLINK_NAMESPACE,
};
use cssparser::{ParseError, Parser, Token};
use data_url::forgiving_base64::DecodeError;
use quick_xml::name::ResolveResult;
use std::borrow::Cow;

pub(super) struct IconSvgAdmission;

impl SvgXmlVisitor for IconSvgAdmission {
    type Attributes<'xml> = (&'xml str, Option<&'static str>);
    type Element = Option<&'static str>;

    fn begin<'xml>(
        &mut self,
        local_name: &'xml str,
        is_svg: bool,
    ) -> Option<Self::Attributes<'xml>> {
        Some((
            local_name,
            (!(is_svg && is_icon_element(local_name)))
                .then_some("icon SVG contains an unsupported element"),
        ))
    }

    fn attribute<'xml>(
        &mut self,
        attributes: &mut Self::Attributes<'xml>,
        namespace: ResolveResult<'_>,
        name: &str,
        value: Cow<'xml, str>,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        let (element, violation) = attributes;
        if violation.is_some() {
            return Ok(());
        }
        // Match local names across namespaces while admitting only SVG and XLink hrefs.
        *violation = match name {
            "href" if !admit_href(element, namespace, &value, checkpoint)? => {
                Some("icon SVG references a resource outside its image or fragment policy")
            }
            "action" | "attributionsrc" | "base" | "cite" | "data" | "formaction" | "ping"
            | "poster" | "src" | "srcset" | "target" => {
                Some("icon SVG contains an unsupported resource or navigation attribute")
            }
            "background" | "background-image" | "clip-path" | "color-profile" | "cursor"
            | "fill" | "filter" | "marker" | "marker-end" | "marker-mid" | "marker-start"
            | "mask" | "stroke" | "style"
                if !admit_css_value(&value, checkpoint)? =>
            {
                Some("icon SVG contains a CSS value outside its local paint policy")
            }
            name if name
                .get(..2)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("on")) =>
            {
                Some("icon SVG contains an event attribute")
            }
            _ => None,
        };
        Ok(())
    }

    fn finish(&mut self, (_, violation): Self::Attributes<'_>) -> Self::Element {
        violation
    }

    fn element(&mut self, violation: Self::Element, _depth: usize) -> Result<()> {
        if let Some(message) = violation {
            return Err(Error::invalid_icon_output(message));
        }
        Ok(())
    }
}

fn is_icon_element(name: &str) -> bool {
    matches!(
        name,
        "svg"
            | "g"
            | "defs"
            | "desc"
            | "title"
            | "metadata"
            | "switch"
            | "symbol"
            | "use"
            | "circle"
            | "ellipse"
            | "line"
            | "path"
            | "polygon"
            | "polyline"
            | "rect"
            | "text"
            | "textPath"
            | "tspan"
            | "image"
            | "clipPath"
            | "mask"
            | "marker"
            | "pattern"
            | "linearGradient"
            | "radialGradient"
            | "stop"
            | "filter"
            | "feBlend"
            | "feColorMatrix"
            | "feComponentTransfer"
            | "feComposite"
            | "feConvolveMatrix"
            | "feDiffuseLighting"
            | "feDisplacementMap"
            | "feDistantLight"
            | "feDropShadow"
            | "feFlood"
            | "feFuncA"
            | "feFuncB"
            | "feFuncG"
            | "feFuncR"
            | "feGaussianBlur"
            | "feImage"
            | "feMerge"
            | "feMergeNode"
            | "feMorphology"
            | "feOffset"
            | "fePointLight"
            | "feSpecularLighting"
            | "feSpotLight"
            | "feTile"
            | "feTurbulence"
    )
}

fn admit_href(
    element: &str,
    namespace: ResolveResult<'_>,
    value: &str,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<bool> {
    if !matches!(namespace, ResolveResult::Unbound)
        && !matches!(namespace, ResolveResult::Bound(ns) if ns.as_ref() == XLINK_NAMESPACE)
    {
        return Ok(false);
    }
    if matches!(
        element,
        "feImage" | "filter" | "linearGradient" | "pattern" | "radialGradient" | "textPath" | "use"
    ) && is_local_fragment(value)
    {
        return Ok(true);
    }
    if !matches!(element, "image" | "feImage") {
        return Ok(false);
    }

    // The XML visitor already decoded this value. Use the raster parser on those bytes directly.
    checkpoint()?;
    let raster = inline_raster_url(value);
    checkpoint()?;
    let Some(raster) = raster else {
        return Ok(false);
    };
    let mut decoded_bytes = 0;
    let decoded = raster.decode(|chunk| {
        let previous = decoded_bytes;
        decoded_bytes += chunk.len();
        if previous / 4096 != decoded_bytes / 4096 {
            checkpoint()?;
        }
        Ok(())
    });
    checkpoint()?;
    match decoded {
        Ok(_) => Ok(decoded_bytes != 0),
        Err(DecodeError::InvalidBase64(_)) => Ok(false),
        Err(DecodeError::WriteError(error)) => Err(error),
    }
}

fn is_local_fragment(value: &str) -> bool {
    value
        .trim_ascii()
        .strip_prefix('#')
        .is_some_and(|fragment| !fragment.is_empty())
}

fn admit_css_value(value: &str, checkpoint: &mut dyn FnMut() -> Result<()>) -> Result<bool> {
    checkpoint()?;
    let admitted = admit_css_tokens(&mut Parser::new(value), 0, checkpoint)?;
    checkpoint()?;
    Ok(admitted)
}

fn admit_css_tokens(
    input: &mut Parser<'_>,
    depth: u8,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<bool> {
    if depth > 64 {
        return Ok(false);
    }
    let mut tokens = 0;
    while let Ok(token) = input.next_including_whitespace().cloned() {
        if tokens % 256 == 0 {
            checkpoint()?;
        }
        tokens += 1;
        match token {
            Token::UnquotedUrl(url) => {
                if !is_local_fragment(&url) {
                    return Ok(false);
                }
            }
            Token::Function(name) if name.eq_ignore_ascii_case("url") => {
                let local = input.parse_nested_block(|nested| {
                    let value = nested.expect_string_cloned()?;
                    nested.expect_exhausted()?;
                    Ok::<_, ParseError<()>>(is_local_fragment(&value))
                });
                if !matches!(local, Ok(true)) {
                    return Ok(false);
                }
            }
            Token::Function(name) if !is_icon_paint_function(&name) => return Ok(false),
            Token::Function(_) | Token::ParenthesisBlock => {
                let nested = input.parse_nested_block(|nested| {
                    Ok::<_, ParseError<()>>(admit_css_tokens(nested, depth + 1, checkpoint))
                });
                if !nested.unwrap_or(Ok(false))? {
                    return Ok(false);
                }
            }
            Token::AtKeyword(_) | Token::CurlyBracketBlock | Token::SquareBracketBlock => {
                return Ok(false);
            }
            token if token.is_parse_error() => return Ok(false),
            _ => {}
        }
    }
    Ok(true)
}

fn is_icon_paint_function(name: &str) -> bool {
    // Functions for SVG colors, arithmetic, geometry, and filters. Resource-bearing values
    // are handled above, including when nested in an otherwise admitted function.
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
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};
    use crate::svg_xml::visit_well_formed_svg_with_controls;
    use merman_model::{OperationControl, OperationPhase};

    #[test]
    fn terminal_icon_grammar_rejects_non_paint_elements() {
        for body in [
            "<a/>",
            "<animate/>",
            "<style>.shape { fill: currentColor }</style>",
            "<foreignObject/>",
        ] {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
            assert!(matches!(
                visit_well_formed_svg_with_controls(
                    &svg,
                    &mut || Ok(()),
                    &mut |_, _| Ok(()),
                    &mut IconSvgAdmission
                ),
                Err(Error::InvalidIconOutput { .. })
            ));
        }
    }

    #[test]
    fn icon_paint_probe_preserves_nested_checkpoint_error() {
        let control = OperationControl::new();
        control.cancel_after_checkpoints(2);
        let meter = OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control,
        );
        let result = admit_css_value("stroke-width:calc(1 + 2)", &mut || {
            meter
                .checkpoint(OperationPhase::Postprocess)
                .map_err(Into::into)
        });
        let Err(Error::Cancelled(error)) = result else {
            panic!("icon paint admission must return the operation terminal");
        };
        assert_eq!(error.phase, OperationPhase::Postprocess);
        assert!(meter.checkpoint(OperationPhase::Emit).is_err());
    }
}
