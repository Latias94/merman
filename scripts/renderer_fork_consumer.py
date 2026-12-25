"""Compile the SVG and PDF fork interfaces before and after publication."""

from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import tarfile
import tempfile
import tomllib
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen

from scripts.release_registry_dependents import (
    PackageSpec,
    RegistryDependentError,
    run_cargo_check,
    toml_string,
    validate_candidate,
)


# Compatibility floors for the published series, documented in RELEASING.md.
FORK_REQUIREMENTS = {
    "merman-krilla": "^0.9.0",
    "merman-krilla-svg": "^0.9.0",
    "merman-resvg": "^0.51.0",
    "merman-usvg": "^0.51.0",
}
FORK_WORKSPACE_PATHS = {
    "merman-krilla": Path("vendor/krilla"),
    "merman-krilla-svg": Path("vendor/krilla-svg"),
    "merman-resvg": Path("vendor/resvg"),
    "merman-usvg": Path("vendor/usvg"),
}
CRATES_IO_SOURCE = "registry+https://github.com/rust-lang/crates.io-index"
CRATES_IO_INDEX = "https://index.crates.io"
CONSUMER = '''\
use krilla_svg::SurfaceExt;
use resvg::tiny_skia::{Pixmap, Transform};

fn main() {
    let tree = usvg::Tree::from_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16">
            <rect width="16" height="16"/>
        </svg>"#,
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    )
    .expect("valid smoke SVG");
    let mut pixmap = Pixmap::new(16, 16).expect("valid raster size");
    resvg::render(&tree, Transform::identity(), &mut pixmap.as_mut());

    let mut document = krilla::Document::new();
    let size = krilla::geom::Size::from_wh(16.0, 16.0).expect("valid page size");
    let page_settings =
        krilla::page::PageSettings::from_wh(size.width(), size.height()).expect("valid page size");
    let mut page = document.start_page_with(page_settings);
    let mut surface = page.surface();
    surface
        .draw_svg(&tree, size, krilla_svg::SvgSettings::default())
        .expect("SVG drawn on the PDF surface");
    surface.finish();
    page.finish();
    document.finish().expect("valid smoke PDF");
}
'''


def _parse_stable_semver(version: str) -> tuple[int, int, int] | None:
    if "-" in version or "+" in version:
        return None
    parts = version.split(".")
    if len(parts) != 3 or not all(part.isdigit() for part in parts):
        return None
    return int(parts[0]), int(parts[1]), int(parts[2])


def _matches_caret_requirement(version: str, requirement: str) -> bool:
    parsed_version = _parse_stable_semver(version)
    parsed_floor = _parse_stable_semver(requirement.removeprefix("^"))
    if parsed_version is None or parsed_floor is None:
        return False
    v_major, v_minor, v_patch = parsed_version
    r_major, r_minor, r_patch = parsed_floor
    if r_major > 0:
        return v_major == r_major and (v_minor, v_patch) >= (r_minor, r_patch)
    if r_minor > 0:
        return v_major == 0 and v_minor == r_minor and v_patch >= r_patch
    return (v_major, v_minor, v_patch) == (0, 0, r_patch)


def _sparse_index_url(name: str, registry_index: str = CRATES_IO_INDEX) -> str:
    lower = name.lower()
    base = registry_index.rstrip("/")
    if len(lower) == 1:
        return f"{base}/1/{lower}"
    if len(lower) == 2:
        return f"{base}/2/{lower}"
    if len(lower) == 3:
        return f"{base}/3/{lower[0]}/{lower}"
    return f"{base}/{lower[:2]}/{lower[2:4]}/{lower}"


def _registry_has_compatible_version(
    name: str,
    requirement: str,
    *,
    registry_index: str = CRATES_IO_INDEX,
) -> bool:
    url = _sparse_index_url(name, registry_index)
    request = Request(url, headers={"User-Agent": "merman-renderer-fork-consumer"})
    try:
        with urlopen(request, timeout=30) as response:
            body = response.read().decode("utf-8")
    except HTTPError as error:
        if error.code == 404:
            return False
        raise RegistryDependentError(
            f"failed to query crates.io sparse index for {name} ({error.code}): {error}"
        ) from error
    except (OSError, URLError) as error:
        raise RegistryDependentError(
            f"failed to query crates.io sparse index for {name}: {error}"
        ) from error
    for line in body.splitlines():
        if not line.strip():
            continue
        record = json.loads(line)
        if not record.get("yanked", False) and _matches_caret_requirement(
            str(record.get("vers", "")), requirement
        ):
            return True
    return False


def _extract_archive(archive: Path, destination: Path, spec: PackageSpec, label: str) -> Path:
    try:
        with tarfile.open(archive, "r:gz") as package:
            package.extractall(destination, filter="data")
    except tarfile.TarError as error:
        raise RegistryDependentError(f"cannot extract candidate {label}: {error}") from error
    return validate_candidate(destination / f"{spec.name}-{spec.version}", spec)


