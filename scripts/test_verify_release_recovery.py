#!/usr/bin/env python3
"""Focused policy tests for release recovery path admission."""

from __future__ import annotations

import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest


MODULE_PATH = Path(__file__).with_name("verify-release-recovery.py")
SPEC = importlib.util.spec_from_file_location("verify_release_recovery", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
verifier = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(verifier)


class RecoveryPathPolicyTests(unittest.TestCase):
    def test_ascii_capability_helper_is_trusted_but_not_recovery_mutable(self) -> None:
        helper = "scripts/ascii_capability_contract.py"
        self.assertIn(helper, verifier.TRUSTED_FILES)
        self.assertNotIn(helper, verifier.RECOVERY_PATHS)

    def test_accepts_only_the_needed_subset_of_admitted_paths(self) -> None:
        verifier.verify_recovery_paths(
            (
                "scripts/test_verify_lsp_release_archive.py",
                "scripts/verify_lsp_release_archive.py",
            )
        )

    def test_rejects_a_noop_recovery(self) -> None:
        with self.assertRaisesRegex(
            verifier.RecoveryVerificationError,
            "does not change any admitted path",
        ):
            verifier.verify_recovery_paths(())

    def test_rejects_every_unexpected_path(self) -> None:
        with self.assertRaisesRegex(
            verifier.RecoveryVerificationError,
            r"unexpected paths: Cargo\.toml, README\.md",
        ):
            verifier.verify_recovery_paths(
                (
                    "scripts/verify_lsp_release_archive.py",
                    "README.md",
                    "Cargo.toml",
                )
            )


class RecoveryGitObjectVerificationTests(unittest.TestCase):
    @staticmethod
    def _git(repo: Path, *args: str) -> str:
        result = subprocess.run(
            ["git", *args],
            cwd=repo,
            check=True,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        return result.stdout.strip()

    @staticmethod
    def _manifest_toml(name: str, version: str, includes: list[str]) -> str:
        quoted = ", ".join(f'"{item}"' for item in includes)
        return (
            f'[package]\nname = "{name}"\nversion = "{version}"\n\n'
            f"[package.metadata.dist]\ninclude = [{quoted}]\n"
        )

    def _init_repo(self, repo: Path) -> tuple[str, str]:
        self._git(repo, "init")
        self._git(repo, "config", "user.name", "Test User")
        self._git(repo, "config", "user.email", "test@example.com")
        self._git(repo, "config", "commit.gpgsign", "false")

        for relative in verifier.TRUSTED_FILES:
            path = repo / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(f"# {relative}\n", encoding="utf-8")

        for relative, name in (
            ("crates/merman-cli/Cargo.toml", "merman-cli"),
            ("crates/merman-lsp/Cargo.toml", "merman-lsp"),
        ):
            path = repo / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(self._manifest_toml(name, "0.9.0", ["README.md"]), encoding="utf-8")

        self._git(repo, "add", ".")
        self._git(repo, "commit", "-m", "release tag commit")
        tag_sha = self._git(repo, "rev-parse", "HEAD")

        for relative, name in (
            ("crates/merman-cli/Cargo.toml", "merman-cli"),
            ("crates/merman-lsp/Cargo.toml", "merman-lsp"),
        ):
            (repo / relative).write_text(
                self._manifest_toml(name, "0.9.0", verifier.EXPECTED_DIST_INCLUDES[relative]),
                encoding="utf-8",
            )
        self._git(repo, "add", ".")
        self._git(repo, "commit", "-m", "admitted dist include recovery")
        source_sha = self._git(repo, "rev-parse", "HEAD")
        return tag_sha, source_sha

    def test_verify_recovery_reads_source_sha_object_instead_of_working_tree(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            repo = Path(temp_dir)
            tag_sha, source_sha = self._init_repo(repo)
            cli_manifest = repo / "crates/merman-cli/Cargo.toml"

            # Uncommitted working-tree edits must not poison verification of a clean source_sha.
            cli_manifest.write_text(
                self._manifest_toml("merman-cli", "9.9.9", ["UNEXPECTED.txt"]),
                encoding="utf-8",
            )
            verifier.verify_recovery(
                repo,
                tag_sha=tag_sha,
                source_sha=source_sha,
                trusted_sha=source_sha,
            )

            # Conversely, a clean working tree must not mask tampered Cargo semantics in source_sha.
            self._git(repo, "checkout", "--", "crates/merman-cli/Cargo.toml")
            self._git(repo, "checkout", "-b", "tampered", tag_sha)
            cli_manifest.write_text(
                self._manifest_toml(
                    "merman-cli",
                    "9.9.9",
                    verifier.EXPECTED_DIST_INCLUDES["crates/merman-cli/Cargo.toml"],
                ),
                encoding="utf-8",
            )
            (repo / "crates/merman-lsp/Cargo.toml").write_text(
                self._manifest_toml(
                    "merman-lsp",
                    "0.9.0",
                    verifier.EXPECTED_DIST_INCLUDES["crates/merman-lsp/Cargo.toml"],
                ),
                encoding="utf-8",
            )
            self._git(repo, "add", ".")
            self._git(repo, "commit", "-m", "tampered recovery commit")
            tampered_sha = self._git(repo, "rev-parse", "HEAD")

            # Restore working tree to the benign source_sha commit while verifying tampered_sha.
            self._git(repo, "checkout", source_sha)
            with self.assertRaisesRegex(
                verifier.RecoveryVerificationError,
                "changes Cargo semantics beyond package.metadata.dist.include",
            ):
                verifier.verify_recovery(
                    repo,
                    tag_sha=tag_sha,
                    source_sha=tampered_sha,
                    trusted_sha=tampered_sha,
                )


if __name__ == "__main__":
    unittest.main()
