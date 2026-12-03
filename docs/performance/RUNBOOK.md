# Performance Runbook

This is the operating procedure for performance work in `merman`. The statistical and report
contracts are defined in `docs/performance/BENCHMARKING.md`; the active candidate queue lives in
`docs/performance/PERF_PLAN.md`.

## Evidence classes

Use the narrowest lane that answers the current question:

- Local Criterion, stage observations, stress groups, and one-to-four-pair
  `bench.py ab` runs are diagnostic. They identify a likely owner or reject weak hypotheses.
- `bench.py ab --evidence-mode confirmation` is the decision-grade same-host regression lane.
- Cross-renderer and browser comparisons provide product context, not causal base/head evidence.
- Allocation, peak-live-heap, RSS, and artifact-size gates remain separate from latency.

Do not carry a diagnostic timing claim into production admission. Confirmation uses fresh samples
under a frozen recipe and fixed maximum budget.

## GitHub Actions lanes

The `regression` measurement job uploads separate memory, retention and topology observations.
Labelled PRs and ordinary regression dispatches use `perf-public-workloads` and the quick
suite. Scheduled runs and full dispatches use the full suite. It compares both revisions when the
base contains the workload runner. On older bases the artifact identifies the missing observation.
The [local recipe](#run-an-ordered-workload) uses the same inputs and commands.

Scheduled regression selects the last measured ancestor from this workflow and branch with a
compatible workload receipt. The current runner measures both ends of the interval and verifies
declared drawing facts on each side’s delivered SVG in Chromium after measurement. The step
summary names the SHAs and the earlier run, attempt and artifact. On the first run, or after
all eligible artifacts have expired or become unreachable, it measures the current SHA against
itself (`bootstrap`). A change in the sentinel, measurement code, runner recipe or toolchain
starts another same-SHA baseline (`protocol-change`). `frontmatter` keeps its own parent-to-head
comparison. A scheduled receipt contains `weekly-interval.json`, the full raw observations and
`weekly-sentinel.json`, a standalone `mixed-families` plan. Check the per-side coverage in the
receipt for product errors, including default-budget refusals. An incomplete measurement is
uploaded under a separate artifact name and cannot become the next baseline.

Performance automation is isolated in the `Performance` workflow:

- Manual and scheduled `perf-contracts` runs check Python syntax and benchmark-helper contracts.
  On path-matched pull requests, either `perf` or `perf-frontmatter` enables the compiled ASCII
  list check. The `perf` label also enables the compiled native pipeline list and native-memory
  smoke checks.
- `perf-regression` runs schema-v2 `bench.py ab` evidence for PR or manual base/head checkouts.
  A PR with the `perf` label receives a short diagnostic AB/BA schedule. Timing movement is advisory,
  but any recipe, fixture, executable, runner, or report-contract failure still fails the lane.
  Artifacts and the sticky PR comment are written before the comparison exit code is enforced.
- The manual `ascii` lane uses `pipeline`, the `ascii` view of `tools/bench/corpus.json`,
  the `ascii` feature with default features disabled, and the `ascii_end_to_end` public-operation lane.
  Dispatch it only with a benchmark-only base backport that carries the byte-identical harness;
  ordinary PR labels do not run ASCII timing. The larger `large-closeout` suite remains an
  explicit local closeout observation rather than an unattended CI timing lane.
- A manual `perf-regression` dispatch defaults to confirmation mode and can set the corpus suite,
  both thresholds, and explicit revisions. Exit `1`, `2`, and `3` remain distinct in the job result
  and report.
- `perf-frontmatter` owns its preprocessing comparison and uses a separate sticky marker.
- Manual `reference` and `full` dispatches also run `perf-node-reference` on revisions containing
  the locked Node consumer. Its artifact contains the plan, raw product reports, coverage and
  per-scenario comparisons of the pinned npm releases. A `full` dispatch also replays the native
  `cross_family` catalog in those packages and retains a separate result bundle.

Manual confirmation example:

```bash
gh workflow run performance.yml \
  --ref main \
  -f run=regression \
  -f base_ref=main \
  -f head_ref=my-perf-branch \
  -f preset=long \
  -f suite=standard \
  -f evidence_mode=confirmation \
  -f relative_threshold_percent=10 \
  -f absolute_threshold_ns=50000
```

Manual ASCII confirmation example:

```bash
gh workflow run performance.yml \
  --ref main \
  -f run=ascii \
  -f base_ref=YOUR_BENCHMARK_BACKPORT_SHA \
  -f head_ref=my-ascii-branch \
  -f preset=long \
  -f ascii_suite=comparable \
  -f evidence_mode=confirmation \
  -f relative_threshold_percent=10 \
  -f absolute_threshold_ns=50000
```

Replace `YOUR_BENCHMARK_BACKPORT_SHA` with a revision that contains the byte-identical
`pipeline` ASCII harness, corpus, fixtures,
and preflight contract while retaining the selected base product implementation. Do not substitute
plain `main` unless it already satisfies that identity contract.

Use `-f ascii_suite=closeout` for the five-family medium closeout observation. `run=full` explicitly
selects the ordinary regression, ASCII, frontmatter, and reference lanes; the weekly schedule does
not add ASCII timing.

## Run an ordered workload

Run these commands from the checkout root. `plan` freezes request order, source bytes and SVG IDs
in one portable JSON file. Keep that exact file for every implementation in a comparison.

```console
python tools/bench/bench.py plan --suite quick --out target/bench/plan.json
python tools/bench/bench.py rust --plan target/bench/plan.json --metric memory --site-layout dagre --out target/bench/memory.json
python tools/bench/bench.py rust --plan target/bench/plan.json --metric work --out target/bench/elk.json
```

`mixed-families` alternates a configured Flowchart and an unconfigured Sequence four times.
Compare it with `repeat-flow` and `repeat-sequence`. To investigate site sharing, select
`--scenario retained-configs --operation prepare-retained --warmups 0 --site-css-bytes 65536`.
Repeat with `--operation prepare-drop` and with 8,192 CSS bytes. Both operations use the same
eight requests. A retained result is released after the checkpoint and before the final live-byte
reading. Use `--metric clock` for a separate time observation. Each Rust report records the
executable, embedded measurement-source and plan digests. Automatic builds use a stable per-checkout slot under the Cargo
target directory. For a historical revision, apply the identical benchmark sources in its own
worktree and keep each built executable separately. `--runner PATH --revision SHA` replays a
frozen binary. The source label is supplied by the caller.

Current Rust SVG runners return the verification render to the driver for the same text checks
used by Node and the CLI. Historical runners can replay flat-label plans with their embedded
reader. Use a current harness on both revisions for wrapped labels or alternative spellings.
`compare` classifies a different SVG reader fingerprint as a harness change.

For a single SVG returned to a caller, select a one-request scenario and verify the bytes from
each timed call. Supply the same option for both revisions. Batched clocks and the memory runner
keep the original drop policy and expose a size check for the measured products.

```console
python tools/bench/bench.py rust --plan target/bench/plan.json --scenario small-svg --metric clock --verify-measured-svg --check-drawings --out target/bench/single-return.json
```

```console
python tools/bench/bench.py compare target/bench/base.json target/bench/head.json --out target/bench/diff.json
```

### Shoal, Theme v2 and native outputs

`shoal-families` freezes one reviewed Playground example for each of the 11 Shoal-capable
families. Select `--site-layout shoal` to verify the backend alongside the expected SVG labels.
`--fit-width 480` requests FitWidth and wide-rank folding in a 480 × 600 CSS-pixel container.
The receipt records `layout_adaptation` for each request, with the requested and actual widths
and overflow status when the output reports an adaptation.

```console
python tools/bench/bench.py plan --suite shoal-families --out target/bench/shoal.json
python tools/bench/bench.py rust --plan target/bench/shoal.json --metric clock --operation svg --site-layout shoal --fit-width 480 --require-complete --out target/bench/shoal-fit.json
python tools/bench/bench.py plan --scenario shoal-edit-replay --scenario outlined-svg-cjk --out target/bench/native-outputs.json
python tools/bench/bench.py rust --plan target/bench/native-outputs.json --scenario shoal-edit-replay --metric clock --operation svg --site-layout shoal --shoal-frame-mode json-roundtrip --require-complete --out target/bench/shoal-replay.json
```

For `shoal-edit-replay`, use `--shoal-frame-mode none`, `in-memory` or `json-roundtrip` with
`--operation svg` or `native-compact` where the backend returns frames. Each batch starts with
no prior frame. JSON round-trip mode includes encoding and decoding between edits.

`--native-theme` accepts Theme v2 preset IDs such as `studio` and `cyberpunk`, `studio-dark`
for Studio's dark appearance, `editorial` for Swiss, and `studio-sketch` for Studio with sketch
edges. `--theme-compile-mode precompiled` compiles once before warmups. `cold-compile`
includes one fresh document compilation per batch. Active options are recorded in `options`.

`--operation native-compact` selects compact SVG. `draw-list` measures construction of the
owned drawing and checks its item count. Both run on `shoal-edit-replay` with `--site-layout
shoal`, using that scenario's classic look and SVG labels. Verification serializes the draw list separately
to record its byte size and SHA-256. `outlined-svg` measures SVG with glyph outlines. Its
`outlined-svg-cjk` scenario uses the multilingual approval diagram and requires installed
fonts that cover its Latin and CJK text. Verification checks font coverage and SVG structure.
The automatic runner enables the required native output features.

### Full suite and topology cases

The full plan includes a five-diagram project guide, Zed issue examples, configured multilingual
labels, default and explicit Dagre layouts, mixed families, two equal-length 100-message Sequence
inputs with repeated or unique labels, and 32 topology rows. Five shapes have 50, 100, 250 and
500 nodes. The `scc` and `scc-dag` pair have 25, 50, 75 and 100 nodes. The full render suite
includes the 25-, 75- and 100-node pairs, a fixed 75-node declaration shuffle and a 100-node
reversed-edge statement order for both orientations. To reproduce the original and reordered
100-node sources alongside their orientation control, freeze the desired cases in one plan.

```console
python tools/bench/bench.py plan --scenario scc-100 --scenario scc-100-edges-reverse --scenario scc-dag-100 --scenario scc-dag-100-edges-reverse --out target/bench/cycles.json
python tools/bench/bench.py rust --plan target/bench/cycles.json --metric work --out target/bench/cycle-work.json
```

For all 36 order variants use `bench.py plan --suite topology-orders`. Each source is also a
single-request public render case. In a work report, `default`, `high` and
`boundary.minimum_passing_budget` describe the layout writer. `svg.default` and `svg.high`
describe actual public SVG returns, including the digest and work consumed on success or the
first observed resource error. The exact adjacent passing and failing ceilings apply to geometry.

The `config-only-gantt` and `incomplete-flow` scenarios exercise an allowed empty diagram and an
expected parser rejection. A Rust batch containing a rejected request has an untimed outcome
record. The driver writes observed failures along with subsequent scenarios. Add `--require-complete`
when the caller needs a failing exit status for a source that misses its declared outcome. With
`--metric work` this option requires both geometry and SVG to succeed at the default budget.
An incomplete collection or an inconsistent measurement fails independently of that option.

`editor-fixed-id` submits a draft, an incomplete edit and the repaired diagram with the same
SVG ID, `preview-01`. `editor-rotating-id` submits the same three source strings with new IDs.
The Node matrix preserves this order in each engine. The rejected edit stays visible in coverage
and the three-request batch has no render-speed ratio. For a custom document manifest set
`"diagram_id":"preview-01"` to reuse one SVG ID across all its requests.

The full plan also replays the pinned Mermaid examples (nine occurrences) and C4 (six occurrences)
author pages from tracked fixtures. Each manifest links to the original fences and identifies
trailing whitespace differences. To reproduce generated-site weighting for those same nine
examples, select its 18-request manifest.

```console
python tools/bench/bench.py plan --document tools/bench/documents/mermaid-examples-generated.json --scenario mermaid-examples-generated --out target/bench/generated-examples.json
```

The host text measurement guide supplies an integration diagram. The Sequence loop includes
1, 32 and 256 identical messages. Run the three `sequence-loop-messages-*` scenarios separately
to see how end-to-end time and output size grow with the number of messages. The guide exercises
rendering the documented interaction. Measuring callback cost requires a host that invokes it.
`--scenario fan-in-500` when creating the plan also makes that topology available as an ordinary
SVG scenario for the external adapters. A reviewed downstream or Trident document can be imported
with `--document path/to/manifest.json`. For example, a manifest can contain
`{"id":"guide","origin":"project@revision/chapter.md","files":["intro.mmd","example.mmd","intro.mmd"]}`.
Paths are relative to the manifest. Keep repeated occurrences and pin the upstream revision.
Add `"expected_labels":{"intro.mmd":["Start","End"]}` to check that file's reviewed labels
at every occurrence. Use `"expected_outcomes":{"settings.mmd":"allow-empty","incomplete.mmd":"reject"}`
for reviewed configuration or syntax cases. Imports without source facts retain their raw
observations under `unreviewed`.
`--pele-fixtures path/to/mermaid-v13/packages/bench/fixtures/pele` imports the five shared upstream
inputs. Local `.mmd` text is decoded as UTF-8 with LF line endings before hashing.

To reproduce the Node comparison from the repository root, install the locked consumer once and
choose a fresh results directory for each run. This consumer pins Merman N-API, Pele and the
Mermaid v13 package. Node selects the public `mermaid` Node export and awaits each SVG. Default
v13 plugin discovery runs in the same consumer project for the whole comparison.

```console
npm ci --prefix tools/bench/node-reference --ignore-scripts --no-audit --no-fund
python tools/bench/bench.py plan --suite full --out target/bench/full-plan.json
python tools/bench/bench.py node --plan target/bench/full-plan.json --out-dir target/bench/node-full
```

Open `node-full/summary.md` for the complete-batch medians and how many requests passed in both
products. The adjacent `coverage.json` lists distinct sources, label checks and individual
failure or stability differences. Use `--peer mermaid-v13` or `--peer pele` for a focused run.
`--merman-module PATH` selects a built local N-API or Node-WASM package entry while the peer
versions and working directory stay fixed. A worker exit or timeout leaves an unmeasured row for
that scenario. The collector continues with later scenarios and the matrix still writes comparisons
for the observed intersection. A collector-wide failure leaves an incomplete bundle and its raw
diagnostics. A diagram rejected by a functioning collector is recorded as an observed request
outcome. The bundle includes the exact npm manifest and lock
under `consumer/`. Inspect a plan or existing external comparisons with these commands.

```console
python tools/bench/bench.py coverage --plan target/bench/full-plan.json
python tools/bench/bench.py coverage --plan target/bench/node-full/plan.json --comparison target/bench/node-full/merman-vs-mermaid-v13.json --out target/bench/v13-coverage.json
```

For independent process observations, freeze a small selection and run an even number of rounds.
`--samples` controls the warm batches inside each worker. `--process-rounds` controls the
number of independent workers per product and scenario. The default collection remains a single
pass. Each numbered directory retains its raw observations, comparisons and coverage. Inspect
`process-rounds.json` for every pair and the reason for any withheld ratio.

```console
python tools/bench/bench.py plan --scenario family-sequence --scenario family-pie --out target/bench/round-plan.json
python tools/bench/bench.py node --peer pele --plan target/bench/round-plan.json --samples 8 --process-rounds 8 --out-dir target/bench/node-pairs
```

Use repeatable `--variant LABEL=ENGINE[:MODULE][:OPTIONS_JSON]` for named configurations of the
same or different Node products. Compare each later variant against the first. The default is two
independent rounds in opposite order. Set `--process-rounds` to select a longer even schedule.
Use `--variant` on its own when selecting products.
`MODULE` is a local public entry path. Omit it to use the locked consumer. An inline Options JSON
object can follow `ENGINE:` directly or use an empty module field (`::`). Pass `merman::{}` for a
matched Merman variant. The runner inserts the frozen request's `diagram_id` into each Options JSON
template before timing. A template with an explicit ID must match every request in the scenario.
Use repeatable `--variant-direct-id LABEL` with Merman entries that support
`renderSvgSync(source, { diagramId })`.
Give the selected variant no JSON suffix. The worker passes each frozen ID as `diagramId` and uses
the same root ID check as the Options JSON path. `variants.json` and the raw worker report record
`direct_id: true` for that variant. `report --node-rounds` replays ratios against these settings.
A named Merman variant with neither the flag nor a JSON suffix calls `renderSvgSync(source)` and
records a no-options diagnostic. These rows are ineligible for ratios because the call omits the plan
ID. Use `--variant-layout LABEL=LAYOUT` to select a site layout when the engine is created. The SVG
plan for a successful request must report the requested layout explicitly. Sequence reports no
graph layout capability because its own layout is used in mixed-family batches. Substitute the
same built public entry for `ENTRY` in each Merman variant to compare the call paths.

```console
python tools/bench/bench.py plan --scenario small-svg --out target/bench/node-layout-plan.json
python tools/bench/bench.py node --plan target/bench/node-layout-plan.json --variant 'matched=merman:ENTRY:{}' --variant 'direct=merman:ENTRY' --variant-direct-id direct --variant 'no-options=merman:ENTRY' --variant-layout matched=dagre --variant-layout direct=dagre --variant-layout no-options=dagre --out-dir target/bench/node-options
```

Each worker runs the cold batch, warms the same renderer for up to 20 calls or 150 ms, then
collects the measured warm batches. Override the warmup with `--warmup-calls` and `--warmup-ms`.
Set either to zero to skip it. The SVG validator starts after the last measured batch. The collector
retains rendered strings until sampling ends, then hashes the outputs, deduplicates checks and
spills validation jobs beyond 32 MiB to worker scratch. Worker RSS can include all sampled strings.
Peak RSS is sampled at the end of the render batches, before hashing, SVG validation and drawing capture.
The variant bundle freezes settings in `variants.json`. See its `summary.md` and `process-rounds.json`
for diagnostic comparisons and any incomplete rounds. For an Options JSON bridge control on the
same Merman transport and backend, eligible output must also match byte for byte.

For the declared arrows, groups, label widths and Sequence message counts, install the repository's existing Puppeteer
toolchain and pass `--check-drawings`. Use `--chrome` for a known Chrome executable or set
`PUPPETEER_EXECUTABLE_PATH`. The manual Performance reference job uses Chrome from the runner
image and records its version in the audit.

```console
npm ci --prefix tools/mermaid-cli --ignore-scripts --no-audit --no-fund
python tools/bench/bench.py node --plan target/bench/full-plan.json --out-dir target/bench/node-drawings --check-drawings --chrome /path/to/chrome
```

`drawing-audit.json` contains the evidence for each occurrence and product. `drawings/` contains
only the selected Node outputs. Keep that directory with the raw reports to replay the checks.
The SVG CLI reports refer to files in their recorded `run_dir`. For standalone Node collection,
use `collectors/node_runner.mjs --drawing-dir DIR` with the usual plan, engine and sample arguments.

```console
python tools/bench/bench.py drawings --plan target/bench/node-drawings/plan.json --report target/bench/node-drawings/merman.json --out target/bench/merman-drawings.json --require-pass
python tools/bench/bench.py compare target/bench/cli-merman.json target/bench/cli-mmdc.json --drawing-plan target/bench/one.json --out target/bench/cli-checked.json
```

`--require-pass` returns a nonzero status for failed or unavailable facts, or for a plan with no
declared facts. The default matrix records observed differences and withholds affected ratios.
Add `drawing_facts` to an external document manifest by filename, using the same syntax as a
built-in fixture, for example `{"arrows":[{"edge":"L_A_B_0","from":"A","to":"B"}]}`.
The [drawing check contract](BENCHMARKING.md#svg-drawing-checks) describes the supported observations.

To investigate two retained SVGs with different hashes, compare their standalone appearance
in the same offline Chrome. Choose a fresh output directory. `report.json` includes decoded
pixel differences at 1× and 2× in an 800 × 600 CSS-pixel viewport, a same-file repeat, a visible
control and the SVG root bounds. An incomplete view or failed control is `inconclusive`.
Keep the byte stability result alongside the pixel observation.

```console
node tools/bench/workload_svg_pixels.mjs --left first.svg --right second.svg --out-dir target/bench/svg-pixels --chrome /path/to/chrome
```

For a breadth check, `bench.py plan --scenario corpus-cross_family --out target/bench/families.json`
replays the native `cross_family` suite in catalog order across the public adapters.
`--scenario corpus-full` selects every registered native fixture. These batches retain the label
facts available for each source and report the other inputs as mechanically checked. Keep intended
error drawings and unsupported families visible in the coverage results.

To exercise the canonical playground example for every family on the Rust, Node or CLI public
entry, freeze the `families` suite. Each family has a separate scenario and can be replayed with
`--scenario family-er`, for example. The `full` suite appends the same family baselines. The
Node summary and coverage JSON report the number tried, completed and repeatable for each peer.

```console
python tools/bench/bench.py plan --suite families --out target/bench/family-baselines.json
python tools/bench/bench.py node --plan target/bench/family-baselines.json --out-dir target/bench/family-node
python tools/bench/bench.py rust --plan target/bench/family-baselines.json --operation svg-data --metric clock --out target/bench/family-rust.json
```

When adding a family, register its example in `playground/examples/manifest.json` and review the
expected SVG text under `family_labels` in `tools/bench/workloads.json`. Use the fixture owned by the
playground. Include a reason for an empty label list when the source has no portable visible label.

For a package or CLI comparison, install the two releases of interest and run them on one host.
The Node adapter accepts `--module PATH` to select an explicit package entry. The CLI adapter
resolves an installed `mmdc` executable, including its npm shim on Windows. Use `--format png`
on both commands to compare file-to-PNG exports. `--font-file PATH` selects a Merman font;
`--extra-arg=ARG` records explicit CLI arguments, including renderer-specific font configuration.
Install the PNG observer with `python -m pip install -r tools/bench/requirements-png.txt`.
PNG validation decodes each delivered file and records dimensions and pixel variation after timing.
On Windows `peak_working_set_bytes` measures resident memory of the launched process and
`peak_job_commit_bytes` measures peak committed memory across its job, including browser
children. Compare each metric within its own definition.
The exporter also checks labels on an auxiliary SVG. The browser corpus
and its existing visual comparisons remain available separately.

```console
python tools/bench/bench.py plan --scenario small-svg --out target/bench/one.json
node tools/bench/collectors/node_runner.mjs --engine merman --plan target/bench/one.json --samples 3 > target/bench/node-merman.json
node tools/bench/collectors/node_runner.mjs --engine pele --plan target/bench/one.json --samples 3 > target/bench/node-pele.json
python tools/bench/bench.py compare target/bench/node-merman.json target/bench/node-pele.json --out target/bench/node-comparison.json
python tools/bench/bench.py cli --engine merman --binary merman-cli --format svg --plan target/bench/one.json --output-dir target/bench/cli-runs > target/bench/cli-merman.json
python tools/bench/bench.py cli --engine mmdc --binary mmdc --format svg --plan target/bench/one.json --output-dir target/bench/cli-runs > target/bench/cli-mmdc.json
python tools/bench/bench.py compare target/bench/cli-merman.json target/bench/cli-mmdc.json --out target/bench/cli-comparison.json
```

Reference reports show planned, completed and repeatable requests per scenario. Time ratios use
right divided by left. Complete-batch ratios require every request to complete with stable output
in both engines. The report also exposes the fixed common subset and each product's output bytes.
Explicit font settings or different rendering environments retain their observations with the
comparison qualification. Use the [measurement boundaries](BENCHMARKING.md#ordered-public-workloads)
when publishing results.

### Compare native Flowchart layouts

Freeze one-request Flowcharts with a reviewed `draw` outcome. `bench.py layouts` builds one
release clock executable with `layout-shoal` and uses it for Dagre, ELK and Shoal on the same host.
Each backend receives the frozen source and diagram ID, the same resource profile and the same
warmup and sample counts. Only the site `layout` setting varies. The default profile is
`interactive`. Use `--resource-profile constrained` in a separate run to observe layouts
under the constrained policy.

```console
python3 tools/bench/bench.py plan --scenario small-svg --scenario flowchart-nested-layout --scenario fan-in-50 --out target/bench/layouts/comparison-plan.json
python3 tools/bench/bench.py layouts --plan target/bench/layouts/comparison-plan.json --warmups 1 --samples 3 --out target/bench/layouts/comparison.json
```

The default schedules both public layout JSON and `render_svg` for every backend. Use
`--operations layout-json` or `--operations svg` to select one operation. Layout verification
checks the public capability plan and the full geometry digest before and after sampling. Timed
layout batches check the byte count. SVG verification reads the completed render's required
capabilities and root ID, then checks each timed SVG against that backend's own digest. A source
override that selects another backend records `layout-backend-mismatch` and skips timing for that
batch.

Use `--svg-operation svg-data` to time `render_svg_data` at the boundary used in the November 30
comparison. `--rotate-order` takes one fresh-process sample per backend, operation, and scenario
in each round. The backend order cycles through Dagre/ELK/Shoal, ELK/Shoal/Dagre, and
Shoal/Dagre/ELK. Choose a multiple of three rounds to give each backend equal time in each
position. Each measured process runs the requested untimed warmups followed by one timed batch.
Both schedules are diagnostic. [November 30 comparison](2026-11-30-v0110-to-main.md)

```console
python3 tools/bench/bench.py layouts --plan target/bench/layouts/comparison-plan.json --operations svg --svg-operation svg-data --resource-profile interactive --rotate-order --warmups 2 --samples 12 --out target/bench/layouts/svg-data.json
```

Read `rows.<scenario>` for completion and median nanoseconds per operation. `matching-inventories`
requires the same node and group IDs, directed endpoints, painted edge occurrences, marker ends,
and node, group and edge label text across backends. Coordinates, paths and byte counts may differ.
Inspect the SVGs in the gallery to assess visual quality.
`runs.<backend>.<operation>` holds the output digests and raw samples. In rotating mode,
`round_order` records the planned backend order and each run's scenario rows retain their
observations in `round_samples`. A subprocess timeout or failed exit stops the comparison,
marks the receipt `incomplete` with the samples collected so far and the failing phase, then returns
a nonzero exit status. `--timeout-seconds` sets the deadline for each verification and measurement
process and defaults to 300 seconds. A complete comparison also requires every scenario to meet
its inventory checks.

To isolate native layout computation, sample all three kernels against one frozen set of
measurements per topology. The shell environment variables below select the full topology
plan and a new JSONL output path.

```console
python3 tools/bench/bench.py plan --suite full --out target/bench/full-plan.json
MERMAN_SHOAL_STRESS_PLAN="$PWD/target/bench/full-plan.json" MERMAN_SHOAL_KERNEL_OUT="$PWD/target/bench/shoal-kernel.jsonl" cargo nextest run --release --locked -p merman-render --features diagram-flowchart,layout-shoal,layout-elk --lib --run-ignored only -E 'test(native_kernel_samples)'
```

The sampler excludes parsing, family measurement, native input assembly, and SVG. Its
JSONL records include measured input fingerprints, raw timings, geometry inventories
and Shoal's retained scratch bytes. Run it when no other benchmarks or builds are active.

Open an offline HTML gallery to inspect the returned SVGs side by side. Local `.mmd` files add
examples without native timing. `--plan` adds the frozen cases. `--comparison` adds the
SVG medians after checking the plan, executable, backend receipts and SVG digests against the
report. Each unsuccessful backend displays its diagnostic in its own panel.

```console
python3 tools/bench/bench.py gallery fixtures/flowchart/basic.mmd --plan target/bench/layouts/comparison-plan.json --comparison target/bench/layouts/comparison.json --out target/bench/layouts/gallery.html
```

Open `target/bench/layouts/gallery.html` in a browser. The file embeds the drawings and source.
Use **Fit** for an overview or **1:1** for synchronized scrolling at the same scale. Each panel
also offers its original SVG for download. For a visual-only comparison, pass one or more
`.mmd` files and the output path.

Use `--override-frontmatter-layout` when an untimed example sets `config.layout` in its source. The gallery
locks the native layout selection through the renderer's site policy, preserves the source and
its other settings, and still checks which backend executed. Drawings backed by `--comparison`
use the original measurement settings. Pele continues to receive the original source.

Add `--pele` to draw every case with the independent Pele Node.js renderer in a fourth panel.
Install the locked Node consumer once. This example includes a file and a frozen directed-cycle case.

```console
npm ci --prefix tools/bench/node-reference --ignore-scripts --no-audit --no-fund
python3 tools/bench/bench.py plan --scenario scc-25 --out target/bench/layouts/cycles.json
python3 tools/bench/bench.py gallery fixtures/flowchart/basic.mmd --plan target/bench/layouts/cycles.json --pele --out target/bench/layouts/gallery-pele.html
```

Pele receives the same source and diagram ID through its public `render()` API. The gallery embeds
the SVG retained by the Node collector after validation and labels it with the installed version
from the locked consumer (`pele@1.13.0`). A render or validation failure appears in that case's
Pele panel. After the first render in each fresh Node.js worker, the collector times three calls
from source to returned SVG. The Pele panel shows their median when the collector admits the
request for timing and all four calls return the exact SVG embedded in the page. Otherwise the
panel says **Untimed reference**. Package import, SVG validation and file I/O fall outside the
Node.js interval. Medians from `--comparison` apply only to the three native panels.
Pass `--runner PATH` to reuse an existing Shoal-enabled clock executable. Opening or sharing
the resulting HTML requires only the file.

Shoal's geometry checks use the final SVG, not Mermaid 12 pixel snapshots. The default flat
fixtures cover all four directions, cycles, self-loops, parallel labels, and dense ports:

```console
cargo nextest run --locked -p merman-render --features diagram-flowchart,layout-shoal --lib -E 'test(graph_layout::validate::gallery::)' --success-output immediate
```

Replay the aesthetic witnesses at intrinsic SVG size to measure the balance of visible label
shafts, S-curve handle order, sibling turns, border seams, and marker spacing.

```console
cargo nextest run --locked -p merman-render --features diagram-flowchart,diagram-agentflow,layout-shoal --lib -E 'test(replay_aesthetic_witnesses) | test(painted_decision_branch_metrics)' --success-output immediate
```

The flat replay includes the final painted `fan-in-250` fit-width drawing with a 1,200 px
geometry budget. The editor stability corpus prints the mean displacement and normalized
sibling inversions for relabeling, link style changes, adding a leaf, and adding an edge.
Compare hinted and stateless frames at equal crossings.

```console
cargo nextest run --locked -p merman-layout-shoal --test editor_stability --success-output immediate
```

The larger geometry replay is opt-in. Generate the standard full workload plan, then run its
32 topologies; the `fork-join-500` input has 996 edges and must retain its parser rejection.

```console
python3 tools/bench/bench.py plan --suite full --out target/bench/layouts/full.json
MERMAN_SHOAL_STRESS_PLAN="$PWD/target/bench/layouts/full.json" cargo nextest run --locked -p merman-render --features diagram-flowchart,layout-shoal --lib --run-ignored only -E 'test(replay_stress_corpus)' --success-output immediate
```

To inspect the release workflow and dense hub visually without a frozen comparison report:

```console
python3 tools/bench/bench.py gallery crates/merman-render/tests/fixtures/shoal-release.mmd crates/merman/benches/fixtures/flowchart_ports_heavy.mmd --pele --out target/bench/layouts/gallery.html
```

For nested Flowcharts and Agentflow, replay the checked-in compound fixtures and inspect
group bounds, title placement, border stitches and sibling obstacles. The full replay
requires a repository checkout.

```console
cargo nextest run --locked -p merman-render --features all-diagrams,layout-shoal,layout-elk --lib --run-ignored all -E 'test(replay_compound_examples) | test(replay_entire_compound_corpus)' --success-output immediate
python3 tools/bench/bench.py gallery fixtures/flowchart/stress_flowchart_subgraph_cross_edges_between_siblings_048.mmd fixtures/agentflow/container-and-shapes.mmd --pele --out target/bench/layouts/gallery-compound.html
```

Read fork/join offsets and return distances in SVG units. A foreign-box hit counts a painted
shaft entering a different node or another occurrence's label. Crossings between edges are a
separate measurement. Compare statement permutations within each engine using the minimum
passing budget for the **same operation**; its work units are not milliseconds and are not
interchangeable between engines. Compare end-to-end latency separately on the same host.

For a single Shoal run, `--site-layout shoal` enables the Cargo feature on either the clock or
memory executable and checks each successful SVG or layout JSON request outside measurement.
A frozen `--runner` must supply per-request capability evidence tied to the source digest and
diagram ID. Historical identity-only runners can still replay ordinary workloads. The existing
`compare` command requires identical options and verification outputs. `--metric work` probes
the default ELK layout-work ceiling and accepts only the original default layout.

```console
python3 tools/bench/bench.py rust --plan target/bench/layouts/comparison-plan.json --metric memory --operation svg --site-layout shoal --require-complete --out target/bench/layouts/shoal-memory.json
```

To check source precedence, run the Dagre-pinned control under a Shoal site default. The second
command exits with status 1. Inspect `layout_evidence[].backend` for `dagre` and `samples` for
the empty array in the scenario row.

```console
python3 tools/bench/bench.py plan --scenario flowchart-layout-dagre-classic --out target/bench/layouts/pinned.json
python3 tools/bench/bench.py rust --plan target/bench/layouts/pinned.json --metric clock --operation layout-json --site-layout shoal --out target/bench/layouts/pinned-result.json
```

### Review the Shoal native-font visual corpus

Run the [20-case corpus](fixtures/shoal-native-visual/manifest.json) during release preflight
and on demand for Shoal changes. It covers 11 diagram families and records the source, preset,
appearance, canvas override, and visual review focus for each case.

From the repository root, build a Shoal-enabled CLI with the platform font provider and render
into a fresh output directory.

```console
cargo build --locked --release --target-dir target -p merman-cli --no-default-features --features "diagram-agentflow,diagram-architecture,diagram-block,diagram-c4,diagram-class,diagram-er,diagram-flowchart,diagram-requirement,diagram-state,diagram-swimlane,diagram-usecase,layout-dagre,layout-shoal,png,platform-system-font-default"
python3 docs/performance/fixtures/shoal-native-visual/render.py --binary target/release/merman-cli --out-dir target/bench/shoal-native-visual
```

On Windows use `py -3` or `python` and point `--binary` at `target/release/merman-cli.exe`.
The runner uses installed fonts for layout and painting with the CLI's default font budget.
Use a host with CJK and emoji coverage for S03. Compare revisions on the same host with the
same installed fonts, and inspect the PNGs at full size using the prompts in the manifest.
Inspect CLI diagnostics for missing glyphs or render errors. The runner attempts every case
and exits with status 1 if any export fails or is reduced below the requested 2× scale.
The audit allows up to 16,384 pixels per side and 100 million pixels per image for dense cases.

Retain the audit IDs when updating cases. Reference an existing fixture if it exercises the
same geometry and configuration. Otherwise keep the Mermaid source focused on the case's
review condition. Keep 2× PNGs and any comparison notes under `target/bench/`.

## Publish a reader report

Use `bench.py report` to turn completed benchmark evidence into a dated Markdown page and a
portable JSON receipt. [Published comparisons](reports/README.md) live in `docs/performance/reports/`.
Keep exploratory drafts and raw collector bundles in `target/bench/`. The
[Markdown template](../../tools/bench/merman_bench/report.md.in) owns the common product descriptions,
interpretation and section order. Each section uses the host, operation and sample units of its
own inputs. Review the exact product versions and their upstream descriptions on each update.

The following recipe collects the populations used in the November 23 Windows report. Run it
from the repository root with the Node consumer, drawing checks and PNG decoder installed as
described above. Select an installed Chrome executable for the drawing observer and mmdc. The
published run used the Merman CLI 0.11.0 release binary and mmdc 12.2.0. Use a fresh raw directory
for each collection.

```console
python tools/bench/bench.py plan --suite full --out target/bench/readers/full.json
python tools/bench/bench.py node --plan target/bench/readers/full.json --samples 3 --check-drawings --out-dir target/bench/readers/coverage
python tools/bench/bench.py plan --scenario small-svg --scenario different-flowcharts --scenario scc-75 --scenario family-sequence --scenario mixed-document --scenario mixed-families --scenario four-node-repeat --scenario four-node-relabel --scenario four-node-edges --scenario configured-labels --scenario editor-fixed-id --scenario merman-issue-guide --out target/bench/readers/pairs.json
python tools/bench/bench.py node --plan target/bench/readers/pairs.json --samples 5 --process-rounds 8 --check-drawings --out-dir target/bench/readers/rounds
python tools/bench/bench.py plan --scenario family-flowchart --scenario family-sequence --out target/bench/readers/cli.json
python tools/bench/bench.py cli --engine merman --binary merman-cli --format svg --samples 3 --plan target/bench/readers/cli.json --output-dir target/bench/readers/files > target/bench/readers/merman-svg.json
python tools/bench/bench.py cli --engine mmdc --binary mmdc --format svg --samples 3 --plan target/bench/readers/cli.json --output-dir target/bench/readers/files > target/bench/readers/mmdc-svg.json
python tools/bench/bench.py cli --engine merman --binary merman-cli --format png --samples 3 --plan target/bench/readers/cli.json --output-dir target/bench/readers/files > target/bench/readers/merman-png.json
python tools/bench/bench.py cli --engine mmdc --binary mmdc --format png --samples 3 --plan target/bench/readers/cli.json --output-dir target/bench/readers/files > target/bench/readers/mmdc-png.json
python tools/bench/bench.py rust --plan target/bench/readers/full.json --metric work --out target/bench/readers/work.json
```

Use the frozen plans from the report's evidence archive for an exact replay. The original breadth
survey and subsequent process rounds used different revisions of the drawing declarations.
The 12 timed scenarios include three eight-request controls. Each has four nodes, three edges,
equal source byte lengths and the same public SVG ID. `four-node-repeat` repeats the same bytes,
`four-node-relabel` changes node IDs and labels together, and `four-node-edges` changes the labeled
edge set. The first request is identical in all three arms. These controls measure reuse-sensitive
workloads. Establish cache hits separately with implementation evidence.

For each product and scenario, the Node worker records package import and engine creation,
the first successful draw at request index zero, and the continuous interval from import start
through that call's return. Node process startup happens before this clock. Peak RSS includes
the worker runtime and renderer across the cold batch, warmup, and warm samples. The worker
reads the high-water mark before deferred SVG validation and product fingerprinting.
The report uses independent workers as its sample unit. A direction that repeats in all eligible
rounds describes those rounds. Identify the tested drawing properties alongside the timings.

For the independent browser comparison, use the [browser family corpus](BENCHMARKING.md#browser-comparison-with-mermaidjs)
against an identified built playground. The example below collects Flowchart and Sequence with
six measured blocks per mode. Select the browser SDK version independently of the Node binding.

For a published SDK measurement, start with a fresh export of the matching release tag.
Run `npm pack @mermanjs/web@<version>` and check the archive against `dist.integrity` from
`npm view @mermanjs/web@<version> dist.integrity`. Extract the archive under
`platforms/web/packages/full/`, stripping its leading `package/` directory. Both the Playground
package link and the benchmark's direct WASM glue import resolve there. From the exported root, run:

```console
npm ci --prefix playground
npm ci --prefix playground/tests
npm --prefix playground run build:opaque-realm
npm --prefix playground run verify:opaque-realm
npm --prefix playground run build:prepared
```

The built corpus receipt records the Merman package version in `versions.merman` and the
manifest-selected WASM file and SHA-256 in `execution.mermanWasm`. Compare that digest with the
WASM entry in the package's `artifacts/provenance.json`. Record the tag and npm integrity with the
raw corpus. For a source-build measurement, record the checkout and identify it as a local build.

```console
npm --prefix playground run benchmark:corpus:built -- --fixtures basic-flowchart,sequence-interaction --iterations 6 --warmups 2 --out target/bench/readers/browser.json
```

Generate a report with the measurements you collected. `--date` is the observation date. Use
`--note` to disclose a local candidate build or material host condition. `--raw-url` links to an
already published evidence bundle when available. The portable JSON stores output counts, compact
measurements and fingerprints without machine-specific installation paths. A single supplied
surface is sufficient to generate a report. Empty sections identify unmeasured operations.

```console
python tools/bench/bench.py report --date 2026-11-23 --node-matrix target/bench/readers/coverage --node-rounds target/bench/readers/rounds --cli target/bench/readers/cli.json target/bench/readers/merman-svg.json target/bench/readers/mmdc-svg.json --cli target/bench/readers/cli.json target/bench/readers/merman-png.json target/bench/readers/mmdc-png.json --browser target/bench/readers/browser.json --rust-work target/bench/readers/full.json target/bench/readers/work.json --out target/bench/readers/2026-11-23-windows-x64.md
python tools/bench/bench.py report --from target/bench/readers/2026-11-23-windows-x64.json --check
```

For publication use a new dated output basename, place its `.md` and `.json` together under
`docs/performance/reports/`, and update the [results index](reports/README.md). `--from` renders
the adjacent Markdown from that JSON, and `--from ... --check` verifies its contents across LF and CRLF checkouts without
collecting any measurements. Treat these cross-product observations as inputs for choosing a
workload to investigate. Use the calibrated same-implementation workflow below for a Merman
release performance claim.

Manual `reference` and `full` Performance runs also generate a coverage-only reader report
under `node-reference/reader/` inside the `perf-node-reference` artifact. That page links to
the run containing the raw observations. Curated snapshots enter the repository through review.

## 1. Freeze the question and revisions

Write down the claim before measuring:

- public operation and lifecycle, such as reused-engine `end_to_end/flowchart_medium`;
- exact base and candidate commits;
- fixture bytes and output/semantic gates;
- relative and absolute minimum detectable effects;
- fixed maximum pair budget;
- relevant control fixtures and memory/resource bounds.

Use adjacent clean committed revisions to prove one optimization. A broad release comparison such as
`v0.8.0-alpha.3` to current head is useful historical context, but unrelated semantic and capability
changes prevent it from proving causality.

Create or identify two non-overlapping checkouts without changing either during the run. Do not use
a dirty working tree as a candidate receipt.

## 2. Declare both runner recipes

Never assume that base and head share a feature vocabulary or benchmark configuration. Declare each
side's checkout, label, package, bench, features, default-feature policy, toolchain, target, target
directory, and corpus.

The `regression` entry under `performance_workflow` in `tools/bench/corpus.json` supplies the
current native `pipeline` recipe for `criterion-list`, `ab`, and CI. Each side of an A/B runs
with the recipe from its own checkout. Historical bases can use `tools/bench/performance_lanes.json`
and standalone corpus paths. The bindings Criterion list and native memory driver select
the `bindings` view with `--corpus-view bindings`.

For a native memory lane, keep its registered metric bounds and semantic response expectations in
the corpus `memory_bounds` entry. When a probe moves, update its repository-relative input paths.
Each report records the selected contract, source-file digests, manifests, lockfile, and executable
for that run.

For the alpha.3 historical context, the essential capability difference is explicit:

```bash
python3 tools/bench/bench.py ab \
  --base-dir ../merman-alpha3 \
  --head-dir . \
  --base-label v0.8.0-alpha.3 \
  --head-label HEAD \
  --base-package merman \
  --head-package merman \
  --base-bench pipeline \
  --head-bench pipeline \
  --base-features render \
  --head-features all-diagrams,svg,compat-json,editor-facts,layout-dagre \
  --base-toolchain 1.95.0 \
  --head-toolchain 1.95.0 \
  --base-target-dir target/performance/base \
  --head-target-dir target/performance/head \
  --base-corpus tools/bench/corpus.json \
  --head-corpus tools/bench/corpus.json \
  --suite canary \
  --preset long \
  --evidence-mode confirmation \
  --calibration-pairs 8 \
  --max-pairs 64 \
  --relative-threshold-percent 10 \
  --absolute-threshold-ns 50000 \
  --out target/performance/alpha3_to_head.md \
  --json-out target/performance/alpha3_to_head.json
```

The two sides select Cargo default features independently. Use `--base-features` or
`--head-features` to override either list. With an explicit list, Cargo defaults are enabled
unless you pass `--no-base-default-features` or `--no-head-default-features`. The declared
capabilities must cover every mandatory fixture. Corpus schema-v2 lane metadata
validates the public operation, lifecycle, selector history, and normalization divisor. An explicit
`--base-logical-operations` or `--head-logical-operations` value must match that metadata. Legacy
schema-v1 confirmation keeps both divisors at one and requires exact benchmark identity. Use the
same recipe shape for an adjacent candidate comparison. An older base without a registered recipe
defaults to `svg` and accepts an explicit feature list in that revision's vocabulary.

## 3. Establish the evidence contract

Before accepting a timing sample, verify that the report proves all of the following:

1. Both Cargo builds were locked, forced to `CARGO_BUILD_JOBS=1`, recorded that environment in each
   runner receipt, and completed before sampling.
2. Each Cargo JSON stream resolved exactly one requested Criterion executable.
3. Executable digests remained unchanged through discovery and sampling.
4. The exact benchmark exists on both sides.
5. Both corpus files were loaded independently.
6. Each required fixture is available on both sides and byte-identical.
7. Both sides measure the same logical operation and each side's normalization divisor is accurate.

The harness invokes the frozen executables directly for discovery and every timed pair. Cargo must
not run in the background while sampling. A missing or mismatched item above is exit `2`; do not
interpret it as a performance outcome.

Distinct-target and shared-target prebuilds both force one Cargo build job. If both recipes
deliberately share one target directory, pass `--freeze-shared-target`. That mode additionally runs
`cargo clean --profile bench` before each side, rebuilds it, and freezes the resulting executable
before the next reset. The profile reset is part of the provenance contract and prevents Cargo from
reusing an executable built from the other path-workspace checkout. It does not clean the debug
profile. Ensure no other Cargo process is using the shared target for the whole run.

## 4. Use diagnostic mode for triage

Run a one-to-four-pair alternating AB/BA schedule when the goal is only to decide where to
investigate. Even pair counts are order-balanced:

```bash
python3 tools/bench/bench.py ab \
  --base-dir ../merman-base \
  --head-dir . \
  --base-label base \
  --head-label HEAD \
  --base-package merman \
  --head-package merman \
  --base-bench pipeline \
  --head-bench pipeline \
  --base-features all-diagrams,svg,compat-json,editor-facts,layout-dagre \
  --head-features all-diagrams,svg,compat-json,editor-facts,layout-dagre \
  --base-toolchain 1.95.0 \
  --head-toolchain 1.95.0 \
  --base-target-dir target/performance/base \
  --head-target-dir target/performance/head \
  --base-corpus tools/bench/corpus.json \
  --head-corpus tools/bench/corpus.json \
  --suite canary \
  --evidence-mode diagnostic \
  --pairs 4 \
  --out target/performance/diagnostic.md \
  --json-out target/performance/diagnostic.json
```

Timing movement in this mode is advisory and returns `0`. Contract failure still returns `2`.
Do not accept, reject, or retain candidate code from diagnostic evidence.

When attribution is needed, run owner-local stages only after the public lane moves:

```bash
python3 tools/bench/bench.py stages --plan target/bench/plan.json --layouts dagre,elk,shoal \
  --with-memory --out target/bench/stages.json
```

Use flamegraphs after stage attribution identifies a CPU owner:

```bash
CARGO_PROFILE_BENCH_DEBUG=true cargo flamegraph --profile bench \
  -p merman --features svg --example profile_render \
  -o target/bench/flamegraphs/profile_render_architecture_medium.svg -- \
  --input crates/merman/benches/fixtures/architecture_medium.mmd \
  --stage render --seconds 20
```

The example's `render` stage parses once and prepares a fresh artifact before each SVG emission,
since rendering consumes the artifact. The reported elapsed time starts after that preparation
for each emission. Whole-process profilers still sample preparation. Inspect the non-inlined
`profile_render::emit_prepared_svg` subtree when comparing with Criterion's `render/*` group.
Pass `--layout dagre`, `--layout elk`, or `--layout shoal` with the corresponding build feature
to change the default site layout. A layout declared in the diagram source takes precedence.

## 5. Run confirmation without adaptive sampling

This section admits latency and throughput claims. For a structural complexity or
input-amplification repair, use the evidence model in `BENCHMARKING.md`: preregister named input
variables, reachable old/new time and space bounds, and an exact work counter or scale curve. Keep
public timing as a non-regression control and do not manufacture a speedup claim from an
asymptotic proof.

Freeze the confidence level, bootstrap seed/resample count, minimum detectable effects, calibration
count, and maximum pair budget before looking at the result. The default contract is:

- at least eight balanced base A/A pairs and eight balanced head A/A pairs;
- two-sided A/A identity and order-effect intervals contained by the preregistered equivalence
  margins;
- a power-derived even AB/BA count, at least eight and no greater than the registered cap;
- fresh confirmation observations that do not reuse diagnostic or calibration data;
- suite-level simultaneous 95% paired bounds for `log(head/base)` and `head - base`, using
  Bonferroni component confidence across both metrics and every comparable row;
- one preregistered materiality contract: the default joint `>10% AND >50 us` reporting budget, the
  low-latency public-operation formula from `BENCHMARKING.md`, or a documented interactive,
  throughput, high-volume, memory, or structural objective whose bounds dominate A/A noise.

Use `--confidence-level`, `--bootstrap-seed`, and `--bootstrap-resamples` when an experiment needs
explicit reproducibility values. Confirmation requires at least 10,000 bootstrap resamples;
smaller values are diagnostic-only, and values above 100,000 are rejected to keep evidence
generation bounded. Schema-v2 confirmation resolves current and registered historical selectors to
one public operation and takes its divisor from lane metadata. Legacy schema-v1 confirmation instead
requires exact benchmark identity and divisors of one. If A/A is unstable, the required count
exceeds `--max-pairs`, or a decision interval crosses the registered materiality boundary, record
the result as inconclusive. Do not add samples after seeing the classification or relax the
registered contract. Exploratory owner-local results may motivate the next experiment's contract,
but they must be disclosed and cannot be reused in A/A calibration or fresh public confirmation.

Structural and memory candidates follow the same preregistration discipline but do not manufacture
a latency claim. Exact removal of repeated work, improved reachable complexity, or reduced
allocation/retention may be accepted with semantic parity and public non-regression controls. New
caches, persistent state, protocol machinery, or broad abstractions require stronger measured
benefit proportional to their maintenance and correctness risk.

## 6. Run semantic and resource gates

Focused owner tests are appropriate during iteration. Before accepting shared-path code or a durable
checkpoint, run the repository's relevant complete gates serially. The broad parity commands are:

```bash
cargo run -p xtask -- verify --strict
cargo run -p xtask --features render-parity -- compare-all-svgs --check-dom --dom-mode parity-root --dom-decimals 3 --diagnostic-browser-text-layout
```

The exact gate set depends on the owner, but must include applicable semantic/model, layout, SVG,
error precedence, resource-limit, security, host-callback, deterministic-output, and control-fixture
contracts. Native allocation count/bytes and peak live growth use the separate instrumented memory
harness; do not place allocator instrumentation in the latency executable.

### Calibrate a layout-work ceiling

Any change to a public layout-work ceiling requires a clean release build and the fail-closed
calibration wrapper:

```bash
CARGO_BUILD_JOBS=1 cargo build --locked --release -p merman \
  --example layout_work_calibration --features svg,compat-json,layout-cytoscape,layout-elk,math

python3 tools/bench/bench.py calibrate-layout \
  --authoritative-date YYYY-MM-DD \
  --resource-profile trusted-native --theme default \
  --out-dir target/bench/layout-work-calibration-YYYY-MM-DD-default \
  --timeout-seconds 300 \
  --full-repeats 5
```

Run a second independent output directory with `--theme dark`. The probe defaults to the
historical interactive profile; select the profile being calibrated explicitly. A candidate
`--layout-work-limit N` overrides only that dimension and is recorded in every report. Headroom is
`W + max(100,000, ceil(W / 10))`, rounded upward to 100,000 units for interactive or 1,000,000 units
for trusted-native. This is a policy margin over the closed corpus, not a bound for arbitrary graphs.

The native `pipeline` layout, render, and end-to-end benchmarks explicitly use trusted-native,
including the matching input policy for the public end-to-end operation. Older receipts using
interactive remain historical; compare the same selected policy when claiming latency changes.
Successful SVG bytes are unchanged by this policy choice. The full/stress suites include the two
nested-Class controls; the canary, quick, standard, and cross-family selections are unchanged.

Windows uses a Job Object with a gated launcher for descendant cleanup and reads the target
process's peak working set while its handle remains open. In this lane,
`maximum_resident_set_size_bytes` is labeled `windows-peak-working-set`. `peak_job_commit_bytes`
reports the Job Object's peak committed bytes across the launcher, target, and admitted
descendants. The two fields use different Windows counters. Compare memory within the same
platform and counter scope. Outer elapsed time includes launcher overhead.

The source probe owns the closed corpus and registered headroom rule. The wrapper must bind five
byte-identical full reports, isolated semantic/layout/SVG/end-to-end paths, the exact corpus
maximum at `W` and `W-1`, and a deterministic node/edge boundary proven by a complete sequential
accepted-prefix scan or reviewed monotonicity proof. It must use a managed process group so timeout
terminates descendants independently of leader exit or pipe closure, and the timeout regression
suite must pass in the performance-contract CI. Require an empty evidence directory and bind typed
failure payloads, timing-file byte lengths, peak RSS, and output hashes. Keep the manifest and
raw summary together under `target/bench/` or as CI artifacts, then link a dated decision receipt
from `PERF_PLAN.md`. Record the result as
`accepted-structural` only; stage elapsed and RSS observations do not create latency, memory, or
host-SLO claims.

The current policy receipts are the [interactive calibration](interactive_layout_work_calibration_2026-10-01.md)
for the general library/Web default and the [native calibration](native_layout_work_calibration_2026-10-01.md)
for CLI/rustdoc. The [2026-08-07 interactive receipt](interactive_layout_work_calibration_2026-08-07.md)
remains historical for its recorded backend and corpus; it does not establish current Mermaid 12
coverage at 800,000.

Run the native memory harness only when the owner unit registers that gate:

```bash
python3 tools/bench/bench.py memory \
  --json-out target/bench/native_memory.json
```

It prebuilds one instrumented executable, then launches 60 fresh subprocesses by default: matched
operation/zero samples across six fixed scales and five repeats. Treat exit `2` as a protocol or
provenance failure, `1` as a failed bound, `3` as inconclusive, and `0` as passing only the declared
owner contract. The checked-in Flowchart contract is explicitly an `infrastructure-smoke` contract
with broad safety limits and cannot admit a candidate. A candidate unit must freeze tighter bounds
before collecting its adjacent A/B evidence. Use `bench.py memory` only when
this explicit cost is intended; no normal latency profile enables it automatically.

Run the full harness from a clean committed checkout for a durable baseline. Keep the JSON
report under `target/bench/` or attach it to the CI run. Link it from the dated decision
receipt with the source revision and executable digest.

## 7. Interpret schema-v2 evidence

Read the JSON artifact before the Markdown summary. Confirm that it retains:

- both runner recipes, revisions, locks, manifests, toolchains, targets, build commands, host state,
  and executable digests;
- two-sided corpus/fixture byte provenance and capability coverage;
- method, thresholds, logical-operation divisor, pair budgets, confidence method, and deterministic
  bootstrap settings;
- every ordered base/head A/A and fresh AB/BA pair;
- stability and order diagnostics, power-derived required count, paired one-sided relative and
  absolute bounds, and both regression and mirrored improvement classifications.

Interpret process exits with fixed precedence:

| Exit | Action |
| ---: | --- |
| `2` | Repair the evidence contract; there is no performance conclusion. |
| `1` | Treat the suite as a confirmed regression and investigate or revert the candidate. |
| `3` | Preserve the receipt and retest conditions; do not retain unproven candidate code. |
| `0` | Diagnostic completed, or confirmation established suite-wide non-regression. Inspect mirrored improvement fields before candidate admission. |

Candidate admission uses the mirrored improvement bounds, not exit `0`. Accept only when both the
relative and absolute improvement thresholds are confirmed and every mandatory non-performance gate
passes. Reject when improvement is disconfirmed or a mandatory gate fails. Keep an explicit queue
entry and next fixed budget only for a genuinely inconclusive hypothesis.

## 8. Store the receipt

- In-flight Markdown and JSON: `target/performance/` or `target/bench/`.
- Durable adjacent-candidate decision: a concise dated Markdown receipt under `docs/performance/`,
  with the schema-v2 JSON retained as a build artifact.
- Durable cross-renderer context: `docs/performance/renderer_comparison_YYYY-MM-DD.md`.

Never rewrite an old report's recipe to current feature names. Historical evidence must preserve the
exact capabilities, fixture hashes, tools, and revisions used when it was collected.

## Harness contract checks

```bash
python3 -m compileall -q tools/bench/bench.py tools/bench/merman_bench
python3 -m unittest discover -s tools/bench
node --test tools/bench/collectors/node_runner.test.mjs
python3 tools/bench/bench.py criterion-list
python3 tools/bench/bench.py memory --smoke --json-out target/bench/native-memory-smoke.json
python3 tools/bench/test_contracts.py --verify-smoke-report target/bench/native-memory-smoke.json
```
