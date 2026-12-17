#![cfg(any(
    feature = "parity-svg",
    all(feature = "bundled-fonts", any(feature = "png", feature = "pdf"))
))]
#![cfg(all(
    feature = "native-compact",
    any(
        feature = "diagram-pie",
        feature = "diagram-radar",
        feature = "diagram-railroad",
        feature = "diagram-tree-view"
    )
))]

use super::native_compact_contracts as contracts;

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
    for label in expected_labels {
        assert!(
            json.contains(label),
            "DrawList JSON for `{expected_family}` missing expected label `{label}`"
        );
    }
}

#[cfg(all(feature = "native-compact", feature = "diagram-pie"))]
mod pie_wave1 {
    use super::{assert_draw_list_roundtrip, contracts};
    use merman::{Renderer, SvgEnvironment, SvgRequest};

    const PIE_MULTI: &str = "pie showData\n    title Release breakdown\n    \"Core\" : 45\n    \"Docs\" : 25\n    \"Tests\" : 30\n";
    const PIE_FULL_DONUT: &str = "---\nconfig:\n  pie:\n    donutHole: 0.45\n---\npie\n    title Single slice donut\n    \"All\" : 100\n";
    const PIE_UNSUPPORTED_LOOK: &str =
        "---\nconfig:\n  look: handDrawn\n---\npie\n    \"One\" : 1\n";
    const PIE_SIMPLE: &str = "pie\n    \"One\" : 1\n";

    fn deterministic_request() -> SvgRequest {
        SvgRequest::default().with_environment(SvgEnvironment::deterministic())
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn pie_honors_compact_draw_list_auto_and_document_contracts() {
        let renderer = Renderer::new();
        for source in [PIE_MULTI, PIE_FULL_DONUT] {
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
            PIE_MULTI,
            "pie",
            &[
                "Release breakdown",
                "Core [45]",
                "Docs [25]",
                "Tests [30]",
                "45%",
            ],
        );
        assert_draw_list_roundtrip(
            &renderer,
            PIE_FULL_DONUT,
            "pie",
            &["Single slice donut", "100%"],
        );
        // Verify public DrawList entry emits a true hollow full-circle donut:
        // 2 clockwise outer arcs + 2 counter-clockwise inner arcs.
        let donut_dl = renderer
            .render_draw_list_with(
                PIE_FULL_DONUT,
                deterministic_request().into(),
                merman::OperationControl::new(),
            )
            .expect("donut DrawList");
        let slice_path = donut_dl
            .groups()
            .iter()
            .flat_map(|g| &g.items)
            .find_map(|item| match item {
                merman::draw_list::DrawItem::Path(path) => Some(path),
                _ => None,
            })
            .expect("donut slice path");
        let outer_arcs = slice_path
            .commands
            .iter()
            .filter(|cmd| {
                matches!(
                    cmd,
                    merman::draw_list::DrawPathCommand::ArcTo {
                        clockwise: true,
                        ..
                    }
                )
            })
            .count();
        let inner_arcs = slice_path
            .commands
            .iter()
            .filter(|cmd| {
                matches!(
                    cmd,
                    merman::draw_list::DrawPathCommand::ArcTo {
                        clockwise: false,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(
            outer_arcs, 2,
            "expected 2 clockwise outer arcs for 100% donut"
        );
        assert_eq!(
            inner_arcs, 2,
            "expected 2 counter-clockwise inner arcs for 100% donutHole: 0.45"
        );
        contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
            &renderer,
            PIE_UNSUPPORTED_LOOK,
            deterministic_request(),
        );
        // Invalid CSS opacity token ("0.") must not parse as 0.0 and make slices vanish.
        let invalid_opacity_renderer = Renderer::builder()
            .with_site_config(merman::MermaidConfig::from_value(serde_json::json!({
                "themeVariables": { "pieOpacity": "0." }
            })))
            .build()
            .unwrap();
        contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
            &invalid_opacity_renderer,
            PIE_SIMPLE,
            deterministic_request(),
        );
    }

    #[cfg(all(feature = "png", feature = "bundled-fonts"))]
    #[test]
    fn pie_png_matches_independent_parity_and_honors_sealed_fallbacks() {
        let renderer = Renderer::new();
        let req = contracts::deterministic_bundled_svg_request();
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            PIE_MULTI,
            req.clone(),
            0.05,
        );
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            PIE_FULL_DONUT,
            req.clone(),
            0.05,
        );
        contracts::png_checks::assert_png_fallbacks(&renderer, PIE_MULTI, req);
    }

    #[cfg(all(feature = "pdf", feature = "bundled-fonts"))]
    #[test]
    fn pie_pdf_hits_direct_paint_with_valid_page_box() {
        let renderer = Renderer::new();
        contracts::pdf_checks::assert_direct_pdf_and_page_box(
            &renderer,
            PIE_MULTI,
            contracts::deterministic_bundled_svg_request(),
        );
    }
}

#[cfg(all(feature = "native-compact", feature = "diagram-radar"))]
mod radar_wave1 {
    use super::{assert_draw_list_roundtrip, contracts};
    use merman::{Renderer, SvgEnvironment, SvgRequest};

