# Benchmarking

Performance claims require matching public operations, capabilities, inputs, and output contracts.
Preserve semantic parity, determinism, errors, resource limits, and security behavior. See the
[runbook](RUNBOOK.md) for commands and the [performance plan](PERF_PLAN.md) for priorities.

## Measurement lanes

| Lane | Observation boundary |
| --- | --- |
| Native Rust | Public calls or named stages. Record construction, warmup, reuse, and output lifetime. |
| Node N-API | Public calls through the native addon. Separate initialization, first render, and warm batches. |
| Node-WASM | Public calls through WASM glue and module. Record initialization, first render, and warm batches. |
| Browser-WASM | Production adapters through SVG delivery checks. Separate cold and reused-engine results. |
| CLI | One fresh process per input through file publication. Include startup and separate SVG and PNG. |
| External peers | Pin each product in a matching consumer. Qualify ratios on matching requests within that lane. |

Keep lane aggregates separate. Record the actual build, layout backend, and font policy. Use the
ordinary allocator for clocks. Measure allocation traffic, peak live heap, RSS, and size separately.

## Ordered public workloads

Freeze source bytes and SHA-256, occurrence order, diagram IDs, options, expected outcomes, and
output lifetimes in one plan for Rust, Node, and CLI. The runner and inputs live in
[bench.py](../../tools/bench/bench.py), [corpus.json](../../tools/bench/corpus.json), and
[workloads.json](../../tools/bench/workloads.json).

- Rust starts a fresh process per sample, constructs the renderer, warms it as specified, and
  measures one batch. Ordinary batches check measured sizes and verify identities in separate
  pre/post runs. `same-output` requires hashing the single measured SVG against both witnesses
  after timing. That clock excludes the final drop.
- Node starts a process per product and scenario. Time through public API completion, including
  promise resolution where applicable. For process-round comparisons, pair worker warm-batch
  medians and reverse product order within each consecutive pair of rounds.
- CLI runs one process per occurrence, sequentially. Inspect the published file after timing.

