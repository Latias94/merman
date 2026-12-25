# Changelog

## [0.14.0] - 2026-12-26

### Added

- Expose binary [DrawListBin v1](../../docs/rendering/DRAW_LIST.md#drawlistbin-v1-mdlb) rendering via `drawListBinary(source, {optionsJson})` on both `Merman` and `MermanEngine`, and add the typed `MermanCompatibility` enum alongside `MermanSvgOptions` while keeping Options JSON v4 and Native C / Flutter ABI 4. ([#632](https://github.com/Latias94/merman/pull/632))

### Changed

- Upgrade bundled native assets to `fonttide 0.5.0` (mobile streaming, Android OEM XML, HarmonyOS NEXT, and iOS disk-first discovery), `merman-usvg`/`merman-resvg 0.51.0`, `merman-krilla`/`merman-krilla-svg 0.9.0`, and `skrifa 0.50.0`, eliminating `ttf-parser` (`RUSTSEC-2026-0192`) completely and shrinking native binary sizes with `opt-level = "s"` + fat LTO. ([#631](https://github.com/Latias94/merman/pull/631), [#634](https://github.com/Latias94/merman/pull/634), [#636](https://github.com/Latias94/merman/pull/636))
- Polish Shoal layout geometry and family visuals vs. Pele 1.13 and accelerate large-diagram parsing, layout, SVG emission, and direct `MDLB` encoding. ([#618](https://github.com/Latias94/merman/pull/618), [#629](https://github.com/Latias94/merman/pull/629), [#633](https://github.com/Latias94/merman/pull/633), [#635](https://github.com/Latias94/merman/pull/635), [#637](https://github.com/Latias94/merman/pull/637))

### Fixed

- Fix Shoal orthogonal/elbow/basis curve routing (all 12 Mermaid curve styles in Shoal and `step*` in Compact SVG), State pseudostate rendering, and XML 1.0 surrogate/PI validation. Fixes [#604](https://github.com/Latias94/merman/issues/604). ([#628](https://github.com/Latias94/merman/pull/628), [#636](https://github.com/Latias94/merman/pull/636))

## [0.13.1] - 2026-12-19

### Added

- Add `MermanSvgOptions.mixedFamily({preferShoal, compatibility})` and `MermanSvgOptions.configured({profile, layoutBackend, preferShoal, compatibility})` constructors while preserving the default constructor, Options JSON v4, and Native C / Flutter ABI 4.
- Emit structured `merman.render.unsupported_layout_backend` and `merman.render.unsupported_layout_construct` diagnostic details on rejected explicit layouts.

### Changed

- Upgrade bundled Flutter native asset dependencies to `fonttide 0.4.0` (`read-fonts`), `merman-krilla 0.8.5` (`harfrust`), and `granit-parser 3.1.1`, removing `rustybuzz` (`RUSTSEC-2026-0206`) and non-math `ttf-parser` (`RUSTSEC-2026-0192`).

### Fixed

- Honor explicit `preferShoal: true` under `compatibility: 'mermaid-12'` while keeping `MermanSvgProfile.auto` on Parity and defaulting omitted or `null` `prefer_shoal` to legacy layout.

## [0.13.0] - 2026-12-18

### Added

- Render JSON and YAML trees and `c4-beta` blocks under Mermaid 13. Compact SVG and DrawList v1 cover all 35 families.
- Select Shoal for Mindmap and EventModeling. Calibrated Arimo metrics improve label sizing.
- In Mermaid source configuration or `site_config.theme`, `auto` and `classic` select `default`, and `classic-dark` selects `dark`.

### Changed

- ASCII and Unicode support 35 terminal families (34 diagrammatic and `Info` as structured text) without trailing record dumps. Narrow viewports can request readable fallback text on demand in `Plain` mode only.
- Flutter native assets prefer Shoal for 11 families. Competing labels use less vertical space and captions follow curved edges more closely.
- Omitting `svg.profile` keeps Mermaid 12.4.1 Parity. Try Auto with `renderSvg(source, optionsJson: '{"svg":{"profile":"auto"}}')`.
- Auto selects Compact for plain diagrams and Parity for explicit HTML labels, Sankey gradients and hand-drawn looks. Compact draws sharper Class borders.
- Use `"compatibility":"mermaid-12"` for legacy input and layouts or `"layout":{"prefer_shoal":false}` to disable implicit Shoal alone. Options JSON v4 and C ABI 4 carry forward.
- With `compatibility: "mermaid-12"`, `svg.profile: "auto"` resolves to Parity and explicit `"compact"` is rejected.
- Mermaid 13 rejects YAML anchors, aliases and unavailable explicit layouts by default. Interactive `maxEdges` rises to 5,000, while Constrained and `mermaid-12` retain 500.

## [0.12.5] - 2026-12-16

### Changed and fixed

- Tighten Mermaid `12.4.1` and `@mermaid-js/parser@2.0.1` parser, directive, frontmatter, markup-sanitizer, and editor-rename validation across 22 diagram families in all eleven prebuilt Flutter native assets, and adopt `fonttide 0.3.3` (bringing DirectWrite, Core Text, Fontconfig, and Android discovery cache acceleration, OS/DPI-aware CJK generic-family presets, and cooperatively cancellable registry locking) while keeping Native C / Flutter ABI `4` and Options JSON schema `4`.

## [0.12.4] - 2026-12-12

### Changed and fixed

- Enrich bundled Rust runtime parse diagnostics across all eleven prebuilt Flutter native assets with source-backed related opener spans, actionable help hints, and enabled-header typo suggestions, and adopt `fonttide 0.3.0` for improved cross-platform CJK, UVS/IVS, and localized family resolution while keeping Native C / Flutter ABI `4` and Options JSON schema `4`.

## [0.12.3] - 2026-12-09

### Changed and fixed

- Harden JSON options and theme deserialization across all eleven prebuilt Flutter native assets by upgrading the Rust runtime to `serde_json 1.0.157` ([RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649.html), [RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650.html)), adopting `fonttide 0.2.1` (fixing iOS and Android platform-query builds), and refreshing compatible runtime dependencies while retaining Native C / Flutter ABI `4` and Options JSON schema `4`. [#582](https://github.com/Latias94/merman/pull/582), [#585](https://github.com/Latias94/merman/pull/585), [#586](https://github.com/Latias94/merman/pull/586)

## [0.12.2] - 2026-12-07

### Added

- Expand `drawListJson()` (`DrawList v1`) and `MermanSvgProfile.compact` / `MermanSvgProfile.auto` from 9 to **20 native diagram families**, adding Pie, Radar, Railroad, TreeView, Treemap, Gantt, Timeline, GitGraph, Agentflow, Journey, and C4 alongside Flowchart, Sequence, Class, State, ER, Kanban, Packet, QuadrantChart, and XYChart (`schemaVersion: 1` unchanged). [DrawList v1 guide](../../docs/rendering/DRAW_LIST.md), [Scenario tiers](../../docs/integrations/SCENARIO_TIERS.md), [#568](https://github.com/Latias94/merman/pull/568), [#569](https://github.com/Latias94/merman/pull/569), [#572](https://github.com/Latias94/merman/pull/572), [#574](https://github.com/Latias94/merman/pull/574)

### Changed and fixed

- Preserve certified SVG origin metadata across `MermanSvgProfile.auto` and inline pipelines, deduplicate `XYChart` compact clips, and align hand-drawn slanted hachures, pattern fillers, near-360° SVG arcs, solid paths, and ellipse bounds with RoughJS `4.6.6` (`roughr-merman 0.12.8`) while retaining Native C / Flutter ABI `4` and Options JSON schema `4`. [#570](https://github.com/Latias94/merman/pull/570), [#577](https://github.com/Latias94/merman/pull/577)

## [0.12.1] - 2026-12-06

### Added

- Export `MermanSvgOptions`, `MermanSvgProfile` (`parity`, `compact`, `auto`), and `MermanLayoutBackend` (`toOptionsJson()`) from `package:merman/merman.dart` for selecting Options JSON v4 SVG producers and default layout backends. See [Scenario tiers](../../docs/integrations/SCENARIO_TIERS.md) and [Choosing modes](../../docs/integrations/CHOOSING_MODES.md) for host and mode selection guidance. [#561](https://github.com/Latias94/merman/pull/561)
- Expand `drawListJson()` (`DrawList v1`) from 5 to 9 native diagram families, adding Kanban, Packet, QuadrantChart, and XYChart alongside Flowchart, Sequence, Class, State, and ER. [#561](https://github.com/Latias94/merman/pull/561)

### Changed and fixed

- Inherit dual-lane Flowchart/Shoal parsing and layout speedups, `svg.profile` / `layout.backend` binding support, and fixed Parity SVG geometry for `packet` and `quadrantChart` under native fonts while retaining Native C / Flutter ABI `4` and Options JSON schema `4`. [#558](https://github.com/Latias94/merman/pull/558), [#561](https://github.com/Latias94/merman/pull/561)

## [0.12.0] - 2026-12-04

### Breaking changes

- Upgrade the Dart package and its native assets together for Native C ABI `4` (including `MERMAN_NATIVE_OPERATION_DRAW_LIST_JSON`, code `20`) and Options JSON schema `4`. Theme v2 replaces schema-1 theme recipes with schema-2 theme documents (21 built-in presets, 31 Light/Dark appearances, `overrides[].data`), updates theme catalog/authoring operations, and reports `theme_outcome` in graphical metadata. [Theme v2 guide](../../docs/rendering/custom-diagram-themes.md), [Theme v1 to v2 migration](../../docs/migrations/theme-v1-to-v2.md), [Binding options](../../docs/bindings/OPTIONS_JSON.md#diagram-theme)
- Pass `MermanThemeAppearance.light` or `.dark` to `resolveTheme` instead of a string. Successful results expose contrast grade, polarity notices, and rows and can return expanded or contrast-fixed documents. [#474](https://github.com/Latias94/merman/pull/474)

### Added

- Add `drawListJson()` on `Merman` and `MermanEngine` to export versioned `DrawList v1` JSON (with optional `draw_list.expand_markers`) for currently supported Flowchart, Sequence, Class, State, and ER diagrams (unsupported families and constructs fail closed with an explicit error; coverage will expand in future releases). [SVG output pipeline](../../docs/rendering/SVG_OUTPUT_PIPELINE.md#native-drawlist-v1), [#484](https://github.com/Latias94/merman/pull/484), [#539](https://github.com/Latias94/merman/pull/539), [#540](https://github.com/Latias94/merman/pull/540)
- Add `renderAsciiResult()` on `Merman` and `MermanEngine` with Theme v2 / Mermaid palette alignment and color output for Architecture, C4, and ZenUML. [#457](https://github.com/Latias94/merman/pull/457)
- Support `svg.native_math_fallback` (`"strict"`, `"source-text"`, or `"drop"`) with `native_math_fallback` operation metadata, and `svg.outlines` on custom native assets built with `outlined-svg`. [#533](https://github.com/Latias94/merman/pull/533), [#534](https://github.com/Latias94/merman/pull/534)

### Changed and fixed

- Advance to Mermaid `12.4.1`, including containment-cycle recovery, crowded ELK arrowhead spreading, HTML label overflow across graph backends, Flowchart inline class/shape-data and concatenated label fixes, Unicode LB30 East Asian line breaking, and geometry and contrast fixes across diagram families. [Mermaid 12.4 migration](../../docs/migrations/mermaid-12-4.md), [#459](https://github.com/Latias94/merman/pull/459), [#460](https://github.com/Latias94/merman/pull/460), [#461](https://github.com/Latias94/merman/pull/461), [#480](https://github.com/Latias94/merman/pull/480), [#533](https://github.com/Latias94/merman/pull/533)
- Compile one-shot theme settings once while retaining operation-specific option checks. Reject negative timeouts and round positive sub-millisecond timeouts up to one millisecond.
- Release abandoned engine and operation-control handles, fix FFI memory leaks and options policy checks, share one native text-measurement callback per isolate, and harden streaming icon-registry preflight and FFI result contracts. [#475](https://github.com/Latias94/merman/pull/475), [#493](https://github.com/Latias94/merman/pull/493), [#505](https://github.com/Latias94/merman/pull/505), [#525](https://github.com/Latias94/merman/pull/525), [#531](https://github.com/Latias94/merman/pull/531)
- Reduce rendering allocations and latency across Dagre, ELK, Shoal, Swimlane, and shared configuration/theme sections, and harden parser, layout, and renderer resource bounds against DoS inputs. [#532](https://github.com/Latias94/merman/pull/532), [#541](https://github.com/Latias94/merman/pull/541)
- Default `svg.pipeline: "resvg-safe"` to static palette generation (omitting unused Flowchart/Agentflow/Swimlane container palette CSS rules; visually unchanged, smaller SVG snapshots). [#471](https://github.com/Latias94/merman/pull/471)
- Custom native assets can opt into Shoal with `layout-shoal`. The packaged assets keep their existing layout selection.

## [0.11.0] - 2026-11-21

### Breaking changes

- Upgrade the Dart package and its native assets together for ASCII output schema `4`. In `MermanAsciiOutputPlan`, use `primaryOverflowed` for the nullable primary result and `emittedOverflowed` for the actual text. `primaryWidth`, `primaryHeight`, `layoutProfile`, and `primaryOverflowed` are null together when no primary layout was produced. [ASCII report migration](../../docs/migrations/render-reuse-host-integration.md#ascii-output-schema-3-to-4), [#323](https://github.com/Latias94/merman/pull/323)

### Added

- Render more families as terminal diagrams, including Gantt timelines, GitGraph branches, and Packet bit grids. Set `ascii.graph_presentation` to `adaptive` with Plain output to recover complete text records for supported graphs when routing runs out of search steps or ports. [Terminal support matrix](../../docs/rendering/ASCII_SUPPORT_MATRIX.md), [#317](https://github.com/Latias94/merman/pull/317), [#323](https://github.com/Latias94/merman/pull/323), [#324](https://github.com/Latias94/merman/pull/324)
- Replay the Gantt Today Marker through binding options with a captured `fixed_unix_millis` and `fixed_local_offset_minutes`. [#312](https://github.com/Latias94/merman/pull/312)

### Changed and fixed

- Accept leading dots, punctuation, and literal ampersands in Flowchart IDs and render compact links with mixed endpoint markers using Mermaid's stroke and length. Avoid false `resvg-safe` selector-budget errors on large Flowchart and Class diagrams. [#313](https://github.com/Latias94/merman/pull/313), [#329](https://github.com/Latias94/merman/pull/329), [#330](https://github.com/Latias94/merman/pull/330)

## [0.10.0] - 2026-11-12

Cumulative changes since the latest stable Flutter/Dart package, `0.9.3`. See the [stable upgrade guide](../../docs/release/V093_TO_V0100_UPGRADE_GUIDE.md) for the complete migration.

| Upgrading from | Next step |
| --- | --- |
| `0.9.3` | Apply the breaking changes below and refresh output snapshots. |
| `0.10.0-alpha.1` or `alpha.2` | Review the guide's remaining contract and theme-catalog changes. |

### Breaking changes

- Use Flutter `3.47.7+` for Flutter apps; standalone Dart requires `3.10+`. Upgrade the Dart facade, acquisition manifest, and native assets together; regenerate matching helpers for custom builds. Native ABI remains `3`, and `Merman.open()` requires the exact package version.
- Migrate Options JSON from schema `2` to `3`: replace `presentation` styling with top-level `theme`, use `raster.matte` and `pdf.page_paint` for custom export backgrounds, and remove retired presentation-profile and host-owned CSS/security fields. Replace `presentationCatalog()` with `themeCatalog()`.
- Update analysis-facts decoders from schema `2` to `3` for required per-diagram `appearance` declarations with source provenance and UTF-8 byte spans. Render metadata separately uses `theme_execution_evidence.version: 2` with required nullable `materialized_theme`; preserve unknown evidence versions as opaque data. [#277](https://github.com/Latias94/merman/pull/277)
- Custom text measurers must handle `html-line-height` (operation `22`) with a length result or leave it unhandled for fallback. Text-measurement protocol remains `1`. [#249](https://github.com/Latias94/merman/pull/249)
- For `edge-geometry-json`, replace operation-local `max_svg_bytes` with `max_geometry_json_bytes` and remove SVG-element/backend overrides. The geometry payload remains schema `1`; see the [resource migration](../../docs/migrations/render-reuse-host-integration.md#migrate-edge-geometry-budgets).
- Handle formula rejection under `constrained`, or choose `interactive` or an appropriate trusted policy with host execution and memory limits. Compiled math does not relax resource admission.

### Added

- Apply optional themes from 11 design groups with 14 concrete presets, including `paper-cut`, `carbon-copy`, and `pop-art`, or import editable JSON. Core colors and fonts reach all 34 diagram families, respecting source-owned styles and the typography used to measure labels. Presets retain alpha maturity; effects and output support depend on the family, shape, look, and target. See the [theme guide](../../docs/rendering/custom-diagram-themes.md) and [coverage limits](../../docs/rendering/diagram-theme-coverage.md). [#178](https://github.com/Latias94/merman/pull/178), [#277](https://github.com/Latias94/merman/pull/277), [#299](https://github.com/Latias94/merman/pull/299)
- Keep light and dark appearances in one schema-1 recipe. Editor, Gruvbox, and Ayu are paired designs; catalog consumers read each design's appearances and concrete preset IDs. `exportThemePresetJson` and `materializeThemeJson` operations preserve editable recipes and validate every appearance. Resolve Follow-app policy in Dart before requesting `light` or `dark`. [#284](https://github.com/Latias94/merman/pull/284)
- Build with a thin Dart package that downloads and verifies only the selected target's native library. Use `native_assets`, a `mirror`, or `offline` with prepared assets or a warm cache; deployed apps need no runtime download. The ordinary SVG assets include math, while PNG/JPEG/PDF encoders and system font discovery remain absent. New releases use the matching workspace `v<version>` Release; historical manifests retain their URLs. See the [installation guide](README.md). [#265](https://github.com/Latias94/merman/pull/265), [#266](https://github.com/Latias94/merman/pull/266), [#275](https://github.com/Latias94/merman/pull/275)

### Changed and fixed

- Refine Cyberpunk with clear neutral text and restrained neon contours, and Ghibli with warm paper, sage surfaces and independent chart inks. Both add dedicated Flowchart, Sequence and XY Chart styling while retaining editable recipe export. [#302](https://github.com/Latias94/merman/pull/302)
- Advance from Mermaid `12.1.0` to `12.3.0`, including timed Flowchart Step edges, numbered badges, nine `bpmn-*` shapes, and updated Swimlane and Usecase behavior. Static output retains Step edges and badges without browser animation. Review snapshots for ELK `0.12.1` routing, label clearance, containers, and packing; see the [Mermaid migration](../../docs/migrations/mermaid-12-3.md). [#277](https://github.com/Latias94/merman/pull/277)
- Correct Class, Sequence, and State source handling and label geometry; semantic/layout JSON preserves the selected Mermaid numeric behavior. ASCII Flowchart feedback edges route around occupied geometry, and Sequence accepts `and` sections in `par_over`. [#282](https://github.com/Latias94/merman/pull/282), [#286](https://github.com/Latias94/merman/pull/286), [#287](https://github.com/Latias94/merman/pull/287), [#294](https://github.com/Latias94/merman/pull/294), [#297](https://github.com/Latias94/merman/pull/297)

## [0.10.0-alpha.2] - 2026-11-06

Changes since `0.10.0-alpha.1`. See the [host installation guide](../../docs/release/PREBUILT_PRODUCTS.md) for independently verified package availability.

### Breaking changes

- Upgrade the Dart facade and pinned native assets together; regenerate matching Dart helpers for custom builds. Native ABI `3` and Options JSON schema `3` are unchanged, but the JSON contracts below require matching wrapper/runtime artifacts.
- Update analysis-facts decoders from schema `2` to `3`. Every diagram requires an `appearance` sibling of `syntax`, tagged `known` or `unknown`; known theme, font and look declarations include frontmatter/directive provenance and original diagram-local UTF-8 byte spans. Source declarations describe configuration, not the executed render. See the [contract migration](../../docs/release/UNRELEASED_CONTRACT_VERSIONS.md#source-appearance-and-render-evidence-follow-up). [#277](https://github.com/Latias94/merman/pull/277)
- Update custom render-metadata decoders for `theme_execution_evidence.version: 2` and required nullable `materialized_theme`, which records the Mermaid palette actually used. Preserve unknown evidence versions as opaque data; theme application and output-target admission remain separate checks. [#277](https://github.com/Latias94/merman/pull/277)

### Changed

- Advance Mermaid compatibility from `12.2.0` to `12.3.0`, adding timed Flowchart Step edges and numbered badges, nine `bpmn-*` Flowchart shapes, updated Swimlane behavior and Usecase Include/Extend labels. Animation is browser-only; static output keeps edges and badges. Review SVG/layout snapshots for the selected ELK `0.12.1` label clearance, compound-container, self-loop and packing behavior. See the [Mermaid migration guide](../../docs/migrations/mermaid-12-3.md). [#277](https://github.com/Latias94/merman/pull/277)
- Core theme colors and typography reach all 34 diagram families in the complete SVG product, including supported paint on BPMN event rings and annotation brackets. Effects remain specific to the family, shape, look and output; see the [theme coverage guide](../../docs/rendering/diagram-theme-coverage.md). [#277](https://github.com/Latias94/merman/pull/277), [#278](https://github.com/Latias94/merman/pull/278)
- Adapt 15 editable designs from the [theme design gallery](../../CHANGELOG.md#theme-design-gallery) by passing the downloaded JSON as the `theme` value in [Options JSON](../../docs/bindings/OPTIONS_JSON.md#diagram-theme). These five-family examples are independent recipes; the built-in catalog remains at 11 presets. Fonts resolve on the host, and examples do not qualify every diagram or output. [#279](https://github.com/Latias94/merman/pull/279)
- Native asset acquisition follows the manifest packaged with this Dart release. New workspace releases attach assets to the matching `v<version>` Merman Release; custom mirrors should serve the manifest's asset names. Existing package versions retain their original download URLs. [#275](https://github.com/Latias94/merman/pull/275)

### Fixed

- Preserve Flowchart source-class precedence over theme colors and fonts, and use supported source font sizes during label measurement. [#278](https://github.com/Latias94/merman/pull/278)
- Avoid false strict-theme rejections when resetting supported Pie text styles or Architecture group colors to their defaults. [#278](https://github.com/Latias94/merman/pull/278)
- Preserve supported inline font sizes, weights and code fonts during HTML-to-SVG conversion; retain Railroad, Cynefin and Wardley label text, and emit valid SVG for State labels with HTML line breaks. [#277](https://github.com/Latias94/merman/pull/277), [#278](https://github.com/Latias94/merman/pull/278)
- Render Brutalist shadows on supported Classic and Neo Flowchart shapes and match Usecase arrowheads to connector colors. Explicit Sequence theme backgrounds now contain the full lifeline when bottom participants are hidden. [#278](https://github.com/Latias94/merman/pull/278), [#279](https://github.com/Latias94/merman/pull/279)

## [0.10.0-alpha.1] - 2026-11-02

Changes below are relative to `0.9.3`. Install the exact prerelease with `flutter pub add 'merman:0.10.0-alpha.1'`; see the [host installation guide](../../docs/release/PREBUILT_PRODUCTS.md) for stable and alpha choices.

### Breaking changes

- Use Flutter `3.47.7+` for Flutter apps; native Dart retains its `3.10+` SDK requirement. Keep the Dart facade and native assets on the same release, and regenerate matching Dart helpers for custom builds.
- Custom text measurers must handle `html-line-height` (operation `22`) with a length result or leave it unhandled for fallback measurement. Text-measurement protocol `1` is unchanged; see the [callback contract](../../docs/bindings/HOST_TEXT_MEASUREMENT.md#text-measurement-protocol-summary). [#249](https://github.com/Latias94/merman/pull/249)
- Update saved Options JSON from schema `2` to `3`: replace `presentation` styling inputs with top-level `theme: {preset: ...}` or `theme: {spec: ...}`, and use `raster.matte` and `pdf.page_paint` for export backgrounds. Removed presentation-profile and host-owned CSS/security fields are rejected. Replace `presentationCatalog()` with `themeCatalog()`.
- For `edge-geometry-json`, replace operation-local `max_svg_bytes` with `max_geometry_json_bytes` and remove SVG-element/backend overrides. The geometry payload remains schema `1`. See the [migration guide](../../docs/migrations/render-reuse-host-integration.md#migrate-edge-geometry-budgets).
- Formulas are rejected under `constrained` even when math is installed. Handle that rejection, or select `interactive` or an appropriate trusted policy for permitted workloads with host execution and memory limits.

### Added

- Use a thin Dart package whose build hook downloads and verifies only the selected target's native library. Configure `native_assets` for local files, `mirror` for another download host or `offline` for network-free builds with prepared assets or a warm cache. The built app carries its library and needs no runtime download. See the [installation guide](README.md). [#265](https://github.com/Latias94/merman/pull/265), [#266](https://github.com/Latias94/merman/pull/266)
- Render formulas with the ordinary native SVG product; no custom math-enabled build is needed. Image encoders and system font discovery remain outside this product.
- Apply 11 alpha theme presets or share your own editable JSON recipe. `themeCatalog()` lists presets and their intended diagram families; theme authoring operations export recipes and query styling support for your diagram and output. See the [theme guide and gallery](../../docs/rendering/custom-diagram-themes.md) for examples and alpha limitations. [#178](https://github.com/Latias94/merman/pull/178), [#223](https://github.com/Latias94/merman/pull/223), [#234](https://github.com/Latias94/merman/pull/234), [#253](https://github.com/Latias94/merman/pull/253)

## [0.9.3] - 2026-10-30

These fixes are included in the published `0.9.3` pub.dev package.

- Fix clipped labels, font sizing, literal text, and HTML/entity handling, including wrapped Swimlane edge labels and valid Class-note XML. [#245](https://github.com/Latias94/merman/pull/245), [#247](https://github.com/Latias94/merman/pull/247), [#250](https://github.com/Latias94/merman/pull/250)
- Restore Neo shadows in Sequence diagrams and GitGraph tag backgrounds, and prevent Sequence boxes from clipping at the diagram edges. [#255](https://github.com/Latias94/merman/pull/255)
- Honor Gantt `tickInterval`, Mindmap root padding/width, and Sequence numbering, participant visibility, and note alignment. When combining init directives, replace legacy `config` with explicit namespaces or frontmatter. [#252](https://github.com/Latias94/merman/pull/252)
- Preserve `%` in Flowchart node IDs and accept brackets in YAML frontmatter comments and block text. Separate Flowchart header directions from the diagram body with a newline or semicolon. [#241](https://github.com/Latias94/merman/pull/241), [#251](https://github.com/Latias94/merman/pull/251)

Review SVG snapshots after upgrading. See the [workspace changelog](../../CHANGELOG.md) for the complete release.

## [0.9.2] - 2026-10-22

- Host themes keep C4 boundary contents and relationships visible, color Wardley anchors, and apply a coherent ZenUML palette. Diagram-selected Mermaid palettes retain matching text and fills. [#235](https://github.com/Latias94/merman/pull/235), [issue #229](https://github.com/Latias94/merman/issues/229), [issue #230](https://github.com/Latias94/merman/issues/230), [issue #231](https://github.com/Latias94/merman/issues/231), [issue #232](https://github.com/Latias94/merman/issues/232)
- Custom artifacts with native font support skip symbolic and pictorial fonts during implicit font and missing-glyph fallback; explicitly named fonts remain selectable. [#235](https://github.com/Latias94/merman/pull/235), [issue #228](https://github.com/Latias94/merman/issues/228)
- Look selectors and Block/Requirement source CSS are validated before SVG emission. SVG CSS cleanup rejects unterminated strings, comments, and URLs while preserving safe neighboring declarations. [#227](https://github.com/Latias94/merman/pull/227), [#235](https://github.com/Latias94/merman/pull/235), [#237](https://github.com/Latias94/merman/pull/237)
- Repeated Flowchart `classDef` declarations retain earlier styles, and unsupported Unicode characters preserve valid error spans and lexer progress. Malformed Pie/Info headers and empty XYChart sources behave consistently across parser and editor entrypoints. [#178](https://github.com/Latias94/merman/pull/178), [#227](https://github.com/Latias94/merman/pull/227), [#237](https://github.com/Latias94/merman/pull/237)

The existing Presentation and binding options contracts are unchanged. Review regenerated SVG and exported-image snapshots; see the [workspace changelog](../../CHANGELOG.md) for the complete maintenance release.

## [0.9.1] - 2026-10-18

- ER diagram SVG emission reuses prepared entity geometry, avoiding false missing-size errors on larger diagrams.
- Diagram lexers now make progress and honor cancellation while skipping malformed or empty input.
- Generated HTML label IDs are scoped to the diagram root so multiple diagrams can share a document.

## [0.9.0] - 2026-10-12

Version `0.9.0` retains native ABI 3 from 0.8.0. Keep the generated wrapper and native artifacts paired.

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

See the [package guide](README.md) and [upgrade guide](../../docs/release/V080_TO_V090_UPGRADE_GUIDE.md#binding-artifacts-and-callbacks).

## [0.8.0] - 2026-10-06

This is the cumulative migration from the 0.7.0 package to 0.8.0, including changes introduced during the alphas. Version 0.8.0 was published on pub.dev on 2026-10-06; keep the Dart facade and native artifacts together.

### Breaking changes

- Replace the legacy plugin integration with `package_ffi` and Native Assets. Requires Dart 3.10 / Flutter 3.38; package platform minima are Android 24, iOS 13, and macOS 11. Remove plugin registrars and `openMermanLibrary()`; use `Merman.open()`.
- Replace `MermanReusableEngine`, engine-owning facade instances, and `dispose()` with a directly constructed `MermanEngine` and `close()`. Supply immutable text-measurement/icon services at construction; mutable callback installation is removed.
- The native contract is C ABI 3 with Options JSON schema 2, analysis facts schema 2, and ASCII report schema 3. Upgrade custom FFI/JSON decoders as well as the library; an unchanged ABI does not freeze payload schemas. Rename viewport fields to `container_width` / `container_height` and adopt requested/effective ASCII layout and structured-text fallback metadata.

### Added

- Added operation controls with cooperative cancellation/deadlines, structured diagnostic/resource details, capability catalogs, richer terminal plans, and bounded `auto` layout. Same-isolate timers cannot interrupt a synchronous call.

### Changed

- The selected engine advances from Mermaid 11.15.0 in the previous stable line to Mermaid 12.1.0. Review ELK layout defaults, Redux/Neo appearance, SVG IDs, and geometry; request top-level `layout: dagre`, `theme: default`, and `look: classic` when those presentation choices are required. This does not preserve every old SVG byte.
- Default native artifacts include SVG, Cytoscape/ELK, ASCII, analysis, validation, and document analysis. Math, PNG/JPEG/PDF, and native runtime adapters require a matching custom artifact; query the loaded runtime catalog before using optional operations.

### Fixed

- Corrected C4 and ELK relationship routing/layering, Packet/XYChart presentation, partial theme overrides, and diagnostic locations; restored Usecase/ER styles and prevented malformed Unicode colors from panicking.
- Native Assets replaces legacy platform-wrapper loading and Apple relocation/symlink paths; keep the generated package and all bundled slices aligned.

### Further reading

- Follow the [stable upgrade guide](../../docs/release/V070_TO_V080_UPGRADE_GUIDE.md#bindings-and-package-channels) and [root changelog](../../CHANGELOG.md). Published alpha sections below remain historical contracts; native Rust timings do not measure Dart/Flutter transport performance.

## [0.8.0-alpha.7] - 2026-09-30

### Added

- Added Mermaid 12 Agentflow and Usecase parsing and SVG rendering. Agentflow follows upstream beta syntax; neither family supports ASCII output.

### Changed

- Updated the engine from Mermaid 11.17.2 to 12.0.0, including ELK layout defaults and the new theme/look defaults for supported families. Refresh SVG snapshots; use top-level `layout: dagre`, `theme: default`, and `look: classic` when the previous presentation is needed. The bundled artifact already included ELK and retains its EPL-2.0 notices.
- Safe diagram-local theme variables and fonts are admitted from frontmatter and directives while host security policy remains authoritative.

### Breaking changes

- Added opt-in `auto` ASCII layout for bounded Flowchart and Sequence output, with a Compact retry before overflow handling. ASCII output reports now use schema `3`; update custom decoders for requested/effective layout and Compact-attempt fields.
- Update the Dart facade and bundled Native Assets together. The C ABI remains `3`; an unchanged ABI number does not make old payload decoders compatible with the new ASCII schema.

## [0.8.0-alpha.6] - 2026-09-02

This section describes alpha.6, published to pub.dev on 2026-09-04 after the complete Native Assets matrix passed the tag-triggered release workflow.

### Added

- Added `MermanOperationControl` for reusable cooperative deadlines and cancellation, including structured `MermanCancelledException` details. Controls are isolate-local; same-isolate timers cannot interrupt a synchronous execution call.
- Added `MermanExactResourceErrorDetails` so unsigned 64-bit resource counts remain available as canonical decimal strings. The existing signed-`int` projection remains available when both counts fit its compatibility range.
- Added `MermanDiagnosticErrorDetails` and `MermanDiagnosticSpan` so parser and ASCII renderer failures preserve native diagnostic codes, byte spans, fields, and diagram types without parsing human-facing messages.

### Breaking changes

- The current ABI 3 table appends `operation_control_new`, `operation_control_cancel`, `operation_control_release`, and `execute_collect_controlled`; the Dart wrapper now requires the complete table through slot 10 and maps status 17 to structured cancellation details. Upgrade the Dart package and native artifacts together.
- Analysis facts now use schema 2 and no longer include the unused Flowchart-only rich graph. Regenerate facts consumers together with the matching native artifact.
- ASCII capability records now expose independent semantic coverage and primary projection fields, and rename `summaryFallback` to `structuredTextFallback`. Structured ASCII resource and diagnostic payloads follow the expanded six-phase renderer contract; upgrade Dart and bundled native artifacts together.

## 0.8.0-alpha.5 - 2026-08-12

This is the first pub.dev release of `0.8.0-alpha.5`. It is built from the reviewed Flutter release commit rather than the earlier workspace tag.

### Breaking changes

- The native libraries bundled on pub.dev now provide SVG, both layout engines, ASCII, analysis, validation, and document analysis. Math, PNG, JPEG, PDF, and native runtime adapters require a current-contract custom library loaded through `Merman.openPath(...)` or `Merman.fromDynamicLibrary(...)`; bundled calls fail with typed missing-capability or unsupported-operation errors.
- Replaced the legacy Flutter plugin integration with Dart `package_ffi` and Native Assets. The package now requires Dart 3.10 or newer; Flutter consumers require Flutter 3.38 or newer, Android API 24 or newer, iOS 13 or newer, and macOS 11 or newer. The public rendering API remains unchanged, while the platform plugin registrars and `openMermanLibrary()` helper are removed.
- Replaced the prerelease ABI 2 wrapper with generated ABI 3 table discovery. Upgrade the Dart package and all bundled native artifacts together; direct `merman_*` symbol lookup, manually maintained raw FFI records, and partial-table compatibility are no longer supported.
- Split the public SDK into a stateless `Merman` discovery/one-shot facade and a directly constructed, explicitly closeable `MermanEngine`. Replace `MermanReusableEngine`, `Merman.reusableEngine(...)`, engine-owning `Merman` instances, `dispose()`, and callback-specialized facade constructors.
- Moved host text measurement and icon packs into immutable constructor-owned `MermanEngineServices`. The post-construction callback API is removed; callback-enabled engines report typed `BUSY` or `REENTRANT` failures, and engine close is retryable and idempotent.
- Replaced format-specific option envelopes with generic `optionsJson` and Options JSON schema `2`. Rename viewport fields to `container_width` / `container_height`, move text/math selectors under `environment`, move semantic theme values under `presentation.theme`, use top-level `site_config` and `svg`, remove the legacy Flowchart ELK selector, and use documented kebab-case values.
- Replaced parser-backed document facts with their final schema 1 shape, raw operation metadata maps with typed `MermanOperationMetadata` / `MermanOutputPlan` values, and closed operation/resource enums with generated open value objects. Iterate `.knownValues`, preserve unknown output plans through `rawJson`, and use `presentationCatalog()` instead of `supportedHostThemePresets()`.

### Added

- Added validated `MermanRuntimeCatalog` discovery plus generated operation, payload, resource, metadata, and constructor-service contracts for the exact loaded artifact.
- Added generic execution and named helpers for SVG, PNG, JPEG, PDF, ASCII, semantic/layout/analysis JSON, document analysis, and validation, including typed raster/PDF output plans and result-returning binary helpers.
- Added immutable `MermanIconPack` / `MermanIconPackSet`, generated resource builders for the standard runtime profiles, and typed cached diagram, parser/render, lint, Mermaid-theme, and presentation metadata APIs.

### Changed

- Flutter native builds now consume the shared size-oriented default native artifact recipe, bundle precompiled libraries through one Native Assets hook, and enforce the pub.dev compressed-upload budget during release preflight.
- Added Android `armeabi-v7a` to the packaged native matrix alongside `arm64-v8a` and `x86_64`.
- Updated the bundled engine to the Mermaid 11.16.1 compatibility baseline and the shared 35-family parser, layout, SVG, theme, editor, and resource-limit contracts.
- Flutter native builds consume the exact artifact recipe; Apple slices compile-check the complete public C headers, and the pub package carries the project license, source provenance, and exact third-party license texts.

### Fixed

- Native Assets removes the legacy macOS dylib relocation, Linux Windows-wrapper linkage, and SwiftPM symlink failure surfaces reported in #55, #56, and #57. Apple install names are normalized before signing, and Flutter performs final framework assembly and signing.

## 0.8.0-alpha.3 - 2026-07-09

- Documented Flutter/Dart host text-measurement guidance for `MermanReusableEngine` callbacks.
- Added pub.dev metadata links and README compatibility notes for C ABI release discovery.
- Updated package metadata for the merman workspace `0.8.0-alpha.3` release.

## 0.8.0-alpha.2 - 2026-06-23

- Updated package metadata for the merman workspace `0.8.0-alpha.2` release.

## 0.8.0-alpha.1 - 2026-06-10

- Updated package metadata for the merman workspace `0.8.0-alpha.1` release.

## 0.7.0 - 2026-06-09

- Updated package metadata for the merman workspace `0.7.0` release.
- Added host theme preset and supported theme discovery through the bundled native bindings.

## 0.7.0-alpha.2 - 2026-06-08

- Updated package metadata for the merman workspace `0.7.0-alpha.2` release.

## 0.7.0-alpha.1 - 2026-06-05

- Initial experimental Flutter/Dart FFI package for the merman C ABI, including bundled native artifacts for Android, iOS, macOS, Windows, and Linux.
