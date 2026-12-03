#![cfg(feature = "diagram-sequence")]

#[allow(dead_code)]
mod common;

use common::legacy_init_theme_compat_engine;
use merman_core::{MermaidEngine, ParseOptions};
use merman_model::presentation::{PresentationDiagram, RenderSemanticModel};
use merman_render::environment::{
    HostFallbackReason, HostMeasurementResult, HostTextMeasurement, HostTextMeasurementError,
    HostTextMeasurementRequest, HostTextMeasurer, MeasurementProfileId, RenderEnvironment,
    TextMeasurementOperation, TextMeasurementPhase, TextMeasurementPolicy, TextMeasurementProfile,
    TextMeasurementProfileIdentity, TextMeasurementReport, TextMeasurementRoute,
    TextMeasurementSource,
};
use merman_render::family;
use merman_render::model::{LayoutEdge, SequenceDiagramLayout};
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use merman_render::text::{DeterministicTextMeasurer, TextMeasurer, TextMetrics, WrapMode};
use merman_render::{
    Error, LayoutOptions, RenderResourcePolicy, ResourceLimitCause, ResourceLimitId,
    ResourceLimitPhase,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordedSequenceMeasurement {
    text: String,
    operation: TextMeasurementOperation,
    phase: TextMeasurementPhase,
    font_family: Option<String>,
    font_size_bits: u64,
    font_weight: Option<String>,
    font_style: Option<String>,
    max_width_bits: Option<u64>,
    wrap_mode: WrapMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordedSequenceOutcome {
    Host,
    Missing,
    Error,
}

#[derive(Debug, Clone)]
struct RecordedSequenceExchange {
    request: RecordedSequenceMeasurement,
    outcome: RecordedSequenceOutcome,
}

#[derive(Debug, Clone, Copy, Default)]
enum SequenceHostResponse {
    #[default]
    Missing,
    StatefulMetrics,
    WeightSensitiveMetrics,
    EntitySensitiveMetrics,
    Error,
}

#[derive(Default)]
struct RecordingSequenceHost {
    exchanges: Mutex<Vec<RecordedSequenceExchange>>,
    response: SequenceHostResponse,
    response_index: AtomicUsize,
}

impl RecordingSequenceHost {
    fn new(response: SequenceHostResponse) -> Self {
        Self {
            response,
            ..Self::default()
        }
    }

    fn snapshot(&self) -> Vec<RecordedSequenceExchange> {
        self.exchanges
            .lock()
            .expect("Sequence host exchanges lock")
            .clone()
    }
}

impl HostTextMeasurer for RecordingSequenceHost {
    fn measure(&self, request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
        let recorded = RecordedSequenceMeasurement {
            text: request.text.to_string(),
            operation: request.operation,
            phase: request.phase,
            font_family: request.style.font_family.clone(),
            font_size_bits: request.style.font_size.to_bits(),
            font_weight: request.style.font_weight.clone(),
            font_style: request.style.font_style.clone(),
            max_width_bits: request.max_width.map(f64::to_bits),
            wrap_mode: request.wrap_mode,
        };
        let result = match self.response {
            SequenceHostResponse::StatefulMetrics
                if request.operation
                    == TextMeasurementOperation::MermaidCalculateTextDimensions
                    && request.text.starts_with("probe-") =>
            {
                let response_index = self.response_index.fetch_add(1, Ordering::Relaxed);
                Ok(Some(HostTextMeasurement::Metrics(TextMetrics {
                    width: 320.0 + response_index as f64,
                    height: 24.0,
                    line_count: 1,
                })))
            }
            SequenceHostResponse::WeightSensitiveMetrics if request.text.starts_with("probe-") => {
                let advance = if request.style.font_weight.as_deref() == Some("700") {
                    20.0
                } else {
                    8.0
                };
                Ok(Some(HostTextMeasurement::Metrics(TextMetrics {
                    width: request.text.len() as f64 * advance,
                    height: 24.0,
                    line_count: 1,
                })))
            }
            SequenceHostResponse::EntitySensitiveMetrics => {
                let bold = request.style.font_weight.as_deref() == Some("700");
                let width = match request.text {
                    "😀" => 40.0,
                    "&#128512;" => 90.0,
                    "\u{200b}" => 0.0,
                    text => text.chars().count() as f64 * 8.0,
                };
                let width = width * if bold { 2.0 } else { 1.0 };
                let height = if bold { 17.0 } else { 9.0 };
                Ok(Some(match request.operation {
                    TextMeasurementOperation::RawBBoxWidth
                    | TextMeasurementOperation::TspanBBoxWidth => {
                        HostTextMeasurement::Length(width)
                    }
                    TextMeasurementOperation::RawBBoxHeight
                    | TextMeasurementOperation::TspanBBoxHeight => {
                        HostTextMeasurement::Length(height)
                    }
                    _ => HostTextMeasurement::Metrics(TextMetrics {
                        width,
                        height,
                        line_count: 1,
                    }),
                }))
            }
            SequenceHostResponse::Error => Err(HostTextMeasurementError::new(
                "recorded Sequence host failure",
            )),
            _ => Ok(None),
        };
        let outcome = match &result {
            Ok(Some(_)) => RecordedSequenceOutcome::Host,
            Ok(None) => RecordedSequenceOutcome::Missing,
            Err(_) => RecordedSequenceOutcome::Error,
        };
        self.exchanges
            .lock()
            .expect("Sequence host exchanges lock")
            .push(RecordedSequenceExchange {
                request: recorded,
                outcome,
            });
        result
    }
}

struct SequenceRenderObservation {
    svg: String,
    report: TextMeasurementReport,
}

struct SequenceHostObservation {
    render: SequenceRenderObservation,
    requests: Vec<RecordedSequenceMeasurement>,
    outcomes: Vec<RecordedSequenceOutcome>,
    routes: [TextMeasurementRoute; 4],
    stateful_response_count: usize,
}

type SequenceMeasurementReportKey = (
    TextMeasurementPhase,
    TextMeasurementOperation,
    TextMeasurementSource,
    TextMeasurementProfileIdentity,
    Option<HostFallbackReason>,
);

fn render_sequence_with_environment(
    source: &str,
    environment: &RenderEnvironment,
) -> SequenceRenderObservation {
    let session = environment.begin_session().expect("begin Sequence session");
    let parsed = parse_sequence_for_render(&MermaidEngine::new(), source);
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
        .expect("prepare Sequence artifact");
    let rendered = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .expect("render Sequence artifact");
    let (svg, family_report) = rendered.into_completion().into_output_and_report();
    SequenceRenderObservation {
        svg,
        report: family_report.session_report().measurement().clone(),
    }
}

fn try_render_sequence_svg_with_resource_policy(
    source: &str,
    resource_policy: RenderResourcePolicy,
) -> merman_render::Result<String> {
    let session = RenderEnvironment::deterministic()
        .with_resource_policy(resource_policy)
        .begin_session()
        .expect("begin Sequence resource-bound session");
    let parsed = parse_sequence_for_render(&MermaidEngine::new(), source);
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)?;
    let rendered =
        artifact.render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())?;
    Ok(rendered.svg().to_owned())
}

#[test]
fn sequence_family_svg_accepts_exact_max_svg_bytes_and_rejects_one_byte_less() {
    let source = r#"sequenceDiagram
participant A as Alice
participant B as Bob
Note over A,B: bounded family-level note
A->>B: hello
"#;
    let baseline = try_render_sequence_svg_with_resource_policy(
        source,
        RenderResourcePolicy::unbounded_for_trusted_input(),
    )
    .expect("render the unbounded Sequence baseline");
    let exact_bytes = baseline.len();
    assert!(
        exact_bytes > 1,
        "Sequence fixture must emit a non-empty SVG"
    );

    let exact_policy = RenderResourcePolicy::unbounded_for_trusted_input()
        .with_limit(ResourceLimitId::MaxSvgBytes, exact_bytes)
        .expect("valid exact Sequence SVG byte ceiling");
    let exact = try_render_sequence_svg_with_resource_policy(source, exact_policy)
        .expect("the exact Sequence family SVG byte ceiling must succeed");
    assert_eq!(exact.as_bytes(), baseline.as_bytes());

    let below_exact = exact_bytes - 1;
    let below_policy = RenderResourcePolicy::unbounded_for_trusted_input()
        .with_limit(ResourceLimitId::MaxSvgBytes, below_exact)
        .expect("valid below-exact Sequence SVG byte ceiling");
    let error = try_render_sequence_svg_with_resource_policy(source, below_policy)
        .expect_err("one byte below the Sequence family SVG size must fail");
    let merman_render::Error::ResourceLimitExceeded(limit) = error else {
        panic!("expected Sequence MaxSvgBytes rejection, got {error}");
    };
    assert_eq!(limit.cause, ResourceLimitCause::Ceiling);
    assert_eq!(limit.phase, ResourceLimitPhase::SvgOutput);
    assert_eq!(limit.limit, ResourceLimitId::MaxSvgBytes.as_str());
    assert_eq!(limit.max, below_exact);
    assert!(limit.actual > limit.max);
    assert!(limit.explicit_overrides.iter().any(|resource_override| {
        resource_override.id == ResourceLimitId::MaxSvgBytes
            && resource_override.value == below_exact
    }));
}

fn render_sequence_with_host_environment(
    source: &str,
    response: SequenceHostResponse,
    profile_id: &str,
    environment: RenderEnvironment,
) -> SequenceHostObservation {
    let host = Arc::new(RecordingSequenceHost::new(response));
    let identity = TextMeasurementProfileIdentity::new(
        MeasurementProfileId::new(profile_id).expect("valid profile id"),
        "1",
    )
    .expect("valid profile identity");
    let policy =
        TextMeasurementPolicy::host_display(identity, host.clone(), TextMeasurementPhase::ALL);
    let routes = TextMeasurementPhase::ALL.map(|phase| policy.route(phase));
    let environment = environment.with_text_measurement_policy(policy);
    let render = render_sequence_with_environment(source, &environment);
    let exchanges = host.snapshot();
    let mut requests = Vec::with_capacity(exchanges.len());
    let mut outcomes = Vec::with_capacity(exchanges.len());
    for exchange in exchanges {
        requests.push(exchange.request);
        outcomes.push(exchange.outcome);
    }
    let observation = SequenceHostObservation {
        render,
        requests,
        outcomes,
        routes,
        stateful_response_count: host.response_index.load(Ordering::Relaxed),
    };
    assert_sequence_host_report_matches_trace(&observation);
    observation
}

fn assert_sequence_host_report_matches_trace(observation: &SequenceHostObservation) {
    assert_eq!(observation.requests.len(), observation.outcomes.len());

    let mut expected: HashMap<SequenceMeasurementReportKey, u64> = HashMap::new();
    for (request, outcome) in observation.requests.iter().zip(&observation.outcomes) {
        let route = observation
            .routes
            .iter()
            .find(|route| route.phase == request.phase)
            .expect("measurement route for recorded Sequence phase");
        assert_eq!(route.primary_source, TextMeasurementSource::Host);
        let (source, identity, fallback_reason) = match outcome {
            RecordedSequenceOutcome::Host => {
                (TextMeasurementSource::Host, route.primary.clone(), None)
            }
            RecordedSequenceOutcome::Missing => (
                TextMeasurementSource::Profile,
                route
                    .fallback
                    .clone()
                    .expect("host measurement route fallback identity"),
                Some(HostFallbackReason::Missing),
            ),
            RecordedSequenceOutcome::Error => (
                TextMeasurementSource::Profile,
                route
                    .fallback
                    .clone()
                    .expect("host measurement route fallback identity"),
                Some(HostFallbackReason::Error),
            ),
        };
        *expected
            .entry((
                request.phase,
                request.operation,
                source,
                identity,
                fallback_reason,
            ))
            .or_insert(0) += 1;
    }

    let mut actual: HashMap<SequenceMeasurementReportKey, u64> = HashMap::new();
    for entry in observation.render.report.entries() {
        let provenance = entry.provenance();
        *actual
            .entry((
                provenance.phase,
                provenance.operation,
                provenance.source,
                provenance.identity.clone(),
                provenance.fallback_reason,
            ))
            .or_insert(0) += entry.count();
    }

    assert_eq!(
        actual, expected,
        "the Sequence measurement report must reconcile every traced phase, operation, source, identity, fallback reason, and count"
    );
}

fn normalized_measurement_counts(
    report: &TextMeasurementReport,
) -> HashMap<(TextMeasurementPhase, TextMeasurementOperation), u64> {
    let mut counts = HashMap::new();
    for entry in report.entries() {
        let provenance = entry.provenance();
        *counts
            .entry((provenance.phase, provenance.operation))
            .or_insert(0) += entry.count();
    }
    counts
}

fn measurement_operation_count(
    report: &TextMeasurementReport,
    operation: TextMeasurementOperation,
) -> u64 {
    report
        .entries()
        .iter()
        .filter(|entry| entry.provenance().operation == operation)
        .map(|entry| entry.count())
        .sum()
}

fn assert_sequence_probe_message_trace(requests: &[RecordedSequenceMeasurement]) {
    let message_requests = requests
        .iter()
        .filter(|request| {
            request.text.starts_with("probe-")
                && request.operation == TextMeasurementOperation::MermaidCalculateTextDimensions
        })
        .collect::<Vec<_>>();
    let expected_probe_pairs = [
        // Actor-spacing scan.
        "probe-loop-message",
        "probe-alt-message",
        "probe-opt-message",
        "probe-rect-message",
        // Layout-time control-block bounds.
        "probe-loop-message",
        "probe-alt-message",
        "probe-opt-message",
        // Main message horizontal and vertical geometry.
        "probe-loop-message",
        "probe-loop-message",
        "probe-alt-message",
        "probe-alt-message",
        "probe-opt-message",
        "probe-opt-message",
        "probe-rect-message",
        "probe-rect-message",
        // SVG control-block width reconstruction.
        "probe-loop-message",
        "probe-alt-message",
        "probe-opt-message",
    ];
    assert_eq!(
        message_requests.len(),
        expected_probe_pairs.len() * 2,
        "host routes must retain every actor-spacing, block-bound, geometry, and SVG reconstruction callback"
    );
    let configured_family = message_requests[1].font_family.as_deref();
    assert_ne!(configured_family, Some("sans-serif"));
    for (pair, expected_text) in message_requests
        .as_chunks::<2>()
        .0
        .iter()
        .zip(expected_probe_pairs)
    {
        assert_eq!(pair[0].text, expected_text);
        assert_eq!(pair[1].text, expected_text);
        assert_eq!(
            pair[0].operation,
            TextMeasurementOperation::MermaidCalculateTextDimensions
        );
        assert_eq!(
            pair[1].operation,
            TextMeasurementOperation::MermaidCalculateTextDimensions
        );
        assert_eq!(pair[0].phase, TextMeasurementPhase::SvgBBox);
        assert_eq!(pair[1].phase, TextMeasurementPhase::SvgBBox);
        assert_eq!(pair[0].font_family.as_deref(), Some("sans-serif"));
        assert_eq!(pair[1].font_family.as_deref(), configured_family);
        assert_eq!(pair[0].font_size_bits, pair[1].font_size_bits);
        assert_eq!(pair[0].font_weight, pair[1].font_weight);
        assert_eq!(pair[0].font_style, pair[1].font_style);
        assert_eq!(pair[0].max_width_bits, None);
        assert_eq!(pair[1].max_width_bits, None);
        assert_eq!(pair[0].wrap_mode, WrapMode::SvgLike);
        assert_eq!(pair[1].wrap_mode, WrapMode::SvgLike);
    }
}

fn assert_sequence_shape_does_not_reuse_ordinary_message_metrics(
    case_name: &str,
    source: &str,
    expected_request_fragment: &str,
    builtin_environment: RenderEnvironment,
    host_environment: RenderEnvironment,
) {
    let builtin = render_sequence_with_environment(source, &builtin_environment);
    let host = render_sequence_with_host_environment(
        source,
        SequenceHostResponse::Missing,
        &format!("test.sequence-sidecar-non-reused-{case_name}"),
        host_environment,
    );

    assert_eq!(
        host.render.svg, builtin.svg,
        "the {case_name} host fallback must preserve built-in Sequence geometry"
    );
    assert_eq!(
        normalized_measurement_counts(&host.render.report),
        normalized_measurement_counts(&builtin.report),
        "the {case_name} path must not reuse ordinary-message sidecar metrics"
    );
    assert!(
        host.requests
            .iter()
            .any(|request| request.text.contains(expected_request_fragment)),
        "the {case_name} fixture must exercise the intended label through the host trace"
    );
    assert_eq!(
        host.render
            .report
            .entries()
            .iter()
            .map(|entry| entry.count())
            .sum::<u64>(),
        host.requests.len() as u64,
        "the {case_name} report must account for every host callback"
    );
}

fn render_prepared_sequence_after_release(
    source: &'static str,
    environment: RenderEnvironment,
    prepared: Sender<()>,
    release: Receiver<()>,
) -> SequenceRenderObservation {
    let session = environment.begin_session().expect("begin Sequence session");
    let parsed = parse_sequence_for_render(&MermaidEngine::new(), source);
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
        .expect("prepare Sequence artifact");

    prepared
        .send(())
        .expect("report prepared Sequence artifact");
    release.recv().expect("release prepared Sequence artifact");

    let rendered = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .expect("render Sequence artifact");
    let (svg, family_report) = rendered.into_completion().into_output_and_report();
    SequenceRenderObservation {
        svg,
        report: family_report.session_report().measurement().clone(),
    }
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn parse_sequence_for_render(engine: &MermaidEngine, text: &str) -> PresentationDiagram {
    engine
        .parse_diagram_for_render_model_sync(text, ParseOptions::default())
        .expect("parse ok")
        .expect("diagram detected")
        .into_presentation()
}

#[test]
fn sequence_relative_note_keyword_prefixes_render_complete_participants() {
    for name in ["left office", "right office"] {
        let source = format!(
            "sequenceDiagram\nA->>+{name}: start\n{name}-->>-A: done\nnote left of A: actual note\n"
        );
        let observation =
            render_sequence_with_environment(&source, &RenderEnvironment::deterministic());
        let document = roxmltree::Document::parse(&observation.svg).unwrap();
        for text in [name, "start", "done", "actual note"] {
            assert!(
                document
                    .descendants()
                    .filter(|node| node.is_text())
                    .filter_map(|node| node.text())
                    .any(|value| value == text),
                "{text}: {}",
                observation.svg
            );
        }
    }
}

fn inline_style_value<'a>(style: &'a str, property: &str) -> Option<&'a str> {
    style.split(';').find_map(|declaration| {
        let (name, value) = declaration.split_once(':')?;
        if !name.trim().eq_ignore_ascii_case(property) {
            return None;
        }
        let value = value.trim();
        let value = value.strip_suffix("!important").unwrap_or(value).trim();
        Some(
            value
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'))
                .unwrap_or(value),
        )
    })
}

fn assert_sequence_role_text_style(
    document: &roxmltree::Document<'_>,
    class_name: &str,
    text_fragment: &str,
    family: &str,
    size: &str,
    weight: &str,
    style: &str,
) {
    let text = document
        .descendants()
        .find(|node| {
            node.has_tag_name("text")
                && node.attribute("class").is_some_and(|classes| {
                    classes
                        .split_ascii_whitespace()
                        .any(|class| class == class_name)
                })
                && node
                    .descendants()
                    .filter(|descendant| descendant.is_text())
                    .filter_map(|descendant| descendant.text())
                    .any(|text| text.contains(text_fragment))
        })
        .unwrap_or_else(|| panic!("missing {class_name} text containing {text_fragment:?}"));
    let inline = text.attribute("style").expect("role text inline style");
    assert_eq!(inline_style_value(inline, "font-family"), Some(family));
    assert_eq!(inline_style_value(inline, "font-size"), Some(size));
    assert_eq!(inline_style_value(inline, "font-weight"), Some(weight));
    assert_eq!(inline_style_value(inline, "font-style"), Some(style));
}

fn layout_sequence_from_environment(
    text: &str,
    environment: &RenderEnvironment,
) -> SequenceDiagramLayout {
    let parsed = parse_sequence_for_render(&MermaidEngine::new(), text);
    let session = environment.begin_session().unwrap();
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
        .expect("typed Sequence layout");
    let projection = artifact.layout_json().expect("Sequence layout projection");
    serde_json::from_value(projection["layout"]["SequenceDiagram"].clone())
        .expect("Sequence layout")
}

fn extract_self_closing_tags<'a>(s: &'a str, tag_name: &str) -> Vec<&'a str> {
    let needle = format!("<{tag_name}");
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(pos) = s[i..].find(&needle) {
        let start = i + pos;
        let Some(end_rel) = s[start..].find("/>") else {
            break;
        };
        let end = start + end_rel + 2;
        out.push(&s[start..end]);
        i = end;
    }
    out
}

fn extract_paired_tags<'a>(s: &'a str, tag_name: &str) -> Vec<&'a str> {
    let needle = format!("<{tag_name}");
    let closing = format!("</{tag_name}>");
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(pos) = s[i..].find(&needle) {
        let start = i + pos;
        let Some(end_rel) = s[start..].find(&closing) else {
            break;
        };
        let end = start + end_rel + closing.len();
        out.push(&s[start..end]);
        i = end;
    }
    out
}

fn text_rows_by_class(svg: &str, class_name: &str) -> Vec<String> {
    let document = roxmltree::Document::parse(svg).expect("valid Sequence SVG");
    document
        .descendants()
        .filter(|node| {
            node.is_element()
                && node.tag_name().name() == "text"
                && node.attribute("class").is_some_and(|classes| {
                    classes.split_whitespace().any(|class| class == class_name)
                })
        })
        .map(|node| {
            node.descendants()
                .filter(|descendant| descendant.is_text())
                .filter_map(|descendant| descendant.text())
                .collect::<String>()
        })
        .collect()
}

