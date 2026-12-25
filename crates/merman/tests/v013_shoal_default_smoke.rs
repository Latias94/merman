use merman::model::family::diagram_family_selectors;
use merman::svg::{
    LayoutAdaptation, LayoutOptions, NativeMathFallbackPolicy, RenderCapability, SvgOutputProfile,
    SvgPipeline,
};
use merman::{
    DrawListRequest, OperationControl, PrepareSourceRequest, RenderError, RenderOutput,
    RenderRequest, RenderTarget, Renderer, SvgRequest,
};
use merman_render::Error;
use std::collections::BTreeSet;

const FLOWCHART: &str = "---\nconfig:\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\nflowchart LR\nA[Start] --> B[Finish]";
const MINDMAP: &str = "mindmap\n  root((Plan))\n    Research\n    Delivery";

const FAMILIES: &[(&str, &str)] = &[
    (
        "agentflow",
        "agentflow-beta LR\nflow Agent[Worker]\nA[Ask] --> B[Reply]\nend",
    ),
    (
        "architecture",
        "architecture-beta\nservice api(server)[API]\nservice db(database)[DB]\napi:R --> L:db",
    ),
    (
        "block",
        "block-beta\ncolumns 2\nA[\"App\"] B[\"DB\"]\nA --> B",
    ),
    (
        "c4",
        "C4Context\nPerson(user, \"Reader\")\nSystem(api, \"Catalog\")\nRel(user, api, \"Browses\")",
    ),
    (
        "class",
        "classDiagram\nShelf \"1\" *-- \"many\" Book : contains",
    ),
    (
        "cynefin",
        "cynefin-beta\n  clear\n    \"Runbook\"\n  complex\n    \"Retrospective\"\n  clear --> complex : \"Probe\"",
    ),
    ("er", "erDiagram\nCUSTOMER ||--o{ ORDER : places"),
    (
        "eventmodeling",
        "eventmodeling\ntf 01 ui CartScreen\ntf 02 cmd AddItem\ntf 03 evt ItemAdded",
    ),
    ("flowchart", "flowchart LR\nA[Start] --> B[Finish]"),
    (
        "gantt",
        "gantt\n  dateFormat YYYY-MM-DD\n  section Plan\n  Draft :draft, 2026-01-01, 2d",
    ),
    (
        "gitGraph",
        "gitGraph\n  commit\n  branch docs\n  checkout docs\n  commit",
    ),
    ("info", "info"),
    ("ishikawa", "ishikawa-beta\n    Problem\n        Cause A"),
    (
        "journey",
        "journey\n  title Rollout\n  section Plan\n  Ship: 5: Team",
    ),
    ("json", "json\n{\"name\": \"merman\", \"version\": 13.0}"),
    ("kanban", "kanban\n  Todo[To do]\n    task[Ship]"),
    ("mindmap", MINDMAP),
    ("packet", "packet-beta\n0-7: \"Version\"\n8-15: \"Length\""),
    ("pie", "pie\n  \"Open\" : 2\n  \"Closed\" : 3"),
    (
        "quadrantChart",
        "quadrantChart\n  title Priorities\n  Ship: [0.75, 0.80]",
    ),
    ("radar", "radar-beta\naxis A,B,C\ncurve trend{1,2,3}"),
    (
        "railroad",
        "railroad-beta\nword = sequence(terminal(\"a\"), terminal(\"b\")) ;",
    ),
    (
        "requirement",
        "requirementDiagram\n  requirement Approval {\n    id: 1\n    text: Obtain approval\n    risk: high\n  }",
    ),
    ("sankey", "sankey-beta\nSource,Target,5"),
    ("sequence", "sequenceDiagram\nAlice->>Bob: Hello"),
    ("state", "stateDiagram-v2\n[*] --> Working\nWorking --> [*]"),
    (
        "swimlane",
        "swimlane-beta LR\nsubgraph Customer\n  Request[Request]\nend\nsubgraph Support\n  Answer[Answer]\nend\nRequest --> Answer",
    ),
    (
        "timeline",
        "timeline\n  title Releases\n  2025 : Preview\n  2026 : Stable",
    ),
    ("treeView", "treeView-beta\n  \"Root\"\n    \"Child\""),
    (
        "treemap",
        "treemap-beta\n\"Root\"\n  \"One\": 1\n  \"Two\": 2",
    ),
    (
        "usecase",
        "usecase-beta\nactor User\nA[Sign in]\nUser --> A",
    ),
    (
        "venn",
        "venn-beta\n  set A[\"Alpha\"]:20\n  set B[\"Beta\"]:12\n  union A,B[\"AB\"]:3",
    ),
    (
        "wardley",
        "wardley-beta\nanchor User [0.95, 0.90]\ncomponent App [0.75, 0.85]\nUser -> App",
    ),
    ("xychart", "xychart-beta\n  x-axis [Jan, Feb]\n  bar [2, 3]"),
    (
        "zenuml",
        "zenuml\n  Alice->Bob: Hello\n  Bob-->Alice: Reply",
    ),
];

#[test]
fn every_family_distinguishes_a_preference_from_an_explicit_site_layout() {
    let preferred = Renderer::builder().prefer_shoal_layout().build().unwrap();
    let strict = Renderer::builder()
        .with_site_layout(merman::LayoutBackend::Shoal)
        .build()
        .unwrap();
    for &(family, source) in FAMILIES {
        let plan = |renderer: &Renderer| {
            renderer.render(RenderRequest::svg_plan(
                source,
                OperationControl::new(),
                renderer.default_svg_request(),
            ))
        };
        let RenderOutput::SvgPlan(Some(implicit)) = plan(&preferred).unwrap() else {
            panic!("missing plan for {family}");
        };
        let uses_shoal = matches!(
            family,
            "agentflow"
                | "architecture"
                | "block"
                | "c4"
                | "class"
                | "er"
                | "flowchart"
                | "requirement"
                | "state"
                | "swimlane"
                | "usecase"
        );
        assert_eq!(
            implicit
                .required_capabilities()
                .contains(&RenderCapability::LayoutShoal),
            uses_shoal,
            "{family}"
        );
        if uses_shoal || matches!(family, "eventmodeling" | "mindmap") {
            let RenderOutput::SvgPlan(Some(explicit)) = plan(&strict).unwrap() else {
                panic!("missing explicit plan for {family}");
            };
            assert_eq!(
                explicit.required_capabilities(),
                [RenderCapability::LayoutShoal],
                "{family}"
            );
        } else {
            assert!(
                matches!(
                    plan(&strict),
                    Err(RenderError::Svg(Error::UnsupportedLayoutBackend {
                        backend: "shoal",
                        ..
                    }))
                ),
                "{family}"
            );
        }
    }
}

