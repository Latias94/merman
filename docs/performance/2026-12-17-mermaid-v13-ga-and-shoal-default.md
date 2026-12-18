# Mermaid 13.0 GA alignment and Shoal-by-default benchmark — 2026-12-17

Same-host Windows 11 `x86_64` benchmark evaluating Merman's unreleased **`0.13.0`** branch
(`feat/v0.13-mermaid-v13`, commit `6f48295898`) against **`mermaid@13.0.0`** GA
(`4a8460282dc6802e8c818d04d4be116b79d7d48a`), **`@mermaid-js/mermaid-max@13.0.0`**,
**`pele@1.13.0`**, and the published **`@mermanjs/node@0.12.5`** baseline across four lanes:

1. **Lane 1 — Node `mermaid-v13-compare` (official upstream 5-fixture suite):** Locked
   `@mermanjs/node@0.12.5` (defaulting to **ELK** + `MermaidV12Parity` SVG) vs. `mermaid@13.0.0`
   (`render` async and `renderSync`), `@mermaid-js/mermaid-max@13.0.0`, and `pele@1.13.0` inside
   Node `v26.13.0`.
2. **Lane 2 — Node `quick` suite:** Same Node runtime and locked `@mermanjs/node@0.12.5` baseline
   vs. `mermaid@13.0.0` (`render` and `renderSync`) and `pele@1.13.0` across single-diagram and
   8-request batch workloads.
3. **Lane 3 — Native Rust `0.13.0` (`6f48295898`):** Live release `workloads` runner on the exact
   same frozen plan inputs, comparing default `0.13.0` **Shoal** Parity SVG, **Shoal**
   `NativeCompact` SVG, **Shoal** `DrawList v1`, explicit **Dagre** Parity SVG, and explicit
   **ELK** Parity SVG.
4. **Lane 4 — CLI `maxEdges` DoS boundary (`K_{70,70}` / `K_{71,71}`):** Fresh-process release
   `merman-cli render` checks on complete bipartite graphs with `4,900` and `5,041` edges across
   `Interactive` (`Mermaid13`), `Constrained`, and `--compat mermaid12`.

[Measurement receipt](2026-12-17-mermaid-v13-ga-and-shoal-default.json) |
[ADR-0107](../adr/0107-mermaid-13-alignment-and-shoal-default.md) |
[0.12.x to 0.13.0 upgrade guide](../release/V012X_TO_V0130_UPGRADE_GUIDE.md) |
[Prior 2026-12-05 Apple M4 Pro report](2026-12-05-dual-lane-and-node-comparison.md)

## Environment and method

- **Host:** 13th Gen Intel Core i9-13900KF (`24` cores / `32` logical processors, `x86_64`),
  Windows 11 (`10.0.26300`)
- **Toolchains:** Rust `1.100.0 (0ef1bc386 2026-11-09)`, Node `v26.13.0`, Python `3.13.11`
- **Lane 1 & 2 (Node `bench.py node`):** 2 balanced fresh-worker process rounds per product and
  scenario (round 2 reverses product order); 15 warm batches per completed worker. Requests run in
  document order from the frozen plans (`plan-v13` SHA-256 `cf476254…4080`, `plan-quick` SHA-256
  `e7ec405b…93e0`). Peak RSS is taken from the worker process (`max` across the 2 rounds).
  - **Scope note (update for live `0.13.0` addon, commit `cdf655f89c`):** Section 5 below adds a
    fresh same-host `Node v26.13.0` matrix using the locally compiled and assembled `0.13.0`
    `@mermanjs/node` N-API addon (`native-sdk` profile, built after `@napi-rs/cli` was installed)
    alongside locked `@mermanjs/node@0.12.5`, `mermaid@13.0.0` (`render` / `renderSync`),
    `@mermaid-js/mermaid-max@13.0.0`, and `pele@1.13.0`. Sections 1–4 below retain the earlier
    `6f48295898` baseline run for reproducibility.
  - **Lane 2 drawing-check note:** Raw warm-batch medians are complete for both rounds, while the
    automated paired drawing-ratio summary reports `0/2 unavailable (drawing not-checked)` because
    headless Chromium / `puppeteer` was not installed to inspect declared drawing facts.
