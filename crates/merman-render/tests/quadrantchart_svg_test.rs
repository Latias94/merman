#[allow(unused_imports)]
use crate::common;

use common::legacy_init_theme_compat_engine;
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::LayoutOptions;

use merman_render::environment::RenderEnvironment;
use merman_render::family;
use merman_render::resources::{
    RenderResourcePolicy, ResourceLimitCause, ResourceLimitId, ResourceLimitPhase,
};
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use merman_render::theme::NativeTheme;
use merman_theme_contract::v2::ThemeCompiler;

#[test]
fn quadrantchart_source_theme_preserves_point_foreground() {
    let config = serde_json::json!({
        "theme": "base",
        "themeVariables": { "quadrant1Fill": "#e8f5e9" }
    });
    let body = "quadrantChart\n    title Value vs. cost\n    x-axis Low cost --> High cost\n    y-axis Low value --> High value\n    quadrant-1 Plan\n    quadrant-2 Do now\n    quadrant-3 Maybe\n    quadrant-4 Drop\n    Alpha: [0.75, 0.75]\n";
    for source in [
        format!("---\nconfig: {config}\n---\n{body}"),
        format!("%%{{init: {config}}}%%\n{body}"),
    ] {
        let svg = render_quadrantchart_svg_from_text(&source);
        let document = roxmltree::Document::parse(&svg).unwrap();
        let label = document
            .descendants()
            .find(|node| node.has_tag_name("text") && node.text() == Some("Alpha"))
            .expect("source point label");
        assert_eq!(label.attribute("fill"), Some("#333"), "{source}");
        assert!(document.descendants().any(|node| {
            node.has_tag_name("rect") && node.attribute("fill") == Some("#e8f5e9")
        }));
    }
}

fn render_quadrantchart_svg_from_text(text: &str) -> String {
    let engine = legacy_init_theme_compat_engine();
    let parsed = engine
        .parse_diagram_for_render_model_sync(text, ParseOptions::default())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation();
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).expect("layout ok");

    artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .expect("render svg")
        .svg()
        .to_owned()
}

#[test]
fn quadrantchart_expands_a_canvas_smaller_than_its_axis_and_title_reservations() {
    let svg = render_quadrantchart_svg_from_text(concat!(
        "---\nconfig:\n  quadrantChart:\n    chartWidth: 20\n    chartHeight: 12\n---\n",
        "quadrantChart\n  title Rank\n  x-axis X\n  y-axis Y\n  P: [0.5, 0.5]\n",
    ));
    let document = roxmltree::Document::parse(&svg).unwrap();
    let viewbox = document.root_element().attribute("viewBox").unwrap();
    let sizes: Vec<f64> = viewbox
        .split_whitespace()
        .map(|v| v.parse().unwrap())
        .collect();
    assert!(sizes[2] > 20.0 && sizes[3] > 12.0);
    let rects: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("rect"))
        .collect();
    assert_eq!(rects.len(), 4);
    for rect in rects {
        let value = |name| rect.attribute(name).unwrap().parse::<f64>().unwrap();
        assert!(value("width") > 0.0 && value("height") > 0.0);
        assert!(value("x") + value("width") <= sizes[2]);
        assert!(value("y") + value("height") <= sizes[3]);
    }
}

#[test]
fn quadrantchart_viewbox_includes_point_labels_above_the_chart() {
    for (padding, viewbox) in [
        (-20, "0 -15 500 515"),
        (-2, "0 0 500 500"),
        (5, "0 0 500 500"),
    ] {
        let svg = render_quadrantchart_svg_from_text(&format!(
            "---\nconfig:\n  quadrantChart:\n    pointTextPadding: {padding}\n---\nquadrantChart\nP: [0.5, 1]\n"
        ));
        let document = roxmltree::Document::parse(&svg).unwrap();
        assert_eq!(document.root_element().attribute("viewBox"), Some(viewbox));
    }
}

#[test]
fn quadrantchart_wildcard_coordinates_use_number_coercion_and_d3_scaling() {
    let svg = render_quadrantchart_svg_from_text("quadrantChart\nP: [0x1,001]\n");
    let document = roxmltree::Document::parse(&svg).unwrap();
    let circle = document
        .descendants()
        .find(|node| node.has_tag_name("circle"))
        .unwrap();
    assert_eq!(circle.attribute("cx"), Some("495"));
    assert_eq!(circle.attribute("cy"), Some("5"));
    let text = document
        .descendants()
        .find(|node| node.has_tag_name("text") && node.text() == Some("P"))
        .unwrap();
    assert_eq!(
        text.attribute("transform"),
        Some("translate(495, 10) rotate(0)")
    );
}