def _format_toml_value(value) -> str:
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, str):
        return toml_string(value)
    if isinstance(value, list):
        return "[" + ", ".join(_format_toml_value(item) for item in value) + "]"
    if isinstance(value, dict):
        return "{ " + ", ".join(f"{k} = {_format_toml_value(v)}" for k, v in value.items()) + " }"
    raise RegistryDependentError(f"unsupported TOML value in workspace dependency: {value!r}")


def _resolve_workspace_dependency(dep_key: str, local_spec: dict, workspace_deps: dict) -> str:
    if dep_key not in workspace_deps:
        raise RegistryDependentError(
            f"missing workspace.dependencies.{dep_key} while staging unpublished fork sibling"
        )
    base = workspace_deps[dep_key]
    merged: dict = {"version": base} if isinstance(base, str) else dict(base)
    merged.pop("path", None)
    base_features = list(merged.get("features", []))
    local_features = list(local_spec.get("features", []))
    combined_features = list(dict.fromkeys(base_features + local_features))
    for key, value in local_spec.items():
        if key in {"workspace", "features"}:
            continue
        merged[key] = value
    if combined_features:
        merged["features"] = combined_features
    else:
        merged.pop("features", None)
    return f"{dep_key} = {_format_toml_value(merged)}"


def _rewrite_manifest_without_workspace_paths(manifest_path: Path, workspace_deps: dict) -> None:
    text = manifest_path.read_text(encoding="utf-8")
    parsed = tomllib.loads(text)
    in_dep_section = False
    current_section: dict | None = None
    rewritten: list[str] = []
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("[") and stripped.endswith("]"):
            header = stripped[1:-1].strip()
            in_dep_section = header in {"dependencies", "dev-dependencies", "build-dependencies"}
            current_section = parsed.get(header) if in_dep_section else None
            rewritten.append(line)
            continue
        if in_dep_section and current_section and "=" in line and not stripped.startswith("#"):
            dep_key = line.split("=", 1)[0].strip()
            dep_spec = current_section.get(dep_key)
            if isinstance(dep_spec, dict) and dep_spec.get("workspace") is True:
                rewritten.append(_resolve_workspace_dependency(dep_key, dep_spec, workspace_deps))
                continue
        rewritten.append(line)
    manifest_path.write_text("\n".join(rewritten) + "\n", encoding="utf-8")


def _stage_unpublished_siblings(
    candidate: PackageSpec,
    *,
    repo_root: Path,
    root: Path,
    sibling_published,
) -> dict[str, tuple[str, Path]]:
    sibling_patches: dict[str, tuple[str, Path]] = {}
    workspace_deps: dict | None = None
    for name, requirement in FORK_REQUIREMENTS.items():
        if name == candidate.name:
            continue
        source_dir = repo_root / FORK_WORKSPACE_PATHS[name]
        workspace_manifest = source_dir / "Cargo.toml"
        if not workspace_manifest.is_file():
            continue
        if sibling_published(name, requirement):
            continue
        manifest = tomllib.loads(workspace_manifest.read_text(encoding="utf-8"))
        version = manifest.get("package", {}).get("version")
        if not isinstance(version, str) or not _matches_caret_requirement(version, requirement):
            raise RegistryDependentError(
                f"unpublished sibling {name} workspace version {version!r} does not satisfy {requirement}"
            )
        if workspace_deps is None:
            root_manifest = repo_root / "Cargo.toml"
            if root_manifest.is_file():
                workspace_deps = (
                    tomllib.loads(root_manifest.read_text(encoding="utf-8"))
                    .get("workspace", {})
                    .get("dependencies", {})
                )
            else:
                workspace_deps = {}
        staged_dir = root / "siblings" / f"{name}-{version}"
        shutil.copytree(source_dir, staged_dir)
        _rewrite_manifest_without_workspace_paths(staged_dir / "Cargo.toml", workspace_deps)
        validated = validate_candidate(staged_dir, PackageSpec(name, version))
        sibling_patches[name] = (version, validated)
    return sibling_patches


def _manifest(
    candidate: PackageSpec,
    candidate_path: Path | None,
    sibling_patches: dict[str, tuple[str, Path]] | None = None,
) -> str:
    lines = [
        "[workspace]",
        "[package]",
        'name = "merman-renderer-fork-consumer"',
        'version = "0.0.0"',
        'edition = "2024"',
        "publish = false",
        "",
        "[dependencies]",
    ]
    for name, registry_requirement in FORK_REQUIREMENTS.items():
        alias = name.removeprefix("merman-")
        requirement = f"={candidate.version}" if name == candidate.name else registry_requirement
        lines.append(
            f'{alias} = {{ package = "{name}", version = "{requirement}", default-features = false }}'
        )
    patches: dict[str, Path] = {}
    if candidate_path is not None:
        patches[candidate.name] = candidate_path
    if sibling_patches:
        for name, (_, path) in sibling_patches.items():
            patches[name] = path
    if patches:
        lines.extend(["", "[patch.crates-io]"])
        for name in sorted(patches):
            lines.append(f'{name} = {{ path = {toml_string(str(patches[name]))} }}')
    return "\n".join(lines) + "\n"


