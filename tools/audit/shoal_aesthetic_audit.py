#!/usr/bin/env python3
"""Audit the observable geometry of Merman SVGs without a browser.

Distances are in root SVG user units. Geometry follows shaft centerlines and the
Merman paint declarations recognized below. Coverage counts observations per check
and records the missing evidence for skipped observations.
"""

import argparse
from bisect import bisect_right
from collections import Counter, defaultdict
from dataclasses import dataclass, field
from itertools import combinations, pairwise
import json
import math
import os
from pathlib import Path
import re
import sys
from xml.etree import ElementTree as ET

if __package__:
    from . import shoal_svg_geometry as geo
else:
    import shoal_svg_geometry as geo


CHECKS = {
    "A00": ("svg_input",),
    "A01": ("track_spacing",),
    "A02": ("corner_grammar",),
    "A03": ("label_overlap", "label_on_node_text", "edge_through_label"),
    "A04": ("backtrack", "self_intersection", "hairpin"),
    "A05": ("edge_through_node", "container_title"),
    "A06": ("labeled_loop_length", "loop_corner_clearance"),
    "A07": ("stadium_proportion", "stadium_height", "junction_size"),
    "A08": ("inline_style", "paint_attributes", "thick_markers"),
    "A09": ("node_shadow",),
    "A10": ("hatch_bounds", "outline_closure", "mechanical_body"),
    "A11": ("transparent_label_contract", "surface_color"),
    "A12": ("entry_rank", "nested_returns", "architecture_chain", "size_continuity"),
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
SHAPES = {"path", "rect", "circle", "ellipse", "polygon", "polyline"}
EDGE_CLASSES = {"flowchart-link", "relation", "relationship", "relationshipLine", "transition", "edge", "c4-rel"}
CASING = {"edge-casing", "c4-relation-outline"}
MARKER_ATTRIBUTES = ("marker-start", "marker-mid", "marker-end")
MARKER_OWNER = "data-merman-marker-for"
THEME_PLATE = "merman-edge-label-background"
THEME_DEPTH = "data-merman-theme-depth"
LABEL_GROUPS = {"edgeLabel", "edgeTerminals", "relationshipLabelBox"}
NODES = {"node", "rough-node", "architecture-junction", "architecture-service"}
DEFINITION_TAGS = {"defs", "clipPath", "mask", "marker", "pattern", "symbol", "filter", "style"}
LOCAL_URL = re.compile(r'''url\(\s*(['"]?)#([^\s'"()]+)\1\s*\)''', re.I)
LENGTH = re.compile(f"({geo.NUMBER.pattern})(?:px)?$", re.I)
HEX_PAINT = re.compile(r"#[0-9a-f]{3,8}$", re.I)
COLOR_FUNCTION = re.compile(r"(?:rgb|hsl)a?\((.*)\)$", re.I | re.S)
INHERITED_PAINT = {
    "fill": "black", "fill-opacity": "1", "fill-rule": "nonzero", "stroke": "none",
    "stroke-width": "1", "stroke-opacity": "1", "visibility": "visible",
    "stroke-dasharray": "none", "marker-start": "none", "marker-mid": "none", "marker-end": "none",
}
STYLE_PROPERTIES = frozenset(INHERITED_PAINT) | {
    "opacity", "display", "clip-path", "clip-rule", "mask", "vector-effect", "filter",
    "background", "background-color", "transform",
}

# Only read the paint declarations on selectors used by the SVG emitters. Text
# sizing, CSS layouts, selectors from user styles, and browser cascade are outside
# this projection. Inline declarations and presentation attributes are read below.
RENDERER_SELECTORS = {
    ".edge-thickness-normal", ".edge-thickness-thick", ".edge-thickness-invisible",
    ".edge-pattern-solid", ".edge-pattern-dashed", ".edge-pattern-dotted",
    ".flowchart-link.edge-thickness-thick", ".edgePaths .path", ".relationship-include", ".relationship-extend",
    ".edgeLabel", ".edgeLabel p", ".edgeLabel rect", ".edgeLabel .label", ".edgeLabel .label rect",
    ".edgeLabel .label span", '.edgeLabel[data-look="neo"]', '.edgeLabel[data-look="neo"] p',
    '.edgeLabel[data-look="neo"] rect', ".labelBkg", '[data-look="neo"].labelBkg',
    ".relationshipLabelBox", ".relationshipLabelBox rect", ".relationshipLabel", ".labelBkg p",
    ".edgeLabel.usecase-panel-caption", ".usecase-panel-caption .labelBkg", ".usecase-panel-caption .edgeLabel",
    ".edgeLabel.usecase-panel-caption p", ".usecase-panel-caption p",
    ".node rect", ".node .outer-path", ".node polygon", ".node circle", ".node ellipse",
    '.node path', '[data-look="neo"].node rect', ".c4-shape rect", ".node-bkg",
} | {f".{name}" for name in EDGE_CLASSES | CASING}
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
    value = value.strip().lower()
    if value in ("none", "transparent"):
        return 0.0
    if HEX_PAINT.fullmatch(value):
        if len(value) in (4, 7):
            return 1.0
        if len(value) == 5:
            return int(value[-1], 16) / 15
        if len(value) == 9:
            return int(value[-2:], 16) / 255
    if match := COLOR_FUNCTION.fullmatch(value):
        body = match[1]
        if ";" in body:
            return None
        if "/" in body:
            return opacity(body.rsplit("/", 1)[1])
        parts = body.split(",")
        return opacity(parts[3]) if len(parts) == 4 else 1.0
    if re.fullmatch(r"[a-z]+", value) and value not in {"currentcolor", "inherit", "initial", "unset", "revert"}:
        return 1.0
    return None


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
            key, value = key.strip().lower(), value.strip()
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


class RendererPaint:
    def __init__(self, root, elements, work):
        self.work = work
        self.rules = defaultdict(list)
        root_id = root.get("id", "")
        order = 0
        for element in elements:
            if local_name(element) != "style" or not is_svg(element):
                continue
            text = re.sub(r"/\*.*?\*/", "", element.text or "", flags=re.S)
            for match in re.finditer(r"(?:^|[{}])([^{}]+)\{([^{}]*)", text):
                work.charge()
                selector, body = match.groups()
                declarations, _ = style_declarations(body)
                declarations = {k: v for k, v in declarations.items() if k in STYLE_PROPERTIES}
                if not declarations:
                    continue
                for form in selector.split(","):
                    form = form.strip()
                    scoped = bool(root_id and form.startswith(f"#{root_id} "))
                    if scoped:
                        form = form[len(root_id) + 2:].strip()
                    form = re.sub(r'\[data-look=(\w+)\]', r'[data-look="\1"]', form)
                    if form not in RENDERER_SELECTORS:
                        continue
                    parts = [SELECTOR_PART.findall(part) for part in form.split()]
                    specificity = sum(bool(look or token) for look, token, tag in sum(parts, []))
                    tag_count = sum(bool(tag) for look, token, tag in sum(parts, []))
                    last = parts[-1][-1]
                    index = "." + last[1] if last[1] else last[2] or "*"
                    self.rules[index].append(((int(scoped), specificity, tag_count, order), parts, declarations))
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

        for key in (tag, "*", *sorted("." + name for name in classes)):
            for rank, parts, declarations in self.rules.get(key, ()):
                self.work.charge()
                if not matches(parts[-1], element):
                    continue
                lineage = iter(reversed(ancestors))
                if not all(any(matches(part, ancestor) for ancestor in lineage) for part in reversed(parts[:-1])):
                    continue
                for prop, (value, important) in declarations.items():
                    priority = important, 0, *rank
                    if prop not in winners or priority > winners[prop][0]:
                        winners[prop] = priority, value
        for prop, (value, important) in inline.items():
            if prop in STYLE_PROPERTIES and (important or not winners.get(prop, ((False,), ""))[0][0]):
                winners[prop] = (important, 1, 0, 0, 0, 0), value
        return {key: value for key, (_, value) in winners.items()}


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
    geometry_gap: str | None
    label: "Label | None" = None
    node: "Node | None" = None
    in_node_label: bool = False

    @property
    def tag(self):
        return local_name(self.element)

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

    def polygon(self, inset=0):
        left, top, right, bottom = self.box
        a, b, c, d, _, _ = self.matrix
        area = abs(a * d - b * c)
        if area == 0:
            return ()
        dx, dy = inset * math.hypot(c, d) / area, inset * math.hypot(a, b) / area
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


@dataclass(eq=False)
class Edge:
    item: Item
    subpaths: list
    chains: list
    width: float | None
    dash_gap: float | None
    endpoints: tuple[str, str] | None
    box: geo.Box


def rect_box(element):
    x, y, width, height = (length(element.get(attr, "0")) for attr in ("x", "y", "width", "height"))
    if None in (x, y, width, height):
        raise geo.GeometryError("Rectangle uses unresolved SVG dimensions")
    return (x, y, x + width, y + height) if width > 0 and height > 0 else None


def shape_paths(element, matrix, work):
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
        rx, ry = (length(element.get(attr, element.get(other, "0")))
                  for attr, other in (("rx", "ry"), ("ry", "rx")))
        if rx is None or ry is None:
            raise geo.GeometryError("Rectangle uses an unresolved corner radius")
        rx, ry = min(rx, (right - x) / 2), min(ry, (bottom - y) / 2)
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


class Scene:
    def __init__(self, root, report):
        self.root = root
        self.report = report
        self.work = geo.Work()
        self.inline = {}
        self.ids = defaultdict(list)
        self.clips = {}
        self.shapes = {}
        self.edges = []
        self.missed_edges = []
        self.marker_owners = {}
        self.marker_carriers = []
        self.labels = []
        self.label_plates = []
        self.nodes = []
        self.shadows = []
        self.has_node_depth = False
        self.has_titles = False
        elements = []
        stack = [(root, False)]
        while stack:
            element, marker = stack.pop()
            elements.append(element)
            marker = marker or (is_svg(element) and local_name(element) == "marker")
            self.read_attributes(element, marker)
            stack.extend((child, marker) for child in reversed(element))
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

    def clip_shapes(self, target, matrix):
        fills = []
        stack = [(target, matrix, "nonzero", "visible")]
        while stack:
            element, parent_matrix, rule, visibility = stack.pop()
            self.work.charge()
            tag = local_name(element)
            style = self.styles.values(element, (), self.inline.get(element, {}))
            if tag in {"title", "desc"} or style.get("display") == "none":
                continue
            if (style.get("clip-path", "none") != "none" or style.get("mask", "none") != "none"
                    or "transform" in self.inline.get(element, {})):
                raise geo.GeometryError("Clip content has a nested clip, mask or CSS transform")
            transform = geo.compose(parent_matrix, geo.parse_transform(element.get("transform", "")))
            rule = style.get("clip-rule", rule)
            visibility = style.get("visibility", visibility)
            if tag in {"clipPath", "g"} and is_svg(element):
                stack.extend((child, transform, rule, visibility) for child in reversed(element))
            elif tag in SHAPES and is_svg(element) and rule in {"evenodd", "nonzero"}:
                if visibility == "visible":
                    fills.append(geo.Fill(shape_paths(element, transform, self.work), rule))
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
            local = self.styles.values(element, ancestors, inline)
            if local.get("display", "").lower() == "none":
                continue
            inherited = parent.paint if parent else INHERITED_PAINT
            paint = {name: local.get(name, value) for name, value in inherited.items()}
            factor = opacity(local.get("opacity", "1"))
            alpha = known_product(parent.opacity if parent else 1, factor)
            matrix = parent.matrix if parent else geo.IDENTITY
            geometry_gap = parent.geometry_gap if parent else None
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
                    elif local.get("mask", "none") != "none":
                        geometry_gap = "SVG masking requires rendered paint"
                    elif (clip_ref := local.get("clip-path", "none")) != "none":
                        try:
                            clips += (self.clip(clip_ref, matrix),)
                        except geo.GeometryError as error:
                            geometry_gap = str(error)
            order += 1
            item = Item(element, order, parent, ancestors, matrix, paint, local, alpha, factor, clips, geometry_gap)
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
        if item.visible and not item.label and (role == "node" or (tag == "g" and classes & NODES)):
            item.node = Node(item, container=bool(classes & {"cluster", "composite"}))
            item.in_node_label = False
            self.nodes.append(item.node)
        if not item.visible:
            return
        if tag == "rect" and THEME_PLATE in classes:
            self.label_plates.append(item)
        if classes & {"cluster-label", "architecture-group-label"} or element.get("data-merman-title-struck"):
            self.has_titles = True
        owner_id = element.get(MARKER_OWNER)
        if owner_id is None and tag in {"path", "line", "polyline"} and is_edge(element):
            self.read_edge(item)
        elif tag == "path" and (
            owner_id is not None
            or (element.get("aria-hidden") == "true" and element.get("fill") == element.get("stroke") == "none")
        ):
            # The shared cutout writer emits this path shape for unlinked markers as well.
            if references := marker_references(item):
                self.marker_carriers.append((owner_id, references))
        if item.label:
            self.read_label(item)
        elif item.node:
            self.read_node_part(item)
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
            if item.geometry_gap or stroke is None or item.tag != "path":
                self.missed_edges.append(item.geometry_gap or "Edge shaft uses unresolved paint or path geometry")
                return
            subpaths = [path for path in geo.parse_path(element.get("d", ""), item.matrix, self.work) if path]
            paths = geo.polylines(subpaths)
            chains = geo.visible_chains(paths, item.clips, self.work)
            if not chains:
                if item.clips and any(math.dist(a, b) > geo.EPSILON for path in paths for a, b in pairwise(path)):
                    code, reason = "FULLY_CLIPPED_EDGE", "Edge shaft is entirely clipped"
                else:
                    code, reason = "DEGENERATE_EDGE", "Edge path has no drawable shaft length"
                self.report.add("A00", code, reason, item.name)
                self.missed_edges.append(reason)
                return
            endpoints = element.get("data-source"), element.get("data-target")
            scale = max_linear_scale(item.matrix)
            if item.local.get("vector-effect", "none") != "none":
                width = None
                scale = 1
            animated = item.classes & {"edge-animation-slow", "edge-animation-fast"}
            gap = dash_gap(item.paint["stroke-dasharray"], scale) if not animated and not element.get("pathLength") else None
            box = geo.bounds(p for chain in chains for p in chain)
            self.edges.append(Edge(item, subpaths, chains, width, gap, endpoints if all(endpoints) else None, box))
        except geo.GeometryError as error:
            self.report.add("A00", "INVALID_EDGE_GEOMETRY", str(error), item.name)
            self.missed_edges.append("Invalid SVG edge geometry")

    def check_marker_carriers(self):
        for owner_id, references in self.marker_carriers:
            targets = self.ids.get(owner_id, ())
            owner = self.marker_owners.get(targets[0]) if len(targets) == 1 else None
            if owner is None:
                self.report.skip("thick_markers", "Standalone marker shaft DOM id is missing or unresolved",
                                 len(references))
                continue
            item, width = owner
            self.check_markers(item, width, references, shaft_id=owner_id)

    def check_markers(self, item, width, references, *, shaft_id=None):
        for reference in references:
            identifier = url_id(reference)
            targets = self.ids.get(identifier, ())
            if identifier is None or len(targets) != 1 or local_name(targets[0]) != "marker":
                self.report.skip("thick_markers", "Marker reference cannot be resolved")
                continue
            marker = targets[0]
            if marker.get("markerUnits") != "userSpaceOnUse" or width is not None and width < 5:
                continue
            marker_width = length(marker.get("markerWidth", "3"))
            if marker_width is None or width is None or item.local.get("vector-effect", "none") != "none":
                self.report.skip("thick_markers", "Marker size or stroke width needs a computed viewport")
                continue
            self.report.measured("thick_markers")
            ratio = marker_width / width
            if not 1.35 <= ratio <= 6.0:
                self.report.add("A08", "MARKER_WIDTH_RATIO", "Marker width / stroke width is outside [1.35, 6.0]",
                                shaft_id or item.name, identifier, ratio=round(ratio, 3),
                                marker_width=marker_width, stroke_width=width)

    def read_label(self, item):
        label = item.label
        if item.tag in {"text", "foreignObject"} and has_text(item.element):
            label.text = True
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
        if classes & {"composite", "cluster"}:
            node.container = True
        if "merman-rough-backing" in classes:
            node.backing.append(item)
        if item.tag == "path":
            if ("merman-rough-hachure" in classes or
                    (item.paint["fill"] == "none" and item.paint["stroke-dasharray"] in {"0 0", "0,0"}
                     and "stroke-opacity" in self.inline.get(item.element, {}))):
                node.hatches.append(item)
            if classes & {"er-hand-drawn-outline", "merman-rough-outline"}:
                node.outlines.append(item)
        node.bodies.append(item)

    def shape(self, item):
        if item not in self.shapes:
            if item.geometry_gap:
                return None
            try:
                paths = shape_paths(item.element, item.matrix, self.work)
                self.shapes[item] = geo.Fill(paths, item.paint["fill-rule"])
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


def dash_gap(value, scale):
    """Upper bound on the visible-space length of a single off interval."""
    if value.strip() == "none":
        return 0.0
    parts = [length(part) for part in re.split(r"[\s,]+", value.strip()) if part]
    if any(part is None or part < 0 for part in parts):
        return None
    if len(parts) % 2:
        parts *= 2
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
    min_offset: float = field(init=False)
    max_offset: float = field(init=False)

    def __post_init__(self):
        self.min_offset = min(self.offsets)
        self.max_offset = max(self.offsets)

    def offset_at(self, coordinate):
        i = max(0, min(len(self.positions) - 2, bisect_right(self.positions, coordinate) - 1))
        t = (coordinate - self.positions[i]) / (self.positions[i + 1] - self.positions[i])
        return self.offsets[i] + (self.offsets[i + 1] - self.offsets[i]) * t


def axis_tracks(edge, axis):
    matrix = edge.item.matrix
    width = edge.width * math.hypot(matrix[axis ^ 1], matrix[(axis ^ 1) + 2])
    for chain in edge.chains:
        run = []
        direction = 0
        for a, b in pairwise(chain):
            dx, dy = b[axis] - a[axis], b[axis ^ 1] - a[axis ^ 1]
            heading = (1 if dx > 0 else -1) if abs(dx) > geo.EPSILON and abs(dy) <= 0.053 * abs(dx) else 0
            if heading != direction and run:
                yield run, width
                run = []
            if heading:
                if not run:
                    run = [a]
                run.append(b)
            direction = heading
        if run:
            yield run, width


def track_exclusions(a, b, has_nodes):
    first, second = a.edge, b.edge
    terminals = []
    if first.endpoints and second.endpoints:
        shared = set(first.endpoints) & set(second.endpoints)
        for edge in (first, second):
            terminals.extend(p for name, p in zip(edge.endpoints, draw_endpoints(edge)) if name in shared)
    elif has_nodes:
        # An SVG without endpoint identities can still witness a violation away from both terminal zones.
        terminals = [p for edge in (first, second) for p in draw_endpoints(edge)]
    for point in terminals:
        coordinate, offset = point[a.axis], point[a.axis ^ 1]
        distance = min(max(track.min_offset - offset, offset - track.max_offset, 0) for track in (a, b))
        if distance < 18:
            radius = math.sqrt(18 ** 2 - distance ** 2)
            yield coordinate - radius, coordinate + radius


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

    names = Counter(edge.item.name for edge in eligible)

    def track_name(item):
        name = item.name
        if names[name] == 1 and len(name) <= MAX_DIAGNOSTIC_CHARS:
            return name
        suffix = f" [{item.order}]"
        if dom_id := item.element.get("id"):
            suffix += f" ({diagnostic_text(dom_id, 64)})"
        return diagnostic_text(name, MAX_DIAGNOSTIC_CHARS - len(suffix)) + suffix

    for axis in (0, 1):
        tracks = []
        for edge in eligible:
            for run, width in axis_tracks(edge, axis):
                if abs(run[-1][axis] - run[0][axis]) < 12:
                    continue
                if run[-1][axis] < run[0][axis]:
                    run.reverse()
                tracks.append(Track(edge, axis, tuple(p[axis] for p in run), tuple(p[axis ^ 1] for p in run), width))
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
                for left, right in track_exclusions(a, b, bool(scene.nodes)):
                    spans = [piece for lo, hi in spans for piece in ((lo, min(left, hi)), (max(lo, right), hi))
                             if piece[1] - piece[0] >= 12]
                witness = max(spans, key=lambda span: span[1] - span[0], default=(0, 0))
                overlap = witness[1] - witness[0]
                if overlap >= 12:
                    midpoint = sum(witness) / 2
                    gap = abs(a.offset_at(midpoint) - b.offset_at(midpoint))
                    elements = sorted((track_name(first), track_name(second)))
                    report.add("A01", "PARALLEL_TRACKS", "Parallel shafts have insufficient centerline separation",
                               *elements, gap=round(gap, 3), required_gap=round(required, 3), overlap=round(overlap, 3))
                    found.add(pair)
    if len(tested) > 1:
        report.measured("track_spacing", len(tested))
        if scene.nodes and any(not edge.endpoints for edge in tested):
            report.skip("track_spacing", "Endpoint identities unavailable; only track interiors were compared")


def cosine(a, b):
    length_product = math.hypot(*a) * math.hypot(*b)
    return geo.dot(a, b) / length_product if length_product > geo.EPSILON else 1.0


def fully_visible(points, clips, work):
    if not clips:
        return True
    return all(sum(math.dist(x, y) for x, y in geo.line_in_region(a, b, region, work))
               >= math.dist(a, b) - geo.EPSILON for a, b in pairwise(points) for region in clips)


def check_corners(scene):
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
            if min(arm_a, arm_b) > 14 and fully_visible(curve.points, edge.item.clips, scene.work):
                rounded.add(edge.item.name)
    if sharp and rounded:
        scene.report.add("A02", "MIXED_CORNERS", "Sharp right angles coexist with rounded arms over 14 units",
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


def self_intersects(edge, work):
    segments = [(geo.bounds((a, b)), chain, i, a, b)
                for chain, points in enumerate(edge.chains) for i, (a, b) in enumerate(pairwise(points))]
    segments.sort(key=lambda segment: segment[0][0])
    endpoints = draw_endpoints(edge)
    for i, (box, chain, index, a, b) in enumerate(segments):
        for j in range(i + 1, len(segments)):
            work.charge()
            other, other_chain, other_index, c, d = segments[j]
            if other[0] > box[2]:
                break
            if (chain == other_chain and abs(index - other_index) <= 1) or not geo.boxes_touch(box, other):
                continue
            hit = geo.line_intersection(a, b, c, d)
            if hit is not None and not any(math.dist(geo.lerp(a, b, hit[0]), p) < geo.EPSILON for p in endpoints):
                return True
    return False


def check_route_shape(scene):
    report = scene.report
    for edge in scene.edges:
        if len(edge.subpaths) > 1:
            for check in ("backtrack", "hairpin", "self_intersection"):
                report.skip(check, "Compound shaft may contain independent paint strokes")
        elif not edge.endpoints:
            report.skip("self_intersection", "Edge endpoints do not identify non-self-loop routes")
        elif edge.endpoints[0] != edge.endpoints[1]:
            report.measured("self_intersection")
            if self_intersects(edge, scene.work):
                report.add("A04", "SELF_INTERSECTION", "A non-loop shaft intersects itself", edge.item.name)
        report.measured("backtrack")
        report.measured("hairpin")
        if any(min(math.dist(a, b), math.dist(b, c)) > 0.5
               and cosine(geo.difference(b, a), geo.difference(c, b)) <= math.cos(math.radians(170))
               for chain in edge.chains for a, b, c in zip(chain, chain[1:], chain[2:])):
            report.add("A04", "BACKTRACK", "Adjacent visible shaft segments turn back by at least 170 degrees", edge.item.name)
        for chain in edge.chains:
            if (width := find_hairpin(chain, scene.work)) is not None:
                report.add("A04", "HAIRPIN", "A tight U-turn has opposing arms less than 10 units apart",
                           edge.item.name, width=round(width, 3))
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
    if (len(region) != 1 or not region[0].evenodd or len(region[0].contours) != 2
            or not all(clip_is_rectangular(contour) for contour in region[0].contours)):
        return None
    outer, inner = (geo.bounds(contour) for contour in region[0].contours)
    left, top, right, bottom = inner
    x, y = geo.transform_point(label.item.matrix, (0, 0))
    if not (outer[0] < left < x < right < outer[2] and outer[1] < top < y < bottom < outer[3]):
        return None
    # The host shaft's cutout cannot independently verify its own label coverage.
    box = left + 2, top + 2, right - 2, bottom - 2
    return Footprint(box) if box[0] < box[2] and box[1] < box[3] else None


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
    stack = [(child, foreign_object.ancestors + (foreign_object.element,)) for child in foreign_object.element]
    while stack:
        element, ancestors = stack.pop()
        if not element.tag.startswith(f"{{{XHTML}}}") and "}" in element.tag:
            continue
        local = scene.styles.values(element, ancestors, scene.inline.get(element, {}))
        if local.get("display") == "none" or local.get("visibility") == "hidden":
            continue
        for prop in ("background", "background-color"):
            if prop in local and paint_alpha(local[prop]) in (None, 1.0) and opacity(local.get("opacity", "1")) != 0:
                return True
        stack.extend((child, ancestors + (element,)) for child in element)
    return False


def exposed_length(edge, fills, work, covers=()):
    longest = 0.0
    for chain in geo.visible_chains(edge.chains, (fills,), work):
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
    if report.diagram == "c4":
        owners = defaultdict(list)
        for edge in scene.edges:
            owners[edge.item.element.get("data-id")].append(edge)
        for label in labels:
            edges = owners.get(label.owner, ()) if label.owner else ()
            if not label.boxes and not label.uncertain_box and len(edges) == 1:
                if box := c4_clip_box(label, edges[0]):
                    label.boxes.append(box)
                    label.clip_proxy = True
    # Flowchart emits theme backplates beside its label groups. State and usecase
    # can emit them inside an outer label group, before the actual text group.
    plates = [(plate, scene.shape(plate)) for plate in scene.label_plates]
    plates = [(plate, shape) for plate, shape in plates if shape and shape.box and not plate.clips]
    polygons = [[box.polygon() for box in label.boxes] for label in labels]
    for i, j in combinations(range(len(labels)), 2):
        work.charge()
        first, second = labels[i], labels[j]
        if not first.boxes or not second.boxes or first.uncertain_box or second.uncertain_box:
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
            if node.text_boxes:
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


def body_shapes(scene, node):
    """Select the backing or principal body, omitting badges and internal decorations."""
    if node.backing:
        return [(item, scene.shape(item)) for item in node.backing]
    candidates = [(item, scene.shape(item)) for item in node.bodies
                  if (item is node.item or item.parent is node.item or item.classes & {"label-container", "outer-path"}
                      or item.parent.parent is node.item)]
    candidates = [(item, shape) for item, shape in candidates if shape and shape.box]
    if not candidates:
        return []
    primary = [entry for entry in candidates if entry[0].classes & {"label-container", "outer-path"}]
    opaque = [entry for entry in (primary or candidates) if paint_alpha(entry[0].paint["fill"]) not in (0, None)]
    return [max(opaque or primary or candidates, key=lambda entry: box_area(entry[1].box))]


def box_area(box):
    return (box[2] - box[0]) * (box[3] - box[1])


def check_node_crossings(scene, bodies):
    report, work = scene.report, scene.work
    if scene.has_titles and (scene.edges or scene.missed_edges):
        report.skip("container_title", "Container traversal and title exceptions need layout context")
    for node, parts in bodies.items():
        if not scene.edges:
            break
        fills = [shape for item, shape in parts if shape and shape.box and not item.clips and
                 known_product(paint_alpha(item.paint["fill"]), opacity(item.paint["fill-opacity"]), item.opacity) == 1]
        if not fills:
            report.skip("edge_through_node", "Node lacks a verifiable solid body contour")
            continue
        outline = geo.union_bounds(fill.box for fill in fills)
        for edge in scene.edges:
            work.charge()
            if not geo.boxes_touch(edge.box, outline):
                continue
            if not edge.endpoints:
                report.skip("edge_through_node", "Edge endpoints do not identify non-host nodes")
                continue
            ids = {node.item.element.get(attr) for attr in ("data-id", "id")} - {None}
            if not ids:
                report.skip("edge_through_node", "Node identity is unavailable")
                continue
            if ids.intersection(edge.endpoints):
                continue
            exposure = exposed_length(edge, fills, work)
            if exposure > geo.FLATNESS and (edge.dash_gap is None or 0 < exposure <= edge.dash_gap):
                report.skip("edge_through_node", "Dash phase can hide the crossing")
                continue
            report.measured("edge_through_node")
            if exposure > geo.FLATNESS:
                report.add("A05", "EDGE_THROUGH_NODE", "Shaft enters the contour of a non-endpoint solid node",
                           edge.item.name, node.item.name, exposed_length=round(exposure, 3))


def check_loops(scene):
    labeled = {label.owner for label in scene.labels if label.text and label.owner}
    for edge in scene.edges:
        if edge.item.element.get("data-id") not in labeled:
            continue
        if not edge.endpoints:
            scene.report.skip("labeled_loop_length", "Labeled edge has no source and target identities")
            scene.report.skip("loop_corner_clearance", "Loop span and corner-clearance policy need layout context")
            continue
        if edge.endpoints[0] != edge.endpoints[1]:
            continue
        scene.report.skip("loop_corner_clearance", "Loop span and corner-clearance policy need layout context")
        total = sum(math.dist(a, b) for chain in edge.chains for a, b in pairwise(chain))
        if total >= 16 and (len(edge.subpaths) > 1 or edge.dash_gap != 0):
            scene.report.skip("labeled_loop_length", "Overlapping strokes or dashes make visible length ambiguous")
            continue
        scene.report.measured("labeled_loop_length")
        if total < 16:
            scene.report.add("A06", "SHORT_LABELED_LOOP", "Labeled loop has less than 16 units of visible shaft",
                             edge.item.name, visible_length=round(total, 3))


def check_sizes(scene, bodies):
    report = scene.report
    for node, parts in bodies.items():
        item = node.item
        junction = "architecture-junction" in item.classes
        stadium = "stadium" in item.classes or item.element.get("data-shape") == "stadium"
        if not (junction or stadium):
            continue
        check = "junction_size" if junction else "stadium_proportion"
        if len(parts) != 1 or not parts[0][1] or not parts[0][1].box or parts[0][0].clips:
            report.skip(check, "Shape extent is unavailable")
            if stadium:
                report.skip("stadium_height", "Shape extent is unavailable")
            continue
        shape_item, _ = parts[0]
        local = shape_paths(shape_item.element, geo.IDENTITY, scene.work)
        left, top, right, bottom = geo.bounds(p for contour in local for p in contour)
        width = (right - left) * math.hypot(*shape_item.matrix[:2])
        height = (bottom - top) * math.hypot(*shape_item.matrix[2:4])
        report.measured(check)
        if junction and (min(width, height) > 14 + geo.EPSILON or max(width, height) > 56 + geo.EPSILON):
            report.add("A07", "OVERSIZED_JUNCTION", "Architecture junction exceeds its short or long axis limit",
                       item.name, width=round(width, 3), height=round(height, 3))
        if stadium and width + geo.EPSILON < height:
            report.add("A07", "STADIUM_PROPORTION", "Stadium is taller than it is wide",
                       item.name, width=round(width, 3), height=round(height, 3))
        if stadium and height <= 84:
            report.measured("stadium_height")
        elif stadium:
            report.skip("stadium_height", "Stadium's natural layout height is unavailable")
    if bodies and not any(node.item.element.get("data-shape") or "stadium" in node.item.classes for node in bodies):
        for check in ("stadium_proportion", "stadium_height"):
            report.skip(check, "SVG does not retain stadium shape identities")


def check_shadows(scene, bodies):
    # The depth emitters reserve this material for card/shape surfaces. State
    # pseudostates emit glyphs without a label group and actors use a glyph layer.
    bodies = {node: parts for node, parts in bodies.items()
              if not node.item.classes & {"usecase-actor", "statediagram-note"}
              and (scene.report.diagram != "stateDiagram" or node.has_label)}
    with_shadow = {node for node in bodies if "drop-shadow(" in node.item.local.get("filter", "")}
    extents = {node: geo.union_bounds(shape.box for _, shape in parts if shape and shape.box)
               for node, parts in bodies.items() if any(shape and shape.box for _, shape in parts)}
    unmatched = False
    has_visible_silhouette = False
    for item in scene.shadows:
        alpha = known_product(paint_alpha(item.paint["fill"]), opacity(item.paint["fill-opacity"]), item.opacity)
        if alpha == 0:
            continue
        if alpha is None or item.clips or not (shape := scene.shape(item)) or not shape.box:
            unmatched = True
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
            if (abs(width - (x1 - x0)) <= 2 and abs(height - (y1 - y0)) <= 2
                    and x0 <= (box[0] + box[2]) / 2 <= x1 and y0 <= (box[1] + box[3]) / 2 <= y1):
                matches.append(node)
        if len(matches) == 1:
            with_shadow.add(matches[0])
        else:
            unmatched = True
    if scene.has_node_depth and not has_visible_silhouette:
        scene.report.skip("node_shadow", "Declared node depth has no verifiable visible silhouette")
        if not with_shadow:
            return
    if not with_shadow and not unmatched:
        return
    for node in bodies:
        if node in with_shadow:
            scene.report.measured("node_shadow")
        elif unmatched or node not in extents:
            scene.report.skip("node_shadow", "Depth silhouettes cannot all be associated with primary nodes")
        else:
            scene.report.measured("node_shadow")
            scene.report.add("A09", "MISSING_NODE_SHADOW", "Primary shape lacks the depth silhouette used by its peers",
                             node.item.name)


def check_hand_drawn(scene, bodies):
    report, work = scene.report, scene.work
    for node, parts in bodies.items():
        if node.hatches:
            check_hatches(scene, node)
        for item in node.outlines:
            if item.geometry_gap or item.clips:
                report.skip("outline_closure", "Closed outline cannot be verified after clipping")
                continue
            paths = shape_paths(item.element, item.matrix, work)
            if len(paths) != 1 or not paths[0]:
                report.skip("outline_closure", "Closed outline has multiple stroke subpaths")
                continue
            report.measured("outline_closure")
            gap = math.dist(paths[0][0], paths[0][-1])
            if gap > 2:
                report.add("A10", "OPEN_ROUGH_OUTLINE", "Closed hand-drawn outline has a gap over 2 units",
                           node.item.name, gap=round(gap, 3))
        if node.item.element.get("data-look") != "handDrawn" and "rough-node" not in node.item.classes:
            continue
        if not node.outlines:
            report.skip("outline_closure", "SVG does not identify the closed outline stroke")
        if not parts:
            report.skip("mechanical_body", "Primary hand-drawn body is unavailable")
            continue
        report.measured("mechanical_body")
        if (len(parts) == 1 and parts[0][0].tag == "rect" and
                not any(item.tag == "path" and item not in node.hatches for item in node.bodies)):
            report.add("A10", "MECHANICAL_HAND_DRAWN_RECT", "Hand-drawn node has only a mechanical rectangle body",
                       node.item.name, severity="warning")


def check_hatches(scene, node):
    report, work = scene.report, scene.work
    backing = [scene.shape(item) for item in node.backing]
    if not backing or any(not shape or not shape.box for shape in backing):
        report.skip("hatch_bounds", "Hatch strokes have no verifiable backing geometry")
        return
    left, top, right, bottom = geo.union_bounds(shape.box for shape in backing)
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
        if chains:
            x0, y0, x1, y1 = geo.bounds(p for chain in chains for p in chain)
            overflow = max(overflow, left - x0, top - y0, x1 - right, y1 - bottom)
    if overflow > 2 + geo.FLATNESS:
        report.add("A10", "HATCH_OUTSIDE_BACKING", "Visible hatch extends beyond the combined backing bounds",
                   node.item.name, severity="warning", overflow=round(overflow, 3))


def check_unavailable(scene):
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
        report.skip("transparent_label_contract", "Dark theme, backdrop and resolved label contrast need render context")
        report.skip("surface_color", "Default versus explicit label paint needs theme provenance")
    if scene.edges or scene.missed_edges:
        report.skip("entry_rank", "Declaration order, cycle breaking and rank need the graph model")
        report.skip("nested_returns", "Layout does not identify nested feedback routes in SVG")
        if report.diagram == "architecture":
            report.skip("architecture_chain", "Declared port sides and chain membership need the graph model")
        report.skip("size_continuity", "Continuity needs a paired N and N+1 layout")


def run_checks(scene):
    check_tracks(scene)
    check_corners(scene)
    check_labels(scene)
    check_route_shape(scene)
    bodies = {node: body_shapes(scene, node) for node in scene.nodes if not node.container}
    check_node_crossings(scene, bodies)
    check_loops(scene)
    check_sizes(scene, bodies)
    check_shadows(scene, bodies)
    check_hand_drawn(scene, bodies)
    check_unavailable(scene)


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


def visible_shafts_in_view_box(scene, view_box):
    x, y, width, height = view_box
    right, bottom = x + width, y + height
    box = x, y, right, bottom
    viewport = ((geo.Fill((geo.rectangle(box),)),),)
    count = 0
    for edge in scene.edges:
        left, top, edge_right, edge_bottom = edge.box
        if x <= left and y <= top and edge_right <= right and edge_bottom <= bottom:
            count += 1
        elif geo.boxes_touch(edge.box, box) and geo.visible_chains(edge.chains, viewport, scene.work):
            count += 1
    return count


def audit_tree(path, root, *, view_box=None, check_geometry=True):
    """Audit a parsed SVG, requiring a visible shaft if a matrix viewBox is supplied."""
    report = Report(path)
    report.diagram = root.get("aria-roledescription")
    report.measured("svg_input")
    try:
        scene = Scene(root, report)
        report.visible_shafts = len(scene.edges) if view_box is None else visible_shafts_in_view_box(scene, view_box)
        if view_box is not None and not report.visible_shafts:
            report.add("A00", "NO_VISIBLE_SHAFTS", "Stress SVG has no visible edge shafts in the root viewBox")
        if check_geometry:
            run_checks(scene)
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
