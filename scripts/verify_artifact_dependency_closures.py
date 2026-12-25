#!/usr/bin/env python3
"""Verify runtime and selected normal/build closures for exact artifact profiles."""

from __future__ import annotations

import argparse
from collections.abc import Callable, Iterable, Mapping, Sequence
from dataclasses import dataclass
from functools import lru_cache
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib

from artifact_profile_recipe import (
    DEFAULT_DESCRIPTOR,
    REPO_ROOT,
    ArtifactProfileError,
    CargoArtifactRecipe,
    load_artifact_profiles,
    rustc_host_target,
)


HOST_CLOSURE_REFERENCE_TARGET = "x86_64-unknown-linux-gnu"
LINUX_REFERENCE_SCOPE = "linux-reference"
PROFILE_TARGET_SCOPE = "profile-target"
RESOLVED_REPO_ROOT = REPO_ROOT.resolve()
NATIVE_BINDING_PROFILE_IDS = frozenset(
    {
        "android-native",
        "apple-uniffi-native",
        "c-abi-native",
        "flutter-android-native",
        "flutter-desktop-native",
        "flutter-ios-native",
        "python-uniffi-native",
        "rust-bindings-core-native-sdk",
    }
)
NATIVE_BINDING_FORBIDDEN_PACKAGES = (
    "cargo_metadata",
    "clap",
    "clap_complete",
    "hickory-resolver",
    "merman-cli",
    "rayon",
    "reqwest",
    "tokio",
    "uniffi_bindgen",
    "uniffi_parse_rs",
)
TREE_SITTER_FORBIDDEN_PACKAGES = (
    "tree-sitter",
    "tree-sitter-language",
    "tree-sitter-mermaid",
)
TREE_SITTER_ALLOWED_PROFILE_IDS = frozenset(
    {
        "lsp-library",
        "lsp-stdio-release",
    }
)
MATH_FREE_SVG_PROFILE_IDS = frozenset({
    "rust-native-svg", "rust-render-native-svg", "rust-static-svg",
    "rustdoc-static-svg",
})
FULL_SHOAL_PROFILE_IDS = NATIVE_BINDING_PROFILE_IDS | MATH_FREE_SVG_PROFILE_IDS | {
    "rust-native-sdk",
    *(f"sdk-{kind}-{flavor}" for kind in ("native", "wasi") for flavor in ("standard", "math", "full")),
}
MATH_BACKEND_PACKAGES = (
    "ratex-font", "ratex-font-loader", "ratex-katex-fonts", "ratex-layout",
    "ratex-lexer", "ratex-parser", "ratex-svg", "ratex-types",
)
DAGRE_PACKAGES = ("dugong", "dugong-graphlib")
FAMILY_RENDER_PACKAGES = (
    "merman-render-charts", "merman-render-flow", "merman-render-graph",
    "merman-render-sequence", "merman-render-structured",
)
UPSTREAM_RENDERER_PACKAGES = frozenset({"krilla", "krilla-svg", "resvg", "usvg"})
UNIVERSALLY_FORBIDDEN_PACKAGES = frozenset({"ttf-parser"})
SVG_FONT_BACKEND = "merman-usvg"
RASTER_BACKEND_PACKAGES = frozenset({"merman-resvg", SVG_FONT_BACKEND})
PDF_BACKEND_PACKAGES = RASTER_BACKEND_PACKAGES | {"merman-krilla", "merman-krilla-svg"}
FONTTIDE_PROFILE_SELECTORS = {
    "rust-fonttide-core": (),
    "rust-fonttide-platform-query": ("platform-query",),
    "rust-fonttide-system-scan": ("system-scan",),
}
FONTTIDE_CORE_DEPENDENCIES = frozenset({"read-fonts", "sha2", "unicase"})
FONTTIDE_CORE_ALLOWED_PROC_MACROS = frozenset({"bytemuck_derive", "yoke-derive", "zerofrom-derive"})
FONTTIDE_FS = frozenset({"fs"})
FONTTIDE_SCAN = FONTTIDE_FS | {"system-scan"}
FONTTIDE_PLATFORM = FONTTIDE_FS | {"cluster-fallback", "platform-query"}
FONTTIDE_ARTIFACT_FEATURES = {
    "rust-fonttide-core": frozenset(),
    "rust-fonttide-system-scan": FONTTIDE_SCAN,
    "rust-fonttide-platform-query": FONTTIDE_PLATFORM,
    "cli-native-fonts": FONTTIDE_FS,
    "cli-release": FONTTIDE_PLATFORM | FONTTIDE_SCAN,
    "c-abi-native": FONTTIDE_SCAN,
    "rust-all": FONTTIDE_SCAN,
    "rust-bindings-core-native-sdk": FONTTIDE_SCAN,
    "rust-export-native-fonts": FONTTIDE_FS,
    "rust-native-sdk": FONTTIDE_SCAN,
    **{
        f"sdk-{kind}-{variant}": FONTTIDE_FS
        for kind in ("native", "wasi") for variant in ("full", "math", "standard")
    },
}
FONTTIDE_CLUSTER_PACKAGES = frozenset({
    "harfrust", "unicode-bidi-mirroring", "unicode-general-category", "unicode-normalization",
})
FONTTIDE_PLATFORM_PACKAGES = {
    "aarch64-apple-darwin": frozenset({"objc2-core-foundation", "objc2-core-text"}),
    "aarch64-apple-ios": frozenset({"objc2-core-foundation", "objc2-core-text"}),
    "aarch64-linux-android": frozenset({"libloading"}),
    "x86_64-pc-windows-msvc": frozenset({"windows", "windows-core"}),
    "x86_64-unknown-freebsd": frozenset({"libloading"}),
    "x86_64-unknown-linux-gnu": frozenset({"libloading"}),
}
FONTTIDE_OPTIONAL_PACKAGES = FONTTIDE_CLUSTER_PACKAGES.union(*FONTTIDE_PLATFORM_PACKAGES.values())


@dataclass(frozen=True)
class PackageFeatureExclusion:
    package: str
    features: tuple[str, ...]


@dataclass(frozen=True)
class ClosureClaim:
    claim_id: str
    profile_id: str
    required_packages: tuple[str, ...]
    forbidden_packages: tuple[str, ...]
    forbidden_features: tuple[PackageFeatureExclusion, ...] = ()
    forbidden_package_prefixes: tuple[str, ...] = ()


@dataclass(frozen=True)
class VerificationCase:
    recipe: CargoArtifactRecipe
    claim: ClosureClaim
    target: str
    normal_build_claim: ClosureClaim | None = None

    @property
    def closure_scope(self) -> str:
        if self.recipe.build_target_kind == "host":
            return LINUX_REFERENCE_SCOPE
        return PROFILE_TARGET_SCOPE


@dataclass(frozen=True)
class DependencyClosure:
    features_by_package_identity: Mapping[
        tuple[str, str, str], frozenset[str]
    ]
    proc_macro_packages: frozenset[str]
    direct_normal_packages: frozenset[str]

    @property
    def packages(self) -> frozenset[str]:
        return frozenset(name for name, _version, _source in self.features_by_package_identity)

    @property
    def features_by_package(self) -> Mapping[str, frozenset[str]]:
        merged: dict[str, set[str]] = {}
        for (name, _version, _source), package_features in self.features_by_package_identity.items():
            merged.setdefault(name, set()).update(package_features)
        return {
            name: frozenset(package_features)
            for name, package_features in sorted(merged.items())
        }


