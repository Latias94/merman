use crate::XtaskError;
use crate::cmd::{
    PINNED_DOMPURIFY_VERSION, ensure_content_addressed_js_script, spawn_timeout_managed_child,
    upstream_svg_package_tree_sha256, wait_with_bounded_output, wait_with_timeout,
};
use crate::svgdom;
use crate::util::{
    extract_add_to_set_string_array, extract_frozen_add_to_set_string_array,
    extract_frozen_string_array,
};
use merman_fixture_render_context::{FixtureRenderContext, SecurityLevel};
use serde::Deserialize;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) const UPSTREAM_SVG_DIAGRAMS: &[&str] = &[
    "agentflow",
    "usecase",
    "er",
    "flowchart",
    "state",
    "class",
    "sequence",
    "info",
    "error",
    "pie",
    "requirement",
    "sankey",
    "packet",
    "timeline",
    "journey",
    "kanban",
    "gitgraph",
    "gantt",
    "c4",
    "block",
    "radar",
    "quadrantchart",
    "treemap",
    "xychart",
    "mindmap",
    "treeView",
    "ishikawa",
    "eventmodeling",
    "architecture",
    "venn",
    "swimlane",
    "cynefin",
    "wardley",
    "railroad",
    "railroadEbnf",
    "railroadAbnf",
    "railroadPeg",
];

static UPSTREAM_SVG_CHECK_RUN_COUNTER: AtomicU64 = AtomicU64::new(0);
static UPSTREAM_SVG_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn captures_parse_error_svg(diagram: &str) -> bool {
    diagram == "error"
}

// These imported negative fixtures already had Error SVG baselines before Mermaid 12.
// Packet and Radar retain documentation placeholders (Radar's restaurant example also has a
// trailing axis comma); the Treemap case uses a one-character classDef name, rejected by
// the upstream CLASS_DEF token. Sources: repo-ref/mermaid/packages/mermaid/src/docs/syntax/
// {packet,radar}.md and packages/parser/src/language/treemap/treemap.langium. The corresponding
// fixtures/upstream-svgs/{packet,radar,treemap} SVGs were Error diagrams in 11.17.2.
// Keep this explicit:
// neither a local parser result nor a newly failing upstream render authorizes an Error SVG.
fn fixture_captures_parse_error_svg(diagram: &str, stem: &str) -> bool {
    captures_parse_error_svg(diagram)
        || matches!(
            (diagram, stem),
            (
                "packet",
                "upstream_docs_packet_bits_syntax_v11_7_0_002" | "upstream_docs_packet_syntax_001"
            ) | (
                "radar",
                "upstream_docs_radar_axis_007"
                    | "upstream_docs_radar_curve_008"
                    | "upstream_docs_radar_examples_005"
                    | "upstream_docs_radar_options_009"
                    | "upstream_docs_radar_title_006"
            ) | (
                "treemap",
                "upstream_treemap_classdef_and_css_compiled_styles_db"
            )
        )
}

fn scripted_renderer_background_color(diagram: &str) -> &'static str {
    super::upstream_svg_capture_background(diagram).unwrap_or_default()
}

fn scripted_renderer_page_viewport_width(diagram: &str) -> u32 {
    if diagram == "gantt" {
        crate::cmd::GANTT_UPSTREAM_PAGE_VIEWPORT_WIDTH_PX
    } else {
        800
    }
}

fn scripted_renderer_container_width(diagram: &str) -> u32 {
    if diagram == "gantt" {
        crate::cmd::GANTT_UPSTREAM_CONTAINER_WIDTH_PX
    } else {
        scripted_renderer_page_viewport_width(diagram)
    }
}

pub(super) fn upstream_svg_render_input(
    diagram: &str,
    input_path: &Path,
    output_path: &Path,
    config_path: &Path,
    svg_id: &str,
    probe: &UpstreamSvgRenderProbe,
) -> JsonValue {
    serde_json::json!({
        "input_path": input_path.display().to_string(),
        "output_path": output_path.display().to_string(),
        "config_path": config_path.display().to_string(),
        "svg_id": svg_id,
        "seed": 1,
        "page_viewport_width": scripted_renderer_page_viewport_width(diagram),
        "container_width": scripted_renderer_container_width(diagram),
        "height": 600,
        "fixed_wall_clock_ms": crate::cmd::UPSTREAM_SVG_FIXED_WALL_CLOCK_MS,
        "background_color": scripted_renderer_background_color(diagram),
        "browser_executable": probe.browser_executable.display().to_string(),
        "runtime_artifact_path": probe.runtime_artifact_path.display().to_string(),
        "runtime_artifact_sha256": probe.render_environment.mermaid_runtime.artifact_sha256,
        "capture_parse_error_svg": captures_parse_error_svg(diagram),
    })
}

fn upstream_svg_supported_diagrams_message() -> String {
    format!("{}, all", UPSTREAM_SVG_DIAGRAMS.join(", "))
}

fn read_package_manifest(path: &Path) -> Result<JsonValue, XtaskError> {
    let text = fs::read_to_string(path).map_err(|source| XtaskError::ReadFile {
        path: path.display().to_string(),
        source,
    })?;
    serde_json::from_str(&text).map_err(|err| {
        XtaskError::UpstreamSvgFailed(format!(
            "failed to parse package metadata {}: {err}",
            path.display()
        ))
    })
}

fn required_package_manifest_string(
    manifest: &JsonValue,
    manifest_path: &Path,
    fields: &[&str],
) -> Result<String, XtaskError> {
    let value = fields
        .iter()
        .try_fold(manifest, |value, field| value.get(field))
        .and_then(JsonValue::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            XtaskError::UpstreamSvgFailed(format!(
                "package metadata {} must contain an exact string at {}",
                manifest_path.display(),
                fields.join(".")
            ))
        })?;
    Ok(value.to_string())
}

pub(crate) fn validate_mermaid_cli_install(tools_root: &Path) -> Result<PathBuf, XtaskError> {
    let tools_manifest_path = tools_root.join("package.json");
    let tools_manifest = read_package_manifest(&tools_manifest_path)?;
    let pinned_cli = required_package_manifest_string(
        &tools_manifest,
        &tools_manifest_path,
        &["devDependencies", "@mermaid-js/mermaid-cli"],
    )?;
    let pinned_mermaid = required_package_manifest_string(
        &tools_manifest,
        &tools_manifest_path,
        &["overrides", "mermaid"],
    )?;

    let mermaid_cli_root = tools_root.join("node_modules/@mermaid-js/mermaid-cli");
    let mermaid_cli_manifest_path = mermaid_cli_root.join("package.json");
    let installed_packages = [
        (
            "@mermaid-js/mermaid-cli",
            mermaid_cli_manifest_path.clone(),
            pinned_cli,
        ),
        (
            "mermaid",
            tools_root.join("node_modules/mermaid/package.json"),
            pinned_mermaid,
        ),
    ];

    for (package_name, installed_manifest_path, pinned_version) in installed_packages {
        let installed_manifest = read_package_manifest(&installed_manifest_path)?;
        let installed_version = required_package_manifest_string(
            &installed_manifest,
            &installed_manifest_path,
            &["version"],
        )?;
        if installed_version != pinned_version {
            return Err(XtaskError::UpstreamSvgFailed(format!(
                "installed {package_name} version {installed_version} does not match the pinned package metadata version {pinned_version} in {}; rerun with `--install` or run `npm ci` in {}",
                tools_manifest_path.display(),
                tools_root.display()
            )));
        }
    }

    let mermaid_cli_manifest = read_package_manifest(&mermaid_cli_manifest_path)?;
    let entry = required_package_manifest_string(
        &mermaid_cli_manifest,
        &mermaid_cli_manifest_path,
        &["bin", "mmdc"],
    )?;
    let entry = PathBuf::from(entry);
    if entry.is_absolute() {
        return Err(XtaskError::UpstreamSvgFailed(format!(
            "installed Mermaid CLI bin.mmdc must be relative to its package root: {}",
            entry.display()
        )));
    }
    let canonical_package_root =
        fs::canonicalize(&mermaid_cli_root).map_err(|source| XtaskError::ReadFile {
            path: mermaid_cli_root.display().to_string(),
            source,
        })?;
    let entry_path = mermaid_cli_root.join(entry);
    let canonical_entry = fs::canonicalize(&entry_path).map_err(|source| XtaskError::ReadFile {
        path: entry_path.display().to_string(),
        source,
    })?;
    if !canonical_entry.starts_with(&canonical_package_root) || !canonical_entry.is_file() {
        return Err(XtaskError::UpstreamSvgFailed(format!(
            "installed Mermaid CLI bin.mmdc must resolve to a file inside {}: {}",
            canonical_package_root.display(),
            canonical_entry.display()
        )));
    }

    // Keep the canonical paths only for containment validation. Node 24 cannot execute the
    // `\\?\C:\...` verbatim paths returned by fs::canonicalize on Windows, while the original
    // absolute drive or UNC spelling remains executable.
    Ok(entry_path)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpstreamSvgRuntimePackageRoots {
    mermaid: PathBuf,
    mermaid_cli: PathBuf,
    dompurify: PathBuf,
    compiler: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UpstreamSvgRenderProbe {
    render_environment: crate::cmd::UpstreamSvgRenderEnvironment,
    pub(super) browser_executable: PathBuf,
    runtime_package_roots: UpstreamSvgRuntimePackageRoots,
    runtime_artifact_path: PathBuf,
    sanitizer_probe_calls: u64,
    sanitizer_probe_removed_event: bool,
    #[serde(skip)]
    selected_package_hashes: BTreeMap<String, String>,
    #[serde(skip)]
    tools_root: PathBuf,
}

impl UpstreamSvgRenderProbe {
    pub(super) fn runtime_artifact_path(&self) -> &Path {
        &self.runtime_artifact_path
    }

    fn runtime_packages(&self) -> [(&str, &Path, &str); 4] {
        let roots = &self.runtime_package_roots;
        let runtime = &self.render_environment.mermaid_runtime;
        [
            (
                "mermaid",
                roots.mermaid.as_path(),
                runtime.mermaid_package_sha256.as_str(),
            ),
            (
                "@mermaid-js/mermaid-cli",
                roots.mermaid_cli.as_path(),
                runtime.mermaid_cli_package_sha256.as_str(),
            ),
            (
                "dompurify",
                roots.dompurify.as_path(),
                runtime.dompurify_package_sha256.as_str(),
            ),
            (
                "esbuild",
                roots.compiler.as_path(),
                runtime.compiler_package_sha256.as_str(),
            ),
        ]
    }

    fn verify_artifact(&self) -> Result<(), XtaskError> {
        if !self.runtime_artifact_path.is_absolute() || !self.runtime_artifact_path.is_file() {
            return Err(XtaskError::UpstreamSvgFailed(format!(
                "upstream SVG render probe returned an invalid runtime artifact: {}",
                self.runtime_artifact_path.display()
            )));
        }
        let bytes =
            fs::read(&self.runtime_artifact_path).map_err(|source| XtaskError::ReadFile {
                path: self.runtime_artifact_path.display().to_string(),
                source,
            })?;
        let actual = crate::util::sha256_hex(&bytes);
        if actual != self.render_environment.mermaid_runtime.artifact_sha256 {
            return Err(XtaskError::UpstreamSvgFailed(format!(
                "upstream SVG runtime artifact changed after the render-environment probe: {}",
                self.runtime_artifact_path.display()
            )));
        }
        Ok(())
    }

    pub(super) fn verified_render_environment(
        &self,
    ) -> Result<crate::cmd::UpstreamSvgRenderEnvironment, XtaskError> {
        self.render_environment.validate()?;
        self.verify_artifact()?;
        verify_selected_runtime_packages(&self.tools_root, &self.selected_package_hashes)?;
        Ok(self.render_environment.clone())
    }
}

fn verify_selected_runtime_packages(
    tools_root: &Path,
    selected_hashes: &BTreeMap<String, String>,
) -> Result<(), XtaskError> {
    if selected_hashes.is_empty() {
        return Err(XtaskError::UpstreamSvgFailed(
            "upstream SVG runtime has no selected package content snapshot".to_string(),
        ));
    }
    for (package_name, expected) in selected_hashes {
        let root = tools_root.join("node_modules").join(package_name);
        validate_upstream_svg_runtime_package_root(&root, package_name)?;
        let actual = upstream_svg_package_tree_sha256(&root)?;
        if &actual != expected {
            return Err(XtaskError::UpstreamSvgFailed(format!(
                "upstream SVG selected runtime package {package_name} content drift: expected={expected}, actual={actual}"
            )));
        }
    }
    Ok(())
}

fn validate_upstream_svg_runtime_package_root(
    root: &Path,
    package_name: &str,
) -> Result<(), XtaskError> {
    if !root.is_absolute() || !root.is_dir() {
        return Err(XtaskError::UpstreamSvgFailed(format!(
            "upstream SVG render probe returned an invalid {package_name} package root: {}",
            root.display()
        )));
    }
    let manifest_path = root.join("package.json");
    let manifest = read_package_manifest(&manifest_path)?;
    let actual_name = required_package_manifest_string(&manifest, &manifest_path, &["name"])?;
    if actual_name != package_name {
        return Err(XtaskError::UpstreamSvgFailed(format!(
            "upstream SVG runtime package root {} contains {actual_name:?}, expected {package_name:?}",
            root.display()
        )));
    }
    Ok(())
}

fn installed_mermaid_version(tools_root: &Path) -> Result<String, XtaskError> {
    let manifest_path = tools_root.join("node_modules/mermaid/package.json");
    let manifest = read_package_manifest(&manifest_path)?;
    required_package_manifest_string(&manifest, &manifest_path, &["version"])
}

fn validate_upstream_svg_render_probe(
    probe: UpstreamSvgRenderProbe,
    installed_mermaid_version: &str,
    compiler_version: &str,
    selected_hashes: &BTreeMap<String, String>,
) -> Result<UpstreamSvgRenderProbe, XtaskError> {
    probe.render_environment.validate()?;
    if !probe.browser_executable.is_absolute() || !probe.browser_executable.is_file() {
        return Err(XtaskError::UpstreamSvgFailed(format!(
            "upstream SVG render probe returned an invalid browser executable: {}",
            probe.browser_executable.display()
        )));
    }
    probe.verify_artifact()?;
    for (package_name, root, actual) in probe.runtime_packages() {
        validate_upstream_svg_runtime_package_root(root, package_name)?;
        if selected_hashes.get(package_name).map(String::as_str) != Some(actual) {
            return Err(XtaskError::UpstreamSvgFailed(format!(
                "installed runtime package content does not match the selected artifact: {package_name}={actual}"
            )));
        }
    }
    let runtime = &probe.render_environment.mermaid_runtime;
    if runtime.mermaid_version != installed_mermaid_version
        || runtime.dompurify_version != PINNED_DOMPURIFY_VERSION
        || runtime.compiler_version != compiler_version
    {
        return Err(XtaskError::UpstreamSvgFailed(format!(
            "upstream SVG render probe loaded unexpected runtime versions: Mermaid={}, DOMPurify={}, esbuild={}",
            runtime.mermaid_version, runtime.dompurify_version, runtime.compiler_version
        )));
    }
    if probe.sanitizer_probe_calls == 0 || !probe.sanitizer_probe_removed_event {
        return Err(XtaskError::UpstreamSvgFailed(
            "upstream SVG render probe did not prove the selected DOMPurify sanitized Mermaid output".to_string(),
        ));
    }
    Ok(probe)
}

pub(super) fn probe_upstream_svg_render_environment(
    tools_root: &Path,
) -> Result<UpstreamSvgRenderProbe, XtaskError> {
    let selected_hashes = super::mermaid_reference::selected_runtime_package_hashes()?;
    // Bind the build inputs before Node reads them, then recheck the same snapshot after probing.
    verify_selected_runtime_packages(tools_root, &selected_hashes)?;
    let script_path = ensure_upstream_svg_render_environment_probe_script()?;
    let mut command = Command::new("node");
    command
        .arg(&script_path)
        .current_dir(tools_root)
        .env("PUPPETEER_BROWSER", "chrome")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn_timeout_managed_child(&mut command).map_err(|err| {
        XtaskError::UpstreamSvgFailed(format!(
            "failed to run upstream SVG render environment probe {}: {err}",
            script_path.display()
        ))
    })?;
    const MAX_PROBE_OUTPUT_BYTES: u64 = 1024 * 1024;
    let output =
        wait_with_bounded_output(&mut child, Duration::from_secs(60), MAX_PROBE_OUTPUT_BYTES)
            .map_err(|err| {
                XtaskError::UpstreamSvgFailed(format!(
                    "upstream SVG render environment probe {} failed: {err}",
                    script_path.display()
                ))
            })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(XtaskError::UpstreamSvgFailed(format!(
            "upstream SVG render environment probe failed (exit={}): {stderr}",
            output.status.code().unwrap_or(-1)
        )));
    }

    let mut probe: UpstreamSvgRenderProbe =
        serde_json::from_slice(&output.stdout).map_err(|err| {
            XtaskError::UpstreamSvgFailed(format!(
                "failed to decode upstream SVG render environment probe output: {err}"
            ))
        })?;
    probe.tools_root = tools_root.to_path_buf();
    probe.selected_package_hashes = selected_hashes.clone();
    probe.verified_render_environment()?;
    let manifest_path = tools_root.join("package.json");
    let manifest = read_package_manifest(&manifest_path)?;
    let compiler_version = required_package_manifest_string(
        &manifest,
        &manifest_path,
        &["devDependencies", "esbuild"],
    )?;
    validate_upstream_svg_render_probe(
        probe,
        &installed_mermaid_version(tools_root)?,
        &compiler_version,
        &selected_hashes,
    )
}

#[derive(Debug)]
struct UpstreamSvgCheckOutput {
    path: PathBuf,
    cleaned: bool,
}

impl UpstreamSvgCheckOutput {
    fn path(&self) -> &Path {
        &self.path
    }

    fn cleanup(&mut self) -> Result<(), XtaskError> {
        match fs::remove_dir_all(&self.path) {
            Ok(()) => {
                self.cleaned = true;
                Ok(())
            }
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
                self.cleaned = true;
                Ok(())
            }
            Err(source) => Err(XtaskError::WriteFile {
                path: self.path.display().to_string(),
                source,
            }),
        }
    }

    fn finish<T>(mut self, result: Result<T, XtaskError>) -> Result<T, XtaskError> {
        let cleanup = self.cleanup();
        match (result, cleanup) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), Ok(())) => Err(error),
            (Ok(_), Err(cleanup)) => Err(cleanup),
            (Err(error), Err(cleanup)) => Err(XtaskError::UpstreamSvgFailed(format!(
                "{error}; failed to remove owned upstream SVG check corpus: {cleanup}"
            ))),
        }
    }
}

impl Drop for UpstreamSvgCheckOutput {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn create_upstream_svg_check_output_root(
    target_root: &Path,
) -> Result<UpstreamSvgCheckOutput, XtaskError> {
    let check_root = target_root.join("upstream-svgs-check");
    fs::create_dir_all(&check_root).map_err(|source| XtaskError::WriteFile {
        path: check_root.display().to_string(),
        source,
    })?;

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    for _ in 0..128 {
        let sequence = UPSTREAM_SVG_CHECK_RUN_COUNTER.fetch_add(1, Ordering::Relaxed);
        let output_root =
            check_root.join(format!("run-{}-{timestamp}-{sequence}", std::process::id()));
        match fs::create_dir(&output_root) {
            Ok(()) => {
                return Ok(UpstreamSvgCheckOutput {
                    path: output_root,
                    cleaned: false,
                });
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(XtaskError::WriteFile {
                    path: output_root.display().to_string(),
                    source,
                });
            }
        }
    }

    Err(XtaskError::UpstreamSvgFailed(format!(
        "failed to allocate a unique upstream SVG check output under {}",
        check_root.display()
    )))
}

fn unique_upstream_svg_temp_path(staging_dir: &Path, out_path: &Path) -> PathBuf {
    let sequence = UPSTREAM_SVG_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file_name = out_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("upstream.svg");
    staging_dir.join(format!(
        ".{file_name}.{}.{timestamp}.{sequence}.tmp.svg",
        std::process::id(),
    ))
}

fn upstream_svg_headless_security_level(level: SecurityLevel) -> &'static str {
    match level {
        SecurityLevel::Loose => "loose",
        // Mermaid's sandbox mode is a browser-owned iframe boundary. Headless SVG parity compares
        // the iframe body, whose sanitization semantics are the same as strict mode.
        SecurityLevel::Sandbox => "strict",
    }
}

fn upstream_svg_mermaid_config_value(
    pinned_config: &JsonValue,
    fixture_context: Option<&FixtureRenderContext>,
) -> JsonValue {
    let mut merged = merman::model::MermaidConfig::from_value(pinned_config.clone());
    if let Some(context) = fixture_context {
        merged.deep_merge(&serde_json::json!({
            "securityLevel": upstream_svg_headless_security_level(context.security_level()),
        }));
    }
    merged.as_value().clone()
}

#[derive(Debug)]
enum PreparedUpstreamSvgMermaidConfig {
    Pinned(PathBuf),
    Temporary(tempfile::NamedTempFile),
}

impl PreparedUpstreamSvgMermaidConfig {
    fn pinned(path: &Path) -> Self {
        Self::Pinned(path.to_path_buf())
    }

    fn temporary(file: tempfile::NamedTempFile) -> Self {
        Self::Temporary(file)
    }

    fn path(&self) -> &Path {
        match self {
            Self::Pinned(path) => path,
            Self::Temporary(file) => file.path(),
        }
    }

    fn cleanup(self) -> Result<(), String> {
        match self {
            Self::Pinned(_) => Ok(()),
            Self::Temporary(file) => {
                let path = file.path().to_path_buf();
                file.close().map_err(|err| {
                    format!(
                        "failed to clean temporary Mermaid config {}: {err}",
                        path.display()
                    )
                })
            }
        }
    }
}

