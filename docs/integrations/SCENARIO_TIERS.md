# Scenario tiers for Merman 0.13.0

## Do I need Mermaid v12 Parity?

Choose T6 for v12 DOM consumers and legacy layout snapshots. For a docs site, start with T3b
and add `parity-svg` for rich labels. For a native painter, use T2. [Choosing modes](CHOOSING_MODES.md)

## Decision matrix (Output × Input)

| Host | Controlled inputs | All 35 families | v12 markup |
| --- | --- | --- | --- |
| Linter or IDE | T0 with a family allowlist | T0 | Choose input policy independently |
| Terminal | T1a | T1b | Use T6 for SVG |
| Canvas | T2a or T2b | T2c | Use T6 for DOM consumers |
| Site or server | T3a | T3b | T6 |
| Print or raster | T4 DirectPaint | T4 with optional fallback | T4 with `parity-svg` |
| Browser | T5a or T5b | T5c | T5c with Parity |
| Rustdoc | Macro with family selectors | Macro defaults | Add `parity-svg` for HTML |

## Feature support by mode

| Input | Lean | Auto | Parity |
| --- | --- | --- | --- |
| Plain labels | Selected Flowchart or Sequence subset | Compact for 35/35 bare families | Mermaid 12.4.1 markup |
| Compound graphs or width adaptation | Flat builds accept natural width only | Full Shoal where supported | Uses the same layout decision |
| HTML labels, trusted `themeCSS`, explicit Sankey gradients | Unsupported | Requires `parity-svg` | Supported |
| `handDrawn` or `sketch` | Unsupported | Include both `rough-svg` and `parity-svg` | Requires `rough-svg` |
| Native canvas | Lean DrawList | Use `render_draw_list` for admitted scenes | SVG consumers only |

Auto projects inherited HTML and Sankey settings to text and solid links. Explicit choices that
need a missing capability fail with `MissingCapability`. DrawList and strict Compact reject
unsupported constructs. [Admission by family](../rendering/DRAW_LIST.md)

## Cargo feature closures

These are unique normal packages, including the root and normal proc-macro dependencies, from
`cargo tree --locked -e normal` on Windows x64 (T5 uses `wasm32-unknown-unknown`). Count each
package and version once. Rows use `merman` with defaults disabled unless marked otherwise.

| Tier | Features or artifact profile | Packages |
| --- | --- | ---: |
| T0 analysis | `all-diagrams,analysis` | 89 |
| T1a Flowchart text | `diagram-flowchart,ascii` | 93 |
| T1b all terminal | `all-diagrams,ascii` | 100 |
| T2a lean canvas | `lean-flowchart,layout-shoal,lean-draw-list` | 41 |
| T2b nine-family canvas | Nine selectors below plus `layout-shoal,draw-list` | 119 |
| T2c all canvas | `all-diagrams,layout-shoal,draw-list` | 125 |
| T3a lean SVG | `lean-flowchart,layout-shoal,lean-compact-svg` | 41 |
| T3b Auto | Defaults (`all-diagrams,svg,layout-shoal,native-compact`) | 125 |
| T4 DirectPaint | Defaults + `png,jpeg,pdf,outlined-svg,bundled-fonts` | 190 |
| T5a Slim Flowchart | `merman-wasm` profile `web-slim-flowchart` | 58 |
| T5b Slim Sequence | `merman-wasm` profile `web-slim-sequence` | 64 |
| T5c Full | `merman-wasm` profile `web-full` | 191 |
| T6 v12 replay | Defaults + `parity-svg,rough-svg,layout-mermaid-legacy` | 135 |
| Rustdoc | `merman-rustdoc` defaults | 132 |

### License and dependency audit

Full Shoal now costs the same 41 packages as `layout-shoal-flat` for T2a and T3a, down from
107 with the SVG dependency. The published lean recipes in the [profile manifest](../../capabilities/artifact-profiles-v2.json)
use the flat leaf. T5c and T6 include EPL-2.0 ELK. The other rows omit ELK. Merman's own
license is MIT OR Apache-2.0. [Third-party notices](../../THIRD_PARTY_NOTICES.md)

T3b and macro defaults omit Parity and `roughr-merman`. The macro includes `svg-inline-contract`
for strict validation and ID relocation. The `rustdoc-static-svg` profile includes both optional
producers and ELK. For T4, `platform-font-query` enables OS lookups as an alternative to supplying
bundled bytes. Add `parity-svg` for `SealedSvg` fallback.

## Artifact footprint

The [archived measurements](../performance/scenario-tiers-latest.json) cover earlier builds on
Apple silicon and Node-hosted Wasm. Use the package counts above for current feature comparisons.

## Representative latency

See the [Windows x64 comparison](../performance/2026-12-17-mermaid-v13-ga-and-shoal-default.md)
for per-workload timings, output sizes and exact SVG profiles. The older receipt's default Parity
measurements predate Auto on the Rust facade.

