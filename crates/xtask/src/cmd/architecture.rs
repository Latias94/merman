//! Mechanically enforced workspace architecture, dependency policy, and purity invariants.
//!
//! Enforces structural rules from ADR-0062, ADR-0083, ADR-0103, and `docs/DEPENDENCY_POLICY.md`
//! directly against `cargo metadata`, Cargo manifests, and production Rust sources.

use crate::XtaskError;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const FOUNDATION_ZERO_WS_DEPS: &[&str] = &[
    "merman-model",
    "merman-theme-contract",
    "dugong-graphlib",
    "manatee",
    "merman-elk-layered",
    "merman-layout-shoal",
];

const PURE_LAYOUT_CRATES: &[&str] = &[
    "dugong",
    "dugong-graphlib",
    "manatee",
    "merman-elk-layered",
    "merman-layout-elk",
    "merman-layout-shoal",
];

const PURE_LAYOUT_FORBIDDEN_EXTERNALS: &[&str] = &["roxmltree", "quick-xml", "html5ever"];

const PARSER_FAMILY_CLUSTERS: &[&str] = &[
    "merman-core-flow",
    "merman-core-graph",
    "merman-core-sequence",
    "merman-core-structured",
];

const PARSER_ALL_CRATES: &[&str] = &[
    "merman-core",
    "merman-core-preprocess",
    "merman-core-flow",
    "merman-core-graph",
    "merman-core-sequence",
    "merman-core-structured",
];

const RENDER_FAMILY_CLUSTERS: &[&str] = &[
    "merman-render-charts",
    "merman-render-flow",
    "merman-render-graph",
    "merman-render-sequence",
    "merman-render-structured",
];

const RENDER_ALL_CRATES: &[&str] = &[
    "merman-render",
    "merman-render-core",
    "merman-render-charts",
    "merman-render-flow",
    "merman-render-graph",
    "merman-render-sequence",
    "merman-render-structured",
];

const ASCII_FAMILY_CLUSTERS: &[&str] = &[
    "merman-ascii-graph",
    "merman-ascii-sequence",
    "merman-ascii-structured",
];

const ASCII_ALL_CRATES: &[&str] = &[
    "merman-ascii",
    "merman-ascii-core",
    "merman-ascii-graph",
    "merman-ascii-sequence",
    "merman-ascii-structured",
];

const LAYER2_WORKFLOW_CRATES: &[&str] = &[
    "merman-analysis",
    "merman-editor-core",
    "merman-bindings-core",
];

const LAYER1_ENTRY_CRATES: &[&str] = &[
    "merman",
    "merman-cli",
    "merman-lsp",
    "merman-ffi",
    "merman-uniffi",
    "merman-wasm",
    "merman-wasi",
    "merman-node",
    "merman-node-candidate",
    "merman-android-jni",
    "merman-typst-plugin",
    "merman-rustdoc",
];

const PRODUCTION_FIXTURE_OVERRIDE_SCAN_ROOTS: &[&str] = &[
    "crates/merman/src",
    "crates/merman-model/src",
    "crates/merman-markup/src",
    "crates/merman-theme-contract/src",
    "crates/merman-core/src",
    "crates/merman-core-preprocess/src",
    "crates/merman-core-flow/src",
    "crates/merman-core-graph/src",
    "crates/merman-core-sequence/src",
    "crates/merman-core-structured/src",
    "crates/merman-render/src",
    "crates/merman-render-core/src",
    "crates/merman-render-charts/src",
    "crates/merman-render-flow/src",
    "crates/merman-render-graph/src",
    "crates/merman-render-sequence/src",
    "crates/merman-render-structured/src",
    "crates/merman-ascii/src",
    "crates/merman-ascii-core/src",
    "crates/merman-ascii-graph/src",
    "crates/merman-ascii-sequence/src",
    "crates/merman-ascii-structured/src",
    "crates/merman-export/src",
    "crates/merman-layout-shoal/src",
    "crates/merman-layout-elk/src",
    "crates/merman-elk-layered/src",
    "crates/dugong/src",
    "crates/dugong-graphlib/src",
    "crates/manatee/src",
];

const PURE_DOMAIN_SCAN_ROOTS: &[&str] = &[
    "crates/merman-model/src",
    "crates/merman-markup/src",
    "crates/merman-theme-contract/src",
    "crates/merman-core/src",
    "crates/merman-core-preprocess/src",
    "crates/merman-core-flow/src",
    "crates/merman-core-graph/src",
    "crates/merman-core-sequence/src",
    "crates/merman-core-structured/src",
    "crates/merman-render/src",
    "crates/merman-render-core/src",
    "crates/merman-render-charts/src",
    "crates/merman-render-flow/src",
    "crates/merman-render-graph/src",
    "crates/merman-render-sequence/src",
    "crates/merman-render-structured/src",
    "crates/merman-ascii/src",
    "crates/merman-ascii-core/src",
    "crates/merman-ascii-graph/src",
    "crates/merman-ascii-sequence/src",
    "crates/merman-ascii-structured/src",
    "crates/merman-layout-shoal/src",
    "crates/merman-layout-elk/src",
    "crates/merman-elk-layered/src",
    "crates/dugong/src",
    "crates/dugong-graphlib/src",
    "crates/manatee/src",
];

/// Feature-gated runtime/benchmark clock owners explicitly permitted to query wall/monotonic time.
const PURE_DOMAIN_CLOCK_ALLOWLIST: &[&str] = &[
    "crates/merman-model/src/benchmark_stages.rs",
    "crates/merman-model/src/operation.rs",
    "crates/merman-model/src/runtime.rs",
];

/// Test-only modules mounted via `#[cfg(test)] mod ...;` from parent files.
const TEST_ONLY_SOURCE_FILES: &[&str] = &[
    "crates/merman-render/src/graph_layout/kernel_bench.rs",
    "crates/merman-render/src/graph_layout/validate/gallery.rs",
    "crates/merman-render/src/graph_layout/validate/gallery/",
    "crates/merman-render/src/graph_layout/validate/aesthetic.rs",
];

const FORBIDDEN_ADR0062_TOKENS: &[&str] = &[
    "upstream_docs_",
    "upstream_html_",
    "upstream_cypress_",
    "fixture_override",
    "root_override",
    "label_width_override",
];

