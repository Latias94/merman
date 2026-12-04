# Migrating from Theme v1 (`0.10.0` / `0.11.0`) to Theme v2

Theme v2 replaces the `schema_version: 1` recipe format shipped in `0.10.0` and `0.11.0` with a
compact `schema_version: 2` document shared across all 34 SVG diagram families and color
ASCII/Unicode output. Documents with `"schema_version": 1` are rejected explicitly so legacy
recipes fail closed instead of silently dropping rules or skipping contrast verification.

For full Theme v2 authoring details, see the [Theme v2 guide](../rendering/custom-diagram-themes.md)
and [schema](../../schemas/theme-v2.schema.json).

## 1. Built-in preset mapping (`v0.11.0` -> Theme v2)

Theme v2 ships with **21 built-in presets** (**31 Light/Dark appearances**). Paired light and dark
designs now share one preset ID and switch with `--appearance light` / `--appearance dark` (or
`Appearance::Light` / `Appearance::Dark`).

### Former built-in `ThemePreset` entries (14 in `v0.11.0`)

| `v0.11.0` preset ID | Status in Theme v2 | Recommended Theme v2 equivalent |
| --- | --- | --- |
| `gruvbox-light` | Merged into paired preset | `gruvbox` (`--appearance light`) |
| `gruvbox-dark` | Merged into paired preset | `gruvbox` (`--appearance dark`, default) |
| `cyberpunk` | Kept | `cyberpunk` (`dark`) |
| `paper-cut` | Kept | `paper-cut` (`light`) |
| `carbon-copy` | Kept | `carbon-copy` (`light`) |
| `pop-art` | Kept | `pop-art` (`light`) |
| `editor-light` | Removed | `studio` (`light`) or `paper` (`light`) |
| `editor-dark` | Removed | `studio` (`dark`) or `tokyo` (`dark`) |
| `one-dark` | Removed | `tokyo` (`dark`) or `studio` (`dark`) |
| `ayu-light` | Removed | `paper` (`light`) or `studio` (`light`) |
| `ayu-dark` | Removed | `gruvbox` (`dark`) or `tokyo` (`dark`) |
| `brutalist` | Removed | `bauhaus` (`light`), `swiss` (`light`), or `paper-cut` (for hard offset shadows) |
| `spotless` | Removed | `studio` (`light`) or `monograph` (`light`) |
| `ghibli` | Removed | `botanical` (`light`) or `ukiyo` (`light`) |

### Former Playground gallery `.theme.json` recipes (17 in `v0.11.0`)

Seven standalone gallery recipes from `0.10.0`/`0.11.0` were promoted to built-in Theme v2 presets;
the remaining ten were retired and can be approximated via `extends`:

| `v0.11.0` gallery recipe | Status in Theme v2 | Recommended Theme v2 starting point |
| --- | --- | --- |
| `aurora`, `blueprint`, `lacquer`, `monograph`, `phosphor`, `prism`, `riso` | Promoted to built-in presets | Pass the same preset ID directly (`--theme aurora`, `--theme riso`, etc.) |
| `atlas`, `field-notes`, `reading`, `porcelain` | Retired | `paper` (`light`) or `studio` (`light`) |
| `chalk` | Retired | `sketch` (`dark` or `light`) |
| `grove` | Retired | `botanical` (`light`) |
| `letterpress` | Retired | `monograph` (`light`) or `paper` (`light`) |
| `metro`, `signal` | Retired | `swiss` (`light`/`dark`) or `high-contrast` (`light`/`dark`) |
| `nightfall` | Retired | `tokyo` (`dark`) or `studio` (`dark`) |

## 2. Recreating a removed preset or migrating a `schema_version: 1` JSON file

Theme v2 derives semantic roles in OKLCH from a few core colors (`seed`) and lets you override
individual painted surfaces (`roles`), geometry (`form`), fonts (`typography`), or per-family
series (`overrides`). Most 100-line `schema_version: 1` recipes translate into 10 to 20 lines of
`schema_version: 2` JSON.

### Field mapping (`schema_version: 1` -> `schema_version: 2`)

