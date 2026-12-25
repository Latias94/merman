use super::{bounded_admission, charge_admission, flowchart_label_xhtml_for_typography_admission};
use crate::{
    class_style::FlowchartLabelDom,
    layout_config::FlowchartConfigView,
    shapes::FlowchartShape,
    style::{
        flowchart_effective_node_class_names, flowchart_insert_style_by_spelling,
        flowchart_split_mermaid_style_decls,
    },
};
use indexmap::IndexMap;
use merman_model::families::flowchart::{
    FlowchartRenderContext, render_graph::RenderGraph as FlowchartModel,
};
use merman_model::presentation::PresentationConfig;
use merman_model::{OperationControl, OperationPhase};
use merman_render_core::mermaid_style::{
    CssFontSizeContext, CssFontSizeOwnership, CssValueAnalysis, HtmlTextGeometryDeclarations,
    HtmlTextProperty, css_font_size_override, parse_style_declaration,
};
use merman_render_core::{
    config::mermaid_config_diagram_look,
    math::contains_delimited_math,
    mermaid_style::native_typography::{UNSUPPORTED_NATIVE_TEXT_STYLES, style_lists},
    resources::{OperationWorkError, OperationWorkMeter},
};
use quick_xml::{Reader, XmlVersion, events::Event};
use rustc_hash::{FxBuildHasher, FxHashMap};

#[derive(Clone, Copy)]
struct Declaration<'a> {
    property: &'static str,
    spelling: &'a str,
    important: bool,
    measurable_html: bool,
}

#[derive(Default)]
struct DeclarationFacts<'a> {
    styles: IndexMap<&'a str, Declaration<'a>, FxBuildHasher>,
    font_sizes: [Option<(bool, bool)>; 2],
}

impl<'a> DeclarationFacts<'a> {
    fn observe_size(&mut self, target: usize, fact: Option<(bool, bool)>) {
        let winner = &mut self.font_sizes[target];
        if let Some((important, _)) = fact
            && (important || winner.is_none_or(|(previous, _)| !previous))
        {
            *winner = fact;
        }
    }

    fn observe_style(&mut self, declaration: Declaration<'a>) {
        flowchart_insert_style_by_spelling(
            &mut self.styles,
            declaration.spelling,
            declaration,
            |declaration| declaration.important,
        );
    }

    fn font_size_rejection(&self) -> Option<String> {
        self.font_sizes
            .iter()
            .flatten()
            .any(|(_, root_dependent)| *root_dependent)
            .then(|| "font-size (rem requires a document-root font size)".to_owned())
    }
}

fn declarations<'a>(
    styles: &'a [String],
    meter: &OperationWorkMeter,
) -> Result<DeclarationFacts<'a>, OperationWorkError> {
    let mut declarations = DeclarationFacts::default();
    for group in styles {
        charge_admission(meter, 1 + group.len().div_ceil(64))?;
        for raw in flowchart_split_mermaid_style_decls(group) {
            charge_admission(meter, 1)?;
            let Some(parsed) = parse_style_declaration(raw) else {
                continue;
            };
            let Some(property) = UNSUPPORTED_NATIVE_TEXT_STYLES
                .iter()
                .copied()
                .chain(["font-size"])
                .find(|property| *property == parsed.property().trim())
            else {
                continue;
            };
            if property == "font-size" {
                let Some(size) = css_font_size_override(raw) else {
                    continue;
                };
                let root_dependent =
                    CssValueAnalysis::font_size_depends_on_root(parsed.source_value());
                if root_dependent
                    || parsed.inherits_property_value()
                    || (size.ownership() == CssFontSizeOwnership::SourceOwned
                        && (parsed
                            .resolve_font_size_px(CssFontSizeContext::uniform(16.0))
                            .is_some()
                            || parsed.svg_number_or_px() == Some(0.0)))
                {
                    let target = usize::from(parsed.property_source() != "font-size");
                    declarations.observe_size(target, Some((size.important(), root_dependent)));
                }
                continue;
            }
            let spelling = parsed.property_source();
            let value = parsed.value();
            declarations.observe_style(Declaration {
                property,
                spelling,
                important: parsed.important(),
                measurable_html: spelling == property
                    && HtmlTextProperty::named(property).is_some_and(|property| {
                        HtmlTextGeometryDeclarations::is_source_owned(property, value)
                    }),
            });
        }
    }
    Ok(declarations)
}

type ClassDeclarations<'a> = FxHashMap<&'a str, DeclarationFacts<'a>>;

