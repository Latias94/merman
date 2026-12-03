#[cfg(feature = "editor-facts")]
use super::AgentflowIdentifierKind;
use super::{AgentflowAuthoredStyles, Declaration, ParseFailure, Parser};
use crate::flowchart::retained::{
    RetainedMaterialization, extend_styles, style_size, unique_link_style_positions,
};
use crate::flowchart::{ClickAction, PresentationStatement, lex_presentation_statement};
use merman_markup::{sanitize::sanitize_text_controlled, url::format_url_with_checkpoints};
use merman_model::SourceSpan;
use merman_model::families::flowchart::FlowEdgeDefaults;
use serde_json::{Map, Value};
use std::cell::Cell;

const RETAINED_PRESENTATION_COUNTERS: &str = "";

type StatementBudget = Result<RetainedMaterialization, &'static str>;

thread_local! {
    static STATEMENT_BUDGET: Cell<Option<StatementBudget>> = const { Cell::new(None) };
}

struct StatementBudgetScope(Option<StatementBudget>);

impl StatementBudgetScope {
    fn enter(budget: RetainedMaterialization) -> Self {
        Self(STATEMENT_BUDGET.replace(Some(Ok(budget))))
    }

    fn charge(copies: usize, bytes: usize, items: usize) -> bool {
        STATEMENT_BUDGET.with(|slot| {
            let Some(Ok(mut budget)) = slot.get() else {
                return false;
            };
            let result = budget.charge(copies, bytes, items).map(|()| budget);
            slot.set(Some(result));
            result.is_ok()
        })
    }

    fn result(&self) -> StatementBudget {
        STATEMENT_BUDGET
            .get()
            .ok_or(crate::flowchart::retained::LIMIT_ERROR)?
    }
}

impl Drop for StatementBudgetScope {
    fn drop(&mut self) {
        STATEMENT_BUDGET.set(self.0);
    }
}

pub(super) fn add_edge(authored: &mut AgentflowAuthoredStyles, id: &str, label_type: Option<&str>) {
    let edge = authored.edges.entry(id.to_string()).or_default();
    edge.label_type = Some(label_type.unwrap_or("text").to_string());
    if let Some(interpolate) = authored
        .edge_defaults
        .as_ref()
        .and_then(|defaults| defaults.interpolate.as_ref())
        && StatementBudgetScope::charge(1, interpolate.len(), 1)
    {
        edge.interpolate = Some(interpolate.clone());
    }
}

pub(super) fn attach_edge_metadata(
    authored: &mut AgentflowAuthoredStyles,
    id: &str,
    metadata: &Map<String, Value>,
) {
    let edge = authored.edges.entry(id.to_string()).or_default();
    if let Some(value) = metadata.get("curve").and_then(Value::as_str) {
        edge.interpolate = Some(value.to_string());
    }
    if let Some(value) = metadata.get("animate").and_then(Value::as_bool) {
        edge.animate = Some(value);
    }
    if let Some(value) = metadata.get("animation").and_then(Value::as_str) {
        edge.animation = Some(value.to_string());
    }
}

