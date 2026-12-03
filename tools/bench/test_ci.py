#!/usr/bin/env python3
"""Contracts for the structured performance workflow descriptor."""

from __future__ import annotations

import io
import json
import os
import subprocess
import sys
import tempfile
import tomllib
import time
import unittest
from contextlib import chdir, redirect_stderr
from hashlib import sha256
from pathlib import Path
from unittest import mock
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlsplit

from merman_bench import ci as performance_workflow
from merman_bench import layout_calibration as calibration
from merman_bench import weekly as weekly


ROOT = Path(__file__).resolve().parents[2]


class LayoutCalibrationProcessContractsTest(unittest.TestCase):
    def _assert_timeout_terminates_descendant(
        self, *, leader_exits: bool = False, close_pipes: bool = False
    ) -> None:
        if not sys.platform.startswith(("darwin", "linux", "win32")):
            self.skipTest("supported hosts only")
        startup_seconds = 10
        timeout_seconds = 1.0
        with tempfile.TemporaryDirectory() as directory:
            ready = Path(directory) / "ready"
            lock = Path(directory) / "descendant.lock"
            lock.write_bytes(b"\0")
            acquire = (
                "    import msvcrt\n"
                "    msvcrt.locking(file.fileno(), msvcrt.LK_LOCK, 1)\n"
                if sys.platform == "win32" else
                "    import fcntl\n"
                "    fcntl.flock(file.fileno(), fcntl.LOCK_EX)\n"
            )
            lock_file = f"with open({str(lock)!r}, 'r+b') as file:\n" + acquire
            close_output = (
                "sink = os.open(os.devnull, os.O_WRONLY)\n"
                "os.dup2(sink, 1); os.dup2(sink, 2); os.close(sink)\n"
                if close_pipes else ""
            )
            grandchild = (
                "import os, signal, time\n"
                "from pathlib import Path\n"
                "signal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
                + close_output
                + lock_file
                + f"    Path({str(ready)!r}).touch()\n"
                "    time.sleep(60)\n"
            )
            parent = (
                "import subprocess, sys, time; "
                f"subprocess.Popen([sys.executable, '-c', {grandchild!r}]); "
                + ("" if leader_exits else "time.sleep(60)")
            )
            communicate = subprocess.Popen.communicate
            def communicate_when_ready(process, input=None, timeout=None):
                if timeout != timeout_seconds:
                    return communicate(process, input=input, timeout=timeout)
                try:
                    # The Windows helper needs the real launch byte after job assignment.
                    if input is not None:
                        process.stdin.write(input)
                        process.stdin.flush()
                    deadline = time.monotonic() + startup_seconds
                    while not ready.is_file() and time.monotonic() < deadline:
                        time.sleep(0.01)
                    self.assertTrue(ready.is_file(), "grandchild did not acquire the lock")
                    if leader_exits:
                        self.assertEqual(process.wait(timeout=startup_seconds), 0)
                except (OSError, AssertionError, subprocess.TimeoutExpired) as error:
                    if sys.platform != "win32":
                        calibration.terminate_process_group(process)
                    raise AssertionError("timeout fixture did not reach readiness") from error
                return communicate(process, timeout=timeout)

            # Start the real communication deadline after the fixture is ready.
            with mock.patch.object(subprocess.Popen, "communicate", communicate_when_ready):
                result = calibration.run_managed_process(
                    [sys.executable, "-c", parent],
                    cwd=calibration.ROOT,
                    timeout_seconds=timeout_seconds,
                    termination_grace_seconds=0.1,
                )

            self.assertTrue(result["timed_out"], result)
            if leader_exits:
                self.assertEqual(result["returncode"], 0, result)
            # The operating system releases the descendant's lock when it exits.
            try:
                subprocess.run([sys.executable, "-c", lock_file], check=True, timeout=startup_seconds)
            except (subprocess.TimeoutExpired, subprocess.CalledProcessError) as error:
                raise AssertionError("grandchild survived the timeout") from error

    def test_timeout_terminates_the_managed_process_group(self) -> None:
        self._assert_timeout_terminates_descendant()

    def test_timeout_terminates_descendants_after_group_leader_exits(self) -> None:
        self._assert_timeout_terminates_descendant(leader_exits=True)

    def test_timeout_terminates_descendants_that_close_output_pipes(self) -> None:
        self._assert_timeout_terminates_descendant(close_pipes=True)

    def test_windows_venv_runner_reads_target_peak_working_set_after_release(self) -> None:
        if sys.platform != "win32":
            self.skipTest("Windows only")
        import venv

        allocation_bytes = 64 * 1024 * 1024
        target = (
            "import mmap\n"
            f"with mmap.mmap(-1, {allocation_bytes}) as memory:\n"
            "    for offset in range(0, len(memory), mmap.PAGESIZE):\n"
            "        memory[offset] = 1\n"
            "print('done')\n"
        )
        # Match production: a runner may use a venv, and the measured probe is a direct exe.
        command = [sys._base_executable, "-c", target]
        with tempfile.TemporaryDirectory() as directory:
            venv.EnvBuilder(with_pip=False).create(directory)
            runner = Path(directory) / "Scripts" / "python.exe"
            with mock.patch.object(sys, "executable", str(runner)):
                result = calibration.run_managed_process(
                    command, cwd=calibration.ROOT, timeout_seconds=10
                )
        self.assertEqual(result["returncode"], 0)
        self.assertFalse(result["timed_out"])
        self.assertEqual(result["stdout"].strip(), "done")
        self.assertGreaterEqual(result["maximum_resident_set_size_bytes"], allocation_bytes)

    def test_windows_preserves_target_exit_code_and_stderr(self) -> None:
        if sys.platform != "win32":
            self.skipTest("Windows only")
        result = calibration.run_managed_process(
            [sys.executable, "-c", "import sys; print('failed', file=sys.stderr); sys.exit(7)"],
            cwd=calibration.ROOT,
            timeout_seconds=10,
        )
        self.assertEqual(result["returncode"], 7)
        self.assertFalse(result["timed_out"])
        self.assertEqual(result["stderr"].strip(), "failed")

    def test_windows_peak_commit_query_reports_the_win32_error(self) -> None:
        if sys.platform != "win32":
            self.skipTest("Windows only")
        import ctypes

        job = calibration.WindowsJob()
        self.addCleanup(job.close)
        with (
            mock.patch.object(job, "query", return_value=False),
            mock.patch.object(ctypes, "get_last_error", return_value=5),
        ):
            with self.assertRaisesRegex(OSError, "QueryInformationJobObject") as failure:
                job.peak_commit_bytes()
        self.assertEqual(failure.exception.winerror, 5)

    def test_windows_job_close_releases_the_handle_once(self) -> None:
        job = calibration.WindowsJob.__new__(calibration.WindowsJob)
        job.handle = 42
        job.kernel = mock.Mock()

        job.close()
        job.close()

        job.kernel.CloseHandle.assert_called_once_with(42)
        self.assertIsNone(job.handle)

    def test_windows_peak_commit_failure_keeps_logs_and_primary_outcome(self) -> None:
        if sys.platform != "win32":
            self.skipTest("Windows only")
        target = (
            "import sys, time\n"
            "from pathlib import Path\n"
            "Path(sys.argv[2]).write_text('{}', encoding='utf-8')\n"
            "print('child stdout', flush=True)\n"
            "print('child stderr', file=sys.stderr, flush=True)\n"
        )
        cases = [
            ("success", "", 10, "failed to read peak_job_commit_bytes"),
            ("exit", "sys.exit(7)\n", 10, "failed with exit 7: child stderr"),
            ("timeout", "time.sleep(60)\n", 1, "exceeded the 1-second timeout"),
        ]
        with tempfile.TemporaryDirectory() as directory:
            out_dir = Path(directory)
            for name, ending, timeout, expected in cases:
                with self.subTest(name=name):
                    with (
                        mock.patch.object(
                            calibration.WindowsJob, "peak_commit_bytes",
                            side_effect=OSError("peak query failed"),
                        ),
                        self.assertRaisesRegex(RuntimeError, expected) as failure,
                    ):
                        calibration.run_one(
                            name=name, binary=Path(sys._base_executable),
                            common_arguments=["-c", target + ending], arguments=[],
                            out_dir=out_dir, timeout_seconds=timeout,
                        )
                    stdout = (out_dir / f"{name}.stdout.txt").read_text(encoding="utf-8")
                    stderr = (out_dir / f"{name}.time.txt").read_text(encoding="utf-8")
                    if name != "timeout":
                        self.assertEqual(stdout.strip(), "child stdout")
                        self.assertEqual(stderr.strip(), "child stderr")
                    if name == "success":
                        self.assertIsInstance(failure.exception.__cause__, OSError)

    def test_windows_helper_cleanup_preserves_the_assignment_error(self) -> None:
        job = mock.Mock()
        job.assign.side_effect = OSError("assignment failed")
        process = mock.Mock()
        process.poll.return_value = None
        process.communicate.side_effect = subprocess.TimeoutExpired("Windows helper", 0.1)
        with (
            mock.patch.object(calibration, "WindowsJob", return_value=job),
            mock.patch.object(subprocess, "Popen", return_value=process),
            self.assertRaisesRegex(OSError, "assignment failed") as failure,
        ):
            calibration.run_windows_managed_process(
                ["target"], cwd=calibration.ROOT, timeout_seconds=5,
                termination_grace_seconds=0.1,
            )
        job.close.assert_called_once_with()
        process.kill.assert_called_once_with()
        self.assertIn("cleanup failed", failure.exception.__notes__[0])

    def test_windows_launch_gate_prevents_execution_when_job_assignment_fails(self) -> None:
        if sys.platform != "win32":
            self.skipTest("Windows only")
        with tempfile.TemporaryDirectory() as directory:
            marker = Path(directory) / "must-not-run"
            command = [
                sys.executable,
                "-c",
                f"from pathlib import Path; Path({str(marker)!r}).write_text('ran')",
            ]
            with mock.patch.object(calibration.WindowsJob, "assign", side_effect=OSError("assignment failed")):
                with self.assertRaisesRegex(OSError, "assignment failed"):
                    calibration.run_managed_process(
                        command, cwd=calibration.ROOT, timeout_seconds=10
                    )
            self.assertFalse(marker.exists())

    def test_successful_windows_leader_cannot_leave_background_descendants(self) -> None:
        if sys.platform != "win32":
            self.skipTest("Windows only")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            started = root / "grandchild-started"
            orphan = root / "grandchild-survived"
            child_commit = 64 * 1024 * 1024
            grandchild = (
                "import time; from pathlib import Path; "
                f"memory = bytearray({child_commit}); memory[-1] = 1; "
                f"Path({str(started)!r}).write_text('started'); "
                "time.sleep(1.0); "
                f"Path({str(orphan)!r}).write_text('orphan'); "
                "time.sleep(60)"
            )
            parent = (
                "import subprocess, sys, time; from pathlib import Path; "
                f"subprocess.Popen([sys.executable, '-c', {grandchild!r}], "
                "stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); "
                f"marker = Path({str(started)!r}); "
                "\nwhile not marker.exists(): time.sleep(0.01)"
            )
            result = calibration.run_managed_process(
                [sys.executable, "-c", parent],
                cwd=calibration.ROOT,
                timeout_seconds=10,
            )
            self.assertEqual(result["returncode"], 0)
            self.assertFalse(result["timed_out"])
            self.assertTrue(started.is_file(), "grandchild never started")
            self.assertGreaterEqual(result["peak_job_commit_bytes"], child_commit)
            time.sleep(1.2)
            self.assertFalse(orphan.exists(), "grandchild survived successful completion")


