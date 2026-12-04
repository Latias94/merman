# Upgrade from Merman 0.11.0 to 0.12.0

This guide targets **Merman 0.12.0** (current `main` relative to published `v0.11.0`). It
consolidates every breaking API, feature, CLI, binding, and default-behavior change since stable
`0.11.0` so integrators can migrate in one pass. Use the [host installation guide](PREBUILT_PRODUCTS.md)
for published package versions and channels, the [unreleased contract audit](UNRELEASED_CONTRACT_VERSIONS.md)
for exact wire-contract deltas, and the [release index](README.md) for earlier upgrade paths.

Published `0.11.0` targets Mermaid `12.3.0`, Theme v1 (schema `1`), Options JSON schema `3`, CLI
contract `8`, Web transport `11`, Node transport `2`, Native C / Flutter ABI `3`, and Typst
wrapper `0.6.0` (ABI `3`). Current `main` (`0.12.0`) targets **Mermaid `12.4.1`**, replaces Theme
v1 with **Theme v2** (schema `2`), completes on-demand desktop CLI fonts on macOS and Linux,
bundles opt-in **Shoal** layout across CLI/Web/Node/Typst products, and adds **Outlined SVG** and
**DrawList v1** export targets.

## Update bindings, wrappers, and wire contracts

Upgrade generated wrappers, JavaScript/TypeScript/Python/Dart/Kotlin/Swift glue, and native/WASM
artifacts together from the same revision. Unchanged ABI numbers (UniFFI `8`, Android JNI `2`)
still pair with Options JSON schema `4` and updated operation payloads.

| Surface | Published `0.11.0` | Target `0.12.0` | Required consumer action |
| --- | --- | --- | --- |
| Theme documents and catalog | Schema `1` | Schema `2` | Migrate `schema_version: 1` recipes and removed preset IDs to Theme v2 documents; see [Theme v1 to v2 migration](../migrations/theme-v1-to-v2.md). |
| Binding Options JSON | Schema `3` | Schema `4` | Set `"version": 4`, adopt the Theme v2 `theme` grammar, and optionally use `draw_list.expand_markers`, `svg.outlines`, and `svg.native_math_fallback`. |
| CLI discovery and commands | Contract `8` | Contract `9` | Update `merman-cli theme list --json`, `theme export`, and `theme check` readers to schema `2`; `capabilities --json` now advertises `layout-shoal` and `preview_layout_frame` on release builds. |
| Web/WASM transport | API `11` | API `12` | Deploy wrapper and WASM together; read `theme_outcome` instead of `theme_execution_evidence`; optionally call `drawListJson` / `drawListJsonWithTextMeasurer`. |
| Node.js transport | API `2` | API `3` | Update to Theme v2 operations (`themeCatalog`, `exportThemePreset`, `resolveTheme`), read `theme_outcome` metadata, and optionally use `drawListJson` / `drawListJsonSync`, object `options` on `MermanOperationRequest`, and `Symbol.asyncDispose`. |
| Native C / Flutter ABI | ABI `3` | ABI `4` | Rebuild against the updated header and native library; retired Theme v1 opcodes are reserved, Theme v2 uses new operation IDs, and `MERMAN_NATIVE_OPERATION_DRAW_LIST_JSON` is opcode `20`. |
| Typst plugin wrapper | `0.6.0` (ABI `3`) | `0.7.0` (ABI `4`) | Update the Typst package import and bundled WASM plugin together; Theme v2 selection and authoring replace Theme v1 recipes, and Shoal is bundled out of the box. |
| UniFFI (Python / Swift) | API `8` | API `8` | Regenerate wrappers with the matching native library, switch to Options JSON schema `4` and `merman.theme` Theme v2 helpers, and optionally call `draw_list_json` / `drawListJson`. |
| Android JNI | ABI `2` | ABI `2` | Upgrade the AAR together with Options JSON schema `4` and optionally call `drawListJson`. |

