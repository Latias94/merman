"""Attribute the public SVG operation across selected layout backends."""

from __future__ import annotations

import argparse
from pathlib import Path
import re
import subprocess

from .workloads import LAYOUTS, build_runner, digest, parse_workload_json, run_rust, write, write_chrome_trace


def parse_layouts(value: str) -> list[str]:
    layouts = [layout.strip() for layout in value.split(",")]
    if any(layout not in LAYOUTS for layout in layouts) or len(set(layouts)) != len(layouts):
        raise argparse.ArgumentTypeError("select distinct layouts from dagre, elk, shoal")
    return layouts


def _receipt_revision(path: Path, runner_hash: str) -> str:
    receipt = parse_workload_json(path.read_bytes(), str(path))
    try:
        git = receipt["git"]
        revision = git["revision"]
        expected_hash = receipt["executable"]["sha256"]
    except (KeyError, TypeError):
        raise ValueError(f"{path}: expected build receipt fields git.revision and executable.sha256") from None
    if not isinstance(revision, str) or not re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", revision):
        raise ValueError(f"{path}: expected a full Git revision in the build receipt")
    if (
        git.get("dirty", False) is not False
        or git.get("dirty_disposition", "clean") != "clean"
        or git.get("dirty_entries")
    ):
        raise ValueError(f"{path}: a dirty build receipt cannot identify one source revision")
    if expected_hash != runner_hash:
        raise ValueError(f"{path}: runner executable digest differs from the build receipt")
    return revision


def collect(args: argparse.Namespace) -> tuple[dict, bool]:
    raw_plan = args.plan.read_bytes()
    shoal = "shoal" in args.layouts
    runner = args.runner or build_runner("stages", shoal=shoal)
    memory_runner = None
    if args.with_memory:
        memory_runner = args.memory_runner or build_runner("stage-memory", shoal=shoal)
    runner = runner.resolve()
    if memory_runner is not None:
        memory_runner = memory_runner.resolve()
    runner_hash = digest(runner.read_bytes())
    memory_hash = digest(memory_runner.read_bytes()) if memory_runner else None
    revision = _receipt_revision(args.runner_receipt, runner_hash) if args.runner_receipt else None
    if args.memory_runner_receipt and memory_hash is not None:
        memory_revision = _receipt_revision(args.memory_runner_receipt, memory_hash)
        if memory_revision != revision:
            raise ValueError("clock and allocation build receipts name different Git revisions")
    reports = {}
    for layout in args.layouts:
        options = argparse.Namespace(
            plan=args.plan,
            scenario=args.scenario,
            warmups=args.warmups,
            samples=args.samples,
            metric="stages",
            operation="svg-data",
            site_layout=layout,
            site_css_bytes=0,
            resource_profile=args.resource_profile,
            verify_measured_svg=False,
            check_drawings=False,
            chrome=None,
            chrome_trace=args.chrome_trace,
            # When either executable is supplied, the collection revision comes from the receipts.
            runner=runner if args.runner or args.memory_runner else None,
            revision=revision,
            with_memory=args.with_memory,
            memory_runner=args.memory_runner,
        )
        report = run_rust(options, raw=raw_plan, runner=runner, memory_runner=memory_runner)
        if (report["runner_sha256"] != runner_hash or report.get("memory_runner_sha256") != memory_hash):
            raise ValueError("workload executable changed during the stage collection")
        reports[layout] = report
    scenarios = {
        name: {
            "cross_backend_eligible": len(reports) > 1 and all(
                report["rows"][name].get("status") is None
                and report["rows"][name]["stage_layout"]["cross_backend_eligible"]
                for report in reports.values()
            ),
        }
        for name in next(iter(reports.values()))["rows"]
    }
    rows = {
        f"{layout}/{name}": row
        for layout, report in reports.items()
        for name, row in report["rows"].items()
    }
    if args.chrome_trace:
        write_chrome_trace(args.chrome_trace, {"rows": rows})
    success = all(row.get("status") in (None, "expected-rejection") for row in rows.values())
    return {"schema_version": 1, "surface": "rust-stages", "layouts": reports, "scenarios": scenarios}, success


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="bench.py stages", description=__doc__)
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("--layouts", type=parse_layouts, default=list(LAYOUTS))
    parser.add_argument("--scenario", action="append", default=[])
    parser.add_argument("--with-memory", action="store_true")
    parser.add_argument("--runner", type=Path, help="reuse a workload timing runner")
    parser.add_argument("--memory-runner", type=Path, help="reuse a stage allocation runner")
    parser.add_argument("--runner-receipt", type=Path, help="build receipt for --runner")
    parser.add_argument("--memory-runner-receipt", type=Path, help="build receipt for --memory-runner")
    parser.add_argument("--warmups", type=int, default=1)
    parser.add_argument("--samples", type=int, default=3)
    parser.add_argument("--resource-profile", choices=("interactive", "constrained"))
    parser.add_argument("--chrome-trace", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args(argv)
    if args.samples < 1 or args.warmups < 0:
        parser.error("samples must be positive and warmups must be nonnegative")
    if len(args.scenario) != len(set(args.scenario)):
        parser.error("a scenario may only be selected once")
    if args.memory_runner and not args.with_memory:
        parser.error("--memory-runner requires --with-memory")
    if args.memory_runner_receipt and not args.with_memory:
        parser.error("--memory-runner-receipt requires --with-memory")
    if args.runner_receipt or args.memory_runner_receipt:
        if not (args.runner and args.runner_receipt):
            parser.error("build receipt verification requires --runner and --runner-receipt")
        if args.with_memory and not (args.memory_runner and args.memory_runner_receipt):
            parser.error("build receipts with --with-memory require --memory-runner and --memory-runner-receipt")
    inputs = {path.resolve() for path in (
        args.plan, args.runner, args.memory_runner, args.runner_receipt, args.memory_runner_receipt,
    ) if path}
    outputs = [args.out.resolve()]
    if args.chrome_trace:
        outputs.append(args.chrome_trace.resolve())
    try:
        for index, output in enumerate(outputs):
            if any(output == other or (output.exists() and other.exists() and output.samefile(other))
                   for other in (*inputs, *outputs[:index])):
                parser.error("choose report and trace paths distinct from each other and the inputs")
        report, success = collect(args)
        write(args.out, report)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")
    return int(not success)
