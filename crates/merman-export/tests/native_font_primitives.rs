#![cfg(feature = "native-fonts")]

use merman_export::{NativeFontContext, NativeFontError, NativeFontLimits, NativeFontOptions};
use merman_model::{OperationControl, OperationLedgerError, OperationPhase};
use merman_render::environment::{
    HostMeasurementResult, HostTextMeasurement, HostTextMeasurementRequest, HostTextMeasurer,
    MeasurementProfileId, RenderEnvironment, RenderSession, TextMeasurementOperation,
    TextMeasurementPhase, TextMeasurementPolicy, TextMeasurementProfileIdentity,
    TextMeasurementSource,
};
use merman_render::svg::SvgPipeline;
use merman_render::text::{TextMeasurer, TextStyle, WrapMode};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

fn font(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fonts")
        .join(name)
}

fn style(family: &str) -> TextStyle {
    TextStyle {
        font_family: Some(family.to_owned()),
        font_size: 31.0,
        font_weight: Some("400".to_owned()),
        font_style: Some("normal".to_owned()),
    }
}

fn context(files: &[&str]) -> NativeFontContext {
    files
        .iter()
        .fold(NativeFontOptions::default(), |options, file| {
            options.with_font_file(font(file))
        })
        .load(&OperationControl::new())
        .expect("explicit fixtures load")
}

fn request<'a>(text: &'a str, style: &'a TextStyle) -> HostTextMeasurementRequest<'a> {
    HostTextMeasurementRequest {
        operation: TextMeasurementOperation::CanvasMeasureTextWidth,
        phase: TextMeasurementPhase::ComputedLength,
        text,
        style,
        max_width: None,
        wrap_mode: WrapMode::SvgLike,
    }
}

fn advance(context: &NativeFontContext, label: &str, style: &TextStyle) -> f64 {
    match context
        .measure(request(label, style))
        .unwrap()
        .expect("covered label")
    {
        HostTextMeasurement::Length(width) => width,
        result => panic!("unexpected advance result: {result:?}"),
    }
}

fn probe(context: &NativeFontContext, label: &str, style: &TextStyle) -> usvg::Tree {
    let escaped = label
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let source = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="2048" height="512"><g font-family="{}" font-size="{}" font-style="{}" xml:space="preserve"><text id="left" x="100" y="100" text-anchor="start">{escaped}</text><text id="right" x="100" y="100" text-anchor="end">{escaped}</text></g></svg>"#,
        style.font_family.as_deref().unwrap(),
        style.font_size,
        style.font_style.as_deref().unwrap(),
    );
    let mut options = usvg::Options::default();
    let font_resolver = context.apply_to_usvg_options(&mut options);
    let resolvers = usvg::Resolvers {
        font: font_resolver.as_ref(),
        ..Default::default()
    };
    usvg::Tree::from_str(&source, &options, &resolvers).expect("independent export text")
}

fn svg_advance(tree: &usvg::Tree) -> f64 {
    let (Some(usvg::Node::Text(left)), Some(usvg::Node::Text(right))) =
        (tree.node_by_id("left"), tree.node_by_id("right"))
    else {
        panic!("text probes are retained");
    };
    f64::from(left.bounding_box().x() - right.bounding_box().x()).abs()
}