#[test]
fn default_svg_entry_points_render_every_family() {
    let covered: BTreeSet<_> = FAMILIES.iter().map(|(family, _)| *family).collect();
    assert_eq!(covered.len(), 35);
    assert_eq!(
        covered,
        diagram_family_selectors()
            .iter()
            .map(|selector| selector.logical_family_kind)
            .collect()
    );
    let renderer = Renderer::new();
    let builder = Renderer::builder().build().unwrap();
    let fast = Renderer::fast();
    for (family, source) in FAMILIES {
        let automatic = fast
            .render_svg(source)
            .unwrap_or_else(|error| panic!("{family}: {error}"));
        assert_eq!(
            automatic.output_profile(),
            SvgOutputProfile::NativeCompact,
            "{family}"
        );
        for output in [
            renderer.render_svg(source),
            renderer.render_svg_with(source, SvgRequest::default(), OperationControl::new()),
            builder.render_svg(source),
        ] {
            let output = output.unwrap_or_else(|error| panic!("{family}: {error}"));
            assert_eq!(output.evidence().family_id().as_str(), *family);
            assert_eq!(output.output_profile(), SvgOutputProfile::NativeCompact);
            assert!(output.svg().starts_with("<svg"), "{family}");
        }
    }
}

#[test]
fn graphical_targets_share_the_implicit_shoal_layout() {
    let renderer = Renderer::new();
    let explicit = FLOWCHART.replacen("config:\n", "config:\n  layout: shoal\n", 1);
    let prepared = renderer
        .prepare_source(PrepareSourceRequest::new(
            FLOWCHART,
            OperationControl::new(),
        ))
        .unwrap()
        .unwrap();
    let request = SvgRequest::default();
    let render = |source, target| {
        renderer
            .render(RenderRequest::new(source, target, OperationControl::new()))
            .unwrap()
    };
    let RenderOutput::SvgPlan(Some(plan)) =
        render(FLOWCHART, RenderTarget::SvgPlan(request.clone()))
    else {
        panic!("expected a plan");
    };
    assert!(plan.is_ready());
    assert_eq!(
        plan.required_capabilities(),
        [RenderCapability::LayoutShoal]
    );
    let RenderOutput::SvgPlan(Some(prepared_plan)) = renderer
        .render_prepared(
            &prepared,
            RenderTarget::SvgPlan(request.clone()),
            OperationControl::new(),
        )
        .unwrap()
    else {
        panic!("expected a prepared plan");
    };
    assert_eq!(prepared_plan, plan);

    for target in [
        RenderTarget::LayoutJson(request.clone()),
        RenderTarget::LayoutSnapshot(request.clone()),
    ] {
        let RenderOutput::LayoutJson(Some(implicit)) = render(FLOWCHART, target.clone()) else {
            panic!("expected layout JSON");
        };
        let RenderOutput::LayoutJson(Some(authored)) = render(&explicit, target.clone()) else {
            panic!("expected explicit layout JSON");
        };
        let RenderOutput::LayoutJson(Some(retained)) = renderer
            .render_prepared(&prepared, target, OperationControl::new())
            .unwrap()
        else {
            panic!("expected prepared layout JSON");
        };
        let geometry = implicit.layout().get("layout").expect("layout geometry");
        assert_eq!(Some(geometry), authored.layout().get("layout"));
        assert_eq!(implicit.layout(), retained.layout());
    }
    let edge_geometry = |source| {
        let RenderOutput::EdgeGeometryJson(Some(geometry)) =
            render(source, RenderTarget::EdgeGeometryJson(request.clone()))
        else {
            panic!("expected edge geometry");
        };
        assert_eq!(geometry.edges().len(), 1);
        serde_json::to_value(geometry).unwrap()
    };
    assert_eq!(edge_geometry(FLOWCHART), edge_geometry(&explicit));
    let document = renderer.render(RenderRequest::new(
        FLOWCHART,
        RenderTarget::Document(request.clone()),
        OperationControl::new(),
    ));
    if cfg!(feature = "parity-svg") {
        let RenderOutput::Document(Some(document)) = document.unwrap() else {
            panic!("expected a rendered document");
        };
        assert_eq!(
            document.evidence().required_capabilities(),
            [RenderCapability::LayoutShoal]
        );
    } else {
        assert!(matches!(
            document,
            Err(RenderError::Svg(Error::MissingCapability {
                capability: RenderCapability::ParitySvg,
                ..
            }))
        ));
    }
    let output = renderer.render_svg(FLOWCHART).unwrap();
    assert_eq!(
        output.evidence().required_capabilities(),
        plan.required_capabilities()
    );
    assert_eq!(output.svg(), renderer.render_svg(&explicit).unwrap().svg());
    assert_eq!(
        renderer
            .render_prepared_svg_data(&prepared, request, OperationControl::new())
            .unwrap(),
        output.svg()
    );
    assert_eq!(
        renderer.render_draw_list(FLOWCHART).unwrap(),
        renderer.render_draw_list(&explicit).unwrap()
    );
    let draw_list = renderer.render_draw_list_json(FLOWCHART).unwrap();
    assert_eq!(
        draw_list,
        renderer.render_draw_list_json(&explicit).unwrap()
    );
    assert_eq!(
        draw_list,
        renderer
            .render_prepared_draw_list_json(
                &prepared,
                DrawListRequest::default(),
                OperationControl::new(),
            )
            .unwrap()
    );
}

#[test]
fn layout_only_targets_ignore_svg_profile_and_mindmap_defaults_to_tidy_tree() {
    let renderer = Renderer::new();
    let compact = SvgRequest::default().with_output_profile(SvgOutputProfile::NativeCompact);
    let auto = SvgRequest::default().with_auto_output_profile();
    let layout = |target| {
        renderer
            .render(RenderRequest::new(MINDMAP, target, OperationControl::new()))
            .unwrap()
    };
    let RenderOutput::SvgPlan(Some(plan)) = layout(RenderTarget::SvgPlan(compact.clone())) else {
        panic!("expected a Mindmap plan");
    };
    assert!(plan.is_ready());
    assert!(plan.required_capabilities().is_empty());
    for request in [compact, auto] {
        let RenderOutput::LayoutJson(Some(snapshot)) =
            layout(RenderTarget::LayoutSnapshot(request))
        else {
            panic!("expected a Mindmap layout snapshot");
        };
        let snapshot = snapshot.layout().as_value();
        assert_eq!(snapshot["meta"]["effective_config"]["layout"], "tidy-tree");
    }
}

