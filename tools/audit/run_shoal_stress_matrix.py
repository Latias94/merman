"""Replay the Shoal stress corpus with an existing merman-cli executable."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import struct
import subprocess
import xml.etree.ElementTree as ET
import zlib

if __package__:
    from . import shoal_aesthetic_audit as aesthetic
else:
    import shoal_aesthetic_audit as aesthetic


ROOT = Path(__file__).resolve().parents[2]
CORPUS = ROOT / "fixtures" / "_verification" / "shoal-stress"
FONT_MODES = ("deterministic", "native")
MAX_PROCESS_DIAGNOSTIC_CHARS = 4096
PNG_FLAGS = (
    "--scale", "2",
    "--raster-max-width", "24576",
    "--raster-max-height", "16384",
    "--raster-max-pixels", "100000000",
)


def run(command, timeout):
    return subprocess.run(command, cwd=CORPUS, capture_output=True, encoding="utf-8",
                          errors="replace", timeout=timeout)


def sha256(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def svg_view_box(root):
    values = root.get("viewBox", "").replace(",", " ").split(maxsplit=4)
    if root.tag != f"{{{aesthetic.SVG}}}svg" or len(values) != 4:
        raise ValueError("Expected an SVG root with a four-value viewBox")
    box = [float(value) for value in values]
    if not all(map(math.isfinite, box)) or min(box[2:]) <= 0:
        raise ValueError("Expected a finite viewBox with positive dimensions")
    return box


def png_pixel_size(path):
    with path.open("rb") as file:
        if file.read(8) != b"\x89PNG\r\n\x1a\n":
            raise ValueError("Expected a PNG signature")
        header = file.read(25)
        if len(header) != 25:
            raise ValueError("Expected a complete PNG IHDR chunk")
        length, kind, data, crc = struct.unpack(">I4s13sI", header)
        if kind != b"IHDR" or length != len(data) or zlib.crc32(kind + data) != crc:
            raise ValueError("Invalid PNG IHDR chunk")
        size = struct.unpack_from(">II", data)
        if min(size) <= 0:
            raise ValueError("Expected positive PNG dimensions")

        has_image_data = False
        while len(header := file.read(8)) == 8:
            remaining, kind = struct.unpack(">I4s", header)
            if kind == b"IHDR" or remaining > 0x7fffffff:
                raise ValueError("Invalid PNG chunk header")
            if kind == b"IEND" and (remaining or not has_image_data):
                raise ValueError("Expected PNG IDAT data and an empty IEND chunk")
            if kind == b"IDAT" and remaining:
                has_image_data = True
            crc = zlib.crc32(kind)
            while remaining:
                block = file.read(min(remaining, 64 * 1024))
                if not block:
                    raise ValueError("Truncated PNG chunk data")
                remaining -= len(block)
                crc = zlib.crc32(block, crc)
            if file.read(4) != struct.pack(">I", crc):
                raise ValueError("Invalid or truncated PNG chunk CRC")
            if kind == b"IEND":
                if file.read(1):
                    raise ValueError("Unexpected data after PNG IEND")
                return size
        raise ValueError("Missing or truncated PNG IEND chunk")


def scene_node_count(root):
    count = 0
    excluded = aesthetic.DEFINITION_TAGS | {"desc", "foreignObject", "metadata", "svg", "title"}
    stack = list(root)
    while stack:
        element = stack.pop()
        if not aesthetic.is_svg(element) or aesthetic.local_name(element) in excluded:
            continue
        count += element.get("data-et") == "node"
        stack.extend(element)
    return count


def inspect_svg(row, output, *, witnesses=None, count_nodes=False):
    full_audit = row["resource_profile"] == "trusted-native"
    try:
        root, data = aesthetic.read_svg(output)
    except aesthetic.geo.WorkLimit as error:
        audit = aesthetic.input_error(output, "AUDIT_LIMIT", str(error))
    else:
        row["view_box"] = svg_view_box(root)
        row["sha256"] = hashlib.sha256(data).hexdigest()
        if count_nodes:
            row["scene_node_count"] = scene_node_count(root)
        try:
            audit = aesthetic.audit_tree(output, root, view_box=row["view_box"], check_geometry=full_audit,
                                         witnesses=witnesses)
        except Exception as error:
            row.update(status="audit_failed", error=aesthetic.diagnostic_text(f"{type(error).__name__}: {error}"))
            return
    if failure := audit["failure"]:
        row.update(status="audit_failed", error=failure["message"], audit=audit)
    elif full_audit:
        row.update(status="audited", audit=audit)
    else:
        issue = next((issue for issue in audit["issues"]
                      if issue["rule"] in {"A00", "A08"} and issue["severity"] == "error"), None)
        if issue:
            row.update(status="render_failed", error=issue["message"], audit=audit)


def check_fit_width(row, case):
    args = case["args"]
    if "--fit-width" not in args or "view_box" not in row:
        return
    width_arg = next((arg.removeprefix("--width=") for arg in args if arg.startswith("--width=")), None)
    try:
        requested = float(width_arg if width_arg is not None else args[args.index("--width") + 1])
    except (IndexError, ValueError) as error:
        raise ValueError("Expected --fit-width with a positive finite --width in the manifest") from error
    if not math.isfinite(requested) or requested <= 0:
        raise ValueError("Expected --fit-width with a positive finite --width in the manifest")
    actual = row["view_box"][2]
    required = not case.get("fit_width_best_effort", False)
    overflowed = actual > requested + 1e-6
    row["fit_width"] = {"requested_width": requested, "actual_width": actual,
                        "overflowed": overflowed, "required": required}
    if required and overflowed and "error" not in row:
        row.update(status="render_failed",
                   error=f"SVG viewBox width {actual:.9g} exceeds --fit-width target {requested:.9g}")


def render(options, case_id, case, font, profile, output_format, *, count_nodes=False, work_limit=None):
    if output_format == "png":
        relative = Path("png-2x") / f"{case_id}.png"
    else:
        directory = "constrained" if profile == "constrained" else "svg"
        if work_limit is not None:
            directory = "layout-work"
        relative = Path(directory) / font / f"{case_id}.svg"
    output = options.out_dir / relative
    command = [str(options.cli), "render", case["input"], *case["args"],
               "--format", output_format, "--output", str(output),
               "--font-measurement", font, "--resource-profile", profile]
    if font == "native":
        command.extend(("--font-system", "on"))
    if output_format == "png":
        command.extend(PNG_FLAGS)
    row = {
        "case": case_id, "input": case["input"], "output": relative.as_posix(),
        "format": output_format, "font_measurement": font, "resource_profile": profile,
        "command": command,
    }
    if work_limit is not None:
        command.extend(("--resource-limit", f"max_layout_work_units={work_limit}"))
        row["max_layout_work_units"] = work_limit
    try:
        output.parent.mkdir(parents=True, exist_ok=True)
        process = run(command, options.timeout)
        row["returncode"] = process.returncode
        if process.stderr:
            row["stderr"] = aesthetic.diagnostic_text(process.stderr.strip(), MAX_PROCESS_DIAGNOSTIC_CHARS)
        if process.returncode:
            raise ValueError(row.get("stderr") or process.stdout.strip() or
                             f"Renderer exited with status {process.returncode}")
        row["status"] = "rendered"
        if output_format == "png":
            row["pixel_size"] = png_pixel_size(output)
            row["sha256"] = sha256(output)
        else:
            inspect_svg(row, output, witnesses=case.get("audit") if profile == "trusted-native" else None,
                        count_nodes=count_nodes)
            check_fit_width(row, case)
    except (OSError, subprocess.TimeoutExpired, ValueError, ET.ParseError) as error:
        row.update(status="render_failed", error=aesthetic.diagnostic_text(str(error), MAX_PROCESS_DIAGNOSTIC_CHARS))
    return row


def check_constrained_svg(row, reference):
    if row["status"] != "rendered":
        return
    if reference["status"] != "audited":
        row.update(status="render_failed",
                   error=f"Cannot compare with the trusted-native SVG ({reference['status']})")
        return
    row["trusted_native_sha256"] = reference["sha256"]
    if row["sha256"] != reference["sha256"]:
        row.update(status="render_failed", error="Constrained SVG differs from trusted-native SVG")


def default_jobs():
    return max(1, min(8, os.cpu_count() or 1))


def render_matrix(options, manifest, selected, font_modes):
    paired_cases = {pair[side] for pair in manifest.get("size_continuity", ()) for side in ("before", "after")}
    tasks = []
    for case_id, case in manifest["cases"].items():
        if case_id not in selected:
            continue
        for font in font_modes:
            reference_index = len(tasks)
            tasks.append((
                (case_id, case, font, "trusted-native", "svg"),
                {"count_nodes": case_id in paired_cases},
                None,
            ))
            if case_id in manifest["constrained"]:
                tasks.append((
                    (case_id, case, font, "constrained", "svg"),
                    {},
                    reference_index,
                ))
            if (limit := case.get("max_layout_work_units")) is not None:
                tasks.append((
                    (case_id, case, font, "constrained", "svg"),
                    {"work_limit": limit},
                    reference_index,
                ))
        if options.png and case_id in manifest["png_2x"]:
            tasks.append((
                (case_id, case, "native", "trusted-native", "png"),
                {},
                None,
            ))

    jobs = max(1, min(getattr(options, "jobs", default_jobs()), len(tasks) or 1))
    if jobs == 1:
        results = [render(options, *args, **kwargs) for args, kwargs, _ in tasks]
    else:
        def execute(task):
            args, kwargs, _ = task
            return render(options, *args, **kwargs)

        with ThreadPoolExecutor(max_workers=jobs) as executor:
            results = list(executor.map(execute, tasks))

    for index, (_, _, reference_index) in enumerate(tasks):
        if reference_index is not None:
            check_constrained_svg(results[index], results[reference_index])
    return results


def add_audit_error(row, rule, code, message, elements=(), **measurements):
    if audit := row.get("audit"):
        audit["issues"].append({"rule": rule, "code": code, "severity": "error", "message": message,
                                "elements": list(elements), "measurements": measurements})
        audit["counts"]["errors"] += 1
        audit["counts"]["by_rule"][rule] += 1


def check_required_coverage(row, required):
    for check, minimum in required.items():
        rule = aesthetic.RULE_FOR[check]
        evaluated = row["audit"]["coverage"][rule]["checks"][check]["evaluated"]
        if evaluated < minimum:
            add_audit_error(row, rule, "INSUFFICIENT_COVERAGE",
                            f"{check} evaluated {evaluated} times, expected at least {minimum}",
                            check=check, evaluated=evaluated, minimum=minimum)


def compare_size_continuity(row, before, after, evidence):
    expected = (evidence["expected_count_before"], evidence["expected_count_after"])
    counts = (evidence["count_before"], evidence["count_after"])
    width_before, height_before = before["view_box"][2:]
    width_after, height_after = after["view_box"][2:]
    width_change = abs(width_after - width_before) / width_before
    height_change = abs(height_after - height_before) / height_before
    evidence.update(status="passed",
                    width_change=width_change if math.isfinite(width_change) else None,
                    height_change=height_change if math.isfinite(height_change) else None)
    elements = (evidence["before"], evidence["after"])
    rule = aesthetic.RULE_FOR["size_continuity"]
    if counts != expected:
        evidence["status"] = "failed"
        add_audit_error(row, rule, "SIZE_CONTINUITY_NODE_COUNT",
                        f"Expected scene node counts {expected[0]} and {expected[1]}, got {counts[0]} and {counts[1]}",
                        elements, count_before=counts[0], count_after=counts[1], expected_counts=expected)
    if max(width_change, height_change) > evidence["max_change"]:
        evidence["status"] = "failed"
        add_audit_error(row, rule, "SIZE_CONTINUITY_CHANGE",
                        f"SVG viewBox width or height changed by more than {evidence['max_change']:.1%}",
                        elements, width_change=evidence["width_change"], height_change=evidence["height_change"],
                        max_change=evidence["max_change"])


def check_size_continuity(results, pairs, font_modes):
    if not pairs:
        return
    rows = {(row["case"], row["font_measurement"]): row for row in results
            if row["format"] == "svg" and row["resource_profile"] == "trusted-native"}
    observations = {key: aesthetic.Observation() for key, row in rows.items()
                    if "audit" in row and not row["audit"]["failure"]}
    check = "size_continuity"
    for pair in pairs:
        before_id, after_id = pair["before"], pair["after"]
        for font in font_modes:
            before_key, after_key = (before_id, font), (after_id, font)
            before, after = rows.get(before_key), rows.get(after_key)
            if before is None and after is None:
                continue
            # Count each pair once, on the later case or the available audit.
            key = after_key
            if after is None or (after_key not in observations and before_key in observations):
                key = before_key
            row = rows[key]
            observation = observations.get(key)
            evidence = {"before": before_id, "after": after_id, "max_change": pair["max_change"],
                        "expected_count_before": pair["count_before"], "expected_count_after": pair["count_after"],
                        "count_before": before.get("scene_node_count") if before else None,
                        "count_after": after.get("scene_node_count") if after else None}
            row.setdefault(check, []).append(evidence)
            if before is None or after is None:
                missing = before_id if before is None else after_id
                reason = f"Case {missing} was excluded by --case"
            elif evidence["count_before"] is None or evidence["count_after"] is None:
                missing = before_id if evidence["count_before"] is None else after_id
                reason = f"Case {missing} has no parsed trusted-native SVG"
            else:
                compare_size_continuity(row, before, after, evidence)
                if observation is not None:
                    observation.evaluated += 1
                continue
            evidence.update(status="skipped", reason=reason)
            if observation is not None:
                observation.reasons[reason] += 1

    # The standalone SVG audit cannot observe another case in the matrix.
    for key, observation in observations.items():
        rule = rows[key]["audit"]["coverage"][aesthetic.RULE_FOR[check]]
        rule["checks"][check] = observation.report()
        checks = rule["checks"].values()
        rule["status"] = aesthetic.coverage_status(sum(entry["evaluated"] for entry in checks),
                                                   sum(entry["skipped"] for entry in checks))


def validate_matrix_checks(manifest):
    cases = manifest["cases"]
    for case_id, case in cases.items():
        if "max_layout_work_units" in case and (
            type(case["max_layout_work_units"]) is not int or not 0 < case["max_layout_work_units"] < 2**64
        ):
            raise ValueError(f"Case {case_id} requires a positive max_layout_work_units integer")
        if "fit_width_best_effort" in case and (
            type(case["fit_width_best_effort"]) is not bool or "--fit-width" not in case["args"]
        ):
            raise ValueError(f"Case {case_id} requires a boolean fit_width_best_effort with --fit-width")
        required = case.get("required_coverage", {})
        if not isinstance(required, dict) or any(
            check not in aesthetic.RULE_FOR or type(minimum) is not int or minimum < 1
            for check, minimum in required.items()
        ):
            raise ValueError(f"Case {case_id} requires known audit checks with positive integer coverage minima")
    pairs = manifest.get("size_continuity", [])
    if not isinstance(pairs, list):
        raise ValueError("Expected size_continuity to be a list of case pairs")
    for pair in pairs:
        if not isinstance(pair, dict):
            raise ValueError("Expected each size_continuity entry to be an object")
        before, after = pair.get("before"), pair.get("after")
        if before == after or not all(isinstance(case, str) and case in cases for case in (before, after)):
            raise ValueError("Expected distinct, known case IDs for each size_continuity entry")
        first, second, limit = pair.get("count_before"), pair.get("count_after"), pair.get("max_change")
        if (type(first) is not int or type(second) is not int or first < 0 or second != first + 1
                or type(limit) not in (int, float) or not math.isfinite(limit) or limit < 0):
            raise ValueError(f"Expected an N to N+1 node increment and a finite change limit for {before}/{after}")


def summarize(results, font_modes):
    summary = {"svg": {}, "failures": sum("error" in row for row in results)}
    for font in font_modes:
        rows = [
            row for row in results
            if row["format"] == "svg" and row["resource_profile"] == "trusted-native"
            and row["font_measurement"] == font
        ]
        audits = aesthetic.summarize_reports(row["audit"] for row in rows if "audit" in row)
        completed = sum(row["status"] == "audited" for row in rows)
        summary["svg"][font] = {"attempted": len(rows), "completed": completed, **audits}
    for name, rows in (
        ("constrained", [row for row in results if row["resource_profile"] == "constrained"
                         and "max_layout_work_units" not in row]),
        ("layout_work", [row for row in results if "max_layout_work_units" in row]),
        ("png_2x", [row for row in results if row["format"] == "png"]),
    ):
        summary[name] = {"attempted": len(rows), "rendered": sum(row["status"] == "rendered" for row in rows)}
    return summary


def print_summary(summary, results, report_path):
    for font, audit in summary["svg"].items():
        counts = audit["counts"]
        print(f"{font} SVGs  {audit['completed']}/{audit['attempted']} audited, "
              f"{counts['errors']} errors, {counts['warnings']} warnings")
        for rule, count in sorted(counts["by_rule"].items()):
            if count:
                print(f"  {rule}  {count} findings")
        gaps = [f"{rule} {entry['status']}" for rule, entry in audit["coverage"].items()
                if entry["status"] in ("partial", "unmeasured")]
        if gaps:
            print(f"  Coverage gaps  {', '.join(gaps)}")
    for name, label in (("constrained", "Constrained SVGs"), ("layout_work", "SVGs with explicit layout work ceilings"),
                        ("png_2x", "Native PNGs at 2x")):
        counts = summary[name]
        if counts["attempted"]:
            print(f"{label}  {counts['rendered']}/{counts['attempted']} rendered")
    for row in results:
        label = f"{row['case']} {row['font_measurement']} {row['resource_profile']}"
        if "max_layout_work_units" in row:
            label += f" (layout work ≤ {row['max_layout_work_units']})"
        if "error" in row:
            print(f"{label} {row['format']} {row['status']}  {row['error'].splitlines()[0]}")
        fit_width = row.get("fit_width")
        if fit_width and fit_width["overflowed"] and not fit_width["required"]:
            print(f"{label} best-effort fit width  {fit_width['actual_width']:.9g} > {fit_width['requested_width']:.9g}")
        for comparison in row.get("size_continuity", ()):
            if comparison["status"] == "skipped":
                print(f"{label} size continuity skipped  {comparison['reason']}")
    print(f"Report written to {report_path}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", required=True, type=Path, help="Path to an existing merman-cli binary")
    parser.add_argument("--out-dir", required=True, type=Path,
                        help="New directory for renders and report.json")
    parser.add_argument("--case", action="append", metavar="ID", help="Run this case (repeat to select several)")
    parser.add_argument("--font-measurement", choices=FONT_MODES,
                        help="Run one SVG font mode (default: both deterministic and native)")
    parser.add_argument("--png", action="store_true",
                        help="Render the selected visual checks as 2x native PNGs")
    parser.add_argument("--timeout", type=int, default=60, metavar="SECONDS",
                        help="Per-render timeout (default 60)")
    parser.add_argument("--jobs", type=int, default=default_jobs(), metavar="N",
                        help="Parallel render workers (default: CPU count, capped at 8)")
    options = parser.parse_args(argv)
    if options.timeout <= 0:
        parser.error("--timeout must be positive")
    if options.jobs <= 0:
        parser.error("--jobs must be positive")

    try:
        manifest_bytes = (CORPUS / "manifest.json").read_bytes()
        manifest = json.loads(manifest_bytes)
        validate_matrix_checks(manifest)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    cases = manifest["cases"]
    if not cases:
        parser.error("The Shoal stress manifest contains no cases")
    unknown = (set(manifest["constrained"]) | set(manifest["png_2x"])) - cases.keys()
    if unknown:
        parser.error(f"Unknown case IDs in the Shoal stress manifest: {', '.join(sorted(unknown))}")
    selected = set(options.case or cases)
    unknown = selected - cases.keys()
    if unknown:
        parser.error(f"Unknown case IDs {', '.join(sorted(unknown))}")

    options.cli = options.cli.resolve()
    options.out_dir = options.out_dir.resolve()
    if options.out_dir.is_relative_to(ROOT) and not options.out_dir.is_relative_to(ROOT / "target"):
        parser.error("--out-dir must be under target/ or outside the repository")
    try:
        version = run([str(options.cli), "--version"], options.timeout)
        if version.returncode:
            diagnostic = aesthetic.diagnostic_text(version.stderr.strip(), MAX_PROCESS_DIAGNOSTIC_CHARS)
            parser.error(diagnostic or f"Unable to query {options.cli} --version")
        renderer = {"path": str(options.cli),
                    "version": aesthetic.diagnostic_text(version.stdout.strip(), MAX_PROCESS_DIAGNOSTIC_CHARS),
                    "sha256": sha256(options.cli)}
        options.out_dir.mkdir(parents=True)
    except (OSError, subprocess.TimeoutExpired) as error:
        parser.error(str(error))

    font_modes = (options.font_measurement,) if options.font_measurement else FONT_MODES
    results = render_matrix(options, manifest, selected, font_modes)
    check_size_continuity(results, manifest.get("size_continuity", ()), font_modes)
    for row in results:
        if (row["resource_profile"] == "trusted-native" and (audit := row.get("audit"))
                and not audit["failure"]):
            check_required_coverage(row, cases[row["case"]].get("required_coverage", {}))
    summary = summarize(results, font_modes)
    report = {
        "schema_version": 1, "renderer": renderer, "host": platform.platform(),
        "render_cwd": str(CORPUS), "manifest_sha256": hashlib.sha256(manifest_bytes).hexdigest(),
        "timeout_seconds": options.timeout, "summary": summary, "results": results,
    }
    report_path = options.out_dir / "report.json"
    with report_path.open("w", encoding="utf-8") as stream:
        json.dump(report, stream, indent=2, sort_keys=True, allow_nan=False)
        stream.write("\n")
    print_summary(summary, results, report_path)
    if summary["failures"]:
        return 2
    return int(any(audit["counts"]["errors"] for audit in summary["svg"].values()))


if __name__ == "__main__":
    raise SystemExit(main())
