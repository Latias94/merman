"""Geometry for the SVG audit, in root SVG user units."""

from bisect import bisect_left, bisect_right
from dataclasses import dataclass
from itertools import pairwise
import math
from operator import itemgetter
import re


Point = tuple[float, float]
Box = tuple[float, float, float, float]
Matrix = tuple[float, float, float, float, float, float]
IDENTITY: Matrix = (1, 0, 0, 1, 0, 0)
NUMBER = re.compile(r"[-+]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][-+]?[0-9]+)?")
TRANSFORM = re.compile(r"([A-Za-z]+)\s*\(([^()]*)\)")
EPSILON = 1e-7
FLATNESS = 0.08


class GeometryError(ValueError):
    pass


class WorkLimit(RuntimeError):
    pass


@dataclass
class Work:
    remaining: int = 3_000_000

    def charge(self, amount=1):
        self.remaining -= amount
        if self.remaining < 0:
            raise WorkLimit("SVG geometry work limit exceeded")


def finite(value):
    if not math.isfinite(value) or abs(value) > 1e9:
        raise GeometryError("Non-finite or out-of-range SVG coordinate")
    return value


def difference(a, b):
    return a[0] - b[0], a[1] - b[1]


def dot(a, b):
    return a[0] * b[0] + a[1] * b[1]


def cross(a, b):
    return a[0] * b[1] - a[1] * b[0]


def lerp(a, b, t):
    return a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t


def bounds(points):
    iterator = iter(points)
    left, top = next(iterator)
    right, bottom = left, top
    for x, y in iterator:
        left, top = min(left, x), min(top, y)
        right, bottom = max(right, x), max(bottom, y)
    return left, top, right, bottom


def union_bounds(boxes):
    left, top, right, bottom = zip(*boxes)
    return min(left), min(top), max(right), max(bottom)


def boxes_touch(a, b, slack=0):
    return (a[0] <= b[2] + slack and b[0] <= a[2] + slack
            and a[1] <= b[3] + slack and b[1] <= a[3] + slack)


def rectangle(box):
    left, top, right, bottom = box
    return ((left, top), (right, top), (right, bottom), (left, bottom))


def vector(matrix, point):
    a, b, c, d, _, _ = matrix
    x, y = point
    return a * x + c * y, b * x + d * y


def transform_point(matrix, point):
    x, y = vector(matrix, point)
    return finite(x + matrix[4]), finite(y + matrix[5])


def compose(outer, inner):
    return (*vector(outer, inner[:2]), *vector(outer, inner[2:4]),
            *transform_point(outer, inner[4:]))


def inverse_vector(matrix, point):
    a, b, c, d, _, _ = matrix
    x, y = point
    determinant = a * d - b * c
    if determinant == 0:
        raise GeometryError("SVG transform has no inverse")
    return (d * x - c * y) / determinant, (a * y - b * x) / determinant


def inverse_transform(matrix):
    return (*inverse_vector(matrix, (1, 0)), *inverse_vector(matrix, (0, 1)),
            *inverse_vector(matrix, (-matrix[4], -matrix[5])))


def view_box_transform(box, width, height, preserve):
    """Map viewBox coordinates into a viewport at (0, 0)."""
    x, y, w, h = box
    sx, sy = width / w, height / h
    parts = preserve.split()
    if parts and (len(parts) == 1 or parts[1:] in (["meet"], ["slice"])):
        align, *mode = parts
        if align == "none":
            return sx, 0, 0, sy, -x * sx, -y * sy
        match = re.fullmatch(r"x(Min|Mid|Max)Y(Min|Mid|Max)", align)
        if match:
            fractions = {"Min": 0, "Mid": .5, "Max": 1}
            ax, ay = (fractions[axis] for axis in match.groups())
            s = max(sx, sy) if mode == ["slice"] else min(sx, sy)
            return s, 0, 0, s, (width - w * s) * ax - x * s, (height - h * s) * ay - y * s
    raise GeometryError("Marker uses unsupported preserveAspectRatio")


class Scanner:
    def __init__(self, text):
        self.text = text
        self.pos = 0

    def peek(self):
        while self.pos < len(self.text) and self.text[self.pos] in " \t\n\r,":
            self.pos += 1
        return self.text[self.pos:self.pos + 1]

    def number(self):
        self.peek()
        match = NUMBER.match(self.text, self.pos)
        if not match:
            raise GeometryError(f"Expected a number at offset {self.pos}")
        self.pos = match.end()
        return finite(float(match[0]))

    def flag(self):
        flag = self.peek()
        if flag not in ("0", "1"):
            raise GeometryError(f"Expected an arc flag at offset {self.pos}")
        self.pos += 1
        return flag == "1"


