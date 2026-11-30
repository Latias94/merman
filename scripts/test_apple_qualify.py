"""Behavior checks for installed Apple consumer evidence."""

from contextlib import chdir, redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import plistlib
import random
import shutil
import subprocess
import sys
import tempfile
import textwrap
from types import SimpleNamespace
import unittest
from unittest import mock
import zipfile

from scripts import apple_qualify
from scripts.artifact_profile_recipe import load_artifact_profiles
from scripts.release_archive import ArchiveVerificationError


def consumer_payload():
    profile = next(p for p in load_artifact_profiles() if p.profile_id == "apple-uniffi-native")
    def output(body):
        svg = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 20">{body}</svg>'
        return {"svg": svg, "metadata": {
            "version": 1, "operation_id": "svg", "media_type": "image/svg+xml",
            "runtime_policy": "deterministic", "byte_length": len(svg.encode()),
            "svg_viewport": {"min_x": 0, "min_y": 0, "width": 10, "height": 20},
        }}
    return {
        "catalog": {"package_version": "0.9.3", "capabilities": {
            "capability_ids": list(profile.capabilities), "output_ids": list(profile.outputs)},
            "registry": {"diagram_families": list(profile.diagram_families)}},
        "basic": output('<text>Hello</text><text>World</text>'),
        "math": output('<g class="merman-prepared-math-native"><path d="M0 0L1 1"/></g>'),
        "rejected_capability_ids": ["jpeg", "math", "pdf", "png"],
    }


class AppleQualificationTests(unittest.TestCase):
    def test_matched_compression_requires_at_least_half_the_original_payload(self):
        self.assertEqual(apple_qualify.compare_sizes(1000, 499)["reduction_fraction"], 0.501)
        with self.assertRaisesRegex(ValueError, "50%"):
            apple_qualify.compare_sizes(1000, 501)

    def test_installed_consumer_requires_formula_paths_and_exact_catalog(self):
        svg = ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 20">'
               '<g class="merman-prepared-math-native"><path d="M0 0L1 1"/></g></svg>')
        metadata = {"version": 1, "operation_id": "svg", "media_type": "image/svg+xml",
                    "byte_length": len(svg.encode()), "runtime_policy": "deterministic",
                    "svg_viewport": {"min_x": 0, "min_y": 0, "width": 10, "height": 20}}
        catalog = {"capabilities": {"capability_ids": ["layout-elk", "math", "svg"],
                                    "output_ids": ["ascii", "svg"]},
                   "registry": {"diagram_families": ["flowchart"]},
                   "package_version": "1.2.3"}
        basic_svg = svg.replace('</svg>', '<text>Hello</text><text>World</text></svg>')
        payload = {"catalog": catalog, "basic": {"svg": basic_svg, "metadata": dict(metadata, byte_length=len(basic_svg.encode()))},
                   "math": {"svg": svg, "metadata": metadata},
                   "rejected_capability_ids": ["jpeg", "math", "pdf", "png"]}
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "consumer.json"
            path.write_text(json.dumps(payload))
            report = apple_qualify.validate_consumer(
                path, capabilities=("layout-elk", "math", "svg"),
                outputs=("ascii", "svg"), diagram_families=("flowchart",), version="1.2.3",
            )
            self.assertEqual(report["catalog"], catalog)
            payload["math"]["svg"] = svg.replace('d="M0 0L1 1"', 'd=""')
            payload["math"]["metadata"] = dict(metadata, byte_length=len(payload["math"]["svg"].encode()))
            path.write_text(json.dumps(payload))
            with self.assertRaisesRegex(ValueError, "glyph paths"):
                apple_qualify.validate_consumer(path, capabilities=("layout-elk", "math", "svg"),
                                                outputs=("ascii", "svg"), diagram_families=("flowchart",), version="1.2.3")

    def test_missing_families_and_blank_basic_diagram_are_rejected(self):
        profile = next(p for p in load_artifact_profiles() if p.profile_id == "apple-uniffi-native")
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "result.json"
            for missing in ("registry", "one-family", "all-but-one", "basic-content"):
                payload = consumer_payload()
                if missing == "registry":
                    del payload["catalog"]["registry"]
                elif missing == "basic-content":
                    payload["basic"]["svg"] = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 20"/>'
                    payload["basic"]["metadata"]["byte_length"] = len(payload["basic"]["svg"].encode())
                else:
                    payload["catalog"]["registry"]["diagram_families"] = (
                        ["flowchart"] if missing == "one-family" else list(profile.diagram_families[:-1]))
                path.write_text(json.dumps(payload))
                with self.subTest(missing=missing), self.assertRaises(ValueError):
                    apple_qualify.validate_consumer(path, capabilities=profile.capabilities,
                        outputs=profile.outputs, diagram_families=profile.diagram_families, version="0.9.3")


