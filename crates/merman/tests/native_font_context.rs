#![cfg(all(feature = "native-fonts", feature = "diagram-flowchart"))]

use merman::svg::export::{NativeFontLimits, NativeFontOptions};
use merman::{OperationControl, RenderRequest, RenderTarget, Renderer, SvgEnvironment, SvgRequest};

fn context(
    limits: NativeFontLimits,
    control: &OperationControl,
) -> merman::svg::export::NativeFontContext {
    NativeFontOptions::default()
        .with_font_file(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../merman-export/tests/fonts/Cousine-Regular.ttf"),
        )
        .with_limits(limits)
        .load(control)
        .unwrap()
}

mod result_font_diagnostics {
    use super::*;
    use merman::{PrepareSourceRequest, RenderEvidence, RenderOutput};

    const SOURCE: &str =
        "---\nconfig:\n  fontFamily: Cousine\n  htmlLabels: false\n---\nflowchart LR\nA[AVA]\n";

    fn evidence(output: &RenderOutput) -> &RenderEvidence {
        match output {
            RenderOutput::Svg(Some(output)) => output.evidence(),
            RenderOutput::Document(Some(document)) => document.evidence(),
            other => panic!("expected completed SVG or document, got {other:?}"),
        }
    }

    #[test]
    fn ordinary_and_prepared_svg_and_document_capture_only_selected_native_fonts() {
        let renderer = Renderer::new();
        let prepared = renderer
            .prepare_source(PrepareSourceRequest::new(SOURCE, OperationControl::new()))
            .unwrap()
            .unwrap();
        let context = context(Default::default(), &OperationControl::new());
        for native in [false, true] {
            let environment = if native {
                SvgEnvironment::deterministic()
                    .with_native_font_context(context.clone())
                    .unwrap()
            } else {
                SvgEnvironment::deterministic()
            };
            let request = SvgRequest {
                environment,
                ..Default::default()
            }
            .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity);
            for use_prepared in [false, true] {
                for document in [false, true] {
                    let target = if document {
                        RenderTarget::Document(request.clone())
                    } else {
                        RenderTarget::Svg(request.clone())
                    };
                    let output = if use_prepared {
                        renderer.render_prepared(&prepared, target, OperationControl::new())
                    } else {
                        renderer.render(RenderRequest::new(SOURCE, target, OperationControl::new()))
                    }
                    .unwrap();
                    let diagnostics: Option<&merman::NativeFontDiagnostics> =
                        evidence(&output).native_font_diagnostics();
                    if native {
                        let diagnostics = diagnostics.expect("native font snapshot is present");
                        assert_eq!(diagnostics.identity(), context.identity());
                        assert_eq!(diagnostics.selected_faces(), ["Cousine-Regular#0"]);
                    } else {
                        assert!(diagnostics.is_none());
                    }
                }
            }
        }
        assert!(context.selected_faces().is_empty());
    }

    #[test]
    fn separate_outputs_freeze_their_own_selected_faces() {
        let fonts =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../merman-export/tests/fonts");
        let context = NativeFontOptions::default()
            .with_font_file(fonts.join("Cousine-Regular.ttf"))
            .with_font_file(fonts.join("NotoSans-Latin-subset.ttf"))
            .load(&OperationControl::new())
            .unwrap();
        let request = SvgRequest {
            environment: SvgEnvironment::deterministic()
                .with_native_font_context(context.clone())
                .unwrap(),
            ..Default::default()
        }
        .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity);
        let renderer = Renderer::new();
        let first = renderer
            .render(RenderRequest::svg(
                SOURCE,
                OperationControl::new(),
                request.clone(),
            ))
            .unwrap();
        let first_snapshot = evidence(&first).clone();
        let source = SOURCE.replace("Cousine", "Noto Sans");
        let prepared = renderer
            .prepare_source(PrepareSourceRequest::new(&source, OperationControl::new()))
            .unwrap()
            .unwrap();
        let second = renderer
            .render_prepared(
                &prepared,
                RenderTarget::Document(request),
                OperationControl::new(),
            )
            .unwrap();
        let first_diagnostics = evidence(&first).native_font_diagnostics().unwrap();
        let second_diagnostics = evidence(&second).native_font_diagnostics().unwrap();
        assert_eq!(evidence(&first), &first_snapshot);
        assert_eq!(first_diagnostics.identity(), second_diagnostics.identity());
        assert_eq!(first_diagnostics.selected_faces(), ["Cousine-Regular#0"]);
        assert!(
            second_diagnostics
                .selected_faces()
                .iter()
                .any(|face| face.starts_with("NotoSans-")),
            "{second_diagnostics:?}"
        );
        assert!(
            second_diagnostics
                .selected_faces()
                .iter()
                .all(|face| !face.starts_with("Cousine-")),
            "{second_diagnostics:?}"
        );
        assert!(context.selected_faces().is_empty());
    }
}

