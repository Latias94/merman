use std::collections::{HashMap, HashSet};

use cssparser::{
    AtRuleParser, CowRcStr, Delimiter, ParseError, ParseErrorKind, Parser, ParserState,
    QualifiedRuleParser, StyleSheetParser, Token, parse_important,
};
use svgtypes::{FilterValue, FilterValueListParser, FuncIRI, Paint};

use crate::Result;
use crate::svg_css::{CssResourceUrl, visit_css_resource_urls};

const MAX_STYLESHEET_NESTING_DEPTH: u8 = 64;
const CHECKPOINT_STRIDE: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum PaintInheritance {
    #[default]
    Absent,
    Inherit,
    Cleared,
    ContextPaint,
    Pattern(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(super) enum SvgStyleTag {
    Svg,
    G,
    A,
    Switch,
    Defs,
    Symbol,
    Use,
    Rect,
    Circle,
    Ellipse,
    Line,
    Polyline,
    Polygon,
    Path,
    Text,
    Tspan,
    TextPath,
    Image,
    Mask,
    ClipPath,
    Filter,
    FeImage,
    Pattern,
    Marker,
    Other,
}

impl SvgStyleTag {
    pub(super) fn from_local_name(name: &str, is_svg: bool) -> Self {
        if !is_svg {
            return Self::Other;
        }
        Self::from_selector_tag(name)
    }

    pub(super) fn from_selector_tag(name: &str) -> Self {
        match name {
            "svg" => Self::Svg,
            "g" => Self::G,
            "a" => Self::A,
            "switch" => Self::Switch,
            "defs" => Self::Defs,
            "symbol" => Self::Symbol,
            "use" => Self::Use,
            "rect" => Self::Rect,
            "circle" => Self::Circle,
            "ellipse" => Self::Ellipse,
            "line" => Self::Line,
            "polyline" => Self::Polyline,
            "polygon" => Self::Polygon,
            "path" => Self::Path,
            "text" => Self::Text,
            "tspan" => Self::Tspan,
            "textPath" => Self::TextPath,
            "image" => Self::Image,
            "mask" => Self::Mask,
            "clipPath" => Self::ClipPath,
            "filter" => Self::Filter,
            "feImage" => Self::FeImage,
            "pattern" => Self::Pattern,
            "marker" => Self::Marker,
            _ => Self::Other,
        }
    }
}

pub(super) type FilterTargetList = Vec<(String, usize)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum EffectDeclaration<T> {
    Inherit,
    Value(T),
}

/// Conservative union of all SVG reference and inheritance declarations observed in a
/// CSS declaration list (inline `style` or stylesheet rule block).
///
/// Property names are matched case-sensitively to align with `usvg`'s `AId::from_str`.
/// No inline or stylesheet declaration can erase an active `url(#...)` or `inherit` reference
/// or clear inherited ancestor pattern paint.
#[derive(Clone, Debug, Default)]
pub(super) struct StyleReferenceDeclarations {
    pub(super) masks: Vec<String>,
    pub(super) inherits_mask: bool,
    pub(super) clip_paths: Vec<String>,
    pub(super) inherits_clip_path: bool,
    pub(super) filters: FilterTargetList,
    pub(super) inherits_filter: bool,
    pub(super) fill_patterns: Vec<String>,
    pub(super) inherits_fill: bool,
    pub(super) stroke_patterns: Vec<String>,
    pub(super) inherits_stroke: bool,
    pub(super) uses_context_paint: bool,
}

impl StyleReferenceDeclarations {
    pub(super) fn has_any_relevant_declaration(&self) -> bool {
        !self.masks.is_empty()
            || self.inherits_mask
            || !self.clip_paths.is_empty()
            || self.inherits_clip_path
            || !self.filters.is_empty()
            || self.inherits_filter
            || !self.fill_patterns.is_empty()
            || self.inherits_fill
            || !self.stroke_patterns.is_empty()
            || self.inherits_stroke
            || self.uses_context_paint
    }
}

pub(super) fn is_css_inherit(value: &str) -> bool {
    let mut parser = Parser::new(value);
    parser
        .expect_ident()
        .is_ok_and(|ident| ident.eq_ignore_ascii_case("inherit"))
        && parser.is_exhausted()
}

pub(super) fn is_css_context_paint(value: &str) -> bool {
    let mut parser = Parser::new(value);
    parser.expect_ident().is_ok_and(|ident| {
        ident.eq_ignore_ascii_case("context-fill") || ident.eq_ignore_ascii_case("context-stroke")
    })
}

pub(super) fn parse_func_iri_fragment(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    if let Ok(iri) = FuncIRI::from_str(trimmed) {
        return Some(iri.0.to_owned());
    }
    first_css_fragment(trimmed)
}

pub(super) fn parse_paint_inheritance(value: &str) -> PaintInheritance {
    let trimmed = value.trim();
    if is_css_inherit(trimmed) {
        return PaintInheritance::Inherit;
    }
    if is_css_context_paint(trimmed) {
        return PaintInheritance::ContextPaint;
    }
    if let Ok(Paint::FuncIRI(id, _)) = Paint::from_str(trimmed) {
        return PaintInheritance::Pattern(id.to_owned());
    }
    if let Some(fragment) = first_css_fragment(trimmed) {
        return PaintInheritance::Pattern(fragment);
    }
    PaintInheritance::Cleared
}

fn first_css_fragment(value: &str) -> Option<String> {
    let mut found = None;
    let _ = visit_css_resource_urls(value, |url| {
        if found.is_none()
            && let CssResourceUrl::SameDocumentFragment(fragment) = url
        {
            found = Some(fragment.to_owned());
        }
    });
    found
}

pub(super) fn collect_filter_url_targets(
    value: &str,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<Vec<(String, usize)>> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return Ok(Vec::new());
    }
    let mut targets: Vec<(String, usize)> = Vec::new();
    let mut index_by_id: Option<HashMap<String, usize>> = None;
    let mut saw_parse_error = false;
    for (iteration, item) in FilterValueListParser::from(trimmed).enumerate() {
        if iteration > 0 && iteration.is_multiple_of(CHECKPOINT_STRIDE) {
            checkpoint()?;
        }
        match item {
            Ok(FilterValue::Url(id)) => add_filter_target(&mut targets, &mut index_by_id, id),
            Ok(_) => {}
            Err(_) => {
                saw_parse_error = true;
                break;
            }
        }
    }
    if saw_parse_error {
        let mut css_targets: Vec<(String, usize)> = Vec::new();
        let mut css_index: Option<HashMap<String, usize>> = None;
        let _ = visit_css_resource_urls(trimmed, |url| {
            if let CssResourceUrl::SameDocumentFragment(fragment) = url {
                add_filter_target(&mut css_targets, &mut css_index, fragment);
            }
        });
        for (id, count) in css_targets {
            merge_filter_target_max(&mut targets, &mut index_by_id, &id, count);
        }
    }
    Ok(targets)
}

fn add_filter_target(
    targets: &mut Vec<(String, usize)>,
    index_by_id: &mut Option<HashMap<String, usize>>,
    id: &str,
) {
    if let Some(map) = index_by_id.as_mut() {
        if let Some(&slot) = map.get(id) {
            targets[slot].1 = targets[slot].1.saturating_add(1);
            return;
        }
        let slot = targets.len();
        targets.push((id.to_owned(), 1));
        map.insert(id.to_owned(), slot);
        return;
    }
    if let Some((_, count)) = targets.iter_mut().find(|(existing, _)| existing == id) {
        *count = count.saturating_add(1);
        return;
    }
    let slot = targets.len();
    targets.push((id.to_owned(), 1));
    if slot >= 8 {
        let mut map = HashMap::with_capacity(targets.len() * 2);
        for (idx, (existing, _)) in targets.iter().enumerate() {
            map.insert(existing.clone(), idx);
        }
        *index_by_id = Some(map);
    }
}

pub(super) fn merge_filter_target_max(
    targets: &mut Vec<(String, usize)>,
    index_by_id: &mut Option<HashMap<String, usize>>,
    id: &str,
    count: usize,
) {
    if let Some(map) = index_by_id.as_mut() {
        if let Some(&slot) = map.get(id) {
            targets[slot].1 = targets[slot].1.max(count);
            return;
        }
        let slot = targets.len();
        targets.push((id.to_owned(), count));
        map.insert(id.to_owned(), slot);
        return;
    }
    if let Some((_, existing_count)) = targets.iter_mut().find(|(existing, _)| existing == id) {
        *existing_count = (*existing_count).max(count);
        return;
    }
    let slot = targets.len();
    targets.push((id.to_owned(), count));
    if slot >= 8 {
        let mut map = HashMap::with_capacity(targets.len() * 2);
        for (idx, (existing, _)) in targets.iter().enumerate() {
            map.insert(existing.clone(), idx);
        }
        *index_by_id = Some(map);
    }
}

fn push_unique_indexed(list: &mut Vec<String>, seen: &mut Option<HashSet<String>>, value: String) {
    if let Some(set) = seen.as_mut() {
        if set.insert(value.clone()) {
            list.push(value);
        }
        return;
    }
    if list.contains(&value) {
        return;
    }
    list.push(value);
    if list.len() >= 8 {
        *seen = Some(list.iter().cloned().collect());
    }
}

pub(super) fn parse_reference_declarations(
    css: &str,
    out: &mut StyleReferenceDeclarations,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    let mut parser = Parser::new(css);
    let mut mask_seen: Option<HashSet<String>> =
        (out.masks.len() >= 8).then(|| out.masks.iter().cloned().collect());
    let mut clip_seen: Option<HashSet<String>> =
        (out.clip_paths.len() >= 8).then(|| out.clip_paths.iter().cloned().collect());
    let mut fill_seen: Option<HashSet<String>> =
        (out.fill_patterns.len() >= 8).then(|| out.fill_patterns.iter().cloned().collect());
    let mut stroke_seen: Option<HashSet<String>> =
        (out.stroke_patterns.len() >= 8).then(|| out.stroke_patterns.iter().cloned().collect());
    let mut filter_index: Option<HashMap<String, usize>> = (out.filters.len() >= 8).then(|| {
        out.filters
            .iter()
            .enumerate()
            .map(|(idx, (id, _))| (id.clone(), idx))
            .collect()
    });
    let mut decl_iteration = 0usize;
    while !parser.is_exhausted() {
        if decl_iteration > 0 && decl_iteration.is_multiple_of(CHECKPOINT_STRIDE) {
            checkpoint()?;
        }
        decl_iteration = decl_iteration.saturating_add(1);
        let mut checkpoint_error = None;
        let _ = parser.parse_until_after(Delimiter::Semicolon, |decl| {
            let Ok(property) = decl.expect_ident_cloned() else {
                return Ok::<_, ParseError<()>>(());
            };
            // Match `usvg`'s case-sensitive `AId::from_str` so uppercase property names like
            // `MASK: none` or `FILL: red` can never erase active attribute references or clear
            // inherited pattern paints.
            let kind = match property.as_ref() {
                "mask" => 0u8,
                "clip-path" => 1u8,
                "filter" => 2u8,
                "fill" => 3u8,
                "stroke" => 4u8,
                _ => return Ok(()),
            };
            if decl.expect_colon().is_err() {
                return Ok(());
            }
            let value_start = decl.position();
            let mut value_slice = decl.slice_from(value_start);
            let mut token_iter = 0usize;
            loop {
                if token_iter > 0
                    && token_iter.is_multiple_of(CHECKPOINT_STRIDE)
                    && let Err(error) = checkpoint()
                {
                    checkpoint_error = Some(error);
                    return Ok(());
                }
                token_iter = token_iter.saturating_add(1);
                if decl.try_parse(parse_important).is_ok() && decl.is_exhausted() {
                    break;
                }
                if decl.next_including_whitespace().is_err() {
                    break;
                }
                value_slice = decl.slice_from(value_start);
            }
            let raw_value = value_slice.trim();
            match kind {
                0 => {
                    if is_css_inherit(raw_value) {
                        out.inherits_mask = true;
                    } else if let Some(target) = parse_func_iri_fragment(raw_value) {
                        push_unique_indexed(&mut out.masks, &mut mask_seen, target);
                    }
                }
                1 => {
                    if is_css_inherit(raw_value) {
                        out.inherits_clip_path = true;
                    } else if let Some(target) = parse_func_iri_fragment(raw_value) {
                        push_unique_indexed(&mut out.clip_paths, &mut clip_seen, target);
                    }
                }
                2 => {
                    if is_css_inherit(raw_value) {
                        out.inherits_filter = true;
                    } else {
                        match collect_filter_url_targets(raw_value, checkpoint) {
                            Ok(targets) => {
                                for (target, count) in targets {
                                    merge_filter_target_max(
                                        &mut out.filters,
                                        &mut filter_index,
                                        &target,
                                        count,
                                    );
                                }
                            }
                            Err(error) => {
                                checkpoint_error = Some(error);
                                return Ok(());
                            }
                        }
                    }
                }
                3 => match parse_paint_inheritance(raw_value) {
                    PaintInheritance::Inherit => out.inherits_fill = true,
                    PaintInheritance::Pattern(target) => {
                        push_unique_indexed(&mut out.fill_patterns, &mut fill_seen, target);
                    }
                    PaintInheritance::ContextPaint => out.uses_context_paint = true,
                    // Inline `style="..."` must never clear inherited ancestor pattern paint.
                    PaintInheritance::Cleared | PaintInheritance::Absent => {}
                },
                4 => match parse_paint_inheritance(raw_value) {
                    PaintInheritance::Inherit => out.inherits_stroke = true,
                    PaintInheritance::Pattern(target) => {
                        push_unique_indexed(&mut out.stroke_patterns, &mut stroke_seen, target);
                    }
                    PaintInheritance::ContextPaint => out.uses_context_paint = true,
                    PaintInheritance::Cleared | PaintInheritance::Absent => {}
                },
                _ => {}
            }
            Ok(())
        });
        if let Some(error) = checkpoint_error {
            return Err(error);
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CssCombinator {
    Descendant,
    Child,
    AdjacentSibling,
    GeneralSibling,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct CssCompoundSelector {
    tag: Option<SvgStyleTag>,
    ids: Vec<String>,
    classes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CssSelectorPart {
    combinator_to_right: Option<CssCombinator>,
    compound: CssCompoundSelector,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CssSelector {
    parts: Vec<CssSelectorPart>,
}

impl CssSelector {
    fn universal() -> Self {
        Self {
            parts: vec![CssSelectorPart {
                combinator_to_right: None,
                compound: CssCompoundSelector::default(),
            }],
        }
    }

    fn subject(&self) -> &CssCompoundSelector {
        &self
            .parts
            .last()
            .expect("CSS selector has at least one compound part")
            .compound
    }
}

#[derive(Clone, Debug)]
pub(super) struct StylesheetReferenceRule {
    selectors: Vec<CssSelector>,
    pub(super) declarations: StyleReferenceDeclarations,
}

pub(super) fn collect_stylesheet_reference_rules(
    css: &str,
    out: &mut Vec<StylesheetReferenceRule>,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    parse_stylesheet_rules_at_depth(css, 0, out, checkpoint)
}

fn parse_stylesheet_rules_at_depth(
    css: &str,
    depth: u8,
    out: &mut Vec<StylesheetReferenceRule>,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    if depth > MAX_STYLESHEET_NESTING_DEPTH {
        return Ok(());
    }
    let mut parser = Parser::new(css);
    let mut rule_parser = StylesheetRefRuleParser {
        depth,
        rule_count: 0,
        out,
        checkpoint,
        error: None,
    };
    for rule in StyleSheetParser::new(&mut parser, &mut rule_parser) {
        if let Err((error, _, _)) = rule
            && matches!(error.kind, ParseErrorKind::Custom(()))
        {
            break;
        }
    }
    if let Some(error) = rule_parser.error.take() {
        return Err(error);
    }
    Ok(())
}

struct StylesheetRefRuleParser<'a> {
    depth: u8,
    rule_count: usize,
    out: &'a mut Vec<StylesheetReferenceRule>,
    checkpoint: &'a mut dyn FnMut() -> Result<()>,
    error: Option<crate::Error>,
}

impl StylesheetRefRuleParser<'_> {
    fn check_rule_budget(&mut self) -> std::result::Result<(), ParseError<()>> {
        if self.rule_count > 0
            && self.rule_count.is_multiple_of(CHECKPOINT_STRIDE)
            && let Err(error) = (self.checkpoint)()
        {
            self.error = Some(error);
            return Err(ParseError::custom(()));
        }
        self.rule_count = self.rule_count.saturating_add(1);
        Ok(())
    }

    fn consume_tokens_with_checkpoint(
        &mut self,
        input: &mut Parser<'_>,
    ) -> std::result::Result<(), ParseError<()>> {
        let mut iter = 0usize;
        while input.next_including_whitespace().is_ok() {
            if iter > 0
                && iter.is_multiple_of(CHECKPOINT_STRIDE)
                && let Err(error) = (self.checkpoint)()
            {
                self.error = Some(error);
                return Err(ParseError::custom(()));
            }
            iter = iter.saturating_add(1);
        }
        Ok(())
    }
}

impl<'i> QualifiedRuleParser<'i> for StylesheetRefRuleParser<'_> {
    type Prelude = &'i str;
    type QualifiedRule = ();
    type Error = ();

    fn parse_prelude(
        &mut self,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::Prelude, ParseError<Self::Error>> {
        self.check_rule_budget()?;
        let start = input.position();
        self.consume_tokens_with_checkpoint(input)?;
        Ok(input.slice_from(start).trim())
    }

    fn parse_block(
        &mut self,
        prelude: Self::Prelude,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::QualifiedRule, ParseError<Self::Error>> {
        let body_start = input.position();
        self.consume_tokens_with_checkpoint(input)?;
        let body = input.slice_from(body_start);
        let mut declarations = StyleReferenceDeclarations::default();
        if let Err(error) = parse_reference_declarations(body, &mut declarations, self.checkpoint) {
            self.error = Some(error);
            return Err(ParseError::custom(()));
        }
        if declarations.has_any_relevant_declaration() {
            let selectors = match parse_selector_list(prelude, self.checkpoint) {
                Ok(selectors) => selectors,
                Err(error) => {
                    self.error = Some(error);
                    return Err(ParseError::custom(()));
                }
            };
            self.out.push(StylesheetReferenceRule {
                selectors,
                declarations,
            });
        }
        Ok(())
    }
}

impl<'i> AtRuleParser<'i> for StylesheetRefRuleParser<'_> {
    type Prelude = bool;
    type AtRule = ();
    type Error = ();

    fn parse_prelude(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::Prelude, ParseError<Self::Error>> {
        self.check_rule_budget()?;
        self.consume_tokens_with_checkpoint(input)?;
        // Conditional grouping rules can wrap ordinary qualified rules.
        Ok(name.eq_ignore_ascii_case("media")
            || name.eq_ignore_ascii_case("supports")
            || name.eq_ignore_ascii_case("layer")
            || name.eq_ignore_ascii_case("scope")
            || name.eq_ignore_ascii_case("container"))
    }

    fn rule_without_block(
        &mut self,
        _prelude: Self::Prelude,
        _start: &ParserState,
    ) -> std::result::Result<Self::AtRule, ()> {
        Ok(())
    }

    fn parse_block(
        &mut self,
        recurse: Self::Prelude,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> std::result::Result<Self::AtRule, ParseError<Self::Error>> {
        let start = input.position();
        self.consume_tokens_with_checkpoint(input)?;
        if recurse {
            let nested = input.slice_from(start);
            if let Err(error) = parse_stylesheet_rules_at_depth(
                nested,
                self.depth.saturating_add(1),
                self.out,
                self.checkpoint,
            ) {
                self.error = Some(error);
                return Err(ParseError::custom(()));
            }
        }
        Ok(())
    }
}

fn parse_selector_list(
    prelude: &str,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<Vec<CssSelector>> {
    let mut parser = Parser::new(prelude);
    let mut selectors = Vec::new();
    let mut current_parts: Vec<CssSelectorPart> = Vec::new();
    let mut current_compound = CssCompoundSelector::default();
    let mut has_compound_tokens = false;
    let mut pending_combinator: Option<CssCombinator> = None;
    let mut fallback_universal = false;
    let mut iter = 0usize;

    let flush_selector = |selectors: &mut Vec<CssSelector>,
                          parts: &mut Vec<CssSelectorPart>,
                          compound: &mut CssCompoundSelector,
                          has_tokens: &mut bool,
                          pending: &mut Option<CssCombinator>,
                          universal: &mut bool| {
        if *universal {
            selectors.push(CssSelector::universal());
            parts.clear();
            *compound = CssCompoundSelector::default();
            *has_tokens = false;
            *pending = None;
            *universal = false;
            return;
        }
        if *has_tokens {
            if let Some(combinator) = pending.take()
                && let Some(prev) = parts.last_mut()
            {
                prev.combinator_to_right = Some(combinator);
            }
            parts.push(CssSelectorPart {
                combinator_to_right: None,
                compound: std::mem::take(compound),
            });
            *has_tokens = false;
        }
        if !parts.is_empty() {
            selectors.push(CssSelector {
                parts: std::mem::take(parts),
            });
        }
        *pending = None;
    };

    loop {
        if iter > 0 && iter.is_multiple_of(CHECKPOINT_STRIDE) {
            checkpoint()?;
        }
        iter = iter.saturating_add(1);
        let token = match parser.next_including_whitespace() {
            Ok(token) => token.clone(),
            Err(_) => break,
        };
        if fallback_universal {
            if matches!(token, Token::Comma) {
                flush_selector(
                    &mut selectors,
                    &mut current_parts,
                    &mut current_compound,
                    &mut has_compound_tokens,
                    &mut pending_combinator,
                    &mut fallback_universal,
                );
            }
            continue;
        }
        match token {
            Token::Comma => {
                flush_selector(
                    &mut selectors,
                    &mut current_parts,
                    &mut current_compound,
                    &mut has_compound_tokens,
                    &mut pending_combinator,
                    &mut fallback_universal,
                );
            }
            Token::WhiteSpace(_) => {
                if has_compound_tokens {
                    if let Some(combinator) = pending_combinator.take()
                        && let Some(prev) = current_parts.last_mut()
                    {
                        prev.combinator_to_right = Some(combinator);
                    }
                    current_parts.push(CssSelectorPart {
                        combinator_to_right: None,
                        compound: std::mem::take(&mut current_compound),
                    });
                    has_compound_tokens = false;
                    pending_combinator = Some(CssCombinator::Descendant);
                }
            }
            Token::Delim('>') => {
                if has_compound_tokens {
                    if let Some(combinator) = pending_combinator.take()
                        && let Some(prev) = current_parts.last_mut()
                    {
                        prev.combinator_to_right = Some(combinator);
                    }
                    current_parts.push(CssSelectorPart {
                        combinator_to_right: None,
                        compound: std::mem::take(&mut current_compound),
                    });
                    has_compound_tokens = false;
                }
                pending_combinator = Some(CssCombinator::Child);
            }
            Token::Delim('+') => {
                if has_compound_tokens {
                    if let Some(combinator) = pending_combinator.take()
                        && let Some(prev) = current_parts.last_mut()
                    {
                        prev.combinator_to_right = Some(combinator);
                    }
                    current_parts.push(CssSelectorPart {
                        combinator_to_right: None,
                        compound: std::mem::take(&mut current_compound),
                    });
                    has_compound_tokens = false;
                }
                pending_combinator = Some(CssCombinator::AdjacentSibling);
            }
            Token::Delim('~') => {
                if has_compound_tokens {
                    if let Some(combinator) = pending_combinator.take()
                        && let Some(prev) = current_parts.last_mut()
                    {
                        prev.combinator_to_right = Some(combinator);
                    }
                    current_parts.push(CssSelectorPart {
                        combinator_to_right: None,
                        compound: std::mem::take(&mut current_compound),
                    });
                    has_compound_tokens = false;
                }
                pending_combinator = Some(CssCombinator::GeneralSibling);
            }
            Token::Delim('*') => {
                has_compound_tokens = true;
            }
            Token::Ident(tag) => {
                current_compound.tag = Some(SvgStyleTag::from_selector_tag(&tag));
                has_compound_tokens = true;
            }
            Token::IDHash(id) | Token::Hash(id) => {
                current_compound.ids.push(id.to_string());
                has_compound_tokens = true;
            }
            Token::Delim('.') => {
                if let Ok(Token::Ident(class)) = parser.next_including_whitespace() {
                    current_compound.classes.push(class.to_string());
                    has_compound_tokens = true;
                } else {
                    fallback_universal = true;
                }
            }
            Token::SquareBracketBlock => {
                // Attribute selectors are conservatively over-approximated as matching.
                has_compound_tokens = true;
            }
            Token::Colon => {
                // Pseudo-classes and pseudo-elements are conservatively over-approximated.
                if let Ok(next) = parser.next_including_whitespace()
                    && matches!(next, Token::Colon)
                {
                    let _ = parser.next_including_whitespace();
                }
                has_compound_tokens = true;
            }
            _ => {
                fallback_universal = true;
            }
        }
    }
    flush_selector(
        &mut selectors,
        &mut current_parts,
        &mut current_compound,
        &mut has_compound_tokens,
        &mut pending_combinator,
        &mut fallback_universal,
    );
    if selectors.is_empty() {
        selectors.push(CssSelector::universal());
    }
    Ok(selectors)
}

pub(super) struct ElementDomView<'a> {
    pub(super) parents: &'a [usize],
    pub(super) prev_siblings: &'a [usize],
    pub(super) tags: &'a [SvgStyleTag],
    pub(super) ids: &'a [Option<&'a str>],
    pub(super) classes: &'a [Option<&'a str>],
}

pub(super) const FLAT_UNION_LIMIT: usize = 32;

#[derive(Default)]
pub(super) struct StylesheetRefFlags {
    pub(super) inherits_mask: bool,
    pub(super) inherits_clip_path: bool,
    pub(super) inherits_filter: bool,
    pub(super) inherits_fill: bool,
    pub(super) inherits_stroke: bool,
    pub(super) uses_context_paint: bool,
}

impl StylesheetRefFlags {
    #[inline]
    fn merge_from(&mut self, other: &Self) {
        self.inherits_mask |= other.inherits_mask;
        self.inherits_clip_path |= other.inherits_clip_path;
        self.inherits_filter |= other.inherits_filter;
        self.inherits_fill |= other.inherits_fill;
        self.inherits_stroke |= other.inherits_stroke;
        self.uses_context_paint |= other.uses_context_paint;
    }
}

#[derive(Default)]
pub(super) struct MatchedStylesheetReferences {
    pub(super) masks: Vec<String>,
    pub(super) clip_paths: Vec<String>,
    pub(super) filters: Vec<(String, usize)>,
    pub(super) fill_patterns: Vec<String>,
    pub(super) stroke_patterns: Vec<String>,
}

impl MatchedStylesheetReferences {
    #[inline]
    pub(super) fn target_count(&self) -> usize {
        self.masks
            .len()
            .saturating_add(self.clip_paths.len())
            .saturating_add(self.filters.len())
            .saturating_add(self.fill_patterns.len())
            .saturating_add(self.stroke_patterns.len())
    }
}

pub(super) enum StylesheetGroupKind {
    Flat(MatchedStylesheetReferences),
    /// Composes earlier base group IDs without cloning or flattening large target lists.
    Composite(Vec<usize>),
}

pub(super) struct StylesheetReferenceGroup {
    pub(super) flags: StylesheetRefFlags,
    pub(super) kind: StylesheetGroupKind,
}

pub(super) struct StylesheetRuleIndex<'a> {
    groups: Vec<StylesheetReferenceGroup>,
    simple_universal: Option<usize>,
    simple_by_tag: HashMap<SvgStyleTag, usize>,
    simple_by_class: HashMap<&'a str, usize>,
    simple_by_id: HashMap<&'a str, usize>,
    complex_by_id: HashMap<&'a str, Vec<(&'a CssSelector, usize)>>,
    complex_by_class: HashMap<&'a str, Vec<(&'a CssSelector, usize)>>,
    complex_by_tag: HashMap<SvgStyleTag, Vec<(&'a CssSelector, usize)>>,
    complex_universal: Vec<(&'a CssSelector, usize)>,
}

#[derive(Default)]
struct ReferencesMergeState {
    flags: StylesheetRefFlags,
    out: MatchedStylesheetReferences,
    mask_seen: Option<HashSet<String>>,
    clip_seen: Option<HashSet<String>>,
    fill_seen: Option<HashSet<String>>,
    stroke_seen: Option<HashSet<String>>,
    filter_index: Option<HashMap<String, usize>>,
    step: usize,
}

impl ReferencesMergeState {
    fn into_group(self) -> StylesheetReferenceGroup {
        StylesheetReferenceGroup {
            flags: self.flags,
            kind: StylesheetGroupKind::Flat(self.out),
        }
    }

    fn merge_declarations(
        &mut self,
        decls: &StyleReferenceDeclarations,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        for mask in &decls.masks {
            self.tick(checkpoint)?;
            push_unique_indexed(&mut self.out.masks, &mut self.mask_seen, mask.clone());
        }
        self.flags.inherits_mask |= decls.inherits_mask;
        for clip in &decls.clip_paths {
            self.tick(checkpoint)?;
            push_unique_indexed(&mut self.out.clip_paths, &mut self.clip_seen, clip.clone());
        }
        self.flags.inherits_clip_path |= decls.inherits_clip_path;
        for (target, count) in &decls.filters {
            self.tick(checkpoint)?;
            merge_filter_target_max(
                &mut self.out.filters,
                &mut self.filter_index,
                target,
                *count,
            );
        }
        self.flags.inherits_filter |= decls.inherits_filter;
        for pat in &decls.fill_patterns {
            self.tick(checkpoint)?;
            push_unique_indexed(
                &mut self.out.fill_patterns,
                &mut self.fill_seen,
                pat.clone(),
            );
        }
        self.flags.inherits_fill |= decls.inherits_fill;
        for pat in &decls.stroke_patterns {
            self.tick(checkpoint)?;
            push_unique_indexed(
                &mut self.out.stroke_patterns,
                &mut self.stroke_seen,
                pat.clone(),
            );
        }
        self.flags.inherits_stroke |= decls.inherits_stroke;
        self.flags.uses_context_paint |= decls.uses_context_paint;
        Ok(())
    }

    fn merge_flat_group(
        &mut self,
        other: &StylesheetReferenceGroup,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        self.flags.merge_from(&other.flags);
        let StylesheetGroupKind::Flat(refs) = &other.kind else {
            unreachable!("base stylesheet groups are always flat");
        };
        for mask in &refs.masks {
            self.tick(checkpoint)?;
            push_unique_indexed(&mut self.out.masks, &mut self.mask_seen, mask.clone());
        }
        for clip in &refs.clip_paths {
            self.tick(checkpoint)?;
            push_unique_indexed(&mut self.out.clip_paths, &mut self.clip_seen, clip.clone());
        }
        for (target, count) in &refs.filters {
            self.tick(checkpoint)?;
            merge_filter_target_max(
                &mut self.out.filters,
                &mut self.filter_index,
                target,
                *count,
            );
        }
        for pat in &refs.fill_patterns {
            self.tick(checkpoint)?;
            push_unique_indexed(
                &mut self.out.fill_patterns,
                &mut self.fill_seen,
                pat.clone(),
            );
        }
        for pat in &refs.stroke_patterns {
            self.tick(checkpoint)?;
            push_unique_indexed(
                &mut self.out.stroke_patterns,
                &mut self.stroke_seen,
                pat.clone(),
            );
        }
        Ok(())
    }

    #[inline]
    fn tick(&mut self, checkpoint: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        if self.step > 0 && self.step.is_multiple_of(CHECKPOINT_STRIDE) {
            checkpoint()?;
        }
        self.step = self.step.saturating_add(1);
        Ok(())
    }
}

fn classify_simple_selector(selector: &CssSelector) -> Option<SimpleSelectorKey<'_>> {
    if selector.parts.len() != 1 {
        return None;
    }
    let compound = &selector.parts[0].compound;
    let id_count = compound.ids.len();
    let class_count = compound.classes.len();
    let has_tag = compound.tag.is_some();
    match (has_tag, id_count, class_count) {
        (false, 0, 0) => Some(SimpleSelectorKey::Universal),
        (true, 0, 0) => Some(SimpleSelectorKey::Tag(compound.tag?)),
        (false, 1, 0) => Some(SimpleSelectorKey::Id(compound.ids[0].as_str())),
        (false, 0, 1) => Some(SimpleSelectorKey::Class(compound.classes[0].as_str())),
        _ => None,
    }
}

enum SimpleSelectorKey<'a> {
    Universal,
    Tag(SvgStyleTag),
    Id(&'a str),
    Class(&'a str),
}

pub(super) type MatchedElementStylesheetGroups =
    (Vec<StylesheetReferenceGroup>, Vec<(usize, usize)>);

impl<'a> StylesheetRuleIndex<'a> {
    pub(super) fn build(
        rules: &'a [StylesheetReferenceRule],
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Self> {
        let mut simple_universal_rules: Vec<usize> = Vec::new();
        let mut simple_tag_rules: HashMap<SvgStyleTag, Vec<usize>> = HashMap::new();
        let mut simple_class_rules: HashMap<&'a str, Vec<usize>> = HashMap::new();
        let mut simple_id_rules: HashMap<&'a str, Vec<usize>> = HashMap::new();
        let mut complex_selector_rules: HashMap<&'a CssSelector, Vec<usize>> = HashMap::new();
        let mut complex_selectors_order: Vec<&'a CssSelector> = Vec::new();
        let mut iter = 0usize;

        for (rule_idx, rule) in rules.iter().enumerate() {
            for selector in &rule.selectors {
                if iter > 0 && iter.is_multiple_of(CHECKPOINT_STRIDE) {
                    checkpoint()?;
                }
                iter = iter.saturating_add(1);
                if let Some(simple_key) = classify_simple_selector(selector) {
                    let bucket = match simple_key {
                        SimpleSelectorKey::Universal => &mut simple_universal_rules,
                        SimpleSelectorKey::Tag(tag) => simple_tag_rules.entry(tag).or_default(),
                        SimpleSelectorKey::Class(class) => {
                            simple_class_rules.entry(class).or_default()
                        }
                        SimpleSelectorKey::Id(id) => simple_id_rules.entry(id).or_default(),
                    };
                    if bucket.last() != Some(&rule_idx) {
                        bucket.push(rule_idx);
                    }
                    continue;
                }
                match complex_selector_rules.entry(selector) {
                    std::collections::hash_map::Entry::Occupied(mut entry) => {
                        let bucket = entry.get_mut();
                        if bucket.last() != Some(&rule_idx) {
                            bucket.push(rule_idx);
                        }
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        complex_selectors_order.push(selector);
                        entry.insert(vec![rule_idx]);
                    }
                }
            }
        }

        let mut groups = Vec::new();
        let mut aggregate_bucket = |rule_indices: Vec<usize>| -> Result<usize> {
            let mut state = ReferencesMergeState::default();
            for rule_idx in rule_indices {
                state.merge_declarations(&rules[rule_idx].declarations, checkpoint)?;
            }
            let group_id = groups.len();
            groups.push(state.into_group());
            Ok(group_id)
        };

        let simple_universal = if simple_universal_rules.is_empty() {
            None
        } else {
            Some(aggregate_bucket(simple_universal_rules)?)
        };
        let mut simple_by_tag = HashMap::with_capacity(simple_tag_rules.len());
        for (tag, bucket) in simple_tag_rules {
            simple_by_tag.insert(tag, aggregate_bucket(bucket)?);
        }
        let mut simple_by_class = HashMap::with_capacity(simple_class_rules.len());
        for (class, bucket) in simple_class_rules {
            simple_by_class.insert(class, aggregate_bucket(bucket)?);
        }
        let mut simple_by_id = HashMap::with_capacity(simple_id_rules.len());
        for (id, bucket) in simple_id_rules {
            simple_by_id.insert(id, aggregate_bucket(bucket)?);
        }

        let mut complex_by_id: HashMap<&'a str, Vec<(&'a CssSelector, usize)>> = HashMap::new();
        let mut complex_by_class: HashMap<&'a str, Vec<(&'a CssSelector, usize)>> = HashMap::new();
        let mut complex_by_tag: HashMap<SvgStyleTag, Vec<(&'a CssSelector, usize)>> =
            HashMap::new();
        let mut complex_universal = Vec::new();
        for selector in complex_selectors_order {
            let Some(bucket) = complex_selector_rules.remove(selector) else {
                continue;
            };
            let group_id = aggregate_bucket(bucket)?;
            let subject = selector.subject();
            let entry = (selector, group_id);
            if let Some(id) = subject.ids.first() {
                complex_by_id.entry(id.as_str()).or_default().push(entry);
            } else if let Some(class) = subject.classes.first() {
                complex_by_class
                    .entry(class.as_str())
                    .or_default()
                    .push(entry);
            } else if let Some(tag) = subject.tag {
                complex_by_tag.entry(tag).or_default().push(entry);
            } else {
                complex_universal.push(entry);
            }
        }

        Ok(Self {
            groups,
            simple_universal,
            simple_by_tag,
            simple_by_class,
            simple_by_id,
            complex_by_id,
            complex_by_class,
            complex_by_tag,
            complex_universal,
        })
    }

    /// Matches every element in `0..real_nodes` against the stylesheet index, returning
    /// deduplicated aggregated reference groups and a sparse list of `(elem, group_id)` pairs.
    pub(super) fn match_all_elements(
        self,
        real_nodes: usize,
        dom: &ElementDomView<'_>,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<MatchedElementStylesheetGroups> {
        let mut groups = self.groups;
        let mut merged_cache: HashMap<Vec<usize>, usize> = HashMap::new();
        let mut element_groups = Vec::new();
        let mut matched_keys: Vec<usize> = Vec::new();

        for elem in 0..real_nodes {
            if elem > 0 && elem.is_multiple_of(CHECKPOINT_STRIDE) {
                checkpoint()?;
            }
            matched_keys.clear();
            let mut matched_key_set: Option<HashSet<usize>> = None;
            let mut step = 0usize;

            let push_key =
                |key: usize, keys: &mut Vec<usize>, key_set: &mut Option<HashSet<usize>>| {
                    let already = if let Some(set) = key_set.as_ref() {
                        set.contains(&key)
                    } else {
                        keys.contains(&key)
                    };
                    if !already {
                        keys.push(key);
                        if let Some(set) = key_set.as_mut() {
                            set.insert(key);
                        } else if keys.len() >= 8 {
                            *key_set = Some(keys.iter().copied().collect());
                        }
                    }
                };

            if let Some(gid) = self.simple_universal {
                push_key(gid, &mut matched_keys, &mut matched_key_set);
            }
            if let Some(&gid) = self.simple_by_tag.get(&dom.tags[elem]) {
                push_key(gid, &mut matched_keys, &mut matched_key_set);
            }
            if let Some(id) = dom.ids[elem]
                && let Some(&gid) = self.simple_by_id.get(id)
            {
                push_key(gid, &mut matched_keys, &mut matched_key_set);
            }
            if let Some(class_attr) = dom.classes[elem] {
                for class in class_attr.split_ascii_whitespace() {
                    if step > 0 && step.is_multiple_of(CHECKPOINT_STRIDE) {
                        checkpoint()?;
                    }
                    step = step.saturating_add(1);
                    if let Some(&gid) = self.simple_by_class.get(class) {
                        push_key(gid, &mut matched_keys, &mut matched_key_set);
                    }
                }
            }

            let mut try_complex_bucket = |bucket: &[(&CssSelector, usize)]| -> Result<()> {
                for &(selector, group_id) in bucket {
                    if step > 0 && step.is_multiple_of(CHECKPOINT_STRIDE) {
                        checkpoint()?;
                    }
                    step = step.saturating_add(1);
                    let already = if let Some(set) = matched_key_set.as_ref() {
                        set.contains(&group_id)
                    } else {
                        matched_keys.contains(&group_id)
                    };
                    if already {
                        continue;
                    }
                    if selector_matches(selector, elem, dom, checkpoint)? {
                        push_key(group_id, &mut matched_keys, &mut matched_key_set);
                    }
                }
                Ok(())
            };

            if !self.complex_universal.is_empty() {
                try_complex_bucket(&self.complex_universal)?;
            }
            if let Some(bucket) = self.complex_by_tag.get(&dom.tags[elem]) {
                try_complex_bucket(bucket)?;
            }
            if let Some(id) = dom.ids[elem]
                && let Some(bucket) = self.complex_by_id.get(id)
            {
                try_complex_bucket(bucket)?;
            }
            if let Some(class_attr) = dom.classes[elem] {
                for class in class_attr.split_ascii_whitespace() {
                    if let Some(bucket) = self.complex_by_class.get(class) {
                        try_complex_bucket(bucket)?;
                    }
                }
            }

            if matched_keys.is_empty() {
                continue;
            }
            // Fast path: a single pre-aggregated group needs zero merging or hashing.
            if matched_keys.len() == 1 {
                element_groups.push((elem, matched_keys[0]));
                continue;
            }

            matched_keys.sort_unstable();
            let group_id = if let Some(&existing) = merged_cache.get(&matched_keys) {
                existing
            } else {
                let mut total_targets = 0usize;
                for (ki, &gid) in matched_keys.iter().enumerate() {
                    if ki > 0 && ki.is_multiple_of(CHECKPOINT_STRIDE) {
                        checkpoint()?;
                    }
                    if let StylesheetGroupKind::Flat(refs) = &groups[gid].kind {
                        total_targets = total_targets.saturating_add(refs.target_count());
                    }
                    if total_targets > FLAT_UNION_LIMIT {
                        break;
                    }
                }
                let group = if total_targets <= FLAT_UNION_LIMIT {
                    let mut state = ReferencesMergeState::default();
                    for &gid in &matched_keys {
                        state.merge_flat_group(&groups[gid], checkpoint)?;
                    }
                    state.into_group()
                } else {
                    let mut flags = StylesheetRefFlags::default();
                    for (ki, &gid) in matched_keys.iter().enumerate() {
                        if ki > 0 && ki.is_multiple_of(CHECKPOINT_STRIDE) {
                            checkpoint()?;
                        }
                        flags.merge_from(&groups[gid].flags);
                    }
                    StylesheetReferenceGroup {
                        flags,
                        kind: StylesheetGroupKind::Composite(matched_keys.clone()),
                    }
                };
                let id = groups.len();
                groups.push(group);
                merged_cache.insert(matched_keys.clone(), id);
                id
            };
            element_groups.push((elem, group_id));
        }

        Ok((groups, element_groups))
    }
}

fn compound_matches(compound: &CssCompoundSelector, elem: usize, dom: &ElementDomView<'_>) -> bool {
    if let Some(tag) = compound.tag
        && dom.tags[elem] != tag
    {
        return false;
    }
    if !compound.ids.is_empty() {
        let Some(elem_id) = dom.ids[elem] else {
            return false;
        };
        if !compound.ids.iter().all(|id| id == elem_id) {
            return false;
        }
    }
    if !compound.classes.is_empty() {
        let Some(elem_classes) = dom.classes[elem] else {
            return false;
        };
        for required in &compound.classes {
            if !elem_classes
                .split_ascii_whitespace()
                .any(|token| token == required)
            {
                return false;
            }
        }
    }
    true
}

fn match_rigid_segment(
    parts: &[CssSelectorPart],
    start: usize,
    end: usize,
    elem: usize,
    dom: &ElementDomView<'_>,
) -> Option<usize> {
    if !compound_matches(&parts[end].compound, elem, dom) {
        return None;
    }
    let mut cur = elem;
    let mut j = end;
    while j > start {
        let comb = parts[j - 1].combinator_to_right?;
        cur = match comb {
            CssCombinator::Child => dom.parents[cur],
            CssCombinator::AdjacentSibling => dom.prev_siblings[cur],
            CssCombinator::Descendant | CssCombinator::GeneralSibling => return None,
        };
        if cur == usize::MAX {
            return None;
        }
        j -= 1;
        if !compound_matches(&parts[j].compound, cur, dom) {
            return None;
        }
    }
    Some(cur)
}

fn selector_matches(
    selector: &CssSelector,
    elem: usize,
    dom: &ElementDomView<'_>,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<bool> {
    let parts = &selector.parts;
    if parts.is_empty() {
        return Ok(false);
    }
    // Find segment boundaries split on Descendant / GeneralSibling combinators.
    let mut seg_end = parts.len() - 1;
    let mut seg_start = seg_end;
    while seg_start > 0
        && matches!(
            parts[seg_start - 1].combinator_to_right,
            Some(CssCombinator::Child | CssCombinator::AdjacentSibling)
        )
    {
        seg_start -= 1;
    }
    let Some(mut cur) = match_rigid_segment(parts, seg_start, seg_end, elem, dom) else {
        return Ok(false);
    };
    let mut walk_steps = 0usize;
    while seg_start > 0 {
        let comb = match parts[seg_start - 1].combinator_to_right {
            Some(comb) => comb,
            None => return Ok(false),
        };
        seg_end = seg_start - 1;
        seg_start = seg_end;
        while seg_start > 0
            && matches!(
                parts[seg_start - 1].combinator_to_right,
                Some(CssCombinator::Child | CssCombinator::AdjacentSibling)
            )
        {
            seg_start -= 1;
        }
        let mut candidate = match comb {
            CssCombinator::Descendant => dom.parents[cur],
            CssCombinator::GeneralSibling => dom.prev_siblings[cur],
            CssCombinator::Child | CssCombinator::AdjacentSibling => return Ok(false),
        };
        let mut matched_next = None;
        while candidate != usize::MAX {
            if walk_steps > 0 && walk_steps.is_multiple_of(CHECKPOINT_STRIDE) {
                checkpoint()?;
            }
            walk_steps = walk_steps.saturating_add(1);
            if let Some(next_cur) = match_rigid_segment(parts, seg_start, seg_end, candidate, dom) {
                matched_next = Some(next_cur);
                break;
            }
            candidate = match comb {
                CssCombinator::Descendant => dom.parents[candidate],
                CssCombinator::GeneralSibling => dom.prev_siblings[candidate],
                CssCombinator::Child | CssCombinator::AdjacentSibling => usize::MAX,
            };
        }
        let Some(next_cur) = matched_next else {
            return Ok(false);
        };
        cur = next_cur;
    }
    Ok(true)
}