fn prepare_upstream_svg_mermaid_config(
    pinned_config_path: &Path,
    pinned_config: &JsonValue,
    fixture_context: Option<&FixtureRenderContext>,
    staging_dir: &Path,
    out_path: &Path,
) -> Result<PreparedUpstreamSvgMermaidConfig, String> {
    if fixture_context.is_none() {
        return Ok(PreparedUpstreamSvgMermaidConfig::pinned(pinned_config_path));
    }

    let file_name = out_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("upstream.svg");
    let mut config_file = tempfile::Builder::new()
        .prefix(&format!(".{file_name}."))
        .suffix(".mermaid-config.json")
        .tempfile_in(staging_dir)
        .map_err(|err| {
            format!(
                "failed to create temporary Mermaid config under {}: {err}",
                staging_dir.display()
            )
        })?;
    let config = upstream_svg_mermaid_config_value(pinned_config, fixture_context);
    serde_json::to_writer_pretty(config_file.as_file_mut(), &config)
        .map_err(|err| format!("failed to serialize fixture Mermaid config: {err}"))?;
    config_file
        .as_file_mut()
        .write_all(b"\n")
        .map_err(|err| format!("failed to finish fixture Mermaid config: {err}"))?;
    config_file
        .as_file_mut()
        .flush()
        .map_err(|err| format!("failed to flush fixture Mermaid config: {err}"))?;
    Ok(PreparedUpstreamSvgMermaidConfig::temporary(config_file))
}

fn unique_upstream_svg_failure_report_path(staging_dir: &Path) -> PathBuf {
    unique_upstream_svg_temp_path(staging_dir, Path::new("_failures.txt")).with_extension("txt")
}

fn cleanup_upstream_svg_temp(temp_path: &Path) -> Result<(), String> {
    match fs::remove_file(temp_path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "failed to clean temporary upstream SVG {}: {err}",
            temp_path.display()
        )),
    }
}

#[derive(Debug)]
struct UpstreamSvgRenderFailure {
    message: String,
    cleanup_errors: Vec<String>,
}

fn upstream_svg_failure_with_cleanup(
    temp_path: &Path,
    message: String,
) -> UpstreamSvgRenderFailure {
    let mut cleanup_errors = Vec::new();
    if let Err(cleanup) = cleanup_upstream_svg_temp(temp_path) {
        cleanup_errors.push(cleanup);
    }
    UpstreamSvgRenderFailure {
        message,
        cleanup_errors,
    }
}

#[derive(Debug)]
struct PendingUpstreamSvg {
    temp_path: PathBuf,
    out_path: PathBuf,
}

#[derive(Debug)]
struct StagedUpstreamSvg {
    out_path: PathBuf,
    backup_path: Option<PathBuf>,
}

fn validate_upstream_svg_temp(temp_path: &Path) -> Result<(), String> {
    let bytes = fs::read(temp_path).map_err(|err| {
        format!(
            "upstream renderer did not produce temporary SVG {}: {err}",
            temp_path.display()
        )
    })?;
    if bytes.is_empty() {
        return Err(format!(
            "upstream renderer produced an empty temporary SVG {}",
            temp_path.display()
        ));
    }
    if !bytes.windows(b"<svg".len()).any(|window| window == b"<svg") {
        return Err(format!(
            "upstream renderer output is not an SVG document: {}",
            temp_path.display()
        ));
    }
    Ok(())
}

fn unique_upstream_svg_backup_path(out_path: &Path) -> PathBuf {
    let sequence = UPSTREAM_SVG_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = out_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("upstream.svg");
    out_path.with_file_name(format!(
        ".{file_name}.{}.{sequence}.backup",
        std::process::id()
    ))
}

fn cleanup_pending_upstream_svg_temps(pending: &[PendingUpstreamSvg]) -> Vec<String> {
    pending
        .iter()
        .filter_map(|entry| cleanup_upstream_svg_temp(&entry.temp_path).err())
        .collect()
}

fn rollback_upstream_svg_batch(
    staged: &[StagedUpstreamSvg],
    installed_replacements: &[PathBuf],
) -> Vec<String> {
    let mut errors = Vec::new();
    let mut retained_targets = BTreeSet::new();
    for out_path in installed_replacements.iter().rev() {
        match fs::remove_file(out_path) {
            Ok(()) => true,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
            Err(err) => {
                errors.push(format!(
                    "failed to remove promoted upstream SVG {} during rollback: {err}",
                    out_path.display()
                ));
                retained_targets.insert(out_path.clone());
                false
            }
        };
    }
    for entry in staged.iter().rev() {
        let Some(backup_path) = &entry.backup_path else {
            continue;
        };
        if retained_targets.contains(&entry.out_path) {
            continue;
        }
        if let Err(err) = fs::rename(backup_path, &entry.out_path) {
            errors.push(format!(
                "failed to restore upstream SVG {} from {}: {err}",
                entry.out_path.display(),
                backup_path.display()
            ));
        }
    }
    errors
}

fn with_batch_cleanup_errors(mut message: String, cleanup_errors: Vec<String>) -> String {
    if !cleanup_errors.is_empty() {
        message.push_str("; ");
        message.push_str(&cleanup_errors.join("; "));
    }
    message
}

fn batch_cleanup_error(message: String, cleanup_errors: Vec<String>) -> XtaskError {
    if cleanup_errors.is_empty() {
        XtaskError::UpstreamSvgFailed(message)
    } else {
        XtaskError::CleanupFailed {
            message,
            cleanup: cleanup_errors.join("; "),
        }
    }
}

fn promote_upstream_svg_batch<F>(
    pending: &[PendingUpstreamSvg],
    deletions: &[PathBuf],
    commit_metadata: F,
) -> Result<(), String>
where
    F: FnOnce() -> Result<(), String>,
{
    for entry in pending {
        if let Err(err) = validate_upstream_svg_temp(&entry.temp_path) {
            return Err(with_batch_cleanup_errors(
                err,
                cleanup_pending_upstream_svg_temps(pending),
            ));
        }
    }

    let mut targets = BTreeSet::new();
    for out_path in pending.iter().map(|entry| &entry.out_path).chain(deletions) {
        if !targets.insert(out_path.clone()) {
            return Err(with_batch_cleanup_errors(
                format!(
                    "duplicate upstream SVG transaction target {}",
                    out_path.display()
                ),
                cleanup_pending_upstream_svg_temps(pending),
            ));
        }
        if out_path.exists() && !out_path.is_file() {
            return Err(with_batch_cleanup_errors(
                format!(
                    "upstream SVG transaction target is not a file: {}",
                    out_path.display()
                ),
                cleanup_pending_upstream_svg_temps(pending),
            ));
        }
    }

    let mut staged = Vec::with_capacity(targets.len());
    for out_path in targets {
        let backup_path = if out_path.is_file() {
            let backup_path = unique_upstream_svg_backup_path(&out_path);
            if let Err(err) = fs::rename(&out_path, &backup_path) {
                let mut cleanup_errors = rollback_upstream_svg_batch(&staged, &[]);
                cleanup_errors.extend(cleanup_pending_upstream_svg_temps(pending));
                return Err(with_batch_cleanup_errors(
                    format!(
                        "failed to stage existing upstream SVG {}: {err}",
                        out_path.display()
                    ),
                    cleanup_errors,
                ));
            }
            Some(backup_path)
        } else {
            None
        };
        staged.push(StagedUpstreamSvg {
            out_path,
            backup_path,
        });
    }

    let mut installed_replacements = Vec::with_capacity(pending.len());
    for entry in pending {
        if let Err(err) = fs::rename(&entry.temp_path, &entry.out_path) {
            let mut cleanup_errors = rollback_upstream_svg_batch(&staged, &installed_replacements);
            cleanup_errors.extend(cleanup_pending_upstream_svg_temps(pending));
            return Err(with_batch_cleanup_errors(
                format!(
                    "failed to promote temporary upstream SVG {} to {}: {err}",
                    entry.temp_path.display(),
                    entry.out_path.display()
                ),
                cleanup_errors,
            ));
        }
        installed_replacements.push(entry.out_path.clone());
    }

    if let Err(err) = commit_metadata() {
        let mut cleanup_errors = rollback_upstream_svg_batch(&staged, &installed_replacements);
        cleanup_errors.extend(cleanup_pending_upstream_svg_temps(pending));
        return Err(with_batch_cleanup_errors(err, cleanup_errors));
    }

    for backup_path in staged.iter().filter_map(|entry| entry.backup_path.as_ref()) {
        if let Err(err) = fs::remove_file(backup_path) {
            eprintln!(
                "warning: failed to remove committed upstream SVG backup {}: {err}",
                backup_path.display()
            );
        }
    }
    Ok(())
}

#[cfg(test)]
fn validate_and_promote_upstream_svg_temp(temp_path: &Path, out_path: &Path) -> Result<(), String> {
    promote_upstream_svg_batch(
        &[PendingUpstreamSvg {
            temp_path: temp_path.to_path_buf(),
            out_path: out_path.to_path_buf(),
        }],
        &[],
        || Ok(()),
    )
}

fn parse_upstream_svg_jobs(raw: Option<&str>) -> Result<NonZeroUsize, XtaskError> {
    let Some(raw) = raw else {
        return Err(XtaskError::Usage);
    };
    raw.trim()
        .parse::<usize>()
        .ok()
        .and_then(NonZeroUsize::new)
        .ok_or_else(|| {
            XtaskError::UpstreamSvgFailed(
                "`--jobs` must be an integer greater than or equal to 1".to_string(),
            )
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GenUpstreamSvgsOptions {
    diagram: String,
    out_root: Option<PathBuf>,
    filter: Option<String>,
    install: bool,
    fixtures_root: Option<PathBuf>,
    jobs: NonZeroUsize,
    fresh_output: bool,
}

impl Default for GenUpstreamSvgsOptions {
    fn default() -> Self {
        Self {
            diagram: "er".to_string(),
            out_root: None,
            filter: None,
            install: false,
            fixtures_root: None,
            jobs: NonZeroUsize::MIN,
            fresh_output: false,
        }
    }
}

fn required_gen_upstream_svg_option_value<'a>(
    args: &'a [String],
    index: &mut usize,
) -> Result<&'a str, XtaskError> {
    *index += 1;
    let value = args
        .get(*index)
        .map(String::as_str)
        .ok_or(XtaskError::Usage)?;
    if value.trim().is_empty() || value.starts_with('-') {
        return Err(XtaskError::Usage);
    }
    Ok(value)
}

fn parse_gen_upstream_svgs_options(args: &[String]) -> Result<GenUpstreamSvgsOptions, XtaskError> {
    let mut options = GenUpstreamSvgsOptions::default();
    let mut index = 0usize;
    while index < args.len() {
        match args[index].as_str() {
            "--diagram" => {
                options.diagram = required_gen_upstream_svg_option_value(args, &mut index)?
                    .trim()
                    .to_string();
            }
            "--out" => {
                options.out_root = Some(PathBuf::from(
                    required_gen_upstream_svg_option_value(args, &mut index)?.trim(),
                ));
            }
            "--filter" => {
                options.filter =
                    Some(required_gen_upstream_svg_option_value(args, &mut index)?.to_string());
            }
            "--fixtures-root" => {
                options.fixtures_root = Some(PathBuf::from(
                    required_gen_upstream_svg_option_value(args, &mut index)?.trim(),
                ));
            }
            "--jobs" => {
                let raw = required_gen_upstream_svg_option_value(args, &mut index)?;
                options.jobs = parse_upstream_svg_jobs(Some(raw))?;
            }
            "--fresh-output" => options.fresh_output = true,
            "--install" => options.install = true,
            "--help" | "-h" => return Err(XtaskError::Usage),
            _ => return Err(XtaskError::Usage),
        }
        index += 1;
    }
    if options.out_root.is_none() && (options.fixtures_root.is_some() || options.fresh_output) {
        return Err(XtaskError::Usage);
    }
    Ok(options)
}

fn absolutize_workspace_path(workspace_root: &Path, path: PathBuf) -> Result<PathBuf, XtaskError> {
    #[cfg(windows)]
    if !path.is_absolute()
        && (path.has_root()
            || matches!(
                path.components().next(),
                Some(std::path::Component::Prefix(_))
            ))
    {
        return Err(XtaskError::UpstreamSvgFailed(format!(
            "upstream SVG path uses an unsupported non-absolute Windows root or drive prefix: {}",
            path.display()
        )));
    }
    let resolved = if path.is_absolute() {
        path
    } else {
        workspace_root.join(path)
    };
    if !resolved.is_absolute() {
        return Err(XtaskError::UpstreamSvgFailed(format!(
            "upstream SVG path did not resolve to an absolute workspace path: {}",
            resolved.display()
        )));
    }
    Ok(resolved)
}

fn upstream_svg_filter_matches(fixtures_dir: &Path, filter: &str) -> Vec<PathBuf> {
    crate::cmd::list_mmd_fixtures_in_dir(fixtures_dir, Some(filter), false)
}

fn validate_upstream_svg_filter_selection(
    fixtures_dir: &Path,
    filter: &str,
    expected: &[PathBuf],
) -> Result<(), XtaskError> {
    let actual = upstream_svg_filter_matches(fixtures_dir, filter);
    if actual == expected {
        return Ok(());
    }
    Err(XtaskError::UpstreamSvgFailed(format!(
        "upstream SVG fixture selection for filter {filter:?} changed while preparing {}; rerun generation",
        fixtures_dir.display()
    )))
}

fn select_upstream_svg_diagrams(
    diagram: &str,
    fixtures_root: &Path,
    filter: Option<&str>,
) -> Result<Vec<&'static str>, XtaskError> {
    let candidates = if diagram == "all" {
        UPSTREAM_SVG_DIAGRAMS.to_vec()
    } else {
        let target = UPSTREAM_SVG_DIAGRAMS
            .iter()
            .copied()
            .find(|candidate| *candidate == diagram)
            .ok_or_else(|| {
                XtaskError::UpstreamSvgFailed(format!(
                    "unsupported diagram for upstream svg export: {diagram} (supported: {})",
                    upstream_svg_supported_diagrams_message()
                ))
            })?;
        vec![target]
    };

    let Some(filter) = filter else {
        return Ok(candidates);
    };
    let selected = candidates
        .into_iter()
        .filter(|candidate| {
            !upstream_svg_filter_matches(&fixtures_root.join(*candidate), filter).is_empty()
        })
        .collect::<Vec<_>>();
    if !selected.is_empty() {
        return Ok(selected);
    }

    let location = if diagram == "all" {
        fixtures_root.to_path_buf()
    } else {
        fixtures_root.join(diagram)
    };
    Err(XtaskError::UpstreamSvgFailed(format!(
        "no .mmd fixtures matched filter {filter:?} under {}",
        location.display()
    )))
}

fn ensure_fresh_upstream_svg_output_is_empty(
    out_dir: &Path,
    fresh_output: bool,
) -> Result<(), XtaskError> {
    if !fresh_output {
        return Ok(());
    }
    let mut entries = fs::read_dir(out_dir).map_err(|source| XtaskError::ReadFile {
        path: out_dir.display().to_string(),
        source,
    })?;
    if entries
        .next()
        .transpose()
        .map_err(|source| XtaskError::ReadFile {
            path: out_dir.display().to_string(),
            source,
        })?
        .is_some()
    {
        return Err(XtaskError::UpstreamSvgFailed(format!(
            "refusing fresh upstream SVG generation into non-empty directory {}",
            out_dir.display()
        )));
    }
    Ok(())
}

#[derive(Debug)]
enum UpstreamSvgFamilyLockGuard<'a> {
    Borrowed(&'a crate::cmd::UpstreamSvgFamilyLock),
    Owned(crate::cmd::UpstreamSvgFamilyLock),
}

impl UpstreamSvgFamilyLockGuard<'_> {
    fn validate_target(&self, out_dir: &Path) -> Result<(), XtaskError> {
        match self {
            Self::Borrowed(lock) => lock.validate_target(out_dir),
            Self::Owned(lock) => lock.validate_target(out_dir),
        }
    }
}

fn use_or_acquire_upstream_svg_family_lock<'a>(
    out_dir: &Path,
    external_lock: Option<&'a crate::cmd::UpstreamSvgFamilyLock>,
) -> Result<UpstreamSvgFamilyLockGuard<'a>, XtaskError> {
    let guard = match external_lock {
        Some(lock) => UpstreamSvgFamilyLockGuard::Borrowed(lock),
        None => UpstreamSvgFamilyLockGuard::Owned(crate::cmd::acquire_upstream_svg_family_lock(
            out_dir,
        )?),
    };
    guard.validate_target(out_dir)?;
    Ok(guard)
}

fn validate_external_upstream_svg_family_lock(
    requested_diagram: &str,
    selected_diagrams: &[&str],
    out_root: &Path,
    family_lock: &crate::cmd::UpstreamSvgFamilyLock,
) -> Result<(), XtaskError> {
    if requested_diagram == "all" || selected_diagrams.len() != 1 {
        return Err(XtaskError::UpstreamSvgFailed(
            "generation under an existing upstream SVG family lock requires one explicit diagram"
                .to_string(),
        ));
    }
    family_lock.validate_target(&out_root.join(selected_diagrams[0]))
}

fn map_bounded_in_order<T, R, F>(items: &[T], jobs: NonZeroUsize, operation: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    let worker_count = jobs.get().min(items.len());
    if worker_count <= 1 {
        return items.iter().map(operation).collect();
    }

    let next_index = AtomicUsize::new(0);
    let (sender, receiver) = mpsc::channel();
    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let sender = sender.clone();
            let operation = &operation;
            let next_index = &next_index;
            scope.spawn(move || {
                loop {
                    let index = next_index.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(index) else {
                        break;
                    };
                    if sender.send((index, operation(item))).is_err() {
                        break;
                    }
                }
            });
        }
    });
    drop(sender);

    let mut indexed_results: Vec<_> = receiver.into_iter().collect();
    indexed_results.sort_unstable_by_key(|(index, _)| *index);
    debug_assert_eq!(indexed_results.len(), items.len());
    indexed_results
        .into_iter()
        .map(|(_, result)| result)
        .collect()
}

type PartitionedUpstreamSvgFixtures = (Vec<PathBuf>, Vec<(PathBuf, String)>);

fn partition_upstream_svg_fixtures(
    diagram: &str,
    fixture_files: impl IntoIterator<Item = PathBuf>,
) -> Result<PartitionedUpstreamSvgFixtures, XtaskError> {
    let mut renderable = Vec::new();
    let mut excluded = Vec::new();
    for path in fixture_files {
        if let Some(reason) = crate::cmd::upstream_svg_fixture_exclusion_reason(diagram, &path)? {
            excluded.push((path, reason));
        } else {
            renderable.push(path);
        }
    }
    renderable.sort();
    excluded.sort_by(|left, right| left.0.cmp(&right.0));
    Ok((renderable, excluded))
}

pub(crate) fn gen_upstream_svgs(args: Vec<String>) -> Result<(), XtaskError> {
    gen_upstream_svgs_impl(args, None, None)
}

#[cfg(feature = "render-parity")]
pub(crate) fn gen_upstream_svgs_with_transaction_locks(
    args: Vec<String>,
    family_lock: &crate::cmd::UpstreamSvgFamilyLock,
    toolchain_lock: &crate::cmd::UpstreamSvgToolchainLock,
) -> Result<(), XtaskError> {
    gen_upstream_svgs_impl(args, Some(family_lock), Some(toolchain_lock))
}

