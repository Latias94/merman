#!/usr/bin/env python3
"""Build one Criterion bench and verify its list against lane metadata."""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
from collections import Counter
from collections.abc import Sequence
from pathlib import Path

from .host import strip_ansi
from .ab import (
    PIPELINE_LANE_ENV,
    _PREFLIGHT_OUTPUT_KINDS_BY_CONTRACT,
    ContractViolation,
    RunnerRecipe,
    _criterion_preflight_contract,
    cargo_prebuild_command,
    criterion_list_command,
    criterion_pipeline_environment,
    parse_bench_executable,
    parse_preflight_receipts,
)
from .corpus import Corpus, lane_selector_group, load_corpus
from .ci import load_registry, pipeline_recipe
from .pipeline_fixtures import PIPELINE, sync_pipeline_fixtures


ROOT = Path(__file__).resolve().parents[3]
_LIST_LINE = re.compile(r"^(?P<bench>[A-Za-z0-9_.:/-]+):\s*benchmark\s*$")
_BINDINGS_THEME_BENCHES = frozenset(
    {
        "theme_compile_preset/studio",
        "theme_compile_preset/cyberpunk",
        "theme_export_preset/studio",
        "theme_export_preset/cyberpunk",
        "theme_resolve/studio",
        "theme_resolve/cyberpunk",
        "theme_catalog/reused_engine",
    }
)


class PipelineBenchListError(RuntimeError):
    """The compiled pipeline benchmark list disagrees with its lane contract."""


def _pipeline_lane_groups(
    corpus: Corpus,
    *,
    enabled_features: frozenset[str],
) -> tuple[dict[str, str], dict[str, str]]:
    if corpus.schema_version != 2:
        raise PipelineBenchListError("Criterion bench-list verification requires schema_version 2")

    current: dict[str, str] = {}
    historical: dict[str, str] = {}
    for lane in corpus.lanes:
        if lane.transport != "native-criterion":
            continue
        if not set(lane.required_features).issubset(enabled_features):
            continue
        group = lane_selector_group(lane.selector)
        current[group] = lane.id
        for alias in lane.history_aliases:
            historical[lane_selector_group(alias)] = lane.id

    overlap = sorted(set(current) & set(historical))
    if overlap:
        raise PipelineBenchListError(
            f"current selector groups overlap historical aliases: {overlap}"
        )
    return current, historical


def parse_criterion_bench_list(output: str) -> tuple[str, ...]:
    benches: list[str] = []
    for raw in output.splitlines():
        match = _LIST_LINE.match(strip_ansi(raw).strip())
        if match:
            benches.append(match.group("bench"))
    if not benches:
        raise PipelineBenchListError("Criterion --list returned no benchmark entries")
    duplicates = sorted(bench for bench, count in Counter(benches).items() if count > 1)
    if duplicates:
        raise PipelineBenchListError(
            f"Criterion --list returned duplicate benchmark entries: {duplicates}"
        )
    return tuple(benches)


def _expected_pipeline_benches(
    corpus: Corpus,
    *,
    current_groups: dict[str, str],
) -> set[str]:
    frontmatter_lane = "frontmatter-preprocess-known-type"
    expected: set[str] = set()
    for group, lane_id in current_groups.items():
        expects_frontmatter = lane_id == frontmatter_lane
        for fixture in corpus.fixtures:
            if (fixture.family == "frontmatter") != expects_frontmatter:
                continue
            expected.add(f"{group}/{fixture.name}")
    return expected


