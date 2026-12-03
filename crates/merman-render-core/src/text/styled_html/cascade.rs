use super::HtmlTextFragment;
use crate::mermaid_style::{
    CssFontSizeContext, HtmlTextGeometry, HtmlTextGeometryDeclarations, HtmlTextProperty,
    is_supported_css_color_value, is_supported_css_font_style_value,
    is_supported_css_font_weight_value, parse_style_declaration, resolve_mermaid_font_size_px,
    visit_style_declaration_boundaries_with_checkpoints,
};
use crate::svg_scan::{
    SvgTagScanner, checkpoint_loop, decode_xml_style_text_with_checkpoints_dyn, end_tag_name,
    find_pattern_with_checkpoints_dyn, find_tag_end_with_checkpoints_dyn, start_tag_name,
    trim_with_checkpoints_dyn, with_dyn_checkpoint,
};
use crate::text::html_wrap::HtmlWhiteSpace;
use crate::text::{TextStyle, resolve_css_font_weight, xhtml_font_default};
use cssparser::{
    AtRuleParser, BasicParseErrorKind, CowRcStr, ParseError, Parser, ParserState,
    QualifiedRuleParser, StyleSheetParser, Token, parse_important,
};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
#[cfg(feature = "svg-fallback")]
use std::ops::Range;
use std::sync::Arc;

const DEFAULT_FONT_SIZE: f64 = 16.0;
const DEFAULT_FONT_FAMILY: &str = "trebuchet ms,verdana,arial,sans-serif";
const DEFAULT_FILL: &str = "#333";
const DEFAULT_COLOR: &str = "#000";
// Fallback text is a bounded adapter, so pathological CSS magnitudes must not enter output or
// overflow relative-unit and line-height calculations.
const MAX_CSS_NUMERIC_VALUE: f64 = 1_000_000.0;
pub const MAX_SELECTOR_STYLESHEET_BYTES: usize = 2 * 1024 * 1024;
const MAX_SELECTOR_BYTES: usize = 1024 * 1024;
const MAX_SELECTOR_QUALIFIED_RULES: usize = 8192;
const MAX_SELECTOR_BRANCHES: usize = 16_384;
const MAX_SELECTOR_RULES: usize = 16_384;
const MAX_SELECTOR_COMPONENTS: usize = 65_536;
pub const MAX_SELECTOR_COMPONENTS_PER_BRANCH: usize = 64;
const MAX_SELECTOR_DECLARATIONS: usize = 32_768;
pub const MAX_SELECTOR_DECLARATIONS_PER_RULE: usize = 256;
pub const MAX_SELECTOR_POSTINGS: usize = 8192;
pub const MAX_UNIVERSAL_POSTINGS: usize = 4096;
// Matching work is byte-weighted so repeated class/attribute string scans cannot hide behind a
// small selector-component count. Keep enough headroom for normal multi-label Mermaid diagrams.
pub const MAX_SELECTOR_MATCH_WORK: usize = 16 * 1024 * 1024;
pub const MAX_SELECTOR_ANCESTRY_DEPTH: usize = crate::resources::MAX_RESVG_TREE_DEPTH;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Namespace {
    Svg,
    Xhtml,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceElement {
    namespace: Namespace,
    local_name: String,
    id: Option<String>,
    classes: Arc<HashSet<String>>,
    attributes: Arc<HashMap<String, Option<String>>>,
    inline: Vec<Declaration>,
    presentation: Vec<Declaration>,
    selector_weight: usize,
}

impl SourceElement {
    pub fn local_name(&self) -> &str {
        &self.local_name
    }
}

type SourcePath<'a> = [Cow<'a, SourceElement>];

#[derive(Clone, Debug, PartialEq, Eq)]
struct SourceAttribute {
    name: String,
    value: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Declaration {
    property: String,
    value: Arc<str>,
    important: bool,
    order: usize,
}

#[derive(Clone, Debug, PartialEq)]
struct ResolvedStyle {
    font_size: f64,
    font_family: Arc<str>,
    font_weight: Option<Arc<str>>,
    font_style: Option<Arc<str>>,
    white_space: HtmlWhiteSpace,
    right_to_left: bool,
    text_geometry: HtmlTextGeometry,
    line_box_floor: f64,
    baseline_shift_px: f64,
    decoration: TextDecorationLines,
    fill: Arc<str>,
    color: Option<Arc<str>>,
    background_color: Option<Arc<str>>,
    background_color_specified: bool,
    paint: Arc<[(String, Arc<str>)]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedFallbackTypography {
    pub font_size: f64,
    pub font_family: Arc<str>,
    pub font_weight: Option<Arc<str>>,
    pub font_style: Option<Arc<str>>,
    pub line_height: f64,
    pub(super) line_box_floor: f64,
    pub text_geometry: HtmlTextGeometry,
    pub(crate) baseline_shift_px: f64,
    pub(crate) right_to_left: bool,
    decoration: TextDecorationLines,
    pub fill: Arc<str>,
    pub label_background: Option<Arc<str>>,
}

#[derive(Clone, Debug)]
pub struct ResolvedForeignObject {
    pub typography: ResolvedFallbackTypography,
    pub(super) fragments: Vec<HtmlTextFragment>,
    pub paint: Arc<[(String, Arc<str>)]>,
    pub(super) has_text_geometry: bool,
}

impl ResolvedFallbackTypography {
    pub(crate) fn text_decoration(&self) -> Option<&'static str> {
        self.decoration.svg_value()
    }

