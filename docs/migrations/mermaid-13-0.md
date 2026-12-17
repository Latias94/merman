# Mermaid 13.0 alignment migration

Merman `0.13.0` uses a **dual-track** compatibility model anchored by
[ADR-0107](../adr/0107-mermaid-13-alignment-and-shoal-default.md):

- **Standing SVG parity baseline (intentionally frozen):** Mermaid `12.4.1`
  (`9667c1be1b0735890aa3d2663b4bc3a9cd5be613`) in
  [MERMAID_REFERENCE_BUNDLE.json](../../tools/upstreams/MERMAID_REFERENCE_BUNDLE.json) and frozen
  `crates/merman-core/src/generated/default_config*.json` remain intentionally frozen as the stable
  `MermaidV12Parity` anchor for drop-in DOM compatibility and snapshot tests. Merman does **not**
  chase byte-for-byte or DOM/pixel parity with `mermaid@13.x`'s evolving browser SVG output; layout
  and rendering quality advance on Merman's own **Shoal** engine and **`PaintScene`** pipeline
  (`NativeCompact`, `DrawList v1`, `DirectPaint`).
- **Mermaid 13.0.0 GA oracle:** Live behavior of `mermaid@13.0.0` GA
  (`4a8460282dc6802e8c818d04d4be116b79d7d48a`) is tracked in the 30-case
  [mermaid-v13-oracle](../../tools/upstreams/mermaid-v13-oracle/) suite (live GA: `detectType 28/30`,
  `parse 25/30`, `prepare 25/30`, `render 25/30`).

## Adopted in 0.13.0

### Input, syntax, and preprocessing (L0)

- **`CompatibilityPolicy` (`Mermaid13` default, `Mermaid12` opt-in):** Segregates parser, detector,
  preprocessing, and `MermaidEngine` state cleanly per policy with zero cross-policy cache leakage.
- **Frontmatter and directives:** Accepts leading blank lines, `%%` comments, directives, empty
  frontmatter, and EOF-terminated frontmatter; drops malformed directives per Mermaid 13 rules.
- **Config overlays and security:**
  - Root `curve`, `lineHops`, and `markdownAlwaysOn` overlays admitted.
  - `maxEdges` overlay defaults to `5000` (`Interactive`), `500` (`Constrained`), and `500`
    (`Mermaid12`).
  - `SecurityLevel::Stricter` added; `antiscript` and `sandbox` normalize to `strict`.
  - YAML anchors and aliases rejected under `Mermaid13`, `stricter`, or `Constrained`.
  - Theme aliases `auto` -> `default`, `classic` -> `default`, and `classic-dark` -> `dark`
    (dual `@media (prefers-color-scheme:dark)` stylesheet emission stays deferred).
