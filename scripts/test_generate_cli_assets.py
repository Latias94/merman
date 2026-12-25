#!/usr/bin/env python3
"""Tests for the checked merman-cli support-asset generator."""

from __future__ import annotations

from pathlib import Path
import subprocess
import sys
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import generate_cli_assets as generator


class CliAssetGenerationTests(unittest.TestCase):
    def test_cargo_test_rejects_an_undiscovered_filtered_test(self) -> None:
        completed = subprocess.CompletedProcess([], 0, "unrelated::test: test\n", "")
        with (
            mock.patch.object(generator, "cargo_feature_args", return_value=[]),
            mock.patch.object(generator.subprocess, "run", return_value=completed) as run,
            self.assertRaisesRegex(RuntimeError, "did not discover required CLI asset test"),
        ):
            generator.cargo_test(
                generator.CHECK_TEST,
                ignored=False,
                environment={},
            )

        run.assert_called_once()
        self.assertIn("--list", run.call_args.args[0])

    def test_cargo_test_executes_the_discovered_test(self) -> None:
        discovered = subprocess.CompletedProcess(
            [],
            0,
            f"{generator.CHECK_TEST}: test\n",
            "",
        )
        executed = subprocess.CompletedProcess([], 0, "", "")
        with (
            mock.patch.object(generator, "cargo_feature_args", return_value=[]),
            mock.patch.object(
                generator.subprocess,
                "run",
                side_effect=[discovered, executed],
            ) as run,
        ):
            generator.cargo_test(
                generator.CHECK_TEST,
                ignored=False,
                environment={},
            )

        self.assertEqual(run.call_count, 2)
        for call in run.call_args_list:
            command = call.args[0]
            self.assertIn("--lib", command)
            self.assertNotIn("--bin", command)
        self.assertIn("--list", run.call_args_list[0].args[0])
        self.assertIn("--exact", run.call_args_list[1].args[0])

    def test_ignored_writer_is_filtered_during_discovery_and_execution(self) -> None:
        discovered = subprocess.CompletedProcess(
            [],
            0,
            f"{generator.WRITE_TEST}: test\n",
            "",
        )
        executed = subprocess.CompletedProcess([], 0, "", "")
        with (
            mock.patch.object(generator, "cargo_feature_args", return_value=[]),
            mock.patch.object(
                generator.subprocess,
                "run",
                side_effect=[discovered, executed],
            ) as run,
        ):
            generator.cargo_test(
                generator.WRITE_TEST,
                ignored=True,
                environment={},
            )

        self.assertIn("--ignored", run.call_args_list[0].args[0])
        self.assertIn("--ignored", run.call_args_list[1].args[0])

    def test_source_package_requires_both_cli_entrypoints(self) -> None:
        with (
            mock.patch.object(generator, "package_paths", return_value=set()),
            self.assertRaisesRegex(RuntimeError, r"(?s)src/lib\.rs.*src/main\.rs"),
        ):
            generator.verify_source_package()

    def test_build_test_executable_locates_lib_test_binary_once(self) -> None:
        import json

        artifact_line = json.dumps({
            "reason": "compiler-artifact",
            "target": {"name": "merman_cli", "kind": ["lib"]},
            "profile": {"test": True},
            "executable": "/tmp/target/debug/deps/merman_cli-abc123",
        })
        completed = subprocess.CompletedProcess([], 0, artifact_line + "\n", "")
        with (
            mock.patch.object(generator, "cargo_feature_args", return_value=["--no-default-features"]),
            mock.patch.object(generator.subprocess, "run", return_value=completed) as run,
        ):
            executable = generator.build_test_executable({"PATH": "test"})

        self.assertEqual(executable, Path("/tmp/target/debug/deps/merman_cli-abc123"))
        command = run.call_args.args[0]
        self.assertIn("--no-run", command)
        self.assertIn("--message-format=json", command)
        self.assertIn("--lib", command)

    def test_main_builds_once_and_runs_both_temporal_environments_directly(self) -> None:
        fake_binary = Path("/tmp/target/debug/deps/merman_cli-abc123")
        with (
            mock.patch.object(generator, "parse_args", return_value=mock.Mock(write=False, check=True)),
            mock.patch.object(generator, "build_test_executable", return_value=fake_binary) as build,
            mock.patch.object(generator, "run_test_executable") as run_exec,
            mock.patch.object(generator, "verify_source_package") as verify_pkg,
        ):
            self.assertEqual(generator.main(), 0)

        build.assert_called_once()
        self.assertEqual(run_exec.call_count, len(generator.TEMPORAL_CHECK_ENVIRONMENTS))
        for call, expected_env in zip(run_exec.call_args_list, generator.TEMPORAL_CHECK_ENVIRONMENTS, strict=True):
            self.assertEqual(call.args, (fake_binary, generator.CHECK_TEST))
            self.assertFalse(call.kwargs["ignored"])
            for key, value in expected_env.items():
                self.assertEqual(call.kwargs["environment"][key], value)
        verify_pkg.assert_called_once()


if __name__ == "__main__":
    unittest.main()
