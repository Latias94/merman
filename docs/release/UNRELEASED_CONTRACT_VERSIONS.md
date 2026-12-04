# Unreleased contract version audit

This page tracks unreleased public contract changes on `main` relative to the latest published
workspace release (`v0.11.0`). Earlier release baselines and historical `0.8.0` / `0.10.0` audit
notes are retained in Git history at tags `v0.10.0` and `v0.11.0`.

## Theme v2 follow-up

Changes since published `v0.11.0` (Options JSON schema `3`, CLI contract `8`, Web transport `11`,
Node transport `2`, Native C ABI `3`, UniFFI API `8`, ASCII output schema `4`):

| Surface | Published `v0.11.0` | Current `main` | Reason |
| --- | --- | --- | --- |
| Theme documents and catalog | Schema `1` | Schema `2` | Native Theme v2 documents (21 presets / 31 Light & Dark appearances, `overrides[].data`), unified contrast grading/auto-fix, and `theme_outcome` render metadata. |
| Binding Options JSON | Schema `3` | Schema `4` | Carries the Theme v2 `theme` grammar (`export-theme-preset`, `resolve-theme`, `theme-catalog`), `draw_list.expand_markers`, `svg.outlines`, and `svg.native_math_fallback`. |
| CLI contract | `8` | `9` | `merman-cli theme list --json`, `theme export`, and `theme check` return schema-2 catalogs and documents; adds `--format draw-list-json` / `--draw-list-expand-markers`, `--svg-outlines`, and `--native-math-fallback`; `cli-release` and default source builds now bundle `layout-shoal`. |
| Web transport | `11` | `12` | Exposes Theme v2 exports, `drawListJson` / `drawListJsonWithTextMeasurer`, and native render `theme_outcome` / `native_math_fallback` metadata; `web-full` and `web-render` now bundle `layout-shoal`. |
| Node transport | `2` | `3` | Replacement Theme v2 operation IDs, catalog shape, `drawListJson` / `drawListJsonSync`, object `options` on `MermanOperationRequest`, and `theme_outcome` / `native_math_fallback` metadata; `@mermanjs/node` and `@mermanjs/node-wasm` now bundle `layout-shoal`. |
| Native C ABI | `3` | `4` | Reserves retired Theme v1 operation codes, assigns new codes to Theme v2 operations, and adds `MERMAN_NATIVE_OPERATION_DRAW_LIST_JSON` (code `20`). |
| Typst plugin ABI (wrapper `0.7.0`) | `3` (wrapper `0.6.0`) | `4` | Theme v2 selection and authoring with the same export signatures as `0.6.0`. |
| UniFFI API (Python / Swift) | `8` | `8` | Continues generic operation dispatch and adds `draw_list_json` / `drawListJson`; update wrappers, native libraries, and Options JSON schema `4` together. |
| Android JNI | `2` | `2` | Continues generic operation dispatch and adds `drawListJson`; upgrade the AAR and Options JSON schema `4` together. |
| Rust `ExportError` (`merman-export` / `merman::svg::export`) | Unit variants (`SvgParse`, `PngEncode`, `JpegEncode`, `PdfConvert`) | Tuple variants carrying sanitized cause `String` (`SvgParse(String)`, `PngEncode(String)`, `JpegEncode(String)`, `PdfConvert(String)`) | Preserves underlying SVG/PNG/JPEG/PDF backend diagnostic causes instead of discarding them. Pattern-matching callers migrate `ExportError::SvgParse` -> `ExportError::SvgParse(_)` (and likewise for `PngEncode`, `JpegEncode`, `PdfConvert`). |

Deploy generated wrappers with native or WASM artifacts built from the same revision.
See the [Theme v2 guide](../rendering/custom-diagram-themes.md) and
[Binding Options JSON](../bindings/OPTIONS_JSON.md#diagram-theme).

## Source appearance and render-evidence follow-up

This `0.10.0-alpha.2` migration (analysis facts schema `3` with required per-diagram `appearance`
evidence, `theme_execution_evidence.version: 2`, and Web transport API `9`) shipped in stable
`0.10.0`. See the [0.9.3 to 0.10.0 upgrade guide](V093_TO_V0100_UPGRADE_GUIDE.md) and the
[archived v0.10.0 contract audit](https://github.com/Latias94/merman/blob/v0.10.0/docs/release/UNRELEASED_CONTRACT_VERSIONS.md#source-appearance-and-render-evidence-follow-up)
for the historical transition record.