const FORBIDDEN_PURITY_TOKENS: &[&str] = &[
    "std::env::var",
    "std::env::var_os",
    "std::fs::",
    "SystemTime::now",
    "Instant::now",
];

/// Recurring ablation failure mode: un-gated test/benchmark-only runtime switches
/// threaded into production library code instead of keeping reference hooks under `#[cfg(test)]`.
const FORBIDDEN_PROD_TEST_SWITCH_TOKENS: &[&str] = &[
    "plain_text_fast_path",
    "disable_fast_path",
    "bypass_fast_path",
    "benchmark_only_",
];

#[derive(Debug, Deserialize)]
struct CargoMetadata {
    packages: Vec<MetadataPackage>,
}

#[derive(Debug, Deserialize)]
struct MetadataPackage {
    name: String,
    description: Option<String>,
    license: Option<String>,
    repository: Option<String>,
    publish: Option<Vec<String>>,
    manifest_path: PathBuf,
    dependencies: Vec<MetadataDependency>,
}

#[derive(Debug, Deserialize)]
struct MetadataDependency {
    name: String,
    kind: Option<String>,
}

pub(crate) fn verify_architecture(args: Vec<String>) -> Result<(), XtaskError> {
    if let Some(arg) = args.first() {
        if matches!(arg.as_str(), "--help" | "-h") {
            println!("usage: xtask verify-architecture");
            println!();
            println!(
                "Verify workspace four-layer DAG boundaries, cluster isolation, dependency policy,"
            );
            println!("bare feature-name activation, ADR-0062 production fixture-override bans,");
            println!("and pure-crate isolation.");
            return Ok(());
        }
        return Err(XtaskError::Usage);
    }

    let root = super::workspace_root();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let output = Command::new(&cargo)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(&root)
        .output()
        .map_err(|error| {
            XtaskError::ArchitectureViolation(format!("failed to run `cargo metadata`: {error}"))
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(XtaskError::ArchitectureViolation(format!(
            "`cargo metadata --no-deps` failed: {}",
            stderr.trim()
        )));
    }
    let metadata: CargoMetadata = serde_json::from_slice(&output.stdout)?;

    let mut violations = Vec::new();
    check_workspace_dag_and_metadata(&metadata.packages, &mut violations);
    check_bare_feature_name_collisions(&metadata.packages, &mut violations)?;
    check_dependency_policy_manifests(&root, &mut violations)?;
    check_icon_registry_single_xml_parser(&root, &mut violations)?;
    check_production_fixture_override_ban(&root, &mut violations)?;
    check_production_domain_purity(&root, &mut violations)?;
    check_no_raw_is_symlink_in_production(&root, &mut violations)?;

    if !violations.is_empty() {
        return Err(XtaskError::ArchitectureViolation(violations.join("\n")));
    }

    println!(
        "architecture contracts valid ({} workspace packages checked)",
        metadata.packages.len()
    );
    Ok(())
}

fn check_workspace_dag_and_metadata(packages: &[MetadataPackage], violations: &mut Vec<String>) {
    let ws_names: BTreeSet<&str> = packages.iter().map(|pkg| pkg.name.as_str()).collect();
    let normal_deps: BTreeMap<&str, BTreeSet<&str>> = packages
        .iter()
        .map(|pkg| {
            let deps = pkg
                .dependencies
                .iter()
                .filter(|dep| dep.kind.is_none())
                .map(|dep| dep.name.as_str())
                .collect();
            (pkg.name.as_str(), deps)
        })
        .collect();

    // 1. Publishable crate metadata completeness (ADR-0103 §3).
    for pkg in packages {
        let is_unpublishable = matches!(pkg.publish.as_deref(), Some([]));
        if is_unpublishable {
            continue;
        }
        for (field, value) in [
            ("description", pkg.description.as_deref()),
            ("license", pkg.license.as_deref()),
            ("repository", pkg.repository.as_deref()),
        ] {
            if value.is_none_or(|v| v.trim().is_empty()) {
                violations.push(format!(
                    "[ADR-0103] publishable crate `{}` is missing `{field}` in Cargo.toml",
                    pkg.name
                ));
            }
        }
    }

    // 2. Foundation crates have zero internal workspace normal dependencies.
    for &crate_name in FOUNDATION_ZERO_WS_DEPS {
        if let Some(deps) = normal_deps.get(crate_name) {
            for dep in deps.iter().copied().filter(|d| ws_names.contains(d)) {
                violations.push(format!(
                    "[ADR-0103] foundation crate `{crate_name}` must not depend on workspace crate `{dep}`"
                ));
            }
        }
    }
    if let Some(fonttide) = packages.iter().find(|package| package.name == "fonttide") {
        for dependency in &fonttide.dependencies {
            if ws_names.contains(dependency.name.as_str()) {
                let kind = dependency.kind.as_deref().unwrap_or("normal");
                violations.push(format!(
                    "independent crate `fonttide` must not have a {kind} dependency on workspace crate `{}`",
                    dependency.name
                ));
            }
        }
    }
    if let Some(deps) = normal_deps.get("merman-markup") {
        for dep in deps.iter().copied().filter(|d| ws_names.contains(d)) {
            if dep != "merman-model" {
                violations.push(format!(
                    "[ADR-0103] `merman-markup` may only depend on `merman-model` within the workspace, found `{dep}`"
                ));
            }
        }
    }

    // 3. Pure math layout crates have zero model/parser/render/DOM dependencies.
    for &crate_name in PURE_LAYOUT_CRATES {
        if let Some(deps) = normal_deps.get(crate_name) {
            for &dep in deps {
                let is_allowed_layout_sibling = matches!(
                    (crate_name, dep),
                    ("dugong", "dugong-graphlib") | ("merman-layout-elk", "merman-elk-layered")
                );
                if ws_names.contains(dep) && !is_allowed_layout_sibling {
                    violations.push(format!(
                        "[ADR-0103] pure layout crate `{crate_name}` must not depend on workspace crate `{dep}`"
                    ));
                }
                if PURE_LAYOUT_FORBIDDEN_EXTERNALS.contains(&dep) {
                    violations.push(format!(
                        "[ADR-0103] pure layout crate `{crate_name}` must not depend on XML/HTML crate `{dep}`"
                    ));
                }
            }
        }
    }

    // 4. Parser cluster isolation & no sibling cross-dependencies.
    for &crate_name in PARSER_ALL_CRATES {
        if let Some(deps) = normal_deps.get(crate_name) {
            for &dep in deps {
                if RENDER_ALL_CRATES.contains(&dep)
                    || ASCII_ALL_CRATES.contains(&dep)
                    || PURE_LAYOUT_CRATES.contains(&dep)
                    || dep == "merman-export"
                    || LAYER2_WORKFLOW_CRATES.contains(&dep)
                    || LAYER1_ENTRY_CRATES.contains(&dep)
                    || dep == "xtask"
                {
                    violations.push(format!(
                        "[ADR-0103] parser crate `{crate_name}` must not depend on `{dep}`"
                    ));
                }
                if PARSER_FAMILY_CLUSTERS.contains(&crate_name)
                    && PARSER_FAMILY_CLUSTERS.contains(&dep)
                    && crate_name != dep
                {
                    violations.push(format!(
                        "[ADR-0103] parser family cluster `{crate_name}` must not cross-depend on sibling `{dep}`"
                    ));
                }
            }
        }
    }

    // 5. Render cluster isolation & no sibling cross-dependencies.
    for &crate_name in RENDER_ALL_CRATES {
        if let Some(deps) = normal_deps.get(crate_name) {
            for &dep in deps {
                if PARSER_ALL_CRATES.contains(&dep)
                    || ASCII_ALL_CRATES.contains(&dep)
                    || dep == "merman-export"
                    || LAYER2_WORKFLOW_CRATES.contains(&dep)
                    || LAYER1_ENTRY_CRATES.contains(&dep)
                    || dep == "xtask"
                {
                    violations.push(format!(
                        "[ADR-0103] render crate `{crate_name}` must not depend on `{dep}`"
                    ));
                }
                if RENDER_FAMILY_CLUSTERS.contains(&crate_name)
                    && RENDER_FAMILY_CLUSTERS.contains(&dep)
                    && crate_name != dep
                {
                    violations.push(format!(
                        "[ADR-0103] render family cluster `{crate_name}` must not cross-depend on sibling `{dep}`"
                    ));
                }
            }
        }
    }

    // 6. ASCII cluster isolation & no sibling cross-dependencies.
    for &crate_name in ASCII_ALL_CRATES {
        if let Some(deps) = normal_deps.get(crate_name) {
            for &dep in deps {
                if PARSER_ALL_CRATES.contains(&dep)
                    || RENDER_ALL_CRATES.contains(&dep)
                    || dep == "merman-export"
                    || LAYER2_WORKFLOW_CRATES.contains(&dep)
                    || LAYER1_ENTRY_CRATES.contains(&dep)
                    || dep == "xtask"
                {
                    violations.push(format!(
                        "[ADR-0103] ASCII crate `{crate_name}` must not depend on `{dep}`"
                    ));
                }
                if ASCII_FAMILY_CLUSTERS.contains(&crate_name)
                    && ASCII_FAMILY_CLUSTERS.contains(&dep)
                    && crate_name != dep
                {
                    violations.push(format!(
                        "[ADR-0103] ASCII family cluster `{crate_name}` must not cross-depend on sibling `{dep}`"
                    ));
                }
            }
        }
    }

    // 7. Independent `tree-sitter-mermaid` must never enter semantic, render, facade, CLI, or binding crates (ADR-0083/0084).
    // Only `merman-lsp` (highlighting host) may consume it directly.
    for (&crate_name, deps) in &normal_deps {
        if !matches!(crate_name, "tree-sitter-mermaid" | "merman-lsp")
            && deps.contains("tree-sitter-mermaid")
        {
            violations.push(format!(
                "[ADR-0083] workspace crate `{crate_name}` must not depend on independent grammar package `tree-sitter-mermaid`"
            ));
        }
    }

    // 8. Layer 2 workflow crates must not depend on Layer 1 user entry points (except `merman` facade where needed? Verify actual DAG) or Layer 4 `xtask`.
    for &crate_name in LAYER2_WORKFLOW_CRATES {
        if let Some(deps) = normal_deps.get(crate_name) {
            for &dep in deps {
                if dep == "xtask"
                    || (LAYER1_ENTRY_CRATES.contains(&dep)
                        && !(crate_name == "merman-bindings-core" && dep == "merman"))
                {
                    violations.push(format!(
                        "[ADR-0103] Layer 2 workflow crate `{crate_name}` must not depend on `{dep}`"
                    ));
                }
            }
        }
    }
}

/// `cargo auditable` reconstructs the enabled binary features from rustc cfgs and re-passes
/// them to `cargo metadata` as bare feature names, and `cargo metadata` activates every bare
/// name on each workspace member that owns a feature or optional dependency of that name. A
/// member whose optional dependency is referenced only through `dep:` (so it has no implicit
/// feature) makes that activation fail, and with it every `cargo auditable` build of
/// `merman-cli` that selects the colliding CLI feature (Nixpkgs, conda-forge, and any other
/// packager running `cargo auditable` against this workspace; see
/// `vendor/krilla/UPSTREAM.md`).
fn check_bare_feature_name_collisions(
    packages: &[MetadataPackage],
    violations: &mut Vec<String>,
) -> Result<(), XtaskError> {
    let cli_manifest_path = packages
        .iter()
        .find(|package| package.name == "merman-cli")
        .map(|package| package.manifest_path.clone())
        .ok_or_else(|| {
            XtaskError::ArchitectureViolation(
                "workspace metadata is missing package `merman-cli`".to_string(),
            )
        })?;
    let cli_manifest = parse_toml_manifest(&cli_manifest_path)?;
    let cli_features = effective_feature_names(&cli_manifest);
    for package in packages {
        let manifest = parse_toml_manifest(&package.manifest_path)?;
        check_bare_feature_name_collisions_in_manifest(
            &package.name,
            &cli_features,
            &manifest,
            violations,
        );
    }
    Ok(())
}

fn parse_toml_manifest(path: &Path) -> Result<toml::Value, XtaskError> {
    let text = fs::read_to_string(path).map_err(|source| XtaskError::ReadFile {
        path: path.display().to_string(),
        source,
    })?;
    toml::from_str(&text).map_err(|error| {
        XtaskError::ArchitectureViolation(format!("invalid manifest {}: {error}", path.display()))
    })
}

fn check_bare_feature_name_collisions_in_manifest(
    package_name: &str,
    cli_features: &BTreeSet<String>,
    manifest: &toml::Value,
    violations: &mut Vec<String>,
) {
    let features = feature_table_names(manifest);
    let dep_referenced = dependency_names_referenced_via_dep(manifest);
    for dependency in optional_dependency_names(manifest) {
        if !cli_features.contains(&dependency)
            || features.contains(&dependency)
            || !dep_referenced.contains(&dependency)
        {
            continue;
        }
        violations.push(format!(
            "[FEATURE-ACTIVATION] optional dependency `{dependency}` of `{package_name}` is referenced only through `dep:` and has no explicit `{dependency}` feature, so `cargo auditable` re-passing the enabled `merman-cli` feature name `{dependency}` to `cargo metadata` fails bare-name activation; add an explicit `{dependency}` feature that activates it"
        ));
    }
}

fn effective_feature_names(manifest: &toml::Value) -> BTreeSet<String> {
    let mut names = feature_table_names(manifest);
    let dep_referenced = dependency_names_referenced_via_dep(manifest);
    for dependency in optional_dependency_names(manifest) {
        if !dep_referenced.contains(&dependency) {
            names.insert(dependency);
        }
    }
    names
}

fn feature_table_names(manifest: &toml::Value) -> BTreeSet<String> {
    manifest
        .get("features")
        .and_then(toml::Value::as_table)
        .map(|table| table.keys().cloned().collect())
        .unwrap_or_default()
}

fn dependency_sections(manifest: &toml::Value) -> Vec<&toml::Table> {
    let mut sections = Vec::new();
    for key in ["dependencies", "build-dependencies"] {
        if let Some(table) = manifest.get(key).and_then(toml::Value::as_table) {
            sections.push(table);
        }
    }
    if let Some(targets) = manifest.get("target").and_then(toml::Value::as_table) {
        for target in targets.values() {
            for key in ["dependencies", "build-dependencies"] {
                if let Some(table) = target.get(key).and_then(toml::Value::as_table) {
                    sections.push(table);
                }
            }
        }
    }
    sections
}

fn optional_dependency_names(manifest: &toml::Value) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for section in dependency_sections(manifest) {
        for (key, entry) in section {
            let Some(entry) = entry.as_table() else {
                continue;
            };
            if entry.get("optional") != Some(&toml::Value::Boolean(true)) {
                continue;
            }
            // Cargo resolves `dep:<name>`, implicit features, and bare feature activation
            // against the dependency's in-manifest TOML key, not its `package` rename target.
            names.insert(key.clone());
        }
    }
    names
}

