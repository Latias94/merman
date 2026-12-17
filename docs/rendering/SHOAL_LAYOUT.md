# Shoal Layout Engine

Shoal (`merman-layout-shoal`) is Merman's built-in Rust layout engine designed for balanced spacing,
clean orthogonal and curved routing, compact width adaptation, and stable interactive previews. It
runs in pure Rust with deterministic geometry and zero EPL-2.0 dependency.

## Supported diagram families

Shoal covers **13 diagram families** (**11** preferred automatically by `Renderer::new()` plus **2**
opt-in families via explicit `layout: shoal`):

| Category | Families | Shoal behavior | Default? |
| --- | --- | --- | --- |
| Layered graphs | Flowchart, Agentflow, Class, State, ER, Requirement, Usecase | Layered ranking, crossing reduction, compound container layout, orthogonal/rounded/basis routing, surface-contrast caption cutouts, and `FitWidth` adaptation (Flowchart and Agentflow can also turn horizontal flows downward below 640 CSS px and fold wide leaf fans). | Yes |
| Swimlane | Swimlane | Shared rank grid with lane order preserved, optional `swimlane.lineHops` bridge arcs, `FitWidth` gap tightening (and downward turn when no expanded Pool is present), and preview frames. | Yes |
| Port-constrained grid | Architecture | Integer grid solving preserving four-sided declared port constraints (`L`/`R`/`T`/`B`), wrapping disconnected root components under `FitWidth`. | Yes |
| Card grid | C4 | Nested boundary card grids with row wrapping under `FitWidth`, reserved margin caption placement, and `NativeCompact` / `DrawList v1` projection. | Yes |
| Orthogonal routing | Block | Preserves authored block column/span grid dimensions and uses Shoal's LCA-aware orthogonal edge router. | Yes |
| Orthogonal routing | EventModeling | Preserves fixed swimlane and timeframe card positions and routes relations orthogonally around intervening cards and lane headings via `shoal::ortho::route_spans`. | Opt-in (`layout: shoal`) |
| Layered tree | Mindmap | Layered hierarchy (default `LR`, respecting `mindmap.direction` / `direction`) with smooth curved (or `linear`) routing, elliptical contours for circle nodes, and `FitWidth` adaptation (when full `layout-shoal` is compiled). | Opt-in (`layout: shoal`; default is `tidy-tree`) |

## Availability by surface

| Surface | Bundled by default? | How to select Shoal |
| --- | --- | --- |
| CLI (`merman-cli`, official archives and default source builds) | Yes | `--layout shoal` or diagram `layout: shoal` |
| Web (`@mermanjs/web`, `@mermanjs/web-render`) | Yes | Diagram `layout: shoal` or `site_config: { layout: "shoal" }` |
| Node (`@mermanjs/node`, `@mermanjs/node-wasm`) | Yes | Diagram `layout: shoal` or `site_config: { layout: "shoal" }` |
| Typst (`@preview/merman` `0.7.0` / current source) | Yes | `layout: "shoal"` or diagram frontmatter |
| Playground | Yes | Layout selector (**Shoal**) |
| Rust library (`merman`, `merman-render`) | Yes in `merman` `default` (`0.13.0+`); opt-in on `merman-render` | Preferred automatically by `Renderer::new()`; disable with `Renderer::parity_v12()` or `with_prefer_shoal_layout(false)` |
| Native C / WASI / Flutter / Python / Apple / Android SDKs | Yes across 19 prebuilt native/WASI/Rust SVG profiles (`0.13.0+`) | Preferred when `layout.backend` is omitted; set `layout.prefer_shoal: false` in Options JSON to opt out |

Explicit `layout:` declarations in diagram source, site configuration, or host options always take
precedence over implicit Shoal preference. Under `CompatibilityPolicy::Mermaid13` (default in
`0.13.0`), explicit requests for an unavailable backend fail closed with a typed error instead of
falling back silently.

## Quick start

### Diagram frontmatter

```mermaid
---
config:
  layout: shoal
---
flowchart LR
  Client --> Gateway --> API
  Gateway --> Cache
```

### CLI