def numbers(text):
    scanner = Scanner(text)
    values = []
    while scanner.peek():
        values.append(scanner.number())
    return values


def parse_transform(text):
    scanner = Scanner(text)
    matrix = IDENTITY
    while scanner.peek():
        match = TRANSFORM.match(text, scanner.pos)
        if not match:
            raise GeometryError(f"Invalid SVG transform at offset {scanner.pos}")
        scanner.pos = match.end()
        name, args = match.groups()
        values = numbers(args)
        if name == "matrix" and len(values) == 6:
            factor = tuple(values)
        elif name == "translate" and len(values) in (1, 2):
            tx, ty = (values + [0])[:2]
            factor = (1, 0, 0, 1, tx, ty)
        elif name == "scale" and len(values) in (1, 2):
            sx, sy = (values + values)[:2]
            factor = (sx, 0, 0, sy, 0, 0)
        elif name == "rotate" and len(values) in (1, 3):
            angle = math.radians(values[0])
            cos, sin = math.cos(angle), math.sin(angle)
            cx, cy = (values[1:] + [0, 0])[:2]
            factor = (cos, sin, -sin, cos, cx - cx * cos + cy * sin, cy - cx * sin - cy * cos)
        elif name in ("skewX", "skewY") and len(values) == 1:
            tangent = finite(math.tan(math.radians(values[0])))
            factor = (1, tangent, 0, 1, 0, 0) if name == "skewY" else (1, 0, tangent, 1, 0, 0)
        else:
            raise GeometryError(f"Invalid SVG transform {name}")
        matrix = tuple(finite(value) for value in compose(matrix, factor))
    return matrix


def distance_to_segment(point, a, b):
    return math.dist(point, project_to_segment(point, a, b))


def project_to_segment(point, a, b):
    direction = difference(b, a)
    squared_length = dot(direction, direction)
    if squared_length == 0:
        return a
    t = max(0, min(1, dot(difference(point, a), direction) / squared_length))
    return lerp(a, b, t)


@dataclass(frozen=True)
class Curve:
    points: tuple[Point, ...]
    start_direction: Point
    end_direction: Point
    curved: bool = False


def bezier(controls, matrix, work):
    points = tuple(transform_point(matrix, point) for point in controls)
    start, end = points[0], points[-1]
    incoming = next((difference(p, start) for p in points[1:] if p != start), (0, 0))
    outgoing = next((difference(end, p) for p in reversed(points[:-1]) if p != end), (0, 0))
    if len(points) == 2:
        return Curve(points, incoming, outgoing)

    polyline = [start]

    def subdivide(polygon, depth):
        work.charge()
        a, b = polygon[0], polygon[-1]
        if all(distance_to_segment(p, a, b) <= FLATNESS for p in polygon[1:-1]):
            polyline.append(b)
            return
        if depth == 24:
            raise WorkLimit("SVG curve subdivision limit exceeded")
        left, right = [a], [b]
        while len(polygon) > 1:
            polygon = [lerp(p, q, 0.5) for p, q in pairwise(polygon)]
            left.append(polygon[0])
            right.append(polygon[-1])
        subdivide(left, depth + 1)
        subdivide(right[::-1], depth + 1)

    subdivide(points, 0)
    return Curve(tuple(polyline), incoming, outgoing, True)


