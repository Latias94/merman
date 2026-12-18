#!/usr/bin/env python3
"""Stage native static libraries without delivery-only embedded LLVM bitcode."""

from __future__ import annotations

import argparse
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

if __package__:
    from .artifact_profile_recipe import REPO_ROOT, rustc_host_target
else:
    from artifact_profile_recipe import REPO_ROOT, rustc_host_target


ARCHIVE_MAGIC = b"!<arch>\n"
COFF_SHORT_IMPORT_PREFIX = b"\x00\x00\xff\xff"
WINDOWS_BITCODE_SECTIONS = (".llvmbc", ".llvmcmd")


def toolchain_bin_dir() -> tuple[Path, str]:
    sysroot = subprocess.run(
        ["rustc", "--print", "sysroot"], cwd=REPO_ROOT,
        check=True, capture_output=True, text=True,
    ).stdout.strip()
    host = rustc_host_target()
    return Path(sysroot) / "lib" / "rustlib" / host / "bin", host


def llvm_objcopy() -> Path:
    bin_dir, host = toolchain_bin_dir()
    executable = "llvm-objcopy.exe" if "windows" in host else "llvm-objcopy"
    tool = bin_dir / executable
    if not tool.is_file():
        raise RuntimeError(
            f"missing pinned Rust toolchain tool: {tool}; "
            "install it with: rustup component add llvm-tools-preview"
        )
    return tool


def windows_archive_tools() -> tuple[Path, Path]:
    bin_dir, host = toolchain_bin_dir()
    suffix = ".exe" if "windows" in host else ""
    objcopy = bin_dir / f"rust-objcopy{suffix}"
    if not objcopy.is_file():
        fallback = bin_dir / f"llvm-objcopy{suffix}"
        if fallback.is_file():
            objcopy = fallback
        else:
            raise RuntimeError(
                f"missing pinned Rust toolchain tool: {objcopy} (or {fallback})"
            )
    lld = bin_dir / f"rust-lld{suffix}"
    if not lld.is_file():
        raise RuntimeError(f"missing pinned Rust toolchain tool: {lld}")
    return objcopy, lld


def _parse_coff_archive(data: bytes) -> tuple[list[tuple[str, bytes]], list[tuple[str, bytes]]]:
    if not data.startswith(ARCHIVE_MAGIC):
        raise RuntimeError("expected COFF archive starting with !<arch>\\n")
    pos = len(ARCHIVE_MAGIC)
    longnames = b""
    objects: list[tuple[str, bytes]] = []
    short_imports: list[tuple[str, bytes]] = []
    while pos < len(data):
        if pos % 2 == 1:
            pos += 1
        if pos == len(data):
            break
        if pos + 60 > len(data):
            raise RuntimeError("truncated COFF archive member header")
        header = data[pos:pos + 60]
        if header[58:60] != b"`\n":
            raise RuntimeError("malformed COFF archive member header terminator")
        raw_name = header[:16].decode("latin1").strip()
        try:
            size = int(header[48:58].decode("ascii").strip())
        except ValueError as error:
            raise RuntimeError("malformed COFF archive member size") from error
        if size < 0 or pos + 60 + size > len(data):
            raise RuntimeError("COFF archive member extends past end of archive")
        body = data[pos + 60:pos + 60 + size]
        pos += 60 + size
        if raw_name == "//":
            longnames = body
            continue
        if raw_name in ("/", "/<ECSYMBOLS>/"):
            continue
        if raw_name.startswith("/") and raw_name[1:].isdigit():
            offset = int(raw_name[1:])
            if offset >= len(longnames):
                raise RuntimeError(f"COFF archive longname offset out of bounds: {offset}")
            nul_end = longnames.find(b"\x00", offset)
            nl_end = longnames.find(b"\n", offset)
            candidates = [idx for idx in (nul_end, nl_end) if idx != -1]
            end = min(candidates) if candidates else len(longnames)
            name = longnames[offset:end].decode("latin1").rstrip("/")
        else:
            name = raw_name.rstrip("/")
        if body.startswith(COFF_SHORT_IMPORT_PREFIX):
            short_imports.append((name, body))
        else:
            objects.append((name, body))
    return objects, short_imports


