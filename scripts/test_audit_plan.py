#!/usr/bin/env python3
"""Tests for tracked Cargo and npm audit discovery and execution."""

from __future__ import annotations

from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import json
import os
from pathlib import Path, PurePosixPath, PureWindowsPath
import subprocess
import sys
import unittest
from unittest.mock import call, patch


sys.path.insert(0, str(Path(__file__).resolve().parent))

import audit_plan


REPO_ROOT = Path(__file__).resolve().parents[1]
GIT_LIST = call(
    ["git", "-C", str(REPO_ROOT), "ls-files", "-z"],
    check=False,
    capture_output=True,
)


def git_result(*paths: str) -> subprocess.CompletedProcess:
    return subprocess.CompletedProcess(
        [], 0, stdout=b"".join(path.encode("utf-8") + b"\0" for path in paths)
    )


class AuditPlanTests(unittest.TestCase):
    def test_nested_tracked_locks_are_discovered_without_registration(self) -> None:
        plan = audit_plan.build_audit_plan(
            {
                "Cargo.lock",
                "Cargo.toml",
                "crates/nested/Cargo.lock",
                "crates/nested/Cargo.toml",
                "platforms/node/package-lock.json",
                "platforms/node/package.json",
                "tools/new-owner/deep/package-lock.json",
                "tools/new-owner/deep/package.json",
            }
        )

        self.assertEqual(
            plan["cargo"],
            {
                "include": [
                    {"lockfile": "Cargo.lock"},
                    {"lockfile": "crates/nested/Cargo.lock"},
                ]
            },
        )
        self.assertEqual(
            plan["npm"],
            {
                "include": [
                    {
                        "directory": "platforms/node",
                        "lockfile": "platforms/node/package-lock.json",
                    },
                    {
                        "directory": "tools/new-owner/deep",
                        "lockfile": "tools/new-owner/deep/package-lock.json",
                    },
                ]
            },
        )

    def test_exact_fixture_exclusion_requires_a_documented_reason(self) -> None:
        tracked = {
            "Cargo.lock",
            "Cargo.toml",
            "fixtures/npm/package-lock.json",
        }

        plan = audit_plan.build_audit_plan(
            tracked,
            exclusions={
                "fixtures/npm/package-lock.json": "synthetic parser fixture without a package owner",
            },
        )

        self.assertEqual(plan["npm"], {"include": []})
        with self.assertRaisesRegex(audit_plan.AuditPlanError, "non-empty reason"):
            audit_plan.build_audit_plan(
                tracked,
                exclusions={"fixtures/npm/package-lock.json": ""},
            )

    def test_non_lock_fixtures_are_ignored_without_an_exclusion(self) -> None:
        plan = audit_plan.build_audit_plan(
            {
                "Cargo.lock",
                "Cargo.toml",
                "fixtures/package-lock.json.expected",
                "fixtures/Cargo.lock.invalid",
            }
        )

        self.assertEqual(plan["cargo"], {"include": [{"lockfile": "Cargo.lock"}]})
        self.assertEqual(plan["npm"], {"include": []})

    def test_included_locks_require_their_owner_manifest(self) -> None:
        with self.assertRaisesRegex(
            audit_plan.AuditPlanError,
            "nested/package-lock.json.*nested/package.json",
        ):
            audit_plan.build_audit_plan({"nested/package-lock.json"})

        with self.assertRaisesRegex(
            audit_plan.AuditPlanError,
            "nested/Cargo.lock.*nested/Cargo.toml",
        ):
            audit_plan.build_audit_plan({"nested/Cargo.lock"})

    def test_default_entrypoint_discovers_only_tracked_paths_and_prints_json(self) -> None:
        directory = "nested literal $; [工具]"
        stdout = StringIO()
        with patch.object(
            audit_plan.subprocess,
            "run",
            return_value=git_result(
                "Cargo.toml",
                "Cargo.lock",
                f"{directory}/package.json",
                f"{directory}/package-lock.json",
            ),
        ) as run, redirect_stdout(stdout):
            self.assertEqual(audit_plan.main(["--repo-root", str(REPO_ROOT)]), 0)

        self.assertEqual(run.call_args_list, [GIT_LIST])
        self.assertEqual(
            json.loads(stdout.getvalue()),
            {
                "cargo": {"include": [{"lockfile": "Cargo.lock"}]},
                "npm": {
                    "include": [
                        {
                            "directory": directory,
                            "lockfile": f"{directory}/package-lock.json",
                        }
                    ]
                },
            },
        )

    def test_noncanonical_paths_are_rejected(self) -> None:
        paths = (
            ".", "./Cargo.lock", "/Cargo.lock", "../Cargo.lock",
            "a//Cargo.lock", "a/./Cargo.lock", "a\0/Cargo.lock",
        )
        for path in paths:
            with self.subTest(path=path):
                with self.assertRaisesRegex(audit_plan.AuditPlanError, "normalized and relative"):
                    audit_plan.build_audit_plan([path])

    def test_posix_backslash_is_part_of_the_literal_owner(self) -> None:
        with patch.object(audit_plan, "Path", PurePosixPath):
            plan = audit_plan.build_audit_plan(
                [r"a\b/package.json", r"a\b/package-lock.json", r"fixture\package-lock.json"]
            )
        self.assertEqual(
            plan["npm"]["include"],
            [{"directory": r"a\b", "lockfile": r"a\b/package-lock.json"}],
        )

    def test_windows_anchors_and_backslash_aliases_are_rejected(self) -> None:
        with patch.object(audit_plan, "Path", PureWindowsPath):
            for path in ("C:/Cargo.lock", "C:Cargo.lock", r"a\b/Cargo.lock"):
                with self.subTest(path=path):
                    with self.assertRaisesRegex(audit_plan.AuditPlanError, "normalized and relative"):
                        audit_plan.build_audit_plan([path])