    const RADAR_CURVED: &str = "radar-beta\n    title System Scorecard\n    axis s[\"Speed\"], m[\"Memory\"], r[\"Reliability\"], d[\"DX\"], b[\"Binary\"]\n    curve a[\"v0.12\"]{85, 78, 92, 88, 70}\n    curve b[\"Baseline\"]{60, 65, 80, 72, 85}\n    graticule circle\n    max 100\n    min 0\n";
    const RADAR_POLYGON_MISMATCH: &str = "radar-beta\n    title Polygon Grid\n    axis a[\"Alpha\"], b[\"Beta\"], c[\"Gamma\"], d[\"Delta\"]\n    curve valid[\"Valid\"]{3, 4, 2, 5}\n    curve skipped[\"Skipped\"]{1, 2}\n    graticule polygon\n";
    const RADAR_UNSUPPORTED_LOOK: &str = "---\nconfig:\n  look: handDrawn\n---\nradar-beta\n    axis a, b, c\n    curve c1{1, 2, 3}\n";
    const RADAR_OVERFLOW_TICKS: &str = "radar-beta\n    axis a, b, c\n    curve c1{1, 2, 3}\n    graticule circle\n    ticks 2.5\n";

    fn deterministic_request() -> SvgRequest {
        SvgRequest::default().with_environment(SvgEnvironment::deterministic())
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn radar_honors_compact_draw_list_auto_and_document_contracts() {
        let renderer = Renderer::new();
        for source in [RADAR_CURVED, RADAR_POLYGON_MISMATCH] {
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
            RADAR_CURVED,
            "radar",
            &["System Scorecard", "Speed", "v0.12", "Baseline"],
        );
        // Mismatched series skips its curve but preserves its legend label!
        assert_draw_list_roundtrip(
            &renderer,
            RADAR_POLYGON_MISMATCH,
            "radar",
            &["Polygon Grid", "Valid", "Skipped"],
        );
        for unsupported_source in [RADAR_UNSUPPORTED_LOOK, RADAR_OVERFLOW_TICKS] {
            contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
                &renderer,
                unsupported_source,
                deterministic_request(),
            );
        }
    }

    #[cfg(all(feature = "png", feature = "bundled-fonts"))]
    #[test]
    fn radar_png_matches_independent_parity_and_honors_sealed_fallbacks() {
        let renderer = Renderer::new();
        let req = contracts::deterministic_bundled_svg_request();
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            RADAR_CURVED,
            req.clone(),
            0.05,
        );
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            RADAR_POLYGON_MISMATCH,
            req.clone(),
            0.05,
        );
        contracts::png_checks::assert_png_fallbacks(&renderer, RADAR_CURVED, req);
    }

    #[cfg(all(feature = "pdf", feature = "bundled-fonts"))]
    #[test]
    fn radar_pdf_hits_direct_paint_with_valid_page_box() {
        let renderer = Renderer::new();
        contracts::pdf_checks::assert_direct_pdf_and_page_box(
            &renderer,
            RADAR_CURVED,
            contracts::deterministic_bundled_svg_request(),
        );
    }
}

