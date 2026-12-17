# Choosing Modes and Best Practices

Start with the [scenario tiers](SCENARIO_TIERS.md) for the measured Output × Input decision matrix,
copyable Cargo recipes, dependency counts, artifact sizes, and latency. Choose the output your
host consumes before choosing a layout or SVG producer.

## Do I need Mermaid v12 Parity?

Mermaid v12 Parity preserves Mermaid 12.4.1 SVG wrapper classes, `<foreignObject>` HTML labels,
and `themeCSS` selectors. Since `0.13.0`, `merman`'s `default` features include `layout-shoal` and
`native-compact` (zero EPL-2.0 crates) and `Renderer::new()` prefers Shoal while keeping Parity SVG
output; enable `layout-mermaid-legacy` and use `Renderer::parity_v12()` if you also need legacy
Dagre, ELK, or Cytoscape layouts. Use these four checks to decide whether your integration actually
needs Parity SVG:

1. **Custom CSS selectors, JS DOM hooks, or snapshot tests tied to Mermaid v12 SVG markup**
   (such as `.node`, `data-points`, `themeCSS`, or `<foreignObject>` HTML) → stay on **Parity**
   (`Renderer::new()`, `svg.profile: "parity"`, T6 / T5c; add `layout-mermaid-legacy` +
   `Renderer::parity_v12()` for legacy layouts).
2. **Arbitrary user-authored Markdown** (all 35 families, HTML labels, `click` directives, or
   `handDrawn` look) where you just want fast, accurate visuals → use **Auto** (`Renderer::fast()`,
   `--svg-profile auto`, `svg.profile: "auto"`, T3b / T4 / `@mermanjs/web/slim` + T5c).
3. **Native GPU or vector canvas** (GPUI, egui, iced, Winc) with no browser SVG DOM → skip SVG
   Parity and render [DrawList v1](../rendering/DRAW_LIST.md) (T2a–T2c; **35/35** families native).
4. **Minimal dependency closure or no EPL-2.0 ELK** → `merman` `0.13.0` defaults are already
   EPL-2.0-free; for the smallest closure, use Lean tiers (T2a, T3a, T5a + T5b: 0 audited heavy
   dependencies) or Shoal-only tiers (T2b, T3b, T4).

> **When unsure:** choose **Auto** (`Renderer::fast()` / `svg.profile: "auto"`) for SVG, documents,
> and web apps; **DrawList v1** for native vector canvases; and default **Parity** only when
> replacing Mermaid v12 SVG output in place.

## Quick routing by host

| If you ship… | Start with… |
| --- | --- |
| Mermaid-compatible SVG or code that depends on the Mermaid v12 DOM | `Renderer::new()` or `svg.profile: "parity"` (T6) |
| SVG for a static site, blog, or preview server | `Renderer::fast()` or `svg.profile: "auto"` (T3b). For flat Flowcharts only, use the strict lean Compact recipe (T3a). |
| Native vector UI in GPUI, egui, iced, or Winc | [DrawList v1](../rendering/DRAW_LIST.md) (T2a–T2c) |
| PNG, JPEG, PDF, or Outlined SVG | `Renderer::fast()` with the export features and a font context, or `merman-cli render --fast` (T4) |
| Browser previews or AI chat | Lazy-load Slim Flowchart or Sequence, upgrading to Full when needed (T5a–T5c) |
| Terminal diagrams or editor diagnostics | ASCII/Unicode (T1a/T1b) or the analysis API (T0) |

