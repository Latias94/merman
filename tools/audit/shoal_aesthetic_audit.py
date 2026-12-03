#!/usr/bin/env python3
"""Audit the observable geometry of Merman SVGs without a browser.

Distances are in root SVG user units. Geometry follows shaft centerlines and the
Merman paint declarations recognized below. Coverage counts observations per check
and records the missing evidence for skipped observations.
"""

import argparse
import base64
import binascii
from bisect import bisect_right
from collections import Counter, defaultdict
from dataclasses import dataclass, field
from functools import lru_cache
from itertools import accumulate, chain, combinations, islice, pairwise, product
import json
import math
from operator import itemgetter
import os
from pathlib import Path
import re
import sys
import unicodedata
from xml.etree import ElementTree as ET

if __package__:
    from . import shoal_svg_color as css_color
    from . import shoal_svg_geometry as geo
else:
    import shoal_svg_color as css_color
    import shoal_svg_geometry as geo


CHECKS = {
    "A00": ("svg_input",),
    "A01": ("track_spacing",),
    "A02": ("corner_grammar",),
    "A03": ("label_overlap", "label_on_node_text", "edge_through_label"),
    "A04": ("backtrack", "self_intersection", "hairpin", "orthogonal_route"),
    "A05": ("edge_through_node", "container_title", "node_clearance", "node_clearance_witness"),
    "A06": ("labeled_loop_length", "loop_corner_clearance"),
    "A07": ("stadium_proportion", "stadium_height", "junction_size"),
    "A08": ("inline_style", "paint_attributes", "marker_references", "thick_markers"),
    "A09": ("node_shadow",),
    "A10": ("hatch_bounds", "outline_closure", "mechanical_body"),
    "A11": ("transparent_label_contract", "surface_color"),
    "A12": ("entry_rank", "nested_returns", "architecture_chain", "size_continuity"),
    "A13": ("detour_ratio", "detour_reversals", "own_node_penetration"),
    "A14": ("container_crossings",),
    "A15": ("marker_tip_clearance", "marker_normal_alignment"),
    "A16": ("text_overflow", "viewbox_clip"),
    "A17": ("node_text_contrast", "title_contrast", "edge_contrast"),
    "A18": ("rough_route_drift", "rough_route_order", "sibling_crossing"),
}
RULE_FOR = {check: rule for rule, checks in CHECKS.items() for check in checks}
SVG = "http://www.w3.org/2000/svg"
XHTML = "http://www.w3.org/1999/xhtml"
MAX_BYTES = 16 * 1024 * 1024
MAX_ELEMENTS = 100_000
MAX_DEPTH = 128
MAX_ISSUES = 5_000
MAX_DIAGNOSTIC_CHARS = 256
MAX_DIAGNOSTIC_ELEMENTS = 16
ROUGH_OUTLINE_DRIFT = 3 + geo.FLATNESS
ROUGH_OUTLINE_GAP = 2
ROUGH_ROUTE_DRIFT = 6.0
NODE_CLEARANCE = 4.0
SHAPES = {"path", "rect", "circle", "ellipse", "polygon", "polyline"}
EDGE_CLASSES = {"flowchart-link", "relation", "relationship", "relationshipLine", "transition", "edge", "c4-rel"}
CASING = {"edge-casing", "c4-relation-outline"}
MARKER_ATTRIBUTES = ("marker-start", "marker-mid", "marker-end")
MARKER_OWNER = "data-merman-marker-for"
ROUGH_CENTERLINE = "data-merman-centerline"
THEME_PLATE = "merman-edge-label-background"
THEME_DEPTH = "data-merman-theme-depth"
LABEL_GROUPS = {"edgeLabel", "edgeTerminals", "relationshipLabelBox"}
TITLE_GROUPS = {"cluster-label", "architecture-group-label", "c4-boundary-label"}
NODES = {"node", "rough-node", "architecture-junction", "architecture-service"}
EXTERNAL_LABEL_CLASSES = {"label-outside", "icon-shape", "image-shape", "bpmn-event", "bpmn-gateway",
                          "bpmn-data-object", "bpmn-data-store", "bpmn-annotation", "usecase-actor-label"}
DEFINITION_TAGS = {"defs", "clipPath", "mask", "marker", "pattern", "symbol", "filter", "style"}
LOCAL_URL = re.compile(r'''url\(\s*(['"]?)#([^\s'"()]+)\1\s*\)''', re.I)
LENGTH = re.compile(f"({geo.NUMBER.pattern})(?:px)?$", re.I)
TEXT_LENGTH = re.compile(f"({geo.NUMBER.pattern})(px|em|%)?$", re.I)
COLOR_FUNCTION = re.compile(r"(?:rgb|hsl)a?\((.*)\)$", re.I | re.S)
INHERITED_PAINT = {
    "fill": "black", "fill-opacity": "1", "fill-rule": "nonzero", "stroke": "none",
    "stroke-width": "1", "stroke-opacity": "1", "visibility": "visible",
    "stroke-dasharray": "none", "stroke-dashoffset": "0", "stroke-linecap": "butt",
    "stroke-linejoin": "miter", "stroke-miterlimit": "4",
    "marker-start": "none", "marker-mid": "none", "marker-end": "none",
    "color": "black",
}
TEXT_STYLE_DEFAULTS = {
    "font-size": "16px", "text-anchor": "start", "dominant-baseline": "auto", "direction": "ltr",
    "alignment-baseline": "auto", "baseline-shift": "baseline", "writing-mode": "horizontal-tb",
    "letter-spacing": "normal", "word-spacing": "normal", "white-space": "normal", "text-transform": "none",
    "font": "", "font-stretch": "normal", "font-variant": "normal", "inline-size": "auto",
    "text-decoration": "none",
}
STYLE_PROPERTIES = frozenset(INHERITED_PAINT) | TEXT_STYLE_DEFAULTS.keys() | {
    "opacity", "display", "clip-path", "clip-rule", "mask", "vector-effect", "filter",
    "background", "background-color", "transform", "mix-blend-mode", "overflow", "rx", "ry",
}
TEXT_PAINT_PROPERTIES = TEXT_STYLE_DEFAULTS.keys() | {
    "color", "fill", "fill-opacity", "opacity", "display", "visibility",
    "background", "background-color", "stroke", "stroke-opacity", "stroke-width", "paint-order",
}
STYLE_PROPERTIES |= {"paint-order"}

# Read the declarations from selected renderer styles, inline styles and
# presentation attributes. Browser layout and the full CSS cascade stay unresolved.
RENDERER_SELECTORS = {
    ".edge-thickness-normal", ".edge-thickness-thick", ".edge-thickness-invisible",
    ".edge-pattern-solid", ".edge-pattern-dashed", ".edge-pattern-dotted",
    ".flowchart-link.edge-thickness-thick", ".edgePaths .path", ".relationship-include", ".relationship-extend",
    ".edgeLabel", ".edgeLabel p", ".edgeLabel rect", ".edgeLabel .label", ".edgeLabel .label rect",
    ".edgeLabel .label span", '.edgeLabel[data-look="neo"]', '.edgeLabel[data-look="neo"] p',
    ".label", ".label text", "span", ".edgeLabel span",
    '.edgeLabel[data-look="neo"] rect', ".labelBkg", '[data-look="neo"].labelBkg',
    ".relationshipLabelBox", ".relationshipLabelBox rect", ".relationshipLabel", ".labelBkg p",
    ".edgeLabel.usecase-panel-caption", ".usecase-panel-caption .labelBkg", ".usecase-panel-caption .edgeLabel",
    ".edgeLabel.usecase-panel-caption p", ".usecase-panel-caption p",
    ".node rect", ".node .outer-path", ".node polygon", ".node circle", ".node ellipse",
    '.node path', '[data-look="neo"].node rect', ".c4-shape rect", ".node-bkg",
    ".marker", ".arrowMarkerPath", ".marker.cross", ".marker path", "path.arrowMarkerPath",
    ".cluster rect", "g.stateGroup rect", ".statediagram-cluster rect", ".statediagram-cluster rect.outer",
    '[data-look="neo"].statediagram-cluster rect',
    ".usecase-element ellipse", ".usecase-element rect", ".system-boundary rect.boundary-body",
    ".system-boundary rect.boundary-tab", ".system-boundary-package-tab",
    ".usecase-element .usecase-sketch-shape", ".system-boundary .usecase-sketch-shape",
    ".usecase-json-table", ".usecase-json-table rect", ".usecase-json-cell", ".usecase-actor-glyph",
    '[data-look="neo"].node.usecase-element ellipse', '[data-look="neo"].node.usecase-element rect',
} | {f".{name}" for name in EDGE_CLASSES | CASING}
RENDERER_TEXT_SELECTORS = {"text", "tspan", ".node text", ".nodeLabel", ".cluster-label text",
                           ".cluster-label .nodeLabel", ".system-boundary-title text", ".system-boundary-title span",
                           ".edgeTerminals", ".flowchartTitleText", ".classTitleText", ".agentflowTitleText",
                           "g.classGroup text", ".flowchart-label text", ".node .label text",
                           ".rough-node .label text", ".icon-shape .label", ".image-shape .label",
                           ".usecase-actor .nodeLabel", ".usecase-note .nodeLabel", ".usecase-note .noteLabel text",
                           ".actor-label", ".actor-label text"}
SELECTOR_PART = re.compile(r'''\[data-look="([^\"]+)"\]|\.([\w-]+)|([a-zA-Z]+)''')


def local_name(element):
    return element.tag.rsplit("}", 1)[-1]


def is_svg(element):
    return not element.tag.startswith("{") or element.tag.startswith(f"{{{SVG}}}")


def length(value):
    match = LENGTH.fullmatch(value.strip())
    return geo.finite(float(match[1])) if match else None


def opacity(value):
    value = value.strip()
    number = length(value.removesuffix("%"))
    return None if number is None else max(0, min(1, number / (100 if value.endswith("%") else 1)))


def paint_alpha(value):
    rgba = css_color.parse_color(value)
    return rgba[3] if rgba is not None else None


def style_declarations(text):
    """Read inline declarations and recognize semicolon-corrupted color functions."""
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    declarations = {}
    start = depth = 0
    quoted = ""
    escaped = malformed = False
    for i, char in enumerate(text + ";"):
        if escaped:
            escaped = False
        elif char == "\\":
            escaped = True
        elif quoted:
            if char == quoted:
                quoted = ""
        elif char in "'\"":
            quoted = char
        elif char == "(":
            depth += 1
        elif char == ")":
            malformed |= depth == 0
            depth = max(0, depth - 1)
        elif char == ";" and depth == 0:
            key, separator, value = text[start:i].partition(":")
            key, value = key.strip(), value.strip()
            if not key.startswith("--"):
                key = key.lower()
            start = i + 1
            if not separator or not key or not value:
                continue
            value, important = re.subn(r"\s*!\s*important\s*$", "", value, flags=re.I)
            if (color := COLOR_FUNCTION.fullmatch(value)) and ";" in color[1]:
                malformed = True
                continue
            if important or not declarations.get(key, (None, False))[1]:
                declarations[key] = value.strip(), bool(important)
    return declarations, bool(malformed or depth or quoted or escaped)


def css_rules(text):
    """Read unconditional rules. Nested conditional rules need a browser environment."""
    start = opening = depth = 0
    quoted = ""
    escaped = False
    for i, char in enumerate(text):
        if escaped:
            escaped = False
        elif char == "\\":
            escaped = True
        elif quoted:
            if char == quoted:
                quoted = ""
        elif char in "'\"":
            quoted = char
        elif char == "{":
            if not depth:
                opening = i
            depth += 1
        elif char == "}" and depth:
            depth -= 1
            if not depth:
                selector = text[start:opening].strip()
                if selector and not selector.startswith("@"):
                    yield selector, text[opening + 1:i]
                start = i + 1
        elif char == ";" and not depth:
            start = i + 1


class RendererPaint:
    def __init__(self, root, elements, work):
        self.work = work
        self.rules = defaultdict(list)
        root_id = root.get("id", "")
        order = 0
        self.root = root
        for element in elements:
            if local_name(element) != "style" or not is_svg(element):
                continue
            text = re.sub(r"/\*.*?\*/", "", element.text or "", flags=re.S)
            work.charge(len(text))
            for selector, body in css_rules(text):
                work.charge()
                declarations, _ = style_declarations(body)
                declarations = {k: v for k, v in declarations.items()
                                if k in STYLE_PROPERTIES or css_color.CUSTOM_PROPERTY.fullmatch(k)}
                if not declarations:
                    continue
                for form in selector.split(","):
                    form = form.strip()
                    if form == ":root" or root_id and form == f"#{root_id}":
                        self.rules["root"].append(((int(form != ":root"), 1, 0, order), [], declarations))
                        order += 1
                        continue
                    scoped = bool(root_id and form.startswith(f"#{root_id} "))
                    if scoped:
                        form = form[len(root_id) + 2:].strip()
                    form = re.sub(r'\[data-look=(\w+)\]', r'[data-look="\1"]', form)
                    values = declarations
                    if form in RENDERER_TEXT_SELECTORS:
                        values = {k: v for k, v in declarations.items()
                                  if k in TEXT_PAINT_PROPERTIES or k.startswith("--")}
                    elif form not in RENDERER_SELECTORS:
                        continue
                    if not values:
                        continue
                    parts = [SELECTOR_PART.findall(part) for part in form.split()]
                    specificity = sum(bool(look or token) for look, token, tag in sum(parts, []))
                    tag_count = sum(bool(tag) for look, token, tag in sum(parts, []))
                    last = parts[-1][-1]
                    index = "." + last[1] if last[1] else last[2] or "*"
                    self.rules[index].append(((int(scoped), specificity, tag_count, order), parts, values))
                    order += 1

    def values(self, element, ancestors, inline):
        classes = frozenset(element.get("class", "").split())
        tag = local_name(element)
        winners = {key: ((False, -1, 0, 0, 0, 0), element.attrib[key])
                   for key in STYLE_PROPERTIES & element.attrib.keys()}

        def matches(part, node):
            return all((not look or node.get("data-look") == look)
                       and (not token or token in node.get("class", "").split())
                       and (not name or local_name(node) == name) for look, token, name in part)

        for key in ("root" if element is self.root else tag, "*", *sorted("." + name for name in classes)):
            for rank, parts, declarations in self.rules.get(key, ()):
                self.work.charge()
                if parts and not matches(parts[-1], element):
                    continue
                lineage = iter(reversed(ancestors))
                if not all(any(matches(part, ancestor) for ancestor in lineage) for part in reversed(parts[:-1])):
                    continue
                for prop, (value, important) in declarations.items():
                    priority = important, 0, *rank
                    if prop not in winners or priority > winners[prop][0]:
                        winners[prop] = priority, value
        for prop, (value, important) in inline.items():
            if ((prop in STYLE_PROPERTIES or css_color.CUSTOM_PROPERTY.fullmatch(prop))
                    and (important or not winners.get(prop, ((False,), ""))[0][0])):
                winners[prop] = (important, 1, 0, 0, 0, 0), value
        return {key: value for key, (_, value) in winners.items()}

    def compute(self, values, inherited_variables):
        own = {name: value for name, value in values.items() if name.startswith("--")}
        variables = css_color.computed_variables(own, inherited_variables, self.work)
        resolved = {}
        for name, value in values.items():
            if name.startswith("--"):
                continue
            if css_color.VARIABLE.search(value):
                expanded = css_color.expand_variables(value, variables.get, self.work)
                value = value if expanded is None else expanded
            resolved[name] = value
        return resolved, variables


@dataclass
class Observation:
    evaluated: int = 0
    reasons: Counter = field(default_factory=Counter)

    def report(self):
        skipped = sum(self.reasons.values())
        return {"status": coverage_status(self.evaluated, skipped), "evaluated": self.evaluated,
                "skipped": skipped, "reasons": dict(sorted(self.reasons.items()))}


def coverage_status(evaluated, skipped):
    if evaluated:
        return "partial" if skipped else "measured"
    return "unmeasured" if skipped else "not_applicable"


def coverage_report(observations):
    coverage = {}
    for rule, checks in CHECKS.items():
        entries = {check: observations[check].report() for check in checks}
        status = coverage_status(sum(entry["evaluated"] for entry in entries.values()),
                                 sum(entry["skipped"] for entry in entries.values()))
        coverage[rule] = {"status": status, "checks": entries}
    return coverage


def empty_counts():
    return {"errors": 0, "warnings": 0, "by_rule": dict.fromkeys(CHECKS, 0)}


def diagnostic_text(text, limit=MAX_DIAGNOSTIC_CHARS):
    return text if len(text) <= limit else text[:limit - 3] + "..."


class Report:
    def __init__(self, path):
        self.path = str(path)
        self.diagram = None
        self.visible_shafts = None
        self.failure = None
        self.issues = []
        self.counts = empty_counts()
        self.observations = {check: Observation() for check in RULE_FOR}

    def measured(self, check, count=1):
        self.observations[check].evaluated += count

    def skip(self, check, reason, count=1):
        self.observations[check].reasons[diagnostic_text(reason)] += count

    def add(self, rule, code, message, *elements, severity="error", **measurements):
        if len(self.issues) >= MAX_ISSUES and self.failure is None:
            raise geo.WorkLimit("SVG diagnostic limit exceeded")
        names = [diagnostic_text(name) for name in elements[:MAX_DIAGNOSTIC_ELEMENTS]]
        issue = {"rule": rule, "code": code, "severity": severity, "message": diagnostic_text(message),
                 "elements": names, "measurements": measurements}
        if len(elements) > len(names):
            issue["omitted_elements"] = len(elements) - len(names)
        self.issues.append(issue)
        self.counts[f"{severity}s"] += 1
        self.counts["by_rule"][rule] += 1

    def stop(self, code, message, reason):
        self.failure = {"code": code, "message": diagnostic_text(message)}
        self.add("A00", code, self.failure["message"])
        for check in RULE_FOR.keys() - {"svg_input"}:
            self.skip(check, reason)

    def finish(self):
        self.issues.sort(key=lambda issue: (issue["rule"], issue["code"], issue["elements"]))
        diagram = None if self.diagram is None else diagnostic_text(self.diagram)
        return {"path": self.path, "diagram": diagram, "visible_shafts": self.visible_shafts,
                "failure": self.failure, "issues": self.issues,
                "counts": self.counts, "coverage": coverage_report(self.observations)}


@dataclass(eq=False)
class Item:
    element: ET.Element
    order: int
    parent: "Item | None"
    ancestors: tuple[ET.Element, ...]
    matrix: geo.Matrix
    paint: dict
    local: dict
    opacity: float | None
    opacity_factor: float | None
    clips: tuple
    unmasked_geometry_gap: str | None
    masked: bool = False
    label: "Label | None" = None
    node: "Node | None" = None
    in_node_label: bool = False
    title: "Item | None" = None
    variables: dict = field(default_factory=dict)

    @property
    def tag(self):
        return local_name(self.element)

    @property
    def geometry_gap(self):
        return self.unmasked_geometry_gap or ("SVG masking requires rendered paint" if self.masked else None)

    @property
    def classes(self):
        return set(self.element.get("class", "").split())

    @property
    def name(self):
        return self.element.get("data-id") or self.element.get("id") or f"{self.tag}[{self.order}]"

    @property
    def visible(self):
        return self.opacity != 0 and self.paint["visibility"] not in {"collapse", "hidden"}


@dataclass
class Footprint:
    box: geo.Box
    matrix: geo.Matrix = geo.IDENTITY
    uncertainty: tuple[float, float] = (0, 0)

    def polygon(self, inset=0, *, estimate=0):
        left, top, right, bottom = self.box
        a, b, c, d, _, _ = self.matrix
        area = abs(a * d - b * c)
        if area == 0:
            return ()
        dx = inset * math.hypot(c, d) / area - estimate * self.uncertainty[0]
        dy = inset * math.hypot(a, b) / area - estimate * self.uncertainty[1]
        if right - left <= 2 * dx or bottom - top <= 2 * dy:
            return ()
        return tuple(geo.transform_point(self.matrix, p) for p in
                     geo.rectangle((left + dx, top + dy, right - dx, bottom - dy)))


@dataclass
class Label:
    item: Item
    owner: str | None
    boxes: list = field(default_factory=list)
    plates: list = field(default_factory=list)
    html: list = field(default_factory=list)
    text_items: list = field(default_factory=list)
    text: bool = False
    clip_proxy: bool = False
    uncertain_box: bool = False


@dataclass(eq=False)
class Node:
    item: Item
    bodies: list = field(default_factory=list)
    backing: list = field(default_factory=list)
    hatches: list = field(default_factory=list)
    outlines: list = field(default_factory=list)
    text_boxes: list = field(default_factory=list)
    native_text: bool = False
    has_label: bool = False
    container: bool = False


@dataclass
class RecoveredRoute:
    path: tuple
    chains: list
    contacts: tuple
    painted_path: tuple | None
    junction_wires: tuple


@dataclass(eq=False)
class Edge:
    item: Item
    subpaths: list
    chains: list
    width: float | None
    dash_gap: float | None
    endpoints: tuple[str | None, str | None]
    box: geo.Box
    approximation: float
    recovered: RecoveredRoute | None = None


def rect_box(element):
    x, y, width, height = (length(element.get(attr, "0")) for attr in ("x", "y", "width", "height"))
    if None in (x, y, width, height):
        raise geo.GeometryError("Rectangle uses unresolved SVG dimensions")
    return (x, y, x + width, y + height) if width > 0 and height > 0 else None


def rect_radii(element, box=None, *, style=None):
    values = style if style is not None else element.attrib
    x, y = (values.get(axis, "auto") for axis in ("rx", "ry"))
    if x == "auto":
        x = "0" if y == "auto" else y
    if y == "auto":
        y = x
    rx, ry = length(x), length(y)
    if box is None or rx is None or ry is None:
        return rx, ry
    return min(rx, (box[2] - box[0]) / 2), min(ry, (box[3] - box[1]) / 2)


def shape_paths(element, matrix, work, *, style=None):
    tag = local_name(element)
    if tag == "path":
        return geo.polylines(geo.parse_path(element.get("d", ""), matrix, work))
    if tag in ("polygon", "polyline"):
        values = geo.numbers(element.get("points", ""))
        if len(values) % 2:
            raise geo.GeometryError("Odd number of SVG polygon coordinates")
        work.charge(len(values))
        return [tuple(geo.transform_point(matrix, p) for p in zip(values[::2], values[1::2]))]
    if tag == "rect":
        box = rect_box(element)
        if box is None:
            return []
        x, y, right, bottom = box
        rx, ry = rect_radii(element, box, style=style)
        if rx is None or ry is None:
            raise geo.GeometryError("Rectangle uses an unresolved corner radius")
        if rx <= 0 or ry <= 0:
            return [tuple(geo.transform_point(matrix, p) for p in geo.rectangle(box))]
        d = (f"M{x + rx} {y} H{right - rx} A{rx} {ry} 0 0 1 {right} {y + ry} "
             f"V{bottom - ry} A{rx} {ry} 0 0 1 {right - rx} {bottom} H{x + rx} "
             f"A{rx} {ry} 0 0 1 {x} {bottom - ry} V{y + ry} A{rx} {ry} 0 0 1 {x + rx} {y} Z")
    else:
        x, y = (length(element.get(attr, "0")) for attr in ("cx", "cy"))
        rx, ry = (length(element.get("r", element.get(attr, "0"))) for attr in ("rx", "ry"))
        if None in (x, y, rx, ry):
            raise geo.GeometryError("Ellipse uses unresolved SVG dimensions")
        if rx <= 0 or ry <= 0:
            return []
        d = f"M{x - rx} {y} A{rx} {ry} 0 0 1 {x + rx} {y} A{rx} {ry} 0 0 1 {x - rx} {y} Z"
    return geo.polylines(geo.parse_path(d, matrix, work))


def painted_fill(item, work, *, style=None):
    paths = shape_paths(item.element, item.matrix, work, style=style)
    interior = []
    if paths and item.tag == "rect":
        # In a rounded rectangle the segments joining adjacent arc endpoints lie inside
        # the fill. Each central strip stays inside even after flattening the corner arcs.
        a, b, c, d, _, _ = item.matrix
        if (a and d and b == c == 0) or (b and c and a == d == 0):
            box = rect_box(item.element)
            x0, y0, x1, y1 = box
            rx, ry = rect_radii(item.element, box, style=style)
            if not rx or not ry:
                rx = ry = 0
            for inner in ((x0 + rx, y0, x1 - rx, y1), (x0, y0 + ry, x1, y1 - ry)):
                if inner[0] < inner[2] and inner[1] < inner[3]:
                    interior.append(geo.bounds(geo.transform_point(item.matrix, point)
                                               for point in geo.rectangle(inner)))
    fill = geo.Fill(paths, item.paint["fill-rule"], interior_boxes=tuple(dict.fromkeys(interior)))
    if item.tag == "path" and item.node and item.node.container:
        if box := fill.centered_interior_box(work):
            fill.interior_boxes = (box,)
    return fill


