# Performance Runbook

Run the Bash examples from the repository root. Set `CARGO_TARGET_DIR` to an absolute path outside the checkout and choose a fresh evidence directory for each run. Keep builds and other benchmarks idle while sampling. [Host discipline](BENCHMARKING.md#host-discipline)

```bash
export CARGO_TARGET_DIR=/absolute/path/to/cargo-target
out=target/bench/run-01
run_date=$(date -u +%F)
mkdir -p "$out"
python3 tools/bench/bench.py --help
python3 tools/bench/bench.py ab --help
```

Use `python3 tools/bench/bench.py <command> --help` for command options. [Benchmark driver](../../tools/bench/bench.py)

## Run an ordered workload

1. Freeze source bytes, request order, and SVG IDs. Reuse the exact plan across products and revisions. Use `--suite quick` for a small smoke run. [Ordered public workloads](BENCHMARKING.md#ordered-public-workloads)

   ```bash
   python3 tools/bench/bench.py plan --suite full --out "$out/plan.json"
   ```

2. Collect the locked Node references. Review `coverage.json` alongside `summary.md`, including rejected requests and missing checks. Use a fresh `--out-dir` for each collection.

   ```bash
   npm ci --prefix tools/bench/node-reference --ignore-scripts --no-audit --no-fund
   python3 tools/bench/bench.py node --plan "$out/plan.json" --out-dir "$out/node"
   ```

   To validate declared drawing facts, install the locked browser dependencies and select a Chrome executable. Retain `drawing-audit.json` and `drawings/` with the raw reports. [SVG drawing checks](BENCHMARKING.md#svg-drawing-checks)

   ```bash
   npm ci --prefix tools/mermaid-cli --ignore-scripts --no-audit --no-fund
   python3 tools/bench/bench.py node --plan "$out/plan.json" \
     --out-dir "$out/node-drawings" --check-drawings --chrome /path/to/chrome
   ```

3. Collect native memory and layout work separately. Use the same plan and options on each revision, with an isolated Cargo target for each active checkout. Use the paired SCC plan for ELK orientation and statement-order controls. Compare work units within the same engine and operation.

   ```bash
   python3 tools/bench/bench.py rust --plan "$out/plan.json" --metric memory --out "$out/memory.json"
   python3 tools/bench/bench.py plan --scenario scc-100 --scenario scc-100-edges-reverse \
     --scenario scc-dag-100 --scenario scc-dag-100-edges-reverse --out "$out/cycles.json"
   python3 tools/bench/bench.py rust --plan "$out/cycles.json" --metric work --out "$out/cycle-work.json"
   ```

   Use `bench.py compare` on matched reports and inspect per-request outcomes before interpreting ratios. Attribute public timing changes with the [stage recipe](#4-use-diagnostic-mode-for-triage).

## Publish a reader report

1. Collect coverage with the ordered workload recipe. For Node timing, preselect a focused plan and an even number of independent process rounds. Inspect `process-rounds.json` for withheld ratios.

   ```bash
   python3 tools/bench/bench.py plan --scenario small-svg --scenario mixed-families --out "$out/pairs.json"
   python3 tools/bench/bench.py node --plan "$out/pairs.json" --samples 5 \
     --process-rounds 8 --out-dir "$out/rounds"
   ```

2. Generate Markdown and its sibling JSON receipt. Use the observation date and add only measured surfaces. Select `"$out/node-drawings"` for coverage if you collected drawing checks. Record material host conditions and local builds with `--note`. Collect Web measurements with the dedicated browser corpus. [Browser comparison with Mermaid.js](BENCHMARKING.md#browser-comparison-with-mermaidjs)

   ```bash
   python3 tools/bench/bench.py report --date "$run_date" --node-matrix "$out/node" \
     --node-rounds "$out/rounds" --rust-work "$out/cycles.json" "$out/cycle-work.json" \
     --out "$out/reader/$run_date.md"
   python3 tools/bench/bench.py report --from "$out/reader/$run_date.json" --check
   ```

3. Archive the frozen plans, raw samples, required outputs, and tool and package identities. Use `--raw-url` when the evidence bundle has a public archive or CI run. Publish the checked Markdown and JSON together under `docs/performance/reports/` with a new dated basename and update the [reports index](reports/README.md).

## GitHub Actions lanes

Use **Actions → Performance → Run workflow**, or replace `BASE_SHA` and `HEAD_SHA` below. See the workflow for dispatch inputs, defaults, and artifact paths. [Performance workflow](../../.github/workflows/performance.yml)

```bash
gh workflow run performance.yml --ref main -f run=regression \
  -f base_ref=BASE_SHA -f head_ref=HEAD_SHA -f preset=long \
  -f suite=canary -f evidence_mode=confirmation
```

- Use `run=contracts` for harness checks and `run=frontmatter` for preprocessing. For `run=ascii`, pin a base with a byte-identical ASCII harness, corpus, fixtures, and preflight contract. `run=full` includes regression, ASCII, frontmatter, and Node reference collection.
- Use `run=reference` for the locked Node comparison. In `reference` and `full`, find the coverage-only reader report under `node-reference/reader/` in `perf-node-reference`.
- On path-matched PRs, `perf` selects regression and `perf-frontmatter` selects preprocessing. PR timing is diagnostic. Check the job summary and uploaded receipt for contract failures.
- For regression workload observations, use `perf-public-workloads` on PRs and manual runs. Ordinary runs collect the quick suite. Full dispatches and scheduled runs collect the full suite.
- For scheduled workload comparisons, check `weekly-interval.json` and coverage on both revisions. Treat `bootstrap` and `protocol-change` as same-SHA baselines. Use complete receipts for baseline comparisons.

## 1. Freeze the question and revisions

Record the public operation and lifecycle, exact base and head SHAs, mandatory fixtures and semantic gates, materiality thresholds, and maximum confirmation budget before sampling. Use clean, non-overlapping checkouts and keep them fixed. Use cross-product timings to select workloads for investigation. [Decision-grade self-comparison](BENCHMARKING.md#decision-grade-self-comparison)

## 2. Declare both runner recipes

Set `base` to the base checkout. The example uses each checkout’s registered native `pipeline` recipe. For historical runners, supply each side’s actual package, bench, features, default-feature policy, toolchain, and corpus independently. [Decision-grade self-comparison](BENCHMARKING.md#decision-grade-self-comparison)

```bash
base=../merman-base
ab() {
  python3 tools/bench/bench.py ab --base-dir "$base" --head-dir . \
    --base-target-dir "$CARGO_TARGET_DIR/ab-base" \
    --head-target-dir "$CARGO_TARGET_DIR/ab-head" \
    --suite canary --group end_to_end "$@"
}
```

Use **one Criterion stage group per A/B run**. Criterion 0.8 uses substring matching for raw positional filters. Select the stage with `--group` and use an exact `group/fixture` ID if narrowing with `--filter`. Use `--base-group` and `--head-group` when registered historical selectors name the same public operation differently.

## 3. Establish the evidence contract

Verify the receipt for locked, serial prebuilds, one frozen executable per side, matching mandatory fixture bytes and capabilities, and the same logical operation with its registered divisors. Fix contract failures before interpreting timings. [Decision-grade self-comparison](BENCHMARKING.md#decision-grade-self-comparison)

## 4. Use diagnostic mode for triage

Run four alternating pairs to screen for a public timing change. Use stages for attribution, then use `profile_render` with `cargo-flamegraph` for the suspected CPU owner. Keep diagnostic samples out of confirmation. [Stage and render diagnostics](BENCHMARKING.md#stage-and-render-diagnostics)

```bash
ab --preset quick --evidence-mode diagnostic --pairs 4 \
  --out "$out/diagnostic.md" --json-out "$out/diagnostic.json"
python3 tools/bench/bench.py stages --plan "$out/plan.json" --scenario small-svg \
  --layouts dagre,elk,shoal --with-memory --out "$out/stages.json"
CARGO_PROFILE_BENCH_DEBUG=true cargo flamegraph --profile bench \
  -p merman --features svg --example profile_render -o "$out/profile-render.svg" -- \
  --input crates/merman/benches/fixtures/architecture_medium.mmd --stage render --seconds 20
```

For SVG emission, inspect `profile_render::emit_prepared_svg`. The whole-process profile also samples artifact preparation. Match the input and layout to the operation under investigation. An explicit source layout takes precedence over the site default.

## 5. Run confirmation without adaptive sampling

Freeze the suite, thresholds, confidence settings, A/A count, and pair cap before sampling. Use fresh A/A for each binary and fresh balanced AB/BA for confirmation. If calibration fails or the required count exceeds the cap, retain the inconclusive receipt and keep the preregistered budget and thresholds fixed. [Confirmation evidence](BENCHMARKING.md#confirmation-evidence)

```bash
ab --preset long --evidence-mode confirmation --calibration-pairs 8 --max-pairs 32 \
  --relative-threshold-percent 10 --absolute-threshold-ns 50000 \
  --out "$out/confirmation.md" --json-out "$out/confirmation.json"
```

Use the registered materiality contract for the claim. For complexity or amplification, measure the declared work counter or scale curve and use public latency as a separate non-regression control. [Confirmation evidence](BENCHMARKING.md#confirmation-evidence) · [Structural complexity and resource amplification](BENCHMARKING.md#structural-complexity-and-resource-amplification)

## 6. Run semantic and resource gates

Require the applicable model, output, error, determinism, and resource gates before admitting a candidate. Collect instrumented memory separately with `bench.py memory` and a registered owner contract. [Native allocation and peak-live evidence](BENCHMARKING.md#native-allocation-and-peak-live-evidence)

```bash
cargo run --locked -p xtask -- verify --strict
cargo run --locked -p xtask --features render-parity -- compare-all-svgs \
  --check-dom --dom-mode parity-root --dom-decimals 3 --diagnostic-browser-text-layout
```

### Calibrate a layout-work ceiling

From a clean revision, build the release probe and select the affected profile explicitly (`interactive` or `trusted-native`). Run both themes in separate empty output directories. If testing an override, pass the same `--layout-work-limit` to both runs. On Windows, append `.exe` to the probe path. [Structural complexity and resource amplification](BENCHMARKING.md#structural-complexity-and-resource-amplification)

```bash
(
  set -e
  CARGO_BUILD_JOBS=1 cargo build --locked --release -p merman --example layout_work_calibration \
    --features svg,compat-json,layout-cytoscape,layout-dagre,layout-elk,math
  probe="$CARGO_TARGET_DIR/release/examples/layout_work_calibration"
  profile=trusted-native
  for theme in default dark; do
    python3 tools/bench/bench.py calibrate-layout --binary "$probe" \
      --authoritative-date "$run_date" --resource-profile "$profile" --theme "$theme" \
      --full-repeats 5 --out-dir "$out/calibration-$profile-$theme"
  done
)
```

Require both runs to finish. Check five byte-identical full reports per theme, adjacent `W` and `W-1` behavior, the proved cardinality boundary, and the registered headroom rule. Retain `run-summary.json` and the raw evidence with the evidence manifest. Record the ceiling decision as `accepted-structural` and link its dated receipt from [PERF_PLAN.md](PERF_PLAN.md).

## 7. Interpret schema-v2 evidence

Read the JSON first for runner and fixture provenance, ordered pairs, calibration, bounds, and mirrored improvement classifications. Exit `2` means contract failure, `1` means confirmed regression, `3` means inconclusive, and `0` means diagnostic completion or confirmed non-regression, depending on mode. Admit a speedup only when both improvement bounds and all mandatory gates pass. [Confirmation evidence](BENCHMARKING.md#confirmation-evidence)

## 8. Store the receipt

Retain the raw JSON with the run artifacts. Link it from a dated decision receipt under `docs/performance/` and record the exact revisions and disposition. Preserve historical recipes as collected.

## Harness contract checks

```bash
python3 -m unittest discover -s tools/bench
node --test tools/bench/collectors/node_runner.test.mjs
python3 tools/bench/bench.py criterion-list --target-dir "$CARGO_TARGET_DIR"
python3 tools/bench/bench.py memory --smoke --target-dir "$CARGO_TARGET_DIR" \
  --build-timeout-seconds 900 --json-out "$out/native-memory-smoke.json"
python3 tools/bench/test_contracts.py --verify-smoke-report "$out/native-memory-smoke.json"
```
