"""Contracts for the archive-only renderer fork compatibility check."""

from __future__ import annotations

import io
import json
from pathlib import Path
import subprocess
import tarfile
import tempfile
import tomllib
import unittest

from scripts import renderer_fork_consumer as consumer


REGISTRY_VERSIONS = {
    "merman-krilla": "0.9.0",
    "merman-krilla-svg": "0.9.0",
    "merman-resvg": "0.51.0",
    "merman-usvg": "0.51.0",
}


def resolution(candidate: consumer.PackageSpec, path: Path) -> dict:
    versions = REGISTRY_VERSIONS | {candidate.name: candidate.version}
    packages = [
        {"id": name, "name": name, "version": version,
         "source": None if name == candidate.name else consumer.CRATES_IO_SOURCE,
         "manifest_path": str(path / "Cargo.toml") if name == candidate.name else "unused"}
        for name, version in versions.items()
    ]
    return {"packages": packages, "resolve": {"nodes": [{"id": package["id"]} for package in packages]}}


class RendererForkConsumerTests(unittest.TestCase):
    def test_each_candidate_archive_is_the_only_patch_in_a_fresh_consumer(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "stable"\n', encoding="utf-8")
            candidate_versions = REGISTRY_VERSIONS | {"merman-usvg": "0.51.1"}
            for candidate, version in candidate_versions.items():
                with self.subTest(candidate=candidate):
                    archive = root / f"{candidate}-{version}.crate"
                    cargo_toml = f'[package]\nname = "{candidate}"\nversion = "{version}"\n'.encode()
                    with tarfile.open(archive, "w:gz") as package:
                        member = tarfile.TarInfo(f"{archive.stem}/Cargo.toml")
                        member.size = len(cargo_toml)
                        package.addfile(member, io.BytesIO(cargo_toml))
                    calls = []

                    def run(command, *, cwd, env):
                        calls.append(command)
                        self.assertEqual(Path(env["CARGO_TARGET_DIR"]), (root / "target").resolve())
                        self.assertEqual(env["RUSTUP_TOOLCHAIN"], "stable")
                        self.assertEqual((cwd / "src/main.rs").read_text(encoding="utf-8"), consumer.CONSUMER)
                        manifest = tomllib.loads((cwd / "Cargo.toml").read_text(encoding="utf-8"))
                        patches = manifest["patch"]["crates-io"]
                        self.assertEqual(set(patches), {candidate})
                        self.assertEqual(
                            {dep["package"]: dep["version"] for dep in manifest["dependencies"].values()},
                            {name: f"^{floor}" for name, floor in REGISTRY_VERSIONS.items()}
                            | {candidate: f"={version}"},
                        )
                        unpacked = Path(patches[candidate]["path"])
                        self.assertEqual((unpacked / "Cargo.toml").read_bytes(), cargo_toml)
                        lock = cwd / "Cargo.lock"
                        if command[1] == "metadata":
                            self.assertFalse(lock.exists())
                            lock.write_text("fresh lock", encoding="utf-8")
                        else:
                            self.assertEqual(lock.read_text(encoding="utf-8"), "fresh lock")
                        return subprocess.CompletedProcess(
                            command, 0,
                            json.dumps(resolution(consumer.PackageSpec(candidate, version), unpacked)), "",
                        )

                    consumer.verify(
                        archive, candidate=candidate, version=version, repo_root=root,
                        target_directory=root / "target", run_check=run,
                    )
                    self.assertEqual(calls, [
                        ["cargo", "metadata", "--format-version", "1"], ["cargo", "check", "--locked"]
                    ])

    def test_resolution_rejects_duplicate_forks_and_wrong_sources(self) -> None:
        candidate, sibling = "merman-usvg", "merman-resvg"
        spec = consumer.PackageSpec(candidate, "0.51.1")
        path = Path(__file__).resolve().parent
        for name, change in (
            (candidate, {"manifest_path": str(path / "elsewhere/Cargo.toml")}),
            (candidate, {"source": consumer.CRATES_IO_SOURCE}),
            (candidate, {"version": "0.51.0"}),
            (sibling, {"source": None}),
        ):
            with self.subTest(name=name, change=change):
                metadata = resolution(spec, path)
                next(package for package in metadata["packages"] if package["name"] == name).update(change)
                with self.assertRaisesRegex(consumer.RegistryDependentError, f"expected exactly one {name}"):
                    consumer._verify_resolution(metadata, spec, path)
        for name in (candidate, sibling):
            with self.subTest(duplicate=name):
                metadata = resolution(spec, path)
                metadata["packages"].append({
                    "id": "second", "name": name, "version": "0.51.2", "source": consumer.CRATES_IO_SOURCE
                })
                metadata["resolve"]["nodes"].append({"id": "second"})
                with self.assertRaisesRegex(consumer.RegistryDependentError, f"expected exactly one {name}"):
                    consumer._verify_resolution(metadata, spec, path)

    def test_published_candidate_is_exact_and_all_forks_are_registry_sourced(self) -> None:
        spec = consumer.PackageSpec("merman-usvg", "0.51.1")
        manifest = tomllib.loads(consumer._manifest(spec, None))
        self.assertNotIn("patch", manifest)
        self.assertEqual(manifest["dependencies"]["usvg"]["version"], "=0.51.1")
        metadata = resolution(spec, Path.cwd())
        selected = next(p for p in metadata["packages"] if p["name"] == spec.name)
        with self.assertRaisesRegex(consumer.RegistryDependentError, spec.name):
            consumer._verify_resolution(metadata, spec, None)
        selected["source"] = consumer.CRATES_IO_SOURCE
        self.assertEqual(consumer._verify_resolution(metadata, spec, None)[spec.name], spec.version)
        selected["version"] = "0.51.0"
        with self.assertRaisesRegex(consumer.RegistryDependentError, spec.name):
            consumer._verify_resolution(metadata, spec, None)

    def test_unpublished_group_siblings_are_staged_and_verified_until_published(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "stable"\n', encoding="utf-8")
            (root / "Cargo.toml").write_text(
                '[workspace.dependencies]\n'
                'usvg = { package = "merman-usvg", path = "vendor/usvg", version = "0.51.0", default-features = false }\n'
                'resvg = { package = "merman-resvg", path = "vendor/resvg", version = "0.51.0", default-features = false }\n'
                'krilla = { package = "merman-krilla", path = "vendor/krilla", version = "0.9.0", default-features = false }\n',
                encoding="utf-8",
            )
            for name, rel_path in consumer.FORK_WORKSPACE_PATHS.items():
                manifest_dir = root / rel_path
                manifest_dir.mkdir(parents=True)
                extra_deps = ""
                if name == "merman-krilla-svg":
                    extra_deps = (
                        "\n[dependencies]\n"
                        'krilla = { workspace = true, features = ["raster-images"] }\n'
                        'usvg = { workspace = true, features = ["svgz"] }\n'
                    )
                (manifest_dir / "Cargo.toml").write_text(
                    f'[package]\nname = "{name}"\nversion = "{REGISTRY_VERSIONS[name]}"\n{extra_deps}',
                    encoding="utf-8",
                )
            published = {"merman-usvg"}
            candidate = "merman-resvg"
            version = "0.51.0"
            archive = root / f"{candidate}-{version}.crate"
            cargo_toml = f'[package]\nname = "{candidate}"\nversion = "{version}"\n'.encode()
            with tarfile.open(archive, "w:gz") as package:
                member = tarfile.TarInfo(f"{archive.stem}/Cargo.toml")
                member.size = len(cargo_toml)
                package.addfile(member, io.BytesIO(cargo_toml))

            def run(command, *, cwd, env):
                manifest = tomllib.loads((cwd / "Cargo.toml").read_text(encoding="utf-8"))
                patches = manifest["patch"]["crates-io"]
                self.assertEqual(set(patches), {"merman-resvg", "merman-krilla", "merman-krilla-svg"})
                staged_ksvg = tomllib.loads(
                    (Path(patches["merman-krilla-svg"]["path"]) / "Cargo.toml").read_text(encoding="utf-8")
                )
                self.assertNotIn("path", staged_ksvg["dependencies"]["krilla"])
                self.assertEqual(staged_ksvg["dependencies"]["krilla"]["package"], "merman-krilla")
                self.assertEqual(staged_ksvg["dependencies"]["krilla"]["features"], ["raster-images"])
                self.assertFalse(staged_ksvg["dependencies"]["krilla"]["default-features"])
                if command[1] == "metadata":
                    packages = []
                    for name, ver in REGISTRY_VERSIONS.items():
                        if name in patches:
                            packages.append({
                                "id": name,
                                "name": name,
                                "version": ver,
                                "source": None,
                                "manifest_path": str(Path(patches[name]["path"]) / "Cargo.toml"),
                            })
                        else:
                            packages.append({
                                "id": name,
                                "name": name,
                                "version": ver,
                                "source": consumer.CRATES_IO_SOURCE,
                                "manifest_path": "unused",
                            })
                    return subprocess.CompletedProcess(
                        command,
                        0,
                        json.dumps({
                            "packages": packages,
                            "resolve": {"nodes": [{"id": p["id"]} for p in packages]},
                        }),
                        "",
                    )
                return subprocess.CompletedProcess(command, 0, "", "")

            consumer.verify(
                archive,
                candidate=candidate,
                version=version,
                repo_root=root,
                target_directory=root / "target",
                run_check=run,
                sibling_published=lambda name, _req: name in published,
            )

    def test_matches_caret_requirement_for_zero_minor_and_stable_series(self) -> None:
        self.assertTrue(consumer._matches_caret_requirement("0.51.0", "^0.51.0"))
        self.assertTrue(consumer._matches_caret_requirement("0.51.4", "^0.51.0"))
        self.assertFalse(consumer._matches_caret_requirement("0.50.4", "^0.51.0"))
        self.assertFalse(consumer._matches_caret_requirement("0.52.0", "^0.51.0"))
        self.assertFalse(consumer._matches_caret_requirement("0.51.0-alpha.1", "^0.51.0"))
        self.assertTrue(consumer._matches_caret_requirement("0.9.0", "^0.9.0"))
        self.assertFalse(consumer._matches_caret_requirement("0.8.5", "^0.9.0"))
