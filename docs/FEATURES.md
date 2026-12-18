# Choosing Merman capabilities

## Recommended Feature Combinations (Copy-Paste Recipes)

Copy one line under `[dependencies]` for 0.13.0. For development, use a sibling checkout as in
[Embedding Merman](rendering/RUST_EMBEDDING.md).

| Goal | Dependency |
| --- | --- |
| All 35 families, Auto SVG and DrawList v1 | `merman = "0.13.0"` |
| HTML labels, CSS and Parity fallback | `merman = { version = "0.13.0", features = ["parity-svg"] }` |
| Hand-drawn SVG | `merman = { version = "0.13.0", features = ["parity-svg", "rough-svg"] }` |
| Mermaid 12.4.1 replay | `merman = { version = "0.13.0", features = ["parity-svg", "layout-mermaid-legacy"] }` |
| Flowchart-only preview | `merman = { version = "0.13.0", default-features = false, features = ["lean-flowchart", "layout-shoal", "lean-compact-svg"] }` |
| Sequence-only canvas | `merman = { version = "0.13.0", default-features = false, features = ["lean-sequence", "lean-draw-list"] }` |
| Headless PNG and PDF | `merman = { version = "0.13.0", features = ["png", "pdf", "bundled-fonts"] }` |
| Rustdoc inline diagrams | `merman-rustdoc = "0.13.0"` |
| Terminal | `merman = { version = "0.13.0", default-features = false, features = ["ascii-diagrams", "ascii"] }` |
| Editor with fixes | `merman = { version = "0.13.0", default-features = false, features = ["all-diagrams", "editor", "fixes"] }` |

Features add capabilities. `Renderer::new()` and `SvgRequest::default()` select Auto even with
both optional SVG features. Use `Renderer::parity_v12()` for v12 parsing, layout policy and SVG.
[Choosing modes](integrations/CHOOSING_MODES.md) · [Upgrade guide](release/V012X_TO_V0130_UPGRADE_GUIDE.md) · [Runtime capabilities](../capabilities/generated/feature-surface-v1.md)

## Rust facade and renderer

`merman` defaults to `all-diagrams`, `svg`, `layout-shoal` and `native-compact`. With defaults
disabled, choose a family, a producer and any required layout. Cargo unifies features across
dependencies. Inspect the final application's `cargo tree -e features`.

| Feature | Owner and effect |
| --- | --- |
| `svg` | `merman` enables presentation, `merman-render/svg-runtime` and native theme presets. Select a producer for SVG text. |
| `svg-runtime` | Sole default of `merman-render`. Supplies shared config, icons, label styles, bounds, safety and theme support. |
| `native-compact` | Both crates enable native scenes and Compact SVG. The facade exposes DrawList and DirectPaint for enabled codecs. |
| `draw-list` | Facade alias for `native-compact`. Low-level `merman-render` uses `native-compact` directly. |
| `svg-inline-contract` | Both crates support strict inline validation and SVG ID relocation independently of the Parity emitter. |
| `parity-svg` | Both crates add the v12 XML emitter, inline contract, CSS processing and SVG fallback. Required for HTML labels, trusted `themeCSS`, explicit Sankey gradients, retained documents and `SealedSvg` export. |
| `rough-svg` | Both crates add `roughr-merman` for `handDrawn` and `sketch`. Include `parity-svg` for hand-drawn SVG. Neither feature enables the other. |
| `math` | Both crates opt into formula rendering. Resource policy controls admission. |
| `presets`, `markdown-labels` | `merman-render` switches for built-in themes and Markdown labels. |

Auto projects inherited HTML and Sankey settings to SVG text and solid links. Explicit settings
that require an absent or denied capability return `MissingCapability`. The default facade resolves
125 normal packages on Windows x64, with no ELK, `parity-svg` or `roughr-merman`.

## Select diagram families

`all-diagrams` selects 35 logical families. `ascii-diagrams` aliases it on `merman`. Add
`ascii` for terminal text. `core-diagrams` selects Architecture, Block, C4, Class, ER,
Flowchart, Gantt, Mindmap, Pie, Sequence, State and XYChart. Use the `diagram-*` names in the
[manifest](../crates/merman/Cargo.toml) for a smaller allowlist. `diagram-json` accepts JSON
and YAML headers under Mermaid 13. A parser-only build can select families alone.

```toml
merman = { version = "0.13.0", default-features = false, features = ["diagram-flowchart", "diagram-gantt", "layout-shoal", "native-compact"] }
```

