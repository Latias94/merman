# Merman Agent Instructions

Merman is a deterministic, browser-free Rust implementation of Mermaid parsing, layout, and headless rendering.

## Verification Commands

```sh
cargo fmt --all --check
cargo nextest run --locked -p <crate>
cargo clippy --locked -p <crate> --all-targets -- -D warnings
cargo run --locked -p xtask -- verify-architecture
cargo run --locked -p xtask -- ci
python3 scripts/verify_repo_hygiene.py
python3 scripts/verify_release_changelog.py
```

## Domain Judgment Calls

- **Mermaid parity vs. browser residuals**: Prefer source-backed parser, model, layout, and render semantics over pixel-perfect hacks or broad comparator normalization; treat browser-dependent behavior (`getBBox()`, font shaping/fallback, `foreignObject` HTML labels, RoughJS) as bounded verification residuals, and inspect the current baseline or rendered SVG before hard-coding diagram-prefixed DOM IDs.
- **Changelogs & SDK projections**: Write crisp, scannable Keep a Changelog bullets (1–2 short sentences per bullet; link out to ADRs, upgrade guides, or benchmark reports instead of long paragraphs) stating user-visible outcomes with host and workload context for measurements; omit internal CI, test, or helper churn. Project only surface-visible changes onto each governed SDK changelog (`platforms/{node,flutter,python/merman,android,apple}/CHANGELOG.md`) in that language's naming conventions.

For maintained user guides and ADRs, see `docs/README.md`.