@dataclass(frozen=True)
class ClosureObservation:
    profile_id: str
    build_target_kind: str
    closure_scope: str
    closure_target: str
    package_count: int
    dependency_scope: str = "runtime"


class ClosureVerificationError(RuntimeError):
    """One or more exact artifact closure claims failed."""


CommandRunner = Callable[[Sequence[str]], subprocess.CompletedProcess[str]]
ProbePreparer = Callable[[VerificationCase, Path], Path]


def _sdk_claim(kind: str, variant: str) -> ClosureClaim:
    """Keep the six SDK recipes on the existing package/feature boundary checker."""
    profile_id = f"sdk-{kind}-{variant}"
    root = "merman-ffi" if kind == "native" else "merman-wasi"
    elk = ("merman-elk-layered", "merman-layout-elk")
    math = ("ratex-katex-fonts", "ratex-layout", "ratex-parser", "ratex-types")
    required = [root, "merman-bindings-core", "merman", "merman-core", "merman-core-flow", "merman-core-graph",
                "merman-core-sequence", "merman-core-structured", "merman-render",
                *FAMILY_RENDER_PACKAGES, "merman-export", "manatee", "fontdb"]
    forbidden = list(NATIVE_BINDING_FORBIDDEN_PACKAGES)
    omitted_features = []
    if variant == "full":
        required.extend(elk)
    else:
        forbidden.extend(elk)
        omitted_features.append("layout-elk")
    if variant == "standard":
        forbidden.extend(math)
        omitted_features.append("math")
    else:
        required.extend(math)
    exclusions = [
        PackageFeatureExclusion(package, tuple(omitted_features))
        for package in (root, "merman-bindings-core", "merman", "merman-render")
        if omitted_features
    ]
    if kind == "wasi":
        forbidden.extend((
            "async-std", "async-io", "chrono", "fontconfig-parser", "fontique",
            "getrandom", "hyper", "jiff", "mio", "native-tls", "rustls", "socket2",
            "ureq", "web-time",
        ))
        host_features = (
            "platform-font-query", "native-runtime", "network-icons",
            "system-clock", "system-fonts", "system-random", "system-timezone", "system-timing",
        )
        exclusions.extend(
            PackageFeatureExclusion(package, host_features)
            for package in (root, "merman-bindings-core", "merman", "merman-core",
                            "merman-render", "merman-export")
        )
        exclusions.append(PackageFeatureExclusion(SVG_FONT_BACKEND, ("system-fonts",)))
        if variant == "standard":
            exclusions.append(PackageFeatureExclusion("fontdb", ("fontconfig", "fs", "memmap")))
    else:
        exclusions.append(PackageFeatureExclusion(SVG_FONT_BACKEND, ("memmap-fonts", "system-fonts")))
    return ClosureClaim(
        claim_id=f"{profile_id}-capability-and-runtime-boundary",
        profile_id=profile_id,
        required_packages=tuple(required),
        forbidden_packages=tuple(forbidden),
        forbidden_features=tuple(exclusions),
    )


LEAN_PROFILE_IDS = frozenset({
    "rust-lean-flowchart-compact-svg",
    "rust-lean-flowchart-draw-list",
    "web-slim-flowchart",
    "web-slim-sequence",
})

LEAN_FORBIDDEN_PACKAGES = (
    "cssparser", "granit-parser", "html5ever", "htmlize", "idna", "idna_adapter", "json5",
    "markup5ever", "phf", "pulldown-cmark", "pulldown-cmark-escape", "quick-xml",
    "roughr-merman", "serde-saphyr", "serde_yaml", "sha2", "string_cache",
    "string_cache_codegen", "unsafe-libyaml", "url", "web_atoms",
    "yaml-rust", "yaml-rust2",
    "merman-export", "merman-core-graph", "merman-core-structured",
    "merman-render-charts", "merman-render-graph", "merman-render-structured",
    *DAGRE_PACKAGES, "manatee", "merman-layout-elk", "merman-elk-layered",
    *MATH_BACKEND_PACKAGES, *TREE_SITTER_FORBIDDEN_PACKAGES,
)


def _lean_claim(profile_id: str) -> ClosureClaim:
    flowchart = profile_id != "web-slim-sequence"
    draw_list = profile_id == "rust-lean-flowchart-draw-list"
    family = "flow" if flowchart else "sequence"
    other_family = "sequence" if flowchart else "flow"
    required = [
        "merman", "merman-core", "merman-core-preprocess", "merman-markup",
        "merman-model", "merman-render", "merman-render-core", "merman-theme-contract",
        f"merman-core-{family}", f"merman-render-{family}",
    ]
    forbidden = [*LEAN_FORBIDDEN_PACKAGES, f"merman-core-{other_family}", f"merman-render-{other_family}"]
    exclusions = [
        PackageFeatureExclusion("merman", ("svg", "native-compact", "draw-list", "presentation")),
        PackageFeatureExclusion("merman-core", ("rich-html", "links", "css-styles", "source-config", "presentation")),
        PackageFeatureExclusion("merman-core-preprocess", ("yaml", "yaml-editor", "directive-config")),
        PackageFeatureExclusion("merman-markup", ("html", "url")),
        PackageFeatureExclusion("merman-model", ("html-entities", "compat-json")),
        PackageFeatureExclusion("merman-render", ("parity-svg", "native-compact", "markdown-labels", "presets", "layout-shoal")),
        PackageFeatureExclusion("merman-render-core", (
            "css-style", "entities", "math-sha2", "svg-output", "svg-css-postprocess", "svg-fallback",
            "svg-validation", "icon-registry", "rough-svg", "markdown-labels", "layout-swimlane",
            "paint-scene", "text-layout", "shoal-bridge",
            *(("scene-svg-writer",) if draw_list else ("lean-draw-list", "draw-list-binary", "draw-list-decode")),
        )),
        PackageFeatureExclusion("merman-theme-contract", ("presets",)),
        PackageFeatureExclusion(f"merman-render-{family}", ("native-compact", "layout-swimlane", "svg")),
    ]
    if flowchart:
        required.append("merman-layout-shoal")
        exclusions.append(PackageFeatureExclusion("merman-layout-shoal", ("orthogonal-refinement",)))
    else:
        forbidden.append("merman-layout-shoal")
    if profile_id.startswith("web-"):
        required.extend(("merman-wasm", "merman-bindings-core"))
        exclusions.extend(
            PackageFeatureExclusion(package, ("svg", "svg-slim", "native-compact", "draw-list"))
            for package in ("merman-wasm", "merman-bindings-core")
        )
    return ClosureClaim(
        claim_id=f"{profile_id}-lean-scene-boundary",
        profile_id=profile_id,
        required_packages=tuple(required),
        forbidden_packages=tuple(forbidden),
        forbidden_features=tuple(exclusions),
        forbidden_package_prefixes=("icu_",),
    )


FONTTIDE_CLAIMS = tuple(
    ClosureClaim(
        claim_id=f"{profile_id}-standalone-font-boundary",
        profile_id=profile_id,
        required_packages=("fonttide", *sorted(FONTTIDE_CORE_DEPENDENCIES)),
        forbidden_packages=(
            "merman",
            "fontdb",
            "rustybuzz",
            "ttf-parser",
            "write-fonts",
            *TREE_SITTER_FORBIDDEN_PACKAGES,
        ),
        forbidden_package_prefixes=("merman-",),
    )
    for profile_id in FONTTIDE_PROFILE_SELECTORS
)