- **Lane 3 (Native Rust `workloads`, `6f48295898`):** Single quiet pass built with
  `--locked --release` and features `layout-shoal,layout-mermaid-legacy,native-compact`. 7 fresh
  processes per `(plan, lane, scenario)` with 1 untimed warmup per process, plus a separate
  `verify_only` + `verify_layout` pass recording exact UTF-8 SVG byte sizes, `DrawList` item
  counts, and layout capability evidence.
  - `default-svg` omits `site` so `0.13.0` defaults apply (`layout-shoal` for Flowchart and Class,
    native renderer for Sequence, `MermaidV12Parity` SVG).
  - `compact-svg` and `draw-list` pass
    `{"theme":"default","look":"classic","htmlLabels":false,"flowchart":{"htmlLabels":false}}` and
    omit `layout` so `0.13.0` defaults apply without forcing `shoal` onto non-graph families such as
    Sequence (under `Mermaid13`, explicit `layout: "shoal"` on Sequence fails closed).
  - `dagre-svg` and `elk-svg` set `{"layout":"dagre"}` / `{"layout":"elk"}` and cover the
    graph-backed scenarios only.
- **Lane 4 (CLI `maxEdges`):** Release `merman-cli` (`6f48295898`,
  `all-diagrams,svg,layout-shoal,layout-dagre,layout-elk,layout-cytoscape`), fresh-process wall
  clock measured from parent Python via `time.perf_counter()` including process startup and disk
  output.

## 1. Lane 1 — Node `mermaid-v13-compare` (`Node v26.13.0`, locked `0.12.5`)

### Warm batch medians (ms, median of 2 balanced rounds × 15 warm batches)

| Scenario | `@mermanjs/node 0.12.5` (ELK Parity) | `mermaid 13.0.0` (`render`) | `mermaid 13.0.0` (`renderSync`) | `mermaid-max 13.0.0` | `pele 1.13.0` |
| --- | ---: | ---: | ---: | ---: | ---: |
| `compare-flowchart-7` | `0.596` | `0.621` | `0.502` | `0.618` | `0.254` |
| `compare-flowchart-50` | `1.584` | `1.221` | `1.167` | `0.882` | `0.502` |
| `compare-flowchart-500` | `10.985` | `6.631` | `5.196` | `6.319` | `3.127` |
| `compare-sequence` | `0.155` | `0.265` | `0.242` | `0.371` | `0.057` |
| `compare-class` | `0.386` | `0.392` | `0.287` | `0.459` | `0.119` |

Paired round-ratio summary (`right / merman`, min / median / max across 2/2 complete pairs):
- `mermaid-v13 / merman`: `flowchart-7` `1.056`, `flowchart-50` `0.769`, `flowchart-500` `0.604`,
  `sequence` `1.757`, `class` `1.018`.
- `mermaid-v13-sync / merman`: `flowchart-7` `0.860`, `flowchart-50` `0.735`, `flowchart-500`
  `0.467`, `sequence` `1.516`, `class` `0.804`.
- `mermaid-v13-max / merman`: `flowchart-7` `1.042`, `flowchart-50` `0.557`, `flowchart-500`
  `0.577`, `sequence` `2.521`, `class` `1.289`.
- `pele / merman`: `flowchart-7` `0.428`, `flowchart-50` `0.317`, `flowchart-500` `0.286`,
  `sequence` `0.401`, `class` `0.335`.

### Startup, peak RSS, and SVG payload bytes (Lane 1)

