#!/usr/bin/env python3
"""Measure Merman's downstream Cargo recipes and verify the public scenario receipt."""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import hashlib
import ipaddress
import json
import math
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from typing import Optional


ROOT = Path(__file__).resolve().parents[1]
PROBE = ROOT / "scripts/scenario_tier_probe.rs"
WEB_PROBE = ROOT / "scripts/scenario_tier_probe.mjs"
DESCRIPTOR = ROOT / "capabilities/artifact-profiles-v2.json"
FONTS = ROOT / "crates/merman-export/assets/fonts"
WASM_TARGET = "wasm32-unknown-unknown"
WASM_OPT_FLAGS = ("-O", "--skip-pass=constraint-analysis", "--inline-max-combined-binary-size=65536", "--strip-debug")
WASM_TOOLS = ("wasm-bindgen", "wasm-opt", "gzip", "brotli", "node")
PROBE_FEATURES = ("analyze", "ascii", "draw-list", "lean-svg", "parity-svg", "auto-svg", "direct-export")
SCHEMA = "scenario-tiers-v1"
WARMUPS = 5
WARM_SAMPLES = 30
COLD_SAMPLES = 5
NOT_MEASURED = "not_measured"
FORBIDDEN = (
    "html5ever", "cssparser", "icu_normalizer", "url", "idna", "quick-xml",
    "pulldown-cmark", "roughr-merman", "merman-layout-elk",
)
CLOSURE_EDGES = {"runtime": "normal,no-proc-macro", "normal": "normal", "normal_build": "normal,build"}
NATIVE_SIZE_TIERS = {"T0", "T1a", "T2a", "T2b", "T3a", "T6"}
CORE_NINE = ("flowchart", "sequence", "class", "state", "er", "kanban", "packet", "quadrant-chart", "xychart")


class ScenarioError(ValueError):
    """The measurement or its public projection could not be verified."""


@dataclass(frozen=True)
class Case:
    operation: str
    fixture: str

    @property
    def key(self) -> str:
        return f"{self.operation}/{self.fixture}"


@dataclass(frozen=True)
class Tier:
    name: str
    audience: str
    features: tuple[str, ...]
    cases: tuple[Case, ...]
    web_profile: Optional[str] = None
    default_features: bool = False

    @property
    def package(self) -> str:
        return "merman-wasm" if self.web_profile else "merman"

    @property
    def short_id(self) -> str:
        return self.name.split("-", 1)[0]

    def target(self, native_target: str) -> str:
        return WASM_TARGET if self.web_profile else native_target

    def cargo_args(self) -> list[str]:
        return ["-p", self.package, *feature_args(self.default_features, self.features)]

    def recipe(self, native_target: str) -> dict:
        return {
            "package": self.package,
            "target": self.target(native_target),
            "cargo_profile": "wasm-size" if self.web_profile else "release",
            "default_features": self.default_features,
            "features": list(self.features),
        }


def scenarios() -> tuple[Tier, ...]:
    profiles = {profile["id"]: profile["cargo"] for profile in load_json(DESCRIPTOR.read_text())["profiles"]}

    def rust(name, audience, features, *pairs, default=False):
        return Tier(name, audience, tuple(filter(None, features.split(","))), tuple(Case(*p) for p in pairs),
                    default_features=default)

    def web(name, audience, profile, *pairs):
        cargo = profiles[profile]
        if (cargo["package"], cargo["profile"], cargo["build_target"]["triples"]) != (
            "merman-wasm", "wasm-size", [WASM_TARGET],
        ):
            raise ScenarioError(f"Unexpected Cargo recipe for {profile}")
        return Tier(name, audience, tuple(cargo["features"]), tuple(Case(*p) for p in pairs), profile,
                    cargo["default_features"])

    return (
        rust("T0-analysis", "Parser, linter, LSP and CI", "all-diagrams,analysis", ("analyze", "flowchart-20")),
        rust("T1a-tui-flowchart", "Flowchart in a terminal or agent CLI", "diagram-flowchart,ascii", ("ascii", "flowchart-20")),
        rust("T1b-tui-all", "Terminal or agent CLI with all diagram parsers", "all-diagrams,ascii",
             ("ascii", "flowchart-20"), ("ascii", "sequence-50")),
        rust("T2a-vector-lean-flowchart", "Flowchart in a native UI", "lean-flowchart,layout-shoal-flat,lean-draw-list",
             ("draw-list", "flowchart-20"), ("draw-list", "flowchart-200")),
        rust("T2b-vector-core9", "Nine DrawList families in a native UI",
             ",".join([*(f"diagram-{family}" for family in CORE_NINE), "layout-shoal", "draw-list"]),
             ("draw-list", "flowchart-20-matched"), ("draw-list", "sequence-50-classic"),
             *(("draw-list", family) for family in CORE_NINE[2:])),
        rust("T2c-vector-all34", "DrawList with all diagram parsers", "all-diagrams,layout-shoal,draw-list",
             ("draw-list", "kanban"), ("draw-list", "xychart")),
        rust("T3a-compact-svg-lean-flowchart", "Compact Flowchart SVG for SSGs and servers",
             "lean-flowchart,layout-shoal-flat,lean-compact-svg", ("lean-svg", "flowchart-20"), ("lean-svg", "flowchart-200")),
        rust("T3b-auto-fast-all34", "Automatic SVG for SSGs and servers", "all-diagrams,svg,layout-shoal,native-compact,parity-svg",
             ("auto-svg", "flowchart-20"), ("auto-svg", "flowchart-200"), ("auto-svg", "sequence-50"),
             ("auto-parity-fallback", "flowchart-20-html"),
             ("compact-svg", "flowchart-20-matched"), ("parity-svg", "flowchart-20-matched")),
        rust("T4-document-export-directpaint", "Document, book and slide export",
             "all-diagrams,svg,layout-shoal,native-compact,png,jpeg,pdf,outlined-svg,bundled-fonts",
             ("direct-png", "flowchart-20"), ("direct-pdf", "flowchart-20")),
        web("T5a-web-slim-flowchart", "Progressive browser Flowchart", "web-slim-flowchart", ("lean-svg", "flowchart-20")),
        web("T5b-web-slim-sequence", "Progressive browser Sequence", "web-slim-sequence", ("lean-svg", "sequence-50")),
        web("T5c-web-full", "Full browser editor or AI chat", "web-full", ("parity-svg", "flowchart-20"), ("parity-svg", "sequence-50")),
        rust("T6-parity-default", "Mermaid v12 parity", "all-diagrams,svg,parity-svg,rough-svg,layout-mermaid-legacy",
             ("parity-svg", "flowchart-20"), ("parity-svg", "flowchart-200"), ("parity-svg", "sequence-50"),
             default=False),
    )


