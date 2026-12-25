#!/usr/bin/env python3
"""Plan CI owners and sub-lanes, and aggregate same-run gate results."""

from __future__ import annotations

import argparse
import json
import os
import posixpath
import re
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Iterable, Mapping, Sequence


OWNER_NAMES = (
    "arch",
    "cli",
    "core",
    "fuzz",
    "grammar",
    "hygiene",
    "node",
    "npm",
    "performance",
    "platform",
    "python",
    "security",
    "typst",
    "vscode",
    "web",
    "workflow",
)

LANE_NAMES = (
    "cli_archives",
    "feature_matrix",
    "fuzz_runtime",
    "github_action",
    "host_matrix",
    "nix_package",
    "parser_diff",
    "shoal_stress",
    "theme_contracts",
)

FUZZ_TARGET_GROUPS = (
    "ascii",
    "ffi",
    "parse",
    "render",
    "svg",
    "tree-sitter",
)

PLAN_SCHEMA_VERSION = 4

_ALL_OWNERS = frozenset(OWNER_NAMES)
_ALL_LANES = frozenset(LANE_NAMES)
_ALL_FUZZ_GROUPS = frozenset(FUZZ_TARGET_GROUPS)
_CORE_OWNERS = frozenset({"core", "hygiene"})
_CORE_LANES = frozenset({"feature_matrix", "host_matrix", "shoal_stress", "theme_contracts"})
_TIERED_LANE_OWNERS = {"cli_archives": "cli", "fuzz_runtime": "fuzz", "nix_package": "cli"}
_NIX_INSTALL_CHECK_SCRIPTS = frozenset({
    "scripts/ascii_capability_contract.py",
    "scripts/verify_cli_installation.py",
})
_NIX_PACKAGE_FILES = _NIX_INSTALL_CHECK_SCRIPTS | {"default.nix", "flake.lock", "flake.nix"}
_CLI_ARCHIVE_FILES = _NIX_INSTALL_CHECK_SCRIPTS | {
    ".github/workflows/cli-distribution.yml",
    "crates/merman-cli/Cargo.toml",
    "crates/merman-lsp/Cargo.toml",
    "dist-workspace.toml",
    "scripts/artifact_profile_recipe.py",
    "scripts/capability_surface_contract.py",
    "scripts/cli_container_smoke.py",
    "scripts/generate_cli_assets.py",
    "scripts/linux_binary_compatibility.py",
    "scripts/release_archive.py",
    "scripts/release_process.py",
    "scripts/verify_cli_assets.py",
    "scripts/verify_cli_release_archive.py",
    "scripts/verify_cli_system_resources.py",
    "scripts/verify_lsp_release_archive.py",
}
_CLI_ARCHIVE_PREFIXES = ("crates/merman-cli/assets/", "distribution/cli/", "distribution/container/")
_TREE_SITTER_FUZZ_CORPUS = "distribution/tree-sitter-mermaid/fuzz/corpus/"
_GENERATED_PYTHON_CONTRACTS = frozenset({
    "crates/merman-uniffi/python/binding_contract.py",
    "crates/merman-uniffi/python/resource_options.py",
    "platforms/python/merman/src/merman/_binding_contract.py",
    "platforms/python/merman/src/merman/_resource_options.py",
})
_LIVE_PUSH_OWNERS = _ALL_OWNERS - {"arch"}
_ARCH_SNAPSHOT_WORKFLOW = ".github/workflows/arch-package.yml"
_GITHUB_ACTION_SNAPSHOT_WORKFLOW = ".github/workflows/cli-distribution.yml"
_SCOPED_HOST_MATRIX_EXACT_PATHS = frozenset({
    "crates/merman/Cargo.toml",
    "crates/merman/src/render/environment.rs",
    "crates/merman/src/svg/mod.rs",
    "crates/merman/tests/direct_export.rs",
    "crates/merman/tests/native_flowchart_typography.rs",
    "crates/merman/tests/native_memory_allocator.rs",
    "crates/merman/tests/native_swimlane_typography.rs",
    "crates/merman/tests/render_timezone.rs",
    "crates/merman/tests/runtime_determinism.rs",
    "crates/merman/tests/sequence_layout_export.rs",
    "crates/merman-bindings-core/Cargo.toml",
    "crates/merman-bindings-core/src/metadata.rs",
    "crates/merman-bindings-core/src/resource_contract.rs",
    "crates/merman-bindings-core/src/services.rs",
    "crates/merman-bindings-core/src/transport_boundary.rs",
    "crates/merman-bindings-core/src/transport_contract.rs",
    "crates/merman-bindings-core/src/transport_handles.rs",
})
_SCOPED_HOST_MATRIX_PREFIXES = (
    "crates/merman/tests/native_export",
    "crates/merman/tests/native_font",
    "crates/merman-bindings-core/src/artifact_contract",
)
_SCOPED_HOST_MATRIX_TOKENS = ("font", "export", "platform", "ffi")
_ZERO_OID = "0" * 40
_GIT_OBJECT_ID = re.compile(r"[0-9a-f]{40}")

_PAGES_DEPLOY_WORKFLOWS = frozenset({
    ".github/workflows/pages-deploy.yml",
    ".github/workflows/pages.yml",
})
_PAGES_DEPLOY_FILES = frozenset({
    "Cargo.lock",
    "Cargo.toml",
    "THIRD_PARTY_NOTICES.md",
    "distribution/tree-sitter-mermaid/tree-sitter-mermaid.wasm",
    "distribution/tree-sitter-mermaid/queries/portable/highlights.scm",
    "scripts/check-svg-safety-policy.mjs",
    "scripts/generate-svg-safety-policy.mjs",
    "scripts/svg-safety-policy.mjs",
    "scripts/sync-release-legal-materials.py",
    "tools/vscode-extension/src/preview-svg-safety-policy.ts",
})
_PAGES_DEPLOY_DIRECTORIES = (
    "contracts/abi/",
    "THIRD_PARTY_LICENSES/",
    "crates/",
    "platforms/web/",
    "playground/",
)
_PAGES_DEPLOY_LICENSE_PREFIX = "LICENSE-"
_PAGES_DEPLOY_PATH_LIMIT = 300


@dataclass(frozen=True)
class _CrateSpec:
    prefix: str
    owners: frozenset[str]
    svg_parity: bool = False
    lanes: frozenset[str] = frozenset()
    fuzz_groups: frozenset[str] = frozenset()


_CORE_PARSER_CRATE = {
    "owners": frozenset({"core", "fuzz", "hygiene"}),
    "svg_parity": True,
    "lanes": frozenset({"parser_diff"}),
    "fuzz_groups": frozenset({"ffi", "parse", "render"}),
}
_ASCII_CRATE = {
    "owners": frozenset({"core", "fuzz", "hygiene"}),
    "lanes": frozenset({"feature_matrix"}),
    "fuzz_groups": frozenset({"ascii"}),
}
_RENDER_CRATE = {
    "owners": frozenset({"core", "fuzz", "hygiene"}),
    "svg_parity": True,
    "lanes": frozenset({"shoal_stress"}),
    "fuzz_groups": frozenset({"ffi", "render", "svg"}),
}
_FONT_CONTRACT_LANES = frozenset({"feature_matrix", "host_matrix"})