def elliptical_arc(start, end, radii, rotation, large, sweep, matrix, work):
    """Convert SVG endpoint parameters to an ellipse and sample it in world space."""
    rx, ry = map(abs, radii)
    if not rx or not ry or start == end:
        return bezier((start, end), matrix, work)
    angle = math.radians(rotation)
    cos, sin = math.cos(angle), math.sin(angle)
    dx, dy = ((p - q) / 2 for p, q in zip(start, end))
    x, y = cos * dx + sin * dy, -sin * dx + cos * dy
    scale = math.hypot(x / rx, y / ry)
    if not math.isfinite(scale) or scale <= 1e-15:
        if scale <= 1e-15 and math.dist(start, end) < EPSILON:
            return bezier((start, end), matrix, work)
        raise GeometryError("Arc radii cannot be resolved")
    if scale > 1:
        rx, ry = finite(rx * scale), finite(ry * scale)
        scale = 1
    sign = -1 if large == sweep else 1
    factor = sign * math.sqrt(max(0, 1 - scale * scale)) / scale
    cx, cy = factor * (y / ry) * rx, -factor * (x / rx) * ry
    theta = math.atan2((y - cy) / ry, (x - cx) / rx)
    finish = math.atan2((-y - cy) / ry, (-x - cx) / rx)
    delta = (finish - theta) % (2 * math.pi)
    if not sweep:
        delta -= 2 * math.pi
    mx, my = lerp(start, end, 0.5)
    center = transform_point(matrix, (mx + cos * cx - sin * cy, my + sin * cx + cos * cy))
    u = vector(matrix, (rx * cos, rx * sin))
    v = vector(matrix, (-ry * sin, ry * cos))

    # The bound on the ellipse's second derivative bounds chord error after transforms.
    acceleration = math.hypot(*u) + math.hypot(*v)
    steps = max(2, math.ceil(abs(delta) * math.sqrt(acceleration / (8 * FLATNESS))))
    if steps > 10_000:
        raise WorkLimit("SVG arc sampling limit exceeded")
    work.charge(steps)
    points = [transform_point(matrix, start)]
    for i in range(1, steps):
        t = theta + delta * i / steps
        points.append(tuple(finite(c + p * math.cos(t) + q * math.sin(t))
                            for c, p, q in zip(center, u, v)))
    points.append(transform_point(matrix, end))

    def tangent(t):
        direction = 1 if sweep else -1
        return tuple(direction * (-p * math.sin(t) + q * math.cos(t)) for p, q in zip(u, v))

    return Curve(tuple(points), tangent(theta), tangent(theta + delta), True)


def parse_path(data, matrix, work):
    """Return one list of command curves per SVG subpath."""
    scanner = Scanner(data)
    subpaths = []
    current = origin = (0, 0)
    cmd = previous = ""
    control = None

    def point():
        x, y = scanner.number(), scanner.number()
        if cmd.islower():
            return finite(current[0] + x), finite(current[1] + y)
        return x, y

    while token := scanner.peek():
        work.charge()
        if token.isascii() and token.isalpha():
            cmd = token
            scanner.pos += 1
        kind = cmd.upper()
        if previous == "Z" and kind not in {"M", "Z"}:
            # A drawing command after closepath starts at the closed subpath's origin.
            origin = current
            subpaths.append([])
        if kind == "M":
            current = origin = point()
            subpaths.append([])
            cmd = "l" if cmd.islower() else "L"
        elif not subpaths:
            raise GeometryError("A nonempty SVG path must begin with moveto")
        elif kind == "Z":
            subpaths[-1].append(bezier((current, origin), matrix, work))
            current = origin
            cmd = ""
        elif kind == "A":
            radii = (scanner.number(), scanner.number())
            rotation = scanner.number()
            large, sweep = scanner.flag(), scanner.flag()
            end = point()
            subpaths[-1].append(elliptical_arc(current, end, radii, rotation, large, sweep, matrix, work))
            current = end
        elif kind in ("L", "H", "V", "C", "S", "Q", "T"):
            controls = [current]
            if kind in ("C", "Q"):
                controls.append(point())
            elif kind in ("S", "T"):
                smooth = previous in (("C", "S") if kind == "S" else ("Q", "T"))
                controls.append(lerp(control, current, 2) if smooth else current)
            if kind in ("C", "S"):
                controls.append(point())
            if kind in ("H", "V"):
                axis = 0 if kind == "H" else 1
                end = list(current)
                end[axis] = finite(scanner.number() + (current[axis] if cmd.islower() else 0))
                controls.append(tuple(end))
            else:
                controls.append(point())
            subpaths[-1].append(bezier(controls, matrix, work))
            control, current = controls[-2:]
        else:
            raise GeometryError(f"Invalid SVG path command at offset {scanner.pos}")
        previous = kind
    return subpaths


def polylines(subpaths):
    return [tuple([curves[0].points[0]] + [point for curve in curves for point in curve.points[1:]])
            for curves in subpaths if curves]


def line_intersection(a, b, c, d):
    """Parameters on two finite segments, excluding collinear contacts."""
    u, v = difference(b, a), difference(d, c)
    denominator = cross(u, v)
    if abs(denominator) <= EPSILON * math.hypot(*u) * math.hypot(*v):
        return None
    separation = difference(c, a)
    s, t = cross(separation, v) / denominator, cross(separation, u) / denominator
    if -EPSILON <= s <= 1 + EPSILON and -EPSILON <= t <= 1 + EPSILON:
        return max(0, min(1, s)), max(0, min(1, t))
    return None


