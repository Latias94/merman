use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;

use merman_model::operation::OperationPhase;
use quick_xml::XmlVersion;
use quick_xml::escape::resolve_xml_entity;
use quick_xml::events::Event;
use quick_xml::name::{Namespace, ResolveResult};
use quick_xml::reader::NsReader;

use super::{LEGACY_NATIVE_ATTRIBUTE, NativeMathFallbackPolicy, projection_error};
use crate::Result;
use crate::resources::OperationWorkMeter;
use crate::svg_output::{BoundedSvgOutput, SvgOutput};
use crate::svg_scan::{checkpoint_loop, next_svg_quoted_attr_with_checkpoints};
use crate::svg_xml::{SVG_NAMESPACE, validate_well_formed_svg_with_controls};

struct FallbackFrame {
    start: usize,
    is_foreign_object: bool,
    is_switch: bool,
    in_non_rendered: bool,
    in_svg_text: bool,
    in_foreign_object: bool,
    in_nested_svg: bool,
    allows_text: bool,
    legacy_attr_range: Option<Range<usize>>,
    in_legacy_carrier: bool,
    has_readable_text: bool,
    has_native_text: bool,
    has_retained_text: bool,
    has_dropped_math: bool,
    switch_text_branches: Vec<Range<usize>>,
    switch_keeps_branch: bool,
    switch_drops_math: bool,
    switch_for_foreign_object: Option<usize>,
    pending_legacy_in_foreign_object: Vec<Range<usize>>,
}

fn is_non_rendered_element(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "style" | "script" | "title" | "desc" | "metadata" | "defs" | "template"
    )
}

