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
CONTINUITY = {"before": "S80a", "after": "S80b", "count_before": 48, "count_after": 49, "max_change": 0.25}


def scene_svg(count, width=100, height=50):
    decoys = b'<defs><g data-et="node"/></defs><foreignObject><g data-et="node"/></foreignObject>'
    nodes = b'<g data-et="node"/>' * count
    return SVG.replace(b"100 50", f"{width} {height}".encode()).replace(b"</svg>", decoys + nodes + b"</svg>")


def png_chunk(kind, data=b""):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


PNG_HEADER = b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 0, 0, 0, 0))
PNG_IDAT = png_chunk(b"IDAT", zlib.compress(b"\x00\x00"))
PNG_IEND = png_chunk(b"IEND")
PNG = PNG_HEADER + PNG_IDAT + PNG_IEND


class StressMatrixTests(unittest.TestCase):
    def run_matrix(self, *args, svg=SVG, overrides=None, failures=None, stderr="",
                   case_metadata=None, size_continuity=()):
        overrides = overrides or {}
        failures = failures or {}
        corpus_manifest = json.loads((matrix.CORPUS / "manifest.json").read_text(encoding="utf-8"))
        manifest = {key: corpus_manifest[key] for key in ("constrained", "png_2x")}
        manifest["cases"] = {
            case_id: {**{key: value for key, value in case.items() if key not in {"audit", "required_coverage"}},
                      **(case_metadata or {}).get(case_id, {})}
            for case_id, case in corpus_manifest["cases"].items()
        }
        manifest["size_continuity"] = list(size_continuity)

        def render(command, _timeout):
            if command[1:] == ["--version"]:
                return subprocess.CompletedProcess(command, 0, "merman-cli test\n", "")
            self.assertEqual(command[1], "render")
            output = Path(command[command.index("--output") + 1])
            relative = output.relative_to(out_dir).as_posix()
            if relative in failures:
                return subprocess.CompletedProcess(command, 1, "", failures[relative])
            output.write_bytes(overrides.get(relative, PNG if output.suffix == ".png" else svg))
            return subprocess.CompletedProcess(command, 0, "", stderr)

        with tempfile.TemporaryDirectory() as temp:
            out_dir = Path(temp).resolve() / "matrix"
            (out_dir.parent / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
            with (
                patch.object(matrix, "CORPUS", out_dir.parent),
                patch.object(matrix, "run", side_effect=render),
                redirect_stdout(io.StringIO()),
            ):
                exit_code = matrix.main(["--cli", sys.executable, "--out-dir", str(out_dir), *args])
            return exit_code, json.loads((out_dir / "report.json").read_text(encoding="utf-8"))

    def test_corpus_contains_the_fixed_cases_and_budget_witnesses(self):
        manifest = json.loads((matrix.CORPUS / "manifest.json").read_text(encoding="utf-8"))
        cases = manifest["cases"]
        stress_cases = {f"S{number}" for number in range(41, 99)} - {"S49", "S65", "S80"}
        stress_cases |= {"S49a", "S49b", "S65a", "S65b", "S80a", "S80b"}
        stress_cases |= {
            "S101", "S102", "S104", "S105", "S106", "S107", "S108", "S109",
            "S111", "S112", "S114", "S115", "S116", "S117", "S118",
        }
        repros = {"R1", "R1b", "R1c", "R1d", "R2", "R2b", "R3", "R4c", "R5"}
        geometry_witnesses = {f"G{number:02}" for number in range(1, 15)} | {
            "G15a", "G15b", "G15c", "G16_base", "G16_edit",
        }
        budgets = {"P01", "P09", "P09b", "P10", "c4_8b_64c"}
        self.assertEqual(cases.keys(), stress_cases | repros | geometry_witnesses | budgets)
        self.assertEqual(
            set(manifest["constrained"]),
            {"S43", "S64", "S65b", "S68", "S71", "S88", "S90", "S96", "S105"} | budgets,
        )
        self.assertTrue(all((matrix.CORPUS / case["input"]).is_file() for case in cases.values()))
        for first, second in (("S46", "S84"), ("S49a", "S49b"), ("R2", "R2b")):
            self.assertEqual(cases[first]["input"], cases[second]["input"])
            self.assertNotEqual(cases[first]["args"], cases[second]["args"])
        hard_widths = {
            case_id: case["args"][case["args"].index("--width") + 1]
            for case_id, case in cases.items()
            if "--fit-width" in case["args"] and not case.get("fit_width_best_effort")
        }
        self.assertEqual(hard_widths, {
            "S41": "420", "S42": "480", "S44": "420", "S92": "420", "S106": "500", "S117": "420",
            "G05": "420", "G13": "420",
        })

    def test_corpus_requires_stadium_coverage_for_all_witnesses(self):
        cases = json.loads((matrix.CORPUS / "manifest.json").read_text(encoding="utf-8"))["cases"]
        for case_id, stadiums in (("S46", ["Hub", "Sink"]), ("S51", ["S1"]),
                                  ("S84", ["Hub", "Sink"]), ("S90", ["C"])):
            with self.subTest(case=case_id):
                case = cases[case_id]
                self.assertEqual(case["audit"]["stadiums"], stadiums)
                for check in ("stadium_height", "stadium_proportion"):
                    self.assertEqual(case["required_coverage"][check], len(stadiums))
        self.assertEqual(cases["S61"]["required_coverage"],
                         {"stadium_height": 1, "stadium_proportion": 1})

    def test_explicit_layout_work_ceiling_checks_equivalence_separately(self):
        exit_code, report = self.run_matrix(
            "--case", "S118", "--font-measurement", "deterministic",
            case_metadata={"S118": {"max_layout_work_units": 315000}},
        )
        self.assertEqual(exit_code, 0)
        reference, bound = report["results"]
        self.assertEqual(bound["output"], "layout-work/deterministic/S118.svg")
        self.assertEqual(bound["resource_profile"], "constrained")
        self.assertEqual(bound["sha256"], reference["sha256"])
        self.assertEqual(bound["command"][-2:], ["--resource-limit", f"max_layout_work_units={bound['max_layout_work_units']}"])
        self.assertEqual(report["summary"]["constrained"], {"attempted": 0, "rendered": 0})
        self.assertEqual(report["summary"]["layout_work"], {"attempted": 1, "rendered": 1})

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

    def test_deterministic_filter_replays_the_complete_svg_corpus(self):
        manifest = json.loads((matrix.CORPUS / "manifest.json").read_text(encoding="utf-8"))
        cases = len(manifest["cases"])
        constrained = len(manifest["constrained"])
        explicit = sum("max_layout_work_units" in case for case in manifest["cases"].values())
        exit_code, report = self.run_matrix("--font-measurement", "deterministic")
        self.assertEqual(exit_code, 0)
        self.assertEqual(set(report["summary"]["svg"]), {"deterministic"})
        self.assertEqual(report["summary"]["svg"]["deterministic"]["completed"], cases)
        self.assertEqual(report["summary"]["constrained"],
                         {"attempted": constrained, "rendered": constrained})
        self.assertEqual(report["summary"]["layout_work"], {"attempted": explicit, "rendered": explicit})
        self.assertEqual(len(report["results"]), cases + constrained + explicit)
        for row in report["results"]:
            self.assertEqual(row["font_measurement"], "deterministic")
            self.assertNotIn("--font-system", row["command"])

    def test_svg_font_filter_preserves_the_explicit_native_png_sample(self):
        for font in ("deterministic", "native"):
            with self.subTest(font=font):
                exit_code, report = self.run_matrix("--font-measurement", font, "--case", "S42", "--png")
                self.assertEqual(exit_code, 0)
                self.assertEqual(
                    [(row["format"], row["font_measurement"]) for row in report["results"]],
                    [("svg", font), ("png", "native")],
                )

    def test_fit_width_checks_the_svg_view_box_and_reports_best_effort_overflow(self):
        exit_code, report = self.run_matrix(
            "--font-measurement", "deterministic", "--case", "S44", "--case", "S92", "--case", "S43",
            overrides={
                "svg/deterministic/S44.svg": SVG.replace(b"100 50", b"420 50"),
                "svg/deterministic/S92.svg": SVG.replace(b"100 50", b'421 50" width="420'),
                "svg/deterministic/S43.svg": SVG.replace(b"100 50", b"1500 50"),
                "constrained/deterministic/S43.svg": SVG.replace(b"100 50", b"1500 50"),
            },
        )
        self.assertEqual(exit_code, 2)
        rows = {row["case"]: row for row in report["results"]
                if row["resource_profile"] == "trusted-native"}
        self.assertEqual(rows["S44"]["status"], "audited")
        self.assertEqual(rows["S44"]["fit_width"], {
            "requested_width": 420, "actual_width": 420, "overflowed": False, "required": True,
        })
        self.assertEqual(rows["S92"]["status"], "render_failed")
        self.assertIn("viewBox width 421", rows["S92"]["error"])
        self.assertEqual(rows["S92"]["audit"]["counts"]["errors"], 0)
        self.assertEqual(rows["S43"]["status"], "audited")
        self.assertEqual(rows["S43"]["fit_width"], {
            "requested_width": 500, "actual_width": 1500, "overflowed": True, "required": False,
        })

    def test_constrained_compares_bytes_to_the_trusted_native_svg_of_the_same_font(self):
        native = SVG + b"\n<!-- native geometry -->"
        different = SVG + b"\n<!-- different output with the same viewBox -->"
        exit_code, report = self.run_matrix("--case", "S88", overrides={
            "svg/native/S88.svg": native,
            "constrained/native/S88.svg": native,
            "constrained/deterministic/S88.svg": different,
        })
        self.assertEqual(exit_code, 2)
        reference, failed, native_reference, native_candidate = report["results"]
        self.assertEqual(failed["status"], "render_failed")
        self.assertIn("differs from trusted-native", failed["error"])
        self.assertEqual(failed["view_box"], reference["view_box"])
        self.assertEqual(failed["trusted_native_sha256"], reference["sha256"])
        self.assertEqual(native_candidate["status"], "rendered")
        self.assertEqual(native_candidate["trusted_native_sha256"], native_reference["sha256"])
        self.assertEqual(report["summary"]["constrained"], {"attempted": 2, "rendered": 1})

    def test_constrained_keeps_the_svg_and_fails_when_the_reference_fails(self):
        exit_code, report = self.run_matrix("--case", "S88", failures={
            "svg/deterministic/S88.svg": "failed to render reference",
        })
        self.assertEqual(exit_code, 2)
        reference, candidate, native_reference, native_candidate = report["results"]
        self.assertEqual(reference["error"], "failed to render reference")
        self.assertEqual(candidate["status"], "render_failed")
        self.assertIn("trusted-native", candidate["error"])
        self.assertEqual(candidate["sha256"], hashlib.sha256(SVG).hexdigest())
        self.assertEqual(native_reference["status"], "audited")
        self.assertEqual(native_candidate["status"], "rendered")

    def test_trusted_svg_receives_case_witnesses_and_requires_coverage_per_row(self):
        witnesses = {"stadiums": []}
        with patch.object(aesthetic, "audit_tree", wraps=aesthetic.audit_tree) as audit_tree:
            exit_code, report = self.run_matrix("--case", "S88", case_metadata={
                "S88": {"audit": witnesses, "required_coverage": {"paint_attributes": 3}},
            }, overrides={
                f"{directory}/deterministic/S88.svg": SVG.replace(b"</svg>", b'<g fill="none"/></svg>')
                for directory in ("svg", "constrained")
            })
        self.assertEqual(exit_code, 1)
        observed_witnesses = [
            (call.args[0].parent.parent.name, call.args[0].parent.name, call.kwargs.get("witnesses"))
            for call in audit_tree.call_args_list
        ]
        self.assertCountEqual(
            observed_witnesses,
            [
                ("svg", "deterministic", witnesses),
                ("constrained", "deterministic", None),
                ("svg", "native", witnesses),
                ("constrained", "native", None),
            ],
        )
        deterministic, _, native, _ = report["results"]
        self.assertEqual(deterministic["audit"]["counts"]["errors"], 0)
        self.assertEqual(native["audit"]["counts"]["errors"], 1)
        issue = native["audit"]["issues"][0]
        self.assertEqual((issue["rule"], issue["code"]), ("A08", "INSUFFICIENT_COVERAGE"))
        self.assertEqual(issue["measurements"], {"check": "paint_attributes", "evaluated": 2, "minimum": 3})
        self.assertEqual(report["summary"]["svg"]["native"]["counts"]["errors"], 1)

    def test_size_continuity_measures_a_pair_once_per_font_and_fails_a_height_jump(self):
        exit_code, report = self.run_matrix("--case", "S80a", "--case", "S80b", size_continuity=[CONTINUITY],
                                          overrides={
            "svg/deterministic/S80a.svg": scene_svg(48),
            "svg/deterministic/S80b.svg": scene_svg(49, width=125),
            "svg/native/S80a.svg": scene_svg(48, width=200, height=80),
            "svg/native/S80b.svg": scene_svg(49, width=190, height=101),
        })
        self.assertEqual(exit_code, 1)
        rows = {(row["case"], row["font_measurement"]): row for row in report["results"]}
        for font in ("deterministic", "native"):
            before, after = (rows[case, font] for case in ("S80a", "S80b"))
            self.assertEqual((before["scene_node_count"], after["scene_node_count"]), (48, 49))
            self.assertEqual(after["audit"]["coverage"]["A12"]["checks"]["size_continuity"]["evaluated"], 1)
            coverage = report["summary"]["svg"][font]["coverage"]["A12"]["checks"]["size_continuity"]
            self.assertEqual((coverage["evaluated"], coverage["skipped"]), (1, 0))
        self.assertEqual(rows["S80b", "deterministic"]["size_continuity"][0]["status"], "passed")
        native_after = rows["S80b", "native"]
        self.assertEqual(native_after["size_continuity"][0]["height_change"], 0.2625)
        self.assertIn("SIZE_CONTINUITY_CHANGE", {issue["code"] for issue in native_after["audit"]["issues"]})

    def test_size_continuity_rejects_the_wrong_scene_node_increment(self):
        exit_code, report = self.run_matrix(
            "--case", "S80a", "--case", "S80b", "--font-measurement", "deterministic",
            size_continuity=[CONTINUITY], svg=scene_svg(48),
        )
        self.assertEqual(exit_code, 1)
        after = report["results"][-1]
        self.assertEqual(after["size_continuity"][0]["count_after"], 48)
        self.assertIn("SIZE_CONTINUITY_NODE_COUNT", {issue["code"] for issue in after["audit"]["issues"]})

    def test_size_continuity_reports_a_filtered_or_failed_partner(self):
        for args, failures, expected_exit, reason in (
            ((), {}, 0, "Case S80b was excluded by --case"),
            (("--case", "S80b"), {"svg/deterministic/S80b.svg": "failed to render"},
             2, "Case S80b has no parsed trusted-native SVG"),
        ):
            with self.subTest(reason=reason):
                exit_code, report = self.run_matrix(
                    "--case", "S80a", "--font-measurement", "deterministic", *args,
                    size_continuity=[CONTINUITY], svg=scene_svg(48), failures=failures,
                )
                self.assertEqual(exit_code, expected_exit)
                evidence = report["results"][0]["size_continuity"][0]
                self.assertEqual((evidence["status"], evidence["reason"]), ("skipped", reason))
                coverage = report["summary"]["svg"]["deterministic"]["coverage"]["A12"]["checks"]["size_continuity"]
                self.assertEqual(coverage, {"evaluated": 0, "skipped": 1, "status": "unmeasured", "reasons": {reason: 1}})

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
        exit_code, report = self.run_matrix("--case", "S88", "--case", "c4_8b_64c", failures={
            "constrained/deterministic/S88.svg": "max_layout_work_units actual=125004 maximum=125000",
        })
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
            self.assertEqual(lane["coverage"], audit["coverage"])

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
                         ["audit_failed", "render_failed", "audited", "audit_failed"])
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

    def test_parallel_workers_preserve_manifest_order_and_summary(self):
        serial_exit, serial = self.run_matrix("--font-measurement", "deterministic", "--jobs", "1")
        parallel_exit, parallel = self.run_matrix("--font-measurement", "deterministic", "--jobs", "4")
        self.assertEqual((serial_exit, parallel_exit), (0, 0))
        self.assertEqual(parallel["summary"], serial["summary"])
        self.assertEqual(
            [(row["case"], row["resource_profile"], row["output"], row["status"]) for row in parallel["results"]],
            [(row["case"], row["resource_profile"], row["output"], row["status"]) for row in serial["results"]],
        )


if __name__ == "__main__":
    unittest.main()
