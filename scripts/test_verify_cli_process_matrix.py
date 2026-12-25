#!/usr/bin/env python3
"""Tests for the exact merman-cli process-level feature matrix."""

from __future__ import annotations

import io
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import verify_cli_process_matrix as matrix


CLI_MANIFEST = tomllib.loads(
    (matrix.REPO_ROOT / "crates/merman-cli/Cargo.toml").read_text(encoding="utf-8")
)
CLI_RELEASE_FEATURES = tuple(
    next(
        profile["cargo"]["features"]
        for profile in json.loads(
            (matrix.REPO_ROOT / "capabilities/artifact-profiles-v2.json").read_text(
                encoding="utf-8"
            )
        )["profiles"]
        if profile["id"] == "cli-release"
    )
)


EXPECTED_SELECTIONS = (
    ("base", (), "exact"),
    ("analysis", ("all-diagrams", "analysis"), "exact"),
    ("svg", ("all-diagrams", "layout-dagre", "parity-svg", "svg"), "exact"),
    ("ascii", ("all-diagrams", "ascii"), "exact"),
    ("local-icons", ("all-diagrams", "icons", "layout-dagre", "parity-svg"), "exact"),
    ("markdown", ("all-diagrams", "layout-dagre", "markdown", "parity-svg"), "exact"),
    ("parallel-markdown", ("all-diagrams", "layout-dagre", "parallel-markdown", "parity-svg"), "exact"),
    ("network-icons", ("all-diagrams", "layout-dagre", "network-icons", "parity-svg"), "exact"),
    ("png", ("all-diagrams", "layout-dagre", "parity-svg", "png"), "exact"),
    ("jpeg", ("all-diagrams", "jpeg", "layout-dagre", "parity-svg"), "exact"),
    ("pdf", ("all-diagrams", "layout-dagre", "parity-svg", "pdf"), "exact"),
    ("parallel-pdf", ("all-diagrams", "layout-dagre", "parallel-markdown", "parity-svg", "pdf"), "exact"),
    ("cytoscape-layout", ("all-diagrams", "layout-cytoscape", "parity-svg"), "exact"),
    ("elk-layout", ("all-diagrams", "layout-elk", "parity-svg"), "exact"),
    ("grid-layout", ("all-diagrams", "layout-grid", "parity-svg"), "exact"),
    ("layered-layout", ("all-diagrams", "layout-layered", "parity-svg"), "exact"),
    ("math", ("all-diagrams", "layout-dagre", "math", "parity-svg"), "exact"),
    ("rustdoc", ("all-diagrams", "layout-dagre", "rustdoc"), "exact"),
    ("completions", ("shell-completions",), "exact"),
    ("svg-completions", ("shell-completions", "svg"), "exact"),
    ("system-clock", ("all-diagrams", "system-clock"), "exact"),
    ("system-timezone", ("all-diagrams", "system-timezone"), "exact"),
    ("system-random", ("all-diagrams", "system-random"), "exact"),
    ("system-timing", ("all-diagrams", "system-timing"), "exact"),
    ("default", (), "default"),
    ("release", CLI_RELEASE_FEATURES, "exact"),
)


def selection_projection(profile: matrix.ProfileCase) -> tuple[object, ...]:
    return (
        profile.case_id,
        profile.features,
        "default" if profile.use_default_features else "exact",
    )


def expected_command(selection: tuple[object, ...]) -> list[str]:
    case_id, raw_features, mode = selection
    features = tuple(raw_features)
    command = ["cargo", "nextest", "run", "-p", "merman-cli"]
    if mode == "exact":
        command.append("--no-default-features")
        if features:
            command.extend(["--features", ",".join(features)])
    command.extend(["--test", "profile_contract"])
    if case_id == "release":
        command.append("--lib")
        for target_name in (
            "cli_native_contract",
            "distribution_assets",
            "mmdc_contract",
            "cli_contract",
            "process_contract",
            "resource_limits",
            "output_integrity",
        ):
            command.extend(["--test", target_name])
    return command


