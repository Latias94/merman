#![cfg(all(
    feature = "native-compact",
    any(
        feature = "diagram-treemap",
        feature = "diagram-gantt",
        feature = "diagram-timeline",
        feature = "diagram-git-graph"
    )
))]

#[cfg(any(
    feature = "parity-svg",
    all(feature = "bundled-fonts", any(feature = "png", feature = "pdf"))
))]
use super::native_compact_contracts as contracts;

#[cfg(any(
    feature = "parity-svg",
    all(feature = "bundled-fonts", any(feature = "png", feature = "pdf"))
))]
fn assert_draw_list_roundtrip(
    renderer: &merman::Renderer,
    source: &str,
    expected_family: &str,
    expected_labels: &[&str],
) {
    let request =
        merman::SvgRequest::default().with_environment(merman::SvgEnvironment::deterministic());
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
    assert_eq!(parsed.family(), expected_family);
    assert_eq!(parsed.schema_version(), merman::DRAW_LIST_SCHEMA_VERSION);
    let draw_texts: Vec<&str> = parsed
        .groups()
        .iter()
        .flat_map(|group| group.items.iter())
        .filter_map(|item| match item {
            merman::draw_list::DrawItem::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect();
    for label in expected_labels {
        assert!(
            draw_texts.iter().any(|text| text.contains(label)),
            "DrawList text items for `{expected_family}` missing expected label `{label}`; got {draw_texts:?}"
        );
    }
}

#[cfg(all(feature = "native-compact", feature = "diagram-treemap"))]
#[cfg(any(
    feature = "parity-svg",
    all(feature = "bundled-fonts", any(feature = "png", feature = "pdf"))
))]
mod treemap_wave2 {
    use super::{assert_draw_list_roundtrip, contracts};
    use merman::{Renderer, SvgEnvironment, SvgRequest};

    const TREEMAP_SECTIONS: &str = "\
---
title: Storage Budget
---
treemap-beta
\"Core\"
    \"Parser\": 35
    \"Layout\": 45
\"Exporters\"
    \"SVG\": 20
    \"PDF\": 15
    \"PNG\": 10
";

    const TREEMAP_UNSUPPORTED_LOOK: &str = "\
---
config:
  look: handDrawn
---
treemap-beta
\"Root\"
    \"Leaf\": 10
";

    fn deterministic_request() -> SvgRequest {
        SvgRequest::default().with_environment(SvgEnvironment::deterministic())
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn treemap_honors_compact_draw_list_auto_and_document_contracts() {
        let renderer = Renderer::new();
        contracts::assert_standalone_compact_and_auto_supported(
            &renderer,
            TREEMAP_SECTIONS,
            deterministic_request(),
        );
        contracts::assert_rendered_document_rejects_explicit_compact(
            &renderer,
            TREEMAP_SECTIONS,
            deterministic_request(),
        );
        contracts::assert_auto_preserves_untrusted_css_and_cancellation(
            &renderer,
            TREEMAP_SECTIONS,
            deterministic_request(),
        );
        assert_draw_list_roundtrip(
            &renderer,
            TREEMAP_SECTIONS,
            "treemap",
            &[
                "Storage Budget",
                "Core",
                "Parser",
                "Layout",
                "Exporters",
                "SVG",
            ],
        );
        contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
            &renderer,
            TREEMAP_UNSUPPORTED_LOOK,
            deterministic_request(),
        );
    }

    #[cfg(all(feature = "png", feature = "bundled-fonts"))]
    #[test]
    fn treemap_png_matches_independent_parity_and_honors_sealed_fallbacks() {
        let renderer = Renderer::new();
        let req = contracts::deterministic_bundled_svg_request();
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            TREEMAP_SECTIONS,
            req.clone(),
            0.05,
        );
        contracts::png_checks::assert_png_fallbacks(&renderer, TREEMAP_SECTIONS, req);
    }

    #[cfg(all(feature = "pdf", feature = "bundled-fonts"))]
    #[test]
    fn treemap_pdf_hits_direct_paint_with_valid_page_box() {
        let renderer = Renderer::new();
        contracts::pdf_checks::assert_direct_pdf_and_page_box(
            &renderer,
            TREEMAP_SECTIONS,
            contracts::deterministic_bundled_svg_request(),
        );
    }
}