_CRATE_SPECS: tuple[_CrateSpec, ...] = (
    _CrateSpec("crates/fonttide/", _CORE_OWNERS | {"cli"}, lanes=_FONT_CONTRACT_LANES),
    _CrateSpec("crates/merman-android-jni/", frozenset({"core", "hygiene", "platform"})),
    _CrateSpec(
        "crates/merman-ascii-test-contracts/",
        frozenset({"core", "hygiene", "node", "npm", "platform", "python", "web"}),
        lanes=frozenset({"feature_matrix"}),
    ),
    _CrateSpec(
        "crates/merman-bindings-core/",
        frozenset({"core", "hygiene", "node", "npm", "platform", "python", "web"}),
        lanes=frozenset({"feature_matrix"}),
    ),
    _CrateSpec(
        "crates/merman-cli/assets/",
        frozenset({"cli", "core", "hygiene"}),
        lanes=frozenset({"feature_matrix", "host_matrix"}),
    ),
    _CrateSpec(
        "crates/merman-cli/src/markdown/",
        frozenset({"cli", "core", "hygiene"}),
        lanes=frozenset({"feature_matrix", "host_matrix"}),
    ),
    _CrateSpec(
        "crates/merman-cli/",
        frozenset({"cli", "core", "hygiene"}),
        lanes=frozenset({"feature_matrix", "host_matrix", "shoal_stress"}),
    ),
    _CrateSpec(
        "crates/merman-doc/",
        frozenset({"cli", "core", "hygiene"}),
        lanes=frozenset({"feature_matrix", "host_matrix"}),
    ),
    _CrateSpec(
        "crates/merman-export/",
        frozenset({"cli", "core", "hygiene"}),
        lanes=frozenset({"feature_matrix", "host_matrix"}),
    ),
    _CrateSpec(
        "crates/merman-fs-tx/",
        frozenset({"cli", "core", "hygiene"}),
        lanes=frozenset({"feature_matrix", "host_matrix"}),
    ),
    _CrateSpec(
        "crates/merman-icon-fetch/",
        frozenset({"cli", "core", "hygiene"}),
        lanes=frozenset({"feature_matrix", "host_matrix"}),
    ),
    _CrateSpec(
        "crates/merman-ffi/",
        frozenset({"core", "fuzz", "hygiene", "platform"}),
        lanes=frozenset({"feature_matrix", "host_matrix"}),
        fuzz_groups=frozenset({"ffi"}),
    ),
    _CrateSpec(
        "crates/merman-node/",
        frozenset({"core", "hygiene", "node", "npm", "security"}),
    ),
    _CrateSpec("crates/merman-typst-plugin/", frozenset({"core", "hygiene", "typst"})),
    _CrateSpec(
        "crates/merman-uniffi/",
        frozenset({"core", "hygiene", "platform", "python"}),
        lanes=frozenset({"feature_matrix"}),
    ),
    _CrateSpec(
        "crates/merman-wasi/",
        frozenset({"core", "hygiene", "platform", "security"}),
    ),
    _CrateSpec(
        "crates/merman-wasm/",
        frozenset({"core", "hygiene", "npm", "web"}),
        lanes=frozenset({"feature_matrix"}),
    ),
    _CrateSpec(
        "crates/merman-analysis/",
        frozenset({"core", "hygiene", "npm", "vscode", "web"}),
    ),
    _CrateSpec(
        "crates/merman-editor-core/",
        frozenset({"core", "hygiene", "npm", "vscode", "web"}),
    ),
    _CrateSpec(
        "crates/merman-lsp/",
        frozenset({"core", "hygiene", "npm", "vscode", "web"}),
    ),
    _CrateSpec(
        "crates/merman/",
        frozenset({"core", "fuzz", "hygiene"}),
        lanes=frozenset({"feature_matrix", "shoal_stress"}),
        fuzz_groups=frozenset({"ffi", "parse", "render"}),
    ),
    _CrateSpec("crates/dugong/", _CORE_OWNERS, svg_parity=True),
    _CrateSpec("crates/dugong-graphlib/", _CORE_OWNERS, svg_parity=True),
    _CrateSpec("crates/manatee/", _CORE_OWNERS, svg_parity=True),
    _CrateSpec("crates/merman-ascii/", **_ASCII_CRATE),
    _CrateSpec("crates/merman-ascii-core/", **_ASCII_CRATE),
    _CrateSpec("crates/merman-ascii-graph/", **_ASCII_CRATE),
    _CrateSpec("crates/merman-ascii-sequence/", **_ASCII_CRATE),
    _CrateSpec("crates/merman-ascii-structured/", **_ASCII_CRATE),
    _CrateSpec("crates/merman-core/", **_CORE_PARSER_CRATE),
    _CrateSpec("crates/merman-core-flow/", **_CORE_PARSER_CRATE),
    _CrateSpec("crates/merman-core-graph/", **_CORE_PARSER_CRATE),
    _CrateSpec("crates/merman-core-preprocess/", **_CORE_PARSER_CRATE),
    _CrateSpec("crates/merman-core-sequence/", **_CORE_PARSER_CRATE),
    _CrateSpec("crates/merman-core-structured/", **_CORE_PARSER_CRATE),
    _CrateSpec("crates/merman-model/", **_CORE_PARSER_CRATE),
    _CrateSpec(
        "crates/merman-markup/",
        frozenset({"core", "fuzz", "hygiene"}),
        svg_parity=True,
        lanes=frozenset({"parser_diff"}),
        fuzz_groups=frozenset({"ffi", "parse", "render", "svg"}),
    ),
    _CrateSpec("crates/merman-elk-layered/", _CORE_OWNERS, svg_parity=True),
    _CrateSpec("crates/merman-fixture-render-context/", _CORE_OWNERS, svg_parity=True),
    _CrateSpec(
        "crates/merman-layout-elk/",
        _CORE_OWNERS,
        svg_parity=True,
        lanes=frozenset({"host_matrix"}),
    ),
    _CrateSpec(
        "crates/merman-layout-shoal/",
        _CORE_OWNERS,
        lanes=frozenset({"shoal_stress"}),
    ),
    _CrateSpec("crates/merman-render/", **_RENDER_CRATE),
    _CrateSpec("crates/merman-render-charts/", **_RENDER_CRATE),
    _CrateSpec("crates/merman-render-core/", **_RENDER_CRATE),
    _CrateSpec("crates/merman-render-flow/", **_RENDER_CRATE),
    _CrateSpec("crates/merman-render-graph/", **_RENDER_CRATE),
    _CrateSpec("crates/merman-render-sequence/", **_RENDER_CRATE),
    _CrateSpec("crates/merman-render-structured/", **_RENDER_CRATE),
    _CrateSpec("crates/merman-unicode-linebreak/", _CORE_OWNERS, svg_parity=True),
    _CrateSpec(
        "crates/merman-theme-contract/",
        _CORE_OWNERS,
        svg_parity=True,
        lanes=frozenset({"theme_contracts"}),
    ),
    _CrateSpec(
        "crates/merman-rustdoc/",
        _CORE_OWNERS,
        lanes=frozenset({"feature_matrix", "host_matrix"}),
    ),
    _CrateSpec("crates/roughr/", _CORE_OWNERS, svg_parity=True),
    _CrateSpec(
        "crates/xtask/src/cmd/typst_",
        frozenset({"core", "hygiene", "typst"}),
        lanes=frozenset({"feature_matrix", "host_matrix"}),
    ),
    _CrateSpec(
        "crates/xtask/src/cmd/editor_",
        frozenset({"core", "hygiene", "npm", "vscode", "web"}),
        lanes=frozenset({"feature_matrix", "host_matrix"}),
    ),
    _CrateSpec(
        "crates/xtask/src/cmd/playground_",
        frozenset({"core", "hygiene", "npm", "vscode", "web"}),
        lanes=frozenset({"feature_matrix", "host_matrix"}),
    ),
    _CrateSpec(
        "crates/xtask/src/cmd/native_abi.rs",
        frozenset({"core", "hygiene", "platform"}),
        lanes=frozenset({"feature_matrix", "host_matrix"}),
    ),
    _CrateSpec(
        "crates/xtask/",
        _CORE_OWNERS,
        lanes=frozenset({"feature_matrix", "host_matrix"}),
    ),
    _CrateSpec(
        "vendor/krilla/",
        frozenset({"cli", "core", "hygiene"}),
        lanes=frozenset({"host_matrix"}),
    ),
    _CrateSpec(
        "vendor/krilla-svg/",
        frozenset({"cli", "core", "hygiene"}),
        lanes=frozenset({"host_matrix"}),
    ),
    _CrateSpec(
        "vendor/resvg/",
        frozenset({"cli", "core", "hygiene"}),
        lanes=frozenset({"host_matrix"}),
    ),
    _CrateSpec(
        "vendor/usvg/",
        frozenset({"cli", "core", "hygiene"}),
        lanes=frozenset({"host_matrix"}),
    ),
)

_CRATE_EXACT_OWNER_RULES: dict[str, tuple[frozenset[str], frozenset[str]]] = {
    "crates/fonttide/Cargo.toml": (_CORE_OWNERS | {"security"}, _FONT_CONTRACT_LANES),
    "crates/merman/Cargo.toml": (
        frozenset({"core", "fuzz", "hygiene", "performance"}),
        frozenset({"feature_matrix", "host_matrix", "shoal_stress", "theme_contracts"}),
    ),
    "crates/xtask/Cargo.toml": (
        frozenset({"core", "hygiene", "typst"}),
        frozenset({"feature_matrix", "host_matrix"}),
    ),
    "crates/xtask/src/cmd/profile_budget.rs": (
        frozenset({"core", "hygiene", "typst"}),
        frozenset({"feature_matrix", "host_matrix"}),
    ),
    "crates/xtask/src/cmd/wasm_size_matrix.rs": (
        frozenset({"core", "hygiene", "typst", "web"}),
        frozenset({"feature_matrix", "host_matrix"}),
    ),
    "crates/xtask/src/cmd/wasm_module_surface.rs": (
        frozenset({"core", "hygiene", "typst"}),
        frozenset({"feature_matrix", "host_matrix"}),
    ),
}

_SVG_PARITY_PREFIXES = (
    "crates/xtask/src/cmd/compare/",
    "crates/xtask/src/cmd/upstream_svg_provenance/",
    "tools/upstreams/",
)
_SVG_PARITY_EXACT_PATHS = frozenset(
    {
        "crates/merman/Cargo.toml",
        "crates/merman/src/operation.rs",
        "crates/merman/src/render.rs",
        "crates/merman/src/svg/mod.rs",
        "crates/xtask/src/cmd/admission.rs",
        "crates/xtask/src/cmd/fixtures.rs",
        "crates/xtask/src/cmd/flowchart_elk_corpus.rs",
        "crates/xtask/src/cmd/import/mod.rs",
        "crates/xtask/src/cmd/mermaid_reference.rs",
        "crates/xtask/src/cmd/parser_differential.rs",
        "tools/mermaid-cli/parser-oracle.mjs",
        "tools/mermaid-cli/parser-oracle.test.mjs",
        "crates/xtask/src/cmd/mod.rs",
        "crates/xtask/src/cmd/paths.rs",
        "crates/xtask/src/cmd/snapshots.rs",
        "crates/xtask/src/cmd/upstream_svg_policy.rs",
        "crates/xtask/src/cmd/upstream_svg_provenance.rs",
        "crates/xtask/src/cmd/upstream_svg_support.rs",
        "crates/xtask/src/generated/mermaid_reference.rs",
        "crates/xtask/src/main.rs",
        "crates/xtask/src/svgdom.rs",
        "fixtures/_upstream/flowchart-elk-11.16.1/_manifest.json",
        "playground/tests/.npmrc",
        "playground/tests/package-lock.json",
        "playground/tests/package.json",
        "playground/tests/root-viewport-oracle.spec.ts",
        "playground/tests/root-viewport-oracle.ts",
        "playground/tests/root-viewport-residuals.ts",
        "playground/tests/run-root-viewport-oracle.mjs",
    }
)
_SVG_PARITY_EXCLUDED_FIXTURE_PREFIXES = (
    "fixtures/_deferred/",
    "fixtures/_upstream/",
    "fixtures/_verification/shoal-stress/",
    "fixtures/bindings/",
)
_PARSER_DIFF_EXACT_PATHS = frozenset(
    {
        "crates/xtask/src/cmd/parser_differential.rs",
        "tools/mermaid-cli/parser-oracle.mjs",
        "tools/mermaid-cli/parser-oracle.test.mjs",
    }
)
_THEME_CONTRACT_PREFIXES = (
    "crates/merman/src/theme",
    "crates/merman/tests/native_theme",
    "crates/merman/tests/prepared_source",
    "crates/merman/tests/render_operation",
    "crates/merman-render-core/src/theme",
    "crates/merman-render-core/src/svg_css/",
    "crates/merman-render/src/theme",
)

