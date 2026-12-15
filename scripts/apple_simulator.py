#!/usr/bin/env python3
"""Manage workflow-owned and standalone iOS Simulator lifecycles for Apple qualification."""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import json
import os
from pathlib import Path
import subprocess
import sys

LIST_DEVICES_TIMEOUT_SECONDS = 120
MAX_LIST_DEVICES_ATTEMPTS = 2
BOOT_TIMEOUT_SECONDS = 60
BOOTSTATUS_TIMEOUT_SECONDS = 480
SHUTDOWN_TIMEOUT_SECONDS = 60
MAX_BOOT_ATTEMPTS = 2


@dataclass(frozen=True)
class SimulatorSession:
    udid: str
    owned_by_caller: bool
    attempts: int
    fallback_used: bool


def run(command, *, cwd: Path | None = None, check: bool = True, **kwargs):
    print("RUN " + " ".join(str(x) for x in command), file=sys.stderr, flush=True)
    return subprocess.run([str(x) for x in command], cwd=cwd, check=check, **kwargs)


def _bootstatus_timeout(override: int | None = None) -> int:
    if override is not None:
        if override <= 0:
            raise ValueError(f"simulator bootstatus timeout must be positive, got {override!r}")
        return override
    raw = os.environ.get("MERMAN_APPLE_SIMULATOR_BOOTSTATUS_TIMEOUT", "").strip()
    if not raw:
        return BOOTSTATUS_TIMEOUT_SECONDS
    try:
        timeout = int(raw)
    except ValueError as error:
        raise ValueError(
            f"MERMAN_APPLE_SIMULATOR_BOOTSTATUS_TIMEOUT must be a positive integer, got {raw!r}"
        ) from error
    if timeout <= 0:
        raise ValueError(
            f"MERMAN_APPLE_SIMULATOR_BOOTSTATUS_TIMEOUT must be a positive integer, got {raw!r}"
        )
    return timeout


def _parse_bool_flag(raw: str | None) -> bool:
    value = (raw or "").strip().lower()
    if value in ("", "false", "0", "no"):
        return False
    if value in ("true", "1", "yes"):
        return True
    raise ValueError(f"expected boolean flag ('true' or 'false'), got {raw!r}")


def _error_detail(error: BaseException) -> str:
    parts = [getattr(error, "stderr", None), getattr(error, "stdout", None), str(error)]
    return "\n".join(part for part in parts if isinstance(part, str) and part)


def _is_already_booted_error(error: subprocess.CalledProcessError) -> bool:
    return "current state: booted" in _error_detail(error).lower()


def _is_already_shutdown_error(error: subprocess.CalledProcessError) -> bool:
    return "current state: shutdown" in _error_detail(error).lower()


def _validate_udid(udid: str) -> str:
    if not udid or any(character in udid for character in ("\r", "\n")):
        raise ValueError(f"invalid simulator UDID: {udid!r}")
    return udid


def _write_github_output(path: Path, *, udid: str, owned: bool) -> None:
    validated = _validate_udid(udid)
    with path.open("a", encoding="utf-8") as output:
        print(f"udid={validated}", file=output)
        print(f"owned={str(owned).lower()}", file=output)


def list_available_ios_simulators(
    *,
    runner=run,
    cwd: Path | None = None,
    timeout: int = LIST_DEVICES_TIMEOUT_SECONDS,
    max_attempts: int = MAX_LIST_DEVICES_ATTEMPTS,
) -> list[dict]:
    if max_attempts <= 0:
        raise ValueError(f"max_attempts must be positive, got {max_attempts!r}")
    command = ["xcrun", "simctl", "list", "devices", "available", "--json"]
    completed = None
    for attempt in range(1, max_attempts + 1):
        try:
            completed = runner(
                command,
                cwd=cwd,
                capture_output=True,
                text=True,
                timeout=timeout,
            )
            break
        except subprocess.TimeoutExpired as error:
            if attempt >= max_attempts:
                raise
            print(
                f"WARNING: simulator device listing timed out after {timeout}s ({error}); "
                f"retrying (attempt {attempt + 1}/{max_attempts})",
                file=sys.stderr,
                flush=True,
            )
    assert completed is not None
    devices = json.loads(completed.stdout)
    available = [
        device
        for runtime, entries in devices.get("devices", {}).items()
        if ".iOS-" in runtime
        for device in entries
        if device.get("isAvailable")
    ]
    if not available:
        raise RuntimeError("Apple qualification requires an installed iOS simulator runtime")
    return available


