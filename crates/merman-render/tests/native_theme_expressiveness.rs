#![cfg(all(
    feature = "all-diagrams",
    feature = "layout-cytoscape",
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "presets"
))]

use kurbo::{BezPath, PathEl};
use merman_core::{MermaidEngine, ParseOptions};
use merman_render::environment::{
    HostMeasurementResult, HostTextMeasurementRequest, HostTextMeasurer, MeasurementProfileId,
    RenderEnvironment, TextMeasurementPhase, TextMeasurementPolicy, TextMeasurementProfileIdentity,
};
use merman_render::svg::{SvgGeneration, SvgOutputProfile, SvgRenderOptions};
use merman_render::theme::{NativeTheme, ThemePortabilityRequirement};
use merman_render::{LayoutOptions, family};
use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
use roxmltree::{Document, Node};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

fn theme(document: Value) -> NativeTheme {
    NativeTheme::new(
        ThemeCompiler::new()
            .compile_json(document.to_string().as_bytes(), None)
            .unwrap(),
    )
}

fn render_with_profile(
    source: &str,
    native: NativeTheme,
    profile: SvgOutputProfile,
) -> merman_render::Result<String> {
    render_in_environment(source, native, profile, RenderEnvironment::deterministic())
}

fn render_in_environment(
    source: &str,
    native: NativeTheme,
    profile: SvgOutputProfile,
    environment: RenderEnvironment,
) -> merman_render::Result<String> {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap_or_else(|error| panic!("{source}: {error}"))
        .unwrap();
    let session = environment.begin_session_with_native_theme(native).unwrap();
    let result = family::prepare(parsed.presentation(), &LayoutOptions::default(), session)?
        .render_svg_for_target(
            &SvgRenderOptions {
                diagram_id: Some("theme-probe".to_owned()),
                ..Default::default()
            },
            &Default::default(),
            None,
            SvgGeneration::Full,
            profile,
        )?;
    Ok(result.svg().to_owned())
}

fn render(source: &str, native: NativeTheme) -> String {
    render_with_profile(source, native, SvgOutputProfile::MermaidV12Parity)
        .unwrap_or_else(|error| panic!("{source}: {error}"))
}

fn paths(svg: &str) -> BTreeMap<String, String> {
    Document::parse(svg)
        .unwrap()
        .descendants()
        .filter(|node| node.has_tag_name("path") && node.attribute("data-et") == Some("edge"))
        .map(|node| {
            (
                node.attribute("data-id").unwrap().to_owned(),
                node.attribute("d").unwrap().to_owned(),
            )
        })
        .collect()
}

fn flow_theme(style: &str) -> NativeTheme {
    theme(json!({
        "schema_version": 2, "extends": "studio",
        "form": {"edge_style": style, "elevation": "flat", "marker_style": "classic"}
    }))
}

#[test]
fn dagre_and_elk_paint_deterministic_sketches_and_keep_authored_curves() {
    let is_sketch = |path: &str| {
        let path = BezPath::from_svg(path).unwrap();
        path.elements()
            .iter()
            .any(|op| matches!(op, PathEl::CurveTo(..)))
            && path
                .elements()
                .iter()
                .filter(|op| matches!(op, PathEl::MoveTo(..)))
                .count()
                > 1
    };
    for backend in ["dagre", "elk"] {
        let source = |config: &str, body: &str| {
            format!(
                "---\nconfig: {{layout: {backend}, htmlLabels: false, handDrawnSeed: 17{config}}}\n---\n\
                 flowchart LR\nA first@--> B\nB second@--> C\n{body}"
            )
        };
        let plain = source("", "");
        let svg = render(&plain, flow_theme("sketch"));
        assert_eq!(svg, render(&plain, flow_theme("sketch")), "{backend}");
        let sketched = paths(&svg);
        assert_eq!(sketched.len(), 2, "{backend}");
        assert!(
            sketched.values().all(|path| is_sketch(path)),
            "{backend}: {sketched:?}"
        );
        let different_seed = plain.replace("handDrawnSeed: 17", "handDrawnSeed: 53");
        assert_ne!(
            sketched,
            paths(&render(&different_seed, flow_theme("sketch")))
        );
        let straight = render(&plain, flow_theme("straight"));
        assert!(
            paths(&straight).values().all(|path| !is_sketch(path)),
            "{backend}"
        );

        let mixed = render(&source("", "first@{curve: linear}\n"), flow_theme("sketch"));
        let mixed = paths(&mixed);
        assert!(!is_sketch(&mixed["first"]), "{backend}");
        assert_eq!(mixed["second"], sketched["second"], "{backend}");
        let authored = render(
            &source(", flowchart: {curve: linear}", ""),
            flow_theme("sketch"),
        );
        assert!(
            paths(&authored).values().all(|path| {
                BezPath::from_svg(path)
                    .unwrap()
                    .elements()
                    .iter()
                    .all(|element| matches!(element, PathEl::MoveTo(..) | PathEl::LineTo(..)))
            }),
            "{backend}"
        );

        #[cfg(feature = "native-compact")]
        {
            let source = format!(
                "---\nconfig: {{layout: {backend}, look: classic, htmlLabels: false, \
                 flowchart: {{htmlLabels: false}}, elk: {{lineHops: false}}}}\n\
                 ---\nflowchart LR\nA --> B\n"
            );
            let error = render_with_profile(
                &source,
                flow_theme("sketch"),
                SvgOutputProfile::NativeCompact,
            )
            .unwrap_err();
            assert!(
                matches!(
                    error,
                    merman_render::Error::UnsupportedSvgOutputProfile { .. }
                ),
                "{backend}: {error}"
            );
            assert!(error.to_string().contains("sketch"), "{backend}: {error}");
        }
    }
}

