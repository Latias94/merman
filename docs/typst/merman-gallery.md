# merman Typst Gallery

This gallery is the maintained index for Typst package smoke artifacts. It is not a pixel-perfect visual parity suite; it is a quick way to inspect whether the package can render representative Mermaid families through the built `@preview/merman:<version>` package.

The package targets Mermaid 12.4.1 and includes Cytoscape, Dagre, and ELK layouts.

Run locally:

```sh
cargo run -p xtask --features wasm-host -- typst-package-smoke --skip-wasm-build --typst /path/to/typst --keep-artifacts
```

The command prints the unique directory under `target/typst-package-smoke/`. PDFs are in that run's `out/` subdirectory.

## Examples

- `examples/basic.pdf`: minimal image rendering with `mermaid`.
- `examples/theme-gallery.pdf` displays Studio in both appearances, Paper Cut, and Pop Art.
- `examples/theme-authoring.pdf` exports a preset and resolves a custom Theme v2 document.
- `examples/document-context.pdf`: `document-context: true` for direct calls and raw blocks.
- `examples/profile.pdf`: profile reuse across direct calls and raw Mermaid fences.
- `examples/figure.pdf`: Typst `figure` wrapping with profile figure defaults.
- `examples/raw-block.pdf`: document-wide Mermaid raw block show rule.
- `examples/options.pdf`: structured result, SVG export, theme options, and placeholder errors.
- `examples/print.pdf`: print-friendly white-background profile.
- `examples/presentation.pdf`: dark slide profile.
- `examples/svg-export.pdf`: raw SVG/result inspection.
- `examples/dagre.pdf` and `examples/elk.pdf`: explicit layout selection.

## Fixture Families

- `tests/api/test.pdf`: canonical API surface, profiles, options escape hatch, capabilities, figures, and raw block show rules.
- `tests/context/test.pdf` and `tests/context-auto/test.pdf`: inferred dimensions and typography, direct overrides, and auto- or zero-width containers.
- `tests/themes/test.pdf`: all built-in Theme v2 presets, selectors, dark pages, CJK fallbacks, and monospace preservation.
- `tests/errors/test.pdf`: structured parse errors with UTF-8 source locations and text and placeholder modes.
- `tests/figure/test.pdf`: caption, placement/scope defaults, profile figure defaults, direct overrides, and document context.
- `tests/raw-blocks/test.pdf`: natural-width raw blocks and document-context handlers.
- `tests/issues/test.pdf`: high-risk cases such as duplicate raw block ids and invalid Mermaid placeholders.
- `tests/readme-examples/test.pdf`: README migration snippets for removed context wrappers.
- `tests/visual/test.pdf`: representative Flowchart, Sequence, Class, ER, State, and Git Graph outputs.

## Current Boundaries

- Typst output embeds SVG images; it is not Typst-native vector drawing.
- Font family and size are forwarded as renderer style intent. Exact Typst font glyph measurement is not part of the current package contract.
- The default static `resvg-safe` pipeline keeps text labels in embedded SVG and omits unused styles. Readable and parity SVG may contain `foreignObject`, which Typst does not render.