#[cfg(all(feature = "native-compact", feature = "diagram-gantt"))]
#[cfg(any(
    feature = "parity-svg",
    all(feature = "bundled-fonts", any(feature = "png", feature = "pdf"))
))]
mod gantt_wave2 {
    use super::{assert_draw_list_roundtrip, contracts};
    use merman::{Renderer, SvgEnvironment, SvgRequest};

    const GANTT_FULL: &str = "\
gantt
    title Release Schedule
    dateFormat YYYY-MM-DD
    excludes weekends
    topAxis
    todayMarker stroke-width:3px,stroke:#e11d48,opacity:0.6
    section Build
        Parser done :done, p1, 2026-01-05, 3d
        Active work :active, a1, after p1, 4d
        Critical path :crit, c1, after a1, 3d
        Freeze :milestone, m1, after c1, 0d
    section Ship
        Beta cut :vert, v1, 2026-01-14, 0d
        Publish :s1, after c1, 2d
";

    const GANTT_UNSUPPORTED_CLICK: &str = "\
gantt
    dateFormat YYYY-MM-DD
    section Work
        Alpha :a1, 2026-01-01, 2d
    click a1 href \"https://example.com\"
";

    const GANTT_UNSUPPORTED_TODAY_MARKER: &str = "\
gantt
    dateFormat YYYY-MM-DD
    todayMarker stroke-dasharray:2 4 6
    section Work
        Alpha :a1, 2026-01-01, 2d
";

    fn deterministic_request() -> SvgRequest {
        SvgRequest::default().with_environment(SvgEnvironment::deterministic())
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn gantt_honors_compact_draw_list_auto_and_document_contracts() {
        let renderer = Renderer::new();
        contracts::assert_standalone_compact_and_auto_supported(
            &renderer,
            GANTT_FULL,
            deterministic_request(),
        );
        contracts::assert_rendered_document_rejects_explicit_compact(
            &renderer,
            GANTT_FULL,
            deterministic_request(),
        );
        contracts::assert_auto_preserves_untrusted_css_and_cancellation(
            &renderer,
            GANTT_FULL,
            deterministic_request(),
        );
        assert_draw_list_roundtrip(
            &renderer,
            GANTT_FULL,
            "gantt",
            &[
                "Release Schedule",
                "Build",
                "Parser done",
                "Active work",
                "Critical path",
                "Freeze",
                "Ship",
                "Publish",
            ],
        );
        for unsupported in [GANTT_UNSUPPORTED_CLICK, GANTT_UNSUPPORTED_TODAY_MARKER] {
            contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
                &renderer,
                unsupported,
                deterministic_request(),
            );
        }
    }

    #[cfg(all(feature = "png", feature = "bundled-fonts"))]
    #[test]
    fn gantt_png_matches_independent_parity_and_honors_sealed_fallbacks() {
        let renderer = Renderer::new();
        let req = contracts::deterministic_bundled_svg_request();
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            GANTT_FULL,
            req.clone(),
            0.05,
        );
        contracts::png_checks::assert_png_fallbacks(&renderer, GANTT_FULL, req);
    }

    #[cfg(all(feature = "pdf", feature = "bundled-fonts"))]
    #[test]
    fn gantt_pdf_hits_direct_paint_with_valid_page_box() {
        let renderer = Renderer::new();
        contracts::pdf_checks::assert_direct_pdf_and_page_box(
            &renderer,
            GANTT_FULL,
            contracts::deterministic_bundled_svg_request(),
        );
    }
}

