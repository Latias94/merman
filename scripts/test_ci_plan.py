#!/usr/bin/env python3
"""Tests for the pull-request CI planner and same-run gate."""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import textwrap
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from unittest.mock import patch

try:
    import scripts.ci_plan as ci_plan_module
    from scripts.ci_plan import (
        OWNER_NAMES,
        GateError,
        main,
        _validate_plan,
        _write_github_outputs,
        evaluate_gate,
        parse_name_status_z,
        plan_all,
        plan_changes,
        plan_repository_diff,
        plan_selected,
    )
except ModuleNotFoundError:
    import ci_plan as ci_plan_module
    from ci_plan import (
        OWNER_NAMES,
        GateError,
        main,
        _validate_plan,
        _write_github_outputs,
        evaluate_gate,
        parse_name_status_z,
        plan_all,
        plan_changes,
        plan_repository_diff,
        plan_selected,
    )


class NameStatusParserTests(unittest.TestCase):
    def test_parses_modified_deleted_and_renamed_paths_without_line_splitting(self) -> None:
        changes = parse_name_status_z(
            b"M\0docs/README.md\0D\0old.txt\0R100\0old name.txt\0new name.txt\0"
        )

        self.assertEqual(
            [(change.status, change.paths) for change in changes],
            [
                ("M", ("docs/README.md",)),
                ("D", ("old.txt",)),
                ("R100", ("old name.txt", "new name.txt")),
            ],
        )

    def test_rejects_malformed_or_unsafe_records(self) -> None:
        fixtures = (
            b"M\0missing-terminator",
            b"R100\0only-old\0",
            b"M\0../escape\0",
            b"Z\0file\0",
            b"M\0/absolute\0",
        )

        for fixture in fixtures:
            with self.subTest(fixture=fixture):
                with self.assertRaises(ValueError):
                    parse_name_status_z(fixture)


