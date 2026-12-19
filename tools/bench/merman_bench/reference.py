"""Compare two external workload reports on their fixed, repeatable request intersection."""

from hashlib import sha256
import json
import re
from math import isfinite
from pathlib import Path
from statistics import median

from .svg import EXPECTED_OUTCOMES


_WORKLOADS = json.loads((Path(__file__).resolve().parents[1] / "workloads.json").read_bytes())
NODE_PRODUCTS = _WORKLOADS["node_products"]
LAYOUTS = ("dagre", "elk", "shoal")
SITE_LAYOUTS = tuple(_WORKLOADS["node_site_layouts"])
MERMAN_APIS = _WORKLOADS["merman_apis"]
OUTPUT_MODES = _WORKLOADS["mermaid_output_modes"]


def locked_versions(manifest, lock):
    versions = json.loads(manifest)["dependencies"]
    packages = json.loads(lock)["packages"]
    if versions != packages[""]["dependencies"]:
        raise ValueError("reference package.json and package-lock.json select different versions")
    for name, version in versions.items():
        if (not re.fullmatch(r"\d+\.\d+\.\d+", version)
                or packages.get(f"node_modules/{name}", {}).get("version") != version):
            raise ValueError(f"expected an exact locked reference version for {name}")
    return versions


def execution_identity(report):
    engine = report["engine"]
    variant = report.get("variant", {})
    registry = NODE_PRODUCTS[engine]
    if engine == "merman":
        registry = MERMAN_APIS.get(variant.get("api", "string"), {})
    if report.get("render_api") != registry.get("render_api") or not registry:
        raise ValueError("unrecognized Node render API")
    if "execution_mode" not in report and "protocol_sha256" not in report:
        return {}
    mode = report.get("execution_mode")
    protocol = report.get("protocol_sha256")
    if mode != registry["execution_mode"] or not re.fullmatch("[0-9a-f]{64}", protocol or ""):
        raise ValueError("invalid Node execution mode or protocol")
    identity = dict(execution_mode=mode, protocol_sha256=protocol)
    if report.get("locked_reference"):
        identity["locked_reference"] = True
    if engine.startswith("mermaid-v13"):
        selection = report.get("mermaid_output_mode")
        if selection not in OUTPUT_MODES or report.get("output") != OUTPUT_MODES[selection]:
            raise ValueError("invalid Mermaid output mode")
        identity.update(mermaid_output_mode=selection, output=OUTPUT_MODES[selection])
    if engine != "merman":
        if type(report.get("now")) is not int or report["now"] != 0:
            raise ValueError("expected deterministic Node clock")
        identity["now"] = 0
    fields = [protocol, engine, report["render_api"], mode, identity.get("mermaid_output_mode"),
              identity.get("output"), identity.get("now"), variant.get("site_layout"),
              variant.get("options_json"), variant.get("direct_id", False)]
    if "engine_options_json" in variant:
        fields.append(variant["engine_options_json"])
    digest = sha256(json.dumps(fields, ensure_ascii=False, separators=(",", ":")).encode()).hexdigest()
    if report.get("collector_sha256") != digest:
        raise ValueError("Node execution identity differs from collector fingerprint")
    return identity


def validate_engine_options(engine, variant):
    if "engine_options_json" not in variant:
        return
    text = variant["engine_options_json"]
    if engine != "merman" or not isinstance(text, str) or not text.strip():
        raise ValueError("engine Options JSON requires a Merman variant and nonempty text")

    def invalid_number(token):
        raise ValueError(f"invalid JSON number: {token}")

    options = json.loads(text, parse_constant=invalid_number)
    if not isinstance(options, dict):
        raise ValueError("engine Options JSON requires a JSON object")
    site = options.get("site_config", {})
    if "site_layout" in variant and (not isinstance(site, dict) or "layout" in site):
        raise ValueError("site layout conflicts with engine Options JSON site_config.layout")