def edge_subpaths(item, work):
    element = item.element
    if item.tag == "path":
        return [path for path in geo.parse_path(element.get("d", ""), item.matrix, work) if path]
    if item.tag == "line":
        values = [length(element.get(key, "0")) for key in ("x1", "y1", "x2", "y2")]
        if None in values:
            raise geo.GeometryError("Line uses unresolved SVG coordinates")
        points = (tuple(values[:2]), tuple(values[2:]))
        points = tuple(geo.transform_point(item.matrix, point) for point in points)
    else:
        points = shape_paths(element, item.matrix, work)[0]
    work.charge(len(points))
    return [[geo.bezier((a, b), geo.IDENTITY, work) for a, b in pairwise(points)]] if len(points) > 1 else []


def is_edge(element):
    classes = set(element.get("class", "").split())
    return (is_svg(element) and not classes & CASING and
            (element.get("data-edge") == "true" or element.get("data-et") == "edge" or
             bool(classes & EDGE_CLASSES)))


def marker_references(item):
    return dict.fromkeys(item.paint[attr] for attr in MARKER_ATTRIBUTES if item.paint[attr] != "none")


def url_id(value):
    match = LOCAL_URL.fullmatch(value.strip())
    return match[2] if match else None


def known_product(*values):
    if 0 in values:
        return 0.0
    return None if None in values else math.prod(values)


def clip_is_rectangular(contour):
    points = set(contour)
    return len(points) == 4 and points == set(geo.rectangle(geo.bounds(points)))


def legacy_rough_hachure(item, backing):
    # Older Flow SVGs used a dedicated hatch clip. Older Class SVGs used an
    # unstyled 1.5-unit path with a generated opacity presentation attribute.
    if (not backing or backing[-1].parent is not item.parent or item.paint["fill"] != "none"
            or item.paint["stroke-dasharray"] not in {"0 0", "0,0"}):
        return False
    clip = url_id(item.local.get("clip-path", ""))
    if clip and re.search(r"-rough-fill-[0-9]+$", clip):
        return True
    if "style" in item.element.attrib or item.element.get("stroke-width") != "1.5":
        return False
    alpha = opacity(item.element.get("stroke-opacity", "1"))
    return alpha is not None and 0 < alpha <= .15


def clip_rule(style, inherited):
    rule = style.get("clip-rule", inherited).strip().lower()
    if rule in {"inherit", "unset"}:
        return inherited
    return "nonzero" if rule == "initial" else rule


class Scene:
    def __init__(self, root, report):
        self.root = root
        self.report = report
        self.work = geo.Work()
        self.inline = {}
        self.ids = defaultdict(list)
        self.clips = {}
        self.clip_ancestors = {}
        self.definition_contexts = {}
        self.shapes = {}
        self.edges = []
        self.missed_edges = []
        self.missed_rough_edges = []
        self.marker_owners = {}
        self.marker_carriers = []
        self.terminal_markers = []
        self.marker_ancestors = {}
        self.labels = []
        self.label_plates = []
        self.text_items = []
        self.nodes = []
        self.containers = []
        self.container_surfaces = []
        self.compact_node_rects = []
        self.shadows = []
        self.surfaces = []
        self.masked_surfaces = []
        self.has_node_depth = False
        self.titles = {}
        self.canvas = None
        elements = []
        stack = [(root, (), False)]
        while stack:
            element, ancestors, marker = stack.pop()
            elements.append(element)
            if is_svg(element):
                tag = local_name(element)
                if tag == "marker":
                    self.marker_ancestors[element] = ancestors
                    marker = True
                elif tag == "clipPath":
                    self.clip_ancestors[element] = ancestors
            self.read_attributes(element, marker)
            if len(element):
                lineage = (*ancestors, element)
                stack.extend((child, lineage, marker) for child in reversed(element))
        self.styles = RendererPaint(root, elements, self.work)
        self.walk()
        self.check_marker_carriers()

    def read_attributes(self, element, marker):
        name = element.get("data-id") or element.get("id") or local_name(element)
        if is_svg(element) and (identifier := element.get("id")):
            self.ids[identifier].append(element)
        if "style" in element.attrib:
            declarations, bad = style_declarations(element.attrib["style"])
            self.inline[element] = declarations
            self.report.measured("inline_style")
            if bad:
                self.report.add("A08", "MALFORMED_STYLE", "Malformed inline CSS declaration", name)
        if not is_svg(element):
            return
        self.has_node_depth |= element.get(THEME_DEPTH) == "node"
        for prop in ("fill", "stroke"):
            value = element.get(prop, "").strip()
            if not value:
                continue
            self.report.measured("paint_attributes")
            if re.fullmatch(r"#[0-9a-fA-F]{8}", value):
                self.report.add("A08", "HEX8_PAINT", f"Eight-digit hex in the SVG 1.1 {prop} attribute", name)
            if marker and re.match(r"(?:stroke|fill)\s*:", value, re.I):
                self.report.add("A08", "LEAKED_MARKER_DECLARATION", f"CSS declaration in marker {prop} attribute", name)

    def clip(self, reference, matrix):
        identifier = url_id(reference)
        if not identifier:
            raise geo.GeometryError("Clip path is not a local SVG reference")
        key = identifier, matrix
        if key in self.clips:
            result = self.clips[key]
            if isinstance(result, str):
                raise geo.GeometryError(result)
            return result
        targets = self.ids.get(identifier, ())
        if len(targets) != 1 or local_name(targets[0]) != "clipPath":
            self.report.add("A00", "INVALID_CLIP_REFERENCE", "Missing or ambiguous SVG clip path", identifier)
            self.clips[key] = "Missing or ambiguous SVG clip path"
            raise geo.GeometryError(self.clips[key])
        target = targets[0]
        if target.get("clipPathUnits", "userSpaceOnUse") != "userSpaceOnUse":
            raise geo.GeometryError("Clip path uses objectBoundingBox units")
        try:
            result = self.clip_shapes(target, matrix)
        except geo.GeometryError as error:
            self.clips[key] = str(error)
            raise
        self.clips[key] = result
        return result

    def computed_style(self, element, ancestors, variables):
        local = self.styles.values(element, ancestors, self.inline.get(element, {}))
        return self.styles.compute(local, variables)

    def definition_context(self, ancestors):
        if ancestors not in self.definition_contexts:
            inherited, variables = {**INHERITED_PAINT, "clip-rule": "nonzero"}, {}
            for index, element in enumerate(ancestors):
                self.work.charge()
                style, variables = self.computed_style(element, ancestors[:index], variables)
                inherited.update((key, value) for key, value in style.items() if key in INHERITED_PAINT)
                inherited["clip-rule"] = clip_rule(style, inherited["clip-rule"])
            self.definition_contexts[ancestors] = inherited, variables
        return self.definition_contexts[ancestors]

    def clip_shapes(self, target, matrix):
        fills = []
        ancestors = self.clip_ancestors[target]
        inherited, variables = self.definition_context(ancestors)
        stack = [(target, ancestors, matrix, inherited["clip-rule"],
                  inherited["visibility"], variables)]
        while stack:
            element, ancestors, parent_matrix, rule, visibility, variables = stack.pop()
            self.work.charge()
            tag = local_name(element)
            style, variables = self.computed_style(element, ancestors, variables)
            if tag in {"title", "desc"} or style.get("display") == "none":
                continue
            if (style.get("clip-path", "none") != "none" or style.get("mask", "none") != "none"
                    or "transform" in self.inline.get(element, {})):
                raise geo.GeometryError("Clip content has a nested clip, mask or CSS transform")
            transform = geo.compose(parent_matrix, geo.parse_transform(element.get("transform", "")))
            rule = clip_rule(style, rule)
            visibility = style.get("visibility", visibility)
            if tag in {"clipPath", "g"} and is_svg(element):
                stack.extend((child, (*ancestors, element), transform, rule, visibility, variables)
                             for child in reversed(element))
            elif tag in SHAPES and is_svg(element) and rule in {"evenodd", "nonzero"}:
                if visibility == "visible":
                    fill = geo.Fill(shape_paths(element, transform, self.work, style=style), rule)
                    fill.approximation = shape_tolerance(element, style)
                    fills.append(fill)
            else:
                raise geo.GeometryError("Clip contains unsupported SVG geometry")
        return tuple(fills)

    def walk(self):
        stack = [(self.root, None)]
        order = 0
        while stack:
            element, parent = stack.pop()
            tag = local_name(element)
            if tag in DEFINITION_TAGS or not is_svg(element):
                continue
            inline = self.inline.get(element, {})
            ancestors = parent.ancestors + (parent.element,) if parent else ()
            local, variables = self.computed_style(element, ancestors, parent.variables if parent else {})
            if local.get("display", "").lower() == "none":
                continue
            inherited = parent.paint if parent else INHERITED_PAINT
            paint = {name: local.get(name, value) for name, value in inherited.items()}
            factor = opacity(local.get("opacity", "1"))
            alpha = known_product(parent.opacity if parent else 1, factor)
            matrix = parent.matrix if parent else geo.IDENTITY
            geometry_gap = parent.unmasked_geometry_gap if parent else None
            masked = (parent and parent.masked) or local.get("mask", "none") != "none"
            clips = parent.clips if parent else ()
            if geometry_gap is None:
                try:
                    matrix = geo.compose(matrix, geo.parse_transform(element.get("transform", "")))
                except geo.GeometryError as error:
                    geometry_gap = "Invalid SVG transform"
                    self.report.add("A00", "INVALID_TRANSFORM", str(error), element.get("id", tag))
                else:
                    a, b, c, d, _, _ = matrix
                    if a * d == b * c:
                        continue
                    if "transform" in inline or local.get("transform") != element.get("transform"):
                        geometry_gap = "CSS transform requires computed layout"
                    elif tag == "svg" and parent is not None:
                        geometry_gap = "Nested SVG needs its own viewport mapping"
                    elif (clip_ref := local.get("clip-path", "none")) != "none":
                        try:
                            clips += (self.clip(clip_ref, matrix),)
                        except geo.GeometryError as error:
                            geometry_gap = str(error)
            order += 1
            item = Item(element, order, parent, ancestors, matrix, paint, local, alpha, factor, clips, geometry_gap,
                        masked=masked, variables=variables)
            if parent is None:
                self.canvas = css_color.parse_color(local.get("background-color", local.get("background", "none")))
            self.collect(item)
            if tag != "foreignObject":
                stack.extend((child, item) for child in reversed(element))

    def collect(self, item):
        tag, classes, element, parent = item.tag, item.classes, item.element, item.parent
        role = element.get("data-et")
        item.node = parent.node if parent else None
        item.in_node_label = bool(item.node and (parent.in_node_label or "label" in classes))
        item.label = parent.label if parent else None
        label_group = role == "edge-label" or (tag == "g" and bool(classes & LABEL_GROUPS))
        if item.label and tag == "g" and item.label.item.classes & LABEL_GROUPS:
            label_group |= ("label" in classes or ("inner" in classes and "edgeTerminals" in item.label.item.classes))
        if label_group:
            owner = element.get("data-id") or (item.label.owner if item.label else None)
            item.label = Label(item, owner)
            self.labels.append(item.label)
        node_shape = tag == "circle" and bool(classes & {"node", "lollipop"})
        if item.visible and not item.label and (role == "node" or (tag == "g" and classes & NODES)
                                                or node_shape and item.node is None):
            item.node = Node(item, container=bool(classes & {"cluster", "composite"}))
            item.in_node_label = False
            self.nodes.append(item.node)
        elif item.visible and not item.label and role == "cluster" and "note-cluster" not in classes:
            item.node = Node(item, container=True)
            item.in_node_label = False
            self.containers.append(item.node)
        elif (item.visible and tag == "g" and "cluster" in classes and
              element.get(THEME_DEPTH) == "container"):
            item.node = Node(item, container=True)
            item.in_node_label = False
            self.container_surfaces.append(item.node)
        if not item.visible:
            return
        if item.masked and tag in SHAPES:
            self.masked_surfaces.append(item)
        if tag == "rect" and item.node is None and parent and parent.element.get("data-scene-role") == "node":
            self.compact_node_rects.append(item)
        if tag == "rect" and THEME_PLATE in classes:
            self.label_plates.append(item)
        item.title = parent.title if parent else None
        if not item.title and (classes & TITLE_GROUPS or role == "cluster-label"):
            item.title = item
            self.titles[item] = []
        if item.title and (tag == "rect" or tag == "foreignObject" and has_text(element)):
            if footprint := self.footprint(item):
                self.titles[item.title].append(footprint)
        if tag in {"text", "foreignObject"} and has_text(element):
            self.text_items.append(item)
        owner_id = element.get(MARKER_OWNER)
        if tag == "path" and "c4-relation-markers" in classes:
            # C4 copies the shaft's stroke width onto its independent marker path.
            self.check_markers(item, length(item.paint["stroke-width"]), marker_references(item))
            self.terminal_markers.append(item)
        elif owner_id is None and tag in {"path", "line", "polyline"} and is_edge(element):
            self.read_edge(item)
            if marker_references(item):
                self.terminal_markers.append(item)
        elif tag == "path" and (
            owner_id is not None
            or (element.get("aria-hidden") == "true" and element.get("fill") == element.get("stroke") == "none")
        ):
            # The shared cutout writer emits this path shape for unlinked markers as well.
            if references := marker_references(item):
                self.marker_carriers.append((item, owner_id, references))
                self.terminal_markers.append(item)
        if item.label:
            self.read_label(item)
        elif item.node:
            self.read_node_part(item)
        if tag in SHAPES and parent and parent.element.get(THEME_DEPTH) == "container":
            self.surfaces.append(item)
        if tag in SHAPES and element.get(THEME_DEPTH) != "layer":
            if any(ancestor.get(THEME_DEPTH) == "node" for ancestor in (*item.ancestors, element)):
                self.shadows.append(item)

    def read_edge(self, item):
        element = item.element
        try:
            width = length(item.paint["stroke-width"])
            if element.get("id"):
                self.marker_owners[element] = item, width
            self.check_markers(item, width, marker_references(item))
            stroke = known_product(paint_alpha(item.paint["stroke"]), opacity(item.paint["stroke-opacity"]), item.opacity)
            if stroke == 0 or width == 0:
                return
            if item.geometry_gap or stroke is None:
                self.miss_edge(item, item.geometry_gap or "Edge shaft uses unresolved paint or path geometry")
                return
            subpaths = edge_subpaths(item, self.work)
            paths = geo.polylines(subpaths)
            chains = geo.visible_chains(paths, item.clips, self.work)
            if not chains:
                if item.clips and any(math.dist(a, b) > geo.EPSILON for path in paths for a, b in pairwise(path)):
                    code, reason = "FULLY_CLIPPED_EDGE", "Edge shaft is entirely clipped"
                else:
                    code, reason = "DEGENERATE_EDGE", "Edge path has no drawable shaft length"
                self.report.add("A00", code, reason, item.name)
                self.miss_edge(item, reason)
                return
            endpoints = element.get("data-source"), element.get("data-target")
            scale = max_linear_scale(item.matrix)
            if item.local.get("vector-effect", "none") != "none":
                width = None
                scale = 1
            animated = item.classes & {"edge-animation-slow", "edge-animation-fast"}
            gap = dash_gap(item.paint["stroke-dasharray"], scale) if not animated and not element.get("pathLength") else None
            box = geo.bounds(p for chain in chains for p in chain)
            approximation = geo.FLATNESS if any(curve.curved for path in subpaths for curve in path) else 0.0
            self.edges.append(Edge(item, subpaths, chains, width, gap, endpoints, box, approximation))
        except geo.GeometryError as error:
            self.report.add("A00", "INVALID_EDGE_GEOMETRY", str(error), item.name)
            self.miss_edge(item, "Invalid SVG edge geometry")

    def miss_edge(self, item, reason):
        self.missed_edges.append(reason)
        if item.element.get("data-points"):
            data = item.element.get("d", "")
            if data.count("M") + data.count("m") > 1:
                self.missed_rough_edges.append(reason)

    def check_marker_carriers(self):
        for carrier, owner_id, references in self.marker_carriers:
            targets = self.ids.get(owner_id, ())
            owner = self.marker_owners.get(targets[0]) if len(targets) == 1 else None
            if owner is None:
                for reference in references:
                    self.marker_target(carrier.name, reference)
                self.report.skip("thick_markers", "Standalone marker shaft DOM id is missing or unresolved",
                                 len(references))
                continue
            item, width = owner
            self.check_markers(item, width, references, shaft_id=owner_id)

    def marker_target(self, name, reference):
        identifier = url_id(reference)
        if identifier is None:
            self.report.skip("marker_references", "Marker is not a local SVG reference")
            return None
        targets = self.ids.get(identifier, ())
        self.report.measured("marker_references")
        if len(targets) != 1 or local_name(targets[0]) != "marker":
            self.report.add("A08", "INVALID_MARKER_REFERENCE", "Missing, ambiguous or non-marker SVG reference",
                            name, identifier)
            return None
        return targets[0]

    def check_markers(self, item, width, references, *, shaft_id=None):
        for reference in references:
            marker = self.marker_target(shaft_id or item.name, reference)
            if marker is None:
                continue
            if width is not None and width < 5:
                continue
            marker_width = length(marker.get("markerWidth", "3"))
            units = marker.get("markerUnits", "strokeWidth")
            if (marker_width is None or width is None or units not in {"strokeWidth", "userSpaceOnUse"}
                    or item.local.get("vector-effect", "none") != "none"):
                self.report.skip("thick_markers", "Marker size or stroke width needs a computed viewport")
                continue
            if units == "strokeWidth":
                marker_width *= width
            self.report.measured("thick_markers")
            ratio = marker_width / width
            if not 1.35 <= ratio <= 6.0:
                self.report.add("A08", "MARKER_WIDTH_RATIO", "Marker width / stroke width is outside [1.35, 6.0]",
                                shaft_id or item.name, marker.get("id"), ratio=round(ratio, 3),
                                marker_width=marker_width, stroke_width=width)

    def read_label(self, item):
        label = item.label
        if item.tag in {"text", "foreignObject"} and has_text(item.element):
            label.text = True
            label.text_items.append(item)
        if item.tag not in {"rect", "foreignObject"}:
            return
        if item.tag == "foreignObject" and not has_text(item.element):
            return
        footprint = self.footprint(item)
        if footprint:
            if item.tag == "rect":
                label.plates.append(item)
                if THEME_PLATE not in item.classes:
                    label.boxes.append(footprint)
            else:
                label.boxes.append(footprint)
                label.html.append(item)
        elif item.geometry_gap or item.clips:
            label.uncertain_box = True

    def footprint(self, item):
        if item.geometry_gap or item.clips:
            return None
        try:
            box = rect_box(item.element)
        except geo.GeometryError:
            return None
        return Footprint(box, item.matrix) if box else None

    def read_node_part(self, item):
        node = item.node
        classes = item.classes
        if item.tag == "g" and "label" in classes:
            node.has_label = True
        if item.tag == "foreignObject" and has_text(item.element):
            node.has_label = True
            box = self.footprint(item)
            if box:
                node.text_boxes.append(box)
            else:
                node.native_text = True
        elif item.tag == "text" and has_text(item.element):
            node.native_text = True
            node.has_label = True
        if item.tag not in SHAPES or item.in_node_label or classes & {"collapsed-indicator", "divider"}:
            return
        if node.item.element.get("data-et") == "cluster" and (item.title or is_edge(item.element)
                                                               or item.element.get(MARKER_OWNER)):
            return
        if classes & {"composite", "cluster"}:
            node.container = True
        if "merman-rough-backing" in classes:
            node.backing.append(item)
        if item.tag == "path":
            if classes & {"er-hand-drawn-outline", "merman-rough-outline"}:
                node.outlines.append(item)
            elif "merman-rough-hachure" in classes or legacy_rough_hachure(item, node.backing):
                node.hatches.append(item)
        node.bodies.append(item)

    def shape(self, item, *, allow_masked=False):
        if item.unmasked_geometry_gap or item.masked and not allow_masked:
            return None
        if item not in self.shapes:
            try:
                self.shapes[item] = painted_fill(item, self.work)
            except geo.GeometryError:
                self.shapes[item] = None
        return self.shapes[item]


def has_text(element):
    return any(text.strip() for text in element.itertext())


def max_linear_scale(matrix):
    """Largest directional scale of the affine transform's linear part."""
    u, v = matrix[:2], matrix[2:4]
    x, y = geo.dot(u, u), geo.dot(v, v)
    return math.sqrt((x + y + math.hypot(x - y, 2 * geo.dot(u, v))) / 2)


def dash_pattern(value):
    if value.strip() == "none":
        return []
    parts = [length(part) for part in re.split(r"[\s,]+", value.strip()) if part]
    if any(part is None or part < 0 for part in parts):
        return None
    return parts * 2 if len(parts) % 2 else parts


def dash_gap(value, scale):
    """Upper bound on the visible-space length of a single off interval."""
    parts = dash_pattern(value)
    if parts is None:
        return None
    if not any(parts):
        return 0.0
    longest = gap = 0.0
    for on, off in zip(parts[::2] * 2, parts[1::2] * 2):
        gap = off if on > 0 else gap + off
        longest = max(longest, gap)
    return longest * scale


@dataclass
class Track:
    edge: Edge
    axis: int
    positions: tuple
    offsets: tuple
    width: float
    chain_index: int
    chain_distances: tuple[float, float, float]
    increasing: bool
    min_offset: float = field(init=False)
    max_offset: float = field(init=False)

    def __post_init__(self):
        self.min_offset = min(self.offsets)
        self.max_offset = max(self.offsets)

    def offset_at(self, coordinate):
        i = max(0, min(len(self.positions) - 2, bisect_right(self.positions, coordinate) - 1))
        t = (coordinate - self.positions[i]) / (self.positions[i + 1] - self.positions[i])
        return self.offsets[i] + (self.offsets[i + 1] - self.offsets[i]) * t

    def distances_from_anchor(self, end):
        start, finish, total = self.chain_distances
        return (total - finish, total - start) if end else (start, finish)


def axis_tracks(edge, axis, chains):
    matrix = edge.item.matrix
    width = edge.width * math.hypot(matrix[axis ^ 1], matrix[(axis ^ 1) + 2])
    for chain_index, chain in enumerate(chains):
        distances = tuple(accumulate((math.dist(a, b) for a, b in pairwise(chain)), initial=0.0))
        run = []
        direction = first_segment = 0
        for index, (a, b) in enumerate(pairwise(chain)):
            dx, dy = b[axis] - a[axis], b[axis ^ 1] - a[axis ^ 1]
            heading = (1 if dx > 0 else -1) if abs(dx) > geo.EPSILON and abs(dy) <= 0.053 * abs(dx) else 0
            if heading != direction and run:
                yield run, width, chain_index, (distances[first_segment], distances[index], distances[-1])
                run = []
            if heading:
                if not run:
                    run = [a]
                    first_segment = index
                run.append(b)
            direction = heading
        if run:
            yield run, width, chain_index, (distances[first_segment], distances[-1], distances[-1])


@dataclass(frozen=True)
class TrackStroke:
    signature: tuple
    continuous_prefix: float


def track_stroke(scene, edge):
    """Resolve the opaque brush and the length it paints from the start."""
    item, paint = edge.item, edge.item.paint
    stroke = paint["stroke"].strip().lower()
    if (len(edge.subpaths) != 1 or edge.width <= 0 or item.opacity != 1 or paint_alpha(stroke) != 1
            or opacity(paint["stroke-opacity"]) != 1 or paint["marker-mid"] != "none"):
        return None
    cap, join = paint["stroke-linecap"].strip().lower(), paint["stroke-linejoin"].strip().lower()
    try:
        fill = known_product(paint_alpha(paint["fill"]), opacity(paint["fill-opacity"]))
        miter = length(paint["stroke-miterlimit"])
        dash_offset = length(paint["stroke-dashoffset"]) if edge.dash_gap else 0
    except geo.GeometryError:
        return None
    if (fill != 0 or cap not in {"butt", "round", "square"}
            or join not in {"arcs", "bevel", "miter", "miter-clip", "round"}
            or miter is None or miter < 1):
        return None
    ancestor = item
    while ancestor is not None:
        scene.work.charge()
        if (ancestor.local.get("filter", "none") != "none"
                or ancestor.local.get("mix-blend-mode", "normal") != "normal"):
            return None
        ancestor = ancestor.parent

    prefix = math.inf
    if edge.dash_gap:
        if dash_offset != 0:
            return None
        parts = dash_pattern(paint["stroke-dasharray"])
        scene.work.charge(len(parts))
        prefix = 0.0
        for on, off in zip(parts[::2], parts[1::2]):
            prefix += on
            if off > 0:
                break
        # Use the minimum affine scale to bound the uninterrupted ink in root units.
        x, y, z, w = item.matrix[:4]
        prefix *= abs(x * w - y * z) / max_linear_scale(item.matrix)
    signature = stroke, edge.width, cap, join, miter, item.matrix[:4], item.clips
    return TrackStroke(signature, prefix)


def same_track_curve(first, second, work):
    if first.curved != second.curved or len(first.points) != len(second.points):
        return False
    work.charge(len(first.points) + 2)
    # Use roundoff tolerance for the same sampled curve and tangents.
    return (math.dist(first.start_direction, second.start_direction) <= geo.EPSILON
            and math.dist(first.end_direction, second.end_direction) <= geo.EPSILON
            and all(math.dist(a, b) <= geo.EPSILON for a, b in zip(first.points, second.points)))