_WORKFLOW_OWNER_RULES: dict[str, tuple[frozenset[str], frozenset[str], frozenset[str]]] = {
    ".github/workflows/arch-package.yml": (
        frozenset({"arch", "hygiene", "workflow"}),
        frozenset(),
        frozenset(),
    ),
    ".github/workflows/cli-distribution.yml": (
        frozenset({"cli", "hygiene", "workflow"}),
        frozenset({"github_action"}),
        frozenset(),
    ),
    ".github/workflows/fuzz.yml": (
        frozenset({"fuzz", "hygiene", "workflow"}),
        frozenset(),
        _ALL_FUZZ_GROUPS,
    ),
    ".github/workflows/npm-audit.yml": (
        frozenset({"hygiene", "npm", "workflow"}),
        frozenset(),
        frozenset(),
    ),
    ".github/workflows/pages.yml": (
        frozenset({"hygiene", "web", "workflow"}),
        frozenset(),
        frozenset(),
    ),
    ".github/workflows/pages-deploy.yml": (
        frozenset({"hygiene", "web", "workflow"}),
        frozenset(),
        frozenset(),
    ),
    ".github/workflows/performance.yml": (
        frozenset({"hygiene", "performance", "workflow"}),
        frozenset(),
        frozenset(),
    ),
    ".github/workflows/security-audit.yml": (
        frozenset({"hygiene", "security", "workflow"}),
        frozenset(),
        frozenset(),
    ),
    ".github/workflows/tree-sitter-mermaid.yml": (
        frozenset({"grammar", "hygiene", "workflow"}),
        frozenset(),
        frozenset(),
    ),
    ".github/workflows/update-caches.yml": (
        frozenset({"hygiene", "workflow"}),
        frozenset(),
        frozenset(),
    ),
    ".github/workflows/vscode-extension.yml": (
        frozenset({"cli", "hygiene", "vscode", "workflow"}),
        frozenset(),
        frozenset(),
    ),
}

_HYGIENE_ONLY_EXACT_PATHS = frozenset(
    {
        ".editorconfig",
        ".gitattributes",
        ".gitignore",
        ".github/CODEOWNERS",
        ".github/pull_request_template.md",
        "AGENTS.md",
        "CONTEXT.md",
        "tools/publish.py",
    }
)
_HYGIENE_ONLY_PREFIXES = (
    ".agents/",
    ".github/ISSUE_TEMPLATE/",
    "distribution/crates-io/",
    "tools/debug/",
)

_SCRIPT_EXACT_OWNER_RULES: dict[str, tuple[frozenset[str], frozenset[str], frozenset[str]]] = {
    "platforms/node/scripts/install-root-package.py": (
        frozenset({"hygiene", "node", "npm"}),
        frozenset(),
        frozenset(),
    ),
    "scripts/test_build_python_uniffi_wheel.py": (frozenset({"hygiene", "python"}), frozenset(), frozenset()),
    "scripts/test_ci_plan.py": (frozenset({"hygiene", "workflow"}), frozenset(), frozenset()),
    "scripts/test_ci_workflows.py": (frozenset({"hygiene", "workflow"}), frozenset(), frozenset()),
    "scripts/test_release_workflow_security.py": (frozenset({"hygiene", "workflow"}), frozenset(), frozenset()),
    "scripts/release_preflight_evidence.py": (frozenset({"hygiene", "workflow"}), frozenset(), frozenset()),
    "scripts/test_release_preflight_evidence.py": (frozenset({"hygiene", "workflow"}), frozenset(), frozenset()),
    "scripts/verify_v2_presets.py": (_CORE_OWNERS, frozenset({"theme_contracts"}), frozenset()),
    "scripts/linux_binary_compatibility.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/cli_container_smoke.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/test_linux_binary_compatibility.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/audit_plan.py": (frozenset({"hygiene", "npm", "security"}), frozenset(), frozenset()),
    "scripts/artifact_profile_recipe.py": (
        frozenset({"cli", "core", "hygiene", "platform", "python", "security", "typst", "vscode"}),
        frozenset({"feature_matrix", "host_matrix"}),
        frozenset(),
    ),
    "scripts/generate-rust-license-report.py": (frozenset({"hygiene", "security"}), frozenset(), frozenset()),
    "scripts/cargo_lock_identity.py": (frozenset({"hygiene", "security", "web"}), frozenset(), frozenset()),
    "scripts/strict_json.py": (frozenset({"hygiene", "security", "web"}), frozenset(), frozenset()),
    "scripts/test_audit_plan.py": (frozenset({"hygiene", "npm", "security"}), frozenset(), frozenset()),
    "scripts/test_build_android.py": (frozenset({"hygiene", "platform"}), frozenset(), frozenset()),
    "scripts/test_publish.py": (frozenset({"hygiene"}), frozenset(), frozenset()),
    "scripts/collect_release_facts.py": (frozenset({"hygiene"}), frozenset(), frozenset()),
    "scripts/renderer_fork_consumer.py": (frozenset({"hygiene"}), frozenset(), frozenset()),
    "scripts/test_renderer_fork_consumer.py": (frozenset({"hygiene"}), frozenset(), frozenset()),
    "scripts/verify-release-recovery.py": (frozenset({"hygiene"}), frozenset(), frozenset()),
    "scripts/test_verify_release_recovery.py": (frozenset({"hygiene"}), frozenset(), frozenset()),
    "scripts/test_verify_prerelease_compatibility.py": (_CORE_OWNERS, frozenset(), frozenset()),
    "scripts/verify_artifact_dependency_closures.py": (
        frozenset({"hygiene", "security", "typst"}),
        frozenset(),
        frozenset(),
    ),
    "scripts/verify_prerelease_compatibility.py": (_CORE_OWNERS, frozenset(), frozenset()),
    "scripts/check_path_lengths.py": (frozenset({"hygiene"}), frozenset(), frozenset()),
    "scripts/test_check_path_lengths.py": (frozenset({"hygiene"}), frozenset(), frozenset()),
    "scripts/verify_release_changelog.py": (frozenset({"hygiene"}), frozenset(), frozenset()),
    "scripts/verify_repo_hygiene.py": (frozenset({"hygiene"}), frozenset(), frozenset()),
    "scripts/test_repo_hygiene.py": (frozenset({"hygiene"}), frozenset(), frozenset()),
    "scripts/ascii_capability_contract.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/capability_surface_contract.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/release_archive.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/release_process.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/test_verify_lsp_release_archive.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/verify_cli_assets.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/verify_cli_installation.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/verify_cli_process_matrix.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/verify_cli_release_archive.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/verify_cli_system_resources.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/verify_homebrew_install.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/verify_lsp_release_archive.py": (frozenset({"cli", "hygiene"}), frozenset(), frozenset()),
    "scripts/reconcile_pub_package.py": (frozenset({"hygiene", "platform"}), frozenset(), frozenset()),
    "scripts/test_ci_workflow_android_emulator.py": (frozenset({"hygiene", "platform"}), frozenset(), frozenset()),
    "scripts/test_reconcile_pub_package.py": (frozenset({"hygiene", "platform"}), frozenset(), frozenset()),
    "scripts/verify-platform-bindings.py": (frozenset({"hygiene", "platform"}), frozenset(), frozenset()),
    "scripts/verify_flutter_pub_package.py": (frozenset({"hygiene", "platform"}), frozenset(), frozenset()),
    "scripts/reconcile_pypi_wheels.py": (frozenset({"hygiene", "python"}), frozenset(), frozenset()),
    "scripts/test_reconcile_pypi_wheels.py": (frozenset({"hygiene", "python"}), frozenset(), frozenset()),
    "scripts/generate-npm-license-report.mjs": (frozenset({"hygiene", "vscode", "web"}), frozenset(), frozenset()),
    "scripts/npm-command.mjs": (frozenset({"hygiene", "node", "vscode", "web"}), frozenset(), frozenset()),
    "scripts/npm-license-report.test.mjs": (frozenset({"hygiene", "vscode", "web"}), frozenset(), frozenset()),
    "scripts/test_npm_package_group.py": (frozenset({"hygiene", "npm"}), frozenset(), frozenset()),
    "scripts/test_pages_workflow.py": (frozenset({"hygiene", "web"}), frozenset(), frozenset()),
    "scripts/test_fuzz_config.py": (frozenset({"fuzz", "hygiene"}), frozenset(), _ALL_FUZZ_GROUPS),
}

_SCRIPT_PREFIX_OWNER_RULES = (
    ("scripts/android_", frozenset({"hygiene", "platform"})),
    ("scripts/test_android_", frozenset({"hygiene", "platform"})),
    ("scripts/apple_", frozenset({"hygiene", "platform"})),
    ("scripts/test_apple_", frozenset({"hygiene", "platform"})),
    ("scripts/native_static_", frozenset({"hygiene", "platform", "security"})),
    ("scripts/test_native_static_", frozenset({"hygiene", "platform", "security"})),
    ("scripts/sdk_", frozenset({"core", "hygiene", "platform", "security"})),
    ("scripts/test_sdk_", frozenset({"core", "hygiene", "platform", "security"})),
    ("scripts/build-python-", frozenset({"hygiene", "python"})),
    ("scripts/python_", frozenset({"hygiene", "python"})),
    ("scripts/test_python_", frozenset({"hygiene", "python"})),
    ("scripts/build-apple-", frozenset({"hygiene", "platform"})),
    ("scripts/flutter_", frozenset({"hygiene", "platform"})),
    ("scripts/native_symbol_", frozenset({"hygiene", "platform"})),
    ("scripts/test_flutter_", frozenset({"hygiene", "platform"})),
    ("scripts/test_native_symbol_", frozenset({"hygiene", "platform"})),
    ("scripts/test_verify_platform_", frozenset({"hygiene", "platform"})),
    ("scripts/test_verify_flutter_", frozenset({"hygiene", "platform"})),
    ("scripts/node_", frozenset({"hygiene", "node", "npm"})),
    ("scripts/test_node_", frozenset({"hygiene", "node", "npm"})),
    ("scripts/npm_", frozenset({"hygiene", "npm"})),
    ("scripts/test_web_", frozenset({"hygiene", "npm", "web"})),
    ("scripts/web_", frozenset({"hygiene", "npm", "web"})),
    ("scripts/check-svg-", frozenset({"hygiene", "npm", "vscode", "web"})),
    ("scripts/generate-svg-", frozenset({"hygiene", "npm", "vscode", "web"})),
    ("scripts/svg-", frozenset({"hygiene", "npm", "vscode", "web"})),
    ("scripts/cli_", frozenset({"cli", "hygiene"})),
    ("scripts/generate_cli_", frozenset({"cli", "hygiene"})),
    ("scripts/test_cli_", frozenset({"cli", "hygiene"})),
    ("scripts/test_generate_cli_", frozenset({"cli", "hygiene"})),
    ("scripts/test_nix_", frozenset({"cli", "hygiene"})),
    ("scripts/test_verify_cli_", frozenset({"cli", "hygiene"})),
    ("scripts/test_verify_homebrew_", frozenset({"cli", "hygiene"})),
    ("scripts/verify_rustsec_", frozenset({"hygiene", "security"})),
    ("scripts/test_verify_rustsec_", frozenset({"hygiene", "security"})),
)