class WorkflowSimulatorLifecycleTests(unittest.TestCase):
    def workflow_step(self, name):
        workflow = (apple_qualify.REPO_ROOT / ".github/workflows/release-apple.yml").read_text()
        step = workflow.split(f"      - name: {name}\n", 1)[1].split("\n      - name:", 1)[0]
        command = textwrap.dedent(step.split("        run: |\n", 1)[1])
        return command.split("python3 - <<'PY'\n", 1)[1].rsplit("\nPY", 1)[0]

    def test_workflow_boots_selected_simulator_and_waits_for_runtime_readiness(self):
        script = self.workflow_step("Boot workflow-owned simulator for both qualification paths")
        for state in ("Shutdown", "Booted", "unavailable"):
            devices = [] if state == "unavailable" else [
                {"udid": "workflow-simulator", "state": state, "isAvailable": True}]
            response = SimpleNamespace(stdout=json.dumps({"devices": {
                "com.apple.CoreSimulator.SimRuntime.iOS-26-0": devices}}))
            with self.subTest(state=state), tempfile.TemporaryDirectory() as directory:
                output = Path(directory) / "output"
                with (mock.patch.dict(os.environ, GITHUB_OUTPUT=str(output)),
                      mock.patch.object(subprocess, "run", return_value=response) as run):
                    if state == "unavailable":
                        with self.assertRaisesRegex(RuntimeError, "installed iOS simulator"):
                            exec(compile(script, "release-apple.yml:simulator", "exec"), {})
                        self.assertFalse(output.exists())
                        continue
                    exec(compile(script, "release-apple.yml:simulator", "exec"), {})
                    self.assertIn("udid=workflow-simulator", output.read_text())
                    self.assertIn(f"owned={str(state == 'Shutdown').lower()}", output.read_text())
                    run.assert_any_call(["xcrun", "simctl", "bootstatus", "workflow-simulator", "-b"],
                                        check=True, timeout=300)
                    boot_calls = [call for call in run.call_args_list if call.args[0][2] == "boot"]
                    self.assertEqual(len(boot_calls), int(state == "Shutdown"))

    def test_workflow_cleanup_timeout_is_diagnostic_after_qualification(self):
        script = self.workflow_step(
            "Shut down workflow-owned simulator without replacing qualification failures")
        failure = subprocess.TimeoutExpired(["xcrun", "simctl", "shutdown", "workflow-simulator"], 60)
        with tempfile.TemporaryDirectory() as directory, chdir(directory):
            Path("target").mkdir()
            runner_temp = Path(directory) / "runner temp"
            runner_temp.mkdir()
            with (mock.patch.dict(os.environ, SIMULATOR_UDID="workflow-simulator",
                                  RUNNER_TEMP=str(runner_temp)),
                  mock.patch.object(subprocess, "run", side_effect=failure),
                  redirect_stdout(io.StringIO()) as diagnostic):
                exec(compile(script, "release-apple.yml:simulator-cleanup", "exec"), {})
            report = json.loads((runner_temp / "apple-simulator-cleanup.json").read_text())
            self.assertEqual(report["status"], "cleanup-warning")
            self.assertEqual(report["error"], str(failure))
            self.assertIn("::warning::", diagnostic.getvalue())
            self.assertFalse(Path("target/apple-simulator-cleanup.json").exists())


class InstalledPackageFlowTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.package = self.root / "安装 包" / "Merman-swiftpm-v0.9.3"
        self.package.mkdir(parents=True)
        (self.package / "Package.swift").write_text('// fixture\n')
        source = self.root / "source.swift"
        source.write_text('import Merman\n')
        self.source = source
        self.calls = []
        self.failure = None
        self.cleanup_failure = None
        self.simulator_state = "Shutdown"
        self.different_original = False
        self.remote_url = None
        self.remote_revision = "b" * 40
        self.resolved_revision = self.remote_revision
        self.resolve_failure = False
        self.wrong_version = False
        self.binary_target = {"name": "MermanFFI", "type": "binary", "checksum": "a" * 64,
                              "url": "https://localhost:8443/Merman.xcframework-v0.9.3.zip"}
        self.enterContext(mock.patch.object(apple_qualify, "run", side_effect=self.process))

    def remote_fixture(self):
        self.remote_url = "https://localhost:8443/Merman.git"
        generated = self.package / "Sources/Merman/Generated/Merman.swift"
        generated.parent.mkdir(parents=True)
        generated.write_text("public struct Merman {}\n")
        (self.package / "Package.swift").write_text(
            '// swift-tools-version: 5.9\n// HTTPS binary manifest fixture\n')
        self.checkout = self.root / "resolved-checkout"
        shutil.copytree(self.package, self.checkout)

    def process(self, command, *, cwd, **options):
        command = [str(x) for x in command]
        self.calls.append((command, options))
        if command[:2] == ["swift", "package"]:
            self.assertIn("--cache-path", command)
            if command[-1] == "dump-package":
                self.assertIn("--scratch-path", command)
                return SimpleNamespace(stdout=json.dumps({"targets": [self.binary_target]}))
            if command[-1] == "resolve":
                if self.resolve_failure:
                    raise subprocess.CalledProcessError(1, command, stderr="SwiftPM artifact resolution failed")
                return SimpleNamespace(stdout="")
            self.assertEqual(command[-3:], ["show-dependencies", "--format", "json"])
            return SimpleNamespace(stdout=json.dumps({"dependencies": [
                {"url": self.remote_url, "path": str(self.checkout), "dependencies": []}]}))
        if command[:2] == ["git", "-C"]:
            self.assertEqual(Path(command[2]), self.checkout)
            if command[3:] == ["rev-parse", "HEAD"]:
                return SimpleNamespace(stdout=self.resolved_revision + "\n")
            self.assertEqual(command[3:], ["ls-files", "-z"])
            return SimpleNamespace(stdout="".join(path.relative_to(self.checkout).as_posix() + "\0"
                for path in sorted(self.checkout.rglob("*")) if path.is_file()))
        if command[:2] == ["swift", "build"]:
            project = Path(command[command.index("--package-path") + 1])
            manifest = (project / "Package.swift").read_text()
            expected_package = (project.parent.parent / "original-package"
                                if project.parent.name == "original-consumer" else self.package)
            if self.remote_url:
                self.assertIn(f'.package(url: "{self.remote_url}"', manifest)
                self.assertIn(f'revision: "{self.remote_revision}"', manifest)
                self.assertNotIn(json.dumps(str(expected_package), ensure_ascii=False), manifest)
                self.assertNotIn(".package(name: \"Merman\", path:", manifest)
                self.assertIn("--cache-path", command)
            else:
                self.assertIn(json.dumps(str(expected_package), ensure_ascii=False), manifest)
            binary_dir = project.parent / "bin"
            binary_dir.mkdir(exist_ok=True)
            (binary_dir / "InstalledConsumer").write_text("consumer binary")
            return SimpleNamespace(stdout=str(binary_dir))
        if command[0] == "uname":
            return SimpleNamespace(stdout="arm64\n")
        if command[:2] == ["xcrun", "--sdk"]:
            return SimpleNamespace(stdout="/SDK/" + command[2])
        if command[0] == "xcrun" and command[2:4] == ["list", "devices"]:
            return SimpleNamespace(stdout=json.dumps({"devices": {"com.apple.CoreSimulator.SimRuntime.iOS-26-0": [
                {"udid": "task-simulator", "isAvailable": True, "state": self.simulator_state}]}}))
        if command[0] == "xcrun" and command[2] in {"boot", "bootstatus", "shutdown"}:
            self.assertGreater(options.get("timeout", 0), 0)
            if command[2] == "shutdown" and self.cleanup_failure is not None:
                raise self.cleanup_failure
            if command[2] == self.failure:
                raise subprocess.TimeoutExpired(command, options["timeout"])
            return SimpleNamespace(stdout="")
        if command[0].endswith("InstalledConsumer") or (command[0] == "xcrun" and command[2] == "spawn"):
            self.assertGreater(options.get("timeout", 0), 0)
            if self.failure == "consumer" or (self.failure == "spawn" and command[0] == "xcrun"):
                raise subprocess.TimeoutExpired(command, options["timeout"])
            payload = consumer_payload()
            if self.wrong_version:
                payload["catalog"]["package_version"] = "0.9.2"
            if self.different_original and "original-consumer" in command[0]:
                payload["basic"]["svg"] = payload["basic"]["svg"].replace("Hello", "Hello!")
                payload["basic"]["metadata"]["byte_length"] += 1
            json.dump(payload, options["stdout"])
            return SimpleNamespace(stdout="")
        self.fail(f"unexpected external command: {command}")

    def test_unicode_package_manifest_and_device_simulator_builds(self):
        binary = apple_qualify.compile_consumer(self.package, self.source, self.root / "unicode")
        self.assertTrue(binary.is_file())
        manifest = (self.root / "unicode/consumer/Package.swift").read_text()
        self.assertNotIn(r"\u", manifest)
        report, _ = apple_qualify.qualify_package(repo_root=apple_qualify.REPO_ROOT,
            package_dir=self.package, work_dir=self.root / "installed", version="0.9.3", simulator=True)
        self.assertEqual(report["simulator_runtime"], "passed")
        self.assertEqual(report["device_build"], "passed")
        builds = [command for command, _ in self.calls if command[:2] == ["swift", "build"]]
        self.assertTrue(any("arm64-apple-ios14.0" in command for command in builds))
        self.assertTrue(any("arm64-apple-ios14.0-simulator" in command for command in builds))
        self.assertTrue(any(command[2:4] == ["spawn", "task-simulator"] for command, _ in self.calls))

    def test_swift_build_jobs_defaults_unthrottled_and_honors_env_override(self):
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("MERMAN_APPLE_SWIFT_JOBS", None)
            apple_qualify.compile_consumer(self.package, self.source, self.root / "default-jobs")
        default_build = [command for command, _ in self.calls if command[:2] == ["swift", "build"]][0]
        self.assertNotIn("--jobs", default_build)

        self.calls.clear()
        with mock.patch.dict(os.environ, {"MERMAN_APPLE_SWIFT_JOBS": "4"}):
            apple_qualify.compile_consumer(self.package, self.source, self.root / "custom-jobs")
        custom_build = [command for command, _ in self.calls if command[:2] == ["swift", "build"]][0]
        self.assertEqual(custom_build[custom_build.index("--jobs") + 1], "4")

        for invalid in ("0", "-2", "many"):
            with self.subTest(invalid=invalid), mock.patch.dict(os.environ, {"MERMAN_APPLE_SWIFT_JOBS": invalid}):
                with self.assertRaisesRegex(ValueError, "MERMAN_APPLE_SWIFT_JOBS"):
                    apple_qualify.compile_consumer(self.package, self.source, self.root / f"invalid-{invalid}")

    def test_skip_device_build_runs_macos_and_simulator_and_rejects_remote_or_compare(self):
        report, _ = apple_qualify.qualify_package(
            repo_root=apple_qualify.REPO_ROOT,
            package_dir=self.package,
            work_dir=self.root / "smoke-qualify",
            version="0.9.3",
            simulator=True,
            skip_device_build=True,
        )
        self.assertEqual(report["device_build"], "skipped-pr-smoke")
        self.assertEqual(report["simulator_runtime"], "passed")
        builds = [command for command, _ in self.calls if command[:2] == ["swift", "build"]]
        self.assertFalse(any("arm64-apple-ios14.0" in command for command in builds))
        self.assertTrue(any("arm64-apple-ios14.0-simulator" in command for command in builds))
        self.assertTrue(any(command[2:4] == ["spawn", "task-simulator"] for command, _ in self.calls))

        self.remote_fixture()
        self.calls.clear()
        for extra in (
            ["--compare-original"],
            ["--remote-package-url", self.remote_url, "--remote-package-revision", self.remote_revision],
        ):
            work = self.root / f"reject-skip-{len(extra)}"
            argv = [
                "apple_qualify.py",
                "--package-archive", str(self.remote_archive()),
                "--work-dir", str(work),
                "--version", "0.9.3",
                "--skip-device-build",
                *extra,
            ]
            with self.subTest(extra=extra), mock.patch.object(sys, "argv", argv), redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit):
                    apple_qualify.main()
            self.assertFalse(work.exists())
        self.assertEqual(self.calls, [])

    def test_simulator_timeout_attempts_bounded_owned_cleanup(self):
        for failure in ("bootstatus", "spawn"):
            with self.subTest(failure=failure):
                self.failure = failure
                self.calls.clear()
                with self.assertRaises(subprocess.TimeoutExpired):
                    apple_qualify.qualify_package(repo_root=apple_qualify.REPO_ROOT,
                        package_dir=self.package, work_dir=self.root / failure, version="0.9.3", simulator=True)
                self.assertTrue(any(command[2:4] == ["shutdown", "task-simulator"]
                                    for command, _ in self.calls))

    def test_workflow_booted_simulator_still_runs_consumer_without_owning_cleanup(self):
        self.simulator_state = "Booted"
        report, _ = apple_qualify.qualify_package(repo_root=apple_qualify.REPO_ROOT,
            package_dir=self.package, work_dir=self.root / "workflow-booted", version="0.9.3",
            simulator=True)
        self.assertEqual(report["simulator_runtime"], "passed")
        self.assertTrue(any(command[2:4] == ["spawn", "task-simulator"]
                            for command, _ in self.calls))
        self.assertFalse(any(command[:2] == ["xcrun", "simctl"]
                             and command[2] in {"boot", "bootstatus", "shutdown"}
                             for command, _ in self.calls))

    def test_simulator_cleanup_failure_preserves_verified_consumer_result(self):
        command = ["xcrun", "simctl", "shutdown", "task-simulator"]
        failures = (subprocess.TimeoutExpired(command, 30),
                    subprocess.CalledProcessError(1, command))
        for index, failure in enumerate(failures):
            self.cleanup_failure = failure
            work = self.root / f"cleanup-{index}"
            diagnostic = io.StringIO()
            with self.subTest(failure=type(failure).__name__), redirect_stderr(diagnostic):
                report, result = apple_qualify.qualify_package(repo_root=apple_qualify.REPO_ROOT,
                    package_dir=self.package, work_dir=work, version="0.9.3", simulator=True)
                self.assertEqual(report["simulator_runtime"], "passed")
                self.assertEqual(result, consumer_payload())
                self.assertIn(str(failure), report["simulator_cleanup_warning"])
                self.assertIn(str(failure), diagnostic.getvalue())
                cleanup = json.loads((work / "simulator-cleanup.json").read_text())
                self.assertEqual(cleanup["command"], command)
                self.assertEqual(cleanup["error"], str(failure))

    def test_simulator_cleanup_failure_does_not_mask_consumer_timeout(self):
        self.failure = "spawn"
        self.cleanup_failure = subprocess.TimeoutExpired(
            ["xcrun", "simctl", "shutdown", "task-simulator"], 30)
        work = self.root / "consumer-and-cleanup-failure"
        with redirect_stderr(io.StringIO()), self.assertRaises(subprocess.TimeoutExpired) as raised:
            apple_qualify.qualify_package(repo_root=apple_qualify.REPO_ROOT,
                package_dir=self.package, work_dir=work, version="0.9.3", simulator=True)
        self.assertEqual(raised.exception.cmd[2], "spawn")
        self.assertEqual(raised.exception.timeout, 120)
        self.assertTrue((work / "simulator-cleanup.json").is_file())

    def test_simulator_cleanup_failure_does_not_mask_invalid_runtime_output(self):
        self.cleanup_failure = subprocess.TimeoutExpired(
            ["xcrun", "simctl", "shutdown", "task-simulator"], 30)
        results = [consumer_payload(), ValueError("invalid simulator runtime output")]
        with (mock.patch.object(apple_qualify, "validate_consumer", side_effect=results),
              redirect_stderr(io.StringIO()),
              self.assertRaisesRegex(ValueError, "invalid simulator runtime output")):
            apple_qualify.qualify_package(repo_root=apple_qualify.REPO_ROOT,
                package_dir=self.package, work_dir=self.root / "invalid-runtime", version="0.9.3",
                simulator=True)

    def remote_archive(self):
        archive = self.root / "remote.zip"
        with zipfile.ZipFile(archive, "w") as zipped:
            for path in sorted(self.package.rglob("*")):
                if path.is_file():
                    zipped.write(path, "remote/" + path.relative_to(self.package).as_posix())
        return archive

    def remote_arguments(self, work):
        return ["apple_qualify.py", "--package-archive", str(self.remote_archive()),
                "--work-dir", str(work), "--version", "0.9.3",
                "--remote-package-url", self.remote_url,
                "--remote-package-revision", self.remote_revision, "--simulator"]

    def test_remote_entry_resolves_pinned_https_dependency_and_compares_final_sources(self):
        self.remote_fixture()
        work = self.root / "remote-consumer"
        with mock.patch.object(sys, "argv", self.remote_arguments(work)), redirect_stdout(io.StringIO()):
            self.assertEqual(apple_qualify.main(), 0)
        report = json.loads((work / "qualification.json").read_text())
        self.assertEqual(report["remote_dependency"], {
            "url": self.remote_url, "revision": self.remote_revision, "staged_sources": "matched"})
        self.assertEqual(report["simulator_runtime"], "passed")
        resolves = [command for command, _ in self.calls if command[:2] == ["swift", "package"]
                    and command[-1] == "resolve"]
        self.assertEqual(len(resolves), 3)

    def test_remote_resolution_source_revision_and_runtime_failures_never_write_success(self):
        self.remote_fixture()
        for failure in ("resolution", "revision", "facade", "manifest", "version"):
            with self.subTest(failure=failure):
                self.resolve_failure = failure == "resolution"
                self.resolved_revision = "c" * 40 if failure == "revision" else self.remote_revision
                self.wrong_version = failure == "version"
                changed = self.checkout / ("Sources/Merman/Generated/Merman.swift"
                                           if failure == "facade" else "Package.swift")
                original = changed.read_bytes()
                if failure == "facade":
                    changed.unlink()
                elif failure == "manifest":
                    changed.write_text("// different binary URL/checksum\n")
                work = self.root / failure
                try:
                    with mock.patch.object(sys, "argv", self.remote_arguments(work)):
                        with self.assertRaises((subprocess.CalledProcessError, ValueError)):
                            apple_qualify.main()
                    self.assertFalse((work / "qualification.json").exists())
                finally:
                    changed.write_bytes(original)

    def test_remote_entry_cannot_qualify_a_local_or_nonmatching_binary_reference(self):
        self.remote_fixture()
        targets = ({"name": "MermanFFI", "type": "binary", "path": "Merman.xcframework"},
                   dict(self.binary_target, url="http://localhost:8443/Merman.xcframework-v0.9.3.zip"),
                   dict(self.binary_target, url="https://localhost:8443/Merman.xcframework-v0.9.2.zip"))
        for index, target in enumerate(targets):
            self.binary_target = target
            work = self.root / f"wrong-reference-{index}"
            with self.subTest(index=index), mock.patch.object(sys, "argv", self.remote_arguments(work)):
                with self.assertRaises((ValueError, ArchiveVerificationError)):
                    apple_qualify.main()
            self.assertFalse((work / "qualification.json").exists())

    def test_remote_entry_requires_https_and_an_exact_revision_without_local_fallback(self):
        self.remote_fixture()
        cases = (("http://localhost/Merman.git", self.remote_revision),
                 ("file:///tmp/Merman.git", self.remote_revision),
                 ("https://user:secret@localhost/Merman.git", self.remote_revision),
                 (self.remote_url + "?token=secret", self.remote_revision),
                 (self.remote_url + "#fragment", self.remote_revision),
                 (self.remote_url, "main"), (self.remote_url, "v0.9.3"),
                 (self.remote_url, None), (None, self.remote_revision))
        for index, (url, revision) in enumerate(cases):
            work = self.root / f"invalid-{index}"
            arguments = self.remote_arguments(work)[:-5]
            if url is not None:
                arguments += ["--remote-package-url", url]
            if revision is not None:
                arguments += ["--remote-package-revision", revision]
            with (self.subTest(index=index), mock.patch.object(sys, "argv", arguments),
                  redirect_stderr(io.StringIO())):
                with self.assertRaises(SystemExit):
                    apple_qualify.main()
            self.assertFalse(work.exists())
        self.assertEqual(self.calls, [])

    def test_main_extracts_package_and_never_records_success_after_consumer_failure(self):
        archive = self.root / "package.zip"
        name = self.package.name
        with zipfile.ZipFile(archive, "w") as zipped:
            zipped.writestr(name + "/Package.swift", '// fixture\n')
        work = self.root / "work"
        self.package = work / "extracted" / name
        self.failure = "consumer"
        arguments = ["apple_qualify.py", "--package-archive", str(archive),
                     "--work-dir", str(work), "--version", "0.9.3"]
        with mock.patch.object(sys, "argv", arguments), self.assertRaises(subprocess.TimeoutExpired):
            apple_qualify.main()
        self.assertTrue((self.package / "Package.swift").is_file())
        self.assertFalse((work / "qualification.json").exists())

    def test_original_comparison_uses_original_libraries_and_rejects_changed_output(self):
        repo = self.root / "repo"
        (repo / "capabilities").mkdir(parents=True)
        (repo / "capabilities/artifact-profiles-v2.json").write_bytes(
            (apple_qualify.REPO_ROOT / "capabilities/artifact-profiles-v2.json").read_bytes())
        (repo / "platforms/apple/tests").mkdir(parents=True)
        (repo / "platforms/apple/tests/InstalledConsumer.swift").write_bytes(self.source.read_bytes())
        framework = self.package / "Merman.xcframework"
        library = framework / "macos-arm64/libmerman_uniffi.a"
        library.parent.mkdir(parents=True)
        library.write_bytes(b"cleaned native")
        (framework / "Info.plist").write_bytes(plistlib.dumps({"AvailableLibraries": [{
            "LibraryIdentifier": "macos-arm64", "LibraryPath": library.name,
            "SupportedPlatform": "macos", "SupportedArchitectures": ["arm64"],
        }]}))
        original = repo / "target/aarch64-apple-darwin/native-sdk/libmerman_uniffi.a"
        original.parent.mkdir(parents=True)
        original.write_bytes(random.Random(1).randbytes(16384))
        for mismatch in (False, True):
            self.different_original = mismatch
            work = self.root / ("different" if mismatch else "comparison")
            def compare():
                return apple_qualify.compare_original(repo_root=repo, package_dir=self.package,
                    work_dir=work, staged_result=consumer_payload(), version="0.9.3")
            if mismatch:
                with self.assertRaisesRegex(ValueError, "outputs differ"):
                    compare()
            else:
                report = compare()
                self.assertGreaterEqual(report["reduction_fraction"], 0.5)
            self.assertEqual((work / "original-package/Merman.xcframework/macos-arm64" / library.name).read_bytes(),
                             original.read_bytes())
        self.assertEqual(library.read_bytes(), b"cleaned native")


if __name__ == "__main__":
    unittest.main()
