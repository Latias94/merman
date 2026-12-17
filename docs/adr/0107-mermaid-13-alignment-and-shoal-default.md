# ADR 0107: Mermaid 13 alignment and Shoal by default

- Status: Accepted 2026-12-17, implemented in v0.13.0
- Extends: [ADR-0104](0104-paint-scene-ir-and-dual-output-profiles.md), [ADR-0105](0105-ergonomic-feature-tiers-and-safe-facade-api.md) and [ADR-0106](0106-shoal-aesthetic-core.md)
- Amends: [ADR-0019](0019-generated-default-config.md) for the hardened key count and versioned admission overlay
- GA reference: [`mermaid@13.0.0`](../../tools/upstreams/mermaid-v13-oracle/ORACLE_LOCK.json), commit `4a8460282dc6802e8c818d04d4be116b79d7d48a`

## Context & Decision Drivers

Merman [v0.12.5](../release/UNRELEASED_CONTRACT_VERSIONS.md) targets Mermaid 12.4.1.
Mermaid 13 exposes detection, parsing, preparation and rendering in DOM-free Node. Its
author configuration, resolved defaults, layout registrations and SVG structure can now be
examined independently. Hosts need the same freedom when adopting new syntax.

- An editor needs source spans and diagnostics that agree with the renderer, including
  after a preamble edit or a cache hit.
- A native host needs one layout for preview, hit testing, vector replay and export.
  [Shoal](../rendering/SHOAL_LAYOUT.md) already serves 11 graph and container families.
  [`FitWidth`](../../crates/merman-render/src/family/capability.rs) covers 12/34 families
  in v0.12.5, including ten Shoal families plus Kanban and Packet.
- Rust embedders choose a dependency and license closure at build time. Distributed SDKs
  also serve existing callers that explicitly select legacy layouts.
- CSS and pan/zoom integrations depend on the v12 SVG structure. Adopting a grammar and
  changing the DOM have different migration costs.

## Decision

Merman v0.13.0 selects four independent defaults. Each has one owner.

| Layer | Owner | v0.13.0 default |
| --- | --- | --- |
| L0 — Input semantics | Source preparation | `CompatibilityPolicy::Mermaid13` |
| L1 — Compiled features | Cargo and artifact recipes | Shoal and native Compact support in Rust, Shoal added to SDK tiers |
| L2 — Layout | Shared graphical preparation | `prefer_shoal` for eligible families, built-in TidyTree for Mindmap |
| L3 — SVG output | SVG profile selection | Auto in Rust and CLI, Parity on Parity-capable v4 bindings |

### L0 — Input semantic compatibility policy

Select `CompatibilityPolicy::{Mermaid12, Mermaid13}` before preprocessing, detection,
parsing and presentation freeze. Carry the choice through analysis, prepared artifacts and
cache identity. A second request for the same source under a different policy gets its own
interpretation. `Mermaid12` preserves the exact 12.4.1 semantics under the host's resource
and security policy.

`Mermaid13` adopts the following input changes.

- Scan past a BOM, blank lines, `%%` comments and `%%{...}%%` directives before frontmatter.
  Preserve source order and original spans. Accept an empty fenced block and a closing
  `---` at EOF. A valid preamble can still leave an empty body for detection to diagnose.
- Apply frontmatter configuration and then the directives in source order. A leading
  `init` therefore wins a conflicting theme key. Drop one malformed directive with a
  diagnostic and retain its valid neighbors.
- Anchor C4 detection at the diagram header. `C4Container`, `C4Component`, `C4Dynamic`
  and `C4Deployment` inside a Flowchart label remain label text.
- Accept bare `subgraph` blocks, including adjacent ones. Retain `A@{ x: 40, y: 120 }`
  as optional pin metadata and warn when layout ignores the pin. Preserve Merman's
  rich CSS style support, including the `rgb(...)` case that GA rejects.
- Admit root `curve`, `lineHops` and `markdownAlwaysOn` through a versioned overlay on the
  generated config shape. Keep the 12.4.1 value and key projections reproducible.
- Normalize `auto` and `classic` to `default` and `classic-dark` to `dark` before theme-ID validation.
  Keep `theme: "default"` and the nine family-specific `redux-color` / `neo` defaults.
  Theme v2 remains the native authoring contract.

