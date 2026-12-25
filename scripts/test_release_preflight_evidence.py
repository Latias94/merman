#!/usr/bin/env python3
"""Trust and fallback contracts for immutable release preflight reuse."""

from __future__ import annotations

import copy
from dataclasses import replace
import hashlib
import io
import json
import os
import re
from pathlib import Path
import stat
import tempfile
import unittest
from unittest import mock
import urllib.error
import urllib.request
import zipfile

from scripts import release_attempt_history as history
from scripts import release_preflight_evidence as evidence
from scripts.artifact_profile_recipe import load_artifact_profiles

ROOT = Path(__file__).resolve().parents[1]


def archive_bytes(value, *, name=evidence.RECEIPT_NAME, extra=False, mode=None):
    output = io.BytesIO()
    with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        member = zipfile.ZipInfo(name)
        if mode is not None:
            member.external_attr = mode << 16
        archive.writestr(member, value if isinstance(value, bytes) else json.dumps(value))
        if extra:
            archive.writestr("unexpected.json", "{}")
    return output.getvalue()


class PreflightEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.identity = evidence.ReleaseIdentity(
            "Latias94/merman", 42, "a" * 40, "b" * 40, "c" * 40, "0.8.0-alpha.7",
        )
        self.needs = {job: {"result": "success"} for job in evidence.REQUIRED_JOBS}
        self.run = {
            "id": 100, "run_attempt": 2, "workflow_id": 7,
            "path": evidence.WORKFLOW_PATH,
            "event": "workflow_dispatch", "status": "completed", "conclusion": "success",
            "head_sha": self.identity.workflow_sha,
            "repository": {"id": 42, "full_name": self.identity.repository},
            "head_repository": {"id": 42, "full_name": self.identity.repository},
        }
        self.document = evidence.receipt(self.identity, 100, 2)
        self.archive = archive_bytes(self.document)
        self.artifact = {
            "id": 300, "name": evidence.artifact_name(self.identity, 2),
            "expired": False, "size_in_bytes": len(self.archive),
            "digest": "sha256:" + hashlib.sha256(self.archive).hexdigest(),
            "workflow_run": {"id": 100, "repository_id": 42, "head_repository_id": 42,
                             "head_sha": self.identity.workflow_sha},
        }
        self.pages = {
            "/actions/workflows/release-preflight.yml": {"id": 7, "path": evidence.WORKFLOW_PATH},
            "/actions/workflows/7/runs?event=workflow_dispatch&per_page=20": {"workflow_runs": [self.run]},
            "/actions/runs/100/attempts/2": copy.deepcopy(self.run),
            "/actions/runs/100/artifacts?per_page=100": {"total_count": 1, "artifacts": [self.artifact]},
            "/actions/runs/100": copy.deepcopy(self.run),
        }
        self.api = mock.Mock(spec=evidence.GitHubApi)
        self.api.get.side_effect = lambda path: self.pages[path]
        self.api.download.side_effect = lambda artifact_id: self.archive
        self.log = mock.Mock()

    def find(self):
        return evidence.find_evidence(self.identity, self.api, self.log)

    def update_archive(self, data):
        self.archive = data
        self.artifact["size_in_bytes"] = len(data)
        self.artifact["digest"] = "sha256:" + hashlib.sha256(data).hexdigest()

    def test_versions_use_the_canonical_release_contract(self):
        for version in (
            "0.8.0", "0.8.0+build.01", "0.8.0-alpha.0+build.01",
            "0.8.0-beta.1+sha.Abc-123", "0.8.0-rc.2+001",
        ):
            with self.subTest(version=version):
                identity = replace(self.identity, version=version)
                document = evidence.create_receipt(identity, identity.source_sha, self.needs, 100, 2)
                self.assertEqual(document["version"], version)
        for version in (
            "00.8.0", "0.08.0", "0.8.00", "0.8.0-alpha.01", "0.8.0-beta.00",
            "0.8.0-rc.01+build", "v0.8.0", "0.8.0-preview.1", "0.8.0+", "0.8.0+bad..build",
        ):
            with self.subTest(version=version), self.assertRaises(evidence.EvidenceError):
                replace(self.identity, version=version)

    def test_create_requires_frozen_input_and_every_successful_owner(self):
        self.assertEqual(evidence.create_receipt(
            self.identity, self.identity.source_sha, self.needs, 100, 2,
        ), self.document)
        for source_ref in ("main", "refs/heads/main", "v0.8.0-alpha.7"):
            with self.subTest(source_ref=source_ref):
                self.assertIsNone(evidence.create_receipt(self.identity, source_ref, self.needs, 100, 2))
        for owner in (
            "versions-and-packages", "web-npm-dry-run", "android-aar", "apple-xcframework",
            "python-wheel", "flutter-dry-run", "sdk-archives",
        ):
            self.assertIn(owner, evidence.REQUIRED_JOBS)
            for result in ("failure", "cancelled", "skipped", None):
                with self.subTest(owner=owner, result=result):
                    needs = copy.deepcopy(self.needs)
                    needs[owner]["result"] = result
                    with self.assertRaises(evidence.EvidenceError):
                        evidence.create_receipt(self.identity, self.identity.source_sha, needs, 100, 2)
            with self.subTest(owner=owner, result="missing"):
                needs = copy.deepcopy(self.needs)
                del needs[owner]
                with self.assertRaises(evidence.EvidenceError):
                    evidence.create_receipt(self.identity, self.identity.source_sha, needs, 100, 2)
        with self.assertRaises(evidence.EvidenceError):
            evidence.create_receipt(self.identity, "d" * 40, self.needs, 100, 2)

    def test_finds_source_input_independently_of_workflow_head(self):
        self.assertNotEqual(self.identity.source_sha, self.run["head_sha"])
        result = self.find()
        self.assertEqual(result, {
            "run_id": 100, "run_attempt": 2, "artifact_id": 300,
            "artifact_digest": self.artifact["digest"],
        })
        self.api.download.assert_called_once_with(300)
        self.assertTrue(all("head_sha=" not in call.args[0] for call in self.api.get.call_args_list))

    def test_rejects_wrong_run_identity_and_non_success(self):
        changes = {
            "head_sha": "d" * 40, "workflow_id": 8, "path": ".github/workflows/ci.yml",
            "event": "pull_request", "status": "in_progress", "conclusion": "failure",
            "repository": {"id": 999, "full_name": self.identity.repository},
            "head_repository": {"id": 42, "full_name": "attacker/merman"},
        }
        for key, value in changes.items():
            with self.subTest(key=key):
                old = self.run[key]
                self.run[key] = value
                self.assertIsNone(self.find())
                self.run[key] = old
        self.api.download.assert_not_called()

    def test_rejects_wrong_receipt_identity_and_types(self):
        changes = {
            "schema_version": 2, "repository": "attacker/merman", "repository_id": 999,
            "workflow_path": ".github/workflows/ci.yml", "workflow_sha": "d" * 40,
            "source_sha": "d" * 40, "source_tree": "d" * 40, "version": "0.8.0",
            "run_id": 101, "run_attempt": 1,
        }
        for key, value in changes.items():
            with self.subTest(key=key):
                document = {**self.document, key: value}
                self.update_archive(archive_bytes(document))
                self.assertIsNone(self.find())
        for document in ({**self.document, "schema_version": True}, {**self.document, "extra": True}, []):
            self.update_archive(archive_bytes(document))
            self.assertIsNone(self.find())

    def test_rejects_missing_expired_duplicate_and_unbounded_artifacts(self):
        listing = self.pages["/actions/runs/100/artifacts?per_page=100"]
        for value in ({"total_count": 0, "artifacts": []},
                      {"total_count": 2, "artifacts": [self.artifact, self.artifact]},
                      {"total_count": 101, "artifacts": [self.artifact]}):
            self.pages["/actions/runs/100/artifacts?per_page=100"] = value
            self.assertIsNone(self.find())
        self.pages["/actions/runs/100/artifacts?per_page=100"] = listing
        for key, value in (("expired", True), ("size_in_bytes", 65537),
                           ("name", evidence.artifact_name(self.identity, 1))):
            old = self.artifact[key]
            self.artifact[key] = value
            self.assertIsNone(self.find())
            self.artifact[key] = old
        self.api.download.assert_not_called()

    def test_rejects_artifact_from_another_producer_or_corrupted_bytes(self):
        for key, value in (("id", 99), ("repository_id", 99), ("head_repository_id", 99),
                           ("head_sha", "d" * 40)):
            with self.subTest(key=key):
                origin = self.artifact["workflow_run"]
                old = origin[key]
                origin[key] = value
                self.assertIsNone(self.find())
                origin[key] = old
        self.archive += b"changed"
        self.assertIsNone(self.find())

    def test_rejects_attempt_mixing_and_rerun_race(self):
        attempt = self.pages["/actions/runs/100/attempts/2"]
        attempt["conclusion"] = "failure"
        self.assertIsNone(self.find())
        attempt["conclusion"] = "success"
        latest = self.pages["/actions/runs/100"]
        latest["run_attempt"] = 3
        self.assertIsNone(self.find())
        latest["run_attempt"] = 2
        latest["status"] = "in_progress"
        self.assertIsNone(self.find())

    def test_rejects_unsafe_zip_without_extracting(self):
        payloads = [
            archive_bytes(self.document, name="../preflight-evidence.json"),
            archive_bytes(self.document, extra=True),
            archive_bytes(self.document, mode=stat.S_IFLNK | 0o777),
            archive_bytes(b"x" * (evidence.MAX_RECEIPT_BYTES + 1)),
            archive_bytes(b"not json"), b"not a ZIP",
        ]
        with mock.patch.object(zipfile.ZipFile, "extractall") as extract:
            for payload in payloads:
                self.update_archive(payload)
                self.assertIsNone(self.find())
        extract.assert_not_called()

    def test_search_is_bounded_and_ignores_a_later_matching_run(self):
        bad = {**self.run, "conclusion": "failure"}
        self.pages["/actions/workflows/7/runs?event=workflow_dispatch&per_page=20"] = {
            "workflow_runs": [bad] * evidence.MAX_RUNS + [self.run],
        }
        self.assertIsNone(self.find())
        self.api.download.assert_not_called()

    def test_network_failure_stops_search_and_reaches_the_fallback_boundary(self):
        self.api.download.side_effect = urllib.error.URLError("offline")
        with self.assertRaises(urllib.error.URLError):
            self.find()
        self.api.download.assert_called_once_with(300)

    def command_environment(self):
        return {
            "GITHUB_REPOSITORY": self.identity.repository, "GITHUB_REPOSITORY_ID": "42",
            "PREFLIGHT_WORKFLOW_SHA": self.identity.workflow_sha,
            "SOURCE_SHA": self.identity.source_sha, "SOURCE_TREE": self.identity.source_tree,
            "VERSION": self.identity.version, "GH_TOKEN": "read-token",
            "PREFLIGHT_SOURCE_REF": self.identity.source_sha,
            "PREFLIGHT_NEEDS": json.dumps(self.needs),
            "GITHUB_RUN_ID": "100", "GITHUB_RUN_ATTEMPT": "2",
        }

    def test_find_command_falls_back_for_metadata_or_unexpected_http_failure(self):
        environment = self.command_environment()
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "outputs"
            environment["GITHUB_OUTPUT"] = str(output)
            for failure in (urllib.error.URLError("offline"), RuntimeError("bad compression")):
                with mock.patch.dict(os.environ, environment), mock.patch.object(
                    evidence, "find_evidence", side_effect=failure,
                ), mock.patch("builtins.print") as log:
                    self.assertEqual(evidence.main(["find"]), 0)
                    self.assertIn("reusable=false", output.read_text())
                    self.assertTrue(any("complete release checks" in str(call) for call in log.call_args_list))

    def test_create_and_find_command_outputs_are_bound_to_verified_evidence(self):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory)
            output = directory / "outputs"
            environment = {**self.command_environment(), "GITHUB_OUTPUT": str(output)}
            with mock.patch.dict(os.environ, environment):
                path = directory / evidence.RECEIPT_NAME
                self.assertEqual(evidence.main(["create", "--output", str(path)]), 0)
                self.assertEqual(json.loads(path.read_text()), self.document)
                self.assertEqual(output.read_text(), "created=true\n")
                output.write_text("")
                with mock.patch.object(evidence, "GitHubApi", return_value=self.api):
                    self.assertEqual(evidence.main(["find"]), 0)
                values = dict(line.split("=", 1) for line in output.read_text().splitlines())
                self.assertEqual(values, {"reusable": "true", "run_id": "100", "run_attempt": "2",
                                         "artifact_id": "300", "artifact_digest": self.artifact["digest"]})
            output.write_text("")
            environment["PREFLIGHT_SOURCE_REF"] = "main"
            with mock.patch.dict(os.environ, environment):
                branch_output = directory / "branch.json"
                self.assertEqual(evidence.main(["create", "--output", str(branch_output)]), 0)
                self.assertFalse(branch_output.exists())
                self.assertEqual(output.read_text(), "created=false\n")

    def test_redirect_drops_credentials_and_rejects_plain_http(self):
        handler = evidence.SafeRedirectHandler()
        request = urllib.request.Request("https://api.github.com/artifact", headers={"Authorization": "secret"})
        redirected = handler.redirect_request(request, None, 302, "Found", {}, "https://storage.example/zip")
        self.assertIsNone(redirected.get_header("Authorization"))
        with self.assertRaises(evidence.EvidenceError):
            handler.redirect_request(request, None, 302, "Found", {}, "http://storage.example/zip")

    def test_http_reads_are_bounded(self):
        api = evidence.GitHubApi(self.identity.repository, "read-token")
        response = mock.MagicMock()
        response.__enter__.return_value.read.return_value = b"12345"
        api.opener = mock.Mock()
        api.opener.open.return_value = response
        with self.assertRaises(evidence.EvidenceError):
            api.read("/actions/workflows", 4)
        response.__enter__.return_value.read.assert_called_once_with(5)
        self.assertEqual(api.opener.open.call_args.kwargs["timeout"], 15)