fn gen_upstream_svgs_impl(
    args: Vec<String>,
    external_family_lock: Option<&crate::cmd::UpstreamSvgFamilyLock>,
    external_toolchain_lock: Option<&crate::cmd::UpstreamSvgToolchainLock>,
) -> Result<(), XtaskError> {
    let GenUpstreamSvgsOptions {
        diagram,
        out_root: requested_out_root,
        filter: requested_filter,
        install,
        fixtures_root: requested_fixtures_root,
        jobs,
        fresh_output,
    } = parse_gen_upstream_svgs_options(&args)?;
    let workspace_root = crate::cmd::workspace_root();
    let fixtures_root = requested_fixtures_root
        .map(|path| absolutize_workspace_path(&workspace_root, path))
        .transpose()?
        .unwrap_or_else(crate::cmd::fixtures_root);
    let out_root = requested_out_root
        .map(|path| absolutize_workspace_path(&workspace_root, path))
        .transpose()?
        .unwrap_or_else(|| crate::cmd::fixtures_root().join("upstream-svgs"));
    let filter = requested_filter.as_deref();
    let selected_diagrams = select_upstream_svg_diagrams(&diagram, &fixtures_root, filter)?;
    if let Some(family_lock) = external_family_lock {
        validate_external_upstream_svg_family_lock(
            &diagram,
            &selected_diagrams,
            &out_root,
            family_lock,
        )?;
    }
    if diagram == "all"
        && let Some(filter) = filter
    {
        println!(
            "upstream SVG filter {filter:?} matched {} family/families for output {}: {}",
            selected_diagrams.len(),
            out_root.display(),
            selected_diagrams.join(", ")
        );
    }

    let tools_root = crate::cmd::mermaid_cli_root();
    let _owned_toolchain_lock = match external_toolchain_lock {
        Some(toolchain_lock) => {
            toolchain_lock.validate_target(&tools_root)?;
            None
        }
        None => Some(crate::cmd::acquire_upstream_svg_toolchain_lock(
            &tools_root,
        )?),
    };
    let node_modules = tools_root.join("node_modules");
    if install || !node_modules.exists() {
        let npm_cmd = if tools_root.join("package-lock.json").is_file() {
            "ci"
        } else {
            "install"
        };
        let mut cmd = if cfg!(windows) {
            let mut cmd = Command::new("cmd.exe");
            cmd.arg("/c").arg("npm").arg(npm_cmd);
            cmd
        } else {
            let mut cmd = Command::new("npm");
            cmd.arg(npm_cmd);
            cmd
        };
        // Browser installation is the separately reviewed action in the reference install policy.
        cmd.arg("--ignore-scripts");
        let status = cmd.current_dir(&tools_root).status().map_err(|err| {
            XtaskError::UpstreamSvgFailed(format!(
                "failed to run `npm {npm_cmd}` in {}: {err}",
                tools_root.display()
            ))
        })?;
        if !status.success() {
            return Err(XtaskError::UpstreamSvgFailed(format!(
                "npm {npm_cmd} failed in {}",
                tools_root.display()
            )));
        }
    }

    validate_mermaid_cli_install(&tools_root)?;
    let render_probe = probe_upstream_svg_render_environment(&tools_root)?;
    let pinned_mermaid_config_path = tools_root.join("mermaid-config.json");
    let pinned_mermaid_config = read_package_manifest(&pinned_mermaid_config_path)?;
    let fixture_render_contexts =
        crate::cmd::UpstreamSvgRenderContextSnapshot::capture(&fixtures_root)?;
    println!(
        "upstream SVG render environment: {}/{} (revision {}, locale {}, timezone {}), Puppeteer {}, font probe {}",
        render_probe.render_environment.browser.product,
        render_probe.render_environment.browser.version,
        render_probe.render_environment.browser.revision,
        render_probe.render_environment.browser.locale,
        render_probe.render_environment.browser.timezone,
        render_probe.render_environment.puppeteer.version,
        render_probe.render_environment.font_probe.sha256
    );

    struct UpstreamSvgGenerationContext<'a> {
        workspace_root: &'a Path,
        fixtures_root: &'a Path,
        out_root: &'a Path,
        render_probe: &'a UpstreamSvgRenderProbe,
        pinned_mermaid_config_path: &'a Path,
        pinned_mermaid_config: &'a JsonValue,
        fixture_render_contexts: &'a crate::cmd::UpstreamSvgRenderContextSnapshot,
        jobs: NonZeroUsize,
        fresh_output: bool,
        external_family_lock: Option<&'a crate::cmd::UpstreamSvgFamilyLock>,
    }

    fn run_one(
        context: &UpstreamSvgGenerationContext<'_>,
        diagram: &str,
        filter: Option<&str>,
    ) -> Result<(), XtaskError> {
        let workspace_root = context.workspace_root;
        let fixtures_root = context.fixtures_root;
        let out_root = context.out_root;
        let render_probe = context.render_probe;
        let pinned_mermaid_config_path = context.pinned_mermaid_config_path;
        let pinned_mermaid_config = context.pinned_mermaid_config;
        let fixture_render_contexts = context.fixture_render_contexts;
        let jobs = context.jobs;
        let fresh_output = context.fresh_output;
        let external_family_lock = context.external_family_lock;
        let fixtures_dir = fixtures_root.join(diagram);
        let out_dir = out_root.join(diagram);
        let requested_filter_matches = filter
            .map(|requested_filter| upstream_svg_filter_matches(&fixtures_dir, requested_filter));
        let requested_filter_match_count = requested_filter_matches.as_ref().map(Vec::len);
        if requested_filter_match_count == Some(0) {
            return Err(XtaskError::UpstreamSvgFailed(format!(
                "no .mmd fixtures matched filter {:?} under {}",
                filter.unwrap_or_default(),
                fixtures_dir.display()
            )));
        }
        let node_cwd = crate::cmd::mermaid_cli_root();
        let scripted_renderer = ensure_seeded_upstream_svg_renderer_script()?;
        let per_chart_timeout = Duration::from_secs(60);

        fs::create_dir_all(&out_dir).map_err(|source| XtaskError::WriteFile {
            path: out_dir.display().to_string(),
            source,
        })?;
        ensure_fresh_upstream_svg_output_is_empty(&out_dir, fresh_output)?;
        let requested_full_generation = filter.is_none();
        let initial_scope = match external_family_lock {
            Some(family_lock) => {
                family_lock.validate_target(&out_dir)?;
                crate::cmd::preflight_upstream_svg_provenance_write_under_family_lock(
                    &out_dir,
                    requested_full_generation,
                    fresh_output,
                    &render_probe.render_environment,
                )?
            }
            None => crate::cmd::preflight_upstream_svg_provenance_write(
                &out_dir,
                requested_full_generation,
                fresh_output,
                &render_probe.render_environment,
            )?,
        };
        let effective_filter = match initial_scope {
            crate::cmd::UpstreamSvgProvenanceWriteScope::Requested => filter,
            crate::cmd::UpstreamSvgProvenanceWriteScope::CompleteGenerationRequired => {
                let Some((requested_filter, match_count)) =
                    filter.zip(requested_filter_match_count)
                else {
                    return Err(XtaskError::UpstreamSvgFailed(format!(
                        "upstream SVG provenance requested an invalid complete-generation upgrade for {diagram}"
                    )));
                };
                println!(
                    "upstream SVG provenance for {diagram} is adopted-existing; filter {:?} matched {} fixture(s), upgrading to a complete family generation in {}",
                    requested_filter,
                    match_count,
                    out_dir.display()
                );
                None
            }
        };
        let full_generation = effective_filter.is_none();
        let staging_parent = out_root.join(".xtask-upstream-svg-staging");
        let mut fixture_snapshots = crate::cmd::capture_upstream_svg_fixture_selection(
            &staging_parent,
            diagram,
            &fixtures_dir,
            effective_filter,
        )?;
        if let Some((requested_filter, expected)) = filter.zip(requested_filter_matches.as_deref())
        {
            validate_upstream_svg_filter_selection(&fixtures_dir, requested_filter, expected)?;
        }
        let mmd_files = fixture_snapshots.renderable();
        let excluded_fixtures = fixture_snapshots.excluded();
        let excluded_count = excluded_fixtures.len();

        if mmd_files.is_empty() {
            if !excluded_fixtures.is_empty() {
                let family_lock =
                    use_or_acquire_upstream_svg_family_lock(&out_dir, external_family_lock)?;
                ensure_fresh_upstream_svg_output_is_empty(&out_dir, fresh_output)?;
                let final_scope =
                    crate::cmd::preflight_upstream_svg_provenance_write_under_family_lock(
                        &out_dir,
                        full_generation,
                        fresh_output,
                        &render_probe.render_environment,
                    )?;
                if final_scope != crate::cmd::UpstreamSvgProvenanceWriteScope::Requested {
                    return Err(XtaskError::UpstreamSvgFailed(format!(
                        "upstream SVG provenance changed while preparing {diagram}; rerun generation"
                    )));
                }
                fixture_snapshots.validate_live_selection_and_hashes()?;
                let deletion_svg_paths = crate::cmd::collect_upstream_svg_generation_deletions(
                    &out_dir,
                    fixture_snapshots.renderable(),
                    fixture_snapshots.excluded(),
                    full_generation,
                )?;
                let verified_environment = render_probe.verified_render_environment()?;
                let commit = || {
                    fixture_snapshots
                        .validate_live_selection_and_hashes()
                        .map_err(|err| err.to_string())?;
                    crate::cmd::write_upstream_svg_provenance(
                        crate::cmd::UpstreamSvgProvenanceWriteRequest {
                            diagram,
                            fixtures_dir: &fixtures_dir,
                            out_dir: &out_dir,
                            generated_fixtures: fixture_snapshots.renderable(),
                            excluded_fixtures: fixture_snapshots.excluded(),
                            full_generation,
                            fresh_output,
                            render_environment: verified_environment,
                            render_contexts: fixture_render_contexts,
                        },
                        || fixture_snapshots.validate_live_selection_and_hashes(),
                    )
                    .map_err(|err| err.to_string())
                };
                let promotion = promote_upstream_svg_batch(&[], &deletion_svg_paths, commit);
                drop(family_lock);
                let snapshot_cleanup = fixture_snapshots.cleanup();
                if let Err(message) = promotion {
                    return Err(match snapshot_cleanup {
                        Ok(()) => XtaskError::UpstreamSvgFailed(message),
                        Err(cleanup) => XtaskError::CleanupFailed { message, cleanup },
                    });
                }
                if let Err(cleanup) = snapshot_cleanup {
                    eprintln!("warning: {cleanup}");
                }
                println!(
                    "skipped {} upstream svg fixture(s) for {diagram}: known upstream render gap",
                    excluded_count
                );
                return Ok(());
            }
            return Err(XtaskError::UpstreamSvgFailed(format!(
                "no .mmd fixtures matched under {}",
                fixtures_dir.display()
            )));
        }

        let staging_dir = staging_parent.join(diagram);
        fs::create_dir_all(&staging_dir).map_err(|source| XtaskError::WriteFile {
            path: staging_dir.display().to_string(),
            source,
        })?;
        let failures_path = unique_upstream_svg_failure_report_path(&staging_dir);

        let render_results = map_bounded_in_order(mmd_files, jobs, |fixture| {
            let stem = fixture.stem();
            let mmd_path = fixture.live_path();
            let snapshot_path = fixture.snapshot_path();
            let out_path = out_dir.join(format!("{stem}.svg"));
            let temp_out_path = unique_upstream_svg_temp_path(&staging_dir, &out_path);
            let svg_id = crate::cmd::upstream_svg_id(stem);

            let fixture_context = match fixture_render_contexts
                .catalog()
                .context_for_fixture(mmd_path)
            {
                Ok(context) => context,
                Err(error) => {
                    return Err(upstream_svg_failure_with_cleanup(
                        &temp_out_path,
                        format!(
                            "failed to resolve fixture render context for {}: {error}",
                            mmd_path.display()
                        ),
                    ));
                }
            };
            let mermaid_config = match prepare_upstream_svg_mermaid_config(
                pinned_mermaid_config_path,
                pinned_mermaid_config,
                fixture_context,
                &staging_dir,
                &out_path,
            ) {
                Ok(config) => config,
                Err(error) => {
                    return Err(upstream_svg_failure_with_cleanup(&temp_out_path, error));
                }
            };

            let status = {
                use std::process::Stdio;

                // Use the standard Mermaid bundle directly. The CLI registers its own external
                // ELK plugin and supplies an explicit theme, overriding Mermaid 12 defaults.
                let output_abs = if temp_out_path.is_absolute() {
                    temp_out_path.clone()
                } else {
                    workspace_root.join(&temp_out_path)
                };

                let mut input_json = upstream_svg_render_input(
                    diagram,
                    snapshot_path,
                    &output_abs,
                    mermaid_config.path(),
                    &svg_id,
                    render_probe,
                );
                input_json["capture_parse_error_svg"] =
                    JsonValue::Bool(fixture_captures_parse_error_svg(diagram, stem));
                let input_json = input_json.to_string();

                let mut cmd = Command::new("node");
                cmd.arg(&scripted_renderer)
                    .current_dir(&node_cwd)
                    .env(
                        "PUPPETEER_EXECUTABLE_PATH",
                        &render_probe.browser_executable,
                    )
                    .env("PUPPETEER_BROWSER", "chrome")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::inherit());
                let mut child = match spawn_timeout_managed_child(&mut cmd) {
                    Ok(child) => child,
                    Err(err) => {
                        return Err(upstream_svg_failure_with_cleanup(
                            &temp_out_path,
                            format!(
                                "failed to spawn seeded upstream svg renderer for {}: {err}",
                                mmd_path.display()
                            ),
                        ));
                    }
                };
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(input_json.as_bytes());
                }
                wait_with_timeout(&mut child, per_chart_timeout)
            };

            let rendered = match status {
                Ok(status) if status.success() => validate_upstream_svg_temp(&temp_out_path)
                    .map(|()| PendingUpstreamSvg {
                        temp_path: temp_out_path.clone(),
                        out_path,
                    })
                    .map_err(|err| {
                        upstream_svg_failure_with_cleanup(
                            &temp_out_path,
                            format!(
                                "upstream SVG output validation failed for {}: {err}",
                                mmd_path.display()
                            ),
                        )
                    }),
                Ok(status) => Err(upstream_svg_failure_with_cleanup(
                    &temp_out_path,
                    format!(
                        "upstream SVG renderer failed for {} (exit={})",
                        mmd_path.display(),
                        status.code().unwrap_or(-1)
                    ),
                )),
                Err(err) => Err(upstream_svg_failure_with_cleanup(
                    &temp_out_path,
                    format!(
                        "upstream SVG renderer failed for {}: {err}",
                        mmd_path.display()
                    ),
                )),
            };
            match mermaid_config.cleanup() {
                Ok(()) => rendered,
                Err(cleanup) => match rendered {
                    Ok(_) => {
                        let mut failure =
                            upstream_svg_failure_with_cleanup(&temp_out_path, cleanup.clone());
                        failure.cleanup_errors.push(cleanup);
                        Err(failure)
                    }
                    Err(mut error) => {
                        error.cleanup_errors.push(cleanup);
                        Err(error)
                    }
                },
            }
        });

        let mut pending = Vec::with_capacity(render_results.len());
        let mut failures = Vec::new();
        let mut cleanup_errors = Vec::new();
        for result in render_results {
            match result {
                Ok(rendered) => pending.push(rendered),
                Err(failure) => {
                    failures.push(failure.message);
                    cleanup_errors.extend(failure.cleanup_errors);
                }
            }
        }
        if !failures.is_empty() {
            cleanup_errors.extend(cleanup_pending_upstream_svg_temps(&pending));
            let error = batch_cleanup_error(failures.join("\n"), cleanup_errors);
            let _ = fs::write(&failures_path, error.to_string());
            return Err(error);
        }

        let family_lock =
            match use_or_acquire_upstream_svg_family_lock(&out_dir, external_family_lock) {
                Ok(lock) => lock,
                Err(err) => {
                    let error = batch_cleanup_error(
                        err.to_string(),
                        cleanup_pending_upstream_svg_temps(&pending),
                    );
                    let _ = fs::write(&failures_path, error.to_string());
                    return Err(error);
                }
            };
        if let Err(err) = ensure_fresh_upstream_svg_output_is_empty(&out_dir, fresh_output) {
            return Err(batch_cleanup_error(
                err.to_string(),
                cleanup_pending_upstream_svg_temps(&pending),
            ));
        }
        let final_scope =
            match crate::cmd::preflight_upstream_svg_provenance_write_under_family_lock(
                &out_dir,
                full_generation,
                fresh_output,
                &render_probe.render_environment,
            ) {
                Ok(scope) => scope,
                Err(err) => {
                    let error = batch_cleanup_error(
                        err.to_string(),
                        cleanup_pending_upstream_svg_temps(&pending),
                    );
                    let _ = fs::write(&failures_path, error.to_string());
                    return Err(error);
                }
            };
        if final_scope != crate::cmd::UpstreamSvgProvenanceWriteScope::Requested {
            let error = batch_cleanup_error(
                format!(
                    "upstream SVG provenance changed while rendering {diagram}; rerun generation"
                ),
                cleanup_pending_upstream_svg_temps(&pending),
            );
            let _ = fs::write(&failures_path, error.to_string());
            return Err(error);
        }
        if let Err(err) = fixture_snapshots.validate_live_selection_and_hashes() {
            let error = batch_cleanup_error(
                err.to_string(),
                cleanup_pending_upstream_svg_temps(&pending),
            );
            let _ = fs::write(&failures_path, error.to_string());
            return Err(error);
        }
        let deletion_svg_paths = match crate::cmd::collect_upstream_svg_generation_deletions(
            &out_dir,
            fixture_snapshots.renderable(),
            fixture_snapshots.excluded(),
            full_generation,
        ) {
            Ok(paths) => paths,
            Err(err) => {
                let error = batch_cleanup_error(
                    err.to_string(),
                    cleanup_pending_upstream_svg_temps(&pending),
                );
                let _ = fs::write(&failures_path, error.to_string());
                return Err(error);
            }
        };
        let verified_environment = match render_probe.verified_render_environment() {
            Ok(environment) => environment,
            Err(err) => {
                let error = batch_cleanup_error(
                    err.to_string(),
                    cleanup_pending_upstream_svg_temps(&pending),
                );
                let _ = fs::write(&failures_path, error.to_string());
                return Err(error);
            }
        };

        let commit = || {
            fixture_snapshots
                .validate_live_selection_and_hashes()
                .map_err(|err| err.to_string())?;
            crate::cmd::write_upstream_svg_provenance(
                crate::cmd::UpstreamSvgProvenanceWriteRequest {
                    diagram,
                    fixtures_dir: &fixtures_dir,
                    out_dir: &out_dir,
                    generated_fixtures: fixture_snapshots.renderable(),
                    excluded_fixtures: fixture_snapshots.excluded(),
                    full_generation,
                    fresh_output,
                    render_environment: verified_environment,
                    render_contexts: fixture_render_contexts,
                },
                || fixture_snapshots.validate_live_selection_and_hashes(),
            )
            .map_err(|err| err.to_string())
        };
        let promotion = promote_upstream_svg_batch(&pending, &deletion_svg_paths, commit);
        drop(family_lock);
        let snapshot_cleanup = fixture_snapshots.cleanup();
        match promotion {
            Ok(()) => {
                if let Err(cleanup) = snapshot_cleanup {
                    eprintln!("warning: {cleanup}");
                }
                Ok(())
            }
            Err(message) => {
                let error = match snapshot_cleanup {
                    Ok(()) => XtaskError::UpstreamSvgFailed(message),
                    Err(cleanup) => XtaskError::CleanupFailed { message, cleanup },
                };
                let _ = fs::write(&failures_path, error.to_string());
                Err(error)
            }
        }
    }

    let generation_context = UpstreamSvgGenerationContext {
        workspace_root: &workspace_root,
        fixtures_root: &fixtures_root,
        out_root: &out_root,
        render_probe: &render_probe,
        pinned_mermaid_config_path: &pinned_mermaid_config_path,
        pinned_mermaid_config: &pinned_mermaid_config,
        fixture_render_contexts: &fixture_render_contexts,
        jobs,
        fresh_output,
        external_family_lock,
    };

    if diagram != "all" {
        let selected_diagram = selected_diagrams.first().copied().ok_or_else(|| {
            XtaskError::UpstreamSvgFailed(format!(
                "no upstream SVG diagram remained selected for {diagram}"
            ))
        })?;
        return run_one(&generation_context, selected_diagram, filter);
    }

    let mut failures = Vec::new();
    for diagram in selected_diagrams {
        if let Err(err) = run_one(&generation_context, diagram, filter) {
            failures.push(format!("{diagram}: {err}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(XtaskError::UpstreamSvgFailed(failures.join("\n")))
    }
}

const REQUIREMENT_FONT_PRECEDENCE_FIXTURE: &str = "stress_requirement_font_size_precedence_001";

fn upstream_svg_check_dom_mode(
    diagram: &str,
    fixture: &str,
    check_dom: bool,
    requested_mode: svgdom::DomMode,
) -> Option<svgdom::DomMode> {
    if diagram == "requirement" && fixture == REQUIREMENT_FONT_PRECEDENCE_FIXTURE {
        return Some(svgdom::DomMode::Strict);
    }
    if check_dom {
        return Some(requested_mode);
    }
    if matches!(
        diagram,
        "state"
            | "gitgraph"
            | "gantt"
            | "er"
            | "class"
            | "requirement"
            | "block"
            | "mindmap"
            | "architecture"
    ) {
        return Some(svgdom::DomMode::Structure);
    }
    None
}

pub(crate) fn check_upstream_svgs(args: Vec<String>) -> Result<(), XtaskError> {
    let mut diagram: String = "er".to_string();
    let mut filter: Option<String> = None;
    let mut install: bool = false;
    let mut check_dom: bool = false;
    let mut dom_decimals: u32 = 3;
    let mut dom_mode = svgdom::DomMode::Strict;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--diagram" => {
                i += 1;
                diagram = args.get(i).ok_or(XtaskError::Usage)?.trim().to_string();
            }
            "--filter" => {
                i += 1;
                filter = args.get(i).map(|s| s.to_string());
            }
            "--install" => install = true,
            "--check-dom" => check_dom = true,
            "--dom-decimals" => {
                i += 1;
                dom_decimals = args.get(i).and_then(|s| s.parse::<u32>().ok()).unwrap_or(3);
            }
            "--dom-mode" => {
                i += 1;
                dom_mode = args
                    .get(i)
                    .ok_or(XtaskError::Usage)?
                    .parse::<svgdom::DomMode>()
                    .map_err(|_| XtaskError::Usage)?;
            }
            "--help" | "-h" => return Err(XtaskError::Usage),
            _ => return Err(XtaskError::Usage),
        }
        i += 1;
    }

    let fixtures_root = crate::cmd::fixtures_root();
    let selected_diagrams =
        select_upstream_svg_diagrams(&diagram, &fixtures_root, filter.as_deref())?;
    let baseline_root = fixtures_root.join("upstream-svgs");
    let output = create_upstream_svg_check_output_root(&crate::cmd::target_root())?;
    let result = (|| {
        let out_root = output.path();

        let mut gen_args: Vec<String> = vec![
            "--diagram".to_string(),
            diagram.clone(),
            "--out".to_string(),
            out_root.to_string_lossy().to_string(),
            "--fresh-output".to_string(),
        ];
        if let Some(f) = &filter {
            gen_args.push("--filter".to_string());
            gen_args.push(f.clone());
        }
        if install {
            gen_args.push("--install".to_string());
        }

        gen_upstream_svgs(gen_args)?;
        let current_selection =
            select_upstream_svg_diagrams(&diagram, &fixtures_root, filter.as_deref())?;
        if current_selection != selected_diagrams {
            return Err(XtaskError::UpstreamSvgFailed(
                "upstream SVG family selection changed while running the fresh baseline check"
                    .to_string(),
            ));
        }

        struct UpstreamSvgCheck<'a> {
            baseline_root: &'a Path,
            out_root: &'a Path,
            diagram: &'a str,
            filter: Option<&'a str>,
            check_dom: bool,
            dom_mode: svgdom::DomMode,
            dom_decimals: u32,
        }

        fn check_one(ctx: UpstreamSvgCheck<'_>) -> Result<(), XtaskError> {
            let UpstreamSvgCheck {
                baseline_root,
                out_root,
                diagram,
                filter,
                check_dom,
                dom_mode,
                dom_decimals,
            } = ctx;
            let fixtures_dir = crate::cmd::fixtures_root().join(diagram);
            let baseline_dir = baseline_root.join(diagram);
            let out_dir = out_root.join(diagram);
            let _baseline_family_lock =
                crate::cmd::acquire_upstream_svg_family_lock(&baseline_dir)?;
            let provenance = crate::cmd::load_upstream_svg_provenance(
                diagram,
                &fixtures_dir,
                &baseline_dir,
                filter.is_none(),
            )?;
            let generated_provenance = crate::cmd::load_upstream_svg_provenance(
                diagram,
                &fixtures_dir,
                &out_dir,
                filter.is_none(),
            )?;
            provenance.require_same_generated_environment(&generated_provenance)?;

            let fixture_files = crate::cmd::list_mmd_fixtures_in_dir(&fixtures_dir, filter, false);
            let (mmd_files, excluded_fixtures) =
                partition_upstream_svg_fixtures(diagram, fixture_files)?;
            let mut mismatches: Vec<String> = Vec::new();
            for (fixture_path, reason) in &excluded_fixtures {
                let Some(stem) = fixture_path.file_stem().and_then(|stem| stem.to_str()) else {
                    mismatches.push(format!(
                        "invalid fixture filename {}",
                        fixture_path.display()
                    ));
                    continue;
                };
                let baseline_path = baseline_dir.join(format!("{stem}.svg"));
                let generated_path = out_dir.join(format!("{stem}.svg"));
                if let Err(err) =
                    provenance.validate_excluded_fixture(fixture_path, reason, &baseline_path)
                {
                    mismatches.push(err);
                }
                if let Err(err) = generated_provenance.validate_excluded_fixture(
                    fixture_path,
                    reason,
                    &generated_path,
                ) {
                    mismatches.push(err);
                }
            }

            if mmd_files.is_empty() {
                if !excluded_fixtures.is_empty() {
                    println!(
                        "skipped {} upstream svg check fixture(s) for {diagram}: excluded by baseline policy",
                        excluded_fixtures.len()
                    );
                    return if mismatches.is_empty() {
                        Ok(())
                    } else {
                        Err(XtaskError::UpstreamSvgFailed(mismatches.join("\n")))
                    };
                }
                return Err(XtaskError::UpstreamSvgFailed(format!(
                    "no .mmd fixtures matched under {}",
                    fixtures_dir.display()
                )));
            }

            for mmd_path in mmd_files {
                let Some(stem) = mmd_path.file_stem().and_then(|s| s.to_str()) else {
                    mismatches.push(format!("invalid fixture filename {}", mmd_path.display()));
                    continue;
                };

                let baseline_path = baseline_dir.join(format!("{stem}.svg"));
                let out_path = out_dir.join(format!("{stem}.svg"));

                if let Err(err) = provenance.validate_fixture(&mmd_path, &baseline_path) {
                    mismatches.push(err);
                    continue;
                }

                let baseline_svg = match fs::read_to_string(&baseline_path) {
                    Ok(v) => v,
                    Err(err) => {
                        mismatches.push(format!(
                            "missing baseline svg: {} ({err})",
                            baseline_path.display()
                        ));
                        continue;
                    }
                };
                let out_svg = match fs::read_to_string(&out_path) {
                    Ok(v) => v,
                    Err(err) => {
                        mismatches.push(format!(
                            "missing generated svg: {} ({err})",
                            out_path.display()
                        ));
                        continue;
                    }
                };

                if let Some(mode) = upstream_svg_check_dom_mode(diagram, stem, check_dom, dom_mode)
                {
                    let a = match svgdom::dom_signature(&baseline_svg, mode, dom_decimals) {
                        Ok(v) => v,
                        Err(err) => {
                            mismatches.push(format!(
                                "{diagram}/{stem}: baseline dom parse failed: {err}"
                            ));
                            continue;
                        }
                    };
                    let b = match svgdom::dom_signature(&out_svg, mode, dom_decimals) {
                        Ok(v) => v,
                        Err(err) => {
                            mismatches.push(format!(
                                "{diagram}/{stem}: generated dom parse failed: {err}"
                            ));
                            continue;
                        }
                    };
                    if a != b {
                        mismatches.push(format!("{diagram}/{stem}: dom differs from baseline"));
                    }
                } else if baseline_svg != out_svg {
                    mismatches.push(format!("{diagram}/{stem}: output differs from baseline"));
                }
            }

            if mismatches.is_empty() {
                Ok(())
            } else {
                Err(XtaskError::UpstreamSvgFailed(mismatches.join("\n")))
            }
        }

        let filter = filter.as_deref();
        let mut failures: Vec<String> = Vec::new();
        for target in selected_diagrams {
            if let Err(err) = check_one(UpstreamSvgCheck {
                baseline_root: &baseline_root,
                out_root,
                diagram: target,
                filter,
                check_dom,
                dom_mode,
                dom_decimals,
            }) {
                failures.push(format!("{target}: {err}"));
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(XtaskError::UpstreamSvgFailed(failures.join("\n")))
        }
    })();
    output.finish(result)
}

