# Changelog

All notable changes to this project will be documented in this file.

The format is based on *Keep a Changelog*, and this project adheres to *Semantic Versioning*.

## [0.14.0] - 2026-12-26

Merman 0.14.0 delivers `DrawListBin v1` (`MDLB`) across every language and CLI surface, upgrades `fonttide` to `0.5.0` and all five vendored rendering crates (`merman-usvg`/`merman-resvg` `0.51.0`, `merman-krilla`/`merman-krilla-svg` `0.9.0`, `roughr-merman` `0.13.1`), eliminates `ttf-parser` (`RUSTSEC-2026-0192`) workspace-wide, polishes Shoal layout geometry, shrinks native/WASM artifacts, and accelerates end-to-end rendering. All 0.13.x wire, schema, and ABI versions carry forward unchanged. [0.13.x to 0.14.0 upgrade guide](docs/release/V013X_TO_V0140_UPGRADE_GUIDE.md)

### Added

- **Cross-platform `DrawListBin v1` (`MDLB`):** Emit deterministic binary draw lists across Rust (`render_draw_list_binary*` and `lean-draw-list`, streaming directly from `PaintScene`), C ABI, UniFFI (Swift and Python), Android JNI, Flutter/Dart, Node (`drawListBinary` / `openDrawList`), Web (`@mermanjs/web` / `@mermanjs/web-render`), WASI, and `merman-cli render --format draw-list-bin`, paired with a zero-copy JS decoder. [DrawListBin v1](docs/rendering/DRAW_LIST.md#drawlistbin-v1-mdlb) ([#617](https://github.com/Latias94/merman/pull/617), [#621](https://github.com/Latias94/merman/pull/621), [#622](https://github.com/Latias94/merman/pull/622), [#632](https://github.com/Latias94/merman/pull/632), [#637](https://github.com/Latias94/merman/pull/637))
- **End-to-end `compatibility`, LSP intelligence, Playground Canvas, and Rustdoc Theme v2:** Wire Mermaid 13/12 `compatibility` through analysis, LSP, CLI, VS Code, and Typst; add LSP `documentHighlight` and `source.fixAll`, VS Code v0.13 controls, a Playground Canvas renderer driven by `DrawListBin v1`, and Theme v2 presets in `merman-rustdoc`. ([#630](https://github.com/Latias94/merman/pull/630))
- **Harmonized typed SDK SVG options:** Add typed `MermanCompatibility` enums and `MermanSvgOptions` builders across Swift, Kotlin, Dart, and Python alongside direct binary DrawList methods. ([#632](https://github.com/Latias94/merman/pull/632))
- **`fonttide 0.5.0` mobile-grade font engine and `NativeFontContext::trim_caches`:** Upgrade `fonttide` to `0.5.0` with zero-materialization `locate_fallback`, oversized-fallback skipping, 32-FD `ExternalGlyphReader` (`glyf`/`CFF`/`CFF2`/`sbix`/`CBLC`/`CBDT`/`SVG`), streaming `BitmapStrikeFilter` (cutting Apple Color Emoji `183.22 MiB` to `0.60 MiB` outline-stripped or `12.90 MiB` at `48px` on macOS Apple Silicon without loading the full file), Android OEM XML and HarmonyOS NEXT `fontconfig.json` discovery, iOS CoreText disk-first and downloadable-asset detection, `FTIC` v1 scan caching, CSS Fonts 4 UI design families, and `NativeFontContext::trim_caches(aggressive)` in `merman-export`. ([#634](https://github.com/Latias94/merman/pull/634))

### Changed

- **Vendor fork upgrades and complete `ttf-parser` elimination (`RUSTSEC-2026-0192`):** Upgrade `roughr-merman` (`0.13.1`), `merman-usvg` and `merman-resvg` (`0.51.0`, adopting `filtra 0.1.1` and dropping `BSD-2-Clause` `iir_blur.rs`), `merman-krilla` and `merman-krilla-svg` (`0.9.0`), and migrate KaTeX glyph outlining to `skrifa 0.50.0`, removing `ttf-parser` from both lockfiles with zero ignored advisories. In Rust `merman-export`, `NativeFontContext::apply_to_usvg_options` now returns `Box<dyn usvg::FontResolver>` for lifetime-free `usvg 0.51` `Resolvers`. [Upgrade guide](docs/release/V013X_TO_V0140_UPGRADE_GUIDE.md) ([#636](https://github.com/Latias94/merman/pull/636))
- **Shoal geometry and visual polish vs. Pele 1.13:** Improve corridor spline routing, balanced skyline component packing, polygon-contour port contacts, diamond label spans, teardrop self-loops, orthogonal segment nudging, struck title halos, Mindmap bilateral/outline layouts, EventModeling `FitWidth` wrapping, and single-pass `StateDB` construction. ([#633](https://github.com/Latias94/merman/pull/633))
- **Smaller native, Node, WASM, and Typst artifacts:** Switch `dist`/`native-sdk` profiles to `opt-level = "s"` with fat LTO (retaining `O3` for compute-hot kernels), strip Unix `.node` symbols via `node-release` while keeping panic unwinding for `MERMAN_PANIC`, replace HTML entity phf maps with a compact binary table, decouple KaTeX outliners, and cut dependency closures by 25–27%; upgrade UniFFI binding generation to `0.33.0`. ([#619](https://github.com/Latias94/merman/pull/619), [#620](https://github.com/Latias94/merman/pull/620), [#631](https://github.com/Latias94/merman/pull/631))
- **Faster parsing, layout, emission, and export:** Optimize large-diagram parsing/preprocessing, Shoal compound/orthogonal/flat hotspots, zero-DTO Flowchart layout preparation, non-Flowchart families (`Gantt`, `EventModeling`, `Sequence`, `Sankey`, `Agentflow`), `SceneSvgWriter`, and `MDLB` encoding, delivering 10.5%–15.1% faster end-to-end rendering with byte-identical SVG output (Windows x64 i9-13900KF release benchmarks). ([#618](https://github.com/Latias94/merman/pull/618), [#624](https://github.com/Latias94/merman/pull/624), [#629](https://github.com/Latias94/merman/pull/629), [#635](https://github.com/Latias94/merman/pull/635), [#637](https://github.com/Latias94/merman/pull/637))

### Fixed

- **Shoal curves, State pseudostates, and safety boundaries:** Fix Flowchart orthogonal/elbow/basis routing (supporting all 12 Mermaid curve styles in Shoal and `step*` curves in Compact SVG), State pseudostate rendering, unified Compact `themeCSS` work metering, Windows NTFS junction traversal checks, WASM editor integer range validation, and lock-poison error propagation. Fixes [#604](https://github.com/Latias94/merman/issues/604). ([#628](https://github.com/Latias94/merman/pull/628))
- **XML 1.0 character-reference and PI-target alignment:** Reject surrogate/out-of-range numeric character references (such as `&#xD800;`) and reserved `xml` processing instruction targets in prepared XML fragments to match `roxmltree 0.21.3`. ([#636](https://github.com/Latias94/merman/pull/636))

## [0.13.1] - 2026-12-19

Merman 0.13.1 improves mixed-family layout ergonomics, adds `fonttide 0.4.0` lazy face location and outline-free SFNT materialization, removes `rustybuzz` and non-math `ttf-parser` workspace-wide, and adds CLI layout explainability and Playground compatibility controls. All 0.13.0 wire, schema, and ABI contracts carry forward unchanged.

### Added

- **Rust mixed-family ergonomics:** Add `RendererBuilder::with_site_layout`, `RendererBuilder::prefer_shoal_layout`, `RendererBuilder::with_auto_output_profile`, `RendererBuilder::parity_v12_defaults`, `SvgProfilePreference`, `SvgRequest::from_environment`, `SvgRequest::profile_preference`, and `SvgRequest::prefers_shoal_layout` alongside clearer mixed-family upgrade guidance. [Upgrade checklist](docs/release/V012X_TO_V0130_UPGRADE_GUIDE.md)
- **CLI layout options:** `render`, `batch`, and `mmdc` accept `--prefer-shoal` and `--no-prefer-shoal` and give hints for unsupported layouts, missing capabilities, and incompatible Compact profiles. These commands and `layout` also support `--explain-layout` to report per-diagram layout decisions on `stderr` while preserving `stdout`.
- **Cross-SDK mixed-family helpers and structured layout diagnostics:** Add `layout.prefer_shoal` request shorthand in `@mermanjs/node`, `prefer_shoal` / `compatibility` keyword arguments in Python `svg_options_json()`, additive `MermanSvgOptions.mixedFamily` / `configured` helpers in Swift, Kotlin, and Dart (preserving Kotlin primary constructor binary ABI), narrower prepared-output TypeScript types, and structured `merman.render.unsupported_layout_backend` / `merman.render.unsupported_layout_construct` binding diagnostics while keeping Options JSON v4.
- **Playground v0.13 compatibility & Compare controls:** Add `Mermaid 13` / `Mermaid 12` compatibility and `Auto` / `On` / `Off` Shoal preference controls in Playground (persisted in workspace snapshots and share URLs), plus one-click Compare presets clarifying Mermaid 13 + Shoal defaults vs. the pinned Mermaid JS `12.4.1` reference.

### Changed

- **Eliminate `ttf-parser`, `rustybuzz`, and legacy `svgtypes 0.11` duplicates:** Upgrade `fonttide` to `0.4.0` (internal `read-fonts` OpenType parsing with parser-agnostic `covers_bytes` / `classify_bytes`, plus lazy `LocatedFace` discovery and table-filtered outline-free SFNT materialization), migrate `merman-krilla` (`0.8.5`) to zero-copy `harfrust`, drop unused `simple-text` from `merman-krilla-svg` (`0.8.2`), bump `roughr-merman` to `0.13.0` (`default = []`, removing `legacy-compat` / `svgtypes 0.11` / `kurbo 0.9.5`), and remove `rustybuzz` (`RUSTSEC-2026-0206`) workspace-wide while narrowing `ttf-parser` (`RUSTSEC-2026-0192`) strictly to optional `math` (`ratex-svg`).
- **YAML and schema parser upgrades:** Upgrade `granit-parser` to `3.1.1`, `serde-saphyr` to `3.1.0`, `jsonschema` to `0.66.1`, and `ab_glyph` / `owned_ttf_parser` to `0.2.33` / `0.25.3`.
- **Node hot-path and prepared-source optimization:** Route nested `{ options: { svg, layout } }` requests through the typed N-API fast path without redundant JSON re-parsing, extend lightweight request overlays to `prefer_shoal` and safe solid backgrounds, and reuse bound renderers across repeated prepared-source outputs.
- **Warning-free minimal feature subsets:** Tighten `#[cfg(...)]` gating across `merman-render` so minimal diagram, layout, and SVG feature subsets compile without compiler warnings.

### Fixed

- **Flowchart Compact SVG edge-label legibility:** Stop halving `edgeLabelBackground` alpha in Flowchart Compact SVG so light themes keep their full `0.8` backplate and dark themes stay opaque without edge strokes cutting through label text, while preserving `DirectPaint` eligibility.
- **Mermaid 12 cross-target and DrawList consistency:** Keep implicit `prefer_shoal_layout` consistent across `SvgRequest`, `SvgPlan`, `LayoutJson`, `LayoutSnapshot`, `EdgeGeometryJson`, and `render_svg` under `CompatibilityPolicy::Mermaid12` (honoring explicit `prefer_shoal = true` while keeping `auto` on Parity), honor explicit `with_presentation_engine` compatibility policies, and allow Mermaid 12 native `DrawList` rendering without `parity-svg`.
- **Mermaid 13 explicit layout checks and Web Slim routing:** Reject explicit `tidy-tree` / `tree` on non-Mindmap families under Mermaid 13, escalate `sequence` with explicit `layout.backend = "shoal"` from `@mermanjs/web/slim` to the full renderer, and surface sanitized layout/capability diagnostics for `merman-rustdoc` `include!` diagrams without leaking file paths or source text.

## [0.13.0] - 2026-12-18

Merman 0.13.0 adopts Mermaid 13.0.0 input semantics and keeps Mermaid 12.4.1 as the SVG Parity reference. Wire, schema and ABI versions carry forward from 0.12.x.

[Choose a setup](docs/integrations/CHOOSING_MODES.md) · [Upgrade checklist](docs/release/V012X_TO_V0130_UPGRADE_GUIDE.md) · [ADR-0107](docs/adr/0107-mermaid-13-alignment-and-shoal-default.md)

### Changed

- ASCII and Unicode support [35 terminal families](docs/rendering/ASCII_SUPPORT_MATRIX.md) (34 diagrammatic and `Info` as structured text) without trailing record dumps. Narrow viewports can request readable fallback text on demand in `Plain` mode only.
- **Rust and CLI default to Auto.** `Renderer::new()`, `SvgRequest::default()` and `merman-cli render` produce `NativeCompact` for bare diagrams in all 35 families.
- **Smaller Rust defaults.** `merman` enables `all-diagrams`, `svg`, `layout-shoal` and `native-compact`. Its 125 normal packages on Windows x64 omit EPL-2.0 ELK, `roughr-merman` and the Parity emitter.
- Auto uses SVG text and solid Sankey links for inherited settings. Explicit HTML labels, trusted `themeCSS` and `sankey.linkColor: gradient` require `parity-svg` or return `MissingCapability`.
- Enable `rough-svg` for `handDrawn` and `sketch` paths alongside `parity-svg` for SVG output. Adding either feature preserves Auto on plain diagrams.
- **Rustdoc** defaults to Compact and Shoal in 132 normal packages on Windows x64. `svg-inline-contract` keeps strict inline validation and isolates diagram IDs, while readable output and HTML labels require `parity-svg`.
- Shoal now handles 11 families by default, including C4. Mindmap defaults to `tidy-tree`, and explicit unavailable layouts raise typed errors under Mermaid 13.
- **CLI** default and distribution builds include Parity and Rough. Use `--layout` to select an engine, `--svg-profile parity` for v12 markup or `--compat mermaid12` for v12 replay.
- **Bindings** retain Parity when `svg.profile` is omitted on capable artifacts. Compact-only builds use Auto and reject explicit `"parity"`.
- **Typst WASM** now ships Shoal-only (`all-diagrams`, `analysis`, `layout-shoal`, `parity-svg`, `rough-svg`, `svg`), dropping legacy Dagre and Cytoscape to keep the Typst Universe package comfortably under its 15 MiB limit while retaining all 35 diagram families and all 21 Theme v2 presets.
- Set `compatibility` and `layout.prefer_shoal` in Options JSON v4 to control input and layout separately. Standard and math native/WASI SDKs include Shoal without ELK.
- Lean Flowchart with full Shoal and either Compact SVG or DrawList now resolves 41 normal packages on Windows x64, down from 107. Both Shoal variants build independently of SVG.
- `ascii-diagrams` now aliases `all-diagrams`. Add `ascii` for terminal rendering.

### Added

- **JSON and YAML** share one diagram family with collapsible trees, exact numeric text and terminal outlines. The language server and Tree-sitter recognize all four headers.
- **`c4-beta`** supports five views, nested boundaries, relationships, tags and styling. Legacy C4 headers match at word boundaries.
- Compact SVG, DrawList v1 and DirectPaint now cover all 35 families. DirectPaint exports admitted scenes without Parity, while `SealedSvg` fallback requires `parity-svg`.
- Select `layout: shoal` for obstacle-aware EventModeling routing or layered Mindmaps with width adaptation. Class diagrams gain sharper Compact borders and dividers.
- Calibrated Arimo metrics improve deterministic text sizing. Theme aliases `auto` and `classic` select `default`, and `classic-dark` selects `dark`.
- Frontmatter accepts leading comments, empty blocks and closing fences at EOF. Malformed directives drop individually, and root configuration accepts `curve`, `lineHops` and `markdownAlwaysOn`.
- Flowcharts assign stable anonymous subgraph IDs, accept escaped commas and font lists, and warn about ignored position pins. [Syntax changes](docs/migrations/mermaid-13-0.md)

### Removed

- `merman` and `merman-rustdoc` drop `complete-svg` and `complete-svg-elk`. For v12 replay, enable `parity-svg` and `layout-mermaid-legacy` on `merman` and call `Renderer::parity_v12()`.
- `platform-font-query` replaces `experimental-system-font-query` on `merman` and `merman-export`. CLI builds replace the old query alias and `windows-platform-font-default` with `platform-system-font-query` and `platform-system-font-default` respectively.

### Security

- `stricter` allows only relative links. Deprecated `antiscript` and `sandbox` normalize to `strict`.
- Mermaid 13, `stricter` and constrained workloads reject YAML anchors and aliases. Inline metadata shares a bounded YAML budget.
- Interactive Mermaid 13 raises `maxEdges` to 5,000. Constrained workloads and Mermaid 12 retain 500.

### Performance and layout quality

Windows x64 release measurements on an Intel Core i9-13900KF. [Renderer benchmarks](docs/performance/2026-12-17-mermaid-v13-ga-and-shoal-default.md)

- Shoal fits up to four competing labels together per gap, reducing extra ranks. Crossings fell 11.1% on the plateau fixture and caption drift fell 99.99% on the curved compound fixture.
- Shoal Parity ran 1.09–1.30× faster than ELK Parity across six graph workloads. Compact reduced SVG bytes by 57.2–96.4% against Parity.
- Node N-API initialized Parity in 12.4–13.6 ms on `plan-v13`.
- On `compare-flowchart-500`, Node N-API peak RSS was 73.1 MiB for a Compact string and 78.3 MiB for a Compact Buffer, compared with 89.7 MiB for Parity.

## [0.12.5] - 2026-12-16

This parity and native-font release keeps all `0.12.0`–`0.12.4` wire, schema, and ABI contracts intact (Mermaid `12.4.1`, Options JSON `4`, Theme v2 `2`, CLI `9`, Web `12`, Node `3`, Native C / Flutter `4`, UniFFI `8`, Android JNI `2`, and ASCII `4`). It tightens Mermaid `12.4.1` and `@mermaid-js/parser@2.0.1` syntax, directive, and sanitizer validation across **22 diagram families** (closing every genuine false-accept reported in downstream `mermaid-lint` parity suites) and upgrades `merman-export` to **`fonttide 0.3.3`** (incorporating `0.3.1` cross-platform discovery cache speedups, `0.3.2` opt-in `ResidentBytes` auto-LRU eviction plus OS/DPI-aware CJK presets, and `0.3.3` single-threaded WASI reactor compatibility).

- **Mermaid `12.4.1` & `@mermaid-js/parser@2.0.1` parser, directive, and sanitizer parity across 22 families:** Tightened lexer, parser, frontmatter, directive, markup-sanitizer, and editor-rename rules against upstream Mermaid `12.4.1` and `@mermaid-js/parser@2.0.1` across Flowchart/Swimlane, ER, gitGraph, State, Sequence, Agentflow, C4, Class, Mindmap, Requirement, Block, Gantt, Ishikawa, Kanban, QuadrantChart, Timeline, XYChart, Radar, Railroad (ABNF), Treemap, TreeView, and Wardley (plus YAML frontmatter `displayMode`, preprocessor `init`+`wrap` directives, and editor rename guards for Radar, Wardley, Block, and Requirement). Against the 138-case downstream `mermaid-lint` parity corpus, Merman now rejects all 63 genuine false-accept regressions (14/15 cases from `mermaid-lint #229` and 83/89 invalid fixtures) while accepting 34/34 valid fixtures with zero false rejects and preserving documented extensions such as compact Flowchart semicolon boundaries (`end; direction TB`), rich CSS functions in Flowchart/Requirement styles, and Gantt `topAxis` ([Family alignment notes](docs/alignment/FAMILY_NOTES.md)).
- **`fonttide 0.3.1`–`0.3.3` native font discovery speedups, auto-LRU eviction, OS/DPI CJK presets, and WASI compatibility:** Upgrades `merman-export` from `fonttide 0.3.0` to [`fonttide 0.3.3`](crates/fonttide/README.md). Brings in `0.3.1` discovery cache refactoring across Windows DirectWrite (`IDWriteFontSet` in-memory matching cutting missing CJK/macOS family lookups on Windows 11 Intel i9-13900KF from `~2.6 s` to `~2 us` with zero `CreateFontFace` calls), Apple Core Text (retained `CoreTextGeneration` snapshots and single-table alias scanning), Linux Fontconfig (bounded `NamedMissCache` and cancellable O(1) `BaseFaceIndex`), Android (atomic snapshot handoff, BCP 47 script ranking, and 64 KiB direct I/O), tight-budget `refresh_path` hardening, and cooperatively cancellable `OperationLock` (with `0.3.3` removing `Condvar::wait_timeout` on single-threaded `wasm` so WASI reactors keep zero `poll_oneoff` imports). Adds `0.3.2` opt-in automatic LRU eviction for `ResidentBytes` (`ResidentEvictionPolicy::EvictLru`, `FontRegistry::with_resident_eviction_policy` / `set_resident_eviction_policy`; `merman-export` keeps fail-closed `Reject` defaults) and the portable zero-dependency OS/DPI-aware CJK fallback `preset` module (`TargetPlatform`, `DisplayDensity`, `CjkScript`, `CjkFallbackPreset`, `FontQuery::with_cjk_fallback`, `PlatformCatalog::with_display_density`), preferring ClearType-hinted native CJK families (`Microsoft YaHei`, `SimSun`, `Microsoft JhengHei`, `Meiryo`, `Malgun Gothic`) ahead of CFF Pan-CJK faces at standard Windows DPI (`<= 120 DPI` / `< 1.5x`) and unifying generic-family resolution across all four native backends.

## [0.12.4] - 2026-12-12

This feature and ergonomics release keeps all `0.12.0`–`0.12.3` wire, schema, and ABI contracts intact (Mermaid `12.4.1`, Options JSON `4`, Theme v2 `2`, CLI `9`, Web `12`, Node `3`, Native C / Flutter `4`, UniFFI `8`, Android JNI `2`, and ASCII `4`). It re-exports bounded Mermaid directive parsing through the root `merman` crate (`merman::directives`), adds an ergonomic single-line `LineTextMeasurer` callback for accurate CJK and custom-font box sizing, enriches syntax diagnostics with source-backed related opener spans and actionable recovery hints, and adopts **`fonttide 0.3.0`**.

- **Root `merman::directives` facade (`directive-config` feature):** Downstream Rust crates no longer need to pin internal `merman-core-preprocess` versions just to inspect or strip `%%{...}%%` Mermaid directives. Enabling `directive-config` (included automatically by `presentation`, `svg`, and default features with zero new dependencies) exposes bounded public `directive_blocks`, `decode_directive`, `parse_directives`, and `strip_directives` APIs while keeping internal preprocessing fields private.
- **Ergonomic single-line `LineTextMeasurer` callback for CJK and custom font shaping:** Embedders with real font shaping (HarfBuzz, Core Text, DirectWrite, or custom CJK layout engines) can now plug a single-line `LineTextMeasurer` or closure into `Renderer::builder().with_line_text_measurer(...)`, `Renderer::builder().with_line_width_measurer(...)`, or `SvgEnvironment::with_line_*` instead of implementing all 23 low-level `HostTextMeasurer` operations manually. The adapter preserves SVG/HTML whitespace and `<br>`/`</br>` break semantics, leaves DOM-specific baseline offset operations unhandled for Merman's calibrated fallback, and reports invalid non-finite or negative metrics as `HostFallbackReason::Invalid`.
- **Actionable parse diagnostics, related opener spans, and header typo suggestions:** `ParseDiagnostic` (boxed for compact error stack size) now carries `help()` hints and `related()` secondary locations pointing back to unclosed block openers (`subgraph`/`end`, sequence `loop`/`alt`/`opt`/`par`/`critical`/`break`/`rect`/`box`, `block`/`end`, and `{`/`}` composite blocks) or inline quotes/delimiters remapped accurately to original user source coordinates across YAML frontmatter, directives, and Markdown fences (`merman-analysis` and `TerminalDiagnosticDetails`). Unrecognized diagram headers now suggest the closest compiled diagram starter (`DetectTypeError::suggested_header` / `help`) filtered strictly by enabled semantic parsers.
- **`fonttide 0.3.0` native font discovery & CJK/UVS hardening:** Upgrades `merman-export` to [`fonttide 0.3.0`](crates/fonttide/README.md), unifying cross-platform `ExactVariation` (`cmap` format 14 UVS/IVS) two-pass fallback and public `variation_coverage` / `FontMatch.variation_match` queries; adding monotonic `FontRegistry::generation()` and pathless `refresh_platform()` preserving untouched warm font admissions; resolving language-aware generic families on Windows, Apple, and Android with aligned cascade bases and non-forced regionless `zh-Hant` on Fontconfig; adding built-in localized OpenType family aliasing (`Catalog::faces_by_family`, `PlatformFaceInfo.families`, and multi-member Core Text / DirectWrite alias indexes); populating Apple TTC `PlatformFaceInfo.face_index`; and adding streaming lazy-hashing `SystemScanner::with_lazy_hashing(bool)`.

## [0.12.3] - 2026-12-09

This maintenance and security patch release keeps all `0.12.0`–`0.12.2` wire, schema, and ABI contracts intact (Options JSON `4`, Theme v2 `2`, CLI `9`, Web `12`, Node `3`, Native C / Flutter `4`, UniFFI `8`, Android JNI `2`, and ASCII `4`). It upgrades **`serde_json` to `1.0.157`** (`RUSTSEC-2026-0649` / `RUSTSEC-2026-0650`), adopts **`fonttide 0.2.1`** to fix iOS and Android `platform-query` builds, and refreshes low-risk Cargo dependencies.

- **Security hardening (`serde_json 1.0.157`):** Raises the minimum `serde_json` requirement across workspace crates and lockfiles to `1.0.157`, bringing in upstream `RawValue` map deserialization validation ([RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649.html)) and `Value` recursion-limit enforcement ([RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650.html)) for diagram options, theme JSON, and binding inputs without advisory suppression. [#582](https://github.com/Latias94/merman/pull/582)
- **`fonttide 0.2.1` iOS and Android build fixes:** Upgrades `merman-export` to [`fonttide 0.2.1`](crates/fonttide/README.md), importing `objc2_core_foundation::CFNumber` across all Apple targets (fixing `merman --features experimental-system-font-query` on `aarch64-apple-ios` and `aarch64-apple-ios-sim`), fixing Android `fvar` variation-table lifetime parsing (`aarch64-linux-android`) and non-Apple platform warnings, and upgrading `libloading` to `0.9.1` to remove lockfile duplication. [#583](https://github.com/Latias94/merman/issues/583), [#584](https://github.com/Latias94/merman/issues/584), [#585](https://github.com/Latias94/merman/pull/585), [#586](https://github.com/Latias94/merman/pull/586)
- **Low-risk Cargo dependency refreshes:** Aligns `imagesize` to `0.15.0` across the workspace and `merman-usvg`, refreshes compatible runtime dependencies (`serde 1.0.230`, `unicode-segmentation 1.14.0`, `simd_cesu8 1.2.1`, `brotli`, `getrandom`, `memchr`, `rustc-hash`), and removes redundant duplicate lockfile crates (`libloading 0.8.9`, `roxmltree 0.20.0`). [#582](https://github.com/Latias94/merman/pull/582), [#585](https://github.com/Latias94/merman/pull/585)

## [0.12.2] - 2026-12-07

This maintenance and native-rendering expansion release keeps all `0.12.0`/`0.12.1` wire, schema, and ABI contracts intact (Options JSON `4`, Theme v2 `2`, CLI `9`, Web `12`, Node `3`, Native C / Flutter `4`, UniFFI `8`, Android JNI `2`, and ASCII `4`). It expands **`DrawList v1`**, **`NativeCompact` SVG**, **`Auto`**, and **`DirectPaint`** export from 9 to **20 diagram families**, adopts **`fonttide 0.2.0`** with `NativeFontLimits::max_single_source_bytes`, and ships hardened updates to **`merman-usvg 0.50.4`**, **`merman-resvg 0.50.1`**, **`roughr-merman 0.12.8`**, and **`merman-krilla 0.8.3`**.

- **20-family `DrawList v1`, `NativeCompact`, `Auto`, and `DirectPaint`:** Adds native `PaintScene` projection for **Pie**, **Radar**, **Railroad**, **TreeView**, **Treemap**, **Gantt**, **Timeline**, **GitGraph**, **Agentflow**, **Journey**, and **C4** alongside the existing 9 families (`schemaVersion: 1` unchanged), preserves certified SVG origin metadata on `Auto`/inline pipelines, and deduplicates `XYChart` compact clips.
- **`fonttide 0.2.0` & bounded single-file font limits:** Upgrades `merman-export` to [`fonttide 0.2.0`](crates/fonttide/README.md) (exact PostScript lookup across all platform backends, Apple `target_vendor = "apple"` and Android API 29+ `ASystemFontIterator` queries, `VariationAxis` design-space ranges, runtime LRU cache controls, per-path refresh, and pure-Rust SFNT packing without `write-fonts`) and exposes `NativeFontLimits::max_single_source_bytes` (default `256 MiB`) to skip oversized font files before reading them during bounded discovery.
- **Hardened renderer, hand-drawn, and packaging forks:** Backports upstream `resvg` parser, CSS, text-layout, and viewport-clipping fixes (`merman-usvg 0.50.4` / `merman-resvg 0.50.1`), aligns RoughJS `4.6.6` scanline/pattern fillers, near-360° arcs, solid paths, and geometry bounds (`roughr-merman 0.12.8`), and exposes an explicit `png` feature on `merman-krilla 0.8.3` for `cargo auditable` and downstream packagers.

### 20-family `DrawList v1`, `NativeCompact`, `Auto`, and `DirectPaint`

**Why this changed.** In `0.12.1`, `DrawList v1`, `NativeCompact` SVG, `Auto` mode, and `DirectPaint` export covered 9 families, causing charts, schedules, git graphs, user journeys, agent flows, and architecture diagrams to fall back to Mermaid v12 Parity SVG or `SealedSvg` export.

**What changed.**
- **11 additional native families (9 -> 20):** Extended the shared `PaintScene` pipeline to **Pie**, **Radar**, **Railroad**, and **TreeView**; **Treemap**, **Gantt**, **Timeline**, and **GitGraph**; and **Agentflow**, **Journey**, and **C4** — unlocking direct `DrawList v1` replay (`schemaVersion: 1`), `NativeCompact` SVG, `Auto` mode (`Renderer::fast()`, `--svg-profile auto`), and `DirectPaint` PNG/JPEG/PDF/Outlined-SVG export across 20 of Merman's 34 diagram families with fail-closed admission for unsupported looks, HTML labels, or authored CSS. [DrawList v1 guide](docs/rendering/DRAW_LIST.md), [Scenario tiers](docs/integrations/SCENARIO_TIERS.md), [#568](https://github.com/Latias94/merman/pull/568), [#569](https://github.com/Latias94/merman/pull/569), [#572](https://github.com/Latias94/merman/pull/572), [#574](https://github.com/Latias94/merman/pull/574)
- **Pipeline origin metadata & `XYChart` compact clips:** Preserved certified SVG origin metadata through `Auto` and inline SVG pipelines and deduplicated redundant clip definitions emitted by `XYChart` compact scenes. [#570](https://github.com/Latias94/merman/pull/570)

### `fonttide 0.2.0` and bounded single-file font limits

- **`NativeFontLimits::max_single_source_bytes` in `merman-export`:** Added `max_single_source_bytes` (default `256 MiB`) to `NativeFontLimits` so bounded system discovery (`--font-system bounded`, `--font-dir`) skips oversized single font files before reserving or reading scan bytes, reducing memory spikes and cold-start scan work on large system font libraries. Rust callers using `..NativeFontLimits::default()` continue to compile without change; complete `NativeFontLimits` struct literals must specify `max_single_source_bytes`. [Resource policy](docs/integrations/RESOURCE_POLICY.md), [#575](https://github.com/Latias94/merman/pull/575)
- **Standalone [`fonttide 0.2.0`](crates/fonttide/README.md):** `merman-export 0.12.2` delegates to independently published `fonttide 0.2.0`, adding exact PostScript name lookup across Core Text, DirectWrite, Fontconfig, and Android; widening Apple Core Text support to `target_vendor = "apple"` (macOS, iOS, iPadOS, tvOS, watchOS, visionOS) and adding an Android API 29+ `libandroid.so` `ASystemFontIterator` provider; exposing `VariationAxis` design-space ranges (`min_value`, `default_value`, `max_value`) and custom-axis query ranking; adding runtime LRU cache limit adjustment and memory-pressure eviction (`set_resident_byte_limit`, `set_cache_limits`, `trim_caches`, `clear_caches`) plus per-path invalidation/refresh (`refresh_path`, `invalidate_path`); fixing a cluster fallback OpenType feature tag (`calt` instead of `cala`); and replacing the Apple `write-fonts` dependency with a pure-Rust SFNT table packer to eliminate duplicate `read-fonts`/`font-types` versions. [#571](https://github.com/Latias94/merman/pull/571), [#575](https://github.com/Latias94/merman/pull/575)

### Renderer, hand-drawn, and packaging fixes

- **`merman-usvg 0.50.4` & `merman-resvg 0.50.1`:** Backported upstream `resvg` hardening across SVG/CSS parsing, resource limits, SVG writing, `textPath`/bidi/vertical-`dx`/color-glyph layout, font budgets, non-filtered layer viewport clipping, and translated layer bounding boxes. [#576](https://github.com/Latias94/merman/pull/576)
- **`roughr-merman 0.12.8`:** Aligned slanted scanline hachures, pattern fillers (`CrossHatch`, `Dots`, `Dashed`, `ZigZagLine`), single-subpath `Solid` paths, near-360° SVG arc recovery, and JS-compatible decimal rounding with RoughJS `4.6.6`, while hardening ellipse bounds and path sampling against numeric overflow. [#577](https://github.com/Latias94/merman/pull/577)
- **`merman-krilla 0.8.3`:** Added an explicit `png = ["dep:png"]` feature so bare feature-name activation (used by `cargo auditable` and downstream packagers such as conda-forge) succeeds cleanly when building `merman-cli` with `png` enabled. [#573](https://github.com/Latias94/merman/pull/573)

## [0.12.1] - 2026-12-06

This minor-overhead maintenance and ergonomics release builds on `0.12.0` with **zero breaking contract changes** across Options JSON (`4`), Theme v2 (`2`), CLI (`9`), and all native/WASM/SDK transports. It ships a **dual-lane fast path** (Auto mode, expanded Compact SVG, direct `PaintScene -> usvg::Tree` export, and Node N-API buffer/prepared/batch APIs), **ultra-lean Cargo closures** (`34` runtime crates, zero heavy HTML/CSS/XML/ICU/ELK dependencies), **9-family `DrawList v1`**, progressive **`@mermanjs/web/slim`** loading, the standalone **`fonttide 0.1.0`** font-discovery crate, and a measured **[Scenario tiers](docs/integrations/SCENARIO_TIERS.md)** decision guide to help pick the right mode and feature set.

- **Auto fast mode, Compact SVG, & DirectPaint export:** Opt into `Renderer::fast()`, CLI `--svg-profile auto` / `--fast`, or `svg.profile: "auto"` across every SDK to take the fast Compact SVG and `DirectPaint` paths automatically whenever admitted and fall back seamlessly to Mermaid v12 Parity otherwise — while `Renderer::new()` and default `parity` keep byte-compatible defaults.
- **Dual-lane performance & Node.js / Web slim tiers:** Indexed Flowchart parsing, `O(V + E)` Shoal chain/star fast paths, safe `<g>` hoisting with lossless `H`/`V` compact paths, and typed Node N-API `renderSvgBufferSync()` / `prepare()` / `renderBatch*()` fast paths sweep `pele@1.13.0` and `mermaid@13.0.0-alpha.3` on 9/9 measured Node workloads on Apple M4 Pro while cutting Compact SVG bytes by `80.8%`–`96.1%` and accelerating default Parity 500-node Flowcharts by `21%`–`25%`.
- **Ultra-lean Cargo closures & 9-family `DrawList v1`:** New `lean-*` Cargo features trim flat Flowchart `DrawList` and Compact SVG builds to **34 runtime crates** (`0` audited heavy dependencies), `DrawList v1` expands from 5 to **9 native families** (adding Kanban, Packet, QuadrantChart, and XYChart), and `@mermanjs/web/slim` adds progressive Flowchart/Sequence WASM loading with automatic full-WASM upgrade.
- **Standalone `fonttide 0.1.0` & `merman-usvg 0.50.3`:** Extracted Merman's bounded, cancellable on-demand font discovery and SFNT snapshot engine into independently versioned [`fonttide 0.1.0`](crates/fonttide/README.md) (delegated by `merman-export 0.12.1`) and added `merman-usvg 0.50.3`'s direct `PaintScene` builder.

### Choosing a mode and scenario tier

With `0.12.1`, Merman offers three clear operating modes — **Lean** (smallest closure and bundle), **Auto** (fast Compact / DirectPaint with automatic Parity fallback), and **Strict Parity** (full Mermaid 12.4.1 DOM compatibility) — documented with copyable Cargo/CLI/browser recipes, dependency closures, license audits, artifact sizes, and latency receipts in **[Scenario tiers](docs/integrations/SCENARIO_TIERS.md)** and **[Choosing modes and best practices](docs/integrations/CHOOSING_MODES.md)**.

**How to choose (4 quick checks):**

1. **Need strict Mermaid v12 DOM parity** (custom CSS selectors like `.node`, `data-points`, `themeCSS`, `<foreignObject>` HTML labels, or legacy Dagre/ELK/Cytoscape layouts)? Keep default **Parity** (`Renderer::new()`, `svg.profile: "parity"`, tiers **`T6`** / **`T5c`**).
2. **Rendering arbitrary user-authored Markdown** (all 34 diagram families, nested subgraphs, occasional HTML labels, `click` directives, or `handDrawn` look) for SVG, documents, or web apps without DOM coupling? Pick **Auto** (`Renderer::fast()`, `--svg-profile auto`, `svg.profile: "auto"`, tiers **`T3b`** / **`T4`** / **`@mermanjs/web/slim` + `T5c`**): it takes Compact SVG or `DirectPaint` whenever possible and falls back to Parity automatically.
3. **Drawing onto a native GPU or vector canvas** (GPUI, egui, iced, Winc) with no SVG DOM? Skip SVG Parity and use **`DrawList v1`** (**`T2a`** for lean flat Flowchart at `34` runtime crates / `4.5 MiB` stripped; **`T2b`** for all 9 native families; **`T2c`** for all 34 parsers + 9 native DrawList families).
4. **Need the smallest dependency closure, no EPL-2.0 ELK, or minimal browser WASM?** Pick a **Lean** tier (**`T2a`** / **`T3a`** at `34` runtime crates with `0` audited heavy dependencies; **`T5a`** Flowchart + **`T5b`** Sequence slim WASM with lazy **`T5c`** upgrade via `@mermanjs/web/slim`) or a Shoal-only tier (**`T2b`** / **`T3b`** / **`T4`**, no EPL-2.0 ELK). For terminals/TUIs or linting/LSP, start with **`T1a` / `T1b`** (ASCII/Unicode) or **`T0`** (analysis).

> **When unsure:** use **Auto** (`Renderer::fast()`, `--svg-profile auto`, or `svg.profile: "auto"`) for SVG, documents, and web apps; **`DrawList v1`** for native vector canvases; and default **Parity** only when replacing Mermaid v12 SVG output in place. See the full [Output × Input decision matrix](docs/integrations/SCENARIO_TIERS.md#decision-matrix-output--input) and [feature support table](docs/integrations/SCENARIO_TIERS.md#feature-support-by-mode). [#558](https://github.com/Latias94/merman/pull/558), [#561](https://github.com/Latias94/merman/pull/561)

### Dual-lane Auto mode, Compact SVG, and DirectPaint export

**Why this changed.** In `0.12.0`, using `NativeCompact` required manually matching diagram features and handling fallback on every call, while PNG, JPEG, PDF, and outlined-SVG exports always serialized a full `ResvgSafe` XML document and reparsed its XML/CSS before rendering.

**What changed.**
- **Zero-incantation Auto mode:** Added `Renderer::fast()`, `Renderer::builder().fast_defaults()`, `Renderer::render_compact_svg()`, CLI `--svg-profile auto|compact|parity` and `--fast`, and Options JSON v4 `svg.profile: "auto"` + `layout.backend` (reporting actual `metadata.svg_profile`). Auto prefers Shoal and Compact SVG on admitted classic diagrams and automatically falls back to Parity for unsupported families, rich HTML labels, `themeCSS`, `click` directives, or `handDrawn` look. Explicit diagram frontmatter, directives, or styling always take precedence. [#558](https://github.com/Latias94/merman/pull/558), [#561](https://github.com/Latias94/merman/pull/561)
- **Direct `PaintScene -> usvg::Tree` export (`DirectPaint`):** PNG, JPEG, PDF, and outlined-SVG exports can now construct `usvg::Tree` directly from `PaintScene` (via `merman-usvg 0.50.3`'s `merman_builder`), bypassing XML serialization and CSS selector matching when admitted and falling back to `SealedSvg` otherwise (`export_report().tree_source` reports the path taken). Enable on the CLI with `merman-cli render --fast`. [#558](https://github.com/Latias94/merman/pull/558), [#561](https://github.com/Latias94/merman/pull/561)
- **Expanded Compact SVG admission & Playground switcher:** Compact Flowchart now admits plain `<br/>`, `style`, `classDef`, `:::`, `linkStyle`, and `accTitle` / `accDescr`, applies safe `<g>` majority-attribute hoisting and lossless `H`/`V` path shorthand, and can be toggled live in the hosted Playground via the **Parity / Compact (Auto)** switcher with an atomic SVG byte/mode telemetry pill. Fixed Parity SVG fixed geometry for `packet` and `quadrantChart` under native fonts. [#558](https://github.com/Latias94/merman/pull/558), [#561](https://github.com/Latias94/merman/pull/561)

### Ultra-lean Cargo closures, 9-family `DrawList v1`, and SDK ergonomics

- **Ultra-lean Cargo closures (`34` runtime crates):** Split Shoal into flat (`layout-shoal-flat`) and full compound (`layout-shoal`) features and added `lean-flowchart`, `lean-sequence`, `lean-draw-list`, and `lean-compact-svg`. Flat Flowchart `DrawList` (`T2a`) and Compact SVG (`T3a`) resolve `34` runtime crates with zero `html5ever`, `cssparser`, `icu_normalizer`, `quick-xml`, `pulldown-cmark`, or EPL-2.0 ELK dependencies. [#558](https://github.com/Latias94/merman/pull/558), [#561](https://github.com/Latias94/merman/pull/561)
- **`DrawList v1` expanded to 9 native families:** Added native `DrawList v1` emission for **Kanban**, **Packet**, **QuadrantChart**, and **XYChart** alongside Flowchart, Sequence, Class, State, and ER (still `schemaVersion: 1`, failing closed on unsupported families/constructs). [#561](https://github.com/Latias94/merman/pull/561)
- **Progressive browser loading (`@mermanjs/web/slim`):** Added `@mermanjs/web/slim` (`createSlimEngine`) to classify incoming Mermaid source, serve flat Flowchart and Sequence diagrams from compact slim WASM builds with zero-YAML defaults, and lazily upgrade to full `@mermanjs/web` (with persistent `RenderSession` reuse) whenever richer syntax or Parity is needed. [#558](https://github.com/Latias94/merman/pull/558), [#561](https://github.com/Latias94/merman/pull/561)
- **Node.js N-API fast paths & cross-SDK profile helpers:** `@mermanjs/node` adds typed `svg.profile` / `layout.backend` options, zero-decode `renderSvgBufferSync()`, parse-once `prepare()` (`MermanPreparedSource`), `warmup()`, and bounded `renderBatch()` / `renderBatchSync()`. Python adds `svg_options_json()`, Flutter/Android/Apple add `MermanSvgOptions` / `MermanSvgProfile` / `MermanLayoutBackend`, and Typst accepts `svg-profile`. [#558](https://github.com/Latias94/merman/pull/558), [#561](https://github.com/Latias94/merman/pull/561)

### Benchmarks and performance

Same-host Apple M4 Pro (`arm64`, macOS `27.2.1`, Rust `1.100.0`, Node `v26.11.0`; 6 rotating workers × 12 calls for Node, 12 rotating fresh-process rounds for native Rust, 9 timed rounds for direct export; [full 2026-12-05 report](docs/performance/2026-12-05-dual-lane-and-node-comparison.md)):

- **Node.js Compact one-shot sweep (9/9 vs. `pele@1.13.0` and `mermaid@13.0.0-alpha.3`):** Merman Compact runs **`1.20x`–`4.11x` faster than Pele** (`small-svg` `0.036 ms` vs. `0.148 ms`, `flowchart-nested-layout` `0.246 ms` vs. `0.987 ms`, `chain-500` `1.329 ms` vs. `1.807 ms`, `fan-in-500` `1.470 ms` vs. `2.422 ms`, `fan-out-500` `1.572 ms` vs. `2.036 ms`) and **`1.35x`–`6.58x` faster than Mermaid v13** (`render` & `renderSync`), with **`10.18 ms`** cold start (`1.62x` faster than Pele, `3.16x` faster than Mermaid v13) and **`70.0 MiB`** peak RSS (`-57%` vs. Pele, `-54%` vs. Mermaid v13). Reusing a parsed model with `prepare()` pushes `chain-500` to **`0.975 ms`**.
- **Default Parity also accelerated (`-21%` to `-25%` on 500-node Flowcharts):** Indexed parsing (`IndexedFlowchart` + plain-label fast path), contiguous `RouteArena`, and `O(V + E)` flat Shoal chain/star fast paths cut default Parity `chain-500` (`2.731 -> 2.143 ms`), `fan-in-500` (`3.655 -> 2.761 ms`), and `fan-out-500` (`3.671 -> 2.901 ms`) with zero breaking DOM changes.
- **Compact SVG payload & heap allocations:** Safe `<g>` hoisting and `H`/`V` paths shrink Compact SVG by **`80.8%`–`96.1%`** vs. Parity (`small-svg` `30,069 B -> 1,176 B`, `chain-500` `712,128 B -> 104,208 B` — smaller than Pele on 8/8 Flowcharts and smaller than Mermaid v13 on 9/9 workloads), lowering per-render heap allocations by **`15%`–`68%`** with zero retained leaks (`live_delta_bytes == 0`).
- **Direct `PaintScene` export (`DirectPaint` vs. `SealedSvg`):** Vector-dominated exports run **`1.78x`–`2.92x` faster** (`scc-100` PDF `14.717 -> 5.249 ms`, Outlined SVG `14.773 -> 5.060 ms`; `fan-out-500` PDF `45.328 -> 17.286 ms`), and 500-node PNG/JPEG exports save **`~29–30 ms` (`1.50x` faster)**.

### Standalone `fonttide 0.1.0` crate and export prerequisites

- **Extracted standalone [`fonttide 0.1.0`](crates/fonttide/README.md):** Moved Merman's bounded, cancellable on-demand font discovery, SFNT snapshot extraction, and cross-platform query providers (Core Text on macOS, DirectWrite on Windows, dynamically loaded Fontconfig on Linux/FreeBSD) into an independently published crate whose core carries zero workspace, renderer, or proc-macro dependencies. `merman-export 0.12.1` delegates bounded and platform discovery to `fonttide 0.1.0` while preserving Merman's resource limits and explicit-vs-system face provenance (including system aliases sharing identical bytes with explicit files). [#562](https://github.com/Latias94/merman/pull/562)
- **Compatible renderer fork update (`merman-usvg 0.50.3`):** Adds the additive `merman_builder` module backing `DirectPaint` export while retaining full compatibility with `merman-resvg 0.50.0` and `merman-krilla-svg 0.8.1`. [#558](https://github.com/Latias94/merman/pull/558)
- **Nix packaging fix:** Scoped Nix build-output directory exclusions (`build`, `coverage`, `dist`, `pkg`) to workspace-member roots so crate source modules such as `crates/fonttide/src/coverage/` are always preserved in the filtered CLI source closure. [#562](https://github.com/Latias94/merman/pull/562)

## [0.12.0] - 2026-12-04

This is a major release cycle spanning Mermaid `12.4.1`, a redesigned **Theme v2**, on-demand desktop CLI fonts on macOS and Linux alongside Windows, the experimental **Shoal** layout engine, new **outlined SVG** and **DrawList v1** export formats, deep solver and renderer rewrites, and workspace-wide security and resource hardening.

- **Theme v2 across all 34 diagram families and terminal output:** 21 built-in presets (31 Light/Dark appearances), minimal `extends` JSON customization with per-family data overrides, unified contrast grading, and automatic contrast fixes before rendering.
- **On-demand CLI fonts on all three desktop platforms:** macOS (Core Text) and Linux (Fontconfig) join Windows DirectWrite from `0.11.0`, opening only the fonts a diagram requests instead of scanning every installed font directory and fixing CJK/large-font-library budget failures.
- **Experimental Shoal layout & Mermaid 12.4.1:** Ships opt-in **Shoal** out of the box in `merman-cli`, `@mermanjs/web`, `@mermanjs/web-render`, `@mermanjs/node`, `@mermanjs/node-wasm`, Playground, and Typst (built for clean cycles, nested groups, and responsive `--fit-width` layouts; Rust library `merman` stays opt-in) alongside Mermaid 12.4's opt-in **Grid** and **Layered** backends and `12.4.1` containment-cycle recovery.
- **Faster engines and portable new output formats:** Reworked Dagre, ELK, Shoal, and export pipelines cut render time and heap allocations while keeping ordinary SVGs byte-compatible; new **outlined SVGs** (`--svg-outlines`) render anywhere without installed fonts, and **DrawList v1** JSON lets canvas and native UI hosts draw diagrams without parsing SVG.

### Theme v2: composable themes with built-in contrast checks

**Why we replaced Theme v1.** Theme v1 required verbose, low-level recipes to customize colors across diagram families, could not verify text legibility against actual painted surfaces (nested containers, Gantt bars, translucent charts, or canvas gradients), and kept SVG and color terminal palettes separate.

**What changed.** Theme v2 replaces schema-1 recipes with a compact schema-2 JSON document shared by all 34 SVG diagram families and color ASCII/Unicode output. Built-in presets (21 native presets, 31 Light/Dark appearances) are editable documents from the same registry: override a handful of semantic colors, shape settings, or per-family `overrides[].data` series with `extends`, let the compiler derive matching roles in OKLCH, and inspect unified contrast grades, polarity notices, or auto-fixed documents via `merman-cli theme check --strict-contrast` (checking all declared appearances) and `resolve-theme`. [#358](https://github.com/Latias94/merman/pull/358), [#365](https://github.com/Latias94/merman/pull/365), [#369](https://github.com/Latias94/merman/pull/369), [#410](https://github.com/Latias94/merman/pull/410), [#474](https://github.com/Latias94/merman/pull/474), [#480](https://github.com/Latias94/merman/pull/480)

```json
{
  "schema_version": 2,
  "extends": "studio",
  "seed": { "canvas": "#FFFBF5", "accent": "#C2410C" },
  "roles": { "surface.container": "#FDF1E2", "stroke.border": "#E5B48B" },
  "form": { "radius": 14, "stroke_width": 2.0 }
}
```

The same [order-service Flowchart](docs/rendering/theme-v2-showcase/order-flow.mmd) rendered with Mermaid default styling, built-in `studio` (`light` and `dark`), and the 7-line [`brand.theme.json`](docs/rendering/theme-v2-showcase/brand.theme.json) override above (passing `merman-cli theme check --strict-contrast` with zero warnings):

| Mermaid default (`--theme default`) | Built-in `studio` (`--theme studio`) |
| --- | --- |
| <img width="420" alt="Order Service Flowchart rendered with Mermaid default styling" src="docs/rendering/theme-v2-showcase/default.png"> | <img width="420" alt="Order Service Flowchart rendered with Theme v2 studio light preset" src="docs/rendering/theme-v2-showcase/studio-light.png"> |

| Paired dark (`--theme studio --appearance dark`) | 7-line `extends` override (`--theme brand.theme.json`) |
| --- | --- |
| <img width="420" alt="Order Service Flowchart rendered with Theme v2 studio dark preset" src="docs/rendering/theme-v2-showcase/studio-dark.png"> | <img width="420" alt="Order Service Flowchart rendered with 7-line Theme v2 extends override" src="docs/rendering/theme-v2-showcase/custom-brand.png"> |

Use `merman-cli theme list`, `theme export`, and `theme check` (extensionless theme files are now accepted directly), or browse all 21 presets and live contrast diagnostics in the Playground's **Theme library**. [Theme v2 guide](docs/rendering/custom-diagram-themes.md), [Theme v1 to v2 migration](docs/migrations/theme-v1-to-v2.md)

### On-demand native CLI fonts on macOS and Linux

**Why this changed.** In `0.11.0`, official Windows archives switched to DirectWrite on-demand font lookup, while macOS and Linux archives still defaulted to `bounded` discovery. On every CLI run, `bounded` scanned and hashed candidate font directories across the machine — cost grew with the number of installed fonts, and large system font libraries or multi-face CJK `.ttc` collections could exhaust the font-data budget.

**How it works now.** Official macOS and Linux archives — and default `cargo install merman-cli` builds — now default to **Core Text** and **Fontconfig** for native PNG, JPEG, and PDF exports, completing on-demand desktop font support alongside Windows. Instead of scanning the entire font directory, Merman asks the OS only for the font faces a diagram requests and extracts only the selected face rather than copying whole `.ttc` collections (repairing mixed Latin/CJK/rare-Han exports under the unchanged 64 MiB limit). On Linux, automatic selection falls back to `bounded` if `libfontconfig.so.1` is absent, while respecting an intentionally empty Fontconfig configuration, and native font error messages and hints are unified across providers. Pass `--font-system bounded` for the previous provider or `--font-file` to pin exact fonts for reproducible CI builds. Native text measurement and PNG/JPEG/PDF export — including `--font-measurement deterministic` painting and Rust exports without an explicit `NativeFontContext` when `experimental-system-font-query` is enabled — also share Merman's unified `usvg`/`resvg 0.50` pipeline, carrying platform-selected faces, variation axes, and Thai/Lao shaping decompositions end-to-end.

Observed host behavior against the previous `bounded` path (exact figures depend on each machine's installed font library):
- **macOS (Apple M4 Pro, full system font library):** see [CLI exports and font modes](#3-comparing-cli-exports-and-font-modes-with-mmdc) below for the full same-host `0.11.0` vs. `0.12.0` vs. `mmdc` PNG/SVG latency and peak RSS matrix across Latin and CJK diagrams ([full CLI/font report](docs/performance/2026-12-04-cli-exports-and-fonts.md)).
- **Linux (Ubuntu 22.04 ARM64, 11 installed font files, Fontconfig 2.13.1):** rendering a generic `sans-serif` PNG opened `2` unique font files instead of `9` (`10.6 ms` fresh CLI PNG), and unassigned-character fallback (`U+0378`) read `757 KB` instead of `32.05 MB` by skipping non-covering fallback font snapshots. [Platform font checkpoint](docs/performance/platform_font_query_2026-11-22.md#linux-file-access)

[CLI font guide](crates/merman-cli/README.md#explicit-fonts), [#347](https://github.com/Latias94/merman/pull/347), [#350](https://github.com/Latias94/merman/pull/350), [#351](https://github.com/Latias94/merman/pull/351), [#357](https://github.com/Latias94/merman/pull/357), [#364](https://github.com/Latias94/merman/pull/364), [#463](https://github.com/Latias94/merman/pull/463), [#470](https://github.com/Latias94/merman/pull/470), [#551](https://github.com/Latias94/merman/pull/551)

### Mermaid 12.4.1 alignment and opt-in Grid / Layered layouts

Merman advances its upstream compatibility baseline from Mermaid `12.3.0` to **Mermaid `12.4.1`**, accepting `agentflow` as a stable header alongside `agentflow-beta` and adding `12.4.1` containment-cycle recovery. Opt-in **Grid** and **Layered** layouts (`layout-grid` / `layout-layered` in Rust, CLI, and local Node/Web builds) are available across Flowchart, State, Class, ER, Requirement, and Usecase, with recoverable Layered fallback to Dagre when permitted. ELK layouts also adopt Mermaid 12.4's crowded arrowhead spreading and straight aligned Swimlane shafts. [Mermaid 12.4 migration](docs/migrations/mermaid-12-4.md), [#385](https://github.com/Latias94/merman/pull/385), [#386](https://github.com/Latias94/merman/pull/386), [#461](https://github.com/Latias94/merman/pull/461)

### Experimental Shoal layout engine

**Why we built Shoal.** Existing Mermaid graph engines force a tradeoff: Dagre is quick on simple graphs but tends to tangle on cycles, nested groups, and dense edge labels, while ELK is heavier, slower on cyclic graphs, and can hit default work limits on dense cyclic diagrams.

**What Shoal brings.** Opt-in **Shoal** (`layout-shoal`, CLI `--layout shoal`, or frontmatter `layout: shoal`) is a pure-Rust, zero-dependency deterministic layout engine designed around clear visual hierarchy ([ADR-0106](docs/adr/0106-shoal-aesthetic-core.md)): non-overlapping nodes and labels, clean outside return lanes for cycles, optically centered edge labels, balanced forks and joins, `--fit-width` responsive fitting to narrow viewports, and stable node positions across live edits. It supports 11 diagram families (Flowchart, Agentflow, Architecture, Block, C4, Class, State, ER, Requirement, Swimlane, and Usecase) and is checked by a dedicated visual audit suite. **Where to try it today:** Shoal is bundled out of the box in default and release `merman-cli` builds, `@mermanjs/web`, `@mermanjs/web-render`, `@mermanjs/node`, `@mermanjs/node-wasm`, the hosted Playground, and the workspace Typst plugin (still opt-in per diagram or site config via `layout: shoal` / `--layout shoal`). The Rust library crate `merman` and prebuilt Flutter, Python, Android, Apple, Native C, and WASI packages keep `layout-shoal` opt-in from source. Merman plans to make Shoal the default layout for supported diagrams alongside Mermaid v13. [Try Shoal](docs/FEATURES.md#try-the-experimental-shoal-layout), [Interactive Playground demo](https://frankorz.com/merman/#s2:eJxdkM1uwyAQhF8FORdHsqXaafPDoVWVHHqqqraXyvaBwGKjUIgMbhrFefcCSRw1lwV25mMWDhHVDCIcpWlaKqoVFzUuFUKS7HVnMTKNJrJUQeZS72hDWos-V97j9qqGuFiGFbVA2L4aozR9dBLQjTksw4K2xJin4wkJDWfpv8D0yFhSQ_Hhq-MlEAPVje9V94iL3-IdfgTsECdCdi2YYAt4CDTfeuMu8hVZMPZGJh0Ttnj29aQEYwAbsY2Lt24thWmqsReDeRB9x-WHc6Mli4sXV70zDCrd21bAUU0sOJ-UeMQ5v6OQGNu6EDyaL6ZZnidUS93i0WSRkyz7h3KhXPYZZoznwAY4h9l8ur7A2ez-YUIH-PJNPvva9EMnftLzxaWKjn-hEqTh), [Shoal aesthetic audit](docs/rendering/SHOAL_AESTHETIC_AUDIT.md), [#355](https://github.com/Latias94/merman/pull/355), [#356](https://github.com/Latias94/merman/pull/356), [#359](https://github.com/Latias94/merman/pull/359), [#379](https://github.com/Latias94/merman/pull/379), [#400](https://github.com/Latias94/merman/pull/400), [#458](https://github.com/Latias94/merman/pull/458), [#466](https://github.com/Latias94/merman/pull/466), [#491](https://github.com/Latias94/merman/pull/491), [#544](https://github.com/Latias94/merman/pull/544)

### Outlined vector SVGs, DrawList v1, and prepared-math safeguards

**Why we added these export paths.** Standard SVGs break or fall back to mismatched fonts inside `<img>` tags, wikis, and Confluence when viewers lack the source font; native UI and GPU/canvas hosts had to re-parse XML just to draw shapes; and custom SVG postprocessors could silently strip projected math formulas.

**What changed.**
- **Font-independent outlined SVGs & HTML label overflow:** `--svg-outlines` (across CLI `render`, `batch`, and `mmdc`), `svg.outlines: true` (in native artifacts compiled with `outlined-svg`), and `Renderer::render_outlined_svg` convert vector glyphs into `<path>` outlines and color emoji into embedded bitmap data URLs so diagrams render identically without installed fonts — trading text selectability for portability. Included in official `merman-cli` releases and native C SDK archives (`sdk-native-*`, using system/explicit or memory fonts at render time); prebuilt browser WASM, Node, Flutter, Python, Android, Apple, and WASI packages omit `outlined-svg` by default. ER, Class, State, and Usecase HTML labels also allow clean overflow across every layout backend to avoid clipped fallback glyphs. [#533](https://github.com/Latias94/merman/pull/533), [#521](https://github.com/Latias94/merman/issues/521)
- **Versioned `DrawList v1` scene export (5 families today, expanding progressively):** Export structured, owned draw lists (`schemaVersion: 1`, with optional marker expansion via `--draw-list-expand-markers` / `draw_list.expand_markers`) out of the box in official CLI releases, native C SDK archives (`sdk-native-*`, C ABI v4 op `20`), and all six platform SDKs (Web, Node, Flutter, Python, Android, Apple), plus opt-in Rust (`draw-list` feature: `render_draw_list` / `render_draw_list_json`) and a runnable zero-SVG HTML5 Canvas 2D consumer example (`platforms/web/examples/draw-list-canvas.mjs`); WASI SDK archives omit `draw-list`.
  - *Current coverage:* **Flowchart** (58 crisp shapes, including double-quoted string labels; classic look, `htmlLabels: false`, and supported curves on Dagre `linear`, Shoal `linear`/`basis`/`rounded`, and ELK `rounded` with `elk.lineHops: false`), **Sequence** (classic look, `theme: default`, frames, notes, and `autonumber`), **Class**, **State**, and **ER**, with native math vectors currently supported in Flowchart and Sequence.
  - *Boundaries and roadmap:* Unsupported diagram families, hand-drawn/Neo looks, HTML/Markdown labels, authored CSS, blurred elevations, and textured canvases fail closed with an explicit error rather than silently dropping visuals; support will expand incrementally to additional diagram families and richer constructs in future releases on the `schemaVersion: 1` foundation. [#479](https://github.com/Latias94/merman/pull/479), [#484](https://github.com/Latias94/merman/pull/484), [#539](https://github.com/Latias94/merman/pull/539), [#540](https://github.com/Latias94/merman/pull/540), [#546](https://github.com/Latias94/merman/pull/546)
- **Prepared-math preservation & opt-in native fallback:** Custom SVG postprocessors are checked after every mutating pass with pinpoint diagnostics if math markup is damaged; when a formula cannot be projected natively, the default remains `strict` (fail closed), or hosts can opt into `--native-math-fallback` / `svg.native_math_fallback` (`source-text` to render readable text, or `drop` to omit unavailable formulas). [#534](https://github.com/Latias94/merman/pull/534), [#485](https://github.com/Latias94/merman/issues/485)

```sh
merman-cli render er.mmd --svg-outlines -o er.svg
merman-cli render flow.mmd --format draw-list-json -o scene.json
merman-cli render math.mmd -f png --native-math-fallback source-text -o math.png
```

[SVG output pipeline guide](docs/rendering/SVG_OUTPUT_PIPELINE.md)

### Benchmarks and performance

This cycle adds Merman's public cross-renderer benchmark suite ([Renderer benchmark results](docs/performance/reports/README.md), [#352](https://github.com/Latias94/merman/pull/352), [#360](https://github.com/Latias94/merman/pull/360), [#363](https://github.com/Latias94/merman/pull/363), [#401](https://github.com/Latias94/merman/pull/401), [#536](https://github.com/Latias94/merman/pull/536), [#551](https://github.com/Latias94/merman/pull/551)). Every table below states the exact host, build, and workload rather than universal multipliers.

#### 1. `0.11.0` (Dagre / ELK) vs. `0.12.0` (Dagre / ELK / Shoal)

Same-host Windows 11 x64 (`Intel i9-13900KF`, Rust `1.100.0`, 12 alternating fresh-process rounds, 2 warmups, `interactive` profile) comparing released `v0.11.0` (`2ce0fa458`) against the `0.12.0` candidate line (`e904f4efcd`) on identical Flowchart inputs ([full report](docs/performance/2026-12-04-v0110-to-main.md)):

| Flowchart workload | `0.11.0` Dagre | `0.12.0` Dagre | `0.11.0` ELK | `0.12.0` ELK | `0.12.0` Shoal |
| --- | ---: | ---: | ---: | ---: | ---: |
| Two nodes (`small-svg`) | `0.17 ms` | **`0.16 ms`** | `0.20 ms` | `0.19 ms` | `0.18 ms` |
| 12 nodes, 6 nested groups | `1.99 ms` | `1.23 ms` | `1.31 ms` | `1.11 ms` | **`0.81 ms`** |
| 75 nodes with cycles (`scc-75`) | `7.52 ms` | `3.86 ms` | `15.36 ms` | `5.41 ms` | **`2.19 ms`** |
| 100 nodes with cycles (`scc-100`) | `9.87 ms` | `4.77 ms` | Budget limit | `7.15 ms` | **`2.61 ms`** |
| 500-node chain (`chain-500`) | `16.00 ms` | `6.47 ms` | `11.25 ms` | `7.14 ms` | **`5.06 ms`** |
| 500 nodes, fan-in (`fan-in-500`) | `16.38 ms` | `6.81 ms` | Budget limit | `12.25 ms` | **`6.44 ms`** |
| 500 nodes, fan-out (`fan-out-500`) | `16.32 ms` | `6.75 ms` | Budget limit | `12.03 ms` | **`6.36 ms`** |

Six of seven Dagre Flowcharts and all four previously completing ELK Flowcharts produced **byte-identical SVG** between `0.11.0` and `0.12.0` (`flowchart-nested-layout` Dagre kept the same `65,317 B` length with updated SVG content); ELK on `scc-100`, `fan-in-500`, and `fan-out-500` previously hit the `14,100,000` interactive layout work-unit limit in `0.11.0` and now completes within the unchanged limit. On the paired Apple M4 Pro benchmark ([2026-12-04 Shoal report](docs/performance/2026-12-04-shoal.md#stress-coverage-and-heap-use)), instrumented heap use on the nested Flowchart measured `645.8 KiB` (`159.3 KiB` peak growth, `2,652` allocations) on Shoal, `1,179.6 KiB` (`8,084` allocations) on ELK, and `1,427.6 KiB` (`7,430` allocations) on Dagre; constrained stress completion reached **22/32** topologies (**31/36** statement orders) on Shoal, **15/32** on Dagre, and **5/32** on ELK; and CJK outlined SVG generation (`outlined-svg-cjk`) completed in **`6.54 ms`** (`98,136 B` output).

#### 2. Comparing with Mermaid v13 and Pele

**Same-runtime Node-to-Node comparison (`Node v26.11.0`, Apple M4 Pro).** Published `@mermanjs/node 0.11.0`, `0.12.0` `@mermanjs/node` (Dagre, ELK, and Shoal via the production `directSvg` N-API fast path), Pele `1.13.0`, and Mermaid `13.0.0-alpha.3` all ran inside identical rotating Node worker processes (8 workers per product, 2 warmups + 12 measured calls per scenario; [full report](docs/performance/2026-12-04-parity-and-node-comparison.md#same-runtime-node-to-node-comparison-node-v26110)):

| Workload (`Node v26.11.0`) | `@mermanjs/node 0.11.0` (ELK) | `0.12.0` Dagre | `0.12.0` ELK | `0.12.0` Shoal | Pele `1.13.0` | Mermaid `v13` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Two nodes (`small-svg`) | `0.095 ms` | **`0.069 ms`** | `0.082 ms` | `0.077 ms` | `0.145 ms` | `0.226 ms` |
| 12 nodes, 6 nested groups | `0.676 ms` | `0.582 ms` | `0.512 ms` | **`0.343 ms`** | `1.026 ms` | `1.005 ms` |
| 75 nodes with cycles (`scc-75`) | `11.197 ms` | `1.855 ms` | `3.164 ms` | **`1.050 ms`** | `1.689 ms` | `1.857 ms` |
| 100 nodes with cycles (`scc-100`) | Budget limit | `2.411 ms` | `4.146 ms` | **`1.408 ms`** | `1.642 ms` | `2.074 ms` |
| 500-node chain (`chain-500`) | `6.499 ms` | `3.356 ms` | `3.697 ms` | `2.731 ms` | **`2.401 ms`** | `3.941 ms` |
| 500 nodes, fan-in (`fan-in-500`) | Budget limit | `3.669 ms` | `6.990 ms` | `3.655 ms` | **`2.083 ms`** | `4.488 ms` |
| 500 nodes, fan-out (`fan-out-500`) | Budget limit | `3.638 ms` | `6.929 ms` | `3.671 ms` | **`1.873 ms`** | `4.172 ms` |
| Sequence (`family-sequence`) | `0.049 ms` | `0.046 ms` | **`0.045 ms`** | `0.046 ms` | `0.054 ms` | `0.096 ms` |

- **Node cold start (`init -> first SVG`) & peak RSS (Apple M4 Pro):** `0.12.0` `@mermanjs/node` Shoal reached first SVG in **`10.42 ms`** (`87.5 MiB` peak RSS; direct `drawListJsonSync` reached first render in **`10.18 ms`** / **`76.4 MiB`** RSS) vs. Pele's `17.20 ms` (`163.5 MiB`) and Mermaid v13's `36.84 ms` (`171.7 MiB`). `0.12.0` Shoal beats Mermaid `v13` on **all 8** table scenarios (8 of 9 including `scc-100-edges-reverse`) and beats Pele on **5 of 8** (`small-svg`, `flowchart-nested-layout`, `scc-75`, `scc-100`, `family-sequence`) while cutting `0.11.0`'s `scc-75` time by `10.7x`. Direct N-API `drawListJsonSync` completes in **`0.057 ms`** (`small-svg`), **`0.317 ms`** (`flowchart-nested-layout`), **`1.416 ms`** (`scc-100`), **`3.517 ms`** (`chain-500`), and **`4.083 ms`** (`fan-out-500`). (For the earlier Windows x64 `0.11.0` Node/browser baseline, see the [2026-11-23 Windows report](docs/performance/reports/2026-11-23-windows-x64.md).)
- **Why Mermaid v12 parity affects large-graph SVG speed & size:** Neither Pele `1.13.0` nor Mermaid `v13` emits Mermaid v12 `<foreignObject>` HTML label wrappers or Base64 `data-points` edge payloads, and Pele omits parts of Mermaid's config/theme surface. Merman's default `MermaidV12Parity` SVG preserves full v12 DOM parity and therefore writes **3.2x-21.3x more SVG bytes** (`32.4 KB` vs. Pele `1.5 KB` on `small-svg`; `820 KB` vs. Pele `248 KB` on `fan-out-500`), with stage attribution showing `svg_emit` accounts for `41%-57%` of 500-node render time while frontmatter/directive/config `preprocess` takes only `0.3%-2.6%` (`2.5-12.7 us`).
- **Lean non-parity output in native Rust (`NativeCompact` & `DrawList`):** Opting into `SvgOutputProfile::NativeCompact` removes v12 `<foreignObject>`, Base64 `data-points`, and full Mermaid CSS, shrinking SVG size by **63%-96%** (smaller than Mermaid `v13` on 6 of 8 Flowcharts) and running **18%-27% faster than `MermaidV12Parity` on all 8 Flowcharts** (`0.067 ms` / `1,367 B` on `small-svg`, `0.324 ms` / `12,970 B` on `flowchart-nested-layout`, `1.133 ms` / `91.0 KB` on `scc-100`, `2.133 ms` / `246.8 KB` on `chain-500`, and `2.673 ms` / `303.3 KB` on `fan-out-500`). Stopping at in-memory `DrawList` completes in **`0.067 ms`** (`small-svg`), **`0.321 ms`** (`flowchart-nested-layout`), **`0.979 ms`** (`scc-100`), **`2.073 ms`** (`chain-500`), and **`2.440 ms`** (`fan-out-500`). [Parity vs. compact breakdown](docs/performance/2026-12-04-parity-and-node-comparison.md#mermaid-v12-parity-overhead-vs-nativecompact-and-drawlist) | [Native Shoal report](docs/performance/2026-12-04-shoal.md)

#### 3. Comparing CLI exports and font modes with `mmdc`

One fresh CLI process per diagram on Apple M4 Pro (macOS `27.2.1`, full system font library, 9 alternating rounds with rotating mode order, 2 warmups; comparing official `merman-cli 0.11.0`, `0.12.0` `merman-cli` `dist` build, and `mmdc 12.2.0`; [full report](docs/performance/2026-12-04-cli-exports-and-fonts.md)). Comparing `0.11.0`'s macOS/Linux default (`bounded` directory scan) and `--font-measurement deterministic` alongside `0.12.0` `platform` Core Text shows both the on-demand font speedup and the gap against headless Chromium `mmdc`:

**PNG exports** (wall median / peak RSS):

| Export task | `0.11.0` default (`bounded` + native) | `0.11.0` `--font-measurement deterministic` | `0.12.0` `--font-system bounded` | `0.12.0` default (`platform` + native) | `0.12.0` `--font-measurement deterministic` | `mmdc 12.2.0` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Flowchart -> PNG | `397.27 ms` / `458.8 MiB` | `45.68 ms` / `27.2 MiB` | `391.17 ms` / `456.1 MiB` | **`23.84 ms`** / `30.6 MiB` | **`23.68 ms`** / `30.4 MiB` | `572.52 ms` / `173.8 MiB` |
| Sequence -> PNG | `406.69 ms` / `453.8 MiB` | `42.89 ms` / `23.4 MiB` | `400.47 ms` / `451.5 MiB` | **`22.05 ms`** / `27.6 MiB` | **`21.57 ms`** / `26.4 MiB` | `419.90 ms` / `130.2 MiB` |
| CJK Flowchart -> PNG | Budget limit (`412.30 ms`) | `63.11 ms` / `33.6 MiB` | `470.35 ms` / `455.7 MiB` | **`68.46 ms`** / `62.7 MiB` | **`65.73 ms`** / `62.3 MiB` | `607.48 ms` / `189.0 MiB` |

**SVG exports** (wall median / peak RSS):

| Export task | `0.11.0` default (`deterministic`) | `0.11.0` `--font-measurement native` (`bounded`) | `0.12.0` default (`deterministic`) | `0.12.0` `--font-measurement native` (`platform`) | `0.12.0` `--svg-outlines` (`platform`) | `mmdc 12.2.0` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Flowchart -> SVG | `13.36 ms` / `20.9 MiB` | `390.87 ms` / `454.0 MiB` | **`11.58 ms`** / `18.4 MiB` | `17.02 ms` / `27.0 MiB` | `19.74 ms` / `28.8 MiB` | `537.29 ms` / `181.5 MiB` |
| Sequence -> SVG | `12.91 ms` / `17.7 MiB` | `399.60 ms` / `450.8 MiB` | **`11.67 ms`** / `15.2 MiB` | `17.94 ms` / `24.9 MiB` | `18.68 ms` / `26.3 MiB` | `387.95 ms` / `139.3 MiB` |
| CJK Flowchart -> SVG | `13.87 ms` / `22.7 MiB` | Budget limit (`407.72 ms`) | **`12.78 ms`** / `19.9 MiB` | `30.14 ms` / `57.0 MiB` | `35.84 ms` / `58.6 MiB` | `565.94 ms` / `191.2 MiB` |

- On macOS, switching default PNG discovery from `bounded` to Core Text `platform` cut Flowchart and Sequence PNG exports by **`16.7x-18.4x`** (`397-407 ms` -> `22.1-23.8 ms`) and peak memory by **`15x-16x`** (`454-459 MiB` -> `27.6-30.6 MiB`), making native-measured PNG **nearly 2x faster than `0.11.0 --font-measurement deterministic`** and **`19x-24x` faster than `mmdc`** while recovering mixed Latin/CJK PNG and native-SVG exports that failed `0.11.0`'s bounded font budget. (For the earlier Windows x64 `0.11.0` DirectWrite vs. `mmdc` baseline — `72.9-100.0 ms` vs. `1,815-2,457 ms` — see the [2026-11-23 Windows report](docs/performance/reports/2026-11-23-windows-x64.md#command-line-exports).)

Key structural optimizations behind these numbers (all verified for byte-identical SVG output across the regression corpus):

- **Layout solvers (Dagre, ELK, Shoal & Swimlane):** Replaced map-heavy solver internals with dense indexed graphs, compact adjacency tables, reusable crossing/routing scratch buffers, and faster port-sorting and curved-route spatial queries — reducing large and cyclic Flowchart render times (see tables above) and bringing large ELK diagrams back inside default work budgets. [#342](https://github.com/Latias94/merman/pull/342), [#343](https://github.com/Latias94/merman/pull/343), [#344](https://github.com/Latias94/merman/pull/344), [#394](https://github.com/Latias94/merman/pull/394), [#541](https://github.com/Latias94/merman/pull/541)
- **Parsing, rendering & export:** Shared unmodified configuration and theme sections across all diagram families to eliminate deep per-render clones; streamlined Flowchart parsing, label measurement, Sequence/line-hop SVG serialization, `NativeCompact` `SceneSvgWriter` emission (integer/hex formatting, font-family caching, plain-ASCII text fast path, and debug-only post-emit XML re-validation), and raster/PDF pixel handoff; added metadata-verified font byte sharing, indexed `usvg` CSS selector lookup, shared export worker stacks, and improved CLI batch concurrency and `fsync` scheduling. [#340](https://github.com/Latias94/merman/pull/340), [#341](https://github.com/Latias94/merman/pull/341), [#346](https://github.com/Latias94/merman/pull/346), [#354](https://github.com/Latias94/merman/pull/354), [#374](https://github.com/Latias94/merman/pull/374), [#375](https://github.com/Latias94/merman/pull/375), [#376](https://github.com/Latias94/merman/pull/376), [#377](https://github.com/Latias94/merman/pull/377), [#406](https://github.com/Latias94/merman/pull/406), [#445](https://github.com/Latias94/merman/pull/445), [#447](https://github.com/Latias94/merman/pull/447), [#448](https://github.com/Latias94/merman/pull/448), [#455](https://github.com/Latias94/merman/pull/455), [#456](https://github.com/Latias94/merman/pull/456), [#541](https://github.com/Latias94/merman/pull/541), [#551](https://github.com/Latias94/merman/pull/551)
- **ASCII, WASM & Node.js:** Slimmed terminal diagram data structures and routing; reduced generic monomorphization bloat in WASM bundles; enabled `mimalloc` on Windows x64 Node N-API builds, bounded direct SVG input scanning before payload allocation, added a direct N-API string fast path for `drawListJson()` / `drawListJsonSync()`, and accelerated JS bounded JSON scanning. [#406](https://github.com/Latias94/merman/pull/406), [#453](https://github.com/Latias94/merman/pull/453), [#454](https://github.com/Latias94/merman/pull/454), [#553](https://github.com/Latias94/merman/pull/553)

### For Rust embedders: modular workspace and `PaintScene` compact SVG

**Why we restructured the workspace ([ADR-0103](docs/adr/0103-vertical-workspace-crate-boundaries.md)).** As Merman grew across 34 diagram families, keeping monolithic parser, renderer, and ASCII crates alongside an unconditional Dagre dependency forced Rust embedders with narrow diagram sets (such as Sequence-only or Shoal-only applications) to pay unnecessary compile times and binary size. Splitting parsers, renderers, ASCII renderers, and CLI library layers into vertical domain crates (`merman-core-*`, `merman-render-*`, `merman-ascii-*`) and making `layout-dagre` an explicit opt-in feature (when Cargo defaults are disabled) keeps feature closures lean while preserving `merman` facade imports. [#366](https://github.com/Latias94/merman/pull/366), [#372](https://github.com/Latias94/merman/pull/372), [#373](https://github.com/Latias94/merman/pull/373), [#378](https://github.com/Latias94/merman/pull/378), [#380](https://github.com/Latias94/merman/pull/380), [#381](https://github.com/Latias94/merman/pull/381), [#382](https://github.com/Latias94/merman/pull/382), [#383](https://github.com/Latias94/merman/pull/383), [#388](https://github.com/Latias94/merman/pull/388), [#391](https://github.com/Latias94/merman/pull/391), [#399](https://github.com/Latias94/merman/pull/399), [#452](https://github.com/Latias94/merman/pull/452), [#464](https://github.com/Latias94/merman/pull/464), [#467](https://github.com/Latias94/merman/pull/467)

**Why we introduced `PaintScene` IR and `NativeCompact` SVG ([ADR-0104](docs/adr/0104-paint-scene-ir-and-dual-output-profiles.md)).** Mermaid v12 DOM parity carries `<foreignObject>` HTML wrappers, Base64 `data-points` edge payloads, and empty placeholder groups that add bytes and break non-browser SVG viewers. The new family-independent `PaintScene` IR separates layout and styling from Mermaid DOM serialization: it powers the Rust opt-in `NativeCompact` SVG profile (`native-compact` feature, covering the same five families as `DrawList v1` with pure native SVG primitives and zero `<foreignObject>` or Base64 payloads; `MermaidV12Parity` remains the default) and serves as the shared scene layer behind `DrawList v1` for direct GPU/canvas backends (GPUI, Skia, Flutter). [#379](https://github.com/Latias94/merman/pull/379), [#407](https://github.com/Latias94/merman/pull/407), [#446](https://github.com/Latias94/merman/pull/446), [#479](https://github.com/Latias94/merman/pull/479), [#484](https://github.com/Latias94/merman/pull/484), [#539](https://github.com/Latias94/merman/pull/539)

### Breaking changes and upgrading

For a consolidated step-by-step migration checklist covering bindings, Theme v2, Rust API/Cargo features, CLI OS font defaults, and opt-in capabilities, see the [0.11.0 to 0.12.0 upgrade guide](docs/release/V0110_TO_V0120_UPGRADE_GUIDE.md).

#### Behavior and snapshot changes to expect

Even if your code or scripts compile without changes, review these default shifts when upgrading from `0.11.0`:

- **Ordinary Mermaid-to-SVG stays stable, with targeted Mermaid `12.4.1` and geometry updates:** Deep solver and renderer refactors preserved byte-identical parity SVG on untouched cases, but diagrams affected by Mermaid `12.4.1` (containment-cycle recovery, ELK crowded arrowhead spreading, straight Swimlane shafts), HTML label `overflow: visible` on ER/Class/State/Usecase, or Flowchart inline class/label parser fixes may require snapshot refreshes.
- **`ResvgSafe` SVG now defaults to `SvgGeneration::Static`:** Standalone `resvg-safe` SVG renders (`--svg-pipeline resvg-safe`, `svg.pipeline: "resvg-safe"`, `SvgPipeline::resvg_safe()`, and the Typst plugin) now omit unused Flowchart/Agentflow/Swimlane container palette CSS rules, matching PNG/JPEG/PDF exports. Rendered pixels are unchanged and outputs are smaller, but raw SVG text snapshots will shrink. Ordinary `parity`/`readable` SVG, Web, `mmdc`, browser-inline outputs, opaque postprocessors, and icon-registry renders stay `Full`; Rust callers can still opt into `.with_generation(SvgGeneration::Full)`. [SVG output pipeline](docs/rendering/SVG_OUTPUT_PIPELINE.md#generation-and-consumer-admission), [#471](https://github.com/Latias94/merman/pull/471)
- **macOS and Linux CLI default to on-demand OS fonts:** Official archives and default `cargo install merman-cli` builds now use Core Text / Fontconfig (`platform-system-font-default`) instead of `bounded` directory scans. Font choice now tracks OS preferences more closely; pass `--font-system bounded` for legacy discovery or `--font-file` to pin exact fonts in CI. [#350](https://github.com/Latias94/merman/pull/350), [#470](https://github.com/Latias94/merman/pull/470)
- **Stricter security and DoS bounds fail closed:** Deeply nested or quadratic inputs, oversized SVG/CSS reference expansions, out-of-crate `include_mmd!` paths, private IPv6 / unsafe redirects in icon fetching, and CSS parser bypasses now return typed errors rather than hanging, exhausting memory, or passing silently.

#### API, Cargo feature, and contract migrations

- **Rust (Theme v2 API):** Replace `DiagramThemeCompiler::compile_preset` + `with_theme` with `ThemeSelection` + `with_native_theme`; graphical metadata now reports `theme_outcome`.
  ```rust
  // Before (0.11.0)
  // let theme = DiagramThemeCompiler::new().compile_preset(ThemePreset::PaperCut)?;
  // let request = SvgRequest::default().with_theme(theme);

  // After (Theme v2)
  use merman::theme::{Appearance, BuiltinPreset, ThemeSelection};
  let theme = ThemeSelection::preset(BuiltinPreset::Studio, Some(Appearance::Dark));
  let request = SvgRequest::default().with_native_theme(theme);
  ```
- **Rust (`ExportError` diagnostic payloads):** `ExportError::{SvgParse, PngEncode, JpegEncode, PdfConvert}` now carry a sanitized `String` backend cause instead of unit variants; update pattern matches accordingly. [#470](https://github.com/Latias94/merman/pull/470), [#538](https://github.com/Latias94/merman/pull/538)
  ```rust
  // Before (0.11.0): ExportError::SvgParse => ...
  // After:           ExportError::SvgParse(cause) => ...
  ```
- **Rust (Selectable `layout-dagre`):** With `default-features = false`, add `layout-dagre` explicitly to keep Dagre and the Mermaid 12 ELK-missing fallback; omit all graph engines for self-laid-out families such as Sequence and Pie (missing backends return a typed error). Hosts with capability allowlists can admit `RenderCapability::LayoutDagre`. [Feature recipes](docs/FEATURES.md#svg-without-general-purpose-layout-engines), [Application layout default](docs/rendering/RUST_EMBEDDING.md#set-an-application-layout-default)
- **Rust (`usvg 0.50` import):** Hosts passing parser options to `NativeFontContext::apply_to_usvg_options` must import `merman::svg::export::usvg` or `merman_export::usvg`. [Rust embedding guide](docs/rendering/RUST_EMBEDDING.md)
- **Rustdoc diagram includes:** `include_mmd!` paths now resolve within the consuming crate. Move shared diagram files into the crate before building its docs, or generate the Markdown with the CLI for diagrams kept elsewhere in the workspace. [Rustdoc include guide](crates/merman-rustdoc/README.md#include-mermaid-files)
- **Bindings, CLI, and Typst integrators:** Upgrade wrappers and native/WASM artifacts together from the same revision and migrate Theme v1 schema-1 recipes and removed presets to Theme v2 documents ([Theme v1 to v2 migration](docs/migrations/theme-v1-to-v2.md)). Contract updates: Options JSON schema `4` (adding `draw_list.expand_markers`, `svg.outlines`, and `svg.native_math_fallback`), Theme schema `2` (`ThemeDocument` / `ResolvedTheme`), `theme-catalog` / `export-theme-preset` / `resolve-theme`, CLI contract `9`, Web `12`, Node `3`, C ABI `4` (`draw-list-json` op `20`), and Typst ABI `4`. [Contract delta](docs/release/UNRELEASED_CONTRACT_VERSIONS.md#theme-v2-follow-up), [Binding options](docs/bindings/OPTIONS_JSON.md#diagram-theme)

### Added

- **SDKs & Web (`draw-list-json` and ergonomics):** Added `draw-list-json` across Web (`drawListJson` / `drawListJsonWithTextMeasurer`), Node (`drawListJson` / `drawListJsonSync`, object `options` on `MermanOperationRequest`, and `Symbol.asyncDispose`), Flutter (`drawListJson` and `renderAsciiResult`), Python (`draw_list_json`, context-manager engine scopes, and `render_svg_result`), Android (`drawListJson` and Java `@JvmOverloads`), and Apple (`drawListJson`, `renderSvgResult`, and `LocalizedError` on `MermanError`). [#429](https://github.com/Latias94/merman/pull/429), [#430](https://github.com/Latias94/merman/pull/430), [#457](https://github.com/Latias94/merman/pull/457), [#475](https://github.com/Latias94/merman/pull/475), [#540](https://github.com/Latias94/merman/pull/540)
- **ASCII & terminal diagrams:** Unified ASCII palette resolution with Theme v2 and Mermaid theme fallback, enabled color output for Architecture, C4, and ZenUML, aligned capability reporting across surfaces, added Windows ConPTY auto-color and a Playground colored ASCII toolbar, and exposed `RendererBuilder` ASCII policies. [#457](https://github.com/Latias94/merman/pull/457)
- **CLI, Typst & documentation:** Updated shell completions for `theme` subcommands, `--format draw-list-json`, `--svg-outlines`, and `--native-math-fallback`; accepted extensionless theme files in `merman-cli theme`; added opt-in Typst `document-context` dark/page adaptation with improved error and theme ergonomics in the workspace Typst wrapper; and expanded Rust/CLI scenario guides and examples. [#432](https://github.com/Latias94/merman/pull/432), [#471](https://github.com/Latias94/merman/pull/471), [#533](https://github.com/Latias94/merman/pull/533), [#534](https://github.com/Latias94/merman/pull/534), [#535](https://github.com/Latias94/merman/pull/535), [#540](https://github.com/Latias94/merman/pull/540)

### Fixed

- **Flowchart parsing & geometry:** Fixed inline class vs. shape-data ordering (`#459`), concatenated quoted+plain labels (`#460`), rectangle dimensions, cluster sorting panics, non-finite bounds, and `shapeGeometries` export. [#353](https://github.com/Latias94/merman/pull/353), [#459](https://github.com/Latias94/merman/pull/459), [#460](https://github.com/Latias94/merman/pull/460), [#479](https://github.com/Latias94/merman/pull/479), [#519](https://github.com/Latias94/merman/pull/519)
- **Cross-family rendering & typography:** Fixed native geometry, contrast, non-finite bounds, and edge-case panics across Sequence, Gantt, GitGraph, Journey, Mindmap, Charts, Sankey, Structured diagrams, Railroad, Architecture, C4, ER, Usecase, ZenUML, graph native math, `roughr` arcs/fillers, `resvg` paint, and Unicode LB30 East Asian line breaking. [#348](https://github.com/Latias94/merman/pull/348), [#408](https://github.com/Latias94/merman/pull/408), [#409](https://github.com/Latias94/merman/pull/409), [#411](https://github.com/Latias94/merman/pull/411), [#412](https://github.com/Latias94/merman/pull/412), [#414](https://github.com/Latias94/merman/pull/414), [#416](https://github.com/Latias94/merman/pull/416), [#417](https://github.com/Latias94/merman/pull/417), [#418](https://github.com/Latias94/merman/pull/418), [#419](https://github.com/Latias94/merman/pull/419), [#420](https://github.com/Latias94/merman/pull/420), [#423](https://github.com/Latias94/merman/pull/423), [#424](https://github.com/Latias94/merman/pull/424), [#426](https://github.com/Latias94/merman/pull/426), [#428](https://github.com/Latias94/merman/pull/428), [#488](https://github.com/Latias94/merman/pull/488), [#489](https://github.com/Latias94/merman/pull/489), [#495](https://github.com/Latias94/merman/pull/495), [#496](https://github.com/Latias94/merman/pull/496), [#507](https://github.com/Latias94/merman/pull/507), [#513](https://github.com/Latias94/merman/pull/513), [#530](https://github.com/Latias94/merman/pull/530)
- **CLI, Rustdoc & ASCII:** Preserved exit status `130` for SIGINT and cancellation (including font loading); fixed stdin `EINTR`, theme path, icon-target, Markdown, and output format resolution; fixed short-read transaction comparisons and backup budgets; raised bounded font `cmap` scan default from 16 MiB to 64 MiB with actionable font diagnostics; fixed Rustdoc verbatim/HTML-block preflight panics; and bounded ASCII fixed-width routing space. [#371](https://github.com/Latias94/merman/pull/371), [#429](https://github.com/Latias94/merman/pull/429), [#430](https://github.com/Latias94/merman/pull/430), [#462](https://github.com/Latias94/merman/issues/462), [#477](https://github.com/Latias94/merman/pull/477), [#478](https://github.com/Latias94/merman/pull/478), [#498](https://github.com/Latias94/merman/pull/498), [#515](https://github.com/Latias94/merman/pull/515), [#538](https://github.com/Latias94/merman/pull/538)
- **Editor, LSP, VS Code & Tree-sitter:** Fixed Shadow DOM zoom/viewport reset, LSP completion and pull-diagnostics, CommonMark fences, UTF-16 fix-plan spans, Mermaid `12.4.1` Tree-sitter grammar/queries, and Wayland clipboard and preview lifecycle handling. [#472](https://github.com/Latias94/merman/pull/472), [#482](https://github.com/Latias94/merman/pull/482), [#516](https://github.com/Latias94/merman/pull/516)
- **Node, Web & Playground:** Fixed package exports, TypeScript contracts, WASM lifecycle, JSON wire limit ordering, async option error rejection, Playground WASM response handling, and theme panel UX. [#387](https://github.com/Latias94/merman/pull/387), [#394](https://github.com/Latias94/merman/pull/394), [#429](https://github.com/Latias94/merman/pull/429), [#469](https://github.com/Latias94/merman/pull/469), [#474](https://github.com/Latias94/merman/pull/474), [#493](https://github.com/Latias94/merman/pull/493)
- **Native SDKs, Typst & Nix:** Fixed Flutter FFI handle/callback leaks and options policy, Android JNI/R8/WASI contracts, Python checksums and type stubs, WASM text-measurer callback checks, Typst contextual width/typography/preset bounds, and Nix CLI package metadata and source filtering. [#432](https://github.com/Latias94/merman/pull/432), [#438](https://github.com/Latias94/merman/pull/438), [#475](https://github.com/Latias94/merman/pull/475), [#476](https://github.com/Latias94/merman/pull/476), [#505](https://github.com/Latias94/merman/pull/505), [#510](https://github.com/Latias94/merman/pull/510), [#514](https://github.com/Latias94/merman/pull/514), [#525](https://github.com/Latias94/merman/pull/525), [#531](https://github.com/Latias94/merman/pull/531)

### Security

- **Web SVG mount, Playground & VS Code:** Enforced a CSS3 tokenizer-backed SVG `<style>` safety policy against CSS parser bypasses, updated DOMPurify allowlists and Playground/reference tooling to DOMPurify `3.5.1` (`GHSA-hrxw-jjj6-2g2j`), preserved text-only `<style>` handling and mount adoption recovery, escaped injected Mermaid config delimiters in Playground previews, isolated VS Code temporary clipboard PNG paths, and restricted untrusted workspace resource-limit overrides. [#432](https://github.com/Latias94/merman/pull/432), [#509](https://github.com/Latias94/merman/pull/509), [#542](https://github.com/Latias94/merman/pull/542), [#550](https://github.com/Latias94/merman/pull/550)
- **Export, `usvg` & icon fetching:** Hardened IPv6 SSRF classification, peer address checks, HTTPS redirect validation, and Tokio runtime safety in icon fetching; hardened SVG/CSS security, recursive subroot/DAG expansion bounds, and viewport pixel limits across `merman-export` and `usvg`. [#497](https://github.com/Latias94/merman/pull/497), [#500](https://github.com/Latias94/merman/pull/500)
- **Filesystem transactions & archive scripts:** Hardened transactional output path confinement with dirfd-pinned Unix operations, TOCTOU and symlink checks, `EINTR` retries, and Windows volume checks; guarded archive scripts against tarball path traversal, gzip amplification, and unsafe URLs. [#499](https://github.com/Latias94/merman/pull/499), [#526](https://github.com/Latias94/merman/pull/526)
- **Parsers, layouts & bindings DoS bounds:** Replaced recursive traversals and quadratic or memory-amplification traps with bounded work, preallocation budgets, and non-recursive depth guards across layout engines (Manatee, Dugong, ELK, Shoal), diagram parsers/lexers, markup/HTML sanitization, ASCII routing, Node N-API/SDK string/icon-pack/`AbortSignal` bounds, and streaming FFI icon-registry preflight. [#432](https://github.com/Latias94/merman/pull/432), [#483](https://github.com/Latias94/merman/pull/483), [#487](https://github.com/Latias94/merman/pull/487), [#490](https://github.com/Latias94/merman/pull/490), [#492](https://github.com/Latias94/merman/pull/492), [#494](https://github.com/Latias94/merman/pull/494), [#501](https://github.com/Latias94/merman/pull/501), [#502](https://github.com/Latias94/merman/pull/502), [#504](https://github.com/Latias94/merman/pull/504), [#506](https://github.com/Latias94/merman/pull/506), [#508](https://github.com/Latias94/merman/pull/508), [#512](https://github.com/Latias94/merman/pull/512), [#517](https://github.com/Latias94/merman/pull/517), [#518](https://github.com/Latias94/merman/pull/518), [#520](https://github.com/Latias94/merman/pull/520), [#522](https://github.com/Latias94/merman/pull/522), [#523](https://github.com/Latias94/merman/pull/523), [#524](https://github.com/Latias94/merman/pull/524), [#525](https://github.com/Latias94/merman/pull/525), [#527](https://github.com/Latias94/merman/pull/527), [#528](https://github.com/Latias94/merman/pull/528), [#529](https://github.com/Latias94/merman/pull/529), [#532](https://github.com/Latias94/merman/pull/532), [#538](https://github.com/Latias94/merman/pull/538)

### Contributors

Thank you to everyone who contributed code, bug reports, and review feedback to `0.12.0`:

- [@Latias94](https://github.com/Latias94)
- [@MikeRomaa](https://github.com/MikeRomaa) ([#459](https://github.com/Latias94/merman/pull/459), [#460](https://github.com/Latias94/merman/pull/460))

## [0.11.0] - 2026-11-21

After introducing the theme compiler and editable theme recipes in 0.10.0, we focused 0.11.0 on performance and ease of use. A short-lived CLI should be quick enough to call for a single image, and a long-running editor or document builder should be able to reuse the work it has already done. This release also gives hosts simpler ways to request geometry, static SVGs, and terminal output. [0.10.0 release notes](#0100---2026-11-12)

### CLI startup and fonts

Since 0.9.3, CLI builds with system fonts enabled have measured Mermaid labels for PNG, JPEG, and PDF with the fonts used to paint them. This improves wrapping and node sizing and helps prevent clipped text, so it stays on by default. Much of the startup cost came from bounded discovery reading and hashing candidate font files for each new process. Ordinary Mermaid-to-SVG output still uses deterministic measurement and skips system font discovery. [0.9.3 font change](https://github.com/Latias94/merman/pull/255)

The official Windows archive now defaults to **Platform**, which follows Skia's DirectWrite approach and opens the fonts selected for the diagram. On Windows 11, a seven-node Flowchart produced the same PNG as 0.10.0 while process logical reads fell from 826 MB to 255 KB. Linux and macOS archives and ordinary Cargo installs default to **bounded**. The archives offer both `--font-system platform` and `--font-system bounded`. We plan to improve on-demand queries and fallback on Linux and macOS before switching their defaults. [Skia DirectWrite backend](https://skia.googlesource.com/skia/+/refs/heads/main/src/ports/SkFontMgr_win_dw.cpp), [CLI font selection](docs/release/CLI.md#cli-contract-migration), [#336](https://github.com/Latias94/merman/pull/336)

For quicker startup, especially on Linux and macOS, pass the fonts your diagram uses with repeatable `--font-file` options. Set the diagram's `fontFamily` to match a supplied family. Explicit files skip system discovery by default. With `--font-system off`, PNG, JPEG, and PDF require an explicit font file or directory for painting. For SVG, `off` makes the existing default explicit. [CLI font guide](crates/merman-cli/README.md#explicit-fonts)

```sh
merman-cli render diagram.mmd -f png -o diagram.png --font-file fonts/YourFont.ttf --font-system off
merman-cli render diagram.mmd -f svg -o diagram.svg --font-system off
```

Tools that wrap the CLI can expose these font options to users and use deterministic measurement for SVG by default. For PNG, JPEG, and PDF, `--font-measurement deterministic` changes layout measurement and can still discover system fonts when painting. [CLI font guide](crates/merman-cli/README.md#explicit-fonts)

### Rendering and export performance

Trident benchmarks Mermaid implementations with examples from Mermaid's documentation. We profiled Merman on 114 Flowcharts from its DaveBench corpus, which helped us find repeated stylesheet work in small SVGs. We also used the same diagrams to compare default SVG output, static SVG size, and layout coordinates. [Trident's DaveBench corpus](https://github.com/adewale/trident/blob/ceb42fa47215f5349cbe96ed56ef48a7b90095b4/docs/davebench-definition.md)

- **Rust renderer.** Repeated renders can reuse the host's derived theme. Flowchart source overrides share untouched configuration through label sanitization and layout. A warm two-node Rust render with `nodeSpacing: 50` in frontmatter allocated 269 KB cumulatively, down from 1,023 KB in 0.10.0, with byte-identical SVG. The renderer also reuses edge and stylesheet buffers, and computes edge path length when painting needs it. [#328](https://github.com/Latias94/merman/pull/328), [#336](https://github.com/Latias94/merman/pull/336)
- **Large and compound Flowcharts.** ELK avoids expanding redundant ordering relations and skips unnecessary edge-order scans. The 500-node, 499-edge Flowchart from Mermaid's v13 benchmark corpus now renders within the existing default layout budget. The CLI's default SVGs were byte-identical to 0.10.0 across 114 Trident documentation Flowcharts. Swimlane routing also skips scoring candidates that already conflict with nodes or segments. [#328](https://github.com/Latias94/merman/pull/328), [#336](https://github.com/Latias94/merman/pull/336)
- **Other diagram families.** Sequence scans fixed SVG definitions once and indexes activation depth by participant. ER paints directly from its ELK edge table. Mindmap compacts tree-center candidates in place and preserves Mermaid's ordering. [#328](https://github.com/Latias94/merman/pull/328), [#336](https://github.com/Latias94/merman/pull/336)
- **Web first render.** Reduced WebAssembly compilation work shortened the installed `@mermanjs/web-render` candidate's first medium Flowchart render from 271 ms in 0.10.0 to 201 ms on Windows with Chromium 158. This includes import, initialization, and rendering. The SVG was byte-identical across eight paired trials. [Benchmark build](https://github.com/Latias94/merman/actions/runs/44880208698/job/136773879729), [#328](https://github.com/Latias94/merman/pull/328), [#336](https://github.com/Latias94/merman/pull/336)
- **Node calls.** The native addon accepts Mermaid source and returns the SVG string directly for `renderSvg()` and `renderSvgSync()`, avoiding the JSON round trip. Queued calls release their execution slot before the promise settles, so a follow-up call can use the freed capacity. [#328](https://github.com/Latias94/merman/pull/328), [#336](https://github.com/Latias94/merman/pull/336)
- **Static SVG.** Use `--svg-pipeline static`, Rust `SvgGeneration::Static`, or `svg.pipeline: "static"` in bindings for fixed illustrations. The renderer writes container palette rules for the slots that the diagram uses. Across 114 Trident Flowcharts, SVG size fell by 52% and per-file gzip size by 21%, with matching initial Chromium frames. Native image and PDF output use this generation path where supported. Use the default SVG pipeline for dynamic recoloring. [SVG output guide](docs/rendering/SVG_OUTPUT_PIPELINE.md)
- **Native text measurement.** Repository builds use patched usvg 0.47 to obtain text advance and bounds from one shaping pass per uncached ordinary label. Builds using the crates.io usvg dependency measure both anchors separately. Windows can continue down the font stack when the exporter cannot represent a named variable family. [CLI distribution contract](docs/release/CLI.md#cli-contract-migration)
- **Markdown batches.** Re-running a batch over existing outputs does less publication work. Image-only batches skip extracting SVG titles and descriptions. A retry can finish an interrupted rollback and publish the requested output after blocked files become available, including when recovering older journals. [#328](https://github.com/Latias94/merman/pull/328)

### Upgrading

- **Layout readers.** CLI contract `8` makes `layout` return schema-1 geometry. Rust `RenderRequest::layout_json` returns the same geometry. Use `merman-cli layout --snapshot` or `RenderRequest::layout_snapshot` for the 0.10 envelope with `meta`, `semantic`, and `layout`, including parse diagnostics when using `--suppress-errors`. CLI and Rust hosts that stream geometry can use the typed writer path, exposed in Rust as `Renderer::write_layout_json`. On 114 Trident Flowcharts, geometry responses occupied 88 KB of the 2.71 MB used by full snapshots and preserved the same coordinates. [Layout guide](docs/rendering/HEADLESS_LAYOUT.md)
- **ASCII reports.** Migrate CLI `--ascii-report` and binding `output_plan` readers to schema `4`. Replace `overflowed` with nullable `primary_overflowed` and required `emitted_overflowed`. Read `requested_graph_presentation` for the requested policy. The primary dimensions, layout profile, and overflow status are null together when no primary layout was produced. Preserve zero dimensions for a measured empty diagram. [ASCII report migration](docs/migrations/render-reuse-host-integration.md#ascii-output-schema-3-to-4), [#323](https://github.com/Latias94/merman/pull/323)
- **Bindings.** Upgrade Web wrappers with their WASM artifacts for transport API `11`, Node wrappers with their native addon or WASM artifact for transport API `2`, and Swift and Python wrappers with their native libraries for UniFFI binding API `8`. [Binding migration](docs/migrations/render-reuse-host-integration.md#refresh-wrappers-and-runtime-artifacts)

### Added

- **Terminal diagrams.** Render Agentflow, Architecture, Block, C4, Pie, Requirement, Usecase, and ZenUML. Gantt gains timelines, GitGraph gains branch tracks, and Packet gains bit grids. Improved routing clarifies dense graphs. For Flowchart, Swimlane, State, Agentflow, and Requirement, `--ascii-graph-presentation adaptive --ascii-color plain` can emit complete node and relationship records when graph routing exhausts its search or runs out of ports. Bindings expose `ascii.graph_presentation`. [Terminal support matrix](docs/rendering/ASCII_SUPPORT_MATRIX.md), [#314](https://github.com/Latias94/merman/pull/314), [#317](https://github.com/Latias94/merman/pull/317), [#323](https://github.com/Latias94/merman/pull/323), [#324](https://github.com/Latias94/merman/pull/324), [#326](https://github.com/Latias94/merman/pull/326)
- Show the Gantt Today Marker at the browser's current time in Playground and carry that instant into exports. Replay a captured instant with `--fixed-unix-millis` in the CLI or `fixed_unix_millis` in binding options, together with the local offset. [#311](https://github.com/Latias94/merman/issues/311), [#312](https://github.com/Latias94/merman/pull/312)
- Report ignored Class statements with the `merman.authoring.class.ignored_statement` hint in the Recommended ruleset. This catches a `title` statement where the diagram expects a front matter field. [#332](https://github.com/Latias94/merman/pull/332)

### Fixed

- Lay out a 181-leaf Flowchart with forced ELK model order on 32-bit WebAssembly. [#328](https://github.com/Latias94/merman/pull/328)
- Keep Swimlane nodes named `placeholder-0` and their edges when the layout adds internal long-edge placeholders. Collapsed Swimlane groups hide their contents, preserve every visible boundary route and label, and apply pairwise routing limits to the visible edges.
- The bundled native exporter continues to find glyphs for later characters after an unavailable fallback. Strict coverage accepts fully drawn mixed-font labels and checks referenced clipping paths, masks, patterns, and filter images that contribute to the output. CSS regular weight selects weight 400 on variable fonts even when their default axis value differs. Explicit variation settings take precedence. [Native export guide](docs/rendering/RASTER_OUTPUT.md)
- Keep labels legible in hand-drawn Flowchart subroutines and Agentflow tools with hatched frames and separate side strokes.
- Avoid false `resvg-safe` selector-budget errors for large Flowcharts and Class diagrams, including a Class diagram with 400 members. [#313](https://github.com/Latias94/merman/pull/313)
- Accept Flowchart IDs with leading dots and punctuation, distinguish literal `A&B` IDs from `A & B` groups, and preserve adjacent edge operators and bindings during editor renames. Match Mermaid's stroke and length for compact links with mixed endpoint markers. LSP highlighting follows the corrected identifier and arrow boundaries. [#329](https://github.com/Latias94/merman/pull/329), [#330](https://github.com/Latias94/merman/pull/330)
- Match Mermaid's Flowchart `direction` parsing and editor completion. A bare `direction` can name a node, directives accept a direction prefix in inputs such as `direction LRfoo`, and shape data attached to `default` can contain direction text as a label. [#333](https://github.com/Latias94/merman/pull/333)
- Preserve Class and namespace syntax when renaming to Unicode names or reserved words that require backticks, including existing quotes, generic suffixes, and relationship targets. [#308](https://github.com/Latias94/merman/pull/308)
- Preserve literal JSON object keys in Usecase properties, init directives, and Sequence links and properties. Configurations keep their original validation errors when a property name matches Serde metadata.
- Produce consistent stylesheet output across repeated SVG sanitization, including styles with escaped carriage returns. [#325](https://github.com/Latias94/merman/pull/325)
- Accept symlinked font directory roots for `--font-dir` and bounded system font discovery. [#315](https://github.com/Latias94/merman/issues/315), [#316](https://github.com/Latias94/merman/pull/316)
- Restore the Flowchart preview and its source links on the `merman` crates.io page. [#336](https://github.com/Latias94/merman/pull/336)

### Tooling

- Use Rust `1.100.0` for repository development, CI, and release builds. The library minimum is Rust `1.95`. [#308](https://github.com/Latias94/merman/pull/308)
- Reduce the workspace Typst plugin's WASM size by sharing parser and theme code. The independently published Typst Universe wrapper `@preview/merman:0.6.0` bundles Merman `0.10.0`. [Typst Universe](https://typst.app/universe/package/merman/), [#304](https://github.com/Latias94/merman/pull/304), [#306](https://github.com/Latias94/merman/pull/306)

### Contributors

Thanks [@Latias94](https://github.com/Latias94) for the implementation, [@MikeRomaa](https://github.com/MikeRomaa) for the Flowchart parsing contribution, [@mitch-karch](https://github.com/mitch-karch) for the Gantt Today Marker report, and [@mfontanini](https://github.com/mfontanini) for the font-directory symlink report.

## [0.10.0] - 2026-11-12

Changes since stable [0.9.3](#093---2026-10-30), including the 0.10 alphas. This release adds reusable diagram themes, prepared rendering and Mermaid `12.3.0` support.

### Designed themes, ready to customize

Choose a built-in design or edit its exported JSON to customize colors, typography and backgrounds. Browse themes and try them on your diagrams in the [Playground](https://frankorz.com/merman/). Core colors and typography cover all diagram families; effects vary by family and output. Theme authoring and presets remain alpha. [#178](https://github.com/Latias94/merman/pull/178), [#223](https://github.com/Latias94/merman/pull/223), [#253](https://github.com/Latias94/merman/pull/253), [#278](https://github.com/Latias94/merman/pull/278), [#279](https://github.com/Latias94/merman/pull/279), [#284](https://github.com/Latias94/merman/pull/284), [#295](https://github.com/Latias94/merman/pull/295), [#301](https://github.com/Latias94/merman/pull/301), [#302](https://github.com/Latias94/merman/pull/302)

Explore Riso, Pop Art, Carbon Copy and Paper Cut across Flowchart, Sequence and Pie. Select a card to open its Playground preview.

<p align="center">
  <a href="https://frankorz.com/merman/?theme-design=riso"><img width="440" alt="Riso: blue and red ink on cream paper, with Flowchart, Sequence and Pie" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0/docs/rendering/theme-gallery/showcase/riso.svg"></a>
  <a href="https://frankorz.com/merman/?theme-design=pop-art"><img width="440" alt="Pop Art: vivid poster colors and hard ink offsets, with Flowchart, Sequence and Pie" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0/docs/rendering/theme-gallery/showcase/pop-art.svg"></a>
  <a href="https://frankorz.com/merman/?theme-design=carbon-copy"><img width="440" alt="Carbon Copy: violet duplicate impressions on ruled paper, with Flowchart, Sequence and Pie" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0/docs/rendering/theme-gallery/showcase/carbon-copy.svg"></a>
  <a href="https://frankorz.com/merman/?theme-design=paper-cut"><img width="440" alt="Paper Cut: coral and teal paper layers, with Flowchart, Sequence and Pie" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0/docs/rendering/theme-gallery/showcase/paper-cut.svg"></a>
</p>

Editable recipes: [Riso](https://github.com/Latias94/merman/blob/v0.10.0/playground/src/themes/recipes/riso.theme.json), [Pop Art](https://github.com/Latias94/merman/blob/v0.10.0/crates/merman-render/assets/themes/pop-art.theme.json), [Carbon Copy](https://github.com/Latias94/merman/blob/v0.10.0/crates/merman-render/assets/themes/carbon-copy.theme.json) and [Paper Cut](https://github.com/Latias94/merman/blob/v0.10.0/crates/merman-render/assets/themes/paper-cut.theme.json).

Apply a preset in Rust:

```rust
use merman::diagram_theme::{DiagramThemeCompiler, ThemePreset};

let theme = DiagramThemeCompiler::new().compile_preset(ThemePreset::PaperCut)?;
let request = request.with_theme(theme);
```

See the [complete `0.10.0` Rust example](https://github.com/Latias94/merman/blob/v0.10.0/crates/merman/examples/theme_preset.rs) and [theme guide](docs/rendering/custom-diagram-themes.md) for CLI use, Light/Dark appearances, JSON customization and font requirements.

### Rendering and integrations

- **Reuse source across outputs:** prepare a diagram once with Rust `prepare_source` or Web `prepareSource`, then render it repeatedly. Web `mountDiagram` also manages resizing, font refresh and cleanup. [#224](https://github.com/Latias94/merman/pull/224)
- **Mermaid 12.3 and updated ELK layouts:** Flowchart gains timed Step groups, numbered badges and nine BPMN shapes. Mindmap depth coloring and Agentflow, Usecase and Swimlane behavior follow the new baseline. Layouts may change; see the [Mermaid migration](docs/migrations/mermaid-12-3.md). [#196](https://github.com/Latias94/merman/pull/196), [#277](https://github.com/Latias94/merman/pull/277)
- **More readable diagrams:** fixes improve label wrapping, font sizes and fallback, theme colors, padding and export bounds across diagram families, including labels previously clipped in image/PDF exports. [#278](https://github.com/Latias94/merman/pull/278), [#283](https://github.com/Latias94/merman/pull/283), [#285](https://github.com/Latias94/merman/pull/285), [#286](https://github.com/Latias94/merman/pull/286), [#288](https://github.com/Latias94/merman/pull/288), [#289](https://github.com/Latias94/merman/pull/289), [#291](https://github.com/Latias94/merman/pull/291), [#292](https://github.com/Latias94/merman/pull/292), [#293](https://github.com/Latias94/merman/pull/293), [#298](https://github.com/Latias94/merman/pull/298), [#299](https://github.com/Latias94/merman/pull/299), [#302](https://github.com/Latias94/merman/pull/302)
- **More reliable authoring:** parsing better preserves quoted and multiline labels, Unicode whitespace and source locations. Terminal diagrams handle branching routes more clearly; editor previews, cancellation and Markdown accessibility output are more reliable. [#276](https://github.com/Latias94/merman/issues/276), [#277](https://github.com/Latias94/merman/pull/277), [#282](https://github.com/Latias94/merman/pull/282), [#283](https://github.com/Latias94/merman/pull/283), [#287](https://github.com/Latias94/merman/pull/287), [#294](https://github.com/Latias94/merman/pull/294), [#295](https://github.com/Latias94/merman/pull/295), [#297](https://github.com/Latias94/merman/pull/297)
- **Broader native package coverage:** Node adds Linux ARM64 packages; Python wheels cover five targets, with glibc 2.28 required on Linux. See the [installation guide](docs/release/PREBUILT_PRODUCTS.md) for host packages and capabilities. [#265](https://github.com/Latias94/merman/pull/265), [#266](https://github.com/Latias94/merman/pull/266)

### Upgrading

- **Rust and binding integrations:** theme selection replaces Presentation profiles, and model imports and some direct constructors change. Update wrappers and runtime artifacts together; the [0.9.3 → 0.10.0 upgrade guide](docs/release/V093_TO_V0100_UPGRADE_GUIDE.md) covers stable and alpha migrations, including custom text measurers and resource limits. [#178](https://github.com/Latias94/merman/pull/178), [#224](https://github.com/Latias94/merman/pull/224), [#241](https://github.com/Latias94/merman/pull/241), [#249](https://github.com/Latias94/merman/pull/249), [#258](https://github.com/Latias94/merman/pull/258), [#277](https://github.com/Latias94/merman/pull/277), [#284](https://github.com/Latias94/merman/pull/284), [#287](https://github.com/Latias94/merman/pull/287)
- **Math and fonts:** source-built Rust/CLI applications must enable `math` explicitly to retain formula support. `merman-export` users must enable `system-fonts` for host font discovery or supply font bytes. [#241](https://github.com/Latias94/merman/pull/241), [#265](https://github.com/Latias94/merman/pull/265), [#266](https://github.com/Latias94/merman/pull/266)

Typst Universe remains on wrapper **0.5.0**; wrapper **0.6.0** will follow separately.

### Security

- Require `pulldown-cmark 0.13.6` or later for [RUSTSEC-2026-0433](https://rustsec.org/advisories/RUSTSEC-2026-0433.html). Merman's Markdown entrypoints do not enable the affected Wikilinks option.

### Contributors and design references

Thanks [@Latias94](https://github.com/Latias94) for the implementation and [@malte-laukoetter](https://github.com/malte-laukoetter) for the Markdown accessibility report. Some themes adapt visual references from [Modern Mermaid by gotoailab](https://github.com/gotoailab/modern_mermaid); see the [theme design credits](docs/rendering/custom-diagram-themes.md#design-references-and-license) for attribution and license details.

## [0.10.0-alpha.2] - 2026-11-06

Changes since [0.10.0-alpha.1](#0100-alpha1---2026-11-02). Merman `0.10.0-alpha.2` selects Mermaid `12.3.0`; alpha.1 packages retain their Mermaid `12.2.0` baseline. See the [release index](docs/release/README.md#merman-0100-alpha2) for upgrade paths and the [host installation guide](docs/release/PREBUILT_PRODUCTS.md) for independently verified package availability.

### Highlights

- **Fifteen editable theme designs.** Explore print, paper, wayfinding, industrial and atmospheric treatments across five diagram families in the [theme design gallery](#theme-design-gallery).
- **Broader theme coverage.** Built-in presets and custom recipes apply core colors and typography across all 34 diagram families, with support guidance for individual effects and outputs.
- **A redesigned Playground.** Explore the new theme design gallery and take editable themes and Rust, CLI or Web examples into your project.
- **Mermaid 12.3 support.** Add timed Flowchart Step edges and BPMN shapes, with updated Swimlane behavior and ELK layouts.

### Upgrade notes

- **Rust source changes:** update direct `FlowEdge`, `FlowchartModel` and Rectpacking `Options` literals for the new fields. Mindmap compatibility JSON no longer includes `diagramId`; use `PresentationContext::None` and set SVG identity through render options. The [Rust migration](docs/migrations/mermaid-12-3.md#rust-source-changes) lists the replacements.
- **Custom binding integrations:** analysis facts use schema `3`, theme execution evidence uses schema `2`, and Web transport API advances to `9`. Deploy matching wrappers, generated glue and WASM together; Rust/TypeScript evidence consumers use `ThemeExecutionEvidenceV2`. See the [binding migration](docs/release/UNRELEASED_CONTRACT_VERSIONS.md#source-appearance-and-render-evidence-follow-up).
- **Source builders:** the repository selects Rust `1.99.1` while retaining library MSRV `1.95`. Android source builds use JDK `27` and Gradle `9.8.2`, retaining Java `17` bytecode and Android API `23`. The Go/WASI example and qualification modules now require Go `1.27` or later. See the [dependency policy](docs/DEPENDENCY_POLICY.md) for compatibility exceptions.

### Mermaid 12.3 and layouts

- Flowchart Step edges support timed groups and numbered badges. Browser SVG supports the admitted animation and reduced-motion behavior; static SVG, PNG, JPEG and PDF retain ordinary edges and badges without animation. Nine `bpmn-*` shapes extend Flowchart's existing shape syntax. Agentflow accepts its updated shape alias, Usecase renders Include/Extend labels as `«include»` and `«extend»`, and Swimlane follows the selected preparation, nesting and endpoint rules. See the [Mermaid 12.3 guide](docs/migrations/mermaid-12-3.md). [#277](https://github.com/Latias94/merman/pull/277)
- ELK layouts follow the selected `0.12.1` behavior for outside-label clearance, compound containers, titles, self-loops and component packing. Review layout and image snapshots after upgrading; the [ELK guide](crates/merman-elk-layered/MERMAID_12_3_DELTA.md) describes the supported scope.

### Themes and Playground

Core colors and typography now reach all 34 diagram families. Combine canvas backgrounds, fonts, series palettes and supported shadows or glows in one editable recipe. Effects remain specific to the diagram and output; see the [coverage guide](docs/rendering/diagram-theme-coverage.md). The built-in catalog remains at 11 presets, with 15 additional editable designs below. [#277](https://github.com/Latias94/merman/pull/277), [#278](https://github.com/Latias94/merman/pull/278)

The Playground has a redesigned **Appearance** panel, a new **Theme designs** gallery and a **Use in project** view with highlighted Rust, CLI and Web examples. Browse official themes, built-in presets and custom designs, then copy their configuration or integration code. A direct **Compare** tab opens the Merman/Mermaid.js side-by-side preview.

### Theme design gallery

Explore 15 designs across Flowchart, Sequence, Class, XY Chart and Pie in the [Playground](https://frankorz.com/merman/) theme gallery: **75 SVG previews** in total. Each design name opens its Playground preview; **Theme JSON** links to the archived `v0.10.0` editable recipe. These designs are separate from the built-in presets; see the [tagged theme guide](https://github.com/Latias94/merman/blob/v0.10.0-alpha.2/docs/rendering/custom-diagram-themes.md#standalone-explorations-and-example-scenes) for configuration and integration examples. The hosted Playground follows its deployed build.

The two preview columns rotate through all five diagram families. They reuse the archived `v0.10.0-alpha.2` SVG assets; open an image to inspect it at full size.

| Design (Playground & JSON) | Structure & relationships | Data & composition |
| --- | --- | --- |
| [**Riso**](https://frankorz.com/merman/?theme-design=riso)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/playground/src/themes/recipes/riso.theme.json)<br>Warm paper, two ink colors and small opposing registration edges. | **Flowchart**<br><img width="260" alt="Riso Flowchart with blue outlines and red registration edges on warm paper" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/riso-flowchart.svg"> | **XY Chart**<br><img width="280" alt="Riso XY Chart with blue bars, a red line and condensed headings" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/riso-xychart.svg"> |
| [**Pop Art**](https://frankorz.com/merman/?theme-design=pop-art)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/crates/merman-render/assets/themes/pop-art.theme.json)<br>Poster colors, bold contours, dotted stock and hard ink offsets. | **Sequence**<br><img width="280" alt="Pop Art Sequence with yellow participant cards, magenta offsets and a dotted canvas" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/pop-art-sequence.svg"> | **Pie**<br><img width="280" alt="Pop Art Pie with vivid sectors and bold outlines on a dotted canvas" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/pop-art-pie.svg"> |
| [**Metro**](https://frankorz.com/merman/?theme-design=metro)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/playground/src/themes/recipes/metro.theme.json)<br>Midnight station panels, yellow signs and crisp route colors. | **Class**<br><img width="260" alt="Metro Class with light specification panels and yellow connectors on navy" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/metro-class.svg"> | **XY Chart**<br><img width="280" alt="Metro XY Chart with yellow bars and a cyan route line on a midnight canvas" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/metro-xychart.svg"> |
| [**Carbon Copy**](https://frankorz.com/merman/?theme-design=carbon-copy)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/crates/merman-render/assets/themes/carbon-copy.theme.json)<br>Ruled forms, monospaced records and a violet duplicate edge. | **Flowchart**<br><img width="260" alt="Carbon Copy Flowchart with violet backing edges and typewritten labels on ruled paper" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/carbon-copy-flowchart.svg"> | **Pie**<br><img width="280" alt="Carbon Copy Pie with muted archive colors and violet separators on ledger paper" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/carbon-copy-pie.svg"> |
| [**Signal**](https://frankorz.com/merman/?theme-design=signal)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/playground/src/themes/recipes/signal.theme.json)<br>Warning stripes, condensed labels and hard lower mounting edges. | **Sequence**<br><img width="280" alt="Signal Sequence with dark participant plates, yellow mounting edges and warning stripes" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/signal-sequence.svg"> | **XY Chart**<br><img width="280" alt="Signal XY Chart with yellow inspection bars, an orange line and industrial lettering" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/signal-xychart.svg"> |
| [**Field Notes**](https://frankorz.com/merman/?theme-design=field-notes)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/playground/src/themes/recipes/field-notes.theme.json)<br>Forest-ink cards, faint paper ruling and lifted annotation slips. | **Class**<br><img width="260" alt="Field Notes Class with dark green record cards and monospaced signatures on ruled paper" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/field-notes-class.svg"> | **Pie**<br><img width="280" alt="Field Notes Pie with botanical and earth colors on a ruled journal canvas" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/field-notes-pie.svg"> |
| [**Lacquer**](https://frankorz.com/merman/?theme-design=lacquer)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/playground/src/themes/recipes/lacquer.theme.json)<br>Deep wine panels, asymmetric gold rims and serif titles. | **Flowchart**<br><img width="260" alt="Lacquer Flowchart with dark wine panels and fine asymmetric gold rims" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/lacquer-flowchart.svg"> | **XY Chart**<br><img width="280" alt="Lacquer XY Chart with muted rose bars, a gold line and serif headings" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/lacquer-xychart.svg"> |
| [**Paper Cut**](https://frankorz.com/merman/?theme-design=paper-cut)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/crates/merman-render/assets/themes/paper-cut.theme.json)<br>Coral and teal paper edges with soft contact shadows. | **Sequence**<br><img width="280" alt="Paper Cut Sequence with coral and teal backing sheets beneath participant cards" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/paper-cut-sequence.svg"> | **Pie**<br><img width="280" alt="Paper Cut Pie with soft paper colors and crisp separators on a lightly patterned canvas" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/paper-cut-pie.svg"> |
| [**Aurora**](https://frankorz.com/merman/?theme-design=aurora)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/playground/src/themes/recipes/aurora.theme.json)<br>A gradient night canvas, curved light ribbons and scoped panel halos. | **Class**<br><img width="260" alt="Aurora Class with dark panels and pale text over mint and violet light ribbons" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/aurora-class.svg"> | **XY Chart**<br><img width="280" alt="Aurora XY Chart with mint bars and a violet line over a gradient night canvas" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/aurora-xychart.svg"> |
| [**Phosphor**](https://frankorz.com/merman/?theme-design=phosphor)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/playground/src/themes/recipes/phosphor.theme.json)<br>Equipment panels, scanlines and focused signal glow. | **Flowchart**<br><img width="260" alt="Phosphor Flowchart with dark equipment panels and glowing green connections" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/phosphor-flowchart.svg"> | **Pie**<br><img width="280" alt="Phosphor Pie with green and amber instrument colors on a scanlined dark canvas" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/phosphor-pie.svg"> |
| [**Letterpress**](https://frankorz.com/merman/?theme-design=letterpress)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/playground/src/themes/recipes/letterpress.theme.json)<br>Warm paper, serif typography and editorial contrast. | **Sequence**<br><img width="280" alt="Letterpress Sequence with warm paper, serif participant labels and restrained ink colors" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/letterpress-sequence.svg"> | **XY Chart**<br><img width="280" alt="Letterpress XY Chart with editorial typography and restrained red and blue series" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/letterpress-xychart.svg"> |
| [**Grove**](https://frankorz.com/merman/?theme-design=grove)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/playground/src/themes/recipes/grove.theme.json)<br>Ivory surfaces, soft corners and mineral colors. | **Class**<br><img width="260" alt="Grove Class with ivory cards, green outlines and clear dark labels" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/grove-class.svg"> | **Pie**<br><img width="280" alt="Grove Pie with green, ochre and mineral colors on an ivory canvas" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/grove-pie.svg"> |
| [**Atlas**](https://frankorz.com/merman/?theme-design=atlas)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/playground/src/themes/recipes/atlas.theme.json)<br>Cool surfaces, precise outlines and clear information hierarchy. | **Flowchart**<br><img width="260" alt="Atlas Flowchart with cool surfaces, blue outlines and restrained accents" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/atlas-flowchart.svg"> | **XY Chart**<br><img width="280" alt="Atlas XY Chart with blue bars and a teal line on a cool light canvas" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/atlas-xychart.svg"> |
| [**Nightfall**](https://frankorz.com/merman/?theme-design=nightfall)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/playground/src/themes/recipes/nightfall.theme.json)<br>Slate panels, soft contrast and quiet accents. | **Sequence**<br><img width="280" alt="Nightfall Sequence with slate participant panels and soft light labels" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/nightfall-sequence.svg"> | **Pie**<br><img width="280" alt="Nightfall Pie with muted blue, green and gold sectors on slate" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/nightfall-pie.svg"> |
| [**Blueprint**](https://frankorz.com/merman/?theme-design=blueprint)<br>[Theme JSON](https://github.com/Latias94/merman/blob/v0.10.0/playground/src/themes/recipes/blueprint.theme.json)<br>A drafting grid, technical annotations and precise cyan outlines. | **Class**<br><img width="260" alt="Blueprint Class with monospaced specifications and pale cyan outlines on a drafting grid" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/blueprint-class.svg"> | **XY Chart**<br><img width="280" alt="Blueprint XY Chart with cyan plotting marks and condensed technical labels on a drafting grid" src="https://raw.githubusercontent.com/Latias94/merman/v0.10.0-alpha.2/playground/src/themes/previews/blueprint-xychart.svg"> |

The designs combine real canvas patterns, gradients, typography, series palettes and supported effects. Riso suggests registration offsets rather than physical ink mixing; Paper Cut uses layered shadows rather than 3D geometry; Aurora's exterior halos do not blur the backdrop. Class and Pie use paint and typography where body effects are unsupported. Fonts are named, not embedded, and explicit source styles can change the result. These five-family SVG examples do not qualify every diagram or PNG/JPEG/PDF output; review the [tagged authoring limits](https://github.com/Latias94/merman/blob/v0.10.0-alpha.2/docs/rendering/custom-diagram-themes.md#standalone-explorations-and-example-scenes) and [theme coverage](docs/rendering/diagram-theme-coverage.md) when adapting them. [#279](https://github.com/Latias94/merman/pull/279)

### Fixes

- Pie and donut paths follow D3's default three-decimal precision and corrected near-full-circle arcs. Review SVG snapshots that compare path bytes.
- Brutalist hard shadows appear on supported Classic and Neo Flowchart shapes. Usecase preset arrowheads follow their connector colors.
- HTML-to-SVG text conversion preserves supported inline font sizes, weights and code fonts. Railroad, Cynefin and Wardley labels retain text that previously changed during sanitization.
- State labels containing HTML line breaks produce valid SVG. Theme reports distinguish empty or zero-sized text from label geometry that still consumes a font size. Resetting supported Pie text styles or Architecture group colors to their defaults no longer fails strict theme validation.
- Sequence theme backgrounds include the full lifeline when bottom participants are hidden, keeping visible lines inside the exported canvas.
- Flowchart source classes retain their priority over custom theme colors and fonts on matching nodes, containers and connectors. Supported source font sizes participate in label measurement as well as drawing.
- Markdown batch conversion uses `accDescr` as image alt text and preserves the diagram's accessibility title and description, including entities and CDATA, without substituting nested node descriptions. Thanks [@malte-laukoetter](https://github.com/malte-laukoetter) for the report. Related: [#276](https://github.com/Latias94/merman/issues/276).
- Playground preserves preview backgrounds during updates and renders source-declared themes correctly. Unavailable saved presets fall back to the Mermaid base theme with a notice.
- VS Code previews stay synchronized after rapid configuration changes, with improved cleanup after cancellation or timeouts. Editor integrations ignore Mermaid fences inside HTML comments; hand-drawn rendering and native export respond to cancellation during more of their work.
- Typst errors retain structured parse diagnostics and original source locations, including diagrams with frontmatter or non-ASCII text.

## [0.10.0-alpha.1] - 2026-11-02

Changes since [0.9.3](#093---2026-10-30); see [upgrade actions](#breaking-changes-and-upgrade-actions) before migrating. Use the [host installation guide](docs/release/PREBUILT_PRODUCTS.md) to choose a package and keep its wrapper and runtime artifacts on the same version.

### Diagram themes (alpha)

Apply reusable colors, typography, canvas backgrounds and supported effects through Rust, Web, native bindings, CLI or the Playground. Choose from 11 presets, including Brutalist, Ghibli, Spotless, Cyberpunk and editor-style light/dark palettes, or export a preset as editable JSON and share your customized recipe across integrations. Mermaid's built-in base theme and Merman styling are separate inputs that can be combined. [#178](https://github.com/Latias94/merman/pull/178), [#223](https://github.com/Latias94/merman/pull/223), [#253](https://github.com/Latias94/merman/pull/253)

| Brutalist · Flowchart | Ghibli · Pie |
| --- | --- |
| ![Brutalist Flowchart with bold outlines, accent colors and hard shadows](https://raw.githubusercontent.com/Latias94/merman/v0.10.0/docs/rendering/theme-gallery/brutalist.png) | ![Ghibli Pie with warm paper, muted slices and distinct text sizes](https://raw.githubusercontent.com/Latias94/merman/v0.10.0/docs/rendering/theme-gallery/ghibli.png) |

These are native PNG exports. The [archived six-theme gallery (`v0.10.0`)](https://github.com/Latias94/merman/blob/v0.10.0/docs/rendering/theme-gallery/README.md) includes sources, settings and reproduction commands for Flowchart, Pie, Sequence, Class and XY Chart. Brutalist, Spotless, Cyberpunk and Ghibli adapt visual designs from [Modern Mermaid by gotoailab](https://github.com/gotoailab/modern_mermaid); thanks to the Modern Mermaid Team. The gallery retains the design references and MIT notice.

In the Playground, the theme picker shows the current diagram's design scope and settings guidance. Preview Merman styling, the Mermaid base theme, fonts and suggested settings together before **Apply**; **Cancel** discards those appearance drafts. Import/export shares a standalone recipe, while a workspace link includes the applied source and settings. [#223](https://github.com/Latias94/merman/pull/223), [#234](https://github.com/Latias94/merman/pull/234), [#253](https://github.com/Latias94/merman/pull/253)

Try the gallery scenes with a matching CLI, from the repository root:

```text
merman-cli render docs/rendering/theme-gallery/ghibli.mmd --theme-preset ghibli -o ghibli.svg
merman-cli render docs/rendering/theme-gallery/brutalist.mmd --theme-preset brutalist --config-file docs/rendering/theme-gallery/brutalist.config.json -o brutalist.svg
```

In an SVG-capable Web build:

```ts
import { initMerman, renderSvgResult } from "@mermanjs/web";

await initMerman();
const source = `pie title Market Share
    "Company A": 35
    "Company B": 25
    "Others": 40
`;
const { svg, metadata } = renderSvgResult(source, {
  theme: { preset: "ghibli" },
});
```

For Mermaid's built-in dark theme, use `site_config: { theme: "dark" }`. For Rust, run the maintained example with `cargo run --locked -p merman --features svg --example theme_preset > themed.svg`. The [theme guide](docs/rendering/custom-diagram-themes.md) covers customization and how source/configuration overrides interact with a recipe.

Presets and JSON authoring remain alpha. The installed catalog distinguishes dedicated designs, shared base styling and unreviewed families; actual support depends on your diagram and output. Brutalist's hard shadows require supported Classic Flowchart shapes, as selected explicitly by the example configuration. Fonts resolve on the host. CLI warns about partial application; use `--theme-file theme.json` for your own recipe, `--theme-report report.json` for render details, or `--theme-portability require-portable` to reject output that cannot meet the strict policy.

### Reuse parsed diagrams

Parse once and produce multiple outputs with Rust `Renderer::prepare_source` / `render_prepared` or Web `prepareSource`. A snapshot retains source, configuration and theme; each output receives fresh cancellation and resource checks. For example, after Web initialization, render SVG and query painted edge geometry from the same parsed source: [#224](https://github.com/Latias94/merman/pull/224)

```ts
import { prepareSource } from "@mermanjs/web";

const prepared = prepareSource("flowchart LR\nA[Start] --> B[Done]");
try {
  const svg = prepared.renderSvg();
  const edges = prepared.edgeGeometryJson();
} finally {
  prepared.dispose();
}
```

For an interactive page, Web `mountDiagram` manages redraws, resizing and cleanup while retaining the last successful diagram if an update fails. Select browser text measurement when layout must match the page's fonts, and opt into `layout.adaptation: "fit-width"` for responsive Kanban columns. See the [Web lifecycle examples](platforms/web/README.md#maintain-a-mounted-diagram) and [Rust migration](docs/migrations/render-reuse-host-integration.md).

### Host integration changes

All five Web packages export a matching `./wasm` asset for bundler or self-hosted loading. Full/render retain their existing math support.

The alpha's prebuilt Apple, Android, Python, Flutter, native Node and Node-WASM products add SVG formula rendering, together with the integration improvements below. Use the [host installation guide](docs/release/PREBUILT_PRODUCTS.md) for matching prebuilt versions or source-build instructions. Output codecs and host font services remain separate capabilities. [#265](https://github.com/Latias94/merman/pull/265), [#266](https://github.com/Latias94/merman/pull/266)

| Host | Integration change |
| --- | --- |
| Swift / Apple | A complete local SwiftPM ZIP includes the facade, resources and XCFramework. A thin remote package pins the binary URL and checksum; URL-based installation requires a hosted package repository and tag. |
| Android | A versioned Maven repository archive supports local Gradle resolution. The signed Central bundle remains a separate publication handoff. |
| Python | Wheel targets expand to macOS ARM64/x86-64, GNU Linux ARM64/x86-64 and Windows x86-64. The Linux baseline is manylinux 2.28; supported wheel installs need no Rust compiler. |
| Flutter / native Dart | A thin Dart package downloads and verifies only the selected native target during the build. Local assets, mirrors and offline builds have explicit options. Flutter apps require `3.47.7+`; native Dart retains `3.10+`. |
| Node | Native optional packages add GNU and musl Linux ARM64. Root-package installation selects the matching native package; Node-WASM remains an explicit alternative. |

### Lighter Rust embedding

Use `merman-model` for typed diagram data without source parsers, and select ASCII, rendering or SVG export independently. Applications processing Mermaid source retain the `merman` facade or `merman-core`; semantic-only analysis can omit presentation and fix generation. Direct model consumers receive typed validation errors for malformed containment or invalid geometry. See the [package selection guide](docs/migrations/model-source-boundaries.md#choose-the-packages-your-application-consumes). [#241](https://github.com/Latias94/merman/pull/241), [#258](https://github.com/Latias94/merman/pull/258), [#259](https://github.com/Latias94/merman/pull/259)

### Other changes

- Raise the Markdown parser minimum to `pulldown-cmark 0.13.6`, which fixes [RUSTSEC-2026-0433](https://rustsec.org/advisories/RUSTSEC-2026-0433.html). Merman's existing Markdown entrypoints do not enable the affected Wikilinks option.
- Target Mermaid 12.2.0. Mindmap adds `mindmap.colorBy: depth` and updated circle/label sizing; Swimlane updates source ordering and title/edge placement; Agentflow self-loops and Usecase labels/markers follow the updated upstream geometry. Review SVG snapshots for these families after upgrading. [#196](https://github.com/Latias94/merman/pull/196)
- Re-export the Rustdoc attribute through an intermediary crate using `crate_path`, with both `merman` and `__render_doc` re-exported. See the [facade example](crates/merman-rustdoc/README.md#re-exporting-the-attribute). [#258](https://github.com/Latias94/merman/pull/258)
- Install CLI releases in CI through the repository setup Action, or build with the GNU container tooling and Arch source recipe. The [CLI distribution guide](docs/release/CLI.md) distinguishes these routes from public container/package registries awaiting rollout. [#195](https://github.com/Latias94/merman/pull/195)

### Breaking changes and upgrade actions

- **Themes and binding options:** replace presentation-profile inputs with the top-level `theme` preset-or-spec group in Options JSON schema `3`; use `raster.matte` and `pdf.page_paint` for export backgrounds. In Rust, compile a `DiagramTheme` and attach it with `RenderRequest::with_theme(...)`. Replace presentation-catalog discovery with your binding's theme catalog. Web/WASM transport API advances from `5` to `8`; update wrappers, JavaScript glue and native/WASM artifacts together even where a transport version is unchanged. See the [theme guide](docs/rendering/custom-diagram-themes.md) and [options reference](docs/bindings/OPTIONS_JSON.md). [#178](https://github.com/Latias94/merman/pull/178), [#241](https://github.com/Latias94/merman/pull/241)
- **Rust imports and render handoffs:** move family types to `merman_model::families` or `merman::model::families`. Use `SemanticParser` for canonical parsing, `MermaidEngine` with `SourcePresentationConfig` for full source processing, and `PresentationDiagram` for low-level graphical consumers. Update removed wrappers and select `editor-facts`, `presentation` and `compat-json` as needed using the [model/source migration](docs/migrations/model-source-boundaries.md) and [prepared-rendering guide](docs/migrations/render-reuse-host-integration.md). [#258](https://github.com/Latias94/merman/pull/258)
- **Rust math features:** source defaults and `complete-svg` / `complete-svg-elk` on `merman` and `merman-rustdoc` require explicit `math`, for example `features = ["complete-svg-elk", "math"]`. Source-built CLI users add `--features math`. Official CLI archives and Web full/render products include it. [#241](https://github.com/Latias94/merman/pull/241), [#266](https://github.com/Latias94/merman/pull/266)
- **Rust fix generation:** enable `fixes` and request `FixGeneration::Generate` when your application needs edits; the default is now `Omit`, including in a fixes-capable build. Custom hosts must declare the `fixes` capability. CLI fix and LSP code actions retain requested fixes. See the [fix-generation migration](docs/migrations/model-source-boundaries.md#request-fixes-explicitly). [#258](https://github.com/Latias94/merman/pull/258)
- **Font discovery in Rust exports:** `merman-export` codec features no longer enable system font discovery implicitly. Select `system-fonts` or supply `NativeFontContext::from_font_bytes(...)`; `bundled-fonts` provides an optional Cousine fallback. SVG viewers still need matching fonts. See the [font guide](docs/bindings/HOST_TEXT_MEASUREMENT.md).
- **Custom text measurers:** handle the new `html-line-height` operation (`22`) with a `length` result, or leave it unhandled to use fallback measurement. Rust exhaustive matches need an `HtmlLineHeight` arm. Protocol `1` is unchanged; see the [callback contract](docs/bindings/HOST_TEXT_MEASUREMENT.md#text-measurement-protocol-summary). [#249](https://github.com/Latias94/merman/pull/249)
- **Edge geometry limits:** replace operation-local `max_svg_bytes` with `max_geometry_json_bytes` on `edge-geometry-json`. SVG-element and native SVG-backend overrides are rejected for this operation; the geometry payload remains schema `1`. See the [resource migration](docs/migrations/render-reuse-host-integration.md#migrate-edge-geometry-budgets). [#224](https://github.com/Latias94/merman/pull/224)
- **Constrained formulas:** constrained resource policy rejects formulas even when math is compiled. Handle the rejection or select an appropriate interactive/trusted policy for permitted workloads with host execution and memory limits. The `0.9.x` maintenance behavior is unchanged. See the [SDK policy guidance](distribution/sdk/README.md#native-c-sdk). [#178](https://github.com/Latias94/merman/pull/178)

### Contributors

Thanks [@Latias94](https://github.com/Latias94) for the implementation and [@nerzhulart](https://github.com/nerzhulart) for the font and host-theme reports.

## [0.9.3] - 2026-10-30

This release adds native C and WASI SDKs and improves diagram text and native exports on the Mermaid 12.1.0 line. Review SVG and image/PDF snapshots after upgrading.

### Added

- Embed Merman without a browser or JavaScript runtime using prebuilt native C libraries or a `wasm32-wasip1` WASI module. Choose `standard` without formulas or ELK, `math` with formulas but no ELK, or `full` with both. SDKs include capability catalogs, license notices, checksums, and C/C++, Go/wazero, or Python/wasmtime examples. WASI supports SVG and PNG output. See the [SDK guide](distribution/sdk/README.md) for targets and integration. [#241](https://github.com/Latias94/merman/pull/241), [#245](https://github.com/Latias94/merman/pull/245), [issue #243](https://github.com/Latias94/merman/issues/243)
- Supply font bytes to native C and WASI engines for matching text layout and image painting. Add fonts for CJK or emoji beyond the bundled Cousine fallback; SVG viewers also need matching fonts installed. [#245](https://github.com/Latias94/merman/pull/245)
- Use loaded Iconify packs with Web `createRenderSession({ iconPacks })` and Node `createNodeEngine({ iconPacks })`. Icons are scoped to each engine; the application controls loading. [#247](https://github.com/Latias94/merman/pull/247)

### Changed

- CLI Mermaid-to-PNG/JPEG/PDF exports now use the same fonts for text layout and painting by default when built with `system-fonts`. This reduces clipping but can change wrapping, dimensions, and snapshots. Native measurement rejects `--css-file` and `themeCSS`; use `--font-measurement deterministic` without font sources to retain previous layout estimates and CSS support. Painting may still discover system fonts. SVG and library/binding defaults are unchanged. See the [CLI font guide](crates/merman-cli/README.md#explicit-fonts). [#255](https://github.com/Latias94/merman/pull/255)
- CLI `capabilities --json` distinguishes SVG and PNG/JPEG/PDF font defaults. Integrations reading `native_fonts.default_policy_scope` must accept `mermaid-svg-input` and use `encoded_output_defaults` for image/PDF output. [#255](https://github.com/Latias94/merman/pull/255)

### Fixed

- Restore Neo shadows in Sequence diagrams and GitGraph tag backgrounds, keep Sequence note frames visible in native exports, and prevent Sequence boxes from clipping at the diagram edges. [#255](https://github.com/Latias94/merman/pull/255)
- Prevent clipped labels and misplaced titles by measuring fonts, styles, whitespace, and visible text consistently across diagram families. Browser text measurement also handles zero and subpixel sizes correctly. [#247](https://github.com/Latias94/merman/pull/247), [#250](https://github.com/Latias94/merman/pull/250)
- Preserve literal text and escaped characters in HTML/SVG labels, fix invalid Class-note XML, and display Kanban line breaks correctly. See the [archived before/after examples (`v0.10.0`)](https://github.com/Latias94/merman/blob/v0.10.0/docs/assets/text-stages/README.md). [#247](https://github.com/Latias94/merman/pull/247), [#250](https://github.com/Latias94/merman/pull/250)
- Fix missing or clipped formula glyphs and fraction bars in native PNG/JPEG/PDF exports, including Sequence placement. Native formula output rejects caller-supplied CSS that cannot be preserved; remove that CSS or use SVG for browser rendering. [#245](https://github.com/Latias94/merman/pull/245), [#247](https://github.com/Latias94/merman/pull/247), [#250](https://github.com/Latias94/merman/pull/250)
- Keep wrapped Swimlane edge labels complete in native SVG and PNG output. [#245](https://github.com/Latias94/merman/pull/245), [issue #242](https://github.com/Latias94/merman/issues/242)
- Honor configured Gantt tick intervals, Mindmap root padding/width and resolved layout, and Sequence numbering, participant visibility, and note alignment. [#252](https://github.com/Latias94/merman/pull/252)
- Apply Mermaid 12.1.0 init-directive overrides consistently. When combining directives, replace legacy `config` with explicit configuration namespaces or frontmatter. [#252](https://github.com/Latias94/merman/pull/252)
- Preserve `%` in Flowchart node IDs and parse header directions correctly. Separate the header direction from the diagram body with a newline or semicolon; malformed inline headers now fail strict parsing. [#241](https://github.com/Latias94/merman/pull/241)
- Accept brackets in YAML frontmatter comments and block text without false nesting-limit errors. [#251](https://github.com/Latias94/merman/pull/251)
- Return `Error::OperationCancelled` when a custom parser is cancelled, including in lenient mode, instead of rendering an error diagram. [#252](https://github.com/Latias94/merman/pull/252)

### Security

- Update DOMPurify to 3.4.17 and Tokio to 1.54.1, and refresh affected JavaScript dependency locks. The [dependency policy](docs/DEPENDENCY_POLICY.md) records retained compatibility exceptions. [#245](https://github.com/Latias94/merman/pull/245), [#247](https://github.com/Latias94/merman/pull/247)

### Contributors

Thanks [@Latias94](https://github.com/Latias94) for the implementation and maintenance backports, [@nerzhulart](https://github.com/nerzhulart) for the Swimlane report, and [@mrueg](https://github.com/mrueg) for the WASI integration request.

## [0.9.2] - 2026-10-22

### Fixed

- Native exports exclude symbolic and pictorial fonts from implicit generic/default font selection, preventing Latin text from rendering as Greek or symbol glyphs. Explicitly named symbol fonts remain available. [#235](https://github.com/Latias94/merman/pull/235), [issue #228](https://github.com/Latias94/merman/issues/228)
- Filled C4 boundaries no longer cover their children. Host themes also reach boundary labels, relationships, and arrowheads while explicit configuration and relationship styles retain priority. [#235](https://github.com/Latias94/merman/pull/235), [issue #229](https://github.com/Latias94/merman/issues/229)
- Wardley host themes reach anchor labels, component surfaces, and structural lines while preserving explicit colors and evolved-component styling. [#235](https://github.com/Latias94/merman/pull/235), [issue #230](https://github.com/Latias94/merman/issues/230)
- ZenUML host themes consistently style the frame, participants, messages, lifelines, notes, groups, activations, and text. Explicit ZenUML settings retain priority, and layout uses the same typography as the rendered labels. [#235](https://github.com/Latias94/merman/pull/235), [issue #231](https://github.com/Latias94/merman/issues/231)
- Explicit site or source theme selections preserve the selected Mermaid theme's complete derived palette instead of mixing it with host-derived colors. Independent host fonts remain available, and host roles fill only values missing from the selected theme. This fixes ER, Quadrant, and Timeline color combinations under host themes. [#235](https://github.com/Latias94/merman/pull/235), [issue #232](https://github.com/Latias94/merman/issues/232)
- Restrict look-based SVG selectors to supported looks; unsupported values use the normal fallback. [#235](https://github.com/Latias94/merman/pull/235)
- Drop rejected Block inline CSS declarations instead of copying them into SVG, preserving valid sibling declarations. [#235](https://github.com/Latias94/merman/pull/235)
- Validate Requirement source CSS while preserving declaration order, quoted values, and `!important` handling. [#235](https://github.com/Latias94/merman/pull/235)
- Repeated Flowchart `classDef` declarations retain earlier properties and apply later overrides in source order. [#227](https://github.com/Latias94/merman/pull/227), [#237](https://github.com/Latias94/merman/pull/237)
- Unsupported Flowchart Unicode characters produce whole-character error spans and allow lexing to continue on valid UTF-8 boundaries. [#178](https://github.com/Latias94/merman/pull/178), [#237](https://github.com/Latias94/merman/pull/237)
- Malformed Pie and Info headers fail consistently across semantic, render, and editor parsing, retaining source spans and recovery facts; lenient parsing produces the normal error diagram. Empty XYChart sources use the same configured default model through each entrypoint. [#227](https://github.com/Latias94/merman/pull/227), [#237](https://github.com/Latias94/merman/pull/237)
- SVG CSS cleanup rejects unterminated strings, comments, and URLs while preserving safe neighboring declarations, so finalized output is stable when checked again. [#227](https://github.com/Latias94/merman/pull/227), [#237](https://github.com/Latias94/merman/pull/237)
- Building Python wheels respects Cargo's configured target directory, including `CARGO_TARGET_DIR`, when locating both the native library and UniFFI metadata. [#178](https://github.com/Latias94/merman/pull/178), [#237](https://github.com/Latias94/merman/pull/237)
- Workspace crate publishing checks the current Typst plugin with its examples; the independently versioned Typst wrapper retains its own version-pinned test gate. [#210](https://github.com/Latias94/merman/pull/210), [#237](https://github.com/Latias94/merman/pull/237)
- Incremental Tree-sitter fuzz checks handle tolerant recovery trees using geometry checks and inverse-edit restoration instead of requiring every edited tree to match a fresh parse. Regression seeds retain their exact bytes across platforms. [#227](https://github.com/Latias94/merman/pull/227), [#237](https://github.com/Latias94/merman/pull/237)

These fixes can change SVG and exported image/PDF snapshots. Malformed Pie/Info headers now follow the normal strict-failure/lenient-error path. Review regenerated output and handle those parse failures; the existing Presentation API and Options JSON schema 2 remain the integration contract.

### Security

- Update the locked certificate dependencies to `rustls-webpki 0.103.16` and `webpki-root-certs 1.0.10`, rejecting certificate paths through distrusted emSign intermediates. [#235](https://github.com/Latias94/merman/pull/235), [RUSTSEC-2026-0382](https://rustsec.org/advisories/RUSTSEC-2026-0382.html), [RUSTSEC-2026-0383](https://rustsec.org/advisories/RUSTSEC-2026-0383.html)

### Changed

- Refresh compatible Rust dependency locks, including AWS-LC, platform certificate loading, and Ratex, while retaining the pinned math, Tree-sitter, NAPI, and export-stack compatibility boundaries. [#237](https://github.com/Latias94/merman/pull/237)

### Contributors

Thanks [@Latias94](https://github.com/Latias94) for the fixes and maintenance backports, and [@nerzhulart](https://github.com/nerzhulart) for reporting issues #228-232.

## [0.9.1] - 2026-10-18

- Reuse prepared ER text geometry during SVG emission and isolate native font measurement state for each render. Large ER diagrams no longer fail with misleading entity-size errors or consume a previous render's measurement budget. The default budget is now 16,384 uncached shaping probes; `--font-max-measurements COUNT` configures it independently of render resource profiles, and exhaustion errors explain how to retry. Thanks [@000Janela000](https://github.com/000Janela000) for the report. [#209](https://github.com/Latias94/merman/pull/209), [issue #207](https://github.com/Latias94/merman/issues/207)
- Ensure Class, Sequence, and State lexers always make progress and observe cancellation while skipping input, including empty Sequence comments and malformed declarations.
- Update the locked `rustls` dependency to 0.23.46 and refresh generated legal materials.
- Shorten repository paths and enforce a Windows checkout path budget for Git dependencies.
- Resvg-safe HTML label fallbacks preserve their SVG transform and paint context, including rotated Swimlane titles in PNG, JPEG, and PDF exports. [#200](https://github.com/Latias94/merman/issues/200)
- Scope generated HTML label IDs to the diagram root so multiple diagrams can share a document.

## [0.9.0] - 2026-10-12

For required upgrade actions, see the [0.8.0 to 0.9.0 upgrade guide](docs/release/V080_TO_V090_UPGRADE_GUIDE.md). Typst users can also read the [0.5.0 package changelog](distribution/typst/merman/CHANGELOG.md); that package has its own release version.

### Breaking changes

- Rust semantic and layout JSON now use `ManagedSemanticJson`. Direct State, Block, Treemap, and Ishikawa model consumers must update traversal and serialization; use `compatibility_json()` for Mermaid-shaped output. The [archived model migration reference (`v0.10.0`)](https://github.com/Latias94/merman/blob/v0.10.0/docs/migrations/deep-diagram-lifecycle.md) lists replacements. [#191](https://github.com/Latias94/merman/pull/191)
- Custom text-measurement callbacks must handle decoded HTML line-width probes as `CanvasMeasureTextWidth` in the `Wrap` phase, returning a length, plus signed Y-offset operations 19–21. Update exhaustive handlers and paired wrappers/artifacts; protocol version numbers are unchanged. See [host measurement](docs/bindings/HOST_TEXT_MEASUREMENT.md). [#192](https://github.com/Latias94/merman/pull/192), [#193](https://github.com/Latias94/merman/pull/193)
- Core SVG and native CLI SVG output now have a transparent background. Set `SvgOutputPolicy.root_background_color` or CLI `--background white` for an opaque canvas; `mmdc` retains its white default. [#180](https://github.com/Latias94/merman/pull/180)
- Native CLI `render -e` and `batch -e` format aliases are removed as scheduled by 0.8.x. Replace them with `-f` or `--format`; `merman-cli mmdc -e/--outputFormat` remains supported. [#194](https://github.com/Latias94/merman/pull/194)

### Added

- CLI can measure labels with supplied fonts (`--font-file` / `--font-dir`; Rust: `native-fonts`). Use this when long labels must wrap and fit the font used in your document. Two small Windows SVG probes with warm caches added about 2–7 ms per call; defaults remain deterministic. SVG viewers need matching fonts. See the [font guide](crates/merman-cli/README.md#explicit-fonts). [#193](https://github.com/Latias94/merman/pull/193)
- `edge-geometry-json` exposes the final clipped edge points and rendered label centers for Flowchart, Swimlane, and Agentflow. Integrations can use this structured result instead of recovering positions from SVG; `layout-json` continues to report pre-paint coordinates. Thanks [@isaced](https://github.com/isaced) for the contribution. [#174](https://github.com/Latias94/merman/pull/174), [#177](https://github.com/Latias94/merman/pull/177)
- ASCII/Unicode node padding accepts independent horizontal and vertical settings, including zero, for Flowchart, Swimlane, and State. Use `--ascii-node-padding-x` / `--ascii-node-padding-y` or the corresponding binding options; graph spacing is separate. [#188](https://github.com/Latias94/merman/pull/188)

### Changed

- Typst package `@preview/merman:0.5.0` bundles Merman 0.9.0. Existing rendering functions, plugin ABI 2, and minimum Typst 0.15.0 remain compatible with 0.4.0. Review wrapping and transparent-background changes before accepting new document snapshots. [#194](https://github.com/Latias94/merman/pull/194)
- CLI package-manager updates select stable Merman releases; independent grammar releases no longer take over GitHub's Latest workspace release. [#171](https://github.com/Latias94/merman/pull/171)
- Editor integrations use Tree-sitter 0.27.1 and grammar 0.3.1; the language adapter uses a compatible 0.1.9 requirement. Runtime dependencies and build tools are refreshed with documented [compatibility exceptions](docs/DEPENDENCY_POLICY.md). [#194](https://github.com/Latias94/merman/pull/194)

### Fixed

- Playground loading and failed-load messages are centered within their panels, including while the editor module loads. [#194](https://github.com/Latias94/merman/pull/194)
- Long paths and words in HTML labels now wrap after hyphens and at supported Unicode break opportunities instead of overflowing their nodes. Preserved newlines, non-breaking spaces, and soft hyphens behave consistently between layout and exported SVG, including Typst and image/PDF output. Thanks [@kossoy](https://github.com/kossoy) for the report. [#192](https://github.com/Latias94/merman/pull/192), [#193](https://github.com/Latias94/merman/pull/193), [issue #190](https://github.com/Latias94/merman/issues/190)
- Markdown code spans and escaped markup now follow each diagram’s label rules. XHTML labels preserve literal angle brackets; Flowchart HTML labels follow Mermaid’s raw-token handling. Review snapshots containing code or escaped tags. [#193](https://github.com/Latias94/merman/pull/193)
- Deeply nested diagrams are handled safely through parsing, cloning, maintained JSON export, and cleanup, including errors and cancellation. Existing resource limits still apply. [#191](https://github.com/Latias94/merman/pull/191)
- ASCII/Unicode output keeps loop-back arrows attached, transition and Sequence labels separate, and adjacent subgraph borders closed. The reported rejoining Flowchart branches no longer fail with `independent endpoint marker berth exhausted`. See the [before/after examples](docs/assets/ascii-geometry-issues-183-187/README.md). Thanks [@kylesnowschwartz](https://github.com/kylesnowschwartz) for the reports. [#179](https://github.com/Latias94/merman/pull/179), [#188](https://github.com/Latias94/merman/pull/188), [issue #189](https://github.com/Latias94/merman/issues/189)
- Hollow Class and ER relationship markers stay hollow in resvg-safe SVG, Typst documents, and native image/PDF exports. Thanks [@glowcouch](https://github.com/glowcouch) for the report. [#182](https://github.com/Latias94/merman/pull/182), [issue #181](https://github.com/Latias94/merman/issues/181)
- Block diagrams retain later style, class, and type updates; repeated composite declarations preserve their first child list and columns. [#191](https://github.com/Latias94/merman/pull/191)

### Security

- Updated Playground math-rendering and source-map dependencies to resolve the audited vulnerable versions. [#169](https://github.com/Latias94/merman/pull/169), [#194](https://github.com/Latias94/merman/pull/194)

## [0.8.0] - 2026-10-06

`0.8.0` summarizes changes since **0.7.0 (2026-06-09)**, including seven alphas, and targets Mermaid `12.1.0`. Rust crates and CLI/LSP archives are published; other package channels publish independently. Start with the upgrade path and three checks below, then read the sections relevant to your integration.

### Choose your upgrade path

| Your integration | Start here |
| --- | --- |
| Upgrading directly from stable 0.7.0 | [Stable upgrade guide](docs/release/V070_TO_V080_UPGRADE_GUIDE.md); it consolidates the required actions without seven separate migrations. |
| Rust parser, renderer, or editor host | [Rust embedding guide](docs/rendering/RUST_EMBEDDING.md) and [feature selection](docs/FEATURES.md), including a Zed-style family allowlist. |
| Already using alpha.7 | [Archived Alpha.7-to-0.8.0 guide (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA7_TO_0_8_0_UPGRADE_GUIDE.md) for the remaining changes, including low-level ELK initializers. |
| Earlier alpha, browser, or native SDK | [Versioned upgrade index](docs/release/README.md) and the [package-specific contracts](docs/release/V070_TO_V080_UPGRADE_GUIDE.md#bindings-and-package-channels). |

Published alpha sections below remain historical records. Their intermediate feature names, APIs, measurements, and publication status do not override the stable release's contracts below.

### First things to check

- **Rust dependencies:** defaults now include SVG and ELK. For a copyable dependency declaration that excludes compiled ELK, see [Cargo features](docs/FEATURES.md); choosing Dagre at runtime does not remove ELK from the build.
- **Rendering and presentation:** replace legacy renderer calls with typed requests; Mermaid 12 changes layout and appearance defaults. Review [breaking changes](#breaking-changes) and [presentation migration](docs/release/V070_TO_V080_UPGRADE_GUIDE.md#presentation-and-snapshots) before accepting new snapshots.
- **Distributed packages:** browser/native bindings and protocol schemas require matching artifacts, and their channels publish independently. Check the [package migration table](docs/release/V070_TO_V080_UPGRADE_GUIDE.md#bindings-and-package-channels) and the owning registry before upgrading.

### Breaking changes

- **Rust dependencies and diagram selection:** `merman` now defaults to `all-diagrams + complete-svg-elk` (SVG, Cytoscape, ELK, math). Parser-only or no-ELK consumers must disable defaults and explicitly select `all-diagrams` or required `diagram-*` families; output and layout features do **not** select languages. Replace `render` with `svg`, `raster` with `png` / `jpeg` / `pdf`, and `ratex-math` with `math`. Remove the obsolete `large-features`, `full`, `tiny`, and `core-full` presets. Family-owned model types and enum variants are conditional; see the [feature recipes](docs/FEATURES.md). [#149](https://github.com/Latias94/merman/pull/149)
- **Rendering and export APIs:** migrate `HeadlessRenderer`, `HeadlessAsciiRenderer`, source-to-output convenience methods, and prerelease root `render_svg*` helpers to `Renderer`, typed `RenderRequest` / `RenderTarget` values, `SemanticArtifact`, and caller-owned `OperationControl`. CPU-bound rendering no longer has an `async fn` wrapper; hosts own scheduling and cancellation. Keep engine configuration reusable and output settings request-local, and preserve sealed SVG/export artifacts until their documented byte boundary. See the [embedding recipe](docs/rendering/RUST_EMBEDDING.md) and [archived symbol mapping (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/UNRELEASED_UPGRADE_GUIDE.md). [#62](https://github.com/Latias94/merman/pull/62)
- **Layout, theme, and SVG snapshots:** the Mermaid baseline moves from `11.15.0` to `12.1.0`. Flowchart, State, Class, ER, Requirement, Usecase, and Agentflow default to ELK when compiled; supported families also adopt Redux/Neo presentation. Replace family-local `defaultRenderer` with top-level `layout`. Explicit Dagre/default/classic settings retain those choices, not historical pixels or SVG bytes. Review geometry, IDs, DOM selectors, and fonts. [#112](https://github.com/Latias94/merman/pull/112) [#154](https://github.com/Latias94/merman/pull/154)
- **ELK in default source builds:** default facade, CLI, and Rustdoc builds now include the EPL-2.0 `merman-elk-layered` implementation; Merman's MIT OR Apache-2.0 license is unchanged. To omit it, disable defaults and select families plus `complete-svg` or narrower features as shown in the [capability guide](https://github.com/Latias94/merman/blob/v0.8.0/docs/FEATURES.md#basic-svg-without-optional-engines). Runtime Dagre selection cannot remove compiled ELK; check feature unification and [artifact notices](THIRD_PARTY_NOTICES.md). [#154](https://github.com/Latias94/merman/pull/154)
- **Fonts, dates, and runtime policy:** vendored font metrics are removed in favor of font-agnostic deterministic measurement or an explicit host callback. Replace public Chrono values with `merman::time::{CivilDate, CivilDateTime, UtcOffset, OffsetDateTime}`, including `Engine::with_fixed_today` inputs. The Rust runtime defaults to deterministic values; hosts needing current time, local time zones, or randomness must both compile the relevant `system-*` adapters and select the runtime policy. See the [stable migration steps](docs/release/V070_TO_V080_UPGRADE_GUIDE.md#rust-applications). [#37](https://github.com/Latias94/merman/pull/37)
- **CLI scripts:** use explicit `render`, `batch`, or `mmdc` workflows. Root `-i/-o` calls remain permanent hidden `mmdc` aliases; native `render` / `batch` use `-f/--format`, with deprecated `-e` aliases warning during 0.8.x and scheduled for removal in 0.9.0. Stdout contains requested output bytes and diagnostics use stderr. Exit codes distinguish invalid input/config/output (`2`), direct I/O failures (`3`), and runtime/render failures (`1`); broken stdout pipes succeed. Network icon loading requires `--allow-network`, even though network support remains compiled by default. [#19](https://github.com/Latias94/merman/pull/19)
- **Structured and editor consumers:** update analysis facts and config-schema consumers to version `2`, CLI contract consumers to `5`, and ASCII report consumers to `3`. ASCII reports distinguish requested/effective layouts, output encoding, semantic coverage, and structured-text fallback. Editor hosts use immutable parser-backed snapshots and Tree-sitter-owned syntax highlighting, while retaining document storage, revisions, and scheduling. See the [contract table](docs/release/V070_TO_V080_UPGRADE_GUIDE.md#bindings-and-package-channels); these version numbers identify different contracts. [#61](https://github.com/Latias94/merman/pull/61) [#73](https://github.com/Latias94/merman/pull/73) [#88](https://github.com/Latias94/merman/pull/88) [#102](https://github.com/Latias94/merman/pull/102) [#134](https://github.com/Latias94/merman/pull/134)
- **Web and native SDKs:** replace browser capability subpaths / raw `pkg/**` imports with standalone `@mermanjs/web*` packages and use the explicit self-contained or navigable DOM-admission API when mounting SVG manually. Upgrade wrappers and artifacts together: C/Flutter use ABI `3`, Apple/Python UniFFI API `7`, Android direct JNI transport API `2`, and Web/WASM transport API `5`. Apple replaces hand-written C bindings with generated UniFFI; Android replaces the C-forwarding JNI bridge; Flutter moves to Native Assets with Dart 3.10 / Flutter 3.38 minimums. Options JSON uses schema `2`. Consult the [package migration table](docs/release/V070_TO_V080_UPGRADE_GUIDE.md#bindings-and-package-channels) for API replacements and capability differences.
- **Direct implementation-crate consumers:** update public model fields, exhaustive matches, and low-level layout constructors rather than relying on facade migrations alone. ELK edges retain terminal identities and multiple labels; the [archived alpha.7-to-0.8.0 guide (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA7_TO_0_8_0_UPGRADE_GUIDE.md#update-direct-low-level-elk-rust-consumers) lists the final initializer changes. Custom artifact-recipe readers must adopt schema `2` of `artifact-profiles-v2.json`, including logical parser IDs in `expected.diagram_families`. [#149](https://github.com/Latias94/merman/pull/149)

### Added

- Added diagram support across the release line for Cynefin, Railroad dialects, Swimlane, Wardley, Agentflow, and Usecase, alongside the newer Mermaid shapes and syntax. Agentflow and Usecase originate in Mermaid 12.0.0; Agentflow remains beta syntax and neither has ASCII output. Parser, SVG, ASCII, and editor support are separate contracts; use the installed runtime catalog rather than a single family count. [#21](https://github.com/Latias94/merman/pull/21) [#23](https://github.com/Latias94/merman/pull/23) [#24](https://github.com/Latias94/merman/pull/24) [#40](https://github.com/Latias94/merman/pull/40) [#45](https://github.com/Latias94/merman/pull/45) [#154](https://github.com/Latias94/merman/pull/154)
- Added **`merman-analysis`** for render-free diagnostics/lint and Markdown/MDX analysis, **`merman-editor-core`** for protocol-independent editor behavior, and **`merman-lsp`** for a ready-to-run server. Native and browser editor paths use the independently versioned Tree-sitter grammar for incremental highlighting. The VS Code integration adds previews, source actions, navigation, rename, and export. [#20](https://github.com/Latias94/merman/pull/20) [#26](https://github.com/Latias94/merman/pull/26) [#73](https://github.com/Latias94/merman/pull/73)
- Added **`merman-export`** for resource-bounded PNG, JPEG, and PDF encoding; **`merman-layout-elk` / `merman-elk-layered`** for the Mermaid adapter and ELK implementation; and **`merman-doc`** for shared Rustdoc discovery and HTML wrapping. Most applications can continue through the `merman` facade rather than depending on every implementation crate. See [package selection](docs/release/PACKAGE_SURFACES.md).
- Added `merman-cli rustdoc build/check` for checked SVG fragments that consumers can commit and include without a renderer dependency. The existing `merman-rustdoc` macro gains inherited options, backgrounds, isolated IDs, resource policies, and Markdown-aware discovery; choose the [authoring workflow](crates/merman-rustdoc/README.md#choose-between-the-two-rustdoc-paths) appropriate to the consumer graph. [#65](https://github.com/Latias94/merman/pull/65) [#131](https://github.com/Latias94/merman/pull/131) [#158](https://github.com/Latias94/merman/issues/158)
- Expanded terminal output with grapheme-aware plans, terminal-width profiles, canonical/compact layouts, styled encodings, structured-text projections, and bounded Flowchart/Sequence `auto` layout with one Compact retry before overflow handling. [#13](https://github.com/Latias94/merman/pull/13) [#17](https://github.com/Latias94/merman/pull/17) [#88](https://github.com/Latias94/merman/pull/88) [#102](https://github.com/Latias94/merman/pull/102) [#134](https://github.com/Latias94/merman/pull/134)
- Added `DeterministicTextMeasurer::with_width_callback(...)` for full-string measurement using the host's display font while Merman owns wrapping and geometry; the [monospace example](crates/merman/examples/render_svg_monospace.rs) demonstrates integration. [#140](https://github.com/Latias94/merman/pull/140)
- Added the experimental Node.js 22+ `@mermanjs/node` package group, explicit Node-targeted WASM transport, and the separately versioned Typst integration backed by `merman-typst-plugin`. The Node recipe supports deterministic SVG/layout, not the full Rust facade capability set; neither transport silently falls back to browser WASM. [#96](https://github.com/Latias94/merman/pull/96)
- Added Linux ARM64 GNU CLI/LSP archives, shell completions and man pages, plus Playground example search, share URLs, export previews, independent preview modes, and an infinite canvas. Package channels and the VS Code / Typst / Tree-sitter versions remain independent. [#4](https://github.com/Latias94/merman/pull/4) [#66](https://github.com/Latias94/merman/pull/66) [#67](https://github.com/Latias94/merman/pull/67) [#68](https://github.com/Latias94/merman/pull/68) [#128](https://github.com/Latias94/merman/pull/128)

### Changed

- Rendering, analysis, and first-party bindings share operation-scoped cancellation, deadlines, resource admission, and structured failure details. Graphical requests inherit source/model limits from their SVG environment when no explicit input policy overrides them. The general `interactive` layout-work allowance is 14,100,000 units; CLI and Rustdoc use finite `trusted-native` defaults with 15,000,000 units. Units are not a deadline or memory guarantee; preview hosts must cancel obsolete work and bound concurrency. The CLI interactive scheduling pool is 1 GiB. [#62](https://github.com/Latias94/merman/pull/62) [#158](https://github.com/Latias94/merman/issues/158)
- Default Android, Apple, Python, and Flutter artifacts include SVG, Cytoscape/ELK, ASCII, analysis, validation, and document analysis, while omitting math, PNG/JPEG/PDF, and native runtime adapters. Discover capabilities from the loaded artifact and use a matching custom build when necessary; Rust defaults do not define SDK contents.
- Kept both network icons and the Rustdoc authoring command in default CLI builds and official archives after reviewing their costs. Narrow builds can select different capabilities; the [archived comparison report (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/V070_TO_V080_RELEASE_REPORT.md) separates executable size, installed footprint, and cold-process startup evidence.
- Diagram-local colors and fonts pass through a common CSS-value boundary. Safe `themeVariables` and fonts work from directives/frontmatter, while host security policy still controls `themeCSS` and locked fields. Presentation profiles, Mermaid themes, host site config, and SVG pipelines have separate owners. [#28](https://github.com/Latias94/merman/pull/28) [#138](https://github.com/Latias94/merman/pull/138)

### Fixed

- Made unsupported-parser diagnostics suggest the owning `diagram-*` or `all-diagrams` feature for known built-ins, while preserving structured codes and unknown/custom failures.
- Added Rustdoc resource options, per-diagram/per-theme budgets, inheritance, and actionable limit errors. PNG/JPEG/PDF scheduling reserves the larger layout or encoding phase rather than adding non-overlapping workspaces. See the [resource-policy guide](docs/integrations/RESOURCE_POLICY.md). [#158](https://github.com/Latias94/merman/issues/158)
- Corrected C4 relationship endpoints for people, components, databases, queues, and nested boundaries, including self-relations and near-overlapping centers.
- Aligned ELK feedback/cyclic routing, nested frames, fork/join direction, group-title wrapping, terminal labels, and container paint order with Mermaid 12. Class, ER, Requirement, and Usecase honor `elk.lineHops` without changing node/label placement. [#154](https://github.com/Latias94/merman/pull/154) [#164](https://github.com/Latias94/merman/pull/164)
- Respected `htmlLabels: false` for Class, ER, and Requirement labels, kept Class lollipop interfaces outside namespaces, and left-aligned Requirement body text under ELK. Corrected Flowchart stadium sizing with HTML/fractional-font metrics and unified label measurement across affected shape paths. [#159](https://github.com/Latias94/merman/pull/159) [#160](https://github.com/Latias94/merman/pull/160)
- Mirrored Packet fields and bit labels for descending bit order, and centered XYChart titles over the plot area while hiding titles that cannot fit.
- Corrected Unicode/keyword/cardinality boundaries, merged repeated Flowchart subgraph IDs without self-membership, and retained Sequence actor configuration and keyword-like IDs. Duplicate Eventmodeling frame IDs now fail with original source locations; reset-frame relations and Usecase EOF diagnostics preserve source semantics. [#146](https://github.com/Latias94/merman/pull/146) [#147](https://github.com/Latias94/merman/pull/147) [#153](https://github.com/Latias94/merman/pull/153)
- Preserved derived theme values and generated sibling keys during partial overrides across all 11 themes, restored Usecase Neo shadows/notes/gradients, and retained explicit ER styling in Redux themes. [#138](https://github.com/Latias94/merman/pull/138)
- Included the suppressed parse-error message in error diagrams with bounded Unicode wrapping, and shared one linear frontmatter scanner between detection and extraction.
- Corrected Journey raster output, Gantt UTF-8 date parsing and exclusion/date-boundary handling, and exported-font matching with Unicode case folding. Improved ASCII routing, relation labels, direction, and compound/Sequence layout. [#6](https://github.com/Latias94/merman/pull/6) [#13](https://github.com/Latias94/merman/pull/13) [#17](https://github.com/Latias94/merman/pull/17) [#29](https://github.com/Latias94/merman/pull/29) [#47](https://github.com/Latias94/merman/pull/47) [#113](https://github.com/Latias94/merman/issues/113) [#134](https://github.com/Latias94/merman/pull/134)
- Kept RoughJS geometry independent of CSS color spelling, prevented malformed Unicode color values from panicking, and fixed XML text type inference in integrated graphs such as Zed. [#136](https://github.com/Latias94/merman/pull/136)
- Made Playground editor sizing, gallery filters/position, reduced motion, tooltip delay, and queued preview refreshes behave consistently. Comparison styles and injected fonts no longer leak into other previews. [#2](https://github.com/Latias94/merman/issues/2) [#72](https://github.com/Latias94/merman/pull/72) [#80](https://github.com/Latias94/merman/pull/80) [#84](https://github.com/Latias94/merman/pull/84)

### Security

- Hardened configuration/CSS admission, icon/SVG sanitization, and non-navigation resource handling in export-safe SVG. Binary exporters retain independent external-resource restrictions and format-specific budgets; browser DOM insertion requires its own admission rather than treating any exported SVG as safe to mount.
- Updated dependencies including `rustls 0.23.45` (RUSTSEC-2026-0285), `js-yaml 4.3.2` (GHSA-2883-xcg3-v3hh), and DOMPurify `3.4.16` (GHSA-p98j-92pf-mc4p). Reference rendering now verifies the selected dependency graph rather than executing stale embedded dependencies; sanitizer-default generation rejects unsupported input. See the published alpha sections for advisory-specific history. [#10](https://github.com/Latias94/merman/pull/10) [#11](https://github.com/Latias94/merman/pull/11)

### Performance and footprint

- On six selected Flowchart inputs with explicit Dagre/classic settings, complete native `merman` library SVG rendering at `01cc4562f` showed approximately 15%-33% lower paired-median time than `v0.7.0`. These are Windows-host observations: both A/A noise calibrations were inconclusive, so they do not establish a statistically confirmed or whole-library speedup. The comparison excludes CLI startup, ELK, and alpha.7; see the [archived matched-Dagre report (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/performance/library_dagre_v070_to_01cc4562f_2026-10-05.md) for settings, individual results, and limitations.
- Complete CLI products also deliver more capabilities and are larger than the previous stable binaries. The [archived release comparison report (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/V070_TO_V080_RELEASE_REPORT.md) separates published historical archive measurements from candidate feature-cost experiments; it is not a final 0.8.0 artifact-size guarantee. Earlier alpha measurements retain their own sources, recipes, and hosts.

### Availability and known limitations

- Rust crates and CLI/LSP archives are available at `0.8.0`; see the [archived publication snapshot (`v0.11.0`)](https://github.com/Latias94/merman/blob/v0.11.0/docs/release/PUBLISH_ORDER.md#080-publication-snapshot). Web, Node, Flutter, Python, Android, and Apple publish through separate channels; a workspace tag does not certify all of them. Follow [package surfaces](docs/release/PACKAGE_SURFACES.md) and the matching package changelog. Node remains experimental, and Typst / Tree-sitter / VS Code versions are independent.
- Deterministic text measurement does not load the final display font; browser metrics, HTML labels, and hand-drawn rendering retain documented parity boundaries. Hosts needing exact display-font measurement should provide their own callback. The broader reusable-theme refactor remains deferred beyond 0.8.0.
- Performance observations cover selected native operations, not every family, scale, or transport; unresolved signals remain recorded in the [performance backlog](docs/performance/PERF_PLAN.md).

### Contributors

Thanks to @betyourluck, @can1357, @colindean, @daikisuyama, @Ginger-Beard, @ixmoyren, @llimllib, @lovasoa, @lucaschoeneberg, @makenowjust, @manixate, @mrueg, and @vlasky for contributions across the 0.8 release line, and to @aurabindo for the Flowchart browser-clipping report. Published alpha entries retain the contribution-specific history.

- Accept Mermaid Unicode node IDs in Flowchart, including Japanese and accented names, and preserve UTF-8 boundaries when recovering from invalid characters.

- Removed per-container Markdown prefix copies and repeated negative include-line scans, avoiding quadratic memory and suffix-scanning work on deeply nested or heavily formatted prose without diagrams.
- Preserved conditional `cfg_attr` documentation in its original order during delayed rustdoc macro expansion, including nested conditions.
## [0.8.0-alpha.7] - 2026-09-30

Alpha.7 is planned as the final alpha in the 0.8.0 release cycle. It moves the compatibility baseline to Mermaid 12.0.0, adds Agentflow and Usecase, and makes diagram-family selection explicit for custom Rust builds. This is a breaking prerelease; see the [archived alpha.6 to alpha.7 upgrade guide (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA6_TO_ALPHA7_UPGRADE_GUIDE.md) before updating source dependencies, generated bindings, or snapshots. Package channels publish independently.

### Breaking changes

- Updated the compatibility baseline from Mermaid `11.17.2` to `12.0.0`. Flowchart, State, Class, ER, Requirement, Usecase, and Agentflow now default to ELK when that capability is compiled in; Mermaid 12 appearance defaults also change supported families to `redux-color` and `neo`. Refresh layout/SVG snapshots, replace removed family-local `defaultRenderer` selectors with top-level `layout`, and explicitly select `layout: dagre`, `theme: default`, and `look: classic` when the previous presentation is required. [#154](https://github.com/Latias94/merman/pull/154)
- The default `merman`, `merman-cli`, and `merman-rustdoc` source builds now include the EPL-2.0 `merman-elk-layered` implementation. Merman's own MIT OR Apache-2.0 license is unchanged. To omit ELK from a Rust dependency graph, use `default-features = false` with the required diagram families and `complete-svg` or narrower capability leaves, and check feature unification across the application. Selecting Dagre at runtime does not remove the compiled ELK dependency. Existing full prebuilt artifacts already included ELK; review the [third-party notices](THIRD_PARTY_NOTICES.md) for the selected artifact. [#154](https://github.com/Latias94/merman/pull/154)
- Low-level crates and `default-features = false` consumers now require positive `diagram-*` selectors. Add `all-diagrams` to retain the previous parser surface, or select only required families. Family-exclusive public model types and enum variants are conditional. Default facade, CLI, and Rustdoc builds retain all families; `complete-svg` selects outputs and engines without selecting languages. [#149](https://github.com/Latias94/merman/pull/149)
- `merman-rustdoc` now defaults to all families, SVG, Cytoscape, and ELK without math. Add `features = ["math"]` when upgrading diagrams that relied on alpha.6's math-enabled default. Macro SVG backgrounds are transparent by default; set `background = "white"` for an opaque canvas. Generated IDs include occurrence and theme identity, so regenerate snapshots. [#131](https://github.com/Latias94/merman/pull/131) [#154](https://github.com/Latias94/merman/pull/154)
- ASCII reports advance to schema `3` with requested/effective layouts and Compact-attempt information. Direct Python/Apple UniFFI bindings advance to API `7`; regenerate wrappers and native libraries together. The C ABI remains `3`, Android transport API remains `2`, and Web/WASM transport API remains `5`. [#134](https://github.com/Latias94/merman/pull/134)
- Custom artifact-recipe readers must adopt `artifact-profiles-v2.json` schema `2`, including exact logical parser IDs in `expected.diagram_families`. Runtime capability IDs and `feature-surface-v1.json` are unchanged. [#149](https://github.com/Latias94/merman/pull/149)

### Added

- Added native Agentflow and Usecase parsing, semantic models, layout, and SVG rendering, plus Playground examples, Tree-sitter highlighting, lint/diagnostic integration, and LSP/editor navigation and rename. Agentflow diagnostics cover removed shapes, unsupported shapes, and cyclic containment. Neither family has ASCII output; Agentflow follows upstream beta syntax, and body completion remains limited. The independently versioned `tree-sitter-mermaid` package moves to `0.2.0`. [#154](https://github.com/Latias94/merman/pull/154)
- Added Linux ARM64 GNU CLI and LSP release targets with final-archive execution checks on native ARM64 runners. Thanks @mrueg for [#128](https://github.com/Latias94/merman/pull/128).
- Added `DeterministicTextMeasurer::with_width_callback(...)` so Rust hosts can measure complete strings in their display font while Merman owns wrapping and geometry. A monospace example demonstrates font selection and shaping. Thanks @manixate for [#140](https://github.com/Latias94/merman/pull/140).
- Added opt-in ASCII `auto` layout for bounded Flowchart and Sequence output, with one Compact retry before the selected overflow policy. Flowchart Compact uses a smaller default horizontal rank gap while retaining explicit spacing overrides. [#134](https://github.com/Latias94/merman/pull/134)
- Added Rustdoc macro options `background`, `id_prefix`, and `inherit`, plus documented `build.rs` directory tracking for `.mmd` edits, additions, and deletions. The new `merman-doc` crate shares discovery and HTML wrapping between the macro and CLI without a renderer or file-access dependency. [#131](https://github.com/Latias94/merman/pull/131)

### Changed

- Coupled prerelease crates now require exact sibling versions so fresh Cargo resolution cannot mix APIs from different prereleases. Upgrade the coupled graph together; independently versioned packages retain their own compatibility requirements.
- Diagram-local colors and typography now pass through one CSS-value admission boundary for init directives and YAML frontmatter. Safe `themeVariables` and fonts work by default; `themeCSS` remains host-controlled, and host `secure` policies can lock presentation fields. [#138](https://github.com/Latias94/merman/pull/138)
- Rustdoc diagram discovery follows Markdown structure in lists, blockquotes, footnotes, and nested combinations. Standalone includes require explicit container prefixes and JSON-compatible quoted paths. Duplicate macro options report errors; strict embedding rejects unsafe resources while preserving supported HTML labels and navigation links. [#131](https://github.com/Latias94/merman/pull/131)
- LSP semantic-token work uses bounded workers and reuses unchanged syntax line indexes within a per-session budget. Rendering avoids repeated image-label scans and discarded SVG serialization during pure-math measurement. These changes do not imply an across-the-board speedup after the new Mermaid defaults. [#139](https://github.com/Latias94/merman/pull/139)
- ASCII graph maps use faster hashing for internal numeric keys. Thanks @makenowjust for [#133](https://github.com/Latias94/merman/pull/133).
- Playground, CLI help, and SDK guides clarify that `readable` SVG is an advanced text-fallback mode; the default Mermaid SVG preview and pipeline values are unchanged. [#134](https://github.com/Latias94/merman/pull/134)

### Fixed

- Corrected Mermaid keyword, Unicode whitespace, identifier, and ER cardinality boundaries, including names beginning with cardinality words, the entity name `direction`, and parent-cardinality tokens. Flowchart, Class, and State parsing now follows upstream character ranges rather than a generic Unicode-word approximation. Thanks @betyourluck for [#146](https://github.com/Latias94/merman/pull/146) and [#153](https://github.com/Latias94/merman/pull/153); additional coverage landed in [#147](https://github.com/Latias94/merman/pull/147) and [#154](https://github.com/Latias94/merman/pull/154).
- Fixed `base` theme overrides leaving derived Sequence, State, Gantt, and Pie colors at their defaults. Theme calculations now preserve intermediate and explicit derived overrides. [#138](https://github.com/Latias94/merman/pull/138)
- Fixed XML text type-inference failures in integrated dependency graphs such as Zed without changing SVG validation policy. Thanks @lucaschoeneberg for [#136](https://github.com/Latias94/merman/pull/136).
- Preserved horizontal ASCII/Unicode edge segments around labels, including bidirectional arrows, and corrected even-width label centering. [#132](https://github.com/Latias94/merman/issues/132) [#134](https://github.com/Latias94/merman/pull/134)
- Fixed Rustdoc handling of conditionally disabled items, renamed Cargo dependencies, inherited options, comments, code examples, mixed documentation attributes, and blank lines inside SVG text or CSS. Isolated SVG IDs and built-in styles across embedded diagrams, including Event Modeling, Ishikawa, TreeView, ZenUML, and Error output. Identical methods from one declarative-macro call still need distinct `id_prefix` values or tree annotations on complete impl blocks. [#131](https://github.com/Latias94/merman/pull/131)
- Aligned Flowchart and State ELK edge ports, routing, terminal alignment, and line hops with Mermaid 12, and corrected Mermaid 11.17 Flowchart behavior carried forward into this release. [#120](https://github.com/Latias94/merman/pull/120) [#154](https://github.com/Latias94/merman/pull/154)
- Updated vulnerable dependencies, including `rustls 0.23.45` for TLS 1.3 handshake encryption-level validation (RUSTSEC-2026-0285) and `js-yaml 4.3.2` for merge-key CPU exhaustion (GHSA-2883-xcg3-v3hh).

### Known limitations and next steps

- The broader theme refactor announced in alpha.6 is deferred to a future release because the remaining implementation work, code-size impact, and performance concerns need more time. Alpha.7 includes the Mermaid 12 theme defaults and targeted theme fixes above, but does not complete the planned reusable theme system across first-party surfaces. Stabilization is the next focus for the 0.8.0 line.
- Deterministic headless text measurement does not load the display font. Browser font metrics can still overflow some calculated bounds, including the documented Flowchart title case. Hosts requiring display-font measurement should supply their own measurement callback; see the [measurement boundary](docs/alignment/PARITY_POLICY.md#measurement-and-output-surfaces).

## [0.8.0-alpha.6] - 2026-09-02

Alpha.6 is a deliberately breaking prerelease and the first 0.8 release aligned with Mermaid `11.17.2`. It unifies operation control across Rust and first-party bindings, expands terminal and editor workflows, and brings the native, Web, Node.js, Flutter, Python, Apple, Android, and Typst surfaces onto explicit contracts. The workspace crates and CLI/LSP archives are published from immutable tag `v0.8.0-alpha.6`; Web, Node.js, Flutter, Python, Apple, Android, and Typst remain independent publication tracks whose availability must be checked separately. See the [archived alpha.5 to alpha.6 upgrade guide (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA5_TO_ALPHA6_UPGRADE_GUIDE.md).

### Highlights

- Mermaid compatibility now follows the `11.17.2` behavior graph, including ER subgraphs, collapsed Flowchart subgraphs, new Flowchart shapes, XYChart legends, and updated C4, Class, Requirement, and ELK rendering contracts.
- Rust and the first-party bindings now share one operation-scoped execution model with explicit cancellation, deadlines, resource policies, and structured failure details.
- Terminal rendering now supports grapheme-aware plans, terminal-width profiles, styled encodings, broader family coverage, structured-text fallbacks, and configurable Flowchart label wrapping.
- Editor workflows now combine parser-backed semantic snapshots with Tree-sitter syntax highlighting, including incremental native LSP and browser-worker paths that avoid full analysis on every keystroke.
- New delivery surfaces include a Node-targeted WASM package for the experimental Node.js 22+ group, checked rustdoc SVG fragments, richer Playground exports and sharing, and the independently versioned Typst `0.3.0` package.

### Looking ahead

Barring unexpected release-critical findings, `0.8.0-alpha.7` is planned as the final alpha before `0.8.0`. It will be a focused pass on making theme-driven Mermaid styling easier to define, reuse, and apply consistently across first-party surfaces before the stable release.

### Mermaid compatibility baseline

Alpha.6 selects Mermaid `11.17.2`, `@mermaid-js/parser` `1.2.1`, and `@mermaid-js/layout-elk` `0.2.3` as one behavior graph. Regenerate compatibility, layout, and SVG snapshots when upgrading from alpha.5; the selected companion graph and source provenance are recorded in `tools/upstreams`.

### Upgrade first

The detailed contracts remain in **Breaking changes** below. Before mixing alpha.5 code, generated bindings, or package artifacts with alpha.6:

- Migrate Rust rendering callers to `Renderer`, typed requests and targets, `SemanticArtifact`, and caller-owned `OperationControl`.
- Regenerate analysis facts, language bindings, Web/WASM glue, Android JNI sources, and compatibility snapshots from the same alpha.6 source revision.
- Update editor and automation consumers to analysis facts schema `2`, config schema `2`, CLI contract `5`, and Tree-sitter-owned syntax highlighting.
- Refresh ASCII capability/output decoders and select the matching native artifact for Apple/Python binding API `6`, Android transport API `2`, or Web/WASM transport API `5`.
- Review ELK, Flutter, and Typst migrations: ELK is opt-in for complete SVG builds, Flutter requires Dart `3.10` / Flutter `3.38` with Native Assets, and Typst option precedence changed.

### Breaking changes

- Updated the compatibility target from Mermaid `11.16.1` to `11.17.2`, including ER subgraphs, collapsed Flowchart subgraphs, the `person`, `folder`/`directory`, `bucket`, `console`, and `browser` shapes, XYChart legends, unified C4/Class behavior, requirement edge identity, and the selected ELK DOM contract. Consumers that compare compatibility JSON, layout records, SVG structure, ids, or coordinates must refresh their expectations. [#112](https://github.com/Latias94/merman/pull/112)
- Replaced `HeadlessRenderer`, `HeadlessAsciiRenderer`, root `render_svg*` helpers, public SVG preparation stages, and CPU-bound render `async fn` wrappers with one operation-scoped `Renderer`, typed `RenderRequest` / `RenderTarget` values, format-neutral `SemanticArtifact`, and cloneable `OperationControl` cancellation/deadline ownership. [#62](https://github.com/Latias94/merman/pull/62)
- Updated typed render models for Flowchart markers and visibility, declaration-ordered ER entities, Gantt constraints, Sequence actor lifecycles, authored Mindmap ids, and repeated-section ownership; Rust struct literals and exhaustive matches must adopt the new fields and types.
- Advanced analysis facts to schema `2`, changed `DiagramParseOutcome::Parsed` to a struct variant with parser-owned warning facts, removed the Flowchart-only rich graph and stateful `DocumentWorkspace`, removed parser-emitted editor token APIs, and advanced `merman/configSchema` to version `2`. Editor integrations now use typed snapshots, `EditorFamilySemantics`, and Tree-sitter syntax ownership. [#61](https://github.com/Latias94/merman/pull/61) [#73](https://github.com/Latias94/merman/pull/73)
- Advanced the machine-readable CLI contract from `4` to `5` and replaced ASCII's single grid ceiling with typed six-phase resource policies, terminal-width profiles, schema-2 output encoding, separate semantic/primary coverage, and the `structured_text_fallback` name. Consumers that decode capability records or compare terminal bytes must refresh them. [#88](https://github.com/Latias94/merman/pull/88) [#90](https://github.com/Latias94/merman/pull/90) [#102](https://github.com/Latias94/merman/pull/102)
- Changed `merman` and `merman-rustdoc` `complete-svg` to include SVG, Cytoscape, and math without ELK. Select `complete-svg-elk` or `layout-elk` when ELK is required and distribute the corresponding EPL-2.0 notices and source provenance.
- Advanced Apple/Python UniFFI bindings to API `6`, Android JNI transport to API `2`, and Web/WASM transport to API `5`; regenerate each projection and deploy it with its matching native or WebAssembly artifact. Generic requests use `MermanOperationRequestV4` with optional `MermanOperationControl` values for cooperative cancellation and deadlines.
- Moved Flutter to Dart `package_ffi` and Native Assets with Dart `3.10` / Flutter `3.38` minimums, removing legacy plugin registrars, platform wrapper glue, and `openMermanLibrary()` while retaining `Merman.open()`.
- Changed Typst wrapper precedence: direct `diagram-id` / `id` overrides profile aliases, direct `site-config` replaces the profile object, and raw `options` bypasses shorthand validation. Conflicting aliases must be made explicit.

### Added

- Added production Tree-sitter highlighting to the native LSP and Playground through the canonical `tree-sitter-mermaid` grammar, portable query, and incremental browser worker; the grammar keeps independent Cargo/npm versioning. [#73](https://github.com/Latias94/merman/pull/73)
- Added the opt-in `@mermanjs/node-wasm` package to the experimental `@mermanjs/node` group for Node.js 22+ deployments that cannot load a native addon. It is independent of `@mermanjs/web` and never downloads or silently selects another transport. [#96](https://github.com/Latias94/merman/pull/96)
- Added grapheme-aware ASCII plans, canonical/compact Flowchart and Sequence layouts, ANSI16 semantic roles, schema-2 output encoding, structured-text projections for non-diagrammatic families, and configurable Flowchart label wrapping for Issue [#53](https://github.com/Latias94/merman/issues/53).
- Added `merman-cli rustdoc build/check` for checked static SVG fragments that can be committed, freshness-checked, and included by Rust documentation without adding a renderer or proc macro to the consumer graph. [#65](https://github.com/Latias94/merman/pull/65)
- Added Playground export previews for SVG/raster/document outputs, reproducible share URLs, and an infinite-canvas viewport that keeps editor pan/zoom state separate from exported geometry. [#66](https://github.com/Latias94/merman/pull/66) [#67](https://github.com/Latias94/merman/pull/67) [#68](https://github.com/Latias94/merman/pull/68)
- Published independently versioned Typst package `0.3.0` with Typst plugin ABI `2` and a smaller deterministic WASM closure after removing ICU collation data and generated font-metric tables; the Typst channel remains separate from the workspace release.

### Changed

- Decoupled Playground Tree-sitter syntax state from strict Merman semantic analysis so highlighting no longer triggers or waits for full analysis on every keystroke.
- Replaced one universal native release closure with wrapper-specific Android, Apple, Python, and Flutter profiles. Their default artifacts include SVG, Cytoscape/ELK layouts, ASCII, analysis, validation, and document analysis while omitting math, raster/PDF export, and native clock/time-zone/random adapters.
- Kept the native C ABI `3` prefix compatible with the alpha.5 header while higher-level generated bindings continue to reject mismatched transport versions.
- Made unavailable optional operations report typed missing-capability or unsupported-operation errors instead of silently returning incomplete results.

### Fixed

- Made deterministic SVG text measurement font-family agnostic and grapheme-aware, centered Flowchart edge labels from emitted text bounds, preserved empty Pie canvases, and applied Flowchart `diagramPadding` directly for zero and fractional values.
- Fixed native PNG, JPEG, and PDF text export to match font-family names with Unicode default case folding while preserving CSS family-stack order, so lowercase Mermaid defaults no longer bypass the requested font. Thanks @Ginger-Beard for [#113](https://github.com/Latias94/merman/issues/113).
- Restored Mermaid 11.17 Flowchart and Swimlane edge-path selectors and CSS classes, and aligned C4, Class, ER, and XYChart DOM/layout details with the selected upstream behavior graph.
- Restored `merman-rustdoc` browser-parity SVG defaults without duplicate visible fallback text; explicit `readable` and `resvg-safe` pipelines remain available. [#81](https://github.com/Latias94/merman/issues/81)
- Restored `roughr-merman` 0.12 source compatibility for Merman 0.7 while preserving operation-owned randomness for current releases.
- Fixed Flutter Native Assets assembly across Linux, Windows, and Apple packaging, including dylib install names, signatures, and legacy wrapper removal. [#55](https://github.com/Latias94/merman/issues/55) [#56](https://github.com/Latias94/merman/issues/56) [#57](https://github.com/Latias94/merman/issues/57)
- Fixed ASCII direction, compound ownership, routing, markers, notes, Sequence controls, XYChart axes, declaration order, structured disclosure, and viewport fallback accounting across the common families.
- Fixed long Flowchart label wrapping so cancellation is checked between measurement probes and no partial output is returned.
- Isolated Playground comparison styling so page CSS no longer overrides Mermaid label colors and ZenUML's injected font does not leak into other examples.
- Corrected target-width ABI discovery for packaged Flutter ARMv7 libraries.

### Availability and known limitations

- The workspace crates and CLI/LSP archives are published as `0.8.0-alpha.6` from immutable tag `v0.8.0-alpha.6`. The Typst `0.3.0` package, Web group, Flutter package, Python wheels, Apple XCFramework, Android AAR, and seven-package Node.js group are published independently from the alpha.6 source line. The Node group was manually bootstrapped from its verified package-group artifact, so its immutable alpha.6 npm tarballs have no npm provenance; later Node releases use Trusted Publishing.
- The default Android, Apple, Python, and Flutter profiles intentionally omit math, PNG, JPEG, PDF, and native runtime adapters. Use the runtime catalog or a custom artifact when those capabilities are required; ELK requires `complete-svg-elk` or `layout-elk`.
- The Node.js package group remains experimental and follows an independent publication track. The Typst `0.3.0` package is also independently versioned; neither channel should be inferred from the workspace version alone.

## [0.8.0-alpha.5] - 2026-08-09

0.8.0-alpha.5 is a distribution and provenance follow-up to alpha.4. Rust, CLI, LSP, FFI, and WASM runtime contracts are unchanged from alpha.4; users already on alpha.4 can update the version without another code migration. Flutter, Python, Web, Android, and Apple users coming from alpha.3 should follow their package changelogs and the [alpha.3 to alpha.5 upgrade guide](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA3_TO_ALPHA5_UPGRADE_GUIDE.md).

### Changed

- Restored the ordinary single-tag release path after alpha.4 required an audited recovery descendant. Alpha.5 crates and GitHub binaries are generated from one canonical tagged source revision.
- Made release-facing Rust dependency examples use exact prerelease versions; source-only Git commands are explicitly labeled and require a reviewed full commit.
- Made partial publication recoverable without moving an accepted tag or republishing crates and artifacts that already reached their registry.

### Fixed

- Release verification now accepts valid PDF token spacing, LSP header forms, and notification ordering while retaining format signatures, bounded protocol framing, required responses, and real final-archive execution.
- CLI and LSP cargo-dist archives include the project changelog, dual licenses, third-party notices, exact third-party license texts, and the package README; CLI archives also retain generated completion and manual-page assets.
- Corrected release documentation that still described alpha.4 as unavailable after its crates and GitHub binaries had been recovered and published.

## [0.8.0-alpha.4] - 2026-08-09

0.8.0-alpha.4 completes Merman's Mermaid 11.16.1 language and rendering surface and gives CLI, editor, browser, Rust, and native-SDK users explicit product contracts. It is a deliberately breaking prerelease; users upgrading from alpha.3 can use the [alpha.3 to alpha.5 upgrade guide](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA3_TO_ALPHA5_UPGRADE_GUIDE.md) because alpha.5 does not change these runtime contracts.

The published alpha.4 surfaces are the Rust crates and official CLI/LSP GitHub binaries. The source tree also prepared the lockstep browser and native wrapper contracts, but alpha.4 packages were not published to npm, pub.dev, PyPI, or the Android and Apple artifact channels; their package-local alpha.5 changelogs remain the release notes for those surfaces.

### Breaking changes

- Updated the compatibility target from Mermaid `11.15.0` to `11.16.1`; integrations that retain semantic, layout, or SVG parity snapshots should regenerate them. The separate `mmdc` compatibility workflow remains pinned to `@mermaid-js/mermaid-cli@11.16.0`. [#21](https://github.com/Latias94/merman/pull/21) [#45](https://github.com/Latias94/merman/pull/45)
- Replaced the advertised root CLI rendering surface with explicit `render`, `batch`, and `mmdc` workflows. Existing root `-i/-o` invocations remain permanent hidden aliases for `mmdc`; native `render` and `batch` now advertise `-f/--format`, while their hidden `-e` aliases warn during `0.8.x` and are removed in `v0.9.0`. Capability automation must also migrate to schema 2 / CLI contract 3 and read `descriptor.digest`.
- Replaced `@mermanjs/web` capability subpaths and raw `pkg/**` imports with standalone `@mermanjs/web*` packages. Runtime discovery now uses `runtimeCatalog()` instead of `bindingCapabilities()` / `selectedRegistryProfile()`; browser text measurement uses an owned `createBrowserTextMeasurementSession()`, and semantic tokens use `editorSemanticTokenDescriptor()` plus packed `Uint32Array` data.
- Replaced the single `assertSafeSvgForDom()` browser assertion with distinct opaque self-contained and navigable admissions. Manual mounts must retain the matching admission through `prepareSelfContainedSvgForDomMount()` or `prepareNavigableSvgForDomMount()`; both revalidate the actual parsed root, and forged objects, structured clones, source/tree substitution, and the wrong capability are rejected at runtime.
- Removed the historical Cargo and runtime registry profiles `full`, `tiny`, `core-full`, and `core_full`. Disable defaults when absence matters and select observable capability leaves such as `svg`, `layout-cytoscape`, `layout-elk`, `math`, `analysis`, or `ascii`.
- Replaced public Chrono date/time values with project-owned `CivilDate`, `CivilDateTime`, `UtcOffset`, and `OffsetDateTime` types. Replace `chrono::NaiveDate` inputs and the removed `LocalTimeZone` conversion helpers with the checked constructors and resolution methods described in the upgrade guide. [#37](https://github.com/Latias94/merman/pull/37)
- Replaced the C and Flutter ABI 2 path with generated ABI 3, and replaced Android's legacy JNI-through-C-ABI path with direct JNI transport API 1. These native SDKs use Options JSON schema 2, opaque reusable engines, generic operation dispatch, typed missing-capability errors, and runtime capability/resource catalogs. Apple and Python use UniFFI binding API 3, whose resource error record includes the stable `cause` discriminator; callers must upgrade each generated wrapper with its matching native artifact. Generic UniFFI options now belong in `MermanOperationRequest.options_json`.
- Resource-limit binding payloads now distinguish `ceiling` from `arithmetic_overflow` through the structured `details.resource.cause` field. Binding consumers must preserve the discriminator instead of classifying failures from display text; JavaScript `actual` and `max` counts are safe `number` values or canonical decimal `string` values for wider `u64` inputs.
- Replaced `AnalysisResult` with sealed `AnalysisGeneration` values, explicit ready/rejected outcomes, policy-separated `AnalysisOptions`, parser-only facts schema 1, and cancellable caller-owned shared-source entry points. `SourceMap::line_starts()` / `source_arc()` are replaced by behavioral line queries and `shared_source()`; copy text only through the explicit `to_owned_text()` boundary. See the [Rust and embedding API migration](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA3_TO_ALPHA5_UPGRADE_GUIDE.md#rust-and-embedding-api-migration) section for exact replacements.
- Replaced low-level rendering entry points and independent layout/SVG service selection with `HeadlessRenderer`, one `RenderSession`, and operation-owned `RenderEnvironment` policy. Migrate viewport fields to `container_width` / `container_height`, construct the now non-exhaustive `LayoutOptions` from its defaults/builders, use descriptor-driven resource profiles, and remove legacy Manatee and Flowchart ELK backend selectors.
- Replaced Dugong's `layout` / `layout_dagreish` split with one transactional Mermaid-compatible pipeline and non-exhaustive `LayoutError` results. Graphlib, ELK, Dugong, and Manatee now use source-backed ordering and non-exhaustive work errors; direct ELK importers must carry source `model_order` where edge order is observable.
- Replaced `render_svg_resvg_safe{,_sync}` and `svg_resvg_safe()` with typed `render_resvg_compatible_svg{,_sync}` / `HeadlessRenderer::render_resvg_compatible_svg_sync()` and `finalize_resvg_svg()`. These return `ResvgCompatibleSvg` instead of an unbranded `String`; downstream raster consumers must preserve that sealed value until the final byte boundary.
- Preserved `StateDiagramRenderLinks::{One, Many}` in `StateDiagramRenderModel::links`: Mermaid 11.16's state parser passes a fresh `idStatement` object for each `click`, so repeated declarations remain in source order and render as nested anchors. Consumers must handle both the single-link and repeated-link forms; `tooltip` remains the upstream-compatible string value.
- Replaced the prerelease `HostThemeProfile` API and `host_theme` Options JSON group with four independent owners: `Presentation::with_theme(...)`, `Presentation::with_profile(...)`, top-level `site_config`, and `with_svg_pipeline(...)` / `svg`. The old Rust render helpers and host-theme preset discovery methods were removed directly rather than retained as deprecated aliases; use the artifact-aware `presentation-catalog` metadata payload for discovery.
- Replaced the alpha.3 embedded LSP entry points with ordered `MermanLspService`, a one-time `MermanClientSocket::split()`, and transport-owned scheduling. Enable the `stdio` feature explicitly for the bundled server, send catalog/schema requests through the ordered service, and handle the exhaustive `StdioTermination::InputOverloaded` variant. [#26](https://github.com/Latias94/merman/pull/26) [#33](https://github.com/Latias94/merman/pull/33) [#38](https://github.com/Latias94/merman/pull/38)
- Typst calls now always enforce the `constrained` resource policy; caller-provided trusted or unbounded profiles and numeric overrides are replaced at the plugin boundary.

### Added

- Added root-level `merman::render_svg` and `render_svg_with_id` one-shot facades for the default deterministic SVG workflow, with typed `RenderSvgError::NoDiagram` handling; `HeadlessRenderer` remains the configured and reusable path. Reworked the Rust example catalog into self-contained, task-named files with no shared support module.
- Added the `merman-export` crate and high-level Rust PNG, JPEG, and PDF rendering methods. Direct encoders accept the sealed `ResvgCompatibleSvg` artifact and expose output-specific raster/PDF plans and limits.
- Added completed-operation `layout_work_units()` evidence so hosts can calibrate public work ceilings from the same deterministic owner accounting that enforces them.
- Added source-backed parser, editor, typed-layout, and SVG coverage for all 35 Mermaid 11.16.1 diagram families, including Cynefin, Railroad, Swimlane, and Wardley. [#21](https://github.com/Latias94/merman/pull/21) [#22](https://github.com/Latias94/merman/pull/22) [#23](https://github.com/Latias94/merman/pull/23) [#24](https://github.com/Latias94/merman/pull/24) [#40](https://github.com/Latias94/merman/pull/40) [#45](https://github.com/Latias94/merman/pull/45)
- Added a generated 35-family Playground example catalog with source provenance and search, plus isolated Compare and Bench realms that expose explicit failures and downloadable local benchmark evidence.
- Added deterministic Bash, Elvish, Fish, PowerShell, and Zsh completion assets plus recursive command man pages to release archives; cargo-binstall maps to project-built archives, and the repository also carries a reusable Nix source package and stable-only Scoop/WinGet submission candidates.
- Added semantic editor-theme presets, the `merman-modern` presentation profile, artifact-aware presentation discovery, and independent presentation-profile selectors in first-party CLI, Web, Playground, and Typst surfaces. Thanks @lovasoa for the original modern ELK profile in [#28](https://github.com/Latias94/merman/pull/28).

### Changed

- Split browser delivery into lockstep full, render, analysis, editor, and ASCII packages, and rebuilt the Playground around isolated runtime, editor, compare, and benchmark lifecycles.
- Separated oversized-output policy by format: SVG retains vector-specific limits, PNG/JPEG preflight final pixmap and embedded-image budgets, PDF owns page and filter-bitmap budgets, and Markdown batches reserve aggregate scheduling weight. The CLI exposes scoped raster, PDF, embedded-image, and batch-concurrency controls.
- Centralized built-in SVG root emission around source-backed bounds, responsive/fixed sizing, accessibility metadata, escaping, and deferred finalization. [#22](https://github.com/Latias94/merman/pull/22)
- Made published crates and native/Web artifacts carry exact third-party notices, deterministic dependency projections, package-content verification, source provenance, checksums, and scoped release credentials; parser, renderer, SVG-pipeline, and C-ABI fuzz targets now run under sanitizer CI. [#25](https://github.com/Latias94/merman/pull/25)
- Made Android source builds reproducible through the checked-in Gradle Wrapper and pinned Java 17, AGP, NDK, and Dokka tooling, with AAR, POM, native-slice, source, checksum, and API-documentation verification.

### Performance and footprint

- Substantially reduced the lint/analysis CLI binary and dependency closure compared with alpha.3, and removed repeated effective-config, label-measurement, hierarchy, ordering, conflict, and positioning work from common render paths. Complete products cover a broader capability set and are not uniformly smaller or faster; see the [archived refactoring evidence report (`v0.8.0`)](https://github.com/Latias94/merman/blob/v0.8.0/docs/release/ALPHA3_TO_ALPHA5_REFACTORING_REPORT.md) for scoped measurements. [#48](https://github.com/Latias94/merman/pull/48)

### Fixed

- Closed `resvg-safe` non-navigation resource access: structural references are limited to same-document fragments, ordinary images require approved decodable inline raster data URLs, and PNG/JPEG/PDF exporters continue to disable string-href resolution independently.
- Fixed Mermaid 11.16.1 rendering and parsing edge cases across Flowchart and State self-loops, Sequence blocks and wrapping, TreeView icons and bounds, centered Railroad choices, Cynefin inline syntax, Packet accessibility descriptions, Architecture ids and seeds, XYChart labels, Pie highlighting, and Ishikawa structure. [#21](https://github.com/Latias94/merman/pull/21) [#22](https://github.com/Latias94/merman/pull/22) [#23](https://github.com/Latias94/merman/pull/23) [#24](https://github.com/Latias94/merman/pull/24) [#40](https://github.com/Latias94/merman/pull/40) [#45](https://github.com/Latias94/merman/pull/45)
- Applied Mermaid's staged theme calculation consistently across Radar, Kanban, Mindmap, Timeline, Cynefin, and QuadrantChart, including font-only and partial overrides and valid resvg-safe fallbacks.
- Fixed Block `classDef` styles and connectors at browser-visible shape boundaries, projected browser `screen.availWidth` separately from container geometry for C4 parity, and enforced Flowchart limits before Dagre/ELK/Swimlane dispatch.
- Fixed Gantt date parsing at UTF-8 character boundaries and preserved target-date daylight-saving semantics without overflow at fixed-offset boundaries. Thanks @daikisuyama for [#29](https://github.com/Latias94/merman/pull/29).
- Fixed top-down ASCII routing for nodes on the same rank. Thanks @llimllib for [#47](https://github.com/Latias94/merman/pull/47).
- Calibrated the `interactive` layout-work ceiling to 800,000 owner-accounted units while leaving the stricter `constrained` profile unchanged. Hosts that intentionally render larger trusted workloads can select `trusted-native` or `unbounded-for-trusted-input` with appropriate outer isolation.
- Fixed `initMerman({ wasm })` to accept a URL, `Response`, byte buffer, or compiled `WebAssembly.Module`; callers no longer need wasm-bindgen's deprecated `{ module_or_path }` envelope.
- Prevented valid diagram ids from colliding with deferred root `viewBox` or `max-width` placeholders during SVG emission.
- Fixed Playground Event Modeling examples with payload line breaks by revalidating mounted SVG through XML serialization; any future mount rejection now stays inside the affected preview instead of blanking the app.
- Restored sanitized Kanban ticket navigation in the Playground and improved persistent workspace state, generated example search, keyboard and focus behavior, responsive viewport sizing, and touch gesture handling.
- Made LSP capability negotiation accurate for snippets, markup, diagnostics, code actions, semantic tokens, and document-only symbols. Stdio now keeps protocol stdout clean, prioritizes `OutputClosed` when output failure races another termination, rejects recoverable request overload with JSON-RPC `-32099`, and terminates when saturation would lose input integrity. [#26](https://github.com/Latias94/merman/pull/26)

### Known limitations

- The in-process Node transport remains a private, unadmitted candidate; Node.js and SSR users should continue to invoke `merman-cli` as a subprocess. Local N-API versus Node-WASM measurements remain engineering evidence, not an alpha.4 package claim.
- Final same-host alpha.3 comparisons for complete and minimal SVG products must be refreshed against the release tag; browser-WASM throughput also lacks an equivalent-contract Mermaid.js comparison.
- Typst remains on an independent release track, and repository manifests do not prove that an alpha.4 package or artifact is already available from every declared registry or release channel.

## [0.8.0-alpha.3] - 2026-07-09

0.8.0-alpha.3 turns Merman into a local Mermaid authoring tool, not only a renderer. You can lint from the CLI, talk to editors through LSP, call analysis APIs from browsers, and try the whole path in the new VS Code extension. ASCII output also covers more diagrams for terminals, docs, and text-only previews.

### Highlights

- You can now lint and edit Mermaid locally. The new analysis and LSP stack covers diagnostics, completions, hover, symbols, references, rename, folding, semantic tokens, and quick fixes. [#20](https://github.com/Latias94/merman/pull/20)
- The new VS Code extension includes preview, diagnostics, source actions, snippets, SVG/PNG export, copy actions, and bundled `merman-lsp` / `merman-cli` binaries per platform. [#20](https://github.com/Latias94/merman/pull/20)
- ASCII output is much more useful: state diagrams, sequence boxes and notes, class/ER relations, relation summaries, XYChart legends, extra Flowchart shapes, capability grades, and tighter dense layout fallbacks. [#13](https://github.com/Latias94/merman/pull/13) [#17](https://github.com/Latias94/merman/pull/17)
- Web users can pick smaller package surfaces. `@mermanjs/web` now has capability-specific subpaths and metadata for render, ASCII, ELK, analysis, and editor-language builds. [#20](https://github.com/Latias94/merman/pull/20)

### New crates

- `merman-analysis` is the render-free analysis layer. Use it when you want diagnostics, lint metadata, Markdown/MDX fence handling, or source ranges without pulling in SVG rendering. [#20](https://github.com/Latias94/merman/pull/20)
- `merman-editor-core` contains editor behavior that is not tied to any protocol: completions, hover data, symbols, rename/navigation helpers, and semantic token inputs. [#20](https://github.com/Latias94/merman/pull/20)
- `merman-lsp` packages the editor stack as a language server for VS Code and other LSP clients. [#20](https://github.com/Latias94/merman/pull/20)

### Breaking changes

- `merman-cli` only loads icon packs from the network with `--allow-network`. Local `node_modules`, local JSON files, and `file://` icon packs still work by default. [#19](https://github.com/Latias94/merman/pull/19)
- `merman-cli` keeps stdout for requested output bytes. Progress and non-error diagnostics go to stderr. [#19](https://github.com/Latias94/merman/pull/19)
- `merman-cli` now uses exit code 2 for invalid input/config/output, 3 for direct I/O failures, and 1 for render/runtime failures. Broken stdout pipes exit successfully. [#19](https://github.com/Latias94/merman/pull/19)
- `merman-core::Error::DiagramParse` now stores `diagnostic: ParseDiagnostic` instead of a top-level `message`. Rust callers should use `diagnostic.message()` for display text and `diagnostic.span()` / `diagnostic.span_kind()` when they need source locations. [#20](https://github.com/Latias94/merman/pull/20)
- Slim `@mermanjs/web` subpaths now leave out unsupported runtime wrappers instead of exporting stubs that throw. Use the default entry point or `@mermanjs/web/full` when one import needs render, ASCII, and editor-language APIs together. [#20](https://github.com/Latias94/merman/pull/20)
- The optional `merman` `egui-example` feature and desktop GUI example are gone. [#19](https://github.com/Latias94/merman/pull/19)

### New and changed

- VS Code preview, diagnostics, source actions, and language intelligence can be turned on independently, so it is easier to run Merman next to other Mermaid tools. [#20](https://github.com/Latias94/merman/pull/20)
- Python UniFFI ABI 2 adds reusable engines, diagram-family capability discovery, and host text-measurement callbacks. [#20](https://github.com/Latias94/merman/pull/20)
- `merman-cli --svg-pipeline parity|readable|resvg-safe` lets CLI users ask for export-safe SVG bytes directly. [#19](https://github.com/Latias94/merman/pull/19)

### Fixes and polish

- VS Code preview keeps the right source more reliably when Markdown files have multiple Mermaid fences, previews are locked, renders go stale, or users copy/export output. [#20](https://github.com/Latias94/merman/pull/20)
- LSP diagnostics and semantic tokens no longer publish stale results after newer document edits. [#20](https://github.com/Latias94/merman/pull/20)
- ASCII routing and fallback output are cleaner for nested subgraphs, relation labels, wide terminal cells, tight grids, and playground examples. [#13](https://github.com/Latias94/merman/pull/13) [#15](https://github.com/Latias94/merman/pull/15) [#16](https://github.com/Latias94/merman/pull/16) [#17](https://github.com/Latias94/merman/pull/17)
- `resvg-safe` SVG output can remove duplicate native/fallback labels after raster-safe fallback generation. [#19](https://github.com/Latias94/merman/pull/19)
- The `quick-xml` RustSec audit failure is gone after removing the stale GUI dependency path. [#11](https://github.com/Latias94/merman/pull/11)

## [0.8.0-alpha.2] - 2026-06-23

This alpha focuses on Mermaid 11.15 parity, safer host integrations, and packaging readiness across CLI, Web/WASM, Typst, and native bindings.

### Breaking Changes

- The C ABI is now version 2 so native hosts can provide text-measurement callbacks; C, Android JNI, Apple Swift, and Flutter/Dart integrations should rebuild against the updated headers and wrapper APIs.
- Diagram-level CSS-sensitive config is filtered more strictly by default; move trusted `themeCSS`, font-family, and related theme overrides into trusted site config or the documented compatibility path when you intentionally need those overrides.

### Added

- Added source-backed ELK layout support for Flowchart and Class diagrams, including Mermaid-reachable ELK options such as `mergeEdges` and `nodePlacementStrategy`.
- Added `look: handDrawn` rendering support for Flowchart and Class diagrams, including deterministic seeding and fixes for rough edges, clusters, and decision shapes.
- Added browser/WASM host text-measurement APIs for `@mermanjs/web`, including `renderSvgWithTextMeasurer`, `layoutJsonWithTextMeasurer`, and `createBrowserTextMeasurer`.
- Added host text-measurement callbacks to the native binding surfaces for C, Android JNI, Apple Swift, and Flutter/Dart.
- Added Typst package improvements for document-context-aware diagrams, figure/layout controls, hardened document APIs, typography handling, and Typst 0.15 smoke coverage.
- Added `merman-cli completion <shell>` for shell completion generation while keeping `merman-cli` as the installed command name rather than adding an `mmdc` alias.
- Added repeatable WASM size reporting and budgets for browser and Typst presets, plus an opt-in `cytoscape-layout` feature for size-sensitive Architecture and Mindmap builds.
- Added Homebrew install guidance for `merman-cli` on macOS and Linux. Thanks @colindean for the contribution in [#4](https://github.com/Latias94/merman/pull/4).

### Changed

- Improved Flowchart ELK parity across compound subgraphs, cross-hierarchy edges, external ports, labels, self-loops, and source-backed layout defaults.
- Improved CLI ergonomics and functional `mmdc` workflow coverage by grouping help, separating top-level export flags from developer `render` options, and documenting command-name compatibility boundaries.
- Improved the playground and Web/WASM package so browser text measurement and Mermaid ELK layouts load on demand instead of forcing heavier default startup paths.
- Unified SVG-to-raster export through the same renderer-owned operation pipeline used by library and CLI callers, so sanitization, sizing, and encoding follow one path.
- Improved performance for layered layout and hot render paths, including Architecture and XYChart output, without changing public rendering APIs.
- Improved benchmark and parity tooling so release checks can cover source-backed ELK, hand-drawn output, WASM sizes, and Mermaid JS comparisons more repeatably.

### Fixed

- Fixed Journey raster rendering in the resvg pipeline. Thanks @vlasky for the contribution in [#6](https://github.com/Latias94/merman/pull/6).
- Fixed Flowchart hand-drawn decision-node silhouettes and other rough node shapes so `layout: elk`, `look: handDrawn`, and dark themes render more consistently.
- Fixed sanitized Flowchart click links, fallback text entity decoding, and several browser/host text-measurement edge cases that could affect exported SVG readability.
- Fixed Gantt `excludes` handling so diagrams that exclude every weekday, or otherwise produce a long run of excluded dates, fail with a parse error instead of looping during task date adjustment.
- Fixed WASM size-budget builds after dependency updates and made the size tooling respect `CARGO_TARGET_DIR` when locating build artifacts.
- Refreshed Kanban and Timeline layout snapshots to restore CI.

### Security

- Hardened `resvg_safe` SVG cleanup for raw SVG and rendered icon fragments by stripping active SVG elements, event-handler attributes, unsafe URL attributes, and unsafe style/presentation `url(...)` values while preserving same-document fragment paint/reference URLs and raster data images.
- Hardened diagram config and Mermaid style parsing against CSS injection while preserving trusted site-level compatibility options.
- Added raster security regressions for default PNG/JPG pixmap budgets, custom raster size limits, and oversized intrinsic SVG rejection before PDF conversion.
- Added a `Security Audit` GitHub Actions workflow for Rust dependency changes and weekly scheduled audit runs.

## [0.8.0-alpha.1] - 2026-06-10

This alpha starts the 0.8 line with a smaller, clearer feature surface and a real Typst package path. The default Rust crate behavior remains Mermaid-compatible, while no-default and Typst-oriented builds can now avoid host-only and full-config dependencies.

### Added

- Added an experimental `merman-typst-plugin` WebAssembly bridge and local Typst package surface. The package supports `#mermaid(...)` for embedded SVG images, `#show raw.where(lang: "mermaid"): show-mermaid-blocks(...)` for Mermaid fenced code blocks, `mermaid-svg(...)` for raw SVG export, `mermaid-result(...)` for structured render payloads, `validate-mermaid(...)` for validation-only workflows, and `error-mode: "panic" | "placeholder" | "text"` for draft-friendly error handling.
- Added `xtask build-typst-package`, which builds the Typst-compatible wasm and assembles `dist/typst/merman/<version>` with `typst.toml`, `lib.typ`, README, examples, licenses, and the wasm plugin.
- Started the Typst package on an independent `0.1.x` version track instead of locking it to Cargo prerelease versions, because Typst imports require numeric package versions.
- Added CI smoke coverage for the Typst package: package build, wasm ABI/size gate, example compilation, and `@preview` import smoke.
- Added Typst examples for basic usage, raw blocks, options, print-friendly output, slide-sized dark output, SVG export, and structured render results.

### Changed

- Consolidated `merman-core`'s public feature surface into coarse-grained profiles: `full`, `full-config`, `full-sanitization`, and `host`.
- Kept default builds Mermaid-compatible with `full + host`, while making `--no-default-features` a meaningful pure-WASM/Typst starting point.
- Split `merman-render`'s `core-full` forwarding from its host feature so Typst render builds can keep parser/layout/SVG support without pulling full config and sanitizer dependencies.
- Made render/layout timing and RoughJS seed-zero randomness deterministic in no-host wasm profiles, while preserving host behavior behind explicit host features.
- Collapsed the Typst wasm rendering surface to `render_svg_json` plus `validate_json`; the older direct `render_svg` export was removed before the Typst package was published so all Typst rendering uses one structured result path.

Feature guidance:

- Most Rust applications should keep defaults. That means `merman` still enables Mermaid-compatible full config/sanitization and host behavior.
- Use `default-features = false` when embedding the parser/core in a pure wasm environment that cannot import host time, random, URL, YAML, JSON5, or sanitizer dependencies.
- Enable `render` without `core-full` for Typst-like SVG rendering where the source and options are trusted or already normalized and package size matters.
- Enable `core-full` when you need Mermaid's broad config/frontmatter surface, YAML/JSON5 parsing, or full sanitizer parity.
- Enable `host` when the renderer should use local wall-clock behavior or host randomness. Leave it off for deterministic wasm output.

### WASM Footprint & Typst Compatibility

- Slimmed the pure/Typst-oriented core profile significantly. A Typst-compatible `wasm32-unknown-unknown` semantic probe built on `merman-core --no-default-features` measured **1,737,728 bytes raw** (**570,804 bytes gzip**), while the metadata probe measured **1,736,363 bytes raw** (**570,150 bytes gzip**).
- A core-only no-import probe measured **1,729,398 bytes raw** (**567,208 bytes gzip**).
- The Typst-oriented probe imports only Typst's two `wasm-minimal-protocol` host callbacks and no longer pulls `wasm-bindgen`, `js-sys`, `serde_yaml`, `json5`, `lol_html`, `url`, `uuid`, or `web-time` through the pure/no-default core path.
- The default minimal Typst package build (`render`, no `core-full`, no host`) now measures about **7.02 MB raw** and **1.93 MB gzip** and passes the Typst wasm ABI gate with only the two `wasm-minimal-protocol` imports.
- The opt-in full no-host Typst render build (`render + core-full`) measures **8,073,841 bytes raw** (**2,349,176 bytes gzip**) with the same Typst-only import surface.
- Added repeatable WASM size budgets for browser and Typst presets. `xtask wasm-size-matrix` now reports raw, stripped, gzip, and brotli bytes, and CI fails if preset budgets regress.
- Reduced the generated default `@mermanjs/web` `browser-full` package artifact by building with the workspace `wasm-size` profile through `wasm-pack --profile wasm-size`. The generated wasm dropped from **8,648,002 bytes raw** to **5,580,151 bytes raw**; the current compressed sizes are **2,135,543 bytes gzip** and **1,589,052 bytes brotli**.

### Fixed

- Corrected web package documentation to use the published `@mermanjs/web` npm package name.
- Avoided clipped Flowchart edge labels in Linux/Firefox browser previews. Thanks @aurabindo for reporting [#2](https://github.com/Latias94/merman/issues/2).
- Limited CSS override cleanup to `<style>` blocks and `style` attributes so ordinary SVG text and metadata containing `!important` stay intact.
- Scoped embedded icon IDs so repeated Flowchart and Architecture icons do not collide inside one SVG.
- Scoped Sankey generated IDs and Sequence debug markers for safer inline SVG embedding.

## [0.7.0] - 2026-06-09

Merman 0.7.0 is the first non-prerelease 0.7 line. It stabilizes the Mermaid 11.15-compatible headless rendering surface for broader editor, web, CLI, rustdoc, and native-binding use, while keeping parity and quality gates explicit.

### Breaking Changes

- Carries forward the 0.7 prerelease API changes: detector construction uses `for_pinned_mermaid_baseline()`, known-type parser methods use `*_with_type*`, raster sizing uses the new target-aware `RasterOptions`, and theme metadata APIs use the supported-theme naming.

### Added

- Added Venn diagram parsing, layout, and SVG rendering as beta coverage with upstream-backed fixtures and targeted SVG gates.
- Added host theme profiles and built-in editor-oriented theme presets so embedders can adapt diagrams to dark and themed host surfaces without rewriting per-diagram SVG output.
- Added theme discovery through Rust, WASM, FFI, UniFFI, and platform binding surfaces.
- Added copyable host-theme and stylized-theme Rust examples, plus broader theme smoke coverage across diagram families.
- Added a corpus-driven benchmark harness that compares native `merman`, `mermaid-rs-renderer`, and upstream Mermaid JS v11.15.0 with separate performance, coverage, missing, skipped, and error reporting.

### Changed

- Deepened render request planning, family metadata, headless operations, xtask comparison/admission flow, and theme role ownership so release-facing APIs rely on fewer implementation-era seams.
- Expanded playground theme preset support, share-state handling, preview status, and web package documentation around the published `@mermanjs/web` package.
- Updated release workflow examples and release documentation for the final `0.7.0` tag.

### Fixed

- Improved host-theme readability for labels, fallback text, ER relationship labels, requirement strokes, GitGraph branch/tag labels, and `resvg`-safe SVG output.
- Fixed GitGraph label vertical centering under non-default host themes.
- Fixed release-facing web package documentation that still referenced the unpublished `@merman/web` name.

## [0.7.0-alpha.2] - 2026-06-08

This alpha prepares the native, web, and editor-preview surfaces for external testing. It focuses on safer host integrations, clearer package APIs, and a smaller set of release-ready examples.

### Breaking Changes

- Replaced the stale Mermaid 11.12 registry constructors with `for_pinned_mermaid_baseline()`. Detector callers can also choose `pinned_mermaid_baseline_full()` or `pinned_mermaid_baseline_tiny()`.
- Renamed known-type parser methods from `*_as*` to `*_with_type*`, for example `parse_diagram_as_sync` -> `parse_diagram_with_type_sync`.
- Renamed theme metadata APIs to `supportedThemes()`, `supported_themes()`, and `merman_supported_themes_json()` to match the supported diagram metadata API.

### Added

- Added fixed-time render options for stable date-sensitive diagrams such as Gantt charts.
- Added copyable Rust examples, including a custom host output environment example.

### Changed

- Raised the MSRV to Rust `1.95`.

### Fixed

- Improved editor-preview stability for host apps such as Zed, including readable SVG and `resvg`-safe output.
- Hardened parser, layout, Graphlib/Dagre, sanitizer, and SVG cleanup paths against malformed or deeply nested input.
- Fixed Python wheel packaging so published wheels include native platform libraries.
- Fixed Flowchart zero-spacing defaults and class text preservation in preview/raster output.

## [0.7.0-alpha.1] - 2026-06-05

Merman 0.7 alpha.1 updates the renderer to Mermaid 11.15 compatibility and opens the first public surfaces for ASCII output, rustdoc rendering, web/WASM usage, and native FFI experiments.

### Breaking Changes

- Updated the compatibility target to Mermaid `11.15.0`. Refresh semantic, layout, or SVG goldens if your integration keeps parity snapshots.
- PNG/JPG raster output now applies a safety budget by default. Configure `RasterOptions`, `RasterSizeLimit`, or unbounded raster output for very large diagrams.
- `RasterOptions` gained target-aware sizing fields. Exhaustive struct literals should add `..Default::default()` or set the new fields explicitly.

### Added

- Added ASCII/Unicode rendering through `merman-ascii`, `merman::ascii`, and `merman-cli render --format ascii|unicode`.
- Added `merman-rustdoc` for rendering Mermaid fences and `include_mmd!` files as inline rustdoc SVG without injecting Mermaid JavaScript.
- Added the `@mermanjs/web` TypeScript/WASM package and a hosted playground with live editing, SVG export, Mermaid compare mode, diagnostics, benchmarks, and examples.
- Added experimental native bindings for C ABI, Flutter/Dart, Android JNI, Apple SwiftPM, and Python UniFFI.
- Added initial support for more Mermaid 11.15 diagram families, including TreeView, Ishikawa, and Event Modeling.

### Changed

- Theme handling now follows Mermaid 11.15 more closely, including supported theme metadata, `look`, `themeVariables`, and scoped `themeCSS`.
- Raster export plans output size before allocating buffers, while SVG output remains parity-oriented.

### Fixed

- Fixed many Mermaid 11.15 rendering gaps across Flowchart, Sequence, Class, Architecture, State, Block, Timeline, Pie, Radar, Treemap, Mindmap, ER, Journey, Requirement, Sankey, C4, and XY Chart.
- Fixed dark-host and custom-theme visibility issues for labels, notes, edges, clusters, and chart elements.
- Fixed deeply nested valid diagrams that could hit stack-sensitive parser or layout paths.
- Fixed oversized raster exports and JPG background handling.

## [0.6.0] - 2026-05-28

This release adds an opt-in SVG output pipeline for applications that need Mermaid-parity SVG by default but also need cleaner output for in-app previews, PNG/PDF export, or host-specific theming. Use `render_svg_sync` for parity snapshots, `SvgPipeline::readable()` when the SVG will be inlined and should keep readable fallback text, and `SvgPipeline::resvg_safe()` before rasterizing through `resvg` / `usvg`.

### Added

- Added `SvgPipeline::readable()` and `SvgPipeline::resvg_safe()` for callers that need fallback text, rasterizer-friendly SVG, or cleanup without changing default `render_svg_sync` output.
- Added host styling extension points: `SvgPostprocessor` for custom passes, `ScopedCssPostprocessor` for CSS injection, and `CssOverridePolicy::StripExistingImportant` for callers that want app styles to override Mermaid defaults. Postprocessors can read the diagram type, title, and root SVG id from `SvgPostprocessContext`.
- Expanded Zed-derived regression coverage for Sequence, Flowchart, ER, Gantt, Class, and raster fallback cases.
- Added crate-specific README pages for `merman-core`, `merman-render`, and `merman-cli`, including focused parsing, rendering, and CLI examples for docs.rs/crates.io users.
- Added a rendering guide in `docs/rendering/SVG_OUTPUT_PIPELINE.md` and a runnable `svg_pipeline` example:

  ```bash
  cargo run -p merman --features render --example svg_pipeline < fixtures/flowchart/basic.mmd > out.svg
  ```

  Library integrations can use the same pipeline directly. This example builds a typical editor/export pipeline: make the SVG `resvg`-friendly, allow host CSS to override Mermaid defaults, and scope the injected CSS to one diagram id.

  ```rust
  use merman::render::{
      CssOverridePolicy, HeadlessRenderer, ScopedCssPostprocessor, SvgPipeline,
  };

  let pipeline = SvgPipeline::resvg_safe().with_postprocessor(
      ScopedCssPostprocessor::new(
          r#"
  .node rect {
    stroke: #2563eb;
    stroke-width: 2px;
  }
  .merman-foreignobject-fallback-text {
    fill: #111827;
  }
  "#,
      )
      .with_override_policy(CssOverridePolicy::StripExistingImportant),
  );
  let renderer = HeadlessRenderer::new().with_diagram_id("host-diagram");
  let svg = renderer
      .render_svg_with_pipeline_sync("flowchart TD; A[API]-->B[DB];", &pipeline)?
      .unwrap();
  # let _ = svg;
  # Ok::<(), Box<dyn std::error::Error>>(())
  ```

### Changed

- Readable SVG helpers, raster helpers, and CLI raster export now use the shared SVG output pipeline; default `render_svg_sync` remains Mermaid-parity output with no consumer cleanup.
- `ScopedCssPostprocessor` now inserts host CSS after existing SVG styles when possible, so scoped host rules follow Mermaid defaults in cascade order.

### Fixed

- Fixed Architecture arrowheads on diagonal edges so they follow the rendered line direction.
- Fixed readable/raster output for Mermaid HTML labels: fallback text now handles literal `\n`, avoids double-escaped entities such as class generics, and keeps useful styling context for host CSS.
- Fixed sequence diagrams with keyword-like participant ids such as `AS`, `END`, `RECT`, or `loop`.
- Hardened `SvgPipeline::resvg_safe()` against common `usvg` / `resvg` incompatibilities, including unsupported CSS, animation declarations, invalid visual attributes, empty rectangle placeholders, CSS `deg` units, and non-finite values.

## [0.5.0] - 2026-05-19

This release is mostly about rendering fidelity and the render pipeline. If you render diagrams to SVG, PNG, JPG, or PDF, the main difference is fewer label, sizing, and viewport mismatches against Mermaid 11.12.3. The public semantic JSON API stays available, while render-only paths now avoid more of the old JSON round trip.

### Added

- Sequence diagrams can now measure and render KaTeX/math labels in actors, messages, notes, boxes, and block labels when the Node KaTeX backend is available.
- Added release and parity tooling for maintainers: stricter SVG parity verification, root viewport audits, override growth checks, and root-delta reports across diagram families.
- Added benchmark and migration notes for the typed render-model work, including current performance baselines for render-heavy paths.

### Changed

- Render-only flows now use typed render models across more diagram families instead of repeatedly converting through semantic JSON. This covers Sequence, Kanban, Gantt, Pie, Packet, Timeline, Journey, Requirement, Sankey, Radar, Info, ZenUML, QuadrantChart, GitGraph, Treemap, Block, and ER.
- Flowchart, Sequence, GitGraph, State, Mindmap, Requirement, Journey, Timeline, ER, Architecture, and Class rendering now match Mermaid 11.12.3 more closely for HTML labels, SVG text, icons, titles, actor/message/note sizing, styled labels, and root viewports.
- Render config parsing is shared across layout and SVG rendering, including numeric strings and CSS `px` values.
- Class, Sequence, Architecture, and shared text rendering code were split into smaller modules. This should make future parity fixes easier without changing the public API.
- Hot render paths avoid several unnecessary clones and temporary allocations, especially in Sequence, Flowchart, Class, and typed render-model dispatch.

### Fixed

- Fixed Flowchart HTML label measurement for repeated short glyph runs, multi-hyphen labels, icon labels, custom FontAwesome fallbacks, subgraph titles, fork/join shapes, and numeric spacing config.
- Fixed GitGraph branch, commit, tag, title, theme-font, and seeded auto-id behavior so generated SVGs line up more closely with Mermaid's parse-before-render pipeline.
- Fixed Sequence title, actor, message, note, block, line-break, font-size, and math-label sizing cases that could produce incorrect output bounds.
- Fixed State, Mindmap, ER, Journey, Requirement, Timeline, and Architecture sizing edge cases that affected exported SVG viewport dimensions.
- Removed many production `unwrap` and `expect` paths from parser, layout, and render code and replaced them with explicit error handling or safer control flow.

### Removed

- Removed the obsolete `parse_diagram_for_render_sync` compatibility API and its async alias. Use `parse_diagram_for_render_model_sync` for render-optimized parsing, or `parse_diagram_sync` when you need semantic JSON.
- Removed old Mindmap and State JSON-for-render helper paths.
- Removed the stale `merman-render/flowchart_root_pack` experimental debug feature.
- Removed the generated Class root-viewport table after typed calibration covered those cases.

## [0.4.0] - 2026-03-12

### Added

- `xtask`: support custom fixture roots in SVG baseline generation/comparison, add Markdown-aware text measurement, and integrate an opt-in Node/Puppeteer KaTeX path when `tools/mermaid-cli` is available.
- Docs: expand contributor guidance for root viewport (`parity-root`) checks and text-measurement alignment.
- Tests/Fixtures: add a broad parity corpus covering font-size precedence, HTML label wrapping, Markdown `<br/>` continuations, unknown XML entities, KaTeX flowcharts, text-style overrides, and root viewport probes across multiple diagram types.

### Changed

- Text parity work now consolidates large amounts of fixture-derived width/height/padding data into generated `*_text_overrides_11_12_2` tables instead of leaving diagram-specific literal branches inline across layout/render code.
- SVG/style precedence now follows Mermaid more consistently: `themeVariables.fontSize` and `themeVariables.fontFamily` win where upstream uses them, and parity tooling captures more text-style drift during SVG comparison.

### Fixed

- Text/Markdown: align shared HTML/SVG text handling with Mermaid for inline code, failed `__` delimiter runs, paragraph-vs-raw-block HTML labels, punctuation-heavy URL wrapping, hyphenated-token min-content width, and trailing whitespace height edge cases.
- Flowchart: align HTML/SVG label wrapping, class/style text application, entity decoding, edge-label DOM/background/root bbox behavior, and complete the upstream Cypress new-shapes strict-XML buckets.
- Class: reduce strict-XML drift across note labels, namespaces, generics, relations/cardinality terminals, style propagation, annotation-driven sizing, and SVG/HTML title/member width measurement.
- ER: align relationship-label Markdown/backtick handling, root `htmlLabels` semantics, and entity/root font-size precedence with Mermaid baselines.
- State/Class/Mindmap/Kanban/Architecture: align remaining HTML label widths, wrapping-width handling, shared text constants, width parsing, and icon/service label fallback geometry between layout and SVG render.
- Block: complete strict XML parity for the Mermaid block corpus and align remaining marker-aware terminals, `space:N` handling, HTML label sizing, and shape-specific geometry.
- Requirement/GitGraph/Timeline/Treemap/Sequence/Sankey/C4/Journey/Pie/Radar/XYChart/Gantt: move repeated text constants into generated overrides and close the remaining text-geometry, viewport, and font-size precedence gaps that affected parity fixtures.
- Theme/CSS: stop implicitly applying `base` defaults under `theme=default`, seed Mermaid-like base/neutral xychart defaults, and prefer `themeVariables.fontFamily` in emitted root SVG styles.
- Core/Layout internals: clean the remaining strict Clippy offenders in `dugong-graphlib`, `dugong`, and parser helper code, and scope vendored `manatee` FCoSE lint exceptions to the algorithm module so current stable Clippy stays actionable outside the imported numeric code.
- Toolchain/CI: pin the workspace Rust toolchain to `1.87.0` and make CI install the same version explicitly, so release and local checks stop drifting with floating `stable`.
- Toolchain/CI: drop GitHub Actions `cargo fmt` / `cargo clippy` steps for now so release CI focuses on build, tests, and parity checks while the remaining render hot spots are still being aligned.
- Maintenance: normalize `rustfmt` output in parity/text/timeline/xtask helpers so the pinned toolchain now passes workspace format checks without local-vs-CI drift.

## [0.3.0] - 2026-03-02

### Added

- Promoted additional in-scope deferred fixtures into the committed corpus (state parser specs, flowchart icon specs, class diagram specs, and math examples) and generated upstream SVG baselines.

### Fixed

- Architecture: refresh compound bounds after FCoSE spring iterations before applying `relocateComponent`-style centering (fixes `parity-root` root `max-width` drift in deep compound/group fixtures).
- Flowchart: unescape quoted string labels (e.g. Windows paths like `C:\\Temp\\...`) and preserve Unicode punctuation in label text.
- `xtask compare-flowchart-svgs`: skip ELK flowchart fixtures requested via `layout: elk` / `flowchart.defaultRenderer=elk` (prevents layout failures while ELK parity is deferred).
- Flowchart: align icon node shape rendering with upstream Mermaid (`icon` vs `iconSquare`) to avoid NaN path data and restore SVG DOM parity for AWS icon fixtures.
- Flowchart: improved `iconSquare` RoughJS path parity (rounded-rect path structure) for upstream icon shape fixtures.
- Class: align `htmlLabels` split semantics more closely with Mermaid: notes now respect global `htmlLabels` + class padding, while relation title labels switch to SVG `<text>/<tspan>` + background groups only when `flowchart.htmlLabels=false` is explicitly active.
- Class: render `htmlLabels: false` labels via SVG `<text>/<tspan>` (avoid `<foreignObject>` DOM mismatches in parity baselines).
- Text: closer-to-upstream Mermaid Markdown tokenization for flowchart SVG labels and layout measurement (fixes underscore/emphasis boundary edge cases).
- Radar: fixed detailed-entry parsing so decimal values like `3.2` are not misparsed as axis `3` with value `0.2`.
- Treemap: tightened header parsing to match Mermaid CLI (`treemap:` / `treemap utilities` now fail) and preserved the upstream behavior where trailing whitespace-only lines are treated as a syntax error.
- `xtask audit-gaps`: avoid trimming trailing whitespace when parsing deferred fixtures (prevents false “parse OK” on grammars like Treemap that treat trailing whitespace-only lines as an error).
- `xtask audit-gaps`: added `--check-upstream-render-deferred-ok` to identify promotable deferred fixtures (in-scope + upstream render OK).
- `xtask` SVG DOM compares: further reduced noisy `parity-root` root viewport diffs by snapping `max-width`/`viewBox` to a coarser lattice (0.25px).
- `xtask gen-upstream-svgs` / `compare-state-svgs`: allow generating/validating upstream baselines for renderable state parser fixtures while skipping the known upstream-crashing `upstream_state_parser_spec` fixture.
- Architecture: improved compound/nesting layout alignment by extending the FCoSE port with a compound graph model and closer-to-upstream bounds/centroid propagation behavior.
- Architecture: improved edge parsing/modeling compatibility (including `lhsInto`/`rhsInto` metadata when present).
- Architecture: removed fixture-id keyed label wrapping/formatting special-cases by tightening `createText(...)`-like SVG label wrapping and matching Mermaid CLI attribute newline serialization (`&#10;`).
- `xtask` SVG DOM compares: stabilized anonymous edge wrapper ordering for Architecture and reduced non-actionable text diffs caused by line wrapping sensitivity.
- README: fixed the Stress gallery Architecture fixture reference and refreshed the Architecture showcase render.

### Not Released / WIP

- Architecture: geometry-level parity (placements, viewport, and routing coordinates) is still being aligned to upstream Cytoscape/FCoSE. SVG DOM parity is compared in `dom-mode parity`, so expect occasional layout snapshot churn while we tighten numeric fidelity.
- Flowchart: HTML-label `$$...$$` (KaTeX) fixtures now participate in strict DOM parity via the opt-in `NodeKatexMathRenderer`; only environments without the local `tools/mermaid-cli` toolchain still fall back to non-math comparisons.
- Flowchart: `flowchart-elk` layout is not implemented yet; compare tooling skips those fixtures (still kept in the corpus for parser coverage).
- `merman-core`: dropped support for legacy Architecture edge shorthand (e.g. `a L--R b`, `a (L--R) b`) to align with Mermaid@11.12.3's Langium parser; use port-colon syntax instead (e.g. `a:L -- R:b`).
- `merman-render`: introduced a pluggable `MathRenderer` interface for `$$...$$` math labels (no default KaTeX backend; pure-Rust remains the default).
- `xtask`: added `audit-gaps` to summarize parser-only fixtures and deferred corpus status (helps drive “missing implementation” work off reproducible reports).
- `xtask audit-gaps`: optionally probe upstream renderability for parser-only fixtures via Mermaid CLI (flags: `--check-upstream-render`, `--upstream-timeout-secs`).

## [0.2.0] - 2026-02-26

### Added

- Imported additional upstream fixtures from Cypress and package tests (requirement, gantt, ER, flowchart, sequence, state, class, quadrantchart, xychart, radar, kanban, architecture, block, mindmap, timeline) to expand SVG parity coverage.
- Imported additional upstream fixtures from Mermaid's parser package tests (architecture, gitgraph, info, packet, pie) to expand SVG parity coverage.
- Imported upstream HTML demo fixtures (flowchart, sequence, quadrantchart, sankey, xychart) to expand golden-driven parity coverage.

### Fixed

- Improved `<foreignObject>` readability fallback for raster outputs (PNG/JPG/PDF): remove the white text outline overlay and render a semi-transparent `.labelBkg` background when present (closer to upstream Mermaid defaults).
- Reduced cross-platform SVG DOM drift in `parity-root` compares by snapping root `style` `max-width` and `viewBox` to a stable lattice.
- Further reduced `parity-root` drift by bias-snapping root `max-width` and masking `viewBox` origin (x/y) while still tracking viewport size changes (w/h).
- Block: aligned `doublecircle` SVG structure to match upstream Mermaid DOM output.
- Aligned C4 `sprite` rendering with upstream Mermaid: only `person`/`external_person` emit `<image>` sprites.
- ER: align Markdown formatting in entity labels even when the entity has no attributes.
- Flowchart: preserve cyclic self-loop helper mid-edge labels (fixes missing self-loop label DOM).
- Pie: support `accTitle:` / `accDescr:` on the header line (as accepted by upstream Mermaid parser tests).
- `import-upstream-pkg-tests`: avoid failing the import when all candidates are skipped (still prints a skip summary).
- `import-upstream-pkg-tests --with-baselines`: defer fixtures that fail upstream baseline generation / render as upstream error output under `fixtures/_deferred/` (keeps the corpus without breaking parity gates).
- Reduced churn during `import-upstream-docs --with-baselines` by skipping blank-info code fences that lack an explicit Mermaid diagram directive (e.g. `flowchart` / `graph`).
- Reduced churn during `import-upstream-cypress --with-baselines` by deferring out-of-scope class fixtures (`htmlLabels=false`, `layout=elk`, `look!=classic`) under `fixtures/_deferred/`.
- Improved `import-upstream-pkg-tests` Mermaid source extraction to handle `"..."` / `'...'` literals and template strings with `${...}` interpolation.
- Sequence: render diagram titles from metadata/frontmatter when the semantic model title is empty (aligns upstream HTML demos).
- Sequence: adjusted wrapped note line breaks to match upstream Mermaid `wrapLabel(...)` behavior (11.12.3 baselines).
- QuadrantChart: derive default theme colors from `themeVariables` (including `hsl(...)`/hex parsing) to match upstream theme behavior.

### Changed

- Refreshed README showcase renders after parity updates (architecture/mindmap/sankey/gantt).
- CI: run `parity-root` SVG DOM comparisons as a non-blocking check on Ubuntu (keeps `parity` as the gate).
- Documented that the root viewport override baselines track Mermaid 11.12.3 (override module filenames still use the historical `*_11_12_2.rs` suffix).
- Updated upstream Mermaid baselines to 11.12.3 and refreshed `fixtures/upstream-svgs/**`.
- `import-upstream-html`: flowchart fixtures containing `$$...$$` math labels now use the stable `*_katex` suffix and participate in full SVG DOM parity when the local KaTeX backend is available.
- Deferred upstream HTML treemap demos that render as upstream error output under `fixtures/_deferred/` (avoid permanently failing parity gates).

### Removed

- Removed `mermaid-rs-renderer` (`mmdr_`) fixtures and baselines from this repository; fixtures are now sourced only from upstream Mermaid.

## [0.1.0] - 2026-02-22

### Added

- Headless Mermaid parsing and semantic JSON output (`merman-core`).
- Headless layout + SVG rendering with DOM parity gates against upstream baselines (`merman-render`).
- Ergonomic wrapper crate for UI integrations (`merman`, feature-gated via `render` / `raster`).
- CLI for detection, parsing, layout, and rendering (`merman-cli`).
- Raster outputs (PNG/JPG/PDF) via pure-Rust SVG conversion (`resvg` / `svg2pdf`).
- Golden snapshots and parity tooling (`xtask`, `fixtures/**`, `docs/alignment/STATUS.md`).
- ZenUML headless compatibility mode (subset translated to `sequenceDiagram`; not parity-gated).
- Local performance regression tracking via Criterion (`cargo bench -p merman --features render --bench pipeline`).

### Changed

- SVG renderer implementation is organized under `svg::parity` to reflect the upstream-as-spec intent.
- State diagram root viewport (`viewBox`/`max-width`) defaults to SVG-emitted bounds scanning (closest to browser `getBBox()`); set `MERMAN_STATE_VIEWPORT=layout` to use layout-derived bounds.
