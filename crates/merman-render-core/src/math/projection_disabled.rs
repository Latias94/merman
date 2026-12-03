use std::borrow::Cow;
use std::ops::Range;

use merman_model::family::DiagramFamilyId;
use merman_model::operation::OperationPhase;
use quick_xml::XmlVersion;
use quick_xml::escape::resolve_xml_entity;
use quick_xml::events::Event;
use quick_xml::name::{Namespace, ResolveResult};
use quick_xml::reader::NsReader;

use super::{
    LEGACY_NATIVE_ATTRIBUTE, NATIVE_ATTRIBUTE, PREPARED_MATH_FALLBACK_ATTRIBUTE,
    PREPARED_MATH_OCCURRENCE_ATTRIBUTE, PreparedMathEvidenceLease, projection_error,
};
use crate::Result;
use crate::resources::OperationWorkMeter;
use crate::svg_output::{BoundedSvgOutput, SvgOutput};
use crate::svg_scan::{checkpoint_loop, next_svg_quoted_attr_with_checkpoints};
use crate::svg_xml::{SVG_NAMESPACE, SvgXmlVisitor, visit_well_formed_svg_with_controls};

struct DisabledFallbackFrame {
    is_foreign_object: bool,
    is_switch: bool,
    in_non_rendered: bool,
    in_svg_text: bool,
    in_foreign_object: bool,
    in_nested_svg: bool,
    allows_text: bool,
    legacy_attr_range: Option<Range<usize>>,
    has_readable_text: bool,
    switch_has_text_fallback: bool,
    pending_legacy_in_foreign_object: Vec<Range<usize>>,
}

fn is_non_rendered_element(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "style" | "script" | "title" | "desc" | "metadata" | "defs" | "template"
    )
}

