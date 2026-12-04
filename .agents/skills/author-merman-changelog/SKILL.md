---
name: author-merman-changelog
description: Author, refine, or freeze Merman's root CHANGELOG.md and five workspace-coupled SDK changelogs. Use when organizing [Unreleased] notes, preparing release notes across CLI/product and Rust library audiences, projecting changes onto Node/Flutter/Python/Android/Apple changelogs, or auditing links and verify_release_changelog.py compliance.
---

# Author Merman Changelog

Merman is both a **user-facing product suite** (`merman-cli`, Playground, LSP/VS Code, Typst, Container, prebuilt SDKs) and a **modular Rust library workspace** with five workspace-coupled language bindings. Write changelogs so a CLI operator, a Rust embedder, and a binding integrator can immediately understand **why** major changes happened, **what** they gain, and **how** to upgrade.

Use [structure and projections](references/structure-and-projections.md) for the narrative template, benchmark table pattern, 6-file projection matrix, and pre-freeze checklist.

## 1. Collect the verified delta

Never dump raw git commit logs into a changelog. Start from verified repository state:

1. Inspect the merged delta from the previous published workspace tag:
   ```sh
   git log --first-parent --oneline v<previous>..HEAD
   ```
2. Read the owning design, capability, and measurement sources so you can explain **motivation, exact availability, and evidence**, not just commit titles:
   - Contract shifts: `docs/release/UNRELEASED_CONTRACT_VERSIONS.md`, `docs/bindings/OPTIONS_JSON.md`, `docs/release/README.md`, and `contracts/abi/`. Update `UNRELEASED_CONTRACT_VERSIONS.md` and maintained owner docs (such as `docs/rendering/SVG_OUTPUT_PIPELINE.md`) whenever the changelog reveals contract or default-behavior drift.
   - Prebuilt availability & scope boundaries: `capabilities/artifact-profiles-v2.json` and `platforms/node/candidate-builds.json` so you state accurately which features ship in prebuilt CLI/Web/Node/SDK packages vs. source-only opt-in builds.
   - Design motivation & removals: relevant accepted ADRs in `docs/adr/`, migration guides in `docs/migrations/`, and `git ls-tree v<previous>` checks whenever presets, themes, or bundled assets were renamed or removed (ensure a concrete migration guide exists and is linked).
   - Pre-release version hygiene: scan `v<previous>..HEAD` for brand-new schemas/protocols (confirm they start at `v1`) and transitional `V2+` suffixes left on public Rust/TS types after old versions were removed.
   - Quantitative proof: committed benchmark reports in `docs/performance/reports/` and dated checkpoints in `docs/performance/`.
3. Separate **user-visible outcomes** from **internal churn**:
   - Keep: flagship product capabilities, CLI defaults/flags, theme or layout shifts, breaking API/feature/schema/transport changes, silent behavior/snapshot shifts from aggressive refactors, bounded performance/memory/size proof, user-visible rendering/parser/editor fixes, security hardening, and MSRV or packaging shifts.
   - Compress or omit: internal helper renames, test-only refactors (including test flakiness fixes), CI/script maintenance, or review-round churn. Never paste raw PR titles verbatim when they obscure orthogonal mechanisms (for example, explain that `ResvgSafe` defaulted to `SvgGeneration::Static` rather than saying it was "promoted to static SVG").

## 2. Write like a mature Rust product + library project

Model major releases on how **Typst**, **Bevy**, **Astral (`uv`/`ruff`)**, **Biome**, and **Zed** turn large releases into readable, persuasive release notes while keeping Keep a Changelog compliance:

1. **Progressive disclosure for non-developers and developers:** Not every reader is a Rust developer. Write the top showcase sections (opening summary, visuals, flagship stories, and benchmarks) in clear, jargon-free product language that documentation authors and architects can immediately follow; place Rust crate boundaries, Cargo features, internal IRs, and binding contracts cleanly in the dedicated developer/upgrading sections below.
2. **Release lead + concrete summary bullets:** Place directly beneath `## [Unreleased]` or `## [X.Y.Z] - YYYY-MM-DD`. Open with 3 to 4 crisp outcome bullets citing concrete scope and bounded measurements (not vague adjectives and not universal speedup multipliers).
3. **Narrative story subsections (`### <Story>`) for marquee changes (2 to 5 stories):**
   - For major releases (Theme v2, native CLI fonts, new layout engines, Mermaid baseline upgrades), do **not** flatten flagship stories into cramped single-line bullets under a generic list. Give each major story its own concise `###` subsection (6 to 15 lines).
   - Follow the **Problem -> Mechanism -> Payoff** arc:
     1. *Why it changed:* Name the concrete limitation in the previous release in 1 to 2 sentences (especially before any breaking redesign).
     2. *How it works / what changed:* Explain the underlying mechanism plainly so readers understand *why* behavior or speed changed.
     3. *Visual or minimal snippet proof:* Include a compact 4- to 8-line config/CLI snippet paired with a before/after comparison when visual (link the maintained guide for full tutorials).
4. **Non-duplicative Benchmark Showcase (`### Benchmarks and performance`):**
   - **One home per measurement:** Never repeat the same CLI font or feature numbers across the opening summary, its narrative section, and a separate benchmark table. Put feature-local I/O or startup observations directly inside that feature's story section, and reserve `### Benchmarks and performance` for rendering/layout comparisons.
   - **Mechanism + host environment over multiplier hype:** Never present machine-dependent I/O or font-scan measurements as universal "`Nx faster`" claims. Explain the mechanism (e.g., opening only requested faces instead of scanning every installed font directory) and report exact before/after figures alongside the host, font inventory, and workload.
   - **Organize rendering benchmarks cleanly:**
     1. **Version & layout-engine comparison** — at release freeze, compare the **previous release's existing engines** (e.g., `0.11.0` Dagre / ELK) against the **new release's Dagre / ELK / Shoal** on matched inputs in one table (during rolling `[Unreleased]` before a final release run is frozen, show the committed single-binary Dagre / ELK / Shoal table rather than padding a duplicate table or comparing a brand-new engine against its own internal drafts);
     2. **External peer comparisons** (Merman vs. `Mermaid v13`, `Pele`, and `mmdc`, transparently stating host/runtime differences and where peers remain faster).
   - Keep every table row strictly within one matched report/revision, and follow with concise bullets for structural runtime optimizations without a separate table.
5. **Zero internal development jargon:** Never leak internal iteration numbers and refactor ticket names into user-facing prose or benchmark tables, and do not list internal pre-release bugfix rounds of a brand-new feature under `### Fixed`.
6. **External-value framing for Rust embedders (`### For Rust embedders: ...`):**
   - Never explain an internal refactor purely by file or crate movement ("moved module X to crate Y").
   - State the **problem embedders or hosts felt before** (compile coupling, forced Dagre dependency, `<foreignObject>`/Base64 SVG bloat) and the **concrete payoff unlocked now** (narrower Cargo feature closures, smaller binaries, portable `NativeCompact` SVG, foundation for GPU/canvas backends).
7. **Visual proof rule (no decorative screenshots):**
   - Include images in `CHANGELOG.md` **only** when they prove a concrete visual difference (for example: Default vs. Preset Light vs. Preset Dark vs. Custom `extends` override, Before vs. After, or Engine A vs. Engine B side-by-side).
   - Do **not** embed a lone, unlabelled single-diagram screenshot that cannot demonstrate a difference to a reader. Link interactive Playground comparisons instead.