#[cfg(all(feature = "native-compact", feature = "diagram-railroad"))]
mod railroad_wave1 {
    use super::{assert_draw_list_roundtrip, contracts};
    use merman::{Renderer, SvgEnvironment, SvgRequest};

    const RAILROAD: &str = "railroad-beta\ntitle \"Expr Grammar\"\nExpr = choice(nonterminal(\"Term\"), sequence(nonterminal(\"Term\"), terminal(\"+\"), nonterminal(\"Expr\"))) ;\nTerm = sequence(nonterminal(\"Factor\"), zeroOrMore(sequence(terminal(\"*\"), nonterminal(\"Factor\")))) ;\nFactor = choice(terminal(\"num\"), sequence(terminal(\"(\"), nonterminal(\"Expr\"), terminal(\")\"))) ;\n";
    const RAILROAD_UNSUPPORTED_LOOK: &str =
        "---\nconfig:\n  look: handDrawn\n---\nrailroad-beta\nRule = terminal(\"a\") ;\n";
    const RAILROAD_CONSECUTIVE_SPACES: &str = "railroad-beta\nRule = terminal(\"a  b\") ;\n";

    fn deterministic_request() -> SvgRequest {
        SvgRequest::default().with_environment(SvgEnvironment::deterministic())
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn railroad_honors_compact_draw_list_auto_and_document_contracts() {
        let renderer = Renderer::new();
        contracts::assert_standalone_compact_and_auto_supported(
            &renderer,
            RAILROAD,
            deterministic_request(),
        );
        contracts::assert_rendered_document_rejects_explicit_compact(
            &renderer,
            RAILROAD,
            deterministic_request(),
        );
        contracts::assert_auto_preserves_untrusted_css_and_cancellation(
            &renderer,
            RAILROAD,
            deterministic_request(),
        );
        assert_draw_list_roundtrip(
            &renderer,
            RAILROAD,
            "railroad",
            &["Expr =", "Term", "Factor", "num"],
        );
        for unsupported_source in [RAILROAD_UNSUPPORTED_LOOK, RAILROAD_CONSECUTIVE_SPACES] {
            contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
                &renderer,
                unsupported_source,
                deterministic_request(),
            );
        }
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn railroad_compact_emit_does_not_remeasure_prepared_text() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        use merman::svg::{
            HostMeasurementResult, HostTextMeasurement, HostTextMeasurementRequest,
            HostTextMeasurer, MeasurementProfileId, TextMeasurementPhase, TextMeasurementPolicy,
            TextMeasurementProfileIdentity, TextMeasurementResultKind, TextMetrics,
        };

        struct EmitForbiddenMeasurer {
            calls: AtomicUsize,
        }

        impl HostTextMeasurer for EmitForbiddenMeasurer {
            fn measure(&self, request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
                assert_ne!(
                    request.phase,
                    TextMeasurementPhase::ComputedLength,
                    "Railroad compact emit must never invoke ComputedLength measurement during Emit"
                );
                self.calls.fetch_add(1, Ordering::Relaxed);
                let size = request.style.font_size;
                let width = request.text.chars().count() as f64 * size * 0.6;
                let metrics = TextMetrics {
                    width,
                    height: size * 1.2,
                    line_count: 1,
                };
                let measurement = match request.operation.required_result_kind() {
                    TextMeasurementResultKind::Metrics => HostTextMeasurement::Metrics(metrics),
                    TextMeasurementResultKind::WrappedWithRawWidth => {
                        HostTextMeasurement::WrappedWithRawWidth {
                            metrics,
                            raw_width: Some(width),
                        }
                    }
                    TextMeasurementResultKind::HorizontalExtents => {
                        HostTextMeasurement::HorizontalExtents {
                            left: width / 2.0,
                            right: width / 2.0,
                        }
                    }
                    TextMeasurementResultKind::Length => HostTextMeasurement::Length(width),
                };
                Ok(Some(measurement))
            }
        }

        let measurer = Arc::new(EmitForbiddenMeasurer {
            calls: AtomicUsize::new(0),
        });
        let env = SvgEnvironment::deterministic().with_text_measurement_policy(
            TextMeasurementPolicy::host_display(
                TextMeasurementProfileIdentity::new(
                    MeasurementProfileId::new("test.railroad-wave1-no-emit-measure").unwrap(),
                    "1",
                )
                .unwrap(),
                Arc::clone(&measurer) as Arc<dyn HostTextMeasurer>,
                TextMeasurementPhase::ALL,
            ),
        );
        let renderer = Renderer::new();
        let req = SvgRequest::default().with_environment(env);

        let _dl = renderer
            .render_draw_list_with(
                RAILROAD,
                req.clone().into(),
                merman::OperationControl::new(),
            )
            .expect("railroad draw list");
        let draw_list_calls = measurer.calls.swap(0, Ordering::Relaxed);
        assert!(
            draw_list_calls > 0,
            "preparation must measure railroad labels"
        );

        let _compact = renderer
            .render_svg_with(
                RAILROAD,
                req.clone()
                    .with_output_profile(merman::svg::SvgOutputProfile::NativeCompact),
                merman::OperationControl::new(),
            )
            .expect("railroad compact svg");
        let compact_calls = measurer.calls.swap(0, Ordering::Relaxed);
        assert_eq!(compact_calls, draw_list_calls);

        let _parity = renderer
            .render_svg_with(
                RAILROAD,
                req.with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
                merman::OperationControl::new(),
            )
            .expect("railroad parity svg");
        let parity_calls = measurer.calls.swap(0, Ordering::Relaxed);
        assert_eq!(
            parity_calls, draw_list_calls,
            "railroad compact emit must invoke the exact same measurement count as prepared parity"
        );
    }