#[test]
fn facade_replays_native_failure_without_poisoning_selected_font_assets() {
    let context = context(
        NativeFontLimits {
            max_label_bytes: 1,
            ..Default::default()
        },
        &OperationControl::new(),
    );
    let environment = SvgEnvironment::deterministic()
        .with_native_font_context(context.clone())
        .unwrap();
    let request = SvgRequest {
        environment,
        ..Default::default()
    }
    .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity);
    let output = Renderer::new().render(RenderRequest::new(
        "---\ntitle: Much too long\n---\nflowchart LR\nA-->B\n",
        RenderTarget::Svg(request),
        OperationControl::new(),
    ));
    let merman::RenderError::ResourceLimitExceeded(limit) = output.unwrap_err() else {
        panic!("expected a structured native font limit");
    };
    assert_eq!(limit.id, "native_font_label_bytes");
    assert_eq!(limit.maximum, 1);
    assert!(context.check().is_ok());
}

#[test]
fn facade_isolates_request_control_from_selected_font_assets() {
    for cancel_before_install in [false, true] {
        let control = OperationControl::new();
        let context = context(Default::default(), &control);
        if cancel_before_install {
            control.cancel();
        }
        let environment = SvgEnvironment::deterministic()
            .with_native_font_context(context)
            .unwrap();
        control.cancel();
        let output = Renderer::new().render(RenderRequest::new(
            "flowchart LR\nA-->B\n",
            RenderTarget::Svg(
                SvgRequest {
                    environment,
                    ..Default::default()
                }
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
            ),
            OperationControl::new(),
        ));
        assert!(
            output.is_ok(),
            "old font control must not cancel this request: {output:?}"
        );
    }
}

fn native_request() -> SvgRequest {
    SvgRequest {
        environment: SvgEnvironment::deterministic()
            .with_native_font_context(context(Default::default(), &OperationControl::new()))
            .unwrap(),
        ..Default::default()
    }
    .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity)
}

#[test]
fn native_fonts_reject_unmeasured_node_and_class_text_geometry() {
    for directive in [
        "style A letter-spacing:1rem",
        "style A word-spacing:calc(4px + 1px)",
        "style A text-transform:full-width",
        "style A white-space:nowrap",
        "classDef spaced letter-spacing:1rem\nclass A spaced",
    ] {
        let source = format!("flowchart LR\nA[Measured label]-->B\n{directive}\n");
        let result = Renderer::new().render(RenderRequest::new(
            &source,
            RenderTarget::Svg(native_request()),
            OperationControl::new(),
        ));
        let error = result.expect_err("unsupported typography must fail admission");
        assert!(error.to_string().contains("text geometry style"), "{error}");
    }
}

#[test]
fn layout_json_writer_checks_native_font_admission_before_emission() {
    let request = RenderRequest::layout_json(
        "%%{init: {\"htmlLabels\":false}}%%\nflowchart LR\nA[Measured label]-->B\nstyle A letter-spacing:4px\n",
        OperationControl::new(),
        native_request(),
    );
    let mut written = Vec::new();
    let error = Renderer::new()
        .write_layout_json(request, &mut written, false)
        .expect_err("unsupported typography must fail admission");
    assert!(matches!(error, merman::RenderError::NativeFont(_)));
    assert!(written.is_empty());
}