#[cfg(all(feature = "native-compact", feature = "diagram-timeline"))]
#[cfg(any(
    feature = "parity-svg",
    all(feature = "bundled-fonts", any(feature = "png", feature = "pdf"))
))]
mod timeline_wave2 {
    use super::{assert_draw_list_roundtrip, contracts};
    use merman::{Renderer, SvgEnvironment, SvgRequest};

    const TIMELINE_HORIZONTAL: &str = "\
timeline
    title Platform Milestones
    section Foundation
        2024 : Parser core
             : Layout engine
        2025 : Native themes
    section Delivery
        2026 : DrawList v1
             : Direct PNG & PDF
";

    const TIMELINE_UNSUPPORTED_REDUX: &str = "\
---
config:
  theme: redux
---
timeline
    2026 : Ship
";

    fn deterministic_request() -> SvgRequest {
        SvgRequest::default().with_environment(SvgEnvironment::deterministic())
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn timeline_honors_compact_draw_list_auto_and_document_contracts() {
        let renderer = Renderer::new();
        contracts::assert_standalone_compact_and_auto_supported(
            &renderer,
            TIMELINE_HORIZONTAL,
            deterministic_request(),
        );
        contracts::assert_rendered_document_rejects_explicit_compact(
            &renderer,
            TIMELINE_HORIZONTAL,
            deterministic_request(),
        );
        contracts::assert_auto_preserves_untrusted_css_and_cancellation(
            &renderer,
            TIMELINE_HORIZONTAL,
            deterministic_request(),
        );
        assert_draw_list_roundtrip(
            &renderer,
            TIMELINE_HORIZONTAL,
            "timeline",
            &[
                "Platform Milestones",
                "Foundation",
                "2024",
                "Parser core",
                "Delivery",
                "DrawList v1",
            ],
        );
        contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
            &renderer,
            TIMELINE_UNSUPPORTED_REDUX,
            deterministic_request(),
        );
    }

    #[cfg(all(feature = "png", feature = "bundled-fonts"))]
    #[test]
    fn timeline_png_matches_independent_parity_and_honors_sealed_fallbacks() {
        let renderer = Renderer::new();
        let req = contracts::deterministic_bundled_svg_request();
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            TIMELINE_HORIZONTAL,
            req.clone(),
            0.05,
        );
        contracts::png_checks::assert_png_fallbacks(&renderer, TIMELINE_HORIZONTAL, req);
    }

    #[cfg(all(feature = "pdf", feature = "bundled-fonts"))]
    #[test]
    fn timeline_pdf_hits_direct_paint_with_valid_page_box() {
        let renderer = Renderer::new();
        contracts::pdf_checks::assert_direct_pdf_and_page_box(
            &renderer,
            TIMELINE_HORIZONTAL,
            contracts::deterministic_bundled_svg_request(),
        );
    }
}

#[cfg(all(feature = "native-compact", feature = "diagram-git-graph"))]
#[cfg(any(
    feature = "parity-svg",
    all(feature = "bundled-fonts", any(feature = "png", feature = "pdf"))
))]
mod gitgraph_wave2 {
    use super::{assert_draw_list_roundtrip, contracts};
    use merman::{Renderer, SvgEnvironment, SvgRequest};

    const GITGRAPH_LR_TAGS: &str = "\
---
title: Release Train
---
gitGraph
    commit id: \"init\" tag: \"v0.1\"
    branch develop
    checkout develop
    commit id: \"feat\" type: HIGHLIGHT
    commit id: \"fix\" type: REVERSE
    checkout main
    merge develop id: \"merge-1\" tag: \"v1.0\"
    cherry-pick id: \"feat\"
";

    const GITGRAPH_TB_PARALLEL: &str = "\
---
config:
  gitGraph:
    parallelCommits: true
---
gitGraph TB:
    commit id: \"base\"
    branch feature
    checkout feature
    commit id: \"f1\"
    checkout main
    commit id: \"m1\"
    merge feature id: \"done\" tag: \"rc1\"
";

