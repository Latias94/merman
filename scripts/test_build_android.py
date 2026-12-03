#!/usr/bin/env python3
"""Unit tests for the reproducible Android native build toolchain."""

from __future__ import annotations

import importlib.util
import json
import os
from dataclasses import replace
import tempfile
import unittest
from pathlib import Path
from unittest import mock


MODULE_PATH = Path(__file__).parents[1] / "platforms" / "android" / "build-android.py"
SPEC = importlib.util.spec_from_file_location("build_android", MODULE_PATH)
assert SPEC is not None
build_android = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(build_android)


class AndroidToolchainTests(unittest.TestCase):
    def test_catalog_defines_exact_ndk_version(self) -> None:
        self.assertRegex(build_android.PINNED_NDK_VERSION, r"^\d+\.\d+\.\d+$")

    def test_catalog_pins_android_builds_to_java_27(self) -> None:
        self.assertEqual(build_android.PINNED_JAVA_MAJOR, 27)

    def test_java_major_parser_accepts_modern_and_legacy_output(self) -> None:
        self.assertEqual(
            build_android.parse_java_major('openjdk version "17.0.19" 2026-04-21'),
            17,
        )
        self.assertEqual(
            build_android.parse_java_major('openjdk version "27.0.1" 2026-10-20'),
            27,
        )
        self.assertEqual(build_android.parse_java_major('java version "1.8.0_412"'), 8)

    def test_java_major_parser_rejects_unknown_output(self) -> None:
        with self.assertRaisesRegex(RuntimeError, "could not parse Java version"):
            build_android.parse_java_major("not a Java version")

    def test_explicit_java_home_must_match_pinned_major(self) -> None:
        with (
            tempfile.TemporaryDirectory() as temp_dir,
            mock.patch.object(build_android, "java_major", return_value=26),
            self.assertRaisesRegex(RuntimeError, "does not point to a JDK 27"),
        ):
            build_android.resolve_pinned_java_home(temp_dir)

    def test_java_discovery_skips_incompatible_jdks(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            wrong = root / "jdk-26"
            pinned = root / "jdk-27"
            with (
                mock.patch.object(
                    build_android,
                    "java_home_candidates",
                    return_value=[wrong, pinned],
                ),
                mock.patch.object(build_android, "java_major", side_effect=[26, 27]),
            ):
                self.assertEqual(build_android.resolve_pinned_java_home(), pinned)

    def test_gradle_environment_is_scoped_to_resolved_java_home(self) -> None:
        java_home = Path("/resolved/jdk-17")
        with mock.patch.dict(build_android.os.environ, {"PATH": "/usr/bin"}, clear=True):
            env = build_android.gradle_environment(java_home)

        self.assertEqual(env["JAVA_HOME"], str(java_home))
        self.assertEqual(env["PATH"].split(build_android.os.pathsep)[0], str(java_home / "bin"))

    def test_explicit_ndk_must_match_pinned_revision(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            ndk = Path(temp_dir)
            (ndk / "source.properties").write_text(
                "Pkg.Revision = 1.0.0\n",
                encoding="utf-8",
            )

            with self.assertRaisesRegex(RuntimeError, "does not match pinned"):
                build_android.default_ndk_home(str(ndk))

    def test_explicit_pinned_ndk_is_accepted(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            ndk = Path(temp_dir)
            (ndk / "source.properties").write_text(
                f"Pkg.Revision = {build_android.PINNED_NDK_VERSION}\n",
                encoding="utf-8",
            )

            self.assertEqual(build_android.default_ndk_home(str(ndk)), ndk.resolve())

    def test_repository_carries_a_cross_platform_gradle_wrapper(self) -> None:
        self.assertTrue((build_android.ANDROID_ROOT / "gradlew").is_file())
        self.assertTrue((build_android.ANDROID_ROOT / "gradlew.bat").is_file())
        command = build_android.gradle_wrapper_command()
        self.assertIn("gradlew", command[-1])

    def test_default_targets_are_owned_by_the_artifact_recipe(self) -> None:
        with mock.patch.object(build_android.sys, "argv", ["build-android.py"]):
            args = build_android.parse_args()

        self.assertEqual(args.artifact_profile, "android-native")
        self.assertIsNone(args.targets)

    def test_builder_does_not_duplicate_the_profile_capability_tuple(self) -> None:
        recipe = build_android.ANDROID_NATIVE_RECIPE

        build_android.validate_android_native_recipe(recipe)
        self.assertEqual(recipe.package, "merman-android-jni")
        self.assertEqual(recipe.target_name, "merman_android_jni")
        self.assertEqual(recipe.crate_types, ("cdylib",))

    def test_default_android_product_includes_math_without_codecs_or_native_runtime(self) -> None:
        recipe = build_android.ANDROID_NATIVE_RECIPE
        self.assertIn("math", recipe.features)
        for feature in ("jpeg", "native-runtime", "pdf", "png"):
            with self.subTest(feature=feature):
                self.assertNotIn(feature, recipe.features)

    def test_flutter_android_recipe_is_a_jni_free_c_abi_build(self) -> None:
        recipe = build_android.FLUTTER_ANDROID_NATIVE_RECIPE

        build_android.validate_android_native_recipe(recipe)
        self.assertEqual(
            recipe.build_targets,
            (
                "aarch64-linux-android",
                "armv7-linux-androideabi",
                "x86_64-linux-android",
            ),
        )
        self.assertEqual(recipe.package, "merman-ffi")
        self.assertEqual(recipe.target_name, "merman_ffi")
        self.assertEqual(recipe.cargo_profile, "native-distribution")
        self.assertIn("analysis", recipe.features)
        self.assertIn("ascii", recipe.features)
        self.assertNotIn("jpeg", recipe.features)
        self.assertIn("math", recipe.features)
        self.assertNotIn("native-runtime", recipe.features)
        self.assertNotIn("pdf", recipe.features)
        self.assertNotIn("png", recipe.features)
        self.assertEqual(
            build_android.ANDROID_ARTIFACT_PACKAGING[recipe.profile_id].ndk_api,
            24,
        )
        self.assertEqual(
            build_android.ANDROID_ARTIFACT_PACKAGING[
                build_android.ANDROID_NATIVE_RECIPE.profile_id
            ].ndk_api,
            23,
        )

    def test_android_and_flutter_recipes_have_separate_library_destinations(self) -> None:
        self.assertEqual(
            build_android.native_library_filename(build_android.ANDROID_NATIVE_RECIPE),
            "libmerman_android_jni.so",
        )
        self.assertEqual(
            build_android.native_library_filename(
                build_android.FLUTTER_ANDROID_NATIVE_RECIPE
            ),
            "libmerman_ffi.so",
        )
        self.assertNotEqual(
            build_android.native_library_output_root(build_android.ANDROID_NATIVE_RECIPE),
            build_android.native_library_output_root(
                build_android.FLUTTER_ANDROID_NATIVE_RECIPE
            ),
        )

    def test_transport_symbol_contracts_are_inverse(self) -> None:
        android = build_android.native_symbol_contract(
            build_android.ANDROID_NATIVE_RECIPE
        )
        flutter = build_android.native_symbol_contract(
            build_android.FLUTTER_ANDROID_NATIVE_RECIPE
        )

        self.assertEqual(android.required, frozenset({"JNI_OnLoad"}))
        self.assertEqual(android.forbidden, frozenset({"merman_get_native_api"}))
        self.assertEqual(flutter.required, frozenset({"merman_get_native_api"}))
        self.assertEqual(flutter.forbidden, frozenset({"JNI_OnLoad"}))

    def test_symbol_contract_failure_prevents_packaging(self) -> None:
        recipe = build_android.ANDROID_NATIVE_RECIPE
        target = "aarch64-linux-android"
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            artifact = (
                root
                / "target"
                / target
                / recipe.cargo_profile
                / "libmerman_android_jni.so"
            )
            artifact.parent.mkdir(parents=True)
            artifact.touch()
            destination = root / "jniLibs"
            with (
                mock.patch.object(build_android, "REPO_ROOT", root),
                mock.patch.object(
                    build_android,
                    "validate_android_native_recipe",
                ),
                mock.patch.object(
                    build_android,
                    "native_library_output_root",
                    return_value=destination,
                ),
                mock.patch.object(
                    build_android,
                    "clang_for_target",
                    return_value=root / "clang",
                ),
                mock.patch.object(
                    build_android,
                    "llvm_nm_for_ndk",
                    return_value=root / "llvm-nm",
                ),
                mock.patch.object(build_android, "run"),
                mock.patch.object(
                    build_android,
                    "read_defined_dynamic_symbols",
                    return_value={"JNI_OnLoad", "merman_get_native_api"},
                ),
                self.assertRaisesRegex(RuntimeError, "forbidden.*merman_get_native_api"),
            ):
                build_android.build_target(target, root / "ndk", recipe)

            self.assertFalse(
                (destination / "arm64-v8a" / "libmerman_android_jni.so").exists()
            )

    def test_native_build_arguments_are_fully_recipe_owned(self) -> None:
        target = "aarch64-linux-android"
        args = build_android.cargo_build_args(target)

        self.assertEqual(
            args[:4],
            ["cargo", "build", "--profile", "native-distribution"],
        )
        self.assertIn("--package", args)
        self.assertEqual(
            args[args.index("--package") + 1], build_android.ANDROID_NATIVE_RECIPE.package
        )
        self.assertIn("--lib", args)
        self.assertIn("--no-default-features", args)
        self.assertEqual(
            args[args.index("--features") + 1],
            build_android.ANDROID_NATIVE_RECIPE.feature_argument,
        )
        self.assertEqual(args[args.index("--target") + 1], target)
        self.assertEqual(
            args[args.index("--manifest-path") + 1],
            str(
                build_android.REPO_ROOT
                / build_android.ANDROID_NATIVE_RECIPE.manifest
            ),
        )

    def test_android_build_rejects_a_target_outside_the_recipe(self) -> None:
        with self.assertRaisesRegex(RuntimeError, "does not declare target"):
            build_android.cargo_build_args("i686-linux-android")

    def test_android_build_rejects_a_recipe_with_the_wrong_transport_package(self) -> None:
        for recipe, package in (
            (build_android.ANDROID_NATIVE_RECIPE, "merman-ffi"),
            (build_android.FLUTTER_ANDROID_NATIVE_RECIPE, "merman-android-jni"),
        ):
            with (
                self.subTest(profile=recipe.profile_id),
                self.assertRaisesRegex(RuntimeError, recipe.profile_id),
            ):
                build_android.validate_android_native_recipe(replace(recipe, package=package))

    def test_cargo_target_directory_reads_cargo_metadata_with_env(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
            custom_target = root / "custom-cargo-target"
            env = {"CARGO_TARGET_DIR": str(custom_target)}
            payload = json.dumps({"target_directory": str(custom_target)})

            with (
                mock.patch.object(build_android, "REPO_ROOT", root),
                mock.patch.object(
                    build_android.subprocess,
                    "check_output",
                    return_value=payload,
                ) as check_output,
            ):
                resolved = build_android.cargo_target_directory(env=env)

            self.assertEqual(resolved, custom_target)
            check_output.assert_called_once_with(
                ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
                cwd=root,
                env=env,
                text=True,
                encoding="utf-8",
            )

    def test_cargo_target_directory_respects_cargo_target_dir_env(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            custom_target = (Path(temp_dir) / "android-target").resolve()
            env = os.environ.copy()
            env["CARGO_TARGET_DIR"] = str(custom_target)

            resolved = build_android.cargo_target_directory(env=env)

            self.assertEqual(resolved.resolve(), custom_target)
            self.assertNotEqual(
                resolved.resolve(),
                (build_android.REPO_ROOT / "target").resolve(),
            )

    def test_cargo_target_directory_rejects_missing_or_non_object_metadata(self) -> None:
        for payload in ("{}", "[]", "null"):
            with (
                self.subTest(payload=payload),
                tempfile.TemporaryDirectory() as temp_dir,
            ):
                root = Path(temp_dir)
                (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
                with (
                    mock.patch.object(build_android, "REPO_ROOT", root),
                    mock.patch.object(
                        build_android.subprocess,
                        "check_output",
                        return_value=payload,
                    ),
                    self.assertRaisesRegex(RuntimeError, "target_directory"),
                ):
                    build_android.cargo_target_directory()

    def test_build_target_packages_artifact_from_resolved_target_directory(self) -> None:
        recipe = build_android.ANDROID_NATIVE_RECIPE
        target = "aarch64-linux-android"
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
            custom_target = root / "external-target"
            artifact = (
                custom_target
                / target
                / recipe.cargo_profile
                / "libmerman_android_jni.so"
            )
            artifact.parent.mkdir(parents=True)
            artifact.write_bytes(b"fake-elf")
            destination = root / "jniLibs"
            metadata_json = json.dumps({"target_directory": str(custom_target)})

            with (
                mock.patch.object(build_android, "REPO_ROOT", root),
                mock.patch.object(build_android, "validate_android_native_recipe"),
                mock.patch.object(
                    build_android,
                    "native_library_output_root",
                    return_value=destination,
                ),
                mock.patch.object(
                    build_android,
                    "clang_for_target",
                    return_value=root / "clang",
                ),
                mock.patch.object(
                    build_android,
                    "llvm_nm_for_ndk",
                    return_value=root / "llvm-nm",
                ),
                mock.patch.object(build_android, "run"),
                mock.patch.object(
                    build_android.subprocess,
                    "check_output",
                    return_value=metadata_json,
                ),
                mock.patch.object(
                    build_android,
                    "read_defined_dynamic_symbols",
                    return_value={"JNI_OnLoad"},
                ),
            ):
                build_android.build_target(target, root / "ndk", recipe)

            packaged = destination / "arm64-v8a" / "libmerman_android_jni.so"
            self.assertTrue(packaged.is_file())
            self.assertEqual(packaged.read_bytes(), b"fake-elf")
            self.assertFalse((root / "target").exists())


if __name__ == "__main__":
    unittest.main()