class PerformanceWorkflowContractsTest(unittest.TestCase):


    def setUp(self) -> None:
        self.registry = performance_workflow.load_registry()

    def test_checked_in_registry_is_unique_and_references_existing_corpora(
        self,
    ) -> None:
        lanes = self.registry.lanes
        lane_ids = [str(lane["id"]) for lane in lanes]
        labels = [
            str(lane["pull_request_label"])
            for lane in lanes
            if lane["pull_request_label"] is not None
        ]

        self.assertTrue(lanes)
        self.assertEqual(len(lane_ids), len(set(lane_ids)))
        self.assertEqual(len(labels), len(set(labels)))
        for lane in lanes:
            with self.subTest(lane=lane["id"]):
                self.assertTrue((ROOT / str(lane["corpus"])).is_file())

    def test_event_selection_is_owned_by_the_registry(self) -> None:
        select = performance_workflow.select_lane_ids

        self.assertEqual(
            select(
                self.registry,
                event_name="pull_request",
                labels=frozenset({"perf-frontmatter", "unrelated", "perf"}),
            ),
            ("regression", "frontmatter"),
        )
        self.assertEqual(
            select(self.registry, event_name="pull_request"),
            (),
        )
        self.assertEqual(
            select(self.registry, event_name="schedule"),
            ("regression", "frontmatter"),
        )
        for run, expected in {
            "contracts": (),
            "reference": (),
            "regression": ("regression",),
            "ascii": ("ascii",),
            "frontmatter": ("frontmatter",),
            "full": ("regression", "ascii", "frontmatter"),
        }.items():
            with self.subTest(run=run):
                self.assertEqual(
                    select(
                        self.registry,
                        event_name="workflow_dispatch",
                        dispatch_run=run,
                    ),
                    expected,
                )

        with self.assertRaisesRegex(
            performance_workflow.WorkflowContractError,
            "unsupported performance lane",
        ):
            select(
                self.registry,
                event_name="workflow_dispatch",
                dispatch_run="unknown",
            )
        with self.assertRaisesRegex(
            performance_workflow.WorkflowContractError,
            "unsupported performance event",
        ):
            select(self.registry, event_name="push")

    def test_select_cli_projects_the_registry_descriptor_to_the_matrix(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            output = Path(temp_dir) / "github-output"
            result = performance_workflow.main(
                [
                    "select",
                    "--event",
                    "pull_request",
                    "--labels-json",
                    '["perf-ascii"]',
                    "--github-output",
                    str(output),
                ]
            )
            entries = dict(
                line.split("=", 1)
                for line in output.read_text(encoding="utf-8").splitlines()
            )

        self.assertEqual(result, 0)
        self.assertEqual(entries["selected"], "false")
        matrix = json.loads(entries["matrix"])
        self.assertEqual(matrix, {"include": []})

    def test_result_enforcement_preserves_producer_exit_semantics(self) -> None:
        for comparison_exit in range(4):
            error = io.StringIO()
            with self.subTest(comparison_exit=comparison_exit):
                self.assertEqual(
                    performance_workflow.enforce_measurement_result(
                        comparison_exit=comparison_exit,
                        render_exit=0,
                        error=error,
                    ),
                    comparison_exit,
                )
        render_error = io.StringIO()
        self.assertEqual(
            performance_workflow.enforce_measurement_result(
                comparison_exit=0,
                render_exit=1,
                error=render_error,
            ),
            2,
        )
        self.assertIn("report consumer rejected", render_error.getvalue())
        unexpected = io.StringIO()
        self.assertEqual(
            performance_workflow.enforce_measurement_result(
                comparison_exit=9,
                render_exit=0,
                error=unexpected,
            ),
            2,
        )
        self.assertIn(
            "Unexpected performance comparison exit code",
            unexpected.getvalue(),
        )

        cli_error = io.StringIO()
        with redirect_stderr(cli_error):
            self.assertEqual(
                performance_workflow.main(
                    ["enforce", "--comparison-exit", "3", "--render-exit", "0"]
                ),
                3,
            )
        self.assertIn("statistically inconclusive", cli_error.getvalue())


class WeeklyWorkloadBaselineTest(unittest.TestCase):


    def setUp(self):
        self.env = dict(GITHUB_REPOSITORY="owner/project", GITHUB_REF_NAME="main", GITHUB_SHA="f" * 40,
                        GITHUB_RUN_NUMBER="150", GITHUB_RUN_ID="1150", GITHUB_RUN_ATTEMPT="1",
                        WORKLOAD_SOURCES="a" * 64, WORKLOAD_RECIPE="collect paired workloads",
                        WORKLOAD_RUNNER="ubuntu-24.04", RUNNER_ARCH="X64", WORKLOAD_TOOLCHAIN="rust@1.100.0")
        self.plan = {"schema_version": 1, "suite": "full", "scenarios": [
            {"id": weekly.SENTINEL, "requests": [{"diagram_id": "one"}, {"diagram_id": "two"}]},
            {"id": "retained-configs", "requests": [{"diagram_id": "retained"}]},
            {"id": "scc-100", "requests": [{"diagram_id": "limited"}]},
            {"id": "scc-75-declarations-2", "requests": [{"diagram_id": "newly-limited"}]},
            {"id": "incomplete-flow", "requests": [{"diagram_id": "broken", "expected_outcome": "reject"}]},
            {"id": "editor-recovery", "requests": [{"diagram_id": "before"},
             {"diagram_id": "edit", "expected_outcome": "reject"}, {"diagram_id": "after"}]},
        ], "topologies": [{"id": "scc-100"}]}
        self.recipe = weekly.protocol(self.plan, self.env)
        self.runs = []
        self.artifacts = {}
        self.archive_metadata = {}
        self.attempts = {}
        self.requests = []
        self.detached = set()

    def occurrence(self, number, sha, *, attempt=1, **changes):
        run = dict(id=1000 + number, run_number=number, run_attempt=attempt, workflow_id=42,
                   path=weekly.WORKFLOW, head_sha=sha, head_branch="main", event="schedule",
                   status="completed", conclusion="success", repository={"full_name": "owner/project"},
                   head_repository={"full_name": "owner/project"})
        run.update(changes)
        self.runs.append(run)
        self.artifacts[run["id"]] = []
        self.attempts[run["id"], attempt] = dict(run)
        return run

    def artifact(self, run, *, attempt=None, protocol=None, **changes):
        attempt = attempt or run["run_attempt"]
        artifact = dict(id=run["id"] * 100 + attempt, expired=False, size_in_bytes=1234,
                        digest="sha256:" + "e" * 64,
                        name=f"perf-public-workloads-weekly-{attempt}-{protocol or self.recipe['protocol']}")
        artifact.update(changes)
        self.artifacts[run["id"]].append(artifact)
        self.archive_metadata[artifact["id"]] = dict(artifact, workflow_run={
            k: run[k] for k in ("id", "head_sha", "head_branch")})
        self.attempts[run["id"], attempt] = dict(run, run_attempt=attempt)
        return artifact

    def get(self, url):
        self.requests.append(url)
        parsed = urlsplit(url)
        path = parsed.path.split("/")
        if path[-1] == "runs":
            query = parse_qs(parsed.query)
            self.assertEqual((query["branch"], query["event"], query["status"]),
                             (["main"], ["schedule"], ["completed"]))
            offset = (int(query["page"][0]) - 1) * 100
            return {"workflow_runs": self.runs[offset:offset + 100]}
        if path[2] == "artifacts":
            if int(path[3]) not in self.archive_metadata:
                raise HTTPError(url, 410, "expired", {}, None)
            return self.archive_metadata[int(path[3])]
        run_id = int(path[3])
        if path[-1] == "artifacts":
            return {"artifacts": self.artifacts[run_id]}
        self.assertEqual(path[4], "attempts")
        return self.attempts[run_id, int(path[5])]

    def select(self):
        return weekly.select(self.env, self.recipe, self.get, lambda base, head: base not in self.detached)

    def test_first_run_and_all_expired_reseed_at_the_current_head(self):
        first = self.select()
        self.assertEqual((first["kind"], first["base_sha"], first["previous"]), ("bootstrap", self.env["GITHUB_SHA"], None))
        self.artifact(self.occurrence(5, "5" * 40), expired=True)
        expired = self.select()
        self.assertEqual(expired["base_sha"], first["base_sha"])
        self.assertEqual(expired["skipped"], {"artifact-unavailable": 1})
        archive = self.artifact(self.occurrence(6, "6" * 40))
        del self.archive_metadata[archive["id"]]  # Disappeared after the run's listing was read.
        self.assertEqual(self.select()["skipped"], {"artifact-unavailable": 2})

    def test_history_pages_and_service_failures_do_not_masquerade_as_a_first_run(self):
        for number in range(110, 10, -1):
            self.occurrence(number, "d" * 40)
        self.artifact(self.occurrence(1, "1" * 40))
        self.assertEqual(self.select()["base_sha"], "1" * 40)
        self.assertTrue(any("page=2" in url for url in self.requests))

        def outage(path):
            raise HTTPError(path, 503, "service unavailable", {}, None)
        with self.assertRaises(HTTPError):
            weekly.select(self.env, self.recipe, outage)

    def test_git_ancestry_uses_the_measured_endpoint_across_multiple_commits(self):
        fixture = subprocess.run(["git", "-C", str(ROOT), "rev-list", "--first-parent", "--max-count=5", "HEAD"],
                                 text=True, capture_output=True, check=True).stdout.splitlines()
        if len(fixture) < 5:
            self.skipTest("requires five local commits for a multi-commit interval")
        head, parent, older = fixture[1], fixture[2], fixture[-1]
        self.env["GITHUB_SHA"] = head
        self.artifact(self.occurrence(1, older))
        self.artifact(self.occurrence(2, fixture[0]))  # Present locally but not an ancestor of the selected head.
        with chdir(ROOT):
            interval = weekly.select(self.env, self.recipe, self.get)
        self.assertEqual((interval["base_sha"], interval["head_sha"]), (older, head))
        self.assertNotEqual(interval["base_sha"], parent)
        self.assertEqual(interval["skipped"], {"non-ancestor": 1})

    def write_pairs(self, root, interval):
        from merman_bench.workloads import compare

        def write(name, value):
            (root / name).write_text(json.dumps(value), encoding="utf-8")
        write("plan.json", self.plan)
        plan_sha = sha256((root / "plan.json").read_bytes()).hexdigest()
        for metric in ("memory", "work", "retained"):
            sides = []
            for side in ("base", "head"):
                work = metric == "work"
                operation = {"work": "layout-work", "memory": "svg-data", "retained": "prepare-retained"}[metric]
                options = dict(metric="work" if work else "memory", operation=operation, samples=1 if work else 3)
                rows = {}
                for case in self.plan["topologies" if work else "scenarios"]:
                    if work:
                        rejected = dict(status="layout_work_rejected", id="max_layout_work_units",
                                        phase="layout_model", actual=15, maximum=10)
                        accepted = dict(status="accepted", bytes=80, sha256="a" * 64)
                        rows[case["id"]] = dict(default_budget=10, high_budget=100, default=rejected, high=accepted,
                                                svg=dict(default=rejected, high=accepted), boundary=dict(minimum_passing_budget=15))
                    elif metric == "memory" or case["id"] == "retained-configs":
                        expectations = [r.get("expected_outcome", "draw") for r in case["requests"]]
                        success = dict(bytes=32, observed_size=32, sha256="d" * 64)
                        rejection = dict(status="expected-rejection", message="unexpected end of input")
                        outputs = [rejection if outcome == "reject" else success for outcome in expectations]
                        samples = [dict(allocated_bytes=128 if side == "base" else 256,
                                        live_delta_bytes=64, after_release_delta_bytes=0)] * 3
                        row = dict(completed=len(outputs), outputs=outputs, expected_outcomes=expectations, samples=samples)
                        if "reject" in expectations:
                            row.update(status="expected-rejection", samples=[], completed=expectations.count("draw"),
                                       expected_rejections=expectations.count("reject"))
                        if case["id"] == "scc-100" or (case["id"] == "scc-75-declarations-2" and side == "head"):
                            row.update(status="failed", samples=[], completed=0,
                                       outputs=[dict(status="render-error", message="layout work exceeded")])
                        rows[case["id"]] = row
                report = dict(schema_version=1, surface="rust", plan_sha256=plan_sha, options=options,
                              revision=interval[side + "_sha"], host=["Linux", "x86_64", "runner"],
                              harness_sha256="a" * 64, runner_sha256="b" * 64, rows=rows)
                write(f"{side}-{metric}.json", report)
                sides.append(report)
            write(f"compare-{metric}.json", compare(*sides))
        return plan_sha

    def test_published_receipt_requires_the_complete_paired_measurement(self):
        self.artifact(self.occurrence(4, "4" * 40))
        interval = self.select()
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            output = root / "github-output"
            env = dict(self.env, WEEKLY_INTERVAL=json.dumps(interval), WORKLOAD_RESULT="success",
                       GITHUB_OUTPUT=str(output), GITHUB_STEP_SUMMARY=str(root / "summary"))
            with patch.dict(os.environ, env), redirect_stderr(io.StringIO()):
                for problem in (None, "missing-side", "skipped-step", "wrong-revision", "partial-samples",
                                "partial-coverage", "harness-changed", "uncomparable-sentinel", "missing-outcome",
                                "unrecognized-error", "measurement-mismatch", "missing-work-outcome", "missing-retention",
                                "reordered-rejection"):
                    with self.subTest(problem=problem):
                        plan_sha = self.write_pairs(root, interval)
                        os.environ["WORKLOAD_RESULT"] = "skipped" if problem == "skipped-step" else "success"
                        output.write_text("", encoding="utf-8")
                        if problem == "missing-side":
                            (root / "base-work.json").unlink()
                        if problem in ("wrong-revision", "partial-samples", "partial-coverage"):
                            path = root / "base-memory.json"
                            report = json.loads(path.read_bytes())
                            if problem == "wrong-revision":
                                report["revision"] = interval["head_sha"]
                            elif problem == "partial-samples":
                                report["rows"][weekly.SENTINEL]["samples"].pop()
                            else:
                                report["rows"].pop("retained-configs")
                            path.write_text(json.dumps(report), encoding="utf-8")
                        if problem in ("harness-changed", "uncomparable-sentinel"):
                            path = root / "compare-memory.json"
                            report = json.loads(path.read_bytes())
                            if problem == "harness-changed":
                                report.update(classification="harness-changed", rows={})
                            else:
                                report["rows"][weekly.SENTINEL] = {"status": "output-changed"}
                            path.write_text(json.dumps(report), encoding="utf-8")
                        if problem in ("missing-outcome", "unrecognized-error", "measurement-mismatch"):
                            path = root / "head-memory.json"
                            report = json.loads(path.read_bytes())
                            row = report["rows"]["scc-100"]
                            if problem == "missing-outcome":
                                row["outputs"].clear()
                            elif problem == "unrecognized-error":
                                row["outputs"][0]["status"] = "unobserved"
                            else:
                                row["status"] = "measurement-mismatch"
                            path.write_text(json.dumps(report), encoding="utf-8")
                        if problem == "missing-work-outcome":
                            path = root / "head-work.json"
                            report = json.loads(path.read_bytes())
                            del report["rows"]["scc-100"]["svg"]["default"]["status"]
                            path.write_text(json.dumps(report), encoding="utf-8")
                        if problem == "reordered-rejection":
                            path = root / "head-memory.json"
                            report = json.loads(path.read_bytes())
                            outputs = report["rows"]["editor-recovery"]["outputs"]
                            outputs[0], outputs[1] = outputs[1], outputs[0]
                            path.write_text(json.dumps(report), encoding="utf-8")
                        if problem == "missing-retention":
                            from merman_bench.workloads import compare
                            head = json.loads((root / "head-retained.json").read_bytes())
                            head["rows"]["retained-configs"]["outputs"][0]["sha256"] = "e" * 64
                            (root / "head-retained.json").write_text(json.dumps(head))
                            base = json.loads((root / "base-retained.json").read_bytes())
                            (root / "compare-retained.json").write_text(json.dumps(compare(base, head)))
                        self.assertEqual(weekly.main(["record", temp]), int(problem is not None))
                        receipt = json.loads((root / "weekly-interval.json").read_bytes())
                        if problem:
                            self.assertEqual((receipt["outcome"], output.read_text()), ("incomplete", ""))
                        else:
                            self.assertEqual((receipt["plan_sha256"], receipt["outcome"]), (plan_sha, "complete"))
                            self.assertEqual(receipt["base_sha"], "4" * 40)
                            memory = receipt["coverage"]["memory"]
                            self.assertEqual(memory["comparisons"]["failed"], 1)
                            self.assertEqual(memory["comparisons"]["outcome-changed"], 1)
                            self.assertNotIn("scc-75-declarations-2", memory["base"]["exceptions"])
                            self.assertIn("scc-75-declarations-2", (root / "summary").read_text())
                            self.assertEqual(memory["head"]["exceptions"]["scc-100"], {"render-error": 1})
                            self.assertEqual(memory["head"]["exceptions"]["incomplete-flow"], {"expected-rejection": 1})
                            self.assertEqual(memory["head"]["exceptions"]["editor-recovery"], {"ok": 2, "expected-rejection": 1})
                            self.assertEqual(receipt["coverage"]["work"]["head"]["exceptions"]["scc-100"]["svg_default"],
                                             "layout_work_rejected")
                            self.assertEqual(receipt["sentinel_sha256"], sha256((root / "weekly-sentinel.json").read_bytes()).hexdigest())
                            self.assertIn("artifact=perf-public-workloads-weekly-1-" + self.recipe["protocol"], output.read_text())