SEMANTIC_CLAIMS = (
    ClosureClaim(
        claim_id="static-svg-is-environment-and-export-free",
        profile_id="rust-static-svg",
        required_packages=("merman", "merman-core", "merman-render", *FAMILY_RENDER_PACKAGES),
        forbidden_packages=(
            "chrono",
            "getrandom",
            "image",
            "jiff",
            "merman-export",
            "tiny-skia",
            "web-time",
        ),
        forbidden_features=(
            PackageFeatureExclusion(
                "merman",
                (
                    "system-clock",
                    "system-random",
                    "system-timezone",
                    "system-timing",
                ),
            ),
            PackageFeatureExclusion(
                "merman-core",
                (
                    "system-clock",
                    "system-random",
                    "system-timezone",
                    "system-timing",
                ),
            ),
            PackageFeatureExclusion(
                "merman-render",
                (
                    "system-clock",
                    "system-random",
                    "system-timezone",
                    "system-timing",
                ),
            ),
        ),
    ),
    ClosureClaim(
        claim_id="svg-basic-excludes-optional-engines-and-products",
        profile_id="rust-svg-basic",
        required_packages=("merman", "merman-core", "merman-render", *FAMILY_RENDER_PACKAGES),
        forbidden_packages=(
            *DAGRE_PACKAGES,
            "brotli-decompressor",
            "rustybuzz",
            "ttf-parser",
            "unicode-script",
            "wuff",
            "chrono",
            "getrandom",
            "image",
            "jiff",
            "manatee",
            "merman-analysis",
            "merman-ascii",
            "merman-editor-core",
            "merman-elk-layered",
            "merman-export",
            "merman-layout-elk",
            "ratex-layout",
            "ratex-parser",
            "ratex-svg",
            "ratex-types",
            "tiny-skia",
            "web-time",
        ),
        forbidden_features=(
            PackageFeatureExclusion(
                "merman",
                (
                    "analysis",
                    "ascii",
                    "editor",
                    "jpeg",
                    "layout-cytoscape",
                    "layout-dagre",
                    "layout-elk",
                    "layout-shoal",
                    "math",
                    "pdf",
                    "png",
                    "system-clock",
                    "system-random",
                    "system-timezone",
                    "system-timing",
                ),
            ),
            PackageFeatureExclusion(
                "merman-core",
                (
                    "system-clock",
                    "system-random",
                    "system-timezone",
                    "system-timing",
                ),
            ),
            PackageFeatureExclusion(
                "merman-render",
                (
                    "layout-cytoscape",
                    "layout-dagre",
                    "layout-elk",
                    "layout-shoal",
                    "math",
                    "system-clock",
                    "system-random",
                    "system-timezone",
                    "system-timing",
                ),
            ),
        ),
    ),
    ClosureClaim(
        claim_id="cli-analysis-is-render-and-tool-free",
        profile_id="cli-analysis",
        required_packages=("merman-analysis", "merman-cli", "merman-core"),
        forbidden_packages=(
            "chrono",
            "clap_complete",
            "merman-export",
            "merman-render",
            *FAMILY_RENDER_PACKAGES,
            "rayon",
            "reqwest",
            "serde-saphyr",
            "tiny-skia",
        ),
        forbidden_features=(
            PackageFeatureExclusion(
                "merman-cli",
                (
                    "ascii",
                    "fixes",
                    "icons",
                    "jpeg",
                    "markdown",
                    "network-icons",
                    "parallel-markdown",
                    "pdf",
                    "png",
                    "shell-completions",
                    "svg",
                ),
            ),
        ),
    ),
    ClosureClaim(
        claim_id="jpeg-excludes-pdf-backend",
        profile_id="rust-export-jpeg",
        required_packages=(
            "image",
            "merman-export",
            "merman-render",
            "tiny-skia",
        ),
        forbidden_packages=("chrono",),
        forbidden_features=(
            PackageFeatureExclusion("merman-export", ("pdf", "png")),
        ),
    ),
    ClosureClaim(
        claim_id="png-excludes-pdf-backend",
        profile_id="rust-export-png",
        required_packages=(
            "merman-export",
            "merman-render",
            "tiny-skia",
        ),
        forbidden_packages=("chrono",),
        forbidden_features=(
            PackageFeatureExclusion("merman-export", ("jpeg", "pdf")),
        ),
    ),
    ClosureClaim(
        claim_id="pdf-requires-krilla-and-excludes-raster-exports",
        profile_id="rust-export-pdf",
        required_packages=("merman-export", "merman-render"),
        forbidden_packages=("chrono",),
        forbidden_features=(
            PackageFeatureExclusion("merman-export", ("jpeg", "png")),
            PackageFeatureExclusion(SVG_FONT_BACKEND, ("memmap-fonts",)),
        ),
    ),
    ClosureClaim(
        claim_id="typst-wasm-excludes-host-and-browser-adapters",
        profile_id="typst-wasm",
        required_packages=("merman-typst-plugin", "merman-bindings-core", "merman", "merman-render"),
        forbidden_packages=(
            "chrono",
            "console_error_panic_hook",
            "dugong",
            "dugong-graphlib",
            "getrandom",
            "htmlize",
            "idna",
            "idna_adapter",
            "js-sys",
            "manatee",
            "merman-elk-layered",
            "merman-layout-elk",
            "pest",
            "roxmltree",
            "serde-wasm-bindgen",
            "serde-saphyr",
            "serde_yaml",
            "unsafe-libyaml",
            "url",
            "wasm-bindgen",
            "wasm-bindgen-futures",
            "web-time",
        ),
        forbidden_features=(
            PackageFeatureExclusion(
                "merman-typst-plugin",
                ("layout-cytoscape", "layout-dagre", "layout-elk"),
            ),
            PackageFeatureExclusion(
                "merman-bindings-core",
                ("compat-json", "layout-cytoscape", "layout-dagre", "layout-elk", "svg"),
            ),
            PackageFeatureExclusion(
                "merman",
                ("compat-json", "layout-cytoscape", "layout-dagre", "layout-elk"),
            ),
            PackageFeatureExclusion(
                "merman-render",
                ("layout-cytoscape", "layout-dagre", "layout-elk"),
            ),
        ),
    ),
) + FONTTIDE_CLAIMS + tuple(_sdk_claim(kind, variant)
          for kind in ("native", "wasi") for variant in ("standard", "math", "full")) + tuple(
    _lean_claim(profile_id) for profile_id in sorted(LEAN_PROFILE_IDS)
)