def common_track_run(first, second, end, ink, work):
    """Walk the painted paths from an endpoint to their first divergence."""
    tip = -1 if end else 0
    first_tip, second_tip = draw_endpoints(first)[end], draw_endpoints(second)[end]
    if (math.dist(first_tip, second_tip) > geo.EPSILON
            or math.dist(first.chains[tip][tip], first_tip) > geo.EPSILON
            or math.dist(second.chains[tip][tip], second_tip) > geo.EPSILON):
        return None
    first_path, second_path = first.subpaths[0], second.subpaths[0]
    left = reversed(first_path) if end else iter(first_path)
    right = reversed(second_path) if end else iter(second_path)
    first_curve, second_curve = next(left, None), next(right, None)
    head, tail = (0, -1) if end else (-1, 0)
    point = first_tip
    walked = length_slack = 0.0
    while first_curve is not None and second_curve is not None:
        work.charge()
        p, q = first_curve.points[head], second_curve.points[head]
        dp, dq = math.dist(point, p), math.dist(point, q)
        if not first_curve.curved and dp <= geo.EPSILON:
            first_curve = next(left, None)
            continue
        if not second_curve.curved and dq <= geo.EPSILON:
            second_curve = next(right, None)
            continue
        if first_curve.curved or second_curve.curved:
            if (math.dist(point, first_curve.points[tail]) > geo.EPSILON
                    or not same_track_curve(first_curve, second_curve, work)):
                break
            walked += sum(math.dist(u, v) for u, v in pairwise(first_curve.points))
            # Bound the extra curve length over the flattened chords before a dash gap.
            length_slack += 4 * geo.FLATNESS * (len(first_curve.points) - 1)
            advance_first = advance_second = True
        else:
            if geo.dot(geo.difference(p, point), geo.difference(q, point)) <= 0:
                break
            # Use the original commands so consumed vertices cannot bend the other path.
            advance_first = (dp <= dq + geo.EPSILON
                             and geo.distance_to_segment(p, second_curve.points[tail], q) <= geo.EPSILON)
            advance_second = (dq <= dp + geo.EPSILON
                              and geo.distance_to_segment(q, first_curve.points[tail], p) <= geo.EPSILON)
            if not (advance_first or advance_second):
                break
            walked += min(dp, dq)
            length_slack += geo.EPSILON
        if walked + length_slack + geo.EPSILON >= ink:
            return None
        point = p if advance_first else q
        if advance_first:
            first_curve = next(left, None)
        if advance_second:
            second_curve = next(right, None)
    # Both branches must continue past the common stroke.
    if walked > geo.EPSILON and first_curve is not None and second_curve is not None:
        return walked, point
    return None


def track_exclusions(a, b, strokes, common_run):
    first, second = a.edge, b.edge
    shared = (set(first.endpoints) & set(second.endpoints)) - {None}
    first_tips, second_tips = draw_endpoints(first), draw_endpoints(second)
    for point in (point for owners, tips in ((first.endpoints, first_tips), (second.endpoints, second_tips))
                  for owner, point in zip(owners, tips) if owner in shared):
        coordinate, offset = point[a.axis], point[a.axis ^ 1]
        distance = min(max(track.min_offset - offset, offset - track.max_offset, 0) for track in (a, b))
        if distance < 18:
            radius = math.sqrt(18 ** 2 - distance ** 2)
            yield coordinate - radius, coordinate + radius

    if not shared or a.increasing != b.increasing:
        return
    first_stroke, second_stroke = strokes[first], strokes[second]
    if not first_stroke or not second_stroke or first_stroke.signature != second_stroke.signature:
        return
    ink = min(first_stroke.continuous_prefix, second_stroke.continuous_prefix)
    if ink <= 0:
        return
    for end, marker in enumerate(("marker-start", "marker-end")):
        first_far, second_far = first.endpoints[1 - end], second.endpoints[1 - end]
        if (not first.endpoints[end] or first.endpoints[end] != second.endpoints[end]
                or not first_far or not second_far or first_far == second_far
                or first.item.paint[marker] != second.item.paint[marker]
                or math.dist(first_tips[1 - end], second_tips[1 - end]) <= geo.EPSILON
                or a.chain_index != (len(first.chains) - 1 if end else 0)
                or b.chain_index != (len(second.chains) - 1 if end else 0)
                or (end and ink != math.inf)):
            continue
        left, right = (first, second) if first.item.order < second.item.order else (second, first)
        run = common_run(left, right, end, ink)
        if run is None:
            continue
        distance, split = run
        start_a, end_a = a.distances_from_anchor(end)
        start_b, end_b = b.distances_from_anchor(end)
        if max(start_a, start_b) + geo.EPSILON >= min(end_a, end_b, distance):
            continue
        # A later pass can have the same coordinates and a different route interval.
        start, finish = max(a.positions[0], b.positions[0]), min(a.positions[-1], b.positions[-1])
        if distance < min(end_a, end_b):
            if a.increasing != bool(end):
                finish = min(finish, split[a.axis])
            else:
                start = max(start, split[a.axis])
        if start < finish:
            yield start, finish


def draw_endpoints(edge):
    return edge.subpaths[0][0].points[0], edge.subpaths[-1][-1].points[-1]


def narrow_spans(a, b, start, end, required, work):
    cuts = {start, end}
    for track in (a, b):
        i, j = bisect_right(track.positions, start), bisect_right(track.positions, end)
        work.charge(j - i + 1)
        cuts.update(track.positions[i:j])
    spans = []
    for left, right in pairwise(sorted(cuts)):
        d0 = a.offset_at(left) - b.offset_at(left)
        d1 = a.offset_at(right) - b.offset_at(right)
        if abs(d0 - d1) < geo.EPSILON:
            if abs(d0) >= required:
                continue
            lo, hi = 0.0, 1.0
        else:
            low, high = sorted(((-required - d0) / (d1 - d0), (required - d0) / (d1 - d0)))
            lo, hi = max(0.0, low), min(1.0, high)
            if hi <= lo:
                continue
        begin, finish = left + lo * (right - left), left + hi * (right - left)
        if spans and abs(begin - spans[-1][1]) <= geo.EPSILON:
            spans[-1] = spans[-1][0], finish
        else:
            spans.append((begin, finish))
    return spans


def check_tracks(scene):
    report, work = scene.report, scene.work
    tested, found = set(), set()
    eligible = []
    for edge in scene.edges:
        if edge.width is None:
            report.skip("track_spacing", "Stroke width or vector effect needs computed paint")
        elif edge.dash_gap is None or edge.dash_gap >= 12:
            report.skip("track_spacing", "Long or unresolved dash gaps can remove the track")
        else:
            eligible.append(edge)
            if len(edge.subpaths) > 1 and edge.recovered is None:
                report.skip("track_spacing", "Compound shaft has no verified ordered route")

    names = Counter(edge.item.name for edge in eligible)
    strokes = {edge: track_stroke(scene, edge) for edge in eligible if edge.endpoints != (None, None)}

    @lru_cache(maxsize=1024)
    def common_run(first, second, end, ink):
        return common_track_run(first, second, end, ink, work)

    def track_name(item):
        name = item.name
        if names[name] == 1 and len(name) <= MAX_DIAGNOSTIC_CHARS:
            return name
        suffix = f" [{item.order}]"
        if dom_id := item.element.get("id"):
            suffix += f" ({diagnostic_text(dom_id, 64)})"
        return diagnostic_text(name, MAX_DIAGNOSTIC_CHARS - len(suffix)) + suffix

    for supplemental, axis in product((False, True), (0, 1)):
        if supplemental and not any(edge.recovered for edge in eligible):
            break
        tracks = []
        for edge in eligible:
            chains = edge.recovered.chains if supplemental and edge.recovered else edge.chains
            for run, width, chain_index, distances in axis_tracks(edge, axis, chains):
                delta = run[-1][axis] - run[0][axis]
                if abs(delta) < 12:
                    continue
                if delta < 0:
                    run.reverse()
                tracks.append(Track(edge, axis, tuple(p[axis] for p in run), tuple(p[axis ^ 1] for p in run),
                                    width, chain_index, distances, delta > 0))
        if not tracks:
            continue
        tested.update(track.edge for track in tracks)
        tracks.sort(key=lambda track: track.min_offset)
        largest_width = max(track.width for track in tracks)
        for i, a in enumerate(tracks):
            for j in range(i + 1, len(tracks)):
                work.charge()
                b = tracks[j]
                perpendicular = b.min_offset - a.max_offset
                if perpendicular >= max((a.width + largest_width) / 2 + 3, 6):
                    break
                if supplemental and not (a.edge.recovered or b.edge.recovered):
                    continue
                first, second = a.edge.item, b.edge.item
                if first is second:
                    continue
                pair = tuple(sorted((first.order, second.order)))
                required = max((a.width + b.width) / 2 + 3, 6)
                start = max(a.positions[0], b.positions[0])
                end = min(a.positions[-1], b.positions[-1])
                if end - start < 12 or perpendicular >= required or pair in found:
                    continue
                spans = narrow_spans(a, b, start, end, required, work)
                if not spans:
                    continue
                for left, right in track_exclusions(a, b, strokes, common_run):
                    spans = [piece for lo, hi in spans for piece in ((lo, min(left, hi)), (max(lo, right), hi))
                             if piece[1] - piece[0] >= 12]
                    if not spans:
                        break
                witness = max(spans, key=lambda span: span[1] - span[0], default=(0, 0))
                overlap = witness[1] - witness[0]
                if overlap >= 12:
                    midpoint = sum(witness) / 2
                    gap = abs(a.offset_at(midpoint) - b.offset_at(midpoint))
                    elements = sorted((track_name(first), track_name(second)))
                    basis = {"basis": "verified route receipt"} if supplemental else {}
                    report.add("A01", "PARALLEL_TRACKS", "Parallel shafts have insufficient centerline separation",
                               *elements, gap=round(gap, 3), required_gap=round(required, 3), overlap=round(overlap, 3),
                               **basis)
                    found.add(pair)
    if len(tested) > 1:
        report.measured("track_spacing", len(tested))


def cosine(a, b):
    length_product = math.hypot(*a) * math.hypot(*b)
    return geo.dot(a, b) / length_product if length_product > geo.EPSILON else 1.0


def fully_visible(points, clips, work):
    if not clips:
        return True
    return all(sum(math.dist(x, y) for x, y in geo.line_in_region(a, b, region, work))
               >= math.dist(a, b) - geo.EPSILON for a, b in pairwise(points) for region in clips)


def check_corners(scene, max_rounded_arm):
    sharp, rounded = set(), set()
    for edge in scene.edges:
        look = edge.item.element.get("data-look")
        if (look == "handDrawn" and scene.report.diagram != "block") or len(edge.subpaths) != 1:
            scene.report.skip("corner_grammar", "Rough or compound shaft has no single corner sequence")
            continue
        scene.report.measured("corner_grammar")
        curves = [curve for curve in edge.subpaths[0] if curve.start_direction != (0, 0)]
        for before, after in pairwise(curves):
            incoming, outgoing = before.end_direction, after.start_direction
            if abs(cosine(incoming, outgoing)) <= 0.09:
                points = (before.points[-2], before.points[-1], after.points[1])
                if min(math.dist(a, b) for a, b in pairwise(points)) > 0.5 and fully_visible(points, edge.item.clips, scene.work):
                    sharp.add(edge.item.name)
        for curve in curves:
            u, v = curve.start_direction, curve.end_direction
            if not curve.curved or abs(cosine(u, v)) > 0.09:
                continue
            # Intersect the tangent rays to get the two arms of the rounded corner.
            chord = geo.difference(curve.points[-1], curve.points[0])
            cross = geo.cross(u, v)
            if not cross:
                continue
            arm_a = geo.cross(chord, v) / cross * math.hypot(*u)
            arm_b = geo.cross(u, chord) / cross * math.hypot(*v)
            if min(arm_a, arm_b) <= 0.5 or not fully_visible(curve.points, edge.item.clips, scene.work):
                continue
            rounded.add(edge.item.name)
            if max_rounded_arm is not None and max(arm_a, arm_b) > max_rounded_arm + geo.FLATNESS:
                scene.report.add("A02", "OVERSIZED_CORNER", "Rounded corner exceeds its arm budget",
                                 edge.item.name, arm=round(max(arm_a, arm_b), 3), limit=max_rounded_arm)
    if sharp and rounded:
        scene.report.add("A02", "MIXED_CORNERS", "Sharp right angles coexist with rounded corners",
                         *sorted(sharp | rounded), sharp_edges=len(sharp), rounded_edges=len(rounded))


def straight_runs(chain):
    """Coalesce sampled chords whose heading remains close to a straight arm."""
    start = 0
    for end in range(2, len(chain)):
        heading = geo.difference(chain[end - 1], chain[start])
        if cosine(heading, geo.difference(chain[end], chain[end - 1])) < 0.999:
            yield start, end - 1
            start = end - 1
    yield start, len(chain) - 1


def find_hairpin(chain, work):
    runs = [(i, j) for i, j in straight_runs(chain) if math.dist(chain[i], chain[j]) >= 8]
    distances = [0.0]
    for a, b in pairwise(chain):
        distances.append(distances[-1] + math.dist(a, b))
    for index, (i, j) in enumerate(runs):
        a, b = chain[i], chain[j]
        heading = geo.difference(b, a)
        span = math.hypot(*heading)
        for next_index in range(index + 1, len(runs)):
            work.charge()
            k, m = runs[next_index]
            if distances[k] - distances[j] > 24:
                break
            c, d = chain[k], chain[m]
            if cosine(heading, geo.difference(d, c)) > math.cos(math.radians(170)):
                continue
            pc, pd = (geo.dot(heading, geo.difference(p, a)) / span for p in (c, d))
            overlap = min(span, pc) - max(0, pd)
            width = max(abs(geo.cross(heading, geo.difference(p, a))) / span for p in (c, d))
            if overlap >= 8 and geo.EPSILON < width < 10:
                return width
    return None


def self_intersects(chains, endpoints, work):
    segments = [(geo.bounds((a, b)), chain, i, a, b)
                for chain, points in enumerate(chains) for i, (a, b) in enumerate(pairwise(points))]
    segments.sort(key=lambda segment: segment[0][0])
    for i, (box, chain, index, a, b) in enumerate(segments):
        for j in range(i + 1, len(segments)):
            work.charge()
            other, other_chain, other_index, c, d = segments[j]
            if other[0] > box[2]:
                break
            if (chain == other_chain and abs(index - other_index) <= 1) or not geo.boxes_touch(box, other):
                continue
            hit = geo.line_intersection(a, b, c, d)
            if (geo.collinear_overlap(a, b, c, d) > geo.EPSILON or
                    hit is not None and not any(math.dist(geo.lerp(a, b, hit[0]), p) < geo.EPSILON for p in endpoints)):
                return True
    return False


def check_route_shape(scene):
    report = scene.report
    for edge in scene.edges:
        recovered = edge.recovered
        if len(edge.subpaths) > 1 and (recovered is None or not recovered.chains):
            reason = ("Clip leaves no verified route segment visible" if recovered else
                      "Compound shaft has no verified ordered route")
            for check in ("backtrack", "hairpin", "self_intersection"):
                report.skip(check, reason)
            continue
        chains = recovered.chains if recovered else edge.chains
        endpoints = (recovered.path[0], recovered.path[-1]) if recovered else draw_endpoints(edge)
        basis = {"basis": "verified route receipt"} if recovered else {}
        report.measured("self_intersection")
        if self_intersects(chains, endpoints, scene.work):
            report.add("A04", "SELF_INTERSECTION", "A shaft intersects itself away from its terminals", edge.item.name,
                       **basis)
        report.measured("backtrack")
        report.measured("hairpin")
        if any(geo.collinear_overlap(a, b, b, c) > geo.EPSILON or
               min(math.dist(a, b), math.dist(b, c)) > 0.5
               and cosine(geo.difference(b, a), geo.difference(c, b)) <= math.cos(math.radians(170))
               for chain in chains for a, b, c in zip(chain, chain[1:], chain[2:])):
            report.add("A04", "BACKTRACK", "Adjacent visible shaft segments turn back by at least 170 degrees",
                       edge.item.name, **basis)
        for chain in chains:
            if (width := find_hairpin(chain, scene.work)) is not None:
                report.add("A04", "HAIRPIN", "A tight U-turn has opposing arms less than 10 units apart",
                           edge.item.name, width=round(width, 3), **basis)
                break


def overlap_witness(first, second):
    """Minimum projection overlap on normals to the two transformed boxes."""
    if not first or not second:
        return 0
    minimum = math.inf
    for polygon in (first, second):
        for a, b in pairwise(polygon[:3]):
            dx, dy = geo.difference(b, a)
            norm = math.hypot(dx, dy)
            normal = -dy / norm, dx / norm
            x, y = ([geo.dot(normal, p) for p in poly] for poly in (first, second))
            minimum = min(minimum, min(max(x), max(y)) - max(min(x), min(y)))
    return minimum


def c4_clip_box(label, edge):
    """C4's own rectangular label cutout is measured ink padded by 2 units."""
    if edge.item.geometry_gap or not edge.item.local.get("clip-path") or not edge.item.clips:
        return None
    region = edge.item.clips[-1]
    if (len(region) != 1 or not region[0].evenodd or len(region[0].contours) < 2
            or not all(clip_is_rectangular(contour) for contour in region[0].contours)):
        return None
    outer, *tiles = (geo.bounds(contour) for contour in region[0].contours)
    x, y = geo.transform_point(label.item.matrix, (0, 0))
    matches = [tile for tile in tiles if outer[0] < tile[0] <= x <= tile[2] < outer[2]
               and outer[1] < tile[1] <= y <= tile[3] < outer[3]]
    if len(matches) != 1:
        return None
    # The host shaft's cutout cannot independently verify its own label coverage.
    left, top, right, bottom = matches[0]
    box = left + 2, top + 2, right - 2, bottom - 2
    return Footprint(box) if box[0] < box[2] and box[1] < box[3] else None


def use_label_footprints(scene, labels):
    if scene.report.diagram == "swimlane":
        plates = {(plate.parent, plate.order): plate for plate in scene.label_plates}
        for label in labels:
            if label.boxes or label.uncertain_box or not (group := label.item.parent):
                continue
            if group.element.get("data-et") != "edge-label":
                continue
            # Native SVG text is a sibling of the authored-size plate. Its empty
            # label rect and the synthetic group's 0.1px rect carry no ink bounds.
            plate = plates.get((group.parent, group.order - 1))
            if plate and (box := scene.footprint(plate)):
                label.boxes.append(box)
    elif scene.report.diagram == "c4":
        owners = defaultdict(list)
        for edge in scene.edges:
            owners[edge.item.element.get("data-id")].append(edge)
        for label in labels:
            edges = owners.get(label.owner, ()) if label.owner else ()
            if not label.boxes and not label.uncertain_box and len(edges) == 1:
                if box := c4_clip_box(label, edges[0]):
                    label.boxes.append(box)
                    label.clip_proxy = True


def backing_opacity(plate, edge):
    common = set(edge.ancestors)
    alpha = known_product(paint_alpha(plate.paint["fill"]), opacity(plate.paint["fill-opacity"]))
    while plate is not None and plate.element not in common:
        if plate.local.get("filter", "none") != "none":
            return None
        alpha = known_product(alpha, plate.opacity_factor)
        plate = plate.parent
    return alpha


def possible_html_backing(scene, foreign_object):
    if foreign_object.opacity != 1:
        return False
    stack = [(child, foreign_object.ancestors + (foreign_object.element,), foreign_object.variables)
             for child in foreign_object.element]
    while stack:
        element, ancestors, variables = stack.pop()
        if not element.tag.startswith(f"{{{XHTML}}}") and "}" in element.tag:
            continue
        local, variables = scene.computed_style(element, ancestors, variables)
        if (local.get("display") == "none" or local.get("visibility") == "hidden"
                or opacity(local.get("opacity", "1")) != 1):
            continue
        for prop in ("background", "background-color"):
            if prop in local and paint_alpha(local[prop]) in (None, 1.0):
                return True
        stack.extend((child, ancestors + (element,), variables) for child in element)
    return False


def exposed_length(edge, fills, work, covers=(), *, clips=(), boundary=True):
    longest = 0.0
    for chain in geo.visible_chains(edge.chains, (fills, *clips), work, boundary=boundary):
        run = 0.0
        end = None
        for a, b in pairwise(chain):
            pieces = geo.line_in_region(a, b, covers, work, inside=False) if covers else [(a, b)]
            for p, q in pieces:
                if end is None or math.dist(p, end) > geo.EPSILON:
                    run = 0.0
                run += math.dist(p, q)
                longest = max(longest, run)
                end = q
            if not pieces or math.dist(end, b) > geo.EPSILON:
                end = None
    return longest


def check_labels(scene):
    report, work = scene.report, scene.work
    labels = [label for label in scene.labels if label.text]
    if not labels:
        return
    use_label_footprints(scene, labels)
    # Flowchart emits theme backplates beside its label groups. State and usecase
    # can emit them inside an outer label group, before the actual text group.
    plates = [(plate, scene.shape(plate)) for plate in scene.label_plates]
    plates = [(plate, shape) for plate, shape in plates if shape and shape.box and not plate.clips]
    polygons = [[box.polygon() for box in label.boxes] for label in labels]
    for i, j in combinations(range(len(labels)), 2):
        work.charge()
        first, second = labels[i], labels[j]
        if (not first.boxes or not second.boxes or first.uncertain_box or second.uncertain_box
                or first.clip_proxy or second.clip_proxy):
            report.skip("label_overlap", "Label lacks a rendered layout box")
            continue
        report.measured("label_overlap")
        work.charge(len(polygons[i]) * len(polygons[j]))
        overlap = max(overlap_witness(a, b) for a in polygons[i] for b in polygons[j])
        if overlap > 1:
            report.add("A03", "LABEL_OVERLAP", "Independent edge label boxes overlap",
                       first.item.name, second.item.name, overlap=round(overlap, 3))
    for index, label in enumerate(labels):
        if not label.boxes or label.uncertain_box:
            if scene.edges or scene.missed_edges:
                report.skip("edge_through_label", "Label lacks a rendered layout box")
            if scene.nodes:
                report.skip("label_on_node_text", "Edge label lacks a rendered layout box")
            continue
        for node in scene.nodes:
            work.charge()
            if node.native_text:
                report.skip("label_on_node_text", "Node SVG text has no rendered bounds")
            if node.text_boxes and not label.clip_proxy:
                report.measured("label_on_node_text")
                work.charge(len(polygons[index]) * len(node.text_boxes))
                overlap = max(overlap_witness(a, box.polygon()) for a in polygons[index] for box in node.text_boxes)
                if overlap > 1:
                    report.add("A03", "LABEL_ON_NODE_TEXT", "Edge label overlaps a node text box",
                               label.item.name, node.item.name, overlap=round(overlap, 3))
        fills = [geo.Fill((box.polygon(inset=2 + geo.EPSILON),)) for box in label.boxes]
        fills = [fill for fill in fills if fill.box]
        if not fills:
            continue
        interior = geo.union_bounds(fill.box for fill in fills)
        html_backing = [item for item in label.html if possible_html_backing(scene, item)]
        candidates = []
        for plate, shape in plates:
            work.charge()
            if geo.boxes_touch(interior, shape.box):
                candidates.append((plate, shape))
        candidates.extend((item, scene.shape(item)) for item in label.plates if THEME_PLATE not in item.classes)
        for edge in scene.edges:
            work.charge()
            if label.clip_proxy and label.owner == edge.item.element.get("data-id"):
                report.skip("edge_through_label", "Host clip provides the only caption bounds")
                continue
            if not geo.boxes_touch(interior, edge.box):
                report.measured("edge_through_label")
                continue
            covers = []
            uncertain = any(item.order > edge.item.order for item in html_backing)
            for item, shape in candidates:
                if item.order <= edge.item.order:
                    continue
                alpha = backing_opacity(item, edge.item)
                if alpha == 1 and shape is not None:
                    covers.append(shape)
                elif alpha is None or alpha == 1:
                    uncertain = True
            exposure = exposed_length(edge, fills, work, covers)
            if exposure > geo.FLATNESS and (uncertain or edge.dash_gap is None or 0 < exposure <= edge.dash_gap):
                reason = "Label backing coverage needs computed paint" if uncertain else "Dash phase can hide the crossing"
                report.skip("edge_through_label", reason)
                continue
            report.measured("edge_through_label")
            if exposure > geo.FLATNESS:
                report.add("A03", "EDGE_THROUGH_LABEL", "Visible shaft enters a label's inset without a covering plate",
                           edge.item.name, label.item.name, exposed_length=round(exposure, 3))


def has_zero_size_junction_body(item, parts):
    """Recognize the explicit point junction emitted by Architecture."""
    if "architecture-junction" not in item.classes or len(parts) != 1:
        return False
    body, shape = parts[0]
    return (body.tag == "rect" and shape is not None and shape.box is None
            and all(length(body.element.get(axis, "")) == 0 for axis in ("width", "height")))