def realized_svg(row, index):
    """Return a producer and layout only when the probe agrees with the plan."""
    facts, plans = row.get("realized"), row.get("layout_plans")
    if any(not isinstance(items, list) or len(items) != len(row["requests"]) for items in (facts, plans)):
        return None
    fact, plan = facts[index], plans[index]
    if not isinstance(fact, dict) or fact.get("status") != "recorded" or not isinstance(plan, dict):
        return None
    caps, diagram = plan.get("required_capability_ids"), plan.get("diagram_type")
    if (not isinstance(caps, list) or not all(isinstance(cap, str) for cap in caps)
            or not isinstance(diagram, str) or not diagram):
        return None
    layouts = [cap[7:] for cap in caps if cap.startswith("layout-")]
    layout = layouts[0] if layouts else "tidy-tree" if diagram == "mindmap" else "fixed"
    profiles = {"compact": "native-compact", "parity": "mermaid-v12-parity"}
    profile = fact.get("svg_profile")
    if (len(layouts) > 1 or not layout or layout != fact.get("layout") or not isinstance(profile, str)
            or profile not in profiles or profiles[profile] != fact.get("output_profile")):
        return None
    return profile, layout, diagram


def _json_values_equal(left, right):
    """Compare decoded JSON values: keep bools distinct from numbers, compare finite numbers by value."""
    if type(left) is bool or type(right) is bool:
        return type(left) is type(right) and left == right
    if isinstance(left, (int, float)) and isinstance(right, (int, float)):
        return isfinite(left) and isfinite(right) and left == right
    if type(left) is not type(right):
        return False
    if isinstance(left, list):
        return len(left) == len(right) and all(_json_values_equal(a, b) for a, b in zip(left, right))
    if isinstance(left, dict):
        return left.keys() == right.keys() and all(_json_values_equal(left[k], right[k]) for k in left)
    return left == right


def verify_svg_equivalence(left, right, observed):
    """Verify each planned occurrence across both cold runs and every warm sample.

    Returns `(reason_code, message)` when equivalence fails, or `(None, None)` when verified.
    """
    for index in range(len(left["requests"])):
        actual = realized_svg(left, index)
        other = realized_svg(right, index)
        if not actual or not other:
            return "unverified-equivalence", f"Unverified SVG producer or layout at request {index + 1}."
        if actual != other:
            return "producer-or-layout-mismatch", f"Different SVG producer or layout at request {index + 1}."
        signature = None
        for batches in observed:
            if not batches:
                return "missing-evidence", f"Missing SVG measurements at request {index + 1}."
            for batch in batches:
                result = batch["results"][index]
                digest, size = result.get("output_sha256"), result.get("output_bytes")
                if (result["status"] != "ok" or type(size) is not int or size <= 0
                        or not isinstance(digest, str) or not re.fullmatch("[0-9a-f]{64}", digest)):
                    return "unverified-equivalence", f"Unverified SVG bytes at request {index + 1}."
                if signature is not None and signature != (digest, size):
                    return "different-svg", f"Declared equivalent variants returned different SVG bytes at request {index + 1}."
                signature = digest, size
    return None, None


def same_svg_contract(left, right):
    """Bridge, buffer and preparation costs can differ with identical rendering settings."""
    def parts(report):
        variant = report.get("variant", {})
        options = json.loads(variant.get("options_json") or "{}")
        engine_options = json.loads(variant["engine_options_json"]) if "engine_options_json" in variant else None
        omitted = bool(variant and variant.get("options_json") is None and not variant.get("direct_id") and not variant.get("api"))
        key = (report["package"], report["version"], report["backend"], variant.get("site_layout"),
               omitted, report.get("mermaid_output_mode"))
        return key, [engine_options, options]
    left_key, left_settings = parts(left)
    right_key, right_settings = parts(right)
    return left_key == right_key and _json_values_equal(left_settings, right_settings)


def matching_protocol(products, collectors):
    protocols = [p.get("protocol_sha256") for p in products]
    if any(protocols):
        return bool(protocols[0]) and protocols[0] == protocols[1]
    return bool(collectors[0]) and collectors[0] == collectors[1]


def node_expected_layout_capabilities(diagram_type, site_layout):
    for rule in _WORKLOADS["node_fixed_layouts"]:
        if diagram_type in rule["diagram_types"] and (
            "site_layouts" not in rule or site_layout in rule["site_layouts"]
        ):
            return rule["required_capability_ids"]
    return [f"layout-{site_layout}"]


def valid_node_variant_label(label):
    return (isinstance(label, str)
            and re.fullmatch(r"[A-Za-z0-9](?:[A-Za-z0-9_.-]{0,62}[A-Za-z0-9_-])?", label) is not None
            and re.fullmatch(r"CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9]", label.split(".")[0], re.IGNORECASE) is None)