fn attr_f64(tag: &str, name: &str) -> Option<f64> {
    let needle = format!(r#"{name}=""#);
    let i = tag.find(&needle)? + needle.len();
    let rest = &tag[i..];
    let end = rest.find('"')?;
    rest[..end].parse::<f64>().ok()
}

fn root_view_box_and_max_width(svg: &str) -> ([f64; 4], f64) {
    let document = roxmltree::Document::parse(svg).expect("valid Sequence SVG");
    let root = document.root_element();
    assert_eq!(root.tag_name().name(), "svg", "expected SVG root element");

    let values = root
        .attribute("viewBox")
        .expect("Sequence root viewBox")
        .split_whitespace()
        .map(|part| part.parse::<f64>().expect("numeric viewBox component"))
        .collect::<Vec<_>>();
    let view_box: [f64; 4] = values
        .try_into()
        .unwrap_or_else(|values: Vec<f64>| panic!("expected four viewBox values: {values:?}"));

    let max_width = root
        .attribute("style")
        .expect("Sequence root style")
        .split(';')
        .map(str::trim)
        .find_map(|declaration| declaration.strip_prefix("max-width:"))
        .map(str::trim)
        .and_then(|value| value.strip_suffix("px"))
        .and_then(|value| value.parse::<f64>().ok())
        .expect("numeric Sequence root max-width");

    (view_box, max_width)
}

fn sequence_number_x(svg: &str, number: &str) -> f64 {
    extract_paired_tags(svg, "text")
        .into_iter()
        .find(|tag| {
            tag.contains(r#"class="sequenceNumber""#) && tag.ends_with(&format!(">{number}</text>"))
        })
        .and_then(|tag| attr_f64(tag, "x"))
        .unwrap_or_else(|| panic!("missing sequence number {number}: {svg}"))
}

fn render_sequence_svg_from_fixture(fixture: &str) -> String {
    let path = workspace_root()
        .join("fixtures")
        .join("sequence")
        .join(fixture);
    let text = std::fs::read_to_string(&path).expect("fixture");
    render_sequence_svg_from_text(&text)
}

fn render_sequence_svg_from_fixture_with_options(
    fixture: &str,
    options: &SvgRenderOptions,
) -> String {
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let path = workspace_root()
        .join("fixtures")
        .join("sequence")
        .join(fixture);
    let text = std::fs::read_to_string(&path).expect("fixture");
    let parsed = parse_sequence_for_render(&MermaidEngine::new(), &text);
    let artifact = family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .expect("prepare Sequence artifact");

    artifact
        .render_svg(options, &SvgDebugOptions::default())
        .expect("render Sequence artifact")
        .svg()
        .to_string()
}

fn sequence_layout_json_from_fixture(fixture: &str) -> merman_model::ManagedJson {
    let session = RenderEnvironment::deterministic().begin_session().unwrap();
    let path = workspace_root()
        .join("fixtures")
        .join("sequence")
        .join(fixture);
    let text = std::fs::read_to_string(&path).expect("fixture");
    let parsed = parse_sequence_for_render(&MermaidEngine::new(), &text);

    family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
        .expect("prepare Sequence artifact")
        .layout_json()
        .expect("project Sequence layout JSON")
}

fn render_sequence_svg_from_text(text: &str) -> String {
    render_sequence_svg_from_text_with_options(text, &SvgRenderOptions::default())
}

fn render_sequence_svg_from_text_with_options(text: &str, options: &SvgRenderOptions) -> String {
    let engine = MermaidEngine::new();
    let session = RenderEnvironment::deterministic()
        .with_text_measurement_policy(TextMeasurementPolicy::deterministic())
        .begin_session()
        .unwrap();
    let parsed = parse_sequence_for_render(&engine, text);
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
        .expect("prepare Sequence artifact");

    artifact
        .render_svg(options, &SvgDebugOptions::default())
        .expect("render Sequence artifact")
        .svg()
        .to_string()
}

fn render_sequence_svg_from_text_with_engine(engine: MermaidEngine, text: &str) -> String {
    let session = RenderEnvironment::deterministic()
        .with_text_measurement_policy(TextMeasurementPolicy::deterministic())
        .begin_session()
        .unwrap();
    let parsed = parse_sequence_for_render(&engine, text);
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
        .expect("prepare Sequence artifact");

    artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .expect("render Sequence artifact")
        .svg()
        .to_string()
}

fn sequence_control_frame_x(svg: &str, label: &str) -> (f64, f64) {
    let document = roxmltree::Document::parse(svg).expect("valid Sequence SVG");
    let group = document
        .descendants()
        .find(|node| {
            node.is_element()
                && node.tag_name().name() == "g"
                && node.attribute("data-et") == Some("control-structure")
                && node
                    .descendants()
                    .filter(|descendant| descendant.is_text())
                    .filter_map(|descendant| descendant.text())
                    .any(|text| text.contains(label))
        })
        .unwrap_or_else(|| panic!("missing control structure {label:?}: {svg}"));

    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    for line in group.children().filter(|node| {
        node.is_element()
            && node.tag_name().name() == "line"
            && node.attribute("class") == Some("loopLine")
            && node.attribute("style").is_none()
    }) {
        let x1 = line
            .attribute("x1")
            .and_then(|value| value.parse::<f64>().ok())
            .expect("numeric frame x1");
        let x2 = line
            .attribute("x2")
            .and_then(|value| value.parse::<f64>().ok())
            .expect("numeric frame x2");
        min_x = min_x.min(x1).min(x2);
        max_x = max_x.max(x1).max(x2);
    }
    assert!(
        min_x.is_finite() && max_x.is_finite(),
        "control structure {label:?} has no frame lines: {svg}"
    );
    (min_x, max_x)
}

#[test]
fn sequence_root_id_is_safe_for_direct_css_selectors() {
    for raw_id in ["a.b", "a:b"] {
        let svg = render_sequence_svg_from_text_with_options(
            "sequenceDiagram\nparticipant A\nparticipant B\nA->>B: hello\n",
            &SvgRenderOptions {
                diagram_id: Some(raw_id.to_string()),
                ..SvgRenderOptions::default()
            },
        );

        assert!(svg.contains(r#"id="a-b""#), "{raw_id}: {svg}");
        assert!(svg.contains("<style>#a-b{"), "{raw_id}: {svg}");
        assert!(!svg.contains(&format!("#{raw_id}{{")), "{raw_id}: {svg}");
    }
}

#[test]
fn sequence_large_diagram_id_preflight_counts_dynamic_message_references() {
    fn render_with_limit(text: &str, diagram_id: &str, maximum: usize) -> Result<String, Error> {
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, maximum)
            .unwrap();
        let session = RenderEnvironment::deterministic()
            .with_resource_policy(policy)
            .with_text_measurement_policy(TextMeasurementPolicy::deterministic())
            .begin_session()
            .unwrap();
        let parsed = parse_sequence_for_render(&MermaidEngine::new(), text);
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
            .expect("prepare Sequence artifact");
        artifact
            .render_svg(
                &SvgRenderOptions {
                    diagram_id: Some(diagram_id.to_string()),
                    ..SvgRenderOptions::default()
                },
                &SvgDebugOptions::default(),
            )
            .map(|rendered| rendered.svg().to_string())
    }

    let diagram_id = "diagram".repeat(128);
    let base = "sequenceDiagram\nparticipant A\nparticipant B\n";
    let options = SvgRenderOptions {
        diagram_id: Some(diagram_id.clone()),
        ..SvgRenderOptions::default()
    };
    let base_svg = render_sequence_svg_from_text_with_options(base, &options);
    let base_occurrences = base_svg.matches(&diagram_id).count();
    assert!(
        base_occurrences > 0,
        "base Sequence SVG must use the diagram ID"
    );

    let message_count = 96usize;
    let mut messages = String::from(base);
    messages.push_str("autonumber\n");
    for _ in 0..message_count {
        messages.push_str("A->>B: hello\n");
    }
    let fanout_ceiling = base_svg.len();
    let base_at_ceiling = render_with_limit(base, &diagram_id, fanout_ceiling)
        .expect("base input must succeed under the dynamic-reference ceiling");
    assert_eq!(base_at_ceiling, base_svg);
    let Error::ResourceLimitExceeded(fanout) =
        render_with_limit(&messages, &diagram_id, fanout_ceiling)
            .expect_err("message ID fanout must exceed the successful base SVG ceiling")
    else {
        panic!("expected dynamic diagram-ID projection error");
    };
    assert_eq!(fanout.cause, ResourceLimitCause::Ceiling);
    assert_eq!(fanout.phase, ResourceLimitPhase::SvgOutput);
    assert_eq!(fanout.limit, ResourceLimitId::MaxSvgBytes.as_str());
    assert!(
        fanout.actual > fanout_ceiling,
        "message references must increase the projected SVG bytes beyond the successful base ceiling: {fanout:?}"
    );
    assert_eq!(fanout.max, fanout_ceiling);

    let full_svg = render_sequence_svg_from_text_with_options(&messages, &options);
    let exact_bytes = full_svg.len();
    let exact = render_with_limit(&messages, &diagram_id, exact_bytes)
        .expect("exact final SVG byte ceiling must succeed");
    assert_eq!(exact, full_svg);

    let Error::ResourceLimitExceeded(n_minus_one) = render_with_limit(
        &messages,
        &diagram_id,
        exact_bytes.checked_sub(1).expect("non-empty Sequence SVG"),
    )
    .expect_err("N-1 final SVG byte ceiling must fail") else {
        panic!("expected N-1 SVG byte projection error");
    };
    assert_eq!(n_minus_one.cause, ResourceLimitCause::Ceiling);
    assert_eq!(n_minus_one.phase, ResourceLimitPhase::SvgOutput);
    assert_eq!(n_minus_one.limit, ResourceLimitId::MaxSvgBytes.as_str());
    assert_eq!(n_minus_one.actual, exact_bytes);
    assert_eq!(n_minus_one.max, exact_bytes - 1);
}

#[test]
fn sequence_half_arrows_use_the_mermaid_11_16_marker_and_line_class_table() {
    let svg = render_sequence_svg_from_text(
        r#"sequenceDiagram
participant A
participant B
A-|\B: solid top
A-|/B: solid bottom
A-\\B: stick top
A-//B: stick bottom
A--|\B: dotted solid top
A--|/B: dotted solid bottom
A--\\B: dotted stick top
A--//B: dotted stick bottom
A/|-B: reverse solid top
A\|-B: reverse solid bottom
A//-B: reverse stick top
A\\-B: reverse stick bottom
A/|--B: dotted reverse solid top
A\|--B: dotted reverse solid bottom
A//--B: dotted reverse stick top
A\\--B: dotted reverse stick bottom
"#,
    );
    let document = roxmltree::Document::parse(&svg).expect("valid Sequence half-arrow SVG");
    let expected = [
        (0, "messageLine0", None, Some("solidTopArrowHead")),
        (1, "messageLine0", None, Some("solidBottomArrowHead")),
        (2, "messageLine0", None, Some("stickTopArrowHead")),
        (3, "messageLine0", None, Some("stickBottomArrowHead")),
        (4, "messageLine1", None, Some("solidTopArrowHead")),
        (5, "messageLine1", None, Some("solidBottomArrowHead")),
        (6, "messageLine1", None, Some("stickTopArrowHead")),
        (7, "messageLine1", None, Some("stickBottomArrowHead")),
        (8, "messageLine0", Some("solidBottomArrowHead"), None),
        (9, "messageLine0", Some("solidTopArrowHead"), None),
        (10, "messageLine0", Some("stickBottomArrowHead"), None),
        (11, "messageLine0", Some("stickTopArrowHead"), None),
        (12, "messageLine1", Some("solidBottomArrowHead"), None),
        (13, "messageLine1", Some("solidTopArrowHead"), None),
        (14, "messageLine1", Some("stickBottomArrowHead"), None),
        (15, "messageLine1", Some("stickTopArrowHead"), None),
    ];

    for (id, expected_class, expected_start, expected_end) in expected {
        let data_id = format!("i{id}");
        let message = document
            .descendants()
            .find(|node| {
                node.is_element()
                    && node.attribute("data-et") == Some("message")
                    && node.attribute("data-id") == Some(data_id.as_str())
            })
            .unwrap_or_else(|| panic!("missing Sequence message {data_id}: {svg}"));
        assert_eq!(
            message.attribute("class"),
            Some(expected_class),
            "{data_id}"
        );
        assert_eq!(
            message.attribute("marker-start"),
            expected_start
                .map(|marker| format!("url(#merman-{marker})"))
                .as_deref(),
            "{data_id} marker-start"
        );
        assert_eq!(
            message.attribute("marker-end"),
            expected_end
                .map(|marker| format!("url(#merman-{marker})"))
                .as_deref(),
            "{data_id} marker-end"
        );
        assert_eq!(
            message
                .attribute("style")
                .is_some_and(|style| style.contains("stroke-dasharray: 3, 3")),
            expected_class == "messageLine1",
            "{data_id} dash style"
        );
    }
}

#[test]
fn sequence_actor_links_follow_mermaid_security_level() {
    let strict = render_sequence_svg_from_text(
        r#"sequenceDiagram
participant Alice
link Alice: Docs @ https://example.test/docs
link Alice: Script @ javascript:alert(1)
"#,
    );
    assert!(
        strict.contains(r#"xlink:href="https://example.test/docs""#),
        "{strict}"
    );
    assert!(
        strict.contains("<a><text") && !strict.contains("javascript:alert(1)"),
        "{strict}"
    );

    let loose = render_sequence_svg_from_text_with_engine(
        MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
                "securityLevel": "loose"
            })),
        ),
        r#"sequenceDiagram
participant Alice
link Alice: Script @ javascript:alert(1)
"#,
    );
    assert!(
        loose.contains(r#"xlink:href="about:blank""#)
            && loose.contains(r#"target="_blank""#)
            && !loose.to_ascii_lowercase().contains("javascript:"),
        "{loose}"
    );
}

fn render_sequence_svg_with_theme_variables(
    text: &str,
    theme_variables: serde_json::Value,
) -> String {
    let session = RenderEnvironment::deterministic()
        .with_text_measurement_policy(TextMeasurementPolicy::deterministic())
        .begin_session()
        .unwrap();
    let engine = MermaidEngine::new().with_site_config(
        merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
            "themeVariables": theme_variables,
        })),
    );
    let parsed = parse_sequence_for_render(&engine, text);
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
        .expect("prepare Sequence artifact");

    artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .expect("render Sequence artifact")
        .svg()
        .to_string()
}

#[test]
fn sequence_activation_svg_width_preserves_json_number_only_input() {
    for (input, expected) in [
        (serde_json::json!("0.25"), 10.0),
        (serde_json::json!(0.25), 1.0),
        (serde_json::json!(4), 4.0),
    ] {
        let engine = MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(
                serde_json::json!({"sequence": {"activationWidth": input}}),
            ),
        );
        let parsed =
            parse_sequence_for_render(&engine, "sequenceDiagram\nA->>+B: Hello\nB-->>-A: Reply");
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let rendered = artifact
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        let rect = document
            .descendants()
            .find(|node| {
                node.has_tag_name("rect") && node.attribute("class") == Some("activation0")
            })
            .expect("paired activation rectangle");
        assert_eq!(
            rect.attribute("width").unwrap().parse::<f64>().unwrap(),
            expected
        );
    }
}

fn layout_sequence_from_text(text: &str) -> SequenceDiagramLayout {
    let environment = RenderEnvironment::deterministic()
        .with_text_measurement_policy(TextMeasurementPolicy::deterministic());
    layout_sequence_from_environment(text, &environment)
}

#[test]
fn sequence_activation_spans_intervening_note_cursor() {
    for note in ["work", "work<br/>more work<br/>finish"] {
        let source = format!("sequenceDiagram\nA->>+B: begin\nNote over B: {note}\ndeactivate B\n");
        let svg = render_sequence_svg_from_text(&source);
        let document = roxmltree::Document::parse(&svg).unwrap();
        let rect = |class| {
            document
                .descendants()
                .find(|node| node.has_tag_name("rect") && node.attribute("class") == Some(class))
                .unwrap()
        };
        let number = |node: roxmltree::Node<'_, '_>, attribute| {
            node.attribute(attribute).unwrap().parse::<f64>().unwrap()
        };
        let activation = rect("activation0");
        let note = rect("note");
        let message = document
            .descendants()
            .find(|node| {
                node.has_tag_name("line") && node.attribute("class") == Some("messageLine0")
            })
            .unwrap();
        let start_y = number(activation, "y");
        assert_eq!(start_y, number(message, "y1") + 2.0);
        assert_eq!(
            start_y + number(activation, "height"),
            number(note, "y") + number(note, "height"),
            "deactivate must follow the complete note interval"
        );
    }
}

#[test]
fn sequence_classic_wrapped_participants_share_row_height() {
    let source = concat!(
        "---\nconfig: {look: classic, sequence: {wrap: true}}\n---\n",
        "sequenceDiagram\n",
        "participant A as one<br/>two<br/>three<br/>four<br/>five<br/>six\n",
        "participant B\nA->>B: hi\n",
    );
    let layout = layout_sequence_from_text(source);
    let tall_actor = layout
        .nodes
        .iter()
        .find(|node| node.id == "actor-top-A")
        .unwrap();
    assert!(tall_actor.height > 65.0);
    for node in &layout.nodes {
        if node.id.starts_with("actor-top-") || node.id.starts_with("actor-bottom-") {
            assert_eq!(node.height, tall_actor.height, "{}", node.id);
        }
    }
    for lifeline in layout
        .edges
        .iter()
        .filter(|edge| edge.id.starts_with("lifeline-"))
    {
        assert_eq!(
            lifeline.points[0].y,
            tall_actor.y + tall_actor.height / 2.0,
            "{} must start at the shared row bottom",
            lifeline.id
        );
    }
}

#[test]
fn sequence_builtin_route_reuses_message_bound_metrics_within_one_operation() {
    for message_count in [0usize, 1, 16, 64] {
        for repeated_text in [false, true] {
            let mut source = String::from("sequenceDiagram\nparticipant A\nparticipant B\n");
            for message_index in 0..message_count {
                let label = if repeated_text {
                    "operation-scoped-message-bound-metrics".to_string()
                } else {
                    format!("operation-scoped-message-bound-metrics-{message_index}")
                };
                source.push_str(&format!("A->>B: {label}\n"));
            }

            let session = RenderEnvironment::deterministic().begin_session().unwrap();
            let parsed = parse_sequence_for_render(&MermaidEngine::new(), &source);
            let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
                .expect("prepare Sequence artifact");
            let rendered = artifact
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .expect("render Sequence artifact");
            let (_, family_report) = rendered.into_completion().into_output_and_report();

            let dimension_calls: u64 = family_report
                .session_report()
                .measurement()
                .entries()
                .iter()
                .filter(|entry| {
                    entry.provenance().operation
                        == TextMeasurementOperation::MermaidCalculateTextDimensions
                })
                .map(|entry| entry.count())
                .sum();

            assert_eq!(
                dimension_calls,
                4 + 2 * message_count as u64,
                "two configured/sans-serif actor probes and one probe pair per message should remain for message_count={message_count}, repeated_text={repeated_text}; later horizontal and vertical probes must reuse the operation-owned result"
            );
        }
    }
}

#[test]
fn sequence_builtin_route_reuses_self_and_multiline_message_bounds() {
    let dimension_calls = |source: &str| {
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let parsed = parse_sequence_for_render(&MermaidEngine::new(), source);
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
            .expect("prepare Sequence artifact");
        let rendered = artifact
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .expect("render Sequence artifact");
        let (_, family_report) = rendered.into_completion().into_output_and_report();

        family_report
            .session_report()
            .measurement()
            .entries()
            .iter()
            .filter(|entry| {
                entry.provenance().operation
                    == TextMeasurementOperation::MermaidCalculateTextDimensions
            })
            .map(|entry| entry.count())
            .sum::<u64>()
    };

    assert_eq!(
        dimension_calls("sequenceDiagram\nparticipant A\nparticipant B\nA->>A: self-message\n"),
        6,
        "self-message horizontal, vertical, and root-bound consumers must reuse one probe pair"
    );
    assert_eq!(
        dimension_calls(
            "sequenceDiagram\nparticipant A\nparticipant B\nA->>B: first-line<br/>second-line\n"
        ),
        8,
        "each explicit line keeps one configured/sans-serif pair while later consumers reuse the combined bounds"
    );
}

const SEQUENCE_BLOCK_MESSAGE_TRACE_SOURCE: &str = r#"sequenceDiagram
participant A
participant B
loop loop-control
  A->>B: probe-loop-message
end
alt alt-control
  A->>B: probe-alt-message
else alt-empty
end
opt opt-control
  A->>B: probe-opt-message
end
rect rgb(240,240,240)
  A->>B: probe-rect-message
end
"#;

#[test]
fn sequence_builtin_route_reuses_control_block_message_metrics_through_svg_emission() {
    for (hide_unused, idle, expected_calls) in [
        (false, "", 36),
        (true, "", 36),
        (true, "participant Idle\n", 38),
    ] {
        let source = SEQUENCE_BLOCK_MESSAGE_TRACE_SOURCE
            .replace("participant A\n", &format!("{idle}participant A\n"));
        let engine = MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(
                serde_json::json!({ "sequence": { "hideUnusedParticipants": hide_unused } }),
            ),
        );
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let parsed = parse_sequence_for_render(&engine, &source);
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
            .expect("prepare Sequence artifact");
        let rendered = artifact
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .expect("render Sequence artifact");
        let (_, family_report) = rendered.into_completion().into_output_and_report();
        let dimension_calls = family_report
            .session_report()
            .measurement()
            .entries()
            .iter()
            .filter(|entry| {
                entry.provenance().operation
                    == TextMeasurementOperation::MermaidCalculateTextDimensions
            })
            .map(|entry| entry.count())
            .sum::<u64>();
        assert_eq!(
            dimension_calls, expected_calls,
            "hideUnusedParticipants={hide_unused}, idle={idle:?}: source actor measurement adds two probes; SVG block replay must reuse the retained message allocation and sidecar"
        );
    }
}

#[test]
fn sequence_host_route_preserves_message_measurement_callback_sequence() {
    const LABEL: &str = "operation-scoped-message-bound-metrics";
    let source = format!("sequenceDiagram\nparticipant A\nparticipant B\nA->>B: {LABEL}\n");
    let host = render_sequence_with_host_environment(
        &source,
        SequenceHostResponse::Missing,
        "test.sequence-host-observability",
        RenderEnvironment::deterministic(),
    );
    let message_requests = host
        .requests
        .iter()
        .filter(|request| {
            request.text == LABEL
                && request.operation == TextMeasurementOperation::MermaidCalculateTextDimensions
        })
        .collect::<Vec<_>>();
    assert_eq!(
        message_requests.len(),
        6,
        "host/fallback routes must retain actor-spacing, horizontal, and vertical configured/sans-serif probes"
    );
    assert!(message_requests.iter().all(|request| {
        request.phase == TextMeasurementPhase::SvgBBox
            && request.max_width_bits.is_none()
            && request.wrap_mode == WrapMode::SvgLike
    }));
    let configured_family = message_requests[1].font_family.as_deref();
    assert_ne!(configured_family, Some("sans-serif"));
    for pair in message_requests.as_chunks::<2>().0.iter() {
        assert_eq!(pair[0].font_family.as_deref(), Some("sans-serif"));
        assert_eq!(pair[1].font_family.as_deref(), configured_family);
        assert_eq!(pair[0].font_size_bits, pair[1].font_size_bits);
        assert_eq!(pair[0].font_weight, pair[1].font_weight);
        assert_eq!(pair[0].font_style, pair[1].font_style);
    }

    let parity = render_sequence_with_environment(&source, &RenderEnvironment::deterministic());
    assert_eq!(host.render.svg, parity.svg);
}

#[test]
fn sequence_stateful_host_results_affect_geometry_without_changing_the_callback_trace() {
    let missing = render_sequence_with_host_environment(
        SEQUENCE_BLOCK_MESSAGE_TRACE_SOURCE,
        SequenceHostResponse::Missing,
        "test.sequence-stateful-control-missing",
        RenderEnvironment::deterministic(),
    );
    let first = render_sequence_with_host_environment(
        SEQUENCE_BLOCK_MESSAGE_TRACE_SOURCE,
        SequenceHostResponse::StatefulMetrics,
        "test.sequence-stateful-control-first",
        RenderEnvironment::deterministic(),
    );
    let second = render_sequence_with_host_environment(
        SEQUENCE_BLOCK_MESSAGE_TRACE_SOURCE,
        SequenceHostResponse::StatefulMetrics,
        "test.sequence-stateful-control-second",
        RenderEnvironment::deterministic(),
    );

    assert_sequence_probe_message_trace(&first.requests);
    assert_eq!(first.requests, missing.requests);
    assert_eq!(second.requests, first.requests);
    assert_eq!(second.render.svg, first.render.svg);
    assert_ne!(
        first.render.svg, missing.render.svg,
        "large stateful message metrics must materially affect Sequence geometry"
    );
    assert_eq!(
        first.stateful_response_count, 36,
        "every candidate-relevant probe callback must consume a fresh host result"
    );
    let host_dimension_calls = first
        .render
        .report
        .entries()
        .iter()
        .filter(|entry| {
            let provenance = entry.provenance();
            provenance.operation == TextMeasurementOperation::MermaidCalculateTextDimensions
                && provenance.source == TextMeasurementSource::Host
                && provenance.fallback_reason.is_none()
        })
        .map(|entry| entry.count())
        .sum::<u64>();
    assert_eq!(host_dimension_calls, 36);
    assert_eq!(
        first
            .render
            .report
            .entries()
            .iter()
            .map(|entry| entry.count())
            .sum::<u64>(),
        first.requests.len() as u64
    );
    assert!(first.render.report.entries().iter().all(|entry| {
        let provenance = entry.provenance();
        (provenance.source == TextMeasurementSource::Host
            && provenance.operation == TextMeasurementOperation::MermaidCalculateTextDimensions
            && provenance.fallback_reason.is_none())
            || (provenance.source == TextMeasurementSource::Profile
                && provenance.fallback_reason == Some(HostFallbackReason::Missing))
    }));
}

#[test]
fn sequence_host_route_preserves_control_block_message_callback_trace() {
    let host = render_sequence_with_host_environment(
        SEQUENCE_BLOCK_MESSAGE_TRACE_SOURCE,
        SequenceHostResponse::Missing,
        "test.sequence-block-host-observability",
        RenderEnvironment::deterministic(),
    );
    assert_sequence_probe_message_trace(&host.requests);

    let parity = render_sequence_with_environment(
        SEQUENCE_BLOCK_MESSAGE_TRACE_SOURCE,
        &RenderEnvironment::deterministic(),
    );
    assert_eq!(host.render.svg, parity.svg);
}

#[test]
fn sequence_host_error_preserves_control_block_trace_svg_and_fallback_provenance() {
    let missing = render_sequence_with_host_environment(
        SEQUENCE_BLOCK_MESSAGE_TRACE_SOURCE,
        SequenceHostResponse::Missing,
        "test.sequence-block-host-missing",
        RenderEnvironment::deterministic(),
    );
    let error = render_sequence_with_host_environment(
        SEQUENCE_BLOCK_MESSAGE_TRACE_SOURCE,
        SequenceHostResponse::Error,
        "test.sequence-block-host-error",
        RenderEnvironment::deterministic(),
    );

    assert_sequence_probe_message_trace(&error.requests);
    assert_eq!(error.requests, missing.requests);
    assert_eq!(error.render.svg, missing.render.svg);
    assert_eq!(
        error
            .render
            .report
            .entries()
            .iter()
            .map(|entry| entry.count())
            .sum::<u64>(),
        error.requests.len() as u64
    );
    assert!(error.render.report.entries().iter().all(|entry| {
        let provenance = entry.provenance();
        provenance.source == TextMeasurementSource::Profile
            && provenance.fallback_reason == Some(HostFallbackReason::Error)
    }));
}