    pub fn text_style(&self) -> TextStyle {
        TextStyle {
            font_family: Some(self.font_family.to_string()),
            font_size: self.font_size,
            font_weight: self.font_weight.as_deref().map(str::to_owned),
            font_style: self.font_style.as_deref().map(str::to_owned),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TextDecorationLines(u8);

impl TextDecorationLines {
    const UNDERLINE: Self = Self(1);
    const OVERLINE: Self = Self(2);
    const LINE_THROUGH: Self = Self(4);

    fn parse(value: &str) -> Option<Self> {
        let value = value.to_ascii_lowercase();
        if matches!(value.as_str(), "none" | "inherit" | "initial" | "unset") {
            return Some(Self::default());
        }
        let mut lines = Self::default();
        for keyword in value.split_ascii_whitespace() {
            let line = match keyword {
                "underline" => Self::UNDERLINE,
                "overline" => Self::OVERLINE,
                "line-through" => Self::LINE_THROUGH,
                _ => return None,
            };
            lines.0 |= line.0;
        }
        (lines.0 != 0).then_some(lines)
    }

    fn svg_value(self) -> Option<&'static str> {
        const VALUES: [Option<&str>; 8] = [
            None,
            Some("underline"),
            Some("overline"),
            Some("underline overline"),
            Some("line-through"),
            Some("underline line-through"),
            Some("overline line-through"),
            Some("underline overline line-through"),
        ];
        VALUES[usize::from(self.0)]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Specificity(u32, u32, u32);

#[derive(Clone, Debug)]
struct Compound {
    // A selector without an explicit type is namespace-neutral: `.label` can
    // match either the SVG source context or XHTML inside `foreignObject`.
    namespace: Option<Namespace>,
    local_name: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attributes: Vec<AttributeSelector>,
}

#[derive(Clone, Debug)]
struct AttributeSelector {
    name: String,
    matcher: AttributeMatcher,
}

#[derive(Clone, Debug)]
enum AttributeMatcher {
    Exists,
    Exact(String),
    ContainsToken(String),
    Suffix(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Combinator {
    Descendant,
    Child,
}

#[derive(Clone, Debug)]
struct Branch {
    compounds: Vec<Compound>,
    combinators: Vec<Combinator>,
    specificity: Specificity,
    component_count: usize,
    selector_weight: usize,
}

#[derive(Clone, Debug)]
struct Rule {
    // Conservative necessary conditions used only to reject uncertain projections.
    projection_only: bool,
    projection_uncertain: bool,
    branch: Branch,
    declarations: Arc<[Declaration]>,
    declaration_match_weight: usize,
    source_order: usize,
}

#[derive(Debug, Default)]
struct SelectorBudget {
    stylesheet_bytes: usize,
    selector_bytes: usize,
    qualified_rules: usize,
    branches: usize,
    rules: usize,
    components: usize,
    declarations: usize,
    postings: usize,
    match_work: usize,
    admission_exhausted: bool,
    postings_exhausted: bool,
    matching_exhausted: bool,
    projection_unbounded: bool,
}

type DynCheckpoint<'a> = &'a mut dyn FnMut() -> Result<(), ()>;
type DynSelectorLimit<'a> = &'a mut dyn FnMut(usize, usize) -> Result<(), ()>;

#[inline(always)]
fn with_dyn_cascade_hooks<T, E>(
    checkpoint: &mut impl FnMut() -> Result<(), E>,
    selector_limit: &mut impl FnMut(usize, usize) -> Result<(), E>,
    run: impl FnOnce(DynCheckpoint<'_>, DynSelectorLimit<'_>) -> Result<T, ()>,
) -> Result<T, E> {
    let error: std::cell::Cell<Option<E>> = std::cell::Cell::new(None);
    let mut dyn_checkpoint = || -> Result<(), ()> {
        match checkpoint() {
            Ok(()) => Ok(()),
            Err(err) => {
                error.set(Some(err));
                Err(())
            }
        }
    };
    let mut dyn_selector_limit = |actual: usize, limit: usize| -> Result<(), ()> {
        match selector_limit(actual, limit) {
            Ok(()) => Ok(()),
            Err(err) => {
                error.set(Some(err));
                Err(())
            }
        }
    };
    match run(&mut dyn_checkpoint, &mut dyn_selector_limit) {
        Ok(value) => Ok(value),
        Err(()) => Err(error
            .into_inner()
            .expect("cascade operation failed without error")),
    }
}

fn checked_charge(
    used: &mut usize,
    exhausted: &mut bool,
    additional: usize,
    maximum: usize,
    selector_limit: DynSelectorLimit<'_>,
) -> Result<bool, ()> {
    if *exhausted {
        return Ok(false);
    }
    let actual = used.checked_add(additional).unwrap_or(usize::MAX);
    if actual > maximum {
        *exhausted = true;
        selector_limit(actual, maximum)?;
        return Ok(false);
    }
    *used = actual;
    Ok(true)
}

impl SelectorBudget {
    fn reject_admission(
        &mut self,
        actual: usize,
        maximum: usize,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        self.admission_exhausted = true;
        selector_limit(actual, maximum)?;
        Ok(false)
    }

    fn charge_stylesheet_bytes(
        &mut self,
        additional: usize,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        checked_charge(
            &mut self.stylesheet_bytes,
            &mut self.admission_exhausted,
            additional,
            MAX_SELECTOR_STYLESHEET_BYTES,
            selector_limit,
        )
    }

    fn charge_selector_bytes(
        &mut self,
        additional: usize,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        checked_charge(
            &mut self.selector_bytes,
            &mut self.admission_exhausted,
            additional,
            MAX_SELECTOR_BYTES,
            selector_limit,
        )
    }

    fn charge_qualified_rule(&mut self, selector_limit: DynSelectorLimit<'_>) -> Result<bool, ()> {
        checked_charge(
            &mut self.qualified_rules,
            &mut self.admission_exhausted,
            1,
            MAX_SELECTOR_QUALIFIED_RULES,
            selector_limit,
        )
    }

    fn charge_branch(&mut self, selector_limit: DynSelectorLimit<'_>) -> Result<bool, ()> {
        checked_charge(
            &mut self.branches,
            &mut self.admission_exhausted,
            1,
            MAX_SELECTOR_BRANCHES,
            selector_limit,
        )
    }

    fn charge_rules(
        &mut self,
        additional: usize,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        checked_charge(
            &mut self.rules,
            &mut self.admission_exhausted,
            additional,
            MAX_SELECTOR_RULES,
            selector_limit,
        )
    }

    fn charge_components(
        &mut self,
        additional: usize,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        checked_charge(
            &mut self.components,
            &mut self.admission_exhausted,
            additional,
            MAX_SELECTOR_COMPONENTS,
            selector_limit,
        )
    }

    fn charge_declarations(
        &mut self,
        additional: usize,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        checked_charge(
            &mut self.declarations,
            &mut self.admission_exhausted,
            additional,
            MAX_SELECTOR_DECLARATIONS,
            selector_limit,
        )
    }

    fn charge_posting_group(
        &mut self,
        additional: usize,
        universal_additional: usize,
        current_universal: usize,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        if self.postings_exhausted {
            return Ok(false);
        }
        let actual = self.postings.saturating_add(additional);
        if actual > MAX_SELECTOR_POSTINGS {
            self.postings_exhausted = true;
            selector_limit(actual, MAX_SELECTOR_POSTINGS)?;
            return Ok(false);
        }
        let universal_actual = current_universal.saturating_add(universal_additional);
        if universal_actual > MAX_UNIVERSAL_POSTINGS {
            self.postings_exhausted = true;
            selector_limit(universal_actual, MAX_UNIVERSAL_POSTINGS)?;
            return Ok(false);
        }
        self.postings = actual;
        Ok(true)
    }

    fn charge_match_work(
        &mut self,
        additional: usize,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        checked_charge(
            &mut self.match_work,
            &mut self.matching_exhausted,
            additional,
            MAX_SELECTOR_MATCH_WORK,
            selector_limit,
        )
    }

    fn check_ancestry_depth(
        &mut self,
        actual: usize,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        if self.matching_exhausted {
            return Ok(false);
        }
        if actual > MAX_SELECTOR_ANCESTRY_DEPTH {
            self.matching_exhausted = true;
            selector_limit(actual, MAX_SELECTOR_ANCESTRY_DEPTH)?;
            return Ok(false);
        }
        Ok(true)
    }
}

#[derive(Debug)]
pub struct CascadeIndex {
    rules: Vec<Rule>,
    id_postings: HashMap<String, Vec<usize>>,
    class_postings: HashMap<String, Vec<usize>>,
    type_postings: HashMap<String, Vec<usize>>,
    attribute_postings: HashMap<String, Vec<usize>>,
    universal_postings: Vec<usize>,
    budget: SelectorBudget,
    candidates: Vec<usize>,
    matcher: MatchScratch,
}

impl CascadeIndex {
    fn with_postings(
        rules: Vec<Rule>,
        budget: SelectorBudget,
        checkpoint: DynCheckpoint<'_>,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<Self, ()> {
        let mut index = Self {
            rules,
            id_postings: HashMap::new(),
            class_postings: HashMap::new(),
            type_postings: HashMap::new(),
            attribute_postings: HashMap::new(),
            universal_postings: Vec::new(),
            budget,
            candidates: Vec::new(),
            matcher: MatchScratch::default(),
        };
        // Rules produced by one selector list share a source-order value. Admit each such
        // group atomically so a posting cap cannot retain only part of a CSS selector list.
        let mut retained_rules = 0usize;
        let mut group_start = 0usize;
        while group_start < index.rules.len() {
            let source_order = index.rules[group_start].source_order;
            let mut group_end = group_start + 1;
            while group_end < index.rules.len()
                && index.rules[group_end].source_order == source_order
            {
                group_end += 1;
            }
            checkpoint_loop(group_start, checkpoint)?;

            let universal_additional = (group_start..group_end)
                .filter(|rule_index| {
                    let target = index.rules[*rule_index]
                        .branch
                        .compounds
                        .last()
                        .expect("admitted selector branches have a rightmost compound");
                    target.id.is_none()
                        && target.classes.is_empty()
                        && target.attributes.is_empty()
                        && target.local_name.is_none()
                })
                .count();
            if !index.budget.charge_posting_group(
                group_end - group_start,
                universal_additional,
                index.universal_postings.len(),
                selector_limit,
            )? {
                break;
            }

            for rule_index in group_start..group_end {
                checkpoint_loop(rule_index, checkpoint)?;
                let target = index.rules[rule_index]
                    .branch
                    .compounds
                    .last()
                    .expect("admitted selector branches have a rightmost compound");
                if let Some(id) = &target.id {
                    index
                        .id_postings
                        .entry(id.clone())
                        .or_default()
                        .push(rule_index);
                } else if let Some(class) = target.classes.first() {
                    index
                        .class_postings
                        .entry(class.clone())
                        .or_default()
                        .push(rule_index);
                } else if let Some(attribute) = target.attributes.first() {
                    index
                        .attribute_postings
                        .entry(attribute.name.clone())
                        .or_default()
                        .push(rule_index);
                } else if let Some(local_name) = &target.local_name {
                    index
                        .type_postings
                        .entry(local_name.clone())
                        .or_default()
                        .push(rule_index);
                } else {
                    // A universal rightmost selector cannot be narrowed by source-element
                    // postings, so keep it in the bounded universal bucket.
                    index.universal_postings.push(rule_index);
                }
            }
            retained_rules = group_end;
            group_start = group_end;
        }
        index.rules.truncate(retained_rules);
        checkpoint()?;
        Ok(index)
    }

    fn collect_candidate_rule_indices(&mut self, element: &SourceElement) {
        if self.budget.matching_exhausted {
            return;
        }
        // Each branch is assigned exactly one primary rightmost posting when
        // indexed, so these buckets are disjoint and need no per-label
        // de-duplication. Candidate order is irrelevant because the cascade
        // compares the retained source-order tuple.
        let candidates = &mut self.candidates;
        candidates.extend(&self.universal_postings);
        if let Some(id) = &element.id
            && let Some(postings) = self.id_postings.get(id)
        {
            candidates.extend(postings);
        }
        for class in element.classes.iter() {
            if let Some(postings) = self.class_postings.get(class) {
                candidates.extend(postings);
            }
        }
        if let Some(postings) = self
            .type_postings
            .get(&element.local_name.to_ascii_lowercase())
        {
            candidates.extend(postings);
        }
        for attribute_name in element.attributes.keys() {
            if let Some(postings) = self.attribute_postings.get(attribute_name) {
                candidates.extend(postings);
            }
        }
    }

    #[inline(always)]
    pub fn new<E>(
        svg: &str,
        checkpoint: &mut impl FnMut() -> Result<(), E>,
        selector_limit: &mut impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<Self, E> {
        with_dyn_cascade_hooks(checkpoint, selector_limit, |checkpoint, selector_limit| {
            Self::new_dyn(svg, checkpoint, selector_limit)
        })
    }

    #[inline(never)]
    fn new_dyn(
        svg: &str,
        checkpoint: DynCheckpoint<'_>,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<Self, ()> {
        let mut scanner = SvgTagScanner::new(svg);
        let mut style_index = 0usize;
        Self::from_stylesheets(
            |checkpoint| {
                while let Some(tag) = scanner.next_with_checkpoints_dyn(checkpoint)? {
                    checkpoint_loop(style_index, checkpoint)?;
                    style_index = style_index.saturating_add(1);
                    if start_tag_name(tag.raw()) != Some("style") || tag.is_self_closing() {
                        continue;
                    }
                    while let Some(candidate) = scanner.next_with_checkpoints_dyn(checkpoint)? {
                        if end_tag_name(candidate.raw()) == Some("style") {
                            return Ok(Some(&svg[tag.end()..candidate.start()]));
                        }
                    }
                    break;
                }
                Ok(None)
            },
            checkpoint,
            selector_limit,
        )
    }

    #[cfg(feature = "svg-fallback")]
    pub(crate) fn from_style_ranges<E>(
        svg: &str,
        style_ranges: &[Range<usize>],
        checkpoint: &mut impl FnMut() -> Result<(), E>,
        selector_limit: &mut impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<Self, E> {
        let mut ranges = style_ranges.iter();
        with_dyn_cascade_hooks(checkpoint, selector_limit, |checkpoint, selector_limit| {
            Self::from_stylesheets(
                |checkpoint| {
                    checkpoint()?;
                    Ok(ranges.next().map(|range| &svg[range.clone()]))
                },
                checkpoint,
                selector_limit,
            )
        })
    }

    fn from_stylesheets<'a>(
        mut next: impl FnMut(DynCheckpoint<'_>) -> Result<Option<&'a str>, ()>,
        checkpoint: DynCheckpoint<'_>,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<Self, ()> {
        let mut rules = Vec::new();
        let mut source_order = 0usize;
        let mut budget = SelectorBudget::default();
        while let Some(css) = next(checkpoint)? {
            if !budget.charge_stylesheet_bytes(css.len(), selector_limit)? {
                break;
            }
            let Some(logical_css) = decode_xml_style_text_with_checkpoints_dyn(css, checkpoint)?
            else {
                continue;
            };
            if !parse_stylesheet(
                &logical_css,
                &mut rules,
                &mut source_order,
                &mut budget,
                checkpoint,
                selector_limit,
            )? {
                break;
            }
        }
        checkpoint()?;
        Self::with_postings(rules, budget, checkpoint, selector_limit)
    }

    #[inline(always)]
    pub fn source_element<E>(
        tag: &str,
        namespace: Namespace,
        checkpoint: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<SourceElement, E> {
        with_dyn_checkpoint(checkpoint, |checkpoint| {
            Self::source_element_dyn(tag, namespace, checkpoint)
        })
    }

    #[inline(never)]
    fn source_element_dyn(
        tag: &str,
        namespace: Namespace,
        checkpoint: DynCheckpoint<'_>,
    ) -> Result<SourceElement, ()> {
        let source_name = start_tag_name(tag).unwrap_or("div");
        let local_name = if namespace == Namespace::Xhtml {
            source_name.to_ascii_lowercase()
        } else {
            source_name.to_string()
        };
        let attributes = parse_tag_attributes(tag, checkpoint)?;
        let id = attribute_value(&attributes, "id").map(str::to_owned);
        let classes = attribute_value(&attributes, "class")
            .map(|value| value.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default();
        let inline = parse_declarations(
            attribute_value(&attributes, "style").unwrap_or_default(),
            checkpoint,
        )?;
        let mut presentation = Vec::new();
        for property in [
            "font-size",
            "font-family",
            "font-weight",
            "font-style",
            "white-space",
            "direction",
            "line-height",
            "fill",
            "color",
            "background-color",
            "opacity",
            "display",
            "visibility",
            "clip-path",
            "mask",
            "filter",
            "overflow",
            "transform",
            "transform-origin",
        ] {
            let attribute = if namespace == Namespace::Xhtml && property == "direction" {
                "dir"
            } else {
                property
            };
            if let Some(value) = attribute_value(&attributes, attribute) {
                presentation.push(Declaration {
                    property: property.to_string(),
                    value: value.into(),
                    important: false,
                    order: 0,
                });
            }
        }
        let attributes = attributes
            .into_iter()
            .map(|attribute| (attribute.name, attribute.value))
            .collect::<HashMap<_, _>>();
        let selector_weight =
            source_selector_weight(&local_name, id.as_deref(), &classes, &attributes);
        checkpoint()?;
        Ok(SourceElement {
            namespace,
            local_name,
            id,
            classes: Arc::new(classes),
            attributes: Arc::new(attributes),
            inline,
            presentation,
            selector_weight,
        })
    }

    fn candidate_rules_for_path(
        &mut self,
        path: &SourcePath<'_>,
        checkpoint: DynCheckpoint<'_>,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<(), ()> {
        self.candidates.clear();
        let element = path.last().expect("source path is non-empty");
        let may_collect_candidates = self
            .budget
            .check_ancestry_depth(path.len(), selector_limit)?
            && self
                .budget
                .charge_match_work(element.selector_weight, selector_limit)?;
        if may_collect_candidates {
            self.collect_candidate_rule_indices(element);
        }
        let path_source_weight = path
            .iter()
            .try_fold(0usize, |total, element| {
                total.checked_add(element.selector_weight)
            })
            .unwrap_or(usize::MAX);
        let match_work = self.candidates.iter().fold(0usize, |total, rule_index| {
            let rule = &self.rules[*rule_index];
            let branch_work = rule
                .branch
                .selector_weight
                .checked_mul(path.len())
                .and_then(|work| {
                    rule.branch
                        .component_count
                        .checked_mul(path_source_weight)
                        .and_then(|source_work| work.checked_add(source_work))
                })
                .and_then(|work| work.checked_add(rule.declaration_match_weight))
                .unwrap_or(usize::MAX);
            total.saturating_add(branch_work)
        });
        if !self.budget.charge_match_work(match_work, selector_limit)? {
            self.candidates.clear();
            return Ok(());
        }
        // Attribute lookup hashes names. Only value predicates scan values; unrelated style,
        // geometry, and metadata payloads must not be charged for every branch. Charge the
        // general traversal first, then bound and checkpoint each additional value lookup.
        let mut iteration = 0usize;
        for rule_index in &self.candidates {
            for selector in self.rules[*rule_index]
                .branch
                .compounds
                .iter()
                .flat_map(|compound| &compound.attributes)
                .filter(|selector| !matches!(selector.matcher, AttributeMatcher::Exists))
            {
                for element in path {
                    checkpoint_loop(iteration, checkpoint)?;
                    iteration = iteration.saturating_add(1);
                    let value_bytes = element
                        .attributes
                        .get(&selector.name)
                        .and_then(Option::as_deref)
                        .map_or(0, str::len);
                    if !self.budget.charge_match_work(value_bytes, selector_limit)? {
                        self.candidates.clear();
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    /// Reject projection when new SVG-only selectors can change the generated terminals.
    /// This reuses the bounded source matcher; it does not interpret additional CSS properties.
    /// The writer's HTML glyph filter cannot stand in for unprojected effects on its
    /// original HTML ancestors, or for a stylesheet overriding the paragraph itself.
    #[inline(always)]
    pub fn permits_html_text_filter<E>(
        &mut self,
        ancestors: &[SourceElement],
        foreign_object: &str,
        inner: &str,
        checkpoint: &mut impl FnMut() -> Result<(), E>,
        selector_limit: &mut impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<bool, E> {
        with_dyn_cascade_hooks(checkpoint, selector_limit, |checkpoint, selector_limit| {
            self.permits_html_text_filter_dyn(
                ancestors,
                foreign_object,
                inner,
                checkpoint,
                selector_limit,
            )
        })
    }

    #[inline(never)]
    fn permits_html_text_filter_dyn(
        &mut self,
        ancestors: &[SourceElement],
        foreign_object: &str,
        inner: &str,
        checkpoint: DynCheckpoint<'_>,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        let mut path: Vec<_> = ancestors.iter().map(Cow::Borrowed).collect();
        let mut scanner = SvgTagScanner::new(inner);
        let mut first = Some(foreign_object);
        loop {
            let (raw, namespace) = if let Some(tag) = first.take() {
                (tag, Namespace::Svg)
            } else if let Some(tag) = scanner.next_with_checkpoints_dyn(checkpoint)? {
                (tag.raw(), Namespace::Xhtml)
            } else {
                break;
            };
            if end_tag_name(raw).is_some() {
                path.pop();
                continue;
            }
            if start_tag_name(raw).is_none() {
                continue;
            }
            let element = Self::source_element_dyn(raw, namespace, checkpoint)?;
            if namespace == Namespace::Svg
                && (element
                    .attributes
                    .get("style")
                    .and_then(Option::as_deref)
                    .is_some_and(|style| style.trim() != "overflow: visible;")
                    || ["filter", "transform", "opacity", "x", "y"]
                        .iter()
                        .any(|name| element.attributes.contains_key(*name)))
            {
                return Ok(false);
            }
            path.push(Cow::Owned(element));
            self.candidate_rules_for_path(&path, checkpoint, selector_limit)?;
            for &index in &self.candidates {
                let rule = &self.rules[index];
                if self
                    .matcher
                    .matches_branch(&rule.branch, &path, checkpoint)?
                    && (rule.projection_only
                        || rule.projection_uncertain
                        || rule.declarations.iter().any(|declaration| {
                            match declaration.property.as_str() {
                                "color" | "fill" | "font-family" | "font-size" | "font-weight"
                                | "font-style" | "text-anchor" | "text-align" | "line-height" => {
                                    false
                                }
                                "background" | "background-color" => declaration.important,
                                "margin" => {
                                    declaration.value.as_ref() != "0" || declaration.important
                                }
                                _ => true,
                            }
                        }))
                {
                    return Ok(false);
                }
            }
            if self.budget.matching_exhausted {
                return Ok(false);
            }
            if raw.trim_end().ends_with("/>") {
                path.pop();
            }
        }
        Ok(true)
    }

    // An unparsed declaration or conservative selector guard may also affect the original HTML
    // through inheritance. Check that source path before projecting any filtered fallback.
    #[inline(always)]
    pub fn permits_source_projection<E>(
        &mut self,
        ancestors: &[SourceElement],
        foreign_object: &str,
        inner: &str,
        checkpoint: &mut impl FnMut() -> Result<(), E>,
        selector_limit: &mut impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<bool, E> {
        with_dyn_cascade_hooks(checkpoint, selector_limit, |checkpoint, selector_limit| {
            self.permits_source_projection_dyn(
                ancestors,
                foreign_object,
                inner,
                checkpoint,
                selector_limit,
            )
        })
    }

    #[inline(never)]
    fn permits_source_projection_dyn(
        &mut self,
        ancestors: &[SourceElement],
        foreign_object: &str,
        inner: &str,
        checkpoint: DynCheckpoint<'_>,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        let mut path = Vec::new();
        for element in ancestors {
            path.push(Cow::Borrowed(element));
            if !self.source_projection_path_is_bounded(&path, checkpoint, selector_limit)? {
                return Ok(false);
            }
        }
        path.push(Cow::Owned(Self::source_element_dyn(
            foreign_object,
            Namespace::Svg,
            checkpoint,
        )?));
        if !self.source_projection_path_is_bounded(&path, checkpoint, selector_limit)? {
            return Ok(false);
        }
        let base_depth = path.len();
        let mut scanner = SvgTagScanner::new(inner);
        while let Some(tag) = scanner.next_with_checkpoints_dyn(checkpoint)? {
            if let Some(name) = end_tag_name(tag.raw()) {
                if path.len() > base_depth
                    && path
                        .last()
                        .is_some_and(|element| element.local_name.eq_ignore_ascii_case(name))
                {
                    path.pop();
                }
            } else if start_tag_name(tag.raw()).is_some() {
                path.push(Cow::Owned(Self::source_element_dyn(
                    tag.raw(),
                    Namespace::Xhtml,
                    checkpoint,
                )?));
                if !self.source_projection_path_is_bounded(&path, checkpoint, selector_limit)? {
                    return Ok(false);
                }
                if tag.is_self_closing()
                    || is_void_html_element(&path.last().expect("element was pushed").local_name)
                {
                    path.pop();
                }
            }
        }
        Ok(true)
    }

    fn source_projection_path_is_bounded(
        &mut self,
        path: &SourcePath<'_>,
        checkpoint: DynCheckpoint<'_>,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        self.candidate_rules_for_path(path, checkpoint, selector_limit)?;
        for &index in &self.candidates {
            let rule = &self.rules[index];
            if (rule.projection_only || rule.projection_uncertain)
                && self
                    .matcher
                    .matches_branch(&rule.branch, path, checkpoint)?
            {
                return Ok(false);
            }
        }
        Ok(!self.budget.matching_exhausted)
    }

    #[inline(always)]
    pub fn permits_in_place_fallback<E>(
        &mut self,
        ancestors: &[SourceElement],
        fragment: &str,
        checkpoint: &mut impl FnMut() -> Result<(), E>,
        selector_limit: &mut impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<bool, E> {
        with_dyn_cascade_hooks(checkpoint, selector_limit, |checkpoint, selector_limit| {
            self.permits_in_place_fallback_dyn(ancestors, fragment, checkpoint, selector_limit)
        })
    }

    #[inline(never)]
    fn permits_in_place_fallback_dyn(
        &mut self,
        ancestors: &[SourceElement],
        fragment: &str,
        checkpoint: DynCheckpoint<'_>,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        if self.budget.projection_unbounded
            || self.budget.admission_exhausted
            || self.budget.postings_exhausted
        {
            return Ok(false);
        }
        let mut path: Vec<_> = ancestors.iter().map(Cow::Borrowed).collect();
        let mut scanner = SvgTagScanner::new(fragment);
        while let Some(tag) = scanner.next_with_checkpoints_dyn(checkpoint)? {
            if end_tag_name(tag.raw()).is_some() {
                path.pop();
                continue;
            }
            if start_tag_name(tag.raw()).is_none() {
                continue;
            }
            path.push(Cow::Owned(Self::source_element_dyn(
                tag.raw(),
                Namespace::Svg,
                checkpoint,
            )?));
            self.candidate_rules_for_path(&path, checkpoint, selector_limit)?;
            if self.budget.matching_exhausted {
                return Ok(false);
            }
            for &index in &self.candidates {
                let rule = &self.rules[index];
                if self
                    .matcher
                    .matches_branch(&rule.branch, &path, checkpoint)?
                    && (rule.projection_only
                        || rule.projection_uncertain
                        || rule.declarations.iter().any(|declaration| {
                            // Only explicitly emitted paint/typography overrides are isolated.
                            // Parent rules and important declarations remain outside this projection.
                            let element = path.last().expect("projected element");
                            if element.local_name == "text" {
                                !projection_overrides(declaration)
                            } else if element.local_name == "tspan" {
                                !derived_inline_overrides(element, declaration)
                            } else if element.local_name == "svg"
                                && matches!(
                                    declaration.property.as_str(),
                                    "font-family" | "font-size"
                                )
                                && element.inline.iter().any(|inline| {
                                    inline.property == declaration.property && !inline.important
                                })
                            {
                                // The generated viewport resets these inherited properties;
                                // emitted text also carries absolute, resolved typography.
                                declaration.important
                            } else if element.local_name == "rect"
                                && element
                                    .inline
                                    .iter()
                                    .any(|d| d.property == "opacity" && d.value.as_ref() == "1")
                                && element
                                    .inline
                                    .iter()
                                    .any(|d| d.property == "stroke" && d.value.as_ref() == "none")
                                && element.inline.iter().any(|d| d.property == "fill")
                            {
                                declaration.important
                                    || !matches!(
                                        declaration.property.as_str(),
                                        "fill" | "stroke" | "opacity" | "background-color"
                                    )
                            } else {
                                true
                            }
                        }))
                {
                    return Ok(false);
                }
            }
            if tag.is_self_closing() {
                path.pop();
            }
        }
        Ok(true)
    }

    #[inline(always)]
    pub fn inline_text_css_residual<E>(
        &mut self,
        ancestors: &[SourceElement],
        fragment: &str,
        checkpoint: &mut impl FnMut() -> Result<(), E>,
        selector_limit: &mut impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<bool, E> {
        with_dyn_cascade_hooks(checkpoint, selector_limit, |checkpoint, selector_limit| {
            self.inline_text_css_residual_dyn(ancestors, fragment, checkpoint, selector_limit)
        })
    }

    #[inline(never)]
    fn inline_text_css_residual_dyn(
        &mut self,
        ancestors: &[SourceElement],
        fragment: &str,
        checkpoint: DynCheckpoint<'_>,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<bool, ()> {
        if self.budget.projection_unbounded
            || self.budget.admission_exhausted
            || self.budget.postings_exhausted
        {
            return Ok(true);
        }
        let mut path: Vec<_> = ancestors.iter().map(Cow::Borrowed).collect();
        let mut scanner = SvgTagScanner::new(fragment);
        while let Some(tag) = scanner.next_with_checkpoints_dyn(checkpoint)? {
            if end_tag_name(tag.raw()).is_some() {
                path.pop();
                continue;
            }
            let Some(name) = start_tag_name(tag.raw()) else {
                continue;
            };
            path.push(Cow::Owned(Self::source_element_dyn(
                tag.raw(),
                Namespace::Svg,
                checkpoint,
            )?));
            if name == "tspan" {
                self.candidate_rules_for_path(&path, checkpoint, selector_limit)?;
                if self.budget.matching_exhausted {
                    return Ok(true);
                }
                for &index in &self.candidates {
                    let rule = &self.rules[index];
                    if self
                        .matcher
                        .matches_branch(&rule.branch, &path, checkpoint)?
                        && (rule.projection_only
                            || rule.projection_uncertain
                            || rule.declarations.iter().any(|declaration| {
                                declaration.important
                                    || !path.last().is_some_and(|element| {
                                        derived_inline_overrides(element, declaration)
                                    })
                            }))
                    {
                        return Ok(true);
                    }
                }
            }
            if tag.is_self_closing() {
                path.pop();
            }
        }
        Ok(false)
    }

    fn resolve_path(
        &mut self,
        path: &SourcePath<'_>,
        inherited: Option<&ResolvedStyle>,
        root_font_size: f64,
        checkpoint: DynCheckpoint<'_>,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<ResolvedStyle, ()> {
        let element = path.last().expect("source path is non-empty");
        let parent = inherited.cloned().unwrap_or_else(default_style);
        let mut specified = HashMap::new();
        self.candidate_rules_for_path(path, checkpoint, selector_limit)?;
        for (candidate_index, &rule_index) in self.candidates.iter().enumerate() {
            checkpoint_loop(candidate_index, checkpoint)?;
            let rule = &self.rules[rule_index];
            if rule.projection_only
                || !self
                    .matcher
                    .matches_branch(&rule.branch, path, checkpoint)?
            {
                continue;
            }
            for declaration in rule.declarations.iter() {
                select_specified(
                    &mut specified,
                    declaration,
                    Priority {
                        important: declaration.important,
                        inline: false,
                        specificity: rule.branch.specificity,
                        source_order: (rule.source_order.saturating_add(1), declaration.order),
                    },
                    false,
                );
            }
        }
        for declaration in &element.presentation {
            select_specified(
                &mut specified,
                declaration,
                Priority {
                    important: false,
                    inline: false,
                    specificity: Specificity::default(),
                    source_order: (0, declaration.order),
                },
                true,
            );
        }
        for declaration in &element.inline {
            select_specified(
                &mut specified,
                declaration,
                Priority {
                    important: declaration.important,
                    inline: true,
                    specificity: Specificity(1, 0, 0),
                    source_order: (usize::MAX, declaration.order),
                },
                false,
            );
        }

        let default_font = |property| {
            (element.namespace == Namespace::Xhtml)
                .then(|| xhtml_font_default(&element.local_name, property))
                .flatten()
        };
        let font_size_value = specified
            .get("font-size")
            .map(|value| value.value.as_ref())
            .or_else(|| default_font("font-size"));
        let font_size = resolve_font_size(
            font_size_value,
            parent.font_size,
            root_font_size,
            specified
                .get("font-size")
                .is_some_and(|value| value.presentation),
        )
        .unwrap_or(parent.font_size);
        let mut font_family = resolve_inherited_text_value(
            specified.get("font-family").map(|value| &value.value),
            &parent.font_family,
            DEFAULT_FONT_FAMILY,
        );
        let mut font_weight = resolve_optional_text_value(
            specified.get("font-weight").map(|value| &value.value),
            parent.font_weight.as_ref(),
        );
        let mut font_style = resolve_optional_text_value(
            specified.get("font-style").map(|value| &value.value),
            parent.font_style.as_ref(),
        );
        if !specified.contains_key("font-family")
            && let Some(value) = default_font("font-family")
        {
            font_family = value.into();
        }
        if !specified.contains_key("font-weight")
            && let Some(value) = default_font("font-weight")
        {
            font_weight = Some(value.into());
        }
        if !specified.contains_key("font-style")
            && let Some(value) = default_font("font-style")
        {
            font_style = Some(value.into());
        }
        // The fallback flattens source ancestry into SVG text runs. Resolve relative weights
        // before that ancestry disappears, including authored values on SVG ancestors.
        if let Some(value) = font_weight.as_deref()
            && (value.eq_ignore_ascii_case("bolder") || value.eq_ignore_ascii_case("lighter"))
        {
            let inherited = parent
                .font_weight
                .as_deref()
                .and_then(|value| resolve_css_font_weight(value, 400))
                .unwrap_or(400);
            font_weight =
                resolve_css_font_weight(value, inherited).map(|weight| weight.to_string().into());
        }
        let mut text_geometry = HtmlTextGeometryDeclarations::default();
        for property in HtmlTextProperty::ALL {
            if let Some(value) = specified.get(property.name()) {
                text_geometry.set(property, &value.value);
            }
        }
        let text_geometry = text_geometry.resolve(parent.text_geometry, font_size, root_font_size);
        let (baseline_shift_px, decoration) = if element.namespace == Namespace::Xhtml {
            let shift = xhtml_baseline_shift(
                &element.local_name,
                specified
                    .get("vertical-align")
                    .map(|value| value.value.as_ref()),
                parent.font_size,
            );
            let local_decoration = specified
                .get("text-decoration")
                .and_then(|value| TextDecorationLines::parse(&value.value))
                .unwrap_or_else(|| xhtml_text_decoration(element));
            // An inline ancestor's decoration also paints its descendant text.
            (
                parent.baseline_shift_px + shift,
                TextDecorationLines(parent.decoration.0 | local_decoration.0),
            )
        } else {
            (parent.baseline_shift_px, parent.decoration)
        };
        let white_space = resolve_white_space(
            specified
                .get("white-space")
                .map(|value| value.value.as_ref()),
            parent.white_space,
        );
        let right_to_left = specified
            .get("direction")
            .map_or(parent.right_to_left, |entry| {
                let value = entry.value.trim_ascii();
                if value.eq_ignore_ascii_case("rtl") {
                    true
                } else if value.eq_ignore_ascii_case("ltr") || value.eq_ignore_ascii_case("initial")
                {
                    false
                } else {
                    parent.right_to_left
                }
            });
        let fill = resolve_inherited_text_value(
            specified.get("fill").map(|value| &value.value),
            &parent.fill,
            DEFAULT_FILL,
        );
        let color = resolve_optional_color(
            specified.get("color").map(|value| &value.value),
            parent.color.as_ref(),
        );
        let mut background_color = resolve_background(
            specified.get("background-color").map(|value| &value.value),
            parent.background_color.as_ref(),
        );
        if background_color
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case("currentcolor"))
        {
            background_color = Some(color.clone().unwrap_or_else(|| DEFAULT_COLOR.into()));
        }
        let background_color_specified = specified.contains_key("background-color");
        checkpoint()?;
        Ok(ResolvedStyle {
            font_size,
            font_family,
            font_weight,
            font_style,
            white_space,
            right_to_left,
            text_geometry,
            line_box_floor: if element.namespace == Namespace::Xhtml
                && is_label_line_container(&element.local_name)
            {
                text_geometry.line_height.pixels(font_size)
            } else {
                parent.line_box_floor
            },
            baseline_shift_px,
            decoration,
            fill,
            color,
            background_color,
            background_color_specified,
            paint: PAINT_PROPERTIES
                .iter()
                .filter_map(|property| {
                    specified
                        .get(*property)
                        .map(|value| ((*property).to_string(), value.value.clone()))
                })
                .collect::<Vec<_>>()
                .into(),
        })
    }

    #[inline(always)]
    pub fn resolve_foreign_object<E>(
        &mut self,
        svg_ancestors: &[SourceElement],
        foreign_object_tag: &str,
        html: &str,
        checkpoint: &mut impl FnMut() -> Result<(), E>,
        selector_limit: &mut impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<ResolvedForeignObject, E> {
        with_dyn_cascade_hooks(checkpoint, selector_limit, |checkpoint, selector_limit| {
            self.resolve_foreign_object_dyn(
                svg_ancestors,
                foreign_object_tag,
                html,
                checkpoint,
                selector_limit,
            )
        })
    }

    #[inline(never)]
    fn resolve_foreign_object_dyn(
        &mut self,
        svg_ancestors: &[SourceElement],
        foreign_object_tag: &str,
        html: &str,
        checkpoint: DynCheckpoint<'_>,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<ResolvedForeignObject, ()> {
        let next_depth = svg_ancestors.len().saturating_add(1);
        let mut path = Vec::new();
        if self
            .budget
            .check_ancestry_depth(next_depth, selector_limit)?
        {
            path.extend(svg_ancestors.iter().map(Cow::Borrowed));
            path.push(Cow::Owned(Self::source_element_dyn(
                foreign_object_tag,
                Namespace::Svg,
                checkpoint,
            )?));
        }
        let base_depth = path.len();
        let mut computed_styles = Vec::with_capacity(base_depth);
        let mut root_font_size = DEFAULT_FONT_SIZE;
        // Resolve each source node once. Text leaves and background ownership share this
        // cache rather than charging selector work for the same ancestry repeatedly.
        for index in 0..base_depth {
            checkpoint_loop(index, checkpoint)?;
            let style = self.resolve_path(
                &path[..=index],
                computed_styles.last(),
                root_font_size,
                checkpoint,
                selector_limit,
            )?;
            if index == 0 {
                root_font_size = style.font_size;
            }
            computed_styles.push(style);
            if self.budget.matching_exhausted {
                break;
            }
        }
        self.resolve_html_content(
            html,
            path,
            computed_styles,
            root_font_size,
            checkpoint,
            selector_limit,
        )
    }

    #[inline(always)]
    pub(crate) fn resolve_label_for_layout<E>(
        html: &str,
        style: &TextStyle,
        text_geometry: HtmlTextGeometryDeclarations,
        white_space: HtmlWhiteSpace,
        checkpoint: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Option<ResolvedForeignObject>, E> {
        with_dyn_checkpoint(checkpoint, |checkpoint| {
            Self::resolve_label_for_layout_dyn(html, style, text_geometry, white_space, checkpoint)
        })
    }

    #[inline(never)]
    fn resolve_label_for_layout_dyn(
        html: &str,
        style: &TextStyle,
        text_geometry: HtmlTextGeometryDeclarations,
        white_space: HtmlWhiteSpace,
        checkpoint: DynCheckpoint<'_>,
    ) -> Result<Option<ResolvedForeignObject>, ()> {
        let mut limit_hit = false;
        let mut selector_limit = |_, _| {
            limit_hit = true;
            Ok(())
        };
        let mut cascade = Self::new_dyn("", checkpoint, &mut selector_limit)?;
        let mut base = default_style();
        base.font_size = style.font_size;
        if let Some(font_family) = &style.font_family {
            base.font_family = font_family.as_str().into();
        }
        base.font_weight = style.font_weight.as_deref().map(Arc::from);
        base.font_style = style.font_style.as_deref().map(Arc::from);
        base.text_geometry =
            text_geometry.resolve(base.text_geometry, base.font_size, DEFAULT_FONT_SIZE);
        base.white_space = white_space;
        // createText sets 1.5 on the outer div and installs authored styles on its span.
        // A nested paragraph or div establishes its own line-height strut.
        base.line_box_floor = style.font_size * 1.5;
        let root = Self::source_element_dyn("<span>", Namespace::Xhtml, checkpoint)?;
        let resolved = cascade.resolve_html_content(
            html,
            vec![Cow::Owned(root)],
            vec![base],
            DEFAULT_FONT_SIZE,
            checkpoint,
            &mut selector_limit,
        )?;
        Ok((!limit_hit).then_some(resolved))
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_html_content(
        &mut self,
        html: &str,
        mut path: Vec<Cow<'_, SourceElement>>,
        mut computed_styles: Vec<ResolvedStyle>,
        root_font_size: f64,
        checkpoint: DynCheckpoint<'_>,
        selector_limit: DynSelectorLimit<'_>,
    ) -> Result<ResolvedForeignObject, ()> {
        let base_depth = path.len();
        let mut node_path = (0..base_depth).collect::<Vec<_>>();
        let mut next_node_id = base_depth;
        let mut previous_text_node_path = None;
        let base_style = computed_styles
            .last()
            .cloned()
            .unwrap_or_else(default_style);
        let paint = base_style.paint.clone();
        let mut has_text_geometry = base_style.text_geometry != HtmlTextGeometry::default();
        let mut observed = TextTypographyObserver::default();
        let mut fragments = Vec::new();
        let mut lists: Vec<HtmlList> = Vec::new();
        let mut skipped_lists = 0usize;
        let close_to = |depth: usize,
                        path: &mut Vec<Cow<'_, SourceElement>>,
                        computed: &mut Vec<ResolvedStyle>,
                        nodes: &mut Vec<usize>| {
            let depth = base_depth.max(depth);
            path.truncate(depth);
            computed.truncate(depth);
            nodes.truncate(depth);
        };
        let mut cursor = 0usize;
        let mut iteration = 0usize;
        while let Some(relative) =
            find_pattern_with_checkpoints_dyn(&html[cursor..], "<", false, checkpoint)?
        {
            checkpoint_loop(iteration, checkpoint)?;
            iteration = iteration.saturating_add(1);
            let start = cursor + relative;
            let text = &html[cursor..start];
            if !text.is_empty() {
                let visible = html_text_is_visible(text);
                if visible
                    && skipped_lists == 0
                    && let Some(list) = lists.last_mut()
                {
                    list.flush_marker(&mut fragments);
                }
                fragments.push(HtmlTextFragment::Text {
                    text: text.to_string(),
                    typography: fallback_typography(
                        computed_styles
                            .last()
                            .cloned()
                            .unwrap_or_else(default_style),
                        None,
                    ),
                    boundary_white_space: text_fragment_boundary_white_space(
                        &mut previous_text_node_path,
                        &node_path,
                        if self.budget.matching_exhausted {
                            &[]
                        } else {
                            &computed_styles
                        },
                    ),
                    white_space: if self.budget.matching_exhausted {
                        HtmlWhiteSpace::default()
                    } else {
                        computed_styles
                            .last()
                            .map(|style| style.white_space)
                            .unwrap_or_default()
                    },
                });
                if visible && !self.budget.matching_exhausted {
                    observed.observe(&path, &computed_styles);
                }
            }
            cursor = start;
            let Some(end) = find_tag_end_with_checkpoints_dyn(html, start, checkpoint)? else {
                break;
            };
            let end = end + 1;
            let tag = &html[start..end];
            if tag.starts_with("<!--") || tag.starts_with("<!") || tag.starts_with("<?") {
                cursor = end;
                continue;
            }
            if let Some(name) = end_tag_name(tag) {
                if name.eq_ignore_ascii_case("br") {
                    if skipped_lists == 0
                        && let Some(list) = lists.last_mut()
                    {
                        list.flush_marker(&mut fragments);
                    }
                    fragments.push(terminal_line_break(computed_styles.last()));
                    previous_text_node_path = None;
                } else if is_label_line_container(name)
                    || name.eq_ignore_ascii_case("li")
                    || list_kind(name).is_some()
                {
                    fragments.push(HtmlTextFragment::BlockBoundary);
                    previous_text_node_path = None;
                }
                if let Some(ordered) = list_kind(name) {
                    if skipped_lists > 0 {
                        skipped_lists -= 1;
                    } else if let Some(index) =
                        lists.iter().rposition(|list| list.ordered == ordered)
                    {
                        close_to(
                            lists[index].depth.saturating_sub(1),
                            &mut path,
                            &mut computed_styles,
                            &mut node_path,
                        );
                        while lists.len() > index {
                            lists.pop().unwrap().finish(&mut fragments, checkpoint)?;
                        }
                    }
                } else if name.eq_ignore_ascii_case("li")
                    && skipped_lists == 0
                    && let Some(list) = lists.last_mut().filter(|list| list.in_item)
                {
                    list.close_item();
                    close_to(list.depth, &mut path, &mut computed_styles, &mut node_path);
                } else if !self.budget.matching_exhausted
                    && path.len() > base_depth
                    && path
                        .last()
                        .is_some_and(|element| element.local_name.eq_ignore_ascii_case(name))
                {
                    path.pop();
                    computed_styles.pop();
                    node_path.pop();
                }
                cursor = end;
                continue;
            }
            if let Some(name) = start_tag_name(tag) {
                let is_item = name.eq_ignore_ascii_case("li");
                let list_kind = list_kind(name);
                let self_closing = tag.trim_end().ends_with("/>");
                if is_item
                    && skipped_lists == 0
                    && let Some(list) = lists.last_mut().filter(|list| list.in_item)
                {
                    // HTML closes an open item before admitting its next sibling.
                    list.close_item();
                    close_to(list.depth, &mut path, &mut computed_styles, &mut node_path);
                }
                if name.eq_ignore_ascii_case("br") {
                    if skipped_lists == 0
                        && let Some(list) = lists.last_mut()
                    {
                        list.flush_marker(&mut fragments);
                    }
                    fragments.push(terminal_line_break(computed_styles.last()));
                    previous_text_node_path = None;
                } else if is_label_line_container(name) || is_item || list_kind.is_some() {
                    fragments.push(HtmlTextFragment::BlockBoundary);
                    previous_text_node_path = None;
                }
                let next_depth = path.len().saturating_add(1);
                if !self.budget.matching_exhausted
                    && self
                        .budget
                        .check_ancestry_depth(next_depth, selector_limit)?
                {
                    let element = Self::source_element_dyn(tag, Namespace::Xhtml, checkpoint)?;
                    if !is_void_html_element(&element.local_name) && !self_closing {
                        path.push(Cow::Owned(element));
                        node_path.push(next_node_id);
                        next_node_id = next_node_id.saturating_add(1);
                        let style = self.resolve_path(
                            &path,
                            computed_styles.last(),
                            root_font_size,
                            checkpoint,
                            selector_limit,
                        )?;
                        has_text_geometry |= style.text_geometry != HtmlTextGeometry::default();
                        computed_styles.push(style);
                    }
                }
                if let Some(ordered) = list_kind
                    && !self_closing
                {
                    if lists.len() == MAX_SELECTOR_ANCESTRY_DEPTH {
                        skipped_lists += 1;
                    } else {
                        if let Some(list) = lists.last_mut() {
                            list.flush_marker(&mut fragments);
                        }
                        lists.push(HtmlList::new(
                            ordered,
                            next_depth,
                            &parse_tag_attributes(tag, checkpoint)?,
                        ));
                    }
                } else if is_item
                    && skipped_lists == 0
                    && let Some(list) = lists.last_mut().filter(|list| {
                        self.budget.matching_exhausted || list.depth + 1 == next_depth
                    })
                {
                    let style = computed_styles
                        .last()
                        .cloned()
                        .unwrap_or_else(default_style);
                    list.start_item(&parse_tag_attributes(tag, checkpoint)?, style);
                    has_text_geometry = true;
                    if self_closing {
                        list.close_item();
                    }
                }
            }
            cursor = end;
        }
        let text = &html[cursor..];
        if !text.is_empty() {
            let visible = html_text_is_visible(text);
            if visible
                && skipped_lists == 0
                && let Some(list) = lists.last_mut()
            {
                list.flush_marker(&mut fragments);
            }
            fragments.push(HtmlTextFragment::Text {
                text: text.to_string(),
                typography: fallback_typography(
                    computed_styles
                        .last()
                        .cloned()
                        .unwrap_or_else(default_style),
                    None,
                ),
                boundary_white_space: text_fragment_boundary_white_space(
                    &mut previous_text_node_path,
                    &node_path,
                    if self.budget.matching_exhausted {
                        &[]
                    } else {
                        &computed_styles
                    },
                ),
                white_space: if self.budget.matching_exhausted {
                    HtmlWhiteSpace::default()
                } else {
                    computed_styles
                        .last()
                        .map(|style| style.white_space)
                        .unwrap_or_default()
                },
            });
            if visible && !self.budget.matching_exhausted {
                observed.observe(&path, &computed_styles);
            }
        }
        for list in lists {
            list.finish(&mut fragments, checkpoint)?;
        }
        if self.budget.matching_exhausted {
            // Best-effort callers still need every text leaf and explicit line break when
            // style matching is capped. Do not grow an unbounded source stack after the cap.
            for (index, fragment) in fragments.iter_mut().enumerate() {
                checkpoint_loop(index, checkpoint)?;
                if let HtmlTextFragment::Text {
                    white_space,
                    boundary_white_space,
                    typography,
                    ..
                } = fragment
                {
                    *white_space = HtmlWhiteSpace::default();
                    *typography = default_fallback_typography();
                    if let Some((_, boundary_white_space)) = boundary_white_space {
                        *boundary_white_space = HtmlWhiteSpace::default();
                    }
                }
            }
            checkpoint()?;
            return Ok(ResolvedForeignObject {
                typography: default_fallback_typography(),
                fragments,
                paint,
                has_text_geometry: false,
            });
        }
        let style = if observed.differing_styles {
            observed
                .common_styles
                .last()
                .cloned()
                .unwrap_or_else(default_style)
        } else {
            observed.first_style.unwrap_or(base_style)
        };
        let mut label_background = None;
        let mut background_color_specified = false;
        let mut label_background_marker = false;
        for (element, background_style) in observed
            .common_path
            .iter()
            .zip(&observed.common_styles)
            .skip(base_depth)
        {
            label_background_marker |= element.classes.contains("labelBkg");
            if background_style.background_color_specified {
                background_color_specified = true;
                match background_style.background_color.as_ref() {
                    Some(color)
                        if !merman_model::css_color::parse(color)
                            .is_some_and(|value| value.rgba.alpha == 0.0) =>
                    {
                        label_background = Some(color.clone());
                    }
                    // Transparent descendants paint no background; they do not erase
                    // an ancestor's background. This is not an inherited property.
                    Some(_) | None => {}
                }
            }
        }
        if label_background.is_none() && label_background_marker && !background_color_specified {
            label_background = Some("rgba(232, 232, 232, 0.5)".into());
        }
        checkpoint()?;
        Ok(ResolvedForeignObject {
            typography: fallback_typography(style, label_background),
            fragments,
            paint,
            has_text_geometry,
        })
    }
}

fn list_kind(name: &str) -> Option<bool> {
    if name.eq_ignore_ascii_case("ol") {
        Some(true)
    } else if name.eq_ignore_ascii_case("ul") {
        Some(false)
    } else {
        None
    }
}

struct HtmlList {
    depth: usize,
    ordered: bool,
    next_number: Option<i64>,
    step: i64,
    items: i64,
    in_item: bool,
    pending: Option<(HtmlTextFragment, Option<i64>)>,
    deferred: Vec<(usize, i64)>,
}

impl HtmlList {
    fn new(ordered: bool, depth: usize, attrs: &[SourceAttribute]) -> Self {
        let reversed = attrs.iter().any(|attr| attr.name == "reversed");
        Self {
            depth,
            ordered,
            next_number: Self::number_attribute(attrs, "start").or((!reversed).then_some(1)),
            step: if reversed { -1 } else { 1 },
            items: 0,
            in_item: false,
            pending: None,
            deferred: Vec::new(),
        }
    }

    fn start_item(&mut self, attrs: &[SourceAttribute], style: ResolvedStyle) {
        let mut deferred = None;
        let text = if !self.ordered {
            "•\u{a0}".to_owned()
        } else if let Some(number) = Self::number_attribute(attrs, "value").or(self.next_number) {
            self.next_number = Some(number.saturating_add(self.step));
            format!("{number}.\u{a0}")
        } else {
            // An implicit reversed start depends on the final number of sibling items.
            deferred = Some(self.items);
            String::new()
        };
        self.items = self.items.saturating_add(1);
        self.in_item = true;
        let white_space = style.white_space;
        self.pending = Some((
            HtmlTextFragment::Text {
                text,
                typography: fallback_typography(style, None),
                white_space,
                boundary_white_space: None,
            },
            deferred,
        ));
    }

    fn close_item(&mut self) {
        self.in_item = false;
        self.pending = None;
    }

    fn flush_marker(&mut self, fragments: &mut Vec<HtmlTextFragment>) {
        if let Some((marker, deferred)) = self.pending.take() {
            if let Some(index) = deferred {
                self.deferred.push((fragments.len(), index));
            }
            fragments.push(marker);
        }
    }

    fn finish(
        self,
        fragments: &mut [HtmlTextFragment],
        checkpoint: DynCheckpoint<'_>,
    ) -> Result<(), ()> {
        for (index, (slot, preceding_items)) in self.deferred.into_iter().enumerate() {
            checkpoint_loop(index, checkpoint)?;
            if let HtmlTextFragment::Text { text, .. } = &mut fragments[slot] {
                *text = format!("{}.\u{a0}", self.items - preceding_items);
            }
        }
        Ok(())
    }

    fn number_attribute(attrs: &[SourceAttribute], name: &str) -> Option<i64> {
        attribute_value(attrs, name)?.trim_ascii().parse().ok()
    }
}

fn is_label_line_container(name: &str) -> bool {
    name.eq_ignore_ascii_case("p") || name.eq_ignore_ascii_case("div")
}

fn xhtml_baseline_shift(name: &str, authored: Option<&str>, parent_font_size: f64) -> f64 {
    let alignment = authored.unwrap_or(match name {
        "sub" => "sub",
        "sup" => "super",
        _ => "baseline",
    });
    // Use the surrounding text size so nested inline boxes keep additive baseline shifts.
    if alignment.eq_ignore_ascii_case("sub") {
        -parent_font_size / 5.0
    } else if alignment.eq_ignore_ascii_case("super") {
        parent_font_size / 3.0
    } else {
        0.0
    }
}

fn xhtml_text_decoration(element: &SourceElement) -> TextDecorationLines {
    match element.local_name.as_str() {
        "s" | "del" | "strike" => TextDecorationLines::LINE_THROUGH,
        "u" => TextDecorationLines::UNDERLINE,
        "a" if element
            .attributes
            .get("href")
            .and_then(Option::as_deref)
            .is_some_and(is_xhtml_link_target) =>
        {
            TextDecorationLines::UNDERLINE
        }
        _ => TextDecorationLines::default(),
    }
}

fn is_xhtml_link_target(href: &str) -> bool {
    // This only selects a text decoration. The fallback never serializes the target.
    let first_segment = href
        .trim()
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    !href.chars().any(char::is_control)
        && first_segment.split_once(':').is_none_or(|(scheme, _)| {
            [
                "http", "https", "ftp", "ftps", "mailto", "tel", "callto", "sms", "cid", "xmpp",
                "matrix",
            ]
            .iter()
            .any(|&allowed| scheme.eq_ignore_ascii_case(allowed))
        })
}

fn terminal_line_break(style: Option<&ResolvedStyle>) -> HtmlTextFragment {
    HtmlTextFragment::HardBreak(style.map_or(0.0, |style| {
        style
            .line_box_floor
            .max(style.text_geometry.line_height.pixels(style.font_size))
    }))
}

fn parse_tag_attributes(
    tag: &str,
    checkpoint: DynCheckpoint<'_>,
) -> Result<Vec<SourceAttribute>, ()> {
    let mut attributes = Vec::new();
    let mut cursor = 1usize;
    let mut iteration = 0usize;

    // Skip the opening element name. `source_element` is called only for start
    // tags, so a compact XML/HTML attribute scan is enough here and avoids
    // conflating the current source context with generated fallback markup.
    while cursor < tag.len() {
        checkpoint_loop(iteration, checkpoint)?;
        iteration = iteration.saturating_add(1);
        let Some(character) = tag[cursor..].chars().next() else {
            break;
        };
        if character.is_whitespace() || character == '>' || character == '/' {
            break;
        }
        cursor += character.len_utf8();
    }

    while cursor < tag.len() {
        checkpoint_loop(iteration, checkpoint)?;
        iteration = iteration.saturating_add(1);
        let Some(character) = tag[cursor..].chars().next() else {
            break;
        };
        if character.is_whitespace() {
            cursor += character.len_utf8();
            continue;
        }
        if character == '>' || character == '/' {
            break;
        }

        let name_start = cursor;
        while cursor < tag.len() {
            checkpoint_loop(iteration, checkpoint)?;
            iteration = iteration.saturating_add(1);
            let Some(candidate) = tag[cursor..].chars().next() else {
                break;
            };
            if candidate.is_whitespace() || matches!(candidate, '=' | '>' | '/') {
                break;
            }
            cursor += candidate.len_utf8();
        }
        if cursor == name_start {
            cursor += character.len_utf8();
            continue;
        }
        let name = tag[name_start..cursor].to_ascii_lowercase();

        while cursor < tag.len() {
            checkpoint_loop(iteration, checkpoint)?;
            iteration = iteration.saturating_add(1);
            let Some(candidate) = tag[cursor..].chars().next() else {
                break;
            };
            if !candidate.is_whitespace() {
                break;
            }
            cursor += candidate.len_utf8();
        }

        let mut value = None;
        if tag[cursor..].starts_with('=') {
            cursor += 1;
            while cursor < tag.len() {
                checkpoint_loop(iteration, checkpoint)?;
                iteration = iteration.saturating_add(1);
                let Some(candidate) = tag[cursor..].chars().next() else {
                    break;
                };
                if !candidate.is_whitespace() {
                    break;
                }
                cursor += candidate.len_utf8();
            }
            if let Some(quote) = tag[cursor..]
                .chars()
                .next()
                .filter(|character| matches!(character, '\'' | '"'))
            {
                cursor += quote.len_utf8();
                let value_start = cursor;
                while cursor < tag.len() {
                    checkpoint_loop(iteration, checkpoint)?;
                    iteration = iteration.saturating_add(1);
                    let Some(candidate) = tag[cursor..].chars().next() else {
                        break;
                    };
                    if candidate == quote {
                        value = Some(tag[value_start..cursor].to_string());
                        cursor += candidate.len_utf8();
                        break;
                    }
                    cursor += candidate.len_utf8();
                }
            } else {
                let value_start = cursor;
                while cursor < tag.len() {
                    checkpoint_loop(iteration, checkpoint)?;
                    iteration = iteration.saturating_add(1);
                    let Some(candidate) = tag[cursor..].chars().next() else {
                        break;
                    };
                    if candidate.is_whitespace() || matches!(candidate, '>' | '/') {
                        break;
                    }
                    cursor += candidate.len_utf8();
                }
                if value_start < cursor {
                    value = Some(tag[value_start..cursor].to_string());
                }
            }
        }
        // Attribute values enter CSS and selector matching as logical XML values.
        // Decode exactly once here; generated fallback markup escapes them on output.
        checkpoint()?;
        let value = value.map(|raw| match quick_xml::escape::unescape(&raw) {
            Ok(std::borrow::Cow::Owned(decoded)) => decoded,
            _ => raw,
        });
        checkpoint()?;
        attributes.push(SourceAttribute { name, value });
    }

    checkpoint()?;
    Ok(attributes)
}

fn attribute_value<'a>(attributes: &'a [SourceAttribute], name: &str) -> Option<&'a str> {
    attributes
        .iter()
        .rev()
        .find(|attribute| attribute.name.eq_ignore_ascii_case(name))
        .and_then(|attribute| attribute.value.as_deref())
}

fn source_selector_weight(
    local_name: &str,
    id: Option<&str>,
    classes: &HashSet<String>,
    attributes: &HashMap<String, Option<String>>,
) -> usize {
    let mut weight = 1usize.saturating_add(local_name.len());
    if let Some(id) = id {
        weight = weight.saturating_add(1).saturating_add(id.len());
    }
    for class in classes {
        weight = weight.saturating_add(1).saturating_add(class.len());
    }
    for name in attributes.keys() {
        weight = weight.saturating_add(1).saturating_add(name.len());
    }
    weight
}

#[derive(Default)]
struct TextTypographyObserver<'a> {
    first_style: Option<ResolvedStyle>,
    differing_styles: bool,
    common_path: Vec<Cow<'a, SourceElement>>,
    common_styles: Vec<ResolvedStyle>,
}

fn text_fragment_boundary_white_space(
    previous_node_path: &mut Option<Vec<usize>>,
    node_path: &[usize],
    computed_styles: &[ResolvedStyle],
) -> Option<(usize, HtmlWhiteSpace)> {
    let boundary = previous_node_path.as_ref().map(|previous_node_path| {
        let common_depth = previous_node_path
            .iter()
            .zip(node_path)
            .take_while(|(previous, current)| previous == current)
            .count();
        let white_space = common_depth
            .checked_sub(1)
            .and_then(|index| computed_styles.get(index))
            .map(|style| style.white_space)
            .unwrap_or_default();
        (common_depth, white_space)
    });
    let previous_node_path = previous_node_path.get_or_insert_with(Vec::new);
    previous_node_path.clear();
    previous_node_path.extend_from_slice(node_path);
    boundary
}

impl<'a> TextTypographyObserver<'a> {
    fn observe(&mut self, path: &SourcePath<'a>, computed_styles: &[ResolvedStyle]) {
        let Some(style) = computed_styles.last() else {
            return;
        };
        if let Some(first_style) = self.first_style.as_ref() {
            self.differing_styles |= !same_effective_typography(first_style, style);
            let common_len = self
                .common_path
                .iter()
                .zip(path)
                .take_while(|(left, right)| *left == *right)
                .count();
            self.common_path.truncate(common_len);
            self.common_styles.truncate(common_len);
        } else {
            self.first_style = Some(style.clone());
            self.common_path = path.to_vec();
            self.common_styles = computed_styles.to_vec();
        }
    }
}

fn html_text_is_visible(text: &str) -> bool {
    text.chars().any(|character| !character.is_whitespace())
}

fn is_void_html_element(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn same_effective_typography(left: &ResolvedStyle, right: &ResolvedStyle) -> bool {
    left.font_size.to_bits() == right.font_size.to_bits()
        && left.font_family == right.font_family
        && left.font_weight == right.font_weight
        && left.font_style == right.font_style
        && left.right_to_left == right.right_to_left
        && left.text_geometry == right.text_geometry
        && left.baseline_shift_px == right.baseline_shift_px
        && left.decoration == right.decoration
        && effective_html_text_paint(left) == effective_html_text_paint(right)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Priority {
    important: bool,
    inline: bool,
    specificity: Specificity,
    source_order: (usize, usize),
}

#[derive(Clone, Debug)]
struct Specified {
    priority: Priority,
    value: Arc<str>,
    presentation: bool,
}

fn select_specified<'a>(
    specified: &mut HashMap<&'a str, Specified>,
    declaration: &'a Declaration,
    priority: Priority,
    presentation: bool,
) {
    let property = match declaration.property.as_str() {
        "background" => "background-color",
        "text-decoration-line" => "text-decoration",
        property => property,
    };
    if !is_supported_property(property)
        || !is_admitted_value(property, &declaration.value, presentation)
    {
        return;
    }
    if specified
        .get(property)
        .is_none_or(|current| priority > current.priority)
    {
        specified.insert(
            property,
            Specified {
                priority,
                value: declaration.value.clone(),
                presentation,
            },
        );
    }
}

fn default_style() -> ResolvedStyle {
    ResolvedStyle {
        font_size: DEFAULT_FONT_SIZE,
        font_family: DEFAULT_FONT_FAMILY.into(),
        font_weight: None,
        font_style: None,
        white_space: HtmlWhiteSpace::default(),
        right_to_left: false,
        text_geometry: HtmlTextGeometry::default(),
        line_box_floor: 0.0,
        baseline_shift_px: 0.0,
        decoration: TextDecorationLines::default(),
        fill: DEFAULT_FILL.into(),
        color: None,
        background_color: None,
        background_color_specified: false,
        paint: Arc::default(),
    }
}

fn default_fallback_typography() -> ResolvedFallbackTypography {
    fallback_typography(default_style(), None)
}

fn fallback_typography(
    style: ResolvedStyle,
    label_background: Option<Arc<str>>,
) -> ResolvedFallbackTypography {
    let fill = style.color.clone().unwrap_or_else(|| style.fill.clone());
    let line_height = style.text_geometry.line_height.pixels(style.font_size);
    ResolvedFallbackTypography {
        font_size: style.font_size,
        font_family: style.font_family,
        font_weight: style.font_weight,
        font_style: style.font_style,
        line_height,
        line_box_floor: style.line_box_floor,
        text_geometry: style.text_geometry,
        baseline_shift_px: style.baseline_shift_px,
        right_to_left: style.right_to_left,
        decoration: style.decoration,
        fill,
        label_background,
    }
}

const PAINT_PROPERTIES: [&str; 9] = [
    "opacity",
    "display",
    "visibility",
    "clip-path",
    "mask",
    "filter",
    "overflow",
    "transform",
    "transform-origin",
];

fn is_supported_property(property: &str) -> bool {
    matches!(
        property,
        "font-size"
            | "font-family"
            | "font-weight"
            | "font-style"
            | "white-space"
            | "direction"
            | "line-height"
            | "letter-spacing"
            | "word-spacing"
            | "text-transform"
            | "vertical-align"
            | "text-decoration"
            | "fill"
            | "color"
            | "background-color"
            | "opacity"
            | "display"
            | "visibility"
            | "clip-path"
            | "mask"
            | "filter"
            | "overflow"
            | "transform"
            | "transform-origin"
    )
}

fn is_admitted_value(property: &str, value: &str, presentation: bool) -> bool {
    let value = value.trim();
    if value.is_empty()
        || lower_ascii_contains(value, "var(")
        || lower_ascii_contains(value, "calc(")
        || lower_ascii_contains(value, "env(")
    {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    if let Some(property) = HtmlTextProperty::named(property) {
        return HtmlTextGeometryDeclarations::is_supported(property, value);
    }
    if matches!(lower.as_str(), "inherit" | "initial" | "unset") {
        return true;
    }
    match property {
        "font-size" => resolve_font_size(
            Some(value),
            DEFAULT_FONT_SIZE,
            DEFAULT_FONT_SIZE,
            presentation,
        )
        .is_some(),
        "opacity" => lower
            .strip_suffix('%')
            .unwrap_or(&lower)
            .parse::<f64>()
            .ok()
            .is_some_and(f64::is_finite),
        "display" => matches!(
            lower.as_str(),
            "none" | "inline" | "block" | "contents" | "inline-block"
        ),
        "visibility" => matches!(lower.as_str(), "visible" | "hidden" | "collapse"),
        "overflow" => matches!(
            lower.as_str(),
            "visible" | "hidden" | "clip" | "scroll" | "auto"
        ),
        "clip-path" | "mask" | "filter" => {
            lower == "none" || svgtypes::FuncIRI::from_str(value).is_ok()
        }
        "transform" | "transform-origin" => !value
            .chars()
            .any(|character| character.is_control() || matches!(character, '{' | '}' | ';')),
        "font-weight" => is_supported_css_font_weight_value(&lower),
        "font-style" => is_supported_css_font_style_value(&lower),
        "fill" => is_admitted_paint(&lower),
        "color" | "background-color" => lower != "none" && is_admitted_paint(&lower),
        "font-family" => is_admitted_font_family(value),
        "white-space" => HtmlWhiteSpace::from_css_value(&lower).is_some(),
        "direction" => matches!(lower.as_str(), "rtl" | "ltr"),
        "vertical-align" => matches!(lower.as_str(), "baseline" | "sub" | "super"),
        "text-decoration" => TextDecorationLines::parse(value).is_some(),
        _ => false,
    }
}

fn lower_ascii_contains(value: &str, needle: &str) -> bool {
    value.to_ascii_lowercase().contains(needle)
}

fn is_admitted_font_family(value: &str) -> bool {
    !value
        .chars()
        .any(|character| character.is_control() || matches!(character, '{' | '}' | ';'))
}

fn is_admitted_paint(value: &str) -> bool {
    if matches!(value, "none" | "transparent" | "currentcolor") {
        return true;
    }
    let Some(open) = value.find('(') else {
        return is_supported_css_color_value(value);
    };
    let function = &value[..open];
    matches!(function, "rgb" | "rgba" | "hsl" | "hsla")
        && has_admitted_color_function_shape(value, function, open)
        && is_supported_css_color_value(value)
}

/// Preserve the fallback renderer's intentionally narrow static-color contract.
/// The shared color parser accepts modern CSS forms, while this writer rejects mixed comma/space
/// separators because it preserves the admitted spelling verbatim in generated SVG.
fn has_admitted_color_function_shape(value: &str, function: &str, open: usize) -> bool {
    let Some(body) = value
        .strip_suffix(')')
        .and_then(|value| value.get(open + 1..))
    else {
        return false;
    };
    if !body.contains(',') {
        return true;
    }
    if body.contains('/') {
        return false;
    }

    let rgb_like = matches!(function, "rgb" | "rgba");
    let mut component_count = 0usize;
    let mut rgb_channels_are_percent = None;
    for component in body.split(',') {
        let component = component.trim();
        if component.is_empty() || component.chars().any(char::is_whitespace) {
            return false;
        }
        if rgb_like && component_count < 3 {
            let is_percent = component.ends_with('%');
            if rgb_channels_are_percent.is_some_and(|expected| expected != is_percent) {
                return false;
            }
            rgb_channels_are_percent.get_or_insert(is_percent);
        }
        component_count = component_count.saturating_add(1);
    }
    matches!(component_count, 3 | 4)
}

struct ParsedQualifiedRule<'a> {
    selector: &'a str,
    body: &'a str,
}

#[derive(Default)]
struct FallbackStylesheetParser {
    unbounded_at_rule: bool,
}

fn consume_css_parser_tokens(input: &mut Parser<'_>) -> Result<(), ParseError<()>> {
    loop {
        match input.next_including_whitespace_and_comments() {
            Ok(_) => {}
            Err(error) if matches!(&error.kind, BasicParseErrorKind::EndOfInput) => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

impl<'i> QualifiedRuleParser<'i> for FallbackStylesheetParser {
    type Prelude = &'i str;
    type QualifiedRule = Option<ParsedQualifiedRule<'i>>;
    type Error = ();

    fn parse_prelude(
        &mut self,
        input: &mut Parser<'i>,
    ) -> Result<Self::Prelude, ParseError<Self::Error>> {
        let start = input.position();
        consume_css_parser_tokens(input)?;
        Ok(input.slice_from(start).trim())
    }

    fn parse_block(
        &mut self,
        selector: Self::Prelude,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> Result<Self::QualifiedRule, ParseError<Self::Error>> {
        let start = input.position();
        consume_css_parser_tokens(input)?;
        Ok(Some(ParsedQualifiedRule {
            selector,
            body: input.slice_from(start).trim(),
        }))
    }
}

impl<'i> AtRuleParser<'i> for FallbackStylesheetParser {
    type Prelude = CowRcStr<'i>;
    type AtRule = Option<ParsedQualifiedRule<'i>>;
    type Error = ();

    fn parse_prelude(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
    ) -> Result<Self::Prelude, ParseError<Self::Error>> {
        consume_css_parser_tokens(input)?;
        Ok(name)
    }

    fn rule_without_block(
        &mut self,
        _prelude: Self::Prelude,
        _start: &ParserState,
    ) -> Result<Self::AtRule, ()> {
        self.unbounded_at_rule = true;
        Ok(None)
    }

    fn parse_block(
        &mut self,
        prelude: Self::Prelude,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> Result<Self::AtRule, ParseError<Self::Error>> {
        consume_css_parser_tokens(input)?;
        // Native static rendering ignores keyframes; conditional/nested selectors are opaque.
        self.unbounded_at_rule |= !prelude.eq_ignore_ascii_case("keyframes")
            && !prelude.eq_ignore_ascii_case("-webkit-keyframes");
        Ok(None)
    }
}

fn parse_stylesheet(
    css: &str,
    rules: &mut Vec<Rule>,
    source_order: &mut usize,
    budget: &mut SelectorBudget,
    checkpoint: DynCheckpoint<'_>,
    selector_limit: DynSelectorLimit<'_>,
) -> Result<bool, ()> {
    let css = css.trim();
    let css = css.strip_prefix("<![CDATA[").unwrap_or(css);
    let css = css.strip_suffix("]]>").unwrap_or(css);
    let css = strip_css_comments(css, checkpoint)?;
    let mut parser = Parser::new(&css);
    let mut rule_parser = FallbackStylesheetParser::default();
    let mut rule_index = 0usize;
    for parsed in StyleSheetParser::new(&mut parser, &mut rule_parser) {
        checkpoint_loop(rule_index, checkpoint)?;
        rule_index = rule_index.saturating_add(1);
        let Ok(Some(parsed)) = parsed else {
            continue;
        };
        if !budget.charge_qualified_rule(selector_limit)? {
            return Ok(false);
        }
        let selector = trim_with_checkpoints_dyn(parsed.selector, checkpoint)?;
        if !budget.charge_selector_bytes(selector.len(), selector_limit)? {
            return Ok(false);
        }
        let parsed_declarations = parse_declarations_with_limit(
            parsed.body,
            MAX_SELECTOR_DECLARATIONS_PER_RULE,
            checkpoint,
        )?;
        if let Some((actual, maximum)) = parsed_declarations.limit_exceeded {
            return budget.reject_admission(actual, maximum, selector_limit);
        }
        let projection_uncertain = parsed_declarations.unparsed;
        // Escaped CSS identifiers remain outside the fallback selector subset. They may still
        // target projected SVG, even when the simple branch parser cannot classify their syntax.
        budget.projection_unbounded |= projection_uncertain && selector.contains('\\');
        let declarations = parsed_declarations.declarations;
        if declarations.is_empty() && !projection_uncertain {
            continue;
        }
        if !budget.charge_declarations(declarations.len(), selector_limit)? {
            return Ok(false);
        }
        let Some(branches) = split_selector_branches(selector, budget, checkpoint, selector_limit)?
        else {
            return Ok(false);
        };
        let mut parsed_branches = Vec::new();
        let mut invalid = false;
        for branch in branches {
            match parse_branch(branch, checkpoint)? {
                BranchParse::Admitted(branch) => {
                    if branch.component_count > MAX_SELECTOR_COMPONENTS_PER_BRANCH {
                        return budget.reject_admission(
                            branch.component_count,
                            MAX_SELECTOR_COMPONENTS_PER_BRANCH,
                            selector_limit,
                        );
                    }
                    if !budget.charge_components(branch.component_count, selector_limit)? {
                        return Ok(false);
                    }
                    parsed_branches.push((branch, false));
                }
                // A branch can be ordinary CSS syntax but outside the
                // deliberately small fallback matcher subset. Keeping
                // admitted siblings is safe because we never widen the
                // unadmitted branch into a class-only match.
                BranchParse::ValidButUnadmitted => {
                    if projection_uncertain
                        || declarations
                            .iter()
                            .any(|declaration| !declaration.property.starts_with("--"))
                    {
                        if let Some(guard) = projection_guard(branch, checkpoint)? {
                            if !budget.charge_components(guard.component_count, selector_limit)? {
                                return Ok(false);
                            }
                            parsed_branches.push((guard, true));
                        } else {
                            budget.projection_unbounded = true;
                        }
                    }
                }
                BranchParse::Invalid => {
                    // Invalid in the bounded matcher need not mean invalid to a browser.
                    // A declaration that can affect projected SVG still blocks local fallback.
                    budget.projection_unbounded |= projection_uncertain
                        || declarations
                            .iter()
                            .any(|declaration| !declaration.property.starts_with("--"));
                    invalid = true;
                }
                BranchParse::LimitExceeded(actual) => {
                    return budget.reject_admission(
                        actual,
                        MAX_SELECTOR_COMPONENTS_PER_BRANCH,
                        selector_limit,
                    );
                }
            }
        }
        if invalid
            && parsed_branches
                .iter()
                .any(|(_, projection_only)| *projection_only)
        {
            budget.projection_unbounded = true;
        }
        if !invalid {
            if !budget.charge_rules(parsed_branches.len(), selector_limit)? {
                return Ok(false);
            }
            let rule_order = *source_order;
            let declaration_match_weight =
                declarations.iter().fold(0usize, |total, declaration| {
                    total.saturating_add(
                        1usize
                            .saturating_add(declaration.property.len())
                            .saturating_add(declaration.value.len()),
                    )
                });
            let declarations: Arc<[Declaration]> = declarations.into();
            for (branch, projection_only) in parsed_branches {
                rules.push(Rule {
                    projection_only,
                    projection_uncertain,
                    branch,
                    declarations: declarations.clone(),
                    declaration_match_weight,
                    source_order: rule_order,
                });
            }
            *source_order = source_order.saturating_add(1);
        }
    }
    budget.projection_unbounded |= rule_parser.unbounded_at_rule;
    checkpoint()?;
    Ok(true)
}

/// Removes CSS comments without treating comment-looking text inside a quoted
/// value as syntax. Keeping this pass local lets the fallback retain its
/// operation checkpoints while accepting Mermaid's CDATA-wrapped styles.
fn strip_css_comments(css: &str, checkpoint: DynCheckpoint<'_>) -> Result<String, ()> {
    let mut output = String::with_capacity(css.len());
    let mut cursor = 0usize;
    let mut quote = None;
    let mut iteration = 0usize;
    while cursor < css.len() {
        checkpoint_loop(iteration, checkpoint)?;
        iteration = iteration.saturating_add(1);
        let tail = &css[cursor..];
        let Some(character) = tail.chars().next() else {
            break;
        };
        if let Some(current_quote) = quote {
            output.push(character);
            cursor += character.len_utf8();
            if character == current_quote {
                quote = None;
            }
            continue;
        }
        match character {
            '\'' | '"' => {
                quote = Some(character);
                output.push(character);
                cursor += character.len_utf8();
            }
            '/' if tail.as_bytes().get(1) == Some(&b'*') => {
                let content = &tail[2..];
                let Some(end) =
                    find_pattern_with_checkpoints_dyn(content, "*/", false, checkpoint)?
                else {
                    break;
                };
                cursor += 2 + end + 2;
                // Preserve a token boundary so `a/*comment*/b` cannot become
                // a different selector or declaration name.
                output.push(' ');
            }
            _ => {
                output.push(character);
                cursor += character.len_utf8();
            }
        }
    }
    checkpoint()?;
    Ok(output)
}

fn split_selector_branches<'a>(
    selector: &'a str,
    budget: &mut SelectorBudget,
    checkpoint: DynCheckpoint<'_>,
    selector_limit: DynSelectorLimit<'_>,
) -> Result<Option<Vec<&'a str>>, ()> {
    let mut result = Vec::new();
    let mut start = 0usize;
    let mut quote = None;
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
    for (iteration, (index, ch)) in selector.char_indices().enumerate() {
        checkpoint_loop(iteration, checkpoint)?;
        match ch {
            '\'' | '"' if quote == Some(ch) => quote = None,
            '\'' | '"' if quote.is_none() => quote = Some(ch),
            '[' if quote.is_none() => bracket_depth = bracket_depth.saturating_add(1),
            ']' if quote.is_none() => bracket_depth = bracket_depth.saturating_sub(1),
            '(' if quote.is_none() => paren_depth = paren_depth.saturating_add(1),
            ')' if quote.is_none() => paren_depth = paren_depth.saturating_sub(1),
            ',' if quote.is_none() && bracket_depth == 0 && paren_depth == 0 => {
                if !budget.charge_branch(selector_limit)? {
                    return Ok(None);
                }
                result.push(selector[start..index].trim());
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    if !budget.charge_branch(selector_limit)? {
        return Ok(None);
    }
    result.push(selector[start..].trim());
    checkpoint()?;
    Ok(Some(result))
}

enum BranchParse {
    Admitted(Branch),
    ValidButUnadmitted,
    Invalid,
    LimitExceeded(usize),
}

enum CompoundParse {
    Admitted(Compound),
    ValidButUnadmitted,
    Invalid,
    LimitExceeded(usize),
}

enum AttributeParse {
    Admitted(AttributeSelector),
    ValidButUnadmitted,
    Invalid,
}

enum SelectorTokenError {
    Invalid,
    LimitExceeded(usize),
}

fn validate_unadmitted_selector(selector: &str) -> bool {
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut bracket_start = None;
    let mut quote = None;
    let mut escaped = false;
    let mut compound_active = false;
    let mut descendant_pending = false;
    let mut operator_pending = false;
    let mut saw_compound = false;
    let mut skipped_column_pipe = None;

    for (index, ch) in selector.char_indices() {
        if skipped_column_pipe == Some(index) {
            skipped_column_pipe = None;
            continue;
        }
        if escaped {
            escaped = false;
            if bracket_depth == 0 && paren_depth == 0 {
                if descendant_pending {
                    descendant_pending = false;
                }
                operator_pending = false;
                compound_active = true;
                saw_compound = true;
            }
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(current_quote) = quote {
            if ch == current_quote {
                quote = None;
            }
            continue;
        }
        if bracket_depth > 0 {
            match ch {
                '\'' | '"' => quote = Some(ch),
                '[' => bracket_depth = bracket_depth.saturating_add(1),
                ']' => {
                    if bracket_depth == 1 {
                        let start = bracket_start.take().unwrap_or(index);
                        if !validate_attribute_fragment(&selector[start + 1..index]) {
                            return false;
                        }
                    }
                    bracket_depth -= 1;
                }
                _ => {}
            }
            continue;
        }
        if paren_depth > 0 {
            match ch {
                '\'' | '"' => quote = Some(ch),
                '(' => paren_depth = paren_depth.saturating_add(1),
                ')' => paren_depth -= 1,
                _ => {}
            }
            continue;
        }

        match ch {
            '\'' | '"' | ')' => return false,
            '[' => {
                if descendant_pending {
                    descendant_pending = false;
                }
                operator_pending = false;
                compound_active = true;
                saw_compound = true;
                bracket_start = Some(index);
                bracket_depth = 1;
            }
            '(' => {
                if !compound_active || operator_pending {
                    return false;
                }
                paren_depth = 1;
            }
            character if character.is_whitespace() => {
                if compound_active {
                    descendant_pending = true;
                }
            }
            '+' | '~' | '>' => {
                if !compound_active || operator_pending {
                    return false;
                }
                operator_pending = true;
                compound_active = false;
                descendant_pending = false;
            }
            '|' => {
                let next_index = index + ch.len_utf8();
                let next = selector[next_index..].chars().next();
                if next == Some('|') {
                    if !compound_active || operator_pending {
                        return false;
                    }
                    operator_pending = true;
                    compound_active = false;
                    descendant_pending = false;
                    skipped_column_pipe = Some(next_index);
                } else {
                    let previous = selector[..index].chars().next_back();
                    if operator_pending
                        || matches!(next, Some('+' | '~' | '>' | '|' | ','))
                        || previous.is_some_and(char::is_whitespace)
                        || next.is_none_or(char::is_whitespace)
                    {
                        return false;
                    }
                    // A single pipe is a namespace separator. CSS does not allow
                    // whitespace around it; only the `||` column combinator may be
                    // separated from its neighboring compounds.
                    descendant_pending = false;
                }
            }
            '#' | '.' => {
                let next = selector[index + ch.len_utf8()..].chars().next();
                if next.is_none_or(|character| !is_selector_ident_start(character)) {
                    return false;
                }
                if descendant_pending {
                    descendant_pending = false;
                }
                operator_pending = false;
                compound_active = true;
                saw_compound = true;
            }
            '*' => {
                if descendant_pending {
                    descendant_pending = false;
                }
                operator_pending = false;
                compound_active = true;
                saw_compound = true;
            }
            ':' => {
                let mut next_index = index + ch.len_utf8();
                let Some((_, next)) = selector[next_index..].char_indices().next() else {
                    return false;
                };
                if next == ':' {
                    next_index += next.len_utf8();
                }
                let Some((_, name_start)) = selector[next_index..].char_indices().next() else {
                    return false;
                };
                if !is_selector_ident_start(name_start) {
                    return false;
                }
                if descendant_pending {
                    descendant_pending = false;
                }
                operator_pending = false;
                compound_active = true;
                saw_compound = true;
            }
            _ if !is_selector_ident_start(ch) => return false,
            _ => {
                if descendant_pending {
                    descendant_pending = false;
                }
                operator_pending = false;
                compound_active = true;
                saw_compound = true;
            }
        }
    }

    !escaped
        && quote.is_none()
        && bracket_depth == 0
        && paren_depth == 0
        && saw_compound
        && !operator_pending
}

fn is_selector_ident_start(character: char) -> bool {
    character == '_'
        || character == '-'
        || character == '\\'
        || character.is_ascii_alphanumeric()
        || !character.is_ascii()
}

fn validate_attribute_fragment(fragment: &str) -> bool {
    let fragment = fragment.trim();
    let mut name_end = 0usize;
    for (index, character) in fragment.char_indices() {
        if is_selector_ident_start(character) {
            name_end = index + character.len_utf8();
        } else {
            break;
        }
    }
    if name_end == 0 {
        return false;
    }
    let rest = fragment[name_end..].trim_start();
    if rest.is_empty() {
        return true;
    }
    let operator = ["~=", "|=", "^=", "$=", "*=", "!=", "="]
        .into_iter()
        .find(|operator| rest.starts_with(operator));
    let Some(operator) = operator else {
        return false;
    };
    let value = rest[operator.len()..].trim();
    if value.is_empty() {
        return false;
    }
    if value.starts_with('\'') || value.starts_with('"') {
        let quote = value.chars().next().unwrap_or_default();
        value.len() >= 2 && value.ends_with(quote)
    } else {
        value.chars().all(|character| {
            !character.is_whitespace()
                && !matches!(
                    character,
                    '[' | ']' | '(' | ')' | ',' | '>' | '+' | '~' | '|'
                )
        })
    }
}

fn parse_branch(selector: &str, checkpoint: DynCheckpoint<'_>) -> Result<BranchParse, ()> {
    if selector.is_empty() {
        return Ok(BranchParse::Invalid);
    }
    let mut compounds = Vec::new();
    let mut combinators = Vec::new();
    let mut token = String::new();
    let mut pending = None;
    let mut unsupported = false;
    let mut component_floor = 0usize;
    let mut quote = None;
    let mut bracket_depth = 0usize;
    let mut paren_depth = 0usize;
    for (iteration, ch) in selector.chars().enumerate() {
        checkpoint_loop(iteration, checkpoint)?;
        if let Some(current_quote) = quote {
            token.push(ch);
            if ch == current_quote {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                token.push(ch);
            }
            '[' => {
                bracket_depth = bracket_depth.saturating_add(1);
                token.push(ch);
            }
            ']' => {
                if bracket_depth == 0 {
                    return Ok(BranchParse::Invalid);
                }
                bracket_depth -= 1;
                token.push(ch);
            }
            '(' => {
                paren_depth = paren_depth.saturating_add(1);
                token.push(ch);
            }
            ')' => {
                if paren_depth == 0 {
                    return Ok(BranchParse::Invalid);
                }
                paren_depth -= 1;
                token.push(ch);
            }
            ch if bracket_depth > 0 || paren_depth > 0 => token.push(ch),
            ch if ch.is_whitespace() => {
                match flush_selector_token(
                    &mut token,
                    &mut compounds,
                    &mut combinators,
                    &mut pending,
                    &mut component_floor,
                ) {
                    Ok(()) => {}
                    Err(SelectorTokenError::Invalid) => return Ok(BranchParse::Invalid),
                    Err(SelectorTokenError::LimitExceeded(actual)) => {
                        return Ok(BranchParse::LimitExceeded(actual));
                    }
                }
                if !compounds.is_empty() {
                    pending.get_or_insert(Combinator::Descendant);
                }
            }
            '>' => {
                match flush_selector_token(
                    &mut token,
                    &mut compounds,
                    &mut combinators,
                    &mut pending,
                    &mut component_floor,
                ) {
                    Ok(()) => {}
                    Err(SelectorTokenError::Invalid) => return Ok(BranchParse::Invalid),
                    Err(SelectorTokenError::LimitExceeded(actual)) => {
                        return Ok(BranchParse::LimitExceeded(actual));
                    }
                }
                if compounds.is_empty() {
                    return Ok(BranchParse::Invalid);
                }
                if pending == Some(Combinator::Child) {
                    return Ok(BranchParse::Invalid);
                }
                // Whitespace immediately before `>` is part of the same explicit
                // child combinator, so replace the provisional descendant marker.
                pending = Some(Combinator::Child);
            }
            '+' | '~' | '|' | ':' => {
                unsupported = true;
                token.push(ch);
            }
            _ => token.push(ch),
        }
    }
    if quote.is_some() || bracket_depth != 0 || paren_depth != 0 {
        return Ok(BranchParse::Invalid);
    }
    match flush_selector_token(
        &mut token,
        &mut compounds,
        &mut combinators,
        &mut pending,
        &mut component_floor,
    ) {
        Ok(()) => {}
        Err(SelectorTokenError::Invalid) => return Ok(BranchParse::Invalid),
        Err(SelectorTokenError::LimitExceeded(actual)) => {
            return Ok(BranchParse::LimitExceeded(actual));
        }
    }
    if compounds.is_empty() {
        return Ok(BranchParse::Invalid);
    }
    if unsupported {
        return Ok(if validate_unadmitted_selector(selector) {
            BranchParse::ValidButUnadmitted
        } else {
            BranchParse::Invalid
        });
    }
    if pending.is_some() || combinators.len() + 1 != compounds.len() {
        return Ok(BranchParse::Invalid);
    }
    let mut component_count = combinators.len();
    if component_count > MAX_SELECTOR_COMPONENTS_PER_BRANCH {
        return Ok(BranchParse::LimitExceeded(component_count));
    }
    let mut specificity = Specificity::default();
    let mut parsed = Vec::new();
    for compound in compounds {
        match parse_compound(&compound, &mut component_count, checkpoint)? {
            CompoundParse::Admitted(compound) => {
                specificity.0 = specificity
                    .0
                    .saturating_add(u32::from(compound.id.is_some()));
                specificity.1 = specificity.1.saturating_add(
                    u32::try_from(
                        compound
                            .classes
                            .len()
                            .saturating_add(compound.attributes.len()),
                    )
                    .unwrap_or(u32::MAX),
                );
                specificity.2 = specificity
                    .2
                    .saturating_add(u32::from(compound.local_name.is_some()));
                parsed.push(compound);
            }
            CompoundParse::ValidButUnadmitted => {
                return Ok(BranchParse::ValidButUnadmitted);
            }
            CompoundParse::Invalid => return Ok(BranchParse::Invalid),
            CompoundParse::LimitExceeded(actual) => {
                return Ok(BranchParse::LimitExceeded(actual));
            }
        }
    }
    Ok(BranchParse::Admitted(Branch {
        compounds: parsed,
        combinators,
        specificity,
        component_count,
        selector_weight: selector.len().max(1),
    }))
}

// Removing these structural restrictions yields necessary conditions, never a style match.
// Keep the guard in the same bounded index, and reject projection when it can match a generated
// terminal. Other pseudo classes, pseudo elements, escapes and selector-list functions stay closed.
fn projection_guard(selector: &str, checkpoint: DynCheckpoint<'_>) -> Result<Option<Branch>, ()> {
    if selector.contains('\\') {
        return Ok(None);
    }
    let mut parser = Parser::new(selector);
    let mut retained = parser.position();
    let mut necessary = String::new();
    while !parser.is_exhausted() {
        checkpoint()?;
        let start = parser.position();
        let Ok(token) = parser.next_including_whitespace_and_comments() else {
            return Ok(None);
        };
        if matches!(token, Token::SquareBracketBlock) {
            // Consume the block now so the next token's start cannot point inside an attribute.
            if parser
                .parse_nested_block(consume_css_parser_tokens)
                .is_err()
            {
                return Ok(None);
            }
            continue;
        }
        if !matches!(token, Token::Colon) {
            continue;
        }
        necessary.push_str(parser.slice(retained..start));
        // A pseudo-only compound needs a universal guard, not an accidentally joined ancestor.
        if necessary.is_empty()
            || necessary.ends_with(char::is_whitespace)
            || necessary.ends_with('>')
        {
            necessary.push('*');
        }
        match parser.next_including_whitespace_and_comments().cloned() {
            Ok(Token::Ident(name))
                if matches!(
                    name.as_ref(),
                    "first-of-type"
                        | "last-of-type"
                        | "only-of-type"
                        | "first-child"
                        | "last-child"
                        | "only-child"
                ) => {}
            Ok(Token::Function(name))
                if matches!(name.as_ref(), "not" | "nth-of-type" | "nth-child") =>
            {
                let argument: Result<String, ParseError<()>> = parser.parse_nested_block(|input| {
                    let start = input.position();
                    consume_css_parser_tokens(input)?;
                    Ok(input.slice_from(start).trim().to_string())
                });
                let Ok(argument) = argument else {
                    return Ok(None);
                };
                if name == "not" {
                    let BranchParse::Admitted(argument) = parse_branch(&argument, checkpoint)?
                    else {
                        return Ok(None);
                    };
                    if argument.compounds.len() != 1 {
                        return Ok(None);
                    }
                } else if argument.parse::<i32>().is_err()
                    && !matches!(argument.as_str(), "odd" | "even")
                {
                    return Ok(None);
                }
            }
            _ => return Ok(None),
        }
        retained = parser.position();
    }
    necessary.push_str(parser.slice_from(retained));
    let BranchParse::Admitted(mut guard) = parse_branch(&necessary, checkpoint)? else {
        return Ok(None);
    };
    guard.selector_weight = selector.len().max(1);
    Ok(Some(guard))
}

fn flush_selector_token(
    token: &mut String,
    compounds: &mut Vec<String>,
    combinators: &mut Vec<Combinator>,
    pending: &mut Option<Combinator>,
    component_floor: &mut usize,
) -> Result<(), SelectorTokenError> {
    let value = token.trim();
    if value.is_empty() {
        return Ok(());
    }
    if pending.is_some() {
        if compounds.is_empty() || combinators.len() + 1 != compounds.len() {
            return Err(SelectorTokenError::Invalid);
        }
    } else if !compounds.is_empty() {
        return Err(SelectorTokenError::Invalid);
    }
    let additional = 1usize.saturating_add(usize::from(pending.is_some()));
    let actual = component_floor
        .checked_add(additional)
        .unwrap_or(usize::MAX);
    if actual > MAX_SELECTOR_COMPONENTS_PER_BRANCH {
        return Err(SelectorTokenError::LimitExceeded(actual));
    }
    if let Some(combinator) = pending.take() {
        combinators.push(combinator);
    }
    *component_floor = actual;
    compounds.push(value.to_string());
    token.clear();
    Ok(())
}

fn parse_compound(
    token: &str,
    component_count: &mut usize,
    checkpoint: DynCheckpoint<'_>,
) -> Result<CompoundParse, ()> {
    let mut rest = token.trim();
    let mut local_name = None;
    let mut id = None;
    let mut classes = Vec::new();
    let mut attributes = Vec::new();
    if rest.starts_with('*') {
        if let Err(actual) = charge_branch_component(component_count) {
            return Ok(CompoundParse::LimitExceeded(actual));
        }
        rest = &rest[1..];
    } else if !rest.starts_with(['#', '.', '[']) {
        let end = identifier_prefix_len(rest);
        if end == 0 {
            return Ok(CompoundParse::Invalid);
        }
        if let Err(actual) = charge_branch_component(component_count) {
            return Ok(CompoundParse::LimitExceeded(actual));
        }
        local_name = Some(rest[..end].to_ascii_lowercase());
        rest = &rest[end..];
    }
    while !rest.is_empty() {
        let marker = rest.chars().next().expect("rest is non-empty");
        match marker {
            '#' | '.' => {
                let value = &rest[marker.len_utf8()..];
                let end = identifier_prefix_len(value);
                if end == 0 {
                    return Ok(CompoundParse::Invalid);
                }
                let value = &value[..end];
                if marker == '#' {
                    if id.is_some() {
                        return Ok(CompoundParse::Invalid);
                    }
                    if let Err(actual) = charge_branch_component(component_count) {
                        return Ok(CompoundParse::LimitExceeded(actual));
                    }
                    id = Some(value.to_string());
                } else {
                    if let Err(actual) = charge_branch_component(component_count) {
                        return Ok(CompoundParse::LimitExceeded(actual));
                    }
                    classes.push(value.to_string());
                }
                rest = &rest[marker.len_utf8() + end..];
            }
            '[' => {
                let Some(end) = find_attribute_selector_end(rest) else {
                    return Ok(CompoundParse::Invalid);
                };
                match parse_attribute_selector(&rest[1..end], checkpoint)? {
                    AttributeParse::Admitted(attribute) => {
                        if let Err(actual) = charge_branch_component(component_count) {
                            return Ok(CompoundParse::LimitExceeded(actual));
                        }
                        attributes.push(attribute);
                    }
                    AttributeParse::ValidButUnadmitted => {
                        return Ok(CompoundParse::ValidButUnadmitted);
                    }
                    AttributeParse::Invalid => return Ok(CompoundParse::Invalid),
                }
                rest = &rest[end + 1..];
            }
            _ => return Ok(CompoundParse::Invalid),
        }
    }
    checkpoint()?;
    Ok(CompoundParse::Admitted(Compound {
        // No `@namespace` declarations are admitted by this fallback subset,
        // so an unprefixed type selector remains namespace-neutral.
        namespace: None,
        local_name,
        id,
        classes,
        attributes,
    }))
}

fn charge_branch_component(component_count: &mut usize) -> Result<(), usize> {
    let actual = component_count.checked_add(1).unwrap_or(usize::MAX);
    *component_count = actual;
    if actual > MAX_SELECTOR_COMPONENTS_PER_BRANCH {
        Err(actual)
    } else {
        Ok(())
    }
}

fn identifier_prefix_len(value: &str) -> usize {
    let mut end = 0usize;
    for (offset, character) in value.char_indices() {
        if !is_css_identifier_character(character) {
            break;
        }
        end = offset + character.len_utf8();
    }
    end
}

fn find_attribute_selector_end(value: &str) -> Option<usize> {
    let mut quote = None;
    for (offset, character) in value.char_indices().skip(1) {
        if let Some(current_quote) = quote {
            if character == current_quote {
                quote = None;
            }
            continue;
        }
        match character {
            '\'' | '"' => quote = Some(character),
            ']' => return Some(offset),
            '[' => return None,
            _ => {}
        }
    }
    None
}

fn parse_attribute_selector(
    source: &str,
    checkpoint: DynCheckpoint<'_>,
) -> Result<AttributeParse, ()> {
    let mut parser = Parser::new(source);
    let parsed = parser.parse_entirely(|input| {
        let name = input.expect_ident_cloned()?.to_ascii_lowercase();
        if input.is_exhausted() {
            return Ok(AttributeParse::Admitted(AttributeSelector {
                name,
                matcher: AttributeMatcher::Exists,
            }));
        }

        let operator = input.next()?.clone();
        let value = input.expect_ident_or_string()?.to_string();
        let modifier = if input.is_exhausted() {
            None
        } else {
            let modifier = input.expect_ident_cloned()?;
            if !matches!(modifier.as_ref(), "i" | "I" | "s" | "S") {
                return Err(ParseError::<()>::custom(()));
            }
            Some(modifier)
        };

        let parsed = match operator {
            Token::Delim('=') if modifier.is_none() => {
                AttributeParse::Admitted(AttributeSelector {
                    name,
                    matcher: AttributeMatcher::Exact(value),
                })
            }
            Token::IncludeMatch if modifier.is_none() => {
                AttributeParse::Admitted(AttributeSelector {
                    name,
                    matcher: AttributeMatcher::ContainsToken(value),
                })
            }
            Token::SuffixMatch if modifier.is_none() => {
                AttributeParse::Admitted(AttributeSelector {
                    name,
                    matcher: AttributeMatcher::Suffix(value),
                })
            }
            Token::Delim('=')
            | Token::IncludeMatch
            | Token::DashMatch
            | Token::PrefixMatch
            | Token::SuffixMatch
            | Token::SubstringMatch => AttributeParse::ValidButUnadmitted,
            _ => return Err(ParseError::<()>::custom(())),
        };
        Ok(parsed)
    });
    checkpoint()?;
    Ok(parsed.unwrap_or(AttributeParse::Invalid))
}

fn is_css_identifier_character(character: char) -> bool {
    character.is_ascii_alphanumeric()
        || character == '-'
        || character == '_'
        || !character.is_ascii()
}

#[derive(Debug, Default)]
struct MatchScratch {
    states: Vec<bool>,
    next: Vec<bool>,
}

impl MatchScratch {
    fn matches_branch(
        &mut self,
        branch: &Branch,
        path: &SourcePath<'_>,
        checkpoint: DynCheckpoint<'_>,
    ) -> Result<bool, ()> {
        let rightmost = branch.compounds.len() - 1;
        if !matches_compound(
            &branch.compounds[rightmost],
            path.last().expect("path is non-empty"),
        ) {
            return Ok(false);
        }
        let Self { states, next } = self;
        states.clear();
        states.resize(path.len(), false);
        states[path.len() - 1] = true;
        for selector_index in (0..rightmost).rev() {
            next.clear();
            next.resize(path.len(), false);
            match branch.combinators[selector_index] {
                Combinator::Child => {
                    for path_index in 1..path.len() {
                        checkpoint_loop(path_index, checkpoint)?;
                        next[path_index - 1] = states[path_index]
                            && matches_compound(
                                &branch.compounds[selector_index],
                                &path[path_index - 1],
                            );
                    }
                }
                Combinator::Descendant => {
                    let mut has_descendant_match = false;
                    for path_index in (0..path.len()).rev() {
                        checkpoint_loop(path_index, checkpoint)?;
                        next[path_index] = has_descendant_match
                            && matches_compound(
                                &branch.compounds[selector_index],
                                &path[path_index],
                            );
                        has_descendant_match |= states[path_index];
                    }
                }
            }
            std::mem::swap(states, next);
        }
        checkpoint()?;
        Ok(states.iter().any(|&matched| matched))
    }
}

fn matches_compound(compound: &Compound, element: &SourceElement) -> bool {
    compound
        .namespace
        .is_none_or(|namespace| namespace == element.namespace)
        && compound
            .local_name
            .as_deref()
            .is_none_or(|name| name.eq_ignore_ascii_case(&element.local_name))
        && compound
            .id
            .as_deref()
            .is_none_or(|id| element.id.as_deref() == Some(id))
        && compound
            .classes
            .iter()
            .all(|class| element.classes.contains(class))
        && compound
            .attributes
            .iter()
            .all(|selector| attribute_selector_matches(selector, element))
}

fn attribute_selector_matches(selector: &AttributeSelector, element: &SourceElement) -> bool {
    let Some(value) = element.attributes.get(&selector.name) else {
        return false;
    };
    match &selector.matcher {
        AttributeMatcher::Exists => true,
        AttributeMatcher::Exact(expected) => value.as_deref() == Some(expected),
        AttributeMatcher::ContainsToken(expected) => value
            .as_deref()
            .is_some_and(|value| value.split_whitespace().any(|token| token == expected)),
        AttributeMatcher::Suffix(expected) => {
            !expected.is_empty()
                && value
                    .as_deref()
                    .is_some_and(|value| value.ends_with(expected))
        }
    }
}

struct ParsedDeclarations {
    unparsed: bool,
    declarations: Vec<Declaration>,
    limit_exceeded: Option<(usize, usize)>,
}

fn projection_overrides(declaration: &Declaration) -> bool {
    !declaration.important
        && matches!(
            declaration.property.as_str(),
            "text-anchor"
                | "font-size"
                | "font-family"
                | "font-weight"
                | "font-style"
                | "line-height"
                | "color"
                | "fill"
                | "stroke"
        )
}

fn derived_inline_overrides(element: &SourceElement, declaration: &Declaration) -> bool {
    element
        .inline
        .iter()
        .any(|inline| inline.property == declaration.property && inline.important)
}

fn parse_declarations(style: &str, checkpoint: DynCheckpoint<'_>) -> Result<Vec<Declaration>, ()> {
    Ok(parse_declarations_with_limit(style, usize::MAX, checkpoint)?.declarations)
}

// The source-style parser intentionally rejects URLs. Fallback projection must additionally
// preserve already-rendered SVG references, restricted to these same-document paint properties.
fn parse_fragment_paint_declaration(raw: &str, order: usize) -> Option<Declaration> {
    let raw = raw.trim().strip_suffix(';').unwrap_or(raw.trim()).trim();
    let mut parser = Parser::new(raw);
    let property = parser.expect_ident_cloned().ok()?.to_ascii_lowercase();
    if !matches!(property.as_str(), "clip-path" | "mask" | "filter") {
        return None;
    }
    parser.expect_colon().ok()?;
    let value_start = parser.position();
    let target = parser.expect_url().ok()?;
    if !target.starts_with('#') || target.len() == 1 {
        return None;
    }
    let value = parser.slice(value_start..parser.position()).trim();
    svgtypes::FuncIRI::from_str(value).ok()?;
    let important = parser.try_parse(parse_important).is_ok();
    parser.expect_exhausted().ok()?;
    Some(Declaration {
        property,
        value: value.into(),
        important,
        order,
    })
}

fn parse_declarations_with_limit(
    style: &str,
    maximum: usize,
    checkpoint: DynCheckpoint<'_>,
) -> Result<ParsedDeclarations, ()> {
    let mut declarations = Vec::new();
    let mut unparsed = false;
    let mut order = 0usize;
    let mut limit_exceeded = None;
    visit_style_declaration_boundaries_with_checkpoints(style, checkpoint, |boundary| {
        let current_order = order;
        order = order.saturating_add(1);
        let declaration = if let Some(parsed) = parse_style_declaration(boundary.raw()) {
            let value = if matches!(parsed.property(), "font-weight" | "font-style") {
                let mut value = Parser::new(parsed.value());
                match value.expect_ident_cloned() {
                    Ok(keyword) if value.is_exhausted() => keyword.to_ascii_lowercase().into(),
                    _ => parsed.value().into(),
                }
            } else {
                parsed.value().into()
            };
            Declaration {
                property: parsed.property().to_owned(),
                value,
                important: parsed.important(),
                order: current_order,
            }
        } else if let Some(parsed) = parse_fragment_paint_declaration(boundary.raw(), current_order)
        {
            parsed
        } else {
            unparsed |= !boundary.raw().trim().is_empty();
            return Ok(true);
        };
        if declarations.len() >= maximum {
            limit_exceeded = Some((maximum.saturating_add(1), maximum));
            return Ok(false);
        }
        declarations.push(declaration);
        Ok(true)
    })?;
    Ok(ParsedDeclarations {
        unparsed,
        declarations,
        limit_exceeded,
    })
}

fn resolve_font_size(
    value: Option<&str>,
    parent: f64,
    root: f64,
    svg_unitless: bool,
) -> Option<f64> {
    let value = value?;
    let size = resolve_mermaid_font_size_px(value, CssFontSizeContext::new(parent, root))?;
    // Unitless nonzero sizes are the SVG presentation/configuration legacy, not valid HTML CSS.
    if !svg_unitless && size != 0.0 {
        let mut parser = Parser::new(value);
        if matches!(parser.next(), Ok(Token::Number { .. })) {
            return None;
        }
    }
    (size <= MAX_CSS_NUMERIC_VALUE).then_some(size)
}

fn resolve_inherited_text_value(
    value: Option<&Arc<str>>,
    parent: &Arc<str>,
    initial: &str,
) -> Arc<str> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Arc::clone(parent);
    };
    if value.eq_ignore_ascii_case("inherit") || value.eq_ignore_ascii_case("unset") {
        Arc::clone(parent)
    } else if value.eq_ignore_ascii_case("initial") {
        initial.into()
    } else {
        Arc::clone(value)
    }
}

fn resolve_optional_text_value(
    value: Option<&Arc<str>>,
    parent: Option<&Arc<str>>,
) -> Option<Arc<str>> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return parent.cloned();
    };
    if value.eq_ignore_ascii_case("inherit") || value.eq_ignore_ascii_case("unset") {
        parent.cloned()
    } else if value.eq_ignore_ascii_case("initial") {
        None
    } else {
        Some(Arc::clone(value))
    }
}

fn resolve_white_space(value: Option<&str>, parent: HtmlWhiteSpace) -> HtmlWhiteSpace {
    let Some(value) = value else { return parent };
    match value.trim().to_ascii_lowercase().as_str() {
        "inherit" | "unset" => parent,
        "initial" => HtmlWhiteSpace::default(),
        value => HtmlWhiteSpace::from_css_value(value).unwrap_or(parent),
    }
}

fn resolve_optional_color(value: Option<&Arc<str>>, parent: Option<&Arc<str>>) -> Option<Arc<str>> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return parent.cloned();
    };
    if value.eq_ignore_ascii_case("inherit") || value.eq_ignore_ascii_case("unset") {
        parent.cloned()
    } else if value.eq_ignore_ascii_case("initial") {
        Some(DEFAULT_COLOR.into())
    } else if value.eq_ignore_ascii_case("currentcolor") {
        Some(parent.cloned().unwrap_or_else(|| DEFAULT_COLOR.into()))
    } else {
        Some(Arc::clone(value))
    }
}

fn effective_html_text_paint(style: &ResolvedStyle) -> &str {
    style.color.as_deref().unwrap_or(&style.fill)
}

fn resolve_background(value: Option<&Arc<str>>, parent: Option<&Arc<str>>) -> Option<Arc<str>> {
    let value = value.filter(|value| !value.is_empty())?;
    if value.eq_ignore_ascii_case("initial") || value.eq_ignore_ascii_case("unset") {
        None
    } else if value.eq_ignore_ascii_case("inherit") {
        parent.cloned()
    } else {
        Some(Arc::clone(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;

    #[test]
    fn fallback_viewport_resets_only_its_emitted_typography() {
        let mut checkpoint = || Ok::<(), Infallible>(());
        let mut selector_limit = |_, _| Ok::<(), Infallible>(());
        for (declarations, permitted) in [
            ("font-family:Arial;font-size:16px", true),
            ("font-size:99px!important", false),
            ("font-family:Arial!important", false),
            ("width:1px", false),
            ("overflow:hidden", false),
        ] {
            let source = format!("<svg><style>#diagram svg{{{declarations}}}</style></svg>");
            let mut cascade =
                CascadeIndex::new(&source, &mut checkpoint, &mut selector_limit).unwrap();
            let root =
                CascadeIndex::source_element("<svg id='diagram'>", Namespace::Svg, &mut checkpoint)
                    .unwrap();
            assert_eq!(
                cascade
                    .permits_in_place_fallback(
                        &[root],
                        "<svg width='120' height='24' style='font-family:Cousine;font-size:16px'><text style='font-family:Cousine;font-size:16px'>Label</text></svg>",
                        &mut checkpoint,
                        &mut selector_limit,
                    )
                    .unwrap(),
                permitted,
                "{declarations}"
            );
        }
    }

    #[test]
    fn derived_tspan_styles_preserve_authored_cascade_for_best_effort_exports() {
        let mut checkpoint = || Ok::<(), Infallible>(());
        let mut selector_limit = |_, _| Ok::<(), Infallible>(());
        let mut cascade = CascadeIndex::new(
            "<svg><style>tspan{font-size:64px;opacity:0;stroke:red}</style></svg>",
            &mut checkpoint,
            &mut selector_limit,
        )
        .unwrap();
        let fragment = "<g><text><tspan style='font-size:16px!important;opacity:1!important;stroke:none!important'>Alpha</tspan></text></g>";
        assert!(
            cascade
                .permits_in_place_fallback(&[], fragment, &mut checkpoint, &mut selector_limit)
                .unwrap()
        );
        let mut important = CascadeIndex::new(
            "<svg><style>tspan{font-size:64px!important}</style></svg>",
            &mut checkpoint,
            &mut selector_limit,
        )
        .unwrap();
        assert!(
            important
                .inline_text_css_residual(&[], fragment, &mut checkpoint, &mut selector_limit)
                .unwrap(),
            "keep the authored inline cascade even when the backend reports an important-style residual"
        );
        assert!(
            !cascade
                .inline_text_css_residual(&[], fragment, &mut checkpoint, &mut selector_limit)
                .unwrap()
        );
        let unsafe_fragment = fragment.replace("opacity:1!important", "opacity:1");
        assert!(
            !cascade
                .permits_in_place_fallback(
                    &[],
                    &unsafe_fragment,
                    &mut checkpoint,
                    &mut selector_limit
                )
                .unwrap()
        );
    }

    #[test]
    fn marker_id_suffix_rules_do_not_reject_unrelated_rich_text() {
        let mut checkpoint = || Ok::<(), Infallible>(());
        let mut selector_limit = |_, _| Ok::<(), Infallible>(());
        let mut cascade = CascadeIndex::new("<svg><style>defs [id$='-barbEnd']{stroke-width:2px}[id$='-dependencyStart']{fill:red}</style></svg>", &mut checkpoint, &mut selector_limit).unwrap();
        assert!(!cascade.budget.projection_unbounded);
        assert!(!cascade.inline_text_css_residual(&[], "<defs><g id='label-definition'><text><tspan style='fill:black!important'>Alpha</tspan></text></g></defs>", &mut checkpoint, &mut selector_limit).unwrap());
        for (id, expected) in [
            ("diagram-barbEnd", true),
            ("diagram-label", false),
            ("", false),
        ] {
            let element = CascadeIndex::source_element(
                &format!("<path id='{id}'/>"),
                Namespace::Svg,
                &mut checkpoint,
            )
            .unwrap();
            let selector = AttributeSelector {
                name: "id".to_string(),
                matcher: AttributeMatcher::Suffix("-barbEnd".to_string()),
            };
            assert_eq!(attribute_selector_matches(&selector, &element), expected);
        }
    }

    #[test]
    fn fallback_paint_fragments_preserve_importance_and_reject_external_urls() {
        let mut checkpoint = || Ok(());
        let local = parse_declarations_with_limit(
            "clip-path:url(#clip)!important;mask:url('#mask');filter:url(#shadow);fill:blue",
            MAX_SELECTOR_DECLARATIONS_PER_RULE,
            &mut checkpoint,
        )
        .unwrap();
        assert!(!local.unparsed);
        assert_eq!(local.declarations.len(), 4);
        assert_eq!(local.declarations[0].property, "clip-path");
        assert_eq!(local.declarations[0].value.as_ref(), "url(#clip)");
        assert!(local.declarations[0].important);
        assert_eq!(local.declarations[1].value.as_ref(), "url('#mask')");
        assert!(!local.declarations[1].important);
        assert_eq!(local.declarations[2].value.as_ref(), "url(#shadow)");
        for external in [
            "clip-path:url(https://example.test/paint.svg#clip)",
            "mask:url('../paint.svg#mask')!important",
            "filter:url(data:image/svg+xml;base64,AAAA)",
            "filter:url(#)",
            "filter:url(#shadow) trailing",
            "fill:url(#paint)",
        ] {
            let rejected = parse_declarations_with_limit(
                external,
                MAX_SELECTOR_DECLARATIONS_PER_RULE,
                &mut checkpoint,
            )
            .unwrap();
            assert!(rejected.unparsed, "{external}");
            assert!(rejected.declarations.is_empty(), "{external}");
        }
    }

    #[test]
    fn duplicate_id_selector_with_parsed_typography_blocks_local_projection() {
        let mut checkpoint = || Ok::<(), Infallible>(());
        let mut selector_limit = |_, _| Ok::<(), Infallible>(());
        for declaration in ["font-size:99px!important", "--custom-size:99px"] {
            let source =
                format!("<svg><style>#ancestor#ancestor text{{{declaration}}}</style></svg>");
            let mut cascade =
                CascadeIndex::new(&source, &mut checkpoint, &mut selector_limit).unwrap();
            let ancestor =
                CascadeIndex::source_element("<g id='ancestor'/>", Namespace::Svg, &mut checkpoint)
                    .unwrap();
            assert_eq!(
                cascade
                    .permits_in_place_fallback(
                        &[ancestor],
                        "<text>Label</text>",
                        &mut checkpoint,
                        &mut selector_limit
                    )
                    .unwrap(),
                declaration.starts_with("--"),
                "ordinary declarations outside the matcher must protect projection"
            );
        }
    }

    #[test]
    fn text_fragment_boundaries_use_the_nearest_common_ancestor_white_space() {
        let mut checkpoint = || Ok::<(), Infallible>(());
        let mut selector_limit = |_, _| Ok::<(), Infallible>(());
        let mut cascade =
            CascadeIndex::new("<svg/>", &mut checkpoint, &mut selector_limit).unwrap();
        let resolved = cascade
            .resolve_foreign_object(
                &[],
                "<foreignObject/>",
                "<div style='white-space:normal'><span style='white-space:nowrap'>中文</span><!-- adjacent --><span style='white-space:normal'>中文</span><br/>中</div><div style='white-space:nowrap'><span style='white-space:normal'>文</span><span style='white-space:normal'>文</span></div>",
                &mut checkpoint,
                &mut selector_limit,
            )
            .unwrap();
        let boundaries = resolved
            .fragments
            .iter()
            .filter_map(|fragment| match fragment {
                HtmlTextFragment::Text {
                    white_space,
                    boundary_white_space,
                    ..
                } => Some((*white_space, *boundary_white_space)),
                HtmlTextFragment::HardBreak(_) | HtmlTextFragment::BlockBoundary => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            boundaries,
            vec![
                (HtmlWhiteSpace::Nowrap, None),
                (HtmlWhiteSpace::Normal, Some((2, HtmlWhiteSpace::Normal))),
                (HtmlWhiteSpace::Normal, None),
                (HtmlWhiteSpace::Normal, None),
                (HtmlWhiteSpace::Normal, Some((2, HtmlWhiteSpace::Nowrap))),
            ]
        );
    }

    #[test]
    fn html_emphasis_and_relative_weights_resolve_before_source_ancestry_is_flattened() {
        for (css, parent, markup, expected_weight, expected_style) in [
            ("", "font-weight:100", "<strong>A</strong>", "400", None),
            (
                "",
                "font-weight:400",
                "<b><strong>A</strong></b>",
                "900",
                None,
            ),
            ("", "font-weight:600", "<b>A</b>", "900", None),
            (
                "",
                "font-weight:700",
                "<span style='font-weight:lighter'>A</span>",
                "400",
                None,
            ),
            (
                "",
                "font-weight:100",
                "<span style='font-weight:bolder'><span style='font-weight:bolder'>A</span></span>",
                "700",
                None,
            ),
            (
                "",
                "font-weight:700",
                "<b style='font-weight:inherit'>A</b>",
                "700",
                None,
            ),
            (
                "",
                "font-weight:700",
                "<b style='font-weight:normal'>A</b>",
                "normal",
                None,
            ),
            (
                "",
                "font-weight:700",
                r"<b style='font-weight:\69nitial'>A</b>",
                "normal",
                None,
            ),
            (
                "strong{font-weight:inherit!important}",
                "font-weight:600",
                "<strong style='font-weight:100'>A</strong>",
                "600",
                None,
            ),
            (
                "",
                "font-weight:400;font-style:oblique",
                "<em>A</em>",
                "400",
                Some("italic"),
            ),
            (
                "",
                "font-weight:400;font-style:oblique",
                "<i>A</i>",
                "400",
                Some("italic"),
            ),
            (
                "",
                "font-weight:400;font-style:oblique",
                "<em style='font-style:inherit'>A</em>",
                "400",
                Some("oblique"),
            ),
        ] {
            let mut checkpoint = || Ok::<(), Infallible>(());
            let mut selector_limit = |_, _| Ok::<(), Infallible>(());
            let mut cascade = CascadeIndex::new(
                &format!("<svg><style>{css}</style></svg>"),
                &mut checkpoint,
                &mut selector_limit,
            )
            .unwrap();
            let resolved = cascade
                .resolve_foreign_object(
                    &[],
                    "<foreignObject/>",
                    &format!("<div style='{parent}'>{markup}</div>"),
                    &mut checkpoint,
                    &mut selector_limit,
                )
                .unwrap();
            let typography = resolved
                .fragments
                .iter()
                .find_map(|fragment| match fragment {
                    HtmlTextFragment::Text { typography, .. } => Some(typography),
                    HtmlTextFragment::HardBreak(_) | HtmlTextFragment::BlockBoundary => None,
                })
                .expect("label text");
            assert_eq!(
                typography.font_weight.as_deref().unwrap_or("normal"),
                expected_weight,
                "{parent}/{markup}"
            );
            assert_eq!(
                typography.font_style.as_deref(),
                expected_style,
                "{parent}/{markup}"
            );
        }
    }

    #[test]
    fn html_size_elements_apply_parent_relative_defaults_below_authored_font_sizes() {
        for (css, markup, expected) in [
            ("", "<big><big><big>A</big></big></big>", 41.472),
            ("", "<small><small>A</small></small>", 24.0 / 1.44),
            ("", "<big><small>A</small></big>", 24.0),
            ("", "<big style='font-size:inherit'>A</big>", 24.0),
            ("", "<small style='font-size:18px'>A</small>", 18.0),
            ("big{font-size:18px}", "<big>A</big>", 18.0),
        ] {
            let mut checkpoint = || Ok::<(), Infallible>(());
            let mut selector_limit = |_, _| Ok::<(), Infallible>(());
            let mut cascade = CascadeIndex::new(
                &format!("<svg><style>{css}</style></svg>"),
                &mut checkpoint,
                &mut selector_limit,
            )
            .unwrap();
            let resolved = cascade
                .resolve_foreign_object(
                    &[],
                    "<foreignObject/>",
                    &format!("<div style='font-size:24px'>{markup}</div>"),
                    &mut checkpoint,
                    &mut selector_limit,
                )
                .unwrap();
            let sizes: Vec<_> = resolved
                .fragments
                .iter()
                .filter_map(|fragment| match fragment {
                    HtmlTextFragment::Text { typography, .. } => Some(typography.font_size),
                    HtmlTextFragment::HardBreak(_) | HtmlTextFragment::BlockBoundary => None,
                })
                .collect();
            assert_eq!(sizes.len(), 1);
            assert!((sizes[0] - expected).abs() < 1e-9, "{markup}: {sizes:?}");
        }
    }

    #[test]
    fn fallback_font_sizes_share_the_measurement_scalar_context() {
        let context = CssFontSizeContext::new(24.0, 18.0);
        for value in [
            "0px",
            "0em",
            "0%",
            "xx-small",
            "x-small",
            "small",
            "medium",
            "large",
            "x-large",
            "xx-large",
            "smaller",
            "larger",
            "24pt",
            "2pc",
            "1in",
            "2.54cm",
            "25.4mm",
            "101.6q",
            "1.5em",
            "125%",
            "1.5rem",
            r"24p\74",
            r"\6c arge",
        ] {
            assert_eq!(
                resolve_font_size(Some(value), 24.0, 18.0, false),
                resolve_mermaid_font_size_px(value, context),
                "{value}"
            );
            assert!(is_admitted_value("font-size", value, false), "{value}");
        }
        assert_eq!(resolve_font_size(Some("1em"), 0.0, 18.0, false), Some(0.0));
        assert_eq!(
            resolve_font_size(Some("1rem"), 0.0, 18.0, false),
            Some(18.0)
        );
        assert_eq!(resolve_font_size(Some("32"), 24.0, 18.0, true), Some(32.0));
        assert_eq!(resolve_font_size(Some("32"), 24.0, 18.0, false), None);
        for invalid in [
            "-1px",
            "-24pt",
            "-1e-1000px",
            "24fr",
            "calc(24px)",
            "24px trailing",
        ] {
            assert_eq!(
                resolve_font_size(Some(invalid), 24.0, 18.0, false),
                None,
                "{invalid}"
            );
        }
    }

    #[test]
    fn rich_text_leaves_share_inherited_and_rule_owned_font_payloads() {
        let family = "Shared family ".repeat(256);
        let html = format!(
            "<div style='font-family:{family}'>{}</div>",
            "<span>Alpha</span><b>Beta</b>".repeat(128)
        );
        let mut checkpoint = || Ok::<(), Infallible>(());
        let mut selector_limit = |_, _| Ok::<(), Infallible>(());
        for (stylesheet, html) in [
            ("<svg/>".to_string(), html),
            (
                format!("<svg><style>span,b{{font-family:{family}}}</style></svg>"),
                format!("<div>{}</div>", "<span>Alpha</span><b>Beta</b>".repeat(128)),
            ),
        ] {
            let mut cascade =
                CascadeIndex::new(&stylesheet, &mut checkpoint, &mut selector_limit).unwrap();
            let resolved = cascade
                .resolve_foreign_object(
                    &[],
                    "<foreignObject/>",
                    &html,
                    &mut checkpoint,
                    &mut selector_limit,
                )
                .unwrap();
            let families = resolved
                .fragments
                .iter()
                .filter_map(|fragment| match fragment {
                    HtmlTextFragment::Text { typography, .. } => Some(&typography.font_family),
                    HtmlTextFragment::HardBreak(_) | HtmlTextFragment::BlockBoundary => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(families.len(), 256);
            assert!(
                families
                    .iter()
                    .all(|family| Arc::ptr_eq(families[0], family)),
                "one source font payload must serve every styled leaf"
            );
        }
    }

    #[test]
    fn collapsed_text_leaves_keep_each_boundary_common_ancestor_depth() {
        let mut checkpoint = || Ok::<(), Infallible>(());
        let mut selector_limit = |_, _| Ok::<(), Infallible>(());
        for (parent_mode, child_mode) in [
            (HtmlWhiteSpace::Normal, HtmlWhiteSpace::Nowrap),
            (HtmlWhiteSpace::Nowrap, HtmlWhiteSpace::Normal),
        ] {
            let mut cascade =
                CascadeIndex::new("<svg/>", &mut checkpoint, &mut selector_limit).unwrap();
            let (parent_css, child_css) = if parent_mode == HtmlWhiteSpace::Normal {
                ("normal", "nowrap")
            } else {
                ("nowrap", "normal")
            };
            let html = format!(
                "<div style='white-space:{parent_css}'><span style='white-space:{child_css}'>中 <i> </i><b> </b><em> </em></span><span style='white-space:normal'>文</span></div>"
            );
            let resolved = cascade
                .resolve_foreign_object(
                    &[],
                    "<foreignObject/>",
                    &html,
                    &mut checkpoint,
                    &mut selector_limit,
                )
                .unwrap();
            let boundaries = resolved
                .fragments
                .iter()
                .filter_map(|fragment| match fragment {
                    HtmlTextFragment::Text {
                        boundary_white_space,
                        ..
                    } => Some(*boundary_white_space),
                    HtmlTextFragment::HardBreak(_) | HtmlTextFragment::BlockBoundary => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                boundaries,
                vec![
                    None,
                    Some((3, child_mode)),
                    Some((3, child_mode)),
                    Some((3, child_mode)),
                    Some((2, parent_mode)),
                ]
            );
        }
    }

    #[test]
    fn white_space_cascade_respects_importance_inheritance_and_initial_values() {
        let mut checkpoint = || Ok::<(), Infallible>(());
        let mut selector_limit = |_, _| Ok::<(), Infallible>(());
        let mut cascade = CascadeIndex::new(
            "<svg><style>.outer{white-space:break-spaces}.collapse{white-space:normal!important}</style></svg>",
            &mut checkpoint,
            &mut selector_limit,
        )
        .unwrap();
        let resolved = cascade
            .resolve_foreign_object(
                &[],
                "<foreignObject/>",
                "<div class='outer'>  <span class='collapse' style='white-space:pre-wrap'>a   b</span><span style='white-space:inherit'> z </span><span style='white-space:unset'>u</span><span style='white-space:initial'>i</span><span style='white-space:pre;white-space:invalid'>p</span><BR data-x='1'/> \n</div>",
                &mut checkpoint,
                &mut selector_limit,
            )
            .unwrap();
        let text = resolved
            .fragments
            .iter()
            .filter_map(|fragment| match fragment {
                HtmlTextFragment::Text {
                    text, white_space, ..
                } => Some((text.as_str(), *white_space)),
                HtmlTextFragment::HardBreak(_) | HtmlTextFragment::BlockBoundary => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            text,
            vec![
                ("  ", HtmlWhiteSpace::BreakSpaces),
                ("a   b", HtmlWhiteSpace::Normal),
                (" z ", HtmlWhiteSpace::BreakSpaces),
                ("u", HtmlWhiteSpace::BreakSpaces),
                ("i", HtmlWhiteSpace::Normal),
                ("p", HtmlWhiteSpace::Pre),
                (" \n", HtmlWhiteSpace::BreakSpaces),
            ]
        );
        assert_eq!(
            resolved
                .fragments
                .iter()
                .filter(|fragment| matches!(fragment, HtmlTextFragment::HardBreak(_)))
                .count(),
            1
        );
    }

    #[test]
    fn list_items_keep_semantics_with_optional_end_tags_and_exhausted_css() {
        let html = "<ol reversed><li>Four<li value='8'><b>Eight</li><li></li><li><br/>Six</ol><ul><li>One<li>Two</ul>After";
        for exhausted in [false, true] {
            let mut checkpoint = || Ok::<(), Infallible>(());
            let mut limit = |_, _| Ok::<(), Infallible>(());
            let mut cascade = CascadeIndex::new("<svg/>", &mut checkpoint, &mut limit).unwrap();
            cascade.budget.matching_exhausted = exhausted;
            let result = cascade
                .resolve_foreign_object(&[], "<foreignObject/>", html, &mut checkpoint, &mut limit)
                .unwrap();
            let leaves = result
                .fragments
                .iter()
                .filter_map(|fragment| match fragment {
                    HtmlTextFragment::Text { text, .. } => Some(text.as_str()),
                    HtmlTextFragment::HardBreak(_) => Some("BR"),
                    HtmlTextFragment::BlockBoundary => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                leaves,
                [
                    "4.\u{a0}",
                    "Four",
                    "8.\u{a0}",
                    "Eight",
                    "6.\u{a0}",
                    "BR",
                    "Six",
                    "•\u{a0}",
                    "One",
                    "•\u{a0}",
                    "Two",
                    "After"
                ],
                "{exhausted}"
            );
        }
    }

    #[test]
    fn repeated_text_leaves_do_not_recharge_their_computed_ancestry() {
        let mut checkpoint = || Ok::<(), &'static str>(());
        let mut selector_limit = |_, _| Err("selector budget exceeded");
        let mut cascade =
            CascadeIndex::new("<svg/>", &mut checkpoint, &mut selector_limit).unwrap();
        let foreign_object =
            CascadeIndex::source_element("<foreignObject/>", Namespace::Svg, &mut checkpoint)
                .unwrap();
        let div = CascadeIndex::source_element("<div>", Namespace::Xhtml, &mut checkpoint).unwrap();
        cascade.budget.match_work =
            MAX_SELECTOR_MATCH_WORK - foreign_object.selector_weight - div.selector_weight;
        let html = format!("<div>{}</div>", "a<br/>".repeat(128));
        let resolved = cascade
            .resolve_foreign_object(
                &[],
                "<foreignObject/>",
                &html,
                &mut checkpoint,
                &mut selector_limit,
            )
            .unwrap();
        assert_eq!(
            resolved
                .fragments
                .iter()
                .filter(|fragment| !matches!(fragment, HtmlTextFragment::BlockBoundary))
                .count(),
            256
        );
        assert_eq!(cascade.budget.match_work, MAX_SELECTOR_MATCH_WORK);
    }

    #[test]
    fn best_effort_ancestry_limit_keeps_whitespace_and_explicit_breaks() {
        let mut checkpoint = || Ok::<(), Infallible>(());
        let mut observed_limit = None;
        let mut selector_limit = |actual, maximum| {
            observed_limit = Some((actual, maximum));
            Ok::<(), Infallible>(())
        };
        let mut cascade =
            CascadeIndex::new("<svg/>", &mut checkpoint, &mut selector_limit).unwrap();
        let ancestor =
            CascadeIndex::source_element("<g/>", Namespace::Svg, &mut checkpoint).unwrap();
        let ancestors = vec![ancestor; MAX_SELECTOR_ANCESTRY_DEPTH];
        let resolved = cascade
            .resolve_foreign_object(
                &ancestors,
                "<foreignObject/>",
                "<div style='white-space:pre'>  a <br class='break'/> </div>",
                &mut checkpoint,
                &mut selector_limit,
            )
            .unwrap();
        assert_eq!(
            observed_limit,
            Some((MAX_SELECTOR_ANCESTRY_DEPTH + 1, MAX_SELECTOR_ANCESTRY_DEPTH))
        );
        assert_eq!(resolved.fragments.len(), 5);
        assert!(matches!(
            &resolved.fragments[0],
            HtmlTextFragment::BlockBoundary
        ));
        assert!(matches!(
            &resolved.fragments[1],
            HtmlTextFragment::Text { text, white_space: HtmlWhiteSpace::Normal, .. } if text == "  a "
        ));
        assert!(matches!(
            resolved.fragments[2],
            HtmlTextFragment::HardBreak(_)
        ));
        assert!(matches!(
            &resolved.fragments[3],
            HtmlTextFragment::Text { text, white_space: HtmlWhiteSpace::Normal, .. } if text == " "
        ));
        assert!(matches!(
            resolved.fragments[4],
            HtmlTextFragment::BlockBoundary
        ));
        assert_eq!(resolved.typography.font_size, DEFAULT_FONT_SIZE);
    }

    #[test]
    fn selector_match_work_counts_only_referenced_attribute_values() {
        for (selector, reads_payload) in [
            ("svg .hit", false),
            ("svg[data-payload] .hit", false),
            ("svg[data-payload$=x] .hit", true),
            ("svg[data-payload~=x] .hit", true),
        ] {
            let mut work = Vec::new();
            for payload in [String::new(), "x".repeat(65_536)] {
                let mut checkpoint = || Ok::<(), Infallible>(());
                let mut selector_limit = |_, _| Ok::<(), Infallible>(());
                let mut cascade = CascadeIndex::new(
                    &format!("<svg><style>{selector}{{font-size:19px}}</style></svg>"),
                    &mut checkpoint,
                    &mut selector_limit,
                )
                .unwrap();
                let path = [
                    CascadeIndex::source_element(
                        &format!("<svg data-payload='{payload}'>"),
                        Namespace::Svg,
                        &mut checkpoint,
                    )
                    .unwrap(),
                    CascadeIndex::source_element(
                        "<span class='hit'>",
                        Namespace::Xhtml,
                        &mut checkpoint,
                    )
                    .unwrap(),
                ]
                .map(Cow::Owned);
                with_dyn_cascade_hooks(&mut checkpoint, &mut selector_limit, |cp, sl| {
                    cascade.candidate_rules_for_path(&path, cp, sl)
                })
                .unwrap();
                assert_eq!(cascade.candidates.len(), 1);
                work.push(cascade.budget.match_work);
            }
            if reads_payload {
                assert!(work[1] >= work[0] + 65_536, "{selector}: {work:?}");
            } else {
                assert_eq!(work[0], work[1], "{selector}: unread attribute payload");
            }
        }
    }

    #[test]
    fn selector_match_work_still_bounds_referenced_attribute_payloads() {
        let selector = std::iter::repeat_n("svg[data-payload$=x] .hit", 512)
            .collect::<Vec<_>>()
            .join(",");
        let mut checkpoint = || Ok::<(), &'static str>(());
        let mut selector_limit = |actual, maximum| {
            assert!(actual > maximum);
            assert_eq!(maximum, MAX_SELECTOR_MATCH_WORK);
            Err("selector budget exceeded")
        };
        let mut cascade = CascadeIndex::new(
            &format!("<svg><style>{selector}{{font-size:19px}}</style></svg>"),
            &mut checkpoint,
            &mut selector_limit,
        )
        .unwrap();
        let path = [
            CascadeIndex::source_element(
                &format!("<svg data-payload='{}'>", "x".repeat(65_536)),
                Namespace::Svg,
                &mut checkpoint,
            )
            .unwrap(),
            CascadeIndex::source_element("<span class='hit'>", Namespace::Xhtml, &mut checkpoint)
                .unwrap(),
        ]
        .map(Cow::Owned);
        assert_eq!(
            with_dyn_cascade_hooks(&mut checkpoint, &mut selector_limit, |cp, sl| {
                cascade.candidate_rules_for_path(&path, cp, sl)
            }),
            Err("selector budget exceeded")
        );
    }

    #[test]
    fn selector_attribute_accounting_observes_cancellation_after_general_admission() {
        for exhausted in [false, true] {
            let mut setup_checkpoint = || Ok::<(), &'static str>(());
            let mut selector_limit = |_, _| Err("selector budget exceeded");
            let mut cascade = CascadeIndex::new(
                "<svg><style>svg[data-payload$=x] .hit{font-size:19px}</style></svg>",
                &mut setup_checkpoint,
                &mut selector_limit,
            )
            .unwrap();
            let path = [
                CascadeIndex::source_element(
                    "<svg data-payload='x'>",
                    Namespace::Svg,
                    &mut setup_checkpoint,
                )
                .unwrap(),
                CascadeIndex::source_element(
                    "<span class='hit'>",
                    Namespace::Xhtml,
                    &mut setup_checkpoint,
                )
                .unwrap(),
            ]
            .map(Cow::Owned);
            if exhausted {
                cascade.budget.match_work = MAX_SELECTOR_MATCH_WORK;
            }
            let mut checkpoints = 0usize;
            let result = with_dyn_cascade_hooks(
                &mut || {
                    checkpoints += 1;
                    Err("cancelled")
                },
                &mut selector_limit,
                |cp, sl| cascade.candidate_rules_for_path(&path, cp, sl),
            );
            if exhausted {
                assert_eq!(result, Err("selector budget exceeded"));
                assert_eq!(checkpoints, 0, "reject before attribute accounting");
            } else {
                assert_eq!(result, Err("cancelled"));
                assert_eq!(checkpoints, 1);
            }
        }
    }

    #[test]
    fn selector_match_work_budget_accepts_the_boundary_and_rejects_the_next_unit() {
        let mut budget = SelectorBudget::default();
        let mut ignore_limit = |_, _| Ok(());
        assert!(
            budget
                .charge_match_work(MAX_SELECTOR_MATCH_WORK, &mut ignore_limit)
                .unwrap()
        );

        let mut observed = None;
        assert!(
            !budget
                .charge_match_work(1, &mut |actual, maximum| {
                    observed = Some((actual, maximum));
                    Ok(())
                })
                .unwrap()
        );
        assert_eq!(
            observed,
            Some((MAX_SELECTOR_MATCH_WORK + 1, MAX_SELECTOR_MATCH_WORK))
        );
    }

    #[test]
    fn selector_ancestry_budget_accepts_the_boundary_and_rejects_the_next_level() {
        let mut budget = SelectorBudget::default();
        let mut ignore_limit = |_, _| Ok(());
        assert!(
            budget
                .check_ancestry_depth(MAX_SELECTOR_ANCESTRY_DEPTH, &mut ignore_limit)
                .unwrap()
        );

        let mut observed = None;
        assert!(
            !budget
                .check_ancestry_depth(MAX_SELECTOR_ANCESTRY_DEPTH + 1, &mut |actual, maximum| {
                    observed = Some((actual, maximum));
                    Ok(())
                },)
                .unwrap()
        );
        assert_eq!(
            observed,
            Some((MAX_SELECTOR_ANCESTRY_DEPTH + 1, MAX_SELECTOR_ANCESTRY_DEPTH,))
        );
    }

    #[test]
    fn selector_budget_reports_checked_add_overflow_without_wrapping() {
        let mut used = usize::MAX - 1;
        let mut exhausted = false;
        let mut observed = None;
        assert!(
            !checked_charge(
                &mut used,
                &mut exhausted,
                2,
                usize::MAX - 1,
                &mut |actual, maximum| {
                    observed = Some((actual, maximum));
                    Ok(())
                },
            )
            .unwrap()
        );
        assert_eq!(observed, Some((usize::MAX, usize::MAX - 1)));
        assert_eq!(used, usize::MAX - 1);
        assert!(exhausted);
    }

    #[test]
    fn selector_component_floor_also_bounds_unadmitted_branches() {
        let selector = std::iter::repeat_n("a:", 33).collect::<Vec<_>>().join(" ");
        let mut checkpoint = || Ok(());
        let parsed = parse_branch(&selector, &mut checkpoint).unwrap();
        assert!(matches!(parsed, BranchParse::LimitExceeded(65)));
    }

    #[test]
    fn unadmitted_selector_validation_rejects_trailing_operators() {
        for selector in [
            "span:",
            "span::",
            ".a +",
            ".a + > .b",
            ".a ~",
            ".a |",
            ".a ||",
            "a | b",
            "a| b",
            "a |b",
            "span:hover [data-tags^=]",
        ] {
            assert!(
                !validate_unadmitted_selector(selector),
                "malformed selector should fail closed: {selector}"
            );
        }
    }

    #[test]
    fn unadmitted_selector_validation_accepts_supported_css_shapes_without_admitting_them() {
        for selector in [
            ":root",
            "span:hover",
            "span::before",
            ":not(&)",
            ".a + .b",
            ".a ~ .b",
            "svg|a",
            "*|span",
            "a||b",
            "[data-tags^=choice]",
        ] {
            assert!(
                validate_unadmitted_selector(selector),
                "valid unsupported selector should remain ignorable: {selector}"
            );
        }
    }

    #[test]
    fn stylesheet_parser_strips_a_cdata_prefix_even_without_a_suffix() {
        let mut rules = Vec::new();
        let mut source_order = 0usize;
        let mut budget = SelectorBudget::default();
        let mut checkpoint = || Ok(());
        let mut selector_limit = |_, _| Ok(());

        assert!(
            parse_stylesheet(
                "<![CDATA[.nodeLabel{font-size:13px}",
                &mut rules,
                &mut source_order,
                &mut budget,
                &mut checkpoint,
                &mut selector_limit,
            )
            .unwrap()
        );
        assert_eq!(rules.len(), 1);
    }

    #[test]
    fn source_attributes_decode_xml_entities_exactly_once() {
        let mut checkpoint = || Ok::<(), Infallible>(());
        let element = CascadeIndex::source_element(
            r#"<g id="A&amp;amp;B" class="a&#32;b" style="font-family:&quot;A&amp;B&quot;,monospace;"/>"#,
            Namespace::Svg,
            &mut checkpoint,
        ).unwrap();
        assert_eq!(element.id.as_deref(), Some("A&amp;B"));
        assert!(element.classes.contains("a") && element.classes.contains("b"));
        assert_eq!(
            element.attributes["style"].as_deref(),
            Some("font-family:\"A&B\",monospace;")
        );
    }
}
