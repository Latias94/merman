# Releasing

Freeze the source and pass [Release Preflight](#release-preflight) before publishing. Push
`v<version>` for CLI/LSP and workspace crates, then invoke the selected publication owners.
For main-line Flutter, wait for the public workspace Release before pushing `flutter-v<version>`.

For a stable workspace release, start with the previous stable release's public assets, registry
packages, and target coverage. Apply the maintainer's selected scope. Record each surface, owner,
destination, and expected inventory in [Publish Order](PUBLISH_ORDER.md). Mark deliberate exclusions
`deferred` with the last verified version or unknown availability. Track preparation, frozen
artifact and producing run/attempt, submission, acceptance, and public availability. Preflight
qualifies a candidate. Complete delivery requires independent readback of the exact public bytes
or registry version. Use the [host installation guide](PREBUILT_PRODUCTS.md#published-versions)
for verified channel versions and [earlier publication records](PUBLISH_ORDER.md#earlier-publication-records)
for historical exceptions and receipts.

## Maintenance branches

- Backport compatible fixes, security fixes, and necessary packaging or documentation changes to
  `release/0.9.x`. Prefer main-first fixes with regression tests, adapt them to the maintenance APIs,
  and forward-port maintenance-only fixes when they affect `main`.
- Preserve Mermaid 12.1.0, the Presentation API, Options JSON schema 2, and published integration
  contracts. Compiled themes, baseline upgrades, and new features belong on `main`. The authorized
  #242/#243 exception adds native C and WASI SDK delivery with per-profile preflight and actual host
  qualification. Retain the existing ABI prefixes, codec discovery, resource policy, and legacy
  constrained math admission.
- Freeze each candidate to a full 40-character commit SHA and qualify that SHA and version before
  tagging. Keep every published tag immutable. The maintenance branch can advance independently.
- Use the maintenance line's workflows and products, including its original Flutter tag trigger.
  Preserve historical `flutter-v<version>` tags, Releases, and download URLs. Recover those versions
  using their tagged workflows and documentation. Both lines use the same pub.dev publisher pattern.

## Contract version baseline

Use the latest published API, ABI, or serialized format as the baseline, including prereleases and
separately distributed artifacts. Start a new unpublished contract at version 1. Consolidate
unreleased incompatible changes into one next contract version, and regenerate and verify matching
bindings together. Check the owning registry, tag, and distributed artifacts before reusing any
candidate version. Identify unpublished builds by source and digest. Preserve historical evidence
revisions and migration batch IDs. Package versions follow SemVer independently. A version with no
prerelease suffix is stable, including `0.x`. Supported prerelease channels are `alpha`, `beta`, and `rc`.

## Release Workflows

Workflow definitions are in [`.github/workflows`](../../.github/workflows). The table describes `main`.

| Workflow | Trigger | Output or publication |
| --- | --- | --- |
| `release-preflight.yml` | Manual | Read-only qualification and Actions evidence |
| `build-flutter.yml` | Reusable | Read-only native assets and thin facade builder |
| `release-sdk.yml` | Manual or reusable | Qualified native C/WASI archives in Actions |
| `release-sdk-publish.yml` | Manual | Attaches frozen, tag-matched SDK archives to the existing workspace Release |
| `release.yml` | `v*` tag push or manual recovery | Creates the primary GitHub Release with CLI and standalone LSP assets |
| `release-crates.yml` | `v*` tag push or manual dispatch | Workspace-coupled crates on crates.io |
| `release-independent-crate.yml` | Manual | One exact `fonttide`, `roughr-merman`, or renderer fork version on crates.io |
| `release-yank-crates.yml` | Manual incident operation | Yanks selected workspace-coupled versions on crates.io |
| `release-tree-sitter-mermaid.yml` | Manual, publication from `tree-sitter-mermaid-v<version>` | `publish=true` for crates.io and npm. Add `publish_github_release=true` for standalone source/WASM assets. |
| `release-apple.yml` | Manual | Actions candidates by default. `publish=true` attaches seven assets to the workspace Release. |
| `release-python.yml` | Manual | Actions candidates by default. `publish=true` attaches five wheels. Add `publish_to_pypi=true` for PyPI. |
| `release-android.yml` | Manual | Actions candidates by default. `publish=true` attaches AAR and Maven assets. `prepare_central_bundle=true` prepares a signed handoff. |
| `release-flutter.yml` | `flutter-v*` tag push or manual dispatch | Tag publication attaches eleven native archives to the workspace Release, then publishes the thin facade to pub.dev. Manual defaults to `publish=false`. |
| `release-web.yml` / `release-node.yml` | Manual | Actions candidates by default. `publish_to_npm=true` publishes the respective lockstep group. |
| `release-cli-container.yml` | Manual, existing stable Release | GHCR CLI images from verified release archives |
| `release-cli-registries.yml` | Manual, existing stable Release | Validated WinGet/Scoop candidates in Actions |
| `vscode-extension.yml` | Manual or reusable | Platform VSIX artifacts in Actions |
| `homebrew.yml` | Scheduled or manual | Checks the published Homebrew/core formula |

`merman-bindings-core`, `merman-ffi`, `merman-uniffi`, and `merman-wasm` belong to the coupled
Cargo graph. `merman-android-jni` is private (`publish = false`) and ships through the AAR.
Each platform artifact needs its own owner run and public readback. The VSIX and Typst wrapper
use independent versions and record the bundled workspace runtime in provenance.

## Required Credentials

| Surface | Setup |
| --- | --- |
| crates.io | Register each crate's Trusted Publisher for `Latias94/merman`, environment `crates.io`, and its workflow filename. `release-crates.yml` owns coupled crates, including `merman-unicode-linebreak`. `release-independent-crate.yml` owns `fonttide`, `roughr-merman`, and the four renderer forks. `release-tree-sitter-mermaid.yml` owns the grammar crate. |
| crates.io incident yank | Dedicated `CARGO_REGISTRY_YANK_TOKEN` secret with yank permission in `crates.io`. Authorize the incident separately and dispatch with `release_tag`, comma-separated `packages`, and `reason`. |
| npm | Register every admitted `@mermanjs/*` package for `Latias94/merman`, environment `npm`, and its owner (`release-web.yml`, `release-node.yml`, or `release-tree-sitter-mermaid.yml`). Grant direct `npm publish` permission. |
| PyPI | Existing `merman` project, Trusted Publisher `Latias94/merman`, `release-python.yml`, environment `pypi`. Use a Pending Publisher before the first trusted upload of a new project name. |
| pub.dev | Enable automated publishing for `merman`, `Latias94/merman`, environment `pub.dev`, tag pattern `flutter-v{{version}}`. Keep the pattern on both release lines. The settings have no workflow-filename field. |
| GitHub Release and Apple | Actions `GITHUB_TOKEN` with `contents: write` in `github-release`; public SwiftPM Git installation also requires operator write/tag access to the selected delivery repository. |
| Android Central | In `maven-central`, set variables `ANDROID_MAVEN_VERIFIED_GROUP` and `ANDROID_MAVEN_SIGNING_KEY_ID`, and secrets `ANDROID_MAVEN_SIGNING_KEY` and `ANDROID_MAVEN_SIGNING_PASSWORD`. Portal submission requires an authorized operator for the verified namespace. |
| GHCR | Actions `GITHUB_TOKEN` with `packages: write` and repository access to `ghcr.io/latias94/merman-cli`. The workflow publishes versioned AMD64/ARM64 images and their index. |
| External channels | Use each upstream's submission and review process. Homebrew, Scoop, and WinGet need no Trusted Publisher binding. Marketplace/Open VSX publication would require a separate publisher and VSIX provenance verification. VS Code Marketplace would use `VSCE_PAT`. |

Configure reviewers on protected publication environments where approval is required. Keep build
jobs credential-free. Existing Trusted Publisher bindings carry across versions with the same
package, repository, workflow, and environment. For manual Flutter publication, separately enable
and verify the live pub.dev `workflow_dispatch` event, then dispatch on `refs/tags/flutter-v<version>`.
A branch dispatch cannot acquire tag identity through checkout. Build-only runs need no change
to pub.dev settings. A new pub.dev package needs its own automated-publishing setup.

**First crates.io upload.** Inspect the publish plan for new names. Bootstrap in dependency order
with a maintainer API token from the exact reviewed checkout. Preserve line endings and verify
each accepted checksum in the API and sparse index. Register each new name's Trusted Publisher
before later automated uploads. The workspace owner obtains fresh OIDC credentials at upload time.
Use the [fork bootstrap procedure](#svg-and-pdf-implementation-crates) for new renderer packages.

**First npm upload.** Each new name needs a maintainer's 2FA-protected bootstrap from the verified
workflow tarball. Keep bootstrap tokens out of Actions. Manual versions have no npm provenance,
and later OIDC publishes cannot add it retroactively. Existing names keep their bindings. A new
binding expires unless it completes a trusted publish within two days. Recreate an expired binding
before recovery. [npm Trusted Publisher expiry](https://docs.npmjs.com/trusted-publishers/#trusted-publisher-configuration-expiry)

- Web publishes `@mermanjs/web`, `web-analysis`, `web-editor`, `web-ascii`, and `web-render` under
  the `@mermanjs` scope. Experimental Node publishes `@mermanjs/node`, `@mermanjs/node-wasm`,
  and seven native packages for macOS ARM64/x64, Linux ARM64/x64 GNU and musl, and Windows x64 MSVC.
  Publish in manifest order with the root package last. The grammar uses its own scoped name and
  publisher. [Tree-sitter publication and retry](TREE_SITTER_MERMAID.md#publication-and-retry)
- Prefer holding a `publish_to_npm=true` run at an actually configured environment approval.
  Verify that run's artifact, manually bootstrap only new names under the final tag, configure
  OIDC, and approve the original job. If the publisher stopped at bootstrap preflight instead,
  use the same artifact and rerun only the failed publisher after proving the upload step never ran.
- With a build-only candidate and no approval hold, manually publish and reconcile the **entire**
  frozen group in manifest order under the final tag. Retain its artifact and configure OIDC for
  the next version. Build-only runs lack publishing history and cross-run recovery can only observe.
- Normal runs use direct trusted publication with automatic provenance. Keep persistent npm tokens,
  manual provenance flags, and source or artifact script execution out of credentialed jobs.
  Reconcile each tarball's integrity and full dist-tag map. The workflow publishes directly under
  `alpha`, `beta`, `rc`, or `latest`. A conflicting tag requires a separately authorized correction.

## Version Checklist

1. Use `[workspace.package].version` in `Cargo.toml` as the workspace authority. Keep an unversioned
   `[Unreleased]` entry until the maintainer selects a version. Run `set` at the root of a clean,
   exclusive Git linked worktree with no untracked files and the npm version pinned in
   `playground/package.json`. The projection updates manifests and locks transactionally.
   After a preparation failure, fix the reported cause and rerun without copying partial outputs.
   After a maintenance release, project the published version back onto `main`, copy the dated
   notes below `[Unreleased]`, and retain pending development changes.

   ```sh
   python3 scripts/release-version.py set --version "$VERSION"
   python3 scripts/release-version.py
   python3 tools/publish.py --list-crates-io-packages
   ```

2. Check independent crate source changes against the release baseline using
   `scripts/verify-independent-crate-version-bumps.py --base-ref "$BASE_TAG"`. Publish required
   independent versions in dependency order, update workspace minimums and locks, and regenerate
   parser/WASM metadata when applicable. Coupled prerelease Cargo requirements are exact. Stable
   requirements are compatible except for the packages listed under
   `workspace.metadata.merman-release.exact-version-packages`.

3. Refresh versioned CLI assets, the Playground catalog, legal material, committed Rustdoc
   fragments, and the [scenario tiers](../integrations/SCENARIO_TIERS.md) receipt (full run without
   skip flags using a dedicated external `CARGO_TARGET_DIR`, `CARGO_INCREMENTAL=0`,
   `wasm32-unknown-unknown`, `wasm-bindgen`, `wasm-opt`, gzip, Brotli, and Node). When the lock
   changes, refresh its recorded SHA-256 in current native-memory contracts under
   `docs/performance/contracts/` and update governed workspace dependency paths in
   `docs/security/RUSTSEC_EXCEPTIONS.json`. Preserve measurement history and advisory policy.

   ```sh
   python3 scripts/generate_cli_assets.py --write
   python3 scripts/generate_cli_assets.py --check
   cargo run -p xtask --features render-parity -- gen-playground-example-catalog
   cargo run -p xtask --features render-parity -- verify-playground-example-catalog
   python3 scripts/generate-rust-license-report.py --write
   python3 scripts/sync-release-legal-materials.py --write
   python3 scripts/sync-release-legal-materials.py --check
   python3 scripts/verify_crate_package_legal_materials.py
   cargo run --locked -p merman-cli -- rustdoc build --config crates/merman/merman-rustdoc.toml
   cargo run --locked -p merman-cli -- rustdoc check --config crates/merman/merman-rustdoc.toml --quiet
   python3 scripts/measure_scenario_tiers.py --measure \
     --output-json docs/performance/scenario-tiers-latest.json \
     --output-md docs/integrations/SCENARIO_TIERS.md
   python3 tools/bench/test_perf_contracts.py
   python3 scripts/verify_rustsec_exceptions.py
   ```

4. Finish and inspect the packaged READMEs and installation examples before freezing. Use exact
   Cargo prerelease versions and full commits for source-only Git installs. Keep deferred download
   links at verified published versions. Use the root changelog as the canonical release narrative
   and project user-visible changes to Node, Flutter, Python, Android, and Apple. A stable release
   following prereleases summarizes the delta from the previous stable release, with final
   breaking contracts and an upgrade path. Keep historical entries and measured scope intact.
   Immediately before full preflight, stamp the root and all five first entries with the selected
   version and intended tag date (`YYYY-MM-DD`), including deferred channels. For a channel-only
   release, date its package entry and retain the root `[Unreleased]`. Independently versioned
   packages keep their own release dates.

   ```sh
   python3 scripts/verify_release_changelog.py --version "$VERSION" --require-date
   python3 scripts/verify_prerelease_compatibility.py --version "$VERSION" --previous-version "$PREVIOUS_VERSION"
   ```

   Use the latest published workspace version as `PREVIOUS_VERSION`. Use `--allow-missing-previous`
   in place of `--previous-version` only for the first prerelease. The fresh Cargo consumers check
   candidate resolution and typed API compilation, plus the previous prerelease facade with
   candidate sibling patches on the same compatibility line. Inspect selected package identities
   and unused patches before claiming a mixed graph passed. A failing same-line lane requires
   restoring compatibility or starting a new line. `--accept-alpha6-transition` applies only to
   `0.8.0-alpha.6` → `0.8.0-alpha.7`. The candidate still must pass and the previous lane reports
   **not verified, known incompatible**. Historical backfills use the original tag and record any
   pre-gate exception without extending it to later versions.

### SVG and PDF implementation crates

Keep `merman-usvg` and `merman-resvg` on the same upstream stable release. Record upstream
revision, archive checksum, and local changes in each `UPSTREAM.md`. Bump the fork when its owned
source changes and bump its minor version for breaking public Rust API changes. Update workspace
requirements, `Cargo.lock`, and `fuzz/Cargo.lock` together. Verify packaged legal files, variable
font instance regressions (including distinct PDF CID subset tags), PNG/JPEG/PDF output, and the
standalone upstream resvg embedding example.

For a first publication, bootstrap `merman-usvg` and `merman-krilla`, then `merman-resvg`, then
`merman-krilla-svg`, waiting for dependencies to become visible. Run `preflight-independent`
without `--verify-fork-consumer` from the clean source with `--package`, `--version`,
`--candidate-dir`, `--source-sha`, `--source-tree`, and `--publication-repository Latias94/merman`.
For a missing version, retain the directory and pass those inputs plus `--sha256` and
`--receipt-sha256` to `publish-independent`. Provide `CARGO_REGISTRY_TOKEN` for that single upload
and clear it afterwards. GitHub CLI authentication handles the shared receipt separately.
Reconcile with `registry-independent --observe-only` using the original identity and checksum.
Never overlap manual or CI operations for the same version, even from different directories.
Once all four are visible, qualify a fresh registry consumer with PNG, JPEG, and PDF before
publishing `merman-export` and its dependents. [Crate publication script](../../scripts/crates_io_release.py)

For later releases, dispatch the independent owner from the reviewed source ref with one exact
`package` and `version`. Its pre-upload consumer patches only the candidate `.crate` and resolves
the other forks from crates.io (`^0.50.0` for usvg/resvg, `^0.8.2` for krilla, `^0.8.1` for
krilla-svg), subject to the packaged manifests. Qualify incompatible group upgrades and set their
order explicitly. The four forks share one concurrency group across refs, and `roughr-merman`
has its own. Wait for each dependent run to finish before dispatching the next because GitHub
can replace a pending dispatch. For `roughr-merman` 0.12.x, run `cargo-semver-checks` against the
latest published compatible baseline. The forward-looking compatibility floor is `0.12.3`.
Publish the exact `tree-sitter-mermaid` Cargo prerequisite for `merman-lsp` through the
[separate grammar owner](TREE_SITTER_MERMAID.md#publication-and-retry).

### Fonttide

Publish the required `fonttide` independent release (for example, `0.1.0` before `merman-export 0.12.1`,
and `0.2.0` before the next workspace release that requires `^0.2.0`) before freezing the dependent
workspace release candidate. `fonttide 0.1.0` was bootstrapped and bound to Trusted Publisher for
`release-independent-crate.yml` in the `crates.io` environment; subsequent releases dispatch
`release-independent-crate.yml` with the exact `package` (`fonttide`) and `version` in Fonttide's
own concurrency group. Both `preflight-independent` and `registry-independent --observe-only`
select the Fonttide consumer automatically. It runs the core API with defaults disabled and
checks `platform-query` from an isolated Cargo project. The registry consumer verifies the exact
version and checksum in its lockfile after the API and sparse index agree.

### Independent Crate Publication And Recovery

Preflight freezes the `.crate` and upload metadata and binds both digests to the package,
version, source commit/tree, and attempt. The protected publisher writes shared `upload-intent`
before its single PUT. The `crates.io-receipts` deployment records outlive Actions artifacts.
Once intent or `registry-confirmed` exists, every rerun or new dispatch observes the recorded
checksum only. Two 404s, a yank, or expired artifacts cannot reopen an upload. If neither receipt
exists, rerun all jobs so a first upload binds to the new attempt. The verification job alone
can be retried for delayed visibility and the final registry consumer checks.

If recording shared confirmation failed, preserve `registry-confirmed.json`. Replay
`registry-independent --observe-only` with the original candidate directory, SHA-256,
source SHA/tree, and receipt repository, then verify visibility through both endpoints.
Pre-receipt `roughr-merman` versions `0.12.0`–`0.12.6` need shared confirmation before CI
observation. For a non-yanked version, seed it with `registry-independent --observe-only`,
the original `--sha256` and `--source-sha`, and `--publication-repository Latias94/merman`.

## Release Preflight

Run from the reviewed workflow revision with the full lowercase source SHA. Finish documentation
and projections first, and verify the frozen [scenario tiers](../integrations/SCENARIO_TIERS.md)
receipt (`scope=release` repeats this check and attaches the verified reference; `scope=bindings`
does not require a tier refresh). Record the version, commit, tree, run/attempt, and evidence
artifact. Any source edit after qualification requires fresh evidence.

```sh
python3 scripts/measure_scenario_tiers.py --check \
  --json docs/performance/scenario-tiers-latest.json \
  --md docs/integrations/SCENARIO_TIERS.md --check-closures --require-complete
```

```sh
SOURCE_SHA="$(git rev-parse HEAD)"
gh workflow run release-preflight.yml --ref "$PREFLIGHT_REF" \
  -f scope=release -f version="$VERSION" -f source_ref="$SOURCE_SHA" \
  -f android_maven_group=io.merman.preflight
```

- `scope=release` qualifies release metadata, Cargo policies and fresh consumers, CLI/LSP, VSIX,
  all binding candidates, and the C/WASI SDK. It publishes only Actions artifacts. The Android
  preflight group is a test coordinate. Keep the Python five-wheel matrix, including native
  ARM64/x64 Linux tests at glibc 2.28 with Python 3.9 and the current owner runtime. Qualify Apple's
  exact Swift compiler floor. A newer compiler or a renamed wheel tag cannot prove compatibility.
- `scope=bindings` qualifies unreleased Python, Android, Apple, Web, Node, and Flutter from the
  selected source. Retain current versions and `Unreleased` entries. This scope omits release
  readiness, CLI/LSP, VSIX, and SDK qualification and issues no reusable release receipt.
- A successful full preflight for an explicit SHA produces
  `release-preflight-<source>-attempt-<N>`. Cargo may reuse its strict feature matrix and Web
  build/install evidence only when repository, workflow commit, source commit/tree, version,
  attempt, and artifact digest match. Missing or stale evidence falls back to original checks.
  Registry consumers, independent versions, static contracts, the publish graph, Typst gates,
  publish-time dry runs, and checksum barriers still run. SDK and Flutter native artifact reuse
  also require the selected producer run's `head_sha` to match the native source commit.
- Typst Universe has independent approval and versioning. Qualify `typst-wasm` with
  `verify-typst-profile-constants` and `scripts/verify_artifact_dependency_closures.py --profile typst-wasm`.
  Use xtask with `--features wasm-host` and `build-typst-package --profile publish
  --budget-file docs/release/WASM_SIZE_BUDGETS.json`, then `typst-package-smoke --profile publish`.
  Only smoke accepts `--skip-wasm-build` for verified schema-4 artifacts. Retain the private
  build receipt and submit the exact staged wrapper. [Typst publication and version mapping](PUBLISH_ORDER.md#typst-package-surface)

## Tag And Push

After green immutable preflight, verify the local checkout, then create and push only the release tag.

```sh
test -n "$VERSION" && test -n "$SOURCE_SHA" && test "$(git rev-parse HEAD)" = "$SOURCE_SHA" &&
  git tag "v$VERSION" "$SOURCE_SHA" && git push origin "v$VERSION"
```

Once the primary Release is public, dispatch the selected manual owners. In the table,
`TAG=v<version>`. `--ref` selects the workflow revision and `source_ref` selects product source.
Apple, Android, and Python normally use the tagged workflow. For workflow-only recovery they may
use a reviewed `--ref main` while preserving both tag inputs and the selected publication flags.
Build-only dispatches may use `main`, a full SHA, or a matching tag.

| Owner | Publication inputs |
| --- | --- |
| Apple, Android, Python | `release_tag=TAG`, `source_ref=TAG`, `publish=true`. Add `maven_group` for Android and `publish_to_pypi=true` for PyPI when selected. |
| Web and Node | `release_tag=TAG`, `source_ref=TAG` or the reviewed full SHA, `publish_to_npm=true`. For an npm-only alpha from a newer commit, record its actual source and avoid claiming parity with the workspace tag. |
| C/WASI SDK | `--ref TAG`, `release_tag=TAG`, `build_run_id=<successful source-matched preflight or SDK run>`. The publisher verifies and attests the frozen archives. |
| GHCR and CLI registry candidates | `release_tag=TAG` for an existing stable public Release. |
| VSIX and Homebrew checks | `source_ref=TAG` for VSIX. Homebrew optionally accepts `expected_version`. |

For selected Flutter delivery, confirm the workspace Release is public and non-draft. Create
`flutter-v<version>` at the workspace tag's commit and push it. The authentication tag triggers
pub.dev publication. The workspace tag supplies the native source and asset destination. Keep both
tags immutable and recover an existing authentication-tag run in place.

## GitHub Release Assets

| Owner | Expected public assets |
| --- | --- |
| CLI/LSP | Both executables for macOS and GNU Linux ARM64/x64 and Windows x64 MSVC, with adjacent `.sha256` files, shell/PowerShell installers, `sha256.sum`, `dist-manifest.json`, and the attested `release-verification.json`. GitHub-generated source snapshots are outside the verified bundle. |
| Apple | XCFramework ZIP, complete local SwiftPM ZIP, thin remote SwiftPM tree ZIP, three checksum sidecars, and the standalone remote `Package.swift`. |
| Android | AAR, complete local Maven repository ZIP, and both checksum sidecars. |
| Python | Five `merman` wheels for macOS ARM64/x64, manylinux_2_28 ARM64/x64, and Windows x64 MSVC. PyPI waits for exact public GitHub wheel readback. |
| Flutter | Eleven Android, iOS, macOS, Windows, and Linux native archives on the workspace Release. The thin facade ships to pub.dev and pins public URLs, sizes, and digests in `hook/native-assets.json`. |
| C/WASI SDK | 18 archives and 18 sidecars covering standard, math, and full on five native targets and `wasm32-wasip1`. |

Verify the selected inventory and anonymously download and compare public bytes, checksums, and
applicable attestations. Never clobber or delete an accepted asset. Write the Release body for
users, covering capabilities, behavior changes, migrations, limitations, and confirmed downloads.
Keep receipts and queued channels in Publish Order. [CLI/LSP archive verification](CLI.md#final-archive-verification) · [SDK publication](../../distribution/sdk/README.md#explicit-publication)

Apple's thin tree pins the binary ZIP by HTTPS URL and checksum. Publish that exact tree to a
separate delivery repository and verify a public Git-URL install. To qualify existing remote
transport, supply both `remote_package_url` and `remote_package_revision` with the pinned binary
already reachable. For Central, set `prepare_central_bundle=true` with the exact verified
`maven_group`. If the unsigned GitHub assets already exist, use `publish=false` for the later
signed bundle. The operator submits and promotes it in Portal and verifies the exact public
coordinate from an external app. [Apple handoff](../../platforms/apple/README.md#prepare-the-remote-swiftpm-handoff) · [Android signing handoff](../../platforms/android/RELEASING.md#signing-and-standard-central-handoff)

## Registry Propagation And Recovery

Retain the original source, run/attempt, frozen artifacts, checksums, and receipts. An uncertain
upload is **observation-only** until the exact registry state is established. A 404 alone proves
neither a missed upload nor permission to resend. Stop on conflicting bytes. Never rebuild
tarballs or wheels to complete a partial publication. Reconcile each owner independently and
record what is accepted, what is public, and what remains pending.

- **Workspace crates.** Cargo metadata determines topological batches. Locked publish dry runs
  for all missing members precede the first upload in each batch. Both crates.io API and sparse
  index must expose matching non-yanked checksums before dependents can proceed. Keep
  `crates-io-receipts-*` and rerun from the same immutable tag. A new manual recovery takes
  `release_tag=TAG`, `source_ref=refs/tags/TAG`, and `recovery_run_id=<prior receipt-producing run>`.
  Same-run recovery uses the preceding attempt. A new run selects the prior run's current attempt.
  The owner deterministically re-packages `.crate` files and requires the recorded source, tree,
  toolchain, graph, manifests and archive digests to match. Missing receipts after a possible
  upload restrict recovery to observation. The ordinary publisher never yanks.
- **Web and Node npm.** Rerun the original failed publisher. For a new run use
  `publish_to_npm=true`, `recovery_run_id=<original run>`, and `source_ref=<exact 40-character
  manifest SHA>` to reuse the single unexpired package group. The attempt selector may use an
  older report only if every intervening upload is proven skipped or the job was cancelled before
  runner assignment with explicitly null runner identity and no steps. Ambiguous job listings,
  missing reports, lost responses, token/attestation errors, and server failures remain
  observation-only. A verified package-PUT `E401`, `E403`, or `E404` with `--fetch-retries=0`
  permits frozen-group recovery after fixing permissions. Older retry-enabled commands require
  explicit review. Node accepts `retry_rejected_package=<exact name>` with `recovery_run_id`
  only with the matching PUT rejection and complete history. Tree-sitter native prebuilds
  recover within their original run only.
- **GitHub assets and PyPI.** Rerun only failed upload/publication jobs in the original platform
  run. Apple, Android, Python, and Flutter native uploaders retain matching assets and fill only
  missing ones. PyPI verifies every existing wheel with the original wheel set. If the original
  artifacts are unavailable, recover their identity and outcome before proceeding.
- **CLI/LSP packaging repair.** `release.yml` accepts manual `release_tag=TAG`. Optional
  `recovery_sha=<full SHA>` must descend from the tag and change only the admitted CLI/LSP
  `package.metadata.dist.include` lists and trusted archive verifiers/tests. The workflow's
  verifier checks exact include lists and trusted file blobs. Retain the tag and distinguish
  the recovery build SHA in provenance. [Recovery verifier](../../scripts/verify-release-recovery.py)
- **Flutter facade.** For an unchanged facade, rerun the failed publisher with the original
  artifact. A reviewed facade-only repair may dispatch on `--ref flutter-TAG` with
  `release_tag=TAG`, `source_ref=<full facade SHA>`, `native_run_id=<original producer run>`,
  and `publish=true` after verifying the pub.dev dispatch event. Use a completed Flutter or
  preflight run in this repository with a successful native build, matching native `head_sha`,
  and exactly one unexpired `merman-flutter-native-assets` artifact. The new thin archive binds
  its own facade commit/tree and the unchanged native manifest at the same version.
  Without `native_run_id`, the publishing source must match the workspace tag.
- **pub.dev reconciliation.** Verify all eleven anonymous native downloads before Dart OIDC.
  Compare existing facade paths, executable bits, sizes, and contents because Dart can rewrite
  tar metadata. An exact match skips upload and different content stops it. Unknown upload
  history across any authentication-tag run blocks resends, including manual dispatch.
  Authorized CLI recovery uses `dart pub publish --force --from-archive <verified-package.tar.gz>`
  with the retained archive after verifying its receipt and public native downloads. Record
  the server outcome and reconcile the public package before rerunning the original publisher.
  [Flutter target assets](../../platforms/flutter/README.md#target-native-assets)

## External Package-Manager Updates

Check the public registry and existing PRs first. Follow Homebrew autobump and Scoop
`checkver`/`autoupdate` and intervene for missed updates, failed checks, or packaging changes.
Use `homebrew.yml` for freshness and installed formula checks. Follow Homebrew's current
contribution rules, including personal review and tool/model disclosure for AI-assisted changes
and prose, and personal responses to maintainers without AI assistance.
[Homebrew contribution rules](https://github.com/Homebrew/homebrew-core/blob/HEAD/CONTRIBUTING.md)

Use the stable CLI registry candidate workflow for WinGet and Scoop, then submit separately when
authorized. Update existing WinGet/Nixpkgs initial-package PRs in place. Verify active review and
CLA status, and distinguish source archive checksums, Nix NAR hashes, and installed checks.
For Conda-forge, inspect every advertised platform's CI, use the bot's branch for focused fixes
when maintainers allow it, and apply `automerge` only within authorized scope. Preserve hardening
and supported targets. Record candidate validation, upstream merge, and public propagation as
separate results. [WinGet and Scoop candidate contract](CLI.md#scoop-and-winget-draft-candidate-contract)
