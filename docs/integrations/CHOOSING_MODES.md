# Choosing Modes and Best Practices

Merman exposes granular controls for layout engines, SVG output profiles, export pipelines, and
transport APIs so advanced hosts can enforce strict contracts. Most applications do not need to tune
individual switches. Start by choosing one of the **three recipes** below, and leave all other
options at their defaults unless a specific requirement calls for them.

## Start with 3 recipes

| Recipe | Pick this when | Switches to set | What you get |
| --- | --- | --- | --- |
| **1. Mermaid v12 Parity** *(default)* | You are replacing Mermaid.js in docs, Markdown, or browsers and need HTML `<foreignObject>` labels, Mermaid CSS classes, or exact v12 DOM parity. | **None.** Use default `Renderer` / `MermanEngine` / `initMerman`. | Full 34-family Mermaid `12.4.1` compatibility and byte-stable v12 SVG structure. |
| **2. Fast Compact SVG (`Shoal` + `compact`)** | You want the lowest latency and smallest SVG payload (`-81%` to `-96%` bytes) for servers, static-site generators, dashboards, AI/editor previews, or large Flowcharts / Sequence diagrams. | Layout `shoal` + SVG profile `compact` (with `look: classic`, `theme: default`, and `htmlLabels: false` in diagram or site config). | Lean SVG without `<foreignObject>` or Base64 `data-points`, `O(V + E)` chain/star fast paths, and sub-millisecond to ~1.57 ms 500-node renders. |
| **3. Fast Native Export (`NativeCompact` + `DirectPaint`)** | You are generating **PNG**, **JPEG**, **PDF** (with selectable text), or **Outlined SVG** from Rust or native hosts. | Pass `SvgOutputProfile::NativeCompact` on `PngRequest`, `JpegRequest`, `PdfRequest`, or `OutlinedSvgRequest`. | Builds `usvg::Tree` directly from `PaintScene` (`ExportTreeSource::DirectPaint`), bypassing `ResvgSafe` XML serialization/parsing (`1.8x–2.9x` faster PDF & Outlined SVG, ~30 ms faster 500-node PNG), with automatic fallback to `SealedSvg` for unsupported constructs. |

> **Compatibility promise:** Default rendering stays on **Recipe 1 (Mermaid v12 Parity)** until
> Mermaid v13 GA. Opt into **Recipe 2** or **Recipe 3** explicitly whenever you want v13-class lean
> output and maximum speed today.

---

## Which switch actually matters?

Think of Merman's options in four layers instead of one flat bag of flags:

| Layer | Switch | Default | Change it when |
| --- | --- | --- | --- |
| **1. Layout engine** | `layout.backend` (or frontmatter `layout:`) | Family default (`dagre` / `elk` / `cytoscape`) | Set `shoal` for large, cyclic, or compound Flowcharts, deterministic topology-order stability, or `FitWidth` adaptation. |
| **2. SVG producer** | `svg.profile` (`SvgOutputProfile`) | `parity` (`MermaidV12Parity`) | Set `compact` (`NativeCompact`) for lean SVG payloads, typed N-API/WASM fast paths, or `DirectPaint` native PNG/JPEG/PDF/Outlined export. |
| **3. SVG post-pipeline** | `svg.pipeline` (`SvgPipeline`) | `parity` | **Leave default** for browsers and `compact`. Set `static` for fixed illustrations without animation rules, or `resvg-safe` only when feeding parity SVG to a third-party `resvg`/`usvg` parser. Never use `readable` for browser display. |
| **4. Host API & bundle** | Engine reuse, `Buffer`, `prepare()`, `renderBatch()`, `@mermanjs/web/slim` | One-shot async string / full WASM | Reuse one engine/session per worker; pick `renderSvgBufferSync`, `prepare()`, `renderBatch`, or `@mermanjs/web/slim` by workload shape (see host recipes below). |

### Prerequisites for `compact` (`NativeCompact`)

When opting into `svg.profile: "compact"` (Recipe 2 or Recipe 3), the source or shared `site_config`
must satisfy the compact producer's admission rules:

- **Flowchart:** `look: classic`, `htmlLabels: false`, `flowchart.htmlLabels: false`, and a
  supported curve (`linear`, `basis`, or `rounded` with Shoal; `linear` with Dagre; `rounded` with
  ELK). No `classDef`/authored `themeCSS`/HTML tags.
- **Sequence:** `look: classic`, `theme: default` (actor palette disabled), no `box` frames, and no
  authored `themeCSS`.

If a diagram uses HTML labels, `themeCSS`, RoughJS (`look: handDrawn`), or a diagram family outside
compact admission:

- In **direct export (Recipe 3)**, Merman **automatically falls back** to `SealedSvg` (`ResvgSafe`)
  and reports `ExportTreeSource::SealedSvg` in the export report.