| Product | Init median across scenarios (ms) | Peak RSS on `flowchart-500` (MiB) | `flowchart-7` SVG (B) | `flowchart-50` SVG (B) | `flowchart-500` SVG (B) | `sequence` SVG (B) | `class` SVG (B) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `@mermanjs/node 0.12.5` (ELK Parity) | `19.4–31.8` | **`88.7`** | `42,590` | `93,152` | `646,086` | `25,265` | `28,691` |
| `mermaid 13.0.0` (`render`) | `94.0–115.1` | `168.1` | `5,998` | `30,357` | `303,017` | `5,730` | `5,324` |
| `mermaid 13.0.0` (`renderSync`) | `123.2–443.7` | `161.4` | `5,998` | `30,357` | `303,017` | `5,730` | `5,324` |
| `mermaid-max 13.0.0` | `67.8–74.1` | `196.3` | `5,998` | `30,357` | `303,017` | `5,730` | `5,324` |
| `pele 1.13.0` | `16.1–16.5` | `176.7` | `4,574` | `24,478` | `246,419` | `3,925` | `3,928` |

Even on the older `0.12.5` ELK + Parity baseline, `@mermanjs/node` starts **`3.0x–4.8x` faster**
than `mermaid@13.0.0` (`render`) and uses **`47.2%` less peak RSS** on `compare-flowchart-500`
(`88.7 MiB` vs. `168.1 MiB`; `-54.8%` vs. `mermaid-max` `196.3 MiB`; `-49.8%` vs. `pele`
`176.7 MiB`). On warm Flowchart throughput, `0.12.5` lagged Mermaid `v13` and `pele` because it
ran **ELK** and emitted full `MermaidV12Parity` SVG (`646,086 B` vs. `303,017 B` / `246,419 B`).

## 2. Lane 2 — Node `quick` suite (`Node v26.13.0`, locked `0.12.5`)

Raw warm-batch medians across 2 balanced rounds × 15 warm batches (paired drawing checks not
evaluated; see Environment and method):

| Scenario (requests/batch) | `@mermanjs/node 0.12.5` (ELK Parity) | `mermaid 13.0.0` (`render`) | `mermaid 13.0.0` (`renderSync`) | `pele 1.13.0` |
| --- | ---: | ---: | ---: | ---: |
| `small-svg` (`1`) | `0.168 ms` (`32,082 B`) | `0.153 ms` (`1,929 B`) | `0.142 ms` (`1,929 B`) | `0.073 ms` (`1,518 B`) |
| `repeat-flow` (`8`) | `1.631 ms` (`261,160 B`) | `1.328 ms` (`15,416 B`) | `0.922 ms` (`15,416 B`) | `0.576 ms` (`11,824 B`) |
| `repeat-sequence` (`8`) | `0.519 ms` (`185,552 B`) | `0.751 ms` (`24,976 B`) | `0.481 ms` (`24,976 B`) | `0.193 ms` (`18,672 B`) |
| `mixed-families` (`8`) | `1.281 ms` (`226,464 B`) | `1.083 ms` (`20,204 B`) | `1.059 ms` (`20,204 B`) | `0.532 ms` (`15,248 B`) |
| `retained-configs` (`8`) | `1.395 ms` (`229,496 B`) | `1.087 ms` (`20,228 B`) | `1.085 ms` (`20,228 B`) | `0.560 ms` (`15,276 B`) |

`@mermanjs/node 0.12.5` init medians on `quick` were `13.0–14.6 ms` (vs. `68.4–81.8 ms` for
`mermaid@13.0.0`, `94.0–121.8 ms` for `mermaid-v13-sync`, and `16.6–17.0 ms` for `pele`), with peak
RSS `69.2–75.0 MiB` (vs. `86.9–94.5 MiB` for `mermaid@13.0.0` and `65.1–73.3 MiB` for `pele`).

## 3. Lane 3 — Native Rust `0.13.0` (`6f48295898`)

### Latency medians (ms, 7 fresh processes × 1 warmup)