class AuditExecutionTests(unittest.TestCase):
    def test_npm_runs_all_checks_for_every_literal_owner_and_aggregates_failures(self) -> None:
        directory = "- nested $; & [literal]"
        git = git_result(
            "package.json",
            "package-lock.json",
            f"{directory}/package.json",
            f"{directory}/package-lock.json",
        )
        commands = [GIT_LIST, *self.npm_checks(REPO_ROOT / directory), *self.npm_checks(REPO_ROOT)]
        for tool_statuses in ((0, 0, 0, 0, 0, 0), (0, 7, 0, 0, 0, 0), (0, 0, 8, 0, 0, 0)):
            with self.subTest(tool_statuses=tool_statuses):
                status, calls, stderr = self.run_with_tools("npm", git, *tool_statuses)
                self.assertEqual(calls, commands)
                self.assertEqual(status, int(any(tool_statuses)))
                if any(tool_statuses):
                    self.assertIn("status", stderr)
                else:
                    self.assertEqual(stderr, "")

    def test_manifest_failure_blocks_only_that_owners_npm_audits(self) -> None:
        git = git_result("package.json", "package-lock.json", "z/package.json", "z/package-lock.json")

        status, calls, stderr = self.run_with_tools("npm", git, 9, 0, 0, 0)

        self.assertEqual(status, 1)
        self.assertEqual(
            calls, [GIT_LIST, self.npm_checks(REPO_ROOT)[0], *self.npm_checks(REPO_ROOT / "z")]
        )
        self.assertIn("status 9", stderr)

    def test_cargo_uses_each_literal_lock_and_preserves_later_coverage_after_failure(self) -> None:
        directory = "- fuzz $; & [literal]"
        git = git_result("Cargo.toml", "Cargo.lock", f"{directory}/Cargo.toml", f"{directory}/Cargo.lock")
        commands = [
            GIT_LIST,
            call(["cargo", "audit", "--file", f"./{directory}/Cargo.lock"], cwd=REPO_ROOT, check=False),
            call(["cargo", "audit", "--file", "./Cargo.lock"], cwd=REPO_ROOT, check=False),
        ]
        for first in (0, 7, OSError("could not start auditor")):
            with self.subTest(first=first):
                status, calls, stderr = self.run_with_tools("cargo", git, first, 0)
                self.assertEqual(calls, commands)
                self.assertEqual(status, int(bool(first)))
                self.assertEqual(bool(stderr), bool(first))

    def test_empty_or_invalid_plan_fails_before_invoking_any_auditor(self) -> None:
        cases = (
            ("npm", git_result("Cargo.toml", "Cargo.lock"), "no tracked npm lockfiles"),
            ("cargo", git_result("package.json", "package-lock.json"), "no tracked cargo lockfiles"),
            ("npm", git_result("bad/package-lock.json"), "no tracked owner manifest"),
            ("cargo", git_result("../Cargo.lock"), "normalized and relative"),
            ("cargo", subprocess.CompletedProcess([], 128, stderr=b"git failed"), "git ls-files failed"),
        )
        for kind, git, error in cases:
            with self.subTest(kind=kind, error=error):
                status, calls, stderr = self.run_with_tools(kind, git)
                self.assertEqual(status, 1)
                self.assertEqual(calls, [GIT_LIST])
                self.assertIn(error, stderr)

    @staticmethod
    def npm_checks(cwd: Path) -> list:
        npm = "npm.cmd" if os.name == "nt" else "npm"
        audit = [
            npm, "audit", "--package-lock-only", "--registry=https://registry.npmjs.org", "--prefix", "."
        ]
        return [
            call(
                [npm, "ci", "--ignore-scripts", "--no-audit", "--dry-run", "--prefix", "."],
                cwd=cwd,
                check=False,
            ),
            call([*audit, "--omit=dev", "--audit-level=low"], cwd=cwd, check=False),
            call([*audit, "--audit-level=high"], cwd=cwd, check=False),
        ]

    @staticmethod
    def run_with_tools(
        kind: str, git: subprocess.CompletedProcess, *outcomes: int | OSError
    ) -> tuple[int, list, str]:
        tool_responses = [
            subprocess.CompletedProcess([], outcome) if isinstance(outcome, int) else outcome
            for outcome in outcomes
        ]
        stderr = StringIO()
        with patch.object(audit_plan.subprocess, "run", side_effect=[git, *tool_responses]) as run:
            with redirect_stdout(StringIO()), redirect_stderr(stderr):
                status = audit_plan.main(["--repo-root", str(REPO_ROOT), "--run", kind])
        return status, run.call_args_list, stderr.getvalue()


if __name__ == "__main__":
    unittest.main()