_GENERATED_CONTRACT_PREFIX_RULES = (
    ("platforms/web/src/generated/", frozenset({"core", "hygiene", "npm", "web"})),
    ("platforms/node/src/generated/", frozenset({"core", "hygiene", "node", "npm", "security"})),
    ("platforms/flutter/lib/src/generated/", frozenset({"core", "hygiene", "platform"})),
    ("platforms/apple/Sources/Merman/Generated/", frozenset({"core", "hygiene", "platform"})),
)
_GENERATED_CONTRACT_EXACT_RULES = {
    "platforms/android/src/main/kotlin/io/merman/MermanBindingContract.kt": frozenset(
        {"core", "hygiene", "platform"}
    ),
    "platforms/android/src/main/kotlin/io/merman/MermanResourceOptions.kt": frozenset(
        {"core", "hygiene", "platform"}
    ),
    "platforms/android/src/main/kotlin/io/merman/MermanTextMeasurementOperation.kt": frozenset(
        {"core", "hygiene", "platform"}
    ),
    "platforms/android/src/main/kotlin/io/merman/MermanTextMeasurementResultKind.kt": frozenset(
        {"core", "hygiene", "platform"}
    ),
    "platforms/android/src/main/kotlin/io/merman/MermanTextMeasurementVocabulary.kt": frozenset(
        {"core", "hygiene", "platform"}
    ),
}
_PLAYGROUND_EXAMPLE_CATALOG_OWNERS = frozenset({"core", "hygiene", "npm", "web"})
_PLAYGROUND_EXAMPLE_CATALOG_INPUT_PREFIX = "playground/examples/"
_PLAYGROUND_EXAMPLE_CATALOG_OUTPUT = "playground/src/generated/examples.ts"

_HYGIENE_SCRIPT_PREFIXES = (
    "scripts/artifact_",
    "scripts/capability_",
    "scripts/crates_io_",
    "scripts/generate-rust-license-",
    "scripts/release-",
    "scripts/release_",
    "scripts/sync-release-",
    "scripts/test_artifact_",
    "scripts/test_crates_io_",
    "scripts/test_generate_rust_license_",
    "scripts/test_release_",
    "scripts/test_sync_",
    "scripts/test_verify_artifact_",
    "scripts/test_verify_crate_",
    "scripts/test_verify_independent_",
    "scripts/test_verify_third_",
    "scripts/verify-independent-",
    "scripts/verify_artifact_",
    "scripts/verify_crate_",
    "scripts/verify-third-",
)
_NONCANONICAL_SCRIPT_SUFFIXES = (
    ".backup",
    ".bak",
    ".generated",
    ".orig",
    ".tmp",
    "~",
)
# Additional outputs checked by generate-rust-license-report.py.
_RUST_LICENSE_REPORT_PATHS = frozenset(
    {
        "platforms/android/THIRD_PARTY_LICENSES/rust-cargo-dependencies.json",
        "platforms/apple/THIRD_PARTY_LICENSES/rust-cargo-dependencies.json",
        "platforms/flutter/THIRD_PARTY_LICENSES/rust-cargo-dependencies.json",
        "platforms/python/merman/THIRD_PARTY_LICENSES/rust-cargo-dependencies.json",
        "platforms/web/legal/rust-cargo-dependencies/web-analysis.json",
        "platforms/web/legal/rust-cargo-dependencies/web-ascii.json",
        "platforms/web/legal/rust-cargo-dependencies/web-editor.json",
        "platforms/web/legal/rust-cargo-dependencies/web-full.json",
        "platforms/web/legal/rust-cargo-dependencies/web-render.json",
    }
)
_STATUS_PATH_COUNTS = {
    "A": 1,
    "B": 1,
    "D": 1,
    "M": 1,
    "T": 1,
    "U": 1,
    "X": 1,
    "C": 2,
    "R": 2,
}


class GateError(ValueError):
    """The aggregate cannot prove that every selected owner succeeded."""


@dataclass(frozen=True)
class Change:
    status: str
    paths: tuple[str, ...]


@dataclass(frozen=True)
class _PathDecision:
    owners: frozenset[str]
    reason: str
    broad: bool = False
    svg_parity: bool = False
    lanes: frozenset[str] = frozenset()
    fuzz_groups: frozenset[str] = frozenset()


def parse_name_status_z(raw: bytes) -> list[Change]:
    """Parse ``git diff --name-status -z`` without line-oriented assumptions."""

    if not raw:
        return []
    if not raw.endswith(b"\0"):
        raise ValueError("name-status data is not NUL terminated")

    fields = raw.split(b"\0")
    fields.pop()
    changes: list[Change] = []
    index = 0
    while index < len(fields):
        status = fields[index].decode("ascii", "strict")
        index += 1
        kind = status[:1]
        path_count = _STATUS_PATH_COUNTS.get(kind)
        if path_count is None or (kind in {"C", "R"} and not status[1:].isdigit()):
            raise ValueError(f"unsupported git name-status token: {status!r}")
        if index + path_count > len(fields):
            raise ValueError(f"incomplete git name-status record: {status!r}")

        paths = tuple(
            _decode_and_validate_path(field) for field in fields[index : index + path_count]
        )
        index += path_count
        changes.append(Change(status=status, paths=paths))
    return changes


def _changes_touch_arch(changes: Sequence[Change]) -> bool:
    return any(
        path == _ARCH_SNAPSHOT_WORKFLOW or path.startswith("distribution/arch/")
        for change in changes
        for path in change.paths
    )


def _changes_touch_github_action(changes: Sequence[Change]) -> bool:
    return any(
        path == _GITHUB_ACTION_SNAPSHOT_WORKFLOW
        or path.startswith("distribution/github-action/")
        for change in changes
        for path in change.paths
    )


def _requires_scoped_host_matrix(path: str) -> bool:
    if path in _SCOPED_HOST_MATRIX_EXACT_PATHS or path.startswith(_SCOPED_HOST_MATRIX_PREFIXES):
        return True
    if path.startswith(("crates/merman/", "crates/merman-bindings-core/")):
        lowered = path.lower()
        return any(token in lowered for token in _SCOPED_HOST_MATRIX_TOKENS)
    return False


def _pr_tiered_lanes(changes: Sequence[Change]) -> dict[str, str]:
    reasons: dict[str, str] = {}
    for change in changes:
        for path in change.paths:
            if path in _NIX_PACKAGE_FILES or path.startswith("nix/"):
                reasons["nix_package"] = f"Nix package input changed: {path}"
            if path in _CLI_ARCHIVE_FILES or path.startswith(_CLI_ARCHIVE_PREFIXES):
                reasons["cli_archives"] = f"GNU archive or container input changed: {path}"
            if path == ".github/workflows/fuzz.yml" or path.startswith(("fuzz/", _TREE_SITTER_FUZZ_CORPUS)):
                reasons["fuzz_runtime"] = f"fuzz input changed: {path}"
    return reasons


def plan_changes(
    changes: Sequence[Change],
    *,
    base: str,
    head: str,
    merge_group: bool = False,
) -> dict[str, Any]:
    """Return a deterministic owner and sub-lane plan for parsed repository changes."""

    owners = {name: False for name in OWNER_NAMES}
    reasons: dict[str, list[str]] = {name: [] for name in OWNER_NAMES}
    lanes = {name: False for name in LANE_NAMES}
    fuzz_groups: set[str] = set()
    svg_parity = False

    if not changes:
        return _plan_document(
            base=base,
            head=head,
            changes=[],
            owners=owners,
            reasons=reasons,
            svg_parity=False,
            lanes=lanes,
            fuzz_targets=[],
            merge_group=merge_group,
            fallback=False,
            fallback_reason=None,
            empty=True,
        )

    fallback_reason: str | None = None
    for change in changes:
        for path in change.paths:
            decision = _classify_path(path)
            if decision.broad:
                fallback_reason = decision.reason
                break
            for owner in decision.owners:
                owners[owner] = True
                reasons[owner].append(decision.reason)
            for lane in decision.lanes:
                lanes[lane] = True
            fuzz_groups.update(decision.fuzz_groups)
            if decision.svg_parity:
                svg_parity = True

            audit_owner = _dependency_audit_owner(path)
            if audit_owner is not None and audit_owner not in decision.owners:
                owners[audit_owner] = True
                reasons[audit_owner].append(f"dependency audit input changed: {path}")

            if _requires_svg_parity(path):
                selector_reason = f"SVG parity input changed: {path}"
                svg_parity = True
                owners["core"] = True
                reasons["core"].append(selector_reason)
                if _requires_parser_diff(path):
                    lanes["parser_diff"] = True
        if fallback_reason is not None:
            break

    if fallback_reason is not None:
        include_arch = _changes_touch_arch(changes)
        include_github_action = _changes_touch_github_action(changes)
        tiered_reasons = _pr_tiered_lanes(changes)
        owners = {
            name: (name in _LIVE_PUSH_OWNERS or (name == "arch" and include_arch))
            for name in OWNER_NAMES
        }
        reasons = {
            name: [fallback_reason] if owners[name] else []
            for name in OWNER_NAMES
        }
        lanes = {
            name: (
                include_github_action
                if name == "github_action"
                else (merge_group or name in tiered_reasons)
                if name in _TIERED_LANE_OWNERS
                else True
            )
            for name in LANE_NAMES
        }
        fuzz_groups = set(_ALL_FUZZ_GROUPS)
        svg_parity = True
    else:
        if merge_group and owners["core"]:
            lanes["host_matrix"] = True
            lanes["feature_matrix"] = True
            lanes["theme_contracts"] = True

        tiered_reasons = _pr_tiered_lanes(changes)
        for lane, owner in _TIERED_LANE_OWNERS.items():
            if lane in tiered_reasons:
                lanes[lane] = True
                owners[owner] = True
                reasons[owner].append(tiered_reasons[lane])
            elif merge_group and owners[owner]:
                lanes[lane] = True
    if owners["fuzz"] and not fuzz_groups:
        fuzz_groups = set(_ALL_FUZZ_GROUPS)

    return _plan_document(
        base=base,
        head=head,
        changes=[{"status": change.status, "paths": list(change.paths)} for change in changes],
        owners=owners,
        reasons=reasons,
        svg_parity=svg_parity,
        lanes=lanes,
        fuzz_targets=sorted(fuzz_groups) if owners["fuzz"] else [],
        merge_group=merge_group,
        fallback=fallback_reason is not None,
        fallback_reason=fallback_reason,
        empty=False,
    )


