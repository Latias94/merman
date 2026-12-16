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

    def test_rejects_broken_markdown_anchors(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            target = root / "docs/target.md"
            target.parent.mkdir(parents=True)
            target.write_text(
                "# Title\n\n## Alpha\n\n## Alpha\n",
                encoding="utf-8",
            )
            doc = root / "AGENTS.md"
            doc.write_text(
                "# Root\n\n"
                "Valid: [ok](#root) [dup](docs/target.md#alpha-1).\n"
                "Broken: [self](#missing-self) [cross](docs/target.md#nope).\n",
                encoding="utf-8",
            )
            violations = hygiene.check_relative_markdown_links(root, [doc])
            self.assertEqual(len(violations), 2)
            self.assertIn("#missing-self", violations[0])
            self.assertIn("#nope", violations[1])

    def test_rejects_orphaned_and_duplicate_explicit_test_files(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            crate = root / "crates/demo"
            tests = crate / "tests"
            tests.mkdir(parents=True)
            (crate / "Cargo.toml").write_text(
                '[package]\nname = "demo"\nversion = "0.1.0"\nautotests = false\n\n'
                '[[test]]\nname = "suite_a"\npath = "tests/suite_a.rs"\n\n'
                '[[test]]\nname = "suite_b"\npath = "tests/suite_b.rs"\n',
                encoding="utf-8",
            )
            (tests / "suite_a.rs").write_text('#[path = "dup.rs"]\nmod dup;\n', encoding="utf-8")
            (tests / "suite_b.rs").write_text('#[path = "dup.rs"]\nmod dup;\n', encoding="utf-8")
            (tests / "dup.rs").write_text("#[test]\nfn ok() {}\n", encoding="utf-8")
            (tests / "orphan.rs").write_text("#[test]\nfn missed() {}\n", encoding="utf-8")
            violations = hygiene.check_explicit_test_harnesses(root)
            self.assertEqual(len(violations), 2)
            self.assertTrue(any("dup.rs" in v and "multiple" in v for v in violations))
            self.assertTrue(any("orphan.rs" in v and "orphaned" in v for v in violations))


if __name__ == "__main__":
    unittest.main()
