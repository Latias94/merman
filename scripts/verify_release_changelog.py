#!/usr/bin/env python3
"""Verify that release changelog projections name the requested version."""

from __future__ import annotations

import argparse
from datetime import date
import re
import sys
import tomllib
from pathlib import Path

try:
    from scripts.release_version import parse_release_version
except ModuleNotFoundError:
    from release_version import parse_release_version


CHANGELOG_PATHS = (
    Path("CHANGELOG.md"),
    Path("platforms/node/CHANGELOG.md"),
    Path("platforms/flutter/CHANGELOG.md"),
    Path("platforms/python/merman/CHANGELOG.md"),
    Path("platforms/android/CHANGELOG.md"),
    Path("platforms/apple/CHANGELOG.md"),
)
RELEASE_HEADING = re.compile(
    r"^##\s+\[(?P<version>[^]]+)\](?:\s+-\s+(?P<date>.+?))?\s*$"
)
MERMAID_FENCE = re.compile(r"^\s*```+\s*mermaid\b", re.IGNORECASE)
MARKDOWN_LINK = re.compile(r"\[[^\]]*\]\((?P<target>[^)\s]+)(?:\s+[^)]*)?\)")
HTML_IMG_SRC = re.compile(r"""<img\b[^>]*\bsrc\s*=\s*["'](?P<src>[^"']+)["']""", re.IGNORECASE)
ACTIONS_RUN_URL = re.compile(r"https?://github\.com/[^/\s]+/[^/\s]+/actions/runs/\d+")
INTERNAL_CHANGELOG_SECTION = re.compile(r"^###\s+(?:CI|Maintenance)\s*$", re.IGNORECASE)
INTERNAL_CI_CHURN_RE = re.compile(
    r"\b(?:ubuntu-\d+\.\d+|macos-\d+(?:-intel)?|windows-20\d\d|xtask\s+verify-architecture|feature-contracts)\b",
    re.IGNORECASE,
)
HEADING_RE = re.compile(r"^(#{1,6})\s+(?P<title>.+?)\s*$")


class ReleaseChangelogError(ValueError):
    """A changelog projection cannot be associated with the requested release."""


def _github_heading_slug(title: str) -> str:
    cleaned = re.sub(r"`([^`]*)`", r"\1", title)
    cleaned = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", cleaned)
    cleaned = cleaned.strip().lower()
    cleaned = re.sub(r"[^\w\s-]", "", cleaned)
    cleaned = re.sub(r"\s+", "-", cleaned)
    return cleaned


def _markdown_heading_slugs(path: Path) -> set[str]:
    text = path.read_text(encoding="utf-8", errors="replace")
    slugs: set[str] = set()
    counts: dict[str, int] = {}
    in_fence = False
    for line in text.splitlines():
        if line.lstrip().startswith("```"):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        match = HEADING_RE.match(line)
        if match is None:
            continue
        base = _github_heading_slug(match.group("title"))
        if not base:
            continue
        seen = counts.get(base, 0)
        counts[base] = seen + 1
        slugs.add(base if seen == 0 else f"{base}-{seen}")
    return slugs


def _verify_changelog_content(root: Path, relative_path: Path, text: str) -> None:
    """Enforce mechanical changelog invariants previously maintained only in skill prose."""
    in_unreleased = False
    unreleased_start_line: int | None = None
    unreleased_has_content = False
    in_fence = False
    slug_cache: dict[Path, set[str]] = {}
    base_dir = (root / relative_path).parent

    for line_number, line in enumerate(text.splitlines(), start=1):
        heading = RELEASE_HEADING.match(line)
        if heading is not None and not in_fence:
            if in_unreleased and not unreleased_has_content:
                raise ReleaseChangelogError(
                    f"{relative_path}:{unreleased_start_line} has an empty [Unreleased] section; "
                    "omit [Unreleased] from unaffected changelogs until a user-visible change applies"
                )
            in_unreleased = heading.group("version") == "Unreleased"
            if in_unreleased:
                unreleased_start_line = line_number
                unreleased_has_content = False
            continue

        if in_unreleased and line.strip():
            unreleased_has_content = True

        stripped = line.lstrip()
        if stripped.startswith("```"):
            if not in_fence and MERMAID_FENCE.match(line):
                raise ReleaseChangelogError(
                    f"{relative_path}:{line_number} uses a ```mermaid code fence; "
                    "use plain ``` or ```text fences so GitHub renders the source verbatim"
                )
            in_fence = not in_fence
            continue

        if in_fence:
            continue

        if in_unreleased and ACTIONS_RUN_URL.search(line):
            raise ReleaseChangelogError(
                f"{relative_path}:{line_number} contains a GitHub Actions run URL in [Unreleased]; "
                "record release-operations run logs in docs/release/PUBLISH_ORDER.md"
            )

        if in_unreleased and INTERNAL_CHANGELOG_SECTION.match(line):
            raise ReleaseChangelogError(
                f"{relative_path}:{line_number} uses an internal `{line.strip()}` heading in [Unreleased]; "
                "keep CI and internal maintenance churn out of user-facing changelogs"
            )

        if in_unreleased and (churn := INTERNAL_CI_CHURN_RE.search(line)) is not None:
            raise ReleaseChangelogError(
                f"{relative_path}:{line_number} includes internal CI detail `{churn.group(0)}` in [Unreleased]; "
                "omit internal CI runner/sharding/verifier maintenance from user-facing changelogs"
            )

        for match in MARKDOWN_LINK.finditer(line):
            target = match.group("target").strip()
            if target.startswith(("http://", "https://", "mailto:", "#")):
                continue
            rel_part, _, fragment = target.partition("#")
            if not rel_part:
                continue
            resolved = (base_dir / rel_part).resolve()
            if not resolved.exists():
                raise ReleaseChangelogError(
                    f"{relative_path}:{line_number} has broken relative link `{target}`"
                )
            if in_unreleased and fragment and resolved.is_file() and resolved.suffix.lower() == ".md":
                slugs = slug_cache.get(resolved)
                if slugs is None:
                    slugs = _markdown_heading_slugs(resolved)
                    slug_cache[resolved] = slugs
                if fragment.lower() not in slugs:
                    raise ReleaseChangelogError(
                        f"{relative_path}:{line_number} has broken anchor `#{fragment}` in `{target}`"
                    )

        for match in HTML_IMG_SRC.finditer(line):
            src = match.group("src").strip()
            if src.startswith(("http://", "https://", "data:")):
                continue
            resolved = (base_dir / src).resolve()
            if not resolved.exists():
                raise ReleaseChangelogError(
                    f"{relative_path}:{line_number} has broken relative <img> src `{src}`"
                )

    if in_unreleased and not unreleased_has_content:
        raise ReleaseChangelogError(
            f"{relative_path}:{unreleased_start_line} has an empty [Unreleased] section; "
            "omit [Unreleased] from unaffected changelogs until a user-visible change applies"
        )


