# Documentation

Use this index to move from a Merman task to the maintained document that owns it. Exact
capability, package, fixture, dependency, and upstream-reference facts live with their structured
owners rather than being duplicated across Markdown files.

## Choose a path

| Task | Start here |
| --- | --- |
| Evaluate Merman or run a first example | [Project overview](../README.md) |
| Choose Rust families, features, outputs, or artifact profiles | [Capability guide](FEATURES.md) and [family selection ADR](adr/0091-selectable-diagram-families.md) |
| Choose a registry package or delivery channel | [Package surface guide](release/PACKAGE_SURFACES.md) |
| Integrate a browser, Node.js, editor, linter, or Rust host | [Integration guide](integrations/README.md) |
| Develop or release the Tree-sitter grammar | [Tree-sitter development guide](development/TREE_SITTER_MERMAID.md) and [release guide](release/TREE_SITTER_MERMAID.md) |
| Check the selected upstream, diagram coverage, or parity evidence | [Alignment authority map](alignment/README.md) and [dashboard](alignment/STATUS.md) |
| Embed or export SVG safely | [SVG output pipeline](rendering/SVG_OUTPUT_PIPELINE.md) and [rendering security](security/RENDERING_SECURITY.md) |
| Replay and audit Shoal rendering stress cases | [Shoal aesthetic audit](rendering/SHOAL_AESTHETIC_AUDIT.md) |
| Select or author a native theme | [Theme v2 guide](rendering/custom-diagram-themes.md) and [family support](rendering/diagram-theme-coverage.md) |
| Render terminal diagrams or inspect ASCII support and tradeoffs | [ASCII and Unicode rendering](rendering/ascii/README.md) and [support matrix](rendering/ASCII_SUPPORT_MATRIX.md) |
| Understand current architecture | [Repository context](../CONTEXT.md), [model/source ownership](adr/0099-model-and-source-boundaries.md), [family/operation contract](adr/0073-family-owned-diagram-architecture.md), and [Shoal aesthetic core](adr/0106-shoal-aesthetic-core.md) |
| Follow the accepted v0.11 architecture direction | [Vertical workspace ownership](adr/0103-vertical-workspace-crate-boundaries.md), [paint scenes and SVG profiles](adr/0104-paint-scene-ir-and-dual-output-profiles.md), and [Rust features and safe facade](adr/0105-ergonomic-feature-tiers-and-safe-facade-api.md) |
| Contribute or understand CI ownership | [CI guide](development/CI.md) |
| Read renderer benchmarks or investigate performance | [Reader-facing results](performance/reports/README.md), [benchmark contract](performance/BENCHMARKING.md) and [runbook](performance/RUNBOOK.md) |
| Prepare or operate a release | [Release operator guide](release/RELEASING.md) |
| Compare releases or substantiate release claims | [Comparative release reports](release/RELEASE_REPORTS.md) |
| Upgrade between releases or native/query contracts | [Versioned upgrade index](release/README.md), including [alpha.7 → 0.8.0](release/ALPHA7_TO_0_8_0_UPGRADE_GUIDE.md) |
| Migrate current-source Rust models, output inputs, or semantic JSON | [Model/source migration](migrations/model-source-boundaries.md) and [deep diagram lifecycle migration](migrations/deep-diagram-lifecycle.md) |
| Reuse parsed source, migrate geometry budgets, or mount responsive Web diagrams | [Current development migration](migrations/render-reuse-host-integration.md) |
| Align to another Mermaid release | [Mermaid upgrade playbook](release/MERMAID_UPGRADE_PLAYBOOK.md) |

## Documentation model

| Class | Meaning | Representative entries |
| --- | --- | --- |
| Current authority | Defines current architecture, policy, or supported behavior. | [`../CONTEXT.md`](../CONTEXT.md), [`adr/0099-model-and-source-boundaries.md`](adr/0099-model-and-source-boundaries.md), [`alignment/README.md`](alignment/README.md) |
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