def product_label(product):
    if "variant" in product:
        return product["variant"]["label"]
    return product["engine"]


def expected_outcome(request):
    outcome = request.get("expected_outcome", "draw")
    if outcome not in EXPECTED_OUTCOMES:
        raise ValueError(f"invalid expected_outcome: {outcome!r}")
    return outcome


def node_worker_failures(report):
    """Only an ordered row for every planned worker can account for a failed collection."""
    if "failed_scenario" in report:
        raise ValueError("incomplete Node plan after a failed scenario")
    if report.get("error"):
        raise ValueError(report["error"])
    rows = report.get("scenarios")
    if not isinstance(rows, list) or not all(isinstance(row, dict) for row in rows):
        raise ValueError("expected Node scenario rows")
    count = report.get("planned_scenarios")
    if "planned_scenarios" in report and (type(count) is not int or count != len(rows)):
        raise ValueError("incomplete Node scenario sequence")
    failures = []
    for i, row in enumerate(rows):
        if count is not None and (type(row.get("index")) is not int or row["index"] != i):
            raise ValueError("unordered Node scenario sequence")
        if "status" not in row:
            continue
        requests = row.get("requests")
        if (count is None or row["status"] not in ("failed", "timeout")
                or not isinstance(requests, list) or not requests
                or type(row.get("unmeasured_requests")) is not int or row["unmeasured_requests"] != len(requests)
                or not isinstance(row.get("error"), str) or not row["error"]
                or row.get("init_ms") is not None or row.get("first_render_ms") is not None
                or row.get("cold_batch") is not None or row.get("warm_samples") != []):
            raise ValueError("invalid unmeasured Node scenario")
        failures.append({key: row[key] for key in ("index", "id", "status", "error")})
    status = report.get("status")
    if status not in (None, "ok", "failed") or bool(failures) != (status == "failed"):
        raise ValueError("incomplete Node plan or inconsistent worker failures")
    return failures


def _artifact_identity(report, scope, roles):
    identity = report.get("artifact_identity")
    if identity is None:
        return dict(scope=scope, status="unknown", files=[], reason="This collector did not record product files")
    if (not isinstance(identity, dict) or identity.get("scope") != scope
            or identity.get("status") not in ("recorded", "unknown")):
        raise ValueError("invalid product artifact identity")
    files = identity.get("files")
    if not isinstance(files, list) or any(
        not isinstance(file, dict) or not isinstance(file.get("path"), str) or not file["path"]
        or type(file.get("bytes")) is not int or file["bytes"] < 0
        or not isinstance(file.get("sha256"), str) or not re.fullmatch("[0-9a-f]{64}", file["sha256"])
        for file in files
    ):
        raise ValueError("invalid product artifact file evidence")
    if identity["status"] == "recorded" and [file.get("role") for file in files] != roles:
        raise ValueError("incomplete product artifact identity")
    if identity["status"] == "unknown" and not (isinstance(identity.get("reason"), str) and identity["reason"].strip()):
        raise ValueError("unknown product artifact identity needs a reason")
    return identity


