"""Process outcome contracts for the CLI benchmark collector."""

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

from merman_bench import cli


class CliProcessContractsTest(unittest.TestCase):
    def test_windows_job_telemetry_failure_preserves_exit_and_log(self):
        command = [sys.executable, "-c", "import sys; print('render log'); sys.exit(int(sys.argv[1]))"]
        with tempfile.TemporaryDirectory() as folder, ThreadPoolExecutor(max_workers=1) as executor:
            for code, status in ((0, "ok"), (7, "exit_error")):
                job = Mock()
                job.peak_commit_bytes.side_effect = OSError("commit unavailable")
                with (
                    self.subTest(status=status),
                    patch.object(cli, "os", SimpleNamespace(name="nt")),
                    patch.object(cli, "WindowsJob", return_value=job),
                    patch.object(cli, "windows_peak_working_set", return_value=4096),
                    patch.object(cli, "windows_job_cpu", side_effect=OSError("cpu unavailable")),
                ):
                    result = cli.invoke([*command, str(code)], 10, Path(folder), executor)

                self.assertEqual(result["status"], status)
                self.assertEqual(result["returncode"], code)
                self.assertEqual(result["log_tail"], "render log")
                self.assertEqual(result["resources"], {
                    "peak_working_set_bytes": 4096,
                    "job_cpu_error": "cpu unavailable",
                    "peak_job_commit_bytes": None,
                    "peak_job_commit_error": "commit unavailable",
                })
                job.close.assert_called_once_with()