pub(super) fn fallback_legacy_math<'a>(
    svg: Cow<'a, str>,
    work: &OperationWorkMeter,
    policy: NativeMathFallbackPolicy,
) -> Result<(Cow<'a, str>, usize)> {
    if policy == NativeMathFallbackPolicy::Strict || !svg.contains(LEGACY_NATIVE_ATTRIBUTE) {
        return Ok((svg, 0));
    }
    let mut checkpoint = || {
        work.checkpoint(OperationPhase::Postprocess)
            .map_err(crate::Error::from)
    };
    work.charge_work(1 + svg.len() / (16 * 1024), OperationPhase::Postprocess)?;
    validate_well_formed_svg_with_controls(&svg, &mut checkpoint, &mut |elements, _| {
        work.preflight_svg_element_count(elements, OperationPhase::Postprocess)?;
        Ok(())
    })
    .map_err(|error| match error {
        crate::Error::Cancelled(_) | crate::Error::ResourceLimitExceeded(_) => error,
        other => projection_error(format!("malformed math SVG: {other}")),
    })?;
    let mut reader = NsReader::from_str(&svg);
    reader.config_mut().enable_all_checks(true);

    let mut stack: Vec<FallbackFrame> = Vec::new();
    let mut root_svg_unbound = false;
    let mut edits: Vec<Range<usize>> = Vec::new();
    let mut event_index = 0usize;
    let mut fallback_count = 0;
    let mut ids = HashSet::new();
    let mut duplicate_id = false;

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
                    if attr_local.as_ref() == "id"
                        && let Ok(value) = attribute.normalized_value(XmlVersion::Implicit1_0)
                    {
                        duplicate_id |= !ids.insert(value.into_owned());
                    }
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

                let in_legacy_carrier = parent.is_some_and(|parent| parent.in_legacy_carrier);
                if legacy_attr_range.is_some() {
                    if in_legacy_carrier {
                        return Err(projection_error("nested legacy math carriers"));
                    }
                    if stack.is_empty() && policy == NativeMathFallbackPolicy::Drop {
                        return Err(projection_error(
                            "cannot drop a legacy math marker on the SVG root",
                        ));
                    }
                    fallback_count += 1;
                }
                let switch_for_foreign_object = if is_foreign_object {
                    parent
                        .filter(|frame| frame.is_switch)
                        .map(|_| stack.len() - 1)
                } else {
                    parent.and_then(|frame| frame.switch_for_foreign_object)
                };
                let frame = FallbackFrame {
                    start: event_start,
                    is_foreign_object,
                    is_switch,
                    in_non_rendered,
                    in_nested_svg,
                    in_svg_text,
                    in_foreign_object,
                    allows_text,
                    in_legacy_carrier: in_legacy_carrier || legacy_attr_range.is_some(),
                    legacy_attr_range,
                    has_readable_text: false,
                    has_native_text: false,
                    has_retained_text: false,
                    has_dropped_math: false,
                    switch_text_branches: Vec::new(),
                    switch_keeps_branch: false,
                    switch_drops_math: false,
                    switch_for_foreign_object,
                    pending_legacy_in_foreign_object: Vec::new(),
                };
                if is_empty {
                    finish_frame(frame, &mut stack, &mut edits, policy, event_end)?;
                } else {
                    stack.push(frame);
                }
            }
            Event::End(_) => {
                if let Some(frame) = stack.pop() {
                    finish_frame(frame, &mut stack, &mut edits, policy, event_end)?;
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

    if fallback_count != 0 && duplicate_id {
        return Err(projection_error("duplicate SVG id in math fallback input"));
    }
    if edits.is_empty() {
        return Ok((svg, 0));
    }
    edits.sort_unstable_by_key(|range| (range.start, std::cmp::Reverse(range.end)));
    let mut output = BoundedSvgOutput::new(work);
    let mut cursor = 0usize;
    for (index, range) in edits.into_iter().enumerate() {
        checkpoint_loop(index, &mut checkpoint)?;
        if range.start < cursor {
            if range.end > cursor {
                return Err(projection_error("overlapping legacy math carriers"));
            }
            continue;
        }
        output.push_str(&svg[cursor..range.start]);
        cursor = range.end;
    }
    output.push_str(&svg[cursor..]);
    Ok((Cow::Owned(output.finish()?), fallback_count))
}

fn mark_readable_text(stack: &mut [FallbackFrame]) {
    if let Some(frame) = stack.last_mut().filter(|frame| frame.allows_text) {
        frame.has_readable_text = true;
        frame.has_native_text = frame.in_svg_text;
        frame.has_retained_text = true;
    }
}

fn finish_frame(
    mut frame: FallbackFrame,
    stack: &mut [FallbackFrame],
    edits: &mut Vec<Range<usize>>,
    policy: NativeMathFallbackPolicy,
    end: usize,
) -> Result<()> {
    let range = frame.start..end;
    let marked = frame.legacy_attr_range.is_some();
    let mut dropped = marked;
    let mut remove_element = false;
    if policy == NativeMathFallbackPolicy::Drop {
        remove_element = marked
            || (frame.is_foreign_object && frame.has_dropped_math && !frame.has_retained_text);
        if frame.is_switch && frame.switch_drops_math {
            if frame.switch_keeps_branch {
                edits.append(&mut frame.switch_text_branches);
            } else {
                remove_element = true;
            }
        }
        if remove_element {
            edits.push(range.clone());
        }
        dropped |= frame.has_dropped_math;
    } else {
        if let Some(attribute) = frame.legacy_attr_range {
            if frame.has_readable_text {
                edits.push(attribute);
            } else if !frame.in_non_rendered
                && let Some(index) = frame.switch_for_foreign_object
            {
                stack[index]
                    .pending_legacy_in_foreign_object
                    .push(attribute);
            } else {
                return Err(projection_error(
                    "browser-only math has no readable source-text fallback",
                ));
            }
        }
        if frame.is_switch && !frame.pending_legacy_in_foreign_object.is_empty() {
            if frame.switch_text_branches.is_empty() {
                return Err(projection_error(
                    "browser-only math has no readable source-text fallback",
                ));
            }
            edits.extend(frame.pending_legacy_in_foreign_object);
        }
    }
    if let Some(parent) = stack.last_mut() {
        parent.has_readable_text |= frame.has_readable_text;
        parent.has_native_text |= frame.has_native_text && !frame.is_foreign_object;
        parent.has_retained_text |= frame.has_retained_text && !remove_element;
        if parent.is_switch {
            parent.switch_drops_math |= frame.is_foreign_object && dropped;
            if frame.has_native_text && !frame.is_foreign_object {
                parent.switch_text_branches.push(range);
            } else {
                parent.switch_keeps_branch |= !remove_element;
            }
        }
        if !frame.is_foreign_object {
            parent.has_dropped_math |= dropped;
        }
    }
    Ok(())
}