def _product(report, node):
    engine = report["engine"]
    if node:
        package = report.get("package", {})
        product = NODE_PRODUCTS.get(engine, {})
        name, version = package.get("name"), package.get("version")
        backend = (product.get("backend") if name == product.get("package")
                   else product.get("alternatives", {}).get(name))
        if (
            not backend or report.get("backend") != backend
            or not isinstance(version, str) or not version
            or ("major" in product and version.partition(".")[0] != str(product["major"]))
        ):
            raise ValueError("unrecognized Node package, version, backend or render API")
        roles = {"napi": ["native-addon"], "node-wasm": ["wasm-glue", "wasm-module"], "javascript": []}[backend]
        identity = _artifact_identity(report, "node-entry-and-transport" if roles else "node-entry", ["entry", *roles])
        if identity["status"] == "recorded":
            entry = identity["files"][0]
            if (package.get("entry", entry["path"]) != entry["path"]
                    or package.get("entry_sha256", entry["sha256"]) != entry["sha256"]):
                raise ValueError("product artifact evidence differs from the Node entry")
        variant = report.get("variant")
        if "variant" in report:
            if (not isinstance(variant, dict) or variant.keys() - {"site_layout", "direct_id", "api", "engine_options_json"} != {"label", "options_json"}
                    or not valid_node_variant_label(variant["label"])):
                raise ValueError("invalid Node variant identity")
            validate_engine_options(engine, variant)
            options = variant["options_json"]
            if options is not None and (engine != "merman" or not isinstance(options, str) or not options.strip()):
                raise ValueError("explicit Options JSON requires a Merman variant")
            if "direct_id" in variant and (variant["direct_id"] is not True or engine != "merman" or options is not None):
                raise ValueError("direct diagram IDs require a Merman variant without Options JSON")
            if "api" in variant and (engine != "merman" or variant["api"] not in MERMAN_APIS):
                raise ValueError("invalid Merman API")
            if "site_layout" in variant and (engine != "merman" or variant["site_layout"] not in SITE_LAYOUTS):
                raise ValueError("a site layout requires a Merman variant and a supported backend")
        return dict(
            engine=engine,
            package=name,
            version=version,
            entry_sha256=package.get("entry_sha256"),
            artifact_identity=identity,
            backend=backend,
            render_api=report["render_api"],
            **execution_identity(report),
            node_project=report.get("node_project"),
            **({"variant": variant} if variant else {}),
        )
    if not report.get("version") or report.get("version_probe", {}).get("status") != "ok":
        raise ValueError(f"missing verified CLI version for {engine}")
    fields = ("engine", "version", "binary", "font_files", "extra_args", "render_environment")
    product = {key: report.get(key) for key in fields}
    prefix = report.get("command_prefix") or []
    roles = ["executable", "script"] if len(prefix) > 1 else ["executable"]
    identity = _artifact_identity(report, "command-prefix", roles)
    if identity["status"] == "recorded":
        expected_paths = [prefix[0], prefix[-1]] if len(prefix) > 1 else prefix
        if not isinstance(prefix, list) or [file["path"] for file in identity["files"]] != expected_paths:
            raise ValueError("product artifact evidence differs from the CLI command prefix")
    product.update(artifact_identity=identity, command_prefix=report.get("command_prefix"))
    if report.get("format") == "png":
        product["png_decoder"] = report.get("png_decoder")
    return product


def _output(results, node, png, outcome="draw"):
    if not results:
        return dict(state="unmeasured", statuses=["not-measured"], output_bytes=[])
    if any(not isinstance(r, dict) or not isinstance(r.get("status"), str) or not r["status"]
           or r.get("expected_outcome", outcome) != outcome for r in results):
        raise ValueError(f"invalid collector result for expected_outcome {outcome!r}")
    if outcome == "draw" and any(r["status"] == "ok" and r.get("output_class", "draw") != "draw" for r in results):
        raise ValueError("draw result has an incompatible output_class")
    size, digest = ("output_bytes", "output_sha256") if node else ("bytes", "sha256")
    statuses = sorted({r["status"] for r in results})
    sizes = {r.get(size) for r in results}
    hashes = {r.get(digest) for r in results}
    summary = dict(statuses=statuses, output_bytes=sorted(n for n in sizes if n is not None))
    dimensions = set()
    if png:
        dimensions = {(r.get("width"), r.get("height")) for r in results}
        summary["dimensions_px"] = [list(d) for d in sorted(d for d in dimensions if None not in d)]

    measurements = sizes | {n for d in dimensions for n in d}
    identified = all(isinstance(h, str) and h for h in hashes) and all(
        type(n) is int and n > 0 for n in measurements
    )
    if statuses == ["expected-rejection"]:
        state = "expected-rejection"
    elif "ok" not in statuses:
        state = "missing"
    elif len(statuses) > 1:
        state = "intermittent"
    elif len(results) < 2 or not identified:
        state = "unverified-output"
    elif len(hashes) > 1 or len(sizes) > 1 or len(dimensions) > 1:
        state = "unstable-output"
    else:
        state = "stable"
        # Historical draw checks already required paint. Other policies need the reader's verdict.
        default = "draw" if outcome == "draw" else None
        kind = results[0].get("output_class", default)
        if kind in ("draw", "empty") and all(r.get("output_class", default) == kind for r in results):
            summary["output_class"] = kind
    return dict(state=state, **summary)


def _ms(value):
    if type(value) not in (int, float) or not isfinite(value) or value < 0:
        raise ValueError(f"invalid elapsed milliseconds: {value!r}")
    return value


