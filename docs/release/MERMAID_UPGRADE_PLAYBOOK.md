# Mermaid Upgrade Playbook

Use this playbook together with `.agents/skills/align-mermaid-release` when selecting a Mermaid
release or changing any behavior-owning companion. A release is a pinned behavior graph, not a
single npm version. Completion means parser, semantics, editor services, headless output, browser
reference execution, examples, provenance, and package surfaces all describe the same graph.

## Current transition to Mermaid 12.4.1

Development selects `mermaid@12.4.1` at `9667c1be1b0735890aa3d2663b4bc3a9cd5be613`.
The transition keeps the selected companion versions, admits the built-in Grid and Layered
layouts through optional Rust providers, and adopts `12.4.1`'s containment-cycle recovery across
State, Flowchart, ER, and Class diagrams. The [reference bundle](../../tools/upstreams/MERMAID_REFERENCE_BUNDLE.json)
and its [selection decision](../../tools/upstreams/MERMAID_SELECTION_DECISION.json) own the
exact selected graph. The [12.4 migration](../migrations/mermaid-12-4.md) covers source changes,
layout selection, and package availability.

### Historical transition to Mermaid 12.3.0

The previous development graph selected `mermaid@12.3.0` at `2086904e76c692331e34a45d7cc3bc30860d040e`.
The exact selected graph includes ELK `0.12.1`, Cytoscape `3.34.4`,
`@braintree/sanitize-url 7.1.2`, reference CLI `12.2.0`, parser `2.0.1`, and DOMPurify `3.4.17`.
The transition adds Flowchart Step edges and nine BPMN shapes, moves observable ELK behavior,
updates Swimlane preparation/routing, and removes Mindmap's ambient output identity. It adds no
registered diagram, layout, Cargo feature, transport schema, or independent Tree-sitter baseline.
Grid and the unwired anchor pipeline remain upstream groundwork rather than admitted capabilities.

See the [12.3 migration](../migrations/mermaid-12-3.md) for Rust changes, animated/static SVG
contracts, selected versus investigated companion versions, and bounded reference-collection
residuals. Published artifacts retain their release identities. Verification and artifact receipts
must bind the settled source; this scope note is not a gate result or publication statement.

### Historical Transition: Mermaid 12.2.0

As of 2026-10-13, development selects `mermaid@12.2.0` at
`1fb7869866dd619168d840291c9c54b4f129758b`, `@mermaid-js/parser@2.0.1`, and
`@mermaid-js/mermaid-cli@12.0.0`. Other selected companions remain unchanged by this transition.
The previous Mermaid `12.1.0` source at `21f72f07ea22c0af48a3149c550654e80d8e40cb` remains comparison
evidence, not a second selected graph.

The scope adds Mindmap structural-depth colors and label fixes, label-derived Circle sizing,
label-aware ELK terminal straightening, and Swimlane order, title-band, terminal, DOM-id and
actual-engine clipping fixes. It adds no diagram family or Cargo feature and changes no FFI or
editor-facts schema version. The independent Tree-sitter baseline does not move. See
[ADR-0094](../adr/0094-mermaid-12-2-upstream-transition.md) for source evidence and dependency decisions.

Reference generation, source-bound oracle refresh, focused regressions, and the three-mode DOM
matrix are verified. The full strict release gates passed on the frozen source on 2026-10-13;
the verifier was rebuilt and the reference/generated/DOM gates replayed after the final resource fix.
This note is a scope
record, not an admission receipt or publication statement; the bundle, selection decision, and completed gate results remain the authorities.

## 1. Freeze The Delivery Boundary

Record the requested Mermaid release, exact tag and commit, current branch and dirty-tree ownership,
available `repo-ref` checkouts, and whether the task includes implementation, commits, or external
delivery. Do not publish, push, or move release tags as an implied part of alignment.

