"""Typed Theme v2 authoring over a one-shot or reusable Merman client."""

from __future__ import annotations

import json
from collections.abc import Mapping
from typing import TYPE_CHECKING, Literal, Optional, TypedDict, Union, cast

from .. import Merman, MermanEngine, MermanOperationRequestV4

if TYPE_CHECKING:
    from .. import MermanOperationControl


ThemeAppearance = Literal["light", "dark"]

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


class ThemeDocumentV2(_ThemeDocumentFields):
    """Editable document. The native compiler validates nested authoring fields."""

    schema_version: Literal[2]


class _FamilyTheme(TypedDict):
    roles: dict[str, object]
    data: dict[str, object]
    typography: dict[str, object]
    form: dict[str, object]
    elevation: dict[str, object]
    node_ordinal_palette: bool


class _ThemeOverrides(TypedDict, total=False):
    family_overrides: dict[str, _FamilyTheme]


class ResolvedThemeV2(_FamilyTheme, _ThemeOverrides):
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


class ThemeResolutionSuccess(TypedDict):
    ok: Literal[True]
    resolved: ResolvedThemeV2
    notices: list[ThemeNotice]


class ThemeResolutionError(TypedDict):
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
) -> ThemeDocumentV2:
    """Return an editable built-in Theme v2 document with all its appearances."""
    return cast(
        ThemeDocumentV2,
        _execute_json(client, "export-theme-preset", preset_id, control=control),
    )


def resolve_theme(
    client: _Client,
    document: Union[Mapping[str, object], str],
    *,
    appearance: Optional[ThemeAppearance] = None,
    auto_fix_contrast: Optional[bool] = None,
    control: Optional[MermanOperationControl] = None,
) -> ThemeResolution:
    """Resolve a theme; pass original JSON text for document-relative diagnostics."""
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
    source = json.dumps(request, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    return cast(
        ThemeResolution,
        _execute_json(client, "resolve-theme", source, control=control),
    )


__all__ = [
    "ResolvedThemeV2",
    "ThemeAppearance",
    "ThemeDocumentV2",
    "ThemeNotice",
    "ThemeResolution",
    "ThemeResolutionError",
    "ThemeResolutionSuccess",
    "export_theme_preset",
    "resolve_theme",
]
