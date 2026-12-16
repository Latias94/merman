#![cfg(all(feature = "diagram-requirement", feature = "layout-shoal"))]

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::RenderEnvironment;
use merman_render::model::RequirementDiagramLayout;
use merman_render::svg::{SvgDebugOptions, SvgPipeline, SvgRenderOptions};
use merman_render::theme::{Appearance, NativeTheme, ThemePortabilityRequirement};
use merman_render::{LayoutAdaptation, LayoutAdaptationObservation, LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
use roxmltree::{Document, Node};
use serde_json::json;
use std::collections::HashSet;

const SOURCE: &str = r#"---
config:
  layout: shoal
---
requirementDiagram
  direction RL
  requirement Auth {
    id: "REQ-001"
    text: "Must enforce hardware-backed WebAuthn MFA for all privileged administrative sessions across every production region"
    risk: high
    verifymethod: test
  }
  element Auth {
    type: service
    docref: auth/webauthn.rs
  }
  functionalRequirement AuditTrail {
    id: "REQ-002"
    text: "Every state transition must emit a tamper-evident signed audit record within 50 milliseconds"
    risk: medium
    verifymethod: demonstration
  }
  designConstraint ZeroUnsafe {
    id: "REQ-003"
    text: Kernel layout crate must forbid unsafe code and maintain deterministic bounded work
    risk: low
    verifymethod: analysis
  }
  Auth - contains -> AuditTrail
  AuditTrail - derives -> ZeroUnsafe
  Auth - satisfies -> AuditTrail
"#;

fn render(
    source: &str,
    html: bool,
    adaptation: LayoutAdaptation,
) -> (RequirementDiagramLayout, String) {
    let (layout, svg, _) = render_family(source, html, adaptation);
    (layout, svg.svg().to_owned())
}

fn render_family(
    source: &str,
    html: bool,
    adaptation: LayoutAdaptation,
) -> (
    RequirementDiagramLayout,
    family::RenderedFamilySvg,
    Option<LayoutAdaptationObservation>,
) {
    let diagram = MermaidEngine::new()
        .with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(json!({
                "htmlLabels": html,
            })),
        )
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, Some(Appearance::Light))
        .unwrap();
    let session = RenderEnvironment::deterministic()
        .begin_session_with_native_theme(NativeTheme::new(theme))
        .unwrap();
    let options = LayoutOptions::headless_svg_defaults()
        .with_container_size(420.0, 600.0)
        .with_adaptation(adaptation);
    let artifact = family::prepare(&diagram, &options, session).unwrap();
    let layout = serde_json::from_value(
        artifact.layout_json().unwrap()["layout"]["RequirementDiagram"].clone(),
    )
    .unwrap();
    let observation = artifact.layout_adaptation();
    let svg = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap();
    (layout, svg, observation)
}

fn view_box_width(document: &Document<'_>) -> f64 {
    document
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .split_whitespace()
        .nth(2)
        .unwrap()
        .parse()
        .unwrap()
}

fn text(node: Node<'_, '_>) -> String {
    node.descendants()
        .filter(|child| child.is_text())
        .filter_map(|child| child.text())
        .collect()
}

#[test]
fn shoal_requirement_marks_only_used_ends_with_full_width_open_shapes() {
    let theme = ThemeCompiler::new()
        .compile_json(
            br#"{"schema_version":2,"extends":"paper-cut","form":{"connector_width":3,"marker_style":"open"}}"#,
            None,
        )
        .unwrap();
    for (relationship, slot, suffix) in [
        ("satisfies", "marker-end", "arrowEnd"),
        ("contains", "marker-start", "containsStart"),
    ] {
        let source = format!(
            "---\nconfig: {{layout: shoal, htmlLabels: false}}\n---\nrequirementDiagram\n  requirement A {{\n    id: 1\n  }}\n  requirement B {{\n    id: 2\n  }}\n  A - {relationship} -> B\n"
        );
        let diagram = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .with_theme_portability_requirement(ThemePortabilityRequirement::RequirePortable)
            .begin_session_with_native_theme(NativeTheme::new(theme.clone()))
            .unwrap();
        let rendered = family::prepare(diagram.presentation(), &LayoutOptions::default(), session)
            .unwrap()
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        let full = rendered.svg().to_owned();
        let portable = rendered.finalize_resvg(&SvgPipeline::resvg_safe()).unwrap();
        for svg in [full.as_str(), portable.svg().as_str()] {
            let document = Document::parse(svg).unwrap();
            let mut definitions = document
                .descendants()
                .filter(|node| node.has_tag_name("marker"));
            let marker = definitions.next().expect("referenced marker");
            assert!(definitions.next().is_none());
            let id = marker.attribute("id").unwrap();
            assert!(id.ends_with(suffix));
            assert!(document.descendants().any(|node| {
                node.attribute(slot)
                    .is_some_and(|reference| reference == format!("url(#{id})"))
            }));
            assert_eq!(marker.attribute("overflow"), Some("visible"));
            assert_eq!(marker.attribute("orient"), Some("auto-start-reverse"));
            let path = marker.first_element_child().unwrap();
            assert_eq!(path.attribute("fill"), Some("none"));
            assert_eq!(path.attribute("stroke-width"), Some("1.5"));
            assert_eq!(path.attribute("stroke-linecap"), Some("round"));
            assert_eq!(path.attribute("stroke-linejoin"), Some("round"));
        }
    }
}