def _git_diff_changes(
    repository: Path, base: str, head: str, *, detect_renames: bool = True,
) -> tuple[list[Change] | None, str | None]:
    diff_options = (
        ["--find-renames"] if detect_renames else ["--no-renames", "--ignore-submodules=none"]
    )
    command = [
        "git",
        "-C",
        os.fspath(repository),
        "diff",
        "--name-status",
        "-z",
        *diff_options,
        "--no-ext-diff",
        base,
        head,
        "--",
    ]
    try:
        completed = subprocess.run(command, check=False, capture_output=True)
    except OSError as exc:
        return None, f"git diff failed to start: {exc}"
    if completed.returncode != 0:
        diagnostic = completed.stderr.decode("utf-8", "replace").strip()
        detail = f": {diagnostic}" if diagnostic else ""
        return None, f"git diff failed with exit {completed.returncode}{detail}"
    try:
        return parse_name_status_z(completed.stdout), None
    except ValueError as exc:
        return None, f"git diff output was malformed: {exc}"


def plan_repository_diff(
    repository: Path,
    base: str,
    head: str,
    *,
    merge_group: bool = False,
) -> dict[str, Any]:
    """Resolve an exact Git diff, selecting every owner when Git cannot prove it."""

    changes, error = _git_diff_changes(repository, base, head)
    if error is not None or changes is None:
        return _fallback_plan(base, head, error or "git diff failed", merge_group=merge_group)
    return plan_changes(changes, base=base, head=head, merge_group=merge_group)


def plan_push_diff(
    repository: Path,
    *,
    base: str,
    head: str,
    reason: str,
    event_path: Path | None = None,
) -> dict[str, Any]:
    """Select diff-scoped post-merge owners with full core host/feature/theme lanes.

    Falls back to `plan_push_full` when the push diff is unavailable (for example, an initial
    push with an all-zero base OID or a failed git diff). For classified plans, drops `web` only
    when `pages-deploy.yml` independently covers the exact push.
    """

    if not reason.strip():
        raise ValueError("push diff-plan reason must not be empty")

    if not _GIT_OBJECT_ID.fullmatch(base) or base == _ZERO_OID or not _GIT_OBJECT_ID.fullmatch(head):
        return plan_push_full(repository, base=base, head=head, reason=reason, event_path=event_path)

    changes, error = _git_diff_changes(repository, base, head)
    if error is not None or changes is None:
        return plan_push_full(repository, base=base, head=head, reason=reason, event_path=event_path)

    plan = plan_changes(changes, base=base, head=head, merge_group=True)
    if (
        not plan["fallback"]
        and plan["owners"]["web"]
        and event_path is not None
        and _pages_deploy_covers_push(repository, base, head, event_path)
    ):
        plan["owners"]["web"] = False
        plan["reasons"]["web"] = []
        plan["changes"] = []
        if not any(plan["owners"].values()):
            plan["empty"] = True
    return plan


def plan_push_full(
    repository: Path,
    *,
    base: str,
    head: str,
    reason: str,
    event_path: Path | None = None,
) -> dict[str, Any]:
    """Select the full live post-merge sweep, gating stale release-snapshot checks by diff.

    All live code owners and lanes run unless Pages covers Web for this exact push.
    The two external published-release
    checks (`arch` -> v0.9.0 AUR tarball, `github_action` -> v0.9.0 download smoke) only run
    when their packaging/workflow files changed, or fail closed if the push diff is unavailable.
    """

    if not reason.strip():
        raise ValueError("push full-plan reason must not be empty")

    base = base if _GIT_OBJECT_ID.fullmatch(base) else _ZERO_OID
    head = head if _GIT_OBJECT_ID.fullmatch(head) else _ZERO_OID
    include_arch = False
    include_github_action = False
    if base == _ZERO_OID:
        include_arch = True
        include_github_action = True
    else:
        changes, error = _git_diff_changes(repository, base, head)
        if error is not None or changes is None:
            include_arch = True
            include_github_action = True
        else:
            diff_plan = plan_changes(changes, base=base, head=head)
            include_arch = diff_plan["owners"]["arch"]
            include_github_action = diff_plan["lanes"]["github_action"]

    owners = {name: (name in _LIVE_PUSH_OWNERS or (name == "arch" and include_arch)) for name in OWNER_NAMES}
    if event_path is not None and _pages_deploy_covers_push(repository, base, head, event_path):
        owners["web"] = False
    lanes = {
        name: (True if name != "github_action" else include_github_action)
        for name in LANE_NAMES
    }
    return _plan_document(
        base=base,
        head=head,
        changes=[],
        owners=owners,
        reasons={name: [reason] if owners[name] else [] for name in OWNER_NAMES},
        svg_parity=True,
        lanes=lanes,
        fuzz_targets=list(FUZZ_TARGET_GROUPS),
        merge_group=False,
        fallback=False,
        fallback_reason=None,
        empty=False,
    )


def _pages_deploy_covers_push(repository: Path, base: str, head: str, event_path: Path) -> bool:
    if base == head or _ZERO_OID in (base, head):
        return False
    try:
        event = json.loads(event_path.read_text(encoding="utf-8"))
    except (OSError, ValueError, RecursionError):
        return False
    if (
        not isinstance(event, dict)
        or event.get("ref") != "refs/heads/main"
        or event.get("before") != base
        or event.get("after") != head
        or any(event.get(flag) is not False for flag in ("forced", "created", "deleted"))
    ):
        return False

    git = ["git", "-C", os.fspath(repository)]
    try:
        commits = subprocess.run(
            [*git, "rev-parse", f"{base}^{{commit}}", f"{head}^{{commit}}"],
            check=True,
            capture_output=True,
        ).stdout.splitlines()
        if commits != [base.encode("ascii"), head.encode("ascii")]:
            return False
        subprocess.run(
            [*git, "merge-base", "--is-ancestor", base, head], check=True, capture_output=True,
        )
    except (OSError, subprocess.CalledProcessError):
        return False
    changes, error = _git_diff_changes(repository, base, head, detect_renames=False)
    return error is None and changes is not None and _pages_deploy_matches(changes)


def _is_pages_deploy_path(path: str) -> bool:
    return (
        path in _PAGES_DEPLOY_WORKFLOWS
        or path in _PAGES_DEPLOY_FILES
        or path.startswith(_PAGES_DEPLOY_DIRECTORIES)
        or (path.startswith(_PAGES_DEPLOY_LICENSE_PREFIX) and "/" not in path)
    )


def _pages_deploy_matches(changes: Sequence[Change]) -> bool:
    if len(changes) > _PAGES_DEPLOY_PATH_LIMIT:
        return False
    matching: set[str] = set()
    other: set[str] = set()
    for change in changes:
        if change.status not in {"A", "D", "M", "T"}:
            return False
        (path,) = change.paths
        if path in _PAGES_DEPLOY_WORKFLOWS:
            return False
        if _is_pages_deploy_path(path):
            matching.add(change.status)
        else:
            other.add(change.status)
    return (
        bool(matching & {"M", "T"})
        or ("A" in matching and "D" not in other)
        or ("D" in matching and "A" not in other)
    )


def plan_all(*, base: str, head: str, reason: str) -> dict[str, Any]:
    """Select every owner and lane for an explicit full lifecycle."""

    if not reason.strip():
        raise ValueError("full-plan reason must not be empty")
    return _plan_document(
        base=base,
        head=head,
        changes=[],
        owners={name: True for name in OWNER_NAMES},
        reasons={name: [reason] for name in OWNER_NAMES},
        svg_parity=True,
        lanes={name: True for name in LANE_NAMES},
        fuzz_targets=list(FUZZ_TARGET_GROUPS),
        merge_group=False,
        fallback=False,
        fallback_reason=None,
        empty=False,
    )


def plan_selected(
    *,
    base: str,
    head: str,
    selected: Iterable[str],
    reason: str,
    svg_parity: bool = False,
) -> dict[str, Any]:
    """Select explicit owners for a non-PR lifecycle such as a host safety-net run."""

    selected_owners = frozenset(selected)
    unknown = selected_owners - _ALL_OWNERS
    if unknown:
        raise ValueError(f"unknown explicit CI owners: {sorted(unknown)}")
    if not selected_owners:
        raise ValueError("explicit CI owner selection must not be empty")
    if not reason.strip():
        raise ValueError("explicit CI owner reason must not be empty")
    if svg_parity and "core" not in selected_owners:
        raise ValueError("SVG parity selection requires the core owner")
    core_selected = "core" in selected_owners
    lanes = {
        **{lane: owner in selected_owners for lane, owner in _TIERED_LANE_OWNERS.items()},
        "feature_matrix": core_selected,
        "github_action": "cli" in selected_owners,
        "host_matrix": core_selected,
        "parser_diff": svg_parity,
        "shoal_stress": core_selected,
        "theme_contracts": core_selected,
    }
    return _plan_document(
        base=base,
        head=head,
        changes=[],
        owners={name: name in selected_owners for name in OWNER_NAMES},
        reasons={name: [reason] if name in selected_owners else [] for name in OWNER_NAMES},
        svg_parity=svg_parity,
        lanes=lanes,
        fuzz_targets=list(FUZZ_TARGET_GROUPS) if "fuzz" in selected_owners else [],
        merge_group=False,
        fallback=False,
        fallback_reason=None,
        empty=False,
    )


def _validate_owner_selection(owners: Mapping[str, Any]) -> dict[str, bool]:
    if not isinstance(owners, Mapping) or set(owners) != _ALL_OWNERS:
        raise GateError("owner selection has an incomplete owner map")
    for owner in OWNER_NAMES:
        if not isinstance(owners[owner], bool):
            raise GateError(f"owner selection {owner} is not boolean")
    return dict(owners)


