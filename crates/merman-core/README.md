# merman-core

[![Crates.io](https://img.shields.io/crates/v/merman-core.svg)](https://crates.io/crates/merman-core) [![Documentation](https://docs.rs/merman-core/badge.svg)](https://docs.rs/merman-core) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

`merman-core` ingests Mermaid source for [`merman`](https://crates.io/crates/merman). Use it to construct canonical Mermaid meaning and metadata, with optional editor facts, full presentation, or compatibility JSON. Shared data and runtime contracts belong to `merman-model`; source ingestion does not require layout, SVG, or binary-export dependencies.

Most applications that want rendered output should use the `merman` facade instead.

This guide covers `0.12.2`. Match source, generated bindings, and dependencies to the same release or source revision. See the [0.11.0 to 0.12.0 upgrade guide](https://github.com/Latias94/merman/blob/main/docs/release/V0110_TO_V0120_UPGRADE_GUIDE.md) when upgrading from `0.11.0`, the [0.10 migration](https://github.com/Latias94/merman/blob/main/docs/migrations/model-source-boundaries.md) from `0.9.x`, and the [host guide](https://github.com/Latias94/merman/blob/main/docs/release/PREBUILT_PRODUCTS.md) for available versions and installation channels.

## Source Feature Migration

Select `all-diagrams` for every built-in parser, or use `diagram-*` selectors for the families
your host accepts.

```toml
merman-core = { path = "../merman/crates/merman-core", default-features = false, features = ["diagram-gantt"] }
```

Family-exclusive typed models and enum variants are conditional. The complete
identity catalog still recognizes disabled families, whose strict parse returns
`UnsupportedDiagram`. `supported_diagrams()` enumerates compiled parsers;
`diagram_family_capabilities()` retains complete identities with actual implementation flags.
See the [feature guide](https://github.com/Latias94/merman/blob/main/docs/FEATURES.md#select-diagram-families) for custom registries,
suppression, and Cargo feature-unification rules.

### Lean Flowchart and Sequence

Disable default features and select `lean-flowchart` or `lean-sequence` for plain labels and
canonical models. Add `lean-presentation` to use `MermaidEngine` and obtain typed render models.
Enable `rich-html` for rich labels, `links` for diagram interactions and URL handling,
`css-styles` for authored styles, or `source-config` for directives, frontmatter and inline
configuration. Unsupported source constructs return `Error::UnsupportedCapability` with a
`SourceCapability` value. Direct frontmatter YAML parsing helpers require `source-config`.

### Semantic Editor Capture

Source builds can request canonical models and parser recovery facts through `SemanticParser`.
Enable `editor-facts` with the required diagram selectors; this API does not require
`presentation` or `compat-json`:

```toml
merman-core = { path = "../merman/crates/merman-core", default-features = false, features = ["diagram-class", "editor-facts"] }
```

```rust
use merman_core::{ParsedEditorFacts, SemanticParser, SemanticSnapshotCapture};

let capture = SemanticParser::new()
    .capture_diagram_snapshot_sync("classDiagram\nclass User\n");
let SemanticSnapshotCapture::Snapshot(snapshot) = capture else {
    panic!("valid Class input should reach its family parser");
};
assert!(snapshot.outcome().parsed_model().is_some());
let ParsedEditorFacts::Available(facts) = snapshot.editor_facts() else {
    panic!("the enabled Class parser provides editor facts");
};
assert!(facts.symbols.iter().any(|symbol| symbol.name == "User"));
```

A family parse failure retains its original error and requested recovery facts in the snapshot.
Failures before family metadata retain source-configuration evidence in
`SemanticSnapshotCapture::Failed` or `Panicked`. Controlled variants return cooperative
cancellation through the outer `OperationControlResult`; known-type variants skip detection.
Ordinary `parse_diagram_*` calls omit editor observation.

For Class diagrams, `SemanticParser` snapshots report ignored bare-name statements such as
`title Overview` in `EditorSemanticFacts::warning_facts`, with byte ranges in the original input.
`MermaidEngine::parse_diagram_snapshot_sync` exposes the same warnings in the `warning_facts`
field of `DiagramParseOutcome::Parsed` alongside the Mermaid-compatible JSON.

## Quick Start

Select the required families without output or presentation features:

```toml
merman-core = { path = "../merman/crates/merman-core", default-features = false, features = ["diagram-flowchart", "diagram-sequence"] }
merman-model = { path = "../merman/crates/merman-model", default-features = false }
```

Parse canonical meaning without evaluating visual theme programs:

```rust
use merman_core::SemanticParser;
use merman_model::SemanticDiagramModel;

fn main() -> Result<(), merman_core::Error> {
    let parsed = SemanticParser::new()
        .parse_diagram_sync("flowchart TD; A[API] --> B[DB];")?;

    assert_eq!(parsed.metadata.diagram_type, "flowchart-v2");
    let SemanticDiagramModel::Flowchart(model) = parsed.model else {
        unreachable!("the Flowchart parser returns its canonical model");
    };
    assert_eq!(model.nodes.len(), 2);
    assert_eq!(model.edges[0].from, "A");

    Ok(())
}
```

## What It Provides

- Mermaid detection and preprocessing, including front matter and directives.
- Strict and lenient parsing through `ParseOptions`.
- Structured parse diagnostics with exact spans, insertion points, or explicit fallback locations.
- Canonical typed models via `SemanticParser::parse_diagram_sync`.
- Compatibility semantic JSON via `MermaidEngine::parse_diagram_sync` with `compat-json`.
- Paired typed render models via `MermaidEngine::parse_diagram_for_render_model_sync` with `presentation`.
- Parser-backed editor facts and family capability metadata.
- Full metadata-only parsing for integrations that need type, title, and evaluated config.
- Deterministic runtime policy using shared civil and offset time contracts that preserve Mermaid's wide year domain.
- Runtime-agnostic async APIs plus synchronous helpers.

Default features retain the full Mermaid input capabilities. Select `all-diagrams` or the required
`diagram-*` families to compile built-in parsers and typed models. These selectors also enable the
full input capabilities. Configuration, sanitization, detection, and complete identity facts
remain available without a family. Optional `system-*` features provide host runtime adapters.

`presentation` enables the full `MermaidEngine`, theme evaluation, and paired render context.
`compat-json` implies `presentation` because Mermaid's JSON includes presentation-derived fields.
`editor-facts` is independent of both. Cargo feature union may compile these capabilities, but
`SemanticParser` still performs only the requested semantic work.
The `terminal-text` leaf supplies shared terminal normalization and Unicode width helpers.
ASCII and facade diagnostic owners select it explicitly; a direct semantic-only core consumer
does not compile those helpers.

Relative operation deadlines use the native monotonic clock on supported targets. Browser-facing
`wasm32-unknown-unknown` artifacts must enable `operation-deadlines` to expose the deadline methods
and use the Web monotonic clock. This keeps browser adapters out of pure WASM dependency closures;
cancellation remains available in every artifact.

## Deterministic Time

Use `merman_model::time::CivilDate` for date-only runtime controls such as `merman_model::runtime::RuntimePolicy::with_fixed_today`, then install the policy through `SemanticParser::with_runtime_policy` or `MermaidEngine::with_runtime_policy`. Its canonical text syntax uses four unsigned digits for years `0000` through `9999`, a leading `+` for later years, and `-` plus at least four digits for negative years. The signed 32-bit year domain includes Mermaid's `+10000` and `-10000` boundaries. The same shared `time` module provides `CivilDateTime`, `UtcOffset`, and `OffsetDateTime` for checked calendar and instant conversions without exposing a third-party time type in the public API.

System clock and named time-zone access remain opt-in through the corresponding `system-*` features. Named-zone rules are implemented with Jiff internally, while deterministic and fixed-offset profiles do not pull Jiff into their dependency closure.

## Skip Detection When The Type Is Known

Markdown renderers often know the diagram type from the fence info string. Use the `*_with_type_sync` APIs to skip detection.

```rust
use merman_core::SemanticParser;

fn main() -> Result<(), merman_core::Error> {
    let parser = SemanticParser::new();
    let parsed = parser
        .parse_diagram_with_type_sync(
            "sequence",
            "sequenceDiagram\nAlice->>Bob: Hello",
        )?;

    assert_eq!(parsed.metadata.diagram_type, "sequence");
    Ok(())
}
```

Common internal ids include `flowchart-v2`, `sequence`, `classDiagram`, `stateDiagram`, `architecture`, `mindmap`, and `gantt`.

## Rendering Handoff

If the next step is low-level layout or SVG rendering, prefer
`MermaidEngine::parse_diagram_for_render_model_sync` with `presentation` enabled. It returns the typed render projection of the same
family-owned semantics and avoids building a large compatibility JSON tree. Applications that
start with Mermaid source and want complete SVG, ASCII, layout JSON, or binary output should
normally use `merman::Renderer` with a typed target request; that facade carries the same
projection through the canonical operation control, runtime context, and resource policy.

```rust
use merman_core::{MermaidEngine, ParseOptions};

fn main() -> Result<(), merman_core::Error> {
    let engine = MermaidEngine::new();
    let parsed = engine
        .parse_diagram_for_render_model_sync("flowchart TD; A --> B", ParseOptions::strict())?
        .expect("diagram detected");

    println!(
        "{} -> {}",
        parsed.metadata().diagram_type,
        parsed.model().kind()
    );
    Ok(())
}
```

## Compatibility

For compatibility JSON, add `compat-json` and call `MermaidEngine::parse_diagram_sync(source,
ParseOptions::strict())`. This preserves full theme/config evaluation and its error phase.
`SemanticMetadata::config` retains admitted authored config; `semantic_config` contains effective
semantic policy without calculated theme values. Invalid visual programs can succeed on the
semantic route while the full route returns its existing theme error. Both routes retain
configuration admission, security normalization, and family validation.

The old `Engine` and `ParseMetadata` aliases are removed. Use `MermaidEngine` and
`PresentationMetadata` for full operations, or `SemanticParser` and `SemanticMetadata` for lean
operations. Full custom detectors and compatibility adapters remain full-only. See the
[source migration](https://github.com/Latias94/merman/blob/main/docs/migrations/render-reuse-host-integration.md).

Semantic JSON uses `merman_model::ManagedJson`; keep its managed owner for deep clone, equality, destruction, and output. Direct State, Block, Treemap, and Ishikawa model users must migrate to canonical document/child indices. See the [0.8.0 to 0.9.0 migration](https://github.com/Latias94/merman/blob/main/docs/release/V080_TO_V090_UPGRADE_GUIDE.md#rust-models-and-json) for the original lifecycle change and the [model/source migration](https://github.com/Latias94/merman/blob/main/docs/migrations/model-source-boundaries.md) for current development imports and output handoffs.

`0.12.2` targets Mermaid `12.4.1` (published `0.11.0` targets `12.3.0`; `0.9.x` retains `12.1.0`). Use the matching source revision or published release tag for parser behavior. Family parsers are organized across `merman-core-preprocess`, `merman-core-flow`, `merman-core-graph`, `merman-core-sequence`, and `merman-core-structured` behind `merman-core`. The selected pinned upstream behavior graph is the compatibility authority.

Compatibility semantic JSON is the public serialized parser projection. It is not a second
successful grammar or the master built-in render input. Typed render models and editor facts
project the same family semantic construction into purpose-specific shapes.

The built-in Diagram Family catalog is the authoritative source for ids, aliases, detector order, parser/editor/render capabilities, metadata, configuration namespaces, and authoring headers. The pinned Mermaid catalog is complete and independent of Cargo feature selection. Custom parser overlays remain explicit and do not inherit a built-in renderer or editor capability.

The public Rust flowchart render type is `diagrams::flowchart::FlowchartModel`. The former `FlowchartV2Model` type name was removed during the architecture reset without a deprecated alias. This rename does not change Mermaid's `flowchart-v2` diagram id or the compatibility layout JSON `FlowchartV2` variant key.

Core does not decide user-visible diagnostic merge policy. It reports parser facts and capability gaps; `merman-analysis` owns rule ids, Markdown remapping, recovered-parser deduplication, and editor-facing fallback policy.

## Migration Notes

`Error::DiagramParse` carries `diagnostic: ParseDiagnostic` instead of a raw parse-message field. Call `diagnostic.message()` for display text, and use `diagnostic.span()`, `diagnostic.span_kind()`, and `diagnostic.code()` when an integration can preserve structured parser metadata.

Railroad repetition bounds use `RailroadRepeatBound` for both `min` and `max`. Use `ZERO`, `ONE`, or `RailroadRepeatBound::from(value)` for finite bounds and `RailroadRepeatBound::INFINITY` for an unbounded maximum. Finite bounds serialize as JSON numbers, while infinity serializes as `null`.

## Parser Maintenance

The built-in diagram parsers use handwritten Rust. Class, ER, Flowchart, Sequence, and State
pair their stateful lexers with predictive parsers under `src/diagrams/`. Swimlane shares the
Flowchart grammar. Changes to syntax should exercise the affected semantic snapshots and editor
diagnostic and recovery tests.
