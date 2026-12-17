#![cfg(all(
    feature = "native-compact",
    any(
        feature = "diagram-agentflow",
        feature = "diagram-journey",
        feature = "diagram-c4"
    )
))]

use super::native_compact_contracts as contracts;

fn assert_draw_list_roundtrip(
    renderer: &merman::Renderer,
    source: &str,
    expected_family: &str,
    expected_labels: &[&str],
) {
    let request = renderer.default_svg_request();
    let dl = renderer
        .render_draw_list_with(
            source,
            request.clone().into(),
            merman::OperationControl::new(),
        )
        .expect("DrawList render should succeed");
    assert_eq!(dl.schema_version(), merman::DRAW_LIST_SCHEMA_VERSION);
    assert_eq!(dl.family(), expected_family);
    let json = renderer
        .render_draw_list_json_with(source, request.into(), merman::OperationControl::new())
        .expect("DrawList JSON should serialize");
    let parsed: merman::DrawList =
        serde_json::from_str(&json).expect("DrawList JSON must round-trip cleanly");
    assert_eq!(parsed, dl);
    let draw_texts: Vec<&str> = parsed
        .groups()
        .iter()
        .flat_map(|group| group.items.iter())
        .flat_map(|item| match item {
            merman::draw_list::DrawItem::Text(text) => vec![text.text.as_str()],
            merman::draw_list::DrawItem::TextRuns(runs) => {
                runs.runs.iter().map(|run| run.text.as_str()).collect()
            }
            _ => Vec::new(),
        })
        .collect();
    for label in expected_labels {
        assert!(
            draw_texts.iter().any(|text| text.contains(label)),
            "DrawList text items for `{expected_family}` missing expected label `{label}`; got {draw_texts:?}"
        );
    }
}

#[cfg(all(
    feature = "native-compact",
    feature = "diagram-agentflow",
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal"
    )
))]
mod agentflow_wave3 {
    use super::{assert_draw_list_roundtrip, contracts};
    use merman::{Renderer, SvgEnvironment, SvgRequest};

    #[cfg(feature = "layout-dagre")]
    const AGENTFLOW_DAGRE: &str = "\
---
config:
  layout: dagre
  theme: default
  look: classic
  htmlLabels: false
  agentflow:
    theme: default
    look: classic
  flowchart:
    htmlLabels: false
    curve: linear
---
agentflow-beta LR
    flow Worker[Planner]
        A[Ask]@{shape: input}
        B[Search]@{shape: tool}
        A -->|query| B
    end
    connector C[Reply]
    B -->|answer| C
";

    #[cfg(feature = "layout-shoal")]
    const AGENTFLOW_SHOAL: &str = "\
---
config:
  layout: shoal
  theme: default
  look: classic
  htmlLabels: false
  agentflow:
    theme: default
    look: classic
  flowchart:
    htmlLabels: false
---
agentflow-beta LR
    flow Worker[Planner]
        A[Ask]@{shape: input}
        B[Search]@{shape: tool}
        A -->|query| B
    end
    connector C[Reply]
    B -->|answer| C
";

    const AGENTFLOW_BARE: &str = "\
agentflow-beta LR
    flow Worker[Planner]
        A[Ask]@{shape: input}
        B[Search]@{shape: tool}
        A -->|query| B
    end
    connector C[Reply]
    B -->|answer| C
";

    #[cfg(feature = "layout-dagre")]
    const AGENTFLOW_UNSUPPORTED_EXPLICIT_NEO: &str = "\
---
config:
  layout: dagre
  theme: default
  look: neo
  agentflow:
    theme: default
    look: neo
  htmlLabels: false
  flowchart:
    htmlLabels: false
    curve: linear
---
agentflow-beta LR
    A[Ask] --> B[Reply]
";

    #[cfg(feature = "layout-dagre")]
    const AGENTFLOW_UNSUPPORTED_LOOK: &str = "\
---
config:
  layout: dagre
  theme: default
  look: handDrawn
  agentflow:
    theme: default
    look: handDrawn
  htmlLabels: false
  flowchart:
    htmlLabels: false
    curve: linear
---
agentflow-beta LR
    A[Ask] --> B[Reply]
";