#[test]
fn neo_masks_only_the_single_pass_edges_and_keeps_sketch_marker_contacts() {
    use kurbo::ParamCurve;

    let preset = || {
        NativeTheme::new(
            ThemeCompiler::new()
                .compile_preset(BuiltinPreset::Sketch, None)
                .unwrap(),
        )
    };
    for (backend, curve) in [("dagre", "linear"), ("elk", "rounded")] {
        let source = |curve| {
            format!(
                "---\nconfig: {{layout: {backend}, look: neo, htmlLabels: false{curve}}}\n\
                 ---\nflowchart LR\nA edge@--> B\n"
            )
        };
        let edge_paint = |svg: &str| {
            let document = Document::parse(svg).unwrap();
            let edge = document
                .descendants()
                .find(|node| node.attribute("data-et") == Some("edge"))
                .unwrap();
            assert_eq!(edge.attribute("data-look"), Some("neo"));
            let marker_ref = edge.attribute("marker-end").unwrap();
            let marker_id = marker_ref
                .strip_prefix("url(#")
                .unwrap()
                .strip_suffix(')')
                .unwrap();
            let marker = document
                .descendants()
                .find(|node| node.has_tag_name("marker") && node.attribute("id") == Some(marker_id))
                .unwrap();
            assert_eq!(marker.attribute("orient"), Some("auto"));
            (
                BezPath::from_svg(edge.attribute("d").unwrap()).unwrap(),
                edge.attribute("style").unwrap_or_default().to_owned(),
                marker.attribute("refX").unwrap().to_owned(),
            )
        };
        let (sketch, style, marker) = edge_paint(&render(&source(""), preset()));
        assert!(
            !style.contains("stroke-dasharray: 0 0 "),
            "{backend}: {style}"
        );
        assert!(
            sketch
                .elements()
                .iter()
                .filter(|op| matches!(op, PathEl::MoveTo(..)))
                .count()
                > 1,
            "{backend}"
        );
        let (plain, style, plain_marker) = edge_paint(&render(
            &source(&format!(", flowchart: {{curve: {curve}}}")),
            preset(),
        ));
        assert!(
            style.contains("stroke-dasharray: 0 0 "),
            "{backend}: {style}"
        );
        assert_eq!(marker, plain_marker, "{backend}");
        let sketch_end = sketch.segments().last().unwrap();
        let plain_end = plain.segments().last().unwrap();
        assert!(matches!(sketch_end, kurbo::PathSeg::Line(_)), "{backend}");
        assert_eq!(sketch_end.end(), plain_end.end(), "{backend}");
        let sketch_tangent = sketch_end.end() - sketch_end.start();
        let plain_tangent = plain_end.end() - plain_end.start();
        assert!(
            sketch_tangent.cross(plain_tangent).abs() < 1e-6,
            "{backend}"
        );
        assert!(sketch_tangent.dot(plain_tangent) > 0.0, "{backend}");
    }
}

