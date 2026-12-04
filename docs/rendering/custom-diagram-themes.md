# Theme v2

Merman native themes share a canvas, semantic paints, categorical colors, typography, and form across diagram families. Start from a preset to edit a few settings or export the full design. [Schema](../../schemas/theme-v2.schema.json) | [Migrating from Theme v1](../migrations/theme-v1-to-v2.md)

## Select and customize a theme

```sh
merman-cli theme list
merman-cli render diagram.mmd --theme studio --appearance dark -o diagram.svg
merman-cli theme export studio -o studio.theme.json
merman-cli theme check studio.theme.json --json
merman-cli render diagram.mmd --theme studio.theme.json -o diagram.svg
```

`--theme` accepts an existing regular file with any extension. A bare preset or Mermaid theme ID takes precedence over a file with the same name. Pass `-` to read a theme document from standard input.

Theme v2 ships with 21 built-in presets. `theme list` shows their available appearances and defaults.

| Collection | Preset IDs |
| --- | --- |
| Reading | `studio`, `prism`, `paper`, `monograph`, `swiss`, `high-contrast` |
| Editor | `gruvbox`, `tokyo` |
| Art | `paper-cut`, `riso`, `carbon-copy`, `blueprint`, `lacquer`, `cyberpunk`, `pop-art`, `aurora`, `sketch`, `bauhaus`, `phosphor`, `ukiyo`, `botanical` |

A document can extend a preset and override only the values it needs. This example changes the accent and shape radius for both appearances.

```json
{
  "schema_version": 2,
  "extends": "studio",
  "seed": { "accent": "#0052CC" },
  "form": { "radius": 8 }
}
```

Themes may declare `light`, `dark`, or both. Within a document, the selected appearance's `seed` and `roles` take precedence over that document's shared values. Both layers of an extending document take precedence over its preset. Set `default_appearance` to choose the default of a full document. `theme check` reports syntax, schema, and contrast issues. Add `--strict-contrast` to fail on a contrast warning.

Use `overrides` to specialize roles, form, typography, or categorical `data` by family. A data patch replaces only the specified fields. For example, this keeps Studio's colors and enables a second visual cue for Pie and XY Chart. Omit `appearance` to apply the override in both modes, or set it to `light` or `dark` to target one.

```json
{
  "schema_version": 2,
  "extends": "studio",
  "overrides": [
    {
      "families": ["pie", "xychart"],
      "data": { "pattern_encoding": true }
    }
  ]
}
```

You can also override `data.ink`, `data.fill`, and `data.fill_ink`. Contrast checks use the selected family's effective paint. Applying a family contrast repair writes back to that family's override without changing the shared palette.

Only the `canvas` paint role supports a linear gradient. Use a literal color for `surface.*` and `stroke.*` roles, including `transparent` where you want no paint. Replace any gradient previously assigned to these roles with the solid color you intend to render.

In the Playground, open **Theme library** to browse the installed presets. Select a design and preview its appearances on a Flowchart, Sequence, Pie, or your current diagram. **Apply theme** uses that choice in the workspace. A `?theme-design=<preset-id>` link opens the same preview and can accompany a shared workspace URL fragment. [Preview Riso](https://frankorz.com/merman/?theme-design=riso)

For a classic Mermaid look, pass its name to CLI `--theme` or set `site_config.theme` in bindings. A native theme supplies global visual settings in place of Mermaid's `theme`, `themeVariables`, `darkMode`, and root typography. Mermaid layout settings and local styles such as Flowchart `classDef`, `style`, and `linkStyle` still apply. To use Mermaid's visual settings when a diagram explicitly selects a Mermaid theme, pass `--theme-precedence source`.

## Graphics and terminal output

Use `--background '#112233'` or `--background transparent` to replace the base of the diagram canvas. Theme textures remain visible over paint with nonzero opacity. A fully transparent canvas suppresses them. Raster and PDF matte settings belong to the destination output.

The theme compiler checks title ink against both canvas and container surfaces. Unless authored, callout and emphasis ink is chosen against the final surface and canvas, including transparency. Native Gantt task
labels choose ink against the painted row and bar opacity. Transparent Venn diagrams evaluate area
ink against the transparent canvas reference, including partially opaque area fills.

Direct PNG, JPEG, and PDF renders use a known opaque destination color when choosing automatic Pie percentage ink over a translucent canvas. Automatic ink considers the full canvas gradient. Standalone SVG and reusable rendered documents choose their ink during SVG rendering using the theme appearance and canvas.

Set `canvas.padding_px` in an appearance to add space around the diagram inside the SVG viewport. The canvas paint and textures fill the expanded area.

The terminal palette uses the selected family's native colors when you render ASCII or Unicode with `--ascii-color truecolor` or `--ascii-color ansi256`. A binding option `ascii.theme` can supply a separate terminal palette.

## Use a theme in an application

```rust
use merman::theme::{Appearance, BuiltinPreset, ThemeSelection};
use merman::{OperationControl, RenderRequest, Renderer, SvgRequest};

let theme = ThemeSelection::preset(BuiltinPreset::Studio, Some(Appearance::Dark));
let request = SvgRequest::default().with_native_theme(theme);
let svg = Renderer::new().render_svg_data(RenderRequest::svg(
    "flowchart LR\nA --> B", OperationControl::new(), request,
))?;
# Ok::<(), merman::RenderError>(())
```

To reuse an editable document across requests, call `ThemeCompiler::compile_json` and pass the resulting shared theme to `ThemeSelection::compiled`. Each graphical request, including one made from prepared source, can select its own theme.

Use `themeCatalog()` to populate a theme picker in Web and Node. `exportThemePreset(id)` returns an editable document. `resolveTheme(document, options)` accepts an object or raw JSON and reports compilation notices or a document-relative diagnostic. The Playground theme workshop offers preset selection, color and form controls, JSON editing, contrast diagnostics, and preview.

[Binding options](../bindings/OPTIONS_JSON.md#diagram-theme) · [Family support](diagram-theme-coverage.md) · [Rust example](../../crates/merman/examples/custom_diagram_theme.rs)

## Design references and license

Selected visual theme directions (including historical 0.10.0 gallery designs such as Brutalist,
Spotless, Cyberpunk, and Ghibli, and Theme v2's `cyberpunk`) draw design inspiration from
[Modern Mermaid by gotoailab](https://github.com/gotoailab/modern_mermaid) (snapshot commit
[`a021cbce37fc0b07a9f4791c28e983101ea06f2d`](https://github.com/gotoailab/modern_mermaid/tree/a021cbce37fc0b07a9f4791c28e983101ea06f2d),
MIT-licensed, copyright 2024 Modern Mermaid Team). Keep the
[license notice](../../fixtures/themes/licenses/modern-mermaid-MIT.txt) and follow the
[design-reference and font policy](../alignment/EXTERNAL_FIXTURES.md#design-references-and-fonts)
when refreshing reference material. `cyberpunk` also draws palette contrast inspiration from
[Cyberpunk 2077](https://www.cyberpunk.net/us/en/cyberpunk-2077) using original vector recipes and
host fonts without game artwork, logos, or brand fonts. The historical 0.10.0 Theme v1 gallery is
retained in Git history at tag [`v0.10.0`](https://github.com/Latias94/merman/blob/v0.10.0/docs/rendering/theme-gallery/README.md).