#[test]
fn sequence_wrapped_messages_and_notes_do_not_reuse_ordinary_message_metrics() {
    const ELIGIBLE_SOURCE: &str = r#"sequenceDiagram
participant A
participant B
A->>B: eligible-sidecar-control
"#;
    let eligible_builtin =
        render_sequence_with_environment(ELIGIBLE_SOURCE, &RenderEnvironment::deterministic());
    let eligible_host = render_sequence_with_host_environment(
        ELIGIBLE_SOURCE,
        SequenceHostResponse::Missing,
        "test.sequence-sidecar-eligible-control",
        RenderEnvironment::deterministic(),
    );
    assert_eq!(eligible_host.render.svg, eligible_builtin.svg);
    assert!(
        measurement_operation_count(
            &eligible_host.render.report,
            TextMeasurementOperation::MermaidCalculateTextDimensions,
        ) > measurement_operation_count(
            &eligible_builtin.report,
            TextMeasurementOperation::MermaidCalculateTextDimensions,
        ),
        "the control must prove that the comparison detects eligible built-in sidecar reuse"
    );

    const WRAPPED_SOURCE: &str = r#"sequenceDiagram
participant A
participant B
A->>B: wrap: wrapped-sidecar-sentinel alpha beta gamma delta epsilon zeta
"#;
    assert_sequence_shape_does_not_reuse_ordinary_message_metrics(
        "wrapped-message",
        WRAPPED_SOURCE,
        "wrapped-sidecar-sentinel",
        RenderEnvironment::deterministic(),
        RenderEnvironment::deterministic(),
    );

    const NOTE_SOURCE: &str = r#"sequenceDiagram
participant A
participant B
Note over A,B: note-sidecar-sentinel
"#;
    assert_sequence_shape_does_not_reuse_ordinary_message_metrics(
        "note",
        NOTE_SOURCE,
        "note-sidecar-sentinel",
        RenderEnvironment::deterministic(),
        RenderEnvironment::deterministic(),
    );
}

#[cfg(feature = "math")]
#[test]
fn sequence_math_messages_do_not_reuse_ordinary_message_metrics() {
    const SOURCE: &str = r#"sequenceDiagram
participant A
participant B
A->>B: math-sidecar-sentinel $$x^2 + y^2$$ tail
"#;
    assert_sequence_shape_does_not_reuse_ordinary_message_metrics(
        "math-message",
        SOURCE,
        "math-sidecar-sentinel",
        RenderEnvironment::deterministic().with_compiled_math_renderer(),
        RenderEnvironment::deterministic().with_compiled_math_renderer(),
    );
}

#[test]
fn sequence_message_metric_sidecars_are_isolated_while_prepared_artifact_lifetimes_overlap() {
    const FIRST_SOURCE: &str = r#"sequenceDiagram
participant A
participant B
loop first-control-title
  A->>B: concurrent-first-sidecar-message
end
"#;
    const SECOND_SOURCE: &str = r#"sequenceDiagram
participant X
participant Y
loop second-control-title-with-a-different-width
  X->>Y: concurrent-second-sidecar-message-with-a-much-longer-width
end
"#;

    let environment = RenderEnvironment::deterministic();
    let first_sequential = render_sequence_with_environment(FIRST_SOURCE, &environment);
    let second_sequential = render_sequence_with_environment(SECOND_SOURCE, &environment);

    let (first_prepared_tx, first_prepared_rx) = mpsc::channel();
    let (first_release_tx, first_release_rx) = mpsc::channel();
    let (second_prepared_tx, second_prepared_rx) = mpsc::channel();
    let (second_release_tx, second_release_rx) = mpsc::channel();
    let first_handle = {
        let environment = environment.clone();
        std::thread::spawn(move || {
            render_prepared_sequence_after_release(
                FIRST_SOURCE,
                environment,
                first_prepared_tx,
                first_release_rx,
            )
        })
    };
    let second_handle = {
        let environment = environment.clone();
        std::thread::spawn(move || {
            render_prepared_sequence_after_release(
                SECOND_SOURCE,
                environment,
                second_prepared_tx,
                second_release_rx,
            )
        })
    };

    let first_prepared = first_prepared_rx.recv();
    let second_prepared = second_prepared_rx.recv();

    // Release both waiters even when either prepare path unwound and disconnected its channel.
    let _ = first_release_tx.send(());
    let _ = second_release_tx.send(());

    let first_joined = first_handle.join();
    let second_joined = second_handle.join();
    first_prepared.expect("first Sequence artifact reached the prepared state");
    second_prepared.expect("second Sequence artifact reached the prepared state");
    let first_concurrent = first_joined.expect("first Sequence render thread");
    let second_concurrent = second_joined.expect("second Sequence render thread");

    assert_eq!(first_concurrent.svg, first_sequential.svg);
    assert_eq!(second_concurrent.svg, second_sequential.svg);
    assert_eq!(
        normalized_measurement_counts(&first_concurrent.report),
        normalized_measurement_counts(&first_sequential.report)
    );
    assert_eq!(
        normalized_measurement_counts(&second_concurrent.report),
        normalized_measurement_counts(&second_sequential.report)
    );
    assert!(
        first_concurrent
            .svg
            .contains("concurrent-first-sidecar-message")
            && !first_concurrent
                .svg
                .contains("concurrent-second-sidecar-message")
    );
    assert!(
        second_concurrent
            .svg
            .contains("concurrent-second-sidecar-message")
            && !second_concurrent
                .svg
                .contains("concurrent-first-sidecar-message")
    );
}

#[test]
fn sequence_autonumber_anchors_to_current_activation_bounds_like_mermaid_11_15() {
    let svg = render_sequence_svg_from_text(
        r#"sequenceDiagram
    autonumber
    participant C as Client
    participant S as Server
    participant D as Database
    participant Q as Message Queue

    C->>+S: Submit Order
    S->>D: Save Order
    D-->>S: Confirm
    S->>Q: Send Notification
    S-->>-C: Return Order ID

    Note over Q: Async Processing
    Q->>S: Consume Message
    S->>C: Push Notification"#,
    );

    let activation = extract_self_closing_tags(&svg, "rect")
        .into_iter()
        .find(|tag| tag.contains(r#"class="activation0""#))
        .unwrap_or_else(|| panic!("missing activation rect: {svg}"));
    let activation_left = attr_f64(activation, "x").expect("activation x");
    let activation_width = attr_f64(activation, "width").expect("activation width");
    let activation_right = activation_left + activation_width;

    let n2 = sequence_number_x(&svg, "2");
    let n4 = sequence_number_x(&svg, "4");
    let n5 = sequence_number_x(&svg, "5");

    assert!(
        (n2 - (activation_left + 1.0)).abs() <= 0.0001,
        "expected message 2 number to sit inside the left activation bound, got {n2} for activation {activation}"
    );
    assert!(
        (n4 - (activation_left + 1.0)).abs() <= 0.0001,
        "expected message 4 number to sit inside the left activation bound, got {n4} for activation {activation}"
    );
    assert!(
        (n5 - (activation_right - 1.0)).abs() <= 0.0001,
        "expected message 5 number to sit inside the right activation bound, got {n5} for activation {activation}"
    );
}

#[test]
fn sequence_layout_nested_activation_bounds_include_full_stack_with_neo_marker_spacing() {
    let layout = layout_sequence_from_text(
        r#"sequenceDiagram
    participant C as Caller
    participant A as Active

    C->>+A: Open outer
    A->>+A: Open inner
    C->>A: Call nested
    A-->>-A: Close inner
    C->>A: Call outer"#,
    );

    let a_center = layout
        .nodes
        .iter()
        .find(|node| node.id == "actor-top-A")
        .map(|node| node.x)
        .expect("actor A center");
    let c_to_a_edges: Vec<&LayoutEdge> = layout
        .edges
        .iter()
        .filter(|edge| edge.from == "C" && edge.to == "A")
        .collect();
    assert_eq!(c_to_a_edges.len(), 3, "expected three C->A messages");

    let nested_call = c_to_a_edges[1];
    let outer_call = c_to_a_edges[2];
    // Mermaid 12 applies Neo spacing before shortening the line for its arrowhead.
    let activation_half_width = 5.0;
    let neo_marker_spacing = 3.0;
    let arrowhead_shortening = 3.0;
    let expected_left_target =
        a_center - activation_half_width - neo_marker_spacing - arrowhead_shortening;

    assert!(
        (nested_call.points[1].x - expected_left_target).abs() <= 0.0001,
        "expected nested activation target to use the full activation stack left bound, got {} with A center {a_center}",
        nested_call.points[1].x
    );
    assert!(
        (outer_call.points[1].x - expected_left_target).abs() <= 0.0001,
        "expected remaining outer activation target to keep the same left bound, got {} with A center {a_center}",
        outer_call.points[1].x
    );
}

#[test]
fn sequence_control_structure_label_box_uses_configured_width() {
    let svg = render_sequence_svg_from_text(
        r#"---
config:
  sequence:
    labelBoxWidth: 96
---
sequenceDiagram
    Alice->>Bob: Start
    loop Retry
        Alice->>Bob: Again
    end
    alt Accepted
        Alice->>Bob: Continue
    else Rejected
        Bob-->>Alice: Stop
    end
    critical Establish connection
        Alice->>Bob: Connect
    option Retry later
        Bob-->>Alice: Retry
    end
"#,
    );
    let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");
    let control_structures = document
        .descendants()
        .filter(|node| {
            node.has_tag_name("g") && node.attribute("data-et") == Some("control-structure")
        })
        .collect::<Vec<_>>();
    assert_eq!(control_structures.len(), 3);

    for control_structure in control_structures {
        let polygon = control_structure
            .descendants()
            .find(|node| {
                node.has_tag_name("polygon")
                    && node.attribute("class").is_some_and(|classes| {
                        classes.split_whitespace().any(|class| class == "labelBox")
                    })
            })
            .expect("control-structure label box");
        let points = polygon
            .attribute("points")
            .expect("label box points")
            .split_whitespace()
            .map(|point| {
                point
                    .split_once(',')
                    .map(|(x, y)| (x.parse::<f64>().unwrap(), y.parse::<f64>().unwrap()))
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert!((points[1].0 - points[0].0 - 96.0).abs() <= f64::EPSILON);

        let label = control_structure
            .descendants()
            .find(|node| {
                node.has_tag_name("text")
                    && node.attribute("class").is_some_and(|classes| {
                        classes.split_whitespace().any(|class| class == "labelText")
                    })
            })
            .expect("control-structure label text");
        let label_x = label
            .attribute("x")
            .expect("label x")
            .parse::<f64>()
            .unwrap();
        assert!((label_x - (points[0].0 + 48.0).round()).abs() <= f64::EPSILON);
    }
}

#[test]
fn sequence_builtin_neo_box_shadow_fits_the_root_viewport() {
    let svg = render_sequence_svg_from_fixture("box_variants.mmd");
    let document = roxmltree::Document::parse(&svg).unwrap();
    let (viewbox, _) = root_view_box_and_max_width(&svg);
    let right = viewbox[0] + viewbox[2];
    let bottom = viewbox[1] + viewbox[3];
    let mut checked = 0;
    for frame in document
        .descendants()
        .filter(|node| node.has_tag_name("rect") && node.attribute("class") == Some("rect"))
    {
        let number = |name| frame.attribute(name).unwrap().parse::<f64>().unwrap();
        let x = number("x");
        let y = number("y");
        assert!(x - 0.5 >= viewbox[0] && y - 0.5 >= viewbox[1]);
        assert!(x + number("width") + 4.5 <= right);
        assert!(y + number("height") + 4.5 <= bottom);
        checked += 1;
    }
    assert!(checked > 0);
}

#[test]
fn sequence_control_labels_follow_look_height_margin_and_font() {
    let source = r#"sequenceDiagram
    Alice->>Bob: Start
    loop Retry
        Alice->>Bob: Again
    end
    alt Accepted
        Alice->>Bob: Continue
    else Rejected
        Bob-->>Alice: Stop
    end
    critical Establish connection
        Alice->>Bob: Connect
    option Retry later
        Bob-->>Alice: Retry
    end
"#;
    // Mermaid 12 drawLoop adds Neo height before applying the zero-height fallback.
    for (look, configured_height, margin, expected_height) in [
        ("neo", 20.0, 5.0, 35.0),
        ("classic", 20.0, 5.0, 20.0),
        ("neo", 42.0, 0.0, 57.0),
        ("classic", 42.0, -5.0, 42.0),
        ("neo", 0.0, 5.5, 15.0),
        ("classic", 0.0, 5.5, 20.0),
        ("neo", -15.0, 5.0, 20.0),
        ("neo", -5.0, 5.0, 10.0),
        ("classic", -5.0, 5.0, -5.0),
    ] {
        let engine = MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
                "look": look,
                "fontSize": 22,
                "sequence": {
                    "labelBoxHeight": configured_height,
                    "labelBoxWidth": 96,
                    "boxTextMargin": margin
                }
            })),
        );
        let svg = render_sequence_svg_from_text_with_engine(engine, source);
        let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");
        let controls = document
            .descendants()
            .filter(|node| {
                node.has_tag_name("g") && node.attribute("data-et") == Some("control-structure")
            })
            .collect::<Vec<_>>();
        assert_eq!(controls.len(), 3);
        for control in controls {
            let polygon = control
                .descendants()
                .find(|node| {
                    node.has_tag_name("polygon") && node.attribute("class") == Some("labelBox")
                })
                .expect("control label box");
            let points = polygon
                .attribute("points")
                .expect("label box points")
                .split_whitespace()
                .map(|point| {
                    let (x, y) = point.split_once(',').expect("coordinate pair");
                    (x.parse::<f64>().unwrap(), y.parse::<f64>().unwrap())
                })
                .collect::<Vec<_>>();
            assert_eq!(points.len(), 5);
            assert!(
                (points[3].1 - points[0].1 - expected_height).abs() <= 1e-6,
                "{look} control label height: configured={configured_height}, points={points:?}"
            );
            assert!((points[2].1 - points[3].1 + 7.0).abs() <= 1e-6);
            assert!((points[1].0 - points[0].0 - 96.0).abs() <= 1e-6);
            assert!((points[2].0 - points[3].0 - 8.4).abs() <= 1e-6);
            let label = control
                .descendants()
                .find(|node| {
                    node.has_tag_name("text") && node.attribute("class") == Some("labelText")
                })
                .expect("control label text");
            let label_y = label
                .attribute("y")
                .expect("label y")
                .parse::<f64>()
                .unwrap();
            let center_y = points[0].1 + expected_height / 2.0;
            let expected_y = if margin > 0.0 {
                (center_y + margin / 2.0 + 0.5).floor()
            } else {
                center_y
            };
            assert!(
                (label_y - expected_y).abs() <= 1e-6,
                "{look} label baseline"
            );
            assert_eq!(
                inline_style_value(label.attribute("style").expect("label style"), "font-size"),
                Some("22px")
            );
        }
    }
}

#[test]
fn sequence_control_titles_use_resolved_message_font_weight() {
    let source = r#"sequenceDiagram
    alt Accepted
        A->>B: Continue
    else Rejected
        B-->>A: Stop
    end
"#;
    for (config, expected_weight) in [
        (
            serde_json::json!({"sequence": {"messageFontWeight": 700}}),
            Some("700"),
        ),
        (
            serde_json::json!({"sequence": {"messageFontWeight": "bold"}}),
            Some("bold"),
        ),
        (
            serde_json::json!({"fontWeight": 500, "sequence": {"messageFontWeight": 700}}),
            Some("500"),
        ),
        (
            serde_json::json!({"fontWeight": "600", "sequence": {"messageFontWeight": 700}}),
            Some("600"),
        ),
        (
            serde_json::json!({"fontWeight": 0, "sequence": {"messageFontWeight": 700}}),
            Some("700"),
        ),
        (
            serde_json::json!({"sequence": {"messageFontWeight": "700; font-style: italic"}}),
            None,
        ),
    ] {
        let svg = render_sequence_svg_from_text_with_engine(
            MermaidEngine::new().with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_value(config.clone()),
            ),
            source,
        );
        let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");
        let titles = document
            .descendants()
            .filter(|node| {
                node.has_tag_name("text")
                    && matches!(
                        node.attribute("class"),
                        Some("labelText" | "loopText" | "sectionTitle")
                    )
            })
            .collect::<Vec<_>>();
        assert_eq!(titles.len(), 3, "control keyword, title and section");
        for title in titles {
            let style = title.attribute("style").expect("title style");
            assert_eq!(
                inline_style_value(style, "font-weight").unwrap_or("400"),
                expected_weight.unwrap_or("400"),
                "{config}: {style}"
            );
            assert_eq!(
                inline_style_value(style, "font-style").unwrap_or("normal"),
                "normal",
                "invalid CSS weight must not inject an italic declaration"
            );
        }
    }
}

#[test]
fn sequence_representative_roots_are_finite_and_scale_with_fixture_complexity() {
    let cases = vec![
        "activation_explicit.mmd",
        "stress_sequence_batch5_many_participants_spacing_050.mmd",
        "zed_pr_57644_sequence.mmd",
    ];
    let mut roots = Vec::new();

    for fixture in cases {
        let svg =
            render_sequence_svg_from_fixture_with_options(fixture, &SvgRenderOptions::default());
        let (view_box, max_width) = root_view_box_and_max_width(&svg);

        assert!(
            view_box.into_iter().all(f64::is_finite),
            "expected finite root geometry for {fixture}: {view_box:?}"
        );
        assert!(
            view_box[2] > 0.0 && view_box[3] > 0.0 && max_width.is_finite(),
            "expected positive root extent for {fixture}: viewBox={view_box:?}, max-width={max_width}"
        );
        assert!(
            (max_width - view_box[2]).abs() <= 1e-6,
            "root max-width must track viewBox width for {fixture}: viewBox={view_box:?}, max-width={max_width}"
        );

        roots.push((view_box[2], view_box[3]));
    }

    let activation = roots[0];
    let many_participants = roots[1];
    let long_conversation = roots[2];
    assert!(
        many_participants.0 > long_conversation.0 && long_conversation.0 > activation.0,
        "participant count should drive representative root widths: {roots:?}"
    );
    assert!(
        long_conversation.1 > many_participants.1 && many_participants.1 > activation.1,
        "message depth should drive representative root heights: {roots:?}"
    );
}

#[test]
fn sequence_title_bounds_use_the_emitted_start_anchor() {
    struct TitleMeasurer;
    impl TextMeasurer for TitleMeasurer {
        fn measure(&self, text: &str, style: &merman_render::text::TextStyle) -> TextMetrics {
            DeterministicTextMeasurer::default().measure(text, style)
        }
        fn measure_wrapped(
            &self,
            text: &str,
            style: &merman_render::text::TextStyle,
            width: Option<f64>,
            mode: WrapMode,
        ) -> TextMetrics {
            DeterministicTextMeasurer::default().measure_wrapped(text, style, width, mode)
        }
        fn measure_svg_title_bbox_x(
            &self,
            text: &str,
            style: &merman_render::text::TextStyle,
        ) -> (f64, f64) {
            if text == "Wide title" {
                (210.0, 220.0)
            } else {
                DeterministicTextMeasurer::default().measure_svg_title_bbox_x(text, style)
            }
        }
        fn measure_svg_text_computed_length_px(
            &self,
            text: &str,
            style: &merman_render::text::TextStyle,
        ) -> f64 {
            if text == "Wide title" {
                400.0
            } else {
                DeterministicTextMeasurer::default()
                    .measure_svg_text_computed_length_px(text, style)
            }
        }
    }
    let profile = TextMeasurementProfile::new(
        TextMeasurementProfileIdentity::new(
            MeasurementProfileId::new("sequence-title-start-anchor").unwrap(),
            "test",
        )
        .unwrap(),
        Arc::new(TitleMeasurer),
    );
    let environment = RenderEnvironment::deterministic()
        .with_text_measurement_policy(TextMeasurementPolicy::uniform(profile));
    let observation = render_sequence_with_environment(
        "sequenceDiagram\ntitle Wide title\nA->>B: hello",
        &environment,
    );
    let document = roxmltree::Document::parse(&observation.svg).unwrap();
    let title = document
        .descendants()
        .find(|node| node.has_tag_name("text") && node.text() == Some("Wide title"))
        .unwrap();
    assert_eq!(title.attribute("text-anchor"), None);
    let x = title.attribute("x").unwrap().parse::<f64>().unwrap();
    let (view_box, _) = root_view_box_and_max_width(&observation.svg);
    assert!(view_box[0] <= x - 10.0, "{view_box:?}");
    assert!(view_box[0] + view_box[2] >= x + 420.0, "{view_box:?}");
}

#[test]
fn sequence_configured_root_font_sizes_title_without_changing_role_fonts() {
    let source = r#"---
config:
  fontSize: ''
  fontFamily: ''
  themeVariables:
    fontSize: 40px
  sequence:
    actorFontSize: 19
    actorFontFamily: serif
    messageFontSize: 12
    messageFontFamily: monospace
---
sequenceDiagram
title Configured Diagram Title
participant A as probe-actor
A->>A: probe-message
"#;
    let observation = render_sequence_with_host_environment(
        source,
        SequenceHostResponse::Missing,
        "sequence-configured-title-font",
        RenderEnvironment::deterministic(),
    );
    let document = roxmltree::Document::parse(&observation.render.svg).expect("Sequence SVG");
    let root_id = document.root_element().attribute("id").expect("root id");
    let stylesheet = document
        .descendants()
        .find(|node| node.has_tag_name("style"))
        .and_then(|node| node.text())
        .expect("Sequence stylesheet");
    let root_rule = stylesheet
        .strip_prefix(&format!("#{root_id}{{"))
        .and_then(|rule| rule.split_once('}'))
        .expect("Sequence root typography rule")
        .0;
    assert_eq!(inline_style_value(root_rule, "font-size"), Some("40px"));
    let title = document
        .descendants()
        .find(|node| node.has_tag_name("text") && node.text() == Some("Configured Diagram Title"))
        .expect("Sequence diagram title");
    assert_eq!(title.attribute("class"), None);
    assert_eq!(title.attribute("style"), None);
    assert_eq!(title.attribute("font-size"), None);
    let title_requests = observation
        .requests
        .iter()
        .filter(|request| {
            request.text == "Configured Diagram Title"
                && request.operation == TextMeasurementOperation::TitleBBoxX
        })
        .collect::<Vec<_>>();
    assert!(
        !title_requests.is_empty(),
        "the final title bbox must be measured"
    );
    assert!(
        title_requests
            .iter()
            .all(|request| request.font_size_bits == 40.0_f64.to_bits())
    );
    let title_y = title.attribute("y").unwrap().parse::<f64>().unwrap();
    let (view_box, _) = root_view_box_and_max_width(&observation.render.svg);
    assert!(
        view_box[1] <= title_y - 32.0,
        "the root must contain the 40px title ascent: {view_box:?}"
    );
    for (probe, size, family) in [
        ("probe-actor", 19.0_f64, "serif"),
        ("probe-message", 12.0_f64, "monospace"),
    ] {
        let requests = observation
            .requests
            .iter()
            .filter(|request| request.text == probe)
            .collect::<Vec<_>>();
        assert!(!requests.is_empty(), "{probe} must be measured");
        assert!(
            requests
                .iter()
                .all(|request| request.font_size_bits == size.to_bits())
        );
        let text = document
            .descendants()
            .find(|node| {
                node.has_tag_name("text")
                    && node
                        .descendants()
                        .any(|child| child.is_text() && child.text() == Some(probe))
            })
            .expect("Sequence role text");
        let style = text.attribute("style").expect("role typography");
        let expected_size = format!("{size}px");
        assert_eq!(
            inline_style_value(style, "font-size"),
            Some(expected_size.as_str())
        );
        assert_eq!(inline_style_value(style, "font-family"), Some(family));
    }
}

#[test]
fn sequence_classic_block_root_width_replays_upstream_bounds_insert_lifecycle() {
    for (fixture, expected_min_x, expected_width) in [
        ("stress_create_destroy_inside_alt_030.mmd", -50.0, 734.0),
        ("stress_critical_break_007.mmd", -50.0, 650.0),
    ] {
        let text = std::fs::read_to_string(
            workspace_root()
                .join("fixtures")
                .join("sequence")
                .join(fixture),
        )
        .expect("fixture");
        // Keep this bounds-insertion regression independent of Neo marker spacing.
        let engine = MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
                "sequence": { "look": "classic" }
            })),
        );
        let svg = render_sequence_svg_from_text_with_engine(engine, &text);
        let (view_box, max_width) = root_view_box_and_max_width(&svg);
        assert_eq!(
            view_box[0], expected_min_x,
            "unexpected root x for {fixture}"
        );
        assert_eq!(
            view_box[2], expected_width,
            "unexpected width for {fixture}"
        );
        assert_eq!(max_width, expected_width);
    }
}

