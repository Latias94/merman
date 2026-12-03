import base64
import builtins
from contextlib import redirect_stderr, redirect_stdout
import io
import json
import math
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from xml.sax.saxutils import quoteattr

from tools.audit import shoal_aesthetic_audit as aesthetic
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


def node_rect(name, x, y, width, height, attributes=""):
    return (f'<g class="node" data-id="{name}"><rect x="{x}" y="{y}" '
            f'width="{width}" height="{height}" {attributes}/></g>')


def html_text(x, y, width, height, attributes=""):
    return (f'<foreignObject x="{x}" y="{y}" width="{width}" height="{height}" {attributes}>'
            '<div xmlns="http://www.w3.org/1999/xhtml">caption</div></foreignObject>')


def route_points(*points):
    encoded = base64.b64encode(json.dumps([{"x": x, "y": y} for x, y in points]).encode()).decode()
    return f'data-points="{encoded}"'


def arrow_marker(attributes="", drawing='<path d="M0 0 L10 5 L0 10 Z"/>'):
    return f'<defs><marker id="arrow" {attributes}>{drawing}</marker></defs>'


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

    def test_a17_measures_node_title_and_edge_colors_from_the_cascade(self):
        body = ('<style>:root{--Paper:#fff;--shadow:rgb(133 133 133);background:var(--Paper);}'
                '#diagram .cluster-label text{fill:hsl(0 0% 68%);}</style>'
                '<g class="node" data-id="node"><rect width="90" height="40" fill="var(--Paper)"/>'
                '<text x="10" y="24" fill="var(--shadow)">Node</text></g>'
                '<g data-et="cluster" data-id="group"><rect x="120" width="100" height="60" fill="white"/>'
                '<g class="cluster-label" id="title"><text x="135" y="28">Title</text></g></g>'
                '<path class="flowchart-link" data-id="pale-edge" stroke="rgba(255, 255, 255, 90%)" '
                'fill="none" d="M15 85 H190"/>')
        report = self.audit(body, 'id="diagram" viewBox="0 0 240 110"')
        issues = [(issue["code"], issue["severity"], issue["elements"]) for issue in report["issues"]
                  if issue["rule"] == "A17"]
        self.assertEqual(issues, [("EDGE_CONTRAST", "error", ["pale-edge"]),
                                  ("NODE_TEXT_CONTRAST", "warning", ["node"]),
                                  ("TITLE_CONTRAST", "error", ["title"])])
        self.assertTrue(all(entry["evaluated"] == 1 for entry in report["coverage"]["A17"]["checks"].values()))

    def test_a17_composites_xhtml_text_background_and_keeps_unknown_canvas_unmeasured(self):
        label = ('<foreignObject x="10" y="10" width="60" height="20">'
                 '<div xmlns="http://www.w3.org/1999/xhtml" '
                 'style="background-color:rgba(255,255,255,.8);color:#eee;">Words</div></foreignObject>')
        node = '<g class="node" data-id="n"><rect width="100" height="42" fill="navy"/>' + label + '</g>'
        report = self.audit(node + edge("ambient", "M10 80 H90"), 'viewBox="0 0 100 100"')
        self.assertTrue(any(issue["code"] == "NODE_TEXT_CONTRAST" for issue in report["issues"]))
        checks = report["coverage"]["A17"]["checks"]
        self.assertEqual(checks["node_text_contrast"]["evaluated"], 1)
        self.assertEqual(checks["edge_contrast"]["status"], "unmeasured")

    def test_a17_uses_secondary_fills_and_reports_unresolved_siblings(self):
        node = ('<g class="node" data-id="card"><rect width="100" height="80" fill="white"/>'
                '<rect width="100" height="30" fill="#222"/>'
                '<text x="10" y="20" fill="white">Title<tspan fill="var(--unknown)">?</tspan></text>'
                '</g>')
        panel = ('<g data-et="cluster"><rect y="90" width="50" height="20" fill="white"/></g>')
        shaft = edge("across", "M10 100 H45 H90")
        report = self.audit(node + panel + shaft, 'viewBox="0 0 100 110"')
        self.assertEqual([i for i in report["issues"] if i["rule"] == "A17"], [])
        checks = report["coverage"]["A17"]["checks"]
        for check in ("node_text_contrast", "edge_contrast"):
            self.assertEqual((checks[check]["evaluated"], checks[check]["skipped"]), (1, 1))

    def test_a17_luminance_accounts_for_the_blue_channel(self):
        self.assertAlmostEqual(aesthetic.contrast((0, 0, 1), (0, 0, 0)), 2.444)
        self.assertAlmostEqual(aesthetic.contrast((1, 1, 1), (0, 0, 0)), 21)

    def test_a17_checks_each_backdrop_interval_even_on_a_long_straight_segment(self):
        cluster = '<g data-et="cluster"><rect x="20" width="5" height="40" fill="black"/></g>'
        report = self.audit(cluster + edge("across", "M0 20 H100"), 'style="background:#fff"')
        self.assertTrue(any(issue["code"] == "EDGE_CONTRAST" for issue in report["issues"]))

    def test_a17_inherits_clip_rule_from_definition_ancestors(self):
        panel = ('<g data-merman-theme-depth="container"><rect width="100" height="40" '
                 'fill="white" clip-path="url(#cl)"/></g>')
        shafts = edge("in-hole", "M35 20 H65") + edge("on-panel", "M5 30 H20")
        for rule, has_hole in (("", True), ('clip-rule="inherit"', True), ('clip-rule="nonzero"', False)):
            with self.subTest(rule=rule):
                definitions = (f'<defs clip-rule="evenodd"><clipPath id="cl"><path {rule} d="{FRAME} {HOLE}"/>'
                               '</clipPath></defs>')
                report = self.audit(definitions + panel + shafts, 'style="background:#000"')
                issues = [(issue["severity"], issue["elements"], issue["measurements"]["ratio"])
                          for issue in report["issues"] if issue["code"] == "EDGE_CONTRAST"]
                self.assertEqual(issues, [("error", ["in-hole"], 1.0)] if has_hole else [])
                result = report["coverage"]["A17"]["checks"]["edge_contrast"]
                self.assertEqual((result["evaluated"], result["skipped"]), (2, 0))

    def test_a17_sweeps_many_disjoint_panels_within_a_fixed_budget(self):
        count = 600
        span = 4 * count
        for diagonal in (False, True):
            with self.subTest(diagonal=diagonal):
                panels = ['<g data-merman-theme-depth="container">']
                for i in range(count):
                    x, fill = 4 * i + 1, "black" if i == count - 1 else "white"
                    if diagonal:
                        # These panels have disjoint visible intervals and overlapping boxes.
                        panels.append(f'<path d="M{x-span} {-span} h2 L{x+span+2} {span} h-2 Z" fill="{fill}"/>')
                    else:
                        panels.append(f'<rect x="{x}" y="-20" width="2" height="40" fill="{fill}"/>')
                panels.append('</g>')
                meter = aesthetic.geo.Work(remaining=100_000)
                with patch.object(aesthetic.geo, "Work", return_value=meter):
                    report = self.audit("".join(panels) + edge("long", f"M0 0 H{span}"),
                                        'style="background:#fff"')
                self.assertIsNone(report["failure"])
                issue, = [issue for issue in report["issues"] if issue["code"] == "EDGE_CONTRAST"]
                self.assertEqual((issue["elements"], issue["measurements"]["ratio"]), (["long"], 1.0))
                result = report["coverage"]["A17"]["checks"]["edge_contrast"]
                self.assertEqual((result["evaluated"], result["skipped"]), (1, 0))

    def test_a17_reuses_shared_clip_geometry_within_a_batch(self):
        distant = "".join(f'<rect x="{100 + 3 * i}" y="20" width="2" height="10"/>' for i in range(200))
        definitions = (f'<defs><clipPath id="cl">{distant}<rect x="35" y="20" width="10" height="10"/>'
                       '</clipPath></defs>')
        white = '<rect width="80" height="40" fill="white"/>' * 159
        dark = '<rect width="80" height="40" fill="black"/>'
        panels = f'<g data-merman-theme-depth="container" clip-path="url(#cl)">{white}{dark}</g>'
        meter = aesthetic.geo.Work(remaining=15_000)
        with patch.object(aesthetic.geo, "Work", return_value=meter):
            report = self.audit(definitions + panels + edge("on-clip-boundary", "M5 20 H75"),
                                'style="background:#fff"')
        self.assertIsNone(report["failure"])
        issue, = [issue for issue in report["issues"] if issue["code"] == "EDGE_CONTRAST"]
        self.assertEqual((issue["elements"], issue["measurements"]["ratio"]), (["on-clip-boundary"], 1.0))

    def test_a17_composites_overlapping_panels_in_paint_order(self):
        panels = ('<g data-merman-theme-depth="container">'
                  '<rect x="10" width="130" height="40" fill="url(#unknown-paint)"/>'
                  '<rect x="30" width="60" height="40" fill="white"/>'
                  '<rect x="20" width="110" height="40" fill="black" fill-opacity=".8"/>'
                  '</g>')
        later = ('<g data-merman-theme-depth="container">'
                 '<rect x="10" width="130" height="40" fill="white"/></g>')
        report = self.audit(panels + edge("covered", "M35 10 H85") + edge("mixed", "M25 20 H105")
                            + edge("unknown", "M100 30 H125") + later, 'style="background:#fff"')
        issues = [(issue["elements"], issue["measurements"]["ratio"])
                  for issue in report["issues"] if issue["code"] == "EDGE_CONTRAST"]
        self.assertEqual(issues, [(["covered"], 1.662), (["mixed"], 1.662)])
        result = report["coverage"]["A17"]["checks"]["edge_contrast"]
        self.assertEqual((result["evaluated"], result["skipped"]), (2, 2))

    def test_a17_keeps_boundary_tolerance_at_shared_section_midpoints(self):
        panels = ('<g data-merman-theme-depth="container" fill="black" fill-opacity=".65">'
                  '<rect width="6e-7" height="40"/><rect x="4.4e-7" width="6e-7" height="40"/></g>')
        report = self.audit(panels + edge("narrow-overlap", "M-1 20 H1"), 'style="background:#fff"')
        self.assertFalse([issue for issue in report["issues"] if issue["code"] == "EDGE_CONTRAST"])
        self.assertEqual(report["coverage"]["A17"]["checks"]["edge_contrast"]["evaluated"], 1)

    def test_a17_reports_masked_paint_as_unknown(self):
        surface = ('<g mask="url(#unknown-mask)"><g transform="translate(20 0)">'
                   '<rect width="100" height="40" fill="white"/></g></g>')
        report = self.audit(surface + edge("across", "M30 20 H100"), 'style="background:#000"')
        self.assertFalse([issue for issue in report["issues"] if issue["rule"] == "A17"])
        result = report["coverage"]["A17"]["checks"]["edge_contrast"]
        self.assertEqual((result["evaluated"], result["skipped"]), (0, 1))

    def test_nested_rounded_containers_and_curved_edges_fit_the_audit_budget(self):
        nodes, edges = [], []
        for i in range(40):
            y = 180 + i * 9
            source, target = f"a{i}", f"b{i}"
            nodes.extend((node_rect(source, 104, y - 4, 16, 8), node_rect(target, 860, y + 16, 16, 8)))
            edges.append(edge(f"edge-{i}", f"M120 {y} C200 {y - 110} 290 {y + 130} 860 {y + 20}",
                              f'data-source="{source}" data-target="{target}"'))
        for kind in ("rect", "path"):
            with self.subTest(kind=kind):
                groups = []
                for i in range(6):
                    x, y = i * 12, i * 12
                    right, bottom = 980 - x, 850 - y
                    if kind == "rect":
                        shape = (f'<rect x="{x}" y="{y}" width="{right - x}" height="{bottom - y}" '
                                 'rx="12" fill="#eee"/>')
                    else:
                        d = (f"M{x+12} {y} H{right-12} Q{right} {y} {right} {y+12} "
                             f"V{bottom-12} Q{right} {bottom} {right-12} {bottom} "
                             f"H{x+12} Q{x} {bottom} {x} {bottom-12} V{y+12} Q{x} {y} {x+12} {y} Z")
                        shape = f'<path d="{d}" fill="#eee"/>'
                    groups.extend((f'<g data-et="cluster" data-id="cluster-{i}">', shape))
                meter = aesthetic.geo.Work(remaining=500_000)
                with patch.object(aesthetic.geo, "Work", return_value=meter):
                    report = self.audit("".join((*groups, *nodes, "</g>" * 6, *edges)),
                                        'style="background:#fff" viewBox="0 0 980 850"')
                self.assertIsNone(report["failure"])
                checks = report["coverage"]
                self.assertEqual(checks["A14"]["checks"]["container_crossings"]["evaluated"], 240)
                self.assertEqual(checks["A17"]["checks"]["edge_contrast"]["evaluated"], 40)
                self.assertFalse([issue for issue in report["issues"] if issue["rule"] in ("A14", "A17")])

    def test_a17_uses_shoal_sketch_surface_and_html_title_selectors(self):
        styles = ('<style>#diagram .nodeLabel{color:#e5ecf6;}'
                  '#diagram .usecase-element .usecase-sketch-shape{fill:#18202c;}'
                  '#diagram .cluster-label .nodeLabel{color:#e0e0e0;}'
                  '#diagram .system-boundary-title span{color:#60a5fa;}</style>')
        node = ('<g class="node usecase-element" data-id="node">'
                '<g class="basic label-container usecase-sketch-shape">'
                '<path d="M0 0 H100 V45 H0 Z" stroke="none"/></g>'
                '<foreignObject x="12" y="10" width="70" height="25">'
                '<span xmlns="http://www.w3.org/1999/xhtml" class="nodeLabel">Node</span>'
                '</foreignObject></g>')
        title = ('<g class="cluster" data-et="cluster" data-id="group">'
                 '<rect x="120" width="100" height="60" fill="#141b25"/>'
                 '<g class="cluster-label system-boundary-title">'
                 '<foreignObject x="130" y="10" width="70" height="25">'
                 '<span xmlns="http://www.w3.org/1999/xhtml" class="nodeLabel">Title</span>'
                 '</foreignObject></g></g>')
        report = self.audit(styles + node + title, 'id="diagram" viewBox="0 0 240 80"')
        self.assertFalse([issue for issue in report["issues"] if issue["rule"] == "A17"])
        checks = report["coverage"]["A17"]["checks"]
        self.assertEqual(checks["node_text_contrast"]["evaluated"], 1)
        self.assertEqual(checks["title_contrast"]["evaluated"], 1)

    def test_text_corners_use_the_transformed_node_outline(self):
        for x, expected in ((8, False), (13, True)):
            with self.subTest(x=x):
                report = self.audit('<g class="node" data-id="arc" transform="translate(45 45) rotate(30) scale(2)">'
                                    '<rect x="-20" y="-20" width="40" height="40" style="rx:20px"/>'
                                    f'<g class="label" transform="translate({x} {x})">'
                                    + html_text(0, 0, 4, 4) + '</g></g>', 'viewBox="-50 -50 200 200"')
                issues = [i for i in report["issues"] if i["code"] == "TEXT_OVERFLOWS_NODE"]
                self.assertEqual(bool(issues), expected)
                if expected:
                    self.assertAlmostEqual(issues[0]["measurements"]["overflow"], 8.083, delta=.08)
                self.assertEqual(report["coverage"]["A16"]["checks"]["text_overflow"]["evaluated"], 1)

    def test_text_perimeter_crosses_a_notch_even_with_contained_corners(self):
        body = ('<g class="node" data-id="notched">'
                '<path d="M0 0 H35 V22 H65 V0 H100 V60 H0 Z"/>'
                + html_text(10, 6, 80, 8) + '</g>')
        for clipped in (False, True):
            diagram = body
            if clipped:
                diagram = (clip("M0 0 H30 V60 H0 Z M70 0 H100 V60 H70 Z") +
                           body.replace('<foreignObject ', '<foreignObject clip-path="url(#cl)" '))
            report = self.audit(diagram, 'viewBox="0 0 100 60"')
            self.assertEqual(report["coverage"]["A16"]["checks"]["text_overflow"]["evaluated"], 1)
            self.assertEqual("TEXT_OVERFLOWS_NODE" in {i["code"] for i in report["issues"]}, not clipped)

    def test_native_text_rows_resolve_inherited_css_variables(self):
        body = ('<g class="node" data-id="card"><rect width="100" height="50"/>'
                '<text style="--size:16px"><tspan x="15" y="30" font-size="var(--local)" '
                'style="--local:var(--size)">Title</tspan></text></g>')
        report = self.audit(body, 'viewBox="0 0 100 50"')
        self.assertEqual(report["coverage"]["A16"]["checks"]["text_overflow"]["evaluated"], 1)

    def test_viewbox_checks_nodes_and_all_text_but_external_text_can_leave_its_node(self):
        diagram = ('<g class="node" data-id="host"><rect width="20" height="20"/>'
                   '<g class="label label-outside">' + html_text(34, 10, 10, 5) + '</g></g>'
                   + node_rect("clipped-node", 45, 22, 8, 8)
                   + node_rect("tolerance", 45, 12, 6.5, 8)
                   + '<g class="edgeLabel" data-id="caption" transform="translate(47 2)">'
                   + html_text(0, 0, 6, 6) + '</g>'
                   + '<defs>' + node_rect("definition", 90, 0, 10, 10) + '</defs>'
                   + '<g visibility="hidden">' + html_text(90, 0, 10, 10) + '</g>')
        report = self.audit(diagram, 'viewBox="0 0 50 50"')
        self.assertEqual(report["visible_shafts"], 0)
        self.assertEqual([(i["code"], i["elements"], i["measurements"]["overflow"])
                          for i in report["issues"] if i["rule"] == "A16"],
                         [("VIEWBOX_CLIP", ["caption"], 3.0), ("VIEWBOX_CLIP", ["clipped-node"], 3.0)])
        self.assertNotIn("NO_VISIBLE_SHAFTS", {i["code"] for i in report["issues"]})

    def test_viewbox_uses_emitted_positioned_svg_text_rows_and_records_unresolved_layout(self):
        node = ('<g class="node" data-id="words" transform="translate(8 8)"><rect width="80" height="40"/>'
                '<g class="label"><text text-anchor="middle"><tspan x="40" y="0" dy="1em">'
                '<tspan font-weight="bold">Short</tspan><tspan> line</tspan></tspan>'
                '<tspan x="40" y="1em" dy="1em">Second line</tspan></text></g></g>')
        outside = ('<text id="cut" x="102" y="40" textLength="22" lengthAdjust="spacingAndGlyphs">wide</text>'
                   '<text id="unknown" x="102 110" y="40">xy</text>')
        report = self.audit('<style>#diagram{font-size:10px}</style>' + node + outside,
                            'id="diagram" viewBox="0 0 100 70"')
        issues = [i for i in report["issues"] if i["rule"] == "A16"]
        self.assertEqual([(i["code"], i["elements"]) for i in issues], [("VIEWBOX_CLIP", ["cut"])])
        self.assertGreater(issues[0]["measurements"]["overflow"], 10)
        checks = report["coverage"]["A16"]["checks"]
        self.assertEqual(checks["text_overflow"]["evaluated"], 2)
        self.assertEqual((checks["viewbox_clip"]["evaluated"], checks["viewbox_clip"]["skipped"]), (4, 1))

    def test_text_and_node_viewbox_clearance_respects_inner_clips(self):
        body = ('<g class="node" data-id="clipped" clip-path="url(#cl)"><rect x="5" y="5" width="80" height="80"/>'
                + html_text(10, 10, 70, 70) + '</g>')
        # The clip lies wholly inside both polygons, so none of their own edges survives.
        report = self.audit(clip("M20 20 H40 V40 H20 Z") + body, 'viewBox="0 0 50 50"')
        self.assertEqual(report["counts"]["by_rule"]["A16"], 0)
        self.assertEqual(report["coverage"]["A16"]["checks"]["viewbox_clip"]["evaluated"], 2)
        report = self.audit(clip("M20 20 H65 V40 H20 Z") + body, 'viewBox="0 0 50 50"')
        self.assertEqual([i["measurements"]["overflow"] for i in report["issues"] if i["code"] == "VIEWBOX_CLIP"],
                         [15.0, 15.0])

    def test_viewbox_measures_proven_stroke_reach_in_viewbox_coordinates(self):
        ring = '<circle data-et="node" id="ring" cx="90" cy="50" r="9" fill="none" stroke="black" stroke-width="8"/>'
        rect = node_rect("rect", 81, 40, 18, 20, 'stroke="black" stroke-width="8"')
        diagram = ring + rect + html_text(18, 20, 4, 4)
        for transform in ("", 'transform="translate(300 70) rotate(23) scale(2 1)"'):
            report = self.audit(diagram, f'viewBox="0 0 100 100" {transform}')
            clips = [i for i in report["issues"] if i["code"] == "VIEWBOX_CLIP"]
            self.assertEqual([i["elements"] for i in clips], [["rect"], ["ring"]])
            for issue in clips:
                self.assertAlmostEqual(issue["measurements"]["minimum_overflow"], 3, delta=.09)

    def test_rough_receipt_recovers_ordered_tracks_and_detours_through_known_clips(self):
        nodes = node_rect("a", -20, -8, 20, 16) + node_rect("b", 30, -8, 20, 16)
        route = route_points((0, 0), (0, 85), (30, 85), (30, 0))
        pass_ = "M0 0 V85 M0 85 H30 M30 85 V4"
        attrs = f'{route} data-source="a" data-target="b" clip-path="url(#cl)"'
        diagram = (clip("M-10 -5 H70 V100 H-10 Z M10 80 H18 V90 H10 Z") + nodes
                   + edge("rough", pass_ + " " + pass_, attrs)
                   + edge("parallel", "M3 18 V70"))
        report = self.audit(f'<g transform="translate(30 5)">{diagram}</g>')
        self.assertIn("EXCESSIVE_DETOUR", {i["code"] for i in report["issues"]})
        self.assertIn("PARALLEL_TRACKS", {i["code"] for i in report["issues"]})
        self.assertEqual(report["coverage"]["A04"]["checks"]["backtrack"]["evaluated"], 2)
        self.assertEqual(report["coverage"]["A18"]["checks"]["rough_route_drift"]["evaluated"], 1)

    def test_rough_receipt_detects_missing_middle_stray_ink_and_forged_order(self):
        straight = route_points((0, 0), (100, 0))
        for path, receipt in (("M0 0 H20 M80 0 H100", straight),
                              ("M0 0 H100 M50 0 V12 H70", straight),
                              ("M0 0 H100 M0 0 H100", route_points((0, 0), (50, 0), (50, 12), (100, 0)))):
            with self.subTest(path=path, receipt=receipt):
                report = self.audit(edge("rough", path, receipt))
                drift = [i for i in report["issues"] if i["code"] == "ROUGH_ROUTE_DRIFT"]
                self.assertEqual(len(drift), 1)
                self.assertGreater(drift[0]["measurements"]["minimum_drift"], 6)
                self.assertEqual(report["coverage"]["A04"]["checks"]["backtrack"]["evaluated"], 0)
        paint = edge("rough", "M0 0 H100 M0 0 H100", route_points((0, 0), (80, 0), (20, 0), (100, 0)))
        report = self.audit(paint)
        self.assertFalse({"ROUGH_ROUTE_DRIFT", "BACKTRACK"} & {i["code"] for i in report["issues"]})
        self.assertEqual(report["coverage"]["A04"]["checks"]["backtrack"]["evaluated"], 0)
        self.assertEqual(report["coverage"]["A18"]["checks"]["rough_route_order"]["skipped"], 1)

    def test_sketch_marker_trim_requires_paint_at_the_receipt_contact(self):
        receipt = route_points((0, 20), (80, 20), (100, 20))
        drawing = "M0 20 H85 M0 20 H85"
        marker = ('<defs><marker id="pin" orient="auto" refY="5" markerWidth="25" markerHeight="10" '
                  'markerUnits="userSpaceOnUse"><path d="M0 5 H15" fill="none" stroke="black"/></marker></defs>')
        for carrier in ('marker-end="url(#pin)"', 'id="shaft"', ''):
            with self.subTest(carrier=carrier):
                separate = (f'<path d={quoteattr(drawing)} fill="none" stroke="none" aria-hidden="true" '
                            'data-merman-marker-for="shaft" marker-end="url(#pin)"/>') if carrier == 'id="shaft"' else ''
                report = self.audit(marker + edge("rough", drawing, f"{receipt} {carrier}") + separate)
                self.assertEqual("ROUGH_ROUTE_DRIFT" in {i["code"] for i in report["issues"]}, not carrier)
                self.assertEqual(report["coverage"]["A18"]["checks"]["rough_route_order"]["evaluated"], int(bool(carrier)))

    def test_marker_setback_does_not_create_drift_in_the_other_direction(self):
        receipt = route_points((0, 20), (100, 20))
        marker = ('<defs><marker id="pin" orient="auto" refX="15" refY="5" markerWidth="25" markerHeight="10" '
                  'markerUnits="userSpaceOnUse"><path d="M0 5 H15" fill="none" stroke="black"/></marker></defs>')
        for defs, setback, mark in (("", 5.9, ""), (marker, 15, 'marker-start="url(#pin)"')):
            for offset, drift in ((2, False), (8, True)):
                with self.subTest(setback=setback, offset=offset):
                    # The second pass reaches the original start of the receipt.
                    shaft = edge("rough", f"M{setback} 20 H100 M0 {20 + offset} H100", f"{receipt} {mark}")
                    report = self.audit(defs + shaft)
                    issues = [issue for issue in report["issues"] if issue["code"] == "ROUGH_ROUTE_DRIFT"]
                    self.assertEqual(bool(issues), drift)
                    self.assertEqual(report["coverage"]["A18"]["checks"]["rough_route_drift"]["evaluated"], 1)
                    if drift:
                        self.assertEqual(issues[0]["measurements"]["direction"], "shaft_to_receipt")

    def test_canonical_sketch_drifts_from_the_painted_centerline_not_its_control_polygon(self):
        receipt = route_points((10, 10), (100, 10), (100, 100))
        rounded = "M10 10 H62 Q100 10 100 48 V100"
        recorded = f"{receipt} {aesthetic.ROUGH_CENTERLINE}={quoteattr(rounded)}"
        for paint, expected in ((f"{rounded} {rounded}", False),
                                (f"{rounded} M10 30 H100 V100", True)):
            with self.subTest(paint=paint):
                report = self.audit(edge("rough", paint, recorded))
                self.assertEqual("ROUGH_ROUTE_DRIFT" in {i["code"] for i in report["issues"]}, expected)
                self.assertEqual(report["coverage"]["A18"]["checks"]["rough_route_drift"]["evaluated"], 1)

    def test_sketch_receipt_scope_excludes_only_an_evidenced_architecture_junction_wire(self):
        node = '<g class="architecture-junction" data-id="bus"><rect x="-4" y="-4" width="8" height="8"/></g>'
        target = node_rect("sink", 100, -4, 8, 8)
        receipt = route_points((30, 0), (100, 0))
        for link, owner, expected in (("M0 0 H30", "bus", False), ("M0 1 H30", "bus", True),
                                      ("M0 0 H30", "elsewhere", True)):
            with self.subTest(link=link, owner=owner):
                shaft = edge("route", f"M30 0 H100 {link}", f'{receipt} data-source="{owner}" data-target="sink"')
                report = self.audit(node + target + shaft, 'aria-roledescription="architecture"')
                self.assertEqual("ROUGH_ROUTE_DRIFT" in {i["code"] for i in report["issues"]}, expected)

    def test_circular_label_clearance_distinguishes_spans_from_holes(self):
        circle = 'M20 0 A20 20 0 1 1 -20 0 A20 20 0 1 1 20 0 Z '
        inner = 'M10 0 A10 10 0 1 1 -10 0 A10 10 0 1 1 10 0 Z'
        text = html_text(-4, -3, 8, 6)
        for rule, overflow in (("nonzero", False), ("evenodd", True)):
            body = (f'<g class="node"><path fill-rule="{rule}" d={quoteattr(circle + inner)}/>'
                    + text + '</g>')
            report = self.audit(body, 'viewBox="-30 -30 60 60"')
            self.assertEqual(report["coverage"]["A16"]["checks"]["text_overflow"]["status"], "measured")
            self.assertEqual("TEXT_OVERFLOWS_NODE" in {i["code"] for i in report["issues"]}, overflow)

    def test_verified_rough_route_detects_backtrack_but_a_clip_can_hide_the_turn(self):
        route = route_points((0, 0), (70, 0), (20, 0))
        paint = "M0 0 H70 M0 0 H70 M70 0 H20 M70 0 H20"
        for defs, attrs, found in (("", "", True), (clip("M-5 -10 H60 V10 H-5 Z"), 'clip-path="url(#cl)"', False)):
            with self.subTest(clipped=bool(defs)):
                report = self.audit(defs + edge("rough", paint, f"{route} {attrs}"))
                self.assertEqual("BACKTRACK" in {i["code"] for i in report["issues"]}, found)
                self.assertEqual(report["coverage"]["A04"]["checks"]["backtrack"]["evaluated"], 1)

    def test_sibling_crossing_uses_unordered_owners_and_excludes_touches_and_clipped_crossings(self):
        nodes = node_rect("a", -10, 0, 10, 50) + node_rect("b", 100, 0, 10, 50) + node_rect("c", 125, 0, 10, 50)
        first = edge("alpha", "M0 10 L100 40", 'data-source="a" data-target="b"')
        for path, ends, extra, defs, expected in (
            ("M100 10 L50 25 L0 40", "b a", "", "", True),
            ("M100 10 L50 25 L0 10", "b a", "", "", False),
            ("M100 45 L50 25 L0 25", "b a", "", "", False),
            ("M125 10 L0 40", "c a", "", "", False),
            ("M100 10 L0 40", "b a", 'clip-path="url(#cl)"', clip(FRAME + "M40 0 H60 V55 H40 Z"), False),
        ):
            with self.subTest(path=path, ends=ends, clipped=bool(defs)):
                source, target = ends.split()
                second = edge("beta", path, f'data-source="{source}" data-target="{target}" {extra}')
                report = self.audit(nodes + defs + first + second)
                found = [i for i in report["issues"] if i["code"] == "REDUNDANT_SIBLING_CROSSING"]
                self.assertEqual(bool(found), expected)
                if expected:
                    self.assertEqual(found[0]["elements"], ["alpha", "beta"])
                    self.assertEqual(found[0]["measurements"]["point"], [50, 25])

    def test_linear_edges_and_painted_lollipop_circles_contribute_to_full_node_clearance(self):
        lollipop = '<circle class="lollipop" id="port" cx="50" cy="14" r="10" fill="none" stroke="black"/>'
        definition = '<defs><circle class="lollipop" id="unused" cx="50" cy="12" r="10"/></defs>'
        shaft = ('<line data-et="edge" data-id="line" x2="100" y1="1" y2="1" stroke="black"/>'
                 '<polyline class="edge" id="poly" points="0,-10 50,-10 100,-10" fill="none" stroke="black"/>')
        report = self.audit(definition + f'<g transform="translate(17 20)">{lollipop + shaft}</g>')
        self.assertEqual(report["visible_shafts"], 2)
        issues = [i for i in report["issues"] if i["code"] == "NODE_CLEARANCE"]
        self.assertEqual([(i["elements"], i["measurements"]["gap"]) for i in issues], [(["line", "port"], 3.0)])
        self.assertEqual(report["coverage"]["A05"]["checks"]["node_clearance"]["evaluated"], 2)
        owned = shaft.replace('data-id="line"', 'data-id="line" data-target="port"')
        self.assertNotIn("NODE_CLEARANCE", self.codes(lollipop + owned))

    def test_lollipop_marker_circle_clearance_only_when_instantiated_by_its_owner(self):
        marker = ('<defs><marker class="lollipop" id="lo" markerUnits="userSpaceOnUse" '
                  'markerWidth="20" markerHeight="20" refX="10" refY="10" orient="auto">'
                  '<circle cx="10" cy="10" r="10" fill="none" stroke="black"/></marker></defs>')
        near = edge("near", "M0 33 H100")
        for reference, expected in (("", []), ('marker-end="url(#lo)"', [(["near", "host marker-end"], 3.0)])):
            host = edge("host", "M0 20 H40", reference)
            report = self.audit(marker + host + near)
            issues = [i for i in report["issues"] if i["code"] == "NODE_CLEARANCE"]
            self.assertEqual([(i["elements"], i["measurements"]["gap"]) for i in issues], expected)

    def test_sibling_crossing_resolves_linear_dash_phase(self):
        nodes = node_rect("a", -10, 0, 10, 50) + node_rect("b", 100, 0, 10, 50)
        first = edge("alpha", "M0 10 L100 40", 'data-source="a" data-target="b"')
        for offset, expected in ((0, False), (50, True)):
            second = edge("beta", "M100 10 L0 40", f'data-source="b" data-target="a" stroke-dasharray="10 90" '
                          f'stroke-dashoffset="{offset}"')
            self.assertEqual("REDUNDANT_SIBLING_CROSSING" in self.codes(nodes + first + second), expected)

    def test_sub_resolution_dashes_do_not_exhaust_the_geometry_budget(self):
        nodes = node_rect("a", -10, 0, 10, 50) + node_rect("b", 100, 0, 10, 50)
        first = edge("alpha", "M0 10 L100 40", 'data-source="a" data-target="b"')
        second = edge("beta", "M100 10 L0 40",
                      'data-source="b" data-target="a" stroke-dasharray="6e-8 6e-8"')
        meter = aesthetic.geo.Work(remaining=10_000)
        with patch.object(aesthetic.geo, "Work", return_value=meter):
            report = self.audit(nodes + first + second)
        self.assertIsNone(report["failure"])
        self.assertEqual(report["coverage"]["A18"]["checks"]["sibling_crossing"]["status"], "unmeasured")

    def test_dash_offset_rounding_to_the_period_keeps_node_and_sibling_audits(self):
        nodes = node_rect("a", -10, 0, 10, 30) + node_rect("b", 100, 0, 10, 30)
        nodes += node_rect("obstacle", 20, 5, 15, 10)
        host = edge("plain", "M0 10 H100", 'data-source="a" data-target="b"')

        def run(offset):
            dashed = edge("dashed", "M0 0 L100 20", 'data-source="a" data-target="b" '
                          f'stroke-dasharray="5 5" stroke-dashoffset="{offset}"')
            return self.audit(nodes + host + dashed)

        regular, tiny = run("0"), run("-1e-20")
        for rule, check in (("A05", "edge_through_node"), ("A18", "sibling_crossing")):
            record = tiny["coverage"][rule]["checks"][check]
            self.assertGreater(record["evaluated"], 0)
            self.assertEqual(record, regular["coverage"][rule]["checks"][check])
        self.assertEqual(tiny["issues"], regular["issues"])

    def test_full_node_clearance_cannot_satisfy_a_missing_declared_witness(self):
        diagram = node_rect("other", 40, 20, 20, 20) + edge("route", "M0 0 H100")
        path = self.write(diagram)
        root, _ = aesthetic.read_svg(path)
        witness = {"node_clearance": {"edge": "route", "node": "missing", "minimum": 4}}
        report = aesthetic.audit_tree(path, root, witnesses=witness)
        self.assertEqual(report["coverage"]["A05"]["checks"]["node_clearance"]["evaluated"], 1)
        self.assertEqual(report["coverage"]["A05"]["checks"]["node_clearance_witness"]["skipped"], 1)
        self.assertIn("INSUFFICIENT_COVERAGE", {i["code"] for i in report["issues"]})

    def test_ambiguous_clearance_witness_keeps_general_clearance_checks(self):
        endpoints = 'data-source="start" data-target="end"'
        shaft = edge("route", "M0 0 H100", endpoints)
        obstacle = node_rect("wall", 40, 1, 10, 10)
        for duplicate in (edge("route", "M0 60 H100", endpoints), node_rect("wall", 40, 30, 10, 10)):
            with self.subTest(duplicate=duplicate):
                path = self.write(obstacle + shaft + duplicate)
                root, _ = aesthetic.read_svg(path)
                witness = {"node_clearance": {"edge": "route", "node": "wall", "minimum": 0.5}}
                report = aesthetic.audit_tree(path, root, witnesses=witness)
                checks = report["coverage"]["A05"]["checks"]
                self.assertEqual(checks["node_clearance"]["evaluated"], 2)
                self.assertEqual(checks["node_clearance_witness"]["skipped"], 1)
                self.assertEqual(
                    {issue["code"] for issue in report["issues"] if issue["rule"] == "A05"},
                    {"NODE_CLEARANCE", "INSUFFICIENT_COVERAGE"},
                )

    def test_clearance_witness_can_select_exact_dom_ids_with_repeated_names(self):
        endpoints = 'data-source="start" data-target="end"'
        diagram = (
            node_rect("wall", 40, 1, 10, 10).replace('data-id="wall"', 'data-id="wall" id="near-wall"')
            + node_rect("wall", 40, 30, 10, 10)
            + edge("route", "M0 0 H100", f'{endpoints} id="near-route"')
            + edge("route", "M0 60 H100", endpoints)
        )
        path = self.write(diagram)
        root, _ = aesthetic.read_svg(path)
        witness = {"node_clearance": {"edge": "near-route", "node": "near-wall", "minimum": 0.5}}
        report = aesthetic.audit_tree(path, root, witnesses=witness)
        checks = report["coverage"]["A05"]["checks"]
        self.assertEqual(checks["node_clearance"]["evaluated"], 3)
        self.assertEqual(checks["node_clearance_witness"]["evaluated"], 1)
        self.assertFalse([issue for issue in report["issues"] if issue["rule"] == "A05"])

    def test_route_length_requires_both_detour_thresholds_and_distinct_owners(self):
        for distance, height, found in ((80, 80, False), (20, 70, False), (20, 71, True), (80, 90, True)):
            with self.subTest(distance=distance, height=height):
                nodes = node_rect("a", -20, -10, 20, 20) + node_rect("b", distance, -10, 20, 20)
                shaft = edge("route", f"M0 0 V{height} H{distance} V0", 'data-source="a" data-target="b"')
                report = self.audit(nodes + shaft)
                issues = [i for i in report["issues"] if i["code"] == "EXCESSIVE_DETOUR"]
                self.assertEqual(bool(issues), found)
                if found:
                    self.assertEqual(issues[0]["measurements"]["manhattan_distance"], distance)
                self.assertEqual(report["coverage"]["A13"]["checks"]["detour_ratio"]["evaluated"], 1)
        self.assertNotIn("EXCESSIVE_DETOUR", self.codes(
            node_rect("a", -20, -10, 20, 20) +
            edge("loop", "M0 0 V200 H30 V-10 H0", 'data-source="a" data-target="a"')))

    def test_double_reversal_needs_a_clear_shortcut(self):
        ends = node_rect("a", -20, -10, 20, 20) + node_rect("b", 100, 35, 20, 20)
        attributes = 'data-source="a" data-target="b"'
        double_turn = edge("route", "M0 0 H50 V20 H25 V45 H100", attributes)
        self.assertIn("EXCESSIVE_DETOUR", self.codes(ends + double_turn))
        # Each blocker covers a different shortest elbow. The drawn route clears both.
        blocker = node_rect("north", 60, -5, 10, 10) + node_rect("west", 0, 25, 10, 10)
        self.assertNotIn("EXCESSIVE_DETOUR", self.codes(ends + blocker + double_turn))
        crossing_shafts = edge("north-wire", "M65 -4 V5") + edge("west-wire", "M-1 30 H8")
        self.assertNotIn("EXCESSIVE_DETOUR", self.codes(ends + crossing_shafts + double_turn))
        single_turn = edge("route", "M0 0 H110 V45 H100", attributes)
        self.assertNotIn("EXCESSIVE_DETOUR", self.codes(ends + single_turn))

    def test_own_node_penetration_trims_only_the_owned_terminal_and_respects_clips(self):
        nodes = node_rect("a", 0, 0, 20, 20) + node_rect("b", 80, 0, 20, 20)
        attributes = 'data-source="a" data-target="b"'
        trials = (
            ("M17 10 H80", "", "", []),
            ("M11 10 H80", "", "", ["a"]),
            ("M12.99 10 H80", "", "", ["a"]),
            ("M20 10 H30 V16 H12 V23 H60 V10 H80", "", "", ["a"]),
            ("M20.5 2 H18 V-4 H60 V10 H80", "", "", ["a"]),
            ("M20 10 H89", "", "", ["b"]),
            ("M20 10 H30 V16 H12 V23 H60 V10 H80", clip("M20 -5 H100 V35 H20 Z"),
             ' clip-path="url(#cl)"', []),
        )
        for path, defs, extra, owners in trials:
            with self.subTest(path=path, clipped=bool(defs)):
                report = self.audit(defs + nodes + edge("route", path, attributes + extra))
                self.assertEqual([i["elements"][1] for i in report["issues"]
                                  if i["code"] == "EDGE_THROUGH_OWN_NODE"], owners)
                self.assertEqual(report["coverage"]["A13"]["checks"]["own_node_penetration"]["evaluated"], 2)

    def test_own_node_penetration_needs_painted_ink_after_the_terminal_trim(self):
        nodes = node_rect("a", 0, 0, 20, 20) + node_rect("b", 80, 0, 20, 20)
        for on, expected in ((2, 0), (15, 1)):
            shaft = edge("route", "M11 10 H80", f'data-source="a" data-target="b" stroke-dasharray="{on} 20"')
            report = self.audit(nodes + shaft)
            issues = [i for i in report["issues"] if i["code"] == "EDGE_THROUGH_OWN_NODE"]
            self.assertEqual(len(issues), expected)
            coverage = report["coverage"]["A13"]["checks"]["own_node_penetration"]
            self.assertEqual((coverage["evaluated"], coverage["skipped"]), (1 + expected, 1 - expected))

    def test_container_crossings_count_changes_of_side_and_measure_excursion_depth(self):
        members = node_rect("a", 10, 40, 10, 20) + node_rect("b", 80, 55, 10, 20)
        outsiders = node_rect("c", 130, 40, 20, 55) + node_rect("d", -35, 0, 20, 90)
        body = ('<g class="cluster" data-et="cluster" data-id="box">'
                '<rect width="100" height="100" rx="15"/>' + members + '</g>' + outsiders)
        cases = (
            ("a", "c", "M20 50 H130", None),
            ("a", "c", "M20 50 H-15 V80 H120 V50 H130", "CLUSTER_REENTRY"),
            ("a", "b", "M20 50 V-20 H80 V65", "CLUSTER_ESCAPE"),
            ("a", "b", "M20 50 V-2 H80 V65", None),
            ("a", "b", "M20 50 V0 H80 V65", None),
            ("d", "c", "M-15 80 H130", "FOREIGN_CLUSTER_CROSSING"),
            ("d", "c", "M-15 2 H110 V70 H130", None),
        )
        for source, target, path, code in cases:
            with self.subTest(path=path):
                diagram = body + edge("route", path, f'data-source="{source}" data-target="{target}"')
                report = self.audit(f'<g transform="translate(200 70) rotate(31)">{diagram}</g>')
                self.assertEqual([i["code"] for i in report["issues"] if i["rule"] == "A14"], [code] if code else [])
                self.assertEqual(report["coverage"]["A14"]["checks"]["container_crossings"]["evaluated"], 1)

    def test_container_crossings_discard_only_the_grazing_run(self):
        frame = ('<g data-et="cluster" data-id="box"><rect width="100" height="100"/>'
                 + node_rect("a", 10, 40, 10, 20) + node_rect("b", 60, 40, 10, 20) + '</g>'
                 + node_rect("outside", 140, 40, 10, 20))
        graze = "M20 50 H100.04 V50.03 H90 Q80 50 75 55"
        trials = ((graze + " V80 H130 V50 H140", "outside", None, 0),
                  (graze + " H-20 V80 H130 V50 H140", "outside", "CLUSTER_REENTRY", 3),
                  ("M20 50 H125", "b", "CLUSTER_ESCAPE", 1))
        for path, target, code, crossings in trials:
            with self.subTest(path=path):
                report = self.audit(frame + edge("route", path, f'data-source="a" data-target="{target}"'))
                issues = [(i["code"], i["measurements"]["crossings"]) for i in report["issues"] if i["rule"] == "A14"]
                self.assertEqual(issues, [(code, crossings)] if code else [])
                self.assertEqual(report["coverage"]["A14"]["checks"]["container_crossings"]["evaluated"], 1)

    def test_container_crossings_recover_ordered_rough_routes_and_measured_junction_wires(self):
        node = node_rect("a", 10, 40, 10, 20)
        junction = ('<g class="architecture-junction" data-id="a">'
                    '<rect x="16" y="46" width="8" height="8"/></g>')
        target = node_rect("b", 140, 40, 10, 20)
        attrs = 'data-source="a" data-target="b"'
        for start, paint, receipt, expected in (
            (node, "M20 50 H-20 V80 H120 V50 H140", ((20, 50), (-20, 50), (-20, 80), (120, 80), (120, 50), (140, 50)),
             ["CLUSTER_REENTRY"]),
            (junction, "M100 50 H140 M20 50 H100", ((100, 50), (140, 50)), []),
        ):
            with self.subTest(paint=paint):
                frame = ('<g data-et="cluster" data-id="box"><rect width="100" height="100"/>' + start + '</g>')
                if start == node:
                    paint += " " + paint
                report = self.audit(frame + target + edge("route", paint, f'{attrs} {route_points(*receipt)}'),
                                    'aria-roledescription="architecture"')
                self.assertEqual(report["coverage"]["A18"]["checks"]["rough_route_order"]["evaluated"], 1)
                self.assertEqual(report["coverage"]["A14"]["checks"]["container_crossings"]["evaluated"], 1)
                self.assertEqual([i["code"] for i in report["issues"] if i["rule"] == "A14"], expected)

    def test_marker_and_detour_checks_use_a_multicontour_body(self):
        style = '<style>:root{--tip:#000;}</style>'
        marker = arrow_marker('refX="10" refY="5" orient="auto" overflow="visible"',
                              '<g style="--ink:var(--tip)"><path d="M0 0 L10 5 L0 10 Z" fill="var(--ink)"/></g>')
        body = ('<g class="node" data-id="a"><path d="M0 0 H20 V20 H0 Z M5 5 H15 V15 H5 Z"/></g>'
                '<g class="node" data-id="b"><path d="M100 0 H140 V40 H100 Z M105 5 H135 V35 H105 Z"/></g>')
        shaft = edge("route", "M11 10 H94", 'data-source="a" data-target="b" marker-end="url(#arrow)"')
        report = self.audit(style + marker + body + shaft)
        self.assertTrue({"ARROW_FLOATING", "EDGE_THROUGH_OWN_NODE"} <= {i["code"] for i in report["issues"]})

    def test_container_membership_is_per_outline_and_clipped_crossings_are_unmeasured(self):
        outer = ('<g data-et="cluster" data-id="outer"><rect width="100" height="100"/>'
                 '<g data-et="cluster" data-id="inner"><rect x="30" y="30" width="40" height="40"/></g>'
                 + node_rect("a", 10, 40, 10, 20) + node_rect("b", 80, 40, 10, 20) + '</g>')
        attrs = 'data-source="a" data-target="b"'
        report = self.audit(outer + edge("route", "M20 50 H80", attrs))
        self.assertEqual([i["elements"] for i in report["issues"] if i["rule"] == "A14"], [["route", "inner"]])
        for y, crossed in ((36, False), (36.01, True)):
            codes = self.codes(outer + edge("route", f"M20 {y} H80", attrs))
            self.assertEqual("FOREIGN_CLUSTER_CROSSING" in codes, crossed)
        clipped = clip("M10 30 H25 V60 H10 Z M75 30 H90 V60 H75 Z")
        report = self.audit(clipped + outer + edge("route", "M20 50 H80", attrs + ' clip-path="url(#cl)"'))
        self.assertEqual(report["counts"]["by_rule"]["A14"], 0)
        coverage = report["coverage"]["A14"]["checks"]["container_crossings"]
        self.assertEqual((coverage["evaluated"], coverage["skipped"]), (1, 1))
        self.assertIn("Shaft clip obscures a container crossing", coverage["reasons"])

    def test_marker_distance_uses_the_apex_and_the_actual_target_contour(self):
        marker = arrow_marker('viewBox="0 0 10 10" refX="5" refY="5" markerWidth="20" '
                              'markerHeight="10" orient="auto" markerUnits="userSpaceOnUse"')
        attrs = 'marker-end="url(#arrow)" data-target="end"'
        for shaft_end, rx, code, distance in ((80, 0, "ARROW_FLOATING", 15), (95, 0, None, None),
                                              (91.49, 0, "ARROW_FLOATING", 3.51),
                                              (103, 0, "ARROW_BURIED", -8), (95, 20, "ARROW_FLOATING", 8.284)):
            with self.subTest(shaft_end=shaft_end, rx=rx):
                body = node_rect("end", 100, 0, 40, 40, f'style="rx:{rx}px;ry:{rx}px"')
                y = 0 if rx else 20
                report = self.audit(marker + edge("route", f"M0 {y} H{shaft_end}", attrs) + body)
                issues = [i for i in report["issues"] if i["rule"] == "A15"]
                self.assertEqual([i["code"] for i in issues], [code] if code else [])
                if code:
                    self.assertAlmostEqual(issues[0]["measurements"]["signed_distance"], distance, delta=.08)
                self.assertEqual(report["coverage"]["A15"]["checks"]["marker_tip_clearance"]["evaluated"], 1)

    def test_flowchart_terminal_recovery_requires_a_unique_generated_pair_and_geometric_support(self):
        ends = node_rect("a_x", -20, 0, 20, 40) + node_rect("b", 100, 0, 40, 40)
        marker = arrow_marker('refX="10" refY="5" markerWidth="11" markerHeight="11" orient="auto"')
        generated = edge("L_a_x_b_0", "M0 20 H80", 'data-edge="true" class="flowchart-link" marker-end="url(#arrow)"')
        for diagram, hits in ((ends + generated, 1), (ends + generated.replace("H80", "H60"), 0),
                              (ends + generated + node_rect("a", 300, 0, 20, 40) + node_rect("x_b", 400, 0, 20, 40), 0)):
            report = self.audit(marker + diagram, 'aria-roledescription="flowchart-v2"')
            self.assertEqual(report["counts"]["by_rule"]["A15"], hits)
            coverage = report["coverage"]["A15"]["checks"]["marker_tip_clearance"]
            self.assertEqual((coverage["evaluated"], coverage["skipped"]), (hits, 1 - hits))

    def test_marker_transform_respects_explicit_orientation_and_viewport_aspect_ratio(self):
        attrs = 'viewBox="0 0 10 10" refX="5" refY="5" markerWidth="20" markerHeight="10" orient="90deg"'
        shaft = edge("route", "M20 30 H60", 'marker-end="url(#arrow)" data-target="end"')
        target = node_rect("end", 40, 40, 40, 40)
        for preserve, floaters in (("none", []), ("xMidYMid meet", [5.0])):
            marker = arrow_marker(f'{attrs} preserveAspectRatio="{preserve}"')
            report = self.audit(target + shaft + marker)
            issues = [i for i in report["issues"] if i["rule"] == "A15"]
            self.assertEqual([(i["code"], i["measurements"]["signed_distance"]) for i in issues],
                             [("ARROW_FLOATING", gap) for gap in floaters])

    def test_marker_burial_uses_visible_arrow_length_when_the_viewport_clips_its_tail(self):
        attrs = 'refX="10" refY="5" orient="auto" markerWidth="10" markerHeight="10"'
        drawing = '<path d="M-10 0 L10 5 L-10 10 Z"/>'
        shaft = edge("route", "M0 20 H106", 'marker-end="url(#arrow)" data-target="end"')
        target = node_rect("end", 100, 0, 40, 40)
        clipped = self.audit(target + shaft + arrow_marker(attrs, drawing))
        issue, = [i for i in clipped["issues"] if i["rule"] == "A15"]
        self.assertEqual((issue["code"], issue["measurements"]["limit"]), ("ARROW_BURIED", 4.5))
        self.assertNotIn("ARROW_BURIED", self.codes(target + shaft + arrow_marker(attrs + ' overflow="visible"', drawing)))

    def test_start_marker_uses_its_carrier_and_composes_marker_and_shaft_transforms(self):
        marker = arrow_marker('refX="3" refY="5" orient="auto-start-reverse" overflow="visible"',
                              '<g transform="translate(2 0)"><path d="M0 0 L10 5 L0 10 Z"/></g>')
        geometry = (node_rect("source", -40, -20, 40, 40) + edge("route", "M18 0 H70", 'id="shaft" data-source="source"')
                    + '<path aria-hidden="true" data-merman-marker-for="shaft" fill="none" stroke="none" '
                      'stroke-width="2" d="M18 0 H70" marker-start="url(#arrow)"/>')
        for translation, floating in ((0, False), (3, True)):
            body = geometry.replace('M18 0 H70', f'M{18 + translation} 0 H70')
            report = self.audit(marker + f'<g transform="translate(20 30) rotate(90) scale(3 2)">{body}</g>')
            issues = [i for i in report["issues"] if i["rule"] == "A15"]
            self.assertEqual([i["code"] for i in issues], ["ARROW_FLOATING"] if floating else [])
            if floating:
                self.assertEqual(issues[0]["measurements"]["signed_distance"], 9)

    def test_c4_terminal_carrier_requires_one_matching_shaft_in_its_paint_group(self):
        marker = arrow_marker('refX="10" refY="5" markerWidth="11" markerHeight="11" orient="auto"')
        line = 'M0 20 H90'
        first = edge("first", line, 'data-target="end"')
        second = edge("second", line, 'data-target="end"')
        carrier = (f'<path class="c4-relation-markers" d="{line}" stroke-opacity="0" fill="none" '
                   'marker-end="url(#arrow)"/>')
        body = marker + node_rect("end", 100, 0, 40, 40)
        report = self.audit(body + f'<g>{first}{carrier}</g><g>{second}</g>')
        self.assertEqual([i["elements"][0] for i in report["issues"] if i["code"] == "ARROW_FLOATING"], ["first"])
        report = self.audit(body + f'<g>{first}{second}{carrier}</g>')
        coverage = report["coverage"]["A15"]["checks"]["marker_tip_clearance"]
        self.assertEqual(coverage["reasons"], {"Marker carrier has no unique connection shaft": 1})

    def test_marker_normal_alignment_warns_on_a_flat_face_and_skips_an_ambiguous_corner(self):
        marker = arrow_marker('refX="10" refY="5" markerWidth="11" markerHeight="11" orient="auto"')
        shaft = edge("route", "M97 -18 C97 -18 99.9 1 100 2", 'marker-end="url(#arrow)" data-target="end"')
        for top, warn in ((-20, True), (2, False)):
            report = self.audit(marker + shaft + node_rect("end", 100, top, 40, 60))
            issues = [i for i in report["issues"] if i["rule"] == "A15"]
            self.assertEqual([(i["code"], i["severity"]) for i in issues],
                             [("ARROW_MISALIGNED", "warning")] if warn else [])
            coverage = report["coverage"]["A15"]["checks"]["marker_normal_alignment"]
            self.assertEqual((coverage["evaluated"], coverage["skipped"]), (1, 0) if warn else (0, 1))

    def test_marker_coverage_requires_unique_owners_and_an_unclipped_directional_tip(self):
        pointed = arrow_marker('refX="10" refY="5" markerWidth="11" markerHeight="11" orient="auto"')
        round_marker = arrow_marker('markerWidth="11" markerHeight="11"', '<circle cx="5" cy="5" r="5"/>')
        target = node_rect("end", 100, 0, 40, 40)
        shaft = edge("route", "M0 20 H100", 'marker-end="url(#arrow)" data-target="end"')
        trials = (
            (pointed + shaft + target + target, "Terminal owner is missing or ambiguous"),
            (round_marker + shaft + target, "Marker has no unique directional tip"),
            (pointed.replace('markerWidth="11"', 'markerWidth="9"') + shaft + target,
             "Marker viewport clips the geometric tip"),
            (clip("M0 0 H80 V40 H0 Z") + pointed + shaft.replace('/>', ' clip-path="url(#cl)"/>') + target,
             "Shaft clip obscures the marker tip"),
        )
        for diagram, reason in trials:
            with self.subTest(reason=reason):
                report = self.audit(diagram)
                self.assertEqual(report["counts"]["by_rule"]["A15"], 0)
                coverage = report["coverage"]["A15"]["checks"]["marker_tip_clearance"]
                self.assertEqual(coverage["reasons"], {reason: 1})

    def test_marker_clearance_accounts_for_the_painted_node_border(self):
        marker = arrow_marker('refX="10" refY="5" markerWidth="11" markerHeight="11" orient="auto"')
        body = node_rect("end", 100, 0, 40, 40, 'stroke="black" stroke-width="1.25"')
        split = ('<g class="node" data-id="end"><g>'
                 '<path d="M100 0 H140 V40 H100 Z"/><path fill="none" stroke="black" '
                 'stroke-width="1.25" d="M100 0 V40 M140 0 V40"/></g></g>')
        for target in (body, split):
            for end, expected in ((96, []), (90, [9.375])):
                shaft = edge("route", f"M0 20 H{end}", 'marker-end="url(#arrow)" data-target="end"')
                report = self.audit(marker + shaft + target)
                hits = [i["measurements"]["signed_distance"] for i in report["issues"] if i["code"] == "ARROW_FLOATING"]
                self.assertEqual(hits, expected)
                self.assertEqual(report["coverage"]["A15"]["checks"]["marker_tip_clearance"]["evaluated"], 1)

    def test_arrow_to_a_container_border_can_approach_from_the_inside(self):
        body = ('<g data-et="cluster" data-id="box"><rect width="100" height="100" '
                'stroke="black" stroke-width="1.25"/>' + node_rect("member", 30, 30, 20, 20) + '</g>')
        marker = arrow_marker('refX="10" refY="5" markerWidth="11" markerHeight="11" orient="auto"')
        attrs = 'marker-end="url(#arrow)" data-source="member" data-target="box"'
        control = self.audit(body + marker + edge("inside", "M50 40 H96", attrs))
        self.assertEqual(control["counts"]["by_rule"]["A15"], 0)
        self.assertEqual(control["coverage"]["A15"]["checks"]["marker_normal_alignment"]["evaluated"], 1)
        detached = self.audit(body + marker + edge("inside", "M50 40 H90", attrs))
        issue, = [i for i in detached["issues"] if i["rule"] == "A15"]
        self.assertEqual((issue["code"], issue["measurements"]["signed_distance"]), ("ARROW_FLOATING", 9.375))

    def test_separate_cluster_paint_passes_keep_the_named_boundary(self):
        layers = (
            '<g class="root"><g class="clusters"><g class="cluster" data-merman-theme-depth="container">'
            '<rect width="100" height="100" rx="10"/></g></g></g>'
            '<g class="root"><g class="clusters"><g class="cluster" data-et="cluster" data-id="box">'
            '<g class="cluster-label" transform="translate(10 10)"><text>Box</text></g>'
            '</g></g></g>'
        )
        outsiders = node_rect("a", -35, 40, 20, 20) + node_rect("b", 130, 40, 20, 20)
        shaft = edge("route", "M-15 50 H130", 'data-source="a" data-target="b"')
        for transform, expected in (('translate(10 10)', [['route', 'box']]), ('translate(300 10)', [])):
            body = layers.replace('translate(10 10)', transform) + outsiders + shaft
            report = self.audit(body, 'aria-roledescription="flowchart-v2"')
            hits = [i["elements"] for i in report["issues"] if i["code"] == "FOREIGN_CLUSTER_CROSSING"]
            self.assertEqual(hits, expected)
            coverage = report["coverage"]["A14"]["checks"]["container_crossings"]
            self.assertEqual((coverage["evaluated"], coverage["skipped"]), (1, 0) if expected else (0, 1))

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

    def test_parallel_tracks_distinguish_occurrences_with_the_same_data_id(self):
        dom_ids = ("edge-a", "edge-b", "edge-c")
        report = self.audit("".join(
            edge("shared", f"M0 {y} H80", f'id="{dom_id}"')
            for y, dom_id in zip((0, 2, 4), dom_ids)
        ))
        issues = [issue for issue in report["issues"] if issue["code"] == "PARALLEL_TRACKS"]
        pairs = [{dom_id for dom_id in dom_ids if any(dom_id in name for name in issue["elements"])}
                 for issue in issues]
        self.assertCountEqual(pairs, [{"edge-a", "edge-b"}, {"edge-a", "edge-c"}, {"edge-b", "edge-c"}])
        self.assertEqual(report["coverage"]["A01"]["checks"]["track_spacing"]["evaluated"], 3)

    def test_track_pairs_do_not_rescan_long_offset_sequences(self):
        segments = 1000
        long_track = edge("long", "M0 0" + " h2" * segments)
        peers = "".join(edge(f"peer-{i}", f"M{2020 + i * 20} 1h16") for i in range(20))
        offsets_read = 0

        def count_offsets(extreme):
            def measured(*args, **kwargs):
                nonlocal offsets_read
                if len(args) == 1 and isinstance(args[0], tuple) and len(args[0]) >= segments:
                    offsets_read += len(args[0])
                return extreme(*args, **kwargs)

            return measured

        with (
            patch.object(aesthetic, "min", count_offsets(builtins.min), create=True),
            patch.object(aesthetic, "max", count_offsets(builtins.max), create=True),
        ):
            report = self.audit(long_track + peers)
        self.assertEqual(report["counts"]["errors"], 0)
        self.assertEqual(report["coverage"]["A01"]["checks"]["track_spacing"]["evaluated"], 21)
        self.assertLessEqual(offsets_read, 4 * (segments + 1))

    def test_long_dash_gaps_do_not_create_a_parallel_track_witness(self):
        report = self.audit(edge("one", "M0 0 H100") + edge(
            "two", "M0 2 H100", 'style="stroke-dasharray: 1 99"'))
        self.assertEqual(report["counts"]["by_rule"]["A01"], 0)
        self.assertEqual(report["coverage"]["A01"]["status"], "unmeasured")

    def test_shared_port_fanout_is_excluded_without_hiding_interior_overlap(self):
        source = 'data-source="source"'
        for resolved in (False, True):
            targets = (' data-target="one"', ' data-target="two"') if resolved else ("", "")
            one = edge("one", "M0 0 H100", source + targets[0])
            for far in (False, True):
                with self.subTest(resolved=resolved, far=far):
                    route = "M0 0 V2 H60 V40" if far else "M0 0 V2 H16 V40"
                    two = edge("two", route, source + targets[1])
                    self.assertEqual("PARALLEL_TRACKS" in self.codes(one + two), far)

    def test_shared_track_prefix_ignores_marker_trim_after_the_split(self):
        nodes = ('<g class="node" data-id="hub"><rect x="-20" y="-10" width="20" height="20"/></g>'
                 '<g class="node" data-id="one-leaf"><rect x="80" y="70" width="20" height="20"/></g>'
                 '<g class="node" data-id="two-leaf"><rect x="60" y="-45" width="20" height="20"/></g>')
        one = edge("one", "M0 0 V20 Q0 40 20 40 H90 V70",
                   'style="stroke-dasharray: 0 0 148 4; stroke-dashoffset: 0"')
        two = edge("two", "M0 0 V20 Q0 39.99999999999999 20 39.99999999999999 H45 H70 V-25",
                   'style="stroke-dasharray: 0 0 163 4; stroke-dashoffset: 0"')
        report = self.audit(nodes + one + two)
        self.assertEqual(report["counts"]["by_rule"]["A01"], 0)
        self.assertEqual(report["coverage"]["A01"]["checks"]["track_spacing"]["evaluated"], 2)

    def test_shared_track_suffix_reaches_the_same_target_anchor(self):
        one = edge("one", "M25 -40 V0 H100", 'data-source="one" data-target="hub"')
        two = edge("two", "M55 50 V0 H80 H100", 'data-source="two" data-target="hub"')
        self.assertNotIn("PARALLEL_TRACKS", self.codes(one + two))

    def test_same_endpoint_pair_cannot_exempt_a_shared_run(self):
        nodes = ('<g class="node" data-id="hub"><rect x="-20" y="-10" width="20" height="20"/></g>'
                 '<g class="node" data-id="leaf"><rect x="60" y="40" width="50" height="20"/></g>')
        for first, second, source, target in (
            ("M0 0 H100 V40", "M0 0 H70 V40", "hub", "leaf"),
            ("M100 40 V0 H0", "M70 40 V0 H0", "leaf", "hub"),
        ):
            for declared in (True, False):
                with self.subTest(source=source, declared=declared):
                    attrs = f'data-source="{source}" data-target="{target}"' if declared else ""
                    report = self.audit(nodes + edge("one", first, attrs) + edge("two", second, attrs))
                    issues = [i for i in report["issues"] if i["rule"] == "A01"]
                    self.assertEqual([(i["code"], i["measurements"]["overlap"]) for i in issues],
                                     [("PARALLEL_TRACKS", 52.0)])

    def test_unresolved_far_endpoint_cannot_exempt_a_shared_run(self):
        nodes = ('<g class="node" data-id="hub"><rect x="-20" y="-10" width="20" height="20"/></g>'
                 '<g class="cluster" data-id="cluster"><rect x="60" y="40" width="50" height="20"/>'
                 '<g class="node" data-id="leaf"><rect x="80" y="45" width="10" height="10"/></g></g>')
        for first, second, far in (
            ("M0 0 H100 V40", "M0 0 H70 V40", "target"),
            ("M100 40 V0 H0", "M70 40 V0 H0", "source"),
        ):
            declared = f'data-{far}="cluster"'
            for first_attrs, second_attrs in (("", ""), (declared, ""), ("", declared)):
                with self.subTest(far=far, first_attrs=first_attrs, second_attrs=second_attrs):
                    report = self.audit(nodes + edge("one", first, first_attrs) + edge("two", second, second_attrs))
                    issues = [i for i in report["issues"] if i["rule"] == "A01"]
                    self.assertEqual([(i["code"], i["measurements"]["overlap"]) for i in issues],
                                     [("PARALLEL_TRACKS", 52.0)])

    def test_shared_track_exclusion_retains_nearby_rejoined_and_reverse_runs(self):
        one = edge("one", "M0 0 H100 V30", 'data-source="hub" data-target="one"')
        for route in (
            "M0 0 H40 V2 H90 V-40",
            "M0 0 H40 V20 H55 V0 H90 V-40",
            "M0 0 H80 H35 V-40",
            "M0 2 H10 V0 H75 V-40",
            "M0 0 Q35 .04 70 0 V-40",
            "M0 0 H100 V30",
            "M0 0 H55",
        ):
            with self.subTest(route=route):
                two = edge("two", route, 'data-source="hub" data-target="two"')
                self.assertIn("PARALLEL_TRACKS", self.codes(one + two))
        other = edge("two", "M70 -40 V0 H0", 'data-source="two" data-target="hub"')
        self.assertIn("PARALLEL_TRACKS", self.codes(one + other))

    def test_shared_track_curve_matching_stops_on_a_real_offset(self):
        one = edge("one", "M0 0 V20 Q0 40 20 40 H90 V70", 'data-source="hub" data-target="one"')
        two = edge("two", "M0 0 V20 Q0 40.001 20 40.001 H70 V-25", 'data-source="hub" data-target="two"')
        self.assertIn("PARALLEL_TRACKS", self.codes(one + two))

    def test_track_spacing_requires_sustained_overlap_at_the_end_of_a_shaft(self):
        one = edge("one", "M0 -20 V0 H80")
        for overlap in (0, 8, 12, 20):
            with self.subTest(overlap=overlap):
                two = edge("two", f"M{80 - overlap} 20 V0 H110")
                self.assertEqual("PARALLEL_TRACKS" in self.codes(one + two), overlap >= 12)

    def test_shared_track_exclusion_stops_inside_a_nearly_parallel_run(self):
        one = edge("one", "M0 0 H120 V40", 'data-source="hub" data-target="one"')
        two = edge("two", "M0 0 H70 L120 2 V-40", 'data-source="hub" data-target="two"')
        for scale in (1, -1):
            with self.subTest(scale=scale):
                report = self.audit(f'<g transform="scale({scale} 1)">{one}{two}</g>')
                overlaps = [i["measurements"]["overlap"] for i in report["issues"] if i["rule"] == "A01"]
                self.assertEqual(overlaps, [50])

    def test_shared_track_collinearity_uses_the_original_straight_segment(self):
        one = edge("one", "M0 0 H100 V40", 'data-source="hub" data-target="one"')
        steps = "".join(f" L{x} {x * 2e-8}" for x in range(1, 71))
        two = edge("two", "M0 0" + steps + " V-40", 'data-source="hub" data-target="two"')
        self.assertIn("PARALLEL_TRACKS", self.codes(one + two))

    def test_shared_track_requires_compatible_visible_stroke(self):
        one = edge("one", "M0 0 H100 V40", 'data-source="hub" data-target="one"')
        for style in (
            "stroke:red", "stroke-width:2", "stroke-opacity:0.5", "stroke-linecap:round",
            "stroke-linejoin:bevel", "stroke-dasharray:2 2",
            "stroke-dasharray:0 0 30 4",
            "stroke-dasharray:0 0 100 4; stroke-dashoffset:-4",
        ):
            with self.subTest(style=style):
                two = edge("two", "M0 0 H70 V-40", f'data-source="hub" data-target="two" style="{style}"')
                self.assertIn("PARALLEL_TRACKS", self.codes(one + two))

    def test_shared_track_exclusion_requires_a_visible_chain_from_the_anchor(self):
        attrs = 'data-source="hub" clip-path="url(#cl)"'
        one = edge("one", "M0 0 H100 V40", attrs + ' data-target="one"')
        two = edge("two", "M0 0 H70 V-40", attrs + ' data-target="two"')
        for region, overlap in (
            ("M-10 -60 H20 V60 H-10 Z M35 -60 H110 V60 H35 Z", 35),
            ("M25 -60 H110 V60 H25 Z", 45),
        ):
            with self.subTest(region=region):
                report = self.audit(clip(region) + one + two)
                overlaps = [i["measurements"]["overlap"] for i in report["issues"] if i["rule"] == "A01"]
                self.assertEqual(overlaps, [overlap])

    def test_shared_track_requires_compatible_clipping_even_with_the_same_centerline(self):
        half = clip("M-10 0 H110 V60 H-10 Z")
        one = edge("one", "M0 0 H100 V40", 'data-source="hub" data-target="one" clip-path="url(#cl)"')
        two = edge("two", "M0 0 H70 V-40", 'data-source="hub" data-target="two"')
        self.assertIn("PARALLEL_TRACKS", self.codes(half + one + two))

    def test_an_unrelated_node_does_not_exempt_short_overlapping_tracks(self):
        body = '<g class="node" transform="translate(0 40)"><rect width="30" height="20"/></g>'
        one = edge("one", "M0 0 H32")
        two = edge("two", "M0 0 H32")
        self.assertIn("PARALLEL_TRACKS", self.codes(body + one + two))

    def test_rounded_corner_requires_real_orthogonal_arms(self):
        sharp = edge("sharp", "M0 0 H40 V40")
        for radius in (10, 20):
            for curve in (f'A{radius} {radius} 0 0 1 {40 + radius} {radius}',
                          f'Q{40 + radius} 0 {40 + radius} {radius}'):
                with self.subTest(curve=curve):
                    smooth = edge("rounded", f"M0 0 H40 {curve} V40", 'transform="translate(150 0)"')
                    self.assertIn("MIXED_CORNERS", self.codes(sharp + smooth))
                    path = self.write(smooth)
                    root, _ = aesthetic.read_svg(path)
                    report = aesthetic.audit_tree(path, root, witnesses={"max_rounded_arm": 14})
                    self.assertEqual([i["code"] for i in report["issues"]],
                                     ["OVERSIZED_CORNER"] if radius > 14 else [])
        sweep = edge("sweep", "M150 0 C170 0 180 40 200 40")
        self.assertNotIn("MIXED_CORNERS", self.codes(sharp + sweep))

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
        second_hole = "M80 5 H95 V35 H80 Z"
        report = self.audit(clip(FRAME + HOLE + second_hole) + host + foreign + caption,
                            'aria-roledescription="c4"')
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

    def test_translucent_html_and_conditional_css_do_not_hide_a_crossing(self):
        shaft = edge("shaft", "M0 20 H100")
        for style in ('opacity: .8', 'background-color: rgb(255 255 255 / 80%)'):
            with self.subTest(style=style):
                caption = label().replace('<div xmlns', f'<div style="{style}" xmlns')
                if style.startswith("opacity"):
                    caption = caption.replace('>caption</div>', '><p style="background: white">caption</p></div>')
                self.assertIn("EDGE_THROUGH_LABEL", self.codes(shaft + caption))
        conditional = '<style>@media print {.edgeLabel p{background:white}}</style>'
        self.assertIn("EDGE_THROUGH_LABEL", self.codes(
            conditional + shaft + label().replace('>caption</div>', '><p>caption</p></div>')))

    def test_swimlane_native_caption_uses_the_sibling_plate_footprint(self):
        shaft = edge("shaft", "M0 20 H100")
        plate = ('<rect class="merman-edge-label-background" x="27" y="8" width="46" height="24" '
                 'rx="4" fill="#F8FAFC" fill-opacity=".88"/>')
        caption = ('<g class="edgeLabel label" data-id="different" data-et="edge-label" '
                   'transform="translate(50 20)"><rect width="0.1" height="0.1"/>'
                   '<g class="label"><rect class="background"/><text>caption</text></g></g>')
        self.assertIn("EDGE_THROUGH_LABEL", self.codes(
            shaft + '<g class="edgeLabels">' + plate + caption + '</g>', 'aria-roledescription="swimlane"'))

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

    def test_route_shape_does_not_require_authored_endpoints(self):
        self.assertIn("SELF_INTERSECTION", self.codes(edge("crossing", "M0 0 L40 40 H0 L40 0")))
        self.assertIn("SELF_INTERSECTION", self.codes(edge("overlap", "M0 0 H45 V12 H10 V0 H60")))
        self.assertIn("BACKTRACK", self.codes(edge("tiny", "M0 0 H25 H24.8 V20")))
        self.assertNotIn("SELF_INTERSECTION", self.codes(edge("closed", "M0 0 H40 V20 H0 Z")))
        report = self.audit(edge("sketch", "M0 0 H40 M0 1 H40"))
        for check in ("backtrack", "self_intersection", "hairpin"):
            self.assertEqual(report["coverage"]["A04"]["checks"][check]["evaluated"], 0)

    def test_orthogonal_route_witness_checks_tangents_and_interior_segments(self):
        for shaft, fallback in (
            (edge("audit", "M0 0 H40 A10 10 0 0 1 50 10 V40"), False),
            (edge("audit", "M0 0 H40 C46 0 50 4 50 10 V40"), False),
            (edge("audit", "M0 0 C13 1 27 2 40 3"), True),
            (edge("audit", "M0 0 H10 C23 0 37 3 50 3 H60"), True),
            (edge("audit", "M0 0 C-20 0 20 40 20 20"), True),
            ('<polyline class="edge" id="audit" points="0,0 40,0 50,8 80,8" stroke="black"/>', True),
        ):
            with self.subTest(shaft=shaft):
                path = self.write(shaft)
                root, _ = aesthetic.read_svg(path)
                report = aesthetic.audit_tree(path, root, witnesses={"orthogonal_routes": ["audit"]})
                self.assertEqual(report["coverage"]["A04"]["checks"]["orthogonal_route"]["evaluated"], 1)
                self.assertEqual("DIAGONAL_ROUTE_FALLBACK" in {i["code"] for i in report["issues"]}, fallback)
        sketch = "M0 0 Q20 1 40 0 M0 0 Q20 -1 40 0"
        for end_y in (0, 3):
            receipt = base64.b64encode(json.dumps([{"x": 0, "y": 0}, {"x": 40, "y": end_y}]).encode()).decode()
            path = self.write(edge("audit", sketch, f'data-points="{receipt}"'))
            root, _ = aesthetic.read_svg(path)
            report = aesthetic.audit_tree(path, root, witnesses={"orthogonal_routes": ["audit"]})
            self.assertEqual(report["coverage"]["A04"]["checks"]["orthogonal_route"]["evaluated"], 1)
            self.assertEqual(bool(report["issues"]), end_y != 0)

    def test_view_box_requires_resolved_dash_ink_inside_the_viewport(self):
        for data, style, count in (
            ("M0 5 H8", 'stroke-dasharray="0 10"', 0),
            ("M0 5 H8", 'stroke-dasharray="0 10" pathLength="50"', 0),
            ("M0 5 Q4 8 8 5", 'stroke-dasharray="0 10"', 0),
            ("M-20 5 H20", 'stroke-dasharray="10 100"', 0),
            ("M-5 5 H20", 'stroke-dasharray="10 100"', 1),
            ("M0 5 H8", 'stroke-dasharray="0 0"', 1),
            ("M0 5 H8", 'stroke-dasharray="0 0" pathLength="50"', 1),
        ):
            with self.subTest(data=data, style=style):
                path = self.write(edge("route", data, style))
                root, _ = aesthetic.read_svg(path)
                report = aesthetic.audit_tree(path, root, view_box=(0, 0, 10, 10), check_geometry=False)
                self.assertEqual(report["visible_shafts"], count)
                self.assertEqual([issue["code"] for issue in report["issues"]], [] if count else ["NO_VISIBLE_SHAFTS"])

    def test_solid_node_intersection_uses_contours_and_endpoint_identity(self):
        body = '<g class="node" data-id="node" transform="translate(50 20)"><circle r="10" fill="gray"/></g>'
        for target, y, hit in (("target", 20, True), ("node", 20, False), ("target", 30, False)):
            with self.subTest(target=target, y=y):
                shaft = edge("edge", f"M0 {y} H100", f'data-source="source" data-target="{target}"')
                self.assertEqual("EDGE_THROUGH_NODE" in self.codes(shaft + body), hit)

    def test_real_node_contour_and_terminal_contacts_need_no_edge_metadata(self):
        body = ('<g class="node" data-id="Gate" data-et="node" transform="translate(55 25)">'
                '<polygon class="label-container" points="0,-10 15,0 0,10 -15,0" fill="gray"/></g>')
        self.assertIn("EDGE_THROUGH_NODE", self.codes(edge("audit", "M0 25 H100") + body))
        self.assertNotIn("EDGE_THROUGH_NODE", self.codes(edge("terminal", "M0 25 H40.05") + body))
        self.assertNotIn("EDGE_THROUGH_NODE", self.codes(edge("outside", "M0 36 H100") + body))
        self.assertIn("EDGE_THROUGH_NODE", self.codes(
            edge("audit", "M0 25 H100") + body.replace('fill="gray"', 'fill="gray" opacity=".65"')))
        clipped_body = body.replace('<polygon ', '<polygon clip-path="url(#cl)" ')
        self.assertIn("EDGE_THROUGH_NODE", self.codes(
            clip("M-8 -5 H8 V5 H-8 Z") + edge("audit", "M0 25 H100") + clipped_body))
        self.assertNotIn("EDGE_THROUGH_NODE", self.codes(
            clip("M-8 -5 H8 V-2 H-8 Z") + edge("audit", "M0 25 H100") + clipped_body))

    def test_architecture_group_wire_uses_declared_junction_ownership(self):
        junction = ('<g class="architecture-junction" data-id="bus" transform="translate(46 16)">'
                    '<g><rect width="8" height="8" fill="gray"/></g></g>')
        group_edge = edge("group-edge", "M80 20 H120 M50 20 H80", 'data-source="bus" data-target="sink"')
        crossing = edge("crossing", "M50 0 V40", 'data-source="other" data-target="sink"')
        report = self.audit(group_edge + crossing + junction, 'aria-roledescription="architecture"')
        issues = [issue for issue in report["issues"] if issue["rule"] == "A05"]
        self.assertEqual([(i["code"], i["elements"], i["measurements"]) for i in issues],
                         [("EDGE_THROUGH_NODE", ["crossing", "bus"], {"exposed_length": 8.0})])
        self.assertEqual(report["coverage"]["A05"]["checks"]["edge_through_node"]["evaluated"], 1)

    def test_architecture_zero_size_junction_is_distinct_from_missing_geometry(self):
        crossing = edge("crossing", "M0 20 H100", 'data-source="other" data-target="sink"')
        for body, known_zero in (
            ('<rect width="0" height="0" fill-opacity="0"/>', True),
            ('<rect width="0" height="10%"/>', False),
            ('<rect width="0"/>', False),
            ("", False),
        ):
            with self.subTest(body=body):
                junction = ('<g class="architecture-junction" data-id="bus" transform="translate(50 20)">'
                            f'<g>{body}</g></g>')
                report = self.audit(crossing + junction, 'aria-roledescription="architecture"')
                self.assertEqual(report["issues"], [])
                collision = report["coverage"]["A05"]["checks"]["edge_through_node"]
                size = report["coverage"]["A07"]["checks"]["junction_size"]
                self.assertEqual((collision["status"], collision["skipped"]),
                                 ("not_applicable", 0) if known_zero else ("unmeasured", 1))
                self.assertEqual((size["status"], size["evaluated"], size["skipped"]),
                                 ("measured", 1, 0) if known_zero else ("unmeasured", 0, 1))

    def test_container_title_uses_its_emitted_label_footprint(self):
        title = ('<g data-et="cluster" data-id="group"><g class="cluster-label" transform="translate(40 15)">'
                 '<foreignObject width="30" height="20"><div>Title</div></foreignObject></g></g>')
        self.assertIn("EDGE_THROUGH_TITLE", self.codes(edge("audit", "M0 25 H100") + title))
        self.assertNotIn("EDGE_THROUGH_TITLE", self.codes(edge("audit", "M0 50 H100") + title))

    def test_labeled_loop_length_and_junction_size(self):
        endpoints = 'data-source="same" data-target="same"'
        for length in (8, 18):
            self.assertEqual("SHORT_LABELED_LOOP" in self.codes(
                edge("loop", f"M0 0 H{length}", endpoints) + label("loop")), length < 16)
        for width in (56, 57):
            junction = (f'<g class="architecture-junction" transform="rotate(35)">'
                        f'<g><rect width="{width}" height="14"/></g></g>')
            self.assertEqual("OVERSIZED_JUNCTION" in self.codes(junction), width > 56)

    def test_oversized_stadium_is_a_failure(self):
        for height in (84, 85, 300):
            node = f'<g class="node stadium"><rect width="350" height="{height}" rx="{height / 2}"/></g>'
            report = self.audit(node)
            self.assertEqual(report["coverage"]["A07"]["checks"]["stadium_height"]["evaluated"], 1)
            self.assertEqual(any(i["code"] == "OVERSIZED_STADIUM" for i in report["issues"]), height > 84)

    def test_standalone_stadiums_use_rects_arcs_and_sampled_caps(self):
        sampled = []
        for center, start in ((60, -math.pi / 2), (0, math.pi / 2)):
            for index in range(50):
                angle = start + index * math.pi / 49
                sampled.append(f"{center + 200 * math.cos(angle):.9f} {200 * math.sin(angle):.9f}")
        for shape in (
            '<rect width="160" height="100" ry="50"/>',
            '<path d="M0 -50 H60 A50 50 0 0 1 60 50 H0 A50 50 0 0 1 0 -50 Z"/>',
            '<path d="M0 -200 L' + ' L'.join(sampled) + ' Z"/>',
        ):
            with self.subTest(shape=shape[:60]):
                node = f'<g class="node" transform="rotate(30) scale(.5 1)">{shape}</g>'
                report = self.audit(node)
                self.assertEqual({i["code"] for i in report["issues"]},
                                 {"STADIUM_PROPORTION", "OVERSIZED_STADIUM"})
                coverage = report["coverage"]["A07"]["checks"]
                self.assertEqual(coverage["stadium_height"]["evaluated"], 1)
                self.assertEqual(coverage["stadium_proportion"]["evaluated"], 1)

    def test_unmarked_vertical_stadiums_are_audited(self):
        for shape in (
            '<rect width="80" height="100" rx="40" ry="40"/>',
            '<rect width="80" height="100" rx="56" ry="40"/>',
            '<rect width="80" height="100" rx="50" ry="50"/>',
            '<path d="M0 40 A40 40 0 0 1 80 40 V60 A40 40 0 0 1 0 60 Z"/>',
        ):
            with self.subTest(shape=shape):
                report = self.audit(f'<g class="node" id="capsule">{shape}</g>')
                issues = {i["code"]: i["measurements"] for i in report["issues"]}
                self.assertEqual(issues, {
                    "STADIUM_PROPORTION": {"width": 80.0, "height": 100.0},
                    "OVERSIZED_STADIUM": {"height": 100.0},
                })
                coverage = report["coverage"]["A07"]["checks"]
                self.assertEqual(coverage["stadium_height"]["evaluated"], 1)
                self.assertEqual(coverage["stadium_proportion"]["evaluated"], 1)

    def test_native_compact_checks_stadium_rects_in_the_node_layer(self):
        rect = '<rect width="80" height="100" rx="50" ry="50"/>'
        report = self.audit(f'<g data-scene-role="depth">{rect}</g>'
                            f'<g data-scene-role="node">{rect}<text>Terminal</text></g>')
        self.assertEqual({i["code"] for i in report["issues"]},
                         {"STADIUM_PROPORTION", "OVERSIZED_STADIUM"})
        self.assertEqual(report["coverage"]["A07"]["checks"]["stadium_height"]["evaluated"], 1)

    def test_standalone_stadiums_exclude_other_rounded_bodies(self):
        for shape in (
            '<rect width="160" height="100" rx="6"/>',
            '<rect width="80" height="100" rx="40" ry="50"/>',
            '<rect width="100" height="100" rx="50"/>',
            '<ellipse rx="80" ry="50"/>',
            '<path d="M0 50 A50 50 0 0 1 100 50 A50 50 0 0 1 0 50 Z"/>',
            '<path d="M0 0 H60 A50 50 0 0 1 60 100 H0 Z"/>',
            '<path d="M0 0 H60 L110 50 L60 100 H0 L-50 50 Z"/>',
        ):
            with self.subTest(shape=shape):
                report = self.audit(f'<g class="node">{shape}</g>')
                self.assertEqual(report["coverage"]["A07"]["status"], "not_applicable")

    def test_stadium_inference_is_limited_to_stadium_diagram_families(self):
        node = '<g class="node"><rect width="80" height="100" rx="40"/></g>'
        for diagram, applies in (("flowchart-v2", True), ("block", True), ("usecase", False)):
            with self.subTest(diagram=diagram):
                report = self.audit(node, f'aria-roledescription="{diagram}"')
                proportion = report["coverage"]["A07"]["checks"]["stadium_proportion"]
                self.assertEqual(proportion["evaluated"], int(applies))

    def test_stadium_metadata_identifies_a_body_without_inferable_caps(self):
        node = ('<g class="node" data-merman-shape="stadium" id="terminal">'
                '<path class="label-container" d="M0 0 H80 V100 H0 Z"/></g>')
        self.assertEqual(self.codes(node, 'aria-roledescription="swimlane"'),
                         {"STADIUM_PROPORTION", "OVERSIZED_STADIUM"})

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

    def test_missing_and_stroke_scaled_markers(self):
        shaft = edge("edge", "M0 0 H100", 'marker-end="url(#marker)" stroke-width="8"')
        self.assertIn("INVALID_MARKER_REFERENCE", self.codes(shaft))
        for width in (1, 3, 9):
            marker = f'<marker id="marker" markerUnits="strokeWidth" markerWidth="{width}"/>'
            self.assertEqual("MARKER_WIDTH_RATIO" in self.codes(marker + shaft), width != 3)

    def test_standalone_markers_use_the_width_of_the_shaft_dom_id(self):
        marker = '<marker id="arrow" markerUnits="userSpaceOnUse" markerWidth="42"/>'
        thin = edge("shared", "M0 160 H100", 'id="thin-shaft" style="stroke-width:10px"')
        wide = edge("shared", "M0 20 H100",
                    'id="wide-shaft" style="stroke-width:64px" clip-path="url(#cl)"')
        carrier = ('<path d="M0 20 H100" fill="none" stroke="none" aria-hidden="true" '
                   'marker-end="url(#arrow)" data-merman-marker-for="wide-shaft"/>')
        svg = clip(FRAME + HOLE) + carrier + thin + wide
        report = self.audit(marker + svg)
        issue, = [issue for issue in report["issues"] if issue["code"] == "MARKER_WIDTH_RATIO"]
        self.assertEqual(issue["elements"], ["wide-shaft", "arrow"])
        self.assertEqual(issue["measurements"], {"ratio": 0.656, "marker_width": 42, "stroke_width": 64})
        self.assertEqual(report["visible_shafts"], 2)
        covered = report["coverage"]["A08"]["checks"]["thick_markers"]
        self.assertEqual((covered["status"], covered["evaluated"]), ("measured", 1))

        control = self.audit(marker.replace('markerWidth="42"', 'markerWidth="90"') + svg)
        self.assertEqual(control["counts"]["by_rule"]["A08"], 0)
        self.assertEqual(control["coverage"]["A08"]["checks"]["thick_markers"]["evaluated"], 1)

    def test_standalone_markers_without_a_unique_shaft_have_unknown_coverage(self):
        marker = '<marker id="arrow" markerUnits="userSpaceOnUse" markerWidth="42"/>'
        shaft = edge("semantic-id", "M0 20 H100", 'id="shaft" stroke-width="64"')
        for owner, duplicate in (("", ""), ('data-merman-marker-for="semantic-id"', ""),
                                 ('data-merman-marker-for="shaft"', '<g id="shaft"/>')):
            with self.subTest(owner=owner, duplicate=duplicate):
                carrier = ('<path d="M0 20 H100" fill="none" stroke="none" aria-hidden="true" '
                           f'marker-end="url(#arrow)" {owner}/>')
                report = self.audit(marker + shaft + duplicate + carrier)
                self.assertEqual(report["counts"]["by_rule"]["A08"], 0)
                covered = report["coverage"]["A08"]["checks"]["thick_markers"]
                self.assertEqual((covered["status"], covered["skipped"]), ("unmeasured", 1))

    def test_c4_marker_carrier_uses_its_own_stroke_width_and_references(self):
        carrier = ('<path class="c4-relation-markers" id="carrier" aria-hidden="true" '
                   'pointer-events="none" fill="none" stroke="black" stroke-opacity="0" '
                   'stroke-width="8" d="M0 20 H100" marker-start="url(#missing)" marker-end="url(#arrow)"/>')
        marker = '<marker id="arrow" markerUnits="userSpaceOnUse" markerWidth="10"/>'
        shaft = edge("relation", "M0 20 H100", 'stroke-width="2"')
        for shafts in ("", shaft):
            with self.subTest(has_shaft=bool(shafts)):
                report = self.audit(marker + shafts + carrier)
                issues = {issue["code"]: issue for issue in report["issues"]}
                self.assertEqual(issues["INVALID_MARKER_REFERENCE"]["elements"], ["carrier", "missing"])
                self.assertEqual(issues["MARKER_WIDTH_RATIO"]["measurements"],
                                 {"ratio": 1.25, "marker_width": 10, "stroke_width": 8})
                self.assertEqual(report["visible_shafts"], int(bool(shafts)))
                coverage = report["coverage"]["A08"]["checks"]
                self.assertEqual(coverage["marker_references"]["evaluated"], 2)
                self.assertEqual(coverage["thick_markers"]["evaluated"], 1)

    def test_hidden_standalone_markers_are_not_audited(self):
        marker = '<marker id="arrow" markerUnits="userSpaceOnUse" markerWidth="42"/>'
        for style in ("opacity:0", "visibility:hidden", "display:none"):
            with self.subTest(style=style):
                shaft = edge("edge", "M0 20 H100", f'id="shaft" stroke-width="64" style="{style}"')
                carrier = ('<path d="M0 20 H100" fill="none" stroke="none" aria-hidden="true" '
                           f'marker-end="url(#arrow)" data-merman-marker-for="shaft" style="{style}"/>')
                report = self.audit(marker + shaft + carrier)
                self.assertEqual(report["counts"]["by_rule"]["A08"], 0)
                self.assertEqual(report["coverage"]["A08"]["checks"]["thick_markers"]["status"], "not_applicable")

    def test_visible_hatching_uses_all_backing_paths(self):
        backing = ('<path class="merman-rough-backing" d="M0 0 H20 V20 H0 Z"/>'
                   '<path class="merman-rough-backing" d="M20 0 H40 V20 H20 Z"/>')
        hatch = ('<path class="merman-rough-hachure" d="M10 10 L45 15" fill="none" '
                 'stroke="black" style="stroke-opacity:.15"/>')
        node = '<g class="rough-node" data-look="handDrawn">'
        self.assertIn("HATCH_OUTSIDE_BACKING", self.codes(node + backing + hatch + '</g>'))
        self.assertNotIn("HATCH_OUTSIDE_BACKING", self.codes(
            node + backing + hatch.replace('L45', 'L41') + '</g>'))
        self.assertNotIn("HATCH_OUTSIDE_BACKING", self.codes(
            clip("M0 0 H40 V20 H0 Z") + node + backing
            + '<g clip-path="url(#cl)">' + hatch + '</g></g>'))

    def test_hatch_inside_bounding_box_can_still_cross_the_outline(self):
        report = self.audit('<g class="rough-node" data-look="handDrawn">'
                            '<path class="merman-rough-backing" d="M0 20 L20 0 L40 20 L20 40 Z"/>'
                            '<path class="merman-rough-hachure" d="M5 5 L20 20" fill="none" stroke="black"/>'
                            '</g>')
        self.assertIn(("HATCH_OUTSIDE_BACKING", "error"),
                      [(i["code"], i["severity"]) for i in report["issues"]])

    def test_hatching_with_degenerate_backing_is_unmeasured(self):
        report = self.audit('<g class="rough-node" data-look="handDrawn">'
                            '<path class="merman-rough-backing" d="M10 10 L10 10 L10 10 Z"/>'
                            '<path class="merman-rough-hachure" d="M5 5 L20 20" fill="none" stroke="black"/>'
                            '</g>')
        self.assertIsNone(report["failure"])
        self.assertEqual(report["coverage"]["A10"]["checks"]["hatch_bounds"]["status"], "unmeasured")

    def test_hatch_ignores_empty_backing_but_requires_resolved_geometry(self):
        node = '<g class="rough-node" data-id="rough" data-look="handDrawn">'
        box = '<path class="merman-rough-backing" d="M0 0 H40 V20 H0 Z"/>'
        hatch = '<path class="merman-rough-hachure" d="M10 10 H46" fill="none" stroke="black"/>'
        for extra, measured in (("", True), ("M100 10 H110 H120 Z", True), ("M0 0 H", False)):
            with self.subTest(extra=extra):
                backing = f'<path class="merman-rough-backing" d="{extra}"/>' if extra else ""
                report = self.audit(node + box + backing + hatch + '</g>')
                self.assertIsNone(report["failure"])
                result = report["coverage"]["A10"]["checks"]["hatch_bounds"]
                self.assertEqual((result["evaluated"], result["skipped"]), (1, 0) if measured else (0, 1))
                issues = [(issue["elements"], issue["measurements"]) for issue in report["issues"]
                          if issue["code"] == "HATCH_OUTSIDE_BACKING"]
                self.assertEqual(issues, [(["rough"], {"overflow": 6.0})] if measured else [])

    def test_class_hatch_with_presentation_opacity_is_not_an_outline(self):
        report = self.audit('<g class="rough-node" id="class-box"><g class="basic label-container outer-path">'
                            '<path class="merman-rough-backing" d="M0 0 H40 V20 H0 Z"/>'
                            '<path d="M-3 20 L20 9 L40 0" fill="none" stroke="black" stroke-width="1.5" '
                            'stroke-dasharray="0 0" stroke-opacity=".15"/>'
                            '<path d="M0 0 H40 V20 H0 Z" fill="none" stroke="black"/>'
                            '</g></g>')
        issue, = report["issues"]
        self.assertEqual((issue["code"], issue["elements"], issue["measurements"]),
                         ("HATCH_OUTSIDE_BACKING", ["class-box"], {"overflow": 3.0}))
        coverage = report["coverage"]["A10"]["checks"]
        self.assertEqual(coverage["hatch_bounds"]["evaluated"], 1)
        self.assertEqual(coverage["outline_closure"]["evaluated"], 1)

    def test_legacy_flow_hatch_is_identified_by_its_backing_clip(self):
        report = self.audit('<defs><clipPath id="A-rough-fill-0"><path d="M0 0 H40 V20 H0 Z"/>'
                            '</clipPath></defs><g class="rough-node" data-look="handDrawn">'
                            '<path class="merman-rough-backing" d="M0 0 H40 V20 H0 Z"/>'
                            '<path d="M-3 10 L42 11" fill="none" stroke="black" stroke-dasharray="0 0" '
                            'clip-path="url(#A-rough-fill-0)" style="stroke-opacity:.15"/>'
                            '<path d="M0 0 H40 V20 H0 Z" fill="none" stroke="black"/></g>',
                            'aria-roledescription="flowchart-v2"')
        self.assertEqual(report["issues"], [])
        coverage = report["coverage"]["A10"]["checks"]
        self.assertEqual(coverage["hatch_bounds"]["evaluated"], 1)
        self.assertEqual(coverage["outline_closure"]["evaluated"], 1)

    def test_class_outline_with_authored_stroke_opacity_is_not_a_hatch(self):
        for alpha in (0.7, 0.15, 0):
            with self.subTest(alpha=alpha):
                report = self.audit('<g class="rough-node" id="class-box"><g class="basic label-container outer-path">'
                                    '<path class="merman-rough-backing" d="M0 0 H40 V20 H0 Z"/>'
                                    '<path class="merman-rough-hachure" d="M1 10 L10 1" fill="none" stroke="black"/>'
                                    '<path id="outline" d="M-2.5 0 H40 V20 H0" fill="none" stroke="black" '
                                    f'stroke-width="1.5" stroke-dasharray="0 0" style="stroke-opacity:{alpha}"/>'
                                    '</g></g>', 'aria-roledescription="classDiagram"')
                expected = [("OPEN_ROUGH_OUTLINE", ["class-box", "outline"])] if alpha else []
                self.assertEqual([(i["code"], i["elements"]) for i in report["issues"]], expected)
                coverage = report["coverage"]["A10"]["checks"]
                self.assertEqual(coverage["hatch_bounds"]["evaluated"], 1)
                self.assertEqual(coverage["outline_closure"]["evaluated"], int(bool(alpha)))

    def test_rough_outlines_detect_a_large_open_subpath_in_either_order(self):
        small = "M5 5 H7 V7 H5 Z"
        outer = "M0 0 H40 V20 H0"
        for classes in ("merman-rough-outline", "er-hand-drawn-outline", "outer-path"):
            opacity = 'stroke-dasharray="0 0" stroke-opacity=".8"' if classes != "outer-path" else ""
            for subpath, data in ((1, f"{outer} {small}"), (2, f"{small} {outer}")):
                with self.subTest(classes=classes, subpath=subpath):
                    report = self.audit('<g class="node" data-look="handDrawn" id="body">'
                                        f'<path class="{classes}" id="stroke" d="{data}" '
                                        f'stroke="black" fill="none" {opacity}/>'
                                        '</g>')
                    issue, = report["issues"]
                    self.assertEqual((issue["code"], issue["elements"], issue["measurements"]),
                                     ("OPEN_ROUGH_OUTLINE", ["body", "stroke"], {"subpath": subpath, "gap": 20.0}))
                    coverage = report["coverage"]["A10"]["checks"]["outline_closure"]
                    self.assertEqual(coverage["evaluated"], 1 if classes == "outer-path" else 2)

    def test_rough_unbacked_offset_outline_passes_each_report_a_gap(self):
        passes = ("M0 0 H100 V50 H0", "M-1 1 H101 V49 H-1")
        for strokes, gaps in ((passes, (50.0, 48.0)), (passes[::-1], (48.0, 50.0))):
            with self.subTest(strokes=strokes):
                report = self.audit('<g class="node" data-look="handDrawn" id="body">'
                                    f'<path class="outer-path" id="stroke" d="{" ".join(strokes)}" '
                                    'stroke="black" fill="none"/></g>')
                self.assertEqual(
                    [(i["code"], i["elements"], i["measurements"]) for i in report["issues"]],
                    [("OPEN_ROUGH_OUTLINE", ["body", "stroke"], {"subpath": index, "gap": gap})
                     for index, gap in enumerate(gaps, 1)])
                coverage = report["coverage"]["A10"]["checks"]["outline_closure"]
                self.assertEqual((coverage["evaluated"], coverage["skipped"]), (2, 0))

    def test_rough_unbacked_outer_pass_cannot_be_skipped_as_interior(self):
        for classes in ("outer-path", "merman-rough-outline", "er-hand-drawn-outline"):
            with self.subTest(classes=classes):
                report = self.audit('<g class="node" data-look="handDrawn">'
                                    f'<path class="{classes}" stroke="black" fill="none" '
                                    'd="M0 0 H100 V50 H0 Z M0 0 L99 1 V49 L0 50"/></g>')
                self.assertEqual([(i["code"], i["measurements"]) for i in report["issues"]],
                                 [("OPEN_ROUGH_OUTLINE", {"subpath": 2, "gap": 50.0})])
                coverage = report["coverage"]["A10"]["checks"]["outline_closure"]
                self.assertEqual((coverage["evaluated"], coverage["skipped"]), (2, 0))

    def test_rough_unbacked_near_closed_double_pass_is_fully_measured(self):
        passes = ("M0 0 H100 V50 H0 V1", "M-.8 -.8 H100.8 V50.8 H-.8 V.2")
        for strokes in (passes, passes[::-1]):
            with self.subTest(strokes=strokes):
                report = self.audit('<g class="node" data-look="handDrawn" transform="rotate(35)">'
                                    f'<path class="outer-path" stroke="black" fill="none" d="{" ".join(strokes)}"/>'
                                    '</g>')
                coverage = report["coverage"]["A10"]["checks"]["outline_closure"]
                self.assertEqual(report["issues"], [])
                self.assertEqual((coverage["evaluated"], coverage["skipped"]), (2, 0))

    def test_rough_unbacked_damaged_outlines_keep_their_own_footprint(self):
        reference = "M0 0 H100 V50 H0 Z"
        outer = "M-1 -1 H101 V51"
        diagonal = "M-1 -1 L101 51"
        outer_gap = round(math.hypot(102, 52), 3)
        for paths, subpath, gap, evaluated in (
            ("M0 0 H100 V50 H0 Z M.5 .5 H99.5 V49.5 H.5", 2, 49.0, 2),
            ("M0 0 H100 V50 H0 Z M1 1 H99 V49 H1", 2, 48.0, 2),
            ("M0 0 H100 V50 H0 Z M0 0 H100 V50", 2, round(math.hypot(100, 50), 3), 2),
            ("M0 0 H100 V50 H0 Z M0 0 H100 V50 M0 0 L100 50", 2, 111.803, 2),
            (f"{reference} {outer} {diagonal}", 2, outer_gap, 2),
            (f"{outer} {diagonal} {reference}", 1, outer_gap, 2),
            (f"{outer} {diagonal}", 1, outer_gap, 1),
            ("M0 0 H100 V50 M5 5 H7 V7 H5 Z", 1, round(math.hypot(100, 50), 3), 1),
            ("M90 20 H120 V21 M0 0 H100 V50 H0", 2, 50.0, 1),
        ):
            with self.subTest(paths=paths):
                report = self.audit('<g class="node" data-look="handDrawn">'
                                    '<path class="outer-path" stroke="black" fill="none" '
                                    f'd="{paths}"/></g>')
                self.assertEqual([(i["code"], i["measurements"]) for i in report["issues"]],
                                 [("OPEN_ROUGH_OUTLINE", {"subpath": subpath, "gap": gap})])
                self.assertEqual(report["coverage"]["A10"]["checks"]["outline_closure"]["evaluated"],
                                 evaluated)

    def test_rough_unbacked_outline_missing_two_sides_is_detected_after_rotation(self):
        for paths, gap in (
            ("M0 0 H100 V50 H0 Z M0 0 H100 V50", 111.803),
            ("M0 0 H100 V4 H0 Z M0 0 H100 V4 M0 0 L100 4", 100.08),
        ):
            with self.subTest(paths=paths):
                report = self.audit('<g class="node" data-look="handDrawn" transform="translate(10 20) rotate(35)">'
                                    f'<path class="outer-path" stroke="black" fill="none" d="{paths}"/></g>')
                self.assertEqual([(i["code"], i["measurements"]) for i in report["issues"]],
                                 [("OPEN_ROUGH_OUTLINE", {"subpath": 2, "gap": gap})])

    def test_rough_inset_pass_with_an_inward_notch_needs_explicit_outline(self):
        for classes in ("outer-path", "merman-rough-outline", "er-hand-drawn-outline"):
            with self.subTest(classes=classes):
                report = self.audit('<g class="node" data-look="handDrawn">'
                                    f'<path class="{classes}" stroke="black" fill="none" '
                                    'd="M0 0 H100 V50 H0 Z M1 1 L6 8 L11 1 H99 V49 H1 M0 0 L100 50"/></g>')
                explicit = classes != "outer-path"
                expected = [("OPEN_ROUGH_OUTLINE", {"subpath": 2, "gap": 48.0})] if explicit else []
                self.assertEqual([(i["code"], i["measurements"]) for i in report["issues"]], expected)
                coverage = report["coverage"]["A10"]["checks"]["outline_closure"]
                self.assertEqual((coverage["evaluated"], coverage["skipped"]), (2, 1) if explicit else (1, 2))

    def test_rough_marked_outline_skips_a_bent_interior_divider(self):
        report = self.audit('<g class="node" data-look="handDrawn">'
                            '<path class="merman-rough-outline" stroke="black" stroke-width="1" '
                            'fill="none" d="M0 0 H100 V50 H0 Z M1 1 L99 20 L90 49"/></g>')
        self.assertEqual(report["issues"], [])
        coverage = report["coverage"]["A10"]["checks"]["outline_closure"]
        self.assertEqual((coverage["evaluated"], coverage["skipped"]), (1, 1))

    def test_a10_wall_touching_divider_is_not_an_outline_even_with_a_thick_stroke(self):
        report = self.audit('<g class="node" data-look="handDrawn">'
                            '<path class="merman-rough-outline" stroke="black" stroke-width="12" '
                            'fill="none" d="M0 0 H100 V50 H0 Z M0 0 L100 12 V50"/></g>')
        self.assertEqual(report["issues"], [])
        coverage = report["coverage"]["A10"]["checks"]["outline_closure"]
        self.assertEqual((coverage["evaluated"], coverage["skipped"]), (1, 1))

    def test_a10_marked_pass_counts_the_length_in_the_painted_band(self):
        shell = ((0, 0), (100, 0), (100, 50))
        paint = ((0, 0), (100, -4), (100, 50))
        self.assertTrue(aesthetic.follows_painted_outline(paint, shell, 3, aesthetic.geo.Work(), marked=True))
        self.assertFalse(aesthetic.follows_painted_outline(paint, shell, 3, aesthetic.geo.Work()))

    def test_a11_caption_ink_expands_nested_html_custom_properties(self):
        plate = '<rect class="merman-edge-label-background" width="40" height="20" fill="#222"/>'
        body = ('<g class="edgeLabel">' + plate + '<foreignObject width="40" height="20">'
                '<div xmlns="http://www.w3.org/1999/xhtml" style="--ink:var(--caption)">'
                '<span style="color:var(--ink)">label</span></div></foreignObject></g>')
        for ink, expected in (("white", []), ("#333", ["CAPTION_CONTRAST"])):
            with self.subTest(ink=ink):
                path = self.write(f'<style>:root{{--caption:{ink};}}</style>' + body)
                root, _ = aesthetic.read_svg(path)
                report = aesthetic.audit_tree(path, root, witnesses={"transparent_captions": True})
                self.assertEqual([i["code"] for i in report["issues"] if i["rule"] == "A11"], expected)
                self.assertEqual(report["coverage"]["A11"]["checks"]["transparent_label_contract"]["evaluated"], 1)

    def test_rough_marked_inset_pass_with_a_deep_notch_still_needs_closure(self):
        report = self.audit('<g class="node" data-look="handDrawn">'
                            '<path class="merman-rough-outline" stroke="black" fill="none" '
                            'd="M0 0 H100 V50 H0 Z M1 1 H40 L50 25 L60 1 H99 V49 H1 M1 25 H99"/>'
                            '</g>')
        self.assertEqual([(i["code"], i["measurements"]) for i in report["issues"]],
                         [("OPEN_ROUGH_OUTLINE", {"subpath": 2, "gap": 48.0})])
        coverage = report["coverage"]["A10"]["checks"]["outline_closure"]
        self.assertEqual((coverage["evaluated"], coverage["skipped"]), (2, 1))

    def test_rough_unbacked_outline_fragments_cover_the_missing_seam(self):
        for seam, gaps in (
            ("M0 50 V0", []),
            ("M0 25 V0 M0 25 V50", []),
            ("M0 50 V26 M0 25 V0", []),
            ("M0 50 Q-2 25 0 0", []),
            ("M0 50 Q.5 25 0 0", []),
            ("M0 50 V45 M0 5 V0", [40.0]),
            ("M0 50 V45 L10 25 L0 5 V0", [50.0]),
            ("M0 50 V45 L-10 25 L0 5 V0", [50.0]),
        ):
            with self.subTest(seam=seam):
                report = self.audit('<g class="node" data-look="handDrawn">'
                                    '<path class="outer-path" stroke="black" fill="none" '
                                    f'd="M0 0 H100 V50 H0 {seam}"/></g>')
                self.assertEqual([(i["code"], i["measurements"]) for i in report["issues"]],
                                 [("OPEN_ROUGH_OUTLINE", {"subpath": 1, "gap": gap}) for gap in gaps])
                coverage = report["coverage"]["A10"]["checks"]["outline_closure"]
                self.assertEqual(coverage["evaluated"], 1)

    def test_rough_unbacked_seam_drift_scales_with_its_pass(self):
        for height, control_y, gaps in ((4, -1.6, []), (4, -4, [100.0]), (50, -4, [])):
            with self.subTest(height=height, control_y=control_y):
                report = self.audit('<g class="node" data-look="handDrawn">'
                                    '<path class="outer-path" stroke="black" fill="none" '
                                    f'd="M0 0 V{height} H100 V0 M100 0 Q50 {control_y} 0 0"/></g>')
                self.assertEqual([(i["code"], i["measurements"]) for i in report["issues"]],
                                 [("OPEN_ROUGH_OUTLINE", {"subpath": 1, "gap": gap}) for gap in gaps])

    def test_rough_unbacked_inset_fragments_follow_the_painted_perimeter(self):
        for seam in ("M1 49 V1", "M1 49 Q1.5 25 1 1"):
            with self.subTest(seam=seam):
                report = self.audit('<g class="node" data-look="handDrawn">'
                                    '<path class="outer-path" stroke="black" fill="none" '
                                    f'd="M0 0 H100 V50 H0 Z M1 1 H99 V49 H1 {seam}"/></g>')
                self.assertEqual(report["issues"], [])
                coverage = report["coverage"]["A10"]["checks"]["outline_closure"]
                self.assertEqual((coverage["evaluated"], coverage["skipped"]), (2, 1))

    def test_rough_open_strokes_inside_the_outline_do_not_create_gaps(self):
        for classes in ("basic label-container outer-path", "merman-rough-outline", "er-hand-drawn-outline"):
            for paths in ("M0 10 Q20 -10 40 10 V30 Q20 50 0 30 Z M0 10 Q20 30 40 10",
                          "M20 25 H80 M0 0 H100 V50 H0 V1"):
                with self.subTest(classes=classes, paths=paths):
                    report = self.audit('<g class="node" data-look="handDrawn">'
                                        f'<path class="{classes}" stroke="black" d="{paths}"/>'
                                        '</g>')
                    self.assertEqual(report["issues"], [])
                    coverage = report["coverage"]["A10"]["checks"]["outline_closure"]
                    self.assertEqual(coverage["evaluated"], 1)
                    self.assertEqual(coverage["reasons"], {"Open stroke lies inside the outer contour": 1})

    def test_rough_untyped_fragments_without_a_full_outline_report_ambiguity(self):
        report = self.audit('<g class="node" data-look="handDrawn">'
                            '<path class="outer-path" stroke="black" d="M0 10 V0 H40 M40 20 V30 H0"/>'
                            '</g>')
        self.assertEqual(report["issues"], [])
        coverage = report["coverage"]["A10"]["checks"]["outline_closure"]
        self.assertEqual(coverage["evaluated"], 0)
        self.assertEqual(coverage["reasons"], {"SVG does not identify this subpath as an outer contour": 2})

    def test_shadow_missing_requires_a_material_witness(self):
        first = '<g class="node" id="first"><rect width="30" height="20"/></g>'
        second = '<g class="node" id="second" transform="translate(100 0)"><circle r="10"/></g>'
        shadow = ('<g data-merman-theme-depth="node" transform="translate(3 2)">'
                  '<path d="M0 0 H30 V20 H0 Z" fill="black" fill-opacity=".2"/></g>')
        self.assertNotIn("MISSING_NODE_SHADOW", self.codes(first + second))
        container = ('<g data-merman-theme-depth="container" transform="translate(150 100)">'
                     '<rect width="100" height="80"/></g>')
        for prefix in (shadow, container + shadow):
            issues = self.audit(prefix + first + second)["issues"]
            self.assertEqual([issue["elements"] for issue in issues if issue["code"] == "MISSING_NODE_SHADOW"],
                             [["second"]])

    def test_invisible_node_depth_is_recorded_as_a_coverage_gap(self):
        node = '<g class="node"><rect width="30" height="20"/></g>'
        shadow = ('<g data-merman-theme-depth="node" transform="translate(3 2)">'
                  '<path d="M0 0 H30 V20 H0 Z" fill="black" fill-opacity=".2"/></g>')
        for attributes in ('display="none"', 'visibility="hidden"', 'opacity="0"',
                           'clip-path="url(#cl)"'):
            with self.subTest(attributes=attributes):
                body = clip("M50 50 H60 V60 H50 Z") + f'<g {attributes}>{shadow}</g>' + node
                report = self.audit(body)
                self.assertEqual(report["counts"]["by_rule"]["A09"], 0)
                coverage = report["coverage"]["A09"]["checks"]["node_shadow"]
                self.assertEqual(coverage["status"], "unmeasured")
                self.assertGreater(coverage["skipped"], 0)
        report = self.audit(shadow.replace('fill-opacity=".2"', 'fill-opacity="0"') + node)
        self.assertEqual(report["coverage"]["A09"]["status"], "unmeasured")

    def test_shadow_does_not_require_state_pseudostates_actors_or_junctions(self):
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
        architecture = ('<g class="architecture-service" data-id="service"><rect width="30" height="20"/></g>'
                        '<g class="architecture-junction" data-id="hub" transform="translate(100 0)">'
                        '<rect width="8" height="8"/></g>')
        report = self.audit(shadow + architecture, 'aria-roledescription="architecture"')
        self.assertNotIn("MISSING_NODE_SHADOW", {issue["code"] for issue in report["issues"]})
        self.assertEqual(report["coverage"]["A09"]["checks"]["node_shadow"]["evaluated"], 1)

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

    def test_fully_clipped_shafts_do_not_count_as_measured_label_clearance(self):
        body = clip("M0 0 H10 V10 H0 Z") + label()
        shaft = edge("clipped", "M0 20 H100", 'clip-path="url(#cl)"')
        report = self.audit(body + shaft)
        self.assertEqual(report["visible_shafts"], 0)
        self.assertEqual({issue["code"] for issue in report["issues"]}, {"FULLY_CLIPPED_EDGE"})
        crossing = report["coverage"]["A03"]["checks"]["edge_through_label"]
        self.assertEqual((crossing["status"], crossing["evaluated"], crossing["skipped"]), ("unmeasured", 0, 1))

        mixed = self.audit(body + shaft + edge("visible", "M0 20 H100"))
        self.assertEqual(mixed["visible_shafts"], 1)
        self.assertEqual({issue["code"] for issue in mixed["issues"]}, {"FULLY_CLIPPED_EDGE", "EDGE_THROUGH_LABEL"})
        self.assertEqual(mixed["coverage"]["A03"]["checks"]["edge_through_label"]["status"], "partial")
        self.assertEqual(self.audit("")["counts"]["errors"], 0)

    def test_bounds_xml_tree_size_and_depth(self):
        for limit, maximum, body in (("MAX_ELEMENTS", 2, "<g/><g/>"), ("MAX_DEPTH", 1, "<g><g/></g>")):
            with self.subTest(limit=limit), patch.object(aesthetic, limit, maximum):
                report = self.audit(body)
                self.assertEqual(report["failure"]["code"], "AUDIT_LIMIT")
                self.assertEqual(report["coverage"]["A01"]["status"], "unmeasured")

    def test_bounds_repeated_long_report_identifiers(self):
        shafts = "".join(edge(f"edge-{i}", "M33 20 H41") for i in range(8))
        report = self.audit(shafts + label(name="caption-" + "x" * 2048))
        hits = [issue for issue in report["issues"] if issue["code"] == "EDGE_THROUGH_LABEL"]
        self.assertEqual(len(hits), 8)
        for issue in hits:
            identifier = issue["elements"][1]
            self.assertTrue(identifier.startswith("caption-"))
            self.assertLessEqual(len(identifier), 256)

    def test_bounds_grouped_issue_elements_and_keeps_the_total(self):
        sharp = "".join(edge(f"sharp-{i:02}", f"M{i * 100} 0 h40 v40") for i in range(20))
        rounded = edge("rounded", "M2000 0 H2040 Q2060 0 2060 20 V40")
        report = self.audit(sharp + rounded)
        issue, = [issue for issue in report["issues"] if issue["code"] == "MIXED_CORNERS"]
        self.assertEqual(len(issue["elements"]), 16)
        self.assertEqual(issue["omitted_elements"], 5)
        self.assertEqual(issue["measurements"], {"sharp_edges": 20, "rounded_edges": 1})

    def test_cli_returns_incomplete_status_for_geometry_work_limit(self):
        limited = self.write(edge("limited", "M0 0" + " h2" * 64), "limited.svg")
        control = self.write(edge("control", "M0 0 H100"), "control.svg")
        stdout = io.StringIO()
        work = aesthetic.geo.Work
        with (
            patch.object(aesthetic.geo, "Work", side_effect=lambda: work(remaining=16)),
            redirect_stdout(stdout),
            redirect_stderr(io.StringIO()),
        ):
            exit_code = aesthetic.main([str(limited), str(control), "--json-out", "-"])
        self.assertEqual(exit_code, 2)
        exhausted, completed = json.loads(stdout.getvalue())["reports"]
        self.assertEqual(exhausted["failure"]["code"], "AUDIT_LIMIT")
        self.assertEqual(completed["visible_shafts"], 1)
        self.assertIsNone(completed["failure"])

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

    def test_contrast_segment_backdrops_ignores_subdivided_sub_epsilon_sections(self):
        work = aesthetic.geo.Work()
        cover = aesthetic.geo.Fill((((-10.0, -10.0), (10.0, -10.0), (10.0, 10.0), (-10.0, 10.0)),))
        cutter = aesthetic.geo.Fill((((0.0, -1.0), (1.0, -1.0), (1.0, 1.0), (0.0, 1.0)),))
        self.assertEqual(
            list(aesthetic.geo.line_fill_sample_runs(
                (-7.5e-8, 0.0), (7.5e-8, 0.0), (-7.5e-8, 0.0, 7.5e-8, 0.0), [], cover, work, boundary=False
            )),
            [],
        )
        dummy_item = aesthetic.SimpleNamespace(clips=()) if hasattr(aesthetic, "SimpleNamespace") else type("I", (), {"clips": ()})()
        layers = [(dummy_item, cover, (0.0, 0.0, 0.0, 1.0))]
        boundaries = (cover, cutter)
        backdrops = list(aesthetic.contrast_segment_backdrops(
            (-7.5e-8, 0.0), (7.5e-8, 0.0), layers, boundaries, (1.0, 1.0, 1.0), work
        ))
        self.assertEqual(backdrops, [])


if __name__ == "__main__":
    unittest.main()
