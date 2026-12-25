//! Native measurement admission for the labels selected by Flow renderers.

use crate::layout_config::FlowchartConfigView;
use merman_model::presentation::PresentationConfig;
use merman_model::{OperationControl, OperationPhase};
use merman_render_core::{
    html::{HtmlOutputError, HtmlSanitizeSink},
    mermaid_style::native_typography::UNSUPPORTED_NATIVE_TEXT_STYLES,
    resources::{OperationWorkError, OperationWorkMeter, RenderResourcePolicy, ResourceLimitPhase},
    text::create_text_html::{flowchart_label_html_source, flowchart_label_sanitize_config},
};

#[cfg(feature = "diagram-flowchart")]
mod flowchart_css;
#[cfg(feature = "diagram-flowchart")]
pub use flowchart_css::{unsupported_source_style, unsupported_source_style_with_meter};

fn bounded_admission(
    control: &OperationControl,
    inspect: impl FnOnce(&OperationWorkMeter) -> Result<Option<String>, OperationWorkError>,
) -> Result<Option<String>, OperationWorkError> {
    let meter =
        OperationWorkMeter::new_with_control(RenderResourcePolicy::default(), control.clone());
    inspect(&meter)
}

pub(super) fn charge_admission(
    meter: &OperationWorkMeter,
    units: usize,
) -> Result<(), OperationWorkError> {
    meter.charge_work(units, OperationPhase::Semantic)
}

fn flowchart_label_xhtml_for_typography_admission(
    label: &str,
    label_type: &str,
    config: &PresentationConfig,
    work_meter: &OperationWorkMeter,
) -> Result<String, OperationWorkError> {
    charge_admission(work_meter, 1 + label.len().div_ceil(64))?;
    let html = flowchart_label_html_source(label, label_type, config);
    // Sanitizer-removed attributes and encoded angle brackets cannot affect rendered typography.
    let parse_work = std::cell::Cell::new(0);
    work_meter.checkpoint(OperationPhase::Semantic)?;
    let max = work_meter
        .svg_byte_budget()
        .capacity_hint_limit()
        .unwrap_or(0);
    let sink = HtmlSanitizeSink::new(max, work_meter, &parse_work, OperationPhase::Semantic);
    let sanitize_config = flowchart_label_sanitize_config(config);
    match merman_markup::sanitize::sanitize_xhtml_with_sink(&html, sanitize_config.as_ref(), &sink)
    {
        Ok(html) => Ok(html),
        Err(merman_markup::sanitize::SanitizeFailure::Output(HtmlOutputError::Operation(
            error,
        ))) => Err(error),
        Err(merman_markup::sanitize::SanitizeFailure::Output(HtmlOutputError::Limit {
            attempted,
        })) => {
            work_meter.preflight_svg_byte_count(
                attempted,
                ResourceLimitPhase::SvgOutput,
                OperationPhase::Semantic,
            )?;
            Ok(String::new())
        }
        Err(_) => Ok(String::new()),
    }
}

/// Finds retained inline HTML typography that the caller's measurement policy cannot represent.
/// Admission uses the same Markdown projection and HTML normalization as SVG emission.
#[doc(hidden)]
pub fn unsupported_html_label_style(
    label: &str,
    label_type: &str,
    config: &PresentationConfig,
    unsupported_properties: &[&str],
    control: &OperationControl,
) -> Result<Option<String>, OperationWorkError> {
    bounded_admission(control, |meter| {
        unsupported_html_label_style_with_meter(
            label,
            label_type,
            config,
            unsupported_properties,
            meter,
        )
    })
}

fn plain_label_cannot_emit_html_style(label: &str, label_type: &str) -> bool {
    let bytes = label.as_bytes();
    if bytes.contains(&b'<') || bytes.contains(&b'&') {
        return false;
    }
    if label_type == "markdown"
        && (bytes.contains(&b'#') || label.contains('\u{fb02}') || label.contains('\u{00b6}'))
    {
        return false;
    }
    true
}