def collinear_overlap(a, b, c, d):
    """Length shared by two collinear segments."""
    heading = difference(b, a)
    length = math.hypot(*heading)
    if length <= EPSILON:
        return 0.0
    offsets = [difference(point, a) for point in (c, d)]
    if any(abs(cross(heading, offset)) > EPSILON * length for offset in offsets):
        return 0.0
    start, end = sorted(dot(heading, offset) / length for offset in offsets)
    return max(0.0, min(length, end) - max(0.0, start))


def segment_gap(a, b, c, d):
    if line_intersection(a, b, c, d) is not None:
        return 0.0
    return min(distance_to_segment(a, c, d), distance_to_segment(b, c, d),
               distance_to_segment(c, a, b), distance_to_segment(d, a, b))


def disk_interval(point, a, b, radius):
    """Parameters of a nonzero segment inside a disk, before clamping to [0, 1]."""
    direction, offset = difference(b, a), difference(point, a)
    length = math.hypot(*direction)
    perpendicular = abs(cross(direction, offset)) / length
    if perpendicular > radius:
        return None
    middle = dot(direction, offset) / length ** 2
    reach = math.sqrt((radius - perpendicular) * (radius + perpendicular)) / length
    return middle - reach, middle + reach


def linear_band(start, end, low, high):
    if start == end:
        return (0, 1) if low <= start <= high else None
    return tuple(sorted(((low - start) / (end - start), (high - start) / (end - start))))


def capsule_intervals(a, b, c, d, radius):
    """Intervals on ab covered by the radius-neighborhood of cd."""
    direction = difference(d, c)
    length = math.hypot(*direction)
    u, v = difference(a, c), difference(b, c)
    along = linear_band(dot(direction, u) / length, dot(direction, v) / length, 0, length)
    across = linear_band(cross(direction, u) / length, cross(direction, v) / length, -radius, radius)
    if along and across:
        yield max(along[0], across[0]), min(along[1], across[1])
    for center in (c, d):
        if interval := disk_interval(center, a, b, radius):
            yield interval


def path_segments(paths):
    return [(a, b, bounds((a, b))) for path in paths for a, b in pairwise(path) if a != b]


def covered_intervals(a, b, box, target, radius, work):
    intervals = []
    work.charge(len(target))
    for c, d, other in target:
        if not boxes_touch(box, other, radius):
            continue
        if max(distance_to_segment(a, c, d), distance_to_segment(b, c, d)) <= radius:
            return [(0.0, 1.0)]  # A capsule is convex.
        intervals.extend((max(0, low), min(1, high)) for low, high in capsule_intervals(a, b, c, d, radius)
                         if low <= high and low <= 1 and high >= 0)
    merged = []
    epsilon = EPSILON / max(1, math.dist(a, b))
    for low, high in sorted(intervals):
        if merged and low <= merged[-1][1] + epsilon:
            merged[-1] = merged[-1][0], max(merged[-1][1], high)
        else:
            merged.append((low, high))
    return merged


def directed_path_gap(source, target, radius, work):
    """Return a distance witness if any segment leaves the target's radius-neighborhood."""
    for a, b, box in source:
        covered = 0.0
        epsilon = EPSILON / max(1, math.dist(a, b))
        for low, high in (*covered_intervals(a, b, box, target, radius, work), (1, 1)):
            if low > covered + epsilon:
                point = lerp(a, b, (covered + low) / 2)
                work.charge(len(target))
                return min(distance_to_segment(point, c, d) for c, d, _ in target), point
            covered = high
    return None


def chains_near_segments(paths, segments, radius, work):
    result = []
    for path in paths:
        current = None
        for a, b, box in path_segments((path,)):
            for low, high in covered_intervals(a, b, box, segments, radius, work):
                start, end = lerp(a, b, low), lerp(a, b, high)
                if math.dist(start, end) <= EPSILON:
                    continue
                if current is None or math.dist(current[-1], start) > EPSILON:
                    current = [start, end]
                    result.append(current)
                else:
                    current.append(end)
            if current is not None and math.dist(current[-1], b) > EPSILON:
                current = None
    return result


