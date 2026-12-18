# Documentation

Use this index to move from a Merman task to the maintained document that owns it. Exact
capability, package, fixture, dependency, and upstream-reference facts live with their structured
owners rather than being duplicated across Markdown files.

## Choose a path

| Task | Start here |
| --- | --- |
| Evaluate Merman or run a first example | [Project overview](../README.md) |
| Choose a tier for terminal, native vector, SVG, documents, browser, or analysis | [Scenario tiers](integrations/SCENARIO_TIERS.md), [measurement receipt](performance/scenario-tiers-latest.json), and [Choosing modes](integrations/CHOOSING_MODES.md) |
| Embed Merman in a Rust application | [Rust embedding guide](rendering/RUST_EMBEDDING.md) and [Capability guide](FEATURES.md) |
| Choose Rust families, features, outputs, or artifact profiles | [Capability guide](FEATURES.md) and [family selection ADR](adr/0091-selectable-diagram-families.md) |
| Choose a registry package or prebuilt product | [Prebuilt host guide](release/PREBUILT_PRODUCTS.md) and [package surfaces](release/PACKAGE_SURFACES.md) |
| Integrate a browser, Node.js, editor, linter, or Rust host | [Integration guide](integrations/README.md) and [resource policy](integrations/RESOURCE_POLICY.md) |
| Configure icon packs or binding options | [Binding options JSON](bindings/OPTIONS_JSON.md) and [icon registries](bindings/ICON_REGISTRIES.md) |
| Run the language server or check editor capabilities | [LSP overview](lsp/README.md) and [capabilities](lsp/CAPABILITIES.md) |
| Embed in Typst or inspect gallery outputs | [Typst package guide](../distribution/typst/merman/README.md) and [Typst gallery](typst/merman-gallery.md) |
| Develop or release the Tree-sitter grammar | [Tree-sitter development guide](development/TREE_SITTER_MERMAID.md) and [release guide](release/TREE_SITTER_MERMAID.md) |
| Check the selected upstream, diagram coverage, or parity evidence | [Alignment authority map](alignment/README.md) and [dashboard](alignment/STATUS.md) |
| Use Shoal layout, width adaptation, or headless layout JSON | [Shoal layout guide](rendering/SHOAL_LAYOUT.md) and [headless layout](rendering/HEADLESS_LAYOUT.md) |
| Paint native scenes with DrawList v1 or NativeCompact SVG | [Native Compact SVG and DrawList v1](rendering/DRAW_LIST.md) |
| Export Outlined SVG, PNG, JPEG, or PDF | [SVG, Outlined SVG, PNG, JPEG, and PDF output](rendering/RASTER_OUTPUT.md) |
| Embed or export SVG safely, or review security boundaries | [SVG output pipeline](rendering/SVG_OUTPUT_PIPELINE.md), [rendering security](security/RENDERING_SECURITY.md), [threat model](security/THREAT_MODEL.md), and [fuzzing](security/FUZZING.md) |
| Debug SVG geometry, canonical XML, or Shoal stress cases | [Shoal aesthetic audit](rendering/SHOAL_AESTHETIC_AUDIT.md), [SVG comparison](rendering/COMPARE_ALL_SVGS.md), [canonical XML](rendering/SVG_CANONICAL_XML.md), and [debug SVG generation](rendering/DEBUG_SVG.md) |
| Select or author a native theme | [Theme v2 guide](rendering/custom-diagram-themes.md), [Theme v1 to v2 migration](migrations/theme-v1-to-v2.md), and [family support](rendering/diagram-theme-coverage.md) |
| Render terminal diagrams or inspect ASCII support and tradeoffs | [ASCII and Unicode rendering](rendering/ascii/README.md) and [support matrix](rendering/ASCII_SUPPORT_MATRIX.md) |
| Understand current architecture | [model/source ownership](adr/0099-model-and-source-boundaries.md), [family/operation contract](adr/0073-family-owned-diagram-architecture.md), and [Shoal aesthetic core](adr/0106-shoal-aesthetic-core.md) |
| Follow workspace crate boundaries and facade design | [Vertical workspace ownership](adr/0103-vertical-workspace-crate-boundaries.md), [paint scenes and SVG profiles](adr/0104-paint-scene-ir-and-dual-output-profiles.md), and [Rust features and safe facade](adr/0105-ergonomic-feature-tiers-and-safe-facade-api.md) |
| Review v0.13 defaults and compatibility | [ADR-0107 — Mermaid 13 alignment and Shoal by default](adr/0107-mermaid-13-alignment-and-shoal-default.md) |
| Review dependency selection or CI ownership | [Dependency policy](DEPENDENCY_POLICY.md) and [CI guide](development/CI.md) |
| Read renderer benchmarks or investigate performance | [Reader-facing results](performance/reports/README.md), [benchmark contract](performance/BENCHMARKING.md), and [runbook](performance/RUNBOOK.md) |
| Prepare, operate, or expand a release | [Release operator guide](release/RELEASING.md), [CLI release contract](release/CLI.md), and [adding a surface](release/ADDING_SURFACE.md) |
| Compare releases or substantiate release claims | [Comparative release reports](release/RELEASE_REPORTS.md) |
| Upgrade between releases or review unreleased contract changes | [Versioned upgrade index](release/README.md), [0.12.x to 0.13.0 upgrade guide](release/V012X_TO_V0130_UPGRADE_GUIDE.md), [0.11.0 to 0.12.0 upgrade guide](release/V0110_TO_V0120_UPGRADE_GUIDE.md), [Mermaid 13.0 migration](migrations/mermaid-13-0.md), and [unreleased contract audit](release/UNRELEASED_CONTRACT_VERSIONS.md) |
| Migrate current-source Rust models, output inputs, or semantic JSON | [Model/source migration](migrations/model-source-boundaries.md) and [historical deep diagram lifecycle (`v0.10.0`)](https://github.com/Latias94/merman/blob/v0.10.0/docs/migrations/deep-diagram-lifecycle.md) |
| Reuse parsed source, migrate geometry budgets, or mount responsive Web diagrams | [Host integration migration](migrations/render-reuse-host-integration.md) |
| Align to another Mermaid release | [Mermaid upgrade playbook](release/MERMAID_UPGRADE_PLAYBOOK.md) |

## Documentation model

| Class | Meaning | Representative entries |
| --- | --- | --- |
| Current authority | Defines current architecture, policy, or supported behavior. | [`adr/0099-model-and-source-boundaries.md`](adr/0099-model-and-source-boundaries.md), [`alignment/README.md`](alignment/README.md) |
| Operator guide | Gives a maintained procedure for contributors or release operators. | [`release/RELEASING.md`](release/RELEASING.md), [`release/MERMAID_UPGRADE_PLAYBOOK.md`](release/MERMAID_UPGRADE_PLAYBOOK.md), [`rendering/UPSTREAM_SVG_BASELINES.md`](rendering/UPSTREAM_SVG_BASELINES.md) |
| Machine input | Is consumed as structured data by code or automation at an owner path. | [`../capabilities/feature-surface-v1.json`](../capabilities/feature-surface-v1.json), [`../capabilities/artifact-profiles-v2.json`](../capabilities/artifact-profiles-v2.json), [`../tools/upstreams/REPOS.lock.json`](../tools/upstreams/REPOS.lock.json) |
| Reproducible evidence | Supports a maintained compatibility, release, or performance contract. | Selected-source fixture manifests, admission receipts, and [`performance/contracts/`](performance/contracts/) |

Keep documentation that helps users choose, integrate, operate, or understand Merman. Preserve
architectural decisions in ADRs and explain current limitations beside their owning guide or
contract. Read an ADR's status and amendments before applying it.

Completed implementation plans, agent handoffs, session logs, duplicate audits, and superseded
status reports belong in Git history. Delete them when their useful decisions have reached the
maintained owner; do not create an archive directory or a second execution ledger. Temporary
investigations and raw local verification output belong under ignored `target/` or outside the
repository. Keep measured evidence only when a maintained claim or executable contract needs it.

Machine gates may validate structured inputs, executable examples, manifests, fixtures, and
generated projections. They must not depend on ordinary prose wording, Markdown file pairing,
backtick paths, or historical document identifiers.