def body_shapes(scene, node, *, container_boundary=False):
    """Select the backing or principal body, omitting badges and internal decorations."""
    if node.backing:
        return [(item, scene.shape(item)) for item in node.backing]
    candidates = [(item, scene.shape(item)) for item in node.bodies
                  if (item is node.item or item.parent is node.item or item.classes & {"label-container", "outer-path"}
                      or item.parent.parent is node.item)]
    if has_zero_size_junction_body(node.item, candidates):
        return candidates
    candidates = [(item, shape) for item, shape in candidates if shape and shape.box]
    if not candidates:
        return []
    primary_classes = {"label-container", "outer-path"} | ({"outer"} if container_boundary else set())
    primary = [entry for entry in candidates if entry[0].classes & primary_classes]
    opaque = [entry for entry in (primary or candidates) if paint_alpha(entry[0].paint["fill"]) not in (0, None)]
    return [max(opaque or primary or candidates, key=lambda entry: box_area(entry[1].box))]


def box_area(box):
    return (box[2] - box[0]) * (box[3] - box[1])


def route_receipt(edge, work):
    encoded = edge.item.element.get("data-points")
    if not encoded:
        return ()
    work.charge(len(encoded))
    try:
        points = json.loads(base64.b64decode(encoded, validate=True))
    except (binascii.Error, ValueError, RecursionError):
        return ()
    return points if isinstance(points, list) and len(points) >= 2 else ()


def receipt_point(edge, point):
    return geo.transform_point(edge.item.matrix, (geo.finite(float(point["x"])),
                                                  geo.finite(float(point["y"]))))


def distinct_points(points):
    result = []
    for point in points:
        if not result or math.dist(result[-1], point) > geo.EPSILON:
            result.append(point)
    return tuple(result)


def marker_covers_contact(scene, carrier, subpaths, end, anchor):
    targets = scene.ids.get(url_id(carrier.paint["marker-end" if end else "marker-start"]), ())
    if len(targets) != 1 or targets[0] not in scene.marker_ancestors or not clip_contains(anchor, carrier.clips, scene.work):
        return False
    marker = targets[0]
    try:
        terminal = [subpaths[-1 if end else 0]]
        placement, view, viewport, _, _ = marker_placement(scene, carrier, terminal, marker, end)
        if viewport:
            viewport_point = geo.inverse_vector(placement, geo.difference(anchor, placement[4:]))
            if not geo.boxes_touch((*viewport_point, *viewport_point), viewport, geo.EPSILON):
                return False
        for leaf, xform, paint, filled, stroked in marker_leaves(scene, marker, carrier):
            transform = geo.compose(geo.compose(placement, view), xform)
            paths = shape_paths(leaf, transform, scene.work)
            if filled and geo.Fill(paths, paint["fill-rule"]).contains(anchor, scene.work):
                return True
            width = length(paint["stroke-width"]) if stroked else 0
            if width and dash_gap(paint["stroke-dasharray"], 1) == 0:
                if local_name(leaf) == "polygon":
                    paths = [(*p, p[0]) for p in paths if p]
                scene.work.charge(sum(len(path) for path in paths))
                if any(geo.stroke_strip_distance(anchor, a, b, transform, width / 2) <= geo.FLATNESS
                       for path in paths for a, b in pairwise(path) if a != b):
                    return True
    except geo.GeometryError:
        return False
    return False


def trim_rough_receipt(scene, edge, path, drawn, carriers):
    """Remove only an evidenced, collinear terminal setback from a receipt."""
    result = list(path)
    for end in (0, 1):
        terminal, neighbor = (-1, -2) if end else (0, 1)
        paint = drawn[terminal]
        tip = paint[terminal]
        tangent = geo.difference(tip, paint[neighbor]) if end else geo.difference(paint[neighbor], tip)
        anchor, other = path[terminal], path[neighbor]
        contact = geo.project_to_segment(tip, anchor, other)
        if (math.dist(tip, contact) > geo.FLATNESS or math.dist(contact, other) <= geo.EPSILON
                or cosine(tangent, geo.difference(anchor, other) if end else geo.difference(other, anchor)) < .99):
            continue
        if math.dist(anchor, contact) > ROUGH_ROUTE_DRIFT and (
                marker_covers_contact(scene, edge.item, edge.subpaths, end, anchor) or any(
                    marker_covers_contact(scene, item, paths, end, anchor) for item, paths in carriers
                    if math.dist(terminal_pose(paths, end)[0], tip) <= geo.FLATNESS)):
            result[terminal] = contact
    if len(result) == 2 and geo.dot(geo.difference(*result), geo.difference(*path)) <= 0:
        return path
    return tuple(result)


def rough_passes(drawn, path):
    # The emitters can repeat a whole stroke or repeat each leg before starting
    # the next leg. Preserve directed DOM order in either representation.
    join = 1.5
    groups = []
    for stroke in drawn:
        first = groups[-1][0] if groups else ()
        if (first and max(math.dist(stroke[0], first[0]), math.dist(stroke[-1], first[-1])) <= join
                and (stroke[0] != first[-1] or stroke[-1] != first[0])):
            groups[-1].append(stroke)
        else:
            groups.append([stroke])
    for side in (0, -1):
        points = []
        continuous = True
        for group in groups:
            stroke = group[side]
            gap = math.dist(points[-1], stroke[0]) if points else 0
            if gap > join and max(math.dist(points[-1], path[-1]), math.dist(stroke[0], path[0])) <= ROUGH_ROUTE_DRIFT:
                yield distinct_points(points), continuous
                points, gap, continuous = [], 0, True
            if gap > join:
                yield (), False
                break
            continuous &= gap <= geo.EPSILON
            points.extend(stroke)
        else:
            yield distinct_points(points), continuous


def rough_drift(receipt, trimmed, shaft, limit, work):
    # A marker setback excuses absent shaft ink on the trimmed interval. Ink
    # beside a different sketch pass can still follow the original receipt.
    for source, target, direction in ((trimmed, shaft, "receipt_to_shaft"), (shaft, receipt, "shaft_to_receipt")):
        if (witness := geo.directed_path_gap(source, target, limit, work)) is not None:
            gap, point = witness
            return gap, point, direction
    return None


def exterior_shaft_strokes(scene, edge, drawn, receipt, junctions):
    wires = [None, None]
    if scene.report.diagram != "architecture" or not junctions:
        return drawn, tuple(wires)
    # Architecture emits the exterior shaft first and then its internal wires.
    # Only omit a suffix that independently joins a declared junction center to
    # the corresponding end of the exterior receipt.
    suffix = len(drawn)
    for stroke in reversed(drawn[1:]):
        matched = False
        for end, (owner, terminal) in enumerate(zip(edge.endpoints, (receipt[0], receipt[-1]))):
            scene.work.charge(len(stroke))
            centers = junctions.get(owner, ())
            if len(centers) != 1:
                continue
            center = centers[0]
            toward_terminal = stroke if math.dist(stroke[0], center) <= math.dist(stroke[-1], center) else stroke[::-1]
            if (max(math.dist(toward_terminal[0], center), math.dist(toward_terminal[-1], terminal)) <= geo.FLATNESS
                    and all(geo.distance_to_segment(p, center, terminal) <= geo.FLATNESS for p in stroke)):
                wires[end] = toward_terminal
                matched = True
                break
        if not matched:
            break
        suffix -= 1
    return drawn[:suffix], tuple(wires)


def verify_rough_routes(scene):
    report, work = scene.report, scene.work
    for reason, count in Counter(scene.missed_rough_edges).items():
        report.skip("rough_route_drift", reason, count)
        report.skip("rough_route_order", reason, count)
    standalone = defaultdict(list)
    by_geometry = defaultdict(list)
    junctions = defaultdict(list)
    for node in scene.nodes:
        if "architecture-junction" not in node.item.classes:
            continue
        parts = body_shapes(scene, node)
        if len(parts) != 1 or parts[0][0].tag != "rect" or not parts[0][1]:
            continue
        body, shape = parts[0]
        if shape.box:
            left, top, right, bottom = shape.box
            junctions[node.item.name].append(((left + right) / 2, (top + bottom) / 2))
        elif has_zero_size_junction_body(node.item, parts):
            x, y = (length(body.element.get(axis, "0")) for axis in ("x", "y"))
            if x is not None and y is not None:
                junctions[node.item.name].append(geo.transform_point(body.matrix, (x, y)))
    for item, owner, _ in scene.marker_carriers:
        if owner is not None and len(scene.ids.get(owner, ())) == 1:
            standalone[owner].append(item)
        elif owner is None and item.element.get("d"):
            by_geometry[item.parent, item.matrix, item.element.get("d")].append(item)
    signatures = Counter((edge.item.parent, edge.item.matrix, edge.item.element.get("d")) for edge in scene.edges)
    for edge in scene.edges:
        if len(edge.subpaths) == 1:
            continue
        try:
            raw = route_receipt(edge, work)
            if not raw or any(not isinstance(p, dict) or any(type(p.get(axis)) not in {int, float} for axis in "xy")
                              for p in raw):
                raise geo.GeometryError("Compound shaft lacks a valid data-points receipt")
            receipt = distinct_points(receipt_point(edge, p) for p in raw)
            if len(receipt) < 2:
                raise geo.GeometryError("Compound shaft receipt has no drawable length")
        except (ValueError, OverflowError) as error:
            reason = str(error) if isinstance(error, geo.GeometryError) else "Route receipt has out-of-range coordinates"
            report.skip("rough_route_drift", reason)
            report.skip("rough_route_order", reason)
            continue

        drawn = [p for path in geo.polylines(edge.subpaths) if len(p := distinct_points(path)) >= 2]
        drawn, wires = exterior_shaft_strokes(scene, edge, drawn, receipt, junctions)
        candidates = standalone.get(edge.item.element.get("id"), ())
        signature = edge.item.parent, edge.item.matrix, edge.item.element.get("d")
        if not candidates and signatures[signature] == 1 and len(by_geometry.get(signature, ())) == 1:
            candidates = by_geometry[signature]
        carriers = []
        for item in candidates:
            try:
                paths = edge_subpaths(item, work)
            except geo.GeometryError:
                continue
            if paths:
                carriers.append((item, paths))
        if not drawn:
            report.skip("rough_route_drift", "No drawable strokes corroborate the receipt")
            report.skip("rough_route_order", "No drawable strokes corroborate the receipt")
            continue
        ideal = receipt
        centerline = edge.item.element.get(ROUGH_CENTERLINE)
        if centerline is not None:
            try:
                paths = geo.parse_path(centerline, edge.item.matrix, work)
                if scene.report.diagram == "architecture":
                    paths = paths[:1]
                if len(paths) != 1 or not paths[0] or len(ideal := distinct_points(geo.polylines(paths)[0])) < 2:
                    raise geo.GeometryError("Expected one drawable centerline")
            except geo.GeometryError as error:
                report.measured("rough_route_drift")
                report.add("A18", "INVALID_ROUGH_CENTERLINE", str(error), edge.item.name)
                report.skip("rough_route_order", "Invalid pre-sketch centerline")
                continue
        path = (ideal if centerline is not None else
                trim_rough_receipt(scene, edge, receipt, drawn, carriers))
        original = geo.path_segments((ideal,))
        trimmed = geo.path_segments((path,)) if path != receipt else original
        shaft = geo.path_segments(drawn)
        tolerance = edge.approximation + (geo.FLATNESS if centerline is not None else 0)
        limit = ROUGH_ROUTE_DRIFT
        if drift := rough_drift(original, trimmed, shaft, limit + tolerance, work):
            gap, point, direction = drift
            report.measured("rough_route_drift")
            report.add("A18", "ROUGH_ROUTE_DRIFT", "Drawn shaft and route receipt differ by more than six units",
                       edge.item.name, minimum_drift=round(gap - tolerance, 6), limit=limit, direction=direction,
                       point=[round(p, 3) for p in point])
            report.skip("rough_route_order", "Route receipt is too far from the drawn shaft")
            continue
        if tolerance and rough_drift(original, trimmed, shaft, limit - tolerance, work):
            reason = "Sketch drift straddles six units within curve sampling tolerance"
            report.skip("rough_route_drift", reason)
            report.skip("rough_route_order", reason)
            continue
        report.measured("rough_route_drift")

        passes = dict.fromkeys(rough_passes(drawn, path))
        if any(len(ink) < 2 or not geo.paths_follow_order(path, ink, limit - tolerance, work) for ink, _ in passes):
            report.skip("rough_route_order", "Painted subpaths do not corroborate receipt traversal order")
            continue
        painted = next((ink for ink, continuous in passes if continuous), None)
        # The pre-sketch shaft includes paint-time rounding. Recover the layout polyline
        # for route grammar only when its traversal is corroborated by the actual ink.
        canonical = path
        if centerline is not None:
            trimmed_layout = trim_rough_receipt(scene, edge, receipt, drawn, carriers)
            if geo.paths_follow_order(trimmed_layout, path, limit - tolerance, work):
                canonical = trimmed_layout
        chains = geo.visible_chains((canonical,), edge.item.clips, work)
        if edge.item.clips:
            # Clip the receipt conservatively. Paint near a removed corner can
            # disappear several units earlier than its ideal orthogonal center.
            ink = geo.path_segments(edge.chains)
            chains = geo.chains_near_segments(chains, ink, limit - tolerance, work)
        report.measured("rough_route_order")
        edge.recovered = RecoveredRoute(canonical, chains, (receipt[0], receipt[-1]), painted, wires)


def contact_points(edge, work, *, verified=True):
    painted = draw_endpoints(edge)
    if verified and len(edge.subpaths) > 1:
        return edge.recovered.contacts if edge.recovered else painted
    # The renderer's route receipt preserves contacts before the painted shaft is
    # shortened for markers. All collision tests still use the painted path.
    points = route_receipt(edge, work)
    if not points:
        return painted
    try:
        result = []
        for point, tip in zip((points[0], points[-1]), painted):
            raw = receipt_point(edge, point)
            result.append(raw if math.dist(raw, tip) <= 24 + (edge.width or 0) else tip)
        return tuple(result)
    except (KeyError, ValueError, TypeError, OverflowError):
        return painted


def measure_contacts(scene, bodies):
    # Infer only unambiguous contacts on an emitted outline. Unresolved owners
    # cannot establish a shared track run or excuse a node penetration.
    outlines = [(node.item.name, shape, item.clips) for node, parts in bodies.items()
                for item, shape in parts if shape and shape.box]
    for edge in scene.edges:
        owners = list(edge.endpoints)
        for index, (owner, point) in enumerate(zip(owners, contact_points(edge, scene.work, verified=False))):
            if owner is not None:
                continue
            matches = set()
            for name, shape, clips in outlines:
                scene.work.charge()
                x, y = point
                if not geo.boxes_touch((x, y, x, y), shape.box, 2):
                    continue
                scene.work.charge(len(shape.sides))
                if (any(geo.distance_to_segment(point, a, b) <= 2 for a, b, _ in shape.sides)
                        and all(any(fill.contains(point, scene.work) for fill in region) for region in clips)):
                    matches.add(name)
            if len(matches) == 1:
                owners[index] = matches.pop()
        edge.endpoints = tuple(owners)


def audit_outline(scene, parts):
    """Use one contour with an identifiable filled interior or closed painted border."""
    if len(parts) != 1:
        return None
    item, shape = parts[0]
    if not shape or len(shape.contours) != 1 or not shape.sides or item.clips or box_area(shape.box) == 0:
        return None
    if item.tag == "rect" and any(item.local.get(axis) != item.element.get(axis) for axis in ("rx", "ry")):
        try:
            shape = painted_fill(item, scene.work, style=item.local)
        except geo.GeometryError:
            return None
    fill = known_product(paint_alpha(item.paint["fill"]), opacity(item.paint["fill-opacity"]), item.opacity)
    stroke = known_product(paint_alpha(item.paint["stroke"]), opacity(item.paint["stroke-opacity"]), item.opacity)
    contour = shape.contours[0]
    if fill or (stroke and item.paint["stroke-width"] != "0" and
                (item.tag in {"rect", "ellipse", "circle", "polygon"} or contour[0] == contour[-1])):
        shape.approximation = shape_tolerance(item.element, item.local)
        return shape
    return None


def shape_tolerance(element, style):
    tag = local_name(element)
    if tag == "rect":
        rx, ry = rect_radii(element, style=style)
        curved = bool(rx and ry and min(rx, ry) > 0)
    else:
        curved = tag in {"circle", "ellipse"} or bool(re.search(r"[AaCcQqSsTt]", element.get("d", "")))
    return geo.FLATNESS if curved else 0.0


def node_enclosure(scene, parts, outline):
    if outline or len(parts) != 1:
        return outline
    item, shape = parts[0]
    if (not shape or len(shape.contours) < 2 or item.clips
            or not known_product(paint_alpha(item.paint["fill"]), opacity(item.paint["fill-opacity"]), item.opacity)):
        return None
    # A cylinder seam or a second ring can be encoded inside the fill's outer
    # contour. Use that contour only if it contains the other paths and the
    # enclosed rings do not open a hole in the SVG fill.
    outer, *interior = sorted(shape.contours, key=lambda p: box_area(geo.bounds(p)), reverse=True)
    exterior = geo.Fill((outer,))
    if not exterior.sides:
        return None
    tolerance = shape_tolerance(item.element, item.local)
    shape.approximation = tolerance

    def signed_area(contour):
        origin = contour[0]
        return math.fsum(geo.cross(geo.difference(a, origin), geo.difference(b, origin))
                         for a, b in pairwise(contour))

    winding = signed_area(outer)
    for contour in interior:
        for side, run in geo.contour_runs((*contour, contour[0]), exterior, scene.work):
            if side == -1:
                depth, resolved = geo.depth_beyond((run,), exterior, tolerance, scene.work)
                if depth or not resolved:
                    return shape
        if shape.evenodd or signed_area(contour) * winding <= 0:
            return shape
    exterior.approximation = tolerance
    return exterior


def split_container_parts(scene, parts):
    """Pair the two flat Flowchart cluster passes through their shared emission order."""
    if scene.root.get("aria-roledescription") not in {"flowchart-v2", "flowchart", "swimlane", "agentflow"}:
        return

    def groups(nodes):
        layers = defaultdict(lambda: defaultdict(list))
        for node in nodes:
            group = node.item.parent
            if group is not None and "clusters" in group.classes and group.parent and "root" in group.parent.classes:
                layers[(group.parent.parent, group.matrix)][group].append(node)
        return {key: next(iter(layer.values())) for key, layer in layers.items() if len(layer) == 1}

    background, foreground = groups(scene.container_surfaces), groups(scene.containers)
    titles = defaultdict(list)
    for item in scene.titles:
        titles[item.parent].append(item)
    for key, layer in background.items():
        if key not in foreground or len(layer) != len(foreground[key]):
            continue
        for surface, node in zip(layer, foreground[key]):
            if (parts[node] or surface.item.classes != node.item.classes or any(
                    surface.item.element.get(attr) != node.item.element.get(attr) for attr in ("data-look", "data-color-id")
            )):
                continue
            geometry = body_shapes(scene, surface, container_boundary=True)
            shape = audit_outline(scene, geometry)
            label = titles[node.item]
            if shape and len(label) == 1 and shape.contains(label[0].matrix[4:], scene.work):
                parts[node] = geometry


def clip_contains(point, clips, work):
    return all(any(fill.contains(point, work) for fill in region) for region in clips)


def terminal_pose(subpaths, end):
    curves = subpaths[-1] if end else subpaths[0]
    point = curves[-1].points[-1] if end else curves[0].points[0]
    directions = (curve.end_direction for curve in reversed(curves)) if end else (
        curve.start_direction for curve in curves)
    return point, next((d for d in directions if math.hypot(*d) > geo.EPSILON), (0, 0))


def generated_edge_pair(scene, edge, aliases):
    """Recognize renderer-generated names without splitting an arbitrary node ID."""
    diagram = scene.root.get("aria-roledescription")
    identifier = edge.item.element.get("data-id", "")
    if edge.item.element.get("data-edge") != "true" or "flowchart-link" not in edge.item.classes:
        return None
    if diagram in {"flowchart-v2", "flowchart", "swimlane", "agentflow"}:
        match = re.fullmatch(r"L_(.+)_[0-9]+", identifier)
        separator = "_"
    elif diagram == "block":
        match = re.fullmatch(r"[0-9]+-(.+)", identifier)
        separator = "-"
    else:
        return None
    if not match:
        return None
    pair = match[1]
    scene.work.charge(len(pair) * (pair.count(separator) + 1))
    candidates = [(aliases[pair[:i]][0], aliases[pair[i + 1:]][0]) for i, char in enumerate(pair)
                  if char == separator and len(aliases.get(pair[:i], ())) == len(aliases.get(pair[i + 1:], ())) == 1]
    return candidates[0] if len(candidates) == 1 else None


def route_owners(scene, outlines):
    aliases = defaultdict(list)
    for node in outlines:
        for name in {node.item.name, node.item.element.get("id")} - {None}:
            aliases[name].append(node)
    measured = [(node, shape) for node, shape in outlines.items() if shape]
    owners = {}
    for edge in scene.edges:
        declared = tuple(edge.item.element.get(key) for key in ("data-source", "data-target"))
        ordered = len(edge.subpaths) == 1 or edge.recovered is not None
        points = contact_points(edge, scene.work) if ordered and None in declared else (None, None)
        terminals = []
        can_infer = []
        for identifier, point in zip(declared, points):
            if identifier is not None:
                candidates = aliases.get(identifier, ())
            else:
                candidates = []
                if point is not None:
                    for node, shape in measured:
                        scene.work.charge()
                        if geo.boxes_touch((*point, *point), shape.box, 2) and near_outline(point, shape, 2, scene.work):
                            candidates.append(node)
            terminals.append(candidates[0] if len(candidates) == 1 else None)
            can_infer.append(identifier is None and point is not None and not candidates)
        if any(can_infer) and (pair := generated_edge_pair(scene, edge, aliases)):
            # A generated name also needs geometric corroboration. An authored ID
            # can have the same spelling, and a route can meet the wrong node.
            if all(can_try or owner is named for can_try, owner, named in zip(can_infer, terminals, pair)):
                for end, (point, node) in enumerate(zip(points, pair)):
                    shape = outlines[node]
                    if not can_infer[end] or not shape:
                        continue
                    _, tangent = terminal_pose(edge.subpaths, end)
                    span = math.hypot(*tangent)
                    if span > geo.EPSILON:
                        sign = 1 if end else -1
                        ray = tuple(p + sign * t * 32 / span for p, t in zip(point, tangent))
                        if geo.line_in_region(point, ray, (shape,), scene.work, boundary=False):
                            terminals[end] = node
        owners[edge] = tuple(terminals)
    return owners


def route_reversals(path):
    def on_axis(axis):
        runs = [0.0]
        for a, b in pairwise(path):
            delta = b[axis] - a[axis]
            if delta * runs[-1] >= 0:
                runs[-1] += delta
            else:
                runs.append(delta)
        directions = [span for span in runs if abs(span) >= 8]
        return sum(a * b < 0 for a, b in pairwise(directions))

    return max(on_axis(0), on_axis(1))


def clear_rectilinear_shortcut(scene, edge, path, length, obstacles):
    """Try both shortest elbows between two stubs of the original shaft."""
    if edge.width is None:
        return None
    radius = edge.width * max_linear_scale(edge.item.matrix) / 2
    stub = max(4.0, radius + geo.FLATNESS)
    if length <= 2 * stub:
        return False
    interior = geo.path_slice(path, stub, length - stub)
    start, end = interior[0], interior[-1]
    if math.dist(start, end) <= geo.EPSILON:
        return False
    first = geo.path_slice(path, 0, stub)
    last = geo.path_slice(path, length - stub, length)
    if sum(map(abs, geo.difference(end, start))) >= length - 2 * stub - geo.EPSILON:
        return False
    for elbow in ((start[0], end[1]), (end[0], start[1])):
        shortcut = [(a, b) for a, b in pairwise((start, elbow, end)) if math.dist(a, b) > geo.EPSILON]
        directions = [geo.difference(b, a) for a, b in shortcut]
        if (cosine(geo.difference(first[-1], first[-2]), directions[0]) < -0.999 or
                cosine(directions[-1], geo.difference(last[1], last[0])) < -0.999):
            continue
        if not fully_visible((start, elbow, end), edge.item.clips, scene.work):
            continue
        clear = True
        for a, b in shortcut:
            box = geo.bounds((a, b))
            for shape, boundary_only, margin in obstacles:
                scene.work.charge()
                clearance = radius + margin
                if not geo.boxes_touch(box, shape.box, clearance):
                    continue
                scene.work.charge(len(shape.sides))
                if (any(geo.segment_gap(a, b, p, q) <= clearance for p, q, _ in shape.sides)
                        or not boundary_only and shape.contains(a, scene.work)):
                    clear = False
                    break
            if not clear:
                break
            for other in scene.edges:
                scene.work.charge()
                if other is edge:
                    continue
                other_radius = ((other.width or 0) * max_linear_scale(other.item.matrix) / 2)
                if not geo.boxes_touch(box, other.box, radius + other_radius):
                    continue
                for run in other.chains:
                    scene.work.charge(len(run))
                    if any(geo.segment_gap(a, b, p, q) <= radius + other_radius for p, q in pairwise(run)):
                        clear = False
                        break
                if not clear:
                    break
            if not clear:
                break
        if clear:
            return True
    return False