def paths_follow_order(first, second, radius, work):
    """Decide whether two polylines can be traversed together within radius."""
    if max(math.dist(first[0], second[0]), math.dist(first[-1], second[-1])) > radius:
        return False
    previous = [None] * (len(second) - 1)
    for i, (a, b) in enumerate(pairwise(first)):
        bottom = 0.0 if i == 0 else None
        for j, (c, d) in enumerate(pairwise(second)):
            work.charge()
            left = 0.0 if i == j == 0 else previous[j]
            right = top = None
            if left is not None or bottom is not None:
                # Free space within a pair of segments is convex. From the
                # opposite boundary, only increasing parameters are reachable.
                if interval := disk_interval(b, c, d, radius):
                    low = max(0, interval[0], 0 if bottom is not None else left)
                    if low <= min(1, interval[1]) + EPSILON:
                        right = low
                if interval := disk_interval(d, a, b, radius):
                    low = max(0, interval[0], 0 if left is not None else bottom)
                    if low <= min(1, interval[1]) + EPSILON:
                        top = low
            previous[j], bottom = right, top
    return previous[-1] is not None or bottom is not None


def crossing_rays(path, index, point):
    a, b = path[index:index + 2]
    if math.dist(point, a) <= EPSILON:
        if index == 0:
            return ()
        a = path[index - 1]
    elif math.dist(point, b) <= EPSILON:
        if index + 2 == len(path):
            return ()
        b = path[index + 2]
    return difference(a, point), difference(b, point)


def interior_crossing(first, second, work, *, angular_tolerance=EPSILON):
    """Report an intersection only if the incident arms alternate around it."""
    first, second = [path for path in first if len(path) >= 2], [path for path in second if len(path) >= 2]
    for path in first:
        box = bounds(path)
        for other in second:
            work.charge()
            if not boxes_touch(box, bounds(other)):
                continue
            for i, (a, b) in enumerate(pairwise(path)):
                ab = bounds((a, b))
                for j, (c, d) in enumerate(pairwise(other)):
                    work.charge()
                    if not boxes_touch(ab, bounds((c, d))) or (hit := line_intersection(a, b, c, d)) is None:
                        continue
                    point = lerp(a, b, hit[0])
                    left, right = crossing_rays(path, i, point), crossing_rays(other, j, point)
                    if not left or not right:
                        continue
                    rays = sorted((math.atan2(y, x), label) for label, arms in enumerate((left, right)) for x, y in arms)
                    if all(i != j and (b - a) % math.tau > angular_tolerance
                           for (a, i), (b, j) in pairwise((*rays, rays[0]))):
                        return point
    return None


class Fill:
    """One SVG fill with one winding rule, including implicitly closed subpaths."""

    def __init__(self, contours, rule="nonzero", *, interior_boxes=()):
        self.contours = tuple(tuple(points) for points in contours if len(points) >= 3)
        self.evenodd = rule == "evenodd"
        self.approximation = 0.0
        self.box = bounds(p for contour in self.contours for p in contour) if self.contours else None
        self.interior_boxes = interior_boxes
        self.sides = tuple((a, b, bounds((a, b))) for contour in self.contours
                           for a, b in pairwise((*contour, contour[0])) if a != b)

    def contains(self, point, work, boundary=True):
        side = self.classify(point, work)
        return side > 0 or (side == 0 and boundary)

    def covers_box(self, box):
        return any(x0 + EPSILON < box[0] and y0 + EPSILON < box[1]
                   and x1 - EPSILON > box[2] and y1 - EPSILON > box[3]
                   for x0, y0, x1, y1 in self.interior_boxes)

    def centered_interior_box(self, work):
        if not self.sides:
            return None
        left, top, right, bottom = self.box
        half_width, half_height = (right - left) / 2, (bottom - top) / 2
        if min(half_width, half_height) <= EPSILON:
            return None
        x, y = left + half_width, top + half_height
        if not self.contains((x, y), work, boundary=False):
            return None

        # Grow from a known inside point until the first contour segment's
        # bounding box. No contour can cross the open rectangle before then.
        scale = 1.0
        for _, _, (x0, y0, x1, y1) in self.sides:
            work.charge()
            dx = max(x0 - x, x - x1, 0) / half_width
            dy = max(y0 - y, y - y1, 0) / half_height
            scale = min(scale, max(dx, dy))
        if scale == 0:
            return None
        dx, dy = scale * half_width, scale * half_height
        return x - dx, y - dy, x + dx, y + dy

    def classify(self, point, work):
        """Classify a point as interior (1), boundary (0), or exterior (-1)."""
        x, y = point
        box = x, y, x, y
        if self.box is None or not boxes_touch(box, self.box, EPSILON):
            return -1
        if self.covers_box(box):
            return 1
        work.charge(len(self.sides))
        winding = 0
        for a, b, side in self.sides:
            if boxes_touch(box, side, EPSILON) and distance_to_segment(point, a, b) <= EPSILON:
                # Adjacent fill tiles can share a seam wholly inside or outside the fill.
                step = 4 * EPSILON
                taps = sum(self.winding_at(x + dx, y + dy, work)
                           for dx in (-step, step) for dy in (-step, step))
                return 1 if taps == 4 else 0 if taps else -1
            winding += self.side_winding(x, y, a, b)
        return 1 if self.filled(winding) else -1

    def winding_at(self, x, y, work):
        work.charge(len(self.sides))
        return self.filled(sum(self.side_winding(x, y, a, b) for a, b, _ in self.sides))

    @staticmethod
    def side_winding(x, y, a, b):
        if (a[1] > y) != (b[1] > y) and x < lerp(a, b, (y - a[1]) / (b[1] - a[1]))[0]:
            return 1 if b[1] > a[1] else -1
        return 0

    def filled(self, winding):
        return winding % 2 != 0 if self.evenodd else winding != 0


