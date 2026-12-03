mod css_refs;

use css_refs::{
    EffectDeclaration, ElementDomView, FLAT_UNION_LIMIT, FilterTargetList,
    MatchedStylesheetReferences, PaintInheritance, StyleReferenceDeclarations, StylesheetGroupKind,
    StylesheetReferenceGroup, StylesheetReferenceRule, StylesheetRuleIndex, SvgStyleTag,
    collect_filter_url_targets, collect_stylesheet_reference_rules, is_css_inherit,
    merge_filter_target_max, parse_func_iri_fragment, parse_paint_inheritance,
    parse_reference_declarations,
};

#[cfg(test)]
use crate::resources::{RenderResourcePolicy, ResourceLimitId};
use crate::svg_xml::SvgStructureMetrics;
use crate::svg_xml::{
    SVG_NAMESPACE, SvgXmlVisitor, is_svg_element_namespace, resolve_xml_reference_value,
};
#[cfg(test)]
use crate::svg_xml::{XML_VALIDATION_PASS, validate_xml_characters, xml_validation_error};
use crate::{Error, Result};
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::{NamespaceResolver, ResolveResult};
use quick_xml::reader::NsReader;
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use svgtypes::{FuncIRI, IRI, Length, SimplePathSegment, SimplifyingPathParser};

use super::SvgValidation;
use super::resource_closure::{SvgResourceClosure, SvgResourceClosureBuilder};
use super::text_tracking::{SvgFontSeal, SvgTextContentTracker};
use crate::svg_safety::{
    CssValidationError, is_data_url, matches_active_svg_element,
    parsed_attribute_violates_resvg_contract, validate_resvg_css_declaration_list_with_checkpoints,
    validate_resvg_css_stylesheet_with_checkpoints,
};
use crate::svg_scan::checkpoint_loop;

const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
const VALIDATION_PASS: &str = "validate-resvg-compatible-svg";

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ReferenceAnalysisWork {
    dependency_nodes: usize,
    tree_edges: usize,
    postorder_slots: usize,
    occurrence_slots: usize,
    occurrence_edges: usize,
}

#[cfg(test)]
thread_local! {
    static REFERENCE_ANALYSIS_WORK: std::cell::Cell<Option<ReferenceAnalysisWork>> = const {
        std::cell::Cell::new(None)
    };
}

#[cfg(test)]
fn record_reference_analysis_work(update: impl FnOnce(&mut ReferenceAnalysisWork)) {
    if let Some(mut work) = REFERENCE_ANALYSIS_WORK.get() {
        update(&mut work);
        REFERENCE_ANALYSIS_WORK.set(Some(work));
    }
}

#[cfg(test)]
fn measure_reference_analysis_work<T>(operation: impl FnOnce() -> T) -> (T, ReferenceAnalysisWork) {
    struct Restore(Option<ReferenceAnalysisWork>);
    impl Drop for Restore {
        fn drop(&mut self) {
            REFERENCE_ANALYSIS_WORK.set(self.0);
        }
    }

    let _restore = Restore(REFERENCE_ANALYSIS_WORK.replace(Some(Default::default())));
    let output = operation();
    let work = REFERENCE_ANALYSIS_WORK
        .get()
        .expect("reference analysis scope is active");
    (output, work)
}

/// Validates XML at operations that explicitly consume an opaque SVG document.
#[cfg(test)]
fn validate_well_formed_svg(svg: &str, limits: RenderResourcePolicy) -> Result<()> {
    let mut checkpoint = || Ok(());
    validate_well_formed_svg_with_checkpoint(svg, limits, &mut checkpoint)
}

#[cfg(test)]
pub(crate) fn validate_well_formed_svg_with_checkpoint(
    svg: &str,
    limits: RenderResourcePolicy,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<()> {
    validate_well_formed_svg_with_controls(svg, checkpoint, &mut |elements, _tree_depth| {
        limits.check_svg_element_count(elements).map_err(Into::into)
    })
    .map(|_| ())
}

pub(super) fn validate_well_formed_svg_with_controls(
    svg: &str,
    checkpoint: &mut impl FnMut() -> Result<()>,
    check_structure: &mut impl FnMut(usize, usize) -> Result<()>,
) -> Result<SvgStructureMetrics> {
    #[cfg(any(test, feature = "test-support"))]
    super::test_support::record_xml_walk(svg);
    crate::svg_xml::validate_well_formed_svg_with_controls(svg, checkpoint, check_structure)
}

fn visit_svg_references(
    svg: &str,
    checkpoint: &mut dyn FnMut() -> Result<()>,
    check_structure: &mut dyn FnMut(usize, usize) -> Result<()>,
    observe_element: &mut dyn FnMut(ValidatedElement, usize) -> Result<()>,
) -> Result<SvgStructureMetrics> {
    #[cfg(any(test, feature = "test-support"))]
    super::test_support::record_xml_walk(svg);
    crate::svg_xml::visit_well_formed_svg_with_controls(
        svg,
        checkpoint,
        check_structure,
        &mut ReferenceVisitor(observe_element),
    )
}

struct ReferenceVisitor<'a>(&'a mut dyn FnMut(ValidatedElement, usize) -> Result<()>);

impl SvgXmlVisitor for ReferenceVisitor<'_> {
    type Attributes<'xml> = ReferenceAttributes<'xml>;
    type Element = ValidatedElement;

    fn begin<'xml>(
        &mut self,
        local_name: &'xml str,
        is_svg: bool,
    ) -> Option<Self::Attributes<'xml>> {
        Some(ReferenceAttributes::new(local_name, is_svg))
    }

    fn attribute<'xml>(
        &mut self,
        references: &mut Self::Attributes<'xml>,
        namespace: ResolveResult<'_>,
        name: &str,
        value: Cow<'xml, str>,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        let is_unbound = matches!(&namespace, ResolveResult::Unbound);
        let is_xlink = matches!(
            &namespace,
            ResolveResult::Bound(namespace) if namespace.as_ref() == XLINK_NAMESPACE
        );
        references.observe_raw_attribute(name, is_unbound, is_xlink, &value);
        if usvg_consumes_attribute_namespace(namespace)? {
            references.observe(name, is_unbound, &value, checkpoint)?;
        }
        Ok(())
    }

    fn finish(&mut self, references: Self::Attributes<'_>) -> Self::Element {
        references.finish()
    }

    fn element(&mut self, element: Self::Element, depth: usize) -> Result<()> {
        (self.0)(element, depth)
    }
}

/// Validates the terminal XML contract consumed by usvg/resvg.
///
/// This check deliberately does not claim that an SVG is safe to insert into a browser DOM. DOM
/// embedding needs a separate browser-oriented policy for navigation, network access, and HTML
/// integration.
#[cfg(test)]
pub(crate) fn validate_resvg_compatible_svg(
    svg: &str,
    limits: RenderResourcePolicy,
) -> Result<TerminalSvgValidation> {
    validate_resvg_compatible_svg_inner(svg, limits)
}

#[cfg(test)]
fn validate_resvg_compatible_svg_inner(
    svg: &str,
    limits: RenderResourcePolicy,
) -> Result<TerminalSvgValidation> {
    let mut checkpoint = || Ok(());
    let raw_structure =
        validate_well_formed_svg_with_controls(svg, &mut checkpoint, &mut |elements, _| {
            limits.check_svg_element_count(elements).map_err(Into::into)
        })?;
    validate_resvg_compatible_svg_after_xml_with_structure(
        svg,
        raw_structure,
        &mut checkpoint,
        &mut |elements, tree_depth| {
            limits
                .check_svg_structure(elements, tree_depth)
                .map_err(Into::into)
        },
        &mut |value| {
            limits
                .check_svg_backend_coordinate_magnitude(value)
                .map_err(Into::into)
        },
    )
}

impl SvgValidation<'_> {
    /// Validates XML structure and the operation's element allowance.
    pub fn validate_xml(self, svg: &str) -> Result<SvgStructureMetrics> {
        validate_well_formed_svg_with_controls(
            svg,
            &mut || self.checkpoint(),
            &mut |elements, _tree_depth| {
                self.resource_policy()
                    .check_svg_element_count(elements)
                    .map_err(|error| self.terminate_resource_error(error))
            },
        )
    }

    /// Validates and accounts for an SVG before native consumption.
    pub fn validate_native(self, svg: &str) -> Result<TerminalSvgValidation> {
        validate_resvg_svg_for_consumer(svg, self, true)
    }

    /// Observes native compatibility without terminating on backend-only constraints.
    pub fn observe_native_compatibility(self, svg: &str) -> Result<TerminalSvgValidation> {
        validate_resvg_svg_for_consumer(svg, self, false)
    }

    /// Checks the explicit budgets of an opaque SVG without granting native compatibility.
    pub fn check_resource_budget(self, svg: &str) -> Result<()> {
        check_svg_resource_budget_with_controls(
            svg,
            &mut || self.checkpoint(),
            &mut |elements, _| self.preflight_svg_element_count(elements),
        )
    }
}

fn validate_resvg_svg_for_consumer(
    svg: &str,
    execution: SvgValidation<'_>,
    native_required: bool,
) -> Result<TerminalSvgValidation> {
    #[cfg(any(test, feature = "test-support"))]
    super::test_support::record_terminal_validation(svg);
    let mut checkpoint = || execution.checkpoint();
    let mut check_structure = |elements, tree_depth| {
        if native_required {
            execution.preflight_svg_structure(elements, tree_depth)
        } else {
            execution.preflight_svg_element_count(elements)?;
            execution
                .resource_policy()
                .check_svg_structure(elements, tree_depth)
                .map_err(Into::into)
        }
    };
    let raw_structure =
        validate_well_formed_svg_with_controls(svg, &mut checkpoint, &mut check_structure)?;
    validate_resvg_compatible_svg_after_xml_with_structure(
        svg,
        raw_structure,
        &mut checkpoint,
        &mut check_structure,
        &mut |value| {
            execution
                .resource_policy()
                .check_svg_backend_coordinate_magnitude(value)
                .map_err(|error| {
                    if native_required {
                        execution.terminate_resource_error(error)
                    } else {
                        error.into()
                    }
                })
        },
    )
}

fn check_svg_resource_budget_with_controls(
    svg: &str,
    checkpoint: &mut impl FnMut() -> Result<()>,
    check_structure: &mut impl FnMut(usize, usize) -> Result<()>,
) -> Result<()> {
    let mut references = SvgReferenceFacts::default();
    let mut stack = Vec::new();
    let raw_structure =
        visit_svg_references(svg, checkpoint, check_structure, &mut |element, depth| {
            stack.truncate(depth);
            let index = references.append(stack.last().copied(), element);
            stack.push(index);
            Ok(())
        })?;
    let summary = match analyze_svg_reference_facts_with_checkpoints::<false, _>(
        references,
        raw_structure,
        checkpoint,
    ) {
        Ok(summary) => summary,
        // Cyclic references do not prevent ordinary browser SVG publication. Native admission
        // separately requires a complete expansion plan before backend work.
        Err(ReferencePlanningError::Invalid(_)) => return checkpoint(),
        Err(ReferencePlanningError::Checkpoint(error)) => return Err(error),
    };
    checkpoint()?;
    check_structure(summary.structure.elements, summary.structure.max_tree_depth)
}

/// Reuses the ordinary XML reference collector for occurrence validation. This does not
/// certify native compatibility or replace the finalizer's resource-policy checks.
#[cfg(feature = "prepared-math-svg")]
pub(crate) fn plan_svg_occurrences_for_receipt_with_checkpoints(
    svg: &str,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<SvgReferencePlan> {
    checkpoint()?;
    let mut facts = SvgReferenceFacts::default();
    let mut stack = Vec::new();
    let structure = visit_svg_references(
        svg,
        checkpoint,
        &mut |_, _| Ok(()),
        &mut |element, depth| {
            stack.truncate(depth);
            let index = facts.append(stack.last().copied(), element);
            stack.push(index);
            Ok(())
        },
    )?;
    match analyze_svg_reference_facts_with_checkpoints::<true, _>(facts, structure, checkpoint) {
        Ok(analysis) => Ok(analysis.into_detailed_plan()),
        Err(ReferencePlanningError::Invalid(error)) => Err(validation_error(error)),
        Err(ReferencePlanningError::Checkpoint(error)) => Err(error),
    }
}

/// Reference-expansion work retained by a sealed resvg-compatible SVG.
///
/// The occurrence slice is ordered by source-document element encounter order. Exporters use it
/// to charge each inline resource once for every `<use>`-expanded instance before asking usvg to
/// decode that resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvgReferencePlan {
    expanded_elements: usize,
    max_tree_depth: usize,
    raw_element_occurrences: Box<[usize]>,
}

impl SvgReferencePlan {
    /// Returns the element count after same-document `<use>` expansion.
    pub const fn expanded_elements(&self) -> usize {
        self.expanded_elements
    }

    /// Returns the maximum resolved XML-tree depth after `<use>` expansion.
    pub const fn max_tree_depth(&self) -> usize {
        self.max_tree_depth
    }

    /// Returns expanded instance counts for source elements in document encounter order.
    pub fn raw_element_occurrences(&self) -> &[usize] {
        &self.raw_element_occurrences
    }
}

