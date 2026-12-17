# Mermaid 13.0 alignment migration

Merman `0.13.0` uses a **dual-track** compatibility model anchored by
[ADR-0107](../adr/0107-mermaid-13-alignment-and-shoal-default.md):

- **Standing SVG parity baseline:** Mermaid `12.4.1` (`9667c1be1b0735890aa3d2663b4bc3a9cd5be613`)
  in [MERMAID_REFERENCE_BUNDLE.json](../../tools/upstreams/MERMAID_REFERENCE_BUNDLE.json) and frozen
  `crates/merman-core/src/generated/default_config*.json` remain unchanged for deterministic `v12`
  parity verification.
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
  - Theme aliases `classic` -> `default` and `classic-dark` -> `dark`.
- **Syntax updates:** C4 anchors all five headers (`C4Context`, `C4Container`, `C4Component`,
  `C4Dynamic`, `C4Deployment`) with a word boundary under `Mermaid13`; bare `subgraph` assigns a
  deterministic `subGraph<n>` id; `\\,` escapes and unquoted `font-family` lists are handled in
  style separators; `A@{ x, y }` pin metadata parses with a warning when pinned.

### Layout and output defaults (L1–L3)

- **L1 (Mindmap):** Implicit `tidy-tree` layout under `Mermaid13`.
- **L2 (Graph layout):** Implicit **Shoal** preference across the 11 supported families
  (`flowchart`, `agentflow`, `swimlane`, `class`, `state`, `er`, `requirement`, `usecase`,
  `architecture`, `c4`, `block`), shared across `render_svg`, `render_prepared`, `SvgPlan`,
  `LayoutJson`, `EdgeGeometryJson`, `Document`, and `DrawList`.
- **Fail-closed explicit layouts (Fork 2A):** Under `Mermaid13`, explicit `elk`, `elk.*`
  (including `elk.layered`), `flowchart-elk`, `dagre`, `cose-bilkent`, `grid`, `layered`, and
  `tala` return typed errors when unavailable instead of silently falling back. Under `Mermaid12`,
  legacy fallback behavior (including ignoring `elk.layered`) is preserved.
- **L3 (SVG profile):** Default stays `MermaidV12Parity`; `NativeCompact` / `DrawList v1` /
  `DirectPaint` coverage expands from `20/34` to **`27/35`** families (adding `swimlane`, `block`,
  `mindmap`, `architecture`, `requirement`, `usecase`, and `json`).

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
- **Terminal (ASCII/Unicode):** Structured outline projection (`24/35` ASCII families) with ASCII
  and Unicode tree connectors, exact numbers, duplicate keys, collapse controls, and terminal-safe
  quoted output.

## Deferred beyond 0.13.0

- `c4-beta` syntax, `layout: tala` engine, and `theme: "auto"`.
- `<a>`, `data-ast`, and `--mermaid-*` CSS variables inside `NativeCompact`.
- Unbackticked `a@{ label: "**x**" }` plain-text flip.
- Vendored Arimo font metric table.
- Remaining 11 unsupported ASCII diagram families.
- Threading shared `YamlInlineBudget` / anchor rejection into Kanban and Sequence inline `@{ ... }`
  metadata blocks, and adding an optional `compatibility` selector to Options JSON v4.
- `v0.14` decoupling of `parity-svg` and `roughr` from default Rust builds.
- `merman-lsp` first-class language-server admission for `json` (explicitly tracked in
  `NOT_YET_ADMITTED_PUBLIC_DIAGRAM_TYPES`) and `@mermanjs/tree-sitter-mermaid` grammar/WASM
  generation for `json` (pending a `tree-sitter-cli@0.27.2` generation pass).
- Replacing the standing `12.4.1` `MERMAID_REFERENCE_BUNDLE.json` with a full `13.x` SVG baseline.