#[test]
fn empty_requirement_fit_width_observes_zero_geometry() {
    let (layout, _, observation) = render_family(
        "---\nconfig: {layout: shoal}\n---\nrequirementDiagram\n",
        false,
        LayoutAdaptation::FitWidth,
    );
    assert!(layout.nodes.is_empty() && layout.edges.is_empty() && layout.bounds.is_none());
    let observation = observation.expect("FitWidth observation");
    assert_eq!(observation.mode(), LayoutAdaptation::FitWidth);
    assert_eq!(observation.requested_width(), 420.0);
    assert_eq!(observation.actual_width(), 0.0);
    assert!(!observation.overflowed());
}

fn node_by_id<'a, 'input>(document: &'a Document<'input>, id: &str) -> Node<'a, 'input> {
    document
        .descendants()
        .find(|node| {
            node.attribute("data-et") == Some("node") && node.attribute("data-id") == Some(id)
        })
        .unwrap_or_else(|| panic!("missing Requirement card {id}"))
}

fn label<'a, 'input>(card: Node<'a, 'input>, tag: &str, prefix: &str) -> Node<'a, 'input> {
    card.descendants()
        .find(|node| node.has_tag_name(tag) && text(*node).starts_with(prefix))
        .unwrap_or_else(|| panic!("missing Requirement label {prefix}"))
}

fn html_label_y_bounds(label: Node<'_, '_>) -> (f64, f64) {
    let translate = label.parent().unwrap().attribute("transform").unwrap();
    let (_, y) = translate
        .strip_prefix("translate(")
        .unwrap()
        .strip_suffix(')')
        .unwrap()
        .split_once(',')
        .unwrap();
    let top: f64 = y.trim().parse().unwrap();
    let height: f64 = label.attribute("height").unwrap().parse().unwrap();
    (top, top + height)
}