def _verify_resolution(
    metadata: dict,
    candidate: PackageSpec,
    candidate_path: Path | None,
    sibling_patches: dict[str, tuple[str, Path]] | None = None,
) -> dict[str, str]:
    # Cargo enforces the manifest requirements. Check the identity and source of each fork.
    resolved_ids = {node["id"] for node in metadata["resolve"]["nodes"]}
    resolved_versions = {}
    sibling_patches = sibling_patches or {}
    for name, requirement in FORK_REQUIREMENTS.items():
        selected = [
            package for package in metadata["packages"]
            if package["name"] == name and package["id"] in resolved_ids
        ]
        is_candidate = name == candidate.name
        sibling_patch = sibling_patches.get(name)
        if is_candidate and candidate_path is not None:
            local_path: Path | None = candidate_path
            expected_version: str | None = candidate.version
        elif not is_candidate and sibling_patch is not None:
            expected_version, local_path = sibling_patch
        else:
            local_path = None
            expected_version = candidate.version if is_candidate else None
        expected_source = None if local_path is not None else CRATES_IO_SOURCE
        valid = len(selected) == 1 and selected[0]["source"] == expected_source
        if valid and expected_version is not None:
            valid = selected[0]["version"] == expected_version
        if valid and local_path is not None:
            valid = Path(selected[0]["manifest_path"]).resolve() == (local_path / "Cargo.toml").resolve()
        if not valid:
            expected = (
                f"{expected_version} from the extracted archive" if local_path is not None
                else f"matching {candidate.version if is_candidate else requirement} from crates.io"
            )
            observed = [(package["version"], package["source"]) for package in selected]
            raise RegistryDependentError(
                f"expected exactly one {name} {expected}; resolved {observed}"
            )
        resolved_versions[name] = selected[0]["version"]
    return resolved_versions


def verify(
    archive: Path | None,
    *,
    candidate: str,
    version: str,
    repo_root: Path,
    target_directory: Path,
    run_check=run_cargo_check,
    sibling_published=_registry_has_compatible_version,
) -> None:
    spec = PackageSpec(candidate, version)
    if candidate not in FORK_REQUIREMENTS:
        raise RegistryDependentError(f"unknown renderer fork: {candidate}")
    label = archive.name if archive is not None else f"{candidate} {version} from crates.io"
    toolchain = tomllib.loads((repo_root / "rust-toolchain.toml").read_text(encoding="utf-8"))
    with tempfile.TemporaryDirectory(prefix="merman-renderer-fork-") as temporary:
        root = Path(temporary)
        candidate_path = None
        if archive is not None:
            candidate_path = _extract_archive(archive, root / "unpacked", spec, label)

        sibling_patches = _stage_unpublished_siblings(
            spec,
            repo_root=repo_root,
            root=root,
            sibling_published=sibling_published,
        )

        project = root / "consumer"
        (project / "src").mkdir(parents=True)
        (project / "src/main.rs").write_text(CONSUMER, encoding="utf-8")
        (project / "Cargo.toml").write_text(
            _manifest(spec, candidate_path, sibling_patches), encoding="utf-8"
        )
        # The consumer lives outside the checkout, so select the repository toolchain explicitly.
        env = {
            **os.environ,
            "RUSTUP_TOOLCHAIN": toolchain["toolchain"]["channel"],
            "CARGO_TARGET_DIR": str(target_directory.resolve()),
            "CARGO_TERM_COLOR": "never",
        }

        resolved = run_check(["cargo", "metadata", "--format-version", "1"], cwd=project, env=env)
        if resolved.returncode:
            detail = (resolved.stderr or resolved.stdout).strip()
            raise RegistryDependentError(f"could not resolve registry siblings for {label}: {detail}")
        resolved_versions = _verify_resolution(
            json.loads(resolved.stdout), spec, candidate_path, sibling_patches
        )

        checked = run_check(["cargo", "check", "--locked"], cwd=project, env=env)
        if checked.returncode:
            detail = (checked.stderr or checked.stdout).strip()
            raise RegistryDependentError(f"fork consumer failed with {label}: {detail}")

    siblings = ", ".join(
        f"{name} {resolved_version}"
        + (" (staged workspace sibling)" if name in sibling_patches else "")
        for name, resolved_version in resolved_versions.items() if name != candidate
    )
    print(f"Compiled {label} with siblings {siblings}")
