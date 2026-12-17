"""Flowchart topology inputs and structural observations for the public workload suite."""

from random import Random

SHAPES = ("chain", "fan-in", "fan-out", "ternary", "fork-join")
SIZES = (50, 100, 250, 500)
SCC_SHAPES = ("scc", "scc-dag")
SCC_SIZES = (25, 50, 75, 100)


def flowchart_layout_inventory(document):
    """Read the public write_layout_json v1 envelope and retain directed occurrences."""
    if document.get("schema_version") != 1:
        raise ValueError("expected schema_version 1 from the public layout writer")
    if (document.get("family_id") != "flowchart"
            or document.get("diagram_type") not in ("flowchart", "flowchart-v2", "flowchart-elk")):
        raise ValueError("expected a Flowchart family_id and diagram_type in layout JSON")
    graph = document.get("layout", {}).get("FlowchartV2")
    if not graph:
        raise ValueError("comparison requires a Flowchart layout")
    nodes = sorted(n["id"] for n in graph["nodes"] if not n["is_cluster"])
    groups = sorted(cluster["id"] for cluster in graph["clusters"])
    group_ids = set(groups)
    owners = set(nodes) | group_ids
    if any(n["id"] not in group_ids for n in graph["nodes"] if n["is_cluster"]):
        raise ValueError("invalid cluster proxy in Flowchart layout")
    edges = sorted([e["id"], e["from"], e["to"]] for e in graph["edges"])
    if not owners or len(nodes) + len(groups) != len(owners) or any(
        a not in owners or b not in owners for _, a, b in edges
    ):
        raise ValueError("invalid node, group, or edge endpoint in Flowchart layout")
    return dict(nodes=nodes, edges=edges, **({"groups": groups} if groups else {}))


def _tag(element):
    return element.tag.rsplit("}", 1)[-1]


def _classes(element):
    return set(element.get("class", "").split())


def _labels(element):
    labels = [" ".join("".join(label.itertext()).split()) for label in element.iter()
              if _tag(label) in ("foreignObject", "text")]
    return [label for label in labels if label]


def _marker(element):
    return bool(_classes(element) & {"marker", "pele-marker", "arrowhead"}) or element.get("data-scene-role") == "marker"


def _markers(route, inline, inherited=None):
    def _has(side):
        attr = "marker-" + side
        value = route.get(attr)
        if value is None and inherited is not None:
            value = inherited.get(attr)
        return (value or "none") != "none"

    start, end = _has("start"), _has("end")
    if inline:
        # Inline heads have no marker-start/end binding. Preserve their multiplicity.
        return start or len(inline) > 1, True
    return start, end


def _compact_inventory(root):
    # Compact groups can batch many outlines and routes and omit public IDs entirely.
    nodes, edges, labels = [], [], []
    for group in root.iter():
        role = group.get("data-scene-role")
        if role == "node":
            texts = _labels(group)
            outlines = [item for item in group if _tag(item) in ("rect", "polygon", "ellipse", "circle", "path")]
            if not group.get("id") and not group.get("data-id") and len(outlines) > 1 and len(outlines) == len(texts):
                nodes.extend(["", [text]] for text in texts)
            elif outlines:
                nodes.append([group.get("data-id", ""), texts])
        elif role == "edge":
            for route in group:
                if _marker(route):
                    if edges:
                        edges[-1][2:] = [edges[-1][3], True]
                elif _tag(route) in ("path", "polyline", "line") and (_tag(route) != "path" or route.get("d")):
                    edges.append([group.get("data-id", ""), str(len(edges)), *_markers(route, [], group)])
        elif role == "edge-label":
            labels.append([group.get("data-id", ""), _labels(group)])
    return dict(nodes=nodes, edges=edges, edge_labels=labels)


