#!/usr/bin/env python3
"""Build-free tests for native static distribution copies."""

from __future__ import annotations

import contextlib
import io
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

from scripts import native_static_archive


class NativeStaticArchiveTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.source = self.root / "built" / "library.a"
        self.source.parent.mkdir()
        self.original = b"native objects with embedded LLVM bitcode\n"
        self.source.write_bytes(self.original)
        self.destination = self.root / "staged" / "library.a"
        self.destination.parent.mkdir()
        self.sysroot = self.root / "pinned toolchain"
        self.host = "x86_64-unknown-linux-gnu"
        self.objcopy = self.sysroot / "lib" / "rustlib" / self.host / "bin" / "llvm-objcopy"
        self.rust_objcopy = self.sysroot / "lib" / "rustlib" / self.host / "bin" / "rust-objcopy"
        self.rust_lld = self.sysroot / "lib" / "rustlib" / self.host / "bin" / "rust-lld"
        self.objcopy.parent.mkdir(parents=True)
        self.objcopy.touch()
        self.rust_objcopy.touch()
        self.rust_lld.touch()
        self.cleaned = b"native objects without embedded LLVM bitcode\n"
        self.windows_stripped_inputs: list[tuple[list[tuple[str, bytes]], list[tuple[str, bytes]]]] = []
        self.windows_lib_inputs: list[list[tuple[str, list[tuple[str, bytes]], list[tuple[str, bytes]]]]] = []
        self.failure = False
        self.fail_on_lld = False
        self.process = self.enterContext(mock.patch.object(
            native_static_archive.subprocess, "run", side_effect=self.run_process,
        ))

    def _make_coff_archive(
        self,
        members: list[tuple[str, bytes]],
        *,
        include_linker_members: bool = True,
    ) -> bytes:
        longnames = bytearray()
        entries: list[tuple[str, bytes]] = []
        if include_linker_members:
            entries.append(("/", b"\x00\x00\x00\x00"))
            entries.append(("/", b"\x00\x00\x00\x00"))
        payload_entries: list[tuple[str, bytes]] = []
        for name, body in members:
            encoded = name.encode("latin1")
            if len(encoded) <= 15:
                payload_entries.append((name + "/", body))
            else:
                offset = len(longnames)
                longnames.extend(encoded + b"\x00")
                payload_entries.append((f"/{offset}", body))
        if longnames:
            entries.append(("//", bytes(longnames)))
        entries.extend(payload_entries)
        out = bytearray(b"!<arch>\n")
        for field_name, body in entries:
            header = f"{field_name:<16}{'0':<12}{'0':<6}{'0':<6}{'100644':<8}{len(body):<10}`\n".encode("latin1")
            out.extend(header)
            out.extend(body)
            if len(body) % 2 == 1:
                out.append(0x0A)
        return bytes(out)

    def run_process(self, command, **options):
        command = [str(argument) for argument in command]
        if command == ["rustc", "--print", "sysroot"]:
            return subprocess.CompletedProcess(command, 0, str(self.sysroot) + "\n", "")
        if command == ["rustc", "-vV"]:
            return subprocess.CompletedProcess(command, 0, f"host: {self.host}\n", "")
        if command[0] == str(self.rust_lld):
            self.assertEqual(command[1:4], ["-flavor", "link", "/lib"])
            self.assertTrue(command[4].startswith("/out:"))
            out_path = Path(command[4][len("/out:"):])
            parsed_inputs = []
            for input_path in command[5:]:
                objs, imps = native_static_archive._parse_coff_archive(Path(input_path).read_bytes())
                parsed_inputs.append((Path(input_path).name, objs, imps))
            self.windows_lib_inputs.append(parsed_inputs)
            out_path.write_bytes(self.cleaned)
            if self.fail_on_lld:
                raise subprocess.CalledProcessError(1, command, stderr="fixture-lld-error")
            return subprocess.CompletedProcess(command, 0, "", "")
        self.assertIn(command[0], (str(self.objcopy), str(self.rust_objcopy)))
        self.assertTrue(options["check"])
        in_path = Path(command[-2])
        out_path = Path(command[-1])
        if command[0] == str(self.rust_objcopy):
            objs, imps = native_static_archive._parse_coff_archive(in_path.read_bytes())
            self.windows_stripped_inputs.append((objs, imps))
            out_path.write_bytes(in_path.read_bytes())
        else:
            self.assertEqual(in_path, self.source)
            out_path.write_bytes(self.cleaned)
        if self.failure:
            raise subprocess.CalledProcessError(1, command, stderr="fixture-objcopy-error")
        return subprocess.CompletedProcess(command, 0, "", "")

    def test_stages_only_the_requested_section_removals_and_preserves_source(self):
        targets = {
            "aarch64-apple-ios": ("__LLVM,__bitcode", "__LLVM,__cmdline"),
            "aarch64-apple-ios-sim": ("__LLVM,__bitcode", "__LLVM,__cmdline"),
            "x86_64-apple-ios": ("__LLVM,__bitcode", "__LLVM,__cmdline"),
            "aarch64-apple-darwin": ("__LLVM,__bitcode", "__LLVM,__cmdline"),
            "x86_64-apple-darwin": ("__LLVM,__bitcode", "__LLVM,__cmdline"),
            "x86_64-unknown-linux-gnu": (".llvmbc", ".llvmcmd"),
            "aarch64-unknown-linux-gnu": (".llvmbc", ".llvmcmd"),
        }
        for target, sections in targets.items():
            with self.subTest(target=target):
                self.process.reset_mock()
                self.destination.write_bytes(b"previous accepted library")
                native_static_archive.stage_static_library(self.source, self.destination, target)
                self.assertEqual(self.source.read_bytes(), self.original)
                self.assertEqual(self.destination.read_bytes(), self.cleaned)
                commands = [[str(argument) for argument in call.args[0]]
                            for call in self.process.call_args_list]
                self.assertEqual(len(commands), 3)
                self.assertIn(["rustc", "--print", "sysroot"], commands)
                self.assertIn(["rustc", "-vV"], commands)
                objcopy = next(command for command in commands if command[0] == str(self.objcopy))
                self.assertEqual(objcopy[1:-2], [f"--remove-section={section}" for section in sections])
                self.assertNotEqual(Path(objcopy[-1]), self.destination)
                self.assertEqual(set(self.destination.parent.iterdir()), {self.destination})

    def test_windows_strips_coff_objects_and_preserves_short_import_members(self):
        short_imp = b"\x00\x00\xff\xff\x00\x00d\x86short-import"
        long_imp = b"\x00\x00\xff\xff\x00\x00d\x86bcrypt-import!"
        obj_a = b"COFF-OBJ-A"
        obj_b = b"COFF-OBJ-B-ODD!"
        archive = self._make_coff_archive([
            ("short.obj", obj_a),
            ("very_long_coff_member_name_with_bitcode.obj", obj_b),
            ("kernel32.dll", short_imp),
            ("bcryptprimitives.dll", long_imp),
        ])
        self.source.write_bytes(archive)
        self.destination.write_bytes(b"previous accepted library")
        native_static_archive.stage_static_library(
            self.source, self.destination, "x86_64-pc-windows-msvc",
        )
        self.assertEqual(self.source.read_bytes(), archive)
        self.assertEqual(self.destination.read_bytes(), self.cleaned)
        self.assertEqual(set(self.destination.parent.iterdir()), {self.destination})
        self.assertEqual(
            self.windows_stripped_inputs,
            [(
                [("short.obj", obj_a), ("very_long_coff_member_name_with_bitcode.obj", obj_b)],
                [],
            )],
        )
        self.assertEqual(len(self.windows_lib_inputs), 1)
        self.assertEqual(
            self.windows_lib_inputs[0],
            [
                (
                    "objects-stripped.lib",
                    [("short.obj", obj_a), ("very_long_coff_member_name_with_bitcode.obj", obj_b)],
                    [],
                ),
                (
                    "imports.lib",
                    [],
                    [("kernel32.dll", short_imp), ("bcryptprimitives.dll", long_imp)],
                ),
            ],
        )
        commands = [[str(argument) for argument in call.args[0]]
                    for call in self.process.call_args_list]
        objcopy = next(command for command in commands if command[0] == str(self.rust_objcopy))
        self.assertEqual(objcopy[1:-2], ["--remove-section=.llvmbc", "--remove-section=.llvmcmd"])

    def test_windows_without_short_imports_passes_only_stripped_objects_to_lld(self):
        archive = self._make_coff_archive([("only.obj", b"COFF-OBJ")])
        self.source.write_bytes(archive)
        native_static_archive.stage_static_library(
            self.source, self.destination, "x86_64-pc-windows-msvc",
        )
        self.assertEqual(self.destination.read_bytes(), self.cleaned)
        self.assertEqual(
            self.windows_lib_inputs,
            [[("objects-stripped.lib", [("only.obj", b"COFF-OBJ")], [])]],
        )

    def test_windows_copies_import_only_archive_without_tool_lookup(self):
        archive = self._make_coff_archive([
            ("kernel32.dll", b"\x00\x00\xff\xff\x00\x00d\x86import"),
        ])
        self.source.write_bytes(archive)
        self.rust_objcopy.unlink()
        self.objcopy.unlink()
        self.rust_lld.unlink()
        native_static_archive.stage_static_library(
            self.source, self.destination, "x86_64-pc-windows-msvc",
        )
        self.assertEqual(self.destination.read_bytes(), archive)
        self.process.assert_not_called()

    def test_windows_failure_preserves_destination_and_rejects_malformed_archives(self):
        archive = self._make_coff_archive([("only.obj", b"COFF-OBJ")])
        self.source.write_bytes(archive)
        self.destination.write_bytes(b"accepted")
        self.fail_on_lld = True
        with self.assertRaises(RuntimeError) as caught:
            native_static_archive.stage_static_library(
                self.source, self.destination, "x86_64-pc-windows-msvc",
            )
        self.assertIn("fixture-lld-error", str(caught.exception))
        self.assertEqual(self.destination.read_bytes(), b"accepted")
        self.assertEqual(set(self.destination.parent.iterdir()), {self.destination})
        self.fail_on_lld = False
        self.source.write_bytes(b"not-an-archive")
        with self.assertRaises(RuntimeError):
            native_static_archive.stage_static_library(
                self.source, self.destination, "x86_64-pc-windows-msvc",
            )
        self.assertEqual(self.destination.read_bytes(), b"accepted")

    def test_failed_transform_does_not_publish_partial_output_or_replace_accepted_output(self):
        self.failure = True
        for accepted in (None, b"previous accepted library"):
            with self.subTest(accepted=accepted):
                if accepted is not None:
                    self.destination.write_bytes(accepted)
                with self.assertRaises(RuntimeError) as caught:
                    native_static_archive.stage_static_library(
                        self.source, self.destination, "aarch64-apple-darwin",
                    )
                self.assertIn("fixture-objcopy-error", str(caught.exception))
                self.assertEqual(self.source.read_bytes(), self.original)
                if accepted is None:
                    self.assertFalse(self.destination.exists())
                    self.assertEqual(list(self.destination.parent.iterdir()), [])
                else:
                    self.assertEqual(self.destination.read_bytes(), accepted)
                    self.assertEqual(set(self.destination.parent.iterdir()), {self.destination})

    def test_missing_component_identifies_tool_and_install_command(self):
        self.objcopy.unlink()
        with self.assertRaises(RuntimeError) as caught:
            native_static_archive.stage_static_library(
                self.source, self.destination, "aarch64-apple-darwin",
            )
        self.assertIn(str(self.objcopy), str(caught.exception))
        self.assertIn("rustup component add llvm-tools-preview", str(caught.exception))
        self.assertFalse(self.destination.exists())
        self.assertEqual(self.source.read_bytes(), self.original)

    def test_rejects_output_that_would_overwrite_the_original(self):
        with self.assertRaises(ValueError):
            native_static_archive.stage_static_library(
                self.source, self.source, "aarch64-apple-darwin",
            )
        self.assertEqual(self.source.read_bytes(), self.original)
        self.process.assert_not_called()

    def test_cli_stages_a_library_and_reports_tool_diagnostics_on_failure(self):
        arguments = ["native_static_archive.py", "--source", str(self.source),
                     "--output", str(self.destination), "--target", "aarch64-apple-darwin"]
        with mock.patch.object(sys, "argv", arguments):
            self.assertEqual(native_static_archive.main(), 0)
        self.assertEqual(self.destination.read_bytes(), self.cleaned)
        self.failure = True
        diagnostics = io.StringIO()
        with mock.patch.object(sys, "argv", arguments), contextlib.redirect_stderr(diagnostics):
            self.assertEqual(native_static_archive.main(), 1)
        self.assertIn("fixture-objcopy-error", diagnostics.getvalue())
        self.assertEqual(self.destination.read_bytes(), self.cleaned)
        self.assertEqual(self.source.read_bytes(), self.original)


if __name__ == "__main__":
    unittest.main()