#[test]
fn elk_line_hops_use_the_authored_curve_under_a_sketch_theme() {
    let source = include_str!("fixtures/elk/flowchart_crossings.mmd");
    let edge_paths = |curve, hops| {
        paths(&render(
            &format!(
                "---\nconfig: {{layout: elk, flowchart: {{curve: {curve}}}, elk: {{lineHops: {hops}}}}}\n---\n{source}"
            ),
            flow_theme("sketch"),
        ))
    };
    assert_eq!(edge_paths("basis", true), edge_paths("basis", false));
    let rounded = edge_paths("rounded", true);
    assert!(rounded.values().any(|path| path.contains('A')));
    assert_ne!(rounded, edge_paths("rounded", false));
}

#[cfg(feature = "native-compact")]
#[test]
fn elk_native_compact_accepts_a_two_point_linear_opt_out_of_sketch() {
    let source = "\
---\nconfig:\n  layout: elk\n  look: classic\n  htmlLabels: false\n  flowchart: {htmlLabels: false, curve: linear}\n  elk: {lineHops: false}\n---\n\
flowchart LR\nA --> B\n";
    let svg = render_with_profile(
        source,
        flow_theme("sketch"),
        SvgOutputProfile::NativeCompact,
    )
    .expect("ELK compact accepts an explicit two-point linear shaft");
    let document = Document::parse(&svg).unwrap();
    let edge = document
        .descendants()
        .find(|node| node.has_tag_name("path") && node.attribute("marker-end").is_some())
        .unwrap();
    let path = BezPath::from_svg(edge.attribute("d").unwrap()).unwrap();
    assert!(matches!(
        path.elements(),
        [PathEl::MoveTo(_), PathEl::LineTo(_)]
    ));
}

#[test]
fn require_portable_rejects_authored_but_not_inherited_gantt_patterns() {
    let environment = || {
        RenderEnvironment::deterministic()
            .with_theme_portability_requirement(ThemePortabilityRequirement::RequirePortable)
    };
    let source = "gantt\ndateFormat YYYY-MM-DD\ntodayMarker off\nShip :a, 2026-01-01, 1d\n";
    let inherited = theme(json!({"schema_version": 2, "extends": "high-contrast"}));
    assert!(inherited.resolved().family("gantt").data.pattern_encoding);
    render_in_environment(
        source,
        inherited,
        SvgOutputProfile::MermaidV12Parity,
        environment(),
    )
    .expect("inherited preset defaults are portable");

    let authored = theme(json!({
        "schema_version": 2, "extends": "studio",
        "overrides": [{"families": ["gantt"], "data": {"pattern_encoding": true}}]
    }));
    let error = render_in_environment(
        source,
        authored,
        SvgOutputProfile::MermaidV12Parity,
        environment(),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        merman_render::Error::UnsupportedNativeThemeFeature {
            family_id: merman_render::DiagramFamilyId::GANTT,
            message: "This diagram family does not support categorical theme patterns.",
        }
    ));
}

fn density_theme(density: &str) -> NativeTheme {
    theme(json!({
        "schema_version": 2,
        "extends": "studio",
        "form": {"density": density, "chart": {"bar_radius": 0}}
    }))
}

fn viewport_extent(svg: &str) -> f64 {
    Document::parse(svg)
        .unwrap()
        .root_element()
        .attribute("viewBox")
        .unwrap()
        .split_ascii_whitespace()
        .skip(2)
        .map(|value| value.parse::<f64>().unwrap())
        .sum()
}