- In **`@mermanjs/web/slim`**, the progressive loader **automatically upgrades** to `full.wasm` and
  reports the transition via `onUpgrade` — zero false rejections.
- In **standalone SVG (`compact`)**, Merman returns a typed `UnsupportedSvgOutputProfile` error so
  you can explicitly choose whether to retry with `parity` or enforce strict compact output.

---

## Copy-paste recipes by host

### Rust (`merman`)

#### Recipe 1: Drop-in Mermaid v12 Parity

```rust
use merman::Renderer;

let renderer = Renderer::new(); // create once, reuse across diagrams
let output = renderer.render_svg("flowchart LR\n  A[Start] --> B[End]")?;
let svg: &str = output.svg();
```

#### Recipe 2: Fast Compact SVG with Shoal

Enable `features = ["diagram-flowchart", "layout-shoal", "native-compact"]` (or
`layout-shoal-flat` if you only render flat Flowcharts without subgraphs/lanes/FitWidth):

```rust
use merman::svg::SvgOutputProfile;
use merman::{LayoutBackend, Renderer};

let renderer = Renderer::builder()
    .with_default_layout(LayoutBackend::Shoal)
    .with_output_profile(SvgOutputProfile::NativeCompact)
    .build()?;

let source = "---\nconfig:\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n---\nflowchart LR\n  A[Start] --> B[End]\n";
let output = renderer.render_svg(source)?;
```

#### Recipe 3: Fast Native PNG / JPEG / PDF / Outlined SVG (`DirectPaint`)

```rust
use merman::svg::SvgOutputProfile;
use merman::theme::Color;
use merman::{
    LayoutBackend, OperationControl, PdfRequest, PngRequest, RenderOutput, RenderRequest,
    Renderer, SvgRequest,
};

let renderer = Renderer::builder()
    .with_default_layout(LayoutBackend::Shoal)
    .build()?;

let compact_svg = SvgRequest::default()
    .with_output_profile(SvgOutputProfile::NativeCompact)
    .with_background(Color::rgb(255, 255, 255));

// Bypasses ResvgSafe XML serialization & XML/CSS parse on admitted scenes;
// automatically falls back to SealedSvg for themeCSS, RoughJS, or other families.
let png = renderer.render(RenderRequest::png(
    source,
    OperationControl::new(),
    PngRequest::default().with_svg(compact_svg.clone()),
))?;
if let RenderOutput::Png(Some(out)) = png {
    // Verify execution path if needed: out.export_report().tree_source
    let bytes: Vec<u8> = out.into_bytes();
}

let pdf = renderer.render(RenderRequest::pdf(
    source,
    OperationControl::new(),
    PdfRequest::default().with_svg(compact_svg),
))?;
```

#### Choosing Rust Cargo layout features

- Use **`layout-shoal`** for general applications (supports flat, compound subgraphs, lanes, grid,
  card-grid, and `FitWidth` adaptation across all 11 Shoal families).
- Use **`layout-shoal-flat`** only for size-constrained embedded/WASM targets that render flat
  natural-width Flowcharts without compound subgraphs or adaptive folding.

---

### Node.js (`@mermanjs/node` and `@mermanjs/node-wasm`)

```js
import { createNodeEngine } from "@mermanjs/node";

// 1. Create ONCE per process/worker; eagerInit calls engine.warmup() before resolving.
// Tip: putting `site_config` (`theme: "default"`, `look: "classic"`, `htmlLabels: false`,
// `flowchart: { htmlLabels: false }`) in `bindingOptions` lets you pass raw Mermaid source
// directly to compact mode without prepending YAML frontmatter to every diagram.
const engine = await createNodeEngine({ eagerInit: true });

try {
  // 2. Drop-in Parity SVG (async for HTTP servers / concurrent workers)
  const paritySvg = await engine.renderSvg("flowchart LR\nA --> B");

  // 3. Fast Compact SVG via typed N-API shortcut (skips JSON encode/parse)
  const compactSvg = engine.renderSvgSync(compactSource, {
    layout: { backend: "shoal" },
    svg: { profile: "compact" },
  });

  // 4. Zero UTF-8->UTF-16 V8 string decode when writing directly to HTTP responses or files
  const compactBuf = engine.renderSvgBufferSync(compactSource, {
    layout: { backend: "shoal" },
    svg: { profile: "compact" },
  });

  // 5. Parse once, re-render many times (layout comes from source frontmatter or engine bindingOptions)
  const prepared = engine.prepare(compactShoalSource);
  try {
    const first = prepared.renderSvgBufferSync({ svg: { profile: "compact" } });
    const second = prepared.renderSvgBufferSync({
      diagramId: "preview-2",
      svg: { profile: "compact" },
    });
  } finally {
    prepared.dispose();
  }

  // 6. Batch many diagrams in one boundary call (cooperative AbortSignal supported on N-API)
  const batch = engine.renderBatchSync([
    { source: compactSource, options: { layout: { backend: "shoal" }, svg: { profile: "compact" } } },
    { source: "flowchart TD\nX --> Y", options: { layout: { backend: "shoal" } } },
  ]);
} finally {
  await engine.dispose();
}
```

