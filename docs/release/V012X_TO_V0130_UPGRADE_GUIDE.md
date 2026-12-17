# Upgrade from Merman 0.12.x to 0.13.0

This guide targets **Merman 0.13.0** (current `main` relative to published `v0.12.5`). It
consolidates the compatibility-policy, Cargo feature-default, layout-default, CLI, binding, and
diagram-family changes defined in
[ADR-0107](../adr/0107-mermaid-13-alignment-and-shoal-default.md). For published package versions,
see the [host installation guide](PREBUILT_PRODUCTS.md); for Mermaid 13.0.0 semantics, see the
[Mermaid 13.0 migration guide](../migrations/mermaid-13-0.md).

## Wire, schema, and ABI compatibility

All `0.12.x` wire-contract version numbers are preserved (`Options JSON` schema `4`, Theme v2
schema `2`, CLI contract `9`, Web transport `12`, Node transport `3`, Native C / Flutter ABI `4`,
UniFFI `8`, Android JNI `2`, WASI `1`, Typst ABI `4`, Analysis facts `3` / diagnostics `1`, ASCII
output `4`, and DrawList `1`). Deploy generated wrappers and native/WASM artifacts from the same
revision so runtime catalogs match the compiled feature set.

| Surface | Published `0.12.5` | Target `0.13.0` | Consumer impact |
| --- | --- | --- | --- |
| Rust `merman` `default` features | `all-diagrams`, `svg`, `layout-elk`, `layout-dagre`, `layout-cytoscape` | `all-diagrams`, `svg`, `layout-shoal`, `native-compact` | Zero EPL-2.0 crates in default builds. Enable `layout-mermaid-legacy` if you require Dagre, ELK, or Cytoscape. |
| Default layout backend (L2) | Family legacy default (Dagre/ELK/Cytoscape) | Shoal (11 default families; `eventmodeling` and `mindmap` also support opt-in `layout: shoal`); Mindmap implicit `tidy-tree` | Explicit `layout:` in source, site config, or host options always wins. |
| Default SVG output profile (L3) | `MermaidV12Parity` | `MermaidV12Parity` (unchanged) | `Renderer::fast()`, `--fast`, and `svg.profile: "auto"` stay explicit fast paths. |
| Explicit unavailable layout (L2) | Legacy fallback to registered backend | Fail closed with typed error under `Mermaid13` | Requesting `elk`, `elk.*`, `flowchart-elk`, `dagre`, `cose-bilkent`, `grid`, `layered`, or `tala` without the compiled backend errors instead of silently degrading. |
| Native/WASI/Rust SVG profiles (19) | Legacy layouts per tier | Adds full `layout-shoal`; keeps existing legacy layouts per tier | `sdk-native-{standard,math}` and `sdk-wasi-{standard,math}` remain EPL-2.0-free. `typst-wasm` and `rust-svg-basic` feature sets are unchanged. |
| Diagram families | 34 (`20/34` Compact/DrawList, `23/34` ASCII) | 35 (`35/35` Compact/DrawList, `35/35` ASCII) | Adds single logical `json` family (`json`, `json-beta`, `yaml`, `yaml-beta`) and `c4-beta` under `Mermaid13`, plus complete `35/35` Compact/DrawList and ASCII coverage. |
| Theme v2 override limit | `MAX_FAMILIES_PER_OVERRIDE = 34` | `35` (adds `"json"` to `theme_family_id`) | Backward-compatible additive extension to Theme v2 schema `2`. |
| `maxEdges` default ceiling | `500` | `5000` (`Interactive`), `500` (`Constrained` / `Mermaid12`) | Matches Mermaid 13's expanded edge budget while keeping `Constrained` bounded against dense DoS inputs. |

## Rust crate and renderer migration

### 1. Keep `merman` 0.13 defaults (recommended)

```toml
[dependencies]
merman = "0.13.0"
```

`Renderer::new()` now uses `CompatibilityPolicy::Mermaid13`, prefers **Shoal** for the 11
Shoal-backed families, selects implicit `tidy-tree` for Mindmap, accepts the `json`/`yaml` family,
and keeps `MermaidV12Parity` SVG output by default with zero EPL-2.0 dependencies.

### 2. Opt back into legacy Mermaid 12 behavior (rollback recipe)

If you require Dagre, ELK, or Cytoscape layouts, or byte-compatible Mermaid 12.4.1 parsing and
fallback semantics:

```toml
[dependencies]
merman = { version = "0.13.0", features = ["layout-mermaid-legacy"] }
```

```rust
use merman::{CompatibilityPolicy, OperationControl, RenderRequest, Renderer};

// Full Mermaid 12.4.1 compatibility (disables Shoal preference, keeps maxEdges = 500,
// disables json/yaml header detection, and restores legacy layout fallback).
let renderer = Renderer::parity_v12();
let svg = renderer.render_svg("flowchart LR\nA --> B")?;

// Note: when calling low-level `render()` / `render_prepared()`, start from
// `renderer.default_svg_request()` rather than `SvgRequest::default()` so the
// renderer's `prefer_shoal_layout = false` setting is carried into the request.
let req = renderer.default_svg_request();
let _ = renderer.render(RenderRequest::svg(
    "flowchart LR\nA --> B",
    OperationControl::new(),
    req,
))?;

// Or keep Mermaid 13 syntax while only disabling implicit Shoal preference:
let no_shoal = Renderer::builder()
    .with_compatibility_policy(CompatibilityPolicy::Mermaid13)
    .with_prefer_shoal_layout(false)
    .build()?;
```

## CLI migration

`merman-cli render` and `merman-cli batch` now prefer Shoal by default and accept `--layout` and
`--compat`:

```sh
# Explicit layout override (wins over implicit Shoal preference)
merman-cli render diagram.mmd --layout dagre -o diagram.svg

# Roll back to Mermaid 12.4.1 compatibility (Parity SVG, no implicit Shoal)
merman-cli render diagram.mmd --compat mermaid12 -o diagram.svg
merman-cli batch docs/ --compat mermaid12 --out-dir out/
```

Notes:
- `--compat mermaid12` cannot be combined with `--svg-profile compact` (returns a CLI error);
  `--compat mermaid12 --fast` selects Parity SVG and disables implicit Shoal.
- `merman-cli mmdc` retains its `mmdc@11.16.0` CLI flag surface and uses the compiled default
  `Mermaid13` policy and Shoal preference unless a diagram or config selects another layout.

## Node, Web, Python, Swift, Android, Flutter, C ABI, and WASI

Prebuilt native packages (Node, Python, Apple, Android, Flutter, and C ABI/WASI SDKs) now bundle
**Shoal** alongside their existing legacy layout engines and prefer Shoal when `layout.backend` is
omitted. Options JSON schema remains `4`:

```json
{
  "version": 4,
  "layout": {
    "prefer_shoal": false
  }
}
```

- `prefer_shoal` is a 4-state preference: an explicit `layout.backend` always wins; `true` requires
  the `layout-shoal` capability; `false` disables implicit Shoal while still honoring explicit
  `layout: shoal` authored inside diagram source; omitted/`null` uses the artifact's compiled
  availability.
- In `@mermanjs/node` and `@mermanjs/web/slim`, pass `bindingOptions.layout.prefer_shoal = false`
  (or `layout: { prefer_shoal: false }` in Options JSON) to keep the family's non-Shoal default.
- Host-side `CompatibilityPolicy::Mermaid12` selection is exposed in Rust, `merman-cli`
  (`--compat mermaid12`), and Options JSON v4 via top-level `"compatibility": "mermaid-12"`
  (default `"mermaid-13"`, without bumping the schema version). Setting `"compatibility":
  "mermaid-12"` applies `Mermaid12` across parse, analysis, ASCII, and render operations, disables
  implicit Shoal when `layout.prefer_shoal` is omitted, rejects `svg.profile: "compact"`, and
  routes `@mermanjs/web/slim` to the full renderer.

## Security and parser defaults

- **`SecurityLevel::Stricter`:** Restricts navigation links (`<a>`) to relative-only targets and
  enables YAML anchor/alias rejection.
- **Deprecated security levels:** `antiscript` and `sandbox` normalize to `strict` (with a
  diagnostic warning when `editor-facts` evidence capture is enabled).
- **YAML anchors and inline metadata budgets:** YAML anchors and aliases are rejected under any of
  `Mermaid13`, `securityLevel: stricter`, or `ResourceProfile::Constrained`. Inline `@{ ... }`
  metadata in Flowchart, Agentflow, Kanban, Sequence, and JSON/YAML shares a bounded
  `YamlInlineBudget`.
- **Theme aliases:** `classic` maps to `default` and `classic-dark` maps to `dark`. Existing
  `default` and `redux-color`/`neo` theme families are unchanged.