#[test]
fn density_changes_geometry_in_each_native_family() {
    for source in [
        "sequenceDiagram\nA->>B: One\nB-->>A: Two\nA->>B: Three\n",
        "block\ncolumns 2\nA[\"Alpha\"] B[\"Beta\"]\n",
        "erDiagram\nA ||--o{ B : owns\n",
        "architecture-beta\ngroup core\nservice a(server)[A] in core\nservice b(server)[B] in core\na:R -- L:b\n",
        "C4Context\nPerson(a, \"User\")\nSystem(b, \"System\")\nRel(a, b, \"Uses\")\n",
        "pie\n  \"One\" : 2\n  \"Two\" : 3\n",
    ] {
        let [compact, balanced, airy] = ["compact", "balanced", "airy"]
            .map(|density| viewport_extent(&render(source, density_theme(density))));
        assert!(
            compact < balanced && balanced < airy,
            "{source}: {compact}, {balanced}, {airy}"
        );
    }

    let source = "xychart\ntitle \"Totals\"\nx-axis [A, B]\ny-axis 0 --> 10\nbar [5, 10]\n";
    let bar_height = |density| {
        let svg = render(source, density_theme(density));
        Document::parse(&svg)
            .unwrap()
            .descendants()
            .find(|node| node.attribute("class") == Some("bar-plot-0"))
            .unwrap()
            .children()
            .find(|node| node.has_tag_name("rect"))
            .unwrap()
            .attribute("height")
            .unwrap()
            .parse::<f64>()
            .unwrap()
    };
    assert!(bar_height("compact") > bar_height("balanced"));
    assert!(bar_height("balanced") > bar_height("airy"));

    let explicit = "---\nconfig: {block: {padding: 24}}\n---\nblock\nA[\"Alpha\"]\n";
    assert_eq!(
        render(explicit, density_theme("compact")),
        render(explicit, density_theme("airy"))
    );
}

fn is_painted(node: Node<'_, '_>, color: &str) -> bool {
    ["fill", "stroke", "color", "style"]
        .iter()
        .any(|attribute| {
            node.attribute(*attribute)
                .is_some_and(|value| value.contains(color))
        })
}

#[test]
fn family_data_contrast_repair_changes_the_rendered_series() {
    let compiler = ThemeCompiler::new();
    let document = compiler
        .parse_json(
            br##"{
        "schema_version": 2,
        "extends": "studio",
        "overrides": [{
            "families": ["xychart"],
            "data": {"ink": ["#F4F5F6", "#0F766E", "#7C3AED", "#9A3412"]}
        }]
    }"##,
        )
        .unwrap();
    let original = compiler.compile(&document, None).unwrap();
    let adjusted = compiler
        .clone()
        .with_auto_fix_contrast(true)
        .compile(&document, None)
        .unwrap();
    let repair = document
        .apply_contrast_fix(&original, &adjusted)
        .unwrap()
        .unwrap();
    let repaired = compiler
        .with_strict_contrast(true)
        .compile_json(&serde_json::to_vec(&repair).unwrap(), None)
        .unwrap();
    let source = "xychart\nx-axis [A, B]\nline [2, 4]\n";
    let series_ink = |resolved| {
        let svg = render(source, NativeTheme::new(resolved));
        Document::parse(&svg)
            .unwrap()
            .descendants()
            .find(|node| node.attribute("class") == Some("line-plot-0"))
            .unwrap()
            .children()
            .find(|node| node.has_tag_name("path"))
            .unwrap()
            .attribute("stroke")
            .unwrap()
            .to_owned()
    };
    assert_eq!(repaired.data().ink, original.data().ink);
    let expected = repaired.family("xychart").data.ink(0).to_string();
    assert_eq!(series_ink(original), "#F4F5F6");
    assert_ne!(expected, "#F4F5F6");
    assert_eq!(series_ink(repaired), expected);
}

fn ordinal_theme() -> NativeTheme {
    theme(json!({
        "schema_version": 2,
        "extends": "studio",
        "overrides": [{
            "families": ["architecture", "block", "c4", "state", "mindmap", "kanban"],
            "node_ordinal_palette": true,
            "data": {
                "fill": ["#204165", "#6C3538", "#28583E", "#4C386B"],
                "ink": ["#004488", "#922C36", "#1F6243", "#532B86"],
                "fill_ink": "#F6F7F8"
            }
        }]
    }))
}