    const GITGRAPH_UNSUPPORTED_HANDDRAWN: &str = "\
---
config:
  look: handDrawn
---
gitGraph
    commit id: \"a\"
";

    fn deterministic_request() -> SvgRequest {
        SvgRequest::default().with_environment(SvgEnvironment::deterministic())
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn gitgraph_honors_compact_draw_list_auto_and_document_contracts() {
        let renderer = Renderer::new();
        for source in [GITGRAPH_LR_TAGS, GITGRAPH_TB_PARALLEL] {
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
            GITGRAPH_LR_TAGS,
            "gitGraph",
            &["Release Train", "main", "develop", "init", "v0.1", "v1.0"],
        );
        assert_draw_list_roundtrip(
            &renderer,
            GITGRAPH_TB_PARALLEL,
            "gitGraph",
            &["main", "feature", "base", "done", "rc1"],
        );
        contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
            &renderer,
            GITGRAPH_UNSUPPORTED_HANDDRAWN,
            deterministic_request(),
        );
    }

    #[cfg(all(feature = "png", feature = "bundled-fonts"))]
    #[test]
    fn gitgraph_png_matches_independent_parity_and_honors_sealed_fallbacks() {
        let renderer = Renderer::new();
        let req = contracts::deterministic_bundled_svg_request();
        for source in [GITGRAPH_LR_TAGS, GITGRAPH_TB_PARALLEL] {
            contracts::png_checks::assert_independent_parity_png_match(
                &renderer,
                source,
                req.clone(),
                0.05,
            );
            contracts::png_checks::assert_png_fallbacks(&renderer, source, req.clone());
        }
    }

    #[cfg(all(feature = "pdf", feature = "bundled-fonts"))]
    #[test]
    fn gitgraph_pdf_hits_direct_paint_with_valid_page_box() {
        let renderer = Renderer::new();
        for source in [GITGRAPH_LR_TAGS, GITGRAPH_TB_PARALLEL] {
            contracts::pdf_checks::assert_direct_pdf_and_page_box(
                &renderer,
                source,
                contracts::deterministic_bundled_svg_request(),
            );
        }
    }
}

