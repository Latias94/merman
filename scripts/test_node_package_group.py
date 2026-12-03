#!/usr/bin/env python3

from __future__ import annotations

import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import textwrap
import unittest
import urllib.error
from pathlib import Path
from unittest import mock

from scripts import node_package_group
from scripts.npm_package_group import (
    DryRunNpmClient,
    NpmCli,
    PackageGroupError,
    npm_executable,
    reconcile_group,
)


ROOT = Path(__file__).resolve().parents[1]
DESCRIPTOR = ROOT / "platforms" / "node" / "package-surfaces.json"


class NodeBootstrapBoundaryTests(unittest.TestCase):
    def run_check(self, response: object) -> tuple[BaseException | None, str]:
        workflow = (ROOT / ".github/workflows/release-node.yml").read_text()
        step = workflow.split("- name: Check npm package-name bootstrap before any group upload\n", 1)[1].split("\n      - name:", 1)[0]
        script = textwrap.dedent(step.split("        run: |\n", 1)[1])
        code = script.split("python3 - <<'PY'\n", 1)[1].rsplit("\nPY", 1)[0]
        manifest = json.dumps({"packages": [{"name": "@test/native"}]})
        with tempfile.TemporaryDirectory() as temporary:
            summary = Path(temporary) / "summary"
            with mock.patch.object(Path, "read_text", return_value=manifest), mock.patch.dict(
                os.environ, {"GITHUB_STEP_SUMMARY": str(summary)},
            ), mock.patch("urllib.request.urlopen") as lookup:
                if isinstance(response, BaseException):
                    lookup.side_effect = response
                else:
                    lookup.return_value = io.StringIO(json.dumps(response))
                failure = None
                try:
                    exec(compile(code, "node-bootstrap-check", "exec"), {})
                except (SystemExit, ValueError, urllib.error.HTTPError) as error:
                    failure = error
            return failure, summary.read_text() if summary.exists() else ""

    def test_existing_project_can_proceed_without_a_matching_release_version(self) -> None:
        failure, summary = self.run_check({"name": "@test/native", "versions": {"0.1.0": {}}})
        self.assertIsNone(failure)
        self.assertEqual(summary, "")

    def test_new_name_stops_before_upload_with_exact_artifact_handoff(self) -> None:
        failure, summary = self.run_check(urllib.error.HTTPError("registry", 404, "missing", {}, None))
        self.assertIsInstance(failure, SystemExit)
        self.assertIn("@test/native", summary)
        self.assertIn("No group upload was attempted", summary)
        self.assertIn("this run's exact", summary)
        workflow = (ROOT / ".github/workflows/release-node.yml").read_text()
        self.assertLess(workflow.index("Check npm package-name bootstrap"), workflow.index("- name: Publish npm package group\n"))

    def test_registry_failure_and_invalid_project_do_not_authorize_upload(self) -> None:
        for response in (
            urllib.error.HTTPError("registry", 503, "unavailable", {}, None),
            {"name": "@other/native", "versions": {"0.1.0": {}}},
            {"name": "@test/native", "versions": {}},
        ):
            with self.subTest(response=response):
                failure, summary = self.run_check(response)
                self.assertIsNotNone(failure)
                self.assertEqual(summary, "")