| Plan | Scenario | `0.13` Default (Shoal Parity) | `0.13` Shoal `NativeCompact` | `0.13` Shoal `DrawList` | Dagre Parity | ELK Parity | ELK / Shoal | ELK / Compact |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `v13` | `compare-flowchart-7` | `0.427` | `0.292` | **`0.287`** | `0.403` | `0.465` | `1.09x` | `1.59x` |
| `v13` | `compare-flowchart-50` | `0.936` | **`0.668`** | `0.809` | `1.131` | `1.123` | `1.20x` | `1.68x` |
| `v13` | `compare-flowchart-500` | `7.286` | `5.455` | **`5.423`** | `8.455` | `8.155` | `1.12x` | `1.49x` |
| `v13` | `compare-sequence` | `0.139` | `0.149` | **`0.128`** | — | — | — | — |
| `v13` | `compare-class` | **`0.337`** | `0.435` | `0.410` | `0.347` | `0.380` | `1.13x` | `0.87x` |
| `quick` | `small-svg` (`1`) | `0.194` | `0.134` | **`0.123`** | `0.209` | `0.251` | `1.29x` | `1.87x` |
| `quick` | `repeat-flow` (`8`) | `1.105` | `0.584` | **`0.548`** | `1.083` | `1.439` | `1.30x` | `2.46x` |
| `quick` | `repeat-sequence` (`8`) | `0.495` | `0.441` | **`0.405`** | — | — | — | — |
| `quick` | `mixed-families` (`8`) | `1.074` | `0.787` | **`0.729`** | — | — | — | — |
| `quick` | `retained-configs` (`8`) | `1.176` | `0.790` | **`0.746`** | — | — | — | — |

### UTF-8 SVG payload sizes and `DrawList` items (Lane 3)

| Plan | Scenario | `0.13` Parity (B) | `0.13` Compact (B) | Compact vs. Parity | Compact vs. `mermaid 13` | Compact vs. `pele 1.13` | `DrawList` items | Default layout capability |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `v13` | `compare-flowchart-7` | `44,253` | **`3,381`** | `-92.4%` | `-43.6%` | `-26.1%` | `25` | `layout-shoal` |
| `v13` | `compare-flowchart-50` | `115,097` | **`14,436`** | `-87.5%` | `-52.4%` | `-41.0%` | `149` | `layout-shoal` |
| `v13` | `compare-flowchart-500` | `895,925` | **`144,663`** | `-83.9%` | `-52.3%` | `-41.3%` | `1,499` | `layout-shoal` |
| `v13` | `compare-sequence` | `25,265` | `4,952` | `-80.4%` | `-13.6%` | `+26.2%` | `25` | native (no graph backend) |
| `v13` | `compare-class` | `25,231` | `10,809` | `-57.2%` | `+103.0%` | `+175.2%` | `30` | `layout-shoal` |
| `quick` | `small-svg` (`1`) | `32,381` | **`1,200`** | `-96.3%` | `-37.8%` | `-20.9%` | `5` | `layout-shoal` |
| `quick` | `repeat-flow` (`8`) | `263,536` | **`9,592`** | `-96.4%` | `-37.8%` | `-18.9%` | `40` | `layout-shoal` |
| `quick` | `repeat-sequence` (`8`) | `185,552` | `21,808` | `-88.2%` | `-12.7%` | `+16.8%` | `96` | native (no graph backend) |
| `quick` | `mixed-families` (`8`) | `227,652` | `15,724` | `-93.1%` | `-22.2%` | `+3.1%` | `68` | `layout-shoal` + native |
| `quick` | `retained-configs` (`8`) | `230,684` | `15,772` | `-93.2%` | `-22.0%` | `+3.2%` | `68` | `layout-shoal` + native |

*(Note: `compare-class` Compact in `6f48295898` emitted RoughJS collinear double-stroked cubic
Beziers for straight box borders and divider lines (`5,509 B` out of `10,403 B` and `0.388 ms` with
`htmlLabels: false`). In `cdf655f89c`, `NativeCompact` emits crisp straight rectangle/divider paths
directly without changing `MermaidV12Parity`, cutting `compare-class` Compact from `10,403 B` to
`5,387 B` (`-48.2%`, `0.183 ms` with default `htmlLabels`) / `5,335 B` (`-48.7%`, `0.313 ms` with
`htmlLabels: false`, stage runner `n=100`, `svg_emit` `0.180 -> 0.109 ms`, `-39.4%`). In the live
Node `plan-v13` run below, `compare-class` Compact dropped from `10,809 B` to `5,611 B`
(`-48.1%`).)*

