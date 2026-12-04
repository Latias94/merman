# @mermanjs/node-wasm

[![npm](https://img.shields.io/npm/v/%40mermanjs%2Fnode-wasm.svg)](https://www.npmjs.com/package/@mermanjs/node-wasm) [![Node.js >= 22](https://img.shields.io/badge/node-%3E%3D22-59636e.svg)](https://nodejs.org/) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Explicit Node-targeted WebAssembly rendering for Node.js 22+ and static-site build pipelines.
This is a separate opt-in package; `@mermanjs/node` remains the native N-API package and never
silently falls back to browser or Node WASM.

The package remains experimental. The current source targets Mermaid `12.4.1` and uses Node transport API `3` and Options JSON schema `4`. Keep the facade, generated glue, and WASM at the same exact version and source revision. [Verified versions and installation](https://github.com/Latias94/merman/blob/main/docs/release/PREBUILT_PRODUCTS.md#published-versions) · [0.11.0 migration](https://github.com/Latias94/merman/blob/main/docs/migrations/render-reuse-host-integration.md#refresh-wrappers-and-runtime-artifacts)

## Quick start

The published `0.11.0` package bundles the Node-targeted WASM artifact for transport API `2`.

```sh
npm install --save-exact @mermanjs/node-wasm@0.11.0
```

```js
import { createNodeEngine } from "@mermanjs/node-wasm";

const engine = await createNodeEngine();

try {
  const svg = await engine.renderSvg("flowchart TD\nA --> B");
  console.log(svg);
} finally {
  await engine.dispose();
}
```

The package embeds a Node-targeted wasm-bindgen artifact and does not depend on `@mermanjs/web`.
It is intended for Node-only server-side rendering and static generation. The WASM transport is
single-threaded, so an `AbortSignal` cannot interrupt an operation after it enters WASM;
operation deadlines remain available through `timeoutMs`.
In JavaScript or TypeScript with explicit resource management,
`await using engine = await createNodeEngine()` disposes the engine when its scope exits.

`renderSvg()` and `renderSvgSync()` use the `parity` pipeline by default. This preserves the
Mermaid-compatible SVG structure for trusted input and parity-sensitive consumers. For a resvg/usvg
consumer that cannot display HTML labels, select `resvg-safe` explicitly through `optionsJson`:

```js
const svg = await engine.renderSvg(source, {
  optionsJson: JSON.stringify({ svg: { pipeline: "resvg-safe" } }),
});
```

The pipeline values are `parity`, `static`, `readable`, and `resvg-safe`. Use `static` for fixed
illustrations to omit unused generated palette rules. `readable` is a text overlay for
consumers that ignore HTML labels; browsers can display both copies and show overlapping text.
Use `parity` for browser display, with a host-owned DOM-admission policy when embedding SVG into
HTML. Pipeline selection alone does not establish browser DOM safety. The `resvg-safe` pipeline
defaults to static palette generation and does not provide browser `Document` or owner-document
admission APIs; use `@mermanjs/web*` for browser DOM mounting.

The native package is the recommended choice when a supported platform binary is available. Use
this package when a deployment target cannot load the native package or when a single portable
Node artifact is more useful than native startup and throughput.

The package includes math, Dagre, Cytoscape, ELK, and experimental Shoal layouts (select Shoal
explicitly with `layout: shoal` or `site_config.layout`), plus versioned `DrawList v1` JSON
(`drawListJson()` and `drawListJsonSync()`), matching the native SVG recipe.
`engine.renderSvg('flowchart LR\nA["$$x^2$$"]')` renders outlined formula geometry and the runtime
catalog advertises `math`. The default `interactive` resource profile admits formulas; an
explicitly `constrained` profile rejects them even when math is compiled. For untrusted input,
enforce host execution, memory, and concurrency limits alongside the selected resource profile.
Node.js 22.0.0 is the minimum runtime.

## Compiled themes

Theme v2 is available in builds from the current source tree. `engine.themeCatalog()` returns the
same schema 2 catalog as the native package, with editable presets, appearances, swatches, and
native capabilities by diagram family. Use a preset ID, a v2 theme document, or a selector in the
Options JSON `theme` field. Use `theme: "none"` to clear a constructor selection for a request.

```js
const document = await engine.exportThemePreset("studio");
const preview = await engine.resolveTheme(document, { appearance: "dark" });
if (!preview.ok) throw new Error(preview.message);
const svg = await engine.renderSvg("flowchart LR\nA --> B", {
  optionsJson: JSON.stringify({ theme: { document, appearance: "dark" } }),
});
```

`resolveTheme()` accepts raw JSON text for document-relative errors. Its optional `auto_fix_contrast`
flag adjusts foreground colors in the resolved preview. SVG callers can read `theme_outcome` from
the `metadata_json` returned by `executeOperation()` or `executeOperationSync()`. Both transports
use the same generic `export-theme-preset` and `resolve-theme` operations.
[Native package examples](https://github.com/Latias94/merman/blob/main/platforms/node/packages/node/README.md#compiled-themes)

## Loaded icon packs

The native and Node-WASM packages accept the same
`createNodeEngine({ iconPacks: [{ json, registrationName? }] })` constructor argument. `json` is
an already loaded Iconify pack JSON string; the host owns acquisition. `registrationName`
optionally replaces the pack prefix. The registry is immutable and scoped to that engine;
per-request options preserve it, and `dispose()` releases it after queued work settles.
An omitted argument or `[]` preserves ordinary rendering.

Use the [native package example](https://github.com/Latias94/merman/blob/main/platforms/node/packages/node/README.md#loaded-icon-packs)
with the import changed to `@mermanjs/node-wasm`. Keep packs outside `bindingOptions`.
The `icon-registry` constructor catalog exposes the same fixed resource ceilings on both
transports. Construction errors preserve `MermanOperationError.iconRegistryDetails` and,
for resource failures, `resourceDetails`.
