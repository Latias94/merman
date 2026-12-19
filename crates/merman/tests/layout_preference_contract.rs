use merman::render::{SvgOutputProfile, SvgProfilePreference};
use merman::svg::{RenderCapability, RenderError as SvgError};
use merman::{
    CompatibilityPolicy, LayoutBackend, OperationControl, RenderError, RenderOutput, RenderRequest,
    RenderTarget, Renderer, SvgRequest,
};

const FLOW: &str = "flowchart LR\nA --> B\nA --> C";
const PIE: &str = "pie\n\"Open\" : 1";

#[test]
fn mixed_family_preference_and_explicit_site_layout_are_distinct() {
    let preferred = Renderer::builder().prefer_shoal_layout().build().unwrap();
    for renderer in [Renderer::new(), preferred] {
        renderer.render_svg(FLOW).unwrap();
        renderer.render_svg(PIE).unwrap();
        for prefix in [
            "---\nconfig:\n  layout: shoal\n---\n",
            "%%{init: {\"layout\":\"shoal\"}}%%\n",
        ] {
            assert!(matches!(
                renderer.render_svg(&format!("{prefix}{PIE}")),
                Err(RenderError::Svg(SvgError::UnsupportedLayoutBackend {
                    backend: "shoal",
                    ..
                }))
            ));
        }
    }
    for builder in [
        Renderer::builder().with_site_layout(LayoutBackend::Shoal),
        Renderer::builder().with_default_layout(LayoutBackend::Shoal),
    ] {
        let renderer = builder.with_prefer_shoal_layout(false).build().unwrap();
        renderer.render_svg(FLOW).unwrap();
        assert!(matches!(renderer.render_svg(PIE),
            Err(RenderError::Svg(SvgError::UnsupportedLayoutBackend { backend: "shoal", diagram_type })) if diagram_type == "pie"));
    }
}

#[test]
fn constructing_from_an_environment_inherits_preferences_while_replacing_services_keeps_them() {
    use merman::svg::SvgProfilePreference::{Auto, Compact, Parity};
    for (request, expected) in [
        (SvgRequest::default(), Auto),
        (
            SvgRequest::default().with_output_profile(SvgOutputProfile::NativeCompact),
            Compact,
        ),
        (
            SvgRequest::default().with_output_profile(SvgOutputProfile::MermaidV12Parity),
            Parity,
        ),
    ] {
        let environment = request.environment.with_prefer_shoal_layout(false);
        let inherited = SvgRequest::from_environment(environment.clone());
        assert_eq!(inherited.profile_preference(), expected);
        assert!(!inherited.prefers_shoal_layout());
        let retained = SvgRequest::default()
            .with_prefer_shoal_layout(true)
            .with_environment(environment);
        assert_eq!(retained.profile_preference(), Auto);
        assert!(retained.prefers_shoal_layout());
    }
    let request = SvgRequest {
        output_profile: SvgOutputProfile::NativeCompact,
        ..Default::default()
    };
    assert_eq!(request.profile_preference(), Compact);
}

#[test]
fn presets_are_ordered_and_composable() {
    for renderer in [
        Renderer::parity_v12(),
        Renderer::builder()
            .fast_defaults()
            .parity_v12_defaults()
            .build()
            .unwrap(),
    ] {
        let request = renderer.default_svg_request();
        assert_eq!(request.profile_preference(), SvgProfilePreference::Parity);
        assert!(!request.prefers_shoal_layout());
    }
    let request = Renderer::builder()
        .parity_v12_defaults()
        .fast_defaults()
        .build()
        .unwrap()
        .default_svg_request();
    assert!(request.prefers_shoal_layout());
    assert_eq!(request.profile_preference(), SvgProfilePreference::Auto);
    let request = Renderer::builder()
        .parity_v12_defaults()
        .with_auto_output_profile()
        .build()
        .unwrap()
        .default_svg_request();
    assert!(!request.prefers_shoal_layout());
    assert_eq!(request.profile_preference(), SvgProfilePreference::Auto);
}

