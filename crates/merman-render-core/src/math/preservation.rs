use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque, hash_map::Entry};

use cssparser::{Delimiter, ParseError, Parser, Token};
use merman_model::operation::OperationPhase;
use roxmltree::{Document, Node, NodeId};
use sha2::{Digest as _, Sha256};

use super::evidence::update_len_prefixed;
use crate::resources::{OperationWorkMeter, ResourceLimitPhase};
use crate::svg_css::{CssResourceUrl, visit_css_resource_urls};
use crate::svg_scan::checkpoint_loop;
use crate::svg_xml::{SVG_NAMESPACE, validate_well_formed_svg_with_controls};
use crate::{Error, Result};

const SWITCH_ATTRIBUTE: &str = "data-merman-prepared-math-switch";
const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

type Digest = [u8; 32];

#[derive(PartialEq, Eq)]
struct StyleSnapshot {
    element: Digest,
    raw: Digest,
    context: Digest,
}

#[derive(Clone, Copy)]
enum IdEntry<'doc, 'input> {
    Unique {
        node: Node<'doc, 'input>,
        parent_context: Digest,
    },
    Duplicate,
}

/// The renderer-owned SVG state that opaque postprocessors must preserve.
#[derive(PartialEq, Eq)]
pub struct PreparedMathCarrierSnapshot {
    enforce_backend_depth: bool,
    root: Digest,
    root_style: Vec<String>,
    styles: Vec<StyleSnapshot>,
    carriers: Vec<(Digest, Digest)>,
    reserved: Vec<(Digest, Digest)>,
    ancestor_uses: Vec<(Digest, Digest)>,
    referenced_defs: BTreeMap<String, Option<(Digest, Digest)>>,
}

