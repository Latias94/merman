use std::borrow::Cow;
use std::ops::Range;

use merman_model::operation::OperationPhase;
use roxmltree::{Attribute, Document, Node};

use super::{
    NATIVE_ATTRIBUTE, PREPARED_MATH_FALLBACK_ATTRIBUTE, PREPARED_MATH_FALLBACK_SOURCE_TEXT_VALUE,
    PREPARED_MATH_OCCURRENCE_ATTRIBUTE, PreparedMathEvidenceLease, projection_error,
};
use crate::Result;
use crate::resources::OperationWorkMeter;
use crate::svg_output::{BoundedSvgOutput, SvgOutput};
use crate::svg_scan::checkpoint_loop;

const SWITCH_ATTRIBUTE: &str = "data-merman-prepared-math-switch";

enum Replacement<'a> {
    Remove,
    Markup(Vec<&'a str>),
    Text(&'a str),
}

pub fn fallback_unavailable_math<'a>(
    svg: Cow<'a, str>,
    evidence: Option<&PreparedMathEvidenceLease>,
    work: &OperationWorkMeter,
) -> Result<(Cow<'a, str>, bool)> {
    let unavailable = evidence.is_some_and(|evidence| {
        evidence
            .entries()
            .iter()
            .any(|entry| entry.projection_fingerprint().is_none())
    });
    if !unavailable
        && !svg.contains(NATIVE_ATTRIBUTE)
        && !svg.contains(PREPARED_MATH_FALLBACK_ATTRIBUTE)
        && !svg.contains(super::LEGACY_NATIVE_ATTRIBUTE)
    {
        return Ok((svg, false));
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
    checkpoint()?;
    let document = Document::parse(&svg)
        .map_err(|error| projection_error(format!("malformed math SVG: {error}")))?;
    checkpoint()?;
    let namespace = document.root_element().tag_name().namespace();
    let is_svg = |node: Node<'_, '_>, name: &str| {
        node.tag_name().name() == name && node.tag_name().namespace() == namespace
    };
    let mut edits: Vec<(Range<usize>, Replacement<'_>)> = Vec::new();
    let mut emitted = vec![0usize; evidence.map_or(0, |evidence| evidence.entries().len())];
    let mut saw_fallback = false;

    for (index, node) in document.descendants().filter(Node::is_element).enumerate() {
        checkpoint_loop(index, &mut checkpoint)?;

        if let Some(attribute) = unqualified_attribute_node(node, super::LEGACY_NATIVE_ATTRIBUTE)
            && attribute.value() == "unavailable"
        {
            if !legacy_carrier_has_readable_fallback(node, is_svg, &mut checkpoint)? {
                return Err(projection_error(
                    "browser-only math has no readable source-text fallback",
                ));
            }
            edits.push((attribute.range(), Replacement::Remove));
            saw_fallback = true;
        }

        if let Some(fallback_attr) =
            unqualified_attribute_node(node, PREPARED_MATH_FALLBACK_ATTRIBUTE)
        {
            if fallback_attr.value() != PREPARED_MATH_FALLBACK_SOURCE_TEXT_VALUE
                || unqualified_attribute(node, NATIVE_ATTRIBUTE).is_some()
            {
                return Err(projection_error("invalid declined math fallback carrier"));
            }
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
            edits.push((fallback_attr.range(), Replacement::Remove));
            edits.push((occurrence_attr.range(), Replacement::Remove));
            saw_fallback = true;
            continue;
        }

        if unqualified_attribute(node, NATIVE_ATTRIBUTE) != Some("unavailable") {
            continue;
        }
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
        if let Some(switch) = foreign_object.parent_element().filter(|parent| {
            is_svg(*parent, "switch")
                && unqualified_attribute(*parent, SWITCH_ATTRIBUTE) == Some("v1")
        }) {
            let mut text_siblings = Vec::new();
            let mut has_readable_sibling = false;
            for (child_index, child) in switch.children().enumerate() {
                checkpoint_loop(child_index, &mut checkpoint)?;
                if is_svg(child, "text") {
                    if !has_readable_sibling
                        && element_has_readable_text(child, namespace, &mut checkpoint)?
                    {
                        has_readable_sibling = true;
                    }
                    text_siblings.push(&svg[child.range()]);
                }
            }
            if !text_siblings.is_empty() && has_readable_sibling {
                edits.push((switch.range(), Replacement::Markup(text_siblings)));
                saw_fallback = true;
                continue;
            }
        }
        let source = expectation
            .fallback_source()
            .filter(|source| !source.trim().is_empty())
            .ok_or_else(|| {
                projection_error("unavailable math is missing its retained source text")
            })?;
        edits.push((node.range(), Replacement::Text(source)));
        saw_fallback = true;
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

    if edits.is_empty() {
        return Ok((svg, unavailable || saw_fallback));
    }
    edits.sort_unstable_by_key(|(range, _)| (range.start, std::cmp::Reverse(range.end)));
    let mut output = BoundedSvgOutput::new(work);
    let mut cursor = 0;
    for (index, (range, replacement)) in edits.into_iter().enumerate() {
        checkpoint_loop(index, &mut checkpoint)?;
        if range.start < cursor {
            if range.end > cursor || !matches!(replacement, Replacement::Remove) {
                return Err(projection_error("overlapping unavailable math carriers"));
            }
            continue;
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
                crate::xml::escape_xml_serialized_text_into(&mut output, source)
            }
        }
        cursor = range.end;
    }
    output.push_str(&svg[cursor..]);
    Ok((Cow::Owned(output.finish()?), true))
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

fn legacy_carrier_has_readable_fallback<'a, 'input>(
    node: Node<'a, 'input>,
    is_svg: impl Fn(Node<'a, 'input>, &str) -> bool,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<bool> {
    let root_namespace = node.document().root_element().tag_name().namespace();
    if element_has_readable_text(node, root_namespace, checkpoint)? {
        return Ok(true);
    }
    let mut foreign_object = None;
    for (depth, ancestor) in node.ancestors().enumerate() {
        checkpoint_loop(depth, checkpoint)?;
        if ancestor.is_element() && is_non_rendered_element(ancestor.tag_name().name()) {
            return Ok(false);
        }
        if foreign_object.is_none() && is_svg(ancestor, "foreignObject") {
            foreign_object = Some(ancestor);
        }
    }
    let Some(foreign_object) = foreign_object else {
        return Ok(false);
    };
    let Some(switch) = foreign_object
        .parent_element()
        .filter(|parent| is_svg(*parent, "switch"))
    else {
        return Ok(false);
    };
    for (child_index, sibling) in switch.children().filter(Node::is_element).enumerate() {
        checkpoint_loop(child_index, checkpoint)?;
        if is_svg(sibling, "foreignObject") {
            continue;
        }
        for (desc_index, descendant) in sibling.descendants().filter(Node::is_element).enumerate() {
            checkpoint_loop(desc_index, checkpoint)?;
            if is_svg(descendant, "text")
                && element_has_readable_text(descendant, root_namespace, checkpoint)?
            {
                return Ok(true);
            }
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
        let (output, residual) =
            fallback_unavailable_math(Cow::Borrowed(&svg), Some(&evidence), &work).unwrap();
        assert!(residual);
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
        let (output, residual) =
            fallback_unavailable_math(Cow::Borrowed(&svg), Some(&evidence), &work).unwrap();
        assert!(residual);
        assert!(output.contains("Line 1"), "{output}");
        assert!(output.contains("$$x$$"), "{output}");
        assert!(output.contains("Line 3"), "{output}");
        assert_eq!(output.matches("<text ").count(), 3, "{output}");
        assert!(!output.contains("<switch"), "{output}");
        assert!(!output.contains("<foreignObject"), "{output}");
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
        let partial_err =
            fallback_unavailable_math(Cow::Borrowed(&one_svg), Some(&evidence), &work).unwrap_err();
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
        let error = fallback_unavailable_math(Cow::Borrowed(glyph_only), None, &work).unwrap_err();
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
        let (output, residual) =
            fallback_unavailable_math(Cow::Borrowed(with_switch_text), None, &work).unwrap();
        assert!(residual);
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
        let (output, residual) =
            fallback_unavailable_math(Cow::Borrowed(svg), None, &work).unwrap();
        assert!(!residual);
        assert_eq!(output.as_ref(), svg);
    }

    #[test]
    fn legacy_math_requires_renderable_text_and_accepts_a_marked_switch_branch() {
        super::super::check_legacy_math_fallback_renderable_text();
    }
}
