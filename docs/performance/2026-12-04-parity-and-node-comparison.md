# Mermaid v12 parity overhead, lean output profiles, and same-host Node-to-Node comparison — 2026-12-04

Same-host Apple M4 Pro study answering two fairness questions raised when comparing Merman against Pele `1.13.0` and Mermaid `13.0.0-alpha.3`:

1. **Same-runtime Node-to-Node latency, cold start, and memory:** Comparing published `@mermanjs/node 0.11.0`, current `@mermanjs/node` (Dagre, ELK, Shoal, and `drawListJsonSync`), `pele@1.13.0`, and `mermaid@13.0.0-alpha.3` inside the exact same Node `v26.11.0` runtime via the production `directSvg` addon fast path.
2. **Mermaid v12 parity cost vs. lean output:** Quantifying SVG payload size and stage-level timing across `MermaidV12Parity` (default `htmlLabels: true` and `htmlLabels: false`), `SvgOutputProfile::NativeCompact`, `DrawList v1`, Pele `1.13.0`, and Mermaid `v13`.

[Measurement receipt](2026-12-04-parity-and-node-comparison.json) | [Paired Shoal native report](2026-12-04-shoal.md)

## Environment and method

- **Host:** Apple M4 Pro (`arm64`), macOS `27.2.1` (`26B131`)
- **Toolchains:** Rust `1.100.0`, Node `v26.11.0`
- **Node-to-Node schedule:** 8 rotating fresh Node worker processes per product; each worker runs 2 warmups and 12 timed calls per scenario using each renderer's public Node API (`MermanEngine.renderSvgSync` through the installed `.node` `directSvg` fast path, `MermanEngine.drawListJsonSync`, `pele.render`, and `mermaid.render`). Cold start measures `import -> engine init -> first small-svg render`; peak RSS uses `process.resourceUsage().maxRSS`.
- **Native Rust parity vs. compact schedule:** 12 rotating fresh-process rounds (2 warmups per process, `interactive` profile) using the `--release --locked` `workloads` executable (`layout-shoal,native-compact,outlined-svg,native-fonts,system-fonts,benchmark-stages`), plus 5-run stage attribution medians (`--stages`).

## Same-runtime Node-to-Node comparison (`Node v26.11.0`)

### Cold start (`init -> first SVG`) and worker peak RSS

| Node product | Init (ms) | First SVG (ms) | Total `init -> first SVG` (ms) | Worker peak RSS (MiB) |
| --- | ---: | ---: | ---: | ---: |
| `@mermanjs/node 0.11.0` (ELK default) | `9.59` | `1.44` | `11.03` | `89.4` |
| Current `@mermanjs/node` (Dagre) | `9.90` | `1.09` | `11.01` | `88.8` |
| Current `@mermanjs/node` (ELK) | `9.36` | `1.09` | **`10.47`** | **`87.7`** |
| Current `@mermanjs/node` (Shoal) | `9.61` | `1.14` | `10.91` | `88.9` |
| Current `@mermanjs/node` (Shoal `drawListJsonSync`) | `9.58` | `1.41` | `10.93` | `96.0` |
| Pele `1.13.0` (JS) | `12.86` | `4.43` | `17.20` | `163.5` |
| Mermaid `13.0.0-alpha.3` (JS) | `19.63` | `16.95` | `36.84` | `171.7` |

### Warm per-call medians (ms, 8 rotating workers x 12 calls)

| Workload | `0.11.0` Node (ELK) | Current Dagre | Current ELK | Current Shoal | Pele `1.13.0` | Mermaid `v13` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Two nodes (`small-svg`) | `0.095` | **`0.077`** | `0.084` | `0.081` | `0.145` | `0.226` |
| 12 nodes, 6 nested groups (`flowchart-nested-layout`) | `0.676` | `0.625` | `0.513` | **`0.365`** | `1.026` | `1.005` |
| 75 nodes with cycles (`scc-75`) | `11.197` | `1.935` | `3.190` | **`1.127`** | `1.689` | `1.857` |
| 100 nodes with cycles (`scc-100`) | Budget limit | `2.546` | `4.323` | **`1.451`** | `1.642` | `2.074` |
| Same 100-node graph, reverse edges (`scc-100-edges-reverse`) | `6.004` | `1.788` | `2.595` | `1.481` | **`1.213`** | `1.366` |
| 500-node chain (`chain-500`) | `6.499` | `3.594` | `3.809` | `3.008` | **`2.401`** | `3.941` |
| 500 nodes, fan-in (`fan-in-500`) | Budget limit | `3.829` | `7.185` | `3.847` | **`2.083`** | `4.488` |
| 500 nodes, fan-out (`fan-out-500`) | Budget limit | `3.812` | `7.175` | `3.832` | **`1.873`** | `4.172` |
| Sequence (`family-sequence`) | `0.049` | `0.048` | **`0.047`** | `0.048` | `0.054` | `0.096` |