fn class_declarations<'a, 's>(
    catalog: &'s ClassDeclarations<'a>,
    classes: impl Iterator<Item = &'a str> + 's,
) -> impl Iterator<Item = &'s DeclarationFacts<'a>> + 's
where
    'a: 's,
{
    classes.filter_map(move |class| catalog.get(class))
}

pub fn unsupported_source_style(
    model: &FlowchartModel,
    context: &FlowchartRenderContext,
    config: &PresentationConfig,
    control: &OperationControl,
) -> Result<Option<String>, OperationWorkError> {
    bounded_admission(control, |meter| {
        unsupported_source_style_with_meter(model, context, config, meter)
    })
}

pub fn unsupported_source_style_with_meter(
    model: &FlowchartModel,
    context: &FlowchartRenderContext,
    config: &PresentationConfig,
    meter: &OperationWorkMeter,
) -> Result<Option<String>, OperationWorkError> {
    meter.checkpoint(OperationPhase::Semantic)?;
    let control = meter.control().for_phase(OperationPhase::Semantic);
    let view = FlowchartConfigView::new(config);
    let node_html = view.node_html_labels();
    let edge_html = view.effective_html_labels();
    let hand_drawn = mermaid_config_diagram_look(config).is_hand_drawn();
    let mut catalog = ClassDeclarations::default();
    for (class, styles) in &model.class_defs {
        charge_admission(meter, 1)?;
        let styles = declarations(styles, meter)?;
        if !styles.styles.is_empty() || styles.font_sizes.iter().any(Option::is_some) {
            catalog.insert(class.as_str(), styles);
        }
    }
    for (ordinal, subgraph) in model.subgraphs.iter().enumerate() {
        charge_admission(meter, 1)?;
        let (classes, styles) = context.effective_subgraph_css(ordinal, subgraph);
        for style in styles {
            charge_admission(meter, 1 + style.len().div_ceil(64))?;
        }
        if let Some(property) = style_lists([styles], &control)? {
            return Ok(Some(property));
        }
        if catalog.is_empty() {
            continue;
        }
        let label = context.subgraph_title_for_render(ordinal, subgraph);
        let label_type = subgraph.label_type.as_deref().unwrap_or("text");
        let shells = FlowchartLabelDom::cluster(label, label_type, edge_html).classes();
        let reached = classes
            .iter()
            .map(String::as_str)
            .chain(shells.into_iter().map(|(class, _)| class));
        if let Some(property) = unsupported_structural_classes(&catalog, reached, meter)? {
            return Ok(Some(property));
        }
        if let Some(property) = unsupported_html_classes(
            &catalog,
            edge_html.then_some((label, label_type, config)),
            meter,
        )? {
            return Ok(Some(property));
        }
    }
    for node in &model.nodes {
        charge_admission(meter, 1)?;
        if node.styles.is_empty() && catalog.is_empty() {
            continue;
        }
        let shape = node.layout_shape.as_deref().unwrap_or("squareRect");
        let label = context.render_node_label(node).unwrap_or(&node.id);
        let label_type = node.label_type.as_deref().unwrap_or("text");
        let supported_html = node_html
            && node.img.is_none()
            && node.icon.is_none()
            && matches!(
                FlowchartShape::resolve(shape),
                Some(FlowchartShape::Process | FlowchartShape::RoundedRectangle)
            );
        let inline = declarations(&node.styles, meter)?;
        charge_admission(meter, node.classes.len())?;
        let classes = flowchart_effective_node_class_names(&model.class_defs, &node.classes);
        let assigned = class_declarations(&catalog, classes.clone());
        let html = node_html.then_some((label, label_type, config));
        if let Some(property) = unsupported_declarations(
            assigned.chain([&inline]),
            html.filter(|_| supported_html),
            meter,
        )? {
            return Ok(Some(property));
        }
        if !catalog.is_empty() {
            let structural =
                FlowchartLabelDom::node(shape, label, label_type, node_html, hand_drawn).classes();
            let additional = structural
                .into_iter()
                .map(|(class, _)| class)
                .filter(|class| !classes.clone().any(|assigned| assigned == *class));
            if let Some(property) = unsupported_structural_classes(&catalog, additional, meter)? {
                return Ok(Some(property));
            }
        }
        if let Some(property) = unsupported_html_classes(&catalog, html, meter)? {
            return Ok(Some(property));
        }
    }
    let defaults = declarations(
        model
            .edge_defaults
            .as_ref()
            .map_or(&[], |edge| edge.style.as_slice()),
        meter,
    )?;
    for (ordinal, edge) in model.edges.iter().enumerate() {
        charge_admission(meter, 1)?;
        if edge.style.is_empty()
            && defaults.styles.is_empty()
            && defaults.font_sizes.iter().all(Option::is_none)
            && catalog.is_empty()
        {
            continue;
        }
        let Some(label) = context
            .render_edge_label(ordinal, edge)
            .filter(|label| !label.is_empty())
        else {
            continue;
        };
        let label_type = edge.label_type.as_deref().unwrap_or("text");
        let html = edge_html.then_some((label, label_type, config));
        let inline = declarations(&edge.style, meter)?;
        charge_admission(meter, edge.classes.len())?;
        let assigned = class_declarations(&catalog, edge.classes.iter().map(String::as_str));
        if let Some(property) =
            unsupported_declarations(assigned.chain([&defaults, &inline]), html, meter)?
        {
            return Ok(Some(property));
        }
        if let Some(property) = unsupported_structural_classes(
            &catalog,
            ["root", "nodes", "edgeLabels", "edgeLabel", "label"]
                .into_iter()
                .chain(
                    if edge_html {
                        &["labelBkg"][..]
                    } else {
                        &["text-outer-tspan", "row"]
                    }
                    .iter()
                    .copied(),
                ),
            meter,
        )? {
            return Ok(Some(property));
        }
        if let Some(property) = unsupported_html_classes(&catalog, html, meter)? {
            return Ok(Some(property));
        }
    }
    Ok(None)
}