#[test]
fn explicit_unavailable_backends_fail_closed() {
    let renderer = Renderer::new();
    for (enabled, source, capability) in [
        (
            cfg!(feature = "layout-elk"),
            "flowchart-elk LR\nA --> B",
            RenderCapability::LayoutElk,
        ),
        (
            cfg!(feature = "layout-elk"),
            "%%{init: {'layout': 'elk'}}%%\nflowchart LR\nA --> B",
            RenderCapability::LayoutElk,
        ),
        (
            cfg!(feature = "layout-elk"),
            "%%{init: {'layout': 'elk.layered'}}%%\nflowchart LR\nA --> B",
            RenderCapability::LayoutElk,
        ),
        (
            cfg!(feature = "layout-elk"),
            "%%{init: {'flowchart': {'layout': 'elk'}}}%%\nflowchart LR\nA --> B",
            RenderCapability::LayoutElk,
        ),
        (
            cfg!(feature = "layout-dagre"),
            "%%{init: {'layout': 'dagre'}}%%\nflowchart LR\nA --> B",
            RenderCapability::LayoutDagre,
        ),
        (
            cfg!(feature = "layout-cytoscape"),
            "%%{init: {'layout': 'cose-bilkent'}}%%\nflowchart LR\nA --> B",
            RenderCapability::LayoutCytoscape,
        ),
    ] {
        if !enabled {
            let error = renderer.render_svg(source).unwrap_err();
            assert!(
                matches!(error, RenderError::Svg(Error::MissingCapability { capability: actual, .. }) if actual == capability),
                "{source}: {error}"
            );
        }
    }
    for (requested, backend, enabled) in [
        ("elk.radial", "elk", false),
        ("tala", "tala", false),
        ("grid", "grid", cfg!(feature = "layout-grid")),
        ("layered", "layered", cfg!(feature = "layout-layered")),
    ] {
        if enabled {
            continue;
        }
        let source = format!("%%{{init: {{'layout': '{requested}'}}}}%%\nflowchart LR\nA --> B");
        let error = renderer.render_svg(&source).unwrap_err();
        assert!(
            matches!(error, RenderError::Svg(Error::UnsupportedLayoutBackend { backend: actual, .. }) if actual == backend),
            "{source}: {error}"
        );
    }
    let error = renderer
        .render(RenderRequest::edge_geometry_json(
            "%%{init: {'layout': 'tala'}}%%\npie\n  \"Open\" : 2",
            OperationControl::new(),
            SvgRequest::default(),
        ))
        .unwrap_err();
    assert!(matches!(
        error,
        RenderError::Svg(Error::UnsupportedLayoutBackend {
            backend: "tala",
            ..
        })
    ));
}

#[test]
fn shoal_preference_can_be_disabled_and_fast_uses_auto() {
    let renderer = Renderer::new();
    let legacy = Renderer::builder()
        .with_prefer_shoal_layout(false)
        .build()
        .unwrap();
    let parity = Renderer::parity_v12();
    for request in [
        legacy.default_svg_request(),
        parity.default_svg_request(),
        SvgRequest::default()
            .with_prefer_shoal_layout(false)
            .with_environment(Default::default()),
    ] {
        let RenderOutput::SvgPlan(Some(plan)) = renderer
            .render(RenderRequest::svg_plan(
                FLOWCHART,
                OperationControl::new(),
                request,
            ))
            .unwrap()
        else {
            panic!("expected a legacy layout plan");
        };
        let fallback =
            if merman_render::layout_elk_available() || !merman_render::layout_dagre_available() {
                RenderCapability::LayoutElk
            } else {
                RenderCapability::LayoutDagre
            };
        assert_eq!(plan.required_capabilities(), [fallback]);
    }
    assert_eq!(
        renderer.render_svg(FLOWCHART).unwrap().output_profile(),
        SvgOutputProfile::NativeCompact
    );
    let fast = Renderer::fast();
    assert_eq!(
        fast.render_svg(FLOWCHART).unwrap().output_profile(),
        SvgOutputProfile::NativeCompact
    );
    assert_eq!(
        fast.render_svg("sankey-beta\nSource,Target,5")
            .unwrap()
            .output_profile(),
        SvgOutputProfile::NativeCompact
    );
    assert_eq!(
        fast.render_svg(
            "---\nconfig:\n  sankey:\n    linkColor: source\n---\nsankey-beta\nSource,Target,5"
        )
        .unwrap()
        .output_profile(),
        SvgOutputProfile::NativeCompact
    );
    let gradient =
        "---\nconfig:\n  sankey:\n    linkColor: gradient\n---\nsankey-beta\nSource,Target,5";
    assert_parity_result(fast.render_svg(gradient));
    assert!(matches!(
        renderer.render_svg_with(
            gradient,
            SvgRequest::default().with_output_profile(SvgOutputProfile::NativeCompact),
            OperationControl::new(),
        ),
        Err(RenderError::Svg(Error::UnsupportedSvgOutputProfile { .. }))
    ));
    let request = SvgRequest::default()
        .with_auto_output_profile()
        .with_environment(Default::default());
    assert_eq!(
        renderer
            .render_svg_with(FLOWCHART, request.clone(), OperationControl::new())
            .unwrap()
            .output_profile(),
        SvgOutputProfile::NativeCompact
    );
    let request = request.with_output_profile(SvgOutputProfile::MermaidV12Parity);
    assert_parity_result(renderer.render_svg_with(FLOWCHART, request, OperationControl::new()));
    assert_parity_result(parity.render_svg("sequenceDiagram\nA->>B: hello"));
}

fn assert_parity_result(result: Result<merman::SvgOutput, RenderError>) {
    if cfg!(feature = "parity-svg") {
        assert_eq!(
            result.unwrap().output_profile(),
            SvgOutputProfile::MermaidV12Parity
        );
    } else {
        assert!(matches!(
            result,
            Err(RenderError::Svg(Error::MissingCapability {
                capability: RenderCapability::ParitySvg,
                ..
            }))
        ));
    }
}

#[cfg(all(feature = "png", not(feature = "parity-svg")))]
#[test]
fn sealed_export_requires_parity() {
    let gradient =
        "---\nconfig:\n  sankey:\n    linkColor: gradient\n---\nsankey-beta\nSource,Target,5";
    assert!(matches!(
        Renderer::new().render_png(gradient),
        Err(RenderError::Svg(Error::MissingCapability {
            capability: RenderCapability::ParitySvg,
            ..
        }))
    ));
}