#[cfg(feature = "diagram-class")]
#[test]
#[cfg(feature = "parity-svg")]
fn native_class_rejects_relative_and_unsupported_theme_sizes() {
    for header in ["classDiagram", "classDiagram-v2"] {
        for size in [
            r#""2em""#,
            r#""150%""#,
            r#""large""#,
            r#""24""#,
            "24",
            r#""0px""#,
        ] {
            let source = format!(
                "%%{{init: {{\"themeVariables\":{{\"fontSize\":{size}}}}}}}%%\n{header}\nclass User\nUser --> Account : owns\n"
            );
            let error = Renderer::new()
                .render(RenderRequest::new(
                    &source,
                    RenderTarget::Svg(native_request()),
                    OperationControl::new(),
                ))
                .expect_err("Class layout/CSS size mismatch must fail native admission");
            assert!(
                error.to_string().contains("native Class"),
                "{header}, {size}: {error}"
            );
            assert!(
                error.to_string().contains("themeVariables.fontSize"),
                "{header}, {size}: {error}"
            );
            assert!(error.to_string().contains("deterministic"), "{error}");
            let compatibility = Renderer::new().render(RenderRequest::new(
                &source,
                RenderTarget::Svg(
                    SvgRequest::default()
                        .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
                ),
                OperationControl::new(),
            ));
            assert!(
                compatibility.is_ok(),
                "{header}, {size}: {:?}",
                compatibility.err()
            );
        }
    }
}

#[cfg(feature = "diagram-class")]
#[test]
fn native_class_admits_px_theme_size() {
    for header in ["classDiagram", "classDiagram-v2"] {
        let source = format!(
            "%%{{init: {{\"themeVariables\":{{\"fontSize\":\"24px\"}}}}}}%%\n{header}\nclass User\nUser --> Account : owns\n"
        );
        let result = Renderer::new().render(RenderRequest::new(
            &source,
            RenderTarget::Svg(native_request()),
            OperationControl::new(),
        ));
        assert!(result.is_ok(), "{header}: {:?}", result.err());
    }
}

#[test]
fn native_fonts_allow_paint_styles_and_property_names_inside_labels() {
    let source = "flowchart LR\nA[\"letter-spacing:4px and white-space:nowrap\"]-->B\nstyle A fill:#fff,stroke:#123456,stroke-width:2px\nclassDef painted color:red\nclass A painted\n";
    let result = Renderer::new().render(RenderRequest::new(
        source,
        RenderTarget::Svg(native_request()),
        OperationControl::new(),
    ));
    assert!(result.is_ok(), "{:?}", result.err());
}

#[test]
fn native_fonts_reject_effective_closed_subgraph_text_geometry() {
    for header in [
        "flowchart TD",
        #[cfg(feature = "diagram-swimlane")]
        "swimlane-beta TD",
    ] {
        let source = format!(
            "{header}\nsubgraph G[Measured]\nA[Measured node]\nend\nstyle G letter-spacing:4px\n"
        );
        let error = match Renderer::new().render(RenderRequest::svg(
            &source,
            OperationControl::new(),
            native_request(),
        )) {
            Err(error) => error,
            Ok(_) => panic!("{header}: native admission accepted effective text geometry"),
        };
        assert!(
            error
                .to_string()
                .contains("text geometry style `letter-spacing`"),
            "{header}: {error}"
        );
    }
}

#[cfg(feature = "diagram-state")]
#[test]
fn native_state_admission_ignores_overwritten_and_nested_style_statements() {
    for source in [
        "stateDiagram-v2\nA-->B\nstyle A word-spacing:2px\nstyle A fill:red\n",
        "stateDiagram-v2\nstate Outer {\nA-->B\nstyle A word-spacing:2px\n}\n",
    ] {
        let output = Renderer::new().render(RenderRequest::svg(
            source,
            OperationControl::new(),
            native_request(),
        ));
        assert!(output.is_ok(), "{source}: {:?}", output.err());
    }
}

#[test]
fn native_fonts_reject_css_injected_by_output_policy() {
    let mut request = native_request();
    request.pipeline = Some(
        merman::svg::SvgOutputPolicy {
            scoped_css: Some("text { letter-spacing: 4px; }".to_owned()),
            ..Default::default()
        }
        .pipeline(),
    );
    let result = Renderer::new().render(RenderRequest::new(
        "flowchart LR\nA[Measured label]-->B\n",
        RenderTarget::Svg(request),
        OperationControl::new(),
    ));
    let error = result.expect_err("post-layout CSS must fail native admission");
    assert!(error.to_string().contains("scoped CSS"), "{error}");
}

