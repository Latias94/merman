"""Typed Theme v2 authoring over a one-shot or reusable Merman client."""

from __future__ import annotations

import json
from collections.abc import Mapping
from typing import Literal, Optional, TypedDict, Union, cast

from .. import Merman, MermanEngine, MermanOperationControl, MermanOperationRequestV4


ThemeAppearance = Literal["light", "dark"]
ThemeContrastGrade = Literal["warning", "AA", "AAA"]

_ThemeDocumentFields = TypedDict(
    "_ThemeDocumentFields",
    {
        "$schema": str,
        "id": str,
        "name": str,
        "description": str,
        "category": Literal["reading", "editor", "art", "custom"],
        "extends": str,
        "default_appearance": ThemeAppearance,
        "seed": dict[str, str],
        "roles": dict[str, object],
        "typography": dict[str, object],
        "form": dict[str, object],
        "appearances": dict[ThemeAppearance, dict[str, object]],
        "overrides": list[dict[str, object]],
    },
    total=False,
)


class ThemeDocument(_ThemeDocumentFields):
    """Editable document. The native compiler validates nested authoring fields."""

    schema_version: Literal[2]


class ThemeContrastRow(TypedDict):
    """Measured WCAG contrast ratio for one semantic foreground/background pair."""

    foreground: str
    background: str
    ratio: float


class _ThemeResolutionDocuments(TypedDict, total=False):
    expanded_document: ThemeDocument
    fixed_document: ThemeDocument


class _FamilyTheme(TypedDict):
    roles: dict[str, object]
    data: dict[str, object]
    typography: dict[str, object]
    form: dict[str, object]
    elevation: dict[str, object]
    node_ordinal_palette: bool


class _ThemeOverrides(TypedDict, total=False):
    family_overrides: dict[str, _FamilyTheme]


class ResolvedTheme(_FamilyTheme, _ThemeOverrides):
    """Fully compiled Theme v2 token set for one concrete appearance, including family overrides."""

    id: Optional[str]
    appearance: ThemeAppearance
    canvas: dict[str, object]


class _LowContrast(TypedDict):
    kind: Literal["low_contrast"]
    foreground: str
    background: str
    ratio: float
    minimum: float


class _ContrastAdjusted(TypedDict):
    kind: Literal["contrast_adjusted"]
    foreground: str
    color: str


class _AppearancePolarityFamily(TypedDict, total=False):
    family: str


class _AppearancePolarityMismatch(_AppearancePolarityFamily):
    kind: Literal["appearance_polarity_mismatch"]
    appearance: ThemeAppearance


ThemeNotice = Union[_LowContrast, _ContrastAdjusted, _AppearancePolarityMismatch]


class ThemeResolutionSuccess(_ThemeResolutionDocuments):
    """Successful Theme v2 compilation payload containing resolved tokens, notices, and contrast audit."""

    ok: Literal[True]
    resolved: ResolvedTheme
    notices: list[ThemeNotice]
    contrast_grade: ThemeContrastGrade
    contrast_rows: list[ThemeContrastRow]


class ThemeResolutionError(TypedDict):
    """Structured syntax or validation failure returned when Theme v2 compilation rejects a document."""

    ok: Literal[False]
    path: Optional[str]
    line: Optional[int]
    column: Optional[int]
    message: str


ThemeResolution = Union[ThemeResolutionSuccess, ThemeResolutionError]
_Client = Union[Merman, MermanEngine]


def _normalize_json_value(value: object) -> object:
    if isinstance(value, Mapping):
        return {key: _normalize_json_value(item) for key, item in value.items()}
    if isinstance(value, list):
        return [_normalize_json_value(item) for item in value]
    if isinstance(value, tuple):
        return [_normalize_json_value(item) for item in value]
    return value


def _execute_json(
    client: _Client,
    operation_id: str,
    source: str,
    control: Optional[MermanOperationControl] = None,
) -> object:
    result = client.execute(MermanOperationRequestV4(
        operation_id=operation_id,
        source=source,
        uri=None,
        options_json=None,
        control=control,
    ))
    return json.loads(bytes(result.data))


def export_theme_preset(
    client: _Client,
    preset_id: str,
    *,
    control: Optional[MermanOperationControl] = None,
) -> ThemeDocument:
    """Return an editable built-in Theme v2 document with all its appearances."""
    return cast(
        ThemeDocument,
        _execute_json(client, "export-theme-preset", preset_id, control=control),
    )


def resolve_theme(
    client: _Client,
    document: Union[Mapping[str, object], str],
    *,
    appearance: Optional[ThemeAppearance] = None,
    auto_fix_contrast: Optional[bool] = None,
    expand: bool = False,
    control: Optional[MermanOperationControl] = None,
) -> ThemeResolution:
    """Resolve a theme, optionally expanding its inherited document fields.

    Pass original JSON text for document-relative diagnostics.
    """
    if isinstance(document, str):
        request: dict[str, object] = {"document": document}
    elif isinstance(document, Mapping):
        request = {"document": _normalize_json_value(document)}
    else:
        raise TypeError("theme document must be a mapping or JSON text")
    if appearance is not None:
        request["appearance"] = appearance
    if auto_fix_contrast is not None:
        request["auto_fix_contrast"] = auto_fix_contrast
    if expand:
        request["expand"] = True
    source = json.dumps(request, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    return cast(
        ThemeResolution,
        _execute_json(client, "resolve-theme", source, control=control),
    )


__all__ = [
    "ResolvedTheme",
    "ThemeAppearance",
    "ThemeContrastGrade",
    "ThemeContrastRow",
    "ThemeDocument",
    "ThemeNotice",
    "ThemeResolution",
    "ThemeResolutionError",
    "ThemeResolutionSuccess",
    "export_theme_preset",
    "resolve_theme",
]
