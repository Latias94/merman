#!/usr/bin/env python3
"""Tests for fresh registry-dependent compilation checks."""

from __future__ import annotations

import json
from pathlib import Path
import subprocess
import tempfile
import tomllib
import unittest
from unittest import mock

from scripts import release_registry_dependents as release


def resolution(
    candidate: Path,
    version: str,
    *,
    selected="candidate",
    dependent_version="0.7.0",
    old_version="0.12.8",
):
    return json.dumps({
        "packages": [
            {"id": "consumer", "name": "merman-render", "version": dependent_version},
            {"id": "adapter", "name": "adapter"},
            {"id": "candidate", "name": "roughr-merman", "version": version,
             "source": None, "manifest_path": str(candidate / "Cargo.toml")},
            {"id": "old", "name": "roughr-merman", "version": old_version, "source": "registry+crates.io"},
        ],
        "resolve": {"root": "root", "nodes": [
            {"id": "root", "dependencies": ["consumer", "candidate"]},
            {"id": "consumer", "dependencies": ["adapter"]},
            {"id": "adapter", "dependencies": [selected]},
            {"id": "candidate", "dependencies": []},
            {"id": "old", "dependencies": []},
        ]},
    })


class RegistryDependentTests(unittest.TestCase):
    def test_parse_spec_requires_exact_package_and_version(self) -> None:
        self.assertEqual(
            release.parse_spec("roughr-merman=0.12.3", option="--dependency"),
            release.PackageSpec("roughr-merman", "0.12.3"),
        )
        for value in ("roughr-merman", "roughr-merman=0.12", "bad name=1.0.0"):
            with self.subTest(value=value), self.assertRaises(release.RegistryDependentError):
                release.parse_spec(value, option="--dependent")

    def test_render_manifest_patches_only_candidate_dependency(self) -> None:
        legacy_manifest = release.render_manifest(
            release.PackageSpec("roughr-merman", "0.12.3"),
            release.PackageSpec("merman-render", "0.10.0-alpha.2"),
            candidate_path=Path("/tmp/candidate"),
        )
        self.assertIn('"merman-render" = { version = "=0.10.0-alpha.2" }', legacy_manifest)
        self.assertNotIn("rough-svg", legacy_manifest)
        self.assertNotIn('"roughr-merman" = { version = "=0.12.3" }', legacy_manifest)
        self.assertIn('[patch.crates-io]', legacy_manifest)
        candidate_path = release.toml_string(str(Path("/tmp/candidate")))
        self.assertIn(
            f'"roughr-merman" = {{ path = {candidate_path} }}',
            legacy_manifest,
        )
        modern_manifest = release.render_manifest(
            release.PackageSpec("roughr-merman", "0.13.0"),
            release.PackageSpec("merman-render", "0.13.0"),
            candidate_path=Path("/tmp/candidate"),
        )
        self.assertIn(
            '"merman-render" = { version = "=0.13.0", features = ["rough-svg"] }',
            modern_manifest,
        )

    def test_verify_runs_both_lanes_without_reusing_a_lockfile(self) -> None:
        calls: list[tuple[list[str], Path, str, str]] = []

        def fake_check(command, *, cwd, env):
            if command[1] == "metadata":
                self.assertEqual(command[2:], ["--manifest-path", str(cwd / "Cargo.toml"), "--format-version", "1"])
                self.assertFalse((cwd / "Cargo.lock").exists())
                (cwd / "Cargo.lock").touch()
                spec = tomllib.loads((cwd / "Cargo.toml").read_text())["dependencies"]["merman-render"]
                data = resolution(candidate, "0.12.3", dependent_version=spec["version"][1:])
                return subprocess.CompletedProcess(command, 0, data, "")
            self.assertEqual(command[1], "check")
            self.assertEqual("--locked" in command, cwd.name.startswith("candidate-"))
            self.assertEqual((cwd / "Cargo.lock").exists(), "--locked" in command)
            calls.append(
                (
                    command,
                    cwd,
                    (cwd / "Cargo.toml").read_text(),
                    env["CARGO_TARGET_DIR"],
                )
            )
            return subprocess.CompletedProcess(command, 0, "", "")

        with tempfile.TemporaryDirectory() as temp_dir:
            candidate = Path(temp_dir) / "candidate"
            candidate.mkdir()
            (candidate / "Cargo.toml").write_text(
                '[package]\nname = "roughr-merman"\nversion = "0.12.3"\n',
                encoding="utf-8",
            )
            release.verify(
                release.PackageSpec("roughr-merman", "0.12.3"),
                (
                    release.PackageSpec("merman-render", "0.13.0"),
                    release.PackageSpec("merman-render", "0.10.0-alpha.2"),
                ),
                candidate_path=candidate,
                target_directory=Path(temp_dir) / "shared-target",
                run_check=fake_check,
            )

        self.assertEqual(len(calls), 4)
        self.assertEqual(sum("[patch.crates-io]" in text for _, _, text, _ in calls), 2)
        self.assertEqual(sum("[patch.crates-io]" not in text for _, _, text, _ in calls), 2)
        self.assertEqual(
            sum(
                '"merman-render" = { version = "=0.13.0", features = ["rough-svg"] }' in text
                for _, _, text, _ in calls
            ),
            2,
        )
        self.assertEqual(
            sum(
                '"merman-render" = { version = "=0.10.0-alpha.2" }' in text
                for _, _, text, _ in calls
            ),
            2,
        )
        self.assertTrue(
            all("--manifest-path" in command for command, _, _, _ in calls)
        )
        self.assertEqual(len({target for _, _, _, target in calls}), 1)

    def test_ignored_patch_never_reports_a_candidate_compile(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            candidate = Path(temp_dir)
            (candidate / "Cargo.toml").write_text('[package]\nname = "roughr-merman"\nversion = "0.13.0"\n')
            data = resolution(candidate, "0.13.0", selected="old")
            dependency = release.PackageSpec("roughr-merman", "0.13.0")
            dependents = (release.PackageSpec("merman-render", "0.7.0"),)
            runner = mock.Mock(return_value=subprocess.CompletedProcess([], 0, data, ""))
            with self.assertRaisesRegex(release.RegistryDependentError, "did not select.*0.13.0.*0.12.8"):
                release.verify(dependency, dependents, candidate_path=candidate, run_check=runner)
            self.assertEqual(runner.call_count, 1)
            runner.reset_mock()
            with mock.patch("builtins.print") as output:
                release.verify(dependency, dependents, candidate_path=candidate, run_check=runner,
                               allow_incompatible_published_dependents=True)
            self.assertEqual([call.args[0][1] for call in runner.call_args_list], ["metadata", "check"])
            self.assertIn("SKIPPED", output.call_args_list[0].args[0])
            output.assert_called_with("registry: merman-render 0.7.0 compiled")

    def test_candidate_must_match_the_local_manifest_even_with_an_opt_out(self) -> None:
        candidate = Path.cwd() / "candidate"
        for data in (resolution(candidate.parent, "0.13.0"), resolution(candidate, "0.12.8"), "{}"):
            with self.subTest(data=data), self.assertRaises(release.RegistryDependentError):
                release.candidate_selected(
                    data, release.PackageSpec("roughr-merman", "0.13.0"),
                    release.PackageSpec("merman-render", "0.7.0"), candidate, allow_incompatible=True,
                )

    def test_same_semver_line_registry_version_fails_even_with_opt_out(self) -> None:
        candidate = Path.cwd() / "candidate"
        for candidate_ver, registry_ver in (
            ("0.13.1", "0.13.0"),
            ("0.13.0", "0.13.0-alpha.1"),
            ("1.2.0", "1.1.0"),
            ("0.0.1", "0.0.1"),
        ):
            data = resolution(candidate, candidate_ver, selected="old", old_version=registry_ver)
            with self.subTest(candidate=candidate_ver, registry=registry_ver), self.assertRaises(
                release.RegistryDependentError
            ):
                release.candidate_selected(
                    data,
                    release.PackageSpec("roughr-merman", candidate_ver),
                    release.PackageSpec("merman-render", "0.13.1"),
                    candidate,
                    allow_incompatible=True,
                )

    def test_semver_compat_line_rules(self) -> None:
        self.assertEqual(release.semver_compat_line("0.12.8"), (0, 12))
        self.assertEqual(release.semver_compat_line("0.13.0"), (0, 13))
        self.assertEqual(release.semver_compat_line("0.13.1"), (0, 13))
        self.assertEqual(release.semver_compat_line("0.13.0-alpha.2+build"), (0, 13))
        self.assertEqual(release.semver_compat_line("0.0.2"), (0, 0, 2))
        self.assertEqual(release.semver_compat_line("1.4.9"), (1,))
        self.assertEqual(release.semver_compat_line("2.0.0"), (2,))

    def test_verify_rejects_candidate_version_drift(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            candidate = Path(temp_dir)
            (candidate / "Cargo.toml").write_text(
                '[package]\nname = "roughr-merman"\nversion = "0.12.4"\n',
                encoding="utf-8",
            )
            with self.assertRaisesRegex(release.RegistryDependentError, "does not match"):
                release.verify(
                    release.PackageSpec("roughr-merman", "0.12.3"),
                    (release.PackageSpec("merman-render", "0.7.0"),),
                    candidate_path=candidate,
                    run_check=lambda **_kwargs: subprocess.CompletedProcess([], 0),
                )

    def test_verify_reports_compile_failure_with_lane(self) -> None:
        def failed(command, *, cwd, env):
            return subprocess.CompletedProcess(command, 101, "", "dependency conflict")

        with self.assertRaisesRegex(
            release.RegistryDependentError,
            r"registry registry-dependent check failed for merman-render 0\.7\.0",
        ):
            release.verify(
                release.PackageSpec("roughr-merman", "0.12.3"),
                (release.PackageSpec("merman-render", "0.7.0"),),
                candidate_path=None,
                run_check=failed,
            )


if __name__ == "__main__":
    unittest.main()
