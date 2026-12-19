# Choose Your Merman Setup in 30 Seconds

| Scenario | Cargo features for 0.13.0 | Entry point | Packages | License |
| --- | --- | --- | ---: | --- |
| Modern Rust app | `merman` defaults | `Renderer::new().render_svg(source)?` | 125 | MIT/Apache-2.0 |
| Docs site with HTML labels | Defaults + `parity-svg` | `Renderer::new()` with Auto fallback | 125 | MIT/Apache-2.0 |
| Ultra-lean Wasm or IDE embed, Flowchart only | Off + `lean-flowchart,layout-shoal,lean-compact-svg` | `Renderer::new().render_compact_svg(source)?` | 41 | MIT/Apache-2.0 |
| Native canvas, Flowchart only | Off + `lean-flowchart,layout-shoal,lean-draw-list` | `Renderer::new().render_draw_list(source)?` | 41 | MIT/Apache-2.0 |
| Strict Mermaid v12 Parity + hand-drawn | Defaults + `parity-svg,rough-svg,layout-mermaid-legacy` | `Renderer::parity_v12()` | 135 | Adds EPL-2.0 ELK |
| Headless PNG & PDF | Defaults + `png,pdf,bundled-fonts` | `render_png` / `render_pdf` with fonts | 187 | MIT/Apache-2.0 |
| Rustdoc proc-macro | `merman-rustdoc` defaults | `#[merman_rustdoc::merman]` | 132 | MIT/Apache-2.0 |
| Terminal ASCII or Unicode | Off + `all-diagrams,ascii` | `Renderer::new().render_ascii(source)?` | 100 | MIT/Apache-2.0 |
| Static analysis | Off + `all-diagrams,analysis` | `merman::analysis::Analyzer::default().analyze(source)` | 89 | MIT/Apache-2.0 |
| LSP server | `merman-lsp` off + `all-diagrams,fixes,stdio` | `merman-lsp` over stdio | 144 | MIT/Apache-2.0 |

**Off** means `default-features = false`. Rows use `merman` unless named otherwise. Counts cover
unique normal packages including the root on Windows x64. The [scenario tiers](SCENARIO_TIERS.md)
list Wasm wrapper counts separately. Merman uses MIT OR Apache-2.0. ELK adds EPL-2.0 through
`layout-elk`, including via `layout-mermaid-legacy`. Dependencies retain their own
[licenses](../../THIRD_PARTY_NOTICES.md).

## Choosing a layout for mixed-family documents

For Markdown containing a Flowchart and a Pie, use `Renderer::new()` or run
`merman-cli batch guide.md --output-dir out`. Shoal handles the Flowchart and Pie uses its
own layout. `Renderer::builder().prefer_shoal_layout().build()?` and `--prefer-shoal`
make the same preference explicit. Mindmap keeps `tidy-tree` and EventModeling keeps
its native route until a diagram or scoped configuration requests Shoal.

| Intent | Rust | CLI |
| --- | --- | --- |
| Let each family select its layout | `with_prefer_shoal_layout(false)` | `--no-prefer-shoal` |
| Require a backend only for Flowchart | Set `flowchart.layout` in `with_site_config` | Supply `{"flowchart":{"layout":"dagre"}}` via `--config-file` |
| Set a site layout for every diagram | `with_site_layout(LayoutBackend::Shoal)` or `with_default_layout(LayoutBackend::Shoal)` | `--layout shoal` |

Under Mermaid 13, an explicit root `layout: shoal` fails on Pie, Sequence, Kanban and JSON.
A failed batch rolls back its staged output. Allowed source settings can override site settings,
and `flowchart-elk` selects ELK. Enable the selected backend's Cargo feature.
Mermaid 12 disables implicit Shoal by default and selects Parity SVG, even with `--fast`.

## Strictly Additive Feature Rule

Cargo determines what a build **can** render. The request determines what it **does** render.
`SvgRequest::default()`, `Renderer::new()` and `merman-cli render` select Auto. Compiling
`parity-svg` or `rough-svg` keeps a plain Flowchart on Shoal and `NativeCompact`.

| What does the source or host require? | What to do |
| --- | --- |
| Plain diagrams in any of 35 families | Keep defaults. Auto projects inherited HTML-label and Sankey link-color defaults to SVG text and solid links. Shoal handles 11 families by default. Other families use their own layouts. |
| Explicit HTML labels, trusted `themeCSS` or `sankey.linkColor: gradient` | Add `parity-svg` for Auto fallback. Explicit settings take precedence. |
| `look: handDrawn` or `look: sketch` | Add `rough-svg` for `roughr-merman` and `parity-svg` for the SVG emitter. |
| CSS selectors, DOM hooks or snapshots tied to Mermaid 12.4.1 | Add `parity-svg` and request `MermaidV12Parity`. Use `Renderer::parity_v12()` with the required legacy layouts for v12 input semantics too. |
| Only compact output is acceptable | Request `SvgOutputProfile::NativeCompact` and handle `UnsupportedSvgOutputProfile` for unsupported constructs. |

