# Upgrade from Merman 0.12.x to 0.13.1

[Published versions](PREBUILT_PRODUCTS.md) · [Mermaid 13 syntax](../migrations/mermaid-13-0.md) · [ADR-0107](../adr/0107-mermaid-13-alignment-and-shoal-default.md)

## Eight call sites to check when upgrading to 0.13.1

| If your 0.12.x code… | Use this in 0.13.1 |
| --- | --- |
| Sets one layout for mixed documents | Use `Renderer::new()`, `prefer_shoal_layout()` or `--prefer-shoal`. `with_site_layout`, `with_default_layout` and `--layout` set an explicit root layout. Pie rejects `shoal`. |
| Installs a custom presentation engine | `with_presentation_engine` replaces inherited site settings for graphical operations. Configure the engine itself, scoping required layouts to a family such as `flowchart.layout`. |
| Replays Mermaid 12 diagrams | Enable `parity-svg,layout-mermaid-legacy` and use `Renderer::parity_v12()` or `builder.parity_v12_defaults()`. Mermaid 12 defaults to no implicit Shoal across planning, geometry and SVG. |
| Expects Mermaid DOM or HTML labels | Enable `parity-svg` and request `MermaidV12Parity` or `--svg-profile parity`. The default `parity` pipeline alone leaves producer selection at Auto. |
| Forces Compact for bare Flowcharts | Use `with_auto_output_profile()` or `--svg-profile auto` for compatible defaults. Apply Rust overrides after `fast_defaults()`. CLI `--fast` yields to an explicit profile. |
| Replaces services on a low-level request | Start with `renderer.default_svg_request()`. `with_environment` retains request preferences. `SvgRequest::from_environment` inherits them. Read `profile_preference()` to distinguish Auto from Parity. |
| Treats a returned plan as approval | Check `plan.is_ready()` and `missing_capabilities()`. A ready backend can still reject the model, such as rootless CoSE-Bilkent. |
| Enables `parity-svg` on `merman-rustdoc` for optional fallback | The macro selects Parity for every diagram when enabled. Use the default build for Auto and enable the layout features requested by includes. |

## Upgrade checklist

1. Update Cargo features using the table below. In defaults-off builds select a family, an
   output producer and the layouts you use.
2. Review SVG snapshots, DOM hooks and geometry. Rust and CLI now use Auto → `NativeCompact`
   on bare inputs. Shoal is the default for 11 families. Mindmap uses `tidy-tree`.
3. For v12 SVG, add `parity-svg`. For full replay add `layout-mermaid-legacy` and call
   `Renderer::parity_v12()`. Add `rough-svg` for `handDrawn` or `sketch`.
4. Review Rustdoc HTML labels and readable output. Both need `parity-svg`. The macro's Compact
   default includes strict validation and ID relocation via `svg-inline-contract`.
5. In CLI scripts use `--svg-profile parity` for v12 markup or `--compat mermaid12` for v12
   input and layouts too. In bindings, set `svg.profile` explicitly for portable behavior.

| Previous selection | 0.13.0 replacement |
| --- | --- |
| `complete-svg` on `merman` or `merman-rustdoc` | Remove it for new defaults. For v12 markup and older adapters select `parity-svg`, `layout-dagre` and `layout-cytoscape` as needed. |
| `complete-svg-elk` on either crate | Add `layout-elk` to the individual leaves above. The facade also offers `layout-mermaid-legacy` for all three engines. ELK adds EPL-2.0. |
| `experimental-system-font-query` on `merman` or `merman-export` | `platform-font-query` |
| CLI Cargo alias `experimental-system-font-query` | `platform-system-font-query` for explicit queries |
| CLI Cargo alias `windows-platform-font-default` | `platform-system-font-default` for default platform discovery |
| `ascii-diagrams` | Alias of `all-diagrams`. Select `ascii` for text output. |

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
| Default SVG output profile | `MermaidV12Parity` | Auto in Rust and CLI | Bare inputs use Compact across all 35 families. Bindings follow the v4 rule below. |
| Explicit unavailable layout (L2) | Legacy fallback to registered backend | Fail closed with typed error under `Mermaid13` | Requesting `elk`, `elk.*`, `flowchart-elk`, `dagre`, `cose-bilkent`, `grid`, `layered`, or `tala` without the compiled backend errors instead of silently degrading. |
| Native/WASI/Rust SVG profiles (19) | Legacy layouts per tier | Adds full `layout-shoal`; keeps existing legacy layouts per tier | `sdk-native-{standard,math}` and `sdk-wasi-{standard,math}` remain EPL-2.0-free. `rust-svg-basic` includes Parity alone. |
| Typst Universe WASM (`typst-wasm`) | Cytoscape, Dagre, Shoal (`14.82 MiB` stripped) | Shoal-only with `parity-svg` and `rough-svg` (`< 14.3 MiB` stripped) | Drops `layout-dagre` and `layout-cytoscape` to stay comfortably below Typst Universe's 15 MiB ceiling while keeping all 35 families and all 21 Theme v2 presets. Explicit `dagre`/`cose-bilkent`/`elk` requests fail closed with `missing-capability`. |
| Diagram families | 34 (`20/34` Compact/DrawList, `23/34` ASCII) | 35 (`35/35` Compact/DrawList, `35/35` ASCII) | Adds single logical `json` family (`json`, `json-beta`, `yaml`, `yaml-beta`) and `c4-beta` under `Mermaid13`, with Compact SVG and DrawList for all 35 families. Terminal output covers 34 diagrammatic families and `Info` as structured text. |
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
and produces Compact SVG for bare inputs. The defaults resolve 125 normal packages on Windows x64,
omitting Parity, `roughr-merman` and EPL-2.0 ELK. `merman-rustdoc` uses the same four defaults
and resolves 132 packages. See [feature recipes](../integrations/CHOOSING_MODES.md).

