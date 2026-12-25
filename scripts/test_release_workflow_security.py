#!/usr/bin/env python3
"""Focused repository-specific security boundaries for GitHub Actions workflows."""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
import textwrap
import tomllib

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
WORKFLOW_ROOT = ROOT / ".github" / "workflows"
CI_WORKFLOW = WORKFLOW_ROOT / "ci.yml"
# Pass the resolved executable to subprocess: Windows may resolve an unqualified
# `bash` to its System32 WSL launcher before consulting PATH.
BASH = shutil.which("bash")
PR_REACHABLE_WORKFLOWS = [
    CI_WORKFLOW,
    WORKFLOW_ROOT / "cli-distribution.yml",
    WORKFLOW_ROOT / "arch-package.yml",
    WORKFLOW_ROOT / "fuzz.yml",
    WORKFLOW_ROOT / "npm-audit.yml",
    WORKFLOW_ROOT / "pages.yml",
    WORKFLOW_ROOT / "security-audit.yml",
    WORKFLOW_ROOT / "tree-sitter-mermaid.yml",
    WORKFLOW_ROOT / "vscode-extension.yml",
]
PUBLISH_WORKFLOWS = sorted(WORKFLOW_ROOT.glob("release-*.yml")) + [
    WORKFLOW_ROOT / "release.yml",
    WORKFLOW_ROOT / "pages-deploy.yml",
]
WRITE_CAPABILITIES = (
    "actions: write",
    "attestations: write",
    "contents: write",
    "deployments: write",
    "id-token: write",
    "packages: write",
    "pages: write",
    "pull-requests: write",
    "security-events: write",
)


def read(path: Path) -> str:
    return path.read_text(encoding="utf-8")


def workflow_job(text: str, name: str) -> str:
    jobs = text.split("\njobs:\n", 1)
    if len(jobs) != 2:
        raise AssertionError("workflow has no jobs mapping")
    marker = re.search(rf"(?m)^  {re.escape(name)}:\n", jobs[1])
    if marker is None:
        raise AssertionError(f"workflow has no {name!r} job")
    body = jobs[1][marker.end():]
    next_job = re.search(r"(?m)^  [A-Za-z0-9_-]+:\s*$", body)
    if next_job is not None:
        body = body[: next_job.start()]
    return marker[0] + body


def assert_no_npm_provenance_disable(test_case: unittest.TestCase, text: str) -> None:
    patterns = (
        r"(?:^|\s)--no-provenance(?:\s|$)",
        r"(?:^|\s)(?:--)?provenance\s*=\s*false(?:\s|$)",
        r"(?:^|\s)NPM_CONFIG_PROVENANCE\s*[:=]\s*[\"']?false[\"']?(?:\s|$)",
        r'"provenance"\s*:\s*false',
    )
    for pattern in patterns:
        with test_case.subTest(pattern=pattern):
            test_case.assertIsNone(re.search(pattern, text, re.IGNORECASE))


def apple_release_files() -> dict[str, bytes]:
    files = {}
    for name, payload in (
        ("Merman.xcframework-v0.9.3.zip", b"producer archive"),
        ("Merman-swiftpm-v0.9.3.zip", b"complete local package"),
        ("Merman-swiftpm-remote-v0.9.3.zip", b"complete remote package"),
    ):
        files[name] = payload
        files[f"{name}.checksum"] = f"{hashlib.sha256(payload).hexdigest()}  {name}\n".encode()
    files["Merman-swiftpm-v0.9.3.Package.swift"] = b"remote manifest"
    return files


