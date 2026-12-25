#!/usr/bin/env python3
"""Regression contracts for the Web artifact and Playground CI consumers."""

from __future__ import annotations

import json
from pathlib import Path
import unittest

try:
    from scripts import ci_plan
    from scripts.test_release_workflow_security import workflow_job
except ModuleNotFoundError:
    import ci_plan
    from test_release_workflow_security import workflow_job


ROOT = Path(__file__).resolve().parents[1]
PAGES = ROOT / ".github" / "workflows" / "pages.yml"
PAGES_DEPLOY = PAGES.with_name("pages-deploy.yml")


class PagesWorkflowTests(unittest.TestCase):
    def test_push_planner_uses_the_deployment_path_filter(self) -> None:
        deployment = PAGES_DEPLOY.read_text(encoding="utf-8")
        push = deployment.split("\n  push:\n", 1)[1].split("\n  workflow_dispatch:", 1)[0]
        branches, paths = push.split("\n    paths:\n", 1)
        self.assertIn("      - main", branches.splitlines())
        self.assertCountEqual(
            [json.loads(line.removeprefix("      - ")) for line in paths.splitlines()],
            [
                *ci_plan._PAGES_DEPLOY_WORKFLOWS,
                *ci_plan._PAGES_DEPLOY_FILES,
                *(f"{directory}**" for directory in ci_plan._PAGES_DEPLOY_DIRECTORIES),
                f"{ci_plan._PAGES_DEPLOY_LICENSE_PREFIX}*",
            ],
        )

    def test_push_matching_uses_exact_files_and_anchored_prefixes(self) -> None:
        for path, matched in (
            ("LICENSE-APACHE", True),
            ("LICENSE-source/file.md", False),
            ("docs/LICENSE-APACHE", False),
            ("crates/example/src/lib.rs", True),
            ("crates-example/src/lib.rs", False),
            ("distribution/tree-sitter-mermaid/queries/portable/highlights.scm", True),
            ("distribution/tree-sitter-mermaid/queries/portable/tags.scm", False),
        ):
            with self.subTest(path=path):
                self.assertEqual(ci_plan._pages_deploy_matches([ci_plan.Change("M", (path,))]), matched)

    def test_push_matching_keeps_ci_web_if_either_pages_workflow_changes(self) -> None:
        matching = ci_plan.Change("M", ("crates/merman-core/src/lib.rs",))
        for workflow in ("pages-deploy.yml", "pages.yml"):
            for status in ("A", "M", "D", "T"):
                with self.subTest(workflow=workflow, status=status):
                    self.assertFalse(ci_plan._pages_deploy_matches([
                        matching,
                        ci_plan.Change(status, (f".github/workflows/{workflow}",)),
                    ]))

    def test_only_push_uses_pages_deduplication_and_web_stays_in_the_same_run_gate(self) -> None:
        ci = PAGES.with_name("ci.yml").read_text(encoding="utf-8")
        planner = workflow_job(ci, "ci-plan")
        push = planner.split("\n            push)\n", 1)[1].split(";;", 1)[0]
        self.assertIn("PUSH_BASE_SHA: ${{ github.event.before }}", planner)
        self.assertIn("PUSH_HEAD_SHA: ${{ github.sha }}", planner)
        self.assertIn('base="$PUSH_BASE_SHA"', push)
        self.assertIn('head="$PUSH_HEAD_SHA"', push)
        self.assertIn('extra=(--push-event "${GITHUB_EVENT_PATH:-}")', push)
        self.assertEqual(planner.count("--push-event"), 1)
        for selector in ("web", "owners"):
            self.assertIn(f"{selector}: ${{{{ steps.plan.outputs.{selector} }}}}", planner)

        web = workflow_job(ci, "web-owner")
        self.assertIn("needs: ci-plan", web)
        self.assertIn("if: ${{ needs.ci-plan.outputs.web == 'true' }}", web)
        self.assertIn("uses: ./.github/workflows/pages.yml", web)
        self.assertIn("ci_only: true", web)
        gate = workflow_job(ci, "pr-gate")
        self.assertIn("      - web-owner\n", gate)
        self.assertIn(
            '"web-owner":{"owner":"web","required":true,"result":"${{ needs.web-owner.result }}"}',
            gate,
        )

    def test_web_and_size_tool_builds_can_start_in_parallel(self) -> None:
        text = PAGES.read_text(encoding="utf-8")
        web = workflow_job(text, "web-package")
        tools = workflow_job(text, "size-tool")
        for job in (web, tools):
            self.assertNotIn("needs:", job)
            self.assertIn("cache-targets: true", job)
            self.assertIn("save-if: ${{ github.ref == 'refs/heads/main' }}", job)
            self.assertIn("cache-on-failure: false", job)
            self.assertNotIn("mozilla-actions/sccache-action@", job)
            self.assertNotIn("SCCACHE_GHA_ENABLED", job)
            self.assertNotIn("RUSTC_WRAPPER: sccache", job)
        self.assertIn("shared-key: pages-web-wasm", web)
        self.assertIn("shared-key: pages-web-size-tool", tools)
        self.assertIn("CARGO_INCREMENTAL: '0'", tools)
        self.assertIn("CARGO_PROFILE_RELEASE_DEBUG: '0'", tools)
        self.assertIn("cargo build --locked --release -p xtask", tools)
        self.assertIn("path: target/release/xtask", tools)
        self.assertNotIn("path: target/\n", tools)

    def test_browser_and_size_report_consume_the_single_web_build(self) -> None:
        text = PAGES.read_text(encoding="utf-8")
        web = workflow_job(text, "web-package")
        browser = workflow_job(text, "build")
        report = workflow_job(text, "size-report")
        self.assertEqual(text.count("npm run build --prefix platforms/web"), 1)
        self.assertIn("npm run smoke --prefix platforms/web", web)
        shoal_build = "npm run build:wasm:full --prefix platforms/web -- --local-shoal"
        self.assertEqual(text.count(shoal_build), 1)
        self.assertLess(web.index("npm run smoke"), web.index(shoal_build))
        self.assertLess(web.index(shoal_build), web.index("actions/upload-artifact@"))
        self.assertIn("platforms/web/packages", web)
        self.assertIn("platforms/web/pkg", web)
        self.assertIn("platforms/web/dist", web)
        self.assertIn("if-no-files-found: error", web)
        self.assertIn("needs: web-package", browser)
        self.assertNotIn("size-report", browser)
        self.assertIn("needs: [web-package, size-tool]", report)
        for job in (browser, report):
            self.assertIn("uses: actions/download-artifact@v8.0.2", job)
            self.assertIn("artifact-ids: ${{ needs.web-package.outputs.artifact_id }}", job)
            self.assertIn("path: platforms/web", job)
            self.assertNotIn("build:wasm", job)
        self.assertIn("chmod +x target/release/xtask", report)
        self.assertIn("target/release/xtask wasm-size-matrix", report)
        self.assertIn("--surface web", report)
        self.assertIn("--web-package-root platforms/web/packages", report)
        self.assertNotIn("--budget-file", report)
        self.assertIn("tool: wasm-tools@1.263.0", report)

    def test_web_build_and_playground_provenance_use_the_same_wasm_pack(self) -> None:
        text = PAGES.read_text(encoding="utf-8")
        installer_refs = []
        for job in ("web-package", "build"):
            with self.subTest(job=job):
                steps = workflow_job(text, job).split("\n      - name: ")
                install = next(step for step in steps if step.startswith("Install wasm-pack\n"))
                installer = next(line.strip() for line in install.splitlines() if "uses: " in line)
                ref = installer.split(" #", 1)[0]
                self.assertRegex(ref, r"^uses: taiki-e/install-action@[0-9a-f]{40}$")
                installer_refs.append(ref)
                self.assertIn("tool: wasm-pack@0.15.1", install)
        self.assertEqual(len(set(installer_refs)), 1)
        self.assertNotIn("cargo install wasm-pack", text)

    def test_playground_assembles_shoal_after_qualifying_standard_packages(self) -> None:
        text = PAGES.read_text(encoding="utf-8")
        assembly = "npm run assemble:shoal --prefix playground"
        prepare = "npm run prepare:browser-runtime:shoal --prefix playground"
        self.assertEqual(text.count(assembly), 1)
        browser = workflow_job(text, "build")
        self.assertLess(browser.index("installed-browser-consumer.mjs"), browser.index(assembly))
        self.assertLess(browser.index(assembly), browser.index(prepare))
        self.assertLess(browser.index(prepare), browser.index("npm run build:prepared"))

    def test_web_ci_and_release_report_sizes_without_byte_ceilings(self) -> None:
        for workflow in ("pages.yml", "release-web.yml", "release-preflight.yml"):
            with self.subTest(workflow=workflow):
                text = (PAGES.parent / workflow).read_text(encoding="utf-8")
                report = text.split("      - name: Report final Web package WASM sizes\n", 1)[1]
                report = report.split("\n      - name:", 1)[0]
                self.assertIn("wasm-size-matrix", report)
                self.assertIn("--web-package-root platforms/web/packages", report)
                self.assertNotIn("--budget-file", report)
        budgets = json.loads((ROOT / "docs/release/WASM_SIZE_BUDGETS.json").read_text(encoding="utf-8"))
        self.assertEqual(set(budgets["artifact_profiles"]), {"typst-wasm"})

    def test_browser_consumer_installs_the_web_checker_dependencies(self) -> None:
        text = PAGES.read_text(encoding="utf-8")
        browser = workflow_job(text, "build")
        self.assertIn("platforms/web/package-lock.json", browser)
        self.assertIn("npm ci --prefix platforms/web", browser)
        self.assertLess(
            browser.index("npm ci --prefix platforms/web"),
            browser.index("npm run test:browser:chromium:desktop:built"),
        )

    def test_playwright_browser_cache_is_ci_only_and_keyed_by_the_browser_lock(self) -> None:
        browser = workflow_job(PAGES.read_text(encoding="utf-8"), "build")
        cache_name = "- name: Cache Playwright browsers (CI)\n"
        cache = browser.split(cache_name, 1)[1].split("\n      - ", 1)[0]
        self.assertIn("if: inputs.ci_only == true", cache)
        self.assertIn("path: ~/.cache/ms-playwright", cache)
        self.assertIn("hashFiles('playground/tests/package-lock.json')", cache)
        self.assertLess(browser.index(cache_name), browser.index("- name: Install playground browsers"))

    def test_partial_reruns_download_the_successful_producers_artifact_ids(self) -> None:
        text = PAGES.read_text(encoding="utf-8")
        for producer in ("web-package", "size-tool"):
            job = workflow_job(text, producer)
            self.assertIn("artifact_id: ${{ steps.upload.outputs.artifact-id }}", job)
            self.assertIn("id: upload", job)
            self.assertIn("${{ github.run_attempt }}", job)
        for consumer in ("size-report", "build"):
            job = workflow_job(text, consumer)
            self.assertIn("artifact-ids: ${{ needs.web-package.outputs.artifact_id }}", job)
            self.assertNotIn("name: pages-web-package-${{ github.run_attempt }}", job)
        self.assertIn("artifact-ids: ${{ needs.size-tool.outputs.artifact_id }}", workflow_job(text, "size-report"))

    def test_browser_checks_and_deployment_wait_for_owner_success(self) -> None:
        text = PAGES.read_text(encoding="utf-8")
        browser = workflow_job(text, "build")
        for command in (
            "npm run prepare:browser-runtime:shoal --prefix playground",
            "npm run test:prepared --prefix playground",
            "npm run lint --prefix playground",
            "npm run build:prepared --prefix playground",
            "npm run test:browser:smoke:non-chromium:built --prefix playground",
            "npm run test:browser:chromium:desktop:built --prefix playground",
        ):
            self.assertIn(command, browser)
            self.assertLess(browser.index(command), browser.index("actions/upload-pages-artifact@"))
        self.assertIn("targets: wasm32-unknown-unknown", browser)
        self.assertIn("if: failure()", browser)
        self.assertIn("playground/playwright-report", browser)
        self.assertIn("playground/test-results", browser)
        self.assertRegex(browser, r"uses: actions/upload-pages-artifact@v5\.\d+\.\d+")
        self.assertIn("path: playground/dist", browser)
        self.assertNotIn("continue-on-error:", text)
        tools = workflow_job(text, "size-tool")
        for command in (
            "verify-mermaid-reference",
            "verify-capability-surface",
            "verify-editor-language-contract",
            "verify-text-measurement-protocol",
            "verify-web-diagram-catalog",
            "verify-resource-contract",
            "verify-playground-example-catalog",
        ):
            self.assertIn(f"target/release/xtask {command}", tools)
        self.assertIn('node-version: "26.13.0"', tools)
        self.assertIn("if: github.event_name != 'pull_request' && inputs.ci_only != true", tools)
        deployment = PAGES_DEPLOY.read_text(encoding="utf-8")
        self.assertIn("\n  workflow_dispatch:\n", deployment)
        build = workflow_job(deployment, "build")
        self.assertIn("uses: ./.github/workflows/pages.yml", build)
        self.assertIn("ci_only: false", build)
        self.assertIn("needs: build", workflow_job(deployment, "deploy"))

    def test_only_deployable_pages_require_render_parity_for_the_size_tool(self) -> None:
        tools = workflow_job(PAGES.read_text(encoding="utf-8"), "size-tool")
        steps = tools.split("\n      - name: ")
        lean = next(step for step in steps if step.startswith("Build optimized size tool\n"))
        deploy = next(
            step for step in steps
            if step.startswith("Build optimized size tool with deployable projection checks\n")
        )
        verify = next(
            step for step in steps if step.startswith("Verify deployable browser projections\n")
        )
        deploy_condition = "if: github.event_name != 'pull_request' && inputs.ci_only != true"
        self.assertIn("if: github.event_name == 'pull_request' || inputs.ci_only == true", lean)
        self.assertIn("run: cargo build --locked --release -p xtask\n", lean + "\n")
        self.assertIn(deploy_condition, deploy)
        self.assertIn("run: cargo build --locked --release -p xtask --features render-parity", deploy)
        self.assertIn(deploy_condition, verify)
        self.assertLess(steps.index(deploy), steps.index(verify))


if __name__ == "__main__":
    unittest.main()