#[test]
fn policy_denies_late_auto_fallback_and_rough_looks() {
    let policy = merman::svg::RenderCapabilityPolicy::unrestricted()
        .with_denied(RenderCapability::ParitySvg)
        .with_denied(RenderCapability::RoughSvg);
    let request = SvgRequest::default()
        .with_auto_output_profile()
        .with_environment(merman::SvgEnvironment::deterministic().with_capability_policy(policy));
    let render = |source: &str| {
        Renderer::new().render_svg_with(source, request.clone(), OperationControl::new())
    };
    assert_eq!(
        render(FLOWCHART).unwrap().output_profile(),
        SvgOutputProfile::NativeCompact
    );
    let gradient =
        "---\nconfig:\n  sankey:\n    linkColor: gradient\n---\nsankey-beta\nSource,Target,5";
    assert!(matches!(
        render(gradient),
        Err(RenderError::Svg(Error::MissingCapability {
            capability: RenderCapability::ParitySvg,
            ..
        }))
    ));
    for look in ["handDrawn", " handDrawn ", "sketch", " sketch "] {
        let source = FLOWCHART.replace("look: classic", &format!("look: {look:?}"));
        assert!(
            matches!(
                render(&source),
                Err(RenderError::Svg(Error::MissingCapability {
                    capability: RenderCapability::RoughSvg,
                    ..
                }))
            ),
            "{look:?}"
        );
    }
}

#[test]
fn hand_drawn_requires_rough_svg() {
    let source = FLOWCHART.replace("look: classic", "look: handDrawn");
    let result = Renderer::new().render_svg(&source);
    if cfg!(feature = "rough-svg") && cfg!(feature = "parity-svg") {
        assert!(result.unwrap().svg().contains("<path"));
    } else if !cfg!(feature = "rough-svg") {
        assert!(matches!(
            result,
            Err(RenderError::Svg(Error::MissingCapability {
                capability: RenderCapability::RoughSvg,
                ..
            }))
        ));
    }
}

#[test]
fn native_compact_remains_well_formed_with_readable_and_resvg_safe() {
    for pipeline in [SvgPipeline::readable(), SvgPipeline::resvg_safe()] {
        let request = SvgRequest::default()
            .with_output_profile(SvgOutputProfile::NativeCompact)
            .with_pipeline(
                pipeline.with_native_math_fallback(NativeMathFallbackPolicy::FallbackToSourceText),
            );
        let output = Renderer::new()
            .render_svg_with(FLOWCHART, request, OperationControl::new())
            .unwrap();
        assert_eq!(output.output_profile(), SvgOutputProfile::NativeCompact);
        let svg = roxmltree::Document::parse(output.svg()).unwrap();
        assert!(
            svg.root_element()
                .has_tag_name(("http://www.w3.org/2000/svg", "svg"))
        );
        assert!(
            !svg.descendants()
                .any(|node| node.has_tag_name("foreignObject"))
        );
    }
}