#[cfg(all(
    feature = "native-compact",
    feature = "png",
    feature = "bundled-fonts",
    feature = "diagram-treemap",
    feature = "diagram-gantt",
    feature = "diagram-timeline",
    feature = "diagram-git-graph"
))]
#[test]
#[ignore = "writes side-by-side PNG visuals when MERMAN_WAVE2_VISUAL_DIR is set"]
fn dump_wave2_visual_comparison_pngs() {
    let dir = std::path::PathBuf::from(
        std::env::var("MERMAN_WAVE2_VISUAL_DIR").expect("set MERMAN_WAVE2_VISUAL_DIR"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let renderer = merman::Renderer::new();
    let req = contracts::deterministic_bundled_svg_request();
    let cases = [
        (
            "treemap_sections",
            "---\ntitle: Storage Budget\n---\ntreemap-beta\n\"Core\"\n    \"Parser\": 35\n    \"Layout\": 45\n\"Exporters\"\n    \"SVG\": 20\n    \"PDF\": 15\n    \"PNG\": 10\n",
        ),
        (
            "gantt_full",
            "gantt\n    title Release Schedule\n    dateFormat YYYY-MM-DD\n    excludes weekends\n    topAxis\n    todayMarker stroke-width:3px,stroke:#e11d48,opacity:0.6\n    section Build\n        Parser done :done, p1, 2026-01-05, 3d\n        Active work :active, a1, after p1, 4d\n        Critical path :crit, c1, after a1, 3d\n        Freeze :milestone, m1, after c1, 0d\n    section Ship\n        Beta cut :vert, v1, 2026-01-14, 0d\n        Publish :s1, after c1, 2d\n",
        ),
        (
            "timeline_horizontal",
            "timeline\n    title Platform Milestones\n    section Foundation\n        2024 : Parser core\n             : Layout engine\n        2025 : Native themes\n    section Delivery\n        2026 : DrawList v1\n             : Direct PNG & PDF\n",
        ),
        (
            "gitgraph_lr_tags",
            "---\ntitle: Release Train\n---\ngitGraph\n    commit id: \"init\" tag: \"v0.1\"\n    branch develop\n    checkout develop\n    commit id: \"feat\" type: HIGHLIGHT\n    commit id: \"fix\" type: REVERSE\n    checkout main\n    merge develop id: \"merge-1\" tag: \"v1.0\"\n    cherry-pick id: \"feat\"\n",
        ),
        (
            "gitgraph_tb_parallel",
            "---\nconfig:\n  gitGraph:\n    parallelCommits: true\n---\ngitGraph TB:\n    commit id: \"base\"\n    branch feature\n    checkout feature\n    commit id: \"f1\"\n    checkout main\n    commit id: \"m1\"\n    merge feature id: \"done\" tag: \"rc1\"\n",
        ),
    ];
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

#[cfg(all(
    feature = "native-compact",
    feature = "diagram-treemap",
    feature = "diagram-gantt",
    feature = "diagram-timeline",
    feature = "diagram-git-graph"
))]
mod wave2_audit_regressions {
    #[cfg(any(
        feature = "parity-svg",
        all(feature = "bundled-fonts", any(feature = "png", feature = "pdf"))
    ))]
    use super::contracts;
    use merman::draw_list::DrawItem;
    #[cfg(feature = "parity-svg")]
    use merman::svg::SvgOutputProfile;
    use merman::{OperationControl, Renderer, SvgEnvironment, SvgRequest};

    fn deterministic_request() -> SvgRequest {
        SvgRequest::default().with_environment(SvgEnvironment::deterministic())
    }

    #[test]
    fn wave2_families_decode_mermaid_entities_in_draw_list_text() {
        let renderer = Renderer::new();
        let cases = [
            (
                "treemap",
                "treemap-beta\n\"Core #35; 1\"\n    \"Leaf #35; A\": 10\n",
                "Leaf # A",
            ),
            (
                "gantt",
                "gantt\n    dateFormat YYYY-MM-DD\n    section Sec #35; 1\n    Task #35; A :a1, 2026-01-01, 2d\n",
                "Task # A",
            ),
            (
                "timeline",
                "timeline\n    section Sec #35; 1\n    2026 : Event #35; A\n",
                "Event # A",
            ),
            (
                "gitGraph",
                "gitGraph\n    commit id: \"A #35; B\"\n",
                "A # B",
            ),
        ];
        for (family, source, expected_text) in cases {
            let draw = renderer
                .render_draw_list_with(
                    source,
                    deterministic_request().into(),
                    OperationControl::new(),
                )
                .unwrap_or_else(|err| panic!("{family} entity draw list failed: {err:?}"));
            let texts: Vec<&str> = draw
                .groups()
                .iter()
                .flat_map(|group| group.items.iter())
                .filter_map(|item| match item {
                    DrawItem::Text(text) => Some(text.text.as_str()),
                    _ => None,
                })
                .collect();
            assert!(
                texts.contains(&expected_text),
                "{family} draw list did not decode entity to {expected_text:?}; got {texts:?}"
            );
            assert!(
                !texts.iter().any(|text| text.contains("ﬂ°°")),
                "{family} leaked raw Mermaid entity placeholder in {texts:?}"
            );
        }
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn wave2_edge_cases_match_parity_contracts() {
        let renderer = Renderer::new();

        // GitGraph commit ID colliding with built-in CSS class `.commit1` falls back to Parity.
        contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
            &renderer,
            "gitGraph\n    commit id: \"commit1\"\n",
            deterministic_request(),
        );

        // GitGraph `rem` commitLabelFontSize falls back instead of using mismatched layout vs paint sizes.
        contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
            &renderer,
            "---\nconfig:\n  themeVariables:\n    fontSize: 24px\n    commitLabelFontSize: 2rem\n---\ngitGraph\n    commit id: \"alpha\"\n",
            deterministic_request(),
        );

        // GitGraph accessible metadata with `#65535;` (U+FFFF) must produce valid XML.
        let acc_source = "gitGraph\n    accTitle: Release #65535;\n    commit id: \"ok\"\n";
        let compact_svg = renderer
            .render_svg_with(
                acc_source,
                deterministic_request().with_output_profile(SvgOutputProfile::NativeCompact),
                OperationControl::new(),
            )
            .unwrap();
        assert!(
            roxmltree::Document::parse(compact_svg.svg()).is_ok(),
            "compact SVG with #65535; accTitle must be well-formed XML"
        );
        assert!(compact_svg.svg().contains("Release"));
        assert!(!compact_svg.svg().contains('\u{ffff}'));

        // Empty Gantt with custom `todayMarker` succeeds cleanly in Compact (matches Parity).
        let empty_gantt = "gantt\n    title Empty\n    todayMarker stroke-dasharray:2 4 6\n";
        contracts::assert_standalone_compact_and_auto_supported(
            &renderer,
            empty_gantt,
            deterministic_request(),
        );

        // Gantt duplicate `!important` on same todayMarker property falls back cleanly.
        contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
            &renderer,
            "gantt\n    dateFormat YYYY-MM-DD\n    todayMarker stroke-width:2px!important,stroke-width:8px!important\n    section S\n    Task :a1, 1970-01-01, 5d\n",
            deterministic_request(),
        );

        // Gantt & Timeline host-dependent font sizes (`rem` / `%`) fall back cleanly.
        contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
            &renderer,
            "---\nconfig:\n  gantt:\n    sectionFontSize: 1.25rem\n---\ngantt\n    dateFormat YYYY-MM-DD\n    section S\n    Task :a1, 2026-01-01, 2d\n",
            deterministic_request(),
        );
        contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
            &renderer,
            "---\nconfig:\n  themeVariables:\n    fontSize: 125%\n---\ntimeline\n    2026 : Ship\n",
            deterministic_request(),
        );

        // Timeline translucent event color falls back (group vs per-item brightness(120%) differ).
        contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
            &renderer,
            "---\nconfig:\n  themeVariables:\n    cScaleLabel0: rgba(255, 255, 255, 0.5)\n---\ntimeline\n    section S\n    2026 : Event\n",
            deterministic_request(),
        );

        // Gantt with ignored preprocessor-rejected `{ /* ERROR: Unbalanced CSS */ }` stays Compact.
        contracts::assert_standalone_compact_and_auto_supported(
            &renderer,
            "---\nconfig:\n  themeCSS: \"{ /* ERROR: Unbalanced CSS */ }\"\n---\ngantt\n    dateFormat YYYY-MM-DD\n    section S\n    Task :a1, 2026-01-01, 2d\n",
            deterministic_request(),
        );
    }

    #[cfg(all(feature = "png", feature = "bundled-fonts"))]
    #[test]
    fn gantt_visible_today_marker_matches_parity_png() {
        let renderer = Renderer::new();
        // Deterministic clock is Unix epoch (1970-01-01 00:00:00 UTC); span 1969-12-28..1970-01-05
        // so the todayMarker line lands visibly right inside the chart area.
        let source = "\
gantt
    title Epoch Schedule
    dateFormat YYYY-MM-DD
    todayMarker stroke-width:4px,stroke:#e11d48
    section Core
        Task A :a1, 1969-12-28, 8d
";
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            source,
            contracts::deterministic_bundled_svg_request(),
            0.05,
        );
    }
}