#[test]
fn deterministic_fonts_preserve_existing_custom_typography() {
    let result = Renderer::new().render(RenderRequest::new(
        "flowchart LR\nA[Measured label]-->B\nstyle A letter-spacing:4px\n",
        RenderTarget::Svg(
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
        ),
        OperationControl::new(),
    ));
    assert!(result.is_ok(), "{:?}", result.err());
}

#[cfg(any(
    feature = "diagram-class",
    feature = "diagram-er",
    feature = "diagram-state",
    feature = "diagram-requirement",
    feature = "diagram-usecase",
    feature = "diagram-agentflow"
))]
#[test]
fn native_fonts_check_other_families_structured_style_slots() {
    let sources = [
        #[cfg(feature = "diagram-class")]
        "classDiagram\nclass User\nstyle User word-spacing:2px\n",
        #[cfg(feature = "diagram-er")]
        "erDiagram\nCUSTOMER ||--o{ ORDER : places\nstyle CUSTOMER letter-spacing:2px\n",
        #[cfg(feature = "diagram-state")]
        "stateDiagram-v2\nA-->B\nclassDef spaced word-spacing:2px\nclass A spaced\n",
        #[cfg(feature = "diagram-requirement")]
        "requirementDiagram\nrequirement A {\n}\nstyle A letter-spacing:2px\n",
        #[cfg(feature = "diagram-usecase")]
        "usecase-beta\nactor User\nUser --> Login\nstyle Login word-spacing:2px\n",
        #[cfg(feature = "diagram-agentflow")]
        "agentflow-beta\nA[Measured label] --> B\nstyle A word-spacing:2px\n",
        #[cfg(feature = "diagram-agentflow")]
        "agentflow-beta\nA --> B\nclassDef spaced word-spacing:2px\nclass A spaced\n",
    ];
    for source in sources {
        let result = Renderer::new().render(RenderRequest::new(
            source,
            RenderTarget::Svg(native_request()),
            OperationControl::new(),
        ));
        let error = result.expect_err("unmeasured text geometry must fail admission");
        assert!(
            error.to_string().contains("text geometry style"),
            "{source}: {error}"
        );
    }
}