impl PreparedMathCarrierSnapshot {
    pub fn capture(
        svg: &str,
        work: &OperationWorkMeter,
        enforce_backend_depth: bool,
    ) -> Result<Self> {
        let mut checkpoint = || {
            work.checkpoint(OperationPhase::Postprocess)
                .map_err(Error::from)
        };
        checkpoint()?;
        // roxmltree parses iteratively. Only native admission requires the backend depth ceiling.
        work.preflight_svg_byte_count(
            svg.len(),
            ResourceLimitPhase::SvgPostprocess,
            OperationPhase::Postprocess,
        )?;
        work.charge_work(1 + svg.len() / (16 * 1024), OperationPhase::Postprocess)?;
        validate_well_formed_svg_with_controls(
            svg,
            &mut checkpoint,
            &mut |elements, tree_depth| {
                if enforce_backend_depth {
                    work.preflight_svg_structure(
                        elements,
                        tree_depth,
                        OperationPhase::Postprocess,
                    )?;
                } else {
                    work.preflight_svg_element_count(elements, OperationPhase::Postprocess)?;
                }
                Ok(())
            },
        )
        .map_err(|error| match error {
            Error::Cancelled(_) | Error::ResourceLimitExceeded(_) => error,
            other => preservation_error(format!("malformed prepared-math carrier SVG: {other}")),
        })?;
        checkpoint()?;
        let document = Document::parse(svg).map_err(|error| {
            preservation_error(format!("malformed prepared-math carrier SVG: {error}"))
        })?;
        checkpoint()?;
        let root = document.root_element();

        let mut styles = Vec::new();
        let mut style_nodes = Vec::new();
        let mut uses = Vec::new();
        let mut reserved = Vec::new();
        let mut candidate_carriers = Vec::new();
        let mut id_map: HashMap<&str, IdEntry<'_, '_>> = HashMap::new();
        let mut relevant_ancestors: Vec<Node<'_, '_>> = Vec::new();
        let mut seen_relevant_ancestors: HashSet<NodeId> = HashSet::new();
        let mut ancestor_ids: HashSet<&str> = HashSet::new();

        // Single-pass iterative preorder DFS tracking ancestor digests and nearest foreignObject.
        let mut stack: Vec<DfsFrame<'_, '_>> = Vec::new();
        let mut foreign_object_stack: Vec<usize> = Vec::new();
        let mut visited_elements = 0usize;
        let mut current = Some(root);

        while let Some(node) = current {
            checkpoint_loop(visited_elements, &mut checkpoint)?;
            visited_elements = visited_elements.saturating_add(1);

            let is_root = stack.is_empty();
            let parent_context = stack.last().map_or([0; 32], |frame| frame.context_digest);
            let elem_digest = element_digest(node, is_root, &mut checkpoint)?;
            let context_digest = chain_digest(parent_context, elem_digest);

            // Native reference resolution indexes `id` by local name in every namespace.
            for (index, attribute) in node.attributes().enumerate() {
                checkpoint_loop(index, &mut checkpoint)?;
                if attribute.name() != "id" {
                    continue;
                }
                match id_map.entry(attribute.value()) {
                    Entry::Vacant(slot) => {
                        slot.insert(IdEntry::Unique {
                            node,
                            parent_context,
                        });
                    }
                    Entry::Occupied(mut slot) => {
                        slot.insert(IdEntry::Duplicate);
                    }
                }
            }

            let tag_name = node.tag_name().name();
            if tag_name.eq_ignore_ascii_case("style") {
                styles.push(StyleSnapshot {
                    element: elem_digest,
                    raw: hash_bytes(&svg[node.range()], work)?,
                    context: parent_context,
                });
                style_nodes.push(node);
            } else if tag_name == "use" {
                uses.push((node, parent_context));
            } else if tag_name == "switch"
                && unqualified_attribute(node, SWITCH_ATTRIBUTE) == Some("v1")
            {
                candidate_carriers.push((node, parent_context));
                mark_relevant_ancestors(
                    &stack,
                    Some(node),
                    &mut seen_relevant_ancestors,
                    &mut relevant_ancestors,
                    &mut ancestor_ids,
                    &mut checkpoint,
                )?;
            }

            if has_reserved_math_attribute(node, &mut checkpoint)? {
                reserved.push((elem_digest, parent_context));
                mark_relevant_ancestors(
                    &stack,
                    Some(node),
                    &mut seen_relevant_ancestors,
                    &mut relevant_ancestors,
                    &mut ancestor_ids,
                    &mut checkpoint,
                )?;
                if let Some(&fo_index) = foreign_object_stack.last() {
                    let fo = stack[fo_index].node;
                    let fo_parent_context = if fo_index == 0 {
                        [0; 32]
                    } else {
                        stack[fo_index - 1].context_digest
                    };
                    candidate_carriers.push((fo, fo_parent_context));
                } else {
                    // Non-foreignObject carriers (projected `<use>`, projected `<defs>` groups,
                    // declined `<text>` labels) must digest their full subtree.
                    candidate_carriers.push((node, parent_context));
                }
            }

            let is_foreign_object = tag_name == "foreignObject";
            if is_foreign_object {
                foreign_object_stack.push(stack.len());
            }
            let first_child = first_element_child(node);
            stack.push(DfsFrame {
                node,
                next_child: first_child,
                context_digest,
                is_foreign_object,
            });

            current = loop {
                let Some(top) = stack.last_mut() else {
                    break None;
                };
                if let Some(child) = top.next_child {
                    top.next_child = next_element_sibling(child);
                    break Some(child);
                }
                if top.is_foreign_object {
                    foreign_object_stack.pop();
                }
                stack.pop();
            };
        }

        // Deduplicate nested carriers by keeping only maximal byte ranges (O(N) total hashed).
        candidate_carriers.sort_unstable_by_key(|(node, _)| {
            (node.range().start, std::cmp::Reverse(node.range().end))
        });
        let mut carriers = Vec::with_capacity(candidate_carriers.len());
        let mut maximal_carriers = Vec::with_capacity(candidate_carriers.len());
        let mut max_end = 0usize;
        for (index, (node, parent_context)) in candidate_carriers.into_iter().enumerate() {
            checkpoint_loop(index, &mut checkpoint)?;
            let range = node.range();
            if range.end <= max_end {
                continue;
            }
            max_end = range.end;
            carriers.push((hash_bytes(&svg[range], work)?, parent_context));
            maximal_carriers.push(node);
        }

        let mut concrete_ref_queue: VecDeque<String> = VecDeque::new();
        for (index, ancestor) in relevant_ancestors.into_iter().enumerate() {
            checkpoint_loop(index, &mut checkpoint)?;
            collect_element_concrete_refs(ancestor, &mut concrete_ref_queue, work)?;
        }
        let mut scanned_ref_nodes = HashSet::new();
        for (index, carrier) in maximal_carriers.into_iter().enumerate() {
            checkpoint_loop(index, &mut checkpoint)?;
            collect_subtree_concrete_refs(
                carrier,
                &mut concrete_ref_queue,
                &mut scanned_ref_nodes,
                work,
            )?;
        }

        let mut visited_defs: HashSet<String> = HashSet::new();
        let mut referenced_defs: BTreeMap<String, Option<(Digest, Digest)>> = BTreeMap::new();
        resolve_concrete_defs(
            svg,
            &id_map,
            &mut concrete_ref_queue,
            &mut visited_defs,
            &mut referenced_defs,
            &mut scanned_ref_nodes,
            work,
        )?;

        // Also track local definitions referenced from `<style>` elements (conditional URLs).
        for (index, style_node) in style_nodes.into_iter().enumerate() {
            checkpoint_loop(index, &mut checkpoint)?;
            let mut css = String::new();
            for (child_idx, child) in style_node.children().enumerate() {
                checkpoint_loop(child_idx, &mut checkpoint)?;
                if let Some(text) = child.text() {
                    work.charge(1 + text.len() / 256)?;
                    css.push_str(text);
                }
            }
            let mut style_fragments = Vec::new();
            collect_css_fragments(&css, &mut style_fragments, work)?;
            for fragment in style_fragments {
                if visited_defs.contains(&fragment) {
                    continue;
                }
                match id_map.get(fragment.as_str()) {
                    Some(IdEntry::Unique { .. }) => {
                        concrete_ref_queue.push_back(fragment);
                    }
                    Some(IdEntry::Duplicate) => {
                        return Err(preservation_error(format!(
                            "stylesheet references ambiguous local definition `#{fragment}`"
                        )));
                    }
                    None => {
                        referenced_defs.entry(fragment).or_insert(None);
                    }
                }
            }
        }
        resolve_concrete_defs(
            svg,
            &id_map,
            &mut concrete_ref_queue,
            &mut visited_defs,
            &mut referenced_defs,
            &mut scanned_ref_nodes,
            work,
        )?;

        let mut ancestor_uses = Vec::new();
        for (index, (node, parent_context)) in uses.into_iter().enumerate() {
            checkpoint_loop(index, &mut checkpoint)?;
            let targets_ancestor = node.attributes().any(|attribute| {
                let is_href = (attribute.namespace().is_none() && attribute.name() == "href")
                    || (attribute.namespace() == Some(XLINK_NAMESPACE)
                        && attribute.name() == "href");
                is_href
                    && trim_css_whitespace(attribute.value())
                        .strip_prefix('#')
                        .is_some_and(|target| ancestor_ids.contains(target))
            });
            if targets_ancestor {
                ancestor_uses.push((hash_bytes(&svg[node.range()], work)?, parent_context));
            }
        }

        let root_digest = element_digest(root, true, &mut checkpoint)?;
        let root_style = root_style(
            unqualified_attribute(root, "style").unwrap_or_default(),
            &mut checkpoint,
        )?;

        Ok(Self {
            enforce_backend_depth,
            root: root_digest,
            root_style,
            styles,
            carriers,
            reserved,
            ancestor_uses,
            referenced_defs,
        })
    }