fn dependency_names_referenced_via_dep(manifest: &toml::Value) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let Some(features) = manifest.get("features").and_then(toml::Value::as_table) else {
        return names;
    };
    for feature_items in features.values() {
        let Some(items) = feature_items.as_array() else {
            continue;
        };
        for item in items {
            if let Some(name) = item.as_str().and_then(|item| item.strip_prefix("dep:")) {
                names.insert(name.to_string());
            }
        }
    }
    names
}

fn check_dependency_policy_manifests(
    root: &Path,
    violations: &mut Vec<String>,
) -> Result<(), XtaskError> {
    let root_manifest_path = root.join("Cargo.toml");
    let root_manifest: toml::Value =
        toml::from_str(&fs::read_to_string(&root_manifest_path).map_err(|source| {
            XtaskError::ReadFile {
                path: root_manifest_path.display().to_string(),
                source,
            }
        })?)
        .map_err(|error| {
            XtaskError::ArchitectureViolation(format!("invalid root Cargo.toml: {error}"))
        })?;

    check_root_workspace_dependency_policy(&root_manifest, violations);

    let krilla_svg_path = root.join("vendor/krilla-svg/Cargo.toml");
    if krilla_svg_path.exists() {
        let krilla_svg: toml::Value =
            toml::from_str(&fs::read_to_string(&krilla_svg_path).map_err(|source| {
                XtaskError::ReadFile {
                    path: krilla_svg_path.display().to_string(),
                    source,
                }
            })?)
            .map_err(|error| {
                XtaskError::ArchitectureViolation(format!(
                    "invalid vendor/krilla-svg/Cargo.toml: {error}"
                ))
            })?;
        check_krilla_svg_manifest(&krilla_svg, violations);
    }

    let wasm_path = root.join("crates/merman-wasm/Cargo.toml");
    if wasm_path.exists() {
        let wasm_manifest: toml::Value =
            toml::from_str(&fs::read_to_string(&wasm_path).map_err(|source| {
                XtaskError::ReadFile {
                    path: wasm_path.display().to_string(),
                    source,
                }
            })?)
            .map_err(|error| {
                XtaskError::ArchitectureViolation(format!(
                    "invalid crates/merman-wasm/Cargo.toml: {error}"
                ))
            })?;
        check_merman_wasm_manifest(&wasm_manifest, violations);
    }

    Ok(())
}