Read the repository skill, its admission checklist, `tools/upstreams/README.md`,
`tools/upstreams/MERMAID_REFERENCE_BUNDLE.json`, `tools/upstreams/MERMAID_SELECTION_DECISION.json`,
`tools/upstreams/REPOS.lock.json`, relevant ADRs, and package-surface documentation before changing
the graph.

## 2. Discover Candidates Through Manual Admission

The standing bundle names exactly one selected package/source/runtime graph. It does not retain an
oracle, candidate, deferred-major, browser-result, or supply-chain-attestation graph. Ordinary CI,
Pages, and release verification must remain valid when no candidate files exist.

During a deliberate upgrade admission, evaluate these temporary identities for Mermaid and each
external diagram or layout dependency:

- **selected baseline**: the exact package and source already selected by the bundle;
- **latest-compatible candidate**: the highest stable version satisfying the host package's
  published range;
- **latest-stable delta**: a newer stable version outside that range.

A compatible range establishes candidacy, not behavioral compatibility. Use the read-only manual
Mermaid upgrade admission workflow to materialize the selected and candidate packages in temporary
directories, run the exact official command
`npm audit signatures --json --include-attestations --registry=https://registry.npmjs.org/`, and
compare the named parser, renderer, security, resource, corpus, host-integration, and browser probe
contracts. The admission code may reject a nonzero npm result, but it must not implement its own
DSSE, SLSA, certificate, or signature verifier.

Select a candidate only when every explained result passes. Retain the selected baseline when it
does not. Treat an outside-range major as separately scoped behavior-port work rather than silently
selecting it because it is newer. Admission reports and raw official-tool output remain workflow
artifacts; completed or rejected candidate/deferred graphs are not committed as standing inputs.

## 3. Generate And Materialize One Reference Graph

Move the source graph and all reference workspaces together. Before running the generator:

1. Update `tools/upstreams/MERMAID_REFERENCE_BUNDLE.json` with exact selected package versions,
   integrity, tarball URLs, source tags, commits, the ordered built-in diagram/default-layout
   registry inventory and source hashes, runtime registration hashes, selected companions, and the
   expected Playground/reference-CLI lock hashes. The bundle stores only the selection receipt path
   and SHA-256; it does not embed admission evidence. Re-extract the inventory from the pinned
   Mermaid checkout; do not infer it from Merman's local catalog or temporary admission reports.
2. Update every selected source checkout and commit in `tools/upstreams/REPOS.lock.json`. A bundle
   source with a `checkoutPath` must have the same repository and commit in the lock; the lock must
   not retain the previous Mermaid tag as an active source.
3. Update `playground/package.json` and `tools/mermaid-cli/package.json`, including their exact
   `overrides`, then regenerate both package locks with lifecycle scripts disabled. The reference
   CLI's direct Mermaid, CLI, layout, external-diagram, and behavior-source versions must resolve to
   the selected graph rather than whatever an upstream range happens to install. Before hashing,
   ensure these reviewed JSON files use the LF endings required by `.gitattributes`: npm can write
   CRLF on Windows. Workspace digests are byte-exact; local file bytes must match the bytes Git
   will commit, or Linux verification will reject an otherwise valid selection.
4. Recompute the descriptor's workspace hashes from those reviewed manifests, locks, and reference
   config. Record `installedContentSha256` for every package that can participate in reference
   execution: Mermaid, the parser, the sanitizer, the reference CLI, every external diagram and
   layout module, each selected behavior package, the reference-runtime compiler, and the complete
   browser-driver toolchain loaded by the renderer. Do not copy old hashes forward.

When the selected identity changes, write a new `MERMAID_SELECTION_DECISION.json` from the reviewed
admission outputs. Its previous/current identity digests, exact changed fields, npm version and
official command, verified package/version/integrity records, behavior result, and raw-output digest
must describe the transition from the trusted base. Do not include the receipt itself in the
selection identity. A bootstrap receipt is reserved for migrating an already-reviewed historical
selection: it must identify the historical Git object and aggregate digest and must not claim that
unarchived official npm stdout was reconstructed.