    #[cfg(all(feature = "png", feature = "bundled-fonts"))]
    #[test]
    fn railroad_png_matches_independent_parity_and_honors_sealed_fallbacks() {
        let renderer = Renderer::new();
        let req = contracts::deterministic_bundled_svg_request();
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            RAILROAD,
            req.clone(),
            0.05,
        );
        contracts::png_checks::assert_png_fallbacks(&renderer, RAILROAD, req);
    }

    #[cfg(all(feature = "pdf", feature = "bundled-fonts"))]
    #[test]
    fn railroad_pdf_hits_direct_paint_with_valid_page_box() {
        let renderer = Renderer::new();
        contracts::pdf_checks::assert_direct_pdf_and_page_box(
            &renderer,
            RAILROAD,
            contracts::deterministic_bundled_svg_request(),
        );
    }
}

#[cfg(all(feature = "native-compact", feature = "diagram-tree-view"))]
mod tree_view_wave1 {
    use super::{assert_draw_list_roundtrip, contracts};
    use merman::{Renderer, SvgEnvironment, SvgRequest};

    const TREE_ICONLESS: &str = "---\nconfig:\n  treeView:\n    showIcons: false\n---\ntreeView-beta\n    workspace/\n        crates/\n            merman/ :::highlight ## Core facade\n            Cargo.toml ## Manifest\n        README.md\n";
    const TREE_SHOW_ICONS_TRUE: &str = "---\nconfig:\n  treeView:\n    showIcons: true\n---\ntreeView-beta\n    src/\n        main.rs\n";
    const TREE_EXPLICIT_NODE_ICON: &str = "---\nconfig:\n  treeView:\n    showIcons: false\n---\ntreeView-beta\n    src/\n        App.tsx icon(fa:bell)\n";
    const TREE_CONSECUTIVE_SPACES: &str = "---\nconfig:\n  treeView:\n    showIcons: false\n---\ntreeView-beta\n    \"my  spaced  file.txt\"\n";
    const TREE_BUILTIN_CSS_CLASS: &str = "---\nconfig:\n  treeView:\n    showIcons: false\n---\ntreeView-beta\n    src/\n        main.rs :::treeView-node-description\n";

