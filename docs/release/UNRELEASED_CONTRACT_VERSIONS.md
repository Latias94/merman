# Unreleased contract version audit

The baseline is published [v0.13.1](../../CHANGELOG.md#0131---2026-12-19) (2026-12-19).
Deploy generated wrappers and native or WASM artifacts from the same revision.

## Published v0.13.1 baseline

| Surface | Version |
| --- | --- |
| Mermaid reference / oracle | Dual-track: `12.4.1` SVG Parity baseline + `13.0.0` GA input semantics |
| Theme v2 documents and catalog | Schema `2` |
| Binding Options JSON | Schema `4` |
| CLI discovery and commands | Contract `9` |
| Web / Node.js transports | API `12` / API `3` |
| Native C / Flutter | ABI `4` |
| UniFFI (Python / Swift) | API `8` |
| Android JNI | Transport `2` |
| WASI | ABI `1` |
| Typst plugin | ABI `4` (wrapper follows its own release track) |
| Analysis facts / diagnostics | Schema `3` / schema `1` |
| ASCII output / DrawList | Schema `4` / schema `1` |

The [mmdc compatibility contract](../alignment/CLI_COMPATIBILITY.md) follows `mmdc@11.16.0`.
The [reference bundle](../../tools/upstreams/MERMAID_REFERENCE_BUNDLE.json) selects CLI
`12.2.0` for upstream verification. See [publish order](PUBLISH_ORDER.md) for independent
channels, including Typst.

## v0.14.0 changes

See the [0.13.x to 0.14.0 upgrade guide](V013X_TO_V0140_UPGRADE_GUIDE.md) for consumer actions.
All existing wire, schema, and ABI version numbers from `0.13.1` remain unchanged:

| Surface | Published `0.13.1` | `0.14.0` | Summary of additive / behavioral change |
| --- | --- | --- | --- |
| DrawList wire format | DrawList JSON v1 (`draw-list-json`) | DrawList JSON v1 + DrawListBin v1 (`draw-list-bin`) | Additive binary `MDLB` wire format exposed across Rust, CLI (`--format draw-list-bin`), C ABI, UniFFI, Android JNI, Flutter, Node, Web, and WASI. |
| Binding Options JSON & SDK helpers | Schema `4` | Schema `4` | Additive typed `MermanCompatibility` and `MermanSvgOptions` builders across Swift, Kotlin, Dart, and Python; `compatibility` wired through analysis, LSP, CLI, VS Code, and Typst. |
| UniFFI (Python / Swift) | API `8` (UniFFI `0.32`) | API `8` (UniFFI `0.33`) | Regenerated Swift/Python bindings using UniFFI `0.33.0`; deploy wrappers and native artifacts from the same `0.14.0` build. |
| Rust `merman-export` | `merman-usvg 0.50.4`, `fonttide 0.4.0` | `merman-usvg 0.51.0`, `fonttide 0.5.0` | `NativeFontContext::apply_to_usvg_options` returns `Box<dyn usvg::FontResolver>` for lifetime-free `usvg 0.51` `Resolvers`; adds `NativeFontContext::trim_caches(aggressive)` and CSS Fonts 4 UI family aliases. |
| Independent rendering prerequisites | `fonttide 0.4.0`, `roughr-merman 0.13.0`, `merman-usvg 0.50.4`, `merman-resvg 0.50.1`, `merman-krilla 0.8.5`, `merman-krilla-svg 0.8.2` | `fonttide 0.5.0`, `roughr-merman 0.13.1`, `merman-usvg 0.51.0`, `merman-resvg 0.51.0`, `merman-krilla 0.9.0`, `merman-krilla-svg 0.9.0` | Eliminates `ttf-parser` (`RUSTSEC-2026-0192`) workspace-wide and removes `BSD-2-Clause` `iir_blur.rs` from `merman-resvg`. `tree-sitter-mermaid` remains `0.3.7`. |
| Prepared XML fragments | `roxmltree 0.21.1` quirks | `roxmltree 0.21.3` strict XML 1.0 | Rejects surrogate/out-of-range numeric character references (such as `&#xD800;`) and reserved `xml` processing instruction targets. |
