#!/usr/bin/env python3
"""Reject the complete published API 7 Swift projection against a current macOS library.

Pass the native library built by the artifact owner. This check neither builds Rust nor changes
checked-in generated bindings. The frozen alpha.7 projection has API 7 but incompatible nested
records; its removed API 7 version probe must fail at dynamic loading, before decoding.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[3]
PUBLISHED_API7_SOURCE = "580e39b69cc1b0ca35c4f8272683e622b2e9b8db"  # v0.8.0-alpha.7
GENERATED = "platforms/apple/Sources/Merman/Generated"
REMOVED_SYMBOL = "uniffi_merman_uniffi_checksum_method_merman_binding_api_version_v7"


def _file_sha256(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def _swift_version() -> str:
    completed = subprocess.run(
        ["swiftc", "--version"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
        timeout=120,
    )
    return completed.stdout.strip()


def _cache_metadata_path(cached_projection: Path) -> Path:
    return cached_projection.with_name(f"{cached_projection.name}.meta.json")


def _try_load_cached_projection(
    cached_projection: Path,
    *,
    source_digests: dict[str, str],
    swift_version: str,
) -> bool:
    meta_path = _cache_metadata_path(cached_projection)
    if not cached_projection.is_file() or not meta_path.is_file():
        return False
    try:
        meta = json.loads(meta_path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return False
    if not isinstance(meta, dict):
        return False
    if (
        meta.get("published_source_commit") != PUBLISHED_API7_SOURCE
        or meta.get("published_projection_sha256") != source_digests
        or meta.get("swift_version") != swift_version
    ):
        return False
    expected_digest = meta.get("projection_sha256")
    if not isinstance(expected_digest, str):
        return False
    return _file_sha256(cached_projection) == expected_digest


def _persist_cached_projection(
    compiled_projection: Path,
    cached_projection: Path,
    *,
    source_digests: dict[str, str],
    swift_version: str,
) -> None:
    cached_projection.parent.mkdir(parents=True, exist_ok=True)
    projection_digest = _file_sha256(compiled_projection)
    temp_dylib = cached_projection.with_name(
        f".{cached_projection.name}.{os.getpid()}.tmp"
    )
    temp_meta = cached_projection.with_name(
        f".{cached_projection.name}.{os.getpid()}.meta.tmp"
    )
    meta_payload = json.dumps(
        {
            "published_source_commit": PUBLISHED_API7_SOURCE,
            "published_projection_sha256": source_digests,
            "swift_version": swift_version,
            "projection_sha256": projection_digest,
        },
        indent=2,
        sort_keys=True,
    )
    try:
        shutil.copyfile(compiled_projection, temp_dylib)
        os.replace(temp_dylib, cached_projection)
        temp_meta.write_text(meta_payload + "\n", encoding="utf-8")
        os.replace(temp_meta, _cache_metadata_path(cached_projection))
    finally:
        for leftover in (temp_dylib, temp_meta):
            if leftover.exists():
                leftover.unlink(missing_ok=True)


def test_published_api7_loader(
    library: Path, *, cached_projection: Path | None = None
) -> dict:
    if sys.platform != "darwin":
        raise RuntimeError("the complete Swift dynamic-loader check requires macOS")
    library = library.resolve(strict=True)
    source_digests: dict[str, str] = {}
    sources: dict[str, bytes] = {}
    for source_name, output_name in (
        ("Merman.swift", "Merman.swift"),
        ("MermanFFI.h", "MermanFFI.h"),
        ("MermanFFI.modulemap", "module.modulemap"),
    ):
        source = subprocess.check_output(
            ["git", "show", f"{PUBLISHED_API7_SOURCE}:{GENERATED}/{source_name}"],
            cwd=ROOT,
        )
        source_digests[source_name] = hashlib.sha256(source).hexdigest()
        sources[output_name] = source

    with tempfile.TemporaryDirectory(prefix="merman-published-api7-") as temporary:
        directory = Path(temporary)
        cache_hit = False
        if cached_projection is not None:
            resolved_cache = cached_projection.resolve(strict=False)
            swift_version = _swift_version()
            if _try_load_cached_projection(
                resolved_cache,
                source_digests=source_digests,
                swift_version=swift_version,
            ):
                projection = resolved_cache
                cache_hit = True
            else:
                for output_name, payload in sources.items():
                    (directory / output_name).write_bytes(payload)
                compiled = directory / "libMermanPublishedApi7.dylib"
                subprocess.run(
                    [
                        "swiftc", "-emit-library", "-module-name", "MermanPublishedApi7",
                        "-I", str(directory), str(directory / "Merman.swift"),
                        "-Xlinker", "-undefined", "-Xlinker", "dynamic_lookup",
                        "-o", str(compiled),
                    ],
                    cwd=ROOT, check=True, capture_output=True, text=True, timeout=300,
                )
                _persist_cached_projection(
                    compiled,
                    resolved_cache,
                    source_digests=source_digests,
                    swift_version=swift_version,
                )
                projection = resolved_cache
        else:
            for output_name, payload in sources.items():
                (directory / output_name).write_bytes(payload)
            projection = directory / "libMermanPublishedApi7.dylib"
            subprocess.run(
                [
                    "swiftc", "-emit-library", "-module-name", "MermanPublishedApi7",
                    "-I", str(directory), str(directory / "Merman.swift"),
                    "-Xlinker", "-undefined", "-Xlinker", "dynamic_lookup",
                    "-o", str(projection),
                ],
                cwd=ROOT, check=True, capture_output=True, text=True, timeout=300,
            )
        # Load the complete compiled wrapper, not a hand-written checksum probe. Run in a child
        # process so a failing loader cannot leave partial Swift/Rust state in the test runner.
        loaded = subprocess.run(
            [sys.executable, "-c", """
import ctypes
import os
import sys

ctypes.CDLL(sys.argv[1], mode=os.RTLD_NOW | os.RTLD_GLOBAL)
try:
    ctypes.CDLL(sys.argv[2], mode=os.RTLD_NOW)
except OSError as error:
    print(error, file=sys.stderr)
    sys.exit(1)
sys.exit(0)
""", str(library), str(projection)],
            cwd=ROOT, capture_output=True, text=True, timeout=30,
        )
        if loaded.returncode != 1 or REMOVED_SYMBOL not in loaded.stderr:
            raise AssertionError(
                "the complete published API 7 projection must be rejected by the removed "
                f"API 7 version probe; exit={loaded.returncode}, stderr={loaded.stderr}"
            )
        native_digest = _file_sha256(library)
        return {
            "published_source_commit": PUBLISHED_API7_SOURCE,
            "published_projection_sha256": source_digests,
            "native_library": str(library),
            "native_library_sha256": native_digest,
            "cached_projection_hit": cache_hit,
            "loader_rejection": loaded.stderr.strip(),
        }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--library", required=True, type=Path)
    parser.add_argument(
        "--cached-projection",
        type=Path,
        default=None,
        help="Optional path to cache the compiled frozen API 7 Swift dylib across runs.",
    )
    args = parser.parse_args()
    print(
        json.dumps(
            test_published_api7_loader(
                args.library, cached_projection=args.cached_projection
            ),
            indent=2,
        )
    )


if __name__ == "__main__":
    main()