    #[cfg(feature = "layout-dagre")]
    const AGENTFLOW_UNSUPPORTED_HTML: &str = "\
---
config:
  layout: dagre
  theme: default
  look: classic
  agentflow:
    theme: default
    look: classic
  htmlLabels: true
  flowchart:
    htmlLabels: true
    curve: linear
---
agentflow-beta LR
    A[Ask] --> B[Reply]
";

    fn deterministic_request() -> SvgRequest {
        SvgRequest::default().with_environment(SvgEnvironment::deterministic())
    }

    #[test]
    fn agentflow_honors_compact_draw_list_auto_and_document_contracts() {
        let renderer = Renderer::new();
        #[cfg(feature = "layout-dagre")]
        {
            contracts::assert_standalone_compact_and_auto_supported(
                &renderer,
                AGENTFLOW_DAGRE,
                deterministic_request(),
            );
            contracts::assert_rendered_document_rejects_explicit_compact(
                &renderer,
                AGENTFLOW_DAGRE,
                deterministic_request(),
            );
            contracts::assert_auto_preserves_untrusted_css_and_cancellation(
                &renderer,
                AGENTFLOW_DAGRE,
                deterministic_request(),
            );
            assert_draw_list_roundtrip(
                &renderer,
                AGENTFLOW_DAGRE,
                "agentflow",
                &["Planner", "Ask", "Search", "query", "Reply", "answer"],
            );
        }
        #[cfg(feature = "layout-shoal")]
        {
            contracts::assert_standalone_compact_and_auto_supported(
                &renderer,
                AGENTFLOW_SHOAL,
                deterministic_request(),
            );
            contracts::assert_rendered_document_rejects_explicit_compact(
                &renderer,
                AGENTFLOW_SHOAL,
                deterministic_request(),
            );
            assert_draw_list_roundtrip(
                &renderer,
                AGENTFLOW_SHOAL,
                "agentflow",
                &["Planner", "Ask", "Search", "Reply"],
            );
        }
        // Bare `agentflow-beta` in Auto projects classic/SVG-label/curve defaults and hits Compact
        // across Dagre, Shoal, and straight-edge ELK; bent ELK edges still fall back cleanly.
        #[cfg(feature = "layout-dagre")]
        {
            let dagre_renderer = Renderer::builder()
                .with_default_layout(merman::LayoutBackend::Dagre)
                .build()
                .expect("dagre renderer should build");
            let auto_bare_dagre = dagre_renderer
                .render_svg_with(
                    AGENTFLOW_BARE,
                    deterministic_request().with_auto_output_profile(),
                    merman::OperationControl::new(),
                )
                .expect("bare grouped agentflow in Dagre Auto should succeed");
            assert_eq!(
                auto_bare_dagre.output_profile(),
                merman::svg::SvgOutputProfile::NativeCompact
            );
            // Family-scoped `agentflow.look: neo` overrides root `look: classic` and rejects Compact.
            let conflicting_look = "\
---
config:
  layout: dagre
  theme: default
  look: classic
  agentflow:
    theme: default
    look: neo
  htmlLabels: false
  flowchart:
    htmlLabels: false
    curve: linear
---
agentflow-beta LR
    A[Ask] --> B[Reply]
";
            contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
                &renderer,
                conflicting_look,
                deterministic_request(),
            );
            // Edge label ink honors `nodeTextColor` over `textColor`, matching Parity `.label text`.
            let edge_ink_source = "\
---
config:
  layout: dagre
  theme: default
  look: classic
  agentflow:
    theme: default
    look: classic
  htmlLabels: false
  flowchart:
    htmlLabels: false
    curve: linear
  themeVariables:
    textColor: '#ff0000'
    nodeTextColor: '#0000ff'
---
agentflow-beta LR
    A[Ask] -->|result| B[Reply]
";
            let dl = renderer
                .render_draw_list_with(
                    edge_ink_source,
                    deterministic_request().into(),
                    merman::OperationControl::new(),
                )
                .expect("agentflow edge label DrawList should succeed");
            let edge_fill = dl
                .groups()
                .iter()
                .flat_map(|g| g.items.iter())
                .find_map(|item| match item {
                    merman::draw_list::DrawItem::Text(t) if t.text == "result" => {
                        Some(t.style.fill)
                    }
                    merman::draw_list::DrawItem::TextRuns(r)
                        if r.runs.iter().any(|run| run.text == "result") =>
                    {
                        Some(r.style.fill)
                    }
                    _ => None,
                })
                .expect("missing `result` edge label");
            assert_eq!(edge_fill.red, 0.0);
            assert_eq!(edge_fill.green, 0.0);
            assert_eq!(edge_fill.blue, 255.0);
        }
        #[cfg(feature = "layout-shoal")]
        {
            let auto_bare_shoal = Renderer::fast()
                .render_svg_with(
                    AGENTFLOW_BARE,
                    Renderer::fast()
                        .default_svg_request()
                        .with_environment(SvgEnvironment::deterministic()),
                    merman::OperationControl::new(),
                )
                .expect("bare grouped agentflow in Shoal fast Auto should succeed");
            assert_eq!(
                auto_bare_shoal.output_profile(),
                merman::svg::SvgOutputProfile::NativeCompact
            );
        }
        #[cfg(feature = "layout-elk")]
        {
            const AGENTFLOW_ELK_STRAIGHT: &str = "\
---
config:
  layout: elk
  theme: default
  look: classic
  agentflow:
    theme: default
    look: classic
  htmlLabels: false
  flowchart:
    htmlLabels: false
    curve: rounded
  elk:
    lineHops: false
---
agentflow-beta LR
    A[Ask]@{shape: input} -->|query| B[Reply]@{shape: tool}
";
            contracts::assert_standalone_compact_and_auto_supported(
                &renderer,
                AGENTFLOW_ELK_STRAIGHT,
                deterministic_request(),
            );
            contracts::assert_rendered_document_rejects_explicit_compact(
                &renderer,
                AGENTFLOW_ELK_STRAIGHT,
                deterministic_request(),
            );
            assert_draw_list_roundtrip(
                &renderer,
                AGENTFLOW_ELK_STRAIGHT,
                "agentflow",
                &["Ask", "query", "Reply"],
            );
            // Grouped bare agentflow under ELK (bent cross-cluster edge) falls back cleanly in Auto.
            let auto_elk_grouped = Renderer::builder()
                .with_default_layout(merman::LayoutBackend::Elk)
                .build()
                .expect("elk renderer should build")
                .render_svg_with(
                    AGENTFLOW_BARE,
                    deterministic_request().with_auto_output_profile(),
                    merman::OperationControl::new(),
                )
                .expect("bare grouped agentflow in ELK Auto should succeed");
            assert_eq!(
                auto_elk_grouped.output_profile(),
                merman::svg::SvgOutputProfile::MermaidV12Parity
            );
        }
        #[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
        {
            let auto_bare_straight = renderer
                .render_svg_with(
                    "agentflow-beta LR\n  A[Ask]@{shape: input} -->|query| B[Reply]@{shape: tool}\n",
                    deterministic_request().with_auto_output_profile(),
                    merman::OperationControl::new(),
                )
                .expect("bare straight agentflow in default Auto should succeed");
            assert_eq!(
                auto_bare_straight.output_profile(),
                merman::svg::SvgOutputProfile::NativeCompact
            );
        }
        #[cfg(feature = "layout-dagre")]
        for unsupported in [
            AGENTFLOW_UNSUPPORTED_EXPLICIT_NEO,
            AGENTFLOW_UNSUPPORTED_LOOK,
            AGENTFLOW_UNSUPPORTED_HTML,
        ] {
            contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
                &renderer,
                unsupported,
                deterministic_request(),
            );
        }
    }

    #[cfg(all(feature = "layout-dagre", feature = "png", feature = "bundled-fonts"))]
    #[test]
    fn agentflow_png_matches_independent_parity_and_honors_sealed_fallbacks() {
        let renderer = Renderer::new();
        let req = contracts::deterministic_bundled_svg_request();
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            AGENTFLOW_DAGRE,
            req.clone(),
            0.05,
        );
        contracts::png_checks::assert_png_fallbacks(&renderer, AGENTFLOW_DAGRE, req.clone());
        #[cfg(feature = "layout-shoal")]
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            AGENTFLOW_SHOAL,
            req,
            0.05,
        );
    }

    #[cfg(all(feature = "layout-dagre", feature = "pdf", feature = "bundled-fonts"))]
    #[test]
    fn agentflow_pdf_hits_direct_paint_with_valid_page_box() {
        let renderer = Renderer::new();
        contracts::pdf_checks::assert_direct_pdf_and_page_box(
            &renderer,
            AGENTFLOW_DAGRE,
            contracts::deterministic_bundled_svg_request(),
        );
    }
}