def _select_device(available: list[dict], *, preferred_udid: str | None = None) -> dict:
    if preferred_udid:
        preferred = next((device for device in available if device["udid"] == preferred_udid), None)
        if preferred is not None:
            return preferred
    return next((device for device in available if device.get("state") == "Booted"), available[0])


def _fallback_candidate(available: list[dict], primary: dict, *, allow_same_device: bool) -> dict | None:
    others = [device for device in available if device["udid"] != primary["udid"]]
    if others:
        return next((device for device in others if device.get("state") != "Booted"), others[0])
    if allow_same_device:
        return primary
    return None


def shutdown_simulator(
    udid: str,
    *,
    runner=run,
    cwd: Path | None = None,
    timeout: int = SHUTDOWN_TIMEOUT_SECONDS,
) -> dict:
    command = ["xcrun", "simctl", "shutdown", udid]
    try:
        runner(command, cwd=cwd, capture_output=True, text=True, timeout=timeout)
    except subprocess.CalledProcessError as error:
        if _is_already_shutdown_error(error):
            return {"udid": udid, "command": command, "status": "already-stopped"}
        return {"udid": udid, "command": command, "status": "cleanup-warning", "error": str(error)}
    except (OSError, subprocess.SubprocessError) as error:
        return {"udid": udid, "command": command, "status": "cleanup-warning", "error": str(error)}
    return {"udid": udid, "command": command, "status": "stopped"}


def _boot_device(udid: str, *, runner=run, cwd: Path | None = None) -> None:
    try:
        runner(
            ["xcrun", "simctl", "boot", udid],
            cwd=cwd,
            capture_output=True,
            text=True,
            timeout=BOOT_TIMEOUT_SECONDS,
        )
    except subprocess.CalledProcessError as error:
        if not _is_already_booted_error(error):
            raise


def preboot_simulator(*, runner=run, cwd: Path | None = None) -> dict:
    """Kick off simulator boot without blocking on Data Migration or SpringBoard."""
    available = list_available_ios_simulators(runner=runner, cwd=cwd)
    primary = _select_device(available)
    if primary.get("state") == "Booted":
        return {"udid": primary["udid"], "owned": False, "state": "already-booted"}

    candidates = [primary]
    fallback = _fallback_candidate(available, primary, allow_same_device=False)
    if fallback is not None and fallback.get("state") != "Booted":
        candidates.append(fallback)

    for index, candidate in enumerate(candidates):
        udid = candidate["udid"]
        try:
            _boot_device(udid, runner=runner, cwd=cwd)
            return {"udid": udid, "owned": True, "state": "booting"}
        except (OSError, subprocess.SubprocessError) as error:
            cleanup = shutdown_simulator(udid, runner=runner, cwd=cwd)
            if cleanup["status"] == "cleanup-warning":
                print(
                    f"WARNING: simulator pre-boot cleanup failed for {udid}: {cleanup['error']}",
                    file=sys.stderr,
                    flush=True,
                )
            if index + 1 < len(candidates):
                next_udid = candidates[index + 1]["udid"]
                print(
                    f"WARNING: simulator pre-boot failed for {udid} ({error}); retrying with {next_udid}",
                    file=sys.stderr,
                    flush=True,
                )
                continue
            raise
    raise AssertionError("unreachable")