def check_detours(scene, owners, paths, outlines, parts):
    report = scene.report
    footprints = [label.boxes for label in scene.labels if label.text] + list(scene.titles.values())
    unresolved_obstacles = (any(not boxes for boxes in footprints) or bool(scene.missed_edges)
                            or any(edge.width is None for edge in owners))
    obstacles = [(fill, False, 0) for box in chain.from_iterable(footprints)
                 if (fill := geo.Fill((box.polygon(),))).box]
    for node, shape in outlines.items():
        if shape is None:
            unresolved_obstacles |= not has_zero_size_junction_body(node.item, parts[node])
            continue
        item, _ = parts[node][0]
        try:
            radius, _ = outline_stroke(item)
            margin = radius * max_linear_scale(item.matrix) + shape.approximation
        except geo.GeometryError:
            unresolved_obstacles = True
            continue
        obstacles.append((shape, node.container, margin))
    for edge, pair in owners.items():
        route = edge.recovered
        path = route.path if route else paths.get(edge)
        reason = None
        if None in pair:
            reason = "Could not resolve both connection owners"
        elif pair[0] is pair[1]:
            continue
        elif path is None:
            reason = "Compound shaft has no verified ordered route"
        if reason:
            for check in CHECKS["A13"]:
                report.skip(check, reason, 2 if check == "own_node_penetration" else 1)
            continue

        length = math.fsum(math.dist(a, b) for a, b in pairwise(path))
        manhattan = sum(map(abs, geo.difference(path[0], path[-1])))
        ratio = length / manhattan if manhattan > geo.EPSILON else None
        excessive = ratio is not None and ratio > 3 and length - manhattan > 140
        if ratio is None:
            report.skip("detour_ratio", "Shaft terminals have zero Manhattan separation")
        else:
            report.measured("detour_ratio")

        reversals = route_reversals(path)
        shortcut = False
        if reversals >= 2:
            if unresolved_obstacles:
                shortcut = None
            else:
                shortcut = clear_rectilinear_shortcut(scene, edge, path, length, obstacles)
        if shortcut is None:
            report.skip("detour_reversals", "A clear shortcut needs measured obstacles and stroke width")
        else:
            report.measured("detour_reversals")
        if excessive or shortcut:
            message = ("Shaft length exceeds its Manhattan baseline by both detour thresholds" if excessive else
                       "A clear rectilinear shortcut avoids two shaft reversals")
            basis = {"basis": "verified route receipt"} if route else {}
            report.add("A13", "EXCESSIVE_DETOUR", message, edge.item.name, shaft_length=round(length, 3),
                       manhattan_distance=round(manhattan, 3), ratio=round(ratio, 3) if ratio is not None else None,
                       clear_shortcut=bool(shortcut), axis_reversals=reversals, **basis)
        # Receipt corners are useful for describing route shape. Penetration
        # needs the drawn centerline, including its rounded corners.
        ink = route.painted_path if route else path
        ink_length = math.fsum(math.dist(a, b) for a, b in pairwise(ink)) if route and ink else length
        for end, node in enumerate(pair):
            check_own_node(scene, edge, ink, ink_length, end, node, outlines[node])


def check_own_node(scene, edge, path, length, end, node, shape):
    report, work = scene.report, scene.work
    if shape is None or node.container:
        report.skip("own_node_penetration", "Terminal owner has no measured node contour")
        return
    if not geo.boxes_touch(edge.box, shape.box):
        report.measured("own_node_penetration")
        return
    if path is None:
        report.skip("own_node_penetration", "Rough strokes have no continuous drawn pass for terminal penetration")
        return
    terminal = geo.path_slice(path[::-1] if end else path, 0, 4)
    trim = 0.0
    for side, run in geo.contour_runs(terminal, shape, work):
        if side < 0:
            break
        trim += math.fsum(math.dist(a, b) for a, b in pairwise(run))
    start, finish = (0, length - trim) if end else (trim, length)
    interior = geo.path_slice(path, start, finish)

    def penetration(points):
        chains = geo.visible_chains((points,), ((shape,), *edge.item.clips), work, boundary=False)
        return max((math.fsum(math.dist(a, b) for a, b in pairwise(run)) for run in chains), default=0)

    tolerance = shape.approximation + edge.approximation
    limit = 3 + tolerance + geo.EPSILON
    depth = penetration(interior)
    if depth > limit and edge.dash_gap != 0:
        stroke = track_stroke(scene, edge) if edge.width is not None else None
        if stroke:
            depth = penetration(geo.path_slice(path, start, min(finish, stroke.continuous_prefix)))
        if not stroke or depth <= limit:
            report.skip("own_node_penetration", "Dash placement inside the terminal contour is unmeasured")
            return
    if tolerance and 3 - tolerance < depth <= limit:
        report.skip("own_node_penetration", "Node penetration is within SVG curve sampling tolerance")
        return
    report.measured("own_node_penetration")
    if depth > limit:
        report.add("A13", "EDGE_THROUGH_OWN_NODE", "Shaft enters its own node beyond the terminal contact",
                   edge.item.name, node.item.name, terminal="end" if end else "start",
                   exposed_length=round(depth, 3))


def container_membership(owner, container, outlines, work):
    if owner is container:
        return None
    if container.item.element in owner.item.ancestors:
        return True
    shape, boundary = outlines[owner], outlines[container]
    if shape is None:
        return None
    if not geo.boxes_touch(shape.box, boundary.box):
        return False
    sides = {side for points in shape.contours
             for side, _ in geo.contour_runs((*points, points[0]), boundary, work) if side}
    if sides == {1}:
        return True
    if sides == {-1} and not shape.contains(boundary.contours[0][0], work, boundary=False):
        return False
    return None


def check_container_crossings(scene, owners, paths, outlines):
    report, work = scene.report, scene.work

    def boundary_path(edge):
        if not (route := edge.recovered):
            return paths.get(edge)
        first, last = route.junction_wires
        # A18 verifies the exterior shaft on its own. A14 needs the drawn
        # continuation from the junction to the wall as well.
        path = route.path
        if first and math.dist(first[-1], path[0]) <= geo.FLATNESS:
            path = (*first, *path)
        if last and math.dist(last[-1], path[-1]) <= geo.FLATNESS:
            path = (*path, *reversed(last))
        return path

    def changes_of_side(runs):
        return [(first[-1], second[0]) for (before, first), (after, second) in pairwise(runs) if before != after]

    if not any(node.container for node in outlines):
        return
    boundary_paths = {edge: boundary_path(edge) for edge in owners}
    for container, shape in outlines.items():
        if not container.container:
            continue
        memberships = {}
        for edge, pair in owners.items():
            work.charge()
            path = boundary_paths[edge]
            reason = None
            if shape is None:
                reason = "Container has no measured boundary contour"
            elif None in pair:
                reason = "Could not resolve both connection owners"
            elif container in pair:
                reason = "Route terminates on this container boundary"
            elif path is None:
                reason = "Compound shaft has no single ordered route"
            if reason:
                report.skip("container_crossings", reason)
                continue
            for owner in pair:
                if owner not in memberships:
                    memberships[owner] = container_membership(owner, container, outlines, work)
            if any(memberships[owner] is None for owner in pair):
                report.skip("container_crossings", "Terminal membership is ambiguous at the container boundary")
                continue

            inside = sum(memberships[owner] for owner in pair)
            runs = [(side, points) for side, points in geo.contour_runs(path, shape, work) if side]
            events = changes_of_side(runs)
            tolerance = shape.approximation + edge.approximation
            if inside == 1 and len(events) != 1 and tolerance:
                deep_runs = [(side, points) for side, points in runs
                             if geo.depth_beyond((points,), shape, tolerance, work)[0] is not None]
                if len(deep_runs) < len(runs):
                    runs = deep_runs
                    events = changes_of_side(runs)
                    if not events:
                        report.skip("container_crossings", "Side changes are within SVG curve sampling tolerance")
                        continue
            if any(not fully_visible(event, edge.item.clips, work) or
                   not all(clip_contains(p, edge.item.clips, work) for p in event) for event in events):
                report.skip("container_crossings", "Shaft clip obscures a container crossing")
                continue
            crossings = len(events)
            names = edge.item.name, container.item.name
            if inside == 1 and crossings != 1:
                report.add("A14", "CLUSTER_REENTRY", "A route with one member endpoint must cross the frame once",
                           *names, crossings=crossings)
            elif inside == 0 or inside == 2 and crossings:
                region, limit = (1, 6) if inside == 0 else (-1, 4)
                excursions = [points for side, points in runs if side == region]
                visible = geo.visible_chains(excursions, edge.item.clips, work)
                depth, resolved = geo.depth_beyond(visible, shape, limit, work, tolerance=tolerance)
                if not resolved:
                    report.skip("container_crossings", "Container excursion is within contour sampling tolerance")
                    continue
                if depth is not None:
                    if inside == 0:
                        report.add("A14", "FOREIGN_CLUSTER_CROSSING", "Shaft enters a container with neither endpoint inside",
                                   *names, crossings=crossings, depth=round(depth, 3))
                    else:
                        report.add("A14", "CLUSTER_ESCAPE", "Shaft leaves the container that owns both endpoints",
                                   *names, crossings=crossings, depth=round(depth, 3))
            report.measured("container_crossings")


def marker_leaves(scene, marker, carrier):
    """Read the supported marker definition paint and child transforms."""
    ancestors = scene.marker_ancestors[marker]
    inherited, variables = scene.definition_context(ancestors)
    stack = [(marker, ancestors, inherited, variables, 1, geo.IDENTITY)]
    while stack:
        element, lineage, inherited, variables, opacity_factor, matrix = stack.pop()
        scene.work.charge()
        tag = local_name(element)
        local, variables = scene.computed_style(element, lineage, variables)
        alpha = known_product(opacity_factor, opacity(local.get("opacity", "1")))
        if tag in {"title", "desc"} or local.get("display") == "none" or alpha == 0:
            continue
        paint = {name: local.get(name, value) for name, value in inherited.items()}
        if (local.get("transform") != element.get("transform") or "transform" in scene.inline.get(element, {})
                or any(local.get(prop, "none") != "none" for prop in ("clip-path", "mask", "filter", "vector-effect"))):
            raise geo.GeometryError("Marker content has unresolved transforms or effects")
        matrix = geo.compose(matrix, geo.parse_transform(element.get("transform", "")))
        if tag in {"marker", "g"} and is_svg(element):
            stack.extend((child, (*lineage, element), paint, variables, alpha, matrix) for child in reversed(element))
            continue
        if paint["visibility"] in {"hidden", "collapse"}:
            continue
        visible = []
        for prop in ("fill", "stroke"):
            ink = paint[prop].strip().lower()
            if ink in {"context-stroke", "context-fill"}:
                ink = carrier.paint[ink.removeprefix("context-")]
            if ink.lower() == "currentcolor":
                ink = paint["color"]
            visible.append(known_product(alpha, paint_alpha(ink), opacity(paint[prop + "-opacity"])))
        fill, stroke = visible
        if None in visible:
            raise geo.GeometryError("Marker content has unresolved paint")
        if fill or stroke:
            yield element, matrix, paint, bool(fill), bool(stroke)


def marker_angle(marker, local_tangent, end):
    orient = marker.get("orient", "0").strip()
    if orient in {"auto", "auto-start-reverse"}:
        reversed_start = orient == "auto-start-reverse" and not end
        angle = math.atan2(local_tangent[1], local_tangent[0]) + (math.pi if reversed_start else 0)
        return angle, 1 if end or reversed_start else -1
    match = re.fullmatch(f"({geo.NUMBER.pattern})(deg|rad|grad|turn)?", orient)
    if not match:
        raise geo.GeometryError("Marker orientation is unresolved")
    scale = {None: math.pi / 180, "deg": math.pi / 180, "rad": 1, "grad": math.pi / 200, "turn": math.tau}
    return geo.finite(float(match[1])) * scale[match[2]], 1


def marker_viewport(scene, marker):
    width, height, ref_x, ref_y = (length(marker.get(key, default)) for key, default in (
        ("markerWidth", "3"), ("markerHeight", "3"), ("refX", "0"), ("refY", "0")))
    if None in (width, height, ref_x, ref_y) or min(width, height) <= 0:
        raise geo.GeometryError("Marker uses an unresolved or empty viewport")
    view = geo.IDENTITY
    if box := marker.get("viewBox"):
        values = geo.numbers(box)
        if len(values) != 4 or min(values[2:]) <= 0:
            raise geo.GeometryError("Marker uses an invalid viewBox")
        view = geo.view_box_transform(values, width, height, marker.get("preserveAspectRatio", "xMidYMid meet"))
    ancestors = scene.marker_ancestors[marker]
    _, variables = scene.definition_context(ancestors)
    local, _ = scene.computed_style(marker, ancestors, variables)
    box = None if local.get("overflow") == "visible" else (0, 0, width, height)
    return view, geo.transform_point(view, (ref_x, ref_y)), box


def marker_placement(scene, carrier, subpaths, marker, end):
    if carrier.geometry_gap or len(subpaths) != 1 or carrier.local.get("vector-effect", "none") != "none":
        raise geo.GeometryError(carrier.geometry_gap or "Marker path has no single supported terminal tangent")
    point, tangent = terminal_pose(subpaths, end)
    if math.hypot(*tangent) <= geo.EPSILON:
        raise geo.GeometryError("Marker path has no single supported terminal tangent")
    width = length(carrier.paint["stroke-width"])
    units = marker.get("markerUnits", "strokeWidth")
    if width is None or width < 0 or units not in {"strokeWidth", "userSpaceOnUse"}:
        raise geo.GeometryError("Marker units or shaft stroke width are unresolved")
    scale = width if units == "strokeWidth" else 1
    if not scale:
        raise geo.GeometryError("Marker has no visible stroke-scaled viewport")
    local_tangent = geo.inverse_vector(carrier.matrix, tangent)
    angle, sign = marker_angle(marker, local_tangent, end)
    c, s = math.cos(angle) * scale, math.sin(angle) * scale
    view, reference, box = marker_viewport(scene, marker)
    placement = geo.compose((*carrier.matrix[:4], *point), (c, s, -s, c, 0, 0))
    placement = geo.compose(placement, (1, 0, 0, 1, -reference[0], -reference[1]))
    width *= abs(geo.cross(carrier.matrix[:2], carrier.matrix[2:4])) * math.hypot(*local_tangent) / math.hypot(*tangent)
    return placement, view, box, sign, width


def marker_tip(scene, carrier, subpaths, marker, end):
    """Project an identifiable marker apex through the same viewport, units and orient as SVG."""
    work = scene.work
    placement, view, box, sign, width = marker_placement(scene, carrier, subpaths, marker, end)
    leaves = list(marker_leaves(scene, marker, carrier))
    if len(leaves) != 1 or local_name(leaves[0][0]) not in {"path", "polygon", "polyline"}:
        raise geo.GeometryError("Marker has no unique directional tip")
    leaf, transform, paint, filled, stroked = leaves[0]
    stroke = length(paint["stroke-width"]) if stroked else 0
    if stroke is None or stroke < 0:
        raise geo.GeometryError("Marker tip stroke is unresolved")
    if not filled and not stroke:
        raise geo.GeometryError("Marker has no unique directional tip")
    paths = [path for path in shape_paths(leaf, geo.IDENTITY, work) if len(path) >= 2]
    if local_name(leaf) == "polygon":
        paths = [(*path, path[0]) for path in paths]
    if filled and not stroke:
        paths = [(*path, path[0]) if path[0] != path[-1] else path for path in paths]
    apex = geo.pointed_apex(paths, sign, work)
    if apex is None and (reverse := geo.pointed_apex(paths, -sign, work)):
        apex, sign = reverse, -sign
    if apex is None:
        raise geo.GeometryError("Marker has no unique directional tip")
    tip, flanks, joined, marker_length = apex
    to_view = geo.compose(view, transform)
    viewport_tip = geo.transform_point(to_view, tip)
    world = geo.compose(placement, to_view)
    axis = geo.vector(world, (sign, 0))
    if geo.cross(world[:2], world[2:4]) == 0 or math.hypot(*axis) <= geo.EPSILON:
        raise geo.GeometryError("Marker transform collapses the arrow axis")
    viewport_clip = ()
    if box:
        if not geo.boxes_touch((*viewport_tip, *viewport_tip), box, geo.EPSILON):
            raise geo.GeometryError("Marker viewport clips the geometric tip")
        viewport_clip = (geo.Fill((geo.rectangle(box),)),)
        view_paths = [tuple(geo.transform_point(to_view, p) for p in path) for path in paths]
        if any(not geo.boxes_touch((*p, *p), box, geo.EPSILON) for path in view_paths for p in path):
            visible = geo.visible_chains(view_paths, (viewport_clip,), work)
            marker_length = max((sign * geo.inverse_vector(to_view, geo.difference(viewport_tip, p))[0]
                                 for path in visible for p in path), default=0)
            if marker_length <= geo.EPSILON:
                raise geo.GeometryError("Marker viewport clips the directional outline")
    uncertainty = (geo.FLATNESS * max_linear_scale(world)
                   if re.search(r"[AaCcQqSsTt]", leaf.get("d", "")) else 0.0)
    if stroke:
        join = paint["stroke-linejoin"]
        miter = length(paint["stroke-miterlimit"])
        if miter is None or miter < 1 or join not in {"miter", "bevel", "round"}:
            raise geo.GeometryError("Marker tip stroke is unresolved")
        solid = dash_gap(paint["stroke-dasharray"], 1) == 0
        if not solid and not filled:
            raise geo.GeometryError("Marker tip uses a non-continuous outline stroke")
        if joined and solid:
            ink = geo.transform_point(to_view, geo.stroke_apex(tip, flanks, stroke / 2, join, miter))
            if box and not geo.boxes_touch((*ink, *ink), box):
                pieces = geo.line_in_region(viewport_tip, ink, viewport_clip, work)
                ink = pieces[-1][1] if pieces else viewport_tip
            marker_length += max(0, sign * geo.inverse_vector(to_view, geo.difference(ink, viewport_tip))[0])
            viewport_tip = ink
        else:
            uncertainty += stroke / 2 * max_linear_scale(world)
    world_tip = geo.transform_point(placement, viewport_tip)
    return world_tip, axis, marker_length * math.hypot(*axis), width, uncertainty


def outline_stroke(item):
    alpha = known_product(paint_alpha(item.paint["stroke"]), opacity(item.paint["stroke-opacity"]), item.opacity)
    if alpha == 0:
        return 0.0, True
    width = length(item.paint["stroke-width"])
    if (alpha is None or width is None or width < 0 or
            item.local.get("vector-effect", "none") != "none"):
        raise geo.GeometryError("Terminal outline stroke width is unresolved")
    return width / 2, dash_gap(item.paint["stroke-dasharray"], 1) == 0 and not item.element.get("pathLength")


def painted_terminal_distance(scene, node, body, shape, point, from_inside, stroke_paths):
    work = scene.work
    distance, normal, foot = geo.signed_outline_distance(point, shape, work)
    if from_inside:
        distance = -distance
        if normal:
            normal = -normal[0], -normal[1]
    radius, solid = outline_stroke(body)
    uncertainty = 0.0
    if radius:
        if normal and solid:
            support = math.hypot(geo.dot(normal, body.matrix[:2]), geo.dot(normal, body.matrix[2:4]))
            distance -= radius * support / math.hypot(*normal)
        else:
            miter = length(body.paint["stroke-miterlimit"]) if body.paint["stroke-linejoin"] == "miter" else 1
            uncertainty = radius * max_linear_scale(body.matrix) * max(1, miter or 1)

    # Some bodies emit the fill and stroke as sibling paths. Use actual painted
    # stroke strips that meet the principal contour at the nearest point.
    if distance > 0 and body.tag == "path":
        for item in node.bodies:
            if (item is body or item.parent is not body.parent or item.tag != "path" or item.clips or
                    item.geometry_gap or paint_alpha(item.paint["fill"]) != 0):
                continue
            radius, solid = outline_stroke(item)
            if not radius or not solid:
                continue
            if item not in stroke_paths:
                stroke_paths[item] = shape_paths(item.element, item.matrix, work)
            reach = radius * max_linear_scale(item.matrix) + geo.FLATNESS
            for path in stroke_paths[item]:
                work.charge(len(path))
                for a, b in pairwise(path):
                    if (geo.distance_to_segment(foot, a, b) <= reach and
                            geo.stroke_strip_distance(foot, a, b, item.matrix, radius) <= geo.FLATNESS):
                        distance = min(distance, geo.stroke_strip_distance(point, a, b, item.matrix, radius))
    return distance, normal, uncertainty


def check_marker_tips(scene, owners, outlines, parts):
    report, work = scene.report, scene.work
    edges = {edge.item.element: edge for edge in owners}
    stroke_paths = {}
    c4_owners = defaultdict(list)
    if any("c4-relation-markers" in item.classes for item in scene.terminal_markers):
        for edge in owners:
            item = edge.item
            c4_owners[(item.parent, item.matrix, item.element.get("d"))].append(edge)
    for item in scene.terminal_markers:
        owner = edges.get(item.element)
        if owner is None and (owner_id := item.element.get(MARKER_OWNER)):
            targets = scene.ids.get(owner_id, ())
            owner = edges.get(targets[0]) if len(targets) == 1 else None
        elif owner is None and "c4-relation-markers" in item.classes:
            targets = c4_owners.get((item.parent, item.matrix, item.element.get("d")), ())
            owner = targets[0] if len(targets) == 1 else None
        for end, attribute in enumerate(("marker-start", "marker-end")):
            reference = item.paint[attribute]
            if reference == "none":
                continue
            try:
                if item.geometry_gap:
                    raise geo.GeometryError(item.geometry_gap)
                if owner is None:
                    raise geo.GeometryError("Marker carrier has no unique connection shaft")
                node = owners[owner][end]
                if node is None:
                    raise geo.GeometryError("Terminal owner is missing or ambiguous")
                if (shape := outlines[node]) is None:
                    raise geo.GeometryError("Terminal owner has no measured outline")
                from_inside = False
                if node.container:
                    other = owners[owner][1 - end]
                    if other is None or (from_inside := container_membership(other, node, outlines, work)) is None:
                        raise geo.GeometryError("Arrival side at the container boundary is unmeasured")
                targets = scene.ids.get(url_id(reference), ())
                if len(targets) != 1 or targets[0] not in scene.marker_ancestors:
                    raise geo.GeometryError("Marker does not resolve to a unique local definition")
                marker = targets[0]
                subpaths = owner.subpaths if item is owner.item else [path for path in geo.parse_path(
                    item.element.get("d", ""), item.matrix, work) if path]
                tip, axis, length, width, uncertainty = marker_tip(scene, item, subpaths, marker, end)
                if not clip_contains(tip, item.clips, work):
                    raise geo.GeometryError("Shaft clip obscures the marker tip")
                body, _ = parts[node][0]
                distance, normal, outline_uncertainty = painted_terminal_distance(
                    scene, node, body, shape, tip, from_inside, stroke_paths)
                uncertainty += outline_uncertainty
            except geo.GeometryError as error:
                for check in CHECKS["A15"]:
                    report.skip(check, str(error))
                continue

            floating, buried = max(3.5, 1.5 * width), max(4, .45 * length)
            names = owner.item.name, node.item.name, marker.get("id")
            measurements = {"signed_distance": round(distance, 3), "terminal": "end" if end else "start"}
            far, deep = floating + geo.EPSILON, -buried - geo.EPSILON
            uncertainty += shape.approximation
            if distance - uncertainty > far:
                report.measured("marker_tip_clearance")
                report.add("A15", "ARROW_FLOATING", "Arrow tip falls short of its terminal outline", *names,
                           **measurements, limit=round(floating, 3))
            elif distance + uncertainty < deep:
                report.measured("marker_tip_clearance")
                report.add("A15", "ARROW_BURIED", "Arrow tip lies too far inside its terminal outline", *names,
                           **measurements, limit=round(buried, 3))
            elif distance + uncertainty > far or distance - uncertainty < deep:
                report.skip("marker_tip_clearance", "Stroke or curve sampling leaves the marker clearance threshold uncertain")
            else:
                report.measured("marker_tip_clearance")

            if not -buried <= distance <= floating:
                report.skip("marker_normal_alignment", "Marker tip is outside the terminal contact range")
            elif uncertainty and (distance - uncertainty < -buried or distance + uncertainty > floating):
                report.skip("marker_normal_alignment", "Stroke or curve sampling leaves terminal contact uncertain")
            elif normal is None:
                report.skip("marker_normal_alignment", "Terminal tip has no unique outline normal")
            else:
                report.measured("marker_normal_alignment")
                angle = math.degrees(math.acos(max(-1, min(1, cosine(axis, normal)))))
                if angle > 65:
                    report.add("A15", "ARROW_MISALIGNED", "Arrow axis is over 65 degrees from the inward normal",
                               *names, severity="warning", **measurements, angle_degrees=round(angle, 3))


def text_length(value, font_size, *, percent=False):
    match = TEXT_LENGTH.fullmatch(value.strip())
    if not match or (match[2] == "%" and not percent):
        raise geo.GeometryError("SVG text uses an unresolved length or a list of glyph positions")
    scale = {None: 1, "px": 1, "em": font_size, "%": font_size / 100}[match[2].lower() if match[2] else None]
    return geo.finite(float(match[1]) * scale)


def update_text_style(style, font_size, declarations):
    if size := declarations.get("font-size"):
        font_size = text_length(size, font_size, percent=True)
    return style | {key: value for key, value in declarations.items() if key in TEXT_STYLE_DEFAULTS}, font_size