#[test]
fn sequence_actor_lifecycle_adjustment_survives_block_close() {
    let fixture = "upstream_cypress_sequencediagram_spec_should_render_a_sequence_diagram_with_actor_creation_and_destruc_010.mmd";
    let path = workspace_root()
        .join("fixtures")
        .join("sequence")
        .join(fixture);
    let text = std::fs::read_to_string(path).expect("fixture");
    let layout = layout_sequence_from_environment(&text, &RenderEnvironment::deterministic());
    let actor = |id: &str| {
        layout
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap_or_else(|| panic!("missing lifecycle actor {id}"))
    };

    let alice_top = actor("actor-top-Alice");
    let bob_top = actor("actor-top-Bob");
    let john_top = actor("actor-top-John");
    let alice_bottom = actor("actor-bottom-Alice");
    let bob_bottom = actor("actor-bottom-Bob");
    let john_bottom = actor("actor-bottom-John");

    assert!(
        john_top.y > alice_top.y.max(bob_top.y),
        "created actor must begin below the initially declared actors"
    );
    assert!(
        john_bottom.y < alice_bottom.y.min(bob_bottom.y),
        "destroyed actor must end before ordinary footer actors"
    );

    let lifeline = layout
        .edges
        .iter()
        .find(|edge| edge.id == "lifeline-John")
        .expect("John lifecycle edge");
    assert_eq!(lifeline.from, john_top.id);
    assert_eq!(lifeline.to, john_bottom.id);
    let lifeline_start = lifeline.points.first().expect("lifeline start").y;
    let lifeline_end = lifeline.points.last().expect("lifeline end").y;
    let creation_boundary = john_top.y + john_top.height / 2.0;
    let destruction_boundary = john_bottom.y - john_bottom.height / 2.0;

    assert!(
        (lifeline_start - creation_boundary).abs() <= 1e-6
            && (lifeline_end - destruction_boundary).abs() <= 1e-6
            && lifeline_start < lifeline_end,
        "John's lifeline must remain bounded by its create/destroy actors after block closure"
    );
}

#[test]
fn sequence_svg_uses_resolved_add_message_lifecycle_ownership() {
    let layout = layout_sequence_from_environment(
        concat!(
            "sequenceDiagram\n",
            "participant A\n",
            "participant C\n",
            "create participant B\n",
            "destroy A\n",
            "loop pending\n",
            "Note over C: pending\n",
            "end\n",
            "autonumber\n",
            "activate C\n",
            "deactivate C\n",
            "C->>B: create\n",
            "A--xC: destroy\n",
        ),
        &RenderEnvironment::deterministic(),
    );
    let actor = |id: &str| {
        layout
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap_or_else(|| panic!("missing lifecycle actor {id}"))
    };

    assert!(
        actor("actor-top-B").y > actor("actor-top-A").y.max(actor("actor-top-C").y),
        "the create signal after intervening records must own B's top actor"
    );
    assert!(
        actor("actor-bottom-A").y < actor("actor-bottom-B").y.min(actor("actor-bottom-C").y),
        "the signal following the shared create anchor must own A's destruction"
    );
}

#[test]
fn sequence_config_hide_unused_participants_shares_layout_and_svg_actor_set() {
    let body = concat!(
        "sequenceDiagram\n",
        "box probe-hidden-box\nparticipant IdleBox\nend\n",
        "box Team\nparticipant Idle\nparticipant A\nparticipant C\n",
        "participant NoteOnly\nparticipant ActivatedOnly\nend\n",
        "create participant B\ndestroy A\n",
        "loop pending\nNote over C: pending\nNote over NoteOnly: independent\nend\n",
        "autonumber\nactivate C\ndeactivate C\n",
        "activate ActivatedOnly\ndeactivate ActivatedOnly\n",
        "C->>B: create\nA--xC: destroy\n",
    );
    for mirror in [false, true] {
        let source = |hide, body: &str| {
            let config = serde_json::json!({
                "look": "classic",
                "sequence": { "hideUnusedParticipants": hide, "mirrorActors": mirror }
            });
            format!("---\nconfig: {config}\n---\n{body}")
        };
        let hidden_source = source(true, body);
        let layout = layout_sequence_from_text(&hidden_source);
        let unfiltered = layout_sequence_from_text(&source(false, body));
        // Hiding retains source measurements; it does not delete declarations before layout.
        for node in layout
            .nodes
            .iter()
            .filter(|node| node.id.starts_with("actor-"))
        {
            let source_node = unfiltered
                .nodes
                .iter()
                .find(|source| source.id == node.id)
                .unwrap();
            assert_eq!(
                node.height, source_node.height,
                "source height for {}",
                node.id
            );
            assert_eq!(node.y, source_node.y, "lifecycle ownership for {}", node.id);
        }
        let width = |layout: &SequenceDiagramLayout| {
            let bounds = layout.bounds.as_ref().expect("Sequence bounds");
            bounds.max_x - bounds.min_x
        };
        assert!(width(&layout) < width(&unfiltered));
        let actor = |id: &str| {
            layout
                .nodes
                .iter()
                .find(|node| node.id == id)
                .unwrap_or_else(|| panic!("missing lifecycle actor {id}"))
        };
        assert!(actor("actor-top-B").y > actor("actor-top-A").y.max(actor("actor-top-C").y));
        assert!(
            actor("actor-bottom-A").y < actor("actor-bottom-B").y.min(actor("actor-bottom-C").y)
        );
        for id in ["Idle", "IdleBox"] {
            assert!(!layout.nodes.iter().any(|node| {
                node.id == format!("actor-top-{id}") || node.id == format!("actor-bottom-{id}")
            }));
            assert!(
                !layout
                    .edges
                    .iter()
                    .any(|edge| edge.id == format!("lifeline-{id}"))
            );
        }

        let svg = render_sequence_svg_from_text(&hidden_source);
        let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");
        for class in ["actor actor-top", "actor actor-bottom"] {
            let mut names = document
                .descendants()
                .filter(|node| node.has_tag_name("rect") && node.attribute("class") == Some(class))
                .filter_map(|node| node.attribute("name"))
                .collect::<Vec<_>>();
            names.sort_unstable();
            let expected = if class == "actor actor-top" || mirror {
                vec!["A", "ActivatedOnly", "B", "C", "NoteOnly"]
            } else {
                vec![]
            };
            assert_eq!(names, expected, "actor set for {class}, mirror={mirror}");
        }
        let frames = |document: &roxmltree::Document<'_>| {
            document
                .descendants()
                .filter(|node| node.has_tag_name("rect") && node.attribute("class") == Some("rect"))
                .map(|node| {
                    ["x", "y", "width", "height"].map(|name| {
                        node.attribute(name)
                            .expect("box geometry")
                            .parse::<f64>()
                            .expect("numeric box geometry")
                    })
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            frames(&document).len(),
            1,
            "the all-hidden box must disappear"
        );
        let frame = frames(&document)[0];
        assert!(frame.iter().all(|value| value.is_finite()));
        for id in ["A", "C", "NoteOnly", "ActivatedOnly"] {
            let node = actor(&format!("actor-top-{id}"));
            assert!(frame[0] <= node.x - node.width / 2.0);
            assert!(frame[0] + frame[2] >= node.x + node.width / 2.0);
        }
        assert!(!document.descendants().any(|node| {
            node.is_text()
                && node
                    .text()
                    .is_some_and(|text| text.contains("probe-hidden-box"))
        }));
    }
}

#[test]
fn sequence_hidden_middle_actor_preserves_source_message_adjacency() {
    for signal in ["A->>B", "B->>A"] {
        let source = |hide, message: &str| {
            let config = serde_json::json!({
                "look": "classic",
                "sequence": {
                    "hideUnusedParticipants": hide, "width": 150,
                    "actorMargin": 50, "wrapPadding": 10
                }
            });
            format!(
                "---\nconfig: {config}\n---\nsequenceDiagram\nparticipant A\nparticipant Idle\nparticipant B\nloop scope\n{signal}: {message}\nend\n"
            )
        };
        let long_source = source(true, &"W".repeat(96));
        let layout = layout_sequence_from_text(&long_source);
        let short = layout_sequence_from_text(&source(true, "hi"));
        let center = |layout: &SequenceDiagramLayout, id: &str| {
            layout.nodes.iter().find(|node| node.id == id).unwrap().x
        };
        assert_eq!(
            center(&layout, "actor-top-B") - center(&layout, "actor-top-A"),
            200.0
        );
        for id in ["actor-top-A", "actor-top-B"] {
            assert_eq!(center(&layout, id), center(&short, id));
        }
        assert!(!layout.nodes.iter().any(|node| node.id.ends_with("-Idle")));

        let svg = render_sequence_svg_from_text(&long_source);
        let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");
        for id in ["A", "B"] {
            let actor = document
                .descendants()
                .find(|node| {
                    node.has_tag_name("rect")
                        && node.attribute("class") == Some("actor actor-top")
                        && node.attribute("name") == Some(id)
                })
                .unwrap();
            let x = actor.attribute("x").unwrap().parse::<f64>().unwrap();
            let width = actor.attribute("width").unwrap().parse::<f64>().unwrap();
            assert_eq!(x + width / 2.0, center(&layout, &format!("actor-top-{id}")));
        }
        assert!(
            text_rows_by_class(&svg, "messageText")
                .iter()
                .any(|text| text.contains(&"W".repeat(96)))
        );
        assert!(
            !document
                .descendants()
                .any(|node| node.attribute("name") == Some("Idle"))
        );
    }
}

#[test]
fn sequence_single_actor_notes_reserve_space_against_the_visible_neighbor() {
    let long_note = "W".repeat(96);
    let long_note = long_note.as_str();
    for (note, peer, peer_is_left, wrap, text) in [
        ("left of B", "A", true, false, long_note),
        ("right of A", "B", false, false, long_note),
        ("over B", "A", true, false, long_note),
        ("over A", "B", false, false, long_note),
        ("left of B", "A", true, true, ""),
        ("right of A", "B", false, true, ""),
        #[cfg(feature = "math")]
        (
            "right of A",
            "B",
            false,
            true,
            "$$x$$ wide wide wide wide wide wide wide",
        ),
    ] {
        let source = format!(
            "---\nconfig: {{sequence: {{hideUnusedParticipants: true, wrap: {wrap}, actorMargin: 50}}}}\n---\n\
             sequenceDiagram\nparticipant A as nowrap: First visible actor with a wide title\n\
             participant Idle\nparticipant B as nowrap: Second visible actor with a wide title\n\
             A->>B: hi\nNote {note}: {text}\n",
        );
        let layout = layout_sequence_from_text(&source);
        let rect = layout
            .nodes
            .iter()
            .find(|node| node.id.starts_with("note-"))
            .unwrap();
        let peer = layout
            .nodes
            .iter()
            .find(|node| node.id == format!("actor-top-{peer}"))
            .unwrap();
        let clearance = if peer_is_left {
            (rect.x - rect.width / 2.0) - (peer.x + peer.width / 2.0)
        } else {
            (peer.x - peer.width / 2.0) - (rect.x + rect.width / 2.0)
        };
        assert_eq!(
            clearance, 25.0,
            "Note {note}: {text:?} must leave half an actor margin"
        );
        assert!(!layout.nodes.iter().any(|node| node.id.ends_with("-Idle")));
    }
}

#[test]
fn sequence_hidden_wrapped_actor_keeps_the_full_source_row_height() {
    for look in ["classic", "neo"] {
        let source = |hide| {
            let config = serde_json::json!({
                "look": look,
                "sequence": { "hideUnusedParticipants": hide, "wrap": true }
            });
            format!(
                concat!(
                    "---\nconfig: {}\n---\nsequenceDiagram\n",
                    "participant Idle as one<br/>two<br/>three<br/>four<br/>five<br/>six\n",
                    "participant A\nparticipant B\nA->>B: hi\n"
                ),
                config
            )
        };
        let full = layout_sequence_from_text(&source(false));
        let hidden_source = source(true);
        let visible = layout_sequence_from_text(&hidden_source);
        let full_row_height = full
            .nodes
            .iter()
            .filter(|node| node.id.starts_with("actor-top-"))
            .map(|node| node.height)
            .fold(0.0_f64, f64::max);
        assert!(
            full_row_height > 65.0,
            "the hidden actor must determine the row height"
        );
        for id in ["A", "B"] {
            let actor = visible
                .nodes
                .iter()
                .find(|node| node.id == format!("actor-top-{id}"))
                .unwrap();
            assert_eq!(
                actor.height, full_row_height,
                "{look}: shared row height for {id}"
            );
        }
        for edge in visible
            .edges
            .iter()
            .filter(|edge| edge.id.starts_with("msg-"))
        {
            let source_edge = full
                .edges
                .iter()
                .find(|source| source.id == edge.id)
                .unwrap();
            assert_eq!(
                edge.points[0].y, source_edge.points[0].y,
                "{look}: first message row"
            );
        }
        let svg = render_sequence_svg_from_text(&hidden_source);
        let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");
        assert!(
            !document
                .descendants()
                .any(|node| node.attribute("name") == Some("Idle"))
        );
        for actor in document.descendants().filter(|node| {
            node.has_tag_name("rect") && node.attribute("class") == Some("actor actor-top")
        }) {
            assert_eq!(
                actor.attribute("height").unwrap().parse::<f64>().unwrap(),
                full_row_height
            );
        }
    }
}

#[test]
fn sequence_config_hide_unused_participants_all_hidden_has_finite_bounds() {
    let source = concat!(
        "---\nconfig: {sequence: {hideUnusedParticipants: true}}\n---\n",
        "sequenceDiagram\nparticipant Idle\n",
    );
    let layout = layout_sequence_from_text(source);
    assert!(layout.nodes.is_empty());
    assert!(layout.edges.is_empty());
    let svg = render_sequence_svg_from_text(source);
    let document = roxmltree::Document::parse(&svg).expect("valid empty Sequence SVG");
    assert!(
        !document
            .descendants()
            .any(|node| node.attribute("name") == Some("Idle"))
    );
    let (view_box, _) = root_view_box_and_max_width(&svg);
    assert!(view_box.iter().all(|value| value.is_finite()));
    assert!(view_box[2] > 0.0 && view_box[3] > 0.0);
}

#[test]
fn sequence_svg_supersedes_consecutive_same_kind_lifecycle_declarations() {
    let created = layout_sequence_from_environment(
        concat!(
            "sequenceDiagram\n",
            "participant A\n",
            "create participant B\n",
            "create participant C\n",
            "A->>C: create\n",
        ),
        &RenderEnvironment::deterministic(),
    );
    let created_actor = |id: &str| {
        created
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap_or_else(|| panic!("missing created actor {id}"))
    };
    assert_eq!(
        created_actor("actor-top-B").y,
        created_actor("actor-top-A").y
    );
    assert!(created_actor("actor-top-C").y > created_actor("actor-top-A").y);

    let destroyed = layout_sequence_from_environment(
        concat!(
            "sequenceDiagram\n",
            "participant A\n",
            "participant B\n",
            "destroy A\n",
            "destroy B\n",
            "A--xB: destroy\n",
        ),
        &RenderEnvironment::deterministic(),
    );
    let destroyed_actor = |id: &str| {
        destroyed
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap_or_else(|| panic!("missing destroyed actor {id}"))
    };
    assert!(
        destroyed_actor("actor-bottom-B").y < destroyed_actor("actor-bottom-A").y,
        "only the latest pending destroy declaration should shorten its actor lifeline"
    );
}

#[test]
fn sequence_root_font_size_wins_for_emitted_text_style() {
    let svg = render_sequence_svg_from_fixture_with_options(
        "stress_sequence_font_size_precedence_090.mmd",
        &SvgRenderOptions::default(),
    );
    let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");
    let styled_text = document
        .descendants()
        .filter(|node| {
            node.has_tag_name("text")
                && node.attribute("class").is_some_and(|classes| {
                    classes
                        .split_whitespace()
                        .any(|class| matches!(class, "actor" | "messageText" | "noteText"))
                })
        })
        .collect::<Vec<_>>();

    assert!(!styled_text.is_empty());
    for text in styled_text {
        let style = text.attribute("style").expect("Sequence text inline style");
        assert_eq!(
            inline_style_value(style, "font-size"),
            Some("10px"),
            "the root fontSize must win for emitted Sequence text: {text:?}"
        );
    }
}

#[test]
fn sequence_reverse_message_align_uses_the_normalized_message_interval() {
    let source = "sequenceDiagram\nparticipant A\nparticipant B\nB->>A: reverse\n";
    let wrap_padding = 17.0;
    let render_with_align = |align: &str| {
        let engine = MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
                "sequence": { "messageAlign": align, "wrapPadding": wrap_padding }
            })),
        );
        render_sequence_svg_from_text_with_engine(engine, source)
    };
    let message_position = |svg: &str| {
        let document = roxmltree::Document::parse(svg).expect("valid Sequence SVG");
        let text = document
            .descendants()
            .find(|node| {
                node.has_tag_name("text")
                    && node.attribute("class").is_some_and(|classes| {
                        classes
                            .split_whitespace()
                            .any(|class| class == "messageText")
                    })
            })
            .expect("message text");
        let line = document
            .descendants()
            .find(|node| {
                node.has_tag_name("line")
                    && node.attribute("class").is_some_and(|classes| {
                        classes
                            .split_whitespace()
                            .any(|class| class.starts_with("messageLine"))
                    })
                    && node.attribute("data-et") == Some("message")
            })
            .expect("message line");
        let endpoint = |name: &str| {
            line.attribute(name)
                .unwrap_or_else(|| panic!("message {name}"))
                .parse::<f64>()
                .unwrap_or_else(|_| panic!("numeric message {name}"))
        };
        let x1 = endpoint("x1");
        let x2 = endpoint("x2");
        (
            text.attribute("x")
                .expect("message x")
                .parse::<f64>()
                .expect("numeric message x"),
            text.attribute("text-anchor")
                .expect("message anchor")
                .to_string(),
            x1.min(x2),
            x1.max(x2),
        )
    };

    let left_svg = render_with_align("left");
    let right_svg = render_with_align("right");
    let (left_x, left_anchor, left_edge, _) = message_position(&left_svg);
    let (right_x, right_anchor, _, right_edge) = message_position(&right_svg);

    assert_eq!(left_anchor, "start");
    assert_eq!(right_anchor, "end");
    assert!((left_x - (left_edge + wrap_padding)).abs() < f64::EPSILON);
    assert!((right_x - (right_edge - wrap_padding)).abs() < f64::EPSILON);
}

#[test]
fn sequence_config_note_align_positions_every_wrapped_and_unwrapped_line() {
    for wrap in [false, true] {
        let mut reference_rect = None;
        for (align, anchor) in [("left", "start"), ("center", "middle"), ("right", "end")] {
            let note_margin = 7.25;
            let config = serde_json::json!({
                "look": "classic",
                "sequence": { "noteAlign": align, "noteMargin": note_margin, "wrap": wrap }
            });
            let source = format!(
                "---\nconfig: {config}\n---\nsequenceDiagram\nparticipant A\nparticipant B\nNote over A,B: first<br/>second\n"
            );
            let svg = render_sequence_svg_from_text(&source);
            let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");
            let rect = document
                .descendants()
                .find(|node| node.has_tag_name("rect") && node.attribute("class") == Some("note"))
                .expect("note rectangle");
            let geometry = ["x", "y", "width", "height"].map(|name| {
                rect.attribute(name)
                    .expect("note geometry")
                    .parse::<f64>()
                    .expect("numeric note geometry")
            });
            if let Some(reference) = reference_rect {
                assert_eq!(geometry, reference, "noteAlign must preserve note geometry");
            } else {
                reference_rect = Some(geometry);
            }
            let [left, _, width, _] = geometry;
            let expected_x = match anchor {
                "start" => (left + note_margin).round(),
                "end" => (left + width - note_margin).round(),
                _ => left + width / 2.0,
            };
            let texts = document
                .descendants()
                .filter(|node| {
                    node.has_tag_name("text") && node.attribute("class") == Some("noteText")
                })
                .collect::<Vec<_>>();
            assert_eq!(texts.len(), 2, "both note lines must survive, wrap={wrap}");
            for text in texts {
                assert_eq!(text.attribute("text-anchor"), Some(anchor));
                for node in std::iter::once(text)
                    .chain(text.children().filter(|node| node.has_tag_name("tspan")))
                {
                    let x = node
                        .attribute("x")
                        .expect("note text x")
                        .parse::<f64>()
                        .unwrap();
                    assert!(
                        (x - expected_x).abs() < 0.001,
                        "{align} note x, wrap={wrap}"
                    );
                }
            }
            assert_eq!(text_rows_by_class(&svg, "noteText"), ["first", "second"]);
        }
    }
}

#[test]
fn sequence_wrap_directives_preserve_text_and_nowrap_boundary() {
    let svg = render_sequence_svg_from_fixture_with_options(
        "stress_br_in_messages_notes_011.mmd",
        &SvgRenderOptions::default(),
    );
    let message_rows = text_rows_by_class(&svg, "messageText");
    let wrapped_start = message_rows
        .iter()
        .position(|row| row.starts_with("This is a longer message"))
        .expect("wrapped message start");
    let nowrap_start = message_rows
        .iter()
        .position(|row| row.starts_with("This message should not wrap"))
        .expect("nowrap message");

    assert_eq!(
        message_rows[wrapped_start..nowrap_start].join(" "),
        "This is a longer message that should be wrapped by Mermaid's default behavior"
    );
    assert_eq!(
        &message_rows[nowrap_start..],
        ["This message should not wrap even if it is long long long long long"]
    );
}

