#![cfg(feature = "parity-svg")]
#![cfg(all(
    feature = "svg",
    feature = "diagram-flowchart",
    feature = "layout-dagre"
))]

use merman::svg::SvgOutputProfile::{MermaidV12Parity, NativeCompact};
use merman::{OperationControl, Renderer};

const FLOWCHART: &str = "flowchart LR\nA[Plan] --> B[Ship]";

#[test]
fn fast_matches_auto_and_explicit_requests_can_override_it() {
    let renderer = Renderer::fast();
    let default = Renderer::new().render_svg(FLOWCHART).unwrap();

    let fast = renderer.render_svg(FLOWCHART).unwrap();
    assert_eq!(default.svg(), fast.svg());
    assert_eq!(
        fast.output_profile(),
        if cfg!(feature = "native-compact") {
            NativeCompact
        } else {
            MermaidV12Parity
        }
    );
    #[cfg(feature = "layout-shoal")]
    assert!(
        fast.evidence()
            .required_capabilities()
            .contains(&merman::svg::RenderCapability::LayoutShoal)
    );

    let request = renderer
        .default_svg_request()
        .with_environment(merman::SvgEnvironment::deterministic());
    assert_eq!(
        renderer
            .render_svg_with(FLOWCHART, request.clone(), OperationControl::new())
            .unwrap()
            .svg(),
        fast.svg()
    );
    let parity = renderer
        .render_svg_with(
            FLOWCHART,
            request.with_output_profile(MermaidV12Parity),
            OperationControl::new(),
        )
        .unwrap();
    assert_eq!(parity.output_profile(), MermaidV12Parity);
}

#[cfg(feature = "native-compact")]
mod compact {
    use super::*;
    use merman::svg::{RenderResourcePolicy, ResourceLimitId, SvgPipeline};
    use merman::{
        CancelReason, LayoutBackend, MermaidConfig, OperationPhase, PrepareSourceRequest,
        RenderError, RenderOutput, RenderTarget, SvgOutput, SvgRequest,
    };
    use serde_json::json;

    fn auto() -> SvgRequest {
        SvgRequest::default().with_auto_output_profile()
    }

    fn render(renderer: &Renderer, source: &str, request: SvgRequest) -> SvgOutput {
        renderer
            .render_svg_with(source, request, OperationControl::new())
            .unwrap()
    }

    #[test]
    fn flowchart_uses_backend_compatible_defaults() {
        for backend in [
            LayoutBackend::Dagre,
            #[cfg(feature = "layout-elk")]
            LayoutBackend::Elk,
            #[cfg(feature = "layout-shoal")]
            LayoutBackend::Shoal,
        ] {
            let renderer = Renderer::builder()
                .fast_defaults()
                .with_default_layout(backend)
                .build()
                .unwrap();
            let svg = renderer.render_svg(FLOWCHART).unwrap();
            assert_eq!(svg.output_profile(), NativeCompact, "{backend:?}");
            assert_eq!(
                svg.evidence()
                    .required_capabilities()
                    .contains(&merman::svg::RenderCapability::LayoutShoal),
                backend == LayoutBackend::Shoal
            );
            assert!(!svg.svg().contains("foreignObject"));
        }
    }

    #[cfg(feature = "diagram-sequence")]
    #[test]
    fn bare_sequence_uses_compact_and_authored_actor_palette_falls_back() {
        let source = "sequenceDiagram\nClient->>Server: Send request";
        let renderer = Renderer::fast();
        assert_eq!(
            renderer.render_svg(source).unwrap().output_profile(),
            NativeCompact
        );
        let redux = format!("---\nconfig:\n  theme: redux-color\n---\n{source}");
        assert_eq!(
            renderer.render_svg(&redux).unwrap().output_profile(),
            MermaidV12Parity
        );
    }

    #[test]
    fn explicit_site_and_allowed_source_config_precede_auto() {
        let renderer = Renderer::builder()
            .fast_defaults()
            .with_default_layout(LayoutBackend::Dagre)
            .with_site_config(MermaidConfig::from_value(json!({
                "htmlLabels": true,
                "flowchart": {"curve": "basis"},
                "themeVariables": {"fontFamily": "Wave Test Sans"},
            })))
            .build()
            .unwrap();
        let svg = renderer.render_svg(FLOWCHART).unwrap();
        assert_eq!(svg.output_profile(), MermaidV12Parity);
        assert!(svg.svg().contains("<foreignObject"));

        let source = format!(
            "---\nconfig:\n  htmlLabels: false\n  flowchart:\n    curve: linear\n---\n{FLOWCHART}"
        );
        let svg = renderer.render_svg(&source).unwrap();
        assert_eq!(svg.output_profile(), NativeCompact);
        assert!(svg.svg().contains("Wave Test Sans"));
    }

