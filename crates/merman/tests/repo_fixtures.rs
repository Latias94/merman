#![cfg(feature = "parity-svg")]
//! Consolidated repository-fixture integration test harness for `merman` (excluded from crates.io package).

#[path = "mindmap_br_variants_031.rs"]
mod mindmap_br_variants_031;

#[path = "outlined_svg.rs"]
mod outlined_svg;

#[path = "resvg_safe_fixture_smoke.rs"]
mod resvg_safe_fixture_smoke;

#[path = "zed_mermaid_issue_fixtures.rs"]
mod zed_mermaid_issue_fixtures;

#[path = "zed_pr_57644_corpus.rs"]
mod zed_pr_57644_corpus;