#[inline(never)]
fn validate_resvg_compatible_svg_after_xml_with_structure(
    svg: &str,
    raw_structure: SvgStructureMetrics,
    mut checkpoint: &mut dyn FnMut() -> Result<()>,
    check_structure: &mut dyn FnMut(usize, usize) -> Result<()>,
    check_coordinate: &mut dyn FnMut(f64) -> Result<()>,
) -> Result<TerminalSvgValidation> {
    #[cfg(any(test, feature = "test-support"))]
    super::test_support::record_terminal_xml_walk(svg);
    let mut reader = NsReader::from_str(svg);
    let mut depth = 0usize;
    let mut root_seen = false;
    let mut root_closed = false;
    let mut style_text = None::<OpenStyle>;
    let mut references = SvgReferenceFacts::default();
    let mut reference_stack = Vec::new();
    let mut style_tags = Vec::new();
    let mut prev_siblings = Vec::new();
    let mut last_child_stack = vec![usize::MAX];
    let mut style_classes = Vec::new();
    let mut style_unbound_ids = Vec::new();
    let mut stylesheet_rules: Vec<StylesheetReferenceRule> = Vec::new();
    let mut resource_closure = SvgResourceClosureBuilder::default();
    let mut inline_raster_sources = Vec::new();
    let mut text_content = SvgTextContentTracker::default();
    let mut fallback_css_residual = false;

    loop {
        checkpoint()?;
        let event = reader.read_event();
        checkpoint()?;
        let event = event.map_err(|error| validation_error(format!("invalid XML: {error}")))?;
        let is_empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(element) | Event::Empty(element) => {
                if style_text.is_some() {
                    return Err(validation_error(
                        "a <style> element contains nested XML elements",
                    ));
                }
                let is_root = depth == 0;
                reject_additional_root(is_root, root_seen, root_closed)?;
                let mut validated = validate_element_after_xml(
                    &element,
                    reader.resolver(),
                    is_root,
                    svg,
                    &mut resource_closure,
                    checkpoint,
                    check_coordinate,
                )?;
                let parent = reference_stack.last().copied();
                if !is_empty && validated.is_svg_element && element.local_name().as_ref() == "text"
                {
                    text_content.observe_start(depth);
                }
                if validated.local_text_reference.is_some() {
                    text_content.observe_character();
                }
                let opens_style = validated.is_style;
                fallback_css_residual |= validated.fallback_css_residual;
                let raster_href = validated.inline_raster_href.take();
                let class_attr = validated.class_attr.take();
                let unbound_id_attr = validated.unbound_id_attr.take();
                let style_tag = validated.style_tag;
                let index = references.append(parent, validated);
                style_tags.push(style_tag);
                let prev_sibling = last_child_stack
                    .get_mut(depth)
                    .map(|slot| std::mem::replace(slot, index))
                    .unwrap_or(usize::MAX);
                prev_siblings.push(prev_sibling);
                if let Some(class_attr) = class_attr {
                    style_classes.push((index, class_attr));
                }
                if let Some(unbound_id_attr) = unbound_id_attr {
                    style_unbound_ids.push((index, unbound_id_attr));
                }
                if let Some(href) = raster_href {
                    inline_raster_sources.push((index, href));
                }
                if is_root {
                    root_seen = true;
                    root_closed = is_empty;
                }
                if is_empty {
                    if opens_style {
                        validate_style_text("", &mut checkpoint)?;
                    }
                } else {
                    depth += 1;
                    last_child_stack.push(usize::MAX);
                    if opens_style {
                        style_text = Some(OpenStyle { css: String::new() });
                    }
                    reference_stack.push(index);
                }
            }
            Event::End(element) => {
                let (namespace, _) = reader.resolver().resolve_element(element.name());
                reject_unknown_namespace(namespace)?;
                let local_name = element.local_name();
                let element_name = local_name.as_ref();
                if let Some(style) = style_text.take() {
                    if !element_name.eq_ignore_ascii_case("style") {
                        return Err(validation_error(
                            "a <style> element contains nested XML elements",
                        ));
                    }
                    validate_style_text(&style.css, &mut checkpoint)?;
                    let saw_fragment = resource_closure
                        .observe_stylesheet_urls(&style.css)
                        .map_err(validation_error)?;
                    if saw_fragment
                        || contains_ascii_case_insensitive(&style.css, b"inherit")
                        || contains_ascii_case_insensitive(&style.css, b"context-")
                        || style.css.as_bytes().contains(&b'\\')
                    {
                        collect_stylesheet_reference_rules(
                            &style.css,
                            &mut stylesheet_rules,
                            checkpoint,
                        )?;
                    }
                }
                reference_stack
                    .pop()
                    .ok_or_else(|| validation_error("an end tag has no matching reference node"))?;
                last_child_stack.pop();
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| validation_error("an end tag has no matching start tag"))?;
                text_content.observe_end(depth);
                if depth == 0 {
                    root_closed = true;
                }
            }
            Event::Text(text) => {
                let text = text.xml10_content();
                checkpoint()?;
                text_content.observe_content(&text);
                if let Some(style) = style_text.as_mut() {
                    style.css.push_str(&text);
                } else {
                    let text_outside_root = depth == 0 && !text.trim().is_empty();
                    checkpoint()?;
                    if text_outside_root {
                        return Err(validation_error("text is not allowed outside the SVG root"));
                    }
                }
            }
            Event::CData(text) => {
                let text = text.xml10_content();
                checkpoint()?;
                text_content.observe_content(&text);
                if let Some(style) = style_text.as_mut() {
                    style.css.push_str(&text);
                } else {
                    let cdata_outside_root = depth == 0 && !text.trim().is_empty();
                    checkpoint()?;
                    if cdata_outside_root {
                        return Err(validation_error(
                            "CDATA is not allowed outside the SVG root",
                        ));
                    }
                }
            }
            Event::GeneralRef(reference) => {
                let value = resolve_xml_reference_value(&reference);
                checkpoint()?;
                let value = value.map_err(validation_error)?;
                text_content.observe_character();
                if let Some(style) = style_text.as_mut() {
                    style.css.push(value);
                } else if depth == 0 && !value.is_ascii_whitespace() {
                    return Err(validation_error(
                        "character references are not allowed outside the SVG root",
                    ));
                }
            }
            Event::PI(_) => {
                return Err(validation_error(
                    "processing instructions are not accepted by the resvg-safe contract",
                ));
            }
            Event::DocType(_) => {
                return Err(validation_error(
                    "document type declarations are not accepted by the resvg-safe contract",
                ));
            }
            Event::Decl(_) | Event::Comment(_) => {}
            Event::Eof => break,
        }
    }

    if !root_seen {
        return Err(validation_error(
            "the document does not contain an SVG root",
        ));
    }
    if !root_closed || depth != 0 || style_text.is_some() {
        return Err(validation_error("the SVG root is not closed"));
    }
    checkpoint()?;
    if !stylesheet_rules.is_empty() {
        apply_stylesheet_reference_rules(
            &stylesheet_rules,
            &mut references,
            &style_tags,
            &prev_siblings,
            &style_classes,
            &style_unbound_ids,
            svg,
            checkpoint,
        )?;
    }
    drop(style_tags);
    drop(prev_siblings);
    drop(style_classes);
    drop(style_unbound_ids);
    drop(stylesheet_rules);
    let reference_plan = match analyze_svg_reference_facts_with_checkpoints::<true, _>(
        references,
        raw_structure,
        &mut checkpoint,
    ) {
        Ok(plan) => plan.into_detailed_plan(),
        Err(ReferencePlanningError::Invalid(error)) => {
            return Err(validation_error(error));
        }
        Err(ReferencePlanningError::Checkpoint(error)) => return Err(error),
    };
    checkpoint()?;
    check_structure(
        reference_plan.expanded_elements(),
        reference_plan.max_tree_depth(),
    )?;
    let resource_closure = resource_closure.finish().map_err(validation_error)?;
    let text_elements = text_content.text_element_count();
    let font_seal = SvgFontSeal::from_text_count(text_elements);
    Ok(TerminalSvgValidation {
        reference_plan,
        resource_closure,
        inline_raster_sources: InlineRasterSources(inline_raster_sources.into_boxed_slice()),
        text_elements,
        font_seal,
        fallback_css_residual,
    })
}

struct OpenStyle {
    css: String,
}

/// A normalized href usually borrows the SVG input. Keep only its range in the sealed artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
enum InlineRasterHref {
    Source(Range<usize>),
    Normalized(Box<str>),
}

impl InlineRasterHref {
    fn new(source: &str, value: &str) -> Self {
        if let Some(start) = value.as_ptr().addr().checked_sub(source.as_ptr().addr())
            && let Some(end) = start.checked_add(value.len())
            && end <= source.len()
        {
            return Self::Source(start..end);
        }
        Self::Normalized(value.into())
    }

    fn as_str<'a>(&'a self, source: &'a str) -> &'a str {
        match self {
            Self::Source(range) => &source[range.clone()],
            Self::Normalized(value) => value,
        }
    }
}

/// Inline raster references collected from the validated document.
#[derive(Debug, Clone, Default)]
pub struct InlineRasterSources(Box<[(usize, InlineRasterHref)]>);

impl InlineRasterSources {
    /// Iterates resource occurrences in the same SVG bytes that were validated.
    pub fn iter<'a>(&'a self, svg: &'a str) -> impl Iterator<Item = (usize, &'a str)> + 'a {
        self.0
            .iter()
            .map(move |(index, href)| (*index, href.as_str(svg)))
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub struct TerminalSvgValidation {
    pub reference_plan: SvgReferencePlan,
    pub resource_closure: SvgResourceClosure,
    pub inline_raster_sources: InlineRasterSources,
    pub text_elements: usize,
    pub font_seal: SvgFontSeal,
    pub fallback_css_residual: bool,
}

#[cfg(test)]
impl std::ops::Deref for TerminalSvgValidation {
    type Target = SvgReferencePlan;

    fn deref(&self) -> &Self::Target {
        &self.reference_plan
    }
}

fn reject_additional_root(is_root: bool, root_seen: bool, root_closed: bool) -> Result<()> {
    if is_root && (root_seen || root_closed) {
        return Err(validation_error(
            "the document contains more than one root element",
        ));
    }
    Ok(())
}

const FLAG_CONSUMES_PAINT: u16 = 1 << 0;
const FLAG_IS_USE: u16 = 1 << 1;
const FLAG_CLEARS_FILL: u16 = 1 << 2;
const FLAG_CLEARS_STROKE: u16 = 1 << 3;
const FLAG_INHERITS_MASK: u16 = 1 << 4;
const FLAG_INHERITS_CLIP_PATH: u16 = 1 << 5;
const FLAG_INHERITS_FILTER: u16 = 1 << 6;
const FLAG_USES_CONTEXT_PAINT: u16 = 1 << 7;
const FLAG_INHERITS_FILL: u16 = 1 << 8;
const FLAG_INHERITS_STROKE: u16 = 1 << 9;
const FLAG_INHERITS_ANY_EFFECT: u16 =
    FLAG_INHERITS_MASK | FLAG_INHERITS_CLIP_PATH | FLAG_INHERITS_FILTER;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReferenceElementKind {
    Other,
    Marker,
    Mask,
    ClipPath,
    Filter,
    Pattern,
}

struct ValidatedElement {
    fallback_css_residual: bool,
    is_svg_element: bool,
    is_style: bool,
    element_kind: ReferenceElementKind,
    style_tag: SvgStyleTag,
    node_flags: u16,
    may_repeat_per_element: bool,
    inline_raster_href: Option<InlineRasterHref>,
    class_attr: Option<InlineRasterHref>,
    unbound_id_attr: Option<InlineRasterHref>,
    local_text_reference: Option<String>,
    ids: ElementIds,
    fill_patterns: Vec<String>,
    stroke_patterns: Vec<String>,
    references: Vec<ElementReference>,
}

#[derive(Default)]
struct ElementIds {
    parsed: Option<String>,
    raw: RawElementId,
}

#[derive(Default)]
enum RawElementId {
    #[default]
    Absent,
    Parsed,
    Other(String),
}

impl ElementIds {
    fn observe_raw(&mut self, value: &str) {
        if matches!(self.raw, RawElementId::Absent) {
            self.raw = RawElementId::Other(value.to_owned());
        }
    }

    fn observe(&mut self, value: &str) {
        let parsed = self.parsed.get_or_insert_with(|| value.to_owned());
        if matches!(&self.raw, RawElementId::Other(raw) if raw == parsed) {
            self.raw = RawElementId::Parsed;
        }
    }

    fn raw_value(&self) -> Option<&str> {
        match &self.raw {
            RawElementId::Absent => None,
            RawElementId::Parsed => self.parsed.as_deref(),
            RawElementId::Other(value) => Some(value),
        }
    }
}

struct ReferenceIdentity {
    element: usize,
    kind: ReferenceElementKind,
    ids: ElementIds,
}

struct SourceReference {
    source: usize,
    reference: ElementReference,
}

/// Preorder topology and sparse expansion facts for one immutable XML generation.
/// A document without expansion retains no child lists, reference lists, or dependency graph.
#[derive(Default)]
struct SvgReferenceFacts {
    parents: Vec<usize>,
    node_flags: Vec<u16>,
    identities: Vec<ReferenceIdentity>,
    references: Vec<SourceReference>,
    effects: Vec<usize>,
    has_pattern: bool,
    has_effect_inherit: bool,
    has_context_paint: bool,
    pattern_fills: Vec<(usize, String)>,
    pattern_strokes: Vec<(usize, String)>,
    stylesheet_groups: Vec<StylesheetReferenceGroup>,
    element_stylesheet_groups: Vec<(usize, usize)>,
}

impl SvgReferenceFacts {
    fn append(&mut self, parent: Option<usize>, element: ValidatedElement) -> usize {
        let index = self.parents.len();
        self.parents.push(parent.unwrap_or(usize::MAX));
        self.node_flags.push(element.node_flags);
        if element.node_flags & FLAG_INHERITS_ANY_EFFECT != 0 {
            self.has_effect_inherit = true;
        }
        if element.node_flags & FLAG_USES_CONTEXT_PAINT != 0 {
            self.has_context_paint = true;
        }
        if element.element_kind == ReferenceElementKind::Pattern {
            self.has_pattern = true;
        }
        if element.ids.parsed.is_some() || element.ids.raw_value().is_some() {
            self.identities.push(ReferenceIdentity {
                element: index,
                kind: element.element_kind,
                ids: element.ids,
            });
        }
        for target in element.fill_patterns {
            self.pattern_fills.push((index, target));
        }
        for target in element.stroke_patterns {
            self.pattern_strokes.push((index, target));
        }
        self.references.extend(
            element
                .references
                .into_iter()
                .map(|reference| SourceReference {
                    source: index,
                    reference,
                }),
        );
        if element.may_repeat_per_element {
            self.effects.push(index);
        }
        index
    }
}

/// One edge arena, with contiguous adjacency ranges for real nodes and transparent ID groups.
pub(super) struct ReferenceDependencyGraph {
    ranges: Vec<std::ops::Range<usize>>,
    edges: Vec<(usize, usize)>,
    real_nodes: usize,
}

impl ReferenceDependencyGraph {
    #[cfg(test)]
    pub(super) fn new(dependencies: Vec<Vec<(usize, usize)>>, real_nodes: usize) -> Self {
        match Self::with_checkpoints(dependencies, real_nodes, &mut || {
            Ok::<(), std::convert::Infallible>(())
        }) {
            Ok(graph) => graph,
            Err(error) => match error {},
        }
    }