def corpus() -> dict[str, str]:
    def flowchart(nodes):
        lines = ["flowchart TD", "n0[Step 0]"]
        lines.extend(f"n{(node - 1) // 2} --> n{node}[Step {node}]" for node in range(1, nodes))
        return "\n".join(lines) + "\n"

    def classic(body, settings="", *, shoal=False):
        layout = "  layout: shoal\n" if shoal else ""
        return f"---\nconfig:\n{layout}  theme: default\n  look: classic\n  htmlLabels: false\n" + settings + "---\n" + body

    sequence = "sequenceDiagram\nparticipant Client\nparticipant Server\n" + "".join(
        f"{direction}: Message {index + 1}\n"
        for index in range(50)
        for direction in ["Client->>Server" if index % 2 == 0 else "Server-->>Client"]
    )
    return {
        "flowchart-20": flowchart(20),
        "flowchart-200": flowchart(200),
        "flowchart-20-matched": classic(flowchart(20), "  flowchart:\n    htmlLabels: false\n    curve: linear\n", shoal=True),
        "flowchart-20-html": "---\nconfig:\n  htmlLabels: true\n  flowchart:\n    htmlLabels: true\n---\n" + flowchart(20),
        "sequence-50": sequence,
        "sequence-50-classic": classic(sequence),
        "class": classic("classDiagram\nAlpha --> Beta : uses\n", "  class:\n    htmlLabels: false\n", shoal=True),
        "state": classic("stateDiagram-v2\nAlpha --> Beta : next\n", "  state:\n    htmlLabels: false\n", shoal=True),
        "er": classic("erDiagram\nAlpha ||--o{ Beta : owns\n", shoal=True),
        "kanban": classic("kanban\n  ready[Ready]\n    draft[Draft chapter]\n  done[Done]\n    proof[Check layout]\n"),
        "packet": classic('packet-beta\ntitle Transport header\n0-3: "Flags"\n4-31: "Payload length"\n'),
        "quadrant-chart": classic("quadrantChart\nx-axis Low effort --> High effort\ny-axis Low value --> High value\nSearch: [0.22, 0.74]\n"),
        "xychart": classic('xychart\nx-axis [Q1, Q2, Q3]\ny-axis "Items" 0 --> 10\nbar [2, 5, 7]\nline [3, 7, 9]\n'),
    }


def feature_args(default_features, features):
    args = [] if default_features else ["--no-default-features"]
    if features:
        args.extend(["--features", ",".join(features)])
    return args


