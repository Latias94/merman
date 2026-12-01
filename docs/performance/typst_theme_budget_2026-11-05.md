# Typst Mermaid 12.3 and theme budget

The maintainer authorized a size-budget increase for reasonable capability growth on 2026-11-05. Only `typst-wasm` is reassessed. Each ceiling remains its measured value plus 3%, rounded upward to 1,000 bytes; optimizer settings, compression settings and all five Web budgets are unchanged.

## Measurement and ceilings

The baseline is the Linux measurement from [PR 277 CI run 41986465583](https://github.com/Latias94/merman/actions/runs/41986465583/job/127108376363), using Rust 1.95.0, Binaryen 133 and wasm-tools 1.261.0. Its tested merge is `f0330f6732b309d239f3765fb715c83b90e765c0`, combining PR head `99c466b76ccf9fd439960db61573f3456f3c88ec` with main `0649021aa9bca54add6911b3551d4228943c0987`.

| Metric | Previous ceiling | Linux measurement | New ceiling | Local repaired-source control |
| --- | ---: | ---: | ---: | ---: |
| Raw bytes | 20,729,000 | 20,979,113 | 21,609,000 | 20,978,154 |
| Stripped bytes | 12,663,000 | 12,793,758 | 13,178,000 | 12,792,986 |
| Gzip bytes | 4,801,000 | 4,849,760 | 4,996,000 | 4,848,633 |
| Brotli bytes | 3,543,000 | 3,588,751 | 3,697,000 | 3,589,934 |

The local control uses macOS ARM64, the same Rust/Binaryen/wasm-tools versions and repaired source `dfd0d8e98`. Its production-input digest is `698e46738ee429fb8c5635603221e2e6445724c0d1b45183ce735e3cce7e56ae`; its raw WASM SHA-256 is `474af02b46a0c892c8581b540379087982107d71693d7019c7e78ed7909cef45` and its final stripped WASM SHA-256 is `5012c7019edf0c0b5ca301542c0be3c3e035579cf9bb7c46bf34bf763ce91468`. The control fits every new ceiling. It is a separate artifact, not a replacement for the Linux measurement.

Both use the descriptor-owned `publish` recipe: `all-diagrams,analysis,layout-cytoscape,layout-elk,svg`, defaults off, target `wasm32-unknown-unknown`, Cargo profile `wasm-size`, Binaryen `-Oz` and `wasm-tools strip --all`. The existing size owner applies gzip best and Brotli quality 11/window 22 to the final stripped artifact. There is no additional platform margin or cross-metric offset.

## Why the growth is accepted

Compared with the [previous Typst measurement](semantic_wasm_budget_2026-10-25.md), the Linux artifact grows by approximately 4.1%–4.3% across the four metrics. That historical comparison includes intervening changes; it does not isolate this PR's cost or establish an equal-capability performance regression.

The current source adds Mermaid 12.3 Flowchart Step behavior, nine BPMN shapes and ELK 0.12 behavior, together with core theme paint and typography consumers across the 34 logical diagram families. The [Mermaid migration](../migrations/mermaid-12-3.md) and [theme coverage](../rendering/diagram-theme-coverage.md) describe the new behavior and its limits. Relevant production owners include `crates/merman-render/src/flowchart/bpmn.rs`, `crates/merman-render/src/svg/parity/flowchart/step.rs`, the family theme adapters and `crates/merman-elk-layered`.

The PR retains its base's `Cargo.lock`, Typst dependency recipe, Cargo optimization profile and artifact descriptors. Growth therefore includes additional reachable implementation under the existing complete-product recipe, rather than a newly included package or changed compression policy. Exact byte attribution to individual functions was not isolated. Supporting the added behavior is accepted; no capability, validation, cancellation or evidence check is removed to meet the budget.

## Verification and reproduction

The repaired-source package build passes all four ceilings, validates the plugin exports and shared theme vectors (`support=28`, `materialization=2`, `errors=3`), and installs the versioned package. Real Typst smoke compiles 23 fixtures and verifies nine expected failures with Typst 0.15.1 and the same verified WASM. Local generated artifacts and their manifest remain under `target/typst-wasm-artifacts/publish`; the manifest owns the complete input-file and toolchain fingerprints.

```text
cargo run --locked -p xtask -- build-typst-package --profile publish --budget-file docs/release/WASM_SIZE_BUDGETS.json
cargo run --locked -p xtask -- typst-package-smoke --profile publish --skip-wasm-build --typst <typst-binary>
```

The original Linux job remains failed at the previous budget. The repaired commit requires its own CI results. This reassessment establishes artifact-size acceptance only; it makes no latency or memory claim.

## Theme layering reassessment, 2026-11-10

[PR 295](https://github.com/Latias94/merman/pull/295) separates body depth from foreground
surfaces and corrects themed drawing order and label contrast. Only the insufficient
`typst-wasm.max_brotli_bytes` ceiling is reassessed, from 3,697,000 to 3,810,000 bytes.
The raw, stripped and gzip ceilings remain 26,285,000, 13,178,000 and 4,996,000 bytes.
Web and Playground use size reports without ceilings under the current owner policy.

The direct control is the successful Typst job on exact main
`2f677e45db5d2e71211a19c22907cd09770d71bf`,
[run 42739958865 / job 129579356844](https://github.com/Latias94/merman/actions/runs/42739958865/job/129579356844).
The PR measurement is from head `fed8a37e8503bed3cc127a9196823d8fedb8eeac`,
[run 42744386013 / job 129597526440](https://github.com/Latias94/merman/actions/runs/42744386013/job/129597526440).
Its tested merge `14ac0a29b7c1f4cf5b15c93cfdbde24eb87aad8d` has the same Git tree
as that head. Both runs use Rust 1.99.1, Binaryen 133 and wasm-tools 1.263.0 on the
same Ubuntu runner image, `20261101.360.1`.

| Metric | Exact main | PR head | Increase | Retained or accepted ceiling |
| --- | ---: | ---: | ---: | ---: |
| Raw bytes | 26,202,486 | 26,224,165 | 21,679 | 26,285,000 |
| Stripped bytes | 13,109,819 | 13,121,188 | 11,369 | 13,178,000 |
| Gzip bytes | 4,959,380 | 4,963,377 | 3,997 | 4,996,000 |
| Brotli bytes | 3,695,942 | 3,698,682 | 2,740 | 3,810,000 |

All four increases are below 0.09%. Main already had only 1,058 bytes of Brotli
headroom, so the PR's 2,740-byte increase exceeds the old ceiling by 1,682 bytes.
The replacement applies the existing rule to that one metric:

```text
((3698682 * 103 + 99999) // 100000) * 1000 = 3810000
```

The feature recipe, dependency lockfile, artifact descriptor, Cargo profile,
optimizer arguments and compression implementation are identical between these
two revisions. The source reuses existing body-shape emitters to paint independent
depth and face layers for Flowchart, State, Sequence and Usecase. Architecture and
Sankey correct drawing order; Treemap chooses label contrast after final cell paint.
These are reachable correctness changes, without function-level binary attribution.
No measured redundancy justifies removing behavior to recover the small excess.

The main control passes the compatibility consumer with Typst 0.15.0. The PR's
17 defaults-off and 42 complete-recipe plugin tests and exact dependency closure
pass, but its old-budget failure occurs before package validation and Typst 0.15.1
smoke. Those later checks must pass on the repaired source. The decision retains
all four independent size gates, supported capabilities and functional checks;
it makes no latency, memory or release-qualification claim.

## Editable art preset reassessment, 2026-11-11

The development source adds the canonical Paper Cut, Carbon Copy and Pop Art recipes to the
built-in catalog, preserves their full editable documents, and admits an explicit finite Typst
layout-work override. The shared shadow writer also lowers eligible opaque sRGB stages without
changing their compositing. These additions retain the descriptor-owned Typst capability recipe,
dependency lockfile, Cargo profile, optimizer arguments and compression implementation.

The local Windows x86-64 measurement uses Rust 1.99.1, Binaryen 133 and wasm-tools 1.252.0.
Linux CI owns its pinned-toolchain measurement with wasm-tools 1.263.0. The input fingerprint is
`142848e41c5c0050a88f605d17699b756a1a7789dc9e8c58cf1cf66334a56f4e`;
the raw artifact SHA-256 is
`0d919e66e15b60a411a57b19a97631cf20157ff0d40b1495f5eec21c6ed762bf`,
and the final stripped SHA-256 is
`80c621623e54ccc998d7191dab6c694f32e529211b179149b7a43b03f26e1a54`.
The generated artifact manifest retains the complete production-input and tool fingerprints.

| Metric | Previous ceiling | Windows measurement | Selected ceiling |
| --- | ---: | ---: | ---: |
| Raw bytes | 26,285,000 | 26,342,354 | 27,133,000 |
| Stripped bytes | 13,178,000 | 13,237,183 | 13,635,000 |
| Gzip bytes | 4,996,000 | 4,990,645 | 4,996,000 |
| Brotli bytes | 3,810,000 | 3,721,820 | 3,810,000 |

Only the insufficient raw and stripped ceilings change, using the existing 3% rule:

```text
((26342354 * 103 + 99999) // 100000) * 1000 = 27133000
((13237183 * 103 + 99999) // 100000) * 1000 = 13635000
```

The old ceilings reject this artifact by 57,354 raw bytes and 59,183 stripped bytes. Compression
still fits both existing ceilings. This measurement includes the intervening source changes
since the historical controls above; individual functions and recipes were not isolated for
binary attribution. All four independent gates and the complete plugin/package smoke remain
required. The matching-source functional checks are recorded with the PR; this reassessment
establishes size acceptance without making a latency, memory or release-publication claim.

## Configuration ownership reassessment, 2026-11-11

[PR 302's Typst job](https://github.com/Latias94/merman/actions/runs/42999583348/job/130452570314)
measures head `2e05fdaaf820b1fa95a27833047007e9f059aa14` through tested merge
`b188aacf76a4141ef8ab48fe24958d2277be2734`, with main
`d265db7ed0ac2aad4941b53b896b9c90381442cb`. The Linux recipe uses Rust 1.99.1,
Binaryen 133 and wasm-tools 1.263.0 with the unchanged complete publish capability set,
Cargo profile, optimizer arguments and compression settings.

| Metric | Linux measurement | Previous ceiling | Selected ceiling |
| --- | ---: | ---: | ---: |
| Raw bytes | 26,365,651 | 27,133,000 | 27,133,000 |
| Stripped bytes | 13,244,374 | 13,635,000 | 13,635,000 |
| Gzip bytes | 4,997,611 | 4,996,000 | 5,148,000 |
| Brotli bytes | 3,726,020 | 3,810,000 | 3,810,000 |

Only gzip exceeds its prior ceiling, by 1,611 bytes. The existing metric-specific rule gives
`((4997611 * 103 + 99999) // 100000) * 1000 = 5148000`. The other three ceilings remain
unchanged. The source adds selected paint-source ownership across diagram families; the
follow-up also repairs typography, width, radius and opacity selection and its terminal evidence.
This observation includes intervening source changes and does not isolate their binary costs.
No equivalent redundancy has been established that would justify removing behavior, diagnostics
or capabilities to recover the small excess.

The recorded Linux job fails before package validation and real Typst smoke. The corrected
source must pass those owners and all four size checks independently. This is acceptance of
bounded implementation growth under the existing policy, without a size-optimization, latency,
memory or release-qualification claim.

The final-source Windows 11 x86-64 control uses Rust 1.99.1, Binaryen 133 and wasm-tools
1.263.0, with two Cargo build jobs and `BINARYEN_CORES=2`. Its 1,541 production input files
have the fingerprint `a99d592222e70d218c7b0d3b96376c2c679979c8586a29e5fe1ec9fca8505688`.
The raw artifact SHA-256 is
`639980b613b0b88813f6ffee3edab405d7b205a75ef3566f2c9700b48af64d34`, and the final
stripped artifact SHA-256 is
`189b9e3aaf209aa0ce098052093739f38ad25e7b1724c5fd6b62044e8cc67837`.
The generated manifest retains the complete source and tool fingerprints. Host and source
differences prevent binary cost attribution between this control and the Linux job above.

| Metric | Final-source Windows measurement | Selected ceiling |
| --- | ---: | ---: |
| Raw bytes | 26,360,290 | 27,133,000 |
| Stripped bytes | 13,251,634 | 13,635,000 |
| Gzip bytes | 4,997,736 | 5,148,000 |
| Brotli bytes | 3,727,226 | 3,810,000 |

All four gates pass. The final gzip measurement also yields 5,148,000 under the existing
3% rule. Matching-source plugin tests pass both defaults-off (18 tests) and the complete
capability recipe (47 tests). The package validates its exports and shared theme vectors
(`support=32`, `materialization=2`, `errors=3`); real Typst 0.15.1 smoke compiles 24 fixtures
and verifies 13 expected failures with the same source-verified WASM.

## Native Theme v2 reassessment, 2026-11-24

The `publish` recipe on Windows x86-64 used Rust 1.100.0, Binaryen 133 and
wasm-tools 1.252.0. Binaryen still runs `-Oz` and now limits the combined size of
inlined functions to 32,768 bytes. This avoids a Wasmi 1.0.9 branch translation
panic observed with the default inlining limit in Typst 0.15.0 and 0.15.1.

| Metric | Measured bytes | Previous ceiling | New ceiling |
| --- | ---: | ---: | ---: |
| Raw | 21,148,329 | 27,133,000 | 21,783,000 |
| Stripped | 11,119,105 | 13,635,000 | 11,453,000 |
| Gzip | 4,211,862 | 5,148,000 | 4,339,000 |
| Brotli | 3,149,734 | 3,810,000 | 3,245,000 |

Each ceiling keeps the existing 3% margin and rounds upward to 1,000 bytes.
Typst 0.15.0 and 0.15.1 each compiled 25 fixtures and matched nine expected
diagnostics with the optimized artifact. [Theme v2 coverage](../rendering/diagram-theme-coverage.md)

## Render foundation refactor, 2026-11-26

[PR 374's Linux Typst job](https://github.com/Latias94/merman/actions/runs/45809427989)
measured the full `publish` recipe at head `7e2f0c9105241c0e5ae0695efe8fc7270b0eba4e`.

| Metric | Linux measurement | Previous ceiling | Selected ceiling |
| --- | ---: | ---: | ---: |
| Raw | 21,783,707 | 21,783,000 | 22,000,000 |
| Stripped | 11,252,837 | 11,453,000 | 11,453,000 |
| Gzip | 4,303,315 | 4,339,000 | 4,339,000 |
| Brotli | 3,201,276 | 3,245,000 | 3,245,000 |

The raw artifact exceeded its ceiling by 707 bytes. The new ceiling leaves approximately 1%
headroom over that measurement while leaving every final-artifact limit unchanged. The job
stopped at the raw budget check, so these measurements do not establish package smoke or a
size optimization.

## Sequence and Pie crate split, 2026-11-27

[PR 377's Linux Typst job](https://github.com/Latias94/merman/actions/runs/45907472807/job/140207861709)
measured the same `publish` recipe at head `4ce1199f1181371c799379fce6e919085d25b8d9`.

| Metric | Linux measurement | Previous ceiling | Selected ceiling |
| --- | ---: | ---: | ---: |
| Raw | 22,006,870 | 22,000,000 | 22,668,000 |
| Stripped | 11,293,527 | 11,453,000 | 11,453,000 |
| Gzip | 4,330,863 | 4,339,000 | 4,339,000 |
| Brotli | 3,214,678 | 3,245,000 | 3,245,000 |

The raw ceiling restores the 3% margin, rounded upward to 1,000 bytes. All three
published-artifact measurements fit their existing ceilings. The job stopped before
running the Typst package smoke tests.

## Vertical family crate split, 2026-11-27

[PR 378's Linux Typst job](https://github.com/Latias94/merman/actions/runs/45919546699/job/140246838265)
measured the same `publish` recipe at head `b337847baa207c365e0bf7094b8dbec3f703ee73`.
It used Rust 1.100.0, Binaryen 133 and wasm-tools 1.263.0.

| Metric | Linux measurement | Previous ceiling | Selected ceiling |
| --- | ---: | ---: | ---: |
| Raw | 22,192,403 | 22,668,000 | 22,668,000 |
| Stripped | 11,335,157 | 11,453,000 | 11,676,000 |
| Gzip | 4,353,990 | 4,339,000 | 4,485,000 |
| Brotli | 3,221,232 | 3,245,000 | 3,318,000 |

Gzip exceeded its ceiling by 14,990 bytes. The old stripped and Brotli ceilings
left 117,843 and 23,768 bytes of headroom. Apply the existing 3% margin and
1,000-byte rounding rule to all three published-artifact metrics for the remaining
crate moves. The raw ceiling already leaves 475,597 bytes of headroom.
The recorded job stopped at the budget check. The updated head still needs the
complete package validation and Typst runtime smoke.

## Requirement and ZenUML crate split, 2026-11-27

[PR 380's Linux Typst job](https://github.com/Latias94/merman/actions/runs/45949675423/job/140342664225)
measured the `publish` recipe at head `ae2ed422fba36d2705ec4bf3e1938b39cae502cc`.

| Metric | Linux measurement | Previous ceiling | Selected ceiling |
| --- | ---: | ---: | ---: |
| Raw | 22,795,991 | 22,668,000 | 24,000,000 |
| Stripped | 11,469,798 | 11,676,000 | 11,676,000 |
| Gzip | 4,442,545 | 4,485,000 | 4,485,000 |
| Brotli | 3,252,383 | 3,318,000 | 3,318,000 |

The raw ceiling provides 1,204,009 bytes of staging headroom for the remaining vertical
crate moves. The recorded job exceeded its raw ceiling and stopped before package validation
and real Typst smoke. The publish workflow checks all four sizes and then runs the package and
runtime checks on the updated source.

## Shoal audit follow-up, 2026-11-28

[PR 384's initial Linux Typst job](https://github.com/Latias94/merman/actions/runs/46041992692/job/140652327103)
measured 4,490,588 gzip bytes at `47366d365`, 5,588 bytes above the publish budget.
The Typst producer now runs Binaryen `-Oz --converge`, which repeats the size passes while the
module shrinks. The package keeps its existing Wasm feature set, inline-size guard, compression
settings, and all four ceilings.

The M4 Pro control used Rust 1.100.0, Binaryen 133, and wasm-tools 1.263.0. Both measurements
started from the same compiled module, SHA-256
`20688b62076b8bd956745e5a59e886b60669522e1926efd6e492871e09b79b7f`.

| Metric | `-Oz` | `-Oz --converge` | Ceiling |
| --- | ---: | ---: | ---: |
| Raw bytes | 23,239,831 | 23,239,831 | 24,000,000 |
| Stripped bytes | 11,519,837 | 11,510,790 | 11,676,000 |
| Gzip bytes | 4,487,793 | 4,471,229 | 4,485,000 |
| Brotli bytes | 3,273,140 | 3,259,588 | 3,318,000 |

The optimized artifact passed package validation. Typst 0.15.1 compiled all 25 smoke fixtures
and produced the nine expected failure diagnostics. Linux CI verifies the same recipe on its
own module. The measurements cover artifact size only.

## Mermaid layout integration, 2026-11-28

The Linux Typst publish recipe produced the following sizes at `f75f1e960`. The
three published-artifact ceilings use 3% headroom, rounded up to 1,000 bytes.
[PR 385 Typst job](https://github.com/Latias94/merman/actions/runs/46087388251/job/140800155737)

| Metric | Linux measurement | Previous ceiling | Selected ceiling |
| --- | ---: | ---: | ---: |
| Raw | 23,395,531 | 24,000,000 | 24,000,000 |
| Stripped | 11,607,733 | 11,676,000 | 11,956,000 |
| Gzip | 4,509,235 | 4,485,000 | 4,645,000 |
| Brotli | 3,284,952 | 3,318,000 | 3,384,000 |

The job completed artifact optimization and reached the size gate before the
package verification and runtime smoke. The publish recipe keeps the existing
feature set and compression settings.

## Non-math XML and renderer ownership refactors, 2026-11-29

A local Linux publish build at `a76770d06357530fd320c9aeab3ebb51a0c56af7` used Rust
1.100.0, Binaryen 133, and wasm-tools 1.263.0. Its production dependency closure
and all four size checks passed under the existing budgets.

| Metric | Linux measurement | Ceiling |
| --- | ---: | ---: |
| Raw | 23,657,055 | 24,000,000 |
| Stripped | 11,688,140 | 11,956,000 |
| Gzip | 4,541,782 | 4,645,000 |
| Brotli | 3,306,085 | 3,384,000 |

The final artifact has SHA-256
`507c0790c5e3fd2ebad820e8d3fd4b5c8f8c75ffdcd450686e73e560a7460592`.
Typst 0.15.1 compiled all 25 smoke fixtures and produced the nine expected
failure diagnostics. Typst 0.15.0 compiled its 12 supported smoke fixtures and
produced the same nine expected diagnostics.

The function-names subsection accounted for 9,414,086 raw bytes (39.79%). It is
removed by the publish strip step, so that figure does not measure its effect
on compressed publication sizes. The measurements above do not change the budgets.

## Renderer ownership closeout, 2026-11-29

The Linux `typst-package` job built the publish artifact at
`b836e4c0ede00236b9218bc7dc1a5453e3bdb646`. The exact dependency closure and
all four size checks passed. Typst 0.15.1 compiled 25 fixtures and returned the
nine expected diagnostics. [PR 399 Typst job](https://github.com/Latias94/merman/actions/runs/46253119709/job/141315724563)

| Metric | Linux measurement | Ceiling |
| --- | ---: | ---: |
| Raw | 23,612,594 | 24,000,000 |
| Stripped | 11,663,202 | 11,956,000 |
| Gzip | 4,546,380 | 4,645,000 |
| Brotli | 3,310,965 | 3,384,000 |

## Rendering admission hardening, 2026-11-30

The Linux publish build at `17c8c758ba570d9df9f2c3f7683151a61f309889` reached the
size gate. The raw module was 2,932 bytes over its staging ceiling. The revised
raw ceiling leaves 247,068 bytes above this build for the hardening follow-up.
[PR 435 Typst job](https://github.com/Latias94/merman/actions/runs/46401333777/job/141798728371)

| Metric | Linux measurement | Selected ceiling |
| --- | ---: | ---: |
| Raw | 24,002,932 | 24,250,000 |
| Stripped | 11,866,814 | 11,956,000 |
| Gzip | 4,639,147 | 4,645,000 |
| Brotli | 3,377,771 | 3,384,000 |

The three published-artifact ceilings and optimizer recipe remain in effect.
The recorded build stopped before package validation and runtime smoke.

## Typst optimizer inlining bound, 2026-12-01

The [Linux publish job](https://github.com/Latias94/merman/actions/runs/46467293796/job/142022745781)
measured 4,653,359 gzip bytes and 3,389,560 Brotli bytes. Typst packaging now caps
Binaryen's combined inlined function size at 16,384, down from 32,768. The publish
recipe retains the same feature profile and four size ceilings. With Rust 1.100.0
and Binaryen 133, the macOS build passed the size gate. Typst 0.15.1 compiled
25 fixtures and returned the eleven expected diagnostics.

| Metric | macOS measurement | Ceiling |
| --- | ---: | ---: |
| Raw | 24,068,954 | 24,250,000 |
| Stripped | 11,895,677 | 11,956,000 |
| Gzip | 4,639,428 | 4,645,000 |
| Brotli | 3,373,155 | 3,384,000 |

### Flowchart paint feature boundary

The publish profile disables `canonical-edge-paint`. Gate Flowchart's canonical
node paint collection at that feature boundary so the publish artifact omits its
geometry scanner and stroke expansion. Limit Binaryen's combined inlining size
to 4,096 to meet the compressed budgets. A macOS publish build with Rust 1.100.0,
Binaryen 133, and wasm-tools 1.263.0 measured the following.

| Metric | macOS PR baseline | macOS candidate | Ceiling |
| --- | ---: | ---: | ---: |
| Raw | 24,198,475 | 24,150,401 | 24,250,000 |
| Stripped | 11,960,256 | 11,938,370 | 11,956,000 |
| Gzip | 4,665,254 | 4,614,625 | 4,645,000 |
| Brotli | 3,392,454 | 3,338,266 | 3,384,000 |
