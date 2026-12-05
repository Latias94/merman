#!/usr/bin/env python3
"""Tests for repository and agent-doc hygiene checks."""

from __future__ import annotations

from pathlib import Path
import tempfile
import unittest

from scripts import verify_repo_hygiene as hygiene


class RepoHygieneTests(unittest.TestCase):
    def test_current_repository_passes_hygiene(self) -> None:
        root = Path(__file__).resolve().parents[1]
        self.assertEqual(hygiene.verify_repository(root), [])

    def test_rejects_scratch_and_handoff_files(self) -> None:
        violations = hygiene.check_scratch_tracked_files(
            ["AGENTS.md", "docs/PHASE_HANDOFF.md", "scratch/notes.md", "debug.log"]
        )
        self.assertEqual(len(violations), 3)

    def test_rejects_local_paths_and_private_ips(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            doc = root / "AGENTS.md"
            doc.write_text(
                "See C:\\Users\\alice\\repo and $AGENT_SCRATCH and 192.168.1.10.\n",
                encoding="utf-8",
            )
            violations = hygiene.check_public_privacy(root, [doc])
            self.assertEqual(len(violations), 2)

    def test_rejects_nonexistent_xtask_commands(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            main_rs = root / "crates/xtask/src/main.rs"
            main_rs.parent.mkdir(parents=True)
            main_rs.write_text(
                'fn main() { match c { "verify-architecture" => {}, _ => {} } }\n',
                encoding="utf-8",
            )
            doc = root / "AGENTS.md"
            doc.write_text(
                "Run `cargo run -p xtask -- verify-architecture` and "
                "`cargo run -p xtask -- gen-lalrpop-parsers`.\n",
                encoding="utf-8",
            )
            violations = hygiene.check_xtask_commands(root, [doc])
            self.assertEqual(len(violations), 1)
            self.assertIn("gen-lalrpop-parsers", violations[0])

    def test_rejects_broken_relative_links_and_invalid_skill_frontmatter(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            doc = root / "AGENTS.md"
            doc.write_text("See [missing](docs/missing.md).\n", encoding="utf-8")
            self.assertEqual(len(hygiene.check_relative_markdown_links(root, [doc])), 1)

            skill = root / ".agents/skills/demo-skill/SKILL.md"
            skill.parent.mkdir(parents=True)
            skill.write_text("---\nname: wrong-name\n---\n# Demo\n", encoding="utf-8")
            violations = hygiene.check_skill_frontmatter(root)
            self.assertEqual(len(violations), 2)


if __name__ == "__main__":
    unittest.main()