    #[test]
    fn authored_flowchart_html_alias_and_compatible_native_theme_survive_auto() {
        let renderer = Renderer::new();
        let html = format!("---\nconfig:\n  flowchart:\n    htmlLabels: true\n---\n{FLOWCHART}");
        assert_eq!(
            render(&renderer, &html, auto()).output_profile(),
            MermaidV12Parity
        );

        let theme = merman::theme::BuiltinPreset::Monograph;
        let renderer = Renderer::builder()
            .fast_defaults()
            .with_default_layout(LayoutBackend::Dagre)
            .with_theme_preset(theme, None)
            .build()
            .unwrap();
        let svg = renderer.render_svg(FLOWCHART).unwrap();
        assert_eq!(svg.output_profile(), MermaidV12Parity);
        assert_eq!(svg.theme_outcome().preset_id, Some(theme));

        let linear = format!("---\nconfig:\n  flowchart:\n    curve: linear\n---\n{FLOWCHART}");
        let svg = renderer.render_svg(&linear).unwrap();
        assert_eq!(svg.output_profile(), NativeCompact);
        assert_eq!(svg.theme_outcome().preset_id, Some(theme));
    }

    #[test]
    fn frozen_source_and_incompatible_pipeline_keep_their_original_defaults() {
        let renderer = Renderer::new();
        let prepared = renderer
            .prepare_source(PrepareSourceRequest::new(
                FLOWCHART,
                OperationControl::new(),
            ))
            .unwrap()
            .unwrap();
        let frozen = prepared.metadata().effective_config.clone();
        let RenderOutput::Svg(Some(svg)) = renderer
            .render_prepared(
                &prepared,
                RenderTarget::Svg(auto()),
                OperationControl::new(),
            )
            .unwrap()
        else {
            panic!("expected standalone SVG");
        };
        assert_eq!(svg.output_profile(), NativeCompact);
        assert_eq!(svg.svg(), render(&renderer, FLOWCHART, auto()).svg());
        assert_eq!(&frozen, &prepared.metadata().effective_config);
        let parity = render(&renderer, FLOWCHART, SvgRequest::default());
        assert_eq!(
            renderer
                .render_prepared_svg_data(&prepared, SvgRequest::default(), OperationControl::new())
                .unwrap(),
            parity.svg()
        );

        let pipeline = SvgPipeline::readable();
        let automatic = render(&renderer, FLOWCHART, auto().with_pipeline(pipeline.clone()));
        assert_eq!(automatic.output_profile(), MermaidV12Parity);
        assert_eq!(
            automatic.svg(),
            render(
                &renderer,
                FLOWCHART,
                SvgRequest::default().with_pipeline(pipeline)
            )
            .svg()
        );
    }

    #[cfg(all(feature = "diagram-sankey", feature = "diagram-ishikawa"))]
    #[test]
    fn sankey_and_ishikawa_use_compact_and_fall_back_for_unsupported_constructs() {
        let renderer = Renderer::new();
        for source in [
            "---\nconfig:\n  sankey:\n    linkColor: source\n---\nsankey-beta\nA,B,10\nB,C,6\n",
            "ishikawa-beta\n  Problem\n    Cause\n      Detail\n",
        ] {
            let automatic = render(&renderer, source, auto());
            assert_eq!(automatic.output_profile(), NativeCompact);
        }
        for fallback in [
            "---\nconfig:\n  sankey:\n    linkColor: gradient\n---\nsankey-beta\nA,B,10\n",
            "---\nconfig:\n  look: handDrawn\n---\nishikawa-beta\n  Problem\n    Cause\n",
        ] {
            if !cfg!(feature = "rough-svg") && fallback.contains("look: handDrawn") {
                crate::native_compact_contracts::assert_missing_rough(
                    renderer.render_svg(fallback).unwrap_err(),
                );
                continue;
            }
            let automatic = render(&renderer, fallback, auto());
            let parity = render(&renderer, fallback, SvgRequest::default());
            assert_eq!(automatic.output_profile(), MermaidV12Parity);
            assert_eq!(automatic.svg(), parity.svg());
        }
    }