#[cfg(feature = "png")]
#[test]
#[cfg(feature = "parity-svg")]
fn native_binary_fonts_apply_the_same_typography_admission() {
    for (source, accepted) in [
        (
            "flowchart LR\nA[Measured label]-->B\nstyle A word-spacing:4px\n",
            true,
        ),
        (
            "flowchart LR\nA[\"fa:fa-home Measured label\"]-->B\nstyle A word-spacing:4px\n",
            false,
        ),
        (
            "flowchart LR\nA[Measured label]-->B\nstyle A fill:#fff,stroke:red\n",
            true,
        ),
    ] {
        let result = Renderer::new().render(RenderRequest::new(
            source,
            RenderTarget::Png(merman::PngRequest {
                svg: native_request(),
                options: Default::default(),
            }),
            OperationControl::new(),
        ));
        assert_eq!(result.is_ok(), accepted, "{:?}", result.err());
    }
    let mut request = native_request();
    request.pipeline = Some(
        merman::svg::SvgOutputPolicy {
            scoped_css: Some("text { text-transform: uppercase; }".to_owned()),
            ..Default::default()
        }
        .pipeline(),
    );
    let result = Renderer::new().render(RenderRequest::new(
        "flowchart LR\nA-->B\n",
        RenderTarget::Png(merman::PngRequest {
            svg: request,
            options: Default::default(),
        }),
        OperationControl::new(),
    ));
    assert!(result.err().unwrap().to_string().contains("scoped CSS"));
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
mod binary_context_contract {
    use super::*;
    use merman::svg::export::NativeFontContext;

    fn targets(svg: SvgRequest, painting: Option<NativeFontContext>) -> Vec<RenderTarget> {
        vec![
            #[cfg(feature = "png")]
            RenderTarget::Png(merman::PngRequest {
                svg: svg.clone(),
                options: merman::svg::export::RasterOptions {
                    font_context: painting.clone(),
                    ..Default::default()
                },
            }),
            #[cfg(feature = "jpeg")]
            RenderTarget::Jpeg(merman::JpegRequest {
                svg: svg.clone(),
                options: merman::svg::export::RasterOptions {
                    font_context: painting.clone(),
                    ..Default::default()
                },
            }),
            #[cfg(feature = "pdf")]
            RenderTarget::Pdf(merman::PdfRequest {
                svg: svg.clone(),
                options: merman::svg::export::PdfOptions {
                    font_context: painting.clone(),
                    ..Default::default()
                },
            }),
        ]
    }

    fn render(
        source: &str,
        target: RenderTarget,
    ) -> Result<merman::RenderOutput, Box<merman::RenderError>> {
        Renderer::new()
            .render(RenderRequest::new(source, target, OperationControl::new()))
            .map_err(Box::new)
    }

    #[test]
    fn different_contexts_are_rejected_even_for_the_same_font_bytes() {
        let measuring = context(Default::default(), &OperationControl::new());
        let painting = context(Default::default(), &OperationControl::new());
        assert_ne!(measuring, painting);
        let svg = SvgRequest {
            environment: SvgEnvironment::deterministic()
                .with_native_font_context(measuring)
                .unwrap(),
            ..Default::default()
        }
        .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity);
        for target in targets(svg, Some(painting)) {
            let error = render("flowchart LR\nA[Hello]", target).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("measurement and painting conflict"),
                "{error}"
            );
        }
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn painting_only_context_participates_in_native_measurement() {
        for mut target in targets(
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
            Some(context(
                NativeFontLimits {
                    max_label_bytes: 1,
                    ..Default::default()
                },
                &OperationControl::new(),
            )),
        ) {
            let painting = match &mut target {
                #[cfg(feature = "png")]
                RenderTarget::Png(request) => &mut request.options.font_context,
                #[cfg(feature = "jpeg")]
                RenderTarget::Jpeg(request) => &mut request.options.font_context,
                #[cfg(feature = "pdf")]
                RenderTarget::Pdf(request) => &mut request.options.font_context,
                _ => unreachable!("binary context test only creates binary targets"),
            };
            *painting = Some(
                painting
                    .as_ref()
                    .unwrap()
                    .for_operation(&OperationControl::new()),
            );
            let error = render("flowchart LR\nA[Long label]", target).unwrap_err();
            let merman::RenderError::ResourceLimitExceeded(limit) = *error else {
                panic!("expected active native measurement resource limit, got {error}");
            };
            assert_eq!(limit.id, "native_font_label_bytes");
            assert_eq!(limit.phase, "native-font-measurement");
            assert_eq!(limit.actual, 47);
            assert_eq!(limit.maximum, 1);
            assert_eq!(limit.cause, merman::ResourceLimitCause::Ceiling);
        }
    }

    #[test]
    fn painting_only_context_runs_typography_admission_before_layout() {
        for target in targets(
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
            Some(context(Default::default(), &OperationControl::new())),
        ) {
            let error =
                render("flowchart LR\nA[Hello]\nstyle A word-spacing:1rem", target).unwrap_err();
            assert!(error.to_string().contains("text geometry style"), "{error}");
        }
    }

    struct DecliningHost;

    impl merman::svg::HostTextMeasurer for DecliningHost {
        fn measure(
            &self,
            _: merman::svg::HostTextMeasurementRequest<'_>,
        ) -> merman::svg::HostMeasurementResult {
            panic!("conflicting host must not be invoked");
        }
    }

    #[test]
    fn painting_context_does_not_override_explicit_measurement_policies() {
        let identity = merman::svg::TextMeasurementProfileIdentity::new(
            merman::svg::MeasurementProfileId::new("merman.test-host").unwrap(),
            "test@1",
        )
        .unwrap();
        for policy in [
            merman::svg::TextMeasurementPolicy::host_display(
                identity,
                std::sync::Arc::new(DecliningHost),
                merman::svg::TextMeasurementPhase::ALL,
            ),
            merman::svg::TextMeasurementPolicy::deterministic(),
        ] {
            let painting = context(Default::default(), &OperationControl::new());
            for environment in [
                SvgEnvironment::deterministic().with_text_measurement_policy(policy.clone()),
                SvgEnvironment::deterministic()
                    .with_native_font_context(painting.clone())
                    .unwrap()
                    .with_text_measurement_policy(policy),
            ] {
                let svg = SvgRequest {
                    environment,
                    ..Default::default()
                }
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity);
                for target in targets(svg, Some(painting.clone())) {
                    let error = render("flowchart LR\nA[Hello]", target).unwrap_err();
                    assert!(
                        error
                            .to_string()
                            .contains("explicit text measurement policy"),
                        "{error}"
                    );
                }
            }
        }
    }

    #[test]
    fn shared_environment_and_painting_context_succeeds() {
        let context = context(Default::default(), &OperationControl::new());
        let svg = SvgRequest {
            environment: SvgEnvironment::deterministic()
                .with_native_font_context(context.clone())
                .unwrap(),
            ..Default::default()
        }
        .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity);
        for target in targets(svg, Some(context)) {
            let output = render("flowchart LR\nA[Hello]", target);
            assert!(output.is_ok(), "{:?}", output.err());
        }
    }

    #[test]
    fn painting_only_context_isolates_the_old_font_control() {
        let control = OperationControl::new();
        let context = context(Default::default(), &control);
        control.cancel();
        for target in targets(
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
            Some(context),
        ) {
            let output = render("flowchart LR\nA[Hello]", target);
            assert!(output.is_ok(), "{:?}", output.err());
        }
    }

    #[test]
    fn either_context_source_is_shared_with_the_other_stage() {
        let context = context(Default::default(), &OperationControl::new());
        let svg = SvgRequest {
            environment: SvgEnvironment::deterministic()
                .with_native_font_context(context.clone())
                .unwrap(),
            ..Default::default()
        }
        .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity);
        for target in targets(svg, None).into_iter().chain(targets(
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
            Some(context),
        )) {
            let output = render("flowchart LR\nA[Hello]", target);
            assert!(output.is_ok(), "{:?}", output.err());
        }
    }

    #[test]
    fn absent_context_keeps_compatibility_typography_admission() {
        for target in targets(
            SvgRequest::default()
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
            None,
        ) {
            let output = render("flowchart LR\nA[Hello]\nstyle A word-spacing:4px", target);
            if merman::svg::export::system_font_discovery_available() {
                assert!(output.is_ok(), "{:?}", output.err());
            } else {
                assert!(matches!(
                    output.map_err(|error| *error),
                    Err(merman::RenderError::Export(
                        merman::svg::export::ExportError::FontSourceUnavailable
                    ))
                ));
            }
        }
    }
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
mod document_context_contract {
    use super::*;
    use merman::svg::export::{ExportFontMode, NativeFontContext};

