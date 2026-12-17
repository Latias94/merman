# Choosing Merman capabilities

This guide describes the current `main` source, aligning with Mermaid `13.0.0` semantics (while
keeping the Mermaid `12.4.1` SVG DOM baseline intentionally frozen, with `elkjs 0.12.1`,
Cytoscape `3.34.4`, and reference CLI `12.2.0`), [Theme v2](rendering/custom-diagram-themes.md),
[Shoal layout](rendering/SHOAL_LAYOUT.md), [Outlined SVG](rendering/SVG_OUTPUT_PIPELINE.md#outlined-svg),
and [DrawList v1](rendering/DRAW_LIST.md). Use the [host guide](release/PREBUILT_PRODUCTS.md) for
published channel versions, the [upgrade index](release/README.md) for migration steps,
[Choosing modes and best practices](integrations/CHOOSING_MODES.md) to pick between parity, compact
SVG, and direct native export, and the [Rust embedding guide](rendering/RUST_EMBEDDING.md) for
runnable Rust recipes.

There are four independent decisions:

1. **Diagram families (`diagram-*` / `all-diagrams` / `core-diagrams`):** select which languages
   have compiled data models, parsers, or renderers at the owning package.
2. **Compiled capabilities:** choose outputs (`svg`, `outlined-svg`, `native-compact`, `png`,
   `jpeg`, `pdf`, `ascii`), layouts (`layout-dagre`, `layout-elk`, `layout-cytoscape`,
   `layout-shoal`, `layout-grid`, `layout-layered`), `math`, `analysis`, `fixes`, `editor`, and
   native font or runtime adapters.
3. **Runtime policy:** choose deterministic defaults vs. explicitly enabled native clock, time
   zone, randomness, or font discovery.
4. **Resource policy:** bound source size, model complexity, layout work, and output bytes.

The canonical capability vocabulary is [`capabilities/feature-surface-v1.json`](../capabilities/feature-surface-v1.json).
Reproducible release build recipes live in [`capabilities/artifact-profiles-v2.json`](../capabilities/artifact-profiles-v2.json).

## The short version

| Capability | Meaning | Global semantic implication |
| --- | --- | --- |
| `svg` | Mermaid-parity SVG and layout JSON | None (facade forwards `presentation`) |
| `draw-list` / `native-compact` | Compact native SVG (`SvgOutputProfile::NativeCompact`) and `DrawList v1` (all `35/35` logical families) | Implies `svg` (`draw-list` implies `native-compact`) |
| `lean-draw-list` / `lean-compact-svg` | Independent `DrawList v1` and typed Compact SVG outputs for `lean-flowchart` and `lean-sequence` | None |
| `outlined-svg` | Glyph-to-path standalone SVG export (`--svg-outlines`) | Implies `svg` and `native-fonts` |
| `png`, `jpeg`, `pdf` | Independent native image and vector PDF exports | Facade forwards `svg`; independent of `system-fonts` |
| `analysis` | Diagnostics, validation, Markdown/MDX scanning, and semantic analysis | None |
| `fixes` | Requested replacement edits for analysis projections (`FixGeneration::Generate`) | Implies `analysis` |
| `editor` | Parser-backed editor intelligence (facade forwards `analysis`) | None |
| `ascii` | Terminal ASCII / Unicode output | None |
| `layout-dagre`, `layout-elk`, `layout-cytoscape` | Mermaid-compatible graph/mindmap/architecture layout engines | Each implies `svg` |
| `layout-shoal` | Pure-Rust layered, swimlane, grid, card-grid, and Block orthogonal layout engine | Implies `svg` |
| `layout-shoal-flat` | Flat-graph Shoal placement for classic Flowchart | None |
| `layout-grid`, `layout-layered` | Mermaid 12.4 Grid and Layered engines (opt-in for source builds) | Each implies `svg` |
| `math` | RaTeX mathematical-label rendering (opt-in on Rust facade/macro) | Implies `svg` |
| `native-fonts`, `bundled-fonts`, `system-fonts` | Explicit font contexts, optional Cousine fallback bytes, and host font discovery | Facade/CLI forward `svg` |
| `system-clock`, `system-timezone`, `system-random`, `system-timing` | Optional ambient OS adapters (compiled separately, opted in at runtime) | None |
| `icons`, `markdown`, `network-icons`, `parallel-markdown`, `rustdoc`, `shell-completions`, `platform-system-font-default` | CLI workflow commands and font-query policy | Owned by `crates/merman-cli/Cargo.toml` |

Owner-local Rust projection features on `merman` and `merman-core` (`presentation`, `compat-json`,
`editor-facts`) control canonical vs. full presentation data; defaults-off family selections and
ASCII use canonical semantics without visual theme evaluation. Native binding crates
(`merman-bindings-core`, `merman-ffi`, `merman-uniffi`, `merman-android-jni`) also expose an atomic
`native-runtime` feature covering `system-clock` + `system-timezone` + `system-random`.

### Facade defaults and convenience groups

- **`merman` default features (`0.13.0`):** `all-diagrams`, `svg`, `layout-shoal`,
  `native-compact` (zero EPL-2.0 dependencies; omits `layout-mermaid-legacy`, `math`,
  `outlined-svg`, `png`/`jpeg`/`pdf`). On `0.12.x`, default was `all-diagrams`, `svg`,
  `layout-cytoscape`, `layout-dagre`, `layout-elk`.
- **`merman-rustdoc`** defaults to `all-diagrams`, `svg`, and `layout-shoal`. Select other
  layout engines and `math` explicitly.
- **`ascii-diagrams`** aliases `all-diagrams` now that ASCII covers all 35 families.
  Select `ascii` separately on `merman` to enable terminal output.
- **`core-diagrams`** (`merman`): Flowchart, Sequence, Class, State, ER, Gantt, Mindmap,
  Architecture, Block, C4, Pie, and XY Chart. Pair with an output and layout feature.
- **`layout-mermaid-legacy`** (`merman`): `layout-dagre + layout-elk + layout-cytoscape`.

There is no global `preset-*` feature lattice because Cargo features are additive. Use
`cargo tree -e features` in the final consumer workspace to verify the resolved closure and notices.

### Lean Flowchart and Sequence

On `merman`, disable default features and select `lean-flowchart,layout-shoal-flat` or
`lean-sequence`. Then select `lean-draw-list` for `Renderer::render_draw_list` or
`lean-compact-svg` for `Renderer::render_compact_svg`. The lean input path accepts plain labels
and uses classic appearance defaults. Rich HTML, links, authored CSS, and source configuration
produce structured capability errors. The flat Shoal closure supports classic Flowchart nodes
and linear routes. Compound subgraphs and `FitWidth` require the full layout capability.
See [DrawList and Compact SVG recipes](rendering/DRAW_LIST.md#lean-rust-builds).

## Pick a workflow

### Try the experimental Shoal layout

Starting in `0.13.0`, default Rust builds of `merman`, `merman-cli`, `@mermanjs/web`,
`@mermanjs/web-render`, `@mermanjs/node`, `@mermanjs/node-wasm`, native SDK packages, Typst
(`0.7.0`), and the Playground bundle `layout-shoal` and prefer Shoal by default (with zero EPL-2.0
dependencies in default Rust builds).

Select Shoal in diagram frontmatter, CLI `--layout shoal`, or Rust
`Renderer::builder().with_default_layout(LayoutBackend::Shoal)`:

```mermaid
---
config:
  layout: shoal
---
flowchart LR
    A[Review] -->|approved| B[Publish]
```

Shoal is the default for **11 families** (Flowchart, Agentflow, Swimlane, Class, State, ER,
Requirement, Usecase, Architecture, C4, and Block) and is also available opt-in via `layout: shoal`
for **EventModeling** (orthogonal relation routing) and **Mindmap** (layered hierarchy, keeping
`tidy-tree` as default) — **13 families** total. It supports `--fit-width` width adaptation and
wide-fan folding, `swimlane.lineHops`, and interactive `ShoalLayoutFrame` edit-replay hints.

See the [Shoal layout guide](rendering/SHOAL_LAYOUT.md),
[width adaptation and preview frames](rendering/HEADLESS_LAYOUT.md#shoal-width-adaptation-and-preview-frames),
[Playground guide](../platforms/web/README.md#try-shoal-in-playground),
[standalone crate](../crates/merman-layout-shoal/README.md), and
[2026-12-04 layout benchmark](performance/2026-12-04-shoal.md).

### Optional CLI Fonts

Both default Cargo source builds (`default`) and official release builds (`cli-release`) of
`merman-cli` include `native-fonts`, `system-fonts`, and `platform-system-font-default`.
For custom CLI builds, `platform-system-font-query` enables explicit platform queries and
`platform-system-font-default` also makes them the default. The equivalent library capability
is `platform-font-query` on `merman` and `merman-export`.

- **Mermaid SVG** defaults to deterministic, font-agnostic measurement without discovering system
  fonts.
- **Mermaid Outlined SVG, PNG, JPEG, and PDF** share one native font context between layout and
  painting/outlining, querying OS fonts on demand via the platform service (DirectWrite on Windows,
  Core Text on macOS, Fontconfig on Linux/FreeBSD — with automatic fallback to bounded directory
  discovery on Linux when Fontconfig is unavailable unless `--font-system platform` is forced).
- **Explicit font files (`--font-file` / `--font-dir`)** select native measurement with a closed,
  reproducible font set (`--font-system on|platform|bounded` opts back into system fallback).
- **Outlined SVG (`--svg-outlines`)** converts glyphs to `<path>` outlines (or embedded bitmap
  strikes for color emoji) so viewers do not need fonts installed. Ordinary SVG keeps selectable
  `<text>` and does not embed fonts.
- **Library defaults remain opt-in:** `merman-export` codec features (`png`, `jpeg`, `pdf`,
  `outlined-svg`) do not implicitly enable `system-fonts`. Supply `NativeFontContext::from_font_bytes`
  (optionally with `bundled-fonts` Cousine) or enable `system-fonts` explicitly.

For exact CLI flags (`--font-measurement`, `--font-system`, `--font-max-bytes`,
`--font-max-measurements`, `--font-family`), raw SVG behavior, and `capabilities --json` fields,
see [CLI Explicit Fonts](../crates/merman-cli/README.md#explicit-fonts) and
[Matching standalone SVG labels to resvg fonts](rendering/RUST_EMBEDDING.md#match-standalone-svg-labels-to-resvg-fonts).

### Workflow summary table

| Workflow | Recommended package | Typical selection |
| --- | --- | --- |
| Deterministic SVG in Rust | `merman` | Defaults (`all-diagrams + svg + layout-shoal + native-compact`), or `default-features = false, features = ["diagram-sequence", "diagram-pie", "svg"]` |
| Lean graph SVG in Rust (no ELK) | `merman` | `default-features = false, features = ["core-diagrams", "svg", "layout-dagre"]` or `layout-shoal` |
| SVG + DrawList v1 / NativeCompact | `merman` | Included in defaults (`native-compact`), covering all `35/35` logical families |
| Outlined SVG, PNG, JPEG, PDF in Rust | `merman` | Add `outlined-svg`, `png`, `jpeg`, and/or `pdf` plus `system-fonts` or explicit `NativeFontContext` |
| Lint and diagnostics | `merman-analysis` | `all-diagrams` (or `diagram-*`); add `fixes` for edits |
| Editor library | `merman-editor-core` or `merman` | `default-features = false, features = ["all-diagrams", "editor"]` |
| Terminal output in Rust | `merman` or `merman-ascii` | Select `ascii-diagrams` or individual `diagram-*` features with defaults disabled. Add `ascii` on `merman`. |
| Standalone LSP server | `merman-lsp` | `--no-default-features --features all-diagrams,fixes,stdio` |
| Complete diagram CLI | `merman-cli` | Default includes all families, Dagre/ELK/Cytoscape/Shoal, DrawList, Outlined SVG, PNG/JPEG/PDF, ASCII, analysis/fixes, Markdown, `rustdoc`, and `platform-system-font-default`; `cli-release` adds `math` and `network-icons` |
| Checked Rustdoc fragments | `merman-cli rustdoc` | Zero renderer/proc-macro dependency in the documented crate |
| One-step Rustdoc attribute macro | `merman-rustdoc` | Default `all-diagrams + svg + layout-shoal`, optional `math` |
| Browser rendering / full SDK | `@mermanjs/web-render` / `@mermanjs/web` | Bundled SVG, DrawList v1, math, Dagre/ELK/Cytoscape/Shoal (full adds analysis, editor, fixes, ASCII) |
| Node.js / SSG rendering | `@mermanjs/node` / `@mermanjs/node-wasm` | Bundled SVG, Layout JSON, Edge Geometry, DrawList v1, math, Dagre/ELK/Cytoscape/Shoal, Theme v2 |
| Typst rendering | `@preview/merman` | Wrapper `0.7.0` bundles SVG, analysis, Dagre/ELK/Cytoscape/Shoal, and Theme v2 |
| Native C / WASI embedding | `sdk-native-full` / `sdk-wasi-full` | Native C ABI 4 includes SVG, Outlined SVG, DrawList v1, PNG/JPEG/PDF, ASCII, analysis, fixes, math, ELK, caller fonts; WASI ABI 1 includes SVG, PNG, math, ELK, caller fonts |
| Flutter / Python / Apple / Android | Registry / release package | Current source bundles SVG, DrawList v1, ASCII, analysis, fixes, math, Shoal (default), Dagre/ELK/Cytoscape (Flutter uses ABI 4; Python/Apple use UniFFI API 8; Android uses JNI API 2) |

## Select diagram families

Positive `diagram-*` features gate data models, parsers, and family renderers across all crates.
`merman_model::family::diagram_family_selectors()` lists all 35 selectors (`all-diagrams` is their
union). Aliases (`graph`, `flowchart-v2`, `agentflow-beta`, `xychart-beta`) belong to their owning
family; `diagram-flowchart` and `diagram-swimlane` are selected independently.

```toml
[dependencies]
merman = { path = "../merman/crates/merman", default-features = false, features = ["svg", "diagram-flowchart", "diagram-gantt", "layout-dagre"] }
```

- `supported_diagrams()` reports compiled parsers; `diagram_family_capabilities()` reports all known
  families with exact parser/editor/typed-model flags.
- Strict parsing of a compiled-out family returns `UnsupportedDiagram` (`merman.parse.unsupported_diagram`);
  SVG and ASCII outputs validate their own local handlers before layout.
- See [ADR-0091](adr/0091-selectable-diagram-families.md) and
  [handling unavailable languages and backends](rendering/RUST_EMBEDDING.md#handle-unavailable-languages-and-backends).

## Rust examples

### Complete SVG

```toml
[dependencies]
merman = { path = "crates/merman", default-features = false, features = ["all-diagrams", "svg", "layout-cytoscape", "layout-dagre", "math"] }
```

```rust
use merman::{OperationControl, RenderOutput, RenderRequest, Renderer, SvgRequest};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = Renderer::new().render(RenderRequest::svg(
        "flowchart TD\n  A[Start] --> B[Done]",
        OperationControl::new(),
        SvgRequest::default(),
    ))?;
    let RenderOutput::Svg(Some(svg)) = output else {
        return Err("no Mermaid diagram detected".into());
    };
    std::fs::write("diagram.svg", svg.svg())?;
    Ok(())
}
```

### SVG without general-purpose layout engines

```toml
[dependencies]
merman = { path = "crates/merman", default-features = false, features = ["svg", "diagram-sequence", "diagram-pie"] }
```

Sequence and Pie own their layouts. Graph families (Flowchart, Class, State, ER, Requirement,
Usecase, Agentflow, Swimlane) require at least one compiled graph layout engine:

| Graph Cargo feature in addition to `svg` + `diagram-*` | Layout selection |
| --- | --- |
| `layout-dagre` | `layout: dagre`, or fallback when ELK is absent |
| `layout-elk` | Mermaid 12 default (`layout: elk` / ELK algorithms; EPL-2.0) |
| `layout-shoal` | Pure-Rust `layout: shoal` (default across 11 families; opt-in for EventModeling and Mindmap) |
| `layout-shoal-flat` | Lean flat-graph-only `layout: shoal` subset for size-constrained Flowchart builds |
| `layout-grid` | Mermaid 12.4 `layout: grid` (9 graph/mindmap families) |
| `layout-layered` | Mermaid 12.4 `layout: layered` (9 graph/mindmap families) |
| No graph engine | Default request reports missing `layout-shoal` (or `layout-elk` with `prefer_shoal: false`); explicit `layout: dagre` reports missing `layout-dagre` |

With `default-features = false`, always include `layout-dagre` (or `layout-shoal` / `layout-elk`)
when rendering graph diagrams, and allow the corresponding `RenderCapability::Layout*` when using a
custom `RenderCapabilityPolicy`. See
[setting an application layout default](rendering/RUST_EMBEDDING.md#set-an-application-layout-default).

### Explicit system adapters and exports

```toml
[dependencies]
merman = {
    path = "crates/merman",
    default-features = false,
    features = [
        "all-diagrams",
        "svg",
        "layout-dagre",
        "layout-cytoscape",
        "outlined-svg",
        "png",
        "pdf",
        "system-fonts",
        "system-clock",
        "system-timezone",
        "system-random",
    ],
}
```

Compiling `system-*` adapters makes them available without changing deterministic defaults; opt in
per operation with `RenderEnvironment::try_native()` or `{"runtime_policy":"native"}`. Binding
crates bundle those three adapters under the atomic `native-runtime` feature.

## CLI and Rustdoc

- **`merman-cli`:** default source builds include all families, SVG, DrawList (`draw-list`),
  Outlined SVG (`outlined-svg`), PNG/JPEG/PDF, ASCII, analysis/fixes, Dagre/ELK/Cytoscape/Shoal,
  local icons, Markdown/parallel Markdown, `rustdoc`, shell completions, native adapters, and
  `platform-system-font-default`. `cli-release` additionally enables `math` and `network-icons`.
  Build lean executables with `--no-default-features --features all-diagrams,analysis` (lint-only) or
  `all-diagrams,markdown,layout-dagre`.
- **Rustdoc:** choose between checked static fragments (`merman-cli rustdoc build/check`, zero
  Merman dependencies in the documented crate) and the one-step attribute macro (`merman-rustdoc`,
  defaults to `all-diagrams + svg + layout-shoal`, opt-in `math`).
  See the [`merman-cli` Rustdoc guide](../crates/merman-cli/README.md#rustdoc-fragments) and
  [`merman-rustdoc` README](../crates/merman-rustdoc/README.md).

## Runtime and resource policy

- Deterministic clock, UTC time zone, and fixed randomness are always the default.
- Resource profiles bound source bytes, model cardinality, nesting, layout work, SVG size, and
  embedded media: `interactive` (general/binding default), `constrained` (untrusted submissions;
  rejects math even when compiled), `trusted-native` (local CLI/batch), and
  `unbounded-for-trusted-input` (trusted input with outer isolation). See
  [Resource policy](integrations/RESOURCE_POLICY.md).

## Removed feature names

| Removed name | Replacement |
| --- | --- |
| `full`, `core-full`, `tiny`, registry profiles | Disable defaults and select `diagram-*` / `all-diagrams` plus capability leaves |
| `render` | `svg` |
| `raster` | One or more of `png`, `jpeg`, `pdf` |
| `cytoscape-layout`, `elk-layout` | `layout-cytoscape`, `layout-elk` |
| `ratex-math` | `math` |
| `host-*`, `core-host` | `system-clock`, `system-timezone`, `system-random`, `system-timing` |
| `preset-*`, `*-no-elk` | Direct positive leaf features; use `artifact-profiles-v2.json` for release recipes |
