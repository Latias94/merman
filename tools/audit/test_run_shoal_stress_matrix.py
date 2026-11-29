"""Focused tests for the Shoal matrix runner's command and report contracts."""

from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from tools.audit import run_shoal_stress_matrix as matrix


SVG = b'<svg xmlns="http://www.w3.org/2000/svg" viewBox="-8 -8 100 50"/>'
SVG_WITH_INVALID_STYLE = b"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="-8 -8 100 50">
  <g style="stroke:rgb(239; 68; 68)"/>
  <path data-et="edge" data-id="one" d="M0 20 H80" fill="none" stroke="black"/>
</svg>"""
PNG_HEADER = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR" + struct.pack(">II", 200, 100)


class StressMatrixTests(unittest.TestCase):
    def run_matrix(self, *args, budget_failure=False, svg=SVG):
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
            output.write_bytes(PNG_HEADER if output.suffix == ".png" else svg)
            return subprocess.CompletedProcess(command, 0, "", "")

        with tempfile.TemporaryDirectory() as temp:
            out_dir = Path(temp) / "matrix"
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
        self.assertEqual(png["pixel_size"], [200, 100])
        self.assertEqual(png["command"][png["command"].index("--scale") + 1], "2")
        self.assertNotIn("--raster-fit-width", png["command"])
        self.assertNotIn("--raster-fit-height", png["command"])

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


if __name__ == "__main__":
    unittest.main()
