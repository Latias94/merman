#![cfg(feature = "parity-svg")]
#![cfg(all(
    feature = "native-compact",
    any(
        feature = "diagram-info",
        feature = "diagram-cynefin",
        feature = "diagram-event-modeling",
        feature = "diagram-ishikawa",
        feature = "diagram-sankey",
        feature = "diagram-wardley",
        feature = "diagram-venn",
        feature = "diagram-zenuml",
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
}

#[cfg(feature = "diagram-info")]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn info_compact_and_draw_list_contract() {
    let source = "info\n";
    let hand_drawn = "---\nconfig:\n  look: handDrawn\n---\ninfo\n";
    assert_family_compact_contract(source, hand_drawn, "info", &["v"]);
}

#[cfg(feature = "diagram-cynefin")]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn cynefin_compact_and_draw_list_contract() {
    let source = "\
cynefin-beta
  title Team Practices
  clear
    \"Runbook\"
  complex
    \"Retrospective\"
  clear --> complex : \"Probe\"
";
    let hand_drawn = "\
---
config:
  look: handDrawn
---
cynefin-beta
  clear
    \"Runbook\"
";
    assert_family_compact_contract(
        source,
        hand_drawn,
        "cynefin",
        &["Team Practices", "Runbook", "Retrospective"],
    );
}

#[cfg(feature = "diagram-event-modeling")]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn eventmodeling_compact_and_draw_list_contract() {
    let source = "\
eventmodeling
tf 01 ui CartScreen
tf 02 cmd AddItem
tf 03 evt ItemAdded
";
    let hand_drawn = "\
---
config:
  look: handDrawn
---
eventmodeling
tf 01 ui CartScreen
";
    assert_family_compact_contract(
        source,
        hand_drawn,
        "eventmodeling",
        &["CartScreen", "AddItem", "ItemAdded"],
    );
}

#[cfg(feature = "diagram-event-modeling")]
#[test]
fn eventmodeling_keeps_comparison_signs_in_labels() {
    let renderer = Renderer::new();
    let source = "\
eventmodeling
tf 01 ui CartScreen
  { total < 100 }
tf 02 cmd ApplyDiscount
  { retries > 0 }
";
    contracts::assert_standalone_compact_and_auto_supported(
        &renderer,
        source,
        deterministic_request(),
    );
    assert_draw_list_roundtrip(
        &renderer,
        source,
        "eventmodeling",
        &["total\u{a0}<\u{a0}100", "retries\u{a0}>\u{a0}0"],
    );
}

#[cfg(feature = "diagram-ishikawa")]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn ishikawa_compact_and_draw_list_contract() {
    let source = "\
ishikawa-beta
  Problem
    Cause A
      Detail 1
    Cause B
";
    let hand_drawn = "\
---
config:
  look: handDrawn
---
ishikawa-beta
  Problem
    Cause A
";
    assert_family_compact_contract(
        source,
        hand_drawn,
        "ishikawa",
        &["Problem", "Cause A", "Cause B"],
    );
}

#[cfg(feature = "diagram-sankey")]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn sankey_compact_and_draw_list_contract() {
    let source = "\
---
config:
  sankey:
    linkColor: source
---
sankey-beta
Source,Target,10
Target,Sink,6
";
    let hand_drawn = "\
---
config:
  look: handDrawn
  sankey:
    linkColor: source
---
sankey-beta
Source,Target,10
";
    assert_family_compact_contract(source, hand_drawn, "sankey", &["Source", "Target", "Sink"]);

    let gradient =
        "---\nconfig:\n  sankey:\n    linkColor: gradient\n---\nsankey-beta\nSource,Target,10\n";
    contracts::assert_standalone_explicit_rejects_and_auto_falls_back(
        &Renderer::new(),
        gradient,
        deterministic_request(),
    );
}

#[cfg(feature = "diagram-wardley")]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn wardley_compact_and_draw_list_contract() {
    let source = "\
wardley-beta
title Tea Shop
anchor User [0.95, 0.50]
component Cup [0.75, 0.40]
component Tea [0.50, 0.70]
User -> Cup
Cup -> Tea
evolve Cup 0.75
";
    let hand_drawn = "\
---
config:
  look: handDrawn
---
wardley-beta
anchor User [0.95, 0.50]
component Cup [0.75, 0.40]
User -> Cup
";
    assert_family_compact_contract(source, hand_drawn, "wardley", &["Tea Shop", "User", "Cup"]);
}

#[cfg(feature = "diagram-venn")]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn venn_compact_and_draw_list_contract() {
    let source = "\
---
config:
  theme: default
  look: classic
---
venn-beta
  set A[\"Alpha\"]:20
  set B[\"Beta\"]:12
  union A,B[\"AB\"]:3
";
    let hand_drawn = "\
---
config:
  theme: default
  look: handDrawn
---
venn-beta
  set A[\"Alpha\"]:20
  set B[\"Beta\"]:12
";
    assert_family_compact_contract(source, hand_drawn, "venn", &["Alpha", "Beta", "AB"]);

    // Mermaid defaults `venn.look` to `neo` and `venn.theme` to `redux-color`:
    // explicit NativeCompact rejects the unowned `neo` look, while Auto projects `classic`/`default`.
    let default_neo = "venn-beta\n  set A[\"Alpha\"]:20\n  set B[\"Beta\"]:12\n";
    let renderer = Renderer::new();
    let explicit = renderer.render_svg_with(
        default_neo,
        deterministic_request().with_output_profile(merman::svg::SvgOutputProfile::NativeCompact),
        OperationControl::new(),
    );
    assert!(
        explicit.is_err(),
        "explicit NativeCompact should reject default venn `neo` look"
    );
    let auto = renderer
        .render_svg_with(
            default_neo,
            deterministic_request().with_auto_output_profile(),
            OperationControl::new(),
        )
        .expect("Auto should succeed for default venn");
    assert_eq!(
        auto.output_profile(),
        merman::svg::SvgOutputProfile::NativeCompact
    );
}

#[cfg(feature = "diagram-zenuml")]
#[test]
#[cfg(feature = "parity-svg")]
#[cfg(feature = "rough-svg")]
fn zenuml_compact_and_draw_list_contract() {
    let source = "\
zenuml
  Alice->Bob: Hello
  Bob-->Alice: Reply
";
    let hand_drawn = "\
---
config:
  look: handDrawn
---
zenuml
  Alice->Bob: Hello
";
    assert_family_compact_contract(
        source,
        hand_drawn,
        "zenuml",
        &["Alice", "Bob", "Hello", "Reply"],
    );
}
