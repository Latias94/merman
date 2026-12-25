#!/usr/bin/env python3
"""Run the exact process-level feature matrix for merman-cli."""

from __future__ import annotations

import argparse
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass
from enum import Enum
import os
from pathlib import Path
import signal
import subprocess
import sys
from typing import TypeAlias

if __package__:
    from .artifact_profile_recipe import load_artifact_profile
else:
    from artifact_profile_recipe import load_artifact_profile


REPO_ROOT = Path(__file__).resolve().parents[1]
PROFILE_CASE_ENV = "MERMAN_CLI_PROFILE_CASE"
CASE_TIMEOUT_SECONDS = 20 * 60
TERMINATION_GRACE_SECONDS = 5.0
RELEASE_TEST_TARGETS = (
    "cli_native_contract",
    "distribution_assets",
    "mmdc_contract",
    "cli_contract",
    "process_contract",
    "resource_limits",
    "output_integrity",
)

CommandRunner: TypeAlias = Callable[..., subprocess.CompletedProcess[object]]


@dataclass(frozen=True)
class ProfileCase:
    """One exact Cargo feature selection and its required runtime workflow."""

    case_id: str
    name: str
    features: tuple[str, ...]
    workflow: str
    use_default_features: bool = False

    def __post_init__(self) -> None:
        if self.use_default_features and self.features:
            raise ValueError(f"{self.name} cannot list explicit features with defaults")
        if not self.case_id or not self.name or not self.workflow:
            raise ValueError("profile cases require an id, name, and workflow")
        if any(not feature for feature in self.features):
            raise ValueError(f"{self.name} contains an empty Cargo feature")


PROFILE_CASES = (
    ProfileCase(
        "base",
        "Base",
        (),
        "Detect and parse stdin; unavailable commands are absent.",
    ),
    ProfileCase(
        "analysis",
        "Analysis",
        ("all-diagrams", "analysis"),
        "Lint stdin without fix generation or render dependencies.",
    ),
    ProfileCase(
        "svg",
        "SVG",
        ("all-diagrams", "layout-dagre", "parity-svg", "svg"),
        "Render a Dagre Flowchart to stdout and to an atomic file target.",
    ),
    ProfileCase(
        "ascii",
        "ASCII",
        ("all-diagrams", "ascii"),
        "Render ASCII and Unicode through the shared executor without SVG.",
    ),
    ProfileCase(
        "local-icons",
        "Local icons",
        ("all-diagrams", "icons", "layout-dagre", "parity-svg"),
        "Load a bounded local icon pack and render it.",
    ),
    ProfileCase(
        "markdown",
        "Markdown",
        ("all-diagrams", "layout-dagre", "markdown", "parity-svg"),
        "Run sequential native batch publication and recovery smoke.",
    ),
    ProfileCase(
        "parallel-markdown",
        "Parallel Markdown",
        ("all-diagrams", "layout-dagre", "parallel-markdown", "parity-svg"),
        "Render a multi-chart SVG Markdown batch with bounded parallel scheduling.",
    ),
    ProfileCase(
        "network-icons",
        "Network icons",
        ("all-diagrams", "layout-dagre", "network-icons", "parity-svg"),
        "Reject unauthorized loopback, then load an authorized bounded fixture.",
    ),
    ProfileCase(
        "png",
        "PNG",
        ("all-diagrams", "layout-dagre", "parity-svg", "png"),
        "Render and validate one PNG.",
    ),
    ProfileCase(
        "jpeg",
        "JPEG",
        ("all-diagrams", "jpeg", "layout-dagre", "parity-svg"),
        "Render and validate one JPEG.",
    ),
    ProfileCase(
        "pdf",
        "PDF",
        ("all-diagrams", "layout-dagre", "parity-svg", "pdf"),
        "Render and validate one PDF.",
    ),
    ProfileCase(
        "parallel-pdf",
        "Parallel PDF",
        ("all-diagrams", "layout-dagre", "parallel-markdown", "parity-svg", "pdf"),
        "Render a multi-chart Markdown batch with bounded parallel scheduling.",
    ),
    ProfileCase(
        "cytoscape-layout",
        "Cytoscape layout",
        ("all-diagrams", "layout-cytoscape", "parity-svg"),
        "Render a family that calls the compiled Cytoscape layout.",
    ),
    ProfileCase(
        "elk-layout",
        "ELK layout",
        ("all-diagrams", "layout-elk", "parity-svg"),
        "Render a family that calls the compiled ELK layout.",
    ),
    ProfileCase(
        "grid-layout",
        "Mermaid Grid layout",
        ("all-diagrams", "layout-grid", "parity-svg"),
        "Render and project the families that support Grid without a legacy solver.",
    ),
    ProfileCase(
        "layered-layout",
        "Mermaid Layered layout",
        ("all-diagrams", "layout-layered", "parity-svg"),
        "Render and project the families that support Layered without a Dagre retry.",
    ),
    ProfileCase(
        "math",
        "Math",
        ("all-diagrams", "layout-dagre", "math", "parity-svg"),
        "Render one RaTeX expression.",
    ),
    ProfileCase(
        "rustdoc",
        "Rustdoc",
        ("all-diagrams", "layout-dagre", "rustdoc"),
        "Build and check one committed static Rustdoc fragment.",
    ),
    ProfileCase(
        "completions",
        "Completions",
        ("shell-completions",),
        "Generate one completion script with only compiled commands.",
    ),
    ProfileCase(
        "svg-completions",
        "SVG completions",
        ("shell-completions", "svg"),
        "Generate completion values for a representative slim render surface.",
    ),
    ProfileCase(
        "system-clock",
        "System clock",
        ("all-diagrams", "system-clock"),
        "Invoke the clock adapter flag without the native runtime shortcut.",
    ),
    ProfileCase(
        "system-timezone",
        "System timezone",
        ("all-diagrams", "system-timezone"),
        "Invoke the timezone adapter flag without the native runtime shortcut.",
    ),
    ProfileCase(
        "system-random",
        "System random",
        ("all-diagrams", "system-random"),
        "Invoke the random adapter flag without the native runtime shortcut.",
    ),
    ProfileCase(
        "system-timing",
        "System timing",
        ("all-diagrams", "system-timing"),
        "Invoke the timing adapter flag without the native runtime shortcut.",
    ),
    ProfileCase(
        "default",
        "Default",
        (),
        "Exercise source defaults with local icons and reject remote sources.",
        use_default_features=True,
    ),
    ProfileCase(
        "release",
        "Release",
        load_artifact_profile("cli-release").features,
        "Exercise the exact release recipe, including network-gated test targets.",
    ),
)


