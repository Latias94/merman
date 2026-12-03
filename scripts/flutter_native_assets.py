#!/usr/bin/env python3
"""Freeze, verify, and materialize per-target Flutter native libraries."""

from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import sys
from urllib.parse import urljoin, urlsplit
from urllib.request import HTTPRedirectHandler, build_opener
import zlib

if __package__:
    from .release_archive import sha256_file
else:
    from release_archive import sha256_file


TARGET_LIBRARIES = {
    "android/armeabi-v7a": "libmerman_ffi.so",
    "android/arm64-v8a": "libmerman_ffi.so",
    "android/x86_64": "libmerman_ffi.so",
    "ios/arm64": "libmerman_ffi.dylib",
    "ios/arm64-simulator": "libmerman_ffi.dylib",
    "ios/x86_64-simulator": "libmerman_ffi.dylib",
    "macos/arm64": "libmerman_ffi.dylib",
    "macos/x86_64": "libmerman_ffi.dylib",
    "linux/aarch64": "libmerman_ffi.so",
    "linux/x86_64": "libmerman_ffi.so",
    "windows/x86_64": "merman_ffi.dll",
}
MANIFEST_NAME = "native-assets.json"
MANIFEST_PATH = f"hook/{MANIFEST_NAME}"
CHUNK_BYTES = 1024 * 1024


class NativeAssetsError(RuntimeError):
    pass


def _asset_name(version: str, target: str) -> str:
    return f"merman-flutter-native-{version}-{target.replace('/', '-')}.gz"


def _download_url(
    url: str,
    *,
    redirect: bool = False,
    allow_loopback_http: bool = True,
) -> bool:
    if (
        not isinstance(url, str)
        or not url
        or any(ord(character) < 32 or ord(character) == 127 or character.isspace() for character in url)
    ):
        return False
    try:
        parsed = urlsplit(url)
        _ = parsed.port
    except ValueError:
        return False
    return (
        bool(parsed.hostname)
        and parsed.username is None
        and parsed.password is None
        and "@" not in parsed.netloc
        and (redirect or not parsed.query)
        and not parsed.fragment
        and (parsed.scheme == "https" or (
            allow_loopback_http
            and parsed.scheme == "http"
            and parsed.hostname in {"127.0.0.1", "localhost", "::1"}
        ))
    )


class _PublicAssetRedirectHandler(HTTPRedirectHandler):
    @staticmethod
    def _validate_redirect(req, fp, target: str) -> str:
        try:
            allow_loopback = urlsplit(req.full_url).scheme != "https"
            resolved = urljoin(req.full_url, target)
        except ValueError as error:
            if fp is not None:
                fp.close()
            raise NativeAssetsError("native asset redirected to an unsupported URL") from error
        if not _download_url(resolved, redirect=True, allow_loopback_http=allow_loopback):
            if fp is not None:
                fp.close()
            raise NativeAssetsError("native asset redirected to an unsupported URL")
        return resolved

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        resolved = self._validate_redirect(req, fp, newurl)
        return super().redirect_request(req, fp, code, msg, headers, resolved)

    def http_error_302(self, req, fp, code, msg, headers):
        if "location" in headers:
            location = headers["location"]
        elif "uri" in headers:
            location = headers["uri"]
        else:
            location = None
        if location is not None:
            self._validate_redirect(req, fp, location)
        return super().http_error_302(req, fp, code, msg, headers)

    http_error_301 = http_error_303 = http_error_307 = http_error_308 = http_error_302


def _open_public_url(url: str, *, timeout: int = 60):
    return build_opener(_PublicAssetRedirectHandler()).open(url, timeout=timeout)