The `merman-rustdoc` macro explicitly selects Parity when its `parity-svg` feature is enabled.

Auto returns `MissingCapability` when a required producer is absent or denied. Check
`output.output_profile()` to see which producer ran. See the [Rust examples](../rendering/RUST_EMBEDDING.md).

**Native themes.** Try `merman-cli render diagram.mmd --theme studio -o diagram.svg` or
`--theme monograph` for publication artwork. Automatic shaft cutouts keep edge lines clear of
label text. [Theme guide](../rendering/custom-diagram-themes.md)

## `Cargo.toml` Recipe Book

Copy one dependency under `[dependencies]` for the 0.13.0 release. For a sibling development
checkout, replace `version = "0.13.0"` with `path = "../merman/crates/merman"`, adjusting the
crate name for the macro.

**Rust app or docs site**

```toml
merman = { version = "0.13.0" }
# For HTML labels, use this line instead.
# merman = { version = "0.13.0", features = ["parity-svg"] }
```

**Flowchart preview**

```toml
merman = { version = "0.13.0", default-features = false, features = ["lean-flowchart", "layout-shoal", "lean-compact-svg"] }
```

Swap `lean-compact-svg` for `lean-draw-list` to replay [DrawList v1](../rendering/DRAW_LIST.md).
For all-family vector UI, `merman` defaults already expose `render_draw_list`.

**Mermaid 12.4.1 with legacy layouts and hand-drawn paths**

```toml
merman = { version = "0.13.0", features = ["parity-svg", "rough-svg", "layout-mermaid-legacy"] }
```

**Rustdoc**

```toml
merman-rustdoc = "0.13.0"
```

Compact + Shoal includes `svg-inline-contract` for `sanitize = "strict"` and ID relocation
across diagrams. Add `parity-svg` for `pipeline = "readable"` or `foreignObject` HTML labels.

**Headless export**

```toml
merman = { version = "0.13.0", features = ["png", "pdf", "bundled-fonts"] }
```

Auto uses DirectPaint for admitted scenes. Add `parity-svg` if your inputs require `SealedSvg`
fallback. Inspect `export_report().tree_source` on the result.

```rust
use merman::svg::export::{NativeFontContext, bundled_font_data};
use merman::{OperationControl, Renderer};

let fonts = NativeFontContext::from_font_bytes(
    bundled_font_data(),
    Default::default(),
    &OperationControl::new(),
)?;
let renderer = Renderer::builder()
    .with_native_font_context(fonts)?
    .build()?;
let pdf = renderer.render_pdf("flowchart LR\nA --> B")?;
```

Reuse the renderer and font context for batches. The [export guide](../rendering/RASTER_OUTPUT.md)
covers geometry, colors, fonts, and format options.

**Terminal output**

```toml
merman = { version = "0.13.0", default-features = false, features = ["all-diagrams", "ascii"] }
```

**Static analysis**

```toml
merman = { version = "0.13.0", default-features = false, features = ["all-diagrams", "analysis"] }
```

Add `fixes` for suggested replacements. For a standalone editor server, see the
[LSP guide](../../crates/merman-lsp/README.md).

## Headless and browser hosts

[Options JSON v4](../bindings/OPTIONS_JSON.md) defaults to Parity when the artifact supports it.
Compact-only custom artifacts use Auto and reject explicit `"parity"`. For Auto on a full build,
pass `{"version":4,"svg":{"profile":"auto"}}`. The CLI includes both capabilities in default and
distribution builds. Use `--svg-profile parity` for markup or `--compat mermaid12` for v12 semantics too.

- **Python, Flutter, Apple, Android, and Typst.** Pass the SVG profile through the existing
  Options JSON argument or the Typst `svg-profile` control. Check the selected artifact's
  capabilities before requiring Compact or a particular layout.
- **Node.js.** Reuse a `createNodeEngine()` instance per worker. Pass
  `{ options: { svg: { profile: "auto" } } }` for automatic output.
  Prefer asynchronous `renderSvg()` in concurrent server handlers and `renderSvgBufferSync()`
  for synchronous build pipelines that write bytes directly.
- **Browser.** Use the [Slim loader recipe](SCENARIO_TIERS.md#recipes) for progressive
  Flowchart and Sequence previews. Reuse a `RenderSession` when calling WASM directly. Full
  supplies rich diagrams and Parity when the Slim artifact cannot produce the requested output.