Then generate the owned projections:

```bash
cargo run -p xtask -- gen-mermaid-reference
```

This command owns `crates/merman-model/src/baseline.rs`,
`crates/xtask/src/generated/mermaid_reference.rs`, and
`playground/src/generated/mermaid-reference.ts`. Core consumes the model-owned constants
internally; the facade exposes them through `merman::baseline`. Verify that these consumers
resolve to the selected tag, version, and suffix instead of hand-editing another version source.

Never hand-edit generated Rust, TypeScript, runtime-version, provenance, or package projections.
Verify the clean-clone graph:

```bash
cargo run -p xtask -- verify-mermaid-reference
cargo run -p xtask -- verify-mermaid-reference --base <trusted-base-sha>
```

The base-aware form reads the trusted bundle through `git show`. A selected identity change must
match the receipt's previous/current identities and exact changes. An unchanged identity may not
replace its receipt, except for the one explicitly bound bootstrap migration. The bootstrap's
historical evidence commit must be an ancestor of the trusted base, and its Git object digest must
still match.

Materialize behavior-owning sources under ignored `repo-ref/` paths at descriptor-pinned commits.
Verify registry identity, archive integrity, source commit, and installed bytes before execution.
Official npm signature verification belongs to manual admission, not to the Rust standing verifier.
Install package graphs with lifecycle scripts disabled. Any necessary lifecycle action requires
source review and an explicit audited allowlist.

After source checkouts and scriptless installs exist, verify the executable graph as well. This
extracts the built-in diagram and default-layout registrations from the pinned Mermaid source and
compares their order and IDs with the bundle:

```bash
cargo run -p xtask -- verify-mermaid-reference --materialized
```

Also prove both installed JavaScript graphs and the public Rust baseline:

```bash
npm ci --ignore-scripts --prefix playground
npm ls --all --prefix playground
npm ci --ignore-scripts --prefix tools/mermaid-cli
npm ls --all --prefix tools/mermaid-cli
cargo nextest run -p merman-core --features all-diagrams --lib pinned_baseline
```

Run `node --test tools/mermaid-cli/reference-runtime.test.mjs` after installing the reference CLI.
The shared builder compiles Mermaid's module entry point and selected companions into one browser
artifact. The renderer probe verifies that Mermaid actually calls the selected DOMPurify instance;
reading an installed package version cannot establish this. Published Mermaid bundles embed their
own sanitizer and must not substitute for the owned artifact. Baseline provenance records the
artifact digest and compiler identity, and promotion rejects package or artifact drift.

After installing the selected Puppeteer Chromium headless shell, run
`node --test tools/mermaid-cli/parser-oracle.test.mjs`. The oracle imports the Flowchart label
decoders from the selected Mermaid package. Confirm their exported chunk when the package changes.

Only after reviewed browser/reference evidence demonstrates that the new graph produced the intended
baselines may the primary SVG provenance be regenerated:

```bash
cargo run -p xtask -- gen-mermaid-reference --refresh-provenance
cargo run -p xtask -- verify-mermaid-reference --materialized
```

The refresh command performs a fresh render of every primary family. Each family is protected by
the canonical cross-process family lock and committed through the same-directory atomic SVG and
manifest transaction. It cannot relabel an existing SVG corpus with newer source metadata. The
generated provenance manifest records Chromium's resolved locale and timezone in addition to its
exact browser, runtime, operating-system, and font identities. A missing primary-family manifest or
an unhashed materialized companion fails verification closed.

If the release changes a companion selected through an override, the override and its lock entry are
part of the behavior graph. Removing or changing the override without regenerating and materially
verifying both workspaces is an incomplete upgrade.

## 4. Inventory Every Behavior Delta

Diff registration tables and behavior-owning sources, not only changelogs. Assign one disposition
and owner to every added, removed, or changed:

- diagram family, alias, external diagram, and layout module;
- grammar, preprocessing transform, recovery rule, semantic model, and resource limit;
- config, theme, security, URL, sanitizer, viewport, DOM, and generated-id behavior;
- strict parser fact, diagnostic, completion, hover, symbol, rename, and reference;
- Tree-sitter grammar/CST recovery and portable highlight captures;
- fixture, example, browser requirement, package lock, runtime label, and provenance record.

Text measurement, font rendering, `getBBox()`, `foreignObject`, RoughJS, and CSS inheritance are
bounded artifact contracts. Keep raw, browser-computed, and export evidence separate. Do not use a
heuristic parser, fixture constant, broad normalizer, or comparator whitelist to hide a delta.

Follow the [fixture version policy](../../fixtures/README.md): preserve historical authoring,
normalization, and copied-source identities. Current reference versions belong to the selected
bundle and generated SVG manifests. Remove stale release bookkeeping from diagram content only
through an input edit and the applicable snapshot/reference regeneration; a release upgrade does
not justify bulk version substitutions in historical fixture headers.

## 5. Admit Through Family Ownership

Parser-only support is incomplete. An admitted built-in family must close detection, strict grammar,
semantic construction, recovery, config/theme, layout, rendering, resources, editor facts, LSP,
Tree-sitter syntax, Playground, examples, fixtures, and provenance. Semantic editor capabilities
consume one cached family parse snapshot; tolerant coloring consumes the independent canonical
Tree-sitter grammar/query state.

An external diagram additionally needs an exact plugin graph, typed runtime requirement, cold and
reused registration, isolated execution, a source-observed closed artifact type, strict parent-side
validation, failure recovery, and a family-owned Rust semantic/headless path. A validator failure
may not guess a second output format.

Isolation and security claims require machine-recorded browser observations from the manual
admission workflow. Commit the stable probe contract, while the expected/observed values, pass state,
and derived counts remain in the workflow report. Static tests or a prose matrix are not substitutes.
Ordinary source edits belong to unit, integration, and focused browser tests; a new candidate, probe
contract, or claimed observation requires an explicit manual rerun. Mobile interaction emulation
remains an on-demand product check; it does not duplicate the admission matrix.

A layout module needs typed selection, config propagation, deterministic fallback, shared resource
enforcement, browser registration, and layout evidence. Removed syntax must update recovery and
editor behavior rather than leaving a transport-specific grammar behind.

Port observable behavior required by headless Merman. Do not port incidental JavaScript containers,
framework state, or caches unless they change observable behavior.

### Keep The Tree-sitter Package On Its Own Baseline

`distribution/tree-sitter-mermaid` is an independently versioned tolerant syntax package. It is not
Merman's semantic parser and its selected Mermaid/ZenUML baselines do not move implicitly with the
repository reference graph.

- If the repository Mermaid or ZenUML baseline changes while the Tree-sitter package stays pinned,
  leave `metadata/provenance.json` unchanged and call out the intentional lag in the workspace
  release notes. Do not rewrite the package's historical source identity to make it appear aligned.
- If maintainers deliberately select a new Tree-sitter package baseline, update the exact Mermaid
  and companion source identities, translate the affected family grammar from those sources, and
  update the standard Tree-sitter corpus.
- Run Merman's strict-valid fixture corpus as a one-way oracle. Every accepted fixture must select
  the expected Tree-sitter family root without errors or broad recovery. Tree-sitter results never
  feed semantic facts back into Merman.
- Review named-node, field, and canonical capture changes as pre-1.0 semver decisions. ABI or
  selected-baseline changes require a minor release.

Run the package-owned gates before releasing the new baseline:

```bash
npm run check:generated --prefix distribution/tree-sitter-mermaid
npm run test:corpus --prefix distribution/tree-sitter-mermaid
cargo nextest run --locked -p tree-sitter-mermaid --no-fail-fast
npm run check:wasm --prefix distribution/tree-sitter-mermaid
npm run test:node --prefix distribution/tree-sitter-mermaid
npm run test:wasm --prefix distribution/tree-sitter-mermaid
npm run test:c --prefix distribution/tree-sitter-mermaid
```