def _fill_line_cuts(a, b, box, fill, work):
    if fill.covers_box(box):
        return
    work.charge(len(fill.sides))
    for p, q, side_box in fill.sides:
        if not boxes_touch(box, side_box, EPSILON):
            continue
        hit = line_intersection(a, b, p, q)
        if hit is not None:
            yield hit[0]
        elif distance_to_segment(p, a, b) <= EPSILON or distance_to_segment(q, a, b) <= EPSILON:
            axis = 0 if abs(b[0] - a[0]) >= abs(b[1] - a[1]) else 1
            if abs(b[axis] - a[axis]) > EPSILON:
                for point in (p, q):
                    yield max(0, min(1, (point[axis] - a[axis]) / (b[axis] - a[axis])))


def line_section_cuts(a, b, box, fills, work):
    """Return ordered section boundaries for contrast sampling."""
    work.charge(2 + len(fills))
    cuts = {0.0, 1.0}
    for fill in fills:
        if fill.box is None or not boxes_touch(box, fill.box, EPSILON):
            continue
        for cut in _fill_line_cuts(a, b, box, fill, work):
            if cut not in cuts:
                work.charge()
                cuts.add(cut)
    work.charge(len(cuts) * (1 + len(cuts).bit_length()))
    return sorted(cuts)


def merged_intervals(intervals, work):
    work.charge(len(intervals) * (1 + len(intervals).bit_length()))
    intervals.sort()
    merged = []
    for low, high in intervals:
        if merged and low <= merged[-1][1]:
            merged[-1] = merged[-1][0], max(merged[-1][1], high)
        else:
            merged.append((low, high))
    return merged


def line_fill_sample_runs(a, b, box, samples, fill, work, *, boundary):
    """Yield ranges of consecutive line samples in one fill."""
    if fill.box is None or not boxes_touch(box, fill.box, EPSILON):
        return
    count = len(samples)
    if count == 0:
        return
    if fill.covers_box(box):
        yield 0, count
        return

    size = math.dist(a, b)
    direction = tuple(delta / size for delta in difference(b, a))
    # Project a conservative band around each side onto the line. Winding is
    # constant in the gaps. In the bands keep the original tolerance and probe
    # each shared section midpoint, including midpoints near a grazing side.
    slack = EPSILON + 8 * math.ulp(max(map(abs, (*box, *fill.box, size))))
    padding = slack / size
    work.charge(1 + len(fill.sides))
    bands = [(count, count)]
    parameter = itemgetter(0)
    for p, q, side_box in fill.sides:
        if not boxes_touch(box, side_box, slack):
            continue
        start, end = difference(p, a), difference(q, a)
        band = linear_band(cross(direction, start), cross(direction, end), -slack, slack)
        if band is None or band[0] > 1 or band[1] < 0:
            continue
        left, right = dot(direction, start), dot(direction, end)
        low, high = sorted((left + (right - left) * max(0, band[0]),
                            left + (right - left) * min(1, band[1])))
        work.charge(1 + 2 * count.bit_length())
        first = bisect_left(samples, low / size - padding, key=parameter)
        last = bisect_right(samples, high / size + padding, key=parameter)
        # An empty band can still separate samples on opposite sides.
        bands.append((first, last))

    previous = 0
    for first, last in merged_intervals(bands, work):
        if previous < first:
            work.charge()
            if fill.contains(samples[previous][1], work, boundary=boundary):
                yield previous, first
        work.charge(last - first)
        for index in range(first, last):
            if fill.contains(samples[index][1], work, boundary=boundary):
                yield index, index + 1
        previous = last