def flowchart_svg_inventory(root):
    """Read visible occurrences independently of the renderer's layout JSON."""
    if any(element.get("data-scene-role") for element in root.iter()):
        inventory = _compact_inventory(root)
        if not inventory["nodes"]:
            raise ValueError("unavailable compact node inventory")
        return inventory
    nodes, groups, edges, edge_labels = [], [], [], []
    for element in root.iter():
        kind, owner = element.get("data-et"), element.get("data-id")
        classes = _classes(element)
        if kind == "edge":
            dom_id = element.get("id")
            if not owner or not dom_id or not element.get("d", "").strip():
                raise ValueError("Flowchart edge lacks an ID or painted path")
            edges.append([owner, dom_id, *_markers(element, [])])
        elif _tag(element) == "g" and owner and classes & {"edge", "pele-edge"}:
            routes = [p for p in element if _tag(p) == "path" and p.get("d") and not _marker(p)]
            if len(routes) != 1:
                raise ValueError("unavailable edge route")
            heads = [p for p in element if _marker(p) and _tag(p) in ("path", "circle", "polygon")]
            edges.append([owner, element.get("id") or owner, *_markers(routes[0], heads)])
        elif kind == "cluster" or (owner and classes & {"cluster", "pele-cluster"}):
            if not owner:
                raise ValueError("Flowchart group lacks an ID")
            titles = [" ".join("".join(title.itertext()).split()) for title in element
                      if "cluster-label" in _classes(title)]
            groups.append([owner, titles])
        elif kind == "node" or (_tag(element) == "g" and classes & {"node", "pele-node"}):
            if not owner and "-classId-" in element.get("id", ""):
                owner = element.get("id").split("-classId-")[-1].rsplit("-", 1)[0]
            if not owner:
                raise ValueError("Flowchart node lacks an ID")
            nodes.append([owner, _labels(element)])
        elif owner and classes & {"label", "edgeLabel", "pele-edge-label"}:
            if labels := _labels(element):
                edge_labels.append([owner, labels])
    if not nodes and not groups:
        raise ValueError("unavailable SVG topology: no recognized nodes or groups")
    if len({edge[1] for edge in edges}) != len(edges):
        raise ValueError("Flowchart edge occurrences share an SVG ID")
    return dict(nodes=sorted(nodes), edges=sorted(edges), edge_labels=sorted(edge_labels),
                **({"groups": sorted(groups)} if groups else {}))


def svg_topology(root, family):
    """Portable facts shared by the reviewed Node products, excluding generated DOM IDs."""
    if family == "sequence":
        participants = set()
        messages = markers = 0
        for item in root.iter():
            classes, kind = _classes(item), item.get("data-et")
            if kind == "participant" or classes & {"participant", "pele-lifeline"}:
                if owner := item.get("data-id"):
                    participants.add(owner)
            if kind == "message" or classes & {"message", "pele-message"} or item.get("data-scene-role") == "edge":
                messages += 1
                markers += sum(_marker(child) or bool(child.get("marker-end")) for child in item.iter())
            if item.get("data-scene-role") == "node":
                participants.update(_labels(item))
        if not participants:
            raise ValueError("unavailable sequence topology")
        return dict(nodes=len(participants), edges=messages, markers=markers)
    inventory = flowchart_svg_inventory(root)
    return dict(nodes=len(inventory["nodes"]), edges=len(inventory["edges"]),
                markers=sum(start + end for _, _, start, end in inventory["edges"]))


def topology_source(shape: str, nodes: int, order: str = "canonical") -> tuple[str, int]:
    """Return LF-terminated Mermaid source and the number of directed edges."""
    if shape not in SHAPES + SCC_SHAPES:
        raise ValueError(f"unknown topology shape {shape!r}; expected one of {SHAPES + SCC_SHAPES}")
    sizes = SCC_SIZES if shape in SCC_SHAPES else SIZES
    if type(nodes) is not int or nodes not in sizes:
        raise ValueError(f"invalid topology node count {nodes!r}; expected one of {sizes}")

    if shape in SCC_SHAPES:
        # The orientation control reverses just the closing edge of each five-node cycle.
        declarations = [f"  C{i}[C{i}]" for i in range(nodes)]
        edges = []
        for node in range(nodes):
            start = node - node % 5
            if node == start + 4:
                a, b = (node, start) if shape == "scc" else (start, node)
            else:
                a, b = node, node + 1
            edges.append(f"  C{a}-->C{b}")
            if node + 5 < nodes:
                edges.append(f"  C{node}-->C{node + 5}")
        if order != "canonical":
            axis, _, permutation = order.partition("-")
            if axis not in ("declarations", "edges") or permutation not in ("reverse", "1", "2", "3"):
                raise ValueError(f"unknown SCC statement order {order!r}")
            statements = declarations if axis == "declarations" else edges
            if permutation == "reverse":
                statements.reverse()
            else:
                Random(int(permutation)).shuffle(statements)
        return "\n".join(["flowchart TD", *declarations, *edges, ""]), len(edges)

    if order != "canonical":
        raise ValueError(f"statement order variants require an SCC topology, got {shape!r}")
    if shape == "chain":
        edges = [(i - 1, i) for i in range(1, nodes)]
    elif shape == "fan-in":
        edges = [(i, 0) for i in range(1, nodes)]
    elif shape == "fan-out":
        edges = [(0, i) for i in range(1, nodes)]
    elif shape == "ternary":
        edges = [((i - 1) // 3, i) for i in range(1, nodes)]
    else:
        # Each intermediate node makes one independent path from the source to the sink.
        edges = []
        for i in range(1, nodes - 1):
            edges.extend(((0, i), (i, nodes - 1)))

    source = "flowchart TD\n" + "".join(f"N{a} --> N{b}\n" for a, b in edges)
    return source, len(edges)
