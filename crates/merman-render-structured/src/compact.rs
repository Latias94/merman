use merman_render_core::{
    Result,
    config::ConfigLookup,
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
        if !css.trim().is_empty() {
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

pub(crate) fn check_text(text: &str, meter: &OperationWorkMeter) -> Result<()> {
    meter.charge_emit_work(1 + text.len().div_ceil(32))?;
    if text.starts_with(' ')
        || text.ends_with(' ')
        || text.contains("  ")
        || text
            .chars()
            .any(|ch| matches!(ch, '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}'))
    {
        return Err(unsupported("family SVG text whitespace normalization"));
    }
    Ok(())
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