def validate_pipeline_bench_list(
    corpus: Corpus,
    output: str,
    *,
    enabled_features: Sequence[str] | None = None,
    fixed_benches: frozenset[str] = frozenset(),
) -> dict[str, object]:
    if enabled_features is None:
        enabled_features = str(load_registry().by_id["regression"]["features"]).split(",")
    current, historical = _pipeline_lane_groups(
        corpus,
        enabled_features=frozenset(enabled_features),
    )
    if not current and not fixed_benches:
        raise PipelineBenchListError(
            "schema-v2 corpus has no native-criterion lanes for the enabled features"
        )

    benches = parse_criterion_bench_list(output)
    fixed_groups = {bench.rsplit("/", 1)[0] for bench in fixed_benches}
    fixture_names = {fixture.name for fixture in corpus.fixtures}
    if any("/" in name for name in fixture_names):
        raise PipelineBenchListError("corpus fixture names must not contain '/' for Criterion")

    groups: set[str] = set()
    unknown_fixtures: list[str] = []
    for bench in benches:
        if "/" not in bench:
            raise PipelineBenchListError(
                f"Criterion benchmark has no group/fixture boundary: {bench!r}"
            )
        group, fixture = bench.rsplit("/", 1)
        if group in fixed_groups:
            # Fixed IDs still participate in the exact comparison below.
            continue
        groups.add(group)
        if fixture not in fixture_names:
            unknown_fixtures.append(bench)

    emitted_aliases = sorted(groups & set(historical))
    if emitted_aliases:
        owners = {group: historical[group] for group in emitted_aliases}
        raise PipelineBenchListError(
            f"Criterion emitted historical lane aliases instead of current selectors: {owners}"
        )
    missing = sorted(set(current) - groups)
    unknown = sorted(groups - set(current))
    if missing or unknown:
        raise PipelineBenchListError(
            f"compiled Criterion groups differ from schema-v2 lanes: "
            f"missing={missing}, unknown={unknown}"
        )
    if unknown_fixtures:
        raise PipelineBenchListError(
            f"compiled Criterion list contains fixtures absent from corpus: {sorted(unknown_fixtures)}"
        )

    corpus_benches = _expected_pipeline_benches(
        corpus,
        current_groups=current,
    )
    expected_benches = corpus_benches | fixed_benches
    listed_benches = set(benches)
    missing_benches = sorted(expected_benches - listed_benches)
    unexpected_benches = sorted(listed_benches - expected_benches)
    if missing_benches or unexpected_benches:
        raise PipelineBenchListError(
            "compiled Criterion benchmarks differ from the expected IDs: "
            f"missing={missing_benches}, unexpected={unexpected_benches}"
        )

    active_native_lanes = [
        lane
        for lane in corpus.lanes
        if lane.transport == "native-criterion"
        and lane_selector_group(lane.selector) in current
    ]
    declared_contracts = {lane.evidence_contract for lane in active_native_lanes}
    receipt_count = 0
    if declared_contracts - {None}:
        matching_contracts = {
            contract
            for contract, output_kinds in _PREFLIGHT_OUTPUT_KINDS_BY_CONTRACT.items()
            if frozenset(output_kinds) == frozenset(current)
        }
        if len(matching_contracts) != 1 or declared_contracts != matching_contracts:
            raise PipelineBenchListError(
                "native Criterion lanes must uniformly declare the correct preflight contract: "
                f"groups={sorted(current)}, "
                f"expected={sorted(matching_contracts)}, "
                f"actual={sorted(repr(value) for value in declared_contracts)}"
            )
        try:
            receipts = parse_preflight_receipts(output)
        except RuntimeError as error:
            raise PipelineBenchListError(str(error)) from error
        missing_receipts = sorted(corpus_benches - receipts.keys())
        unexpected_receipts = sorted(receipts.keys() - corpus_benches)
        if missing_receipts or unexpected_receipts:
            raise PipelineBenchListError(
                "compiled Criterion preflight receipts differ from the bench list: "
                f"missing={missing_receipts}, unexpected={unexpected_receipts}"
            )
        receipt_count = len(receipts)

    return {
        "bench_count": len(benches),
        "receipt_count": receipt_count,
        "groups": tuple(sorted(groups)),
        "lane_ids": tuple(sorted(current.values())),
    }


def _run(
    command: list[str],
    *,
    root: Path,
    timeout_seconds: int,
    env: dict[str, str] | None = None,
) -> subprocess.CompletedProcess[str]:
    environment = os.environ.copy()
    environment.update(
        {
            "CARGO_BUILD_JOBS": "1",
            "CARGO_INCREMENTAL": "0",
            "CARGO_PROFILE_BENCH_DEBUG": "0",
            **(env or {}),
        }
    )
    return subprocess.run(
        command,
        cwd=root,
        env=environment,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
        timeout=timeout_seconds,
    )


def _require_success(
    result: subprocess.CompletedProcess[str],
    *,
    command: Sequence[str],
) -> None:
    if result.returncode == 0:
        return
    combined = strip_ansi("\n".join((result.stdout, result.stderr))).strip()
    raise PipelineBenchListError(
        f"command failed with exit {result.returncode}: {' '.join(command)}\n{combined[-8_000:]}"
    )


