#!/usr/bin/env python3
"""Tests for the CLI binary-installation contract."""

from __future__ import annotations

from collections.abc import Iterator
from contextlib import contextmanager
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import cli_installation_contract as contract
import verify_cli_installation as verifier
from test_verify_cli_release_archive import valid_capabilities_payload


ROOT = Path(__file__).resolve().parents[1]


class CliInstallationContractTests(unittest.TestCase):
    def test_complete_capabilities_pass_with_only_the_filtered_nix_source(self) -> None:
        policy = json.loads((ROOT / "nix/source-policy.json").read_text(encoding="utf-8"))
        payload = valid_capabilities_payload(version="0.8.0")
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for relative in (
                *policy["script_files"],
                "capabilities/artifact-profiles-v2.json",
                "capabilities/feature-surface-v1.json",
                "crates/merman-model/src/baseline.rs",
            ):
                destination = root / relative
                destination.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(ROOT / relative, destination)
            result = subprocess.run(
                [
                    sys.executable,
                    "-I",
                    "-c",
                    "from pathlib import Path\n"
                    "import sys\n"
                    "root = Path(sys.argv[1])\n"
                    "sys.path.insert(0, str(root / 'scripts'))\n"
                    "from verify_cli_installation import read_release_contract, _verify_capabilities\n"
                    "profile, authority = read_release_contract(root)\n"
                    "_verify_capabilities(sys.stdin.buffer.read(), package_version='0.8.0', "
                    "profile=profile, authority=authority, contract_root=root, allow_projected_baseline=True)\n",
                    str(root),
                ],
                input=json.dumps(payload).encode("utf-8"),
                capture_output=True,
                timeout=30,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr.decode("utf-8", errors="replace"))
            self.assertEqual(result.stdout, b"")
            self.assertEqual(result.stderr, b"")

    def test_installed_release_requires_outlined_svg_support(self) -> None:
        profile, authority = verifier.read_release_contract(ROOT)
        payload = valid_capabilities_payload()
        for invalid in (False, 1, None):
            with self.subTest(invalid=invalid):
                payload["outlined_svg"] = invalid
                with self.assertRaisesRegex(verifier.CliInstallationError, "outlined_svg"):
                    verifier._verify_capabilities(
                        json.dumps(payload).encode(),
                        package_version=payload["package"]["version"],
                        profile=profile,
                        authority=authority,
                        contract_root=ROOT,
                    )

    def test_every_cli_release_target_resolves_to_the_cargo_dist_archive(self) -> None:
        artifacts = contract.validate_repository_contract(ROOT)
        workspace = contract._read_toml(ROOT, Path("Cargo.toml"))
        version = workspace["workspace"]["package"]["version"]

        self.assertEqual(
            {artifact.target for artifact in artifacts},
            {
                "aarch64-apple-darwin",
                "aarch64-unknown-linux-gnu",
                "x86_64-apple-darwin",
                "x86_64-pc-windows-msvc",
                "x86_64-unknown-linux-gnu",
            },
        )
        for artifact in artifacts:
            with self.subTest(target=artifact.target):
                self.assertEqual(
                    artifact.url,
                    "https://github.com/Latias94/merman/releases/download/"
                    f"v{version}/{artifact.archive_name}",
                )

        windows = next(
            artifact
            for artifact in artifacts
            if artifact.target == "x86_64-pc-windows-msvc"
        )
        self.assertEqual(windows.package_format, "zip")
        self.assertEqual(windows.binary_path, "merman-cli.exe")
        for artifact in artifacts:
            if artifact is windows:
                continue
            with self.subTest(target=artifact.target):
                self.assertEqual(artifact.package_format, "txz")
                self.assertEqual(
                    artifact.binary_path,
                    f"merman-cli-{artifact.target}/merman-cli",
                )

    def test_source_fallback_is_preserved_but_quick_install_is_disabled(self) -> None:
        manifest = contract._read_toml(ROOT, contract.CLI_MANIFEST)
        disabled = manifest["package"]["metadata"]["binstall"][
            "disabled-strategies"
        ]

        self.assertEqual(disabled, ["quick-install"])
        self.assertNotIn("compile", disabled)

    def test_compile_strategy_cannot_be_disabled(self) -> None:
        with self.mutated_repository(
            "crates/merman-cli/Cargo.toml",
            '["quick-install"]',
            '["quick-install", "compile"]',
        ) as root:
            with self.assertRaisesRegex(
                contract.InstallationContractError,
                "third-party quick-install artifacts only",
            ):
                contract.validate_repository_contract(root)

    def test_archive_url_cannot_drift_from_cargo_dist(self) -> None:
        with self.mutated_repository(
            "crates/merman-cli/Cargo.toml",
            "{ name }-{ target }{ archive-suffix }",
            "{ name }-{ version }-{ target }{ archive-suffix }",
        ) as root:
            with self.assertRaisesRegex(
                contract.InstallationContractError,
                "cargo-binstall URL",
            ):
                contract.validate_repository_contract(root)

    def test_windows_binary_must_remain_flat(self) -> None:
        with self.mutated_repository(
            "crates/merman-cli/Cargo.toml",
            'bin-dir = "{ bin }{ binary-ext }"',
            'bin-dir = "{ name }-{ target }/{ bin }{ binary-ext }"',
        ) as root:
            with self.assertRaisesRegex(
                contract.InstallationContractError,
                "cargo-binstall binary for x86_64-pc-windows-msvc",
            ):
                contract.validate_repository_contract(root)

    def test_dist_and_profile_target_sets_cannot_diverge(self) -> None:
        with self.mutated_repository(
            "dist-workspace.toml",
            '    "x86_64-pc-windows-msvc",\n',
            "",
        ) as root:
            with self.assertRaisesRegex(
                contract.InstallationContractError,
                "same target set",
            ):
                contract.validate_repository_contract(root)

    def test_cargo_dist_archive_formats_are_explicit(self) -> None:
        for before, after, message in (
            ('unix-archive = ".tar.xz"', 'unix-archive = ".tar.gz"', "Unix archive"),
            (
                'windows-archive = ".zip"',
                'windows-archive = ".tar.xz"',
                "Windows archive",
            ),
        ):
            with self.subTest(before=before), self.mutated_repository(
                "dist-workspace.toml",
                before,
                after,
            ) as root, self.assertRaisesRegex(
                contract.InstallationContractError,
                message,
            ):
                contract.validate_repository_contract(root)

    def test_source_defaults_include_local_icons_and_platform_fonts(self) -> None:
        manifest = contract._read_toml(ROOT, contract.CLI_MANIFEST)
        defaults = set(manifest["features"]["default"])
        release = set(contract._cli_release_profile(ROOT)["cargo"]["features"])
        dist = set(manifest["package"]["metadata"]["dist"]["features"])

        self.assertIn("icons", defaults)
        self.assertIn("platform-system-font-default", defaults)
        archive_only = {"math", "network-icons"}
        self.assertLessEqual(archive_only, release)
        self.assertEqual(release, dist)
        self.assertEqual(defaults, release - archive_only)

    def test_source_defaults_cannot_drop_platform_fonts(self) -> None:
        manifest = (ROOT / contract.CLI_MANIFEST).read_text(encoding="utf-8")
        start = manifest.index("default = [", manifest.index("[features]"))
        defaults = manifest[start:manifest.index("]", start) + 1]
        with self.mutated_repository(
            contract.CLI_MANIFEST.as_posix(),
            defaults,
            defaults.replace('    "platform-system-font-default",\n', ""),
        ) as root, self.assertRaisesRegex(
            contract.InstallationContractError, "CLI defaults must equal cli-release features"
        ):
            contract.validate_repository_contract(root)

    def test_source_defaults_cannot_drop_other_release_features(self) -> None:
        with self.mutated_repository(
            "crates/merman-cli/Cargo.toml",
            'default = [\n    "all-diagrams",\n    "analysis",',
            "default = [",
        ) as root:
            with self.assertRaisesRegex(
                contract.InstallationContractError,
                "CLI defaults must equal cli-release features excluding math, network-icons",
            ):
                contract.validate_repository_contract(root)

    def test_source_defaults_cannot_enable_opt_in_features(self) -> None:
        manifest = (ROOT / contract.CLI_MANIFEST).read_text(encoding="utf-8")
        default_start = manifest.index("default = [", manifest.index("[features]"))
        default_end = manifest.index("]", default_start) + 1
        defaults = manifest[default_start:default_end]
        for feature in ("math", "network-icons"):
            self.assertNotIn(f'"{feature}"', defaults)
            with self.subTest(feature=feature), self.mutated_repository(
                "crates/merman-cli/Cargo.toml",
                defaults,
                defaults.replace("default = [", f'default = [\n    "{feature}",', 1),
            ) as root, self.assertRaisesRegex(
                contract.InstallationContractError,
                "CLI defaults must equal cli-release features excluding math, network-icons",
            ):
                contract.validate_repository_contract(root)

    def test_release_recipe_must_explicitly_enable_opt_in_features(self) -> None:
        for feature in ("math", "network-icons"):
            profile = contract._cli_release_profile(ROOT)
            profile["cargo"]["features"].remove(feature)
            with self.subTest(feature=feature), self.mutated_repository(
                "crates/merman-cli/Cargo.toml",
                f'    "{feature}",\n',
                "",
            ) as root, mock.patch.object(
                contract, "_cli_release_profile", return_value=profile
            ), self.assertRaisesRegex(
                contract.InstallationContractError,
                f"cli-release must explicitly enable opt-in {feature}",
            ):
                contract.validate_repository_contract(root)

    def test_default_features_must_include_elk(self) -> None:
        manifest = (ROOT / contract.CLI_MANIFEST).read_text(encoding="utf-8")
        default_start = manifest.index("default = [", manifest.index("[features]"))
        default_end = manifest.index("]", default_start) + 1
        defaults = manifest[default_start:default_end]
        with self.mutated_repository(
            "crates/merman-cli/Cargo.toml",
            defaults,
            defaults.replace('    "layout-elk",\n', ""),
        ) as root:
            with self.assertRaisesRegex(
                contract.InstallationContractError,
                "CLI defaults must equal cli-release features excluding math, network-icons",
            ):
                contract.validate_repository_contract(root)

    def test_release_recipe_must_use_the_cargo_dist_profile(self) -> None:
        with self.mutated_repository(
            "capabilities/artifact-profiles-v2.json",
            '"profile": "dist"',
            '"profile": "release"',
        ) as root:
            with self.assertRaisesRegex(
                contract.InstallationContractError,
                "must use Cargo's dist profile",
            ):
                contract.validate_repository_contract(root)

    def test_malformed_template_fails_closed(self) -> None:
        with self.mutated_repository(
            "crates/merman-cli/Cargo.toml",
            "{ name }-{ target }{ archive-suffix }",
            "{ name }-{ unsupported }{ archive-suffix }",
        ) as root:
            with self.assertRaisesRegex(
                contract.InstallationContractError,
                "unsupported template variable",
            ):
                contract.validate_repository_contract(root)

    @contextmanager
    def mutated_repository(
        self,
        relative: str,
        before: str,
        after: str,
    ) -> Iterator[Path]:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for source_relative in (
                "Cargo.toml",
                "dist-workspace.toml",
                "crates/merman-cli/Cargo.toml",
                "capabilities/artifact-profiles-v2.json",
            ):
                destination = root / source_relative
                destination.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(ROOT / source_relative, destination)
            path = root / relative
            text = path.read_text(encoding="utf-8")
            self.assertIn(before, text)
            path.write_text(text.replace(before, after, 1), encoding="utf-8")
            yield root


if __name__ == "__main__":
    unittest.main()