fn check_root_workspace_dependency_policy(
    root_manifest: &toml::Value,
    violations: &mut Vec<String>,
) {
    let Some(deps) = root_manifest
        .get("workspace")
        .and_then(|w| w.get("dependencies"))
        .and_then(toml::Value::as_table)
    else {
        violations.push("[DEPENDENCY_POLICY] missing `[workspace.dependencies]` table".to_string());
        return;
    };

    // libm must be exact-pinned for deterministic transcendental math.
    let libm_version = deps.get("libm").and_then(|v| {
        v.get("version")
            .and_then(toml::Value::as_str)
            .or_else(|| v.as_str())
    });
    if !libm_version.is_some_and(|v| v.starts_with('=')) {
        violations.push(format!(
            "[DEPENDENCY_POLICY] `libm` must use an exact `=` pin for deterministic geometry, found {libm_version:?}"
        ));
    }

    // jiff must keep default-features = false so deterministic profiles never acquire system-timezone.
    let jiff_defaults_off = deps
        .get("jiff")
        .and_then(|v| v.get("default-features"))
        .and_then(toml::Value::as_bool)
        == Some(false);
    if !jiff_defaults_off {
        violations.push(
            "[DEPENDENCY_POLICY] `jiff` must set `default-features = false` in `[workspace.dependencies]`"
                .to_string(),
        );
    }

    // wasmi must disable defaults and keep `auto-dispatch` enabled to avoid unoptimized host stack overflow.
    let wasmi = deps.get("wasmi");
    let wasmi_defaults_off = wasmi
        .and_then(|v| v.get("default-features"))
        .and_then(toml::Value::as_bool)
        == Some(false);
    let wasmi_has_auto_dispatch = wasmi
        .and_then(|v| v.get("features"))
        .and_then(toml::Value::as_array)
        .is_some_and(|arr| arr.iter().any(|f| f.as_str() == Some("auto-dispatch")));
    if !wasmi_defaults_off || !wasmi_has_auto_dispatch {
        violations.push(
            "[DEPENDENCY_POLICY] `wasmi` must set `default-features = false` and enable `auto-dispatch`"
                .to_string(),
        );
    }

    // merman-usvg and merman-resvg must stay aligned on the same major.minor line.
    let usvg_ver = deps
        .get("usvg")
        .and_then(|v| v.get("version"))
        .and_then(toml::Value::as_str);
    let resvg_ver = deps
        .get("resvg")
        .and_then(|v| v.get("version"))
        .and_then(toml::Value::as_str);
    if let (Some(u), Some(r)) = (usvg_ver, resvg_ver) {
        let u_mm: Vec<&str> = u.split('.').take(2).collect();
        let r_mm: Vec<&str> = r.split('.').take(2).collect();
        if u_mm != r_mm {
            violations.push(format!(
                "[DEPENDENCY_POLICY] `usvg` ({u}) and `resvg` ({r}) forks must advance on the same major.minor line"
            ));
        }
    }
}