#[test]
fn quadrantchart_unknown_coordinates_remove_circle_attributes_and_preserve_label_arithmetic() {
    for (coordinates, expected_x, expected_y, transform) in [
        (
            "0,5,0.5",
            None,
            Some("250"),
            "translate(undefined, 255) rotate(0)",
        ),
        (
            "0.5,0;5",
            Some("250"),
            None,
            "translate(250, NaN) rotate(0)",
        ),
        (
            "0\"5,0]5",
            None,
            None,
            "translate(undefined, NaN) rotate(0)",
        ),
    ] {
        let svg =
            render_quadrantchart_svg_from_text(&format!("quadrantChart\nP: [{coordinates}]\n"));
        let document = roxmltree::Document::parse(&svg).unwrap();
        let circle = document
            .descendants()
            .find(|node| node.has_tag_name("circle"))
            .unwrap();
        assert_eq!(circle.attribute("cx"), expected_x);
        assert_eq!(circle.attribute("cy"), expected_y);
        let text = document
            .descendants()
            .find(|node| node.has_tag_name("text") && node.text() == Some("P"))
            .unwrap();
        assert_eq!(text.attribute("transform"), Some(transform));
    }
}

#[test]
fn quadrantchart_numeric_overflow_is_distinct_from_an_unknown_scale_input() {
    let source = format!("quadrantChart\nP: [0{},0.5]\n", "9".repeat(350));
    let svg = render_quadrantchart_svg_from_text(&source);
    let document = roxmltree::Document::parse(&svg).unwrap();
    let circle = document
        .descendants()
        .find(|node| node.has_tag_name("circle"))
        .unwrap();
    assert_eq!(circle.attribute("cx"), Some("NaN"));
    let text = document
        .descendants()
        .find(|node| node.has_tag_name("text") && node.text() == Some("P"))
        .unwrap();
    assert_eq!(
        text.attribute("transform"),
        Some("translate(NaN, 255) rotate(0)")
    );
}

#[test]
fn quadrantchart_radius_preserves_js_rounding_overflow_and_zero_override() {
    for (style, expected) in [
        ("radius:9007199254740993".to_string(), "9007199254740992"),
        (
            "radius:9223372036854775808".to_string(),
            "9223372036854776000",
        ),
        (format!("radius:{}", "9".repeat(309)), "Infinity"),
        ("radius:0".to_string(), "0"),
    ] {
        let source = format!(
            "quadrantChart\nclassDef C radius:{}\nP:::C: [0.5,0.5] {style}\n",
            "9".repeat(309)
        );
        let svg = render_quadrantchart_svg_from_text(&source);
        let document = roxmltree::Document::parse(&svg).unwrap();
        let circle = document
            .descendants()
            .find(|node| node.has_tag_name("circle"))
            .unwrap();
        assert_eq!(circle.attribute("r"), Some(expected));
    }
}

fn try_render_quadrantchart_svg_with_resource_policy(
    text: &str,
    resource_policy: RenderResourcePolicy,
) -> merman_render::Result<String> {
    let parsed = legacy_init_theme_compat_engine()
        .parse_diagram_for_render_model_sync(text, ParseOptions::default())
        .expect("parse QuadrantChart resource-bound fixture")
        .expect("detect QuadrantChart resource-bound fixture")
        .into_presentation();
    let session = RenderEnvironment::deterministic()
        .with_resource_policy(resource_policy)
        .begin_session()
        .expect("begin QuadrantChart resource-bound session");
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)?;
    let rendered =
        artifact.render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())?;
    Ok(rendered.svg().to_owned())
}