### Key takeaways from Lane 3

- **Shoal beats ELK on 6 of 6 graph-backed scenarios even with default `MermaidV12Parity` SVG:**
  `1.09x–1.30x` faster than ELK (`compare-flowchart-500`: `7.286 ms` vs. `8.155 ms`;
  `compare-flowchart-50`: `0.936 ms` vs. `1.123 ms`; `repeat-flow`: `1.105 ms` vs. `1.439 ms`) and
  `1.03x–1.21x` faster than Dagre on medium/large graphs (`compare-flowchart-500`: `7.286 ms` vs.
  `8.455 ms`), while removing EPL-2.0 crates from default Rust builds.
- **`NativeCompact` cuts SVG size by `57.2%–96.4%` vs. Parity and beats ELK by `1.49x–2.46x` on
  Flowcharts:** Across all 5 Flowchart workloads, `NativeCompact` produces **`37.8%–52.4%` smaller
  SVGs than `mermaid@13.0.0`** and **`18.9%–41.3%` smaller SVGs than `pele@1.13.0`**. On
  `compare-flowchart-500`, `NativeCompact` runs in `5.455 ms` (`1.49x` faster than ELK Parity,
  `1.55x` faster than Dagre Parity) and `DrawList` runs in `5.423 ms`.
- **Follow-up once `@mermanjs/node 0.13.0` is built:** Re-run Lanes 1 and 2 with a compiled
  `0.13.0` N-API addon (default Shoal Parity + `compact` `Buffer` + `prepare()`) and Chromium
  drawing checks to publish paired same-runtime Node ratios for `0.13.0`.

## 4. Lane 4 — CLI `maxEdges` DoS boundary (`K_{70,70}` / `K_{71,71}`)

| Case | Input edges | Flags | Exit code | Wall time (ms) | Output SVG (B) | Outcome |
| --- | ---: | --- | ---: | ---: | ---: | --- |
| `k70_interactive` | `4,900` | *(default: `mermaid13`, `interactive`)* | `0` | `74.3` | `4,977,357` | Rendered cleanly inside the `5,000`-edge `Interactive` budget |
| `k70_constrained` | `4,900` | `--resource-profile constrained` | `1` | `25.0` | `0` | Failed closed at parse (`maxEdges` budget `500`) |
| `k70_mermaid12` | `4,900` | `--compat mermaid12` | `1` | `25.7` | `0` | Failed closed at parse (`maxEdges` budget `500`) |
| `k71_interactive` | `5,041` | *(default: `mermaid13`, `interactive`)* | `1` | `25.5` | `0` | Failed closed at parse (`maxEdges` budget `5,000`) |

All three over-budget invocations terminate fail-closed in `~25 ms` (including process startup) with
zero output bytes written, while `K_{70,70}` (`4,900` edges) finishes end-to-end in `74.3 ms`.

## 5. Live `@mermanjs/node 0.13.0` N-API addon (`cdf655f89c`, `Node v26.13.0`)

Locally compiled (`platforms/node/scripts/build-candidate.mjs --candidate napi`, `native-sdk`
profile) and assembled (`assemble-packages.mjs --target win32-x64-msvc`) from `cdf655f89c`, run
through `tools/bench/bench.py node --process-rounds 2 --samples 15` on the exact same frozen
`plan-v13` and `plan-quick` plans. All `80/80` `(scenario, product)` cells passed with `status = ok`
and matching topology counts (after fixing inherited group `marker-*` and identified class-node
counting in `tools/bench/merman_bench/topology.py`).

*(Method note: `merman-013-compact` and `merman-013-compact-buf` pass
`{"svg":{"profile":"compact"},"site_config":{"theme":"default","look":"classic","htmlLabels":false,"flowchart":{"htmlLabels":false}}}`
via `bench.py`'s `--variant` option, which supplies `options_json` per call rather than at engine
construction and therefore adds `~0.1 ms` of per-call `site_config` overlay recompilation on tiny
diagrams. `merman-013-parity` uses `{}` and `merman-013-parity-id` uses the direct `diagramId`
shortcut with no Options JSON.)*

