"""Replay the Shoal stress corpus with an existing merman-cli executable."""

import argparse
import hashlib
import json
import math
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


def inspect_svg(row, output):
    full_audit = row["resource_profile"] == "trusted-native"
    try:
        root, data = aesthetic.read_svg(output)
    except aesthetic.geo.WorkLimit as error:
        audit = aesthetic.input_error(output, "AUDIT_LIMIT", str(error))
    else:
        row["view_box"] = svg_view_box(root)
        row["sha256"] = hashlib.sha256(data).hexdigest()
        try:
            audit = aesthetic.audit_tree(output, root, view_box=row["view_box"], check_geometry=full_audit)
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


def render(options, case_id, case, font, profile, output_format):
    if output_format == "png":
        relative = Path("png-2x") / f"{case_id}.png"
    else:
        directory = "constrained" if profile == "constrained" else "svg"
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
            inspect_svg(row, output)
    except (OSError, subprocess.TimeoutExpired, ValueError, ET.ParseError) as error:
        row.update(status="render_failed", error=aesthetic.diagnostic_text(str(error), MAX_PROCESS_DIAGNOSTIC_CHARS))
    return row


def render_matrix(options, manifest, selected):
    results = []
    for case_id, case in manifest["cases"].items():
        if case_id not in selected:
            continue
        for font in FONT_MODES:
            results.append(render(options, case_id, case, font, "trusted-native", "svg"))
            if case_id in manifest["constrained"]:
                results.append(render(options, case_id, case, font, "constrained", "svg"))
        if options.png and case_id in manifest["png_2x"]:
            results.append(render(options, case_id, case, "native", "trusted-native", "png"))
    return results


def summarize(results):
    summary = {"svg": {}, "failures": sum("error" in row for row in results)}
    for font in FONT_MODES:
        rows = [
            row for row in results
            if row["format"] == "svg" and row["resource_profile"] == "trusted-native"
            and row["font_measurement"] == font
        ]
        audits = aesthetic.summarize_reports(row["audit"] for row in rows if "audit" in row)
        completed = sum(row["status"] == "audited" for row in rows)
        summary["svg"][font] = {"attempted": len(rows), "completed": completed, **audits}
    for name, rows in (
        ("constrained", [row for row in results if row["resource_profile"] == "constrained"]),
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
    for name, label in (("constrained", "Constrained SVGs"), ("png_2x", "Native PNGs at 2x")):
        counts = summary[name]
        if counts["attempted"]:
            print(f"{label}  {counts['rendered']}/{counts['attempted']} rendered")
    for row in results:
        if "error" in row:
            print(f"{row['case']} {row['font_measurement']} {row['resource_profile']} "
                  f"{row['format']} {row['status']}  {row['error'].splitlines()[0]}")
    print(f"Report written to {report_path}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", required=True, type=Path, help="Path to an existing merman-cli binary")
    parser.add_argument("--out-dir", required=True, type=Path,
                        help="New directory for renders and report.json")
    parser.add_argument("--case", action="append", metavar="ID", help="Run this case (repeat to select several)")
    parser.add_argument("--png", action="store_true",
                        help="Render the selected visual checks as 2x native PNGs")
    parser.add_argument("--timeout", type=int, default=60, metavar="SECONDS",
                        help="Per-render timeout (default 60)")
    options = parser.parse_args(argv)
    if options.timeout <= 0:
        parser.error("--timeout must be positive")

    manifest_path = CORPUS / "manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    cases = manifest["cases"]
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

    results = render_matrix(options, manifest, selected)
    summary = summarize(results)
    report = {
        "schema_version": 1, "renderer": renderer, "host": platform.platform(),
        "render_cwd": str(CORPUS), "manifest_sha256": sha256(manifest_path),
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
