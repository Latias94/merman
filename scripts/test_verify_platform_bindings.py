#!/usr/bin/env python3
"""Unit tests for platform binding verification helpers."""

from __future__ import annotations

import importlib.util
import hashlib
import io
import json
import tempfile
import unittest
from unittest import mock
import zipfile
from pathlib import Path

MODULE_PATH = Path(__file__).with_name("verify-platform-bindings.py")
SPEC = importlib.util.spec_from_file_location("verify_platform_bindings", MODULE_PATH)
assert SPEC is not None
verify_platform_bindings = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(verify_platform_bindings)

EXPECTED_ANDROID_NATIVE_LIBRARIES = [
    "jni/arm64-v8a/libmerman_android_jni.so",
    "jni/x86_64/libmerman_android_jni.so",
]
ANDROID_CONSUMER_RULES = (
    MODULE_PATH.parents[1] / "platforms" / "android" / "consumer-rules.pro"
)


class NativeSdkRecipeTests(unittest.TestCase):
    def test_flutter_package_uses_native_assets_without_legacy_plugins(self) -> None:
        root = verify_platform_bindings.FLUTTER_ROOT
        pubspec = (root / "pubspec.yaml").read_text(encoding="utf-8")
        hook = (root / "hook" / "build.dart").read_text(encoding="utf-8")

        self.assertIn("  code_assets:", pubspec)
        self.assertIn("  hooks:", pubspec)
        self.assertNotIn("plugin:", pubspec)
        self.assertIn("DynamicLoadingBundled", hook)
        self.assertIn("native/android", hook)
        self.assertIn("native/ios", hook)
        pubignore = (root / ".pubignore").read_text(encoding="utf-8")
        self.assertIn("/tool/", pubignore)
        for legacy_path in (
            "android/build.gradle",
            "ios/merman.podspec",
            "linux/CMakeLists.txt",
            "macos/merman.podspec",
            "windows/CMakeLists.txt",
        ):
            self.assertFalse((root / legacy_path).exists(), legacy_path)

    def test_flutter_sdk_policy_is_explicit(self) -> None:
        pubspec = (verify_platform_bindings.FLUTTER_ROOT / "pubspec.yaml").read_text(
            encoding="utf-8"
        )
        readme = (verify_platform_bindings.FLUTTER_ROOT / "README.md").read_text(
            encoding="utf-8"
        )
        workflows = (
            MODULE_PATH.parents[1] / ".github" / "workflows" / "ci.yml",
            MODULE_PATH.parents[1]
            / ".github"
            / "workflows"
            / "build-flutter.yml",
        )

        self.assertIn('sdk: ">=3.10.0 <4.0.0"', pubspec)
        self.assertNotIn("flutter:", pubspec)
        self.assertIn("Flutter 3.47.7 or newer", readme)
        for workflow in workflows:
            with self.subTest(workflow=workflow.name):
                self.assertIn(
                    'flutter-version: "3.47.9"',
                    workflow.read_text(encoding="utf-8"),
                )

    def test_flutter_format_contract_excludes_generator_owned_sources(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            handwritten = (
                root / "lib" / "merman.dart",
                root / "example" / "smoke.dart",
                root / "tool" / "native_abi_contract_test.dart",
                root / "hook" / "build.dart",
            )
            generated = (
                root / "lib" / "src" / "generated" / "binding_contract.dart",
                root / "lib" / "src" / "generated" / "native_abi.dart",
            )
            for path in (*handwritten, *generated):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("void main() {}\n", encoding="utf-8")

            paths = verify_platform_bindings.flutter_format_paths(root)

        self.assertEqual(
            paths,
            [
                "lib/merman.dart",
                "example/smoke.dart",
                "tool/native_abi_contract_test.dart",
                "hook/build.dart",
            ],
        )
        self.assertTrue(all("/generated/" not in path for path in paths))

    def test_android_transport_checks_use_each_exact_descriptor_recipe(self) -> None:
        target = "aarch64-linux-android"
        for recipe in (
            verify_platform_bindings.ANDROID_NATIVE_RECIPE,
            verify_platform_bindings.FLUTTER_ANDROID_NATIVE_RECIPE,
        ):
            with self.subTest(profile=recipe.profile_id):
                args = verify_platform_bindings.cargo_android_clippy_args(
                    recipe,
                    target,
                )
                self.assertEqual(args[:3], ["cargo", "clippy", "--locked"])
                self.assertIn("--no-deps", args)
                self.assertEqual(args[args.index("--package") + 1], recipe.package)
                self.assertEqual(
                    args[args.index("--manifest-path") + 1],
                    str(MODULE_PATH.parents[1] / recipe.manifest),
                )
                self.assertEqual(
                    args[args.index("--features") + 1],
                    recipe.feature_argument,
                )
                self.assertEqual(args[args.index("--target") + 1], target)

    def test_android_transport_checks_reject_non_descriptor_target(self) -> None:
        with self.assertRaisesRegex(RuntimeError, "does not declare Android target"):
            verify_platform_bindings.cargo_android_clippy_args(
                verify_platform_bindings.ANDROID_NATIVE_RECIPE,
                "armv7-linux-androideabi",
            )

    def test_explicit_ndk_path_is_forwarded_to_android_slice_builds(self) -> None:
        with (
            mock.patch.object(
                verify_platform_bindings,
                "android_jni_libs_ready",
                return_value=False,
            ),
            mock.patch.object(verify_platform_bindings, "run") as run,
        ):
            verify_platform_bindings.ensure_android_native_slices("/opt/android-ndk")

        command = run.call_args.args[0]
        self.assertEqual(
            command[command.index("--ndk-home") + 1],
            str(Path("/opt/android-ndk").resolve()),
        )

    def test_instrumentation_gate_builds_slices_then_runs_connected_tests(self) -> None:
        with (
            mock.patch.object(
                verify_platform_bindings,
                "ensure_android_native_slices",
            ) as ensure_slices,
            mock.patch.object(
                verify_platform_bindings,
                "resolve_gradle_command",
                return_value="gradle",
            ),
            mock.patch.object(verify_platform_bindings, "run") as run,
        ):
            verify_platform_bindings.run_android_instrumentation_smoke(
                None,
                "/opt/android-ndk",
            )

        ensure_slices.assert_called_once_with("/opt/android-ndk")
        run.assert_called_once_with(
            [
                "gradle",
                "-p",
                str(verify_platform_bindings.ANDROID_ROOT),
                "connectedAndroidTest",
                "--stacktrace",
            ]
        )

    def test_android_targets_subset_forwards_only_selected_slices_and_rejects_unknown(self) -> None:
        with (
            mock.patch.object(
                verify_platform_bindings,
                "android_jni_libs_ready",
                return_value=False,
            ),
            mock.patch.object(verify_platform_bindings, "run") as run,
        ):
            verify_platform_bindings.ensure_android_native_slices(
                "/opt/android-ndk",
                ["x86_64-linux-android"],
            )

        command = run.call_args.args[0]
        targets_index = command.index("--targets")
        self.assertEqual(command[targets_index + 1 :], ["x86_64-linux-android"])

        with (
            mock.patch.object(
                verify_platform_bindings,
                "ensure_android_native_slices",
            ) as ensure_slices,
            mock.patch.object(
                verify_platform_bindings,
                "resolve_gradle_command",
                return_value="gradle",
            ),
            mock.patch.object(verify_platform_bindings, "run"),
        ):
            verify_platform_bindings.run_android_instrumentation_smoke(
                None,
                "/opt/android-ndk",
                ["x86_64-linux-android"],
            )

        ensure_slices.assert_called_once_with("/opt/android-ndk", ["x86_64-linux-android"])

        with self.assertRaisesRegex(RuntimeError, "does not declare Android target"):
            verify_platform_bindings.resolve_android_targets(["armv7-linux-androideabi"])


class GeneratedBindingFreshnessTests(unittest.TestCase):
    def test_flutter_binding_must_be_tracked_before_freshness_comparison(
        self,
    ) -> None:
        generated = (
            MODULE_PATH.parents[1]
            / "platforms"
            / "flutter"
            / "lib"
            / "src"
            / "generated"
            / "native_abi.dart"
        )
        with mock.patch.object(verify_platform_bindings, "run") as run:
            verify_platform_bindings.verify_tracked_generated_file(generated)

        relative = "platforms/flutter/lib/src/generated/native_abi.dart"
        self.assertEqual(
            [call.args[0] for call in run.call_args_list],
            [
                ["git", "ls-files", "--error-unmatch", "--", relative],
                ["git", "diff", "--exit-code", "--", relative],
            ],
        )


class AndroidAarVerificationTests(unittest.TestCase):
    def setUp(self) -> None:
        symbol_reader = mock.patch.object(
            verify_platform_bindings,
            "android_library_symbols",
            return_value={"JNI_OnLoad"},
        )
        symbol_reader.start()
        self.addCleanup(symbol_reader.stop)
        class_api_reader = mock.patch.object(
            verify_platform_bindings,
            "android_class_api",
            create=True,
            return_value=(
                "public final io.merman.MermanIconPackSet getIconPackSet();\n"
                "public final io.merman.MermanTextMeasurer getTextMeasurer();\n"
            ),
        )
        class_api_reader.start()
        self.addCleanup(class_api_reader.stop)

    def test_ndk_symbol_tool_can_be_resolved_from_environment(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            ndk = Path(temp_dir)
            executable = (
                "llvm-nm.exe"
                if verify_platform_bindings.os.name == "nt"
                else "llvm-nm"
            )
            tool = (
                ndk
                / "toolchains"
                / "llvm"
                / "prebuilt"
                / "test-host"
                / "bin"
                / executable
            )
            tool.parent.mkdir(parents=True)
            tool.touch()
            with mock.patch.dict(
                verify_platform_bindings.os.environ,
                {"ANDROID_NDK_HOME": str(ndk)},
                clear=True,
            ):
                self.assertEqual(
                    verify_platform_bindings.resolve_android_llvm_nm(),
                    tool.resolve(),
                )

    def test_android_native_library_manifest_covers_published_abis(self) -> None:
        self.assertEqual(
            verify_platform_bindings.ANDROID_NATIVE_LIBRARIES,
            EXPECTED_ANDROID_NATIVE_LIBRARIES,
        )

    def test_android_aar_contains_packaging_sentinels(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            aar_path = Path(temp_dir) / "merman-android-release.aar"
            write_aar(
                aar_path,
                verify_platform_bindings.ANDROID_PACKAGING_SENTINEL_CLASSES,
            )

            verify_platform_bindings.assert_android_aar_contract(aar_path)

    def test_android_aar_reports_missing_packaging_sentinel(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            aar_path = Path(temp_dir) / "merman-android-release.aar"
            sentinels = verify_platform_bindings.ANDROID_PACKAGING_SENTINEL_CLASSES
            for missing in sentinels:
                classes = [
                    class_name
                    for class_name in sentinels
                    if class_name != missing
                ]
                write_aar(aar_path, classes)

                with self.subTest(missing=missing), self.assertRaisesRegex(
                    RuntimeError,
                    missing,
                ):
                    verify_platform_bindings.assert_android_aar_contract(aar_path)

    def test_android_aar_rejects_removed_packaging_class(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            aar_path = Path(temp_dir) / "merman-android-release.aar"
            classes = [
                *verify_platform_bindings.ANDROID_PACKAGING_SENTINEL_CLASSES,
                *verify_platform_bindings.ANDROID_FORBIDDEN_PACKAGING_CLASSES,
            ]
            write_aar(aar_path, classes)

            with self.assertRaisesRegex(RuntimeError, "MermanIconRegistry.class"):
                verify_platform_bindings.assert_android_aar_contract(aar_path)

    def test_android_aar_requires_icon_pack_set_getter(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            aar_path = Path(temp_dir) / "merman-android-release.aar"
            write_aar(
                aar_path,
                verify_platform_bindings.ANDROID_PACKAGING_SENTINEL_CLASSES,
            )
            with (
                mock.patch.object(
                    verify_platform_bindings,
                    "android_class_api",
                    return_value="public final io.merman.MermanTextMeasurer getTextMeasurer();\n",
                ),
                self.assertRaisesRegex(RuntimeError, "getIconPackSet"),
            ):
                verify_platform_bindings.assert_android_aar_contract(aar_path)

    def test_android_aar_rejects_removed_icon_registry_getter(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            aar_path = Path(temp_dir) / "merman-android-release.aar"
            write_aar(
                aar_path,
                verify_platform_bindings.ANDROID_PACKAGING_SENTINEL_CLASSES,
            )
            with (
                mock.patch.object(
                    verify_platform_bindings,
                    "android_class_api",
                    return_value=(
                        "public final io.merman.MermanIconPackSet getIconPackSet();\n"
                        "public final io.merman.MermanIconRegistry getIconRegistry();\n"
                    ),
                ),
                self.assertRaisesRegex(RuntimeError, "getIconRegistry"),
            ):
                verify_platform_bindings.assert_android_aar_contract(aar_path)

    def test_android_aar_reports_missing_projected_resource(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            aar_path = Path(temp_dir) / "merman-android-release.aar"
            resources = [
                name
                for name in verify_platform_bindings.android_expected_resource_entries()
                if name != "META-INF/LICENSE"
            ]
            write_aar(
                aar_path,
                verify_platform_bindings.ANDROID_PACKAGING_SENTINEL_CLASSES,
                resource_names=resources,
            )

            with self.assertRaisesRegex(RuntimeError, "META-INF/LICENSE"):
                verify_platform_bindings.assert_android_aar_contract(aar_path)

    def test_android_aar_reports_missing_native_library(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            aar_path = Path(temp_dir) / "merman-android-release.aar"
            native_libraries = [
                name
                for name in EXPECTED_ANDROID_NATIVE_LIBRARIES
                if name != "jni/x86_64/libmerman_android_jni.so"
            ]
            write_aar(
                aar_path,
                verify_platform_bindings.ANDROID_PACKAGING_SENTINEL_CLASSES,
                native_libraries=native_libraries,
            )

            with self.assertRaisesRegex(
                RuntimeError,
                "jni/x86_64/libmerman_android_jni.so",
            ):
                verify_platform_bindings.assert_android_aar_contract(aar_path)

    def test_android_aar_rejects_c_abi_export_in_jni_library(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            aar_path = Path(temp_dir) / "merman-android-release.aar"
            write_aar(
                aar_path,
                verify_platform_bindings.ANDROID_PACKAGING_SENTINEL_CLASSES,
            )

            with (
                mock.patch.object(
                    verify_platform_bindings,
                    "android_library_symbols",
                    return_value={"JNI_OnLoad", "merman_get_native_api"},
                ),
                self.assertRaisesRegex(RuntimeError, "forbidden.*merman_get_native_api"),
            ):
                verify_platform_bindings.assert_android_aar_contract(aar_path)

    def test_android_aar_rejects_an_extra_c_abi_transport_library(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            aar_path = Path(temp_dir) / "merman-android-release.aar"
            write_aar(
                aar_path,
                verify_platform_bindings.ANDROID_PACKAGING_SENTINEL_CLASSES,
                native_libraries=[
                    *EXPECTED_ANDROID_NATIVE_LIBRARIES,
                    "jni/arm64-v8a/libmerman_ffi.so",
                ],
            )

            with self.assertRaisesRegex(
                RuntimeError,
                "unexpected Merman native libraries.*libmerman_ffi.so",
            ):
                verify_platform_bindings.assert_android_aar_contract(aar_path)


class AndroidConsumerRulesTests(unittest.TestCase):
    def test_jni_registration_and_result_construction_classes_are_kept(self) -> None:
        rules = ANDROID_CONSUMER_RULES.read_text(encoding="utf-8")

        for class_name in (
            "io.merman.Merman",
            "io.merman.MermanEngine",
            "io.merman.MermanOperationResult",
        ):
            with self.subTest(class_name=class_name):
                self.assertIn(f"-keep class {class_name} {{ *; }}", rules)

    def test_jni_host_text_measurement_reflection_members_are_kept(self) -> None:
        rules = ANDROID_CONSUMER_RULES.read_text(encoding="utf-8")

        self.assertIn("-keep class io.merman.MermanJniStrings {", rules)
        self.assertIn(
            "-keep interface io.merman.MermanTextMeasurer {",
            rules,
        )
        self.assertIn(
            "io.merman.MermanTextMeasureResult measure(io.merman.MermanTextMeasureRequest);",
            rules,
        )
        self.assertIn(
            "-keepclassmembers class * implements io.merman.MermanTextMeasurer {",
            rules,
        )
        self.assertIn(
            "-keep class io.merman.MermanTextMeasureRequest {",
            rules,
        )
        self.assertIn(
            "<init>(java.lang.String,java.lang.String,double,java.lang.String,java.lang.String,java.lang.Double,double,double,double,int,int,int,int,int);",
            rules,
        )
        self.assertIn(
            "-keep class io.merman.MermanTextMeasureResult {",
            rules,
        )

        expected_fields = {
            "resultKind": "int",
            "width": "double",
            "height": "double",
            "length": "double",
            "lineCount": "long",
            "bboxLeft": "double",
            "bboxRight": "double",
            "rawWidth": "double",
            "hasRawWidth": "boolean",
        }
        for field, field_type in expected_fields.items():
            with self.subTest(field=field):
                self.assertIn(f"    {field_type} {field};", rules)


class AndroidMavenPublicationTests(unittest.TestCase):
    def setUp(self) -> None:
        symbol_reader = mock.patch.object(
            verify_platform_bindings,
            "android_library_symbols",
            return_value={"JNI_OnLoad"},
        )
        symbol_reader.start()
        self.addCleanup(symbol_reader.stop)
        class_api_reader = mock.patch.object(
            verify_platform_bindings,
            "android_class_api",
            create=True,
            return_value=(
                "public final io.merman.MermanIconPackSet getIconPackSet();\n"
                "public final io.merman.MermanTextMeasurer getTextMeasurer();\n"
            ),
        )
        class_api_reader.start()
        self.addCleanup(class_api_reader.stop)

    def test_android_maven_publication_contains_complete_release_contract(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            module_root = Path(temp_dir) / "merman-android"
            version_dir = write_android_maven_publication(module_root)

            self.assertEqual(
                verify_platform_bindings.assert_android_maven_publication(module_root),
                version_dir,
            )

    def test_selected_version_and_verified_group_are_explicit(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            module_root = Path(temp_dir) / "org" / "example" / "merman-android"
            write_android_maven_publication(module_root, "0.9.1", group_id="org.example")
            selected = write_android_maven_publication(
                module_root, "0.9.3", group_id="org.example",
            )
            self.assertEqual(
                verify_platform_bindings.assert_android_maven_publication(
                    module_root, group_id="org.example", version="0.9.3",
                ),
                selected,
            )
            with self.assertRaisesRegex(RuntimeError, "not found"):
                verify_platform_bindings.assert_android_maven_publication(
                    module_root, group_id="org.example", version="0.9.4",
                )
            with self.assertRaisesRegex(RuntimeError, "groupId mismatch"):
                verify_platform_bindings.assert_android_maven_publication(
                    module_root, group_id="net.example", version="0.9.3",
                )

    def test_android_maven_publication_rejects_missing_pom_metadata(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            module_root = Path(temp_dir) / "merman-android"
            version_dir = write_android_maven_publication(module_root)
            pom_path = next(version_dir.glob("*.pom"))
            pom_path.write_text(
                pom_path.read_text(encoding="utf-8").replace(
                    "<scm>", "<removed-scm>", 1
                ).replace("</scm>", "</removed-scm>", 1),
                encoding="utf-8",
            )
            write_sha256(pom_path)

            with self.assertRaisesRegex(RuntimeError, "missing project/scm"):
                verify_platform_bindings.assert_android_maven_publication(module_root)

    def test_android_maven_publication_rejects_invalid_checksum(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            module_root = Path(temp_dir) / "merman-android"
            version_dir = write_android_maven_publication(module_root)
            aar_path = next(version_dir.glob("*.aar"))
            aar_path.with_name(f"{aar_path.name}.sha256").write_text(
                "0" * 64,
                encoding="ascii",
            )

            with self.assertRaisesRegex(RuntimeError, "SHA-256 mismatch"):
                verify_platform_bindings.assert_android_maven_publication(module_root)

    def test_android_maven_publication_requires_javadoc_variant(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            module_root = Path(temp_dir) / "merman-android"
            version_dir = write_android_maven_publication(module_root)
            module_path = next(version_dir.glob("*.module"))
            module = json.loads(module_path.read_text(encoding="utf-8"))
            module["variants"] = [
                variant
                for variant in module["variants"]
                if variant["attributes"].get("org.gradle.docstype") != "javadoc"
            ]
            module_path.write_text(json.dumps(module), encoding="utf-8")
            write_sha256(module_path)

            with self.assertRaisesRegex(RuntimeError, "documentation variants: javadoc"):
                verify_platform_bindings.assert_android_maven_publication(module_root)

    def test_android_maven_publication_rejects_removed_javadoc_entry(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            module_root = Path(temp_dir) / "merman-android"
            version_dir = write_android_maven_publication(module_root)
            javadoc_jar = next(version_dir.glob("*-javadoc.jar"))
            with zipfile.ZipFile(javadoc_jar, "a") as archive:
                archive.writestr(
                    "merman-android/io.merman/-merman-icon-registry/index.html",
                    b"",
                )

            with self.assertRaisesRegex(RuntimeError, "removed.*merman-icon-registry"):
                verify_platform_bindings._assert_android_javadoc_jar(javadoc_jar)

    def test_android_maven_publication_rejects_removed_service_property(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            module_root = Path(temp_dir) / "merman-android"
            version_dir = write_android_maven_publication(module_root)
            javadoc_jar = next(version_dir.glob("*-javadoc.jar"))
            with zipfile.ZipFile(javadoc_jar, "a") as archive:
                archive.writestr(
                    "merman-android/io.merman/-merman-engine-services/icon-registry.html",
                    b"",
                )

            with self.assertRaisesRegex(RuntimeError, "removed.*icon-registry"):
                verify_platform_bindings._assert_android_javadoc_jar(javadoc_jar)


def write_aar(
    aar_path: Path,
    class_names: list[str],
    *,
    resource_names: list[str] | None = None,
    native_libraries: list[str] | None = None,
) -> None:
    if resource_names is None:
        resource_names = verify_platform_bindings.android_expected_resource_entries()
    if native_libraries is None:
        native_libraries = EXPECTED_ANDROID_NATIVE_LIBRARIES

    classes_jar = io.BytesIO()
    with zipfile.ZipFile(classes_jar, "w") as jar:
        for class_name in class_names:
            jar.writestr(class_name, b"")
        for resource_name in resource_names:
            jar.writestr(resource_name, b"")

    with zipfile.ZipFile(aar_path, "w") as aar:
        aar.writestr("classes.jar", classes_jar.getvalue())
        for native_library in native_libraries:
            aar.writestr(native_library, b"")


def write_android_maven_publication(
    module_root: Path,
    version: str = "0.8.0-alpha.3",
    *,
    group_id: str = "io.merman",
) -> Path:
    version_dir = module_root / version
    version_dir.mkdir(parents=True)
    base_name = f"merman-android-{version}"
    pom_path = version_dir / f"{base_name}.pom"
    aar_path = version_dir / f"{base_name}.aar"
    source_jar = version_dir / f"{base_name}-sources.jar"
    javadoc_jar = version_dir / f"{base_name}-javadoc.jar"
    module_path = version_dir / f"{base_name}.module"

    pom_path.write_text(
        f"""<?xml version="1.0" encoding="UTF-8"?>
<project xmlns="http://maven.apache.org/POM/4.0.0">
  <modelVersion>4.0.0</modelVersion>
  <groupId>{group_id}</groupId>
  <artifactId>merman-android</artifactId>
  <version>{version}</version>
  <packaging>aar</packaging>
  <name>merman-android</name>
  <description>Android JNI bindings for merman headless Mermaid rendering.</description>
  <url>https://github.com/Latias94/merman</url>
  <licenses>
    <license><name>MIT License</name><url>https://opensource.org/license/mit</url><distribution>repo</distribution></license>
    <license><name>Apache License, Version 2.0</name><url>https://www.apache.org/licenses/LICENSE-2.0</url><distribution>repo</distribution></license>
  </licenses>
  <developers>
    <developer><id>frankorz</id><name>Mingzhen Zhuang</name><email>superfrankie621@gmail.com</email></developer>
  </developers>
  <scm>
    <connection>scm:git:https://github.com/Latias94/merman.git</connection>
    <developerConnection>scm:git:ssh://git@github.com/Latias94/merman.git</developerConnection>
    <url>https://github.com/Latias94/merman</url>
  </scm>
  <dependencies>
    <dependency><groupId>org.jetbrains.kotlin</groupId><artifactId>kotlin-stdlib</artifactId><version>2.2.10</version><scope>compile</scope></dependency>
  </dependencies>
</project>
""",
        encoding="utf-8",
    )
    write_aar(
        aar_path,
        verify_platform_bindings.ANDROID_PACKAGING_SENTINEL_CLASSES,
    )

    kotlin_root = MODULE_PATH.parents[1] / "platforms" / "android" / "src" / "main" / "kotlin"
    with zipfile.ZipFile(source_jar, "w") as archive:
        for source_path in sorted(kotlin_root.rglob("*.kt")):
            archive.writestr(source_path.relative_to(kotlin_root).as_posix(), b"")

    with zipfile.ZipFile(javadoc_jar, "w") as archive:
        for entry in [
            "index.html",
            "merman-android/package-list",
            "merman-android/io.merman/index.html",
            "merman-android/io.merman/-merman/index.html",
            "merman-android/io.merman/-merman-engine/index.html",
            "merman-android/io.merman/-merman-engine-services/index.html",
            "merman-android/io.merman/-merman-engine-services/icon-pack-set.html",
            "merman-android/io.merman/-merman-icon-pack/index.html",
            "merman-android/io.merman/-merman-icon-pack-set/index.html",
            "merman-android/io.merman/-merman-operation-metadata/index.html",
            "merman-android/io.merman/-merman-operation-result/index.html",
            "merman-android/io.merman/-merman-output-plan/index.html",
            "merman-android/io.merman/-merman-raster-output-plan/index.html",
            "merman-android/io.merman/-merman-pdf-filter-images-output-plan/index.html",
            "merman-android/io.merman/-merman-unknown-output-plan/index.html",
        ]:
            archive.writestr(entry, b"")

    def variant_file(path: Path) -> dict[str, object]:
        return {
            "name": path.name,
            "url": path.name,
            "size": path.stat().st_size,
            "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
        }

    module = {
        "formatVersion": "1.1",
        "component": {
            "group": group_id,
            "module": "merman-android",
            "version": version,
        },
        "variants": [
            {
                "name": "releaseApi",
                "attributes": {"org.gradle.libraryelements": "aar"},
                "files": [variant_file(aar_path)],
            },
            {
                "name": "releaseSources",
                "attributes": {"org.gradle.docstype": "sources"},
                "files": [variant_file(source_jar)],
            },
            {
                "name": "releaseJavadoc",
                "attributes": {"org.gradle.docstype": "javadoc"},
                "files": [variant_file(javadoc_jar)],
            },
        ],
    }
    module_path.write_text(json.dumps(module), encoding="utf-8")
    for artifact in [pom_path, module_path, aar_path, source_jar, javadoc_jar]:
        write_sha256(artifact)
    return version_dir


def write_sha256(path: Path) -> None:
    path.with_name(f"{path.name}.sha256").write_text(
        hashlib.sha256(path.read_bytes()).hexdigest(),
        encoding="ascii",
    )


if __name__ == "__main__":
    unittest.main()