**Choosing the right Node method:**

| Workload | Recommended method | Why |
| --- | --- | --- |
| Concurrent HTTP server / worker queue | `renderSvg()` or `renderBatch(reqs, { signal })` | Non-blocking libuv workers + cooperative `AbortSignal` cancellation. |
| Synchronous SSG / CLI / build step | `renderSvgSync()` or `renderSvgBufferSync()` | Avoids Promise microtask overhead; `Buffer` skips UTF-8 → UTF-16 V8 string conversion. |
| Repeated renders of the same diagram | `engine.prepare(source)` | Parses once; cuts 500-node Flowchart render time below `1.0–1.2 ms`. |
| Need `metadata_json` (e.g. `theme_outcome`) | `executeOperation()` | Typed SVG helpers return raw SVG string/`Buffer` directly without metadata envelope. |

---

### Browser (`@mermanjs/web` and `@mermanjs/web/slim`)

#### Progressive loading with `@mermanjs/web/slim`

If page load / First Diagram Paint matters and most diagrams are flat Flowcharts or standard
Sequence diagrams, import the lightweight `@mermanjs/web/slim` orchestrator (`~3.2 KB` gzipped JS)
and supply lazy loaders for your slim and full WASM artifacts:

```ts
import { createSlimEngine } from "@mermanjs/web/slim";

const engine = createSlimEngine({
  loadFlowchartSlim: async () => {
    const mod = await import("./pkg/slim-flowchart/merman_wasm.js");
    await mod.default();
    return mod; // exposes `RenderSession`
  },
  loadSequenceSlim: async () => {
    const mod = await import("./pkg/slim-sequence/merman_wasm.js");
    await mod.default();
    return mod;
  },
  loadFull: async () => {
    const web = await import("@mermanjs/web");
    await web.initMerman();
    return web.createRenderSession();
  },
  onUpgrade: (event) => {
    console.debug(`upgraded ${event.from} -> ${event.to}: ${event.reason}`);
  },
});

// Flat Flowchart -> loads ONLY slim-flowchart (~2.21 MiB Brotli vs 6.11 MiB Brotli / 8.40 MiB gzip full)
const fast = await engine.renderSvg("flowchart LR\n  A --> B");

// Nested subgraphs, rich HTML labels, Gantt/Class/ER, or parity -> transparently upgrades to full
const rich = await engine.renderSvg("flowchart TD\n  subgraph G\n    A[<b>Rich</b>] --> B\n  end");
```

#### Persistent `RenderSession` in WASM

When calling `merman-wasm` directly, always construct **one `RenderSession`** and reuse it across
renders instead of invoking one-shot top-level functions:

- `session.warmup()` initializes the cached `BindingEngine` once.
- `session.renderSvgCompact(source, diagramId?, layout?)` takes the typed zero-JSON compact path.
- Reusing `RenderSession` eliminates per-call engine construction (~5 ms saved on every call).

---

## Common anti-patterns to avoid

1. **Recreating `Renderer` / `MermanEngine` / `RenderSession` per diagram.** Initialization pays
   module load, engine setup, and font catalog compilation (~5–10 ms). Always reuse one instance per
   process, worker, or browser realm.
2. **Using `svg.pipeline: "resvg-safe"` for browser display.** `resvg-safe` strips browser HTML
   labels and active elements for third-party vector engines; use `parity` or `compact` for browsers.
3. **Using `renderSvgSync` inside concurrent Node.js HTTP handlers.** Synchronous calls block the V8
   event loop; use async `renderSvg` or `renderBatch` for servers and reserve `*Sync` for build
   pipelines and static-site generators.
4. **Hand-encoding `optionsJson` strings for simple layout/profile switches.** Passing typed objects
   (`{ layout: { backend: "shoal" }, svg: { profile: "compact" } }`) triggers the direct typed N-API
   shortcut with zero JSON encode/parse overhead.
5. **Assuming `compact` preserves Mermaid v12 DOM selectors.** `compact` intentionally omits
   `<foreignObject>`, Base64 `data-points`, and v12 wrapper classes to shrink payloads by 81%–96%.
   If downstream code queries Mermaid v12 DOM classes, stay on `parity`.

---

## See also

- [Latest benchmark report (2026-12-05)](../performance/2026-12-05-dual-lane-and-node-comparison.md)
- [Capability and Cargo feature guide](../FEATURES.md)
- [Binding Options JSON v4 reference](../bindings/OPTIONS_JSON.md)
- [Native Compact SVG and DrawList v1](../rendering/DRAW_LIST.md)
- [SVG, Outlined SVG, PNG, JPEG, and PDF output](../rendering/RASTER_OUTPUT.md)
