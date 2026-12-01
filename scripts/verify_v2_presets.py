#!/usr/bin/env python3
"""Merman Theme v2 Preset & Contract Verifier.

Delegates all OKLCH role derivation, WCAG 2.1 contrast gates, font portability
checks, perceptual OKLab uniqueness checks, and golden color comparison to the
single-source-of-truth Rust verifier in `merman-theme-contract`.
"""

from __future__ import annotations

import pathlib
import subprocess
import sys


def main() -> int:
    repo_root = pathlib.Path(__file__).resolve().parent.parent
    command = [
        "cargo",
        "run",
        "--locked",
        "--quiet",
        "-p",
        "merman-theme-contract",
        "--features",
        "presets",
        "--example",
        "verify_v2_presets",
        "--",
        *sys.argv[1:],
    ]
    completed = subprocess.run(command, cwd=repo_root)
    return completed.returncode


if __name__ == "__main__":
    raise SystemExit(main())