    pub(super) fn with_checkpoints<E>(
        dependencies: Vec<Vec<(usize, usize)>>,
        real_nodes: usize,
        checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<Self, E> {
        checkpoint()?;
        let mut edge_count = 0;
        for (iteration, node_edges) in dependencies.iter().enumerate() {
            checkpoint_loop(iteration, checkpoint)?;
            edge_count += node_edges.len();
        }
        let mut ranges = Vec::with_capacity(dependencies.len());
        let mut edges = Vec::with_capacity(edge_count);
        let mut edge_iteration = 0usize;
        for (iteration, node_edges) in dependencies.into_iter().enumerate() {
            checkpoint_loop(iteration, checkpoint)?;
            let start = edges.len();
            for edge in node_edges {
                checkpoint_loop(edge_iteration, checkpoint)?;
                edge_iteration = edge_iteration.saturating_add(1);
                edges.push(edge);
            }
            ranges.push(start..edges.len());
        }
        checkpoint()?;
        Ok(Self {
            ranges,
            edges,
            real_nodes,
        })
    }

    fn dependencies(&self, index: usize) -> &[(usize, usize)] {
        &self.edges[self.ranges[index].clone()]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReferenceTargetKind {
    UseElement,
    ParsedElement,
    Marker,
    Mask,
    ClipPath,
    Filter,
    Pattern,
}

impl ReferenceTargetKind {
    fn parsed_slot(self) -> usize {
        match self {
            Self::ParsedElement => 0,
            Self::Marker => 1,
            Self::Mask => 2,
            Self::ClipPath => 3,
            Self::Filter => 4,
            Self::Pattern => 5,
            Self::UseElement => unreachable!("use targets resolve in the raw ID domain"),
        }
    }

    fn matches(self, kind: ReferenceElementKind) -> bool {
        match self {
            Self::ParsedElement => true,
            Self::Marker => kind == ReferenceElementKind::Marker,
            Self::Mask => kind == ReferenceElementKind::Mask,
            Self::ClipPath => kind == ReferenceElementKind::ClipPath,
            Self::Filter => kind == ReferenceElementKind::Filter,
            Self::Pattern => kind == ReferenceElementKind::Pattern,
            Self::UseElement => true,
        }
    }
}

struct ElementReference {
    target: String,
    multiplicity: usize,
    target_kind: ReferenceTargetKind,
}

pub(super) enum ReferencePlanningError<E> {
    Invalid(String),
    Checkpoint(E),
}

pub(super) type ReferencePlanningResult<T, E> = std::result::Result<T, ReferencePlanningError<E>>;

#[inline(never)]
fn validate_element_after_xml(
    element: &BytesStart<'_>,
    resolver: &NamespaceResolver,
    is_root: bool,
    source: &str,
    resource_closure: &mut SvgResourceClosureBuilder,
    mut checkpoint: &mut dyn FnMut() -> Result<()>,
    check_coordinate: &mut dyn FnMut(f64) -> Result<()>,
) -> Result<ValidatedElement> {
    let (namespace, local_name) = resolver.resolve_element(element.name());
    let is_svg_element = is_svg_element_namespace(&namespace);
    validate_namespace(namespace, is_root)?;
    let element_name = local_name.as_ref();
    if is_root && element_name != "svg" {
        return Err(validation_error("the document root is not an SVG element"));
    }
    if matches_active_svg_element(element_name) {
        return Err(validation_error(format!(
            "active element <{element_name}> survived terminal sanitization"
        )));
    }
    if is_svg_element && element_name.eq_ignore_ascii_case("foreignObject") {
        return Err(validation_error(
            "a <foreignObject> element is not supported by the standalone portable SVG contract",
        ));
    }

    let mut reference_attributes = ReferenceAttributes::new(element_name, is_svg_element);
    let mut root_width_seen = false;
    let mut root_height_seen = false;
    let mut fallback_css_residual = false;
    let mut inline_text_path = None;
    let mut class_attr = None;
    let mut unbound_id_attr = None;
    let is_anchor = element_name.eq_ignore_ascii_case("a");
    // The caller already validated this immutable element, including lexical and expanded
    // attribute-name uniqueness. Keep parsing and all target checks without rebuilding that set.
    for attribute in element.attributes().with_checks(false) {
        checkpoint()?;
        let attribute = attribute
            .map_err(|error| validation_error(format!("invalid XML attribute: {error}")))?;
        let qualified_name = attribute.key.as_ref();
        checkpoint()?;
        let value = attribute.normalized_value(XmlVersion::Implicit1_0);
        checkpoint()?;
        let value = value
            .map_err(|error| validation_error(format!("invalid XML attribute value: {error}")))?;
        if attribute.key.as_namespace_binding().is_some() {
            continue;
        }

        let (attribute_namespace, local_name) = resolver.resolve_attribute(attribute.key);
        let is_unbound_attribute = matches!(&attribute_namespace, ResolveResult::Unbound);
        let is_xlink_attribute = matches!(
            &attribute_namespace,
            ResolveResult::Bound(namespace) if namespace.as_ref() == XLINK_NAMESPACE
        );
        let consumes_namespace = usvg_consumes_attribute_namespace(attribute_namespace);
        checkpoint()?;
        reference_attributes.observe_raw_attribute(
            local_name.as_ref(),
            is_unbound_attribute,
            is_xlink_attribute,
            &value,
        );
        if is_unbound_attribute && local_name.as_ref() == "class" && class_attr.is_none() {
            class_attr = Some(InlineRasterHref::new(source, &value));
        }
        if is_unbound_attribute && local_name.as_ref() == "id" && unbound_id_attr.is_none() {
            unbound_id_attr = Some(InlineRasterHref::new(source, &value));
        }
        if !consumes_namespace? {
            continue;
        }
        let semantic_name = local_name.as_ref();
        checkpoint()?;
        if is_svg_element
            && is_unbound_attribute
            && qualified_name == "data-merman-fallback-css-residual"
            && value == "true"
        {
            // An authored marker can only request a warning or stricter fidelity rejection.
            // It cannot grant compatibility, font, or resource evidence.
            fallback_css_residual = true;
        }
        if is_unbound_attribute && qualified_name == "data-merman-typed-fonts" {
            return Err(validation_error(
                "embedded theme font resources are not supported",
            ));
        }
        let violates_contract =
            parsed_attribute_violates_resvg_contract(element_name, qualified_name, &value);
        checkpoint()?;
        if violates_contract {
            return Err(validation_error(format!(
                "attribute {qualified_name:?} on <{element_name}> violates the resvg-safe contract"
            )));
        }
        if is_svg_element {
            check_native_coordinate_attribute(
                element_name,
                semantic_name,
                &value,
                is_root,
                &mut checkpoint,
                check_coordinate,
            )?;
        }
        if is_root && semantic_name == "width" && !root_width_seen {
            root_width_seen = true;
            let dimension = validate_positive_root_dimension("width", &value);
            checkpoint()?;
            dimension?;
        }
        if is_root && semantic_name == "height" && !root_height_seen {
            root_height_seen = true;
            let dimension = validate_positive_root_dimension("height", &value);
            checkpoint()?;
            dimension?;
        }
        if semantic_name == "style" {
            match validate_resvg_css_declaration_list_with_checkpoints(&value, &mut checkpoint) {
                Ok(()) => {}
                Err(CssValidationError::Invalid(error)) => {
                    checkpoint()?;
                    return Err(validation_error(format!(
                        "invalid style attribute on <{element_name}>: {error}"
                    )));
                }
                Err(CssValidationError::Checkpoint(error)) => return Err(error),
            }
            resource_closure
                .observe_inline_css_urls(&value)
                .map_err(validation_error)?;
        } else if is_url_function_attribute(semantic_name) {
            resource_closure
                .observe_inline_css_urls(&value)
                .map_err(validation_error)?;
        }
        reference_attributes.observe(semantic_name, is_unbound_attribute, &value, checkpoint)?;
        if semantic_name == "src" || (semantic_name == "href" && !is_svg_element && !is_anchor) {
            observe_terminal_resource_url(resource_closure, &value);
        }
        if is_svg_element && element_name == "textPath" && semantic_name == "path" {
            inline_text_path.get_or_insert(value);
        }
    }
    if let Some(error) = reference_attributes.marker_error.take() {
        return Err(error);
    }
    let mut inline_raster_href = None;
    if let Some(href) = reference_attributes
        .effective_href()
        .filter(|href| !href.is_empty())
        && !element_name.eq_ignore_ascii_case("use")
        && element_name != "tref"
    {
        if matches!(element_name, "image" | "feImage") && is_data_url(href) {
            resource_closure.observe_inline_data_resource();
            inline_raster_href = Some(InlineRasterHref::new(source, href));
        } else if match inline_text_path {
            Some(path) => !inline_text_path_is_usable(&path, &mut checkpoint)?,
            None => true,
        } {
            observe_terminal_resource_url(resource_closure, href);
        }
    }
    let mut validated = reference_attributes.finish();
    validated.fallback_css_residual = fallback_css_residual;
    validated.inline_raster_href = inline_raster_href;
    validated.class_attr = class_attr;
    validated.unbound_id_attr = unbound_id_attr;
    if let Some(id) = &validated.ids.parsed {
        resource_closure.observe_parsed_fragment_id(id);
    }
    if let Some(id) = validated.ids.raw_value() {
        resource_closure.observe_raw_use_fragment_id(id);
    }
    if let Some(target) = &validated.local_text_reference {
        resource_closure.observe_raw_use_fragment_reference(target);
    }
    // Raw links use the effective href. Presentation resources resolve against parsed IDs,
    // which may differ from the first local-name XML ID.
    for reference in &validated.references {
        if matches!(reference.target_kind, ReferenceTargetKind::UseElement) {
            resource_closure.observe_raw_use_fragment_reference(&reference.target);
        }
    }
    Ok(validated)
}

/// Owns the attribute precedence shared by native validation and ordinary SVG budgeting.
/// Unbounded marker forms are retained as native-contract errors; ordinary output remains
/// unverified and only charges the references that this collector can analyze.
struct ReferenceAttributes<'a> {
    element_name: &'a str,
    is_svg_element: bool,
    ids: ElementIds,
    raw_href: Option<Cow<'a, str>>,
    xlink_href: Option<Cow<'a, str>>,
    geometry_source_len: Option<usize>,
    marker_start: Option<String>,
    marker_start_seen: bool,
    marker_mid: Option<String>,
    marker_mid_seen: bool,
    marker_end: Option<String>,
    marker_end_seen: bool,
    marker_error: Option<Error>,
    attr_mask: Option<EffectDeclaration<Option<String>>>,
    attr_mask_seen: bool,
    attr_clip_path: Option<EffectDeclaration<Option<String>>>,
    attr_clip_path_seen: bool,
    attr_filter: Option<EffectDeclaration<FilterTargetList>>,
    attr_filter_seen: bool,
    attr_fill: PaintInheritance,
    attr_fill_seen: bool,
    attr_stroke: PaintInheritance,
    attr_stroke_seen: bool,
    style_seen: bool,
    style_decls: StyleReferenceDeclarations,
}

impl<'a> ReferenceAttributes<'a> {
    fn new(element_name: &'a str, is_svg_element: bool) -> Self {
        Self {
            element_name,
            is_svg_element,
            ids: ElementIds::default(),
            raw_href: None,
            xlink_href: None,
            geometry_source_len: None,
            marker_start: None,
            marker_start_seen: false,
            marker_mid: None,
            marker_mid_seen: false,
            marker_end: None,
            marker_end_seen: false,
            marker_error: None,
            attr_mask: None,
            attr_mask_seen: false,
            attr_clip_path: None,
            attr_clip_path_seen: false,
            attr_filter: None,
            attr_filter_seen: false,
            attr_fill: PaintInheritance::Absent,
            attr_fill_seen: false,
            attr_stroke: PaintInheritance::Absent,
            attr_stroke_seen: false,
            style_seen: false,
            style_decls: StyleReferenceDeclarations::default(),
        }
    }

    #[inline]
    #[expect(
        clippy::ptr_arg,
        reason = "Retained hrefs preserve source borrows from the normalized XML value"
    )]
    fn observe_raw_attribute(
        &mut self,
        name: &str,
        is_unbound: bool,
        is_xlink: bool,
        value: &Cow<'a, str>,
    ) {
        // The legacy tref parser falls back to the first raw local name. Other SVG links
        // accept only the unprefixed and XLink forms.
        match name {
            "id" => self.ids.observe_raw(value),
            "href" if self.is_svg_element && !self.element_name.eq_ignore_ascii_case("a") => {
                if is_unbound || self.element_name == "tref" {
                    self.raw_href.get_or_insert_with(|| value.clone());
                }
                if is_xlink {
                    self.xlink_href.get_or_insert_with(|| value.clone());
                }
            }
            _ => {}
        }
    }

    #[inline]
    fn observe(
        &mut self,
        semantic_name: &str,
        is_unbound: bool,
        value: &str,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        match semantic_name {
            "id" if self.is_svg_element => self.ids.observe(value),
            "d" if self.is_svg_element && self.element_name == "path" => {
                self.geometry_source_len.get_or_insert(value.len());
            }
            "points"
                if self.is_svg_element && matches!(self.element_name, "polyline" | "polygon") =>
            {
                self.geometry_source_len.get_or_insert(value.len());
            }
            "marker-start" | "marker-mid" | "marker-end" => {
                self.observe_marker(semantic_name, value, checkpoint)?;
            }
            "mask" if self.is_svg_element && !self.attr_mask_seen => {
                self.attr_mask_seen = true;
                self.attr_mask = Some(if is_css_inherit(value) {
                    EffectDeclaration::Inherit
                } else {
                    EffectDeclaration::Value(parse_func_iri_fragment(value))
                });
            }
            "clip-path" if self.is_svg_element && !self.attr_clip_path_seen => {
                self.attr_clip_path_seen = true;
                self.attr_clip_path = Some(if is_css_inherit(value) {
                    EffectDeclaration::Inherit
                } else {
                    EffectDeclaration::Value(parse_func_iri_fragment(value))
                });
            }
            "filter" if self.is_svg_element && !self.attr_filter_seen => {
                self.attr_filter_seen = true;
                self.attr_filter = Some(if is_css_inherit(value) {
                    EffectDeclaration::Inherit
                } else {
                    EffectDeclaration::Value(collect_filter_url_targets(value, checkpoint)?)
                });
            }
            "fill" if self.is_svg_element && !self.attr_fill_seen => {
                self.attr_fill_seen = true;
                self.attr_fill = parse_paint_inheritance(value);
            }
            "stroke" if self.is_svg_element && !self.attr_stroke_seen => {
                self.attr_stroke_seen = true;
                self.attr_stroke = parse_paint_inheritance(value);
            }
            "style" if self.is_svg_element && is_unbound && !self.style_seen => {
                self.style_seen = true;
                parse_reference_declarations(value, &mut self.style_decls, checkpoint)?;
            }
            _ => {}
        }
        Ok(())
    }

    #[inline(never)]
    fn observe_marker(
        &mut self,
        semantic_name: &str,
        value: &str,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        let marker_slot = if semantic_name == "marker-start" && !self.marker_start_seen {
            self.marker_start_seen = true;
            Some(&mut self.marker_start)
        } else if semantic_name == "marker-mid" && !self.marker_mid_seen {
            self.marker_mid_seen = true;
            Some(&mut self.marker_mid)
        } else if semantic_name == "marker-end" && !self.marker_end_seen {
            self.marker_end_seen = true;
            Some(&mut self.marker_end)
        } else {
            None
        };
        if let Some(slot) = marker_slot {
            let target = same_document_marker_target(value);
            checkpoint()?;
            match target {
                Ok(Some(target)) if is_marker_capable_svg_element(self.element_name) => {
                    *slot = Some(target.to_owned());
                }
                Ok(None) => {}
                Ok(Some(_)) => {
                    self.marker_error.get_or_insert_with(|| {
                        validation_error(format!(
                            "marker references on <{}> cannot be bounded before usvg parsing",
                            self.element_name
                        ))
                    });
                }
                Err(error) => {
                    self.marker_error.get_or_insert(error);
                }
            }
        }
        Ok(())
    }

    fn effective_href(&self) -> Option<&str> {
        let raw = self.raw_href.as_deref();
        let xlink = self.xlink_href.as_deref();
        if self.element_name == "tref" {
            xlink.or(raw)
        } else {
            raw.or(xlink)
        }
    }