### `plan-v13` warm medians (ms, median across 2 rounds × 15 warm batches)

| Scenario | `0.13` Parity | `0.13` Parity (direct ID) | `0.13` Compact (buf) | `0.12.5` locked | `mermaid 13` (`render`) | `mermaid 13` (`renderSync`) | `mermaid-max 13` | `pele 1.13` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `compare-flowchart-7` | `0.309` | **`0.294`** | `0.328` | `0.340` | `0.355` | `0.505` | `0.607` | `0.571` |
| `compare-flowchart-50` | `0.654` | `0.638` | **`0.590`** | `0.737` | `0.636` | `0.675` | `0.990` | `0.599` |
| `compare-flowchart-500` | `5.480` | `5.473` | `3.961` | `5.912` | `5.679` | **`3.753`** | `7.133` | `5.490` |
| `compare-sequence` | `0.111` | **`0.092`** | `0.208` | `0.107` | `0.284` | `0.167` | `0.417` | `0.152` |
| `compare-class` | **`0.257`** | `0.465` | `0.359` | `0.270` | `0.472` | `0.270` | `0.515` | `0.133` |

- **SVG payload bytes (`plan-v13`, `0.13` Compact vs. peers):** `flowchart-7` **`3,381 B`**
  (`-43.6%` vs. `mermaid 13` `5,998 B`, `-26.1%` vs. `pele` `4,574 B`), `flowchart-50`
  **`14,436 B`** (`-52.4%` vs. `30,357 B`, `-41.0%` vs. `24,478 B`), `flowchart-500`
  **`144,663 B`** (`-52.3%` vs. `303,017 B`, `-41.3%` vs. `246,419 B`), `sequence` **`4,952 B`**
  (`-13.6%` vs. `5,730 B`), `class` **`5,611 B`** (down `-48.1%` from `10,809 B`, vs. `5,324 B` in
  `mermaid 13`).
- **Startup & peak RSS (`plan-v13`):** `0.13` Parity initializes in **`12.4–13.6 ms`** (`4.5x–9.2x`
  faster than `mermaid 13` `57.9–113.5 ms`, `7.4x–10.8x` faster than `mermaid-v13-sync`
  `100.7–146.8 ms`, `1.4x–1.8x` faster than `pele` `17.4–23.4 ms`). On `compare-flowchart-500`,
  peak worker RSS is **`73.1 MiB`** (`0.13` Compact string) / **`78.3 MiB`** (`0.13` Compact buf) /
  **`89.7 MiB`** (`0.13` Parity) versus `159.1 MiB` (`mermaid 13`, `-54.1%`), `184.9 MiB`
  (`mermaid-v13-sync`, `-60.5%`), `196.2 MiB` (`mermaid-max 13`, `-62.7%`), and `170.2 MiB`
  (`pele`, `-57.1%`).

### `plan-quick` warm medians (ms, median across 2 rounds × 15 warm batches; raw, drawing checks not enabled)

| Scenario (req/batch) | `0.13` Parity | `0.13` Compact | `0.12.5` locked | `mermaid 13` (`render`) | `mermaid 13` (`renderSync`) | `pele 1.13` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `small-svg` (`1`) | `0.187` | `0.173` (`1,200 B`) | `0.269` | `0.246` | `0.140` | **`0.100`** |
| `repeat-flow` (`8`) | `1.301` | `1.463` (`9,592 B`) | `1.731` | `0.985` | `0.915` | **`0.819`** |
| `repeat-sequence` (`8`) | `0.568` | `1.019` (`21,808 B`) | `1.013` | `0.550` | `0.473` | **`0.231`** |
| `mixed-families` (`8`) | `1.327` | `1.461` (`15,724 B`) | `1.346` | `1.128` | `1.074` | **`0.688`** |
| `retained-configs` (`8`) | `1.307` | `1.550` (`15,772 B`) | `1.389` | `1.083` | `1.244` | **`0.914`** |