    fn deterministic_request() -> SvgRequest {
        SvgRequest::default().with_environment(SvgEnvironment::deterministic())
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn tree_view_honors_compact_draw_list_auto_and_icon_whitespace_gates() {
        let renderer = Renderer::new();
        contracts::assert_standalone_compact_and_auto_supported(
            &renderer,
            TREE_ICONLESS,
            deterministic_request(),
        );
        contracts::assert_rendered_document_rejects_explicit_compact(
            &renderer,
            TREE_ICONLESS,
            deterministic_request(),
        );
        contracts::assert_auto_preserves_untrusted_css_and_cancellation(
            &renderer,
            TREE_ICONLESS,
            deterministic_request(),
        );
        assert_draw_list_roundtrip(
            &renderer,
            TREE_ICONLESS,
            "treeView",
            &[
                "workspace",
                "crates",
                "merman",
                "Core facade",
                "Cargo.toml",
                "Manifest",
                "README.md",
            ],
        );
        // Explicit showIcons=true, explicit per-node icon overriding showIcons=false,
        // and consecutive-space labels reject explicit Compact and fall back under Auto.
        for unsupported_source in [
            TREE_SHOW_ICONS_TRUE,
            TREE_EXPLICIT_NODE_ICON,
            TREE_CONSECUTIVE_SPACES,
            TREE_BUILTIN_CSS_CLASS,
        ] {
            contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
                &renderer,
                unsupported_source,
                deterministic_request(),
            );
        }
    }

    #[cfg(all(feature = "png", feature = "bundled-fonts"))]
    #[test]
    fn tree_view_png_matches_independent_parity_and_honors_sealed_fallbacks() {
        let renderer = Renderer::new();
        let req = contracts::deterministic_bundled_svg_request();
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            TREE_ICONLESS,
            req.clone(),
            0.05,
        );
        contracts::png_checks::assert_png_fallbacks(&renderer, TREE_ICONLESS, req);
    }

    #[cfg(all(feature = "pdf", feature = "bundled-fonts"))]
    #[test]
    fn tree_view_pdf_hits_direct_paint_with_valid_page_box() {
        let renderer = Renderer::new();
        contracts::pdf_checks::assert_direct_pdf_and_page_box(
            &renderer,
            TREE_ICONLESS,
            contracts::deterministic_bundled_svg_request(),
        );
    }
}

#[cfg(all(
    feature = "native-compact",
    feature = "png",
    feature = "bundled-fonts",
    feature = "diagram-pie",
    feature = "diagram-radar",
    feature = "diagram-railroad",
    feature = "diagram-tree-view"
))]
#[test]
#[ignore = "writes side-by-side PNG visuals when MERMAN_WAVE1_VISUAL_DIR is set"]
fn dump_wave1_visual_comparison_pngs() {
    let dir = std::path::PathBuf::from(
        std::env::var("MERMAN_WAVE1_VISUAL_DIR").expect("set MERMAN_WAVE1_VISUAL_DIR"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let renderer = merman::Renderer::new();
    let req = contracts::deterministic_bundled_svg_request();
    let cases = [
        (
            "pie_multi",
            "pie showData\n    title Release breakdown\n    \"Core\" : 45\n    \"Docs\" : 25\n    \"Tests\" : 30\n",
        ),
        (
            "pie_donut",
            "---\nconfig:\n  pie:\n    donutHole: 0.45\n---\npie\n    title Single slice donut\n    \"All\" : 100\n",
        ),
        (
            "radar_curved",
            "radar-beta\n    title System Scorecard\n    axis s[\"Speed\"], m[\"Memory\"], r[\"Reliability\"], d[\"DX\"], b[\"Binary\"]\n    curve a[\"v0.12\"]{85, 78, 92, 88, 70}\n    curve b[\"Baseline\"]{60, 65, 80, 72, 85}\n    graticule circle\n    max 100\n    min 0\n",
        ),
        (
            "railroad_grammar",
            "railroad-beta\ntitle \"Expr Grammar\"\nExpr = choice(nonterminal(\"Term\"), sequence(nonterminal(\"Term\"), terminal(\"+\"), nonterminal(\"Expr\"))) ;\nTerm = sequence(nonterminal(\"Factor\"), zeroOrMore(sequence(terminal(\"*\"), nonterminal(\"Factor\")))) ;\nFactor = choice(terminal(\"num\"), sequence(terminal(\"(\"), nonterminal(\"Expr\"), terminal(\")\"))) ;\n",
        ),
        (
            "tree_view_iconless",
            "---\nconfig:\n  treeView:\n    showIcons: false\n---\ntreeView-beta\n    workspace/\n        crates/\n            merman/ :::highlight ## Core facade\n            Cargo.toml ## Manifest\n        README.md\n",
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
