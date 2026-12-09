# @mermanjs/web-analysis

[![npm](https://img.shields.io/npm/v/%40mermanjs%2Fweb-analysis.svg)](https://www.npmjs.com/package/@mermanjs/web-analysis) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Detect, validate, and analyze Mermaid source in a browser without shipping SVG rendering, ASCII
output, or retained editor sessions.

The current source uses Web transport API `12`, facts schema `3`, and Options JSON schema `4`. Keep the facade, generated glue, and WASM at the same exact version and source revision. Check the [host installation guide](https://github.com/Latias94/merman/blob/main/docs/release/PREBUILT_PRODUCTS.md#published-versions) for verified versions and channel availability.

Published `0.10.0-alpha.2` retains Web transport API `9`. Version `0.10.0-alpha.1` retains Web transport API `8`, facts schema `2`, and Options JSON schema `3`. Upgrade all package assets together and update facts consumers for the [source appearance changes](https://github.com/Latias94/merman/blob/main/docs/release/UNRELEASED_CONTRACT_VERSIONS.md#source-appearance-and-render-evidence-follow-up).

## Quick start

```sh
npm install --save-exact @mermanjs/web-analysis@0.12.3
```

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

if (!result.valid) {
  console.error(result.diagnostics);
}
```

The URI extension selects standalone Mermaid, Markdown, or MDX modeling. Diagnostics and fixes use
host-document coordinates.

## Scope

Use this package for browser linting, detection, and metadata workflows. It intentionally cannot
render SVG or ASCII and cannot create editor sessions. Load it only in a browser main thread or Web
Worker. Node.js and SSR analysis integrations should use `merman-cli`; use `@mermanjs/node` only
for in-process SVG rendering.

See the [browser package guide](https://github.com/Latias94/merman/blob/main/platforms/web/README.md)
for custom WASM loading, resource policy, package selection, and source-checkout development. See
the [integration guide](https://github.com/Latias94/merman/blob/main/docs/integrations/README.md)
for lint ownership and adapter boundaries, and the
[current changelog](https://github.com/Latias94/merman/blob/main/CHANGELOG.md) for changes and
upgrade actions.
