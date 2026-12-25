#!/usr/bin/env python3
"""Tests for exact artifact runtime dependency-closure verification."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from typing import Sequence


SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from artifact_profile_recipe import (  # noqa: E402
    CargoArtifactRecipe,
    load_artifact_profile,
    load_artifact_profiles,
)
from verify_artifact_dependency_closures import (  # noqa: E402
    FULL_SHOAL_PROFILE_IDS,
    HOST_CLOSURE_REFERENCE_TARGET,
    LINUX_REFERENCE_SCOPE,
    NATIVE_BINDING_FORBIDDEN_PACKAGES,
    NATIVE_BINDING_PROFILE_IDS,
    NORMAL_BUILD_CLAIMS,
    LEAN_FORBIDDEN_PACKAGES,
    LEAN_PROFILE_IDS,
    PDF_BACKEND_PACKAGES,
    MODEL_ASCII_FORBIDDEN_PACKAGES,
    SOURCE_INGESTION_PACKAGES,
    DIAGNOSTICS_ONLY_PROFILE_IDS,
    PROFILE_TARGET_SCOPE,
    TREE_SITTER_ALLOWED_PROFILE_IDS,
    TREE_SITTER_FORBIDDEN_PACKAGES,
    SEMANTIC_CLAIMS,
    ClosureClaim,
    ClosureVerificationError,
    PackageFeatureExclusion,
    VerificationCase,
    _lockfile_external_identities,
    _select_cases,
    cargo_metadata_command,
    cargo_tree_command,
    check_case,
    load_verification_cases,
    parse_cargo_metadata,
    select_representative_cases,
    verify_cases,
    write_metadata_probe,
)


DAGRE_SVG_FIXTURE_PACKAGES = {
    "dugong": (),
    "dugong-graphlib": (),
    "merman-render": ("layout-dagre",),
}

FULL_SHOAL_ENGINE_FEATURES = (
    "adaptive",
    "card-grid",
    "compound",
    "flat",
    "grid",
    "lanes",
    "orthogonal-refinement",
)


def _add_fixture_features(
    packages: dict[str, tuple[str, ...]],
    package: str,
    features: Sequence[str],
) -> None:
    existing = set(packages.get(package, ()))
    existing.update(features)
    packages[package] = tuple(sorted(existing))


def apply_full_shoal_fixture(
    packages: dict[str, tuple[str, ...]],
    profile_id: str,
    root_package: str,
) -> dict[str, tuple[str, ...]]:
    if profile_id not in FULL_SHOAL_PROFILE_IDS:
        return packages
    _add_fixture_features(packages, "merman-layout-shoal", FULL_SHOAL_ENGINE_FEATURES)
    owners = {root_package, "merman-render"}
    if root_package != "merman-render":
        owners.add("merman")
    if profile_id in NATIVE_BINDING_PROFILE_IDS or profile_id.startswith("sdk-"):
        owners.add("merman-bindings-core")
    for owner in owners:
        _add_fixture_features(packages, owner, ("layout-shoal",))
    return packages


def recipe(
    profile_id: str,
    *,
    package: str = "fixture",
    features: tuple[str, ...] = (),
    default_features: bool = False,
    build_target_kind: str = "host",
    build_targets: tuple[str, ...] = (),
) -> CargoArtifactRecipe:
    return CargoArtifactRecipe(
        profile_id=profile_id,
        package=package,
        manifest=f"crates/{package}/Cargo.toml",
        cargo_profile="release",
        default_features=default_features,
        features=features,
        target_name=package.replace("-", "_"),
        target_kinds=("lib",),
        crate_types=("lib",),
        build_target_kind=build_target_kind,
        build_targets=build_targets,
    )


def claim(
    profile_id: str,
    *,
    required: tuple[str, ...] = ("fixture",),
    forbidden: tuple[str, ...] = (),
    forbidden_features: tuple[PackageFeatureExclusion, ...] = (),
) -> ClosureClaim:
    return ClosureClaim(
        claim_id=f"{profile_id}-claim",
        profile_id=profile_id,
        required_packages=required,
        forbidden_packages=forbidden,
        forbidden_features=forbidden_features,
    )


def case(
    profile_id: str = "fixture",
    *,
    loaded_recipe: CargoArtifactRecipe | None = None,
    loaded_claim: ClosureClaim | None = None,
    target: str = HOST_CLOSURE_REFERENCE_TARGET,
    normal_build_claim: ClosureClaim | None = None,
) -> VerificationCase:
    return VerificationCase(
        recipe=loaded_recipe or recipe(profile_id),
        claim=loaded_claim or claim(profile_id),
        target=target,
        normal_build_claim=normal_build_claim,
    )


def write_test_metadata_probe(
    current: VerificationCase,
    probe_dir: Path,
) -> Path:
    manifest = write_metadata_probe(
        current,
        probe_dir,
        package_metadata={
            "id": "fixture",
            "name": current.recipe.package,
            "version": "1.2.3",
            "edition": "2024",
            "features": {
                feature: [] for feature in current.recipe.features
            },
            "dependencies": [],
            "manifest_path": str(
                SCRIPT_DIR.parent / current.recipe.manifest
            ),
        },
    )
    (probe_dir / "Cargo.lock").write_text(
        'version = 4\n\n[[package]]\nname = "fixture"\nversion = "1.2.3"\n',
        encoding="utf-8",
    )
    return manifest


def metadata_document(
    root_package: str,
    package_features: dict[str, tuple[str, ...]],
    *,
    edges: dict[str, tuple[str, ...]] | None = None,
    proc_macros: tuple[str, ...] = (),
) -> dict[str, object]:
    package_ids = {
        package: f"registry+https://github.com/rust-lang/crates.io-index#{package}@1.2.3"
        for package in package_features
    }
    graph = edges or {
        root_package: tuple(
            package for package in package_features if package != root_package
        )
    }
    packages: list[dict[str, object]] = []
    nodes: list[dict[str, object]] = []
    for package, features in package_features.items():
        package_id = package_ids[package]
        dependencies = graph.get(package, ())
        packages.append(
            {
                "id": package_id,
                "name": package,
                "version": "1.2.3",
                "source": "registry+https://github.com/rust-lang/crates.io-index",
                "manifest_path": f"/registry/{package}/Cargo.toml",
                "targets": [
                    {"kind": ["proc-macro" if package in proc_macros else "lib"]}
                ],
            }
        )
        nodes.append(
            {
                "id": package_id,
                "dependencies": [package_ids[dependency] for dependency in dependencies],
                "deps": [
                    {
                        "name": dependency.replace("-", "_"),
                        "pkg": package_ids[dependency],
                        "dep_kinds": [{"kind": None, "target": None}],
                    }
                    for dependency in dependencies
                ],
                "features": list(features),
            }
        )
    return {
        "packages": packages,
        "resolve": {"root": package_ids[root_package], "nodes": nodes},
    }


def fixture_tree_output(document: dict[str, object] | str) -> str:
    if isinstance(document, str):
        document = json.loads(document)
    nodes = {node["id"]: node for node in document["resolve"]["nodes"]}
    return "\n".join(
        f"{package['name']} v{package['version']}\t"
        + ",".join(nodes[package["id"]]["features"])
        for package in document["packages"]
        if not any("proc-macro" in target["kind"] for target in package["targets"])
    )


def parse_fixture_metadata(document: dict[str, object], *, root_package: str):
    return parse_cargo_metadata(
        document,
        root_package=root_package,
        tree_output=fixture_tree_output(document),
    )


def successful_cargo_result(command: Sequence[str], document: str):
    stdout = fixture_tree_output(document) if command[1] == "tree" else document
    return subprocess.CompletedProcess(command, 0, stdout=stdout, stderr="")


def write_descriptor(
    directory: Path,
    *profile_ids: str,
    build_target: dict[str, object] | None = None,
) -> Path:
    path = directory / "profiles.json"
    path.write_text(
        json.dumps(
            {
                "schema_version": 2,
                "profiles": [
                    {
                        "id": profile_id,
                        "semantic_target": "native",
                        "expected": {"diagram_families": [], "capabilities": [],
                                     "runtime_ids": [], "outputs": []},
                        "cargo": {
                            "package": "fixture",
                            "manifest": "Cargo.toml",
                            "profile": "release",
                            "default_features": False,
                            "features": ["fixture"],
                            "target": {
                                "name": "fixture",
                                "kinds": ["bin"],
                                "crate_types": ["bin"],
                                "required_features": [],
                            },
                            "build_target": build_target or {"kind": "host"},
                        },
                    }
                    for profile_id in profile_ids
                ],
            }
        ),
        encoding="utf-8",
    )
    return path


class VerificationCaseTests(unittest.TestCase):
    def test_fonttide_profiles_keep_exact_features_and_target_dependencies(self) -> None:
        core = {"fonttide": (), "read-fonts": (), "sha2": (), "unicase": ()}
        cluster = dict.fromkeys((
            "harfrust", "unicode-bidi-mirroring", "unicode-general-category",
            "unicode-normalization",
        ), ())
        backends = {
            "aarch64-apple-darwin": ("objc2-core-foundation", "objc2-core-text"),
            "aarch64-apple-ios": ("objc2-core-foundation", "objc2-core-text"),
            "aarch64-linux-android": ("libloading",),
            "x86_64-pc-windows-msvc": ("windows", "windows-core"),
            "x86_64-unknown-freebsd": ("libloading",),
            "x86_64-unknown-linux-gnu": ("libloading",),
        }
        cases = {(current.recipe.profile_id, current.target): current for current in load_verification_cases()}
        fixtures = [
            ("core", HOST_CLOSURE_REFERENCE_TARGET, (), core),
            ("system-scan", HOST_CLOSURE_REFERENCE_TARGET, ("system-scan",),
             {**core, "fonttide": ("fs", "system-scan")}),
            *(("platform-query", target, ("platform-query",),
               {**core, **cluster, **dict.fromkeys(packages, ()),
                "fonttide": ("cluster-fallback", "fs", "platform-query")})
              for target, packages in backends.items()),
        ]
        optional = set(cluster) | {package for packages in backends.values() for package in packages}
        for variant, target, selectors, baseline in fixtures:
            with self.subTest(variant=variant, target=target):
                current = cases[f"rust-fonttide-{variant}", target]
                self.assertEqual(current.recipe.features, selectors)
                self.assertFalse(current.recipe.default_features)
                self.assertIsNotNone(current.normal_build_claim)
                for normal_build in (False, True):
                    def failures(packages, proc_macros=()):
                        document = metadata_document("fonttide", packages, proc_macros=proc_macros)
                        tree = fixture_tree_output(document)
                        if normal_build:
                            tree += "".join(f"\n{package} v1.2.3\t" for package in proc_macros)
                        closure = parse_cargo_metadata(document, root_package="fonttide", tree_output=tree)
                        return check_case(current, closure, normal_build=normal_build)[0]

                    self.assertEqual(failures(baseline), [])
                    for package in {
                        "merman-future",
                        "merman",
                        "usvg",
                        "fontdb",
                        "resvg",
                        "krilla",
                        "ttf-parser",
                        "write-fonts",
                    } | (optional - baseline.keys()):
                        self.assertIn(f"forbidden packages present: {package}", failures({**baseline, package: ()}))
                    for package in optional & baseline.keys():
                        self.assertIn(f"required packages missing: {package}",
                                      failures({key: value for key, value in baseline.items() if key != package}))
                    self.assertTrue(any("fonttide" in failure and "default" in failure for failure in failures({
                        **baseline, "fonttide": (*baseline["fonttide"], "default"),
                    })))
                    if variant == "core" and normal_build:
                        self.assertTrue(any("font-derive" in failure and "proc-macro" in failure for failure in failures(
                            {**baseline, "font-derive": ()}, proc_macros=("font-derive",),
                        )))

    def test_fonttide_core_requires_exact_direct_normal_dependencies(self) -> None:
        current = next(
            current for current in load_verification_cases()
            if current.recipe.profile_id == "rust-fonttide-core"
        )
        expected = ("read-fonts", "sha2", "unicase")
        for direct, transitive in (
            (expected, ("digest",)),
            ((*expected, "tiny-skia"), ("digest",)),
            (("read-fonts", "sha2"), ("digest", "unicase")),
        ):
            with self.subTest(direct=direct):
                packages = dict.fromkeys(("fonttide", *direct, *transitive, "build-helper"), ())
                document = metadata_document(
                    "fonttide",
                    packages,
                    edges={"fonttide": (*direct, "build-helper"), "sha2": transitive},
                )
                document["resolve"]["nodes"][0]["deps"][-1]["dep_kinds"][0]["kind"] = "build"
                closure = parse_fixture_metadata(document, root_package="fonttide")
                failures, _ = check_case(current, closure, normal_build=True)
                if direct == expected:
                    self.assertEqual(failures, [])
                else:
                    self.assertEqual(failures, [
                        f"package 'fonttide' must have exactly {list(expected)!r} "
                        f"as direct normal dependencies, found {sorted(direct)!r}"
                    ])

    def test_normal_build_claims_cover_data_output_and_diagnostics_boundaries(self) -> None:
        cases = {current.recipe.profile_id: current for current in load_verification_cases()}
        claims = {current.profile_id: current for current in NORMAL_BUILD_CLAIMS}
        self.assertEqual(
            set(claims),
            {
                "rust-model", "rust-model-all", "rust-markup", "rust-markup-full",
                "rust-ascii", "rust-render-native-svg", "rust-export-jpeg",
                "rust-export-png", "rust-export-pdf", "rust-export-native-fonts",
                "rust-export-native-sdk", "rust-fonttide-core",
                "rust-fonttide-platform-query", "rust-fonttide-system-scan",
            } | DIAGNOSTICS_ONLY_PROFILE_IDS | LEAN_PROFILE_IDS,
        )
        for profile_id, production_claim in claims.items():
            with self.subTest(profile=profile_id):
                self.assertEqual(cases[profile_id].normal_build_claim, production_claim)
                self.assertIn(cases[profile_id].recipe.package, production_claim.required_packages)
                if profile_id in DIAGNOSTICS_ONLY_PROFILE_IDS:
                    self.assertEqual(production_claim.forbidden_packages, ("serde-saphyr",))
                    self.assertIn(
                        PackageFeatureExclusion("merman-analysis", ("fixes",)),
                        production_claim.forbidden_features,
                    )
                elif profile_id.startswith("rust-fonttide-"):
                    self.assertIn("merman-", production_claim.forbidden_package_prefixes)
                    self.assertIn("fontdb", production_claim.forbidden_packages)
                    self.assertEqual(production_claim, cases[profile_id].claim)
                elif profile_id in LEAN_PROFILE_IDS:
                    self.assertTrue(set(LEAN_FORBIDDEN_PACKAGES) <= set(production_claim.forbidden_packages))
                    self.assertEqual(production_claim, cases[profile_id].claim)
                else:
                    self.assertTrue(set(SOURCE_INGESTION_PACKAGES) <= set(production_claim.forbidden_packages))
        for profile_id in ["rust-model", "rust-model-all", "rust-ascii"]:
            self.assertEqual(claims[profile_id].forbidden_packages, MODEL_ASCII_FORBIDDEN_PACKAGES)
        self.assertEqual(claims["rust-markup"].required_packages, ("merman-markup",))
        self.assertTrue(
            {"merman-model", "serde_json", "html5ever", "htmlize", "ryu-js", "url"}
            <= set(claims["rust-markup"].forbidden_packages)
        )
        for profile_id in ["rust-markup-full", "rust-render-native-svg", "rust-export-png"]:
            self.assertNotIn("html5ever", claims[profile_id].forbidden_packages)
        self.assertIn("url", claims["rust-markup-full"].forbidden_packages)
        for profile_id in ["rust-render-native-svg", "rust-export-png"]:
            self.assertNotIn("url", claims[profile_id].forbidden_packages)
        for profile_id in ["rust-static-svg", "web-ascii", "sdk-native-full"]:
            self.assertIsNone(cases[profile_id].normal_build_claim)

    def test_lean_profiles_reject_dependency_and_feature_leaks_in_both_scopes(self) -> None:
        for current in load_verification_cases():
            if current.recipe.profile_id not in LEAN_PROFILE_IDS:
                continue
            packages = {
                current.recipe.package: (),
                **{package: () for package in current.claim.required_packages},
            }
            for normal_build in (False, True):
                with self.subTest(profile=current.recipe.profile_id, normal_build=normal_build):
                    def failures(overrides):
                        closure = parse_fixture_metadata(
                            metadata_document(current.recipe.package, {**packages, **overrides}),
                            root_package=current.recipe.package,
                        )
                        return check_case(current, closure, normal_build=normal_build)[0]

                    self.assertEqual(failures({}), [])
                    for package in (*LEAN_FORBIDDEN_PACKAGES, "icu_normalizer", "icu_future_data"):
                        self.assertIn("forbidden packages present: " + package, failures({package: ()}))
                    for exclusion in current.claim.forbidden_features:
                        for feature in exclusion.features:
                            self.assertIn(
                                f"package {exclusion.package!r} enables forbidden features: {feature}",
                                failures({exclusion.package: (feature,)}),
                            )

    def test_generic_svg_profiles_reject_resolved_math_backend_payloads(self) -> None:
        profiles = {
            "rust-native-svg", "rust-render-native-svg", "rust-static-svg",
            "rustdoc-static-svg",
        }
        cases = {current.recipe.profile_id: current for current in load_verification_cases()}
        for profile_id in profiles:
            current = cases[profile_id]
            with self.subTest(profile=profile_id):
                closure = parse_fixture_metadata(
                    metadata_document(current.recipe.package, {
                        current.recipe.package: (), "ratex-svg": (), "ratex-katex-fonts": (),
                    }), root_package=current.recipe.package,
                )
                failures, _ = check_case(current, closure)
                self.assertTrue(any("ratex-katex-fonts" in failure and "ratex-svg" in failure
                                    for failure in failures), failures)

    def test_complete_svg_web_profiles_allow_the_selected_math_backend(self) -> None:
        cases = {current.recipe.profile_id: current for current in load_verification_cases()}
        for profile_id in ("web-full", "web-render"):
            current = cases[profile_id]
            with self.subTest(profile=profile_id):
                self.assertIn("math", current.recipe.features)
                closure = parse_fixture_metadata(
                    metadata_document(current.recipe.package, {
                        current.recipe.package: (), "merman-layout-shoal": (),
                        "ratex-svg": (), "ratex-katex-fonts": (),
                        **DAGRE_SVG_FIXTURE_PACKAGES,
                    }), root_package=current.recipe.package,
                )
                failures, _ = check_case(current, closure)
                self.assertEqual(failures, [])

    def test_sdk_profiles_keep_variant_and_wasi_runtime_boundaries(self) -> None:
        cases = {current.recipe.profile_id: current for current in load_verification_cases()
                 if current.recipe.profile_id.startswith("sdk-")}
        self.assertEqual(set(cases), {
            f"sdk-{kind}-{variant}"
            for kind in ("native", "wasi") for variant in ("standard", "math", "full")
        })
        for profile_id, current in cases.items():
            with self.subTest(profile=profile_id):
                self.assertIn("manatee", current.claim.required_packages)
                self.assertNotIn("manatee", current.claim.forbidden_packages)
                baseline = {name: () for name in current.claim.required_packages}
                baseline.update(DAGRE_SVG_FIXTURE_PACKAGES)
                apply_full_shoal_fixture(baseline, profile_id, current.recipe.package)
                baseline.update({"fonttide": ("fs",), "merman-resvg": (), "merman-usvg": ()})
                if "-native-" in profile_id:
                    baseline.update({"merman-krilla": (), "merman-krilla-svg": ()})
                closure = parse_fixture_metadata(
                    metadata_document(current.recipe.package, baseline),
                    root_package=current.recipe.package,
                )
                self.assertEqual(check_case(current, closure)[0], [])
                forbidden = ["ttf-parser"]
                if not profile_id.endswith("full"):
                    forbidden.extend(["merman-layout-elk", "merman-elk-layered"])
                if profile_id.endswith("standard"):
                    forbidden.extend(["ratex-katex-fonts", "ratex-layout", "ratex-parser", "ratex-types"])
                if "-wasi-" in profile_id:
                    forbidden.extend(["fontique", "fontconfig-parser", "reqwest", "tokio", "async-std"])
                for package in forbidden:
                    with self.subTest(leaked_package=package):
                        closure = parse_fixture_metadata(
                            metadata_document(current.recipe.package, {**baseline, package: ()}),
                            root_package=current.recipe.package,
                        )
                        self.assertTrue(any(f"forbidden packages present: {package}" in failure
                                            for failure in check_case(current, closure)[0]))

    def test_wasi_closures_reject_system_fonts_filesystem_and_network_features(self) -> None:
        cases = {current.recipe.profile_id: current for current in load_verification_cases()
                 if current.recipe.profile_id.startswith("sdk-wasi-")}
        for current in cases.values():
            self.assertEqual(current.target, "wasm32-wasip1")
            baseline = {name: () for name in current.claim.required_packages}
            baseline.update(DAGRE_SVG_FIXTURE_PACKAGES)
            apply_full_shoal_fixture(baseline, current.recipe.profile_id, current.recipe.package)
            baseline.update({"fonttide": ("fs",), "merman-resvg": (), "merman-usvg": ()})
            for feature in ("default", "cluster-fallback", "platform-query", "system-scan"):
                with self.subTest(profile=current.recipe.profile_id, fonttide_feature=feature):
                    closure = parse_fixture_metadata(
                        metadata_document(current.recipe.package, {**baseline, "fonttide": ("fs", feature)}),
                        root_package=current.recipe.package,
                    )
                    self.assertTrue(any("fonttide" in failure and feature in failure
                                        for failure in check_case(current, closure)[0]))
            if not current.recipe.profile_id.endswith("standard"):
                closure = parse_fixture_metadata(
                    metadata_document(current.recipe.package, {
                        **baseline, "fontdb": ("fs", "memmap", "fontconfig"),
                    }),
                    root_package=current.recipe.package,
                )
                self.assertEqual(check_case(current, closure)[0], [])
            for package, feature in (
                ("merman-wasi", "system-fonts"),
                ("merman-bindings-core", "native-runtime"),
                ("merman", "system-fonts"),
                ("merman", "network-icons"),
                ("merman-export", "system-fonts"),
                ("merman-usvg", "system-fonts"),
                ("fontdb", "fs"),
                ("fontdb", "memmap"),
                ("fontdb", "fontconfig"),
            ):
                if package == "fontdb" and not current.recipe.profile_id.endswith("standard"):
                    continue
                with self.subTest(profile=current.recipe.profile_id, package=package, feature=feature):
                    mutated = dict(baseline)
                    _add_fixture_features(mutated, package, (feature,))
                    closure = parse_fixture_metadata(
                        metadata_document(current.recipe.package, mutated),
                        root_package=current.recipe.package,
                    )
                    self.assertIn(f"package {package!r} enables forbidden features: {feature}",
                                  check_case(current, closure)[0])

    def test_tree_sitter_packages_are_forbidden_from_non_lsp_profiles(self) -> None:
        loaded_case = case(
            loaded_claim=claim(
                "fixture",
                required=("fixture",),
            )
        )
        closure = parse_fixture_metadata(
            metadata_document(
                "fixture",
                {
                    "fixture": (),
                    "tree-sitter": (),
                },
            ),
            root_package="fixture",
        )

        failures, _observation = check_case(loaded_case, closure)

        self.assertEqual(
            failures,
            ["forbidden packages present: tree-sitter"],
        )
        self.assertIn("tree-sitter-mermaid", TREE_SITTER_FORBIDDEN_PACKAGES)

    def test_tree_sitter_packages_are_allowed_in_exact_lsp_profiles(self) -> None:
        for profile_id in TREE_SITTER_ALLOWED_PROFILE_IDS:
            with self.subTest(profile=profile_id):
                loaded_case = case(
                    profile_id,
                    loaded_recipe=recipe(profile_id, package="merman-lsp"),
                    loaded_claim=claim(
                        profile_id,
                        required=("merman-lsp",),
                    ),
                )
                closure = parse_fixture_metadata(
                    metadata_document(
                        "merman-lsp",
                        {
                            "merman-lsp": (),
                            "tree-sitter": (),
                            "tree-sitter-language": (),
                            "tree-sitter-mermaid": (),
                        },
                    ),
                    root_package="merman-lsp",
                )

                failures, _observation = check_case(loaded_case, closure)

                self.assertEqual(failures, [])

    def test_tree_sitter_exception_profile_ids_are_reserved_for_merman_lsp(self) -> None:
        with tempfile.TemporaryDirectory() as temporary_directory:
            descriptor = write_descriptor(
                Path(temporary_directory),
                "lsp-library",
            )

            with self.assertRaisesRegex(
                ClosureVerificationError,
                "must build package 'merman-lsp'",
            ):
                load_verification_cases(
                    descriptor_path=descriptor,
                    semantic_claims=(),
                    normal_build_claims=(),
                )

    def test_repository_cases_cover_governed_profiles_and_declared_targets(self) -> None:
        profiles = load_artifact_profiles()
        cases = load_verification_cases()
        expected_targets = {
            profile.profile_id: (
                (HOST_CLOSURE_REFERENCE_TARGET,)
                if profile.cargo.build_target_kind == "host"
                else profile.cargo.build_targets
            )
            for profile in profiles
        }
        actual_targets: dict[str, list[str]] = {}
        for current in cases:
            actual_targets.setdefault(current.recipe.profile_id, []).append(current.target)

        self.assertEqual(
            {
                profile_id: tuple(targets)
                for profile_id, targets in actual_targets.items()
            },
            expected_targets,
        )

    def test_semantic_claims_must_reference_known_profiles(self) -> None:
        with tempfile.TemporaryDirectory() as temporary_directory:
            descriptor = write_descriptor(Path(temporary_directory), "known")
            with self.assertRaisesRegex(
                ClosureVerificationError,
                r"unknown profiles: \['unexpected'\]",
            ):
                load_verification_cases(
                    descriptor_path=descriptor,
                    semantic_claims=(claim("unexpected"),),
                    normal_build_claims=(),
                )

    def test_normal_build_claims_must_reference_known_profiles(self) -> None:
        with tempfile.TemporaryDirectory() as temporary_directory:
            descriptor = write_descriptor(Path(temporary_directory), "known")
            with self.assertRaisesRegex(ClosureVerificationError, "normal/build claims reference unknown"):
                load_verification_cases(
                    descriptor_path=descriptor,
                    semantic_claims=(),
                    normal_build_claims=(claim("unexpected"),),
                )

    def test_cases_follow_descriptor_target_order(self) -> None:
        with tempfile.TemporaryDirectory() as temporary_directory:
            descriptor = write_descriptor(
                Path(temporary_directory),
                "cross",
                build_target={
                    "kind": "target-set",
                    "triples": ["target-one", "target-two"],
                },
            )
            cases = load_verification_cases(
                descriptor_path=descriptor,
                semantic_claims=(claim("cross"),),
                normal_build_claims=(),
            )

        self.assertEqual(
            tuple(current.target for current in cases),
            ("target-one", "target-two"),
        )

    def test_representative_selection_keeps_first_target_per_profile(self) -> None:
        loaded = recipe(
            "cross",
            package="root",
            build_target_kind="target-set",
            build_targets=("target-one", "target-two"),
        )
        cases = (
            case("cross", loaded_recipe=loaded, target="target-one"),
            case("cross", loaded_recipe=loaded, target="target-two"),
            case("host", target=HOST_CLOSURE_REFERENCE_TARGET),
        )

        selected = select_representative_cases(cases)

        self.assertEqual(
            tuple((current.recipe.profile_id, current.target) for current in selected),
            (
                ("cross", "target-one"),
                ("host", HOST_CLOSURE_REFERENCE_TARGET),
            ),
        )

    def test_repository_cases_keep_tree_sitter_exception_lsp_only(self) -> None:
        cases = load_verification_cases()
        profiles = load_artifact_profiles()
        semantic_profiles = {claim.profile_id for claim in SEMANTIC_CLAIMS}

        self.assertEqual(
            {current.recipe.profile_id for current in cases},
            {profile.profile_id for profile in profiles},
        )

        for current in cases:
            with self.subTest(
                profile=current.recipe.profile_id,
                target=current.target,
            ):
                expected_scope = (
                    LINUX_REFERENCE_SCOPE
                    if current.recipe.build_target_kind == "host"
                    else PROFILE_TARGET_SCOPE
                )
                self.assertEqual(current.closure_scope, expected_scope)
                if current.recipe.profile_id in TREE_SITTER_ALLOWED_PROFILE_IDS:
                    self.assertEqual(current.recipe.package, "merman-lsp")
                    self.assertEqual(current.claim.forbidden_packages, ())
                elif current.recipe.profile_id in NATIVE_BINDING_PROFILE_IDS:
                    self.assertEqual(
                        current.claim.required_packages,
                        (current.recipe.package,),
                    )
                elif current.recipe.profile_id not in semantic_profiles:
                    self.assertEqual(
                        current.claim.forbidden_packages,
                        TREE_SITTER_FORBIDDEN_PACKAGES,
                    )

                closure = parse_fixture_metadata(
                    metadata_document(
                        current.recipe.package,
                        {
                            current.recipe.package: (),
                            "tree-sitter": (),
                        },
                    ),
                    root_package=current.recipe.package,
                )
                failures, _observation = check_case(current, closure)
                rejects_tree_sitter = any(
                    failure == "forbidden packages present: tree-sitter"
                    for failure in failures
                )
                self.assertEqual(
                    rejects_tree_sitter,
                    current.recipe.profile_id not in TREE_SITTER_ALLOWED_PROFILE_IDS,
                )

    def test_native_binding_profiles_share_one_dependency_denylist(self) -> None:
        claims = {
            current.recipe.profile_id: current.claim
            for current in load_verification_cases()
        }

        for profile_id in NATIVE_BINDING_PROFILE_IDS:
            with self.subTest(profile=profile_id):
                self.assertEqual(
                    claims[profile_id].forbidden_packages,
                    NATIVE_BINDING_FORBIDDEN_PACKAGES,
                )


class DescriptorTests(unittest.TestCase):
    def test_static_svg_profile_covers_the_default_rust_feature_set(self) -> None:
        loaded = load_artifact_profile("rust-static-svg")
        manifest = tomllib.loads((SCRIPT_DIR.parent / loaded.manifest).read_text(encoding="utf-8"))
        default_features = set(manifest["features"]["default"])
        # ADR-0107: default Rust features are EPL-2.0-free (Shoal + native-compact),
        # while rust-static-svg explicitly pins legacy layout backends alongside Shoal.
        self.assertEqual(default_features, {"all-diagrams", "svg", "layout-shoal", "native-compact"})
        self.assertCountEqual(
            loaded.features,
            (default_features - {"native-compact"})
            | {"layout-cytoscape", "layout-dagre", "layout-elk", "parity-svg", "rough-svg"},
        )

    def test_reference_profiles_are_default_empty_exact_recipes(self) -> None:
        expected = {
            "cli-analysis": ("merman-cli", ("all-diagrams", "analysis")),
            "rust-export-jpeg": ("merman-export", ("jpeg", "system-fonts")),
            "rust-export-pdf": ("merman-export", ("pdf", "system-fonts")),
            "rust-export-png": ("merman-export", ("png", "system-fonts")),
            "rust-svg-basic": ("merman", ("all-diagrams", "parity-svg", "svg")),
        }
        for profile_id, (package, features) in expected.items():
            with self.subTest(profile_id=profile_id):
                loaded = load_artifact_profile(profile_id)
                self.assertFalse(loaded.default_features)
                self.assertEqual((loaded.package, loaded.features), (package, features))

class CargoMetadataCommandTests(unittest.TestCase):
    def test_command_uses_exact_recipe_target_and_feature_recipe(self) -> None:
        loaded = recipe(
            "cli-analysis",
            package="merman-cli",
            features=("analysis",),
            build_target_kind="target-set",
            build_targets=("x86_64-unknown-linux-gnu",),
        )
        probe_manifest = Path("/tmp/merman-closure-probe/Cargo.toml")
        command = cargo_metadata_command(
            case(
                "cli-analysis",
                loaded_recipe=loaded,
                target="x86_64-unknown-linux-gnu",
            ),
            probe_manifest=probe_manifest,
        )

        self.assertEqual(command[:2], ["cargo", "metadata"])
        self.assertIn("--format-version", command)
        self.assertIn("1", command)
        self.assertIn("--frozen", command)
        self.assertIn("--no-default-features", command)
        self.assertNotIn("--package", command)
        self.assertEqual(command[command.index("--features") + 1], "analysis")
        self.assertEqual(
            command[command.index("--filter-platform") + 1],
            "x86_64-unknown-linux-gnu",
        )
        self.assertEqual(
            command[command.index("--manifest-path") + 1],
            str(probe_manifest),
        )

    def test_tree_command_selects_only_runtime_edges_with_exact_features_and_target(self) -> None:
        current = case(loaded_recipe=recipe("fixture", features=("diagram-flowchart",)))
        command = cargo_tree_command(current, probe_manifest=Path("probe/Cargo.toml"))
        self.assertEqual(command[:2], ["cargo", "tree"])
        self.assertEqual(command[command.index("--edges") + 1], "normal,no-proc-macro")
        self.assertEqual(command[command.index("--target") + 1], current.target)
        self.assertEqual(command[command.index("--features") + 1], "diagram-flowchart")
        self.assertEqual(command[command.index("--format") + 1], "{p}\t{f}")
        self.assertIn("--no-default-features", command)
        self.assertIn("--frozen", command)
        self.assertNotIn("--no-dedupe", command)

        production = cargo_tree_command(current, probe_manifest=Path("probe/Cargo.toml"), normal_build=True)
        self.assertEqual(production[production.index("--edges") + 1], "normal,build")
        self.assertEqual(production[production.index("--target") + 1], current.target)
        self.assertIn("--frozen", production)

    def test_probe_projects_features_and_normal_dependency_semantics(self) -> None:
        loaded = recipe(
            "cli-analysis",
            package="merman-cli",
            features=("analysis",),
        )
        package_metadata = {
            "id": "merman-cli-id",
            "name": "merman-cli",
            "version": "1.2.3",
            "edition": "2024",
            "manifest_path": str(SCRIPT_DIR.parent / loaded.manifest),
            "features": {
                "analysis": [
                    "local-analysis",
                    "ignored-dev-tool",
                    "dep:renamed-model",
                    "renamed-model?/presentation-data",
                    "renamed-model/diagram-agentflow",
                    "merman-core/diagram-agentflow",
                    "dev-parser/parse",
                    "dep:build-tool",
                    "build-tool?/derive",
                    "build-tool/derive",
                ],
                "local-analysis": [],
                "ignored-dev-tool": [],
            },
            "dependencies": [
                {
                    "name": "merman-model",
                    "source": None,
                    "req": "^1.2.3",
                    "kind": None,
                    "rename": "renamed-model",
                    "optional": True,
                    "uses_default_features": False,
                    "features": ["presentation-data"],
                    "target": "cfg(unix)",
                    "registry": None,
                    "path": str(SCRIPT_DIR.parent / "crates/merman-model"),
                },
                {
                    "name": "ignored-build-tool",
                    "source": "registry+https://github.com/rust-lang/crates.io-index",
                    "req": "^1",
                    "kind": "build",
                    "rename": "build-tool",
                    "optional": True,
                    "uses_default_features": True,
                    "features": [],
                    "target": None,
                    "registry": None,
                },
                {
                    "name": "ignored-dev-tool",
                    "source": "registry+https://github.com/rust-lang/crates.io-index",
                    "req": "^1",
                    "kind": "dev",
                    "rename": None,
                    "optional": False,
                    "uses_default_features": True,
                    "features": [],
                    "target": None,
                    "registry": None,
                },
                {
                    "name": "merman-core",
                    "source": None,
                    "req": "^1.2.3",
                    "kind": "dev",
                    "rename": None,
                    "optional": False,
                    "uses_default_features": False,
                    "features": [],
                    "target": None,
                    "registry": None,
                    "path": str(SCRIPT_DIR.parent / "crates/merman-core"),
                },
                {
                    "name": "source-test-parser",
                    "source": "registry+https://github.com/rust-lang/crates.io-index",
                    "req": "^1",
                    "kind": "dev",
                    "rename": "dev-parser",
                    "optional": False,
                    "uses_default_features": True,
                    "features": [],
                    "target": None,
                    "registry": None,
                },
            ],
        }
        package_metadata["dependencies"].append({
            **package_metadata["dependencies"][0],
            "kind": "dev",
            "optional": False,
        })

        with tempfile.TemporaryDirectory() as temporary_directory:
            manifest = write_metadata_probe(
                case("cli-analysis", loaded_recipe=loaded),
                Path(temporary_directory),
                package_metadata=package_metadata,
            )
            text = manifest.read_text(encoding="utf-8")
            production_manifest = write_metadata_probe(
                case(
                    "cli-analysis", loaded_recipe=loaded,
                    normal_build_claim=claim("cli-analysis"),
                ),
                Path(temporary_directory) / "production",
                package_metadata=package_metadata,
            )
            production_text = production_manifest.read_text(encoding="utf-8")

        self.assertIn('resolver = "2"', text)
        self.assertIn('[target."cfg(unix)".dependencies]', text)
        self.assertIn('"renamed-model" = {', text)
        self.assertIn('package = "merman-model"', text)
        self.assertIn('optional = true', text)
        self.assertIn('default-features = false', text)
        self.assertIn('features = ["presentation-data"]', text)
        self.assertNotIn("ignored-build-tool", text)
        self.assertIn("[build-dependencies]", production_text)
        self.assertIn('"build-tool" = {', production_text)
        self.assertIn('[target."cfg(unix)".dependencies]', production_text)

        retained_members = [
            "local-analysis",
            "ignored-dev-tool",
            "dep:renamed-model",
            "renamed-model?/presentation-data",
            "renamed-model/diagram-agentflow",
        ]
        for normal_build, manifest_text in [(False, text), (True, production_text)]:
            with self.subTest(normal_build=normal_build):
                document = tomllib.loads(manifest_text)
                self.assertEqual(
                    document["features"],
                    {
                        "analysis": retained_members + ([
                            "dep:build-tool", "build-tool?/derive", "build-tool/derive",
                        ] if normal_build else []),
                        "local-analysis": [],
                        "ignored-dev-tool": [],
                    },
                )
                self.assertNotIn("dev-dependencies", document)
                self.assertNotIn("dependencies", document)
                self.assertEqual(
                    set(document["target"]["cfg(unix)"]["dependencies"]),
                    {"renamed-model"},
                )
                self.assertNotIn("dev-dependencies", document["target"]["cfg(unix)"])
                self.assertEqual(
                    set(document.get("build-dependencies", {})),
                    {"build-tool"} if normal_build else set(),
                )

    def test_probe_rejects_an_empty_explicit_package_projection(self) -> None:
        with tempfile.TemporaryDirectory() as temporary_directory:
            with self.assertRaisesRegex(
                ClosureVerificationError,
                "does not match recipe root",
            ):
                write_metadata_probe(
                    case(),
                    Path(temporary_directory),
                    package_metadata={},
                )

    def test_lockfile_external_identities_ignore_workspace_packages(self) -> None:
        with tempfile.TemporaryDirectory() as temporary_directory:
            lockfile = Path(temporary_directory) / "Cargo.lock"
            lockfile.write_text(
                """\
