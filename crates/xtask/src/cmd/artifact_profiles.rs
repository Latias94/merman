//! Exact Cargo recipes for capability-bearing artifacts.

use super::capability_surface::CapabilityContractCatalog;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub(super) const ARTIFACT_PROFILE_DESCRIPTOR_PATH: &str = "capabilities/artifact-profiles-v2.json";
const ARTIFACT_PROFILE_SCHEMA_VERSION: u32 = 2;
const CAPABILITY_DESCRIPTOR_PATH: &str = "capabilities/feature-surface-v1.json";
const CARGO_DIST_PROFILE_IDS: [&str; 2] = ["cli-release", "lsp-stdio-release"];
const NATIVE_RUNTIME_FEATURE: &str = "native-runtime";
const NATIVE_RUNTIME_CAPABILITIES: [&str; 3] = ["system-clock", "system-random", "system-timezone"];

/// Classifies maintained artifact roots, not transitive Cargo feature resolution.
///
/// Data and output selectors do not provide source parsers. Independent consumers and the
/// Cargo closure verifier check those roots; source hosts retain their local selector contract.
fn source_diagram_families(
    package: &str,
    enabled: &BTreeSet<&str>,
) -> Result<BTreeSet<&'static str>, String> {
    match package {
        "fonttide" | "merman-model" | "merman-markup" | "merman-ascii" | "merman-render"
        | "merman-export" => Ok(BTreeSet::new()),
        "merman-core"
        | "merman"
        | "merman-analysis"
        | "merman-cli"
        | "merman-editor-core"
        | "merman-lsp"
        | "merman-bindings-core"
        | "merman-ffi"
        | "merman-uniffi"
        | "merman-wasm"
        | "merman-wasi"
        | "merman-typst-plugin"
        | "merman-rustdoc" => Ok(merman::model::family::diagram_family_selectors()
            .iter()
            .filter(|selector| {
                enabled.contains(selector.feature)
                    || (selector.feature == "diagram-flowchart"
                        && enabled.contains("lean-flowchart"))
                    || (selector.feature == "diagram-sequence" && enabled.contains("lean-sequence"))
            })
            .map(|selector| selector.logical_family_kind)
            .collect()),
        "merman-android-jni" | "merman-node-candidate" => {
            Ok(merman::model::family::diagram_family_selectors()
                .iter()
                .filter(|_| enabled.contains("all-diagrams"))
                .map(|selector| selector.logical_family_kind)
                .collect())
        }
        _ => Err(format!(
            "artifact root `{package}` has no declared source-parser ownership"
        )),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactProfileDescriptor {
    schema_version: u32,
    descriptor_id: String,
    capability_authority: AuthorityReference,
    profiles: Vec<ArtifactProfile>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorityReference {
    path: String,
    schema_version: u32,
    digest: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactProfile {
    id: String,
    description: String,
    semantic_target: String,
    #[serde(default)]
    build_only: bool,
    cargo: CargoRecipe,
    expected: ExpectedSurface,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CargoRecipe {
    package: String,
    manifest: String,
    profile: String,
    default_features: bool,
    features: Vec<String>,
    target: CargoTarget,
    build_target: BuildTarget,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct CargoTarget {
    name: String,
    kinds: Vec<String>,
    crate_types: Vec<String>,
    required_features: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
enum BuildTarget {
    Host,
    TargetSet { triples: Vec<String> },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectedSurface {
    diagram_families: Vec<String>,
    capabilities: Vec<String>,
    runtime_ids: Vec<String>,
    outputs: Vec<String>,
}

/// A validated WASM artifact recipe consumed by owner builds and the size matrix.
///
/// The matrix deliberately receives this projection only after the complete
/// artifact-profile descriptor has passed the same Cargo and capability checks
/// used for release recipes. It must not reconstruct a second Web feature map.
#[derive(Debug, Clone)]
pub(crate) struct WasmArtifactProfile {
    #[cfg(feature = "wasm-host")]
    pub(crate) diagram_families: Vec<String>,
    pub(crate) id: String,
    pub(crate) semantic_target: String,
    pub(crate) build_only: bool,
    pub(crate) package: String,
    pub(crate) manifest_path: PathBuf,
    pub(crate) cargo_profile: String,
    pub(crate) default_features: bool,
    pub(crate) features: Vec<String>,
    pub(crate) target_triple: String,
    pub(crate) artifact_name: String,
    pub(crate) capabilities: Vec<String>,
    pub(crate) runtime_ids: Vec<String>,
    pub(crate) outputs: Vec<String>,
}

/// An exact artifact feature recipe checked on the host or a matrix target.
#[derive(Debug, Clone)]
pub(crate) struct ArtifactCheckProfile {
    pub(crate) diagram_families: Vec<String>,
    pub(crate) id: String,
    pub(crate) package: String,
    pub(crate) manifest_path: PathBuf,
    pub(crate) default_features: bool,
    pub(crate) features: Vec<String>,
    pub(crate) target_name: String,
    pub(crate) target_kinds: Vec<String>,
    pub(crate) target_triple: Option<String>,
}

/// The validated artifact recipes projected from one descriptor load.
#[derive(Debug)]
pub(crate) struct ArtifactProfileCatalog {
    profile_count: usize,
    check_profiles: Vec<ArtifactCheckProfile>,
}

impl ArtifactProfileCatalog {
    pub(crate) fn profile_count(&self) -> usize {
        self.profile_count
    }

    pub(crate) fn into_check_profiles(self) -> Vec<ArtifactCheckProfile> {
        self.check_profiles
    }
}

impl ArtifactCheckProfile {
    pub(crate) fn configure_cargo_command(&self, command: &mut Command) -> Result<(), String> {
        command
            .arg("--package")
            .arg(&self.package)
            .arg("--manifest-path")
            .arg(&self.manifest_path);
        if !self.target_kinds.is_empty() && self.target_kinds.iter().all(|kind| kind == "bin") {
            command.arg("--bin").arg(&self.target_name);
        } else if self.target_kinds.iter().any(|kind| {
            matches!(
                kind.as_str(),
                "lib" | "proc-macro" | "cdylib" | "rlib" | "staticlib"
            )
        }) {
            command.arg("--lib");
        } else {
            return Err(format!(
                "artifact profile `{}` has unsupported Cargo target kinds {:?}",
                self.id, self.target_kinds
            ));
        }
        if !self.default_features {
            command.arg("--no-default-features");
        }
        if !self.features.is_empty() {
            command.arg("--features").arg(self.features.join(","));
        }
        if let Some(target) = &self.target_triple {
            command.arg("--target").arg(target);
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct CargoMetadata {
    packages: Vec<CargoPackage>,
    workspace_members: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct CargoPackage {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) manifest_path: PathBuf,
    #[serde(default)]
    pub(super) publish: Option<Vec<String>>,
    #[serde(default)]
    pub(super) features: BTreeMap<String, Vec<String>>,
    pub(super) targets: Vec<CargoMetadataTarget>,
    #[serde(default)]
    pub(super) metadata: serde_json::Value,
    #[serde(default)]
    pub(super) dependencies: Vec<CargoDependency>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct CargoDependency {
    pub(super) name: String,
    pub(super) kind: Option<String>,
    pub(super) uses_default_features: bool,
    #[serde(default)]
    pub(super) optional: bool,
    #[serde(default)]
    pub(super) features: Vec<String>,
}

impl CargoPackage {
    /// Follows local feature groups; Cargo owns dependency feature resolution.
    pub(super) fn local_feature_closure<'a>(
        &'a self,
        roots: impl IntoIterator<Item = &'a str>,
    ) -> Result<BTreeSet<&'a str>, String> {
        let mut visited = BTreeSet::new();
        let mut pending = roots.into_iter().collect::<Vec<_>>();
        while let Some(feature) = pending.pop() {
            if !visited.insert(feature) {
                continue;
            }
            let edges = self.features.get(feature).ok_or_else(|| {
                format!(
                    "{}: unknown feature `{feature}`",
                    self.manifest_path.display()
                )
            })?;
            for edge in edges {
                if !edge.starts_with("dep:")
                    && !edge.contains('/')
                    && self.features.contains_key(edge)
                {
                    pending.push(edge.as_str());
                }
            }
        }
        Ok(visited)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct CargoDistRecipe {
    default_features: bool,
    features: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct CargoMetadataTarget {
    name: String,
    kind: Vec<String>,
    crate_types: Vec<String>,
    #[serde(rename = "required-features", default)]
    required_features: Vec<String>,
}

struct ValidationContext {
    root: PathBuf,
    capability: CapabilityContractCatalog,
    packages: BTreeMap<(String, String), CargoPackage>,
    cargo_profiles: BTreeSet<String>,
    rust_targets: BTreeSet<String>,
}

fn require_non_empty(value: &str, path: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        Err(format!("{path}: must not be empty"))
    } else {
        Ok(())
    }
}

fn validate_kebab_id(value: &str, path: &str) -> Result<(), String> {
    require_non_empty(value, path)?;
    let bytes = value.as_bytes();
    if !bytes[0].is_ascii_lowercase()
        || !bytes[bytes.len() - 1].is_ascii_alphanumeric()
        || bytes.windows(2).any(|pair| pair == b"--")
        || bytes
            .iter()
            .any(|byte| !byte.is_ascii_lowercase() && !byte.is_ascii_digit() && *byte != b'-')
    {
        return Err(format!(
            "{path}: `{value}` must be a lowercase kebab-case ID"
        ));
    }
    Ok(())
}

fn validate_sorted_unique<'a>(
    values: &'a [String],
    path: &str,
) -> Result<BTreeSet<&'a str>, String> {
    let mut set = BTreeSet::new();
    for (index, value) in values.iter().enumerate() {
        require_non_empty(value, &format!("{path}[{index}]"))?;
        if !set.insert(value.as_str()) {
            return Err(format!("{path}[{index}]: duplicate value `{value}`"));
        }
    }
    if values.windows(2).any(|pair| pair[0] > pair[1]) {
        return Err(format!("{path}: values must be sorted"));
    }
    Ok(set)
}

fn validate_repo_file(root: &Path, relative: &str, path: &str) -> Result<PathBuf, String> {
    let relative_path = Path::new(relative);
    if relative_path.is_absolute()
        || relative_path.as_os_str().is_empty()
        || relative_path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(format!(
            "{path}: `{relative}` must be a normalized repository-relative file path"
        ));
    }
    let mut current = root.to_path_buf();
    for component in relative_path.components() {
        let Component::Normal(component) = component else {
            unreachable!("path components were validated")
        };
        current.push(component);
        let metadata = fs::symlink_metadata(&current)
            .map_err(|error| format!("{path}: cannot inspect `{relative}`: {error}"))?;
        if metadata.file_type().is_symlink() {
            return Err(format!("{path}: `{relative}` must not traverse a symlink"));
        }
    }
    if !current.is_file() {
        return Err(format!("{path}: `{relative}` must name a regular file"));
    }
    Ok(current)
}

fn read_descriptor(path: &Path) -> Result<ArtifactProfileDescriptor, String> {
    let source = fs::read_to_string(path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    serde_json::from_str(&source)
        .map_err(|error| format!("{}: descriptor schema error: {error}", path.display()))
}

fn relative_manifest(root: &Path, path: &Path) -> Result<String, String> {
    let path = fs::canonicalize(path).map_err(|error| {
        format!(
            "cannot resolve Cargo manifest `{}`: {error}",
            path.display()
        )
    })?;
    path.strip_prefix(root)
        .map_err(|_| {
            format!(
                "Cargo manifest `{}` is outside the workspace",
                path.display()
            )
        })
        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
}

pub(super) fn load_workspace_packages(
    root: &Path,
    cargo: &str,
    locked: bool,
) -> Result<Vec<CargoPackage>, String> {
    let mut command = Command::new(cargo);
    command.args(["metadata", "--no-deps", "--format-version", "1"]);
    if locked {
        command.arg("--locked");
    }
    let output = command
        .current_dir(root)
        .output()
        .map_err(|error| format!("cannot execute `{cargo} metadata`: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "`{cargo} metadata` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let metadata: CargoMetadata = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("cannot decode `cargo metadata`: {error}"))?;
    let workspace_members = metadata
        .workspace_members
        .into_iter()
        .collect::<BTreeSet<_>>();
    Ok(metadata
        .packages
        .into_iter()
        .filter(|package| workspace_members.contains(&package.id))
        .collect())
}

impl ValidationContext {
    fn load(root: &Path, locked: bool) -> Result<Self, String> {
        let root = fs::canonicalize(root).map_err(|error| {
            format!(
                "cannot resolve workspace root `{}`: {error}",
                root.display()
            )
        })?;
        let capability = super::capability_surface::load_capability_contract_catalog(&root)
            .map_err(|error| format!("capability authority: {error}"))?;
        let mut packages = BTreeMap::new();
        for package in load_workspace_packages(&root, "cargo", locked)? {
            let manifest = relative_manifest(&root, &package.manifest_path)?;
            packages.insert((package.name.clone(), manifest), package);
        }

        let root_manifest = fs::read_to_string(root.join("Cargo.toml"))
            .map_err(|error| format!("cannot read workspace Cargo.toml: {error}"))?;
        let root_manifest = toml::from_str::<toml::Table>(&root_manifest)
            .map_err(|error| format!("cannot parse workspace Cargo.toml: {error}"))?;
        let mut cargo_profiles = BTreeSet::from([
            "bench".to_string(),
            "dev".to_string(),
            "release".to_string(),
            "test".to_string(),
        ]);
        if let Some(profiles) = root_manifest.get("profile").and_then(toml::Value::as_table) {
            cargo_profiles.extend(profiles.keys().cloned());
        }

        let output = Command::new("rustc")
            .args(["--print", "target-list"])
            .current_dir(&root)
            .output()
            .map_err(|error| format!("cannot execute `rustc --print target-list`: {error}"))?;
        if !output.status.success() {
            return Err("`rustc --print target-list` failed".to_string());
        }
        let rust_targets = String::from_utf8(output.stdout)
            .map_err(|error| format!("rustc target list is not UTF-8: {error}"))?
            .lines()
            .map(str::to_string)
            .collect();

        Ok(Self {
            root,
            capability,
            packages,
            cargo_profiles,
            rust_targets,
        })
    }
}

fn validate_capability_feature_closure(
    profile: &ArtifactProfile,
    package: &CargoPackage,
    enabled: &BTreeSet<&str>,
    catalog: &CapabilityContractCatalog,
    path: &str,
) -> Result<(), String> {
    let declared = profile
        .expected
        .capabilities
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let fixed = package
        .metadata
        .get("merman")
        .and_then(|metadata| metadata.get("fixed-capabilities"))
        .map(|value| {
            value
                .as_array()
                .ok_or_else(|| {
                    format!(
                        "{}: package.metadata.merman.fixed-capabilities must be an array",
                        package.manifest_path.display()
                    )
                })?
                .iter()
                .enumerate()
                .map(|(index, value)| {
                    value.as_str().ok_or_else(|| {
                        format!(
                            "{}: package.metadata.merman.fixed-capabilities[{index}] must be a string",
                            package.manifest_path.display()
                        )
                    })
                })
                .collect::<Result<BTreeSet<_>, _>>()
        })
        .transpose()?
        .unwrap_or_default();
    for capability in &fixed {
        if !catalog.capability_targets.contains_key(*capability) {
            return Err(format!(
                "{}: package.metadata.merman.fixed-capabilities contains unknown capability `{capability}`",
                package.manifest_path.display()
            ));
        }
    }
    let mut enabled_feature_capabilities = package
        .features
        .keys()
        .filter(|feature| catalog.capability_targets.contains_key(*feature))
        .filter(|feature| enabled.contains(feature.as_str()))
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if enabled.contains(NATIVE_RUNTIME_FEATURE) {
        enabled_feature_capabilities.extend(NATIVE_RUNTIME_CAPABILITIES);
    }
    if package.name == "merman-render" && enabled.contains("svg-runtime") {
        enabled_feature_capabilities.insert("svg");
    }
    let actual = fixed
        .union(&enabled_feature_capabilities)
        .copied()
        .collect::<BTreeSet<_>>();
    if actual != declared {
        let missing = declared.difference(&actual).copied().collect::<Vec<_>>();
        let undeclared = actual.difference(&declared).copied().collect::<Vec<_>>();
        return Err(format!(
            "{path}.expected.capabilities: must equal package fixed capabilities plus enabled Cargo capability features; missing owners {missing:?}, undeclared enabled capabilities {undeclared:?}"
        ));
    }
    Ok(())
}

fn derive_output_surface<'a>(
    catalog: &'a CapabilityContractCatalog,
    target: &str,
    capabilities: &BTreeSet<&str>,
) -> BTreeSet<&'a str> {
    catalog
        .output_capabilities
        .iter()
        .filter(|(output, capability)| {
            capabilities.contains(capability.as_str())
                && catalog.output_targets[*output].contains(target)
        })
        .map(|(output, _)| output.as_str())
        .collect()
}

fn validate_cargo_dist_recipe(
    profile: &ArtifactProfile,
    package: &CargoPackage,
    path: &str,
) -> Result<(), String> {
    if !CARGO_DIST_PROFILE_IDS.contains(&profile.id.as_str()) {
        return Ok(());
    }
    if profile.cargo.profile != "dist" {
        return Err(format!(
            "{path}.cargo.profile: cargo-dist artifact `{}` must use the `dist` profile",
            profile.id
        ));
    }

    let metadata_path = format!("{path}.cargo.package.metadata.dist");
    let metadata = package
        .metadata
        .get("dist")
        .ok_or_else(|| format!("{metadata_path}: missing exact cargo-dist recipe"))?;
    let recipe = CargoDistRecipe::deserialize(metadata)
        .map_err(|error| format!("{metadata_path}: invalid cargo-dist recipe: {error}"))?;
    if recipe.default_features != profile.cargo.default_features {
        return Err(format!(
            "{metadata_path}.default-features: expected {}, found {}",
            profile.cargo.default_features, recipe.default_features
        ));
    }
    let actual_features =
        validate_sorted_unique(&recipe.features, &format!("{metadata_path}.features"))?;
    let expected_features = profile
        .cargo
        .features
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if actual_features != expected_features {
        return Err(format!(
            "{metadata_path}.features: exact artifact `{}` requires {expected_features:?}, found {actual_features:?}",
            profile.id
        ));
    }
    Ok(())
}

fn validate_expected(
    profile: &ArtifactProfile,
    catalog: &CapabilityContractCatalog,
    path: &str,
) -> Result<(), String> {
    let target = &profile.semantic_target;
    if !catalog.target_ids.contains(target) {
        return Err(format!("{path}.semantic_target: unknown target `{target}`"));
    }
    let capabilities = validate_sorted_unique(
        &profile.expected.capabilities,
        &format!("{path}.expected.capabilities"),
    )?;
    let runtime_ids = validate_sorted_unique(
        &profile.expected.runtime_ids,
        &format!("{path}.expected.runtime_ids"),
    )?;
    let outputs = validate_sorted_unique(
        &profile.expected.outputs,
        &format!("{path}.expected.outputs"),
    )?;

    for capability in &capabilities {
        let targets = catalog.capability_targets.get(*capability).ok_or_else(|| {
            format!("{path}.expected.capabilities: unknown capability `{capability}`")
        })?;
        if !targets.contains(target) {
            return Err(format!(
                "{path}.expected.capabilities: `{capability}` is unavailable on `{target}`"
            ));
        }
        for implied in &catalog.capability_implications[*capability] {
            if !capabilities.contains(implied.as_str()) {
                return Err(format!(
                    "{path}.expected.capabilities: `{capability}` requires `{implied}`"
                ));
            }
        }
    }

    if capabilities != runtime_ids {
        return Err(format!(
            "{path}.expected.runtime_ids: runtime report must equal the compiled capability IDs"
        ));
    }
    for output in &outputs {
        let output_target = catalog
            .output_targets
            .get(*output)
            .ok_or_else(|| format!("{path}.expected.outputs: unknown output `{output}`"))?;
        if !output_target.contains(target) {
            return Err(format!(
                "{path}.expected.outputs: `{output}` is unavailable on `{target}`"
            ));
        }
        let capability = &catalog.output_capabilities[*output];
        if !capabilities.contains(capability.as_str()) {
            return Err(format!(
                "{path}.expected.outputs: `{output}` requires capability `{capability}`"
            ));
        }
    }

    let derived_outputs = derive_output_surface(catalog, target, &capabilities);
    if outputs != derived_outputs {
        return Err(format!(
            "{path}.expected.outputs: must equal outputs derived from the canonical output catalog for target `{target}` and capabilities {capabilities:?}; expected {derived_outputs:?}, found {outputs:?}"
        ));
    }
    Ok(())
}

fn validate_profile(
    profile: &ArtifactProfile,
    context: &ValidationContext,
    path: &str,
) -> Result<(), String> {
    validate_kebab_id(&profile.id, &format!("{path}.id"))?;
    if profile.build_only && profile.semantic_target != "web" {
        return Err(format!(
            "{path}.build_only: build-only profiles must target Web"
        ));
    }
    require_non_empty(&profile.description, &format!("{path}.description"))?;
    require_non_empty(&profile.cargo.package, &format!("{path}.cargo.package"))?;
    validate_repo_file(
        &context.root,
        &profile.cargo.manifest,
        &format!("{path}.cargo.manifest"),
    )?;
    let key = (
        profile.cargo.package.clone(),
        profile.cargo.manifest.clone(),
    );
    let package = context.packages.get(&key).ok_or_else(|| {
        format!(
            "{path}.cargo: no workspace package `{}` at `{}`",
            profile.cargo.package, profile.cargo.manifest
        )
    })?;
    if !context.cargo_profiles.contains(&profile.cargo.profile) {
        return Err(format!(
            "{path}.cargo.profile: unknown Cargo profile `{}`",
            profile.cargo.profile
        ));
    }
    if profile.cargo.default_features {
        return Err(format!(
            "{path}.cargo.default_features: exact artifact recipes must disable Cargo defaults"
        ));
    }
    validate_sorted_unique(&profile.cargo.features, &format!("{path}.cargo.features"))?;
    for feature in &profile.cargo.features {
        if feature == "default" {
            return Err(format!(
                "{path}.cargo.features: exact artifact recipes must not enable the implicit `default` feature"
            ));
        }
        if !package.features.contains_key(feature) {
            return Err(format!(
                "{path}.cargo.features: package `{}` has no feature `{feature}`",
                package.name
            ));
        }
    }

    let target = package
        .targets
        .iter()
        .find(|candidate| candidate.name == profile.cargo.target.name)
        .ok_or_else(|| {
            format!(
                "{path}.cargo.target.name: package `{}` has no target `{}`",
                package.name, profile.cargo.target.name
            )
        })?;
    let expected_kinds = validate_sorted_unique(
        &profile.cargo.target.kinds,
        &format!("{path}.cargo.target.kinds"),
    )?;
    let actual_kinds = target
        .kind
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if expected_kinds != actual_kinds {
        return Err(format!(
            "{path}.cargo.target.kinds: expected {expected_kinds:?}, found {actual_kinds:?}"
        ));
    }
    let expected_crate_types = validate_sorted_unique(
        &profile.cargo.target.crate_types,
        &format!("{path}.cargo.target.crate_types"),
    )?;
    let actual_crate_types = target
        .crate_types
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if expected_crate_types != actual_crate_types {
        return Err(format!(
            "{path}.cargo.target.crate_types: expected {expected_crate_types:?}, found {actual_crate_types:?}"
        ));
    }
    let expected_required = validate_sorted_unique(
        &profile.cargo.target.required_features,
        &format!("{path}.cargo.target.required_features"),
    )?;
    let actual_required = target
        .required_features
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if expected_required != actual_required {
        return Err(format!(
            "{path}.cargo.target.required_features: expected {expected_required:?}, found {actual_required:?}"
        ));
    }
    let enabled =
        package.local_feature_closure(profile.cargo.features.iter().map(String::as_str))?;
    for required in expected_required {
        if !enabled.contains(required) {
            return Err(format!(
                "{path}.cargo.target.required_features: `{required}` is not enabled"
            ));
        }
    }
    validate_capability_feature_closure(profile, package, &enabled, &context.capability, path)?;
    let diagram_families = validate_sorted_unique(
        &profile.expected.diagram_families,
        &format!("{path}.expected.diagram_families"),
    )?;
    let selected_families = source_diagram_families(&package.name, &enabled)?;
    if diagram_families != selected_families {
        return Err(format!(
            "{path}.expected.diagram_families: must equal the source-parser family closure for `{}`; expected {selected_families:?}, found {diagram_families:?}",
            package.name
        ));
    }

    if let BuildTarget::TargetSet { triples } = &profile.cargo.build_target {
        if triples.is_empty() {
            return Err(format!(
                "{path}.cargo.build_target.triples: must not be empty"
            ));
        }
        validate_sorted_unique(triples, &format!("{path}.cargo.build_target.triples"))?;
        for triple in triples {
            if !context.rust_targets.contains(triple) {
                return Err(format!(
                    "{path}.cargo.build_target.triples: unknown rustc target `{triple}`"
                ));
            }
        }
    }
    validate_cargo_dist_recipe(profile, package, path)?;
    validate_expected(profile, &context.capability, path)
}

fn package_requires_artifact_profile(
    package: &CargoPackage,
    manifest: &str,
) -> Result<bool, String> {
    let Some(merman) = package.metadata.get("merman") else {
        return Ok(false);
    };
    let metadata = merman.as_object().ok_or_else(|| {
        format!("{manifest}: package.metadata.merman must be a table when present")
    })?;
    let Some(required) = metadata.get("artifact-profile-required") else {
        return Ok(false);
    };
    match required.as_bool() {
        Some(true) => Ok(true),
        Some(false) => Err(format!(
            "{manifest}: package.metadata.merman.artifact-profile-required must be omitted or true"
        )),
        None => Err(format!(
            "{manifest}: package.metadata.merman.artifact-profile-required must be boolean true"
        )),
    }
}

fn validate_artifact_profile_coverage(
    descriptor: &ArtifactProfileDescriptor,
    packages: &BTreeMap<(String, String), CargoPackage>,
) -> Result<(), String> {
    let covered_packages = descriptor
        .profiles
        .iter()
        .map(|profile| {
            (
                profile.cargo.package.as_str(),
                profile.cargo.manifest.as_str(),
            )
        })
        .collect::<BTreeSet<_>>();
    let required_packages = packages
        .iter()
        .filter_map(|((package, manifest), metadata)| {
            match package_requires_artifact_profile(metadata, manifest) {
                Ok(true) => Some(Ok((package.as_str(), manifest.as_str()))),
                Ok(false) => None,
                Err(error) => Some(Err(error)),
            }
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    let missing = required_packages
        .difference(&covered_packages)
        .map(|(package, manifest)| format!("`{package}` at `{manifest}`"))
        .collect::<Vec<_>>();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "profiles: Cargo build roots marked artifact-profile-required lack exact recipes: {}",
            missing.join(", ")
        ))
    }?;
    let unexpected = covered_packages
        .difference(&required_packages)
        .map(|(package, manifest)| format!("`{package}` at `{manifest}`"))
        .collect::<Vec<_>>();
    if unexpected.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "profiles: exact recipes reference Cargo packages without artifact-profile-required ownership: {}",
            unexpected.join(", ")
        ))
    }
}

fn validate_descriptor(
    descriptor: &ArtifactProfileDescriptor,
    context: &ValidationContext,
) -> Result<(), String> {
    if descriptor.schema_version != ARTIFACT_PROFILE_SCHEMA_VERSION {
        return Err(format!(
            "schema_version: expected {ARTIFACT_PROFILE_SCHEMA_VERSION}, found {}",
            descriptor.schema_version
        ));
    }
    validate_kebab_id(&descriptor.descriptor_id, "descriptor_id")?;
    if descriptor.capability_authority.path != CAPABILITY_DESCRIPTOR_PATH {
        return Err(format!(
            "capability_authority.path: expected `{CAPABILITY_DESCRIPTOR_PATH}`"
        ));
    }
    validate_repo_file(
        &context.root,
        &descriptor.capability_authority.path,
        "capability_authority.path",
    )?;
    if descriptor.capability_authority.schema_version != context.capability.schema_version {
        return Err(format!(
            "capability_authority.schema_version: expected {}, found {}",
            context.capability.schema_version, descriptor.capability_authority.schema_version
        ));
    }
    if descriptor.capability_authority.digest != context.capability.digest {
        return Err(format!(
            "capability_authority.digest: expected {}, found {}",
            context.capability.digest, descriptor.capability_authority.digest
        ));
    }
    if descriptor.profiles.is_empty() {
        return Err("profiles: must not be empty".to_string());
    }
    let mut ids = BTreeSet::new();
    let mut covered_targets = BTreeSet::new();
    for (index, profile) in descriptor.profiles.iter().enumerate() {
        let path = format!("profiles[{index}]");
        if !ids.insert(profile.id.as_str()) {
            return Err(format!("{path}.id: duplicate profile `{}`", profile.id));
        }
        if index > 0 && descriptor.profiles[index - 1].id > profile.id {
            return Err("profiles: entries must be sorted by ID".to_string());
        }
        validate_profile(profile, context, &path)?;
        covered_targets.insert(profile.semantic_target.as_str());
    }
    validate_artifact_profile_coverage(descriptor, &context.packages)?;
    for profile_id in CARGO_DIST_PROFILE_IDS {
        if !ids.contains(profile_id) {
            return Err(format!(
                "profiles: cargo-dist release requires exact artifact profile `{profile_id}`"
            ));
        }
    }
    let expected_targets = context
        .capability
        .target_ids
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if covered_targets != expected_targets {
        return Err(format!(
            "profiles: every semantic target needs at least one concrete build recipe; expected {expected_targets:?}, found {covered_targets:?}"
        ));
    }
    Ok(())
}

pub(crate) fn verify_artifact_profiles(args: Vec<String>) -> Result<(), String> {
    let root = super::workspace_root();
    let mut descriptor_path = root.join(ARTIFACT_PROFILE_DESCRIPTOR_PATH);
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--descriptor" => {
                index += 1;
                descriptor_path = PathBuf::from(
                    args.get(index)
                        .ok_or_else(|| "missing path after --descriptor".to_string())?,
                );
            }
            "--help" | "-h" => {
                println!("usage: xtask verify-artifact-profiles [--descriptor <path>]");
                return Ok(());
            }
            argument => return Err(format!("unknown argument `{argument}`")),
        }
        index += 1;
    }
    let catalog = load_artifact_profile_catalog_from(&root, &descriptor_path)?;
    println!(
        "validated {} exact artifact build profile(s)",
        catalog.profile_count()
    );
    Ok(())
}

/// Loads artifact recipes and workspace packages in one locked metadata pass.
pub(super) fn load_feature_matrix_inputs()
-> Result<(ArtifactProfileCatalog, Vec<CargoPackage>), String> {
    let root = super::workspace_root();
    let (descriptor, context) =
        load_validated_descriptor(&root, &root.join(ARTIFACT_PROFILE_DESCRIPTOR_PATH), true)?;
    let catalog = artifact_profile_catalog(descriptor)?;
    Ok((catalog, context.packages.into_values().collect()))
}

/// Loads every exact artifact recipe that produces the canonical browser or
/// Typst WASM binary measured by `wasm-size-matrix`.
///
/// The descriptor is intentionally the only source for Cargo feature lists,
/// target triples, and expected capabilities. A profile targeting one of those
/// semantic surfaces must be a single `wasm32-unknown-unknown` cdylib recipe;
/// otherwise it cannot be measured as one stable `.wasm` artifact.
pub(crate) fn load_wasm_size_artifact_profiles() -> Result<Vec<WasmArtifactProfile>, String> {
    let root = super::workspace_root();
    let (descriptor, _) =
        load_validated_descriptor(&root, &root.join(ARTIFACT_PROFILE_DESCRIPTOR_PATH), false)?;
    let profiles = wasm_artifact_profiles(&descriptor)?;
    validate_wasm_owner_closures(&profiles)?;
    Ok(profiles)
}

fn load_artifact_profile_catalog_from(
    root: &Path,
    descriptor_path: &Path,
) -> Result<ArtifactProfileCatalog, String> {
    let (descriptor, _) = load_validated_descriptor(root, descriptor_path, false)?;
    artifact_profile_catalog(descriptor)
}

fn artifact_profile_catalog(
    descriptor: ArtifactProfileDescriptor,
) -> Result<ArtifactProfileCatalog, String> {
    let profile_count = descriptor.profiles.len();
    let wasm_profiles = wasm_artifact_profiles(&descriptor)?;
    validate_wasm_owner_closures(&wasm_profiles)?;
    let check_profiles = artifact_check_profiles(descriptor);
    Ok(ArtifactProfileCatalog {
        profile_count,
        check_profiles,
    })
}

fn load_validated_descriptor(
    root: &Path,
    descriptor_path: &Path,
    locked: bool,
) -> Result<(ArtifactProfileDescriptor, ValidationContext), String> {
    let descriptor = read_descriptor(descriptor_path)?;
    let context = ValidationContext::load(root, locked)?;
    validate_descriptor(&descriptor, &context)?;
    Ok((descriptor, context))
}

fn artifact_check_profiles(descriptor: ArtifactProfileDescriptor) -> Vec<ArtifactCheckProfile> {
    descriptor
        .profiles
        .into_iter()
        .map(|profile| {
            let target_triple = match &profile.cargo.build_target {
                BuildTarget::Host => None,
                BuildTarget::TargetSet { triples } => {
                    let cross_only = triples
                        .iter()
                        .all(|target| target.contains("-android") || target.starts_with("wasm32-"));
                    cross_only
                        .then(|| {
                            triples
                                .iter()
                                .find(|target| {
                                    matches!(
                                        target.as_str(),
                                        "aarch64-linux-android"
                                            | "wasm32-unknown-unknown"
                                            | "wasm32-wasip1"
                                    )
                                })
                                .cloned()
                        })
                        .flatten()
                }
            };
            ArtifactCheckProfile {
                id: profile.id,
                package: profile.cargo.package,
                manifest_path: PathBuf::from(profile.cargo.manifest),
                default_features: profile.cargo.default_features,
                features: profile.cargo.features,
                target_name: profile.cargo.target.name,
                target_kinds: profile.cargo.target.kinds,
                diagram_families: profile.expected.diagram_families,
                target_triple,
            }
        })
        .collect()
}

fn wasm_artifact_profiles(
    descriptor: &ArtifactProfileDescriptor,
) -> Result<Vec<WasmArtifactProfile>, String> {
    let mut profiles = Vec::new();
    for profile in &descriptor.profiles {
        if !matches!(profile.semantic_target.as_str(), "web" | "typst") {
            continue;
        }

        if !profile
            .cargo
            .target
            .kinds
            .iter()
            .any(|kind| kind == "cdylib")
        {
            return Err(format!(
                "artifact profile `{}`: WASM size measurement requires a cdylib target",
                profile.id
            ));
        }
        let BuildTarget::TargetSet { triples } = &profile.cargo.build_target else {
            return Err(format!(
                "artifact profile `{}`: WASM size measurement requires a target-set recipe",
                profile.id
            ));
        };
        let [target_triple] = triples.as_slice() else {
            return Err(format!(
                "artifact profile `{}`: WASM size measurement requires exactly one target triple",
                profile.id
            ));
        };
        if target_triple != "wasm32-unknown-unknown" {
            return Err(format!(
                "artifact profile `{}`: WASM size measurement requires `wasm32-unknown-unknown`, found `{target_triple}`",
                profile.id
            ));
        }

        profiles.push(WasmArtifactProfile {
            id: profile.id.clone(),
            semantic_target: profile.semantic_target.clone(),
            build_only: profile.build_only,
            package: profile.cargo.package.clone(),
            manifest_path: PathBuf::from(&profile.cargo.manifest),
            cargo_profile: profile.cargo.profile.clone(),
            default_features: profile.cargo.default_features,
            features: profile.cargo.features.clone(),
            target_triple: target_triple.clone(),
            artifact_name: format!("{}.wasm", profile.cargo.target.name),
            capabilities: profile.expected.capabilities.clone(),
            runtime_ids: profile.expected.runtime_ids.clone(),
            outputs: profile.expected.outputs.clone(),
            #[cfg(feature = "wasm-host")]
            diagram_families: profile.expected.diagram_families.clone(),
        });
    }

    if profiles.is_empty() {
        return Err("artifact profiles: no Web or Typst WASM recipes are declared".to_string());
    }
    Ok(profiles)
}

fn validate_wasm_owner_closures(profiles: &[WasmArtifactProfile]) -> Result<(), String> {
    let typst_catalog = super::typst_profiles::load_typst_profiles()
        .map_err(|error| format!("Typst artifact profile owner: {error}"))?;
    super::typst_profiles::validate_typst_artifact_profiles(&typst_catalog, profiles)
        .map_err(|error| format!("Typst artifact profile owner: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::sync::OnceLock;

    fn committed_value() -> Value {
        let path = super::super::workspace_root().join(ARTIFACT_PROFILE_DESCRIPTOR_PATH);
        serde_json::from_str(&fs::read_to_string(path).expect("committed descriptor"))
            .expect("valid JSON")
    }

    fn context() -> &'static ValidationContext {
        static CONTEXT: OnceLock<ValidationContext> = OnceLock::new();
        CONTEXT.get_or_init(|| {
            ValidationContext::load(&super::super::workspace_root(), false).unwrap()
        })
    }

    #[test]
    fn diagram_families_are_required_sorted_and_match_the_recipe() {
        for replacement in [
            None,
            Some(json!(["error"])),
            Some(json!(["gantt", "flowchart"])),
            Some(json!([])),
        ] {
            let mut value = committed_value();
            let expected = value["profiles"][0]["expected"].as_object_mut().unwrap();
            match replacement {
                Some(families) => {
                    expected.insert("diagram_families".to_string(), families);
                }
                None => {
                    expected.remove("diagram_families");
                }
            }
            assert!(validate_fixture(value).is_err());
        }
    }

    #[test]
    fn output_and_data_roots_do_not_claim_source_parsers() {
        let enabled = merman::model::family::diagram_family_selectors()
            .iter()
            .map(|selector| selector.feature)
            .collect();
        for package in [
            "fonttide",
            "merman-model",
            "merman-markup",
            "merman-ascii",
            "merman-render",
            "merman-export",
        ] {
            assert!(
                source_diagram_families(package, &enabled)
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(source_diagram_families("unclassified-host", &enabled).is_err());
    }

    #[test]
    fn source_roots_keep_their_local_family_selection() {
        let enabled = BTreeSet::from(["diagram-flowchart", "diagram-gantt", "svg"]);
        for package in ["merman-core", "merman", "merman-wasm", "merman-analysis"] {
            assert_eq!(
                source_diagram_families(package, &enabled).unwrap(),
                BTreeSet::from(["flowchart", "gantt"])
            );
        }
    }

    #[test]
    fn rejects_parser_claims_from_selected_data_and_output_recipes() {
        for id in [
            "rust-model-all",
            "rust-markup-full",
            "rust-ascii",
            "rust-render-native-svg",
        ] {
            let mut value = committed_value();
            let index = profile_index(&value, id);
            value["profiles"][index]["expected"]["diagram_families"] = json!(["flowchart"]);
            let error = validate_fixture(value).unwrap_err();
            assert!(
                error.contains("source-parser family closure"),
                "{id}: {error}"
            );
        }
    }

    #[test]
    fn new_library_owners_require_at_least_one_exact_recipe() {
        for package in ["merman-model", "merman-markup"] {
            let mut value = committed_value();
            value["profiles"]
                .as_array_mut()
                .unwrap()
                .retain(|profile| profile["cargo"]["package"] != package);
            let error = validate_fixture(value).unwrap_err();
            assert!(
                error.contains("artifact-profile-required lack exact recipes"),
                "{error}"
            );
            assert!(error.contains(package), "{error}");
        }
    }

    #[test]
    fn relative_manifest_normalizes_equivalent_path_spellings() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let root = temporary.path().join("workspace");
        fs::create_dir_all(root.join("nested")).expect("workspace directories");
        fs::write(root.join("Cargo.toml"), "[workspace]\n").expect("workspace manifest");

        let canonical_root = fs::canonicalize(&root).expect("canonical workspace root");
        let alternate_manifest = root.join("nested").join("..").join("Cargo.toml");

        assert_eq!(
            relative_manifest(&canonical_root, &alternate_manifest).unwrap(),
            "Cargo.toml"
        );
    }

    fn validate_fixture(value: Value) -> Result<(), String> {
        let descriptor = serde_json::from_value::<ArtifactProfileDescriptor>(value)
            .map_err(|error| format!("descriptor schema: {error}"))?;
        validate_descriptor(&descriptor, context())
    }

    fn committed_descriptor() -> ArtifactProfileDescriptor {
        serde_json::from_value(committed_value()).expect("committed descriptor schema")
    }

    fn packages_with_merman_metadata(
        package_name: &str,
        metadata: Value,
    ) -> BTreeMap<(String, String), CargoPackage> {
        let mut packages = context().packages.clone();
        let package = packages
            .iter_mut()
            .find_map(|((name, _), package)| (name == package_name).then_some(package))
            .expect("workspace package");
        package.metadata["merman"] = metadata;
        packages
    }

    fn profile_index(value: &Value, id: &str) -> usize {
        value["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .position(|profile| profile["id"] == id)
            .unwrap()
    }

    #[test]
    fn committed_profiles_match_current_cargo_and_capability_authorities() {
        let value = committed_value();
        validate_fixture(value).unwrap();
    }

    #[test]
    fn catalog_projects_a_check_for_every_exact_artifact_feature_recipe() {
        let descriptor = committed_descriptor();
        validate_descriptor(&descriptor, context()).unwrap();

        let catalog = artifact_profile_catalog(descriptor.clone()).unwrap();
        assert_eq!(catalog.profile_count(), descriptor.profiles.len());
        let checks = catalog.into_check_profiles();
        assert_eq!(checks.len(), descriptor.profiles.len());
        for (check, profile) in checks.iter().zip(&descriptor.profiles) {
            assert_eq!(check.id, profile.id);
            assert_eq!(check.features, profile.cargo.features);
            assert_eq!(check.default_features, profile.cargo.default_features);
            assert_eq!(check.target_name, profile.cargo.target.name);
            assert_eq!(check.target_kinds, profile.cargo.target.kinds);
            let target = match profile.id.as_str() {
                "android-native" | "flutter-android-native" => Some("aarch64-linux-android"),
                id if id.starts_with("sdk-wasi-") => Some("wasm32-wasip1"),
                id if id.starts_with("web-") || id == "typst-wasm" => {
                    Some("wasm32-unknown-unknown")
                }
                _ => None,
            };
            assert_eq!(check.target_triple.as_deref(), target, "{}", profile.id);
            let mut cargo = Command::new("cargo");
            check.configure_cargo_command(&mut cargo).unwrap();
            let arguments = cargo.get_args().collect::<Vec<_>>();
            assert!(arguments.contains(&std::ffi::OsStr::new("--no-default-features")));
            assert_eq!(
                arguments.contains(&std::ffi::OsStr::new("--target")),
                target.is_some()
            );
        }
    }

    #[test]
    fn lean_profiles_use_direct_scene_outputs_without_legacy_runtime_capabilities() {
        let descriptor = committed_descriptor();
        for (id, family, features, build_only) in [
            (
                "rust-lean-flowchart-compact-svg",
                "flowchart",
                &["layout-shoal-flat", "lean-compact-svg", "lean-flowchart"][..],
                false,
            ),
            (
                "rust-lean-flowchart-draw-list",
                "flowchart",
                &["layout-shoal-flat", "lean-draw-list", "lean-flowchart"],
                false,
            ),
            (
                "web-slim-flowchart",
                "flowchart",
                &["layout-shoal-flat", "lean-compact-svg", "lean-flowchart"],
                true,
            ),
            (
                "web-slim-sequence",
                "sequence",
                &["lean-compact-svg", "lean-sequence"],
                true,
            ),
        ] {
            let profile = descriptor
                .profiles
                .iter()
                .find(|profile| profile.id == id)
                .unwrap();
            assert_eq!(profile.cargo.features, features, "{id}");
            assert_eq!(profile.build_only, build_only, "{id}");
            assert_eq!(profile.expected.diagram_families, [family], "{id}");
            assert!(profile.expected.capabilities.is_empty(), "{id}");
            assert!(profile.expected.runtime_ids.is_empty(), "{id}");
            assert!(profile.expected.outputs.is_empty(), "{id}");
        }
    }

    #[test]
    fn export_profiles_report_only_the_outputs_they_expose() {
        let value = committed_value();
        for (profile_id, expected) in [
            ("rust-export-jpeg", json!(["jpeg"])),
            ("rust-export-native-sdk", json!(["jpeg", "pdf", "png"])),
            ("rust-export-pdf", json!(["pdf"])),
            ("rust-export-png", json!(["png"])),
        ] {
            let index = profile_index(&value, profile_id);
            assert_eq!(
                value["profiles"][index]["expected"]["capabilities"],
                expected
            );
            assert_eq!(
                value["profiles"][index]["expected"]["runtime_ids"],
                expected
            );
            assert_eq!(value["profiles"][index]["expected"]["outputs"], expected);
        }
    }

    #[test]
    fn rustdoc_profile_selects_renderer_engines_as_direct_leaves() {
        let value = committed_value();
        let index = profile_index(&value, "rustdoc-static-svg");
        assert_eq!(
            value["profiles"][index]["cargo"]["features"],
            json!([
                "all-diagrams",
                "layout-cytoscape",
                "layout-dagre",
                "layout-elk",
                "layout-shoal",
                "parity-svg",
                "rough-svg",
                "svg"
            ])
        );
        assert_eq!(
            value["profiles"][index]["expected"]["capabilities"],
            json!([
                "layout-cytoscape",
                "layout-dagre",
                "layout-elk",
                "layout-shoal",
                "parity-svg",
                "rough-svg",
                "svg"
            ])
        );
    }

    #[test]
    fn rejects_unknown_cargo_feature() {
        let mut value = committed_value();
        let index = profile_index(&value, "typst-wasm");
        value["profiles"][index]["cargo"]["features"] = json!(["not-a-feature"]);
        let error = validate_fixture(value).unwrap_err();
        assert!(error.contains("has no feature `not-a-feature`"), "{error}");
    }

    #[test]
    fn schema_rejects_removed_preset_binding() {
        let mut value = committed_value();
        let index = profile_index(&value, "cli-release");
        value["profiles"][index]["expected"]["preset"] = json!("preset-mmdc");
        let error = validate_fixture(value).unwrap_err();
        assert!(error.contains("unknown field `preset`"), "{error}");
    }

    #[test]
    fn rejects_cargo_defaults_for_every_exact_recipe() {
        let mut value = committed_value();
        let index = profile_index(&value, "lsp-library");
        value["profiles"][index]["cargo"]["default_features"] = json!(true);
        let error = validate_fixture(value).unwrap_err();
        assert!(
            error.contains("exact artifact recipes must disable Cargo defaults"),
            "{error}"
        );
    }

    #[test]
    fn rejects_explicit_default_feature_in_an_exact_recipe() {
        let mut value = committed_value();
        let index = profile_index(&value, "rust-native-svg");
        value["profiles"][index]["cargo"]["features"] = json!(["default"]);
        let error = validate_fixture(value).unwrap_err();
        assert!(
            error.contains("must not enable the implicit `default` feature"),
            "{error}"
        );
    }

    #[test]
    fn rejects_missing_capability_bearing_package_recipe() {
        let mut value = committed_value();
        let index = profile_index(&value, "rust-ascii");
        value["profiles"].as_array_mut().unwrap().remove(index);
        let error = validate_fixture(value).unwrap_err();
        assert!(
            error.contains("artifact-profile-required lack exact recipes"),
            "{error}"
        );
        assert!(error.contains("merman-ascii"), "{error}");
    }

    #[test]
    fn rejects_malformed_artifact_profile_owner_table() {
        let packages = packages_with_merman_metadata("merman-ascii", json!("required"));
        let error =
            validate_artifact_profile_coverage(&committed_descriptor(), &packages).unwrap_err();
        assert!(
            error.contains("package.metadata.merman must be a table"),
            "{error}"
        );
    }

    #[test]
    fn rejects_malformed_artifact_profile_required_marker() {
        let packages = packages_with_merman_metadata(
            "merman-ascii",
            json!({"artifact-profile-required": "yes"}),
        );
        let error =
            validate_artifact_profile_coverage(&committed_descriptor(), &packages).unwrap_err();
        assert!(error.contains("must be boolean true"), "{error}");
    }

    #[test]
    fn rejects_profile_for_package_without_owner_marker() {
        let packages = packages_with_merman_metadata("merman-ascii", json!({}));
        let error =
            validate_artifact_profile_coverage(&committed_descriptor(), &packages).unwrap_err();
        assert!(
            error.contains("without artifact-profile-required ownership"),
            "{error}"
        );
        assert!(error.contains("merman-ascii"), "{error}");
    }

    #[test]
    fn rejects_cargo_dist_feature_drift_from_exact_release_profile() {
        let mut value = committed_value();
        let index = profile_index(&value, "cli-release");
        for field in [
            &["cargo", "features"][..],
            &["expected", "capabilities"][..],
            &["expected", "runtime_ids"][..],
        ] {
            value["profiles"][index][field[0]][field[1]]
                .as_array_mut()
                .unwrap()
                .retain(|item| item != "system-timing");
        }
        let error = validate_fixture(value).unwrap_err();
        assert!(error.contains("package.metadata.dist.features"), "{error}");
    }

    #[test]
    fn rejects_cargo_dist_profile_drift_from_exact_release_profile() {
        let mut value = committed_value();
        let index = profile_index(&value, "cli-release");
        value["profiles"][index]["cargo"]["profile"] = json!("release");
        let error = validate_fixture(value).unwrap_err();
        assert!(error.contains("must use the `dist` profile"), "{error}");
    }

    #[test]
    fn rejects_output_without_its_capability() {
        let mut value = committed_value();
        let index = profile_index(&value, "web-ascii");
        value["profiles"][index]["cargo"]["features"]
            .as_array_mut()
            .unwrap()
            .retain(|item| item != "ascii");
        value["profiles"][index]["expected"]["capabilities"]
            .as_array_mut()
            .unwrap()
            .retain(|item| item != "ascii");
        value["profiles"][index]["expected"]["runtime_ids"]
            .as_array_mut()
            .unwrap()
            .retain(|item| item != "ascii");
        let error = validate_fixture(value).unwrap_err();
        assert!(error.contains("requires capability `ascii`"), "{error}");
    }

    #[test]
    fn rejects_declared_capability_removed_from_the_cargo_feature_closure() {
        let mut value = committed_value();
        let index = profile_index(&value, "rust-all");
        value["profiles"][index]["cargo"]["features"]
            .as_array_mut()
            .unwrap()
            .retain(|feature| feature != "editor");
        let error = validate_fixture(value).unwrap_err();
        assert!(error.contains("missing owners [\"editor\"]"), "{error}");
    }

    #[test]
    fn rejects_enabled_cargo_capability_omitted_from_the_declaration() {
        let mut value = committed_value();
        let index = profile_index(&value, "rust-editor-facade");
        value["profiles"][index]["expected"]["capabilities"]
            .as_array_mut()
            .unwrap()
            .retain(|capability| capability != "analysis");
        value["profiles"][index]["expected"]["runtime_ids"]
            .as_array_mut()
            .unwrap()
            .retain(|capability| capability != "analysis");
        let error = validate_fixture(value).unwrap_err();
        assert!(
            error.contains("undeclared enabled capabilities [\"analysis\"]"),
            "{error}"
        );
    }

    #[test]
    fn rejects_capability_not_owned_by_the_artifact_package() {
        let mut value = committed_value();
        let index = profile_index(&value, "rust-core");
        value["profiles"][index]["expected"]["capabilities"] = json!(["analysis"]);
        value["profiles"][index]["expected"]["runtime_ids"] = json!(["analysis"]);
        let error = validate_fixture(value).unwrap_err();
        assert!(error.contains("missing owners [\"analysis\"]"), "{error}");
    }

    #[test]
    fn rejects_output_omitted_from_the_canonical_capability_surface() {
        let mut value = committed_value();
        let index = profile_index(&value, "rust-svg-basic");
        value["profiles"][index]["expected"]["outputs"] = json!([]);
        let error = validate_fixture(value).unwrap_err();
        assert!(
            error.contains("must equal outputs derived from the canonical output catalog"),
            "{error}"
        );
        assert!(error.contains("\"svg\""), "{error}");
    }

    #[test]
    fn derives_outputs_without_assuming_a_binding_transport() {
        let catalog = &context().capability;
        let outputs =
            derive_output_surface(catalog, "native", &BTreeSet::from(["analysis", "svg"]));

        assert_eq!(outputs, BTreeSet::from(["svg"]));
    }

    #[test]
    fn rejects_unknown_rust_target() {
        let mut value = committed_value();
        let index = profile_index(&value, "web-full");
        value["profiles"][index]["cargo"]["build_target"]["triples"] = json!(["not-a-rust-target"]);
        let error = validate_fixture(value).unwrap_err();
        assert!(error.contains("unknown rustc target"), "{error}");
    }

    #[test]
    fn rejects_duplicate_profile() {
        let mut value = committed_value();
        let duplicate = value["profiles"][0].clone();
        value["profiles"]
            .as_array_mut()
            .unwrap()
            .insert(1, duplicate);
        let error = validate_fixture(value).unwrap_err();
        assert!(error.contains("duplicate profile"), "{error}");
    }

    #[test]
    fn schema_rejects_transport_and_release_bookkeeping() {
        let mut value = committed_value();
        value["transport_authority"] = json!({"path": "README.md"});
        let error = validate_fixture(value).unwrap_err();
        assert!(
            error.contains("unknown field `transport_authority`"),
            "{error}"
        );
    }

    #[test]
    fn schema_rejects_manual_observation_state() {
        let mut value = committed_value();
        let index = profile_index(&value, "rust-core");
        value["profiles"][index]["state"] = json!("observed");
        let error = validate_fixture(value).unwrap_err();
        assert!(error.contains("unknown field `state`"), "{error}");
    }
}