fn ensure_upstream_svg_render_environment_probe_script() -> Result<PathBuf, XtaskError> {
    const JS: &str = r#"
const crypto = require('crypto');
const fs = require('fs');
const os = require('os');
const path = require('path');
const url = require('url');
const { createRequire } = require('module');

const requireFromCwd = createRequire(path.join(process.cwd(), 'package.json'));
const puppeteer = requireFromCwd('puppeteer');
function findPackageRoot(entryPath, expectedName) {
  let current = path.dirname(entryPath);
  while (true) {
    const packagePath = path.join(current, 'package.json');
    if (fs.existsSync(packagePath)) {
      const manifest = JSON.parse(fs.readFileSync(packagePath, 'utf8'));
      if (manifest.name === expectedName) return current;
    }
    const parent = path.dirname(current);
    if (parent === current) {
      throw new Error(`unable to locate ${expectedName} package root from ${entryPath}`);
    }
    current = parent;
  }
}
function packageTreeSha256(root) {
  const entries = [];
  function visit(directory) {
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      const fullPath = path.join(directory, entry.name);
      if (entry.isDirectory()) {
        if (entry.name === 'node_modules') continue;
        visit(fullPath);
      } else if (entry.isFile()) {
        entries.push({
          fullPath,
          relativePath: path.relative(root, fullPath).split(path.sep).join('/'),
        });
      } else {
        throw new Error(`unsupported filesystem entry in runtime package: ${fullPath}`);
      }
    }
  }
  visit(root);
  entries.sort((left, right) =>
    left.relativePath < right.relativePath ? -1 : left.relativePath > right.relativePath ? 1 : 0
  );
  const hash = crypto.createHash('sha256');
  for (const entry of entries) {
    hash.update(entry.relativePath, 'utf8');
    hash.update(Buffer.from([0]));
    hash.update(fs.readFileSync(entry.fullPath));
    hash.update(Buffer.from([0]));
  }
  return hash.digest('hex');
}
const mermaidCliEntryPath = requireFromCwd.resolve('@mermaid-js/mermaid-cli');
const mermaidCliRoot = findPackageRoot(mermaidCliEntryPath, '@mermaid-js/mermaid-cli');
const requireFromMermaidCli = createRequire(path.join(mermaidCliRoot, 'src', 'cli.js'));
const mermaidPackagePath = requireFromMermaidCli.resolve('mermaid/package.json');
const mermaidRoot = path.dirname(mermaidPackagePath);
const mermaidHtmlPath = path.join(mermaidCliRoot, 'dist', 'index.html');
const dompurifyRoot = findPackageRoot(requireFromCwd.resolve('dompurify'), 'dompurify');
const compilerRoot = findPackageRoot(requireFromCwd.resolve('esbuild'), 'esbuild');
const puppeteerRoot = findPackageRoot(requireFromCwd.resolve('puppeteer'), 'puppeteer');
const puppeteerPackagePath = path.join(puppeteerRoot, 'package.json');
const FONT_PROBE_REVISION = 'mermaid-font-probe-v1';

function normalizeVersionText(value, runtime) {
  const match = String(value || '').trim().match(/^v(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)$/);
  if (!match) {
    throw new Error(`${runtime} info showInfo returned an invalid version: ${JSON.stringify(value)}`);
  }
  return match[1];
}

async function probeOwnedRuntime(browser, runtimeSource) {
  const page = await browser.newPage();
  try {
    await page.goto(url.pathToFileURL(mermaidHtmlPath).href);
    await page.addScriptTag({ content: runtimeSource });
    const observed = await page.evaluate(async () => {
      const runtime = globalThis.mermanReferenceRuntime;
      if (!runtime?.mermaid || !runtime?.sanitizer) {
        throw new Error('owned Mermaid runtime is unavailable');
      }
      const { mermaid, sanitizer } = runtime;
      await mermaid.registerExternalDiagrams(runtime.externalDiagrams);
      mermaid.registerLayoutLoaders(runtime.externalLayouts);
      mermaid.initialize({ startOnLoad: false, securityLevel: 'strict' });
      const container = document.getElementById('container') || document.body;
      const info = await mermaid.render('merman-owned-version-probe', 'info showInfo', container);
      const infoDocument = new DOMParser().parseFromString(info.svg, 'image/svg+xml');
      const version = infoDocument.querySelector('text.version')?.textContent;
      let sanitizerCalls = 0;
      const originalSanitize = sanitizer.sanitize;
      sanitizer.sanitize = function (...args) {
        sanitizerCalls += 1;
        return Reflect.apply(originalSanitize, this, args);
      };
      let sanitized;
      try {
        sanitized = await mermaid.render(
          'merman-owned-sanitizer-probe',
          `flowchart TD\n A["<b onclick='mermanUnsafe()'>safe</b>"]`,
          container,
        );
      } finally {
        sanitizer.sanitize = originalSanitize;
      }
      const documentNode = new DOMParser().parseFromString(sanitized.svg, 'image/svg+xml');
      const removedEvent = !documentNode.querySelector('[onclick]')
        && documentNode.documentElement.textContent.includes('safe');
      if (sanitizerCalls === 0 || !removedEvent) {
        throw new Error('selected DOMPurify did not sanitize Mermaid HTML-label output');
      }
      return {
        mermaid_version: version,
        dompurify_version: sanitizer.version,
        sanitizer_probe_calls: sanitizerCalls,
        sanitizer_probe_removed_event: removedEvent,
      };
    });
    return { ...observed, mermaid_version: normalizeVersionText(observed.mermaid_version, 'owned') };
  } finally {
    await page.close();
  }
}

async function fingerprintFonts(browser) {
  const page = await browser.newPage();
  try {
    await page.setViewport({ width: 800, height: 600, deviceScaleFactor: 1 });
    await page.goto(url.pathToFileURL(mermaidHtmlPath).href);
    const payload = await page.evaluate(async () => {
      const finiteMetric = (value) =>
        Number.isFinite(value) ? Number(value).toFixed(6) : null;
      if (document.fonts && document.fonts.ready) {
        await document.fonts.ready;
      }

      const samples = [
        ['latin', 'Merman AVWxyz 0123456789 -> — ()[]{}'],
        ['cjk', '汉字測試かなカナ한글'],
        ['complex', 'العربية हिन्दी 😀🧭'],
      ];
      const fontFamilies = [
        '"trebuchet ms", verdana, arial, sans-serif',
        '"Courier New", courier, monospace',
        'serif',
        'sans-serif',
        'monospace',
      ];
      const svgNamespace = 'http://www.w3.org/2000/svg';
      const svg = document.createElementNS(svgNamespace, 'svg');
      svg.setAttribute('width', '2000');
      svg.setAttribute('height', '200');
      svg.style.position = 'absolute';
      svg.style.left = '-10000px';
      svg.style.top = '0';
      document.body.appendChild(svg);

      const canvas = document.createElement('canvas');
      const context = canvas.getContext('2d');
      if (!context) {
        throw new Error('2D canvas context is unavailable');
      }

      const measurements = [];
      for (const fontFamily of fontFamilies) {
        for (const [sampleId, sampleText] of samples) {
          const textNode = document.createElementNS(svgNamespace, 'text');
          textNode.setAttribute('font-family', fontFamily);
          textNode.setAttribute('font-size', '16px');
          textNode.setAttribute('font-weight', '400');
          textNode.textContent = sampleText;
          svg.appendChild(textNode);

          const bbox = textNode.getBBox();
          const clientRect = textNode.getBoundingClientRect();
          const computedLength = textNode.getComputedTextLength();
          context.font = `normal 400 16px ${fontFamily}`;
          const canvasMetrics = context.measureText(sampleText);
          measurements.push({
            font_family: fontFamily,
            sample_id: sampleId,
            svg_bbox: {
              x: finiteMetric(bbox.x),
              y: finiteMetric(bbox.y),
              width: finiteMetric(bbox.width),
              height: finiteMetric(bbox.height),
            },
            svg_client_rect: {
              width: finiteMetric(clientRect.width),
              height: finiteMetric(clientRect.height),
            },
            svg_computed_text_length: finiteMetric(computedLength),
            canvas: {
              width: finiteMetric(canvasMetrics.width),
              actual_bounding_box_ascent: finiteMetric(canvasMetrics.actualBoundingBoxAscent),
              actual_bounding_box_descent: finiteMetric(canvasMetrics.actualBoundingBoxDescent),
              actual_bounding_box_left: finiteMetric(canvasMetrics.actualBoundingBoxLeft),
              actual_bounding_box_right: finiteMetric(canvasMetrics.actualBoundingBoxRight),
            },
          });
          textNode.remove();
        }
      }
      svg.remove();

      return {
        viewport: { width: 800, height: 600, device_scale_factor: 1 },
        measurements,
      };
    });

    return crypto.createHash('sha256').update(JSON.stringify(payload)).digest('hex');
  } finally {
    await page.close();
  }
}

async function resolveBrowserLocaleAndTimezone(browser) {
  const page = await browser.newPage();
  try {
    const { locale, timeZone: timezone } = await page.evaluate(() =>
      Intl.DateTimeFormat().resolvedOptions()
    );
    if (typeof locale !== 'string' || locale.trim().length === 0) {
      throw new Error(`browser returned an invalid resolved locale: ${JSON.stringify(locale)}`);
    }
    if (typeof timezone !== 'string' || timezone.trim().length === 0) {
      throw new Error(`browser returned an invalid resolved timezone: ${JSON.stringify(timezone)}`);
    }
    return { locale, timezone };
  } finally {
    await page.close();
  }
}

(async () => {
  let browser;
  try {
    const { prepareReferenceRuntime } = await import(
      url.pathToFileURL(path.join(process.cwd(), 'reference-runtime.mjs')).href
    );
    const artifact = await prepareReferenceRuntime(process.cwd());
    const runtimeBytes = fs.readFileSync(artifact.artifact_path);
    const runtimeSha256 = crypto.createHash('sha256').update(runtimeBytes).digest('hex');
    if (runtimeSha256 !== artifact.artifact_sha256) {
      throw new Error('owned runtime changed before the render-environment probe');
    }
    const runtimeSource = runtimeBytes.toString('utf8');
    browser = await puppeteer.launch({
      browser: 'chrome',
      headless: 'shell',
      detached: false,
      args: ['--no-sandbox', '--disable-setuid-sandbox', '--allow-file-access-from-files'],
    });
    const browserProcess = browser.process();
    if (!browserProcess || !browserProcess.spawnfile) {
      throw new Error('Puppeteer did not expose the launched browser executable');
    }
    const browserExecutable = fs.realpathSync.native(browserProcess.spawnfile);

    const session = await browser.target().createCDPSession();
    const browserVersion = await session.send('Browser.getVersion');
    await session.detach();
    const separator = String(browserVersion.product || '').indexOf('/');
    if (separator <= 0) {
      throw new Error(`CDP returned an invalid browser product: ${JSON.stringify(browserVersion.product)}`);
    }
    const { locale, timezone } = await resolveBrowserLocaleAndTimezone(browser);

    const observed = await probeOwnedRuntime(browser, runtimeSource);
    const output = {
      render_environment: {
        browser: {
          product: browserVersion.product.slice(0, separator),
          version: browserVersion.product.slice(separator + 1),
          revision: String(browserVersion.revision || ''),
          locale,
          timezone,
        },
        puppeteer: {
          version: JSON.parse(fs.readFileSync(puppeteerPackagePath, 'utf8')).version,
        },
        operating_system: {
          platform: os.platform(),
          arch: os.arch(),
          release: os.release(),
        },
        mermaid_runtime: {
          mermaid_version: observed.mermaid_version,
          dompurify_version: observed.dompurify_version,
          compiler_version: artifact.compiler_version,
          artifact_sha256: runtimeSha256,
          dompurify_package_sha256: packageTreeSha256(dompurifyRoot),
          compiler_package_sha256: packageTreeSha256(compilerRoot),
          mermaid_package_sha256: packageTreeSha256(mermaidRoot),
          mermaid_cli_package_sha256: packageTreeSha256(mermaidCliRoot),
        },
        font_probe: {
          revision: FONT_PROBE_REVISION,
          sha256: await fingerprintFonts(browser),
        },
      },
      browser_executable: browserExecutable,
      runtime_artifact_path: artifact.artifact_path,
      sanitizer_probe_calls: observed.sanitizer_probe_calls,
      sanitizer_probe_removed_event: observed.sanitizer_probe_removed_event,
      runtime_package_roots: {
        mermaid: mermaidRoot,
        mermaid_cli: mermaidCliRoot,
        dompurify: dompurifyRoot,
        compiler: compilerRoot,
      },
    };
    process.stdout.write(JSON.stringify(output));
  } finally {
    if (browser) {
      await browser.close();
    }
  }
})().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
"#;

    ensure_content_addressed_js_script(
        &crate::cmd::target_root().join("xtask-js"),
        "probe-upstream-svg-render-environment",
        JS,
    )
}