Report coverage first. `draw` requires a drawable artifact with any declared labels and facts.
`allow-empty` permits valid empty output and requires matching content classes for a ratio.
`reject` counts expected parser failures. `unreviewed` supplies observational timing only.
Aggregate the same successful, repeatable requests. Withhold ratios for missing product
fingerprints, collector or capability mismatches, and failed artifact checks. Keep raw results.
See the [ordered-workload runbook](RUNBOOK.md#run-an-ordered-workload).

### Maintaining the benchmark suite

Reuse fixture bytes, record their origin, declare expected labels or mechanical checks, and add
a control for the variable under study. Label alternatives must preserve the full authored value.
Track occurrences and distinct source digests. Check the generated Criterion inventory with
`sync-fixtures`. Pin external dependencies and retain measured artifact identities.

### SVG drawing checks

Declare drawing facts for arrow direction and endpoint ownership, node containment and sibling
separation, horizontal label fit, or exact counts of visible Sequence message labels. SVG text
presence and PNG pixel variation establish content coverage. Geometry requires a DOM or raster check.

Audit after timing in offline, sandboxed Chromium. Check repeatability, size, and SHA-256 on the
retained Node or CLI output. Bind the Rust audit to the verified SVG digest. Publish a ratio or
delta only when all declared facts pass on both sides in matching observer environments. Retain
raw results, failed or unavailable checks, and the original SVG repeatability verdict.

## Native Criterion benchmarks

Use the target's `required-features` where declared, as for `workloads`.
See [crates/merman/Cargo.toml](../../crates/merman/Cargo.toml).

`pipeline` registers lanes by compiled features. Its native lane requires
`svg,compat-json,editor-facts,layout-dagre`. The corpus regression recipe owns the feature list
and default-feature policy. Verify benchmark IDs and output preflight with `criterion-list`.

`pipeline` separates cold and reused parsing, compatibility JSON, editor snapshots, layout,
SVG emission, and public end-to-end work. Freeze the harness, selected fixtures, and
logical-operation divisor. JSON identity sorts object keys outside timing and preserves values
and array order. SVG identity uses exact bytes. Direct Criterion runs support exploration.

### ASCII semantic-depth benchmark

Measure one public synchronous ASCII render per estimate with a reused engine, strict parsing,
Plain 7-bit output, and `UnboundedForTrustedInput`. Use tracked inputs. Cover `Interactive`
and `TrustedNative` rejection boundaries in resource tests. The `ascii` view's `comparable`
suite supports latency claims. `closeout` and `large-closeout` cover semantic depth.

Require identical `plain_ascii` output length and SHA-256 before and after timing and across
arms. Match the bench entry, source and support modules, preflight contract, corpus, and fixture
bytes. Record any benchmark-only backport separately from its product parent. Keep each feature
closure explicit and preserve the exercised families. Closeout requires a tracked scorecard
binding provenance, output identities, results, and disposition.

## Decision-grade self-comparison

Preregister the public operation, lifecycle, capabilities, controls, metric, noise floor,
materiality, and pair cap. Compare the candidate to its adjacent clean pre-change revision. A
custom minimum effect must exceed A/A noise and follow a documented operation or workload
budget. Use one to four `bench.py ab` pairs for triage and fresh confirmation for admission.

Freeze independent base and head recipes with their toolchains, features, targets, locks,
executable digests, corpora, and fixtures. Require matching lane contracts, output preflight,
and workload bytes. Use registered logical-operation divisors. Legacy lanes require exact IDs
and divisors of one. Prebuild with locked Cargo and sample the frozen executables directly.

### Confirmation evidence

1. Run independent, balanced same-binary A/A schedules with an even count of at least eight
   pairs per runner. Under `generic_v2`, two-sided identity and order-effect intervals for
   both metrics must fit within the preregistered equivalence margins on both sides.
2. Compute `max(8, ceil(((1.645 + 0.842) * sigma / MDE)^2))` from A/A dispersion and minimum
   detectable effect for each runner, metric, and row. Round up to even and take the largest
   count. Unstable calibration or a requirement above the preregistered even cap makes the
   affected evidence inconclusive.
3. Run the fresh, fixed, balanced AB/BA schedule. Each pair supplies one normalized estimate per
   side. Freeze eligibility, thresholds, and pair count before A/B. Exclude exploratory and
   A/A samples and complete the schedule without early stopping or budget changes.

Bootstrap paired means of `r = ln(head / base)` and `d = head - base` in ns. Positive movement
indicates a slowdown. Use 10,000 to 100,000 deterministic resamples and one-sided 95% decision
bounds with Bonferroni adjustment over both metrics for every comparable row. The default joint
threshold is **>10% and >50 us**, represented by `ln(1.10)` and `50,000 ns`.

| Decision | Qualified bounds |
| --- | --- |
| Confirmed regression | Both lower bounds strictly exceed their positive thresholds. |
| Confirmed non-regression | Either upper bound is at or below its positive threshold. |
| Confirmed improvement | Both upper bounds fall strictly below the negative thresholds. |
| Confirmed non-improvement | Either lower bound is at or above its negative threshold. |

A directional decision can remain inconclusive. Candidate admission also requires semantic,
error, resource, security, memory, and public control gates. Read per-row improvement decisions
for speedup claims. Exit precedence is `2 > 1 > 3 > 0` for contract failure, regression,
inconclusive, and completed diagnostic or conclusive non-regression. Retain schema-v2 JSON and raw
pairs. See the [comparator](../../tools/bench/merman_bench/ab.py) and [contract tests](../../tools/bench/test_contracts.py).

For release-distance decisions, `joint_non_regression_v1` fixes 10%, 1,000 ns, 95%, and eight A/A
pairs per runner. Qualify each metric on both runners. Freeze each row's qualified metric with
the smaller pair count in an exclusive pre-A/B plan, favoring relative movement on ties. Every
selected row must qualify and complete the fixed schedule. Only its chosen metric can certify
non-regression. Regression requires both metrics qualified and adequately sampled, with both
lower bounds above threshold. Budget `0.05 / (2R)` per decision tail for `R` rows.

#### Low-latency public operations

Preregister a baseline `0 < B < 500,000 ns` for each complete registered operation and an even
pair cap of at most 64. Let `e_r` and `e_d` be the largest absolute endpoints for each metric
across both runners' A/A identity and order-effect intervals. Use simultaneous 95% intervals over
`8R` components for `R` rows. Every interval must contain zero. Require `e_r <= -ln(0.95)` and
`e_d <= min(1,000 ns, 0.05 * B)`.

```text
T_r = max(-ln(0.90), 3 * e_r)
T_d = max(1,000 ns, min(50,000 ns, B * (1 - exp(-T_r))), 3 * e_d)
```

Use the derived thresholds as minimum effects in the pair calculation. Start fresh AB/BA only
if every row qualifies within the cap. Confirm improvement when the simultaneous one-sided 95%
upper bounds are strictly below `-T_r` and `-T_d`. Persistent state or substantial implementation
changes also require a preregistered memory, throughput, or integration objective and passing
cold and unaffected controls. See the [statistics implementation](../../tools/bench/merman_bench/stats.py).

### Structural complexity and resource amplification

Preregister user-controlled variables, resource limits, reachable old and new time bounds, and
added space. Distinguish worst-case bounds from expected costs. Identify the repeated work and
prove its removal or cap with a code-path derivation and exact counter, or a preregistered scale
curve when direct proof is unavailable. Preserve semantics, error precedence, resource charges,
security, cancellation, and deterministic order. Run public non-regression controls and bound
added scale-sensitive state. A confirmed material regression requires rejection or an approved
tradeoff. Structural claims can stand on these gates. Speedups require public timing confirmation.

For layout-work ceilings, freeze the release recipe and hashed corpus. Preregister absolute and
relative headroom and rounding. Require repeatable fresh-process results, acceptance at the
minimum budget, structured rejection one unit below, and a scale curve with a proved first
rejection. See the [layout-work runbook](RUNBOOK.md#calibrate-a-layout-work-ceiling).

## Native allocation and peak-live evidence

Measure allocation count and requested bytes, peak growth above live bytes at operation start,
and retained state separately. Include cold construction and cache retention when moving work
out of the warm path. Freeze the instrumented `System` allocator runner. Use fresh processes for
operations and matched zero-work samples. Prepare and warm up before sampling. Keep the result
through the operation checkpoint and measure live bytes again after drop. Check semantics
outside the measurement window.

Use scales `1, 2, 4, 10, 32, 100`, one seed, at least five repeats per scale, and alternating
operation/zero order. Subtract matched zero samples. Bootstrap matched vectors for the log-log
OLS slope and largest-scale median. A cap passes if the upper bound is at or below it and fails
if the lower bound exceeds it. A crossing interval is inconclusive. Require preregistered owner
bounds and clean adjacent-revision evidence for candidate admission. Smoke and dirty runs are
diagnostic. See the [memory driver](../../tools/bench/merman_bench/memory.py).

## Browser comparison with Mermaid.js

Use the generated `family-baseline` corpus, verified Playground build, and pinned Mermaid.js.
Launch fresh Chromium per fixture. Both engines share the page, source bytes, theme, viewport,
warmup policy, and even deterministic AB/BA plan. Verify runtime versions and strict SVG evidence
through production adapters. Enforce the **4,096 retained raw sample** budget across the entire
corpus before the first fixture runs.

Report first-publishable and reused-engine SVG separately. `warmBudgetedSvgMs` ends at adapter
return plus byte check. `warmPublishableSvgMs` includes insertion, layout-box validation, a frame
callback, response delivery, and parent validation. Keep raw samples, coverage, and structured
failures. Ratios divide Mermaid.js time by Merman time. Confirm production speedups against the
matching Merman operation. See the [browser corpus runner](../../playground/tests/run-benchmark-corpus.mjs).

## Stage and render diagnostics

Use `bench.py stages` with matching public inputs and the realized backend. Record exclusive
stage time, total batch time, and unattributed time. Separate clock and allocation probes. Record
the divisor for batched stress groups. Stage shares, heap profiles, and traces support attribution.

## Host discipline

- Use clean commits on one recorded host. Hold toolchain, target, power mode, thermal state,
  background load, runtime versions, and font setup stable as applicable.
- Build serially and keep Cargo idle during sampling. Recheck frozen identities after the run.
- Keep raw reports, calibration receipts, and provenance for every outcome. See the
  [benchmark schemas and tests](../../tools/bench/).