#[cfg(all(feature = "native-compact", feature = "diagram-journey"))]
#[cfg(any(
    feature = "parity-svg",
    all(feature = "bundled-fonts", any(feature = "png", feature = "pdf"))
))]
mod journey_wave3 {
    use super::{assert_draw_list_roundtrip, contracts};
    use merman::{Renderer, SvgEnvironment, SvgRequest};

    const JOURNEY_SECTIONS: &str = "\
journey
    title Onboarding Flow
    section Discover
        Read docs: 5: Alice, Bob
        Try CLI: 4: Alice
    section Deploy
        Configure CI: 3: Bob
        Debug proxy: 1: Alice, Carol
        Verify green: 5: Alice, Bob, Carol
";

    const JOURNEY_UNSUPPORTED_LOOK: &str = "\
---
config:
  look: handDrawn
---
journey
    title Hand Drawn
    section Work
        Task: 4: Me
";

    const JOURNEY_UNSUPPORTED_REM_FONT: &str = "\
---
config:
  journey:
    taskFontSize: 1.5rem
---
journey
    title Host Dependent Font
    section Work
        Task: 4: Me
";

    fn deterministic_request() -> SvgRequest {
        SvgRequest::default().with_environment(SvgEnvironment::deterministic())
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn journey_honors_compact_draw_list_auto_and_document_contracts() {
        let renderer = Renderer::new();
        contracts::assert_standalone_compact_and_auto_supported(
            &renderer,
            JOURNEY_SECTIONS,
            deterministic_request(),
        );
        contracts::assert_rendered_document_rejects_explicit_compact(
            &renderer,
            JOURNEY_SECTIONS,
            deterministic_request(),
        );
        contracts::assert_auto_preserves_untrusted_css_and_cancellation(
            &renderer,
            JOURNEY_SECTIONS,
            deterministic_request(),
        );
        assert_draw_list_roundtrip(
            &renderer,
            JOURNEY_SECTIONS,
            "journey",
            &[
                "Onboarding Flow",
                "Discover",
                "Read docs",
                "Deploy",
                "Verify green",
                "Alice",
                "Bob",
                "Carol",
            ],
        );
        for unsupported in [JOURNEY_UNSUPPORTED_LOOK, JOURNEY_UNSUPPORTED_REM_FONT] {
            contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
                &renderer,
                unsupported,
                deterministic_request(),
            );
        }
        // Per-actor tooltip metadata survives in DrawList even when actors share one color.
        let same_color_actors = "\
---
config:
  journey:
    actorColours: ['#336699', '#336699']
---
journey
    section Discover
        Read docs: 5: Alice, Bob
";
        let dl = renderer
            .render_draw_list_with(
                same_color_actors,
                deterministic_request().into(),
                merman::OperationControl::new(),
            )
            .expect("same-color Journey DrawList should succeed");
        let tooltips: Vec<&str> = dl
            .groups()
            .iter()
            .filter_map(|g| g.interaction.as_ref()?.tooltip.as_deref())
            .collect();
        assert_eq!(tooltips, vec!["Alice", "Bob"]);

        // Internal XML 1.0 forbidden chars are stripped and valid tabs normalized to spaces.
        let xml_and_tab = "journey\n    section Work\n        A\u{000b}B\tC: 4: Me\n";
        assert_draw_list_roundtrip(&renderer, xml_and_tab, "journey", &["AB C"]);

        // Overridden root percentage `fontSize` does not veto Compact when `themeVariables.fontSize` wins.
        let overridden_root_font = "\
---
config:
  fontSize: 125%
  themeVariables:
    fontSize: 24px
---
journey
    section Work
        Task: 4: Me
";
        contracts::assert_standalone_compact_and_auto_supported(
            &renderer,
            overridden_root_font,
            deterministic_request(),
        );

        // Flat cards with unequal clamped radii (`rx=3, ry=1`) emit a path rather than shrinking `rx`.
        let flat_card = "\
---
config:
  journey:
    width: 150
    height: 2
---
journey
    section Work
        Flat: 4: Me
";
        let flat_dl = renderer
            .render_draw_list_with(
                flat_card,
                deterministic_request().into(),
                merman::OperationControl::new(),
            )
            .expect("flat Journey card should project cleanly");
        assert!(
            flat_dl
                .groups()
                .iter()
                .find(|g| g.id.as_deref() == Some("task-0"))
                .expect("task-0 group")
                .items
                .iter()
                .any(|item| matches!(item, merman::draw_list::DrawItem::Path(_))),
            "flat Journey card with unequal clamped rx/ry should emit a rounded-rect path"
        );

        // HTML tag spanning `<br>` under `tspan`, unoverridden root `fontSize: 1.5rem`, and
        // slash-percentage alpha `titleColor` reject.
        for extra_unsupported in [
            "---\nconfig:\n  journey:\n    textPlacement: tspan\n---\njourney\n    section Work\n        <img alt=\"a<br>b\">: 4: Me\n",
            "---\nconfig:\n  fontSize: 1.5rem\n---\njourney\n    section Work\n        Task: 4: Me\n",
            "---\nconfig:\n  journey:\n    titleColor: 'rgb(255 0 0 / 50%)'\n---\njourney\n    title Translucent\n    section Work\n        Task: 4: Me\n",
        ] {
            contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
                &renderer,
                extra_unsupported,
                deterministic_request(),
            );
        }
    }

    #[cfg(all(feature = "png", feature = "bundled-fonts"))]
    #[test]
    fn journey_png_matches_independent_parity_and_honors_sealed_fallbacks() {
        let renderer = Renderer::new();
        let req = contracts::deterministic_bundled_svg_request();
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            JOURNEY_SECTIONS,
            req.clone(),
            0.05,
        );
        contracts::png_checks::assert_png_fallbacks(&renderer, JOURNEY_SECTIONS, req);
    }

    #[cfg(all(feature = "pdf", feature = "bundled-fonts"))]
    #[test]
    fn journey_pdf_hits_direct_paint_with_valid_page_box() {
        let renderer = Renderer::new();
        contracts::pdf_checks::assert_direct_pdf_and_page_box(
            &renderer,
            JOURNEY_SECTIONS,
            contracts::deterministic_bundled_svg_request(),
        );
    }
}