    const SOURCE: &str = "---\nconfig:\n  fontFamily: Cousine\n  htmlLabels: false\n---\nflowchart LR\nA[Measured and painted with Cousine]\n";

    fn document(environment: SvgEnvironment, source: &str) -> merman::RenderedDocument {
        document_with_control(environment, source, OperationControl::new())
    }

    fn document_with_control(
        environment: SvgEnvironment,
        source: &str,
        control: OperationControl,
    ) -> merman::RenderedDocument {
        let output = Renderer::new()
            .render(RenderRequest::document(
                source,
                control,
                SvgRequest {
                    environment,
                    ..Default::default()
                }
                .with_output_profile(merman::svg::SvgOutputProfile::MermaidV12Parity),
            ))
            .unwrap();
        let merman::RenderOutput::Document(Some(document)) = output else {
            panic!("expected a completed graphical document");
        };
        document
    }

    #[test]
    fn completed_document_exports_ignore_finished_render_control() {
        for cancelled in [true, false] {
            let control = OperationControl::new();
            let environment = SvgEnvironment::deterministic()
                .with_native_font_context(context(Default::default(), &OperationControl::new()))
                .unwrap();
            let document = document_with_control(environment, SOURCE, control.clone());
            if cancelled {
                control.cancel();
            } else {
                assert!(control.set_deadline(std::time::Duration::ZERO));
                assert!(control.checkpoint().is_err());
            }
            #[cfg(feature = "png")]
            document
                .export_png(&Default::default(), OperationControl::new())
                .expect("PNG export must use its own control");
            #[cfg(feature = "jpeg")]
            document
                .export_jpeg(&Default::default(), OperationControl::new())
                .expect("JPEG export must use its own control");
            #[cfg(feature = "pdf")]
            document
                .export_pdf(&Default::default(), OperationControl::new())
                .expect("PDF export must use its own control");
        }
    }

