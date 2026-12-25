# Merman

**Mermaid diagrams, rendered in Rust.**

Parse, lay out, and render [Mermaid] diagrams for documentation, editor previews, reports, and
applications. Merman runs headlessly: its native rendering path needs no browser or JavaScript
runtime. Use it as a Rust library, a CLI, or through browser and native bindings.

Merman **0.14.0** follows Mermaid **13.0.0** input semantics. Rust and CLI
renders use Auto, which produces compact SVG for plain diagrams in all 35 families, and every
language surface also supports deterministic binary **DrawListBin v1** (`MDLB`). Choose
Mermaid **12.4.1** Parity when your application depends on its SVG classes or HTML labels.

[![CI status](https://github.com/Latias94/merman/actions/workflows/ci.yml/badge.svg)](https://github.com/Latias94/merman/actions/workflows/ci.yml) [![merman on crates.io](https://img.shields.io/crates/v/merman.svg)](https://crates.io/crates/merman) [![Rust API documentation](https://docs.rs/merman/badge.svg)](https://docs.rs/merman) [![MSRV](https://img.shields.io/crates/msrv/merman.svg)](https://crates.io/crates/merman) [![MIT or Apache 2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](#license-and-attribution)
[![@mermanjs/web on npm](https://img.shields.io/npm/v/%40mermanjs%2Fweb.svg?label=%40mermanjs%2Fweb)](https://www.npmjs.com/package/@mermanjs/web) [![@mermanjs/node on npm](https://img.shields.io/npm/v/%40mermanjs%2Fnode.svg?label=%40mermanjs%2Fnode)](https://www.npmjs.com/package/@mermanjs/node) [![merman on PyPI](https://img.shields.io/pypi/v/merman.svg?label=PyPI)](https://pypi.org/project/merman/) [![merman on pub.dev](https://img.shields.io/pub/v/merman.svg?label=pub.dev)](https://pub.dev/packages/merman)

[Try the Playground][Playground] · [Quick start](#quick-start) · [Ecosystem](#ecosystem) · [Documentation][documentation index]

## Choosing Features

| I need… | Cargo selection for 0.14.0 | Start with |
| --- | --- | --- |
| A Rust app, docs site or native canvas | `merman` defaults (EPL-2.0-free) | `Renderer::new().render_svg(source)?`, `render_draw_list`, or `render_draw_list_binary` |
| A small Flowchart preview | Defaults off, `lean-flowchart`, `layout-shoal`, `lean-compact-svg` | `render_compact_svg` |
| HTML labels or `themeCSS` | Add `parity-svg` | Auto can fall back to Parity |
| Mermaid 12.4.1 markup and layouts | Add `parity-svg` and `layout-mermaid-legacy` (includes EPL-2.0 ELK) | `Renderer::parity_v12()` |
| Hand-drawn paths | Add `rough-svg` and `parity-svg` | `look: handDrawn` or `look: sketch` |
| Terminal ASCII/Unicode diagrams (35 families) | Defaults off, `all-diagrams`, `ascii` | `Renderer::new().render_ascii(source)?` |
| Headless export | Add `png`, `pdf` and `bundled-fonts` | Supply a font context and call `render_png` or `render_pdf` |
| Inline Rust documentation | `merman-rustdoc` defaults (132 packages) | `#[merman_rustdoc::merman]` |

[Choose a setup](docs/integrations/CHOOSING_MODES.md) · [Feature catalog](docs/FEATURES.md) · [Upgrade from 0.13.x](docs/release/V013X_TO_V0140_UPGRADE_GUIDE.md) · [Upgrade from 0.12.x](docs/release/V012X_TO_V0130_UPGRADE_GUIDE.md)

<p align="center">
  <img src="https://raw.githubusercontent.com/Latias94/merman/main/docs/assets/readme/default-flowchart.svg" width="680" alt="Default Mermaid styling: Mermaid source passes through Merman to an SVG string">
</p>

Rendered by Merman with Mermaid's default theme on a white canvas.
[Source](https://github.com/Latias94/merman/blob/main/docs/assets/readme/default-flowchart.mmd) · [SVG-text configuration](https://github.com/Latias94/merman/blob/main/docs/assets/readme/default-flowchart.config.json)

> **Used by Zed.** Zed uses Merman as its Rust Mermaid backend.
> [Read the merged integration](https://github.com/zed-industries/zed/pull/57644).

## Quick start

These examples target `0.14.0`. See the [host guide] for verified published builds across crates.io, npm, PyPI, pub.dev, and GitHub Releases.

### Rust

With Rust 1.95 or later, add `merman` to `Cargo.toml`:

```toml
[dependencies]
merman = "0.14.0"
```

```rust
use merman::Renderer;

fn main() -> Result<(), merman::RenderError> {
    let output = Renderer::new().render_svg("flowchart LR\nSource --> Merman --> SVG")?;
    print!("{}", output.svg());
    Ok(())
}
```

Auto chooses `NativeCompact` for this Flowchart. Shoal handles its layout. For HTML labels,
add `parity-svg`. If the build lacks a requested capability, the renderer returns
`MissingCapability`. See the [Rust embedding guide] for error handling and export examples.

### CLI

```sh
cargo install merman-cli --version 0.14.0 --locked
merman-cli render diagram.mmd -o diagram.svg
merman-cli render diagram.mmd --format draw-list-bin -o diagram.mdlb
merman-cli render diagram.mmd --format unicode --ascii-color ansi16 -o -
merman-cli render diagram.mmd --theme studio -o studio.svg
merman-cli render diagram.mmd --svg-profile parity -o parity.svg
merman-cli render diagram.mmd --compat mermaid12 -o legacy.svg
```

The standard CLI includes Parity and hand-drawn rendering. `--svg-profile parity` selects
v12 markup with current input semantics. `--compat mermaid12` also restores v12 parsing and
layout preferences. See the [CLI guide] for export, Markdown batches and deterministic clocks.

## Ecosystem

Choose the host where your application runs. Each guide owns its installation steps and
available operations; the [host guide] records release availability across channels.

| Use Merman in | Start here |
| --- | --- |
| Rust applications | [`merman` API][Rust API] · [Embedding guide][Rust embedding guide] |
| Shell scripts and CI | [CLI][CLI guide], [Container](https://github.com/Latias94/merman/blob/main/distribution/container/README.md), [GitHub Actions setup](https://github.com/Latias94/merman/blob/main/distribution/github-action/README.md), [Nix flake](https://github.com/Latias94/merman/blob/main/flake.nix) |
| JavaScript applications | [Native Node.js](https://github.com/Latias94/merman/blob/main/platforms/node/README.md) (experimental) · [Node-WASM](https://github.com/Latias94/merman/blob/main/platforms/node/packages/node-wasm/README.md) · [Browsers and Workers](https://github.com/Latias94/merman/blob/main/platforms/web/README.md) |
| Native and mobile applications | [C/C++ and WASI SDK](https://github.com/Latias94/merman/blob/main/distribution/sdk/README.md) · [Python](https://github.com/Latias94/merman/blob/main/platforms/python/merman/README.md) · [Swift](https://github.com/Latias94/merman/blob/main/platforms/apple/README.md) · [Android](https://github.com/Latias94/merman/blob/main/platforms/android/README.md) · [Flutter/Dart](https://github.com/Latias94/merman/blob/main/platforms/flutter/README.md) |
| Editors and language tools | [LSP](https://github.com/Latias94/merman/blob/main/crates/merman-lsp/README.md) · [VS Code](https://github.com/Latias94/merman/blob/main/tools/vscode-extension/README.md) · [Tree-sitter grammar](https://github.com/Latias94/merman/blob/main/distribution/tree-sitter-mermaid/README.md) |
| Documentation systems | [Rustdoc](https://github.com/Latias94/merman/blob/main/crates/merman-rustdoc/README.md) · [Typst](https://github.com/Latias94/merman/blob/main/distribution/typst/merman/README.md) |

Beyond SVG, Merman offers typed diagram models, diagnostics, editor APIs, [Shoal layout],
[Outlined SVG], [DrawList v1] and PNG/JPEG/PDF export. Terminal output covers 35 families,
with 34 diagrammatic renderers and structured text for `Info`. Narrow terminals can request
readable fallback text on demand in `Plain` mode. See the [ASCII support matrix](docs/rendering/ASCII_SUPPORT_MATRIX.md),
[capability guide] and [package surface guide].

## Optional themes

Theme v2 offers 21 native presets and 31 appearances
across all 35 SVG diagram families, including Studio and Monograph. Native themes
automatically cut edge shafts around labels for clear vector artwork. Use
`merman-cli theme list` to inspect presets and appearances, or export an editable JSON document
with `merman-cli theme export studio -o studio.theme.json`. [Theme guide][theme guide]

```sh
merman-cli render diagram.mmd --format unicode --ascii-color ansi16 -o -
merman-cli render diagram.mmd --theme studio --appearance dark -o diagram.svg
```

Open **Theme library** in the [Playground] to preview presets and customize colors, typography,
and form. The [0.10.0 theme gallery] preserves the earlier renders and [design credits][theme credits].

## Rendering quality and performance

Merman follows pinned Mermaid source, with checks for parsing, layout, configuration, themes,
and SVG structure. Browse the [alignment dashboard] for diagram-family coverage and comparison
evidence, from Flowchart and Sequence to Class, ER, State, Gantt, Mindmap, and charts.

Text measurement, host fonts, HTML labels, and hand-drawn paths can differ from browser output.
The [SVG output guide] explains the output pipelines and viewer requirements, and
[Choosing modes and best practices] covers Compact, Parity and direct native export. Read the [renderer benchmark results]
for measured workloads and the [benchmark guide] for methodology.

## Documentation and contributing

The [documentation index] routes to maintained guides for integration, architecture, and
development. See [resource policy] for cancellation and bounded host workloads,
[rendering security] for safe embedding, and the [contributor and CI guide] for local checks.
Use the [changelog] and [release and upgrade index] when moving between releases.

## License and attribution

Merman's own code is available under the [Apache License 2.0](https://github.com/Latias94/merman/blob/main/LICENSE-APACHE) or [MIT License](https://github.com/Latias94/merman/blob/main/LICENSE-MIT).
Distributed components retain their own licenses and notices. Since `0.13.0`, default Rust `merman`
features are EPL-2.0-free (`layout-shoal` + `native-compact`); EPL-2.0 ELK is only included when
enabling `layout-elk` / `layout-mermaid-legacy` (or in full prebuilt binaries/SDKs that retain
legacy layouts). See [THIRD_PARTY_NOTICES.md](https://github.com/Latias94/merman/blob/main/THIRD_PARTY_NOTICES.md) for the
feature-dependent requirements.

Merman is independent of, and not affiliated with, endorsed by, or sponsored by the Mermaid
project or its maintainers.

[Mermaid]: https://mermaid.js.org/
[Playground]: https://frankorz.com/merman/
[host guide]: https://github.com/Latias94/merman/blob/main/docs/release/PREBUILT_PRODUCTS.md
[Rust API]: https://docs.rs/merman
[Rust embedding guide]: https://github.com/Latias94/merman/blob/main/docs/rendering/RUST_EMBEDDING.md
[CLI guide]: https://github.com/Latias94/merman/blob/main/crates/merman-cli/README.md
[capability guide]: https://github.com/Latias94/merman/blob/main/docs/FEATURES.md
[package surface guide]: https://github.com/Latias94/merman/blob/main/docs/release/PACKAGE_SURFACES.md
[theme guide]: https://github.com/Latias94/merman/blob/main/docs/rendering/custom-diagram-themes.md
[0.10.0 theme gallery]: https://github.com/Latias94/merman/blob/v0.10.0/docs/rendering/theme-gallery/README.md
[theme credits]: https://github.com/Latias94/merman/blob/main/docs/rendering/custom-diagram-themes.md#design-references-and-license
[alignment dashboard]: https://github.com/Latias94/merman/blob/main/docs/alignment/STATUS.md
[SVG output guide]: https://github.com/Latias94/merman/blob/main/docs/rendering/SVG_OUTPUT_PIPELINE.md
[Outlined SVG]: https://github.com/Latias94/merman/blob/main/docs/rendering/SVG_OUTPUT_PIPELINE.md#outlined-svg
[DrawList v1]: https://github.com/Latias94/merman/blob/main/docs/rendering/DRAW_LIST.md
[Shoal layout]: https://github.com/Latias94/merman/blob/main/docs/rendering/SHOAL_LAYOUT.md
[benchmark guide]: https://github.com/Latias94/merman/blob/main/docs/performance/BENCHMARKING.md
[renderer benchmark results]: https://github.com/Latias94/merman/blob/main/docs/performance/reports/README.md
[Choosing modes and best practices]: https://github.com/Latias94/merman/blob/main/docs/integrations/CHOOSING_MODES.md
[scenario tier matrix]: https://github.com/Latias94/merman/blob/main/docs/integrations/SCENARIO_TIERS.md
[documentation index]: https://github.com/Latias94/merman/blob/main/docs/README.md
[resource policy]: https://github.com/Latias94/merman/blob/main/docs/integrations/RESOURCE_POLICY.md
[rendering security]: https://github.com/Latias94/merman/blob/main/docs/security/RENDERING_SECURITY.md
[contributor and CI guide]: https://github.com/Latias94/merman/blob/main/docs/development/CI.md
[changelog]: https://github.com/Latias94/merman/blob/main/CHANGELOG.md
[release and upgrade index]: https://github.com/Latias94/merman/blob/main/docs/release/README.md
