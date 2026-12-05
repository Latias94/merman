# merman-wasm

[![Crates.io](https://img.shields.io/crates/v/merman-wasm.svg)](https://crates.io/crates/merman-wasm) [![Documentation](https://docs.rs/merman-wasm/badge.svg)](https://docs.rs/merman-wasm) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

The internal `wasm-bindgen` transport behind Merman's public browser packages.

Browser and TypeScript applications should install an `@mermanjs/web*` package instead of depending on this crate or loading its raw WASM output. This crate owns the Rust-to-JavaScript transport; the packages own initialization, TypeScript types, text measurement, artifact loading, provenance, and lifecycle.

It is browser-only. It is not a Node.js/SSR transport and is not the import-free Typst WebAssembly plugin.

## Use The Public Packages

See the [host guide](https://github.com/Latias94/merman/blob/main/docs/release/PREBUILT_PRODUCTS.md) for available versions and the [browser package guide](https://github.com/Latias94/merman/tree/main/platforms/web#readme) for version-matched installation, initialization, and package selection. Use the same release version for the transport contract and npm package artifacts.

## Transport Contract

The generated transport exposes generic operation dispatch plus stable convenience functions for the capabilities compiled into its artifact profile. It can project SVG, DrawList JSON (`drawListJson` / `drawListJsonWithTextMeasurer`), semantic JSON, layout JSON, ASCII/Unicode, validation, diagnostics, document facts, metadata, and editor operations.

Current source builds report the contracts below. Published `0.11.0` uses transport API `11` and ASCII output schema `4`. Published `0.10.0` uses transport API `10` and ASCII output schema `3`. Upgrade the facade, glue, and WASM together from one revision.

- transport API version `12`
- ASCII output schema `4` for ASCII-capable artifacts
- Options JSON schema `4`;
- runtime catalog schema `1`;
- text-measurement protocol version `1`;
- diagnostics payload schema `1`;
- analysis-facts payload schema `3` (generic semantic facts and required per-diagram `appearance`, tagged `known` or `unknown`; the Flowchart-only rich graph remains removed). See the [source appearance migration](https://github.com/Latias94/merman/blob/main/docs/release/UNRELEASED_CONTRACT_VERSIONS.md#source-appearance-and-render-evidence-follow-up).
- theme catalog and editable documents at schema `2`, with `metadata.theme_outcome` for SVG results.

These contracts are independently versioned. Native ABI numbers, Typst plugin ABI numbers, Mermaid diagram IDs, and JSON payload versions are not interchangeable.

Transport API `8` adds required layout-adaptation discovery to SVG capability plans and optional
actual-width/overflow observations to result metadata. Transport API `7` introduced a `PreparedSource` class in SVG-capable artifacts. Its immutable Rust
snapshot serves SVG, SVG results, layout JSON and edge geometry through independently controlled
outputs, including per-call host measurement. The public browser wrapper owns captured-runtime
calls and disposal, including deferred release when a callback disposes the active snapshot.
API `6` introduced the compiled-theme exports and `themeCatalog()`.

Transport API `5` removes the parser-owned semantic-token exports. Browser syntax highlighting now
uses the canonical Tree-sitter Mermaid grammar; Merman continues to provide diagnostics,
navigation, completion, rename, analysis, and rendering operations.

Transport API `4` changed the `ascii-capabilities` metadata payload: it replaced
`summary_fallback` with `structured_text_fallback`, added `semantic_coverage` and
`primary_projection`, and retained `support_level` only as a derived compatibility label.

Call `runtimeCatalog()` after initialization to discover the loaded artifact's exact capability, operation, output, system-adapter, resource, and text-measurement IDs. Do not infer availability from exported function names, package names, or Cargo feature names. A stable function whose backend is absent returns a typed `missing-capability` error.

All current distributed profiles explicitly select `all-diagrams`. Their slim variants remove
callable rendering, analysis, ASCII, editor, or layout capabilities. Custom source builds may
select `diagram-*` families independently; their family capability catalog reports actual parser
availability, which does not imply local SVG or ASCII support.

## Slim SVG source builds and render sessions

Use `--no-default-features` with `lean-flowchart,layout-shoal-flat,lean-compact-svg` for a
Flowchart artifact, or `lean-sequence,lean-compact-svg` for a Sequence artifact. These are
build-only profiles for `@mermanjs/web/slim` loaders. They do not include Parity SVG or the icon
registry. `new RenderSession()` is sufficient for either slim artifact.

`renderSvgCompact(source, diagramId?, layout?)` selects the compact SVG profile through typed
options. It supplies default-theme, classic plain-text rendering without changing the input
source. The Flowchart recipe defaults to flat Shoal with linear edges. For JSON options, use
`renderSvg(source, '{"svg":{"profile":"compact"}}')`. Unsupported options and source constructs
return structured binding errors, so `@mermanjs/web/slim` can retry them with the full renderer.

Existing `native-compact` builds still include `svg-slim` for both SVG profiles, including the
`diagram-flowchart,native-compact,layout-shoal-flat` and `diagram-sequence,native-compact` recipes.
In those sessions, explicit source and site settings take precedence over the Compact defaults.

## Theme Presets And Editable JSON

Call `themeCatalog()` to discover preset IDs, supported appearances, and swatches. SVG-capable
artifacts expose `exportThemePreset(id)` and `resolveTheme(requestJson)`. The raw resolver runs
`resolve-theme` with a JSON request containing `document`, optional `appearance`, and optional
`auto_fix_contrast`. The `document` field accepts a v2 object or the original JSON text for
source-relative diagnostics. The public Web wrapper builds this request from
`resolveTheme(document, options?)`.

Use `theme: "studio"` in render options to select a default appearance, or wrap a preset ID or
an editable document in a selector to request `light` or `dark`. Read `metadata.theme_outcome` for
the result's rendering mode, appearance, and notices. [Browser theme guide](https://github.com/Latias94/merman/blob/main/platforms/web/README.md#choose-a-preset-for-a-diagram)

## Cooperative cancellation and deadlines

One-shot, preparation and prepared-output options may include a transport-owned top-level `timeout_ms` field:

```json
{"timeout_ms":250,"resources":{"profile":"interactive"}}
```

`timeout_ms` must be an integer from `0` through `4294967295` milliseconds. The portable upper
bound prevents monotonic-clock arithmetic overflow. The WASM transport removes this field before
passing the remaining object to the shared binding options schema, then installs the corresponding
relative monotonic deadline on `OperationControl`. A deadline is observed only at the renderer's
cooperative checkpoints; an expired call returns a structured `MERMAN_CANCELLED` error with
`details.cancellation.reason = "deadline_exceeded"` and a phase identifier.

The synchronous, single-threaded WASM exports do not expose a mid-call `AbortSignal` and cannot
forcefully interrupt Rust or a host text-measurement callback that is already running. A browser
`AbortSignal` may stop work before a call is entered or after it returns, but it does not change
this cooperative boundary. Hosts that require hard termination must run the WASM artifact in an
isolated Worker (or another process boundary) and terminate that isolation unit; use deadline and
checkpoint cancellation for in-call cooperative stopping.

## Browser Text Measurement

The public wrapper owns `renderSvgWithTextMeasurer`, `layoutJsonWithTextMeasurer`, and `createBrowserTextMeasurementSession`. Host callbacks receive one of 23 exact measurement operations (`0..22`). Dispose the owned measurement session when its browser realm or rendering workflow ends.

Use browser measurement when geometry should follow the page's actual font stack. CI, fixture, and offline workflows use Merman's built-in deterministic, font-agnostic measurer. A host callback should decline work it cannot answer faithfully so that deterministic fallback remains authoritative for the request.

## Maintainer Build

Do not invoke `wasm-pack` with this crate's empty default feature set. Normal builds must go through the browser surface descriptor, which selects one exact artifact profile and feature closure for each package:

```sh
npm install --prefix platforms/web
npm run build --prefix platforms/web
npm run smoke --prefix platforms/web
```

Build only one owned WASM profile when working on a specific package:

```sh
npm run build:wasm:analysis --prefix platforms/web
npm run build:wasm:ascii --prefix platforms/web
npm run build:wasm:editor --prefix platforms/web
npm run build:wasm:render --prefix platforms/web
npm run build:wasm:full --prefix platforms/web
```

`web-surface-descriptor.json` and the canonical artifact-profile registry own those mappings. A hand-written feature list is useful only for local dependency experiments; it is not a package identity or release recipe.

## Capability Boundaries

- `analysis` owns diagnostics, validation, facts, and lint metadata.
- `editor` implies `analysis` and adds protocol-neutral editor sessions.
- `ascii` adds supported terminal output.
- `svg` adds browser SVG operations and JavaScript interop.
- `draw-list`, `layout-cytoscape`, `layout-dagre`, `layout-elk`, `layout-shoal`, and `math` imply `svg`.

The complete `@mermanjs/web` package uses the `web-full` profile. Other public packages map to their
own descriptor-owned profiles and contain exactly one matching WASM artifact. Profiles that list
`layout-elk` intentionally carry the EPL-2.0 ELK closure; the profile-specific notice bundle is
part of the package contract.

The ordinary `web-full` and `web-render` recipes explicitly include `draw-list`, `layout-shoal`,
`math`, Dagre, Cytoscape, and ELK (`layout: shoal` remains opt-in per diagram or site config).
Custom Rust source builds select positive layout and `math` features independently.

## License And Notices

Merman-owned code is available under MIT or Apache-2.0. A WASM package's license and notice set is
profile-specific: packages with `layout-elk` carry the EPL-2.0 ELK closure, and packages with
`math` may carry the OFL-1.1 RaTeX font closure. Use the generated package manifest and bundled
notices as the distribution authority.

## Size Reporting

```sh
npm ci --prefix platforms/web
npm run build --prefix platforms/web
npm run smoke --prefix platforms/web
cargo run -p xtask -- wasm-size-matrix \
  --surface web \
  --web-package-root platforms/web/packages
```

The matrix reports raw, stripped, gzip, and Brotli sizes from the assembled packages without byte
ceilings. Compression measurements use the stripped artifact; package provenance and smoke checks
remain required.

## Related Documentation

- [Browser packages](https://github.com/Latias94/merman/tree/main/platforms/web#readme)
- [Binding options and resource profiles](https://github.com/Latias94/merman/blob/main/docs/bindings/OPTIONS_JSON.md)
- [Host text measurement](https://github.com/Latias94/merman/blob/main/docs/bindings/HOST_TEXT_MEASUREMENT.md)
- [Package and release surfaces](https://github.com/Latias94/merman/blob/main/docs/release/PACKAGE_SURFACES.md)