#[test]
fn sequence_long_notes_wrap_consistently_without_losing_text() {
    let expected_text = "Extremely utterly long line of longness which had previously overflown the actor box as it is much longer than what it should be";
    let mut reference_rows: Option<Vec<String>> = None;
    let mut reference_width: Option<f64> = None;
    for fixture in [
        "upstream_cypress_sequencediagram_spec_should_render_long_notes_wrapped_inline_left_of_actor_026.mmd",
        "upstream_cypress_sequencediagram_v2_spec_should_render_wrapped_long_notes_left_of_control_019.mmd",
    ] {
        let svg =
            render_sequence_svg_from_fixture_with_options(fixture, &SvgRenderOptions::default());
        let note_rows = text_rows_by_class(&svg, "noteText");
        let note_rect = extract_self_closing_tags(&svg, "rect")
            .into_iter()
            .find(|tag| tag.contains(r#"class="note""#))
            .expect("wrapped note rectangle");

        assert!(
            note_rows.len() > 1,
            "wrap-enabled long note must use multiple rows for {fixture}: {note_rows:?}"
        );
        assert_eq!(note_rows.join(" "), expected_text, "text loss in {fixture}");

        let width = attr_f64(note_rect, "width").expect("note width");
        assert!(
            width.is_finite() && width > 0.0,
            "invalid width for {fixture}"
        );
        if let Some(reference_rows) = &reference_rows {
            assert_eq!(
                &note_rows, reference_rows,
                "equivalent Sequence variants must wrap identically"
            );
            assert_eq!(
                width.to_bits(),
                reference_width.expect("reference width").to_bits(),
                "equivalent Sequence variants must use identical deterministic widths"
            );
        } else {
            reference_rows = Some(note_rows);
            reference_width = Some(width);
        }
    }
}

#[test]
fn sequence_wrap_true_splits_the_first_message_without_losing_text() {
    let fixture =
        "upstream_cypress_sequencediagram_spec_should_render_with_wrapping_enabled_048.mmd";
    let svg = render_sequence_svg_from_fixture_with_options(fixture, &SvgRenderOptions::default());
    let message_rows = text_rows_by_class(&svg, "messageText");

    let expected = "Hello John, how are you today? I'm feeling quite verbose today.";
    let row_count = (1..=message_rows.len())
        .find(|&end| message_rows[..end].join(" ") == expected)
        .expect("first message must be reconstructable from leading rows");
    assert!(
        row_count > 1,
        "wrap=true must split the first long message: {message_rows:#?}"
    );
}

#[test]
fn sequence_critical_wrap_responds_to_controlled_width_boundaries() {
    let source = std::fs::read_to_string(
        workspace_root()
            .join("fixtures")
            .join("sequence")
            .join("upstream_critical_without_options_spec.mmd"),
    )
    .expect("critical fixture");
    let measurer =
        DeterministicTextMeasurer::default().with_width_callback(|text, style| match text {
            "[Establish a" => 90.0,
            "[Establish a connection" => 160.0,
            "connection to the" => 125.0,
            "connection to the DB]" => 170.0,
            "DB]" => 26.0,
            _ => {
                DeterministicTextMeasurer::default()
                    .measure(text, style)
                    .width
            }
        });
    let profile = TextMeasurementProfile::new(
        TextMeasurementProfileIdentity::new(
            MeasurementProfileId::new("test.sequence-critical-browser-bounds").unwrap(),
            "fixture",
        )
        .unwrap(),
        measurer,
    );
    let environment = RenderEnvironment::deterministic()
        .with_text_measurement_policy(TextMeasurementPolicy::uniform(profile));
    let svg = render_sequence_with_environment(&source, &environment).svg;
    let lines = text_rows_by_class(&svg, "loopText");
    assert_eq!(lines, vec!["[Establish a", "connection to the", "DB]"]);
}

#[test]
fn sequence_fallback_wraps_block_candidates_without_losing_text() {
    let svg = render_sequence_svg_from_fixture_with_options(
        "upstream_critical_without_options_spec.mmd",
        &SvgRenderOptions::default(),
    );
    let loop_lines = text_rows_by_class(&svg, "loopText");

    assert_eq!(
        loop_lines.len(),
        2,
        "the configured critical-title cap must wrap into two rows: {loop_lines:#?}"
    );
    assert_eq!(loop_lines.join(" "), "[Establish a connection to the DB]");
}

#[test]
fn sequence_classic_nested_opt_wraps_from_source_block_width() {
    let fixture = "upstream_cypress_sequencediagram_spec_should_render_a_single_and_nested_opt_with_long_test_overflowing_037.mmd";
    let text = std::fs::read_to_string(
        workspace_root()
            .join("fixtures")
            .join("sequence")
            .join(fixture),
    )
    .expect("fixture");
    // Classic retains the source block width used by this deterministic wrapping oracle.
    // Neo shortens message bounds before calculateLoopBounds derives that width.
    let engine = MermaidEngine::new().with_site_config(
        merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
            "sequence": { "look": "classic" }
        })),
    );
    let svg = render_sequence_svg_from_text_with_engine(engine, &text);
    let group_start = svg
        .find(r#"<g data-et="control-structure" data-id="i17">"#)
        .unwrap_or_else(|| panic!("missing nested opt control group: {svg}"));
    let group_tail = &svg[group_start..];
    let group_end = group_tail
        .find("</g>")
        .unwrap_or_else(|| panic!("unterminated nested opt control group: {group_tail}"));
    let loop_lines: Vec<&str> = extract_paired_tags(&group_tail[..group_end], "text")
        .into_iter()
        .filter(|tag| tag.contains(r#"class="loopText""#))
        .collect();

    assert_eq!(
        loop_lines.len(),
        3,
        "classic nested opt title should use three deterministic lines"
    );
    for (line, expected) in loop_lines.iter().zip([
        "[this is a nested opt",
        "with a long title that",
        "will overflow]",
    ]) {
        assert!(
            line.contains(&format!(">{expected}</tspan>")),
            "unexpected nested opt title line: {line}"
        );
    }
}

#[test]
fn sequence_layout_json_preserves_family_wire_shape() {
    for fixture in [
        "upstream_cypress_sequencediagram_spec_should_render_a_single_and_nested_opt_with_long_test_overflowing_037.mmd",
        "upstream_alt_multiple_elses_spec.mmd",
        "upstream_par_multiple_ands_spec.mmd",
        "upstream_critical_with_options_spec.mmd",
    ] {
        let layout_json = sequence_layout_json_from_fixture(fixture);
        assert_eq!(
            layout_json.pointer("/meta/diagram_type"),
            Some(&serde_json::Value::String("sequence".to_string())),
            "unexpected Sequence metadata projection for {fixture}"
        );
        assert_eq!(
            layout_json.pointer("/semantic/type"),
            Some(&serde_json::Value::String("sequence".to_string())),
            "unexpected Sequence semantic projection for {fixture}"
        );
        assert!(
            layout_json
                .pointer("/semantic/messages")
                .is_some_and(serde_json::Value::is_array),
            "Sequence semantic messages must remain an array for {fixture}: {layout_json:?}"
        );
        let layout = layout_json
            .pointer("/layout/SequenceDiagram")
            .and_then(serde_json::Value::as_object)
            .unwrap_or_else(|| {
                panic!("missing SequenceDiagram layout projection for {fixture}: {layout_json:?}")
            });
        assert!(
            ["nodes", "edges", "clusters"]
                .into_iter()
                .all(|key| layout.get(key).is_some_and(serde_json::Value::is_array)),
            "Sequence layout collections must remain arrays for {fixture}: {layout_json:?}"
        );
        assert!(
            layout
                .get("bounds")
                .is_some_and(serde_json::Value::is_object),
            "Sequence layout bounds must remain an object for {fixture}: {layout_json:?}"
        );
    }
}

#[test]
fn sequence_bracketed_block_titles_receive_the_renderer_bracket_pair() {
    let svg = render_sequence_svg_from_text(
        r#"sequenceDiagram
    par [Action 1]
        Alice->>Bob: First
    and [Action 2]
        Bob-->>Alice: Second
    end"#,
    );

    assert!(
        svg.contains(">[[Action 1]]</tspan>"),
        "expected the par title to retain its source brackets and receive renderer brackets: {svg}"
    );
    assert!(
        svg.contains(">[[Action 2]]</text>"),
        "expected the and title to retain its source brackets and receive renderer brackets: {svg}"
    );
}

#[test]
fn sequence_autonumber_renders_decimal_sequence_numbers() {
    let svg = render_sequence_svg_from_text(
        r#"sequenceDiagram
autonumber 10.01 .01
Alice->>Bob:Hello
Bob-->>Alice:Back
Bob->>Alice:Again"#,
    );

    assert!(
        svg.contains(r#"font-size="9px" text-anchor="middle" class="sequenceNumber">10.01</text>"#),
        "expected first decimal sequence number in SVG"
    );
    assert!(
        svg.contains(r#"font-size="9px" text-anchor="middle" class="sequenceNumber">10.02</text>"#),
        "expected second decimal sequence number rounded to hundredths"
    );
    assert!(
        svg.contains(r#"font-size="9px" text-anchor="middle" class="sequenceNumber">10.03</text>"#),
        "expected third decimal sequence number rounded to hundredths"
    );
    assert!(
        !svg.contains("10.019999"),
        "expected decimal sequence numbers to avoid floating point artifacts"
    );
}

#[test]
fn sequence_autonumber_formats_large_numbers_with_ecmascript_text_and_font_size() {
    for (start, expected_text, expected_size) in [
        ("100000000000000000000", "100000000000000000000", "7px"),
        ("1000000000000000000000", "1e+21", "9px"),
    ] {
        let svg = render_sequence_svg_from_text(&format!(
            "---\nconfig:\n  look: classic\n---\nsequenceDiagram\nautonumber {start}\nA->>B: Request\n"
        ));
        let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");
        let numbers: Vec<_> = document
            .descendants()
            .filter(|node| {
                node.has_tag_name("text") && node.attribute("class") == Some("sequenceNumber")
            })
            .collect();
        assert_eq!(numbers.len(), 1);
        assert_eq!(numbers[0].text(), Some(expected_text), "autonumber {start}");
        assert_eq!(
            numbers[0].attribute("font-size"),
            Some(expected_size),
            "autonumber {start}"
        );
    }
}

#[test]
fn sequence_autonumber_zero_preserves_current_index_and_step() {
    let svg = render_sequence_svg_from_text(
        r#"sequenceDiagram
autonumber 0 0
A->>B: first
B-->>A: second
autonumber 10 5
A->>B: nonzero reset
autonumber 0 0
B-->>A: zero reset
A->>B: after zero reset
autonumber 0
A->>B: zero start and default step
B-->>A: after default step
autonumber 30 0
A->>B: nonzero start and retained step
B-->>A: after retained step
"#,
    );

    assert_eq!(
        text_rows_by_class(&svg, "sequenceNumber"),
        ["1", "2", "10", "15", "20", "25", "26", "30", "31"]
    );
}

#[test]
fn sequence_autonumber_off_preserves_and_advances_hidden_state() {
    let svg = render_sequence_svg_from_text(
        r#"sequenceDiagram
participant A
participant B
autonumber 10 5
A->>B: Visible first
autonumber off
A->>B: Hidden first
B-->>A: Hidden second
autonumber
A->>B: Visible resumed"#,
    );

    assert_eq!(
        text_rows_by_class(&svg, "sequenceNumber"),
        vec!["10".to_string(), "25".to_string()],
        "reenabling autonumber should preserve its step and include hidden signals in the counter"
    );
}

#[test]
fn sequence_config_show_sequence_numbers_includes_autonumber_off() {
    let ordinary = "sequenceDiagram\nA->>B: first\nB->>B: self\n";
    let directives = concat!(
        "sequenceDiagram\nautonumber 10 5\nA->>B: first\n",
        "autonumber off\nB->>B: second\nB-->>A: third\n",
        "autonumber\nA->>B: fourth\n",
    );
    for (show, source, expected) in [
        (false, ordinary, vec![]),
        (true, ordinary, vec!["1", "2"]),
        (false, directives, vec!["10", "25"]),
        (true, directives, vec!["10", "15", "20", "25"]),
    ] {
        let engine = MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(
                serde_json::json!({ "sequence": { "showSequenceNumbers": show } }),
            ),
        );
        let svg = render_sequence_svg_from_text_with_engine(engine, source);
        assert_eq!(text_rows_by_class(&svg, "sequenceNumber"), expected);
    }
}

#[test]
fn sequence_config_numbering_keeps_central_circles_bound_to_autonumber() {
    let body = concat!(
        "sequenceDiagram\nparticipant A\nparticipant B\n",
        "A()->>B: plain LTR\nB()->>A: plain RTL\n",
        "autonumber\nA()->>B: numbered LTR\nB()->>A: numbered RTL\n",
        "autonumber off\nA()->>B: off LTR\nB()->>A: off RTL\n",
    );
    for show in [false, true] {
        let engine = MermaidEngine::new().with_site_config(merman_core::presentation::SourcePresentationConfig::from_value(
            serde_json::json!({ "look": "classic", "sequence": { "showSequenceNumbers": show } }),
        ));
        let svg = render_sequence_svg_from_text_with_engine(engine, body);
        let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");
        let center = |id: &str| {
            let actor = document
                .descendants()
                .find(|node| {
                    node.has_tag_name("rect")
                        && node.attribute("class") == Some("actor actor-top")
                        && node.attribute("name") == Some(id)
                })
                .unwrap();
            actor.attribute("x").unwrap().parse::<f64>().unwrap()
                + actor.attribute("width").unwrap().parse::<f64>().unwrap() / 2.0
        };
        let a = center("A");
        let b = center("B");
        let circles = document
            .descendants()
            .filter(|node| {
                node.has_tag_name("circle")
                    && node.attribute("r") == Some("5")
                    && node.attribute("width") == Some("10")
            })
            .map(|node| node.attribute("cx").unwrap().parse::<f64>().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            circles,
            [a, b, a + 16.5, b - 16.5, a, b],
            "showSequenceNumbers={show}"
        );
        let expected = if show {
            vec!["1", "2", "3", "4", "5", "6"]
        } else {
            vec!["3", "4"]
        };
        assert_eq!(text_rows_by_class(&svg, "sequenceNumber"), expected);
    }
}

#[test]
fn sequence_open_line_types_render_without_svg_endpoint_markers() {
    let svg = render_sequence_svg_from_text(
        r#"sequenceDiagram
participant A
participant B
A->B: Headless solid
A-->B: Headless dotted
A->>B: Filled"#,
    );
    let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");
    let message = |id: &str| {
        document
            .descendants()
            .find(|node| node.is_element() && node.attribute("data-id") == Some(id))
            .unwrap_or_else(|| panic!("missing Sequence message {id}: {svg}"))
    };

    let solid_headless = message("i0");
    assert_eq!(solid_headless.attribute("class"), Some("messageLine0"));
    assert_eq!(solid_headless.attribute("marker-start"), None);
    assert_eq!(solid_headless.attribute("marker-end"), None);

    let dotted_headless = message("i1");
    assert_eq!(dotted_headless.attribute("class"), Some("messageLine1"));
    assert_eq!(dotted_headless.attribute("marker-start"), None);
    assert_eq!(dotted_headless.attribute("marker-end"), None);
    assert!(
        dotted_headless
            .attribute("style")
            .is_some_and(|style| style.contains("stroke-dasharray: 3, 3")),
        "dotted headless signal should preserve its stroke style: {svg}"
    );

    let filled = message("i2");
    assert_eq!(filled.attribute("marker-start"), None);
    assert!(
        filled
            .attribute("marker-end")
            .is_some_and(|marker| marker.contains("-arrowhead)")),
        "filled signal should retain its target marker: {svg}"
    );
}

#[test]
fn sequence_headless_strokes_follow_mermaid_neo_endpoint_spacing() {
    for (look, dotted_offset) in [("classic", 0.0), ("neo", 3.0)] {
        let engine = MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
                "look": look
            })),
        );
        let svg = render_sequence_svg_from_text_with_engine(
            engine,
            r#"sequenceDiagram
participant A
participant B
A->B: Headless solid
A-->B: Headless dotted
B->A: Headless solid left
B-->A: Headless dotted left"#,
        );
        let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");
        let endpoints = |id: &str| {
            let message = document
                .descendants()
                .find(|node| node.is_element() && node.attribute("data-id") == Some(id))
                .unwrap_or_else(|| panic!("missing Sequence message {id}: {svg}"));
            assert!(message.attribute("marker-start").is_none());
            assert!(message.attribute("marker-end").is_none());
            let coordinate = |name: &str| {
                message
                    .attribute(name)
                    .unwrap_or_else(|| panic!("missing {name} for Sequence message {id}: {svg}"))
                    .parse::<f64>()
                    .unwrap_or_else(|_| panic!("invalid {name} for Sequence message {id}: {svg}"))
            };
            (coordinate("x1"), coordinate("x2"))
        };

        // buildMessageModel exempts only SOLID_OPEN from the Neo target offset.
        for (solid_id, dotted_id, target_offset) in
            [("i0", "i1", -dotted_offset), ("i2", "i3", dotted_offset)]
        {
            let solid = endpoints(solid_id);
            let dotted = endpoints(dotted_id);
            assert_eq!(solid.0, dotted.0, "{look} headless start");
            assert_eq!(solid.1 + target_offset, dotted.1, "{look} headless target");
        }
    }
}