def estimate_text_advance(char):
    # Approximate the advances of ordinary sans-serif text in em. The box
    # carries a separate uncertainty for variation in fonts and glyph bearings.
    if unicodedata.bidirectional(char) in {"R", "AL", "AN", "RLE", "RLO", "RLI", "LRE", "LRO", "LRI", "FSI", "PDI"}:
        raise geo.GeometryError("Bidirectional SVG text needs font shaping")
    if char in "ilI.,:;!|'`":
        return .28
    if char in " ()[]{}-/\u00a0":
        return .34
    if char in "MWmw@%":
        return .85
    if char.isascii():
        return .64 if char.isupper() else .53
    if unicodedata.category(char).startswith("M"):
        return 0
    if unicodedata.east_asian_width(char) in {"W", "F"}:
        return 1
    if unicodedata.category(char) == "Cf":
        raise geo.GeometryError("SVG text shaping controls need browser layout")
    return .62


TEXT_POSITION = {"x", "y", "dx", "dy", "rotate", "textLength", "lengthAdjust"}
XML_SPACE = "{http://www.w3.org/XML/1998/namespace}space"


def native_text_rows(scene, item):
    element = item.element
    lineage = []
    ancestor = item
    while ancestor:
        lineage.append(ancestor)
        ancestor = ancestor.parent
    style, font_size = TEXT_STYLE_DEFAULTS, 16.0
    for ancestor in reversed(lineage):
        if ancestor.element.get(XML_SPACE, "default") != "default":
            raise geo.GeometryError("Preserved SVG text whitespace needs browser layout")
        style, font_size = update_text_style(style, font_size, ancestor.local)

    def declarations(span, parents, variables):
        scene.work.charge()
        if (not is_svg(span) or local_name(span) != "tspan" or span.get(XML_SPACE, "default") != "default"
                or "transform" in span.attrib):
            raise geo.GeometryError("SVG text uses unsupported span layout or transforms")
        values = scene.styles.values(span, parents, scene.inline.get(span, {}))
        values, variables = scene.styles.compute(values, variables)
        if {"transform", "clip-path", "mask", "filter"} & values.keys():
            raise geo.GeometryError("A styled SVG text span needs computed paint geometry")
        return values, variables

    def row_content(row, parents, variables):
        fragments = [row.text or ""]
        for span in row:
            values, child_variables = declarations(span, (*parents, row), variables)
            if TEXT_POSITION & span.attrib.keys() or TEXT_STYLE_DEFAULTS.keys() & values.keys():
                raise geo.GeometryError("Positioned or resized inline SVG spans need glyph layout")
            if values.get("display") != "none" and values.get("visibility") not in {"hidden", "collapse"}:
                fragments.extend(row_content(span, (*parents, row), child_variables))
            fragments.append(span.tail or "")
        return fragments

    pos = {key: value for key, value in element.attrib.items() if key in TEXT_POSITION}
    parents = item.ancestors
    if any(TEXT_POSITION & child.attrib.keys() for child in element):
        if ((element.text or "").strip() or any((child.tail or "").strip() for child in element)
                or len(element) > 1 and ({"dx", "dy", "textLength"} & pos.keys()
                                        or any(not {"x", "y"} <= child.attrib.keys() for child in element))):
            raise geo.GeometryError("SVG text mixes independently positioned runs")
        for span in element:
            values, variables = declarations(span, (*parents, element), item.variables)
            if values.get("display") == "none" or values.get("visibility") in {"hidden", "collapse"}:
                continue
            child_style, child_size = update_text_style(style, font_size, values)
            yield "".join(row_content(span, (*parents, element), variables)), pos | span.attrib, child_style, child_size
    else:
        yield "".join(row_content(element, parents, item.variables)), pos, style, font_size


def native_text_footprints(scene, item):
    for text, pos, style, size in native_text_rows(scene, item):
        scene.work.charge(len(text))
        text = re.sub(r"[ \t\r\n]+", " ", text).strip(" ")
        if not text or size == 0:
            continue
        ordinary = TEXT_STYLE_DEFAULTS.keys() - {"font-size", "text-anchor", "dominant-baseline"}
        if size < 0 or "rotate" in pos or any(style[key] != TEXT_STYLE_DEFAULTS[key] for key in ordinary):
            raise geo.GeometryError("SVG text style needs browser layout")
        anchor = {"start": 0, "middle": .5, "end": 1}.get(style["text-anchor"])
        baseline = {"auto": .75, "alphabetic": .75, "central": .45, "middle": .55}.get(style["dominant-baseline"])
        if anchor is None or baseline is None:
            raise geo.GeometryError("SVG text has an unresolved baseline or anchor")
        x, y = (sum(text_length(pos.get(key, "0"), size) for key in (axis, "d" + axis)) for axis in ("x", "y"))
        if "textLength" in pos and (len(text) > 1 or pos.get("lengthAdjust") == "spacingAndGlyphs"):
            width = text_length(pos["textLength"], size)
            if width <= 0:
                raise geo.GeometryError("SVG textLength does not provide a positive advance")
            side = .2 * size
        else:
            width = math.fsum(map(estimate_text_advance, text)) * size
            side = .15 * size + .13 * width * max(anchor, 1 - anchor)
        left = x - anchor * width
        top = y - baseline * size
        yield Footprint((left, top, left + width, top + .9 * size), item.matrix, (side, .16 * size))


def text_footprints(scene, item):
    if item.geometry_gap:
        raise geo.GeometryError(item.geometry_gap)
    if item.tag == "text":
        if not len(item.element) and all(known_product(paint_alpha(item.paint[prop]),
                                                        opacity(item.paint[prop + "-opacity"]), item.opacity) == 0
                                         for prop in ("fill", "stroke")):
            return
        yield from native_text_footprints(scene, item)
    elif box := rect_box(item.element):
        yield Footprint(box, item.matrix)
    else:
        raise geo.GeometryError("HTML text has no positive SVG foreignObject footprint")


def viewport_overflow(box, view_box):
    left, top, right, bottom = view_box
    return max(left - box[0], top - box[1], box[2] - right, box[3] - bottom)


def record_overflow(report, check, name, extent, threshold, basis, *, estimated=False):
    overflow, lower, upper = extent
    if lower > threshold + geo.EPSILON:
        code, message = ("TEXT_OVERFLOWS_NODE", "Text box extends outside its node contour") if check == "text_overflow" else (
            "VIEWBOX_CLIP", "Emitted extent exceeds the root viewBox")
        if estimated:
            message = "Estimated SVG text box extends beyond the tolerance"
        report.add("A16", code, message, name, severity="warning" if estimated else "error",
                   overflow=round(overflow, 3), threshold=threshold, basis=basis,
                   **{"estimated_minimum" if estimated else "minimum_overflow": round(lower, 3)})
    elif upper > threshold + geo.EPSILON:
        report.skip(check, f"{basis} straddles the {threshold:g}-unit threshold")
        return
    report.measured(check)


def footprint_overflow(box, clips, measure, work, tolerance=0.0):
    def extent(estimate):
        points = box.polygon(estimate=estimate)
        if not points:
            return -math.inf
        paths = (tuple(geo.clipped_fill_paths(geo.Fill((points,)), clips, work)) if clips
                 else ((*points, points[0]),))
        return measure(paths) if paths else -math.inf

    nominal = extent(0)
    if not any(box.uncertainty):
        if nominal == -math.inf and tolerance:
            raise geo.GeometryError("Curved clip leaves the text extent unresolved")
        return nominal, nominal - tolerance, nominal + tolerance
    return nominal, extent(-1) - tolerance, extent(1) + tolerance


def outline_overflow(points, shape, work):
    return max(geo.outline_distance(p, shape, work) * (-1 if shape.contains(p, work) else 1) for p in points)


def footprint_outline_overflow(paths, shape, work):
    points = set(chain.from_iterable(paths))
    if shape.covers_box(geo.bounds(points)):
        return 0.0
    overflow = outline_overflow(points, shape, work)
    # A footprint can bridge a concave notch even when every corner is inside.
    for path in paths:
        for side, run in geo.contour_runs(path, shape, work):
            if side < 0:
                for a, b in pairwise(run):
                    overflow = max(overflow, geo.outline_distance(geo.lerp(a, b, .5), shape, work))
    return overflow


def clip_tolerance(clips):
    return max((fill.approximation for region in clips for fill in region), default=0)


def node_part_extent(scene, item, viewport, to_view):
    if item.geometry_gap:
        raise geo.GeometryError(item.geometry_gap)
    fill = known_product(paint_alpha(item.paint["fill"]), opacity(item.paint["fill-opacity"]), item.opacity)
    radius, solid = outline_stroke(item)
    if fill is None:
        raise geo.GeometryError("Node body fill is unresolved")
    if not fill and not radius:
        return None
    work = scene.work
    paths = [path for path in shape_paths(item.element, item.matrix, work, style=item.local) if len(path) > 1]
    if not paths:
        return None
    if item.tag in {"rect", "circle", "ellipse", "polygon"}:
        paths = [(*path, path[0]) if path[-1] != path[0] else path for path in paths]
    flattening = shape_tolerance(item.element, item.local)
    clip_slack = clip_tolerance(item.clips) * max_linear_scale(to_view)
    tolerance = flattening * max_linear_scale(to_view)

    def extent(points):
        return viewport_overflow(geo.bounds(geo.transform_point(to_view, point) for point in points), viewport)

    contour = extent(chain.from_iterable(paths))
    upper = contour + tolerance
    if radius:
        paint = item.paint
        join = paint["stroke-linejoin"]
        miter = length(paint["stroke-miterlimit"]) if join in {"miter", "miter-clip"} else 1
        pad = max(miter or 4, math.sqrt(2) if paint["stroke-linecap"] == "square" else 1)
        if item.tag in {"circle", "ellipse"} and not item.clips and solid:
            # The support of a stroked ellipse is the transformed ellipse plus
            # a disk of stroke radius in local coordinates.
            box = geo.bounds(geo.transform_point(to_view, p) for p in chain.from_iterable(paths))
            a, b, c, d, _, _ = geo.compose(to_view, item.matrix)
            x, y = radius * math.hypot(a, c), radius * math.hypot(b, d)
            projected = viewport_overflow((box[0] - x, box[1] - y, box[2] + x, box[3] + y), viewport)
            return projected, projected - tolerance, projected + tolerance
        upper += radius * pad * max_linear_scale(geo.compose(to_view, item.matrix))
    if upper <= 1.5:
        return contour, -math.inf, upper

    lower, nominal = -math.inf, contour
    if fill:
        points = tuple(geo.clipped_fill_points(geo.Fill(paths, item.paint["fill-rule"]), item.clips, work))
        if points:
            nominal = extent(points)
            lower = nominal - tolerance - clip_slack
    if radius and solid:
        if flattening:
            points = tuple(chain.from_iterable(geo.visible_chains(paths, item.clips, work)))
            if points:
                lower = max(lower, extent(points) - tolerance - clip_slack)
        else:
            for a, b, _ in geo.path_segments(paths):
                work.charge()
                strip = geo.Fill((geo.stroke_strip(a, b, item.matrix, radius),))
                points = tuple(geo.clipped_fill_points(strip, item.clips, work))
                if points:
                    lower = max(lower, extent(points) - clip_slack)
        nominal = max(nominal, lower)
    if item.clips:
        # The clips can exclude every point outside the viewport. A bounding
        # box for each clip gives an upper bound even when its fill has holes.
        for region in item.clips:
            bound = max((extent(chain.from_iterable(mask.contours)) for mask in region if mask.box), default=-math.inf)
            upper = min(upper, bound + max((fill.approximation for fill in region), default=0) * max_linear_scale(to_view))
        if not radius and not (tolerance or clip_slack):
            upper = min(upper, lower)
    return nominal, lower, upper


def node_viewbox_extent(scene, node, parts, viewport, to_view):
    best = None
    reason = None
    upper = -math.inf
    for item in dict.fromkeys((*node.bodies, *(item for item, _ in parts))):
        if is_edge(item.element) or item.element.get(MARKER_OWNER):
            continue
        try:
            extent = node_part_extent(scene, item, viewport, to_view)
        except geo.GeometryError as error:
            reason = str(error)
            continue
        if extent is not None:
            if best is None or extent[1] > best[1]:
                best = extent
            upper = max(upper, extent[2])
    if best is None or (reason and best[1] <= 1.5):
        raise geo.GeometryError(reason or "Node has no measurable painted SVG contour")
    return best[0], best[1], upper


def external_node_label(item):
    return bool((item.node.item.classes | item.classes) & EXTERNAL_LABEL_CLASSES or any(
        EXTERNAL_LABEL_CLASSES & set(parent.get("class", "").split()) for parent in item.ancestors
        if parent is not item.node.item.element
    ))


def check_text_geometry(scene, parts, outlines, view_box):
    report, work = scene.report, scene.work
    viewport = None
    to_view = geo.IDENTITY
    view_gap = "SVG does not declare a root viewBox"
    try:
        if view_box is not None or "viewBox" in scene.root.attrib:
            x, y, w, h = view_box if view_box is not None else geo.numbers(scene.root.get("viewBox"))
            if not all(map(math.isfinite, (x, y, w, h))) or min(w, h) <= 0:
                raise ValueError
            to_view = geo.inverse_transform(geo.parse_transform(scene.root.get("transform", "")))
            viewport = x, y, geo.finite(x + w), geo.finite(y + h)
    except ValueError:
        view_gap = "SVG has an invalid root viewBox"

    def outside_viewbox(paths):
        bounds = geo.bounds(geo.transform_point(to_view, p) for p in chain.from_iterable(paths))
        return viewport_overflow(bounds, viewport)

    for item in scene.text_items:
        owner = item.node
        internal = owner is not None and not item.label and not item.title and not external_node_label(item)
        shape = outlines.get(owner) if internal else None
        name = item.name if item.element.get("id") else (item.label.item.name if item.label else
                                                        owner.item.name if owner else item.name)
        try:
            for box in text_footprints(scene, item):
                estimated = item.tag == "text"
                basis = "estimated SVG text box" if estimated else "foreignObject box"
                tolerance = clip_tolerance(item.clips)
                if viewport is not None:
                    extent = footprint_overflow(box, item.clips, outside_viewbox, work, tolerance * max_linear_scale(to_view))
                    record_overflow(report, "viewbox_clip", name, extent, 1.5, basis, estimated=estimated)
                else:
                    report.skip("viewbox_clip", view_gap)
                if shape is not None:
                    extent = footprint_overflow(box, item.clips,
                                                lambda paths: footprint_outline_overflow(paths, shape, work),
                                                work, tolerance + shape.approximation)
                    record_overflow(report, "text_overflow", owner.item.name, extent, 2.5, basis, estimated=estimated)
                elif internal:
                    report.skip("text_overflow", "Text owner has no measurable closed node outline")
        except geo.GeometryError as error:
            report.skip("viewbox_clip", str(error) if viewport is not None else view_gap)
            if internal:
                report.skip("text_overflow", str(error))

    subjects = chain(parts.items(), ((Node(item), ((item, None),)) for item in scene.compact_node_rects))
    for node, body in subjects:
        if has_zero_size_junction_body(node.item, body):
            continue
        if viewport is None:
            report.skip("viewbox_clip", view_gap)
            continue
        try:
            extent = node_viewbox_extent(scene, node, body, viewport, to_view)
        except geo.GeometryError as error:
            report.skip("viewbox_clip", str(error))
            continue
        record_overflow(report, "viewbox_clip", node.item.name, extent, 1.5, "node contour")


def painted_chains(scene, edge):
    """Resolve empty dash ink and dash placement on linear shafts."""
    if edge.dash_gap == 0:
        return edge.chains
    item = edge.item
    pattern = dash_pattern(item.paint["stroke-dasharray"])
    if pattern and any(pattern[1::2]) and not any(pattern[::2]):
        # Length scaling and offset leave zero-length dashes empty with butt caps.
        return [] if item.paint["stroke-linecap"] == "butt" else None
    offset = length(item.paint["stroke-dashoffset"])
    if (edge.dash_gap is None or not pattern or offset is None or max(pattern) <= geo.EPSILON
            or item.local.get("vector-effect", "none") != "none" or edge.approximation):
        return None
    period = tuple(accumulate(pattern))
    phase = offset % period[-1]
    if phase >= period[-1]:
        phase = 0.0
    ink = []
    for path in geo.polylines(edge.subpaths):
        index = bisect_right(period, phase)
        remaining = period[index] - phase
        current = None
        for a, b in pairwise(path):
            span = math.hypot(*geo.inverse_vector(item.matrix, geo.difference(b, a)))
            start = 0.0
            while start < span - geo.EPSILON:
                scene.work.charge()
                if remaining <= geo.EPSILON:
                    index = (index + 1) % len(pattern)
                    remaining = pattern[index]
                    continue
                stop = min(span, start + remaining)
                if stop <= start:
                    return None
                if index % 2:
                    current = None
                else:
                    if current is None:
                        current = [geo.lerp(a, b, start / span)]
                        ink.append(current)
                    current.append(geo.lerp(a, b, stop / span))
                remaining -= stop - start
                start = stop
    return geo.visible_chains(ink, item.clips, scene.work)


def check_sibling_crossings(scene, owners, painted):
    report, work = scene.report, scene.work
    families = defaultdict(list)
    for edge, pair in owners.items():
        if None in pair:
            report.skip("sibling_crossing", "Could not resolve both connection owners")
        else:
            families[frozenset(pair)].append(edge)
    for siblings in families.values():
        if len(siblings) < 2:
            continue
        paths = {}
        for edge in siblings:
            if len(edge.subpaths) == 1:
                paths[edge] = painted(edge)
            elif edge.recovered and edge.recovered.painted_path and edge.dash_gap == 0:
                paths[edge] = geo.visible_chains((edge.recovered.painted_path,), edge.item.clips, work)
        for first, second in combinations(siblings, 2):
            work.charge()
            if not geo.boxes_touch(first.box, second.box):
                report.measured("sibling_crossing")
                continue
            left, right = paths.get(first), paths.get(second)
            if left is None or right is None:
                report.skip("sibling_crossing", "Sibling crossing needs a continuous painted route and known dash placement")
                continue
            angular_tolerance = math.radians(3) if first.approximation or second.approximation else geo.EPSILON
            point = geo.interior_crossing(left, right, work, angular_tolerance=angular_tolerance)
            report.measured("sibling_crossing")
            if point is not None:
                report.add("A18", "REDUNDANT_SIBLING_CROSSING", "Visible shafts between the same two owners cross",
                           *sorted((first.item.name, second.item.name)), point=[round(p, 3) for p in point])


def lollipop_outlines(scene):
    for edge in scene.edges:
        item = edge.item
        for end, attribute in enumerate(("marker-start", "marker-end")):
            targets = scene.ids.get(url_id(item.paint[attribute]), ())
            if (len(targets) != 1 or targets[0] not in scene.marker_ancestors
                    or "lollipop" not in targets[0].get("class", "").split()):
                continue
            marker = targets[0]
            name = f"{item.name} {attribute}"
            try:
                placement, view, viewport, _, _ = marker_placement(scene, item, edge.subpaths, marker, end)
                leaves = list(marker_leaves(scene, marker, item))
                if len(leaves) != 1 or local_name(leaves[0][0]) != "circle":
                    raise geo.GeometryError("Lollipop marker has no unique painted circle")
                leaf, transform, _, _, _ = leaves[0]
                in_view = geo.compose(view, transform)
                if viewport and any(not geo.boxes_touch((*point, *point), viewport) for path in
                                    shape_paths(leaf, in_view, scene.work) for point in path):
                    raise geo.GeometryError("Marker viewport clips the lollipop contour")
                shape = geo.Fill(shape_paths(leaf, geo.compose(placement, in_view), scene.work))
                if not shape.sides or not all(fully_visible((*contour, contour[0]), item.clips, scene.work)
                                              for contour in shape.contours):
                    raise geo.GeometryError("Lollipop circle is empty or obscured by a clip")
                shape.approximation = geo.FLATNESS
            except geo.GeometryError as error:
                yield edge, name, None, str(error)
            else:
                yield edge, name, shape, None


def clearance_gap(chains, shape, limit, work):
    gap = math.inf
    for a, b, box in geo.path_segments(chains):
        if geo.boxes_touch(box, shape.box, min(gap, limit)):
            work.charge(len(shape.sides))
            gap = min(gap, min((geo.segment_gap(a, b, c, d) for c, d, side in shape.sides
                                if geo.boxes_touch(box, side, min(gap, limit))), default=math.inf))
    return gap


def witness_matches(candidates, name):
    matches = (candidate for candidate in candidates
               if name in (candidate.item.name, candidate.item.element.get("id")))
    return list(islice(matches, 2))


def check_node_clearance_witness(scene, bodies, witness):
    report, work = scene.report, scene.work
    edge_name, node_name = witness["edge"], witness["node"]
    edges = witness_matches(scene.edges, edge_name)
    nodes = witness_matches(bodies, node_name)
    reason = "Declared clearance witness has no measurable shaft and node contour"
    if len(edges) > 1 or len(nodes) > 1:
        reason = "Declared clearance witness matches multiple shafts or nodes"
    elif edges and nodes:
        edge, node = edges[0], nodes[0]
        shapes = [shape for _, shape in bodies[node] if shape and shape.box]
        if shapes:
            report.measured("node_clearance_witness")
            limit = witness["minimum"]
            gap = min(clearance_gap(edge.chains, shape, limit, work) for shape in shapes)
            if gap + geo.FLATNESS < limit:
                report.add("A05", "NODE_CLEARANCE", "Shaft leaves too little room beside a non-endpoint node",
                           edge_name, node_name, gap=round(gap, 3), required_gap=limit)
            return edge, node
    report.skip("node_clearance_witness", reason)
    report.add("A05", "INSUFFICIENT_COVERAGE", reason, edge_name, node_name,
               check="node_clearance_witness", evaluated=0, minimum=1)
    return None


def check_clearances(scene, bodies, outlines, owners, painted, witness):
    report, work = scene.report, scene.work
    witnessed_pair = check_node_clearance_witness(scene, bodies, witness) if witness else None
    contacts = {}

    def check(edge, name, shape, *, filled=False, unresolved=()):
        slack = shape.approximation + edge.approximation
        if filled and geo.boxes_touch(edge.box, shape.box) and geo.visible_chains(
                edge.chains, ((shape,),), work, boundary=False):
            # The contour-entry check owns penetrations of filled nodes.
            report.measured("node_clearance")
            return
        if not geo.boxes_touch(edge.box, shape.box, NODE_CLEARANCE + slack):
            report.measured("node_clearance")
            return
        gap = clearance_gap(edge.chains, shape, NODE_CLEARANCE + slack, work)
        if gap - slack >= NODE_CLEARANCE:
            report.measured("node_clearance")
            return
        if unresolved:
            if edge not in contacts:
                contacts[edge] = contact_points(edge, work)
            if any(outline_overflow((contacts[edge][end],), shape, work) <= NODE_CLEARANCE + slack
                   for end in unresolved):
                report.skip("node_clearance", "Clearance near an unresolved terminal owner")
                return
        ink = painted(edge)
        if ink is None:
            report.skip("node_clearance", "Dash placement beside the node is unresolved")
            return
        gap = clearance_gap(ink, shape, NODE_CLEARANCE + slack, work)
        if slack and gap - slack < NODE_CLEARANCE <= gap + slack:
            report.skip("node_clearance", "Node clearance straddles four units within curve sampling tolerance")
            return
        report.measured("node_clearance")
        if gap + slack < NODE_CLEARANCE:
            report.add("A05", "NODE_CLEARANCE", "Shaft leaves too little room beside a non-endpoint node",
                       edge.item.name, name, gap=round(gap, 3), required_gap=NODE_CLEARANCE)

    for node, parts in bodies.items():
        if has_zero_size_junction_body(node.item, parts):
            continue
        shape = outlines[node]
        aliases = {node.item.name, node.item.element.get("id")} - {None}
        for edge, pair in owners.items():
            work.charge()
            if node in pair or aliases.intersection(edge.endpoints):
                continue
            if shape is None:
                report.skip("node_clearance", "Node has no measurable outer contour")
                continue
            if (edge, node) == witnessed_pair:
                continue  # The declared witness has its own measurement and tolerance.
            unresolved = tuple(end for end, owner in enumerate(pair) if owner is None and edge.endpoints[end] is None)
            check(edge, node.item.name, shape, filled=bool(paint_alpha(parts[0][0].paint["fill"])), unresolved=unresolved)

    for host, name, shape, reason in lollipop_outlines(scene):
        for edge in owners:
            work.charge()
            if edge is host:
                continue
            if shape is None:
                report.skip("node_clearance", reason)
            else:
                check(edge, name, shape)


