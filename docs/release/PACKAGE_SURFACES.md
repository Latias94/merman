# Package Surfaces

Choose a package or artifact for the environment where you use Merman. Match generated wrappers
and native or WASM artifacts to the same Merman version.

For ordinary prebuilt use, start with [host and output choices](PREBUILT_PRODUCTS.md).
The ordinary `0.11.0` SVG binding recipes include math, Dagre, ELK, and Cytoscape. Choose
the native C or WASI full SDK for explicit fonts and binary outputs. Expert source features
and reduced SDK recipes remain available. Consult the host guide for the exact published
artifacts and their matching documentation.

## Release versions

Merman `0.9.3` is the latest published patch on `0.9.0` and retains Mermaid `12.1.0`, parser `2.0.1`, and reference CLI
`12.0.0` compatibility. See the [0.9.3 release notes](README.md#merman-093) for its selected fixes
and the [0.8.0 to 0.9.0 upgrade guide](V080_TO_V090_UPGRADE_GUIDE.md) for the preceding API,
command, and output changes.

The `0.10.0-alpha.1` baseline selects Mermaid `12.2.0`, retaining parser `2.0.1` and reference CLI
`12.0.0`. Its source and artifact admission are recorded in [ADR-0094](../adr/0094-mermaid-12-2-upstream-transition.md).
This transition does not change package versions, feature ownership, or transport schemas.

The `0.10.0-alpha.2` release selects Mermaid `12.3.0`, parser `2.0.1`, reference CLI `12.2.0`,
the exact ELK `0.12.1` behavior oracle, and Cytoscape `3.34.4`. Its shared source baseline is
the immutable [`v0.10.0-alpha.2` tag](https://github.com/Latias94/merman/tree/v0.10.0-alpha.2).
Published alpha.1 identities remain unchanged. See the
[alpha.2 migration](../migrations/mermaid-12-3.md) for source and output changes, including
the explicit static projection for animated Step edges. Individual channel availability is
recorded in the [host guide](PREBUILT_PRODUCTS.md#published-versions).

Published `0.10.0-alpha.1` uses Options JSON schema `3`, Web transport API `8`, analysis facts
schema `2`, and theme execution evidence schema `1`. The `0.10.0-alpha.2` release retains Options
JSON schema `3` and uses Web transport API `9`, analysis facts schema `3`, and theme execution
evidence schema `2`. Both alpha releases provide prepared sources and mounted diagrams; their
wrappers and artifacts must match the same contract versions. Shared release contracts do not
establish availability on every channel. Use immutable `v0.9.3` and its matching documentation
for the published maintenance APIs. See the
[alpha.2 changelog](../../CHANGELOG.md#0100-alpha2---2026-11-06) for required migrations.

Merman `0.10.0` refactors theme recipe and catalog schema `1` to support optional
paired appearances. It uses Web transport API `10`, CLI contract `7`, and Options JSON schema `3`.
See the [tagged theme guide](https://github.com/Latias94/merman/blob/v0.10.0/docs/rendering/custom-diagram-themes.md)
for that release's document format and appearance selection.

Published `0.11.0` SDKs use Options JSON schema `3`. The published C and Flutter libraries use
native C ABI `3`. Consult the [published host guide](PREBUILT_PRODUCTS.md#published-versions)
before choosing assets for that release.

The current source pins Mermaid `12.4.1` in the [upstream lock](../../tools/upstreams/REPOS.lock.json).
See the [Mermaid migration guide](../migrations/mermaid-12-4.md) for observable behavior changes.
Options JSON uses schema `4`, Theme v2 documents and the theme catalog use schema `2`,
parser/editor facts use schema `3`, and ASCII output plans use schema `4`. Transport versions
are independent: native C and Flutter use ABI `4`, Swift and Python use UniFFI API `8`,
Android uses JNI transport `2`, and WASI uses ABI `1`. Web transport API `12`, Node transport
API `3`, and CLI contract `9` have their own version boundaries. Build wrappers and runtime
artifacts from the same revision. [Theme v2 guide](../rendering/custom-diagram-themes.md)

The alpha.2 release requires the independent `roughr-merman 0.12.6` and Tree-sitter Mermaid
`0.3.3` releases. Both prerequisites were published and independently verified before their
coupled workspace dependents; the [archived alpha.2 publication ledger (`v0.11.0`)](https://github.com/Latias94/merman/blob/v0.11.0/docs/release/PUBLISH_ORDER.md#0100-alpha2-publication)
records their Cargo, grammar npm, and standalone grammar delivery identities. Published alpha.1
retains Roughr `0.12.5` and grammar `0.3.2`. Typst wrappers `0.5.0` and `0.4.0` bundle Merman
`0.9.0` and `0.8.0`, respectively. See the [dependency policy](../DEPENDENCY_POLICY.md) for
compatible version requirements and intentional upgrade exceptions.

## Choose A Surface

| Need | Entry point | Delivery |
| --- | --- | --- |
| Parsing and typed models without rendering | `merman-core` | crates.io |
| Diagnostics, linting, Markdown/MDX scanning, and editor facts | `merman-analysis` | crates.io |
| Complete Rust rendering facade | `merman` | crates.io |
| Experimental layout of measured directed graphs with cycles and groups | `merman-layout-shoal` | Publishable workspace source crate. Bundled in default/release `merman-cli`, `@mermanjs/web`, `@mermanjs/web-render`, `@mermanjs/node`, `@mermanjs/node-wasm`, and Typst; Rust library `merman` opts in with `layout-shoal`. |
| A command-line renderer, linter, and exporter | `merman-cli` | GitHub Release archive or crates.io |
| A ready-to-run language server | `merman-lsp` | GitHub Release archive or crates.io |
| Raw Mermaid CST, incremental parsing, and syntax queries | `tree-sitter-mermaid` on crates.io or `@mermanjs/tree-sitter-mermaid` on npm | Independent grammar release |
| Checked Rustdoc fragments with no consumer renderer dependency | `merman-cli rustdoc` | Default source CLI and standard release archive |
| One-step Rustdoc Mermaid attributes | `merman-rustdoc` | crates.io |
| Browser SVG, analysis, ASCII, or editor SDK | one `@mermanjs/web*` package | npm package group |
| Native Node.js / static-site SVG rendering | `@mermanjs/node` | npm package group; select a version in the host guide |
| Python host integration | `merman` | PyPI and release wheels; main targets five OS/CPU combinations |
| Flutter/Dart host integration | `merman` | pub.dev; main freezes a thin facade with target-pinned native assets |
| Android host integration | Maven coordinate selected by the publisher on main; legacy `merman-android-<tag>.aar` for published 0.9.3 | Complete Maven repository ZIP and signed Central bundle handoff; Central rollout is separate |
| Apple host integration | Complete `Merman-swiftpm-v<version>.zip` on main; legacy XCFramework route for v0.9.3 | Local SwiftPM package, separate binary ZIP and complete thin remote delivery tree; no hosted repository is established |
| Language-neutral native embedding with explicit fonts and binary exports | `sdk-native-full` recommended | C headers, static/shared libraries, CMake and pkg-config; reduced `standard`/`math` available |
| Non-JavaScript sandbox embedding | `sdk-wasi-full` recommended | `wasm32-wasip1` reactor with independent scalar ABI 1; reduced `standard`/`math` available |
| Binding source integration | `merman-bindings-core`, `merman-ffi`, `merman-uniffi`, `merman-wasm` | crates.io source crates; native artifacts are separate owner surfaces |
| Typst plugin package | `distribution/typst/merman` | manual Typst registry submission |
| VS Code integration | `merman-vscode` | GitHub Actions VSIX artifact |

`merman-core-preprocess` provides source editing, byte-span mapping, and controlled token scanning
behind `merman-core`. `merman-core-flow` provides parsing and model construction for Agentflow,
Flowchart, and Swimlane. `merman-core-graph` owns syntax and semantic replay for Architecture, C4,
Class, ER, GitGraph, Mindmap, Requirement, State, and Usecase. `merman-core-sequence` owns Sequence and
ZenUML syntax and semantic replay.
`merman-core-structured` owns source parsing and model construction for Block, Cynefin, Event
Modeling, Gantt, Info, Ishikawa, Journey, Kanban, Packet, Pie, Quadrant Chart, Radar, Railroad, Sankey,
Timeline, Tree View, Treemap, Venn, Wardley, and XY Chart.
`merman-render-core` provides shared geometry, text, CSS, and SVG emission and validation.
`merman-render` dispatches families and owns the render session and selected output pipeline.
Family crates own SVG emission and the family implementations behind the existing selectors.

| Renderer crate | Diagram families |
| --- | --- |
| `merman-render-charts` | Pie, Quadrant Chart, Radar, Sankey, Treemap, Venn, Wardley, XY Chart |
| `merman-render-flow` | Agentflow, Flowchart, Swimlane |
| `merman-render-graph` | Architecture, C4, Class, ER, GitGraph, Mindmap, Requirement, State, Usecase |
| `merman-render-sequence` | Sequence, ZenUML |
| `merman-render-structured` | Block, Cynefin, Event Modeling, Gantt, Info, Ishikawa, Journey, Kanban, Packet, Railroad, Timeline, Tree View |

See [vertical workspace crate boundaries](../adr/0103-vertical-workspace-crate-boundaries.md) for
the internal package and feature contracts.

Homebrew/core owns formula publication; this repository only validates the external formula after
a stable release.

Android, Python, and Flutter main-line prebuilt products select math explicitly alongside SVG,
semantic and layout operations, Dagre, ELK, Cytoscape, ASCII, analysis, validation, and
document analysis. Published 0.9.x packages retain their version-specific capabilities. Main's
Apple product, both Node transports, and Web full/render also select math explicitly. Published
Web full/render 0.9.3 includes math; published Node, Python, Flutter, Android and legacy
Apple products retain their math-free selections. PNG, JPEG, PDF, and native runtime adapters
remain available to custom source builds but are not bundled in these default language products.
These platform artifacts intentionally include ELK and therefore ship under an artifact-specific
notice closure; they are not equivalent to the default `merman` Cargo feature. The C ABI crate
has no default features, so custom embedders can
select semantic-only, SVG-only, export-capable, or complete builds. LSP remains a separate
executable product and is not linked into any native binding artifact.

Compiled math and resource policy are separate: main's explicitly constrained policy rejects
opaque math execution. Use the binding's supported interactive policy for formulas and inspect
the loaded runtime catalog for optional operations and services.

## Headless SDK Profiles

The SDK archive recipes add a separate delivery surface. Their recommended full entry point
does not change the meanings of standard or math, or the other language packages. Archives are release-qualified
by their owner workflow, not implied to exist for an already published version.

| Profile | Math | ELK | Native outputs | WASI outputs |
| --- | --- | --- | --- | --- |
| `standard` | No | No | SVG, PNG, JPEG, PDF, ASCII | SVG, PNG |
| `math` | Yes | No | SVG, PNG, JPEG, PDF, ASCII | SVG, PNG |
| `full` | Yes | Yes | SVG, PNG, JPEG, PDF, ASCII | SVG, PNG |

Native archives target Apple ARM64/x86-64, GNU Linux ARM64/x86-64 and Windows x86-64
MSVC; each includes both shared and static libraries. WASI uses `wasm32-wasip1`, without
JavaScript, browser APIs, preopened directories or ambient font discovery. Its ABI is not
the native function-pointer table. Standard and math preserve Mermaid's family fallback
when ELK is not compiled; the catalog still reports ELK as absent. Math absence is a typed
capability error. Math/full use the supported interactive resource policy and host limits;
explicit constrained math requests remain rejected.

Both transports can own caller-supplied font bytes and share them between measurement and
painting. Bundled Cousine is a limited fallback, not full CJK/emoji coverage. The SVG keeps
text rather than embedding those fonts; see the [output guide](../rendering/RASTER_OUTPUT.md).
Every archive records its actual catalog, target, ABI/options schemas, font inventory,
checksums and corresponding source commit. Standard is not "MIT-only": dependency MPL
and font OFL notices still apply. Math adds its own renderer/font notices; full additionally
includes EPL/ELK material and source-availability information.

See [SDK integration and packaging](../../distribution/sdk/README.md) and the
[real WASI host examples](../../platforms/wasi/README.md). On `release/0.9.x`, this SDK
surface is a maintainer-authorized additive maintenance exception: Mermaid 12.1, Options
schema 2, old ABI prefixes and native codec discovery semantics remain unchanged. Main
uses the current contract listed above. Match artifacts to the
same source line and version rather than mixing wrappers from the two lines.

## Rustdoc Documentation

Rustdoc support is intentionally two product surfaces, not one package with hidden backend
selection. `merman-cli rustdoc build/check` owns checked, committed Markdown fragments and a
portable receipt; consuming crates use native `include_str!`, and docs.rs only reads files already
inside the uploaded crate. `merman-rustdoc` owns item-level attribute expansion and compiles its
native renderer while `cargo doc` runs. The CLI never depends on or invokes the macro package, and
the macro never discovers or invokes the CLI. Both use the small `merman-doc` implementation
library for Markdown recognition and HTML embedding, and the renderer owns SVG safety and ID
isolation. The shared library does not depend on either product or select rendering features; it
is published in the workspace dependency order before both consumers.

The macro and current-source facade default to `all-diagrams`, `svg`, `layout-cytoscape`,
`layout-dagre`, and `layout-elk`. Mathematical labels require explicit `math`.
On both packages, `complete-svg` selects SVG, Dagre, and Cytoscape, and `complete-svg-elk` also
selects ELK. Select math and diagram families independently of these aggregates. Add `math` explicitly
when upgrading a previously math-enabled aggregate selection; installed older products retain
their original feature definitions.
Both source defaults include the EPL-2.0 ELK implementation and its notice/source obligations.
To omit ELK, disable default features and select the required diagram families plus `svg`
and required layout leaves. Keep the macro dependency optional when ordinary builds should
avoid its renderer closure; use generated fragments when documentation builds must avoid it too.
[ADR-0088](../adr/0088-lean-rustdoc-default-features.md) records the earlier math opt-in decision;
the alpha.7 Mermaid 12 alignment adds ELK to the product default.

| Distribution property | `merman-cli rustdoc` | `merman-rustdoc` |
| --- | --- | --- |
| Consumer Cargo graph | No attributable Merman renderer, layout, math, or proc-macro package | Selected proc-macro and renderer closure |
| Release recipe | Included in CLI defaults and the `cli-release` artifact recipe | Independent `rustdoc-static-svg` artifact profile |
| Published inputs | Config, source, generated fragments, and `receipt.json` | Annotated Rust source and optional included `.mmd` files |
| Hosted documentation | Packaged fragments work offline without executing the CLI | docs.rs must enable the optional documentation feature |
| Freshness/rollback | CI runs the default CLI `rustdoc check`; Git owns successful-state rollback | `cargo doc` fails during expansion; Git owns source rollback |

Generated fragments must be included at most once on a rendered page to avoid duplicate static DOM
IDs. Package preflight must prove every referenced fragment and the receipt are present. The
[`merman-cli` Rustdoc guide](../../crates/merman-cli/README.md#rustdoc-fragments) and
[`merman-rustdoc` guide](../../crates/merman-rustdoc/README.md) contain the runnable workflows.

## Release Delivery

The repository-owned delivery routes are:

1. crates.io for Rust crates, using `docs/release/PUBLISH_ORDER.md`.
2. GitHub Release artifacts for `merman-cli` and `merman-lsp`.
3. Native C and WASI headless SDK archives attached manually to an existing GitHub Release.
4. Seven Apple release assets: binary XCFramework ZIP, complete local SwiftPM ZIP, complete thin
   remote SwiftPM tree ZIP, their three checksum sidecars, and the remote manifest handoff.
   Hosting and tagging a SwiftPM delivery repository remain separate rollout operations.
5. GitHub Release wheels and PyPI publishing for Python, with five main-line target lanes.
6. A thin Flutter facade on pub.dev after its pinned native target assets are uploaded and read
   back from the matching `v<version>` workspace GitHub Release. Push the `flutter-v<version>`
   authentication tag only after that primary Release exists; no separate Flutter Release is
   created. The existing pub.dev publisher pattern, historical downloads and 0.9.x workflow remain
   unchanged; manual publication recovery additionally needs the
   [pub.dev dispatch event](RELEASING.md#required-credentials).
7. Android AAR and complete Maven repository ZIP, with a protected signing job producing the
   standard Central bundle handoff. The workflow does not upload to Maven Central or establish
   ownership of a namespace.
8. lockstep npm publishing for the admitted `@mermanjs/web` browser package group through
   `release-web.yml` after Trusted Publishing setup.
9. lockstep npm publishing for `@mermanjs/node`, its seven native platform packages, and the
   explicit `@mermanjs/node-wasm` package through `release-node.yml`: nine packages in total.
   Node retains its experimental alpha admission; each new package name requires first-publish
   bootstrap before npm Trusted Publishing can take over.
10. Platform VSIX artifacts for the independently versioned VS Code extension through
   `vscode-extension.yml`; Marketplace publishing needs an explicit release decision and credentials
   before it is enabled.
11. Independent Cargo, scoped npm, and GitHub publication for `tree-sitter-mermaid` through
    `release-tree-sitter-mermaid.yml` after both registry identities are bootstrapped.
12. Typst Universe preparation for `@preview/merman:0.7.0`. Its current source builds with Merman
    `0.11.0` and Theme v2. Typst wrapper releases are independent of crates.io and workspace tags.
    [Typst package guide](../../distribution/typst/merman/README.md)

The source-crate route and native-artifact routes must be audited separately. Publishing
`merman-ffi` or `merman-uniffi` to crates.io does not publish an Android AAR, Apple XCFramework,
Python wheel, or Flutter package. The workflow table above identifies each publication owner;
`capabilities/artifact-profiles-v2.json` owns the exact build recipes. Check the selected owner's
qualification evidence and the registry or GitHub Release assets before treating a release as complete.

## CI Gates

Merman CI keeps publication separate from validation:

- `tools/publish.py` admits Cargo metadata only when `merman-android-jni` explicitly declares
  `publish = false`, stays outside the crates.io graph, and `merman-bindings-core`, `merman-ffi`,
  `merman-uniffi`, and `merman-wasm` remain in the coupled graph. Artifact recipe tests and native
  builders check the exact profile/package relationships. Release preflight evidence requires
  every owner job to succeed; publication credentials stay with the protected publish jobs.
- `cargo run -p xtask -- verify-mermaid-reference` checks that the selected Mermaid and companion
  behavior graph, package locks, generated runtime labels, and provenance agree.
- `cargo run -p xtask -- verify-editor-language-contract` checks parser-owned rename-policy and
  analysis-setting projections. Tree-sitter highlighting uses its ordinary grammar/query tests and
  adapter tests; it has no generated packed-token evidence contract.
- `cargo run -p xtask -- verify-web-diagram-catalog` and
  `verify-playground-example-catalog` keep the published full/editor family set and source-backed
  examples aligned.
- `platform-script-syntax` checks Python, Apple, and Flutter shell entry points.
- `python-uniffi-wheel` builds and imports a local Python UniFFI wheel. Release/preflight owners
  cover macOS ARM64/x86-64, GNU Linux ARM64/x86-64 and Windows x86-64 MSVC. Linux builds and
  repaired-wheel consumers run in pinned, architecture-native manylinux_2_28 containers at actual
  glibc 2.28; Python 3.9 and the current owner runtime install the final wheels outside the checkout.
- The platform binding gate runs Flutter dependency resolution, generated-binding drift checks,
  static analysis, formatting, ABI contract tests, and a native Dart smoke against the exact
  desktop artifact recipe. Release/preflight owners freeze separate native target assets and a
  thin facade, reject bundled native bytes in that facade, enforce Dart's 99 MB compressed-package
  ceiling, and execute a relocated macOS app built from the extracted package.
- `apple-uniffi-smoke` builds `Merman.xcframework` and validates the generated UniFFI Swift package.
  Release/preflight owners additionally qualify the extracted local package, device compile/link
  and simulator execution; the release owner's optional remote inputs qualify the exact HTTPS
  delivery-repository commit against the thin archive.
- The Android release/preflight owners resolve the extracted Maven repository in an external
  Gradle app, check delivered ELF/APK alignment for both ABIs, and execute JNI on a 16 KB x86-64
  emulator. ARM64 device execution is not established by the alignment checks.
- `web-npm-dry-run` builds each admitted TypeScript/WASM package, verifies its package projection,
  then packs and verifies the complete lockstep npm group without publishing it.
- `release-node.yml` builds, packs, installs, and renders the public Node loader through its real
  macOS arm64/x64, Linux arm64/x64 glibc/musl, and Windows x64 native packages, plus the explicit
  Node-targeted WASM package. Native consumers install only the root package with optional
  dependencies enabled and execute on the Node 22.0.0 floor. Its publisher receives a verified
  nine-package group and publishes platform packages, WASM, and then the root loader under the
  requested final dist-tag.
- `vscode-extension.yml` and the VS Code preflight job build platform runtime binaries, package a
  VSIX, and verify package contents, target platform, stable manifest version, and pre-release
  marker.
- `homebrew.yml` checks the published stable Homebrew formula on a schedule or on demand, runs
  `brew livecheck`, installs the exact formula version, and exercises native rendering. Formulae
  implementing CLI contract v2 are also checked for capability JSON and generated completions;
  every installed formula runs Homebrew's linkage audit and formula test.

Release preflight is manual and publish-free. Crates and cargo-dist remain tag-driven after
preflight passes. Apple, Android and Python dispatches default to `publish=false` and accept
`main`, an exact commit or the matching tag for candidate builds. Uploads require `publish=true`
and the matching immutable tag as `source_ref`; Android's AAR/Maven ZIP route requires an explicit
`maven_group`, while protected signing is selected separately with `prepare_central_bundle=true`.
PyPI additionally requires `publish_to_pypi=true`. Web/Node default to `publish_to_npm=false`.
Flutter shares the read-only `build-flutter.yml` builder with preflight. Pushing its
`flutter-v<version>` authentication tag triggers publication after the primary workspace Release
exists. Manual candidates use `release_tag=v<version>` and default `publish=false`; manual
publication requires the matching authentication tag as the workflow ref and the optional pub.dev
dispatch event. The existing `flutter-v{{version}}` publisher pattern stays unchanged.
Optional `native_run_id` reuses an original completed Flutter or preflight native artifact for a
reviewed facade repair, preserving native source identity while requalifying the facade. Its
native-asset and pub.dev jobs keep separate write/OIDC permissions. See
[the operator guide](RELEASING.md) for exact inputs, protected environments and recovery rules.

## Browser WASM Package Group

`platforms/web` is a private build workspace, not an npm product. The public browser SDK is a
lockstep package group described by `platforms/web/web-surface-descriptor.json`. Each main-line
package exports its facade at `.` and a narrow `./wasm` raw asset convenience for bundlers and
self-hosting. It contains exactly one owned WASM artifact at
`artifacts/wasm/merman_wasm_bg.wasm`; raw `pkg/**` files and capability subpaths are not public API.

| Package | Artifact profile | Intended use |
| --- | --- | --- |
| `@mermanjs/web` | `web-full` | Browser SDK: SVG with math, analysis, ASCII, editor intelligence, Dagre, ELK, and Cytoscape layouts. |
| `@mermanjs/web-analysis` | `web-analysis` | Analysis, diagnostics, facts, and detection without rendering. |
| `@mermanjs/web-editor` | `web-editor` | Analysis plus parser-backed editor intelligence, intended for a dedicated Worker. |
| `@mermanjs/web-ascii` | `web-ascii` | ASCII/Unicode diagram output. |
| `@mermanjs/web-render` | `web-render` | SVG-only renderer with math, Dagre, ELK, and Cytoscape layouts. |

The package group deliberately has no Node or SSR fallback. Browser consumers import one package,
then use its generated wrapper and runtime capability report. Unsupported operations are rejected by
the artifact's typed missing-capability behavior; consumers should not infer support from package
names or Cargo features.

Dedicated browser packages keep their task scopes. The full and render packages include math;
required math labels in a reduced artifact still return the typed missing-capability error with
id `math`; custom source builds can select the positive `math` feature explicitly.
See the [Rust embedding and capability guide](../rendering/RUST_EMBEDDING.md).

Release builds pack every public member into one verified artifact group. The manifest records the
release version, source commit, target dist-tag, package/profile identity, tarball hash and npm
integrity, and legal-material digest. The publisher preflights every existing exact version's
integrity and requested tag, then publishes missing versions directly under the final tag in
dependency order. The current operator does not mutate dist-tags separately: an existing exact
version with a different requested tag stops the run before uploads; a retry skips members whose
integrity and tag already match. npm documents
[separately authorized OIDC dist-tag management](https://docs.npmjs.com/trusted-publishers/#managing-dist-tags-with-trusted-publishing);
that capability does not establish this repository's configured permissions or add tag repair to
its operator. npm cannot provide cross-package transactions, so the root package is published last.

## Compatibility And Migration Notes

Current source semantics are intentionally explicit:

- Cargo features separately select positive diagram families and capabilities; the source of truth
  for an exact shipped artifact is the artifact profile catalog. The Rust facade defaults to
  `all-diagrams + svg + layout-cytoscape + layout-dagre + layout-elk` (math is opt-in). Consumers disabling
  defaults must select `all-diagrams` or the required `diagram-*` selectors alongside output leaves
  and layout leaves. Products and release profiles select explicit families
  and capabilities when they need an artifact-specific closure.
- Native C bindings use ABI 4. Hosts must query the generated capability/runtime catalog before
  requesting optional output or a host text-measurement operation, and must reject an ABI mismatch at
  initialization rather than relying on struct layout compatibility.
- Browser package identity is part of the public API. Migrate old
  `@mermanjs/web/<subpath>` imports to the matching standalone package in the table above. There is
  no compatibility capability subpath or alternative runtime fallback. Main adds a narrow
  `./wasm` raw asset export to each existing package for bundlers and self-hosting.
- `merman-wasm` is the wasm-bindgen implementation crate published through crates.io. It is not a
  browser package, a Node module, or evidence that a Typst artifact supports the same capability set.
- A new public browser package, changed default package, or candidate admission requires a separate
  release decision with a descriptor entry, artifact profile, package-size evidence, independent
  installation smoke, and a migration note.

## Native Prebuilt SKU Policy

Python, Android, and Flutter main-line products use their surface-owned transports with explicit
`analysis`, `ascii`, `draw-list`, `fixes`, `layout-cytoscape`, `layout-dagre`, `layout-elk`, `math`, `svg` and diagram selection.
Their outputs are ASCII, DrawList JSON, and SVG. Binary export and native runtime adapters remain separate.
The generated wrappers expose the complete operation vocabulary, while runtime discovery and
typed missing-capability errors describe the loaded artifact precisely.

Main's Apple recipe adds math explicitly for complete SVG document semantics. Its distribution
copies omit delivery-only bitcode without changing Rust LTO settings or original build outputs.
See [ADR-0100](../adr/0100-prebuilt-product-entry-points.md) and
[ADR-0101](../adr/0101-binding-product-delivery.md). These main-only amendments leave source
defaults and published v0.9.x products unchanged.

The C ABI is published as the source-only `merman-ffi` crate. Its `c-abi-native` artifact profile
continues to build the complete host reference library for ABI and output-path verification, not a
downloadable default binary SDK. The binding crates intentionally have no `complete-svg` aggregate:
source users select direct leaves such as `svg`, `layout-cytoscape`, `layout-dagre`, `layout-elk`, `math`, and
`native-runtime`, then use the artifact recipe and notices as the legal closure authority.

The corresponding cross-language recipes are intentionally not identical when their interfaces
differ:

| Surface | Compiled capabilities | Product rationale |
| --- | --- | --- |
| Android, Python, Flutter | analysis, ASCII, DrawList, SVG, math, Dagre, ELK, Cytoscape | Main-line complete SVG products; published maintenance packages retain their own capabilities. |
| Apple on main | analysis, ASCII, DrawList, SVG, math, Dagre, ELK, Cytoscape | Complete local SwiftPM package and thin remote delivery handoff; published v0.9.x remains math-free. |
| Typst | analysis, SVG, Dagre, ELK, Cytoscape, Shoal | Exposes `theme-catalog`, `export-theme-preset`, and `resolve-theme` through the seven-function Typst ABI. |
| Node alpha package group | DrawList, SVG, math, Dagre, ELK, Cytoscape, Shoal | Matches the complete deterministic static-SVG interface; codecs and ambient services remain out of the prebuilt download. |
| Browser packages | package-specific | `web-full` and `web-render` include DrawList, math, and Shoal; dedicated packages own analysis, editor, and ASCII workflows. |
| C ABI source reference | complete | Exercises every ABI/output path (`draw-list`, `outlined-svg`, codecs, and native adapters) for custom embedders without defining a default binary download. |

Source builds of the C, UniFFI, Android JNI, WASI, and Web bindings can opt into Mermaid Grid or
Layered with `layout-grid` or `layout-layered` and a supported diagram feature. The runtime catalog
reports each engine selected by the loaded artifact. Source and site `layout` settings use the
same operation planning and admission as other backends. See [layout families](../FEATURES.md#svg-without-general-purpose-layout-engines).

The C, UniFFI, Android JNI, and WASI crates also expose the experimental `layout-shoal` leaf,
which implies `svg`. The native language packages and native C/WASI SDK archive recipes do not
select it. Use the [artifact profile descriptor](../../capabilities/artifact-profiles-v2.json)
for the exact prebuilt feature sets.

Do not add another prebuilt matrix solely because another source closure compiles. A proposed SKU
must identify a distinct consumer workflow and compare final artifacts from the same revision,
target, toolchain, and machine. It must also own package naming, installation smokes, legal closure,
update policy, and release CI. See ADR-0079 for the accepted default boundary and its matched
library-size evidence.

## Release Gates By Surface

`docs/release/RELEASING.md` owns the operator sequence and cross-surface commands. Each package, artifact profile, descriptor, and release workflow owns its direct build and publication evidence. This document records what each gate must prove:

| Surface | Required evidence |
| --- | --- |
| Browser npm package group | Pinned Mermaid and editor descriptors, exact artifact profiles, TypeScript/WASM contracts, package projection, installed production-bundler consumers in Chromium and a Worker, lockstep group assembly, and provenance all agree. |
| Apple | Complete local package and thin remote tree share generated Swift, resource declarations and notices; the remote manifest pins the separate binary ZIP. Seven release assets receive public byte comparison and three checksum checks. Remote resolution requires the explicit HTTPS repository/commit qualifier. |
| Android | Selected-version Maven archive preserves AAR, POM, Gradle metadata, sources, javadoc and sidecars; the external app and 16 KB checks pass. Protected signing verifies the configured group and frozen bytes before producing a standard Central handoff; public Central resolution is a later rollout proof. |
| Python | Five target wheels have matching facade/native bytes and legal material; final repaired Linux wheels are audited and installed at glibc 2.28. Minimum/current Python consumers execute outside the checkout; PyPI reconciliation compares the exact wheel set. |
| Flutter | The extracted frozen thin facade contains its generated target manifest and no native payloads; a relocated macOS app fetches only its selected target and executes. Every pinned native asset is read back before pub.dev OIDC publication, then public package members are reconciled. |
| VS Code extension | Descriptor-owned LSP and CLI artifacts pass extension tests, binary preparation, target-specific VSIX packaging, and package-content verification. |
| Browser artifact evidence | The selected Web artifact profiles have current raw, stripped, gzip, and Brotli measurements; do not substitute a legacy feature-profile name. |
| Browser/Typst size evidence | Web reports each admitted artifact's size without ceilings; Typst publication checks its own artifact budget. |
| Typst transport | The sole `publish` package profile consumes the canonical `typst-wasm` artifact recipe and proves plugin ABI 4, dependency closure, size, provenance, package contents, and examples. Its admitted `json5`, `html5ever`, and `url` dependencies remain measured pure-Rust parts of invariant Mermaid semantics. |
| Node npm alpha package group | The selected N-API recipe, explicit Node-targeted WASM recipe, generated wire contract, runtime catalog, package contracts, exact-version optional dependencies, glibc-baseline build receipts, nine packed tarballs, seven native root-package install/render smokes, and one WASM install/render smoke agree. |

## WASM Size Matrix

Use the owner-specific size measurements before changing an artifact profile:

```bash
npm ci --prefix platforms/web
npm run build --prefix platforms/web
npm run smoke --prefix platforms/web
cargo run -p xtask -- wasm-size-matrix --surface web \
  --web-package-root platforms/web/packages
cargo run --locked -p xtask --features wasm-host -- build-typst-package --profile publish \
  --budget-file docs/release/WASM_SIZE_BUDGETS.json
```

The Web command measures the wasm-bindgen artifacts inside the assembled npm package directories;
the preceding smoke proves their provenance and package closure. It must not rebuild an alternate
Cargo-only size artifact. The Typst package producer builds its descriptor-owned `wasm-size`
artifact once, optimizes with Binaryen 133 `wasm-opt -Oz`, and strips with `wasm-tools strip --all`.
Its optional `--budget-file` consumer checks those same frozen bytes before package staging,
without producing another WASM. Both commands report raw, stripped, gzip, and Brotli bytes with the exact Cargo
profile, target, feature set, runtime IDs, capabilities, and output IDs. Web and Playground have no
byte ceilings, and `wasm-size-matrix` does not accept `--budget-file`. The schema-2 budget file
must cover every exact Typst artifact profile once, with no Web, legacy or stale profiles.
Compare only artifacts with the same profile and target; browser and Typst
transports deliberately have different closures.

The Web report and Typst budget use these metric definitions:

| Metric | Web | Typst |
| --- | --- | --- |
| `raw_bytes` | Final assembled npm WASM before the measurement-only strip | Frozen Cargo WASM before `wasm-opt` or stripping |
| `stripped_bytes` | `wasm-tools strip --all` on that npm WASM | Final `wasm-tools strip --all` output after `wasm-opt -Oz`; these are the packaged WASM bytes |
| `gzip_bytes` | gzip best compression of stripped bytes | Same compression of final stripped bytes |
| `brotli_bytes` | Brotli quality 11, window 22, buffer 4096 on stripped bytes | Same compression of final stripped bytes |

Typst's private schema-4 manifest extends the existing identity with raw and optimized file names,
byte lengths, and SHA-256 digests; the existing `artifact` entry still identifies final stripped
WASM. Current source, exact features/default-feature policy, versions, tools, Rust flags, and
every stage digest remain checked. The budget consumer rechecks file digests before and after
compression, then compares the four independently measured sizes with the committed ceilings.
Neither optimized nor final size may substitute for raw size. This is integrity binding, not a
second receipt or an independent rebuild of the producer's transformation.

The old Typst size-matrix selections (`--surface typst`, `--artifact-profile typst-wasm`) now fail
with the replacement command. `build-typst-package --skip-wasm-build` is no longer accepted;
reuse belongs only to real `typst-package-smoke --skip-wasm-build`, with current identity checks.
The producer's raw and optimized files and manifest remain private, and only the final WASM
enters the package. A schema-3 artifact requires one fresh production pass.

Historical pre-Shoal math-inclusive Web measurements and budget rationale are retained in Git
history at tag [`v0.11.0`](https://github.com/Latias94/merman/blob/v0.11.0/docs/performance/binding_wasm_budget_2026-11-01.md).
Compare final package bytes from the same source and toolchain when investigating size changes.

The following table is historical evidence from the 2026-08-03 complete-SVG admission refresh,
which measured the then-final `web-render` npm WASM against the capability-superset `web-full`
artifact produced by the same wasm-pack toolchain. It predates the current math-inclusive recipes:

| Artifact profile | Raw | Stripped | Gzip | Brotli |
| --- | ---: | ---: | ---: | ---: |
| `web-full` | 12,584,849 | 12,584,626 | 4,787,991 | 3,406,733 |
| `web-render` | 11,844,334 | 11,844,111 | 4,500,248 | 3,195,427 |

In that historical comparison, removing analysis, ASCII, and editor saved 5.88% by stripped bytes
and 6.20% by Brotli. The package was admitted because it established the complete SVG-only
capability contract, not because it met the 15% threshold used for workflow-specific slim packages.
Do not weaken `web-render` to basic SVG
under the same package identity: it would no longer be capability-equivalent. A future basic-SVG
package needs a separate workflow and at least a 15% measured reduction against its declared
comparison artifact before release admission is considered.
