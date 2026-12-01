//! Native projection of the ordinary Flowchart container palette.

use std::{borrow::Cow, ops::Range};

use cssparser::{Parser, Token};
use merman_model::OperationPhase;
use merman_render_core::{
    Result,
    resources::{OperationWorkMeter, ResourceLimitPhase},
    svg_css::escape_css_identifier,
    svg_scan::{
        CssXmlLocation, SvgTagScanner, XmlCssSource, find_with_checkpoints, start_tag_name,
    },
};

const BROWSER_CLUSTER: &str = ":not(.swimlane)";
const NATIVE_CLUSTER: &str = r#"[data-et="cluster"]"#;
const DEAD_SWIMLANE_PSEUDO_SELECTORS: [&str; 2] = [":nth-of-type(2)", ":first-of-type"];

#[derive(Clone, Copy)]
enum PaletteEditKind {
    ReplaceCluster,
    DropDeadSwimlaneRule,
}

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
    let has_candidate = find_with_checkpoints(serialized, BROWSER_CLUSTER, &mut checkpoint)?
        .is_some()
        || find_with_checkpoints(
            serialized,
            DEAD_SWIMLANE_PSEUDO_SELECTORS[0],
            &mut checkpoint,
        )?
        .is_some()
        || find_with_checkpoints(
            serialized,
            DEAD_SWIMLANE_PSEUDO_SELECTORS[1],
            &mut checkpoint,
        )?
        .is_some();
    if !has_candidate {
        return Ok(svg);
    }
    let Some(source) = XmlCssSource::new(serialized, CssXmlLocation::Stylesheet, &mut checkpoint)?
    else {
        return Ok(svg);
    };

    let escaped_id = escape_css_identifier(id);
    let logical_edits = {
        let css = source.logical();
        let mut parser = Parser::new(css);
        let mut edits: Vec<(Range<usize>, PaletteEditKind)> = Vec::new();
        let mut covered_until = 0usize;
        loop {
            checkpoint()?;
            let Ok(token) = parser.next() else { break };
            if matches!(token, Token::IDHash(name) if name.as_ref() == id) {
                let scope_end = parser.position().byte_index();
                if scope_end <= covered_until {
                    continue;
                }
                if let Some(edit) = palette_cluster_negation(css, scope_end) {
                    covered_until = edit.end;
                    edits.push((edit, PaletteEditKind::ReplaceCluster));
                } else if let Some(edit) =
                    palette_dead_swimlane_pseudo_rule(css, scope_end, &escaped_id)
                {
                    covered_until = edit.end;
                    edits.push((edit, PaletteEditKind::DropDeadSwimlaneRule));
                }
            }
        }
        edits
    };
    let logical_ranges: Vec<Range<usize>> = logical_edits
        .iter()
        .map(|(range, _)| range.clone())
        .collect();
    let mut edits: Vec<(Range<usize>, PaletteEditKind)> = Vec::new();
    source.visit_source_spans(&logical_ranges, &mut checkpoint, |index, range| {
        let kind = logical_edits[index].1;
        let accept = match kind {
            PaletteEditKind::ReplaceCluster => &serialized[range.clone()] == BROWSER_CLUSTER,
            PaletteEditKind::DropDeadSwimlaneRule => true,
        };
        if accept {
            edits.push((start + range.start..start + range.end, kind));
        }
    })?;
    if edits.is_empty() {
        return Ok(svg);
    }

    let mut projected_bytes = svg.len();
    for (range, kind) in &edits {
        match kind {
            PaletteEditKind::ReplaceCluster => {
                projected_bytes = projected_bytes
                    .checked_add(NATIVE_CLUSTER.len() - BROWSER_CLUSTER.len())
                    .ok_or_else(|| {
                        work_meter.terminate_svg_byte_count_overflow(
                            ResourceLimitPhase::SvgPostprocess,
                            OperationPhase::Postprocess,
                        )
                    })?;
            }
            PaletteEditKind::DropDeadSwimlaneRule => {
                projected_bytes = projected_bytes.saturating_sub(range.len());
            }
        }
    }
    work_meter.preflight_svg_byte_count(
        projected_bytes,
        ResourceLimitPhase::SvgPostprocess,
        OperationPhase::Postprocess,
    )?;
    let mut output = String::with_capacity(projected_bytes);
    let mut cursor = 0;
    for (edit, kind) in edits {
        checkpoint()?;
        output.push_str(&svg[cursor..edit.start]);
        if matches!(kind, PaletteEditKind::ReplaceCluster) {
            output.push_str(NATIVE_CLUSTER);
        }
        cursor = edit.end;
    }
    output.push_str(&svg[cursor..]);
    checkpoint()?;
    Ok(Cow::Owned(output))
}