# These are production boundaries, including build dependencies and proc macros. Keep them
# separate from runtime policy: a compiler-only tool is not a runtime dependency leak.
# Render/Export recipes must satisfy these claims once the M5 source edge is removed.
SOURCE_INGESTION_PACKAGES = (
    "merman-core", "merman-core-flow", "merman-core-graph", "merman-core-preprocess", "merman-core-sequence",
    "merman-core-structured",
    "granit-parser", "json5",
    "serde-saphyr",
) + TREE_SITTER_FORBIDDEN_PACKAGES
MODEL_ASCII_FORBIDDEN_PACKAGES = SOURCE_INGESTION_PACKAGES + FAMILY_RENDER_PACKAGES + (
    "merman-markup", "html5ever", "url",
)
DIAGNOSTICS_ONLY_PROFILES = (
    ("rust-analysis", "merman-analysis"), ("cli-analysis", "merman-cli"),
    ("web-analysis", "merman-wasm"), ("typst-wasm", "merman-typst-plugin"),
)
DIAGNOSTICS_ONLY_PROFILE_IDS = frozenset(profile_id for profile_id, _root in DIAGNOSTICS_ONLY_PROFILES)
NORMAL_BUILD_CLAIMS = tuple(
    ClosureClaim(
        claim_id=f"{profile_id}-source-independent-production-boundary",
        profile_id=profile_id,
        required_packages=required,
        forbidden_packages=forbidden,
    )
    for profile_id, required, forbidden in (
        ("rust-model", ("merman-model",), MODEL_ASCII_FORBIDDEN_PACKAGES),
        ("rust-model-all", ("merman-model",), MODEL_ASCII_FORBIDDEN_PACKAGES),
        ("rust-markup", ("merman-markup",), SOURCE_INGESTION_PACKAGES + (
            "merman-model", "serde_json", "html5ever", "htmlize", "ryu-js", "url",
        )),
        ("rust-markup-full", ("merman-markup", "merman-model", "html5ever"),
         SOURCE_INGESTION_PACKAGES + ("htmlize", "url", "idna", "idna_adapter")),
        ("rust-ascii", ("merman-ascii", "merman-model"), MODEL_ASCII_FORBIDDEN_PACKAGES),
        ("rust-render-native-svg", (
            "merman-render", "merman-render-core", *FAMILY_RENDER_PACKAGES,
            "merman-model", "merman-markup",
        ), SOURCE_INGESTION_PACKAGES),
        # Standalone export profiles convert pre-rendered, sealed SVG.
        *((profile_id, ("merman-export", "merman-render", "merman-model"),
           SOURCE_INGESTION_PACKAGES + FAMILY_RENDER_PACKAGES) for profile_id in (
            "rust-export-jpeg", "rust-export-png", "rust-export-pdf",
            "rust-export-native-fonts", "rust-export-native-sdk",
        )),
    )
) + FONTTIDE_CLAIMS + tuple(
    ClosureClaim(
        claim_id=f"{profile_id}-diagnostics-without-fix-writer",
        profile_id=profile_id,
        required_packages=("merman-analysis",) if root == "merman-analysis" else (root, "merman-analysis"),
        forbidden_packages=("serde-saphyr",),
        forbidden_features=(PackageFeatureExclusion("merman-analysis", ("fixes",)),),
    )
    for profile_id, root in DIAGNOSTICS_ONLY_PROFILES
) + tuple(
    _lean_claim(profile_id) for profile_id in sorted(LEAN_PROFILE_IDS)
)


def load_verification_cases(
    *,
    descriptor_path: Path = DEFAULT_DESCRIPTOR,
    semantic_claims: Sequence[ClosureClaim] = SEMANTIC_CLAIMS,
    normal_build_claims: Sequence[ClosureClaim] = NORMAL_BUILD_CLAIMS,
) -> tuple[VerificationCase, ...]:
    """Join every descriptor recipe with semantic and universal closure checks."""
    try:
        profiles = load_artifact_profiles(descriptor_path)
    except ArtifactProfileError as error:
        raise ClosureVerificationError(str(error)) from error
    profile_ids = tuple(profile.profile_id for profile in profiles)

    semantic_by_profile = {claim.profile_id: claim for claim in semantic_claims}
    if len(semantic_by_profile) != len(semantic_claims):
        raise ClosureVerificationError("semantic claims contain duplicate profiles")
    unknown_semantic = sorted(set(semantic_by_profile) - set(profile_ids))
    if unknown_semantic:
        raise ClosureVerificationError(
            f"semantic claims reference unknown profiles: {unknown_semantic!r}"
        )

    normal_build_by_profile = {claim.profile_id: claim for claim in normal_build_claims}
    if len(normal_build_by_profile) != len(normal_build_claims):
        raise ClosureVerificationError("normal/build claims contain duplicate profiles")
    unknown_normal_build = sorted(set(normal_build_by_profile) - set(profile_ids))
    if unknown_normal_build:
        raise ClosureVerificationError(
            f"normal/build claims reference unknown profiles: {unknown_normal_build!r}"
        )

    cases: list[VerificationCase] = []
    for profile in profiles:
        profile_id = profile.profile_id
        recipe = profile.cargo

        if (
            profile_id in TREE_SITTER_ALLOWED_PROFILE_IDS
            and recipe.package != "merman-lsp"
        ):
            raise ClosureVerificationError(
                f"Tree-sitter exception profile {profile_id!r} must build "
                "package 'merman-lsp'"
            )

        if recipe.build_target_kind == "host":
            expected_targets = (HOST_CLOSURE_REFERENCE_TARGET,)
        elif recipe.build_target_kind == "target-set":
            expected_targets = recipe.build_targets
        else:
            raise ClosureVerificationError(
                f"profile {profile_id!r} has unsupported build target kind "
                f"{recipe.build_target_kind!r}"
            )

        claim = semantic_by_profile.get(profile_id)
        if claim is None and profile_id in NATIVE_BINDING_PROFILE_IDS:
            claim = ClosureClaim(
                claim_id=f"{profile_id}-native-runtime-dependency-boundary",
                profile_id=profile_id,
                required_packages=(recipe.package,),
                forbidden_packages=NATIVE_BINDING_FORBIDDEN_PACKAGES,
            )
        if claim is None and profile_id in TREE_SITTER_ALLOWED_PROFILE_IDS:
            claim = ClosureClaim(
                claim_id=f"{profile_id}-tree-sitter-lsp-boundary",
                profile_id=profile_id,
                required_packages=(recipe.package,),
                forbidden_packages=(),
            )
        if claim is None:
            claim = ClosureClaim(
                claim_id=f"{profile_id}-tree-sitter-production-boundary",
                profile_id=profile_id,
                required_packages=(recipe.package,),
                forbidden_packages=TREE_SITTER_FORBIDDEN_PACKAGES,
            )
        if recipe.package not in claim.required_packages:
            raise ClosureVerificationError(
                f"semantic claim {claim.claim_id!r} must require descriptor root "
                f"package {recipe.package!r}"
            )
        normal_build_claim = normal_build_by_profile.get(profile_id)
        if normal_build_claim is not None and recipe.package not in normal_build_claim.required_packages:
            raise ClosureVerificationError(
                f"normal/build claim {normal_build_claim.claim_id!r} must require descriptor root "
                f"package {recipe.package!r}"
            )
        cases.extend(
            VerificationCase(recipe, claim, target, normal_build_claim)
            for target in expected_targets
        )
    return tuple(cases)


def _validate_case_recipe(case: VerificationCase) -> None:
    """Validate the target selectors before querying Cargo metadata."""
    recipe = case.recipe
    if recipe.default_features:
        raise ClosureVerificationError(
            f"profile {recipe.profile_id!r} must set default_features=false"
        )
    if recipe.profile_id in FONTTIDE_PROFILE_SELECTORS:
        selectors = FONTTIDE_PROFILE_SELECTORS[recipe.profile_id]
        if recipe.package != "fonttide" or recipe.features != selectors:
            raise ClosureVerificationError(
                f"profile {recipe.profile_id!r} must select fonttide with features {selectors!r}"
            )
        if selectors == ("platform-query",) and recipe.build_targets != tuple(FONTTIDE_PLATFORM_PACKAGES):
            raise ClosureVerificationError("fonttide platform-query must cover every supported backend target")
    if recipe.build_target_kind == "host":
        if case.target != HOST_CLOSURE_REFERENCE_TARGET:
            raise ClosureVerificationError(
                f"host profile {recipe.profile_id!r} must use Linux reference "
                f"target {HOST_CLOSURE_REFERENCE_TARGET!r}"
            )
    elif recipe.build_target_kind == "target-set":
        if case.target not in recipe.build_targets:
            raise ClosureVerificationError(
                f"profile {recipe.profile_id!r} does not declare target "
                f"{case.target!r}"
            )
    else:
        raise ClosureVerificationError(
            f"profile {recipe.profile_id!r} has unsupported build target kind "
            f"{recipe.build_target_kind!r}"
        )