pub(crate) fn ensure_seeded_upstream_svg_renderer_script() -> Result<PathBuf, XtaskError> {
    const JS: &str = r#"
const fs = require('fs');
const crypto = require('crypto');
const path = require('path');
const url = require('url');
const { createRequire } = require('module');
const requireFromCwd = createRequire(path.join(process.cwd(), 'package.json'));
const puppeteer = requireFromCwd('puppeteer');
function findPackageRoot(entryPath, expectedName) {
  let current = path.dirname(entryPath);
  while (true) {
    const packagePath = path.join(current, 'package.json');
    if (fs.existsSync(packagePath)) {
      const manifest = JSON.parse(fs.readFileSync(packagePath, 'utf8'));
      if (manifest.name === expectedName) return current;
    }
    const parent = path.dirname(current);
    if (parent === current) {
      throw new Error(`unable to locate ${expectedName} package root from ${entryPath}`);
    }
    current = parent;
  }
}
const mermaidCliEntryPath = requireFromCwd.resolve('@mermaid-js/mermaid-cli');
const mermaidCliRoot = findPackageRoot(mermaidCliEntryPath, '@mermaid-js/mermaid-cli');

const input = JSON.parse(fs.readFileSync(0, 'utf8'));
const inputPath = String(input.input_path || '');
const outputPath = String(input.output_path || '');
const configPath = String(input.config_path || '');
const svgId = String(input.svg_id || 'diagram');
const seedStr = String((input.seed ?? 1));
const fixedWallClockMs = Number(input.fixed_wall_clock_ms);
const pageViewportWidth = Number(input.page_viewport_width || 800);
const containerWidth = Number(input.container_width || pageViewportWidth);
const height = Number(input.height || 600);
const backgroundColor = input.background_color === undefined
  ? 'white'
  : String(input.background_color);
const browserExecutable = String(input.browser_executable || '');
const runtimeArtifactPath = String(input.runtime_artifact_path || '');
const runtimeArtifactSha256 = String(input.runtime_artifact_sha256 || '');
const captureParseErrorSvg = input.capture_parse_error_svg === true;
const debug = process.env.MERMAN_SEEDED_UPSTREAM_SVG_DEBUG === '1';

if (!inputPath || !outputPath || !configPath || !browserExecutable || !runtimeArtifactPath
    || !/^[a-f0-9]{64}$/.test(runtimeArtifactSha256)) {
  console.error('missing required input/output/config/browser/runtime artifact identity');
  process.exit(2);
}

const mermaidHtmlPath = path.join(mermaidCliRoot, 'dist', 'index.html');
const runtimeBytes = fs.readFileSync(runtimeArtifactPath);
if (crypto.createHash('sha256').update(runtimeBytes).digest('hex') !== runtimeArtifactSha256) {
  throw new Error('owned runtime changed after the render-environment probe');
}
const runtimeSource = runtimeBytes.toString('utf8');

(async () => {
  const code = fs.readFileSync(inputPath, 'utf8');
  const cfg = JSON.parse(fs.readFileSync(configPath, 'utf8'));

  const launchOpts = {
    browser: 'chrome',
    executablePath: browserExecutable,
    headless: 'shell',
    detached: false,
    args: ['--no-sandbox', '--disable-setuid-sandbox', '--allow-file-access-from-files'],
  };
  const browser = await puppeteer.launch(launchOpts);
  const page = await browser.newPage();
  if (process.env.MERMAN_SEEDED_UPSTREAM_SVG_DEBUG === '1') {
    page.on('console', (msg) => {
      if (!msg || typeof msg.type !== 'function') return;
      const ty = msg.type();
      if (ty === 'error' || ty === 'warning') {
        console.error(`[browser:console.${ty}] ${msg.text()}`);
      }
    });
    page.on('pageerror', (err) => {
      console.error(`[browser:pageerror] ${err && err.stack ? err.stack : String(err)}`);
    });
  }

  await page.evaluateOnNewDocument(({ seedStr, fixedWallClockMs }) => {
    const mask64 = (1n << 64n) - 1n;
    let state = (BigInt(seedStr) & mask64);
    if (state === 0n) state = 1n;

    function nextU64() {
      let x = state;
      x ^= (x >> 12n);
      x ^= (x << 25n) & mask64;
      x ^= (x >> 27n);
      state = x;
      return (x * 0x2545F4914F6CDD1Dn) & mask64;
    }

    function nextF64() {
      const u = nextU64() >> 11n;
      return Number(u) / 9007199254740992; // 2^53
    }

    Math.random = nextF64;
    // Mermaid Gantt calls `new Date()` directly, while Iconify calls `Date.now()` during bundle
    // initialization. Freeze both entry points without changing explicit date construction.
    const NativeDate = globalThis.Date;
    globalThis.Date = new Proxy(NativeDate, {
      apply() {
        return new NativeDate(fixedWallClockMs).toString();
      },
      construct(target, args) {
        return Reflect.construct(target, args.length === 0 ? [fixedWallClockMs] : args, target);
      },
      get(target, property, receiver) {
        if (property === 'now') return () => fixedWallClockMs;
        return Reflect.get(target, property, receiver);
      },
    });

    if (globalThis.crypto && typeof globalThis.crypto.getRandomValues === 'function') {
      const orig = globalThis.crypto.getRandomValues.bind(globalThis.crypto);
      globalThis.crypto.getRandomValues = (arr) => {
        if (!arr || typeof arr.length !== 'number') {
          return orig(arr);
        }
        // Fill the underlying bytes so behavior is consistent for Uint8/16/32 arrays.
        try {
          const bytes = new Uint8Array(arr.buffer, arr.byteOffset || 0, arr.byteLength || 0);
          for (let i = 0; i < bytes.length; i++) {
            bytes[i] = Math.floor(nextF64() * 256);
          }
          return arr;
        } catch (e) {
          // Fall back to original behavior if this isn't a typed array.
          return orig(arr);
        }
      };
    }
  }, { seedStr, fixedWallClockMs });

  await page.setViewport({
    width: Math.max(1, pageViewportWidth),
    height: Math.max(1, height),
    deviceScaleFactor: 1,
  });
  await page.goto(url.pathToFileURL(mermaidHtmlPath).href);
  await page.addScriptTag({ content: runtimeSource });

  const svg = await page.evaluate(async ({ code, cfg, svgId, containerWidth, captureParseErrorSvg, debug }) => {
    const runtime = globalThis.mermanReferenceRuntime;
    const mermaid = runtime?.mermaid;
    if (!mermaid) throw new Error('owned Mermaid runtime is unavailable');

    if (document.fonts && typeof document.fonts[Symbol.iterator] === 'function') {
      await Promise.all(Array.from(document.fonts, (font) => font.load()));
    }

    await mermaid.registerExternalDiagrams(runtime.externalDiagrams);
    mermaid.registerLayoutLoaders(runtime.externalLayouts);

    mermaid.initialize(Object.assign({ startOnLoad: false }, cfg));

    const container = document.getElementById('container') || document.body;
    container.innerHTML = '';
    container.style.width = `${Math.max(1, Number(containerWidth) || 1)}px`;

    // Langium's MermaidParseError carries a cyclic parser result. Chromium cannot transfer
    // that exception through the protocol reliably; preserve its diagnostic in a plain Error.
    function transferableError(error) {
      return new Error(String(error && error.message ? error.message : error));
    }

    // Render performs parsing itself. A separate parse mutates family state (including the
    // Class database's global DOM-id counter), changing the SVG produced by the same input.

    function participantActorRects(svg) {
      return Array.from(
        svg.querySelectorAll('rect.actor.actor-top, rect.actor.actor-bottom')
      );
    }

    function participantActorLabels(svg) {
      return Array.from(svg.querySelectorAll('text.actor.actor-box'));
    }

    function actorMathSwitch(rect) {
      return Array.from(rect.parentElement?.children || []).find(
        (child) =>
          child.localName === 'switch' &&
          child.querySelector('text.actor.actor-box')
      );
    }

    function incompleteActorMathSwitches(rect) {
      return Array.from(rect.parentElement?.children || []).filter(
        (child) =>
          child.localName === 'switch' &&
          child.querySelector('foreignObject') &&
          !child.querySelector('text.actor.actor-box')
      );
    }

    async function completeDeferredSequenceActorMath(renderedSvgText) {
      // Sequence actors still start asynchronous KaTeX rendering in Mermaid 12.
      // Other diagrams can contain HTML entities that are not valid in XML.
      if (!code.includes('$$') || !/aria-roledescription\s*=\s*(["'])sequence\1/.test(renderedSvgText)) {
        return renderedSvgText;
      }

      const parsed = new DOMParser().parseFromString(renderedSvgText, 'image/svg+xml');
      if (parsed.querySelector('parsererror')) {
        throw new Error('Mermaid returned invalid SVG while completing Sequence actor math');
      }
      const renderedSvg = parsed.documentElement;
      if (renderedSvg.getAttribute('aria-roledescription') !== 'sequence') {
        return renderedSvgText;
      }

      const renderedRects = participantActorRects(renderedSvg);
      if (
        renderedRects.length === 0 ||
        participantActorLabels(renderedSvg).length >= renderedRects.length
      ) {
        return renderedSvgText;
      }

      const liveSvg = container.querySelector('svg');
      if (!liveSvg) {
        throw new Error('Sequence actor math was incomplete and the live SVG was unavailable');
      }

      const deadline = performance.now() + 5000;
      while (participantActorLabels(liveSvg).length < renderedRects.length) {
        if (performance.now() >= deadline) {
          throw new Error(
            `timed out waiting for Sequence actor math labels: expected ${renderedRects.length}, found ${participantActorLabels(liveSvg).length}`
          );
        }
        await new Promise((resolve) => setTimeout(resolve, 10));
      }

      const liveRects = participantActorRects(liveSvg);
      if (liveRects.length !== renderedRects.length) {
        throw new Error(
          `Sequence actor placement count changed while awaiting math: rendered=${renderedRects.length}, live=${liveRects.length}`
        );
      }

      for (let index = 0; index < liveRects.length; index++) {
        const liveSwitch = actorMathSwitch(liveRects[index]);
        const renderedParent = renderedRects[index].parentElement;
        if (!liveSwitch || !renderedParent) {
          throw new Error(`Sequence actor math label ${index} completed without a mergeable switch`);
        }

        for (const incomplete of incompleteActorMathSwitches(renderedRects[index])) {
          incomplete.parentElement?.removeChild(incomplete);
        }
        if (actorMathSwitch(renderedRects[index])) continue;

        const liveChildren = Array.from(liveRects[index].parentElement?.children || []);
        const insertionIndex = liveChildren.indexOf(liveSwitch);
        const insertionPoint = renderedParent.children[insertionIndex] || null;
        renderedParent.insertBefore(parsed.importNode(liveSwitch, true), insertionPoint);
      }

      return new XMLSerializer().serializeToString(renderedSvg);
    }

    async function tryRenderViaMermaidRender() {
      if (typeof mermaid.render !== 'function') return undefined;
      const deferredContainers = [];
      const shouldRetainLiveSvg = code.includes('$$');
      const originalRemove = Element.prototype.remove;
      if (shouldRetainLiveSvg) {
        Element.prototype.remove = function () {
          if (this.id === `d${svgId}` && container.contains(this)) {
            if (!deferredContainers.includes(this)) deferredContainers.push(this);
            return;
          }
          return originalRemove.call(this);
        };
      }

      try {
        let rendered;
        try {
          rendered = await mermaid.render(svgId, code, container);
        } catch (err) {
          if (!captureParseErrorSvg) throw transferableError(err);
          const errorSvg = container.querySelector && container.querySelector('svg');
          if (!errorSvg || errorSvg.getAttribute('aria-roledescription') !== 'error') {
            throw new Error(
              `Mermaid parse failed without a rendered Error SVG: ${String(err && err.message ? err.message : err)}`
            );
          }
          return errorSvg.outerHTML;
        }
        let svg =
          typeof rendered === 'string'
            ? rendered
            : Array.isArray(rendered)
              ? rendered[0]
              : rendered && rendered.svg;
        if (typeof svg !== 'string' && rendered != null) {
          const asStr = String(rendered);
          if (asStr.trim().startsWith('<svg')) {
            svg = asStr;
          }
        }
        if (typeof svg === 'string') {
          return await completeDeferredSequenceActorMath(svg);
        }
        const domSvg = container.querySelector && container.querySelector('svg');
        if (domSvg && typeof domSvg.outerHTML === 'string' && domSvg.outerHTML.trim().startsWith('<svg')) {
          return domSvg.outerHTML;
        }
        return undefined;
      } finally {
        if (shouldRetainLiveSvg) Element.prototype.remove = originalRemove;
        for (const deferred of deferredContainers) {
          originalRemove.call(deferred);
        }
      }
    }

    async function tryRenderViaMermaidApi() {
      const api = mermaid.mermaidAPI;
      if (!api || typeof api.render !== 'function') return undefined;
      return await new Promise((resolve, reject) => {
        try {
          api.render(svgId, code, (svgCode) => resolve(svgCode), container);
        } catch (err) {
          reject(transferableError(err));
        }
      });
    }

    const svgText = (await tryRenderViaMermaidRender()) ?? (await tryRenderViaMermaidApi());
    if (typeof svgText !== 'string') {
      if (!debug) {
        throw new Error('mermaid.render returned no svg output');
      }
      return {
        ok: false,
        stage: 'render',
        svgTextType: typeof svgText,
        containerHtmlLen: typeof container.innerHTML === 'string' ? container.innerHTML.length : -1,
      };
    }

    container.innerHTML = svgText;
    const svgEl = container.getElementsByTagName?.('svg')?.[0];
    if (!svgEl) {
      if (debug) {
        return { ok: true, stage: 'no-svg-el', svgTextLen: svgText.length };
      }
      return svgText;
    }

    // Mirror mermaid-cli SVG output shape (XMLSerializer), so outputs are valid XML.
    // eslint-disable-next-line no-undef
    const xmlSerializer = new XMLSerializer();
    const xml = xmlSerializer.serializeToString(svgEl);
    if (debug) {
      return { ok: true, stage: 'ok', svgTextLen: svgText.length, serializedLen: xml.length };
    }
    return xml;
  }, { code, cfg, svgId, containerWidth, captureParseErrorSvg, debug });

  if (debug) {
    if (typeof svg !== 'string') {
      console.error(JSON.stringify(svg, null, 2));
      process.exit(1);
    }
    console.error(`[debug] expected diagnostics object, got svg string len=${svg.length}`);
    process.exit(1);
  }

  function ensureSvgBackgroundColor(svgText, bg) {
    if (typeof svgText !== 'string') {
      throw new Error(`expected svg string from mermaid.render, got ${typeof svgText}`);
    }
    if (!bg) return svgText;
    // The CLI background belongs to the root element. Theme CSS and nested SVG styles do
    // not set that background and must not suppress the explicit output projection.
    return svgText.replace(/<svg\b[^>]*>/, (root) => {
      const style = root.match(/\sstyle="([^"]*)"/);
      if (!style) {
        return root.replace('<svg', `<svg style="background-color: ${bg};"`);
      }
      const raw = style[1];
      if (/(?:^|;)\s*background-color\s*:/i.test(raw)) return root;
      const separator = raw.trim().length > 0 && !raw.trimEnd().endsWith(';') ? ';' : '';
      return root.replace(style[0], ` style="${raw}${separator} background-color: ${bg};"`);
    });
  }

  const svgWithBg = ensureSvgBackgroundColor(svg, backgroundColor);
  fs.writeFileSync(outputPath, svgWithBg, 'utf8');
  await browser.close();
})().catch((err) => {
  console.error(err && err.stack ? err.stack : String(err));
  process.exit(1);
});
"#;

    ensure_content_addressed_js_script(
        &crate::cmd::target_root().join("xtask-js"),
        "seeded-upstream-svg-render",
        JS,
    )
}

#[cfg(feature = "render-parity")]
fn export_svg_fixtures<F>(
    fixtures_dir: &Path,
    out_dir: &Path,
    filter: Option<&str>,
    mut render: F,
) -> Result<(), XtaskError>
where
    F: FnMut(&Path, &str, &str) -> Result<String, String>,
{
    let mut mmd_files: Vec<PathBuf> = Vec::new();
    let Ok(entries) = fs::read_dir(fixtures_dir) else {
        return Err(XtaskError::DebugSvgFailed(format!(
            "failed to list fixtures directory {}",
            fixtures_dir.display()
        )));
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path.extension().is_none_or(|e| e != "mmd") {
            continue;
        }
        if let Some(f) = filter
            && !path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains(f))
        {
            continue;
        }
        mmd_files.push(path);
    }
    mmd_files.sort();

    if mmd_files.is_empty() {
        return Err(XtaskError::DebugSvgFailed(format!(
            "no .mmd fixtures matched under {}",
            fixtures_dir.display()
        )));
    }

    fs::create_dir_all(out_dir).map_err(|source| XtaskError::WriteFile {
        path: out_dir.display().to_string(),
        source,
    })?;

    let mut failures: Vec<String> = Vec::new();

    for mmd_path in mmd_files {
        let text = match fs::read_to_string(&mmd_path) {
            Ok(v) => v,
            Err(err) => {
                failures.push(format!("failed to read {}: {err}", mmd_path.display()));
                continue;
            }
        };

        let Some(stem) = mmd_path.file_stem().and_then(|s| s.to_str()) else {
            failures.push(format!("invalid fixture filename {}", mmd_path.display()));
            continue;
        };

        let svg = match render(&mmd_path, stem, &text) {
            Ok(v) => v,
            Err(err) => {
                failures.push(err);
                continue;
            }
        };

        let out_path = out_dir.join(format!("{stem}.svg"));
        if let Err(err) = fs::write(&out_path, svg) {
            failures.push(format!("failed to write {}: {err}", out_path.display()));
            continue;
        }
    }

    if failures.is_empty() {
        return Ok(());
    }

    Err(XtaskError::DebugSvgFailed(failures.join("\n")))
}

#[cfg(feature = "render-parity")]
fn render_family_fixture_svg(
    engine: &merman_core::MermaidEngine,
    mmd_path: &Path,
    text: &str,
    parse_options: merman_core::ParseOptions,
    expected_family: merman::model::family::DiagramFamilyId,
    svg_options: &merman_render::svg::SvgRenderOptions,
    debug_options: &merman_render::svg::SvgDebugOptions,
) -> Result<String, String> {
    let parsed = engine
        .parse_diagram_for_render_model_sync(text, parse_options)
        .map_err(|err| format!("parse failed for {}: {err}", mmd_path.display()))?
        .ok_or_else(|| format!("no diagram detected in {}", mmd_path.display()))?;

    let session = merman_render::environment::RenderEnvironment::deterministic()
        .begin_session()
        .map_err(|err| format!("render session failed: {err}"))?;
    let artifact = merman_render::family::prepare(
        parsed.presentation(),
        &merman_render::LayoutOptions::default(),
        session,
    )
    .map_err(|err| format!("layout failed for {}: {err}", mmd_path.display()))?;

    if artifact.family_id() != expected_family {
        return Err(format!(
            "unexpected render family for {}: expected {expected_family}, got {} ({})",
            mmd_path.display(),
            artifact.family_id(),
            artifact.metadata().diagram_type
        ));
    }

    artifact
        .render_svg(svg_options, debug_options)
        .map(|rendered| {
            let (svg, _report) = rendered.into_completion().into_output_and_report();
            svg
        })
        .map_err(|err| format!("render failed for {}: {err}", mmd_path.display()))
}

#[cfg(feature = "render-parity")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DebugSvgFamily {
    fixture_dir: &'static str,
    family: merman::model::family::DiagramFamilyId,
    suppress_errors: bool,
    seeded_site_config: bool,
    deterministic_diagram_id: bool,
}

#[cfg(feature = "render-parity")]
fn debug_svg_family(diagram: &str) -> Option<DebugSvgFamily> {
    let standard = |fixture_dir, family| DebugSvgFamily {
        fixture_dir,
        family,
        suppress_errors: false,
        seeded_site_config: false,
        deterministic_diagram_id: true,
    };
    match diagram {
        "flowchart" | "flowchart-v2" | "flowchartV2" => Some(standard(
            "flowchart",
            merman::model::family::DiagramFamilyId::FLOWCHART,
        )),
        "state" | "stateDiagram" | "stateDiagram-v2" | "stateDiagramV2" => Some(standard(
            "state",
            merman::model::family::DiagramFamilyId::STATE,
        )),
        "class" | "classDiagram" => Some(standard(
            "class",
            merman::model::family::DiagramFamilyId::CLASS,
        )),
        "er" | "erDiagram" => Some(DebugSvgFamily {
            fixture_dir: "er",
            family: merman::model::family::DiagramFamilyId::ER,
            suppress_errors: true,
            seeded_site_config: true,
            deterministic_diagram_id: true,
        }),
        "c4" => Some(DebugSvgFamily {
            fixture_dir: "c4",
            family: merman::model::family::DiagramFamilyId::C4,
            suppress_errors: true,
            seeded_site_config: false,
            deterministic_diagram_id: true,
        }),
        "sequence" => Some(DebugSvgFamily {
            deterministic_diagram_id: false,
            ..standard("sequence", merman::model::family::DiagramFamilyId::SEQUENCE)
        }),
        "info" => Some(DebugSvgFamily {
            deterministic_diagram_id: false,
            ..standard("info", merman::model::family::DiagramFamilyId::INFO)
        }),
        "pie" => Some(DebugSvgFamily {
            deterministic_diagram_id: false,
            ..standard("pie", merman::model::family::DiagramFamilyId::PIE)
        }),
        "packet" => Some(DebugSvgFamily {
            deterministic_diagram_id: false,
            ..standard("packet", merman::model::family::DiagramFamilyId::PACKET)
        }),
        _ => None,
    }
}

#[cfg(feature = "render-parity")]
pub(crate) fn gen_debug_svgs(args: Vec<String>) -> Result<(), XtaskError> {
    let mut diagram: String = "class".to_string();
    let mut out_root: Option<PathBuf> = None;
    let mut filter: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--diagram" => {
                i += 1;
                diagram = args.get(i).ok_or(XtaskError::Usage)?.trim().to_string();
            }
            "--out" => {
                i += 1;
                out_root = args.get(i).map(PathBuf::from);
            }
            "--filter" => {
                i += 1;
                filter = args.get(i).map(|s| s.to_string());
            }
            "--help" | "-h" => return Err(XtaskError::Usage),
            _ => return Err(XtaskError::Usage),
        }
        i += 1;
    }

    let out_root = out_root.unwrap_or_else(|| crate::cmd::target_root().join("debug-svgs"));

    fn gen_one(out_root: &Path, diagram: &str, filter: Option<&str>) -> Result<(), XtaskError> {
        let profile = debug_svg_family(diagram).ok_or_else(|| {
            XtaskError::DebugSvgFailed(format!(
                "unsupported diagram for debug svg export: {diagram} (supported: flowchart, state, class, er, c4, sequence, info, pie, packet)"
            ))
        })?;
        let fixtures_dir = crate::cmd::fixtures_root().join(profile.fixture_dir);
        let out_dir = out_root.join(profile.fixture_dir);
        let engine = if profile.seeded_site_config {
            merman::MermaidEngine::new().with_site_config(
                merman::SourcePresentationConfig::from_value(
                    serde_json::json!({ "handDrawnSeed": 1 }),
                ),
            )
        } else {
            merman::MermaidEngine::new()
        };
        let parse_options = merman::ParseOptions {
            suppress_errors: profile.suppress_errors,
        };

        export_svg_fixtures(&fixtures_dir, &out_dir, filter, |mmd_path, stem, text| {
            let svg_options = merman_render::svg::SvgRenderOptions {
                diagram_id: profile.deterministic_diagram_id.then(|| stem.to_string()),
                ..Default::default()
            };
            render_family_fixture_svg(
                &engine,
                mmd_path,
                text,
                parse_options,
                profile.family,
                &svg_options,
                &merman_render::svg::SvgDebugOptions::default(),
            )
        })
    }

    let filter = filter.as_deref();
    let diagrams: Vec<&str> = match diagram.as_str() {
        "all" => vec!["flowchart", "state", "class", "er", "c4"],
        other => vec![other],
    };

    let mut failures: Vec<String> = Vec::new();
    for d in diagrams {
        if let Err(err) = gen_one(&out_root, d, filter) {
            failures.push(format!("{d}: {err}"));
        }
    }

    if failures.is_empty() {
        return Ok(());
    }

    Err(XtaskError::DebugSvgFailed(failures.join("\n")))
}

pub(crate) fn gen_dompurify_defaults(args: Vec<String>) -> Result<(), XtaskError> {
    let mut src_path: Option<PathBuf> = None;
    let mut out_path: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--src" => {
                i += 1;
                src_path = args.get(i).map(PathBuf::from);
            }
            "--out" => {
                i += 1;
                out_path = args.get(i).map(PathBuf::from);
            }
            "--help" | "-h" => return Err(XtaskError::Usage),
            _ => return Err(XtaskError::Usage),
        }
        i += 1;
    }

    let src_path_was_explicit = src_path.is_some();
    let src_path = src_path.unwrap_or_else(|| {
        crate::cmd::dompurify_repo_root()
            .join("dist")
            .join("purify.cjs.js")
    });
    let out_path = out_path.unwrap_or_else(|| {
        PathBuf::from("crates/merman-markup/src/generated/dompurify_defaults.rs")
    });

    if !src_path_was_explicit && !src_path.exists() {
        return Err(XtaskError::MissingReference(
            dompurify_reference_checkout_message(&src_path),
        ));
    }

    let src_text = fs::read_to_string(&src_path).map_err(|source| XtaskError::ReadFile {
        path: src_path.display().to_string(),
        source,
    })?;

    let html_tags = extract_frozen_string_array(&src_text, "html$1")?;
    let svg_tags = extract_frozen_string_array(&src_text, "svg$1")?;
    let svg_filters = extract_frozen_string_array(&src_text, "svgFilters")?;
    let svg_disallowed = extract_frozen_string_array(&src_text, "svgDisallowed")?;
    let mathml_tags = extract_frozen_string_array(&src_text, "mathMl$1")?;
    let mathml_disallowed = extract_frozen_string_array(&src_text, "mathMlDisallowed")?;

    let html_attrs = extract_frozen_string_array(&src_text, "html")?;
    let svg_attrs = extract_frozen_string_array(&src_text, "svg")?;
    let mathml_attrs = extract_frozen_string_array(&src_text, "mathMl")?;
    let xml_attrs = extract_frozen_string_array(&src_text, "xml")?;

    let default_data_uri_tags =
        extract_add_to_set_string_array(&src_text, "DEFAULT_DATA_URI_TAGS")?;
    let default_uri_safe_attrs =
        extract_add_to_set_string_array(&src_text, "DEFAULT_URI_SAFE_ATTRIBUTES")?;
    let forbid_contents = unique_sorted_lowercase(extract_add_to_set_string_array(
        &src_text,
        "DEFAULT_FORBID_CONTENTS",
    )?);
    let common_svg_html_elements = unique_sorted_lowercase(extract_add_to_set_string_array(
        &src_text,
        "COMMON_SVG_AND_HTML_ELEMENTS",
    )?);
    let html_integration_points = unique_sorted_lowercase(extract_frozen_add_to_set_string_array(
        &src_text,
        "DEFAULT_HTML_INTEGRATION_POINTS",
    )?);
    let mathml_text_integration_points =
        unique_sorted_lowercase(extract_frozen_add_to_set_string_array(
            &src_text,
            "DEFAULT_MATHML_TEXT_INTEGRATION_POINTS",
        )?);

    // Namespace validation needs the complete vocabulary, including tags removed by policy.
    let all_svg_tags = unique_sorted_lowercase(
        svg_tags
            .iter()
            .chain(&svg_filters)
            .chain(&svg_disallowed)
            .cloned(),
    );
    let all_mathml_tags =
        unique_sorted_lowercase(mathml_tags.iter().chain(&mathml_disallowed).cloned());

    let allowed_tags = unique_sorted_lowercase(
        html_tags
            .into_iter()
            .chain(svg_tags)
            .chain(svg_filters)
            .chain(mathml_tags),
    );

    let allowed_attrs = unique_sorted_lowercase(
        html_attrs
            .into_iter()
            .chain(svg_attrs)
            .chain(mathml_attrs)
            .chain(xml_attrs),
    );

    let data_uri_tags = unique_sorted_lowercase(default_data_uri_tags);
    let uri_safe_attrs = unique_sorted_lowercase(default_uri_safe_attrs);

    let out_dir = out_path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(out_dir).map_err(|source| XtaskError::WriteFile {
        path: out_dir.display().to_string(),
        source,
    })?;

    let rust = render_dompurify_defaults_rs(&[
        ("DEFAULT_ALLOWED_TAGS", &allowed_tags),
        ("DEFAULT_ALLOWED_ATTR", &allowed_attrs),
        ("DEFAULT_URI_SAFE_ATTRIBUTES", &uri_safe_attrs),
        ("DEFAULT_DATA_URI_TAGS", &data_uri_tags),
        ("DEFAULT_FORBID_CONTENTS", &forbid_contents),
        ("ALL_SVG_TAGS", &all_svg_tags),
        ("ALL_MATHML_TAGS", &all_mathml_tags),
        ("COMMON_SVG_AND_HTML_ELEMENTS", &common_svg_html_elements),
        ("DEFAULT_HTML_INTEGRATION_POINTS", &html_integration_points),
        (
            "DEFAULT_MATHML_TEXT_INTEGRATION_POINTS",
            &mathml_text_integration_points,
        ),
    ]);
    fs::write(&out_path, rust).map_err(|source| XtaskError::WriteFile {
        path: out_path.display().to_string(),
        source,
    })?;

    Ok(())
}

