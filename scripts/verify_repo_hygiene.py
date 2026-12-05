#!/usr/bin/env python3
"""Verify repository hygiene, public privacy, doc links, and agent-doc command validity."""

from __future__ import annotations

import argparse
from pathlib import Path
import re
import subprocess
import sys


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
XTASK_CMD_RE = re.compile(r"xtask\s+(?:--[^\s]+\s+)*--\s+(?P<cmd>[a-z][a-z0-9-]+)")
XTASK_MATCH_ARM_RE = re.compile(r'"(?P<cmd>[a-z][a-z0-9-]+)"\s*=>')
FRONTMATTER_RE = re.compile(r"\A---\r?\n(?P<body>.*?)\r?\n---\r?\n", re.DOTALL)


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


def check_relative_markdown_links(root: Path, files: list[Path]) -> list[str]:
    violations: list[str] = []
    for path in files:
        if not path.is_file():
            continue
        rel = path.relative_to(root).as_posix()
        in_fence = False
        for line_no, line in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines(), start=1):
            if line.lstrip().startswith("```"):
                in_fence = not in_fence
                continue
            if in_fence:
                continue
            for match in MARKDOWN_LINK_RE.finditer(line):
                target = match.group("target").strip()
                if target.startswith(("http://", "https://", "mailto:", "#")):
                    continue
                rel_part = target.split("#", 1)[0]
                if not rel_part or "<" in rel_part or ">" in rel_part:
                    continue
                resolved = (path.parent / rel_part).resolve()
                if not resolved.exists():
                    violations.append(f"[link] `{rel}:{line_no}` points to missing `{target}`")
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


def _git_tracked_files(root: Path) -> list[str]:
    result = subprocess.run(
        ["git", "ls-files"],
        cwd=root,
        check=True,
        capture_output=True,
        text=True,
    )
    return result.stdout.splitlines()


def verify_repository(root: Path, *, check_skill_commands: bool = False) -> list[str]:
    tracked = _git_tracked_files(root)
    violations: list[str] = []
    violations.extend(check_scratch_tracked_files(tracked))

    root_agent_docs = [
        root / rel for rel in ("AGENTS.md", "CONTEXT.md", "docs/README.md") if (root / rel).is_file()
    ]
    skill_docs = sorted((root / ".agents").rglob("*.md")) if (root / ".agents").is_dir() else []
    docs_md = sorted((root / "docs").rglob("*.md")) if (root / "docs").is_dir() else []

    violations.extend(check_public_privacy(root, root_agent_docs + skill_docs + docs_md))
    violations.extend(check_relative_markdown_links(root, root_agent_docs + skill_docs))
    violations.extend(check_skill_frontmatter(root))

    xtask_targets = list(root_agent_docs)
    if check_skill_commands:
        xtask_targets.extend(skill_docs)
    violations.extend(check_xtask_commands(root, xtask_targets))
    return violations


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Verify repository hygiene, public privacy, doc links, and agent-doc command validity."
    )
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument(
        "--check-skill-commands",
        action="store_true",
        help="also reject nonexistent xtask subcommands inside .agents/skills/**/*.md",
    )
    args = parser.parse_args()
    violations = verify_repository(
        args.root.resolve(),
        check_skill_commands=args.check_skill_commands,
    )
    if violations:
        for item in violations:
            print(f"error: {item}", file=sys.stderr)
        return 1
    print("repository hygiene valid")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