#[test]
fn ordinal_palettes_use_family_fills_borders_and_ink() {
    for source in [
        "block\ncolumns 2\nA[\"Alpha\"] B[\"Beta\"]\n",
        "stateDiagram-v2\nA --> B\n",
        "architecture-beta\nservice a(server)[Alpha]\nservice b(server)[Beta]\na:R -- L:b\n",
        "C4Context\nPerson(a, \"Alpha\")\nSystem(b, \"Beta\")\n",
        "kanban\n  todo[Todo]\n    a[Alpha]\n    b[Beta]\n",
    ] {
        let svg = render(source, ordinal_theme());
        let doc = Document::parse(&svg).unwrap();
        for color in ["#204165", "#6C3538", "#004488", "#922C36", "#F6F7F8"] {
            assert!(
                doc.descendants().any(|node| is_painted(node, color)),
                "{source}: {color}"
            );
        }
    }

    let svg = render(
        "mindmap\n  root((Root))\n    Alpha\n      Beta\n",
        ordinal_theme(),
    );
    let doc = Document::parse(&svg).unwrap();
    let slots = doc
        .descendants()
        .filter_map(|node| {
            Some((
                node.attribute("data-merman-mindmap-branch")?,
                node.attribute("data-merman-mindmap-ink")?,
                node.attribute("fill")?,
            ))
        })
        .collect::<Vec<_>>();
    assert_eq!(slots, [("0", "0", "#F6F7F8"), ("1", "1", "#F6F7F8")]);
    assert!(svg.contains("fill:#6C3538") && svg.contains("stroke:#922C36"));
}

#[test]
fn source_paint_still_overrides_ordinal_colors() {
    for source in [
        "block\nA[\"Alpha\"]\nstyle A fill:#112244,stroke:#336699,color:#FFFDDD\n",
        "stateDiagram-v2\nA --> B\nclassDef authored fill:#112244,stroke:#336699,color:#FFFDDD\nclass A authored\n",
        "C4Context\nPerson(a, \"Alpha\")\nUpdateElementStyle(a, $bgColor=\"#112244\", $borderColor=\"#336699\", $fontColor=\"#FFFDDD\")\n",
    ] {
        let svg = render(source, ordinal_theme());
        let doc = Document::parse(&svg).unwrap();
        for color in ["#112244", "#336699", "#FFFDDD"] {
            assert!(
                doc.descendants().any(|node| is_painted(node, color)),
                "{source}: {color}"
            );
        }
        assert!(
            !svg.contains("#204165") || source.starts_with("block"),
            "{source}"
        );
    }
}

#[test]
fn block_html_paragraphs_inherit_the_paired_card_ink_only_on_ordinal_nodes() {
    let svg = render(
        "---\nconfig: {layout: dagre, htmlLabels: true}\n---\n\
         block\ncolumns 2\nA[\"Ordinal card\"] B[\"Authored card\"]\n\
         style B fill:#112244,color:#F0E1D2\n",
        ordinal_theme(),
    );
    let document = Document::parse(&svg).unwrap();
    let css = document
        .descendants()
        .find(|node| node.has_tag_name("style"))
        .and_then(|node| node.text())
        .unwrap();
    assert!(css.contains("#theme-probe .nodeLabel.merman-block-ordinal-ink p{color:inherit;}"));
    let paragraph_style = |text| {
        let paragraph = document
            .descendants()
            .find(|node| node.has_tag_name("p") && node.text() == Some(text))
            .unwrap();
        assert!(paragraph.attribute("style").is_none());
        let span = paragraph.parent_element().unwrap();
        assert!(span.has_tag_name("span"));
        span
    };
    let ordinal_span = paragraph_style("Ordinal card");
    assert_eq!(
        ordinal_span.attribute("class"),
        Some("nodeLabel merman-block-ordinal-ink")
    );
    assert!(
        ordinal_span
            .attribute("style")
            .unwrap()
            .contains("color:#F6F7F8")
    );
    assert!(
        ordinal_span
            .ancestors()
            .any(|node| node.children().any(|child| is_painted(child, "#204165"))),
        "the light paragraph ink is paired with the dark card fill"
    );
    assert_eq!(
        paragraph_style("Authored card").attribute("class"),
        Some("nodeLabel")
    );
}

#[test]
fn state_ordinal_paint_leaves_css_variable_fill_and_stroke_to_the_source_class() {
    let svg = render(
        "---\nconfig: {layout: dagre, look: classic, htmlLabels: false}\n---\n\
         stateDiagram-v2\nA --> B\nclassDef hot fill:var(--card),stroke:var(--outline)\nclass A hot\n",
        ordinal_theme(),
    );
    let document = Document::parse(&svg).unwrap();
    assert!(svg.contains("fill:var(--card)!important;stroke:var(--outline)!important;"));
    let state = |id| {
        document
            .descendants()
            .find(|node| {
                node.has_tag_name("g")
                    && node
                        .attribute("id")
                        .is_some_and(|value| value.starts_with(id))
            })
            .unwrap()
    };
    let authored = state("theme-probe-state-A-");
    for color in ["#204165", "#004488", "#F6F7F8"] {
        assert!(
            !authored.descendants().any(|node| is_painted(node, color)),
            "{color}"
        );
    }
    let ordinal = state("theme-probe-state-B-");
    for color in ["#6C3538", "#922C36", "#F6F7F8"] {
        assert!(
            ordinal.descendants().any(|node| is_painted(node, color)),
            "{color}"
        );
    }
}

