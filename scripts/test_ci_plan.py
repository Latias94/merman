#!/usr/bin/env python3
"""Tests for the pull-request CI planner and same-run gate."""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import tomllib
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from unittest.mock import patch

try:
    import scripts.ci_plan as ci_plan_module
    from scripts.ci_plan import (
        FUZZ_TARGET_GROUPS,
        LANE_NAMES,
        OWNER_NAMES,
        GateError,
        main,
        _validate_plan,
        _write_github_outputs,
        evaluate_gate,
        parse_name_status_z,
        plan_all,
        plan_changes,
        plan_push_full,
        plan_repository_diff,
        plan_selected,
    )
except ModuleNotFoundError:
    import ci_plan as ci_plan_module
    from ci_plan import (
        FUZZ_TARGET_GROUPS,
        LANE_NAMES,
        OWNER_NAMES,
        GateError,
        main,
        _validate_plan,
        _write_github_outputs,
        evaluate_gate,
        parse_name_status_z,
        plan_all,
        plan_changes,
        plan_push_full,
        plan_repository_diff,
        plan_selected,
    )


REPO_ROOT = Path(__file__).resolve().parents[1]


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
    def test_node_size_budget_changes_select_node_contracts(self) -> None:
        plan = plan_changes(
            parse_name_status_z(b"M\0docs/release/NODE_SIZE_BUDGETS.json\0"),
            base="a" * 40,
            head="b" * 40,
        )
        self.assertFalse(plan["fallback"])
        self.assertEqual(
            {name for name, enabled in plan["owners"].items() if enabled},
            {"hygiene", "node"},
        )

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
            "crates/merman-wasi/src/lib.rs": {"core", "hygiene", "platform", "security"},
            "distribution/sdk/cmake/merman-config.cmake": {"core", "hygiene", "platform", "security"},
            "scripts/sdk_archive.py": {"core", "hygiene", "platform", "security"},
            "scripts/test_sdk_archive.py": {"core", "hygiene", "platform", "security"},
            "scripts/sdk_qualify.py": {"core", "hygiene", "platform", "security"},
            "scripts/test_sdk_qualify.py": {"core", "hygiene", "platform", "security"},
            "scripts/apple_package.py": {"hygiene", "platform"},
            "scripts/test_apple_package.py": {"hygiene", "platform"},
            "scripts/apple_qualify.py": {"hygiene", "platform"},
            "scripts/apple_simulator.py": {"hygiene", "platform"},
            "scripts/test_apple_qualify.py": {"hygiene", "platform"},
            "scripts/native_static_archive.py": {"hygiene", "platform", "security"},
            "scripts/test_native_static_archive.py": {"hygiene", "platform", "security"},
            "scripts/sdk_native_smoke.py": {"core", "hygiene", "platform", "security"},
            "scripts/test_sdk_native_smoke.py": {"core", "hygiene", "platform", "security"},
            "scripts/release_preflight_evidence.py": {"hygiene", "workflow"},
            "scripts/test_release_preflight_evidence.py": {"hygiene", "workflow"},
            "platforms/wasi/smoke.py": {"core", "hygiene", "platform", "security"},
        }
        for path, expected in fixtures.items():
            with self.subTest(path=path):
                plan = plan_changes(parse_name_status_z(f"M\0{path}\0".encode()),
                                    base="a" * 40, head="b" * 40)
                self.assertFalse(plan["fallback"])
                self.assertEqual({name for name, enabled in plan["owners"].items() if enabled}, expected)

    def test_cli_distribution_changes_select_cli_without_unrelated_owners(self) -> None:
        for path, expect_action, expect_archives in (
            ("distribution/container/Dockerfile", False, True),
            ("distribution/github-action/install.mjs", True, False),
            ("distribution/cli/registry-templates/scoop.template.json", False, True),
            ("scripts/generate_cli_assets.py", False, True),
            ("scripts/linux_binary_compatibility.py", False, True),
            ("scripts/cli_container_smoke.py", False, True),
            ("scripts/verify_cli_release_archive.py", False, True),
            ("scripts/verify_lsp_release_archive.py", False, True),
            ("scripts/test_linux_binary_compatibility.py", False, False),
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
                self.assertEqual(plan["lanes"]["github_action"], expect_action)
                self.assertEqual(plan["lanes"]["cli_archives"], expect_archives)
                self.assertFalse(plan["lanes"]["nix_package"])
                self.assertFalse(plan["svg_parity"])

    def test_nix_packaging_and_fuzz_runtime_require_explicit_pr_inputs(self) -> None:
        cases = {
            "flake.nix": {"nix_package"},
            "flake.lock": {"nix_package"},
            "default.nix": {"nix_package"},
            "nix/package.nix": {"nix_package"},
            "crates/merman-cli/Cargo.toml": {"cli_archives"},
            "crates/merman-lsp/Cargo.toml": {"cli_archives"},
            "crates/merman-cli/src/main.rs": set(),
            "crates/merman-render-core/src/lib.rs": set(),
            "fuzz/README.md": {"fuzz_runtime"},
            "fuzz/Cargo.lock": {"fuzz_runtime"},
            "fuzz/fuzz_targets/render_mermaid.rs": {"fuzz_runtime"},
        }
        for path, expected in cases.items():
            with self.subTest(path=path):
                plan = _validate_plan(plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()), base="a" * 40, head="b" * 40,
                ))
                self.assertFalse(plan["fallback"])
                active = {name for name in ("nix_package", "cli_archives", "fuzz_runtime") if plan["lanes"][name]}
                self.assertEqual(active, expected)

        move = parse_name_status_z(b"R100\0fuzz/seeds/old.txt\0unclassified/new.txt\0")
        plan = _validate_plan(plan_changes(move, base="a" * 40, head="b" * 40))
        self.assertTrue(plan["fallback"])
        self.assertTrue(plan["lanes"]["fuzz_runtime"])
        self.assertFalse(plan["lanes"]["nix_package"])
        self.assertFalse(plan["lanes"]["cli_archives"])
        self.assertFalse(plan["lanes"]["github_action"])
        self.assertFalse(plan["owners"]["arch"])
        mg_plan = _validate_plan(plan_changes(move, base="a" * 40, head="b" * 40, merge_group=True))
        self.assertTrue(mg_plan["lanes"]["fuzz_runtime"])
        self.assertTrue(mg_plan["lanes"]["nix_package"])
        self.assertTrue(mg_plan["lanes"]["cli_archives"])
        self.assertFalse(mg_plan["lanes"]["github_action"])
        self.assertFalse(mg_plan["owners"]["arch"])

    def test_external_fuzz_corpus_and_workflow_run_selected_fuzz_groups(self) -> None:
        for path, groups in (
            ("distribution/tree-sitter-mermaid/fuzz/corpus/all-families/input.mmd", ["tree-sitter"]),
            (".github/workflows/fuzz.yml", list(FUZZ_TARGET_GROUPS)),
        ):
            with self.subTest(path=path):
                plan = _validate_plan(plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()), base="a" * 40, head="b" * 40,
                ))
                self.assertFalse(plan["fallback"])
                self.assertTrue(plan["owners"]["fuzz"])
                self.assertTrue(plan["lanes"]["fuzz_runtime"])
                self.assertEqual(plan["fuzz_targets"], groups)

    def test_package_verifier_scripts_select_their_consuming_lanes(self) -> None:
        for path, nix_package in (
            ("scripts/verify_cli_installation.py", True),
            ("scripts/ascii_capability_contract.py", True),
            ("scripts/release_archive.py", False),
            ("scripts/release_process.py", False),
            ("scripts/capability_surface_contract.py", False),
            ("scripts/verify_cli_system_resources.py", False),
        ):
            with self.subTest(path=path):
                plan = _validate_plan(plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()), base="a" * 40, head="b" * 40,
                ))
                self.assertFalse(plan["fallback"])
                self.assertEqual({name for name, active in plan["owners"].items() if active}, {"cli", "hygiene"})
                self.assertEqual(plan["lanes"], {
                    name: name == "cli_archives" or (name == "nix_package" and nix_package)
                    for name in LANE_NAMES
                })

    def test_fonttide_source_changes_select_cli_and_font_contracts(self) -> None:
        fixtures = {
            "crates/fonttide/src/platform.rs": {"cli", "core", "hygiene"},
            "crates/fonttide/Cargo.toml": {"core", "hygiene", "security"},
        }
        for path, owners in fixtures.items():
            with self.subTest(path=path):
                plan = _validate_plan(plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()), base="a" * 40, head="b" * 40,
                ))
                self.assertFalse(plan["fallback"])
                self.assertEqual({name for name, selected in plan["owners"].items() if selected}, owners)
                self.assertEqual(
                    {name for name, selected in plan["lanes"].items() if selected},
                    {"feature_matrix", "host_matrix"},
                )

    def test_python_templates_and_non_shoal_cli_paths_keep_focused_owners(self) -> None:
        cases = {
            "crates/merman-uniffi/python/theme.py": ({"hygiene", "python"}, set()),
            "crates/merman-uniffi/python/__init__.py": ({"hygiene", "python"}, set()),
            "crates/merman-uniffi/python/generate_stubs.py": ({"hygiene", "python"}, set()),
            "crates/merman-uniffi/python/Cargo.toml": (
                {"core", "hygiene", "platform", "python", "security"}, {"feature_matrix"},
            ),
            "crates/merman-uniffi/src/lib.rs": (
                {"core", "hygiene", "platform", "python"}, {"feature_matrix"},
            ),
            "crates/merman-cli/assets/man/merman-cli.1": (
                {"cli", "core", "hygiene"}, {"cli_archives", "feature_matrix", "host_matrix"},
            ),
            "crates/merman-cli/src/markdown/native.rs": (
                {"cli", "core", "hygiene"}, {"feature_matrix", "host_matrix"},
            ),
            "crates/merman-cli/src/main.rs": (
                {"cli", "core", "hygiene"}, {"feature_matrix", "host_matrix", "shoal_stress"},
            ),
        }
        for path, (owners, lanes) in cases.items():
            with self.subTest(path=path):
                plan = _validate_plan(plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()), base="a" * 40, head="b" * 40,
                ))
                self.assertEqual({name for name, active in plan["owners"].items() if active}, owners)
                self.assertEqual({name for name, active in plan["lanes"].items() if active}, lanes)

    def test_rust_generated_python_contracts_select_core_for_templates_and_mirrors(self) -> None:
        paths = ci_plan_module._GENERATED_PYTHON_CONTRACTS
        self.assertEqual(paths, {
            "crates/merman-uniffi/python/binding_contract.py",
            "crates/merman-uniffi/python/resource_options.py",
            "platforms/python/merman/src/merman/_binding_contract.py",
            "platforms/python/merman/src/merman/_resource_options.py",
        })
        for path in sorted(paths):
            with self.subTest(path=path):
                self.assertTrue((REPO_ROOT / path).is_file(), path)
                plan = _validate_plan(plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()), base="a" * 40, head="b" * 40,
                ))
                self.assertFalse(plan["fallback"])
                self.assertEqual(
                    {name for name, active in plan["owners"].items() if active},
                    {"core", "hygiene", "python"},
                )
                self.assertFalse(any(plan["lanes"].values()))

    def test_merge_queue_and_full_lifecycles_enable_tiered_lanes_for_selected_owners(self) -> None:
        plan = _validate_plan(plan_changes(
            parse_name_status_z(
                b"M\0crates/merman-cli/src/main.rs\0M\0crates/merman-render/src/lib.rs\0"
            ),
            base="a" * 40, head="b" * 40, merge_group=True,
        ))
        self.assertTrue(plan["lanes"]["cli_archives"])
        self.assertTrue(plan["lanes"]["nix_package"])
        self.assertTrue(plan["lanes"]["fuzz_runtime"])
        self.assertFalse(plan["lanes"]["github_action"])
        full = _validate_plan(plan_all(base="a" * 40, head="b" * 40, reason="full safety net"))
        self.assertTrue(all(full["lanes"].values()))

    def test_arch_packaging_has_a_separate_owner_from_cli_builds(self) -> None:
        for path in ("distribution/arch/PKGBUILD", "distribution/arch/.SRCINFO"):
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
        self.assertEqual(plan["lanes"], {name: False for name in LANE_NAMES})
        self.assertEqual(plan["fuzz_targets"], [])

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

    def test_non_runtime_docs_and_metadata_route_only_to_hygiene(self) -> None:
        for path in (
            ".gitignore",
            ".gitattributes",
            ".github/CODEOWNERS",
            ".github/pull_request_template.md",
            ".github/ISSUE_TEMPLATE/bug_report.yml",
            ".agents/skills/author-merman-changelog/SKILL.md",
            "README.md",
            "CHANGELOG.md",
            "crates/merman-analysis/README.md",
            "crates/merman-elk-layered/MERMAID_12_3_DELTA.md",
            "distribution/arch/README.md",
            "distribution/github-action/README.md",
            "distribution/sdk/README.md",
            "distribution/typst/merman/README.md",
            "distribution/tree-sitter-mermaid/README.md",
            "platforms/flutter/README.md",
            "platforms/node/CHANGELOG.md",
            "platforms/python/merman/CHANGELOG.md",
            "platforms/python/merman/.gitignore",
            "platforms/wasi/README.md",
            "platforms/web/packages/full/README.md",
            "tools/vscode-extension/CHANGELOG.md",
            "tools/debug/eventmodeling_text_cascade.mjs",
            "tools/publish.py",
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
                    {"hygiene"},
                )
                self.assertFalse(plan["svg_parity"])
                self.assertEqual(plan["lanes"], {name: False for name in LANE_NAMES})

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
            "crates/merman-ascii/src/lib.rs": False,
            "crates/merman-ascii-core/src/safe_text/wrap.rs": False,
            "crates/merman-ascii-graph/src/lib.rs": False,
            "crates/merman-ascii-sequence/src/lib.rs": False,
            "crates/merman-ascii-structured/src/lib.rs": False,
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
            "crates/merman-ascii/src/lib.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-ascii-core/src/lib.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-ascii-graph/src/lib.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-ascii-sequence/src/lib.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-ascii-structured/src/lib.rs": {"core", "fuzz", "hygiene"},
            "crates/merman-cli/src/main.rs": {"cli", "core", "hygiene"},
            "crates/merman-doc/src/markdown.rs": {"cli", "core", "hygiene"},
            "crates/merman-fs-tx/src/lib.rs": {"cli", "core", "hygiene"},
            "crates/merman-icon-fetch/src/lib.rs": {"cli", "core", "hygiene"},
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
                expected_owners = (
                    {"hygiene", "npm", "web"}
                    if profile.get("build_only", False)
                    else {"hygiene", "npm", "security", "web"}
                )
                fixtures[f"{web_reports}/{profile['id']}.json"] = expected_owners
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
        self.assertEqual(
            plan["owners"],
            {name: name != "arch" for name in OWNER_NAMES},
        )
        self.assertTrue(plan["svg_parity"])

    def test_cross_owner_inputs_select_every_consumer(self) -> None:
        fixtures = {
            "platforms/web/src/draw-list-binary.ts": {"hygiene", "node", "npm", "web"},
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
                "npm",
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
        live_owners = {name: name != "arch" for name in OWNER_NAMES}
        pr_broad_lanes = {
            name: name not in {"cli_archives", "fuzz_runtime", "github_action", "nix_package"}
            for name in LANE_NAMES
        }
        mg_broad_lanes = {
            name: name != "github_action"
            for name in LANE_NAMES
        }
        for path in (
            ".github/workflows/ci.yml",
            "Cargo.toml",
            "Cargo.lock",
            "capabilities/artifact-profiles-v2.json",
            "capabilities/feature-surface-v1.json",
            "contracts/abi/merman-v4.json",
            "distribution/typst/unclassified.txt",
            "scripts/ci_plan.py",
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
                self.assertEqual(plan["owners"], live_owners)
                self.assertTrue(plan["svg_parity"])
                self.assertEqual(plan["lanes"], pr_broad_lanes)
                _validate_plan(plan)
                self.assertEqual(plan["fuzz_targets"], list(FUZZ_TARGET_GROUPS))

                mg_plan = plan_changes(
                    parse_name_status_z(f"M\0{path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                    merge_group=True,
                )
                self.assertTrue(mg_plan["fallback"])
                self.assertEqual(mg_plan["owners"], live_owners)
                self.assertEqual(mg_plan["lanes"], mg_broad_lanes)
                _validate_plan(mg_plan)

        # Broad fallback still enables arch/github_action when their own snapshot files change.
        with_snapshots = _validate_plan(plan_changes(
            parse_name_status_z(
                b"M\0Cargo.toml\0"
                b"M\0distribution/arch/PKGBUILD\0"
                b"M\0distribution/github-action/install.mjs\0"
            ),
            base="a" * 40,
            head="b" * 40,
        ))
        self.assertTrue(with_snapshots["fallback"])
        self.assertTrue(with_snapshots["owners"]["arch"])
        self.assertTrue(with_snapshots["lanes"]["github_action"])

    def test_fallback_validation_rejects_each_missing_lane(self) -> None:
        plan = plan_changes(
            parse_name_status_z(b"M\0scripts/ci_plan.py\0"), base="a" * 40, head="b" * 40,
        )
        for name in ("feature_matrix", "host_matrix", "parser_diff", "shoal_stress", "theme_contracts"):
            with self.subTest(lane=name):
                incomplete = {**plan, "lanes": {**plan["lanes"], name: False}}
                with self.assertRaisesRegex(GateError, "fallback planner output is missing required lanes"):
                    _validate_plan(incomplete)

        diff_error_fallback = ci_plan_module._fallback_plan("a" * 40, "b" * 40, "git diff failed")
        for name in LANE_NAMES:
            with self.subTest(diff_error_lane=name):
                incomplete = {**diff_error_fallback, "lanes": {**diff_error_fallback["lanes"], name: False}}
                with self.assertRaisesRegex(GateError, "fallback planner output is missing required lanes"):
                    _validate_plan(incomplete)

    def test_scoped_workflows_and_single_surface_configs_avoid_fallback(self) -> None:
        cases = {
            ".github/workflows/arch-package.yml": ({"arch", "hygiene", "workflow"}, set()),
            ".github/workflows/cli-distribution.yml": ({"cli", "hygiene", "workflow"}, {"cli_archives", "github_action"}),
            ".github/workflows/fuzz.yml": ({"fuzz", "hygiene", "workflow"}, {"fuzz_runtime"}),
            ".github/workflows/security-audit.yml": ({"hygiene", "security", "workflow"}, set()),
            ".github/workflows/release-apple.yml": ({"hygiene", "workflow"}, set()),
            ".github/actionlint.yaml": ({"hygiene", "workflow"}, set()),
            "scripts/test_ci_plan.py": ({"hygiene", "workflow"}, set()),
            "scripts/test_ci_workflows.py": ({"hygiene", "workflow"}, set()),
            "Package.swift": ({"hygiene", "platform"}, set()),
            "dist-workspace.toml": ({"cli", "hygiene"}, {"cli_archives"}),
            "deny.toml": ({"hygiene", "security"}, set()),
            "LICENSE-MIT": ({"hygiene", "security"}, set()),
            "tools/mermaid-cli/parser-oracle.mjs": ({"core", "hygiene", "npm", "performance"}, {"parser_diff"}),
        }
        for path, (expected_owners, expected_lanes) in cases.items():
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
                self.assertEqual(
                    {name for name, enabled in plan["lanes"].items() if enabled},
                    expected_lanes,
                )

    def test_every_workspace_member_has_an_explicit_non_fallback_rule(self) -> None:
        root = Path(__file__).resolve().parents[1]
        members = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["members"]
        for member in members:
            with self.subTest(member=member):
                plan = plan_changes(
                    parse_name_status_z(f"M\0{member}/src/lib.rs\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                )
                self.assertFalse(plan["fallback"], f"workspace member {member} fell back to all owners")
                _validate_plan(plan)

    def test_pr_sub_lanes_and_fuzz_target_groups_stay_tight(self) -> None:
        # Pure-Rust render + Shoal PR (like PR #437): Linux build-test, shoal-stress, svg-parity (no parser_diff), 3 fuzz groups.
        plan = plan_changes(
            parse_name_status_z(
                b"M\0crates/merman-render-core/src/math/prepared.rs\0"
                b"M\0crates/merman-layout-shoal/src/flat/lanes.rs\0"
            ),
            base="a" * 40,
            head="b" * 40,
        )
        self.assertEqual({k for k, v in plan["owners"].items() if v}, {"core", "fuzz", "hygiene"})
        self.assertTrue(plan["svg_parity"])
        self.assertEqual({k for k, v in plan["lanes"].items() if v}, {"shoal_stress"})
        self.assertEqual(plan["fuzz_targets"], ["ffi", "render", "svg"])

        # Same diff in merge_group enables host_matrix, feature_matrix, and theme_contracts.
        mg = plan_changes(
            parse_name_status_z(
                b"M\0crates/merman-render-core/src/math/prepared.rs\0"
                b"M\0crates/merman-layout-shoal/src/flat/lanes.rs\0"
            ),
            base="a" * 40,
            head="b" * 40,
            merge_group=True,
        )
        self.assertEqual(
            {k for k, v in mg["lanes"].items() if v},
            {"feature_matrix", "fuzz_runtime", "host_matrix", "shoal_stress", "theme_contracts"},
        )
        _validate_plan(mg)

        # Parser change enables parser_diff and parse/render/ffi fuzz groups (not tree-sitter).
        parser_plan = plan_changes(
            parse_name_status_z(b"M\0crates/merman-core-flow/src/flowchart/source.rs\0"),
            base="a" * 40,
            head="b" * 40,
        )
        self.assertTrue(parser_plan["svg_parity"])
        self.assertTrue(parser_plan["lanes"]["parser_diff"])
        self.assertFalse(parser_plan["lanes"]["host_matrix"])
        self.assertEqual(parser_plan["fuzz_targets"], ["ffi", "parse", "render"])

        # Host-sensitive crate enables host_matrix.
        vendor_plan = plan_changes(
            parse_name_status_z(b"M\0vendor/krilla/src/graphics/image.rs\0"),
            base="a" * 40,
            head="b" * 40,
        )
        self.assertEqual({k for k, v in vendor_plan["owners"].items() if v}, {"cli", "core", "hygiene"})
        self.assertTrue(vendor_plan["lanes"]["host_matrix"])

        # Portable files in crates/merman and crates/merman-bindings-core skip host_matrix on PRs,
        # while platform/font/export/FFI/manifest paths and merge_group enable host_matrix.
        for portable_path in (
            "crates/merman/src/render.rs",
            "crates/merman/src/ascii.rs",
            "crates/merman/tests/draw_list.rs",
            "crates/merman-bindings-core/src/engine.rs",
            "crates/merman-bindings-core/src/compact.rs",
        ):
            with self.subTest(portable_path=portable_path):
                pr_plan = _validate_plan(plan_changes(
                    parse_name_status_z(f"M\0{portable_path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                ))
                self.assertFalse(pr_plan["lanes"]["host_matrix"])
                mg_portable = _validate_plan(plan_changes(
                    parse_name_status_z(f"M\0{portable_path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                    merge_group=True,
                ))
                self.assertTrue(mg_portable["lanes"]["host_matrix"])

        for host_path in (
            "crates/merman/Cargo.toml",
            "crates/merman/src/render/environment.rs",
            "crates/merman/src/svg/mod.rs",
            "crates/merman/tests/native_font_context.rs",
            "crates/merman/tests/direct_export.rs",
            "crates/merman-bindings-core/Cargo.toml",
            "crates/merman-bindings-core/src/services.rs",
            "crates/merman-bindings-core/src/transport_handles.rs",
            "crates/merman-bindings-core/src/artifact_contract.rs",
        ):
            with self.subTest(host_path=host_path):
                pr_host = _validate_plan(plan_changes(
                    parse_name_status_z(f"M\0{host_path}\0".encode()),
                    base="a" * 40,
                    head="b" * 40,
                ))
                self.assertTrue(pr_host["lanes"]["host_matrix"])

    def test_push_full_keeps_all_live_owners_and_gates_external_release_snapshots_by_diff(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            repo = Path(temp_dir)
            subprocess.run(["git", "init", "-q", repo], check=True)
            subprocess.run(["git", "-C", repo, "config", "user.name", "CI Test"], check=True)
            subprocess.run(["git", "-C", repo, "config", "user.email", "ci@example.invalid"], check=True)
            (repo / "docs").mkdir()
            (repo / "docs/README.md").write_text("v1\n", encoding="utf-8")
            subprocess.run(["git", "-C", repo, "add", "."], check=True)
            subprocess.run(["git", "-C", repo, "commit", "-qm", "c1"], check=True)
            c1 = subprocess.check_output(["git", "-C", repo, "rev-parse", "HEAD"], text=True).strip()

            (repo / "docs/README.md").write_text("v2\n", encoding="utf-8")
            subprocess.run(["git", "-C", repo, "add", "."], check=True)
            subprocess.run(["git", "-C", repo, "commit", "-qm", "c2"], check=True)
            c2 = subprocess.check_output(["git", "-C", repo, "rev-parse", "HEAD"], text=True).strip()

            plan = plan_push_full(repo, base=c1, head=c2, reason="main push full lifecycle")
            _validate_plan(plan)
            self.assertEqual(
                {k for k, v in plan["owners"].items() if v},
                set(OWNER_NAMES) - {"arch"},
            )
            self.assertFalse(plan["lanes"]["github_action"])
            self.assertTrue(plan["lanes"]["host_matrix"])
            self.assertEqual(plan["fuzz_targets"], list(FUZZ_TARGET_GROUPS))

            # Touching arch + github-action enables both on push.
            (repo / "distribution/arch").mkdir(parents=True)
            (repo / "distribution/arch/PKGBUILD").write_text("pkgver=0.11.0\n", encoding="utf-8")
            (repo / "distribution/github-action").mkdir(parents=True)
            (repo / "distribution/github-action/install.mjs").write_text("// ok\n", encoding="utf-8")
            subprocess.run(["git", "-C", repo, "add", "."], check=True)
            subprocess.run(["git", "-C", repo, "commit", "-qm", "c3"], check=True)
            c3 = subprocess.check_output(["git", "-C", repo, "rev-parse", "HEAD"], text=True).strip()

            both = plan_push_full(repo, base=c2, head=c3, reason="main push full lifecycle")
            _validate_plan(both)
            self.assertTrue(both["owners"]["arch"])
            self.assertTrue(both["lanes"]["github_action"])

            # Zero base OID fails closed to including arch and github_action.
            initial = plan_push_full(repo, base="0" * 40, head=c3, reason="initial push")
            _validate_plan(initial)
            self.assertTrue(initial["owners"]["arch"])
            self.assertTrue(initial["lanes"]["github_action"])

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
        self.assertTrue(all(plan["lanes"].values()))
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

    def test_main_push_plan_selects_every_owner_and_svg_parity(self) -> None:
        plan = plan_all(
            base="a" * 40,
            head="b" * 40,
            reason="main push full lifecycle",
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
        self.assertIn("\nfuzz_runtime=false\n", output)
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
        self.write("playground/old.html", "playground\n")
        self.base = self.commit("base")

    def git(self, *arguments: str) -> str:
        return subprocess.run(
            ["git", "-C", self.repository, *arguments],
            check=True, capture_output=True, text=True,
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
        self.event_path.write_text(json.dumps({
            "ref": "refs/heads/main", "before": base, "after": head,
            "forced": False, "created": False, "deleted": False, **overrides,
        }), encoding="utf-8")

    def plan(self, base: str, head: str) -> dict:
        return _validate_plan(plan_push_full(
            self.repository, base=base, head=head, reason="main push full lifecycle",
            event_path=self.event_path,
        ))

    def test_pages_handoff_leaves_all_other_owners_and_lanes_unchanged(self) -> None:
        self.write("playground/old.html")
        middle = self.commit("change Playground")
        self.write("docs/push-note.md")
        head = self.commit("change docs")
        self.write_event(self.base, head)
        base_plan = _validate_plan(plan_push_full(
            self.repository, base=self.base, head=head, reason="main push full lifecycle",
        ))
        stdout = StringIO()
        output_path = self.repository / ".git/github-output"
        with redirect_stdout(stdout):
            result = main([
                "plan", "--base", self.base, "--head", head, "--repository", str(self.repository),
                "--push-full", "--reason", "main push full lifecycle",
                "--push-event", str(self.event_path), "--github-output", str(output_path),
            ])
        self.assertEqual(result, 0)
        outputs = dict(line.split("=", 1) for line in output_path.read_text(encoding="utf-8").splitlines())
        self.assertEqual(outputs["web"], "false")
        self.assertTrue(base_plan["owners"]["web"])
        base_plan["owners"]["web"] = False
        base_plan["reasons"]["web"] = []
        self.assertEqual(json.loads(stdout.getvalue()), base_plan)

        self.write_event(middle, head)
        self.assertTrue(self.plan(middle, head)["owners"]["web"])

    def test_pages_handoff_requires_a_proven_main_fast_forward(self) -> None:
        self.write("playground/old.html")
        head = self.commit("change Playground")
        for field, value in (
            ("ref", "refs/heads/master"), ("forced", True), ("created", None), ("deleted", 0),
            ("before", head), ("after", self.base),
        ):
            with self.subTest(field=field, value=value):
                self.write_event(self.base, head, **{field: value})
                self.assertTrue(self.plan(self.base, head)["owners"]["web"])
        for base, after in ((head, self.base), ("0" * 40, head), ("deadbeef", head)):
            with self.subTest(base=base, after=after):
                self.write_event(base, after)
                self.assertTrue(self.plan(base, after)["owners"]["web"])
        self.write_event(self.base, head)
        with patch.object(ci_plan_module, "parse_name_status_z", side_effect=ValueError("malformed diff")):
            self.assertTrue(self.plan(self.base, head)["owners"]["web"])

    def test_pages_handoff_keeps_web_on_an_uncertain_path_filter(self) -> None:
        match = parse_name_status_z(b"M\0playground/old.html\0")
        others = parse_name_status_z(b"".join(f"M\0docs/{index}.md\0".encode() for index in range(300)))
        self.assertTrue(ci_plan_module._pages_deploy_matches(match + others[:-1]))
        self.assertFalse(ci_plan_module._pages_deploy_matches(match + others))
        for raw in (
            b"A\0docs/moved.html\0D\0playground/old.html\0",
            b"A\0playground/moved.html\0D\0docs/old.html\0",
        ):
            rename = parse_name_status_z(raw)
            self.assertFalse(ci_plan_module._pages_deploy_matches(rename))
            self.assertTrue(ci_plan_module._pages_deploy_matches(match + rename))
        for file in ("pages.yml", "pages-deploy.yml"):
            change = parse_name_status_z(f"M\0.github/workflows/{file}\0".encode())
            self.assertFalse(ci_plan_module._pages_deploy_matches(match + change))

    def test_push_diff_scopes_docs_and_upgrades_core_while_deduplicating_pages(self) -> None:
        self.write("docs/push-note.md")
        docs_head = self.commit("docs only push")
        self.write_event(self.base, docs_head)
        docs_plan = _validate_plan(ci_plan_module.plan_push_diff(
            self.repository, base=self.base, head=docs_head,
            reason="main push diff-scoped lifecycle", event_path=self.event_path,
        ))
        self.assertEqual(
            {name for name, active in docs_plan["owners"].items() if active},
            {"hygiene"},
        )

        self.write("playground/old.html")
        web_head = self.commit("playground push")
        self.write_event(docs_head, web_head)
        stdout = StringIO()
        with redirect_stdout(stdout):
            result = main([
                "plan", "--base", docs_head, "--head", web_head,
                "--repository", str(self.repository),
                "--push-diff", "--reason", "main push diff-scoped lifecycle",
                "--push-event", str(self.event_path),
            ])
        self.assertEqual(result, 0)
        web_plan = json.loads(stdout.getvalue())
        self.assertFalse(web_plan["owners"]["web"])
        self.assertTrue(web_plan["owners"]["hygiene"])

        # Zero base OID fails closed to full push coverage.
        fallback_plan = _validate_plan(ci_plan_module.plan_push_diff(
            self.repository, base="0" * 40, head=web_head,
            reason="main push diff-scoped lifecycle", event_path=self.event_path,
        ))
        self.assertTrue(fallback_plan["owners"]["core"])
        self.assertTrue(fallback_plan["lanes"]["host_matrix"])

    def test_update_caches_workflow_routes_to_workflow_and_hygiene_only(self) -> None:
        plan = _validate_plan(plan_changes(
            parse_name_status_z(b"M\0.github/workflows/update-caches.yml\0"),
            base="a" * 40,
            head="b" * 40,
        ))
        self.assertFalse(plan["fallback"])
        self.assertEqual(
            {name for name, active in plan["owners"].items() if active},
            {"hygiene", "workflow"},
        )

    def test_push_diff_preserves_full_fallback_for_root_cargo_files(self) -> None:
        for path in ("Cargo.toml", "Cargo.lock"):
            with self.subTest(path=path):
                self.write(path, "# before\n")
                base = self.commit(f"add {path}")
                self.write(path, "# after\n")
                head = self.commit(f"edit {path}")
                self.write_event(base, head)
                self.assertTrue(ci_plan_module._pages_deploy_covers_push(self.repository, base, head, self.event_path))
                plan = _validate_plan(ci_plan_module.plan_push_diff(
                    self.repository, base=base, head=head, reason="main push", event_path=self.event_path,
                ))
                self.assertTrue(plan["fallback"])
                self.assertEqual(plan["changes"], [{"status": "M", "paths": [path]}])
                self.assertEqual(plan["owners"], {name: name != "arch" for name in OWNER_NAMES})
                self.assertEqual(plan["lanes"], {name: name != "github_action" for name in LANE_NAMES})

    def test_push_diff_upgrades_tiered_lanes_without_replaying_setup_action(self) -> None:
        self.write("crates/merman-cli/src/main.rs")
        self.write("crates/merman-render/src/lib.rs")
        head = self.commit("CLI and renderer push")
        self.write_event(self.base, head)
        plan = _validate_plan(ci_plan_module.plan_push_diff(
            self.repository, base=self.base, head=head, reason="main push",
            event_path=self.event_path,
        ))
        self.assertTrue(plan["lanes"]["cli_archives"])
        self.assertTrue(plan["lanes"]["nix_package"])
        self.assertTrue(plan["lanes"]["fuzz_runtime"])
        self.assertFalse(plan["lanes"]["github_action"])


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
        for result in ("abandoned", "failure", "cancelled", "skipped", ""):
            with self.subTest(result=result):
                jobs = {
                    "hygiene": {
                        "owner": "hygiene",
                        "required": True,
                        "result": result,
                    }
                }
                with self.assertRaises(GateError) as exc:
                    evaluate_gate(self.owners, jobs)
                if result == "abandoned":
                    self.assertIn("ended with abandoned", str(exc.exception))
                    self.assertNotIn("invalid result", str(exc.exception))

    def test_abandoned_reusable_workflow_aggregates_all_affected_jobs(self) -> None:
        owners = {name: name in {"cli", "vscode"} for name in OWNER_NAMES}
        jobs = {
            "native-runtime-cli": {"owner": "cli", "required": True, "result": "abandoned"},
            "native-runtime-vscode": {"owner": "vscode", "required": True, "result": "abandoned"},
        }
        with self.assertRaises(GateError) as exc:
            evaluate_gate(owners, jobs)
        message = str(exc.exception)
        self.assertIn("native-runtime-cli ended with abandoned", message)
        self.assertIn("native-runtime-vscode ended with abandoned", message)

    def test_missing_selected_owner_job_fails_closed(self) -> None:
        with self.assertRaises(GateError):
            evaluate_gate(self.owners, {})

    def test_malformed_plan_fails_closed_at_the_producer_boundary(self) -> None:
        malformed_plans = (
            {},
            {**self.plan, "owners": {"hygiene": True}},
            {**self.plan, "base": "not-a-sha"},
            {**self.plan, "schema_version": True},
            {**self.plan, "schema_version": 2},
            {**self.plan, "lanes": {}},
            {**self.plan, "lanes": {**self.plan["lanes"], "host_matrix": True}},
            {**self.plan, "lanes": {**self.plan["lanes"], "parser_diff": True}},
            {**self.plan, "lanes": {**self.plan["lanes"], "github_action": True}},
            {**self.plan, "fuzz_targets": ["ffi"]},
            {**self.plan, "fuzz_targets": ["unknown"]},
            {**self.plan, "merge_group": "false"},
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