@lru_cache(maxsize=1)
def _workspace_metadata_without_dependencies() -> Mapping[str, object]:
    return _run_cargo_metadata(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--no-deps"],
        "workspace package declarations",
    )


@lru_cache(maxsize=1)
def _locked_workspace_external_identities() -> frozenset[tuple[str, str, str]]:
    return _lockfile_external_identities(REPO_ROOT / "Cargo.lock")


def _run_cargo_metadata(
    command: Sequence[str],
    description: str,
) -> Mapping[str, object]:
    completed = subprocess.run(
        command,
        cwd=REPO_ROOT,
        check=False,
        capture_output=True,
        text=True,
    )
    if completed.returncode != 0:
        detail = (completed.stderr or completed.stdout).strip() or "<empty output>"
        raise ClosureVerificationError(f"failed to read {description}: {detail}")
    try:
        document = json.loads(completed.stdout)
    except json.JSONDecodeError as error:
        raise ClosureVerificationError(
            f"{description} was not valid Cargo metadata JSON: {error}"
        ) from error
    if not isinstance(document, Mapping):
        raise ClosureVerificationError(f"{description} must be a JSON object")
    return document


def _workspace_package_metadata(recipe: CargoArtifactRecipe) -> Mapping[str, object]:
    document = _workspace_metadata_without_dependencies()
    packages = document.get("packages")
    workspace_members = document.get("workspace_members")
    if not isinstance(packages, list) or not isinstance(workspace_members, list):
        raise ClosureVerificationError(
            "workspace cargo metadata lacks packages/workspace_members"
        )
    member_ids = set(workspace_members)
    matches = [
        package
        for package in packages
        if isinstance(package, Mapping)
        and package.get("id") in member_ids
        and package.get("name") == recipe.package
    ]
    if len(matches) != 1:
        raise ClosureVerificationError(
            f"workspace metadata must contain one package {recipe.package!r}; "
            f"found {len(matches)}"
        )
    manifest_path = matches[0].get("manifest_path")
    expected_manifest = (REPO_ROOT / recipe.manifest).resolve()
    if not isinstance(manifest_path, str) or Path(manifest_path).resolve() != expected_manifest:
        raise ClosureVerificationError(
            f"artifact profile {recipe.profile_id!r} manifest does not match workspace metadata"
        )
    return matches[0]


def write_metadata_probe(
    case: VerificationCase,
    probe_dir: Path,
    *,
    package_metadata: Mapping[str, object] | None = None,
) -> Path:
    """Create a standalone package projection for one exact artifact recipe."""
    _validate_case_recipe(case)
    recipe = case.recipe
    package = (
        _workspace_package_metadata(recipe)
        if package_metadata is None
        else package_metadata
    )
    if package.get("name") != recipe.package:
        raise ClosureVerificationError(
            f"structured package metadata does not match recipe root {recipe.package!r}"
        )
    version = package.get("version")
    edition = package.get("edition")
    features = package.get("features")
    dependencies = package.get("dependencies")
    if (
        not isinstance(version, str)
        or not isinstance(edition, str)
        or not isinstance(features, Mapping)
        or not isinstance(dependencies, list)
    ):
        raise ClosureVerificationError(
            f"structured package metadata for {recipe.package!r} is incomplete"
        )

    sections: dict[str, list[str]] = {}
    retained_dependencies: set[str] = set()
    omitted_dependencies: set[str] = set()
    for dependency in dependencies:
        if not isinstance(dependency, Mapping):
            raise ClosureVerificationError(
                f"structured dependency metadata for {recipe.package!r} is invalid"
            )
        name = dependency.get("name")
        rename = dependency.get("rename")
        if not isinstance(name, str) or (rename is not None and not isinstance(rename, str)):
            raise ClosureVerificationError(
                f"structured dependency metadata for {recipe.package!r} is invalid"
            )
        alias = rename or name
        kind = dependency.get("kind")
        if kind is not None and not (kind == "build" and case.normal_build_claim is not None):
            omitted_dependencies.add(alias)
            continue
        retained_dependencies.add(alias)
        target = dependency.get("target")
        if target is not None and not isinstance(target, str):
            raise ClosureVerificationError(
                f"dependency target for {recipe.package!r} is invalid"
            )
        dependency_section = "build-dependencies" if kind == "build" else "dependencies"
        section = dependency_section if target is None else f"target.{json.dumps(target)}.{dependency_section}"
        sections.setdefault(section, []).append(_render_probe_dependency(dependency))
    # An alias may occur in both retained and omitted dependency kinds.
    omitted_dependencies.difference_update(retained_dependencies)

    probe_dir.mkdir(parents=True, exist_ok=True)
    (probe_dir / "lib.rs").write_text("", encoding="utf-8")
    lines = [
        "[package]",
        f"name = {json.dumps(recipe.package)}",
        f"version = {json.dumps(version)}",
        f"edition = {json.dumps(edition)}",
        "publish = false",
        "",
        "[lib]",
        'path = "lib.rs"',
        "",
        "[workspace]",
        'resolver = "2"',
        "",
        "[features]",
    ]
    for feature, members in sorted(features.items()):
        if not isinstance(feature, str) or not isinstance(members, list) or not all(
            isinstance(member, str) for member in members
        ):
            raise ClosureVerificationError(
                f"structured feature metadata for {recipe.package!r} is invalid"
            )
        kept_members = []
        for member in members:
            if member.startswith("dep:"):
                dependency_name = member.removeprefix("dep:")
            elif "/" in member:
                dependency_name = member.split("/", 1)[0].removesuffix("?")
            else:
                dependency_name = None
            if dependency_name not in omitted_dependencies:
                kept_members.append(member)
        rendered_members = ", ".join(json.dumps(member) for member in kept_members)
        lines.append(f"{json.dumps(feature)} = [{rendered_members}]")

    for section, entries in sorted(sections.items()):
        lines.extend(("", f"[{section}]", *sorted(entries)))
    lines.append("")

    manifest = probe_dir / "Cargo.toml"
    manifest.write_text("\n".join(lines), encoding="utf-8")
    return manifest


def _render_probe_dependency(dependency: Mapping[str, object]) -> str:
    name = dependency.get("name")
    rename = dependency.get("rename")
    requirement = dependency.get("req")
    path = dependency.get("path")
    source = dependency.get("source")
    registry = dependency.get("registry")
    optional = dependency.get("optional")
    uses_default_features = dependency.get("uses_default_features")
    dependency_features = dependency.get("features")
    if (
        not isinstance(name, str)
        or (rename is not None and not isinstance(rename, str))
        or not isinstance(requirement, str)
        or not isinstance(optional, bool)
        or not isinstance(uses_default_features, bool)
        or not isinstance(dependency_features, list)
        or not all(isinstance(feature, str) for feature in dependency_features)
    ):
        raise ClosureVerificationError("structured normal dependency metadata is invalid")

    fields: list[str] = []
    if isinstance(path, str):
        fields.extend(
            (f"path = {json.dumps(path)}", f"version = {json.dumps(requirement)}")
        )
    elif isinstance(source, str) and source.startswith("registry+") and registry is None:
        fields.append(f"version = {json.dumps(requirement)}")
    else:
        raise ClosureVerificationError(
            f"normal dependency {name!r} uses an unsupported non-path/crates.io source"
        )

    alias = rename or name
    if alias != name:
        fields.append(f"package = {json.dumps(name)}")
    fields.append(
        f"default-features = {'true' if uses_default_features else 'false'}"
    )
    if optional:
        fields.append("optional = true")
    if dependency_features:
        rendered_features = ", ".join(
            json.dumps(feature) for feature in dependency_features
        )
        fields.append(f"features = [{rendered_features}]")
    return f"{json.dumps(alias)} = {{ {', '.join(fields)} }}"


