import unittest

from tools.audit.shoal_svg_color import CSS_NAMES, computed_variables, expand_variables, parse_color
from tools.audit.shoal_svg_geometry import Work


class CssPaintTests(unittest.TestCase):
    def test_literals_use_straight_srgb_and_alpha(self):
        for paint, expected in [
            ("Rebeccapurple", (0.4, 0.2, 0.6, 1.0)),
            ("steelblue", (70 / 255, 130 / 255, 180 / 255, 1.0)),
            ("tomato", (1.0, 99 / 255, 71 / 255, 1.0)),
            ("rgba(255, 64, 0, 50%)", (1, 64 / 255, 0, 0.5)),
            ("rgb(10% 20% 30% / 25%)", (0.1, 0.2, 0.3, 0.25)),
            ("hsl(-300 50% 50%)", (0.75, 0.75, 0.25, 1.0)),
            ("hsla(0.5TURN, 100%, 50%, 10%)", (0, 1, 1, 0.1)),
            ("#fF04", (1, 1, 0, 68 / 255)),
        ]:
            with self.subTest(paint=paint):
                for actual, target in zip(parse_color(paint), expected, strict=True):
                    self.assertAlmostEqual(actual, target)
        self.assertEqual(len(CSS_NAMES), 148)

    def test_invalid_or_dynamic_paint_stays_unresolved(self):
        for paint in ("rgba(red, 0, 0, .5)", "rgb(1, 10%, 0)", "rgb(1 2 3 / 1e999)",
                      "hsl(30em 100% 50%)", "hsl(30 100 50%)", "url(#gradient)", "inherit"):
            with self.subTest(paint=paint):
                self.assertIsNone(parse_color(paint))

    def test_custom_properties_freeze_inheritance_and_keep_fallbacks(self):
        work = Work()
        root = computed_variables({"--Ink": "#fff", "--Theme": "var(--Ink)"}, {}, work)
        child = computed_variables({"--Ink": "#000", "--cycle": "var(--cycle, red)",
                                    "--legible": "var(--cycle, var(--Theme))"}, root, work)
        self.assertEqual(expand_variables("var(--Ink)", child.get, work), "#000")
        self.assertIsNone(expand_variables("var(--ink)", child.get, work))
        self.assertIsNone(child["--cycle"])
        self.assertEqual(child["--legible"], "#fff")
        self.assertEqual(expand_variables("rgb(var(--rgb, 10 20 30) / 0.1)", child.get, work),
                         "rgb(10 20 30 / 0.1)")