#[test]
fn requirement_shoal_fit_width_wraps_text_and_preserves_same_named_cards() {
    for html in [true, false] {
        let (natural, natural_svg) = render(SOURCE, html, LayoutAdaptation::None);
        let (fitted, fitted_svg) = render(SOURCE, html, LayoutAdaptation::FitWidth);
        let natural_dom = Document::parse(&natural_svg).unwrap();
        let fitted_dom = Document::parse(&fitted_svg).unwrap();
        assert!(view_box_width(&natural_dom) > 460.0, "html={html}");
        assert!(view_box_width(&fitted_dom) <= 460.0, "html={html}");

        assert_eq!(fitted.nodes.len(), 4);
        let ids: Vec<_> = fitted.nodes.iter().map(|node| node.id.as_str()).collect();
        assert_eq!(ids.iter().copied().collect::<HashSet<_>>().len(), 4);
        let dom_ids = fitted_dom
            .descendants()
            .filter_map(|node| node.attribute("id"));
        let mut seen = HashSet::new();
        for id in dom_ids {
            assert!(seen.insert(id), "duplicate SVG ID {id}");
        }
        let element_id = ids
            .into_iter()
            .find(|id| !["Auth", "AuditTrail", "ZeroUnsafe"].contains(id))
            .unwrap();
        assert!(text(node_by_id(&fitted_dom, element_id)).contains("auth/webauthn.rs"));
        assert_eq!(
            fitted
                .edges
                .iter()
                .map(|edge| (edge.from.as_str(), edge.to.as_str()))
                .collect::<Vec<_>>(),
            [
                ("Auth", "AuditTrail"),
                ("AuditTrail", "ZeroUnsafe"),
                ("Auth", "AuditTrail")
            ],
        );

        let bodies = SOURCE
            .lines()
            .filter_map(|line| line.trim().strip_prefix("text: "))
            .map(|value| value.trim_matches('"'));
        for (id, expected) in ["Auth", "AuditTrail", "ZeroUnsafe"].into_iter().zip(bodies) {
            let natural_box = natural.nodes.iter().find(|node| node.id == id).unwrap();
            let fitted_box = fitted.nodes.iter().find(|node| node.id == id).unwrap();
            assert!(fitted_box.width < natural_box.width, "{id}, html={html}");
            assert!(fitted_box.height > natural_box.height, "{id}, html={html}");
            let tag = if html { "foreignObject" } else { "text" };
            let card = node_by_id(&fitted_dom, id);
            let body = label(card, tag, "Text:");
            let fitted_text = if html {
                let style = body
                    .first_element_child()
                    .unwrap()
                    .attribute("style")
                    .unwrap();
                assert!(
                    style.contains("white-space: break-spaces;"),
                    "{id}: {style}"
                );
                assert!(style.contains("text-align: left;"), "{id}: {style}");
                let max_width_px: f64 = style
                    .split(';')
                    .find_map(|property| property.trim().strip_prefix("max-width: "))
                    .unwrap()
                    .strip_suffix("px")
                    .unwrap()
                    .parse()
                    .unwrap();
                let width: f64 = body.attribute("width").unwrap().parse().unwrap();
                assert_eq!(width, max_width_px, "{id}: {style}");
                assert!(width < fitted_box.width, "{id}: {width}");
                let (top, bottom) = html_label_y_bounds(body);
                let natural_body = label(node_by_id(&natural_dom, id), tag, "Text:");
                let (natural_top, natural_bottom) = html_label_y_bounds(natural_body);
                assert!(bottom - top > natural_bottom - natural_top);
                assert!(top >= html_label_y_bounds(label(card, tag, "ID:")).1 - 1e-6);
                assert!(bottom <= html_label_y_bounds(label(card, tag, "Risk:")).0 + 1e-6);
                assert!(bottom <= fitted_box.height / 2.0);
                text(body)
            } else {
                let rows: Vec<_> = body
                    .children()
                    .filter(|row| row.has_tag_name("tspan"))
                    .map(text)
                    .collect();
                assert!(rows.len() > 1, "{id}: {rows:?}");
                rows.join(" ")
            };
            assert!(
                fitted_text
                    .split_whitespace()
                    .eq(std::iter::once("Text:").chain(expected.split_whitespace())),
                "{id}: {fitted_text}"
            );
        }
        assert!(text(node_by_id(&fitted_dom, "Auth")).contains("REQ-001"));
    }
}

#[test]
fn requirement_shoal_shares_rank_width_and_preserves_the_document_reference() {
    let source = r#"---
config:
  layout: shoal
---
requirementDiagram
  requirement R1 {
    id: "REQ-1"
    text: "A top-level requirement with a long description that should wrap when its sibling shares the rank"
  }
  functionalRequirement R2 {
    id: "REQ-2"
    text: Preserve the document reference
  }
  element E1 {
    type: "rust-crate"
    docref: "crates/merman-layout-shoal/src/compound/solve/routes.rs"
  }
  R1 - contains -> R2
  E1 - satisfies -> R2
"#;
    for html in [true, false] {
        let (_, natural) = render(source, html, LayoutAdaptation::None);
        let (layout, fitted) = render(source, html, LayoutAdaptation::FitWidth);
        let natural = Document::parse(&natural).unwrap();
        let fitted = Document::parse(&fitted).unwrap();
        assert!(view_box_width(&natural) > 450.0);
        assert!(view_box_width(&fitted) <= 450.0, "html={html}");
        assert_eq!(layout.edges.len(), 2);
        let element = node_by_id(&fitted, "E1");
        let doc = label(
            element,
            if html { "foreignObject" } else { "text" },
            "Doc Ref:",
        );
        assert_eq!(
            text(doc).replace([' ', '\u{200b}'], ""),
            "DocRef:crates/merman-layout-shoal/src/compound/solve/routes.rs",
        );
        if html {
            let kind = label(element, "foreignObject", "<<Element>>");
            let name = label(element, "foreignObject", "E1");
            assert!(html_label_y_bounds(kind).1 <= html_label_y_bounds(name).0 + 1e-9);
            assert!(html_label_y_bounds(name).1 < html_label_y_bounds(doc).0);
        }
    }
}

