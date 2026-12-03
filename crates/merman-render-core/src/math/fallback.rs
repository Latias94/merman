use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;

use merman_model::operation::OperationPhase;
use roxmltree::{Attribute, Document, Node};

use super::{
    NATIVE_ATTRIBUTE, NativeMathFallbackPolicy, PREPARED_MATH_FALLBACK_ATTRIBUTE,
    PREPARED_MATH_FALLBACK_SOURCE_TEXT_VALUE, PREPARED_MATH_OCCURRENCE_ATTRIBUTE,
    PreparedMathEvidenceLease, projection_error,
};
use crate::Result;
use crate::resources::OperationWorkMeter;
use crate::svg_output::{BoundedSvgOutput, SvgOutput};
use crate::svg_scan::checkpoint_loop;

const SWITCH_ATTRIBUTE: &str = "data-merman-prepared-math-switch";

enum Replacement<'a> {
    Remove,
    Markup(Vec<&'a str>),
    Text(Cow<'a, str>),
}

pub fn fallback_unavailable_math<'a>(
    svg: Cow<'a, str>,
    evidence: Option<&PreparedMathEvidenceLease>,
    work: &OperationWorkMeter,
    policy: NativeMathFallbackPolicy,
) -> Result<(Cow<'a, str>, usize)> {
    if policy == NativeMathFallbackPolicy::Strict {
        return Ok((svg, 0));
    }
    let (svg, legacy_count) = super::legacy_fallback::fallback_legacy_math(svg, work, policy)?;
    let drop_math = policy == NativeMathFallbackPolicy::Drop;
    let unavailable = evidence.is_some_and(|evidence| {
        evidence
            .entries()
            .iter()
            .any(|entry| entry.projection_fingerprint().is_none())
    });
    if !unavailable
        && !svg.contains(NATIVE_ATTRIBUTE)
        && !svg.contains(PREPARED_MATH_FALLBACK_ATTRIBUTE)
    {
        return Ok((svg, legacy_count));
    }
    if let Some(evidence) = evidence {
        evidence
            .validate_unique_occurrences()
            .map_err(projection_error)?;
    }
    let mut checkpoint = || {
        work.checkpoint(OperationPhase::Postprocess)
            .map_err(crate::Error::from)
    };
    work.charge_work(1 + svg.len() / (16 * 1024), OperationPhase::Postprocess)?;
    checkpoint()?;
    let document = Document::parse(&svg)
        .map_err(|error| projection_error(format!("malformed math SVG: {error}")))?;
    checkpoint()?;
    let root = document.root_element();
    let namespace = root.tag_name().namespace();
    if root.tag_name().name() != "svg"
        || namespace.is_some_and(|uri| uri != "http://www.w3.org/2000/svg")
    {
        return Err(projection_error(
            "unavailable math requires a root SVG element",
        ));
    }
    let is_svg = |node: Node<'_, '_>, name: &str| {
        node.tag_name().name() == name && node.tag_name().namespace() == namespace
    };
    let mut edits: Vec<(Range<usize>, Replacement<'_>)> = Vec::new();
    let mut emitted = vec![0usize; evidence.map_or(0, |evidence| evidence.entries().len())];
    let mut fallback_count = legacy_count;
    let mut ids = HashSet::new();
    let mut duplicate_id = false;
    let mut enclosing_carrier_end = 0;

    for (index, node) in document.descendants().filter(Node::is_element).enumerate() {
        checkpoint_loop(index, &mut checkpoint)?;
        work.preflight_svg_element_count(index + 1, OperationPhase::Postprocess)?;
        for (index, attribute) in node.attributes().enumerate() {
            checkpoint_loop(index, &mut checkpoint)?;
            if attribute.name() == "id" {
                duplicate_id |= !ids.insert(attribute.value());
            }
        }

        if node.range().start < enclosing_carrier_end
            && unqualified_attribute(node, PREPARED_MATH_OCCURRENCE_ATTRIBUTE).is_some()
        {
            return Err(projection_error("nested unavailable math carriers"));
        }
        if let Some(fallback_attr) =
            unqualified_attribute_node(node, PREPARED_MATH_FALLBACK_ATTRIBUTE)
        {
            if fallback_attr.value() != PREPARED_MATH_FALLBACK_SOURCE_TEXT_VALUE
                || node == document.root_element()
                || unqualified_attribute(node, NATIVE_ATTRIBUTE).is_some()
            {
                return Err(projection_error("invalid declined math fallback carrier"));
            }
            enclosing_carrier_end = node.range().end;
            let occurrence_attr =
                unqualified_attribute_node(node, PREPARED_MATH_OCCURRENCE_ATTRIBUTE).ok_or_else(
                    || projection_error("unavailable math occurrence is missing its identity"),
                )?;
            let (expected_index, expectation) = evidence
                .ok_or_else(|| {
                    projection_error("prepared math requires renderer-owned occurrence evidence")
                })?
                .expectation(occurrence_attr.value())
                .map_err(projection_error)?
                .ok_or_else(|| {
                    projection_error("unavailable math occurrence is not renderer-owned")
                })?;
            if expectation.projection_fingerprint().is_some() {
                return Err(projection_error("invalid declined math fallback carrier"));
            }
            emitted[expected_index] += 1;
            if emitted[expected_index] > expectation.expected_emissions() {
                return Err(projection_error("duplicate unavailable math occurrence"));
            }
            if !element_has_readable_text(node, namespace, &mut checkpoint)? {
                return Err(projection_error(
                    "declined math fallback label has no readable text",
                ));
            }
            if drop_math {
                let source = expectation.fallback_source().ok_or_else(|| {
                    projection_error("unavailable math is missing its retained source text")
                })?;
                if prose_without_math(source, &mut checkpoint)?
                    .trim()
                    .is_empty()
                {
                    edits.push((node.range(), Replacement::Remove));
                    fallback_count += 1;
                    continue;
                }
                drop_math_from_text(node, &mut edits, &mut checkpoint)?;
            }
            edits.push((fallback_attr.range(), Replacement::Remove));
            edits.push((occurrence_attr.range(), Replacement::Remove));
            fallback_count += 1;
            continue;
        }

        if unqualified_attribute(node, NATIVE_ATTRIBUTE) != Some("unavailable") {
            continue;
        }
        enclosing_carrier_end = node.range().end;
        let occurrence = unqualified_attribute(node, PREPARED_MATH_OCCURRENCE_ATTRIBUTE)
            .ok_or_else(|| {
                projection_error("unavailable math occurrence is missing its identity")
            })?;
        let (expected_index, expectation) = evidence
            .ok_or_else(|| {
                projection_error("prepared math requires renderer-owned occurrence evidence")
            })?
            .expectation(occurrence)
            .map_err(projection_error)?
            .ok_or_else(|| projection_error("unavailable math occurrence is not renderer-owned"))?;
        if expectation.projection_fingerprint().is_some()
            || node.tag_name().name() != "span"
            || !unqualified_attribute(node, "class").is_some_and(|classes| {
                classes
                    .split_ascii_whitespace()
                    .any(|class| class == "merman-prepared-math")
            })
        {
            return Err(projection_error("invalid unavailable math carrier"));
        }
        emitted[expected_index] += 1;
        if emitted[expected_index] > expectation.expected_emissions() {
            return Err(projection_error("duplicate unavailable math occurrence"));
        }
        let mut foreign_object = None;
        for (depth, ancestor) in node.ancestors().enumerate() {
            checkpoint_loop(depth, &mut checkpoint)?;
            if is_svg(ancestor, "foreignObject") {
                foreign_object = Some(ancestor);
                break;
            }
        }
        let foreign_object = foreign_object
            .ok_or_else(|| projection_error("unavailable math must be inside a foreignObject"))?;
        let switch = foreign_object.parent_element().filter(|parent| {
            is_svg(*parent, "switch")
                && unqualified_attribute(*parent, SWITCH_ATTRIBUTE) == Some("v1")
        });
        let source = expectation
            .fallback_source()
            .filter(|source| !source.trim().is_empty())
            .ok_or_else(|| {
                projection_error("unavailable math is missing its retained source text")
            })?;
        let prose = drop_math
            .then(|| prose_without_math(source, &mut checkpoint))
            .transpose()?;
        if let Some(switch) = switch {
            let mut text_siblings = Vec::new();
            let mut has_readable_sibling = false;
            for (index, child) in switch.children().filter(Node::is_element).enumerate() {
                checkpoint_loop(index, &mut checkpoint)?;
                if is_svg(child, "text") {
                    has_readable_sibling |=
                        element_has_readable_text(child, namespace, &mut checkpoint)?;
                    text_siblings.push(child);
                } else if child != foreign_object {
                    return Err(projection_error(
                        "unexpected branch in unavailable math switch",
                    ));
                }
            }
            // Replacing the whole switch must leave every other occurrence available to the
            // projector and the terminal receipt.
            for (index, other) in switch.descendants().filter(Node::is_element).enumerate() {
                checkpoint_loop(index, &mut checkpoint)?;
                if other != node
                    && unqualified_attribute(other, PREPARED_MATH_OCCURRENCE_ATTRIBUTE).is_some()
                {
                    return Err(projection_error(
                        "multiple math occurrences in an unavailable math switch",
                    ));
                }
            }
            if let Some(prose) = &prose {
                if prose.trim().is_empty() {
                    edits.push((switch.range(), Replacement::Remove));
                    fallback_count += 1;
                    continue;
                }
                if has_readable_sibling {
                    let first = switch.first_element_child().expect("parsed switch branch");
                    let close = svg[switch.range()]
                        .rfind("</")
                        .expect("parsed switch closing tag")
                        + switch.range().start;
                    edits.push((
                        switch.range().start..first.range().start,
                        Replacement::Remove,
                    ));
                    edits.push((close..switch.range().end, Replacement::Remove));
                    edits.push((foreign_object.range(), Replacement::Remove));
                    for child in text_siblings {
                        drop_math_from_text(child, &mut edits, &mut checkpoint)?;
                    }
                    fallback_count += 1;
                    continue;
                }
            } else if has_readable_sibling {
                let markup = text_siblings
                    .into_iter()
                    .map(|node| &svg[node.range()])
                    .collect();
                edits.push((switch.range(), Replacement::Markup(markup)));
                fallback_count += 1;
                continue;
            }

            // With no readable SVG branch, leave XHTML for the foreignObject fallback pass.
            edits.push((
                switch.range().start..foreign_object.range().start,
                Replacement::Remove,
            ));
            edits.push((
                foreign_object.range().end..switch.range().end,
                Replacement::Remove,
            ));
        }
        let replacement = match prose {
            Some(prose) if prose.trim().is_empty() => Replacement::Remove,
            Some(prose) => Replacement::Text(Cow::Owned(prose)),
            None => Replacement::Text(Cow::Borrowed(source)),
        };
        edits.push((node.range(), replacement));
        fallback_count += 1;
    }

    if let Some(evidence) = evidence
        && let Some((missing, _)) =
            evidence
                .entries()
                .iter()
                .zip(emitted.iter())
                .find(|(entry, count)| {
                    entry.projection_fingerprint().is_none()
                        && **count != entry.expected_emissions()
                })
    {
        return Err(projection_error(format!(
            "unavailable math terminal is missing occurrence {}",
            missing.occurrence_id().as_str()
        )));
    }

    if (fallback_count != 0 || unavailable) && duplicate_id {
        return Err(projection_error("duplicate SVG id in math fallback input"));
    }
    if edits.is_empty() {
        return Ok((svg, fallback_count));
    }
    edits.sort_unstable_by_key(|(range, _)| (range.start, std::cmp::Reverse(range.end)));
    let mut output = BoundedSvgOutput::new(work);
    let mut cursor = 0;
    for (index, (range, replacement)) in edits.into_iter().enumerate() {
        checkpoint_loop(index, &mut checkpoint)?;
        if range.start < cursor {
            return Err(projection_error("overlapping unavailable math carriers"));
        }
        output.push_str(&svg[cursor..range.start]);
        match replacement {
            Replacement::Remove => {}
            Replacement::Markup(segments) => {
                for segment in segments {
                    output.push_str(segment);
                }
            }
            Replacement::Text(source) => {
                crate::xml::escape_xml_serialized_text_into(&mut output, &source)
            }
        }
        cursor = range.end;
    }
    output.push_str(&svg[cursor..]);
    Ok((Cow::Owned(output.finish()?), fallback_count))
}

fn prose_without_math(source: &str, checkpoint: &mut impl FnMut() -> Result<()>) -> Result<String> {
    let mut prose = String::new();
    for (line_index, mut line) in crate::text::split_mermaid_common_br_lines(source)
        .into_iter()
        .enumerate()
    {
        checkpoint()?;
        if line_index != 0 {
            prose.push(' ');
        }
        while let Some(fragment) = super::take_delimited_math_fragment(&mut line) {
            checkpoint()?;
            prose.push_str(fragment.leading_text);
        }
        prose.push_str(line);
    }
    Ok(prose)
}

fn drop_math_from_text<'a>(
    root: Node<'a, '_>,
    edits: &mut Vec<(Range<usize>, Replacement<'a>)>,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<()> {
    let mut joined = String::new();
    let mut text_nodes = Vec::new();
    let mut line_breaks = Vec::new();
    for (index, node) in root.descendants().enumerate() {
        checkpoint_loop(index, checkpoint)?;
        if node.is_text() {
            let start = joined.len();
            joined.push_str(node.text().unwrap_or_default());
            text_nodes.push((node, start..joined.len()));
        } else if node != root
            && node.is_element()
            && (node.tag_name().name().eq_ignore_ascii_case("br")
                || (node.parent_element() == Some(root) && node.has_tag_name("text")))
        {
            line_breaks.push(joined.len());
        }
    }
    line_breaks.push(joined.len());
    let mut removed = Vec::new();
    let mut line_start = 0;
    for (index, line_end) in line_breaks.into_iter().enumerate() {
        checkpoint_loop(index, checkpoint)?;
        let mut remaining = &joined[line_start..line_end];
        while let Some(fragment) = super::take_delimited_math_fragment(&mut remaining) {
            checkpoint()?;
            let end = line_end - remaining.len();
            removed.push(end - fragment.delimited.len()..end);
        }
        line_start = line_end;
    }
    let mut removed = removed.into_iter().peekable();
    for (index, (node, span)) in text_nodes.into_iter().enumerate() {
        checkpoint_loop(index, checkpoint)?;
        let mut cursor = span.start;
        let mut prose = String::new();
        while let Some(formula) = removed.peek().filter(|formula| formula.start < span.end) {
            checkpoint()?;
            prose.push_str(&joined[cursor..formula.start.max(cursor)]);
            cursor = formula.end.min(span.end);
            if formula.end > span.end {
                break;
            }
            removed.next();
        }
        if cursor != span.start {
            prose.push_str(&joined[cursor..span.end]);
            edits.push((node.range(), Replacement::Text(Cow::Owned(prose))));
        }
    }
    Ok(())
}

fn unqualified_attribute_node<'a, 'input>(
    node: Node<'a, 'input>,
    name: &str,
) -> Option<Attribute<'a, 'input>> {
    node.attributes()
        .find(|attribute| attribute.namespace().is_none() && attribute.name() == name)
}

fn unqualified_attribute<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    unqualified_attribute_node(node, name).map(|attribute| attribute.value())
}

