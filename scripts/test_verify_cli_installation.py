#!/usr/bin/env python3
"""Tests for the installed CLI compatibility metadata contract."""

from __future__ import annotations

import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))

import verify_cli_installation as verifier
import verify_cli_release_archive as archive_verifier
from test_verify_cli_release_archive import valid_capabilities_payload


ROOT = Path(__file__).resolve().parents[1]


class CliCompatibilityTests(unittest.TestCase):
    def verify_capabilities(self, root: Path, payload: dict, *, projected: bool = False) -> None:
        profile, authority = verifier.read_release_contract(root)
        verifier._verify_capabilities(
            json.dumps(payload).encode(),
            package_version=payload["package"]["version"],
            profile=profile,
            authority=authority,
            contract_root=root,
            allow_projected_baseline=projected,
        )

    def test_installed_compatibility_requires_exact_locked_versions(self) -> None:
        self.verify_capabilities(ROOT, valid_capabilities_payload())
        for key in ("mermaid", "mmdc"):
            with self.subTest(key=key):
                payload = valid_capabilities_payload()
                payload["compatibility"][key] = "0.0.0"
                with self.assertRaisesRegex(verifier.CliInstallationError, rf"compatibility\.{key} differs"):
                    self.verify_capabilities(ROOT, payload)

    def test_installation_and_release_resolve_the_same_locked_compatibility(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for relative in (
                verifier.PROFILE_DESCRIPTOR,
                Path("capabilities/feature-surface-v1.json"),
                verifier.UPSTREAM_REPOS_PATH,
                verifier.MERMAID_REFERENCE_BUNDLE_PATH,
            ):
                destination = root / relative
                destination.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(ROOT / relative, destination)
            bundle_path = root / verifier.MERMAID_REFERENCE_BUNDLE_PATH
            bundle = json.loads(bundle_path.read_text(encoding="utf-8"))
            bundle["referenceCli"]["package"]["version"] = "99.1.2"
            bundle_path.write_text(json.dumps(bundle), encoding="utf-8")
            payload = valid_capabilities_payload(root)
            self.verify_capabilities(root, payload)
            self.assertEqual(verifier.repository_compatibility(root), archive_verifier._repository_compatibility(root))
            self.assertEqual(payload["compatibility"]["mmdc"], "99.1.2")

    def test_filtered_source_uses_exact_projected_baseline(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for relative in (
                verifier.PROFILE_DESCRIPTOR,
                Path("capabilities/feature-surface-v1.json"),
                Path("crates/merman-model/src/baseline.rs"),
            ):
                destination = root / relative
                destination.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(ROOT / relative, destination)
            self.verify_capabilities(root, valid_capabilities_payload(), projected=True)
            payload = valid_capabilities_payload()
            payload["compatibility"]["mmdc"] = "99.1.2"
            with self.assertRaisesRegex(verifier.CliInstallationError, r"compatibility\.mmdc differs"):
                self.verify_capabilities(root, payload, projected=True)
            # A release verifier must still require the full locked metadata.
            with self.assertRaises(archive_verifier.ArchiveVerificationError):
                archive_verifier._repository_compatibility(root)
            destination = root / verifier.UPSTREAM_REPOS_PATH
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / verifier.UPSTREAM_REPOS_PATH, destination)
            with self.assertRaises(verifier.CliInstallationError):
                verifier.repository_compatibility(root, allow_projected_baseline=True)


if __name__ == "__main__":
    unittest.main()