type HtmlLabel<'a> = (&'a str, &'a str, &'a PresentationConfig);

fn unsupported_declarations<'s, 'a: 's>(
    source: impl IntoIterator<Item = &'s DeclarationFacts<'a>>,
    html: Option<HtmlLabel<'_>>,
    meter: &OperationWorkMeter,
) -> Result<Option<String>, OperationWorkError> {
    // Use the Flowchart compiler's authored-key identity and priority. In particular, a
    // shadowed class/default declaration is not evidence about the resulting label.
    let mut winners = DeclarationFacts::default();
    for facts in source {
        charge_admission(meter, 1 + facts.styles.len())?;
        for (target, fact) in facts.font_sizes.into_iter().enumerate() {
            winners.observe_size(target, fact);
        }
        for &declaration in facts.styles.values() {
            winners.observe_style(declaration);
        }
    }
    let mut supported_property = None;
    for declaration in winners.styles.values() {
        if html.is_none() || !declaration.measurable_html {
            return Ok(Some(declaration.property.to_owned()));
        }
        supported_property = Some(declaration.property);
    }
    if let (Some(property), Some((label, label_type, config))) = (supported_property, html)
        && !plain_html_label(label, label_type, config, meter)?
    {
        return Ok(Some(property.to_owned()));
    }
    Ok(winners.font_size_rejection())
}

fn unsupported_structural_classes<'a>(
    catalog: &ClassDeclarations<'a>,
    classes: impl IntoIterator<Item = &'a str>,
    meter: &OperationWorkMeter,
) -> Result<Option<String>, OperationWorkError> {
    for class in classes {
        charge_admission(meter, 1)?;
        if let Some(facts) = catalog.get(class) {
            if let Some(declaration) = facts.styles.values().next() {
                return Ok(Some(declaration.property.to_owned()));
            }
            if let Some(property) = facts.font_size_rejection() {
                return Ok(Some(property));
            }
        }
    }
    Ok(None)
}

fn unsupported_html_classes(
    catalog: &ClassDeclarations<'_>,
    html: Option<HtmlLabel<'_>>,
    meter: &OperationWorkMeter,
) -> Result<Option<String>, OperationWorkError> {
    let Some((label, label_type, config)) = html.filter(|(label, _, _)| {
        !catalog.is_empty() && (label.contains('<') || label.contains(":fa-"))
    }) else {
        return Ok(None);
    };
    let xhtml = flowchart_label_xhtml_for_typography_admission(label, label_type, config, meter)?;
    charge_admission(meter, xhtml.len().div_ceil(64))?;
    let mut reader = Reader::from_str(&xhtml);
    loop {
        charge_admission(meter, 1)?;
        match reader.read_event() {
            Ok(Event::Start(tag) | Event::Empty(tag)) => {
                if let Ok(Some(attribute)) = tag.try_get_attribute("class")
                    && let Ok(value) = attribute.normalized_value(XmlVersion::Implicit1_0)
                    && let Some(property) = unsupported_structural_classes(
                        catalog,
                        value.split_ascii_whitespace(),
                        meter,
                    )?
                {
                    return Ok(Some(property));
                }
            }
            Ok(Event::Eof) | Err(_) => return Ok(None),
            _ => {}
        }
    }
}