def validate_manifest(
    manifest: object, *, version: str | None = None,
    source_sha: str | None = None, source_tree: str | None = None,
    base_url: str | None = None,
) -> dict:
    if not isinstance(manifest, dict) or manifest.get("schema_version") != 1:
        raise NativeAssetsError("unsupported Flutter native manifest schema")
    if manifest.get("package") != "merman":
        raise NativeAssetsError("Flutter native manifest package identity differs")
    for field, expected in (("version", version), ("source_sha", source_sha), ("source_tree", source_tree)):
        value = manifest.get(field)
        pattern = r"[0-9]+\.[0-9]+\.[0-9]+(?:[-+][0-9A-Za-z.+-]+)?" if field == "version" else r"[0-9a-f]{40}"
        if not isinstance(value, str) or not re.fullmatch(pattern, value) or (expected is not None and value != expected):
            raise NativeAssetsError(f"Flutter native manifest {field} identity differs")
    targets = manifest.get("targets")
    if not isinstance(targets, dict) or set(targets) != set(TARGET_LIBRARIES):
        raise NativeAssetsError("Flutter native manifest must contain exactly the supported targets")
    for target, entry in targets.items():
        if not isinstance(entry, dict) or entry.get("asset") != _asset_name(manifest["version"], target):
            raise NativeAssetsError(f"invalid Flutter native asset name: {target}")
        if entry.get("library") != TARGET_LIBRARIES[target]:
            raise NativeAssetsError(f"invalid Flutter native library name: {target}")
        for field in ("sha256", "library_sha256"):
            if not isinstance(entry.get(field), str) or not re.fullmatch(r"[0-9a-f]{64}", entry[field]):
                raise NativeAssetsError(f"invalid Flutter native {field}: {target}")
        for field in ("size", "library_size"):
            if type(entry.get(field)) is not int or entry[field] <= 0:
                raise NativeAssetsError(f"invalid Flutter native {field}: {target}")
        url = entry.get("url")
        if not isinstance(url, str) or not _download_url(url) or urlsplit(url).path.rsplit("/", 1)[-1] != entry["asset"]:
            raise NativeAssetsError(f"invalid Flutter native asset URL: {target}")
        if base_url is not None and url != f"{base_url.rstrip('/')}/{entry['asset']}":
            raise NativeAssetsError(f"Flutter native asset URL identity differs: {target}")
    return manifest


def load_manifest(path: Path, **identity) -> dict:
    try:
        return validate_manifest(json.loads(path.read_bytes()), **identity)
    except (OSError, ValueError) as error:
        raise NativeAssetsError(f"cannot read Flutter native manifest: {error}") from error


def stage(
    native_root: Path, output: Path, *, version: str, source_sha: str,
    source_tree: str, base_url: str,
) -> dict:
    for target, library in TARGET_LIBRARIES.items():
        path = native_root / target / library
        if path.is_symlink() or not path.is_file() or path.stat().st_size == 0:
            raise NativeAssetsError(f"missing regular Flutter native library: {path}")
    if output.exists():
        raise NativeAssetsError(f"native asset staging output already exists: {output}")
    output.mkdir(parents=True)
    manifest = {
        "schema_version": 1, "package": "merman", "version": version,
        "source_sha": source_sha, "source_tree": source_tree, "targets": {},
    }
    for target, library in TARGET_LIBRARIES.items():
        asset = _asset_name(version, target)
        path = output / asset
        library_digest = hashlib.sha256()
        library_size = 0
        with (native_root / target / library).open("rb") as source, path.open("xb") as raw:
            with gzip.GzipFile(filename="", fileobj=raw, mode="wb", compresslevel=6, mtime=0) as compressed:
                for chunk in iter(lambda: source.read(CHUNK_BYTES), b""):
                    library_digest.update(chunk)
                    library_size += len(chunk)
                    compressed.write(chunk)
        digest = sha256_file(path)
        manifest["targets"][target] = {
            "asset": asset, "library": library,
            "url": f"{base_url.rstrip('/')}/{asset}",
            "sha256": digest, "size": path.stat().st_size,
            "library_sha256": library_digest.hexdigest(), "library_size": library_size,
        }
    validate_manifest(manifest)
    (output / MANIFEST_NAME).write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    return manifest


def _verify_stream(stream, entry: dict, *, output=None) -> None:
    digest, size = hashlib.sha256(), 0
    while chunk := stream.read(min(CHUNK_BYTES, entry["size"] - size + 1)):
        size += len(chunk)
        if size > entry["size"]:
            raise NativeAssetsError(f"native asset size differs: {entry['asset']}")
        digest.update(chunk)
        if output is not None:
            output.write(chunk)
    if size != entry["size"] or digest.hexdigest() != entry["sha256"]:
        raise NativeAssetsError(f"native asset digest or size differs: {entry['asset']}")