fn check_krilla_svg_manifest(manifest: &toml::Value, violations: &mut Vec<String>) {
    if let Some(features) = manifest
        .get("dependencies")
        .and_then(|d| d.get("usvg"))
        .and_then(|u| u.get("features"))
        .and_then(toml::Value::as_array)
    {
        for forbidden in ["system-fonts", "memmap-fonts"] {
            if features.iter().any(|f| f.as_str() == Some(forbidden)) {
                violations.push(format!(
                    "[ADR-0103] `vendor/krilla-svg/Cargo.toml` must not unconditionally enable `usvg/{forbidden}`"
                ));
            }
        }
    }
}

fn check_merman_wasm_manifest(manifest: &toml::Value, violations: &mut Vec<String>) {
    if let Some(features) = manifest
        .get("dependencies")
        .and_then(|d| d.get("merman-core"))
        .and_then(|c| c.get("features"))
        .and_then(toml::Value::as_array)
        && features.iter().any(|f| f.as_str() == Some("editor-facts"))
    {
        violations.push(
            "[ADR-0103] `crates/merman-wasm/Cargo.toml` must gate `merman-core/editor-facts` behind the `editor` feature, not enable it unconditionally in `[dependencies]`"
                .to_string(),
        );
    }
}

fn check_icon_registry_single_xml_parser(
    root: &Path,
    violations: &mut Vec<String>,
) -> Result<(), XtaskError> {
    let icon_root = root.join("crates/merman-render-core/src/icon_registry");
    if !icon_root.is_dir() {
        return Ok(());
    }
    let mut files = Vec::new();
    collect_rs_files(&icon_root, &mut files)?;
    for path in files {
        let rel = rel_posix(root, &path);
        if is_test_rs_path(&rel) {
            continue;
        }
        let source = fs::read_to_string(&path).map_err(|source| XtaskError::ReadFile {
            path: path.display().to_string(),
            source,
        })?;
        for (line_no, line) in production_lines(&source) {
            if line.contains("roxmltree") {
                violations.push(format!(
                    "[ADR-0103] `{rel}:{line_no}` uses `roxmltree` in production icon_registry code; icon XML must be parsed in a single `quick-xml` pass"
                ));
            }
        }
    }
    Ok(())
}

fn check_production_fixture_override_ban(
    root: &Path,
    violations: &mut Vec<String>,
) -> Result<(), XtaskError> {
    for &scan_root in PRODUCTION_FIXTURE_OVERRIDE_SCAN_ROOTS {
        let dir = root.join(scan_root);
        if !dir.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        collect_rs_files(&dir, &mut files)?;
        for path in files {
            let rel = rel_posix(root, &path);
            if is_test_rs_path(&rel) {
                continue;
            }
            let source = fs::read_to_string(&path).map_err(|source| XtaskError::ReadFile {
                path: path.display().to_string(),
                source,
            })?;
            scan_production_tokens(
                &rel,
                &source,
                FORBIDDEN_ADR0062_TOKENS,
                "ADR-0062",
                violations,
            );
            scan_production_tokens(
                &rel,
                &source,
                FORBIDDEN_PROD_TEST_SWITCH_TOKENS,
                "No production test/benchmark switches",
                violations,
            );
        }
    }
    Ok(())
}

fn check_production_domain_purity(
    root: &Path,
    violations: &mut Vec<String>,
) -> Result<(), XtaskError> {
    for &scan_root in PURE_DOMAIN_SCAN_ROOTS {
        let dir = root.join(scan_root);
        if !dir.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        collect_rs_files(&dir, &mut files)?;
        for path in files {
            let rel = rel_posix(root, &path);
            if is_test_rs_path(&rel) || PURE_DOMAIN_CLOCK_ALLOWLIST.contains(&rel.as_str()) {
                continue;
            }
            let source = fs::read_to_string(&path).map_err(|source| XtaskError::ReadFile {
                path: path.display().to_string(),
                source,
            })?;
            scan_production_tokens(
                &rel,
                &source,
                FORBIDDEN_PURITY_TOKENS,
                "RenderEnvironment purity",
                violations,
            );
        }
    }
    Ok(())
}

/// Core cross-platform link-detection helpers (checking Windows `FILE_ATTRIBUTE_REPARSE_POINT`
/// alongside `is_symlink()`) plus Unix-only platform code where NTFS junctions do not exist.
const RAW_IS_SYMLINK_ALLOWLIST: &[&str] = &[
    "crates/merman-fs-tx/src/lib.rs",
    "crates/fonttide/src/source.rs",
    "crates/fonttide/src/platform/fontconfig.rs",
    "crates/merman-export/src/font_source/system_only.rs",
];