class WorkflowSecurityBoundaries(unittest.TestCase):
    @unittest.skipUnless(BASH, "workflow execution requires Bash")
    def test_apple_source_selection_separates_candidates_from_publication(self) -> None:
        text = read(WORKFLOW_ROOT / "release-apple.yml")
        step = text.split("        id: release\n", 1)[1].split("\n      - ", 1)[0]
        command = textwrap.dedent(step.split("        run: |\n", 1)[1])
        commit = "a" * 40
        cases = ((False, commit, commit), (False, "main", "refs/heads/main"),
                 (True, "v0.9.3", "refs/tags/v0.9.3"), (True, "main", None),
                 (True, commit, None), (False, "feature/other", None))
        for publish, source, expected in cases:
            with self.subTest(publish=publish, source=source), tempfile.TemporaryDirectory() as temporary:
                output = Path(temporary) / "output"
                result = subprocess.run(
                    [BASH, "-c", command], capture_output=True, text=True,
                    env=dict(os.environ, DISPATCH_RELEASE_TAG="v0.9.3", DISPATCH_SOURCE_REF=source,
                             PUBLISH=str(publish).lower(), GITHUB_OUTPUT=str(output)),
                )
                if expected:
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertIn(f"source_ref={expected}\n", output.read_text())
                else:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse(output.exists())

    def test_apple_candidate_is_nonpublishing_and_qualifies_installed_package(self) -> None:
        text = read(WORKFLOW_ROOT / "release-apple.yml")
        self.assertIn("publish:", text)
        self.assertIn("default: false", text)
        self.assertIn("DISPATCH_SOURCE_REF: ${{ inputs.source_ref }}", text)
        self.assertIn("publishing requires source_ref to be the matching immutable tag", text)
        self.assertIn("if: ${{ inputs.publish }}", workflow_job(text, "upload-release"))
        build = workflow_job(text, "build")
        self.assertIn("scripts/apple_package.py", build)
        self.assertIn("scripts/apple_qualify.py", build)
        self.assertIn("--simulator --compare-original", build)
        preflight = workflow_job(read(WORKFLOW_ROOT / "release-preflight.yml"), "apple-xcframework")
        for owner, job in (("release", build), ("preflight", preflight)):
            with self.subTest(owner=owner):
                self.assertIn('--output-dir "$RUNNER_TEMP/apple-package"', job)
                self.assertIn('--work-dir "$RUNNER_TEMP/apple-qualification"', job)
                self.assertIn('--work-dir "$RUNNER_TEMP/apple-https-qualification"', job)
                self.assertIn("${{ runner.temp }}/apple-https-qualification/qualification.json", job)
                self.assertNotIn("target/apple-package", job)
                self.assertNotIn("target/apple-qualification", job)
                self.assertNotIn("target/apple-https-qualification", job)

    def test_native_candidates_keep_write_and_oidc_access_in_explicit_publish_jobs(self) -> None:
        owners = {
            "release-android.yml": {
                "upload-release": (
                    "!cancelled() && inputs.publish && needs.validate-inputs.result == 'success'"
                    " && needs.build.result == 'success'"
                    " && ((!inputs.prepare_central_bundle && needs.central-bundle.result == 'skipped')"
                    " || (inputs.prepare_central_bundle && needs.central-bundle.result == 'success'))"
                ),
            },
            "release-apple.yml": {"upload-release": "inputs.publish"},
            "release-python.yml": {
                "github-release": (
                    "github.event_name == 'workflow_dispatch' && inputs.publish"
                    " && github.workflow_ref == format('{0}/.github/workflows/release-python.yml@{1}', github.repository, github.ref)"
                ),
                "publish": (
                    "github.event_name == 'workflow_dispatch' && inputs.publish && inputs.publish_to_pypi"
                    " && github.workflow_ref == format('{0}/.github/workflows/release-python.yml@{1}', github.repository, github.ref)"
                ),
            },
            "release-flutter.yml": {
                "publish-native-assets": "needs.validate-inputs.outputs.publish == 'true'",
                "publish": (
                    "needs.validate-inputs.outputs.publish == 'true' && needs.pubdev_version.outputs.exists != 'true'"
                    " && needs.publish-native-assets.outputs.public_verified == 'true'"
                ),
            },
        }
        cases = (
            (filename, expected, renamed)
            for filename, expected in owners.items()
            for renamed in (False, True)
        )
        for filename, expected, renamed in cases:
            text = read(WORKFLOW_ROOT / filename)
            if renamed:
                text = re.sub(r"(?m)^      - name: .+$", "      - name: Renamed step", text)
            jobs = re.findall(r"(?m)^  ([a-z][a-z0-9_-]*):$", text.split("\njobs:\n", 1)[1])
            privileged = {
                name for name in jobs
                if any(capability in workflow_job(text, name) for capability in WRITE_CAPABILITIES)
            }
            with self.subTest(workflow=filename, renamed_steps=renamed):
                self.assertRegex(text, r"(?m)^      publish:\n(?:        .*\n)*        default: false$")
                self.assertEqual(privileged, set(expected))
                for name, condition in expected.items():
                    job = workflow_job(text, name)
                    self.assertIn(f"    if: ${{{{ {condition} }}}}\n", job)
                    self.assertRegex(job, r"(?m)^    environment: \S+$")
                build = workflow_job(text, "build")
                for capability in WRITE_CAPABILITIES:
                    self.assertNotIn(capability, text.split("\njobs:\n", 1)[0])
                    self.assertNotIn(capability, build)
                self.assertNotIn("    environment:", build)

        preflight = read(WORKFLOW_ROOT / "release-preflight.yml")
        for capability in WRITE_CAPABILITIES:
            self.assertNotIn(capability, preflight)
        self.assertNotIn("secrets: inherit", preflight)
        self.assertNotIn("gh release upload", preflight)

    def test_flutter_pub_publication_waits_for_exact_public_native_assets(self) -> None:
        text = read(WORKFLOW_ROOT / "release-flutter.yml")
        assets = workflow_job(text, "publish-native-assets")
        publish = workflow_job(text, "publish")
        self.assertIn("ref: ${{ github.workflow_sha }}", assets)
        self.assertIn("trusted/scripts/flutter_native_assets.py verify-public", assets)
        self.assertLess(assets.index("verify-public"), assets.index("echo 'verified=true'"))
        self.assertIn("public_verified: ${{ steps.public.outputs.verified }}", assets)
        self.assertIn("needs: [validate-inputs, build, pubdev_version]", assets)
        self.assertIn("needs: [validate-inputs, build, pubdev_version, publish-native-assets]", publish)
        self.assertIn("needs.publish-native-assets.outputs.public_verified == 'true'", publish)
        self.assertNotIn("--clobber", assets)

    @unittest.skipUnless(BASH, "workflow execution requires Bash")
    def test_flutter_authentication_tag_does_not_require_another_github_release(self) -> None:
        text = read(WORKFLOW_ROOT / "release-flutter.yml")
        self.assertIn('      - "flutter-v*"', text)
        self.assertNotIn("gh release create", text)
        validate = workflow_job(text, "validate-inputs")
        step = validate.split("      - name: Validate release inputs\n", 1)[1].split("\n      - ", 1)[0]
        command = textwrap.dedent(step.split("        run: |\n", 1)[1])
        commit = "a" * 40
        tag = "v0.10.0-alpha.2"
        cases = (
            (False, "refs/heads/main", "main", "", "refs/heads/main"),
            (False, "refs/heads/feature", commit, "", commit),
            (True, f"refs/tags/flutter-{tag}", tag, "", f"refs/tags/{tag}"),
            (True, f"refs/tags/flutter-{tag}", commit, "42", commit),
            (True, f"refs/tags/{tag}", tag, "", None),
            (True, "refs/heads/main", tag, "", None),
            (True, "refs/tags/v0.10.0-alpha.1", tag, "", None),
            (True, f"refs/tags/{tag}", "main", "", None),
            (False, "refs/heads/main", "feature/other", "", None),
            (False, "refs/heads/main", commit, "0", None),
            (False, "refs/heads/main", commit, "42\n43", None),
        )
        for publish, git_ref, source, native_run_id, expected in cases:
            with self.subTest(publish=publish, ref=git_ref, source=source, native_run=native_run_id):
                with tempfile.TemporaryDirectory() as temporary:
                    output = Path(temporary) / "output"
                    result = subprocess.run(
                        [BASH, "-c", command], capture_output=True, text=True,
                        env=dict(os.environ, RELEASE_TAG=tag, SOURCE_REF=source,
                                 NATIVE_RUN_ID=native_run_id, PUBLISH=str(publish).lower(),
                                 GIT_REF=git_ref, EVENT_NAME="workflow_dispatch",
                                 GITHUB_OUTPUT=str(output)),
                    )
                    if expected:
                        self.assertEqual(result.returncode, 0, result.stderr)
                        self.assertIn(f"source_ref={expected}\n", output.read_text())
                        self.assertIn(f"release_tag={tag}\n", output.read_text())
                        self.assertIn(f"authentication_tag=flutter-{tag}\n", output.read_text())
                    else:
                        self.assertNotEqual(result.returncode, 0)
                        self.assertFalse(output.exists())
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary) / "output"
            result = subprocess.run(
                [BASH, "-c", command], capture_output=True, text=True,
                env=dict(os.environ, RELEASE_TAG="", SOURCE_REF="", NATIVE_RUN_ID="",
                         PUBLISH="", GIT_REF=f"refs/tags/flutter-{tag}", EVENT_NAME="push",
                         GITHUB_OUTPUT=str(output)),
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(f"release_tag={tag}\n", output.read_text())
            self.assertIn("publish=true\n", output.read_text())

    def test_flutter_preflight_and_publisher_share_the_read_only_builder(self) -> None:
        builder = read(WORKFLOW_ROOT / "build-flutter.yml")
        for workflow, job in (("release-preflight.yml", "flutter-dry-run"),
                              ("release-flutter.yml", "build")):
            call = workflow_job(read(WORKFLOW_ROOT / workflow), job)
            self.assertIn("uses: ./.github/workflows/build-flutter.yml", call)
            self.assertNotIn("runs-on:", call)
            self.assertNotIn("secrets:", call)
        for capability in WRITE_CAPABILITIES:
            self.assertNotIn(capability, builder)
        for operation in ("flutter_release_archive.py pack", "flutter_release_archive.py extract",
                          "verify_flutter_pub_package.py", "qualify_packaged_app.py",
                          "dart run tool/theme_authoring_smoke.dart"):
            self.assertIn(operation, builder)
        self.assertIn("merman-flutter-native-assets", builder)
        self.assertIn('.head_sha == env.NATIVE_SOURCE_SHA', builder)
        self.assertIn('--source-sha "$NATIVE_SOURCE_SHA" --source-tree "$NATIVE_SOURCE_TREE"', builder)
        self.assertIn("--paginate --slurp", builder)
        self.assertIn("artifact-ids: ${{ steps.native-producer.outputs.artifact_id }}", builder)
        self.assertIn("scripts/flutter_native_assets.py materialize", builder)
        for job_name in ("build-android", "build-apple", "build-cross-desktop"):
            job = workflow_job(builder, job_name)
            self.assertIn("if: ${{ inputs.native_run_id == '' }}", job)
        cross = workflow_job(builder, "build-cross-desktop")
        self.assertIn('tar -xJf "$archive" --strip-components=1 -C "$install_dir"', cross)
        self.assertIn('"$install_dir/cargo-zigbuild" --version', cross)
        for step_name in ("Download parallel native library slices", "Freeze target native assets"):
            step = builder.split(f"      - name: {step_name}\n", 1)[1].split("\n      - ", 1)[0]
            self.assertIn("if: ${{ inputs.native_run_id == '' }}", step)

    @unittest.skipUnless(BASH and shutil.which("jq"), "producer validation requires Bash and jq")
    def test_flutter_native_reuse_rejects_wrong_or_unqualified_producers(self) -> None:
        builder = read(WORKFLOW_ROOT / "build-flutter.yml")
        step = builder.split("      - name: Verify the selected native producer\n", 1)[1].split("\n      - ", 1)[0]
        command = textwrap.dedent(step.split("        run: |\n", 1)[1])
        run = {
            "repository": {"full_name": "example/project"}, "status": "completed",
            "head_sha": "a" * 40, "event": "push", "conclusion": "failure",
            "path": ".github/workflows/release-flutter.yml",
        }
        jobs = [{"jobs": [{"name": "build / build", "status": "completed", "conclusion": "success"}]}]
        artifact = {"id": 101, "name": "merman-flutter-native-assets", "expired": False}
        cases = (
            (run, jobs, [artifact], True),
            (dict(run, head_sha="b" * 40), jobs, [artifact], False),
            (dict(run, event="pull_request"), jobs, [artifact], False),
            (dict(run, path=".github/workflows/ci.yml"), jobs, [artifact], False),
            (run, [{"jobs": [{"name": "build / build", "status": "completed", "conclusion": "failure"}]}], [artifact], False),
            (run, jobs, [dict(artifact, expired=True)], False),
            (run, jobs, [artifact, dict(artifact, id=102)], False),
        )
        for index, (run_data, job_data, artifacts, accepted) in enumerate(cases):
            with self.subTest(case=index), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                (root / "run.json").write_text(json.dumps(run_data))
                (root / "jobs.json").write_text(json.dumps(job_data))
                (root / "artifacts.json").write_text(json.dumps([{"artifacts": artifacts}]))
                fake = root / "gh"
                fake.write_text(
                    '#!/bin/sh\ncase "$*" in\n'
                    '  *artifacts*) cat "$RUNNER_TEMP/artifacts.json" ;;\n'
                    '  *jobs*) cat "$RUNNER_TEMP/jobs.json" ;;\n'
                    '  *) cat "$RUNNER_TEMP/run.json" ;;\nesac\n'
                )
                fake.chmod(0o755)
                result = subprocess.run(
                    [BASH, "-c", command], capture_output=True, text=True,
                    env=dict(os.environ, PATH=str(root) + os.pathsep + os.environ["PATH"],
                             RUNNER_TEMP=str(root), GITHUB_OUTPUT=str(root / "output"),
                             NATIVE_RUN_ID="42", NATIVE_SOURCE_SHA="a" * 40,
                             REPOSITORY="example/project"),
                )
                self.assertEqual(result.returncode == 0, accepted, result.stderr)
                if accepted:
                    self.assertEqual((root / "output").read_text(), "artifact_id=101\n")

    def test_flutter_upload_does_not_rerun_hooks_or_resend_unknown_outcomes(self) -> None:
        publish = workflow_job(read(WORKFLOW_ROOT / "release-flutter.yml"), "publish")
        extract = publish.split("      - name: Verify and extract Flutter package artifact\n", 1)[1].split("\n      - ", 1)[0]
        receipt = "--receipt target/flutter-package/merman-flutter-package.receipt.json"
        self.assertIn("--archive target/flutter-package/merman-flutter-package.tar.gz", extract)
        self.assertIn(receipt, extract)
        self.assertIn('--source-sha "$SOURCE_SHA" --source-tree "$SOURCE_TREE" --version "$VERSION"', extract)
        self.assertLess(publish.index("flutter_release_archive.py extract"),
                        publish.index("Setup Dart with pub.dev OIDC credentials"))
        self.assertLess(publish.index(receipt), publish.index("--owner flutter"))
        self.assertLess(publish.index("--owner flutter"), publish.index("dart pub publish"))
        self.assertIn('--authentication-tag "$AUTHENTICATION_TAG"', publish)
        self.assertIn('--authentication-sha "$AUTHENTICATION_SHA"', publish)
        self.assertIn("if: ${{ steps.send.outputs.upload == 'true' }}", publish)
        before_send = publish.split("      - name: Reconcile before permitting a pub.dev upload\n", 1)[1].split("\n      - ", 1)[0]
        self.assertLess(before_send.index("reconcile_pub_package"), before_send.index("--owner flutter"))
        self.assertIn("echo 'upload=false'", before_send)
        self.assertIn('        run: dart pub publish --force --from-archive '
                      '"$GITHUB_WORKSPACE/target/flutter-package/merman-flutter-package.tar.gz"\n', publish)
        self.assertNotIn("--skip-validation", publish)
        self.assertNotIn("dart run", publish)
        self.assertNotIn("flutter pub get", publish)
        self.assertFalse((WORKFLOW_ROOT / "release-crates-bootstrap.yml").exists())

    @unittest.skipUnless(BASH, "workflow execution requires Bash")
    def test_flutter_post_publication_only_waits_for_missing_without_resending(self) -> None:
        publish = workflow_job(read(WORKFLOW_ROOT / "release-flutter.yml"), "publish")
        upload = publish.split("      - name: Publish to pub.dev\n", 1)[1].split("\n      - ", 1)[0]
        upload_command = upload.split("        run: ", 1)[1].strip()
        observe = publish.split("      - name: Reconcile exact public package after publication\n", 1)[1]
        self.assertIn("timeout-minutes: 11", observe)
        self.assertIn("working-directory: trusted", observe)
        command = textwrap.dedent(observe.split("        run: |\n", 1)[1])
        stubs = """
        dart() { printf 'publish %s\\n' "$*" >> "$TEST_LOG"; }
        python3() {
          printf 'reconcile %s\\n' "$*" >> "$TEST_LOG"
          if [[ "$TEST_INITIAL_MISSING" == true && ! -e "$TEST_SEEN" ]]; then
            touch "$TEST_SEEN"
            echo missing
            return 0
          fi
          printf '%s\\n' "$TEST_STATE"
          if [[ "$TEST_STATUS" != 0 ]]; then
            echo 'pub.dev reconciliation failed' >&2
          fi
          return "$TEST_STATUS"
        }
        sleep() {
          printf 'sleep %s\\n' "$*" >> "$TEST_LOG"
          SECONDS=$((SECONDS + $1))
        }
        """
        cases = (
            ("exact", False, "exact", 0, 0, 1, 0),
            ("missing-then-exact", True, "exact", 0, 0, 2, 1),
            ("timeout", False, "missing", 0, 1, 21, 20),
            ("unexpected-state", True, "unexpected", 0, 1, 2, 1),
            ("reconcile-error", True, "exact", 7, 7, 2, 1),
            ("content-mismatch", True, "", 1, 1, 2, 1),
        )
        for scenario, initial_missing, state, status, expected_status, polls, waits in cases:
            with self.subTest(scenario=scenario), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                trusted = root / "trusted"
                trusted.mkdir()
                log = root / "calls.log"
                environment = dict(
                    os.environ, GITHUB_WORKSPACE=root.as_posix(), VERSION="0.10.0",
                    TEST_LOG=log.as_posix(), TEST_SEEN=(root / "seen").as_posix(),
                    TEST_INITIAL_MISSING=str(initial_missing).lower(),
                    TEST_STATE=state, TEST_STATUS=str(status),
                )
                result = subprocess.run(
                    [BASH, "-c", textwrap.dedent(stubs) + upload_command + "\n" + command],
                    cwd=trusted, env=environment, capture_output=True, text=True, timeout=15,
                )
                self.assertEqual(result.returncode, expected_status, result.stderr)
                calls = log.read_text().splitlines()
                archive = f"{root.as_posix()}/target/flutter-package/merman-flutter-package.tar.gz"
                self.assertEqual(
                    [call for call in calls if call.startswith("publish ")],
                    [f"publish pub publish --force --from-archive {archive}"],
                )
                self.assertEqual(
                    [call for call in calls if call.startswith("reconcile ")],
                    [f"reconcile -m scripts.reconcile_pub_package --archive {archive} "
                     "--package merman --version 0.10.0"] * polls,
                )
                self.assertEqual([call for call in calls if call.startswith("sleep ")],
                                 ["sleep 30"] * waits)
                if scenario == "timeout":
                    self.assertIn("Timed out waiting", result.stderr)
                elif scenario == "unexpected-state":
                    self.assertIn("Unexpected pub.dev reconciliation state", result.stderr)
                elif status:
                    self.assertIn("pub.dev reconciliation failed", result.stderr)

    def test_apple_floor_uses_real_swift_59_and_retains_apple_consumers(self) -> None:
        workflow = read(CI_WORKFLOW)
        floor = workflow_job(workflow, "apple-swift-5-9-smoke")
        self.assertIn("needs.ci-plan.outputs.platform == 'true'", floor)
        self.assertIn("runs-on: ubuntu-26.04", floor)
        self.assertRegex(floor, r"image: swift:5\.9\.2-jammy@sha256:[0-9a-f]{64}")
        self.assertIn("^Swift version 5\\.9\\.2", floor)
        self.assertIn("swiftc -typecheck -swift-version 5 -module-name Merman", floor)
        self.assertIn('cp "$merman_generated/MermanFFI.h" "$merman_headers/"', floor)
        for source in ("Merman.swift", "MermanResourceContract.swift"):
            self.assertIn(f'"$merman_generated/{source}"', floor)
        self.assertNotIn("build-apple-xcframework.sh", floor)
        self.assertNotIn("macos-14", workflow)

        apple = workflow_job(workflow, "apple-uniffi-smoke")
        self.assertIn("needs.ci-plan.outputs.platform == 'true'", apple)
        self.assertIn("runs-on: macos-26", apple)
        self.assertIn("bash scripts/build-apple-xcframework.sh", apple)
        self.assertIn("scripts/apple_qualify.py", apple)
        self.assertIn("--simulator", apple)
        self.assertIn("MermanAppleSmoke", apple)
        self.assertIn("git diff --exit-code -- platforms/apple/Sources/Merman/Generated", apple)
        self.assertIn('--output-dir "$RUNNER_TEMP/apple-package"', apple)
        self.assertIn('--work-dir "$RUNNER_TEMP/apple-qualification"', apple)
        self.assertIn("${{ runner.temp }}/apple-qualification/qualification.json", apple)
        self.assertNotIn("target/apple-package", apple)
        self.assertNotIn("target/apple-qualification", apple)

    def test_sdk_native_qualification_uses_native_errors_and_relocatable_libraries(self) -> None:
        workflow = read(WORKFLOW_ROOT / "release-sdk.yml")
        package = workflow_job(workflow, "package")
        required_components = tomllib.loads(read(ROOT / "rust-toolchain.toml"))["toolchain"]["components"]
        for job in (package, workflow_job(workflow, "cli-reference")):
            components = next(line for line in job.splitlines() if line.strip().startswith("components:"))
            for component in required_components:
                self.assertIn(component, components)
        self.assertIn("python scripts/sdk_qualify.py", package)
        self.assertIn("if: matrix.platform.target != 'x86_64-apple-darwin'", package)
        self.assertIn(
            "if: matrix.platform.target == 'x86_64-apple-darwin' && steps.cargo-about-cache.outputs.cache-hit != 'true'\n"
            "        run: cargo install --locked cargo-about --version 0.9.3 --features cli",
            package,
        )
        self.assertLess(package.index("run: cargo about --version"), package.index("python scripts/sdk_qualify.py"))
        self.assertNotIn("shell: python", package)
        qualifier = read(ROOT / "scripts/sdk_qualify.py")
        self.assertIn('repo_root / "platforms/wasi/native_smoke.py"', qualifier)
        self.assertIn('DYLD_PRINT_LIBRARIES="1"', qualifier)
        self.assertIn("consumer did not load the extracted SDK", qualifier)
        native_smoke = read(ROOT / "platforms/wasi/native_smoke.py")
        self.assertIn("validate_native_error(", native_smoke)
        self.assertNotIn("validate_error(", native_smoke)
        consumers = read(ROOT / "distribution/sdk/CMakeLists.txt")
        self.assertIn("target_link_libraries(merman-render-static PRIVATE Merman::Static)", consumers)
        self.assertIn("add_test(NAME sdk-render-static COMMAND merman-render-static)", consumers)

    def test_sdk_wasi_qualification_provisions_go_for_both_module_inputs(self) -> None:
        package = workflow_job(read(WORKFLOW_ROOT / "release-sdk.yml"), "package")
        setup = package.split("      - name: Set up Go for WASI qualification\n", 1)[1]
        setup = setup.split("\n      - name: ", 1)[0]
        self.assertIn("if: matrix.platform.kind == 'wasi'", setup)
        self.assertIn("uses: actions/setup-go@", setup)
        self.assertIn('go-version: "1.27.3"', setup)
        for module in ("platforms/wasi/wazero", "distribution/sdk/examples/go-wasi"):
            self.assertIn(f"{module}/go.sum", setup)
        self.assertLess(
            package.index("Set up Go for WASI qualification"),
            package.index("python scripts/sdk_qualify.py"),
        )
        self.assertIn("path: target/workflow-tools", package)
        self.assertIn("python3 target/workflow-tools/scripts/linux_binary_compatibility.py", package)
        self.assertNotIn("path: .workflow-tools", package)

    def test_pull_request_orchestrator_and_reusable_owners_are_read_only(self) -> None:
        for path in [*PR_REACHABLE_WORKFLOWS, WORKFLOW_ROOT / "performance.yml"]:
            text = read(path)
            with self.subTest(workflow=path.name):
                for capability in WRITE_CAPABILITIES:
                    self.assertNotIn(capability, text)
                self.assertNotIn("secrets: inherit", text)
                self.assertNotRegex(text, r"(?m)^\s+environment:\s*(?:$|\S)")
                self.assertGreaterEqual(
                    text.count("persist-credentials: false"),
                    text.count("uses: actions/checkout@"),
                )

    def test_vscode_gnu_baseline_and_independent_contract_gate(self) -> None:
        package = workflow_job(read(WORKFLOW_ROOT / "vscode-extension.yml"), "package")
        self.assertIn("needs: validate-inputs", package)
        self.assertNotIn("needs: [validate-inputs, editor-language-contract]", package)
        self.assertIn("verify-editor-language-contract", workflow_job(read(WORKFLOW_ROOT / "vscode-extension.yml"), "editor-language-contract"))
        for job in (package, workflow_job(read(WORKFLOW_ROOT / "release-preflight.yml"), "vscode-extension-dry-run")):
            self.assertRegex(job, r"os[\"']?:\s*[\"']?ubuntu-24\.04[\"']?[, \n]+[\"']?target[\"']?:\s*[\"']?linux-x64")
            self.assertIn('python-version: "3.15.2"', job)
            self.assertIn("ref: ${{ github.workflow_sha }}", job)
            self.assertIn("sparse-checkout: scripts/linux_binary_compatibility.py", job)
            check = "python3 .workflow-tools/scripts/linux_binary_compatibility.py target/dist/merman-cli target/dist/merman-lsp"
            self.assertIn(check, job)
            self.assertLess(job.index("Build release runtime binaries"), job.index(check))
            self.assertLess(job.index(check), job.index("Stage runtime binaries"))

    def test_native_runtime_builds_exact_profiles_once_before_staging(self) -> None:
        text = read(WORKFLOW_ROOT / "vscode-extension.yml")
        package = workflow_job(text, "package")
        cli = workflow_job(text, "cli-profiles")
        self.assertIn("inputs.check_cli_profiles && !inputs.package_vscode", cli)
        self.assertIn("inputs.package_vscode || inputs.source_sha == ''", package)
        self.assertIn("!cancelled()", package)
        for job in (cli, package):
            self.assertEqual(job.count("artifact_profile_recipe.py cli-analysis --build-host --locked"), 1)
            self.assertEqual(job.count("artifact_profile_recipe.py cli-release --build-host --locked"), 1)
            self.assertIn("scripts/verify_cli_assets.py --require powershell", job)
        self.assertNotIn("os: ubuntu", cli)
        self.assertIn("inputs.check_cli_profiles && runner.os != 'Linux'", package)
        self.assertLess(package.index("artifact_profile_recipe.py cli-analysis"), package.index("artifact_profile_recipe.py lsp-stdio-release"))
        self.assertLess(package.index("artifact_profile_recipe.py lsp-stdio-release"), package.index("artifact_profile_recipe.py cli-release"))
        self.assertLess(package.index("artifact_profile_recipe.py cli-release"), package.index("npm run prepare:binaries"))
        for command in ("npm run check", "npm test", "npm run test:extension-host", "npm run verify:vsix", "npm run smoke:vsix"):
            self.assertIn(command, package)

    def test_standalone_vscode_pins_validated_source_without_blocking_ci(self) -> None:
        text = read(WORKFLOW_ROOT / "vscode-extension.yml")
        validate = workflow_job(text, "validate-inputs")
        self.assertIn("if: ${{ inputs.source_sha == '' }}", validate)
        self.assertIn("source_ref must be a single line", validate)
        self.assertIn("source_ref must be main, refs/heads/main, a version tag", validate)
        self.assertIn("ref: ${{ steps.source.outputs.source_ref }}", validate)
        self.assertIn('source_sha="$(git rev-parse HEAD)"', validate)
        self.assertIn("source_sha: ${{ steps.pin-source.outputs.source_sha }}", validate)
        for name in ("package", "editor-language-contract"):
            job = workflow_job(text, name)
            self.assertIn("!cancelled()", job)
            self.assertIn("inputs.source_sha != '' || needs.validate-inputs.result == 'success'", job)
            self.assertIn("ref: ${{ inputs.source_sha || needs.validate-inputs.outputs.source_sha }}", job)

    def test_cli_container_publication_uses_attested_archives_and_native_smokes(self) -> None:
        text = read(WORKFLOW_ROOT / "release-cli-container.yml")
        self.assertIn("  workflow_dispatch:", text)
        self.assertNotIn("  pull_request:", text)
        self.assertIn("attestations: read", text)
        build = workflow_job(text, "build")
        self.assertIn("ref: ${{ github.workflow_sha }}", build)
        self.assertIn("ref: ${{ needs.prepare.outputs.source_sha }}", build)
        self.assertIn("gh attestation verify release-assets/release-verification.json", build)
        self.assertIn('--source-ref "refs/tags/$RELEASE_TAG"', build)
        for command in ("scripts/cli_container_release.py", "scripts/verify_cli_release_archive.py", "scripts/cli_container_smoke.py"):
            self.assertLess(build.index(command), build.index("docker push"))
        publish = workflow_job(text, "publish-index")
        self.assertIn("needs: [prepare, build]", publish)
        self.assertIn('"$amd64" "$arm64"', publish)
        self.assertNotIn(":latest", text)
        self.assertIn("overwrite: true", build)
        self.assertIn("overwrite: true", workflow_job(read(WORKFLOW_ROOT / "cli-distribution.yml"), "gnu-archives"))

    def test_fontconfig_absence_is_checked_in_the_verified_gnu_archive_image(self) -> None:
        job = workflow_job(read(WORKFLOW_ROOT / "cli-distribution.yml"), "container")
        build, probe = job.split("      - name: Check the archived CLI without the Fontconfig runtime\n", 1)
        self.assertIn("needs: gnu-archives", build)
        self.assertIn("--tag merman-cli:ci container-context", build)
        self.assertIn("--entrypoint sh merman-cli:ci", probe)
        self.assertIn("rm /usr/lib/*-linux-gnu/libfontconfig.so.*", probe)
        self.assertIn("test -s /usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", probe)
        self.assertNotIn("continue-on-error:", job)

    def test_ci_is_the_only_pull_request_entrypoint_for_reusable_owners(self) -> None:
        ci = read(CI_WORKFLOW)
        self.assertIn("  pull_request:\n", ci)
        self.assertIn("  merge_group:\n", ci)
        self.assertNotIn("    paths:\n", ci.split("permissions:", 1)[0])
        for path in PR_REACHABLE_WORKFLOWS[1:]:
            with self.subTest(workflow=path.name):
                self.assertNotIn("  pull_request:", read(path))

    def test_performance_contracts_use_the_workflow_merge_revision(self) -> None:
        workflow = read(WORKFLOW_ROOT / "performance.yml")
        contracts = workflow_job(workflow, "contracts")
        self.assertIn("ref: ${{ inputs.head_ref || github.sha }}", contracts)
        self.assertIn(
            "repository: ${{ inputs.head_repository || github.repository }}",
            contracts,
        )
        self.assertNotIn("github.event.pull_request.head", contracts)

        # Measurements intentionally compare the actual branch revisions.
        for job in ("measurement-plan", "measurement"):
            with self.subTest(job=job):
                self.assertIn(
                    "github.event.pull_request.head.sha", workflow_job(workflow, job)
                )

    def test_weekly_allocation_receipt_observes_drawing_facts_on_both_revisions(self) -> None:
        workflow = read(WORKFLOW_ROOT / "performance.yml")
        measurement = workflow_job(workflow, "measurement")
        recipe = measurement.split("run: &workload_recipe |", 1)[1].split("      - name:", 1)[0]
        self.assertIn("WEEKLY_DRAWINGS: ${{ github.event_name == 'schedule' }}", measurement)
        self.assertIn('drawing_checks=(--check-drawings --chrome "$chrome")', recipe)
        loop = recipe.split("for side in head base; do", 1)[1]
        self.assertIn('npm ci --prefix "$side/tools/mermaid-cli" --ignore-scripts', loop)
        memory, work, retention = (line for line in loop.splitlines() if '"$driver" rust' in line)
        self.assertIn('"${drawing_checks[@]}"', memory)
        self.assertNotIn('drawing_checks', work)
        self.assertNotIn('drawing_checks', retention)
        baseline = workflow_job(workflow, "weekly-baseline")
        self.assertIn("'tools/bench/workload_drawing_browser.mjs'", baseline)
        self.assertIn("'tools/mermaid-cli/package-lock.json'", baseline)

    def test_main_security_calls_the_full_dependency_closure(self) -> None:
        ci = read(CI_WORKFLOW)
        self.assertIn(
            "representative_targets: ${{ github.event_name == 'pull_request' || github.event_name == 'merge_group' }}",
            ci,
        )
        self.assertNotIn("representative_targets: ${{ github.event_name != 'push' }}", ci)

    def test_pr_gate_is_same_run_and_fail_closed(self) -> None:
        ci = read(CI_WORKFLOW)
        self.assertIn("  pr-gate:\n", ci)
        self.assertIn(
            "name: ${{ (github.event_name == 'pull_request' || github.event_name == 'merge_group') && 'pr-gate' || format('{0}-gate', github.event_name) }}",
            ci,
        )
        self.assertNotIn("\n    name: pr-gate\n", ci)
        self.assertIn("if: ${{ always() }}", ci)
        self.assertIn("python3 scripts/ci_plan.py gate", ci)
        self.assertIn("CI_OWNER_SELECTIONS_JSON: ${{ needs.ci-plan.outputs.owners }}", ci)
        self.assertIn(
            'run: python3 scripts/ci_plan.py gate --owners-json "$CI_OWNER_SELECTIONS_JSON" --jobs-json "$CI_JOBS_JSON"',
            ci,
        )
        self.assertNotIn("needs.ci-plan.outputs.plan", ci)
        self.assertNotIn("workflow_run:", ci)
        self.assertNotIn("secrets: inherit", ci)

    def test_pages_credentials_exist_only_in_the_deployment_owner(self) -> None:
        reusable = read(WORKFLOW_ROOT / "pages.yml")
        deployment = read(WORKFLOW_ROOT / "pages-deploy.yml")
        self.assertNotIn("pages: write", reusable)
        self.assertNotIn("id-token: write", reusable)
        self.assertIn("pages: write", deployment)
        self.assertIn("id-token: write", deployment)
        self.assertIn("environment:\n      name: github-pages", deployment)
        self.assertIn("uses: ./.github/workflows/pages.yml", deployment)
        self.assertIn(
            '"distribution/tree-sitter-mermaid/tree-sitter-mermaid.wasm"',
            deployment,
        )
        self.assertIn(
            '"distribution/tree-sitter-mermaid/queries/portable/highlights.scm"',
            deployment,
        )

    def test_publish_workflows_do_not_persist_checkout_tokens(self) -> None:
        for path in PUBLISH_WORKFLOWS:
            text = read(path)
            with self.subTest(workflow=path.name):
                self.assertGreaterEqual(
                    text.count("persist-credentials: false"),
                    text.count("uses: actions/checkout@"),
                )

    def test_credentialled_workflow_actions_use_explicit_versions_or_commits(self) -> None:
        for path in [*PUBLISH_WORKFLOWS, WORKFLOW_ROOT / "pages.yml"]:
            for line_number, line in enumerate(read(path).splitlines(), start=1):
                match = re.search(r"\buses:\s*([^\s#]+)", line)
                if match is None:
                    continue
                reference = match.group(1)
                if reference.startswith("./"):
                    continue
                self.assertIn(
                    "@",
                    reference,
                    f"{path.name}:{line_number} must identify an action ref",
                )
                ref = reference.rsplit("@", 1)[1]
                self.assertRegex(
                    ref,
                    r"^(?:[0-9a-f]{40}|v?\d+\.\d+\.\d+(?:-[-\w.]+)?)$",
                    f"{path.name}:{line_number} needs an explicit action version or commit",
                )

    def test_tree_sitter_mermaid_release_is_protected_and_subdirectory_aware(self) -> None:
        independent = read(WORKFLOW_ROOT / "release-independent-crate.yml")
        workflow = read(WORKFLOW_ROOT / "release-tree-sitter-mermaid.yml")
        verify = workflow_job(workflow, "verify")
        prebuild = workflow_job(workflow, "prebuild")
        assemble = workflow_job(workflow, "assemble")
        attest = workflow_job(workflow, "attest")
        publish_crates = workflow_job(workflow, "publish-crates")
        publish_npm = workflow_job(workflow, "publish-npm")
        publish_github = workflow_job(workflow, "publish-github")

        self.assertNotIn("- tree-sitter-mermaid", independent)
        self.assertIn("tree-sitter-mermaid-v", workflow)
        self.assertIn("publish_github_release:", workflow)
        self.assertIn("default: false", workflow)
        self.assertIn("main is build-only", workflow)
        self.assertIn("publishing requires source_ref to be the matching immutable tag", workflow)
        self.assertIn(
            "a GitHub Release requires registry publication or reconciliation", workflow
        )
        self.assertIn("distribution/tree-sitter-mermaid", workflow)
        self.assertIn('npm_manifest["name"] != "@mermanjs/tree-sitter-mermaid"', verify)
        self.assertIn("npm run prebuild", prebuild)
        self.assertIn("PREBUILDS_ONLY=1 npm run test:node", prebuild)
        self.assertIn("TREE_SITTER_MERMAID_REQUIRE_PREBUILDS=1", assemble)
        self.assertIn(
            "expected_prebuilds=(darwin-arm64 darwin-x64 linux-x64 win32-x64)",
            assemble,
        )
        self.assertIn("-eq 4", assemble)
        self.assertIn('"metadata/provenance.json"', verify)
        self.assertIn('"CMakeLists.txt": cmake.group(1)', verify)
        self.assertIn('"Makefile": make.group(1)', verify)
        self.assertIn(
            "cargo package --locked --no-verify -p tree-sitter-mermaid",
            publish_crates,
        )
        self.assertIn(
            '"$release_dir/tree-sitter-mermaid-$VERSION.crate"', publish_crates
        )
        self.assertIn(
            '"target/package/tree-sitter-mermaid-$VERSION.crate"', publish_crates
        )
        self.assertIn(
            "cargo publish --locked --no-verify -p tree-sitter-mermaid",
            publish_crates,
        )
        self.assertIn(
            "https://crates.io/api/v1/crates/tree-sitter-mermaid/$VERSION/download",
            publish_crates,
        )
        self.assertIn('--user-agent "$registry_user_agent"', publish_crates)
        self.assertIn("npm publish", publish_npm)
        self.assertIn("--provenance", publish_npm)
        self.assertIn("--ignore-scripts", publish_npm)
        self.assertIn(
            'npm view "@mermanjs/tree-sitter-mermaid@$VERSION" dist.tarball',
            publish_npm,
        )
        self.assertIn('"dist-tags.$NPM_DIST_TAG"', publish_npm)
        for publish_job in (publish_crates, publish_npm, publish_github):
            self.assertIn("git/ref/tags/$RELEASE_TAG", publish_job)
            self.assertIn("commits/$RELEASE_TAG", publish_job)
        self.assertRegex(
            attest,
            r"uses: actions/attest@v\d+\.\d+\.\d+(?:\s|$)",
        )
        self.assertIn("attestations: write", attest)
        self.assertIn("gh release create", publish_github)
        self.assertIn("GH_REPO: ${{ github.repository }}", publish_github)
        self.assertIn("verify_existing_release", publish_github)
        self.assertIn("--latest=false", publish_github)
        self.assertIn(
            "if: ${{ inputs.publish && inputs.publish_github_release }}",
            publish_github,
        )
        self.assertIn("environment: crates.io", publish_crates)
        self.assertIn("environment: npm", publish_npm)
        self.assertIn("environment: github-release", publish_github)
        self.assertIn(
            "needs: [validate-inputs, assemble, attest, publish-crates, publish-npm]",
            publish_github,
        )
        self.assertIn("timeout-minutes: 60", verify)
        self.assertNotIn("recovery_run_id:", workflow)
        self.assertNotIn("Verify recovery run identity", workflow)
        self.assertIn("Download native prebuilds from this run", assemble)

    def test_workflow_job_does_not_accept_a_protection_from_another_job(self) -> None:
        workflow = """
jobs:
  wrong-owner:
    environment: npm
  publish-npm:
    runs-on: ubuntu-latest
"""
        self.assertNotIn("environment: npm", workflow_job(workflow, "publish-npm"))

    def test_tree_sitter_owner_runs_its_complete_package_gate(self) -> None:
        ci = read(CI_WORKFLOW)
        workflow = read(WORKFLOW_ROOT / "tree-sitter-mermaid.yml")

        self.assertIn("uses: ./.github/workflows/tree-sitter-mermaid.yml", ci)
        self.assertIn("cargo fmt --all --check", ci)
        self.assertNotIn("cargo fmt --all", workflow)
        self.assertIn("cargo clippy --locked -p tree-sitter-mermaid", workflow)
        self.assertIn("cargo nextest run --locked -p tree-sitter-mermaid", workflow)
        self.assertIn("npm run check:generated --prefix distribution/tree-sitter-mermaid", workflow)
        self.assertIn("npm run test:corpus --prefix distribution/tree-sitter-mermaid", workflow)
        self.assertIn("npm run test:wasm --prefix distribution/tree-sitter-mermaid", workflow)
        self.assertIn("npm run test:package-smoke --prefix distribution/tree-sitter-mermaid", workflow)

    def test_grammar_wasm_jobs_install_the_provenance_pinned_wasi_sdk(self) -> None:
        for workflow, job in (
            ("tree-sitter-mermaid.yml", "linux"),
            ("release-tree-sitter-mermaid.yml", "verify"),
        ):
            with self.subTest(workflow=workflow):
                text = workflow_job(read(WORKFLOW_ROOT / workflow), job)
                self.assertIn("metadata/provenance.json", text)
                self.assertIn('provenance["toolchain"]["wasiSdk"]', text)
                self.assertRegex(
                    text,
                    r"uses: bytecodealliance/setup-wasi-sdk-action@(?:[0-9a-f]{40}|v\d+\.\d+\.\d+)",
                )
                self.assertIn("version: ${{ steps.wasi-version.outputs.version }}", text)
                self.assertIn(
                    "TREE_SITTER_WASI_SDK_PATH: ${{ steps.wasi-sdk.outputs.wasi-sdk-path }}",
                    text,
                )

    def test_workspace_release_accepts_only_canonical_workspace_tags(self) -> None:
        text = read(WORKFLOW_ROOT / "release.yml")
        self.assertIn("      - 'v*'\n", text)
        self.assertNotIn("flutter-v", text.split("  workflow_dispatch:", 1)[0])
        self.assertNotIn("tree-sitter-mermaid-v", text.split("  workflow_dispatch:", 1)[0])

    def test_native_theme_consumer_profiles_enable_dagre_and_system_fonts(self) -> None:
        for name in ("ci.yml", "release-preflight.yml"):
            with self.subTest(workflow=name):
                step = read(WORKFLOW_ROOT / name).split(
                    "      - name: Test native theme consumers\n", 1,
                )[1].split("\n      - name:", 1)[0]
                features = set(step.split("--features ", 1)[1].split()[0].split(","))
                self.assertLessEqual({"layout-dagre", "system-fonts"}, features)

    def test_native_theme_and_export_boundaries_run_in_ci_and_preflight(self) -> None:
        for name, runner, binding_features in (
            ("ci.yml", "cargo nextest run --profile ci", "svg,parity-svg,rough-svg,diagram-flowchart,layout-dagre"),
            ("release-preflight.yml", "cargo nextest run --profile ci", "svg,parity-svg,rough-svg,all-diagrams,layout-dagre"),
        ):
            with self.subTest(workflow=name):
                step = read(WORKFLOW_ROOT / name).split(
                    "      - name: Test native theme rendering and export boundaries\n", 1,
                )[1].split("\n      - name:", 1)[0]
                self.assertNotIn("continue-on-error", step)
                if name == "ci.yml":
                    self.assertIn("if: runner.os == 'Linux'", step)
                else:
                    self.assertNotIn("if:", step)
                self.assertIn("shell: bash", step)
                command = " ".join(step.split("        run: |\n", 1)[1]
                                   .replace("\\\n", " ").split())
                self.assertIn(
                    f"{runner} --locked -p merman-ffi --no-default-features "
                    "--features svg,parity-svg,rough-svg,diagram-flowchart,layout-dagre --test c_consumer_smoke", command,
                )
                self.assertIn(
                    f"{runner} --locked -p merman-render --no-default-features "
                    "--features parity-svg,diagram-pie,diagram-info --test native_theme_canvas", command,
                )
                self.assertIn(
                    f"{runner} --locked -p merman-render --no-default-features "
                    "--features parity-svg,rough-svg,diagram-flowchart,layout-dagre --test flowchart_node_effects", command,
                )
                self.assertIn(
                    f"{runner} --locked -p merman-bindings-core --no-default-features "
                    f"--features {binding_features} --lib", command,
                )
                self.assertIn(
                    f"{runner} --locked -p merman --no-default-features "
                    "--features svg,parity-svg,rough-svg,diagram-flowchart,layout-dagre "
                    "--test theme_font_capability --test flowchart_edge_label_theme", command,
                )
                self.assertNotIn("embedded-fonts", command)

    def test_v2_presets_run_in_ci_and_preflight(self) -> None:
        for name, job in (("ci.yml", "theme-contracts"), ("release-preflight.yml", "versions-and-packages")):
            with self.subTest(workflow=name):
                commands = " ".join(workflow_job(read(WORKFLOW_ROOT / name), job).replace("\\\n", " ").split())
                self.assertIn(
                    "python3 scripts/verify_v2_presets.py --check-colors "
                    "crates/merman-theme-contract/tests/fixtures/preset-colors-v2.json", commands,
                )
                self.assertIn("cargo nextest run --profile ci --locked -p merman-theme-contract", commands)

    def test_render_operation_recipes_enable_required_features_explicitly(self) -> None:
        manifest = tomllib.loads(read(ROOT / "crates/merman/Cargo.toml"))
        required_features = next(
            set(target["required-features"])
            for target in manifest["test"]
            if target["name"] == "render_operation"
        )
        for name in ("ci.yml", "release-preflight.yml"):
            with self.subTest(workflow=name):
                commands = read(WORKFLOW_ROOT / name).replace("\\\n", " ").splitlines()
                selected = [command for command in commands
                            if "--test render_operation" in command]
                self.assertTrue(selected, "render_operation must be selected explicitly")
                for command in selected:
                    self.assertIn("-p merman ", command)
                    self.assertIn("--no-default-features", command)
                    features = set(command.split("--features ", 1)[1].split()[0].split(","))
                    self.assertLessEqual(required_features, features)

    def test_release_gates_attestation_and_publication_on_verified_archives(self) -> None:
        text = read(WORKFLOW_ROOT / "release.yml")
        central = workflow_job(text, "verify-release-archives")
        native = workflow_job(text, "verify-release-archives-native")
        gate = workflow_job(text, "release-verification-gate")
        self.assertIn("name: verified-release-assets", central)
        self.assertIn("if-no-files-found: error", central)
        self.assertIn("ref: ${{ needs.plan.outputs.source_sha }}", native)
        self.assertIn("name: verified-release-assets\n          path: target/verified-release-assets", native)
        self.assertIn("--execute", native)
        self.assertNotIn("continue-on-error:", native)
        verify_bundle = "scripts/release_artifact_bundle.py verify-bundle"
        for job, result in (("verify-release-archives", "CENTRAL_RESULT"),
                            ("verify-release-archives-native", "NATIVE_RESULT")):
            self.assertIn(f"      - {job}\n", gate)
            self.assertIn(f"{result}: ${{{{ needs.{job}.result }}}}", gate)
            self.assertLess(gate.index(f'"${result}" != success'), gate.index(verify_bundle))
        self.assertIn("name: verified-release-assets", gate)
        for job, action in (("attest-release-assets", "uses: actions/attest@"),
                            ("host", "gh release create")):
            consumer = workflow_job(text, job)
            self.assertIn("needs.release-verification-gate.result == 'success'", consumer)
            self.assertIn("name: verified-release-assets", consumer)
            self.assertIn('--version "$RELEASE_VERSION" --source-sha "$SOURCE_SHA"', consumer)
            self.assertLess(consumer.index(verify_bundle), consumer.index(action))

    @unittest.skipUnless(BASH, "workflow command requires Bash")
    def test_native_archive_command_executes_the_verified_archive_and_propagates_failure(self) -> None:
        native = workflow_job(read(WORKFLOW_ROOT / "release.yml"), "verify-release-archives-native")
        step = native.split("      - name: Execute final product archive\n", 1)[1]
        command = textwrap.dedent(step.split("        run: |\n", 1)[1].split("\n      - ", 1)[0])
        with tempfile.TemporaryDirectory(prefix="merman release step ") as temporary:
            root = Path(temporary)
            verifier = root / "record arguments.py"
            verifier.write_text(
                "import json, os, sys\n"
                "with open(os.environ['ARGUMENT_LOG'], 'a') as log:\n"
                "    log.write(json.dumps(sys.argv[1:]) + '\\n')\n"
                "sys.exit(int(os.environ['VERIFY_EXIT']))\n",
                encoding="utf-8",
            )
            for package, target, exit_code in (
                ("merman-cli", "x86_64-unknown-linux-gnu", 0),
                ("merman-cli", "aarch64-apple-darwin", 0),
                ("merman-lsp", "x86_64-pc-windows-msvc", 0),
                ("merman-cli", "x86_64-unknown-linux-gnu", 7),
            ):
                with self.subTest(package=package, target=target, exit_code=exit_code):
                    log = root / f"{package}-{target}-{exit_code}.jsonl"
                    result = subprocess.run(
                        [BASH, "-c", command], cwd=root, capture_output=True, text=True,
                        env={**os.environ, "PACKAGE": package, "TARGET": target, "VERIFIER": str(verifier),
                             "GITHUB_WORKSPACE": str(root), "RELEASE_VERSION": "1.2.3",
                             "ARGUMENT_LOG": str(log), "VERIFY_EXIT": str(exit_code)},
                    )
                    self.assertEqual(result.returncode, exit_code, result.stderr)
                    calls = [json.loads(line) for line in log.read_text().splitlines()]
                    extension = "zip" if "windows" in target else "tar.xz"
                    archive = f"target/verified-release-assets/{package}-{target}.{extension}"
                    self.assertEqual(calls, [
                        [archive, "--checksum", archive + ".sha256", "--target", target,
                         "--version", "1.2.3", "--repo-root", str(root), "--execute"],
                    ])

    def test_crates_publish_uses_trusted_receipt_operator_and_immutable_source(self) -> None:
        text = read(WORKFLOW_ROOT / "release-crates.yml")
        self.assertIn("ref: ${{ github.workflow_sha }}", text)
        self.assertIn("trusted/scripts/crates_io_release.py publish-receipted", text)
        self.assertIn("--source-tree \"$SOURCE_TREE\"", text)
        self.assertIn("Upload crates.io receipts", text)
        self.assertIn("recovery_run_id:", text)
        self.assertIn("Download prior crates.io receipts for recovery", text)
        self.assertIn("--recovery-receipts-dir recovery-receipts", text)
        self.assertIn("source_ref must be the matching immutable release tag", text)
        self.assertNotIn("reviewed full commit SHA", text)
        publish = workflow_job(text, "publish")
        self.assertIn("git/ref/tags/$RELEASE_TAG", publish)
        self.assertIn("commits/$RELEASE_TAG", publish)
        self.assertIn('test "$observed" = "$SOURCE_SHA"', publish)
        self.assertNotIn('default: "main"', text)
        self.assertNotIn('SOURCE_REF" == "main"', text)
        self.assertNotIn("cargo yank", text)
        self.assertNotIn("--token \"$CARGO_REGISTRY_TOKEN\"", text)

    def test_release_preflight_keeps_prerelease_and_reference_gates(self) -> None:
        preflight = read(WORKFLOW_ROOT / "release-preflight.yml")
        crates = read(WORKFLOW_ROOT / "release-crates.yml")
        self.assertIn("mermaid-reference-materialized:", preflight)
        self.assertIn("verify-mermaid-reference --materialized", preflight)
        self.assertIn("MERMAID_REFERENCE_BUNDLE.json", preflight)
        self.assertIn("--filter=blob:none", preflight)
        self.assertIn("npm ci --ignore-scripts --prefix playground", preflight)
        for workflow_name, text in (
            ("release-preflight.yml", preflight),
            ("release-crates.yml", crates),
        ):
            with self.subTest(workflow=workflow_name):
                self.assertIn("scripts/verify_prerelease_compatibility.py", text)
                self.assertIn("previous_tag=", text)

    @unittest.skipUnless(BASH, "workflow execution requires Bash")
    def test_prerelease_workflows_scope_the_accepted_transition(self) -> None:
        for workflow in ("release-preflight.yml", "release-crates.yml"):
            step = read(WORKFLOW_ROOT / workflow).split(
                "        id: prerelease_compatibility", 1
            )[1]
            command = textwrap.dedent(
                step.split("        run: |\n", 1)[1].split("\n      - ", 1)[0]
            )
            for version, previous, accepted in (
                ("0.8.0-alpha.7", "v0.8.0-alpha.6", True),
                ("0.8.0-alpha.8", "v0.8.0-alpha.7", False),
                ("0.8.0-alpha.7", "v0.8.0-alpha.5", False),
                ("0.8.0-alpha.7", "", False),
            ):
                with self.subTest(workflow=workflow, version=version, previous=previous):
                    environment = dict(os.environ, VERSION=version, TEST_PREVIOUS=previous)
                    result = subprocess.run(
                        [BASH, "-c", 'git() { printf "%s\\n" "$TEST_PREVIOUS"; }; '
                         'python3() { printf "%s\\n" "$@"; };\n' + command],
                        env=environment, capture_output=True, text=True, check=True,
                    )
                    arguments = result.stdout.splitlines()
                    self.assertEqual(arguments[:3], [
                        "scripts/verify_prerelease_compatibility.py", "--version", version,
                    ])
                    if previous:
                        self.assertEqual(arguments[3:5], ["--previous-version", previous[1:]])
                        self.assertEqual(arguments[5:], ["--accept-alpha6-transition"] if accepted else [])
                    else:
                        self.assertEqual(arguments[3:], ["--allow-missing-previous"])

    def test_crates_oidc_is_restricted_to_protected_publish_jobs(self) -> None:
        for filename, publish_job in (
            ("release-crates.yml", "publish"),
            ("release-independent-crate.yml", "publish"),
            ("release-tree-sitter-mermaid.yml", "publish-crates"),
        ):
            text = read(WORKFLOW_ROOT / filename)
            protected = workflow_job(text, publish_job)
            with self.subTest(workflow=filename):
                self.assertIn("environment: crates.io", protected)
                self.assertIn("id-token: write", protected)
                self.assertNotIn("secrets.CARGO_REGISTRY_TOKEN", protected)
                if filename != "release-tree-sitter-mermaid.yml":
                    self.assertNotIn("id-token: write", workflow_job(text, "preflight"))

    def test_roughr_semver_gate_is_pinned_before_publication(self) -> None:
        workflows = {
            WORKFLOW_ROOT / "release-preflight.yml": (
                "cargo semver-checks check-release -p roughr-merman --color always",
                "python3 scripts/crates_io_release.py preflight-initial",
            ),
            WORKFLOW_ROOT / "release-independent-crate.yml": (
                'cargo semver-checks check-release -p "$PACKAGE" --color always',
                "python3 scripts/crates_io_release.py publish-independent",
            ),
        }
        for path, (semver_command, publication_command) in workflows.items():
            text = read(path)
            with self.subTest(workflow=path.name):
                self.assertIn("tool: cargo-semver-checks@0.51.0", text)
                self.assertIn(semver_command, text)
                self.assertLess(
                    text.index("cargo semver-checks check-release"),
                    text.index(publication_command),
                )
        crates_release = read(WORKFLOW_ROOT / "release-crates.yml")
        self.assertNotIn("cargo semver-checks check-release", crates_release)
        self.assertNotIn("scripts/release_registry_dependents.py", crates_release)

    def test_release_preflight_requires_dated_changelog_projections(self) -> None:
        text = read(WORKFLOW_ROOT / "release-preflight.yml")
        self.assertIn(
            'scripts/verify_release_changelog.py --version "$VERSION" --require-date',
            text,
        )

    def test_release_preflight_executes_linux_and_macos_archives_before_publication(self) -> None:
        text = read(WORKFLOW_ROOT / "release-preflight.yml")
        native = workflow_job(text, "cli-and-lsp-archives")
        for capability in WRITE_CAPABILITIES:
            self.assertNotIn(capability, native)
        self.assertNotIn("environment:", native)
        self.assertNotIn("continue-on-error:", native)
        self.assertIn("ref: ${{ needs.validate-inputs.outputs.source_sha }}", native)
        for target, runner in (
            ("x86_64-unknown-linux-gnu", "ubuntu-24.04"),
            ("aarch64-unknown-linux-gnu", "ubuntu-24.04-arm"),
            ("x86_64-apple-darwin", "macos-26-intel"),
            ("aarch64-apple-darwin", "macos-26"),
        ):
            self.assertIn(f"- target: {target}\n            runner: {runner}", native)
        self.assertIn("runs-on: ${{ matrix.runner }}", native)
        self.assertIn('dist plan "--tag=$RELEASE_TAG" --output-format=json', native)
        self.assertIn("scripts/release_artifact_bundle.py verify-plan", native)
        self.assertIn('--runner "$NATIVE_RUNNER"', native)
        self.assertIn('--target="$TARGET"', native)
        self.assertIn("--artifacts=local", native)
        self.assertLess(native.index("verify-plan"), native.index("dist build"))
        self.assertIn("scripts/verify_cli_release_archive.py", native)
        self.assertIn("scripts/verify_lsp_release_archive.py", native)
        self.assertIn(
            "- name: Prepare ARM64 system resource probes\n        if: matrix.target == 'aarch64-unknown-linux-gnu'",
            native,
        )
        self.assertIn('openssl verify -CAfile /etc/ssl/certs/ca-certificates.crt', native)
        self.assertEqual(native.count("--execute"), 2)
        self.assertIn("if-no-files-found: error", native)
        self.assertNotIn("dist host", native)
        self.assertNotIn("dist build", workflow_job(text, "versions-and-packages"))

    @unittest.skipUnless(BASH, "workflow execution requires bash")
    def test_preflight_executes_native_archive_verifiers_and_propagates_failures(self) -> None:
        native = workflow_job(read(WORKFLOW_ROOT / "release-preflight.yml"), "cli-and-lsp-archives")
        step = native.split("      - name: Execute final native archives\n", 1)[1]
        command = textwrap.dedent(step.split("        run: |\n", 1)[1].split("\n      - ", 1)[0])
        with tempfile.TemporaryDirectory(prefix="merman preflight archives ") as temporary:
            root = Path(temporary)
            scripts = root / "scripts"
            scripts.mkdir()
            # Execute the actual workflow shell with recording boundary programs.
            verifier = (
                "import json, os, sys\n"
                "with open(os.environ['ARGUMENT_LOG'], 'a') as log:\n"
                "    log.write(json.dumps(sys.argv) + '\\n')\n"
                "sys.exit(7 if os.environ['FAIL_ARGUMENT'] in sys.argv else 0)\n"
            )
            for product in ("cli", "lsp"):
                (scripts / f"verify_{product}_release_archive.py").write_text(verifier, encoding="utf-8")
            for target, failure in (
                ("x86_64-unknown-linux-gnu", ""),
                ("aarch64-unknown-linux-gnu", ""),
                ("x86_64-apple-darwin", ""),
                ("aarch64-apple-darwin", ""),
                ("x86_64-unknown-linux-gnu", "scripts/verify_cli_release_archive.py"),
                ("aarch64-unknown-linux-gnu", "scripts/verify_lsp_release_archive.py"),
            ):
                with self.subTest(target=target, failure=failure):
                    log = root / f"calls-{target}-{Path(failure).name}.jsonl"
                    result = subprocess.run(
                        [BASH, "-c", command], cwd=root, capture_output=True, text=True,
                        env={**os.environ, "TARGET": target, "VERSION": "1.2.3",
                             "RUNNER_TEMP": str(root), "ARGUMENT_LOG": str(log),
                             "FAIL_ARGUMENT": failure},
                    )
                    self.assertEqual(result.returncode, 7 if failure else 0, result.stderr)
                    calls = [json.loads(line) for line in log.read_text().splitlines()]
                    def expected_call(product: str, extra: list[str]) -> list[str]:
                        archive = f"target/distrib/merman-{product}-{target}.tar.xz"
                        return [f"scripts/verify_{product}_release_archive.py", archive,
                                "--checksum", archive + ".sha256", "--target", target,
                                "--version", "1.2.3", "--repo-root", ".", "--execute", *extra]
                    resource_args = []
                    if target == "aarch64-unknown-linux-gnu":
                        resource_args = ["--resource-certificate", f"{root}/merman-resource.crt",
                                         "--resource-key", f"{root}/merman-resource.key"]
                    expected = [expected_call("cli", resource_args)]
                    if not failure or failure == "scripts/verify_lsp_release_archive.py":
                        expected.append(expected_call("lsp", []))
                    self.assertEqual(calls, expected)

    def test_linux_release_builds_and_executes_on_glibc_239_baseline(self) -> None:
        dist = tomllib.loads(read(ROOT / "dist-workspace.toml"))["dist"]
        runners = dist["github-custom-runners"]
        self.assertEqual(runners["x86_64-unknown-linux-gnu"], "ubuntu-24.04")
        self.assertEqual(
            runners["aarch64-unknown-linux-gnu"],
            {"runner": "ubuntu-24.04-arm", "host": "aarch64-unknown-linux-gnu"},
        )
        release = read(WORKFLOW_ROOT / "release.yml")
        native = workflow_job(release, "verify-release-archives-native")
        for target, runner in (
            ("x86_64-unknown-linux-gnu", "ubuntu-24.04"),
            ("aarch64-unknown-linux-gnu", "ubuntu-24.04-arm"),
        ):
            self.assertEqual(native.count(f"target: {target}\n            runner: {runner}"), 2)
        local = workflow_job(release, "build-local-artifacts")
        preflight = workflow_job(
            read(WORKFLOW_ROOT / "release-preflight.yml"), "cli-and-lsp-archives"
        )
        for job in (local, native, preflight):
            self.assertIn("uses: actions/setup-python@v7.1.0", job)
            self.assertIn("python-version: '3.15.2'", job)
        for job in (local, preflight):
            glibc_step = job.split("      - name: Verify GNU glibc compatibility\n", 1)[1].split("\n      - ", 1)[0]
            self.assertIn("if: runner.os == 'Linux'", glibc_step)
            self.assertIn("scripts/linux_binary_compatibility.py", glibc_step)
            self.assertLess(job.index("dist build"), job.index("linux_binary_compatibility.py"))


    def test_cli_registry_validation_does_not_gate_binary_publication(self) -> None:
        release = read(WORKFLOW_ROOT / "release.yml")
        host = workflow_job(release, "host")
        self.assertNotIn("generate-cli-registry-candidates", release)
        self.assertIn("needs.release-verification-gate.result == 'success'", host)
        self.assertIn("needs.attest-release-assets.result == 'success'", host)

    def test_cli_registry_candidates_use_published_attested_bytes_without_write_access(self) -> None:
        workflow = read(WORKFLOW_ROOT / "release-cli-registries.yml")
        self.assertIn("  workflow_dispatch:", workflow)
        for capability in WRITE_CAPABILITIES:
            self.assertNotIn(capability, workflow)
        for forbidden in ("cargo build", "dist build", "gh release create", "continue-on-error:"):
            self.assertNotIn(forbidden, workflow)
        prepare = workflow_job(workflow, "prepare")
        self.assertIn(".draft == false and .prerelease == false", prepare)
        self.assertIn("ref: ${{ github.workflow_sha }}\n          fetch-depth: 0", prepare)
        self.assertIn('gh api "repos/$GH_REPO/commits/refs/tags/$RELEASE_TAG" --jq .sha', prepare)
        self.assertIn("ref: ${{ steps.release.outputs.source_sha }}", prepare)
        self.assertIn('gh release download "$RELEASE_TAG"', prepare)
        self.assertIn("gh attestation verify release-assets/release-verification.json", prepare)
        self.assertIn('--signer-workflow "$GH_REPO/.github/workflows/release.yml"', prepare)
        self.assertIn('--version "$RELEASE_VERSION" --source-sha "$SOURCE_SHA"', prepare)
        self.assertIn("--repo-root release-source", prepare)
        self.assertIn(
            "          verifier=scripts/release_artifact_bundle.py\n"
            '          if git merge-base --is-ancestor "$SOURCE_SHA" "$GITHUB_WORKFLOW_SHA"; then\n'
            '            verifier="release-source/$verifier"\n'
            "          fi\n"
            '          python3 "$verifier" verify-bundle release-assets',
            prepare,
        )
        self.assertLess(prepare.index("gh attestation verify"), prepare.index("path: release-source"))
        self.assertLess(prepare.index("verify-bundle"), prepare.index("python3 scripts/generate_cli_registry_candidates.py"))
        winget = workflow_job(workflow, "winget")
        scoop = workflow_job(workflow, "scoop")
        for job in (winget, scoop):
            self.assertIn("needs: prepare", job)
            self.assertIn("if-no-files-found: error", job)
        self.assertIn("winget/manifests/l/Latias94/MermanCLI/$env:RELEASE_VERSION", winget)
        self.assertIn("if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }", winget)
        self.assertIn("Test-Json", scoop)
        self.assertIn("-SchemaFile scoop-schema/schema.json", scoop)

    def test_winget_validation_requires_installation_before_uploading_evidence(self) -> None:
        winget = workflow_job(read(WORKFLOW_ROOT / "release-cli-registries.yml"), "winget")
        install = winget.index("winget.exe install")
        smoke = winget.index("shell: python\n        run:")
        upload = winget.index("uses: actions/upload-artifact@")
        self.assertLess(winget.index("winget.exe validate"), install)
        self.assertLess(install, smoke)
        self.assertLess(smoke, upload)
        self.assertIn("--scope user", winget)
        self.assertIn("--accept-package-agreements --accept-source-agreements", winget)
        for bypass in ("--skip-dependencies", "--ignore-security-hash", "continue-on-error:"):
            self.assertNotIn(bypass, winget)

    def test_npm_publish_provenance_cannot_be_disabled_by_repository_config(self) -> None:
        paths = [
            ROOT / ".npmrc",
            ROOT / "platforms" / "web" / ".npmrc",
            ROOT / "platforms" / "node" / ".npmrc",
            WORKFLOW_ROOT / "release-web.yml",
            WORKFLOW_ROOT / "release-node.yml",
            WORKFLOW_ROOT / "release-tree-sitter-mermaid.yml",
        ]
        for path in paths:
            if path.exists():
                with self.subTest(path=path.relative_to(ROOT).as_posix()):
                    assert_no_npm_provenance_disable(self, read(path))

    def test_preflight_installs_npm_before_host_package_commands(self) -> None:
        text = read(WORKFLOW_ROOT / "release-preflight.yml")
        for name in (
            "mermaid-reference-materialized", "web-npm-dry-run", "node-loader-package",
            "node-wasm-package", "node-platform-package", "vscode-extension-dry-run",
        ):
            with self.subTest(job=name):
                job = workflow_job(text, name)
                steps = re.split(r"(?m)^      - name: ", job)
                setup = next(i for i, step in enumerate(steps) if step.startswith("Setup Node"))
                install = steps[setup + 1]
                self.assertTrue(install.startswith("Install npm toolchain\n"))
                self.assertIn(
                    "npm install --global --ignore-scripts --registry=https://registry.npmjs.org/ npm@12.2.2",
                    install,
                )
                setup_if = re.findall(r"(?m)^        if: (.+)$", steps[setup])
                self.assertEqual(re.findall(r"(?m)^        if: (.+)$", install), setup_if)

    def test_release_package_workflows_pin_node_toolchain(self) -> None:
        expected = 'node-version: "26.13.0"'
        for path in (
            WORKFLOW_ROOT / "release-web.yml",
            WORKFLOW_ROOT / "release-node.yml",
            WORKFLOW_ROOT / "release-preflight.yml",
        ):
            text = read(path)
            with self.subTest(path=path.name):
                self.assertIn(expected, text)
                self.assertNotIn('node-version: "26"', text)
        for path in (
            WORKFLOW_ROOT / "release-node.yml",
            WORKFLOW_ROOT / "release-preflight.yml",
        ):
            text = read(path)
            with self.subTest(path=path.name, image="docker-defaults"):
                self.assertIn("--file platforms/node/Dockerfile.musl", text)
                self.assertIn("--file platforms/node/Dockerfile.gnu", text)
                self.assertNotIn("--build-arg NODE_IMAGE=", text)
                self.assertNotIn("--build-arg RUST_IMAGE=", text)

        gnu = read(ROOT / "platforms/node/Dockerfile.gnu")
        self.assertIn("ARG NODE_IMAGE=node:24.13.1-bullseye", gnu)
        self.assertIn("FROM ${NODE_IMAGE}", gnu)
        musl = read(ROOT / "platforms/node/Dockerfile.musl")
        self.assertIn("ARG NODE_IMAGE=node:26.13.0-alpine3.24", musl)
        ci = workflow_job(read(CI_WORKFLOW), "node-contracts")
        self.assertNotIn("--build-arg NODE_IMAGE=", ci)
        self.assertNotIn("--build-arg RUST_IMAGE=", ci)

        for package_json in [
            ROOT / "platforms" / "web" / "package.json",
            ROOT / "platforms" / "node" / "package.json",
        ]:
            manifest = json.loads(read(package_json))
            self.assertIsNot(manifest.get("publishConfig", {}).get("provenance"), False)

    def test_npm_manual_publish_requires_an_immutable_source(self) -> None:
        for workflow in ("release-web.yml", "release-node.yml"):
            text = read(WORKFLOW_ROOT / workflow)
            with self.subTest(workflow=workflow):
                self.assertIn("publish_to_npm:", text)
                self.assertIn("default: false", text)
                self.assertIn("DISPATCH_PUBLISH_TO_NPM", text)
                self.assertIn("main is allowed only for a non-publishing build", text)
                self.assertRegex(text, r"\[\[ \"\$SOURCE_REF\" =~ \^\[0-9a-f\]\{40\}\$ \]\]")

    def test_release_assets_fail_closed_without_clobber(self) -> None:
        for path in (
            WORKFLOW_ROOT / "release-android.yml",
            WORKFLOW_ROOT / "release-apple.yml",
            WORKFLOW_ROOT / "release-python.yml",
        ):
            text = read(path)
            with self.subTest(workflow=path.name):
                self.assertNotIn("--clobber", text)
                self.assertIn("gh release upload", text)
                if path.name == "release-python.yml":
                    self.assertNotIn("gh release download", text)
                    self.assertIn('cmp "$asset" "$existing_dir/$name"', text)

    def test_apple_publication_serializes_the_tag_and_checks_ios_consumers(self) -> None:
        owner = read(WORKFLOW_ROOT / "release-apple.yml")
        self.assertIn("group: release-apple-${{ inputs.release_tag }}", owner)
        self.assertIn("cancel-in-progress: false", owner)
        for workflow in ("release-apple.yml", "release-preflight.yml"):
            job = "build" if workflow == "release-apple.yml" else "apple-xcframework"
            text = workflow_job(read(WORKFLOW_ROOT / workflow), job)
            self.assertIn("scripts/apple_qualify.py", text)
            self.assertIn("--simulator --compare-original", text)

    @unittest.skipUnless(BASH, "requires Bash")
    def test_apple_upload_recovers_only_matching_original_artifacts(self) -> None:
        workflow = read(WORKFLOW_ROOT / "release-apple.yml")
        step = workflow.split("        id: upload-release-assets\n", 1)[1]
        step = step.split("\n      - name:", 1)[0]
        command = textwrap.dedent(step.split("        run: |\n", 1)[1])
        gh_stub = """
        gh() {
          if [ "$1" = 'api' ]; then
            printf '%s\\n' "$SOURCE_SHA"
          elif [ "$1 $2" = 'release view' ]; then
            if [ "$5" = 'isDraft' ]; then
              printf '%s\\n' "${TEST_DRAFT:-false}"
            else
              for file in "$TEST_PUBLIC/"*; do
                if [ -f "$file" ]; then basename "$file"; fi
              done
            fi
          elif [ "$1 $2" = 'release download' ]; then
            local destination='' pattern=''
            shift 3
            while [ "$#" -gt 0 ]; do
              case "$1" in
                --dir) destination="$2"; shift 2 ;;
                --pattern) pattern="$2"; shift 2 ;;
                *) return 1 ;;
              esac
            done
            cp "$TEST_PUBLIC/$pattern" "$destination/"
          elif [ "$1 $2" = 'release upload' ]; then
            shift 3
            for file in "$@"; do
              local name="${file##*/}"
              test ! -e "$TEST_PUBLIC/$name" || return 1
              cp "$file" "$TEST_PUBLIC/$name"
              printf '%s\\n' "$name" >> "$TEST_UPLOAD_LOG"
              if [ "${TEST_FAIL_UPLOAD:-0}" = '1' ]; then return 1; fi
            done
          else
            return 1
          fi
        }
        """
        archive = "Merman.xcframework-v0.9.3.zip"
        files = apple_release_files()
        scenarios = (
            "empty", "zip-only", "checksum-only", "complete",
            "partial-upload", "draft", *(f"different:{name}" for name in files),
        )
        for scenario in scenarios:
            with self.subTest(scenario=scenario), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                producer = root / "platforms" / "apple"
                producer.mkdir(parents=True)
                public = root / "public"
                public.mkdir()
                for name, payload in files.items():
                    (producer / name).write_bytes(payload)
                    if (
                        scenario in {"complete", "draft"} or scenario.startswith("different:")
                        or (scenario == "zip-only" and name == archive)
                        or (scenario == "checksum-only" and name != archive)
                    ):
                        (public / name).write_bytes(payload)
                if scenario.startswith("different:"):
                    changed = scenario.split(":", 1)[1]
                    (public / changed).write_bytes(b"unrelated build")
                log = root / "uploads.txt"
                environment = dict(
                    os.environ,
                    SOURCE_SHA="a" * 40,
                    RELEASE_TAG="v0.9.3",
                    GITHUB_REPOSITORY="Latias94/merman",
                    TEST_PUBLIC=str(public),
                    TEST_UPLOAD_LOG=str(log),
                    TEST_FAIL_UPLOAD="1" if scenario == "partial-upload" else "0",
                    TEST_DRAFT="true" if scenario == "draft" else "false",
                )
                def execute() -> subprocess.CompletedProcess[str]:
                    return subprocess.run(
                        [BASH, "-c", textwrap.dedent(gh_stub) + command],
                        cwd=root, env=environment, capture_output=True, text=True, check=False,
                    )
                result = execute()
                if scenario.startswith("different:") or scenario == "draft":
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse(log.exists())
                    continue
                if scenario == "partial-upload":
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(len(log.read_text().splitlines()), 1)
                    environment["TEST_FAIL_UPLOAD"] = "0"
                    result = execute()
                self.assertEqual(result.returncode, 0, result.stderr)
                for name, payload in files.items():
                    self.assertEqual((public / name).read_bytes(), payload)
                expected = (0 if scenario == "complete" else len(files) - 1 if scenario == "zip-only"
                            else 1 if scenario == "checksum-only" else len(files))
                uploaded = log.read_text().splitlines() if log.exists() else []
                self.assertEqual(len(uploaded), expected)
                self.assertEqual(len(set(uploaded)), expected)

    @unittest.skipUnless(BASH and shutil.which("sha256sum"), "requires Bash and sha256sum")
    def test_apple_delivery_requires_all_seven_exact_public_downloads(self) -> None:
        workflow = read(WORKFLOW_ROOT / "release-apple.yml")
        step = workflow.split("        id: verify-published\n", 1)[1]
        command = textwrap.dedent(step.split("        run: |\n", 1)[1])
        self.assertNotIn("GH_TOKEN:", step)
        download_stub = """
        gh() {
          echo 'Public verification must not use authenticated gh downloads' >&2
          return 1
        }
        curl() {
          if [ "${TEST_BLOCK_PUBLIC:-0}" = '1' ]; then return 22; fi
          local destination='' name=''
          while [ "$#" -gt 0 ]; do
            case "$1" in
              --output) destination="$2"; shift 2 ;;
              https://*) name="${1##*/}"; shift ;;
              *) shift ;;
            esac
          done
          cp "$TEST_PUBLIC/$name" "$destination"
        }
        """
        files = apple_release_files()
        scenarios = ("matching", "changed-pair", "public-404",
                     *(f"{mutation}:{name}" for mutation in ("missing", "changed") for name in files))
        for scenario in scenarios:
            with self.subTest(scenario=scenario), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                producer = root / "platforms" / "apple"
                producer.mkdir(parents=True)
                public = root / "public"
                public.mkdir()
                for name, payload in files.items():
                    (producer / name).write_bytes(payload)
                    (public / name).write_bytes(payload)
                if scenario.startswith("missing:"):
                    (public / scenario.split(":", 1)[1]).unlink()
                elif scenario.startswith("changed:"):
                    (public / scenario.split(":", 1)[1]).write_bytes(b"different public payload")
                elif scenario == "changed-pair":
                    archive = "Merman.xcframework-v0.9.3.zip"
                    changed = b"different public archive"
                    (public / archive).write_bytes(changed)
                    (public / f"{archive}.checksum").write_text(
                        f"{hashlib.sha256(changed).hexdigest()}  {archive}\n"
                    )
                summary = root / "summary.md"
                result = subprocess.run(
                    [BASH, "-c", textwrap.dedent(download_stub) + command],
                    cwd=root,
                    env=dict(
                        os.environ,
                        RELEASE_TAG="v0.9.3",
                        SOURCE_SHA="a" * 40,
                        GH_REPO="Latias94/merman",
                        TEST_PUBLIC=str(public),
                        TEST_BLOCK_PUBLIC="1" if scenario == "public-404" else "0",
                        GITHUB_STEP_SUMMARY=str(summary),
                    ),
                    capture_output=True,
                    text=True,
                    check=False,
                )
                if scenario == "matching":
                    self.assertEqual(result.returncode, 0, result.stderr)
                    report = summary.read_text()
                    self.assertIn("Apple delivery verified", report)
                    for name in files:
                        self.assertIn(f"v0.9.3/{name}", report)
                else:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse(summary.exists())

    @unittest.skipUnless(BASH and shutil.which("jq"), "requires Bash and jq")
    def test_python_upload_recovers_only_matching_original_public_wheels(self) -> None:
        workflow = read(WORKFLOW_ROOT / "release-python.yml")
        owner = workflow_job(workflow, "github-release")
        self.assertIn("Upload Python wheels to GitHub Release", owner)
        self.assertNotIn("Create GitHub Release", owner)
        step = owner.split("        id: upload-release-assets\n", 1)[1]
        command = textwrap.dedent(step.split("        run: |\n", 1)[1])
        self.assertIn("curl --disable --fail --location", command)
        self.assertIn("--proto '=https' --proto-redir '=https'", command)
        self.assertNotIn("Authorization:", command)
        stubs = """
        gh() {
          if [ "$1" = 'api' ]; then
            case "$2" in
              "repos/$GITHUB_REPOSITORY/git/ref/tags/$RELEASE_TAG") return 0 ;;
              "repos/$GITHUB_REPOSITORY/commits/$RELEASE_TAG") printf '%s\\n' "$TEST_TAG_SHA" ;;
              "repos/$GITHUB_REPOSITORY/releases/tags/$RELEASE_TAG")
                [ "$TEST_NO_RELEASE" = '0' ] || return 22
                cat "$TEST_RELEASE_JSON" ;;
              *) return 1 ;;
            esac
          elif [ "$1 $2" = 'release upload' ]; then
            [ "$#" -gt 3 ] || return 1
            shift 3
            for file in "$@"; do
              local name="${file##*/}"
              test ! -e "$TEST_PUBLIC/$name" || return 1
              cp "$file" "$TEST_PUBLIC/$name"
              printf '%s\\n' "$name" >> "$TEST_UPLOAD_LOG"
              if [ "$TEST_FAIL_UPLOAD" = '1' ]; then return 1; fi
            done
          else
            return 1
          fi
        }
        curl() {
          [ "$1" = '--disable' ] || return 1
          local destination='' name=''
          while [ "$#" -gt 0 ]; do
            case "$1" in
              --disable|--fail|--location|--silent|--show-error) shift ;;
              --proto|--proto-redir) [ "$2" = '=https' ] || return 1; shift 2 ;;
              --connect-timeout|--max-time) shift 2 ;;
              --output) destination="$2"; shift 2 ;;
              "https://github.com/$GH_REPO/releases/download/$RELEASE_TAG/"*) name="${1##*/}"; shift ;;
              *) return 1 ;;
            esac
          done
          printf '%s\\n' "$name" >> "$TEST_DOWNLOAD_LOG"
          [ "$name" != "$TEST_BLOCK_PUBLIC" ] || return 22
          if [ "$name" = "$TEST_CHANGE_PUBLIC" ]; then
            printf 'different public bytes' > "$destination"
          else
            cp "$TEST_PUBLIC/$name" "$destination"
          fi
        }
        """
        files = {
            "merman-0.9.3-py3-none-macosx_11_0_arm64.whl": b"qualified macOS wheel",
            "merman-0.9.3-py3-none-manylinux_2_28_x86_64.whl": b"qualified Linux wheel",
            "merman-0.9.3-py3-none-win_amd64.whl": b"qualified Windows wheel",
        }
        names = sorted(files)
        scenarios = (
            "empty", "complete", "partial-upload", "late-conflict", "draft", "missing-release",
            "moved-tag", "existing-public-404", "public-404", "public-changed",
            *(f"different:{name}" for name in names),
        )
        for scenario in scenarios:
            with self.subTest(scenario=scenario), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                producer = root / "wheels"
                producer.mkdir()
                public = root / "public"
                public.mkdir()
                for name, payload in files.items():
                    (producer / name).write_bytes(payload)
                    if scenario == "complete" or scenario.startswith("different:"):
                        (public / name).write_bytes(payload)
                if scenario.startswith("different:"):
                    (public / scenario.split(":", 1)[1]).write_bytes(b"unrelated build")
                elif scenario == "late-conflict":
                    (public / names[-1]).write_bytes(b"unrelated build")
                elif scenario == "existing-public-404":
                    (public / names[-1]).write_bytes(files[names[-1]])
                original_public = {path.name: path.read_bytes() for path in public.iterdir()}
                log = root / "uploads.txt"
                downloads = root / "downloads.txt"
                metadata = root / "release.json"
                environment = dict(
                    os.environ,
                    SOURCE_SHA="a" * 40,
                    RELEASE_TAG="v0.9.3",
                    GITHUB_REPOSITORY="Latias94/merman",
                    GH_REPO="Latias94/merman",
                    RUNNER_TEMP=str(root),
                    TEST_TAG_SHA=("b" if scenario == "moved-tag" else "a") * 40,
                    TEST_PUBLIC=str(public),
                    TEST_RELEASE_JSON=str(metadata),
                    TEST_NO_RELEASE="1" if scenario == "missing-release" else "0",
                    TEST_UPLOAD_LOG=str(log),
                    TEST_DOWNLOAD_LOG=str(downloads),
                    TEST_FAIL_UPLOAD="1" if scenario == "partial-upload" else "0",
                    TEST_BLOCK_PUBLIC=names[-1] if scenario in {"public-404", "existing-public-404"} else "",
                    TEST_CHANGE_PUBLIC=names[-1] if scenario == "public-changed" else "",
                )

                def execute() -> subprocess.CompletedProcess[str]:
                    metadata.write_text(json.dumps({
                        "draft": scenario == "draft",
                        "assets": [{"name": path.name} for path in public.iterdir()],
                    }), encoding="utf-8")
                    return subprocess.run(
                        [BASH, "-c", textwrap.dedent(stubs) + command],
                        cwd=root, env=environment, capture_output=True, text=True, check=False,
                        timeout=15,
                    )

                result = execute()
                if scenario == "partial-upload":
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(log.read_text().splitlines(), names[:1])
                    self.assertEqual([path.name for path in public.iterdir()], names[:1])
                    self.assertFalse(downloads.exists())
                    environment["TEST_FAIL_UPLOAD"] = "0"
                    result = execute()
                uploaded = log.read_text().splitlines() if log.exists() else []
                observed = downloads.read_text().splitlines() if downloads.exists() else []
                for name, payload in files.items():
                    self.assertEqual((producer / name).read_bytes(), payload)
                if scenario in {"empty", "complete", "partial-upload"}:
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(uploaded, [] if scenario == "complete" else names)
                    self.assertEqual(
                        observed,
                        names * 2 if scenario == "complete" else names[:1] + names if scenario == "partial-upload" else names,
                    )
                    self.assertEqual({path.name: path.read_bytes() for path in public.iterdir()}, files)
                else:
                    self.assertNotEqual(result.returncode, 0)
                    if scenario in {"public-404", "public-changed"}:
                        self.assertEqual(uploaded, names)
                        self.assertEqual(observed, names)
                    else:
                        self.assertEqual(uploaded, [])
                        self.assertEqual({path.name: path.read_bytes() for path in public.iterdir()}, original_public)

    def test_pypi_skip_existing_is_guarded_by_checksum_reconciliation(self) -> None:
        text = read(WORKFLOW_ROOT / "release-python.yml")
        publish = workflow_job(text, "publish")
        self.assertIn("Checkout trusted release verifier", publish)
        self.assertIn("path: trusted", publish)
        self.assertIn("scripts/reconcile_pypi_wheels.py", text)
        self.assertIn("skip-existing: true", text)
        self.assertIn("Reconcile PyPI wheels after publication", publish)
        self.assertIn("--require-exact", publish)
        self.assertIn("PyPI did not expose the exact wheel set", publish)

    def test_python_preflight_matches_all_five_owner_targets_and_linux_baseline(self) -> None:
        from scripts.artifact_profile_recipe import load_artifact_profile

        owner = read(WORKFLOW_ROOT / "release-python.yml")
        reusable = read(WORKFLOW_ROOT / "build-python.yml")
        owner_builds = workflow_job(reusable, "build") + workflow_job(reusable, "build-linux")
        preflight = workflow_job(read(WORKFLOW_ROOT / "release-preflight.yml"), "python-wheel")
        expected = sorted(load_artifact_profile("python-uniffi-native").build_targets)
        self.assertIn("uses: ./.github/workflows/build-python.yml", workflow_job(owner, "build"))
        self.assertIn("uses: ./.github/workflows/build-python.yml", preflight)
        self.assertIn("source_ref: ${{ needs.validate-inputs.outputs.source_sha }}", preflight)
        self.assertIn("release_tag: ${{ needs.validate-inputs.outputs.release_tag }}", preflight)
        self.assertNotIn("strategy:", preflight)
        self.assertNotIn("steps:", preflight)
        targets = re.findall(r"(?m)^            target: (\S+)$", owner_builds)
        self.assertEqual(len(targets), 5)
        self.assertEqual(sorted(targets), expected)
        self.assertEqual(len(targets), len(set(targets)))
        self.assertIn("--expected-target \"$WHEEL_TARGET\"", owner_builds)
        self.assertIn("test \"$(getconf GNU_LIBC_VERSION)\" = 'glibc 2.28'", owner_builds)
        linux = workflow_job(reusable, "build-linux")
        trust_checkout = 'git config --global --add safe.directory "$GITHUB_WORKSPACE"'
        self.assertLess(linux.index(trust_checkout), linux.index('git rev-parse "HEAD^{commit}"'))
        self.assertNotIn('safe.directory "*"', linux)
        self.assertIn('--plat "manylinux_2_28_$WHEEL_ARCH" --only-plat', owner_builds)
        images = r"image: (quay\.io/pypa/manylinux_2_28_\S+@sha256:[0-9a-f]{64})"
        self.assertEqual(len(re.findall(images, owner_builds)), 2)

    def test_python_owners_smoke_final_wheels_after_repair_in_isolated_consumers(self) -> None:
        for filename, job in [
            ("build-python.yml", "build"),
            ("build-python.yml", "build-linux"),
        ]:
            with self.subTest(workflow=filename, job=job):
                build = workflow_job(read(WORKFLOW_ROOT / filename), job)
                self.assertIn('VENV_DIR="$RUNNER_TEMP/python-final-wheel-smoke"', build)
                self.assertIn('python -m venv "$VENV_DIR"', build)
                self.assertNotIn("build-python-uniffi-wheel.py --run-smoke", build)
                commands = [
                    "scripts/build-python-uniffi-wheel.py --expected-target",
                    "id: smoke-final-wheel",
                    '"$PYTHON" -m pip install --no-index --no-deps target/python-wheels/merman-*.whl',
                    'cp platforms/python/merman/examples/wheel_smoke.py "$VENV_DIR/wheel_smoke.py"',
                    '(cd "$VENV_DIR" && "$PYTHON" -I wheel_smoke.py)',
                    "path: target/python-wheels/merman-*.whl",
                ]
                positions = [build.index(command) for command in commands]
                self.assertEqual(positions, sorted(positions))
                if "id: repair-linux-wheel" in build:
                    self.assertLess(build.index("python -m auditwheel repair"), positions[1])
                    self.assertLess(build.index("mv target/python-wheels/repaired/merman-*.whl"), positions[1])
                self.assertIn('VENV_DIR="$RUNNER_TEMP/python-minimum-wheel-smoke"', build)
                self.assertIn("assert sys.version_info[:2] == (3, 9)", build)

    def test_node_preflight_and_owner_cover_all_seven_native_targets_once(self) -> None:
        descriptor = json.loads(read(ROOT / "platforms/node/package-surfaces.json"))
        expected = sorted(target["target"] for target in descriptor["targets"])
        for filename, job in (("release-node.yml", "platform"),
                              ("release-preflight.yml", "node-platform-package")):
            with self.subTest(workflow=filename):
                build = workflow_job(read(WORKFLOW_ROOT / filename), job)
                targets = re.findall(r"(?m)^          - target: (\S+)$", build)
                self.assertEqual(sorted(targets), expected)
                self.assertEqual(len(targets), len(set(targets)))
                arm = re.findall(
                    r"target: (linux-arm64-(?:gnu|musl))\n            runner: (\S+)", build,
                )
                self.assertEqual(sorted(arm), [
                    ("linux-arm64-gnu", "ubuntu-26.04-arm"),
                    ("linux-arm64-musl", "ubuntu-26.04-arm"),
                ])
                self.assertIn('--platform "$DOCKER_PLATFORM"', build)
                self.assertIn("/source/platforms/node/scripts/install-root-package.py", build)
                self.assertIn("python3 platforms/node/scripts/install-root-package.py", build)
                self.assertIn('test "$(node --version)" = "v22.0.0"', build)
                self.assertIn('dirname(process.execPath)', build)
                self.assertIn('--npm-cli "$npm_cli"', build)

    def test_android_preflight_qualifies_selected_maven_coordinate_on_16kb_device(self) -> None:
        build = workflow_job(read(WORKFLOW_ROOT / "release-preflight.yml"), "android-aar")
        self.assertIn("MAVEN_GROUP: ${{ inputs.android_maven_group }}", build)
        self.assertIn('"-PmermanMavenGroup=$MAVEN_GROUP"', build)
        self.assertIn('scripts/android_package.py package --repository', build)
        self.assertIn('--group-id "$MAVEN_GROUP" --version "$VERSION"', build)
        self.assertIn('"build-tools;35.0.0"', build)
        self.assertIn("target: google_apis_ps16k", build)
        self.assertIn('test "$(adb shell getconf PAGE_SIZE | tr -d \'\\r\')" = "16384"', build)
        self.assertIn('scripts/android_package.py qualify --archive', build)
        self.assertIn('--zipalign "$ANDROID_HOME/build-tools/35.0.0/zipalign" --connected', build)
        self.assertNotIn("--central-bundle", build)

    def test_android_signing_executes_only_the_trusted_operator(self) -> None:
        signing = workflow_job(read(WORKFLOW_ROOT / "release-android.yml"), "central-bundle")
        self.assertIn("if: ${{ inputs.prepare_central_bundle }}", signing)
        self.assertIn("environment: maven-central", signing)
        self.assertIn("ref: ${{ github.workflow_sha }}\n          path: trusted", signing)
        self.assertIn("ref: ${{ needs.validate-inputs.outputs.source_sha }}\n          path: selected-source", signing)
        self.assertIn("git -C selected-source rev-parse", signing)
        self.assertIn("python3 trusted/platforms/android/build-android.py", signing)
        self.assertIn("trusted/platforms/android/build-android.py --print-version java", signing)
        self.assertIn("java-version: ${{ steps.android-toolchain.outputs.java }}", signing)
        self.assertLess(signing.index("--print-version java"), signing.index("uses: actions/setup-java@"))
        self.assertIn("python3 trusted/scripts/android_package.py sign", signing)
        self.assertIn("python3 trusted/scripts/android_package.py package", signing)
        self.assertEqual(signing.count("--android-root selected-source/platforms/android"), 2)
        self.assertNotIn("python3 scripts/", signing)

    @unittest.skipUnless(BASH, "workflow execution requires Bash")
    def test_android_signing_rejects_missing_configuration_before_executing_tools(self) -> None:
        from scripts.test_android_packaging_qualification import workflow_shell

        command = workflow_shell(
            "central-bundle", "Sign frozen Maven publication and prepare standard Central bundle",
        )
        for key, key_id in (("", "fixture-fingerprint"), ("fixture-key", "")):
            with self.subTest(key_configured=bool(key), key_id_configured=bool(key_id)):
                with tempfile.TemporaryDirectory() as temporary:
                    root = Path(temporary)
                    result = subprocess.run(
                        [BASH, "-c", command], cwd=root, capture_output=True, text=True, timeout=15,
                        env={
                            "PATH": "", "SIGNING_KEY": key, "SIGNING_KEY_ID": key_id,
                            "MAVEN_GROUP": "org.example", "VERSION": "0.10.0-alpha.1",
                            "GNUPGHOME": str(root / "gnupg"), "ANDROID_NDK_HOME": str(root / "ndk"),
                            "MERMAN_ANDROID_SIGNING_PASSWORD": "",
                        },
                    )
                    self.assertEqual(result.returncode, 1, result.stderr)
                    self.assertEqual(list(root.iterdir()), [])

    def test_android_public_assets_are_resumable_and_anonymously_verified(self) -> None:
        upload = workflow_job(read(WORKFLOW_ROOT / "release-android.yml"), "upload-release")
        signed_download = upload.split("      - name: Download signed Maven handoff\n", 1)[1].split(
            "\n      - ", 1
        )[0]
        self.assertIn("if: ${{ inputs.prepare_central_bundle }}", signed_download)
        self.assertIn("jq -e '.draft == false'", upload)
        self.assertIn('gh release upload "$RELEASE_TAG" "${missing_assets[@]}"', upload)
        self.assertIn("curl --disable --fail --location", upload)
        self.assertIn('https://github.com/$GH_REPO/releases/download/$RELEASE_TAG/$name', upload)
        self.assertIn('cmp "$asset" "$existing_dir/$name"', upload)
        self.assertNotIn("--clobber", upload)
        self.assertNotIn("Authorization:", upload)

    @unittest.skipUnless(BASH, "workflow execution requires Bash")
    def test_android_release_input_step_accepts_unsigned_github_publication_and_rejects_bad_sources(self) -> None:
        text = read(WORKFLOW_ROOT / "release-android.yml")
        step = workflow_job(text, "validate-inputs").split(
            "      - name: Validate release inputs\n", 1
        )[1].split("\n      - uses:", 1)[0]
        command = textwrap.dedent(step.split("        run: |\n", 1)[1])
        tag = "v0.10.0-alpha.1"
        commit = "a" * 40
        cases = (
            (False, False, "main", tag, "org.example", "refs/heads/main"),
            (False, True, commit, tag, "org.example", commit),
            (True, False, tag, tag, "org.example", f"refs/tags/{tag}"),
            (True, True, f"refs/tags/{tag}", tag, "org.example", f"refs/tags/{tag}"),
            (True, False, "main", tag, "org.example", None),
            (True, False, commit, tag, "org.example", None),
            (True, True, "main", tag, "org.example", None),
            (True, True, commit, tag, "org.example", None),
            (True, False, "v0.9.3", tag, "org.example", None),
            (False, False, "feature/other", tag, "org.example", None),
            (False, False, commit[:12], tag, "org.example", None),
            (False, False, "main\nsource_sha=other", tag, "org.example", None),
            (True, False, tag, tag, "org.example\nother=value", None),
            (True, True, tag, tag, "", None),
            (False, False, "main", "v0.10.0-alpha.1\nother=value", "org.example", None),
        )
        for publish, central, source, release_tag, group, expected in cases:
            with self.subTest(publish=publish, central=central, source=source, tag=release_tag, group=group):
                with tempfile.TemporaryDirectory() as temporary:
                    output = Path(temporary) / "output"
                    result = subprocess.run(
                        [BASH, "-c", command], capture_output=True, text=True, timeout=15,
                        env=dict(
                            os.environ, DISPATCH_RELEASE_TAG=release_tag, DISPATCH_SOURCE_REF=source,
                            PUBLISH=str(publish).lower(), PREPARE_CENTRAL_BUNDLE=str(central).lower(),
                            MAVEN_GROUP=group, GITHUB_OUTPUT=str(output),
                        ),
                    )
                    if expected is None:
                        self.assertNotEqual(result.returncode, 0)
                        self.assertFalse(output.exists())
                    else:
                        self.assertEqual(result.returncode, 0, result.stderr)
                        self.assertEqual(
                            dict(line.split("=", 1) for line in output.read_text().splitlines()),
                            {
                                "source_ref": expected, "release_tag": tag,
                                "version": tag.removeprefix("v"), "maven_group": group,
                            },
                        )

    @unittest.skipUnless(BASH, "workflow execution requires Bash")
    def test_android_release_asset_step_selects_only_verified_unsigned_or_signed_handoff(self) -> None:
        from scripts.test_android_packaging_qualification import AndroidReleaseUploadTests

        text = read(WORKFLOW_ROOT / "release-android.yml")
        prepare_step = workflow_job(text, "build").split(
            "      - name: Prepare release asset\n", 1
        )[1].split("\n      - ", 1)[0]
        prepare_command = textwrap.dedent(prepare_step.split("        run: |\n", 1)[1])
        step = workflow_job(text, "upload-release").split(
            "      - name: Select and verify GitHub Release assets\n", 1
        )[1].split("\n      - ", 1)[0]
        command = textwrap.dedent(step.split("        run: |\n", 1)[1])
        version = "0.10.0-alpha.1"
        tag = f"v{version}"
        cases = (
            (False, None),
            (True, None),
            (False, "missing-aar-checksum"),
            (False, "bad-aar-checksum"),
            (False, "bad-repository-checksum"),
            (True, "missing-signed-repository"),
            (True, "missing-central-bundle"),
            (True, "bad-central-bundle-checksum"),
            (True, "bad-repository-checksum"),
        )
        for central, failure in cases:
            with self.subTest(central=central, failure=failure), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                candidate = root / "target/candidate-release-assets"
                signed = root / "target/signed-release-assets"
                aar_name = f"merman-android-{tag}.aar"
                repository_name = f"merman-android-{version}-maven.zip"
                central_name = f"merman-android-{version}-central.zip"
                staged_aar = root / (
                    f"platforms/android/build/repo/org/example/merman-android/{version}/"
                    f"merman-android-{version}.aar"
                )
                staged_aar.parent.mkdir(parents=True)
                staged_aar.write_bytes(b"consumer-qualified AAR")
                environment = dict(
                    os.environ, RELEASE_TAG=tag, VERSION=version, MAVEN_GROUP="org.example",
                    PREPARE_CENTRAL_BUNDLE=str(central).lower(),
                )
                prepared = subprocess.run(
                    [BASH, "-c", prepare_command], cwd=root, capture_output=True, text=True,
                    timeout=15, env=environment,
                )
                self.assertEqual(prepared.returncode, 0, prepared.stderr)
                (root / "target/release-assets").rename(candidate)
                payloads = {
                    candidate / repository_name: b"consumer-qualified unsigned Maven repository",
                }
                if central:
                    signed.mkdir()
                    payloads[signed / repository_name] = b"signed Maven repository"
                    payloads[signed / central_name] = b"standard Central bundle"
                for path, payload in payloads.items():
                    path.write_bytes(payload)
                    path.with_name(path.name + ".sha256").write_text(
                        hashlib.sha256(payload).hexdigest() + "\n", encoding="ascii", newline="\n",
                    )
                if failure == "missing-aar-checksum":
                    (candidate / f"{aar_name}.sha256").unlink()
                elif failure == "bad-aar-checksum":
                    (candidate / f"{aar_name}.sha256").write_bytes(b"0" * 64 + b"\n")
                elif failure == "bad-repository-checksum":
                    repository_dir = signed if central else candidate
                    (repository_dir / f"{repository_name}.sha256").write_bytes(b"0" * 64 + b"\n")
                elif failure == "missing-signed-repository":
                    (signed / repository_name).unlink()
                elif failure == "missing-central-bundle":
                    (signed / central_name).unlink()
                elif failure == "bad-central-bundle-checksum":
                    (signed / f"{central_name}.sha256").write_bytes(b"0" * 64 + b"\n")

                result = subprocess.run(
                    [BASH, "-c", command], cwd=root, capture_output=True, text=True, timeout=15,
                    env=environment,
                )
                if failure:
                    self.assertNotEqual(result.returncode, 0, result.stderr)
                    continue

                self.assertEqual(result.returncode, 0, result.stderr)
                output = root / "target/release-assets"
                expected = {
                    f"merman-android-{tag}.aar": b"consumer-qualified AAR",
                    f"merman-android-{version}-maven.zip": (
                        b"signed Maven repository" if central
                        else b"consumer-qualified unsigned Maven repository"
                    ),
                }
                if central:
                    expected[central_name] = b"standard Central bundle"
                expected_assets: dict[str, bytes] = {}
                for name, payload in expected.items():
                    expected_assets[name] = payload
                    expected_assets[f"{name}.sha256"] = (
                        hashlib.sha256(payload).hexdigest() + "\n"
                    ).encode()
                self.assertEqual(
                    {path.name: path.read_bytes() for path in output.iterdir()}, expected_assets,
                )
                upload = AndroidReleaseUploadTests()
                self.addCleanup(upload.doCleanups)
                upload.setUp()
                upload_dir = upload.root / "target/release-assets"
                for name in upload.assets:
                    (upload_dir / name).unlink()
                for name, payload in expected_assets.items():
                    (upload_dir / name).write_bytes(payload)
                upload.assets = expected_assets
                upload.environment["RELEASE_TAG"] = tag
                result, events = upload.execute()
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(
                    {event["name"] for event in events if event["event"] == "uploaded"},
                    expected_assets.keys(),
                )
                upload.assert_public_bytes()

    def test_preflight_qualifies_installed_web_packages_with_browser_tools(self) -> None:
        job = workflow_job(read(WORKFLOW_ROOT / "release-preflight.yml"), "web-npm-dry-run")
        commands = [
            "npm run build --prefix platforms/web",
            "npm ci --include=dev --prefix playground\n",
            "npm ci --include=dev --prefix playground/tests\n",
            "npm run install:browser:chromium --prefix playground/tests",
            "node platforms/web/scripts/installed-browser-consumer.mjs",
            "scripts/web_package_group.py pack",
        ]
        positions = [job.index(command) for command in commands]
        self.assertEqual(positions, sorted(positions))

    def test_web_publish_can_reuse_an_exact_prior_package_group_artifact(self) -> None:
        text = read(WORKFLOW_ROOT / "release-web.yml")
        validate = workflow_job(text, "validate-inputs")
        build = workflow_job(text, "build")
        publish = workflow_job(text, "publish")
        self.assertIn("recovery_run_id:", text)
        self.assertIn("recovery_run_id requires publish_to_npm=true", validate)
        self.assertIn("recovery requires source_ref to be the exact 40-character source commit", validate)
        self.assertIn("if: ${{ needs.validate-inputs.outputs.recovery_run_id == '' }}", build)
        self.assertIn("if: ${{ always() && inputs.publish_to_npm", publish)
        self.assertIn("Verify recovery run identity", publish)
        self.assertIn(".github/workflows/release-web.yml", publish)
        self.assertIn("REPOSITORY: ${{ github.repository }}", publish)
        self.assertNotIn("GITHUB_REPOSITORY: ${{ github.repository }}", publish)
        self.assertIn("Download exact Web package group from recovery run", publish)
        self.assertIn("run-id: ${{ needs.validate-inputs.outputs.recovery_run_id }}", publish)
        self.assertIn("github-token: ${{ github.token }}", publish)
        self.assertIn('SOURCE_SHA="$SOURCE_REF"', publish)
        self.assertIn('SOURCE_SHA="$BUILD_SOURCE_SHA"', publish)

    def test_npm_recovery_restores_attempt_report_and_preserves_input_artifacts(self) -> None:
        for surface in ("web", "node"):
            with self.subTest(surface=surface):
                publish = workflow_job(read(WORKFLOW_ROOT / f"release-{surface}.yml"), "publish")
                self.assertIn("Restore prior npm reconciliation report", publish)
                self.assertIn("RUN_ATTEMPT: ${{ github.run_attempt }}", publish)
                self.assertIn("--paginate --slurp", publish)
                self.assertIn("--select-npm-report --ancestor-run-id", publish)
                self.assertIn("artifact-ids: ${{ steps.npm-recovery.outputs.artifact_id }}", publish)
                self.assertIn("run-id: ${{ steps.npm-recovery.outputs.run_id }}", publish)
                self.assertIn("--publication-run-id", publish)
                self.assertIn("--recovery-run-id", publish)
                self.assertNotIn("sort_by(.id) | last", publish)
                self.assertIn("--recovery-report target/npm-recovery/reconciliation-report.json", publish)
                self.assertIn("recovery_args=(--observe-only)", publish)
                self.assertIn("scripts/release_attempt_history.py", publish)
                self.assertIn('if [ "$OBSERVE_ONLY" = "false" ]; then', publish)
                self.assertIn("Retain the exact recovery package group", publish)
                self.assertIn("github.run_attempt == 1", publish)
                self.assertIn(f"merman-{surface}-npm-reconciliation-report-attempt-", publish)
                self.assertLess(publish.index("Verify downloaded"), publish.index("Retain the exact"))
                self.assertLess(publish.index("Restore prior"), publish.index("Publish npm package group"))

    def test_grammar_absence_uses_version_api_before_cdn_download(self) -> None:
        crates = workflow_job(read(WORKFLOW_ROOT / "release-tree-sitter-mermaid.yml"), "publish-crates")
        inspect = crates.split("- name: Inspect crate publication state", 1)[1].split(
            "- name: Verify crate release tag before upload", 1
        )[0]
        metadata = inspect.index('https://crates.io/api/v1/crates/tree-sitter-mermaid/$VERSION"')
        exists = inspect.index('if [[ "$registry_status" == "200" ]]')
        download = inspect.index('--output "$registry_copy" "$registry_url"')
        self.assertLess(metadata, exists)
        self.assertLess(exists, download)
        self.assertIn('.version.checksum == $checksum and .version.yanked == false', inspect)
        self.assertIn('elif [[ "$registry_status" != "404" ]]; then', inspect)
        self.assertIn('cmp "$candidate" "$registry_copy"', inspect)

    def test_grammar_retry_only_observes_the_original_candidate(self) -> None:
        publish = workflow_job(read(WORKFLOW_ROOT / "release-tree-sitter-mermaid.yml"), "publish-npm")
        self.assertIn("ref: ${{ github.workflow_sha }}", publish)
        self.assertIn('if [ "$history" = "never-attempted" ]; then', publish)
        self.assertIn("--owner grammar-npm", publish)
        self.assertIn("npm_package_group.py inspect", publish)
        self.assertIn("python3 trusted/scripts/npm_package_group.py observe", publish)
        self.assertIn('cmp "$candidate" "$registry_copy"', publish)
        self.assertNotIn("for _ in {1..6}", publish)
        self.assertLess(publish.index("npm publish"), publish.rindex("npm_package_group.py observe"))
        crates = workflow_job(read(WORKFLOW_ROOT / "release-tree-sitter-mermaid.yml"), "publish-crates")
        self.assertIn("--owner grammar-crates", crates)
        self.assertIn('if [ "$history" = "never-attempted" ]; then', crates)
        self.assertIn("deadline=$((SECONDS + 300))", crates)
        self.assertIn('--max-time "$timeout"', crates)
        self.assertIn('elif [[ "$registry_status" != "404" ]]; then', crates)
        self.assertNotIn("for _ in {1..6}", crates)
        for job, surface, actual in ((publish, "npm", "Publish npm package"), (crates, "crate", "Publish crate")):
            with self.subTest(surface=surface):
                inspect = job.index(f"- name: Inspect {surface} publication state")
                verify = job.index(f"- name: Verify {surface} release tag before upload")
                send = job.index(f"- name: {actual}\n")
                observe = job.index("- name: Observe the original", send)
                self.assertLess(inspect, verify)
                self.assertLess(verify, send)
                self.assertLess(send, observe)
                self.assertNotIn("gh api", job[send:observe])
                self.assertNotIn("registry_state", job[send:observe])

    def test_pubdev_skip_existing_is_guarded_by_archive_reconciliation(self) -> None:
        text = read(WORKFLOW_ROOT / "release-flutter.yml")
        self.assertIn("python3 -m scripts.reconcile_pub_package", text)
        self.assertIn("exact)", text)
        self.assertIn("exists=true", text)

    def test_independent_crate_has_fresh_registry_dependent_compile_gate(self) -> None:
        independent = read(WORKFLOW_ROOT / "release-independent-crate.yml")
        published = workflow_job(independent, "verify-published")
        preflight = read(WORKFLOW_ROOT / "release-preflight.yml")
        self.assertIn("scripts/release_registry_dependents.py", preflight)
        self.assertIn("--candidate-path crates/roughr", preflight)
        self.assertIn('--dependent "merman-render=${stable_tag#v}"', preflight)
        self.assertIn('--dependent "merman-render=${prerelease_tag#v}"', preflight)
        for workflow, source in ((preflight, "HEAD"), (independent, '"$dependent_source"')):
            with self.subTest(source=source):
                self.assertIn(f"--match 'v[0-9]*' --exclude '*-*' {source}", workflow)
                self.assertIn(f"--match 'v[0-9]*-*' {source}", workflow)
                self.assertNotRegex(workflow, r"--dependent merman-render=0\.")
        candidate = workflow_job(independent, "preflight")
        self.assertIn("fetch-depth: 0", candidate)
        self.assertIn("cargo check --locked -p merman-render --features rough-svg", candidate)
        self.assertIn("--allow-incompatible-published-dependents", candidate)
        self.assertIn("--allow-incompatible-published-dependents", preflight)
        self.assertIn("semver_compat_line", read(ROOT / "scripts/release_registry_dependents.py"))
        self.assertIn("steps.dependent-versions.outputs.stable_version", candidate)
        self.assertIn("steps.dependent-versions.outputs.prerelease_version", candidate)
        self.assertIn("needs.preflight.outputs.stable_dependent_version", published)
        self.assertIn("needs.preflight.outputs.prerelease_dependent_version", published)
        for job in (candidate, published):
            self.assertIn('--dependent "merman-render=$STABLE_DEPENDENT_VERSION"', job)
            self.assertIn('--dependent "merman-render=$PRERELEASE_DEPENDENT_VERSION"', job)
        self.assertIn("preflight-independent", independent)
        self.assertIn("Verify published dependent lanes", independent)

    def test_independent_release_serializes_forks_and_isolates_registry_credentials(self) -> None:
        workflow = read(WORKFLOW_ROOT / "release-independent-crate.yml")
        concurrency = re.search(r"(?ms)^concurrency:\n(.*?)(?=^\S|\Z)", workflow)[1]
        self.assertEqual(dict(re.findall(r"(?m)^  ([a-z-]+): (.+)$", concurrency)), {
            "group": "release-independent-crate-${{ inputs.package == 'roughr-merman' && 'roughr' || inputs.package == 'fonttide' && 'fonttide' || 'renderers' }}",
            "cancel-in-progress": "false",
        })
        self.assertIn("\npermissions:\n  contents: read\n", workflow)
        self.assertNotIn("cargo info", workflow)

        def step_body(job: str, marker: str) -> str:
            steps = job.split("\n    steps:\n", 1)[1]
            matches = [
                f"        {step}" for step in re.split(r"(?m)^      - ", steps)[1:]
                if marker in step
            ]
            self.assertEqual(len(matches), 1, marker)
            return matches[0]

        for name in ("validate-inputs", "preflight", "publish", "verify-published"):
            self.assertNotIn("continue-on-error:", workflow_job(workflow, name))
        preflight = workflow_job(workflow, "preflight")
        permissions = re.search(r"(?m)^    permissions:\n((?:^      [^\n]+\n)+)", preflight)
        self.assertIsNotNone(permissions)
        self.assertEqual(dict(re.findall(r"(?m)^      ([a-z-]+): ([a-z]+)$", permissions[1])), {
            "contents": "read", "deployments": "write",
        })
        history = step_body(preflight, "scripts/crates_io_release.py independent-history")
        self.assertIn("          - fonttide\n", workflow)
        self.assertIn("fonttide|merman-krilla|merman-krilla-svg|merman-resvg|merman-usvg|roughr-merman)", workflow)
        first_fonttide = "!(needs.validate-inputs.outputs.package == 'fonttide' && needs.validate-inputs.outputs.version == '0.1.0')"
        for marker in ("Install cargo-semver-checks", "Verify public Rust API compatibility"):
            self.assertIn(first_fonttide, step_body(preflight, marker))
        self.assertIn("steps.history.outputs.sha256 || steps.candidate.outputs.sha256", preflight)
        self.assertIn("steps.history.outputs.source_sha || steps.source.outputs.source_sha", preflight)
        publish = workflow_job(workflow, "publish")
        self.assertIn("needs: [validate-inputs, preflight]", publish)
        self.assertIn(
            "    if: ${{ needs.preflight.outputs.publish == 'true' "
            "&& needs.preflight.outputs.attempt == github.run_attempt }}", publish,
        )
        download = step_body(publish, "uses: actions/download-artifact@")
        self.assertIn("artifact-ids: ${{ needs.preflight.outputs.artifact_id }}", download)
        self.assertIn("digest-mismatch: error", download)
        self.assertNotIn("--verify-fork-consumer", publish)
        self.assertNotRegex(publish, r"cargo (?:package|publish)")
        steps = ("uses: actions/download-artifact@", "uses: rust-lang/crates-io-auth-action@",
                 "scripts/crates_io_release.py publish-independent")
        positions = [publish.index(step) for step in steps]
        self.assertEqual(positions, sorted(positions))
        upload = step_body(publish, steps[2])
        token_env = "\n          GH_TOKEN: ${{ github.token }}\n"
        token_references = re.findall(r"\$\{\{\s*(?:github\.token|secrets\.GITHUB_TOKEN)\s*\}\}", workflow, re.I)
        self.assertEqual(len(token_references), 4)
        self.assertIn(token_env, history)
        self.assertIn(token_env, upload)
        self.assertIn("SHA256: ${{ needs.preflight.outputs.sha256 }}", upload)
        self.assertIn("RECEIPT_SHA256: ${{ needs.preflight.outputs.receipt_sha256 }}", upload)
        self.assertEqual(workflow.count("CARGO_REGISTRY_TOKEN:"), 1)
        self.assertIn("CARGO_REGISTRY_TOKEN: ${{ steps.crates-auth.outputs.token }}", upload)
        for job_name, marker in (
            ("preflight", "args=(preflight-independent "),
            ("verify-published", "args=(registry-independent "),
        ):
            with self.subTest(job=job_name):
                job = workflow_job(workflow, job_name)
                if job_name == "verify-published":
                    self.assertNotIn("id-token: write", job)
                    self.assertIn("needs: [validate-inputs, preflight, publish]", job)
                    self.assertIn("needs.publish.result == 'skipped'", job)
                    self.assertIn("ref: ${{ needs.preflight.outputs.source_sha }}", job)
                step = step_body(job, marker)
                self.assertIn(token_env, step)
                if job_name == "preflight":
                    self.assertIn("if: ${{ steps.history.outputs.sha256 == '' }}", step)
                else:
                    self.assertNotRegex(step, r"(?m)^\s*if:")
                    self.assertIn("--observe-only", step)
                    self.assertIn("ARCHIVE_SOURCE_SHA: ${{ needs.preflight.outputs.archive_source_sha }}", step)
                self.assertIn("PACKAGE: ${{ needs.validate-inputs.outputs.package }}", step)
                self.assertIn("VERSION: ${{ needs.validate-inputs.outputs.version }}", step)
                self.assertIn('args+=(--verify-fork-consumer)', step)
                command = textwrap.dedent(step.split("        run: |\n", 1)[1])
                self.assertTrue(command.startswith("set -euo pipefail\n"))
                if not BASH or (os.name == "nt" and Path(BASH).parent.name.casefold() in {"system32", "windowsapps"}):
                    continue
                for package, code in (("merman-krilla", 0), ("merman-krilla-svg", 0), ("merman-resvg", 0),
                                      ("merman-usvg", 0), ("merman-usvg", 7), ("roughr-merman", 0),
                                      ("fonttide", 0), ("fonttide", 7)):
                    with self.subTest(package=package, code=code):
                        result = subprocess.run(
                            [BASH, "-c", 'python3() { printf "%s\\n" "$@"; return "$EXIT_CODE"; }\n' + command],
                            env={"PATH": "", "PACKAGE": package, "VERSION": "0.50.1",
                                 "SHA256": "a" * 64, "SOURCE_SHA": "b" * 40, "SOURCE_TREE": "c" * 40,
                                 "ARCHIVE_SOURCE_SHA": "e" * 40,
                                 "GITHUB_RUN_ID": "42", "GITHUB_RUN_ATTEMPT": "2",
                                 "GITHUB_REPOSITORY": "example/project", "EXIT_CODE": str(code)},
                            capture_output=True, text=True, timeout=15,
                        )
                        expected = {"--package": package, "--version": "0.50.1"}
                        flags = set()
                        if job_name == "verify-published":
                            action = "registry-independent"
                            flags.add("--observe-only")
                            expected.update({"--sha256": "a" * 64, "--publication-repository": "example/project",
                                             "--source-sha": "e" * 40})
                        else:
                            action = "preflight-independent"
                            expected.update({"--candidate-dir": "target/independent-crate", "--source-sha": "b" * 40,
                                             "--source-tree": "c" * 40, "--publication-run-id": "42",
                                             "--publication-attempt": "2"})
                        if package.startswith("merman-"):
                            flags.add("--verify-fork-consumer")
                        self.assertEqual(result.returncode, code, result.stderr)
                        script, actual_action, *args = result.stdout.splitlines()
                        self.assertEqual((script, actual_action), ("scripts/crates_io_release.py", action))
                        self.assertTrue(flags.issubset(args))
                        values = [arg for arg in args if arg not in flags]
                        self.assertEqual(dict(zip(values[::2], values[1::2], strict=True)), expected)

        if not BASH or (os.name == "nt" and Path(BASH).parent.name.casefold() in {"system32", "windowsapps"}):
            return
        command = textwrap.dedent(upload.split("        run: |\n", 1)[1])
        for code in (0, 7):
            with self.subTest(code=code):
                result = subprocess.run(
                    [BASH, "-c", 'python3() { printf "%s\\n" "$@"; return "$EXIT_CODE"; }\n' + command],
                    env={"PATH": "", "PACKAGE": "merman-resvg", "VERSION": "0.50.1", "SHA256": "a" * 64,
                         "RECEIPT_SHA256": "d" * 64, "SOURCE_SHA": "b" * 40, "SOURCE_TREE": "c" * 40,
                         "GITHUB_RUN_ID": "42", "GITHUB_RUN_ATTEMPT": "1", "EXIT_CODE": str(code)},
                    capture_output=True, text=True, timeout=15,
                )
                self.assertEqual(result.returncode, code, result.stderr)
                script, action, *args = result.stdout.splitlines()
                self.assertEqual((script, action), ("scripts/crates_io_release.py", "publish-independent"))
                self.assertEqual(dict(zip(args[::2], args[1::2], strict=True)), {
                    "--candidate-dir": "target/independent-crate",
                    "--package": "merman-resvg", "--version": "0.50.1",
                    "--source-sha": "b" * 40, "--source-tree": "c" * 40,
                    "--publication-run-id": "42", "--publication-attempt": "1",
                    "--sha256": "a" * 64, "--receipt-sha256": "d" * 64,
                })

    def test_tag_bound_publishers_recheck_remote_tag_at_mutation_boundary(self) -> None:
        jobs = (
            ("release-android.yml", "upload-release"),
            ("release-apple.yml", "upload-release"),
            ("release-flutter.yml", "publish"),
            ("release-python.yml", "github-release"),
            ("release-python.yml", "publish"),
        )
        for workflow_name, job_name in jobs:
            job = workflow_job(read(WORKFLOW_ROOT / workflow_name), job_name)
            with self.subTest(workflow=workflow_name, job=job_name):
                self.assertIn("git/ref/tags/$RELEASE_TAG", job)
                self.assertIn("commits/$RELEASE_TAG", job)
                self.assertIn('test "$observed" = "$SOURCE_SHA"', job)

    def test_node_wasm_builds_install_the_same_optimizer_before_building(self) -> None:
        for workflow_name, job_name in (
            ("ci.yml", "node-contracts"),
            ("release-preflight.yml", "node-wasm-package"),
            ("release-node.yml", "node-wasm-package"),
        ):
            with self.subTest(workflow=workflow_name):
                job = workflow_job(read(WORKFLOW_ROOT / workflow_name), job_name)
                install = job.index("- name: Install pinned wasm-opt for Node WASM")
                build = job.index("run: node platforms/node/scripts/build-candidate.mjs --candidate node-wasm")
                self.assertLess(install, build)
                optimizer = job[install:build]
                self.assertIn("uses: sigoden/install-binary@v1.3.0", optimizer)
                self.assertIn("repo: WebAssembly/binaryen", optimizer)
                self.assertIn("name: wasm-opt", optimizer)
                self.assertIn("tag: version_133", optimizer)
                self.assertNotIn("--no-opt", job)

    def test_node_publish_can_reuse_an_exact_prior_package_group_artifact(self) -> None:
        text = read(WORKFLOW_ROOT / "release-node.yml")
        validate = workflow_job(text, "validate-inputs")
        loader = workflow_job(text, "loader")
        wasm = workflow_job(text, "node-wasm-package")
        platform = workflow_job(text, "platform")
        package_group = workflow_job(text, "package-group")
        publish = workflow_job(text, "publish")
        self.assertIn("recovery_run_id:", text)
        self.assertIn("recovery_run_id requires publish_to_npm=true", validate)
        self.assertIn("recovery requires source_ref to be the exact 40-character source commit", validate)
        for job in (loader, wasm, platform, package_group):
            self.assertIn("needs.validate-inputs.outputs.recovery_run_id == ''", job)
        self.assertIn("always() && inputs.publish_to_npm", publish)
        self.assertIn("Verify recovery run identity", publish)
        self.assertIn(".github/workflows/release-node.yml", publish)
        self.assertIn("REPOSITORY: ${{ github.repository }}", publish)
        self.assertNotIn("GITHUB_REPOSITORY: ${{ github.repository }}", publish)
        self.assertIn("Download exact Node package group from recovery run", publish)
        self.assertIn("run-id: ${{ needs.validate-inputs.outputs.recovery_run_id }}", publish)
        self.assertIn("github-token: ${{ github.token }}", publish)
        self.assertIn('SOURCE_SHA="$SOURCE_REF"', publish)
        self.assertIn('SOURCE_SHA="$BUILD_SOURCE_SHA"', publish)

    def test_performance_pull_requests_are_read_only_and_summary_only(self) -> None:
        text = read(WORKFLOW_ROOT / "performance.yml")
        self.assertNotIn("pull-requests: write", text)
        self.assertNotIn("issues: write", text)
        self.assertNotIn("github-script", text)
        self.assertIn("GITHUB_STEP_SUMMARY", text)
        self.assertIn("Upload measurement receipt", text)


if __name__ == "__main__":
    unittest.main()