#[derive(Default)]
struct CodeFontProbe(Mutex<Vec<String>>);

impl HostTextMeasurer for CodeFontProbe {
    fn measure(&self, request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
        if request.style.font_family.as_deref() == Some(r#""Probe Code", sans-serif"#) {
            self.0.lock().unwrap().push(request.text.to_owned());
        }
        Ok(None)
    }
}

#[test]
fn code_family_is_measured_and_emitted_for_flow_code_and_sequence_keywords() {
    let native = theme(json!({
        "schema_version": 2, "extends": "studio",
        "typography": {
            "sans": ["Probe Code", "sans-serif"],
            "body_family": "serif", "title_family": "serif", "code_family": "sans"
        }
    }));
    let probe = Arc::new(CodeFontProbe::default());
    let identity = TextMeasurementProfileIdentity::new(
        MeasurementProfileId::new("test.theme-v2-code-font").unwrap(),
        "1",
    )
    .unwrap();
    let environment = RenderEnvironment::deterministic().with_text_measurement_policy(
        TextMeasurementPolicy::host_display(identity, probe.clone(), TextMeasurementPhase::ALL),
    );
    let render = |source| {
        render_in_environment(
            source,
            native.clone(),
            SvgOutputProfile::MermaidV12Parity,
            environment.clone(),
        )
        .unwrap()
    };
    let flow =
        "---\nconfig: {htmlLabels: true}\n---\nflowchart LR\nA[\"Plain <code>token</code>\"]\n";
    let svg = render(flow);
    let doc = Document::parse(&svg).unwrap();
    let code = doc
        .descendants()
        .find(|node| node.tag_name().name() == "code")
        .unwrap();
    assert!(
        code.attribute("style")
            .unwrap()
            .contains(r#"font-family:"Probe Code", sans-serif"#)
    );
    let sequence = "sequenceDiagram\nloop Retry\nA->>B: Work\nend\n";
    let svg = render(sequence);
    let doc = Document::parse(&svg).unwrap();
    let keyword = doc
        .descendants()
        .find(|node| node.attribute("class") == Some("labelText"))
        .unwrap();
    assert_eq!(keyword.text(), Some("loop"));
    assert!(keyword.attribute("style").unwrap().contains("Probe Code"));
    assert!(doc.descendants().any(|node| {
        node.attribute("class") == Some("messageText")
            && !node
                .attribute("style")
                .unwrap_or_default()
                .contains("Probe Code")
    }));
    let measured = probe.0.lock().unwrap();
    for text in ["token", "loop"] {
        assert!(measured.iter().any(|run| run == text), "{measured:?}");
    }
    assert!(!measured.iter().any(|run| run == "Work"));
}

#[test]
fn all_builtin_preset_appearances_render_flowcharts_and_charts() {
    let compiler = ThemeCompiler::new().with_strict_contrast(true);
    let mut appearances = 0;
    for &preset in BuiltinPreset::ALL {
        for &appearance in preset.supported_appearances() {
            appearances += 1;
            let resolved = compiler.compile_preset(preset, Some(appearance)).unwrap();
            let native = NativeTheme::new(resolved);
            let flow = render("flowchart LR\nA --> B\n", native.clone());
            assert_eq!(paths(&flow).len(), 1, "{preset}:{appearance}");
            let pie = render("pie\n  \"One\" : 2\n  \"Two\" : 3\n", native);
            let doc = Document::parse(&pie).unwrap();
            assert!(
                viewport_extent(&pie) > 0.0
                    && doc.descendants().any(|node| node.has_tag_name("path")),
                "{preset}:{appearance}"
            );
        }
    }
    assert_eq!(BuiltinPreset::ALL.len(), 21);
    assert_eq!(appearances, 31);
}