fn dompurify_reference_checkout_message(src_path: &Path) -> String {
    format!(
        "DOMPurify dist is missing at `{}`. Materialize `repo-ref/dompurify` at DOMPurify {PINNED_DOMPURIFY_VERSION} from `tools/upstreams/REPOS.lock.json`, or pass `--src <purify.cjs.js>` to `gen-dompurify-defaults`.",
        src_path.display()
    )
}

pub(crate) fn render_dompurify_defaults_rs(lists: &[(&str, &[String])]) -> String {
    fn render_slice(name: &str, values: &[String]) -> String {
        let mut out = String::new();
        // Keep small slices compact for readability and stable diffs.
        if values.len() <= 8 {
            out.push_str(&format!("pub const {name}: &[&str] = &["));
            for (i, v) in values.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&format!("{v:?}"));
            }
            out.push_str("];\n\n");
            return out;
        }
        out.push_str(&format!("pub const {name}: &[&str] = &[\n"));
        for v in values {
            out.push_str(&format!("    {v:?},\n"));
        }
        out.push_str("];\n\n");
        out
    }

    let mut out = String::new();
    out.push_str("// This file is @generated by `cargo run -p xtask -- gen-dompurify-defaults`.\n");
    out.push_str(&format!(
        "// Source: `repo-ref/dompurify/dist/purify.cjs.js` (DOMPurify {PINNED_DOMPURIFY_VERSION})\n\n"
    ));
    for (name, values) in lists {
        out.push_str(&render_slice(name, values));
    }
    // Generated Rust files end with exactly one newline.
    let removed = out.pop();
    debug_assert_eq!(removed, Some('\n'));
    out
}