#[test]
fn requirement_shoal_does_not_expand_short_explicitly_broken_html_rows() {
    let source = r#"---
config:
  layout: shoal
---
requirementDiagram
  requirement Short {
    id: "ID-01"
    text: "Line 1<br/>Line 2"
    risk: low
  }
"#;
    let (natural, _) = render(source, true, LayoutAdaptation::None);
    let (fitted, svg) = render(source, true, LayoutAdaptation::FitWidth);
    assert_eq!(fitted.nodes[0].width, natural.nodes[0].width);
    let doc = Document::parse(&svg).unwrap();
    let card = node_by_id(&doc, "Short");
    let body = label(card, "foreignObject", "Text:");
    assert!(body.descendants().any(|node| node.has_tag_name("br")));
    let style = body
        .first_element_child()
        .unwrap()
        .attribute("style")
        .unwrap();
    assert!(style.contains("text-align: left;"));
    assert!(
        html_label_y_bounds(body).0 >= html_label_y_bounds(label(card, "foreignObject", "ID:")).1
    );
    assert!(
        html_label_y_bounds(body).1 <= html_label_y_bounds(label(card, "foreignObject", "Risk:")).0
    );
}

#[test]
fn requirement_shoal_budgets_the_exterior_relationship_caption() {
    let source = include_str!(
        "../../../fixtures/_verification/shoal-stress/mmd/G13_req_all6types_all7rels_fit420.mmd"
    );
    for html in [true, false] {
        let (layout, svg) = render(source, html, LayoutAdaptation::FitWidth);
        let dom = Document::parse(&svg).unwrap();
        let width = view_box_width(&dom);
        assert!(width <= 420.0, "html={html}, viewBox width {width}");
        assert_eq!(layout.nodes.len(), 7);
        assert_eq!(layout.edges.len(), 7);
        assert!(text(dom.root_element()).contains("<<verifies>>"));
        for edge in &layout.edges[1..5] {
            let gap = edge.points.last().unwrap().y - edge.points.first().unwrap().y;
            assert!(gap > 70.0, "html={html}, {} gap {gap}", edge.id);
        }
    }
}

#[test]
fn requirement_shoal_fit_width_counts_absolute_card_stroke_outsets() {
    let widths = |stroke| {
        let source = format!(
            "---\nconfig: {{layout: shoal, look: classic}}\n---\n\
             requirementDiagram\nrequirement Card {{\nid: 1\n}}\n\
             style Card stroke:#557799,stroke-width:{stroke}\n"
        );
        let (_, rendered, observation) = render_family(&source, false, LayoutAdaptation::FitWidth);
        let doc = Document::parse(rendered.svg()).unwrap();
        (observation.unwrap().actual_width(), view_box_width(&doc))
    };
    let (plain_fit, plain_svg) = widths("0");
    let (painted_fit, painted_svg) = widths("2.5pc");
    assert!((painted_fit - plain_fit - 40.0).abs() < 1e-6);
    assert!((painted_svg - plain_svg - 40.0).abs() < 1e-6);
}

#[test]
fn requirement_shoal_classic_natural_keeps_default_spacing_with_flowchart_only() {
    let source = r#"---
config:
  layout: shoal
  look: classic
  htmlLabels: false
  flowchart: {nodeSpacing: 90, rankSpacing: 100}
---
requirementDiagram
direction TB
element Source {
  type: service
}
element Left {
  type: service
}
element Right {
  type: service
}
Source - verifies -> Left
Source - verifies -> Right
"#;
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let options = LayoutOptions::default().with_adaptation(LayoutAdaptation::None);
    let artifact = family::prepare_layout(parsed.presentation(), &options, session).unwrap();
    let layout: RequirementDiagramLayout = serde_json::from_value(
        artifact.layout_geometry_json().unwrap()["layout"]["RequirementDiagram"].clone(),
    )
    .unwrap();
    let node = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
    let source = node("Source");
    let mut targets = [node("Left"), node("Right")];
    targets.sort_by(|left, right| left.x.total_cmp(&right.x));
    let [left, right] = targets;
    let node_gap = right.x - (left.x + left.width);
    let rank_gap = left.y.min(right.y) - (source.y + source.height);
    assert!((node_gap - 50.0).abs() < 1e-6, "node gap: {node_gap}");
    assert!((rank_gap - 50.0).abs() < 1e-6, "rank gap: {rank_gap}");
}