version = 4

[[package]]
name = "workspace-root"
version = "1.0.0"

[[package]]
name = "registry-dependency"
version = "2.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
""",
                encoding="utf-8",
            )

            identities = _lockfile_external_identities(lockfile)

        self.assertEqual(
            identities,
            frozenset(
                {
                    (
                        "registry-dependency",
                        "2.0.0",
                        "registry+https://github.com/rust-lang/crates.io-index",
                    )
                }
            ),
        )

    def test_host_requires_the_linux_reference_target(self) -> None:
        with self.assertRaisesRegex(
            ClosureVerificationError,
            "Linux reference target",
        ):
            cargo_metadata_command(
                case(target="aarch64-apple-darwin"),
                probe_manifest=Path("/tmp/probe/Cargo.toml"),
            )

    def test_target_set_rejects_an_undeclared_target(self) -> None:
        loaded = recipe(
            "cross",
            build_target_kind="target-set",
            build_targets=("target-one",),
        )
        with self.assertRaisesRegex(ClosureVerificationError, "does not declare target"):
            cargo_metadata_command(
                case(
                    "cross",
                    loaded_recipe=loaded,
                    target="target-two",
                ),
                probe_manifest=Path("/tmp/probe/Cargo.toml"),
            )

    def test_command_rejects_default_features(self) -> None:
        with self.assertRaisesRegex(ClosureVerificationError, "default_features=false"):
            cargo_metadata_command(
                case(loaded_recipe=recipe("fixture", default_features=True)),
                probe_manifest=Path("/tmp/probe/Cargo.toml"),
            )


class CargoMetadataParserTests(unittest.TestCase):
    def test_parser_projects_runtime_tree_features(self) -> None:
        closure = parse_fixture_metadata(
            metadata_document(
                "app",
                {"app": ("one", "two"), "dep": ("dep-feature",), "proc": ()},
                edges={"app": ("dep", "proc")},
                proc_macros=("proc",),
            ),
            root_package="app",
        )
        self.assertEqual(closure.packages, frozenset({"app", "dep"}))
        self.assertEqual(closure.features_by_package["app"], {"one", "two"})

    def test_tree_omits_inactive_weak_optional_edges_from_metadata(self) -> None:
        document = metadata_document(
            "app",
            {"app": ("diagram-flowchart",), "core": (), "render": ("diagram-flowchart",)},
        )
        document["packages"][0]["features"] = {
            "diagram-flowchart": ["core/diagram-flowchart", "render?/diagram-flowchart"]
        }
        closure = parse_cargo_metadata(
            document,
            root_package="app",
            tree_output="app v1.2.3\tdiagram-flowchart\ncore v1.2.3\tdiagram-flowchart\n",
        )
        self.assertEqual(closure.packages, {"app", "core"})
        self.assertEqual(closure.features_by_package["core"], {"diagram-flowchart"})

    def test_tree_duplicates_union_actual_features_and_keep_source_identity(self) -> None:
        document = metadata_document("app", {"app": (), "dep": ("metadata-only",)})
        closure = parse_cargo_metadata(
            document,
            root_package="app",
            tree_output="app v1.2.3\t\ndep v1.2.3\tone,one\ndep v1.2.3\ttwo (*)\n",
        )
        self.assertEqual(closure.features_by_package["dep"], {"one", "two"})
        self.assertIn(
            ("dep", "1.2.3", "registry+https://github.com/rust-lang/crates.io-index"),
            closure.features_by_package_identity,
        )

    def test_tree_rejects_ambiguous_same_name_version_from_different_sources(self) -> None:
        document = metadata_document("app", {"app": (), "dep": ()})
        duplicate = dict(document["packages"][1])
        duplicate.update(
            id="git+https://example.invalid/dep#1",
            source="git+https://example.invalid/dep#1",
        )
        document["packages"].append(duplicate)
        with self.assertRaisesRegex(ClosureVerificationError, "identity ambiguity for dep 1.2.3"):
            parse_cargo_metadata(
                document,
                root_package="app",
                tree_output="app v1.2.3\t\ndep v1.2.3 (unparsed source display)\t\n",
            )

    def test_tree_rejects_empty_malformed_or_unknown_output(self) -> None:
        document = metadata_document("app", {"app": ()})
        for output in ("", "app v1.2.3", "app v1.2.3\t\nunknown v1.2.3\t"):
            with self.subTest(output=output), self.assertRaises(ClosureVerificationError):
                parse_cargo_metadata(document, root_package="app", tree_output=output)


class ClaimTests(unittest.TestCase):
    def test_pdf_profiles_isolate_the_usvg_host_font_features(self) -> None:
        cases = {current.recipe.profile_id: current for current in load_verification_cases()}
        for profile_id in ("rust-export-pdf", "sdk-native-standard", "sdk-native-math", "sdk-native-full"):
            current = cases[profile_id]
            explicit_system_fonts = profile_id == "rust-export-pdf"
            self.assertIn("pdf", current.recipe.features)
            self.assertEqual("system-fonts" in current.recipe.features, explicit_system_fonts)
            baseline = dict.fromkeys((*current.claim.required_packages, *PDF_BACKEND_PACKAGES), ())
            if not explicit_system_fonts:
                baseline["fonttide"] = ("fs",)
            if "layout-dagre" in current.recipe.features:
                baseline.update(DAGRE_SVG_FIXTURE_PACKAGES)
            apply_full_shoal_fixture(baseline, profile_id, current.recipe.package)
            allowed = ("system-fonts",) if explicit_system_fonts else ()
            forbidden = ("memmap-fonts",) if explicit_system_fonts else ("memmap-fonts", "system-fonts")
            for leak in (None, *forbidden):
                with self.subTest(profile=profile_id, leak=leak):
                    features = allowed if leak is None else (*allowed, leak)
                    closure = parse_fixture_metadata(
                        metadata_document(current.recipe.package, {**baseline, "merman-usvg": features}),
                        root_package=current.recipe.package,
                    )
                    expected = [] if leak is None else [f"package 'merman-usvg' enables forbidden features: {leak}"]
                    self.assertEqual(check_case(current, closure)[0], expected)

    def test_renderer_packages_follow_the_artifact_recipe(self) -> None:
        raster = {"merman-resvg", "merman-usvg"}
        pdf = raster | {"merman-krilla", "merman-krilla-svg"}
        upstream = {package.removeprefix("merman-") for package in pdf}
        expected_backends = {
            "cli-analysis": set(),
            "rust-core": set(),
            "rust-static-svg": set(),
            "rust-svg-basic": set(),
            "rust-render-native-svg": set(),
            "typst-wasm": set(),
            "web-render": set(),
            "web-full": set(),
            "cli-native-fonts": {"merman-usvg"},
            "rust-export-native-fonts": {"merman-usvg"},
            "rust-export-jpeg": raster,
            "rust-export-png": raster,
            "sdk-wasi-standard": raster,
            "rust-export-pdf": pdf,
            "cli-release": pdf,
        }
        cases = {current.recipe.profile_id: current for current in load_verification_cases()}
        for profile_id, required in expected_backends.items():
            current = cases[profile_id]
            for normal_build, scope in ((False, current.claim), (True, current.normal_build_claim)):
                if scope is None:
                    continue
                with self.subTest(profile=profile_id, normal_build=normal_build):
                    def failures(packages: set[str]) -> list[str]:
                        names = (current.recipe.package, *scope.required_packages, *sorted(packages))
                        baseline = dict.fromkeys(names, ())
                        if profile_id in {"cli-native-fonts", "rust-export-native-fonts", "sdk-wasi-standard"}:
                            baseline["fonttide"] = ("fs",)
                        elif profile_id == "cli-release":
                            baseline["fonttide"] = ("cluster-fallback", "fs", "platform-query", "system-scan")
                        if not normal_build and "layout-dagre" in current.recipe.features:
                            baseline.update(DAGRE_SVG_FIXTURE_PACKAGES)
                        if not normal_build and "layout-shoal" in current.recipe.features:
                            if profile_id in FULL_SHOAL_PROFILE_IDS:
                                apply_full_shoal_fixture(baseline, profile_id, current.recipe.package)
                            else:
                                baseline["merman-layout-shoal"] = ()
                        document = metadata_document(current.recipe.package, baseline)
                        closure = parse_fixture_metadata(document, root_package=current.recipe.package)
                        return check_case(current, closure, normal_build=normal_build)[0]

                    self.assertEqual(failures(required), [])
                    rejected = upstream | (pdf - required)
                    self.assertEqual(
                        failures(pdf | upstream),
                        ["forbidden packages present: " + ", ".join(sorted(rejected))],
                    )
                    if required:
                        self.assertEqual(
                            failures(set()),
                            ["required packages missing: " + ", ".join(sorted(required))],
                        )

    def test_typst_wasm_rejects_a_closure_without_shoal(self) -> None:
        current = next(case for case in load_verification_cases() if case.recipe.profile_id == "typst-wasm")
        packages = dict.fromkeys(current.claim.required_packages, ())
        packages.pop("merman-layout-shoal", None)
        closure = parse_fixture_metadata(
            metadata_document(current.recipe.package, packages), root_package=current.recipe.package,
        )

        self.assertEqual(check_case(current, closure)[0], ["required packages missing: merman-layout-shoal"])

    def test_typst_wasm_rejects_legacy_layout_packages_and_features(self) -> None:
        current = next(case for case in load_verification_cases() if case.recipe.profile_id == "typst-wasm")
        packages = dict.fromkeys(current.claim.required_packages, ())
        packages["merman-layout-shoal"] = ()
        packages["dugong"] = ()
        packages["dugong-graphlib"] = ()
        packages["manatee"] = ()
        packages["merman-elk-layered"] = ()
        packages["merman-layout-elk"] = ()
        packages["merman-render"] = ("layout-cytoscape", "layout-dagre", "layout-elk")
        closure = parse_fixture_metadata(
            metadata_document(current.recipe.package, packages), root_package=current.recipe.package,
        )

        failures = check_case(current, closure)[0]
        self.assertIn(
            "forbidden packages present: dugong, dugong-graphlib, manatee, merman-elk-layered, merman-layout-elk",
            failures,
        )
        for feature in ("layout-cytoscape", "layout-dagre", "layout-elk"):
            self.assertTrue(any("merman-render" in item and feature in item for item in failures), feature)

    def test_native_binding_claim_rejects_tooling_and_application_dependencies(
        self,
    ) -> None:
        loaded_claim = next(
            current.claim
            for current in load_verification_cases()
            if current.recipe.profile_id == "c-abi-native"
        )
        packages: dict[str, tuple[str, ...]] = {
            "merman-ffi": (),
            "fonttide": ("fs", "system-scan"),
            "merman-cli": (),
            "reqwest": (),
            "tokio": (),
            "uniffi_bindgen": (),
        }
        apply_full_shoal_fixture(packages, "c-abi-native", "merman-ffi")
        closure = parse_fixture_metadata(
            metadata_document("merman-ffi", packages),
            root_package="merman-ffi",
        )

        failures, _ = check_case(
            case(
                "c-abi-native",
                loaded_recipe=recipe("c-abi-native", package="merman-ffi", features=("layout-shoal",)),
                loaded_claim=loaded_claim,
            ),
            closure,
        )

        self.assertEqual(len(failures), 1)
        for package in ("merman-cli", "reqwest", "tokio", "uniffi_bindgen"):
            self.assertIn(package, failures[0])

    def test_semantic_failures_are_reported_together(self) -> None:
        loaded_claim = claim(
            "semantic",
            required=("root", "missing"),
            forbidden=("forbidden",),
            forbidden_features=(
                PackageFeatureExclusion("root", ("bad-feature",)),
            ),
        )
        closure = parse_fixture_metadata(
            metadata_document(
                "root",
                {"root": ("bad-feature",), "forbidden": ()},
            ),
            root_package="root",
        )
        failures, _ = check_case(case(loaded_claim=loaded_claim), closure)
        self.assertTrue(any("required packages missing: missing" in x for x in failures))
        self.assertTrue(any("forbidden packages present" in x for x in failures))
        self.assertTrue(any("enables forbidden features" in x for x in failures))

    def test_observation_keeps_readable_package_count(self) -> None:
        closure = parse_fixture_metadata(
            metadata_document("fixture", {"fixture": (), "dependency": ()}),
            root_package="fixture",
        )

        failures, observation = check_case(case(), closure)

        self.assertEqual(failures, [])
        self.assertEqual(observation.package_count, 2)

    def test_svg_basic_semantics_reject_optional_product_leaks(self) -> None:
        loaded_claim = next(
            current
            for current in SEMANTIC_CLAIMS
            if current.profile_id == "rust-svg-basic"
        )
        closure = parse_fixture_metadata(
            metadata_document(
                "merman",
                {
                    "merman": ("layout-dagre", "layout-elk", "svg"),
                    "merman-core": ("system-timezone",),
                    "merman-render": ("layout-dagre", "math"),
                    "dugong": (),
                    "dugong-graphlib": (),
                    "merman-analysis": (),
                    "merman-elk-layered": (),
                    "merman-layout-elk": (),
                },
            ),
            root_package="merman",
        )
        failures, _ = check_case(
            case("rust-svg-basic", loaded_claim=loaded_claim),
            closure,
        )
        self.assertIn(
            "forbidden packages present: dugong, dugong-graphlib, merman-analysis, "
            "merman-elk-layered, merman-layout-elk",
            failures,
        )
        self.assertIn("package 'merman-render' enables forbidden features: layout-dagre, math", failures)
        self.assertTrue(any("layout-elk" in x for x in failures))
        self.assertTrue(any("system-timezone" in x for x in failures))
        self.assertTrue(any("math" in x for x in failures))

    def test_explicit_dagre_requires_the_svg_adapter_even_with_ascii_dagre(self) -> None:
        current = case(loaded_recipe=recipe("fixture", features=("ascii", "layout-dagre")))
        packages = {
            "fixture": ("ascii", "layout-dagre"),
            "dugong": (),
            "dugong-graphlib": (),
            "merman-ascii": (),
            "merman-render": (),
        }
        closure = parse_fixture_metadata(metadata_document("fixture", packages), root_package="fixture")
        failures, _ = check_case(current, closure)
        self.assertIn("package 'merman-render' must enable feature 'layout-dagre'", failures)

        packages["merman-render"] = ("layout-dagre",)
        closure = parse_fixture_metadata(metadata_document("fixture", packages), root_package="fixture")
        self.assertEqual(check_case(current, closure)[0], [])

        del packages["dugong-graphlib"]
        closure = parse_fixture_metadata(metadata_document("fixture", packages), root_package="fixture")
        self.assertIn("required packages missing: dugong-graphlib", check_case(current, closure)[0])


class VerificationTests(unittest.TestCase):
    def test_normal_build_observation_keeps_runtime_checks_and_includes_proc_macros(self) -> None:
        current = case(
            loaded_claim=claim("fixture", forbidden=("tokio",)),
            normal_build_claim=claim("fixture"),
        )
        document = metadata_document(
            "fixture", {"fixture": (), "tokio": (), "derive-tool": ()},
            proc_macros=("derive-tool",),
        )
        commands = []

        def runner(command):
            commands.append(command)
            if command[1] == "metadata":
                stdout = json.dumps(document)
            elif command[command.index("--edges") + 1] == "normal,build":
                stdout = "fixture v1.2.3\t\ntokio v1.2.3\t\nderive-tool v1.2.3\t\n"
            else:
                stdout = "fixture v1.2.3\t\n"
            return subprocess.CompletedProcess(command, 0, stdout=stdout, stderr="")

        observations = verify_cases(
            (current, current), runner=runner, probe_preparer=write_test_metadata_probe,
        )
        self.assertEqual([command[1] for command in commands], ["metadata", "tree", "tree"])
        self.assertEqual(
            [(item.dependency_scope, item.package_count) for item in observations],
            [("runtime", 1), ("normal-build", 3)] * 2,
        )

    def test_normal_build_leaks_fail_even_when_the_runtime_graph_is_clean(self) -> None:
        for package in ["json5", "source-derive"]:
            with self.subTest(package=package):
                current = case(normal_build_claim=claim("fixture", forbidden=(package,)))
                document = metadata_document(
                    "fixture", {"fixture": (), package: ()},
                    proc_macros=(package,) if package == "source-derive" else (),
                )

                def runner(command):
                    if command[1] == "metadata":
                        stdout = json.dumps(document)
                    elif command[command.index("--edges") + 1] == "normal,build":
                        stdout = f"fixture v1.2.3\t\n{package} v1.2.3\t\n"
                    else:
                        stdout = "fixture v1.2.3\t\n"
                    return subprocess.CompletedProcess(command, 0, stdout=stdout, stderr="")

                with self.assertRaises(ClosureVerificationError) as raised:
                    verify_cases(
                        (current,), runner=runner, probe_preparer=write_test_metadata_probe,
                    )
                self.assertIn("normal-build", str(raised.exception))
                self.assertIn(f"forbidden packages present: {package}", str(raised.exception))

    def test_normal_build_command_failure_is_fail_closed(self) -> None:
        current = case(normal_build_claim=claim("fixture"))
        output = json.dumps(metadata_document("fixture", {"fixture": ()}))

        def runner(command):
            if command[1] == "tree" and command[command.index("--edges") + 1] == "normal,build":
                return subprocess.CompletedProcess(command, 101, stdout="", stderr="build graph failed")
            return successful_cargo_result(command, output)

        with self.assertRaisesRegex(ClosureVerificationError, "cargo tree normal/build exited with 101"):
            verify_cases((current,), runner=runner, probe_preparer=write_test_metadata_probe)

    def test_every_target_runs_once_and_produces_runtime_evidence(self) -> None:
        targets = ("target-one", "target-two")
        loaded = recipe(
            "cross",
            package="root",
            build_target_kind="target-set",
            build_targets=targets,
        )
        output = json.dumps(metadata_document("root", {"root": ()}))
        cases = tuple(
            case(
                "cross",
                loaded_recipe=loaded,
                loaded_claim=claim("cross", required=("root",)),
                target=target,
            )
            for target in targets
        )
        commands: list[Sequence[str]] = []

        def runner(command: Sequence[str]) -> subprocess.CompletedProcess[str]:
            commands.append(command)
            return successful_cargo_result(command, output)

        observations = verify_cases(
            cases,
            runner=runner,
            probe_preparer=write_test_metadata_probe,
        )

        self.assertEqual(
            tuple(
                command[command.index("--filter-platform") + 1]
                for command in commands if command[1] == "metadata"
            ),
            targets,
        )
        metadata_commands = [command for command in commands if command[1] == "metadata"]
        tree_commands = [command for command in commands if command[1] == "tree"]
        self.assertTrue(all("--offline" in command for command in metadata_commands))
        self.assertTrue(all("--frozen" in command for command in tree_commands))
        self.assertEqual(
            tuple(command[command.index("--target") + 1] for command in tree_commands),
            targets,
        )
        self.assertEqual(
            tuple(observation.closure_target for observation in observations),
            targets,
        )
        self.assertEqual(
            {observation.closure_scope for observation in observations},
            {PROFILE_TARGET_SCOPE},
        )

    def test_identical_cargo_metadata_commands_are_reused_across_claims(self) -> None:
        loaded = recipe("shared", package="root")
        output = json.dumps(metadata_document("root", {"root": ()}))
        cases = tuple(
            case(
                "shared",
                loaded_recipe=loaded,
                loaded_claim=claim("shared", required=("root",)),
            )
            for _ in range(2)
        )
        commands: list[Sequence[str]] = []

        def runner(command: Sequence[str]) -> subprocess.CompletedProcess[str]:
            commands.append(command)
            return successful_cargo_result(command, output)

        observations = verify_cases(
            cases,
            runner=runner,
            probe_preparer=write_test_metadata_probe,
        )

        self.assertEqual([command[1] for command in commands], ["metadata", "tree"])
        self.assertEqual(len(observations), 2)

    def test_semantic_claims_are_enforced_for_host_cases(self) -> None:
        semantic_case = case(
            loaded_claim=claim("fixture", forbidden=("forbidden",)),
        )
        with self.assertRaisesRegex(
            ClosureVerificationError,
            "forbidden packages present",
        ):
            verify_cases(
                (semantic_case,),
                runner=lambda command: successful_cargo_result(
                    command,
                    json.dumps(
                        metadata_document(
                            "fixture",
                            {"fixture": (), "forbidden": ()},
                        )
                    ),
                ),
                probe_preparer=write_test_metadata_probe,
            )

    def test_failures_are_aggregated_across_profiles(self) -> None:
        cases = tuple(
            case(
                profile_id,
                loaded_recipe=recipe(profile_id, package=profile_id),
                loaded_claim=claim(
                    profile_id,
                    required=(f"root-{profile_id}",),
                    forbidden=(f"bad-{profile_id}",),
                ),
            )
            for profile_id in ("one", "two")
        )

        outputs = iter(
            json.dumps(
                metadata_document(
                    profile_id,
                    {profile_id: (), f"bad-{profile_id}": ()},
                )
            )
            for profile_id in ("one", "two")
        )

        current_output = ""

        def runner(command: Sequence[str]) -> subprocess.CompletedProcess[str]:
            nonlocal current_output
            if command[1] == "metadata":
                current_output = next(outputs)
            return successful_cargo_result(command, current_output)

        with self.assertRaises(ClosureVerificationError) as raised:
            verify_cases(
                cases,
                runner=runner,
                probe_preparer=write_test_metadata_probe,
            )

        message = str(raised.exception)
        self.assertIn("one-claim (one", message)
        self.assertIn("two-claim (two", message)
        self.assertIn("required packages missing", message)
        self.assertIn("forbidden packages present", message)

    def test_runner_failure_is_fail_closed(self) -> None:
        commands: list[Sequence[str]] = []

        def runner(command: Sequence[str]) -> subprocess.CompletedProcess[str]:
            commands.append(command)
            return subprocess.CompletedProcess(
                command,
                101,
                stdout="",
                stderr="dependency resolution failed",
            )

        with self.assertRaisesRegex(
            ClosureVerificationError,
            "dependency resolution failed",
        ):
            verify_cases(
                (case(), case()),
                runner=runner,
                probe_preparer=write_test_metadata_probe,
            )

        self.assertEqual(len(commands), 1)

    def test_unknown_profile_selection_is_rejected(self) -> None:
        with self.assertRaisesRegex(
            ClosureVerificationError,
            "no dependency-closure recipe",
        ):
            _select_cases((case(),), ("not-a-profile",))


if __name__ == "__main__":
    unittest.main()