    fn finish(self) -> ValidatedElement {
        let target = self.effective_href().and_then(same_document_href_target);
        let local_text_reference = if self.element_name == "tref" {
            target.map(str::to_owned)
        } else {
            None
        };
        let is_use = self.is_svg_element && self.element_name.eq_ignore_ascii_case("use");
        let target_kind = if self.element_name.eq_ignore_ascii_case("use") {
            Some(ReferenceTargetKind::UseElement)
        } else if self.element_name.eq_ignore_ascii_case("feImage") {
            Some(ReferenceTargetKind::ParsedElement)
        } else if self.is_svg_element && self.element_name == "pattern" {
            Some(ReferenceTargetKind::Pattern)
        } else if self.is_svg_element && self.element_name == "filter" {
            Some(ReferenceTargetKind::Filter)
        } else {
            None
        };
        let mut references = Vec::new();
        if let Some((target_kind, target)) = target_kind.zip(target) {
            references.push(ElementReference {
                target: target.to_owned(),
                multiplicity: 1,
                target_kind,
            });
        }
        if let Some(target) = self.marker_start {
            references.push(ElementReference {
                target,
                multiplicity: 1,
                target_kind: ReferenceTargetKind::Marker,
            });
        }
        if let Some(target) = self.marker_mid {
            references.push(ElementReference {
                target,
                multiplicity: marker_mid_instance_upper_bound(
                    self.element_name,
                    self.geometry_source_len.unwrap_or(0),
                ),
                target_kind: ReferenceTargetKind::Marker,
            });
        }
        if let Some(target) = self.marker_end {
            references.push(ElementReference {
                target,
                multiplicity: 1,
                target_kind: ReferenceTargetKind::Marker,
            });
        }
        // Conservative union of presentation attributes and inline `style` declarations so
        // casing or precedence differentials cannot erase an active reference or `inherit`.
        let mut node_flags = 0u16;
        let mut masks = self.style_decls.masks;
        match self.attr_mask {
            Some(EffectDeclaration::Value(Some(target))) => {
                if !masks.contains(&target) {
                    masks.push(target);
                }
            }
            Some(EffectDeclaration::Inherit) => {
                node_flags |= FLAG_INHERITS_MASK;
            }
            _ => {}
        }
        if self.style_decls.inherits_mask {
            node_flags |= FLAG_INHERITS_MASK;
        }
        for target in masks {
            references.push(ElementReference {
                target,
                multiplicity: 1,
                target_kind: ReferenceTargetKind::Mask,
            });
        }

        let mut clip_paths = self.style_decls.clip_paths;
        match self.attr_clip_path {
            Some(EffectDeclaration::Value(Some(target))) => {
                if !clip_paths.contains(&target) {
                    clip_paths.push(target);
                }
            }
            Some(EffectDeclaration::Inherit) => {
                node_flags |= FLAG_INHERITS_CLIP_PATH;
            }
            _ => {}
        }
        if self.style_decls.inherits_clip_path {
            node_flags |= FLAG_INHERITS_CLIP_PATH;
        }
        for target in clip_paths {
            references.push(ElementReference {
                target,
                multiplicity: 1,
                target_kind: ReferenceTargetKind::ClipPath,
            });
        }

        let mut filter_targets = self.style_decls.filters;
        let mut filter_index = None;
        match self.attr_filter {
            Some(EffectDeclaration::Value(targets)) => {
                for (target, multiplicity) in targets {
                    merge_filter_target_max(
                        &mut filter_targets,
                        &mut filter_index,
                        &target,
                        multiplicity,
                    );
                }
            }
            Some(EffectDeclaration::Inherit) => {
                node_flags |= FLAG_INHERITS_FILTER;
            }
            None => {}
        }
        if self.style_decls.inherits_filter {
            node_flags |= FLAG_INHERITS_FILTER;
        }
        for (target, multiplicity) in filter_targets {
            references.push(ElementReference {
                target,
                multiplicity,
                target_kind: ReferenceTargetKind::Filter,
            });
        }

        if self.is_svg_element && is_paint_consuming_svg_element(self.element_name) {
            node_flags |= FLAG_CONSUMES_PAINT;
        }
        if is_use {
            node_flags |= FLAG_IS_USE;
        }
        if self.style_decls.uses_context_paint
            || matches!(self.attr_fill, PaintInheritance::ContextPaint)
            || matches!(self.attr_stroke, PaintInheritance::ContextPaint)
        {
            node_flags |= FLAG_USES_CONTEXT_PAINT;
        }

        let mut fill_patterns = self.style_decls.fill_patterns;
        let mut inherits_fill = self.style_decls.inherits_fill;
        let mut xml_shadows_fill = false;
        match self.attr_fill {
            PaintInheritance::Pattern(target) => {
                xml_shadows_fill = true;
                if !fill_patterns.contains(&target) {
                    fill_patterns.push(target);
                }
            }
            PaintInheritance::Inherit => inherits_fill = true,
            PaintInheritance::Cleared => xml_shadows_fill = true,
            PaintInheritance::ContextPaint | PaintInheritance::Absent => {}
        }
        if inherits_fill {
            node_flags |= FLAG_INHERITS_FILL;
        }
        // Only an explicit XML presentation attribute (`fill="red"`, `fill="none"`,
        // `fill="url(#...)"`, etc.) unconditionally shadows ancestor `fill` inheritance in
        // `usvg`. Inline `style="..."` is never allowed to set `FLAG_CLEARS_FILL` so CSS
        // escape, comment, or error-recovery differentials cannot hide ancestor patterns.
        if xml_shadows_fill && !inherits_fill && (node_flags & FLAG_USES_CONTEXT_PAINT == 0) {
            node_flags |= FLAG_CLEARS_FILL;
        }

        let mut stroke_patterns = self.style_decls.stroke_patterns;
        let mut inherits_stroke = self.style_decls.inherits_stroke;
        let mut xml_shadows_stroke = false;
        match self.attr_stroke {
            PaintInheritance::Pattern(target) => {
                xml_shadows_stroke = true;
                if !stroke_patterns.contains(&target) {
                    stroke_patterns.push(target);
                }
            }
            PaintInheritance::Inherit => inherits_stroke = true,
            PaintInheritance::Cleared => xml_shadows_stroke = true,
            PaintInheritance::ContextPaint | PaintInheritance::Absent => {}
        }
        if inherits_stroke {
            node_flags |= FLAG_INHERITS_STROKE;
        }
        if xml_shadows_stroke && !inherits_stroke && (node_flags & FLAG_USES_CONTEXT_PAINT == 0) {
            node_flags |= FLAG_CLEARS_STROKE;
        }

        let element_kind = if !self.is_svg_element {
            ReferenceElementKind::Other
        } else if self.element_name.eq_ignore_ascii_case("marker") {
            ReferenceElementKind::Marker
        } else {
            match self.element_name {
                "mask" => ReferenceElementKind::Mask,
                "clipPath" => ReferenceElementKind::ClipPath,
                "filter" => ReferenceElementKind::Filter,
                "pattern" => ReferenceElementKind::Pattern,
                _ => ReferenceElementKind::Other,
            }
        };

        ValidatedElement {
            fallback_css_residual: false,
            is_svg_element: self.is_svg_element,
            is_style: self.is_svg_element && self.element_name.eq_ignore_ascii_case("style"),
            element_kind,
            style_tag: SvgStyleTag::from_local_name(self.element_name, self.is_svg_element),
            node_flags,
            may_repeat_per_element: self.is_svg_element
                && matches!(self.element_name, "filter" | "mask" | "clipPath"),
            inline_raster_href: None,
            class_attr: None,
            unbound_id_attr: None,
            local_text_reference,
            ids: self.ids,
            fill_patterns,
            stroke_patterns,
            references,
        }
    }
}

