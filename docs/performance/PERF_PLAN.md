# Performance Plan

This page owns durable priorities and unresolved performance findings. Use the
[runbook](RUNBOOK.md) to execute experiments and [benchmarking](BENCHMARKING.md) for measurement
contracts. Dated results apply only to their recorded revisions, capabilities, inputs and hosts;
none of the historical values below measures current `main`.

## Triage and admission

Preregister the public operation, lifecycle, capabilities, controls, metric, noise floor and
materiality budget before confirmation. The comparator's fallback is jointly **>10% and >50 us**;
it is a reporting default, not a universal engineering cutoff.

| Evidence class | Required basis for the claim |
| --- | --- |
| Latency or throughput | Same-input, same-capability public operations; independent base/head A/A calibration and fresh, fixed, balanced AB/BA confirmation. |
| Low-latency operation | Below 500 us, preregister the [noise-derived gate](BENCHMARKING.md#low-latency-public-operations), or a justified frame, tail-latency or call-volume budget. |
| Memory | Measure allocation traffic, operation peak growth and retained state separately; include cold construction and cache retention when work moves out of the warm path. |
| Complexity or resource amplification | Name user-controlled variables, reachable old/new time and added-space bounds, and a proof, exact counter or scale curve; preserve resource accounting and public non-regression controls. |
| Artifact size or dependency closure | Freeze the actual package/profile, capabilities, tools and compression; measure the delivered artifact or resolved closure. |

Timing confirmation starts with at least eight balanced A/A pairs per runner and a power-sized,
fixed even AB/BA schedule of at least eight pairs. Follow the selected protocol's qualification
rules; diagnostic runs, profiler shares and private-stage ratios cannot admit a public speedup.
Structural or memory repairs can stand on their own evidence without closing a latency finding.
Caches, persistent state and broad machinery need evidence proportional to their maintenance cost.

## Unresolved historical observations

These findings remain open for revalidation under their original comparison scope. A newer local
optimization, changed runtime contract or different release baseline does not close them. Older
2026-09 to 2026-11 micro-experiment logs and raw SHA-256 ledgers are retained in Git history at
tag `v0.11.0`.

- **Cross-release SVG comparisons (`0.7.0` / `0.8.0-alpha.6` / `0.9.0`):** historical Class,
  XY Chart, Mindmap, ZenUML, and Packet latency signals across earlier theme and parser transitions
  remain open for fresh calibrated revalidation against current owners. See the archived `v0.8.0`
  [v0.7.0 expanded observation](https://github.com/Latias94/merman/blob/v0.8.0/docs/performance/library_rendering_expanded_2026-10-05.md),
  [matched Dagre check](https://github.com/Latias94/merman/blob/v0.8.0/docs/performance/library_dagre_v070_to_01cc4562f_2026-10-05.md), and
  [alpha.3 checkpoint](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA3_TO_ALPHA5_REFACTORING_REPORT.md).
- **Large Flowchart allocation:** the [six-scale baseline](https://github.com/Latias94/merman/blob/0de424a568cde744f6ce7ae493edaca31f789288/docs/performance/baselines/runtime-06616dd71.json) at
  `06616dd71` records cumulative-byte slope 2.338849 and 33,701,769,467 B at `100x`, exceeding its
  2.0/8 GiB infrastructure bounds. This identifies a scaling target, not its owning stage or a
  current measurement.

## Maintenance priorities

1. Renew unresolved public SVG comparisons, then attribute parse, layout, emission and end-to-end
   work separately. ZenUML already retains an
   [exact default CSS fast path](../../crates/merman-render-sequence/src/zenuml/svg.rs);
   contract-bypassing interventions are not production candidates or recoveries.
2. Resolve identity/capability blockers before timing; use size/density curves for Flowchart and
   separate native PDF filter/export allocation, cold startup and explicit system-font costs.
   For Flowchart ELK, the [paired SCC workloads](RUNBOOK.md#run-an-ordered-workload) reproduce a
   default-budget refusal in the published `0.11.0` Node, Web and CLI entries. Use the paired
   `topology-orders` cases to attribute work to an ELK stage and inspect both endpoints before
   changing the ceiling.
   [CLI font policy](../../crates/merman-cli/README.md#explicit-fonts) distinguishes deterministic
   layout from native measurement and codec painting. Keep native, N-API, Node-WASM and browser
   lanes separate. The [native-font checkpoint](native_font_runtime_2026-11-22.md) and
   [platform font query checkpoint](platform_font_query_2026-11-22.md) record the on-demand
   macOS/Linux platform font baseline; preserve immutable measurement/painting identity and
   resource errors when qualifying font changes.
3. Preserve semantic output, sanitization, source ownership, callback order, errors, cancellation
   and resource limits. Record model size, SVG bytes/elements and relevant DOM/raster controls.
   Keep in-flight ledgers under `target/bench`; retain only concise decision-relevant evidence.

## Playground frontend

Keep browser UI workloads separate from native renderer latency. Local source edits stay in Monaco
and publish to the workspace without a controlled-value echo; external replacements reconcile
through the mounted editor binding. Preview subscribes to visible/current batches and input
freshness, preserving immediate stale-action invalidation without observing each debounce request
identity. Preserve these ownership boundaries when extending editor features.

Remaining attribution leads, not admitted speedups:

- **First syntax highlighting:** `createMermaidSyntaxEngine()` waits for Tree-sitter runtime
  initialization before starting the language WASM download. Investigate overlapping download and
  compilation with initialization while retaining streaming fallback and explicit worker failures.
- **Large-diagram fitting:** the infinite-canvas fit walks the mounted SVG for connected visual
  bounds on each fit/automatic resize. Attribute geometry reads and layout separately from rendering.
  A reuse proposal must cover responsive sizing, fonts, DOM changes, presentation mode and mount
  lifetime; an artifact-identity-only cache does not establish equivalent geometry.

## Current artifact budget owners

[WASM_SIZE_BUDGETS.json](../release/WASM_SIZE_BUDGETS.json) owns Typst's raw, stripped, gzip and
Brotli ceilings. [Web size measurement](../../crates/xtask/src/cmd/wasm_size_matrix.rs) reports
final assembled npm WASM without byte ceilings. `build-typst-package --profile publish --budget-file ...`
uses xtask's `wasm-host` feature and owns the [Typst package](../../crates/xtask/src/cmd/typst_package.rs)
and its verified artifact. Retain functional smoke and installed-consumer checks alongside size reporting.
Historical `v0.11.0` WASM budget reports ([semantic baseline](https://github.com/Latias94/merman/blob/v0.11.0/docs/performance/semantic_wasm_budget_2026-10-25.md),
[binding refresh](https://github.com/Latias94/merman/blob/v0.11.0/docs/performance/binding_wasm_budget_2026-11-01.md), and
[Typst theme budget](https://github.com/Latias94/merman/blob/v0.11.0/docs/performance/typst_theme_budget_2026-11-05.md))
retain the pre-Shoal measured baselines; restoring math to Web full/render changes capabilities
and is not an equal-capability size optimization.