#[test]
fn studio_requirement_rank_gap_respects_explicit_spacing() {
    let studio = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let gap = |config: &str,
               native: bool,
               adaptation,
               source_direction,
               width,
               root_rank: Option<f64>| {
        let source = format!(
            "---\nconfig:\n  layout: shoal\n  htmlLabels: false\n{config}---\nrequirementDiagram\n  direction {source_direction}\n  requirement A {{\n    id: 1\n  }}\n  requirement B {{\n    id: 2\n  }}\n  A - verifies -> B\n"
        );
        let site_config = root_rank.map_or_else(|| json!({}), |rank| json!({"rankSpacing": rank}));
        let parsed = MermaidEngine::new()
            .with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_value(site_config),
            )
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap();
        let environment = RenderEnvironment::deterministic();
        let session = if native {
            environment.begin_session_with_native_theme(NativeTheme::new(studio.clone()))
        } else {
            environment.begin_session()
        }
        .unwrap();
        let options = LayoutOptions::default()
            .with_adaptation(adaptation)
            .with_container_size(width, 600.0);
        let artifact = family::prepare_layout(parsed.presentation(), &options, session).unwrap();
        let layout: RequirementDiagramLayout = serde_json::from_value(
            artifact.layout_geometry_json().unwrap()["layout"]["RequirementDiagram"].clone(),
        )
        .unwrap();
        let points = &layout.edges[0].points;
        let (first, last) = (points.first().unwrap(), points.last().unwrap());
        (last.x - first.x, last.y - first.y)
    };
    for adaptation in [LayoutAdaptation::None, LayoutAdaptation::FitWidth] {
        let gap = |config, native| gap(config, native, adaptation, "TB", 420.0, None).1;
        let default = gap("", true);
        assert!((default - gap("  state: {rankSpacing: 72}\n", true)).abs() < 1e-6);
        assert!((gap("  state: {rankSpacing: 64}\n", true) - 64.0).abs() < 1e-6);
        assert!(default > gap("  state: {rankSpacing: 48}\n", true) + 12.0);
        assert!((gap("", false) - gap("  state: {rankSpacing: 48}\n", false)).abs() < 1e-6);
    }
    let (across, along) = gap("", true, LayoutAdaptation::FitWidth, "LR", 420.0, None);
    assert!(across > 0.0 && along.abs() < 1e-6);
    assert_eq!(
        (across, along),
        gap("", true, LayoutAdaptation::None, "LR", 420.0, None)
    );
    for direction in ["LR", "RL"] {
        for (config, root_rank, expected) in [
            ("", None, 72.0),
            ("  flowchart: {rankSpacing: 64}\n", None, 72.0),
            ("  state: {rankSpacing: 0}\n", None, 72.0),
            (
                "  state: {rankSpacing: 0}\n  flowchart: {rankSpacing: 64}\n",
                None,
                64.0,
            ),
            ("  state: {rankSpacing: 64}\n", None, 64.0),
            ("  state: {rankSpacing: 64}\n", Some(80.0), 80.0),
        ] {
            let (across, along) = gap(
                config,
                true,
                LayoutAdaptation::FitWidth,
                direction,
                220.0,
                root_rank,
            );
            assert!(
                across.abs() < 1e-6 && (along - expected).abs() < 1e-6,
                "{direction} with {config:?} and root rank {root_rank:?}: expected a vertical {expected}px gap, got ({across}, {along})"
            );
        }
    }
}

#[test]
fn requirement_shoal_wrapped_html_rows_keep_their_start_anchor_in_resvg() {
    let (_, rendered, _) = render_family(SOURCE, true, LayoutAdaptation::FitWidth);
    let portable = rendered.finalize_resvg(&SvgPipeline::resvg_safe()).unwrap();
    let doc = Document::parse(portable.svg().as_str()).unwrap();
    let first = label(doc.root_element(), "text", "Text: Must enforce");
    let body_rows: Vec<_> = first
        .parent()
        .unwrap()
        .children()
        .filter(|row| row.has_tag_name("text"))
        .collect();
    assert!(body_rows.len() > 1, "the text field must wrap");
    for row in body_rows {
        assert_eq!(row.attribute("text-anchor"), Some("start"));
        assert_eq!(row.attribute("x"), first.attribute("x"));
    }
}