See [Feature support by mode](SCENARIO_TIERS.md#feature-support-by-mode) for the full
capability breakdown across Lean, Auto, and Strict Parity (what runs natively, what falls back
automatically, and what returns a typed error).

## Automatic SVG with Parity fallback

With the T3b features, `Renderer::fast()` prefers Shoal where supported, applies the defaults
needed for simple classic diagrams, and tries Compact before falling back to Parity for diagrams
that require it. Explicit layout or styling still takes precedence. `Renderer::new()` keeps the
previous defaults.

```rust
use merman::Renderer;

let renderer = Renderer::fast();
let output = renderer.render_svg("flowchart LR\nA[Start] --> B[Finish]")?;
let svg = output.svg();
let producer = output.output_profile();
```

Use `svg.profile: "auto"` in [Options JSON v4](../bindings/OPTIONS_JSON.md). `layout.backend`
sets a layout default independently of the SVG profile. Compact requires a compiled
`native-compact` producer. When that capability is absent, bindings that support Parity use
Parity for `auto`.

```json
{
  "version": 4,
  "layout": { "backend": "shoal" },
  "svg": { "profile": "auto" }
}
```

For plain CLI rendering, select the SVG producer explicitly or use `--fast` to opt into the
broader fast defaults.

```sh
merman-cli render diagram.mmd --svg-profile auto -o diagram.svg
merman-cli render diagram.mmd --fast -o diagram.pdf
```

Specify `compact` instead of `auto` when your caller requires Compact output and can handle an
unsupported-profile error. Compact does not preserve Mermaid HTML labels, wrapper classes, or
`data-points` attributes. Keep the `parity` pipeline for Compact. Set `resvg-safe` when a
third-party `resvg`/`usvg` consumer requires sealed Parity SVG. A request for this pipeline can
also make Auto choose Parity.

## Native vector without an SVG viewer

DrawList v1 returns typed drawing commands for your own graphics backend. Use T2a for flat
Flowcharts at **34 runtime crates** on the measured target, with `lean-flowchart`,
`layout-shoal-flat`, and `lean-draw-list`. T2b adds Sequence, Class, State, ER, Kanban, Packet,
QuadrantChart, and XYChart. T2c enables all 34 parsers and expands DrawList v1 to 20 native
families (adding Pie, Radar, Railroad, TreeView, Treemap, Gantt, Timeline, GitGraph, Agentflow,
Journey, and C4), and `0.13.0` completes **35/35** native families by adding Swimlane, Block,
Mindmap, Architecture, Requirement, Usecase, JSON/YAML, Info, Cynefin, EventModeling, Ishikawa,
Sankey (solid link colors), Wardley, Venn (`look: classic`), and ZenUML. Unsupported constructs (such as `handDrawn` looks, HTML labels, or Sankey gradient links) return a typed error. See the [DrawList guide](../rendering/DRAW_LIST.md)
for replay, interaction owners, and output limits.

```rust
use merman::Renderer;

let renderer = Renderer::new();
let drawing = renderer.render_draw_list("flowchart LR\nA --> B")?;
```

Use full `layout-shoal` for compound layouts or supported `FitWidth` adaptation. The flat
layout tier is for natural-width Flowcharts without compound groups.

## Native document export

With the T4 features, prefer `DirectPaint` for admitted PNG, JPEG, PDF, or Outlined SVG.
It builds the native output tree directly from the scene without serializing and reparsing SVG.
Automatic export falls back to `SealedSvg` where needed. Read `export_report().tree_source` on
the output when the actual execution path matters.

```rust
use merman::svg::export::{NativeFontContext, bundled_font_data};
use merman::{OperationControl, Renderer};

let fonts = NativeFontContext::from_font_bytes(
    bundled_font_data(),
    Default::default(),
    &OperationControl::new(),
)?;
let renderer = Renderer::builder()
    .fast_defaults()
    .with_native_font_context(fonts)?
    .build()?;
let pdf = renderer.render_pdf("flowchart LR\nA --> B")?;
```

Reuse the renderer and font context for batches. The [export guide](../rendering/RASTER_OUTPUT.md)
covers geometry, colors, fonts, and format options.

## Headless and browser hosts

- **Python, Flutter, Apple, Android, and Typst.** Pass the SVG profile through the existing
  Options JSON argument or the Typst `svg-profile` control. Check the selected artifact's
  capabilities before requiring Compact or a particular layout.
- **Node.js.** Reuse a `createNodeEngine()` instance per worker. Pass
  `{ svg: { profile: "auto" }, layout: { backend: "shoal" } }` for automatic output.
  Prefer asynchronous `renderSvg()` in concurrent server handlers and `renderSvgBufferSync()`
  for synchronous build pipelines that write bytes directly.
- **Browser.** Use the [Slim loader recipe](SCENARIO_TIERS.md#recipes) for progressive
  Flowchart and Sequence previews. Reuse a `RenderSession` when calling WASM directly. Full
  supplies rich diagrams and Parity when the Slim artifact cannot produce the requested output.