def line_sections(a, b, fills, work):
    """Yield ordered sections with no contour crossing in their interiors."""
    box = bounds((a, b))
    work.charge(len(fills))
    shapes = [fill for fill in fills if fill.box is not None and boxes_touch(box, fill.box, EPSILON)]
    if not shapes:
        yield a, b, ()
        return
    cuts = {0.0, 1.0}
    for fill in shapes:
        cuts.update(_fill_line_cuts(a, b, box, fill, work))
    length = math.dist(a, b)
    for start, end in pairwise(sorted(cuts)):
        if (end - start) * length > EPSILON:
            yield lerp(a, b, start), lerp(a, b, end), shapes


def line_in_region(a, b, fills, work, *, inside=True, boundary=True):
    """Intersect a line with the union of filled shapes, or subtract that union."""
    return [(p, q) for p, q, shapes in line_sections(a, b, fills, work)
            if any(fill.contains(lerp(p, q, .5), work, boundary) for fill in shapes) == inside]


def contour_runs(path, fill, work):
    """Partition an ordered path into interior (1), boundary (0), and exterior (-1)."""
    runs = []
    for a, b in pairwise(path):
        if math.dist(a, b) <= EPSILON:
            continue
        for p, q, shapes in line_sections(a, b, (fill,), work):
            side = fill.classify(lerp(p, q, .5), work) if shapes else -1
            if not runs or runs[-1][0] != side:
                runs.append((side, [p]))
            runs[-1][1].append(q)
    return runs


def path_slice(path, start, end):
    """Slice a continuous polyline by distance along the path."""
    points = []
    offset = 0.0
    for a, b in pairwise(path):
        size = math.dist(a, b)
        low, high = max(start, offset), min(end, offset + size)
        if low < high:
            if not points:
                points.append(lerp(a, b, (low - offset) / size))
            points.append(lerp(a, b, (high - offset) / size))
        offset += size
        if offset >= end:
            break
    return points


def outline_distance(point, fill, work):
    work.charge(len(fill.sides))
    return min(distance_to_segment(point, a, b) for a, b, _ in fill.sides)


def signed_outline_distance(point, fill, work):
    """Signed clearance and an inward normal where the nearest face is unambiguous."""
    work.charge(len(fill.sides))
    origin = fill.contours[0][0]
    winding = math.fsum(cross(difference(a, origin), difference(b, origin)) for a, b, _ in fill.sides)
    nearest = math.inf
    foot = None
    normals = []
    for a, b, _ in fill.sides:
        projection = project_to_segment(point, a, b)
        distance = math.dist(point, projection)
        if distance > nearest + EPSILON:
            continue
        if distance < nearest - EPSILON:
            normals.clear()
        if distance < nearest:
            nearest, foot = distance, projection
        x, y = difference(b, a)
        sign = math.copysign(1, winding) / math.hypot(x, y)
        normals.append((-y * sign, x * sign))
    # Adjacent chords on a smooth outline can have slightly different normals.
    normal = None
    parallel = math.cos(math.radians(15)) if fill.approximation else 1 - EPSILON
    if all(dot(normals[0], other) >= parallel for other in normals[1:]):
        normal = tuple(map(sum, zip(*normals)))
    return (-nearest if fill.contains(point, work, boundary=False) else nearest), normal, foot


def stroke_strip(a, b, matrix, radius):
    """Corners of an affine-transformed, butt-ended straight stroke."""
    dx, dy = inverse_vector(matrix, difference(b, a))
    span = math.hypot(dx, dy)
    x, y = vector(matrix, (-dy * radius / span, dx * radius / span))
    return ((a[0] + x, a[1] + y), (b[0] + x, b[1] + y),
            (b[0] - x, b[1] - y), (a[0] - x, a[1] - y))


def stroke_strip_distance(point, a, b, matrix, radius):
    """Distance to the affine image of one butt-ended stroke segment."""
    x, y = inverse_vector(matrix, difference(b, a))
    size = math.hypot(x, y)
    if size <= EPSILON:
        return math.inf
    dx, dy = vector(matrix, (-y * radius / size, x * radius / size))
    corners = ((a[0] + dx, a[1] + dy), (b[0] + dx, b[1] + dy),
               (b[0] - dx, b[1] - dy), (a[0] - dx, a[1] - dy))
    sides = tuple(pairwise((*corners, corners[0])))
    cross_products = [cross(difference(q, p), difference(point, p)) for p, q in sides]
    if min(cross_products) >= 0 or max(cross_products) <= 0:
        return 0.0
    return min(distance_to_segment(point, p, q) for p, q in sides)