def _lockfile_external_identities(
    lockfile: Path,
) -> frozenset[tuple[str, str, str]]:
    try:
        with lockfile.open("rb") as file:
            document = tomllib.load(file)
    except (OSError, tomllib.TOMLDecodeError) as error:
        raise ClosureVerificationError(
            f"failed to read Cargo lockfile {lockfile}: {error}"
        ) from error

    packages = document.get("package")
    if not isinstance(packages, list):
        raise ClosureVerificationError(
            f"Cargo lockfile {lockfile} lacks a package array"
        )
    identities: set[tuple[str, str, str]] = set()
    for package in packages:
        if not isinstance(package, Mapping):
            raise ClosureVerificationError(
                f"Cargo lockfile {lockfile} contains a non-object package"
            )
        source = package.get("source")
        if source is None:
            continue
        name = package.get("name")
        version = package.get("version")
        if not isinstance(name, str) or not isinstance(version, str) or not isinstance(source, str):
            raise ClosureVerificationError(
                f"Cargo lockfile {lockfile} contains an invalid external package"
            )
        identities.add((name, version, source))
    return frozenset(identities)


def prepare_metadata_probe(case: VerificationCase, probe_dir: Path) -> Path:
    """Create one exact standalone probe seeded from the committed workspace lock."""
    manifest = write_metadata_probe(case, probe_dir)
    committed_lock = REPO_ROOT / "Cargo.lock"
    if not committed_lock.is_file():
        raise ClosureVerificationError(f"missing committed Cargo.lock at {committed_lock}")
    shutil.copyfile(committed_lock, probe_dir / "Cargo.lock")
    return manifest


def _validate_probe_lock(probe_manifest: Path) -> None:
    lockfile = probe_manifest.parent / "Cargo.lock"
    if not lockfile.is_file():
        raise ClosureVerificationError("cargo metadata did not create the probe lockfile")
    unexpected = sorted(
        _lockfile_external_identities(lockfile)
        - _locked_workspace_external_identities()
    )
    if unexpected:
        rendered = ", ".join(
            f"{name} {version} ({source})" for name, version, source in unexpected
        )
        raise ClosureVerificationError(
            "metadata probe resolved packages outside the committed workspace lock: "
            + rendered
        )


def cargo_metadata_command(
    case: VerificationCase,
    *,
    probe_manifest: Path,
    frozen: bool = True,
) -> list[str]:
    """Project one exact descriptor case into a structured Cargo metadata query."""
    _validate_case_recipe(case)
    recipe = case.recipe
    command = [
        "cargo",
        "metadata",
        "--format-version",
        "1",
        "--filter-platform",
        case.target,
        "--manifest-path",
        str(probe_manifest),
        "--no-default-features",
    ]
    if recipe.features:
        command.extend(("--features", recipe.feature_argument))
    command.append("--frozen" if frozen else "--offline")
    return command


def cargo_tree_command(
    case: VerificationCase,
    *,
    probe_manifest: Path,
    normal_build: bool = False,
) -> list[str]:
    """Ask Cargo for runtime edges or the complete normal/build production graph."""
    _validate_case_recipe(case)
    command = [
        "cargo",
        "tree",
        "--manifest-path",
        str(probe_manifest),
        "--target",
        case.target,
        "--no-default-features",
        "--edges",
        "normal,build" if normal_build else "normal,no-proc-macro",
        "--prefix",
        "none",
        "--format",
        "{p}\t{f}",
        "--color",
        "never",
        "--frozen",
    ]
    if case.recipe.features:
        command.extend(("--features", case.recipe.feature_argument))
    return command


def parse_cargo_metadata(
    document: Mapping[str, object] | str,
    *,
    root_package: str,
    tree_output: str,
) -> DependencyClosure:
    """Enrich Cargo's selected dependency tree with unambiguous metadata identities.

    Metadata resolve edges can include inactive optional dependencies referenced by
    weak feature forwarding. Cargo tree owns closure and feature selection.
    Metadata supplies source identities and root dependency kinds.
    """
    if isinstance(document, str):
        try:
            document = json.loads(document)
        except json.JSONDecodeError as error:
            raise ClosureVerificationError(
                f"cargo metadata output was not valid JSON: {error}"
            ) from error
    if not isinstance(document, Mapping):
        raise ClosureVerificationError("cargo metadata output must be a JSON object")

    packages_raw = document.get("packages")
    resolve = document.get("resolve")
    if not isinstance(packages_raw, list) or not isinstance(resolve, Mapping):
        raise ClosureVerificationError(
            "cargo metadata output must contain packages and resolve objects"
        )
    root_id = resolve.get("root")
    packages: dict[str, Mapping[str, object]] = {}
    candidates: dict[tuple[str, str], list[Mapping[str, object]]] = {}
    for package in packages_raw:
        if not isinstance(package, Mapping):
            raise ClosureVerificationError("cargo metadata package entries must be objects")
        package_id = package.get("id")
        name = package.get("name")
        version = package.get("version")
        if not all(isinstance(value, str) and value for value in (package_id, name, version)):
            raise ClosureVerificationError("cargo metadata package is missing id/name/version")
        if package_id in packages:
            raise ClosureVerificationError(f"cargo metadata repeats package id {package_id!r}")
        packages[package_id] = package
        candidates.setdefault((name, version), []).append(package)
    if not isinstance(root_id, str) or root_id not in packages:
        raise ClosureVerificationError("cargo metadata resolve root is not a package")
    if packages[root_id]["name"] != root_package:
        raise ClosureVerificationError(
            f"cargo metadata selected root {packages[root_id]['name']!r}; "
            f"expected {root_package!r}"
        )
    if not isinstance(tree_output, str):
        raise ClosureVerificationError("cargo tree stdout must be text")

    try:
        root_node = next(node for node in resolve["nodes"] if node["id"] == root_id)
        direct_normal_packages = frozenset(
            packages[dependency["pkg"]]["name"]
            for dependency in root_node["deps"]
            if any(kind["kind"] is None for kind in dependency["dep_kinds"])
        )
    except (KeyError, StopIteration, TypeError) as error:
        raise ClosureVerificationError(
            f"cargo metadata lacks resolved direct dependencies for {root_package!r}"
        ) from error

    identity_features: dict[tuple[str, str, str], set[str]] = {}
    proc_macro_packages: set[str] = set()
    for index, line in enumerate(tree_output.splitlines()):
        # Cargo abbreviates repeated subtrees with this suffix; retain each
        # occurrence's feature set without expanding shared subtrees exponentially.
        title, separator, feature_text = line.removesuffix(" (*)").rpartition("\t")
        words = title.split(maxsplit=2)
        if not separator or len(words) < 2 or not words[1].startswith("v"):
            raise ClosureVerificationError(f"invalid cargo tree package line: {line!r}")
        name, version = words[0], words[1][1:]
        matches = candidates.get((name, version), [])
        if len(matches) != 1:
            raise ClosureVerificationError(
                f"cargo tree identity ambiguity for {name} {version}: "
                f"expected one metadata source identity, found {len(matches)}"
            )
        package = matches[0]
        if index == 0 and package["id"] != root_id:
            raise ClosureVerificationError("cargo tree root differs from cargo metadata root")
        source_value = package.get("source")
        manifest_path = package.get("manifest_path")
        if source_value is not None and not isinstance(source_value, str):
            raise ClosureVerificationError(f"cargo metadata package {name!r} has invalid source")
        if not isinstance(manifest_path, str) or not manifest_path:
            raise ClosureVerificationError(f"cargo metadata package {name!r} lacks manifest_path")
        source = _metadata_source(source_value, Path(manifest_path))
        features = feature_text.split(",") if feature_text else []
        identity_features.setdefault((name, version, source), set()).update(features)
        if any("proc-macro" in target["kind"] for target in package["targets"]):
            proc_macro_packages.add(name)

    if not identity_features:
        raise ClosureVerificationError("cargo tree produced no dependency packages")
    return DependencyClosure(
        features_by_package_identity={
            package_id: frozenset(package_features)
            for package_id, package_features in sorted(identity_features.items())
        },
        proc_macro_packages=frozenset(proc_macro_packages),
        direct_normal_packages=direct_normal_packages,
    )