pub fn fallback_unavailable_math<'a>(
    svg: Cow<'a, str>,
    evidence: Option<&PreparedMathEvidenceLease>,
    work: &OperationWorkMeter,
) -> Result<(Cow<'a, str>, bool)> {
    if evidence.is_some_and(|evidence| {
        evidence
            .entries()
            .iter()
            .any(|entry| entry.projection_fingerprint().is_none())
    }) {
        return Err(projection_error(
            "prepared math requires compiled SVG math projection",
        ));
    }
    if !svg.contains(LEGACY_NATIVE_ATTRIBUTE) {
        return Ok((svg, false));
    }
    let mut checkpoint = || {
        work.checkpoint(OperationPhase::Postprocess)
            .map_err(crate::Error::from)
    };
    checkpoint()?;
    let mut reader = NsReader::from_str(&svg);
    reader.config_mut().enable_all_checks(true);

    let mut stack: Vec<DisabledFallbackFrame> = Vec::new();
    let mut root_svg_unbound = false;
    let mut edits: Vec<Range<usize>> = Vec::new();
    let mut event_index = 0usize;

    loop {
        checkpoint_loop(event_index, &mut checkpoint)?;
        event_index = event_index.saturating_add(1);
        let event_start = reader.buffer_position() as usize;
        let event = reader
            .read_event()
            .map_err(|error| projection_error(format!("malformed math SVG: {error}")))?;
        let event_end = reader.buffer_position() as usize;

        match event {
            Event::Start(element) | Event::Empty(element) => {
                let is_empty = svg[event_start..event_end].trim_end().ends_with("/>");
                let (ns, local) = reader.resolver().resolve_element(element.name());
                let local_name = local.as_ref();
                if stack.is_empty() {
                    root_svg_unbound = matches!(ns, ResolveResult::Unbound);
                }
                let is_svg = match ns {
                    ResolveResult::Bound(Namespace(uri)) => uri == SVG_NAMESPACE,
                    ResolveResult::Unbound => root_svg_unbound,
                    ResolveResult::Unknown(_) => false,
                };
                let mut legacy_attr_range = None;
                for (attr_index, attribute) in element.attributes().enumerate() {
                    checkpoint_loop(attr_index, &mut checkpoint)?;
                    let attribute = attribute.map_err(|error| {
                        projection_error(format!("malformed math SVG: {error}"))
                    })?;
                    let (attr_ns, attr_local) = reader.resolver().resolve_attribute(attribute.key);
                    if matches!(attr_ns, ResolveResult::Unbound)
                        && attr_local.as_ref() == LEGACY_NATIVE_ATTRIBUTE
                        && attribute
                            .normalized_value(XmlVersion::Implicit1_0)
                            .is_ok_and(|value| value == "unavailable")
                    {
                        let raw_slice = &svg[event_start..event_end];
                        let tag_rel = raw_slice.find('<').unwrap_or(0);
                        let raw_tag = &raw_slice[tag_rel..];
                        let tag_base = event_start + tag_rel;
                        let mut offset = 0usize;
                        while let Some(scanned) =
                            next_svg_quoted_attr_with_checkpoints(raw_tag, offset, &mut checkpoint)?
                        {
                            offset = scanned.full_end;
                            if &raw_tag[scanned.name_start..scanned.name_end]
                                == LEGACY_NATIVE_ATTRIBUTE
                            {
                                legacy_attr_range = Some(
                                    tag_base + scanned.full_start..tag_base + scanned.full_end,
                                );
                                break;
                            }
                        }
                    }
                }

                let parent = stack.last();
                let in_non_rendered = parent.is_some_and(|frame| frame.in_non_rendered)
                    || is_non_rendered_element(local_name);
                let is_foreign_object = is_svg && local_name == "foreignObject";
                let is_switch = is_svg && local_name == "switch";
                let is_svg_text = is_svg && local_name == "text";
                let in_nested_svg = parent.is_some_and(|frame| frame.in_nested_svg)
                    || (!stack.is_empty() && is_svg && local_name == "svg");
                let in_svg_text = parent.is_some_and(|frame| frame.in_svg_text) || is_svg_text;
                let in_foreign_object =
                    is_foreign_object || parent.is_some_and(|frame| frame.in_foreign_object);
                let allows_text = !in_non_rendered
                    && (in_svg_text
                        || (in_foreign_object && !in_nested_svg && (!is_svg || is_foreign_object)));

                let frame = DisabledFallbackFrame {
                    is_foreign_object,
                    is_switch,
                    in_non_rendered,
                    in_nested_svg,
                    in_svg_text,
                    in_foreign_object,
                    allows_text,
                    legacy_attr_range,
                    has_readable_text: false,
                    switch_has_text_fallback: false,
                    pending_legacy_in_foreign_object: Vec::new(),
                };
                if is_empty {
                    finish_frame(frame, &mut stack, &mut edits)?;
                } else {
                    stack.push(frame);
                }
            }
            Event::End(_) => {
                if let Some(frame) = stack.pop() {
                    finish_frame(frame, &mut stack, &mut edits)?;
                }
            }
            Event::Text(text) => {
                let content = text.xml10_content();
                if !content.trim().is_empty() {
                    mark_readable_text(&mut stack);
                }
            }
            Event::CData(cdata) => {
                if !cdata.trim().is_empty() {
                    mark_readable_text(&mut stack);
                }
            }
            Event::GeneralRef(reference) => {
                let is_non_whitespace = if let Ok(Some(ch)) = reference.resolve_char_ref() {
                    !ch.is_whitespace()
                } else if let Some(resolved) = resolve_xml_entity(reference.as_ref()) {
                    !resolved.trim().is_empty()
                } else {
                    false
                };
                if is_non_whitespace {
                    mark_readable_text(&mut stack);
                }
            }
            Event::Eof => break,
            Event::Comment(_) | Event::Decl(_) | Event::PI(_) | Event::DocType(_) => {}
        }
    }

    if edits.is_empty() {
        return Ok((svg, false));
    }
    edits.sort_unstable_by_key(|range| range.start);
    let mut output = BoundedSvgOutput::new(work);
    let mut cursor = 0usize;
    for (index, range) in edits.into_iter().enumerate() {
        checkpoint_loop(index, &mut checkpoint)?;
        if range.start < cursor {
            continue;
        }
        output.push_str(&svg[cursor..range.start]);
        cursor = range.end;
    }
    output.push_str(&svg[cursor..]);
    Ok((Cow::Owned(output.finish()?), true))
}

fn mark_readable_text(stack: &mut [DisabledFallbackFrame]) {
    let Some(top) = stack.last() else {
        return;
    };
    if !top.allows_text {
        return;
    }
    let in_svg_text = top.in_svg_text;
    let mut saw_foreign_object = false;
    for frame in stack.iter_mut().rev() {
        if frame.is_foreign_object {
            saw_foreign_object = true;
        }
        if !frame.in_non_rendered {
            frame.has_readable_text = true;
        }
        if frame.is_switch && in_svg_text && !saw_foreign_object {
            frame.switch_has_text_fallback = true;
        }
    }
}

