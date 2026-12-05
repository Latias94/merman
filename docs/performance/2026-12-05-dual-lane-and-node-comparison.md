# Dual-lane architecture, same-host Node-to-Node sweep, direct `PaintScene` export, and slim WASM footprint — 2026-12-05

Same-host Apple M4 Pro (`arm64`) benchmark of `perf/dual-lane-refactor` (`f51e499ed5`) measuring all
four pillars of Merman's dual-lane performance refactor while keeping default `MermaidV12Parity`
compatibility intact:

1. **Same-runtime Node-to-Node comparison (`Node v26.11.0`):** Production `@mermanjs/node`
   (`native-sdk` N-API addon) across default `MermaidV12Parity` (Shoal), typed `compact` string
   (`renderSvgSync`), zero-decode `Buffer` (`renderSvgBufferSync`), and parse-once reuse
   (`prepare()`) against `pele@1.13.0` and `mermaid@13.0.0-alpha.3` (both `render` async and
   `renderSync`) on identical raw Mermaid inputs.
2. **Native Rust parity vs. compact, stage attribution, and heap memory:** 12 rotating fresh-process
   rounds comparing `MermaidV12Parity`, `NativeCompact`, and `DrawList`, plus 5-run `--stages`
   attribution and instrumented `memory` leak/allocation verification across all 8 Flowcharts and
   `family-sequence`.
3. **Direct `PaintScene -> usvg::Tree` export (`DirectPaint` vs. `SealedSvg`):** In-process release
   export medians for PNG, JPEG, PDF, and Outlined SVG bypassing `ResvgSafe` XML serialization and
   XML/CSS parsing.
4. **Browser progressive slim footprint (`--profile wasm-size` + `wasm-opt -Oz --strip-debug`):**
   Measured raw, `gzip -9`, and `brotli -q 11` sizes for `@mermanjs/web/slim` JS, `slim-flowchart`,
   `slim-sequence`, `web-render`, and `web-full`.

[Measurement receipt](2026-12-05-dual-lane-and-node-comparison.json) |
[Prior 2026-12-04 baseline](2026-12-04-parity-and-node-comparison.md) |
[Choosing modes and best practices](../integrations/CHOOSING_MODES.md)

## Environment and method

- **Host:** Apple M4 Pro (`arm64`), macOS `27.2.1` (`26B131`)
- **Toolchains:** Rust `1.100.0`, Node `v26.11.0`
- **Node-to-Node schedule:** 6 rotating fresh Node worker processes per product; each worker runs 2
  warmups and 12 timed calls per workload using each product's public Node API. All 7 products
  receive the **exact same raw Mermaid source string** (for Merman compact lanes, `site_config`
  sets `theme: "default"`, `look: "classic"`, `htmlLabels: false`, and `flowchart.htmlLabels: false`
  once at `createNodeEngine` construction; `merman-compact-shoal-prepared-buf` calls
  `engine.prepare(source)` once before the timed loop to isolate parse-once reuse). Cold start
  measures `import -> init -> first small-svg render`; worker peak RSS reads
  `process.resourceUsage().maxRSS`.
- **Native Rust schedule:** 12 rotating fresh-process rounds (2 warmups per process, `interactive`
  profile) on `--release --locked` `workloads`, plus 5-run `--stages` medians and `memory` heap
  verification.
- **Direct export schedule:** 9 timed rounds after 2 warmups per format (`Shoal`, white background,
  identical classic SVG-text diagram input) verifying `ExportTreeSource::DirectPaint` vs.
  `ExportTreeSource::SealedSvg` on every call.
- **WASM footprint schedule:** Exact `--profile wasm-size` builds on `wasm32-unknown-unknown`
  optimized with `wasm-opt -Oz --strip-debug --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext`.

## 1. Same-runtime Node-to-Node comparison (`Node v26.11.0`)

### Cold start (`init -> first SVG`) and worker peak RSS