#[cfg(all(feature = "native-compact", feature = "diagram-c4"))]
#[cfg(any(
    feature = "parity-svg",
    all(feature = "bundled-fonts", any(feature = "png", feature = "pdf"))
))]
mod c4_wave3 {
    use super::{assert_draw_list_roundtrip, contracts};
    use merman::{Renderer, SvgEnvironment, SvgRequest};

    const C4_CONTEXT: &str = r##"C4Context
    title System Context for Banking
    Person(customer, "Customer", "Personal banking user")
    Enterprise_Boundary(bank, "Bank") {
        System(web, "Internet Banking", "Allows customers to view accounts")
        SystemDb(ledger, "Ledger DB", "Stores balances and transactions")
    }
    System_Ext(mail, "E-mail System", "Internal Microsoft Exchange")
    Rel(customer, web, "Uses", "HTTPS")
    BiRel(web, ledger, "Reads/Writes", "TLS")
    Rel(web, mail, "Sends e-mail", "SMTP")
    UpdateElementStyle(web, $bgColor="#1d4ed8", $borderColor="#1e3a8a", $fontColor="#ffffff")
"##;

    const C4_CONTAINER: &str = r#"C4Container
    title Container Diagram
    Person(user, "Engineer", "Deploys releases")
    Container_Boundary(app, "Release Platform") {
        Container(api, "API Gateway", "Rust", "Handles requests")
        ContainerDb(store, "Metadata Store", "PostgreSQL", "Tracks builds")
        ContainerQueue(bus, "Job Queue", "NATS", "Dispatches workers")
    }
    Rel(user, api, "Triggers", "HTTPS")
    Rel(api, store, "Persists", "SQL")
    Rel(api, bus, "Enqueues", "TCP")
"#;