#[test]
fn json_and_yaml_family_semantics_and_compat_policy() {
    let renderer = Renderer::new();
    for (header, body) in [
        ("json", "{\"name\": \"merman\", \"accent\": \"#2563eb\"}"),
        (
            "json-beta",
            "{\"name\": \"merman\", \"accent\": \"#2563eb\"}",
        ),
        ("yaml", "name: merman\naccent: \"#2563eb\""),
        ("yaml-beta", "name: merman\naccent: \"#2563eb\""),
    ] {
        let source = format!("{header}\n{body}\n");
        let svg = renderer
            .render_svg(&source)
            .unwrap_or_else(|err| panic!("{header}: {err}"));
        assert_eq!(svg.evidence().family_id().as_str(), "json");
        assert!(svg.svg().contains("merman"), "{header}");
        assert!(svg.svg().contains("#2563eb"), "{header}");

        let compact = renderer
            .render_svg_with(
                &source,
                SvgRequest::default().with_output_profile(SvgOutputProfile::NativeCompact),
                OperationControl::new(),
            )
            .unwrap_or_else(|err| panic!("{header} compact: {err}"));
        assert_eq!(compact.output_profile(), SvgOutputProfile::NativeCompact);
        assert!(compact.svg().contains("merman"), "{header} compact");

        // Mermaid12 compatibility policy must NOT detect the new v13 json/yaml family.
        let v12_err = Renderer::parity_v12().render_svg(&source).unwrap_err();
        assert!(
            matches!(v12_err, RenderError::NoDiagram),
            "{header} under Mermaid12 should return NoDiagram, got {v12_err}"
        );
    }

    // Raw-body fidelity: comments, directive-like strings, HTML tags, entities, duplicate keys.
    let raw_json = "json\n{\n  \"comment\": \"A %% B\",\n  \"fake_dir\": \"%%{init: {'theme': 'dark'}}%%\",\n  \"html\": \"<div id=1>\",\n  \"entity\": \"#35;\",\n  \"num\": 1.0,\n  \"num\": 1e3\n}\n";
    let raw_svg = renderer.render_svg(raw_json).unwrap();
    assert!(raw_svg.svg().contains("A %% B"), "{}", raw_svg.svg());
    assert!(
        raw_svg.svg().contains("%%{init:"),
        "fake directive must stay literal: {}",
        raw_svg.svg()
    );
    assert!(
        roxmltree::Document::parse(raw_svg.svg())
            .unwrap()
            .descendants()
            .any(|node| node.is_text() && node.text() == Some("<div id=1>")),
        "HTML must remain escaped literal: {}",
        raw_svg.svg()
    );
    assert!(
        raw_svg.svg().contains("#35;"),
        "entity text must not decode: {}",
        raw_svg.svg()
    );
    assert!(raw_svg.svg().contains("1.0"), "{}", raw_svg.svg());
    assert!(raw_svg.svg().contains("1e3"), "{}", raw_svg.svg());

    // YAML literal block with %% and key named `style:` (not a style statement).
    let raw_yaml = "yaml\nnote: |\n  keep %% literal\nstyle: modern\n";
    let yaml_svg = renderer.render_svg(raw_yaml).unwrap();
    assert!(
        yaml_svg.svg().contains("keep %% literal"),
        "{}",
        yaml_svg.svg()
    );
    assert!(yaml_svg.svg().contains("modern"), "{}", yaml_svg.svg());

    // YAML anchors/aliases must be rejected by default.
    let anchor_yaml = "yaml\nbase: &b\n  k: 1\nref: *b\n";
    assert!(
        renderer.render_svg(anchor_yaml).is_err(),
        "YAML anchors must be rejected"
    );

    // collapseDepth & @{ view: expanded } override.
    let folded_src = "---\nconfig:\n  json:\n    collapseDepth: 1\n---\njson\nopen@{ view: expanded }\n{\"closed\": {\"secret\": 1}, \"open\": {\"visible\": 2}}\n";
    let folded_svg = renderer.render_svg(folded_src).unwrap();
    assert!(!folded_svg.svg().contains("secret"), "{}", folded_svg.svg());
    assert!(folded_svg.svg().contains("visible"), "{}", folded_svg.svg());

    #[cfg(feature = "ascii")]
    {
        let ascii = renderer
            .render_ascii("json\n{\"name\": \"merman\", \"n\": 1.0}\n")
            .unwrap();
        assert!(ascii.as_text().contains("merman"), "{}", ascii.as_text());
        assert!(ascii.as_text().contains("1.0"), "{}", ascii.as_text());
    }

    // Security P0-1: placeholder-decoded url(...) and var(...) in style/classDef must be stripped.
    let sneaky = "json\nstyle box fill:url\u{fb02}\u{00b0}\u{00b0}40\u{00b6}\u{00df}https://evil.test/x\u{fb02}\u{00b0}\u{00b0}41\u{00b6}\u{00df}\nstyle box2 stroke:var(--x)\n{\"box\": {\"a\": 1}, \"box2\": {\"b\": 2}}\n";
    let sneaky_svg = renderer.render_svg(sneaky).unwrap();
    assert!(!sneaky_svg.svg().contains("url("), "{}", sneaky_svg.svg());
    assert!(
        !sneaky_svg.svg().contains("evil.test"),
        "{}",
        sneaky_svg.svg()
    );
    assert!(!sneaky_svg.svg().contains("var("), "{}", sneaky_svg.svg());

    // Security P1-8: raw XML text must not decode Mermaid placeholder markers or HTML entities.
    let raw_entity =
        "json\n{\"e\": \"&lt;raw&gt; #65; \u{fb02}\u{00b0}\u{00b0}40\u{00b6}\u{00df}\"}\n";
    let raw_entity_svg = renderer.render_svg(raw_entity).unwrap();
    assert!(
        raw_entity_svg.svg().contains("&amp;lt;raw&amp;gt;"),
        "{}",
        raw_entity_svg.svg()
    );
    assert!(
        raw_entity_svg.svg().contains("#65;"),
        "{}",
        raw_entity_svg.svg()
    );

    // P1-4: multiline %%{init:...}%% directive before json preserves raw body quotes/HTML.
    let multiline_dir =
        "%%{init: {\n  \"theme\": \"default\"\n}}%%\njson\n{\"html\": \"<a href=\\\"x\\\">\"}\n";
    let ml_svg = renderer.render_svg(multiline_dir).unwrap();
    assert!(
        roxmltree::Document::parse(ml_svg.svg())
            .unwrap()
            .descendants()
            .any(|node| node.is_text() && node.text() == Some(r#"<a href="x">"#)),
        "{}",
        ml_svg.svg()
    );

    // P1-5: YAML key with whitespace before colon is a YAML mapping key, not a preamble statement.
    let yaml_ws_colon = "yaml\nstyle : bold\ndirection : north\n";
    let ywc_svg = renderer.render_svg(yaml_ws_colon).unwrap();
    assert!(ywc_svg.svg().contains("bold"), "{}", ywc_svg.svg());
    assert!(ywc_svg.svg().contains("north"), "{}", ywc_svg.svg());

    // P1-9: scalar row styling, uppercase CSS property, and rgb(...) with commas.
    let row_styled =
        "json\nstyle name FILL:rgb(219, 234, 254),color:#1d4ed8\n{\"name\": \"merman\"}\n";
    let rs_svg = renderer.render_svg(row_styled).unwrap();
    assert!(
        rs_svg.svg().contains(r##"fill="#DBEAFE""##),
        "{}",
        rs_svg.svg()
    );
    assert!(
        rs_svg.svg().contains(r##"fill="#1D4ED8""##),
        "{}",
        rs_svg.svg()
    );
}

#[test]
fn kanban_and_sequence_inline_yaml_respect_compatibility_anchor_policy() {
    let kanban = "kanban\n  col[Todo]\n    c1[Task]@{ assigned: &a \"Alice\", ticket: *a }\n";
    let sequence =
        "sequenceDiagram\n  participant A@{ type: &t \"actor\", alias: *t }\n  A->>A: hi\n";

    let v13 = merman::SemanticParser::new();
    let v12 = merman::SemanticParser::new()
        .with_compatibility_policy(merman::CompatibilityPolicy::Mermaid12);

    assert!(
        v13.parse_diagram_sync(kanban).is_err(),
        "kanban YAML anchor must be rejected under Mermaid13"
    );
    assert!(
        v13.parse_diagram_sync(sequence).is_err(),
        "sequence YAML anchor must be rejected under Mermaid13"
    );
    assert!(
        v12.parse_diagram_sync(kanban).is_ok(),
        "kanban YAML anchor must remain accepted under Mermaid12: {:?}",
        v12.parse_diagram_sync(kanban).err()
    );
    assert!(
        v12.parse_diagram_sync(sequence).is_ok(),
        "sequence YAML anchor must remain accepted under Mermaid12: {:?}",
        v12.parse_diagram_sync(sequence).err()
    );
}

#[test]
fn class_native_compact_emits_crisp_box_and_divider_paths() {
    let source = "---\nconfig:\n  look: classic\n  layout: shoal\n---\nclassDiagram\n  class Animal {\n    +int age\n    +isMammal() bool\n  }\n  Animal <|-- Duck\n";
    let renderer = Renderer::new();
    let request = SvgRequest::default().with_output_profile(SvgOutputProfile::NativeCompact);
    let rendered = renderer
        .render_svg_with(source, request, OperationControl::new())
        .unwrap();
    let svg = rendered.svg();
    let (_, after_nodes) = svg
        .split_once(r#"data-scene-role="node""#)
        .expect("expected class node group");
    let mut found_path = false;
    for part in after_nodes.split(" d=\"").skip(1) {
        let d = part.split('"').next().unwrap_or("");
        found_path = true;
        assert!(
            !d.contains('C') && !d.contains('c'),
            "class node borders and dividers in NativeCompact must not emit collinear roughr cubic Beziers: {d}"
        );
    }
    assert!(
        found_path,
        "expected class node border/divider paths: {after_nodes}"
    );
}

#[test]
fn c4_beta_detects_parses_and_renders_under_mermaid_13_only() {
    let context = r#"c4-beta
title Banking Context
direction LR
legend off
person user "Customer" "Uses banking"
softwareSystem bank "Banking \"Core\"" "Holds accounts" :::external
user --> bank : "Calls" "HTTPS"
style bank fill:#1f2937,stroke:#111827,color:#ffffff
"#;
    let container = r#"c4-beta container
person user "Customer"
softwareSystem shop "Storefront" {
  container web "Web App" "Serves UI" "Rust"
  container db "Database" "Stores orders" "PostgreSQL" :::database
}
group empty_group "Reserved" {}
user --> web : "Browses" "HTTPS"
web <--> db : "Reads & writes" "SQL"
db <-- web : "Back"
"#;

    let v12 = merman::SemanticParser::new()
        .with_compatibility_policy(merman::CompatibilityPolicy::Mermaid12);
    assert!(
        v12.parse_diagram_sync(context).is_err(),
        "c4-beta must not be detected under Mermaid12"
    );

    let v13 = merman::SemanticParser::new();
    let parsed_ctx = v13.parse_diagram_sync(context).unwrap();
    assert_eq!(parsed_ctx.metadata.diagram_type, "c4");
    let parsed_ctr = v13.parse_diagram_sync(container).unwrap();
    let merman_model::semantic::SemanticDiagramModel::C4(model) = parsed_ctr.model else {
        panic!("expected C4 model");
    };
    let web = model.shapes.iter().find(|s| s.alias == "web").unwrap();
    assert_eq!(web.techn.as_ref().unwrap().as_str(), "Rust");
    assert_eq!(web.descr.as_ref().unwrap().as_str(), "Serves UI");
    assert_eq!(web.parent_boundary, "shop");
    let db = model.shapes.iter().find(|s| s.alias == "db").unwrap();
    assert_eq!(db.type_c4_shape.as_str(), "container_db");

    let renderer = Renderer::new();
    for src in [context, container] {
        let parity = renderer.render_svg(src).unwrap();
        assert!(parity.svg().contains("<svg"));
        // Both classic (non-Shoal) and default Shoal C4 must succeed in NativeCompact and Auto.
        for prefer_shoal in [false, true] {
            let compact = renderer
                .render_svg_with(
                    src,
                    SvgRequest::default()
                        .with_prefer_shoal_layout(prefer_shoal)
                        .with_output_profile(SvgOutputProfile::NativeCompact),
                    OperationControl::new(),
                )
                .unwrap_or_else(|err| {
                    panic!("c4-beta compact (shoal={prefer_shoal}) failed: {err}")
                });
            assert!(compact.svg().contains("<svg"));
        }
    }

    // Duplicate IDs and unknown relation endpoints must fail cleanly.
    let dup = "c4-beta\nperson a \"A\"\nperson a \"A2\"\n";
    assert!(v13.parse_diagram_sync(dup).is_err());
    let missing = "c4-beta\nperson a \"A\"\na --> ghost : \"Uses\"\n";
    assert!(v13.parse_diagram_sync(missing).is_err());

    // Multibyte UTF-8 style values must not panic on char-boundary slicing (upstream drops them).
    let utf8_style = "c4-beta\nperson a \"A\"\nstyle a fill:中文\n";
    let parsed_utf8 = v13.parse_diagram_sync(utf8_style).unwrap();
    let merman_model::semantic::SemanticDiagramModel::C4(utf8_model) = parsed_utf8.model else {
        panic!("expected C4 model");
    };
    assert!(utf8_model.shapes[0].bg_color.is_none());

    // Unclosed error blocks must stay bounded without O(N^2) scanning or attaching inner elements.
    let mut deep_err = String::from("c4-beta\n");
    for _ in 0..300 {
        deep_err.push_str("unknown_kind {\n");
    }
    deep_err.push_str("person inner \"Inner\"\n");
    for _ in 0..300 {
        deep_err.push_str("}\n");
    }
    assert!(v13.parse_diagram_sync(&deep_err).is_err());

    // Single `%` must not act as a `title` keyword boundary.
    let bad_title = "c4-beta\ntitle%not_a_comment\n";
    assert!(v13.parse_diagram_sync(bad_title).is_err());
}

#[test]
fn eventmodeling_defaults_to_native_and_supports_explicit_shoal_routing() {
    let renderer = Renderer::new();
    let native_src = "\
eventmodeling
tf 01 ui ScreenA
tf 02 ui Blocker
tf 03 ui ScreenB ->> 01
tf 04 cmd DoThing ->> 03
tf 05 evt Done ->> 04
";
    let shoal_src = format!("---\nconfig:\n  layout: shoal\n---\n{native_src}");

    let RenderOutput::SvgPlan(Some(native_plan)) = renderer
        .render(RenderRequest::new(
            native_src,
            RenderTarget::SvgPlan(SvgRequest::default()),
            OperationControl::new(),
        ))
        .unwrap()
    else {
        panic!("expected native eventmodeling plan");
    };
    assert!(native_plan.required_capabilities().is_empty());

    let RenderOutput::SvgPlan(Some(shoal_plan)) = renderer
        .render(RenderRequest::new(
            &shoal_src,
            RenderTarget::SvgPlan(SvgRequest::default()),
            OperationControl::new(),
        ))
        .unwrap()
    else {
        panic!("expected shoal eventmodeling plan");
    };
    assert_eq!(
        shoal_plan.required_capabilities(),
        [RenderCapability::LayoutShoal]
    );

    let native_svg = renderer.render_svg(native_src).unwrap();
    let shoal_svg = renderer.render_svg(&shoal_src).unwrap();
    assert_ne!(native_svg.svg(), shoal_svg.svg());

    let shoal_compact = renderer
        .render_svg_with(
            &shoal_src,
            SvgRequest::default().with_output_profile(SvgOutputProfile::NativeCompact),
            OperationControl::new(),
        )
        .unwrap();
    assert_eq!(
        shoal_compact.output_profile(),
        SvgOutputProfile::NativeCompact
    );
    assert!(shoal_compact.svg().contains("<svg"));

    let RenderOutput::LayoutJson(Some(native_json)) = renderer
        .render(RenderRequest::new(
            native_src,
            RenderTarget::LayoutJson(SvgRequest::default()),
            OperationControl::new(),
        ))
        .unwrap()
    else {
        panic!("expected native layout json");
    };
    let native_rels =
        native_json.layout().as_value()["layout"]["EventModelingDiagram"]["relations"]
            .as_array()
            .expect("relations array");
    assert!(native_rels.iter().all(|rel| rel.get("points").is_none()));

    let RenderOutput::LayoutJson(Some(shoal_json)) = renderer
        .render(RenderRequest::new(
            &shoal_src,
            RenderTarget::LayoutJson(SvgRequest::default()),
            OperationControl::new(),
        ))
        .unwrap()
    else {
        panic!("expected shoal layout json");
    };
    let shoal_rels = shoal_json.layout().as_value()["layout"]["EventModelingDiagram"]["relations"]
        .as_array()
        .expect("relations array");
    assert!(shoal_rels.iter().any(|rel| {
        rel.get("points")
            .and_then(|pts| pts.as_array())
            .is_some_and(|pts| pts.len() >= 2)
    }));

    // Blocked same-lane relation (ScreenB -> ScreenA) must arc above Blocker.
    let shoal_boxes = shoal_json.layout().as_value()["layout"]["EventModelingDiagram"]["boxes"]
        .as_array()
        .expect("boxes array");
    let blocker_y = shoal_boxes
        .iter()
        .find(|b| b["frame_name"].as_str() == Some("02"))
        .and_then(|b| b["y"].as_f64())
        .expect("Blocker box y");
    let blocked_pts = shoal_rels
        .iter()
        .find(|r| {
            r["source_frame"].as_str() == Some("01") && r["target_frame"].as_str() == Some("03")
        })
        .and_then(|r| r["points"].as_array())
        .expect("blocked relation points");
    assert!(
        blocked_pts
            .iter()
            .any(|pt| pt[1].as_f64().is_some_and(|y| y < blocker_y)),
        "expected blocked same-lane route above Blocker (y={blocker_y}), got {blocked_pts:?}"
    );

    // Adjacent same-lane boxes short-circuit to a single straight 2-point horizontal segment.
    let adj_src =
        "---\nconfig:\n  layout: shoal\n---\neventmodeling\ntf 01 ui A\ntf 02 ui B ->> 01\n";
    let RenderOutput::LayoutJson(Some(adj_json)) = renderer
        .render(RenderRequest::new(
            adj_src,
            RenderTarget::LayoutJson(SvgRequest::default()),
            OperationControl::new(),
        ))
        .unwrap()
    else {
        panic!("expected adjacent layout json");
    };
    let adj_pts =
        adj_json.layout().as_value()["layout"]["EventModelingDiagram"]["relations"][0]["points"]
            .as_array()
            .expect("adjacent relation points");
    assert_eq!(
        adj_pts.len(),
        2,
        "expected 2-point straight segment: {adj_pts:?}"
    );
    assert_eq!(
        adj_pts[0][1].as_f64(),
        adj_pts[1][1].as_f64(),
        "expected horizontal straight segment: {adj_pts:?}"
    );

    // Multi-edge cross-lane batched routing keeps all polylines finite, orthogonal, and clear of intermediate boxes.
    let cross_src = "\
---
config:
  layout: shoal
---
eventmodeling
tf 01 ui S1
tf 02 ui S2
tf 03 cmd C1 ->> 01
tf 04 cmd C2 ->> 02
tf 05 evt E1 ->> 03
tf 06 evt E2 ->> 04
";
    let RenderOutput::LayoutJson(Some(cross_json)) = renderer
        .render(RenderRequest::new(
            cross_src,
            RenderTarget::LayoutJson(SvgRequest::default()),
            OperationControl::new(),
        ))
        .unwrap()
    else {
        panic!("expected cross-lane layout json");
    };
    let cross_layout = &cross_json.layout().as_value()["layout"]["EventModelingDiagram"];
    let cross_boxes: Vec<(&str, f64, f64, f64, f64)> = cross_layout["boxes"]
        .as_array()
        .expect("cross boxes")
        .iter()
        .map(|b| {
            (
                b["frame_name"].as_str().unwrap(),
                b["x"].as_f64().unwrap(),
                b["y"].as_f64().unwrap(),
                b["width"].as_f64().unwrap(),
                b["height"].as_f64().unwrap(),
            )
        })
        .collect();
    let cross_rels = cross_layout["relations"]
        .as_array()
        .expect("cross relations");
    assert_eq!(cross_rels.len(), 4);
    let eps = 1e-6;
    for rel in cross_rels {
        let src_id = rel["source_frame"].as_str().unwrap();
        let dst_id = rel["target_frame"].as_str().unwrap();
        let pts: Vec<[f64; 2]> = rel["points"]
            .as_array()
            .expect("cross relation points")
            .iter()
            .map(|p| [p[0].as_f64().unwrap(), p[1].as_f64().unwrap()])
            .collect();
        assert!(pts.len() >= 2, "{src_id}->{dst_id}: {pts:?}");
        for p in &pts {
            assert!(
                p[0].is_finite() && p[1].is_finite(),
                "{src_id}->{dst_id}: {pts:?}"
            );
        }
        for seg in pts.windows(2) {
            let (ax, ay) = (seg[0][0], seg[0][1]);
            let (bx, by) = (seg[1][0], seg[1][1]);
            let horiz = (ay - by).abs() <= eps;
            let vert = (ax - bx).abs() <= eps;
            assert!(
                horiz || vert,
                "non-orthogonal segment {seg:?} in {src_id}->{dst_id}"
            );
            for &(name, rx, ry, rw, rh) in &cross_boxes {
                if name == src_id || name == dst_id {
                    continue;
                }
                let hits_interior = if horiz {
                    ay > ry + eps
                        && ay < ry + rh - eps
                        && ax.max(bx) > rx + eps
                        && ax.min(bx) < rx + rw - eps
                } else {
                    ax > rx + eps
                        && ax < rx + rw - eps
                        && ay.max(by) > ry + eps
                        && ay.min(by) < ry + rh - eps
                };
                assert!(
                    !hits_interior,
                    "segment {seg:?} of {src_id}->{dst_id} pierced intermediate box {name}"
                );
            }
        }
    }
}

#[test]
fn mindmap_supports_explicit_shoal_without_changing_default() {
    let renderer = Renderer::new();
    let shoal_src = format!("---\nconfig:\n  layout: shoal\n---\n{MINDMAP}\n");

    let RenderOutput::SvgPlan(Some(plan)) = renderer
        .render(RenderRequest::new(
            &shoal_src,
            RenderTarget::SvgPlan(SvgRequest::default()),
            OperationControl::new(),
        ))
        .unwrap()
    else {
        panic!("expected shoal mindmap plan");
    };
    assert_eq!(
        plan.required_capabilities(),
        [RenderCapability::LayoutShoal]
    );

    let tidy_svg = renderer.render_svg(MINDMAP).unwrap();
    let shoal_svg = renderer.render_svg(&shoal_src).unwrap();
    assert!(shoal_svg.svg().contains("<svg"));
    assert_ne!(tidy_svg.svg(), shoal_svg.svg());

    let shoal_compact = renderer
        .render_svg_with(
            &shoal_src,
            SvgRequest::default().with_output_profile(SvgOutputProfile::NativeCompact),
            OperationControl::new(),
        )
        .unwrap();
    assert_eq!(
        shoal_compact.output_profile(),
        SvgOutputProfile::NativeCompact
    );
    assert!(shoal_compact.svg().contains("Research"));
}

#[test]
fn mindmap_shoal_fit_width_honors_string_padding_and_locked_direction() {
    let renderer = Renderer::new();
    let body = "\
mindmap
  root((Pipeline))
    Ingest
      Validate
        Normalize
          Transform
            Publish
              Archive
";
    let unlocked_str_pad =
        format!("---\nconfig:\n  layout: shoal\n  mindmap:\n    padding: \"24\"\n---\n{body}");
    let unlocked_base_pad =
        format!("---\nconfig:\n  layout: shoal\n  mindmap:\n    padding: \"10\"\n---\n{body}");
    let locked_lr = format!(
        "---\nconfig:\n  layout: shoal\n  mindmap:\n    direction: LR\n    padding: \"24\"\n---\n{body}"
    );

    let fit_req = SvgRequest {
        layout: LayoutOptions::headless_svg_defaults()
            .with_container_size(360.0, 600.0)
            .with_adaptation(LayoutAdaptation::FitWidth),
        ..Default::default()
    };

    let unlocked_out = renderer
        .render_svg_with(&unlocked_str_pad, fit_req.clone(), OperationControl::new())
        .unwrap();
    let locked_out = renderer
        .render_svg_with(&locked_lr, fit_req, OperationControl::new())
        .unwrap();

    for (label, out) in [("unlocked", &unlocked_out), ("locked", &locked_out)] {
        let obs = out
            .layout_adaptation()
            .unwrap_or_else(|| panic!("{label}: missing LayoutAdaptationObservation"));
        assert_eq!(obs.mode(), LayoutAdaptation::FitWidth, "{label}");
        assert_eq!(obs.requested_width(), 360.0, "{label}");
        assert!(
            obs.actual_width().is_finite() && obs.actual_width() > 0.0,
            "{label}"
        );
    }

    let wide_req = SvgRequest {
        layout: LayoutOptions::headless_svg_defaults()
            .with_container_size(2000.0, 1200.0)
            .with_adaptation(LayoutAdaptation::FitWidth),
        ..Default::default()
    };
    let wide_24 = renderer
        .render_svg_with(&unlocked_str_pad, wide_req.clone(), OperationControl::new())
        .unwrap();
    let wide_10 = renderer
        .render_svg_with(
            &unlocked_base_pad,
            wide_req.clone(),
            OperationControl::new(),
        )
        .unwrap();
    let width = |source: &str| {
        renderer
            .render_svg_with(source, wide_req.clone(), OperationControl::new())
            .unwrap()
            .layout_adaptation()
            .unwrap()
            .actual_width()
    };
    for (quoted, numeric, output) in [
        (&unlocked_str_pad, "24", &wide_24),
        (&unlocked_base_pad, "10", &wide_10),
    ] {
        assert_eq!(
            output.layout_adaptation().unwrap().actual_width(),
            width(&quoted.replace(&format!("\"{numeric}\""), numeric))
        );
    }
    let node_padding_delta = (2.0 + 6.0 * 4.0) * (24.0 - 10.0);
    let delta_w = wide_24.layout_adaptation().unwrap().actual_width()
        - wide_10.layout_adaptation().unwrap().actual_width()
        - node_padding_delta;
    assert!(
        (delta_w - 28.0).abs() < 1e-3,
        "stringified padding: \"24\" should add 28px horizontal viewport padding over \"10\", got delta={delta_w}"
    );

    let viewbox_size = |svg: &str| -> (f64, f64) {
        let doc = roxmltree::Document::parse(svg).unwrap();
        let vb = doc.root_element().attribute("viewBox").expect("viewBox");
        let parts: Vec<f64> = vb
            .split_whitespace()
            .map(|n| n.parse::<f64>().unwrap())
            .collect();
        (parts[2], parts[3])
    };
    let (unlocked_w, unlocked_h) = viewbox_size(unlocked_out.svg());
    let (locked_w, locked_h) = viewbox_size(locked_out.svg());
    assert!(
        locked_w > unlocked_w && locked_h < unlocked_h,
        "locked LR below 640px must stay wider/flatter than turned unlocked layout: locked=({locked_w}, {locked_h}) unlocked=({unlocked_w}, {unlocked_h})"
    );
}

#[test]
fn default_shoal_renders_state_choice_fork_join_declared_after_transition() {
    let source = "\
stateDiagram-v2
[*] --> Triage
state Triage <<choice>>
Triage --> Split
state Split <<fork>>
Split --> Left
Split --> Right
Left --> Merge
Right --> Merge
state Merge <<join>>
Merge --> [*]
";
    let explicit_shoal = format!("---\nconfig:\n  layout: shoal\n---\n{source}");
    let default_renderer = Renderer::new();
    let default_svg = default_renderer.render_svg(source).unwrap();
    let explicit_svg = default_renderer.render_svg(&explicit_shoal).unwrap();
    assert_eq!(
        default_svg.svg(),
        explicit_svg.svg(),
        "default post-parse Shoal projection must match explicit layout: shoal for choice/fork/join"
    );
    // In Compact SVG, pseudostates render their diamond/bar geometry with no Triage/Split/Merge text labels.
    for id in ["Triage", "Split", "Merge"] {
        assert!(
            !default_svg.svg().contains(&format!(">{id}<")),
            "default Shoal must render {id} as a pseudostate, not a labelled rect: {}",
            default_svg.svg()
        );
    }

    // Legacy non-Shoal layouts must retain transition placeholders untouched when Shoal is disabled.
    #[cfg(feature = "layout-elk")]
    {
        let legacy_renderer = Renderer::builder()
            .with_prefer_shoal_layout(false)
            .build()
            .unwrap();
        let legacy_svg = legacy_renderer.render_svg(source).unwrap();
        for id in ["Triage", "Split", "Merge"] {
            assert!(
                legacy_svg.svg().contains(&format!(">{id}<")),
                "legacy ELK layout should retain transition placeholder state {id}"
            );
        }
    }
    #[cfg(feature = "layout-dagre")]
    {
        let dagre_source = format!("---\nconfig:\n  layout: dagre\n---\n{source}");
        let dagre_svg = default_renderer.render_svg(&dagre_source).unwrap();
        for id in ["Triage", "Split", "Merge"] {
            assert!(
                dagre_svg.svg().contains(&format!(">{id}<")),
                "legacy Dagre layout should retain transition placeholder state {id}"
            );
        }
    }

    // Also verify composite nested states and retained PreparedSource reuse across Shoal vs ELK.
    let nested = "\
stateDiagram-v2
state Root {
  [*] --> Triage
  state Triage <<choice>>
  Triage --> Split
  state Split <<fork>>
  Split --> Done
  Done --> Merge
  state Merge <<join>>
  Merge --> [*]
}
";
    let explicit_nested = format!("---\nconfig:\n  layout: shoal\n---\n{nested}");
    let prepared = default_renderer
        .prepare_source(PrepareSourceRequest::new(nested, OperationControl::new()))
        .unwrap()
        .unwrap();
    let rendered_from_prepared = default_renderer
        .render_prepared_svg_data(
            &prepared,
            default_renderer.default_svg_request(),
            OperationControl::new(),
        )
        .unwrap();
    let rendered_explicit_nested = default_renderer.render_svg(&explicit_nested).unwrap();
    assert_eq!(
        rendered_from_prepared.as_str(),
        rendered_explicit_nested.svg(),
        "retained PreparedSource projected to default Shoal must match explicit layout: shoal"
    );
}
