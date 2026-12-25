use std::sync::{Arc, Mutex};

use merman_core::{MermaidEngine, ParseOptions};
use merman_render::LayoutOptions;
use merman_render::environment::{
    HostFallbackReason, HostMeasurementResult, HostTextMeasurement, HostTextMeasurementError,
    HostTextMeasurementRequest, HostTextMeasurer, MeasurementProfileId, RenderEnvironment,
    TextMeasurementOperation, TextMeasurementPhase, TextMeasurementPolicy,
    TextMeasurementProfileIdentity, TextMeasurementResultKind, TextMeasurementSource,
};
use merman_render::family;
use merman_render::svg::{SvgDebugOptions, SvgRenderOptions};
use merman_render::text::{TextMetrics, WrapMode};
use merman_render::theme::NativeTheme;
use merman_theme_contract::v2::ThemeCompiler;

#[derive(Debug, Clone, Copy)]
enum HostOutcome {
    Success,
    Missing,
    Invalid,
    Error,
    Mixed,
}

impl HostOutcome {
    fn name(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Missing => "missing",
            Self::Invalid => "invalid",
            Self::Error => "error",
            Self::Mixed => "mixed",
        }
    }

    fn fallback_reason(self, operation: TextMeasurementOperation) -> Option<HostFallbackReason> {
        match self {
            Self::Success => None,
            Self::Missing => Some(HostFallbackReason::Missing),
            Self::Invalid => Some(HostFallbackReason::Invalid),
            Self::Error => Some(HostFallbackReason::Error),
            Self::Mixed if operation == TextMeasurementOperation::ComputedLength => None,
            Self::Mixed => Some(HostFallbackReason::Missing),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct RecordedRequest {
    ordinal: usize,
    operation: TextMeasurementOperation,
    result_kind: TextMeasurementResultKind,
    phase: TextMeasurementPhase,
    text: String,
    font_size_bits: u64,
    font_weight: Option<String>,
    max_width_bits: Option<u64>,
    wrap_mode: WrapMode,
}

struct RecordingFlowchartHost {
    outcome: HostOutcome,
    requests: Mutex<Vec<RecordedRequest>>,
}

impl RecordingFlowchartHost {
    fn new(outcome: HostOutcome) -> Self {
        Self {
            outcome,
            requests: Mutex::new(Vec::new()),
        }
    }

    fn snapshot(&self) -> Vec<RecordedRequest> {
        self.requests.lock().expect("request trace").clone()
    }
}

impl HostTextMeasurer for RecordingFlowchartHost {
    fn measure(&self, request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
        let ordinal = {
            let mut requests = self.requests.lock().expect("request trace");
            let ordinal = requests.len();
            requests.push(RecordedRequest {
                ordinal,
                operation: request.operation,
                result_kind: request.operation.required_result_kind(),
                phase: request.phase,
                text: request.text.to_string(),
                font_size_bits: request.style.font_size.to_bits(),
                font_weight: request.style.font_weight.clone(),
                max_width_bits: request.max_width.map(f64::to_bits),
                wrap_mode: request.wrap_mode,
            });
            ordinal
        };

        match self.outcome {
            HostOutcome::Missing => Ok(None),
            HostOutcome::Invalid => Ok(Some(HostTextMeasurement::Length(f64::NAN))),
            HostOutcome::Error => Err(HostTextMeasurementError::new("recorded host failure")),
            HostOutcome::Success => Ok(Some(valid_measurement(request, ordinal))),
            HostOutcome::Mixed if request.operation == TextMeasurementOperation::ComputedLength => {
                Ok(Some(valid_measurement(request, ordinal)))
            }
            HostOutcome::Mixed => Ok(None),
        }
    }
}

fn valid_measurement(
    request: HostTextMeasurementRequest<'_>,
    ordinal: usize,
) -> HostTextMeasurement {
    // Make callback order observable without materially changing the fixture geometry. If a
    // cache ever suppresses or reorders host requests, every subsequent result will diverge.
    let state_delta = (ordinal % 7) as f64 / 32.0;
    let raw_width = request
        .text
        .lines()
        .map(|line| line.chars().count() as f64 * 8.0)
        .fold(0.0_f64, f64::max)
        + state_delta;
    let max_width = request
        .max_width
        .filter(|width| width.is_finite() && *width > 0.0);
    let line_count = max_width
        .map(|width| (raw_width / width).ceil() as usize)
        .unwrap_or(1)
        .max(request.text.lines().count())
        .max(1)
        .min(request.text.len().saturating_add(1));
    let metrics = TextMetrics {
        width: max_width.map_or(raw_width, |width| raw_width.min(width)),
        height: line_count as f64 * 20.0 + state_delta,
        line_count,
    };

    match request.operation.required_result_kind() {
        TextMeasurementResultKind::Metrics => HostTextMeasurement::Metrics(metrics),
        TextMeasurementResultKind::Length => {
            let length = match request.operation {
                TextMeasurementOperation::RawBBoxHeight
                | TextMeasurementOperation::SimpleBBoxHeight
                | TextMeasurementOperation::TspanBBoxHeight => metrics.height,
                TextMeasurementOperation::CreateTextBBoxYOffset
                | TextMeasurementOperation::CreateTextMiddleBBoxYOffset => 0.0,
                _ => raw_width,
            };
            HostTextMeasurement::Length(length)
        }
        TextMeasurementResultKind::HorizontalExtents => HostTextMeasurement::HorizontalExtents {
            left: raw_width / 2.0,
            right: raw_width / 2.0,
        },
        TextMeasurementResultKind::WrappedWithRawWidth => {
            HostTextMeasurement::WrappedWithRawWidth {
                metrics,
                raw_width: Some(raw_width),
            }
        }
    }
}

fn render_flowchart_with_host(
    case_name: &str,
    source: &str,
    expected_text_fragment: &str,
    expected_operation: Option<TextMeasurementOperation>,
    outcome: HostOutcome,
) -> Vec<RecordedRequest> {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .expect("parse flowchart")
        .expect("detect flowchart")
        .into_presentation();
    let identity = TextMeasurementProfileIdentity::new(
        MeasurementProfileId::new(format!(
            "test.flowchart-sidecar-{case_name}-{}",
            outcome.name()
        ))
        .expect("profile id"),
        "1",
    )
    .expect("profile identity");
    let host = Arc::new(RecordingFlowchartHost::new(outcome));
    let environment = RenderEnvironment::deterministic().with_text_measurement_policy(
        TextMeasurementPolicy::host_display(identity, host.clone(), TextMeasurementPhase::ALL),
    );
    let session = environment.begin_session().expect("render session");
    let artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
        .expect("prepare flowchart artifact");
    let layout_requests = host.snapshot();
    assert!(
        !layout_requests.is_empty(),
        "{case_name} layout must exercise the configured host for {}",
        outcome.name()
    );

    let rendered = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .expect("render flowchart SVG");
    let all_requests = host.snapshot();
    let render_requests = &all_requests[layout_requests.len()..];
    assert!(
        !render_requests.is_empty(),
        "the {case_name} sidecar must not suppress {} host callbacks during SVG emission",
        outcome.name()
    );
    for (ordinal, request) in all_requests.iter().enumerate() {
        assert_eq!(request.ordinal, ordinal);
        assert_eq!(
            request.result_kind,
            request.operation.required_result_kind()
        );
    }
    assert!(
        render_requests.iter().any(|request| {
            request.text.contains(expected_text_fragment)
                && expected_operation.is_none_or(|operation| request.operation == operation)
        }),
        "{case_name} must preserve the relevant host trace for {}: {render_requests:#?}",
        outcome.name()
    );

    let (_, family_report) = rendered.into_completion().into_output_and_report();
    let report = family_report.session_report().measurement();
    assert_eq!(
        report
            .entries()
            .iter()
            .map(|entry| entry.count())
            .sum::<u64>(),
        all_requests.len() as u64,
        "the measurement report must account for every {case_name} {} callback",
        outcome.name()
    );
    for entry in report.entries() {
        let provenance = entry.provenance();
        match outcome.fallback_reason(provenance.operation) {
            None => {
                assert_eq!(provenance.source, TextMeasurementSource::Host);
                assert_eq!(provenance.fallback_reason, None);
            }
            Some(reason) => {
                assert_eq!(provenance.source, TextMeasurementSource::Profile);
                assert_eq!(provenance.fallback_reason, Some(reason));
            }
        }
    }

    all_requests
}

const DAGRE_SOURCE: &str = r#"---
config:
  htmlLabels: false
  flowchart:
    htmlLabels: false
    wrappingWidth: 96
---
flowchart LR
  subgraph S["service words"]
    A["alpha beta<br/>gamma"]
  end
  A -->|edge label words| B["delta epsilon"]
"#;

#[cfg(feature = "layout-dagre")]
#[test]
fn empty_subgraph_bbox_measurement_respects_backend_and_collapsed_group_semantics() {
    let source = r#"---
config:
  htmlLabels: false
  flowchart:
    htmlLabels: false
    wrappingWidth: 96
---
flowchart LR
subgraph Empty["alpha beta gamma delta epsilon zeta eta theta"]
end
"#;

    for (backend, collapsed, wrapped) in [
        ("dagre", false, true),
        #[cfg(feature = "layout-elk")]
        ("elk", false, false),
        #[cfg(feature = "layout-elk")]
        ("elk", true, true),
    ] {
        let source = if collapsed {
            format!("{source}\nEmpty@{{view: collapsed}}\n")
        } else {
            source.to_owned()
        };
        for outcome in [HostOutcome::Success, HostOutcome::Missing] {
            let parsed = MermaidEngine::new()
                .with_site_config(
                    merman_core::presentation::SourcePresentationConfig::from_value(
                        serde_json::json!({ "layout": backend }),
                    ),
                )
                .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                .expect("parse empty subgraph")
                .expect("detect flowchart")
                .into_presentation();
            let identity = TextMeasurementProfileIdentity::new(
                MeasurementProfileId::new(format!(
                    "test.flowchart-empty-subgraph-{backend}-{collapsed}-{}",
                    outcome.name()
                ))
                .expect("profile id"),
                "1",
            )
            .expect("profile identity");
            let host = Arc::new(RecordingFlowchartHost::new(outcome));
            let environment = RenderEnvironment::deterministic().with_text_measurement_policy(
                TextMeasurementPolicy::host_display(
                    identity,
                    host.clone(),
                    TextMeasurementPhase::ALL,
                ),
            );
            let session = environment.begin_session().expect("render session");
            let _artifact = family::prepare(&parsed, &LayoutOptions::default(), session)
                .expect("prepare empty subgraph");
            let requests = host.snapshot();
            let context = format!(
                "backend={backend}, collapsed={collapsed}, host={}",
                outcome.name()
            );
            let row_requests: Vec<_> = requests
                .iter()
                .filter(|request| request.operation != TextMeasurementOperation::ComputedLength)
                .collect();
            assert!(
                !row_requests.is_empty(),
                "{context}: missing literal row bounds"
            );
            assert_eq!(
                row_requests.len() % 3,
                0,
                "{context}: incomplete row bounds"
            );
            let mut rows = Vec::new();
            for row in row_requests.as_chunks::<3>().0.iter() {
                assert_eq!(
                    row.iter()
                        .map(|request| request.operation)
                        .collect::<Vec<_>>(),
                    [
                        TextMeasurementOperation::TspanBBoxWidth,
                        TextMeasurementOperation::CreateTextBBoxYOffset,
                        TextMeasurementOperation::TspanBBoxHeight,
                    ],
                    "{context}: each literal row must use typed getBBox operations: {requests:#?}"
                );
                for request in row {
                    assert_eq!(request.text, row[0].text, "{context}: row payload binding");
                    assert!(
                        !request.text.contains('\n'),
                        "{context}: literal rows cannot rewrap"
                    );
                    assert_eq!(request.phase, TextMeasurementPhase::SvgBBox, "{context}");
                    assert_eq!(
                        request.result_kind,
                        TextMeasurementResultKind::Length,
                        "{context}"
                    );
                    assert_eq!(request.wrap_mode, WrapMode::SvgLike, "{context}");
                    assert_eq!(
                        request.max_width_bits, None,
                        "{context}: measure final SVG rows without wrapping them a second time"
                    );
                }
                rows.push(row[0].text.as_str());
            }
            assert_eq!(
                rows.join(" "),
                "alpha beta gamma delta epsilon zeta eta theta",
                "{context}: row measurement must preserve the complete title"
            );
            // FlowDB keeps an ordinary empty subgraph as isGroup=true for ELK; createGraph's
            // unwrapGroupLabels therefore applies. Dagre renders the empty group as a node,
            // and an explicitly collapsed ELK group is also a leaf: both retain configured wrapping.
            assert_eq!(
                rows.len() > 1,
                wrapped,
                "{context}: title wrapping must follow the measured node kind: {requests:#?}"
            );
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn host_and_fallback_callback_traces_survive_flowchart_prepare_and_render() {
    for outcome in [
        HostOutcome::Success,
        HostOutcome::Missing,
        HostOutcome::Invalid,
        HostOutcome::Error,
        HostOutcome::Mixed,
    ] {
        let first_trace = render_flowchart_with_host(
            "dagre",
            DAGRE_SOURCE,
            "alpha",
            Some(TextMeasurementOperation::ComputedLength),
            outcome,
        );
        let second_trace = render_flowchart_with_host(
            "dagre",
            DAGRE_SOURCE,
            "alpha",
            Some(TextMeasurementOperation::ComputedLength),
            outcome,
        );
        assert_eq!(
            second_trace,
            first_trace,
            "the complete {} host callback trace must remain deterministic",
            outcome.name()
        );
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn elk_html_cluster_measurements_follow_writer_order_on_each_render() {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(
            "---\nconfig:\n  layout: elk\n  htmlLabels: true\n  flowchart:\n    wrappingWidth: 80\n---\nflowchart TD\nsubgraph Z[\"`Zulu WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW suffix`\"]\nA[A]\nend\nsubgraph G[\"`Alpha WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW suffix`\"]\nB[B]\nend\nA --> B\n",
            ParseOptions::strict(),
        )
        .unwrap()
        .unwrap()
        .into_presentation();
    let host = Arc::new(RecordingFlowchartHost::new(HostOutcome::Success));
    let identity = TextMeasurementProfileIdentity::new(
        MeasurementProfileId::new("test.elk-html-cluster-order").unwrap(),
        "1",
    )
    .unwrap();
    let environment = RenderEnvironment::deterministic().with_text_measurement_policy(
        TextMeasurementPolicy::host_display(identity, host.clone(), TextMeasurementPhase::ALL),
    );
    for _ in 0..2 {
        let artifact = family::prepare(
            &parsed,
            &LayoutOptions::default(),
            environment.begin_session().unwrap(),
        )
        .unwrap();
        let before = host.snapshot().len();
        let rendered = artifact
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        let after = host.snapshot();
        let requests = &after[before..];
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        let writer_order = document
            .descendants()
            .filter(|node| node.attribute("class") == Some("cluster-label"))
            .map(|node| {
                let text = node
                    .descendants()
                    .filter(|node| node.is_text())
                    .filter_map(|node| node.text())
                    .collect::<String>();
                text.split_whitespace().next().unwrap().to_owned()
            })
            .collect::<Vec<_>>();
        assert_eq!(writer_order.len(), 2);
        let first_requests = writer_order
            .iter()
            .map(|title| {
                requests
                    .iter()
                    .position(|request| request.text.contains(title))
                    .expect("every render must retain opaque host title measurements")
            })
            .collect::<Vec<_>>();
        assert!(first_requests[0] < first_requests[1]);
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn host_trace_survives_self_loop_and_swimlane_family_paths() {
    let cases = [
        (
            "dagre-self-loop",
            r#"---
config:
  htmlLabels: false
  flowchart:
    htmlLabels: false
---
flowchart LR
A -->|self loop label words| A
"#,
            "self loop label",
        ),
        (
            "swimlane",
            r#"---
config:
  htmlLabels: false
  flowchart:
    htmlLabels: false
---
swimlane-beta LR
A -->|swimlane edge label words| B
"#,
            "swimlane edge label",
        ),
    ];

    for (case_name, source, label) in cases {
        let first_trace =
            render_flowchart_with_host(case_name, source, label, None, HostOutcome::Success);
        let second_trace =
            render_flowchart_with_host(case_name, source, label, None, HostOutcome::Success);
        assert_eq!(second_trace, first_trace, "complete {case_name} trace");
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn host_trace_survives_elk_family_path() {
    let source = r#"---
config:
  layout: elk
  htmlLabels: false
  flowchart:
    htmlLabels: false
---
flowchart LR
subgraph Group["ELK group label words"]
  A[ELK node label words]
end
A -->|ELK edge label words| B
"#;
    let first_trace =
        render_flowchart_with_host("elk", source, "ELK node label", None, HostOutcome::Success);
    let second_trace =
        render_flowchart_with_host("elk", source, "ELK node label", None, HostOutcome::Success);
    assert_eq!(second_trace, first_trace, "complete ELK trace");
}

#[cfg(feature = "math")]
#[test]
fn host_trace_survives_svg_math_like_source() {
    let source = r#"---
config:
  htmlLabels: false
  flowchart:
    htmlLabels: false
---
flowchart LR
A["math $$x$$ label words"] --> B
"#;
    let first_trace = render_flowchart_with_host(
        "svg-math",
        source,
        "math $$x$$ label",
        Some(TextMeasurementOperation::ComputedLength),
        HostOutcome::Success,
    );
    let second_trace = render_flowchart_with_host(
        "svg-math",
        source,
        "math $$x$$ label",
        Some(TextMeasurementOperation::ComputedLength),
        HostOutcome::Success,
    );
    assert_eq!(second_trace, first_trace, "complete SVG math-like trace");
}

#[cfg(feature = "layout-dagre")]
#[test]
fn label_weights_reach_layout_and_writer_measurements() {
    let theme = ThemeCompiler::new()
        .compile_json(
            br##"{
                "schema_version": 2,
                "appearances": {"light": {
                    "seed": {"canvas": "#FFFFFF", "ink": "#141414", "accent": "#224466"}
                }},
                "typography": {"label_weight": 600}
            }"##,
            None,
        )
        .unwrap();
    for (root_weight, source_weight, label_weight, source_result) in [
        (None, "bolder", "600", "900"),
        (Some("900"), "lighter", "900", "700"),
        (Some("bolder"), "lighter", "700", "400"),
    ] {
        for backend in [
            "dagre",
            #[cfg(feature = "layout-elk")]
            "elk",
        ] {
            for html in [false, true] {
                let engine = MermaidEngine::new().with_site_config(
                    merman_core::presentation::SourcePresentationConfig::from_value(
                        serde_json::json!({"layout":backend, "htmlLabels": html, "fontWeight": root_weight}),
                    ),
                );
                let parsed = engine
                    .parse_diagram_for_render_model_sync(
                        &format!("flowchart LR\nA[NodeAlpha] -->|EdgeGamma| B[NodeBeta]\nclassDef emphasis font-weight:800!important\nclass B emphasis\nstyle B font-weight:{source_weight}!important"),
                        ParseOptions::strict(),
                    )
                    .unwrap()
                    .unwrap()
                    .into_presentation();
                let identity = TextMeasurementProfileIdentity::new(
                    MeasurementProfileId::new("test.flowchart-label-weight").unwrap(),
                    "1",
                )
                .unwrap();
                let host = Arc::new(RecordingFlowchartHost::new(HostOutcome::Success));
                let environment = RenderEnvironment::deterministic().with_text_measurement_policy(
                    TextMeasurementPolicy::host_display(
                        identity,
                        host.clone(),
                        TextMeasurementPhase::ALL,
                    ),
                );
                let session = if root_weight.is_some() {
                    environment.begin_session()
                } else {
                    environment.begin_session_with_native_theme(NativeTheme::new(theme.clone()))
                }
                .unwrap();
                let artifact =
                    family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session)
                        .unwrap();
                let layout_count = host.snapshot().len();
                artifact
                    .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                    .unwrap();
                let requests = host.snapshot();
                for (phase, phase_requests) in [
                    ("layout", &requests[..layout_count]),
                    ("writer", &requests[layout_count..]),
                ] {
                    for (label, weight) in [
                        ("NodeAlpha", label_weight),
                        ("EdgeGamma", label_weight),
                        ("NodeBeta", source_result),
                    ] {
                        let matching: Vec<_> = phase_requests
                            .iter()
                            .filter(|request| request.text.contains(label))
                            .collect();
                        // HTML writers can reuse layout bounds without requesting a second measurement.
                        if phase == "layout" || !html {
                            assert!(
                                !matching.is_empty(),
                                "html={html}, phase={phase}: missing {label} measurement"
                            );
                        }
                        for request in matching {
                            assert_eq!(
                                request.font_weight.as_deref(),
                                Some(weight),
                                "html={html}: {request:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn node_shaped_subgraph_weights_match_their_measured_label_boxes() {
    use merman_render::environment::TextMeasurementProfile;
    use merman_render::text::{TextMeasurer, TextStyle};
    #[derive(Default)]
    struct WeightMeasurer(Mutex<Vec<(String, Option<String>)>>);
    impl TextMeasurer for WeightMeasurer {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            self.0
                .lock()
                .unwrap()
                .push((text.to_owned(), style.font_weight.clone()));
            TextMetrics {
                width: text.chars().count() as f64
                    * if style.font_weight.as_deref() == Some("900") {
                        20.0
                    } else {
                        10.0
                    },
                height: 20.0,
                line_count: 1,
            }
        }
    }
    for (backend, collapsed) in [
        ("dagre", false),
        ("dagre", true),
        #[cfg(feature = "layout-elk")]
        ("elk", true),
    ] {
        let host = Arc::new(WeightMeasurer::default());
        let profile = TextMeasurementProfile::new(
            TextMeasurementProfileIdentity::new(
                MeasurementProfileId::new("test.subgraph-node-weight").unwrap(),
                "1",
            )
            .unwrap(),
            host.clone(),
        );
        let engine = MermaidEngine::new().with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(
                serde_json::json!({"layout": backend, "htmlLabels": true, "flowchart": {"wrappingWidth": 1000}}),
            ),
        );
        let source = format!(
            "flowchart LR\nsubgraph G[GroupTitle]\nend\nstyle G font-weight:900\n{}",
            if collapsed {
                "G@{view: collapsed}\n"
            } else {
                ""
            }
        );
        let parsed = engine
            .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let session = RenderEnvironment::deterministic()
            .with_text_measurement_policy(TextMeasurementPolicy::uniform(profile))
            .begin_session()
            .unwrap();
        let artifact =
            family::prepare(&parsed, &LayoutOptions::headless_svg_defaults(), session).unwrap();
        let requests = host.0.lock().unwrap();
        let matching: Vec<_> = requests
            .iter()
            .filter(|(text, _)| text == "GroupTitle")
            .collect();
        assert!(!matching.is_empty(), "{backend}/{collapsed}: {requests:?}");
        for request in matching {
            assert_eq!(
                request.1.as_deref(),
                Some("900"),
                "{backend}/{collapsed}: {request:?}"
            );
        }
        drop(requests);
        let layout = artifact.layout_json().unwrap();
        let node = layout["layout"]["FlowchartV2"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["id"] == "G")
            .unwrap();
        assert!(
            node["width"].as_f64().unwrap() >= 200.0,
            "{backend}/{collapsed}: {node}"
        );
        let rendered = artifact
            .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
            .unwrap();
        let document = roxmltree::Document::parse(rendered.svg()).unwrap();
        let paragraph = document
            .descendants()
            .find(|node| node.has_tag_name("p") && node.text() == Some("GroupTitle"))
            .unwrap();
        let foreign_object = paragraph
            .ancestors()
            .find(|node| node.has_tag_name("foreignObject"))
            .unwrap();
        assert_eq!(
            foreign_object
                .attribute("width")
                .unwrap()
                .parse::<f64>()
                .unwrap(),
            200.0,
            "{backend}/{collapsed}"
        );
        assert!(
            paragraph.ancestors().any(|node| node
                .attribute("style")
                .is_some_and(|style| style.contains("font-weight:900"))),
            "{backend}/{collapsed}: {}",
            rendered.svg()
        );
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn node_minimum_width_matches_html_and_svg_labels_for_each_layout_backend() {
    let backends = [
        "dagre",
        #[cfg(feature = "layout-elk")]
        "elk",
    ];
    for backend in backends {
        for html_labels in [false, true] {
            let source = format!(
                "---\nconfig:\n  layout: {backend}\n  look: classic\n  theme: default\n  htmlLabels: {html_labels}\n  flowchart:\n    minNodeWidth: 120\n    wrappingWidth: 200\n    padding: 10\n---\nflowchart LR\nA[X]\n"
            );
            let parsed = MermaidEngine::new()
                .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                .expect("parse minimum width fixture")
                .expect("detect flowchart")
                .into_presentation();
            let session = RenderEnvironment::deterministic().begin_session().unwrap();
            let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
            let projection = artifact.layout_json().unwrap();
            let nodes = projection["layout"]["FlowchartV2"]["nodes"]
                .as_array()
                .unwrap();
            let node = nodes.iter().find(|node| node["id"] == "A").unwrap();
            // A process rectangle adds horizontal padding four times to its label box.
            assert_eq!(
                node["width"].as_f64(),
                Some(160.0),
                "{backend}, HTML={html_labels}"
            );
            let rendered = artifact
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .unwrap();
            let document = roxmltree::Document::parse(rendered.svg()).unwrap();
            if html_labels {
                let label = document
                    .descendants()
                    .find(|node| node.has_tag_name("foreignObject"))
                    .unwrap();
                assert_eq!(label.attribute("width"), Some("120"));
                let div = label
                    .descendants()
                    .find(|node| node.has_tag_name("div"))
                    .unwrap();
                let style = div.attribute("style").unwrap();
                assert!(style.contains("display: table;"), "{style}");
                assert!(style.contains("width: 120px;"), "{style}");
            } else {
                let text = document
                    .descendants()
                    .find(|node| {
                        node.has_tag_name("text")
                            && node.descendants().any(|child| child.text() == Some("X"))
                    })
                    .unwrap();
                let label = text
                    .ancestors()
                    .find(|node| node.attribute("class") == Some("label"))
                    .unwrap();
                assert!(
                    label
                        .attribute("transform")
                        .unwrap()
                        .starts_with("translate(0,")
                );
                assert!(
                    !document
                        .descendants()
                        .any(|node| node.has_tag_name("foreignObject"))
                );
            }
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn overridden_shape_label_transforms_honor_svg_bbox_y_without_shifting_html() {
    struct BboxYOffset(f64);
    impl HostTextMeasurer for BboxYOffset {
        fn measure(&self, request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
            Ok(
                (request.operation == TextMeasurementOperation::CreateTextBBoxYOffset)
                    .then_some(HostTextMeasurement::Length(self.0)),
            )
        }
    }

    for shape in ["st-rect", "lin-rect", "brace", "brace-r", "braces"] {
        for html in [false, true] {
            let render_y = |offset| {
                let source = format!(
                    "---\nconfig:\n  htmlLabels: {html}\n  flowchart:\n    htmlLabels: {html}\n---\nflowchart TD\nA@{{ shape: {shape}, label: 'First **bold** </br>second line' }}\n"
                );
                let parsed = MermaidEngine::new()
                    .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                    .unwrap()
                    .unwrap()
                    .into_presentation();
                let identity = TextMeasurementProfileIdentity::new(
                    MeasurementProfileId::new("test.shape-label-bbox-y").unwrap(),
                    "1",
                )
                .unwrap();
                let environment = RenderEnvironment::deterministic().with_text_measurement_policy(
                    TextMeasurementPolicy::host_display(
                        identity,
                        Arc::new(BboxYOffset(offset)),
                        TextMeasurementPhase::ALL,
                    ),
                );
                let artifact = family::prepare(
                    &parsed,
                    &LayoutOptions::default(),
                    environment.begin_session().unwrap(),
                )
                .unwrap();
                let rendered = artifact
                    .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                    .unwrap();
                let document = roxmltree::Document::parse(rendered.svg()).unwrap();
                let label = document
                    .descendants()
                    .find(|node| {
                        node.attribute("class") == Some("label")
                            && node.attribute("transform").is_some()
                    })
                    .unwrap();
                let transform = label.attribute("transform").unwrap();
                transform
                    .strip_prefix("translate(")
                    .unwrap()
                    .strip_suffix(')')
                    .unwrap()
                    .split([',', ' '])
                    .filter(|value| !value.is_empty())
                    .nth(1)
                    .unwrap()
                    .parse::<f64>()
                    .unwrap()
            };
            let delta = render_y(7.0) - render_y(0.0);
            assert!(
                (delta - if html { 0.0 } else { -7.0 }).abs() < 1e-6,
                "{shape}, html={html}: label y delta={delta}"
            );
        }
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn neo_brace_html_labels_are_centered_on_the_measured_box() {
    let source = "---\nconfig:\n  look: neo\n  htmlLabels: true\n---\n\
        flowchart TD\n\
        A@{ shape: brace, label: Left }\n\
        B@{ shape: brace-r, label: Right }\n\
        C@{ shape: braces, label: Both }\n";
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let artifact = family::prepare(
        &parsed,
        &LayoutOptions::default(),
        RenderEnvironment::deterministic().begin_session().unwrap(),
    )
    .unwrap();
    let rendered = artifact
        .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
        .unwrap();
    let document = roxmltree::Document::parse(rendered.svg()).unwrap();
    let labels: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name("foreignObject"))
        .collect();
    assert_eq!(labels.len(), 3);
    for (index, label) in labels.into_iter().enumerate() {
        let dimension = |name| label.attribute(name).unwrap().parse::<f64>().unwrap();
        let transform = label.parent().unwrap().attribute("transform").unwrap();
        let (x, y) = transform
            .strip_prefix("translate(")
            .unwrap()
            .strip_suffix(')')
            .unwrap()
            .split_once(',')
            .unwrap();
        assert!((y.parse::<f64>().unwrap() + dimension("height") / 2.0).abs() < 1e-6);
        if index != 0 {
            assert!((x.parse::<f64>().unwrap() + dimension("width") / 2.0).abs() < 1e-6);
        }
    }
}