#[test]
fn mermaid12_layout_preference_is_shared_by_graphical_targets() {
    let legacy = || Renderer::builder().with_compatibility_policy(CompatibilityPolicy::Mermaid12);
    for (builder, prefer) in [
        (legacy(), false),
        (legacy().prefer_shoal_layout(), true),
        (
            Renderer::builder()
                .with_prefer_shoal_layout(true)
                .with_compatibility_policy(CompatibilityPolicy::Mermaid12),
            true,
        ),
    ] {
        let renderer = builder.build().unwrap();
        let request = renderer.default_svg_request();
        assert_eq!(request.prefers_shoal_layout(), prefer);
        let render =
            |target| renderer.render(RenderRequest::new(FLOW, target, OperationControl::new()));
        let RenderOutput::SvgPlan(Some(plan)) =
            render(RenderTarget::SvgPlan(request.clone())).unwrap()
        else {
            panic!("expected a capability plan");
        };
        assert_eq!(
            plan.required_capabilities()
                .contains(&RenderCapability::LayoutShoal),
            prefer
        );
        let expected = if prefer {
            legacy()
                .with_site_layout(LayoutBackend::Shoal)
                .build()
                .unwrap()
        } else {
            Renderer::parity_v12()
        };
        for make_target in [
            RenderTarget::LayoutJson,
            RenderTarget::LayoutSnapshot,
            RenderTarget::EdgeGeometryJson,
        ] {
            let target = make_target(request.clone());
            if !plan.is_ready() {
                assert!(
                    matches!(render(target), Err(RenderError::Svg(SvgError::MissingCapability { capability, .. })) if plan.missing_capabilities().contains(&capability))
                );
                continue;
            }
            let value = |output| match output {
                RenderOutput::LayoutJson(Some(layout)) => layout.layout()["layout"].clone(),
                RenderOutput::EdgeGeometryJson(Some(edges)) => serde_json::to_value(edges).unwrap(),
                _ => panic!("expected geometry"),
            };
            let control = make_target(expected.default_svg_request());
            assert_eq!(
                value(render(target).unwrap()),
                value(
                    expected
                        .render(RenderRequest::new(FLOW, control, OperationControl::new()))
                        .unwrap()
                )
            );
        }
        if cfg!(feature = "parity-svg") && plan.is_ready() {
            assert_eq!(
                renderer.render_svg(FLOW).unwrap().svg(),
                expected.render_svg(FLOW).unwrap().svg()
            );
        } else {
            assert!(matches!(
                renderer.render_svg(FLOW),
                Err(RenderError::Svg(SvgError::MissingCapability { .. }))
            ));
        }
    }
}

#[test]
fn presentation_engine_compatibility_drives_default_shoal_preference() {
    let v13_engine =
        merman::MermaidEngine::new().with_compatibility_policy(CompatibilityPolicy::Mermaid13);
    let renderer = Renderer::builder()
        .with_compatibility_policy(CompatibilityPolicy::Mermaid12)
        .build()
        .unwrap()
        .with_presentation_engine(v13_engine);
    assert!(renderer.default_svg_request().prefers_shoal_layout());

    let v12_engine =
        merman::MermaidEngine::new().with_compatibility_policy(CompatibilityPolicy::Mermaid12);
    let renderer = Renderer::builder()
        .with_compatibility_policy(CompatibilityPolicy::Mermaid13)
        .build()
        .unwrap()
        .with_presentation_engine(v12_engine);
    assert!(!renderer.default_svg_request().prefers_shoal_layout());
}

#[test]
fn mermaid12_native_draw_list_does_not_require_parity_svg() {
    let renderer = Renderer::builder()
        .with_compatibility_policy(CompatibilityPolicy::Mermaid12)
        .prefer_shoal_layout()
        .build()
        .unwrap();
    for source in [
        "---\nconfig:\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\nflowchart LR\nA --> B\nA --> C",
        PIE,
    ] {
        let mut request = renderer.default_draw_list_request();
        request.environment = request.environment.with_capability_policy(
            merman::svg::RenderCapabilityPolicy::unrestricted()
                .with_denied(RenderCapability::ParitySvg),
        );
        let output = renderer
            .render(RenderRequest::new(
                source,
                RenderTarget::DrawListJson(request),
                OperationControl::new(),
            ))
            .unwrap();
        assert!(matches!(output, RenderOutput::DrawListJson(Some(_))));
    }
}