impl Parser<'_> {
    pub(super) fn assign_class(&mut self, ids: &str, class: &str) {
        for (index, id) in ids.split(',').enumerate() {
            if index.is_multiple_of(128) && self.control.checkpoint().is_err() {
                return;
            }
            if !StatementBudgetScope::charge(self.class_destinations(id), class.len(), 1) {
                return;
            }
            self.assign_class_to_id(id, class);
        }
    }

    fn assign_class_to_id(&mut self, id: &str, class: &str) {
        if let Some(node) = self.authored.nodes.get_mut(id) {
            node.classes.push(class.to_string());
        }
        if let Some(edge) = self.authored.edges.get_mut(id) {
            edge.classes.push(class.to_string());
        }
        if self.sub_graph_index.contains_key(id) {
            self.authored
                .subgraph_classes
                .entry(id.to_string())
                .or_default()
                .push(class.to_string());
        }
    }

    fn presentation_budget(&self) -> RetainedMaterialization {
        self.diagnostic_spans
            .get(RETAINED_PRESENTATION_COUNTERS)
            .map_or_else(RetainedMaterialization::default, |counters| {
                RetainedMaterialization {
                    bytes: counters.start,
                    items: counters.end,
                }
            })
    }

    fn class_destinations(&self, id: &str) -> usize {
        usize::from(self.authored.nodes.contains_key(id))
            + usize::from(self.authored.edges.contains_key(id))
            + usize::from(self.sub_graph_index.contains_key(id))
    }

    fn store_presentation_budget(&mut self, budget: RetainedMaterialization) {
        let counters = SourceSpan::new(budget.bytes, budget.items);
        if let Some(slot) = self
            .diagnostic_spans
            .get_mut(RETAINED_PRESENTATION_COUNTERS)
        {
            *slot = counters;
        } else if budget.bytes != 0 || budget.items != 0 {
            self.diagnostic_spans
                .insert(RETAINED_PRESENTATION_COUNTERS.into(), counters);
        }
    }

    fn parse_vertex_or_edge_statement(
        &mut self,
        source: &str,
        start: usize,
    ) -> Result<bool, ParseFailure> {
        let scope = StatementBudgetScope::enter(self.presentation_budget());
        let result = self
            .parse_edge_statement(source, start, source)
            .and_then(|parsed| {
                if parsed {
                    Ok(())
                } else {
                    self.parse_node_statement(source, start, source)
                }
            });
        let budget = scope
            .result()
            .map_err(|error| self.failure(error, SourceSpan::new(start, start + source.len())))?;
        result?;
        self.store_presentation_budget(budget);
        Ok(true)
    }

    pub(super) fn parse_presentation_statement(
        &mut self,
        source: &str,
        start: usize,
    ) -> Result<bool, ParseFailure> {
        let Some(result) =
            lex_presentation_statement(source, self.control).map_err(ParseFailure::Cancelled)?
        else {
            return self.parse_vertex_or_edge_statement(source, start);
        };
        let (_, statement, end) = result.map_err(|error| {
            self.failure(
                error.message,
                error
                    .span
                    .map(|span| SourceSpan::new(start + span.start, start + span.end))
                    .unwrap_or(SourceSpan::new(start, start + source.len())),
            )
        })?;
        if !source[end..].trim().is_empty() {
            return Err(self.failure(
                "unexpected content after presentation directive",
                SourceSpan::new(start + end, start + source.len()),
            ));
        }
        let span = SourceSpan::new(start, start + end);
        let mut budget = self.presentation_budget();
        match statement {
            PresentationStatement::Style(style) => {
                if style.styles.is_empty() || !super::is_style_identifier(&style.target) {
                    return Err(
                        self.failure("expected style value", SourceSpan::new(start, start + end))
                    );
                }
                let Some(target_span) = style.target_span else {
                    return Err(
                        self.failure("expected style target", SourceSpan::new(start, start + end))
                    );
                };
                let id_span = SourceSpan::new(start + target_span.start, start + target_span.end);
                // style calls addVertex; unlike class it creates an unknown node, but its statement
                // contributes no members to the enclosing flow. Edge ids return before node mutation.
                if !self.authored.edges.contains_key(&style.target) {
                    let (bytes, _) =
                        style_size(&style.styles, self.control).map_err(ParseFailure::Cancelled)?;
                    budget
                        .charge(1, bytes, style.styles.len())
                        .map_err(|error| self.failure(error, span))?;
                    if style.target != "connectors" {
                        self.record_vertex_call(&style.target);
                    }
                    self.upsert_node(Declaration {
                        id: style.target.clone(),
                        id_span,
                        label: None,
                        label_type: None,
                        syntax_shape: None,
                        metadata: Map::new(),
                        metadata_span: None,
                        grid_nonfinite: Default::default(),
                        authored_shape: None,
                        class: None,
                    });
                    #[cfg(feature = "editor-facts")]
                    self.observe_identifier(
                        &style.target,
                        AgentflowIdentifierKind::NodeReferenceIfDeclared,
                        id_span,
                    );
                    self.authored
                        .nodes
                        .get_mut(&style.target)
                        .unwrap()
                        .styles
                        .extend(style.styles);
                }
            }
            PresentationStatement::ClassDef(class) => {
                if class.styles.is_empty()
                    || class.ids.iter().any(|id| !super::is_style_identifier(id))
                {
                    return Err(self.failure(
                        "expected class style value",
                        SourceSpan::new(start, start + end),
                    ));
                }
                let (bytes, _) =
                    style_size(&class.styles, self.control).map_err(ParseFailure::Cancelled)?;
                budget
                    .charge(class.ids.len(), bytes, class.styles.len())
                    .map_err(|error| self.failure(error, span))?;
                #[cfg(feature = "editor-facts")]
                let entries = class.ids.into_iter().zip(class.id_spans);
                #[cfg(not(feature = "editor-facts"))]
                let entries = class.ids;
                for entry in entries {
                    #[cfg(feature = "editor-facts")]
                    let (id, source_span) = entry;
                    #[cfg(not(feature = "editor-facts"))]
                    let id = entry;
                    self.control.checkpoint().map_err(ParseFailure::Cancelled)?;
                    if !self.authored.class_defs.contains_key(&id) {
                        budget
                            .charge(1, id.len(), 1)
                            .map_err(|error| self.failure(error, span))?;
                    }
                    extend_styles(
                        self.authored.class_defs.entry(id.clone()).or_default(),
                        &class.styles,
                        self.control,
                    )
                    .map_err(ParseFailure::Cancelled)?;
                    #[cfg(feature = "editor-facts")]
                    self.observe_identifier(
                        &id,
                        AgentflowIdentifierKind::ClassDefinition,
                        SourceSpan::new(start + source_span.start, start + source_span.end),
                    );
                }
            }
            PresentationStatement::ClassAssign(class) => {
                if !super::is_style_identifier(&class.class_name)
                    || class
                        .targets
                        .iter()
                        .any(|id| !super::is_style_identifier(id))
                {
                    return Err(self.failure(
                        "invalid class identifier",
                        SourceSpan::new(start, start + end),
                    ));
                }
                for (index, target) in class.targets.iter().enumerate() {
                    if index.is_multiple_of(128) {
                        self.control.checkpoint().map_err(ParseFailure::Cancelled)?;
                    }
                    budget
                        .charge(self.class_destinations(target), class.class_name.len(), 1)
                        .map_err(|error| self.failure(error, span))?;
                }
                #[cfg(feature = "editor-facts")]
                let entries = class.targets.into_iter().zip(class.target_spans);
                #[cfg(not(feature = "editor-facts"))]
                let entries = class.targets;
                for entry in entries {
                    #[cfg(feature = "editor-facts")]
                    let (target, source_span) = entry;
                    #[cfg(not(feature = "editor-facts"))]
                    let target = entry;
                    self.control.checkpoint().map_err(ParseFailure::Cancelled)?;
                    self.assign_class_to_id(&target, &class.class_name);
                    #[cfg(feature = "editor-facts")]
                    {
                        let span =
                            SourceSpan::new(start + source_span.start, start + source_span.end);
                        self.observe_identifier(
                            &target,
                            AgentflowIdentifierKind::NodeReference,
                            span,
                        );
                    }
                }
            }
            PresentationStatement::Click(click) => {
                let tooltip = click
                    .tooltip
                    .as_deref()
                    .map(|raw| sanitize_text_controlled(raw, self.config, self.control))
                    .transpose()
                    .map_err(ParseFailure::Cancelled)?;
                let mut link_count = 0;
                for (index, id) in click.ids.iter().flat_map(|ids| ids.split(',')).enumerate() {
                    if index.is_multiple_of(128) {
                        self.control.checkpoint().map_err(ParseFailure::Cancelled)?;
                    }
                    let (bytes, items) = tooltip
                        .as_ref()
                        .map_or((0, 0), |text| (text.len().saturating_add(id.len()), 1));
                    budget
                        .charge(1, bytes, items)
                        .and_then(|()| {
                            budget.charge(self.class_destinations(id), "clickable".len(), 1)
                        })
                        .map_err(|error| self.failure(error, span))?;
                    if self.authored.nodes.contains_key(id) {
                        link_count += 1;
                    }
                }
                let link = match &click.action {
                    ClickAction::Link { href, target } if link_count > 0 => {
                        let link = format_url_with_checkpoints(href, self.config, || {
                            self.control.checkpoint()
                        })
                        .map_err(ParseFailure::Cancelled)?;
                        let bytes = link
                            .as_ref()
                            .map_or(0, String::len)
                            .saturating_add(target.as_ref().map_or(0, String::len));
                        budget
                            .charge(link_count, bytes, 0)
                            .map_err(|error| self.failure(error, span))?;
                        link
                    }
                    _ => None,
                };
                #[cfg(feature = "editor-facts")]
                let entries = click.ids.iter().zip(&click.id_spans);
                #[cfg(not(feature = "editor-facts"))]
                let entries = &click.ids;
                for entry in entries {
                    #[cfg(feature = "editor-facts")]
                    let (ids, group_span) = entry;
                    #[cfg(not(feature = "editor-facts"))]
                    let ids = entry;
                    #[cfg(feature = "editor-facts")]
                    let mut offset = 0;
                    for id in ids.split(',') {
                        #[cfg(feature = "editor-facts")]
                        let span = {
                            let span = SourceSpan::new(
                                start + group_span.start + offset,
                                start + group_span.start + offset + id.len(),
                            );
                            offset += id.len() + 1;
                            span
                        };
                        self.control.checkpoint().map_err(ParseFailure::Cancelled)?;
                        if let Some(tooltip) = &tooltip {
                            self.authored
                                .tooltips
                                .insert(id.to_owned(), tooltip.clone());
                        }
                        self.assign_class_to_id(id, "clickable");
                        if let Some(node) = self.authored.nodes.get_mut(id) {
                            match &click.action {
                                ClickAction::Link { target, .. } => {
                                    node.link.clone_from(&link);
                                    node.link_target = target.clone();
                                }
                                ClickAction::Callback => {
                                    if self
                                        .config
                                        .as_value()
                                        .get("securityLevel")
                                        .and_then(Value::as_str)
                                        == Some("loose")
                                    {
                                        node.have_callback = true;
                                    }
                                }
                            }
                        }
                        #[cfg(feature = "editor-facts")]
                        self.observe_identifier(id, AgentflowIdentifierKind::NodeReference, span);
                    }
                }
            }
            PresentationStatement::LinkStyle(style) => {
                if style.styles.is_empty() && style.interpolate.is_none() {
                    return Err(self.failure(
                        "expected link style value",
                        SourceSpan::new(start, start + end),
                    ));
                }
                let positions = unique_link_style_positions(&style.positions, self.edges.len(), self.control)
                    .map_err(ParseFailure::Cancelled)?
                    .map_err(|index| self.failure(format!("The index {index} for linkStyle is out of bounds. Valid indices for linkStyle are between 0 and {}. (Help: Ensure that the index is within the range of existing edges.)", self.edges.len() as i128 - 1), span))?;
                let (bytes, has_fill) =
                    style_size(&style.styles, self.control).map_err(ParseFailure::Cancelled)?;
                let add_fill = !style.styles.is_empty() && !has_fill;
                let bytes = bytes.saturating_add(style.interpolate.as_ref().map_or(0, String::len));
                let items = style.styles.len() + usize::from(style.interpolate.is_some());
                budget
                    .charge(positions.len(), bytes, items)
                    .map_err(|error| self.failure(error, span))?;
                if add_fill {
                    budget
                        .charge(positions.iter().flatten().count(), "fill:none".len(), 1)
                        .map_err(|error| self.failure(error, span))?;
                }
                for (ordinal, position) in positions.into_iter().enumerate() {
                    if ordinal.is_multiple_of(128) {
                        self.control.checkpoint().map_err(ParseFailure::Cancelled)?;
                    }
                    let (styles, interpolate) = match position {
                        None => {
                            let defaults = self.authored.edge_defaults.get_or_insert_with(|| {
                                FlowEdgeDefaults {
                                    interpolate: None,
                                    style: Vec::new(),
                                }
                            });
                            (&mut defaults.style, &mut defaults.interpolate)
                        }
                        Some(index) => {
                            let edge = &self.edges[index];
                            let id = edge.id.as_deref().expect("push_edge assigns an id");
                            let edge = self
                                .authored
                                .edges
                                .get_mut(id)
                                .expect("push_edge records authored attributes");
                            (&mut edge.styles, &mut edge.interpolate)
                        }
                    };
                    if style.interpolate.is_some() {
                        interpolate.clone_from(&style.interpolate);
                    }
                    if !style.styles.is_empty() {
                        styles.clear();
                        extend_styles(styles, &style.styles, self.control)
                            .map_err(ParseFailure::Cancelled)?;
                        if add_fill && position.is_some() {
                            styles.push("fill:none".into());
                        }
                    }
                }
            }
        }
        self.store_presentation_budget(budget);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agentflow::{ParsedAgentflow, parse_agentflow_source_controlled};
    use crate::flowchart::retained::LIMIT_ERROR;
    use merman_model::{MermaidConfig, OperationControl};
    use std::fmt::Write;

    fn parser<'a>(config: &'a MermaidConfig, control: &'a OperationControl) -> Parser<'a> {
        Parser::new(
            "",
            config,
            None,
            #[cfg(feature = "editor-facts")]
            None,
            false,
            control,
        )
    }

    fn parse(source: &str, control: &OperationControl) -> ParsedAgentflow {
        parse_agentflow_source_controlled(source, &MermaidConfig::empty_object(), None, control)
            .unwrap()
            .unwrap_or_else(|issue| panic!("{}", issue.message))
    }

    #[test]
    fn agentflow_presentation_lex_and_inline_targets_observe_cancellation() {
        let directive = format!("classDef hot fill:{}", "x".repeat(32_768));
        let control = OperationControl::new();
        control.cancel_after_checkpoints(2);
        assert!(lex_presentation_statement(&directive, &control).is_err());

        let config = MermaidConfig::empty_object();
        let control = OperationControl::new();
        let mut parser = parser(&config, &control);
        parser.authored.nodes.insert("a".into(), Default::default());
        let _scope = StatementBudgetScope::enter(RetainedMaterialization::default());
        control.cancel_after_checkpoints(1);
        parser.assign_class(&("a,".repeat(512) + "a"), "hot");
        assert_eq!(parser.authored.nodes["a"].classes.len(), 128);
        assert!(control.checkpoint().is_err());
    }

    #[test]
    fn agentflow_default_curve_charges_every_inheriting_edge_before_copying() {
        let config = MermaidConfig::empty_object();
        let control = OperationControl::new();
        let mut parser = parser(&config, &control);
        assert!(
            parser
                .parse_presentation_statement("linkStyle default interpolate basis", 0)
                .unwrap_or_else(|_| panic!("expected linkStyle"))
        );
        parser.store_presentation_budget(RetainedMaterialization {
            bytes: 16 * 1024 * 1024 - "basis".len(),
            items: 199_999,
        });
        let statement = "a --> b & c";
        let result = parser.parse_presentation_statement(statement, 4);
        assert!(
            matches!(result, Err(ParseFailure::Syntax { message, span }) if message == LIMIT_ERROR && span == SourceSpan::new(4, 4 + statement.len()))
        );
        assert_eq!(
            parser.authored.edges["L_a_b_0"].interpolate.as_deref(),
            Some("basis")
        );
        assert_eq!(parser.authored.edges["L_a_c_0"].interpolate, None);

        let parsed = parse(
            "agentflow TB\nlinkStyle default interpolate basis\na --> b\nlinkStyle default interpolate linear\nb --> c\n",
            &control,
        );
        let edges = &parsed.model.authored.edges;
        assert_eq!(edges["L_a_b_0"].interpolate.as_deref(), Some("basis"));
        assert_eq!(edges["L_b_c_0"].interpolate.as_deref(), Some("linear"));
    }

    #[test]
    fn agentflow_inline_and_explicit_classes_charge_the_same_actual_receiver() {
        let config = MermaidConfig::empty_object();
        let control = OperationControl::new();
        for statement in ["a:::hot", "class a hot"] {
            let mut parser = parser(&config, &control);
            assert!(matches!(
                parser.parse_presentation_statement("a", 0),
                Ok(true)
            ));
            parser.store_presentation_budget(RetainedMaterialization {
                bytes: 16 * 1024 * 1024 - "hot".len(),
                items: 199_999,
            });
            assert!(matches!(
                parser.parse_presentation_statement(statement, 2),
                Ok(true)
            ));
            assert_eq!(parser.authored.nodes["a"].classes, ["hot"]);
            let budget = parser.presentation_budget();
            assert_eq!((budget.bytes, budget.items), (16 * 1024 * 1024, 200_000));
            assert!(matches!(
                parser.parse_presentation_statement("missing,absent:::hot", 0),
                Ok(true)
            ));
            let budget = parser.presentation_budget();
            assert_eq!((budget.bytes, budget.items), (16 * 1024 * 1024, 200_000));
        }
    }

    #[test]
    fn agentflow_style_and_classdef_charge_only_retained_values() {
        let config = MermaidConfig::empty_object();
        let control = OperationControl::new();
        let mut parser = parser(&config, &control);
        for statement in [
            "a edge@--> b",
            "style edge fill:red",
            "style a fill:red",
            "classDef hot,hot fill:red",
            "classDef hot stroke:blue",
        ] {
            assert!(
                matches!(parser.parse_presentation_statement(statement, 0), Ok(true)),
                "{statement}"
            );
        }
        let budget = parser.presentation_budget();
        assert_eq!(
            budget.bytes,
            "hot".len() + 3 * "fill:red".len() + "stroke:blue".len()
        );
        assert_eq!(budget.items, 5);
    }

    #[test]
    fn agentflow_retained_directives_reject_amplification() {
        let targets = "a,".repeat(128) + "a";
        let payload = "x".repeat(160_000);
        let positions = (0..129)
            .map(|index| index.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let edges = "a --> b\n".repeat(129);
        let config = MermaidConfig::empty_object();
        for body in [
            format!("classDef {targets} fill:{payload}"),
            format!("class {targets} {payload}"),
            format!("{targets}:::{payload}"),
            format!("click {targets} href \"https://example.com\" \"{payload}\""),
            format!("{edges}linkStyle {positions} stroke:{payload}"),
            format!(
                "classDef {targets} fill:{}\nclassDef {targets} stroke:{}",
                &payload[..80_000],
                &payload[..80_000]
            ),
            format!("classDef {}a fill:red,stroke:blue", "a,".repeat(100_000)),
        ] {
            let source = format!("agentflow TB\na\n{body}\n");
            let error =
                parse_agentflow_source_controlled(&source, &config, None, &OperationControl::new())
                    .unwrap()
                    .err()
                    .expect("retained presentation should be rejected");
            assert_eq!(error.message, crate::flowchart::retained::LIMIT_ERROR);
        }
    }

    #[test]
    fn agentflow_class_and_style_use_the_admitted_edge_ids() {
        let mut source = String::from("agentflow TB\n");
        let mut targets = Vec::new();
        for index in 0..384 {
            let id = format!("edge{index}");
            writeln!(source, "a {id}@--> n{index}").unwrap();
            targets.push(id);
        }
        for id in &targets {
            writeln!(source, "style {id} fill:red").unwrap();
        }
        writeln!(source, "class {},a,missing hot", targets.join(",")).unwrap();
        source.push_str("style fresh fill:blue\n");
        let parsed = parse(&source, &OperationControl::new());
        let authored = &parsed.model.authored;
        assert_eq!(authored.edges.len(), 384);
        assert!(
            authored
                .edges
                .values()
                .all(|edge| edge.classes == ["hot"] && edge.styles.is_empty())
        );
        assert!(!authored.nodes.contains_key("edge0"));
        assert_eq!(authored.nodes["a"].classes, ["hot"]);
        assert_eq!(authored.nodes["fresh"].styles, ["fill:blue"]);
        assert!(!authored.nodes.contains_key("missing"));
    }

    #[test]
    fn agentflow_click_and_link_style_preserve_presentation_results() {
        let targets = (0..96).map(|index| format!("n{index}")).collect::<Vec<_>>();
        let tooltip = "<b>text</b>".repeat(64);
        let positions = "0,".repeat(25_000) + "0";
        let source = format!(
            "agentflow TB\n{}\nclick {} href \"https://example.com\" \"{tooltip}\" _blank\na --> b\nlinkStyle {positions} interpolate basis stroke:{}\nlinkStyle 0,0 stroke:blue\n",
            targets.join(" & "),
            targets.join(","),
            "x".repeat(80_000)
        );
        let config = MermaidConfig::empty_object();
        let control = OperationControl::new();
        control.cancel_after_checkpoints(600);
        let parsed = parse(&source, &control);
        let authored = &parsed.model.authored;
        let expected =
            sanitize_text_controlled(&tooltip, &config, &OperationControl::new()).unwrap();
        assert!(!expected.is_empty());
        assert!(targets.iter().all(|id| authored.tooltips[id] == expected));
        assert_eq!(
            authored.nodes["n0"].link.as_deref(),
            Some("https://example.com/")
        );
        assert_eq!(authored.nodes["n0"].link_target.as_deref(), Some("_blank"));
        assert_eq!(
            authored.edges["L_a_b_0"].styles,
            ["stroke:blue", "fill:none"]
        );
        assert_eq!(
            authored.edges["L_a_b_0"].interpolate.as_deref(),
            Some("basis")
        );

        let source = "agentflow TB\nlinkStyle 7,9 stroke:red\n";
        let error =
            parse_agentflow_source_controlled(source, &config, None, &OperationControl::new())
                .unwrap()
                .err()
                .expect("out-of-bounds link index");
        assert_eq!(
            error.message,
            "The index 7 for linkStyle is out of bounds. Valid indices for linkStyle are between 0 and -1. (Help: Ensure that the index is within the range of existing edges.)"
        );
    }
}