def _timing(timed_batches, measure, allow_ratio):
    left, right = (median(_ms(measure(batch)) for batch in batches) for batches in timed_batches)
    return dict(
        left=left,
        right=right,
        right_over_left=right / left if allow_ratio and min(left, right) > 0 else None,
    )


def _scenario(left, right, node, png, samples, allow_ratio, drawings, *, identical_svg=False, declared_equivalent=False):
    name = left["id"]
    planned = len(left["requests"])
    if (
        not name
        or right["id"] != name
        or left.get("index") != right.get("index")
        or not planned
        or len(right["requests"]) != planned
    ):
        raise ValueError(f"different or empty scenario selection at {name!r}")

    timed, observed, worker_failures = [], [], {}
    for side, row in (("left", left), ("right", right)):
        if node and "status" in row:
            worker_failures[side] = {key: row[key] for key in ("status", "error")}
            timed.append([])
            observed.append([])
            continue
        batches = row.get("warm_samples" if node else "batches")
        if not isinstance(batches, list) or len(batches) != samples:
            raise ValueError(f"incomplete samples in {name!r}")
        all_batches = [row.get("cold_batch"), *batches] if node else batches
        if any(not isinstance(b, dict) or not isinstance(b.get("results"), list) or len(b["results"]) != planned
               for b in all_batches):
            raise ValueError(f"incomplete sample or request sequence in {name!r}")
        timed.append(batches)
        observed.append(all_batches)

    requests, timing_groups = [], {}
    completed = stable = rejections = 0
    different_svg = False
    topology_issue = False
    if identical_svg and left.get("realized") != right.get("realized"):
        identical_svg = False
    # Older raw reports omit the request flag. An audit binds the declared indices to the plan.
    declared = {case["request_index"] for side in drawings.values() for case in side.get("cases", [])}
    for i, (a, b) in enumerate(zip(left["requests"], right["requests"])):
        keys = ("fixture", "diagram_id", "source_sha256")
        same_labels = a.get("expected_labels", []) == b.get("expected_labels", [])
        outcome = expected_outcome(a)
        drawing_required = a.get("drawing_required", i in declared)
        if (a.get("expected_topology") != b.get("expected_topology") or not same_labels or outcome != expected_outcome(b)
                or type(drawing_required) is not bool or drawing_required is not b.get("drawing_required", i in declared)
                or (i in declared and not drawing_required)
                or any(not a.get(k) or a[k] != b.get(k) for k in keys)):
            raise ValueError(f"different request identity in {name!r} at index {i}")
        outputs = [_output([batch["results"][i] for batch in side], node, png, outcome) for side in observed]
        for output in outputs:
            if ((outcome == "reject" and "ok" in output["statuses"])
                    or (outcome != "reject" and "expected-rejection" in output["statuses"])):
                raise ValueError(f"collector status disagrees with expected_outcome in {name!r} at index {i}")
        request = dict(
            fixture=a["fixture"], diagram_id=a["diagram_id"], source_sha256=a["source_sha256"], expected_outcome=outcome,
            left=outputs[0], right=outputs[1],
        )
        if a.get("expected_labels"):
            request["expected_labels"] = a["expected_labels"]
        if drawing_required:
            request["drawing_required"] = True
        if "expected_topology" in a:
            request["expected_topology"] = a["expected_topology"]
        requests.append(request)
        if all(output["statuses"] == ["ok"] for output in outputs):
            completed += 1
        if all(output["state"] == "expected-rejection" for output in outputs):
            rejections += 1
        if all(output["state"] == "stable" for output in outputs):
            stable += 1
            if node:
                topologies = [batch["results"][i].get("topology") for side in observed for batch in side]
                expected = a.get("expected_topology") or topologies[0]
                if expected or any(topologies):
                    topology_issue |= (not isinstance(expected, dict) or not expected.get("nodes")
                                       or any(item != expected for item in topologies))
            if identical_svg:
                first, second = (side[0]["results"][i] for side in observed)
                different_svg |= (first["output_sha256"], first["output_bytes"]) != (
                    second["output_sha256"], second["output_bytes"],
                )
            kind = outputs[0].get("output_class")
            if outcome in ("draw", "allow-empty") and kind and kind == outputs[1].get("output_class"):
                timing_groups.setdefault((outcome, kind), []).append(i)

    result = dict(
        id=name,
        planned_requests=planned,
        common_completed=completed,
        common_stable=stable,
        common_expected_rejections=rejections,
        requests=requests,
        common_render_ms=None,
        complete_batch_ms=None,
    )
    if declared_equivalent:
        reason_code, reason = verify_svg_equivalence(left, right, observed)
        result["svg_equivalence"] = "unverified" if reason else "verified"
        if reason:
            result["ratio_withheld_code"] = reason_code
            result["ratio_withheld_reason"] = reason
            allow_ratio = False
    if worker_failures:
        result["worker_failures"] = worker_failures
    if topology_issue:
        result["ratio_withheld_code"] = "topology-mismatch"
        result["ratio_withheld_reason"] = "SVG topology unavailable or different."
        allow_ratio = False
    if different_svg:
        result["ratio_withheld_code"] = "different-svg"
        result["ratio_withheld_reason"] = "Equivalent rendering settings returned different SVG bytes."
        allow_ratio = False
    if any(r.get("drawing_required") for r in requests):
        checks = {side: audit.get("status", "not-checked") for side, audit in drawings.items()}
        result["drawing_checks"] = checks
        required = [i for i, r in enumerate(requests) if r.get("drawing_required")]
        for side, audit in drawings.items():
            if checks[side] != "passed":
                continue
            cases = audit.get("cases", [])
            if ([c.get("request_index") for c in cases] != required
                    or any(c.get("status") != "passed" or not c.get("facts")
                           or any(f.get("status") != "passed" for f in c["facts"]) for c in cases)
                    or audit.get("facts") != sum(len(c["facts"]) for c in cases)
                    or audit.get("occurrences") != len(required)):
                checks[side] = "unavailable"
        allow_ratio = allow_ratio and all(s == "passed" for s in checks.values())
    result["render_timing_groups"] = []
    for (outcome, kind), indices in timing_groups.items():
        def render_ms(batch):
            return sum(_ms(batch["results"][i]["elapsed_ms"]) for i in indices)

        timing = _timing(timed, render_ms, allow_ratio)
        result["render_timing_groups"].append(dict(
            expected_outcome=outcome, output_class=kind, request_indices=indices, render_ms=timing,
        ))
        if len(timing_groups) == 1:
            result["common_render_ms"] = timing
        if len(indices) == planned:
            wall = "complete_batch_ms" if node else "wall_ms"
            result["complete_batch_ms"] = _timing(timed, lambda batch: batch[wall], allow_ratio)
    return result