#[test]
fn sequence_classic_svg_honors_theme_css_options() {
    let svg = render_sequence_svg_from_text_with_engine(
        legacy_init_theme_compat_engine(),
        r##"%%{init: {"sequence": {"look": "classic", "noteFontWeight": 700}, "themeVariables": {"actorBorder": "#220000", "actorBkg": "#330000", "actorTextColor": "#fafafa", "actorLineColor": "#444444", "signalColor": "#555555", "signalTextColor": "#777777", "labelBoxBorderColor": "#888888", "labelBoxBkgColor": "#999999", "labelTextColor": "#aaaaaa", "loopTextColor": "#bbbbbb", "noteBorderColor": "#cccccc", "noteBkgColor": "#dddddd", "noteTextColor": "#eeeeee", "noteFontWeight": 600, "activationBkgColor": "#010203", "activationBorderColor": "#040506", "nodeBorder": "#070809"}}}%%
sequenceDiagram
autonumber
participant Alice
participant Bob
Alice->>Bob: Hello
activate Bob
Note over Alice,Bob: Readable note
loop Retry
Alice-->>Bob: Again
end"##,
    );

    assert!(
        svg.contains(r#".actor{stroke:#220000;fill:#330000;"#),
        "expected actor theme variables in Sequence CSS: {svg}"
    );
    assert!(
        svg.contains(r#"text.actor>tspan{fill:#fafafa;stroke:none;}"#),
        "expected actor text theme color in Sequence CSS: {svg}"
    );
    assert!(
        svg.contains(r#".actor-line{stroke:#444444;}"#),
        "expected actor lifeline theme color in Sequence CSS: {svg}"
    );
    assert!(
        svg.contains(r#".messageLine0{stroke-width:1.5;stroke-dasharray:none;}"#)
            && svg.contains(r#".messageLine0,#merman .messageLine1{stroke:#555555;}"#),
        "expected signal color in the single final Sequence writer rule: {svg}"
    );
    assert!(
        svg.contains(r#".messageText{fill:#777777;stroke:none;}"#),
        "expected signal text color in Sequence CSS: {svg}"
    );
    assert!(
        svg.contains(r#".labelBox{stroke:#888888;fill:#999999;filter:none;}"#),
        "expected label box theme colors in Sequence CSS: {svg}"
    );
    assert!(
        svg.contains(r#".labelText,#merman .labelText>tspan{fill:#aaaaaa;stroke:none;}"#),
        "expected label text theme color in Sequence CSS: {svg}"
    );
    assert!(
        svg.contains(r#".loopText,#merman .loopText>tspan{fill:#bbbbbb;stroke:none;}"#),
        "expected loop text theme color in Sequence CSS: {svg}"
    );
    assert!(
        svg.contains(r#".sectionTitle,#merman .sectionTitle>tspan{fill:#bbbbbb;stroke:none;}"#),
        "expected section title theme color in Sequence CSS: {svg}"
    );
    assert!(
        svg.contains(r#".note{stroke:#cccccc;fill:#dddddd;}"#),
        "expected note theme colors in Sequence CSS: {svg}"
    );
    assert!(
        svg.contains(r#".noteText,#merman .noteText>tspan{fill:#eeeeee;stroke:none;}"#),
        "expected note text theme color without a tspan weight override in Sequence CSS: {svg}"
    );
    let document = roxmltree::Document::parse(&svg).expect("Sequence SVG");
    let note_text = document
        .descendants()
        .find(|node| node.has_tag_name("text") && node.attribute("class") == Some("noteText"))
        .expect("note text");
    assert_eq!(
        inline_style_value(note_text.attribute("style").unwrap(), "font-weight"),
        Some("700"),
        "the configured note weight must reach the text that note tspans inherit"
    );
    assert!(
        svg.contains(r#".activation0{fill:#010203;stroke:#040506;}"#),
        "expected activation theme colors in Sequence CSS: {svg}"
    );
    assert!(
        svg.contains(r#"g rect.rect{filter:"#) && svg.contains(r#"stroke:#070809;"#),
        "expected Sequence rect node border theme color in CSS: {svg}"
    );
}

#[cfg(feature = "math")]
fn assert_sequence_math_glyph_color(root: roxmltree::Node<'_, '_>, expected: [f64; 4]) {
    let root = if root.has_tag_name("use") {
        let target = root
            .attribute("href")
            .and_then(|href| href.strip_prefix('#'))
            .expect("native math instance references a local definition");
        root.document()
            .descendants()
            .find(|node| node.attribute("id") == Some(target))
            .expect("native math definition exists")
    } else {
        root
    };
    let mut painted_glyphs = 0;
    for glyph in root.descendants().filter(|node| {
        matches!(node.tag_name().name(), "path" | "line" | "rect" | "text")
            && !node
                .ancestors()
                .any(|ancestor| ancestor.has_tag_name("template"))
    }) {
        for (paint, opacity) in [("fill", "fill-opacity"), ("stroke", "stroke-opacity")] {
            let Some(value) = glyph.attribute(paint).filter(|value| *value != "none") else {
                continue;
            };
            let color = merman_markup::theme_color::ThemeColor::parse(value)
                .unwrap_or_else(|error| panic!("invalid math glyph {paint} {value}: {error}"))
                .rgba_channels();
            let opacity = glyph
                .attribute(opacity)
                .map_or(1.0, |value| value.parse::<f64>().unwrap());
            for (actual, expected) in [color.red, color.green, color.blue, color.alpha * opacity]
                .into_iter()
                .zip(expected)
            {
                assert!(
                    (actual - expected).abs() < 0.00001,
                    "math glyph {paint} {value}: {actual} != {expected}"
                );
            }
            painted_glyphs += 1;
        }
    }
    assert!(
        painted_glyphs > 0,
        "prepared occurrence must draw colored math glyphs"
    );
}

#[cfg(feature = "math")]
#[test]
fn sequence_math_css_colors_reach_browser_and_native_glyphs() {
    for (color, expected) in [
        ("#ff0000", [255.0, 0.0, 0.0, 1.0]),
        ("#ff000080", [255.0, 0.0, 0.0, 128.0 / 255.0]),
        ("rgb(12,34,56)", [12.0, 34.0, 56.0, 1.0]),
        ("hsl(120,100%,50%)", [0.0, 255.0, 0.0, 1.0]),
        ("rebeccapurple", [102.0, 51.0, 153.0, 1.0]),
        ("transparent", [0.0, 0.0, 0.0, 0.0]),
    ] {
        let engine = MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
                "theme": "base", "themeVariables": {"signalTextColor": color}
            })),
        );
        let parsed = engine
            .parse_diagram_for_render_model_sync(
                "sequenceDiagram\nA->>B: $$x^2$$\n",
                ParseOptions::strict(),
            )
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic()
            .with_compiled_math_renderer()
            .begin_session()
            .unwrap();
        let rendered = family::prepare(&parsed, &LayoutOptions::default(), session)
            .unwrap()
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        let wrapper = document
            .descendants()
            .find(|node| node.attribute("class") == Some("merman-prepared-math"))
            .unwrap();
        assert_sequence_math_glyph_color(wrapper, expected);
        drop(document);
        let native = rendered
            .finalize_resvg(&merman_render::svg::SvgPipeline::resvg_safe())
            .unwrap();
        let document = roxmltree::Document::parse(native.svg().as_str()).unwrap();
        let projection = document
            .descendants()
            .find(|node| node.attribute("class") == Some("merman-prepared-math-native"))
            .unwrap();
        assert_sequence_math_glyph_color(projection, expected);
    }
}

#[test]
fn sequence_explicit_config_typography_reaches_measurement_and_terminal_writers() {
    let engine = MermaidEngine::new().with_site_config(
        merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
            "fontFamily": "Courier New",
            "fontSize": 23,
            "fontWeight": 700,
            "themeVariables": {"fontFamily": "Excalifont"},
        })),
    );
    let source = r#"sequenceDiagram
autonumber
box Config Team
participant Alice as Config Actor
participant Bob
end
Alice->>Bob: Config Message
Note over Alice,Bob: Config Note
loop Config Loop
Bob-->>Alice: Reply
end"#;
    let measurement_parsed = parse_sequence_for_render(&engine, source);
    let host = Arc::new(RecordingSequenceHost::new(SequenceHostResponse::Missing));
    let measurement_identity = TextMeasurementProfileIdentity::new(
        MeasurementProfileId::new("sequence-config-typography").expect("valid profile id"),
        "1",
    )
    .expect("valid measurement profile identity");
    let measurement_policy = TextMeasurementPolicy::host_display(
        measurement_identity,
        host.clone(),
        TextMeasurementPhase::ALL,
    );
    let measurement_session = RenderEnvironment::deterministic()
        .with_text_measurement_policy(measurement_policy)
        .begin_session()
        .expect("begin configured Sequence measurement session");
    let _ = family::prepare(
        &measurement_parsed,
        &LayoutOptions::default(),
        measurement_session,
    )
    .expect("prepare configured Sequence measurement artifact");
    let requests = host.snapshot();
    for text_fragment in [
        "Config Team",
        "Config Actor",
        "Config Message",
        "Config Note",
        "Config Loop",
    ] {
        assert!(
            requests.iter().any(|exchange| {
                let request = &exchange.request;
                request.text.contains(text_fragment)
                    && request.font_family.as_deref() == Some("Courier New")
                    && request.font_size_bits == f64::to_bits(23.0)
                    && request.font_weight.as_deref() == Some("700")
            }),
            "layout measurement must consume explicit config typography for {text_fragment:?}"
        );
    }

    let canonical_2 = parse_sequence_for_render(&engine, source);
    let rendered = family::prepare(
        &canonical_2,
        &LayoutOptions::default(),
        RenderEnvironment::deterministic()
            .begin_session()
            .expect("begin configured Sequence render session"),
    )
    .expect("prepare configured Sequence render")
    .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
    .expect("render configured Sequence SVG");
    let document = roxmltree::Document::parse(rendered.svg()).expect("valid config-only SVG");
    for (class_name, text_fragment) in [
        ("text", "Config Team"),
        ("actor-box", "Config Actor"),
        ("messageText", "Config Message"),
        ("noteText", "Config Note"),
        ("loopText", "Config Loop"),
    ] {
        assert_sequence_role_text_style(
            &document,
            class_name,
            text_fragment,
            "Courier New",
            "23px",
            "700",
            "normal",
        );
    }

    let sequence_number = document
        .descendants()
        .find(|node| node.has_tag_name("text") && node.attribute("class") == Some("sequenceNumber"))
        .expect("configured autonumber terminal label");
    let inline = sequence_number
        .attribute("style")
        .expect("configured autonumber role typography style");
    assert_eq!(
        inline_style_value(inline, "font-family"),
        Some("Courier New")
    );
    assert_eq!(inline_style_value(inline, "font-weight"), Some("700"));
    assert_eq!(inline_style_value(inline, "font-style"), Some("normal"));
    assert_eq!(sequence_number.attribute("font-size"), Some("12px"));
}

#[test]
fn sequence_cssom_rejected_root_font_keeps_measurement_and_terminal_ownership_separate() {
    let engine = MermaidEngine::new().with_site_config(
        merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
            "themeVariables": {"fontFamily": "Excalifont"},
        })),
    );
    let source = r#"sequenceDiagram
participant Alice as CSSOM Actor
participant Bob
Alice->>Bob: CSSOM Message
Note over Alice,Bob: CSSOM Note
loop CSSOM Loop
Bob-->>Alice: Reply
end"#;
    let host = Arc::new(RecordingSequenceHost::new(SequenceHostResponse::Missing));
    let measurement_identity = TextMeasurementProfileIdentity::new(
        MeasurementProfileId::new("sequence-cssom-font-owner").expect("valid profile id"),
        "1",
    )
    .expect("valid measurement profile identity");
    let measurement_policy = TextMeasurementPolicy::host_display(
        measurement_identity,
        host.clone(),
        TextMeasurementPhase::ALL,
    );
    let measurement_session = RenderEnvironment::deterministic()
        .with_text_measurement_policy(measurement_policy)
        .begin_session()
        .expect("begin Sequence CSSOM font measurement session");
    let canonical_3 = parse_sequence_for_render(&engine, source);
    let _ = family::prepare(&canonical_3, &LayoutOptions::default(), measurement_session)
        .expect("prepare Sequence CSSOM font measurement artifact");
    let requests = host.snapshot();

    for text_fragment in ["CSSOM Actor", "CSSOM Message", "CSSOM Note", "CSSOM Loop"] {
        let matching = requests
            .iter()
            .filter(|exchange| {
                exchange.request.text.contains(text_fragment)
                    && exchange.request.operation
                        == TextMeasurementOperation::MermaidCalculateTextDimensions
            })
            .collect::<Vec<_>>();
        assert!(
            !matching.is_empty(),
            "expected layout measurement requests for {text_fragment:?}"
        );
        let configured = matching
            .iter()
            .filter(|exchange| exchange.request.font_family.as_deref() != Some("sans-serif"))
            .collect::<Vec<_>>();
        assert!(
            !configured.is_empty()
                && configured.iter().all(|exchange| {
                    exchange.request.font_family.as_deref()
                        == Some("\"trebuchet ms\", verdana, arial, sans-serif;")
                }),
            "Mermaid calculateTextDimensions must preserve the source declaration and its CSSOM fallback for {text_fragment:?}: {matching:#?}"
        );
    }

    for (text_fragment, operations) in [
        (
            "CSSOM Message",
            [
                TextMeasurementOperation::RawBBoxWidth,
                TextMeasurementOperation::RawBBoxHeight,
            ],
        ),
        (
            "CSSOM Note",
            [
                TextMeasurementOperation::TspanBBoxWidth,
                TextMeasurementOperation::TspanBBoxHeight,
            ],
        ),
    ] {
        for operation in operations {
            let matching = requests
                .iter()
                .filter(|exchange| {
                    exchange.request.text.contains(text_fragment)
                        && exchange.request.operation == operation
                })
                .collect::<Vec<_>>();
            assert!(
                !matching.is_empty()
                    && matching.iter().all(|exchange| {
                        exchange.request.font_family.as_deref() == Some("Excalifont")
                    }),
                "terminal {operation:?} requests must use the CSSOM-effective inherited font for {text_fragment:?}: {matching:#?}"
            );
        }
    }
}

#[test]
fn sequence_popup_without_typed_fonts_keeps_legacy_row_geometry() {
    let svg = render_sequence_svg_from_text_with_engine(
        MermaidEngine::new(),
        "---\nconfig: {sequence: {forceMenus: true, mirrorActors: false}}\n---\nsequenceDiagram\nparticipant A\nlinks A: {\"Second\": \"https://example.com/second\", \"First\": \"https://example.com/first\"}",
    );
    let document = roxmltree::Document::parse(&svg).unwrap();
    let popup = document
        .descendants()
        .find(|node| node.attribute("class") == Some("actorPopupMenu"))
        .unwrap();
    let panel = popup
        .descendants()
        .find(|node| node.has_tag_name("rect"))
        .unwrap();
    let top = panel.attribute("y").unwrap().parse::<f64>().unwrap();
    assert_eq!(panel.attribute("height"), Some("80"));
    let rows = popup
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .map(|node| {
            (
                node.first_element_child().and_then(|span| span.text()),
                node.attribute("y").unwrap().parse::<f64>().unwrap() - top,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(rows, [(Some("Second"), 30.0), (Some("First"), 60.0)]);
}

#[test]
fn sequence_note_width_expands_for_literal_br_backslash_t_with_fallback_profile() {
    let path = workspace_root()
        .join("fixtures")
        .join("sequence")
        .join("html_br_variants_and_wrap.mmd");
    let text = std::fs::read_to_string(&path).expect("fixture");

    let layout = layout_sequence_from_environment(&text, &RenderEnvironment::deterministic());

    let note = layout
        .nodes
        .iter()
        .find(|n| n.id == "note-7")
        .expect("expected note-7 layout node");

    // Mermaid's text-dimension probe treats the escaped `<br \t/>` as literal single-run text,
    // then adds the normal note padding. The reusable fallback profile must preserve that semantic
    // expansion without encoding the fixture's browser-specific width.
    assert!(
        note.width > 150.0 && note.width.is_finite(),
        "expected literal escaped <br> note to expand beyond the default width, got {}",
        note.width
    );
}

#[test]
fn sequence_alt_multiple_elses_separators_touch_frame_edges() {
    let svg = render_sequence_svg_from_fixture("upstream_alt_multiple_elses_spec.mmd");

    let line_tags = extract_self_closing_tags(&svg, "line");
    let loop_lines: Vec<&str> = line_tags
        .into_iter()
        .filter(|t| t.contains(r#"class="loopLine""#))
        .collect();

    let dashed_separators: Vec<&str> = loop_lines
        .iter()
        .copied()
        .filter(|t| t.contains("stroke-dasharray: 3, 3"))
        .collect();
    assert_eq!(
        dashed_separators.len(),
        2,
        "expected 2 dashed separators for 3 alt sections"
    );

    let y0 = attr_f64(dashed_separators[0], "y1").expect("sep y1");
    let y1 = attr_f64(dashed_separators[1], "y1").expect("sep y1");
    assert!(
        y0 < y1,
        "expected section separators to increase monotonically, got {y0} then {y1}"
    );

    let mut frame_min_x = f64::INFINITY;
    let mut frame_max_x = f64::NEG_INFINITY;
    for t in &loop_lines {
        if t.contains("style=") {
            continue;
        }
        let (Some(x1), Some(x2)) = (attr_f64(t, "x1"), attr_f64(t, "x2")) else {
            continue;
        };
        if (x1 - x2).abs() <= 0.0001 {
            frame_min_x = frame_min_x.min(x1);
            frame_max_x = frame_max_x.max(x1);
        }
    }
    assert!(frame_min_x.is_finite() && frame_max_x.is_finite());

    for sep in dashed_separators {
        let x1 = attr_f64(sep, "x1").expect("sep x1");
        let x2 = attr_f64(sep, "x2").expect("sep x2");
        assert!(
            x1 <= frame_min_x + 0.0001,
            "expected separator x1 ({x1}) to touch frame left edge ({frame_min_x})"
        );
        assert!(
            x2 >= frame_max_x - 0.0001,
            "expected separator x2 ({x2}) to touch frame right edge ({frame_max_x})"
        );
    }
}

#[test]
fn sequence_zed_59651_nested_frame_headers_follow_the_preceding_note() {
    let svg = render_sequence_svg_from_text(
        r#"sequenceDiagram
    participant S as Server
    participant C as Client

    Note over S: ① Initialize connection
    loop for each request
        alt request is valid
            S->>C: process normally
        else
            S-->>C: return error
        end
    end
"#,
    );
    let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");

    let note = document
        .descendants()
        .find(|node| {
            node.is_element()
                && node.tag_name().name() == "rect"
                && node.attribute("class") == Some("note")
        })
        .expect("issue fixture note");
    let note_bottom = note
        .attribute("y")
        .expect("note y")
        .parse::<f64>()
        .expect("numeric note y")
        + note
            .attribute("height")
            .expect("note height")
            .parse::<f64>()
            .expect("numeric note height");

    let control_group = |title: &str| {
        document
            .descendants()
            .find(|node| {
                node.is_element()
                    && node.tag_name().name() == "g"
                    && node.attribute("data-et") == Some("control-structure")
                    && node
                        .descendants()
                        .filter(|descendant| descendant.is_text())
                        .filter_map(|descendant| descendant.text())
                        .any(|text| text.contains(title))
            })
            .unwrap_or_else(|| panic!("control structure containing {title:?}"))
    };
    let frame_bounds = |group: roxmltree::Node<'_, '_>| {
        let mut horizontal_ys = group
            .children()
            .filter(|node| {
                node.is_element()
                    && node.tag_name().name() == "line"
                    && node.attribute("class") == Some("loopLine")
                    && node.attribute("style").is_none()
            })
            .filter_map(|node| {
                let y1 = node.attribute("y1")?.parse::<f64>().ok()?;
                let y2 = node.attribute("y2")?.parse::<f64>().ok()?;
                ((y1 - y2).abs() < 0.0001).then_some(y1)
            });
        let top = horizontal_ys.next().expect("frame top");
        let bottom = horizontal_ys.next().expect("frame bottom");
        (top.min(bottom), top.max(bottom))
    };
    let title_y = |group: roxmltree::Node<'_, '_>| {
        group
            .descendants()
            .find(|node| {
                node.is_element()
                    && node.tag_name().name() == "text"
                    && node.attribute("class") == Some("loopText")
            })
            .and_then(|node| node.attribute("y"))
            .and_then(|value| value.parse::<f64>().ok())
            .expect("numeric loop title y")
    };

    let outer_loop = control_group("for each request");
    let inner_alt = control_group("request is valid");
    let (outer_top, outer_bottom) = frame_bounds(outer_loop);
    let (inner_top, inner_bottom) = frame_bounds(inner_alt);
    let outer_title_y = title_y(outer_loop);
    let inner_title_y = title_y(inner_alt);
    const LABEL_BOX_HEIGHT: f64 = 20.0;

    assert!(
        note_bottom < outer_top && outer_top < inner_top,
        "expected note.bottom < outer loop.top < inner alt.top, got \
         {note_bottom} < {outer_top} < {inner_top}: {svg}"
    );
    assert!(
        outer_top < outer_title_y
            && outer_top + LABEL_BOX_HEIGHT < inner_top
            && outer_title_y + LABEL_BOX_HEIGHT < inner_top
            && inner_top < inner_title_y
            && inner_title_y < inner_bottom
            && inner_bottom < outer_bottom,
        "expected nested frames and labels to occupy distinct vertical bands: {svg}"
    );

    let separator_y = inner_alt
        .children()
        .find(|node| {
            node.is_element()
                && node.tag_name().name() == "line"
                && node.attribute("style") == Some("stroke-dasharray: 3, 3;")
        })
        .and_then(|node| node.attribute("y1"))
        .and_then(|value| value.parse::<f64>().ok())
        .expect("numeric alt separator y");
    assert!(
        inner_top + LABEL_BOX_HEIGHT < separator_y
            && inner_title_y + LABEL_BOX_HEIGHT < separator_y
            && separator_y < inner_bottom,
        "expected the alt section separator to advance below its title and stay inside the frame"
    );
}

#[test]
fn sequence_nested_control_envelopes_match_parity_svg_baseline() {
    use sha2::{Digest, Sha256};

    let body = "\
sequenceDiagram
participant A
participant B
loop Outer
  alt First
    opt Optional
      rect rgb(233,234,235)
        A->>+B: Start
        Note left of A: Left extent
        rect rgb(224,225,226)
          B->>B: Self signal
          B-->>-A: Reply
        end
      end
    end
  else Alternate
    par Parallel
      critical Primary
        A->>B: Primary signal
      option Recovery
        break Early exit
          Note right of B: Right extent
          B->>A: Exit
        end
      end
    and Concurrent
      B-->>A: Complete
    end
  end
end
";
    let baselines = [
        (
            "10",
            "fbcfb0e3d797f0b0be14edcefd8c1b3ba1d6db3f6e8d1a7a41c762c24593fd18",
            [
                ("Optional", "-120", "385", "174", "496", &[][..]),
                ("Early exit", "64", "460", "732", "872", &[][..]),
                ("Primary", "-9", "470", "596", "882", &["692"][..]),
                ("Parallel", "44", "480", "551", "983", &["897"][..]),
                ("First", "-130", "490", "129", "993", &["511"][..]),
                ("Outer", "-140", "500", "84", "1003", &[][..]),
            ],
        ),
        (
            "7.3",
            "0983762bc5d490b9c0304d1a8708174430c70af40b05327b54c7e40521ceedbe",
            [
                (
                    "Optional",
                    "-114.6",
                    "376.9",
                    "160.5",
                    "450.1000000000001",
                    &[][..],
                ),
                ("Early exit", "66.7", "457.3", "659.1", "788.3", &[][..]),
                (
                    "Primary",
                    "-9",
                    "464.6",
                    "536.6",
                    "795.5999999999999",
                    &["624.5"][..],
                ),
                (
                    "Parallel",
                    "52.1",
                    "471.9",
                    "497",
                    "885.7999999999998",
                    &["807.8999999999999"][..],
                ),
                (
                    "First",
                    "-121.9",
                    "479.20000000000005",
                    "120.89999999999999",
                    "893.0999999999998",
                    &["462.4000000000001"][..],
                ),
                (
                    "Outer",
                    "-129.2",
                    "486.50000000000006",
                    "81.3",
                    "900.3999999999997",
                    &[][..],
                ),
            ],
        ),
    ];
    for (margin, digest, frames) in baselines {
        let source = format!("---\nconfig:\n  sequence:\n    boxMargin: {margin}\n---\n{body}");
        let svg = render_sequence_svg_from_text(&source);
        let document = roxmltree::Document::parse(&svg).unwrap();
        let blocks: Vec<_> = document
            .descendants()
            .filter(|node| node.attribute("data-et") == Some("control-structure"))
            .collect();
        assert_eq!(blocks.len(), frames.len());
        for (block, (label, left, right, top, bottom, divider_ys)) in blocks.into_iter().zip(frames)
        {
            assert!(
                block
                    .descendants()
                    .filter(roxmltree::Node::is_text)
                    .any(|text| text.text() == Some(&format!("[{label}]")))
            );
            let lines: Vec<_> = block
                .children()
                .filter(|line| {
                    line.has_tag_name("line") && line.attribute("class") == Some("loopLine")
                })
                .map(|line| ["x1", "y1", "x2", "y2"].map(|name| line.attribute(name).unwrap()))
                .collect();
            let mut expected = vec![
                [left, top, right, top],
                [right, top, right, bottom],
                [left, bottom, right, bottom],
                [left, top, left, bottom],
            ];
            expected.extend(divider_ys.iter().map(|&y| [left, y, right, y]));
            assert_eq!(lines, expected, "{label} with boxMargin {margin}");
        }
        assert_eq!(merman_model::hex_lower(&Sha256::digest(svg)), digest);
    }
}

#[test]
fn sequence_issue_86_nested_loop_and_alt_frames_follow_nested_depth() {
    let svg = render_sequence_svg_from_text(
        r#"sequenceDiagram
    participant A
    participant B
    loop Outer loop
        alt Inner branch
            A->>B: Message
        end
    end
"#,
    );
    let document = roxmltree::Document::parse(&svg).expect("valid Sequence SVG");

    let title_y = |label: &str| {
        document
            .descendants()
            .find(|node| {
                node.is_element()
                    && node.tag_name().name() == "text"
                    && node.attribute("class") == Some("loopText")
                    && node
                        .descendants()
                        .filter(|descendant| descendant.is_text())
                        .filter_map(|descendant| descendant.text())
                        .any(|text| text.contains(label))
            })
            .and_then(|node| node.attribute("y"))
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or_else(|| panic!("missing numeric loop title {label:?}: {svg}"))
    };

    let outer_y = title_y("[Outer loop]");
    let inner_y = title_y("[Inner branch]");
    assert!(
        inner_y - outer_y >= 20.0,
        "nested loop and alt labels must occupy separate vertical bands, got outer y={outer_y}, inner y={inner_y}: {svg}"
    );

    let (outer_x1, outer_x2) = sequence_control_frame_x(&svg, "[Outer loop]");
    let (inner_x1, inner_x2) = sequence_control_frame_x(&svg, "[Inner branch]");
    assert!(
        outer_x1 < inner_x1 && outer_x2 > inner_x2,
        "nested frame sides must expand with depth, got outer x={outer_x1}..{outer_x2}, inner x={inner_x1}..{inner_x2}: {svg}"
    );
    assert!(
        (inner_x1 - outer_x1 - 10.0).abs() < 0.0001 && (outer_x2 - inner_x2 - 10.0).abs() < 0.0001,
        "nested frame sides must use Mermaid's box margin, got outer x={outer_x1}..{outer_x2}, inner x={inner_x1}..{inner_x2}: {svg}"
    );
}

#[test]
fn sequence_nested_rect_contributes_to_parent_frame_depth() {
    let svg = render_sequence_svg_from_text(
        r#"sequenceDiagram
    participant A
    participant B
    loop Outer loop
        rect rgb(240,240,240)
            alt Inner branch
                A->>B: Message
            end
        end
    end
"#,
    );
    let (outer_x1, outer_x2) = sequence_control_frame_x(&svg, "[Outer loop]");
    let (inner_x1, inner_x2) = sequence_control_frame_x(&svg, "[Inner branch]");
    assert!(
        outer_x1 < inner_x1 && outer_x2 > inner_x2,
        "the parent frame must remain wider than the nested control frame: {svg}"
    );
    assert!(
        (inner_x1 - outer_x1 - 20.0).abs() < 0.0001 && (outer_x2 - inner_x2 - 20.0).abs() < 0.0001,
        "a nested rect must consume one additional Mermaid sequence-item margin, got outer x={outer_x1}..{outer_x2}, inner x={inner_x1}..{inner_x2}: {svg}"
    );
}

#[test]
fn sequence_rect_block_is_root_level_before_actors() {
    let svg = render_sequence_svg_from_fixture("upstream_rect_block_spec.mmd");

    let fill_pos = svg
        .find(r#"fill="rgb(200, 255, 200)""#)
        .expect("expected rect fill to match directive payload");
    let rect_pos = svg[..fill_pos]
        .rfind("<rect")
        .expect("expected rect tag for fill");
    let rect_end_rel = svg[rect_pos..]
        .find("/>")
        .expect("expected self-closing rect tag");
    let rect_tag = &svg[rect_pos..(rect_pos + rect_end_rel + 2)];
    assert!(rect_tag.contains(r#"class="rect""#), "expected rect class");

    let actor_pos = svg
        .find(r#"class="actor actor-bottom""#)
        .expect("expected bottom actors");
    assert!(
        rect_pos < actor_pos,
        "expected rect blocks to be emitted before actor groups"
    );
}

#[test]
fn sequence_bare_rect_uses_resolved_theme_fill_and_explicit_override() {
    let bare_rect = r#"sequenceDiagram
participant A
participant B
rect
A->>B: Hello
end"#;

    let rect_fill = render_sequence_svg_with_theme_variables(
        bare_rect,
        serde_json::json!({
            "rectBkgColor": "#112233",
            "actorBkg": "#445566"
        }),
    );
    assert!(
        extract_self_closing_tags(&rect_fill, "rect")
            .into_iter()
            .any(|tag| tag.contains(r#"class="rect""#) && tag.contains(r##"fill="#112233""##)),
        "rectBkgColor should be the first bare rect fallback: {rect_fill}"
    );

    let explicit_fill = render_sequence_svg_with_theme_variables(
        &bare_rect.replacen("rect\n", "rect rgb(1, 2, 3)\n", 1),
        serde_json::json!({ "rectBkgColor": "#112233" }),
    );
    assert!(
        extract_self_closing_tags(&explicit_fill, "rect")
            .into_iter()
            .any(|tag| tag.contains(r#"class="rect""#) && tag.contains(r#"fill="rgb(1, 2, 3)""#)),
        "an explicit rect color should override theme fallbacks: {explicit_fill}"
    );
}

#[test]
fn sequence_nested_rect_blocks_render_in_start_order() {
    let svg = render_sequence_svg_from_fixture("upstream_nested_rect_blocks_spec.mmd");

    let outer = svg
        .find(r#"fill="rgb(200, 255, 200)""#)
        .expect("expected outer rect fill");
    let inner = svg
        .find(r#"fill="rgb(0, 0, 0)""#)
        .expect("expected inner rect fill");
    assert!(
        outer < inner,
        "expected nested rect blocks to be emitted in start order"
    );
}

#[test]
fn sequence_notes_render_inline_with_block_frames() {
    let svg = render_sequence_svg_from_fixture("stress_end_in_labels_025.mmd");

    let loop_pos = svg
        .find("[health(end)check]")
        .expect("expected loop frame label");
    let note_pos = svg.find(r#"class="note""#).expect("expected note group");
    let alt_pos = svg
        .find("[should continue]")
        .expect("expected alt frame label");

    assert!(
        loop_pos < note_pos,
        "expected completed loop frame to render before the later note"
    );
    assert!(
        note_pos < alt_pos,
        "expected note to render before its enclosing alt frame closes"
    );
}

#[test]
fn sequence_notes_expand_viewbox_left_for_leftof_notes() {
    let svg = render_sequence_svg_from_fixture("notes_placements.mmd");
    assert!(
        svg.contains(r#"viewBox="-150 -10"#),
        "expected viewBox min_x to expand for left-of notes"
    );
    assert!(
        svg.contains(r#"max-width: 750px"#),
        "expected max-width to reflect expanded viewBox width"
    );
}

#[test]
#[ignore = "documented Sequence root-width residual: deterministic local 570px vs Mermaid 11.16 upstream 567px"]
fn sequence_long_leftof_notes_keep_mermaid_11_16_root_width() {
    for fixture in [
        "upstream_cypress_sequencediagram_spec_should_render_long_notes_wrapped_inline_left_of_actor_026.mmd",
        "upstream_cypress_sequencediagram_v2_spec_should_render_wrapped_long_notes_left_of_control_019.mmd",
    ] {
        let svg = render_sequence_svg_from_fixture(fixture);
        assert!(
            svg.contains(r#"max-width: 567px"#),
            "expected long left-of note fixture {fixture} to keep Mermaid 11.16 root width"
        );
    }
}

#[test]
fn sequence_frontmatter_title_expands_layout_root_y() {
    let path = workspace_root()
        .join("fixtures")
        .join("sequence")
        .join("upstream_html_demos_sequence_sequence_diagram_demos_002.mmd");
    let text = std::fs::read_to_string(&path).expect("fixture");

    let parsed = parse_sequence_for_render(&MermaidEngine::new(), &text);
    assert_eq!(
        parsed.metadata().title.as_deref(),
        Some("With forced menus")
    );
    let RenderSemanticModel::Sequence(model) = parsed.model() else {
        panic!("expected Sequence render model");
    };
    assert!(
        model.title.is_none(),
        "frontmatter title should stay in parse metadata, not the sequence semantic title"
    );

    let environment = RenderEnvironment::deterministic()
        .with_text_measurement_policy(TextMeasurementPolicy::deterministic());
    let layout = layout_sequence_from_environment(&text, &environment);
    let bounds = layout.bounds.as_ref().expect("sequence root bounds");
    assert_eq!(bounds.min_y, -50.0);
}

#[test]
fn sequence_generated_root_typography_shadows_message_config_like_mermaid_11_17_2() {
    let path = workspace_root()
        .join("fixtures")
        .join("sequence")
        .join(
            "upstream_cypress_sequencediagram_spec_should_render_different_message_fonts_when_configured_011.mmd",
        );
    let source = std::fs::read_to_string(path).expect("Sequence configured-font fixture");
    let host = Arc::new(RecordingSequenceHost::new(SequenceHostResponse::Missing));
    let identity = TextMeasurementProfileIdentity::new(
        MeasurementProfileId::new("sequence-mermaid-config-font-precedence")
            .expect("valid profile id"),
        "1",
    )
    .expect("valid measurement profile identity");
    let environment = RenderEnvironment::deterministic().with_text_measurement_policy(
        TextMeasurementPolicy::host_display(identity, host.clone(), TextMeasurementPhase::ALL),
    );
    let observation = render_sequence_with_environment(&source, &environment);
    let requests = host.snapshot();

    for message in ["I'm short", "Short as well"] {
        let matching = requests
            .iter()
            .filter(|exchange| exchange.request.text == message)
            .collect::<Vec<_>>();
        assert!(
            !matching.is_empty(),
            "expected layout measurement requests for {message:?}"
        );
        assert!(
            matching.iter().all(|exchange| {
                exchange.request.font_size_bits == 16.0_f64.to_bits()
                    && exchange.request.font_family.as_deref() != Some("Arial")
            }),
            "Mermaid's generated root typography must shadow sequence.messageFont* during measurement: {matching:#?}"
        );
    }

    let document =
        roxmltree::Document::parse(&observation.svg).expect("valid Sequence configured-font SVG");
    for message in ["I'm short", "Short as well"] {
        let text = document
            .descendants()
            .find(|node| {
                node.has_tag_name("text")
                    && node.attribute("class").is_some_and(|classes| {
                        classes
                            .split_ascii_whitespace()
                            .any(|class| class == "messageText")
                    })
                    && node.text() == Some(message)
            })
            .unwrap_or_else(|| panic!("missing Sequence message {message:?}"));
        let inline = text.attribute("style").expect("message inline style");
        assert_eq!(inline_style_value(inline, "font-size"), Some("16px"));
        assert_eq!(
            inline_style_value(inline, "font-family"),
            None,
            "shadowed role-local Arial must not be reasserted by the terminal writer"
        );
    }
}

#[test]
fn sequence_central_connection_rtl_layout_uses_neo_marker_spacing() {
    let path = workspace_root()
        .join("fixtures")
        .join("sequence")
        .join(
            "upstream_cypress_sequencediagram_v2_spec_should_render_central_connection_with_normal_arrows_right_to_lef_033.mmd",
        );
    let text = std::fs::read_to_string(&path).expect("fixture");

    let environment = RenderEnvironment::deterministic()
        .with_text_measurement_policy(TextMeasurementPolicy::deterministic());
    let layout = layout_sequence_from_environment(&text, &environment);

    let actor_center = |id: &str| {
        layout
            .nodes
            .iter()
            .find(|node| node.id == id)
            .map(|node| node.x)
            .unwrap_or_else(|| panic!("missing node {id}"))
    };

    assert_eq!(actor_center("actor-top-Alice"), 75.0);
    assert_eq!(actor_center("actor-top-Bob"), 443.0);
    assert_eq!(actor_center("actor-top-Charlie"), 820.0);

    let edge = layout
        .edges
        .iter()
        .find(|edge| edge.id == "msg-1")
        .expect("expected first central-connection edge");
    assert_eq!(edge.points.len(), 2);
    assert_eq!(edge.points[0].x, 442.0);
    // The central-connection target boundary is 5px from the actor center; Neo spacing and
    // arrowhead shortening add another 3px each for this right-to-left signal.
    assert_eq!(
        edge.points[1].x,
        actor_center("actor-top-Alice") + 5.0 + 3.0 + 3.0
    );
}

#[test]
fn sequence_central_connection_rtl_svg_uses_layout_actor_centers() {
    let fixture = "upstream_cypress_sequencediagram_v2_spec_should_render_central_connection_with_normal_arrows_right_to_lef_033.mmd";
    let svg = render_sequence_svg_from_fixture(fixture);

    assert!(
        svg.contains(r#"<text x="443" y="37""#),
        "expected Bob top actor center from layout to be preserved in SVG: {svg}"
    );
    assert!(
        svg.contains(r#"<text x="820" y="37""#),
        "expected Charlie top actor center from layout to be preserved in SVG: {svg}"
    );
    assert!(
        extract_self_closing_tags(&svg, "line")
            .into_iter()
            .any(|tag| {
                tag.contains(r#"x1="442""#)
                    && tag.contains(r#"x2="86""#)
                    && tag.contains(r#"class="messageLine"#)
            }),
        "expected first message to preserve layout centers and Neo marker spacing: {svg}"
    );
}

#[cfg(feature = "math")]
#[test]
fn sequence_svg_renders_ratex_math_message_and_note_end_to_end() {
    let text = r#"sequenceDiagram
participant A
participant B
A->>B: $$x^2$$
Note right of B: $$x^2$$
"#;
    let environment = RenderEnvironment::deterministic()
        .with_text_measurement_policy(TextMeasurementPolicy::deterministic())
        .with_compiled_math_renderer();
    let session = environment.begin_session().unwrap();
    let parsed = parse_sequence_for_render(&MermaidEngine::new(), text);
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
        .expect("prepare Sequence artifact");
    let rendered = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .expect("render Sequence artifact");
    let svg = rendered.svg();

    assert!(
        svg.contains(r#"width="0.97153em""#),
        "expected RaTeX inline SVG sizing in sequence labels: {svg}"
    );
    assert!(
        svg.contains(r#"<div style="width: fit-content;""#),
        "expected Sequence math labels to use the KaTeX foreignObject shell: {svg}"
    );
    assert!(
        svg.contains("<path"),
        "expected RaTeX glyph paths in sequence SVG: {svg}"
    );
    assert!(
        !svg.contains("$$x^2$$"),
        "expected math source delimiters to be replaced by rendered SVG: {svg}"
    );
}

#[cfg(feature = "math")]
#[test]
fn sequence_docs_math_fixture_renders_supported_ratex_formulas() {
    let path = workspace_root()
        .join("fixtures")
        .join("sequence")
        .join("upstream_docs_math_sequence_002.mmd");
    let text = std::fs::read_to_string(&path).expect("fixture");

    let environment = RenderEnvironment::deterministic()
        .with_text_measurement_policy(TextMeasurementPolicy::deterministic())
        .with_compiled_math_renderer();
    let session = environment.begin_session().unwrap();
    let parsed = parse_sequence_for_render(&MermaidEngine::new(), &text);
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
        .expect("prepare Sequence artifact");
    let rendered = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .expect("render Sequence artifact");
    let svg = rendered.svg();

    let document = roxmltree::Document::parse(svg).unwrap();
    let inline_formula_count = document
        .descendants()
        .filter(|node| {
            node.has_tag_name("svg")
                && node
                    .attribute("width")
                    .is_some_and(|value| value.ends_with("em"))
                && !node
                    .ancestors()
                    .any(|ancestor| ancestor.has_tag_name("template"))
        })
        .count();
    assert!(
        inline_formula_count >= 7,
        "expected participant, message, and note math labels to render through RaTeX: {svg}"
    );
    assert!(
        !svg.contains(r#"Solve: $$\sqrt{2+2}$$"#) && !svg.contains(r#"Answer: $$2$$"#),
        "expected mixed sequence message formulas to replace source delimiters: {svg}"
    );
}

// Isolate typed effects and geometry from Mermaid's built-in Neo shadow and palette.
#[test]
fn sequence_neo_shadow_and_participant_paints_are_scoped_and_look_specific() {
    for (look, theme, flood) in [
        ("neo", "redux", "#000000"),
        ("neo", "default", "#FFFFFF"),
        ("classic", "redux", ""),
    ] {
        let engine = MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(serde_json::json!({
                "look": look,
                "theme": theme
            })),
        );
        let svg = render_sequence_svg_from_text_with_engine(
            engine,
            "sequenceDiagram\nparticipant Alice\nparticipant Bob\nAlice->>Bob: hello\nactivate Bob\nNote over Bob: note\nBob-->>Alice: done\ndeactivate Bob\n",
        );
        let doc = roxmltree::Document::parse(&svg).expect("Sequence SVG");
        let filters: Vec<_> = doc
            .descendants()
            .filter(|node| {
                node.has_tag_name("filter") && node.attribute("id") == Some("merman-drop-shadow")
            })
            .collect();
        assert_eq!(filters.len(), usize::from(look == "neo"));
        if let Some(filter) = filters.first() {
            assert_eq!(filter.attribute("height"), Some("130%"));
            assert_eq!(filter.attribute("width"), Some("130%"));
            let shadow = filter
                .children()
                .find(|node| node.has_tag_name("feDropShadow"))
                .unwrap();
            assert_eq!(shadow.attribute("flood-color"), Some(flood));
            assert_eq!(shadow.attribute("flood-opacity"), Some("0.06"));
            let definitions: Vec<_> = doc
                .root_element()
                .children()
                .filter(|node| node.has_tag_name("defs"))
                .collect();
            assert_eq!(
                definitions.last().unwrap().first_element_child(),
                Some(*filter)
            );
        }
        for rect in doc.descendants().filter(|node| node.has_tag_name("rect")) {
            let class = rect.attribute("class").unwrap_or("");
            if class.starts_with("actor ") || class.starts_with("activation") || class == "note" {
                assert_eq!(
                    rect.attribute("data-look"),
                    (look == "neo").then_some("neo")
                );
            }
            if class.starts_with("actor ") {
                assert_eq!(
                    rect.attribute("rx"),
                    Some(if look == "neo" { "6" } else { "3" })
                );
                assert_eq!(
                    rect.attribute("filter"),
                    (look == "neo").then_some("url(#merman-drop-shadow)")
                );
            }
        }
    }
}

#[test]
fn sequence_property_fragment_icons_follow_loose_dom_contract() {
    let source = r#"sequenceDiagram
participant P
participant C@{type: collections}
participant Q@{type: queue}
participant D@{type: database}
actor U
properties P: {"icon":" @clock "}
properties C: {"icon":"@computer"}
properties Q: {"icon":"@clock"}
properties D: {"icon":"@database"}
properties U: {"icon":"@clock"}
P->>C: store
C->>Q: enqueue
Q->>D: persist
D->>U: notify
"#;
    for look in ["classic", "neo"] {
        for (security, mirror) in [
            ("strict", true),
            ("antiscript", false),
            ("sandbox", true),
            ("loose", false),
            ("loose", true),
        ] {
            let engine = MermaidEngine::new().with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_value(
                    serde_json::json!({
                        "look": look,
                        "securityLevel": security,
                        "sequence": {"mirrorActors": mirror}
                    }),
                ),
            );
            let svg = render_sequence_svg_from_text_with_engine(engine, source);
            let doc = roxmltree::Document::parse(&svg).expect("Sequence property icons SVG");
            let uses: Vec<_> = doc
                .descendants()
                .filter(|node| node.has_tag_name("use"))
                .collect();
            let copies = if mirror { 2 } else { 1 };
            let expected = if security == "loose" { 3 * copies } else { 0 };
            assert_eq!(uses.len(), expected, "{look}/{security}/{mirror}");
            assert!(!doc.descendants().any(|node| node.has_tag_name("image")));
            for icon in &uses {
                let href = icon.attribute(("http://www.w3.org/1999/xlink", "href"));
                assert!(matches!(href, Some("#clock" | "#computer")));
                assert!(icon.next_sibling_element().unwrap().has_tag_name("text"));
            }
            if security != "loose" {
                continue;
            }
            for (id, href) in [("P", "#clock"), ("C", "#computer"), ("Q", "#clock")] {
                let group = doc
                    .descendants()
                    .find(|node| {
                        node.attribute("data-et") == Some("participant")
                            && node.attribute("data-id") == Some(id)
                    })
                    .unwrap();
                let icon = group
                    .children()
                    .find(|node| node.has_tag_name("use"))
                    .expect("property icon belongs to its participant group");
                assert_eq!(
                    icon.attribute(("http://www.w3.org/1999/xlink", "href")),
                    Some(href)
                );
                if id != "Q" {
                    let rectangle = group
                        .descendants()
                        .find(|node| {
                            node.has_tag_name("rect") && node.attribute("name") == Some(id)
                        })
                        .unwrap();
                    let number = |node: roxmltree::Node<'_, '_>, name| {
                        node.attribute(name).unwrap().parse::<f64>().unwrap()
                    };
                    assert!(
                        (number(icon, "x")
                            - (number(rectangle, "x") + number(rectangle, "width") - 20.0))
                            .abs()
                            <= 1e-6
                    );
                    assert!((number(icon, "y") - number(rectangle, "y") - 10.0).abs() <= 1e-6);
                }
            }
        }
    }
}

#[test]
fn sequence_special_actor_classes_reach_body_nodes_and_mirrored_copies() {
    let source = r#"sequenceDiagram
participant C@{type: collections}
participant Q@{type: queue}
participant D@{type: database}
properties C: {"class":"audit-collections"}
properties Q: {"class":"audit-queue"}
properties D: {"class":"audit-database"}
C->>Q: enqueue
Q->>D: persist
"#;
    for look in ["classic", "neo"] {
        let engine = MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(
                serde_json::json!({"look": look}),
            ),
        );
        let svg = render_sequence_svg_from_text_with_engine(engine, source);
        let doc = roxmltree::Document::parse(&svg).unwrap();
        for placement in ["actor-top", "actor-bottom"] {
            for kind in ["collections", "queue", "database"] {
                let class = format!("audit-{kind} {placement}");
                let bodies: Vec<_> = doc
                    .descendants()
                    .filter(|node| node.attribute("class") == Some(class.as_str()))
                    .collect();
                assert_eq!(bodies.len(), 1, "{look}/{class}");
                let body = bodies[0];
                let label_parent = if kind == "queue" {
                    assert!(body.has_tag_name("g"));
                    assert_eq!(
                        body.descendants()
                            .filter(|node| node.has_tag_name("path"))
                            .count(),
                        2
                    );
                    body
                } else {
                    if kind == "collections" {
                        assert!(body.has_tag_name("rect"));
                        assert_eq!(body.attribute("name"), Some("C"));
                        assert_eq!(body.attribute("fill"), Some("#EDF2AE"));
                        let stacked = body.next_sibling_element().unwrap();
                        assert_eq!(stacked.attribute("class"), Some("actor"));
                        assert_eq!(stacked.attribute("fill"), Some("#EDF2AE"));
                    } else {
                        assert!(body.has_tag_name("g"));
                        assert!(body.children().any(|node| node.has_tag_name("path")));
                    }
                    body.parent().unwrap()
                };
                assert!(label_parent.children().any(|node| {
                    node.has_tag_name("text") && node.attribute("class") == Some("actor actor-box")
                }));
            }
        }
    }
}

#[test]
fn sequence_boxed_destroy_keeps_typed_lifeline_geometry() {
    for look in ["classic", "neo"] {
        let source = format!(
            "---\nconfig:\n  look: {look}\n---\nsequenceDiagram\nparticipant A\nbox transparent Workers\nparticipant B\ndestroy B\nend\nA-xB: stop\nA->>A: after\n"
        );
        let layout = layout_sequence_from_environment(&source, &RenderEnvironment::deterministic());
        let actor = |id: &str| layout.nodes.iter().find(|node| node.id == id).unwrap();
        let bottom = actor("actor-bottom-B");
        assert!(bottom.y < actor("actor-bottom-A").y);
        let lifeline = layout
            .edges
            .iter()
            .find(|edge| edge.id == "lifeline-B")
            .expect("boxed destroyed actor lifeline");
        assert_eq!(lifeline.from, "actor-top-B");
        assert_eq!(lifeline.to, bottom.id);
        assert!(
            (lifeline.points.last().unwrap().y - (bottom.y - bottom.height / 2.0)).abs() <= 1e-6
        );
        let svg = render_sequence_svg_from_text(&source);
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let emitted = doc
            .descendants()
            .find(|node| {
                node.has_tag_name("line")
                    && node.attribute("data-et") == Some("life-line")
                    && node.attribute("data-id") == Some("B")
            })
            .expect("boxed destroyed actor SVG lifeline");
        let y2 = emitted.attribute("y2").unwrap().parse::<f64>().unwrap();
        assert!((y2 - lifeline.points.last().unwrap().y).abs() <= 1e-6);
    }
}

#[test]
fn sequence_neo_participant_type_glyphs_share_band_and_shadow() {
    let source = std::fs::read_to_string(
        workspace_root()
            .join("fixtures")
            .join("sequence")
            .join("participant_types.mmd"),
    )
    .unwrap();
    let engine = MermaidEngine::new().with_site_config(
        merman_core::presentation::SourcePresentationConfig::from_value(
            serde_json::json!({"look": "neo"}),
        ),
    );
    let svg = render_sequence_svg_from_text_with_engine(engine, &source);
    let doc = roxmltree::Document::parse(&svg).expect("Sequence participant-types SVG");
    for (name, kind) in [("boundary", "boundary"), ("C", "control"), ("E", "entity")] {
        let node = doc
            .descendants()
            .find(|node| {
                node.attribute("name") == Some(name) && node.attribute("data-type") == Some(kind)
            })
            .expect("participant glyph");
        if kind == "control" {
            assert_eq!(node.attribute("filter"), None);
            assert_eq!(
                node.descendants()
                    .find(|child| child.has_tag_name("circle"))
                    .and_then(|circle| circle.attribute("filter")),
                Some("url(#merman-drop-shadow)")
            );
        } else {
            assert_eq!(
                node.attribute("filter"),
                Some("url(#merman-drop-shadow)"),
                "{name}"
            );
        }
        let label = node
            .descendants()
            .find(|child| child.has_tag_name("text"))
            .expect("glyph label");
        assert_eq!(
            label.attribute("y"),
            Some("62"),
            "{name} label should share the Neo band"
        );
    }
    let footer_names: Vec<_> = doc
        .descendants()
        .filter(|node| {
            matches!(
                node.attribute("class"),
                Some("actor-man actor-bottom") | Some("actor actor-bottom")
            )
        })
        .filter(|node| matches!(node.attribute("name"), Some("boundary" | "C" | "E")))
        .filter_map(|node| node.attribute("name"))
        .collect();
    assert_eq!(footer_names, ["boundary", "C", "E"]);
}

#[test]
fn sequence_actor_glyphs_follow_overlays_and_precede_messages_and_popups() {
    for look in ["classic", "neo"] {
        for mirror_actors in [false, true] {
            for actor_type in ["actor", "boundary", "control", "entity"] {
                let source = format!(
                    "sequenceDiagram\nparticipant A@{{ \"type\": \"{actor_type}\" }}\nparticipant B\nlinks B: {{\"Docs\": \"https://example.com\"}}\nNote over A: overlay\nloop repeat\nA->>B: ping\nend"
                );
                let engine = MermaidEngine::new().with_site_config(
                    merman_core::presentation::SourcePresentationConfig::from_value(
                        serde_json::json!({
                            "look": look,
                            "sequence": {"mirrorActors": mirror_actors, "forceMenus": true}
                        }),
                    ),
                );
                let svg = render_sequence_svg_from_text_with_engine(engine, &source);
                let doc = roxmltree::Document::parse(&svg).expect("Sequence actor order SVG");
                let children: Vec<_> = doc
                    .root_element()
                    .children()
                    .filter(|n| n.is_element())
                    .collect();
                let note = children
                    .iter()
                    .position(|n| n.attribute("data-et") == Some("note"))
                    .expect("note");
                let control = children
                    .iter()
                    .position(|n| n.attribute("data-et") == Some("control-structure"))
                    .expect("loop");
                let actor = children
                    .iter()
                    .position(|n| {
                        n.attribute("data-id") == Some("A")
                            && n.attribute("data-et") == Some("participant")
                    })
                    .expect("top actor glyph");
                let message = children
                    .iter()
                    .position(|n| n.attribute("data-et") == Some("message"))
                    .expect("message");
                let popup = children
                    .iter()
                    .position(|n| n.attribute("class") == Some("actorPopupMenu"))
                    .expect("popup");
                assert!(
                    note < actor && control < actor && actor < message && message < popup,
                    "{look}/{actor_type}/mirror={mirror_actors}"
                );
                let footer = children.iter().position(|n| {
                    n.has_tag_name("g")
                        && n.attribute("name") == Some("A")
                        && n.attribute("class").is_some_and(|class| {
                            class
                                .split_ascii_whitespace()
                                .any(|part| part == "actor-bottom")
                        })
                });
                if mirror_actors {
                    let footer = footer.expect("bottom actor glyph");
                    assert!(message < footer && footer < popup, "{look}/{actor_type}");
                } else {
                    assert!(footer.is_none(), "{look}/{actor_type}");
                }
            }
        }
    }
}

#[test]
fn sequence_activation_palettes_follow_actor_order_across_creation_and_nesting() {
    let source = "sequenceDiagram\nparticipant Idle\nparticipant A\ncreate participant B\nA->>+B: create\nactivate B\nB-->>A: nested\ndeactivate B\nB-->>-A: done\nactivate A\nA->>B: last\ndeactivate A";
    for theme in ["redux-color", "redux-dark-color", "default"] {
        for look in ["classic", "neo"] {
            for backgrounds in [
                serde_json::json!(["#110000", "#220000", "#330000"]),
                serde_json::json!([]),
            ] {
                let engine = MermaidEngine::new().with_site_config(
                    merman_core::presentation::SourcePresentationConfig::from_value(
                        serde_json::json!({
                            "look": look,
                            "theme": theme,
                            "themeVariables": {
                                "borderColorArray": ["#000011", "#000022"],
                                "bkgColorArray": backgrounds,
                                "mainBkg": "#445566"
                            }
                        }),
                    ),
                );
                let svg = render_sequence_svg_from_text_with_engine(engine, source);
                let doc =
                    roxmltree::Document::parse(&svg).expect("Sequence activation palette SVG");
                let activations: Vec<_> = doc
                    .descendants()
                    .filter(|node| {
                        node.has_tag_name("rect")
                            && node
                                .attribute("class")
                                .is_some_and(|class| class.starts_with("activation"))
                    })
                    .collect();
                assert_eq!(activations.len(), 3);
                for (activation, actor_index) in activations.iter().zip([2, 2, 1]) {
                    if theme == "default" {
                        assert_eq!(activation.attribute("style"), None);
                        continue;
                    }
                    let stroke = if actor_index == 2 {
                        "rgb(0, 0, 17)"
                    } else {
                        "rgb(0, 0, 34)"
                    };
                    let fill = if backgrounds.as_array().unwrap().is_empty() {
                        "rgb(68, 85, 102)"
                    } else if actor_index == 2 {
                        "rgb(51, 0, 0)"
                    } else {
                        "rgb(34, 0, 0)"
                    };
                    let expected = format!("stroke: {stroke}; fill: {fill};");
                    assert_eq!(
                        activation.attribute("style"),
                        Some(expected.as_str()),
                        "{theme}/{look}/actor={actor_index}"
                    );
                }
            }
        }
    }
}

#[test]
fn sequence_popup_text_uses_resolved_actor_font_style() {
    let source = "sequenceDiagram\nparticipant A\nlinks A: {\"Docs\": \"https://example.com\"}";
    for (config, expected_size, expected_weight) in [
        (
            serde_json::json!({
                "fontSize": 22,
                "fontWeight": 600,
                "sequence": {"forceMenus": true}
            }),
            "22px",
            "600",
        ),
        (
            serde_json::json!({
                "sequence": {
                    "forceMenus": true,
                    "actorFontSize": 19,
                    "actorFontWeight": "bold"
                }
            }),
            "16px",
            "bold",
        ),
    ] {
        let svg = render_sequence_svg_from_text_with_engine(
            MermaidEngine::new().with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_value(config),
            ),
            source,
        );
        let doc = roxmltree::Document::parse(&svg).expect("Sequence popup SVG");
        let text = doc
            .descendants()
            .find(|node| {
                node.has_tag_name("g") && node.attribute("class") == Some("actorPopupMenu")
            })
            .and_then(|popup| popup.descendants().find(|node| node.has_tag_name("text")))
            .expect("popup text");
        let style = text.attribute("style").expect("popup style");
        assert_eq!(
            inline_style_value(style, "font-size"),
            Some(expected_size),
            "{style}"
        );
        assert_eq!(
            inline_style_value(style, "font-weight"),
            Some(expected_weight),
            "{style}"
        );
    }
}

#[test]
fn sequence_popup_inherits_actor_rect_height_position_width_and_corner_radius() {
    let source = "sequenceDiagram\nparticipant A as First<br/>Second<br/>Third<br/>Fourth\nlinks A: {\"Docs\": \"https://example.com\", \"A very long popup menu label requiring a wider panel\": \"https://example.com/long\"}";
    for look in ["classic", "neo"] {
        for theme in ["default", "redux-color"] {
            for mirror_actors in [false, true] {
                let engine = MermaidEngine::new().with_site_config(merman_core::presentation::SourcePresentationConfig::from_value(
                    serde_json::json!({
                        "look": look,
                        "theme": theme,
                        "sequence": {"mirrorActors": mirror_actors, "forceMenus": true, "wrap": true},
                        "themeVariables": {"nodeBorderRadius": 22}
                    }),
                ));
                let svg = render_sequence_svg_from_text_with_engine(engine, source);
                let doc = roxmltree::Document::parse(&svg).expect("Sequence popup SVG");
                let actor = doc
                    .descendants()
                    .find(|node| {
                        node.has_tag_name("rect")
                            && node.attribute("name") == Some("A")
                            && node.attribute("class")
                                == Some(if mirror_actors {
                                    "actor actor-bottom"
                                } else {
                                    "actor actor-top"
                                })
                    })
                    .expect("actor rect");
                let popup = doc
                    .descendants()
                    .find(|node| {
                        node.has_tag_name("g") && node.attribute("class") == Some("actorPopupMenu")
                    })
                    .expect("popup");
                let panel = popup
                    .children()
                    .find(|node| node.has_tag_name("rect"))
                    .expect("popup panel");
                assert_eq!(popup.attribute("display"), Some("block !important"));
                assert_eq!(panel.attribute("x"), actor.attribute("x"));
                assert_eq!(panel.attribute("y"), actor.attribute("height"));
                let radius = if look == "neo" { "6" } else { "3" };
                assert_eq!(panel.attribute("rx"), Some(radius));
                assert_eq!(panel.attribute("ry"), Some(radius));
                let actor_height: f64 = actor.attribute("height").unwrap().parse().unwrap();
                assert!(
                    actor_height > 65.0,
                    "wrapped actor must exceed configured height"
                );
                assert!(
                    panel.attribute("width").unwrap().parse::<f64>().unwrap()
                        > actor.attribute("width").unwrap().parse::<f64>().unwrap(),
                    "long link label must widen popup panel"
                );
                let text = popup
                    .descendants()
                    .find(|node| node.has_tag_name("text"))
                    .expect("popup text");
                let text_y: f64 = text.attribute("y").unwrap().parse().unwrap();
                assert_eq!(text_y, actor_height + 30.0);
                let view_box: Vec<f64> = doc
                    .root_element()
                    .attribute("viewBox")
                    .unwrap()
                    .split_whitespace()
                    .map(|n| n.parse().unwrap())
                    .collect();
                let popup_bottom =
                    actor_height + panel.attribute("height").unwrap().parse::<f64>().unwrap();
                assert!(
                    view_box[1] + view_box[3] >= popup_bottom,
                    "popup must fit the root bounds: {look}/{theme}/mirror={mirror_actors}"
                );
            }
        }
    }
}

#[test]
fn sequence_actor_labels_and_popups_share_resolved_weight() {
    let source = "sequenceDiagram\nparticipant A\nlinks A: {\"Docs\": \"https://example.com\"}";
    for (root, expected) in [
        (serde_json::json!("bogus"), None),
        (serde_json::json!(true), None),
        (serde_json::json!("700; fill: red"), None),
        (serde_json::json!("bolder"), Some("bolder")),
        (serde_json::json!("inherit"), Some("inherit")),
        (serde_json::json!(false), Some("700")),
        (serde_json::json!(0), Some("700")),
    ] {
        let config = serde_json::json!({
            "fontWeight": root,
            "sequence": {"actorFontWeight": 700, "forceMenus": true}
        });
        let svg = render_sequence_svg_from_text_with_engine(
            MermaidEngine::new().with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_value(config.clone()),
            ),
            source,
        );
        let doc = roxmltree::Document::parse(&svg).expect("Sequence SVG");
        let texts =
            doc.descendants()
                .filter(|node| {
                    node.has_tag_name("text")
                        && (node.attribute("class").is_some_and(|class| {
                            class.split_whitespace().any(|part| part == "actor")
                        }) || node
                            .ancestors()
                            .any(|ancestor| ancestor.attribute("class") == Some("actorPopupMenu")))
                })
                .collect::<Vec<_>>();
        assert_eq!(texts.len(), 3, "two actor labels and one menu label");
        for text in texts {
            let style = text.attribute("style").expect("text style");
            assert_eq!(
                inline_style_value(style, "font-weight").unwrap_or("400"),
                expected.unwrap_or("400"),
                "{config}: {style}"
            );
            assert_eq!(
                inline_style_value(style, "fill"),
                None,
                "CSS must remain one value"
            );
        }
    }
}

#[test]
fn sequence_numeric_actor_weight_matches_string_in_popup_measurement_and_bounds() {
    let mut outputs = Vec::new();
    for weight in [serde_json::json!(700), serde_json::json!("700")] {
        let config =
            serde_json::json!({"sequence": {"actorFontWeight": weight, "forceMenus": true}});
        let source = format!(
            "---\nconfig: {config}\n---\nsequenceDiagram\nparticipant A\nlinks A: {{\"probe-long-popup-label\": \"https://example.com\"}}"
        );
        let observation = render_sequence_with_host_environment(
            &source,
            SequenceHostResponse::WeightSensitiveMetrics,
            "sequence-weight-probe",
            RenderEnvironment::deterministic(),
        );
        let requests = observation
            .requests
            .iter()
            .filter(|request| request.text == "probe-long-popup-label")
            .collect::<Vec<_>>();
        assert!(
            requests.len() >= 2,
            "root bounds and popup rendering must measure the menu"
        );
        for request in requests {
            assert_eq!(request.font_weight.as_deref(), Some("700"), "{request:?}");
        }
        let doc = roxmltree::Document::parse(&observation.render.svg).expect("Sequence SVG");
        let popup = doc
            .descendants()
            .find(|node| node.attribute("class") == Some("actorPopupMenu"))
            .unwrap();
        let panel = popup
            .children()
            .find(|node| node.has_tag_name("rect"))
            .unwrap();
        let width: f64 = panel.attribute("width").unwrap().parse().unwrap();
        assert!(
            width >= 420.0,
            "font-sensitive host width must reach popup geometry"
        );
        let viewbox = doc
            .root_element()
            .attribute("viewBox")
            .unwrap()
            .split_whitespace()
            .map(|value| value.parse::<f64>().unwrap())
            .collect::<Vec<_>>();
        let x: f64 = panel.attribute("x").unwrap().parse().unwrap();
        assert!(
            viewbox[0] + viewbox[2] >= x + width,
            "root bounds must contain the menu"
        );
        outputs.push(observation.render.svg);
    }
    assert_eq!(
        outputs[0], outputs[1],
        "numeric and string weights must have identical geometry and SVG"
    );
}

#[test]
fn sequence_wrapped_actor_height_uses_host_text_dimensions() {
    for description in [
        "probe-one<br>probe-two<br>probe-three<br>probe-four",
        "probe-one probe-two probe-three probe-four",
    ] {
        for (look, expected_height) in [("classic", 96.0), ("neo", 152.0)] {
            let config = serde_json::json!({
                "look": look,
                "sequence": {"wrap": true, "mirrorActors": false}
            });
            let source = format!(
                "---\nconfig: {config}\n---\nsequenceDiagram\nparticipant A as {description}"
            );
            let observation = render_sequence_with_host_environment(
                &source,
                SequenceHostResponse::WeightSensitiveMetrics,
                "sequence-wrapped-actor-height",
                RenderEnvironment::deterministic(),
            );
            let doc = roxmltree::Document::parse(&observation.render.svg).expect("Sequence SVG");
            let actor = doc
                .descendants()
                .find(|node| {
                    node.has_tag_name("rect")
                        && node.attribute("name") == Some("A")
                        && node.attribute("class") == Some("actor actor-top")
                })
                .expect("actor rectangle");
            assert_eq!(
                actor.attribute("height").unwrap().parse::<f64>().unwrap(),
                expected_height,
                "{look}/{description}: all four host-measured 24px lines must size the participant row"
            );
        }
    }
}

#[test]
fn sequence_box_titles_share_measured_height_and_use_actor_font_when_drawn() {
    let config = serde_json::json!({
        "fontSize": 26,
        "sequence": {"actorFontWeight": 700, "messageFontWeight": 400}
    });
    let source = format!(
        "---\nconfig: {config}\n---\nsequenceDiagram\nbox probe-one<br>probe-two\nparticipant A\nend\nbox probe-other\nparticipant B\nend\nA->>B: hello"
    );
    let observation = render_sequence_with_host_environment(
        &source,
        SequenceHostResponse::WeightSensitiveMetrics,
        "sequence-box-height",
        RenderEnvironment::deterministic(),
    );
    let doc = roxmltree::Document::parse(&observation.render.svg).expect("Sequence SVG");
    let actors = doc
        .descendants()
        .filter(|node| {
            node.has_tag_name("rect") && node.attribute("class") == Some("actor actor-top")
        })
        .collect::<Vec<_>>();
    assert_eq!(actors.len(), 2);
    for actor in actors {
        assert_eq!(
            actor.attribute("y"),
            Some("58"),
            "10px margin plus tallest 48px title"
        );
    }
    let titles = doc
        .descendants()
        .filter(|node| node.has_tag_name("text") && node.attribute("class") == Some("text"))
        .collect::<Vec<_>>();
    assert_eq!(titles.len(), 3, "one text/tspan pair per title line");
    let mut offsets = Vec::new();
    for title in titles {
        assert_eq!(
            title.attribute("y"),
            Some("29"),
            "all boxes share the maximum title height"
        );
        let style = title.attribute("style").expect("title style");
        assert_eq!(
            inline_style_value(style, "font-size"),
            Some("26px"),
            "{style}"
        );
        assert_eq!(
            inline_style_value(style, "font-weight"),
            Some("700"),
            "{style}"
        );
        let tspan = title
            .children()
            .find(|node| node.has_tag_name("tspan"))
            .unwrap();
        offsets.push(tspan.attribute("dy").unwrap().parse::<i32>().unwrap());
    }
    offsets.sort_unstable();
    assert_eq!(offsets, [-13, 0, 13]);
    for request in observation.requests.iter().filter(|request| {
        request.text.starts_with("probe-")
            && request.operation == TextMeasurementOperation::MermaidCalculateTextDimensions
    }) {
        assert_eq!(
            f64::from_bits(request.font_size_bits),
            26.0,
            "box dimensions use the resolved messageFont"
        );
        assert_eq!(request.font_weight.as_deref(), Some("400"));
    }
}

#[test]
fn sequence_box_frames_use_source_padding_and_global_cursor() {
    for (mirror, expected_height) in [(false, 139.0), (true, 264.0)] {
        let config = serde_json::json!({
            "look": "classic",
            "sequence": {"boxMargin": 20, "boxTextMargin": 3, "mirrorActors": mirror}
        });
        let source = format!(
            "---\nconfig: {config}\n---\nsequenceDiagram\nbox probe-one\nparticipant A\nend"
        );
        let observation = render_sequence_with_host_environment(
            &source,
            SequenceHostResponse::WeightSensitiveMetrics,
            "sequence-box-frame",
            RenderEnvironment::deterministic(),
        );
        let doc = roxmltree::Document::parse(&observation.render.svg).unwrap();
        let frame = doc
            .descendants()
            .find(|node| node.has_tag_name("rect") && node.attribute("class") == Some("rect"))
            .unwrap();
        assert_eq!(frame.attribute("x"), Some("-40"));
        assert_eq!(frame.attribute("y"), Some("-10"));
        assert_eq!(frame.attribute("width"), Some("236"));
        assert_eq!(
            frame.attribute("height").unwrap().parse::<f64>().unwrap(),
            expected_height
        );
        let title = doc
            .descendants()
            .find(|node| node.has_tag_name("text") && node.attribute("class") == Some("text"))
            .unwrap();
        assert_eq!(title.attribute("y"), Some("15"));
    }
}

#[test]
fn sequence_unnamed_narrow_box_still_reserves_wrap_padding() {
    let config = serde_json::json!({
        "sequence": {"width": 20, "wrap": true, "boxMargin": 0, "boxTextMargin": 5, "wrapPadding": 10}
    });
    let source = format!("---\nconfig: {config}\n---\nsequenceDiagram\nbox\nparticipant A\nend");
    let observation =
        render_sequence_with_environment(&source, &RenderEnvironment::deterministic());
    let doc = roxmltree::Document::parse(&observation.svg).unwrap();
    let actor = doc
        .descendants()
        .find(|node| {
            node.has_tag_name("rect") && node.attribute("class") == Some("actor actor-top")
        })
        .unwrap();
    assert_eq!(actor.attribute("x"), Some("10"));
    let frame = doc
        .descendants()
        .find(|node| node.has_tag_name("rect") && node.attribute("class") == Some("rect"))
        .unwrap();
    assert_eq!(frame.attribute("x"), Some("0"));
    assert_eq!(frame.attribute("width"), Some("40"));
    assert!(
        !doc.descendants()
            .any(|node| { node.has_tag_name("text") && node.attribute("class") == Some("text") })
    );
}

#[test]
fn sequence_box_wraps_title_before_measurement_and_emission() {
    let source = "---\nconfig: {sequence: {wrap: true}}\n---\nsequenceDiagram\nbox probe-long-one probe-long-two probe-long-three\nparticipant A\nend";
    let observation = render_sequence_with_host_environment(
        source,
        SequenceHostResponse::WeightSensitiveMetrics,
        "sequence-wrapped-box",
        RenderEnvironment::deterministic(),
    );
    let doc = roxmltree::Document::parse(&observation.render.svg).unwrap();
    let actor = doc
        .descendants()
        .find(|node| {
            node.has_tag_name("rect") && node.attribute("class") == Some("actor actor-top")
        })
        .unwrap();
    assert_eq!(actor.attribute("y"), Some("82"));
    let titles = doc
        .descendants()
        .filter(|node| node.has_tag_name("text") && node.attribute("class") == Some("text"))
        .collect::<Vec<_>>();
    assert_eq!(titles.len(), 3);
    let lines = titles
        .iter()
        .map(|node| {
            node.children()
                .find(|child| child.has_tag_name("tspan"))
                .unwrap()
                .text()
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        lines,
        ["probe-long-one", "probe-long-two", "probe-long-three"]
    );
    assert!(
        observation
            .requests
            .iter()
            .filter(|request| { request.text.starts_with("probe-") })
            .all(|request| request.phase == TextMeasurementPhase::SvgBBox
                && request.operation == TextMeasurementOperation::MermaidCalculateTextDimensions)
    );
}

#[test]
fn sequence_box_start_precedes_created_actor_half_width_spacing() {
    let source = "---\nconfig: {look: classic, sequence: {boxMargin: 20, boxTextMargin: 3}}\n---\nsequenceDiagram\nparticipant A\ncreate participant B\nA->>B: hello\nbox probe-one\nparticipant B as Bee\nend";
    let observation = render_sequence_with_host_environment(
        source,
        SequenceHostResponse::WeightSensitiveMetrics,
        "sequence-created-box",
        RenderEnvironment::deterministic(),
    );
    let doc = roxmltree::Document::parse(&observation.render.svg).unwrap();
    let frame = doc
        .descendants()
        .find(|node| node.has_tag_name("rect") && node.attribute("class") == Some("rect"))
        .unwrap();
    let actor = doc
        .descendants()
        .find(|node| {
            node.has_tag_name("rect")
                && node.attribute("class") == Some("actor actor-top")
                && node.attribute("name") == Some("B")
        })
        .unwrap();
    let actor_x = actor.attribute("x").unwrap().parse::<f64>().unwrap();
    let actor_width = actor.attribute("width").unwrap().parse::<f64>().unwrap();
    assert_eq!(
        frame.attribute("x").unwrap().parse::<f64>().unwrap(),
        actor_x - 3.0 - actor_width / 2.0 - 40.0
    );
    assert_eq!(
        frame.attribute("width").unwrap().parse::<f64>().unwrap(),
        actor_width * 1.5 + 6.0 + 80.0
    );
    assert_eq!(
        frame.attribute("y"),
        Some("-10"),
        "created actor's later y must not move the frame"
    );
}

#[test]
fn sequence_empty_box_is_measured_but_not_drawn() {
    let source = "sequenceDiagram\nbox probe-empty\nend\nparticipant A";
    let observation = render_sequence_with_host_environment(
        source,
        SequenceHostResponse::WeightSensitiveMetrics,
        "sequence-empty-box",
        RenderEnvironment::deterministic(),
    );
    let doc = roxmltree::Document::parse(&observation.render.svg).unwrap();
    assert!(
        !doc.descendants()
            .any(|node| node.attribute("class") == Some("rect"))
    );
    assert!(
        !doc.descendants()
            .any(|node| node.attribute("class") == Some("text"))
    );
    let actor = doc
        .descendants()
        .find(|node| {
            node.has_tag_name("rect") && node.attribute("class") == Some("actor actor-top")
        })
        .unwrap();
    assert_eq!(actor.attribute("y"), Some("34"));
}

#[test]
fn sequence_family_fonts_match_measurement_and_svg_with_falsy_or_string_global_size() {
    for (global_size, override_size) in [
        (serde_json::json!(""), None),
        (serde_json::json!(0), None),
        (serde_json::json!("22"), Some(22.0)),
        (serde_json::json!("22px"), Some(22.0)),
    ] {
        let config = serde_json::json!({
            "fontFamily": "",
            "fontSize": global_size,
            "sequence": {
                "actorFontFamily": "serif",
                "actorFontSize": "19px",
                "noteFontFamily": "monospace",
                "noteFontSize": "32",
                "messageFontFamily": "sans-serif",
                "messageFontSize": "12px"
            }
        });
        let source = format!(
            "---\nconfig: {config}\n---\nsequenceDiagram\nparticipant A as probe-actor\nA->>A: probe-message\nNote right of A: probe-note<br/>probe-note-second"
        );
        let observation = render_sequence_with_host_environment(
            &source,
            SequenceHostResponse::Missing,
            "sequence-family-fonts",
            RenderEnvironment::deterministic(),
        );
        let doc = roxmltree::Document::parse(&observation.render.svg).expect("Sequence SVG");
        for (probe, class, family, size, expected_count) in [
            ("probe-actor", "actor", "serif", 19.0, 2),
            ("probe-note", "noteText", "monospace", 32.0, 2),
            ("probe-message", "messageText", "sans-serif", 12.0, 1),
        ] {
            let size: f64 = override_size.unwrap_or(size);
            let requests = observation
                .requests
                .iter()
                .filter(|request| request.text.contains(probe))
                .collect::<Vec<_>>();
            assert!(!requests.is_empty(), "{config}: {probe} must be measured");
            for request in &requests {
                assert_eq!(
                    request.font_size_bits,
                    size.to_bits(),
                    "{config}: {probe} must use the same size in every measurement phase: {request:?}"
                );
            }
            assert!(
                requests
                    .iter()
                    .any(|request| request.font_family.as_deref() == Some(family)),
                "{config}: {probe} must reach its own configured font family"
            );
            let texts = doc
                .descendants()
                .filter(|node| {
                    node.has_tag_name("text")
                        && node
                            .attribute("class")
                            .is_some_and(|value| value.split_whitespace().any(|part| part == class))
                })
                .collect::<Vec<_>>();
            assert_eq!(texts.len(), expected_count, "{config}: {class}");
            for text in texts {
                let style = text.attribute("style").expect("inline font style");
                let expected_size = format!("{size}px");
                assert_eq!(
                    inline_style_value(style, "font-size"),
                    Some(expected_size.as_str()),
                    "{config}: {class} has the wrong size: {style}"
                );
                assert_eq!(
                    inline_style_value(style, "font-family"),
                    Some(family),
                    "{config}: {class} has the wrong family: {style}"
                );
            }
        }
    }
}

#[test]
fn sequence_message_font_size_override_matches_mermaid_cli_baselines() {
    // Mermaid CLI (mmdc) currently does not reflect `sequence.messageFontSize` overrides in the
    // emitted SVG; it sticks to the global `fontSize` defaults. Keep our Stage B output aligned
    // with the upstream baselines under `fixtures/upstream-svgs/sequence`.
    let svg = render_sequence_svg_from_fixture(
        "upstream_cypress_sequencediagram_spec_should_render_different_message_fonts_when_configured_011.mmd",
    );
    assert!(
        svg.contains("font-size: 16px"),
        "expected message/actor text to use the global fontSize (16px) like Mermaid CLI baselines"
    );
    assert!(
        !svg.contains("font-size: 18px"),
        "expected sequence.messageFontSize (18px) to not affect SVG output under the pinned upstream baselines"
    );
}

#[test]
fn sequence_common_breaks_preserve_rows_and_geometry_across_text_roles() {
    for wrap in [false, true] {
        let source = format!(
            "---\nconfig: {{sequence: {{wrap: {wrap}, mirrorActors: false}}}}\n---\nsequenceDiagram\nbox transparent Box<br/>Title\nparticipant A as Service<br/>API\nactor B as User<br/>Client\nend\nA->>B: Request<br/>Body\nNote right of A: Note<br/>Details\nalt Accepted<br/>Result\nA->>B: ok\nelse Rejected<br/>Reason\nB->>A: retry\nend"
        );
        let baseline = render_sequence_svg_from_text(&source);
        assert_eq!(text_rows_by_class(&baseline, "text"), ["Box", "Title"]);
        assert_eq!(
            text_rows_by_class(&baseline, "actor"),
            ["Service", "API", "User", "Client"]
        );
        assert_eq!(
            text_rows_by_class(&baseline, "messageText"),
            ["Request", "Body", "ok", "retry"]
        );
        assert_eq!(
            text_rows_by_class(&baseline, "noteText"),
            ["Note", "Details"]
        );
        assert_eq!(
            text_rows_by_class(&baseline, "loopText"),
            ["[Accepted", "Result]"]
        );
        assert_eq!(
            text_rows_by_class(&baseline, "sectionTitle"),
            ["[Rejected", "Reason]"]
        );

        for br in ["</br>", "</BR\u{feff}/>"] {
            let actual = render_sequence_svg_from_text(&source.replace("<br/>", br));
            assert_eq!(
                actual, baseline,
                "common break spelling must preserve emitted rows, geometry, and viewport: wrap={wrap}, br={br:?}"
            );
        }
    }
}

#[test]
fn sequence_entities_emit_one_layer_without_creating_markup_or_extra_rows() {
    // Both pinned Mermaid 12.1/12.2 packages produce these final textContent values.
    for (encoded, visible) in [
        ("#128512;", "😀"),
        ("#38;#35;128512#59;", "&#128512;"),
        ("#lt;br/#gt;", "<br/>"),
        ("#38;lt#59;br/#38;gt#59;", "&lt;br/&gt;"),
    ] {
        let label = format!("{encoded}<br/><br/>W");
        let source = format!(
            "---\nconfig:\n  sequence:\n    wrap: false\n    mirrorActors: false\n---\nsequenceDiagram\nbox transparent {label}\nparticipant A as {label}\nend\nparticipant B\nA->>B: {label}\nNote over A,B: {label}\nalt {label}\nA->>B: ok\nelse {label}\nA->>B: ok\nend"
        );
        let svg = render_sequence_svg_from_text(&source);
        let doc = roxmltree::Document::parse(&svg).expect("Sequence entity SVG");
        assert!(
            !doc.descendants().any(|node| node.has_tag_name("br")),
            "{encoded}"
        );
        let rows = |class: &str| -> Vec<String> {
            doc.descendants()
                .filter(|node| {
                    node.has_tag_name("text")
                        && node.attribute("class").is_some_and(|classes| {
                            if class == "actor" {
                                classes.split_whitespace().any(|part| part == "actor")
                            } else {
                                classes == class
                            }
                        })
                })
                .map(|node| {
                    node.descendants()
                        .filter(|child| child.is_text())
                        .filter_map(|child| child.text())
                        .collect::<String>()
                })
                .filter(|text| text != "B" && text != "ok")
                .collect()
        };
        for class in ["actor", "text"] {
            assert_eq!(rows(class), [visible, "", "W"], "{encoded}/{class}");
        }
        for class in ["messageText", "noteText"] {
            assert_eq!(rows(class), [visible, "\u{200b}", "W"], "{encoded}/{class}");
        }
        for class in ["loopText", "sectionTitle"] {
            assert_eq!(
                rows(class),
                [
                    format!("[{visible}"),
                    "\u{200b}".to_owned(),
                    "W]".to_owned()
                ],
                "{encoded}/{class}"
            );
        }
    }
}

#[test]
fn sequence_entities_measure_the_emitted_text_with_resolved_weight() {
    for weight in ["400", "700"] {
        for (encoded, visible) in [
            ("#38;#35;128512#59;", "&#128512;"),
            ("#lt;br/#gt;", "<br/>"),
            ("#38;lt#59;br/#38;gt#59;", "&lt;br/&gt;"),
        ] {
            let label = format!("{encoded}<br/><br/>W");
            let source = format!(
                "---\nconfig:\n  sequence:\n    mirrorActors: false\n    wrap: false\n    messageFontWeight: '{weight}'\n    noteFontWeight: '{weight}'\n---\nsequenceDiagram\nparticipant A\nparticipant B\nA->>B: {label}\nNote over A,B: {label}"
            );
            let observation = render_sequence_with_host_environment(
                &source,
                SequenceHostResponse::EntitySensitiveMetrics,
                "sequence-entity-terminal-probe",
                RenderEnvironment::deterministic(),
            );
            let expected = [visible, "\u{200b}", "W"];
            for operation in [
                TextMeasurementOperation::RawBBoxHeight,
                TextMeasurementOperation::TspanBBoxHeight,
            ] {
                let requests: Vec<_> = observation
                    .requests
                    .iter()
                    .filter(|request| {
                        request.phase == TextMeasurementPhase::SvgBBox
                            && request.operation == operation
                            && expected.contains(&request.text.as_str())
                    })
                    .collect();
                assert!(!requests.is_empty(), "{encoded}/{weight}/{operation:?}");
                for rows in requests.chunks(3) {
                    assert_eq!(
                        rows.iter()
                            .map(|request| request.text.as_str())
                            .collect::<Vec<_>>(),
                        expected,
                        "{encoded}/{weight}/{operation:?}"
                    );
                }
                assert!(
                    requests
                        .iter()
                        .all(|request| request.font_weight.as_deref() == Some(weight)),
                    "{requests:?}"
                );
            }
            let layout_requests: Vec<_> = observation
                .requests
                .iter()
                .filter(|request| {
                    request.phase == TextMeasurementPhase::SvgBBox
                        && request.operation == TextMeasurementOperation::TspanBBoxWidth
                })
                .collect();
            assert!(
                layout_requests.iter().any(|request| request.text == visible
                    && request.font_weight.as_deref() == Some(weight)),
                "{layout_requests:?}"
            );
            let doc = roxmltree::Document::parse(&observation.render.svg)
                .expect("Sequence entity host SVG");
            for class in ["messageText", "noteText"] {
                let rows: Vec<_> = doc
                    .descendants()
                    .filter(|node| {
                        node.has_tag_name("text") && node.attribute("class") == Some(class)
                    })
                    .collect();
                let text: Vec<String> = rows
                    .iter()
                    .map(|node| {
                        node.descendants()
                            .filter(|child| child.is_text())
                            .filter_map(|child| child.text())
                            .collect()
                    })
                    .collect();
                assert_eq!(text, expected, "{encoded}/{weight}/{class}");
                let ys: Vec<f64> = rows
                    .iter()
                    .map(|node| node.attribute("y").unwrap().parse().unwrap())
                    .collect();
                let height = if weight == "700" { 17.0 } else { 9.0 };
                assert_eq!(ys[1] - ys[0], height, "{encoded}/{weight}/{class}");
                assert_eq!(ys[2] - ys[1], height, "{encoded}/{weight}/{class}");
            }
        }
    }
}