def _pack_gnu_archive(members: list[tuple[str, bytes]]) -> bytes:
    longnames = bytearray()
    entries: list[tuple[str, bytes]] = []
    for name, body in members:
        if "\x00" in name or "\n" in name:
            raise RuntimeError(f"invalid archive member name: {name!r}")
        encoded = name.encode("latin1")
        if len(encoded) <= 15:
            entries.append((name + "/", body))
        else:
            offset = len(longnames)
            longnames.extend(encoded + b"/\n")
            entries.append((f"/{offset}", body))
    packed_members: list[tuple[str, bytes]] = []
    if longnames:
        packed_members.append(("//", bytes(longnames)))
    packed_members.extend(entries)
    out = bytearray(ARCHIVE_MAGIC)
    for field_name, body in packed_members:
        header = (
            f"{field_name:<16}{'0':<12}{'0':<6}{'0':<6}{'100644':<8}{len(body):<10}`\n"
        ).encode("latin1")
        out.extend(header)
        out.extend(body)
        if len(body) % 2 == 1:
            out.append(0x0A)
    return bytes(out)


def _stage_windows_static_library(source: Path, destination: Path) -> None:
    # Pinned objcopy rejects the short import members required by COFF archives, so strip
    # delivery-only LLVM bitcode from regular COFF objects and reassemble with rust-lld /lib.
    objects, short_imports = _parse_coff_archive(source.read_bytes())
    if not objects:
        with tempfile.TemporaryDirectory(prefix=".native-static-", dir=destination.parent) as temporary:
            staged = Path(temporary) / destination.name
            shutil.copyfile(source, staged)
            staged.replace(destination)
        return
    objcopy, lld = windows_archive_tools()
    try:
        with tempfile.TemporaryDirectory(prefix=".native-static-", dir=destination.parent) as temporary:
            temp_dir = Path(temporary)
            objects_archive = temp_dir / "objects.lib"
            stripped_archive = temp_dir / "objects-stripped.lib"
            staged = temp_dir / destination.name
            objects_archive.write_bytes(_pack_gnu_archive(objects))
            subprocess.run(
                [str(objcopy), *(f"--remove-section={section}" for section in WINDOWS_BITCODE_SECTIONS),
                 str(objects_archive), str(stripped_archive)],
                check=True, capture_output=True, text=True,
            )
            lib_inputs = [str(stripped_archive)]
            if short_imports:
                imports_archive = temp_dir / "imports.lib"
                imports_archive.write_bytes(_pack_gnu_archive(short_imports))
                lib_inputs.append(str(imports_archive))
            subprocess.run(
                [str(lld), "-flavor", "link", "/lib", f"/out:{staged}", *lib_inputs],
                check=True, capture_output=True, text=True,
            )
            staged.replace(destination)
    except subprocess.CalledProcessError as error:
        detail = (error.stderr or str(error)).strip()
        raise RuntimeError(f"static library staging failed for {source}: {detail}") from error


def stage_static_library(source: Path, destination: Path, target: str) -> None:
    """Preserve the build output and publish a cleaned distribution copy."""
    source = Path(source)
    destination = Path(destination)
    if source.resolve() == destination.resolve():
        raise ValueError("static library staging requires a destination separate from the source")
    destination.parent.mkdir(parents=True, exist_ok=True)
    if "windows" in target:
        _stage_windows_static_library(source, destination)
        return
    sections = ("__LLVM,__bitcode", "__LLVM,__cmdline") if "apple" in target else (".llvmbc", ".llvmcmd")
    try:
        tool = llvm_objcopy()
        with tempfile.TemporaryDirectory(prefix=".native-static-", dir=destination.parent) as temporary:
            staged = Path(temporary) / destination.name
            subprocess.run(
                [str(tool), *(f"--remove-section={section}" for section in sections),
                 str(source), str(staged)],
                check=True, capture_output=True, text=True,
            )
            staged.replace(destination)
    except subprocess.CalledProcessError as error:
        detail = (error.stderr or str(error)).strip()
        raise RuntimeError(f"static library staging failed for {source}: {detail}") from error


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--target", required=True)
    args = parser.parse_args()
    try:
        stage_static_library(args.source, args.output, args.target)
    except (OSError, RuntimeError, ValueError) as error:
        print(f"static library staging failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