def verify_compiled_pipeline(
    *,
    root: Path,
    corpus_path: Path,
    target_dir: Path,
    features: tuple[str, ...],
    default_features: bool = False,
    toolchain: str | None,
    timeout_seconds: int,
    package: str = "merman",
    bench: str = "pipeline",
    corpus_view: str | None = None,
) -> dict[str, object]:
    recipe = RunnerRecipe(
        label=f"{package}-{bench}-bench-list",
        checkout=root,
        package=package,
        bench=bench,
        features=features,
        default_features=default_features,
        toolchain=toolchain,
        target_dir=target_dir,
        locked=True,
        corpus=corpus_path,
        corpus_view=corpus_view,
    )
    corpus = load_corpus(corpus_path, view=corpus_view)
    criterion_env = criterion_pipeline_environment(
        recipe, preflight_contract=_criterion_preflight_contract(corpus, recipe=recipe)
    )
    if criterion_env.get(PIPELINE_LANE_ENV) == "native" and (root / PIPELINE).is_file():
        sync_pipeline_fixtures(root, root / PIPELINE)
    build_command = cargo_prebuild_command(recipe)
    built = _run(build_command, root=root, timeout_seconds=timeout_seconds)
    _require_success(built, command=build_command)
    executable = parse_bench_executable(built.stdout, recipe=recipe)
    if not executable.is_absolute():
        executable = (root / executable).resolve()
    if not executable.is_file() or not os.access(executable, os.X_OK):
        raise PipelineBenchListError(f"Cargo reported an unusable bench executable: {executable}")

    list_command = criterion_list_command(executable)
    listed = _run(list_command, root=root, timeout_seconds=timeout_seconds, env=criterion_env)
    _require_success(listed, command=list_command)
    result = validate_pipeline_bench_list(
        corpus,
        "\n".join((listed.stdout, listed.stderr)),
        enabled_features=features,
        fixed_benches=(
            _BINDINGS_THEME_BENCHES
            if (package, bench) == ("merman-bindings-core", "bindings")
            else frozenset()
        ),
    )
    result["executable"] = str(executable)
    return result


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Verify one compiled Criterion list against schema-v2 lanes."
    )
    parser.add_argument("--repo-root", default=str(ROOT))
    parser.add_argument("--corpus", default="tools/bench/corpus.json")
    parser.add_argument("--corpus-view", help="Named view in the corpus registry.")
    parser.add_argument("--target-dir", default="target")
    parser.add_argument(
        "--features",
        help="Cargo features (default: the registered pipeline recipe).",
    )
    parser.add_argument("--default-features", action=argparse.BooleanOptionalAction,
                        help="Override the recipe's Cargo defaults (disabled with explicit --features).")
    parser.add_argument("--package", default="merman")
    parser.add_argument("--bench", default="pipeline")
    parser.add_argument("--toolchain")
    parser.add_argument("--timeout-seconds", type=int, default=900)
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    args = _parser().parse_args(list(argv) if argv is not None else None)
    try:
        if args.timeout_seconds <= 0:
            raise PipelineBenchListError("timeout seconds must be positive")
        root = Path(args.repo_root).resolve()
        corpus = Path(args.corpus)
        if not corpus.is_absolute():
            corpus = root / corpus
        target_dir = Path(args.target_dir)
        if not target_dir.is_absolute():
            target_dir = root / target_dir
        default_features = args.default_features
        feature_spec = args.features
        if feature_spec is None:
            recipe = pipeline_recipe(root, package=args.package, bench=args.bench, corpus_view=args.corpus_view)
            if recipe is None:
                raise PipelineBenchListError("provide --features for a benchmark outside the registered pipeline recipe")
            feature_spec = str(recipe["features"])
            if default_features is None:
                default_features = bool(recipe["default_features"])
        features = tuple(feature.strip() for feature in feature_spec.split(",") if feature.strip())
        if not features:
            raise PipelineBenchListError("at least one Cargo feature is required")
        if not args.package or not args.bench:
            raise PipelineBenchListError("package and bench must be non-empty")
        result = verify_compiled_pipeline(
            root=root,
            corpus_path=corpus,
            corpus_view=args.corpus_view,
            target_dir=target_dir,
            features=features,
            default_features=bool(default_features),
            toolchain=args.toolchain,
            timeout_seconds=args.timeout_seconds,
            package=args.package,
            bench=args.bench,
        )
        print(
            f"Verified {args.package}/{args.bench} Criterion list: "
            f"{result['bench_count']} benches, "
            f"{result['receipt_count']} receipts, "
            f"{len(result['groups'])} lane groups"
        )
        return 0
    except (
        ContractViolation, OSError, ValueError, subprocess.TimeoutExpired, PipelineBenchListError
    ) as error:
        print(f"Criterion bench-list contract failed: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