Auto projects inherited HTML settings and Sankey link colors to text and solid paint. Add
`parity-svg` for explicit HTML labels, trusted `themeCSS`, `sankey.linkColor: gradient` or
`SealedSvg` export fallback. Missing capabilities return `MissingCapability`. Compiling both
SVG options preserves Auto. DirectPaint can export admitted scenes with codecs and fonts alone.

### 2. Opt back into legacy Mermaid 12 behavior (rollback recipe)

If you require Dagre, ELK, or Cytoscape layouts, or Mermaid 12.4.1 parsing and
fallback semantics:

```toml
[dependencies]
merman = { version = "0.13.0", features = ["parity-svg", "layout-mermaid-legacy"] }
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
`--compat`. Use `--no-prefer-shoal` to keep Mermaid 13 syntax and select family defaults.
Explicit layouts still take precedence. `--prefer-shoal` also works with `--compat mermaid12`.

```sh
# Keep Mermaid 13 semantics with v12 markup
merman-cli render diagram.mmd --svg-profile parity -o diagram.svg

# Explicit layout override (wins over implicit Shoal preference)
merman-cli render diagram.mmd --layout dagre -o diagram.svg

# Roll back to Mermaid 12.4.1 compatibility (Parity SVG, no implicit Shoal)
merman-cli render diagram.mmd --compat mermaid12 -o diagram.svg
# Process one Markdown document per invocation.
merman-cli batch docs/guide.md --compat mermaid12 --output-dir out/
```

Default and distribution builds include both `parity-svg` and `rough-svg`. The CLI `rustdoc` feature selects Parity for static publishing.

- `--compat mermaid12` cannot be combined with `--svg-profile compact` (returns a CLI error);
  `--compat mermaid12 --fast` selects Parity SVG and disables implicit Shoal.
- `merman-cli mmdc` retains its `mmdc@11.16.0` CLI flag surface and uses the compiled default
  `Mermaid13` policy and Shoal preference unless a diagram or config selects another layout.

## Node, Web, Python, Swift, Android, Flutter, C ABI, and WASI

Prebuilt native packages (Node, Python, Apple, Android, Flutter, and C ABI/WASI SDKs) now bundle
**Shoal** alongside their existing legacy layout engines and prefer Shoal when `layout.backend` is
omitted. Options JSON v4 preserves Parity when the artifact supports it and `svg.profile` is omitted. Compact-only custom artifacts default to Auto and reject explicit `"parity"`. To request Compact with available fallback, set `"svg": {"profile": "auto"}`. For v12 replay use the following options.

```json
{
  "version": 4,
  "compatibility": "mermaid-12",
  "svg": { "profile": "parity" }
}
```

- `layout.prefer_shoal` distinguishes omitted, `null`, `true`, and `false`: an explicit `layout.backend` takes precedence over `layout.prefer_shoal` and root `site_config.layout`; `true` requires the `layout-shoal` capability (and applies even under `mermaid-12`); `false` disables implicit Shoal while still honoring explicit `layout: shoal` authored inside diagram source; omitting the field inherits the engine baseline, whereas explicit `null` clears an inherited preference and restores the active `compatibility` default (`true` under `mermaid-13` when `layout-shoal` is compiled, `false` under `mermaid-12`).
- In `@mermanjs/node` and `@mermanjs/web/slim`, pass `layout.prefer_shoal = false`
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
- **Theme aliases:** `auto` and `classic` map to `default` and `classic-dark` maps to `dark`. Existing
  `default` and `redux-color`/`neo` theme families are unchanged.
