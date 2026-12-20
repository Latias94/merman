use super::ast::{Action, RelationData};
use super::budget::{ReplayBudget, ReplayCost, ReplayError, checkpoint_items};
use indexmap::IndexMap;
use merman_markup::{
    sanitize::{sanitize_text, sanitize_text_controlled},
    style,
    url::format_url_with_checkpoints,
};
use merman_model::families::class::{
    self as class_typed, LINE_DOTTED, LINE_SOLID, MERMAID_DOM_ID_PREFIX, REL_AGGREGATION,
    REL_COMPOSITION, REL_DEPENDENCY, REL_EXTENSION, REL_LOLLIPOP, REL_NONE,
};
use merman_model::text::{GenericTypesPlan, is_ecmascript_whitespace, parse_generic_types};
use merman_model::warnings::{CLASS_IGNORED_STATEMENT_WARNING_RULE_ID, DiagramWarningFact};
use merman_model::{MermaidConfig, OperationControl, OperationControlResult};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
struct ClassMember {
    member_type: String,
    visibility: String,
    id: String,
    classifier: String,
    parameters: String,
    return_type: String,
    display_text: String,
    css_style: String,
}

impl ClassMember {
    fn new(input: &str, member_type: &str, config: &MermaidConfig) -> Result<Self, String> {
        let input = sanitize_text(input, config);
        let mut m = Self {
            member_type: member_type.to_string(),
            visibility: String::new(),
            id: String::new(),
            classifier: String::new(),
            parameters: String::new(),
            return_type: String::new(),
            display_text: String::new(),
            css_style: String::new(),
        };
        m.parse_member(&input, member_type)?;
        Ok(m)
    }

    fn parse_method_signature_like_upstream(input: &str) -> Option<(&str, &str, &str, &str, &str)> {
        // The selected unanchored regex uses greedy, non-dotall name/parameter groups.
        // Scan each line once; only its optional post-parenthesis separator can cross a line.
        let mut offset = 0;
        for chunk in input.split_inclusive(is_js_regex_line_terminator) {
            let line = chunk.trim_end_matches(is_js_regex_line_terminator);
            let start = offset;
            offset += chunk.len();
            let Some((open, close)) = method_parentheses(line) else {
                continue;
            };
            if open == 0 {
                continue;
            }
            let (visibility, name) =
                if open > 1 && matches!(line.as_bytes()[0], b'#' | b'+' | b'~' | b'-') {
                    (&line[..1], &line[1..open])
                } else {
                    ("", &line[..open])
                };
            let params = line[open + 1..close].trim_matches(is_ecmascript_whitespace);
            let after_paren = &input[start + close + 1..];
            let (classifier, tail) = match after_paren.chars().next() {
                Some(ch @ ('$' | '*')) => (&after_paren[..1], &after_paren[ch.len_utf8()..]),
                Some(ch) if is_ecmascript_whitespace(ch) => ("", &after_paren[ch.len_utf8()..]),
                _ => ("", after_paren),
            };
            let end = tail.find(is_js_regex_line_terminator).unwrap_or(tail.len());
            let return_type = tail[..end].trim_matches(is_ecmascript_whitespace);
            return Some((visibility, name, params, classifier, return_type));
        }
        None
    }

    fn parse_member(&mut self, input: &str, member_type: &str) -> Result<(), String> {
        // AddMember trims authored text before sanitization. A second trim here
        // would reinterpret a trailing classifier after removed markup exposes space.
        if member_type == "method" {
            let (visibility, id, params, classifier, return_type) =
                Self::parse_method_signature_like_upstream(input)
                    .ok_or_else(|| "Invalid class method signature".to_string())?;
            self.visibility = visibility.to_string();
            self.id = id.to_string();
            self.parameters = params.to_string();
            self.classifier = classifier.to_string();
            self.return_type = return_type.to_string();

            if self.classifier.is_empty()
                && let Some(last) = self.return_type.chars().last()
                && (last == '$' || last == '*')
            {
                self.classifier = last.to_string();
                self.return_type.pop();
            }
        } else {
            let first = input.chars().next().unwrap_or('\0');
            let last = input.chars().last().unwrap_or('\0');
            let mut start = 0usize;
            let mut end = input.len();
            if matches!(first, '#' | '+' | '~' | '-') {
                self.visibility = first.to_string();
                start = first.len_utf8();
            }
            if last == '$' || last == '*' {
                self.classifier = last.to_string();
                end = input.len() - last.len_utf8();
            }
            self.id = input[start..end].to_string();
        }

        if self.id.starts_with(' ') {
            self.id = format!(" {}", self.id.trim_matches(is_ecmascript_whitespace));
        } else {
            self.id = self.id.trim_matches(is_ecmascript_whitespace).to_string();
        }

        self.css_style = match self.classifier.as_str() {
            "*" => "font-style:italic;".to_string(),
            "$" => "text-decoration:underline;".to_string(),
            _ => String::new(),
        };

        let mut display = format!("{}{}", self.visibility, parse_generic_types(&self.id));
        if member_type == "method" {
            display.push('(');
            display.push_str(&parse_generic_types(
                self.parameters.trim_matches(is_ecmascript_whitespace),
            ));
            display.push(')');
            if !self.return_type.is_empty() {
                display.push_str(" : ");
                display.push_str(&parse_generic_types(&self.return_type));
            }
        }
        self.display_text = display.trim_matches(is_ecmascript_whitespace).to_string();
        Ok(())
    }

    fn into_typed(self) -> class_typed::ClassMember {
        class_typed::ClassMember {
            member_type: self.member_type,
            visibility: self.visibility,
            id: self.id,
            classifier: self.classifier,
            parameters: self.parameters,
            return_type: self.return_type,
            display_text: self.display_text,
            css_style: self.css_style,
        }
    }
}

fn method_parentheses(line: &str) -> Option<(usize, usize)> {
    let types = GenericTypesPlan::new(line);
    if !types.has_closed_groups() {
        let close = line.rfind(')')?;
        return Some((line[..close].rfind('(')?, close));
    }

    // Tuple arguments belong to their enclosing type. Preserve the existing greedy
    // signature match for every parenthesis outside a closed generic group.
    let mut opener = None;
    let mut pair = None;
    for range in types.outside_closed_groups() {
        for (offset, ch) in line[range.clone()].match_indices(['(', ')']) {
            let index = range.start + offset;
            if ch == "(" {
                opener = Some(index);
            } else {
                pair = opener.map(|open| (open, index));
            }
        }
    }
    pair
}