class ProcessMatrixError(RuntimeError):
    """A process-matrix case could not be started or did not pass."""

    def __init__(
        self,
        profile: ProfileCase,
        message: str,
        *,
        returncode: int | None = None,
    ) -> None:
        super().__init__(f"CLI profile matrix case {profile.name!r} failed: {message}")
        self.profile = profile
        self.returncode = returncode


class ProcessCleanup(Enum):
    TREE = "terminated its process tree"
    ROOT = "terminated its root process only"
    UNCONFIRMED = "could not confirm process cleanup"


def _terminate_process_tree(process: subprocess.Popen[object]) -> ProcessCleanup:
    """Stop a timed-out case and every descendant it owns where possible."""

    if os.name != "posix":
        return _terminate_windows_process_tree(process)

    try:
        try:
            os.killpg(process.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        try:
            process.wait(timeout=TERMINATION_GRACE_SECONDS)
        except subprocess.TimeoutExpired:
            pass
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        if process.poll() is not None:
            return ProcessCleanup.TREE
        process.wait(timeout=TERMINATION_GRACE_SECONDS)
        return ProcessCleanup.TREE
    except (OSError, subprocess.TimeoutExpired):
        return _terminate_root_process(process)


def _terminate_windows_process_tree(process: subprocess.Popen[object]) -> ProcessCleanup:
    """Use the Windows tree-aware process terminator, with a local fallback."""

    try:
        result = subprocess.run(
            ["taskkill", "/PID", str(process.pid), "/T", "/F"],
            check=False,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=TERMINATION_GRACE_SECONDS,
        )
    except (OSError, subprocess.TimeoutExpired):
        tree_terminated = False
    else:
        tree_terminated = result.returncode == 0

    if tree_terminated:
        try:
            process.wait(timeout=TERMINATION_GRACE_SECONDS)
        except (OSError, subprocess.TimeoutExpired):
            pass
        else:
            return ProcessCleanup.TREE

    return _terminate_root_process(process)


def _terminate_root_process(process: subprocess.Popen[object]) -> ProcessCleanup:
    try:
        if process.poll() is None:
            process.kill()
    except OSError:
        pass
    try:
        process.wait(timeout=TERMINATION_GRACE_SECONDS)
    except (OSError, subprocess.TimeoutExpired):
        return ProcessCleanup.UNCONFIRMED
    return ProcessCleanup.ROOT


def run_case_subprocess(
    command: Sequence[str],
    *,
    cwd: Path,
    env: Mapping[str, str],
    timeout: float,
) -> subprocess.CompletedProcess[object]:
    """Run one matrix row with a deadline and isolated process group."""

    process_group_kwargs: dict[str, object]
    if os.name == "posix":
        process_group_kwargs = {"start_new_session": True}
    else:
        process_group_kwargs = {
            "creationflags": subprocess.CREATE_NEW_PROCESS_GROUP,
        }

    process = subprocess.Popen(
        command,
        cwd=cwd,
        env=dict(env),
        **process_group_kwargs,
    )
    try:
        returncode = process.wait(timeout=timeout)
    except subprocess.TimeoutExpired as error:
        error.process_cleanup = _terminate_process_tree(process)
        raise
    return subprocess.CompletedProcess(command, returncode)


def parse_shard(spec: str) -> tuple[int, int]:
    """Parse a 1-based shard specification like ``1/2``."""

    parts = spec.split("/")
    if len(parts) != 2 or not all(part.isdigit() for part in parts):
        raise ValueError(f"invalid --shard specification {spec!r}; expected INDEX/TOTAL")
    index, total = int(parts[0]), int(parts[1])
    if total < 1 or index < 1 or index > total:
        raise ValueError(
            f"invalid --shard specification {spec!r}; require 1 <= INDEX <= TOTAL"
        )
    return index, total


def select_shard_profiles(
    profiles: Sequence[ProfileCase],
    shard: tuple[int, int] | None,
) -> tuple[ProfileCase, ...]:
    """Deterministically partition profile cases across 1-based shards."""

    if shard is None:
        return tuple(profiles)
    index, total = shard
    return tuple(
        profile
        for position, profile in enumerate(profiles)
        if position % total == index - 1
    )


def cargo_nextest_args(
    profile: ProfileCase,
    *,
    locked: bool = False,
    nextest_profile: str | None = None,
) -> list[str]:
    """Project one profile row into its exact nextest invocation."""

    args = ["cargo", "nextest", "run"]
    if nextest_profile:
        args.extend(["--profile", nextest_profile])
    if locked:
        args.append("--locked")
    args.extend(["-p", "merman-cli"])

    if not profile.use_default_features:
        args.append("--no-default-features")
        if profile.features:
            args.extend(["--features", ",".join(profile.features)])

    args.extend(["--test", "profile_contract"])
    if profile.case_id == "release":
        args.append("--lib")
        for target in RELEASE_TEST_TARGETS:
            args.extend(["--test", target])
    return args


def run_process_matrix(
    *,
    locked: bool = False,
    repo_root: Path = REPO_ROOT,
    environment: Mapping[str, str] | None = None,
    runner: CommandRunner = run_case_subprocess,
    profiles: Sequence[ProfileCase] = PROFILE_CASES,
    nextest_profile: str | None = None,
) -> None:
    """Run each exact profile sequentially and stop at its first failure."""

    base_environment = dict(os.environ if environment is None else environment)
    for index, profile in enumerate(profiles, start=1):
        command = cargo_nextest_args(
            profile, locked=locked, nextest_profile=nextest_profile
        )
        case_environment = dict(base_environment)
        case_environment[PROFILE_CASE_ENV] = profile.case_id
        print(
            f"[{index}/{len(profiles)}] {profile.name}: {profile.workflow}",
            flush=True,
        )
        try:
            completed = runner(
                command,
                cwd=repo_root,
                env=case_environment,
                timeout=CASE_TIMEOUT_SECONDS,
            )
        except subprocess.TimeoutExpired as error:
            cleanup = getattr(error, "process_cleanup", ProcessCleanup.UNCONFIRMED)
            raise ProcessMatrixError(
                profile,
                f"nextest timed out after {CASE_TIMEOUT_SECONDS} seconds; {cleanup.value}",
            ) from error
        except OSError as error:
            raise ProcessMatrixError(profile, f"could not start Cargo: {error}") from error
        if completed.returncode != 0:
            raise ProcessMatrixError(
                profile,
                f"nextest exited with status {completed.returncode}",
                returncode=completed.returncode,
            )


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=(
            "Run merman-cli's process contract once for every supported exact "
            "feature profile."
        )
    )
    parser.add_argument(
        "--locked",
        action="store_true",
        help="Pass --locked to every Cargo invocation.",
    )
    parser.add_argument(
        "--shard",
        default=None,
        help="Run only shard INDEX/TOTAL (1-based) of the process matrix.",
    )
    parser.add_argument(
        "--nextest-profile",
        default=None,
        help="Pass --profile PROFILE to every cargo nextest invocation.",
    )
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    args = _parser().parse_args(argv)
    kwargs: dict[str, object] = {"locked": args.locked}
    if args.shard is not None:
        try:
            shard = parse_shard(args.shard)
        except ValueError as error:
            print(f"error: {error}", file=sys.stderr)
            return 2
        kwargs["profiles"] = select_shard_profiles(PROFILE_CASES, shard)
    if args.nextest_profile is not None:
        kwargs["nextest_profile"] = args.nextest_profile
    try:
        run_process_matrix(**kwargs)
    except ProcessMatrixError as error:
        print(f"error: {error}", file=sys.stderr)
        if error.returncode is not None and 1 <= error.returncode <= 255:
            return error.returncode
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