    pub fn verify(&self, svg: &str, work: &OperationWorkMeter) -> Result<()> {
        let actual = Self::capture(svg, work, self.enforce_backend_depth)?;
        let mut changed = Vec::new();
        for (differs, invariant) in [
            (
                self.root != actual.root,
                "root element attributes or namespaces",
            ),
            (
                self.root_style != actual.root_style,
                "root style (non-background-color declarations)",
            ),
            (
                self.styles != actual.styles,
                "<style> elements or their context",
            ),
            (
                self.carriers != actual.carriers,
                "prepared-math carrier subtree or ancestor chain",
            ),
            (
                self.reserved != actual.reserved,
                "reserved math attributes or their context",
            ),
            (
                self.ancestor_uses != actual.ancestor_uses,
                "<use> targeting a math ancestor",
            ),
            (
                self.referenced_defs != actual.referenced_defs,
                "referenced <defs> or local fragment targets",
            ),
        ] {
            if differs {
                changed.push(invariant);
            }
        }
        work.checkpoint(OperationPhase::Postprocess)?;
        if changed.is_empty() {
            Ok(())
        } else {
            Err(preservation_error(format!(
                "changed {}",
                changed.join(", ")
            )))
        }
    }

    /// Verifies one opaque pass and identifies it without changing the error classification.
    pub fn verify_after_pass(
        &self,
        svg: &str,
        work: &OperationWorkMeter,
        name: &str,
    ) -> Result<()> {
        self.verify(svg, work)
            .map_err(|error| Self::attribute_pass_error(error, name))
    }

    #[doc(hidden)]
    pub fn attribute_pass_error(error: Error, name: &str) -> Error {
        match error {
            Error::SvgPostprocess { message, .. } => preservation_error(format!(
                "postprocessor `{name}` did not preserve prepared math: {message}. Scope family-specific passes with SvgPipeline::with_family_postprocessor, leave math carriers and their styles intact, or use theme configuration or RootBackgroundPostprocessor for styling."
            )),
            other => other,
        }
    }
}

fn first_element_child<'doc, 'input>(node: Node<'doc, 'input>) -> Option<Node<'doc, 'input>> {
    node.children().find(Node::is_element)
}

