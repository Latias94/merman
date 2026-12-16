#!/usr/bin/env python3
"""Verify repository hygiene, public privacy, doc links, and agent-doc command validity."""

from __future__ import annotations

import argparse
from pathlib import Path
import re
import subprocess
import sys
import tomllib


SCRATCH_FILE_RE = re.compile(
    r"(?:^|/)(?:.*HANDOFF.*\.md|scratch/.*|.*\.log)$",
    re.IGNORECASE,
)
PRIVATE_PATH_RE = re.compile(
    r"(?:[A-Za-z]:\\(?:Users|_agent-scratch|_repo-ref)\\|/Users/[A-Za-z0-9._-]+/|\$AGENT_SCRATCH\b)"
)
PRIVATE_LAN_IP_RE = re.compile(
    r"\b(?:192\.168\.\d{1,3}\.\d{1,3}|100\.(?:6[4-9]|[7-9]\d|1[01]\d|12[0-7])\.\d{1,3}\.\d{1,3})\b"
)
MARKDOWN_LINK_RE = re.compile(r"\[[^\]]*\]\((?P<target>[^)\s]+)(?:\s+[^)]*)?\)")
MARKDOWN_HEADING_RE = re.compile(r"^#{1,6}\s+(?P<heading>.+?)\s*#*$")
XTASK_CMD_RE = re.compile(r"xtask\s+(?:--[^\s]+\s+)*--\s+(?P<cmd>[a-z][a-z0-9-]+)")
XTASK_MATCH_ARM_RE = re.compile(r'"(?P<cmd>[a-z][a-z0-9-]+)"\s*=>')
TEST_HARNESS_PATH_ATTR_RE = re.compile(r'^\s*#\[path\s*=\s*"(?P<path>[^"]+)"\]', re.MULTILINE)
FRONTMATTER_RE = re.compile(r"\A---\r?\n(?P<body>.*?)\r?\n---\r?\n", re.DOTALL)
GOVERNED_OPERATOR_DOCS = (
    "docs/development/CI.md",
    "docs/performance/BENCHMARKING.md",
    "docs/performance/RUNBOOK.md",
    "docs/release/RELEASING.md",
)


def collect_xtask_commands(root: Path) -> set[str]:
    main_rs = root / "crates/xtask/src/main.rs"
    if not main_rs.is_file():
        return set()
    commands = set(XTASK_MATCH_ARM_RE.findall(main_rs.read_text(encoding="utf-8")))
    commands.add("help")
    diagrams_rs = root / "crates/xtask/src/cmd/compare/diagrams.rs"
    if diagrams_rs.is_file():
        commands.update(
            re.findall(r'"(compare-[a-z0-9-]+-svgs)"', diagrams_rs.read_text(encoding="utf-8"))
        )
    return commands


def check_scratch_tracked_files(tracked_files: list[str]) -> list[str]:
    violations: list[str] = []
    for rel in tracked_files:
        if rel.startswith(("vendor/", "fixtures/", "target/")):
            continue
        if SCRATCH_FILE_RE.search(rel):
            violations.append(
                f"[scratch] `{rel}` looks like a temporary handoff, scratch, or log file; keep it under ignored `target/`"
            )
    return violations


def check_public_privacy(root: Path, files: list[Path]) -> list[str]:
    violations: list[str] = []
    for path in files:
        if not path.is_file():
            continue
        rel = path.relative_to(root).as_posix()
        text = path.read_text(encoding="utf-8", errors="replace")
        for line_no, line in enumerate(text.splitlines(), start=1):
            if PRIVATE_PATH_RE.search(line):
                violations.append(
                    f"[privacy] `{rel}:{line_no}` contains a local machine path or `$AGENT_SCRATCH` reference"
                )
            if PRIVATE_LAN_IP_RE.search(line):
                violations.append(
                    f"[privacy] `{rel}:{line_no}` contains a private LAN/Tailscale IP address"
                )
    return violations