fn unique_sorted_lowercase<I>(values: I) -> Vec<String>
where
    I: IntoIterator<Item = String>,
{
    let mut set = std::collections::BTreeSet::new();
    for v in values {
        set.insert(v.to_ascii_lowercase());
    }
    set.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::{
        PINNED_DOMPURIFY_VERSION, PendingUpstreamSvg, REQUIREMENT_FONT_PRECEDENCE_FIXTURE,
        UPSTREAM_SVG_DIAGRAMS, UpstreamSvgRenderProbe, UpstreamSvgRuntimePackageRoots,
        absolutize_workspace_path, captures_parse_error_svg, create_upstream_svg_check_output_root,
        ensure_content_addressed_js_script, ensure_fresh_upstream_svg_output_is_empty,
        ensure_seeded_upstream_svg_renderer_script,
        ensure_upstream_svg_render_environment_probe_script, map_bounded_in_order,
        parse_gen_upstream_svgs_options, parse_upstream_svg_jobs, partition_upstream_svg_fixtures,
        promote_upstream_svg_batch, render_dompurify_defaults_rs,
        scripted_renderer_background_color, scripted_renderer_container_width,
        scripted_renderer_page_viewport_width, select_upstream_svg_diagrams,
        unique_upstream_svg_failure_report_path, unique_upstream_svg_temp_path,
        upstream_svg_check_dom_mode, upstream_svg_filter_matches,
        upstream_svg_mermaid_config_value, upstream_svg_package_tree_sha256,
        upstream_svg_render_input, use_or_acquire_upstream_svg_family_lock,
        validate_and_promote_upstream_svg_temp, validate_external_upstream_svg_family_lock,
        validate_mermaid_cli_install, validate_upstream_svg_filter_selection,
        validate_upstream_svg_render_probe,
    };
    #[cfg(feature = "render-parity")]
    use super::{debug_svg_family, render_family_fixture_svg};
    use crate::XtaskError;
    use crate::cmd::{
        acquire_upstream_svg_family_lock, acquire_upstream_svg_family_lock_with_timeout,
    };
    use crate::svgdom::DomMode;
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn unique_test_root(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "merman-xtask-{name}-{}-{nonce}",
            std::process::id()
        ))
    }

    fn remove_test_root(root: &Path) {
        let temp_root = fs::canonicalize(std::env::temp_dir()).expect("canonical temp root");
        let test_root = fs::canonicalize(root).expect("canonical test root");
        assert!(test_root.starts_with(&temp_root));
        assert_ne!(test_root, temp_root);
        fs::remove_dir_all(test_root).expect("remove isolated test root");
    }

    fn unique_test_svg_temp_path(root: &Path, out_path: &Path) -> PathBuf {
        let staging_dir = root.join("staging");
        fs::create_dir_all(&staging_dir).expect("create test staging directory");
        unique_upstream_svg_temp_path(&staging_dir, out_path)
    }

    #[test]
    fn upstream_svg_mermaid_config_projects_fixture_security_as_host_config() {
        let pinned = json!({ "handDrawnSeed": 1 });
        assert_eq!(
            upstream_svg_mermaid_config_value(&pinned, None),
            pinned,
            "fixtures without a render context must retain the pinned renderer config"
        );

        let loose_source = b"---\nconfig:\n  securityLevel: loose\n---\nflowchart TD\nA-->B\n";
        let loose = merman_fixture_render_context::FixtureRenderContext::derive(
            "flowchart/loose.mmd",
            loose_source,
        )
        .expect("derive loose fixture context")
        .expect("loose fixture context");
        assert_eq!(
            upstream_svg_mermaid_config_value(&pinned, Some(&loose)),
            json!({ "handDrawnSeed": 1, "securityLevel": "loose" })
        );

        let sandbox_source =
            b"%%{init: {\"securityLevel\":\"sandbox\"}}%%\nclassDiagram\nclass A\n";
        let sandbox = merman_fixture_render_context::FixtureRenderContext::derive(
            "class/sandbox.mmd",
            sandbox_source,
        )
        .expect("derive sandbox fixture context")
        .expect("sandbox fixture context");
        assert_eq!(
            upstream_svg_mermaid_config_value(&pinned, Some(&sandbox)),
            json!({ "handDrawnSeed": 1, "securityLevel": "strict" }),
            "headless baselines compare the sandbox iframe body under strict-like sanitization"
        );
    }

    #[cfg(feature = "render-parity")]
    #[test]
    fn family_fixture_renderer_uses_the_typed_artifact_pipeline() {
        let svg = render_family_fixture_svg(
            &merman_core::MermaidEngine::new(),
            Path::new("info.mmd"),
            "info\n",
            merman_core::ParseOptions::default(),
            merman::model::family::DiagramFamilyId::INFO,
            &merman_render::svg::SvgRenderOptions::default(),
            &merman_render::svg::SvgDebugOptions::default(),
        )
        .expect("render canonical family SVG");

        assert!(svg.contains("<svg"));
        assert!(svg.contains("</svg>"));
    }

    #[cfg(feature = "render-parity")]
    #[test]
    fn family_fixture_renderer_rejects_a_mismatched_family() {
        let error = render_family_fixture_svg(
            &merman_core::MermaidEngine::new(),
            Path::new("info.mmd"),
            "info\n",
            merman_core::ParseOptions::default(),
            merman::model::family::DiagramFamilyId::FLOWCHART,
            &merman_render::svg::SvgRenderOptions::default(),
            &merman_render::svg::SvgDebugOptions::default(),
        )
        .expect_err("reject mismatched render family");

        assert!(error.contains("expected flowchart, got info"));
    }

    fn write_package_manifest(path: &Path, name: &str, version: &str) {
        fs::create_dir_all(path.parent().expect("package manifest parent"))
            .expect("create package manifest parent");
        fs::write(
            path,
            serde_json::to_vec(&json!({ "name": name, "version": version }))
                .expect("serialize package manifest"),
        )
        .expect("write package manifest");
    }

    fn write_mermaid_cli_install_fixture(root: &Path, cli_version: &str, mermaid_version: &str) {
        fs::create_dir_all(root).expect("create tools root");
        fs::write(
            root.join("package.json"),
            serde_json::to_vec(&json!({
                "name": "merman-upstream-mermaid-cli",
                "private": true,
                "devDependencies": {
                    "@mermaid-js/mermaid-cli": "11.16.0"
                },
                "overrides": {
                    "mermaid": "11.16.0"
                }
            }))
            .expect("serialize tools manifest"),
        )
        .expect("write tools manifest");
        let mermaid_cli_root = root.join("node_modules/@mermaid-js/mermaid-cli");
        let mermaid_cli_entry = mermaid_cli_root.join("src/cli.js");
        fs::create_dir_all(mermaid_cli_entry.parent().expect("CLI entry parent"))
            .expect("create Mermaid CLI package");
        fs::write(
            mermaid_cli_root.join("package.json"),
            serde_json::to_vec(&json!({
                "name": "@mermaid-js/mermaid-cli",
                "version": cli_version,
                "bin": { "mmdc": "./src/cli.js" }
            }))
            .expect("serialize Mermaid CLI package manifest"),
        )
        .expect("write Mermaid CLI package manifest");
        fs::write(&mermaid_cli_entry, "#!/usr/bin/env node\n").expect("write Mermaid CLI entry");
        write_package_manifest(
            &root.join("node_modules/mermaid/package.json"),
            "mermaid",
            mermaid_version,
        );
    }

    fn dompurify_literal_array_fixture(quote: char) -> String {
        [
            ("html$1", "freeze(", ");", &["DIV", "a"][..]),
            ("svg$1", "freeze(", ");", &["svg"]),
            ("svgFilters", "freeze(", ");", &["feBlend"]),
            ("svgDisallowed", "freeze(", ");", &["discard"]),
            ("mathMl$1", "freeze(", ");", &["math"]),
            ("mathMlDisallowed", "freeze(", ");", &["annotation-xml"]),
            ("html", "freeze(", ");", &["href"]),
            ("svg", "freeze(", ");", &["viewBox"]),
            ("mathMl", "freeze(", ");", &["mathvariant"]),
            ("xml", "freeze(", ");", &["xml:lang"]),
            (
                "DEFAULT_DATA_URI_TAGS",
                "addToSet({}, ",
                ");",
                &["audio", "img"],
            ),
            (
                "DEFAULT_URI_SAFE_ATTRIBUTES",
                "addToSet({}, ",
                ");",
                &["alt", "title"],
            ),
            (
                "DEFAULT_FORBID_CONTENTS",
                "addToSet({}, ",
                ");",
                &["script", "xmp"],
            ),
            (
                "COMMON_SVG_AND_HTML_ELEMENTS",
                "addToSet({}, ",
                ");",
                &["title", "a"],
            ),
            (
                "DEFAULT_HTML_INTEGRATION_POINTS",
                "freeze(addToSet({}, ",
                "));",
                &["annotation-xml"][..],
            ),
            (
                "DEFAULT_MATHML_TEXT_INTEGRATION_POINTS",
                "freeze(addToSet({}, ",
                "));",
                &["mi", "mtext"],
            ),
        ]
        .into_iter()
        .map(|(ident, call, close, values)| {
            let elements = values
                .iter()
                .map(|value| format!("{quote}{value}{quote}"))
                .collect::<Vec<_>>()
                .join(",\n\t");
            format!("const {ident} = {call}[\n\t{elements}\n]{close}\n")
        })
        .collect()
    }

    #[test]
    fn dompurify_generation_preserves_all_groups_across_packagers() {
        let temporary = tempfile::tempdir().expect("temporary generator root");
        let source_path = temporary.path().join("purify.cjs.js");
        let output_path = temporary.path().join("defaults.rs");
        let owned = |values: &[&str]| {
            values
                .iter()
                .map(|value| (*value).to_string())
                .collect::<Vec<_>>()
        };
        let expected = render_dompurify_defaults_rs(&[
            (
                "DEFAULT_ALLOWED_TAGS",
                &owned(&["a", "div", "feblend", "math", "svg"]),
            ),
            (
                "DEFAULT_ALLOWED_ATTR",
                &owned(&["href", "mathvariant", "viewbox", "xml:lang"]),
            ),
            ("DEFAULT_URI_SAFE_ATTRIBUTES", &owned(&["alt", "title"])),
            ("DEFAULT_DATA_URI_TAGS", &owned(&["audio", "img"])),
            ("DEFAULT_FORBID_CONTENTS", &owned(&["script", "xmp"])),
            ("ALL_SVG_TAGS", &owned(&["discard", "feblend", "svg"])),
            ("ALL_MATHML_TAGS", &owned(&["annotation-xml", "math"])),
            ("COMMON_SVG_AND_HTML_ELEMENTS", &owned(&["a", "title"])),
            (
                "DEFAULT_HTML_INTEGRATION_POINTS",
                &owned(&["annotation-xml"]),
            ),
            (
                "DEFAULT_MATHML_TEXT_INTEGRATION_POINTS",
                &owned(&["mi", "mtext"]),
            ),
        ]);
        for quote in ['\'', '"'] {
            fs::write(&source_path, dompurify_literal_array_fixture(quote))
                .expect("source fixture");
            super::gen_dompurify_defaults(vec![
                "--src".to_string(),
                source_path.to_string_lossy().into_owned(),
                "--out".to_string(),
                output_path.to_string_lossy().into_owned(),
            ])
            .expect("generate all sanitizer policy lists");
            assert_eq!(
                fs::read_to_string(&output_path).expect("generated output"),
                expected
            );
        }
    }

    #[test]
    fn dompurify_generation_rejects_incomplete_lists_without_overwriting_output() {
        let temporary = tempfile::tempdir().expect("temporary generator root");
        let source_path = temporary.path().join("purify.cjs.js");
        let output_path = temporary.path().join("defaults.rs");
        let valid = dompurify_literal_array_fixture('"');
        for (original, replacement) in [
            ("\"feBlend\"", ""),
            ("\"viewBox\"", "\"viewBox\", unsupportedValue"),
            ("\"audio\",\n\t\"img\"", ""),
            ("\"alt\",\n\t\"title\"", "\"alt\" + \"title\""),
            ("\"discard\"", ""),
            ("\"script\",\n\t\"xmp\"", "\"script\", unsupportedValue"),
            ("\"mi\",\n\t\"mtext\"", ""),
            ("\"title\",\n\t\"a\"", "\"title\" + \"a\""),
        ] {
            assert!(valid.contains(original));
            fs::write(&source_path, valid.replace(original, replacement)).expect("invalid fixture");
            fs::write(&output_path, "existing validated output\n").expect("existing output");
            assert!(
                super::gen_dompurify_defaults(vec![
                    "--src".to_string(),
                    source_path.to_string_lossy().into_owned(),
                    "--out".to_string(),
                    output_path.to_string_lossy().into_owned(),
                ])
                .is_err()
            );
            assert_eq!(
                fs::read_to_string(&output_path).expect("preserved output"),
                "existing validated output\n",
            );
        }
    }

    #[test]
    fn dompurify_generated_header_uses_current_baseline_version() {
        let rust = render_dompurify_defaults_rs(&[]);

        assert!(rust.contains(&format!("DOMPurify {PINNED_DOMPURIFY_VERSION}")));
        assert!(rust.ends_with('\n'));
        assert!(!rust.ends_with("\n\n"));
    }

    #[test]
    fn dompurify_missing_reference_message_is_actionable() {
        let message = super::dompurify_reference_checkout_message(std::path::Path::new(
            "repo-ref/dompurify/dist/purify.cjs.js",
        ));

        assert!(message.contains("repo-ref/dompurify"));
        assert!(message.contains(PINNED_DOMPURIFY_VERSION));
        assert!(message.contains("tools/upstreams/REPOS.lock.json"));
    }

    #[test]
    fn venn_upstream_svg_tools_include_admitted_diagram() {
        assert!(UPSTREAM_SVG_DIAGRAMS.contains(&"venn"));
    }

    #[test]
    fn error_upstream_svg_tools_include_typed_renderer_family() {
        assert!(UPSTREAM_SVG_DIAGRAMS.contains(&"error"));
    }

    #[test]
    fn added_families_are_available_to_upstream_svg_tools() {
        for diagram in [
            "agentflow",
            "usecase",
            "swimlane",
            "cynefin",
            "wardley",
            "railroad",
            "railroadEbnf",
            "railroadAbnf",
            "railroadPeg",
        ] {
            assert!(
                UPSTREAM_SVG_DIAGRAMS.contains(&diagram),
                "{diagram} should be exportable before primary admission"
            );
        }
    }

    #[test]
    fn upstream_svg_diagram_list_has_no_duplicates() {
        let diagrams = UPSTREAM_SVG_DIAGRAMS
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();

        assert_eq!(diagrams.len(), UPSTREAM_SVG_DIAGRAMS.len());
    }

    #[test]
    fn upstream_svg_all_commands_use_the_same_diagram_set() {
        assert!(UPSTREAM_SVG_DIAGRAMS.contains(&"xychart"));
    }

    #[cfg(feature = "render-parity")]
    #[test]
    fn debug_svg_family_profiles_replace_family_specific_wrappers() {
        let flowchart = debug_svg_family("flowchart-v2").expect("flowchart alias");
        assert_eq!(flowchart.fixture_dir, "flowchart");
        assert!(flowchart.deterministic_diagram_id);
        assert!(!flowchart.suppress_errors);

        let er = debug_svg_family("erDiagram").expect("ER alias");
        assert_eq!(er.fixture_dir, "er");
        assert!(er.seeded_site_config);
        assert!(er.suppress_errors);

        let c4 = debug_svg_family("c4").expect("C4 family");
        assert_eq!(c4.fixture_dir, "c4");
        assert!(c4.deterministic_diagram_id);
        assert!(c4.suppress_errors);

        let info = debug_svg_family("info").expect("general debug family");
        assert!(!info.deterministic_diagram_id);
        assert!(debug_svg_family("unsupported").is_none());
    }

    #[test]
    fn upstream_svg_jobs_accept_positive_values_and_reject_invalid_values() {
        assert_eq!(parse_upstream_svg_jobs(Some("1")).unwrap().get(), 1);
        assert_eq!(parse_upstream_svg_jobs(Some(" 4 ")).unwrap().get(), 4);
        assert!(matches!(
            parse_upstream_svg_jobs(None),
            Err(crate::XtaskError::Usage)
        ));

        for invalid in ["0", "-1", "invalid"] {
            let error = parse_upstream_svg_jobs(Some(invalid))
                .expect_err("non-positive and non-numeric job counts must fail")
                .to_string();
            assert!(error.contains("--jobs"), "unexpected error: {error}");
            assert!(error.contains("greater than or equal to 1"));
        }
    }

    #[test]
    fn upstream_svg_generation_options_require_explicit_non_flag_values() {
        for option in [
            "--diagram",
            "--out",
            "--filter",
            "--fixtures-root",
            "--jobs",
        ] {
            let missing = vec![option.to_string()];
            assert!(matches!(
                parse_gen_upstream_svgs_options(&missing),
                Err(crate::XtaskError::Usage)
            ));

            let followed_by_flag = vec![option.to_string(), "--fresh-output".to_string()];
            assert!(matches!(
                parse_gen_upstream_svgs_options(&followed_by_flag),
                Err(crate::XtaskError::Usage)
            ));

            let followed_by_short_flag = vec![option.to_string(), "-x".to_string()];
            assert!(matches!(
                parse_gen_upstream_svgs_options(&followed_by_short_flag),
                Err(crate::XtaskError::Usage)
            ));

            let empty = vec![option.to_string(), "   ".to_string()];
            assert!(matches!(
                parse_gen_upstream_svgs_options(&empty),
                Err(crate::XtaskError::Usage)
            ));
        }
        for unsafe_without_out in [
            vec![
                "--fixtures-root".to_string(),
                "scratch-fixtures".to_string(),
            ],
            vec!["--fresh-output".to_string()],
        ] {
            assert!(matches!(
                parse_gen_upstream_svgs_options(&unsafe_without_out),
                Err(crate::XtaskError::Usage)
            ));
        }

        let parsed = parse_gen_upstream_svgs_options(&[
            "--diagram".to_string(),
            "info".to_string(),
            "--out".to_string(),
            "target/upstream".to_string(),
            "--filter".to_string(),
            "fixture_001".to_string(),
            "--fixtures-root".to_string(),
            "fixtures".to_string(),
            "--jobs".to_string(),
            "2".to_string(),
            "--fresh-output".to_string(),
            "--install".to_string(),
        ])
        .expect("parse complete upstream SVG generation options");
        assert_eq!(parsed.diagram, "info");
        assert_eq!(parsed.out_root, Some(PathBuf::from("target/upstream")));
        assert_eq!(parsed.filter.as_deref(), Some("fixture_001"));
        assert_eq!(parsed.fixtures_root, Some(PathBuf::from("fixtures")));
        assert_eq!(parsed.jobs.get(), 2);
        assert!(parsed.fresh_output);
        assert!(parsed.install);
    }

    #[test]
    fn upstream_svg_custom_paths_are_made_absolute_from_the_workspace() {
        let workspace_root = unique_test_root("upstream-svg-absolute-path");
        assert!(workspace_root.is_absolute());

        let relative =
            absolutize_workspace_path(&workspace_root, PathBuf::from("target/custom-upstream"))
                .expect("resolve a workspace-relative custom output");
        assert!(relative.is_absolute());
        assert_eq!(relative, workspace_root.join("target/custom-upstream"));
        assert!(
            relative
                .join(".xtask-upstream-svg-staging/architecture/run-1/inputs")
                .is_absolute(),
            "seeded renderer snapshots must never depend on the Node working directory"
        );

        let absolute = workspace_root.join("already-absolute");
        assert_eq!(
            absolutize_workspace_path(&workspace_root, absolute.clone())
                .expect("preserve an absolute custom output"),
            absolute
        );
        #[cfg(windows)]
        for invalid in ["C:drive-relative", r"\root-relative"] {
            assert!(
                absolutize_workspace_path(&workspace_root, PathBuf::from(invalid)).is_err(),
                "non-absolute Windows root or drive paths must not reach the seeded renderer: {invalid}"
            );
        }
    }

    #[test]
    fn upstream_svg_all_filter_selects_only_matching_families() {
        let fixtures_root = unique_test_root("upstream-svg-global-filter");
        let info_dir = fixtures_root.join("info");
        let sequence_dir = fixtures_root.join("sequence");
        fs::create_dir_all(&info_dir).expect("create info fixtures");
        fs::create_dir_all(&sequence_dir).expect("create sequence fixtures");
        fs::write(info_dir.join("selected_fixture.mmd"), "info\n").expect("write matching fixture");
        fs::write(sequence_dir.join("other_fixture.mmd"), "sequenceDiagram\n")
            .expect("write non-matching fixture");

        assert_eq!(
            select_upstream_svg_diagrams("all", &fixtures_root, Some("selected_fixture"))
                .expect("select the matching family"),
            vec!["info"]
        );
        let missing = select_upstream_svg_diagrams("all", &fixtures_root, Some("missing"))
            .expect_err("a globally unmatched filter must fail before generation");
        assert!(missing.to_string().contains("no .mmd fixtures matched"));

        let single_missing =
            select_upstream_svg_diagrams("sequence", &fixtures_root, Some("selected_fixture"))
                .expect_err("a family-local unmatched filter must fail before generation");
        assert!(single_missing.to_string().contains("sequence"));

        let selected_path = info_dir.join("selected_fixture.mmd");
        let captured_selection = upstream_svg_filter_matches(&info_dir, "selected_fixture");
        fs::rename(&selected_path, info_dir.join("renamed_fixture.mmd"))
            .expect("change the requested selection before snapshot validation");
        let changed = validate_upstream_svg_filter_selection(
            &info_dir,
            "selected_fixture",
            &captured_selection,
        )
        .expect_err("an adopted upgrade must not outlive its original filter match");
        assert!(changed.to_string().contains("selection"));
        remove_test_root(&fixtures_root);
    }

    #[test]
    fn fresh_upstream_svg_output_must_still_be_empty_at_final_preflight() {
        let out_dir = unique_test_root("upstream-svg-fresh-final-preflight");
        fs::create_dir_all(&out_dir).expect("create fresh output directory");
        let family_lock =
            acquire_upstream_svg_family_lock(&out_dir).expect("hold the final family lock");
        ensure_fresh_upstream_svg_output_is_empty(&out_dir, true)
            .expect("the external lock file must not make fresh output non-empty");

        fs::write(out_dir.join("concurrent.svg"), "<svg/>").expect("simulate a concurrent writer");
        let error = ensure_fresh_upstream_svg_output_is_empty(&out_dir, true)
            .expect_err("a later output must invalidate fresh generation");
        assert!(error.to_string().contains("non-empty directory"));
        ensure_fresh_upstream_svg_output_is_empty(&out_dir, false)
            .expect("non-fresh generation does not require an empty directory");
        drop(family_lock);
        remove_test_root(&out_dir);
    }

    #[test]
    fn upstream_svg_failure_reports_do_not_mutate_the_family_output() {
        let root = unique_test_root("upstream-svg-failure-report");
        let out_dir = root.join("upstream").join("sequence");
        let staging_dir = root
            .join("upstream")
            .join(".xtask-upstream-svg-staging")
            .join("sequence");
        fs::create_dir_all(&out_dir).expect("create family output directory");
        fs::create_dir_all(&staging_dir).expect("create sibling staging directory");

        let first = unique_upstream_svg_failure_report_path(&staging_dir);
        let second = unique_upstream_svg_failure_report_path(&staging_dir);
        assert!(first.starts_with(&staging_dir));
        assert!(!first.starts_with(&out_dir));
        assert_ne!(first, second, "concurrent failures need distinct reports");
        fs::write(&first, "render failed").expect("write staged failure report");
        ensure_fresh_upstream_svg_output_is_empty(&out_dir, true)
            .expect("a sibling failure report must not contaminate fresh output");

        remove_test_root(&root);
    }

    #[test]
    fn external_upstream_svg_family_lock_is_validated_and_reused() {
        let root = unique_test_root("upstream-svg-external-family-lock");
        let out_root = root.join("upstream");
        let locked_dir = out_root.join("sequence");
        let other_dir = out_root.join("info");
        fs::create_dir_all(&locked_dir).expect("create locked family directory");
        fs::create_dir_all(&other_dir).expect("create other family directory");
        let held_lock =
            acquire_upstream_svg_family_lock(&locked_dir).expect("acquire external family lock");

        validate_external_upstream_svg_family_lock(
            "sequence",
            &["sequence"],
            &out_root,
            &held_lock,
        )
        .expect("matching external family lock should be accepted");
        let borrowed = use_or_acquire_upstream_svg_family_lock(&locked_dir, Some(&held_lock))
            .expect("an existing lock must be borrowed without reacquiring it");
        borrowed
            .validate_target(&locked_dir)
            .expect("borrowed lock still protects the requested family");
        drop(borrowed);

        let wrong_family =
            validate_external_upstream_svg_family_lock("info", &["info"], &out_root, &held_lock)
                .expect_err("a lock for another family must be rejected");
        assert!(wrong_family.to_string().contains("protects"));
        let all =
            validate_external_upstream_svg_family_lock("all", &["sequence"], &out_root, &held_lock)
                .expect_err("an external family lock cannot authorize an all-family request");
        assert!(all.to_string().contains("one explicit diagram"));

        drop(held_lock);
        remove_test_root(&root);
    }

    #[test]
    fn parser_only_fixtures_use_the_same_partition_for_generation_and_check() {
        let renderable = PathBuf::from("regular.mmd");
        let parser_only = PathBuf::from("upstream_flow_text_ellipse_vertex_parser_only_spec.mmd");
        let (renderable_fixtures, excluded_fixtures) =
            partition_upstream_svg_fixtures("flowchart", [renderable.clone(), parser_only.clone()])
                .expect("partition fixtures");

        assert_eq!(renderable_fixtures, vec![renderable]);
        assert_eq!(excluded_fixtures.len(), 1);
        assert_eq!(excluded_fixtures[0].0, parser_only);
        assert!(excluded_fixtures[0].1.contains("parser-only"));
    }

    #[test]
    fn generated_js_scripts_are_content_addressed_and_installed_atomically() {
        let root = unique_test_root("content-addressed-js");
        let script_dir = root.join("scripts");
        let contents = "process.stdout.write('ready');\n";
        let worker_count = 8usize;
        let barrier = Arc::new(Barrier::new(worker_count));
        let handles: Vec<_> = (0..worker_count)
            .map(|_| {
                let barrier = barrier.clone();
                let script_dir = script_dir.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    ensure_content_addressed_js_script(&script_dir, "probe", contents)
                        .map_err(|err| err.to_string())
                })
            })
            .collect();
        let paths: Vec<_> = handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .expect("script writer thread")
                    .expect("install content-addressed script")
            })
            .collect();

        assert!(paths.iter().all(|path| path == &paths[0]));
        assert_eq!(
            fs::read_to_string(&paths[0]).expect("read installed script"),
            contents
        );
        assert_eq!(
            fs::read_dir(&script_dir)
                .expect("read script directory")
                .count(),
            1,
            "concurrent writers must not leave staging files"
        );
        remove_test_root(&root);
    }

    #[test]
    fn render_environment_probe_records_the_browser_resolved_timezone() {
        let script_path = ensure_upstream_svg_render_environment_probe_script()
            .expect("install render-environment probe script");
        let script = fs::read_to_string(script_path).expect("read render-environment probe script");

        assert!(
            script.contains("Intl.DateTimeFormat().resolvedOptions()"),
            "the probe must read Chromium's locale and timezone instead of Node's host identity"
        );
        assert!(
            script.contains("locale,"),
            "the resolved locale must be emitted in the browser attestation"
        );
        assert!(
            script.contains("timezone,"),
            "the resolved timezone must be emitted in the browser attestation"
        );
    }

    #[test]
    fn browser_launchers_keep_processes_in_the_managed_tree() {
        for script_path in [
            ensure_upstream_svg_render_environment_probe_script().unwrap(),
            ensure_seeded_upstream_svg_renderer_script().unwrap(),
        ] {
            let script = fs::read_to_string(script_path).expect("read browser launcher");
            assert!(script.contains("detached: false,"));
        }
    }

    #[test]
    fn seeded_renderer_completes_deferred_sequence_actor_math_before_serializing() {
        let script_path = ensure_seeded_upstream_svg_renderer_script()
            .expect("install seeded upstream SVG renderer script");
        let script = fs::read_to_string(script_path).expect("read seeded renderer script");

        for required in [
            "completeDeferredSequenceActorMath",
            "Element.prototype.remove",
            "participantActorLabels(liveSvg).length < renderedRects.length",
            "incompleteActorMathSwitches",
            "incomplete.parentElement?.removeChild(incomplete)",
            "parsed.importNode(liveSwitch, true)",
        ] {
            assert!(
                script.contains(required),
                "seeded renderer must retain and complete async Sequence actor math: {required}"
            );
        }
    }

    #[test]
    fn seeded_renderer_fixes_wall_clock_before_loading_mermaid() {
        let script_path = ensure_seeded_upstream_svg_renderer_script()
            .expect("install seeded upstream SVG renderer script");
        let script = fs::read_to_string(script_path).expect("read seeded renderer script");

        let injection = script
            .find("await page.evaluateOnNewDocument")
            .expect("find deterministic page-realm injection");
        let fixed_clock = script
            .find("globalThis.Date = new Proxy")
            .expect("find fixed page wall clock");
        let navigation = script
            .find("await page.goto")
            .expect("find Mermaid CLI page navigation");
        let mermaid_load = script
            .find("page.addScriptTag({ content: runtimeSource })")
            .expect("find Mermaid bundle load");

        assert!(injection < fixed_clock);
        assert!(fixed_clock < navigation);
        assert!(fixed_clock < mermaid_load);
        assert!(script.contains("const fixedWallClockMs = Number(input.fixed_wall_clock_ms);"));
        assert!(script.contains("args.length === 0 ? [fixedWallClockMs] : args"));
        assert!(script.contains("if (property === 'now') return () => fixedWallClockMs"));
        assert!(
            !script.contains("performance.now ="),
            "monotonic timing must remain live while the wall clock is deterministic"
        );
    }

    #[test]
    fn gantt_uses_the_upstream_page_and_container_widths() {
        assert_eq!(scripted_renderer_page_viewport_width("gantt"), 1_200);
        assert_eq!(scripted_renderer_container_width("gantt"), 1_184);
        assert_eq!(scripted_renderer_page_viewport_width("timeline"), 800);
        assert_eq!(scripted_renderer_container_width("timeline"), 800);
    }

    #[test]
    fn error_uses_the_scripted_renderer_to_capture_the_upstream_fallback_svg() {
        assert!(captures_parse_error_svg("error"));
        assert_eq!(scripted_renderer_background_color("error"), "");
        assert!(!captures_parse_error_svg("state"));
        assert_eq!(scripted_renderer_background_color("sequence"), "white");
    }

    #[test]
    fn imported_negative_fixtures_require_an_exact_family_and_stem() {
        for (diagram, stem) in [
            ("packet", "upstream_docs_packet_bits_syntax_v11_7_0_002"),
            ("packet", "upstream_docs_packet_syntax_001"),
            ("radar", "upstream_docs_radar_axis_007"),
            ("radar", "upstream_docs_radar_curve_008"),
            ("radar", "upstream_docs_radar_examples_005"),
            ("radar", "upstream_docs_radar_options_009"),
            ("radar", "upstream_docs_radar_title_006"),
            (
                "treemap",
                "upstream_treemap_classdef_and_css_compiled_styles_db",
            ),
        ] {
            assert!(super::fixture_captures_parse_error_svg(diagram, stem));
            assert!(!super::fixture_captures_parse_error_svg("sequence", stem));
            assert!(
                !captures_parse_error_svg(diagram),
                "audits must reject errors"
            );
        }
        assert!(!super::fixture_captures_parse_error_svg(
            "packet",
            "new_invalid_fixture"
        ));
        assert!(!super::fixture_captures_parse_error_svg(
            "radar",
            "upstream_docs_radar_axis_007_new"
        ));
    }

    #[test]
    fn missing_or_invalid_temporary_svg_never_reuses_the_existing_output() {
        let root = unique_test_root("upstream-svg-temp-reuse");
        fs::create_dir_all(&root).expect("create test root");
        let out_path = root.join("baseline.svg");
        fs::write(&out_path, r#"<svg id="old"/>"#).expect("write existing baseline");

        let missing_temp = unique_test_svg_temp_path(&root, &out_path);
        let missing_error = validate_and_promote_upstream_svg_temp(&missing_temp, &out_path)
            .expect_err("missing temporary output must fail");
        assert!(missing_error.contains("did not produce temporary SVG"));
        assert_eq!(
            fs::read_to_string(&out_path).expect("read existing baseline"),
            r#"<svg id="old"/>"#
        );

        let invalid_temp = unique_test_svg_temp_path(&root, &out_path);
        fs::write(&invalid_temp, "not svg").expect("write invalid temporary output");
        let invalid_error = validate_and_promote_upstream_svg_temp(&invalid_temp, &out_path)
            .expect_err("non-SVG temporary output must fail");
        assert!(invalid_error.contains("not an SVG document"));
        assert!(!invalid_temp.exists());
        assert_eq!(
            fs::read_to_string(&out_path).expect("read existing baseline"),
            r#"<svg id="old"/>"#
        );

        remove_test_root(&root);
    }

    #[test]
    fn validated_temporary_svg_replaces_the_existing_output_and_is_cleaned() {
        let root = unique_test_root("upstream-svg-temp-promote");
        fs::create_dir_all(&root).expect("create test root");
        let out_path = root.join("baseline.svg");
        fs::write(&out_path, r#"<svg id="old"/>"#).expect("write existing baseline");
        let temp_path = unique_test_svg_temp_path(&root, &out_path);
        fs::write(&temp_path, r#"<svg id="new"><g/></svg>"#).expect("write temporary SVG");

        validate_and_promote_upstream_svg_temp(&temp_path, &out_path)
            .expect("valid temporary SVG is promoted");

        assert_eq!(
            fs::read_to_string(&out_path).expect("read promoted baseline"),
            r#"<svg id="new"><g/></svg>"#
        );
        assert!(!temp_path.exists());
        remove_test_root(&root);
    }

    #[test]
    fn upstream_svg_batch_deletes_excluded_output_after_metadata_commit() {
        let root = unique_test_root("upstream-svg-batch-delete");
        fs::create_dir_all(&root).expect("create test root");
        let deleted_out = root.join("excluded.svg");
        fs::write(&deleted_out, r#"<svg id="old"/>"#).expect("write excluded baseline");

        promote_upstream_svg_batch(&[], std::slice::from_ref(&deleted_out), || Ok(()))
            .expect("committed deletion should succeed");

        assert!(!deleted_out.exists());
        assert!(fs::read_dir(&root).expect("read test root").all(|entry| {
            !entry
                .expect("read directory entry")
                .file_name()
                .to_string_lossy()
                .ends_with(".backup")
        }));
        remove_test_root(&root);
    }

    #[test]
    fn full_generation_deletes_orphan_svg_before_metadata_commit() {
        let root = unique_test_root("upstream-svg-full-orphan-commit");
        let fixtures_dir = root.join("fixtures");
        let out_dir = root.join("upstream");
        fs::create_dir_all(&fixtures_dir).expect("create fixture directory");
        fs::create_dir_all(&out_dir).expect("create output directory");
        fs::write(
            fixtures_dir.join("current.mmd"),
            "flowchart TD\n  A --> B\n",
        )
        .expect("write current fixture");
        fs::write(
            fixtures_dir.join("upstream_flow_text_ellipse_vertex_parser_only_spec.mmd"),
            "flowchart TD\n  A --> B\n",
        )
        .expect("write excluded fixture");
        let mut snapshots = crate::cmd::capture_upstream_svg_fixture_selection(
            &root.join("snapshot-staging"),
            "flowchart",
            &fixtures_dir,
            None,
        )
        .expect("capture complete fixture selection");

        let current_out = out_dir.join("current.svg");
        let excluded_out = out_dir.join("upstream_flow_text_ellipse_vertex_parser_only_spec.svg");
        let orphan_out = out_dir.join("deleted-fixture.svg");
        fs::write(&current_out, r#"<svg id="current-old"/>"#).expect("write current baseline");
        fs::write(&excluded_out, r#"<svg id="excluded-old"/>"#).expect("write excluded baseline");
        fs::write(&orphan_out, r#"<svg id="orphan-old"/>"#).expect("write orphan baseline");
        let current_temp = unique_test_svg_temp_path(&root, &current_out);
        fs::write(&current_temp, r#"<svg id="current-new"/>"#).expect("write replacement baseline");
        let pending = [PendingUpstreamSvg {
            temp_path: current_temp,
            out_path: current_out.clone(),
        }];
        let deletions = crate::cmd::collect_upstream_svg_generation_deletions(
            &out_dir,
            snapshots.renderable(),
            snapshots.excluded(),
            true,
        )
        .expect("collect full-generation deletions");

        promote_upstream_svg_batch(&pending, &deletions, || {
            assert!(!excluded_out.exists(), "excluded output must be staged");
            assert!(!orphan_out.exists(), "orphan output must be staged");
            assert_eq!(
                fs::read_to_string(&current_out).expect("read promoted baseline"),
                r#"<svg id="current-new"/>"#
            );
            Ok(())
        })
        .expect("metadata commit accepts the exact full corpus");

        assert!(!excluded_out.exists());
        assert!(!orphan_out.exists());
        snapshots.cleanup().expect("clean fixture snapshots");
        remove_test_root(&root);
    }

    #[test]
    fn full_generation_restores_orphan_svg_when_metadata_commit_fails() {
        let root = unique_test_root("upstream-svg-full-orphan-rollback");
        let fixtures_dir = root.join("fixtures");
        let out_dir = root.join("upstream");
        fs::create_dir_all(&fixtures_dir).expect("create fixture directory");
        fs::create_dir_all(&out_dir).expect("create output directory");
        fs::write(
            fixtures_dir.join("renamed.mmd"),
            "flowchart TD\n  A --> B\n",
        )
        .expect("write renamed fixture");
        let mut snapshots = crate::cmd::capture_upstream_svg_fixture_selection(
            &root.join("snapshot-staging"),
            "probe",
            &fixtures_dir,
            None,
        )
        .expect("capture complete fixture selection");

        let current_out = out_dir.join("renamed.svg");
        let orphan_out = out_dir.join("old-name.svg");
        let manifest_path = out_dir.join("_baseline-manifest.json");
        fs::write(&current_out, r#"<svg id="current-old"/>"#).expect("write current baseline");
        fs::write(&orphan_out, r#"<svg id="orphan-old"/>"#).expect("write orphan baseline");
        fs::write(&manifest_path, "previous manifest\n").expect("write previous manifest");
        let current_temp = unique_test_svg_temp_path(&root, &current_out);
        fs::write(&current_temp, r#"<svg id="current-new"/>"#).expect("write replacement baseline");
        let pending = [PendingUpstreamSvg {
            temp_path: current_temp.clone(),
            out_path: current_out.clone(),
        }];
        let deletions = crate::cmd::collect_upstream_svg_generation_deletions(
            &out_dir,
            snapshots.renderable(),
            snapshots.excluded(),
            true,
        )
        .expect("collect full-generation deletions");

        let error = promote_upstream_svg_batch(&pending, &deletions, || {
            assert!(!orphan_out.exists(), "orphan deletion precedes metadata");
            assert_eq!(
                fs::read_to_string(&current_out).expect("read promoted baseline"),
                r#"<svg id="current-new"/>"#
            );
            assert_eq!(
                fs::read_to_string(&manifest_path).expect("read previous manifest"),
                "previous manifest\n"
            );
            Err("metadata commit rejected orphan cleanup".to_string())
        })
        .expect_err("metadata failure must roll back SVG promotion and deletion");

        assert!(error.contains("metadata commit rejected orphan cleanup"));
        assert_eq!(
            fs::read_to_string(&current_out).expect("read restored current baseline"),
            r#"<svg id="current-old"/>"#
        );
        assert_eq!(
            fs::read_to_string(&orphan_out).expect("read restored orphan baseline"),
            r#"<svg id="orphan-old"/>"#
        );
        assert_eq!(
            fs::read_to_string(&manifest_path).expect("read unchanged manifest"),
            "previous manifest\n"
        );
        assert!(!current_temp.exists());
        assert!(
            fs::read_dir(&out_dir)
                .expect("read output directory")
                .all(|entry| {
                    !entry
                        .expect("read output entry")
                        .file_name()
                        .to_string_lossy()
                        .ends_with(".backup")
                })
        );
        snapshots.cleanup().expect("clean fixture snapshots");
        remove_test_root(&root);
    }

    #[test]
    fn temporary_svg_batch_is_all_or_nothing_when_any_output_is_invalid() {
        let root = unique_test_root("upstream-svg-batch-validation");
        fs::create_dir_all(&root).expect("create test root");
        let first_out = root.join("first.svg");
        let second_out = root.join("second.svg");
        fs::write(&first_out, r#"<svg id="first-old"/>"#).expect("write first baseline");
        fs::write(&second_out, r#"<svg id="second-old"/>"#).expect("write second baseline");

        let first_temp = unique_test_svg_temp_path(&root, &first_out);
        let second_temp = unique_test_svg_temp_path(&root, &second_out);
        fs::write(&first_temp, r#"<svg id="first-new"/>"#).expect("write first temp");
        fs::write(&second_temp, "not svg").expect("write invalid second temp");
        let pending = [
            PendingUpstreamSvg {
                temp_path: first_temp.clone(),
                out_path: first_out.clone(),
            },
            PendingUpstreamSvg {
                temp_path: second_temp.clone(),
                out_path: second_out.clone(),
            },
        ];

        let error = promote_upstream_svg_batch(&pending, &[], || Ok(()))
            .expect_err("one invalid output rejects the whole batch");

        assert!(error.contains("not an SVG document"), "{error}");
        assert_eq!(
            fs::read_to_string(&first_out).expect("read first baseline"),
            r#"<svg id="first-old"/>"#
        );
        assert_eq!(
            fs::read_to_string(&second_out).expect("read second baseline"),
            r#"<svg id="second-old"/>"#
        );
        assert!(!first_temp.exists());
        assert!(!second_temp.exists());
        remove_test_root(&root);
    }

    #[test]
    fn temporary_svg_batch_rolls_back_when_metadata_commit_fails() {
        let root = unique_test_root("upstream-svg-batch-metadata");
        fs::create_dir_all(&root).expect("create test root");
        let first_out = root.join("first.svg");
        let second_out = root.join("second.svg");
        let deleted_out = root.join("excluded.svg");
        fs::write(&first_out, r#"<svg id="first-old"/>"#).expect("write first baseline");
        fs::write(&second_out, r#"<svg id="second-old"/>"#).expect("write second baseline");
        fs::write(&deleted_out, r#"<svg id="excluded-old"/>"#).expect("write excluded baseline");

        let first_temp = unique_test_svg_temp_path(&root, &first_out);
        let second_temp = unique_test_svg_temp_path(&root, &second_out);
        fs::write(&first_temp, r#"<svg id="first-new"/>"#).expect("write first temp");
        fs::write(&second_temp, r#"<svg id="second-new"/>"#).expect("write second temp");
        let pending = [
            PendingUpstreamSvg {
                temp_path: first_temp.clone(),
                out_path: first_out.clone(),
            },
            PendingUpstreamSvg {
                temp_path: second_temp.clone(),
                out_path: second_out.clone(),
            },
        ];

        let error =
            promote_upstream_svg_batch(&pending, std::slice::from_ref(&deleted_out), || {
                assert!(
                    !deleted_out.exists(),
                    "deletion must precede metadata commit"
                );
                Err("metadata commit rejected".to_string())
            })
            .expect_err("metadata failure rolls back SVG promotion");

        assert!(error.contains("metadata commit rejected"), "{error}");
        assert_eq!(
            fs::read_to_string(&first_out).expect("read first baseline"),
            r#"<svg id="first-old"/>"#
        );
        assert_eq!(
            fs::read_to_string(&second_out).expect("read second baseline"),
            r#"<svg id="second-old"/>"#
        );
        assert_eq!(
            fs::read_to_string(&deleted_out).expect("read restored excluded baseline"),
            r#"<svg id="excluded-old"/>"#
        );
        assert!(!first_temp.exists());
        assert!(!second_temp.exists());
        assert!(fs::read_dir(&root).expect("read test root").all(|entry| {
            !entry
                .expect("read directory entry")
                .file_name()
                .to_string_lossy()
                .ends_with(".backup")
        }));
        remove_test_root(&root);
    }

    #[test]
    fn temporary_svg_batch_rolls_back_when_promotion_fails_mid_batch() {
        let root = unique_test_root("upstream-svg-batch-promotion");
        fs::create_dir_all(&root).expect("create test root");
        let first_out = root.join("first.svg");
        let second_out = root.join("second.svg");
        let deleted_out = root.join("excluded.svg");
        fs::write(&first_out, r#"<svg id="first-old"/>"#).expect("write first baseline");
        fs::write(&second_out, r#"<svg id="second-old"/>"#).expect("write second baseline");
        fs::write(&deleted_out, r#"<svg id="excluded-old"/>"#).expect("write excluded baseline");

        let shared_temp = unique_test_svg_temp_path(&root, &first_out);
        fs::write(&shared_temp, r#"<svg id="new"/>"#).expect("write shared temp");
        let pending = [
            PendingUpstreamSvg {
                temp_path: shared_temp.clone(),
                out_path: first_out.clone(),
            },
            PendingUpstreamSvg {
                temp_path: shared_temp.clone(),
                out_path: second_out.clone(),
            },
        ];
        let metadata_committed = std::cell::Cell::new(false);

        let error =
            promote_upstream_svg_batch(&pending, std::slice::from_ref(&deleted_out), || {
                metadata_committed.set(true);
                Ok(())
            })
            .expect_err("the reused temp path must fail on the second promotion");

        assert!(
            error.contains("failed to promote temporary upstream SVG"),
            "{error}"
        );
        assert!(!metadata_committed.get());
        assert_eq!(
            fs::read_to_string(&first_out).expect("read first baseline"),
            r#"<svg id="first-old"/>"#
        );
        assert_eq!(
            fs::read_to_string(&second_out).expect("read second baseline"),
            r#"<svg id="second-old"/>"#
        );
        assert_eq!(
            fs::read_to_string(&deleted_out).expect("read restored excluded baseline"),
            r#"<svg id="excluded-old"/>"#
        );
        assert!(!shared_temp.exists());
        assert!(fs::read_dir(&root).expect("read test root").all(|entry| {
            !entry
                .expect("read directory entry")
                .file_name()
                .to_string_lossy()
                .ends_with(".backup")
        }));
        remove_test_root(&root);
    }

    #[test]
    fn upstream_svg_family_lock_serializes_writers() {
        let root = unique_test_root("upstream-svg-family-lock");
        fs::create_dir_all(&root).expect("create lock output directory");
        let first = acquire_upstream_svg_family_lock(&root).expect("acquire first family lock");

        let blocked =
            acquire_upstream_svg_family_lock_with_timeout(&root, Duration::from_millis(50))
                .expect_err("a second writer must not enter the same family transaction");
        assert!(
            blocked.to_string().contains("timed out waiting"),
            "{blocked}"
        );

        drop(first);
        acquire_upstream_svg_family_lock_with_timeout(&root, Duration::from_secs(1))
            .expect("released family lock should be reusable");
        remove_test_root(&root);
    }

    #[test]
    fn bounded_fixture_jobs_preserve_failure_order_and_limit_concurrency() {
        let fixtures: Vec<usize> = (0..12).collect();
        let active = AtomicUsize::new(0);
        let max_active = AtomicUsize::new(0);
        let jobs = std::num::NonZeroUsize::new(3).expect("non-zero jobs");

        let results = map_bounded_in_order(&fixtures, jobs, |fixture| {
            let current = active.fetch_add(1, Ordering::SeqCst) + 1;
            max_active.fetch_max(current, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(
                ((12 - *fixture) % 4 + 1) as u64 * 3,
            ));
            active.fetch_sub(1, Ordering::SeqCst);
            fixture
                .is_multiple_of(2)
                .then(|| format!("fixture-{fixture} failed"))
        });
        let failures: Vec<_> = results.into_iter().flatten().collect();

        assert_eq!(
            failures,
            [
                "fixture-0 failed",
                "fixture-2 failed",
                "fixture-4 failed",
                "fixture-6 failed",
                "fixture-8 failed",
                "fixture-10 failed",
            ]
        );
        assert!(max_active.load(Ordering::SeqCst) <= jobs.get());
        assert!(
            max_active.load(Ordering::SeqCst) >= 2,
            "the test should exercise concurrent workers"
        );
    }

    #[test]
    fn upstream_svg_check_output_is_unique_and_starts_empty() {
        let target_root = unique_test_root("upstream-svg-check-output");
        let first = create_upstream_svg_check_output_root(&target_root).expect("first check root");
        let first_path = first.path().to_path_buf();
        fs::write(first.path().join("stale.svg"), "stale").expect("write stale marker");

        let second =
            create_upstream_svg_check_output_root(&target_root).expect("second check root");
        let second_path = second.path().to_path_buf();

        assert_ne!(first.path(), second.path());
        assert!(second.path().is_dir());
        assert!(
            fs::read_dir(second.path())
                .expect("read second check root")
                .next()
                .is_none(),
            "a new upstream SVG check must not see artifacts from an earlier run"
        );

        first
            .finish(Ok::<_, XtaskError>(()))
            .expect("clean successful check output");
        let expected_failure = XtaskError::UpstreamSvgFailed("expected check failure".to_string());
        let failure = second
            .finish::<()>(Err(expected_failure))
            .expect_err("preserve the check failure after cleanup");
        assert!(failure.to_string().contains("expected check failure"));
        assert!(!first_path.exists());
        assert!(!second_path.exists());
        remove_test_root(&target_root);
    }

    #[test]
    fn abandoned_upstream_svg_check_output_is_removed_on_drop() {
        let target_root = unique_test_root("upstream-svg-check-output-drop");
        let output = create_upstream_svg_check_output_root(&target_root).expect("check root");
        let path = output.path().to_path_buf();
        fs::write(path.join("large-corpus.bin"), vec![0_u8; 1024 * 1024])
            .expect("write owned corpus marker");

        drop(output);

        assert!(!path.exists());
        remove_test_root(&target_root);
    }

    #[test]
    fn requirement_font_precedence_fixture_always_uses_strict_fresh_render_check() {
        for (check_dom, requested_mode) in [(false, DomMode::Structure), (true, DomMode::Parity)] {
            assert_eq!(
                upstream_svg_check_dom_mode(
                    "requirement",
                    REQUIREMENT_FONT_PRECEDENCE_FIXTURE,
                    check_dom,
                    requested_mode,
                ),
                Some(DomMode::Strict)
            );
        }

        assert_eq!(
            upstream_svg_check_dom_mode("requirement", "basic", false, DomMode::Strict,),
            Some(DomMode::Structure)
        );
        assert_eq!(
            upstream_svg_check_dom_mode("sequence", "basic", false, DomMode::Strict,),
            None
        );
    }

    #[test]
    fn mermaid_cli_install_validation_rejects_stale_mermaid_and_cli_versions() {
        let tools_root = unique_test_root("mermaid-cli-install");
        write_mermaid_cli_install_fixture(&tools_root, "11.16.0", "11.15.0");

        let stale_mermaid =
            validate_mermaid_cli_install(&tools_root).expect_err("stale Mermaid must fail");
        let stale_mermaid = stale_mermaid.to_string();
        assert!(stale_mermaid.contains("mermaid"));
        assert!(stale_mermaid.contains("11.15.0"));
        assert!(stale_mermaid.contains("11.16.0"));

        write_mermaid_cli_install_fixture(&tools_root, "11.15.0", "11.16.0");
        let stale_cli = validate_mermaid_cli_install(&tools_root).expect_err("stale CLI must fail");
        let stale_cli = stale_cli.to_string();
        assert!(stale_cli.contains("@mermaid-js/mermaid-cli"));
        assert!(stale_cli.contains("11.15.0"));
        assert!(stale_cli.contains("11.16.0"));

        write_mermaid_cli_install_fixture(&tools_root, "11.16.0", "11.16.0");
        let entry =
            validate_mermaid_cli_install(&tools_root).expect("matching install should pass");
        assert_eq!(
            entry,
            tools_root.join("node_modules/@mermaid-js/mermaid-cli/src/cli.js")
        );
        #[cfg(windows)]
        assert!(
            !entry.to_string_lossy().starts_with(r"\\?\"),
            "Node entry points must not use a Windows verbatim path: {}",
            entry.display()
        );
        assert!(
            !tools_root.join("node_modules/.bin").exists(),
            "validation must not depend on an npm-generated shim"
        );
        remove_test_root(&tools_root);
    }

    #[test]
    fn mermaid_cli_install_validation_rejects_an_entry_outside_the_package_tree() {
        let tools_root = unique_test_root("mermaid-cli-entry-containment");
        write_mermaid_cli_install_fixture(&tools_root, "11.16.0", "11.16.0");
        let outside_entry = tools_root.join("outside.js");
        fs::write(&outside_entry, "#!/usr/bin/env node\n").expect("write outside entry");
        let manifest_path = tools_root.join("node_modules/@mermaid-js/mermaid-cli/package.json");
        fs::write(
            &manifest_path,
            serde_json::to_vec(&json!({
                "name": "@mermaid-js/mermaid-cli",
                "version": "11.16.0",
                "bin": { "mmdc": "../../../outside.js" }
            }))
            .expect("serialize escaping CLI package manifest"),
        )
        .expect("write escaping CLI package manifest");

        let error = validate_mermaid_cli_install(&tools_root)
            .expect_err("an entry outside the fingerprinted package must fail");

        assert!(error.to_string().contains("inside"), "{error}");
        remove_test_root(&tools_root);
    }

    fn render_probe_fixture() -> (
        tempfile::TempDir,
        UpstreamSvgRenderProbe,
        BTreeMap<String, String>,
    ) {
        let temporary = tempfile::tempdir().expect("temporary render probe root");
        let root = temporary.path();
        let browser_executable = root.join("chrome.exe");
        fs::write(&browser_executable, b"test browser").expect("write browser executable");
        let runtime_artifact_path = root.join("runtime.js");
        let runtime_bytes = b"test owned runtime";
        fs::write(&runtime_artifact_path, runtime_bytes).expect("write owned runtime");
        let runtime_package_roots = UpstreamSvgRuntimePackageRoots {
            mermaid: root.join("node_modules/mermaid"),
            mermaid_cli: root.join("node_modules/@mermaid-js/mermaid-cli"),
            dompurify: root.join("node_modules/dompurify"),
            compiler: root.join("node_modules/esbuild"),
        };
        let mut selected_hashes = BTreeMap::new();
        for (name, path, version) in [
            ("mermaid", &runtime_package_roots.mermaid, "12.0.0"),
            (
                "@mermaid-js/mermaid-cli",
                &runtime_package_roots.mermaid_cli,
                "12.0.0",
            ),
            (
                "dompurify",
                &runtime_package_roots.dompurify,
                PINNED_DOMPURIFY_VERSION,
            ),
            ("esbuild", &runtime_package_roots.compiler, "0.28.1"),
        ] {
            write_package_manifest(&path.join("package.json"), name, version);
            selected_hashes.insert(
                name.to_string(),
                upstream_svg_package_tree_sha256(path).expect("hash runtime package"),
            );
        }
        let render_environment = crate::cmd::UpstreamSvgRenderEnvironment {
            browser: crate::cmd::UpstreamSvgBrowserEnvironment {
                product: "Chrome".to_string(),
                version: "131.0.6778.204".to_string(),
                revision: "@revision".to_string(),
                locale: "en-US".to_string(),
                timezone: "UTC".to_string(),
            },
            puppeteer: crate::cmd::UpstreamSvgPuppeteerEnvironment {
                version: "23.11.1".to_string(),
            },
            operating_system: crate::cmd::UpstreamSvgOperatingSystemEnvironment {
                platform: "win32".to_string(),
                arch: "x64".to_string(),
                release: "test".to_string(),
            },
            mermaid_runtime: crate::cmd::UpstreamSvgRuntimeEnvironment {
                mermaid_version: "12.0.0".to_string(),
                dompurify_version: PINNED_DOMPURIFY_VERSION.to_string(),
                compiler_version: "0.28.1".to_string(),
                artifact_sha256: crate::util::sha256_hex(runtime_bytes),
                dompurify_package_sha256: selected_hashes["dompurify"].clone(),
                compiler_package_sha256: selected_hashes["esbuild"].clone(),
                mermaid_package_sha256: selected_hashes["mermaid"].clone(),
                mermaid_cli_package_sha256: selected_hashes["@mermaid-js/mermaid-cli"].clone(),
            },
            font_probe: crate::cmd::UpstreamSvgFontProbeEnvironment {
                revision: "mermaid-font-probe-v1".to_string(),
                sha256: "a".repeat(64),
            },
        };
        let probe = UpstreamSvgRenderProbe {
            render_environment,
            browser_executable,
            runtime_package_roots,
            runtime_artifact_path,
            sanitizer_probe_calls: 13,
            sanitizer_probe_removed_event: true,
            selected_package_hashes: selected_hashes.clone(),
            tools_root: root.to_path_buf(),
        };
        (temporary, probe, selected_hashes)
    }

    #[test]
    fn render_probe_requires_real_browser_and_matching_runtime_versions() {
        let (_temporary, probe, selected_hashes) = render_probe_fixture();
        validate_upstream_svg_render_probe(probe.clone(), "12.0.0", "0.28.1", &selected_hashes)
            .expect("the selected runtime and a real executable are valid");

        for field in ["mermaid", "dompurify", "esbuild"] {
            let mut stale = probe.clone();
            let runtime = &mut stale.render_environment.mermaid_runtime;
            match field {
                "mermaid" => runtime.mermaid_version = "11.16.0".to_string(),
                "dompurify" => runtime.dompurify_version = "3.4.12".to_string(),
                "esbuild" => runtime.compiler_version = "0.28.0".to_string(),
                _ => unreachable!(),
            }
            let error =
                validate_upstream_svg_render_probe(stale, "12.0.0", "0.28.1", &selected_hashes)
                    .expect_err("a stale loaded runtime must fail");
            assert!(
                error.to_string().contains("unexpected runtime versions"),
                "{field}: {error}"
            );
        }

        let mut modified = selected_hashes.clone();
        modified.insert("dompurify".to_string(), "0".repeat(64));
        let error =
            validate_upstream_svg_render_probe(probe.clone(), "12.0.0", "0.28.1", &modified)
                .expect_err("same-version modified runtime content must fail");
        assert!(error.to_string().contains("package content"));

        let mut missing = probe;
        missing.browser_executable = missing.browser_executable.with_file_name("missing.exe");
        let error =
            validate_upstream_svg_render_probe(missing, "12.0.0", "0.28.1", &selected_hashes)
                .expect_err("a missing browser executable must fail");
        assert!(error.to_string().contains("invalid browser executable"));
    }

    #[test]
    fn render_probe_requires_the_selected_sanitizer_to_remove_html_events() {
        let (_temporary, probe, selected_hashes) = render_probe_fixture();
        for (calls, removed_event) in [(0, true), (13, false)] {
            let mut unproven = probe.clone();
            unproven.sanitizer_probe_calls = calls;
            unproven.sanitizer_probe_removed_event = removed_event;
            let error =
                validate_upstream_svg_render_probe(unproven, "12.0.0", "0.28.1", &selected_hashes)
                    .expect_err("a version string alone cannot prove sanitizer execution");
            assert!(
                error
                    .to_string()
                    .contains("did not prove the selected DOMPurify")
            );
        }
    }

    #[test]
    fn runtime_package_drift_after_probe_rejects_the_attestation() {
        for package_name in ["mermaid", "@mermaid-js/mermaid-cli", "dompurify", "esbuild"] {
            let (_temporary, probe, _) = render_probe_fixture();
            assert_eq!(
                probe
                    .verified_render_environment()
                    .expect("unchanged package trees are valid"),
                probe.render_environment,
            );
            let package_root = probe
                .runtime_packages()
                .into_iter()
                .find(|(name, _, _)| *name == package_name)
                .expect("find selected package")
                .1;
            fs::write(package_root.join("changed.js"), b"changed package content")
                .expect("mutate runtime package after probe");
            let error = probe
                .verified_render_environment()
                .expect_err("runtime package drift must reject the attestation");
            assert!(error.to_string().contains("content drift"), "{error}");
            assert!(error.to_string().contains(package_name), "{error}");
        }
    }

    #[test]
    fn selected_companion_drift_is_rechecked_after_runtime_preparation() {
        let (_temporary, mut probe, _) = render_probe_fixture();
        let package = "@mermaid-js/layout-tidy-tree";
        let companion_root = probe.tools_root.join("node_modules").join(package);
        write_package_manifest(&companion_root.join("package.json"), package, "0.2.1");
        probe.selected_package_hashes.insert(
            package.to_string(),
            upstream_svg_package_tree_sha256(&companion_root).expect("hash selected companion"),
        );
        probe
            .verified_render_environment()
            .expect("unchanged companion is valid");
        fs::write(companion_root.join("changed.js"), b"changed layout")
            .expect("mutate companion after runtime preparation");
        let error = probe
            .verified_render_environment()
            .expect_err("a self-contained artifact cannot conceal companion source drift");
        assert!(error.to_string().contains(package), "{error}");
    }

    #[test]
    fn runtime_artifact_drift_after_probe_rejects_rendering_and_attestation() {
        let (_temporary, probe, selected_hashes) = render_probe_fixture();
        let input = upstream_svg_render_input(
            "flowchart",
            Path::new("input.mmd"),
            Path::new("output.svg"),
            Path::new("config.json"),
            "fixture",
            &probe,
        );
        assert_eq!(
            input["runtime_artifact_path"],
            probe.runtime_artifact_path.display().to_string()
        );
        assert_eq!(
            input["runtime_artifact_sha256"],
            probe.render_environment.mermaid_runtime.artifact_sha256
        );
        fs::write(&probe.runtime_artifact_path, b"replaced artifact").expect("mutate artifact");
        let error = probe
            .verified_render_environment()
            .expect_err("artifact drift must reject attestation");
        assert!(
            error.to_string().contains("runtime artifact changed after"),
            "{error}"
        );
        validate_upstream_svg_render_probe(probe, "12.0.0", "0.28.1", &selected_hashes)
            .expect_err("a replaced artifact must also reject initial probe validation");
    }
}