class CliProcessMatrixTests(unittest.TestCase):
    def test_matrix_matches_the_complete_selection_table(self) -> None:
        self.assertTupleEqual(
            tuple(selection_projection(profile) for profile in matrix.PROFILE_CASES),
            EXPECTED_SELECTIONS,
        )
        self.assertEqual(
            len({profile.case_id for profile in matrix.PROFILE_CASES}),
            len(matrix.PROFILE_CASES),
        )
        for profile in matrix.PROFILE_CASES:
            with self.subTest(profile=profile.case_id):
                self.assertTrue(profile.name)
                self.assertTrue(profile.workflow)

    def test_cli_defaults_select_standard_diagram_workflows(self) -> None:
        features = CLI_MANIFEST["features"]
        public_features = set(features) - {"default"}
        diagram_selectors = {
            feature for feature in public_features if feature.startswith("diagram-")
        }
        expected_defaults = public_features - diagram_selectors - {
            "bundled-fonts",
            "layout-grid",
            "layout-layered",
            "platform-system-font-query",
            "math",
            "network-icons",
        }
        self.assertSetEqual(
            set(features["default"]),
            expected_defaults,
            "workspace defaults select all-diagrams and the standard CLI workflows",
        )
        self.assertIn("layout-dagre", features["default"])
        self.assertIn("layout-elk", features["default"])
        self.assertIn("layout-shoal", features["default"])
        self.assertIn("native-fonts", features["default"])
        self.assertIn("system-fonts", features["default"])
        self.assertIn("platform-system-font-default", features["default"])
        self.assertNotIn("platform-system-font-query", features["default"])
        self.assertIn("rustdoc", public_features)
        self.assertIn("rustdoc", features["default"])
        self.assertNotIn("layout-dagre", {edge.rsplit("/", 1)[-1] for edge in features["rustdoc"]})
        self.assertNotIn("math", features["default"])
        self.assertIn("layout-dagre", CLI_RELEASE_FEATURES)
        self.assertIn("layout-shoal", CLI_RELEASE_FEATURES)
        self.assertNotIn("layout-grid", CLI_RELEASE_FEATURES)
        self.assertNotIn("layout-layered", CLI_RELEASE_FEATURES)
        self.assertIn("math", CLI_RELEASE_FEATURES)
        self.assertIn("platform-system-font-default", CLI_RELEASE_FEATURES)

    def test_network_gated_targets_can_run_with_the_release_features(self) -> None:
        release_features = set(CLI_RELEASE_FEATURES)
        targets_by_name = {target["name"]: target for target in CLI_MANIFEST["test"]}
        for target in CLI_MANIFEST["test"]:
            required = set(target.get("required-features", ()))
            if "network-icons" in required:
                with self.subTest(target=target["name"]):
                    self.assertIn(target["name"], matrix.RELEASE_TEST_TARGETS)
                    self.assertLessEqual(required, release_features)
        for target_name in matrix.RELEASE_TEST_TARGETS:
            with self.subTest(release_target=target_name):
                self.assertIn(target_name, targets_by_name)
                required = set(targets_by_name[target_name].get("required-features", ()))
                self.assertLessEqual(required, release_features)

    def test_unlocked_commands_project_every_selection_exactly(self) -> None:
        self.assertListEqual(
            [
                matrix.cargo_nextest_args(profile)
                for profile in matrix.PROFILE_CASES
            ],
            [expected_command(selection) for selection in EXPECTED_SELECTIONS],
        )

    def test_locked_is_forwarded_once_to_every_cargo_invocation(self) -> None:
        for profile in matrix.PROFILE_CASES:
            with self.subTest(profile=profile.case_id):
                command = matrix.cargo_nextest_args(profile, locked=True)
                self.assertEqual(command.count("--locked"), 1)
                self.assertEqual(command[:4], ["cargo", "nextest", "run", "--locked"])

    def test_runner_receives_repository_cwd_and_an_isolated_case_environment(
        self,
    ) -> None:
        calls: list[tuple[list[str], dict[str, object]]] = []
        source_environment = {"PATH": "synthetic", "CALLER_VALUE": "preserved"}

        def runner(command: list[str], **kwargs: object) -> subprocess.CompletedProcess:
            calls.append((command, kwargs))
            return subprocess.CompletedProcess(command, 0)

        with tempfile.TemporaryDirectory() as temp_dir:
            repo_root = Path(temp_dir)
            matrix.run_process_matrix(
                locked=True,
                repo_root=repo_root,
                environment=source_environment,
                runner=runner,
            )

        self.assertEqual(len(calls), len(matrix.PROFILE_CASES))
        self.assertDictEqual(
            source_environment,
            {"PATH": "synthetic", "CALLER_VALUE": "preserved"},
        )
        for (command, kwargs), profile in zip(
            calls, matrix.PROFILE_CASES, strict=True
        ):
            with self.subTest(profile=profile.case_id):
                self.assertEqual(
                    command,
                    matrix.cargo_nextest_args(profile, locked=True),
                )
                self.assertEqual(kwargs["cwd"], repo_root)
                self.assertEqual(kwargs["timeout"], matrix.CASE_TIMEOUT_SECONDS)
                self.assertDictEqual(
                    kwargs["env"],
                    {
                        "PATH": "synthetic",
                        "CALLER_VALUE": "preserved",
                        matrix.PROFILE_CASE_ENV: profile.case_id,
                    },
                )
                self.assertIsNot(kwargs["env"], source_environment)

    def test_first_nonzero_case_stops_the_matrix_and_reports_its_identity(self) -> None:
        calls: list[str] = []

        def runner(command: list[str], **_kwargs: object) -> subprocess.CompletedProcess:
            case_id = matrix.PROFILE_CASES[len(calls)].case_id
            calls.append(case_id)
            return subprocess.CompletedProcess(
                command,
                73 if case_id == "svg" else 0,
            )

        with self.assertRaises(matrix.ProcessMatrixError) as raised:
            matrix.run_process_matrix(
                environment={},
                runner=runner,
            )

        self.assertEqual(calls, ["base", "analysis", "svg"])
        self.assertEqual(raised.exception.profile.case_id, "svg")
        self.assertEqual(raised.exception.returncode, 73)
        self.assertIn("'SVG'", str(raised.exception))
        self.assertIn("status 73", str(raised.exception))

    def test_process_start_failure_is_attributed_to_the_current_case(self) -> None:
        profile = matrix.PROFILE_CASES[0]

        def runner(
            _command: list[str], **_kwargs: object
        ) -> subprocess.CompletedProcess:
            raise FileNotFoundError("cargo")

        with self.assertRaises(matrix.ProcessMatrixError) as raised:
            matrix.run_process_matrix(
                environment={},
                runner=runner,
                profiles=(profile,),
            )

        self.assertIs(raised.exception.profile, profile)
        self.assertIsNone(raised.exception.returncode)
        self.assertIn("could not start Cargo", str(raised.exception))

    def test_timeout_is_attributed_to_the_current_case_and_stops_the_matrix(self) -> None:
        profile = matrix.PROFILE_CASES[1]

        def runner(
            command: list[str], **kwargs: object
        ) -> subprocess.CompletedProcess:
            raise subprocess.TimeoutExpired(command, kwargs["timeout"])

        with self.assertRaises(matrix.ProcessMatrixError) as raised:
            matrix.run_process_matrix(
                environment={},
                runner=runner,
                profiles=(profile,),
            )

        self.assertIs(raised.exception.profile, profile)
        self.assertIsNone(raised.exception.returncode)
        self.assertIn("timed out", str(raised.exception))
        self.assertIn(str(matrix.CASE_TIMEOUT_SECONDS), str(raised.exception))
        self.assertIn(matrix.ProcessCleanup.UNCONFIRMED.value, str(raised.exception))

    def test_timeout_reports_the_confirmed_cleanup_scope(self) -> None:
        profile = matrix.PROFILE_CASES[0]
        for cleanup in matrix.ProcessCleanup:
            with self.subTest(cleanup=cleanup):
                timeout = subprocess.TimeoutExpired("cargo", 1)
                process = mock.Mock(pid=91)
                process.wait.side_effect = timeout
                with (
                    mock.patch.object(matrix.subprocess, "Popen", return_value=process),
                    mock.patch.object(matrix, "_terminate_process_tree", return_value=cleanup),
                    self.assertRaises(matrix.ProcessMatrixError) as raised,
                ):
                    matrix.run_process_matrix(environment={}, profiles=(profile,))
                self.assertIs(raised.exception.__cause__, timeout)
                self.assertTrue(str(raised.exception).endswith(cleanup.value))

    @unittest.skipUnless(os.name == "posix", "process-group assertion is POSIX-specific")
    def test_timeout_runner_creates_and_terminates_an_isolated_process_group(self) -> None:
        command = [
            sys.executable,
            "-c",
            "import subprocess, sys, time; subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)']); time.sleep(60)",
        ]

        with self.assertRaises(subprocess.TimeoutExpired):
            matrix.run_case_subprocess(
                command,
                cwd=Path.cwd(),
                env=os.environ,
                timeout=0.05,
            )

    @unittest.skipUnless(os.name == "posix", "process-group assertion is POSIX-specific")
    def test_parent_exit_does_not_skip_forced_process_group_cleanup(self) -> None:
        process = mock.Mock(pid=73)
        process.poll.return_value = 0
        with (
            mock.patch.object(matrix, "TERMINATION_GRACE_SECONDS", 0.0),
            mock.patch.object(matrix.os, "killpg") as kill_group,
        ):
            self.assertIs(matrix._terminate_process_tree(process), matrix.ProcessCleanup.TREE)

        self.assertEqual(
            kill_group.call_args_list,
            [
                mock.call(73, signal.SIGTERM),
                mock.call(73, signal.SIGKILL),
            ],
        )
        process.wait.assert_called_once_with(timeout=0.0)

    def test_windows_cleanup_targets_the_complete_process_tree(self) -> None:
        process = mock.Mock(pid=91)
        process.poll.return_value = 0
        with mock.patch.object(matrix.subprocess, "run") as run:
            run.return_value.returncode = 0
            self.assertIs(matrix._terminate_windows_process_tree(process), matrix.ProcessCleanup.TREE)

        run.assert_called_once_with(
            ["taskkill", "/PID", "91", "/T", "/F"],
            check=False,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=matrix.TERMINATION_GRACE_SECONDS,
        )
        process.kill.assert_not_called()
        process.wait.assert_called_once_with(timeout=matrix.TERMINATION_GRACE_SECONDS)

    def test_windows_cleanup_falls_back_after_taskkill_failure(self) -> None:
        for result, side_effect in (
            (subprocess.CompletedProcess([], 1), None),
            (None, OSError("taskkill unavailable")),
            (None, subprocess.TimeoutExpired("taskkill", 1)),
        ):
            for alive in (True, False):
                with self.subTest(result=result, side_effect=side_effect, alive=alive):
                    process = mock.Mock(pid=91)
                    process.poll.return_value = None if alive else 0
                    with mock.patch.object(matrix.subprocess, "run", return_value=result, side_effect=side_effect):
                        self.assertIs(matrix._terminate_windows_process_tree(process), matrix.ProcessCleanup.ROOT)
                    self.assertEqual(process.kill.call_count, int(alive))
                    process.wait.assert_called_once_with(timeout=matrix.TERMINATION_GRACE_SECONDS)

    def test_windows_cleanup_bounds_wait_after_successful_taskkill(self) -> None:
        process = mock.Mock(pid=91)
        process.poll.return_value = None
        process.wait.side_effect = [subprocess.TimeoutExpired("cargo", 1), 0]
        with mock.patch.object(matrix.subprocess, "run", return_value=subprocess.CompletedProcess([], 0)):
            self.assertIs(matrix._terminate_windows_process_tree(process), matrix.ProcessCleanup.ROOT)
        process.kill.assert_called_once_with()
        self.assertEqual(process.wait.call_args_list, [mock.call(timeout=matrix.TERMINATION_GRACE_SECONDS)] * 2)

    def test_windows_cleanup_failure_preserves_the_original_case_timeout(self) -> None:
        for cleanup_error in (OSError("wait failed"), subprocess.TimeoutExpired("cleanup", 1)):
            with self.subTest(cleanup_error=cleanup_error):
                timeout = subprocess.TimeoutExpired("cargo", 1)
                process = mock.Mock(pid=91)
                process.wait.side_effect = [timeout, cleanup_error]
                process.poll.return_value = None
                process.kill.side_effect = OSError("kill failed")
                with (
                    mock.patch.object(matrix, "_terminate_process_tree", matrix._terminate_windows_process_tree),
                    mock.patch.object(matrix.subprocess, "Popen", return_value=process),
                    mock.patch.object(matrix.subprocess, "run", side_effect=OSError("taskkill missing")),
                    self.assertRaises(subprocess.TimeoutExpired) as raised,
                ):
                    matrix.run_case_subprocess(["cargo"], cwd=Path.cwd(), env={}, timeout=1)
                self.assertIs(raised.exception, timeout)
                self.assertIs(timeout.process_cleanup, matrix.ProcessCleanup.UNCONFIRMED)

    def test_main_preserves_a_valid_failing_exit_code_and_prints_the_case(
        self,
    ) -> None:
        failure = matrix.ProcessMatrixError(
            matrix.PROFILE_CASES[1],
            "nextest exited with status 17",
            returncode=17,
        )
        stderr = io.StringIO()
        with (
            mock.patch.object(matrix, "run_process_matrix", side_effect=failure) as run,
            mock.patch.object(sys, "stderr", stderr),
        ):
            self.assertEqual(matrix.main(["--locked"]), 17)

        run.assert_called_once_with(locked=True)
        self.assertIn("Analysis", stderr.getvalue())
        self.assertIn("status 17", stderr.getvalue())

    def test_main_maps_start_failures_and_invalid_exit_codes_to_one(self) -> None:
        failures = (
            matrix.ProcessMatrixError(matrix.PROFILE_CASES[0], "start failed"),
            matrix.ProcessMatrixError(
                matrix.PROFILE_CASES[0],
                "invalid status",
                returncode=999,
            ),
        )
        for failure in failures:
            with (
                self.subTest(failure=failure),
                mock.patch.object(
                    matrix,
                    "run_process_matrix",
                    side_effect=failure,
                ),
                mock.patch.object(sys, "stderr", io.StringIO()),
            ):
                self.assertEqual(matrix.main([]), 1)

    def test_shard_partition_is_disjoint_complete_and_validates_bounds(self) -> None:
        shard1 = matrix.select_shard_profiles(matrix.PROFILE_CASES, matrix.parse_shard("1/2"))
        shard2 = matrix.select_shard_profiles(matrix.PROFILE_CASES, matrix.parse_shard("2/2"))
        self.assertEqual(len(shard1) + len(shard2), len(matrix.PROFILE_CASES))
        self.assertEqual(
            {p.case_id for p in shard1} | {p.case_id for p in shard2},
            {p.case_id for p in matrix.PROFILE_CASES},
        )
        self.assertEqual({p.case_id for p in shard1} & {p.case_id for p in shard2}, set())
        self.assertIn("default", {p.case_id for p in shard1})
        self.assertIn("release", {p.case_id for p in shard2})

        for invalid in ("0/2", "3/2", "1/0", "abc", "1/2/3"):
            with self.subTest(invalid=invalid):
                with self.assertRaises(ValueError):
                    matrix.parse_shard(invalid)
                with mock.patch.object(sys, "stderr", io.StringIO()):
                    self.assertEqual(matrix.main(["--shard", invalid]), 2)

    def test_main_forwards_shard_and_nextest_profile(self) -> None:
        with mock.patch.object(matrix, "run_process_matrix") as run:
            self.assertEqual(
                matrix.main(["--locked", "--shard", "2/2", "--nextest-profile", "ci"]), 0
            )
        run.assert_called_once_with(
            locked=True,
            profiles=matrix.select_shard_profiles(matrix.PROFILE_CASES, (2, 2)),
            nextest_profile="ci",
        )
        command = matrix.cargo_nextest_args(
            matrix.PROFILE_CASES[0], locked=True, nextest_profile="ci"
        )
        self.assertEqual(command[:6], ["cargo", "nextest", "run", "--profile", "ci", "--locked"])


if __name__ == "__main__":
    unittest.main()