def check_terminal_geometry(scene, bodies, view_box, witnesses, painted):
    containers = (*scene.containers, *(node for node in scene.nodes if node.container))
    parts = bodies | {node: body_shapes(scene, node, container_boundary=True) for node in containers}
    split_container_parts(scene, parts)
    enclosures = {node: node_enclosure(scene, body, audit_outline(scene, body)) for node, body in parts.items()}
    paths = {edge: geo.polylines(edge.subpaths)[0] for edge in scene.edges if len(edge.subpaths) == 1}
    owners = route_owners(scene, enclosures)
    check_container_crossings(scene, owners, paths, enclosures)
    check_marker_tips(scene, owners, enclosures, parts)
    check_detours(scene, owners, paths, enclosures, parts)
    check_text_geometry(scene, parts, enclosures, view_box)

    check_sibling_crossings(scene, owners, painted)
    check_clearances(scene, bodies, enclosures, owners, painted, witnesses.get("node_clearance", {}))
    for reason, count in Counter(scene.missed_edges).items():
        for check in CHECKS["A13"]:
            scene.report.skip(check, reason, count * (2 if check == "own_node_penetration" else 1))
        if containers:
            scene.report.skip("container_crossings", reason, count * len(containers))
        scene.report.skip("sibling_crossing", reason, count)
        if bodies:
            scene.report.skip("node_clearance", reason, count * len(bodies))


def check_node_crossings(scene, bodies):
    report, work = scene.report, scene.work
    for node, parts in bodies.items():
        if not scene.edges:
            break
        ids = {node.item.name, node.item.element.get("id")} - {None}
        checked = False
        for item, shape in parts:
            if not shape or not shape.box or not paint_alpha(item.paint["fill"]):
                continue
            checked = True
            for edge in scene.edges:
                work.charge()
                if ids.intersection(edge.endpoints):
                    continue
                report.measured("edge_through_node")
                if not geo.boxes_touch(edge.box, shape.box):
                    continue
                exposure = exposed_length(edge, (shape,), work, clips=item.clips, boundary=False)
                if exposure > geo.FLATNESS:
                    report.add("A05", "EDGE_THROUGH_NODE", "Shaft enters the contour of a non-endpoint node",
                               edge.item.name, node.item.name, exposed_length=round(exposure, 3))
        if not checked and not has_zero_size_junction_body(node.item, parts):
            report.skip("edge_through_node", "Node lacks a verifiable painted body contour")
    for item, boxes in scene.titles.items():
        fills = tuple(fill for box in boxes if (fill := geo.Fill((box.polygon(inset=2),))).box)
        if not fills:
            report.skip("container_title", "Container title lacks a measured SVG footprint")
            continue
        for edge in scene.edges:
            work.charge()
            report.measured("container_title")
            exposure = exposed_length(edge, fills, work)
            if exposure > geo.FLATNESS:
                report.add("A05", "EDGE_THROUGH_TITLE", "Shaft enters the measured title box of a container",
                           edge.item.name, item.parent.name if item.parent else item.name,
                           exposed_length=round(exposure, 3))


def check_loops(scene, bodies):
    labeled = {label.owner for label in scene.labels if label.text and label.owner}
    outlines = {node.item.name: [(item, shape) for item, shape in parts if shape and shape.box]
                for node, parts in bodies.items()}
    for edge in scene.edges:
        is_labeled = edge.item.element.get("data-id") in labeled
        if None in edge.endpoints:
            if is_labeled:
                scene.report.skip("labeled_loop_length", "Could not resolve both contacts of the labeled edge")
            continue
        if edge.endpoints[0] != edge.endpoints[1]:
            continue
        if contour := outlines.get(edge.endpoints[0]):
            scene.report.measured("loop_corner_clearance")
            intrusion = max(exposed_length(edge, (shape,), scene.work, clips=item.clips, boundary=False)
                            for item, shape in contour)
            if intrusion > 2 + geo.FLATNESS:
                scene.report.add("A06", "LOOP_THROUGH_HOST", "Loop shaft penetrates its host beyond the terminal contact",
                                 edge.item.name, edge.endpoints[0], exposed_length=round(intrusion, 3))
        else:
            scene.report.skip("loop_corner_clearance", "Loop has no measurable host contour")
        if not is_labeled:
            continue
        total = sum(math.dist(a, b) for chain in edge.chains for a, b in pairwise(chain))
        if len(edge.subpaths) > 1:
            # The emitted sketch can contain several passes over one shaft. Use
            # the longest connected stroke as a lower bound and the sum as an upper bound.
            longest = max(sum(math.dist(a, b) for a, b in pairwise(chain)) for chain in edge.chains)
            if longest < 16 <= total:
                scene.report.skip("labeled_loop_length", "Sketch stroke passes cannot be added as independent length")
                continue
        scene.report.measured("labeled_loop_length")
        if total < 16:
            scene.report.add("A06", "SHORT_LABELED_LOOP", "Labeled loop has less than 16 units of visible shaft",
                             edge.item.name, visible_length=round(total, 3))


def is_stadium_path(path, box):
    left, top, right, bottom = box
    if bottom - top > right - left:
        left, top, right, bottom = top, left, bottom, right
        path = [(y, x) for x, y in path]
    radius = (bottom - top) / 2
    if radius <= geo.FLATNESS or math.dist(path[0], path[-1]) > geo.EPSILON:
        return False
    # A stadium has matching horizontal rails and two semicircular caps.
    rails = [[x for x, y in path if abs(y - level) <= geo.EPSILON] for level in (top, bottom)]
    (start, end), (bottom_start, bottom_end) = ((min(xs), max(xs)) for xs in rails)
    if end - start <= geo.FLATNESS or max(abs(start - bottom_start), abs(end - bottom_end)) > geo.EPSILON:
        return False
    # Flowchart and Block sample each semicircle with 50 points and 49 chords.
    tolerance = geo.FLATNESS + radius * (1 - math.cos(math.pi / (2 * 49)))
    if max(abs(start - radius - left), abs(end + radius - right)) > tolerance:
        return False
    axis = (start, top + radius), (end, top + radius)
    return all(abs(geo.distance_to_segment(point, *axis) - radius) <= tolerance
               for a, b in pairwise(path) for point in (a, geo.lerp(a, b, .5)))


def is_stadium_rect(element, box):
    width, height = box[2] - box[0], box[3] - box[1]
    if abs(width - height) <= geo.FLATNESS:
        return False
    radius = min(width, height) / 2
    rx, ry = rect_radii(element, box)
    if rx is None or ry is None or min(rx, ry) <= 0:
        return False
    if max(abs(rx - radius), abs(ry - radius)) <= geo.EPSILON:
        return True
    # The renderer writes both radii from height, even when SVG clamps rx on a tall body.
    raw_x, raw_y = rect_radii(element)
    return height > width and max(abs(raw_x - height / 2), abs(raw_y - height / 2)) <= geo.EPSILON


def check_sizes(scene, bodies, stadium_ids):
    report = scene.report
    infer_stadium = report.diagram in (None, "flowchart", "flowchart-v2", "flowchart-elk", "agentflow", "swimlane", "block")
    nodes = ((node.item, parts) for node, parts in bodies.items())
    compact = ((rect, ((rect, scene.shape(rect)),)) for rect in scene.compact_node_rects)
    for item, parts in chain(nodes, compact):
        junction = "architecture-junction" in item.classes
        stadium = (item.element.get("data-merman-shape") == "stadium"
                   or "stadium" in item.classes or item.name in stadium_ids)
        if not (junction or stadium or infer_stadium):
            continue
        if has_zero_size_junction_body(item, parts):
            report.measured("junction_size")
            continue
        if len(parts) != 1 or not parts[0][1] or not parts[0][1].box or parts[0][0].clips:
            if junction:
                report.skip("junction_size", "Shape extent is unavailable")
            if stadium:
                report.skip("stadium_proportion", "Shape extent is unavailable")
                report.skip("stadium_height", "Shape extent is unavailable")
            continue
        shape_item, shape = parts[0]
        if shape_item.tag == "rect":
            box = rect_box(shape_item.element)
            if not (junction or stadium):
                stadium = is_stadium_rect(shape_item.element, box)
        else:
            if not (junction or stadium) and (shape_item.tag != "path" or len(shape.contours) != 1):
                continue
            paths = shape_paths(shape_item.element, geo.IDENTITY, scene.work)
            box = geo.bounds(p for path in paths for p in path)
            if not (junction or stadium) and len(paths) == 1:
                stadium = is_stadium_path(paths[0], box)
        if not (junction or stadium):
            continue
        left, top, right, bottom = box
        width = (right - left) * math.hypot(*shape_item.matrix[:2])
        height = (bottom - top) * math.hypot(*shape_item.matrix[2:4])
        if junction:
            report.measured("junction_size")
            if min(width, height) > 14 + geo.EPSILON or max(width, height) > 56 + geo.EPSILON:
                report.add("A07", "OVERSIZED_JUNCTION", "Architecture junction exceeds its short or long axis limit",
                           item.name, width=round(width, 3), height=round(height, 3))
        if stadium:
            report.measured("stadium_proportion")
            report.measured("stadium_height")
            if width + geo.EPSILON < height:
                report.add("A07", "STADIUM_PROPORTION", "Stadium is taller than it is wide",
                           item.name, width=round(width, 3), height=round(height, 3))
            if height > 84 + geo.EPSILON:
                report.add("A07", "OVERSIZED_STADIUM", "Compact stadium exceeds its 84-unit height budget",
                           item.name, height=round(height, 3))


def check_shadows(scene, bodies):
    # The depth emitters reserve this material for card/shape surfaces. State
    # pseudostates, junctions and actors use glyphs without card surfaces.
    eligible = {node for node in bodies if not node.container
                and not node.item.classes & {"architecture-junction", "usecase-actor", "statediagram-note"}
                and (scene.report.diagram != "stateDiagram" or node.has_label)}
    with_shadow = {node for node in eligible if "drop-shadow(" in node.item.local.get("filter", "")}
    extents = {node: geo.union_bounds(shape.box for _, shape in parts if shape and shape.box)
               for node, parts in bodies.items() if any(shape and shape.box for _, shape in parts)}
    ambiguous = set()
    has_visible_silhouette = False
    for item in scene.shadows:
        alpha = known_product(paint_alpha(item.paint["fill"]), opacity(item.paint["fill-opacity"]), item.opacity)
        if alpha == 0:
            continue
        if alpha is None or item.clips or not (shape := scene.shape(item)) or not shape.box:
            if item.node in eligible:
                ambiguous.add(item.node)
            continue
        has_visible_silhouette = True
        if item.node in bodies:
            with_shadow.add(item.node)
            continue
        # The emitter places translated copies of node silhouettes in a depth layer.
        # Associate a copy only if one primary body has compatible bounds nearby.
        box = shape.box
        width, height = box[2] - box[0], box[3] - box[1]
        matches = []
        for node, (x0, y0, x1, y1) in extents.items():
            scene.work.charge()
            if (abs(width - (x1 - x0)) <= 4 and abs(height - (y1 - y0)) <= 4
                    and x0 <= (box[0] + box[2]) / 2 <= x1 and y0 <= (box[1] + box[3]) / 2 <= y1):
                matches.append(node)
        if len(matches) == 1:
            with_shadow.add(matches[0])
        else:
            ambiguous.update(matches)
    if scene.has_node_depth and not has_visible_silhouette:
        scene.report.skip("node_shadow", "Declared node depth has no verifiable visible silhouette")
        if not with_shadow:
            return
    if not (with_shadow & eligible or ambiguous & eligible):
        return
    for node in bodies:
        if node not in eligible:
            continue
        if node in with_shadow:
            scene.report.measured("node_shadow")
        elif node in ambiguous or node not in extents:
            scene.report.skip("node_shadow", "Could not associate this node with a unique depth silhouette")
        else:
            scene.report.measured("node_shadow")
            scene.report.add("A09", "MISSING_NODE_SHADOW", "Primary shape lacks the depth silhouette used by its peers",
                             node.item.name)


def near_outline(point, outline, distance, work):
    work.charge(len(outline.sides))
    return any(geo.distance_to_segment(point, a, b) <= distance for a, b, _ in outline.sides)


def follows_painted_outline(path, outline, distance, work, *, marked=False):
    """Prove proximity to painted segments, using only the SVG's drawn polyline."""
    work.charge(len(outline) + len(path))
    sides = geo.path_segments((outline,))
    # A marked pass can contain a local indentation. Most of its drawn length
    # must still follow the perimeter so an interior divider cannot qualify.
    perimeter_length = interior_length = 0.0
    for a, b, box in geo.path_segments((path,)):
        length = math.dist(a, b)
        intervals = geo.covered_intervals(a, b, box, sides, distance, work)
        covered = length * math.fsum(high - low for low, high in intervals)
        uncovered = length - covered
        if not marked and uncovered > geo.EPSILON:
            return False
        perimeter_length += covered
        interior_length += uncovered
    return not marked or perimeter_length > interior_length


def is_open_interior_stroke(path, outline, work):
    drift = rough_outline_drift(outline.box)
    reaches_interior = False
    for a, b in pairwise(path):
        for start, end in geo.line_in_region(a, b, (outline,), work, inside=False):
            if not all(near_outline(p, outline, geo.FLATNESS, work) for p in (start, geo.lerp(start, end, .5), end)):
                return False
        if not reaches_interior:
            midpoint = geo.lerp(a, b, .5)
            reaches_interior = outline.contains(midpoint, work) and not near_outline(midpoint, outline, drift, work)
    return reaches_interior


def rough_outline_drift(box):
    short_side = min(box[2] - box[0], box[3] - box[1])
    return min(ROUGH_OUTLINE_DRIFT, max(geo.FLATNESS, short_side / 4))


def unbacked_outer_contours(paths, gaps, work, *, explicit):
    """Find passes around the same body using their painted footprints."""
    candidates = {}
    notched = {}
    for index, (path, gap) in enumerate(zip(paths, gaps)):
        work.charge(len(path))
        contour = geo.Fill((path,))
        box = contour.box
        if box is None or box_area(box) == 0:
            continue
        center = geo.lerp(box[:2], box[2:], .5)
        drift = rough_outline_drift(box)
        if any(geo.distance_to_segment(center, a, b) <= drift for a, b in pairwise(path)):
            if explicit and gap > ROUGH_OUTLINE_GAP:
                notched[index] = contour
            continue
        encloses_center = contour.contains(center, work, boundary=False)
        # Missing adjacent sides can put the implicit closing chord through the core.
        if encloses_center or (gap > ROUGH_OUTLINE_GAP and
                               geo.distance_to_segment(center, path[0], path[-1]) <= drift):
            candidates[index] = contour, encloses_center
    if not candidates:
        return {}

    # A short stray stroke can protrude beyond every pass without changing the body's extent.
    work.charge(3 * len(candidates))
    widest, encloses_center = max(candidates.values(), key=lambda entry: (box_area(entry[0].box), entry[1]))
    extent = widest.box
    drift = rough_outline_drift(extent)
    if not encloses_center:
        width, height = extent[2] - extent[0], extent[3] - extent[1]
        # Equally sized disconnected corners alone do not establish a common body.
        for candidate, enclosed in candidates.values():
            x0, y0, x1, y1 = candidate.box
            if (not enclosed and max(abs(width - (x1 - x0)), abs(height - (y1 - y0))) <= 2 * drift
                    and not geo.boxes_touch(candidate.box, extent, drift)):
                return {}

    passes = {}
    for index, (contour, _) in candidates.items():
        x0, y0, x1, y1 = contour.box
        insets = (x0 - extent[0], y0 - extent[1], extent[2] - x1, extent[3] - y1)
        if max(map(abs, insets)) <= drift:
            passes[index] = contour

    # Prefer an intact pass of comparable extent as perimeter evidence.
    work.charge(2 * len(passes))
    principal = max(passes, key=lambda index: (
        gaps[index] <= ROUGH_OUTLINE_GAP, box_area(passes[index].box), candidates[index][1],
    ))
    perimeter = passes[principal].contours[0]
    result = {index: contour for index, contour in passes.items()
              if index == principal or follows_painted_outline(contour.contours[0], perimeter, drift, work, marked=explicit)}
    if gaps[principal] <= ROUGH_OUTLINE_GAP:
        # A notch can cross the center of a marked perimeter pass. Require an
        # intact reference and corroborating extent before treating it as outer.
        for index, contour in notched.items():
            work.charge()
            if (max(abs(a - b) for a, b in zip(contour.box, extent)) <= drift and
                    follows_painted_outline(contour.contours[0], perimeter, drift, work, marked=True)):
                result[index] = contour
    return result


def unpainted_outline_gap(path, gap, fragments, drift, work):
    """Check a single exterior continuation or measure the uncovered straight seam."""
    start, end = path[0], path[-1]
    direction = geo.difference(end, start)
    spans = []
    for fragment in fragments:
        work.charge(len(fragment))
        a, b = fragment[0], fragment[-1]
        deviation = max(geo.distance_to_segment(point, start, end) for point in fragment)
        if deviation <= geo.FLATNESS:
            first, last = sorted(geo.dot(geo.difference(point, start), direction) / gap for point in (a, b))
            spans.append((max(0.0, first), min(gap, last)))
            continue
        direct = max(math.dist(start, a), math.dist(end, b))
        reverse = max(math.dist(start, b), math.dist(end, a))
        # A shallow bow can join the seam within normal outline drift.
        if min(direct, reverse) <= geo.FLATNESS and deviation <= drift:
            return 0.0

    covered = largest_gap = 0.0
    work.charge(len(spans) * len(spans).bit_length())
    for first, last in sorted(spans):
        if first < last:
            largest_gap = max(largest_gap, first - covered)
            covered = max(covered, last)
    return max(largest_gap, gap - covered)


def check_outline_subpaths(scene, node, item, paths):
    report, work = scene.report, scene.work
    explicit = item in node.outlines
    infer = not explicit and len(paths) > 1
    gaps = [math.dist(path[0], path[-1]) for path in paths]
    contours, interiors, reference_contours, fragments = {}, set(), [], []
    if len(paths) > 1 and (infer or any(gap > geo.FLATNESS for gap in gaps)):
        a, b = item.matrix[:2]
        if b:
            # Align extents to the body while preserving distances in root units.
            scale = math.hypot(a, b)
            axis = a / scale, b / scale
            work.charge(sum(map(len, paths)))
            paths = [tuple((geo.dot(axis, p), geo.cross(axis, p)) for p in path) for path in paths]
        contours = unbacked_outer_contours(paths, gaps, work, explicit=explicit)
        reference_contours = [contour for index, contour in contours.items() if gaps[index] <= ROUGH_OUTLINE_GAP]
        measure_fragments = infer and any(gaps[index] > ROUGH_OUTLINE_GAP for index in contours)
        for index, (path, gap) in enumerate(zip(paths, gaps)):
            if index in contours or gap <= geo.EPSILON:
                continue
            if gap > geo.FLATNESS and any(is_open_interior_stroke(path, outline, work) for outline in reference_contours):
                interiors.add(index)
            elif measure_fragments and (not reference_contours or any(
                follows_painted_outline(path, outline.contours[0], rough_outline_drift(outline.box), work)
                for outline in reference_contours
            )):
                fragments.append(path)
    for index, (path, gap) in enumerate(zip(paths, gaps)):
        if index not in contours:
            if index in interiors:
                report.skip("outline_closure", "Open stroke lies inside the outer contour")
                continue
            if infer:
                report.skip("outline_closure", "SVG does not identify this subpath as an outer contour")
                continue
        elif gap > ROUGH_OUTLINE_GAP and fragments:
            work.charge()
            box = contours[index].box
            drift = rough_outline_drift(box)
            center = geo.lerp(box[:2], box[2:], .5)
            # A seam needs a painted reference or a closing chord away from the body's core.
            if reference_contours or geo.distance_to_segment(center, path[0], path[-1]) > drift:
                gap = unpainted_outline_gap(path, gap, fragments, drift, work)
        report.measured("outline_closure")
        if gap > ROUGH_OUTLINE_GAP:
            report.add("A10", "OPEN_ROUGH_OUTLINE", "Closed hand-drawn outline has a gap over 2 units",
                       node.item.name, item.name, subpath=index + 1, gap=round(gap, 3))


def check_hand_drawn(scene, bodies):
    report, work = scene.report, scene.work
    for node, parts in bodies.items():
        if node.hatches:
            check_hatches(scene, node)
        if not (node.outlines or node.item.element.get("data-look") == "handDrawn" or "rough-node" in node.item.classes):
            continue
        outlines = list(node.outlines)
        if not outlines and len(parts) == 1 and parts[0][1] and parts[0][1].box:
            principal = parts[0][1].box
            # Sketch paths can contain two strokes per side. Only select a path
            # spanning the whole body, excluding inner separators and hatch strokes.
            for item in node.bodies:
                if item.tag != "path" or item in node.hatches:
                    continue
                stroke = known_product(paint_alpha(item.paint["stroke"]),
                                       opacity(item.paint["stroke-opacity"]), item.opacity)
                if stroke == 0:
                    continue
                shape = scene.shape(item)
                if shape and shape.box and max(abs(a - b) for a, b in zip(shape.box, principal)) <= 3:
                    outlines.append(item)
        for item in outlines:
            if item.geometry_gap or item.clips:
                report.skip("outline_closure", "Closed outline cannot be verified after clipping")
                continue
            paths = shape_paths(item.element, item.matrix, work)
            if not paths:
                report.skip("outline_closure", "Closed outline has no stroke geometry")
                continue
            backing = [shape for backing_item, shape in parts if shape and backing_item is not item]
            if item in node.outlines or len(paths) == 1 or not backing:
                check_outline_subpaths(scene, node, item, paths)
                continue
            # RoughJS emits independent strokes at the corners. Measure coverage
            # along the backing boundary so either pass can complete the outline.
            strokes = tuple(segment for path in paths for segment in pairwise(path))
            worst = 0.0
            for shape in backing:
                for a, b, _ in shape.sides:
                    count = max(1, math.ceil(math.dist(a, b) / 4))
                    work.charge((count + 1) * len(strokes))
                    for i in range(count + 1):
                        point = geo.lerp(a, b, i / count)
                        worst = max(worst, min(geo.distance_to_segment(point, p, q) for p, q in strokes))
            report.measured("outline_closure")
            if worst > ROUGH_OUTLINE_DRIFT:
                report.add("A10", "OPEN_ROUGH_OUTLINE", "Rough strokes leave part of the backing contour unpainted",
                           node.item.name, gap=round(worst, 3))
        if not outlines:
            report.skip("outline_closure", "SVG does not identify the closed outline stroke")
        if not parts:
            report.skip("mechanical_body", "Primary hand-drawn body is unavailable")
            continue
        report.measured("mechanical_body")
        if (len(parts) == 1 and parts[0][0].tag == "rect" and
                not any(item.tag == "path" and item not in node.hatches for item in node.bodies)):
            report.add("A10", "MECHANICAL_HAND_DRAWN_RECT", "Hand-drawn node has only a mechanical rectangle body",
                       node.item.name)


def check_hatches(scene, node):
    report, work = scene.report, scene.work
    shapes = [scene.shape(item) for item in node.backing]
    if any(shape is None for shape in shapes) or not (
            backing := [shape for shape in shapes if shape.sides and box_area(shape.box) > 0]):
        report.skip("hatch_bounds", "Hatch strokes have no verifiable backing geometry")
        return
    overflow = 0.0
    for item in node.hatches:
        if item.geometry_gap:
            report.skip("hatch_bounds", item.geometry_gap)
            continue
        if known_product(paint_alpha(item.paint["stroke"]), opacity(item.paint["stroke-opacity"]), item.opacity) == 0:
            continue
        paths = shape_paths(item.element, item.matrix, work)
        chains = geo.visible_chains(paths, item.clips, work)
        report.measured("hatch_bounds")
        for chain in chains:
            for a, b in pairwise(chain):
                for start, end in geo.line_in_region(a, b, backing, work, inside=False):
                    for point in (start, geo.lerp(start, end, .5), end):
                        distance = math.inf
                        for shape in backing:
                            work.charge(len(shape.sides))
                            distance = min(distance, min(geo.distance_to_segment(point, p, q) for p, q, _ in shape.sides))
                        overflow = max(overflow, distance)
    if overflow > 2 + geo.FLATNESS:
        report.add("A10", "HATCH_OUTSIDE_BACKING", "Visible hatch extends beyond the backing contour",
                   node.item.name, overflow=round(overflow, 3))


def opaque_rgb(value):
    color = css_color.parse_color(value)
    return color[:3] if color is not None and color[3] == 1 else None


def contrast(a, b):
    def luminance(rgb):
        linear = [channel / 12.92 if channel <= .04045 else ((channel + .055) / 1.055) ** 2.4 for channel in rgb]
        return sum(channel * weight for channel, weight in zip(linear, (.2126, .7152, .0722)))

    low, high = sorted((luminance(a), luminance(b)))
    return (high + .05) / (low + .05)


def composite_rgb(color, below):
    if color is None:
        return None
    if color[3] == 1:
        return color[:3]
    if below is None:
        return None
    return tuple(color[3] * channel + (1 - color[3]) * under
                 for channel, under in zip(color, below))


def rgba_paint(value, opacity_factor, current_color):
    if value.lower() == "currentcolor":
        value = current_color
    color = css_color.parse_color(value)
    if color is None:
        return None
    alpha = known_product(color[3], opacity_factor)
    return None if alpha is None else (*color[:3], alpha)


def item_paint(item, property):
    return rgba_paint(item.paint[property], known_product(item.opacity, opacity(item.paint[property + "-opacity"])),
                      item.paint["color"])


