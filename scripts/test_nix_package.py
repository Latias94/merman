#!/usr/bin/env python3
"""Static contracts for the reusable Merman Nix source package."""

from __future__ import annotations

import json
import os
from pathlib import Path, PurePosixPath
import re
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[1]
POLICY_PATH = ROOT / "nix/source-policy.json"
PACKAGE_PATH = ROOT / "nix/package.nix"
FLAKE_PATH = ROOT / "flake.nix"
LOCK_PATH = ROOT / "flake.lock"
ARTIFACT_PROFILES_PATH = ROOT / "capabilities/artifact-profiles-v2.json"
COMPONENTS_PATH = ROOT / "docs/release/THIRD_PARTY_COMPONENTS.json"
SOURCE_SIZE_BUDGET = 128 * 1024 * 1024


def source_policy() -> dict:
    return json.loads(POLICY_PATH.read_text(encoding="utf-8"))


def workspace_members() -> list[str]:
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    return workspace["workspace"]["members"]


def included_by_policy(relative: str, *, entry_type: str = "regular") -> bool:
    policy = source_policy()
    path = PurePosixPath(relative)
    parts = path.parts
    if entry_type not in {"directory", "regular"} or path.is_absolute() or ".." in parts:
        return False
    is_directory = entry_type == "directory"
    dir_parts = parts if is_directory else parts[:-1]
    if set(dir_parts) & set(policy["excluded_directory_names"]):
        return False
    members = workspace_members()
    excluded_member_dirs = set(policy["excluded_member_directory_names"])
    for member in members:
        prefix = f"{member}/"
        if relative.startswith(prefix):
            member_parts = PurePosixPath(relative[len(prefix) :]).parts
            member_dir_parts = member_parts if is_directory else member_parts[:-1]
            if member_dir_parts and member_dir_parts[0] in excluded_member_dirs:
                return False
    allowed_trees = policy["root_directories"] + members
    in_tree = any(relative.startswith(f"{tree}/") for tree in allowed_trees)
    if is_directory:
        return relative in {"", "scripts"} or in_tree or any(
            relative == tree or tree.startswith(f"{relative}/") for tree in allowed_trees
        )
    if relative in policy["root_files"]:
        return True
    if path.name in policy["excluded_file_names"]:
        return False
    if parts and parts[0] == "scripts":
        return relative in policy["script_files"]
    return in_tree


def selected_source_files() -> list[Path]:
    policy = source_policy()
    selected = [ROOT / relative for relative in policy["root_files"]]
    selected.extend(ROOT / relative for relative in policy["script_files"])
    excluded = set(policy["excluded_directory_names"])
    excluded_member_dirs = set(policy["excluded_member_directory_names"])
    excluded_files = set(policy["excluded_file_names"])
    members = set(workspace_members())
    for relative in policy["root_directories"] + workspace_members():
        source_root = ROOT / relative
        is_member = relative in members
        for directory, names, files in os.walk(source_root, followlinks=False):
            current = Path(directory)
            at_member_root = is_member and current == source_root
            names[:] = [
                name
                for name in names
                if name not in excluded
                and not (at_member_root and name in excluded_member_dirs)
                and not (current / name).is_symlink()
            ]
            selected.extend(
                path
                for path in (current / name for name in files if name not in excluded_files)
                if path.is_file() and not path.is_symlink()
            )
    return selected