const FORBIDDEN_RAW_SYMLINK_TOKENS: &[&str] = &[concat!(".", "is_symlink(")];

fn check_no_raw_is_symlink_in_production(
    root: &Path,
    violations: &mut Vec<String>,
) -> Result<(), XtaskError> {
    let crates_dir = root.join("crates");
    if !crates_dir.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<_> = fs::read_dir(&crates_dir)
        .map_err(|source| XtaskError::ReadFile {
            path: crates_dir.display().to_string(),
            source,
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| XtaskError::ReadFile {
            path: crates_dir.display().to_string(),
            source,
        })?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let src_dir = entry.path().join("src");
        if !src_dir.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        collect_rs_files(&src_dir, &mut files)?;
        for path in files {
            let rel = rel_posix(root, &path);
            if is_test_rs_path(&rel) || RAW_IS_SYMLINK_ALLOWLIST.contains(&rel.as_str()) {
                continue;
            }
            let source = fs::read_to_string(&path).map_err(|source| XtaskError::ReadFile {
                path: path.display().to_string(),
                source,
            })?;
            scan_production_tokens(
                &rel,
                &source,
                FORBIDDEN_RAW_SYMLINK_TOKENS,
                "Windows NTFS junction guard (use merman_fs_tx::is_link / fonttide::source::is_link)",
                violations,
            );
        }
    }
    Ok(())
}

fn scan_production_tokens(
    rel: &str,
    source: &str,
    forbidden: &[&str],
    rule_tag: &str,
    violations: &mut Vec<String>,
) {
    for (line_no, line) in production_lines(source) {
        for &token in forbidden {
            if line.contains(token) {
                violations.push(format!(
                    "[{rule_tag}] `{rel}:{line_no}` contains forbidden production token `{token}`"
                ));
            }
        }
    }
}

/// Yields `(1-based line number, trimmed non-comment line)` for production Rust code,
/// stopping at a top-level `#[cfg(test)]` test block or skipping inline `#[cfg(test)]` items.
fn production_lines(source: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut brace_depth: i32 = 0;
    let mut pending_cfg_test = false;
    let mut skipping_cfg_test_depth: Option<i32> = None;
    let mut in_block_comment = false;

    for (idx, raw_line) in source.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim();

        if in_block_comment {
            if trimmed.contains("*/") {
                in_block_comment = false;
            }
            continue;
        }
        if trimmed.starts_with("/*") {
            if !trimmed.contains("*/") {
                in_block_comment = true;
            }
            continue;
        }
        if trimmed.starts_with("//") {
            continue;
        }

        // Strip trailing line comments when scanning code tokens.
        let code = strip_line_comment(trimmed);

        if skipping_cfg_test_depth.is_none()
            && (code.contains("#[cfg(test)]") || code.contains("#[cfg(all(test,"))
        {
            pending_cfg_test = true;
        }

        let (opens, closes) = count_code_braces(code);

        if let Some(target_depth) = skipping_cfg_test_depth {
            brace_depth += opens - closes;
            if brace_depth <= target_depth {
                skipping_cfg_test_depth = None;
            }
            continue;
        }

        if pending_cfg_test {
            if opens > 0 {
                let target = brace_depth;
                brace_depth += opens - closes;
                pending_cfg_test = false;
                if brace_depth > target {
                    skipping_cfg_test_depth = Some(target);
                }
                continue;
            }
            if code.ends_with(';') {
                // Single-statement `#[cfg(test)] mod tests;` or `#[cfg(test)] use ...;`
                pending_cfg_test = false;
                continue;
            }
            // Multi-line attribute or signature before `{` or `;`.
            continue;
        }

        if !code.is_empty() {
            out.push((line_no, code));
        }
        brace_depth += opens - closes;
    }
    out
}

fn count_code_braces(code: &str) -> (i32, i32) {
    let bytes = code.as_bytes();
    let mut opens = 0i32;
    let mut closes = 0i32;
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];

        // Raw string literal: r"..." or r#"..."# (optionally preceded by b)
        if b == b'r'
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_')
            && let Some(end) = skip_raw_string(bytes, i)
        {
            i = end;
            continue;
        }

        // Ordinary string literal: "..."
        if b == b'"' {
            i += 1;
            let mut escape = false;
            while i < bytes.len() {
                if escape {
                    escape = false;
                } else if bytes[i] == b'\\' {
                    escape = true;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }

        // Character literal: 'x' or '\x' (distinguished from lifetimes like `'a`)
        if b == b'\'' {
            if bytes.get(i + 1) == Some(&b'\\') {
                // Escaped char literal like `'\''` or `'\{'` or `'\u{7b}'`
                i += 2;
                while i < bytes.len() && bytes[i] != b'\'' {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                continue;
            }
            // Single char literal `'{'` or multibyte char literal `'α'`
            if let Some(ch) = code[i + 1..].chars().next() {
                let after = i + 1 + ch.len_utf8();
                if bytes.get(after) == Some(&b'\'') {
                    i = after + 1;
                    continue;
                }
            }
        }

        if b == b'{' {
            opens += 1;
        } else if b == b'}' {
            closes += 1;
        }
        i += 1;
    }

    (opens, closes)
}

fn skip_raw_string(bytes: &[u8], start: usize) -> Option<usize> {
    let mut j = start + 1;
    let mut hashes = 0usize;
    while bytes.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    while j < bytes.len() {
        if bytes[j] == b'"' {
            let mut matched = 0usize;
            while matched < hashes && bytes.get(j + 1 + matched) == Some(&b'#') {
                matched += 1;
            }
            if matched == hashes {
                return Some(j + 1 + hashes);
            }
        }
        j += 1;
    }
    Some(bytes.len())
}

fn strip_line_comment(line: &str) -> &str {
    let mut in_string = false;
    let mut escape = false;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
        } else if b == b'"' {
            in_string = true;
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            return line[..i].trim_end();
        }
        i += 1;
    }
    line
}