| `schema_version: 1` concept | `schema_version: 2` equivalent |
| --- | --- |
| `design.tokens` (`canvas`, `accent`, `ink`, `surface`, `outline`, `connector`) | `seed` (`canvas`, `accent`, `ink`, `surface`) and `roles` (`surface.node`, `surface.container`, `surface.callout`, `stroke.border`, `stroke.connector`, `ink.primary`, `ink.muted`) |
| `design.tokens` (`series`, `pie-series`) | `data` (`ink`, `fill`, `fill_ink`, `pattern_encoding`) or per-family `overrides[].data` |
| `design.canvas.base` | `roles.canvas` (supports a solid color or a `linear` gradient; `surface.*` and `stroke.*` roles take solid colors) |
| `design.typography` | `typography` (`sans`, `mono`, `display`, `scale`, `weight_heading`, `weight_body`) |
| Per-family `design.rules` (radii, strokes, shadows) | `form` (`radius`, `stroke_width`, `connector_width`, `edge_style`, `marker_style`, `elevation`) and `overrides[]` |
| Separate light/dark recipe files | Single document with `appearances.light` / `appearances.dark` and `default_appearance` |

### Step-by-step workflow

1. **Retrieve your old colors (optional).** If you relied on a removed `v0.11.0` preset or gallery
   file without a local copy, you can inspect the historical `v0.11.0` recipe in Git history (for
   example, `git show v0.11.0:playground/src/themes/recipes/nightfall.theme.json`).
2. **Start from the closest built-in Theme v2 preset.** Export a preset if you want a full baseline,
   or write a small `extends` overlay:
   ```sh
   merman-cli theme list
   merman-cli theme export studio -o studio.theme.json
   ```
3. **Author a minimal `schema_version: 2` overlay.** For example, recreating the retired `nightfall`
   palette on top of `studio`:
   ```json
   {
     "schema_version": 2,
     "extends": "studio",
     "default_appearance": "dark",
     "appearances": {
       "dark": {
         "seed": { "canvas": "#171D27", "surface": "#242D3B", "ink": "#E7ECF4", "accent": "#96B9D8" },
         "roles": {
           "surface.container": "#202938",
           "surface.callout": "#31394A",
           "stroke.border": "#72839B",
           "stroke.connector": "#9AAEC8"
         }
       }
     },
     "form": { "radius": 6, "stroke_width": 1.5, "connector_width": 1.5 }
   }
   ```
4. **Check contrast and import into renders.**
   ```sh
   merman-cli theme check nightfall-v2.theme.json --strict-contrast
   merman-cli render diagram.mmd --theme nightfall-v2.theme.json -o diagram.svg
   ```
   `--theme` accepts any regular file path (with or without a `.json` extension) or `-` for stdin.
   In bindings, pass the parsed JSON object as `"theme": { ... }` or
   `"theme": { "document": { ... }, "appearance": "dark" }` in Options JSON schema `4`.

## 3. API and contract migration summary

| Surface | `0.11.0` (Theme v1) | Current (Theme v2) |
| --- | --- | --- |
| Rust facade (`merman::theme`) | `DiagramThemeCompiler::compile_preset(ThemePreset::...)` + `SvgRequest::with_theme` | `ThemeSelection::preset(BuiltinPreset::Studio, Some(Appearance::Dark))` + `SvgRequest::with_native_theme`, or `ThemeCompiler::compile_json` -> `ThemeSelection::compiled` |
| Rust / TS / Python types | `ThemeRecipeV1`, `CompiledDiagramTheme` | `ThemeDocument`, `ResolvedTheme` |
| Binding Options JSON | Schema `3` (`theme.recipe` / `theme.spec`) | Schema `4` (`theme: "studio"`, `theme: { preset, appearance }`, or `theme: { document, appearance }`) |
| Authoring operations | `export-theme-preset-json`, `materialize-theme-json`, `describe-theme-support-json` | `theme-catalog`, `export-theme-preset`, `resolve-theme` |
| Render metadata | `theme_execution_evidence` (`version: 2`) | `theme_outcome` |

See [Unreleased contract versions](../release/UNRELEASED_CONTRACT_VERSIONS.md#theme-v2-follow-up)
and [Binding options JSON](../bindings/OPTIONS_JSON.md#diagram-theme) for the full contract table.