def evaluate_gate(owners: Mapping[str, Any], jobs: Mapping[str, Any]) -> dict[str, Any]:
    """Fail closed unless every selected owner has a successful required job."""

    normalized_owners = _validate_owner_selection(owners)
    if not isinstance(jobs, Mapping):
        raise GateError("job results must be a JSON object")

    owner_jobs: dict[str, list[tuple[str, bool, str]]] = {name: [] for name in OWNER_NAMES}
    failures: list[str] = []
    skipped: list[str] = []
    selected_jobs: list[str] = []
    allowed_results = {"", "abandoned", "cancelled", "failure", "skipped", "success"}

    for job_name, raw_entry in sorted(jobs.items()):
        if not isinstance(job_name, str) or not job_name:
            raise GateError("job result names must be non-empty strings")
        if not isinstance(raw_entry, Mapping):
            raise GateError(f"job {job_name!r} must be a JSON object")
        if set(raw_entry) != {"owner", "required", "result"}:
            raise GateError(f"job {job_name!r} has an invalid result shape")
        owner = raw_entry["owner"]
        required = raw_entry["required"]
        result = raw_entry["result"]
        if owner not in _ALL_OWNERS:
            raise GateError(f"job {job_name!r} names unknown owner {owner!r}")
        if not isinstance(required, bool):
            raise GateError(f"job {job_name!r} required flag must be boolean")
        if not isinstance(result, str) or result not in allowed_results:
            raise GateError(f"job {job_name!r} has invalid result {result!r}")
        owner_jobs[owner].append((job_name, required, result))

        if result in {"abandoned", "cancelled", "failure"}:
            failures.append(f"{job_name} ended with {result}")

    for owner, selected in normalized_owners.items():
        entries = owner_jobs[owner]
        if not selected:
            skipped.extend(
                job_name for job_name, _required, result in entries if result in {"", "skipped"}
            )
            continue

        required_entries = [entry for entry in entries if entry[1]]
        if not required_entries:
            failures.append(f"selected owner {owner} has no required same-run job")
            continue
        for job_name, _required, result in required_entries:
            selected_jobs.append(job_name)
            if result != "success":
                failures.append(
                    f"selected owner {owner} job {job_name} ended with {result or 'missing'}"
                )

    if failures:
        raise GateError("; ".join(dict.fromkeys(failures)))

    return {
        "schema_version": 1,
        "selected": sorted(selected_jobs),
        "skipped": sorted(skipped),
    }


def _decode_and_validate_path(raw: bytes) -> str:
    path = raw.decode("utf-8", "surrogateescape")
    if not path or "\0" in path or path.startswith("/") or path == ".":
        raise ValueError(f"unsafe repository path: {path!r}")
    if ".." in path.split("/"):
        raise ValueError(f"unsafe repository path: {path!r}")
    if posixpath.normpath(path) != path:
        raise ValueError(f"non-canonical repository path: {path!r}")
    return path


def _is_non_runtime_crate_markdown(path: str) -> bool:
    if not path.endswith(".md"):
        return False
    if path.startswith(("crates/merman/docs/rustdoc-src/", "crates/merman/docs/generated/")):
        return False
    if posixpath.basename(path) == "THIRD_PARTY_NOTICES.md":
        return False
    return path.startswith(("crates/", "vendor/"))


def _requires_svg_parity(path: str) -> bool:
    if _is_non_runtime_crate_markdown(path):
        return False
    if path in _SVG_PARITY_EXACT_PATHS:
        return True
    if path.startswith("crates/") and "/benches/" in path:
        return False
    if path.startswith(_SVG_PARITY_PREFIXES):
        return True
    for spec in _CRATE_SPECS:
        if spec.svg_parity and path.startswith(spec.prefix):
            return True
    return path.startswith("fixtures/") and not path.startswith(
        _SVG_PARITY_EXCLUDED_FIXTURE_PREFIXES
    )


def _requires_parser_diff(path: str) -> bool:
    if path in _PARSER_DIFF_EXACT_PATHS or path.startswith("tools/upstreams/"):
        return True
    for spec in _CRATE_SPECS:
        if "parser_diff" in spec.lanes and path.startswith(spec.prefix):
            return True
    return False


def _dependency_audit_owner(path: str) -> str | None:
    filename = posixpath.basename(path)
    # audit_plan discovers locks by basename. npm ci also checks package manifests,
    # and the Rust dependency policy resolves the graph from Cargo manifests.
    if filename in {"package-lock.json", "package.json"}:
        return "npm"
    if filename in {"Cargo.lock", "Cargo.toml"} or path in _RUST_LICENSE_REPORT_PATHS:
        return "security"
    return None