fn contains_ascii_case_insensitive(haystack: &str, needle: &[u8]) -> bool {
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

fn is_paint_consuming_svg_element(element_name: &str) -> bool {
    matches!(
        element_name,
        "path"
            | "line"
            | "polyline"
            | "polygon"
            | "rect"
            | "circle"
            | "ellipse"
            | "text"
            | "tspan"
            | "textPath"
            | "tref"
            | "a"
            | "use"
    )
}

fn is_url_function_attribute(name: &str) -> bool {
    matches!(
        name,
        "fill"
            | "stroke"
            | "filter"
            | "clip-path"
            | "mask"
            | "marker-start"
            | "marker-mid"
            | "marker-end"
            | "cursor"
            | "background"
            | "background-image"
    )
}

fn observe_terminal_resource_url(resources: &mut SvgResourceClosureBuilder, value: &str) {
    if let Some(fragment) = same_document_href_target(value) {
        resources.observe_parsed_fragment_reference(fragment);
    } else if value
        .trim_start()
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
    {
        resources.observe_inline_data_resource();
    }
}

/// Backend coordinate limits belong to native consumption, rather than ordinary SVG output.
/// Inspect the concrete root and canvas values while their attributes are already being read.
fn check_native_coordinate_attribute(
    element_name: &str,
    name: &str,
    value: &str,
    is_root: bool,
    checkpoint: &mut dyn FnMut() -> Result<()>,
    check_coordinate: &mut dyn FnMut(f64) -> Result<()>,
) -> Result<()> {
    if is_root
        && name == "viewBox"
        && let Ok(view_box) = value.parse::<svgtypes::ViewBox>()
    {
        for value in [
            view_box.x,
            view_box.y,
            view_box.w,
            view_box.h,
            view_box.x + view_box.w,
            view_box.y + view_box.h,
        ] {
            checkpoint()?;
            check_coordinate(value)?;
        }
    }
    let gradient_coordinate = match element_name {
        "linearGradient" => matches!(name, "x1" | "y1" | "x2" | "y2"),
        "radialGradient" => matches!(name, "cx" | "cy" | "r" | "fx" | "fy" | "fr"),
        _ => false,
    };
    if (is_root && matches!(name, "width" | "height")) || gradient_coordinate {
        // Relative lengths are resolved by the backend. Root and canvas producers emit
        // concrete SVG coordinates here; percentages must not be treated as pixel counts.
        if let Ok(length) = value.parse::<Length>()
            && matches!(
                length.unit,
                svgtypes::LengthUnit::None | svgtypes::LengthUnit::Px
            )
        {
            check_coordinate(length.number)?;
        }
    }
    if matches!(name, "transform" | "gradientTransform" | "patternTransform") {
        for transform in svgtypes::TransformListParser::from(value) {
            checkpoint()?;
            let translation = match transform {
                Ok(svgtypes::TransformListToken::Translate { tx, ty }) => Some((tx, ty)),
                Ok(svgtypes::TransformListToken::Matrix { e, f, .. }) => Some((e, f)),
                _ => None,
            };
            if let Some((x, y)) = translation {
                check_coordinate(x)?;
                check_coordinate(y)?;
            }
        }
    }
    if is_root && name == "style" {
        let mut declarations = cssparser::Parser::new(value);
        while !declarations.is_exhausted() {
            checkpoint()?;
            let result: std::result::Result<(), cssparser::ParseError<Error>> = declarations
                .parse_until_after(cssparser::Delimiter::Semicolon, |declaration| {
                    let property = declaration.expect_ident_cloned()?;
                    if !property.eq_ignore_ascii_case("max-width") {
                        return Ok(());
                    }
                    declaration.expect_colon()?;
                    let start = declaration.position();
                    let _ = declaration.next()?;
                    let literal = declaration.slice_from(start);
                    if let Some(value) = crate::mermaid_style::parse_svg_number_or_px(literal) {
                        check_coordinate(value).map_err(cssparser::ParseError::custom)?;
                    }
                    Ok(())
                });
            if let Err(cssparser::ParseError {
                kind: cssparser::ParseErrorKind::Custom(error),
                ..
            }) = result
            {
                return Err(error);
            }
        }
    }
    Ok(())
}

fn validate_positive_root_dimension(name: &str, value: &str) -> Result<()> {
    let Ok(length) = value.parse::<Length>() else {
        return Ok(());
    };
    if length.number.is_finite() && length.number > 0.0 {
        return Ok(());
    }
    Err(validation_error(format!(
        "root SVG {name} must be a positive length"
    )))
}

fn same_document_href_target(value: &str) -> Option<&str> {
    IRI::from_str(value).ok().map(|iri| iri.0)
}

fn inline_text_path_is_usable(
    value: &str,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<bool> {
    // Match usvg's PathBuilder admission without building a second path. The parser may yield
    // a valid prefix before an error. Consecutive moves overwrite each other and a lone move
    // yields no path. The retained control points must fit in finite f32 bounds.
    let mut pending_move = None;
    let mut has_segment = false;
    let mut bounds = [(f32::INFINITY, f32::NEG_INFINITY); 2];
    let mut observe_point = |(x, y): (f64, f64)| {
        let point = [x as f32, y as f32];
        if !point.into_iter().all(f32::is_finite) {
            return false;
        }
        for ((min, max), coordinate) in bounds.iter_mut().zip(point) {
            *min = min.min(coordinate);
            *max = max.max(coordinate);
        }
        true
    };
    for (index, segment) in SimplifyingPathParser::from(value).enumerate() {
        checkpoint_loop(index, checkpoint)?;
        let Ok(segment) = segment else {
            break;
        };
        let points = match segment {
            SimplePathSegment::MoveTo { x, y } => {
                pending_move = Some((x, y));
                continue;
            }
            SimplePathSegment::LineTo { x, y } => [Some((x, y)), None, None],
            SimplePathSegment::Quadratic { x1, y1, x, y } => [Some((x1, y1)), Some((x, y)), None],
            SimplePathSegment::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => [Some((x1, y1)), Some((x2, y2)), Some((x, y))],
            SimplePathSegment::ClosePath => [None; 3],
        };
        has_segment = true;
        if !pending_move
            .take()
            .into_iter()
            .chain(points.into_iter().flatten())
            .all(&mut observe_point)
        {
            return Ok(false);
        }
    }
    checkpoint()?;
    Ok(has_segment
        && pending_move.into_iter().all(observe_point)
        && bounds
            .into_iter()
            .all(|(min, max)| f64::from(max) - f64::from(min) < f64::from(f32::MAX)))
}

fn same_document_marker_target(value: &str) -> Result<Option<&str>> {
    if value == "none" {
        return Ok(None);
    }
    FuncIRI::from_str(value)
        .map(|iri| Some(iri.0))
        .map_err(|_| validation_error("marker reference is not a bounded same-document url()"))
}

fn is_marker_capable_svg_element(element_name: &str) -> bool {
    matches!(
        element_name,
        "path" | "line" | "polyline" | "polygon" | "rect" | "circle" | "ellipse"
    )
}

fn marker_mid_instance_upper_bound(element_name: &str, geometry_source_len: usize) -> usize {
    match element_name {
        // One arc command may be lowered to multiple cubic segments. Four per source byte remains
        // a conservative bound even for compressed implicit command repetition.
        "path" => geometry_source_len.saturating_mul(4).saturating_add(16),
        "polyline" | "polygon" => geometry_source_len.saturating_add(4),
        "line" => 2,
        "rect" | "circle" | "ellipse" => 16,
        _ => 0,
    }
}

struct SvgReferenceAnalysis {
    structure: SvgStructureMetrics,
    raw_element_occurrences: Box<[usize]>,
}

impl SvgReferenceAnalysis {
    fn into_detailed_plan(self) -> SvgReferencePlan {
        SvgReferencePlan {
            expanded_elements: self.structure.elements,
            max_tree_depth: self.structure.max_tree_depth,
            raw_element_occurrences: self.raw_element_occurrences,
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal stylesheet rule application passes borrowed element slices from the single XML walk"
)]
fn apply_stylesheet_reference_rules(
    rules: &[StylesheetReferenceRule],
    facts: &mut SvgReferenceFacts,
    tags: &[SvgStyleTag],
    prev_siblings: &[usize],
    style_classes: &[(usize, InlineRasterHref)],
    style_unbound_ids: &[(usize, InlineRasterHref)],
    svg: &str,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    let real_nodes = facts.parents.len();
    let mut ids: Vec<Option<&str>> = vec![None; real_nodes];
    for (iteration, (element, slice)) in style_unbound_ids.iter().enumerate() {
        checkpoint_loop(iteration, checkpoint)?;
        ids[*element] = Some(slice.as_str(svg));
    }
    let mut classes: Vec<Option<&str>> = vec![None; real_nodes];
    for (iteration, (element, slice)) in style_classes.iter().enumerate() {
        checkpoint_loop(iteration, checkpoint)?;
        classes[*element] = Some(slice.as_str(svg));
    }

    let dom = ElementDomView {
        parents: &facts.parents,
        prev_siblings,
        tags,
        ids: &ids,
        classes: &classes,
    };
    let index = StylesheetRuleIndex::build(rules, checkpoint)?;
    let (groups, element_groups) = index.match_all_elements(real_nodes, &dom, checkpoint)?;

    for (iteration, &(elem, group_id)) in element_groups.iter().enumerate() {
        checkpoint_loop(iteration, checkpoint)?;
        let matched = &groups[group_id].flags;
        if matched.inherits_mask {
            facts.node_flags[elem] |= FLAG_INHERITS_MASK;
            facts.has_effect_inherit = true;
        }
        if matched.inherits_clip_path {
            facts.node_flags[elem] |= FLAG_INHERITS_CLIP_PATH;
            facts.has_effect_inherit = true;
        }
        if matched.inherits_filter {
            facts.node_flags[elem] |= FLAG_INHERITS_FILTER;
            facts.has_effect_inherit = true;
        }
        if matched.inherits_fill {
            facts.node_flags[elem] |= FLAG_INHERITS_FILL;
            facts.node_flags[elem] &= !FLAG_CLEARS_FILL;
        }
        if matched.inherits_stroke {
            facts.node_flags[elem] |= FLAG_INHERITS_STROKE;
            facts.node_flags[elem] &= !FLAG_CLEARS_STROKE;
        }
        if matched.uses_context_paint {
            facts.node_flags[elem] |= FLAG_USES_CONTEXT_PAINT;
            facts.node_flags[elem] &= !(FLAG_CLEARS_FILL | FLAG_CLEARS_STROKE);
            facts.has_context_paint = true;
        }
    }
    facts.stylesheet_groups = groups;
    facts.element_stylesheet_groups = element_groups;
    Ok(())
}

fn analyze_svg_reference_facts_with_checkpoints<const DETAILED: bool, E>(
    facts: SvgReferenceFacts,
    structure: SvgStructureMetrics,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> ReferencePlanningResult<SvgReferenceAnalysis, E> {
    checkpoint().map_err(ReferencePlanningError::Checkpoint)?;
    debug_assert_eq!(facts.parents.len(), structure.elements);
    let has_active_pattern_paint =
        facts.has_pattern && (!facts.pattern_fills.is_empty() || !facts.pattern_strokes.is_empty());
    if facts.references.is_empty()
        && facts.effects.is_empty()
        && !has_active_pattern_paint
        && facts.element_stylesheet_groups.is_empty()
    {
        // This decision uses every actual XML reference and effect, including missing targets.
        // IDs alone cannot expand an element. No topology or identity index is materialized.
        let raw_element_occurrences = if DETAILED {
            #[cfg(test)]
            record_reference_analysis_work(|work| work.occurrence_slots += structure.elements);
            vec![1; structure.elements].into_boxed_slice()
        } else {
            Box::default()
        };
        checkpoint().map_err(ReferencePlanningError::Checkpoint)?;
        return Ok(SvgReferenceAnalysis {
            structure,
            raw_element_occurrences,
        });
    }
    let (graph, effects, multipliers) = build_reference_fact_dependencies(facts, checkpoint)
        .map_err(ReferencePlanningError::Checkpoint)?;
    analyze_compact_reference_dependencies::<DETAILED, _>(
        &graph,
        &effects,
        &multipliers,
        checkpoint,
    )
}

struct ParsedIdCandidates {
    first: (usize, ReferenceElementKind),
    additional: Vec<(usize, ReferenceElementKind)>,
}

impl ParsedIdCandidates {
    fn iter(&self) -> impl Iterator<Item = &(usize, ReferenceElementKind)> {
        std::iter::once(&self.first).chain(&self.additional)
    }
}

struct UsePatternMultiplier {
    use_node: usize,
    use_target: usize,
    pattern_target: usize,
}

struct UseEffectMultiplier {
    use_node: usize,
    use_target: usize,
    effect_target: usize,
    multiplicity: usize,
}

struct ContextPaintMultiplier {
    shape_node: usize,
    marker_target: usize,
    marker_multiplicity: usize,
    pattern_target: usize,
}

#[derive(Default)]
struct ExpansionMultipliers {
    use_patterns: Vec<UsePatternMultiplier>,
    use_effects: Vec<UseEffectMultiplier>,
    context_paints: Vec<ContextPaintMultiplier>,
    context_paint_nodes: Vec<bool>,
}

#[derive(Default)]
enum ResolvedUnitEffects {
    #[default]
    Empty,
    /// Small flat list (`<= FLAT_UNION_LIMIT`) supporting exact direct-attribute overlap dedup.
    Flat {
        targets: Vec<usize>,
        group_node: Option<usize>,
    },
    /// Large (`> FLAT_UNION_LIMIT`) or composite union already interned as one graph node.
    Node(usize),
}

impl ResolvedUnitEffects {
    fn intern_sorted_deduped<E>(
        targets: Vec<usize>,
        graph: &mut ReferenceDependencyGraph,
        checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<Self, E> {
        if targets.is_empty() {
            Ok(Self::Empty)
        } else if targets.len() > FLAT_UNION_LIMIT {
            let group_idx = append_transparent_group_unit(&targets, graph, checkpoint)?;
            Ok(Self::Node(group_idx))
        } else {
            Ok(Self::Flat {
                targets,
                group_node: None,
            })
        }
    }

    fn as_single_node<E>(
        &mut self,
        graph: &mut ReferenceDependencyGraph,
        checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<Option<usize>, E> {
        match self {
            Self::Empty => Ok(None),
            Self::Node(node_idx) => Ok(Some(*node_idx)),
            Self::Flat {
                targets,
                group_node,
            } => {
                if targets.len() == 1 {
                    Ok(Some(targets[0]))
                } else if let Some(group_idx) = *group_node {
                    Ok(Some(group_idx))
                } else {
                    let group_idx = append_transparent_group_unit(targets, graph, checkpoint)?;
                    *group_node = Some(group_idx);
                    Ok(Some(group_idx))
                }
            }
        }
    }
}

#[derive(Default)]
enum ResolvedFilterEffects {
    #[default]
    Empty,
    /// Small flat list (`<= FLAT_UNION_LIMIT`) supporting exact direct-attribute max-mult dedup.
    Flat {
        targets: Vec<(usize, usize)>,
        group_node: Option<usize>,
    },
    /// Large (`> FLAT_UNION_LIMIT`) or composite union already interned as one graph node (weight 1).
    Node(usize),
}

impl ResolvedFilterEffects {
    fn from_merged<E>(
        targets: Vec<(usize, usize)>,
        graph: &mut ReferenceDependencyGraph,
        checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<Self, E> {
        if targets.is_empty() {
            Ok(Self::Empty)
        } else if targets.len() > FLAT_UNION_LIMIT {
            let group_idx = append_transparent_group_weighted(&targets, graph, checkpoint)?;
            Ok(Self::Node(group_idx))
        } else {
            Ok(Self::Flat {
                targets,
                group_node: None,
            })
        }
    }

    fn as_single_weighted_node<E>(
        &mut self,
        graph: &mut ReferenceDependencyGraph,
        checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<Option<(usize, usize)>, E> {
        match self {
            Self::Empty => Ok(None),
            Self::Node(node_idx) => Ok(Some((*node_idx, 1))),
            Self::Flat {
                targets,
                group_node,
            } => {
                if targets.len() == 1 {
                    Ok(Some(targets[0]))
                } else if let Some(group_idx) = *group_node {
                    Ok(Some((group_idx, 1)))
                } else {
                    let group_idx = append_transparent_group_weighted(targets, graph, checkpoint)?;
                    *group_node = Some(group_idx);
                    Ok(Some((group_idx, 1)))
                }
            }
        }
    }
}

#[derive(Clone)]
enum ActivePatternSet {
    /// Small sorted deduplicated pattern node list (`<= FLAT_UNION_LIMIT`).
    Flat(Rc<[usize]>),
    /// Interned graph node (real pattern or transparent DAG union) for sets `> FLAT_UNION_LIMIT`.
    Node(usize),
}

#[derive(Default)]
struct ResolvedStylesheetGroup {
    masks: ResolvedUnitEffects,
    clips: ResolvedUnitEffects,
    filters: ResolvedFilterEffects,
    fill_patterns: Option<ActivePatternSet>,
    stroke_patterns: Option<ActivePatternSet>,
}

type PatternMergeCache = HashMap<(usize, usize), (Rc<[usize]>, Rc<[usize]>, Rc<[usize]>)>;

#[derive(Default)]
struct PatternSetInterner {
    by_ptr: HashMap<usize, usize>,
    by_contents: HashMap<Rc<[usize]>, usize>,
    retained_aliases: Vec<Rc<[usize]>>,
    /// Caches 2-edge transparent union nodes `(min(a, b), max(a, b)) -> union_node`.
    pair_unions: HashMap<(usize, usize), usize>,
}

impl PatternSetInterner {
    fn intern_sorted_deduped<E>(
        &mut self,
        targets: Vec<usize>,
        graph: &mut ReferenceDependencyGraph,
        checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<Option<ActivePatternSet>, E> {
        if targets.is_empty() {
            return Ok(None);
        }
        if targets.len() <= FLAT_UNION_LIMIT {
            return Ok(Some(ActivePatternSet::Flat(Rc::from(targets))));
        }
        let mut rc = Rc::from(targets);
        let node_idx = self.intern_flat(&mut rc, graph, checkpoint)?;
        Ok(Some(ActivePatternSet::Node(node_idx)))
    }

    fn intern_flat<E>(
        &mut self,
        patterns: &mut Rc<[usize]>,
        graph: &mut ReferenceDependencyGraph,
        checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<usize, E> {
        debug_assert!(!patterns.is_empty());
        if patterns.len() == 1 {
            return Ok(patterns[0]);
        }
        let ptr = Rc::as_ptr(patterns) as *const () as usize;
        if let Some(&node_idx) = self.by_ptr.get(&ptr) {
            return Ok(node_idx);
        }
        if let Some((canonical, &node_idx)) = self.by_contents.get_key_value(patterns) {
            let alias = Rc::clone(patterns);
            self.by_ptr.insert(ptr, node_idx);
            self.retained_aliases.push(alias);
            *patterns = Rc::clone(canonical);
            return Ok(node_idx);
        }
        let node_idx = append_transparent_group_unit(patterns, graph, checkpoint)?;
        self.by_ptr.insert(ptr, node_idx);
        self.by_contents.insert(Rc::clone(patterns), node_idx);
        Ok(node_idx)
    }

    fn intern_active<E>(
        &mut self,
        active: &mut ActivePatternSet,
        graph: &mut ReferenceDependencyGraph,
        checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<usize, E> {
        match active {
            ActivePatternSet::Node(node_idx) => Ok(*node_idx),
            ActivePatternSet::Flat(rc) => self.intern_flat(rc, graph, checkpoint),
        }
    }

    fn union_nodes<E>(
        &mut self,
        node_a: usize,
        node_b: usize,
        graph: &mut ReferenceDependencyGraph,
        checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<usize, E> {
        if node_a == node_b {
            return Ok(node_a);
        }
        let pair = if node_a < node_b {
            (node_a, node_b)
        } else {
            (node_b, node_a)
        };
        if let Some(&union_node) = self.pair_unions.get(&pair) {
            return Ok(union_node);
        }
        let union_node = append_transparent_group_unit(&[pair.0, pair.1], graph, checkpoint)?;
        self.pair_unions.insert(pair, union_node);
        Ok(union_node)
    }

    fn merge_active_sets<E>(
        &mut self,
        mut left: ActivePatternSet,
        mut right: ActivePatternSet,
        merge_cache: &mut PatternMergeCache,
        graph: &mut ReferenceDependencyGraph,
        checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    ) -> std::result::Result<ActivePatternSet, E> {
        if let (ActivePatternSet::Flat(a), ActivePatternSet::Flat(b)) = (&left, &right)
            && a.len().saturating_add(b.len()) <= FLAT_UNION_LIMIT
        {
            let merged =
                merge_pattern_sets_cached(Rc::clone(a), Rc::clone(b), merge_cache, checkpoint)?;
            return Ok(ActivePatternSet::Flat(merged));
        }
        let node_a = self.intern_active(&mut left, graph, checkpoint)?;
        let node_b = self.intern_active(&mut right, graph, checkpoint)?;
        let union_node = self.union_nodes(node_a, node_b, graph, checkpoint)?;
        Ok(ActivePatternSet::Node(union_node))
    }
}

fn mark_explicitly_referenced_effect(
    target: usize,
    real_nodes: usize,
    graph: &ReferenceDependencyGraph,
    explicitly_referenced_effects: &mut [bool],
) {
    if explicitly_referenced_effects.is_empty() {
        return;
    }
    if target < real_nodes {
        explicitly_referenced_effects[target] = true;
    } else {
        for &(candidate, _) in graph.dependencies(target) {
            if candidate < real_nodes {
                explicitly_referenced_effects[candidate] = true;
            }
        }
    }
}

fn append_transparent_group_unit<E>(
    targets: &[usize],
    graph: &mut ReferenceDependencyGraph,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<usize, E> {
    let index = graph.ranges.len();
    let start = graph.edges.len();
    graph.edges.reserve(targets.len());
    for (iteration, &target) in targets.iter().enumerate() {
        checkpoint_loop(iteration, checkpoint)?;
        graph.edges.push((target, 1));
    }
    graph.ranges.push(start..graph.edges.len());
    Ok(index)
}

fn append_transparent_group_weighted<E>(
    targets: &[(usize, usize)],
    graph: &mut ReferenceDependencyGraph,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<usize, E> {
    let index = graph.ranges.len();
    let start = graph.edges.len();
    graph.edges.reserve(targets.len());
    for (iteration, &(target, multiplicity)) in targets.iter().enumerate() {
        checkpoint_loop(iteration, checkpoint)?;
        graph.edges.push((target, multiplicity));
    }
    graph.ranges.push(start..graph.edges.len());
    Ok(index)
}

fn merge_pattern_sets_cached<E>(
    left: Rc<[usize]>,
    right: Rc<[usize]>,
    cache: &mut PatternMergeCache,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<Rc<[usize]>, E> {
    if Rc::ptr_eq(&left, &right) {
        return Ok(left);
    }
    if right.len() == 1 && left.binary_search(&right[0]).is_ok() {
        return Ok(left);
    }
    if left.len() == 1 && right.binary_search(&left[0]).is_ok() {
        return Ok(right);
    }
    let key = (
        Rc::as_ptr(&left) as *const () as usize,
        Rc::as_ptr(&right) as *const () as usize,
    );
    if let Some((_, _, merged)) = cache.get(&key) {
        return Ok(Rc::clone(merged));
    }
    let mut merged = Vec::with_capacity(left.len().saturating_add(right.len()));
    let mut i = 0usize;
    let mut j = 0usize;
    let mut iter = 0usize;
    while i < left.len() && j < right.len() {
        checkpoint_loop(iter, checkpoint)?;
        iter = iter.saturating_add(1);
        match left[i].cmp(&right[j]) {
            std::cmp::Ordering::Less => {
                merged.push(left[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                merged.push(right[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                merged.push(left[i]);
                i += 1;
                j += 1;
            }
        }
    }
    for (k, &v) in left[i..].iter().enumerate() {
        checkpoint_loop(iter.saturating_add(k), checkpoint)?;
        merged.push(v);
    }
    iter = iter.saturating_add(left.len() - i);
    for (k, &v) in right[j..].iter().enumerate() {
        checkpoint_loop(iter.saturating_add(k), checkpoint)?;
        merged.push(v);
    }
    let result = if merged.len() == left.len() && merged.as_slice() == &*left {
        Rc::clone(&left)
    } else if merged.len() == right.len() && merged.as_slice() == &*right {
        Rc::clone(&right)
    } else {
        Rc::from(merged)
    };
    cache.insert(key, (left, right, Rc::clone(&result)));
    Ok(result)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Resolves one flat stylesheet group into effect and pattern handles while updating shared ID and pattern caches"
)]
fn resolve_flat_stylesheet_group<'a, E>(
    raw: &MatchedStylesheetReferences,
    real_nodes: usize,
    has_pattern: bool,
    parsed_ids: &HashMap<&'a str, ParsedIdCandidates>,
    kind_dependencies: &mut [HashMap<&'a str, Option<usize>>; 6],
    explicitly_referenced_effects: &mut [bool],
    pattern_interner: &mut PatternSetInterner,
    graph: &mut ReferenceDependencyGraph,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<ResolvedStylesheetGroup, E> {
    let mut masks = Vec::new();
    for (mi, name) in raw.masks.iter().enumerate() {
        checkpoint_loop(mi, checkpoint)?;
        if let Some(target) = resolve_fact_id_dependency(
            name,
            ReferenceTargetKind::Mask,
            parsed_ids,
            &mut kind_dependencies[ReferenceTargetKind::Mask.parsed_slot()],
            graph,
            checkpoint,
        )? {
            mark_explicitly_referenced_effect(
                target,
                real_nodes,
                graph,
                explicitly_referenced_effects,
            );
            masks.push(target);
        }
    }
    masks.sort_unstable();
    masks.dedup();
    let masks = ResolvedUnitEffects::intern_sorted_deduped(masks, graph, checkpoint)?;

    let mut clips = Vec::new();
    for (ci, name) in raw.clip_paths.iter().enumerate() {
        checkpoint_loop(ci, checkpoint)?;
        if let Some(target) = resolve_fact_id_dependency(
            name,
            ReferenceTargetKind::ClipPath,
            parsed_ids,
            &mut kind_dependencies[ReferenceTargetKind::ClipPath.parsed_slot()],
            graph,
            checkpoint,
        )? {
            mark_explicitly_referenced_effect(
                target,
                real_nodes,
                graph,
                explicitly_referenced_effects,
            );
            clips.push(target);
        }
    }
    clips.sort_unstable();
    clips.dedup();
    let clips = ResolvedUnitEffects::intern_sorted_deduped(clips, graph, checkpoint)?;

    let mut filters = Vec::new();
    for (fi, (name, mult)) in raw.filters.iter().enumerate() {
        checkpoint_loop(fi, checkpoint)?;
        if let Some(target) = resolve_fact_id_dependency(
            name,
            ReferenceTargetKind::Filter,
            parsed_ids,
            &mut kind_dependencies[ReferenceTargetKind::Filter.parsed_slot()],
            graph,
            checkpoint,
        )? {
            mark_explicitly_referenced_effect(
                target,
                real_nodes,
                graph,
                explicitly_referenced_effects,
            );
            filters.push((target, *mult));
        }
    }
    if filters.len() > 1 {
        filters.sort_unstable_by_key(|&(target, _)| target);
        let mut write = 0usize;
        for read in 0..filters.len() {
            let (target, mult) = filters[read];
            if write > 0 && filters[write - 1].0 == target {
                filters[write - 1].1 = filters[write - 1].1.max(mult);
            } else {
                filters[write] = (target, mult);
                write += 1;
            }
        }
        filters.truncate(write);
    }
    let filters = ResolvedFilterEffects::from_merged(filters, graph, checkpoint)?;

    let mut fill_patterns = None;
    let mut stroke_patterns = None;
    if has_pattern {
        if !raw.fill_patterns.is_empty() {
            let mut targets = Vec::with_capacity(raw.fill_patterns.len());
            for (pi, name) in raw.fill_patterns.iter().enumerate() {
                checkpoint_loop(pi, checkpoint)?;
                if let Some(target) = resolve_fact_id_dependency(
                    name,
                    ReferenceTargetKind::Pattern,
                    parsed_ids,
                    &mut kind_dependencies[ReferenceTargetKind::Pattern.parsed_slot()],
                    graph,
                    checkpoint,
                )? {
                    targets.push(target);
                }
            }
            targets.sort_unstable();
            targets.dedup();
            fill_patterns = pattern_interner.intern_sorted_deduped(targets, graph, checkpoint)?;
        }
        if !raw.stroke_patterns.is_empty() {
            let mut targets = Vec::with_capacity(raw.stroke_patterns.len());
            for (pi, name) in raw.stroke_patterns.iter().enumerate() {
                checkpoint_loop(pi, checkpoint)?;
                if let Some(target) = resolve_fact_id_dependency(
                    name,
                    ReferenceTargetKind::Pattern,
                    parsed_ids,
                    &mut kind_dependencies[ReferenceTargetKind::Pattern.parsed_slot()],
                    graph,
                    checkpoint,
                )? {
                    targets.push(target);
                }
            }
            targets.sort_unstable();
            targets.dedup();
            stroke_patterns = pattern_interner.intern_sorted_deduped(targets, graph, checkpoint)?;
        }
    }

    Ok(ResolvedStylesheetGroup {
        masks,
        clips,
        filters,
        fill_patterns,
        stroke_patterns,
    })
}

fn apply_stylesheet_unit_effects<E>(
    elem: usize,
    effects: &mut ResolvedUnitEffects,
    direct_targets: Option<&[usize]>,
    graph: &mut ReferenceDependencyGraph,
    resolved_references: &mut Vec<(usize, usize, usize)>,
    mut inherited_targets: Option<&mut HashMap<usize, Vec<(usize, usize)>>>,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    match effects {
        ResolvedUnitEffects::Empty => Ok(()),
        ResolvedUnitEffects::Node(group_idx) => {
            // Large (`> FLAT_UNION_LIMIT`) or composite unions reuse the interned node directly
            // in O(1), conservatively retaining any direct XML/inline reference on `elem`.
            let target = *group_idx;
            graph.ranges[elem].end += 1;
            resolved_references.push((elem, target, 1));
            if let Some(inherited) = inherited_targets {
                inherited.entry(elem).or_default().push((target, 1));
            }
            Ok(())
        }
        ResolvedUnitEffects::Flat {
            targets,
            group_node,
        } => {
            let has_overlap = if let Some(direct) = direct_targets {
                let mut overlap = false;
                for (idx, &t) in targets.iter().enumerate() {
                    checkpoint_loop(idx, checkpoint)?;
                    if direct.contains(&t) {
                        overlap = true;
                        break;
                    }
                }
                overlap
            } else {
                false
            };
            if !has_overlap {
                let target = if targets.len() == 1 {
                    targets[0]
                } else if let Some(group_idx) = *group_node {
                    group_idx
                } else {
                    let group_idx = append_transparent_group_unit(targets, graph, checkpoint)?;
                    *group_node = Some(group_idx);
                    group_idx
                };
                graph.ranges[elem].end += 1;
                resolved_references.push((elem, target, 1));
                if let Some(inherited) = inherited_targets {
                    inherited.entry(elem).or_default().push((target, 1));
                }
                return Ok(());
            }
            let direct = direct_targets.expect("overlap requires direct targets");
            for (idx, &t) in targets.iter().enumerate() {
                checkpoint_loop(idx, checkpoint)?;
                if direct.contains(&t) {
                    continue;
                }
                graph.ranges[elem].end += 1;
                resolved_references.push((elem, t, 1));
                if let Some(inherited) = inherited_targets.as_deref_mut() {
                    inherited.entry(elem).or_default().push((t, 1));
                }
            }
            Ok(())
        }
    }
}

fn apply_stylesheet_filter_effects<E>(
    elem: usize,
    filters: &mut ResolvedFilterEffects,
    direct_targets: Option<&[(usize, usize)]>,
    graph: &mut ReferenceDependencyGraph,
    resolved_references: &mut Vec<(usize, usize, usize)>,
    mut inherited_targets: Option<&mut HashMap<usize, Vec<(usize, usize)>>>,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    match filters {
        ResolvedFilterEffects::Empty => Ok(()),
        ResolvedFilterEffects::Node(group_idx) => {
            let target = *group_idx;
            graph.ranges[elem].end += 1;
            resolved_references.push((elem, target, 1));
            if let Some(inherited) = inherited_targets {
                inherited.entry(elem).or_default().push((target, 1));
            }
            Ok(())
        }
        ResolvedFilterEffects::Flat {
            targets,
            group_node,
        } => {
            if let Some(direct) = direct_targets {
                for (fi, &(target, mult)) in targets.iter().enumerate() {
                    checkpoint_loop(fi, checkpoint)?;
                    if let Some(&(_, ref_slot)) = direct.iter().find(|&&(t, _)| t == target) {
                        resolved_references[ref_slot].2 = resolved_references[ref_slot].2.max(mult);
                        if let Some(entries) = inherited_targets
                            .as_deref_mut()
                            .and_then(|m| m.get_mut(&elem))
                        {
                            for (existing_target, existing_mult) in entries.iter_mut() {
                                if *existing_target == target {
                                    *existing_mult = (*existing_mult).max(mult);
                                }
                            }
                        }
                    } else {
                        graph.ranges[elem].end += 1;
                        resolved_references.push((elem, target, mult));
                        if let Some(inherited) = inherited_targets.as_deref_mut() {
                            inherited.entry(elem).or_default().push((target, mult));
                        }
                    }
                }
                return Ok(());
            }
            let (target, mult) = if targets.len() == 1 {
                targets[0]
            } else if let Some(group_idx) = *group_node {
                (group_idx, 1)
            } else {
                let group_idx = append_transparent_group_weighted(targets, graph, checkpoint)?;
                *group_node = Some(group_idx);
                (group_idx, 1)
            };
            graph.ranges[elem].end += 1;
            resolved_references.push((elem, target, mult));
            if let Some(inherited) = inherited_targets {
                inherited.entry(elem).or_default().push((target, mult));
            }
            Ok(())
        }
    }
}

fn build_reference_fact_dependencies<E>(
    facts: SvgReferenceFacts,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<(ReferenceDependencyGraph, Vec<usize>, ExpansionMultipliers), E> {
    let SvgReferenceFacts {
        parents,
        node_flags,
        identities,
        references,
        mut effects,
        has_pattern,
        has_effect_inherit,
        has_context_paint,
        pattern_fills,
        pattern_strokes,
        stylesheet_groups,
        element_stylesheet_groups,
    } = facts;
    let real_nodes = parents.len();
    let mut use_ids = HashMap::new();
    let mut parsed_ids = HashMap::<&str, ParsedIdCandidates>::new();
    for (iteration, identity) in identities.iter().enumerate() {
        checkpoint_loop(iteration, checkpoint)?;
        if let Some(id) = identity.ids.raw_value() {
            // Raw XML lookup selects the first local-name ID in document order.
            use_ids.entry(id).or_insert(identity.element);
        }
        if let Some(id) = identity.ids.parsed.as_deref() {
            let candidate = (identity.element, identity.kind);
            match parsed_ids.entry(id) {
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    entry.get_mut().additional.push(candidate);
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(ParsedIdCandidates {
                        first: candidate,
                        additional: Vec::new(),
                    });
                }
            }
        }
    }

    let mut graph = ReferenceDependencyGraph {
        ranges: vec![0..0; real_nodes],
        edges: Vec::new(),
        real_nodes,
    };
    let mut kind_dependencies: [HashMap<&str, Option<usize>>; 6] = Default::default();
    let mut resolved_references = Vec::with_capacity(references.len());
    let mut use_node_targets: HashMap<usize, usize> = HashMap::new();
    let mut marker_refs_by_node: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
    let mut inherited_effect_targets: [HashMap<usize, Vec<(usize, usize)>>; 3] = Default::default();
    let has_stylesheet_groups = !element_stylesheet_groups.is_empty();
    let mut direct_effect_targets: [HashMap<usize, Vec<usize>>; 2] = Default::default();
    let mut direct_filter_targets: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
    let mut explicitly_referenced_effects = if effects.is_empty() {
        Vec::new()
    } else {
        vec![false; real_nodes]
    };
    let track_use_targets = has_pattern || has_effect_inherit;
    let track_marker_context = has_pattern && has_context_paint;
    for (iteration, SourceReference { source, reference }) in references.into_iter().enumerate() {
        checkpoint_loop(iteration, checkpoint)?;
        let target_kind = reference.target_kind;
        let target = match target_kind {
            ReferenceTargetKind::UseElement => {
                let resolved = use_ids.get(reference.target.as_str()).copied();
                if track_use_targets && let Some(target_idx) = resolved {
                    use_node_targets.insert(source, target_idx);
                }
                resolved
            }
            kind => resolve_fact_id_dependency(
                &reference.target,
                kind,
                &parsed_ids,
                &mut kind_dependencies[kind.parsed_slot()],
                &mut graph,
                checkpoint,
            )?,
        };
        if let Some(target) = target {
            let ref_slot = resolved_references.len();
            graph.ranges[source].end += 1;
            resolved_references.push((source, target, reference.multiplicity));
            if track_marker_context && matches!(target_kind, ReferenceTargetKind::Marker) {
                marker_refs_by_node
                    .entry(source)
                    .or_default()
                    .push((target, reference.multiplicity));
            }
            let effect_slot = match target_kind {
                ReferenceTargetKind::Mask => Some(0usize),
                ReferenceTargetKind::ClipPath => Some(1usize),
                ReferenceTargetKind::Filter => Some(2usize),
                _ => None,
            };
            if let Some(slot) = effect_slot {
                mark_explicitly_referenced_effect(
                    target,
                    real_nodes,
                    &graph,
                    &mut explicitly_referenced_effects,
                );
                if has_stylesheet_groups {
                    match slot {
                        0 | 1 => {
                            direct_effect_targets[slot]
                                .entry(source)
                                .or_default()
                                .push(target);
                        }
                        2 => {
                            direct_filter_targets
                                .entry(source)
                                .or_default()
                                .push((target, ref_slot));
                        }
                        _ => unreachable!(),
                    }
                }
                if has_effect_inherit {
                    inherited_effect_targets[slot]
                        .entry(source)
                        .or_default()
                        .push((target, reference.multiplicity));
                }
            }
        }
    }

    let mut pattern_interner = PatternSetInterner::default();
    let mut stylesheet_fill_sets: Vec<Option<ActivePatternSet>> = Vec::new();
    let mut stylesheet_stroke_sets: Vec<Option<ActivePatternSet>> = Vec::new();
    if has_stylesheet_groups {
        let mut resolved_groups: Vec<Option<ResolvedStylesheetGroup>> =
            (0..stylesheet_groups.len()).map(|_| None).collect();
        for (iteration, (elem, group_id)) in element_stylesheet_groups.into_iter().enumerate() {
            checkpoint_loop(iteration, checkpoint)?;
            if resolved_groups[group_id].is_none() {
                match &stylesheet_groups[group_id].kind {
                    StylesheetGroupKind::Flat(raw) => {
                        let resolved = resolve_flat_stylesheet_group(
                            raw,
                            real_nodes,
                            has_pattern,
                            &parsed_ids,
                            &mut kind_dependencies,
                            &mut explicitly_referenced_effects,
                            &mut pattern_interner,
                            &mut graph,
                            checkpoint,
                        )?;
                        resolved_groups[group_id] = Some(resolved);
                    }
                    StylesheetGroupKind::Composite(children) => {
                        let mut mask_nodes = Vec::new();
                        let mut clip_nodes = Vec::new();
                        let mut filter_nodes = Vec::new();
                        let mut fill_nodes = Vec::new();
                        let mut stroke_nodes = Vec::new();
                        for (ci, &child_gid) in children.iter().enumerate() {
                            checkpoint_loop(ci, checkpoint)?;
                            if resolved_groups[child_gid].is_none() {
                                let StylesheetGroupKind::Flat(raw) =
                                    &stylesheet_groups[child_gid].kind
                                else {
                                    unreachable!("composite children are always flat base groups");
                                };
                                let child_resolved = resolve_flat_stylesheet_group(
                                    raw,
                                    real_nodes,
                                    has_pattern,
                                    &parsed_ids,
                                    &mut kind_dependencies,
                                    &mut explicitly_referenced_effects,
                                    &mut pattern_interner,
                                    &mut graph,
                                    checkpoint,
                                )?;
                                resolved_groups[child_gid] = Some(child_resolved);
                            }
                            let child = resolved_groups[child_gid]
                                .as_mut()
                                .expect("child stylesheet group was just resolved");
                            if let Some(node) =
                                child.masks.as_single_node(&mut graph, checkpoint)?
                            {
                                mask_nodes.push(node);
                            }
                            if let Some(node) =
                                child.clips.as_single_node(&mut graph, checkpoint)?
                            {
                                clip_nodes.push(node);
                            }
                            if let Some(entry) = child
                                .filters
                                .as_single_weighted_node(&mut graph, checkpoint)?
                            {
                                filter_nodes.push(entry);
                            }
                            if let Some(pat) = child.fill_patterns.as_mut() {
                                fill_nodes.push(
                                    pattern_interner.intern_active(pat, &mut graph, checkpoint)?,
                                );
                            }
                            if let Some(pat) = child.stroke_patterns.as_mut() {
                                stroke_nodes.push(
                                    pattern_interner.intern_active(pat, &mut graph, checkpoint)?,
                                );
                            }
                        }

                        mask_nodes.sort_unstable();
                        mask_nodes.dedup();
                        let masks = match mask_nodes.len() {
                            0 => ResolvedUnitEffects::Empty,
                            1 => ResolvedUnitEffects::Node(mask_nodes[0]),
                            _ => ResolvedUnitEffects::Node(append_transparent_group_unit(
                                &mask_nodes,
                                &mut graph,
                                checkpoint,
                            )?),
                        };

                        clip_nodes.sort_unstable();
                        clip_nodes.dedup();
                        let clips = match clip_nodes.len() {
                            0 => ResolvedUnitEffects::Empty,
                            1 => ResolvedUnitEffects::Node(clip_nodes[0]),
                            _ => ResolvedUnitEffects::Node(append_transparent_group_unit(
                                &clip_nodes,
                                &mut graph,
                                checkpoint,
                            )?),
                        };

                        let filters = match filter_nodes.len() {
                            0 => ResolvedFilterEffects::Empty,
                            1 if filter_nodes[0].1 == 1 => {
                                ResolvedFilterEffects::Node(filter_nodes[0].0)
                            }
                            1 => ResolvedFilterEffects::Flat {
                                targets: filter_nodes,
                                group_node: None,
                            },
                            _ => ResolvedFilterEffects::Node(append_transparent_group_weighted(
                                &filter_nodes,
                                &mut graph,
                                checkpoint,
                            )?),
                        };

                        fill_nodes.sort_unstable();
                        fill_nodes.dedup();
                        let fill_patterns = match fill_nodes.len() {
                            0 => None,
                            1 => Some(ActivePatternSet::Node(fill_nodes[0])),
                            2 => Some(ActivePatternSet::Node(pattern_interner.union_nodes(
                                fill_nodes[0],
                                fill_nodes[1],
                                &mut graph,
                                checkpoint,
                            )?)),
                            _ => Some(ActivePatternSet::Node(append_transparent_group_unit(
                                &fill_nodes,
                                &mut graph,
                                checkpoint,
                            )?)),
                        };

                        stroke_nodes.sort_unstable();
                        stroke_nodes.dedup();
                        let stroke_patterns = match stroke_nodes.len() {
                            0 => None,
                            1 => Some(ActivePatternSet::Node(stroke_nodes[0])),
                            2 => Some(ActivePatternSet::Node(pattern_interner.union_nodes(
                                stroke_nodes[0],
                                stroke_nodes[1],
                                &mut graph,
                                checkpoint,
                            )?)),
                            _ => Some(ActivePatternSet::Node(append_transparent_group_unit(
                                &stroke_nodes,
                                &mut graph,
                                checkpoint,
                            )?)),
                        };

                        resolved_groups[group_id] = Some(ResolvedStylesheetGroup {
                            masks,
                            clips,
                            filters,
                            fill_patterns,
                            stroke_patterns,
                        });
                    }
                }
            }

            let resolved = resolved_groups[group_id]
                .as_mut()
                .expect("stylesheet group was just resolved");
            apply_stylesheet_unit_effects(
                elem,
                &mut resolved.masks,
                direct_effect_targets[0].get(&elem).map(Vec::as_slice),
                &mut graph,
                &mut resolved_references,
                has_effect_inherit.then_some(&mut inherited_effect_targets[0]),
                checkpoint,
            )?;
            apply_stylesheet_unit_effects(
                elem,
                &mut resolved.clips,
                direct_effect_targets[1].get(&elem).map(Vec::as_slice),
                &mut graph,
                &mut resolved_references,
                has_effect_inherit.then_some(&mut inherited_effect_targets[1]),
                checkpoint,
            )?;
            apply_stylesheet_filter_effects(
                elem,
                &mut resolved.filters,
                direct_filter_targets.get(&elem).map(Vec::as_slice),
                &mut graph,
                &mut resolved_references,
                has_effect_inherit.then_some(&mut inherited_effect_targets[2]),
                checkpoint,
            )?;
            if let Some(patterns) = &resolved.fill_patterns {
                if stylesheet_fill_sets.is_empty() {
                    stylesheet_fill_sets.resize(real_nodes, None);
                }
                stylesheet_fill_sets[elem] = Some(patterns.clone());
            }
            if let Some(patterns) = &resolved.stroke_patterns {
                if stylesheet_stroke_sets.is_empty() {
                    stylesheet_stroke_sets.resize(real_nodes, None);
                }
                stylesheet_stroke_sets[elem] = Some(patterns.clone());
            }
        }
    }
    drop(stylesheet_groups);
    drop(direct_effect_targets);
    drop(direct_filter_targets);

    if !explicitly_referenced_effects.is_empty() {
        // Effects that already participate via explicit mask/clip-path/filter dependency edges
        // are accurately accounted for in the composed DAG (including multiplicities and chains);
        // keep the flat CSS-blind fallback only for unreferenced effect definitions.
        effects.retain(|&index| !explicitly_referenced_effects[index]);
    }
    drop(explicitly_referenced_effects);

    let mut multipliers = ExpansionMultipliers::default();
    if has_effect_inherit {
        for (slot, inherit_flag) in [
            (0usize, FLAG_INHERITS_MASK),
            (1usize, FLAG_INHERITS_CLIP_PATH),
            (2usize, FLAG_INHERITS_FILTER),
        ] {
            if inherited_effect_targets[slot].is_empty() {
                continue;
            }
            let mut interned_parent_groups: HashMap<usize, usize> = HashMap::new();
            for node_idx in 0..real_nodes {
                checkpoint_loop(node_idx, checkpoint)?;
                if node_flags[node_idx] & inherit_flag == 0 {
                    continue;
                }
                let parent = parents[node_idx];
                if parent == usize::MAX {
                    continue;
                }
                let Some(parent_len) = inherited_effect_targets[slot].get(&parent).map(Vec::len)
                else {
                    continue;
                };
                if parent_len == 0 {
                    continue;
                }
                // Intern multi-target parent effect lists once as a transparent weighted group node
                // so N inheriting children add N edges instead of N * K.
                let (target, multiplicity) = if parent_len == 1 {
                    inherited_effect_targets[slot][&parent][0]
                } else if let Some(&group_idx) = interned_parent_groups.get(&parent) {
                    (group_idx, 1)
                } else {
                    let group_idx = append_transparent_group_weighted(
                        &inherited_effect_targets[slot][&parent],
                        &mut graph,
                        checkpoint,
                    )?;
                    interned_parent_groups.insert(parent, group_idx);
                    (group_idx, 1)
                };
                let entry = inherited_effect_targets[slot].entry(node_idx).or_default();
                if !entry
                    .iter()
                    .any(|&(existing, mult)| existing == target && mult >= multiplicity)
                {
                    entry.push((target, multiplicity));
                    graph.ranges[node_idx].end += 1;
                    resolved_references.push((node_idx, target, multiplicity));
                }
            }
            // Account for `<use href="#target" mask="url(#m)">` shadow-tree inheritance when
            // `#target` carries `mask="inherit"` / `clip-path="inherit"` / `filter="inherit"`.
            for (use_iter, (&use_node, &use_target)) in use_node_targets.iter().enumerate() {
                checkpoint_loop(use_iter, checkpoint)?;
                if node_flags[use_target] & inherit_flag == 0 {
                    continue;
                }
                if let Some(effect_targets) = inherited_effect_targets[slot].get(&use_node) {
                    for (ei, &(effect_target, multiplicity)) in effect_targets.iter().enumerate() {
                        checkpoint_loop(ei, checkpoint)?;
                        multipliers.use_effects.push(UseEffectMultiplier {
                            use_node,
                            use_target,
                            effect_target,
                            multiplicity,
                        });
                    }
                }
            }
        }
    }
    drop(inherited_effect_targets);

    if has_pattern
        && (!pattern_fills.is_empty()
            || !pattern_strokes.is_empty()
            || !stylesheet_fill_sets.is_empty()
            || !stylesheet_stroke_sets.is_empty())
    {
        for (entries, stylesheet_sets, clear_flag, inherit_flag) in [
            (
                pattern_fills,
                stylesheet_fill_sets,
                FLAG_CLEARS_FILL,
                FLAG_INHERITS_FILL,
            ),
            (
                pattern_strokes,
                stylesheet_stroke_sets,
                FLAG_CLEARS_STROKE,
                FLAG_INHERITS_STROKE,
            ),
        ] {
            if entries.is_empty() && stylesheet_sets.is_empty() {
                continue;
            }
            let mut raw_direct_targets: HashMap<usize, Vec<usize>> = HashMap::new();
            for (iteration, (node_idx, target_name)) in entries.into_iter().enumerate() {
                checkpoint_loop(iteration, checkpoint)?;
                if let Some(target_idx) = resolve_fact_id_dependency(
                    &target_name,
                    ReferenceTargetKind::Pattern,
                    &parsed_ids,
                    &mut kind_dependencies[ReferenceTargetKind::Pattern.parsed_slot()],
                    &mut graph,
                    checkpoint,
                )? {
                    raw_direct_targets
                        .entry(node_idx)
                        .or_default()
                        .push(target_idx);
                }
            }
            if raw_direct_targets.is_empty() && stylesheet_sets.is_empty() {
                continue;
            }
            let mut direct_targets: HashMap<usize, ActivePatternSet> =
                HashMap::with_capacity(raw_direct_targets.len());
            for (iteration, (node_idx, mut list)) in raw_direct_targets.into_iter().enumerate() {
                checkpoint_loop(iteration, checkpoint)?;
                list.sort_unstable();
                list.dedup();
                if let Some(set) =
                    pattern_interner.intern_sorted_deduped(list, &mut graph, checkpoint)?
                {
                    direct_targets.insert(node_idx, set);
                }
            }

            let mut active_targets: Vec<Option<ActivePatternSet>> = vec![None; real_nodes];
            let mut merge_cache: PatternMergeCache = HashMap::new();
            for node_idx in 0..real_nodes {
                checkpoint_loop(node_idx, checkpoint)?;
                let parent = parents[node_idx];
                let direct_local = direct_targets.remove(&node_idx);
                let css_local = stylesheet_sets
                    .get(node_idx)
                    .and_then(|opt| opt.as_ref().cloned());
                let local = match (direct_local, css_local) {
                    (None, None) => None,
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (Some(a), Some(b)) => Some(pattern_interner.merge_active_sets(
                        a,
                        b,
                        &mut merge_cache,
                        &mut graph,
                        checkpoint,
                    )?),
                };
                // Preserve ancestor pattern targets unless an explicit XML presentation
                // attribute shadows `fill`/`stroke` without `inherit` or `context-*`.
                let preserve_parent = (node_flags[node_idx] & inherit_flag != 0)
                    || (node_flags[node_idx] & clear_flag == 0);
                let parent_active = if preserve_parent && parent != usize::MAX {
                    active_targets[parent].as_ref().cloned()
                } else {
                    None
                };
                let current = match (parent_active, local) {
                    (None, None) => None,
                    (Some(p), None) => Some(p),
                    (None, Some(l)) => Some(l),
                    (Some(p), Some(l)) => Some(pattern_interner.merge_active_sets(
                        p,
                        l,
                        &mut merge_cache,
                        &mut graph,
                        checkpoint,
                    )?),
                };
                if let Some(mut active) = current {
                    if node_flags[node_idx] & FLAG_CONSUMES_PAINT != 0 {
                        let target_node =
                            pattern_interner.intern_active(&mut active, &mut graph, checkpoint)?;
                        graph.ranges[node_idx].end += 1;
                        resolved_references.push((node_idx, target_node, 1));
                        if node_flags[node_idx] & FLAG_IS_USE != 0
                            && let Some(&use_target) = use_node_targets.get(&node_idx)
                        {
                            multipliers.use_patterns.push(UsePatternMultiplier {
                                use_node: node_idx,
                                use_target,
                                pattern_target: target_node,
                            });
                        }
                        if let Some(markers) = marker_refs_by_node.get(&node_idx) {
                            for &(marker_target, marker_multiplicity) in markers {
                                multipliers.context_paints.push(ContextPaintMultiplier {
                                    shape_node: node_idx,
                                    marker_target,
                                    marker_multiplicity,
                                    pattern_target: target_node,
                                });
                            }
                        }
                    }
                    active_targets[node_idx] = Some(active);
                }
            }
        }
    }
    if !multipliers.context_paints.is_empty() {
        multipliers.context_paint_nodes = node_flags
            .iter()
            .map(|&flags| flags & FLAG_USES_CONTEXT_PAINT != 0)
            .collect();
    }

    // No graph node retains strings or an ID index. Sparse XML facts are consumed here.
    drop(use_ids);
    drop(parsed_ids);
    drop(kind_dependencies);
    drop(identities);
    drop(use_node_targets);
    drop(marker_refs_by_node);

    for (iteration, &parent) in parents.iter().enumerate().skip(1) {
        checkpoint_loop(iteration, checkpoint)?;
        graph.ranges[parent].end += 1;
    }
    let tree_start = graph.edges.len();
    let mut end = tree_start;
    for (iteration, range) in graph.ranges[..real_nodes].iter_mut().enumerate() {
        checkpoint_loop(iteration, checkpoint)?;
        let count = range.end;
        *range = end..end + count;
        end += count;
    }
    graph.edges.resize(end, (0, 0));
    // Each actual tree edge is written directly to its final arena once, without child lists.
    for (index, parent) in parents.into_iter().enumerate().skip(1) {
        checkpoint_loop(index, checkpoint)?;
        graph.edges[graph.ranges[parent].start] = (index, 1);
        graph.ranges[parent].start += 1;
        #[cfg(test)]
        record_reference_analysis_work(|work| work.tree_edges += 1);
    }
    for (iteration, (source, target, multiplicity)) in resolved_references.into_iter().enumerate() {
        checkpoint_loop(iteration, checkpoint)?;
        graph.edges[graph.ranges[source].start] = (target, multiplicity);
        graph.ranges[source].start += 1;
    }
    let mut start = tree_start;
    for (iteration, range) in graph.ranges[..real_nodes].iter_mut().enumerate() {
        checkpoint_loop(iteration, checkpoint)?;
        range.start = start;
        start = range.end;
    }
    #[cfg(test)]
    record_reference_analysis_work(|work| work.dependency_nodes += graph.ranges.len());
    Ok((graph, effects, multipliers))
}

fn resolve_fact_id_dependency<'a, E>(
    target: &str,
    target_kind: ReferenceTargetKind,
    parsed_ids: &HashMap<&'a str, ParsedIdCandidates>,
    resolved: &mut HashMap<&'a str, Option<usize>>,
    graph: &mut ReferenceDependencyGraph,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<Option<usize>, E> {
    checkpoint()?;
    let Some((id, candidates)) = parsed_ids.get_key_value(target) else {
        return Ok(None);
    };
    if candidates.additional.is_empty() {
        let (index, kind) = candidates.first;
        return Ok(target_kind.matches(kind).then_some(index));
    }
    if let Some(&dependency) = resolved.get(target) {
        return Ok(dependency);
    }
    let mut candidates = candidates
        .iter()
        .filter_map(|&(index, kind)| target_kind.matches(kind).then_some(index));
    let dependency = match (candidates.next(), candidates.next()) {
        (None, _) => None,
        (Some(first), None) => Some(first),
        (Some(first), Some(second)) => {
            let index = graph.ranges.len();
            let start = graph.edges.len();
            graph.edges.extend([(first, 1), (second, 1)]);
            for (iteration, candidate) in candidates.enumerate() {
                checkpoint_loop(iteration, checkpoint)?;
                graph.edges.push((candidate, 1));
            }
            graph.ranges.push(start..graph.edges.len());
            Some(index)
        }
    };
    resolved.insert(*id, dependency);
    Ok(dependency)
}

pub(super) fn summarize_svg_reference_dependencies_with_checkpoints<E>(
    graph: &ReferenceDependencyGraph,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> ReferencePlanningResult<SvgStructureMetrics, E> {
    analyze_compact_reference_dependencies::<false, _>(
        graph,
        &[],
        &ExpansionMultipliers::default(),
        checkpoint,
    )
    .map(|analysis| analysis.structure)
}

fn analyze_compact_reference_dependencies<const DETAILED: bool, E>(
    graph: &ReferenceDependencyGraph,
    effects: &[usize],
    multipliers: &ExpansionMultipliers,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
) -> ReferencePlanningResult<SvgReferenceAnalysis, E> {
    // User element budgets can exceed a native backend's ceiling. Count independently of that
    // ceiling so an observational compatibility failure cannot hide a resource-limit failure.
    let nodes_len = graph.ranges.len();
    let mut states = vec![0_u8; nodes_len];
    let mut expanded_elements = vec![0_usize; nodes_len];
    let mut expanded_depths = vec![0_usize; nodes_len];
    let track_context_paint = !multipliers.context_paints.is_empty();
    let mut subtree_has_context_paint = if track_context_paint {
        vec![false; nodes_len]
    } else {
        Vec::new()
    };
    let mut postorder = if DETAILED {
        Vec::with_capacity(nodes_len)
    } else {
        Vec::new()
    };
    let use_pattern_by_node: Option<HashMap<usize, Vec<(usize, usize)>>> =
        if multipliers.use_patterns.is_empty() {
            None
        } else {
            let mut map: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
            for item in &multipliers.use_patterns {
                map.entry(item.use_node)
                    .or_default()
                    .push((item.use_target, item.pattern_target));
            }
            Some(map)
        };
    type TripleIndexMap = HashMap<usize, Vec<(usize, usize, usize)>>;
    let use_effect_by_node: Option<TripleIndexMap> = if multipliers.use_effects.is_empty() {
        None
    } else {
        let mut map = TripleIndexMap::new();
        for item in &multipliers.use_effects {
            map.entry(item.use_node).or_default().push((
                item.use_target,
                item.effect_target,
                item.multiplicity,
            ));
        }
        Some(map)
    };
    let context_paint_by_node: Option<TripleIndexMap> = if multipliers.context_paints.is_empty() {
        None
    } else {
        let mut map = TripleIndexMap::new();
        for item in &multipliers.context_paints {
            map.entry(item.shape_node).or_default().push((
                item.marker_target,
                item.marker_multiplicity,
                item.pattern_target,
            ));
        }
        Some(map)
    };
    #[cfg(test)]
    record_reference_analysis_work(|work| {
        work.postorder_slots += if DETAILED { nodes_len } else { 0 };
    });
    let mut stack = vec![(0_usize, false)];
    let mut traversal_iteration = 0usize;
    let mut dependency_iteration = 0usize;

    while let Some((index, complete)) = stack.pop() {
        checkpoint_loop(traversal_iteration, checkpoint)
            .map_err(ReferencePlanningError::Checkpoint)?;
        traversal_iteration = traversal_iteration.saturating_add(1);
        if complete {
            let is_group = index >= graph.real_nodes;
            let mut elements = if is_group { 0_usize } else { 1 };
            let mut depth = 0_usize;
            let mut has_ctx = track_context_paint
                && !is_group
                && multipliers
                    .context_paint_nodes
                    .get(index)
                    .copied()
                    .unwrap_or(false);
            for &(dependency, multiplicity) in graph.dependencies(index) {
                checkpoint_loop(dependency_iteration, checkpoint)
                    .map_err(ReferencePlanningError::Checkpoint)?;
                dependency_iteration = dependency_iteration.saturating_add(1);
                let dependency_elements =
                    expanded_elements[dependency].saturating_mul(multiplicity);
                elements = elements.saturating_add(dependency_elements);
                let dependency_depth = expanded_depths[dependency];
                depth = depth.max(if is_group {
                    dependency_depth
                } else {
                    dependency_depth.saturating_add(1)
                });
                if track_context_paint {
                    has_ctx |= subtree_has_context_paint[dependency];
                }
            }
            if let Some(extras) = use_pattern_by_node.as_ref().and_then(|map| map.get(&index)) {
                for &(use_target, pattern_target) in extras {
                    let extra_instances = expanded_elements[use_target].saturating_sub(1);
                    elements = elements.saturating_add(
                        expanded_elements[pattern_target].saturating_mul(extra_instances),
                    );
                    depth = depth.max(
                        expanded_depths[use_target]
                            .saturating_add(expanded_depths[pattern_target])
                            .saturating_add(1),
                    );
                }
            }
            if let Some(extras) = use_effect_by_node.as_ref().and_then(|map| map.get(&index)) {
                for &(use_target, effect_target, multiplicity) in extras {
                    let extra_instances = expanded_elements[use_target];
                    elements = elements.saturating_add(
                        expanded_elements[effect_target]
                            .saturating_mul(multiplicity)
                            .saturating_mul(extra_instances),
                    );
                    depth = depth.max(
                        expanded_depths[use_target]
                            .saturating_add(expanded_depths[effect_target])
                            .saturating_add(1),
                    );
                }
            }
            if let Some(extras) = context_paint_by_node
                .as_ref()
                .and_then(|map| map.get(&index))
            {
                for &(marker_target, marker_multiplicity, pattern_target) in extras {
                    if subtree_has_context_paint[marker_target] {
                        let extra_instances =
                            marker_multiplicity.saturating_mul(expanded_elements[marker_target]);
                        elements = elements.saturating_add(
                            expanded_elements[pattern_target].saturating_mul(extra_instances),
                        );
                        depth = depth.max(
                            expanded_depths[marker_target]
                                .saturating_add(expanded_depths[pattern_target])
                                .saturating_add(1),
                        );
                    }
                }
            }
            if track_context_paint {
                subtree_has_context_paint[index] = has_ctx;
            }
            expanded_elements[index] = elements;
            expanded_depths[index] = depth;
            states[index] = 2;
            if DETAILED {
                postorder.push(index);
            }
            continue;
        }

        match states[index] {
            0 => {
                states[index] = 1;
                stack.push((index, true));
                for &(dependency, _) in graph.dependencies(index).iter().rev() {
                    checkpoint_loop(dependency_iteration, checkpoint)
                        .map_err(ReferencePlanningError::Checkpoint)?;
                    dependency_iteration = dependency_iteration.saturating_add(1);
                    match states[dependency] {
                        0 => stack.push((dependency, false)),
                        1 => {
                            checkpoint().map_err(ReferencePlanningError::Checkpoint)?;
                            return Err(ReferencePlanningError::Invalid(
                                "same-document SVG expansion references contain a cycle"
                                    .to_string(),
                            ));
                        }
                        2 => {}
                        _ => unreachable!("SVG reference traversal state is bounded"),
                    }
                }
            }
            1 => {
                checkpoint().map_err(ReferencePlanningError::Checkpoint)?;
                return Err(ReferencePlanningError::Invalid(
                    "same-document SVG expansion references contain a cycle".to_string(),
                ));
            }
            2 => {}
            _ => unreachable!("SVG reference traversal state is bounded"),
        }
    }

    let mut raw_element_occurrences = if DETAILED {
        vec![0_usize; nodes_len]
    } else {
        Vec::new()
    };
    #[cfg(test)]
    record_reference_analysis_work(|work| {
        work.occurrence_slots += if DETAILED { nodes_len } else { 0 };
    });
    if DETAILED {
        raw_element_occurrences[0] = 1;
    }
    let application_upper_bound = expanded_elements[0];
    for (iteration, &index) in effects.iter().enumerate() {
        checkpoint_loop(iteration, checkpoint).map_err(ReferencePlanningError::Checkpoint)?;
        // The XML owner includes every real node under the SVG root. After cycle checking,
        // an extra root edge to an effect cannot change non-root costs or topological order.
        debug_assert!(index != 0 && states[index] == 2);
        // Charge each filter/mask/clip-path once per baseline expanded element, preserving
        // the conservative CSS-independent bound without evaluating the graph a second time.
        expanded_elements[0] = expanded_elements[0]
            .saturating_add(expanded_elements[index].saturating_mul(application_upper_bound));
        expanded_depths[0] = expanded_depths[0].max(expanded_depths[index].saturating_add(1));
        if DETAILED {
            raw_element_occurrences[index] =
                raw_element_occurrences[index].saturating_add(application_upper_bound);
        }
    }
    let mut occurrence_dependency_iteration = 0usize;
    for (iteration, index) in postorder.into_iter().rev().enumerate() {
        checkpoint_loop(iteration, checkpoint).map_err(ReferencePlanningError::Checkpoint)?;
        let occurrences = raw_element_occurrences[index];
        for &(dependency, multiplicity) in graph.dependencies(index) {
            checkpoint_loop(occurrence_dependency_iteration, checkpoint)
                .map_err(ReferencePlanningError::Checkpoint)?;
            occurrence_dependency_iteration = occurrence_dependency_iteration.saturating_add(1);
            #[cfg(test)]
            record_reference_analysis_work(|work| {
                work.occurrence_edges += 1;
            });
            let added = occurrences.saturating_mul(multiplicity);
            raw_element_occurrences[dependency] =
                raw_element_occurrences[dependency].saturating_add(added);
        }
        if let Some(extras) = use_pattern_by_node.as_ref().and_then(|map| map.get(&index)) {
            for &(use_target, pattern_target) in extras {
                let extra_instances = expanded_elements[use_target].saturating_sub(1);
                let added = occurrences.saturating_mul(extra_instances);
                raw_element_occurrences[pattern_target] =
                    raw_element_occurrences[pattern_target].saturating_add(added);
            }
        }
        if let Some(extras) = use_effect_by_node.as_ref().and_then(|map| map.get(&index)) {
            for &(use_target, effect_target, multiplicity) in extras {
                let extra_instances = expanded_elements[use_target];
                let added = occurrences
                    .saturating_mul(multiplicity)
                    .saturating_mul(extra_instances);
                raw_element_occurrences[effect_target] =
                    raw_element_occurrences[effect_target].saturating_add(added);
            }
        }
        if let Some(extras) = context_paint_by_node
            .as_ref()
            .and_then(|map| map.get(&index))
        {
            for &(marker_target, marker_multiplicity, pattern_target) in extras {
                if subtree_has_context_paint[marker_target] {
                    let extra_instances =
                        marker_multiplicity.saturating_mul(expanded_elements[marker_target]);
                    let added = occurrences.saturating_mul(extra_instances);
                    raw_element_occurrences[pattern_target] =
                        raw_element_occurrences[pattern_target].saturating_add(added);
                }
            }
        }
    }
    raw_element_occurrences.truncate(graph.real_nodes);

    Ok(SvgReferenceAnalysis {
        structure: SvgStructureMetrics {
            elements: expanded_elements[0],
            max_tree_depth: expanded_depths[0],
        },
        raw_element_occurrences: raw_element_occurrences.into_boxed_slice(),
    })
}

// usvg maps attributes from these namespaces to SVG attribute ids by local name.
fn usvg_consumes_attribute_namespace(namespace: ResolveResult<'_>) -> Result<bool> {
    match namespace {
        ResolveResult::Unknown(prefix) => Err(validation_error(format!(
            "attribute uses an unknown namespace prefix {prefix:?}"
        ))),
        ResolveResult::Unbound => Ok(true),
        ResolveResult::Bound(namespace) => {
            let namespace = namespace.as_ref();
            Ok(namespace == SVG_NAMESPACE
                || namespace == XLINK_NAMESPACE
                || namespace == XML_NAMESPACE)
        }
    }
}

fn validate_namespace(namespace: ResolveResult<'_>, is_root: bool) -> Result<()> {
    match namespace {
        ResolveResult::Unknown(prefix) => Err(validation_error(format!(
            "element uses an unknown namespace prefix {prefix:?}"
        ))),
        ResolveResult::Bound(namespace) if is_root && namespace.as_ref() != SVG_NAMESPACE => Err(
            validation_error("the root element uses a non-SVG namespace"),
        ),
        ResolveResult::Unbound | ResolveResult::Bound(_) => Ok(()),
    }
}

fn reject_unknown_namespace(namespace: ResolveResult<'_>) -> Result<()> {
    match namespace {
        ResolveResult::Unknown(prefix) => Err(validation_error(format!(
            "element uses an unknown namespace prefix {prefix:?}"
        ))),
        ResolveResult::Unbound | ResolveResult::Bound(_) => Ok(()),
    }
}

fn validate_style_text(css: &str, checkpoint: &mut impl FnMut() -> Result<()>) -> Result<()> {
    match validate_resvg_css_stylesheet_with_checkpoints(css, checkpoint) {
        Ok(()) => Ok(()),
        Err(CssValidationError::Invalid(error)) => {
            checkpoint()?;
            Err(validation_error(format!(
                "invalid <style> content: {error}"
            )))
        }
        Err(CssValidationError::Checkpoint(error)) => Err(error),
    }
}

fn validation_error(message: impl Into<String>) -> Error {
    Error::svg_postprocess(VALIDATION_PASS, message)
}

#[cfg(test)]
mod tests;
