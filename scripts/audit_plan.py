#!/usr/bin/env python3
"""Discover and audit tracked Cargo and npm lockfiles."""

from __future__ import annotations

import argparse
from collections.abc import Iterable, Mapping, Sequence
import json
import os
from pathlib import Path, PurePosixPath
import subprocess
import sys


REPO_ROOT = Path(__file__).resolve().parents[1]

# Keep exclusions exact, rare, and documented. An empty set means every tracked lock is audited.
LOCKFILE_EXCLUSIONS: dict[str, str] = {}


class AuditPlanError(RuntimeError):
    """The tracked lockfile set cannot produce a complete audit plan."""


def build_audit_plan(
    tracked_paths: Iterable[str],
    *,
    exclusions: Mapping[str, str] = LOCKFILE_EXCLUSIONS,
) -> dict[str, dict[str, list[dict[str, str]]]]:
    """Build the audit rows from tracked repository paths."""
    tracked = {_literal_repo_path(path) for path in tracked_paths}
    validated_exclusions = {
        _literal_repo_path(path): reason.strip()
        for path, reason in exclusions.items()
    }
    for path, reason in validated_exclusions.items():
        if not reason:
            raise AuditPlanError(f"lockfile exclusion {path!r} requires a non-empty reason")
        if PurePosixPath(path).name not in {"Cargo.lock", "package-lock.json"}:
            raise AuditPlanError(f"lockfile exclusion {path!r} is not an audit lockfile")
        if path not in tracked:
            raise AuditPlanError(f"lockfile exclusion {path!r} is stale or untracked")

    cargo_rows: list[dict[str, str]] = []
    npm_rows: list[dict[str, str]] = []
    for lockfile in sorted(tracked):
        name = PurePosixPath(lockfile).name
        if name not in {"Cargo.lock", "package-lock.json"}:
            continue
        if lockfile in validated_exclusions:
            continue

        owner = PurePosixPath(lockfile).parent
        if name == "Cargo.lock":
            manifest = _owner_path(owner, "Cargo.toml")
            if manifest not in tracked:
                raise AuditPlanError(
                    f"tracked Cargo lock {lockfile!r} has no tracked owner manifest {manifest!r}"
                )
            cargo_rows.append({"lockfile": lockfile})
            continue

        manifest = _owner_path(owner, "package.json")
        if manifest not in tracked:
            raise AuditPlanError(
                f"tracked npm lock {lockfile!r} has no tracked owner manifest {manifest!r}"
            )
        npm_rows.append(
            {
                "directory": "." if owner == PurePosixPath(".") else owner.as_posix(),
                "lockfile": lockfile,
            }
        )

    return {
        "cargo": {"include": cargo_rows},
        "npm": {"include": npm_rows},
    }


def discover_audit_plan(repo_root: Path = REPO_ROOT) -> dict[str, dict[str, list[dict[str, str]]]]:
    """Read the version-controlled file set from Git and build both plans."""
    root = repo_root.resolve()
    try:
        completed = subprocess.run(
            ["git", "-C", str(root), "ls-files", "-z"],
            check=False,
            capture_output=True,
        )
    except OSError as error:
        raise AuditPlanError(f"could not run git ls-files: {error}") from error
    if completed.returncode != 0:
        detail = completed.stderr.decode("utf-8", errors="replace").strip()
        suffix = f": {detail}" if detail else ""
        raise AuditPlanError(f"git ls-files failed with status {completed.returncode}{suffix}")
    paths = [
        raw.decode("utf-8", errors="surrogateescape")
        for raw in completed.stdout.split(b"\0")
        if raw
    ]
    return build_audit_plan(paths)


def _run_audits(kind: str, rows: list[dict[str, str]], repo_root: Path) -> int:
    if not rows:
        raise AuditPlanError(f"no tracked {kind} lockfiles to audit")

    npm = "npm.cmd" if os.name == "nt" else "npm"
    manifest_check = [npm, "ci", "--ignore-scripts", "--no-audit", "--dry-run", "--prefix", "."]
    audit = [
        npm, "audit", "--package-lock-only", "--registry=https://registry.npmjs.org", "--prefix", "."
    ]
    failed = False
    for row in rows:
        lockfile = row["lockfile"]
        print(f"Auditing {kind} lock {lockfile!a}", flush=True)
        if kind == "cargo":
            if not _check(["cargo", "audit", "--file", f"./{lockfile}"], repo_root):
                failed = True
            continue

        # Pass the owner as cwd so Windows npm.cmd receives only fixed arguments.
        directory = repo_root / row["directory"]
        if not _check(manifest_check, directory):
            failed = True
            continue
        if not _check([*audit, "--omit=dev", "--audit-level=low"], directory):
            failed = True
        if not _check([*audit, "--audit-level=high"], directory):
            failed = True
    return int(failed)


def _check(command: list[str], cwd: Path) -> bool:
    try:
        status = subprocess.run(command, cwd=cwd, check=False).returncode
    except OSError as error:
        print(f"could not run {command!a}: {error!a}", file=sys.stderr)
        return False
    if status:
        print(f"{command!a} exited with status {status}", file=sys.stderr)
    return status == 0


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--repo-root",
        type=Path,
        default=REPO_ROOT,
        help="repository root used for tracked-file discovery",
    )
    parser.add_argument(
        "--run",
        choices=("cargo", "npm"),
        help="run all audits for the selected ecosystem",
    )
    args = parser.parse_args(argv)
    try:
        repo_root = args.repo_root.resolve()
        plan = discover_audit_plan(repo_root)
        if args.run is not None:
            return _run_audits(args.run, plan[args.run]["include"], repo_root)
        print(json.dumps(plan, indent=2, sort_keys=True))
    except (AuditPlanError, OSError) as error:
        print(f"audit plan failed: {error}", file=sys.stderr)
        return 1
    return 0


def _literal_repo_path(raw_path: str) -> str:
    if not isinstance(raw_path, str) or not raw_path:
        raise AuditPlanError("tracked repository paths must be non-empty strings")
    path = Path(raw_path)
    if (
        not path.parts
        or path.anchor
        or ".." in path.parts
        or path.as_posix() != raw_path
        or "\0" in raw_path
    ):
        raise AuditPlanError(f"tracked repository path must be normalized and relative: {raw_path!r}")
    return raw_path


def _owner_path(owner: PurePosixPath, manifest: str) -> str:
    return manifest if owner == PurePosixPath(".") else (owner / manifest).as_posix()


if __name__ == "__main__":
    raise SystemExit(main())