| Node product | Init (ms) | First render (ms) | Total `init -> first` (ms) | Worker peak RSS (MiB) |
| --- | ---: | ---: | ---: | ---: |
| `@mermanjs/node` Shoal Parity (`renderSvgSync`) | `9.34` | `1.13` | `10.44` | `84.0` |
| `@mermanjs/node` Shoal Compact (`renderSvgSync`) | `9.18` | `0.99` | **`10.18`** | **`70.0`** |
| `@mermanjs/node` Shoal Compact (`renderSvgBufferSync`) | `9.23` | `1.02` | `10.30` | `72.2` |
| `@mermanjs/node` Shoal Compact (`eagerInit: true`) | `9.85` | **`0.60`** | `10.45` | **`64.5`** |
| `@mermanjs/node` Shoal Compact (`prepare()` + `Buffer`) | `9.21` | `1.02` | `10.24` | `73.0` |
| Pele `1.13.0` (JS) | `12.31` | `4.16` | `16.51` | `163.0` |
| Mermaid `13.0.0-alpha.3` (`render` async) | `17.47` | `15.18` | `32.60` | `153.6` |
| Mermaid `13.0.0-alpha.3` (`renderSync`) | `17.11` | `15.04` | `32.15` | `153.5` |

### Warm per-call medians (ms, 6 rotating workers x 12 calls)

| Workload | Merman Parity (Shoal) | Merman Compact String | Merman Compact `Buffer` | Merman `prepare()` `Buffer` | Pele `1.13.0` | Mermaid `v13` (`render`) | Mermaid `v13` (`renderSync`) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Two nodes (`small-svg`) | `0.064` | **`0.036`** | `0.038` | `0.031` | `0.148` | `0.225` | `0.237` |
| 12 nodes, 6 nested groups (`flowchart-nested-layout`) | `0.327` | **`0.246`** | `0.249` | `0.206` | `0.987` | `0.896` | `0.978` |
| 75 nodes with cycles (`scc-75`) | `1.041` | **`0.730`** | `0.731` | `0.556` | `1.915` | `1.607` | `1.598` |
| 100 nodes with cycles (`scc-100`) | `1.379` | `0.972` | **`0.968`** | `0.743` | `1.646` | `1.989` | `1.940` |
| Same 100-node graph, reverse edges (`scc-100-edges-reverse`) | `1.357` | **`0.962`** | `0.973` | `0.742` | `1.159` | `1.315` | `1.298` |
| 500-node chain (`chain-500`) | `2.143` | `1.349` | **`1.329`** | `0.975` | `1.807` | `3.404` | `3.452` |
| 500 nodes, fan-in (`fan-in-500`) | `2.761` | `1.472` | **`1.470`** | `1.115` | `2.422` | `4.604` | `4.677` |
| 500 nodes, fan-out (`fan-out-500`) | `2.901` | `1.587` | **`1.572`** | `1.227` | `2.036` | `4.216` | `4.341` |
| Sequence (`family-sequence`) | `0.047` | **`0.038`** | **`0.038`** | `0.031` | `0.052` | `0.091` | `0.088` |

*(Bold indicates the fastest one-shot full parse+layout+render lane; `prepare()` is shown separately
for parse-once reuse workloads.)*

- **9 of 9 one-shot sweep vs. `pele@1.13.0`:** Merman Compact is **`1.20x` to `4.11x` faster** on
  every workload (`small-svg` `4.11x`, `flowchart-nested-layout` `4.01x`, `scc-75` `2.62x`,
  `scc-100` `1.70x`, `chain-500` `1.36x`, `fan-in-500` `1.65x`, `fan-out-500` `1.30x`,
  `family-sequence` `1.37x`), with **`1.62x` faster cold start** (`10.18 ms` vs. `16.51 ms`) and
  **`57%` lower worker peak RSS** (`70.0 MiB` vs. `163.0 MiB`).
- **9 of 9 one-shot sweep vs. `mermaid@13.0.0-alpha.3` (async and `renderSync`):** Merman Compact is
  **`1.35x` to `6.58x` faster** across all 9 workloads (`chain-500` `2.60x`, `fan-in-500` `3.18x`,
  `fan-out-500` `2.76x`), with **`3.16x` faster cold start** (`10.18 ms` vs. `32.15 ms`) and
  **`54%` lower peak RSS** (`70.0 MiB` vs. `153.5 MiB`).
- **`prepare()` parse-once reuse:** Reusing the frozen parsed model pushes `chain-500` sub-ms
  (**`0.975 ms`**), `fan-in-500` to **`1.115 ms`**, `fan-out-500` to **`1.227 ms`**, and `scc-100`
  to **`0.743 ms`**.