#[test]
fn zero_font_primitives_need_no_glyph_coverage_and_preserve_row_counts() {
    let context = context(&["Cousine-Regular.ttf"]).with_strict_glyph_coverage(true);
    let zero = TextStyle {
        font_size: 0.0,
        ..style("__missing_family__")
    };
    for operation in TextMeasurementOperation::ALL {
        for wrap_mode in [WrapMode::HtmlLike, WrapMode::SvgLike] {
            let measured = context
                .measure(HostTextMeasurementRequest {
                    operation,
                    phase: TextMeasurementPhase::SvgBBox,
                    text: "missing \u{10ffff}\nrow",
                    style: &zero,
                    max_width: Some(1.0),
                    wrap_mode,
                })
                .unwrap()
                .expect("zero glyphs do not require a font face");
            match measured {
                HostTextMeasurement::Length(value) => assert_eq!(value, 0.0, "{operation:?}"),
                HostTextMeasurement::HorizontalExtents { left, right } => {
                    assert_eq!((left, right), (0.0, 0.0), "{operation:?}");
                }
                HostTextMeasurement::Metrics(metrics)
                | HostTextMeasurement::WrappedWithRawWidth { metrics, .. } => {
                    assert_eq!((metrics.width, metrics.height), (0.0, 0.0), "{operation:?}");
                    assert!(
                        metrics.line_count > 0,
                        "zero height does not erase rows: {operation:?}"
                    );
                }
            }
        }
    }
    context.check().unwrap();
    assert!(context.selected_faces().is_empty());
    assert!(advance(&context, "AVA", &style("Cousine")) > 0.0);
    assert!(
        context
            .measure(request("\u{10ffff}", &style("Cousine")))
            .is_err(),
        "the positive-size missing-glyph control must still fail"
    );
}

#[test]
fn advance_matches_independent_export_for_kerning_nbsp_rtl_and_fallback_runs() {
    let context = context(&[
        "NotoSans-Latin-subset.ttf",
        "Cousine-Regular.ttf",
        "NotoSansSC-subset.ttf",
    ]);
    for (family, label) in [
        ("Noto Sans", "AVA"),
        ("Noto Sans", "fi"),
        ("Noto Sans", "AV\u{a0}"),
        ("Cousine", "אבגד"),
        ("Cousine", "A中V"),
        ("Cousine", "中中"),
    ] {
        let style = style(family);
        let tree = probe(&context, label, &style);
        let expected = svg_advance(&tree);
        let actual = advance(&context, label, &style);
        assert!(expected > 0.0, "nonzero reference advance: {label:?}");
        assert!(
            (actual - expected).abs() < 0.001,
            "{family}: {label:?}, native={actual}, export={expected}"
        );
    }
    assert!(
        context
            .selected_faces()
            .iter()
            .any(|face| face.contains("NotoSansSC"))
    );
    let style = style("Noto Sans");
    assert!(advance(&context, "AV\u{a0}", &style) > advance(&context, "AV", &style));
}

#[test]
fn proportional_advance_preserves_pair_kerning_instead_of_summing_glyph_widths() {
    let context = context(&["NotoSans-Latin-subset.ttf"]);
    let style = style("Noto Sans");
    let bytes = std::fs::read(font("NotoSans-Latin-subset.ttf")).unwrap();
    let hf_font = harfrust::Font::new(bytes, 0).unwrap();
    let units_per_em = hf_font.units_per_em();
    let mut buffer = harfrust::Buffer::new();
    buffer.push_str("AVA");
    buffer.guess_segment_properties();
    harfrust::shape(
        &harfrust::ShaperFont::new(&hf_font),
        &mut buffer,
        harfrust::ShapeOptions::new(),
    )
    .unwrap();
    let expected = buffer
        .glyph_positions()
        .iter()
        .map(|glyph| f64::from(glyph.x_advance))
        .sum::<f64>()
        * style.font_size
        / f64::from(units_per_em);
    let actual = advance(&context, "AVA", &style);
    let unkerned = advance(&context, "A", &style) * 2.0 + advance(&context, "V", &style);
    assert!(
        (actual - expected).abs() < 0.001,
        "native={actual}, shaped={expected}"
    );
    assert!(
        actual + 0.5 < unkerned,
        "fixture must exercise real pair kerning"
    );
}

