"""Focused tests for the Shoal matrix runner's command and report contracts."""

from contextlib import redirect_stdout
import hashlib
import io
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zlib

from tools.audit import run_shoal_stress_matrix as matrix
from tools.audit import shoal_aesthetic_audit as aesthetic


EMPTY_SVG = b'<svg xmlns="http://www.w3.org/2000/svg" viewBox="-8 -8 100 50"/>'
SVG = b"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="-8 -8 100 50">
  <path data-et="edge" data-id="one" d="M0 20 H80" fill="none" stroke="black"/>
</svg>"""
OFFSCREEN_SVG = SVG.replace(b'<path ', b'<path transform="translate(200 0)" ')
CLIPPED_SVG = b"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="-8 -8 100 50">
  <defs><clipPath id="clip"><rect width="10" height="10"/></clipPath></defs>
  <path data-et="edge" data-id="one" d="M0 20 H80" fill="none" stroke="black" clip-path="url(#clip)"/>
</svg>"""
SVG_WITH_INVALID_STYLE = b"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="-8 -8 100 50">
  <g style="stroke:rgb(239; 68; 68)"/>
  <path data-et="edge" data-id="one" d="M0 20 H80" fill="none" stroke="black"/>
</svg>"""


def png_chunk(kind, data=b""):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


PNG_HEADER = b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 0, 0, 0, 0))
PNG_IDAT = png_chunk(b"IDAT", zlib.compress(b"\x00\x00"))
PNG_IEND = png_chunk(b"IEND")
PNG = PNG_HEADER + PNG_IDAT + PNG_IEND


class StressMatrixTests(unittest.TestCase):
    def run_matrix(self, *args, budget_failure=False, svg=SVG, overrides=None, stderr=""):
        overrides = overrides or {}

        def render(command, _timeout):
            if command[1:] == ["--version"]:
                return subprocess.CompletedProcess(command, 0, "merman-cli test\n", "")
            self.assertEqual(command[1], "render")
            output = Path(command[command.index("--output") + 1])
            if (
                budget_failure and output.name == "S88.svg" and output.parent.name == "deterministic"
                and "constrained" in command
            ):
                return subprocess.CompletedProcess(
                    command, 1, "", "max_layout_work_units actual=125004 maximum=125000"
                )
            relative = output.relative_to(out_dir).as_posix()
            output.write_bytes(overrides.get(relative, PNG if output.suffix == ".png" else svg))
            return subprocess.CompletedProcess(command, 0, "", stderr)

        with tempfile.TemporaryDirectory() as temp:
            out_dir = Path(temp).resolve() / "matrix"
            with patch.object(matrix, "run", side_effect=render), redirect_stdout(io.StringIO()):
                exit_code = matrix.main(["--cli", sys.executable, "--out-dir", str(out_dir), *args])
            return exit_code, json.loads((out_dir / "report.json").read_text(encoding="utf-8"))

    def test_corpus_contains_the_round_six_cases_and_budget_witness(self):
        manifest = json.loads((matrix.CORPUS / "manifest.json").read_text(encoding="utf-8"))
        cases = manifest["cases"]
        stress_cases = {f"S{number}" for number in range(41, 99)} - {"S49", "S65", "S80"}
        stress_cases |= {"S49a", "S49b", "S65a", "S65b", "S80a", "S80b"}
        repros = {"R1", "R1b", "R1c", "R1d", "R2", "R2b", "R3", "R4c", "R5"}
        self.assertEqual(cases.keys(), stress_cases | repros | {"c4_8b_64c"})
        self.assertEqual(set(manifest["constrained"]), {"S64", "S88", "c4_8b_64c"})
        self.assertTrue(all((matrix.CORPUS / case["input"]).is_file() for case in cases.values()))
        for first, second in (("S46", "S84"), ("S49a", "S49b"), ("R2", "R2b")):
            self.assertEqual(cases[first]["input"], cases[second]["input"])
            self.assertNotEqual(cases[first]["args"], cases[second]["args"])

    def test_renders_both_fonts_and_only_selected_pngs(self):
        exit_code, report = self.run_matrix("--case", "S42", "--case", "S49a", "--png")
        self.assertEqual(exit_code, 0)
        rows = {
            (row["case"], row["format"], row["font_measurement"]): row for row in report["results"]
        }
        self.assertEqual(set(rows), {
            ("S42", "svg", "deterministic"), ("S42", "svg", "native"), ("S42", "png", "native"),
            ("S49a", "svg", "deterministic"), ("S49a", "svg", "native"),
        })
        for row in rows.values():
            command = row["command"]
            self.assertEqual(command[command.index("--font-measurement") + 1], row["font_measurement"])
            if row["font_measurement"] == "native":
                self.assertEqual(command[command.index("--font-system") + 1], "on")
        narrow = rows["S42", "svg", "deterministic"]["command"]
        self.assertIn("--fit-width", narrow)
        self.assertEqual(narrow[narrow.index("--width") + 1], "480")
        theme = rows["S49a", "svg", "native"]["command"]
        self.assertTrue((matrix.CORPUS / theme[theme.index("--theme") + 1]).is_file())
        png = rows["S42", "png", "native"]
        self.assertEqual(png["pixel_size"], [1, 1])
        self.assertEqual(png["command"][png["command"].index("--scale") + 1], "2")
        self.assertNotIn("--raster-fit-width", png["command"])
        self.assertNotIn("--raster-fit-height", png["command"])

    def test_incomplete_png_chunks_fail_without_losing_later_rows(self):
        cases = {
            "24-byte header": PNG[:24],
            "missing IDAT": PNG_HEADER + PNG_IEND,
            "truncated IDAT": PNG_HEADER + PNG_IDAT[:-5],
            "missing IEND": PNG_HEADER + PNG_IDAT,
            "truncated IEND": PNG[:-1],
        }
        for name, png in cases.items():
            with self.subTest(name=name):
                exit_code, report = self.run_matrix(
                    "--case", "S42", "--case", "S49a", "--png", overrides={"png-2x/S42.png": png},
                )
                self.assertEqual(exit_code, 2)
                self.assertEqual(report["summary"]["png_2x"], {"attempted": 1, "rendered": 0})
                failed = next(row for row in report["results"] if row["format"] == "png")
                self.assertEqual(failed["status"], "render_failed")
                self.assertIn("PNG", failed["error"])
                self.assertNotIn("pixel_size", failed)
                self.assertEqual(report["results"][-1]["status"], "audited")

    def test_reports_budget_failure_without_losing_other_lanes(self):
        exit_code, report = self.run_matrix("--case", "S88", "--case", "c4_8b_64c", budget_failure=True)
        self.assertEqual(exit_code, 2)
        rows = report["results"]
        self.assertEqual(len(rows), 8)
        failures = [row for row in rows if row["status"] == "render_failed"]
        self.assertEqual(len(failures), 1)
        failure = failures[0]
        self.assertEqual(
            (failure["case"], failure["font_measurement"], failure["resource_profile"]),
            ("S88", "deterministic", "constrained"),
        )
        self.assertIn("max_layout_work_units", failure["error"])
        self.assertNotIn("--resource-limit", failure["command"])
        self.assertEqual(sum("audit" in row for row in rows), 4)

    def test_preserves_audit_issues_and_unmeasured_coverage(self):
        exit_code, report = self.run_matrix("--case", "S87", svg=SVG_WITH_INVALID_STYLE)
        self.assertEqual(exit_code, 1)
        self.assertEqual(report["summary"]["failures"], 0)
        for row in report["results"]:
            audit = row["audit"]
            self.assertIn("MALFORMED_STYLE", {issue["code"] for issue in audit["issues"]})
            lane = report["summary"]["svg"][row["font_measurement"]]
            self.assertEqual((lane["files"], lane["attempted"]), (1, 1))
            self.assertGreater(lane["counts"]["by_rule"]["A08"], 0)
            self.assertEqual(lane["coverage"]["A12"]["status"], "unmeasured")

    def test_constrained_a08_errors_are_reported_and_fail_the_matrix(self):
        svg = SVG_WITH_INVALID_STYLE.replace(
            b'<path ',
            b'<defs><marker id="arrow" markerUnits="userSpaceOnUse" markerWidth="6">'
            b'<path d="M0 0 H1" fill="#11223344" stroke="stroke:red"/></marker></defs>'
            b'<path marker-end="url(#arrow)" stroke-width="5" ',
            1,
        )
        exit_code, report = self.run_matrix(
            "--case", "S88", overrides={"constrained/deterministic/S88.svg": svg},
        )
        self.assertEqual(exit_code, 2)
        rows = report["results"]
        self.assertEqual([row["status"] for row in rows], ["audited", "render_failed", "audited", "rendered"])
        audit = rows[1]["audit"]
        self.assertEqual(audit["counts"]["by_rule"]["A00"], 0)
        self.assertEqual({issue["code"] for issue in audit["issues"] if issue["rule"] == "A08"}, {
            "MALFORMED_STYLE", "HEX8_PAINT", "LEAKED_MARKER_DECLARATION", "MARKER_WIDTH_RATIO",
        })
        self.assertEqual(report["summary"]["constrained"], {"attempted": 2, "rendered": 1})

    def test_missing_visible_shafts_fail_the_matrix(self):
        cases = {
            "missing": (EMPTY_SVG, "NO_VISIBLE_SHAFTS"),
            "clipped": (CLIPPED_SVG, "FULLY_CLIPPED_EDGE"),
            "offscreen": (OFFSCREEN_SVG, "NO_VISIBLE_SHAFTS"),
            "bounds overlap only": (SVG.replace(b"M0 20 H80", b"M80 60 L120 20"), "NO_VISIBLE_SHAFTS"),
            "corner touch only": (SVG.replace(b"M0 20 H80", b"M82 52 L102 32"), "NO_VISIBLE_SHAFTS"),
            "clip leaves only offscreen shaft": (
                CLIPPED_SVG.replace(b'<rect width="10" height="10"/>',
                                    b'<rect x="100" y="10" width="20" height="20"/>')
                .replace(b"M0 20 H80", b"M-20 20 H140"),
                "NO_VISIBLE_SHAFTS",
            ),
        }
        for name, (svg, code) in cases.items():
            with self.subTest(name=name):
                exit_code, report = self.run_matrix(
                    "--case", "S46", overrides={"svg/deterministic/S46.svg": svg},
                )
                self.assertEqual(exit_code, 1)
                failed, control = report["results"]
                self.assertEqual(failed["audit"]["visible_shafts"], 0)
                self.assertEqual(control["audit"]["visible_shafts"], 1)
                self.assertIn(code, {issue["code"] for issue in failed["audit"]["issues"]})
                self.assertEqual(control["audit"]["counts"]["errors"], 0)

    def test_shafts_crossing_the_view_box_are_visible_with_both_endpoints_outside(self):
        svg = SVG.replace(b"M0 20 H80", b"M-20 20 H120")
        exit_code, report = self.run_matrix("--case", "S46", svg=svg)
        self.assertEqual(exit_code, 0)
        self.assertEqual([row["audit"]["visible_shafts"] for row in report["results"]], [1, 1])

    def test_constrained_render_also_requires_a_visible_shaft(self):
        for svg in (CLIPPED_SVG, OFFSCREEN_SVG):
            with self.subTest(svg=svg):
                exit_code, report = self.run_matrix(
                    "--case", "S88", overrides={"constrained/native/S88.svg": svg},
                )
                self.assertEqual(exit_code, 2)
                self.assertEqual(report["summary"]["constrained"], {"attempted": 2, "rendered": 1})
                failed = report["results"][-1]
                self.assertEqual(failed["status"], "render_failed")
                self.assertEqual(failed["audit"]["visible_shafts"], 0)

    def test_applies_byte_limit_before_parsing_and_parses_accepted_svg_once(self):
        oversized = SVG + b" "
        with (
            patch.object(aesthetic, "MAX_BYTES", len(SVG)),
            patch.object(aesthetic.ET, "XMLParser", wraps=aesthetic.ET.XMLParser) as parser,
        ):
            exit_code, report = self.run_matrix("--case", "S88", overrides={
                "svg/deterministic/S88.svg": oversized,
                "constrained/native/S88.svg": oversized,
            })
        self.assertEqual(exit_code, 2)
        self.assertEqual(parser.call_count, 2)
        self.assertEqual([row["status"] for row in report["results"]],
                         ["audit_failed", "rendered", "audited", "audit_failed"])
        for failed in (report["results"][0], report["results"][-1]):
            audit = failed["audit"]
            self.assertEqual(audit["failure"]["code"], "AUDIT_LIMIT")
            self.assertEqual(audit["coverage"]["A01"]["status"], "unmeasured")
        for accepted in report["results"][1:3]:
            self.assertEqual(accepted["sha256"], hashlib.sha256(SVG).hexdigest())
            self.assertEqual(accepted["view_box"], [-8, -8, 100, 50])

    def test_audit_limit_preserves_partial_evidence_and_continues(self):
        svg = SVG_WITH_INVALID_STYLE.replace(
            b"</svg>", b'<g style="stroke:rgb(239; 68; 68)"/></svg>',
        )
        with patch.object(aesthetic, "MAX_ISSUES", 1):
            exit_code, report = self.run_matrix(
                "--case", "S87", overrides={"svg/deterministic/S87.svg": svg},
            )
        self.assertEqual(exit_code, 2)
        failed, control = report["results"]
        self.assertEqual(failed["status"], "audit_failed")
        self.assertEqual(control["status"], "audited")
        audit = failed["audit"]
        self.assertEqual(audit["failure"]["code"], "AUDIT_LIMIT")
        self.assertEqual({issue["code"] for issue in audit["issues"]}, {"AUDIT_LIMIT", "MALFORMED_STYLE"})
        self.assertEqual(audit["coverage"]["A08"]["checks"]["inline_style"]["status"], "partial")
        self.assertEqual(report["summary"]["svg"]["deterministic"]["completed"], 0)

    def test_renderer_diagnostics_have_a_report_size_limit(self):
        exit_code, report = self.run_matrix("--case", "S46", stderr="font diagnostics " * 1024)
        self.assertEqual(exit_code, 0)
        for row in report["results"]:
            self.assertTrue(row["stderr"].startswith("font diagnostics "))
            self.assertLessEqual(len(row["stderr"]), 4096)


if __name__ == "__main__":
    unittest.main()