fn parse_palette_prefix<'a>(css: &'a str, scope_end: usize) -> Option<(&'a str, &'a str, &'a str)> {
    let after_scope = css[scope_end..].strip_prefix(r#" [data-look=""#)?;
    let (look, after_look) = after_scope.split_once('"')?;
    let (slot, after_slot) = after_look
        .strip_prefix(r#"][data-color-id="color-"#)?
        .split_once('"')?;
    if look.is_empty()
        || !look
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        || slot.is_empty()
        || !slot.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    Some((look, slot, after_slot.strip_prefix(']')?))
}

fn palette_cluster_negation(css: &str, scope_end: usize) -> Option<Range<usize>> {
    let (_, _, after_bracket) = parse_palette_prefix(css, scope_end)?;
    let cluster = after_bracket.strip_prefix(".cluster")?;
    let shape = cluster.strip_prefix(BROWSER_CLUSTER)?;
    if !shape.starts_with(" rect{") && !shape.starts_with(" path{") {
        return None;
    }
    let start = css.len() - cluster.len();
    Some(start..start + BROWSER_CLUSTER.len())
}

fn palette_dead_swimlane_pseudo_rule(
    css: &str,
    scope_end: usize,
    escaped_id: &str,
) -> Option<Range<usize>> {
    let rule_start = scope_end.checked_sub(1 + escaped_id.len())?;
    if css.as_bytes().get(rule_start) != Some(&b'#')
        || css.get(rule_start + 1..scope_end) != Some(escaped_id)
    {
        return None;
    }
    let (look, slot, after_bracket) = parse_palette_prefix(css, scope_end)?;
    let after_title = after_bracket.strip_prefix(".swimlane.cluster .swimlane-title path")?;
    let (pseudo, rest) = DEAD_SWIMLANE_PSEUDO_SELECTORS
        .into_iter()
        .find_map(|pseudo| after_title.strip_prefix(pseudo).map(|rest| (pseudo, rest)))?;
    let rest = rest.strip_prefix(",#")?;
    let rest = rest.strip_prefix(escaped_id)?;
    let rest = rest.strip_prefix(r#" [data-look=""#)?;
    let rest = rest.strip_prefix(look)?;
    let rest = rest.strip_prefix(r#""][data-color-id="color-"#)?;
    let rest = rest.strip_prefix(slot)?;
    let rest = rest.strip_prefix(r#""].swimlane.cluster .swimlane-body path"#)?;
    let rest = rest.strip_prefix(pseudo)?;
    if !rest.starts_with('{') {
        return None;
    }
    let block_start = css.len() - rest.len();
    let mut block_parser = Parser::new(&css[block_start..]);
    block_parser.expect_curly_bracket_block().ok()?;
    block_parser
        .parse_nested_block(|nested| {
            while nested.next().is_ok() {}
            Ok::<_, cssparser::ParseError<()>>(())
        })
        .ok()?;
    let block_end = block_start + block_parser.position().byte_index();
    if css.as_bytes().get(block_end.checked_sub(1)?) != Some(&b'}') {
        return None;
    }
    Some(rule_start..block_end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flowchart_palette_projection_only_changes_ordinary_container_selectors() {
        let svg = r##"<svg id="flow"><style>#flow [data-look="neo"][data-color-id="color-0"].cluster:not(.swimlane) rect{stroke:red}#flow [data-look="neo"][data-color-id="color-0"].cluster:not(.swimlane) path{stroke:red}#flow [data-look="neo"][data-color-id="color-0"].swimlane.cluster .swimlane-title path:nth-of-type(2),#flow [data-look="neo"][data-color-id="color-0"].swimlane.cluster .swimlane-body path:nth-of-type(2){stroke:red;}#flow [data-look="neo"][data-color-id="color-0"].swimlane.cluster .swimlane-title path:first-of-type,#flow [data-look="neo"][data-color-id="color-0"].swimlane.cluster .swimlane-body path:first-of-type{stroke:pink;}#flow .label:not(.swimlane){fill:red}#other [data-look="neo"][data-color-id="color-0"].cluster:not(.swimlane) path{stroke:blue}</style><style>#flow [data-look="neo"][data-color-id="color-0"].cluster:not(.swimlane) rect{stroke:green}</style></svg>"##;
        let expected = r##"<svg id="flow"><style>#flow [data-look="neo"][data-color-id="color-0"].cluster[data-et="cluster"] rect{stroke:red}#flow [data-look="neo"][data-color-id="color-0"].cluster[data-et="cluster"] path{stroke:red}#flow .label:not(.swimlane){fill:red}#other [data-look="neo"][data-color-id="color-0"].cluster:not(.swimlane) path{stroke:blue}</style><style>#flow [data-look="neo"][data-color-id="color-0"].cluster:not(.swimlane) rect{stroke:green}</style></svg>"##;
        let meter = OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        let output = lower_flowchart_palette_selectors(Cow::Borrowed(svg), "flow", &meter).unwrap();
        assert_eq!(output, expected);
        assert!(!output.contains(":nth-of-type"));
        assert!(!output.contains(":first-of-type"));
        let again =
            lower_flowchart_palette_selectors(Cow::Borrowed(&output), "flow", &meter).unwrap();
        assert_eq!(again, output);
    }
}