class PreflightWorkflowTests(unittest.TestCase):
    def job(self, text, job_id):
        start = text.index(f"  {job_id}:\n")
        following = re.search(r"\n  [a-z][a-z0-9-]*:\n", text[start + 1:])
        return text[start:] if following is None else text[start:start + 1 + following.start()]

    def test_strict_feature_owners_install_cross_transport_targets(self):
        required = {"aarch64-linux-android", "wasm32-unknown-unknown", "wasm32-wasip1"}
        for name, job_id in (("release-preflight.yml", "feature-matrix-strict"),
                             ("release-crates.yml", "feature-matrix-strict")):
            with self.subTest(workflow=name):
                workflow = (ROOT / ".github/workflows" / name).read_text()
                job = self.job(workflow, job_id)
                setup = job.split("      - name: Install Rust toolchain\n", 1)[1].split(
                    "\n      - ", 1,
                )[0]
                targets = re.search(r"(?m)^\s+targets: ([^\n]+)$", setup)
                self.assertIsNotNone(targets)
                installed = {target.strip() for target in targets.group(1).split(",")}
                self.assertTrue(required <= installed, f"missing targets: {required - installed}")
                self.assertLess(job.index(setup), job.index("verify-feature-matrix --strict"))

    def test_complete_binding_library_tests_enable_families_and_dagre(self):
        workflow = (ROOT / ".github/workflows/release-preflight.yml").read_text()
        versions = self.job(workflow, "versions-and-packages")
        command = re.search(
            r"cargo nextest run --profile ci --locked -p merman-bindings-core --no-default-features \\\n"
            r"\s+--features ([^\s]+) --lib",
            versions,
        )
        self.assertIsNotNone(command)
        self.assertEqual(
            set(command.group(1).split(",")),
            {"svg", "parity-svg", "rough-svg", "all-diagrams", "layout-dagre"},
        )

    def test_native_theme_consumers_enable_all_families_and_required_fonts(self):
        workflow = (ROOT / ".github/workflows/release-preflight.yml").read_text()
        versions = self.job(workflow, "versions-and-packages")
        step = versions.split("      - name: Test native theme consumers\n", 1)[1].split(
            "\n      - name:", 1,
        )[0]
        features = re.search(r"--features ([^\s]+)", step)
        self.assertIsNotNone(features)
        self.assertTrue(
            {"svg", "all-diagrams", "png", "pdf", "layout-cytoscape", "system-fonts", "compat-json"}
            <= set(features.group(1).split(",")),
        )
        self.assertEqual(
            set(re.findall(r"--test ([^\s]+)", step)),
            {"v013_shoal_default_smoke", "native_theme", "render_operation", "prepared_source"},
        )
        fonts = versions.split(
            "      - name: Install CLI validators and native font dependencies\n", 1,
        )[1].split("\n      - name:", 1)[0]
        for dependency in ("fonts-dejavu-core", "fonts-noto-cjk", "libfontconfig1-dev", "pkg-config"):
            self.assertIn(dependency, fonts)
        self.assertLess(versions.index(fonts), versions.index(step))

    def test_issuer_requires_all_owners_and_trusted_tooling(self):
        workflow = (ROOT / ".github/workflows/release-preflight.yml").read_text()
        issuer = self.job(workflow, "release-preflight-evidence")
        jobs = set(re.findall(r"^  ([a-z][a-z0-9-]*):$", workflow.split("jobs:\n", 1)[1], re.MULTILINE))
        self.assertEqual(jobs - {"release-preflight-evidence"}, evidence.REQUIRED_JOBS)
        for job_id in evidence.REQUIRED_JOBS:
            self.assertIn(f"      - {job_id}\n", issuer)
        self.assertIn("ref: ${{ github.workflow_sha }}", issuer)
        self.assertIn("PREFLIGHT_NEEDS: ${{ toJSON(needs) }}", issuer)
        self.assertIn("PREFLIGHT_SOURCE_REF: ${{ inputs.source_ref }}", issuer)
        self.assertIn("-attempt-${{ github.run_attempt }}", issuer)
        self.assertNotIn("overwrite:", issuer)
        self.assertNotIn("always()", issuer)
        self.assertIn("if: ${{ inputs.scope == 'release' }}", issuer)
        self.assertIn("timeout-minutes: 10", workflow)
        versions = self.job(workflow, "versions-and-packages")
        self.assertIn("python3 scripts/verify_artifact_dependency_closures.py", versions)

    def test_sdk_archives_calls_read_only_owner_with_same_run_immutable_inputs(self):
        workflow = (ROOT / ".github/workflows/release-preflight.yml").read_text()
        sdk = self.job(workflow, "sdk-archives")
        self.assertIn("uses: ./.github/workflows/release-sdk.yml", sdk)
        self.assertIn("source_ref: ${{ needs.validate-inputs.outputs.source_sha }}", sdk)
        self.assertIn("release_tag: ${{ needs.validate-inputs.outputs.release_tag }}", sdk)
        self.assertNotIn("input_run_id", sdk)
        self.assertNotIn("publish:", sdk)
        self.assertIn("actions: read", sdk)
        self.assertNotIn("secrets: inherit", sdk)
        self.assertNotIn("continue-on-error", sdk)
        self.assertIn("if: ${{ inputs.scope == 'release' }}", sdk)
        self.assertIn("      - sdk-archives\n", self.job(workflow, "release-preflight-evidence"))

    def test_binding_candidates_keep_all_host_consumers_without_release_receipts(self):
        workflow = (ROOT / ".github/workflows/release-preflight.yml").read_text()
        inputs = workflow.split("permissions:\n", 1)[0]
        self.assertIn("default: release", inputs)
        self.assertIn("          - release\n          - bindings\n", inputs)
        release_only = {
            "versions-and-packages", "feature-matrix-strict", "mermaid-reference-materialized",
            "cli-and-lsp-archives", "vscode-extension-dry-run", "sdk-archives",
            "release-preflight-evidence",
        }
        for job_id in evidence.REQUIRED_JOBS | {"release-preflight-evidence"}:
            job = self.job(workflow, job_id)
            with self.subTest(job=job_id):
                if job_id in release_only:
                    self.assertIn("if: ${{ inputs.scope == 'release' }}", job)
                else:
                    self.assertNotIn("\n    if:", job)
                    needs = job.split("\n    name:", 1)[0].split("\n    permissions:", 1)[0]
                    for dependency in release_only:
                        self.assertNotIn(f"      - {dependency}\n", needs)
        self.assertIn("never issues a release-preflight receipt", workflow)

    def test_sdk_reusable_owner_has_no_publication_or_write_permissions(self):
        owner = (ROOT / ".github/workflows/release-sdk.yml").read_text()
        self.assertIn("workflow_call:", owner)
        self.assertIn("source_ref:", owner)
        self.assertIn("release_tag:", owner)
        self.assertIn("source_sha:", owner)
        self.assertIn("version:", owner)
        self.assertNotIn("publish:", owner)
        self.assertNotRegex(owner, r"(?m)^\s+[a-z-]+:\s*write\s*$")
        self.assertNotRegex(owner, r"(?m)^\s+environment:")
        self.assertNotIn("secrets: inherit", owner)
        self.assertNotIn("gh release upload", owner)
        parity = self.job(owner, "native-wasi-parity")
        self.assertIn("needs: [validate-inputs, package, cli-reference]", parity)
        self.assertIn("platforms/wasi/cli_compare.py", parity)
        self.assertIn("verified_archive_contents", parity)
        reference = self.job(owner, "cli-reference")
        self.assertIn("ref: ${{ needs.validate-inputs.outputs.source_sha }}", reference)
        self.assertIn("cli-release --build-host --locked", reference)
        self.assertIn("cp -R THIRD_PARTY_LICENSES", reference)
        self.assertIn("SOURCE_AVAILABILITY.txt", reference)
        self.assertIn("path: target/sdk-cli-reference/", reference)
        self.assertNotIn("continue-on-error", reference)
        self.assertNotIn("continue-on-error", parity)

    def test_sdk_publication_is_a_separate_manual_workflow(self):
        publisher = (ROOT / ".github/workflows/release-sdk-publish.yml").read_text()
        self.assertIn("workflow_dispatch:", publisher)
        self.assertIn("build_run_id:", publisher)
        self.assertIn("release_tag:", publisher)
        self.assertNotIn("workflow_call:", publisher)
        self.assertNotIn("uses: ./.github/workflows/release-sdk.yml", publisher)
        self.assertNotIn("--build --locked", publisher)
        validate = self.job(publisher, "validate-inputs")
        self.assertIn("actions: read", validate)
        self.assertIn("run['conclusion'] == 'success'", validate)
        self.assertIn("run['head_sha'] == os.environ['SOURCE_SHA']", validate)
        publish = self.job(publisher, "publish")
        self.assertIn("needs: validate-inputs", publish)
        self.assertIn("run-id: ${{ needs.validate-inputs.outputs.build_run_id }}", publish)
        stages = ("actions/download-artifact", "verify_sdk_archive(", "uses: actions/attest@",
                  "gh release upload")
        positions = [publish.index(stage) for stage in stages]
        self.assertEqual(positions, sorted(positions))
        self.assertIn("verified_output_dir=verified", publish)
        self.assertIn("target/sdk-release-verified/*", publish)
        self.assertIn("environment: github-release", publisher)
        self.assertNotIn("secrets: inherit", publisher)
        self.assertNotIn("continue-on-error", publisher)
        preflight = (ROOT / ".github/workflows/release-preflight.yml").read_text()
        self.assertNotIn("release-sdk-publish.yml", preflight)

    def test_sdk_owner_builds_and_qualifies_its_own_inputs_before_archiving(self):
        owner = (ROOT / ".github/workflows/release-sdk.yml").read_text()
        package = self.job(owner, "package")
        self.assertNotIn("input_run_id", owner)
        self.assertNotIn("actions/download-artifact", package)
        self.assertNotIn("continue-on-error", package)
        self.assertIn("for flavor in standard math full; do", package)
        stages = ("cargo fetch --locked", "python scripts/sdk_qualify.py", "actions/upload-artifact")
        positions = [package.index(stage) for stage in stages]
        self.assertEqual(positions, sorted(positions))
        self.assertIn('--profile "$profile" --target "$SDK_TARGET"', package)
        self.assertIn('--work-dir "$work_dir" --output-dir "$output_dir"', package)
        self.assertIn('--source-commit "$SOURCE_SHA"', package)
        self.assertIn("linux_binary_compatibility.py", package)
        for flavor in ("standard", "math", "full"):
            self.assertIn(f"name: sdk-package-sdk-${{{{ env.SDK_KIND }}}}-{flavor}-${{{{ env.SDK_TARGET }}}}", package)
            self.assertIn(f"name: sdk-smoke-sdk-${{{{ env.SDK_KIND }}}}-{flavor}-${{{{ env.SDK_TARGET }}}}", package)
            self.assertIn(f"target/sdk-input/sdk-${{{{ env.SDK_KIND }}}}-{flavor}/${{{{ env.SDK_TARGET }}}}/evidence", package)

    def test_sdk_producer_matrix_covers_every_descriptor_target_exactly_once(self):
        owner = (ROOT / ".github/workflows/release-sdk.yml").read_text()
        package = self.job(owner, "package")
        platforms = re.findall(
            r"(?m)^\s+- \{kind: (native|wasi), target: ([a-z0-9_-]+), runner: [^}]+\}$",
            package,
        )
        produced = [(f"sdk-{kind}-{flavor}", target)
                    for kind, target in platforms for flavor in ("standard", "math", "full")]
        expected = {(profile.profile_id, target)
                    for profile in load_artifact_profiles()
                    if profile.profile_id.startswith("sdk-") for target in profile.cargo.build_targets}
        self.assertEqual(len(produced), 18)
        self.assertEqual(len(set(produced)), len(produced))
        self.assertEqual(set(produced), expected)

    def test_only_expensive_checks_are_conditional(self):
        workflow = (ROOT / ".github/workflows/release-crates.yml").read_text()
        preflight = self.job(workflow, "preflight")
        feature_matrix = self.job(workflow, "feature-matrix-strict")
        web = self.job(workflow, "web-owner-preflight")
        self.assertIn("ref: ${{ github.workflow_sha }}", preflight)
        self.assertIn("actions: read", preflight)
        self.assertEqual(preflight.count("        if:"), 0)
        self.assertIn("if: ${{ needs.preflight.outputs.reused_evidence != 'true' }}", feature_matrix)
        self.assertIn("shard: [1, 2, 3, 4]", feature_matrix)
        self.assertIn('verify-feature-matrix --strict --shard "${FEATURE_MATRIX_SHARD}/4"', feature_matrix)
        for command in ("verify_prerelease_compatibility.py", "verify-independent-crate-version-bumps.py",
                        "--list-crates-io-packages"):
            self.assertIn(command, preflight)
        self.assertNotIn("\n    if:", web)
        contracts = web.split("      - name: Verify generated Web contracts\n", 1)[1].split("      - name:", 1)[0]
        self.assertNotIn("if:", contracts)
        self.assertIn("release-version.py check", web)
        self.assertIn("SOURCE_TREE:", web)
        self.assertIn("if: ${{ needs.preflight.outputs.reused_evidence != 'true' }}", web)
        typst = self.job(workflow, "typst-owner-preflight")
        self.assertIn("cargo run --locked -p xtask -- verify-typst-profile-constants", typst)
        host_command = "cargo run --locked -p xtask --features wasm-host -- "
        self.assertIn(host_command + "build-typst-package --profile publish", typst)
        self.assertIn(
            host_command + "typst-package-smoke --profile publish --skip-wasm-build --examples-only",
            typst,
        )
        publish = self.job(workflow, "publish")
        self.assertIn("publish-receipted", publish)
        self.assertIn('test "$observed" = "$SOURCE_SHA"', publish)
        self.assertIn(
            "needs: [validate-inputs, preflight, feature-matrix-strict, web-owner-preflight, typst-owner-preflight]",
            publish,
        )
        self.assertIn("needs.feature-matrix-strict.result == 'success'", publish)

    def test_failed_readonly_tag_check_does_not_count_as_an_upload(self):
        workflow = (ROOT / ".github/workflows/release-crates.yml").read_text()
        publish = self.job(workflow, "publish")
        steps = dict((part.split("\n", 1)[0], part.split("\n", 1)[1])
                     for part in publish.split("      - name: ")[1:])
        tag_check = "Verify release tag immediately before publication"
        upload = history.OWNERS["crates"][2]
        names = list(steps)
        self.assertEqual(names[names.index(upload) - 1], tag_check)
        self.assertIn('git/ref/tags/$RELEASE_TAG', steps[tag_check])
        self.assertIn('commits/$RELEASE_TAG', steps[tag_check])
        self.assertIn('test "$observed" = "$SOURCE_SHA"', steps[tag_check])
        self.assertNotIn("continue-on-error:", steps[tag_check])
        self.assertNotIn("        if:", steps[upload])
        self.assertNotIn("gh api", steps[upload])
        self.assertIn("publish-receipted", steps[upload])
        pages = [{"total_count": 1, "jobs": [{
            "id": 11, "name": "publish", "status": "completed", "conclusion": "failure",
            "steps": [
                {"name": tag_check, "status": "completed", "conclusion": "failure"},
                {"name": upload, "status": "completed", "conclusion": "skipped"},
            ],
        }]}]
        # A 503 during the read-only tag lookup skips the actual publisher.
        for conclusion, expected in (("skipped", "never-attempted"), ("failure", "unknown")):
            pages[0]["jobs"][0]["steps"][1]["conclusion"] = conclusion
            with self.subTest(upload_conclusion=conclusion), mock.patch.object(
                history, "read_api", side_effect=[{"path": ".github/workflows/release-crates.yml"}, pages],
            ):
                self.assertEqual(history.prior_publish_state("Latias94/merman", 100, 2, "crates"), expected)

    def test_recovery_rerun_uses_its_own_previous_attempt_receipts(self):
        workflow = (ROOT / ".github/workflows/release-crates.yml").read_text()
        publish = self.job(workflow, "publish")
        self.assertIn('recovery_run_id="$REQUESTED_RECOVERY_RUN_ID"', publish)
        self.assertIn('--owner crates --repository "$GITHUB_REPOSITORY"', publish)
        self.assertIn('if [ "$history" != "never-attempted" ]; then', publish)
        self.assertIn('recovery_run_id="$GITHUB_RUN_ID"', publish)
        self.assertIn('recovery_attempt=$((GITHUB_RUN_ATTEMPT - 1))', publish)
        self.assertIn("name: crates-io-receipts-${{ needs.preflight.outputs.source_sha }}-attempt-${{ steps.recovery.outputs.attempt }}", publish)
        self.assertNotIn("pattern: crates-io-receipts-", publish)
        self.assertIn('recovery_args+=(--recovery-run-id "$PRIOR_RUN_ID" --recovery-attempt "$PRIOR_ATTEMPT")', publish)
        self.assertIn("compgen -G 'recovery-receipts/batch-*.json'", publish)
        self.assertIn('if [ "$RECOVERY_DOWNLOAD_OUTCOME" = "success" ]', publish)
        self.assertIn('recovery_args+=(--observe-only)', publish)
        self.assertIn('--publication-run-id "$GITHUB_RUN_ID" --publication-attempt "$GITHUB_RUN_ATTEMPT"', publish)
        self.assertIn("CARGO_REGISTRIES_CRATES_IO_PROTOCOL: sparse", workflow)


if __name__ == "__main__":
    unittest.main()
