#[cfg(feature = "directive-config")]
#[test]
fn root_crate_reexports_directive_config_parsing_and_stripping() {
    use merman::directives::{
        DirectiveRecoveryMode, decode_directive, directive_blocks, parse_directives,
        strip_directives,
    };

    let source = "%%{init: {'theme': 'forest', 'flowchart': {'curve': 'basis'}}}%%\nflowchart TD\nA[开始] --> B[结束]\n";
    let blocks = directive_blocks(source, DirectiveRecoveryMode::Strict);
    assert_eq!(blocks.len(), 1);
    assert!(blocks[0].complete);

    let decoded = decode_directive(&source[blocks[0].raw.clone()]);
    assert!(decoded.error.is_none());
    let directive = decoded.directive.expect("init directive decoded");
    assert_eq!(directive.ty, "init");
    assert_eq!(
        directive
            .args
            .as_ref()
            .and_then(|v| v.get("theme"))
            .and_then(|v| v.as_str()),
        Some("forest")
    );

    let entries = parse_directives(source);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].directive.as_ref(), Some(&directive));

    let stripped = strip_directives(source);
    assert_eq!(stripped.trim_start(), "flowchart TD\nA[开始] --> B[结束]\n");
}

#[cfg(all(
    feature = "svg",
    feature = "diagram-flowchart",
    feature = "layout-dagre"
))]
#[test]
fn line_width_measurer_callback_widens_cjk_nodes_and_passes_all_23_ops() {
    use merman::svg::{
        HostTextMeasurementRequest, HostTextMeasurer, LineTextMeasurerAdapter, LineWidthFn,
        TextMeasurementOperation, TextMeasurementPhase, TextStyle, WrapMode,
        validate_host_text_measurement,
    };
    use merman::{Renderer, SvgRequest};

    // 1. Validate every operation in the 23-op host measurement protocol:
    // - SVG baseline-offset operations return Ok(None) so Merman's calibrated fallback handles
    //   formatted-text, middle, and hanging baselines accurately.
    // - All remaining 18 operations return Ok(Some(...)) passing protocol validation.
    let adapter = LineTextMeasurerAdapter::new(LineWidthFn(|text: &str, style: &TextStyle| {
        let units: f64 = text
            .chars()
            .map(|ch| if ch.is_ascii() { 0.6 } else { 1.4 })
            .sum();
        Some(units * style.font_size)
    }));
    let style = TextStyle {
        font_family: Some("Noto Sans CJK SC".to_owned()),
        font_size: 16.0,
        font_weight: None,
        font_style: None,
    };
    for op in TextMeasurementOperation::ALL {
        let req = HostTextMeasurementRequest {
            operation: op,
            phase: TextMeasurementPhase::Layout,
            text: "中文宽字符节点标签",
            style: &style,
            max_width: Some(200.0),
            wrap_mode: WrapMode::HtmlLike,
        };
        let outcome = adapter.measure(req).expect("adapter should not error");
        let is_baseline_offset = matches!(
            op,
            TextMeasurementOperation::CreateTextBBoxYOffset
                | TextMeasurementOperation::CreateTextMiddleBBoxYOffset
                | TextMeasurementOperation::RawBBoxYOffset
                | TextMeasurementOperation::RawMiddleBBoxYOffset
                | TextMeasurementOperation::RawHangingBBoxYOffset
        );
        if is_baseline_offset {
            assert!(
                outcome.is_none(),
                "baseline offset op {op:?} should defer to Merman's calibrated fallback"
            );
        } else {
            let result = outcome.unwrap_or_else(|| panic!("adapter should answer {op:?}"));
            validate_host_text_measurement(&req, &result)
                .unwrap_or_else(|err| panic!("op {op:?} failed validation: {err}"));
        }
    }

    // 1b. Verify whitespace preservation, NBSP non-empty HTML height, closing `</br>` breaks,
    // and invalid-value error reporting (Invalid vs Missing).
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen_cb = std::sync::Arc::clone(&seen);
    let probe_adapter =
        LineTextMeasurerAdapter::new(LineWidthFn(move |text: &str, _style: &TextStyle| {
            seen_cb.lock().unwrap().push(text.to_owned());
            Some(text.chars().count() as f64 * 10.0)
        }));
    for op in [
        TextMeasurementOperation::RawBBoxWidth,
        TextMeasurementOperation::TspanBBoxWidth,
    ] {
        let collapsed = probe_adapter
            .measure(HostTextMeasurementRequest {
                operation: op,
                phase: TextMeasurementPhase::SvgBBox,
                text: "A  B",
                style: &style,
                max_width: None,
                wrap_mode: WrapMode::SvgLike,
            })
            .unwrap()
            .unwrap();
        let preserved = probe_adapter
            .measure(HostTextMeasurementRequest {
                operation: op,
                phase: TextMeasurementPhase::SvgBBox,
                text: "A  B",
                style: &style,
                max_width: None,
                wrap_mode: WrapMode::HtmlLike,
            })
            .unwrap()
            .unwrap();
        let (
            merman::svg::HostTextMeasurement::Length(collapsed_w),
            merman::svg::HostTextMeasurement::Length(preserved_w),
        ) = (collapsed, preserved)
        else {
            panic!("expected Length measurements");
        };
        assert!(
            preserved_w > collapsed_w,
            "expected preserved whitespace width ({preserved_w}) > collapsed ({collapsed_w}) for {op:?}"
        );
    }
    let nbsp_height = probe_adapter
        .measure(HostTextMeasurementRequest {
            operation: TextMeasurementOperation::HtmlLineHeight,
            phase: TextMeasurementPhase::Wrap,
            text: "\u{00A0}",
            style: &style,
            max_width: None,
            wrap_mode: WrapMode::HtmlLike,
        })
        .unwrap()
        .unwrap();
    let merman::svg::HostTextMeasurement::Length(nbsp_h) = nbsp_height else {
        panic!("expected Length for HtmlLineHeight");
    };
    assert!(
        nbsp_h > 0.0,
        "NBSP line must not be collapsed as empty HTML line (got {nbsp_h})"
    );
    seen.lock().unwrap().clear();
    let _ = probe_adapter
        .measure(HostTextMeasurementRequest {
            operation: TextMeasurementOperation::SimpleBBoxWidth,
            phase: TextMeasurementPhase::SvgBBox,
            text: "A</br>B",
            style: &style,
            max_width: None,
            wrap_mode: WrapMode::SvgLike,
        })
        .unwrap()
        .unwrap();
    assert_eq!(seen.lock().unwrap().as_slice(), ["A B"]);

    let invalid_adapter =
        LineTextMeasurerAdapter::new(LineWidthFn(|_text: &str, _style: &TextStyle| {
            Some(f64::NAN)
        }));
    let err = invalid_adapter
        .measure(HostTextMeasurementRequest {
            operation: TextMeasurementOperation::ComputedLength,
            phase: TextMeasurementPhase::ComputedLength,
            text: "hello",
            style: &style,
            max_width: None,
            wrap_mode: WrapMode::SvgLike,
        })
        .expect_err("NaN line metric must report an Invalid error, not Ok(None)");
    assert!(err.message().contains("width"), "unexpected error: {err}");

    let invalid_renderer = Renderer::builder()
        .with_line_width_measurer(|_text, _style| Some(f64::NAN))
        .build()
        .expect("invalid-metric builder succeeds");
    let invalid_render = invalid_renderer
        .render_svg("flowchart LR\nA[Hi] --> B[Ok]\n")
        .expect("invalid host metric falls back safely");
    assert!(
        invalid_render
            .evidence()
            .measurement()
            .entries()
            .iter()
            .any(|entry| {
                entry.provenance().fallback_reason == Some(merman::svg::HostFallbackReason::Invalid)
            }),
        "expected RenderEvidence to classify NaN line metric as HostFallbackReason::Invalid"
    );

    // 2. Render flowcharts with CJK labels using deterministic defaults vs a custom wide CJK
    // shaper callback:
    // - In SVG text mode (`htmlLabels: false`), nodes do not wrap to a fixed CSS box width, so
    //   a wider CJK shaper directly expands node and diagram width.
    // - In default HTML label mode, a wider CJK shaper triggers earlier line wrapping and expands
    //   diagram height so wide CJK text is not clipped inside the foreignObject box.
    let svg_label_diagram = "%%{init: {'theme': 'default', 'look': 'classic', 'htmlLabels': false, 'flowchart': {'htmlLabels': false, 'wrappingWidth': 400}}}%%\nflowchart LR\nA[中文渲染引擎测试] --> B[完成]\n";
    let html_label_diagram = "flowchart LR\nA[中文渲染引擎] --> B[完成]\n";
    let default_renderer = Renderer::new();
    let default_svg_labels = default_renderer
        .render_svg(svg_label_diagram)
        .expect("default svg-label render succeeds");
    let default_html_labels = default_renderer
        .render_svg(html_label_diagram)
        .expect("default html-label render succeeds");

    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls_cb = std::sync::Arc::clone(&calls);
    // Simulate a wide CJK font (1.6em per CJK char) via the ergonomic closure builder.
    let wide_renderer = Renderer::builder()
        .with_line_width_measurer(move |text, style| {
            calls_cb.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let em: f64 = text
                .chars()
                .map(|ch| if ch.is_ascii() { 0.65 } else { 1.6 })
                .sum();
            Some(em * style.font_size)
        })
        .build()
        .expect("builder succeeds");
    let wide_svg_labels = wide_renderer
        .render_svg(svg_label_diagram)
        .expect("wide svg-label render succeeds");
    let wide_html_labels = wide_renderer
        .render_svg(html_label_diagram)
        .expect("wide html-label render succeeds");
    assert!(
        calls.load(std::sync::atomic::Ordering::Relaxed) > 0,
        "expected custom line width callback to be invoked during layout"
    );

    let parse_viewbox = |svg: &str| -> (f64, f64) {
        let marker = "viewBox=\"";
        let start = svg.find(marker).expect("viewBox attribute") + marker.len();
        let end = svg[start..].find('"').expect("closing quote") + start;
        let parts: Vec<f64> = svg[start..end]
            .split_whitespace()
            .map(|p| p.parse::<f64>().unwrap())
            .collect();
        (parts[2], parts[3])
    };

    let (default_svg_w, _) = parse_viewbox(default_svg_labels.svg());
    let (wide_svg_w, _) = parse_viewbox(wide_svg_labels.svg());
    assert!(
        wide_svg_w > default_svg_w + 40.0,
        "expected wide CJK measurer to expand SVG-label node width: wide={wide_svg_w}, default={default_svg_w}"
    );

    let (_, default_html_h) = parse_viewbox(default_html_labels.svg());
    let (_, wide_html_h) = parse_viewbox(wide_html_labels.svg());
    assert!(
        wide_html_h > default_html_h + 10.0,
        "expected wide CJK measurer to wrap HTML-label node taller: wide={wide_html_h}, default={default_html_h}"
    );

    // 3. Also verify per-request SvgEnvironment::with_line_text_measurer works cleanly.
    struct CustomShaper;
    impl merman::svg::LineTextMeasurer for CustomShaper {
        fn measure_line(
            &self,
            text: &str,
            style: &TextStyle,
        ) -> Option<merman::svg::LineTextMetrics> {
            if text.is_empty() {
                return None;
            }
            let width = text.chars().count() as f64 * style.font_size * 1.5;
            Some(
                merman::svg::LineTextMetrics::new(
                    width,
                    style.font_size * 0.88,
                    style.font_size * 0.22,
                )
                .with_line_height(style.font_size * 1.6),
            )
        }
    }
    let request = SvgRequest::default()
        .with_environment(merman::SvgEnvironment::default().with_line_text_measurer(CustomShaper));
    let custom_svg = default_renderer
        .render_svg_with(svg_label_diagram, request, merman::OperationControl::new())
        .expect("per-request line measurer succeeds");
    let (custom_w, _) = parse_viewbox(custom_svg.svg());
    assert!(
        custom_w > default_svg_w + 20.0,
        "expected custom LineTextMeasurer to expand diagram width: custom={custom_w}, default={default_svg_w}"
    );
}
