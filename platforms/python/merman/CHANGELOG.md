# Changelog

All notable changes to the Python package will be documented in this file.

The format is based on Keep a Changelog, and this package follows the merman workspace version.

## [0.14.0] - 2026-12-26

### Added

- Expose binary [DrawListBin v1](../../../docs/rendering/DRAW_LIST.md#drawlistbin-v1-mdlb) rendering via `draw_list_binary(source, options_json=None)` on both `Merman` and `MermanEngine`, and add the typed `MermanCompatibility` enum alongside `svg_options_json(...)` while keeping Options JSON v4 and UniFFI 8. ([#632](https://github.com/Latias94/merman/pull/632))

### Changed

- Upgrade bundled wheels to UniFFI `0.33.0`, `fonttide 0.5.0`, `merman-usvg`/`merman-resvg 0.51.0`, `merman-krilla`/`merman-krilla-svg 0.9.0`, and `skrifa 0.50.0`, eliminating `ttf-parser` (`RUSTSEC-2026-0192`) completely and shrinking wheel size with `opt-level = "s"` + fat LTO (keeping `O3` layout/render kernels). ([#620](https://github.com/Latias94/merman/pull/620), [#631](https://github.com/Latias94/merman/pull/631), [#634](https://github.com/Latias94/merman/pull/634), [#636](https://github.com/Latias94/merman/pull/636))
- Polish Shoal layout geometry and family visuals vs. Pele 1.13 and accelerate large-diagram parsing, layout, SVG emission, and direct `MDLB` encoding. ([#618](https://github.com/Latias94/merman/pull/618), [#629](https://github.com/Latias94/merman/pull/629), [#633](https://github.com/Latias94/merman/pull/633), [#635](https://github.com/Latias94/merman/pull/635), [#637](https://github.com/Latias94/merman/pull/637))

### Fixed

- Fix Shoal orthogonal/elbow/basis curve routing (all 12 Mermaid curve styles in Shoal and `step*` in Compact SVG), State pseudostate rendering, and XML 1.0 surrogate/PI validation. Fixes [#604](https://github.com/Latias94/merman/issues/604). ([#628](https://github.com/Latias94/merman/pull/628), [#636](https://github.com/Latias94/merman/pull/636))

## [0.13.1] - 2026-12-19

### Added

- Add optional keyword-only `prefer_shoal` and `compatibility` parameters to `svg_options_json(...)` for mixed-family and Mermaid 12 configuration while preserving Options JSON v4 and UniFFI 8.
- Emit structured `merman.render.unsupported_layout_backend` and `merman.render.unsupported_layout_construct` diagnostic details on rejected explicit layouts.

### Changed

- Upgrade bundled wheel dependencies to `fonttide 0.4.0` (`read-fonts`), `merman-krilla 0.8.5` (`harfrust`), and `granit-parser 3.1.1`, removing `rustybuzz` (`RUSTSEC-2026-0206`) and non-math `ttf-parser` (`RUSTSEC-2026-0192`).

### Fixed

- Honor explicit `prefer_shoal=True` under `compatibility="mermaid-12"` while keeping `profile="auto"` on Parity and defaulting omitted or `null` `prefer_shoal` to legacy layout.

## [0.13.0] - 2026-12-18

### Added

- Render JSON and YAML trees and `c4-beta` blocks under Mermaid 13. Compact SVG and DrawList v1 cover all 35 families.
- Select Shoal for Mindmap and EventModeling. Calibrated Arimo metrics improve label sizing.
- In Mermaid source configuration or `site_config.theme`, `auto` and `classic` select `default`, and `classic-dark` selects `dark`.

### Changed

- ASCII and Unicode support 35 terminal families (34 diagrammatic and `Info` as structured text) without trailing record dumps. Narrow viewports can request readable fallback text on demand in `Plain` mode only.
- Prebuilt wheels prefer Shoal for 11 families. Competing labels use less vertical space and captions follow curved edges more closely.
- Omitting `svg.profile` keeps Mermaid 12.4.1 Parity. Try Auto with `client.render_svg(source, '{"svg":{"profile":"auto"}}')`.
- Auto selects Compact for plain diagrams and Parity for explicit HTML labels, Sankey gradients and hand-drawn looks. Compact draws sharper Class borders.
- Use `"compatibility":"mermaid-12"` for legacy input and layouts or `"layout":{"prefer_shoal":false}` to disable implicit Shoal alone. Options JSON v4 and UniFFI 8 carry forward.
- With `compatibility: "mermaid-12"`, `svg.profile: "auto"` resolves to Parity and explicit `"compact"` is rejected.
- Mermaid 13 rejects YAML anchors, aliases and unavailable explicit layouts by default. Interactive `maxEdges` rises to 5,000, while Constrained and `mermaid-12` retain 500.

## [0.12.5] - 2026-12-16

### Changed and fixed

- Tighten Mermaid `12.4.1` and `@mermaid-js/parser@2.0.1` parser, directive, frontmatter, markup-sanitizer, and editor-rename validation across 22 diagram families in all five prebuilt Python wheels, and adopt `fonttide 0.3.3` (bringing DirectWrite, Core Text, and Fontconfig discovery cache acceleration, OS/DPI-aware CJK generic-family presets, and cooperatively cancellable registry locking) while keeping UniFFI binding API `8` and Options JSON schema `4`.

## [0.12.4] - 2026-12-12

### Changed and fixed

- Enrich bundled Rust runtime parse diagnostics across all five prebuilt Python wheels with source-backed related opener spans, actionable help hints, and enabled-header typo suggestions, and adopt `fonttide 0.3.0` for improved cross-platform CJK, UVS/IVS, and localized family resolution while keeping UniFFI binding API `8` and Options JSON schema `4`.

## [0.12.3] - 2026-12-09

### Changed and fixed

- Harden JSON options and theme deserialization across all five prebuilt Python wheels by upgrading the bundled Rust runtime to `serde_json 1.0.157` ([RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649.html), [RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650.html)) and refreshing compatible runtime dependencies (`serde 1.0.230`, `unicode-segmentation 1.14.0`, `imagesize 0.15.0`) while retaining UniFFI binding API `8` and Options JSON schema `4`. [#582](https://github.com/Latias94/merman/pull/582), [#585](https://github.com/Latias94/merman/pull/585)

## [0.12.2] - 2026-12-07

### Added

- Expand `draw_list_json()` (`DrawList v1`) and `svg_options_json(profile="compact" | "auto")` from 9 to **20 native diagram families**, adding Pie, Radar, Railroad, TreeView, Treemap, Gantt, Timeline, GitGraph, Agentflow, Journey, and C4 alongside Flowchart, Sequence, Class, State, ER, Kanban, Packet, QuadrantChart, and XYChart (`schemaVersion: 1` unchanged). [DrawList v1 guide](../../../docs/rendering/DRAW_LIST.md), [Scenario tiers](../../../docs/integrations/SCENARIO_TIERS.md), [#568](https://github.com/Latias94/merman/pull/568), [#569](https://github.com/Latias94/merman/pull/569), [#572](https://github.com/Latias94/merman/pull/572), [#574](https://github.com/Latias94/merman/pull/574)

### Changed and fixed

- Preserve certified SVG origin metadata across `svg.profile: "auto"` and inline pipelines, deduplicate `XYChart` compact clips, and align hand-drawn slanted hachures, pattern fillers, near-360° SVG arcs, solid paths, and ellipse bounds with RoughJS `4.6.6` (`roughr-merman 0.12.8`) while retaining UniFFI binding API `8` and Options JSON schema `4`. [#570](https://github.com/Latias94/merman/pull/570), [#577](https://github.com/Latias94/merman/pull/577)

## [0.12.1] - 2026-12-06

### Added

- Add `svg_options_json(profile=..., layout_backend=..., base_options_json=...)` to select `"parity"`, `"compact"`, or `"auto"` SVG profiles and default layout backends in Options JSON v4 while preserving sibling options. See [Scenario tiers](../../../docs/integrations/SCENARIO_TIERS.md) and [Choosing modes](../../../docs/integrations/CHOOSING_MODES.md) for host and mode selection guidance. [#561](https://github.com/Latias94/merman/pull/561)
- Expand `draw_list_json()` (`DrawList v1`) from 5 to 9 native diagram families, adding Kanban, Packet, QuadrantChart, and XYChart alongside Flowchart, Sequence, Class, State, and ER. [#561](https://github.com/Latias94/merman/pull/561)

### Changed and fixed

- Inherit dual-lane Flowchart/Shoal parsing and layout speedups, `svg.profile` / `layout.backend` binding support, and fixed Parity SVG geometry for `packet` and `quadrantChart` under native fonts while retaining UniFFI binding API `8` and Options JSON schema `4`. [#558](https://github.com/Latias94/merman/pull/558), [#561](https://github.com/Latias94/merman/pull/561)

## [0.12.0] - 2026-12-04

### Breaking changes

- Upgrade the wheel and native library together and migrate Options JSON from schema `3` to `4` for Theme v2 (21 built-in presets, 31 Light/Dark appearances, `overrides[].data`; Python TypedDicts use `ThemeDocument` and `ResolvedTheme`). Use `export-theme-preset` and `resolve-theme` through `execute()`, and read `theme_outcome` in graphical operation metadata. UniFFI binding API remains `8`. [Theme v2 guide](../../../docs/rendering/custom-diagram-themes.md), [Theme v1 to v2 migration](../../../docs/migrations/theme-v1-to-v2.md), [Binding options](../../../docs/bindings/OPTIONS_JSON.md#diagram-theme)

### Added

- Add `render_svg_result` for one-shot and reusable SVG results with operation metadata, plus `draw_list_json` on both the top-level API and `MermanEngine` to export versioned `DrawList v1` JSON (with optional `draw_list.expand_markers`) for currently supported Flowchart, Sequence, Class, State, and ER diagrams (unsupported families and constructs fail closed; coverage will expand in future releases). Generated type stubs cover these methods, engine context managers, structured binding errors, and the `merman.theme` helpers. [SVG output pipeline](../../../docs/rendering/SVG_OUTPUT_PIPELINE.md#native-drawlist-v1), [#430](https://github.com/Latias94/merman/pull/430), [#475](https://github.com/Latias94/merman/pull/475), [#484](https://github.com/Latias94/merman/pull/484), [#539](https://github.com/Latias94/merman/pull/539), [#540](https://github.com/Latias94/merman/pull/540)
- Expose the Theme v2 contrast grade, polarity notices, and rows plus expanded and contrast-fixed documents. [#474](https://github.com/Latias94/merman/pull/474), [#476](https://github.com/Latias94/merman/pull/476)
- Support `svg.native_math_fallback` (`"strict"`, `"source-text"`, or `"drop"`) with `native_math_fallback` operation metadata, and `svg.outlines` on custom wheels compiled with `outlined-svg`. [#533](https://github.com/Latias94/merman/pull/533), [#534](https://github.com/Latias94/merman/pull/534)

### Changed and fixed

- Advance to Mermaid `12.4.1`, including containment-cycle recovery, crowded ELK arrowhead spreading, HTML label overflow across graph backends, Flowchart inline class/shape-data and concatenated label fixes, Unicode LB30 East Asian line breaking, Theme v2 ASCII palette alignment, and geometry and contrast fixes across diagram families. [Mermaid 12.4 migration](../../../docs/migrations/mermaid-12-4.md), [#457](https://github.com/Latias94/merman/pull/457), [#459](https://github.com/Latias94/merman/pull/459), [#460](https://github.com/Latias94/merman/pull/460), [#461](https://github.com/Latias94/merman/pull/461), [#480](https://github.com/Latias94/merman/pull/480), [#533](https://github.com/Latias94/merman/pull/533)
- Harden streaming icon-registry preflight, FFI error/UTF-8 result contracts, wheel checksums, Python 3.15 `TypedDict` stub resolution, and workspace-wide parser, layout, and renderer resource bounds while reducing rendering latency and allocations across layout backends. [#438](https://github.com/Latias94/merman/pull/438), [#474](https://github.com/Latias94/merman/pull/474), [#525](https://github.com/Latias94/merman/pull/525), [#531](https://github.com/Latias94/merman/pull/531), [#532](https://github.com/Latias94/merman/pull/532), [#541](https://github.com/Latias94/merman/pull/541)
- Default `svg.pipeline: "resvg-safe"` to static palette generation (omitting unused Flowchart/Agentflow/Swimlane container palette CSS rules; visually unchanged, smaller SVG snapshots). [#471](https://github.com/Latias94/merman/pull/471)
- Custom wheel builds can opt into Shoal with `layout-shoal`. The prebuilt wheel layout selection is unchanged.

## [0.11.0] - 2026-11-21

### Breaking changes

- Upgrade the wheel as a unit for UniFFI binding API `8`. Use `binding_api_version_v8()` in direct integrations and regenerate custom wrappers from the source used to build the native library. [Binding migration](../../../docs/migrations/render-reuse-host-integration.md#refresh-wrappers-and-runtime-artifacts), [#323](https://github.com/Latias94/merman/pull/323)
- Read ASCII output schema `4` with `primary_overflowed` and `emitted_overflowed` in place of `overflowed`. Primary dimensions, layout profile, and primary overflow are all `None` when no primary layout was produced. [ASCII report migration](../../../docs/migrations/render-reuse-host-integration.md#ascii-output-schema-3-to-4)

### Added

- Render more families with `render_ascii`, including Gantt timelines, GitGraph branches, and Packet bit grids. Set `ascii.graph_presentation` to `adaptive` with Plain output to recover complete text records for supported graphs when routing runs out of search steps or ports. [Terminal support matrix](../../../docs/rendering/ASCII_SUPPORT_MATRIX.md), [#317](https://github.com/Latias94/merman/pull/317), [#323](https://github.com/Latias94/merman/pull/323), [#324](https://github.com/Latias94/merman/pull/324)
- Replay the Gantt Today Marker with `fixed_unix_millis` and `fixed_local_offset_minutes` in binding options. [#312](https://github.com/Latias94/merman/pull/312)

### Changed and fixed

- Accept leading dots, punctuation, and literal ampersands in Flowchart IDs and render compact links with mixed endpoint markers using Mermaid's stroke and length. Avoid false `resvg-safe` selector-budget errors on large Flowchart and Class diagrams. [#313](https://github.com/Latias94/merman/pull/313), [#329](https://github.com/Latias94/merman/pull/329), [#330](https://github.com/Latias94/merman/pull/330)

## [0.10.0] - 2026-11-12

Cumulative changes since the latest stable Python package, `0.9.3`. Python and native Merman both use stable version `0.10.0`; see the [stable upgrade guide](../../../docs/release/V093_TO_V0100_UPGRADE_GUIDE.md) for the complete migration.

| Upgrading from | Next step |
| --- | --- |
| `0.9.3` | Apply the breaking changes below and refresh output snapshots. |
| `0.10.0a1` or `0.10.0a2` | Review the guide's remaining contract and theme-catalog changes. |

### Breaking changes

- Upgrade the generated Python wrapper and native library as one wheel; regenerate both from the same source revision for custom builds. Direct UniFFI binding API remains `7`, independently of the JSON schema changes.
- Migrate Options JSON from schema `2` to `3`: replace `presentation` styling with top-level `theme`, use `raster.matte` and `pdf.page_paint` for custom export backgrounds, and remove retired presentation-profile and host-owned CSS/security fields. Replace `presentation_catalog_json()` with `theme_catalog_json()`.
- Update analysis-facts decoders from schema `2` to `3` for required per-diagram `appearance` declarations with source provenance and UTF-8 byte spans. Render metadata separately uses `theme_execution_evidence.version: 2` with required nullable `materialized_theme`; preserve unknown evidence versions as opaque data. [#277](https://github.com/Latias94/merman/pull/277)
- Custom text measurers must handle `html-line-height` (operation `22`) with a length result or return `None` for fallback. Text-measurement protocol remains `1`. [#249](https://github.com/Latias94/merman/pull/249)
- For `edge-geometry-json`, replace operation-local `max_svg_bytes` with `max_geometry_json_bytes` and remove SVG-element/backend overrides. The geometry payload remains schema `1`; see the [resource migration](../../../docs/migrations/render-reuse-host-integration.md#migrate-edge-geometry-budgets).
- Handle formula rejection under `constrained`, or choose `interactive` or an appropriate trusted policy with host execution and memory limits. Installing a math-capable wheel does not relax resource admission.

### Added

- Apply optional themes from 11 design groups with 14 concrete presets, including `paper-cut`, `carbon-copy`, and `pop-art`, or import editable JSON. Core colors and fonts reach all 34 diagram families, respecting source-owned styles and the typography used to measure labels. Presets retain alpha maturity; effects and output support depend on the family, shape, look, and target. See the [theme guide](../../../docs/rendering/custom-diagram-themes.md) and [coverage limits](../../../docs/rendering/diagram-theme-coverage.md). [#178](https://github.com/Latias94/merman/pull/178), [#277](https://github.com/Latias94/merman/pull/277), [#299](https://github.com/Latias94/merman/pull/299)
- Keep light and dark appearances in one schema-1 recipe. Editor, Gruvbox, and Ayu are paired designs; catalog consumers read `appearances` and each `concrete_preset_id`. Use `export-theme-preset-json` and `materialize-theme-json` through `execute()` to retain editable recipes and validate every appearance. Resolve Follow-app policy in Python before selecting `light` or `dark`. See the [authoring example](examples/theme_authoring.py). [#284](https://github.com/Latias94/merman/pull/284)
- Install five native wheels without Rust on macOS ARM64/x86-64, GNU Linux ARM64/x86-64, or Windows x86-64. Linux requires glibc `2.28+`; Python remains `3.9+`. The ordinary wheel includes SVG math, Cytoscape/ELK, ASCII, and analysis, while PNG/JPEG/PDF encoders and system font discovery remain absent. See the [package guide](README.md). [#265](https://github.com/Latias94/merman/pull/265), [#266](https://github.com/Latias94/merman/pull/266)

### Changed and fixed

- Refine Cyberpunk with clear neutral text and restrained neon contours, and Ghibli with warm paper, sage surfaces and independent chart inks. Both add dedicated Flowchart, Sequence and XY Chart styling while retaining editable recipe export. [#302](https://github.com/Latias94/merman/pull/302)
- Advance from Mermaid `12.1.0` to `12.3.0`, including timed Flowchart Step edges, numbered badges, nine `bpmn-*` shapes, and updated Swimlane and Usecase behavior. Static output retains Step edges and badges without browser animation. Review snapshots for ELK `0.12.1` routing, label clearance, containers, and packing; see the [Mermaid migration](../../../docs/migrations/mermaid-12-3.md). [#277](https://github.com/Latias94/merman/pull/277)
- Correct Class, Sequence, and State source handling and label geometry; semantic/layout JSON preserves the selected Mermaid numeric behavior. ASCII Flowchart feedback edges route around occupied geometry, and Sequence accepts `and` sections in `par_over`. [#282](https://github.com/Latias94/merman/pull/282), [#286](https://github.com/Latias94/merman/pull/286), [#287](https://github.com/Latias94/merman/pull/287), [#294](https://github.com/Latias94/merman/pull/294), [#297](https://github.com/Latias94/merman/pull/297)

## [0.10.0a2] - 2026-11-06

Changes since `0.10.0a1`, corresponding to Merman `0.10.0-alpha.2`. See the [host installation guide](../../../docs/release/PREBUILT_PRODUCTS.md) for independently verified package availability.

### Breaking changes

- Upgrade the generated Python wrapper and native library together as one wheel; regenerate both from the same source revision for custom builds. Direct UniFFI API `7` and Options JSON schema `3` are unchanged, but the JSON contracts below require matching wrapper/runtime artifacts.
- Update analysis-facts decoders from schema `2` to `3`. Every diagram requires an `appearance` sibling of `syntax`, tagged `known` or `unknown`; known theme, font and look declarations include frontmatter/directive provenance and original diagram-local UTF-8 byte spans. Source declarations describe configuration, not the executed render. See the [contract migration](../../../docs/release/UNRELEASED_CONTRACT_VERSIONS.md#source-appearance-and-render-evidence-follow-up). [#277](https://github.com/Latias94/merman/pull/277)
- Update custom render-metadata decoders for `theme_execution_evidence.version: 2` and required nullable `materialized_theme`, which records the Mermaid palette actually used. Preserve unknown evidence versions as opaque data; theme application and output-target admission remain separate checks. [#277](https://github.com/Latias94/merman/pull/277)

### Changed

- Advance Mermaid compatibility from `12.2.0` to `12.3.0`, adding timed Flowchart Step edges and numbered badges, nine `bpmn-*` Flowchart shapes, updated Swimlane behavior and Usecase Include/Extend labels. Animation is browser-only; static output keeps edges and badges. Review SVG/layout snapshots for the selected ELK `0.12.1` label clearance, compound-container, self-loop and packing behavior. See the [Mermaid migration guide](../../../docs/migrations/mermaid-12-3.md). [#277](https://github.com/Latias94/merman/pull/277)
- Core theme colors and typography reach all 34 diagram families in the complete SVG product, including supported paint on BPMN event rings and annotation brackets. Effects remain specific to the family, shape, look and output; see the [theme coverage guide](../../../docs/rendering/diagram-theme-coverage.md). [#277](https://github.com/Latias94/merman/pull/277), [#278](https://github.com/Latias94/merman/pull/278)
- Adapt 15 editable designs from the [theme design gallery](../../../CHANGELOG.md#theme-design-gallery) by passing the downloaded JSON as the `theme` value in [Options JSON](../../../docs/bindings/OPTIONS_JSON.md#diagram-theme). These five-family examples are independent recipes; the built-in catalog remains at 11 presets. Fonts resolve on the host, and examples do not qualify every diagram or output. [#279](https://github.com/Latias94/merman/pull/279)

### Fixed

- Preserve Flowchart source-class precedence over theme colors and fonts, and use supported source font sizes during label measurement. [#278](https://github.com/Latias94/merman/pull/278)
- Avoid false strict-theme rejections when resetting supported Pie text styles or Architecture group colors to their defaults. [#278](https://github.com/Latias94/merman/pull/278)
- Preserve supported inline font sizes, weights and code fonts during HTML-to-SVG conversion; retain Railroad, Cynefin and Wardley label text, and emit valid SVG for State labels with HTML line breaks. [#277](https://github.com/Latias94/merman/pull/277), [#278](https://github.com/Latias94/merman/pull/278)
- Render Brutalist shadows on supported Classic and Neo Flowchart shapes and match Usecase arrowheads to connector colors. Explicit Sequence theme backgrounds now contain the full lifeline when bottom participants are hidden. [#278](https://github.com/Latias94/merman/pull/278), [#279](https://github.com/Latias94/merman/pull/279)

## [0.10.0a1] - 2026-11-02

Changes below are relative to `0.9.3`. Install the exact prerelease with `python -m pip install --only-binary=:all: merman==0.10.0a1`; see the [host installation guide](../../../docs/release/PREBUILT_PRODUCTS.md) for stable and alpha choices.

### Added

- Install a native SVG wheel without Rust on macOS ARM64/x86-64, GNU Linux ARM64/x86-64 or Windows x86-64. Linux wheels use manylinux 2.28 and require glibc 2.28 or newer. See the [package guide](README.md). [#265](https://github.com/Latias94/merman/pull/265), [#266](https://github.com/Latias94/merman/pull/266)
- Render formulas with the ordinary SVG wheel; no custom math-enabled build is needed. Image encoders and system font discovery remain outside this product.
- Apply 11 alpha theme presets or share your own editable JSON recipe. `theme_catalog_json()` lists presets and their intended diagram families; theme authoring operations export recipes and query styling support for your diagram and output. See the [theme guide and gallery](../../../docs/rendering/custom-diagram-themes.md) and [Python example](examples/theme_authoring.py). [#178](https://github.com/Latias94/merman/pull/178), [#223](https://github.com/Latias94/merman/pull/223), [#234](https://github.com/Latias94/merman/pull/234), [#253](https://github.com/Latias94/merman/pull/253)

### Breaking changes

- Upgrade the Python wrapper and native library together; regenerate both for custom builds. Replace `presentation_catalog_json()` with `theme_catalog_json()`.
- Custom text measurers must handle `html-line-height` (operation `22`) with a length result or leave it unhandled for fallback measurement. Text-measurement protocol `1` is unchanged; see the [callback contract](../../../docs/bindings/HOST_TEXT_MEASUREMENT.md#text-measurement-protocol-summary). [#249](https://github.com/Latias94/merman/pull/249)
- Update saved Options JSON from schema `2` to `3`: replace `presentation` styling inputs with top-level `theme: {preset: ...}` or `theme: {spec: ...}`, and use `raster.matte` and `pdf.page_paint` for export backgrounds. Removed presentation-profile and host-owned CSS/security fields are rejected.
- For `edge-geometry-json`, replace operation-local `max_svg_bytes` with `max_geometry_json_bytes` and remove SVG-element/backend overrides. The geometry payload remains schema `1`. See the [migration guide](../../../docs/migrations/render-reuse-host-integration.md#migrate-edge-geometry-budgets).
- Formulas are rejected under `constrained` even when math is installed. Handle that rejection, or select `interactive` or an appropriate trusted policy for permitted workloads with host execution and memory limits.

## [0.9.3] - 2026-10-30

These fixes are included in the published `0.9.3` PyPI package.

- Fix clipped labels, font sizing, literal text, and HTML/entity handling, including wrapped Swimlane edge labels and valid Class-note XML. [#245](https://github.com/Latias94/merman/pull/245), [#247](https://github.com/Latias94/merman/pull/247), [#250](https://github.com/Latias94/merman/pull/250)
- Restore Neo shadows in Sequence diagrams and GitGraph tag backgrounds, and prevent Sequence boxes from clipping at the diagram edges. [#255](https://github.com/Latias94/merman/pull/255)
- Honor Gantt `tickInterval`, Mindmap root padding/width, and Sequence numbering, participant visibility, and note alignment. When combining init directives, replace legacy `config` with explicit namespaces or frontmatter. [#252](https://github.com/Latias94/merman/pull/252)
- Preserve `%` in Flowchart node IDs and accept brackets in YAML frontmatter comments and block text. Separate Flowchart header directions from the diagram body with a newline or semicolon. [#241](https://github.com/Latias94/merman/pull/241), [#251](https://github.com/Latias94/merman/pull/251)

Review SVG snapshots after upgrading. See the [workspace changelog](../../../CHANGELOG.md) for the complete release.

## [0.9.2] - 2026-10-22

- Host themes keep C4 boundary contents and relationships visible, color Wardley anchors, and apply a coherent ZenUML palette. Diagram-selected Mermaid palettes retain matching text and fills. [#235](https://github.com/Latias94/merman/pull/235), [issue #229](https://github.com/Latias94/merman/issues/229), [issue #230](https://github.com/Latias94/merman/issues/230), [issue #231](https://github.com/Latias94/merman/issues/231), [issue #232](https://github.com/Latias94/merman/issues/232)
- Custom artifacts with native font support skip symbolic and pictorial fonts during implicit font and missing-glyph fallback; explicitly named fonts remain selectable. [#235](https://github.com/Latias94/merman/pull/235), [issue #228](https://github.com/Latias94/merman/issues/228)
- Look selectors and Block/Requirement source CSS are validated before SVG emission. SVG CSS cleanup rejects unterminated strings, comments, and URLs while preserving safe neighboring declarations. [#227](https://github.com/Latias94/merman/pull/227), [#235](https://github.com/Latias94/merman/pull/235), [#237](https://github.com/Latias94/merman/pull/237)
- Repeated Flowchart `classDef` declarations retain earlier styles, and unsupported Unicode characters preserve valid error spans and lexer progress. Malformed Pie/Info headers and empty XYChart sources behave consistently across parser and editor entrypoints. [#178](https://github.com/Latias94/merman/pull/178), [#227](https://github.com/Latias94/merman/pull/227), [#237](https://github.com/Latias94/merman/pull/237)
- Building wheels locates native libraries and UniFFI metadata in Cargo's configured target directory, including `CARGO_TARGET_DIR`. [#178](https://github.com/Latias94/merman/pull/178), [#237](https://github.com/Latias94/merman/pull/237)

The existing Presentation and binding options contracts are unchanged. Review regenerated SVG and exported-image snapshots; see the [workspace changelog](../../../CHANGELOG.md) for the complete maintenance release.

## [0.9.1] - 2026-10-18

- ER diagram SVG emission reuses prepared entity geometry, avoiding false missing-size errors on larger diagrams.
- Diagram lexers now make progress and honor cancellation while skipping malformed or empty input.
- Generated HTML label IDs are scoped to the diagram root so multiple diagrams can share a document.

## [0.9.0] - 2026-10-12

Version `0.9.0` retains UniFFI API 7 from 0.8.0. Keep the generated wrapper and native artifacts paired.

### Added

- SVG-capable operations add `edge-geometry-json` for Flowchart, Swimlane, and Agentflow clipped edge points and painted label centers. `layout-json` keeps its pre-paint coordinates; inspect the installed operation catalog. [PR #174](https://github.com/Latias94/merman/pull/174), [PR #177](https://github.com/Latias94/merman/pull/177)
- Flowchart, Swimlane, and State ASCII/Unicode node padding accepts independent X/Y overrides, including zero, separately from graph spacing. [PR #188](https://github.com/Latias94/merman/pull/188)

### Upgrade

- Host text-measurement protocol 1 adds signed raw bounding-box Y-offset operations 19–21. Update exhaustive callback handlers without changing the protocol number. Native CLI font flags do not enable native font discovery in the default package. [PR #193](https://github.com/Latias94/merman/pull/193)
- Review transparent SVG backgrounds and corrected geometry/wrapping snapshots. Set `svg.root_background_color` through the binding options when opaque SVG is required; match the installed runtime catalog rather than assuming every optional operation is compiled.

### Fixed

- Corrected Unicode HTML wrapping and resvg-safe hollow Class/ER markers; SVG leaves the canvas unset unless an explicit background is requested. [PR #180](https://github.com/Latias94/merman/pull/180), [PR #182](https://github.com/Latias94/merman/pull/182), [PR #192](https://github.com/Latias94/merman/pull/192)
- Deep input cleanup no longer relies on recursive ownership. Block child metadata and repeated composite declarations follow the pinned Mermaid behavior. [PR #191](https://github.com/Latias94/merman/pull/191)
- ASCII/Unicode output preserves loop-back contacts, transition labels, compound frames, Sequence spacing, and diamond shoulders. Resource ceilings retain their existing meanings. [PR #179](https://github.com/Latias94/merman/pull/179), [PR #188](https://github.com/Latias94/merman/pull/188)

See the [package guide](README.md) and [upgrade guide](../../../docs/release/V080_TO_V090_UPGRADE_GUIDE.md#binding-artifacts-and-callbacks).

## [0.8.0] - 2026-10-06

This entry consolidates the 0.7.0-to-0.8.0 package migration across the alphas. Version 0.8.0 was published on PyPI on 2026-10-06.

### Breaking changes

- Upgrade the generated Python wrapper and native library together to UniFFI API 7. Direct binding users use `binding_api_version_v7()` and `MermanOperationRequestV4`; do not substitute C ABI checks for UniFFI compatibility.
- Adopt Options JSON schema 2, analysis facts schema 2, and ASCII report schema 3. Rename viewport fields to `container_width` / `container_height`, move text/math selection under `environment`, and update layout/encoding/fallback decoders. Custom text measurers must return the tagged result shape for the requested measurement operation.

### Added

- Added reusable engines, cooperative operation controls, host measurement services, structured diagnostics/resource errors, runtime discovery, and richer ASCII layouts/projections. Read operations and capability availability from the loaded artifact.

### Changed

- The selected engine advances from Mermaid 11.15.0 in the previous stable line to Mermaid 12.1.0. Review ELK layout defaults, Redux/Neo appearance, SVG IDs, and geometry; request top-level `layout: dagre`, `theme: default`, and `look: classic` when those presentation choices are required. This does not preserve every old SVG byte.
- Default native artifacts include SVG, Cytoscape/ELK, ASCII, analysis, validation, and document analysis. Math, PNG/JPEG/PDF, and native runtime adapters require a matching custom artifact; query the loaded runtime catalog before using optional operations.

### Fixed

- Corrected C4 and ELK relationship routing/layering, Packet/XYChart presentation, partial theme overrides, and diagnostic locations; restored Usecase/ER styles and prevented malformed Unicode colors from panicking.

### Further reading

- Use the [package guide](README.md), [stable upgrade guide](../../../docs/release/V070_TO_V080_UPGRADE_GUIDE.md#bindings-and-package-channels), and [root changelog](../../../CHANGELOG.md). Native Rust benchmark observations do not establish Python transport performance.

## [0.8.0a7] - 2026-09-30

### Added

- Added Mermaid 12 Agentflow and Usecase parsing and SVG rendering. Agentflow follows upstream beta syntax; neither family supports ASCII output.

### Changed

- Updated the engine from Mermaid 11.17.2 to 12.0.0, including ELK layout defaults and the new theme/look defaults for supported families. Refresh SVG snapshots; use top-level `layout: dagre`, `theme: default`, and `look: classic` when the previous presentation is needed. The bundled artifact already included ELK and retains its EPL-2.0 notices.
- Safe diagram-local theme variables and fonts are admitted from frontmatter and directives while host security policy remains authoritative.

### Breaking changes

- Added opt-in `auto` ASCII layout for bounded Flowchart and Sequence output, with a Compact retry before overflow handling. ASCII output reports now use schema `3`; update custom decoders for requested/effective layout and Compact-attempt fields.
- Direct UniFFI binding API advances to `7`. Regenerate Python wrappers and the native library together; use `binding_api_version_v7()` to reject stale record layouts. The generic request remains `MermanOperationRequestV4`.

## [0.8.0a6] - 2026-09-02

This section describes alpha.6, published to PyPI on 2026-09-04 with matching macOS arm64, manylinux x86_64, and Windows x86_64 wheels.

### Breaking changes

- Advanced the direct UniFFI binding API to `6` because `MermanAsciiCapability` gained layout/width/encoding/fallback admission arrays and `MermanAsciiOutputPlan` gained schema-2 encoding. API 6 replaces `binding_api_version_v5()` with `binding_api_version_v6()` so stale generated packages fail before decoding either changed record. Regenerate and deploy the Python package and native library together.
- Renamed generic dispatch records to `MermanOperationRequestV4` and added optional `MermanOperationControl` values for cooperative cancellation and relative deadlines. `MermanError.Binding.cancellation` reports the observed reason and phase independently from resource-limit details.
- Default wheels now bundle SVG, both layout engines, ASCII, analysis, validation, and document analysis, while omitting math, PNG, JPEG, PDF, and native runtime adapters. The generated API remains stable; unavailable operations return typed missing-capability or unsupported-operation errors, and custom source builds may enable the omitted capabilities.
- Analysis facts now use schema 2 and remove the unused Flowchart-only rich graph; regenerate facts consumers together with the matching native artifact.
- ASCII capability records now expose `semantic_coverage` and `primary_projection`, and rename `summary_fallback` to `structured_text_fallback`. `MermanOutputPlan.ascii` exposes the schema-2 terminal projection and viewport outcome, while structured ASCII diagnostics include the requested and actual width context.
- Wheel builds derive archive timestamps from the accepted source commit, and publication completes only after PyPI exposes the exact expected wheel SHA-256 values.

## [0.8.0a5] - 2026-08-09

Corresponds to merman workspace release `0.8.0-alpha.5`.

### Breaking changes

- Replaced the prerelease UniFFI ABI 2 surface with direct UniFFI binding API 3. Structured resource failures include a stable `cause` field. The API remains independent from the native C ABI and text-measurement protocol; regenerate and deploy the generated Python package with its exact native library rather than mixing releases.
- Renamed the discovery/one-shot facade to `Merman` and the reusable type to `MermanEngine`. Reusable engines now have one direct `MermanEngine(options_json, services)` constructor; the obsolete `MermanReusableEngine` name, facade factories, and callback-specialized constructors are removed.
- Replaced the prerelease text-measurement callback records in place: requests now carry both a routing phase and one of 19 exact operations, and handled callbacks must return that operation's tagged result kind instead of only `width`/`height`/`line_count`; upgrade the Python wheel and bundled native library together and update custom measurers for operations `0..18`.
- Made `MermanTextMeasurer` immutable after reusable-engine construction and removed `set_text_measurer()` / `clear_text_measurer()`. Callback-free engines admit concurrent operations; callback engines raise typed `BUSY` or `REENTRANT_CALL` errors without waiting.
- Replaced parser-backed document facts with their final schema 1 shape. Other versions are rejected before body decoding; remove `fact_source: "text_scan"` handling and consume parser-backed items with explicit unavailable bodies.
- Replaced Options JSON schema 1 with schema 2. Rename `viewport_width` / `viewport_height` to `container_width` / `container_height`, move text/math selectors under `environment`, move semantic theme values under `presentation.theme`, use top-level `site_config` and `svg`, remove the legacy Flowchart ELK selector, and use documented kebab-case values. Request overlays inherit their constructor resource profile unless one is explicitly supplied.
- Removed `supported_host_theme_presets()` in favor of artifact-aware `presentation_catalog_json()`.
- Removed generated `ABI_VERSION` and `require_abi_version()` helpers. Use `Merman.binding_api_version()` for the UniFFI transport version, `get_runtime_catalog()` for a validated runtime catalog, and the separate text-measurement protocol helper for callback compatibility.

### Added

- Added runtime-contract schema 1 with atomic `runtime_catalog_json()` / `get_runtime_catalog()` discovery for package identity, capabilities, operations, outputs, system adapters, resources, and optional text-measurement providers.
- Added `MermanOperationRequest`, `MermanOperationResult`, and `MermanEngine.execute()` as the descriptor-owned operation path. Put request-local options in `MermanOperationRequest.options_json`; named methods are wrappers over the same operation catalog.
- Added real `render_png()`, `render_jpeg()`, and `render_pdf()` byte APIs when the matching artifact output capability is enabled.
- Added typed `MermanOperationMetadata` and open `MermanOutputPlan` records for raster/PDF plans while retaining `raw_json` for future plan kinds.
- Added immutable `MermanIconPack`, transactional `MermanIconRegistry.from_packs()`, and persistent `MermanEngineServices` for constructor-owned icon registries and optional text measurement. Reusable engines expose retryable, idempotent `close()`.
- Added the generated `ResourceOptionsBuilder` and schema `2` resource contract so Python callers can select `interactive`, `constrained`, `trusted-native`, or `unbounded-for-trusted-input` without duplicating limit tables.
- Added `presentation_catalog_json()` for artifact-aware theme preset, presentation profile, aspect, and missing-capability discovery.

### Changed

- Updated the bundled engine to the Mermaid 11.16.1 compatibility baseline, including source-backed Swimlane, Cynefin, Railroad, Wardley, and ZenUML behavior plus parser, layout, SVG, theme, Gantt, TreeView, and edge-routing fixes across existing families.
- Added optional `options_json` to reusable convenience methods. Pass `None` to inherit the engine baseline or provide a request-local deep merge; request options cannot change constructor-owned runtime policy.
- Generated lint and host text-measurement APIs now keep the same shape across feature profiles. Feature-slim artifacts raise typed `analysis` or `svg` missing-capability errors instead of returning an empty lint catalog or omitting callback types from the package.
- Host text-measurement failures, unsupported operations, and wrong-kind results now fall back per operation instead of invalidating the enclosing render.
- Wheels now carry the project license, source-provenance notice, and exact third-party license texts in `.dist-info/licenses`.

## [0.8.0a3] - 2026-07-09

Corresponds to merman workspace release `0.8.0-alpha.3`.

### Added

- Added PyPI changelog metadata and README compatibility notes for UniFFI ABI and release discovery.
- Added UniFFI ABI 2 with reusable engines, diagram-family capability discovery, and host text-measurement callbacks that can be installed or cleared on reusable engines.

### Changed

- Updated package metadata for the merman workspace `0.8.0-alpha.3` release.

## [0.8.0a2] - 2026-06-23

Corresponds to merman workspace release `0.8.0-alpha.2`.

### Changed

- Updated package metadata for the merman workspace `0.8.0-alpha.2` release.

## [0.8.0a1] - 2026-06-10

Corresponds to merman workspace release `0.8.0-alpha.1`.

### Changed

- Updated package metadata for the merman workspace `0.8.0-alpha.1` release.

## [0.7.0] - 2026-06-09

Corresponds to merman workspace release `0.7.0`.

### Changed

- Updated package metadata for the merman workspace `0.7.0` release.
- Added host theme preset discovery through the UniFFI Python package.

## [0.7.0a2] - 2026-06-08

Corresponds to merman workspace release `0.7.0-alpha.2`.

### Changed

- Updated package metadata for the merman workspace `0.7.0-alpha.2` release.

## [0.7.0a1] - 2026-06-05

Corresponds to merman workspace release `0.7.0-alpha.1`.

### Added

- Initial experimental Python package for the merman UniFFI bindings.