    #[test]
    fn late_rejection_keeps_the_prepared_layout_and_charged_work() {
        let source = format!(
            "---\nconfig:\n  theme: default\n  look: classic\n  layout: dagre\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\n{FLOWCHART}"
        );
        let renderer = Renderer::builder()
            .with_site_config(MermaidConfig::from_value(json!({
                "themeCSS": ".node rect { fill: #ff0000 !important; }",
            })))
            .build()
            .unwrap();
        let environment = merman::SvgEnvironment::deterministic().with_trusted_theme_css(true);
        let request = SvgRequest::default().with_environment(environment.clone());
        let parity = render(
            &renderer,
            &source,
            request.clone().with_output_profile(MermaidV12Parity),
        );
        let automatic = render(
            &renderer,
            &source,
            request.clone().with_auto_output_profile(),
        );
        assert_eq!(automatic.output_profile(), MermaidV12Parity);
        assert_eq!(automatic.svg(), parity.svg());
        assert_eq!(
            automatic.evidence().operation_context(),
            parity.evidence().operation_context()
        );
        assert_eq!(
            automatic.evidence().measurement(),
            parity.evidence().measurement()
        );
        let parity_work = parity.evidence().layout_work_units();
        assert!(automatic.evidence().layout_work_units() > parity_work);

        let policy = RenderResourcePolicy::default()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, parity_work)
            .unwrap();
        let request = request.with_environment(environment.with_resource_policy(policy));
        assert!(
            renderer
                .render_svg_with(
                    &source,
                    request.clone().with_output_profile(MermaidV12Parity),
                    OperationControl::new()
                )
                .is_ok()
        );
        let control = OperationControl::new();
        let error = renderer
            .render_svg_with(&source, request.with_auto_output_profile(), control.clone())
            .unwrap_err();
        assert!(
            matches!(error, RenderError::ResourceLimitExceeded(limit) if limit.id == "max_layout_work_units")
        );
        assert!(matches!(
            control.terminal_checkpoint_at(OperationPhase::Emit),
            Err(merman::model::OperationLedgerError::ResourceLimitExceeded(
                _
            ))
        ));

