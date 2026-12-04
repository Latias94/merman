# merman-theme-contract

[![Crates.io](https://img.shields.io/crates/v/merman-theme-contract.svg)](https://crates.io/crates/merman-theme-contract) [![Documentation](https://docs.rs/merman-theme-contract/badge.svg)](https://docs.rs/merman-theme-contract) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

`merman-theme-contract` provides immutable native theme values shared across diagram families. Enable `compile` to compile standalone Theme v2 JSON. Enable `presets` to compile or extend the built-in designs. Both features are off by default.

```rust
# #[cfg(feature = "presets")]
# fn example() -> Result<(), merman_theme_contract::v2::ThemeError> {
use merman_theme_contract::v2::{Appearance, BuiltinPreset, ThemeCompiler};

let compiler = ThemeCompiler::new();
let preset = compiler.compile_preset(BuiltinPreset::Studio, Some(Appearance::Dark))?;
let document = br##"{
  "schema_version": 2,
  "extends": "studio",
  "seed": { "accent": "#0052CC" },
  "form": { "radius": 8 }
}"##;
let theme = compiler.compile_json(document, Some(Appearance::Dark))?;
assert_eq!(theme.form().radius, 8.0);
# Ok::<(), merman_theme_contract::v2::ThemeError>(())
# }
```

Use the [Theme v2 JSON Schema](https://merman.dev/schemas/theme-v2.schema.json) to author documents. See the [theme guide](https://github.com/Latias94/merman/blob/main/docs/rendering/custom-diagram-themes.md) for CLI and SDK entry points.

For a standalone theme, each declared appearance must supply `canvas`, `ink`, and
`accent` after its `seed` is merged with the top-level `seed`. Appearance values
win. Colors accept `#RGB`, `#RGBA`, `#RRGGBB`, and `#RRGGBBAA`. A canvas seed also
accepts `"transparent"`. Family overrides use logical IDs such as `flowchart`,
`sequence`, and `requirement`, not source headers or parser aliases.

`merman-cli theme check` checks every declared or inherited appearance. Use
`--appearance light` or `--appearance dark` to check one. The JSON report keeps
`resolved`, the 13-row `contrast` summary, and `notices` for the selected or
default appearance (the first checked appearance if no default is declared).
`detailed_contrast` includes the additional graphics rows. When more than one
appearance is checked, `appearances` contains the individual reports.
With `--strict-contrast`, top-level `ok` and the exit code reflect every checked
appearance. The targets include 4.5:1 for text and 3.0:1 for connectors, key
borders, status colors, and categorical ink. Opposite canvas polarity is advisory.
