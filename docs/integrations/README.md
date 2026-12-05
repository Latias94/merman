# Merman integrations

Choose a surface by host and workflow, not by Merman's internal crate layout. Browser packages are
browser-only, the Node.js packages are scoped to deterministic rendering and geometry, and
lint-only hosts do not need to carry rendering or editor-session code. If you are deciding between
default Mermaid v12 parity, fast compact SVG (`Shoal` + `compact`), direct native PNG/JPEG/PDF/Outlined
export, or progressive slim browser loading, start with
[Choosing modes and best practices](CHOOSING_MODES.md).

## Choose by host

| Host or task | Start with | Boundary |
| --- | --- | --- |
| Browser SVG, DrawList, and layout rendering | [`@mermanjs/web-render`](../../platforms/web/packages/render/README.md) | Complete SVG, Shoal/ELK/Dagre/Cytoscape, math, Theme v2, and DrawList v1 without analysis, editor, or ASCII |
| Browser progressive slim loading (Flowchart / Sequence fast path) | `@mermanjs/web/slim` ([browser guide](../../platforms/web/README.md#progressive-slim-loading-mermanjswebslim)) | ~3.2 KB gzipped JS orchestrator that loads slim WASM first and upgrades transparently to full WASM on demand |
| Browser application with several workflows | [`@mermanjs/web`](../../platforms/web/packages/full/README.md) | Rendering, DrawList v1, analysis, ASCII, and editor APIs in one browser artifact |
| Browser or Worker analysis | [`@mermanjs/web-analysis`](../../platforms/web/packages/analysis/README.md) | Detection, validation, facts, and diagnostics without rendering or auto-fix edits |
| Native Node.js or static-site rendering | [`@mermanjs/node`](../../platforms/node/packages/node/README.md) or [`@mermanjs/node-wasm`](../../platforms/node/packages/node-wasm/README.md) | Node.js 22+ deterministic SVG, layout, edge geometry, DrawList v1, Shoal, Theme v2, and math (see [Astro / SSG guide](astro.md)) |
| Shell, CI, or a subprocess | [`merman-cli`](../../crates/merman-cli/README.md) | Native SVG/outlined-SVG/PNG/JPEG/PDF/ASCII/DrawList rendering, linting/fixes, Markdown batches, and JSON output |
| Generic editor or LSP client | [`merman-lsp`](../../crates/merman-lsp/README.md) | Language intelligence and fix-backed code actions only; preview rendering stays separate |
| VS Code | [Merman VS Code extension](../../tools/vscode-extension/README.md) | Local LSP plus optional preview, export, diagnostics, and source actions |
| Rust application | [`merman`](https://docs.rs/merman), [`merman-analysis`](../../crates/merman-analysis/README.md), or [`merman-editor-core`](../../crates/merman-editor-core/README.md) | In-process typed APIs selected by capability |

The stable browser and Node.js package groups are published on npm's `latest` dist-tag. Pin an
exact version when reproducible installs matter, and check the
[package surface guide](../release/PACKAGE_SURFACES.md) for current delivery boundaries.

## Browser analysis

Use `@mermanjs/web-analysis` for browser linting, diagram detection, and metadata workflows. The
document URI is required because its extension selects standalone Mermaid, Markdown, or MDX source
modeling.

```ts
import { analyzeDocument, initMerman } from "@mermanjs/web-analysis";

await initMerman();

const markdownSource =
  "# Diagram\n\n```mermaid\nflowchart TD\n  A -->\n```\n";
const result = analyzeDocument(
  markdownSource,
  "file:///workspace/README.md",
  { lint: { profile: "recommended" } },
);
```

Diagnostics retain host-document spans, related locations, and help text; `@mermanjs/web-analysis`
does not include auto-fix generation (use `merman-lsp`, `merman-cli lint --fix`, or Rust
`merman-analysis` with the `fixes` feature when fix edits are required). Use the complete
`@mermanjs/web` package when the same browser realm also needs rendering, DrawList, ASCII,
analysis, and editor sessions.

Browser packages require a browser main thread or Web Worker. Do not load them from Node.js, SSR,
or a Node-based lint runner through a compatibility shim.

## CLI and CI

Invoke `merman-cli` as a child process when a native process boundary fits the host. Its JSON output
is suitable for adapters and CI reporting.

```sh
merman-cli lint --format json diagram.mmd
merman-cli lint --markdown --format json README.md
```

## Native Node.js and SSG

`@mermanjs/node` provides in-process deterministic SVG, layout JSON, edge geometry JSON, DrawList v1
JSON, Shoal layout, Theme v2, and math formulas for supported Node.js 22+ hosts. Install only the
root loader package; it selects an exact-version native platform package. Deployments that cannot
load a native N-API addon can install [`@mermanjs/node-wasm`](../../platforms/node/packages/node-wasm/README.md)
explicitly. Neither package has a browser fallback, postinstall download, binary PNG/JPEG/PDF
export, analysis, or ASCII surface.

See the [Node.js package guide](../../platforms/node/packages/node/README.md) for lifecycle,
concurrency, supported platforms, and capability boundaries, and the
[Astro integration guide](astro.md) for static-site rendering. Use the
[CLI guide](../../crates/merman-cli/README.md) when a subprocess integration or image/PDF export
is a better fit.

## Editors and VS Code coexistence

Use [`merman-lsp`](../../crates/merman-lsp/README.md) for completion, hover, document symbols,
navigation, rename, selection and folding ranges, Tree-sitter syntax highlighting, diagnostics, and
fix-backed code actions. The LSP does not render previews; let the editor's Markdown preview,
another Mermaid preview extension, or `merman-cli` own rendering.

The [VS Code extension](../../tools/vscode-extension/README.md) combines the local LSP with optional
preview and export. To coexist with another Mermaid preview or lint extension, disable only the
overlapping surface while leaving the rest active:

```json
{
  "merman.preview.enabled": false,
  "merman.sourceActions.enabled": false,
  "merman.diagnostics.enabled": false
}
```

Disabling diagnostics or source actions leaves the language server running for navigation, hover,
completion, and rename. See the [VS Code extension README](../../tools/vscode-extension/README.md)
for the full setting list.

## Lint ownership and interop

External tools can use Merman diagnostics as evidence without transferring all lint policy to
Merman. Keep repository discovery, ignore rules, CI formatting and exit policy, Mermaid.js
fallback, and non-Merman style rules in the integrating tool when those are part of its contract.

- Merman-owned rules retain their `merman.*` IDs. Do not map unrelated markdownlint, remark,
  textlint, or project-specific rules into that namespace.
- Preserve host-document byte/UTF-16 spans and related locations from Merman's structured output
  instead of re-scanning Mermaid fences heuristically.
- Apply fixes only when the host explicitly requested fix generation and verified the document
  revision has not changed.

See the [diagnostic protocol](../lsp/DIAGNOSTIC_PROTOCOL.md) for canonical rule IDs, spans, and
fix structures, and [resource policy](RESOURCE_POLICY.md) for bounded host execution.

## Non-goals

Merman does not provide a Mermaid.js-authoritative runtime fallback, replace every Mermaid lint
ecosystem, require users to disable VS Code's built-in Mermaid Markdown preview, or treat a
browser-only WASM package as a Node.js transport.