- **Against `0.11.0` inside Node:** Current Shoal cuts `scc-75` from `11.197 ms` to **`1.127 ms`** (`9.9x` faster), cuts `chain-500` from `6.499 ms` to **`3.008 ms`** (`2.16x` faster), and completes `scc-100`, `fan-in-500`, and `fan-out-500` cleanly inside the unchanged default layout budget.
- **Against Mermaid `v13` inside Node:** Current `@mermanjs/node` Shoal is faster on **8 of 9 workloads**, with `3.4x` faster cold start (`10.91 ms` vs. `36.84 ms`) and `48%` lower worker peak RSS (`88.9 MiB` vs. `171.7 MiB`).
- **Against Pele `1.13.0` inside Node:** Current `@mermanjs/node` Shoal is faster on **5 of 9 workloads** (`small-svg`, `flowchart-nested-layout`, `scc-75`, `scc-100`, `family-sequence`), with `37%` faster cold start (`10.91 ms` vs. `17.20 ms`) and `46%` lower peak RSS (`88.9 MiB` vs. `163.5 MiB`). Pele leads on 500-node Flowcharts in warm Node, where its rewritten SVG omits Mermaid v12 DOM parity (`248 KB` vs. Merman's `820 KB`) and avoids crossing the N-API UTF-8/UTF-16 string boundary.
- **Node non-SVG wire envelope note:** In this revision, `renderSvg` / `renderSvgSync` use the direct N-API string fast path (`3.008 ms` on `chain-500`), whereas `drawListJsonSync` (and other JSON-envelope operations such as `svgPlanJsonSync` and metadata-bearing calls) currently run JS-side bounded JSON scanning in `decodeWireResponse` (`7.162 ms` on `chain-500`, `8.304 ms` on `fan-out-500` vs. `2.250-2.862 ms` in native Rust). Adding a direct typed transport fast path for DrawList JSON is tracked as follow-up work.

## Mermaid v12 parity overhead vs. `NativeCompact` and `DrawList`

Both Pele `1.13.0` and Mermaid `13.0.0-alpha.3` emit rewritten, lean SVGs with **zero `<foreignObject>` wrappers and zero Base64 `data-points` edge payloads** across all 8 Flowcharts. Merman's default `MermaidV12Parity` profile preserves Mermaid v12 DOM structure, `<foreignObject>` HTML labels, Base64 `data-points`, and full theme stylesheets, producing **3.2x to 21.3x larger SVG payloads** than Pele. Opting into `SvgOutputProfile::NativeCompact` removes that v12 DOM overhead and reduces SVG size by **63%-96%**, matching Pele and producing **smaller SVGs than Mermaid `v13` on 6 of 8 Flowcharts**.

### SVG output size and native Rust Shoal latency (12 rotating rounds)

| Flowchart | Merman Parity SVG (`htmlLabels: true`) | Merman Parity SVG (`htmlLabels: false`) | Merman `NativeCompact` SVG (Shoal) | Merman `DrawList` (Shoal, no XML) | Pele `1.13.0` SVG bytes | Mermaid `v13` SVG bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `small-svg` | `0.111 ms` / `32,381 B` | `0.111 ms` / `32,217 B` | **`0.089 ms`** / **`1,367 B`** (`-95.8%`) | **`0.081 ms`** (`5` items) | `1,518 B` | `1,932 B` |
| `flowchart-nested-layout` | `0.433 ms` / `66,466 B` | `0.434 ms` / `65,266 B` | `0.448 ms` / **`12,970 B`** (`-80.5%`) | **`0.381 ms`** (`57` items) | `9,866 B` | `12,582 B` |
| `scc-75` | `1.161 ms` / `242,343 B` | `1.160 ms` / `228,628 B` | `1.254 ms` / **`64,173 B`** (`-73.5%`) | **`0.828 ms`** (`295` items) | `53,004 B` | `68,939 B` |
| `scc-100` | `1.471 ms` / `320,224 B` | `1.464 ms` / `301,839 B` | `1.628 ms` / **`91,030 B`** (`-71.6%`) | **`1.064 ms`** (`395` items) | `69,251 B` | `89,611 B` |
| `scc-100-edges-reverse` | `1.545 ms` / `331,074 B` | `1.511 ms` / `312,689 B` | `1.569 ms` / **`93,788 B`** (`-71.7%`) | **`1.047 ms`** (`395` items) | `74,450 B` | `94,467 B` |
| `chain-500` | `2.809 ms` / `726,392 B` | `2.801 ms` / `667,946 B` | `3.666 ms` / **`246,815 B`** (`-66.0%`) | **`2.250 ms`** (`1,499` items) | `227,506 B` | `276,858 B` |
| `fan-in-500` | `3.731 ms` / `811,739 B` | `3.742 ms` / `752,627 B` | `4.219 ms` / **`292,827 B`** (`-63.9%`) | **`2.802 ms`** (`1,499` items) | `248,354 B` | `307,984 B` |
| `fan-out-500` | `3.825 ms` / `820,494 B` | `3.783 ms` / `761,382 B` | `4.268 ms` / **`303,288 B`** (`-63.0%`) | **`2.862 ms`** (`1,499` items) | `248,373 B` | `308,326 B` |

- On `small-svg`, Dagre `NativeCompact` drops further to **`0.079 ms`** (`1,375 B`), and Shoal `NativeCompact` drops to **`0.089 ms`** (`1,367 B`, smaller than both Pele and Mermaid v13).
- On 500-node Flowcharts, `NativeCompact` shrinks output by `63%-66%` but currently takes `0.4-0.9 ms` longer than streaming `MermaidV12Parity` SVG because it materializes an owned `PaintScene` IR before walking it to emit XML. Stopping at `DrawList` (no XML serialization) drops `chain-500` to **`2.250 ms`** and `fan-out-500` to **`2.862 ms`**.

### Stage attribution: config parsing vs. SVG emission (Shoal `MermaidV12Parity`, 5-run median)

| Flowchart | End-to-end | `preprocess` (frontmatter / directives / config) | `theme_prepare` | `parse` | `layout_prepare` | `layout_solve` | `css_emit` | `svg_emit` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `small-svg` | `0.096 ms` | `0.0025 ms` (`2.6%`) | `0.0022 ms` | `0.005 ms` | `0.024 ms` | `0.009 ms` | `0.020 ms` | `0.021 ms` (`21.8%`) |
| `flowchart-nested-layout` | `0.406 ms` | `0.0040 ms` (`1.0%`) | `0.0028 ms` | `0.048 ms` | `0.067 ms` | `0.135 ms` | `0.022 ms` | `0.113 ms` (`27.9%`) |
| `scc-100` | `1.500 ms` | `0.0075 ms` (`0.5%`) | `0.0030 ms` | `0.213 ms` | `0.164 ms` | `0.225 ms` | `0.026 ms` | `0.791 ms` (`52.7%`) |
| `chain-500` | `2.939 ms` | `0.0116 ms` (`0.4%`) | `0.0029 ms` | `0.480 ms` | `0.605 ms` | `0.288 ms` | `0.029 ms` | `1.208 ms` (`41.1%`) |
| `fan-out-500` | `3.905 ms` | `0.0127 ms` (`0.3%`) | `0.0036 ms` | `0.487 ms` | `0.617 ms` | `0.329 ms` | `0.031 ms` | `2.238 ms` (`57.3%`) |

Because Merman already shares unmodified configuration sections via `SiteAppearance` and `Arc`, Mermaid frontmatter/directive/config preprocessing takes only **`2.5-12.7 us` (`0.3%-2.6%` of total render time)**. Adding a flag to disable Mermaid config parsing would therefore yield negligible speedups while fragmenting compatibility semantics; the dominant parity cost on large graphs is **`svg_emit` (`41%-57%`)** — route painting plus emitting `726-820 KB` of Mermaid v12 DOM.