#[test]
fn quadrantchart_family_svg_accepts_exact_max_svg_bytes_and_rejects_one_byte_less() {
    let source = r#"quadrantChart
  title Bounded priorities
  x-axis Low --> High
  y-axis Low --> High
  quadrant-1 Plan
  quadrant-2 Build
  Feature: [0.7, 0.8]
"#;
    let baseline = try_render_quadrantchart_svg_with_resource_policy(
        source,
        RenderResourcePolicy::unbounded_for_trusted_input(),
    )
    .expect("render the unbounded QuadrantChart baseline");
    let exact_bytes = baseline.len();
    assert!(
        exact_bytes > 1,
        "QuadrantChart fixture must emit a non-empty SVG"
    );

    let exact_policy = RenderResourcePolicy::unbounded_for_trusted_input()
        .with_limit(ResourceLimitId::MaxSvgBytes, exact_bytes)
        .expect("valid exact QuadrantChart SVG byte ceiling");
    let exact = try_render_quadrantchart_svg_with_resource_policy(source, exact_policy)
        .expect("the exact QuadrantChart family SVG byte ceiling must succeed");
    assert_eq!(exact.as_bytes(), baseline.as_bytes());

    let below_exact = exact_bytes - 1;
    let below_policy = RenderResourcePolicy::unbounded_for_trusted_input()
        .with_limit(ResourceLimitId::MaxSvgBytes, below_exact)
        .expect("valid below-exact QuadrantChart SVG byte ceiling");
    let error = try_render_quadrantchart_svg_with_resource_policy(source, below_policy)
        .expect_err("one byte below the QuadrantChart family SVG size must fail");
    let merman_render::Error::ResourceLimitExceeded(limit) = error else {
        panic!("expected QuadrantChart MaxSvgBytes rejection, got {error}");
    };
    assert_eq!(limit.cause, ResourceLimitCause::Ceiling);
    assert_eq!(limit.phase, ResourceLimitPhase::SvgOutput);
    assert_eq!(limit.limit, ResourceLimitId::MaxSvgBytes.as_str());
    assert_eq!(limit.max, below_exact);
    assert!(limit.actual > limit.max);
    assert!(limit.explicit_overrides.iter().any(|resource_override| {
        resource_override.id == ResourceLimitId::MaxSvgBytes
            && resource_override.value == below_exact
    }));
}

fn assert_contains(haystack: &str, needle: &str) {
    assert!(
        haystack.contains(needle),
        "expected SVG to contain {needle:?}"
    );
}