def verify_assets(manifest: dict, assets_root: Path) -> None:
    validate_manifest(manifest)
    for entry in manifest["targets"].values():
        path = assets_root / entry["asset"]
        if path.is_symlink() or not path.is_file():
            raise NativeAssetsError(f"missing regular native asset: {path}")
        with path.open("rb") as stream:
            _verify_stream(stream, entry)


def verify_public(manifest: dict) -> None:
    validate_manifest(manifest)
    for entry in manifest["targets"].values():
        allow_loopback = urlsplit(entry["url"]).scheme != "https"
        try:
            with _open_public_url(entry["url"], timeout=60) as response:
                final_url = response.geturl() if hasattr(response, "geturl") else getattr(response, "url", None)
                if (
                    not isinstance(final_url, str)
                    or not _download_url(final_url, redirect=True, allow_loopback_http=allow_loopback)
                ):
                    raise NativeAssetsError("native asset redirected to an unsupported URL")
                _verify_stream(response, entry)
        except OSError as error:
            raise NativeAssetsError(f"cannot read public native asset {entry['asset']}: {error}") from error


def materialize(manifest: dict, assets_root: Path, native_root: Path, target: str) -> Path:
    validate_manifest(manifest)
    if target not in TARGET_LIBRARIES or target not in manifest["targets"]:
        raise NativeAssetsError(f"unsupported Flutter native target: {target}")
    entry = manifest["targets"][target]
    asset_path = assets_root / entry["asset"]
    if assets_root.is_symlink() or asset_path.is_symlink() or not asset_path.is_file():
        raise NativeAssetsError(f"missing regular native asset: {asset_path}")
    library_path = native_root / target / entry["library"]
    for directory in (native_root, library_path.parent.parent, library_path.parent):
        if directory.is_symlink():
            raise NativeAssetsError(f"symlink native library directory: {directory}")
    part_path = library_path.with_name(library_path.name + ".part")
    for path in (library_path, part_path):
        if path.exists() or path.is_symlink():
            raise NativeAssetsError(f"native library output already exists: {path}")
    try:
        with asset_path.open("rb") as source:
            _verify_stream(source, entry)
            source.seek(0)
            library_path.parent.mkdir(parents=True, exist_ok=True)
            output = part_path.open("xb")
            try:
                with output, gzip.GzipFile(fileobj=source, mode="rb") as library:
                    _verify_stream(library, {
                        "asset": entry["library"], "size": entry["library_size"],
                        "sha256": entry["library_sha256"],
                    }, output=output)
                os.link(part_path, library_path)
            finally:
                part_path.unlink(missing_ok=True)
    except (OSError, EOFError, zlib.error) as error:
        raise NativeAssetsError(f"cannot materialize Flutter native library {target}: {error}") from error
    return library_path


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    freeze = commands.add_parser("stage")
    freeze.add_argument("--native-root", type=Path, required=True)
    freeze.add_argument("--output", type=Path, required=True)
    freeze.add_argument("--base-url", required=True)
    for flag in ("version", "source-sha", "source-tree"):
        freeze.add_argument(f"--{flag}", required=True)
    for command in ("verify", "verify-public", "list", "materialize"):
        child = commands.add_parser(command)
        child.add_argument("--manifest", type=Path, required=True)
        child.add_argument("--base-url", help="Require the exact release URL prefix.")
        for flag in ("version", "source-sha", "source-tree"):
            child.add_argument(f"--{flag}")
        if command in {"verify", "materialize"}:
            child.add_argument("--assets-root", type=Path, required=True)
        if command == "materialize":
            child.add_argument("--native-root", type=Path, required=True)
            child.add_argument("--target", required=True)
    args = parser.parse_args(argv)
    try:
        if args.command == "stage":
            stage(args.native_root, args.output, version=args.version, source_sha=args.source_sha,
                  source_tree=args.source_tree, base_url=args.base_url)
        else:
            manifest = load_manifest(args.manifest, version=args.version, source_sha=args.source_sha,
                                     source_tree=args.source_tree, base_url=args.base_url)
            if args.command == "verify":
                verify_assets(manifest, args.assets_root)
            elif args.command == "verify-public":
                verify_public(manifest)
            elif args.command == "materialize":
                materialize(manifest, args.assets_root, args.native_root, args.target)
            else:
                print("\n".join(entry["asset"] for entry in manifest["targets"].values()))
    except (NativeAssetsError, OSError) as error:
        print(f"Flutter native assets: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
