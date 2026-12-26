# Releases and upgrades

Use this index to choose an upgrade path by the version you have installed. Stable `0.9.3` retains Mermaid `12.1.0`, the Presentation API, and Options JSON schema `2`. Published prerelease `0.10.0-alpha.1` retains Mermaid `12.2.0` and Options JSON schema `3`. Use the [host installation guide](PREBUILT_PRODUCTS.md) for independently delivered package versions and channels. Typst, Tree-sitter, Roughr, Fonttide, and the VS Code extension use independent version numbers.

## Merman 0.14.0

The [0.14.0 changelog](../../CHANGELOG.md#0140---2026-12-26) preserves all `0.13.x` wire, schema, and ABI versions while exposing deterministic binary `DrawListBin v1` (`draw-list-bin`) across Rust, CLI, C ABI, UniFFI, Android JNI, Flutter, Node, Web, and WASI, wiring Mermaid `compatibility` end-to-end (including LSP `documentHighlight`/`source.fixAll`, VS Code v0.13 parity, Playground Canvas, and `merman-rustdoc` Theme v2), polishing Shoal layout geometry vs. Pele 1.13, shrinking native/WASM artifacts, and accelerating end-to-end rendering by 10.5%–15.1%.

It also upgrades `fonttide` to `0.5.0` (mobile streaming, 32-FD `ExternalGlyphReader`, streaming `BitmapStrikeFilter`, Android OEM XML, HarmonyOS NEXT, iOS CoreText disk-first & downloadable assets, `FTIC` v1 cache, and `NativeFontContext::trim_caches`), upgrades all five vendored rendering crates (`roughr-merman 0.13.1`, `merman-usvg`/`merman-resvg 0.51.0`, `merman-krilla`/`merman-krilla-svg 0.9.0`), and migrates KaTeX outlining to `skrifa 0.50.0`—eliminating `ttf-parser` (`RUSTSEC-2026-0192`) workspace-wide.

- [0.13.x to 0.14.0 upgrade guide](V013X_TO_V0140_UPGRADE_GUIDE.md): `merman-export` `usvg 0.51` `Resolvers` migration, `DrawListBin v1` adoption, and XML 1.0 strictness notes.
- Check the [host installation guide](PREBUILT_PRODUCTS.md#published-versions) and [Publish Order](PUBLISH_ORDER.md) for verified channel availability and independent prerequisites (`fonttide 0.5.0`, `roughr-merman 0.13.1`, `merman-usvg 0.51.0`, `merman-resvg 0.51.0`, `merman-krilla 0.9.0`, `merman-krilla-svg 0.9.0`, and `tree-sitter-mermaid 0.3.7`).

## Merman 0.13.1

The [0.13.1 changelog](../../CHANGELOG.md#0131---2026-12-19) preserves all `0.13.0` wire, schema, and ABI contracts while improving mixed-family layout ergonomics across Rust, CLI (`--prefer-shoal` / `--explain-layout`), and language SDKs, adding structured layout diagnostics, fixing Flowchart Compact SVG edge-label backplates, and adding Mermaid compatibility and Shoal controls to Playground.

It also eliminates `rustybuzz` (`RUSTSEC-2026-0206`) workspace-wide and narrows `ttf-parser` (`RUSTSEC-2026-0192`) strictly to optional `math` by upgrading `fonttide` to `0.4.0` (with `read-fonts` parsing, lazy `LocatedFace` discovery, and outline-free SFNT table materialization), migrating `merman-krilla` (`0.8.5`) to `harfrust`, slimming `merman-krilla-svg` (`0.8.2`), and dropping legacy `svgtypes 0.11` from `roughr-merman` (`0.13.0`).

- Check the [host installation guide](PREBUILT_PRODUCTS.md#published-versions) and [Publish Order](PUBLISH_ORDER.md) for verified channel availability and independent prerequisites (`fonttide 0.4.0`, `merman-krilla 0.8.5`, `merman-krilla-svg 0.8.2`, `roughr-merman 0.13.0`, `merman-usvg 0.50.4`, `merman-resvg 0.50.1`, and `tree-sitter-mermaid 0.3.7`).

## Merman 0.13.0

The [0.13.0 changelog](../../CHANGELOG.md#0130---2026-12-18) adopts Mermaid `13.0.0` input semantics and preserves the `0.12.x` wire, schema, and ABI versions. Rust and CLI use Auto for SVG: plain diagrams in all 35 families use Compact, with Shoal as the default layout for 11 families. The Rust library and Rustdoc macro omit ELK, Parity, and Rough by default. [Choose a setup](../integrations/CHOOSING_MODES.md)

JSON and YAML share one new family. The release adds `c4-beta`, calibrated Arimo metrics, and theme aliases. DrawList v1, DirectPaint, and terminal output cover all 35 families.

- [0.12.x to 0.13.0 upgrade guide](V012X_TO_V0130_UPGRADE_GUIDE.md): Rust, CLI, and binding rollback recipes, feature changes, and security defaults.
- [Mermaid 13.0 alignment migration](../migrations/mermaid-13-0.md): adopted semantics, `json`/`yaml` details, and deferred items.
- Check the [host installation guide](PREBUILT_PRODUCTS.md#published-versions) and [Publish Order](PUBLISH_ORDER.md) for verified channel availability and independent prerequisites (`merman-krilla 0.8.4`, `tree-sitter-mermaid 0.3.7`, `fonttide 0.3.3`, `merman-usvg 0.50.4`, `merman-resvg 0.50.1`, `merman-krilla-svg 0.8.1`, and `roughr-merman 0.12.8`).

## Merman 0.12.5

The [0.12.5 changelog](../../CHANGELOG.md#0125---2026-12-16) keeps all `0.12.0`–`0.12.4` wire, schema, and ABI contracts intact while tightening Mermaid `12.4.1` and `@mermaid-js/parser@2.0.1` syntax, directive, frontmatter, and sanitizer parity across 22 diagram families and upgrading `merman-export` to **`fonttide 0.3.3`** (incorporating `0.3.1` cross-platform discovery cache speedups, `0.3.2` opt-in `ResidentBytes` auto-LRU eviction and OS/DPI-aware CJK presets, and `0.3.3` WASI reactor compatibility).

- Check the [host installation guide](PREBUILT_PRODUCTS.md#published-versions) and [Publish Order](PUBLISH_ORDER.md) for verified channel availability and independent crates.io prerequisites (`fonttide 0.3.3`, `merman-usvg 0.50.4`, `merman-resvg 0.50.1`, `merman-krilla 0.8.3`, and `roughr-merman 0.12.8`).

## Merman 0.12.4

The [0.12.4 changelog](../../CHANGELOG.md#0124---2026-12-12) keeps all `0.12.0`–`0.12.3` wire, schema, and ABI contracts intact while exposing bounded directive parsing from the root crate (`merman::directives` behind `directive-config`), adding an ergonomic single-line `LineTextMeasurer` callback for CJK and custom-font box sizing, enriching parse diagnostics with source-backed related opener spans and actionable recovery hints, and adopting **`fonttide 0.3.0`**.

- Check the [host installation guide](PREBUILT_PRODUCTS.md#published-versions) and [Publish Order](PUBLISH_ORDER.md) for verified channel availability and independent crates.io prerequisites (`fonttide 0.3.0`, `merman-usvg 0.50.4`, `merman-resvg 0.50.1`, `merman-krilla 0.8.3`, and `roughr-merman 0.12.8`).

## Merman 0.12.3

The [0.12.3 changelog](../../CHANGELOG.md#0123---2026-12-09) keeps all `0.12.0`–`0.12.2` wire, schema, and ABI contracts intact while upgrading **`serde_json` to `1.0.157`** (`RUSTSEC-2026-0649` / `RUSTSEC-2026-0650`), adopting **`fonttide 0.2.1`** to fix iOS and Android `platform-query` builds, and refreshing low-risk Cargo dependencies.

- Check the [host installation guide](PREBUILT_PRODUCTS.md#published-versions) and [Publish Order](PUBLISH_ORDER.md) for verified channel availability and independent crates.io prerequisites (`fonttide 0.2.1`, `merman-usvg 0.50.4`, `merman-resvg 0.50.1`, `merman-krilla 0.8.3`, and `roughr-merman 0.12.8`).

## Merman 0.12.2

The [0.12.2 changelog](../../CHANGELOG.md#0122---2026-12-07) keeps all `0.12.0`/`0.12.1` wire, schema, and ABI contracts intact while expanding **`DrawList v1`**, **`NativeCompact` SVG**, **`Auto`**, and **`DirectPaint`** export from 9 to **20 diagram families** (adding Pie, Radar, Railroad, TreeView, Treemap, Gantt, Timeline, GitGraph, Agentflow, Journey, and C4), upgrading `merman-export` to **`fonttide 0.2.0`** with `NativeFontLimits::max_single_source_bytes` (default `256 MiB`), and shipping hardened updates to **`merman-usvg 0.50.4`**, **`merman-resvg 0.50.1`**, **`roughr-merman 0.12.8`**, and **`merman-krilla 0.8.3`**.

- Start with [DrawList v1](../rendering/DRAW_LIST.md), [Scenario tiers](../integrations/SCENARIO_TIERS.md), and [Choosing modes](../integrations/CHOOSING_MODES.md) for the updated 20-family native coverage.
- Check the [host installation guide](PREBUILT_PRODUCTS.md#published-versions) and [Publish Order](PUBLISH_ORDER.md) for verified channel availability and independent crates.io prerequisites (`fonttide 0.2.0`, `merman-usvg 0.50.4`, `merman-resvg 0.50.1`, `merman-krilla 0.8.3`, and `roughr-merman 0.12.8`).

## Merman 0.12.1

The [0.12.1 changelog](../../CHANGELOG.md#0121---2026-12-06) keeps all `0.12.0` wire, schema, and ABI contracts intact (zero breaking changes from `0.12.0`) while adding **Auto fast mode** (`Renderer::fast()`, `--svg-profile auto`, `svg.profile: "auto"`), **`DirectPaint` native export** (`merman-usvg 0.50.3`), **ultra-lean Cargo closures** (`34` runtime crates), **9-family `DrawList v1`** (adding Kanban, Packet, QuadrantChart, and XYChart), progressive **`@mermanjs/web/slim`**, typed **`@mermanjs/node`** buffer/prepared/batch APIs, cross-SDK `svg.profile` helpers, and standalone **`fonttide 0.1.0`**.

- Start with [Scenario tiers](../integrations/SCENARIO_TIERS.md) and [Choosing modes](../integrations/CHOOSING_MODES.md) to pick between **Lean**, **Auto**, **`DrawList v1`**, and **Strict Parity**.
- Check the [host installation guide](PREBUILT_PRODUCTS.md#published-versions) and [Publish Order](PUBLISH_ORDER.md) for verified channel availability and independent crates.io prerequisites (`fonttide 0.1.0` and `merman-usvg 0.50.3`).

## Merman 0.12.0

The [0.12.0 changelog](../../CHANGELOG.md#0120---2026-12-04) targets Mermaid `12.4.1`, adds
**Theme v2** (21 native presets, 31 Light/Dark appearances, schema `2`), **DrawList v1**
(`flowchart`, `sequence`, `class`, `state`, `er`), **Outlined SVG** (`--svg-outlines`),
**NativeCompact SVG**, and bundles **Shoal layout** out of the box in `merman-cli`,
`@mermanjs/web`, `@mermanjs/web-render`, `@mermanjs/node`, `@mermanjs/node-wasm`, and Typst
(`0.7.0`).

Upgrade notes and schema changes relative to published `0.11.0`:
- [0.11.0 to 0.12.0 upgrade guide](V0110_TO_V0120_UPGRADE_GUIDE.md): consolidated consumer actions
  for Theme v2, Rust API/feature updates, macOS/Linux CLI OS fonts, `ResvgSafe` static CSS,
  Mermaid `12.4.1`, and new opt-in capabilities.
- [Contract version audit](UNRELEASED_CONTRACT_VERSIONS.md): Options JSON schema `4`, CLI
  contract `9`, Web transport `12`, Node transport `3`, Native C / Flutter ABI `4`, Typst ABI `4`,
  and `ExportError::{SvgParse, PngEncode, JpegEncode, PdfConvert}(String)`.
- [Theme v1 to v2 migration](../migrations/theme-v1-to-v2.md) and
  [Theme v2 guide](../rendering/custom-diagram-themes.md).
- [Mermaid 12.4 migration](../migrations/mermaid-12-4.md),
  [Shoal layout guide](../rendering/SHOAL_LAYOUT.md), and
  [DrawList v1 guide](../rendering/DRAW_LIST.md).
- Build or install wrappers and runtime artifacts from the same revision. Check the
  [host installation guide](PREBUILT_PRODUCTS.md#published-versions) and
  [Publish Order](PUBLISH_ORDER.md) for verified channel availability.

## Merman 0.11.0

Upgrade from `0.10.0` by updating ASCII report readers to schema `4` and replacing Web, Node, and UniFFI wrappers together with their runtime artifacts. To keep receiving the full layout snapshot, use `merman-cli layout --snapshot` or Rust's `RenderRequest::layout_snapshot`. Review Windows CLI image sizes when you adopt the official archive, which uses platform system font selection. [Changelog](../../CHANGELOG.md) · [Migration guide](../migrations/render-reuse-host-integration.md#refresh-wrappers-and-runtime-artifacts)

## Merman 0.10.0

The [0.10.0 changelog](../../CHANGELOG.md#0100---2026-11-12) is cumulative from stable `0.9.3`; published alpha.1 and alpha.2 sections remain historical snapshots. Use the [consolidated 0.9.3 to 0.10.0 upgrade guide](V093_TO_V0100_UPGRADE_GUIDE.md) for the final contracts instead of applying superseded alpha APIs in sequence. Alpha users can start with the guide's [remaining actions](V093_TO_V0100_UPGRADE_GUIDE.md#upgrading-from-an-alpha).

Merman `0.10.0` selects Mermaid `12.3.0` and ELK `0.12.1`, adds prepared rendering and reusable theme recipes, and groups the built-in catalog into **11 designs with 14 concrete appearances**. Paper Cut, Carbon Copy and Pop Art are presets; Editor, Gruvbox and Ayu provide paired Light/Dark choices. The Playground shipped with **28 designs**, including all 11 built-in preset groups and standalone Reading and Prism pairs. See the [visual showcase and examples](../../CHANGELOG.md#designed-themes-ready-to-customize) and [tagged theme guide](https://github.com/Latias94/merman/blob/v0.10.0/docs/rendering/custom-diagram-themes.md#choose-an-appearance) for editable JSON and concrete selection.

Use matching source-built wrappers, generated glue and runtimes: the final Web transport API is `10`, CLI contract is `7`, Options JSON schema is `3`, analysis facts schema is `3`, and theme execution evidence schema is `2`. Theme recipes retain schema `1`. Rust and CLI source builds opt into mathematical labels with `math`. See the [feature guide](../FEATURES.md) for current feature choices.

The [host installation guide](PREBUILT_PRODUCTS.md) owns installable package/version choices; [Publish Order](PUBLISH_ORDER.md) owns qualification and channel status. Independent Typst wrapper `0.6.0` bundles Merman `0.10.0`; wrapper `0.5.0` retains Merman `0.9.0`. Tree-sitter `0.3.4` supplies the LSP's grammar fixes; Roughr remains `0.12.6`. Published alpha.2 artifacts retain their historical 11-preset, 15-design inventory.

## Merman 0.10.0-alpha.2

The [alpha.2 changelog](../../CHANGELOG.md#0100-alpha2---2026-11-06) records changes since alpha.1. Check the [host installation guide](PREBUILT_PRODUCTS.md#published-versions) for independently verified channel availability and the [archived Publish Order (`v0.11.0`)](https://github.com/Latias94/merman/blob/v0.11.0/docs/release/PUBLISH_ORDER.md#0100-alpha2-preparation) for release qualification and delivery evidence.

Published alpha.2 selects Mermaid `12.3.0` and the selected ELK `0.12.1` behavior. Start with the [Mermaid 12.3 migration](../migrations/mermaid-12-3.md) for Rust model changes, layout dependencies, Step animation and static output. Custom hosts also need the [binding contract migration](UNRELEASED_CONTRACT_VERSIONS.md#source-appearance-and-render-evidence-follow-up): Web transport API `9`, analysis facts schema `3` and theme execution evidence schema `2` replace alpha.1's `8`, `2` and `1`. Build wrappers and native/WASM artifacts together from the same source revision.

Preview the [15-design theme gallery](../../CHANGELOG.md#theme-design-gallery) for 30 SVG examples drawn from Flowchart, Sequence, Class, XY Chart and Pie. Each design has an editable JSON recipe and all five examples in that release's **Theme designs** library. The [tagged theme guide](https://github.com/Latias94/merman/blob/v0.10.0-alpha.2/docs/rendering/custom-diagram-themes.md) covers the sample workflow and editable files.

## Merman 0.10.0-alpha.1

The [alpha changelog](../../CHANGELOG.md#0100-alpha1---2026-11-02) introduces reusable diagram themes, prepared rendering, lighter Rust model/output packages and updated binding delivery. It consolidates the changes from `0.9.3` and names required Options, Rust, text-measurement and resource-policy migrations. The [public prerelease](https://github.com/Latias94/merman/releases/tag/v0.10.0-alpha.1) and [archived publication record (`v0.11.0`)](https://github.com/Latias94/merman/blob/v0.11.0/docs/release/PUBLISH_ORDER.md#0100-alpha1-publication) identify the frozen source; each platform's delivery remains independently qualified. Later development migrations do not change those published bytes.

The published alpha.1 targets Mermaid `12.2.0`; see [ADR-0094](../adr/0094-mermaid-12-2-upstream-transition.md) for its selected graph and behavior changes. Its [prepared rendering and host integration migration](https://github.com/Latias94/merman/blob/v0.10.0-alpha.1/docs/migrations/render-reuse-host-integration.md) covers Rust borrowing/snapshots, geometry budgets, Web mounts and explicit Kanban width adaptation. Its [model/source migration](https://github.com/Latias94/merman/blob/v0.10.0-alpha.1/docs/migrations/model-source-boundaries.md) covers independent model and output packages, canonical Rust imports, immutable presentation input and requested fixes. Use those versioned guides when integrating published alpha.1 artifacts.

## 0.9 maintenance line

`release/0.9.x` carries compatible patch releases, including published `0.9.3`. It retains Mermaid 12.1.0, the Presentation API, and Options JSON schema 2. The compiled-theme migration and newer Mermaid development remain on `main`. See the [maintenance changelog](https://github.com/Latias94/merman/blob/release/0.9.x/CHANGELOG.md) for the selected fixes and the [maintenance policy](RELEASING.md#maintenance-branches) for backport and tag ownership.

## Merman 0.9.3

This maintenance patch adds prebuilt native C and WASI SDKs, improves text and formula rendering, restores diagram shadows, and fixes parsing and configuration handling. CLI PNG/JPEG/PDF exports share fonts between layout and painting by default when built with `system-fonts`; review snapshots and the [font/CSS migration notes](../../CHANGELOG.md#093---2026-10-30). See the [0.9.3 SDK guide](https://github.com/Latias94/merman/blob/v0.9.3/distribution/sdk/README.md) for standard, math, and full profiles, and the [archived publication snapshot (`v0.11.0`)](https://github.com/Latias94/merman/blob/v0.11.0/docs/release/PUBLISH_ORDER.md#093-publication) for verified delivery.

Use immutable `v0.9.3` and matching wrappers/artifacts for the published maintenance source. The `0.10.0-alpha.1` prerelease has the separate migration described above.

## Merman 0.9.2

This maintenance patch was released from `release/0.9.x`. It fixes native font fallback, C4/Wardley/ZenUML host styling, selected Mermaid palettes, parser recovery, SVG CSS validation, Python wheel construction, and release tooling, and refreshes compatible dependency locks. See the [0.9.2 changelog](../../CHANGELOG.md#092---2026-10-22) for the complete delta and the [archived publication snapshot (`v0.11.0`)](https://github.com/Latias94/merman/blob/v0.11.0/docs/release/PUBLISH_ORDER.md#092-publication-snapshot) for channel evidence.

Published `0.9.2` retains Mermaid `12.1.0`, the Presentation API, and Options JSON schema `2`. Use immutable `v0.9.2` for that release's source and matching wrappers/artifacts.

## Merman 0.9.1

This patch was released from `release/0.9.1`, with selected fixes from development applied to the
`v0.9.0` source. It fixes ER text geometry, font measurement budgets, lexer progress and cancellation,
HTML label transforms and IDs, and the locked rustls dependency. See the
[0.9.1 changelog](../../CHANGELOG.md#091---2026-10-18) for the complete delta and the
[archived publication snapshot (`v0.11.0`)](https://github.com/Latias94/merman/blob/v0.11.0/docs/release/PUBLISH_ORDER.md#091-publication-snapshot) for channel evidence.

The theme refactor, Options JSON schema `3`, and Mermaid `12.2.0` alignment belong to the `0.10` line and are absent from published `0.9.1` artifacts. For source builds of the published patch, use `v0.9.1`; match generated wrappers and artifacts to that same tag. Typst wrapper `0.5.0` continues to bundle Merman `0.9.0`.

## Merman 0.9.0

Start with the [0.8.0 to 0.9.0 upgrade guide](V080_TO_V090_UPGRADE_GUIDE.md) and [changelog](../../CHANGELOG.md) for changed APIs, CLI commands, rendered output, and binding callbacks.

Typst wrapper 0.5.0 bundles Merman 0.9.0; wrapper 0.4.0 bundles Merman 0.8.0. Roughr uses version 0.12.4, Tree-sitter uses 0.3.1, and the VS Code extension uses 0.1.0.

## Reading the 0.8.0 release notes

The [root 0.8.0 changelog](../../CHANGELOG.md#080---2026-10-06) is cumulative from stable 0.7.0: choose your upgrade path, handle the breaking changes, then review new capabilities, fixes, and bounded performance evidence. Published alpha sections remain unchanged for users tracing an intermediate version. A direct stable upgrade starts with [one consolidated migration guide](V070_TO_V080_UPGRADE_GUIDE.md); it does not require applying superseded alpha APIs in sequence. Users already on alpha.7 should instead start with the [archived remaining delta (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA7_TO_0_8_0_UPGRADE_GUIDE.md).

Package-local changelogs project the release delta onto each SDK's actual APIs, payloads, capabilities, and publication track. Benchmarks retain the exact measured code revision and are not transferred between Rust, CLI, browser, and native binding surfaces.

## Workspace upgrades

| Installed version | Target version | Migration reference |
| --- | --- | --- |
| `0.13.x` | `0.14.0` | [0.13.x to 0.14.0 upgrade guide](V013X_TO_V0140_UPGRADE_GUIDE.md): `merman-export` `usvg 0.51` `Resolvers`, `DrawListBin v1`, `fonttide 0.5.0`, zero `ttf-parser`, and UniFFI `0.33` |
| `0.12.x` | `0.13.0` | [0.12.x to 0.13.0 upgrade guide](V012X_TO_V0130_UPGRADE_GUIDE.md): Mermaid 13.0 semantics, Shoal/Compact defaults, feature slimming, and rollback recipes |
| `0.11.0` | `0.12.0` | [0.11.0 to 0.12.0 upgrade guide](V0110_TO_V0120_UPGRADE_GUIDE.md): Theme v2, contract schema `4`/CLI `9`/Web `12`/Node `3`/C ABI `4`, Rust API/feature updates, CLI OS fonts, and Mermaid `12.4.1` |
| `0.10.0` | `0.11.0` | [Layout, ASCII, and binding migrations](../migrations/render-reuse-host-integration.md#refresh-wrappers-and-runtime-artifacts) |
| `0.9.x` | `0.10.0` | [Consolidated stable upgrade guide](V093_TO_V0100_UPGRADE_GUIDE.md): final Options, Rust, model/layout, font and resource contracts |
| `0.10.0-alpha.1` or `0.10.0-alpha.2` | `0.10.0` | [Remaining alpha actions](V093_TO_V0100_UPGRADE_GUIDE.md#upgrading-from-an-alpha): paired appearances, current discovery, numeric models and Sequence drawing geometry |
| `0.10.0-alpha.1` | `0.10.0-alpha.2` | [Upgrade notes](../../CHANGELOG.md#upgrade-notes), [Mermaid 12.3 migration](../migrations/mermaid-12-3.md) and [binding contract migration](UNRELEASED_CONTRACT_VERSIONS.md#source-appearance-and-render-evidence-follow-up); review layout snapshots and build matching wrappers/artifacts from one source revision |
| `0.9.x` | `0.10.0-alpha.1` | [Alpha changelog](../../CHANGELOG.md#0100-alpha1---2026-11-02), [model/source migration](../migrations/model-source-boundaries.md) and [prepared-rendering migration](../migrations/render-reuse-host-integration.md); match wrappers and artifacts, and verify channel availability separately |
| `0.9.2` | `0.9.3` | [Patch changelog](../../CHANGELOG.md#093---2026-10-30): native C/WASI SDKs, text and formula fixes, and CLI native font/CSS migration; retains Mermaid 12.1 and the published binding contracts |
| `0.9.1` | `0.9.2` | [Patch changelog](../../CHANGELOG.md#092---2026-10-22): font, host-theme, parser, CSS, and packaging fixes; retains Mermaid 12.1 and the published binding contracts |
| `0.9.0` | `0.9.1` | [Patch changelog](../../CHANGELOG.md#091---2026-10-18): selected fixes; retains Mermaid 12.1 and the published binding contracts |
| `0.8.0` | `0.9.0` | [Stable upgrade guide](V080_TO_V090_UPGRADE_GUIDE.md): managed JSON, canonical model records, transparent SVG, fonts, geometry, and binding callbacks |
| `0.7.0` | `0.8.0` | [Stable upgrade guide](V070_TO_V080_UPGRADE_GUIDE.md), [Rust embedding guide](../rendering/RUST_EMBEDDING.md), and [archived comparison report (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/V070_TO_V080_RELEASE_REPORT.md) |
| `0.8.0-alpha.3` | `0.8.0-alpha.5` | [Archived upgrade guide (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA3_TO_ALPHA5_UPGRADE_GUIDE.md): capability selection, Rust APIs, browser packages, and native transports |
| `0.8.0-alpha.4` | `0.8.0-alpha.5` | Runtime contracts are unchanged; alpha.5 follows up the incomplete alpha.4 distribution. See the [alpha.5 changelog](../../CHANGELOG.md#080-alpha5---2026-08-09). |
| `0.8.0-alpha.5` | `0.8.0-alpha.6` | [Archived upgrade guide (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA5_TO_ALPHA6_UPGRADE_GUIDE.md) and [detailed symbol mapping (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/UNRELEASED_UPGRADE_GUIDE.md): operation-scoped rendering, analysis/editor, and binding changes |
| `0.8.0-alpha.6` | `0.8.0-alpha.7` | [Archived upgrade guide (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA6_TO_ALPHA7_UPGRADE_GUIDE.md): Mermaid 12 defaults, explicit family features, Agentflow/Usecase, and ASCII/native contract changes |
| `0.8.0-alpha.7` | `0.8.0` | [Archived upgrade guide (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA7_TO_0_8_0_UPGRADE_GUIDE.md): Mermaid 12.1 semantics, ELK routing/labels, and low-level Rust initializer changes |

Use the consolidated stable guide when moving to `0.10.0`. Apply the intervening versioned guides in order when your target is another published prerelease. For example, an alpha.5-to-alpha.7 upgrade needs both the alpha.6 and alpha.7 migrations. Published-version guides are historical release contracts: their examples target that version, not the current branch. The 0.8 stable upgrade guide consolidates consumer actions across its prereleases. For another earlier release without a dedicated guide, start with its [changelog](../../CHANGELOG.md) and the README at the matching Git tag.

Keep coupled Rust dependencies, generated wrappers, and native or WASM artifacts on one release. Inspect the installed artifact's runtime catalog when its capabilities matter. See [package surfaces](PACKAGE_SURFACES.md) for supported environments and their version mappings.

Historical `0.8.0-alpha.*` upgrade guides and release reports are preserved in immutable Git history at tag `v0.8.0`. Development changes belong in the root changelog's `[Unreleased]` section.

## Independent versions and native protocols

| Contract | Reference | Version boundary |
| --- | --- | --- |
| Tree-sitter grammar and queries | [Query migration](../../distribution/tree-sitter-mermaid/docs/query-migration.md) and [owner release guide](TREE_SITTER_MERMAID.md) | Cargo and npm serve `0.3.7` for Merman LSP `0.13.0`–`0.14.0`. The grammar version and language ABI have their own release cycle. |
| C and Flutter native integration | [FFI protocol and contract evolution](../bindings/FFI_PROTOCOL.md) | Rolling source protocol; use generated headers and documentation from the same Merman release |
| Typst package | [Package README](../../distribution/typst/merman/README.md) | Wrapper `0.8.0` bundles Merman `0.14.0` (Shoal-only WASM, `13.86 MiB` WASM / `14.09 MiB` complete submission, staged for Typst Universe) on an independent release track |
| VS Code extension | [Extension README](../../tools/vscode-extension/README.md) | Independent extension version and artifact channel |

## Release operations and evidence

| Task | Owner |
| --- | --- |
| Choose a package or delivery channel | [Package surfaces](PACKAGE_SURFACES.md) |
| Prepare, publish, or recover a release | [Release operator guide](RELEASING.md) |
| Inspect publication order and dated channel receipts | [Publish order](PUBLISH_ORDER.md) |
| Operate the independent grammar release | [Tree-sitter Mermaid release](TREE_SITTER_MERMAID.md) |
| Change the Mermaid compatibility baseline | [Mermaid upgrade playbook](MERMAID_UPGRADE_PLAYBOOK.md) |
| Compare releases or justify performance claims | [Comparative release reports](RELEASE_REPORTS.md) |
| Check CLI/LSP target admission retry rules | [CLI target admission](CLI.md#target-admission-retry-conditions) |

Historical alpha refactoring measurements (`0.8.0-alpha.3` to `0.8.0-alpha.5`) are preserved at tag [`v0.8.0`](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA3_TO_ALPHA5_REFACTORING_REPORT.md).
