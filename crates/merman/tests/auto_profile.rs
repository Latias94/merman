#![cfg(all(
    feature = "svg",
    feature = "diagram-flowchart",
    feature = "layout-dagre"
))]

use merman::svg::SvgOutputProfile::{MermaidV12Parity, NativeCompact};
use merman::{OperationControl, Renderer};

const FLOWCHART: &str = "flowchart LR\nA[Plan] --> B[Ship]";

#[test]
fn fast_is_opt_in_and_explicit_requests_can_override_it() {
    let renderer = Renderer::fast();
    let default = Renderer::new().render_svg(FLOWCHART).unwrap();
    assert_eq!(default.output_profile(), MermaidV12Parity);
    let fast = renderer.render_svg(FLOWCHART).unwrap();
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

    #[cfg(all(feature = "diagram-gantt", feature = "diagram-mindmap"))]
    #[test]
    fn unsupported_families_use_parity_without_compatible_default_projection() {
        let renderer = Renderer::new();
        for source in [
            "gantt\n dateFormat YYYY-MM-DD\n section Work\n Alpha :a, 2026-01-01, 2d",
            "mindmap\n root((Plan))\n  Ship",
        ] {
            let automatic = render(&renderer, source, auto());
            let parity = render(&renderer, source, SvgRequest::default());
            assert_eq!(automatic.output_profile(), MermaidV12Parity);
            assert_eq!(automatic.svg(), parity.svg());
            assert_eq!(automatic.evidence(), parity.evidence());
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
        let parity = render(&renderer, &source, request.clone());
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
                .render_svg_with(&source, request.clone(), OperationControl::new())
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
}
