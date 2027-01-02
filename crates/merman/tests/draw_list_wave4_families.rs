#![cfg(any(feature = "parity-svg", feature = "layout-grid"))]
#![cfg(all(
    feature = "native-compact",
    any(
        feature = "diagram-mindmap",
        all(feature = "diagram-architecture", feature = "layout-shoal"),
        all(
            feature = "diagram-requirement",
            any(
                feature = "layout-shoal",
                feature = "layout-dagre",
                feature = "layout-elk"
            )
        ),
        all(
            feature = "diagram-usecase",
            any(
                feature = "layout-shoal",
                feature = "layout-dagre",
                feature = "layout-elk"
            )
        ),
        feature = "diagram-swimlane",
        feature = "diagram-block",
        feature = "diagram-json",
    )
))]

use super::native_compact_contracts as contracts;
use merman::{OperationControl, Renderer, SvgEnvironment, SvgRequest};

fn deterministic_request() -> SvgRequest {
    SvgRequest::default().with_environment(SvgEnvironment::deterministic())
}

fn assert_draw_list_roundtrip(
    renderer: &Renderer,
    source: &str,
    expected_family: &str,
    expected_labels: &[&str],
) {
    let request = deterministic_request();
    let dl = renderer
        .render_draw_list_with(source, request.clone().into(), OperationControl::new())
        .expect("DrawList render should succeed");
    assert_eq!(dl.schema_version(), merman::DRAW_LIST_SCHEMA_VERSION);
    assert_eq!(dl.family(), expected_family);
    let json = renderer
        .render_draw_list_json_with(source, request.into(), OperationControl::new())
        .expect("DrawList JSON should serialize");
    let parsed: merman::DrawList =
        serde_json::from_str(&json).expect("DrawList JSON must round-trip cleanly");
    assert_eq!(parsed, dl);
    let draw_texts: Vec<&str> = parsed
        .groups()
        .iter()
        .flat_map(|group| group.items.iter())
        .flat_map(|item| match item {
            merman::draw_list::DrawItem::Text(text) => vec![text.text.as_str()],
            merman::draw_list::DrawItem::TextRuns(runs) => {
                runs.runs.iter().map(|run| run.text.as_str()).collect()
            }
            _ => Vec::new(),
        })
        .collect();
    for label in expected_labels {
        assert!(
            draw_texts.iter().any(|text| text.contains(label)),
            "DrawList text items for `{expected_family}` missing expected label `{label}`; got {draw_texts:?}"
        );
    }
}

fn assert_family_compact_contract(
    source: &str,
    unsupported_hand_drawn: &str,
    expected_family: &str,
    expected_labels: &[&str],
) {
    let renderer = Renderer::new();
    contracts::assert_standalone_compact_and_auto_supported(
        &renderer,
        source,
        deterministic_request(),
    );
    assert_draw_list_roundtrip(&renderer, source, expected_family, expected_labels);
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
    contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
        &renderer,
        unsupported_hand_drawn,
        deterministic_request(),
    );

    #[cfg(all(feature = "png", feature = "bundled-fonts"))]
    {
        let req = contracts::deterministic_bundled_svg_request();
        contracts::png_checks::assert_independent_parity_png_match(
            &renderer,
            source,
            req.clone(),
            0.05,
        );
        contracts::png_checks::assert_png_fallbacks(&renderer, source, req);
    }
}

#[cfg(feature = "diagram-mindmap")]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn mindmap_compact_and_draw_list_contract() {
    let source = "\
---
config:
  theme: default
  look: classic
  htmlLabels: false
---
mindmap
  root((Plan))
    Research
    Delivery
";
    let hand_drawn = "\
---
config:
  theme: default
  look: handDrawn
  htmlLabels: false
---
mindmap
  root((Plan))
    Research
";
    assert_family_compact_contract(source, hand_drawn, "mindmap", &["Plan", "Research"]);
}

#[cfg(all(feature = "diagram-architecture", feature = "layout-shoal"))]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn architecture_compact_and_draw_list_contract() {
    let source = "\
---
config:
  theme: default
  look: classic
  htmlLabels: false
---
architecture-beta
service api(server)[API]
service db(database)[DB]
api:R --> L:db
";
    let hand_drawn = "\
---
config:
  theme: default
  look: handDrawn
  htmlLabels: false
---
architecture-beta
service api(server)[API]
service db(database)[DB]
api:R --> L:db
";
    assert_family_compact_contract(source, hand_drawn, "architecture", &["API", "DB"]);
}