def _classify_path(path: str) -> _PathDecision:
    filename = posixpath.basename(path)

    # Tier 1: True orchestrator/shared-authority fallback triggers.
    if path in {
        ".github/workflows/ci.yml",
        "scripts/ci_plan.py",
        "Cargo.lock",
        "Cargo.toml",
        "rust-toolchain.toml",
    }:
        return _PathDecision(_ALL_OWNERS, f"shared CI or Rust authority changed: {path}", broad=True)
    if path.startswith(("capabilities/", "contracts/abi/")):
        return _PathDecision(_ALL_OWNERS, f"shared contract schema changed: {path}", broad=True)

    # Tier 2: Scoped GitHub metadata & single-owner workflow rules.
    if path in {".github/actionlint.yaml", ".github/dependabot.yml", ".github/zizmor.yml"}:
        return _PathDecision(frozenset({"hygiene", "workflow"}), f"workflow lint config changed: {path}")
    if path.startswith(".github/workflows/"):
        if rule := _WORKFLOW_OWNER_RULES.get(path):
            owners, lanes, fuzz_groups = rule
            return _PathDecision(
                owners,
                f"surface workflow changed: {path}",
                lanes=lanes,
                fuzz_groups=fuzz_groups,
            )
        if path.endswith(".yml"):
            return _PathDecision(frozenset({"hygiene", "workflow"}), f"auxiliary workflow changed: {path}")
        return _PathDecision(_ALL_OWNERS, f"unclassified workflow path changed: {path}", broad=True)

    # Tier 3: Explicit non-runtime hygiene-only bucket.
    if (
        path in _HYGIENE_ONLY_EXACT_PATHS
        or path.startswith(_HYGIENE_ONLY_PREFIXES)
        or filename in {".gitignore", ".dockerignore", "README.md", "CHANGELOG.md"}
        or _is_non_runtime_crate_markdown(path)
    ):
        return _PathDecision(frozenset({"hygiene"}), f"non-runtime metadata or documentation changed: {path}")

    # Tier 4: Scoped single-surface top-level configs & legal policy.
    if path == "Package.swift":
        return _PathDecision(frozenset({"hygiene", "platform"}), f"Swift package manifest changed: {path}")
    if path == "dist-workspace.toml":
        return _PathDecision(frozenset({"cli", "hygiene"}), f"CLI distribution config changed: {path}")
    if path.startswith("THIRD_PARTY_LICENSES/") or path in {
        "LICENSE-APACHE",
        "LICENSE-MIT",
        "THIRD_PARTY_NOTICES.md",
        "about.toml",
        "deny.toml",
    }:
        return _PathDecision(
            frozenset({"hygiene", "security"}),
            f"legal or dependency policy changed: {path}",
        )

    # Tier 5: Tree-sitter Mermaid & distribution surfaces.
    if path in {
        "distribution/tree-sitter-mermaid/tree-sitter-mermaid.wasm",
        "distribution/tree-sitter-mermaid/queries/portable/highlights.scm",
    }:
        return _PathDecision(
            frozenset({"grammar", "hygiene", "web"}),
            f"Browser Tree-sitter asset changed: {path}",
        )
    if path.startswith("distribution/tree-sitter-mermaid/"):
        owners = {"grammar", "hygiene"}
        fuzz_groups: set[str] = set()
        if (
            path == "distribution/tree-sitter-mermaid/Cargo.toml"
            or path == "distribution/tree-sitter-mermaid/grammar.js"
            or path.startswith(
                (
                    "distribution/tree-sitter-mermaid/bindings/rust/",
                    _TREE_SITTER_FUZZ_CORPUS,
                    "distribution/tree-sitter-mermaid/grammar/",
                    "distribution/tree-sitter-mermaid/src/",
                )
            )
        ):
            owners.add("fuzz")
            fuzz_groups.add("tree-sitter")
        if filename in {"package.json", "package-lock.json"}:
            owners.update({"npm", "security"})
        elif (
            filename == "Cargo.toml"
            or path.endswith("/LICENSE")
            or "/THIRD_PARTY_LICENSES/" in path
            or path.startswith("distribution/tree-sitter-mermaid/metadata/provenance")
        ):
            owners.add("security")
        return _PathDecision(
            frozenset(owners),
            f"Tree-sitter Mermaid owner changed: {path}",
            fuzz_groups=frozenset(fuzz_groups),
        )
    if path.startswith("distribution/arch/"):
        return _PathDecision(frozenset({"arch", "hygiene"}), f"Arch package changed: {path}")
    if path.startswith("distribution/sdk/"):
        return _PathDecision(
            frozenset({"core", "hygiene", "platform", "security"}),
            f"headless SDK distribution changed: {path}",
            lanes=frozenset({"host_matrix"}),
        )
    if path.startswith("distribution/container/"):
        return _PathDecision(frozenset({"cli", "hygiene"}), f"CLI container changed: {path}")
    if path.startswith("distribution/github-action/"):
        return _PathDecision(
            frozenset({"cli", "hygiene"}),
            f"CLI GitHub Action changed: {path}",
            lanes=frozenset({"github_action"}),
        )
    if path.startswith("distribution/typst/merman/"):
        return _PathDecision(frozenset({"hygiene", "typst"}), f"Typst package changed: {path}")

    if path == "schemas/theme-v2.schema.json":
        return _PathDecision(
            _CORE_OWNERS | {"web"},
            f"native theme schema changed: {path}",
            lanes=frozenset({"theme_contracts"}),
        )

    # Tier 6: Workspace crates (`crates/*` and `vendor/*`).
    if path in _GENERATED_PYTHON_CONTRACTS:
        return _PathDecision(_CORE_OWNERS | {"python"}, f"Rust-generated Python contract changed: {path}")
    if path.startswith("crates/merman-uniffi/python/") and filename not in {"Cargo.toml", "Cargo.lock"}:
        return _PathDecision(frozenset({"hygiene", "python"}), f"Python UniFFI support changed: {path}")
    if path.startswith(("crates/", "vendor/")):
        if exact := _CRATE_EXACT_OWNER_RULES.get(path):
            owners, lanes = exact
            fuzz_groups = frozenset({"ffi", "parse", "render"}) if "fuzz" in owners else frozenset()
            return _PathDecision(
                owners,
                f"Rust crate authority changed: {path}",
                lanes=lanes,
                fuzz_groups=fuzz_groups,
            )
        for spec in _CRATE_SPECS:
            if path.startswith(spec.prefix):
                owners = set(spec.owners)
                lanes = set(spec.lanes)
                if "/benches/" in path:
                    owners.add("performance")
                if filename == "Cargo.toml" and "core" in owners:
                    lanes.add("feature_matrix")
                if _requires_scoped_host_matrix(path):
                    lanes.add("host_matrix")
                if path.startswith(_THEME_CONTRACT_PREFIXES):
                    lanes.add("theme_contracts")
                return _PathDecision(
                    frozenset(owners),
                    f"Rust crate owner changed: {path}",
                    svg_parity=spec.svg_parity and "/benches/" not in path,
                    lanes=frozenset(lanes),
                    fuzz_groups=spec.fuzz_groups,
                )
        return _PathDecision(_ALL_OWNERS, f"unclassified Rust crate changed: {path}", broad=True)

    # Tier 7: Fixtures, upstream tooling, and scripts.
    if path.startswith("fixtures/bindings/"):
        return _PathDecision(
            frozenset({"core", "hygiene", "node", "npm", "platform", "python", "web"}),
            f"binding fixture owner changed: {path}",
        )
    if path.startswith("fixtures/_verification/shoal-stress/"):
        return _PathDecision(
            _CORE_OWNERS,
            f"Shoal stress fixture changed: {path}",
            lanes=frozenset({"shoal_stress"}),
        )
    if path.startswith("fixtures/"):
        return _PathDecision(_CORE_OWNERS, f"renderer fixture owner changed: {path}")
    if path.startswith("tools/upstreams/"):
        return _PathDecision(
            _ALL_OWNERS,
            f"upstream runtime authority changed: {path}",
            svg_parity=True,
            lanes=_ALL_LANES,
            fuzz_groups=_ALL_FUZZ_GROUPS,
        )
    if path.startswith("tools/mermaid-cli/"):
        return _PathDecision(
            frozenset({"core", "hygiene", "npm", "performance"}),
            f"Mermaid reference CLI tool changed: {path}",
            svg_parity=True,
            lanes=frozenset({"parser_diff"}),
        )
    if exact_script := _SCRIPT_EXACT_OWNER_RULES.get(path):
        owners, lanes, fuzz_groups = exact_script
        return _PathDecision(
            owners,
            f"owner script changed: {path}",
            lanes=lanes,
            fuzz_groups=fuzz_groups,
        )
    if path.startswith("scripts/"):
        if path.endswith(_NONCANONICAL_SCRIPT_SUFFIXES):
            return _PathDecision(_ALL_OWNERS, f"noncanonical repository script changed: {path}", broad=True)
        for prefix, selected in _SCRIPT_PREFIX_OWNER_RULES:
            if path.startswith(prefix):
                return _PathDecision(selected, f"owner script changed: {path}")
        if path.startswith(_HYGIENE_SCRIPT_PREFIXES):
            return _PathDecision(frozenset({"hygiene"}), f"repository hygiene script changed: {path}")
        return _PathDecision(_ALL_OWNERS, f"unclassified repository script changed: {path}", broad=True)

    # Tier 8: Documentation, web/playground, bindings, fuzz, nix.
    if path == "docs/release/THIRD_PARTY_COMPONENTS.json":
        return _PathDecision(
            frozenset({"grammar", "hygiene", "security"}),
            f"Tree-sitter Mermaid legal authority changed: {path}",
        )
    if path.startswith("docs/"):
        owners = {"hygiene"}
        if path.startswith("docs/performance/"):
            owners.add("performance")
        elif path.startswith("docs/security/"):
            owners.add("security")
        elif path == "docs/release/NODE_SIZE_BUDGETS.json":
            owners.add("node")
        elif path == "docs/release/WASM_SIZE_BUDGETS.json":
            owners.add("typst")
        return _PathDecision(frozenset(owners), f"documentation owner changed: {path}")

    if path in {
        "platforms/web/src/svg-safety-policy.ts",
        "tools/vscode-extension/src/preview-svg-safety-policy.ts",
    }:
        return _PathDecision(
            frozenset({"hygiene", "npm", "vscode", "web"}),
            f"shared SVG safety policy changed: {path}",
        )
    if path == _PLAYGROUND_EXAMPLE_CATALOG_OUTPUT or path.startswith(
        _PLAYGROUND_EXAMPLE_CATALOG_INPUT_PREFIX
    ):
        return _PathDecision(
            _PLAYGROUND_EXAMPLE_CATALOG_OWNERS,
            f"Playground example catalog authority changed: {path}",
        )
    if path in {
        "playground/src/generated/ascii-capabilities.ts",
        "playground/src/generated/mermaid-reference.ts",
    }:
        return _PathDecision(
            frozenset({"core", "hygiene", "npm", "web"}),
            f"generated Playground authority changed: {path}",
        )
    if path in _GENERATED_CONTRACT_EXACT_RULES:
        return _PathDecision(
            _GENERATED_CONTRACT_EXACT_RULES[path],
            f"generated binding contract changed: {path}",
        )
    for prefix, configured_owners in _GENERATED_CONTRACT_PREFIX_RULES:
        if path.startswith(prefix):
            return _PathDecision(configured_owners, f"generated binding contract changed: {path}")
    if path == "platforms/web/src/draw-list-binary.ts":
        return _PathDecision(
            frozenset({"hygiene", "node", "npm", "web"}),
            f"shared DrawList decoder changed: {path}",
        )
    if path.startswith(("platforms/web/", "playground/")):
        return _PathDecision(frozenset({"hygiene", "npm", "web"}), f"web owner changed: {path}")
    if path.startswith("platforms/node/"):
        return _PathDecision(
            frozenset({"core", "hygiene", "node", "npm", "security"}),
            f"Node owner changed: {path}",
        )
    if path.startswith("contracts/editor-language/"):
        return _PathDecision(
            frozenset({"hygiene", "npm", "vscode", "web"}),
            f"shared editor language authority changed: {path}",
        )
    if path.startswith("tools/vscode-extension/"):
        return _PathDecision(frozenset({"hygiene", "npm", "vscode"}), f"VS Code owner changed: {path}")
    if path.startswith("tools/audit/"):
        return _PathDecision(
            _CORE_OWNERS,
            f"Shoal SVG audit tool changed: {path}",
            lanes=frozenset({"shoal_stress"}),
        )
    if path.startswith("tools/bench/"):
        return _PathDecision(
            frozenset({"core", "hygiene", "performance"}),
            f"performance owner changed: {path}",
        )
    if path.startswith("platforms/python/"):
        owners = {"hygiene", "python"}
        if filename in {"Cargo.lock", "Cargo.toml"} or "/legal/" in path:
            owners.add("security")
        return _PathDecision(frozenset(owners), f"Python owner changed: {path}")
    if path.startswith("platforms/wasi/"):
        return _PathDecision(
            frozenset({"core", "hygiene", "platform", "security"}),
            f"WASI SDK owner changed: {path}",
        )
    if path.startswith(("platforms/android/", "platforms/apple/", "platforms/flutter/", "platforms/ios/")):
        return _PathDecision(frozenset({"hygiene", "platform"}), f"native platform owner changed: {path}")
    if path.startswith("fuzz/"):
        return _PathDecision(
            frozenset({"core", "fuzz", "hygiene", "security"}),
            f"fuzz owner changed: {path}",
            fuzz_groups=_ALL_FUZZ_GROUPS,
        )
    if path.startswith(("nix/", "distribution/cli/")) or path in {
        "default.nix",
        "flake.lock",
        "flake.nix",
    }:
        return _PathDecision(frozenset({"cli", "hygiene"}), f"CLI package owner changed: {path}")

    return _PathDecision(_ALL_OWNERS, f"unclassified path changed: {path}", broad=True)


def _fallback_plan(
    base: str,
    head: str,
    reason: str,
    *,
    merge_group: bool = False,
) -> dict[str, Any]:
    return _plan_document(
        base=base,
        head=head,
        changes=[],
        owners={name: True for name in OWNER_NAMES},
        reasons={name: [reason] for name in OWNER_NAMES},
        svg_parity=True,
        lanes={name: True for name in LANE_NAMES},
        fuzz_targets=list(FUZZ_TARGET_GROUPS),
        merge_group=merge_group,
        fallback=True,
        fallback_reason=reason,
        empty=False,
    )


def _plan_document(
    *,
    base: str,
    head: str,
    changes: list[dict[str, Any]],
    owners: dict[str, bool],
    reasons: dict[str, list[str]],
    svg_parity: bool,
    lanes: dict[str, bool],
    fuzz_targets: list[str],
    merge_group: bool,
    fallback: bool,
    fallback_reason: str | None,
    empty: bool,
) -> dict[str, Any]:
    return {
        "schema_version": PLAN_SCHEMA_VERSION,
        "base": base,
        "head": head,
        "empty": empty,
        "fallback": fallback,
        "fallback_reason": fallback_reason,
        "merge_group": merge_group,
        "changes": changes,
        "owners": owners,
        "reasons": {name: sorted(set(reasons[name])) for name in OWNER_NAMES},
        "svg_parity": svg_parity,
        "lanes": {name: lanes[name] for name in LANE_NAMES},
        "fuzz_targets": sorted(set(fuzz_targets)),
    }