- **Syntax updates and `c4-beta`:** C4 anchors all five legacy headers (`C4Context`,
  `C4Container`, `C4Component`, `C4Dynamic`, `C4Deployment`) with a word boundary under
  `Mermaid13`, and adds a direct iterative `c4-beta` block parser (`context`, `container`,
  `component`, `dynamic`, `deployment`, nested `{}` boundaries, descriptions, technologies,
  `instances`, `:::tag`, directed/undirected relations with optional step numbers,
  `title`/`accTitle`/`accDescr`, `direction`, `legend`, `style`, and `editor-facts`; `direction`,
  `legend`, and explicit step prefixes are validated syntactically and projected onto existing
  `C4Db` (with `---` mapped to directed `rel`, matching `C4Db`'s current representation)); bare
  `subgraph` assigns a deterministic `subGraph<n>` id; `\\,` escapes and unquoted `font-family`
  lists are handled in style separators; `A@{ x, y }` pin metadata parses with a warning when
  pinned.
- **Arimo calibrated text metrics:** Adds Mermaid 13.0.0's Arimo regular/bold advance tables
  (`U+0020..=U+007E` and `U+00A0..=U+00FF`, ascent `0.905 em`, descent `0.212 em`, line gap
  `0.033 em`) to `DeterministicMode::Calibrated` for `Arimo` and `Liberation Sans` stacks without
  bundling font binaries.

### Layout and output defaults (L1–L3)

- **L1 (Mindmap):** Implicit `tidy-tree` layout under `Mermaid13`.
- **L2 (Graph layout):** Implicit **Shoal** preference across the 11 default Shoal families
  (`flowchart`, `agentflow`, `swimlane`, `class`, `state`, `er`, `requirement`, `usecase`,
  `architecture`, `c4`, `block`), plus opt-in explicit `layout: shoal` for `eventmodeling`
  (orthogonal obstacle-avoiding relation routing) and `mindmap` (layered hierarchy with `FitWidth`
  when full `layout-shoal` is compiled) — 13 Shoal families total — shared across `render_svg`,
  `render_prepared`, `SvgPlan`, `LayoutJson`, `EdgeGeometryJson`, `Document`, and `DrawList`.
- **Fail-closed explicit layouts (Fork 2A):** Under `Mermaid13`, explicit `elk`, `elk.*`
  (including `elk.layered`), `flowchart-elk`, `dagre`, `cose-bilkent`, `grid`, `layered`, and
  `tala` return typed errors when unavailable instead of silently falling back. Under `Mermaid12`,
  legacy fallback behavior (including ignoring `elk.layered`) is preserved.
- **L3 (SVG profile):** Default stays `MermaidV12Parity`; `NativeCompact` / `DrawList v1` /
  `DirectPaint` coverage expands from `20/34` to **`35/35`** logical families (adding `swimlane`,
  `block`, `mindmap`, `architecture`, `requirement`, `usecase`, `json`, `info`, `cynefin`,
  `eventmodeling`, `ishikawa`, `sankey`, `wardley`, `venn`, and `zenuml`). Sankey defaults to
  `linkColor: "gradient"` and fails closed on gradient links so `Auto` falls back to Parity SVG
  (solid link colors render natively); Venn defaults to `look: "neo"` and `theme: "redux-color"`
  and requires explicit `look: "classic"` in strict `NativeCompact` while `Auto` projects
  `default`/`classic` when unowned; ZenUML fails closed on complex embedded SVG icons and rich
  Markdown comments.

### New `json` / `yaml` diagram family (Fork 5B)

A single logical `json` family handles four headers (`json`, `json-beta`, `yaml`, `yaml-beta`)
under `CompatibilityPolicy::Mermaid13` (not detected under `Mermaid12`), raising Merman's catalog to
**35** logical families:

- **Raw-body fidelity:** Preprocessing skips HTML attribute rewriting and stops directive scanning
  at the preamble boundary (including after multiline `%%{...}%%` directives and indented
  frontmatter), preserving literal `%%`, `"%%{...}%%"`, `<tag attr="v">`, `#35;`, exact authored
  numeric text (`1.0`, `1e3`), source key order, and repeated keys.
- **Bounded parsing:** Strict iterative RFC 8259 JSON parser (with UTF-16 surrogate validation and
  incremental budget/cancellation checks) and single-document bounded YAML tree parser (rejecting
  aliases unconditionally and multi-document streams). Preamble `class`/`classDef`/`style`/
  `@{ view }` statements are indexed with bounded edge budgets and distinguish YAML keys with
  whitespace before `:` (such as `style : bold`).
- **Rendering:** Deterministic iterative layered box-and-edge layout (`LR`/`RL`/`TB`/`TD`/`BT`),
  `json.maxValueWidth` (clamped to `40..=4096` px), `json.collapseDepth`, `@{ view: collapsed |
  expanded }`, hex color swatches (`#RGB`, `#RRGGBB`, `#RRGGBBAA`), container and scalar-row
  `classDef`/`class`/`style` (validated via `cssparser` and emitted through raw XML/attribute
  escaping with no entity decoding), and matching `PaintScene` / `DrawList v1` / `DirectPaint`
  output.
- **Terminal (ASCII/Unicode):** Structured outline projection reaches **`35/35`** ASCII families
  (adding `json` plus the remaining 11 families: `cynefin`, `eventmodeling`, `info`, `ishikawa`,
  `quadrant_chart`, `radar`, `railroad`, `sankey`, `treemap`, `venn`, and `wardley`) with ASCII
  and Unicode tree connectors, exact numbers, duplicate keys, collapse controls, and terminal-safe
  quoted output.
- **Editor grammar & LSP:** `tree-sitter-mermaid` adds the `json` grammar (ABI 15 C + WASM) and
  `merman-lsp` admits `json` / `yaml` headers alongside the existing 34 families.

## Deferred beyond 0.13.0

- `layout: tala` engine.
- Dual `@media (prefers-color-scheme:dark)` stylesheet emission for `theme: "auto"` (normalized to
  `"default"` under `Mermaid13`).
- `<a>`, `data-ast`, `--mermaid-*` CSS variables, and linear gradient fills (such as default
  `sankey` gradient links) inside `NativeCompact` / `PaintScene`.
- Unbackticked `a@{ label: "**x**" }` plain-text flip.
- `v0.14` decoupling of `parity-svg` and `roughr` from default Rust builds (50 render `.rs` files
  reference `roughr-merman`, an in-workspace MIT/Apache-2.0 crate, for `handDrawn` and Parity
  paths; deferred together with `parity-svg` to keep `MermaidV12Parity` default intact in `0.13.0`).
- **Not planned:** replacing the frozen `12.4.1` `MERMAID_REFERENCE_BUNDLE.json` with a `13.x`
  browser DOM/pixel baseline (Merman aligns with `13.x` **semantics** and evolves rendering on Shoal
  + `PaintScene` rather than coupling to upstream `13.x` DOM/CSS churn).