def _metadata_source(source: str | None, manifest_path: Path) -> str:
    if source is not None:
        return source
    resolved_path = manifest_path.resolve()
    try:
        relative_path = resolved_path.parent.relative_to(RESOLVED_REPO_ROOT)
    except ValueError:
        return f"path+file://{resolved_path.parent.as_posix()}"
    return f"path+workspace://{relative_path.as_posix()}"


def check_case(
    case: VerificationCase,
    closure: DependencyClosure,
    *,
    normal_build: bool = False,
) -> tuple[list[str], ClosureObservation]:
    """Compare a Cargo-observed closure with its contract for that dependency scope."""
    claim = case.normal_build_claim if normal_build else case.claim
    if claim is None:
        raise ClosureVerificationError("case has no normal/build claim")
    failures: list[str] = []
    required = set(claim.required_packages)
    forbidden = set(claim.forbidden_packages) | UNIVERSALLY_FORBIDDEN_PACKAGES
    recipe_features = set(case.recipe.features)
    renderer_packages = frozenset()
    if "pdf" in recipe_features:
        # The PDF adapter uses the raster backend for SVG filters.
        renderer_packages = PDF_BACKEND_PACKAGES
    elif recipe_features & {"jpeg", "png"}:
        renderer_packages = RASTER_BACKEND_PACKAGES
    elif recipe_features & {"native-fonts", "system-fonts"}:
        renderer_packages = frozenset({SVG_FONT_BACKEND})
    required.update(renderer_packages)
    forbidden.update(UPSTREAM_RENDERER_PACKAGES | (PDF_BACKEND_PACKAGES - renderer_packages))

    profile_id = case.recipe.profile_id
    fonttide_features = FONTTIDE_ARTIFACT_FEATURES.get(profile_id)
    if fonttide_features is None:
        forbidden.add("fonttide")
    else:
        required.add("fonttide")
    if profile_id in FONTTIDE_PROFILE_SELECTORS:
        optional_packages = frozenset()
        if profile_id == "rust-fonttide-platform-query":
            optional_packages = FONTTIDE_CLUSTER_PACKAGES | FONTTIDE_PLATFORM_PACKAGES[case.target]
        required.update(optional_packages)
        forbidden.update(FONTTIDE_OPTIONAL_PACKAGES - optional_packages)
    if profile_id == "rust-fonttide-core":
        if closure.direct_normal_packages != FONTTIDE_CORE_DEPENDENCIES:
            failures.append(
                f"package 'fonttide' must have exactly {sorted(FONTTIDE_CORE_DEPENDENCIES)!r} "
                f"as direct normal dependencies, found {sorted(closure.direct_normal_packages)!r}"
            )
        unexpected_proc_macros = closure.proc_macro_packages - FONTTIDE_CORE_ALLOWED_PROC_MACROS
        if normal_build and unexpected_proc_macros:
            failures.append(
                "forbidden proc-macro packages present: "
                + ", ".join(sorted(unexpected_proc_macros))
            )

    explicit_dagre = not normal_build and "layout-dagre" in recipe_features
    full_shoal = not normal_build and profile_id in FULL_SHOAL_PROFILE_IDS
    if explicit_dagre:
        required.update((*DAGRE_PACKAGES, "merman-render"))
    if not normal_build:
        if recipe_features & {"layout-shoal", "layout-shoal-flat"}:
            required.add("merman-layout-shoal")
        else:
            forbidden.add("merman-layout-shoal")
    if not normal_build and case.recipe.profile_id in MATH_FREE_SVG_PROFILE_IDS:
        forbidden.update(MATH_BACKEND_PACKAGES)
    tree_sitter_allowed = (
        case.recipe.profile_id in TREE_SITTER_ALLOWED_PROFILE_IDS
        and case.recipe.package == "merman-lsp"
    )
    if not normal_build and not tree_sitter_allowed:
        forbidden.update(TREE_SITTER_FORBIDDEN_PACKAGES)

    overlaps = sorted(required & forbidden)
    if overlaps:
        failures.append(
            "claim lists packages as both required and forbidden: "
            + ", ".join(overlaps)
        )

    packages = closure.packages
    forbidden.update(
        package for package in packages
        if package.startswith(claim.forbidden_package_prefixes)
    )
    missing = sorted(required - packages)
    if missing:
        failures.append("required packages missing: " + ", ".join(missing))

    present = sorted(forbidden & packages)
    if present:
        failures.append("forbidden packages present: " + ", ".join(present))

    features = (
        closure.features_by_package
        if explicit_dagre or full_shoal or claim.forbidden_features or fonttide_features is not None
        else {}
    )
    if full_shoal:
        owners = {case.recipe.package, "merman-render"}
        if case.recipe.package != "merman-render":
            owners.add("merman")
        if profile_id in NATIVE_BINDING_PROFILE_IDS or profile_id.startswith("sdk-"):
            owners.add("merman-bindings-core")
        if "layout-shoal" not in recipe_features:
            failures.append("recipe must explicitly select 'layout-shoal'")
        for owner in sorted(owners):
            if "layout-shoal" not in features.get(owner, ()):
                failures.append(f"package {owner!r} must enable feature 'layout-shoal'")
        engine = features.get("merman-layout-shoal", frozenset())
        missing_shoal = {"flat", "compound", "lanes", "grid", "card-grid", "adaptive", "orthogonal-refinement"} - engine
        if missing_shoal:
            failures.append("full Shoal engine features missing: " + ", ".join(sorted(missing_shoal)))
    if fonttide_features is not None and "fonttide" in features and features["fonttide"] != fonttide_features:
        failures.append(
            f"package 'fonttide' must enable exactly {sorted(fonttide_features)!r}; "
            f"found {sorted(features['fonttide'])!r}"
        )
    if (
        explicit_dagre
        and "merman-render" in features
        and "layout-dagre" not in features["merman-render"]
    ):
        # Graph ASCII can bring the same packages into the artifact independently.
        failures.append("package 'merman-render' must enable feature 'layout-dagre'")

    for exclusion in claim.forbidden_features:
        if exclusion.package not in required:
            failures.append(
                f"feature exclusion owner {exclusion.package!r} is not a required package"
            )
            continue
        actual = features.get(exclusion.package)
        if actual is None:
            continue
        enabled = sorted(set(exclusion.features) & actual)
        if enabled:
            failures.append(
                f"package {exclusion.package!r} enables forbidden features: "
                + ", ".join(enabled)
            )

    observation = ClosureObservation(
        profile_id=case.recipe.profile_id,
        build_target_kind=case.recipe.build_target_kind,
        closure_scope=case.closure_scope,
        closure_target=case.target,
        package_count=len(closure.features_by_package_identity),
        dependency_scope="normal-build" if normal_build else "runtime",
    )
    return failures, observation