- **Default `MermaidV12Parity` (Shoal) also accelerated:** Compared with the
  [2026-12-04 baseline](2026-12-04-parity-and-node-comparison.md), default Parity (zero breaking
  DOM changes) dropped `chain-500` from `2.731 -> 2.143 ms` (`-21.5%`), `fan-in-500` from
  `3.655 -> 2.761 ms` (`-24.5%`), and `fan-out-500` from `3.671 -> 2.901 ms` (`-21.0%`), beating
  Mermaid `v13` on **8 of 9 workloads** even while preserving full Mermaid v12 DOM parity.

### SVG payload sizes (UTF-8 bytes in Node)

| Workload | Merman Parity SVG | Merman Compact SVG | Reduction vs. Parity | Pele `1.13.0` | Mermaid `v13` |
| --- | ---: | ---: | ---: | ---: | ---: |
| `small-svg` | `30,069 B` | **`1,176 B`** | `-96.1%` | `1,518 B` | `1,932 B` |
| `flowchart-nested-layout` | `59,140 B` | **`7,394 B`** | `-87.5%` | `9,866 B` | `12,582 B` |
| `scc-75` | `239,093 B` | **`34,057 B`** | `-85.8%` | `53,004 B` | `68,939 B` |
| `scc-100` | `315,574 B` | **`50,336 B`** | `-84.0%` | `69,251 B` | `89,611 B` |
| `scc-100-edges-reverse` | `315,574 B` | **`50,336 B`** | `-84.0%` | `74,450 B` | `94,467 B` |
| `chain-500` | `712,128 B` | **`104,208 B`** | `-85.4%` | `227,506 B` | `276,858 B` |
| `fan-in-500` | `795,692 B` | **`144,171 B`** | `-81.9%` | `248,354 B` | `307,984 B` |
| `fan-out-500` | `802,664 B` | **`154,131 B`** | `-80.8%` | `248,373 B` | `308,326 B` |
| `family-sequence` | `22,350 B` | `3,167 B` | `-85.8%` | **`2,621 B`** | `3,537 B` |

Safe `<g>` majority-attribute hoisting and lossless `H`/`V` path shorthand shrink Merman Compact
SVG by **80.8%–96.1%** vs. Parity, making it **smaller than Pele `1.13.0` on all 8/8 Flowcharts**
(`-22.5%` to `-54.2%`) and **smaller than Mermaid `v13` on all 9/9 workloads** (`-10.5%` to
`-62.4%`).

## 2. Native Rust `MermaidV12Parity` vs. `NativeCompact` and `DrawList`

### End-to-end medians (12 rotating fresh-process rounds)

| Workload | Shoal Parity | Shoal `NativeCompact` | Shoal `DrawList` | Dagre Parity | Dagre `NativeCompact` |
| --- | ---: | ---: | ---: | ---: | ---: |
| `small-svg` | `0.077 ms` (`29,780 B`) | `0.051 ms` (`1,158 B`) | **`0.048 ms`** | `0.082 ms` | `0.052 ms` |
| `flowchart-nested-layout` | `0.363 ms` (`58,807 B`) | `0.313 ms` (`7,588 B`) | **`0.287 ms`** | `0.594 ms` | `0.506 ms` |
| `scc-75` | `0.985 ms` (`238,443 B`) | `0.700 ms` (`34,073 B`) | **`0.630 ms`** | `1.868 ms` | `1.483 ms` |
| `scc-100` | `1.298 ms` (`314,799 B`) | `0.957 ms` (`49,827 B`) | **`0.832 ms`** | `2.434 ms` | `1.968 ms` |
| `scc-100-edges-reverse` | `1.299 ms` (`314,799 B`) | `0.937 ms` (`49,827 B`) | **`0.859 ms`** | `1.742 ms` | `1.382 ms` |
| `chain-500` | `2.014 ms` (`710,345 B`) | **`1.214 ms`** (`104,180 B`) | `1.223 ms` | `2.989 ms` | `2.158 ms` |
| `fan-in-500` | `2.727 ms` (`793,909 B`) | `1.363 ms` (`144,153 B`) | **`1.352 ms`** | `3.433 ms` | `2.342 ms` |
| `fan-out-500` | `2.735 ms` (`800,881 B`) | **`1.450 ms`** (`154,113 B`) | `1.465 ms` | `3.347 ms` | `2.342 ms` |
| `family-sequence` | `0.062 ms` (`22,259 B`) | `0.055 ms` (`3,163 B`) | **`0.052 ms`** | — | — |