fn finish_frame(
    frame: DisabledFallbackFrame,
    stack: &mut [DisabledFallbackFrame],
    edits: &mut Vec<Range<usize>>,
) -> Result<()> {
    if let Some(range) = frame.legacy_attr_range {
        if frame.has_readable_text {
            edits.push(range);
        } else if !frame.in_non_rendered
            && let Some(switch_index) = if frame.is_foreign_object {
                stack
                    .last()
                    .filter(|parent| parent.is_switch)
                    .map(|_| stack.len() - 1)
            } else {
                enclosing_switch_for_foreign_object(stack)
            }
        {
            stack[switch_index]
                .pending_legacy_in_foreign_object
                .push(range);
        } else {
            return Err(projection_error(
                "browser-only math has no readable source-text fallback",
            ));
        }
    }
    if frame.is_switch && !frame.pending_legacy_in_foreign_object.is_empty() {
        if frame.switch_has_text_fallback {
            edits.extend(frame.pending_legacy_in_foreign_object);
        } else {
            return Err(projection_error(
                "browser-only math has no readable source-text fallback",
            ));
        }
    }
    Ok(())
}

fn enclosing_switch_for_foreign_object(stack: &[DisabledFallbackFrame]) -> Option<usize> {
    for (index, frame) in stack.iter().enumerate().rev() {
        if frame.is_foreign_object {
            if index > 0 && stack[index - 1].is_switch {
                return Some(index - 1);
            }
            return None;
        }
    }
    None
}

