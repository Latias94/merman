# Continuous Integration

Use pull-request CI for merge feedback, scheduled runs for broader coverage, and release preflight
for evidence tied to the artifacts being shipped. Put each check in the earliest owner that can
establish the claim. Repeat it at release time when the shipped artifact needs its own evidence.

## Workflow owners

| Responsibility | Source |
| --- | --- |
| Change selection, same-run owner jobs, and the merge gate | [CI](../../.github/workflows/ci.yml) and [planner](../../scripts/ci_plan.py) |
| Web packages and Playground browser qualification | [Pages](../../.github/workflows/pages.yml) |
| Deployment of the qualified Playground | [Pages deployment](../../.github/workflows/pages-deploy.yml) |
| Benchmark selection, comparative measurements, and receipts | [Performance](../../.github/workflows/performance.yml) |
| Rust dependency policy and advisory audit | [Security Audit](../../.github/workflows/security-audit.yml) |
| Seed replay and randomized discovery | [Fuzz](../../.github/workflows/fuzz.yml) |
| Shared Rust cache writes | [Update Rust Caches](../../.github/workflows/update-caches.yml) |
| Strict feature coverage and qualification of distributable artifacts | [Release Preflight](../../.github/workflows/release-preflight.yml) |

Release preflight qualifies an immutable source revision. Keep that revision and the qualifying
run with any artifact admission decision. Independent crate publication has its own gates and
recovery procedure. [Independent crate publication and recovery](../release/RELEASING.md#independent-crate-publication-and-recovery)

## Runner and compiler pins

Explicit OS labels make runner upgrades deliberate because a new image can change the system
libraries or SDK behind a passing check.

| Runner | Contract |
| --- | --- |
| `ubuntu-26.04`, `ubuntu-26.04-arm` | Ordinary Linux CI, release orchestration, and builds with a baseline set by a container or cross toolchain. |
| `ubuntu-24.04`, `ubuntu-24.04-arm` | Native GNU CLI/LSP and SDK artifacts that promise a glibc 2.39 baseline. Keep the build hosts and artifact compatibility checks aligned. Performance stays on `ubuntu-24.04` to preserve its benchmark baseline. |
| `windows-2025` | Pin the Windows image and its native build environment for Windows CI and packaging. |
| `macos-26`, `macos-26-intel` | Run Apple Silicon and Intel checks on their respective architectures when native execution is part of the evidence. |

Keep the official runner labels declared while the installed actionlint release still needs them.
[Actionlint runner configuration](../../.github/actionlint.yaml)

Development and ordinary CI and release builds track the compiler and components pinned in
[`rust-toolchain.toml`](../../rust-toolchain.toml). Keep workflow toolchain references aligned,
including action SHAs where the workflow uses them. The workspace MSRV is `workspace.package.rust-version`
in the [root Cargo manifest](../../Cargo.toml). Library code and compiler-floor checks honor that
floor when the development pin advances. Sanitizer-backed fuzzing uses its own pinned nightly.
[Fuzz toolchain](../../.github/workflows/fuzz.yml)

## Pull-request selection and host coverage

The planner classifies the base-to-head diff with explicit path rules. Unknown paths, shared
inputs with broad consumers, and unusable PR diffs select all owners and sub-lanes. A valid empty
diff selects none. Keep changed paths and selection reasons in the plan and pass bounded selectors
to downstream jobs. [CI planner](../../scripts/ci_plan.py)

`pr-gate` requires successful same-run results from every selected owner and each of its required
jobs. Only pull requests and merge queues publish that check name. To enforce it on `main`, the
GitHub ruleset must require pull requests, code-owner approval, and `pr-gate`, because a PR can
change the planner or workflow that produces the result. Confirm those settings in GitHub before
relying on enforcement. [CODEOWNERS](../../.github/CODEOWNERS)

When `core` is selected, Linux runs the full workspace suite. On PRs, `host_matrix` admits macOS
and Windows for host-sensitive changes or broad fallback plans. Selected core runs in the merge
queue and on pushes also include those hosts. Ordinary host jobs compile the workspace and run
focused native contracts for fonts, filesystem and process behavior, FFI, and stack safety. The
weekly and manual safety nets run the full workspace on all three hosts. Default manual dispatch
selects core and SVG parity. Dispatch with `all_owners=true` for full branch coverage.

## Shared Rust caches

**Update Rust Caches is the sole writer** for the shared pools. Consumers set `save-if: false`,
including release preflight when it uses those pools. A narrower job could otherwise save an
incomplete entry for a key shared with the warmer. The pools hold dependency artifacts. Keep
workspace crates, tool executables, and release outputs out of them.
[Cache pool definitions](../../.github/workflows/update-caches.yml)

Keep the compiler, target, profile, and relevant linker flags aligned with the warmer for each
pool. The Linux core pools share the `lld` configuration, and macOS and Windows normalize the
installed Rust toolchains so runner image updates do not fragment host cache keys. Use separate
pools for incompatible build inputs. Budget all pools against GitHub's **10 GiB** repository cache
eviction threshold and check sizes, hit rates, and eviction after changes warm on `main`.

## Binding and platform checks

The digest-pinned Swift **5.9.2** Linux container exercises compiler-version branches that a
newer compiler in Swift 5 language mode cannot reach. The temporary module map omits Darwin
imports while keeping the Swift sources and C declarations intact. This establishes portable
compiler compatibility. Claims about the older Apple SDK stack require evidence from the
matching Xcode and SDK on macOS. [Swift compiler smoke](../../.github/workflows/ci.yml)

Apple PR and merge-queue smoke uses the Apple Silicon macOS and iOS Simulator slices for installed
consumer execution. Broader platform and release runs qualify the full XCFramework, including the
iOS device build. A deployment-target setting establishes a build floor. Runtime evidence covers
the OS on which the consumer actually ran. Android PR and merge-queue smoke builds the x86_64
slice used by the emulator. Broader qualification also builds the arm64 device slice.

## Windows checkout paths

Keep each tracked repository-relative path at or below **160 UTF-16 code units**. Under the
traditional 260-unit Windows limit, that reserves 99 units for the checkout prefix, including its
final separator, and one for the terminating NUL. Cargo Git dependencies add their cache path
before the checkout and include tracked files excluded from published crate packages. The check
reads paths from the Git index, so stage renames before running it.
[Path length check](../../scripts/check_path_lengths.py)

## Shoal stress corpus

The Linux `shoal-stress` job is a required `core` result whenever the planner selects
`shoal_stress`, including changes to the corpus, its audit tools, and relevant Rust inputs.
The replay uses the candidate CLI and deterministic font measurement. The manifest owns case
inputs, width targets, budget witnesses, and minimum audit coverage.
[Shoal stress manifest](../../fixtures/_verification/shoal-stress/manifest.json)

Constrained replays at the 125,000-unit layout-work ceiling must emit byte-identical SVG to the
`trusted-native` render for the same case and font mode. Hard fit-width targets apply to the SVG
root `viewBox`. Best-effort targets record overflow and still require the SVG audit. The audit
also checks per-case coverage and the `S80a`/`S80b` node-count and viewport continuity witness.
CI retains `report.json` for seven days after a completed successful or failed audit.

For a local replay, set `SHOAL_OUTPUT_DIR` to a fresh output directory and run from the repository
root. For focused case selection or native font comparisons, see the
[Shoal aesthetic audit guide](../rendering/SHOAL_AESTHETIC_AUDIT.md).

```sh
cargo build --locked -p merman-cli --bin merman-cli \
  --no-default-features --features all-diagrams,layout-shoal,native-fonts
python3 -B tools/audit/run_shoal_stress_matrix.py \
  --cli "${CARGO_TARGET_DIR:-target}/debug/merman-cli" \
  --out-dir "$SHOAL_OUTPUT_DIR" --font-measurement deterministic
```

## Adding a check

1. Name the failure the check detects, the source or artifact it must inspect, and its expected
   wall-clock and runner-minute cost. Reuse the existing owner where it can make the assertion.
2. If routing changes, update the explicit path rules and selectors in [`scripts/ci_plan.py`](../../scripts/ci_plan.py)
   and cover affected and unaffected diffs in [`scripts/test_ci_plan.py`](../../scripts/test_ci_plan.py).
   Wire required jobs into the same-run gate in [CI](../../.github/workflows/ci.yml).
3. Run the planner tests and workflow checks locally. `actionlint` checks workflow syntax and
   expressions. Put ShellCheck on `PATH` or pass `-shellcheck <path>` to reproduce CI's shell
   diagnostics. `zizmor` checks workflow security.
4. Run `xtask verify-architecture` for workspace layering and dependency policy, and the
   [repository hygiene verifier](../../scripts/verify_repo_hygiene.py) for public privacy,
   relative Markdown links, and agent-doc commands.

```sh
python3 -B -m unittest scripts.test_ci_plan
cargo run --locked -p xtask -- verify-architecture
python3 scripts/verify_repo_hygiene.py
actionlint
zizmor --min-severity high .
```
