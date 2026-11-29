import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from xml.sax.saxutils import quoteattr

from tools.audit.shoal_aesthetic_audit import audit_svg, summarize_reports


SCRIPT = Path(__file__).with_name("shoal_aesthetic_audit.py")


def edge(name, path, attributes=""):
    return (f'<path data-et="edge" data-id="{name}" stroke="black" fill="none" '
            f'd={quoteattr(path)} {attributes}/>')


def label(name="caption", x=30, y=10, backing=""):
    return (f'<g class="edgeLabel" transform="translate({x} {y})">'
            f'<g class="label" data-id="{name}">{backing}'
            '<foreignObject width="40" height="20"><div xmlns="http://www.w3.org/1999/xhtml">'
            'caption</div></foreignObject></g></g>')


def clip(path, rule="evenodd", attributes=""):
    return (f'<defs><clipPath id="cl" {attributes}><path clip-rule="{rule}" '
            f'd={quoteattr(path)}/></clipPath></defs>')


FRAME = "M-20 -20 H120 V80 H-20 Z"
HOLE = "M25 5 H75 V35 H25 Z"


class AuditTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = Path(directory.name)

    def write(self, body, name="diagram.svg", attributes=""):
        path = self.directory / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f'<svg xmlns="http://www.w3.org/2000/svg" {attributes}>{body}</svg>',
                        encoding="utf-8")
        return path

    def audit(self, body, attributes=""):
        return audit_svg(self.write(body, attributes=attributes))

    def codes(self, body, attributes=""):
        return {issue["code"] for issue in self.audit(body, attributes)["issues"]}

    def test_parallel_tracks_use_final_paths_and_composed_transforms(self):
        one = edge("one", "m0,0 c30,0 60,0 100,0", 'data-points="ignored"')
        for vertical in (2, 10):
            with self.subTest(vertical=vertical):
                two = ('<g transform="translate(0 4) scale(2)">'
                       + edge("two", "M0 0 H50", f'transform="matrix(1 0 0 1 0 {(vertical - 4) / 2})"')
                       + '</g>')
                self.assertEqual("PARALLEL_TRACKS" in self.codes(one + two), vertical == 2)

    def test_parallel_tracks_account_for_width_and_visible_gaps(self):
        one = edge("one", "M0 0 H100", 'stroke-width="8"')
        self.assertIn("PARALLEL_TRACKS", self.codes(one + edge("two", "M0 8 H100", 'stroke-width="8"')))
        disjoint = clip("M0 -1 H11 V5 H0 Z M89 -1 H100 V5 H89 Z")
        self.assertNotIn("PARALLEL_TRACKS", self.codes(
            disjoint + one + edge("two", "M0 2 H100", 'clip-path="url(#cl)"')))

    def test_long_dash_gaps_do_not_create_a_parallel_track_witness(self):
        report = self.audit(edge("one", "M0 0 H100") + edge(
            "two", "M0 2 H100", 'style="stroke-dasharray: 1 99"'))
        self.assertEqual(report["counts"]["by_rule"]["A01"], 0)
        self.assertEqual(report["coverage"]["A01"]["status"], "unmeasured")

    def test_shared_port_fanout_is_excluded_without_hiding_interior_overlap(self):
        ends = 'data-source="source" data-target="one"'
        one = edge("one", "M0 0 H100", ends)
        ends = 'data-source="source" data-target="two"'
        for far in (False, True):
            route = "M0 0 V2 H60 V40" if far else "M0 0 V2 H16 V40"
            self.assertEqual("PARALLEL_TRACKS" in self.codes(one + edge("two", route, ends)), far)

    def test_rounded_corner_requires_real_orthogonal_arms(self):
        sharp = edge("sharp", "M0 0 H40 V40")
        for radius in (10, 20):
            for curve in (f'A{radius} {radius} 0 0 1 {40 + radius} {radius}',
                          f'Q{40 + radius} 0 {40 + radius} {radius}'):
                with self.subTest(curve=curve):
                    smooth = edge("rounded", f"M0 0 H40 {curve} V40", 'transform="translate(150 0)"')
                    self.assertEqual("MIXED_CORNERS" in self.codes(sharp + smooth), radius == 20)

    def test_hidden_or_marker_only_paths_do_not_count_as_shafts(self):
        caption = label()
        for attributes in ('stroke-opacity="0"', 'stroke-width="0"', 'visibility="hidden"', 'style="opacity:0"'):
            with self.subTest(attributes=attributes):
                self.assertNotIn("EDGE_THROUGH_LABEL", self.codes(edge("edge", "M0 20 H100", attributes) + caption))
        self.assertNotIn("EDGE_THROUGH_LABEL", self.codes(
            '<g style="display:none">' + edge("edge", "M0 20 H100") + '</g>' + caption))
        self.assertNotIn("EDGE_THROUGH_LABEL", self.codes(
            '<style>.edge-thickness-invisible{stroke-width:0}</style>'
            + edge("edge", "M0 20 H100", 'class="edge-thickness-invisible"') + caption))

    def test_uncovered_curve_including_the_labels_own_edge(self):
        for path in ("M0 20 C35 25 65 15 100 20", "M0 20 Q25 35 50 20 T100 20",
                     "M0 20 C15 20 35 0 50 20 S85 20 100 20", "M0 25 A50 5 0 01100 25"):
            with self.subTest(path=path):
                self.assertIn("EDGE_THROUGH_LABEL", self.codes(edge("same", path) + label("same")))

    def test_nested_clip_transforms_fill_rules_and_partial_holes(self):
        shaft = ('<g transform="translate(100 0)" clip-path="url(#cl)">'
                 + edge("edge", "M0 20 H100") + '</g>')
        caption = label(x=130)
        for region, rule, hit in ((HOLE, "evenodd", False), (HOLE, "nonzero", True),
                                   ("M25 5 V35 H75 V5 Z", "nonzero", False),
                                   ("M25 5 H57 V35 H25 Z", "evenodd", True),
                                   ("M25 5 H75 V15 H25 Z", "evenodd", True)):
            with self.subTest(region=region, rule=rule):
                self.assertEqual("EDGE_THROUGH_LABEL" in self.codes(clip(FRAME + region, rule) + shaft + caption), hit)

    def test_clipping_children_are_unioned_and_unsupported_clip_has_coverage(self):
        shaft = edge("edge", "M0 20 H100", 'clip-path="url(#cl)"')
        clip_group = ('<defs><clipPath id="cl" transform="translate(10 0)"><g transform="scale(2)">'
                      f'<path d="{FRAME}{HOLE}" clip-rule="evenodd"/></g>'
                      '<rect x="30" y="15" width="45" height="10"/></clipPath></defs>')
        self.assertIn("EDGE_THROUGH_LABEL", self.codes(clip_group + shaft + label()))
        report = self.audit(clip(FRAME, attributes='clipPathUnits="objectBoundingBox"') + shaft + label())
        self.assertEqual(report["coverage"]["A03"]["checks"]["edge_through_label"]["status"], "unmeasured")
        self.assertEqual(report["counts"]["by_rule"]["A03"], 0)

    def test_tile_seam_in_evenodd_cutout_is_not_a_visible_track(self):
        tiles = "M25 5 H50 V35 H25 Z M50 5 H75 V35 H50 Z"
        shaft = edge("edge", "M50 0 V70", 'clip-path="url(#cl)"')
        self.assertNotIn("EDGE_THROUGH_LABEL", self.codes(clip(FRAME + tiles) + shaft + label()))

    def test_c4_measured_host_clip_exposes_a_foreign_shaft(self):
        host = edge("caption", "M0 20 H100", 'clip-path="url(#cl)"')
        foreign = edge("foreign", "M50 0 V60")
        caption = ('<g class="edgeLabel"><g class="label" data-id="caption" '
                   'transform="translate(50 20)"><text>Measured caption</text></g></g>')
        report = self.audit(clip(FRAME + HOLE) + host + foreign + caption, 'aria-roledescription="c4"')
        hits = [i["elements"] for i in report["issues"] if i["code"] == "EDGE_THROUGH_LABEL"]
        self.assertEqual(hits, [["foreign", "caption"]])
        self.assertEqual(report["coverage"]["A03"]["checks"]["edge_through_label"]["status"], "partial")

    def test_only_later_opaque_geometry_covers_path(self):
        shaft = edge("edge", "M0 20 H100")
        for opacity in ("1", ".88"):
            plate = f'<rect width="40" height="20" fill="white" fill-opacity="{opacity}"/>'
            with self.subTest(opacity=opacity):
                self.assertEqual("EDGE_THROUGH_LABEL" in self.codes(shaft + label(backing=plate)), opacity != "1")
                self.assertIn("EDGE_THROUGH_LABEL", self.codes(label(backing=plate) + shaft))
        css = '<style>#graph .edgeLabel rect{opacity:.5;fill:white}</style>'
        self.assertIn("EDGE_THROUGH_LABEL", self.codes(
            css + shaft + label(backing='<rect width="40" height="20"/>'), 'id="graph"'))

    def test_painted_theme_plate_before_caption_covers_the_visible_shaft(self):
        svg = ('<style>#graph .edgeLabel rect{opacity:.5;fill:#00000000}</style>'
               + edge("same", "M0 20 H100"))
        caption = label("same", backing='<rect width="40" height="20" class="background"/>')
        plate = ('<rect class="merman-edge-label-background" x="27" y="8" width="46" height="24" '
                 'rx="4" fill="#F8FAFC"/>')
        self.assertNotIn("EDGE_THROUGH_LABEL", self.codes(svg + plate + caption, 'id="graph"'))
        self.assertIn("EDGE_THROUGH_LABEL", self.codes(svg + plate.replace('rx="4"', 'rx="4" opacity=".88"')
                                                       + caption, 'id="graph"'))
        self.assertIn("EDGE_THROUGH_LABEL", self.codes(svg + plate.replace('width="46"', 'width="21"')
                                                       + caption, 'id="graph"'))

    def test_independent_terminal_and_node_label_boxes(self):
        text_box = '<foreignObject width="8" height="8">many</foreignObject>'
        terminals = ('<g class="edgeTerminals">'
                     f'<g class="label" transform="translate(0 0)">{text_box}</g>'
                     f'<g class="label" transform="translate(60 0)">{text_box}</g></g>')
        self.assertNotIn("LABEL_OVERLAP", self.codes(terminals + label(x=12, y=0)))
        self.assertIn("LABEL_OVERLAP", self.codes(terminals + label(x=44, y=0)))
        self.assertIn("LABEL_ON_NODE_TEXT", self.codes(
            '<g class="node" transform="translate(45 4)"><g class="label">'
            + text_box + '</g></g>' + label(x=44, y=0)))

    def test_continuous_visible_backtracks_hairpins_and_self_crossings(self):
        endpoints = 'data-source="one" data-target="two"'
        for path, code in (("M0 0 H100 H40", "BACKTRACK"), ("M0 0 H50 V6 H8", "HAIRPIN"),
                           ("M0 0 L40 40 H0 L40 0", "SELF_INTERSECTION")):
            with self.subTest(path=path):
                self.assertIn(code, self.codes(edge("edge", path, endpoints)))
        clipped = clip("M-1 -1 H80 V10 H-1 Z")
        self.assertNotIn("BACKTRACK", self.codes(
            clipped + edge("edge", "M0 0 H100 H40", 'clip-path="url(#cl)"')))

    def test_solid_node_intersection_uses_contours_and_endpoint_identity(self):
        body = '<g class="node" data-id="node" transform="translate(50 20)"><circle r="10" fill="gray"/></g>'
        for target, y, hit in (("target", 20, True), ("node", 20, False), ("target", 30, False)):
            with self.subTest(target=target, y=y):
                shaft = edge("edge", f"M0 {y} H100", f'data-source="source" data-target="{target}"')
                self.assertEqual("EDGE_THROUGH_NODE" in self.codes(shaft + body), hit)

    def test_labeled_loop_length_and_junction_size(self):
        endpoints = 'data-source="same" data-target="same"'
        for length in (8, 18):
            self.assertEqual("SHORT_LABELED_LOOP" in self.codes(
                edge("loop", f"M0 0 H{length}", endpoints) + label("loop")), length < 16)
        for width in (56, 57):
            junction = (f'<g class="architecture-junction" transform="rotate(35)">'
                        f'<g><rect width="{width}" height="14"/></g></g>')
            self.assertEqual("OVERSIZED_JUNCTION" in self.codes(junction), width > 56)

    def test_style_paint_and_both_ends_of_thick_marker_range(self):
        for width in (6, 7, 30, 31):
            marker = f'<marker id="marker" markerUnits="userSpaceOnUse" markerWidth="{width}"/>'
            shaft = edge("edge", "M0 0 H100", 'marker-start="url(#marker)" style="stroke-width:5px"')
            self.assertEqual("MARKER_WIDTH_RATIO" in self.codes(marker + shaft), width in (6, 31))
        bad = ('<marker id="marker"><path fill="#11223344" stroke="stroke:red" d="M0 0 H5"/></marker>'
               + edge("edge", "M0 0 H100", 'style="stroke:rgb(239; 68; 68)"'))
        self.assertTrue({"MALFORMED_STYLE", "HEX8_PAINT", "LEAKED_MARKER_DECLARATION"} <= self.codes(bad))
        good = '<g style=\'font-family: "rgb(A;B)"; fill:rgb(239, 68, 68); filter:url("data:x;y")\'/>'
        self.assertNotIn("MALFORMED_STYLE", self.codes(good))

    def test_visible_hatching_uses_all_backing_paths(self):
        backing = ('<path class="merman-rough-backing" d="M0 0 H20 V20 H0 Z"/>'
                   '<path class="merman-rough-backing" d="M20 0 H40 V20 H20 Z"/>')
        hatch = ('<path d="M10 10 L45 15" fill="none" stroke="black" stroke-dasharray="0 0" '
                 'style="stroke-opacity:.15"/>')
        node = '<g class="rough-node" data-look="handDrawn">'
        self.assertIn("HATCH_OUTSIDE_BACKING", self.codes(node + backing + hatch + '</g>'))
        self.assertNotIn("HATCH_OUTSIDE_BACKING", self.codes(
            node + backing + hatch.replace('L45', 'L41') + '</g>'))
        self.assertNotIn("HATCH_OUTSIDE_BACKING", self.codes(
            clip("M0 0 H40 V20 H0 Z") + node + backing
            + '<g clip-path="url(#cl)">' + hatch + '</g></g>'))

    def test_shadow_missing_requires_a_material_witness(self):
        first = '<g class="node" id="first"><rect width="30" height="20"/></g>'
        second = '<g class="node" id="second" transform="translate(100 0)"><circle r="10"/></g>'
        shadow = ('<g data-merman-theme-depth="node" transform="translate(3 2)">'
                  '<path d="M0 0 H30 V20 H0 Z" fill="black" fill-opacity=".2"/></g>')
        self.assertNotIn("MISSING_NODE_SHADOW", self.codes(first + second))
        issues = self.audit(shadow + first + second)["issues"]
        self.assertEqual([issue["elements"] for issue in issues if issue["code"] == "MISSING_NODE_SHADOW"], [["second"]])

    def test_shadow_does_not_require_state_pseudostates_and_usecase_actors(self):
        main = ('<g class="node statediagram-state" id="first"><rect width="30" height="20"/>'
                '<g class="label"><text>Named state</text></g></g>')
        shadow = ('<g data-merman-theme-depth="node" transform="translate(3 2)">'
                  '<path d="M0 0 H30 V20 H0 Z" fill="black" fill-opacity=".2"/></g>')
        special = ('<g class="node statediagram-state" id="choice" transform="translate(100 0)">'
                   '<path d="M0 10 L10 0 L20 10 L10 20 Z"/></g>'
                   '<g class="node statediagram-note" id="note"><rect width="8" height="8"/></g>')
        self.assertNotIn("MISSING_NODE_SHADOW", self.codes(shadow + main + special,
                                                         'aria-roledescription="stateDiagram"'))
        actor = ('<g class="node usecase-actor" id="actor" transform="translate(100 0)">'
                 '<g class="usecase-actor-glyph"><circle r="10"/></g></g>')
        self.assertNotIn("MISSING_NODE_SHADOW", self.codes(shadow + main + actor,
                                                         'aria-roledescription="usecase"'))

    def test_unmeasured_is_not_reported_as_clean_coverage(self):
        native_text = '<g class="edgeLabel"><text x="40" y="20">plain text</text></g>'
        report = self.audit(edge("edge", "M0 20 H100") + native_text)
        self.assertEqual(report["counts"]["errors"], 0)
        self.assertEqual(report["coverage"]["A03"]["status"], "unmeasured")
        self.assertEqual(report["coverage"]["A12"]["status"], "unmeasured")
        self.assertIn("reasons", report["coverage"]["A03"]["checks"]["edge_through_label"])
        summary = summarize_reports([report, self.audit(edge("edge", "M0 20 H100") + label())])
        self.assertEqual(summary["files"], 2)
        self.assertEqual(summary["counts"]["by_rule"]["A03"], 1)
        self.assertEqual(summary["coverage"]["A03"]["status"], "partial")

    def test_malformed_geometry_does_not_abort_other_checks(self):
        report = self.audit(edge("bad", "Z") + edge("nonfinite", "M0 0 L1e999 0")
                            + edge("good", "M0 20 H100") + label())
        self.assertEqual(report["counts"]["by_rule"]["A00"], 2)
        self.assertEqual(report["counts"]["by_rule"]["A03"], 1)

    def test_cli_directory_json_and_exit_codes(self):
        pass_path = self.write(edge("edge", "M0 0 H100"), "pass.svg")
        self.write(edge("edge", "M0 20 H100") + label(), "nested/fail.svg")
        (self.directory / "broken.svg").write_text("<svg>", encoding="utf-8")
        output = self.directory / "report.json"
        result = subprocess.run([sys.executable, "-B", str(SCRIPT), str(self.directory), str(pass_path),
                                 "--json-out", str(output)], capture_output=True, text=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("A03", result.stdout)
        report = json.loads(output.read_text(encoding="utf-8"))
        self.assertEqual(report["summary"]["files"], 3)
        self.assertEqual(report["summary"]["counts"]["errors"], 2)
        result = subprocess.run([sys.executable, "-B", str(SCRIPT), str(pass_path), "--json-out", "-"],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["summary"]["counts"]["errors"], 0)


if __name__ == "__main__":
    unittest.main()