def ensure_simulator_ready(
    *,
    preferred_udid: str | None = None,
    workflow_owned: bool = False,
    bootstatus_timeout: int | None = None,
    max_attempts: int = MAX_BOOT_ATTEMPTS,
    runner=run,
    cwd: Path | None = None,
) -> SimulatorSession:
    """Ensure an iOS simulator is booted and ready, recovering once on boot/bootstatus failure."""
    if max_attempts <= 0:
        raise ValueError(f"max_attempts must be positive, got {max_attempts!r}")
    timeout = _bootstatus_timeout(bootstatus_timeout)
    available = list_available_ios_simulators(runner=runner, cwd=cwd)
    primary = _select_device(available, preferred_udid=preferred_udid)

    primary_already_booted = primary.get("state") == "Booted"
    primary_owned = (not primary_already_booted) or workflow_owned

    candidates = [primary]
    if max_attempts > 1:
        fallback = _fallback_candidate(available, primary, allow_same_device=primary_owned)
        if fallback is not None:
            candidates.append(fallback)

    for attempt_index, candidate in enumerate(candidates[:max_attempts], start=1):
        udid = candidate["udid"]
        is_first = attempt_index == 1
        already_booted = (
            (is_first and primary_already_booted)
            or (not is_first and udid != primary["udid"] and candidate.get("state") == "Booted")
        )
        attempt_owned = (not already_booted) or (is_first and workflow_owned)
        try:
            if not already_booted:
                _boot_device(udid, runner=runner, cwd=cwd)
            runner(["xcrun", "simctl", "bootstatus", udid, "-b"], cwd=cwd, timeout=timeout)
            return SimulatorSession(
                udid=udid,
                owned_by_caller=not already_booted,
                attempts=attempt_index,
                fallback_used=attempt_index > 1,
            )
        except (OSError, subprocess.SubprocessError) as error:
            if attempt_owned:
                cleanup = shutdown_simulator(udid, runner=runner, cwd=cwd)
                if cleanup["status"] == "cleanup-warning":
                    print(
                        f"WARNING: simulator cleanup failed after boot error for {udid}: {cleanup['error']}",
                        file=sys.stderr,
                        flush=True,
                    )
            if attempt_index < len(candidates[:max_attempts]):
                next_udid = candidates[attempt_index]["udid"]
                print(
                    f"WARNING: simulator {udid} did not become ready ({error}); "
                    f"retrying with {next_udid} (attempt {attempt_index + 1}/{len(candidates[:max_attempts])})",
                    file=sys.stderr,
                    flush=True,
                )
                continue
            raise
    raise AssertionError("unreachable")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="action", required=True)

    preboot_parser = subparsers.add_parser(
        "preboot", help="Start simulator boot without waiting on Data Migration."
    )
    preboot_parser.add_argument("--github-output", type=Path)

    boot_parser = subparsers.add_parser(
        "boot", help="Ensure a simulator is booted and passes bootstatus readiness checks."
    )
    boot_parser.add_argument("--udid", default="")
    boot_parser.add_argument("--owned", default="false")
    boot_parser.add_argument("--bootstatus-timeout", type=int)
    boot_parser.add_argument("--max-attempts", type=int, default=MAX_BOOT_ATTEMPTS)
    boot_parser.add_argument("--github-output", type=Path)

    shutdown_parser = subparsers.add_parser(
        "shutdown", help="Shut down a workflow-owned simulator without masking prior failures."
    )
    shutdown_parser.add_argument("--udid", required=True)
    shutdown_parser.add_argument("--timeout", type=int, default=SHUTDOWN_TIMEOUT_SECONDS)
    shutdown_parser.add_argument("--report-path", type=Path)
    shutdown_parser.add_argument("--github-warning", action="store_true")

    args = parser.parse_args(argv)

    if args.action == "preboot":
        result = preboot_simulator()
        if args.github_output is not None:
            _write_github_output(args.github_output, udid=result["udid"], owned=result["owned"])
        print(json.dumps(result, indent=2))
        return 0

    if args.action == "boot":
        preferred_udid = args.udid.strip() or None
        workflow_owned = _parse_bool_flag(args.owned)
        session = ensure_simulator_ready(
            preferred_udid=preferred_udid,
            workflow_owned=workflow_owned,
            bootstatus_timeout=args.bootstatus_timeout,
            max_attempts=args.max_attempts,
        )
        final_owned = session.owned_by_caller or (workflow_owned and not session.fallback_used)
        if args.github_output is not None:
            _write_github_output(args.github_output, udid=session.udid, owned=final_owned)
        print(
            json.dumps(
                {
                    "udid": session.udid,
                    "owned": final_owned,
                    "attempts": session.attempts,
                    "fallback_used": session.fallback_used,
                },
                indent=2,
            )
        )
        return 0

    if args.action == "shutdown":
        report = shutdown_simulator(args.udid, timeout=args.timeout)
        if report["status"] == "cleanup-warning":
            if args.github_warning:
                print(f"::warning::Simulator cleanup failed after qualification: {report['error']}")
            else:
                print(f"WARNING: simulator cleanup failed: {report['error']}", file=sys.stderr, flush=True)
        if args.report_path is not None:
            args.report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        return 0

    raise AssertionError(f"unexpected action: {args.action}")


if __name__ == "__main__":
    raise SystemExit(main())
