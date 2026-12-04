# tree-sitter-mermaid

[![crates.io](https://img.shields.io/crates/v/tree-sitter-mermaid.svg)](https://crates.io/crates/tree-sitter-mermaid) [![Documentation](https://docs.rs/tree-sitter-mermaid/badge.svg)](https://docs.rs/tree-sitter-mermaid) [![npm](https://img.shields.io/npm/v/%40mermanjs%2Ftree-sitter-mermaid.svg)](https://www.npmjs.com/package/@mermanjs/tree-sitter-mermaid) [![MIT license](https://img.shields.io/badge/license-MIT-59636e.svg)](#license-and-provenance)

A tolerant, incremental [Tree-sitter] grammar for Mermaid source. It provides structured concrete
syntax trees and editor queries for 37 public diagram families: the original 35-family Mermaid
11.16.1 syntax baseline, plus Agentflow and Usecase from Mermaid 12.0.0. The ZenUML integration
follows ZenUML Core 3.50.1.
Sequence actor-menu names (`link`, `links`, `properties`, and `details`) also work as message
endpoints, following the focused Mermaid 12.1.0 lexer fix without changing the other families'
syntax baseline.

Use this package for syntax highlighting, syntax-aware selection, folding, and other editor features
that must keep working while a document is incomplete. Use [`@mermanjs/web`] or the Merman Rust
crates when you need strict validation, semantic models, diagnostics, rendering, navigation, or safe
refactoring. A recovered Tree-sitter tree is useful editor state; it is not proof that Mermaid will
accept or render the document.

The `frontmatter` node represents a single block at the start of the source, after an optional
BOM. Its `---` fences must have identical indentation and each must end with a line break. An
empty block needs a blank body line between its fences. More deeply indented `---` lines can
remain inside YAML content. The grammar preserves source text for queries. Use Merman for YAML validation.

## Packages

| Consumer | Package or artifact | Provides |
| --- | --- | --- |
| Node.js | [`@mermanjs/tree-sitter-mermaid`] | Native Node binding, TypeScript declarations, queries, and language WASM |
| Browser or Worker | [`@mermanjs/tree-sitter-mermaid`] + [`web-tree-sitter`] | Language WASM and portable queries for the generic browser runtime |
| Rust | [`tree-sitter-mermaid`] | `LANGUAGE`, `NODE_TYPES`, and the portable queries |
| C/C++ and editors | Repository source, or a matching [GitHub Release] | Generated C parser/scanner, public header, Make, CMake, and pkg-config metadata |

The grammar has its own version line, independent of Merman. Its npm and Cargo artifacts share that
grammar version, but their registry names differ: the npm package is scoped under `@mermanjs`, while
the Rust crate and C library retain the standard `tree-sitter-mermaid` name.

Version `0.3.6` aligns frontmatter fences and editor queries, updates grammar/query coverage for
Mermaid 12.4.1 (including both Agentflow headers, mixed quoted/plain Flowchart labels, and class
shorthand before node metadata), and pairs with Tree-sitter `0.27.2`. The installation examples
below use the published `0.3.5` packages. Check [Publish Order](https://github.com/Latias94/merman/blob/main/docs/release/PUBLISH_ORDER.md)
for registry availability.
Portable queries, Mermaid/ZenUML baselines, language ABI 15, runtime versions, and the Rust
`cc` minimum of `1.10.0` remain unchanged. See [CHANGELOG.md](https://github.com/Latias94/merman/blob/main/distribution/tree-sitter-mermaid/CHANGELOG.md) for package changes.
Match the examples to the version installed in your project; earlier versions have their own tagged
documentation. Custom query consumers should review the
[migration guide](https://github.com/Latias94/merman/blob/main/distribution/tree-sitter-mermaid/docs/query-migration.md).

## Node.js

```console
npm install tree-sitter@0.25.1 @mermanjs/tree-sitter-mermaid@0.3.5
```

With npm 12 or later, review and approve the native install scripts, then rebuild:

```console
npm install-scripts approve tree-sitter @mermanjs/tree-sitter-mermaid
npm rebuild tree-sitter @mermanjs/tree-sitter-mermaid
```

Commit the resulting `allowScripts` entries in your application's `package.json` so subsequent
installs use the same version-specific approvals. Browser-only consumers do not need native scripts.

```js
const Parser = require('tree-sitter');
const Mermaid = require('@mermanjs/tree-sitter-mermaid');

const parser = new Parser();
parser.setLanguage(Mermaid);

const tree = parser.parse('flowchart TD\nA --> B\n');
console.log(tree.rootNode.toString());
```

The `tree-sitter` peer dependency is optional so a browser-only install does not pull in the native
Node runtime. Node applications should use the native binding rather than the browser WASM.

Node ESM consumers use default imports for the CommonJS native bindings:

```js
import Parser from 'tree-sitter';
import Mermaid from '@mermanjs/tree-sitter-mermaid';
```

## Browser and Workers

```console
npm install web-tree-sitter@0.27.2 @mermanjs/tree-sitter-mermaid@0.3.5
```

The package exports `@mermanjs/tree-sitter-mermaid/tree-sitter-mermaid.wasm`. Copy that asset to a
public URL with your bundler, then load it with the generic `web-tree-sitter` runtime:

```js
import { Language, Parser } from 'web-tree-sitter';

await Parser.init();
const language = await Language.load('/assets/tree-sitter-mermaid.wasm');

const parser = new Parser();
parser.setLanguage(language);
const tree = parser.parse('sequenceDiagram\nAlice->>Bob: Hello\n');
```

A no-build browser prototype can pin the exact grammar version on jsDelivr:

```js
const language = await Language.load(
  'https://cdn.jsdelivr.net/npm/@mermanjs/tree-sitter-mermaid@0.3.5/tree-sitter-mermaid.wasm',
);
```

The grammar package deliberately does not wrap runtime initialization, Worker lifecycle, or bundler
URL resolution in another JavaScript SDK. Merman's Playground follows the same boundary: a syntax
Worker runs this WASM and the portable highlight query, while a separate semantic Worker owns
diagnostics, completion, navigation, and rename.

## Rust

```console
cargo add tree-sitter@=0.27.2 tree-sitter-mermaid@=0.3.5
```

```rust
let language: tree_sitter::Language = tree_sitter_mermaid::LANGUAGE.into();
let mut parser = tree_sitter::Parser::new();
parser.set_language(&language)?;

let tree = parser
    .parse("flowchart TD\nA --> B\n", None)
    .expect("Tree-sitter returned no tree");
assert!(!tree.root_node().has_error());
# Ok::<(), Box<dyn std::error::Error>>(())
```

The crate exports a `tree-sitter-language::LanguageFn` and does not force a Tree-sitter runtime
version on applications.

## C and C++

The committed parser and scanner build without the grammar generator:

```console
cmake -S . -B build -DBUILD_SHARED_LIBS=OFF
cmake --build build
cmake --install build --prefix /usr/local
```

Unix-like consumers may alternatively use `make` and `make install`.

```c
#include <tree_sitter/api.h>
#include <tree_sitter/tree-sitter-mermaid.h>

int main(void) {
  TSParser *parser = ts_parser_new();
  ts_parser_set_language(parser, tree_sitter_mermaid());
  ts_parser_delete(parser);
  return 0;
}
```

The grammar pairs with Tree-sitter CLI, Rust, and Web runtime 0.27.2. The Rust language adapter uses compatible `^0.1.9` and the generated language ABI remains 15. See [query migration](https://github.com/Latias94/merman/blob/main/distribution/tree-sitter-mermaid/docs/query-migration.md) when upgrading queries and the [grammar release guide](https://github.com/Latias94/merman/blob/main/docs/release/TREE_SITTER_MERMAID.md) when maintaining the package.

## Compatibility

| Contract | Version |
| --- | --- |
| Original 35-family Mermaid syntax baseline | 11.16.1 |
| Agentflow and Usecase syntax | 12.0.0 |
| ZenUML Core syntax baseline | 3.50.1 |
| Tree-sitter language ABI | 15 |
| Generator CLI | 0.27.2 |
| Rust language crate requirement / audited version | ^0.1.9 / 0.1.9 |
| Tested Rust runtime | 0.27.2 |
| Tested Web runtime | 0.27.2 |
| Native Node runtime contract | 0.25.x |

Before 1.0, a minor release may change named nodes, fields, canonical captures, the language ABI, or
the selected Mermaid baseline. Pin a compatible minor version for application integrations and an
immutable release commit for editor integrations.

## Queries and Editors

`tree-sitter.json` selects the canonical portable queries under `queries/portable/`:

- `highlights.scm` for base syntax highlighting;
- `injections.scm` for embedded languages;
- `locals.scm` for syntax-local scopes; and
- `tags.scm` for syntax-level symbols.

The `queries/neovim`, `queries/helix`, and `queries/zed` directories are pre-1.0 adoption assets.
Those editors own their final query copies and release cadence, so publishing this package does not
update an editor automatically. Downstream integrations should pin a released Merman commit and use
`distribution/tree-sitter-mermaid` as the grammar subdirectory.

## Development

From the Merman repository root, install the pinned package-local toolchain:

```console
npm ci --ignore-scripts --prefix distribution/tree-sitter-mermaid
npm rebuild tree-sitter-cli --prefix distribution/tree-sitter-mermaid
```

The package manifest approves only the pinned Tree-sitter CLI and native runtime install scripts.
`--ignore-scripts` still suppresses them during the initial install; the explicit rebuild downloads
the CLI executable.

Run the ordinary grammar and binding checks:

```console
npm run check:generated --prefix distribution/tree-sitter-mermaid
npm run test:corpus --prefix distribution/tree-sitter-mermaid
cargo nextest run --locked -p tree-sitter-mermaid --no-fail-fast
npm run test:node --prefix distribution/tree-sitter-mermaid
npm run test:c --prefix distribution/tree-sitter-mermaid
```

Language-WASM freshness and execution are separate, slower checks:

```console
npm run check:wasm --prefix distribution/tree-sitter-mermaid
npm run test:wasm --prefix distribution/tree-sitter-mermaid
```

Regenerate both parser sources and language WASM after changing the version in `tree-sitter.json`:
the pinned generator embeds that version in `TSLanguage.metadata`.

`metadata/provenance.json` pins the [WASI SDK 34 release](https://github.com/WebAssembly/wasi-sdk/releases/tag/wasi-sdk-34)
and its LLVM commit. The official Windows compiler reports `23.1.0-rc3`; Linux and macOS report
`23.1.0-wasi-sdk` because the [SDK build configuration](https://github.com/WebAssembly/wasi-sdk/blob/wasi-sdk-34/cmake/wasi-sdk-toolchain.cmake#L81-L91)
overrides `LLVM_VERSION_SUFFIX` only outside Windows. Generation verifies the SDK's `VERSION`
and the exact host-specific compiler banner, including the LLVM commit. `-fno-ident` prevents
that banner from entering the WASM producers section; `--no-wasm-opt` excludes unpinned optimizers.
Freshness checks compare complete source and WASM bytes without normalization or host-specific
artifact hashes.

See the [development guide] and [release guide] for grammar ownership, generation, testing, and
publication details.

## License and Provenance

The package is MIT licensed. Source-derived syntax and template attributions are recorded in
`metadata/provenance.json`, `metadata/derivations.json`, `THIRD_PARTY_NOTICES.md`, and
`THIRD_PARTY_LICENSES/`. The added families have their own pinned source identity; adding them
does not relabel the existing family translations as Mermaid 12.0.0.

[Tree-sitter]: https://tree-sitter.github.io/tree-sitter/
[`@mermanjs/web`]: https://www.npmjs.com/package/@mermanjs/web
[`@mermanjs/tree-sitter-mermaid`]: https://www.npmjs.com/package/@mermanjs/tree-sitter-mermaid
[`web-tree-sitter`]: https://www.npmjs.com/package/web-tree-sitter
[`tree-sitter-mermaid`]: https://crates.io/crates/tree-sitter-mermaid
[GitHub Release]: https://github.com/Latias94/merman/releases
[development guide]: https://github.com/Latias94/merman/blob/main/docs/development/TREE_SITTER_MERMAID.md
[release guide]: https://github.com/Latias94/merman/blob/main/docs/release/TREE_SITTER_MERMAID.md
