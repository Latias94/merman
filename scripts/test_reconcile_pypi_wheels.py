#!/usr/bin/env python3
"""Tests for PyPI wheel reconciliation."""

from __future__ import annotations

from email.message import Message
import hashlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from zipfile import ZipFile, ZIP_DEFLATED
from unittest import mock
import urllib.request
import urllib.response

from scripts import reconcile_pypi_wheels as reconcile


def wheel(path: Path, *, name: str = "merman", version: str = "0.8.0a6", payload: bytes = b"wheel") -> None:
    dist_info = "merman-0.8.0a6.dist-info"
    with ZipFile(path, "w", ZIP_DEFLATED) as archive:
        archive.writestr(
            f"{dist_info}/METADATA",
            f"Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n",
        )
        archive.writestr("merman/example.py", payload)


class PyPIWheelReconciliationTests(unittest.TestCase):
    def test_workspace_semver_is_projected_to_pep440(self) -> None:
        self.assertEqual(
            reconcile.normalize_version("0.8.0-alpha.6+Build-1"),
            "0.8.0a6+build.1",
        )

    def response(self, payload: dict):
        return io.BytesIO(json.dumps(payload).encode())

    def test_missing_project_is_safe_to_upload(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "merman-0.8.0a6-py3-none-any.whl"
            wheel(path)

            def opener(*_args, **_kwargs):
                error = reconcile.urllib.error.HTTPError(
                    "url", 404, "missing", {}, io.BytesIO()
                )
                error.close()
                raise error

            self.assertFalse(reconcile.reconcile(Path(temp_dir), "merman", "0.8.0a6", opener=opener))

    def test_exact_existing_wheel_is_accepted(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "merman-0.8.0a6-py3-none-any.whl"
            wheel(path)
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            payload = {"releases": {"0.8.0a6": [{"filename": path.name, "digests": {"sha256": digest}}]}}
            self.assertTrue(
                reconcile.reconcile(
                    Path(temp_dir),
                    "merman",
                    "0.8.0-alpha.6",
                    opener=lambda *_args, **_kwargs: self.response(payload),
                )
            )

    def test_different_existing_wheel_is_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "merman-0.8.0a6-py3-none-any.whl"
            wheel(path)
            payload = {"releases": {"0.8.0a6": [{"filename": path.name, "digests": {"sha256": "0" * 64}}]}}
            with self.assertRaisesRegex(reconcile.PyPIReconciliationError, "checksum mismatch"):
                reconcile.reconcile(
                    Path(temp_dir),
                    "merman",
                    "0.8.0a6",
                    opener=lambda *_args, **_kwargs: self.response(payload),
                )

    def test_existing_wheel_without_digest_is_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "merman-0.8.0a6-py3-none-any.whl"
            wheel(path)
            payload = {
                "releases": {
                    "0.8.0a6": [{"filename": path.name, "digests": {}}]
                }
            }
            with self.assertRaisesRegex(
                reconcile.PyPIReconciliationError,
                "no valid SHA-256 metadata",
            ):
                reconcile.reconcile(
                    Path(temp_dir),
                    "merman",
                    "0.8.0a6",
                    opener=lambda *_args, **_kwargs: self.response(payload),
                )

    def test_extra_registry_wheel_is_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "merman-0.8.0a6-py3-none-any.whl"
            wheel(path)
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            payload = {
                "releases": {
                    "0.8.0a6": [
                        {"filename": path.name, "digests": {"sha256": digest}},
                        {
                            "filename": "merman-0.8.0a6-cp312-cp312-win_amd64.whl",
                            "digests": {"sha256": "1" * 64},
                        },
                    ]
                }
            }
            with self.assertRaisesRegex(
                reconcile.PyPIReconciliationError,
                "outside the local release set",
            ):
                reconcile.reconcile(
                    Path(temp_dir),
                    "merman",
                    "0.8.0a6",
                    opener=lambda *_args, **_kwargs: self.response(payload),
                )

    def test_require_exact_returns_retryable_status_when_registry_is_missing(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "merman-0.8.0a6-py3-none-any.whl"
            wheel(path)
            with mock.patch.object(reconcile, "reconcile", return_value=False):
                status = reconcile.main(
                    [
                        "--directory",
                        temp_dir,
                        "--project",
                        "merman",
                        "--version",
                        "0.8.0a6",
                        "--require-exact",
                    ]
                )
        self.assertEqual(status, 3)

    def test_require_https_url_rejects_insecure_schemes_and_credentials(self) -> None:
        for bad_url in (
            "file:///etc/passwd",
            "http://pypi.org/pypi/merman/json",
            "ftp://pypi.org/pypi/merman/json",
            "https://user:pass@pypi.org/pypi/merman/json",
            "https://@pypi.org/pypi/merman/json",
            "https:///pypi/merman/json",
            "https://pypi.org/pypi/merman/json\r\nX-Test: 1",
        ):
            with self.subTest(url=bad_url):
                with self.assertRaisesRegex(reconcile.PyPIReconciliationError, "HTTPS"):
                    reconcile._require_https_url(bad_url, label="PyPI URL")

    def test_rejects_non_https_redirect_before_fetching_target(self) -> None:
        for bad_location in (
            "http://evil.example/pypi/merman/json",
            "file:///etc/passwd",
            "ftp://evil.example/pypi/merman/json",
            "https://user:pass@pypi.org/pypi/merman/json",
            "https://[invalid",
        ):
            with self.subTest(location=bad_location):
                seen_urls: list[str] = []
                bodies: list[io.BytesIO] = []

                class FakeHttpsHandler(urllib.request.HTTPSHandler):
                    def https_open(self, req):
                        seen_urls.append(req.full_url)
                        headers = Message()
                        headers["Location"] = bad_location
                        body = io.BytesIO(b"")
                        bodies.append(body)
                        response = urllib.response.addinfourl(
                            body, headers, req.full_url, code=302
                        )
                        response.msg = "Found"
                        return response

                class FailDisallowedSchemeHandler(
                    urllib.request.HTTPHandler,
                    urllib.request.FileHandler,
                    urllib.request.FTPHandler,
                ):
                    def http_open(self, req):
                        raise AssertionError(f"unexpected HTTP fetch: {req.full_url}")

                    def file_open(self, req):
                        raise AssertionError(f"unexpected file fetch: {req.full_url}")

                    def ftp_open(self, req):
                        raise AssertionError(f"unexpected FTP fetch: {req.full_url}")

                opener = urllib.request.build_opener(
                    FakeHttpsHandler(),
                    FailDisallowedSchemeHandler(),
                    reconcile._HttpsRedirectHandler(),
                )
                with self.assertRaisesRegex(reconcile.PyPIReconciliationError, "HTTPS|valid URL"):
                    reconcile.fetch_release("merman", opener=opener.open)
                self.assertEqual(seen_urls, ["https://pypi.org/pypi/merman/json"])
                self.assertTrue(bodies and bodies[0].closed)

    def test_rejects_oversized_json_metadata_response(self) -> None:
        oversized = io.BytesIO(json.dumps({"releases": {}, "pad": "x" * 256}).encode())
        with mock.patch.object(reconcile, "MAX_JSON_BYTES", 64):
            with self.assertRaisesRegex(reconcile.PyPIReconciliationError, "size limit"):
                reconcile.fetch_release(
                    "merman",
                    opener=lambda *_args, **_kwargs: oversized,
                )

    def test_rejects_non_positive_json_size_limits(self) -> None:
        for bad_limit in (0, -1, -2):
            with self.subTest(max_json_bytes=bad_limit):
                with self.assertRaisesRegex(reconcile.PyPIReconciliationError, "positive integer"):
                    reconcile.fetch_release(
                        "merman",
                        opener=lambda *_args, **_kwargs: self.response({"releases": {}}),
                        max_json_bytes=bad_limit,
                    )


if __name__ == "__main__":
    unittest.main()
