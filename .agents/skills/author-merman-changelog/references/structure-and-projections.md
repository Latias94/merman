# Changelog Structure, Narrative Patterns, and Projections

## Root `CHANGELOG.md` Narrative Template

Use narrative `###` story sections for major releases so readers understand **why** each headline change or refactor matters, followed by crisp **Benchmark Showcase**, **Breaking changes and upgrading**, and surface-tagged reference lists. Promote `## [Unreleased]` to `## [X.Y.Z] - YYYY-MM-DD` at release freeze and omit empty sections.

```markdown
## [Unreleased]

One-sentence release frame followed by 3 to 4 plain-language outcome bullets (readable by non-developers too) stating what changed, why it matters, and exact bounded observations with host context rather than universal multiplier claims:

- **<Product capability>:** Plain-English benefit and scope.
- **<Mechanism-backed improvement>:** What changed + exact `old -> new` measurement on the named test environment.

### <Flagship Story 1: Problem -> Mechanism -> Payoff>

One to two sentences stating the limitation in the previous release and why this change was worth making. One to two sentences describing how the new design works and what users get.

Optional 4- to 8-line minimal config/CLI snippet paired with a before/after visual comparison grid (never a lone decorative screenshot; link the maintained guide for full tutorials).

[Guide link](docs/...)

### Benchmarks and performance

Keep feature-local CLI font or startup measurements in their own story section — do not duplicate them into a second benchmark table.

#### 1. Version & layout engines compared (`<prev>` Dagre/ELK -> current Dagre/ELK/Shoal)

At release freeze, compare `<prev>` Dagre/ELK against current Dagre/ELK/Shoal on matched inputs in one table. During rolling `[Unreleased]` before a final release comparison is captured, show the committed single-binary Dagre vs. ELK vs. Shoal table and note that the paired `<prev>` vs. current run will be added at freeze.

| Workload | `<prev>` Dagre / ELK | Current Dagre / ELK | Current Shoal | Notes |
| --- | ---: | ---: | ---: | --- |
| Example graph | `...` | `4.26 ms` / `12.14 ms` | **`1.30 ms`** | Exact same host & matched inputs |

#### 2. Comparing with Mermaid v13, Pele, and `mmdc`

| Workload | Merman | Pele | Mermaid v13 |
| --- | ---: | ---: | ---: |
| Example graph | `0.409 ms` | `0.930 ms` | `1.171 ms` |

*Scope note: exact host, build/release identity, runtime difference (native Rust vs. Node), and transparent mention of scenarios where peers remain faster.*

### For Rust embedders: <architecture payoff>

- **<Refactor 1>:** State the old pain (compile coupling, binary bloat, forced engine) -> new capability unlocked for Rust embedders or downstream hosts -> link to ADR.

### Breaking changes and upgrading

- **Rust:** Exact old -> new API or Cargo feature shift with a short Before/After snippet and migration link.
- **Bindings, CLI, and Typst integrators:** One concise bullet listing the affected contract/schema versions and linking `docs/release/UNRELEASED_CONTRACT_VERSIONS.md` (avoid giant schema tables in `CHANGELOG.md`).

### Added

- **<Surface>:** User-visible addition with PR/issue links.

### Fixed

- **Rendering & geometry:** Grouped visual/layout/typography fixes.
- **CLI & ASCII:** Grouped CLI/terminal fixes.
- **Bindings & Packaging:** Grouped SDK, Typst, Playground, or Nix fixes.

### Security

- **<Surface>:** Security boundary hardened and attack class closed.
```

## Six-File Projection Matrix

| File | Audience | Include | Omit |
| --- | --- | --- | --- |
| `CHANGELOG.md` | All users, Rust embedders, CLI operators, integrators | Full Problem->Solution->Payoff narrative, Benchmark Showcase, Breaking/Upgrading across surfaces, Architecture payoff, Added/Fixed/Security, Contributors | CI/release-ops logs, internal-only test churn, non-comparative decorative images |
| `platforms/node/CHANGELOG.md` | `@mermanjs/node` and `@mermanjs/node-wasm` users | Node transport API version, Options JSON schema, Theme v2 / catalog operations, JS/TS ergonomics, Node allocator/wire perf, shared rendering/security fixes | CLI font flags, Rust Cargo features, mobile ABI changes |
| `platforms/flutter/CHANGELOG.md` | Dart / Flutter package users | Native C ABI & asset changes, Dart facade API, Options JSON / ASCII / Theme v2 schema changes, shared rendering/security fixes | CLI-only flags, Node/Web transports, Rust crate splits |
| `platforms/python/merman/CHANGELOG.md` | `merman` PyPI wheel users (PEP 440 headings) | UniFFI binding API version, Python wrapper ergonomics (`with`, typed results), Options JSON / Theme v2 schema, wheel compatibility, shared rendering/security fixes | CLI-only flags, Node/Web transports, Rust crate splits |
| `platforms/android/CHANGELOG.md` | Kotlin / Android JNI AAR & Maven users | JNI/AAR contract changes, Kotlin API, Options JSON / Theme v2 schema, R8/packaging fixes, shared rendering/security fixes | CLI-only flags, Node/Web transports, Rust crate splits |
| `platforms/apple/CHANGELOG.md` | SwiftPM / XCFramework users | UniFFI binding API version, Swift facade API, Options JSON / Theme v2 schema, SwiftPM/XCFramework packaging, shared rendering/security fixes | CLI-only flags, Node/Web transports, Rust crate splits |

Independently versioned products (`distribution/typst/merman`, `tools/vscode-extension`, `distribution/tree-sitter-mermaid`, `crates/roughr`, `vendor/*`) keep their own version axes; mention them in root `CHANGELOG.md` only when workspace changes directly affect them or when summarizing a coordinated milestone.

## Pre-Freeze Audit Checklist

- [ ] Top sections are readable by non-developers (docs authors, architects, product users); Rust/SDK internals stay in dedicated developer and upgrading sections.
- [ ] Every flagship story and breaking refactor explains **why** (old limitation -> mechanism -> user payoff), not just *what* changed.
- [ ] Benchmark tables report exact before/after measurements with host, font inventory, and workload context — no universal `Nx faster` hype claims on machine-dependent I/O.
- [ ] Zero internal iteration numbers or development codenames and zero self-comparisons of brand-new unreleased features against their own earlier drafts.
- [ ] Every embedded image proves a visual comparison (Before/After, Light/Dark/Custom override, or Engine A vs. B); zero lone decorative screenshots.
- [ ] Breaking changes separate silent behavior/snapshot shifts from compile-time/contract migrations, with opt-out flags, short Before/After snippets, and links to `UNRELEASED_CONTRACT_VERSIONS.md` and any preset/asset migration guide.
- [ ] Partial-rollout or experimental features state exact supported families, fail-closed boundaries, prebuilt vs. source availability (verified against `capabilities/artifact-profiles-v2.json`), and forward roadmap.
- [ ] No raw commit dumps, misleading verbatim PR titles, internal helper or test-only refactors, or release-ops run IDs; bullets in `Added`/`Fixed`/`Security` stay concise and scannable.
- [ ] New schemas/protocols start at `v1` and transitional `V2+` public type suffixes have been audited before freeze.
- [ ] All Mermaid examples use plain fenced code blocks (not ```` ```mermaid ````).
- [ ] Zero broken relative links, `#anchor` fragments (in `[Unreleased]`), or `<img>` paths across all six changelogs; retired paths in older releases point to immutable `v<version>` tags.
- [ ] `python scripts/verify_release_changelog.py --version <version> --require-date` passes with zero remaining `## [Unreleased]` headings.
