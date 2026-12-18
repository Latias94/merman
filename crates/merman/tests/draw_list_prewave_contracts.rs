#[cfg(feature = "native-compact")]
#[allow(unused_imports)]
use super::native_compact_contracts as contracts;

#[cfg(all(feature = "svg", feature = "diagram-railroad"))]
mod railroad_budget {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use merman::svg::{
        HostMeasurementResult, HostTextMeasurement, HostTextMeasurementRequest, HostTextMeasurer,
        MeasurementProfileId, RenderResourcePolicy, ResourceLimitId, TextMeasurementPhase,
        TextMeasurementPolicy, TextMeasurementProfileIdentity, TextMeasurementResultKind,
        TextMetrics,
    };
    use merman::{
        CancelReason, OperationControl, RenderError, RenderRequest, Renderer, SvgEnvironment,
        SvgRequest,
    };

    const RAILROAD_DEEP: &str = "railroad-beta\ntitle \"Expr Grammar\"\nExpr = choice(nonterminal(\"Term\"), sequence(nonterminal(\"Term\"), terminal(\"+\"), nonterminal(\"Expr\")), sequence(nonterminal(\"Term\"), terminal(\"-\"), nonterminal(\"Expr\"))) ;\nTerm = sequence(nonterminal(\"Factor\"), zeroOrMore(sequence(choice(terminal(\"*\"), terminal(\"/\")), nonterminal(\"Factor\")))) ;\nFactor = choice(terminal(\"num\"), sequence(terminal(\"(\"), nonterminal(\"Expr\"), terminal(\")\"))) ;\n";

    struct CountingMeasurer {
        calls: AtomicUsize,
        cancel_on_call: Option<(usize, OperationControl)>,
    }

    impl CountingMeasurer {
        fn counting() -> Arc<Self> {
            Arc::new(Self {
                calls: AtomicUsize::new(0),
                cancel_on_call: None,
            })
        }

        fn cancelling_at(call: usize, control: OperationControl) -> Arc<Self> {
            Arc::new(Self {
                calls: AtomicUsize::new(0),
                cancel_on_call: Some((call, control)),
            })
        }

        fn env(self: &Arc<Self>) -> SvgEnvironment {
            SvgEnvironment::deterministic().with_text_measurement_policy(
                TextMeasurementPolicy::host_display(
                    TextMeasurementProfileIdentity::new(
                        MeasurementProfileId::new("test.railroad-counter").unwrap(),
                        "1",
                    )
                    .unwrap(),
                    Arc::clone(self) as Arc<dyn HostTextMeasurer>,
                    TextMeasurementPhase::ALL,
                ),
            )
        }
    }

