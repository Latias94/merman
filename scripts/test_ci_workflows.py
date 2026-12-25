#!/usr/bin/env python3
"""Contract tests for CI workflow topology, setup order, and sub-lane wiring."""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

from scripts.ci_plan import GateError, OWNER_NAMES, evaluate_gate
from scripts.test_release_workflow_security import workflow_job


ROOT = Path(__file__).resolve().parents[1]
RUST_CACHE = "Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0 # v2.9.3"
MAIN_CACHE_SAVE = "save-if: ${{ github.ref == 'refs/heads/main' }}"
LLD_FLAGS = "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS"


class TreeSitterWindowsWorkflowTests(unittest.TestCase):
    def test_development_file_setup_is_bounded_and_separate_from_compilation(self) -> None:
        workflow = (ROOT / ".github/workflows/tree-sitter-mermaid.yml").read_text(encoding="utf-8")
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
        self.assertIn("npm run prepare:node-gyp", setup)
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
        workflow = (ROOT / ".github/workflows/tree-sitter-mermaid.yml").read_text(encoding="utf-8")
        windows = workflow_job(workflow, "generation-windows")
        python = windows.split("- name: Install Python\n", 1)[1].split("\n      - ", 1)[0]
        self.assertIn("id: python", python)
        self.assertIn('python-version: "3.15.2"', python)
        build = windows.split("- name: Verify Windows native binding\n", 1)[1]
        self.assertIn("NODE_GYP_FORCE_PYTHON: ${{ steps.python.outputs.python-path }}", build)
        command = "npm run build:node --prefix distribution/tree-sitter-mermaid"
        self.assertEqual(build.split("        run: ", 1)[1].strip(), command)
        self.assertEqual(windows.count(command), 1)
        for check_cmd in ("npm run check:generated", "npm run test:generation-script"):
            self.assertIn(check_cmd, windows)


