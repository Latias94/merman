# @mermanjs/web-editor

[![npm](https://img.shields.io/npm/v/%40mermanjs%2Fweb-editor.svg)](https://www.npmjs.com/package/@mermanjs/web-editor) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Parser-backed diagnostics, symbols, and editor intelligence for browser-based Mermaid editors. Use
retained sessions from a dedicated module Worker when the editor benefits from an isolated runtime.

The current source uses Web transport API `12`, facts schema `3`, and Options JSON schema `4`. Keep the facade, generated glue, and WASM at the same exact version and source revision. Check the [host installation guide](https://github.com/Latias94/merman/blob/main/docs/release/PREBUILT_PRODUCTS.md#published-versions) for verified versions and channel availability.

Published `0.10.0-alpha.2` retains Web transport API `9`. Version `0.10.0-alpha.1` retains Web transport API `8`, facts schema `2`, and Options JSON schema `3`. Upgrade all package assets together and update facts consumers for the [source appearance changes](https://github.com/Latias94/merman/blob/main/docs/release/UNRELEASED_CONTRACT_VERSIONS.md#source-appearance-and-render-evidence-follow-up).

## Quick start

```sh
npm install --save-exact @mermanjs/web-editor@0.11.0
```

```ts
import { createEditorSession, initMerman } from "@mermanjs/web-editor";

await initMerman();

const session = createEditorSession(
  `flowchart TD
  A -->`,
  1,
  "file:///diagram.mmd",
);

try {
  const diagnostics = session.diagnostics();
  const symbols = session.searchDocumentSymbols("A");
  console.log({ diagnostics, symbols });
} finally {
  session.dispose();
}
```

For one-shot queries without retained state, use functions such as
`editorSearchDocumentSymbols(source, query, uri)`. Search remains scoped to the supplied document;
it does not scan a workspace.

## Scope and lifecycle

The package includes analysis and editor workflows but no callable SVG or ASCII rendering. Load it
only in a browser main thread or Web Worker. Dispose every retained session, and terminate a Worker
after failure, replacement, or application teardown.

See the [browser package guide](https://github.com/Latias94/merman/blob/main/platforms/web/README.md)
for runtime lifecycle, resource policy, package selection, and source-checkout development. See the
[current changelog](https://github.com/Latias94/merman/blob/main/CHANGELOG.md) for changes and
upgrade actions.