def expected_heading_version(path: Path, version: str) -> str:
    parsed = parse_release_version(version, allow_v_prefix=False)
    if path == Path("platforms/python/merman/CHANGELOG.md"):
        return parsed.to_pep440()
    return parsed.canonical


def first_release_heading(
    text: str, path: Path, *, require_date: bool = False,
) -> tuple[str, str]:
    first: tuple[str, str] | None = None
    for line_number, line in enumerate(text.splitlines(), start=1):
        match = RELEASE_HEADING.match(line)
        if match is None:
            continue
        if match.group("version") == "Unreleased":
            if require_date:
                raise ReleaseChangelogError(
                    f"{path}:{line_number} contains an Unreleased section; assign it to a "
                    "dated version before immutable release preflight"
                )
            if match.group("date") is None:
                continue
        if first is None:
            heading_date = match.group("date")
            if match.group("version") == "Unreleased":
                if heading_date is not None:
                    raise ReleaseChangelogError(
                        f"{path}:{line_number} unversioned Unreleased heading must not have a date/status"
                    )
                return "Unreleased", "Unreleased"
            if heading_date is None:
                raise ReleaseChangelogError(
                    f"{path}:{line_number} first release heading has no date/status"
                )
            first = (match.group("version"), heading_date)
    if first is None:
        raise ReleaseChangelogError(f"{path} has no release heading")
    return first


def verify_repository(
    root: Path,
    version: str,
    *,
    require_date: bool = False,
) -> None:
    for relative_path in CHANGELOG_PATHS:
        path = root / relative_path
        try:
            text = path.read_text(encoding="utf-8")
        except OSError as exc:
            raise ReleaseChangelogError(f"cannot read {relative_path}: {exc}") from exc
        actual_version, release_date = first_release_heading(
            text, relative_path, require_date=require_date,
        )
        expected_version = expected_heading_version(relative_path, version)
        if actual_version == "Unreleased":
            if require_date:
                raise ReleaseChangelogError(
                    f"{relative_path} must be versioned and dated before immutable release preflight"
                )
            _verify_changelog_content(root, relative_path, text)
            continue
        if actual_version != expected_version:
            raise ReleaseChangelogError(
                f"{relative_path} starts with {actual_version!r}, expected {expected_version!r}"
            )
        if release_date == "Unreleased":
            if require_date:
                raise ReleaseChangelogError(
                    f"{relative_path} must be dated before immutable release preflight"
                )
            _verify_changelog_content(root, relative_path, text)
            continue
        try:
            if re.fullmatch(r"\d{4}-\d{2}-\d{2}", release_date) is None:
                raise ValueError("release date must use YYYY-MM-DD")
            date.fromisoformat(release_date)
        except ValueError as exc:
            raise ReleaseChangelogError(
                f"{relative_path} has invalid release date/status {release_date!r}"
            ) from exc
        _verify_changelog_content(root, relative_path, text)


def workspace_version(root: Path) -> str:
    manifest_path = root / "Cargo.toml"
    with manifest_path.open("rb") as manifest:
        data = tomllib.load(manifest)
    version = data.get("workspace", {}).get("package", {}).get("version")
    if not isinstance(version, str) or not version.strip():
        raise ReleaseChangelogError(f"{manifest_path} is missing [workspace.package].version")
    return version


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Verify root and platform changelog projections for one release version."
    )
    parser.add_argument(
        "--version",
        help="expected release version (defaults to [workspace.package].version in Cargo.toml)",
    )
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument(
        "--require-date",
        action="store_true",
        help="reject Unreleased projections before immutable preflight",
    )
    args = parser.parse_args()
    try:
        resolved_root = args.root.resolve()
        raw_version = args.version or workspace_version(resolved_root)
        canonical = parse_release_version(raw_version, allow_v_prefix=False).canonical
        verify_repository(
            resolved_root,
            canonical,
            require_date=args.require_date,
        )
    except (OSError, ValueError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    print(f"release changelogs are valid for {canonical}" + (" preflight" if args.require_date else " preparation"))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