fn plain_html_label(
    label: &str,
    label_type: &str,
    config: &PresentationConfig,
    meter: &OperationWorkMeter,
) -> Result<bool, OperationWorkError> {
    charge_admission(meter, label.len().div_ceil(64))?;
    if contains_delimited_math(label) {
        return Ok(false);
    }
    if label_type != "markdown"
        && !label.as_bytes().contains(&b'<')
        && !label.as_bytes().contains(&b'&')
        && !label.contains(":fa-")
        && let Some(max) = meter.svg_byte_budget().capacity_hint_limit()
        && label.len().saturating_mul(6).saturating_add(16) <= max
    {
        charge_admission(meter, 1 + label.len().div_ceil(64))?;
        meter.checkpoint(OperationPhase::Semantic)?;
        charge_admission(
            meter,
            label
                .len()
                .saturating_add("<p></p>".len())
                .div_ceil(64)
                .saturating_add(1),
        )?;
        return Ok(true);
    }
    let xhtml = flowchart_label_xhtml_for_typography_admission(label, label_type, config, meter)?;
    charge_admission(meter, xhtml.len().div_ceil(64))?;
    let mut reader = Reader::from_str(&xhtml);
    loop {
        charge_admission(meter, 1)?;
        match reader.read_event() {
            Ok(Event::Start(tag))
                if tag.name().as_ref() == "p" && tag.attributes_raw().is_empty() => {}
            Ok(Event::End(tag)) if tag.name().as_ref() == "p" => {}
            Ok(Event::Empty(tag))
                if tag.name().as_ref() == "br" && tag.attributes_raw().trim_ascii().is_empty() => {}
            Ok(Event::Text(_) | Event::GeneralRef(_)) => {}
            Ok(Event::Eof) => return Ok(true),
            _ => return Ok(false),
        }
    }
}

#[cfg(test)]
#[test]
fn class_typography_admission_reuses_the_winning_font_size() {
    use merman_render_core::resources::{RenderResourcePolicy, ResourceLimitId};

    let font_sizes = ["font-size:2rem"]
        .into_iter()
        .chain(std::iter::repeat_n("font-size:20px", 4_000))
        .collect::<Vec<_>>();
    let mut model: FlowchartModel = serde_json::from_value(serde_json::json!({
        "classDefs": { "default": font_sizes },
        "nodes": (0..256).map(|index| serde_json::json!({
            "id": format!("node{index}"), "label": "label", "layoutShape": "squareRect"
        })).collect::<Vec<_>>(),
        "edges": [],
    }))
    .unwrap();
    let context = FlowchartRenderContext::from_render_graph(&model);
    let config = PresentationConfig::default();
    let meter = |maximum| {
        OperationWorkMeter::new(
            RenderResourcePolicy::interactive()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, maximum)
                .unwrap(),
        )
    };
    assert_eq!(
        unsupported_source_style_with_meter(&model, &context, &config, &meter(20_000)).unwrap(),
        None
    );
    assert!(matches!(
        unsupported_source_style_with_meter(&model, &context, &config, &meter(100)),
        Err(OperationWorkError::ResourceLimitExceeded(_)),
    ));
    model.nodes[0]
        .styles
        .push("font-size:2rem !important,font-size:20px,font-size:bogus !important".to_owned());
    assert_eq!(
        unsupported_source_style_with_meter(&model, &context, &config, &meter(20_000))
            .unwrap()
            .as_deref(),
        Some("font-size (rem requires a document-root font size)")
    );
}

#[cfg(test)]
#[test]
fn font_size_cascade_keeps_node_and_label_targets_separate() {
    let mut model: FlowchartModel = serde_json::from_value(serde_json::json!({
        "nodes": [{ "id": "A", "label": "label", "styles": ["font-size:2rem,FONT-SIZE:24px"] }],
        "edges": [],
    }))
    .unwrap();
    let config = PresentationConfig::default();
    let meter = OperationWorkMeter::new(Default::default());
    let inspect = |model: &FlowchartModel| {
        let context = FlowchartRenderContext::from_render_graph(model);
        unsupported_source_style_with_meter(model, &context, &config, &meter).unwrap()
    };
    assert_eq!(
        inspect(&model).as_deref(),
        Some("font-size (rem requires a document-root font size)")
    );
    model.nodes[0].styles.push("font-size:18px".to_owned());
    assert_eq!(inspect(&model), None);
}