def _default_runner(command: Sequence[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        command,
        cwd=REPO_ROOT,
        check=False,
        capture_output=True,
        text=True,
    )


def verify_cases(
    cases: Iterable[VerificationCase],
    *,
    runner: CommandRunner = _default_runner,
    probe_preparer: ProbePreparer = prepare_metadata_probe,
) -> tuple[ClosureObservation, ...]:
    """Query exact runtime and selected normal/build trees and aggregate failures."""
    failures: list[str] = []
    observations: list[ClosureObservation] = []
    command_outcomes: dict[
        tuple[str, ...],
        tuple[DependencyClosure, DependencyClosure | None] | RuntimeError,
    ] = {}

    case_list = tuple(cases)
    with tempfile.TemporaryDirectory(prefix="merman-closure-") as temporary_directory:
        probe_root = Path(temporary_directory)
        probe_paths: dict[tuple[object, ...], Path] = {}
        for index, case in enumerate(case_list):
            context = (
                f"{case.claim.claim_id} ({case.recipe.profile_id}, "
                f"build-target-kind={case.recipe.build_target_kind}, "
                f"closure-scope={case.closure_scope}, closure-target={case.target})"
            )
            try:
                probe_key = (
                    case.recipe.package,
                    case.recipe.manifest,
                    case.recipe.features,
                    case.target,
                    case.normal_build_claim is not None,
                )
                probe_manifest = probe_paths.get(probe_key)
                if probe_manifest is None:
                    probe_manifest = probe_preparer(
                        case,
                        probe_root / f"probe-{index}",
                    )
                    probe_paths[probe_key] = probe_manifest
                command = cargo_metadata_command(
                    case,
                    probe_manifest=probe_manifest,
                    frozen=False,
                )
                command_key = tuple(command)
                outcome = command_outcomes.get(command_key)
                if outcome is None:
                    try:
                        completed = runner(command)
                        if completed.returncode != 0:
                            stderr = (completed.stderr or "").strip() or "<empty stderr>"
                            raise ClosureVerificationError(
                                f"cargo metadata exited with {completed.returncode}: {stderr}"
                            )
                        if not isinstance(completed.stdout, (str, dict)):
                            raise ClosureVerificationError(
                                "cargo metadata stdout was neither JSON text nor an object"
                            )
                        _validate_probe_lock(probe_manifest)
                        tree = runner(cargo_tree_command(case, probe_manifest=probe_manifest))
                        if tree.returncode != 0:
                            stderr = (tree.stderr or "").strip() or "<empty stderr>"
                            raise ClosureVerificationError(
                                f"cargo tree exited with {tree.returncode}: {stderr}"
                            )
                        runtime_closure = parse_cargo_metadata(
                            completed.stdout,
                            root_package=case.recipe.package,
                            tree_output=tree.stdout,
                        )
                        normal_build_closure = None
                        if case.normal_build_claim is not None:
                            production_tree = runner(cargo_tree_command(
                                case, probe_manifest=probe_manifest, normal_build=True,
                            ))
                            if production_tree.returncode != 0:
                                stderr = (production_tree.stderr or "").strip() or "<empty stderr>"
                                raise ClosureVerificationError(
                                    f"cargo tree normal/build exited with {production_tree.returncode}: {stderr}"
                                )
                            normal_build_closure = parse_cargo_metadata(
                                completed.stdout, root_package=case.recipe.package,
                                tree_output=production_tree.stdout,
                            )
                        outcome = runtime_closure, normal_build_closure
                    except RuntimeError as error:
                        outcome = error
                    command_outcomes[command_key] = outcome
                if isinstance(outcome, RuntimeError):
                    raise outcome
                closure, normal_build_closure = outcome
                case_failures, observation = check_case(case, closure)
                observations.append(observation)
                failures.extend(f"{context}: {failure}" for failure in case_failures)
                if normal_build_closure is not None:
                    case_failures, observation = check_case(
                        case, normal_build_closure, normal_build=True,
                    )
                    observations.append(observation)
                    failures.extend(
                        f"{case.normal_build_claim.claim_id} ({case.recipe.profile_id}, "
                        f"normal-build, closure-target={case.target}): {failure}"
                        for failure in case_failures
                    )
            except RuntimeError as error:
                failures.append(f"{context}: {error}")

    if failures:
        raise ClosureVerificationError(
            "artifact dependency closure verification failed:\n- "
            + "\n- ".join(failures)
        )
    return tuple(observations)


def _select_cases(
    cases: Sequence[VerificationCase],
    profile_ids: Sequence[str],
) -> tuple[VerificationCase, ...]:
    if not profile_ids:
        return tuple(cases)
    requested = set(profile_ids)
    known = {case.recipe.profile_id for case in cases}
    unknown = sorted(requested - known)
    if unknown:
        raise ClosureVerificationError(
            "profiles have no dependency-closure recipe: " + ", ".join(unknown)
        )
    return tuple(case for case in cases if case.recipe.profile_id in requested)


def select_representative_cases(
    cases: Sequence[VerificationCase],
) -> tuple[VerificationCase, ...]:
    """Keep the descriptor's first target for each profile.

    The full target set remains the release/mainline contract. Pull requests only
    need one representative resolution per profile to catch feature leakage
    without turning a dependency-policy check into a cross-compilation matrix.
    """
    selected: list[VerificationCase] = []
    seen_profiles: set[str] = set()
    for case in cases:
        if case.recipe.profile_id in seen_profiles:
            continue
        selected.append(case)
        seen_profiles.add(case.recipe.profile_id)
    return tuple(selected)


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--descriptor",
        type=Path,
        default=DEFAULT_DESCRIPTOR,
        help="Path to the exact artifact profile descriptor.",
    )
    parser.add_argument(
        "--profile",
        action="append",
        default=[],
        help="Verify only this artifact profile; may be repeated.",
    )
    parser.add_argument(
        "--representative-targets",
        action="store_true",
        help="Verify only the first descriptor target for each selected profile.",
    )
    args = parser.parse_args(argv)

    try:
        cases = _select_cases(
            load_verification_cases(descriptor_path=args.descriptor),
            args.profile,
        )
        if args.representative_targets:
            cases = select_representative_cases(cases)
        try:
            running_host_target = rustc_host_target()
        except RuntimeError as error:
            raise ClosureVerificationError(str(error)) from error
        observations = verify_cases(cases)
    except ClosureVerificationError as error:
        print(error, file=sys.stderr)
        return 1

    for observation in observations:
        print(
            "artifact-closure OK "
            f"profile={observation.profile_id} "
            f"build-target-kind={observation.build_target_kind} "
            f"closure-scope={observation.closure_scope} "
            f"dependency-scope={observation.dependency_scope} "
            f"closure-target={observation.closure_target} "
            f"verifier-host={running_host_target} "
            f"closure={observation.dependency_scope} "
            f"packages={observation.package_count}"
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