def file_sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def json_sha256(data):
    return hashlib.sha256(json.dumps(data, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def input_record(tiers, native_target, rustc):
    inputs = {
        "cargo_lock_sha256": file_sha256(ROOT / "Cargo.lock"),
        "corpus_sha256": json_sha256(corpus()),
        "recipe_sha256": json_sha256({
            "recipes": [(tier.name, tier.recipe(native_target), [case.key for case in tier.cases]) for tier in tiers],
            "probe": file_sha256(PROBE),
            "web_probe": file_sha256(WEB_PROBE),
            "cousine": [file_sha256(FONTS / f"Cousine-{style}.ttf") for style in ("Regular", "Bold", "Italic")],
            "wasm_opt_flags": WASM_OPT_FLAGS,
            "samples": [COLD_SAMPLES, WARMUPS, WARM_SAMPLES],
        }),
        "native_target": native_target,
        "rustc": rustc,
    }
    return dict(inputs, sha256=json_sha256(inputs))


def run(args, *, env=None, binary=False, timeout=1800, merge_stderr=False):
    result = subprocess.run(args, cwd=ROOT, env=env, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT if merge_stderr else None,
                            text=not binary, check=False, timeout=timeout)
    if result.returncode:
        raise ScenarioError(f"{Path(args[0]).name} failed with exit code {result.returncode}")
    return result.stdout


def toolchain():
    facts = dict(line.split(": ", 1) for line in run(["rustc", "-Vv"]).splitlines() if ": " in line)
    return facts["host"], facts["release"]


def extract_licenses(packages):
    """Return observed Cargo SPDX expressions, normalizing the legacy slash syntax."""
    return sorted({(package.get("license") or "UNDECLARED").replace("/", " OR ") for package in packages})


def license_terms(expressions):
    return {term for expression in expressions for term in re.findall(r"[\w.+-]+", expression)} - {"AND", "OR", "WITH"}


def package_index(metadata):
    by_name_version = {}
    for package in metadata["packages"]:
        by_name_version.setdefault((package["name"], package["version"]), []).append(package)
    return by_name_version


def tree_packages(text, metadata_index):
    selected = {}
    for line in text.splitlines():
        match = re.fullmatch(r"([\w-]+) v(\S+)(?: \(((?!\*\))[^)]+)\))?(?: \(\*\))?", line)
        if match is None:
            raise ScenarioError("Unrecognized Cargo tree package line")
        name, version, location = match.groups()
        candidates = metadata_index.get((name, version), [])
        if len(candidates) > 1:
            if location is None:
                candidates = [package for package in candidates if (package["source"] or "").startswith("registry+")]
            elif "://" in location:
                candidates = [package for package in candidates if (package["source"] or "").startswith(f"git+{location}")]
            else:
                manifest = Path(location) / "Cargo.toml"
                candidates = [package for package in candidates if Path(package["manifest_path"]) == manifest]
        if len(candidates) != 1:
            raise ScenarioError(f"Ambiguous Cargo package identity for {name} {version}")
        package = candidates[0]
        selected[package["id"]] = package
    if not selected:
        raise ScenarioError("Cargo returned an empty dependency tree")
    return selected


def collect_closures(tiers, native_target):
    metadata_by_tier = {}
    results = {}
    for tier in tiers:
        target = tier.target(native_target)
        # Metadata resolves the workspace. Select the tier's package-qualified features
        # so optional dependencies in the tree also have resolved package identities.
        features = [f"{tier.package}/{feature}" for feature in tier.features]
        metadata = load_json(run([
            "cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target,
            *feature_args(tier.default_features, features),
        ]))
        metadata_by_tier[tier.name] = metadata
        index = package_index(metadata)
        graphs = {
            key: tree_packages(run([
                "cargo", "tree", "--locked", *tier.cargo_args(), "--target", target, "--edges", edges,
                "--prefix", "none", "--format", "{p}", "--color", "never",
            ]), index)
            for key, edges in CLOSURE_EDGES.items()
        }
        runtime = graphs["runtime"]
        build = graphs["normal_build"]
        names = {package["name"] for package in build.values()}
        results[tier.name] = {
            "runtime_crates": len(runtime),
            "normal_crates": len(graphs["normal"]),
            "normal_build_crates": len(build),
            "third_party_runtime_crates": len(runtime.keys() - set(metadata["workspace_members"])),
            "runtime_licenses": extract_licenses(runtime.values()),
            "normal_build_licenses": extract_licenses(build.values()),
            "forbidden_deps": {name: name in names for name in FORBIDDEN},
        }
    return results, metadata_by_tier


def isolated_build_root():
    target = os.environ.get("CARGO_TARGET_DIR")
    if not target:
        raise ScenarioError("Set CARGO_TARGET_DIR to an isolated directory outside the repository")
    target = Path(target).resolve()
    if target.is_relative_to(ROOT):
        raise ScenarioError("CARGO_TARGET_DIR must be outside the repository")
    target.mkdir(parents=True, exist_ok=True)
    return target


def native_probe(tier, directory, target_dir, native_target, metadata, strip):
    operations = {case.operation for case in tier.cases}
    probe_features = sorted(operations.intersection(PROBE_FEATURES))
    if operations.intersection(("direct-png", "direct-pdf")):
        probe_features.append("direct-export")
    manifest = directory / "Cargo.toml"
    manifest.write_text(
        '[package]\nname = "scenario-tier-probe"\nversion = "0.0.0"\nedition = "2024"\n'
        '[workspace]\nresolver = "2"\n[dependencies.merman]\n'
        f'path = {json.dumps((ROOT / "crates/merman").as_posix())}\n'
        f'default-features = {str(tier.default_features).lower()}\nfeatures = {json.dumps(tier.features)}\n'
        '[features]\n' + "".join(f'{feature} = []\n' for feature in PROBE_FEATURES) +
        f'[profile.release]\nstrip = "{"symbols" if strip else "none"}"\n',
        encoding="utf-8",
    )
    (directory / "src").mkdir()
    shutil.copyfile(PROBE, directory / "src/main.rs")
    shutil.copyfile(ROOT / "Cargo.lock", directory / "Cargo.lock")
    env = dict(os.environ, CARGO_TARGET_DIR=str(target_dir), CARGO_INCREMENTAL="0", CARGO_BUILD_JOBS="4")
    # Cargo prunes the workspace lock for the standalone consumer. Reject any new identities.
    probe_metadata = load_json(run([
        "cargo", "metadata", "--offline", "--format-version", "1", "--filter-platform", native_target,
        "--manifest-path", str(manifest), "--features", ",".join(probe_features),
    ], env=env))
    locked = {package["id"] for package in metadata["packages"]}
    probe_packages = {package["id"] for package in probe_metadata["packages"]}
    if probe_packages - locked != {probe_metadata["resolve"]["root"]}:
        raise ScenarioError(f"{tier.name} resolved packages outside the workspace lock")
    run(["cargo", "build", "--locked", "--release", "--target", native_target,
         "--manifest-path", str(manifest), "--features", ",".join(probe_features)], env=env)
    executable = "scenario-tier-probe.exe" if os.name == "nt" else "scenario-tier-probe"
    binary = directory / executable
    shutil.copy2(target_dir / native_target / "release" / executable, binary)
    artifact = {"stripped_bytes": binary.stat().st_size} if strip else NOT_MEASURED
    return [str(binary)], artifact


def web_probe(tier, directory, target_dir, tools):
    env = dict(os.environ, CARGO_TARGET_DIR=str(target_dir), CARGO_INCREMENTAL="0", CARGO_BUILD_JOBS="4")
    run(["cargo", "build", "--locked", *tier.cargo_args(), "--lib", "--target", WASM_TARGET,
         "--profile", "wasm-size"], env=env)
    raw = target_dir / WASM_TARGET / "wasm-size/merman_wasm.wasm"
    run([tools["wasm-bindgen"], "--target", "web", "--out-dir", str(directory), str(raw)])
    module = directory / "merman_wasm_bg.wasm"
    stripped = directory / "stripped.wasm"
    run([tools["wasm-opt"], *WASM_OPT_FLAGS, str(module), "-o", str(stripped)])
    stripped.replace(module)
    sizes = {
        "raw_bytes": raw.stat().st_size,
        "stripped_bytes": module.stat().st_size,
        "gzip_bytes": len(run([tools["gzip"], "-n", "-9", "-c", str(module)], binary=True)),
        "brotli_bytes": len(run([tools["brotli"], "-q", "11", "-c", str(module)], binary=True)),
        "sha256": file_sha256(module),
    }
    shutil.copyfile(WEB_PROBE, directory / WEB_PROBE.name)
    (directory / "package.json").write_text('{"type":"module"}\n', encoding="utf-8")
    return [tools["node"], str(directory / WEB_PROBE.name)], sizes


def read_samples(output, count):
    rows = [tuple(map(int, row.split())) for row in output.splitlines()]
    if len(rows) != count or any(len(row) != 2 or min(row) <= 0 for row in rows):
        raise ScenarioError("Invalid sample output from scenario probe")
    return rows


def measure_case(command, case, fixture):
    args = [*command, case.operation, str(fixture)]
    cold_ns, outputs = [], set()
    for _ in range(COLD_SAMPLES):
        start = time.perf_counter_ns()
        sample = run([*args, "0", "1"], timeout=120)
        cold_ns.append(time.perf_counter_ns() - start)
        outputs.add(read_samples(sample, 1)[0][1])
    warm = read_samples(run([*args, str(WARMUPS), str(WARM_SAMPLES)], timeout=120), WARM_SAMPLES)
    outputs.update(size for _, size in warm)
    if len(outputs) != 1:
        raise ScenarioError(f"Probe output size changed across samples for {case.key}")
    times = sorted(elapsed for elapsed, _ in warm)
    return {
        "cold_median_ns": int(statistics.median(cold_ns)),
        "warm_median_ns": int(statistics.median(times)),
        "warm_p95_ns": times[math.ceil(len(times) * 0.95) - 1],
    }, outputs.pop()


def measure(tiers, *, skip_native_size=False, skip_wasm=False):
    target_dir = isolated_build_root()
    native_target, rustc = toolchain()
    inputs = input_record(tiers, native_target, rustc)
    closures, metadata = collect_closures(tiers, native_target)
    tools = {name: shutil.which(name) for name in WASM_TOOLS}
    missing_tools = [name for name, path in tools.items() if path is None]
    if missing_tools and not skip_wasm:
        raise ScenarioError("WASM measurement requires " + ", ".join(missing_tools) + " (or use --skip-wasm)")
    versions = NOT_MEASURED if skip_wasm else {name: wasm_tool_version(path) for name, path in tools.items()}
    receipt = {"schema": SCHEMA, "inputs": inputs, "wasm_tools": versions, "tiers": {}, "svg_delta": NOT_MEASURED}
    with tempfile.TemporaryDirectory(prefix="scenario-tiers-", dir=target_dir) as scratch:
        scratch = Path(scratch)
        for name, source in corpus().items():
            (scratch / name).write_bytes(source.encode())
        commands = {}
        for tier in tiers:
            print(f"Building {tier.name}", file=sys.stderr, flush=True)
            directory = scratch / tier.name
            directory.mkdir()
            artifact = NOT_MEASURED
            if tier.web_profile and not skip_wasm:
                commands[tier.name], artifact = web_probe(tier, directory, target_dir, tools)
            elif not tier.web_profile:
                strip = not skip_native_size and tier.short_id in NATIVE_SIZE_TIERS
                commands[tier.name], artifact = native_probe(
                    tier, directory, target_dir, native_target, metadata[tier.name], strip,
                )
            receipt["tiers"][tier.name] = {
                "recipe": tier.recipe(native_target),
                "dependencies": closures[tier.name],
                "artifact": artifact,
                "latency": NOT_MEASURED,
            }
        for tier in tiers:
            if tier.name not in commands:
                continue
            latency, output_sizes = {}, {}
            for case in tier.cases:
                print(f"Measuring {tier.name} {case.key}", file=sys.stderr, flush=True)
                latency[case.key], output_sizes[case.key] = measure_case(commands[tier.name], case, scratch / case.fixture)
            receipt["tiers"][tier.name]["latency"] = latency
            if tier.short_id == "T3b":
                receipt["svg_delta"] = {
                    "compact_bytes": output_sizes["compact-svg/flowchart-20-matched"],
                    "parity_bytes": output_sizes["parity-svg/flowchart-20-matched"],
                }
    if inputs != input_record(scenarios(), native_target, rustc):
        raise ScenarioError("Measurement inputs changed during collection")
    return receipt


DOTTED_DOC_WORDS = {
    "cargo.toml", "cargo.lock", "rustc.version", "svg.profile", "layout.backend",
    "scenario-tiers-latest.json", "choosing_modes.md", "draw_list.md", "options_json.md",
    "third_party_notices.md", "diagram.mmd", "diagram.svg", "diagram.pdf", "merman_wasm.js",
    "web.initmerman", "web.createrendersession", "engine.rendersvg", "module.default", "measure_scenario_tiers.py",
    "session.rendersvg", "session.rendersvgwithtextmeasurer", "session.warmup", "session.free",
}
PRIVATE_MARKERS = re.compile(
    r"/(?:users|home|root|tmp|private/(?:tmp|var)|mnt)/|~[/\\]|(?<![\w-])[a-z]:[/\\]|"
    r"\bAGENT_SCRATCH\b|\bssh\s+[\w@.-]+|\b(?:hostname|username|host)\s*[:=]\s*[\w-]+|"
    r"\b(?:ssh|https?|sftp)://[^\s/]+|"
    r"[\w.%+-]+@[a-z0-9][\w.-]*|\\\\[\w.-]+\\",
    re.IGNORECASE,
)
DOTTED_WORD = re.compile(r"(?<![\w.-])(?:[a-z0-9_][a-z0-9_-]*\.)+[a-z][a-z0-9_-]*(?![\w-]|\.[\w-])", re.IGNORECASE)
ADDRESS = re.compile(r"(?<![\w.:])(?:[0-9]{1,3}(?:\.[0-9]{1,3}){3}|[a-f0-9:]*:[a-f0-9:]+)(?![\w:]|\.[0-9])", re.IGNORECASE)
SEMVER = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+(?:[-+][0-9A-Za-z.-]+)?\Z")
TOOL_VERSION = re.compile(r"[0-9]+(?:\.[0-9]+){0,2}\Z")
TARGET = re.compile(r"(?:aarch64|x86_64|i686|riscv64gc|armv7|powerpc64le|s390x)-(?:apple|pc|unknown)-(?:darwin|windows-(?:gnu|gnullvm|msvc)|linux-(?:gnu|gnueabi|gnueabihf|musl|musleabi|musleabihf)|freebsd|netbsd|openbsd|illumos)\Z")
HEX_DIGEST = re.compile(r"[0-9a-f]{64}\Z")
LICENSE_EXPRESSION = re.compile(r"[A-Za-z0-9.+() -]+\Z")


def privacy_scan(text):
    """Reject path, account, host and address patterns without echoing private values."""
    if PRIVATE_MARKERS.search(text):
        raise ScenarioError("Privacy audit found a local path, account or host marker")
    for candidate in ADDRESS.findall(text):
        try:
            ipaddress.ip_address(candidate)
        except ValueError:
            continue
        raise ScenarioError("Privacy audit found an IP address")
    for word in DOTTED_WORD.findall(text):
        if word.casefold() not in DOTTED_DOC_WORDS:
            raise ScenarioError("Privacy audit found an unapproved hostname or dotted identifier")


def wasm_tool_version(path):
    first_line = run([path, "--version"], merge_stderr=True).partition("\n")[0]
    match = re.search(r"(?<![\w.])v?([0-9]+(?:\.[0-9]+){0,2})(?![\w.])", first_line)
    if match is None:
        raise ScenarioError(f"Unrecognized version for {Path(path).name}")
    return match[1]


def scan_json(value):
    if isinstance(value, str):
        privacy_scan(value)
    elif isinstance(value, dict):
        for key, item in value.items():
            privacy_scan(key)
            scan_json(item)
    elif isinstance(value, list):
        for item in value:
            scan_json(item)


def load_json(text):
    def unique_object(pairs):
        data = dict(pairs)
        if len(pairs) != len(data):
            raise ScenarioError("Duplicate JSON key")
        return data

    def reject_constant(_):
        raise ScenarioError("Non-finite number in JSON")

    return json.loads(text, object_pairs_hook=unique_object, parse_constant=reject_constant)


def require_object(data, fields, name):
    if not isinstance(data, dict) or data.keys() != set(fields):
        raise ScenarioError(f"Invalid fields for {name}")


def positive_int(value):
    return type(value) is int and value > 0


def matches(pattern, text):
    return isinstance(text, str) and pattern.fullmatch(text) is not None


def validate(data, tiers, *, require_complete=False):
    scan_json(data)
    require_object(data, ("schema", "inputs", "wasm_tools", "tiers", "svg_delta"), "receipt")
    if data["schema"] != SCHEMA:
        raise ScenarioError(f"Expected schema {SCHEMA}")
    inputs = data["inputs"]
    digests = ("cargo_lock_sha256", "corpus_sha256", "recipe_sha256", "sha256")
    require_object(inputs, (*digests, "native_target", "rustc"), "inputs")
    if not all(matches(HEX_DIGEST, inputs[field]) for field in digests) or not (
        matches(TARGET, inputs["native_target"]) and matches(SEMVER, inputs["rustc"])
    ):
        raise ScenarioError("Invalid digest, target or compiler version")
    if inputs != input_record(tiers, inputs["native_target"], inputs["rustc"]):
        raise ScenarioError("Input digest is stale. Rerun --measure against the current lockfile and corpus.")
    wasm_tools = data["wasm_tools"]
    if require_complete and wasm_tools == NOT_MEASURED:
        raise ScenarioError("Complete receipt requires measured WASM tool versions")
    if wasm_tools != NOT_MEASURED:
        require_object(wasm_tools, WASM_TOOLS, "WASM tools")
        if not all(matches(TOOL_VERSION, version) for version in wasm_tools.values()):
            raise ScenarioError("Invalid WASM tool version")
    require_object(data["tiers"], (tier.name for tier in tiers), "tiers")
    for tier in tiers:
        row = data["tiers"][tier.name]
        require_object(row, ("recipe", "dependencies", "artifact", "latency"), tier.name)
        recipe = tier.recipe(inputs["native_target"])
        if row["recipe"] != recipe or type(row["recipe"]["default_features"]) is not bool:
            raise ScenarioError(f"Unexpected Cargo recipe for {tier.name}")
        validate_dependencies(row["dependencies"], tier.name)
        artifact = row["artifact"]
        latency = row["latency"]
        if tier.web_profile:
            if require_complete and (artifact == NOT_MEASURED or latency == NOT_MEASURED):
                raise ScenarioError(f"Complete receipt requires measured WASM footprint and latency for {tier.name}")
            if (artifact == NOT_MEASURED) != (wasm_tools == NOT_MEASURED) or (
                (artifact == NOT_MEASURED) != (latency == NOT_MEASURED)
            ):
                raise ScenarioError(f"WASM artifact, tools and latency must agree for {tier.name}")
            if artifact != NOT_MEASURED:
                size_fields = ("raw_bytes", "stripped_bytes", "gzip_bytes", "brotli_bytes")
                require_object(artifact, (*size_fields, "sha256"), "WASM footprint")
                if not matches(HEX_DIGEST, artifact["sha256"]) or not all(positive_int(artifact[key]) for key in size_fields):
                    raise ScenarioError(f"Invalid WASM footprint for {tier.name}")
        elif artifact != NOT_MEASURED:
            require_object(artifact, ("stripped_bytes",), "native footprint")
            if tier.short_id not in NATIVE_SIZE_TIERS or not positive_int(artifact["stripped_bytes"]):
                raise ScenarioError(f"Invalid native footprint for {tier.name}")
        elif require_complete and tier.short_id in NATIVE_SIZE_TIERS:
            raise ScenarioError(f"Complete receipt requires measured native footprint for {tier.name}")
        if latency == NOT_MEASURED and tier.web_profile:
            continue
        require_object(latency, (case.key for case in tier.cases), "latency")
        for sample in latency.values():
            require_object(sample, ("cold_median_ns", "warm_median_ns", "warm_p95_ns"), "timed case")
            if not all(map(positive_int, sample.values())) or sample["warm_p95_ns"] < sample["warm_median_ns"]:
                raise ScenarioError(f"Invalid latency for {tier.name}")
    delta = data["svg_delta"]
    require_object(delta, ("parity_bytes", "compact_bytes"), "matched SVG sizes")
    if not all(map(positive_int, delta.values())):
        raise ScenarioError("Invalid matched SVG byte sizes")


def validate_dependencies(deps, name):
    counts = ("runtime_crates", "normal_crates", "normal_build_crates", "third_party_runtime_crates")
    require_object(deps, (*counts, "runtime_licenses", "normal_build_licenses", "forbidden_deps"), "dependency closure")
    if (not all(positive_int(deps[key]) for key in counts[:-1])
            or type(deps[counts[-1]]) is not int
            or not 0 <= deps[counts[-1]] <= deps[counts[0]] <= deps[counts[1]] <= deps[counts[2]]):
        raise ScenarioError(f"Invalid dependency counts for {name}")
    for key in ("runtime_licenses", "normal_build_licenses"):
        expressions = deps[key]
        if (not isinstance(expressions, list) or not expressions
                or not all(matches(LICENSE_EXPRESSION, expression) for expression in expressions)
                or expressions != sorted(set(expressions))):
            raise ScenarioError(f"Invalid SPDX expressions for {name}")
    if not set(deps["runtime_licenses"]).issubset(deps["normal_build_licenses"]):
        raise ScenarioError(f"Inconsistent SPDX expressions for {name}")
    require_object(deps["forbidden_deps"], FORBIDDEN, "dependency audit")
    if not all(type(present) is bool for present in deps["forbidden_deps"].values()):
        raise ScenarioError(f"Invalid dependency audit for {name}")


def kib(size):
    return f"{size / 1024:,.1f}"


def human_bytes(size):
    if size >= 1024 * 1024:
        return f"{size / (1024 * 1024):.1f} MiB"
    return f"{size / 1024:,.1f} KiB"


def format_artifact_size(row_data, key):
    artifact = row_data["artifact"]
    if artifact == NOT_MEASURED or key not in artifact:
        return None
    return human_bytes(artifact[key])


def format_warm_ms(row_data, case_key):
    latency = row_data["latency"]
    if latency == NOT_MEASURED or case_key not in latency:
        return None
    return f"{latency[case_key]['warm_median_ns'] / 1_000_000:.3f} ms"


def metric_note(*parts):
    present = [part for part in parts if part]
    return f" ({', '.join(present)})" if present else ""


def table(lines, headers):
    lines.extend(["", "| " + " | ".join(headers) + " |", "| " + " | ".join("---" for _ in headers) + " |"])


def row(lines, cells):
    lines.append("| " + " | ".join(map(str, cells)) + " |")


def cargo_snippet(tier, version):
    if tier.default_features:
        return f'merman = "{version}"'
    return (f'merman = {{ version = "{version}", default-features = false, '
            f'features = {json.dumps(tier.features)} }}')


def render_markdown(data):
    tiers = scenarios()
    inputs = data["inputs"]
    version = re.search(r'(?m)^version = "([^"]+)"$', (ROOT / "Cargo.toml").read_text())[1]
    by_id = {tier.short_id: tier for tier in tiers}
    tier_data = {tier.short_id: data["tiers"][tier.name] for tier in tiers}
    delta = data["svg_delta"]
    saved = (delta["parity_bytes"] - delta["compact_bytes"]) / delta["parity_bytes"] * 100

    t0_note = metric_note(
        f"{tier_data['T0']['dependencies']['runtime_crates']} runtime crates",
        (f"{size} stripped" if (size := format_artifact_size(tier_data["T0"], "stripped_bytes")) else None),
        (f"{ms} warm" if (ms := format_warm_ms(tier_data["T0"], "analyze/flowchart-20")) else None),
    )
    t1a_note = metric_note(
        (f"{size} stripped" if (size := format_artifact_size(tier_data["T1a"], "stripped_bytes")) else None),
        (f"{ms} warm" if (ms := format_warm_ms(tier_data["T1a"], "ascii/flowchart-20")) else None),
    )
    t1b_note = metric_note(
        (f"{ms} Flowchart" if (ms := format_warm_ms(tier_data["T1b"], "ascii/flowchart-20")) else None),
        (f"{ms} Sequence" if (ms := format_warm_ms(tier_data["T1b"], "ascii/sequence-50")) else None),
    )
    t2a_note = metric_note(
        f"{tier_data['T2a']['dependencies']['runtime_crates']} runtime crates",
        (f"{size} stripped" if (size := format_artifact_size(tier_data["T2a"], "stripped_bytes")) else None),
        (f"{ms} warm" if (ms := format_warm_ms(tier_data["T2a"], "draw-list/flowchart-20")) else None),
    )
    t2b_size = format_artifact_size(tier_data["T2b"], "stripped_bytes")
    t2b_note = metric_note("9 native families", f"{t2b_size} stripped" if t2b_size else None)
    t3a_note = metric_note(
        f"{tier_data['T3a']['dependencies']['runtime_crates']} runtime crates",
        (f"{size} stripped" if (size := format_artifact_size(tier_data["T3a"], "stripped_bytes")) else None),
        (f"{ms} warm" if (ms := format_warm_ms(tier_data["T3a"], "lean-svg/flowchart-20")) else None),
        f"-{saved:.1f}% SVG bytes",
    )
    t3b_ms = format_warm_ms(tier_data["T3b"], "auto-svg/flowchart-20")
    t3b_note = metric_note(f"{t3b_ms} Compact" if t3b_ms else None, "auto Parity fallback")
    t4_fast_note = metric_note(
        (f"{ms} PDF" if (ms := format_warm_ms(tier_data["T4"], "direct-pdf/flowchart-20")) else None),
        (f"{ms} PNG" if (ms := format_warm_ms(tier_data["T4"], "direct-png/flowchart-20")) else None),
    )
    t5a_note = metric_note(
        (f"{size} Brotli" if (size := format_artifact_size(tier_data["T5a"], "brotli_bytes")) else None),
        format_warm_ms(tier_data["T5a"], "lean-svg/flowchart-20"),
    )
    t5b_note = metric_note(
        (f"{size} Brotli" if (size := format_artifact_size(tier_data["T5b"], "brotli_bytes")) else None),
    )
    t5c_br = format_artifact_size(tier_data["T5c"], "brotli_bytes")
    t5c_note = metric_note(
        (f"{t5c_br} Brotli" if t5c_br else None),
        format_warm_ms(tier_data["T5c"], "parity-svg/flowchart-20"),
    )
    t5c_lazy = f" {t5c_br} Brotli" if t5c_br else ""
    t6_note = metric_note(
        (f"{size} stripped" if (size := format_artifact_size(tier_data["T6"], "stripped_bytes")) else None),
        (f"{ms} warm" if (ms := format_warm_ms(tier_data["T6"], "parity-svg/flowchart-20")) else None),
    )

    lines = [
        "<!-- Generated by scripts/measure_scenario_tiers.py --measure. -->",
        "# Scenario tiers", "",
        "Choose a recipe for the output and host you ship. Each row is an independent Cargo feature selection.",
        "See [Choosing modes](CHOOSING_MODES.md) for renderer and pipeline behavior.",
        "",
        "## Do I need Mermaid v12 Parity?", "",
        "Mermaid v12 Parity preserves Mermaid 12.4.1 SVG wrapper classes, `<foreignObject>` HTML labels, "
        "`themeCSS` selectors, and legacy Dagre, ELK, and Cytoscape layouts. Answer four questions to pick a track:", "",
        "1. **Do custom CSS selectors, JS DOM hooks, or snapshot tests depend on Mermaid v12 SVG classes or attributes** "
        "(such as `.node`, `data-points`, `themeCSS`, or `<foreignObject>` HTML)? Keep **Strict Parity** (`T6` / `T5c`).",
        "2. **Do you render arbitrary user-authored Markdown** (all 35 families, rich HTML labels, `click` directives, "
        "or `handDrawn` look) and want fast, readable output without DOM coupling? Pick **Auto** (`T3b` / `T4` / `@mermanjs/web/slim` + `T5c`): "
        "it takes the fast Compact or DirectPaint path across all 35 families and falls back to Parity automatically when `parity-svg` is enabled.",
        "3. **Are you drawing onto a native GPU or vector canvas** (GPUI, egui, iced, Winc) with no SVG DOM? "
        "Skip SVG Parity and use **DrawList v1** (`T2a`, `T2b`, or `T2c`).",
        "4. **Do you need a minimal closure free of EPL-2.0 ELK or heavy HTML, CSS, XML, and ICU crates?** "
        "Choose a **Lean** tier (`T2a`, `T3a`, or `T5a` + `T5b` with 0 audited heavy dependencies) or a Shoal-only tier (`T2b` / `T3b` / `T4`, no EPL-2.0 ELK).",
        "",
        "> **When unsure:** use **Auto** (default `Renderer::new()`, `Renderer::fast()`, `--svg-profile auto`, or `svg.profile: \"auto\"`) for SVG, "
        "documents, and web apps; **DrawList v1** for native vector canvases; and **Strict Parity** (`T6`) only when replacing Mermaid v12 SVG output in place.",
        "",
        "## Decision matrix (Output × Input)", "",
        "Match what your application consumes (rows) against the variety of Mermaid inputs you accept (columns).",
    ]
    table(lines, (
        "Output target",
        "Controlled simple diagrams (flat Flowchart / Sequence, `<br/>`, basic `style`)",
        "Arbitrary user Markdown (all 35 families, subgraphs, HTML)",
        "Strict Mermaid v12 drop-in (DOM classes, `themeCSS`, legacy layouts)",
    ))
    for target_row in (
        (
            "Native vector UI (GPUI, egui, iced, Winc)",
            f"**T2a** — DrawList v1{t2a_note}",
            f"**T2b**{t2b_note} or **T2c** (all 35 families on DrawList v1)",
            "No SVG DOM in DrawList; use **T4** raster or **T6** SVG",
        ),
        (
            "Backend, SSG, or Markdown SVG",
            f"**T3a** — Lean Compact SVG{t3a_note}",
            f"**T3b** — `Renderer::fast()` / `auto`{t3b_note}",
            f"**T6** — Strict Parity (`parity-svg` + legacy layouts){t6_note}",
        ),
        (
            "Browser, AI chat, or live editor (WASM)",
            f"**T5a** Flowchart{t5a_note} + **T5b** Sequence{t5b_note}",
            f"`@mermanjs/web/slim` (**T5a** + **T5b**, lazy **T5c**{t5c_lazy} fallback)",
            f"**T5c** — Full WASM{t5c_note}",
        ),
        (
            "PDF, PNG, JPEG, or slides (`merman-export`)",
            f"**T4** with `--fast` / `DirectPaint`{t4_fast_note}",
            "**T4** with `--fast` (`DirectPaint` across all 35 families; add `parity-svg` for `SealedSvg` fallback)",
            "**T4** + `parity-svg` (`SealedSvg` Parity pipeline)",
        ),
        (
            "Terminal, TUI, or agent CLI",
            f"**T1a** — Flowchart ASCII/Unicode{t1a_note}",
            f"**T1b** — All 35 terminal families (ASCII/Unicode){t1b_note}",
            "Not applicable (terminal text output)",
        ),
        (
            "Linter, LSP, or CI analysis",
            f"**T0** — Parser + diagnostics{t0_note}",
            "**T0** — Same tier covers all 35 families",
            "**T0** — Same tier covers all 35 families",
        ),
    ):
        row(lines, target_row)

    lines.extend(["", "## Feature support by mode", "",
                  "Concrete capabilities across Lean closures, Auto with fallback, and Strict Parity."])
    table(lines, (
        "Capability or constraint",
        "Lean (`T2a` / `T3a` / `T5a`–`T5b`)",
        "Auto (`T3b` / `T4` / Slim + Full)",
        "Strict Parity (`T6` / `T5c`)",
    ))
    for support_row in (
        (
            "Basic Flowchart & Sequence (nodes, edges, labels, arrows, participants, messages)",
            "Native fast (Flowchart in T2a / T3a / T5a; Sequence in T5b)",
            "Native fast (Compact / DirectPaint)",
            "Supported (Parity SVG)",
        ),
        (
            "Plain `<br/>`, `style`, `classDef`, `:::`, `linkStyle`, `accTitle` / `accDescr`",
            "Native fast (Flowchart; Sequence `title` / `<br/>` / `acc*`)",
            "Native fast",
            "Supported",
        ),
        (
            "Class, State, ER, Kanban, Packet, QuadrantChart, XYChart",
            "Unsupported in lean tiers (use **T2b** for 9-family DrawList)",
            "Native fast (DrawList / Compact / DirectPaint; Full WASM on web)",
            "Supported",
        ),
        (
            "Pie, Radar, Railroad, TreeView, Treemap, Gantt, Timeline, GitGraph, Agentflow, Journey, C4",
            "Unsupported in lean tiers (use **T2c** for 35-family DrawList)",
            "Native fast (DrawList / Compact / DirectPaint; Full WASM on web)",
            "Supported",
        ),
        (
            "Nested `subgraph`, compound edges, and `FitWidth` adaptation",
            "Unsupported (`layout-shoal-flat` is flat-only)",
            "Native fast (`layout-shoal` in T3b / T4; Full WASM on web)",
            "Supported",
        ),
        (
            "Remaining 15 Mermaid families (Mindmap, Sankey, Block, Architecture, Swimlane, Requirement, Usecase, ZenUML, JSON/YAML, and more)",
            "Unsupported (typed error)",
            "Native fast (DrawList / Compact / DirectPaint across all 35 families)",
            "Supported",
        ),
        (
            "Arbitrary HTML labels (`<b>`, `<img>`, `<foreignObject>`) and `click` directives",
            "Unsupported (typed error)",
            "Auto fallback to Parity SVG",
            "Supported",
        ),
        (
            "`themeCSS`, Mermaid v12 DOM selectors, `handDrawn` look, and Dagre / ELK / Cytoscape",
            "Unsupported",
            "Auto fallback to Parity SVG (add legacy layout features if Dagre / ELK / Cytoscape is needed)",
            "Supported (enabled by default in T6 / T5c)",
        ),
        (
            "Zero `html5ever`, `cssparser`, `icu_normalizer`, `quick-xml`, and EPL-2.0 ELK",
            "Guaranteed (0 audited heavy dependencies)",
            "No EPL-2.0 ELK in T3b / T4 (heavy parser and XML crates kept for fallback)",
            "Includes EPL-2.0 ELK and all audited dependencies",
        ),
    ):
        row(lines, support_row)

    lines.extend(["", "## Cargo feature closures", "",
                  "Counts include the selected root and deduplicate resolved Cargo packages. Runtime excludes proc macros. "
                  "Normal adds proc macros and normal + build adds build dependencies. Third-party runtime excludes workspace packages.",
                  "", f"Native target `{inputs['native_target']}` · Rust `{inputs['rustc']}` · Web target `{WASM_TARGET}`."])
    table(lines, ("Tier", "Cargo features", "Runtime", "Normal", "Normal + build", "Third-party runtime"))
    for tier in tiers:
        deps = data["tiers"][tier.name]["dependencies"]
        features = ("Default (`all-diagrams`, `svg`, legacy layouts)" if tier.default_features
                    else " ".join(f"`{feature}`" for feature in tier.features))
        row(lines, (f"`{tier.name}`", features, deps["runtime_crates"], deps["normal_crates"],
                    deps["normal_build_crates"], deps["third_party_runtime_crates"]))
    lines.extend(["", "### License and dependency audit", "",
                  "SPDX terms come from Cargo metadata. The [receipt](../performance/scenario-tiers-latest.json) retains "
                  "the full declared expressions and the absent/present result for each audited dependency. "
                  "Distributed components carry their own notices. [Third-party notices](../../THIRD_PARTY_NOTICES.md)"])
    table(lines, ("Tier", "Runtime SPDX terms", "Additional normal + build terms", "Audited dependencies present"))
    for tier in tiers:
        deps = data["tiers"][tier.name]["dependencies"]
        runtime = license_terms(deps["runtime_licenses"])
        build_only = license_terms(deps["normal_build_licenses"]) - runtime
        present = [name for name in FORBIDDEN if deps["forbidden_deps"][name]]
        row(lines, (tier.short_id, ", ".join(sorted(runtime)), ", ".join(sorted(build_only)) or "—",
                    ", ".join(present) or "None"))
    core9_terms = license_terms(data["tiers"][by_id["T2b"].name]["dependencies"]["normal_build_licenses"])
    extra = sorted(core9_terms - {"MIT", "Apache-2.0"})
    core9 = ", ".join(extra) if extra else "MIT and Apache-2.0 are the only declared terms"
    lines.extend(["", f"**T2b MIT/Apache-2.0-only audit** — " + (f"additional declared terms include {core9}." if extra else core9 + "."),
                  "", "## Artifact footprint", "",
                  "Native sizes are stripped release consumers. WASM raw sizes are Cargo artifacts. "
                  "The stripped column reflects Web glue generation, optimization and debug stripping. "
                  "Both compression columns use that same stripped module with gzip `-n -9` and Brotli `-q 11`."])
    if data["wasm_tools"] != NOT_MEASURED:
        lines.extend(["", "WASM tools · " + " · ".join(f"{name} {data['wasm_tools'][name]}" for name in WASM_TOOLS) + "."])
    table(lines, ("Tier", "Raw WASM KiB", "Stripped KiB", "gzip KiB", "Brotli KiB"))
    for tier in tiers:
        artifact = data["tiers"][tier.name]["artifact"]
        cells = ["—", NOT_MEASURED, "—", "—"]
        if artifact != NOT_MEASURED:
            cells = [kib(artifact[key]) if key in artifact else "—"
                     for key in ("raw_bytes", "stripped_bytes", "gzip_bytes", "brotli_bytes")]
        row(lines, (tier.short_id, *cells))
    lines.extend(["", "## Representative latency", "",
                  f"Milliseconds on the measured host. Cold is the median of {COLD_SAMPLES} fresh processes through first output. "
                  f"Warm reuses one analyzer, renderer or session for {WARMUPS} warmups and {WARM_SAMPLES} timed calls. "
                  "Web times use Node-hosted WASM. SVG text measurement uses deterministic defaults. "
                  "DirectPaint loads the bundled Cousine fonts and uses a white canvas."])
    table(lines, ("Tier", "Operation", "Fixture", "Cold median ms", "Warm median ms", "Warm p95 ms"))
    for tier in tiers:
        latency = data["tiers"][tier.name]["latency"]
        for case in tier.cases:
            times = [NOT_MEASURED, "—", "—"] if latency == NOT_MEASURED else [
                f"{latency[case.key][key] / 1_000_000:.3f}" for key in ("cold_median_ns", "warm_median_ns", "warm_p95_ns")
            ]
            row(lines, (tier.short_id, case.operation, case.fixture, *times))
    lines.extend(["", f"On the same 20-node Shoal Flowchart, Compact SVG was {delta['compact_bytes']:,} bytes and "
                  f"Parity SVG was {delta['parity_bytes']:,} bytes ({saved:.1f}% reduction).",
                  "", "## Recipes", "",
                  "**Rust.** Pick one `Cargo.toml` entry. For native UI, "
                  "replay [DrawList v1](../rendering/DRAW_LIST.md) through your own drawing API. "
                  "T2b adds Sequence, Class, State, ER, Kanban, Packet, QuadrantChart and XYChart. "
                  "T2c enables all 35 parsers and expands DrawList v1 to all 35 families."])
    for key, label in (("T0", "Analyzer"), ("T1a", "Flowchart terminal"), ("T1b", "All-family parser with terminal output"),
                       ("T2a", "Flowchart DrawList"), ("T2b", "Nine-family DrawList"), ("T2c", "DrawList with all parsers"),
                       ("T3a", "Flowchart Compact SVG"), ("T3b", "Auto SVG with Parity fallback"), ("T4", "Document export"), ("T6", "Strict Mermaid v12 parity")):
        lines.extend(["", f"{label} ({key})", "", "```toml", "[dependencies]", cargo_snippet(by_id[key], version), "```"])
    lines.extend(["", "Call `Analyzer::default().analyze(source)` for T0 and `Renderer::new().render_ascii(source)?` for T1. "
                  "Call `Renderer::new().render_draw_list(source)?` for T2, "
                  "`Renderer::new().render_compact_svg(source)?` for T3a, or `Renderer::fast().render_svg(source)?` "
                  "for T3b. T6 uses `SvgRequest::default().with_output_profile(SvgOutputProfile::MermaidV12Parity)`. "
                  "See [Choosing modes](CHOOSING_MODES.md) for a native export example with bundled fonts.",
                  "", "**CLI.** Use the full CLI to render terminal text, Auto SVG or DirectPaint PDF.", "",
                  "```sh", "merman-cli render diagram.mmd --format ascii -o -",
                  "merman-cli render diagram.mmd --svg-profile auto -o diagram.svg",
                  "merman-cli render diagram.mmd --fast -o diagram.pdf", "```",
                  "", "**Browser.** Build the two Slim modules from a Merman source checkout with `wasm-pack`. "
                  "Keep their generated modules beside the app and install `@mermanjs/web` for the loader and Full fallback.",
                  "", "```sh"])
    for key, directory in (("T5a", "flowchart"), ("T5b", "sequence")):
        lines.extend([
            'wasm-pack build crates/merman-wasm --target web --profile wasm-size --no-pack \\',
            f'  --out-dir "$(pwd)/wasm/{directory}" -- --locked --no-default-features \\',
            f'  --features {",".join(by_id[key].features)}',
        ])
    lines.extend(["npm install @mermanjs/web", "```", "", "```js",
                  'import { createSlimEngine } from "@mermanjs/web/slim";', "",
                  "async function loadSlim(modulePromise) {", "  const module = await modulePromise;",
                  "  await module.default();", "  return module;", "}", "",
                  "const engine = createSlimEngine({",
                  '  loadFlowchartSlim: () => loadSlim(import("./wasm/flowchart/merman_wasm.js")),',
                  '  loadSequenceSlim: () => loadSlim(import("./wasm/sequence/merman_wasm.js")),',
                  "  loadFull: async () => {",
                  '    const web = await import("@mermanjs/web");',
                  "    await web.initMerman();",
                  "    const session = web.createRenderSession();",
                  "    return {",
                  "      renderSvg: (source, optionsJson) => session.renderSvg(source, optionsJson),",
                  "      renderSvgWithTextMeasurer: (source, optionsJson, measurer) =>",
                  "        session.renderSvgWithTextMeasurer(source, measurer, optionsJson),",
                  "      warmup: () => session.warmup(),",
                  "      free: () => session.free(),",
                  "    };",
                  "  },", "});", "",
                  'const svg = await engine.renderSvg("flowchart LR\\nA --> B");', "```", "",
                  "[Options JSON v4](../bindings/OPTIONS_JSON.md) accepts `svg.profile` and `layout.backend`. "
                  "The [measurement receipt](../performance/scenario-tiers-latest.json) records the lockfile, corpus "
                  "and recipe digests and the compressed WASM input digests.", ""])
    return "\n".join(lines)


def check(json_path, md_path, tiers, *, check_closures=False, require_complete=False):
    json_text = json_path.read_bytes().decode("utf-8")
    markdown = md_path.read_bytes().decode("utf-8")
    privacy_scan(json_text)
    privacy_scan(markdown)
    data = load_json(json_text)
    validate(data, tiers, require_complete=require_complete)
    if render_markdown(data) != markdown:
        raise ScenarioError("Scenario-tier Markdown differs from the receipt")
    if check_closures:
        closures, _ = collect_closures(tiers, data["inputs"]["native_target"])
        for tier in tiers:
            if closures[tier.name] != data["tiers"][tier.name]["dependencies"]:
                raise ScenarioError(f"Cargo closure changed for {tier.name}. Rerun --measure.")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--measure", action="store_true", help="build and measure the canonical tiers")
    mode.add_argument("--check", action="store_true", help="validate the receipt and generated Markdown")
    parser.add_argument("--output-json", type=Path)
    parser.add_argument("--output-md", type=Path)
    parser.add_argument("--json", type=Path)
    parser.add_argument("--md", type=Path)
    parser.add_argument("--skip-native-size", action="store_true", help="skip stripping and reporting native probe sizes")
    parser.add_argument("--skip-wasm", action="store_true", help="report WASM artifacts and timing as not measured")
    parser.add_argument("--check-closures", action="store_true", help="rerun the locked Cargo tree and metadata queries")
    parser.add_argument("--require-complete", action="store_true", help="reject not_measured entries on required native/WASM footprint and latency fields")
    args = parser.parse_args(argv)
    if args.measure:
        if not (args.output_json and args.output_md) or args.json or args.md or args.check_closures or args.require_complete:
            parser.error("--measure requires --output-json and --output-md")
    elif not (args.json and args.md) or args.output_json or args.output_md or args.skip_native_size or args.skip_wasm:
        parser.error("--check requires --json and --md")
    try:
        tiers = scenarios()
        if args.measure:
            if args.output_json.resolve() == args.output_md.resolve():
                raise ScenarioError("Choose different JSON and Markdown output paths")
            data = measure(tiers, skip_native_size=args.skip_native_size, skip_wasm=args.skip_wasm)
            validate(data, tiers)
            json_text = json.dumps(data, indent=2, allow_nan=False) + "\n"
            markdown = render_markdown(data)
            privacy_scan(json_text)
            privacy_scan(markdown)
            for path, text in ((args.output_json, json_text), (args.output_md, markdown)):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(text.encode("utf-8"))
        else:
            check(
                args.json,
                args.md,
                tiers,
                check_closures=args.check_closures,
                require_complete=args.require_complete,
            )
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        print(f"scenario tiers: {error}", file=sys.stderr)
        return 1
    print("Scenario tiers verified" if args.check else "Scenario tiers measured")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