## Recipes

Copy one dependency for the 0.13.0 release. Use the [Rust embedding guide](../rendering/RUST_EMBEDDING.md)
for local checkout paths and a font context.

Analyzer (T0)

```toml
[dependencies]
merman = { version = "0.13.0", default-features = false, features = ["all-diagrams", "analysis"] }
```

Flowchart terminal (T1a)

```toml
[dependencies]
merman = { version = "0.13.0", default-features = false, features = ["diagram-flowchart", "ascii"] }
```

All-family parser with terminal output (T1b)

```toml
[dependencies]
merman = { version = "0.13.0", default-features = false, features = ["all-diagrams", "ascii"] }
```

Flowchart DrawList (T2a)

```toml
[dependencies]
merman = { version = "0.13.0", default-features = false, features = ["lean-flowchart", "layout-shoal", "lean-draw-list"] }
```

Nine-family DrawList (T2b)

```toml
[dependencies]
merman = { version = "0.13.0", default-features = false, features = ["diagram-flowchart", "diagram-sequence", "diagram-class", "diagram-state", "diagram-er", "diagram-kanban", "diagram-packet", "diagram-quadrant-chart", "diagram-xychart", "layout-shoal", "draw-list"] }
```

DrawList with all parsers (T2c)

```toml
[dependencies]
merman = { version = "0.13.0", default-features = false, features = ["all-diagrams", "layout-shoal", "draw-list"] }
```

Flowchart Compact SVG (T3a)

```toml
[dependencies]
merman = { version = "0.13.0", default-features = false, features = ["lean-flowchart", "layout-shoal", "lean-compact-svg"] }
```

Auto SVG (T3b)

```toml
[dependencies]
merman = { version = "0.13.0", default-features = false, features = ["all-diagrams", "svg", "layout-shoal", "native-compact"] }
```

Document export (T4)

```toml
[dependencies]
merman = { version = "0.13.0", default-features = false, features = ["all-diagrams", "svg", "layout-shoal", "native-compact", "png", "jpeg", "pdf", "outlined-svg", "bundled-fonts"] }
```

Strict Parity (T6)

```toml
[dependencies]
merman = { version = "0.13.0", features = ["parity-svg", "rough-svg", "layout-mermaid-legacy"] }
```

Rustdoc

```toml
[dependencies]
merman-rustdoc = "0.13.0"
```

Call `Analyzer::default().analyze(source)` for T0. Use `Renderer::new()` with `render_ascii`
for T1, `render_draw_list` for T2, `render_compact_svg` for T3a and `render_svg` for T3b.
T6 uses `Renderer::parity_v12().render_svg(source)?`.

**CLI.** Use the full CLI to render terminal text, Auto SVG or DirectPaint PDF.

```sh
merman-cli render diagram.mmd --format ascii -o -
merman-cli render diagram.mmd --svg-profile auto -o diagram.svg
merman-cli render diagram.mmd --fast -o diagram.pdf
```

**Browser.** Build the two Slim modules from a Merman source checkout with `wasm-pack`. Keep their generated modules beside the app and install `@mermanjs/web` for the loader and Full fallback.

```sh
wasm-pack build crates/merman-wasm --target web --profile wasm-size --no-pack \
  --out-dir "$(pwd)/wasm/flowchart" -- --locked --no-default-features \
  --features layout-shoal-flat,lean-compact-svg,lean-flowchart
wasm-pack build crates/merman-wasm --target web --profile wasm-size --no-pack \
  --out-dir "$(pwd)/wasm/sequence" -- --locked --no-default-features \
  --features lean-compact-svg,lean-sequence
npm install @mermanjs/web
```

```js
import { createSlimEngine } from "@mermanjs/web/slim";

async function loadSlim(modulePromise) {
  const module = await modulePromise;
  await module.default();
  return module;
}

const engine = createSlimEngine({
  loadFlowchartSlim: () => loadSlim(import("./wasm/flowchart/merman_wasm.js")),
  loadSequenceSlim: () => loadSlim(import("./wasm/sequence/merman_wasm.js")),
  loadFull: async () => {
    const web = await import("@mermanjs/web");
    await web.initMerman();
    const session = web.createRenderSession();
    return {
      renderSvg: (source, optionsJson) => session.renderSvg(source, optionsJson),
      renderSvgWithTextMeasurer: (source, optionsJson, measurer) =>
        session.renderSvgWithTextMeasurer(source, measurer, optionsJson),
      warmup: () => session.warmup(),
      free: () => session.free(),
    };
  },
});

const svg = await engine.renderSvg("flowchart LR\nA --> B");
```

[Options JSON v4](../bindings/OPTIONS_JSON.md) treats ��layout.backend` independently of
`svg.profile`. Omitted profiles select Parity on Full and Auto on Compact-only custom builds.