fn is_non_rendered_element(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "style" | "script" | "title" | "desc" | "metadata" | "defs" | "template"
    )
}

fn is_svg_namespace(ns: Option<&str>, root_namespace: Option<&str>) -> bool {
    ns == root_namespace || ns == Some("http://www.w3.org/2000/svg")
}

/// Checks for readable text in XHTML labels or SVG text elements.
fn element_has_readable_text(
    root: Node<'_, '_>,
    root_namespace: Option<&str>,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<bool> {
    struct Frame<'a, 'input> {
        node: Node<'a, 'input>,
        in_foreign_object: bool,
        in_nested_svg: bool,
        in_svg_text: bool,
    }

    let mut initial = Frame {
        node: root,
        in_foreign_object: false,
        in_nested_svg: false,
        in_svg_text: false,
    };
    for (depth, ancestor) in root.ancestors().filter(Node::is_element).enumerate() {
        checkpoint_loop(depth, checkpoint)?;
        let tag = ancestor.tag_name();
        if is_non_rendered_element(tag.name()) {
            return Ok(false);
        }
        if is_svg_namespace(tag.namespace(), root_namespace) {
            initial.in_foreign_object |= tag.name() == "foreignObject";
            initial.in_nested_svg |= tag.name() == "svg" && ancestor.parent_element().is_some();
            initial.in_svg_text |= tag.name() == "text";
        }
    }
    let mut stack = vec![initial];
    let mut visited = 0usize;

    while let Some(frame) = stack.pop() {
        checkpoint_loop(visited, checkpoint)?;
        visited = visited.saturating_add(1);
        let tag = frame.node.tag_name();
        let allows_text = frame.in_svg_text
            || (frame.in_foreign_object
                && !frame.in_nested_svg
                && (!is_svg_namespace(tag.namespace(), root_namespace)
                    || tag.name() == "foreignObject"));
        for child in frame.node.children() {
            if child.is_text() {
                if allows_text && child.text().is_some_and(|text| !text.trim().is_empty()) {
                    return Ok(true);
                }
                continue;
            }
            if !child.is_element() {
                continue;
            }
            let name = child.tag_name().name();
            if is_non_rendered_element(name) {
                continue;
            }
            let child_is_svg = is_svg_namespace(child.tag_name().namespace(), root_namespace);
            let child_in_nested_svg = frame.in_nested_svg || (child_is_svg && name == "svg");
            let child_in_svg_text = frame.in_svg_text || (child_is_svg && name == "text");
            stack.push(Frame {
                node: child,
                in_foreign_object: frame.in_foreign_object
                    || (child_is_svg && name == "foreignObject"),
                in_nested_svg: child_in_nested_svg,
                in_svg_text: child_in_svg_text,
            });
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{PreparedMathExpectation, PreparedMathOccurrenceId};
    use crate::resources::RenderResourcePolicy;
    use merman_model::family::DiagramFamilyId;
    use std::sync::Arc;

    #[test]
    fn math_fallback_uses_switch_text_or_escapes_the_owned_source() {
        let occurrence = PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "label", 0);
        let source = "Area: $$x < y & z > 0$$";
        let evidence = PreparedMathEvidenceLease::new(
            vec![
                PreparedMathExpectation::unavailable(occurrence.clone(), 2)
                    .with_fallback_source(Arc::from(source)),
            ],
            Vec::new(),
        );
        let foreign_object = format!(
            r#"<foreignObject width="100" height="20"><div xmlns="http://www.w3.org/1999/xhtml"><span class="merman-prepared-math" data-merman-prepared-math-native="unavailable" data-merman-prepared-math-occurrence="{}">Browser geometry</span></div></foreignObject>"#,
            occurrence.as_str(),
        );
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><switch data-merman-prepared-math-switch="v1">{foreign_object}<text>Existing SVG text</text></switch>{foreign_object}</svg>"#,
        );
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let (output, residual) = fallback_unavailable_math(
            Cow::Borrowed(&svg),
            Some(&evidence),
            &work,
            NativeMathFallbackPolicy::FallbackToSourceText,
        )
        .unwrap();
        assert_eq!(residual, 2);
        assert!(output.contains("<text>Existing SVG text</text>"));
        assert!(output.contains("$$x &lt; y &amp; z &gt; 0$$"));
        assert!(!output.contains("Browser geometry"));
        assert!(!output.contains("data-merman-prepared-math-"));
    }

    #[test]
    fn math_fallback_preserves_all_multiline_switch_text_siblings() {
        let occurrence =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::SEQUENCE, "actor-label", 0);
        let evidence = PreparedMathEvidenceLease::new(
            vec![
                PreparedMathExpectation::unavailable(occurrence.clone(), 1)
                    .with_fallback_source(Arc::from("Line 1<br>$$x$$<br>Line 3")),
            ],
            Vec::new(),
        );
        let svg = format!(
            concat!(
                r#"<svg xmlns="http://www.w3.org/2000/svg"><switch data-merman-prepared-math-switch="v1">"#,
                r#"<foreignObject width="100" height="40"><div xmlns="http://www.w3.org/1999/xhtml">"#,
                r#"<span class="merman-prepared-math" data-merman-prepared-math-native="unavailable" data-merman-prepared-math-occurrence="{}">Browser</span>"#,
                r#"</div></foreignObject>"#,
                r#"<text x="50" y="10" class="actor"><tspan x="50" dy="-1em">Line 1</tspan></text>"#,
                r#"<text x="50" y="10" class="actor"><tspan x="50" dy="0em">$$x$$</tspan></text>"#,
                r#"<text x="50" y="10" class="actor"><tspan x="50" dy="1em">Line 3</tspan></text>"#,
                r#"</switch></svg>"#,
            ),
            occurrence.as_str(),
        );
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let (output, residual) = fallback_unavailable_math(
            Cow::Borrowed(&svg),
            Some(&evidence),
            &work,
            NativeMathFallbackPolicy::FallbackToSourceText,
        )
        .unwrap();
        assert!(residual > 0);
        assert!(output.contains("Line 1"), "{output}");
        assert!(output.contains("$$x$$"), "{output}");
        assert!(output.contains("Line 3"), "{output}");
        assert_eq!(output.matches("<text ").count(), 3, "{output}");
        assert!(!output.contains("<switch"), "{output}");
        assert!(!output.contains("<foreignObject"), "{output}");
    }

    #[test]
    fn math_drop_removes_switch_formulas_and_preserves_positioned_prose() {
        let occurrence = PreparedMathOccurrenceId::indexed(DiagramFamilyId::SEQUENCE, "actor", 0);
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        for (source, lines, expected_texts) in [
            ("$$x^2$$", "<text>$$x^2$$</text>", 0),
            (
                "Area: $$x^2$$<br>Units",
                r#"<text x="10">Area: <tspan>$$x</tspan>^2$$</text><text y="15">Units</text>"#,
                2,
            ),
        ] {
            let evidence = PreparedMathEvidenceLease::new(
                vec![
                    PreparedMathExpectation::unavailable(occurrence.clone(), 1)
                        .with_fallback_source(Arc::from(source)),
                ],
                Vec::new(),
            );
            let svg = format!(
                concat!(
                    r#"<svg><switch data-merman-prepared-math-switch="v1">{lines}"#,
                    r#"<foreignObject><span class="merman-prepared-math" data-merman-prepared-math-native="unavailable" data-merman-prepared-math-occurrence="{id}">glyphs</span></foreignObject>"#,
                    "</switch></svg>",
                ),
                lines = lines,
                id = occurrence.as_str()
            );
            let (output, count) = fallback_unavailable_math(
                Cow::Borrowed(&svg),
                Some(&evidence),
                &work,
                NativeMathFallbackPolicy::Drop,
            )
            .unwrap();
            assert_eq!(count, 1);
            assert_eq!(output.matches("<text").count(), expected_texts, "{output}");
            assert!(
                !output.contains("$$") && !output.contains("foreignObject"),
                "{output}"
            );
            assert!(!output.contains("data-merman-prepared-math-"), "{output}");
            if expected_texts != 0 {
                assert!(output.contains(r#"<text x="10">Area: "#), "{output}");
                assert!(output.contains(r#"<text y="15">Units</text>"#), "{output}");
            }
        }
    }

    #[test]
    fn math_fallback_rejects_under_emitted_unavailable_occurrences() {
        let occurrence =
            PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", 0);
        let evidence = PreparedMathEvidenceLease::new(
            vec![
                PreparedMathExpectation::unavailable(occurrence.clone(), 2)
                    .with_fallback_source(Arc::from("$$x$$")),
            ],
            Vec::new(),
        );
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());

        // Zero emissions must fail closed.
        let zero_err = fallback_unavailable_math(
            Cow::Borrowed(r#"<svg xmlns="http://www.w3.org/2000/svg"><g/></svg>"#),
            Some(&evidence),
            &work,
            NativeMathFallbackPolicy::Drop,
        )
        .unwrap_err();
        assert!(
            zero_err.to_string().contains("missing occurrence"),
            "{zero_err}"
        );

        // Partial emissions (1 of 2) must also fail closed.
        let one_svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="10" height="10"><div xmlns="http://www.w3.org/1999/xhtml"><span class="merman-prepared-math" data-merman-prepared-math-native="unavailable" data-merman-prepared-math-occurrence="{}">browser</span></div></foreignObject></svg>"#,
            occurrence.as_str(),
        );
        let partial_err = fallback_unavailable_math(
            Cow::Borrowed(&one_svg),
            Some(&evidence),
            &work,
            NativeMathFallbackPolicy::Drop,
        )
        .unwrap_err();
        assert!(
            partial_err.to_string().contains("missing occurrence"),
            "{partial_err}"
        );
    }

    #[test]
    fn legacy_browser_only_math_fails_closed_without_readable_text_or_switch_fallback() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let glyph_only = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="40" height="20">"#,
            r#"<div xmlns="http://www.w3.org/1999/xhtml"><span data-merman-math-native="unavailable">"#,
            r#"<svg><title>non-rendered</title><path d="M0 0h10v10z"/></svg></span></div>"#,
            r#"</foreignObject></svg>"#,
        );
        let error = fallback_unavailable_math(
            Cow::Borrowed(glyph_only),
            None,
            &work,
            NativeMathFallbackPolicy::FallbackToSourceText,
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("no readable source-text fallback"),
            "{error}"
        );

        let with_switch_text = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><switch><foreignObject width="40" height="20">"#,
            r#"<div xmlns="http://www.w3.org/1999/xhtml"><span data-merman-math-native="unavailable">"#,
            r#"<svg><path d="M0 0h10v10z"/></svg></span></div>"#,
            r#"</foreignObject><text>x^2</text></switch></svg>"#,
        );
        let (output, residual) = fallback_unavailable_math(
            Cow::Borrowed(with_switch_text),
            None,
            &work,
            NativeMathFallbackPolicy::FallbackToSourceText,
        )
        .unwrap();
        assert!(residual > 0);
        assert!(!output.contains("data-merman-math-native"));
        assert!(output.contains("<text>x^2</text>"));
    }

    #[test]
    fn namespaced_math_attributes_are_ignored_in_fallback() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let svg = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:host="urn:host">"#,
            r#"<g host:data-merman-math-native="unavailable" host:data-merman-prepared-math-native="unavailable"/>"#,
            r#"</svg>"#,
        );
        let (output, residual) = fallback_unavailable_math(
            Cow::Borrowed(svg),
            None,
            &work,
            NativeMathFallbackPolicy::FallbackToSourceText,
        )
        .unwrap();
        assert_eq!(residual, 0);
        assert_eq!(output.as_ref(), svg);
    }

    #[test]
    fn legacy_math_requires_renderable_text_and_accepts_a_marked_switch_branch() {
        super::super::check_legacy_math_fallback_renderable_text();
    }
}