fn is_test_rs_path(rel: &str) -> bool {
    let file_name = rel.rsplit('/').next().unwrap_or(rel);
    if file_name == "tests.rs"
        || file_name.ends_with("_tests.rs")
        || file_name.ends_with("_test.rs")
        || file_name.ends_with("_test_support.rs")
        || rel.contains("/tests/")
    {
        return true;
    }
    TEST_ONLY_SOURCE_FILES
        .iter()
        .any(|entry| rel == *entry || (entry.ends_with('/') && rel.starts_with(entry)))
}

fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> Result<(), XtaskError> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|source| XtaskError::ReadFile {
            path: dir.display().to_string(),
            source,
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| XtaskError::ReadFile {
            path: dir.display().to_string(),
            source,
        })?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
    Ok(())
}

fn rel_posix(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str, deps: &[&str]) -> MetadataPackage {
        MetadataPackage {
            name: name.to_string(),
            description: Some("desc".to_string()),
            license: Some("MIT OR Apache-2.0".to_string()),
            repository: Some("https://github.com/Latias94/merman".to_string()),
            publish: None,
            manifest_path: PathBuf::new(),
            dependencies: deps
                .iter()
                .map(|d| MetadataDependency {
                    name: (*d).to_string(),
                    kind: None,
                })
                .collect(),
        }
    }

    #[test]
    fn real_workspace_passes_architecture_contracts() {
        verify_architecture(Vec::new()).expect("current workspace must satisfy architecture rules");
    }

    fn bare_feature_manifest(features: &str) -> toml::Value {
        let source =
            format!("{features}\n\n[dependencies.png]\nversion = \"0.18.1\"\noptional = true\n");
        toml::from_str(&source).expect("test manifest must parse")
    }

    fn cli_features(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn rejects_dep_only_optional_dependency_colliding_with_cli_feature_name() {
        let manifest =
            bare_feature_manifest("[features]\nraster-images = [\"dep:png\", \"dep:zune-jpeg\"]");
        let mut violations = Vec::new();
        check_bare_feature_name_collisions_in_manifest(
            "merman-krilla",
            &cli_features(&["png", "jpeg"]),
            &manifest,
            &mut violations,
        );
        assert_eq!(violations.len(), 1);
        assert!(violations[0].contains("merman-krilla"));
        assert!(violations[0].contains("add an explicit `png` feature"));
    }

    #[test]
    fn accepts_explicit_feature_for_bare_name_activation() {
        let manifest =
            bare_feature_manifest("[features]\npng = [\"dep:png\"]\nraster-images = [\"dep:png\"]");
        let mut violations = Vec::new();
        check_bare_feature_name_collisions_in_manifest(
            "merman-krilla",
            &cli_features(&["png"]),
            &manifest,
            &mut violations,
        );
        assert!(violations.is_empty());
    }

    #[test]
    fn accepts_unreferenced_optional_dependency_with_implicit_feature() {
        let manifest = bare_feature_manifest("[features]");
        let mut violations = Vec::new();
        check_bare_feature_name_collisions_in_manifest(
            "merman-krilla",
            &cli_features(&["png"]),
            &manifest,
            &mut violations,
        );
        assert!(violations.is_empty());
    }

    #[test]
    fn ignores_target_optional_dependency_outside_cli_feature_names() {
        let manifest: toml::Value = toml::from_str(
            "[features]\nraster-images = [\"dep:png\"]\n\n[target.'cfg(unix)'.dependencies.png]\nversion = \"0.18.1\"\noptional = true\n",
        )
        .expect("test manifest must parse");
        let mut violations = Vec::new();
        check_bare_feature_name_collisions_in_manifest(
            "merman-krilla",
            &cli_features(&["jpeg"]),
            &manifest,
            &mut violations,
        );
        assert!(violations.is_empty());
    }

    #[test]
    fn rejects_renamed_optional_dependency_colliding_by_manifest_key() {
        let manifest: toml::Value = toml::from_str(
            "[features]\nraster-images = [\"dep:png\"]\n\n[dependencies.png]\npackage = \"png-alt\"\nversion = \"0.18.1\"\noptional = true\n",
        )
        .expect("test manifest must parse");
        let mut violations = Vec::new();
        check_bare_feature_name_collisions_in_manifest(
            "merman-krilla",
            &cli_features(&["png"]),
            &manifest,
            &mut violations,
        );
        assert_eq!(violations.len(), 1);
        assert!(violations[0].contains("optional dependency `png`"));
    }

    #[test]
    fn ignores_renamed_optional_dependency_whose_package_name_only_matches() {
        let manifest: toml::Value = toml::from_str(
            "[features]\nraster-images = [\"dep:png_alt\"]\n\n[dependencies.png_alt]\npackage = \"png\"\nversion = \"0.18.1\"\noptional = true\n",
        )
        .expect("test manifest must parse");
        let mut violations = Vec::new();
        check_bare_feature_name_collisions_in_manifest(
            "merman-krilla",
            &cli_features(&["png"]),
            &manifest,
            &mut violations,
        );
        assert!(violations.is_empty());
    }

    #[test]
    fn includes_implicit_cli_optional_dependency_features() {
        let cli_manifest: toml::Value = toml::from_str(
            "[features]\nsvg = []\nextra = [\"dep:hidden\"]\n\n[dependencies.png]\nversion = \"0.18.1\"\noptional = true\n\n[dependencies.hidden]\nversion = \"1.0\"\noptional = true\n",
        )
        .expect("test manifest must parse");
        let cli_features = effective_feature_names(&cli_manifest);
        assert!(cli_features.contains("svg"));
        assert!(cli_features.contains("png"));
        assert!(!cli_features.contains("hidden"));
    }

    #[test]
    fn fonttide_rejects_every_kind_of_workspace_dependency() {
        for kind in [None, Some("dev"), Some("build")] {
            let mut fonttide = pkg("fonttide", &["sha2", "dugong"]);
            fonttide.dependencies[1].kind = kind.map(str::to_owned);
            let mut violations = Vec::new();
            check_workspace_dag_and_metadata(&[fonttide, pkg("dugong", &[])], &mut violations);
            assert_eq!(violations.len(), 1);
            assert!(violations[0].contains(&format!(
                "{} dependency on workspace crate `dugong`",
                kind.unwrap_or("normal")
            )));
        }
    }

    #[test]
    fn rejects_cross_family_and_reverse_layer_dependencies() {
        let packages = vec![
            pkg("merman-model", &["merman-core"]),
            pkg("merman-core", &[]),
            pkg("merman-core-flow", &["merman-core-graph"]),
            pkg(
                "merman-render-flow",
                &["merman-render-graph", "merman-core"],
            ),
            pkg("merman-layout-shoal", &["roxmltree"]),
            pkg("merman-cli", &["tree-sitter-mermaid"]),
            pkg("tree-sitter-mermaid", &[]),
        ];
        let mut violations = Vec::new();
        check_workspace_dag_and_metadata(&packages, &mut violations);
        assert!(
            violations
                .iter()
                .any(|v| v.contains("foundation crate `merman-model`"))
        );
        assert!(
            violations
                .iter()
                .any(|v| v.contains("parser family cluster `merman-core-flow`"))
        );
        assert!(
            violations
                .iter()
                .any(|v| v.contains("render family cluster `merman-render-flow`"))
        );
        assert!(
            violations
                .iter()
                .any(|v| v.contains("pure layout crate `merman-layout-shoal`"))
        );
        assert!(
            violations
                .iter()
                .any(|v| v.contains("independent grammar package `tree-sitter-mermaid`"))
        );
    }

    #[test]
    fn rejects_dependency_policy_regressions() {
        let bad_root: toml::Value = toml::from_str(
            r#"
            [workspace.dependencies]
            libm = "0.2.16"
            jiff = "1.0.1"
            wasmi = { version = "2.0.0", default-features = false, features = ["stable"] }
            usvg = { package = "merman-usvg", version = "0.50.2" }
            resvg = { package = "merman-resvg", version = "0.51.0" }
            "#,
        )
        .unwrap();
        let mut violations = Vec::new();
        check_root_workspace_dependency_policy(&bad_root, &mut violations);
        assert_eq!(violations.len(), 4, "got: {violations:?}");

        let bad_krilla: toml::Value = toml::from_str(
            r#"
            [dependencies]
            usvg = { workspace = true, features = ["svgz", "system-fonts"] }
            "#,
        )
        .unwrap();
        let mut krilla_v = Vec::new();
        check_krilla_svg_manifest(&bad_krilla, &mut krilla_v);
        assert_eq!(krilla_v.len(), 1);

        let bad_wasm: toml::Value = toml::from_str(
            r#"
            [dependencies]
            merman-core = { workspace = true, features = ["editor-facts"] }
            "#,
        )
        .unwrap();
        let mut wasm_v = Vec::new();
        check_merman_wasm_manifest(&bad_wasm, &mut wasm_v);
        assert_eq!(wasm_v.len(), 1);
    }

    #[test]
    fn scans_production_code_while_skipping_cfg_test_blocks_and_comments() {
        let source = r#"
// upstream_docs_flowchart_001 comment is fine
fn prod_ok() -> usize { 1 }
fn prod_bad() {
    let _ = std::env::var("MERMAN_SECRET_POLICY");
    let _ = "upstream_docs_flowchart_001";
}
#[cfg(test)]
mod tests {
    fn helper() {
        let _ = std::env::var("TEST_ONLY");
        let _ = "upstream_docs_flowchart_001";
    }
}
"#;
        let mut adr_v = Vec::new();
        scan_production_tokens(
            "crates/merman-render/src/sample.rs",
            source,
            FORBIDDEN_ADR0062_TOKENS,
            "ADR-0062",
            &mut adr_v,
        );
        assert_eq!(adr_v.len(), 1, "expected 1 ADR-0062 hit, got {adr_v:?}");

        let mut purity_v = Vec::new();
        scan_production_tokens(
            "crates/merman-render/src/sample.rs",
            source,
            FORBIDDEN_PURITY_TOKENS,
            "RenderEnvironment purity",
            &mut purity_v,
        );
        assert_eq!(purity_v.len(), 1, "expected 1 purity hit, got {purity_v:?}");

        let switch_src = "struct Opts { plain_text_fast_path: bool }\n#[cfg(test)]\nmod t { fn f() { let plain_text_fast_path = false; } }\n";
        let mut switch_v = Vec::new();
        scan_production_tokens(
            "crates/merman-markup/src/sanitize.rs",
            switch_src,
            FORBIDDEN_PROD_TEST_SWITCH_TOKENS,
            "No production test/benchmark switches",
            &mut switch_v,
        );
        assert_eq!(
            switch_v.len(),
            1,
            "expected 1 production test-switch hit, got {switch_v:?}"
        );

        // Braces inside string/char/raw-string literals must not skew cfg(test) brace tracking.
        let literal_brace_src = r##"
fn prod_with_literals<'a>(_s: &'a str) {
    const OPEN: char = '{';
    let _raw = r#"{{{"#;
    let _esc = "{{";
}
#[cfg(test)]
mod tests {
    fn helper() {
        let _ = std::env::var("OK_IN_TEST");
    }
}
fn prod_after_tests() {
    let _ = std::env::var("BAD_IN_PROD");
}
"##;
        let mut lit_v = Vec::new();
        scan_production_tokens(
            "crates/merman-render/src/lit.rs",
            literal_brace_src,
            FORBIDDEN_PURITY_TOKENS,
            "RenderEnvironment purity",
            &mut lit_v,
        );
        assert_eq!(
            lit_v.len(),
            1,
            "expected exactly 1 hit after test block, got {lit_v:?}"
        );
        assert!(lit_v[0].contains("BAD_IN_PROD") || lit_v[0].contains("lit.rs:14"));

        let symlink_src = "fn bad(m: &std::fs::Metadata) -> bool { m.is_symlink() }\n#[cfg(test)]\nmod t { fn ok(m: &std::fs::Metadata) -> bool { m.is_symlink() } }\n";
        let mut symlink_v = Vec::new();
        scan_production_tokens(
            "crates/merman-cli/src/sample.rs",
            symlink_src,
            FORBIDDEN_RAW_SYMLINK_TOKENS,
            "Windows NTFS junction guard",
            &mut symlink_v,
        );
        assert_eq!(
            symlink_v.len(),
            1,
            "expected 1 raw is_symlink hit in production, got {symlink_v:?}"
        );
    }
}
