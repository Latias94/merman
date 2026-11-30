//! Native projection of the ordinary Flowchart container palette.

use std::{borrow::Cow, ops::Range};

use cssparser::{Parser, Token};
use merman_model::OperationPhase;
use merman_render_core::{
    Result,
    resources::{OperationWorkMeter, ResourceLimitPhase},
    svg_scan::{
        CssXmlLocation, SvgTagScanner, XmlCssSource, find_with_checkpoints, start_tag_name,
    },
};

const BROWSER_CLUSTER: &str = ":not(.swimlane)";
const NATIVE_CLUSTER: &str = r#"[data-et="cluster"]"#;

#[doc(hidden)]
pub fn lower_flowchart_palette_selectors<'a>(
    svg: Cow<'a, str>,
    id: &str,
    work_meter: &OperationWorkMeter,
) -> Result<Cow<'a, str>> {
    let mut checkpoint = || -> Result<()> {
        work_meter.checkpoint(OperationPhase::Postprocess)?;
        Ok(())
    };
    let mut scanner = SvgTagScanner::new(&svg);
    // The family stylesheet precedes the rendering body and any embedded asset styles.
    let style = loop {
        let Some(tag) = scanner.next_with_checkpoints(&mut checkpoint)? else {
            return Ok(svg);
        };
        if start_tag_name(tag.raw()) == Some("style") && !tag.is_self_closing() {
            break tag;
        }
    };
    let Some(end) = scanner.matching_end_with_checkpoints(style, &mut checkpoint)? else {
        return Ok(svg);
    };
    let start = style.end();
    let serialized = &svg[start..end.start()];
    if find_with_checkpoints(serialized, BROWSER_CLUSTER, &mut checkpoint)?.is_none() {
        return Ok(svg);
    }
    let Some(source) = XmlCssSource::new(serialized, CssXmlLocation::Stylesheet, &mut checkpoint)?
    else {
        return Ok(svg);
    };

    let logical_edits = {
        let css = source.logical();
        let mut parser = Parser::new(css);
        let mut edits = Vec::new();
        loop {
            checkpoint()?;
            let Ok(token) = parser.next() else { break };
            if matches!(token, Token::IDHash(name) if name.as_ref() == id)
                && let Some(edit) = palette_cluster_negation(css, parser.position().byte_index())
            {
                edits.push(edit);
            }
        }
        edits
    };
    let mut edits = Vec::new();
    source.visit_source_spans(&logical_edits, &mut checkpoint, |_, range| {
        if &serialized[range.clone()] == BROWSER_CLUSTER {
            edits.push(start + range.start..start + range.end);
        }
    })?;
    if edits.is_empty() {
        return Ok(svg);
    }

    let projected_bytes = edits
        .len()
        .checked_mul(NATIVE_CLUSTER.len() - BROWSER_CLUSTER.len())
        .and_then(|extra| svg.len().checked_add(extra))
        .ok_or_else(|| {
            work_meter.terminate_svg_byte_count_overflow(
                ResourceLimitPhase::SvgPostprocess,
                OperationPhase::Postprocess,
            )
        })?;
    work_meter.preflight_svg_byte_count(
        projected_bytes,
        ResourceLimitPhase::SvgPostprocess,
        OperationPhase::Postprocess,
    )?;
    let mut output = String::with_capacity(projected_bytes);
    let mut cursor = 0;
    for edit in edits {
        checkpoint()?;
        output.push_str(&svg[cursor..edit.start]);
        output.push_str(NATIVE_CLUSTER);
        cursor = edit.end;
    }
    output.push_str(&svg[cursor..]);
    checkpoint()?;
    Ok(Cow::Owned(output))
}

fn palette_cluster_negation(css: &str, scope_end: usize) -> Option<Range<usize>> {
    let after_scope = css[scope_end..].strip_prefix(r#" [data-look=""#)?;
    let (look, after_look) = after_scope.split_once('"')?;
    let (slot, after_slot) = after_look
        .strip_prefix(r#"][data-color-id="color-"#)?
        .split_once('"')?;
    let cluster = after_slot.strip_prefix("].cluster")?;
    if look.is_empty()
        || !look
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        || slot.is_empty()
        || !slot.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let shape = cluster.strip_prefix(BROWSER_CLUSTER)?;
    if !shape.starts_with(" rect{") && !shape.starts_with(" path{") {
        return None;
    }
    let start = css.len() - cluster.len();
    Some(start..start + BROWSER_CLUSTER.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flowchart_palette_projection_only_changes_ordinary_container_selectors() {
        let svg = r##"<svg id="flow"><style>#flow [data-look="neo"][data-color-id="color-0"].cluster:not(.swimlane) rect{stroke:red}#flow [data-look="neo"][data-color-id="color-0"].cluster:not(.swimlane) path{stroke:red}#flow .label:not(.swimlane){fill:red}#other [data-look="neo"][data-color-id="color-0"].cluster:not(.swimlane) path{stroke:blue}</style><style>#flow [data-look="neo"][data-color-id="color-0"].cluster:not(.swimlane) rect{stroke:green}</style></svg>"##;
        let meter = OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        let output = lower_flowchart_palette_selectors(Cow::Borrowed(svg), "flow", &meter).unwrap();
        assert_eq!(output, svg.replacen(BROWSER_CLUSTER, NATIVE_CLUSTER, 2));
        let again =
            lower_flowchart_palette_selectors(Cow::Borrowed(&output), "flow", &meter).unwrap();
        assert_eq!(again, output);
    }
}