### Security and resource limits

[Site policy](../../crates/merman-core/src/config/site_security.rs) hardens **eight** keys:
`secure`, `securityLevel`, `startOnLoad`, `maxTextSize`, `suppressErrorRendering`,
`maxEdges`, `themeCSS` and `dompurifyConfig`. This corrects ADR-0019's historical count
of seven. Typed host policy applies after loading the generated upstream values.

- `SecurityLevel::Stricter` admits relative URLs only. Apply URL checks to the resolved
  target and report refused links. Site policy controls the level.
- `Mermaid13` defaults `maxEdges` to 5,000. `Constrained` clamps it to 500. Honor tighter
  caller limits and enforce the effective bound during graph construction.
- Reject YAML anchors and aliases under any of `Mermaid13`, `stricter` or `Constrained`.
  Apply this rule to actual YAML tokens so quoted text and block scalars retain their data.
- Route inline metadata through the [bounded YAML reader](../../crates/merman-core-preprocess/src/yaml/mod.rs).
  Its ceilings include 4 MiB of parser input, 256 nesting levels and a materialization
  budget of `max(64 KiB, 16 × input bytes)`. Apply tighter operation budgets first.
  Preserve cancellation checkpoints and propagate resource failures through directive
  recovery. Only malformed syntax qualifies for local recovery.
  The shared budget covers frontmatter, Flowchart, Agentflow, Kanban, Sequence and JSON/YAML.

### L1 — Compiled feature closure

Both `merman` and `merman-rustdoc` default to `all-diagrams`, `svg`, `layout-shoal` and
`native-compact`. The default builds resolve 125 and 132 unique normal packages respectively
on Windows x64. Both omit EPL-2.0 ELK, `roughr-merman` and the Parity emitter.

- `svg` selects shared `merman-render/svg-runtime` services. `native-compact` provides the
  native producer. The macro also enables `svg-inline-contract` for `sanitize = "strict"`,
  browser-inline validation and ID relocation across diagrams.
- `parity-svg` adds Mermaid 12.4.1 XML, CSS processing, HTML labels and sealed SVG fallback.
  Enable it for readable rustdoc output. `rough-svg` independently enables RoughJS-compatible
  hand-drawn and sketch paths. CLI defaults and distribution builds include both. The CLI's
  `rustdoc` workflow requires Parity for static DOM rewriting.
- `layout-shoal` and `layout-shoal-flat` are independent of SVG on the facade and renderer.
  Lean Flowchart with either layout and either lean output resolves 41 normal packages, down
  from 107 for full Shoal. `layout-mermaid-legacy` bundles Dagre, ELK and Cytoscape on `merman`.
- [Artifact profiles](../../capabilities/artifact-profiles-v2.json) select both SVG options
  in 25 recipes and neither in 27. `rust-svg-basic` selects only Parity. Standard and math
  native/WASI SDK tiers and Typst omit ELK. Full SDKs retain their legacy engines.

### L2 — Shared layout policy

Resolve author intent, compiled availability and host admission once at the **shared
graphical preparation boundary**. Preserve the distinction between an explicit request
and an inherited config default through presentation freeze.

1. Resolve explicit requests first. Normalize `elk.layered` to `Elk(Layered)` and `tree`
   to `tidy-tree`. Treat the `flowchart-elk` header as an explicit ELK selection.
2. Under `Mermaid13`, fail closed with a typed error for an unavailable explicit `elk`,
   `elk.*`, `flowchart-elk`, `dagre`, `cose-bilkent`, `grid`, `layered` or `tala` request.
   An unimplemented `elk.radial` reports unsupported even when layered ELK is installed.
   `Mermaid12` retains historical v12 registration fallback.
3. For implicit Mindmap layout, `appearance_selection.rs` selects built-in `TidyTree`
   (`tidy-tree`) under `Mermaid13` and `cose-bilkent` under `Mermaid12`. Preserve explicit
   user selections in both modes.