def compare_reference(left: dict, right: dict, *, drawing_products=None, declared_equivalent=False) -> dict:
    """Use warm Node batches (cold also checks identity) or fresh CLI processes per request.

    common_completed counts requests that passed every adapter check on both sides. common_stable
    also requires repeat output identity within each product. Sum request times per warm sample
    within each matching reviewed output class. A complete-batch time requires that one class
    covers the entire plan row. Expected rejections have their own count. Ratios divide right by left.
    """
    for key in ("schema_version", "surface", "plan_sha256", "host", "process_lifecycle", "samples"):
        if not left.get(key) or left[key] != right.get(key):
            raise ValueError(f"incompatible reports: {key}")
    surface, host, samples = left["surface"], left["host"], left["samples"]
    if left["schema_version"] != 1 or surface not in ("node", "cli"):
        raise ValueError("expected schema_version 1 Node or CLI reports")
    if not isinstance(host, dict) or not all(host.get(k) for k in ("hostname", "platform", "arch")):
        raise ValueError("host must identify a hostname, platform and architecture")
    if type(samples) is not int or samples < 1:
        raise ValueError("samples must be a positive integer")

    node = surface == "node"
    if left.get("timeout_seconds") != right.get("timeout_seconds"):
        raise ValueError(f"incompatible {surface} timeout_seconds")
    if node:
        for report in (left, right):
            node_worker_failures(report)
    engines = {left.get("engine"), right.get("engine")}
    variants = sum("variant" in report for report in (left, right)) if node else 0
    if node:
        valid_pair = engines <= NODE_PRODUCTS.keys() and (variants == 2 or (variants == 0 and len(engines) == 2))
    else:
        valid_pair = engines == {"merman", "mmdc"}
    if not valid_pair:
        raise ValueError(f"incompatible {surface} engine pair")
    field = "output_format" if node else "format"
    fmt = left.get(field)
    formats = ("svg",) if node else ("svg", "png")
    if fmt != right.get(field) or fmt not in formats:
        raise ValueError(f"incompatible {surface} output format")
    if left["process_lifecycle"] != ("fresh-per-scenario" if node else "fresh-process-per-diagram"):
        raise ValueError(f"unexpected {surface} process_lifecycle")

    products = [_product(report, node) for report in (left, right)]
    if variants and product_label(products[0]).casefold() == product_label(products[1]).casefold():
        raise ValueError("Node comparison requires distinct variant labels")
    withheld = None
    if node and any(engine.startswith("mermaid-v13") for engine in engines):
        project = left.get("node_project")
        files = project.get("digests") if isinstance(project, dict) else None
        if (not isinstance(files, dict) or not files.get("package.json") or len(files) < 2
                or not project.get("cwd") or project != right.get("node_project")):
            withheld = "Mermaid v13 discovers plugins in the consumer project. Run both products from the same project and dependency lock."
    elif not node:
        environments = [p["render_environment"] for p in products]
        browser_locations = {"PUPPETEER_CACHE_DIR", "PUPPETEER_EXECUTABLE_PATH"}
        if (
            any(p["font_files"] != [] or p["extra_args"] != [] for p in products)
            or not isinstance(environments[0], dict)
            or environments[0] != environments[1]
            or set(environments[0]) - browser_locations
        ):
            withheld = "Equivalent defaults cannot be established from CLI font files, extra arguments or environment."

    rows = left["scenarios"]
    if not rows or len(rows) != len(right["scenarios"]):
        raise ValueError("different or empty scenario selection")
    settings = "explicit, different or unknown" if withheld else "renderer defaults"
    if variants:
        settings = "declared Node variants"
    if declared_equivalent:
        if not node or variants != 2 or engines != {"merman"}:
            raise ValueError("SVG equivalence requires two named Merman variants")
        if any(report.get("diagram_id_mode") != "plan" for report in (left, right)):
            raise ValueError("SVG equivalence requires plan diagram IDs")
        settings = "declared equivalent Node variants"
    identical_svg = node and same_svg_contract(*products)
    if node and all(engine.startswith("mermaid-v13") for engine in engines):
        if products[0].get("mermaid_output_mode") != products[1].get("mermaid_output_mode"):
            withheld = "Mermaid output modes differ."
    collectors = [report.get("collector_sha256") for report in (left, right)]
    if not matching_protocol(products, collectors):
        reason = "The collector or its output checks differ or lack a recorded fingerprint."
        withheld = f"{withheld} {reason}" if withheld else reason
    unknown = [product_label(p) for p in products if p["artifact_identity"]["status"] == "unknown"]
    if unknown:
        reason = f"Product artifact identity is unknown for {', '.join(unknown)}."
        withheld = f"{withheld} {reason}" if withheld else reason
    if fmt == "png":
        decoder = products[0]["png_decoder"]
        if (not isinstance(decoder, dict) or not decoder.get("name") or not decoder.get("version")
                or decoder != products[1]["png_decoder"]):
            reason = "The reports need matching PNG decoder identities to compare verified pixel content."
            withheld = f"{withheld} {reason}" if withheld else reason
    drawing_products = drawing_products or {}
    scenarios = []
    for a, b in zip(rows, right["scenarios"]):
        drawings = {
            side: drawing_products.get(product_label(product), {}).get(a["id"], {})
            for side, product in zip(("left", "right"), products, strict=True)
        }
        scenarios.append(_scenario(a, b, node, fmt == "png", samples, withheld is None, drawings,
                                   identical_svg=identical_svg, declared_equivalent=declared_equivalent))
    return dict(
        schema_version=1,
        classification="diagnostic",
        surface=surface,
        format=fmt,
        host=host,
        plan_sha256=left["plan_sha256"],
        left=products[0],
        right=products[1],
        collector_sha256={"left": collectors[0], "right": collectors[1]},
        samples=samples,
        timing_samples="warm batches" if node else "fresh process per diagram",
        render_settings=settings,
        output_scope="Merman native rasterization and mmdc browser screenshots use each renderer's fonts and dimensions"
        if fmt == "png"
        else "SVG at each renderer's font and layout settings",
        ratio_withheld_reason=withheld,
        scenarios=scenarios,
    )