The normal stable tests own fixed regressions. Randomized sanitizer discovery remains a bounded
scheduled workflow and is not represented as a package-local receipt or support claim.

## 6. Decide Feature Ownership With Measurements

Diagram count is not a feature boundary. Prefer an existing semantic feature or a typed browser
runtime requirement. Before adding a Cargo feature, collect dependency tree, license, target,
clean-build, Web/Typst size, and public-package evidence. Measure clean builds in an isolated
`CARGO_TARGET_DIR`; do not delete the shared target directory.

Add a feature only for a genuinely optional dependency boundary whose platform, license, build, or
artifact cost cannot fit an existing capability. Record an explicit no-split decision when the
evidence does not justify one.

## 7. Refresh Generated Surfaces And Evidence

Regenerate and verify the reference graph, family catalogs, Playground example catalog, editor token
descriptor, WASM input digest, package locks, runtime labels, and readable status/provenance. Every
supported family should have source-backed positive and recovery examples; public transport changes
must switch LSP, WASM, Monaco, and the unpublished VS Code extension atomically.

During iteration, run focused parser, semantic, renderer, editor, and browser tests. Use individual
generated, alignment, or DOM commands to diagnose the affected owner. Once source and generated
inputs are settled, run one final integrated pass:

```bash
cargo run --locked -p xtask -- verify --strict
```

The [verifier](../../crates/xtask/src/cmd/verify.rs) owns formatting, workspace Clippy with all
targets/features, the feature matrix, workspace `nextest` and doctests, materialized reference
verification, generated contracts, alignment, and the `structure`, `parity`, and `parity-root` DOM
suite. Its [generated checks](../../crates/xtask/src/cmd/snapshots.rs) include editor contracts and
Web/Playground catalogs. Strict also runs Web contracts/build/smoke/prepack,
Playground unit/lint/build and desktop Chromium plus focused Firefox/WebKit smoke, and VS Code
package tests. Reuse this result for every covered checklist row; run covered checks again only
to diagnose a failure or validate subsequent source/artifact changes.

Keep distinct evidence outside strict:

- Reference transition trust: the base-bound receipt, official npm verification, installed
  `npm ls --all` graphs, reference-runtime tests, and fresh browser/reference provenance from
  steps 2–3. Materialized verification alone does not supply those observations.
- Dependency/feature changes: the target build matrix and the Web/Typst artifact owners below.
- Changed host surfaces: reference CLI, LSP protocol, platform, and extension-host matrices;
  the independent Tree-sitter package keeps its own gates in step 5.
- Compact navigation, dialogs, viewport gestures, or visual viewport changes: the focused mobile
  browser command and its real-device residual checklist.

For dependency or feature ownership changes, run the artifact checks:

```bash
cargo run -p xtask -- wasm-size-matrix --surface web \
  --web-package-root platforms/web/packages
cargo run --locked -p xtask --features wasm-host -- build-typst-package --profile publish \
  --budget-file docs/release/WASM_SIZE_BUDGETS.json
```

A stale generated or WASM artifact must fail before the UI starts. Record any unexecuted owner and
its reason explicitly; a focused success alone does not close final integrated acceptance.
Web size measurements are reports without byte ceilings; Typst retains its publication budget.

## 8. Hand Off Without Hidden Residuals

Update the relevant ADRs, family/editor alignment records, package surfaces, Playground design,
generated status, and provenance. Report selected and rejected companions from the manual workflow,
admitted and removed capabilities, feature evidence, artifact residuals, commands and results, and
environment-only skips. Retain only the reviewed selection receipt in the standing graph; do not
promote rejected or completed candidate reports into live verification inputs. Keep external delivery
as a separate explicitly authorized action.