class ParserSourceWorkflowTests(unittest.TestCase):
    def test_selected_parser_checkout_consumes_validated_lock_outputs(self) -> None:
        selected = json.loads(
            (ROOT / "tools/upstreams/REPOS.lock.json").read_text(encoding="utf-8")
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
                (ROOT / ".github/workflows" / filename).read_text(encoding="utf-8"), owner,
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


class DependencyAuditWorkflowTests(unittest.TestCase):
    def test_npm_audits_all_tracked_locks_in_one_bounded_job(self) -> None:
        workflow = (ROOT / ".github/workflows/npm-audit.yml").read_text(encoding="utf-8")
        audit = workflow_job(workflow, "audit")
        self.assertEqual(workflow.split("\njobs:\n", 1)[1].strip(), audit.strip())
        self.assertIn("timeout-minutes: 30", audit)
        self.assertIn("persist-credentials: false", audit)
        self.assertIn("package-manager-cache: false", audit)
        self.assertIn(
            "npm install --global --ignore-scripts --registry=https://registry.npmjs.org/ npm@12.2.2", audit,
        )
        self.assertIn("run: python3 scripts/audit_plan.py --run npm", audit)
        for obsolete in ("matrix:", "--github-output", "continue-on-error"):
            self.assertNotIn(obsolete, audit)

    def test_locked_cargo_audits_are_independent_of_the_consolidated_policy_checks(self) -> None:
        workflow = (ROOT / ".github/workflows/security-audit.yml").read_text(encoding="utf-8")
        job = workflow_job(workflow, "cargo-dependency-policy")
        self.assertEqual(workflow.split("\njobs:\n", 1)[1].strip(), job.strip())
        self.assertIn("timeout-minutes: 15", job)
        self.assertIn(RUST_CACHE, job)
        self.assertIn("persist-credentials: false", job)
        self.assertNotIn("--github-output", job)
        self.assertNotIn("continue-on-error", job)

        policy, locked_audit = job.split("      - name: Install cargo-audit\n", 1)
        self.assertIn("id: rust-toolchain", policy)
        for command in (
            "cargo deny --locked check advisories bans licenses sources",
            "scripts/verify_rustsec_exceptions.py",
            "cargo fetch --locked",
            "scripts/verify_artifact_dependency_closures.py",
            "scripts/generate-rust-license-report.py --check",
        ):
            self.assertIn(command, policy)
        install, audit = locked_audit.split("      - name: Audit every tracked Cargo lockfile\n", 1)
        self.assertIn("id: install-cargo-audit", install)
        self.assertIn("if: ${{ !cancelled() && steps.rust-toolchain.outcome == 'success' }}", install)
        self.assertIn("if: ${{ !cancelled() && steps.install-cargo-audit.outcome == 'success' }}", audit)
        self.assertIn("run: python3 scripts/audit_plan.py --run cargo", audit)


class WorkflowFontDependenciesTests(unittest.TestCase):
    def test_offline_artifact_closure_owners_prefetch_locked_dependencies(self) -> None:
        cases = (
            ("ci.yml", "typst-package"),
            ("ci.yml", "typst-package-compat"),
            ("release-crates.yml", "typst-owner-preflight"),
            ("release-preflight.yml", "versions-and-packages"),
            ("security-audit.yml", "cargo-dependency-policy"),
        )
        fetch = "run: cargo fetch --locked\n"
        for filename, job_name in cases:
            with self.subTest(workflow=filename, job=job_name):
                workflow = (ROOT / ".github/workflows" / filename).read_text(encoding="utf-8")
                job = workflow_job(workflow, job_name)
                self.assertIn(fetch, job)
                self.assertLess(
                    job.index(fetch), job.index("scripts/verify_artifact_dependency_closures.py")
                )

    def test_performance_paths_include_shared_model_markup_and_render_sources(self) -> None:
        workflow = (ROOT / ".github/workflows/performance.yml").read_text(encoding="utf-8")
        paths = workflow.split("    paths:\n", 1)[1].split("  schedule:", 1)[0]
        for root in (
            "merman-ascii", "merman-ascii-core", "merman-ascii-graph",
            "merman-ascii-sequence", "merman-ascii-structured",
            "merman-core-flow", "merman-core-graph", "merman-core-sequence", "merman-core-structured",
            "merman-layout-shoal",
            "merman-model", "merman-markup",
            "merman-render-charts", "merman-render-core", "merman-render-flow",
            "merman-render-graph", "merman-render-sequence", "merman-render-structured",
        ):
            self.assertIn(f'      - "crates/{root}/**"', paths)
        eligibility = workflow_job(workflow, "eligibility")
        self.assertIn("contains(github.event.pull_request.labels.*.name, 'perf')", eligibility)
        self.assertNotIn("- unlabeled", workflow.split("    paths:\n", 1)[0])

    def test_manual_full_owner_verification_is_explicit_and_opt_in(self) -> None:
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        dispatch = ci.split("  workflow_dispatch:\n", 1)[1].split("\npermissions:", 1)[0]
        self.assertIn("all_owners:", dispatch)
        self.assertIn("type: boolean", dispatch)
        self.assertIn("default: false", dispatch)
        planner = workflow_job(ci, "ci-plan")
        self.assertIn("ALL_OWNERS: ${{ inputs.all_owners || false }}", planner)
        push_case = planner.split("push)", 1)[1].split(";;", 1)[0]
        self.assertIn('extra+=(--push-diff --reason "main push diff-scoped lifecycle")', push_case)
        merge_case = planner.split("merge_group)", 1)[1].split(";;", 1)[0]
        self.assertIn("extra=(--merge-group)", merge_case)
        manual = planner.split("schedule|workflow_dispatch)", 1)[1].split(";;", 1)[0]
        self.assertIn('if [[ "$EVENT_NAME" == workflow_dispatch && "$ALL_OWNERS" == true ]]; then', manual)
        self.assertIn('--select-all --reason "manual full owner verification"', manual)
        self.assertIn('elif [[ "$EVENT_NAME" == schedule ]]; then', manual)
        self.assertIn('--select-all --reason "scheduled full owner safety net"', manual)
        self.assertIn('--select-owner core --select-svg-parity --reason "manual full host safety net"', manual)
        hygiene = workflow_job(ci, "hygiene")
        source_check = hygiene.split("- name: Check whitespace (manual or scheduled source)", 1)[1].split("\n      - ", 1)[0]
        self.assertIn("github.event_name == 'workflow_dispatch' || github.event_name == 'schedule'", source_check)
        self.assertIn("git show --check --format= --no-renames HEAD", source_check)
        diff_check = hygiene.split("- name: Check whitespace (pull request or merge queue)", 1)[1].split("\n      - ", 1)[0]
        self.assertIn("github.event_name == 'pull_request' || github.event_name == 'merge_group'", diff_check)

    def test_arch_uses_the_installation_contract_shipped_with_its_stable_source(self) -> None:
        arch = (ROOT / ".github/workflows/arch-package.yml").read_text(encoding="utf-8")
        self.assertIn("python src/merman-0.9.0/scripts/verify_cli_installation.py", arch)
        self.assertIn("--contract-root src/merman-0.9.0", arch)
        self.assertNotIn("python /workspace/scripts/verify_cli_installation.py", arch)
        remove_exclusions = 'sed -i "/^[[:space:]]*NoExtract[[:space:]]*=/d" /etc/pacman.conf'
        self.assertIn(remove_exclusions, arch)
        self.assertLess(arch.index(remove_exclusions), arch.index("pacman -U"))
        self.assertLess(arch.index("pacman -U"), arch.index("pacman -Ql merman-cli"))

    def test_node_builds_and_svg_parity_have_independent_ci_owners(self) -> None:
        workflow = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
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
        self.assertIn("if: needs.ci-plan.outputs.parser_diff == 'true'", svg)
        self.assertLess(svg.index("verify-mermaid-reference"), svg.index("working-directory: tools/mermaid-cli"))
        self.assertLess(svg.index("working-directory: tools/mermaid-cli"), svg.index("compare-all-svgs"))
        self.assertIn("needs: ci-plan", svg)
        self.assertIn('"svg-parity":{"owner":"core"', gate)
        self.assertIn("needs.ci-plan.outputs.svg_parity == 'true'", gate)

    def test_core_sub_lanes_remain_fail_closed_in_pr_gate(self) -> None:
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        core = workflow_job(ci, "build-test")
        shoal = workflow_job(ci, "shoal-stress")
        feature = workflow_job(ci, "feature-contracts")
        theme = workflow_job(ci, "theme-contracts")
        gate = workflow_job(ci, "pr-gate")

        self.assertIn("needs.ci-plan.outputs.host_matrix == 'true'", core)
        for name, output_key, job in (
            ("shoal-stress", "shoal_stress", shoal),
            ("feature-contracts", "feature_matrix", feature),
            ("theme-contracts", "theme_contracts", theme),
        ):
            with self.subTest(job=name):
                self.assertIn("needs: ci-plan", job)
                self.assertIn(f"if: ${{{{ needs.ci-plan.outputs.{output_key} == 'true' }}}}", job)
                self.assertNotIn("needs: build-test", job)
                self.assertNotIn("continue-on-error", job)
                self.assertIn(f"      - {name}\n", gate)
                self.assertIn(
                    f'"{name}":{{"owner":"core","required":${{{{ needs.ci-plan.outputs.{output_key} == \'true\' }}}},"result":"${{{{ needs.{name}.result }}}}"}}',
                    gate,
                )

        # Generated checks retain their materialized DOMPurify/Node bootstrap.
        self.assertIn("verify-generated", core)
        self.assertNotIn("verify-feature-matrix", core)
        self.assertIn("verify-feature-matrix", feature)
        self.assertIn("--test rustdoc_cli", core)
        self.assertIn("Test Rustdoc family subsets", feature)
        self.assertIn("Test representative ASCII public contracts", feature)
        self.assertIn(
            "--features parity-svg,rough-svg,diagram-flowchart,layout-dagre,png,platform-system-font-default --test native_fonts_contract",
            core,
        )
        self.assertIn(
            "--test platform_font_context ${{ runner.os == 'macOS' && '--lib --test fallback_shaping' || "
            "runner.os == 'Windows' && '--lib' || '' }} --run-ignored only",
            core,
        )
        fontconfig = core.split("- name: Test automatic Fontconfig fallback on Linux\n", 1)[1].split("\n      - ", 1)[0]
        self.assertIn("if: runner.os == 'Linux'", fontconfig)
        self.assertIn(
            "-p merman-export --no-default-features --features platform-font-query,png,jpeg,pdf --test linux_fontconfig",
            fontconfig,
        )
        self.assertIn("parity-svg,rough-svg,diagram-flowchart,layout-dagre,png,platform-system-font-query --test native_fonts_contract", fontconfig)
        self.assertIn("test(=fontconfig_availability_controls_automatic_fallback)", fontconfig)
        android_font_query = feature.split("- name: Check Android platform font query compilation\n", 1)[1].split("\n      - ", 1)[0]
        self.assertIn("if: matrix.shard == 3", android_font_query)
        self.assertIn("rustup target add aarch64-linux-android", android_font_query)
        self.assertIn("-p fonttide --all-features --lib --tests --target aarch64-linux-android", android_font_query)
        self.assertIn("-p merman --features platform-font-query --target aarch64-linux-android", android_font_query)
        ios_font_query = core.split("- name: Check iOS platform font query compilation on macOS\n", 1)[1].split("\n      - ", 1)[0]
        self.assertIn("if: runner.os == 'macOS'", ios_font_query)
        self.assertIn("rustup target add aarch64-apple-ios aarch64-apple-ios-sim", ios_font_query)
        self.assertIn("-p fonttide --all-features --lib --tests --target aarch64-apple-ios", ios_font_query)
        self.assertIn("-p fonttide --all-features --lib --tests --target aarch64-apple-ios-sim", ios_font_query)
        self.assertIn("-p merman --features platform-font-query --target aarch64-apple-ios", ios_font_query)
        self.assertIn("verify_v2_presets.py --check-colors", theme)
        self.assertIn("-p merman-theme-contract --test theme_v2", theme)
        self.assertIn("Test native theme consumers", theme)
        self.assertNotIn("Free disk space (Ubuntu)", theme)
        for job in (core, shoal, feature, theme):
            self.assertNotIn("      RUSTFLAGS:", job)
            self.assertNotIn("      CARGO_ENCODED_RUSTFLAGS:", job)

        owners = {name: name == "core" for name in OWNER_NAMES}
        jobs = {
            name: {"owner": "core", "required": True, "result": "success"}
            for name in ("build-test", "shoal-stress", "feature-contracts", "theme-contracts")
        }
        self.assertEqual(evaluate_gate(owners, jobs)["selected"], sorted(jobs))
        for name in ("shoal-stress", "feature-contracts", "theme-contracts"):
            for result in ("failure", "cancelled", "skipped", ""):
                with self.subTest(job=name, result=result):
                    jobs[name]["result"] = result
                    with self.assertRaises(GateError):
                        evaluate_gate(owners, jobs)
                    jobs[name]["result"] = "success"
        # Optional sub-lanes may be skipped when their lane selector is false.
        jobs["feature-contracts"]["required"] = False
        jobs["feature-contracts"]["result"] = "skipped"
        summary = evaluate_gate(owners, jobs)
        self.assertEqual(summary["selected"], ["build-test", "shoal-stress", "theme-contracts"])
        # But a failed optional sub-lane still fails closed.
        jobs["feature-contracts"]["result"] = "failure"
        with self.assertRaises(GateError):
            evaluate_gate(owners, jobs)

    def test_shoal_stress_job_builds_and_audits_the_complete_shoal_corpus(self) -> None:
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        job = workflow_job(ci, "shoal-stress")
        self.assertIn("runs-on: ubuntu-26.04", job)
        steps = dict(step.split("\n", 1) for step in job.split("\n      - name: ")[1:])
        build = steps["Build CLI for the Shoal stress corpus"]
        self.assertEqual(build.split("run: >-\n", 1)[1].split(), [
            "cargo", "build", "--locked", "-p", "merman-cli", "--bin", "merman-cli",
            "--no-default-features", "--features", "all-diagrams,layout-shoal,native-fonts,parity-svg,rough-svg",
        ])
        self.assertNotIn("\n        if:", build)
        audit = steps["Audit the Shoal stress corpus"]
        self.assertIn("id: shoal-stress", audit)
        self.assertEqual(audit.split("run: >-\n", 1)[1].split(), [
            "python3", "-B", "tools/audit/run_shoal_stress_matrix.py",
            "--cli", "target/debug/merman-cli", "--out-dir", '"$RUNNER_TEMP/shoal-stress"',
            "--font-measurement", "deterministic",
        ])
        self.assertNotIn("\n        if:", audit)
        upload = steps["Upload the Shoal stress report"]
        self.assertIn("!cancelled() && (steps.shoal-stress.outcome == 'success' || steps.shoal-stress.outcome == 'failure')", upload)
        self.assertIn("uses: actions/upload-artifact@", upload)
        self.assertIn("path: ${{ runner.temp }}/shoal-stress/report.json", upload)
        self.assertIn("if-no-files-found: error", upload)
        self.assertLess(job.index(build), job.index(audit))
        self.assertLess(job.index(audit), job.index(upload))
        profiles = steps["Test Shoal render profiles and frame replay"]
        self.assertNotIn("\n        if:", profiles)
        self.assertEqual(profiles.split("run: >-\n", 1)[1].split(), [
            "cargo", "nextest", "run", "--profile", "ci", "--locked", "-p", "merman", "--no-default-features",
            "--features", "all-diagrams,layout-shoal,native-compact,svg,parity-svg,rough-svg",
            "--test", "shoal_profiles_matrix", "--cargo-quiet",
        ])

    def test_typst_plugin_crate_tests_use_the_publish_profile(self) -> None:
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        job = workflow_job(ci, "typst-package")
        step = job.split("- name: Test Typst plugin crate\n", 1)[1].split("\n      - ", 1)[0]
        recipes = json.loads((ROOT / "capabilities/artifact-profiles-v2.json").read_text(encoding="utf-8"))
        recipe = next(profile["cargo"] for profile in recipes["profiles"] if profile["id"] == "typst-wasm")
        self.assertIn(f"--features {','.join(recipe['features'])}\n", step)

    def test_parser_differential_has_bounded_reference_and_independent_discovery_owners(self) -> None:
        ci = workflow_job((ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8"), "svg-parity")
        fuzz = (ROOT / ".github/workflows/fuzz.yml").read_text(encoding="utf-8")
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
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        caller = workflow_job(ci, "cli-distribution")
        self.assertIn("needs: ci-plan", caller)
        self.assertIn("run_setup_action: ${{ needs.ci-plan.outputs.github_action == 'true' }}", caller)
        self.assertIn("run_archives: ${{ needs.ci-plan.outputs.cli_archives == 'true' }}", caller)
        self.assertNotIn("native-runtime-owner", caller)
        distribution = (ROOT / ".github/workflows/cli-distribution.yml").read_text(encoding="utf-8")
        setup = workflow_job(distribution, "setup-action")
        self.assertNotIn("needs:", setup)
        self.assertIn("if: ${{ inputs.run_setup_action }}", setup)
        self.assertIn("needs: gnu-archives", workflow_job(distribution, "container"))
        self.assertNotIn("arch-package", distribution)
        self.assertIn("needs.ci-plan.outputs.arch == 'true'", workflow_job(ci, "arch-package"))
        self.assertIn('"arch-package":{"owner":"arch","required":true', workflow_job(ci, "pr-gate"))
        runtime = (ROOT / ".github/workflows/vscode-extension.yml").read_text(encoding="utf-8")
        native = workflow_job(runtime, "cli-profiles")
        self.assertNotIn("unknown-linux-gnu", native)
        gnu = workflow_job(distribution, "gnu-archives")
        self.assertIn("if: ${{ inputs.run_archives }}", gnu)
        self.assertIn('"os":"ubuntu-24.04","target":"x86_64-unknown-linux-gnu"', gnu)
        self.assertIn('"os":"ubuntu-24.04-arm","target":"aarch64-unknown-linux-gnu"', gnu)
        self.assertIn("inputs.all_targets", gnu)
        self.assertIn("all_targets: ${{ github.event_name != 'pull_request' && github.event_name != 'merge_group' }}", caller)
        self.assertIn("scripts/linux_binary_compatibility.py", gnu)
        self.assertIn("--execute", gnu)
        self.assertIn('tar -xJOf "target/distrib/merman-cli-$TARGET.tar.xz"', gnu)
        self.assertIn('MERMAN_TEST_FONT_INVENTORY_CLI_BIN="$cli" cargo nextest run --locked', gnu)
        self.assertNotIn("--cargo-profile dist", gnu)
        self.assertLess(gnu.index("scripts/verify_cli_release_archive.py"),
                        gnu.index("MERMAN_TEST_FONT_INVENTORY_CLI_BIN"))

    def test_packaging_selectors_match_gate_requirements_and_fuzz_compile_stays_required(self) -> None:
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        gate = workflow_job(ci, "pr-gate")
        plan = workflow_job(ci, "ci-plan")
        packaging_selectors = {
            "nix-cli-package": "needs.ci-plan.outputs.nix_package == 'true'",
            "cli-distribution": "needs.ci-plan.outputs.cli_archives == 'true' || needs.ci-plan.outputs.github_action == 'true'",
        }
        for name, selector in packaging_selectors.items():
            with self.subTest(job=name):
                self.assertIn(f"if: ${{{{ {selector} }}}}", workflow_job(ci, name))
                self.assertIn(f"      - {name}\n", gate)
                self.assertIn(f'"{name}":{{"owner":"cli","required":${{{{ {selector} }}}}', gate)
        for lane in ("nix_package", "cli_archives", "fuzz_runtime"):
            self.assertIn(f"{lane}: ${{{{ steps.plan.outputs.{lane} }}}}", plan)

        fuzz_caller = workflow_job(ci, "fuzz-owner")
        self.assertIn("if: ${{ needs.ci-plan.outputs.fuzz == 'true' }}", fuzz_caller)
        self.assertIn("run_runtime: ${{ needs.ci-plan.outputs.fuzz_runtime == 'true' }}", fuzz_caller)
        self.assertIn('"fuzz-owner":{"owner":"fuzz","required":true', gate)
        fuzz = (ROOT / ".github/workflows/fuzz.yml").read_text(encoding="utf-8")
        for name in ("resolve-fuzz-plan", "libfuzzer"):
            self.assertIn("if: ${{ !inputs.ci_only || inputs.run_runtime }}", workflow_job(fuzz, name))
        coverage = workflow_job(fuzz, "fuzz-coverage")
        self.assertNotIn("inputs.run_runtime", coverage)
        self.assertNotIn("needs:", coverage)
        self.assertIn("--locked --no-default-features --all-features --all-targets", coverage)

        owners = {name: name in {"cli", "fuzz"} for name in OWNER_NAMES}
        jobs = {
            "cli-contracts": {"owner": "cli", "required": True, "result": "success"},
            "nix-cli-package": {"owner": "cli", "required": False, "result": "skipped"},
            "cli-distribution": {"owner": "cli", "required": False, "result": "skipped"},
            "fuzz-owner": {"owner": "fuzz", "required": True, "result": "success"},
        }
        self.assertEqual(evaluate_gate(owners, jobs)["selected"], ["cli-contracts", "fuzz-owner"])
        for name in packaging_selectors:
            with self.subTest(required_job=name):
                jobs[name]["required"] = True
                with self.assertRaisesRegex(GateError, f"{name} ended with skipped"):
                    evaluate_gate(owners, jobs)
                jobs[name]["required"] = False
        jobs["fuzz-owner"]["result"] = "failure"
        with self.assertRaisesRegex(GateError, "fuzz-owner ended with failure"):
            evaluate_gate(owners, jobs)

    def test_diff_scoped_pushes_keep_independent_concurrency_groups(self) -> None:
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        self.assertIn("  push:\n    branches:\n      - main\n      - master\n", ci)
        for name in ("ci", "fuzz", "npm-audit", "pages", "security-audit", "vscode-extension"):
            with self.subTest(workflow=name):
                workflow = (ROOT / ".github/workflows" / f"{name}.yml").read_text(encoding="utf-8")
                concurrency = workflow.split("\nconcurrency:\n", 1)[1].split("\n\n", 1)[0]
                self.assertEqual(concurrency, (
                    "  group: >-\n"
                    f"    {name}-" "${{ github.workflow }}-${{ github.event_name }}-${{\n"
                    "      github.event_name == 'push' && github.sha ||\n"
                    "      (github.event_name == 'schedule' || github.event_name == 'workflow_dispatch') && github.run_id ||\n"
                    "      github.ref }}\n"
                    "  cancel-in-progress: ${{ github.event_name == 'pull_request' || github.event_name == 'merge_group' }}"
                ))

    def test_native_runtime_routes_preserve_each_selected_owner(self) -> None:
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        runtime = workflow_job(ci, "native-runtime-owner")
        full_platforms = "github.event_name != 'pull_request' && github.event_name != 'merge_group'"
        self.assertIn(
            "needs.ci-plan.outputs.vscode == 'true' ||\n"
            f"          (needs.ci-plan.outputs.cli == 'true' && {full_platforms})",
            runtime,
        )
        self.assertIn("source_sha: ${{ github.sha }}", runtime)
        self.assertIn("check_cli_profiles: ${{ needs.ci-plan.outputs.cli == 'true' }}", runtime)
        self.assertIn("package_vscode: ${{ needs.ci-plan.outputs.vscode == 'true' }}", runtime)
        self.assertIn(f"all_platforms: ${{{{ {full_platforms} }}}}", runtime)
        self.assertNotIn("  cli-artifact-profiles:", ci)
        self.assertNotIn("  vscode-owner:", ci)
        gate = workflow_job(ci, "pr-gate")
        for owner, required in (("cli", f"${{{{ {full_platforms} }}}}"), ("vscode", "true")):
            self.assertIn(
                f'"native-runtime-{owner}":{{"owner":"{owner}","required":{required},"result":"${{{{ needs.native-runtime-owner.result }}}}"}}',
                gate,
            )
        self.assertIn('"cli-contracts":{"owner":"cli","required":true', gate)

        for all_platforms in (False, True):
            for cli, vscode in ((False, False), (True, False), (False, True), (True, True)):
                with self.subTest(cli=cli, vscode=vscode, all_platforms=all_platforms):
                    owners = {name: False for name in OWNER_NAMES}
                    owners.update(cli=cli, vscode=vscode)
                    calls_runtime = vscode or (cli and all_platforms)
                    runtime_result = "success" if calls_runtime else "skipped"
                    jobs = {
                        "cli-contracts": {"owner": "cli", "required": True,
                                          "result": "success" if cli else "skipped"},
                        "native-runtime-cli": {"owner": "cli", "required": all_platforms,
                                               "result": runtime_result},
                        "native-runtime-vscode": {"owner": "vscode", "required": True,
                                                  "result": runtime_result},
                    }
                    selected = [name for name, active in (
                        ("cli-contracts", cli),
                        ("native-runtime-cli", cli and all_platforms),
                        ("native-runtime-vscode", vscode),
                    ) if active]
                    self.assertEqual(evaluate_gate(owners, jobs)["selected"], selected)
                    for name in selected:
                        for outcome in ("failure", "cancelled", "skipped", ""):
                            failing = {**jobs, name: {**jobs[name], "result": outcome}}
                            with self.assertRaises(GateError):
                                evaluate_gate(owners, failing)

    def test_ordinary_host_runs_keep_focused_regressions_and_weekly_full_tests(self) -> None:
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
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
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        job = workflow_job(ci, "build-test")
        reclaim_name = "Reclaim completed macOS workspace build artifacts"
        reclaim = job.split(f"- name: {reclaim_name}\n", 1)[1].split("\n      - ", 1)[0]
        self.assertIn(
            "if: runner.os == 'macOS' && (github.event_name == 'schedule' || github.event_name == 'workflow_dispatch')",
            reclaim,
        )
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
        workflow = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        job = workflow_job(workflow, "feature-contracts")
        self.assertIn("runs-on: ubuntu-26.04", job)
        self.assertIn(
            "cargo test --locked -p merman-core --no-default-features --features diagram-flowchart,diagram-sequence,diagram-state --doc",
            job,
        )

    def test_linux_font_query_owners_install_dependencies_before_checks(self) -> None:
        workflow = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        for owner, setup_name, command in (
            (
                "cli-contracts",
                "Install CLI build dependencies and asset validators",
                "cargo clippy --locked -p merman-cli --all-targets --all-features --no-deps -- -D warnings",
            ),
            (
                "build-test",
                "Install Linux font build dependencies and test fonts",
                "cargo nextest run --profile ci --locked -p merman-export --no-default-features --features platform-font-query,png,jpeg,pdf --cargo-quiet",
            ),
            (
                "shoal-stress",
                "Install Linux font dependencies and test fonts",
                "cargo build --locked -p merman-cli --bin merman-cli",
            ),
            (
                "feature-contracts",
                "Install Linux font dependencies and test fonts",
                "cargo run --locked -p xtask -- verify-feature-matrix",
            ),
            (
                "theme-contracts",
                "Install Linux font dependencies and test fonts",
                "cargo nextest run --profile ci --locked -p merman \\",
            ),
        ):
            with self.subTest(owner=owner):
                job = workflow_job(workflow, owner)
                setup = job.split(f"- name: {setup_name}\n", 1)[1].split("\n      - ", 1)[0]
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
                    self.assertTrue({"fonts-dejavu-core", "fonts-noto-cjk"}.issubset(packages))

    def test_wave2_build_test_feature_svg_and_node_optimizations(self) -> None:
        workflow = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        build_test = workflow_job(workflow, "build-test")
        feature = workflow_job(workflow, "feature-contracts")
        svg = workflow_job(workflow, "svg-parity")
        node = workflow_job(workflow, "node-contracts")

        self.assertNotIn("aarch64-linux-android", build_test)
        self.assertNotIn("wasm32-unknown-unknown", build_test)
        self.assertIn("STRICT_FEATURE_MATRIX: ${{ github.event_name == 'schedule' || (github.event_name == 'workflow_dispatch' && (inputs.all_owners || false)) }}", feature)
        self.assertIn("rustup target add aarch64-linux-android wasm32-unknown-unknown wasm32-wasip1", feature)
        self.assertIn("rustup target add wasm32-unknown-unknown", feature)
        self.assertIn('cargo run --locked -p xtask -- verify-feature-matrix --strict --shard "${FEATURE_MATRIX_SHARD}/4"', feature)
        self.assertIn("FEATURE_MATRIX_SHARD: ${{ matrix.shard }}", feature)
        self.assertIn("shard: [1, 2, 3, 4]", feature)
        self.assertIn("shared-key: ci-linux-core-dev", feature)
        self.assertNotIn("docker image prune", build_test)
        self.assertNotIn("docker image prune", feature)

        self.assertIn("cargo build --locked --release -p xtask --features render-parity", svg)
        self.assertIn("target/release/xtask verify-mermaid-reference", svg)
        self.assertIn("target/release/xtask compare-all-svgs", svg)
        self.assertNotIn("cargo run --locked --release -p xtask", svg)
        self.assertIn("path: ~/.cache/ms-playwright", svg)

        self.assertIn("tool: wasm-pack@0.15.1", node)
        self.assertNotIn("cargo install wasm-pack", node)
        self.assertIn("-v \"$HOME/.cargo/registry:/usr/local/cargo/registry\"", node)
        self.assertIn("-v \"$HOME/.cargo/git:/usr/local/cargo/git\"", node)

    def test_shared_rust_cache_pools_are_warmed_by_one_main_writer(self) -> None:
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        self.assertNotIn("mozilla-actions/sccache-action", ci)
        self.assertNotIn("SCCACHE_GHA_ENABLED", ci)
        self.assertNotIn("RUSTC_WRAPPER: sccache", ci)
        for job_name, pool in {
            "cli-contracts": "ci-linux-core-dev",
            "build-test": "${{ matrix.parity && 'ci-linux-core-dev' || 'ci-build-test-host' }}",
            "shoal-stress": "ci-linux-core-dev",
            "feature-contracts": "ci-linux-core-dev",
            "theme-contracts": "ci-linux-core-dev",
            "svg-parity": "ci-linux-core-release",
            "python-uniffi-wheel": "ci-linux-native-sdk",
            "c-ffi-example": "ci-linux-native-sdk",
        }.items():
            with self.subTest(job=job_name):
                job = workflow_job(ci, job_name)
                self.assert_dependency_target_cache(job, pool, "save-if: false")
                if job_name not in {"python-uniffi-wheel", "c-ffi-example"}:
                    self.assertIn("link-arg=-fuse-ld=lld", job)
                    self.assertIn(LLD_FLAGS, job)
                    self.assertRegex(job, r"apt-get install [^\n]+\blld\b")
                    self.assertNotIn("\n      RUSTFLAGS:", job)
                else:
                    self.assertNotIn(LLD_FLAGS, job)

        build_test = workflow_job(ci, "build-test")
        shoal_stress = workflow_job(ci, "shoal-stress")
        self.assertIn("- name: Prune non-pinned Rust toolchains for deterministic cache keys\n        if: runner.os != 'Linux'", build_test)
        self.assertLess(
            build_test.index("Prune non-pinned Rust toolchains for deterministic cache keys"),
            build_test.index("- name: Rust cache"),
        )
        self.assertNotIn("Prune non-pinned Rust toolchains", shoal_stress)
        self.assertIn("- name: Select lld for Linux host builds\n        if: runner.os == 'Linux'", build_test)
        self.assertLess(build_test.index(f"{LLD_FLAGS}="), build_test.index("- name: Rust cache"))
        self.assertIn("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS=-C linker=rust-lld -C linker-flavor=lld-link", build_test)
        self.assertLess(
            build_test.index("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="),
            build_test.index("- name: Rust cache"),
        )

        cli_contracts = workflow_job(ci, "cli-contracts")
        self.assertIn("shard: [1, 2]", cli_contracts)
        self.assertIn('verify_cli_process_matrix.py --locked --shard "${{ matrix.shard }}/2" --nextest-profile ci', cli_contracts)

        nix = workflow_job(ci, "nix-cli-package")
        self.assertIn("nix-community/cache-nix-action@v7.0.2", nix)
        self.assertIn("gc-max-store-size: 2G", nix)
        self.assertIn("save: ${{ github.ref == 'refs/heads/main' }}", nix)

        update_caches = (ROOT / ".github/workflows/update-caches.yml").read_text(encoding="utf-8")
        self.assertIn("contents: read", update_caches)
        self.assertIn("cancel-in-progress: false", update_caches)
        self.assertIn("if: github.ref == 'refs/heads/main'", update_caches)
        self.assert_dependency_target_cache(update_caches, "${{ matrix.pool }}", MAIN_CACHE_SAVE)
        for os_name, pool, lld in (
            ("ubuntu-26.04", "ci-linux-core-dev", "true"),
            ("ubuntu-26.04", "ci-linux-core-release", "true"),
            ("ubuntu-26.04", "ci-linux-native-sdk", "false"),
            ("ubuntu-26.04", "ci-typst-wasm", "false"),
            ("macos-26", "ci-build-test-host", "false"),
            ("windows-2025", "ci-build-test-host", "false"),
        ):
            self.assertIn(f"os: {os_name}\n            pool: {pool}\n            lld: {lld}", update_caches)
        self.assertIn("- name: Install Linux core linker and font build dependencies\n        if: matrix.lld", update_caches)
        self.assertIn(f"{LLD_FLAGS}=-C link-arg=-fuse-ld=lld", update_caches)
        self.assertLess(update_caches.index(f"{LLD_FLAGS}="), update_caches.index("- name: Rust cache"))
        self.assertIn("libfontconfig1-dev lld pkg-config", update_caches)
        self.assertIn("persist-credentials: false", update_caches)
        self.assertNotIn("--all-features", update_caches)
        self.assertIn("cargo test --lib --no-run --locked", update_caches)
        self.assertIn("cargo build --locked --release -p xtask --features render-parity", update_caches)
        self.assertIn("artifact_profile_recipe.py c-abi-native --build --locked", update_caches)
        self.assertIn("artifact_profile_recipe.py python-uniffi-native --build --locked", update_caches)
        self.assertIn("--target-triple x86_64-unknown-linux-gnu", update_caches)
        self.assertIn("artifact_profile_recipe.py typst-wasm --build --locked", update_caches)
        self.assertIn("CARGO_TARGET_DIR: target/wasm-build", update_caches)
        self.assertIn("--target-triple wasm32-unknown-unknown", update_caches)
        self.assertIn("'ci-typst-wasm' && '. -> target/wasm-build'", update_caches)
        self.assertIn("cargo check --workspace --all-targets --locked --features dugong-graphlib/json,merman/layout-mermaid-legacy,merman/compat-json,xtask/render-parity,merman-cli/network-icons", update_caches)
        self.assertIn("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS=-C linker=rust-lld -C linker-flavor=lld-link", update_caches)
        self.assertIn("gh cache delete", update_caches)

    def assert_dependency_target_cache(self, job: str, pool: str, save: str) -> None:
        for setting in (
            RUST_CACHE, f"shared-key: {pool}", save, "cache-targets: true",
            "cache-workspace-crates: false", "cache-bin: false", "cache-on-failure: false",
        ):
            self.assertIn(setting, job)

    def test_specialized_dependency_caches_preserve_their_toolchain_boundaries(self) -> None:
        for workflow, name, pool in (
            ("ci.yml", "typst-package", "ci-typst-wasm"),
            ("ci.yml", "typst-package-compat", "ci-typst-wasm"),
            ("ci.yml", "android-instrumentation", "ci-android-instrumentation"),
            ("ci.yml", "apple-uniffi-smoke", "ci-apple-uniffi-smoke"),
            ("cli-distribution.yml", "gnu-archives", "cli-distribution-${{ matrix.target }}"),
            ("fuzz.yml", "fuzz-coverage", "fuzz-coverage"),
            ("security-audit.yml", "cargo-dependency-policy", "security-audit"),
        ):
            with self.subTest(job=name):
                text = (ROOT / ".github/workflows" / workflow).read_text(encoding="utf-8")
                job = workflow_job(text, name)
                if pool == "ci-typst-wasm":
                    self.assert_dependency_target_cache(job, pool, "save-if: false")
                    self.assertIn("workspaces: . -> target/wasm-build", job)
                else:
                    self.assert_dependency_target_cache(job, pool, MAIN_CACHE_SAVE)
                self.assertNotIn(LLD_FLAGS, job)
                if name == "fuzz-coverage":
                    self.assertIn("workspaces: fuzz -> target\n", job)
                    self.assertIn("RUSTUP_TOOLCHAIN: ${{ env.FUZZ_NIGHTLY }}", job)
                if name == "android-instrumentation":
                    self.assertIn("env-vars: CARGO CC CFLAGS CXX CMAKE RUST ANDROID_NDK_VERSION", job)

    def test_companion_workflows_keep_existing_cache_and_owner_boundaries(self) -> None:
        grammar = (ROOT / ".github/workflows/tree-sitter-mermaid.yml").read_text(encoding="utf-8")
        self.assertIn("  linux:\n", grammar)
        self.assertNotIn("  native:\n", grammar)
        self.assertNotIn("  wasm:\n", grammar)
        self.assertNotIn("  packages:\n", grammar)
        self.assertNotIn("--build-jobs 1", grammar)
        self.assertNotIn("mozilla-actions/sccache-action", grammar)
        self.assertIn("save-if: ${{ github.ref == 'refs/heads/main' }}", grammar)

        vscode = (ROOT / ".github/workflows/vscode-extension.yml").read_text(encoding="utf-8")
        self.assertIn("MERMAN_VSCODE_SKIP_BUILD:", vscode)
        self.assertIn("tools/vscode-extension/.vscode-test", vscode)
        self.assertNotIn("mozilla-actions/sccache-action", vscode)
        self.assertIn("save-if: ${{ github.ref == 'refs/heads/main' }}", vscode)

    def test_wave4_apple_and_android_pr_fast_lanes_and_read_only_pr_cache(self) -> None:
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        apple = workflow_job(ci, "apple-uniffi-smoke")
        android = workflow_job(ci, "android-instrumentation")

        self.assertIn("aarch64-apple-darwin,aarch64-apple-ios-sim", apple)
        self.assertIn("aarch64-apple-ios,aarch64-apple-ios-sim,x86_64-apple-ios,aarch64-apple-darwin,x86_64-apple-darwin", apple)
        self.assertIn("bash scripts/build-apple-xcframework.sh --smoke-slices", apple)
        self.assertIn(". -> target/binding-generator", apple)
        self.assertIn("--cached-projection", apple)
        self.assertIn("scripts/apple_package.py --allow-smoke-slices", apple)
        self.assertIn("--simulator --skip-device-build", apple)
        self.assertIn("--simulator --compare-original", apple)

        self.assertIn("'x86_64-linux-android'", android)
        self.assertIn("'aarch64-linux-android,x86_64-linux-android'", android)
        self.assertIn("--only-android-instrumentation-smoke --android-targets x86_64-linux-android", android)

    def test_no_deprecated_runner_labels_remain_in_workflows(self) -> None:
        deprecated = (
            "macos-14",
            "macos-15",
            "macos-15-intel",
            "ubuntu-22.04",
            "ubuntu-22.04-arm",
            "windows-2025-vs2026",
            "windows-11-vs2026-arm",
        )
        for path in sorted((ROOT / ".github/workflows").glob("*.yml")):
            text = path.read_text(encoding="utf-8")
            for label in deprecated:
                with self.subTest(workflow=path.name, label=label):
                    self.assertNotIn(label, text)
        actionlint_cfg = (ROOT / ".github/actionlint.yaml").read_text(encoding="utf-8")
        for label in ("macos-26", "macos-26-intel", "ubuntu-26.04", "ubuntu-26.04-arm"):
            self.assertIn(f"- {label}", actionlint_cfg)

    def test_all_host_jobs_declare_explicit_timeout_minutes(self) -> None:
        missing: list[str] = []
        for path in sorted((ROOT / ".github/workflows").glob("*.yml")):
            lines = path.read_text(encoding="utf-8").splitlines()
            in_jobs = False
            current_job: str | None = None
            has_runs_on = False
            has_timeout = False

            def flush() -> None:
                if current_job and has_runs_on and not has_timeout:
                    missing.append(f"{path.name}:{current_job}")

            for line in lines:
                if re.match(r"^jobs:\s*$", line):
                    in_jobs = True
                    continue
                if in_jobs and re.match(r"^\S", line):
                    flush()
                    in_jobs = False
                    current_job = None
                    continue
                if not in_jobs:
                    continue
                match = re.match(r"^  ([A-Za-z0-9_-]+):\s*$", line)
                if match:
                    flush()
                    current_job = match.group(1)
                    has_runs_on = False
                    has_timeout = False
                elif current_job:
                    if re.match(r"^    runs-on:", line):
                        has_runs_on = True
                    elif re.match(r"^    timeout-minutes:", line):
                        has_timeout = True
            flush()
        self.assertEqual(missing, [], f"Host jobs missing explicit timeout-minutes: {missing}")

    def test_typst_downloads_verify_sha256_before_extraction(self) -> None:
        for workflow_name, job_name in (
            ("ci.yml", "typst-package"),
            ("ci.yml", "typst-package-compat"),
            ("release-crates.yml", "typst-owner-preflight"),
        ):
            with self.subTest(workflow=workflow_name, job=job_name):
                job = workflow_job((ROOT / ".github/workflows" / workflow_name).read_text(encoding="utf-8"), job_name)
                self.assertIn("sha256sum -c -", job)
                self.assertLess(job.index("sha256sum -c -"), job.index("tar -xJf"))

    def test_apt_update_steps_prune_microsoft_sources_and_retry(self) -> None:
        for path in sorted((ROOT / ".github/workflows").glob("*.yml")):
            text = path.read_text(encoding="utf-8")
            if "apt-get update --error-on=any" not in text:
                continue
            with self.subTest(workflow=path.name):
                self.assertIn("packages.microsoft.com", text)
                self.assertIn("for attempt in 1 2 3; do sudo apt-get update --error-on=any && break;", text)

    def test_vscode_test_electron_cache_keys_include_target_and_version(self) -> None:
        expected_key = (
            "key: vscode-test-electron-${{ matrix.target }}-"
            "${{ hashFiles('tools/vscode-extension/package-lock.json', "
            "'tools/vscode-extension/scripts/vscode-test-version.mjs') }}"
        )
        for workflow_name in ("vscode-extension.yml", "release-preflight.yml"):
            with self.subTest(workflow=workflow_name):
                text = (ROOT / ".github/workflows" / workflow_name).read_text(encoding="utf-8")
                self.assertIn(expected_key, text)

    def test_scheduled_performance_lanes_use_weekly_measured_base(self) -> None:
        perf = (ROOT / ".github/workflows/performance.yml").read_text(encoding="utf-8")
        measurement = workflow_job(perf, "measurement")
        self.assertIn('sha="${MEASURED_BASE:?Scheduled workload baseline selection failed}"', measurement)
        self.assertNotIn("git rev-parse HEAD^", measurement)


if __name__ == "__main__":
    unittest.main()