def markdown_heading_slugs(text: str) -> set[str]:
    slugs: set[str] = set()
    counts: dict[str, int] = {}
    in_fence = False
    for line in text.splitlines():
        stripped = line.lstrip()
        if stripped.startswith(("```", "~~~")):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        match = MARKDOWN_HEADING_RE.match(line)
        if match is None:
            continue
        heading = re.sub(r"`([^`]*)`", r"\1", match.group("heading"))
        heading = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", heading)
        heading = heading.lower().strip()
        slug = re.sub(r"[^\w\s-]", "", heading)
        slug = re.sub(r"\s+", "-", slug)
        if slug in counts:
            counts[slug] += 1
            slug = f"{slug}-{counts[slug]}"
        else:
            counts[slug] = 0
        slugs.add(slug)
    return slugs


def check_relative_markdown_links(root: Path, files: list[Path]) -> list[str]:
    violations: list[str] = []
    slug_cache: dict[Path, set[str]] = {}

    def get_slugs(target_path: Path) -> set[str]:
        resolved_target = target_path.resolve()
        if resolved_target not in slug_cache:
            slug_cache[resolved_target] = markdown_heading_slugs(
                resolved_target.read_text(encoding="utf-8", errors="replace")
            )
        return slug_cache[resolved_target]

    for path in files:
        if not path.is_file():
            continue
        rel = path.relative_to(root).as_posix()
        in_fence = False
        for line_no, line in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines(), start=1):
            if line.lstrip().startswith(("```", "~~~")):
                in_fence = not in_fence
                continue
            if in_fence:
                continue
            for match in MARKDOWN_LINK_RE.finditer(line):
                target = match.group("target").strip()
                if target.startswith(("http://", "https://", "mailto:")):
                    continue
                if target.startswith("#"):
                    anchor = target[1:]
                    if anchor and anchor not in get_slugs(path):
                        violations.append(
                            f"[link] `{rel}:{line_no}` points to missing anchor `{target}`"
                        )
                    continue
                rel_part, _, anchor = target.partition("#")
                if not rel_part or "<" in rel_part or ">" in rel_part:
                    continue
                resolved = (path.parent / rel_part).resolve()
                if not resolved.exists():
                    violations.append(f"[link] `{rel}:{line_no}` points to missing `{target}`")
                    continue
                if anchor and resolved.is_file() and resolved.suffix.lower() == ".md":
                    if anchor not in get_slugs(resolved):
                        violations.append(
                            f"[link] `{rel}:{line_no}` points to missing anchor `#{anchor}` in `{rel_part}`"
                        )
    return violations


def check_skill_frontmatter(root: Path) -> list[str]:
    skills_root = root / ".agents/skills"
    if not skills_root.is_dir():
        return []
    violations: list[str] = []
    for skill_dir in sorted(p for p in skills_root.iterdir() if p.is_dir()):
        skill_md = skill_dir / "SKILL.md"
        if not skill_md.is_file():
            violations.append(f"[skill] `.agents/skills/{skill_dir.name}` is missing `SKILL.md`")
            continue
        text = skill_md.read_text(encoding="utf-8", errors="replace")
        match = FRONTMATTER_RE.match(text)
        if match is None:
            violations.append(f"[skill] `.agents/skills/{skill_dir.name}/SKILL.md` is missing YAML frontmatter")
            continue
        body = match.group("body")
        name_match = re.search(r"(?m)^name:\s*(?P<name>.+?)\s*$", body)
        desc_match = re.search(r"(?m)^description:\s*(?P<desc>.+?)\s*$", body)
        if name_match is None or name_match.group("name").strip("'\"") != skill_dir.name:
            violations.append(
                f"[skill] `.agents/skills/{skill_dir.name}/SKILL.md` frontmatter `name` must match directory `{skill_dir.name}`"
            )
        if desc_match is None or not desc_match.group("desc").strip("'\""):
            violations.append(
                f"[skill] `.agents/skills/{skill_dir.name}/SKILL.md` frontmatter is missing non-empty `description`"
            )
    return violations


def check_xtask_commands(root: Path, files: list[Path]) -> list[str]:
    known = collect_xtask_commands(root)
    if not known:
        return []
    violations: list[str] = []
    for path in files:
        if not path.is_file():
            continue
        rel = path.relative_to(root).as_posix()
        text = path.read_text(encoding="utf-8", errors="replace")
        for line_no, line in enumerate(text.splitlines(), start=1):
            for match in XTASK_CMD_RE.finditer(line):
                cmd = match.group("cmd")
                if cmd not in known and not (cmd.startswith("compare-") and "<" in line):
                    violations.append(
                        f"[xtask] `{rel}:{line_no}` references nonexistent xtask command `{cmd}`"
                    )
    return violations