See [Unreleased contract versions](UNRELEASED_CONTRACT_VERSIONS.md#theme-v2-follow-up) and
[Binding Options JSON](../bindings/OPTIONS_JSON.md) for the complete schema details.

## Migrate from Theme v1 to Theme v2

Theme v2 replaces schema-1 recipes with a compact schema-2 document shared across all 34 SVG
diagram families and color ASCII/Unicode output. Documents declaring `"schema_version": 1` fail
closed with an explicit error so legacy recipes are never silently degraded.

- **Built-in presets:** Theme v2 ships **21 built-in presets** (**31 Light/Dark appearances**).
  Paired presets use one canonical ID (for example `gruvbox` or `studio`) with an explicit
  appearance (`light` / `dark`) rather than separate `-light` / `-dark` IDs.
- **Removed presets and gallery recipes:** If you relied on a removed `0.11.0` preset (such as
  `editor-dark`, `one-dark`, `ayu-light`, `brutalist`, `spotless`, or `ghibli`) or a retired
  Playground gallery file, see the full replacement table and `extends` migration recipe in
  [Theme v1 to v2 migration](../migrations/theme-v1-to-v2.md).

### CLI and Options JSON

```sh
merman-cli theme list
merman-cli theme export studio -o studio.theme.json
merman-cli theme check my-brand.theme.json --strict-contrast
merman-cli render diagram.mmd --theme my-brand.theme.json -o diagram.svg
```

In Options JSON schema `4`:

```json
{
  "version": 4,
  "theme": { "preset": "studio", "appearance": "dark" }
}
```

### Rust facade (`merman::theme`)

Replace `DiagramThemeCompiler::compile_preset` + `with_theme` with `ThemeSelection` +
`with_native_theme`, and inspect `theme_outcome()` on outputs instead of `theme_execution_evidence`:

```rust
// Before (0.11.0)
// let theme = DiagramThemeCompiler::new().compile_preset(ThemePreset::PaperCut)?;
// let request = SvgRequest::default().with_theme(theme);

// After (0.12.0 / Theme v2)
use merman::theme::{Appearance, BuiltinPreset, ThemeSelection};

let theme = ThemeSelection::preset(BuiltinPreset::Studio, Some(Appearance::Dark));
let request = SvgRequest::default().with_native_theme(theme);
```

See the [Theme v2 guide](../rendering/custom-diagram-themes.md) for `extends`, OKLCH seed
derivation, per-family `overrides[].data`, and contrast auto-fixing.

## Update Rust integrations

The high-level `merman` facade preserves its source-to-target `Renderer` entrypoint while internal
parsers, renderers, and ASCII crates are now organized along vertical domain boundaries
([ADR-0103](../adr/0103-vertical-workspace-crate-boundaries.md)). Review the breaking Rust API and
feature-selection updates below:

| Existing `0.11.0` integration | Required `0.12.0` action |
| --- | --- |
| `merman::theme` (`DiagramThemeCompiler`, `ThemePreset`, `ThemeRecipeV1`, `CompiledDiagramTheme`, `with_theme`) | Migrate to `ThemeSelection`, `BuiltinPreset`, `Appearance`, `ThemeDocument`, `ResolvedTheme`, `ThemeCompiler`, and `with_native_theme`; read `theme_outcome()` on completed outputs. |
| Pattern matching on `ExportError::SvgParse`, `PngEncode`, `JpegEncode`, or `PdfConvert` | Update unit-variant matches to tuple matches carrying sanitized backend causes: `ExportError::SvgParse(cause)` (or `ExportError::SvgParse(_)`), and likewise for `PngEncode`, `JpegEncode`, and `PdfConvert`. |
| `merman` with `default-features = false` expecting Dagre implicitly | Add `"layout-dagre"` explicitly to retain Dagre layout and Mermaid 12's ELK-missing fallback; omit all graph engines for self-laid-out families such as Sequence or Pie. Capability allowlists can admit `RenderCapability::LayoutDagre`. |
| Passing `usvg::Options` into `NativeFontContext::apply_to_usvg_options` | Import `merman::svg::export::usvg` or `merman_export::usvg` (`merman-usvg 0.50.2`) rather than an external `usvg 0.47` crate. |
| `merman-rustdoc` `include_mmd!` pointing outside the consuming crate | Move shared `.mmd` files inside the consuming crate before building docs, or pre-generate Markdown fragments with `merman-cli rustdoc build/check`. |
| Direct dependency on split parser/render/ASCII crates | Keep importing through `merman`, `merman-core`, `merman-render`, or `merman-ascii`, or select narrow vertical crates (`merman-core-*`, `merman-render-*`, `merman-ascii-*`) intentionally. |

See [Features](../FEATURES.md#svg-without-general-purpose-layout-engines) and the
[Rust embedding guide](../rendering/RUST_EMBEDDING.md) for minimal feature closures and runnable
examples.

## Review behavior, font, and snapshot changes

Even when source code compiles cleanly, check these runtime and snapshot shifts when upgrading from
`0.11.0`:

- **On-demand OS CLI fonts on macOS and Linux:** Official macOS and Linux archives and default
  `cargo install merman-cli` builds now default to **Core Text** and **Fontconfig**
  (`platform-system-font-default`), matching Windows DirectWrite from `0.11.0`. Startup latency and
  memory drop sharply on large system font libraries, and font selection follows OS font resolution
  more closely. On Linux, automatic selection falls back to `bounded` if `libfontconfig.so.1` is
  missing while respecting an intentionally empty Fontconfig config. Pass `--font-system bounded`
  for the previous directory-scan provider or `--font-file` to pin exact fonts in CI. See
  [CLI font selection](../../crates/merman-cli/README.md#explicit-fonts).
- **`ResvgSafe` SVG now defaults to `SvgGeneration::Static`:** Standalone `resvg-safe` SVG renders
  (`--svg-pipeline resvg-safe`, `svg.pipeline: "resvg-safe"`, `SvgPipeline::resvg_safe()`, and
  Typst) now omit unused Flowchart, Agentflow, and Swimlane container palette CSS rules to match
  PNG/JPEG/PDF exports. Pixels are unchanged, but raw SVG text snapshots will shrink. Ordinary
  `parity` / `readable` SVG, Web, `mmdc`, and icon-registry renders remain `Full`; Rust callers
  can opt back into `.with_generation(SvgGeneration::Full)`. See
  [SVG output pipeline](../rendering/SVG_OUTPUT_PIPELINE.md#generation-and-consumer-admission).
- **Mermaid `12.4.1` and geometry updates:** `agentflow` is accepted as a stable header alongside
  `agentflow-beta`; State, Flowchart, ER, and Class apply `12.4.1` containment-cycle recovery;
  ELK spreads crowded arrowheads; aligned Swimlane edges use straight shafts; ER, Class, State,
  and Usecase HTML labels set `overflow: visible` to prevent clipped fallback glyphs; and Flowchart
  inline class/label parser fixes may update affected snapshots. See the
  [Mermaid 12.4 migration](../migrations/mermaid-12-4.md).
- **Stricter security and DoS bounds fail closed:** Web SVG mounting enforces a CSS3
  tokenizer-backed `<style>` safety policy (with DOMPurify `3.4.18` in Playground/reference
  tooling), icon fetching enforces IPv6 SSRF and HTTPS redirect validation, recursive SVG subroots
  and DAG expansions are bounded in `merman-export`/`usvg`, filesystem transactions use
  dirfd-pinned checks on Unix, and deeply nested/quadratic inputs return typed resource errors.

## Adopt new opt-in capabilities

All new layout engines and export targets in `0.12.0` are opt-in and do not change existing default
layouts or standalone SVG outputs unless explicitly requested:

- **Experimental Shoal layout (`--layout shoal` / `layout: shoal`):** Bundled out of the box in
  `merman-cli`, `@mermanjs/web`, `@mermanjs/web-render`, `@mermanjs/node`, `@mermanjs/node-wasm`,
  Playground, and Typst `0.7.0` (opt-in from source via `layout-shoal` on Rust `merman` and other
  native SDKs). Supports 11 graph/container families plus `--fit-width` responsive width fitting
  and live-edit frame stability. See the [Shoal layout guide](../rendering/SHOAL_LAYOUT.md).
- **Mermaid 12.4 Grid and Layered layouts:** Opt-in via `layout-grid` / `layout-layered` in Rust,
  CLI source builds, and local Node/Web builds. See the
  [Mermaid 12.4 migration](../migrations/mermaid-12-4.md#select-a-layout).
- **Outlined SVG (`--svg-outlines` / `svg.outlines: true`):** Converts text glyphs to `<path>`
  outlines and color emoji to embedded bitmap data URLs for font-independent rendering in `<img>`
  tags, wikis, and PDFs. Bundled in official `merman-cli` releases and `sdk-native-*` archives;
  opt-in via `outlined-svg` in Rust. See [SVG, Outlined SVG, PNG, JPEG, and PDF output](../rendering/RASTER_OUTPUT.md).
- **DrawList v1 and `NativeCompact` SVG:** Emit structured, owned drawing scenes
  (`schemaVersion: 1`, `--format draw-list-json`, `--draw-list-expand-markers`, `drawListJson*`,
  Rust `draw-list` / `native-compact` features) across Flowchart, Sequence, Class, State, and ER
  without parsing SVG or `<foreignObject>`. See [Native Compact SVG and DrawList v1](../rendering/DRAW_LIST.md).
- **Prepared-math preservation and `--native-math-fallback`:** Native math stays fail-closed
  (`strict`) by default; pass `--native-math-fallback source-text` (or `drop`) /
  `svg.native_math_fallback` when best-effort text fallback is preferred over failing on
  unsupported TeX macros. See [SVG output pipeline](../rendering/SVG_OUTPUT_PIPELINE.md).

## Package and channel choices

Consult the [host installation guide](PREBUILT_PRODUCTS.md) and [package surfaces](PACKAGE_SURFACES.md)
for exact per-channel availability and feature profiles (such as where `layout-shoal`,
`outlined-svg`, and `draw-list` are bundled vs. opt-in). Typst (`0.7.0`), Tree-sitter (`0.3.5`),
Roughr (`0.12.6`), and the VS Code extension keep independent version tracks; see
[Publish Order](PUBLISH_ORDER.md) for qualification and release status.