/// Checks the math projection boundary when the native projector is not compiled.
pub fn project_prepared_math_with_checkpoints(
    svg: &str,
    family_id: Option<DiagramFamilyId>,
    evidence: Option<&PreparedMathEvidenceLease>,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<String> {
    let mut claims = MathProjectionClaims::default();
    visit_well_formed_svg_with_controls(svg, checkpoint, &mut |_, _| Ok(()), &mut claims)?;
    if claims.browser_only {
        return Err(projection_error(
            "browser-only math has no renderer-owned native projection",
        ));
    }
    if claims.declined_fallback {
        return Err(projection_error(
            "prepared-math occurrence is marked native-unavailable",
        ));
    }
    let evidence = evidence.filter(|evidence| !evidence.is_empty());
    if claims.prepared_browser {
        if !matches!(
            family_id,
            Some(
                DiagramFamilyId::FLOWCHART
                    | DiagramFamilyId::AGENTFLOW
                    | DiagramFamilyId::SWIMLANE
                    | DiagramFamilyId::SEQUENCE
                    | DiagramFamilyId::USECASE
                    | DiagramFamilyId::CLASS
                    | DiagramFamilyId::MINDMAP
            )
        ) {
            return Err(projection_error(
                "prepared math requires renderer-owned family metadata",
            ));
        }
        if evidence.is_none() {
            return Err(projection_error(
                "prepared math requires renderer-owned occurrence evidence",
            ));
        }
    }
    if let Some(evidence) = evidence {
        evidence
            .validate_unique_occurrences()
            .map_err(projection_error)?;
        if claims.prepared_browser_unavailable {
            return Err(projection_error(
                "native projection is unavailable for a prepared browser math occurrence",
            ));
        }
        if !claims.prepared_browser {
            if evidence
                .entries()
                .iter()
                .any(|entry| entry.projection_fingerprint().is_none())
            {
                return Err(projection_error(
                    "prepared-math occurrence is marked native-unavailable",
                ));
            }
            if !claims.occurrence_marker {
                return Err(projection_error(
                    "prepared-math evidence has no terminal occurrence marker",
                ));
            }
        }
        return Err(projection_error(
            "prepared math requires compiled SVG math projection",
        ));
    }
    Ok(svg.to_owned())
}

#[derive(Default)]
struct MathProjectionClaims {
    browser_only: bool,
    prepared_browser: bool,
    prepared_browser_unavailable: bool,
    declined_fallback: bool,
    occurrence_marker: bool,
}

impl SvgXmlVisitor for MathProjectionClaims {
    type Attributes<'xml> = ();
    type Element = ();

    fn begin<'xml>(
        &mut self,
        _local_name: &'xml str,
        _is_svg: bool,
    ) -> Option<Self::Attributes<'xml>> {
        Some(())
    }

    fn attribute<'xml>(
        &mut self,
        _attributes: &mut (),
        namespace: ResolveResult<'_>,
        local_name: &str,
        value: Cow<'xml, str>,
        _checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        if matches!(namespace, ResolveResult::Unbound) {
            self.browser_only |= local_name == LEGACY_NATIVE_ATTRIBUTE && value == "unavailable";
            self.prepared_browser |= local_name == NATIVE_ATTRIBUTE;
            self.prepared_browser_unavailable |= local_name == NATIVE_ATTRIBUTE && value != "v1";
            self.declined_fallback |= local_name == PREPARED_MATH_FALLBACK_ATTRIBUTE;
            self.occurrence_marker |= local_name == PREPARED_MATH_OCCURRENCE_ATTRIBUTE;
        }
        Ok(())
    }

    fn finish(&mut self, _attributes: ()) {}

    fn element(&mut self, _element: (), _depth: usize) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::RenderResourcePolicy;

    #[test]
    fn serialized_math_geometry_and_namespaced_marker_attributes_are_inert() {
        let svg = concat!(
            r#"<svg xmlns:host="urn:host">"#,
            r#"<use data-merman-prepared-math-occurrence="serialized"/>"#,
            r#"<g host:data-merman-prepared-math-native="v1"/>"#,
            "</svg>",
        );
        let output =
            project_prepared_math_with_checkpoints(svg, None, None, &mut || Ok(())).unwrap();
        assert_eq!(output, svg);
    }

    #[test]
    fn browser_only_and_prepared_math_claims_still_require_renderer_evidence() {
        for (attribute, reason) in [
            (
                r#"data-merman-math-native="unavail&#97;ble""#,
                "browser-only math has no renderer-owned native projection",
            ),
            (
                r#"data-merman-prepared-math-native="v1""#,
                "prepared math requires renderer-owned occurrence evidence",
            ),
        ] {
            let svg = format!("<svg><g {attribute}/></svg>");
            let error = project_prepared_math_with_checkpoints(
                &svg,
                Some(DiagramFamilyId::FLOWCHART),
                None,
                &mut || Ok(()),
            )
            .unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }
    }

    #[test]
    fn disabled_fallback_fails_closed_on_glyph_only_legacy_math_and_respects_namespaces() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let glyph_only = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="40" height="20">"#,
            r#"<div xmlns="http://www.w3.org/1999/xhtml"><span data-merman-math-native="unavail&#97;ble">"#,
            r#"<svg><title>ignored</title><path d="M0 0h10"/></svg></span></div>"#,
            r#"</foreignObject></svg>"#,
        );
        let error = fallback_unavailable_math(Cow::Borrowed(glyph_only), None, &work).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("no readable source-text fallback"),
            "{error}"
        );

        let readable = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="40" height="20">"#,
            r#"<div xmlns="http://www.w3.org/1999/xhtml" data-merman-math-native="unavail&#97;ble">x^2</div>"#,
            r#"</foreignObject></svg>"#,
        );
        let (out, residual) =
            fallback_unavailable_math(Cow::Borrowed(readable), None, &work).unwrap();
        assert!(residual);
        assert!(!out.contains("data-merman-math-native"));
        assert!(out.contains("x^2"));

        let with_switch = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><switch><foreignObject width="40" height="20">"#,
            r#"<div xmlns="http://www.w3.org/1999/xhtml"><span data-merman-math-native="unavailable">"#,
            r#"<svg><path d="M0 0h10"/></svg></span></div>"#,
            r#"</foreignObject><text>fallback</text></switch></svg>"#,
        );
        let (out, residual) =
            fallback_unavailable_math(Cow::Borrowed(with_switch), None, &work).unwrap();
        assert!(residual);
        assert!(!out.contains("data-merman-math-native"));
        assert!(out.contains("<text>fallback</text>"));

        let namespaced = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:host="urn:host">"#,
            r#"<g host:data-merman-math-native="unavailable"/>"#,
            r#"</svg>"#,
        );
        let (out, residual) =
            fallback_unavailable_math(Cow::Borrowed(namespaced), None, &work).unwrap();
        assert!(!residual);
        assert_eq!(out.as_ref(), namespaced);
    }

    #[test]
    fn legacy_math_requires_renderable_text_and_accepts_a_marked_switch_branch() {
        super::super::check_legacy_math_fallback_renderable_text();
    }
}