def check_explicit_test_harnesses(root: Path) -> list[str]:
    crates_root = root / "crates"
    if not crates_root.is_dir():
        return []
    violations: list[str] = []
    for manifest in sorted(crates_root.glob("*/Cargo.toml")):
        data = tomllib.loads(manifest.read_text(encoding="utf-8"))
        package = data.get("package", {})
        if package.get("autotests", True) is not False:
            continue
        crate_dir = manifest.parent
        tests_dir = crate_dir / "tests"
        if not tests_dir.is_dir():
            continue
        crate_rel = crate_dir.relative_to(root).as_posix()
        top_level_files = {p.name for p in tests_dir.glob("*.rs")}
        owners: dict[str, list[str]] = {}
        for entry in data.get("test", []):
            name = entry.get("name", "<unnamed>")
            rel_path = entry.get("path", f"tests/{name}.rs")
            target = (crate_dir / rel_path).resolve()
            if not target.is_file():
                violations.append(
                    f"[tests] `{crate_rel}/Cargo.toml` declares `[[test]]` `{name}` at missing `{rel_path}`"
                )
                continue
            if target.parent == tests_dir.resolve() and target.name in top_level_files:
                owners.setdefault(target.name, []).append(f"[[test]] {name}")
            harness_text = target.read_text(encoding="utf-8", errors="replace")
            for match in TEST_HARNESS_PATH_ATTR_RE.finditer(harness_text):
                included = (target.parent / match.group("path")).resolve()
                if included.parent == tests_dir.resolve() and included.name in top_level_files:
                    owners.setdefault(included.name, []).append(f"{name} ({rel_path})")
        for filename in sorted(top_level_files):
            registrations = owners.get(filename, [])
            if not registrations:
                violations.append(
                    f"[tests] `{crate_rel}/tests/{filename}` is orphaned under `autotests = false`; register it in `Cargo.toml` or a consolidated test harness"
                )
            elif len(registrations) > 1:
                joined = ", ".join(registrations)
                violations.append(
                    f"[tests] `{crate_rel}/tests/{filename}` is registered in multiple `[[test]]` harnesses ({joined})"
                )
    return violations


def _git_tracked_files(root: Path) -> list[str]:
    result = subprocess.run(
        ["git", "ls-files"],
        cwd=root,
        check=True,
        capture_output=True,
        text=True,
    )
    return result.stdout.splitlines()


def verify_repository(root: Path, *, check_skill_commands: bool = True) -> list[str]:
    tracked = _git_tracked_files(root)
    violations: list[str] = []
    violations.extend(check_scratch_tracked_files(tracked))

    root_agent_docs = [
        root / rel for rel in ("AGENTS.md", "CONTEXT.md", "docs/README.md") if (root / rel).is_file()
    ]
    governed_operator_docs = [
        root / rel for rel in GOVERNED_OPERATOR_DOCS if (root / rel).is_file()
    ]
    skill_docs = sorted((root / ".agents").rglob("*.md")) if (root / ".agents").is_dir() else []
    docs_md = sorted((root / "docs").rglob("*.md")) if (root / "docs").is_dir() else []

    violations.extend(check_public_privacy(root, root_agent_docs + skill_docs + docs_md))
    violations.extend(
        check_relative_markdown_links(root, root_agent_docs + governed_operator_docs + skill_docs)
    )
    violations.extend(check_skill_frontmatter(root))

    xtask_targets = list(root_agent_docs)
    if check_skill_commands:
        xtask_targets.extend(skill_docs)
    violations.extend(check_xtask_commands(root, xtask_targets))
    violations.extend(check_explicit_test_harnesses(root))
    return violations


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Verify repository hygiene, public privacy, doc links, and agent-doc command validity."
    )
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    violations = verify_repository(args.root.resolve())
    if violations:
        for item in violations:
            print(f"error: {item}", file=sys.stderr)
        return 1
    print("repository hygiene valid")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