```sh
# Render with Shoal
merman-cli render diagram.mmd --layout shoal -o diagram.svg

# Adapt to a 720 px container width (also folds eligible wide leaf fans)
merman-cli render diagram.mmd --layout shoal --fit-width 720 -o diagram.svg
```

### Rust

```toml
[dependencies]
merman = "0.13.0" # includes `layout-shoal` and `native-compact` by default (zero EPL-2.0)
```

```rust
use merman::Renderer;

// Uses Shoal automatically on all 11 default Shoal families (EventModeling and Mindmap opt in via `layout: shoal`).
let svg = Renderer::new().render_svg("flowchart LR\nA --> B --> C")?;

// Roll back to legacy Mermaid 12.4.1 defaults (requires `layout-mermaid-legacy` feature):
// let legacy = Renderer::parity_v12();
```

## Width adaptation and wide-fan folding

Eleven Shoal families — Flowchart, Agentflow, Swimlane, Class, State, ER, Requirement, Usecase,
Architecture, C4, and Mindmap (when full `layout-shoal` is compiled) — support
`LayoutAdaptation::FitWidth` (`{"layout":{"adaptation":"fit-width","container_width":720}}`). Block
and EventModeling keep their fixed grid/timeframe positions and use Shoal for orthogonal routing.

- **Component wrapping and spacing:** layered families wrap disconnected components and tighten
  rank/node spacing to fit `container_width`.
- **Narrow horizontal turn:** Flowchart, Agentflow, and Pool-free Swimlane can turn horizontal
  (`LR`/`RL`) layouts downward when `container_width < 640` CSS pixels.
- **Wide leaf-fan folding:** CLI `--fit-width` enables wide-fan folding automatically; Rust and
  binding callers opt in via `LayoutOptions::with_fold_wide_ranks(true)` or:

  ```json
  { "layout": { "adaptation": "fit-width", "container_width": 960, "fold_wide_ranks": true } }
  ```

- **Overflow observation:** completed SVG and layout outputs report `layout_adaptation`
  (`mode`, `requested_width`, `actual_width`, `overflowed`) using the emitted `viewBox` width.

## Interactive preview frames

Interactive hosts (editors, Playground, VS Code preview) can reduce visual jumping across edits by
passing the previous successful `ShoalLayoutFrame` back into the next render:

- **Rust:** read `SvgOutput::shoal_layout_frame()` and supply it on the next request via
  `LayoutOptions::with_shoal_layout_frame(Some(frame))`. In-memory frames can also reuse internal
  scratch storage when measurements and topology still match; constrained budgets release scratch
  after solving.
- **Bindings / CLI:** read `shoal_layout_frame` from graphical result metadata and pass it back in
  the next request's `layout` options. Serialized frames carry placement hints only.
- **VS Code:** set `merman.preview.fitWidth` to a positive CSS pixel width (`0` for natural width);
  the extension automatically reuses preview frames across updates.

See [Headless Layout](HEADLESS_LAYOUT.md#shoal-width-adaptation-and-preview-frames) for the
low-level frame lifecycle and resource behavior.

## Family-specific options

- **Swimlane line hops:** set `swimlane.lineHops: true` in Mermaid config to draw hop bridges over
  orthogonal crossings.
- **Flowchart / Agentflow curves:** Shoal supports `linear`, `basis`, and `rounded` curves, and
  computes surface-contrast cutouts where shafts cross edge captions or subgraph backgrounds.
- **Unicode line breaking:** Shoal Flowchart and Agentflow use Unicode line-break opportunities for
  literal SVG text labels; soft hyphens render only when a word wraps at that break.

## Benchmarks and visual audits

- [2026-12-04 Shoal benchmark](../performance/2026-12-04-shoal.md): latency, stress topologies,
  statement-order stability, and heap measurements across all 11 families.
- [Shoal aesthetic core ADR](../adr/0106-shoal-aesthetic-core.md): design invariants and geometry
  contracts.
- [Shoal aesthetic audit](SHOAL_AESTHETIC_AUDIT.md): maintainer visual audit workflow and
  stress-fixture catalog.
