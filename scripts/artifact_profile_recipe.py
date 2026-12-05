#!/usr/bin/env python3
"""Discover recommended products or execute an exact descriptor-owned Cargo recipe."""

from __future__ import annotations

import argparse
from collections.abc import Mapping
from dataclasses import dataclass
import json
import os
from pathlib import Path, PurePosixPath, PureWindowsPath
import re
import subprocess
import tomllib
from typing import Any, Literal


REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_DESCRIPTOR = REPO_ROOT / "capabilities" / "artifact-profiles-v2.json"
CargoBuildTool = Literal["cargo", "cargo-zigbuild"]
EXACT_NATIVE_CARGO_PROFILES = frozenset({"native-distribution", "native-sdk"})
PROFILE_ID = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*\Z")
RECOMMENDED_PRODUCTS = {
    "swift": ("apple-uniffi-native",),
    "android": ("android-native",),
    "python": ("python-uniffi-native",),
    "flutter": ("flutter-android-native", "flutter-desktop-native", "flutter-ios-native"),
    "web": ("web-full",),
    "c": ("sdk-native-full",),
    "wasi": ("sdk-wasi-full",),
}


class ArtifactProfileError(RuntimeError):
    """A fail-closed artifact profile descriptor violation."""


def _reject_duplicate_keys(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key {key!r}")
        result[key] = value
    return result


@dataclass(frozen=True)
class CargoArtifactRecipe:
    profile_id: str
    package: str
    manifest: str
    cargo_profile: str
    default_features: bool
    features: tuple[str, ...]
    target_name: str
    target_kinds: tuple[str, ...]
    crate_types: tuple[str, ...]
    build_target_kind: str
    build_targets: tuple[str, ...]
    required_features: tuple[str, ...] = ()

    @property
    def feature_argument(self) -> str:
        return ",".join(self.features)

    @property
    def crate_type_argument(self) -> str:
        return ",".join(self.crate_types)

    @property
    def build_target_argument(self) -> str:
        return ",".join(self.build_targets)


@dataclass(frozen=True)
class ArtifactProfile:
    profile_id: str
    semantic_target: str
    cargo: CargoArtifactRecipe
    diagram_families: tuple[str, ...]
    description: str
    capabilities: tuple[str, ...]
    runtime_ids: tuple[str, ...]
    outputs: tuple[str, ...]
    build_only: bool = False

    def discovery_projection(self) -> dict[str, Any]:
        return {
            **self.report_projection(),
            "description": self.description,
            "capabilities": list(self.capabilities),
            "runtime_ids": list(self.runtime_ids),
            "outputs": list(self.outputs),
            **({"build_only": True} if self.build_only else {}),
        }

    def report_projection(self) -> dict[str, Any]:
        build_target: dict[str, Any] = {"kind": self.cargo.build_target_kind}
        if self.cargo.build_target_kind == "target-set":
            build_target["triples"] = list(self.cargo.build_targets)
        return {
            "id": self.profile_id,
            "semantic_target": self.semantic_target,
            "diagram_families": list(self.diagram_families),
            "cargo": {
                "package": self.cargo.package,
                "manifest": self.cargo.manifest,
                "profile": self.cargo.cargo_profile,
                "default_features": self.cargo.default_features,
                "features": list(self.cargo.features),
                "target": {
                    "name": self.cargo.target_name,
                    "kinds": list(self.cargo.target_kinds),
                    "crate_types": list(self.cargo.crate_types),
                    "required_features": list(self.cargo.required_features),
                },
                "build_target": build_target,
            },
        }


def reject_cargo_profile_environment_overrides(
    recipe: CargoArtifactRecipe,
    environment: Mapping[str, str] | None = None,
) -> None:
    """Keep repository-owned native profiles exact at execution time."""
    if recipe.cargo_profile not in EXACT_NATIVE_CARGO_PROFILES:
        return

    values = os.environ if environment is None else environment
    profile_key = recipe.cargo_profile.upper().replace("-", "_")
    prefix = f"CARGO_PROFILE_{profile_key}_"
    overrides = sorted(key for key in values if key.startswith(prefix))
    if overrides:
        raise RuntimeError(
            f"artifact profile {recipe.profile_id!r} rejects Cargo profile "
            f"environment overrides: {', '.join(overrides)}"
        )


def cargo_build_args(
    recipe: CargoArtifactRecipe,
    *,
    locked: bool = False,
    target: str | None = None,
    build_tool: CargoBuildTool = "cargo",
    repo_root: Path = REPO_ROOT,
) -> list[str]:
    """Project one validated descriptor recipe into a Cargo build command."""
    reject_cargo_profile_environment_overrides(recipe)
    if recipe.build_target_kind == "host":
        if target is not None:
            raise RuntimeError(
                f"artifact profile {recipe.profile_id!r} is host-only and rejects --target"
            )
    elif target is None:
        raise RuntimeError(
            f"artifact profile {recipe.profile_id!r} requires one descriptor-owned --target"
        )
    elif target not in recipe.build_targets:
        raise RuntimeError(
            f"artifact profile {recipe.profile_id!r} does not declare target {target!r}"
        )
    return _cargo_build_args(
        recipe,
        locked=locked,
        target=target,
        build_tool=build_tool,
        repo_root=repo_root,
    )


def cargo_host_build_args(
    recipe: CargoArtifactRecipe,
    host_target: str,
    *,
    locked: bool = False,
    build_tool: CargoBuildTool = "cargo",
    repo_root: Path = REPO_ROOT,
) -> list[str]:
    """Build a target-set recipe for the validated current host without `--target`."""
    reject_cargo_profile_environment_overrides(recipe)
    if recipe.build_target_kind != "target-set":
        raise RuntimeError(
            f"artifact profile {recipe.profile_id!r} is not a target-set recipe"
        )
    if host_target not in recipe.build_targets:
        raise RuntimeError(
            f"artifact profile {recipe.profile_id!r} does not declare host target "
            f"{host_target!r}"
        )
    return _cargo_build_args(
        recipe,
        locked=locked,
        target=None,
        build_tool=build_tool,
        repo_root=repo_root,
    )


def rustc_host_target() -> str:
    """Read the active Rust host triple without shell parsing."""
    try:
        completed = subprocess.run(
            ["rustc", "-vV"],
            cwd=REPO_ROOT,
            check=False,
            capture_output=True,
            text=True,
        )
    except OSError as error:
        raise RuntimeError(f"could not run rustc -vV: {error}") from error
    if completed.returncode != 0:
        detail = (completed.stderr or completed.stdout).strip()
        suffix = f": {detail}" if detail else ""
        raise RuntimeError(f"could not detect the Rust host target{suffix}")
    for line in completed.stdout.splitlines():
        if line.startswith("host: "):
            target = line.removeprefix("host: ")
            if target:
                return target
    raise RuntimeError("rustc -vV did not report a host target")


def _cargo_build_args(
    recipe: CargoArtifactRecipe,
    *,
    locked: bool,
    target: str | None,
    build_tool: CargoBuildTool,
    repo_root: Path,
) -> list[str]:
    """Project validated Cargo selectors; target is omitted only for a host build."""

    kinds = set(recipe.target_kinds)
    crate_types = set(recipe.crate_types)
    if kinds != crate_types:
        raise RuntimeError(
            f"artifact profile {recipe.profile_id!r} target kinds and crate types differ"
        )
    if kinds == {"bin"} and crate_types == {"bin"}:
        target_args = ["--bin", recipe.target_name]
    elif kinds & {"lib", "proc-macro", "cdylib", "rlib", "staticlib"} and crate_types & {
        "lib",
        "proc-macro",
        "cdylib",
        "rlib",
        "staticlib",
    }:
        target_args = ["--lib"]
    else:
        raise RuntimeError(
            f"artifact profile {recipe.profile_id!r} has unsupported Cargo target contract"
        )

    if build_tool == "cargo":
        command = ["cargo", "build"]
    elif build_tool == "cargo-zigbuild":
        command = ["cargo", "zigbuild"]
    else:
        raise RuntimeError(f"unsupported Cargo build tool {build_tool!r}")

    args = [
        *command,
        "--profile",
        recipe.cargo_profile,
        "--package",
        recipe.package,
        *target_args,
        "--manifest-path",
        str(repo_root / recipe.manifest),
    ]
    if locked:
        args.append("--locked")
    if not recipe.default_features:
        args.append("--no-default-features")
    if recipe.features:
        args.extend(["--features", recipe.feature_argument])
    if target is not None:
        args.extend(["--target", target])
    return args


def load_artifact_profile(
    profile_id: str,
    descriptor_path: Path = DEFAULT_DESCRIPTOR,
) -> CargoArtifactRecipe:
    matches = [
        profile
        for profile in load_artifact_profiles(descriptor_path)
        if profile.profile_id == profile_id
    ]
    if len(matches) != 1:
        raise ArtifactProfileError(
            f"artifact profile {profile_id!r} must occur exactly once; found {len(matches)}"
        )
    return matches[0].cargo


def load_artifact_profiles(
    descriptor_path: Path = DEFAULT_DESCRIPTOR,
) -> tuple[ArtifactProfile, ...]:
    try:
        document = json.loads(
            descriptor_path.read_text(encoding="utf-8"),
            object_pairs_hook=_reject_duplicate_keys,
        )
    except (OSError, json.JSONDecodeError, ValueError) as error:
        raise ArtifactProfileError(
            f"cannot read artifact profile descriptor {descriptor_path}: {error}"
        ) from error

    if not isinstance(document, dict):
        raise ArtifactProfileError("artifact profile descriptor must be a JSON object")
    if document.get("schema_version") != 2:
        raise ArtifactProfileError("artifact profile descriptor schema_version must be 2")

    profiles = document.get("profiles")
    if not isinstance(profiles, list):
        raise ArtifactProfileError(
            "artifact profile descriptor must contain a profiles array"
        )
    if not all(isinstance(profile, dict) for profile in profiles):
        raise ArtifactProfileError(
            "artifact profile descriptor profiles must be JSON objects"
        )

    parsed: list[ArtifactProfile] = []
    seen: set[str] = set()
    for index, profile in enumerate(profiles):
        profile_id = _required_string(profile, "id", f"profile[{index}]")
        if not PROFILE_ID.fullmatch(profile_id):
            raise ArtifactProfileError(
                f"artifact profile id must be a lowercase slug: {profile_id!r}"
            )
        if profile_id in seen:
            raise ArtifactProfileError(
                f"artifact profile {profile_id!r} must occur exactly once; found more than one"
            )
        seen.add(profile_id)
        semantic_target = _required_string(
            profile, "semantic_target", profile_id
        )
        build_only = profile.get("build_only", False)
        if not isinstance(build_only, bool) or (build_only and semantic_target != "web"):
            raise ArtifactProfileError(
                f"artifact profile {profile_id!r} build_only must be a boolean and requires the Web target when enabled"
            )
        parsed.append(
            ArtifactProfile(
                profile_id=profile_id,
                semantic_target=semantic_target,
                cargo=_parse_cargo_recipe(profile, profile_id),
                diagram_families=_parse_diagram_families(profile, profile_id),
                description=profile.get("description", ""),
                capabilities=_required_string_list(
                    profile["expected"], "capabilities", profile_id, allow_empty=True
                ),
                runtime_ids=_required_string_list(
                    profile["expected"], "runtime_ids", profile_id, allow_empty=True
                ),
                outputs=_required_string_list(
                    profile["expected"], "outputs", profile_id, allow_empty=True
                ),
                build_only=build_only,
            )
        )
    return tuple(parsed)


def recommend_artifact_profile(
    host_interface: str,
    *,
    output: str = "svg",
    target: str | None = None,
    descriptor_path: Path = DEFAULT_DESCRIPTOR,
) -> ArtifactProfile:
    """Select a host product without guessing a target or requiring a Rust installation."""
    if host_interface not in RECOMMENDED_PRODUCTS:
        raise ArtifactProfileError(
            "choose a host interface: " + ", ".join(RECOMMENDED_PRODUCTS)
        )
    profiles = {p.profile_id: p for p in load_artifact_profiles(descriptor_path)}
    choices = []
    for profile_id in RECOMMENDED_PRODUCTS[host_interface]:
        if profile_id not in profiles:
            raise ArtifactProfileError(f"recommended product {profile_id!r} is missing")
        choices.append(profiles[profile_id])
    if target is None and len(choices) > 1:
        raise ArtifactProfileError(f"{host_interface} requires an explicit target triple")
    selected = [p for p in choices if target is None or target in p.cargo.build_targets]
    if not selected:
        raise ArtifactProfileError(
            f"{host_interface} does not support target {target!r}; choose one of: "
            + ", ".join(target for p in choices for target in p.cargo.build_targets)
        )
    if len(selected) != 1:
        raise ArtifactProfileError(f"{host_interface} has overlapping recipes for target {target!r}")
    profile = selected[0]
    if output not in profile.outputs:
        alternative = (
            " For PDF/JPEG use the native C SDK on its declared desktop targets."
            if output in {"pdf", "jpeg"} and host_interface != "c" else ""
        )
        raise ArtifactProfileError(
            f"{profile.profile_id} does not provide {output.upper()}; supported outputs: "
            + ", ".join(profile.outputs) + "." + alternative
        )
    return profile


def _parse_diagram_families(profile: dict[str, Any], profile_id: str) -> tuple[str, ...]:
    expected = profile.get("expected")
    if not isinstance(expected, dict):
        raise ArtifactProfileError(f"artifact profile {profile_id!r} has no expected surface")
    families = _required_string_list(
        expected, "diagram_families", profile_id, allow_empty=True
    )
    if any(
        not re.fullmatch(r"[a-z][A-Za-z0-9]*", family) or family == "error"
        for family in families
    ):
        raise ArtifactProfileError(
            f"artifact profile {profile_id!r} diagram_families must contain "
            "logical family IDs excluding error"
        )
    return families


def validate_artifact_profile_manifest(
    root: Path,
    profile: ArtifactProfile,
) -> None:
    recipe = profile.cargo
    manifest_path = root / recipe.manifest
    try:
        if manifest_path.is_symlink() or not manifest_path.is_file():
            raise ArtifactProfileError(
                f"artifact profile {profile.profile_id} manifest must be a regular, "
                f"non-symlink file: {recipe.manifest}"
            )
        document = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    except ArtifactProfileError:
        raise
    except (OSError, UnicodeError, tomllib.TOMLDecodeError) as error:
        raise ArtifactProfileError(
            f"cannot read artifact profile {profile.profile_id} manifest "
            f"{recipe.manifest}: {error}"
        ) from error
    package = document.get("package")
    if not isinstance(package, dict) or package.get("name") != recipe.package:
        raise ArtifactProfileError(
            f"artifact profile {profile.profile_id} package does not match "
            f"{recipe.manifest}"
        )
    manifest_features = document.get("features")
    if not isinstance(manifest_features, dict):
        raise ArtifactProfileError(
            f"artifact profile {profile.profile_id} manifest has no features table"
        )
    referenced_features = set((*recipe.features, *recipe.required_features))
    missing = sorted(referenced_features - manifest_features.keys())
    if missing:
        raise ArtifactProfileError(
            f"artifact profile {profile.profile_id} references missing Cargo features: "
            + ", ".join(missing)
        )


def _parse_cargo_recipe(
    profile: dict[str, Any],
    profile_id: str,
) -> CargoArtifactRecipe:
    cargo = profile.get("cargo")
    if not isinstance(cargo, dict):
        raise ArtifactProfileError(
            f"artifact profile {profile_id!r} has no Cargo recipe"
        )
    _require_exact_fields(
        cargo,
        {
            "package",
            "manifest",
            "profile",
            "default_features",
            "features",
            "target",
            "build_target",
        },
        f"artifact profile {profile_id!r} Cargo recipe",
    )
    package = _required_string(cargo, "package", profile_id)
    manifest = _required_repo_path(cargo, "manifest", profile_id)
    cargo_profile = _required_string(cargo, "profile", profile_id)
    default_features = cargo.get("default_features")
    if not isinstance(default_features, bool):
        raise ArtifactProfileError(
            f"artifact profile {profile_id!r} default_features must be boolean"
        )
    features = _required_string_list(
        cargo,
        "features",
        profile_id,
        allow_empty=True,
    )
    target = cargo.get("target")
    if not isinstance(target, dict):
        raise ArtifactProfileError(
            f"artifact profile {profile_id!r} has no Cargo target"
        )
    _require_exact_fields(
        target,
        {"name", "kinds", "crate_types", "required_features"},
        f"artifact profile {profile_id!r} Cargo target",
    )
    target_name = _required_string(target, "name", profile_id)
    target_kinds = _required_string_list(target, "kinds", profile_id)
    crate_types = _required_string_list(target, "crate_types", profile_id)
    required_features = _required_string_list(
        target,
        "required_features",
        profile_id,
        allow_empty=True,
    )

    build_target = cargo.get("build_target")
    if not isinstance(build_target, dict):
        raise ArtifactProfileError(
            f"artifact profile {profile_id!r} has no build_target"
        )
    build_target_kind = _required_string(build_target, "kind", profile_id)
    if build_target_kind == "host":
        _require_exact_fields(
            build_target,
            {"kind"},
            f"artifact profile {profile_id!r} build_target",
        )
        build_targets: tuple[str, ...] = ()
    elif build_target_kind == "target-set":
        _require_exact_fields(
            build_target,
            {"kind", "triples"},
            f"artifact profile {profile_id!r} build_target",
        )
        build_targets = _required_string_list(build_target, "triples", profile_id)
    else:
        raise ArtifactProfileError(
            f"artifact profile {profile_id!r} has unsupported build_target kind "
            f"{build_target_kind!r}"
        )

    return CargoArtifactRecipe(
        profile_id=profile_id,
        package=package,
        manifest=manifest,
        cargo_profile=cargo_profile,
        default_features=default_features,
        features=features,
        target_name=target_name,
        target_kinds=target_kinds,
        crate_types=crate_types,
        build_target_kind=build_target_kind,
        build_targets=build_targets,
        required_features=required_features,
    )


def _require_exact_fields(
    value: dict[str, Any],
    expected: set[str],
    context: str,
) -> None:
    missing = sorted(expected - value.keys())
    unknown = sorted(value.keys() - expected)
    if missing:
        raise ArtifactProfileError(
            f"{context} is missing fields: {', '.join(missing)}"
        )
    if unknown:
        raise ArtifactProfileError(
            f"{context} has unknown fields: {', '.join(unknown)}"
        )


def _required_string(value: dict[str, Any], field: str, profile_id: str) -> str:
    raw = value.get(field)
    if not isinstance(raw, str) or not raw:
        raise ArtifactProfileError(
            f"artifact profile {profile_id!r} Cargo field {field!r} must be a string"
        )
    return raw


def _required_repo_path(
    value: dict[str, Any],
    field: str,
    profile_id: str,
) -> str:
    raw = _required_string(value, field, profile_id)
    path = PurePosixPath(raw)
    if (
        path.is_absolute()
        or bool(PureWindowsPath(raw).drive)
        or "\\" in raw
        or path.as_posix() != raw
        or not path.parts
        or any(part in {"", ".", ".."} for part in path.parts)
    ):
        raise ArtifactProfileError(
            f"artifact profile {profile_id!r} Cargo field {field!r} must be a "
            "normalized repository-relative path"
        )
    return raw


def _required_string_list(
    cargo: dict[str, Any],
    field: str,
    profile_id: str,
    *,
    allow_empty: bool = False,
) -> tuple[str, ...]:
    value = cargo.get(field)
    if (
        not isinstance(value, list)
        or (not allow_empty and not value)
        or not all(isinstance(item, str) and item for item in value)
    ):
        qualifier = "" if allow_empty else "non-empty "
        raise ArtifactProfileError(
            f"artifact profile {profile_id!r} Cargo field {field!r} must be "
            f"a {qualifier}list of strings"
        )
    values = tuple(value)
    if list(values) != sorted(set(values)):
        raise ArtifactProfileError(
            f"artifact profile {profile_id!r} Cargo field {field!r} must be sorted and unique"
        )
    return values


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile_id", nargs="?")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--list", action="store_true", help="List descriptor products as JSON.")
    mode.add_argument("--describe", metavar="PROFILE", help="Describe one exact product as JSON.")
    mode.add_argument("--recommend", choices=tuple(RECOMMENDED_PRODUCTS),
                      help="Choose a general rendering product for this host interface.")
    parser.add_argument("--output", help="Requested output for --recommend (default: svg).")
    parser.add_argument(
        "--field",
        choices=(
            "features",
            "package",
            "manifest",
            "profile",
            "default-features",
            "target",
            "target-kinds",
            "crate-types",
            "build-target",
            "triples",
        ),
        default=None,
    )
    parser.add_argument("--descriptor", type=Path, default=DEFAULT_DESCRIPTOR)
    mode.add_argument(
        "--build",
        action="store_true",
        help="Execute the descriptor-owned Cargo build recipe.",
    )
    mode.add_argument(
        "--build-host",
        action="store_true",
        help="Build a target-set recipe for the validated active Rust host.",
    )
    parser.add_argument(
        "--build-tool",
        choices=("cargo", "cargo-zigbuild"),
        default="cargo",
        help="Cargo build frontend used with --build.",
    )
    parser.add_argument("--locked", action="store_true", help="Pass --locked to Cargo.")
    parser.add_argument(
        "--target-triple",
        help="Build one triple from a target-set recipe; rejected for host recipes.",
    )
    args = parser.parse_args()

    if args.list or args.describe or args.recommend:
        if args.profile_id or args.field or args.locked or args.build_tool != "cargo":
            parser.error("discovery modes cannot be combined with Cargo recipe selectors")
        if not args.recommend and (args.output or args.target_triple):
            parser.error("--output and discovery --target-triple require --recommend")
        try:
            if args.recommend:
                profile = recommend_artifact_profile(
                    args.recommend, output=args.output or "svg", target=args.target_triple,
                    descriptor_path=args.descriptor,
                )
                result = {"host_interface": args.recommend,
                          "profile": profile.discovery_projection()}
            else:
                profiles = load_artifact_profiles(args.descriptor)
                if args.list:
                    result = [p.discovery_projection() for p in profiles]
                else:
                    profile = next((p for p in profiles if p.profile_id == args.describe), None)
                    if profile is None:
                        raise ArtifactProfileError(f"unknown product {args.describe!r}; use --list")
                    result = profile.discovery_projection()
        except ArtifactProfileError as error:
            parser.error(str(error))
        print(json.dumps(result, indent=2))
        return 0
    if args.profile_id is None:
        parser.error("choose --recommend, --list, --describe, or an exact profile_id")
    if args.output:
        parser.error("--output requires --recommend")
    recipe = load_artifact_profile(args.profile_id, args.descriptor)
    if args.build:
        subprocess.run(
            cargo_build_args(
                recipe,
                locked=args.locked,
                target=args.target_triple,
                build_tool=args.build_tool,
            ),
            cwd=REPO_ROOT,
            check=True,
        )
        return 0
    if args.build_host:
        if args.target_triple is not None:
            parser.error("--target-triple requires --build")
        subprocess.run(
            cargo_host_build_args(
                recipe,
                rustc_host_target(),
                locked=args.locked,
                build_tool=args.build_tool,
            ),
            cwd=REPO_ROOT,
            check=True,
        )
        return 0
    if args.locked or args.target_triple is not None or args.build_tool != "cargo":
        parser.error(
            "--locked, --target-triple, and --build-tool require an execution mode"
        )
    values = {
        "features": recipe.feature_argument,
        "package": recipe.package,
        "manifest": recipe.manifest,
        "profile": recipe.cargo_profile,
        "default-features": "true" if recipe.default_features else "false",
        "target": recipe.target_name,
        "target-kinds": ",".join(recipe.target_kinds),
        "crate-types": recipe.crate_type_argument,
        "build-target": recipe.build_target_kind,
        "triples": recipe.build_target_argument,
    }
    print(values[args.field or "features"])
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