#[cfg(all(feature = "diagram-architecture", feature = "layout-shoal"))]
#[test]
fn architecture_draw_list_accepts_groups() {
    let renderer = Renderer::new();
    for (source, labels) in [
        (
            "architecture-beta\ngroup cloud(cloud)[Cloud]\nservice api(server)[API] in cloud\nservice db(database)[DB] in cloud\napi:R --> L:db\n",
            &["Cloud", "API", "DB"][..],
        ),
        (
            "architecture-beta\ngroup cloud(cloud)[Cloud]\ngroup data(database)[Data] in cloud\nservice api(server)[API] in cloud\nservice db(database)[DB] in data\napi:R --> L:db\n",
            &["Cloud", "Data", "API", "DB"][..],
        ),
        (
            "architecture-beta\ngroup cloud(cloud)[Very Long Cloud Architecture Group Title]\nservice api(server)[API] in cloud\nservice db(database)[DB] in cloud\napi:R --> L:db\n",
            &["Very Long Cloud", "API", "DB"][..],
        ),
    ] {
        contracts::assert_standalone_compact_and_auto_supported(
            &renderer,
            source,
            deterministic_request(),
        );
        assert_draw_list_roundtrip(&renderer, source, "architecture", labels);
        #[cfg(all(feature = "parity-svg", feature = "png", feature = "bundled-fonts"))]
        {
            let req = contracts::deterministic_bundled_svg_request();
            contracts::png_checks::assert_independent_parity_png_match(
                &renderer, source, req, 0.05,
            );
        }
    }
}

#[cfg(all(
    feature = "diagram-requirement",
    any(
        feature = "layout-shoal",
        feature = "layout-dagre",
        feature = "layout-elk"
    )
))]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn requirement_compact_and_draw_list_contract() {
    let source = "\
---
config:
  theme: default
  look: classic
  htmlLabels: false
---
requirementDiagram
  requirement Approval {
    id: 1
    text: Obtain approval
    risk: high
  }
";
    let hand_drawn = "\
---
config:
  theme: default
  look: handDrawn
  htmlLabels: false
---
requirementDiagram
  requirement Approval {
    id: 1
    text: Obtain approval
    risk: high
  }
";
    assert_family_compact_contract(
        source,
        hand_drawn,
        "requirement",
        &["Approval", "Obtain approval"],
    );
}

#[cfg(all(
    feature = "diagram-usecase",
    any(
        feature = "layout-shoal",
        feature = "layout-dagre",
        feature = "layout-elk"
    )
))]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn usecase_compact_and_draw_list_contract() {
    let source = "\
---
config:
  theme: default
  look: classic
  htmlLabels: false
---
usecase-beta
actor User
A[Sign in]
User --> A
";
    let hand_drawn = "\
---
config:
  theme: default
  look: handDrawn
  htmlLabels: false
---
usecase-beta
actor User
A[Sign in]
User --> A
";
    assert_family_compact_contract(source, hand_drawn, "usecase", &["User", "Sign in"]);
}

#[cfg(feature = "diagram-swimlane")]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn swimlane_compact_and_draw_list_contract() {
    let source = "\
---
config:
  theme: default
  look: classic
  htmlLabels: false
  flowchart:
    htmlLabels: false
---
swimlane-beta LR
subgraph Customer
  Request[Request]
end
subgraph Support
  Answer[Answer]
end
Request --> Answer
";
    let hand_drawn = "\
---
config:
  theme: default
  look: handDrawn
  htmlLabels: false
  flowchart:
    htmlLabels: false
---
swimlane-beta LR
subgraph Customer
  Request[Request]
end
subgraph Support
  Answer[Answer]
end
Request --> Answer
";
    assert_family_compact_contract(source, hand_drawn, "swimlane", &["Customer", "Request"]);
    // Plain Auto input without frontmatter must also resolve to NativeCompact via flowchart.htmlLabels projection.
    let plain = "swimlane-beta LR\nsubgraph Customer\n  Request[Request]\nend\nsubgraph Support\n  Answer[Answer]\nend\nRequest --> Answer\n";
    let auto = Renderer::new()
        .render_svg_with(
            plain,
            deterministic_request().with_auto_output_profile(),
            OperationControl::new(),
        )
        .expect("Auto swimlane should succeed");
    assert_eq!(
        auto.output_profile(),
        merman::svg::SvgOutputProfile::NativeCompact
    );
}