fn next_element_sibling<'doc, 'input>(mut node: Node<'doc, 'input>) -> Option<Node<'doc, 'input>> {
    while let Some(sibling) = node.next_sibling() {
        if sibling.is_element() {
            return Some(sibling);
        }
        node = sibling;
    }
    None
}

fn unqualified_attribute<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|attribute| attribute.namespace().is_none() && attribute.name() == name)
        .map(|attribute| attribute.value())
}

fn has_reserved_math_attribute(
    node: Node<'_, '_>,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<bool> {
    for (index, attribute) in node.attributes().enumerate() {
        checkpoint_loop(index, checkpoint)?;
        if attribute.namespace().is_none()
            && (attribute.name().starts_with("data-merman-prepared-math-")
                || attribute.name() == super::LEGACY_NATIVE_ATTRIBUTE)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

struct DfsFrame<'doc, 'input> {
    node: Node<'doc, 'input>,
    next_child: Option<Node<'doc, 'input>>,
    context_digest: Digest,
    is_foreign_object: bool,
}

fn mark_relevant_ancestors<'doc, 'input, F>(
    stack: &[DfsFrame<'doc, 'input>],
    current: Option<Node<'doc, 'input>>,
    seen: &mut HashSet<NodeId>,
    relevant: &mut Vec<Node<'doc, 'input>>,
    ancestor_ids: &mut HashSet<&'doc str>,
    checkpoint: &mut F,
) -> Result<()>
where
    F: FnMut() -> Result<()>,
{
    if let Some(node) = current
        && seen.insert(node.id())
    {
        relevant.push(node);
        collect_ancestor_ids(node, ancestor_ids, checkpoint)?;
    }
    for (index, frame) in stack.iter().rev().enumerate() {
        checkpoint_loop(index, checkpoint)?;
        let node = frame.node;
        if !seen.insert(node.id()) {
            break;
        }
        relevant.push(node);
        collect_ancestor_ids(node, ancestor_ids, checkpoint)?;
    }
    Ok(())
}

fn collect_ancestor_ids<'doc>(
    node: Node<'doc, '_>,
    ids: &mut HashSet<&'doc str>,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<()> {
    for (index, attribute) in node.attributes().enumerate() {
        checkpoint_loop(index, checkpoint)?;
        if attribute.name() == "id" {
            ids.insert(attribute.value());
        }
    }
    Ok(())
}

fn is_css_reference_attribute(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "style"
            | "background"
            | "background-image"
            | "fill"
            | "stroke"
            | "filter"
            | "clip-path"
            | "mask"
            | "marker"
            | "marker-start"
            | "marker-mid"
            | "marker-end"
            | "cursor"
            | "color-profile"
    )
}

fn collect_css_fragments(
    css: &str,
    out: &mut Vec<String>,
    work: &OperationWorkMeter,
) -> Result<()> {
    work.checkpoint(OperationPhase::Postprocess)?;
    work.charge(1 + css.len() / 256)?;
    let mut observe_error: Option<Error> = None;
    let mut seen = 0usize;
    let scan_result = visit_css_resource_urls(css, |url| {
        if observe_error.is_some() {
            return;
        }
        seen = seen.saturating_add(1);
        if seen.is_multiple_of(64)
            && let Err(error) = work.checkpoint(OperationPhase::Postprocess)
        {
            observe_error = Some(Error::from(error));
            return;
        }
        if let CssResourceUrl::SameDocumentFragment(fragment) = url {
            out.push(fragment.to_owned());
        }
    });
    if let Some(error) = observe_error {
        return Err(error);
    }
    scan_result.map_err(|error| {
        preservation_error(format!(
            "failed to resolve CSS resource references in prepared-math context: {error}"
        ))
    })
}

fn collect_element_concrete_refs(
    node: Node<'_, '_>,
    queue: &mut VecDeque<String>,
    work: &OperationWorkMeter,
) -> Result<()> {
    let mut checkpoint = || {
        work.checkpoint(OperationPhase::Postprocess)
            .map_err(Error::from)
    };
    let is_anchor = node.tag_name().name().eq_ignore_ascii_case("a");
    for (index, attribute) in node.attributes().enumerate() {
        checkpoint_loop(index, &mut checkpoint)?;
        let is_href = (attribute.namespace().is_none() && attribute.name() == "href")
            || (attribute.namespace() == Some(XLINK_NAMESPACE) && attribute.name() == "href");
        if is_href {
            if !is_anchor
                && let Some(target) = trim_css_whitespace(attribute.value())
                    .strip_prefix('#')
                    .filter(|target| !target.is_empty())
            {
                queue.push_back(target.to_owned());
            }
            continue;
        }
        if matches!(
            attribute.namespace(),
            None | Some(SVG_NAMESPACE | XLINK_NAMESPACE | XML_NAMESPACE)
        ) && is_css_reference_attribute(attribute.name())
        {
            let mut fragments = Vec::new();
            collect_css_fragments(attribute.value(), &mut fragments, work)?;
            queue.extend(fragments);
        }
    }
    Ok(())
}

fn collect_subtree_concrete_refs(
    root: Node<'_, '_>,
    queue: &mut VecDeque<String>,
    scanned_ref_nodes: &mut HashSet<NodeId>,
    work: &OperationWorkMeter,
) -> Result<()> {
    let mut checkpoint = || {
        work.checkpoint(OperationPhase::Postprocess)
            .map_err(Error::from)
    };
    // A previously scanned root also covers all its descendants.
    let mut pending = vec![root];
    let mut index = 0;
    while let Some(node) = pending.pop() {
        checkpoint_loop(index, &mut checkpoint)?;
        index += 1;
        if !scanned_ref_nodes.insert(node.id()) {
            continue;
        }
        collect_element_concrete_refs(node, queue, work)?;
        for child in node.children().rev() {
            checkpoint_loop(index, &mut checkpoint)?;
            index += 1;
            if child.is_element() {
                pending.push(child);
            }
        }
    }
    Ok(())
}

fn resolve_concrete_defs(
    svg: &str,
    id_map: &HashMap<&str, IdEntry<'_, '_>>,
    queue: &mut VecDeque<String>,
    visited_defs: &mut HashSet<String>,
    referenced_defs: &mut BTreeMap<String, Option<(Digest, Digest)>>,
    scanned_ref_nodes: &mut HashSet<NodeId>,
    work: &OperationWorkMeter,
) -> Result<()> {
    while let Some(target_id) = queue.pop_front() {
        work.checkpoint(OperationPhase::Postprocess)?;
        if !visited_defs.insert(target_id.clone()) {
            continue;
        }
        work.charge_work(1, OperationPhase::Postprocess)?;
        match id_map.get(target_id.as_str()) {
            Some(IdEntry::Unique {
                node,
                parent_context,
            }) => {
                let digest = hash_bytes(&svg[node.range()], work)?;
                referenced_defs.insert(target_id, Some((digest, *parent_context)));
                collect_subtree_concrete_refs(*node, queue, scanned_ref_nodes, work)?;
            }
            Some(IdEntry::Duplicate) => {
                return Err(preservation_error(format!(
                    "referenced local definition `#{target_id}` is ambiguous"
                )));
            }
            None => {
                return Err(preservation_error(format!(
                    "referenced local definition `#{target_id}` could not be resolved"
                )));
            }
        }
    }
    Ok(())
}

fn preservation_error(message: impl Into<String>) -> Error {
    Error::svg_postprocess("prepared-math-terminal-receipt", message)
}

fn chain_digest(parent: Digest, element: Digest) -> Digest {
    let mut hasher = Sha256::new();
    hasher.update(parent);
    hasher.update(element);
    hasher.finalize().into()
}

fn hash_bytes(value: &str, work: &OperationWorkMeter) -> Result<Digest> {
    const CHUNK_BYTES: usize = 16 * 1024;
    work.charge_work(1 + value.len() / CHUNK_BYTES, OperationPhase::Postprocess)?;
    let mut hasher = Sha256::new();
    for chunk in value.as_bytes().chunks(CHUNK_BYTES) {
        work.checkpoint(OperationPhase::Postprocess)?;
        hasher.update(chunk);
    }
    Ok(hasher.finalize().into())
}

fn element_digest(
    node: Node<'_, '_>,
    ignore_root_style: bool,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<Digest> {
    let mut hasher = Sha256::new();
    let tag = node.tag_name();
    for value in [tag.namespace().unwrap_or_default(), tag.name()] {
        update_len_prefixed(&mut hasher, value.as_bytes());
    }
    let mut namespaces = Vec::new();
    for (index, namespace) in node.namespaces().enumerate() {
        checkpoint_loop(index, checkpoint)?;
        namespaces.push((namespace.name(), namespace.uri()));
    }
    namespaces.sort_unstable();
    update_len_prefixed(&mut hasher, &namespaces.len().to_le_bytes());
    for (index, (prefix, uri)) in namespaces.into_iter().enumerate() {
        checkpoint_loop(index, checkpoint)?;
        update_len_prefixed(&mut hasher, prefix.unwrap_or_default().as_bytes());
        update_len_prefixed(&mut hasher, uri.as_bytes());
    }
    let mut attributes = Vec::new();
    for (index, attribute) in node.attributes().enumerate() {
        checkpoint_loop(index, checkpoint)?;
        if ignore_root_style && attribute.namespace().is_none() && attribute.name() == "style" {
            continue;
        }
        attributes.push((attribute.namespace(), attribute.name(), attribute.value()));
    }
    attributes.sort_unstable();
    for (index, (namespace, name, value)) in attributes.into_iter().enumerate() {
        checkpoint_loop(index, checkpoint)?;
        update_len_prefixed(&mut hasher, namespace.unwrap_or_default().as_bytes());
        update_len_prefixed(&mut hasher, name.as_bytes());
        update_len_prefixed(&mut hasher, value.as_bytes());
    }
    Ok(hasher.finalize().into())
}

const fn is_css_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

fn trim_css_whitespace(value: &str) -> &str {
    value.trim_matches(is_css_whitespace)
}

fn root_style(style: &str, checkpoint: &mut impl FnMut() -> Result<()>) -> Result<Vec<String>> {
    let mut parser = Parser::new(style);
    let mut retained = Vec::new();
    while !parser.is_exhausted() {
        checkpoint()?;
        let start = parser.position();
        let mut cancel_error: Option<Error> = None;
        let background = parser.parse_until_before(Delimiter::Semicolon, |declaration| {
            declaration.expect_ident_matching("background-color")?;
            declaration.expect_colon()?;
            let value_start = declaration.position();
            let mut token_index = 0usize;
            while let Ok(token) = declaration.next() {
                if token_index.is_multiple_of(64)
                    && let Err(error) = checkpoint()
                {
                    cancel_error = Some(error);
                    return Ok::<_, ParseError<()>>(false);
                }
                token_index = token_index.saturating_add(1);
                if matches!(token, Token::BadUrl(_) | Token::BadString(_)) {
                    return Ok(false);
                }
            }
            if token_index == 0 {
                return Ok(false);
            }
            let raw_value = trim_css_whitespace(declaration.slice_from(value_start));
            if raw_value.is_empty()
                || raw_value.starts_with(char::is_whitespace)
                || raw_value.ends_with(char::is_whitespace)
            {
                return Ok(false);
            }
            let structural_value = if raw_value.contains(['\r', '\n', '\t']) {
                Cow::Owned(raw_value.replace(['\r', '\n', '\t'], " "))
            } else {
                Cow::Borrowed(raw_value)
            };
            Ok(
                merman_markup::style::is_safe_css_declaration_value(&structural_value)
                    && crate::mermaid_style::is_safe_css_interpolation_value(raw_value),
            )
        });
        if let Some(error) = cancel_error {
            return Err(error);
        }
        let raw = trim_css_whitespace(parser.slice_from(start));
        if background != Ok(true) && !raw.is_empty() {
            retained.push(raw.to_owned());
        }
        let _ = parser.expect_semicolon();
    }
    Ok(retained)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{RenderResourcePolicy, ResourceLimitId};
    use merman_model::OperationControl;

    fn meter() -> OperationWorkMeter {
        OperationWorkMeter::new(RenderResourcePolicy::interactive())
    }

    #[test]
    fn preservation_diagnostics_identify_each_invariant_and_name_the_pass() {
        let svg = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" style="opacity:1"><style>.a{fill:red}</style>"#,
            r#"<defs><clipPath id="clip"><rect width="42"/></clipPath></defs>"#,
            r##"<g id="carrier-parent" clip-path="url(#clip)"><foreignObject width="10">"##,
            r#"<span xmlns="http://www.w3.org/1999/xhtml" data-merman-prepared-math-occurrence="original">x</span>"#,
            "</foreignObject></g></svg>",
        );
        let work = meter();
        let snapshot = PreparedMathCarrierSnapshot::capture(svg, &work, true).unwrap();
        for (before, after, invariant) in [
            (
                r#"width="120""#,
                r#"width="99""#,
                "root element attributes or namespaces",
            ),
            (
                "opacity:1",
                "opacity:0",
                "root style (non-background-color declarations)",
            ),
            ("fill:red", "fill:blue", "<style> elements or their context"),
            (
                r#"width="10""#,
                r#"width="15""#,
                "prepared-math carrier subtree or ancestor chain",
            ),
            (
                "</svg>",
                r#"<g data-merman-prepared-math-occurrence="forged"/></svg>"#,
                "reserved math attributes",
            ),
            (
                "</svg>",
                r##"<use href="#carrier-parent"/></svg>"##,
                "<use> targeting a math ancestor",
            ),
            (
                r#"width="42""#,
                r#"width="40""#,
                "referenced <defs> or local fragment targets",
            ),
        ] {
            let edited = svg.replace(before, after);
            let Error::SvgPostprocess { pass, message } = snapshot
                .verify_after_pass(&edited, &work, "host-edit")
                .unwrap_err()
            else {
                panic!("expected prepared-math postprocess error");
            };
            assert_eq!(pass, "prepared-math-terminal-receipt");
            assert!(message.contains(invariant), "{message}");
            assert!(message.contains("`host-edit`"), "{message}");
            assert!(
                message.contains("SvgPipeline::with_family_postprocessor"),
                "{message}"
            );
        }
    }

    #[test]
    fn stylesheet_context_namespace_and_case_variants_are_preserved() {
        let base = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><style>.a{fill:red;}</style>"#,
            r#"<foreignObject width="10" height="10"><div xmlns="http://www.w3.org/1999/xhtml">"#,
            r#"<span class="merman-prepared-math" data-merman-prepared-math-native="v1" data-merman-prepared-math-occurrence="f/n/0">x</span>"#,
            r#"</div></foreignObject></svg>"#,
        );
        let work = meter();
        let snapshot = PreparedMathCarrierSnapshot::capture(base, &work, true).unwrap();

        let moved_into_foreign_object = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg">"#,
            r#"<foreignObject width="1" height="1"><style>.a{fill:red;}</style></foreignObject>"#,
            r#"<foreignObject width="10" height="10"><div xmlns="http://www.w3.org/1999/xhtml">"#,
            r#"<span class="merman-prepared-math" data-merman-prepared-math-native="v1" data-merman-prepared-math-occurrence="f/n/0">x</span>"#,
            r#"</div></foreignObject></svg>"#,
        );
        assert!(snapshot.verify(moved_into_foreign_object, &work).is_err());

        let introduced_uppercase_style = base.replace(
            "</svg>",
            "<STYLE>.merman-prepared-math-native{display:none;}</STYLE></svg>",
        );
        assert!(snapshot.verify(&introduced_uppercase_style, &work).is_err());

        let changed_namespace = base.replace("<style>", r#"<style xmlns="urn:other">"#);
        assert!(snapshot.verify(&changed_namespace, &work).is_err());
    }

    #[test]
    fn root_style_rejects_nbsp_property_prefix_and_allows_background_override() {
        let base = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" style="max-width: 400px; background-color: white;">"#,
            r#"<foreignObject width="10" height="10"><div xmlns="http://www.w3.org/1999/xhtml">"#,
            r#"<span class="merman-prepared-math" data-merman-prepared-math-native="v1" data-merman-prepared-math-occurrence="f/n/0">x</span>"#,
            r#"</div></foreignObject></svg>"#,
        );
        let work = meter();
        let snapshot = PreparedMathCarrierSnapshot::capture(base, &work, true).unwrap();

        let recolored = base.replace("background-color: white;", "background-color: #111827;");
        snapshot.verify(&recolored, &work).unwrap();

        let nbsp_mutated = base.replace("max-width: 400px;", "\u{00a0}max-width: 400px;");
        assert!(
            snapshot.verify(&nbsp_mutated, &work).is_err(),
            "U+00A0 is not CSS whitespace and disables max-width"
        );
    }

    #[test]
    fn referenced_clip_path_mutation_is_detected_even_when_ancestor_attr_unchanged() {
        let base = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg">"#,
            r#"<defs><clipPath id="math-clip"><rect width="100" height="40"/></clipPath></defs>"#,
            r##"<g clip-path="url(#math-clip)"><foreignObject width="10" height="10">"##,
            r#"<div xmlns="http://www.w3.org/1999/xhtml">"#,
            r#"<span class="merman-prepared-math" data-merman-prepared-math-native="v1" data-merman-prepared-math-occurrence="f/n/0">x</span>"#,
            r#"</div></foreignObject></g></svg>"#,
        );
        let work = meter();
        let snapshot = PreparedMathCarrierSnapshot::capture(base, &work, true).unwrap();
        snapshot.verify(base, &work).unwrap();

        let shrunk_clip = base.replace(r#"width="100" height="40""#, r#"width="0" height="0""#);
        assert!(
            snapshot.verify(&shrunk_clip, &work).is_err(),
            "mutating referenced <clipPath> geometry must invalidate the snapshot"
        );
    }

    #[test]
    fn already_projected_defs_group_child_path_mutation_is_detected() {
        let base = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg">"#,
            r#"<defs><g id="m-0"><g><path d="M0 0h10v10z"/></g></g></defs>"#,
            r##"<use class="merman-prepared-math-native" data-merman-prepared-math-occurrence="f/n/0" href="#m-0"/>"##,
            r#"</svg>"#,
        );
        let work = meter();
        let snapshot = PreparedMathCarrierSnapshot::capture(base, &work, true).unwrap();
        snapshot.verify(base, &work).unwrap();

        let mutated_path = base.replace(r#"d="M0 0h10v10z""#, r#"d="M0 0""#);
        assert!(
            snapshot.verify(&mutated_path, &work).is_err(),
            "mutating a projected <defs> child <path> must invalidate the snapshot"
        );
    }

    #[test]
    fn rejects_added_use_of_an_ancestor_with_a_namespaced_id() {
        let svg = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><g xml:id="label">"#,
            r#"<text data-merman-prepared-math-occurrence="f/n/0">x</text>"#,
            "</g></svg>",
        );
        let work = meter();
        let snapshot = PreparedMathCarrierSnapshot::capture(svg, &work, false).unwrap();
        let copied = svg.replace("</svg>", r##"<use href="#label"/></svg>"##);
        assert!(snapshot.verify(&copied, &work).is_err());
    }

    #[test]
    fn namespaced_attributes_do_not_spoof_root_style_or_reserved_markers() {
        let base = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:host="urn:host" style="max-width: 100px;">"#,
            r#"<foreignObject width="10" height="10"><div xmlns="http://www.w3.org/1999/xhtml">"#,
            r#"<span class="merman-prepared-math" data-merman-prepared-math-native="v1" data-merman-prepared-math-occurrence="f/n/0">x</span>"#,
            r#"</div></foreignObject></svg>"#,
        );
        let work = meter();
        let snapshot = PreparedMathCarrierSnapshot::capture(base, &work, true).unwrap();

        let spoofed_style = base.replace(
            r#"style="max-width: 100px;""#,
            r#"host:style="background-color: red;" style="max-width: 100px;""#,
        );
        assert!(snapshot.verify(&spoofed_style, &work).is_err());
    }

    #[test]
    fn enforces_xml_depth_budget_and_cancellation() {
        let work = meter();
        let depth = crate::resources::MAX_RESVG_TREE_DEPTH + 2;
        let deep = format!("<svg>{}{}</svg>", "<g>".repeat(depth), "</g>".repeat(depth));
        assert!(matches!(
            PreparedMathCarrierSnapshot::capture(&deep, &work, true),
            Err(Error::ResourceLimitExceeded(_))
        ));
        let observational_work = meter();
        let snapshot =
            PreparedMathCarrierSnapshot::capture("<svg/>", &observational_work, false).unwrap();
        snapshot.verify(&deep, &observational_work).unwrap();

        let tight_elements = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgElements, 3)
            .unwrap();
        let tight_work = OperationWorkMeter::new(tight_elements);
        assert!(matches!(
            PreparedMathCarrierSnapshot::capture("<svg><g/><g/><g/></svg>", &tight_work, false),
            Err(Error::ResourceLimitExceeded(_))
        ));

        let control = OperationControl::new();
        control.cancel();
        let cancelled =
            OperationWorkMeter::new_with_control(RenderResourcePolicy::interactive(), control);
        assert!(matches!(
            PreparedMathCarrierSnapshot::capture("<svg/>", &cancelled, false),
            Err(Error::Cancelled(_))
        ));
    }

    #[test]
    fn tracks_namespaced_paint_references_and_scans_nested_definitions_once() {
        let work = meter();
        let svg = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:s="http://www.w3.org/2000/svg">"#,
            r#"<defs><g id="outer"><g id="inner"><path s:fill="url(#paint)"/></g></g>"#,
            r#"<linearGradient id="paint"><stop stop-color="red"/></linearGradient></defs>"#,
            r#"<g s:clip-path="url(#outer)" mask="url(#inner)" data-merman-prepared-math-occurrence="f/n/0"/>"#,
            "</svg>",
        );
        let snapshot = PreparedMathCarrierSnapshot::capture(svg, &work, false).unwrap();
        assert!(snapshot.verify(&svg.replace("red", "blue"), &work).is_err());

        let document = Document::parse(svg).unwrap();
        let outer = document
            .descendants()
            .find(|node| node.attribute("id") == Some("outer"))
            .unwrap();
        let inner = first_element_child(outer).unwrap();
        let mut queue = VecDeque::new();
        let mut scanned = HashSet::new();
        for definition in [inner, outer, inner] {
            collect_subtree_concrete_refs(definition, &mut queue, &mut scanned, &work).unwrap();
        }
        assert_eq!(queue, ["paint"]);
    }

    #[test]
    fn byte_hashing_consumes_work_budget_before_hashing() {
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
            .unwrap();
        let work = OperationWorkMeter::new(policy);
        assert!(matches!(
            hash_bytes(&"x".repeat(16 * 1024), &work),
            Err(Error::ResourceLimitExceeded(_))
        ));
    }
}