4. Apply `prefer_shoal` to implicit Flowchart, Agentflow, Class, State, ER, Requirement,
   Usecase, Swimlane, Architecture, C4 and Block layout. This excludes `flowchart-elk`
   and Mindmap. Other families keep their own layout rules.

Store the resolved backend with the prepared graph and include layout-affecting choices in
reuse checks. `Svg`, `SvgPlan`, `LayoutJson`, `LayoutSnapshot`, `EdgeGeometryJson`,
`DrawList`, `DrawListJson`, `Document`, encoded exports and `prepared` all consume that
same decision. Changing the output target or falling back from Compact to parity reuses it.

### L3 — Default SVG output profile

`SvgRequest::default()`, `Renderer::new()` and the CLI select Auto. For all 35 bare families,
Auto admits `NativeCompact`, projecting inherited HTML labels to SVG text and unowned Sankey
link colors to solid paint. Adding capabilities preserves that decision. Explicit HTML labels,
trusted `themeCSS` or `sankey.linkColor: gradient` require Parity. `handDrawn` and `sketch`
also require Rough. Missing or denied capabilities return `MissingCapability`. Encoded export
uses DirectPaint for admitted scenes and requires Parity for `SealedSvg` fallback.

`Renderer::parity_v12()` selects `Mermaid12`, `prefer_shoal=false` and `MermaidV12Parity`.
Compile `parity-svg` and the required engines. CLI `--svg-profile parity` selects markup alone,
while `--compat mermaid12` also selects legacy input and layout policy. Options JSON v4 keeps
Parity when `svg.profile` is omitted on capable builds and selects Auto on Compact-only builds.
Explicit `"parity"` requires the emitter.

### Shoal performance and quality

Both phases informed by Pele 1.13.0 shipped in 0.13.0. The measurements below use Windows x64
release builds on an Intel Core i9-13900KF.

- **Phase 1.** A bounding volume hierarchy reduced clearance query work on 128 compound groups
  from 104,361 to 13,728 units (86.85%, or 85.62% including index construction). Clearance
  stayed bit-for-bit identical. Reusable CSR storage in `TrackScratch` cut median track allocation
  for a dense 200-piece bipartite gap from 735.47 µs to 466.23 µs (36.61%). Shoal caches arc-length
  samples once per leg and reuses work-metered segment buffers for detached captions.
- **Phase 2.** Joint placement considers up to four competing labels per gap, reducing extra ranks
  and edge-order sensitivity. Bounded sifting after transpose reduced crossings by 11.1% on the
  plateau fixture while preserving editor stability. The 400-piece cap applies locally so independent
  clusters retain curved shelves. Optical anchoring reduced detached caption drift by 99.99% on the
  curved compound fixture. S13-07 and S13-08 remain layout research.

### Family scope and compatibility disposition

Add one logical `json` family with `json`, `json-beta`, `yaml` and `yaml-beta` headers and
`layoutKind: graph`. Split the preamble from the raw body before generic comment and
entity stripping. Preserve `%%` in JSON strings and YAML block scalars. Cover nested
objects, array fan-out, direction, class and style paths, and `collapseDepth`.

All 35 families support Compact, DrawList v1, DirectPaint and terminal output for admitted
inputs. The release also adds `c4-beta` blocks, calibrated Arimo advances and explicit Shoal
for EventModeling and Mindmap. Their defaults are native routing and TidyTree respectively.

| Disposition | v0.13.0 contract |
| --- | --- |
| Adopt | L0 additions and bounds, Shoal preference, TidyTree, theme aliases and JSON/YAML |
| Compatibility mode | Exact 12.4.1 input semantics and historical layout fallback via the v12 policy |
| Frozen | v12 parity reference, family appearance defaults and Theme v2 |
| Defer | Breaking label interpretation, additional plugins and DOM features listed under non-goals |

### Dual-track reference contract

- The [standing bundle](../../tools/upstreams/MERMAID_REFERENCE_BUNDLE.json) stays pinned
  to `mermaid@12.4.1` for `MermaidV12Parity` generation, verification and admission.
- The [DOM-free oracle](../../tools/upstreams/mermaid-v13-oracle/) runs GA in Node with a
  fresh instance per case, deterministic measurement and epoch time. Compare `detectType`,
  author `parse`, resolved `prepare` and `render` separately, including warnings and errors.
  Treat SVG hashes and structural flags as observations for differential review.