8. **Breaking changes & Upgrading (`### Breaking changes and upgrading`):**
   - Never bury breaking changes or silent behavioral shifts inside `### Changed` or top plain-language summary bullets.
   - For aggressive refactor cycles, split upgrading into two clear subsections when both apply:
     1. **`#### Behavior and snapshot changes to expect`** — default shifts, snapshot changes, fail-closed security tightening, and fallback/opt-out flags (changes that affect users even when their code still compiles);
     2. **`#### API, Cargo feature, and contract migrations`** — compile-time Rust/API shifts with concise 4- to 8-line **Before / After snippets**, plus one compact integrator bullet linking `docs/release/UNRELEASED_CONTRACT_VERSIONS.md` and any preset/schema migration guide.
9. **Compact scannable lists (`### Added`, `### Fixed`, `### Security`, `### Contributors`):**
   - Start bullets with bold surface tags (`**Rendering & geometry:**`, `**CLI & ASCII:**`, `**Bindings:**`, `**LSP & VS Code:**`, `**Web & Playground:**`). Group related PRs into crisp 2- to 3-line outcome-focused bullets — split overly dense 10-line catch-all bullets by surface or subsystem.
   - Add `### Contributors` only at release freeze.

## 3. Enforce Merman invariants

- **Plain fenced code blocks for Mermaid examples:** Use plain ```` ``` ```` or ```` ```text ```` (never ```` ```mermaid ````) in changelogs so GitHub displays the source instead of rendering it with GitHub's own Mermaid version.
- **No release-operations ledger noise:** Do not put upload counts, Actions run IDs, registry reconciliation logs, or publication checklists in `CHANGELOG.md`. Those belong in `docs/release/PUBLISH_ORDER.md`.
- **Honest scope, maturity, availability, and roadmap:** Clearly label experimental or partial-rollout features (such as Shoal, `NativeCompact`, or `DrawList v1` covering 5 of 34 families today), name concrete fail-closed boundaries and expansion plans, and verify against `capabilities/artifact-profiles-v2.json` which prebuilt archives include the feature vs. source-only opt-in builds.
- **Link & anchor permanence:** Keep all `[Unreleased]` links **and `#anchor` fragments** resolving cleanly against live maintained docs. When auditing historical released sections whose local files were later moved or deleted, point them to their immutable release tag (`https://github.com/Latias94/merman/blob/v<version>/...` or `raw.githubusercontent.com/.../v<version>/...` for images).

## 4. Project onto the five governed SDK changelogs

`scripts/verify_release_changelog.py` governs six files together:
- `CHANGELOG.md`
- `platforms/node/CHANGELOG.md`
- `platforms/flutter/CHANGELOG.md`
- `platforms/python/merman/CHANGELOG.md`
- `platforms/android/CHANGELOG.md`
- `platforms/apple/CHANGELOG.md`

When projecting changes to an SDK changelog:
- Include **only** changes visible through that SDK's own API, options schema, transport/ABI version, packaged capabilities, or diagram output.
- Omit CLI-only flags, Rust-only Cargo features, internal crate splits, or unrelated platform packaging details.
- Use language-idiomatic identifiers (camelCase in Node/Dart/Swift/Kotlin, snake_case in Python) and keep relative links valid from that file's directory depth (`../../docs/...` vs `../../../docs/...` for Python).
- For prereleases, project Python's heading with PEP 440 formatting (for example `0.12.0a1` for `0.12.0-alpha.1`).

## 5. Validate before committing or freezing

1. During active development on `main`, keep pending notes under `## [Unreleased]` (no date) directly above the latest dated release heading, and run:
   ```sh
   python scripts/verify_release_changelog.py --version <workspace-version>
   python -m unittest scripts/test_release_changelog.py
   ```
2. Before freezing an immutable release candidate (see [merman-release](../merman-release/SKILL.md)), promote every `## [Unreleased]` section across all six governed changelogs to `## [<version>] - <YYYY-MM-DD>` (leaving zero `## [Unreleased]` headings in any position), add `### Contributors`, and run:
   ```sh
   python scripts/verify_release_changelog.py --version <version> --require-date
   ```
3. Verify that every relative link and `<img>` path in all six changelogs resolves cleanly.