Compared with [2026-12-04](2026-12-04-parity-and-node-comparison.md), native Shoal `NativeCompact`
dropped `chain-500` from `2.133 -> 1.214 ms` (`-43.1%`), `fan-in-500` from `2.623 -> 1.363 ms`
(`-48.0%`), and `fan-out-500` from `2.673 -> 1.450 ms` (`-45.8%`), while `scc-100` and
`scc-100-edges-reverse` both dropped below `1 ms`.

### Stage attribution (Shoal Parity vs. `NativeCompact`, 5-run median, ms)

| Flowchart (Mode) | End-to-end | `preprocess` | `parse` | `layout_prepare` | `layout_solve` | `css_emit` | `svg_emit` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `small-svg` (Parity) | `0.0783` | `0.0026` | `0.0070` | `0.0160` | `0.0020` | `0.0186` | `0.0204` |
| `small-svg` (Compact) | `0.0537` | `0.0028` | `0.0070` | `0.0168` | `0.0023` | `0.0000` | `0.0135` |
| `flowchart-nested-layout` (Parity) | `0.3631` | `0.0050` | `0.0438` | `0.0524` | `0.1238` | `0.0206` | `0.0974` |
| `flowchart-nested-layout` (Compact) | `0.3086` | `0.0053` | `0.0419` | `0.0439` | `0.1295` | `0.0000` | `0.0630` |
| `scc-100` (Parity) | `1.2946` | `0.0132` | `0.1953` | `0.1137` | `0.2041` | `0.0223` | `0.6988` |
| `scc-100` (Compact) | `0.9568` | `0.0131` | `0.1921` | `0.0985` | `0.1925` | `0.0000` | `0.4030` |
| `chain-500` (Parity) | `2.0452` | `0.0214` | `0.3040` | `0.4352` | `0.0263` | `0.0215` | `1.0793` |
| `chain-500` (Compact) | `1.3766` | `0.0216` | `0.2920` | `0.3781` | `0.0255` | `0.0000` | `0.4756` |
| `fan-out-500` (Parity) | `2.7350` | `0.0218` | `0.2975` | `0.4305` | `0.1893` | `0.0241` | `1.6231` |
| `fan-out-500` (Compact) | `1.5900` | `0.0225` | `0.3141` | `0.3862` | `0.1828` | `0.0000` | `0.5015` |

- `chain-500` `layout_solve` dropped **`11.1x`** (`0.288 -> 0.026 ms`) via the strictly-admitted
  `O(V + E)` flat chain solver and contiguous `RouteArena`.
- Indexed parsing (`IndexedFlowchart` + `PlainLabelRef`) cut 500-node `parse` by **`38%–39%`**
  (`0.487 -> 0.298 ms`) and `layout_prepare` by **`37%`** (`0.617 -> 0.386 ms`).
- Direct compact emission cut `fan-out-500` `svg_emit` by **`4.46x`** vs. 2026-12-04 Parity
  (`2.238 -> 0.502 ms`).

### Instrumented heap memory (`memory` bench, Shoal)

Every workload returned **`live_delta_bytes == 0`** and **`after_release_delta_bytes == 0`** across
both Parity and Compact (zero retained leaks), while Compact lowered per-render heap allocations by
**15%–68%**:

| Flowchart | Parity peak live / total alloc | Compact peak live / total alloc | `live_delta_bytes` |
| --- | ---: | ---: | ---: |
| `small-svg` | `556.1 KiB` / `125.5 KiB` | `512.4 KiB` / **`39.7 KiB`** (`-68.4%`) | `0` |
| `flowchart-nested-layout` | `671.8 KiB` / `663.3 KiB` | `621.9 KiB` / **`490.9 KiB`** (`-26.0%`) | `0` |
| `scc-100` | `1,550.7 KiB` / `3,017.6 KiB` | `1,259.0 KiB` / **`2,356.7 KiB`** (`-21.9%`) | `0` |
| `chain-500` | `3,039.5 KiB` / `5,794.8 KiB` | `2,714.8 KiB` / **`4,862.6 KiB`** (`-16.1%`) | `0` |
| `fan-out-500` | `3,146.8 KiB` / `6,037.4 KiB` | `2,840.0 KiB` / **`5,140.0 KiB`** (`-14.9%`) | `0` |

## 3. Direct `PaintScene` export (`DirectPaint` vs. `SealedSvg`)

