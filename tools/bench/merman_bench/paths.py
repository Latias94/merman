"""Identify output aliases and occupied paths before writing benchmark evidence."""

from __future__ import annotations

from collections.abc import Iterable
from pathlib import Path


def paths_collide(path: Path, *others: Path | None) -> bool:
    resolved = path.resolve()
    for other in others:
        if other is None:
            continue
        if resolved == other.resolve():
            return True
        try:
            if path.samefile(other):
                return True
        except FileNotFoundError:
            continue
    return False


def first_existing_path(paths: Iterable[Path]) -> Path | None:
    """Find an occupied path, including a symlink with a missing target."""
    for path in paths:
        try:
            path.lstat()
        except FileNotFoundError:
            continue
        return path
    return None