    #[test]
    fn cancelled_prepared_exports_do_not_poison_the_completed_document() {
        let environment = SvgEnvironment::deterministic()
            .with_native_font_context(context(Default::default(), &OperationControl::new()))
            .unwrap();
        let document = document(environment, SOURCE);
        #[cfg(feature = "png")]
        {
            let control = OperationControl::new();
            let prepared = document
                .prepare_png_export(&Default::default(), control.clone())
                .unwrap();
            control.cancel();
            assert!(matches!(
                prepared.encode(),
                Err(merman::RenderError::Cancelled(_))
            ));
            document
                .export_png(&Default::default(), OperationControl::new())
                .unwrap();
        }
        #[cfg(feature = "jpeg")]
        {
            let control = OperationControl::new();
            let prepared = document
                .prepare_jpeg_export(&Default::default(), control.clone())
                .unwrap();
            control.cancel();
            assert!(matches!(
                prepared.encode(),
                Err(merman::RenderError::Cancelled(_))
            ));
            document
                .export_jpeg(&Default::default(), OperationControl::new())
                .unwrap();
        }
        #[cfg(feature = "pdf")]
        {
            let control = OperationControl::new();
            let prepared = document
                .prepare_pdf_export(&Default::default(), control.clone())
                .unwrap();
            control.cancel();
            assert!(matches!(
                prepared.encode(),
                Err(merman::RenderError::Cancelled(_))
            ));
            document
                .export_pdf(&Default::default(), OperationControl::new())
                .unwrap();
        }
    }

    fn prepare_errors(
        document: &merman::RenderedDocument,
        painting: NativeFontContext,
        control: OperationControl,
    ) -> Vec<merman::RenderError> {
        vec![
            #[cfg(feature = "png")]
            document
                .prepare_png_export(
                    &merman::svg::export::RasterOptions::default()
                        .with_font_context(painting.clone()),
                    control.clone(),
                )
                .map(|_| ())
                .expect_err("PNG must reject a conflicting context"),
            #[cfg(feature = "jpeg")]
            document
                .prepare_jpeg_export(
                    &merman::svg::export::RasterOptions::default()
                        .with_font_context(painting.clone()),
                    control.clone(),
                )
                .map(|_| ())
                .expect_err("JPEG must reject a conflicting context"),
            #[cfg(feature = "pdf")]
            document
                .prepare_pdf_export(
                    &merman::svg::export::PdfOptions::default().with_font_context(painting.clone()),
                    control.clone(),
                )
                .map(|_| ())
                .expect_err("PDF must reject a conflicting context"),
        ]
    }

    #[test]
    fn default_document_exports_inherit_the_exact_native_painting_context() {
        let context = context(Default::default(), &OperationControl::new());
        let document = document(
            SvgEnvironment::deterministic()
                .with_native_font_context(context.clone())
                .unwrap(),
            SOURCE,
        );
        let svg = document.svg().to_owned();
        let evidence = document.evidence().clone();
        assert_eq!(
            evidence
                .native_font_diagnostics()
                .expect("document keeps the completed measurement snapshot")
                .selected_faces(),
            ["Cousine-Regular#0"]
        );

        #[cfg(feature = "png")]
        {
            let inherited = document
                .prepare_png_export(&Default::default(), OperationControl::new())
                .unwrap();
            assert_eq!(
                inherited.export_report().fonts().source_mode(),
                ExportFontMode::NativeContext
            );
            assert!(!inherited.export_report().fonts().unresolved_font_request());
            let actual = inherited.encode().unwrap();
            let options =
                merman::svg::export::RasterOptions::default().with_font_context(context.clone());
            let explicit = document
                .export_png(&options, OperationControl::new())
                .unwrap();
            let expected =
                merman::svg::export::svg_to_png(document.sealed_svg(), &options).unwrap();
            assert_eq!(actual.bytes(), expected);
            assert_eq!(actual.bytes(), explicit.bytes());
            assert_eq!(actual.evidence(), &evidence);
        }
        #[cfg(feature = "jpeg")]
        {
            let inherited = document
                .prepare_jpeg_export(&Default::default(), OperationControl::new())
                .unwrap();
            assert_eq!(
                inherited.export_report().fonts().source_mode(),
                ExportFontMode::NativeContext
            );
            assert!(!inherited.export_report().fonts().unresolved_font_request());
            let actual = inherited.encode().unwrap();
            let options =
                merman::svg::export::RasterOptions::default().with_font_context(context.clone());
            let explicit = document
                .export_jpeg(&options, OperationControl::new())
                .unwrap();
            let expected =
                merman::svg::export::svg_to_jpeg(document.sealed_svg(), &options).unwrap();
            assert_eq!(actual.bytes(), expected);
            assert_eq!(actual.bytes(), explicit.bytes());
            assert_eq!(actual.evidence(), &evidence);
        }
        #[cfg(feature = "pdf")]
        {
            let inherited = document
                .prepare_pdf_export(&Default::default(), OperationControl::new())
                .unwrap();
            assert_eq!(
                inherited.export_report().fonts().source_mode(),
                ExportFontMode::NativeContext
            );
            assert!(!inherited.export_report().fonts().unresolved_font_request());
            let actual = inherited.encode().unwrap();
            let options =
                merman::svg::export::PdfOptions::default().with_font_context(context.clone());
            let explicit = document
                .export_pdf(&options, OperationControl::new())
                .unwrap();
            let expected =
                merman::svg::export::svg_to_pdf_with_options(document.sealed_svg(), &options)
                    .unwrap();
            assert_eq!(actual.bytes(), expected);
            assert_eq!(actual.bytes(), explicit.bytes());
            assert_eq!(actual.evidence(), &evidence);
        }
        assert_eq!(document.svg(), svg);
        assert_eq!(document.evidence(), &evidence);
    }