### Lean Flowchart and Sequence

`merman` and `merman-render` expose `lean-flowchart` and `lean-sequence`. Pair either with
`lean-compact-svg` (`render_compact_svg`) or `lean-draw-list` (`render_draw_list`). Add
`layout-shoal` or `layout-shoal-flat` for Flowchart. Sequence has built-in layout. Both
Flowchart layouts resolve 41 normal packages per output. Lean input uses plain labels and
classic defaults. Use regular families for rich source configuration. [Lean recipes](rendering/DRAW_LIST.md#lean-rust-builds)

### SVG without general-purpose layout engines

```toml
merman = { version = "0.13.0", default-features = false, features = ["diagram-sequence", "diagram-pie", "native-compact"] }
```

<a id="try-the-experimental-shoal-layout"></a>

### Layout engines

| Feature | What it enables |
| --- | --- |
| `layout-shoal-flat` | Natural-width flat graphs and the lean bridge. |
| `layout-shoal` | Flat support plus full Shoal including compound graphs and supported `FitWidth` adaptation. Both Shoal leaves are independent of `svg` and `parity-svg` on the facade and renderer. |
| `layout-dagre` | Dagre via `dugong`. |
| `layout-cytoscape` | Cytoscape layouts via `manatee`, including CoSE-Bilkent. |
| `layout-elk` | Layered ELK, including EPL-2.0 `merman-elk-layered`. |
| `layout-mermaid-legacy` | Facade bundle of Dagre, ELK and Cytoscape. Select individual leaves on other crates. |
| `layout-grid`, `layout-layered` | Explicit Grid and Layered adapters for supported families. |

Shoal is the implicit choice for Flowchart, Agentflow, Swimlane, Class, State, ER, Requirement,
Usecase, Architecture, C4 and Block. Set `layout: shoal` to opt in for EventModeling or Mindmap.
Their respective defaults are native routing and `tidy-tree`. Explicit unavailable backends
fail under Mermaid 13. [Layout guide](rendering/SHOAL_LAYOUT.md) · [Distribution notices](../THIRD_PARTY_NOTICES.md)

### Parsing, analysis and runtime

- `lean-presentation` adds lightweight presentation data. `directive-config` adds source config.
  `presentation` combines both with full presentation and `compat-json` adds Mermaid JSON.
- `editor-facts` captures parser evidence. `analysis` adds diagnostics, `fixes` adds replacements
  and `editor` adds editor sessions. Both `fixes` and `editor` imply `analysis`.
- `system-clock`, `system-timezone`, `system-random` and `system-timing` expose host services
  on the facade and renderer. `benchmark-stages` enables stage measurements and `dhat-heap`
  is a facade profiling switch.

## Export and fonts

`merman-export` has empty defaults. Select `png`, `jpeg`, `pdf` or `outlined-svg` individually.
Each includes `resource-metadata`. The corresponding `merman` feature enables `svg` and forwards
the codec. Keep facade defaults for DirectPaint, or add `native-compact` explicitly.

- `native-fonts` enables font contexts. `bundled-fonts` adds Cousine bytes.
- `system-fonts` enables discovery. On the facade it also enables `native-fonts`.
- `platform-font-query` enables native fonts, system discovery and platform lookups on both crates.

## CLI and Rustdoc

`merman-rustdoc` shares the four facade defaults. Its `native-compact` also selects
`merman/svg-inline-contract`, so `sanitize = "strict"` and per-diagram ID relocation work in
132 normal packages. Select `parity-svg` for `pipeline = "readable"` or `foreignObject`,
`rough-svg` for sketch paths and `math` for formulas. It forwards `svg`, family selectors,
`layout-shoal`, `layout-dagre`, `layout-cytoscape` and `layout-elk` separately.

`merman-cli` defaults and `dist` include both SVG options, `draw-list`, all families, Shoal,
Dagre, Cytoscape and ELK. `render` defaults to `auto`. Use `--svg-profile parity` for markup or
`--compat mermaid12` for v12 replay. The CLI's `rustdoc` feature selects `parity-svg`,
`markdown` and `layout-cytoscape` for static publishing with DOM rewriting.

- Defaults also include `analysis`, `fixes`, `ascii`, `icons`, `markdown`, `parallel-markdown`,
  `shell-completions`, all four export formats and all four system adapters. The distribution
  adds `math` and `network-icons`. Optional `layout-grid` and `layout-layered` enable explicit layouts.
- For a small source build use `--no-default-features --features diagram-flowchart,layout-shoal,draw-list`.
  CLI layout and codec features enable `svg`. Select `draw-list` for Compact or `parity-svg` for Parity.

### Optional CLI Fonts

Both default Cargo source builds (`default`) and official release builds (`cli-release`) of
`merman-cli` include `native-fonts`, `system-fonts`, and `platform-system-font-default`.
For custom CLI builds, `platform-system-font-query` enables explicit platform queries and
`platform-system-font-default` also makes them the default. The equivalent library capability
is `platform-font-query` on `merman` and `merman-export`.

- **Mermaid SVG** defaults to deterministic, font-agnostic measurement without discovering system
  fonts.
- **Mermaid Outlined SVG, PNG, JPEG, and PDF** share one native font context between layout and
  painting/outlining, querying OS fonts on demand via the platform service (DirectWrite on Windows,
  Core Text on macOS, Fontconfig on Linux/FreeBSD — with automatic fallback to bounded directory
  discovery on Linux when Fontconfig is unavailable unless `--font-system platform` is forced).
- **Explicit font files (`--font-file` / `--font-dir`)** select native measurement with a closed,
  reproducible font set (`--font-system on|platform|bounded` opts back into system fallback).
- **Outlined SVG (`--svg-outlines`)** converts glyphs to `<path>` outlines (or embedded bitmap
  strikes for color emoji) so viewers do not need fonts installed. Ordinary SVG keeps selectable
  `<text>` and does not embed fonts.
- **Library defaults remain opt-in:** `merman-export` codec features (`png`, `jpeg`, `pdf`,
  `outlined-svg`) do not implicitly enable `system-fonts`. Supply `NativeFontContext::from_font_bytes`
  (optionally with `bundled-fonts` Cousine) or enable `system-fonts` explicitly.

For exact CLI flags (`--font-measurement`, `--font-system`, `--font-max-bytes`,
`--font-max-measurements`, `--font-family`), raw SVG behavior, and `capabilities --json` fields,
see [CLI Explicit Fonts](../crates/merman-cli/README.md#explicit-fonts) and
[Matching standalone SVG labels to resvg fonts](rendering/RUST_EMBEDDING.md#match-standalone-svg-labels-to-resvg-fonts).

## Bindings

`merman-bindings-core` has empty defaults. Each transport selects its supported subset in the
[artifact manifest](../capabilities/artifact-profiles-v2.json). Check the shipped capability catalog.

| Selection | Binding behavior |
| --- | --- |
| `svg-slim`, `svg`, `compat-json` | Slim enables the facade SVG runtime. Full `svg` adds compatibility JSON. |
| `native-compact`, `draw-list` | Compact uses `svg-slim`. DrawList adds `svg` and the facade replay API. |
| `parity-svg`, `rough-svg` | Each independently forwards its facade feature through `svg`. Of 53 profiles, 25 select both, 27 omit both and `rust-svg-basic` selects Parity alone. |
| `lean-flowchart`, `lean-sequence`, `lean-compact-svg` | Narrow input and output for Web Slim. Pair `lean-flowchart` with `layout-shoal-flat` (or `layout-shoal`) separately. |
| `layout-shoal`, `layout-dagre`, `layout-cytoscape`, `layout-elk`, `layout-grid`, `layout-layered` | Individual adapters with `svg`. The flat Shoal leaf is independent. |
| `analysis`, `fixes`, `ascii`, `math` | Diagnostics, replacements, terminal output and formulas for selected families. |
| `native-runtime`, `operation-deadlines` | Native clock, time zone and randomness, or deadline support. |
| `export-resource-metadata`, `native-fonts`, `system-fonts`, `png`, `jpeg`, `pdf`, `outlined-svg` | Export metadata, font services and individual codecs for supporting artifacts. |

Omitting `svg.profile` selects Parity on Parity-capable artifacts and Auto on Compact-only builds.
Explicit `"parity"` requires `parity-svg`. [Options JSON v4](bindings/OPTIONS_JSON.md)

## Runtime and resource policy

- Deterministic clock, UTC time zone, and fixed randomness are always the default.
- Resource profiles bound source bytes, model cardinality, nesting, layout work, SVG size, and
  embedded media: `interactive` (general/binding default), `constrained` (untrusted submissions;
  rejects math even when compiled), `trusted-native` (local CLI/batch), and
  `unbounded-for-trusted-input` (trusted input with outer isolation). See
  [Resource policy](integrations/RESOURCE_POLICY.md).