        let error = renderer
            .render_svg_with(&source, auto(), OperationControl::new())
            .unwrap_err();
        assert!(matches!(
            error,
            RenderError::Svg(merman::svg::RenderError::UntrustedThemeCss)
        ));
    }

    #[test]
    fn auto_propagates_syntax_cancellation_and_deadline_errors() {
        let renderer = Renderer::new();
        let bad_source = "flowchart LR\nA[unclosed";
        let error = renderer
            .render_svg_with(bad_source, auto(), OperationControl::new())
            .unwrap_err();
        let parity = renderer.render_svg(bad_source).unwrap_err();
        assert_eq!(error.to_string(), parity.to_string());

        let control = OperationControl::new();
        control.cancel();
        for (control, reason) in [
            (control, CancelReason::Requested),
            (
                OperationControl::new().with_deadline(std::time::Duration::ZERO),
                CancelReason::DeadlineExceeded,
            ),
        ] {
            let error = renderer
                .render_svg_with(FLOWCHART, auto(), control)
                .unwrap_err();
            assert!(
                matches!(error, RenderError::Cancelled(cancelled) if cancelled.reason == reason)
            );
        }
    }

    #[test]
    fn auto_preserves_native_compact_with_inline_contracts_and_id_rebasing() {
        let renderer = Renderer::builder()
            .with_default_layout(LayoutBackend::Dagre)
            .build()
            .unwrap();
        let session = merman::svg::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap();
        for (pipeline, expected_prefix) in [
            (
                SvgPipeline::parity().with_static_inline_contract("embed"),
                "embed-",
            ),
            (
                SvgPipeline::parity().with_browser_inline_contract("browser"),
                "browser-",
            ),
            (SvgPipeline::parity().with_rebased_ids("iso"), "iso-"),
        ] {
            let output = render(&renderer, FLOWCHART, auto().with_pipeline(pipeline.clone()));
            assert_eq!(
                output.output_profile(),
                NativeCompact,
                "Auto must keep NativeCompact for inline/rebase pipelines"
            );
            assert!(
                output.svg().contains(&format!(r#"id="{expected_prefix}"#)),
                "expected rebased id prefix `{expected_prefix}` in {}",
                output.svg()
            );
            if expected_prefix == "embed-" {
                merman::svg::validate_static_inline_svg(output.svg(), &session)
                    .expect("Compact static-inline output must satisfy static inline validation");
            }
            // Explicit NativeCompact with compatible source config and the same pipeline must also succeed identically.
            let compact_source = format!(
                "---\nconfig:\n  theme: default\n  look: classic\n  layout: dagre\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\n{FLOWCHART}"
            );
            let explicit = render(
                &renderer,
                &compact_source,
                SvgRequest::default()
                    .with_output_profile(NativeCompact)
                    .with_pipeline(pipeline),
            );
            assert_eq!(explicit.output_profile(), NativeCompact);
            assert_eq!(explicit.svg(), output.svg());
        }
    }

    #[cfg(feature = "diagram-mindmap")]
    #[test]
    fn auto_and_certified_output_preserve_mindmap_family_for_static_inline_contract() {
        // Use `theme: 'forest'` so Mindmap stays on Parity under Auto (v0.13 admits default
        // Mindmap directly to NativeCompact) and exercises certified duplicate-ID handling.
        let source = "%%{init: {'layout':'tidy-tree','theme':'forest'}}%%\nmindmap\n  root((Central))\n    Branch A\n      Leaf 1\n    Branch B\n";
        let renderer = Renderer::new();
        let session = merman::svg::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap();
        let static_inline = SvgPipeline::parity().with_static_inline_contract("mind");

        // 1. Direct single-pass Auto + with_static_inline_contract falls back to Parity
        //    with certified MINDMAP identity so duplicate background IDs are normalized.
        let direct = render(
            &renderer,
            source,
            auto().with_pipeline(static_inline.clone()),
        );
        assert_eq!(direct.output_profile(), MermaidV12Parity);
        merman::svg::validate_static_inline_svg(direct.svg(), &session)
            .expect("Mindmap Auto + static inline contract must pass validation");
        assert!(direct.svg().contains(r#"id="mind-"#));

        // 2. Two-step render-then-postprocess via SvgOutput::process_with_pipeline preserves
        //    the renderer-certified MINDMAP identity and produces identical sanitized SVG.
        let unpipelined = render(&renderer, source, auto());
        assert_eq!(unpipelined.output_profile(), MermaidV12Parity);
        let certified_post = unpipelined
            .process_with_pipeline(&static_inline, &session)
            .expect("SvgOutput::process_with_pipeline must retain certified MINDMAP identity");
        merman::svg::validate_static_inline_svg(&certified_post, &session).unwrap();
        assert_eq!(certified_post, direct.svg());

        // 3. Security boundary: passing the raw uncertified SVG string still fails closed on
        //    duplicate background IDs.
        let raw_err = static_inline
            .process_to_string(unpipelined.svg(), &session)
            .expect_err("raw uncertified SVG must still reject duplicate IDs");
        assert!(
            raw_err.to_string().contains("duplicate id"),
            "unexpected error for raw mindmap SVG: {raw_err}"
        );

        let owned_post = unpipelined
            .into_processed_with_pipeline(&static_inline, &session)
            .expect("into_processed_with_pipeline must also preserve certified identity");
        assert_eq!(owned_post, direct.svg());
    }

    #[cfg(feature = "diagram-xychart")]
    #[test]
    fn xychart_compact_svg_deduplicates_clips_and_stays_smaller_than_parity() {
        let source = r#"xychart-beta
    title "Sales Revenue"
    x-axis [jan, feb, mar, apr, may, jun, jul, aug, sep, oct, nov, dec]
    y-axis "Revenue (in $)" 4000 --> 11000
    bar [5000, 6000, 7500, 8200, 9500, 10500, 11000, 10200, 9200, 8500, 7000, 6000]
    line [5000, 6000, 7500, 8200, 9500, 10500, 11000, 10200, 9200, 8500, 7000, 6000]
"#;
        let renderer = Renderer::new();
        let parity = render(
            &renderer,
            source,
            SvgRequest::default().with_output_profile(MermaidV12Parity),
        );
        let compact = render(&renderer, source, auto());
        assert_eq!(compact.output_profile(), NativeCompact);
        let clip_count = compact.svg().matches("<clipPath").count();
        assert_eq!(
            clip_count, 1,
            "XYChart Compact SVG should emit exactly one shared <clipPath>, got {clip_count}"
        );
        assert!(
            compact.svg().len() < parity.svg().len(),
            "XYChart Compact SVG ({} B) should be smaller than Parity SVG ({} B)",
            compact.svg().len(),
            parity.svg().len(),
        );
        // Also verify static inline contract works directly on XYChart Compact SVG.
        let session = merman::svg::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap();
        let inline = render(
            &renderer,
            source,
            auto().with_pipeline(SvgPipeline::parity().with_static_inline_contract("xy")),
        );
        assert_eq!(inline.output_profile(), NativeCompact);
        merman::svg::validate_static_inline_svg(inline.svg(), &session).unwrap();

        // DrawList v1 data-series bar items must keep their individual group IDs (`plot-bar-plot-0-{i}`).
        let draw = renderer.render_draw_list(source).unwrap();
        let bar_ids: Vec<&str> = draw
            .groups()
            .iter()
            .filter_map(|group| group.id.as_deref())
            .filter(|id| id.starts_with("plot-bar-plot-0-"))
            .collect();
        assert_eq!(
            bar_ids.len(),
            12,
            "expected 12 individual bar groups, got {bar_ids:?}"
        );
        assert_eq!(bar_ids[0], "plot-bar-plot-0-0");
        assert_eq!(bar_ids[11], "plot-bar-plot-0-11");
    }

    #[cfg(feature = "diagram-xychart")]
    #[test]
    fn xychart_root_relative_font_size_falls_back_to_parity() {
        let source = r#"xychart-beta
    title "Root Relative"
    x-axis [a, b]
    y-axis 0 --> 10
    bar [3, 7]
"#;
        let renderer = Renderer::builder()
            .with_site_config(MermaidConfig::from_value(json!({
                "themeVariables": { "fontSize": "24px" },
                "xyChart": { "titleFontSize": "1rem" },
            })))
            .build()
            .unwrap();
        let automatic = render(&renderer, source, auto());
        assert_eq!(
            automatic.output_profile(),
            MermaidV12Parity,
            "XYChart `rem` font sizes must decline Compact so layout and rendering never drift"
        );
    }

    #[cfg(feature = "diagram-timeline")]
    #[test]
    fn vertical_timeline_supports_auto_and_two_step_inline_contracts() {
        let source = "timeline TD\n  title Vertical Plan\n  section Work\n    Today : Ship\n";
        let renderer = Renderer::new();
        let session = merman::svg::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap();
        for (pipeline, prefix, check_static) in [
            (
                SvgPipeline::parity().with_static_inline_contract("tl"),
                "tl-",
                true,
            ),
            (
                SvgPipeline::parity().with_browser_inline_contract("tlb"),
                "tlb-",
                false,
            ),
        ] {
            let direct = render(&renderer, source, auto().with_pipeline(pipeline.clone()));
            assert_eq!(direct.output_profile(), MermaidV12Parity);
            assert!(
                direct
                    .svg()
                    .contains(&format!(r#"id="{prefix}undefined-arrowhead""#)),
                "{}",
                direct.svg()
            );
            if check_static {
                merman::svg::validate_static_inline_svg(direct.svg(), &session).unwrap();
            }

            let unpipelined = render(&renderer, source, auto());
            let two_step = unpipelined
                .process_with_pipeline(&pipeline, &session)
                .unwrap();
            assert_eq!(two_step, direct.svg());
        }
    }

    #[cfg(feature = "diagram-mindmap")]
    #[test]
    fn builtin_rebased_output_retains_certified_origin_and_diagram_title() {
        use std::borrow::Cow;
        use std::sync::{Arc, Mutex};

        struct CaptureMetadataPass {
            captured: Arc<Mutex<(Option<merman::svg::DiagramFamilyId>, Option<String>)>>,
        }

        impl merman::svg::SvgPostprocessor for CaptureMetadataPass {
            fn name(&self) -> &'static str {
                "capture-metadata"
            }

            fn process<'a>(
                &self,
                svg: Cow<'a, str>,
                ctx: &merman::svg::SvgPostprocessContext<'_>,
            ) -> merman::svg::RenderResult<Cow<'a, str>> {
                *self.captured.lock().unwrap() =
                    (ctx.family_id(), ctx.diagram_title().map(str::to_owned));
                Ok(svg)
            }
        }

        let source = "---\ntitle: Roadmap Overview\n---\nmindmap\n  root((Central))\n    Leaf\n";
        let renderer = Renderer::new();
        let session = merman::svg::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap();

        // Built-in ID rebasing must not mark output as host-mutated or drop certified origin.
        let rebased = render(
            &renderer,
            source,
            auto().with_pipeline(SvgPipeline::parity().with_rebased_ids("iso")),
        );
        assert!(!rebased.evidence().output_mutated());

        let captured = Arc::new(Mutex::new((None, None)));
        let capture_pipeline = SvgPipeline::parity().with_postprocessor(CaptureMetadataPass {
            captured: Arc::clone(&captured),
        });
        rebased
            .process_with_pipeline(&capture_pipeline, &session)
            .unwrap();
        let (family_id, title) = captured.lock().unwrap().clone();
        assert_eq!(family_id, Some(merman::svg::DiagramFamilyId::MINDMAP));
        assert_eq!(title.as_deref(), Some("Roadmap Overview"));
    }

    #[cfg(all(feature = "math", feature = "diagram-sequence"))]
    #[test]
    fn two_step_postprocess_preserves_prepared_math_evidence_and_compact_unavailable_math_inline() {
        use merman::svg::NativeMathFallbackPolicy;

        let renderer = Renderer::new();
        let session = merman::svg::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap();

        // 1. Two-step Parity -> static inline contract and ResvgSafe on a diagram with prepared math.
        let parity_math_source =
            "---\nconfig:\n  theme: redux-color\n---\nsequenceDiagram\nA->>B: $$x^2$$\n";
        let parity_output = render(&renderer, parity_math_source, auto());
        assert_eq!(parity_output.output_profile(), MermaidV12Parity);

        let static_inline = SvgPipeline::parity().with_static_inline_contract("m");
        let direct_inline = render(
            &renderer,
            parity_math_source,
            auto().with_pipeline(static_inline.clone()),
        );
        let two_step_inline = parity_output
            .process_with_pipeline(&static_inline, &session)
            .expect("two-step static inline must retain prepared math evidence");
        merman::svg::validate_static_inline_svg(&two_step_inline, &session).unwrap();
        assert_eq!(two_step_inline, direct_inline.svg());

        let two_step_resvg = parity_output
            .into_processed_with_pipeline(&SvgPipeline::resvg_safe(), &session)
            .expect("two-step ResvgSafe must retain prepared math evidence");
        assert!(!two_step_resvg.contains("<foreignObject"));

        // 2. Explicit NativeCompact Sequence with unavailable math + static inline contract + fallback.
        let unavailable_math_source = concat!(
            "---\nconfig:\n  look: classic\n  theme: default\n---\n",
            "sequenceDiagram\n",
            "A->>B: Valid $$x^2$$ and broken $$\\frac{1}{$$ end\n",
        );
        for policy in [
            NativeMathFallbackPolicy::FallbackToSourceText,
            NativeMathFallbackPolicy::Drop,
        ] {
            let pipeline = SvgPipeline::parity()
                .with_static_inline_contract("cm")
                .with_native_math_fallback(policy);
            let compact = render(
                &renderer,
                unavailable_math_source,
                SvgRequest::default()
                    .with_output_profile(NativeCompact)
                    .with_pipeline(pipeline),
            );
            assert_eq!(compact.output_profile(), NativeCompact);
            merman::svg::validate_static_inline_svg(compact.svg(), &session).unwrap();
            assert_eq!(
                compact.svg().contains(r"$$\frac{1}{$$"),
                policy == NativeMathFallbackPolicy::FallbackToSourceText
            );
        }
    }

    #[cfg(feature = "layout-shoal")]
    #[test]
    fn mermaid_13_root_curve_overlay_survives_auto_and_theme_defaults() {
        let diagram = "flowchart TB\n  A --> B\n  A --> C\n  B --> D\n  C --> D\n";
        let scoped = format!("---\nconfig:\n  flowchart:\n    curve: step\n---\n{diagram}");
        let root = format!("---\nconfig:\n  curve: step\n---\n{diagram}");

        let renderer = Renderer::new();
        let scoped_svg = renderer.render_svg(&scoped).expect("scoped step curve");
        let root_svg = renderer.render_svg(&root).expect("root step curve");
        assert_eq!(
            root_svg.output_profile(),
            scoped_svg.output_profile(),
            "top-level `curve: step` must not be rewritten to Auto's linear default"
        );
        assert_eq!(root_svg.svg(), scoped_svg.svg());

        let themed = Renderer::builder()
            .with_theme_preset(merman::theme::BuiltinPreset::Studio, None)
            .build()
            .unwrap();
        let themed_scoped = themed.render_svg(&scoped).expect("themed scoped step");
        let themed_root = themed.render_svg(&root).expect("themed root step");
        assert_eq!(themed_root.svg(), themed_scoped.svg());
    }
}