#[test]
fn quadrantchart_frontmatter_title_and_accessibility_metadata_match_mermaid() {
    let svg = render_quadrantchart_svg_from_text(
        r#"---
title: Frontmatter quadrant
---
quadrantChart
  accTitle: Accessible quadrant
  accDescr: Quadrant description
  x-axis Low --> High
  y-axis Low --> High
  Feature: [0.5, 0.5]
"#,
    );

    assert_contains(&svg, ">Frontmatter quadrant</text>");
    assert_contains(&svg, r#"aria-labelledby="chart-title-quadrantchart""#);
    assert_contains(&svg, r#"aria-describedby="chart-desc-quadrantchart""#);
    assert_contains(
        &svg,
        r#"<title id="chart-title-quadrantchart">Accessible quadrant</title>"#,
    );
    assert_contains(
        &svg,
        r#"<desc id="chart-desc-quadrantchart">Quadrant description</desc>"#,
    );
}

#[test]
fn quadrantchart_body_title_overrides_frontmatter_title() {
    let svg = render_quadrantchart_svg_from_text(
        r#"---
title: Frontmatter quadrant
---
quadrantChart
  title Body quadrant
  Feature: [0.5, 0.5]
"#,
    );

    assert_contains(&svg, ">Body quadrant</text>");
    assert!(!svg.contains(">Frontmatter quadrant</text>"));
}

#[test]
fn quadrantchart_title_semicolons_reach_the_title_dom_without_creating_quadrants() {
    let svg = render_quadrantchart_svg_from_text(
        "quadrantChart\ntitle Plan; quadrant-1 Hidden\nquadrant-2 Visible\n",
    );
    let document = roxmltree::Document::parse(&svg).unwrap();
    let title = document
        .descendants()
        .find(|node| node.has_tag_name("g") && node.attribute("class") == Some("title"))
        .unwrap();
    assert_eq!(
        title
            .children()
            .find(|node| node.has_tag_name("text"))
            .unwrap()
            .text(),
        Some("Plan; quadrant-1 Hidden")
    );
    let quadrant_texts = document
        .descendants()
        .filter(|node| node.has_tag_name("g") && node.attribute("class") == Some("quadrant"))
        .map(|node| {
            node.children()
                .find(|child| child.has_tag_name("text"))
                .unwrap()
                .text()
                .unwrap_or("")
        })
        .collect::<Vec<_>>();
    assert_eq!(quadrant_texts, ["", "Visible", "", ""]);
}

#[test]
fn quadrantchart_multiline_literal_tokens_reach_svg_text_nodes() {
    for ending in ["\n", "\r\n"] {
        for (open, close) in [("\"", "\""), ("\"`", "`\"")] {
            let source = format!(
                "quadrantChart{ending}\
                 x-axis {open}Low{ending}Effort{close} --> High{ending}\
                 quadrant-1 {open}**First**{ending}Second{close} ???{ending}\
                 quadrant-2 {open}Literal\\nValue{close}{ending}\
                 {open}Point{ending}Name{close}: [0.2, 0.8]{ending}"
            );
            let svg = render_quadrantchart_svg_from_text(&source);
            let document = roxmltree::Document::parse(&svg).unwrap();
            for (class, expected) in [
                ("label", "Low\nEffort"),
                ("quadrant", "**First**\nSecond ???"),
                ("quadrant", r"Literal\nValue"),
                ("data-point", "Point\nName"),
            ] {
                assert!(
                    document.descendants().any(|node| {
                        node.has_tag_name("g")
                            && node.attribute("class") == Some(class)
                            && node.children().any(|child| {
                                child.has_tag_name("text") && child.text() == Some(expected)
                            })
                    }),
                    "missing literal {class} text {expected:?}"
                );
            }
            assert!(
                !document.descendants().any(|node| {
                    node.has_tag_name("foreignObject") || node.has_tag_name("tspan")
                })
            );
        }
    }
}

#[test]
fn quadrantchart_default_point_fill_matches_mermaid_11_16_theme_output() {
    let svg = render_quadrantchart_svg_from_text(
        r#"quadrantChart
  title Boundary points
  x-axis Left --> Right
  y-axis Bottom --> Top
  quadrant-1 Q1
  quadrant-2 Q2
  quadrant-3 Q3
  quadrant-4 Q4
  P0: [0, 0]
  P1: [1, 1]
"#,
    );

    assert_contains(
        &svg,
        r#"<circle cx="31" cy="469" r="5" fill="hsl(240, 100%, NaN%)" stroke="hsl(240, 100%, NaN%)" stroke-width="0px"/>"#,
    );
}

#[test]
fn quadrantchart_theme_variable_can_override_default_point_fill() {
    let svg = render_quadrantchart_svg_from_text(
        r##"%%{init: {"themeVariables": {"quadrantPointFill": "#facc15", "quadrantPointTextFill": "#111827"}}}%%
quadrantChart
  title Priority
  x-axis Low --> High
  y-axis Low --> High
  quadrant-1 Plan
  Feature: [0.7, 0.8]
"##,
    );

    assert!(!svg.contains("NaN"), "SVG leaked invalid color: {svg}");
    let document = roxmltree::Document::parse(&svg).unwrap();
    let circle = document
        .descendants()
        .find(|node| node.has_tag_name("circle"))
        .unwrap();
    assert_eq!(circle.attribute("fill"), Some("#facc15"));
    assert_eq!(circle.attribute("stroke"), Some("#facc15"));
    assert_eq!(circle.attribute("r"), Some("5"));
    assert_eq!(circle.attribute("stroke-width"), Some("0px"));
    assert_contains(&svg, r##"fill="#111827" font-size="12""##);
}

#[test]
fn quadrantchart_redux_dark_primary_override_derives_quadrant_fill() {
    let svg = render_quadrantchart_svg_from_text(
        r##"%%{init: {"theme": "redux-dark", "themeVariables": {"primaryColor": "#123456"}}}%%
quadrantChart
  title Priority
  x-axis Low --> High
  y-axis Low --> High
  quadrant-1 Plan
  quadrant-2 Build
  Feature: [0.8, 0.8]
"##,
    );

    assert_contains(&svg, r##"fill="#123456""##);
}

#[test]
fn quadrantchart_svg_preserves_db_accessibility_text() {
    for (title, description, expected_title, expected_description) in [
        (
            "Accessible <!--a11y-->",
            "First\n<!--a11y-->",
            Some("Accessible "),
            Some("First\n"),
        ),
        (
            "<!--a11y-->\u{0085}<!--a11y-->",
            "<!--a11y-->\u{0085}<!--a11y-->",
            Some("\u{0085}"),
            Some("\u{0085}"),
        ),
        ("<!--a11y-->", "<!--a11y-->", None, None),
    ] {
        let source = format!(
            "quadrantChart\naccTitle: {title}\naccDescr {{\n{description}\n}}\nA: [0.5,0.5]\n"
        );
        let svg = render_quadrantchart_svg_from_text(&source);
        common::assert_svg_accessibility(&svg, expected_title, expected_description);
    }
}

#[test]
fn native_theme_v2_quadrant_resolves_roles_before_layout_and_preserves_point_overrides() {
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version":2,"extends":"paper",
                "roles":{"surface.node":"#DDEEFF","surface.container":"#EEF1F4","stroke.connector":"#123456","text.title":"#213243"},
                "typography":{"sans":["Chart Body","sans-serif"],"serif":["Chart Title","serif"],"title_family":"serif","base_size_px":20},
                "appearances":{"light":{"data":{"ink":["#15505D","#54216B","#713336","#433511"]}}}
            }"##,
            None,
        )
        .unwrap();
    let source = concat!(
        "---\nconfig:\n  quadrantChart:\n    pointLabelFontSize: 13\n    xAxisPosition: bottom\n---\n",
        "quadrantChart\ntitle Value\nx-axis Low --> High\nquadrant-1 First\n",
        "Tail: [0.5, 0.0] radius: 24\n",
        "Native: [0.2, 0.7]\nStyled: [0.75, 0.9] radius: 9, color: #aabbcc\n",
        "Small: [0.35, 0.0] radius: 3\n",
    );
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap();
    let prepared = family::prepare(
        parsed.presentation(),
        &LayoutOptions::default(),
        RenderEnvironment::deterministic()
            .begin_session_with_native_theme(NativeTheme::new(theme))
            .unwrap(),
    )
    .unwrap();
    let rendered = prepared
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap();
    let dom = roxmltree::Document::parse(rendered.svg()).unwrap();
    let find_label = |name| {
        dom.descendants()
            .find(|node| node.has_tag_name("text") && node.text() == Some(name))
            .unwrap()
    };
    let point_for = |name| {
        find_label(name)
            .parent()
            .unwrap()
            .children()
            .find(|node| node.has_tag_name("circle"))
            .unwrap()
    };
    let native_label = find_label("Native");
    assert_eq!(point_for("Native").attribute("fill"), Some("#713336"));
    let styled = point_for("Styled");
    assert_eq!(styled.attribute("fill"), Some("#aabbcc"));
    assert_eq!(styled.attribute("r"), Some("9"));
    let label_y = |name| {
        find_label(name)
            .attribute("transform")
            .unwrap()
            .split_once(", ")
            .unwrap()
            .1
            .split_once(')')
            .unwrap()
            .0
            .parse::<f64>()
            .unwrap()
    };
    let point_y = |name| {
        point_for(name)
            .attribute("cy")
            .unwrap()
            .parse::<f64>()
            .unwrap()
    };
    assert!((label_y("Styled") - point_y("Styled") - 14.0).abs() < 1e-6);
    assert!(
        (point_y("Tail") - label_y("Tail") - 29.0).abs() < 1e-6,
        "{:?} {:?}",
        point_for("Tail").attributes().collect::<Vec<_>>(),
        find_label("Tail").attributes().collect::<Vec<_>>(),
    );
    assert_eq!(
        find_label("Tail").attribute("dominant-baseline"),
        Some("text-after-edge")
    );
    assert!(label_y("Small") < point_y("Small"));
    assert_eq!(
        find_label("Small").attribute("dominant-baseline"),
        Some("text-after-edge")
    );
    assert_eq!(native_label.attribute("font-size"), Some("13"));
    let title = dom
        .descendants()
        .find(|node| node.has_tag_name("text") && node.text() == Some("Value"))
        .unwrap();
    assert_eq!(title.attribute("fill"), Some("#213243"));
    assert_eq!(title.attribute("font-size"), Some("25"));
    assert!(
        dom.descendants()
            .any(|node| node.has_tag_name("rect") && node.attribute("fill") == Some("#DDEEFF"))
    );
}
