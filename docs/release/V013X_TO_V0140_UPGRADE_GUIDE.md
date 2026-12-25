# Upgrading from Merman 0.13.x to 0.14.0

Merman `0.14.0` preserves all `0.13.x` wire, schema, and ABI versions (Options JSON schema `4`, Theme v2 schema `2`, CLI contract `9`, Web transport `12`, Node transport `3`, Native C / Flutter ABI `4`, UniFFI API `8`, Android JNI `2`, WASI ABI `1`, and ASCII schema `4`) while adding `DrawListBin v1` (`draw-list-bin`) across every platform, upgrading `fonttide` to `0.5.0`, upgrading all five vendored rendering crates, and eliminating `ttf-parser` (`RUSTSEC-2026-0192`) workspace-wide.

## 1. Rust `merman-export` (`merman-usvg 0.51.0` API migration)

`merman-usvg` upgraded from `0.50.4` to `0.51.0`, removing the lifetime parameter from `usvg::Options` and separating resolvers into `usvg::Resolvers`.

- **Direct `merman-export` callers using `NativeFontContext::apply_to_usvg_options`:**
  - Before (`0.13.x`): `context.apply_to_usvg_options(&mut options);` followed by `usvg::Tree::from_str(svg, &options)`
  - After (`0.14.0`):

```rust
let mut options = usvg::Options::default();
let font_resolver = context.apply_to_usvg_options(&mut options);
let resolvers = usvg::Resolvers {
    font: font_resolver.as_ref(),
    ..Default::default()
};
let tree = usvg::Tree::from_str(svg, &options, &resolvers)?;
```

- High-level `merman-export` entry points (`svg_to_png*`, `svg_to_jpeg*`, `svg_to_pdf*`, `svg_to_outlined_svg*`, and `DirectPaint` exports) require **no caller changes**.
- `NativeFontContext::trim_caches(aggressive: bool)` is newly available to release cached font bytes, open file handles, and shaping caches under memory pressure without recreating the context.

## 2. Independent crate prerequisites

If you consume any of Merman's independently versioned crates directly from crates.io, update to:

| Crate | `0.13.1` | `0.14.0` prerequisite | Highlight |
| --- | --- | --- | --- |
| `fonttide` | `0.4.0` | `0.5.0` | Zero-materialization `locate_fallback`, 32-FD `ExternalGlyphReader` (`glyf`/`CFF`/`CFF2`/`sbix`/`CBDT`/`SVG`), streaming `BitmapStrikeFilter`, Android OEM XML, HarmonyOS NEXT `fontconfig.json`, iOS disk-first & downloadable-asset detection, `FTIC` v1 scan cache, `trim_caches` |
| `roughr-merman` | `0.13.0` | `0.13.1` | Upstream `rough-rs` fixes and `ryu-js 1.0.4` / `svgtypes 0.16.2` alignment (`0.13.x` SemVer-compatible) |
| `merman-usvg` | `0.50.4` | `0.51.0` | Lifetime-free `Options` + `Resolvers`, unified `skrifa 0.50` / `read-fonts 0.47` / `harfrust 0.16` / `roxmltree 0.21.3` |
| `merman-resvg` | `0.50.1` | `0.51.0` | Adopts `filtra 0.1.1` (drops `BSD-2-Clause` `iir_blur.rs`; crate is now `MIT OR Apache-2.0`) |
| `merman-krilla` | `0.8.5` | `0.9.0` | `krilla 0.9` (`pdf-writer 0.16`, `subsetter 0.2.6`, `xmp-writer 0.3.4`), drops unused `imagesize` |
| `merman-krilla-svg` | `0.8.2` | `0.9.0` | Tracks `merman-usvg 0.51` and `merman-krilla 0.9` |
| `tree-sitter-mermaid` | `0.3.7` | `0.3.7` (unchanged) | Reused unchanged from crates.io / npm |

## 3. Adopting `DrawListBin v1` (`MDLB`)

Every prebuilt SDK and `merman-cli` now ships `draw-list-bin` (`DrawListBin v1`) alongside `draw-list-json`:

- **Rust:** `Renderer::render_draw_list_binary` / `render_draw_list_binary_with` / `PreparedDiagram::render_draw_list_binary` (streams directly from `PaintScene` without allocating an owned intermediate `DrawList` when `!expand_markers`).
- **CLI:** `merman-cli render --format draw-list-bin` (and `batch`).
- **Web & Node:** `drawListBinary()` / `drawListBinarySync()` + zero-copy `openDrawList()` decoder.
- **Python / Swift / Kotlin / Dart:** `draw_list_binary(...)` (Python) and `drawListBinary(...)` (Swift, Kotlin, Dart) on both one-shot and reusable engine clients.
- **Deploy matched pairs:** Keep generated wrappers and native/WASM artifacts on the same `0.14.0` release (UniFFI codegen upgraded from `0.32` to `0.33`, preserving UniFFI API `8`).

## 4. XML 1.0 strictness (`roxmltree 0.21.3`)

Prepared XML fragments now reject surrogate or out-of-range numeric character references (such as `&#xD800;`) and reserved `xml` processing instruction targets (`<?xml ...?>`) to match `roxmltree 0.21.3` and XML 1.0 well-formedness. Valid Mermaid diagrams are unaffected.