def depth_beyond(paths, fill, threshold, work, *, tolerance=0):
    """Return a depth witness or whether the sampled geometry proves a clean result."""
    safe, hit = threshold - tolerance + EPSILON, threshold + tolerance + EPSILON
    resolved = True
    for path in paths:
        distances = [outline_distance(point, fill, work) for point in path]
        peak = max(distances, default=0)
        if peak > hit:
            return peak, True
        for (a, b), (da, db) in zip(pairwise(path), pairwise(distances)):
            stack = [(a, b, da, db)]
            while stack:
                a, b, da, db = stack.pop()
                size = math.dist(a, b)
                # Distance to the perimeter is 1-Lipschitz. Distance to any
                # individual side is also convex along the interval.
                limit = safe if max(da, db) <= safe else hit
                bounded = (da + db + size) / 2 <= limit
                if not bounded:
                    work.charge(len(fill.sides))
                    bounded = any(max(distance_to_segment(a, p, q), distance_to_segment(b, p, q)) <= limit
                                  for p, q, _ in fill.sides)
                if bounded or size <= FLATNESS:
                    resolved &= bounded and limit == safe
                    continue
                middle = lerp(a, b, .5)
                depth = outline_distance(middle, fill, work)
                if depth > hit:
                    return depth, True
                stack.extend(((middle, b, depth, db), (a, middle, da, depth)))
    return None, resolved


def pointed_apex(paths, sign, work):
    """Find a unique axial tip and its two incident flanks in marker coordinates."""
    points = [point for path in paths for point in path]
    work.charge(len(points))
    if not points:
        return None
    tip = max(points, key=lambda p: sign * p[0])
    if any(abs(p[0] - tip[0]) <= EPSILON and math.dist(p, tip) > EPSILON for p in points):
        return None
    flanks = []
    joined = False
    for path in paths:
        if path[0] == path[-1]:
            path = (*path, path[1])
        brush = []
        for a, b in pairwise(path):
            if b == tip:
                a, b = b, a
            if a != tip or (size := math.dist(a, b)) <= EPSILON:
                continue
            unit = tuple(value / size for value in difference(b, a))
            brush.append(unit)
            if all(math.dist(unit, other) > EPSILON for other in flanks):
                flanks.append(unit)
                if len(flanks) > 2:
                    return None
        joined |= len(brush) >= 2
    if len(flanks) != 2 or dot(*flanks) <= math.cos(math.radians(150)):
        return None
    return tip, flanks, joined, sign * tip[0] - min(sign * p[0] for p in points)


def stroke_apex(tip, flanks, radius, join, miter_limit):
    """Extend a polygonal apex to the stroke join on its outward bisector."""
    u, v = flanks
    bisector = (-u[0] - v[0], -u[1] - v[1])
    norm = math.hypot(*bisector)
    half_sine = math.dist(u, v) / 2
    if join == "round":
        extension = radius
    elif join == "miter" and half_sine * miter_limit >= 1:
        extension = radius / half_sine
    else:
        extension = radius * half_sine
    return tuple(p + d * extension / norm for p, d in zip(tip, bisector))


def visible_chains(paths, clips, work, *, boundary=True):
    visible = []
    for path in paths:
        chain = None
        for start, end in pairwise(path):
            if math.dist(start, end) <= EPSILON:
                continue
            pieces = [(start, end)]
            for region in clips:
                pieces = [piece for a, b in pieces for piece in line_in_region(a, b, region, work, boundary=boundary)]
            for a, b in pieces:
                if math.dist(a, b) <= EPSILON:
                    continue
                if chain is None or math.dist(chain[-1], a) > EPSILON:
                    chain = [a, b]
                    visible.append(chain)
                else:
                    chain.append(b)
            if chain is not None and math.dist(chain[-1], end) > EPSILON:
                chain = None
    return visible


def clipped_fill_points(fill, clips, work):
    """Vertices and intersections on the boundaries of a visible fill."""
    for path in clipped_fill_paths(fill, clips, work):
        yield from path


def clipped_fill_paths(fill, clips, work):
    """Continuous boundary paths of a visible fill, without bridging clip gaps."""
    regions = ((fill,), *clips)
    boundary_regions = regions if len(fill.contours) > 1 else clips
    for contour in fill.contours:
        yield from visible_chains(((*contour, contour[0]),), boundary_regions, work)
    if not clips or fill.box is None:
        return
    # An intersection can lie wholly inside the subject and inherit all its
    # extrema from the clip boundaries.
    for region in clips:
        for mask in region:
            work.charge()
            if mask.box and boxes_touch(fill.box, mask.box):
                for contour in mask.contours:
                    yield from visible_chains(((*contour, contour[0]),), regions, work)