def _validate_plan(plan: Mapping[str, Any]) -> dict[str, Any]:
    if not isinstance(plan, Mapping):
        raise GateError("planner output must be a JSON object")
    required_keys = {
        "base",
        "changes",
        "empty",
        "fallback",
        "fallback_reason",
        "fuzz_targets",
        "head",
        "lanes",
        "merge_group",
        "owners",
        "reasons",
        "schema_version",
        "svg_parity",
    }
    if (
        set(plan) != required_keys
        or type(plan.get("schema_version")) is not int
        or plan["schema_version"] != PLAN_SCHEMA_VERSION
    ):
        raise GateError("planner output has an invalid schema")
    for field in ("base", "head"):
        revision = plan[field]
        if not isinstance(revision, str) or re.fullmatch(r"[0-9a-f]{40}", revision) is None:
            raise GateError(f"planner {field} must be a full Git object ID")

    changes = plan["changes"]
    if not isinstance(changes, list):
        raise GateError("planner changes must be a JSON array")
    for change in changes:
        if not isinstance(change, Mapping) or set(change) != {"paths", "status"}:
            raise GateError("planner change has an invalid shape")
        status = change["status"]
        paths = change["paths"]
        if not isinstance(status, str) or not status:
            raise GateError("planner change status must be a non-empty string")
        kind = status[:1]
        expected_path_count = _STATUS_PATH_COUNTS.get(kind)
        if (
            expected_path_count is None
            or (
                kind in {"C", "R"}
                and (
                    not status[1:].isascii()
                    or not status[1:].isdigit()
                    or int(status[1:]) > 100
                )
            )
            or (kind not in {"C", "R"} and status != kind)
        ):
            raise GateError(f"planner change status is invalid: {status!r}")
        if not isinstance(paths, list) or len(paths) != expected_path_count:
            raise GateError("planner change paths must be a non-empty array")
        try:
            for path in paths:
                if not isinstance(path, str):
                    raise ValueError("path is not a string")
                _decode_and_validate_path(path.encode("utf-8", "surrogateescape"))
        except (UnicodeEncodeError, ValueError) as exc:
            raise GateError(f"planner change path is invalid: {exc}") from exc

    owners = plan.get("owners")
    reasons = plan.get("reasons")
    if not isinstance(owners, Mapping) or set(owners) != _ALL_OWNERS:
        raise GateError("planner output has an incomplete owner map")
    if not isinstance(reasons, Mapping) or set(reasons) != _ALL_OWNERS:
        raise GateError("planner output has an incomplete reason map")
    for owner in OWNER_NAMES:
        if not isinstance(owners[owner], bool):
            raise GateError(f"planner owner {owner} is not boolean")
        if not isinstance(reasons[owner], list) or not all(
            isinstance(reason, str) and reason.strip() for reason in reasons[owner]
        ):
            raise GateError(f"planner owner {owner} has invalid reasons")
        if owners[owner] and not reasons[owner]:
            raise GateError(f"selected planner owner {owner} has no reason")

    svg_parity = plan["svg_parity"]
    if not isinstance(svg_parity, bool):
        raise GateError("planner SVG parity selector must be boolean")
    if svg_parity and not owners["core"]:
        raise GateError("selected SVG parity requires the core owner")

    lanes = plan["lanes"]
    if not isinstance(lanes, Mapping) or set(lanes) != _ALL_LANES:
        raise GateError("planner output has an incomplete lane map")
    for lane in LANE_NAMES:
        if not isinstance(lanes[lane], bool):
            raise GateError(f"planner lane {lane} is not boolean")
    if lanes["parser_diff"] and not svg_parity:
        raise GateError("selected parser_diff lane requires svg_parity")
    for lane in _CORE_LANES:
        if lanes[lane] and not owners["core"]:
            raise GateError(f"selected {lane} lane requires the core owner")
    if lanes["github_action"] and not owners["cli"]:
        raise GateError("selected github_action lane requires the cli owner")
    for lane, owner in _TIERED_LANE_OWNERS.items():
        if lanes[lane] and not owners[owner]:
            raise GateError(f"selected {lane} lane requires the {owner} owner")

    fuzz_targets = plan["fuzz_targets"]
    if not isinstance(fuzz_targets, list) or not all(
        isinstance(group, str) and group in _ALL_FUZZ_GROUPS for group in fuzz_targets
    ):
        raise GateError("planner fuzz_targets must list valid fuzz target groups")
    if fuzz_targets != sorted(set(fuzz_targets)):
        raise GateError("planner fuzz_targets must be sorted and unique")
    if owners["fuzz"] and not fuzz_targets:
        raise GateError("selected fuzz owner must include at least one fuzz target group")
    if not owners["fuzz"] and fuzz_targets:
        raise GateError("unselected fuzz owner cannot include fuzz target groups")

    if (
        not isinstance(plan["empty"], bool)
        or not isinstance(plan["fallback"], bool)
        or not isinstance(plan["merge_group"], bool)
    ):
        raise GateError("planner flags must be boolean")
    fallback_reason = plan["fallback_reason"]
    if plan["fallback"]:
        if not isinstance(fallback_reason, str) or not fallback_reason.strip():
            raise GateError("fallback planner output must include a reason")
        required_owners = _ALL_OWNERS if not changes else _LIVE_PUSH_OWNERS
        if not all(owners[owner] for owner in required_owners):
            raise GateError("fallback planner output must select every owner")
        required_lanes = (
            _ALL_LANES
            if not changes
            else (
                _CORE_LANES
                | {"parser_diff"}
                | (set(_TIERED_LANE_OWNERS) if plan["merge_group"] else set())
            )
        )
        if (
            not svg_parity
            or not all(lanes[lane] for lane in required_lanes)
            or fuzz_targets != list(FUZZ_TARGET_GROUPS)
        ):
            raise GateError("fallback planner output is missing required lanes or fuzz groups")
        if any(fallback_reason not in reasons[owner] for owner in OWNER_NAMES if owners[owner]):
            raise GateError("fallback planner reason must explain every selected owner")
    elif fallback_reason is not None:
        raise GateError("non-fallback planner output cannot include a fallback reason")
    if plan["empty"] and (any(owners.values()) or svg_parity or any(lanes.values()) or fuzz_targets):
        raise GateError("an empty plan cannot select owners, lanes, or fuzz targets")
    if plan["empty"] and changes:
        raise GateError("an empty plan cannot include changes")
    if plan["empty"] and plan["fallback"]:
        raise GateError("an empty plan cannot be a fallback")
    if not plan["empty"] and not any(owners.values()):
        raise GateError("a non-empty plan must select at least one owner")
    if changes:
        expected = plan_changes(
            [
                Change(status=change["status"], paths=tuple(change["paths"]))
                for change in changes
            ],
            base=plan["base"],
            head=plan["head"],
            merge_group=plan["merge_group"],
        )
        for field in (
            "changes",
            "empty",
            "fallback",
            "fallback_reason",
            "fuzz_targets",
            "lanes",
            "merge_group",
            "owners",
            "reasons",
            "svg_parity",
        ):
            if plan[field] != expected[field]:
                raise GateError(f"planner {field} does not match classified changes")
    return dict(plan)


def _compact_json(document: Any) -> str:
    return json.dumps(document, ensure_ascii=True, separators=(",", ":"), sort_keys=True)


def _format_fuzz_targets_output(fuzz_targets: Sequence[str]) -> str:
    if not fuzz_targets:
        return ""
    if set(fuzz_targets) == _ALL_FUZZ_GROUPS:
        return "all"
    return ",".join(fuzz_targets)


def _write_github_outputs(path: Path, plan: Mapping[str, Any]) -> None:
    lines = [f"owners={_compact_json(plan['owners'])}"]
    lines.extend(f"{owner}={str(plan['owners'][owner]).lower()}" for owner in OWNER_NAMES)
    lines.append(f"svg_parity={str(plan['svg_parity']).lower()}")
    lines.extend(f"{lane}={str(plan['lanes'][lane]).lower()}" for lane in LANE_NAMES)
    lines.append(f"fuzz_targets={_format_fuzz_targets_output(plan['fuzz_targets'])}")
    with path.open("a", encoding="utf-8", newline="\n") as output:
        output.write("\n".join(lines) + "\n")


def _parse_json_argument(value: str, *, label: str) -> Any:
    try:
        return json.loads(value)
    except json.JSONDecodeError as exc:
        raise GateError(f"{label} is not valid JSON: {exc}") from exc


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    plan_parser = subparsers.add_parser("plan", help="select CI owners and sub-lanes")
    plan_parser.add_argument("--base", required=True)
    plan_parser.add_argument("--head", required=True)
    plan_parser.add_argument("--repository", type=Path, default=Path.cwd())
    plan_parser.add_argument("--select-all", action="store_true")
    plan_parser.add_argument(
        "--push-event", type=Path, help="GitHub push event payload for --push-diff or --push-full"
    )
    plan_parser.add_argument(
        "--push-diff",
        action="store_true",
        help="select diff-scoped owners for main push with full core lanes and pages deduplication",
    )
    plan_parser.add_argument(
        "--push-full",
        action="store_true",
        help="select all live code owners and lanes for main push while gating external release-snapshot checks by diff",
    )
    plan_parser.add_argument(
        "--merge-group",
        action="store_true",
        help="enable full core host/feature/theme lanes whenever core is selected in a merge queue",
    )
    plan_parser.add_argument(
        "--select-svg-parity",
        action="store_true",
        help="select the full SVG DOM and browser parity lane for an explicit lifecycle",
    )
    plan_parser.add_argument(
        "--select-owner",
        action="append",
        choices=OWNER_NAMES,
        default=[],
        help="select one owner for a non-PR lifecycle; may be repeated",
    )
    plan_parser.add_argument("--reason", default="explicit full lifecycle")
    plan_parser.add_argument("--github-output", type=Path)

    gate_parser = subparsers.add_parser("gate", help="aggregate same-run owner results")
    gate_parser.add_argument("--owners-json", required=True)
    gate_parser.add_argument("--jobs-json", required=True)
    return parser


def main(argv: Iterable[str] | None = None) -> int:
    parser = _build_parser()
    args = parser.parse_args(list(argv) if argv is not None else None)
    if args.command == "plan":
        explicit_modes = sum(
            [bool(args.select_all), bool(args.push_diff), bool(args.push_full), bool(args.select_owner)]
        )
        if explicit_modes > 1:
            raise SystemExit(
                "--select-all, --push-diff, --push-full, and --select-owner are mutually exclusive"
            )
        if args.select_svg_parity and not (args.select_all or args.select_owner):
            raise SystemExit("--select-svg-parity requires --select-all or --select-owner")
        if args.merge_group and explicit_modes > 0:
            raise SystemExit("--merge-group applies only to diff-based planning")
        if args.push_event is not None and not (args.push_diff or args.push_full):
            raise SystemExit("--push-event requires --push-diff or --push-full")
        if args.select_all:
            plan = plan_all(base=args.base, head=args.head, reason=args.reason)
        elif args.push_diff:
            plan = plan_push_diff(
                args.repository, base=args.base, head=args.head, reason=args.reason,
                event_path=args.push_event,
            )
        elif args.push_full:
            plan = plan_push_full(
                args.repository, base=args.base, head=args.head, reason=args.reason,
                event_path=args.push_event,
            )
        elif args.select_owner:
            plan = plan_selected(
                base=args.base,
                head=args.head,
                selected=args.select_owner,
                reason=args.reason,
                svg_parity=args.select_svg_parity,
            )
        else:
            plan = plan_repository_diff(
                args.repository, args.base, args.head, merge_group=args.merge_group
            )
        try:
            plan = _validate_plan(plan)
        except GateError as exc:
            print(f"ci-plan failed closed: {exc}", file=sys.stderr)
            return 1
        encoded = _compact_json(plan)
        print(encoded)
        if args.github_output is not None:
            _write_github_outputs(args.github_output, plan)
        return 0

    try:
        owners = _parse_json_argument(args.owners_json, label="owner selection")
        jobs = _parse_json_argument(args.jobs_json, label="job results")
        summary = evaluate_gate(owners, jobs)
    except GateError as exc:
        print(f"pr-gate failed closed: {exc}", file=sys.stderr)
        return 1
    print(_compact_json(summary))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
