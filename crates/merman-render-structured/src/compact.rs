use std::borrow::Cow;

use merman_model::text::is_xml_1_0_char;
use merman_render_core::{
    Result,
    config::ConfigLookup,
    entities::decode_mermaid_entities_for_render_text,
    mermaid_style::{CssFontSizeContext, resolve_mermaid_font_size_px},
    paint_scene::{SceneBox, SceneColor, SceneViewport, positioned::unsupported},
    resources::OperationWorkMeter,
    root_svg::{RootViewportContext, RootViewportSpec},
};

pub(crate) fn check_presentation(
    config: &dyn ConfigLookup,
    meter: &OperationWorkMeter,
) -> Result<()> {
    if let Some(css) = config.get("themeCSS").and_then(serde_json::Value::as_str) {
        meter.charge_emit_work(css.len().div_ceil(32))?;
        if !matches!(css.trim(), "" | "{ /* ERROR: Unbalanced CSS */ }") {
            return Err(unsupported("custom theme CSS"));
        }
    }
    if let Some(look) = config.get("look").and_then(serde_json::Value::as_str) {
        meter.charge_emit_work(look.len().div_ceil(32))?;
        if !matches!(look.trim(), "classic" | "default") {
            return Err(unsupported("diagram look"));
        }
    }
    Ok(())
}

/// Resolves a CSS font-size only when it does not depend on the host SVG/document root size
/// (where browsers assume 16px while `usvg` assumes 12px).
pub(crate) fn resolve_host_independent_font_size_px(
    raw: &str,
    parent_px: Option<f64>,
) -> Option<f64> {
    let at_16 = resolve_mermaid_font_size_px(
        raw,
        CssFontSizeContext::new(parent_px.unwrap_or(16.0), 16.0),
    )?;
    let at_12 = resolve_mermaid_font_size_px(
        raw,
        CssFontSizeContext::new(parent_px.unwrap_or(12.0), 12.0),
    )?;
    ((at_16 - at_12).abs() <= 1e-9).then_some(at_16)
}

pub(crate) fn scene_viewport(
    context: &RootViewportContext<'_>,
    spec: RootViewportSpec,
    canvas: Option<SceneColor>,
) -> Result<SceneViewport> {
    let view_box = context
        .plan(spec)?
        .view_box()
        .ok_or_else(|| unsupported("family scene requires a viewBox"))?;
    Ok(SceneViewport {
        view_box: SceneBox {
            x: view_box.min_x,
            y: view_box.min_y,
            width: view_box.width,
            height: view_box.height,
        },
        width: view_box.width,
        height: view_box.height,
        canvas,
    })
}

#[cfg(any(feature = "diagram-gantt", feature = "diagram-timeline"))]
pub(crate) fn normalize_svg_text<'a>(
    text: &'a str,
    meter: &OperationWorkMeter,
) -> Result<Cow<'a, str>> {
    meter.charge_emit_work(1 + text.len().div_ceil(32))?;
    let decoded = decode_mermaid_entities_for_render_text(text);
    if decoded
        .chars()
        .any(|ch| matches!(ch, '\0'..='\u{1f}') || !is_xml_1_0_char(ch))
    {
        return Err(unsupported("family SVG text whitespace normalization"));
    }
    match decoded {
        Cow::Borrowed(borrowed) => {
            let trimmed = borrowed.trim_matches(' ');
            if !trimmed.contains("  ") {
                return Ok(Cow::Borrowed(trimmed));
            }
            Ok(Cow::Owned(collapse_spaces(trimmed)))
        }
        Cow::Owned(owned) => {
            let trimmed = owned.trim_matches(' ');
            if !trimmed.contains("  ") {
                if trimmed.len() == owned.len() {
                    return Ok(Cow::Owned(owned));
                }
                return Ok(Cow::Owned(trimmed.to_owned()));
            }
            Ok(Cow::Owned(collapse_spaces(trimmed)))
        }
    }
}

#[cfg(any(feature = "diagram-gantt", feature = "diagram-timeline"))]
fn collapse_spaces(trimmed: &str) -> String {
    let mut collapsed = String::with_capacity(trimmed.len());
    let mut prev_space = false;
    for ch in trimmed.chars() {
        if ch == ' ' {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(ch);
            prev_space = false;
        }
    }
    collapsed
}

pub(crate) fn normalize_metadata<'a>(
    value: Option<&'a str>,
    meter: &OperationWorkMeter,
) -> Result<Option<Cow<'a, str>>> {
    let Some(value) = value.filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    meter.charge_emit_work(1 + value.len().div_ceil(32))?;
    let decoded = decode_mermaid_entities_for_render_text(value);
    if decoded.chars().all(is_xml_1_0_char) {
        Ok(Some(decoded).filter(|text| !text.is_empty()))
    } else {
        let filtered: String = decoded.chars().filter(|&ch| is_xml_1_0_char(ch)).collect();
        Ok((!filtered.is_empty()).then_some(Cow::Owned(filtered)))
    }
}

pub(crate) fn contains_markup(text: &str, allow_line_breaks: bool) -> bool {
    let Some((before_last_close, _)) = text.rsplit_once('>') else {
        return false;
    };
    before_last_close.match_indices('<').any(|(offset, _)| {
        let rest = &text[offset + 1..];
        if allow_line_breaks
            && ["br>", "br/>", "br />"]
                .iter()
                .any(|tag| rest.starts_with(tag))
        {
            return false;
        }
        let tag = rest.strip_prefix('/').unwrap_or(rest);
        tag.starts_with(|ch: char| ch.is_ascii_alphabetic() || matches!(ch, '!' | '?'))
    })
}

#[cfg(test)]
pub(crate) struct CancellingMeasurer<'a>(pub &'a merman_model::OperationControl);

#[cfg(test)]
impl merman_render_core::text::TextMeasurer for CancellingMeasurer<'_> {
    fn measure(
        &self,
        text: &str,
        style: &merman_render_core::text::TextStyle,
    ) -> merman_render_core::text::TextMetrics {
        self.0.cancel();
        merman_render_core::text::DeterministicTextMeasurer::default().measure(text, style)
    }
}