#[test]
fn variable_weight_uses_css_normal_for_advance_and_ink() {
    use read_fonts::{FontRef, TableProvider};

    let fixture = include_bytes!("fonts/MermanVariableWeight.ttf");
    let face = FontRef::from_index(fixture, 0).unwrap();
    let axis = face
        .fvar()
        .unwrap()
        .axes()
        .unwrap()
        .iter()
        .find(|axis| axis.axis_tag() == read_fonts::types::Tag::new(b"wght"))
        .unwrap();
    assert_eq!(axis.default_value().to_f32(), 100.0);

    let context = context(&["MermanVariableWeight.ttf"]);
    let mut style = style("Merman Variable Weight");
    style.font_size = 32.0;
    let mut options = usvg::Options::default();
    let font_resolver = context.apply_to_usvg_options(&mut options);
    let resolvers = usvg::Resolvers {
        font: font_resolver.as_ref(),
        ..Default::default()
    };
    let geometry = |font_attributes: &str| {
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="100"><g font-family="Merman Variable Weight" font-size="32" {font_attributes}><text id="left" x="100" y="75">AV</text><text id="right" x="100" y="75" text-anchor="end">AV</text></g></svg>"#
        );
        let tree = usvg::Tree::from_str(&source, &options, &resolvers).unwrap();
        let Some(usvg::Node::Text(text)) = tree.node_by_id("left") else {
            panic!("variable font must produce a text node");
        };
        let weight = text.layouted()[0]
            .variations
            .iter()
            .find(|variation| variation.tag == *b"wght")
            .map(|variation| variation.value);
        (
            svg_advance(&tree),
            text.flattened().bounding_box().unwrap().width(),
            weight,
        )
    };

    let regular = geometry(r#"font-weight="400""#);
    assert_eq!(regular.2, Some(400.0));
    assert_eq!(regular, geometry(""));
    assert_eq!(regular, geometry(r#"font-variation-settings="'wght' 400""#));
    let thin = geometry(r#"font-weight="100""#);
    assert_eq!(
        thin,
        geometry(r#"font-weight="700" font-variation-settings="'wght' 100""#)
    );
    let bold = geometry(r#"font-weight="700""#);
    assert!(thin.0 < regular.0 && regular.0 < bold.0);
    assert!(thin.1 < regular.1 && regular.1 < bold.1);
    assert!((advance(&context, "AV", &style) - regular.0).abs() < 0.001);
}

#[test]
fn collection_index_is_used_for_measurement_and_export_face_selection() {
    let context = context(&["Cousine-test-collection.ttc"]);
    assert_eq!(context.face_count(), 2);
    let mut style = style("Cousine");
    style.font_style = Some("italic".to_owned());
    let tree = probe(&context, "AV", &style);
    let Some(usvg::Node::Text(text)) = tree.node_by_id("left") else {
        panic!("collection text survives export shaping");
    };
    for glyph in text
        .layouted()
        .iter()
        .flat_map(|span| &span.positioned_glyphs)
    {
        let data = tree.font(glyph.font).unwrap();
        assert_eq!(data.index, 1);
        let face = skrifa::FontRef::from_index(data.as_bytes(), data.index).unwrap();
        assert_eq!(
            skrifa::MetadataProvider::attributes(&face).style,
            skrifa::attribute::Style::Italic
        );
    }
    assert!((advance(&context, "AV", &style) - svg_advance(&tree)).abs() < 0.001);
    assert!(
        context
            .selected_faces()
            .iter()
            .any(|face| face == "Cousine-Italic#1")
    );
    assert!(matches!(
        NativeFontOptions::default()
            .with_font_file(font("Cousine-test-collection.ttc"))
            .with_limits(NativeFontLimits {
                max_faces: 1,
                ..Default::default()
            })
            .load(&OperationControl::new()),
        Err(NativeFontError::Limit {
            resource: "font-faces",
            actual: 2,
            limit: 1
        })
    ));
}

#[test]
fn active_measurement_control_observes_cancellation_after_successful_acquisition() {
    let acquisition = OperationControl::new();
    let context = NativeFontOptions::default()
        .with_font_file(font("Cousine-Regular.ttf"))
        .load(&acquisition)
        .unwrap();
    let active = OperationControl::new();
    active.cancel();
    assert!(
        context
            .measure_with_control(request("AV", &style("Cousine")), &active)
            .is_err()
    );
    assert!(matches!(
        active.terminal_checkpoint_at(OperationPhase::Layout),
        Err(OperationLedgerError::Cancelled(_))
    ));
    assert!(
        acquisition
            .terminal_checkpoint_at(OperationPhase::Layout)
            .is_ok()
    );
}

#[test]
fn exhausted_native_work_budget_is_latched_on_each_active_measurement_control() {
    let acquisition = OperationControl::new();
    let context = NativeFontOptions::default()
        .with_font_file(font("Cousine-Regular.ttf"))
        .with_limits(NativeFontLimits {
            max_measurements: 0,
            ..Default::default()
        })
        .load(&acquisition)
        .unwrap();
    for active in [OperationControl::new(), OperationControl::new()] {
        assert!(
            context
                .measure_with_control(request("AV", &style("Cousine")), &active)
                .is_err()
        );
        assert!(matches!(
            active.terminal_checkpoint_at(OperationPhase::Layout),
            Err(OperationLedgerError::ResourceLimitExceeded(error))
                if error.id == "native_font_measurements" && error.limit == 0 && error.requested == 1
        ));
    }
    let cancelled = OperationControl::new();
    cancelled.cancel();
    assert!(
        context
            .measure_with_control(request("AV", &style("Cousine")), &cancelled)
            .is_err()
    );
    assert!(matches!(
        cancelled.terminal_checkpoint_at(OperationPhase::Layout),
        Err(OperationLedgerError::Cancelled(_))
    ));
    assert!(
        acquisition
            .terminal_checkpoint_at(OperationPhase::Layout)
            .is_ok()
    );
}

#[test]
fn malformed_collection_directory_is_rejected_before_face_loading() {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "merman-malformed-collection-{}-{}.ttc",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    // The collection claims two faces, but its required offset directory is truncated.
    std::io::Write::write_all(&mut file, b"ttcf\0\x01\0\0\0\0\0\x02").unwrap();
    drop(file);
    let result = NativeFontOptions::default()
        .with_font_file(&path)
        .load(&OperationControl::new());
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(
        result,
        Err(NativeFontError::Source { .. }) | Err(NativeFontError::EmptyFontSet)
    ));
}

struct RecordingNativeHost {
    context: NativeFontContext,
    calls: Mutex<Vec<(TextMeasurementPhase, TextMeasurementOperation, String)>>,
}

impl HostTextMeasurer for RecordingNativeHost {
    fn measure(&self, _request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
        panic!("routed native requests must carry the active session control");
    }

    fn measure_with_control(
        &self,
        request: HostTextMeasurementRequest<'_>,
        control: &OperationControl,
    ) -> HostMeasurementResult {
        self.calls.lock().unwrap().push((
            request.phase,
            request.operation,
            request.text.to_owned(),
        ));
        self.context.measure_with_control(request, control)
    }
}

fn routed_context(context: &NativeFontContext) -> (RenderSession, Arc<RecordingNativeHost>) {
    let host = Arc::new(RecordingNativeHost {
        context: context.clone(),
        calls: Mutex::new(Vec::new()),
    });
    let identity = TextMeasurementProfileIdentity::new(
        MeasurementProfileId::new("test.native-decoded-html").unwrap(),
        "v1",
    )
    .unwrap();
    let session = RenderEnvironment::deterministic()
        .with_text_measurement_policy(TextMeasurementPolicy::host_display(
            identity,
            host.clone(),
            [
                TextMeasurementPhase::Wrap,
                TextMeasurementPhase::SvgBBox,
                TextMeasurementPhase::ComputedLength,
            ],
        ))
        .begin_session()
        .unwrap();
    (session, host)
}

#[test]
fn routed_decoded_html_candidates_match_native_export_without_label_normalization() {
    let context = context(&["Cousine-Regular.ttf"]);
    let style = TextStyle {
        font_size: 16.0,
        ..style("Cousine")
    };
    let (session, host) = routed_context(&context);
    let measurer = session.text_measurer(TextMeasurementPhase::SvgBBox);
    let candidates = [
        "a<br>b",
        "a  b",
        "a  b  ",
        "a\u{00ad}b",
        "alpha\u{00ad}beta",
    ];
    for candidate in candidates {
        let expected = svg_advance(&probe(&context, candidate, &style));
        let actual = measurer.measure_html_line_width_px(candidate, &style);
        assert!(
            (actual - expected).abs() < 0.001,
            "decoded candidate {candidate:?}: routed={actual}, drawn={expected}"
        );
    }
    assert_eq!(
        *host.calls.lock().unwrap(),
        candidates
            .map(|text| (
                TextMeasurementPhase::Wrap,
                TextMeasurementOperation::CanvasMeasureTextWidth,
                text.to_owned(),
            ))
            .to_vec(),
        "decoded candidates use the Wrap host even though Layout retains the built-in profile"
    );

    let wrapped = measurer.measure_wrapped("a<br>b", &style, None, WrapMode::HtmlLike);
    assert_eq!(wrapped.line_count, 2);
    assert!(
        (wrapped.width - svg_advance(&probe(&context, "a", &style))).abs() < 0.001,
        "complete labels must still normalize real breaks with max_width=None"
    );
    let report = session.text_measurement_report();
    assert!(report.entries().iter().all(|entry| {
        let provenance = entry.provenance();
        provenance.phase == TextMeasurementPhase::Wrap
            && provenance.source == TextMeasurementSource::Host
            && provenance.fallback_reason.is_none()
    }));
}

#[test]
fn native_html_fallback_routes_literal_markup_preserved_spaces_and_soft_hyphens() {
    fn drawn_lines(group: &usvg::Group, lines: &mut Vec<String>) {
        for node in group.children() {
            match node {
                usvg::Node::Text(text) => {
                    lines.push(text.chunks().iter().map(|chunk| chunk.text()).collect());
                }
                usvg::Node::Group(group) => drawn_lines(group, lines),
                _ => {}
            }
        }
    }

    let context = context(&["Cousine-Regular.ttf"]);
    let style = TextStyle {
        font_size: 16.0,
        ..style("Cousine")
    };
    for (html, candidate, fitting_text, expected_lines) in [
        ("a&amp;lt;br&amp;gt;b", "a<br>b", "a<br>b", vec!["a<br>b"]),
        (
            "a&amp;lt;br&amp;gt;b c",
            "a<br>b c",
            "a<br>b ",
            vec!["a<br>b ", "c"],
        ),
        ("a  b  ", "a  b  ", "a  b  ", vec!["a  b  "]),
        ("a  b  ", "a  b  ", "a  ", vec!["a  ", "b  "]),
        (
            "alpha&amp;shy;beta",
            "alpha\u{00ad}beta",
            "alpha\u{00ad}beta",
            vec!["alpha\u{00ad}beta"],
        ),
        (
            "alpha&amp;shy;beta",
            "alpha\u{00ad}beta",
            "alpha-",
            vec!["alpha-", "beta"],
        ),
        ("a<br/>b", "a", "a", vec!["a", "b"]),
    ] {
        let width = svg_advance(&probe(&context, fitting_text, &style)) + 0.5;
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200"><g font-family="Cousine" font-size="16"><foreignObject width="{width}" height="96"><div xmlns="http://www.w3.org/1999/xhtml" style="white-space:break-spaces;width:{width}px">{html}</div></foreignObject></g></svg>"#
        );
        let (session, host) = routed_context(&context);
        let svg = SvgPipeline::resvg_safe()
            .process_to_string(&source, &session)
            .expect("native HTML fallback completes through the controlled pipeline");
        assert!(!svg.contains("<foreignObject"));
        assert_eq!(
            svg.matches(r#"xml:space="preserve""#).count(),
            expected_lines.len()
        );
        let mut options = usvg::Options::default();
        let font_resolver = context.apply_to_usvg_options(&mut options);
        let resolvers = usvg::Resolvers {
            font: font_resolver.as_ref(),
            ..Default::default()
        };
        let tree = usvg::Tree::from_str(&svg, &options, &resolvers).unwrap();
        let mut lines = Vec::new();
        drawn_lines(tree.root(), &mut lines);
        assert_eq!(lines, expected_lines, "HTML={html:?}, width={width}");
        let calls = host.calls.lock().unwrap();
        assert!(calls.iter().any(|(_, operation, text)| *operation
            == TextMeasurementOperation::CanvasMeasureTextWidth
            && text == candidate));
        assert!(calls.iter().all(|(phase, operation, _)| {
            match operation {
                TextMeasurementOperation::CanvasMeasureTextWidth => {
                    *phase == TextMeasurementPhase::Wrap
                }
                TextMeasurementOperation::RawBBoxWidth
                | TextMeasurementOperation::RawBBoxHeight => {
                    *phase == TextMeasurementPhase::SvgBBox
                }
                _ => false,
            }
        }));
        for operation in [
            TextMeasurementOperation::RawBBoxWidth,
            TextMeasurementOperation::RawBBoxHeight,
        ] {
            let rows = calls
                .iter()
                .filter(|(_, actual, _)| *actual == operation)
                .map(|(_, _, text)| text.as_str())
                .collect::<Vec<_>>();
            assert_eq!(
                rows, expected_lines,
                "emitted SVG rows must be measured without reinterpreting HTML"
            );
        }
        if expected_lines == ["alpha-", "beta"] {
            assert!(
                calls.iter().any(|(_, _, text)| text == "alpha-"),
                "a selected SHY must measure the complete visible candidate"
            );
        }
        assert!(
            session
                .text_measurement_report()
                .entries()
                .iter()
                .all(|entry| { entry.provenance().source == TextMeasurementSource::Host })
        );
    }
}

#[test]
fn routed_prepared_svg_fragments_preserve_spaces_against_native_export() {
    let context = context(&["Cousine-Regular.ttf"]);
    let style = style("Cousine");
    let (session, _) = routed_context(&context);
    let measurer = session.text_measurer(TextMeasurementPhase::SvgBBox);
    for text in [" A  B ", "A<br/>B"] {
        let drawn = probe(&context, text, &style);
        let expected_advance = svg_advance(&drawn);
        let actual_advance = measurer.measure_svg_text_computed_length_px(text, &style);
        assert!(
            (actual_advance - expected_advance).abs() < 0.001,
            "prepared advance {text:?}: measured={actual_advance}, drawn={expected_advance}"
        );
        let Some(usvg::Node::Text(drawn_text)) = drawn.node_by_id("left") else {
            panic!("native export retains the text probe");
        };
        let expected_width = f64::from(drawn_text.bounding_box().width());
        let (left, right) = measurer.measure_svg_text_bbox_x(text, &style);
        assert!(
            (left + right - expected_width).abs() < 0.001,
            "prepared bbox {text:?}: measured={}, drawn={expected_width}",
            left + right
        );
    }
}

#[test]
fn native_html_line_height_keeps_literal_breaks_and_subpixel_sizes() {
    let context = context(&["Cousine-Regular.ttf"]);
    for font_size in [0.5, 16.0] {
        let style = TextStyle {
            font_size,
            ..style("Cousine")
        };
        for text in ["A<br>B", "A&amp;B", "AB", "", " \t\r\n", "\u{00a0}"] {
            let measured = context
                .measure(HostTextMeasurementRequest {
                    operation: TextMeasurementOperation::HtmlLineHeight,
                    phase: TextMeasurementPhase::Wrap,
                    text,
                    style: &style,
                    max_width: None,
                    wrap_mode: WrapMode::HtmlLike,
                })
                .unwrap()
                .expect("explicit native font covers literal text");
            let expected = if matches!(text, "" | " \t\r\n") {
                0.0
            } else {
                font_size * 1.5
            };
            assert!(matches!(measured, HostTextMeasurement::Length(height) if height == expected));
        }
    }
}