- [`mmdc@11.16.0`](../alignment/CLI_COMPATIBILITY.md) defines CLI compatibility. Reference
  CLI `12.2.0` serves the standing bundle. Mermaid 13 ships a separate `mermaid` CLI.
  [Tree-sitter](../../distribution/tree-sitter-mermaid/) owns its independent baseline.

## Considered Options

| Choice | Decision and trade-off |
| --- | --- |
| Auto for Rust and CLI | Bare inputs use Compact. Binding callers retain their v4 default and DOM-dependent hosts can request Parity. |
| **2A** typed errors vs **2B** / **2C** fallback | Substitution with a warning or silent substitution can produce valid output on the wrong backend. Typed errors let callers retry deliberately. Historical fallback belongs to v12 mode. |
| **3A** Shoal-first Rust closure vs **3B** bundled legacy engines | A smaller default dependency and license surface warrants explicit legacy features. SDK tiers preserve existing engine choices. |
| **4A** aliases vs **4B** changing defaults | Aliases accept GA names while preserving the appearance of existing documents. A palette migration needs separate visual review. |
| **5B** include JSON/YAML vs **5A** defer the family | One model serves four headers and all output paths. The raw-body split and bounded parser are part of the delivery cost. |
| Shoal vs GA `layered` default | Shoal integrates bounded work, `ShoalLayoutFrame` and width adaptation. Explicit `layered` remains available in builds that include it. |

## Verification Gates

### Enforced

- Exercise both policies on the same sources, cold and cached. Assert source spans, config
  precedence, pin warnings, alias mapping and the recorded accept/reject decisions.
- Test edge counts at and above each limit, inline YAML depth and materialization, anchors,
  relative URL admission, cancellation and propagation of typed resource errors.
- Compare backend identity across every L2 consumer and prepared replay. Exercise explicit,
  implicit and unavailable layouts with feature-reduced builds and v12 fallback fixtures.
- Check the default Cargo dependency graph, SDK license closures, runtime capability reports,
  rustdoc defaults and Typst size budget against each actual artifact.
- Run the frozen v12 gates with the v12 preset and required engines. Verify Parity DOM
  selectors separately from geometry. Test all four data headers, raw scalar fidelity,
  Compact admission, DrawList replay and ASCII output against family fixtures.

### Measured

Apply an anti-Goodhart rule to differential results. Track each case and its intended
disposition, including GA's missing-ELK warning versus L2's typed error. Record SVG
bytes and structure, layout quality, frame stability, latency, memory and compressed sizes
with the workload, host, feature set and codec. Review regressions in context. A better
aggregate match rate or faster median cannot compensate for an enforced failure.

## Consequences & Trade-offs

### Gains

Editors and exporters can share one prepared layout. Native hosts consume layout-direct
`PaintScene -> DrawList v1` without an XML/usvg round trip. DirectPaint uses `fonttide`
for PNG, JPEG, PDF and Outlined SVG export. These paths complement Theme v2, bounded work,
cooperative cancellation, zero-JS polyglot embedding and the single-binary `merman-lsp`
with ZenUML support.

### Costs

Two reference tracks and feature-dependent layouts require separate fixtures and builds.
Compare [browser payloads](../integrations/SCENARIO_TIERS.md) by capability and codec.
Other Rust renderers also expose scenes, including `mmdr` via SVG/usvg normalization.
The distinguishing property here is direct projection from layout.

### Migration impact

Review geometry snapshots and explicit layout requests when upgrading. For v12 replay,
enable `parity-svg` and the required legacy layouts and use `Renderer::parity_v12()`.
[Upgrade checklist](../release/V012X_TO_V0130_UPGRADE_GUIDE.md)

### Non-goals

- Defer GA's plain-text flip for unbackticked `a@{ label: "**x**" }`. Preserve existing
  label behavior and keep explicit backticked Markdown in the differential corpus.
- Defer Tala, automatic dual color-scheme stylesheets, Compact hyperlinks, `data-ast`,
  `--mermaid-*` CSS variables and gradient fills. Calibrated text advances ship without fonts.