    #[test]
    fn completed_document_rejects_independent_native_contexts_before_export() {
        let measuring = context(Default::default(), &OperationControl::new());
        let document = document(
            SvgEnvironment::deterministic()
                .with_native_font_context(measuring.clone())
                .unwrap(),
            SOURCE,
        );
        for painting in [
            context(Default::default(), &OperationControl::new()),
            measuring.for_operation(&OperationControl::new()),
        ] {
            assert_ne!(painting, measuring);
            for error in prepare_errors(&document, painting, OperationControl::new()) {
                assert!(
                    error
                        .to_string()
                        .contains("measurement and painting conflict"),
                    "{error}"
                );
            }
        }
    }

    #[test]
    fn completed_document_cannot_add_native_measurement_or_bypass_typography_admission() {
        let source = "flowchart LR\nA[Compatible typography]\nstyle A word-spacing:4px\n";
        for environment in [
            SvgEnvironment::deterministic(),
            SvgEnvironment::deterministic()
                .with_text_measurement_policy(merman::svg::TextMeasurementPolicy::deterministic()),
        ] {
            let document = document(environment, source);
            for error in prepare_errors(
                &document,
                context(Default::default(), &OperationControl::new()),
                OperationControl::new(),
            ) {
                assert!(
                    error
                        .to_string()
                        .contains("cannot be added to a completed document"),
                    "{error}"
                );
            }
            let exports = [
                #[cfg(feature = "png")]
                document
                    .prepare_png_export(&Default::default(), OperationControl::new())
                    .map(|export| export.export_report().fonts().source_mode()),
                #[cfg(feature = "jpeg")]
                document
                    .prepare_jpeg_export(&Default::default(), OperationControl::new())
                    .map(|export| export.export_report().fonts().source_mode()),
                #[cfg(feature = "pdf")]
                document
                    .prepare_pdf_export(&Default::default(), OperationControl::new())
                    .map(|export| export.export_report().fonts().source_mode()),
            ];
            for export in exports {
                if merman::svg::export::system_font_discovery_available() {
                    assert_ne!(export.unwrap(), ExportFontMode::NativeContext);
                } else {
                    assert!(matches!(
                        export,
                        Err(merman::RenderError::Export(
                            merman::svg::export::ExportError::FontSourceUnavailable
                        ))
                    ));
                }
            }
        }
    }

    #[test]
    fn document_export_cancellation_precedes_native_context_conflict() {
        let document = document(SvgEnvironment::deterministic(), SOURCE);
        let control = OperationControl::new();
        control.cancel();
        for error in prepare_errors(
            &document,
            context(Default::default(), &OperationControl::new()),
            control,
        ) {
            assert!(
                matches!(error, merman::RenderError::Cancelled(_)),
                "{error}"
            );
        }
    }
}
