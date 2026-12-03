#!/usr/bin/env python3
"""Reconcile a Flutter package archive with an existing pub.dev release.

pub.dev publishes a tarball produced by Dart, while this repository transports
the package through a deterministic safety archive.  Compare validated member
paths, executable bits, sizes, and bytes instead of comparing tar metadata.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import tarfile
import urllib.error
import urllib.parse
import urllib.request
import zlib

from scripts import flutter_release_archive as archive_contract


MAX_JSON_BYTES = 16 * 1024 * 1024


class PubReconciliationError(RuntimeError):
    """The local Flutter package cannot be reconciled with pub.dev."""


def _require_https_url(url: object, *, label: str) -> str:
    if (
        not isinstance(url, str)
        or not url
        or any(ord(character) < 32 or ord(character) == 127 or character.isspace() for character in url)
    ):
        raise PubReconciliationError(f"{label} must be a valid HTTPS URL")
    try:
        parsed = urllib.parse.urlsplit(url)
        _ = parsed.port
    except ValueError as error:
        raise PubReconciliationError(f"{label} is not a valid URL: {error}") from error
    if (
        parsed.scheme != "https"
        or not parsed.hostname
        or parsed.username is not None
        or parsed.password is not None
        or "@" in parsed.netloc
    ):
        raise PubReconciliationError(f"{label} must use HTTPS without embedded credentials")
    return url


class _HttpsRedirectHandler(urllib.request.HTTPRedirectHandler):
    @staticmethod
    def _validate_redirect(req, fp, target: str) -> str:
        try:
            resolved = urllib.parse.urljoin(req.full_url, target)
            return _require_https_url(resolved, label="pub.dev redirect URL")
        except (ValueError, PubReconciliationError) as error:
            if fp is not None:
                fp.close()
            if isinstance(error, PubReconciliationError):
                raise
            raise PubReconciliationError(
                f"pub.dev redirect URL is not a valid URL: {error}"
            ) from error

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


def _default_opener():
    return urllib.request.build_opener(_HttpsRedirectHandler()).open


def _check_response_url(response, *, label: str) -> None:
    final_url = response.geturl() if hasattr(response, "geturl") else getattr(response, "url", None)
    if final_url is not None:
        _require_https_url(final_url, label=label)


def _read_bounded_json(response, *, max_bytes: int | None = None, label: str) -> object:
    limit = MAX_JSON_BYTES if max_bytes is None else max_bytes
    if type(limit) is not int or limit <= 0:
        raise PubReconciliationError(f"{label} size limit must be a positive integer")
    chunks: list[bytes] = []
    total = 0
    while True:
        remaining = limit - total + 1
        chunk = response.read(min(1024 * 1024, remaining))
        if not chunk:
            break
        total += len(chunk)
        if total > limit:
            raise PubReconciliationError(f"{label} exceeds the {limit} byte size limit")
        chunks.append(chunk)
    return json.loads(b"".join(chunks).decode("utf-8"))


def _canonical_members(
    path: Path,
    *,
    limits: archive_contract.ArchiveLimits = archive_contract.DEFAULT_LIMITS,
) -> dict[str, tuple[int, int, str]]:
    decompressed_limit = limits.max_total_bytes + limits.max_metadata_bytes
    try:
        with archive_contract._open_regular(path, "Flutter archive") as compressed:
            if os.fstat(compressed.fileno()).st_size > limits.max_archive_bytes:
                raise PubReconciliationError(f"archive exceeds the compressed size budget: {path}")

            members: dict[str, tuple[int, int, str]] = {}
            portable: dict[str, str] = {}
            total = 0
            with gzip.GzipFile(fileobj=compressed, mode="rb") as uncompressed:
                bounded = archive_contract._LimitedReader(uncompressed, decompressed_limit)
                with tarfile.open(mode="r|", fileobj=bounded) as package:
                    for index, member in enumerate(package, start=1):
                        if index > limits.max_members:
                            raise PubReconciliationError("archive exceeds the member-count budget")
                        name = member.name.rstrip("/")
                        if not name:
                            raise PubReconciliationError("archive contains an empty member path")
                        name = archive_contract._validate_path(name, limits)
                        key = archive_contract._portable_key(name)
                        previous = portable.get(key)
                        if previous is not None:
                            raise PubReconciliationError(
                                f"archive contains duplicate or colliding path {previous!r}/{name!r}"
                            )
                        portable[key] = name

                        if member.isdir():
                            continue
                        if not member.isreg() or getattr(member, "sparse", None):
                            raise PubReconciliationError(
                                f"archive member is not a regular file: {member.name!r}"
                            )
                        if member.mode & 0o7000:
                            raise PubReconciliationError(
                                f"archive member has special permissions: {member.name!r}"
                            )
                        if member.size < 0 or member.size > limits.max_member_bytes:
                            raise PubReconciliationError(
                                f"archive member exceeds the size budget: {name!r}"
                            )
                        total += member.size
                        if total > limits.max_total_bytes:
                            raise PubReconciliationError("archive exceeds the uncompressed size budget")
                        source = package.extractfile(member)
                        if source is None:
                            raise PubReconciliationError(f"cannot read archive member {name!r}")
                        digest = hashlib.sha256()
                        remaining = member.size
                        with source:
                            while remaining:
                                chunk = source.read(min(1024 * 1024, remaining))
                                if not chunk:
                                    raise PubReconciliationError(
                                        f"archive member ended early: {name!r}"
                                    )
                                digest.update(chunk)
                                remaining -= len(chunk)
                        members[name] = (
                            1 if member.mode & 0o111 else 0,
                            member.size,
                            digest.hexdigest(),
                        )
        if not members:
            raise PubReconciliationError("archive contains no regular files")
        return members
    except PubReconciliationError:
        raise
    except (
        OSError,
        tarfile.TarError,
        EOFError,
        zlib.error,
        archive_contract.FlutterReleaseArchiveError,
    ) as error:
        raise PubReconciliationError(f"cannot inspect Flutter archive {path}: {error}") from error


def reconcile(
    archive_path: Path,
    package: str,
    version: str,
    *,
    opener=None,
    max_json_bytes: int | None = None,
) -> str:
    """Return ``exact`` or ``missing``; reject an existing byte mismatch."""
    if archive_path.is_symlink() or not archive_path.is_file():
        raise PubReconciliationError(f"Flutter candidate archive is missing or unsafe: {archive_path}")
    archive_path = archive_path.resolve()
    local_members = _canonical_members(archive_path)
    open_url = opener if opener is not None else _default_opener()
    encoded = urllib.parse.quote(package, safe="")
    api_url = _require_https_url(f"https://pub.dev/api/packages/{encoded}", label="pub.dev API URL")
    request = urllib.request.Request(
        api_url,
        headers={"User-Agent": "merman-release-operator/1"},
    )
    try:
        with open_url(request, timeout=30) as response:
            _check_response_url(response, label="pub.dev API URL")
            payload = _read_bounded_json(
                response,
                max_bytes=max_json_bytes,
                label="pub.dev metadata response",
            )
    except PubReconciliationError:
        raise
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return "missing"
        raise PubReconciliationError(
            f"pub.dev returned HTTP {error.code} for package {package}"
        ) from error
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as error:
        raise PubReconciliationError(f"cannot observe pub.dev package {package}: {error}") from error
    if not isinstance(payload, dict) or not isinstance(payload.get("versions"), list):
        raise PubReconciliationError("pub.dev response has no versions list")
    release = next(
        (item for item in payload["versions"] if isinstance(item, dict) and item.get("version") == version),
        None,
    )
    if release is None:
        return "missing"
    archive_url = _require_https_url(release.get("archive_url"), label="pub.dev archive_url")
    with tempfile.TemporaryDirectory(prefix="merman-pub-registry-") as temp_dir:
        registry_archive = Path(temp_dir) / "registry.tar.gz"
        _download_with_opener(archive_url, registry_archive, open_url)
        registry_members = _canonical_members(registry_archive)
    if local_members != registry_members:
        raise PubReconciliationError(
            f"pub.dev archive contents differ for {package} {version}"
        )
    return "exact"


def _download_with_opener(
    url: str,
    destination: Path,
    opener=None,
    *,
    max_bytes: int = archive_contract.DEFAULT_LIMITS.max_archive_bytes,
) -> None:
    if type(max_bytes) is not int or max_bytes <= 0:
        raise PubReconciliationError("pub.dev archive size limit must be a positive integer")
    url = _require_https_url(url, label="pub.dev archive_url")
    open_url = opener if opener is not None else _default_opener()
    request = urllib.request.Request(
        url,
        headers={"User-Agent": "merman-release-operator/1"},
    )
    try:
        with open_url(request, timeout=60) as response, destination.open("wb") as output:
            _check_response_url(response, label="pub.dev archive_url")
            total = 0
            while chunk := response.read(min(1024 * 1024, max_bytes - total + 1)):
                total += len(chunk)
                if total > max_bytes:
                    raise PubReconciliationError(
                        "pub.dev archive exceeds the compressed size budget"
                    )
                output.write(chunk)
    except PubReconciliationError:
        raise
    except (OSError, urllib.error.HTTPError) as error:
        raise PubReconciliationError(f"cannot download pub.dev archive: {error}") from error


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--package", required=True)
    parser.add_argument("--version", required=True)
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        state = reconcile(args.archive, args.package, args.version)
    except (OSError, PubReconciliationError) as error:
        print(f"reconcile_pub_package.py: {error}", file=sys.stderr)
        return 1
    print(state)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
