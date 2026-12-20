# Merman for Node.js

[![@mermanjs/node on npm](https://img.shields.io/npm/v/%40mermanjs%2Fnode.svg?label=%40mermanjs%2Fnode)](https://www.npmjs.com/package/@mermanjs/node) [![@mermanjs/node-wasm on npm](https://img.shields.io/npm/v/%40mermanjs%2Fnode-wasm.svg?label=%40mermanjs%2Fnode-wasm)](https://www.npmjs.com/package/@mermanjs/node-wasm) [![Node.js >= 22](https://img.shields.io/badge/node-%3E%3D22-59636e.svg)](https://nodejs.org/) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

`@mermanjs/node` is Merman's experimental native package for deterministic SVG rendering in
Node.js 22+ and static-site builds. A small loader selects one exact-version native package for the
current host; it has no browser-WASM fallback or postinstall downloader.

The quick start uses `0.12.5` with Node transport API `3` and Options JSON schema `4`. [Host installation guide](../../docs/release/PREBUILT_PRODUCTS.md#published-versions) · [Node changelog](CHANGELOG.md) · [0.11.0 to 0.12.0 upgrade guide](../../docs/release/V0110_TO_V0120_UPGRADE_GUIDE.md)

Application developers should start with the [`@mermanjs/node` package guide](packages/node/README.md).

## Quick start

The nine-package group contains the loader, seven native platform packages, and explicit `@mermanjs/node-wasm` transport. Keep wrappers and native/WASM artifacts at the same exact version and source revision. `0.12.5` targets Mermaid `12.4.1`, bundles `layout-shoal` out of the box, and uses Node transport API `3` and Options JSON schema `4`. ESM `import` supports Node.js 22.0+, and flagless CommonJS `require("@mermanjs/node")` requires Node.js 22.12+ (where `require(esm)` is enabled by default). [Options JSON](../../docs/bindings/OPTIONS_JSON.md) · [Mermaid 12.4 migration](../../docs/migrations/mermaid-12-4.md)

```sh
npm install --save-exact @mermanjs/node@0.12.5
```

```js
import { createNodeEngine } from "@mermanjs/node";

const engine = await createNodeEngine({ preset: "fast" });

try {
  const svg = await engine.renderSvg("flowchart TD\nA --> B");
  console.log(svg);
} finally {
  await engine.dispose();
}
```

For mixed families, `preset: "fast"` selects automatic SVG production. You can also use
`engine.renderSvg(source, { options: { svg: { profile: "auto" } } })` per request.
Leave the backend unset so each family can select a supported layout. To opt out of implicit Shoal
(on 0.13.0+), pass `{ options: { layout: { prefer_shoal: false } } }` (current source builds also
accept the request shorthand `{ layout: { prefer_shoal: false } }`). An explicit `layout.backend`
is a site default and can fail for unsupported families such as Sequence.
A prepared source fixes the backend, site configuration and compatibility at parse time.

## Diagram themes

The current source tree's native and Node-WASM builds share the theme v2 API. Call
`engine.themeCatalog()` for the editable presets, their appearances and swatches, Mermaid
classic theme IDs, and native capabilities by diagram family.

```js
console.log(engine.themeCatalog().presets);
const svg = await engine.renderSvg("flowchart LR\nA --> B", {
  options: { theme: { preset: "studio", appearance: "dark" } },
});
```

Pass a preset ID as a string to use its default appearance. Pass a v2 theme document directly,
or use a selector with `preset` or `document` to choose an appearance and precedence. An omitted
request theme inherits the constructor selection. `theme: "none"` clears it for the request.

`await engine.exportThemePreset("studio")` returns an editable theme document.
`await engine.resolveTheme(document, { appearance: "dark" })` previews resolved values and contrast
notices. Pass raw JSON text to preserve document-relative diagnostic locations. Read `theme_outcome`
from the generic SVG result's `metadata_json` for the applied mode, appearance, and notices.
See the [native package example](packages/node/README.md#compiled-themes) and the
[Node-WASM package guide](packages/node-wasm/README.md#compiled-themes).

## SVG output pipelines

Set `diagramId` on `renderSvg()` or `renderSvgSync()` to give one SVG a stable ID. Use
`options.svg.diagram_id` when the request also sets other overrides. The render and SVG plan
helpers accept one of `options` (a typed object) or `optionsJson` (raw JSON text). SVG plan calls
accept a diagram ID through `svg.diagram_id` in either options form.

```js
const svg = await engine.renderSvg(source, { diagramId: "deployment-preview" });
```

`renderSvg()` and `renderSvgSync()` use the `parity` pipeline by default. This preserves the
Mermaid-compatible SVG structure and is the right choice for trusted input or parity-sensitive
consumers. `parity` is not a browser DOM-admission or sanitization check.

For a resvg/usvg consumer that cannot display HTML labels, select `resvg-safe` explicitly:

```js
const options = {
  optionsJson: JSON.stringify({ svg: { pipeline: "resvg-safe" } }),
};
const svg = await engine.renderSvg(source, options);
```

The supported pipeline values are `parity`, `static`, `readable`, and `resvg-safe`. Use `static`
for fixed illustrations to omit unused generated palette rules. `readable` is an advanced
text overlay for consumers that ignore HTML labels; browsers can display both copies and show
overlapping text. Use `parity` for browser display. `resvg-safe` also removes unsupported styles,
so it is not a lossless replacement for `readable`. HTML embedding still requires a host-owned
admission policy; selecting a pipeline alone does not establish browser DOM safety.

The `resvg-safe` pipeline removes browser-only content such as active elements and `foreignObject`
labels. It does not
provide browser `Document` or owner-document admission APIs; use `@mermanjs/web*` for browser DOM
mounting.

## DrawList JSON

Both transports expose `drawListJson(source, { options })` and `drawListJsonSync(source, { options })`.
Use `options: { draw_list: { expand_markers: true } }` to bake endpoint markers into paths.
`executeOperation({ operationId: "draw-list-json", source, options })` and its synchronous
counterpart also return operation metadata. See the supported diagrams and required settings in
[Draw List Options](../../docs/bindings/OPTIONS_JSON.md#draw-list-options).

The native package supports macOS arm64/x64, Linux arm64/x64 glibc/musl, and Windows x64 MSVC.
Both Node transports include deterministic SVG with math plus Cytoscape and ELK layouts. Binary
export, analysis, ASCII, text-measurement callbacks, browser fallback, and runtime downloads remain
outside this surface.

The [host integration recipes](../../crates/merman/examples/README.md#host-integration-recipes)
describe the library boundary across Rust and other delivery surfaces. This native package can
serve the SVG recipe; it does not expose the ASCII/agent-log or PNG recipe. Use a matching Rust or
CLI build for those outputs instead of inferring package support from workspace capabilities.
The host owns semantic theme selection, caching, scheduling, persistence, and viewer or clipboard
actions. SVG presentation values remain separate from the terminal palette used by ASCII-capable
artifacts.

## Performance best practices

Start with [Choosing modes and best practices](../../docs/integrations/CHOOSING_MODES.md) for the
three recommended recipes (default Parity, Fast Compact SVG, and Direct Native Export). For Node.js
hosts specifically:

- **Reuse one `MermanEngine` instance and warm it upfront:** Construct the engine once per worker or
  build run with `createNodeEngine({ eagerInit: true })` and call `engine.warmup()` before traffic
  arrives so addon loading and engine setup happen once instead of on the first diagram. Call
  `await engine.dispose()` (or use `await using`) during teardown.
- **Pass typed options objects for layout and profile switches:** Passing
  `{ options: { svg: { profile: "auto", diagram_id: "preview" } } }` on `renderSvg()`,
  `renderSvgSync()`, or `renderSvgBufferSync()` takes the direct typed N-API fast path with zero
  JSON serialization/parsing overhead. Reserve `executeOperation()` / `executeOperationSync()` for
  calls that need `metadata_json` (such as `theme_outcome`).
- **Use `renderSvgBufferSync()` when writing bytes directly:** Returns a UTF-8 `Buffer` directly
  from Rust without decoding to a UTF-16 V8 string — ideal for HTTP responses, caches, and static
  site generators writing SVG files to disk.
- **Use `prepare(source)` for repeated renders of the same diagram:** Parses once and reuses the
  frozen semantic model across `prepared.renderSvgSync()` / `prepared.renderSvgBufferSync()` calls
  (dispose when done).
- **Batch independent diagrams with `renderBatch()` / `renderBatchSync()`:** Renders up to 64
  diagrams in one native boundary call, with cooperative `AbortSignal` support on async N-API.
- **Match sync vs. async to your host:** Use `renderSvgSync()`, `renderSvgBufferSync()`, or
  `renderBatchSync()` only in strictly synchronous static-site builds; use the async Promise methods
  for concurrent servers and queued workers.
- **Choose the layout and output profile for the workload:** Pass `{ layout: { backend: "shoal" }, svg: { profile: "compact" } }` (with `look: classic` and `htmlLabels: false` in diagram or site config) for the fastest, smallest SVG output; keep default `parity` when Mermaid v12 DOM selectors or HTML `<foreignObject>` labels are required.

## Loaded icon packs

Both Node packages accept `createNodeEngine({ iconPacks: [{ json, registrationName? }] })`.
`json` is an already loaded Iconify pack JSON string; `registrationName` optionally replaces its
prefix. This constructor service is separate from `bindingOptions` and request options. Each
engine owns an immutable registry, and an omitted or empty array preserves ordinary rendering.
The host owns file loading, network requests, and disposal. See the
[native package example](packages/node/README.md#loaded-icon-packs).

## Package layout

- `packages/node` contains the public ESM loader, JavaScript engine, declarations, and user README.
- Generated `@mermanjs/node-<platform>` packages contain the native binary for one supported host.
- `@mermanjs/node-wasm` is a separate explicit Node-targeted WASM package for deployments that
  cannot load a native addon. It does not reuse `@mermanjs/web`, and its single-threaded execution
  cannot observe a mid-call JavaScript `AbortSignal`.

Install `@mermanjs/node` for native execution or `@mermanjs/node-wasm` when a portable Node
artifact is preferred. The native loader's exact-version optional dependencies keep the selected
platform package aligned with the loader; it never silently changes transport.

The asynchronous request helpers report admission and validation errors as Promise rejections.
Their synchronous counterparts throw.

Native cancellation is cooperative after JavaScript queue admission. The bridge does not forcibly
remove work already submitted to libuv; the Promise settles when that worker observes cancellation
at transport admission or a later renderer checkpoint, preserving the canonical typed envelope.

## Develop and verify

```sh
npm ci --prefix platforms/node
npm test --prefix platforms/node
npm run check:packages --prefix platforms/node
```

`npm test` exercises the JavaScript API, bounded executor, catalog validation, loader behavior, and
benchmark contract with test transports. It also checks the locked dependency tree for each build
recipe. `check:packages` verifies the source manifests. Native artifact assembly and
installed-package smoke run in the target-specific release workflow.
The native target lanes install only the loader tarball, resolve its exact optional dependency
through a small local registry, inspect the resulting lockfile, and execute ordinary SVG and
outlined formula rendering on the matching CPU. Both transports also execute on Node 22.0.0.
The GNU lanes build and execute at glibc 2.31; ARM64 uses native ARM64 runners.

For Node transport API `3`, rebuild the loader, native addon and explicit Node-WASM artifact from
the same revision. The loader rejects API `2` artifacts during discovery. The installed native
`renderSvg()`, `renderSvgSync()`, `drawListJson()`, and `drawListJsonSync()` helpers send source
text and optional Options JSON separately and return raw result text directly.
The source, options, and equivalent escaped request ceilings are 8, 1, and 10 MiB, respectively.
The engine's selected resource profile may impose tighter limits.

The installed-product comparison times the strings returned by `renderSvg()` by default. Pass
`--svg-api sync` to the existing benchmark command to time `renderSvgSync()` in the cold and warm
lanes. The concurrency lane uses `renderSvg()` in both modes. The worker prepares fixed SVG options
before timing and hashes the returned string afterward.

The N-API build uses the workspace's `node-release` profile. It inherits `native-sdk`'s
optimization level 3, ThinLTO, one codegen unit, and panic unwinding for the `MERMAN_PANIC`
error boundary. Cargo strips symbols before the runtime probe and SHA-256 receipt generation.
The package verifier checks the raw addon and packed npm tarball against the
[per-target size budgets](../../docs/release/NODE_SIZE_BUDGETS.json).

Node-WASM uses the workspace's `wasm-size` profile. Both default builds select
`all-diagrams,draw-list,layout-cytoscape,layout-dagre,layout-elk,layout-shoal,math,parity-svg,rough-svg,svg`
and their own transport (`transport-napi` or `transport-wasm`) with Cargo defaults disabled.
The build receipt records the selected Cargo profile, features, and the digest of the root `Cargo.lock`.
On Windows x64 MSVC, `transport-napi` selects mimalloc for Rust allocations in the addon.

Building the Node-WASM candidate requires `wasm-pack 0.15.1` and Binaryen `version_133`.
Put that release's `wasm-opt` on `PATH` before running the build owner, as CI, release preflight,
and the Node release workflow do. The older optimizer downloaded by wasm-pack can fail in its
precomputation pass on the current module. The build uses Binaryen `-O` with a combined
inlining size limit of 65,536 bytes.

The Linux GNU builder uses the full Node Bullseye image to preserve the declared glibc 2.31
floor. Its inherited `buildpack-deps` tools and CA bundle are checked during image assembly;
the Dockerfile does not reinstall them from Bullseye's retired package repositories. Slim
images are not interchangeable with this build image. After pulling the base images, the
build steps can be verified without network access:

```sh
docker build --network=none --platform linux/amd64 --file platforms/node/Dockerfile.gnu --tag merman-node-gnu:check platforms/node
```

This keeps the existing compatibility builder usable; it does not restore security maintenance
for Bullseye. A maintained replacement needs separate glibc-floor and native-package evidence.

The package group is versioned and published in lockstep. See the [package surface
guide](../../docs/release/PACKAGE_SURFACES.md) for the artifact, target, provenance, and release
contract.

### Local Shoal comparison

Default `@mermanjs/node` and `@mermanjs/node-wasm` builds include `layout-shoal` out of the box
(select it with Mermaid frontmatter `layout: shoal` or Options JSON `site_config.layout`). To stage
an isolated comparison build under `target/bench/node-shoal/`, build and assemble a private pair on
the matching native target. The example uses Windows x64.

```text
node platforms/node/scripts/build-candidate.mjs --candidate napi --target win32-x64-msvc --local-shoal
node platforms/node/scripts/assemble-packages.mjs --target win32-x64-msvc --local-shoal
node platforms/node/scripts/verify-packages.mjs --packed-root target/bench/node-shoal/packages --local-shoal
```

The addon and receipt live under `target/bench/node-shoal/artifacts/<target>`. Pack both
directories under `target/bench/node-shoal/packages` and install their tarballs together in a fresh
consumer. Use that consumer's `@mermanjs/node` entry for the workload collector. To select Shoal
for a request, use Mermaid frontmatter `layout: shoal` or Options JSON `site_config.layout`.

Build and verify the private Node-WASM comparison from the same source revision.

```text
node platforms/node/scripts/build-candidate.mjs --candidate node-wasm --local-shoal
node platforms/node/scripts/assemble-packages.mjs --wasm --local-shoal
node platforms/node/scripts/verify-packages.mjs --packed-root target/bench/node-shoal/wasm-packages --local-shoal
```

The WASM binary and receipt live under `target/bench/node-shoal/artifacts/node-wasm`. Use
`target/bench/node-shoal/wasm-packages/node-wasm/dist/index.mjs` for the workload collector or
pack and install that package in a fresh consumer. On each transport, use the same local
artifact for the family-default and Shoal runs so the comparison isolates the layout choice.

### Local Grid and Layered builds

Use `--local-grid` or `--local-layered` on `build-candidate.mjs`, `assemble-packages.mjs`, and
`verify-packages.mjs` with the same target and selection throughout. Choose one local layout per
artifact. The private native pair uses `target/bench/node-grid/packages` or
`target/bench/node-layered/packages`. The private Node-WASM package uses `wasm-packages` under the
same engine directory. Build inputs and receipts live under its `artifacts` directory.

Set `config.layout` to `grid` or `layered` in Mermaid frontmatter, or supply the same value as
`site_config.layout` in Options JSON. The runtime catalog identifies the compiled engine and
`svgPlanJson()` checks admission for the particular source. Use the matching `--local-grid` or
`--local-layered` flag with `smoke-installed-package.mjs` to verify the installed package's plan,
layout JSON, and SVG.