In-process release export medians (`Shoal`, 9 rounds after 2 warmups, identical classic SVG-text
input; `ExportTreeSource::DirectPaint` vs. `ExportTreeSource::SealedSvg` verified on every call):

| Flowchart | Format | Legacy `SealedSvg` (ms) | `DirectPaint` (ms) | Speedup | Saved |
| --- | --- | ---: | ---: | ---: | ---: |
| `small-svg` | PNG | `1.432` | **`0.890`** | `1.61x` | `-0.54 ms` |
| `small-svg` | JPEG | `1.443` | **`0.793`** | `1.82x` | `-0.65 ms` |
| `small-svg` | PDF | `1.406` | **`0.789`** | `1.78x` | `-0.62 ms` |
| `small-svg` | Outlined SVG | `1.077` | **`0.495`** | `2.18x` | `-0.58 ms` |
| `flowchart-nested-layout` | PNG | `11.207` | **`8.743`** | `1.28x` | `-2.46 ms` |
| `flowchart-nested-layout` | JPEG | `9.555` | **`7.321`** | `1.31x` | `-2.23 ms` |
| `flowchart-nested-layout` | PDF | `3.970` | **`1.657`** | `2.40x` | `-2.31 ms` |
| `flowchart-nested-layout` | Outlined SVG | `3.705` | **`1.512`** | `2.45x` | `-2.19 ms` |
| `scc-100` | PNG | `79.680` | **`69.121`** | `1.15x` | `-10.56 ms` |
| `scc-100` | JPEG | `74.923` | **`64.773`** | `1.16x` | `-10.15 ms` |
| `scc-100` | PDF | `14.717` | **`5.249`** | `2.80x` | `-9.47 ms` |
| `scc-100` | Outlined SVG | `14.773` | **`5.060`** | `2.92x` | `-9.71 ms` |
| `fan-out-500` | PNG | `89.788` | **`60.024`** | `1.50x` | `-29.76 ms` |
| `fan-out-500` | JPEG | `88.316` | **`59.279`** | `1.49x` | `-29.04 ms` |
| `fan-out-500` | PDF | `45.328` | **`17.286`** | `2.62x` | `-28.04 ms` |
| `fan-out-500` | Outlined SVG | `48.112` | **`19.248`** | `2.50x` | `-28.86 ms` |

Because `DirectPaint` bypasses `ResvgSafe` XML serialization, XML/CSS parsing, and selector
matching, vector-dominated exports (PDF and Outlined SVG) run **`1.78x–2.92x` faster**, and even
pixel-rasterization-bound 500-node PNG/JPEG exports save **`~29–30 ms` (`1.50x` faster)**.
Unsupported constructs automatically fall back to `SealedSvg` and report
`ExportTreeSource::SealedSvg`.

## 4. Browser progressive slim footprint (`--profile wasm-size` + `wasm-opt -Oz`)

| Artifact | Feature closure | Raw | `gzip -9` | `brotli -q 11` | Brotli vs. `web-full` |
| --- | --- | ---: | ---: | ---: | ---: |
| `@mermanjs/web/slim` JS (`slim.js`) | Progressive loader & classifier | `10.6 KiB` (`10,822 B`) | `3.17 KiB` (`3,251 B`) | **`2.79 KiB`** (`2,854 B`) | — |
| `slim-sequence.wasm` | `diagram-sequence,native-compact` | `4.31 MiB` (`4,524,102 B`) | `1.68 MiB` (`1,764,025 B`) | **`1.27 MiB`** (`1,332,271 B`) | **`-79.2%`** |
| `slim-flowchart.wasm` | `diagram-flowchart,native-compact,layout-shoal-flat` | `7.49 MiB` (`7,851,176 B`) | `2.96 MiB` (`3,106,087 B`) | **`2.21 MiB`** (`2,318,579 B`) | **`-63.8%`** |
| `web-render.wasm` | All 34 families, 4 layouts, math, DrawList | `18.81 MiB` (`19,720,958 B`) | `7.39 MiB` (`7,747,902 B`) | `5.41 MiB` (`5,668,849 B`) | `-11.5%` |
| `web-full.wasm` | Complete SDK (+ analysis, editor, ASCII) | `21.62 MiB` (`22,665,675 B`) | `8.40 MiB` (`8,803,584 B`) | `6.11 MiB` (`6,408,158 B`) | baseline |