class NixPackageContractTests(unittest.TestCase):
    def test_source_policy_is_small_explicit_and_safe(self) -> None:
        policy = source_policy()
        self.assertEqual(policy["schema_version"], 1)
        for key in (
            "root_files",
            "root_directories",
            "script_files",
            "excluded_directory_names",
            "excluded_member_directory_names",
            "excluded_file_names",
        ):
            values = policy[key]
            self.assertIsInstance(values, list)
            self.assertEqual(len(values), len(set(values)), key)
        self.assertEqual(
            policy["root_directories"],
            ["THIRD_PARTY_LICENSES", "capabilities"],
        )
        self.assertEqual(
            policy["script_files"],
            [
                "scripts/ascii_capability_contract.py",
                "scripts/verify_cli_installation.py",
            ],
        )
        self.assertIn("target", policy["excluded_directory_names"])
        self.assertIn("node_modules", policy["excluded_directory_names"])
        self.assertIn("coverage", policy["excluded_member_directory_names"])
        self.assertNotIn("coverage", policy["excluded_directory_names"])

    def test_source_policy_includes_build_inputs_and_excludes_repository_state(self) -> None:
        required = {
            "Cargo.toml",
            "Cargo.lock",
            "LICENSE-APACHE",
            "LICENSE-MIT",
            "THIRD_PARTY_NOTICES.md",
            "THIRD_PARTY_LICENSES/eclipse-elk/LICENSE.md",
            "THIRD_PARTY_LICENSES/katex-fonts/FONT_NOTICE.txt",
            "THIRD_PARTY_LICENSES/katex-fonts/OFL.txt",
            "THIRD_PARTY_LICENSES/rust-cargo-dependencies.json",
            "capabilities/artifact-profiles-v2.json",
            "crates/fonttide/src/coverage/cluster.rs",
            "crates/fonttide/src/coverage/cmap.rs",
            "crates/merman-bindings-core/src/generated/capability_surface.rs",
            "crates/merman-cli/Cargo.toml",
            "crates/merman-cli/assets/completions/merman-cli.bash",
            "crates/merman-cli/assets/man/merman-cli.1",
            "crates/merman-node/src/lib.rs",
            "scripts/ascii_capability_contract.py",
            "scripts/verify_cli_installation.py",
            "vendor/krilla/icc/sRGB-v4.icc",
            "vendor/krilla/src/text/cid.rs",
            "vendor/krilla-svg/src/text.rs",
            "vendor/resvg/src/render.rs",
            "vendor/usvg/src/text/layout.rs",
        }
        required.update(f"{member}/Cargo.toml" for member in workspace_members())
        for relative in sorted(required):
            with self.subTest(relative=relative):
                self.assertTrue((ROOT / relative).is_file())
                self.assertTrue(included_by_policy(relative))

        excluded = (
            ".git/config",
            "CHANGELOG.md",
            "docs/release/CLI.md",
            "fixtures/example.mmd",
            "platforms/web/package.json",
            "platforms/node/src/engine.mjs",
            "repo-ref/mermaid/package.json",
            "scripts/test_nix_package.py",
            "target/release/merman-cli",
            "tools/upstreams/REPOS.lock.json",
            "crates/fonttide/coverage/lcov.info",
            "crates/merman/.git",
            "crates/merman/docs/generated/merman-rustdoc/.merman.lock",
            "crates/merman/docs/generated/merman-rustdoc/.merman.transaction/output.json",
            "crates/merman/examples/standalone_resvg/Cargo.lock",
            "crates/merman-node/target/release/merman-cli",
            "crates/merman-wasm/pkg/merman.js",
            "crates/xtask/tests/fixtures/diagram-features/Cargo.lock",
            "distribution/tree-sitter-mermaid/.tree-sitter/cache.json",
            "distribution/tree-sitter-mermaid/build/parser.c",
            "vendor/unlisted/src/lib.rs",
            "vendor/usvg/target/debug/usvg",
        )
        for relative in excluded:
            with self.subTest(relative=relative):
                self.assertFalse(included_by_policy(relative))

    def test_source_policy_distinguishes_directories_and_regular_files(self) -> None:
        for relative in ("", "crates", "vendor", "distribution", "scripts", "crates/merman-cli"):
            with self.subTest(relative=relative):
                self.assertTrue(included_by_policy(relative, entry_type="directory"))
                self.assertFalse(included_by_policy(relative))
        for relative in ("Cargo.lock", "scripts/verify_cli_installation.py"):
            with self.subTest(relative=relative):
                self.assertTrue(included_by_policy(relative))
                self.assertFalse(included_by_policy(relative, entry_type="directory"))
        for entry_type in ("symlink", "unknown"):
            with self.subTest(entry_type=entry_type):
                self.assertFalse(included_by_policy("Cargo.lock", entry_type=entry_type))
                self.assertFalse(
                    included_by_policy("crates/merman-cli/Cargo.toml", entry_type=entry_type)
                )
        for relative in (
            "crates/fonttide/coverage",
            "crates/merman/.git",
            "crates/merman/.merman.transaction",
            "distribution/tree-sitter-mermaid/.tree-sitter",
        ):
            with self.subTest(relative=relative):
                self.assertFalse(included_by_policy(relative, entry_type="directory"))
        self.assertTrue(
            included_by_policy("crates/fonttide/src/coverage", entry_type="directory")
        )
        self.assertTrue(included_by_policy("crates/fonttide/build.rs"))

    def test_every_workspace_src_rust_file_is_included(self) -> None:
        dropped = []
        for member in workspace_members():
            src_root = ROOT / member / "src"
            if not src_root.is_dir():
                continue
            for path in sorted(src_root.rglob("*.rs")):
                if path.is_symlink():
                    continue
                relative = path.relative_to(ROOT).as_posix()
                if not included_by_policy(relative):
                    dropped.append(relative)
        self.assertEqual(dropped, [])

    def test_filtered_source_inventory_stays_bounded(self) -> None:
        files = selected_source_files()
        self.assertGreater(len(files), 100)
        self.assertTrue(all(path.is_file() and not path.is_symlink() for path in files))
        size = sum(path.stat().st_size for path in files)
        self.assertLess(size, SOURCE_SIZE_BUDGET)

    def test_package_derives_the_exact_profile_instead_of_copying_features(self) -> None:
        text = PACKAGE_PATH.read_text(encoding="utf-8")
        self.assertIn('candidate.id == "cli-release"', text)
        self.assertIn("buildType = profile.cargo.profile;", text)
        self.assertIn("buildNoDefaultFeatures = !profile.cargo.default_features;", text)
        self.assertIn("buildFeatures = profile.cargo.features;", text)
        self.assertIn("source-policy.json", text)
        self.assertIn("excluded_member_directory_names", text)
        self.assertIn("verify_cli_installation.py", text)
        self.assertIn('type == "regular"', text)
        self.assertNotRegex(text, r"buildFeatures\s*=\s*\[")

    def test_package_keeps_bundled_aws_lc_under_nixpkgs_system_library_hook(self) -> None:
        text = PACKAGE_PATH.read_text(encoding="utf-8")
        self.assertIn("dontCargoUseSystemLibs = true;", text)
        self.assertIn('AWS_LC_SYS_USE_SYSTEM = "0";', text)

    def test_metadata_uses_workspace_homepage_or_repository(self) -> None:
        package = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"][
            "package"
        ]
        self.assertRegex(package.get("homepage") or package["repository"], r"^https://")
        self.assertIn(
            "homepage = workspace.workspace.package.homepage or workspace.workspace.package.repository;",
            PACKAGE_PATH.read_text(encoding="utf-8"),
        )

    def test_metadata_names_the_release_elk_and_embedded_font_licenses(self) -> None:
        profiles = json.loads(ARTIFACT_PROFILES_PATH.read_text(encoding="utf-8"))["profiles"]
        profile = next(profile for profile in profiles if profile["id"] == "cli-release")
        self.assertLessEqual({"layout-elk", "math"}, set(profile["cargo"]["features"]))

        inventory = json.loads(COMPONENTS_PATH.read_text(encoding="utf-8"))
        scopes = {scope["id"]: scope for scope in inventory["artifact_scopes"]}
        components = {component["id"]: component for component in inventory["components"]}
        self.assertLessEqual({"elk-render", "ratex-render"}, set(scopes["cli-release"]["extends"]))
        self.assertIn("eclipse-elk", scopes["elk-render"]["components"])
        self.assertIn("katex-fonts", scopes["ratex-render"]["components"])
        license_fields = re.search(
            r"license\s*=\s*with lib\.licenses;\s*\[([^\]]*)\];",
            PACKAGE_PATH.read_text(encoding="utf-8"),
        )
        self.assertIsNotNone(license_fields)
        nixpkgs_licenses = {"EPL-2.0": "epl20", "OFL-1.1": "ofl"}
        self.assertEqual(
            {"asl20", "mit"} | {
                nixpkgs_licenses[components["eclipse-elk"]["selected_license"]],
                nixpkgs_licenses[components["katex-fonts"]["license_expression"]],
            },
            set(license_fields[1].split()),
        )

    def test_flake_is_thin_and_lock_is_immutable(self) -> None:
        flake = FLAKE_PATH.read_text(encoding="utf-8")
        self.assertNotIn("./nix/package.nix", flake)
        self.assertEqual(flake.count("import ./default.nix"), 1)
        self.assertIn("packages = forAllSystems", flake)
        self.assertIn("apps = forAllSystems", flake)
        self.assertIn("checks = forAllSystems", flake)
        self.assertIn("source-contract", flake)
        self.assertIn("scriptFiles = package.sourcePolicy.script_files;", flake)
        self.assertIn('concatMapStringsSep "\\n"', flake)
        self.assertIn("builtins.length scriptFiles", flake)

        lock = json.loads(LOCK_PATH.read_text(encoding="utf-8"))
        self.assertEqual(lock["version"], 7)
        nixpkgs = lock["nodes"]["nixpkgs"]
        self.assertEqual(nixpkgs["original"]["ref"], "nixos-26.05")
        self.assertRegex(nixpkgs["locked"]["rev"], r"^[0-9a-f]{40}$")
        self.assertRegex(
            nixpkgs["locked"]["narHash"],
            r"^sha256-[A-Za-z0-9+/]{43}=$",
        )


if __name__ == "__main__":
    unittest.main()