#[cfg(all(feature = "diagram-swimlane", feature = "layout-grid"))]
#[test]
fn swimlane_grid_compact_and_draw_list_contract() {
    let source = "\
---
config:
  layout: grid
  theme: default
  look: classic
  htmlLabels: false
  flowchart:
    htmlLabels: false
---
swimlane-beta LR
subgraph Customer
  Request[Request]
end
subgraph Support
  Answer[Answer]
end
Request --> Answer
";
    let hand_drawn = "\
---
config:
  layout: grid
  theme: default
  look: handDrawn
  htmlLabels: false
  flowchart:
    htmlLabels: false
---
swimlane-beta LR
subgraph Customer
  Request[Request]
end
subgraph Support
  Answer[Answer]
end
Request --> Answer
";
    assert_family_compact_contract(source, hand_drawn, "swimlane", &["Customer", "Request"]);
}

#[cfg(feature = "diagram-block")]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn block_compact_and_draw_list_contract() {
    let source = "\
---
config:
  theme: default
  look: classic
  htmlLabels: false
---
block-beta
columns 2
A[\"App\"] B[\"DB\"]
A --> B
";
    let hand_drawn = "\
---
config:
  theme: default
  look: handDrawn
  htmlLabels: false
---
block-beta
columns 2
A[\"App\"] B[\"DB\"]
A --> B
";
    assert_family_compact_contract(source, hand_drawn, "block", &["App", "DB"]);
}

#[cfg(feature = "diagram-json")]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn json_compact_and_draw_list_contract() {
    let source = "\
---
config:
  theme: default
  look: classic
  htmlLabels: false
---
json
{\"service\": \"merman\", \"accent\": \"#2563eb\", \"items\": [1, true]}
";
    let hand_drawn = "\
---
config:
  theme: default
  look: handDrawn
  htmlLabels: false
---
json
{\"service\": \"merman\"}
";
    assert_family_compact_contract(source, hand_drawn, "json", &["service", "merman"]);
}

#[test]
fn wave4_compact_families_keep_comparison_signs_in_labels() {
    let renderer = Renderer::new();
    let cases: &[(&str, &str, &[&str], f64)] = &[
        #[cfg(feature = "diagram-mindmap")]
        (
            "mindmap",
            "---\nconfig:\n  theme: default\n  look: classic\n  htmlLabels: false\n---\nmindmap\n  root((SLO))\n    Latency < 50ms\n    Uptime > 99%\n",
            &["Latency < 50ms", "Uptime > 99%"],
            0.07,
        ),
        #[cfg(all(feature = "diagram-architecture", feature = "layout-shoal"))]
        (
            "architecture",
            "architecture-beta\ngroup edge(cloud)[Latency < 50ms]\nservice api(server)[QPS > 1k] in edge\nservice db(database)[DB] in edge\napi:R --> L:db\n",
            &["Latency < 50ms", "QPS > 1k"],
            0.05,
        ),
        #[cfg(all(
            feature = "diagram-requirement",
            any(
                feature = "layout-shoal",
                feature = "layout-dagre",
                feature = "layout-elk"
            )
        ))]
        (
            "requirement",
            "---\nconfig:\n  theme: default\n  look: classic\n  htmlLabels: false\n---\nrequirementDiagram\n  requirement Latency {\n    id: 1\n    text: \"P99 < 50ms\"\n    risk: low\n  }\n",
            &["P99 < 50ms"],
            0.05,
        ),
        #[cfg(all(
            feature = "diagram-usecase",
            any(
                feature = "layout-shoal",
                feature = "layout-dagre",
                feature = "layout-elk"
            )
        ))]
        (
            "usecase",
            "---\nconfig:\n  theme: default\n  look: classic\n  htmlLabels: false\n---\nusecase-beta\nactor User\nU1[Latency < 50ms]\nU2[Retries > 3]\nUser --> U1\nUser --> U2\n",
            &["Latency < 50ms", "Retries > 3"],
            0.05,
        ),
    ];
    for &(family, source, labels, png_budget) in cases {
        contracts::assert_standalone_compact_and_auto_supported(
            &renderer,
            source,
            deterministic_request(),
        );
        assert_draw_list_roundtrip(&renderer, source, family, labels);
        #[cfg(all(feature = "parity-svg", feature = "png", feature = "bundled-fonts"))]
        {
            let req = contracts::deterministic_bundled_svg_request();
            contracts::png_checks::assert_independent_parity_png_match(
                &renderer, source, req, png_budget,
            );
        }
    }
    #[cfg(feature = "diagram-mindmap")]
    assert_draw_list_roundtrip(
        &renderer,
        "mindmap\n  root((SLO))\n    Latency < 50ms\n    Uptime > 99%\n",
        "mindmap",
        &["Latency < 50ms", "Uptime > 99%"],
    );
}