    impl HostTextMeasurer for CountingMeasurer {
        fn measure(&self, request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
            let count = self.calls.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some((trigger, control)) = &self.cancel_on_call
                && count >= *trigger
            {
                control.cancel();
            }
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

    #[test]
    fn railroad_enforces_caller_work_budget_mid_layout_cancel_and_zero_emit_remeasure() {
        let renderer = Renderer::new();

        // 1. Layout-only preparation (`RenderRequest::layout_json`) enforces caller work budget
        // directly during Railroad layout before Emit is ever entered.
        let tight_layout = RenderResourcePolicy::default()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 3)
            .unwrap();
        let layout_err = renderer
            .render(RenderRequest::layout_json(
                RAILROAD_DEEP,
                OperationControl::new(),
                SvgRequest::default().with_environment(
                    SvgEnvironment::deterministic().with_resource_policy(tight_layout),
                ),
            ))
            .expect_err("tight work budget must fail railroad layout-only preparation");
        assert!(
            matches!(
                layout_err,
                RenderError::ResourceLimitExceeded(ref report)
                    if report.id == "max_layout_work_units" && report.phase == "layout_model"
            ),
            "expected Layout MaxLayoutWorkUnits error, got {layout_err:?}"
        );

        // 2. Layout-only preparation succeeds with normal budget and records measurement count.
        let layout_measurer = CountingMeasurer::counting();
        renderer
            .render(RenderRequest::layout_json(
                RAILROAD_DEEP,
                OperationControl::new(),
                SvgRequest::default().with_environment(layout_measurer.env()),
            ))
            .expect("layout-only railroad preparation should succeed");
        let layout_calls = layout_measurer.calls.load(Ordering::Relaxed);
        assert!(layout_calls > 0, "railroad layout must measure rule labels");

        // 3. Full SVG render reuses PreparedRailroadRender definitions and performs ZERO
        // additional text measurements during Emit.
        let render_measurer = CountingMeasurer::counting();
        let svg = renderer
            .render_svg_with(
                RAILROAD_DEEP,
                SvgRequest::default().with_environment(render_measurer.env()),
                OperationControl::new(),
            )
            .expect("full railroad render should succeed");
        assert!(svg.svg().contains("<svg"));
        assert_eq!(
            render_measurer.calls.load(Ordering::Relaxed),
            layout_calls,
            "prepared railroad SVG emission must not re-measure text"
        );

        // 4. Cancellation triggered mid-layout inside a text measurement callback stops Railroad
        // preparation promptly with CancelReason::Requested.
        let mid_cancel = OperationControl::new();
        let cancel_measurer = CountingMeasurer::cancelling_at(2, mid_cancel.clone());
        let cancel_err = renderer
            .render_svg_with(
                RAILROAD_DEEP,
                SvgRequest::default().with_environment(cancel_measurer.env()),
                mid_cancel,
            )
            .expect_err("mid-layout cancellation must abort railroad preparation");
        assert!(
            matches!(
                cancel_err,
                RenderError::Cancelled(ref report) if report.reason == CancelReason::Requested
            ),
            "expected Requested cancellation, got {cancel_err:?}"
        );
        assert!(
            cancel_measurer.calls.load(Ordering::Relaxed) < layout_calls,
            "mid-layout cancellation should stop before completing all measurements ({} vs {layout_calls})",
            cancel_measurer.calls.load(Ordering::Relaxed)
        );
    }
}

#[cfg(all(feature = "native-compact", feature = "diagram-packet"))]
#[cfg(any(
    feature = "parity-svg",
    all(feature = "bundled-fonts", any(feature = "png", feature = "pdf"))
))]
mod packet_contracts {
    use super::contracts;
    use merman::{Renderer, SvgEnvironment, SvgRequest};

    const PACKET: &str = "packet-beta\ntitle Transport header\n0-3: \"Flags\"\n4-15: \"Payload length\"\n16-31: \"Checksum\"\n";
    const PACKET_UNSUPPORTED_LOOK: &str =
        "---\nconfig:\n  look: handDrawn\n---\npacket-beta\n0-7: \"Header\"\n";

    fn deterministic_request() -> SvgRequest {
        SvgRequest::default().with_environment(SvgEnvironment::deterministic())
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn packet_honors_per_output_target_svg_and_document_contracts() {
        let renderer = Renderer::new();
        contracts::assert_standalone_compact_and_auto_supported(
            &renderer,
            PACKET,
            deterministic_request(),
        );
        contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
            &renderer,
            PACKET_UNSUPPORTED_LOOK,
            deterministic_request(),
        );
        contracts::assert_rendered_document_rejects_explicit_compact(
            &renderer,
            PACKET,
            deterministic_request(),
        );
        contracts::assert_auto_preserves_untrusted_css_and_cancellation(
            &renderer,
            PACKET,
            deterministic_request(),
        );
    }

    #[cfg(all(feature = "png", feature = "bundled-fonts"))]
    #[test]
    fn packet_png_matches_independent_parity_and_honors_sealed_fallbacks() {
        let renderer = Renderer::new();
        let request = contracts::deterministic_bundled_svg_request();
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            PACKET,
            request.clone(),
            0.05,
        );
        contracts::png_checks::assert_png_fallbacks(&renderer, PACKET, request);
    }

    #[cfg(all(feature = "pdf", feature = "bundled-fonts"))]
    #[test]
    fn packet_pdf_hits_direct_paint_with_valid_page_box() {
        let renderer = Renderer::new();
        contracts::pdf_checks::assert_direct_pdf_and_page_box(
            &renderer,
            PACKET,
            contracts::deterministic_bundled_svg_request(),
        );
    }
}