    const C4_UNSUPPORTED_LOOK: &str = r#"---
config:
  look: handDrawn
---
C4Context
    Person(a, "User")
    System(b, "App")
    Rel(a, b, "Uses")
"#;

    const C4_UNSUPPORTED_LINK: &str = r#"C4Context
    Person(a, "User", $link="https://example.com")
    System(b, "App")
    Rel(a, b, "Uses")
"#;

    const C4_UNSUPPORTED_REM_FONT: &str = r#"---
config:
  fontSize: 1.5rem
---
C4Context
    Person(a, "User")
    System(b, "App")
    Rel(a, b, "Uses")
"#;

    #[cfg(feature = "layout-shoal")]
    const C4_SHOAL: &str = r#"---
config:
  layout: shoal
---
C4Context
    Person(a, "User")
    System(b, "App")
    Rel(a, b, "Uses")
"#;

    fn deterministic_request() -> SvgRequest {
        SvgRequest::default()
            .with_environment(SvgEnvironment::deterministic())
            .with_prefer_shoal_layout(false)
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn c4_honors_compact_draw_list_auto_and_document_contracts() {
        let renderer = Renderer::new();
        for source in [C4_CONTEXT, C4_CONTAINER] {
            contracts::assert_standalone_compact_and_auto_supported(
                &renderer,
                source,
                deterministic_request(),
            );
            contracts::assert_rendered_document_rejects_explicit_compact(
                &renderer,
                source,
                deterministic_request(),
            );
            contracts::assert_auto_preserves_untrusted_css_and_cancellation(
                &renderer,
                source,
                deterministic_request(),
            );
        }
        assert_draw_list_roundtrip(
            &renderer,
            C4_CONTEXT,
            "c4",
            &[
                "System Context for Banking",
                "Customer",
                "Internet Banking",
                "Ledger DB",
                "E-mail System",
                "Uses",
                "HTTPS",
            ],
        );
        assert_draw_list_roundtrip(
            &renderer,
            C4_CONTAINER,
            "c4",
            &[
                "Container Diagram",
                "Engineer",
                "API Gateway",
                "Metadata Store",
                "Job Queue",
                "Release Platform",
            ],
        );
        for unsupported in [
            C4_UNSUPPORTED_LOOK,
            C4_UNSUPPORTED_LINK,
            C4_UNSUPPORTED_REM_FONT,
            "---\nconfig:\n  c4:\n    messageFontSize: 5vw\n---\nC4Context\n    Person(a, \"User\")\n    System(b, \"App\")\n    Rel(a, b, \"Uses\")\n",
        ] {
            contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
                &renderer,
                unsupported,
                deterministic_request(),
            );
        }
        // Overridden root percentage `fontSize` does not veto C4 Compact when `themeVariables.fontSize` wins.
        let c4_overridden_root = "\
---
config:
  fontSize: 125%
  themeVariables:
    fontSize: 24px
---
C4Context
    Person(a, \"User\")
    System(b, \"App\")
    Rel(a, b, \"Uses\")
";
        contracts::assert_standalone_compact_and_auto_supported(
            &renderer,
            c4_overridden_root,
            deterministic_request(),
        );
        #[cfg(feature = "layout-shoal")]
        contracts::assert_standalone_compact_and_auto_supported(
            &Renderer::new(),
            C4_SHOAL,
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity)
                .with_environment(SvgEnvironment::deterministic()),
        );
    }

    #[cfg(all(feature = "png", feature = "bundled-fonts"))]
    #[test]
    fn c4_png_matches_independent_parity_and_honors_sealed_fallbacks() {
        let renderer = Renderer::new();
        let req = contracts::deterministic_bundled_svg_request().with_prefer_shoal_layout(false);
        for source in [C4_CONTEXT, C4_CONTAINER] {
            contracts::png_checks::assert_independent_parity_png_match(
                &renderer,
                source,
                req.clone(),
                0.05,
            );
            contracts::png_checks::assert_png_fallbacks(&renderer, source, req.clone());
        }
        #[cfg(feature = "layout-shoal")]
        {
            let shoal_req = contracts::deterministic_bundled_svg_request();
            contracts::png_checks::assert_independent_parity_png_match(
                &renderer,
                C4_SHOAL,
                shoal_req.clone(),
                0.05,
            );
            contracts::png_checks::assert_png_fallbacks(&renderer, C4_SHOAL, shoal_req);
        }
    }

    #[cfg(all(feature = "pdf", feature = "bundled-fonts"))]
    #[test]
    fn c4_pdf_hits_direct_paint_with_valid_page_box() {
        let renderer = Renderer::new();
        for source in [C4_CONTEXT, C4_CONTAINER] {
            contracts::pdf_checks::assert_direct_pdf_and_page_box(
                &renderer,
                source,
                contracts::deterministic_bundled_svg_request().with_prefer_shoal_layout(false),
            );
        }
    }
}

#[cfg(all(
    feature = "native-compact",
    feature = "png",
    feature = "bundled-fonts",
    feature = "diagram-agentflow",
    feature = "layout-dagre",
    feature = "diagram-journey",
    feature = "diagram-c4"
))]
#[test]
#[ignore = "writes side-by-side PNG visuals when MERMAN_WAVE3_VISUAL_DIR is set"]
fn dump_wave3_visual_comparison_pngs() {
    let dir = std::path::PathBuf::from(
        std::env::var("MERMAN_WAVE3_VISUAL_DIR").expect("set MERMAN_WAVE3_VISUAL_DIR"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let renderer = merman::Renderer::new();
    let req = contracts::deterministic_bundled_svg_request();
    #[cfg_attr(not(feature = "layout-shoal"), allow(unused_mut))]
    let mut cases: Vec<(&str, &str)> = vec![
        (
            "agentflow_dagre",
            "---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: false\n  agentflow:\n    look: classic\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\nagentflow-beta LR\n    flow Worker[Planner]\n        A[Ask]@{shape: input}\n        B[Search]@{shape: tool}\n        A -->|query| B\n    end\n    connector C[Reply]\n    B -->|answer| C\n",
        ),
        (
            "journey_sections",
            "journey\n    title Onboarding Flow\n    section Discover\n        Read docs: 5: Alice, Bob\n        Try CLI: 4: Alice\n    section Deploy\n        Configure CI: 3: Bob\n        Debug proxy: 1: Alice, Carol\n        Verify green: 5: Alice, Bob, Carol\n",
        ),
        (
            "c4_context",
            "C4Context\n    title System Context for Banking\n    Person(customer, \"Customer\", \"Personal banking user\")\n    Enterprise_Boundary(bank, \"Bank\") {\n        System(web, \"Internet Banking\", \"Allows customers to view accounts\")\n        SystemDb(ledger, \"Ledger DB\", \"Stores balances and transactions\")\n    }\n    System_Ext(mail, \"E-mail System\", \"Internal Microsoft Exchange\")\n    Rel(customer, web, \"Uses\", \"HTTPS\")\n    BiRel(web, ledger, \"Reads/Writes\", \"TLS\")\n    Rel(web, mail, \"Sends e-mail\", \"SMTP\")\n    UpdateElementStyle(web, $bgColor=\"#1d4ed8\", $borderColor=\"#1e3a8a\", $fontColor=\"#ffffff\")\n",
        ),
        (
            "c4_container",
            "C4Container\n    title Container Diagram\n    Person(user, \"Engineer\", \"Deploys releases\")\n    Container_Boundary(app, \"Release Platform\") {\n        Container(api, \"API Gateway\", \"Rust\", \"Handles requests\")\n        ContainerDb(store, \"Metadata Store\", \"PostgreSQL\", \"Tracks builds\")\n        ContainerQueue(bus, \"Job Queue\", \"NATS\", \"Dispatches workers\")\n    }\n    Rel(user, api, \"Triggers\", \"HTTPS\")\n    Rel(api, store, \"Persists\", \"SQL\")\n    Rel(api, bus, \"Enqueues\", \"TCP\")\n",
        ),
    ];
    #[cfg(feature = "layout-shoal")]
    cases.push((
        "agentflow_shoal",
        "---\nconfig:\n  layout: shoal\n  look: classic\n  htmlLabels: false\n  agentflow:\n    look: classic\n  flowchart:\n    htmlLabels: false\n---\nagentflow-beta LR\n    flow Worker[Planner]\n        A[Ask]@{shape: input}\n        B[Search]@{shape: tool}\n        A -->|query| B\n    end\n    connector C[Reply]\n    B -->|answer| C\n",
    ));
    for (name, source) in cases {
        let (direct, parity) = contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            source,
            req.clone(),
            0.05,
        );
        std::fs::write(dir.join(format!("{name}_direct.png")), direct.bytes()).unwrap();
        std::fs::write(dir.join(format!("{name}_parity.png")), parity.bytes()).unwrap();
    }
}