fn unsupported_html_label_style_with_meter(
    label: &str,
    label_type: &str,
    config: &PresentationConfig,
    unsupported_properties: &[&str],
    meter: &OperationWorkMeter,
) -> Result<Option<String>, OperationWorkError> {
    use cssparser::{Delimiter, Parser};
    use quick_xml::{Reader, events::Event};

    // Fast path: without `<` or `&` (and without Mermaid `#`/placeholder entities in markdown
    // mode), `flowchart_label_html_source` can only emit `<p>`, `<strong>`, `<em>`, `<br />`,
    // and `<i class="fa ..."></i>`, none of which carry inline `style` attributes. Only bypass
    // sanitization when a conservative upper bound on the XHTML output fits within `MaxSvgBytes`
    // and the operation is not cancelled, preserving exact budget/cancellation errors near limits.
    if plain_label_cannot_emit_html_style(label, label_type)
        && let Some(max) = meter.svg_byte_budget().capacity_hint_limit()
        && label.len().saturating_mul(6).saturating_add(16) <= max
    {
        charge_admission(meter, 1 + label.len().div_ceil(64))?;
        meter.checkpoint(OperationPhase::Semantic)?;
        let approx_html_len = if label
            .as_bytes()
            .iter()
            .all(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0c))
        {
            0
        } else {
            label.len().saturating_add("<p></p>".len())
        };
        charge_admission(meter, approx_html_len.div_ceil(64).saturating_add(1))?;
        return Ok(None);
    }

    let html = flowchart_label_xhtml_for_typography_admission(label, label_type, config, meter)?;
    charge_admission(meter, html.len().div_ceil(64))?;
    let mut tags = Reader::from_str(&html);
    tags.config_mut().check_end_names = false;
    tags.config_mut().allow_unmatched_ends = true;
    loop {
        charge_admission(meter, 1)?;
        let opening = match tags.read_event() {
            Ok(Event::Start(opening) | Event::Empty(opening)) => opening,
            Ok(Event::Eof) | Err(_) => break,
            _ => continue,
        };
        let Some(style) = opening
            .html_attributes()
            .with_checks(false)
            .filter_map(Result::ok)
            .find(|attr| attr.key.as_ref().eq_ignore_ascii_case("style"))
        else {
            continue;
        };
        let style = merman_model::text::decode_html_entities_to_unicode(style.value.as_ref());
        let element = opening.name().as_ref().to_ascii_lowercase();
        let mut declarations = Parser::new(&style);
        while !declarations.is_exhausted() {
            charge_admission(meter, 1)?;
            let declaration = declarations.parse_until_after(Delimiter::Semicolon, |declaration| {
                let property = declaration.expect_ident_cloned()?.to_ascii_lowercase();
                declaration.expect_colon()?;
                let first = declaration.next().ok().cloned();
                let inherits = matches!(
                    &first,
                    Some(cssparser::Token::Ident(value)) if value.eq_ignore_ascii_case("inherit")
                ) && (declaration.is_exhausted()
                    || (declaration.try_parse(cssparser::parse_important).is_ok()
                        && declaration.is_exhausted()));
                while declaration.next().is_ok() {}
                // Inheritance can override the intrinsic emphasis or code face modeled below.
                let overrides_element = match element.as_str() {
                    "strong" | "b" => matches!(property.as_str(), "font-weight" | "font"),
                    "cite" | "dfn" | "em" | "i" | "var" => {
                        matches!(property.as_str(), "font-style" | "font")
                    }
                    "code" | "kbd" | "samp" | "tt" => {
                        matches!(property.as_str(), "font-family" | "font")
                    }
                    _ => false,
                };
                Ok::<_, cssparser::ParseError<()>>((
                    property,
                    first.is_some(),
                    inherits && !overrides_element,
                ))
            });
            meter.checkpoint(OperationPhase::Semantic)?;
            if let Ok((property, true, false)) = declaration
                && (matches!(
                    property.as_str(),
                    "font-size" | "font-family" | "font-weight" | "font-style"
                ) || unsupported_properties
                    .iter()
                    .any(|name| property.eq_ignore_ascii_case(name)))
            {
                return Ok(Some(property));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
#[test]
fn plain_label_fast_path_preserves_inline_style_and_markdown_entity_detection() {
    let config = PresentationConfig::default();
    let control = OperationControl::new();
    for (label, label_type) in [
        ("Node 1: API Gateway (v2)", "text"),
        ("Line 1\\nLine 2", "text"),
        ("fa:fa-user Admin", "text"),
        ("**Bold** and _italic_ label", "markdown"),
        ("   ", "text"),
    ] {
        assert_eq!(
            unsupported_html_label_style(label, label_type, &config, &[], &control).unwrap(),
            None,
            "plain label {label:?} ({label_type}) must admit without inline style"
        );
    }
    assert_eq!(
        unsupported_html_label_style(
            r#"<span style="font-size:24px">Big</span>"#,
            "text",
            &config,
            &[],
            &control,
        )
        .unwrap()
        .as_deref(),
        Some("font-size"),
    );
    assert_eq!(
        unsupported_html_label_style(
            r##"#60;span style="font-size:24px"#62;Big#60;/span#62;"##,
            "markdown",
            &config,
            &[],
            &control,
        )
        .unwrap()
        .as_deref(),
        Some("font-size"),
    );
}

#[cfg(test)]
#[test]
fn unsupported_html_style_checks_cancellation_during_fragment_recovery() {
    let control = OperationControl::new();
    control.cancel_after_checkpoints(8);
    let label = "<span>label</span>".repeat(64);
    let error = unsupported_html_label_style(
        &label,
        "text",
        &PresentationConfig::default(),
        &[],
        &control,
    )
    .expect_err("typography admission must cancel while recovering HTML");
    assert!(
        matches!(error, OperationWorkError::Cancelled(error) if error.phase == OperationPhase::Semantic && control.checkpoint() == Err(error))
    );
}

#[cfg(test)]
#[test]
fn html_typography_admission_uses_cumulative_work_and_svg_byte_limits() {
    use merman_render_core::resources::ResourceLimitId;

    let label = "<span>label</span>".repeat(64);
    let config = PresentationConfig::default();
    let policy = RenderResourcePolicy::interactive();
    for (limit, maximum) in [
        (ResourceLimitId::MaxLayoutWorkUnits, 1),
        (ResourceLimitId::MaxSvgBytes, 128),
    ] {
        let meter = OperationWorkMeter::new(policy.with_limit(limit, maximum).unwrap());
        let error = unsupported_html_label_style_with_meter(&label, "text", &config, &[], &meter)
            .unwrap_err();
        let OperationWorkError::ResourceLimitExceeded(error) = error else {
            panic!("{error}")
        };
        assert_eq!(error.limit, limit.as_str());
        assert_eq!(error.max, maximum);
    }

    let baseline = OperationWorkMeter::new(policy);
    unsupported_html_label_style_with_meter(&label, "text", &config, &[], &baseline).unwrap();
    let tight = OperationWorkMeter::new(
        policy
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, baseline.used())
            .unwrap(),
    );
    unsupported_html_label_style_with_meter(&label, "text", &config, &[], &tight).unwrap();
    assert!(matches!(
        unsupported_html_label_style_with_meter(&label, "text", &config, &[], &tight),
        Err(OperationWorkError::ResourceLimitExceeded(_)),
    ));
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
pub fn unsupported_flowchart_html_style(
    model: &merman_model::families::flowchart::render_graph::RenderGraph,
    context: &merman_model::families::flowchart::FlowchartRenderContext,
    config: &PresentationConfig,
    swimlane: bool,
    control: &OperationControl,
) -> Result<Option<String>, OperationWorkError> {
    bounded_admission(control, |meter| {
        unsupported_flowchart_html_style_with_meter(model, context, config, swimlane, meter)
    })
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
pub fn unsupported_flowchart_html_style_with_meter(
    model: &merman_model::families::flowchart::render_graph::RenderGraph,
    context: &merman_model::families::flowchart::FlowchartRenderContext,
    config: &PresentationConfig,
    swimlane: bool,
    meter: &OperationWorkMeter,
) -> Result<Option<String>, OperationWorkError> {
    meter.checkpoint(OperationPhase::Semantic)?;
    let view = FlowchartConfigView::new(config);
    let edge_html = view.effective_html_labels();
    let inspect = |label: &str, label_type: Option<&str>| {
        unsupported_html_label_style_with_meter(
            label,
            label_type.unwrap_or("text"),
            config,
            UNSUPPORTED_NATIVE_TEXT_STYLES,
            meter,
        )
    };
    if view.node_html_labels() {
        for node in &model.nodes {
            charge_admission(meter, 1)?;
            if let Some(property) = inspect(
                context.render_node_label(node).unwrap_or(&node.id),
                node.label_type.as_deref(),
            )? {
                return Ok(Some(property));
            }
        }
    }
    if if swimlane {
        view.node_html_labels()
    } else {
        edge_html
    } {
        for (semantic_index, edge) in model.edges.iter().enumerate() {
            charge_admission(meter, 1)?;
            let kind = if swimlane {
                Some("text")
            } else {
                edge.label_type.as_deref()
            };
            if let Some(label) = context.render_edge_label(semantic_index, edge)
                && let Some(property) = inspect(label, kind)?
            {
                return Ok(Some(property));
            }
        }
    }
    let swimlane_title_html = view.swimlane_title_html_labels();
    let mut forest = merman_model::ContainmentForest::new();
    if swimlane {
        for subgraph in model.subgraphs.iter().rev() {
            charge_admission(meter, 1)?;
            if context.collapsed_replacement(&subgraph.id).is_some() {
                continue;
            }
            for child in &subgraph.nodes {
                forest.try_set_parent(child.as_str(), subgraph.id.as_str(), || {
                    charge_admission(meter, 1)
                })?;
            }
        }
    }
    for (ordinal, subgraph) in model.subgraphs.iter().enumerate() {
        charge_admission(meter, 1)?;
        if context.collapsed_replacement(&subgraph.id).is_some() {
            continue;
        }
        let is_lane = swimlane
            && !context.is_subgraph_collapsed(&subgraph.id)
            && !forest.contains_child(subgraph.id.as_str());
        let (title_html, label_type) = if is_lane {
            (swimlane_title_html, Some("markdown"))
        } else {
            (edge_html, subgraph.label_type.as_deref())
        };
        if title_html
            && let Some(property) = inspect(
                context.subgraph_title_for_render(ordinal, subgraph),
                label_type,
            )?
        {
            return Ok(Some(property));
        }
    }
    Ok(None)
}

#[cfg(feature = "diagram-agentflow")]
pub fn unsupported_agentflow_html_style(
    model: &merman_model::families::agentflow::AgentflowDiagramRenderModel,
    config: &PresentationConfig,
    control: &OperationControl,
) -> Result<Option<String>, OperationWorkError> {
    bounded_admission(control, |meter| {
        unsupported_agentflow_html_style_with_meter(model, config, meter)
    })
}

#[cfg(feature = "diagram-agentflow")]
pub fn unsupported_agentflow_html_style_with_meter(
    model: &merman_model::families::agentflow::AgentflowDiagramRenderModel,
    config: &PresentationConfig,
    meter: &OperationWorkMeter,
) -> Result<Option<String>, OperationWorkError> {
    meter.checkpoint(OperationPhase::Semantic)?;
    let view = FlowchartConfigView::new(config);
    let node_html = view.node_html_labels();
    let edge_html = view.effective_html_labels();
    let inspect = |label, kind: Option<&str>| {
        unsupported_html_label_style_with_meter(
            label,
            kind.unwrap_or("text"),
            config,
            UNSUPPORTED_NATIVE_TEXT_STYLES,
            meter,
        )
    };
    if node_html {
        let labels = model
            .vertices
            .iter()
            .map(|node| (&node.id, node.label.as_deref()))
            .chain(
                model
                    .connectors
                    .iter()
                    .map(|node| (&node.id, node.title.as_deref())),
            );
        for (id, label) in labels {
            charge_admission(meter, 1)?;
            if let Some(property) =
                inspect(label.unwrap_or(id), model.authored.node_label_type(id))?
            {
                return Ok(Some(property));
            }
        }
    }
    if edge_html {
        let replacements = agentflow_collapsed_replacements(model, meter)?;
        for (index, edge) in model.edges.iter().enumerate() {
            charge_admission(meter, 1)?;
            let Some(label) = edge.label.as_deref() else {
                continue;
            };
            let from = replacements
                .get(edge.start.as_str())
                .copied()
                .unwrap_or(&edge.start);
            let to = replacements
                .get(edge.end.as_str())
                .copied()
                .unwrap_or(&edge.end);
            if edge.start != edge.end && from == to {
                continue;
            }
            let generated;
            let id = if let Some(id) = edge.id.as_deref() {
                id
            } else {
                generated = format!("edge-{index}");
                &generated
            };
            if let Some(property) = inspect(label, model.authored.edge_label_type(id))? {
                return Ok(Some(property));
            }
        }
        for graph in &model.sub_graphs {
            charge_admission(meter, 1)?;
            let kind = model
                .authored
                .subgraph_label_types
                .get(&graph.id)
                .map(String::as_str);
            if let Some(property) = inspect(graph.title.as_deref().unwrap_or_default(), kind)? {
                return Ok(Some(property));
            }
        }
    }
    Ok(None)
}

#[cfg(feature = "diagram-agentflow")]
fn agentflow_collapsed_replacements<'a>(
    model: &'a merman_model::families::agentflow::AgentflowDiagramRenderModel,
    meter: &OperationWorkMeter,
) -> Result<std::collections::HashMap<&'a str, &'a str>, OperationWorkError> {
    use std::collections::{HashMap, HashSet};

    let mut graphs = HashMap::new();
    for graph in &model.sub_graphs {
        charge_admission(meter, 1)?;
        graphs.insert(graph.id.as_str(), graph);
    }
    let mut replacements = HashMap::new();
    for graph in &model.sub_graphs {
        charge_admission(meter, 1)?;
        let id = graph.id.as_str();
        if graph
            .metadata
            .get("view")
            .and_then(serde_json::Value::as_str)
            != Some("collapsed")
            || replacements.contains_key(id)
        {
            continue;
        }
        charge_admission(meter, graph.nodes.len())?;
        let mut pending = graph
            .nodes
            .iter()
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let mut visited = HashSet::from([id]);
        while let Some(child) = pending.pop() {
            charge_admission(meter, 1)?;
            if visited.insert(child) {
                replacements.insert(child, id);
                if let Some(graph) = graphs.get(child) {
                    charge_admission(meter, graph.nodes.len())?;
                    pending.extend(graph.nodes.iter().rev().map(String::as_str));
                }
            }
        }
    }
    Ok(replacements)
}