def contrast_text_runs(scene, item, backdrop):
    """Walk SVG spans and XHTML runs with the color properties the auditor resolves."""
    html = item.tag == "foreignObject"
    prop = "color" if html else "fill"
    stack = [(item.element, item.ancestors, item.paint[prop], item.paint["color"],
              item.opacity, item.paint["fill-opacity"], item.variables, backdrop)]
    while stack:
        element, ancestors, ink, current, alpha, fill_opacity, variables, backing = stack.pop()
        scene.work.charge()
        if element is not item.element:
            if (not html and (not is_svg(element) or local_name(element) != "tspan")
                    or html and not element.tag.startswith(f"{{{XHTML}}}")):
                yield None, None
                continue
            specified = scene.styles.values(element, ancestors, scene.inline.get(element, {}))
            style, variables = scene.styles.compute(specified, variables)
            if style.get("display") == "none" or style.get("visibility") in {"hidden", "collapse"}:
                continue
            if (style.get("filter", "none") != "none" or style.get("mix-blend-mode", "normal") != "normal"
                    or style.get("mask", "none") != "none"):
                yield None, None
                continue
            current = style.get("color", current)
            ink = style.get(prop, ink)
            alpha = known_product(alpha, opacity(style.get("opacity", "1")))
            fill_opacity = style.get("fill-opacity", fill_opacity)
            if html:
                surface = style.get("background-color", style.get("background"))
                if surface is not None:
                    layer = rgba_paint(surface, alpha, current)
                    if layer is None or layer[3] > 0:
                        backing = composite_rgb(layer, backing)
        if (element.text or "").strip() or any((child.tail or "").strip() for child in element):
            factor = alpha if html else known_product(alpha, opacity(fill_opacity))
            yield rgba_paint(ink, factor, current), backing
        stack.extend((child, (*ancestors, element), ink, current, alpha, fill_opacity, variables, backing)
                     for child in reversed(element))


def contrast_surfaces(scene, bodies):
    surfaces = {item: shape for parts in bodies.values() for item, shape in parts}
    for node, parts in bodies.items():
        if node.container:
            continue
        boxes = [shape.box for _, shape in parts if shape and shape.box]
        if not boxes:
            continue
        x0, y0, x1, y1 = geo.union_bounds(boxes)
        for item in node.bodies:
            if item in surfaces or item.tag != "rect" or paint_alpha(item.paint["fill"]) == 0:
                continue
            scene.work.charge()
            # A header or row is a backdrop only within the card it belongs to.
            if (shape := scene.shape(item)) and shape.box:
                a, b, c, d = shape.box
                if x0 <= a + geo.FLATNESS and y0 <= b + geo.FLATNESS and c <= x1 + geo.FLATNESS and d <= y1 + geo.FLATNESS:
                    surfaces[item] = shape
    for item in (*scene.surfaces, *scene.label_plates):
        surfaces.setdefault(item, scene.shape(item))
    for item in scene.masked_surfaces:
        surfaces[item] = scene.shape(item, allow_masked=True)
    layers = []
    for item, shape in sorted(surfaces.items(), key=lambda entry: entry[0].order):
        scene.work.charge()
        if not shape or not shape.box or not item.visible:
            continue
        color = item_paint(item, "fill")
        if color is not None and color[3] == 0:
            continue
        if item.masked or item.local.get("filter", "none") != "none" or item.local.get("mix-blend-mode", "normal") != "normal":
            color = None
        layers.append((item, shape, color))
    return layers


def contrast_backdrop(scene, surfaces, point, before):
    color = composite_rgb(scene.canvas, None)
    for item, shape, fill in surfaces:
        if item.order >= before:
            break
        scene.work.charge()
        if shape.contains(point, scene.work, boundary=False) and clip_contains(point, item.clips, scene.work):
            color = composite_rgb(fill, color)
    return color


def contrast_clip_intervals(a, b, box, samples, region, work):
    # Each clip region is a union of fills, with its boundary included.
    intervals = []
    work.charge(len(region))
    for fill in region:
        for interval in geo.line_fill_sample_runs(a, b, box, samples, fill, work, boundary=True):
            work.charge()
            intervals.append(interval)
    return geo.merged_intervals(intervals, work)


def intersect_clip_intervals(intervals, clip, work):
    end_of = itemgetter(1)
    for low, high in intervals:
        # Each layer can seek to its first overlap with a shared clip.
        work.charge(1 + len(clip).bit_length())
        index = bisect_right(clip, low, key=end_of)
        while index < len(clip) and clip[index][0] < high:
            work.charge()
            start, end = clip[index]
            yield max(low, start), min(high, end)
            index += 1


def contrast_segment_backdrops(a, b, layers, boundaries, canvas, work):
    box = geo.bounds((a, b))
    length = math.dist(a, b)
    cuts = geo.line_section_cuts(a, b, box, boundaries, work)
    # Keep the shared section midpoints and use their indices as event positions.
    work.charge(len(cuts) - 1)
    samples = [((start + end) / 2, geo.lerp(geo.lerp(a, b, start), geo.lerp(a, b, end), .5))
               for start, end in pairwise(cuts) if (end - start) * length > geo.EPSILON]
    if not samples:
        return

    clips = {}
    events = []
    for index, (item, shape, _) in enumerate(layers):
        work.charge()
        if not geo.boxes_touch(box, shape.box, geo.EPSILON):
            continue
        intervals = geo.line_fill_sample_runs(a, b, box, samples, shape, work, boundary=False)
        for region in item.clips:
            work.charge()
            # Scene.clip shares the same tuple for each use of a resolved clip.
            key = id(region)
            if key not in clips:
                clips[key] = contrast_clip_intervals(a, b, box, samples, region, work)
            if not clips[key]:
                intervals = ()
                break
            intervals = intersect_clip_intervals(intervals, clips[key], work)
        for start, end in intervals:
            work.charge(2)
            events.append((start, index, True))
            events.append((end, index, False))

    def backdrop():
        work.charge(1 + len(active) * (1 + len(active).bit_length()))
        color = canvas
        for index in sorted(active):
            color = composite_rgb(layers[index][2], color)
        return color

    # At a shared endpoint, an ending interval precedes a starting interval
    # for the same layer. Each run has the same stack of paints.
    work.charge(len(events) * (1 + len(events).bit_length()))
    events.sort()
    active = set()
    previous = 0
    for position, index, entering in events:
        if position > previous:
            yield backdrop()
        if entering:
            active.add(index)
        else:
            active.remove(index)
        previous = position
    if len(samples) > previous:
        yield backdrop()


def contrast_backdrops_for_path(scene, surfaces, path, before):
    work = scene.work

    def segments():
        for a, b in pairwise(path):
            work.charge()
            if math.dist(a, b) > geo.EPSILON:
                yield a, b

    segments = segments()
    while batch := tuple(islice(segments, 32)):
        box = geo.bounds(chain.from_iterable(batch))
        canvas = color = composite_rgb(scene.canvas, None)
        layers, boundaries, clip_ids = [], set(), set()
        for item, shape, fill in surfaces:
            if item.order >= before:
                break
            work.charge()
            if not geo.boxes_touch(box, shape.box, geo.EPSILON):
                continue
            layers.append((item, shape, fill))
            if item.clips or not shape.covers_box(box):
                work.charge()
                boundaries.add(shape)
                for region in item.clips:
                    work.charge()
                    key = id(region)
                    if key not in clip_ids:
                        work.charge(len(region))
                        boundaries.update(region)
                        clip_ids.add(key)
            else:
                color = composite_rgb(fill, color)
        if not boundaries:
            yield color
            continue
        for a, b in batch:
            yield from contrast_segment_backdrops(a, b, layers, boundaries, canvas, work)


def check_contrast(scene, bodies):
    report, work = scene.report, scene.work
    surfaces = contrast_surfaces(scene, bodies)

    def record(ratio, check, code, minimum, element, threshold=None):
        report.measured(check)
        if ratio < minimum or threshold and ratio < threshold:
            severity = "error" if ratio < minimum else "warning"
            report.add("A17", code, "Paint contrast falls below the required ratio", element,
                       severity=severity, ratio=round(ratio, 3), minimum=minimum if severity == "error" else threshold)

    def min_ratio(samples, check, reason):
        ratio = math.inf
        unresolved = False
        for ink, surface in samples:
            if ink is None or surface is None:
                unresolved = True
            else:
                ratio = min(ratio, contrast(composite_rgb(ink, surface), surface))
        if unresolved or ratio == math.inf:
            report.skip(check, reason)
        return ratio

    for item in scene.text_items:
        if item.title:
            check, code, threshold = "title_contrast", "TITLE_CONTRAST", None
            name = item.title.name
        elif item.node and not item.label:
            check, code, threshold = "node_text_contrast", "NODE_TEXT_CONTRAST", 4.5
            name = item.node.item.name
        else:
            continue
        if item.geometry_gap or item.local.get("filter", "none") != "none" or item.opacity != 1:
            report.skip(check, "Text paint uses clipping, filters, or a compositing group")
            continue
        try:
            samples = set()
            for footprint in text_footprints(scene, item):
                polygon = footprint.polygon(estimate=1)
                if polygon:
                    x0, y0, x1, y1 = geo.bounds(polygon)
                    points = (*polygon, ((x0 + x1) / 2, (y0 + y1) / 2))
                    samples.update(contrast_backdrop(scene, surfaces, p, item.order) for p in points
                                   if clip_contains(p, item.clips, work))
        except geo.GeometryError as error:
            report.skip(check, str(error))
            continue
        uniform = next(iter(samples)) if len(samples) == 1 else None
        ratio = min_ratio(contrast_text_runs(scene, item, uniform), check,
                          "Text foreground or uniform backdrop needs computed paint")
        if ratio < math.inf:
            record(ratio, check, code, 3.0, name, threshold)

    for edge in scene.edges:
        check = "edge_contrast"
        item = edge.item
        stroke = item_paint(item, "stroke")
        if stroke is None or not stroke[3] or item.opacity != 1 or item.local.get("filter", "none") != "none":
            report.skip(check, "Edge stroke needs computed paint")
            continue
        samples = ((stroke, surface) for path in edge.chains
                   for surface in contrast_backdrops_for_path(scene, surfaces, path, item.order))
        ratio = min_ratio(samples, check, "Edge passes through an unresolved backdrop")
        if ratio < math.inf:
            record(ratio, check, "EDGE_CONTRAST", 2.0, item.name)


def label_inks(scene, label):
    for item in label.text_items:
        for ink, _ in contrast_text_runs(scene, item, None):
            yield ink[:3] if ink is not None and ink[3] == 1 else None


def check_caption_surfaces(scene, witnesses):
    report, work = scene.report, scene.work
    transparent = witnesses.get("transparent_captions", False)
    sample_container = witnesses.get("sample_container_paint", False)
    if not (transparent or sample_container):
        return
    plates = [(plate, scene.shape(plate)) for plate in scene.label_plates]
    for label in scene.labels:
        if not label.text or not label.boxes or label.clip_proxy:
            continue
        bounds = geo.bounds(point for box in label.boxes for point in box.polygon())
        if not bounds:
            continue
        x0, y0, x1, y1 = bounds
        center = ((x0 + x1) / 2, (y0 + y1) / 2)
        enclosed = []
        for plate, shape in plates:
            work.charge()
            if shape and shape.box and plate.order < label.text_items[0].order:
                a, b, c, d = shape.box
                if (a <= x0 + geo.FLATNESS and b <= y0 + geo.FLATNESS
                        and c >= x1 - geo.FLATNESS and d >= y1 - geo.FLATNESS
                        and math.dist(center, ((a + c) / 2, (b + d) / 2)) <= 1):
                    enclosed.append(plate)
        plate = enclosed[0] if len(enclosed) == 1 else None
        color = opaque_rgb(plate.paint["fill"]) if plate else None
        if transparent:
            report.measured("transparent_label_contract")
            inks = list(label_inks(scene, label))
            if not color or not inks or None in inks:
                report.add("A11", "CAPTION_BACKPLATE_MISSING", "Caption lacks a verifiable legible backplate and ink",
                           label.item.name)
            else:
                alpha = known_product(plate.opacity, opacity(plate.paint["fill-opacity"]))
                ratios = [contrast(ink, tuple(alpha * channel + (1 - alpha) * host for channel in color))
                          for ink in inks for host in (0, 1)] if alpha is not None else []
                if min(ratios, default=0) < 3:
                    report.add("A11", "CAPTION_CONTRAST", "Caption contrast falls below 3:1 on a dark or light host",
                               label.item.name, ratio=round(min(ratios, default=0), 3))
        if sample_container:
            enclosing = []
            for item in scene.surfaces:
                work.charge()
                surface = opaque_rgb(item.paint["fill"])
                if surface and (shape := scene.shape(item)) and shape.box and shape.contains(center, work):
                    enclosing.append((box_area(shape.box), surface))
            if enclosing:
                report.measured("surface_color")
                if min(enclosing)[1] != color:
                    report.add("A11", "CAPTION_SURFACE_COLOR", "Auto caption plate differs from its enclosing surface",
                               label.item.name)


def route_curve_directions(curve):
    start, end = curve.start_direction, curve.end_direction
    yield start
    yield end
    # A rounded right angle interpolates between perpendicular, forward-running arms.
    x_sign, y_sign = (math.copysign(1, a + b) for a, b in zip(start, end))
    if (curve.curved and abs(cosine(start, end)) <= geo.EPSILON
            and all(x_sign * (b[0] - a[0]) >= -geo.EPSILON and y_sign * (b[1] - a[1]) >= -geo.EPSILON
                    for a, b in pairwise(curve.points))):
        return
    yield from (geo.difference(b, a) for a, b in pairwise(curve.points))


def route_directions(edge):
    if len(edge.subpaths) == 1:
        return chain.from_iterable(map(route_curve_directions, edge.subpaths[0]))
    if edge.recovered:
        return (geo.difference(b, a) for a, b in pairwise(edge.recovered.path))
    return None


def check_witness_geometry(scene, bodies, witnesses):
    report, work = scene.report, scene.work
    node_boxes = {node.item.name: geo.union_bounds(shape.box for _, shape in parts if shape and shape.box)
                  for node, parts in bodies.items() if any(shape and shape.box for _, shape in parts)}
    edges = {edge.item.name: edge for edge in scene.edges}
    if expected := witnesses.get("entry_rank"):
        entries, first_service = expected["entries"], expected["next"]
        if all(name in node_boxes for name in (*entries, first_service)):
            report.measured("entry_rank")
            first_axes = [(node_boxes[name][0] + node_boxes[name][2]) / 2 for name in entries]
            if max(first_axes) - min(first_axes) > 1 or max(first_axes) >= node_boxes[first_service][0] - 1:
                report.add("A12", "ENTRY_RANK", "Declared entry nodes must share the first rank",
                           *entries, first_service)
    if chain := witnesses.get("architecture_chain"):
        if all(name in node_boxes for name in chain):
            report.measured("architecture_chain")
            if any(node_boxes[first][3] >= node_boxes[second][1] for first, second in pairwise(chain)):
                report.add("A12", "ARCHITECTURE_CHAIN_ORDER", "The authored service chain must grow down the page",
                           *chain)
    for name in witnesses.get("orthogonal_routes", ()):
        matches = witness_matches(scene.edges, name)
        if len(matches) > 1:
            report.skip("orthogonal_route", "Expected shaft matches multiple routes")
            continue
        directions = route_directions(matches[0]) if matches else None
        if directions is None:
            report.skip("orthogonal_route", "Expected shaft has no single route or canonical route receipt")
            continue
        report.measured("orthogonal_route")
        if any(min(abs(dx), abs(dy)) > geo.EPSILON * max(1, abs(dx), abs(dy)) for dx, dy in directions):
            report.add("A04", "DIAGONAL_ROUTE_FALLBACK", "Orthogonal route has a diagonal segment or tangent",
                       name)
    for side, (outer, inner) in witnesses.get("nested_returns", {}).items():
        if outer not in edges or inner not in edges:
            continue
        report.measured("nested_returns")
        a, b = edges[outer], edges[inner]
        ordered = a.box[1] < b.box[1] if side == "top" else b.box[3] < a.box[3]
        crosses = False
        for first in a.chains:
            for x, y in pairwise(first):
                for second in b.chains:
                    work.charge(len(second) - 1)
                    if any(geo.line_intersection(x, y, p, q) is not None for p, q in pairwise(second)):
                        crosses = True
                        break
        if not ordered or crosses or not (a.box[0] < b.box[0] and b.box[2] < a.box[2]):
            report.add("A12", "RETURN_TRACK_ORDER", "Outer return must surround and avoid the inner return", outer, inner)


def check_unavailable(scene, witnesses):
    report = scene.report
    for reason, count in Counter(scene.missed_edges).items():
        for check in ("track_spacing", "corner_grammar", "backtrack", "self_intersection", "hairpin"):
            report.skip(check, reason, count)
        if any(label.text for label in scene.labels):
            report.skip("edge_through_label", reason, count)
            report.skip("labeled_loop_length", reason, count)
        if scene.nodes:
            report.skip("edge_through_node", reason, count)
    if any(label.text for label in scene.labels):
        if not witnesses.get("transparent_captions"):
            report.skip("transparent_label_contract", "Standalone SVG does not specify an automatic transparent caption policy")
        if not witnesses.get("sample_container_paint"):
            report.skip("surface_color", "Automatic container fill sampling needs theme provenance")
    if scene.edges or scene.missed_edges:
        for check, reason in (
                ("entry_rank", "Need the declared entry nodes and rank direction"),
                ("nested_returns", "Need the authored nested feedback relation pairs"),
                ("architecture_chain", "Need the authored vertical service chain"),
                ("size_continuity", "Continuity needs a paired N and N+1 layout")):
            if not witnesses.get(check) and (check != "architecture_chain" or report.diagram == "architecture"):
                report.skip(check, reason)


def run_checks(scene, witnesses, view_box, painted):
    bodies = {node: body_shapes(scene, node) for node in scene.nodes if not node.container}
    containers = {node: body_shapes(scene, node, container_boundary=True)
                  for node in (*scene.nodes, *scene.containers, *scene.container_surfaces) if node.container}
    verify_rough_routes(scene)
    measure_contacts(scene, bodies)
    check_tracks(scene)
    check_corners(scene, witnesses.get("max_rounded_arm"))
    check_labels(scene)
    check_route_shape(scene)
    check_node_crossings(scene, bodies)
    check_loops(scene, bodies)
    check_sizes(scene, bodies, set(witnesses.get("stadiums", ())))
    check_shadows(scene, bodies | {node: body_shapes(scene, node) for node in scene.nodes if node.container})
    check_hand_drawn(scene, bodies)
    check_caption_surfaces(scene, witnesses)
    check_contrast(scene, bodies | containers)
    check_witness_geometry(scene, bodies, witnesses)
    check_terminal_geometry(scene, bodies, view_box, witnesses, painted)
    check_unavailable(scene, witnesses)


class BoundedSvgTree(ET.TreeBuilder):
    def __init__(self):
        super().__init__()
        self.elements = 0
        self.depth = -1

    def start(self, tag, attrs):
        self.elements += 1
        self.depth += 1
        if self.elements > MAX_ELEMENTS or self.depth > MAX_DEPTH:
            raise geo.WorkLimit("SVG element count or nesting limit exceeded")
        return super().start(tag, attrs)

    def end(self, tag):
        self.depth -= 1
        return super().end(tag)


def input_error(path, code, message):
    report = Report(path)
    report.measured("svg_input")
    reason = "Audit stopped at a resource limit" if code == "AUDIT_LIMIT" else "SVG input could not be audited"
    report.stop(code, message, reason)
    return report.finish()


def read_svg(path):
    """Read and parse a bounded SVG, returning the root and its original bytes."""
    if not path.is_file():
        raise OSError("Input is not a regular SVG file")
    with path.open("rb") as svg:
        data = svg.read(MAX_BYTES + 1)
    if len(data) > MAX_BYTES:
        raise geo.WorkLimit("SVG input exceeds the byte limit")
    text = data.decode("utf-8-sig")
    if re.search(r"<!DOCTYPE\b|<!ENTITY\b", text):
        raise ET.ParseError("SVG audit inputs must omit XML document type declarations")
    root = ET.fromstring(text, parser=ET.XMLParser(target=BoundedSvgTree()))
    if local_name(root) != "svg" or not is_svg(root):
        raise ET.ParseError("Document root is not an SVG element")
    return root, data


def visible_shafts_in_view_box(scene, view_box, painted):
    x, y, width, height = view_box
    right, bottom = x + width, y + height
    box = x, y, right, bottom
    viewport = ((geo.Fill((geo.rectangle(box),)),),)
    count = 0
    for edge in scene.edges:
        if not geo.boxes_touch(edge.box, box):
            continue
        ink = painted(edge)
        if ink is None:
            ink = edge.chains
        if not ink:
            continue
        left, top, edge_right, edge_bottom = edge.box
        if (x <= left and y <= top and edge_right <= right and edge_bottom <= bottom
                or geo.visible_chains(ink, viewport, scene.work)):
            count += 1
    return count


def audit_tree(path, root, *, view_box=None, check_geometry=True, witnesses=None):
    """Audit a parsed SVG, requiring a visible shaft if a matrix viewBox is supplied."""
    report = Report(path)
    report.diagram = root.get("aria-roledescription")
    report.measured("svg_input")
    try:
        scene = Scene(root, report)

        @lru_cache(maxsize=None)
        def painted(edge):
            return painted_chains(scene, edge)

        report.visible_shafts = (len(scene.edges) if view_box is None
                                 else visible_shafts_in_view_box(scene, view_box, painted))
        if view_box is not None and not report.visible_shafts:
            report.add("A00", "NO_VISIBLE_SHAFTS", "Stress SVG has no visible edge shafts in the root viewBox")
        if check_geometry:
            run_checks(scene, witnesses or {}, view_box, painted)
    except geo.WorkLimit as error:
        report.stop("AUDIT_LIMIT", str(error), "Audit stopped at a resource limit")
    except geo.GeometryError as error:
        report.stop("INVALID_GEOMETRY", str(error), "Audit could not resolve SVG geometry")
    return report.finish()


def audit_svg(path):
    """Return a JSON-serializable report with findings, counts and per-check coverage."""
    path = Path(path)
    try:
        root, _ = read_svg(path)
    except geo.WorkLimit as error:
        return input_error(path, "AUDIT_LIMIT", str(error))
    except (OSError, UnicodeError) as error:
        return input_error(path, "INPUT_ERROR", str(error))
    except ET.ParseError as error:
        return input_error(path, "INVALID_SVG", str(error))
    return audit_tree(path, root)


def summarize_reports(reports):
    """Aggregate an iterable of audit_svg results with the same count and coverage fields."""
    counts = empty_counts()
    observations = {check: Observation() for check in RULE_FOR}
    files = 0
    for report in reports:
        files += 1
        for key in ("errors", "warnings"):
            counts[key] += report["counts"][key]
        for rule in CHECKS:
            counts["by_rule"][rule] += report["counts"]["by_rule"][rule]
            for check, entry in report["coverage"][rule]["checks"].items():
                observations[check].evaluated += entry["evaluated"]
                observations[check].reasons.update(entry["reasons"])
    return {"files": files, "counts": counts, "coverage": coverage_report(observations)}


def audit_inputs(paths):
    seen = set()
    for path in paths:
        if not path.is_dir():
            candidates = [path]
        else:
            candidates = []
            errors = []
            for directory, subdirs, files in os.walk(path, onerror=errors.append):
                subdirs.sort()
                candidates.extend(Path(directory) / name for name in sorted(files) if name.lower().endswith(".svg"))
            for error in errors:
                yield input_error(error.filename or path, "INPUT_ERROR", str(error))
            if not candidates and not errors:
                yield input_error(path, "INPUT_ERROR", "Directory contains no SVG inputs")
        for candidate in candidates:
            try:
                resolved = candidate.resolve()
            except (OSError, RuntimeError) as error:
                yield input_error(candidate, "INPUT_ERROR", str(error))
                continue
            if resolved not in seen:
                seen.add(resolved)
                yield audit_svg(candidate)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", metavar="PATH", nargs="+", type=Path, help="SVG files or directories scanned recursively")
    parser.add_argument("--json-out", metavar="PATH", help="Write a JSON report to a file or '-' for stdout")
    args = parser.parse_args(argv)
    reports = list(audit_inputs(args.paths))
    summary = summarize_reports(reports)
    output = sys.stderr if args.json_out == "-" else sys.stdout
    counts = summary["counts"]
    print(f"Audited {summary['files']} input(s): {counts['errors']} error(s), {counts['warnings']} warning(s)", file=output)
    for rule, hits in counts["by_rule"].items():
        print(f"  {rule}: {hits:4d} issue(s), coverage {summary['coverage'][rule]['status']}", file=output)
    if args.json_out:
        payload = {"summary": summary, "reports": reports}
        if args.json_out == "-":
            json.dump(payload, sys.stdout, indent=2, allow_nan=False)
            print()
        else:
            destination = Path(args.json_out)
            try:
                if any(destination.resolve() == Path(report["path"]).resolve() for report in reports):
                    raise OSError("JSON output would overwrite an audit input")
                with destination.open("w", encoding="utf-8") as stream:
                    json.dump(payload, stream, indent=2, allow_nan=False)
                    stream.write("\n")
            except (OSError, RuntimeError) as error:
                print(f"Cannot write JSON report: {error}", file=sys.stderr)
                return 2
    if any(report["failure"] and report["failure"]["code"] == "AUDIT_LIMIT" for report in reports):
        return 2
    return int(counts["errors"] > 0)


if __name__ == "__main__":
    sys.exit(main())