fn is_js_regex_line_terminator(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn escape_type_angles(value: &str) -> String {
    value.replace('<', "&lt;").replace('>', "&gt;")
}

#[derive(Debug, Clone)]
struct ClassNode {
    id: String,
    type_param: String,
    label: String,
    text: String,
    css_classes: String,
    methods: Vec<ClassMember>,
    members: Vec<ClassMember>,
    annotations: Vec<String>,
    styles: Vec<String>,
    parent: Option<usize>,
    link: Option<String>,
    link_target: Option<String>,
    tooltip: Option<String>,
    have_callback: bool,
    callback: Option<serde_json::Map<String, Value>>,
    callback_effective: bool,
    relation_endpoint_facade_candidate: bool,
}

impl ClassNode {
    fn add_member(&mut self, member: &str, config: &MermaidConfig) -> Result<(), String> {
        let member = member.trim_matches(is_ecmascript_whitespace);
        if member.is_empty() {
            return Ok(());
        }
        if member.starts_with("<<") && member.ends_with(">>") {
            self.annotations.push(sanitize_text(
                member.trim_start_matches("<<").trim_end_matches(">>"),
                config,
            ));
            return Ok(());
        }
        let types = GenericTypesPlan::new(member);
        let closing_paren = types.outside_closed_groups().find_map(|range| {
            member[range.clone()]
                .find(')')
                .map(|offset| range.start + offset)
        });
        if closing_paren.is_some_and(|index| index > 0) {
            self.methods
                .push(ClassMember::new(member, "method", config)?);
        } else {
            self.members
                .push(ClassMember::new(member, "attribute", config)?);
        }
        Ok(())
    }

    fn into_typed(
        self,
        parent: Option<String>,
        control: &OperationControl,
    ) -> OperationControlResult<class_typed::ClassNode> {
        Ok(class_typed::ClassNode {
            id: self.id,
            type_param: self.type_param,
            label: self.label,
            text: self.text,
            css_classes: self.css_classes,
            methods: collect_controlled(self.methods.into_iter(), control, |member| {
                Ok(member.into_typed())
            })?,
            members: collect_controlled(self.members.into_iter(), control, |member| {
                Ok(member.into_typed())
            })?,
            annotations: self.annotations,
            styles: self.styles,
            parent,
            link: self.link,
            link_target: self.link_target,
            tooltip: self.tooltip,
            have_callback: self.have_callback,
            callback: self.callback,
            callback_effective: self.callback_effective,
        })
    }
}

#[derive(Debug, Clone)]
struct ClassNote {
    id: String,
    class_id: Option<String>,
    text: String,
    parent: Option<String>,
}

impl ClassNote {
    fn into_typed(self) -> class_typed::ClassNote {
        class_typed::ClassNote {
            id: self.id,
            class_id: self.class_id,
            text: self.text,
            parent: self.parent,
        }
    }
}

#[derive(Debug, Clone)]
struct Interface {
    id: String,
    label: String,
    class_id: String,
}

impl Interface {
    fn into_typed(self) -> class_typed::ClassInterface {
        class_typed::ClassInterface {
            id: self.id,
            label: self.label,
            class_id: self.class_id,
        }
    }
}

#[derive(Debug, Clone)]
struct Namespace {
    id: String,
    label: String,
    class_ids: Vec<String>,
    note_ids: Vec<String>,
    parent: Option<String>,
    explicit: bool,
}

impl Namespace {
    fn into_typed(self) -> class_typed::Namespace {
        class_typed::Namespace {
            id: self.id,
            label: self.label,
            class_ids: self.class_ids,
            note_ids: self.note_ids,
            parent: self.parent,
            explicit: self.explicit,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct StyleClass {
    id: String,
    styles: Vec<String>,
    text_styles: Vec<String>,
}

impl StyleClass {
    fn into_typed(self) -> class_typed::StyleClass {
        class_typed::StyleClass {
            id: self.id,
            styles: self.styles,
            text_styles: self.text_styles,
        }
    }
}

#[derive(Debug, Clone)]
struct ExplicitCssAssignment {
    target: String,
    style_event_ordinal: usize,
}

#[derive(Debug)]
struct PaintClassDefinition {
    styles: Vec<String>,
    style_event_ordinal: usize,
}

#[derive(Debug, Default)]
struct StylePrecedenceObservations {
    assignment_before_definition_copy: Option<class_typed::ClassStylePrecedenceWitness>,
    definition_before_assignment_no_backfill: Option<class_typed::ClassStylePrecedenceWitness>,
    inline_paint: Option<class_typed::ClassStyleDeclarationWitness>,
    classdef_typography: Option<class_typed::ClassStyleDeclarationWitness>,
}

// Match replay's checkpoint boundaries. CSS matching includes substrings, so
// byte triples can rule out candidates but the final test must use contains().
const CSS_BLOCK: usize = 128;

#[derive(Debug, Default)]
struct CssCandidates {
    lengths: BTreeMap<usize, usize>,
    max_len: usize,
    total_len: usize,
    masks: Option<CssMasks>,
}

impl CssCandidates {
    fn new(classes: &indexmap::map::Slice<String, ClassNode>) -> Self {
        let mut block = Self::default();
        for class in classes.values() {
            block.add_length(class.css_classes.len());
        }
        block
    }

    fn add_length(&mut self, len: usize) {
        *self.lengths.entry(len).or_default() += 1;
        self.total_len += len;
        // CSS text only grows, so the maximum never needs recomputing.
        self.max_len = self.max_len.max(len);
    }

    fn append(&mut self, slot: usize, css: &str, old_len: usize) {
        let count = self.lengths.get_mut(&old_len).unwrap();
        *count -= 1;
        if *count == 0 {
            self.lengths.remove(&old_len);
        }
        self.total_len -= old_len;
        self.add_length(css.len());
        if let Some(masks) = &mut self.masks {
            masks.append(slot, css, old_len);
        }
    }

    fn candidates(&mut self, id: &str, classes: &indexmap::map::Slice<String, ClassNode>) -> u128 {
        if id.len() > self.max_len {
            return 0;
        }
        let masks = self.masks.get_or_insert_with(|| {
            let mut masks = CssMasks::default();
            for (slot, class) in classes.values().enumerate() {
                masks.append(slot, &class.css_classes, 0);
            }
            masks
        });
        masks.candidates(id)
    }

    fn scan_cost(&self, len: usize) -> usize {
        if len > self.max_len {
            return CSS_BLOCK;
        }
        // Each too-short class costs one unit instead of its full byte length.
        self.total_len
            - self
                .lengths
                .range(..len)
                .map(|(&size, &count)| (size - 1) * count)
                .sum::<usize>()
    }
}

#[derive(Debug, Default)]
struct CssMasks {
    bytes: [u128; 32],
    triples: [u128; 32],
    #[cfg(test)]
    indexed_bytes: usize,
}

impl CssMasks {
    fn bucket(bytes: &[u8]) -> usize {
        (usize::from(bytes[0]) * 17 + usize::from(bytes[1]) * 7 + usize::from(bytes[2])) % 32
    }

    fn append(&mut self, slot: usize, css: &str, old_len: usize) {
        let bit = 1 << slot;
        let bytes = css.as_bytes();
        #[cfg(test)]
        {
            self.indexed_bytes += bytes.len() - old_len;
        }
        for &byte in &bytes[old_len..] {
            self.bytes[usize::from(byte) % 32] |= bit;
        }
        // Include both triples crossing the append boundary, even inside UTF-8.
        for triple in bytes[old_len.saturating_sub(2)..].windows(3) {
            self.triples[Self::bucket(triple)] |= bit;
        }
    }

    fn candidates(&self, id: &str) -> u128 {
        if id.len() < 3 {
            return id
                .bytes()
                .fold(u128::MAX, |mask, b| mask & self.bytes[usize::from(b) % 32]);
        }
        id.as_bytes()
            .windows(3)
            .rev()
            .take(8)
            .fold(u128::MAX, |mask, triple| {
                mask & self.triples[Self::bucket(triple)]
            })
    }
}

#[derive(Debug)]
pub(super) struct ClassDb<'a> {
    direction: String,
    classes: IndexMap<String, ClassNode>,
    css_candidates: Vec<CssCandidates>,
    relations: Vec<RelationData>,
    notes: Vec<ClassNote>,
    interfaces: Vec<Interface>,
    namespaces: IndexMap<String, Namespace>,
    namespace_stack: Vec<(String, usize)>,
    budget: ReplayBudget,
    style_classes: IndexMap<String, StyleClass>,
    style_precedence_facts: StylePrecedenceObservations,
    explicit_css_assignments: BTreeMap<String, ExplicitCssAssignment>,
    paint_class_definitions: BTreeMap<String, PaintClassDefinition>,
    next_style_event_ordinal: usize,
    acc_title: Option<String>,
    acc_descr: Option<String>,
    security_level: Option<&'a str>,
    config: &'a MermaidConfig,
}

impl<'a> ClassDb<'a> {
    pub(super) fn new(config: &'a MermaidConfig) -> Self {
        Self {
            direction: "TB".to_string(),
            classes: IndexMap::new(),
            css_candidates: Vec::new(),
            relations: Vec::new(),
            notes: Vec::new(),
            interfaces: Vec::new(),
            namespaces: IndexMap::new(),
            namespace_stack: Vec::new(),
            budget: ReplayBudget::default(),
            style_classes: IndexMap::new(),
            style_precedence_facts: StylePrecedenceObservations::default(),
            explicit_css_assignments: BTreeMap::new(),
            paint_class_definitions: BTreeMap::new(),
            next_style_event_ordinal: 0,
            acc_title: None,
            acc_descr: None,
            security_level: config.get_str("securityLevel"),
            config,
        }
    }
}

impl<'a> ClassDb<'a> {
    fn split_class_name_and_type(&self, id: &str) -> (String, String) {
        let id = sanitize_text(id, self.config);
        let Some((name, legacy_tail)) = id.split_once('~').filter(|(name, _)| !name.is_empty())
        else {
            return (sanitize_text(&id, self.config), String::new());
        };
        let suffix = &id[name.len()..];
        let arguments = GenericTypesPlan::closed_group_len(suffix).map_or_else(
            || legacy_tail.split('~').next().unwrap_or_default(),
            |end| &suffix[1..end - 1],
        );
        (
            sanitize_text(name, self.config),
            parse_generic_types(&sanitize_text(arguments, self.config)),
        )
    }

    fn add_class_with_origin(&mut self, id: &str, relation_endpoint_facade_candidate: bool) {
        let (class_name, type_param) = self.split_class_name_and_type(id);
        Self::ensure_class(
            &mut self.classes,
            class_name,
            type_param,
            relation_endpoint_facade_candidate,
        );
    }

    fn ensure_class(
        classes: &mut IndexMap<String, ClassNode>,
        class_name: String,
        type_param: String,
        relation_endpoint_facade_candidate: bool,
    ) -> &mut ClassNode {
        let class = classes.entry(class_name).or_insert_with_key(|id| {
            let text = if type_param.is_empty() {
                id.clone()
            } else {
                format!("{id}&lt;{}&gt;", escape_type_angles(&type_param))
            };
            ClassNode {
                id: id.clone(),
                type_param,
                label: id.clone(),
                text,
                css_classes: "default".to_string(),
                methods: Vec::new(),
                members: Vec::new(),
                annotations: Vec::new(),
                styles: Vec::new(),
                parent: None,
                link: None,
                link_target: None,
                tooltip: None,
                have_callback: false,
                callback: None,
                callback_effective: false,
                relation_endpoint_facade_candidate,
            }
        });
        class.relation_endpoint_facade_candidate &= relation_endpoint_facade_candidate;
        class
    }

    fn add_class(&mut self, id: &str) {
        self.add_class_with_origin(id, false);
    }

    fn set_class_label(&mut self, id: &str, label: &str) {
        let (class_name, _) = self.split_class_name_and_type(id);
        self.add_class(&class_name);
        let Some(c) = self.classes.get_mut(&class_name) else {
            return;
        };
        let label = sanitize_text(label, self.config);
        c.label = label.clone();
        c.text = if c.type_param.is_empty() {
            label
        } else if c.type_param.contains('<') {
            format!("{label}&lt;{}&gt;", escape_type_angles(&c.type_param))
        } else {
            format!("{label}<{}>", c.type_param)
        };
    }

    fn set_direction(&mut self, dir: &str) {
        self.direction = dir.to_string();
    }

    fn cleanup_label(&self, label: &str) -> String {
        let t = label.strip_prefix(':').unwrap_or(label);
        sanitize_text(t.trim_matches(is_ecmascript_whitespace), self.config)
    }

    fn add_members(
        &mut self,
        id: &str,
        members: impl ExactSizeIterator<Item = String>,
        control: &OperationControl,
    ) -> Result<(), ReplayError> {
        if members.len() != 0 {
            let config = self.config;
            let (class_name, type_param) = self.split_class_name_and_type(id);
            let class = Self::ensure_class(&mut self.classes, class_name, type_param, false);
            for (index, member) in members.enumerate() {
                checkpoint_items(index, control)?;
                class.add_member(&member, config).map_err(ReplayError::Db)?;
            }
        }
        Ok(())
    }

    fn add_annotation(&mut self, class_name: &str, annotation: &str) {
        self.add_class(class_name);
        let (class_name, _) = self.split_class_name_and_type(class_name);
        if let Some(c) = self.classes.get_mut(&class_name) {
            c.annotations.push(sanitize_text(annotation, self.config));
        }
    }

    fn interaction_class_name(&self, id: &str, numeric_prefix: bool) -> String {
        if numeric_prefix && id.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            self.split_class_name_and_type(&format!("{MERMAID_DOM_ID_PREFIX}{id}"))
                .0
        } else {
            self.split_class_name_and_type(id).0
        }
    }

    fn set_css_class(
        &mut self,
        ids: &str,
        css_class: &str,
        style_event_ordinal: Option<usize>,
        control: &OperationControl,
    ) -> Result<(), ReplayError> {
        let prior_definition = self.paint_class_definitions.get(css_class);
        let mut cost = ReplayCost::default();
        cost.record(css_class.len().saturating_add(1));
        // Mermaid preserves whitespace inside each quoted cssClass target.
        for (index, id) in ids.split(',').enumerate() {
            checkpoint_items(index, control)?;
            if id.is_empty() {
                continue;
            }
            let class_name = self.interaction_class_name(id, true);
            if let Some((slot, _, c)) = self.classes.get_full_mut(&class_name) {
                self.budget.admit_style(cost)?;
                c.relation_endpoint_facade_candidate = false;
                if let Some(style_event_ordinal) = style_event_ordinal
                    && (!self.explicit_css_assignments.contains_key(css_class)
                        || (prior_definition.is_some()
                            && self
                                .style_precedence_facts
                                .definition_before_assignment_no_backfill
                                .is_none()))
                {
                    self.budget.scan_style(c.css_classes.len())?;
                    if !class_list_contains(&c.css_classes, css_class) {
                        if let Some(definition) = prior_definition
                            && self
                                .style_precedence_facts
                                .definition_before_assignment_no_backfill
                                .is_none()
                        {
                            let styles = clone_styles(
                                &definition.styles,
                                ReplayCost::strings([css_class, &class_name]),
                                &mut self.budget,
                                control,
                            )?;
                            self.style_precedence_facts
                                .definition_before_assignment_no_backfill =
                                Some(class_typed::ClassStylePrecedenceWitness::new(
                                    css_class.to_string(),
                                    class_name.clone(),
                                    styles,
                                    definition.style_event_ordinal,
                                    style_event_ordinal,
                                ));
                        }
                        if !self.explicit_css_assignments.contains_key(css_class) {
                            let mut assignment_cost = ReplayCost::default();
                            assignment_cost.record(css_class.len());
                            assignment_cost.record(class_name.len());
                            self.budget.admit_style(assignment_cost)?;
                            self.explicit_css_assignments.insert(
                                css_class.to_owned(),
                                ExplicitCssAssignment {
                                    target: class_name,
                                    style_event_ordinal,
                                },
                            );
                        }
                    }
                }
                let old_len = c.css_classes.len();
                c.css_classes.push(' ');
                c.css_classes.push_str(css_class);
                if let Some(block) = self.css_candidates.get_mut(slot / CSS_BLOCK) {
                    block.append(slot % CSS_BLOCK, &c.css_classes, old_len);
                }
            }
        }
        Ok(())
    }

    fn set_tooltip(
        &mut self,
        ids: &str,
        tooltip: &str,
        control: &OperationControl,
    ) -> Result<(), ReplayError> {
        let mut prepared = None;
        for (index, id) in ids.split(',').enumerate() {
            checkpoint_items(index, control)?;
            let class_name = self.interaction_class_name(id, false);
            if let Some(c) = self.classes.get_mut(&class_name) {
                if prepared.is_none() {
                    self.budget.check_style_bytes(tooltip.len())?;
                    prepared = Some(sanitize_text_controlled(tooltip, self.config, control)?);
                }
                let tooltip = prepared.as_ref().expect("tooltip was prepared");
                let mut cost = ReplayCost::default();
                cost.record(tooltip.len());
                self.budget.admit_style(cost)?;
                c.relation_endpoint_facade_candidate = false;
                c.tooltip = Some(tooltip.clone());
            }
        }
        Ok(())
    }

    fn set_link(
        &mut self,
        ids: &str,
        url: &str,
        target: Option<String>,
        control: &OperationControl,
    ) -> Result<(), ReplayError> {
        let mut prepared = None;
        for (index, id) in ids.split(',').enumerate() {
            checkpoint_items(index, control)?;
            let class_name = self.interaction_class_name(id, true);
            if let Some(c) = self.classes.get_mut(&class_name) {
                if prepared.is_none() {
                    let (target_text, sanitize_target) = if self.security_level == Some("sandbox") {
                        ("_top", false)
                    } else {
                        target
                            .as_deref()
                            .map_or(("_blank", false), |text| (text, true))
                    };
                    let url = url.trim();
                    self.budget
                        .check_style_bytes(url.len().saturating_add(target_text.len()))?;
                    let link =
                        format_url_with_checkpoints(url, self.config, || control.checkpoint())?;
                    let final_target = if sanitize_target {
                        sanitize_text_controlled(target_text, self.config, control)?
                    } else {
                        target_text.to_owned()
                    };
                    prepared = Some((link, final_target));
                }
                let (link, target) = prepared.as_ref().expect("link was prepared");
                let mut cost = ReplayCost::default();
                if let Some(link) = link {
                    cost.record(link.len());
                }
                cost.record(target.len());
                self.budget.admit_style(cost)?;
                c.relation_endpoint_facade_candidate = false;
                c.link.clone_from(link);
                c.link_target = Some(target.clone());
            }
        }
        self.set_css_class(ids, "clickable", None, control)
    }

    fn set_click_event(
        &mut self,
        ids: &str,
        function: &str,
        args: Option<String>,
        control: &OperationControl,
    ) -> Result<(), ReplayError> {
        let args = args
            .as_deref()
            .map(str::trim)
            .filter(|args| !args.is_empty());
        let mut cost = ReplayCost::default();
        cost.record("function".len().saturating_add(function.len()));
        if let Some(args) = args {
            cost.record("args".len().saturating_add(args.len()));
        }
        for (index, id) in ids.split(',').enumerate() {
            checkpoint_items(index, control)?;
            let class_name = self.interaction_class_name(id, false);
            if let Some(c) = self.classes.get_mut(&class_name) {
                self.budget.admit_style(cost)?;
                c.relation_endpoint_facade_candidate = false;
                c.have_callback = true;
                let mut map = serde_json::Map::new();
                map.insert("function".to_string(), Value::String(function.to_string()));
                if let Some(args) = args {
                    map.insert("args".to_string(), Value::String(args.to_owned()));
                }
                c.callback = Some(map);
                c.callback_effective = self.security_level == Some("loose");
            }
        }
        self.set_css_class(ids, "clickable", None, control)
    }

    fn take_style_event_ordinal(&mut self) -> usize {
        let ordinal = self.next_style_event_ordinal;
        self.next_style_event_ordinal = self.next_style_event_ordinal.saturating_add(1);
        ordinal
    }

    fn set_css_style(
        &mut self,
        id: &str,
        raw: &str,
        style_event_ordinal: usize,
        control: &OperationControl,
    ) -> Result<(), ReplayError> {
        let Some(class) = self.classes.get_mut(id) else {
            return Ok(());
        };
        let capture_paint = self.style_precedence_facts.inline_paint.is_none();
        let mut paint_styles = Vec::new();
        class.relation_endpoint_facade_candidate = false;
        for (index, style) in raw.split(',').enumerate() {
            checkpoint_items(index, control)?;
            let style = style.trim();
            if style.is_empty() {
                continue;
            }
            self.budget.admit_style(ReplayCost::strings([style]))?;
            let paint = capture_paint && style::is_safe_paint_declaration(style);
            if paint {
                let mut witness_cost = ReplayCost::strings([style]);
                if paint_styles.is_empty() {
                    witness_cost.record(id.len());
                }
                self.budget.admit_style(witness_cost)?;
            }
            class.styles.push(style.to_owned());
            if paint {
                paint_styles.push(style.to_owned());
            }
        }
        if !paint_styles.is_empty() {
            self.style_precedence_facts.inline_paint =
                Some(class_typed::ClassStyleDeclarationWitness::new(
                    id.to_string(),
                    paint_styles,
                    style_event_ordinal,
                ));
        }
        Ok(())
    }

    fn define_classes(
        &mut self,
        ids: &[String],
        raw: &str,
        control: &OperationControl,
    ) -> Result<(), ReplayError> {
        let mut styles = Vec::new();
        let mut text_styles = Vec::new();
        let mut paint = Vec::new();
        let mut typography = Vec::new();
        let mut class_cost = ReplayCost::default();
        for (index, style) in raw.split(',').enumerate() {
            checkpoint_items(index, control)?;
            let style = style.trim();
            if style.is_empty() {
                continue;
            }
            let mut cost = ReplayCost::default();
            cost.record(style.len());
            class_cost.record(style.len());
            let derive_text = style.contains("color");
            if derive_text {
                let extra = style.matches("fill").count().saturating_mul(2);
                cost.record(style.len().saturating_add(extra));
            }
            self.budget.admit_style(cost.repeat(ids.len()))?;
            styles.push(style);
            if derive_text {
                text_styles.push(style.replace("fill", "bgFill"));
            }
            if style::is_safe_paint_declaration(style) {
                paint.push(style);
            }
            if self.style_precedence_facts.classdef_typography.is_none()
                && style::is_safe_typography_declaration(style)
            {
                typography.push(style);
            }
        }
        for (index, id) in ids.iter().enumerate() {
            checkpoint_items(index, control)?;
            let ordinal = self.take_style_event_ordinal();
            self.record_definition_witnesses(id, &paint, &typography, ordinal, control)?;
            if !self.style_classes.contains_key(id) {
                let mut cost = ReplayCost::default();
                cost.record(id.len());
                cost.record(id.len());
                self.budget.admit_style(cost)?;
                self.style_classes.insert(
                    id.clone(),
                    StyleClass {
                        id: id.clone(),
                        ..Default::default()
                    },
                );
            }
            let entry = &mut self.style_classes[id];
            extend_styles(&mut entry.styles, &styles, control)?;
            extend_styles(&mut entry.text_styles, &text_styles, control)?;

            if !styles.is_empty() {
                for start in (0..self.classes.len()).step_by(CSS_BLOCK) {
                    checkpoint_items(start, control)?;
                    let end = (start + CSS_BLOCK).min(self.classes.len());
                    let classes = &mut self.classes[start..end];
                    let mut candidates = u128::MAX;
                    if classes.len() == CSS_BLOCK {
                        let index = start / CSS_BLOCK;
                        if index == self.css_candidates.len() {
                            self.css_candidates.push(CssCandidates::new(classes));
                        }
                        let block = &mut self.css_candidates[index];
                        candidates = block.candidates(id, classes);
                        // Failed admission leaves the budget untouched. Replay that
                        // block individually to report the exact first excess.
                        if candidates == 0
                            && self.budget.scan_style(block.scan_cost(id.len())).is_ok()
                        {
                            continue;
                        }
                    }
                    for (offset, class) in classes.values_mut().enumerate() {
                        if id.len() > class.css_classes.len() {
                            self.budget.scan_style(0)?;
                            continue;
                        }
                        self.budget.scan_style(class.css_classes.len())?;
                        if candidates & (1 << offset) != 0 && class.css_classes.contains(id) {
                            self.budget.admit_style(class_cost)?;
                            extend_styles(&mut class.styles, &styles, control)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn record_definition_witnesses(
        &mut self,
        id: &str,
        paint_styles: &[&str],
        typography_styles: &[&str],
        style_event_ordinal: usize,
        control: &OperationControl,
    ) -> Result<(), ReplayError> {
        if !typography_styles.is_empty()
            && self.style_precedence_facts.classdef_typography.is_none()
        {
            let styles = clone_styles(
                typography_styles,
                ReplayCost::strings([id]),
                &mut self.budget,
                control,
            )?;
            self.style_precedence_facts.classdef_typography =
                Some(class_typed::ClassStyleDeclarationWitness::new(
                    id.to_string(),
                    styles,
                    style_event_ordinal,
                ));
        }
        if !paint_styles.is_empty()
            && self
                .style_precedence_facts
                .assignment_before_definition_copy
                .is_none()
            && let Some(assignment) = self.explicit_css_assignments.get(id)
        {
            let styles = clone_styles(
                paint_styles,
                ReplayCost::strings([id, &assignment.target]),
                &mut self.budget,
                control,
            )?;
            self.style_precedence_facts
                .assignment_before_definition_copy =
                Some(class_typed::ClassStylePrecedenceWitness::new(
                    id.to_string(),
                    assignment.target.clone(),
                    styles,
                    assignment.style_event_ordinal,
                    style_event_ordinal,
                ));
        }
        if !paint_styles.is_empty() {
            let styles = clone_styles(
                paint_styles,
                ReplayCost::strings([id]),
                &mut self.budget,
                control,
            )?;
            self.paint_class_definitions.insert(
                id.to_string(),
                PaintClassDefinition {
                    styles,
                    style_event_ordinal,
                },
            );
        }
        Ok(())
    }

    fn current_namespace(&self) -> Option<&str> {
        self.namespace_stack.last().map(|(id, _)| id.as_str())
    }

    fn add_note(&mut self, class_id: Option<String>, text: &str) -> Result<(), ReplayError> {
        let note_id = format!("note{}", self.notes.len());
        if let Some((id, _)) = self.namespace_stack.last() {
            self.budget
                .admit_namespace(id.len().saturating_add(note_id.len()))?;
        }
        let parent = self.current_namespace().map(str::to_string);
        self.notes.push(ClassNote {
            id: note_id,
            class_id,
            text: text.to_string(),
            parent,
        });
        Ok(())
    }

    fn add_namespace(
        &mut self,
        id: &str,
        label: Option<String>,
        control: &OperationControl,
    ) -> Result<(), ReplayError> {
        let parent_depth = self.namespace_stack.last().map_or(0, |(_, depth)| *depth);
        let mut depth = parent_depth;
        for (index, _) in id.split('.').enumerate() {
            checkpoint_items(index, control)?;
            depth = ReplayBudget::namespace_depth(depth, 1)?;
        }
        let prefix_len = self
            .namespace_stack
            .last()
            .map_or(0, |(id, _)| id.len() + 1);
        self.budget
            .admit_namespace(prefix_len.saturating_add(id.len()))?;
        let qualified_id = self
            .current_namespace()
            .map_or_else(|| id.to_owned(), |prefix| format!("{prefix}.{id}"));
        let label = label
            .as_deref()
            .map(|label| sanitize_text_controlled(label, self.config, control))
            .transpose()?;
        if let Some(ns) = self.namespaces.get_mut(&qualified_id) {
            ns.explicit = true;
            if let Some(label) = label {
                self.budget.admit_namespace(label.len())?;
                ns.label = label;
            }
            self.namespace_stack.push((qualified_id, depth));
            return Ok(());
        }

        let mut parent = self
            .namespace_stack
            .last()
            .map(|(prefix, _)| prefix.trim_start_matches('.'));
        let mut end = prefix_len;
        let mut label = label;
        for (index, part) in id.split('.').enumerate() {
            checkpoint_items(index, control)?;
            end += part.len();
            self.budget.admit_namespace(end)?;
            let current_id = qualified_id[..end].trim_start_matches('.');
            let is_leaf = end == qualified_id.len();
            end += 1;
            let node_label = if is_leaf { label.take() } else { None };
            let label_bytes = node_label.as_ref().map_or(part.len(), String::len);

            if let Some(ns) = self.namespaces.get_mut(current_id) {
                if is_leaf {
                    self.budget.admit_namespace(label_bytes)?;
                    ns.explicit = true;
                    ns.label = node_label.unwrap_or_else(|| part.to_owned());
                }
                if ns.parent.is_none()
                    && let Some(parent) = parent
                {
                    self.budget.admit_namespace(parent.len())?;
                    ns.parent = Some(parent.to_owned());
                }
            } else {
                self.budget.admit_namespace(
                    current_id
                        .len()
                        .saturating_mul(2)
                        .saturating_add(label_bytes)
                        .saturating_add(parent.map_or(0, str::len)),
                )?;
                self.namespaces.insert(
                    current_id.to_owned(),
                    Namespace {
                        id: current_id.to_owned(),
                        label: node_label.unwrap_or_else(|| part.to_owned()),
                        class_ids: Vec::new(),
                        note_ids: Vec::new(),
                        parent: parent.map(str::to_owned),
                        explicit: is_leaf,
                    },
                );
            }
            parent = Some(current_id);
        }
        self.namespace_stack.push((qualified_id, depth));
        Ok(())
    }

    fn pop_namespace(&mut self) {
        self.namespace_stack.pop();
    }

    fn add_classes_to_namespace(
        &mut self,
        namespace: &str,
        class_names: &[String],
        control: &OperationControl,
    ) -> Result<(), ReplayError> {
        let namespace = self.current_namespace().unwrap_or(namespace);
        let Some(namespace_index) = self.namespaces.get_index_of(namespace) else {
            return Ok(());
        };
        let namespace_len = namespace.len();
        for (index, name) in class_names.iter().enumerate() {
            checkpoint_items(index, control)?;
            let (class_name, type_param) = self.split_class_name_and_type(name);
            let class = Self::ensure_class(&mut self.classes, class_name, type_param, false);
            if class.parent != Some(namespace_index) {
                let class_id_len = class.id.len();
                self.budget.admit_namespace(
                    namespace_len
                        .saturating_mul(2)
                        .saturating_add(1)
                        .saturating_add(class_id_len.saturating_mul(3)),
                )?;
                class.parent = Some(namespace_index);
            }
        }
        Ok(())
    }

    fn existing_relation_class_id(&self, class_name: &str) -> Option<String> {
        if self.classes.contains_key(class_name) {
            return Some(class_name.to_string());
        }

        None
    }

    fn add_relation_class(&mut self, id: &str) -> String {
        let (class_name, _) = self.split_class_name_and_type(id);
        if let Some(existing_id) = self.existing_relation_class_id(&class_name) {
            return existing_id;
        }

        self.add_class_with_origin(id, true);
        class_name
    }

    fn namespace_facade_aliases(
        &self,
        control: &OperationControl,
    ) -> OperationControlResult<BTreeMap<String, String>> {
        let mut qualified_members = BTreeMap::<String, (usize, String)>::new();
        for (index, namespace) in self.namespaces.values().enumerate() {
            checkpoint_items(index, control)?;
            for (index, class_id) in namespace.class_ids.iter().enumerate() {
                checkpoint_items(index, control)?;
                let qualified_id = format!("{}.{}", namespace.id, class_id);
                let namespace_len = namespace.id.len();
                match qualified_members.get(&qualified_id) {
                    Some((existing_len, _)) if *existing_len >= namespace_len => {}
                    _ => {
                        qualified_members
                            .insert(qualified_id, (namespace_len, class_id.to_string()));
                    }
                }
            }
        }

        let mut aliases = BTreeMap::new();
        for (index, class) in self.classes.values().enumerate() {
            checkpoint_items(index, control)?;
            if class.relation_endpoint_facade_candidate
                && let Some((qualified_id, (_, target))) =
                    qualified_members.remove_entry(class.id.as_str())
            {
                aliases.insert(qualified_id, target);
            }
        }
        Ok(aliases)
    }

    fn add_relation(&mut self, mut rel: RelationData) {
        let original_id1 = rel.id1.clone();
        let original_id2 = rel.id2.clone();

        let invalid_types = [
            REL_LOLLIPOP,
            REL_AGGREGATION,
            REL_COMPOSITION,
            REL_DEPENDENCY,
            REL_EXTENSION,
        ];

        if rel.relation.type1 == REL_LOLLIPOP && !invalid_types.contains(&rel.relation.type2) {
            let id2_name = self.add_relation_class(&original_id2);
            let iface_id = format!("interface{}", self.interfaces.len());
            self.interfaces.push(Interface {
                id: iface_id.clone(),
                label: rel.id1.clone(),
                class_id: id2_name.clone(),
            });
            rel.id1 = iface_id;
            rel.id2 = id2_name;
        } else if rel.relation.type2 == REL_LOLLIPOP && !invalid_types.contains(&rel.relation.type1)
        {
            let id1_name = self.add_relation_class(&original_id1);
            let iface_id = format!("interface{}", self.interfaces.len());
            self.interfaces.push(Interface {
                id: iface_id.clone(),
                label: rel.id2.clone(),
                class_id: id1_name.clone(),
            });
            rel.id1 = id1_name;
            rel.id2 = iface_id;
        } else {
            let id1_name = self.add_relation_class(&original_id1);
            let id2_name = self.add_relation_class(&original_id2);
            rel.id1 = id1_name;
            rel.id2 = id2_name;
        }

        self.relations.push(rel);
    }

    pub(super) fn apply(
        &mut self,
        action: Action,
        warning_facts: Option<&mut Vec<DiagramWarningFact>>,
        control: &OperationControl,
    ) -> Result<(), ReplayError> {
        match action {
            Action::SetDirection(d) => {
                self.set_direction(&d);
                Ok(())
            }
            Action::SetAccTitle(t) => {
                self.acc_title = Some(t);
                Ok(())
            }
            Action::SetAccDescr(t) => {
                self.acc_descr = Some(t);
                Ok(())
            }

            Action::AddNamespace { id, label } => self.add_namespace(&id, label, control),
            Action::AddClassesToNamespace {
                namespace,
                class_ids,
            } => self.add_classes_to_namespace(&namespace, &class_ids, control),
            Action::PopNamespace => {
                self.pop_namespace();
                Ok(())
            }

            Action::AddClass { id } => {
                self.add_class(&id);
                Ok(())
            }
            Action::SetClassLabel { id, label } => {
                self.set_class_label(&id, &label);
                Ok(())
            }
            Action::SetCssClass { ids, css_class } => {
                let style_event_ordinal = self.take_style_event_ordinal();
                self.set_css_class(&ids, &css_class, Some(style_event_ordinal), control)
            }
            Action::SetCssStyle { id, raw } => {
                let style_event_ordinal = self.take_style_event_ordinal();
                self.set_css_style(&id, &raw, style_event_ordinal, control)
            }
            Action::DefineClasses { ids, raw } => self.define_classes(&ids, &raw, control),
            Action::SetLink { id, url, target } => self.set_link(&id, &url, target, control),
            Action::SetTooltip { id, tooltip } => self.set_tooltip(&id, &tooltip, control),
            Action::SetClickEvent { id, function, args } => {
                self.set_click_event(&id, &function, args, control)
            }
            Action::AddMembers { id, members } => {
                self.add_members(&id, members.into_iter().rev(), control)
            }
            Action::AddMember { id, member } => {
                let cleaned = self.cleanup_label(&member);
                self.add_members(&id, std::iter::once(cleaned), control)
            }
            Action::AddAnnotation { id, annotation } => {
                self.add_annotation(&id, &annotation);
                Ok(())
            }
            Action::AddRelation { mut data } => {
                if let Some(t) = data.title.take() {
                    data.title = Some(self.cleanup_label(&t));
                }
                if let Some(t) = data.relation_title1.take() {
                    data.relation_title1 = Some(sanitize_text(
                        t.trim_matches(is_ecmascript_whitespace),
                        self.config,
                    ));
                }
                if let Some(t) = data.relation_title2.take() {
                    data.relation_title2 = Some(sanitize_text(
                        t.trim_matches(is_ecmascript_whitespace),
                        self.config,
                    ));
                }
                self.add_relation(data);
                Ok(())
            }
            Action::AddNote { class_id, text } => self.add_note(class_id, &text),
            Action::WarnIgnoredStatement { span } => {
                if let Some(facts) = warning_facts {
                    facts.push(
                        DiagramWarningFact::new(
                            CLASS_IGNORED_STATEMENT_WARNING_RULE_ID,
                            "Merman parsed this statement as a bare class name and ignored it. Use `class <name>` to declare a class.",
                        )
                        .with_span(span),
                    );
                }
                Ok(())
            }
        }
    }

    fn rebuild_namespace_memberships(
        &mut self,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        for (index, (id, class_node)) in self.classes.iter().enumerate() {
            checkpoint_items(index, control)?;
            let Some(parent) = class_node.parent else {
                continue;
            };
            // `classes` is an IndexMap keyed by unique class IDs, so rebuilding
            // membership cannot introduce a duplicate class entry.
            if let Some((_, ns)) = self.namespaces.get_index_mut(parent) {
                ns.class_ids.push(id.clone());
            }
        }
        for (index, note) in self.notes.iter().enumerate() {
            checkpoint_items(index, control)?;
            let Some(parent) = note.parent.as_deref() else {
                continue;
            };
            // Notes receive monotonic synthetic IDs at insertion time, so the
            // rebuild pass can append directly without an O(N^2) membership scan.
            if let Some(ns) = self.namespaces.get_mut(parent) {
                ns.note_ids.push(note.id.clone());
            }
        }
        Ok(())
    }

    pub(super) fn into_semantic_model(
        mut self,
        diagram_type: &str,
        control: &OperationControl,
    ) -> OperationControlResult<class_typed::ClassDiagramModel> {
        self.rebuild_namespace_memberships(control)?;
        let namespace_facade_aliases = self.namespace_facade_aliases(control)?;

        let classes = collect_controlled(self.classes.into_iter(), control, |(id, class)| {
            let parent = class
                .parent
                .and_then(|index| self.namespaces.get_index(index))
                .map(|(id, _)| id.clone());
            Ok((id, class.into_typed(parent, control)?))
        })?;

        let relations = collect_controlled(
            self.relations.into_iter().enumerate(),
            control,
            |(index, relation)| {
                Ok(class_typed::ClassRelation {
                    id: index.to_string(),
                    id1: relation.id1,
                    id2: relation.id2,
                    relation_title_1: relation.relation_title1,
                    relation_title_2: relation.relation_title2,
                    title: relation.title.unwrap_or_default(),
                    relation: class_typed::RelationShape {
                        type1: relation.relation.type1,
                        type2: relation.relation.type2,
                        line_type: relation.relation.line_type,
                    },
                })
            },
        )?;

        let notes =
            collect_controlled(
                self.notes.into_iter(),
                control,
                |note| Ok(note.into_typed()),
            )?;
        let interfaces = collect_controlled(self.interfaces.into_iter(), control, |interface| {
            Ok(interface.into_typed())
        })?;
        let namespaces = collect_controlled(self.namespaces.into_iter(), control, |(id, ns)| {
            Ok((id, ns.into_typed()))
        })?;
        let style_classes =
            collect_controlled(self.style_classes.into_iter(), control, |(id, sc)| {
                Ok((id, sc.into_typed()))
            })?;

        let model = class_typed::ClassDiagramModel {
            diagram_type: diagram_type.to_string(),
            direction: self.direction,
            acc_title: self.acc_title,
            acc_descr: self.acc_descr,
            classes,
            relations,
            notes,
            interfaces,
            namespaces,
            namespace_facade_aliases,
            style_classes,
            style_precedence_facts: class_typed::ClassStylePrecedenceFacts::from_witnesses(
                self.style_precedence_facts
                    .assignment_before_definition_copy,
                self.style_precedence_facts
                    .definition_before_assignment_no_backfill,
                self.style_precedence_facts.inline_paint,
                self.style_precedence_facts.classdef_typography,
            ),
            constants: class_typed::ClassConstants {
                line_type: class_typed::ClassLineTypeConstants {
                    line: LINE_SOLID,
                    dotted_line: LINE_DOTTED,
                },
                relation_type: class_typed::ClassRelationTypeConstants {
                    none: REL_NONE,
                    aggregation: REL_AGGREGATION,
                    extension: REL_EXTENSION,
                    composition: REL_COMPOSITION,
                    dependency: REL_DEPENDENCY,
                    lollipop: REL_LOLLIPOP,
                },
            },
        };
        control.checkpoint()?;
        Ok(model)
    }
}

fn collect_controlled<Input, Output, Collection: FromIterator<Output>>(
    items: impl Iterator<Item = Input>,
    control: &OperationControl,
    mut convert: impl FnMut(Input) -> OperationControlResult<Output>,
) -> OperationControlResult<Collection> {
    items
        .enumerate()
        .map(|(index, item)| {
            checkpoint_items(index, control)?;
            convert(item)
        })
        .collect()
}

fn extend_styles(
    output: &mut Vec<String>,
    styles: &[impl AsRef<str>],
    control: &OperationControl,
) -> OperationControlResult<()> {
    for (index, style) in styles.iter().enumerate() {
        checkpoint_items(index, control)?;
        output.push(style.as_ref().to_owned());
    }
    Ok(())
}

fn clone_styles(
    styles: &[impl AsRef<str>],
    mut cost: ReplayCost,
    budget: &mut ReplayBudget,
    control: &OperationControl,
) -> Result<Vec<String>, ReplayError> {
    for (index, style) in styles.iter().enumerate() {
        checkpoint_items(index, control)?;
        cost.record(style.as_ref().len());
    }
    budget.admit_style(cost)?;
    let mut output = Vec::new();
    extend_styles(&mut output, styles, control)?;
    Ok(output)
}

#[test]
fn alternating_css_updates_only_index_appended_bytes_and_preserve_scan_budget() {
    let config = MermaidConfig::empty_object();
    let control = OperationControl::new();
    let mut db = ClassDb::new(&config);
    let long = "a".repeat(4096);
    let missing = ["b".repeat(4200)];
    for slot in 0..CSS_BLOCK {
        let id = format!("C{slot}");
        db.add_class(&id);
        if slot < 127 {
            db.set_css_class(&id, &long, None, &control).unwrap();
        }
    }
    let mut expected = ReplayBudget::default();
    for _ in 0..600 {
        db.set_css_class("C127", "z", None, &control).unwrap();
        db.define_classes(&missing, "fill:red", &control).unwrap();
        expected.scan_style(CSS_BLOCK).unwrap();
    }
    assert!(db.css_candidates[0].masks.is_none());
    assert!(db.classes.values().all(|class| class.styles.is_empty()));

    db.define_classes(&["z".into()], "fill:blue", &control)
        .unwrap();
    let initial: usize = db.classes.values().map(|c| c.css_classes.len()).sum();
    expected.scan_style(initial).unwrap();
    for _ in 0..600 {
        db.set_css_class("C127", "z", None, &control).unwrap();
        db.define_classes(&missing, "fill:red", &control).unwrap();
        expected.scan_style(CSS_BLOCK).unwrap();
    }
    db.set_css_class("C127", "界", None, &control).unwrap();
    let block = &db.css_candidates[0];
    assert_eq!(
        block.masks.as_ref().unwrap().indexed_bytes,
        initial + 1200 + 4
    );
    for name in ["z 界", " z 界"] {
        db.define_classes(&[name.into()], "stroke:black", &control)
            .unwrap();
        for class in db.classes.values() {
            expected.scan_style(class.css_classes.len()).unwrap();
        }
    }
    assert_eq!(
        db.classes["C127"].styles,
        ["fill:blue", "stroke:black", "stroke:black"]
    );
    assert!(db.classes[..127].values().all(|c| c.styles.is_empty()));

    // Leave just five unit scans. The sixth must report the same first
    // excess as a per-class replay, even after a failed bulk admission.
    let used = 1200 * CSS_BLOCK + initial + 2 * (initial + 1200 + 4);
    let padding = 256 * 1024 * 1024 - used - 5;
    expected.scan_style(padding).unwrap();
    db.budget.scan_style(padding).unwrap();
    let error = (0..CSS_BLOCK)
        .try_for_each(|_| expected.scan_style(0))
        .unwrap_err();
    let actual = db
        .define_classes(&missing, "fill:red", &control)
        .unwrap_err();
    assert_eq!(format!("{actual:?}"), format!("{error:?}"));
}

#[test]
fn indexed_css_replay_matches_substrings_across_assignments_and_blocks() {
    let config = MermaidConfig::empty_object();
    let control = OperationControl::new();
    let mut db = ClassDb::new(&config);
    for i in 0..=2 * CSS_BLOCK {
        db.add_class(&format!("C{i}"));
    }
    db.define_classes(&["missing".into()], "fill:red", &control)
        .unwrap();
    db.set_css_class("C127,C128,C256", "pre熱blue", None, &control)
        .unwrap();
    db.define_classes(
        &["熱".into(), "blu".into(), "ue".into()],
        "color:red",
        &control,
    )
    .unwrap();
    db.set_css_class("C0", "blue", None, &control).unwrap();
    db.define_classes(&["blue".into()], "fill:green", &control)
        .unwrap();
    for (i, class) in db.classes.values().enumerate() {
        match i {
            0 => assert_eq!(class.styles, ["fill:green"]),
            127 | 128 | 256 => assert_eq!(
                class.styles,
                ["color:red", "color:red", "color:red", "fill:green"]
            ),
            _ => assert!(class.styles.is_empty()),
        }
    }
    for n in 0..20 {
        let expected: usize = db.classes[..CSS_BLOCK]
            .values()
            .map(|class| {
                let len = class.css_classes.len();
                if len < n { 1 } else { len }
            })
            .sum();
        assert_eq!(db.css_candidates[0].scan_cost(n), expected);
    }
}

fn class_list_contains(classes: &str, expected: &str) -> bool {
    classes
        .split(|ch: char| ch.is_ascii_whitespace() || ch == ',')
        .any(|class_name| class_name == expected)
}