class NpmCliTests(unittest.TestCase):
    @mock.patch("scripts.npm_package_group.subprocess.run")
    def test_npm12_view_unwraps_one_integrity_and_dist_tag(self, run: mock.Mock) -> None:
        integrity = "sha512-YWJjZA=="
        run.side_effect = [
            subprocess.CompletedProcess([], 0, json.dumps([integrity]), ""),
            subprocess.CompletedProcess([], 0, json.dumps([{"alpha": "0.1.0-alpha.1"}]), ""),
        ]
        client = NpmCli()
        self.assertEqual(client.version_integrity("@mermanjs/node", "0.1.0-alpha.1"), integrity)
        self.assertEqual(client.dist_tag("@mermanjs/node", "alpha"), "0.1.0-alpha.1")

    @mock.patch("scripts.npm_package_group.subprocess.run")
    def test_npm12_view_rejects_ambiguous_and_invalid_results(self, run: mock.Mock) -> None:
        client = NpmCli()
        for value in ["sha512-YWJjZA==", [], ["sha512-YWJjZA=="] * 2, [None], ["invalid"]]:
            with self.subTest(integrity=value):
                run.return_value = subprocess.CompletedProcess([], 0, json.dumps(value), "")
                with self.assertRaisesRegex(PackageGroupError, "invalid dist.integrity"):
                    client.version_integrity("@mermanjs/node", "0.1.0")
        for value in [{"alpha": "0.1.0"}, [], [{}, {}], [None], [{"alpha": 1}]]:
            with self.subTest(tags=value):
                run.return_value = subprocess.CompletedProcess([], 0, json.dumps(value), "")
                with self.assertRaises(PackageGroupError):
                    client.dist_tag("@mermanjs/node", "alpha")

    @mock.patch("scripts.npm_package_group.subprocess.run")
    def test_missing_registry_metadata_is_distinct_from_failed_lookup(self, run: mock.Mock) -> None:
        client = NpmCli()
        run.return_value = subprocess.CompletedProcess([], 1, "", "npm error code E404")
        self.assertIsNone(client.version_integrity("@mermanjs/node", "0.1.0"))
        self.assertIsNone(client.dist_tag("@mermanjs/node", "alpha"))
        run.return_value = subprocess.CompletedProcess([], 0, "[{}]", "")
        self.assertIsNone(client.dist_tag("@mermanjs/node", "alpha"))
        for result in [
            subprocess.CompletedProcess([], 1, "", "npm error code E401"),
            subprocess.CompletedProcess([], 0, "not json", ""),
        ]:
            run.return_value = result
            with self.assertRaises(PackageGroupError):
                client.version_integrity("@mermanjs/node", "0.1.0")
            with self.assertRaises(PackageGroupError):
                client.dist_tag("@mermanjs/node", "alpha")


class NodePackageGroupTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("node") and shutil.which(npm_executable()), "requires Node/npm")
    def test_root_only_install_resolves_one_exact_optional_dependency_and_records_lock(self) -> None:
        target = subprocess.check_output(
            ["node", "--input-type=module", "--eval",
             "import { resolveNodeTarget } from './platforms/node/src/native-loader.mjs';"
             "process.stdout.write(resolveNodeTarget());"],
            cwd=ROOT, text=True,
        )
        selected = next(item for item in self.descriptor["targets"] if item["target"] == target)
        # A newer registry version must not replace the loader's exact optional dependency.
        self.version = "99.0.0"
        self._write_package(selected["name"], role="platform", target=selected)
        self.version = self.descriptor["version"]
        project = self.artifacts / "consumer"
        result = subprocess.run(
            [sys.executable, str(ROOT / "platforms/node/scripts/install-root-package.py"),
             "--tarball-dir", str(self.artifacts), "--project", str(project),
             "--target", target, "--version", self.version],
            capture_output=True, text=True, timeout=60,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        evidence = json.loads(result.stdout)
        self.assertTrue(evidence["root_only"])
        self.assertEqual(evidence["installed_platform_packages"], [selected["name"]])
        self.assertEqual(evidence["optional_dependency_version"], self.version)
        lock = json.loads((project / "package-lock.json").read_text())
        locked = lock["packages"][f"node_modules/{selected['name']}"]
        self.assertEqual(locked["version"], self.version)
        self.assertTrue(locked["optional"])
        self.assertEqual(locked["os"], [selected["os"]])
        self.assertEqual(locked["cpu"], [selected["cpu"]])
        if "libc" in selected:
            # npm versions differ in whether they copy libc into package-lock.json.
            installed = json.loads((project / "node_modules" / selected["name"] / "package.json").read_text())
            self.assertEqual(installed["libc"], [selected["libc"]])
        self.assertEqual((project / "node_modules" / selected["name"] / "merman.node").read_bytes(),
                         b"native")

    def test_linux_arm64_packages_are_part_of_the_exact_version_group(self) -> None:
        targets = {item["target"]: item for item in self.descriptor["targets"]}
        for libc, suffix in [("glibc", "gnu"), ("musl", "musl")]:
            with self.subTest(libc=libc):
                target = targets[f"linux-arm64-{suffix}"]
                self.assertEqual(target["name"], f"@mermanjs/node-linux-arm64-{suffix}")
                self.assertEqual((target["os"], target["cpu"], target["libc"]),
                                 ("linux", "arm64", libc))

    def test_npm_executable_uses_cmd_on_windows(self) -> None:
        self.assertEqual(npm_executable(os_name="nt"), "npm.cmd")
        self.assertEqual(npm_executable(os_name="posix"), "npm")

    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory()
        self.artifacts = Path(self.temporary.name)
        self.descriptor = json.loads(DESCRIPTOR.read_text(encoding="utf-8"))
        self.version = self.descriptor["version"]
        for target in self.descriptor["targets"]:
            self._write_package(target["name"], role="platform", target=target)
        self._write_package(self.descriptor["wasm"]["name"], role="wasm")
        self._write_package(self.descriptor["root"]["name"], role="loader")

    def tearDown(self) -> None:
        self.temporary.cleanup()

    def _write_package(
        self,
        name: str,
        *,
        role: str,
        target: dict | None = None,
    ) -> None:
        manifest = {
            "name": name,
            "version": self.version,
            "engines": {"node": self.descriptor["node_engine"]},
            "repository": node_package_group.REPOSITORY,
            "homepage": node_package_group.HOMEPAGE,
            "publishConfig": {"access": "public"},
            "license": "MIT OR Apache-2.0",
        }
        files = {
            "package/package.json": json.dumps(manifest).encode(),
            "package/README.md": b"readme",
            "package/LICENSE-APACHE": b"apache",
            "package/LICENSE-MIT": b"mit",
            "package/THIRD_PARTY_NOTICES.md": b"notices",
        }
        if role == "loader":
            manifest["optionalDependencies"] = {
                package["name"]: self.version
                for package in self.descriptor["targets"]
            }
            for required in node_package_group.REQUIRED_LOADER_FILES:
                files[required] = b"loader"
        elif role == "wasm":
            manifest["main"] = "./dist/index.mjs"
            manifest["types"] = "./dist/index.d.ts"
            for required in node_package_group.REQUIRED_WASM_FILES:
                files[required] = b"wasm"
        else:
            assert target is not None
            manifest["main"] = f"./{target['node_artifact']}"
            for field in ("os", "cpu", "libc"):
                if value := target.get(field):
                    manifest[field] = [value]
            files[f"package/{target['node_artifact']}"] = b"native"
        files["package/package.json"] = json.dumps(manifest).encode()
        filename = name.removeprefix("@").replace("/", "-") + f"-{self.version}.tgz"
        with tarfile.open(self.artifacts / filename, "w:gz") as archive:
            for path, data in sorted(files.items()):
                info = tarfile.TarInfo(path)
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))

    def test_create_verify_and_publish_lockstep_group(self) -> None:
        manifest_path = node_package_group.create_manifest(
            self.artifacts,
            DESCRIPTOR,
            version=self.version,
            source_sha="a" * 40,
            target_dist_tag="alpha",
        )
        manifest = node_package_group.verify_artifact(
            manifest_path,
            self.artifacts,
            descriptor_path=DESCRIPTOR,
            expected_version=self.version,
            expected_source_sha="a" * 40,
            expected_target_dist_tag="alpha",
        )
        self.assertEqual(
            [record["name"] for record in manifest["packages"]],
            [target["name"] for target in self.descriptor["targets"]]
            + [self.descriptor["wasm"]["name"]]
            + [self.descriptor["root"]["name"]],
        )

        client = DryRunNpmClient(manifest)
        report = reconcile_group(manifest, self.artifacts, client)
        self.assertEqual(report["status"], "released")
        self.assertEqual(report["already_published"], [])
        self.assertEqual(report["published"][-1], "@mermanjs/node")
        self.assertEqual(
            client.operations,
            [
                f"publish {record['name']}@{self.version} --tag alpha"
                for record in manifest["packages"]
            ],
        )

        retry = reconcile_group(manifest, self.artifacts, client)
        self.assertEqual(retry["status"], "released")
        self.assertEqual(retry["published"], [])
        self.assertEqual(retry["already_published"][-1], "@mermanjs/node")

    def test_cli_real_reconciliation_keeps_shared_report_on_success_and_failure(self) -> None:
        manifest_path = node_package_group.create_manifest(
            self.artifacts, DESCRIPTOR, version=self.version,
            source_sha="a" * 40, target_dist_tag="alpha",
        )
        manifest = node_package_group.verify_artifact(
            manifest_path, self.artifacts, descriptor_path=DESCRIPTOR,
        )
        report_path = self.artifacts / "reconciliation-report.json"
        for conflict in (False, True):
            with self.subTest(conflict=conflict):
                client = mock.Mock(wraps=DryRunNpmClient(manifest))
                if conflict:
                    client.version_integrity.return_value = "sha512-b3RoZXI="
                with (mock.patch.object(node_package_group, "NpmCli", return_value=client),
                      mock.patch.object(node_package_group, "write_json", side_effect=AssertionError("entrypoint overwrite")),
                      mock.patch.object(node_package_group, "write_reconciliation_report") as extra_write):
                    status = node_package_group.main([
                        "reconcile", "--manifest", str(manifest_path),
                        "--artifact-dir", str(self.artifacts), "--descriptor", str(DESCRIPTOR),
                        "--report", str(report_path),
                    ])
                self.assertEqual(status, int(conflict))
                self.assertEqual(json.loads(report_path.read_text())["status"],
                                 "failed-before-publish" if conflict else "released")
                extra_write.assert_not_called()

    def test_cli_dry_run_adds_operations_with_shared_atomic_writer(self) -> None:
        manifest_path = node_package_group.create_manifest(
            self.artifacts, DESCRIPTOR, version=self.version,
            source_sha="a" * 40, target_dist_tag="alpha",
        )
        report_path = self.artifacts / "reconciliation-report.json"
        with mock.patch.object(
            node_package_group, "write_reconciliation_report",
            wraps=node_package_group.write_reconciliation_report,
        ) as write:
            status = node_package_group.main([
                "reconcile", "--manifest", str(manifest_path),
                "--artifact-dir", str(self.artifacts), "--descriptor", str(DESCRIPTOR),
                "--report", str(report_path), "--dry-run",
            ])
        self.assertEqual(status, 0)
        write.assert_called_once()
        report = json.loads(report_path.read_text())
        self.assertEqual(report["status"], "released")
        self.assertEqual(len(report["dry_run_operations"]), len(report["package_states"]))

    def test_tampered_tarball_is_rejected(self) -> None:
        manifest_path = node_package_group.create_manifest(
            self.artifacts,
            DESCRIPTOR,
            version=self.version,
            source_sha="b" * 40,
            target_dist_tag="alpha",
        )
        first = next(self.artifacts.glob("*.tgz"))
        first.write_bytes(first.read_bytes() + b"tampered")
        with self.assertRaisesRegex(
            node_package_group.PackageGroupError,
            "no longer matches",
        ):
            node_package_group.verify_artifact(
                manifest_path,
                self.artifacts,
                descriptor_path=DESCRIPTOR,
            )

    def test_descriptor_cannot_redirect_the_publisher_to_another_package(self) -> None:
        descriptor_path = self.artifacts / "package-surfaces.json"
        descriptor = dict(self.descriptor)
        descriptor["root"] = {
            "name": "@attacker/node",
            "directory": "packages/node",
        }
        descriptor_path.write_text(json.dumps(descriptor), encoding="utf-8")
        with self.assertRaisesRegex(
            node_package_group.PackageGroupError,
            "loader package does not match",
        ):
            node_package_group.load_descriptor(descriptor_path)

    def test_loader_must_pin_every_platform_package(self) -> None:
        loader = self.descriptor["root"]["name"]
        loader_tarball = next(
            path for path in self.artifacts.glob("*.tgz") if "mermanjs-node-0" in path.name
        )
        loader_tarball.unlink()
        self._write_package(loader, role="loader")
        loader_tarball = next(
            path for path in self.artifacts.glob("*.tgz") if "mermanjs-node-0" in path.name
        )
        with tarfile.open(loader_tarball, "r:gz") as archive:
            members = {
                member.name: archive.extractfile(member).read()
                for member in archive.getmembers()
                if member.isfile()
            }
        manifest = json.loads(members["package/package.json"])
        manifest["optionalDependencies"].pop("@mermanjs/node-win32-x64-msvc")
        members["package/package.json"] = json.dumps(manifest).encode()
        with tarfile.open(loader_tarball, "w:gz") as archive:
            for path, data in sorted(members.items()):
                info = tarfile.TarInfo(path)
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))
        with self.assertRaisesRegex(
            node_package_group.PackageGroupError,
            "depend on every platform package",
        ):
            node_package_group.create_manifest(
                self.artifacts,
                DESCRIPTOR,
                version=self.version,
                source_sha="c" * 40,
                target_dist_tag="alpha",
            )

    def test_verify_artifact_rejects_cross_platform_tarball_traversal_names(self) -> None:
        manifest_path = node_package_group.create_manifest(
            self.artifacts,
            DESCRIPTOR,
            version=self.version,
            source_sha="d" * 40,
            target_dist_tag="alpha",
        )
        base_manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        for bad_name in (
            "..\\..\\outside.tgz",
            "C:\\outside.tgz",
            "..",
            ".",
            ".tgz",
            "--prefix=x.tgz",
            "-x.tgz",
            "CON.tgz",
            "sub/a.tgz",
            "a.tgz\x00",
        ):
            with self.subTest(tarball=bad_name):
                tampered = json.loads(json.dumps(base_manifest))
                tampered["packages"][0]["tarball"] = bad_name
                bad_manifest = self.artifacts / "bad-manifest.json"
                bad_manifest.write_text(json.dumps(tampered), encoding="utf-8")
                with self.assertRaisesRegex(PackageGroupError, "simple .tgz filename"):
                    node_package_group.verify_artifact(
                        bad_manifest,
                        self.artifacts,
                        descriptor_path=DESCRIPTOR,
                    )

    def test_read_tarball_manifest_and_verify_reject_symlinked_tarball(self) -> None:
        manifest_path = node_package_group.create_manifest(
            self.artifacts,
            DESCRIPTOR,
            version=self.version,
            source_sha="e" * 40,
            target_dist_tag="alpha",
        )
        outside_dir = tempfile.TemporaryDirectory()
        self.addCleanup(outside_dir.cleanup)
        tarball = next(self.artifacts.glob("*.tgz"))
        relocated = Path(outside_dir.name) / tarball.name
        shutil.move(str(tarball), str(relocated))
        tarball.symlink_to(relocated)

        with self.assertRaisesRegex(PackageGroupError, "symlink"):
            node_package_group.read_tarball_manifest(tarball)
        with self.assertRaisesRegex(PackageGroupError, "symlink"):
            node_package_group.verify_artifact(
                manifest_path,
                self.artifacts,
                descriptor_path=DESCRIPTOR,
            )

    def test_read_tarball_manifest_rejects_excessive_members_incrementally(self) -> None:
        tarball = self.artifacts / "too-many-members.tgz"
        with tarfile.open(tarball, "w:gz") as archive:
            manifest_bytes = json.dumps({"name": "@mermanjs/node"}).encode("utf-8")
            info = tarfile.TarInfo("package/package.json")
            info.size = len(manifest_bytes)
            archive.addfile(info, io.BytesIO(manifest_bytes))
            for index in range(10):
                extra = tarfile.TarInfo(f"package/file-{index}.txt")
                extra.size = 1
                archive.addfile(extra, io.BytesIO(b"x"))
        with mock.patch.object(node_package_group, "MAX_MEMBERS", 5):
            with self.assertRaisesRegex(PackageGroupError, "too many files"):
                node_package_group.read_tarball_manifest(tarball)

    def test_read_tarball_manifest_caps_package_json_and_decompressed_stream(self) -> None:
        oversized_json = self.artifacts / "oversized-json.tgz"
        payload = json.dumps(
            {"name": "@mermanjs/node", "pad": "a" * (node_package_group.MAX_PACKAGE_JSON_BYTES + 64)}
        ).encode("utf-8")
        with tarfile.open(oversized_json, "w:gz") as archive:
            info = tarfile.TarInfo("package/package.json")
            info.size = len(payload)
            archive.addfile(info, io.BytesIO(payload))
        with self.assertRaisesRegex(PackageGroupError, "package.json exceeds"):
            node_package_group.read_tarball_manifest(oversized_json)

        bomb = self.artifacts / "gzip-bomb.tgz"
        with tarfile.open(bomb, "w:gz", format=tarfile.PAX_FORMAT) as archive:
            manifest_bytes = json.dumps({"name": "@mermanjs/node"}).encode("utf-8")
            info = tarfile.TarInfo("package/package.json")
            info.size = len(manifest_bytes)
            info.pax_headers["comment"] = "x" * (64 * 1024)
            archive.addfile(info, io.BytesIO(manifest_bytes))
        with (
            mock.patch.object(node_package_group, "MAX_UNPACKED_BYTES", 16 * 1024),
            mock.patch.object(node_package_group, "MAX_TAR_METADATA_BYTES", 16 * 1024),
        ):
            with self.assertRaisesRegex(PackageGroupError, "decompressed stream exceeds"):
                node_package_group.read_tarball_manifest(bomb)

    def test_directory_member_cannot_satisfy_required_files_and_sparse_or_fifo_rejected(self) -> None:
        target = self.descriptor["targets"][0]
        pkg_manifest = {
            "name": target["name"],
            "version": self.version,
            "engines": {"node": self.descriptor["node_engine"]},
            "repository": node_package_group.REPOSITORY,
            "homepage": node_package_group.HOMEPAGE,
            "publishConfig": {"access": "public"},
            "license": "MIT OR Apache-2.0",
            "main": f"./{target['node_artifact']}",
            "os": [target["os"]],
            "cpu": [target["cpu"]],
        }
        dir_readme_tarball = self.artifacts / "dir-readme.tgz"
        with tarfile.open(dir_readme_tarball, "w:gz") as archive:
            for member_name, data in (
                ("package/package.json", json.dumps(pkg_manifest).encode("utf-8")),
                ("package/LICENSE-APACHE", b"apache"),
                ("package/LICENSE-MIT", b"mit"),
                ("package/THIRD_PARTY_NOTICES.md", b"notices"),
                (f"package/{target['node_artifact']}", b"native"),
            ):
                info = tarfile.TarInfo(member_name)
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))
            readme_dir = tarfile.TarInfo("package/README.md")
            readme_dir.type = tarfile.DIRTYPE
            archive.addfile(readme_dir)

        _manifest, names, _unpacked = node_package_group.read_tarball_manifest(dir_readme_tarball)
        self.assertNotIn("package/README.md", names)
        with self.assertRaisesRegex(PackageGroupError, "missing required files: package/README.md"):
            node_package_group.inspect_tarball(dir_readme_tarball, self.descriptor, self.version)

        fifo_tarball = self.artifacts / "fifo-member.tgz"
        with tarfile.open(fifo_tarball, "w:gz") as archive:
            fifo = tarfile.TarInfo("package/pipe")
            fifo.type = tarfile.FIFOTYPE
            archive.addfile(fifo)
        with self.assertRaisesRegex(PackageGroupError, "unsupported npm tarball member type"):
            node_package_group.read_tarball_manifest(fifo_tarball)

        sparse_member = tarfile.TarInfo("package/sparse.bin")
        sparse_member.type = tarfile.REGTYPE
        sparse_member.sparse = [(0, 10)]
        with self.assertRaisesRegex(PackageGroupError, "unsupported npm tarball member type"):
            node_package_group.safe_member_name(sparse_member)


if __name__ == "__main__":
    unittest.main()
