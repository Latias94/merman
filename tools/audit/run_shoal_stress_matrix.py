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


ROOT = Path(__file__).resolve().parents[2]
CORPUS = ROOT / "fixtures" / "_verification" / "shoal-stress"
FONT_MODES = ("deterministic", "native")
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


def svg_view_box(path):
    root = ET.parse(path).getroot()
    box = [float(value) for value in root.get("viewBox", "").replace(",", " ").split()]
    if root.tag != "{http://www.w3.org/2000/svg}svg" or len(box) != 4:
        raise ValueError("Expected an SVG root with a four-value viewBox")
    if not all(map(math.isfinite, box)) or min(box[2:]) <= 0:
        raise ValueError("Expected a finite viewBox with positive dimensions")
    return box


def png_pixel_size(path):
    with path.open("rb") as file:
        header = file.read(24)
    if len(header) != 24 or header[:16] != b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR":
        raise ValueError("Expected a PNG with an IHDR size")
    size = struct.unpack(">II", header[16:])
    if min(size) <= 0:
        raise ValueError("Expected positive PNG dimensions")
    return size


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
            row["stderr"] = process.stderr.strip()
        if process.returncode:
            raise ValueError(process.stderr.strip() or process.stdout.strip() or
                             f"Renderer exited with status {process.returncode}")
        if output_format == "png":
            row["pixel_size"] = png_pixel_size(output)
        else:
            row["view_box"] = svg_view_box(output)
        row["sha256"] = sha256(output)
    except (OSError, subprocess.TimeoutExpired, ValueError, ET.ParseError) as error:
        row.update(status="render_failed", error=str(error))
        return row

    row["status"] = "rendered"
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


def audit_matrix(results, out_dir):
    if __package__:
        from . import shoal_aesthetic_audit as aesthetic
    else:
        import shoal_aesthetic_audit as aesthetic

    for row in results:
        if (
            row["status"] != "rendered" or row["format"] != "svg"
            or row["resource_profile"] != "trusted-native"
        ):
            continue
        try:
            row["audit"] = aesthetic.audit_svg(out_dir / row["output"])
            row["status"] = "audited"
        except Exception as error:
            row.update(status="audit_failed", error=f"{type(error).__name__}: {error}")
    return summarize(results, aesthetic.summarize_reports)


def summarize(results, summarize_reports):
    summary = {"svg": {}, "failures": sum("error" in row for row in results)}
    for font in FONT_MODES:
        rows = [
            row for row in results
            if row["format"] == "svg" and row["resource_profile"] == "trusted-native"
            and row["font_measurement"] == font
        ]
        audits = summarize_reports([row["audit"] for row in rows if "audit" in row])
        summary["svg"][font] = {"attempted": len(rows), **audits}
    for name, rows in (
        ("constrained", [row for row in results if row["resource_profile"] == "constrained"]),
        ("png_2x", [row for row in results if row["format"] == "png"]),
    ):
        summary[name] = {"attempted": len(rows), "rendered": sum(row["status"] == "rendered" for row in rows)}
    return summary


def print_summary(summary, results, report_path):
    for font, audit in summary["svg"].items():
        counts = audit["counts"]
        print(f"{font} SVGs  {audit['files']}/{audit['attempted']} audited, "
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
            parser.error(version.stderr.strip() or f"Unable to query {options.cli} --version")
        renderer = {"path": str(options.cli), "version": version.stdout.strip(),
                    "sha256": sha256(options.cli)}
        options.out_dir.mkdir(parents=True)
    except (OSError, subprocess.TimeoutExpired) as error:
        parser.error(str(error))

    results = render_matrix(options, manifest, selected)
    summary = audit_matrix(results, options.out_dir)
    report = {
        "schema_version": 1, "renderer": renderer, "host": platform.platform(),
        "render_cwd": str(CORPUS), "manifest_sha256": sha256(manifest_path),
        "timeout_seconds": options.timeout, "summary": summary, "results": results,
    }
    report_path = options.out_dir / "report.json"
    report_path.write_text(json.dumps(report, indent=2, sort_keys=True, allow_nan=False) + "\n",
                           encoding="utf-8")
    print_summary(summary, results, report_path)
    if summary["failures"]:
        return 2
    return int(any(audit["counts"]["errors"] for audit in summary["svg"].values()))


if __name__ == "__main__":
    raise SystemExit(main())