class PlannerTests(unittest.TestCase):
    def test_typst_size_budget_changes_select_only_their_publishing_owner(self) -> None:
        plan = plan_changes(
            parse_name_status_z(b"M\0docs/release/WASM_SIZE_BUDGETS.json\0"),
            base="a" * 40,
            head="b" * 40,
        )
        self.assertFalse(plan["fallback"])
        self.assertEqual(
            {name for name, enabled in plan["owners"].items() if enabled},
            {"hygiene", "typst"},
        )

    def test_binding_delivery_helpers_select_their_actual_surface_owners(self) -> None:
        fixtures = {
            "scripts/android_package.py": {"hygiene", "platform"},
            "scripts/test_android_package.py": {"hygiene", "platform"},
            "scripts/test_android_packaging_qualification.py": {"hygiene", "platform"},
            "scripts/test_build_python_uniffi_wheel.py": {"hygiene", "python"},
            "platforms/python/merman/tests/test_wheel_smoke.py": {"hygiene", "python"},
            "scripts/flutter_native_assets.py": {"hygiene", "platform"},
            "scripts/test_flutter_native_assets.py": {"hygiene", "platform"},
            "scripts/test_flutter_packaged_app.py": {"hygiene", "platform"},
            "platforms/flutter/hook/build.dart": {"hygiene", "platform"},
            "platforms/flutter/lib/src/native_assets.dart": {"hygiene", "platform"},
            "platforms/flutter/tool/native_assets_contract_test.dart": {"hygiene", "platform"},
            "platforms/flutter/tool/qualify_packaged_app.py": {"hygiene", "platform"},
            "platforms/node/scripts/install-root-package.py": {"hygiene", "node", "npm"},
            "scripts/test_release_workflow_security.py": {"hygiene", "workflow"},
            "platforms/web/scripts/installed-browser-consumer.mjs": {"hygiene", "npm", "web"},
            "platforms/web/scripts/installed-browser-consumer.test.mjs": {"hygiene", "npm", "web"},
            "platforms/web/tests/installed-consumer/exercise.mjs": {"hygiene", "npm", "web"},
        }
        for path, expected in fixtures.items():
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"A\0{path}\0".encode()),
                    base="a" * 40, head="b" * 40,
                )
                self.assertFalse(plan["fallback"])
                self.assertFalse(plan["svg_parity"])
                self.assertEqual(
                    {name for name, enabled in plan["owners"].items() if enabled},
                    expected,
                )

    def test_sdk_paths_select_existing_native_security_and_workflow_owners(self) -> None:
        fixtures = {
            "crates/merman-wasi/src/lib.rs": {"core", "fuzz", "hygiene", "platform", "security"},
            "distribution/sdk/README.md": {"core", "hygiene", "platform", "security"},
            "distribution/sdk/cmake/merman-config.cmake": {"core", "hygiene", "platform", "security"},
            "scripts/sdk_archive.py": {"core", "hygiene", "platform", "security"},
            "scripts/test_sdk_archive.py": {"core", "hygiene", "platform", "security"},
            "scripts/sdk_qualify.py": {"core", "hygiene", "platform", "security"},
            "scripts/test_sdk_qualify.py": {"core", "hygiene", "platform", "security"},
            "scripts/apple_package.py": {"hygiene", "platform"},
            "scripts/test_apple_package.py": {"hygiene", "platform"},
            "scripts/apple_qualify.py": {"hygiene", "platform"},
            "scripts/test_apple_qualify.py": {"hygiene", "platform"},
            "scripts/native_static_archive.py": {"hygiene", "platform", "security"},
            "scripts/test_native_static_archive.py": {"hygiene", "platform", "security"},
            "scripts/sdk_native_smoke.py": {"core", "hygiene", "platform", "security"},
            "scripts/test_sdk_native_smoke.py": {"core", "hygiene", "platform", "security"},
            "scripts/release_preflight_evidence.py": {"hygiene", "workflow"},
            "scripts/test_release_preflight_evidence.py": {"hygiene", "workflow"},
            "platforms/wasi/smoke.py": {"core", "hygiene", "platform", "security"},
            "platforms/wasi/README.md": {"core", "hygiene", "platform", "security"},
        }
        for path, expected in fixtures.items():
            with self.subTest(path=path):
                plan = plan_changes(parse_name_status_z(f"M\0{path}\0".encode()),
                                    base="a" * 40, head="b" * 40)
                self.assertFalse(plan["fallback"])
                self.assertEqual({name for name, enabled in plan["owners"].items() if enabled}, expected)

    def test_cli_distribution_changes_select_cli_without_unrelated_owners(self) -> None:
        for path in (
            "distribution/container/Dockerfile",
            "distribution/github-action/install.mjs",
            "distribution/github-action/README.md",
            "scripts/linux_binary_compatibility.py",
            "scripts/test_linux_binary_compatibility.py",
        ):
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                self.assertFalse(plan["fallback"])
                self.assertEqual(
                    {name for name, enabled in plan["owners"].items() if enabled},
                    {"cli", "hygiene"},
                )
                self.assertFalse(plan["svg_parity"])

    def test_arch_packaging_has_a_separate_owner_from_cli_builds(self) -> None:
        for path in ("distribution/arch/PKGBUILD", "distribution/arch/.SRCINFO", "distribution/arch/README.md"):
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40, head="b" * 40,
                )
                self.assertFalse(plan["fallback"])
                self.assertEqual(
                    {name for name, enabled in plan["owners"].items() if enabled},
                    {"arch", "hygiene"},
                )

    def test_valid_empty_diff_runs_only_the_aggregate(self) -> None:
        plan = plan_changes([], base="a" * 40, head="b" * 40)

        self.assertTrue(plan["empty"])
        self.assertFalse(plan["fallback"])
        self.assertEqual(plan["owners"], {name: False for name in OWNER_NAMES})
        self.assertFalse(plan["svg_parity"])

    def test_docs_only_change_selects_hygiene_without_expensive_owners(self) -> None:
        plan = plan_changes(
            parse_name_status_z(b"M\0docs/development/CI.md\0"),
            base="a" * 40,
            head="b" * 40,
        )

        self.assertTrue(plan["owners"]["hygiene"])
        self.assertFalse(plan["owners"]["core"])
        self.assertFalse(plan["owners"]["platform"])
        self.assertFalse(plan["owners"]["web"])
        self.assertFalse(plan["svg_parity"])

    def test_package_readmes_and_changelogs_select_their_surface_owners(self) -> None:
        expected = {
            "crates/merman-analysis/README.md": {"hygiene"},
            "distribution/typst/merman/README.md": {"hygiene", "typst"},
            "platforms/flutter/README.md": {"hygiene", "platform"},
            "platforms/node/CHANGELOG.md": {"hygiene", "node"},
            "platforms/python/merman/CHANGELOG.md": {"hygiene", "python"},
            "platforms/web/packages/full/README.md": {"hygiene", "web"},
            "distribution/tree-sitter-mermaid/README.md": {"grammar", "hygiene"},
            "tools/vscode-extension/CHANGELOG.md": {"hygiene", "vscode"},
        }
        for path, expected_owners in expected.items():
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )

                self.assertFalse(plan["fallback"])
                self.assertEqual(
                    {name for name, enabled in plan["owners"].items() if enabled},
                    expected_owners,
                )
                self.assertFalse(plan["svg_parity"])

    def test_renderer_change_selects_core_and_fuzz_without_unrelated_owners(self) -> None:
        plan = plan_changes(
            parse_name_status_z(b"M\0crates/merman-render/src/lib.rs\0"),
            base="a" * 40,
            head="b" * 40,
        )

        self.assertFalse(plan["fallback"])
        self.assertEqual(
            {name for name, enabled in plan["owners"].items() if enabled},
            {"core", "fuzz", "hygiene"},
        )
        self.assertTrue(plan["svg_parity"])

    def test_theme_schema_change_selects_compiler_and_playground_owners(self) -> None:
        plan = plan_changes(
            parse_name_status_z(b"M\0schemas/theme-v2.schema.json\0"),
            base="a" * 40,
            head="b" * 40,
        )

        self.assertFalse(plan["fallback"])
        self.assertEqual(
            {name for name, enabled in plan["owners"].items() if enabled},
            {"core", "hygiene", "web"},
        )
        self.assertFalse(plan["svg_parity"])

    def test_svg_parity_selector_uses_explicit_input_boundaries(self) -> None:
        fixtures = {
            "scripts/verify_v2_presets.py": False,
            "schemas/theme-v2.schema.json": False,
            "crates/merman-theme-contract/src/v2/compile.rs": True,
            "crates/dugong/src/lib.rs": True,
            "crates/merman/Cargo.toml": True,
            "crates/merman/src/operation.rs": True,
            "crates/merman/src/render.rs": True,
            "crates/merman/src/svg/mod.rs": True,
            "crates/merman-core/src/diagram/mod.rs": True,
            "crates/merman-core-graph/src/er/mod.rs": True,
            "crates/merman-core-flow/src/flowchart/lexer.rs": True,
            "crates/merman-core-preprocess/src/lib.rs": True,
            "crates/merman-core-sequence/src/sequence/parser.rs": True,
            "crates/merman-core-structured/src/railroad.rs": True,
            "crates/merman-model/src/families/gantt.rs": True,
            "crates/merman-markup/src/sanitize/fragment.rs": True,
            "crates/merman-render/src/lib.rs": True,
            "crates/merman-render-core/src/lib.rs": True,
            "crates/merman-render-structured/src/packet/mod.rs": True,
            "crates/merman-render-charts/src/pie/mod.rs": True,
            "crates/merman-render-flow/src/shapes.rs": True,
            "crates/merman-render-graph/src/er/markers.rs": True,
            "crates/merman-render-sequence/src/actor/glyph.rs": True,
            "crates/xtask/src/cmd/compare/xml.rs": True,
            "crates/xtask/src/cmd/flowchart_elk_corpus.rs": True,
            "crates/xtask/src/cmd/parser_differential.rs": True,
            "tools/mermaid-cli/parser-oracle.mjs": True,
            "tools/mermaid-cli/parser-oracle.test.mjs": True,
            "crates/xtask/src/svgdom.rs": True,
            "fixtures/_config/default.json": True,
            "fixtures/_verification/deterministic-root-contracts.json": True,
            "fixtures/flowchart/basic.mmd": True,
            "fixtures/_upstream/flowchart-elk-11.16.1/_manifest.json": True,
            "fixtures/upstream-svgs/flowchart/basic.svg": True,
            "playground/tests/.npmrc": True,
            "playground/tests/package-lock.json": True,
            "playground/tests/package.json": True,
            "playground/tests/root-viewport-oracle.ts": True,
            "playground/tests/root-viewport-residuals.ts": True,
            "tools/upstreams/MERMAID_REFERENCE_BUNDLE.json": True,
            "crates/merman/benches/pipeline/ascii.rs": False,
            "crates/merman/examples/render_terminal.rs": False,
            "crates/merman/src/ascii.rs": False,
            "crates/merman/tests/ascii_api.rs": False,
            "crates/merman-ascii/src/safe_text/wrapped.rs": False,
            "crates/merman-cli/src/main.rs": False,
            "crates/xtask/src/cmd/native_abi.rs": False,
            "docs/development/CI.md": False,
            "fixtures/_deferred/flowchart/candidate.mmd": False,
            "fixtures/_upstream/mermaid-11.16.0/source.mmd": False,
            "fixtures/bindings/errors.json": False,
        }

        for path, expected in fixtures.items():
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                self.assertEqual(plan["svg_parity"], expected)
                if expected:
                    self.assertTrue(plan["owners"]["core"])

    def test_crate_changes_use_explicit_owner_boundaries(self) -> None:
        fixtures = {
            "crates/merman-ascii/src/lib.rs": {"core", "hygiene"},
            "crates/merman-cli/src/main.rs": {"cli", "core", "hygiene"},
            "crates/merman-doc/src/markdown.rs": {"cli", "core", "hygiene"},
            "crates/merman-wasm/src/lib.rs": {"core", "hygiene", "npm", "web"},
            "crates/merman-uniffi/src/lib.rs": {
                "core",
                "hygiene",
                "platform",
                "python",
            },
            "crates/merman-core/src/lib.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-core-graph/src/er/mod.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-core-flow/src/flowchart/lexer.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-core-preprocess/src/lib.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-core-sequence/src/sequence/parser.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-core-structured/src/railroad.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-render-core/src/lib.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-render-structured/src/packet/mod.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-render-charts/src/pie/mod.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-render-flow/src/shapes.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-render-graph/src/er/markers.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-render-sequence/src/actor/glyph.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-model/src/lib.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-markup/src/lib.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-ffi/src/lib.rs": {"core", "fuzz", "hygiene", "platform"},
            "crates/merman-render/src/lib.rs": {"core", "fuzz", "hygiene"},
            "crates/merman/src/lib.rs": {"core", "fuzz", "hygiene"},
            "crates/merman/benches/pipeline/ascii.rs": {
                "core",
                "fuzz",
                "hygiene",
                "performance",
            },
            "crates/merman/Cargo.toml": {"core", "fuzz", "hygiene", "performance", "security"},
        }

        for path, expected in fixtures.items():
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                selected = {name for name, enabled in plan["owners"].items() if enabled}
                self.assertFalse(plan["fallback"])
                self.assertEqual(selected, expected)

    def test_artifact_profile_recipe_selects_every_real_consumer(self) -> None:
        plan = plan_changes(
            parse_name_status_z(
                b"M\0scripts/artifact_profile_recipe.py\0"
            ),
            base="a" * 40,
            head="b" * 40,
        )

        selected = {name for name, enabled in plan["owners"].items() if enabled}
        self.assertFalse(plan["fallback"])
        self.assertEqual(
            selected,
            {
                "cli",
                "core",
                "hygiene",
                "platform",
                "python",
                "security",
                "typst",
                "vscode",
            },
        )

    def test_xtask_changes_select_their_artifact_consumers(self) -> None:
        fixtures = {
            "crates/xtask/Cargo.toml": {"core", "hygiene", "security", "typst"},
            "crates/xtask/src/cmd/profile_budget.rs": {"core", "hygiene", "typst"},
            "crates/xtask/src/cmd/wasm_size_matrix.rs": {
                "core",
                "hygiene",
                "typst",
                "web",
            },
            "crates/xtask/src/cmd/wasm_module_surface.rs": {
                "core",
                "hygiene",
                "typst",
            },
            "crates/xtask/src/cmd/wasm_size_matrix.rs.backup": {"core", "hygiene"},
            "crates/xtask/src/cmd/wasm_module_surface.rs.next": {"core", "hygiene"},
            "crates/xtask/src/cmd/typst_package.rs": {
                "core",
                "hygiene",
                "typst",
            },
            "crates/xtask/src/cmd/editor_language_contract.rs": {
                "core",
                "hygiene",
                "npm",
                "vscode",
                "web",
            },
            "crates/xtask/src/cmd/playground_catalog.rs": {
                "core",
                "hygiene",
                "npm",
                "vscode",
                "web",
            },
            "crates/xtask/src/cmd/native_abi.rs": {
                "core",
                "hygiene",
                "platform",
            },
            "crates/xtask/src/cmd/fixtures.rs": {"core", "hygiene"},
        }

        for path, expected in fixtures.items():
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                selected = {name for name, enabled in plan["owners"].items() if enabled}
                self.assertFalse(plan["fallback"])
                self.assertEqual(selected, expected)

    def test_fixture_and_script_changes_use_narrow_explicit_owners(self) -> None:
        fixtures = {
            "fixtures/flowchart/basic.mmd": {"core", "hygiene"},
            "fixtures/bindings/errors.json": {
                "core",
                "hygiene",
                "node",
                "npm",
                "platform",
                "python",
                "web",
            },
            "scripts/build-python-uniffi-wheel.py": {"hygiene", "python"},
            "scripts/audit_plan.py": {"hygiene", "npm", "security"},
            "scripts/generate-rust-license-report.py": {"hygiene", "security"},
            "scripts/cargo_lock_identity.py": {"hygiene", "security", "web"},
            "scripts/strict_json.py": {"hygiene", "security", "web"},
            "scripts/verify_artifact_dependency_closures.py": {
                "hygiene",
                "security",
                "typst",
            },
            "scripts/verify_prerelease_compatibility.py": {"core", "hygiene"},
            "scripts/release_projection.py": {"hygiene"},
            "scripts/test_verify_prerelease_compatibility.py": {
                "core",
                "hygiene",
            },
        }

        for path, expected in fixtures.items():
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                selected = {name for name, enabled in plan["owners"].items() if enabled}
                self.assertFalse(plan["fallback"])
                self.assertEqual(selected, expected)

    def test_tracked_repository_scripts_select_their_surface_owners(self) -> None:
        fixtures = {
            "scripts/check_path_lengths.py": {"hygiene"},
            "scripts/test_check_path_lengths.py": {"hygiene"},
            "scripts/test_renderer_fork_consumer.py": {"hygiene"},
            "scripts/test_verify_release_recovery.py": {"hygiene"},
            "scripts/verify_release_changelog.py": {"hygiene"},
            "scripts/ascii_capability_contract.py": {"cli", "hygiene"},
            "scripts/test_verify_lsp_release_archive.py": {"cli", "hygiene"},
            "scripts/verify_cli_assets.py": {"cli", "hygiene"},
            "scripts/verify_cli_installation.py": {"cli", "hygiene"},
            "scripts/verify_cli_process_matrix.py": {"cli", "hygiene"},
            "scripts/verify_cli_release_archive.py": {"cli", "hygiene"},
            "scripts/verify_cli_system_resources.py": {"cli", "hygiene"},
            "scripts/verify_homebrew_install.py": {"cli", "hygiene"},
            "scripts/verify_lsp_release_archive.py": {"cli", "hygiene"},
            "scripts/reconcile_pub_package.py": {"hygiene", "platform"},
            "scripts/test_ci_workflow_android_emulator.py": {"hygiene", "platform"},
            "scripts/test_reconcile_pub_package.py": {"hygiene", "platform"},
            "scripts/verify-platform-bindings.py": {"hygiene", "platform"},
            "scripts/verify_flutter_pub_package.py": {"hygiene", "platform"},
            "scripts/reconcile_pypi_wheels.py": {"hygiene", "python"},
            "scripts/test_reconcile_pypi_wheels.py": {"hygiene", "python"},
            "scripts/generate-npm-license-report.mjs": {"hygiene", "vscode", "web"},
            "scripts/npm-command.mjs": {"hygiene", "node", "vscode", "web"},
            "scripts/npm-license-report.test.mjs": {"hygiene", "vscode", "web"},
            "scripts/test_npm_package_group.py": {"hygiene", "npm"},
            "scripts/test_pages_workflow.py": {"hygiene", "web"},
            "scripts/test_fuzz_config.py": {"fuzz", "hygiene"},
        }
        for path, expected in fixtures.items():
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                self.assertFalse(plan["fallback"])
                self.assertFalse(plan["svg_parity"])
                self.assertEqual(
                    {name for name, enabled in plan["owners"].items() if enabled},
                    expected,
                )

    def test_pinned_upstream_authorities_select_every_owner(self) -> None:
        for path in (
            "tools/upstreams/MERMAID_REFERENCE_BUNDLE.json",
            "tools/upstreams/REPOS.lock.json",
        ):
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )

                selected = {name for name, enabled in plan["owners"].items() if enabled}
                self.assertFalse(plan["fallback"])
                self.assertEqual(selected, set(OWNER_NAMES))
                self.assertTrue(plan["svg_parity"])

    def test_owner_local_changes_select_their_narrow_jobs(self) -> None:
        fixtures = {
            "distribution/tree-sitter-mermaid/queries/portable/highlights.scm": {
                "grammar",
                "hygiene",
                "web",
            },
            "platforms/web/src/index.ts": {"hygiene", "npm", "web"},
            "platforms/node/package-lock.json": {"core", "hygiene", "node", "npm", "security"},
            "tools/vscode-extension/src/extension.ts": {"hygiene", "npm", "vscode"},
            "contracts/editor-language/rename-policy-v1.json": {
                "hygiene",
                "npm",
                "vscode",
                "web",
            },
            "tools/bench/bench.py": {"core", "hygiene", "performance"},
            "tools/audit/shoal_aesthetic_audit.py": {"core", "hygiene"},
            "tools/audit/shoal_svg_geometry.py": {"core", "hygiene"},
            "tools/audit/run_shoal_stress_matrix.py": {"core", "hygiene"},
            "fixtures/_verification/shoal-stress/manifest.json": {"core", "hygiene"},
            "fixtures/_verification/shoal-stress/mmd/S44_fitwidth_420_arch.mmd": {"core", "hygiene"},
            "fixtures/_verification/shoal-stress/themes/studio_ortho.json": {"core", "hygiene"},
            "platforms/python/pyproject.toml": {"hygiene", "python"},
            "distribution/cli/registry-templates/scoop.template.json": {
                "cli",
                "hygiene",
            },
        }

        for path, selected in fixtures.items():
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                actual = {name for name, enabled in plan["owners"].items() if enabled}
                self.assertEqual(actual, selected)
                if path.startswith(("fixtures/_verification/shoal-stress/", "tools/audit/")):
                    self.assertFalse(plan["svg_parity"])

    def test_dependency_basenames_add_audit_owners_to_surface_owners(self) -> None:
        fixtures = {
            "tools/bench/node-reference/package-lock.json": {"core", "hygiene", "npm", "performance"},
            "tools/bench/node-reference/package.json": {"core", "hygiene", "npm", "performance"},
            "distribution/arch/helper/package-lock.json": {"arch", "hygiene", "npm"},
            "distribution/arch/helper/package.json": {"arch", "hygiene", "npm"},
            "distribution/arch/helper/Cargo.toml": {"arch", "hygiene", "security"},
            "distribution/tree-sitter-mermaid/future/Cargo.lock": {"grammar", "hygiene", "security"},
            "distribution/tree-sitter-mermaid/package.json": {"grammar", "hygiene", "npm", "security"},
            "distribution/tree-sitter-mermaid/fake-package.json": {"grammar", "hygiene"},
            "distribution/tree-sitter-mermaid/fake-Cargo.toml": {"grammar", "hygiene"},
            "platforms/python/fake-Cargo.lock": {"hygiene", "python"},
            "distribution/arch/helper/Cargo.lock.expected": {"arch", "hygiene"},
        }
        for path, expected in fixtures.items():
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()), base="a" * 40, head="b" * 40,
                )
                self.assertFalse(plan["fallback"])
                self.assertFalse(plan["svg_parity"])
                selected = {name for name, enabled in plan["owners"].items() if enabled}
                self.assertEqual(selected, expected)
                for owner in expected & {"npm", "security"}:
                    self.assertEqual(len(plan["reasons"][owner]), 1)

    def test_security_selects_rust_license_reports_checked_by_the_generator(self) -> None:
        report = "THIRD_PARTY_LICENSES/rust-cargo-dependencies.json"
        web_reports = "platforms/web/legal/rust-cargo-dependencies"
        profiles = json.loads(
            (Path(__file__).resolve().parents[1] / "capabilities/artifact-profiles-v2.json")
            .read_text(encoding="utf-8")
        )["profiles"]
        fixtures = {
            f"platforms/android/{report}": {"hygiene", "platform", "security"},
            f"platforms/apple/{report}": {"hygiene", "platform", "security"},
            f"platforms/flutter/{report}": {"hygiene", "platform", "security"},
            f"platforms/python/merman/{report}": {"hygiene", "python", "security"},
            f"platforms/web/{report}": {"hygiene", "npm", "web"},
            f"{web_reports}/web-unlisted.json": {"hygiene", "npm", "web"},
            f"{web_reports}/web-full.json.bak": {"hygiene", "npm", "web"},
        }
        for profile in profiles:
            if profile["semantic_target"] == "web":
                fixtures[f"{web_reports}/{profile['id']}.json"] = {"hygiene", "npm", "security", "web"}
        for path, expected in fixtures.items():
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()), base="a" * 40, head="b" * 40,
                )
                self.assertFalse(plan["fallback"])
                selected = {name for name, enabled in plan["owners"].items() if enabled}
                self.assertEqual(selected, expected)

    def test_typst_package_inputs_select_typst_and_hygiene(self) -> None:
        for relative in (
            "lib.typ",
            "typst.toml",
            "src/options.typ",
            "examples/document-context.typ",
            "tests/context/test.typ",
            "THIRD_PARTY_NOTICES.md",
        ):
            path = f"distribution/typst/merman/{relative}"
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                self.assertFalse(plan["fallback"])
                self.assertFalse(plan["svg_parity"])
                self.assertEqual(
                    {name for name, enabled in plan["owners"].items() if enabled},
                    {"hygiene", "typst"},
                )

    def test_tree_sitter_grammar_mechanics_use_the_focused_owner(self) -> None:
        for path in (
            "distribution/tree-sitter-mermaid/grammar.js",
            "distribution/tree-sitter-mermaid/grammar/families/flowchart.js",
            "distribution/tree-sitter-mermaid/src/parser.c",
            "distribution/tree-sitter-mermaid/src/scanner.c",
        ):
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                selected = {
                    name for name, enabled in plan["owners"].items() if enabled
                }
                self.assertEqual(selected, {"fuzz", "grammar", "hygiene"})

    def test_browser_tree_sitter_assets_select_the_web_owner(self) -> None:
        for path in (
            "distribution/tree-sitter-mermaid/tree-sitter-mermaid.wasm",
            "distribution/tree-sitter-mermaid/queries/portable/highlights.scm",
        ):
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                selected = {
                    name for name, enabled in plan["owners"].items() if enabled
                }
                self.assertEqual(selected, {"grammar", "hygiene", "web"})

    def test_tree_sitter_manifests_select_dependency_owners(self) -> None:
        fixtures = {
            "distribution/tree-sitter-mermaid/Cargo.toml": {
                "fuzz",
                "grammar",
                "hygiene",
                "security",
            },
            "distribution/tree-sitter-mermaid/package-lock.json": {
                "grammar",
                "hygiene",
                "npm",
                "security",
            },
            "distribution/tree-sitter-mermaid/THIRD_PARTY_LICENSES/mermaid/LICENSE": {
                "grammar",
                "hygiene",
                "security",
            },
        }
        for path, expected in fixtures.items():
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                selected = {
                    name for name, enabled in plan["owners"].items() if enabled
                }
                self.assertEqual(selected, expected)

    def test_tree_sitter_legal_authority_selects_its_consumers(self) -> None:
        plan = plan_changes(
            parse_name_status_z(
                b"M\0docs/release/THIRD_PARTY_COMPONENTS.json\0"
            ),
            base="a" * 40,
            head="b" * 40,
        )

        selected = {name for name, enabled in plan["owners"].items() if enabled}
        self.assertEqual(selected, {"grammar", "hygiene", "security"})

    def test_unknown_grammar_path_fails_broad(self) -> None:
        plan = plan_changes(
            parse_name_status_z(b"M\0distribution/unowned-language/grammar.js\0"),
            base="a" * 40,
            head="b" * 40,
        )

        self.assertTrue(plan["fallback"])
        self.assertEqual(plan["owners"], {name: True for name in OWNER_NAMES})
        self.assertTrue(plan["svg_parity"])

    def test_cross_owner_inputs_select_every_consumer(self) -> None:
        fixtures = {
            "platforms/web/src/svg-safety-policy.ts": {
                "hygiene",
                "npm",
                "vscode",
                "web",
            },
            "tools/vscode-extension/src/preview-svg-safety-policy.ts": {
                "hygiene",
                "npm",
                "vscode",
                "web",
            },
            "playground/src/generated/ascii-capabilities.ts": {
                "core",
                "hygiene",
                "npm",
                "web",
            },
            "playground/src/generated/mermaid-reference.ts": {
                "core",
                "hygiene",
                "npm",
                "web",
            },
            "playground/editor-artifact-receipt-v2.json": {
                "hygiene",
                "web",
            },
            "platforms/web/src/generated/resource-contract.ts": {
                "core",
                "hygiene",
                "npm",
                "web",
            },
            "platforms/node/src/generated/binding-contract.mjs": {
                "core",
                "hygiene",
                "node",
                "npm",
                "security",
            },
            "platforms/flutter/lib/src/generated/resource_options.dart": {
                "core",
                "hygiene",
                "platform",
            },
            "platforms/apple/Sources/Merman/Generated/MermanResourceContract.swift": {
                "core",
                "hygiene",
                "platform",
            },
            "platforms/android/src/main/kotlin/io/merman/MermanResourceOptions.kt": {
                "core",
                "hygiene",
                "platform",
            },
        }
        for path, expected in fixtures.items():
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                selected = {name for name, enabled in plan["owners"].items() if enabled}
                self.assertEqual(selected, expected)

    def test_playground_example_catalog_inputs_and_output_share_freshness_owner(self) -> None:
        expected = {"core", "hygiene", "npm", "web"}
        paths = (
            "playground/examples/manifest.json",
            "playground/examples/fixtures/flowchart/basic.mmd",
            "playground/src/generated/examples.ts",
        )

        for path in paths:
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                selected = {name for name, enabled in plan["owners"].items() if enabled}
                self.assertFalse(plan["fallback"])
                self.assertEqual(selected, expected)

    def test_workflow_classifier_and_unknown_paths_fail_broad(self) -> None:
        for path in (
            ".github/workflows/ci.yml",
            "capabilities/feature-surface-v1.json",
            "contracts/abi/merman-v4.json",
            "distribution/typst/unclassified.txt",
            "scripts/ci_plan.py",
            "scripts/test_ci_plan.py",
            "scripts/collect_release_facts.py",
            "scripts/renderer_fork_consumer.py",
            "scripts/verify-release-recovery.py",
            "scripts/test_renderer_fork_consumer_new.py",
            "scripts/test_verify_release_recovery_new.py",
            "scripts/new_unclassified_owner.py",
            "scripts/verify_cli_new_tool.py",
            "scripts/generate-npm-license-unclassified.mjs",
            "scripts/npm-license-report.test.mjs.backup",
            "scripts/audit_plan.py.backup",
            "scripts/build-python-uniffi-wheel.py.backup",
            "scripts/release_projection.py.generated",
            "scripts/strict_json.py.generated",
            "scripts/test_publish.py.tmp",
            "crates/new-unclassified-crate/src/lib.rs",
            "unowned/tool/package-lock.json",
            "unowned/new-surface.txt",
        ):
            with self.subTest(path=path):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                self.assertTrue(plan["fallback"])
                self.assertEqual(plan["owners"], {name: True for name in OWNER_NAMES})
                self.assertTrue(plan["svg_parity"])

    def test_rename_classifies_both_old_and_new_paths(self) -> None:
        plan = plan_changes(
            parse_name_status_z(
                b"R100\0docs/old.md\0platforms/web/src/new-location.ts\0"
            ),
            base="a" * 40,
            head="b" * 40,
        )

        self.assertTrue(plan["owners"]["hygiene"])
        self.assertTrue(plan["owners"]["web"])
        self.assertTrue(plan["owners"]["npm"])

    def test_dependency_renames_select_audit_owners_from_both_sides(self) -> None:
        plan = plan_changes(
            parse_name_status_z(
                b"R100\0tools/bench/node-reference/package-lock.json\0docs/npm-lock.json\0"
                b"R100\0docs/rust-deps.toml\0platforms/apple/helper/Cargo.toml\0"
            ),
            base="a" * 40,
            head="b" * 40,
        )
        self.assertFalse(plan["fallback"])
        self.assertEqual(
            {name for name, enabled in plan["owners"].items() if enabled},
            {"core", "hygiene", "npm", "performance", "platform", "security"},
        )

    def test_missing_base_and_diff_errors_select_every_owner(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            repo = Path(temp_dir)
            subprocess.run(["git", "init", "-q", repo], check=True)
            subprocess.run(["git", "-C", repo, "config", "user.name", "CI Test"], check=True)
            subprocess.run(
                ["git", "-C", repo, "config", "user.email", "ci@example.invalid"],
                check=True,
            )
            (repo / "README.md").write_text("initial\n", encoding="utf-8")
            subprocess.run(["git", "-C", repo, "add", "README.md"], check=True)
            subprocess.run(["git", "-C", repo, "commit", "-qm", "initial"], check=True)
            head = subprocess.run(
                ["git", "-C", repo, "rev-parse", "HEAD"],
                check=True,
                text=True,
                capture_output=True,
            ).stdout.strip()

            plan = plan_repository_diff(repo, "0" * 40, head)

        self.assertTrue(plan["fallback"])
        self.assertEqual(plan["owners"], {name: True for name in OWNER_NAMES})
        self.assertIn("git diff failed", plan["fallback_reason"])
        self.assertTrue(plan["svg_parity"])

    def test_repository_diff_reads_real_nul_delimited_rename_records(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            repo = Path(temp_dir)
            subprocess.run(["git", "init", "-q", repo], check=True)
            subprocess.run(["git", "-C", repo, "config", "user.name", "CI Test"], check=True)
            subprocess.run(
                ["git", "-C", repo, "config", "user.email", "ci@example.invalid"],
                check=True,
            )
            (repo / "docs").mkdir()
            (repo / "docs" / "old name.md").write_text("content\n", encoding="utf-8")
            subprocess.run(["git", "-C", repo, "add", "docs/old name.md"], check=True)
            subprocess.run(["git", "-C", repo, "commit", "-qm", "base"], check=True)
            base = subprocess.run(
                ["git", "-C", repo, "rev-parse", "HEAD"],
                check=True,
                text=True,
                capture_output=True,
            ).stdout.strip()

            (repo / "platforms" / "web" / "src").mkdir(parents=True)
            subprocess.run(
                [
                    "git",
                    "-C",
                    repo,
                    "mv",
                    "docs/old name.md",
                    "platforms/web/src/new name.ts",
                ],
                check=True,
            )
            subprocess.run(["git", "-C", repo, "commit", "-qm", "rename"], check=True)
            head = subprocess.run(
                ["git", "-C", repo, "rev-parse", "HEAD"],
                check=True,
                text=True,
                capture_output=True,
            ).stdout.strip()

            plan = plan_repository_diff(repo, base, head)

        self.assertFalse(plan["fallback"])
        self.assertEqual(plan["changes"][0]["status"], "R100")
        self.assertEqual(
            plan["changes"][0]["paths"],
            ["docs/old name.md", "platforms/web/src/new name.ts"],
        )
        self.assertTrue(plan["owners"]["web"])

    def test_plan_is_compact_json_serializable(self) -> None:
        plan = plan_changes(
            parse_name_status_z(b"M\0docs/README.md\0"),
            base="a" * 40,
            head="b" * 40,
        )
        encoded = json.dumps(plan, separators=(",", ":"), sort_keys=True)
        self.assertNotIn("\n", encoded)

    def test_full_lifecycle_selects_every_owner_and_svg_parity(self) -> None:
        plan = plan_all(
            base="a" * 40,
            head="b" * 40,
            reason="manual full owner verification",
        )

        self.assertEqual(plan["owners"], {name: True for name in OWNER_NAMES})
        self.assertTrue(plan["svg_parity"])

    def test_github_outputs_are_bounded_selectors(self) -> None:
        plan = plan_changes(
            parse_name_status_z(b"M\0crates/merman-render/src/lib.rs\0"),
            base="a" * 40,
            head="b" * 40,
        )
        with tempfile.TemporaryDirectory() as temp_dir:
            output_path = Path(temp_dir) / "github-output"
            _write_github_outputs(output_path, plan)
            output = output_path.read_text(encoding="utf-8")

        self.assertIn('\nowners={"arch":false,"cli":false,"core":true,', f"\n{output}")
        self.assertIn("\nsvg_parity=true\n", output)
        self.assertNotIn("\nplan=", f"\n{output}")

    def test_plan_cli_validates_and_publishes_bounded_selectors(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            output_path = Path(temp_dir) / "github-output"
            with patch.object(
                ci_plan_module,
                "_validate_plan",
                wraps=ci_plan_module._validate_plan,
            ) as validate_plan:
                with redirect_stdout(StringIO()), redirect_stderr(StringIO()):
                    exit_code = main(
                        [
                            "plan",
                            "--base",
                            "a" * 40,
                            "--head",
                            "b" * 40,
                            "--select-owner",
                            "core",
                            "--github-output",
                            str(output_path),
                        ]
                    )

            output = output_path.read_text(encoding="utf-8")
            entries = dict(line.split("=", 1) for line in output.splitlines())

        self.assertEqual(exit_code, 0)
        validate_plan.assert_called_once()
        owners = json.loads(entries["owners"])
        self.assertEqual(set(owners), set(OWNER_NAMES))
        self.assertTrue(owners["core"])
        self.assertEqual(entries["core"], "true")
        self.assertNotIn("plan", entries)

        summary = evaluate_gate(
            owners,
            {"build-test": {"owner": "core", "required": True, "result": "success"}},
        )
        self.assertEqual(summary["selected"], ["build-test"])

    def test_non_pr_host_safety_net_can_select_only_core(self) -> None:
        plan = plan_selected(
            base="a" * 40,
            head="b" * 40,
            selected=["core"],
            reason="scheduled full host safety net",
            svg_parity=True,
        )

        self.assertEqual(
            {name for name, selected in plan["owners"].items() if selected},
            {"core"},
        )
        self.assertTrue(plan["svg_parity"])
        summary = evaluate_gate(
            plan["owners"],
            {"build-test": {"owner": "core", "required": True, "result": "success"}},
        )
        self.assertEqual(summary["selected"], ["build-test"])

    def test_explicit_svg_parity_requires_core_owner(self) -> None:
        with self.assertRaises(ValueError):
            plan_selected(
                base="a" * 40,
                head="b" * 40,
                selected=["hygiene"],
                reason="invalid isolated selector",
                svg_parity=True,
            )


class PushPlannerTests(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.repository = Path(temporary.name)
        self.event_path = self.repository / ".git/push.json"
        self.git("init", "-q", "--initial-branch=main")
        self.git("config", "user.name", "CI Test")
        self.git("config", "user.email", "ci@example.invalid")
        self.git("config", "commit.gpgsign", "false")
        self.write("LICENSE-APACHE", "license\n")
        self.write("docs/old.md", "docs\n")
        self.write("playground/old.html", "playground\n")
        self.base = self.commit("base")

    def git(self, *arguments: str) -> str:
        return subprocess.run(
            ["git", "-C", self.repository, *arguments],
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()

    def write(self, path: str, content: str = "changed\n") -> None:
        target = self.repository / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")

    def commit(self, message: str) -> str:
        self.git("add", "--all")
        self.git("commit", "-qm", message)
        return self.git("rev-parse", "HEAD")

    def write_event(self, base: str, head: str, **overrides: object) -> None:
        event = {
            "ref": "refs/heads/main", "before": base, "after": head,
            "forced": False, "created": False, "deleted": False,
            **overrides,
        }
        self.event_path.write_text(json.dumps(event), encoding="utf-8")

    def plan_push(self, base: str, head: str) -> dict:
        return _validate_plan(ci_plan_module.plan_push(
            self.repository, base, head, event_path=self.event_path,
        ))

    def assert_web_selection(self, plan: dict, web: bool) -> None:
        self.assertEqual(plan["owners"], {name: name != "web" or web for name in OWNER_NAMES})
        self.assertTrue(plan["svg_parity"])

    def test_push_cli_uses_both_event_endpoints_and_deduplicates_only_web(self) -> None:
        self.write("playground/old.html")
        middle = self.commit("change Playground")
        self.write("docs/old.md")
        head = self.commit("change docs")
        self.write_event(self.base, head)
        github_output = self.repository / ".git/github-output"
        stdout = StringIO()
        with redirect_stdout(stdout):
            result = main([
                "plan", "--base", self.base, "--head", head, "--repository", str(self.repository),
                "--push-event", str(self.event_path), "--github-output", str(github_output),
            ])
        self.assertEqual(result, 0)
        plan = json.loads(stdout.getvalue())
        self.assertEqual((plan["base"], plan["head"]), (self.base, head))
        self.assert_web_selection(plan, False)
        outputs = dict(
            line.split("=", 1) for line in github_output.read_text(encoding="utf-8").splitlines()
        )
        self.assertEqual(outputs["web"], "false")
        self.assertEqual(json.loads(outputs["owners"]), plan["owners"])
        jobs = {
            f"{owner}-owner": {
                "owner": owner, "required": True, "result": "success" if selected else "skipped",
            }
            for owner, selected in plan["owners"].items()
        }
        self.assertEqual(evaluate_gate(plan["owners"], jobs)["skipped"], ["web-owner"])

        self.write_event(middle, head)
        self.assert_web_selection(self.plan_push(middle, head), True)
        self.write("scripts/npm-command.mjs")
        scripts_head = self.commit("change a Web CI input outside the deploy filter")
        self.write_event(head, scripts_head)
        self.assert_web_selection(self.plan_push(head, scripts_head), True)

    def test_push_counts_every_unfolded_changed_path_before_matching(self) -> None:
        self.write("playground/old.html")
        for index in range(299):
            self.write(f"docs/change-{index}.md")
        head = self.commit("change 300 paths")
        self.write_event(self.base, head)
        self.assert_web_selection(self.plan_push(self.base, head), False)

        self.write("playground/old.html", "playground\n")
        self.git("mv", "playground/old.html", "playground/new.html")
        head = self.commit("move Playground path within the filter")
        self.write_event(self.base, head)
        self.assert_web_selection(self.plan_push(self.base, head), True)

    def test_push_requires_a_match_regardless_of_rename_pairing(self) -> None:
        previous = self.base
        for old, new, independent_match, web in (
            ("playground/old.html", "docs/moved.html", False, True),
            ("docs/moved.html", "playground/moved.html", False, True),
            ("playground/moved.html", "playground/final.html", False, False),
            ("playground/final.html", "docs/final.html", True, False),
        ):
            with self.subTest(old=old, new=new):
                self.git("mv", old, new)
                if independent_match:
                    self.write("LICENSE-APACHE")
                head = self.commit(f"move {old}")
                self.write_event(previous, head)
                self.assert_web_selection(self.plan_push(previous, head), web)
                previous = head

    def test_push_requires_ordinary_main_event_with_explicit_false_flags(self) -> None:
        self.write("playground/old.html")
        head = self.commit("change Playground")
        for field, value in (
            ("ref", "refs/heads/master"), ("ref", "refs/tags/main"),
            ("forced", True), ("created", True), ("deleted", True),
            ("forced", "false"), ("created", None), ("deleted", 0),
            ("before", head), ("after", self.base),
        ):
            with self.subTest(field=field, value=value):
                self.write_event(self.base, head, **{field: value})
                self.assert_web_selection(self.plan_push(self.base, head), True)

        self.write_event(self.base, head)
        event = json.loads(self.event_path.read_text(encoding="utf-8"))
        del event["deleted"]
        for payload in (json.dumps(event), "{", "[]"):
            with self.subTest(payload=payload):
                self.event_path.write_text(payload, encoding="utf-8")
                self.assert_web_selection(self.plan_push(self.base, head), True)
        self.event_path.unlink()
        self.assert_web_selection(self.plan_push(self.base, head), True)

    def test_push_requires_nonzero_full_commit_ids_and_fast_forward(self) -> None:
        self.write("playground/old.html")
        head = self.commit("change Playground")
        self.git("-c", "tag.gpgSign=false", "tag", "-am", "base tag", "base-tag", self.base)
        tag = self.git("rev-parse", "base-tag")
        for base, after in (
            ("", head), (self.base[:8], head), (self.base, "HEAD"),
            ("0" * 40, head), (self.base, "0" * 40), ("9" * 40, head),
            (self.base, "9" * 40), (head, head), (head, self.base), (tag, head),
        ):
            with self.subTest(base=base, after=after):
                self.write_event(base, after)
                self.assert_web_selection(self.plan_push(base, after), True)

    def test_push_keeps_web_if_the_git_diff_cannot_be_parsed(self) -> None:
        self.write("playground/old.html")
        head = self.commit("change Playground")
        self.write_event(self.base, head)
        with patch.object(ci_plan_module, "parse_name_status_z", side_effect=ValueError("malformed diff")):
            self.assert_web_selection(self.plan_push(self.base, head), True)


class TreeSitterWindowsWorkflowTests(unittest.TestCase):
    def test_development_file_setup_is_bounded_and_separate_from_compilation(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        root = Path(__file__).resolve().parents[1]
        workflow = (root / ".github/workflows/tree-sitter-mermaid.yml").read_text(encoding="utf-8")
        windows = workflow_job(workflow, "generation-windows")
        setup = windows.split("- name: Prepare Windows Node.js development files\n", 1)[1].split(
            "\n      - ", 1
        )[0]
        build = windows.split("- name: Verify Windows native binding\n", 1)[1]
        for step in (setup, build):
            self.assertIn(
                "npm_package_config_node_gyp_devdir: ${{ runner.temp }}/tree-sitter-node-gyp",
                step,
            )
        self.assertIn("timeout-minutes: 10", setup)
        self.assertIn("shell: pwsh", setup)
        self.assertIn("working-directory: distribution/tree-sitter-mermaid", setup)
        self.assertIn("node node_modules/node-gyp/bin/node-gyp.js install --ensure", setup)
        self.assertIn("$PSNativeCommandUseErrorActionPreference = $false", setup)
        self.assertIn("$maxAttempts = 3", setup)
        self.assertIn("$attempt -le $maxAttempts", setup)
        self.assertIn("if ($exitCode -eq 0) { exit 0 }", setup)
        self.assertIn("if ($attempt -eq $maxAttempts) { exit $exitCode }", setup)
        self.assertIn("Start-Sleep -Seconds (5 * $attempt)", setup)
        self.assertNotIn("rebuild", setup)
        self.assertNotIn("build:node", setup)
        self.assertNotIn("continue-on-error", windows)
        self.assertLess(windows.index("Prepare Windows Node.js"), windows.index("Verify Windows native binding"))

    def test_native_build_remains_single_attempt_and_uses_configured_python(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        root = Path(__file__).resolve().parents[1]
        workflow = (root / ".github/workflows/tree-sitter-mermaid.yml").read_text(encoding="utf-8")
        windows = workflow_job(workflow, "generation-windows")
        python = windows.split("- name: Install Python\n", 1)[1].split("\n      - ", 1)[0]
        self.assertIn("id: python", python)
        self.assertIn('python-version: "3.15.2"', python)
        build = windows.split("- name: Verify Windows native binding\n", 1)[1]
        self.assertIn("NODE_GYP_FORCE_PYTHON: ${{ steps.python.outputs.python-path }}", build)
        command = "npm run build:node --prefix distribution/tree-sitter-mermaid"
        self.assertEqual(build.split("        run: ", 1)[1].strip(), command)
        self.assertEqual(windows.count(command), 1)
        for command in ("npm run check:generated", "npm run test:generation-script"):
            self.assertIn(command, windows)


class ParserSourceWorkflowTests(unittest.TestCase):
    def test_selected_parser_checkout_consumes_validated_lock_outputs(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        root = Path(__file__).resolve().parents[1]
        selected = json.loads(
            (root / "tools/upstreams/REPOS.lock.json").read_text(encoding="utf-8")
        )["repos"]["mermaid"]
        cases = [
            (selected["commit"], selected["path"], True),
            ("a" * 40, "repo-ref/mermaid", True),
            ("b" * 40, "repo-ref/selected/mermaid-99.0.1", True),
            ("invalid-commit", "repo-ref/mermaid", False),
        ]
        cases.extend(("a" * 40, path, False) for path in (
            None,
            "",
            "repo-ref",
            "repo-ref/",
            "other/mermaid",
            "/repo-ref/mermaid",
            "C:/repo-ref/mermaid",
            "repo-ref/../outside",
            "repo-ref/mermaid/../../outside",
            "repo-ref/mermaid/..",
            "repo-ref/./mermaid",
            "repo-ref//mermaid",
            "repo-ref/mermaid\npath=../outside",
            "repo-ref/mermaid\rpath=../outside",
            "repo-ref\\mermaid",
            "repo-ref/mermaid\\..\\outside",
        ))
        for filename, owner in (("ci.yml", "svg-parity"), ("fuzz.yml", "parser-differential")):
            job = workflow_job(
                (root / ".github/workflows" / filename).read_text(encoding="utf-8"), owner,
            )
            producer = job.split("        id: parser-source\n", 1)[1].split("\n      - ", 1)[0]
            self.assertIn("        shell: python\n", producer)
            command = textwrap.dedent(producer.split("        run: |\n", 1)[1])
            checkout_marker = "      - name: Checkout selected Mermaid parser source\n"
            checkout = job.split(checkout_marker, 1)[1].split("\n      - ", 1)[0]
            self.assertIn("        uses: actions/checkout@", checkout)
            self.assertIn("          repository: mermaid-js/mermaid\n", checkout)
            self.assertIn("          ref: ${{ steps.parser-source.outputs.commit }}\n", checkout)
            self.assertIn("          path: ${{ steps.parser-source.outputs.path }}\n", checkout)
            self.assertIn("          persist-credentials: false\n", checkout)
            self.assertLess(job.index("        id: parser-source\n"), job.index(checkout_marker))
            for commit, path, valid in cases:
                with self.subTest(workflow=filename, commit=commit, path=path), tempfile.TemporaryDirectory() as temporary:
                    temporary_root = Path(temporary)
                    lock = temporary_root / "tools/upstreams/REPOS.lock.json"
                    lock.parent.mkdir(parents=True)
                    lock.write_text(
                        json.dumps({"repos": {"mermaid": {"commit": commit, "path": path}}}),
                        encoding="utf-8",
                    )
                    output = temporary_root / "output"
                    result = subprocess.run(
                        [sys.executable, "-c", command], cwd=temporary_root,
                        env=dict(os.environ, GITHUB_OUTPUT=str(output)),
                        capture_output=True, text=True,
                    )
                    if valid:
                        self.assertEqual(result.returncode, 0, result.stderr)
                        self.assertEqual(
                            output.read_text(encoding="utf-8"), f"commit={commit}\npath={path}\n",
                        )
                    else:
                        self.assertNotEqual(result.returncode, 0)
                        self.assertFalse(output.exists())


class WorkflowFontDependenciesTests(unittest.TestCase):
    def test_offline_artifact_closure_owners_prefetch_locked_dependencies(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        root = Path(__file__).resolve().parents[1]
        cases = (
            ("ci.yml", "typst-package"),
            ("ci.yml", "typst-package-compat"),
            ("release-crates.yml", "typst-owner-preflight"),
            ("release-preflight.yml", "versions-and-packages"),
            ("security-audit.yml", "cargo-dependency-policy"),
        )
        # Metadata also loads packages outside its filtered platform's selected tree.
        fetch = "run: cargo fetch --locked\n"
        for filename, job_name in cases:
            with self.subTest(workflow=filename, job=job_name):
                workflow = (root / ".github/workflows" / filename).read_text(encoding="utf-8")
                job = workflow_job(workflow, job_name)
                self.assertIn(fetch, job)
                self.assertLess(
                    job.index(fetch), job.index("scripts/verify_artifact_dependency_closures.py")
                )

    def test_performance_paths_include_shared_model_markup_and_render_sources(self) -> None:
        workflow = (
            Path(__file__).resolve().parents[1] / ".github/workflows/performance.yml"
        ).read_text(encoding="utf-8")
        paths = workflow.split("    paths:\n", 1)[1].split("  schedule:", 1)[0]
        for root in (
            "merman-core-flow", "merman-core-graph", "merman-core-sequence", "merman-core-structured",
            "merman-model", "merman-markup",
            "merman-render-charts", "merman-render-core", "merman-render-flow",
            "merman-render-graph", "merman-render-sequence", "merman-render-structured",
        ):
            self.assertIn(f'      - "crates/{root}/**"', paths)

    def test_manual_full_owner_verification_is_explicit_and_opt_in(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        ci = (Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        dispatch = ci.split("  workflow_dispatch:\n", 1)[1].split("\npermissions:", 1)[0]
        self.assertIn("all_owners:", dispatch)
        self.assertIn("type: boolean", dispatch)
        self.assertIn("default: false", dispatch)
        planner = workflow_job(ci, "ci-plan")
        self.assertIn("ALL_OWNERS: ${{ inputs.all_owners || false }}", planner)
        manual = planner.split("schedule|workflow_dispatch)", 1)[1].split(";;", 1)[0]
        self.assertIn('if [[ "$EVENT_NAME" == workflow_dispatch && "$ALL_OWNERS" == true ]]; then', manual)
        self.assertIn('--select-all --reason "manual full owner verification"', manual)
        self.assertIn('else\n                extra=(--select-owner core --select-svg-parity', manual)
        hygiene = workflow_job(ci, "hygiene")
        source_check = hygiene.split("- name: Check whitespace (manual or scheduled source)", 1)[1].split("\n      - ", 1)[0]
        self.assertIn("github.event_name == 'workflow_dispatch' || github.event_name == 'schedule'", source_check)
        self.assertIn("git show --check --format= --no-renames HEAD", source_check)
        diff_check = hygiene.split("- name: Check whitespace (pull request or merge queue)", 1)[1].split("\n      - ", 1)[0]
        self.assertIn("github.event_name == 'pull_request' || github.event_name == 'merge_group'", diff_check)

    def test_arch_uses_the_installation_contract_shipped_with_its_stable_source(self) -> None:
        root = Path(__file__).resolve().parents[1]
        arch = (root / ".github/workflows/arch-package.yml").read_text(encoding="utf-8")
        self.assertIn("python src/merman-0.9.0/scripts/verify_cli_installation.py", arch)
        self.assertIn("--contract-root src/merman-0.9.0", arch)
        self.assertNotIn("python /workspace/scripts/verify_cli_installation.py", arch)
        remove_exclusions = 'sed -i "/^[[:space:]]*NoExtract[[:space:]]*=/d" /etc/pacman.conf'
        self.assertIn(remove_exclusions, arch)
        self.assertLess(arch.index(remove_exclusions), arch.index("pacman -U"))
        self.assertLess(arch.index("pacman -U"), arch.index("pacman -Ql merman-cli"))

    def test_node_builds_and_svg_parity_have_independent_ci_owners(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        workflow = (Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        core = workflow_job(workflow, "build-test")
        node = workflow_job(workflow, "node-contracts")
        svg = workflow_job(workflow, "svg-parity")
        gate = workflow_job(workflow, "pr-gate")
        self.assertNotIn("build-candidate.mjs", core)
        self.assertNotIn("compare-all-svgs", core)
        self.assertNotIn("oracle:root-viewport", core)
        self.assertIn("--candidate node-wasm", node)
        self.assertIn("--candidate napi", node)
        self.assertNotIn("github.event_name != 'push'", node)
        self.assertIn("--dom-modes structure,parity,parity-root", svg)
        self.assertIn("oracle:root-viewport", svg)
        self.assertIn('PUPPETEER_SKIP_DOWNLOAD: "true"', svg)
        self.assertLess(svg.index("verify-mermaid-reference"), svg.index("working-directory: tools/mermaid-cli"))
        self.assertLess(svg.index("working-directory: tools/mermaid-cli"), svg.index("compare-all-svgs"))
        self.assertIn("needs: ci-plan", svg)
        self.assertIn('"svg-parity":{"owner":"core"', gate)
        self.assertIn("needs.ci-plan.outputs.svg_parity == 'true'", gate)

    def test_feature_and_theme_lanes_remain_required_core_results(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        ci = (Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        core = workflow_job(ci, "build-test")
        feature = workflow_job(ci, "feature-contracts")
        theme = workflow_job(ci, "theme-contracts")
        gate = workflow_job(ci, "pr-gate")
        for name, job in (("feature-contracts", feature), ("theme-contracts", theme)):
            with self.subTest(job=name):
                self.assertIn("needs: ci-plan", job)
                self.assertIn("if: ${{ needs.ci-plan.outputs.core == 'true' }}", job)
                self.assertNotIn("needs: build-test", job)
                self.assertNotIn("continue-on-error", job)
                self.assertIn(f"      - {name}\n", gate)
                self.assertIn(
                    f'"{name}":{{"owner":"core","required":true,"result":"${{{{ needs.{name}.result }}}}"}}',
                    gate,
                )

        # Generated checks retain their materialized DOMPurify/Node bootstrap.
        self.assertIn("verify-generated", core)
        self.assertNotIn("verify-feature-matrix", core)
        self.assertIn("verify-feature-matrix", feature)
        self.assertIn("aarch64-linux-android wasm32-unknown-unknown", feature)
        self.assertIn("--test rustdoc_cli", core)
        self.assertIn("Test Rustdoc family subsets", feature)
        self.assertIn("Test representative ASCII public contracts", feature)
        self.assertIn(
            "--features diagram-flowchart,layout-dagre,png,platform-system-font-default --test native_fonts_contract",
            core,
        )
        self.assertIn(
            "--test platform_font_context ${{ runner.os == 'macOS' && '--lib --test fallback_shaping' || "
            "runner.os == 'Windows' && '--lib' || '' }} --run-ignored only",
            core,
        )
        fontconfig = core.split("- name: Test automatic Fontconfig fallback on Linux\n", 1)[1].split("\n      - ", 1)[0]
        self.assertIn("if: runner.os == 'Linux'", fontconfig)
        self.assertIn("diagram-flowchart,layout-dagre,png,platform-system-font-query --test native_fonts_contract", fontconfig)
        self.assertIn("test(=fontconfig_availability_controls_automatic_fallback)", fontconfig)
        self.assertIn("--test linux_fontconfig", fontconfig)
        self.assertIn("binary(linux_fontconfig)", fontconfig)
        self.assertIn("verify_v2_presets.py --check-colors", theme)
        self.assertIn("-p merman-theme-contract --test theme_v2", theme)
        self.assertIn("Test native theme consumers", theme)
        for job in (core, feature, theme):
            self.assertNotIn("      RUSTFLAGS:", job)
            self.assertNotIn("      CARGO_ENCODED_RUSTFLAGS:", job)

        owners = {name: name == "core" for name in OWNER_NAMES}
        jobs = {
            name: {"owner": "core", "required": True, "result": "success"}
            for name in ("build-test", "feature-contracts", "theme-contracts")
        }
        self.assertEqual(evaluate_gate(owners, jobs)["selected"], sorted(jobs))
        for name in ("feature-contracts", "theme-contracts"):
            for result in ("failure", "cancelled", "skipped", ""):
                with self.subTest(job=name, result=result):
                    jobs[name]["result"] = result
                    with self.assertRaises(GateError):
                        evaluate_gate(owners, jobs)
                    jobs[name]["result"] = "success"
        owners["core"] = False
        for job in jobs.values():
            job["result"] = "skipped"
        summary = evaluate_gate(owners, jobs)
        self.assertEqual(summary["selected"], [])
        self.assertEqual(summary["skipped"], sorted(jobs))

    def test_required_feature_job_builds_and_audits_the_complete_shoal_corpus(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        ci = (Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        job = workflow_job(ci, "feature-contracts")
        self.assertIn("runs-on: ubuntu-26.04", job)
        steps = dict(step.split("\n", 1) for step in job.split("\n      - name: ")[1:])
        build = steps["Build CLI for the Shoal stress corpus"]
        self.assertEqual(build.split("run: >-\n", 1)[1].split(), [
            "cargo", "build", "--locked", "-p", "merman-cli", "--bin", "merman-cli",
            "--no-default-features", "--features", "all-diagrams,layout-shoal,native-fonts",
        ])
        self.assertNotIn("\n        if:", build)
        audit = steps["Audit the Shoal stress corpus"]
        self.assertIn("id: shoal-stress", audit)
        self.assertEqual(audit.split("run: >-\n", 1)[1].split(), [
            "python3", "-B", "tools/audit/run_shoal_stress_matrix.py",
            "--cli", "target/debug/merman-cli", "--out-dir", "target/shoal-stress",
            "--font-measurement", "deterministic",
        ])
        self.assertNotIn("\n        if:", audit)
        upload = steps["Upload the Shoal stress report"]
        self.assertIn("!cancelled() && (steps.shoal-stress.outcome == 'success' || steps.shoal-stress.outcome == 'failure')", upload)
        self.assertIn("uses: actions/upload-artifact@", upload)
        self.assertIn("path: target/shoal-stress/report.json", upload)
        self.assertIn("if-no-files-found: error", upload)
        self.assertLess(job.index(build), job.index(audit))
        self.assertLess(job.index(audit), job.index(upload))

    def test_parser_differential_has_bounded_reference_and_independent_discovery_owners(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        root = Path(__file__).resolve().parents[1]
        ci = workflow_job((root / ".github/workflows/ci.yml").read_text(encoding="utf-8"), "svg-parity")
        fuzz = (root / ".github/workflows/fuzz.yml").read_text(encoding="utf-8")
        discovery = workflow_job(fuzz, "parser-differential")
        libfuzzer = workflow_job(fuzz, "libfuzzer")
        self.assertIn("parser-differential --cases 256", ci)
        self.assertIn("browsers install chrome-headless-shell", ci)
        self.assertLess(ci.index("browsers install chrome-headless-shell"), ci.index("parser-differential --cases 256"))
        self.assertIn("parser-differential --cases 5000 --timeout-seconds 900", discovery)
        self.assertIn("github.event_name == 'schedule'", discovery)
        self.assertIn("target/parser-differential", discovery)
        self.assertNotIn("parser-oracle.mjs", libfuzzer)
        self.assertNotIn("browsers install", libfuzzer)

    def test_distribution_checks_do_not_wait_for_unrelated_native_builds(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        root = Path(__file__).resolve().parents[1]
        ci = (root / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        caller = workflow_job(ci, "cli-distribution")
        self.assertIn("needs: ci-plan", caller)
        self.assertNotIn("native-runtime-owner", caller)
        distribution = (root / ".github/workflows/cli-distribution.yml").read_text(encoding="utf-8")
        self.assertNotIn("needs:", workflow_job(distribution, "setup-action"))
        self.assertIn("needs: gnu-archives", workflow_job(distribution, "container"))
        self.assertNotIn("arch-package", distribution)
        self.assertIn("needs.ci-plan.outputs.arch == 'true'", workflow_job(ci, "arch-package"))
        self.assertIn('"arch-package":{"owner":"arch","required":true', workflow_job(ci, "pr-gate"))
        runtime = (root / ".github/workflows/vscode-extension.yml").read_text(encoding="utf-8")
        native = workflow_job(runtime, "cli-profiles")
        self.assertNotIn("unknown-linux-gnu", native)
        gnu = workflow_job(distribution, "gnu-archives")
        self.assertIn("os: ubuntu-22.04", gnu)
        self.assertIn("os: ubuntu-22.04-arm", gnu)
        self.assertIn("scripts/linux_binary_compatibility.py", gnu)
        self.assertIn("--execute", gnu)
        self.assertIn('tar -xJOf "target/distrib/merman-cli-$TARGET.tar.xz"', gnu)
        self.assertIn('MERMAN_TEST_FONT_INVENTORY_CLI_BIN="$cli" cargo nextest run --locked', gnu)
        self.assertLess(gnu.index("scripts/verify_cli_release_archive.py"),
                        gnu.index("MERMAN_TEST_FONT_INVENTORY_CLI_BIN"))

    def test_native_runtime_routes_preserve_each_selected_owner(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        ci = (Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        runtime = workflow_job(ci, "native-runtime-owner")
        self.assertIn("needs.ci-plan.outputs.cli == 'true' || needs.ci-plan.outputs.vscode == 'true'", runtime)
        self.assertIn("source_sha: ${{ github.sha }}", runtime)
        self.assertIn("check_cli_profiles: ${{ needs.ci-plan.outputs.cli == 'true' }}", runtime)
        self.assertIn("package_vscode: ${{ needs.ci-plan.outputs.vscode == 'true' }}", runtime)
        self.assertNotIn("  cli-artifact-profiles:", ci)
        self.assertNotIn("  vscode-owner:", ci)
        gate = workflow_job(ci, "pr-gate")
        for owner in ("cli", "vscode"):
            self.assertIn(
                f'"native-runtime-{owner}":{{"owner":"{owner}","required":true,"result":"${{{{ needs.native-runtime-owner.result }}}}"}}',
                gate,
            )

        for cli, vscode in ((False, False), (True, False), (False, True), (True, True)):
            owners = {name: False for name in OWNER_NAMES}
            owners.update(cli=cli, vscode=vscode)
            selected = cli or vscode
            jobs = {
                f"native-runtime-{owner}": {"owner": owner, "required": True, "result": "success" if selected else "skipped"}
                for owner in ("cli", "vscode")
            }
            with self.subTest(cli=cli, vscode=vscode):
                result = evaluate_gate(owners, jobs)
                self.assertEqual(result["selected"], [f"native-runtime-{owner}" for owner in ("cli", "vscode") if owners[owner]])
                if selected:
                    for failed_result in ("failure", "cancelled", "skipped", ""):
                        for entry in jobs.values():
                            entry["result"] = failed_result
                        with self.assertRaises(GateError):
                            evaluate_gate(owners, jobs)

    def test_ordinary_host_runs_keep_focused_regressions_and_weekly_full_tests(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        ci = (Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        job = workflow_job(ci, "build-test")
        full = job.split("- name: Test full workspace", 1)[1].split("\n      - ", 1)[0]
        self.assertIn("runner.os == 'Linux'", full)
        self.assertIn("github.event_name == 'schedule'", full)
        self.assertIn("github.event_name == 'workflow_dispatch'", full)
        self.assertNotIn("github.event_name == 'push'", full)
        self.assertIn("separate_children_layout_is_small_stack_safe_and_deterministic", job)
        self.assertIn("--test header_smoke --test c_consumer_smoke", job)
        self.assertIn("Test explicit native fonts on every host", job)
        self.assertIn("candidate: [node-wasm, napi]", workflow_job(ci, "node-contracts"))

    def test_macos_safety_net_reclaims_workspace_artifacts_before_feature_recipes(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        ci = (Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        job = workflow_job(ci, "build-test")
        reclaim_name = "Reclaim completed macOS workspace build artifacts"
        reclaim = job.split(f"- name: {reclaim_name}\n", 1)[1].split("\n      - ", 1)[0]
        self.assertIn(
            "if: runner.os == 'macOS' && (github.event_name == 'schedule' || github.event_name == 'workflow_dispatch')",
            reclaim,
        )
        # Clean only completed workspace packages; retain dependency artifacts and
        # leave ordinary host runs and other platforms' build reuse unchanged.
        self.assertIn("cargo clean --workspace --profile dev", reclaim)
        self.assertEqual(job.count("cargo clean"), 1)
        self.assertLess(job.index("Test full workspace"), job.index(reclaim_name))
        self.assertLess(job.index(reclaim_name), job.index("Test native theme rendering and export boundaries"))
        self.assertLess(reclaim.index("du -sh target"), reclaim.index("cargo clean"))
        self.assertLess(reclaim.index("cargo clean"), reclaim.rindex("du -sh target"))

        report = job.split("- name: Report macOS build disk usage\n", 1)[1]
        self.assertIn("if: always() && runner.os == 'macOS'", report)
        self.assertIn("df -h .", report)
        self.assertIn("du -sh target", report)
        self.assertLess(job.index("Test release platform font CLI policy"), job.index("Report macOS build disk usage"))

    def test_lean_core_compile_fail_contracts_have_a_feature_contract_owner(self) -> None:
        from scripts.test_release_workflow_security import workflow_job

        workflow = (Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        job = workflow_job(workflow, "feature-contracts")
        self.assertIn("runs-on: ubuntu-26.04", job)
        self.assertIn(
            "cargo test --locked -p merman-core --no-default-features --features diagram-flowchart,diagram-sequence,diagram-state --doc",
            job,
        )

    def test_linux_font_query_owners_install_dependencies_before_checks(self) -> None:
        workflow = (
            Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml"
        ).read_text(encoding="utf-8")
        for owner, next_owner, setup_name, command in (
            (
                "cli-contracts",
                "nix-cli-package",
                "Install CLI build dependencies and asset validators",
                "cargo clippy --locked -p merman-cli --all-targets --all-features --no-deps -- -D warnings",
            ),
            (
                "build-test",
                "feature-contracts",
                "Install Linux font build dependencies",
                "cargo nextest run --locked -p merman-export --no-default-features --features experimental-system-font-query,png,jpeg,pdf --cargo-quiet",
            ),
            (
                "feature-contracts",
                "theme-contracts",
                "Install Linux font dependencies and test fonts",
                "cargo run --locked -p xtask -- verify-feature-matrix",
            ),
            (
                "theme-contracts",
                "svg-parity",
                "Install Linux font dependencies and test fonts",
                "cargo nextest run --locked -p merman \\",
            ),
        ):
            with self.subTest(owner=owner):
                job = workflow.split(f"\n  {owner}:\n", 1)[1].split(
                    f"\n  {next_owner}:\n", 1
                )[0]
                setup = job.split(f"- name: {setup_name}\n", 1)[1].split(
                    "\n      - ", 1
                )[0]
                installs = [
                    line
                    for line in setup.splitlines()
                    if "sudo apt-get " in line and " install " in line
                ]
                self.assertEqual(len(installs), 1)
                packages = installs[0].split("--yes ", 1)[1].split()
                self.assertTrue({"libfontconfig1-dev", "pkg-config"}.issubset(packages))
                self.assertIn("timeout-minutes: 10", setup)
                self.assertIn("update --error-on=any", setup)
                self.assertLess(job.index(f"- name: {setup_name}"), job.index(command))
                if owner == "build-test":
                    self.assertIn("if: runner.os == 'Linux'", setup)


class GateTests(unittest.TestCase):
    def setUp(self) -> None:
        self.plan = plan_changes(
            parse_name_status_z(b"M\0docs/README.md\0"),
            base="a" * 40,
            head="b" * 40,
        )
        self.owners = self.plan["owners"]

    def test_selected_success_and_unselected_skip_pass(self) -> None:
        jobs = {
            "hygiene": {"owner": "hygiene", "required": True, "result": "success"},
            "core": {"owner": "core", "required": True, "result": "skipped"},
        }

        summary = evaluate_gate(self.owners, jobs)

        self.assertEqual(summary["selected"], ["hygiene"])
        self.assertEqual(summary["skipped"], ["core"])

    def test_failure_cancellation_skip_or_missing_selected_result_fails_closed(self) -> None:
        for result in ("failure", "cancelled", "skipped", ""):
            with self.subTest(result=result):
                jobs = {
                    "hygiene": {
                        "owner": "hygiene",
                        "required": True,
                        "result": result,
                    }
                }
                with self.assertRaises(GateError):
                    evaluate_gate(self.owners, jobs)

    def test_missing_selected_owner_job_fails_closed(self) -> None:
        with self.assertRaises(GateError):
            evaluate_gate(self.owners, {})

    def test_malformed_plan_fails_closed_at_the_producer_boundary(self) -> None:
        malformed_plans = (
            {},
            {**self.plan, "owners": {"hygiene": True}},
            {**self.plan, "base": "not-a-sha"},
            {**self.plan, "schema_version": True},
            {**self.plan, "schema_version": 1},
            {**self.plan, "changes": {}},
            {**self.plan, "changes": [{"status": "Z", "paths": ["docs/README.md"]}]},
            {**self.plan, "changes": [{"status": "R100", "paths": ["docs/README.md"]}]},
            {**self.plan, "changes": [{"status": "R101", "paths": ["a", "b"]}]},
            {**self.plan, "fallback": True, "fallback_reason": None},
            {**self.plan, "fallback_reason": "unexpected"},
            {**self.plan, "svg_parity": "false"},
            {**self.plan, "svg_parity": True},
            {**self.plan, "empty": True},
            {
                **self.plan,
                "reasons": {**self.plan["reasons"], "hygiene": []},
            },
            {
                **self.plan,
                "owners": {
                    **self.plan["owners"],
                    "hygiene": False,
                    "core": True,
                },
                "reasons": {
                    **self.plan["reasons"],
                    "hygiene": [],
                    "core": ["forged selection"],
                },
            },
        )
        for plan in malformed_plans:
            with self.subTest(plan=plan):
                with self.assertRaises(GateError):
                    _validate_plan(plan)

    def test_malformed_owner_or_job_shape_fails_closed(self) -> None:
        malformed_owners = (
            {},
            {"hygiene": True},
            {**self.owners, "hygiene": "true"},
            {**self.owners, "unexpected": False},
        )
        for owners in malformed_owners:
            with self.subTest(owners=owners):
                with self.assertRaises(GateError):
                    evaluate_gate(owners, {})

        with self.assertRaises(GateError):
            evaluate_gate(
                self.owners,
                {"hygiene": {"owner": "missing", "required": True, "result": "success"}},
            )

    def test_valid_empty_diff_needs_no_owner_job(self) -> None:
        plan = plan_changes([], base="a" * 40, head="b" * 40)

        summary = evaluate_gate(plan["owners"], {})

        self.assertEqual(summary["selected"], [])
        self.assertEqual(summary["skipped"], [])


if __name__ == "__main__":
    unittest.main()
