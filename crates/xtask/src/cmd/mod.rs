pub(crate) mod admission;
pub(crate) mod artifact_profiles;
pub(crate) mod audit;
#[cfg(feature = "render-parity")]
pub(crate) mod binding_contract;
pub(crate) mod capability_surface;
pub(crate) mod ci;
pub(crate) mod compare;
pub(crate) mod cypress_collector;
pub(crate) mod cypress_corpus;
pub(crate) mod debug;
pub(crate) mod default_config;
pub(crate) mod editor_analysis_config;
pub(crate) mod editor_language_contract;
pub(crate) mod editor_rename_policy;
pub(crate) mod feature_matrix;
pub(crate) mod fixtures;
pub(crate) mod flowchart_elk_corpus;
pub(crate) mod generate;
pub(crate) mod import;
pub(crate) mod mermaid_reference;
pub(crate) mod native_abi;
pub(crate) mod parser_differential;
pub(crate) mod paths;
pub(crate) mod playground_ascii_capabilities;
#[cfg(feature = "render-parity")]
pub(crate) mod playground_catalog;
#[cfg(feature = "wasm-host")]
pub(crate) mod profile_budget;
#[cfg(feature = "render-parity")]
pub(crate) mod resource_contract;
pub(crate) mod snapshots;
pub(crate) mod text_measurement;
pub(crate) mod theme_contract;
pub(crate) mod theme_snapshot;
pub(crate) mod timestamps;
#[cfg(feature = "wasm-host")]
pub(crate) mod typst_artifact;
#[cfg(feature = "wasm-host")]
pub(crate) mod typst_package;
#[cfg(feature = "wasm-host")]
pub(crate) mod typst_plugin_smoke;
pub(crate) mod typst_profiles;
pub(crate) mod upstream_mmd_corpus;
pub(crate) mod upstream_svg_policy;
pub(crate) mod upstream_svg_provenance;
pub(crate) mod upstream_svg_support;
#[cfg(feature = "render-parity")]
pub(crate) mod verify;
pub(crate) mod wasm_build_lock;
#[cfg(feature = "wasm-host")]
pub(crate) mod wasm_module_surface;
pub(crate) mod wasm_size_matrix;
pub(crate) mod web_catalog;

use crate::XtaskError;
use serde_json::{Map as JsonMap, Value as JsonValue};
use std::fs;
use std::path::Path;
#[cfg(feature = "render-parity")]
use std::process::Command;

#[cfg(feature = "render-parity")]
struct VerificationPython {
    program: &'static str,
    launcher_args: &'static [&'static str],
}

#[cfg(feature = "render-parity")]
impl VerificationPython {
    #[cfg(windows)]
    fn resolve(workspace_root: &Path) -> Result<Self, XtaskError> {
        // The verification scripts depend on tomllib.
        Self::resolve_windows(|candidate| {
            candidate
                .command(workspace_root)
                .args([
                    "-c",
                    "import sys, tomllib; sys.stdout.write('merman-xtask-python')",
                ])
                .output()
                .is_ok_and(|output| {
                    output.status.success() && output.stdout.ends_with(b"merman-xtask-python")
                })
        })
    }

    #[cfg(not(windows))]
    fn resolve(_: &Path) -> Result<Self, XtaskError> {
        Ok(Self {
            program: "python3",
            launcher_args: &[],
        })
    }

    #[cfg(any(windows, test))]
    fn resolve_windows(probe: impl FnMut(&Self) -> bool) -> Result<Self, XtaskError> {
        [
            Self {
                program: "python",
                launcher_args: &[],
            },
            Self {
                program: "py",
                launcher_args: &["-3"],
            },
            Self {
                program: "python3",
                launcher_args: &[],
            },
        ]
        .into_iter()
        .find(probe)
        .ok_or_else(|| {
            XtaskError::VerifyFailed(
                "no runnable Python with tomllib (tried python, py -3, and python3)".into(),
            )
        })
    }

    fn command(&self, workspace_root: &Path) -> Command {
        let mut command = Command::new(self.program);
        command
            .args(self.launcher_args)
            .arg("-B")
            .current_dir(workspace_root);
        command
    }
}

pub(crate) use crate::generated::mermaid_reference::*;
pub(crate) use admission::*;
pub(crate) use artifact_profiles::*;
pub(crate) use audit::*;
#[cfg(feature = "render-parity")]
pub(crate) use binding_contract::*;
pub(crate) use capability_surface::*;
pub(crate) use compare::*;
pub(crate) use cypress_collector::*;
pub(crate) use cypress_corpus::*;
pub(crate) use debug::*;
pub(crate) use default_config::*;
#[cfg(feature = "render-parity")]
pub(crate) use editor_language_contract::verify_editor_language_contract_artifacts;
pub(crate) use editor_language_contract::{
    gen_editor_language_contract, verify_editor_language_contract,
};
pub(crate) use feature_matrix::*;
pub(crate) use fixtures::*;
pub(crate) use flowchart_elk_corpus::*;
pub(crate) use generate::*;
pub(crate) use import::*;
pub(crate) use mermaid_reference::*;
pub(crate) use native_abi::*;
pub(crate) use paths::*;
pub(crate) use playground_ascii_capabilities::*;
#[cfg(feature = "render-parity")]
pub(crate) use playground_catalog::*;
#[cfg(feature = "render-parity")]
pub(crate) use resource_contract::*;
pub(crate) use snapshots::*;
pub(crate) use text_measurement::*;
pub(crate) use theme_contract::{gen_theme_contract, verify_theme_contract};
pub(crate) use theme_snapshot::*;
pub(crate) use typst_profiles::*;
pub(crate) use upstream_mmd_corpus::*;
pub(crate) use upstream_svg_policy::*;
pub(crate) use upstream_svg_provenance::*;
pub(crate) use upstream_svg_support::*;
#[cfg(feature = "render-parity")]
pub(crate) use verify::*;
pub(crate) use wasm_size_matrix::*;
pub(crate) use web_catalog::*;

fn sort_json_value_keys(value: &mut JsonValue) {
    match value {
        JsonValue::Object(object) => {
            for child in object.values_mut() {
                sort_json_value_keys(child);
            }
            let mut sorted = JsonMap::new();
            let mut keys = object.keys().cloned().collect::<Vec<_>>();
            keys.sort();
            for key in keys {
                if let Some(child) = object.remove(&key) {
                    sorted.insert(key, child);
                }
            }
            *object = sorted;
        }
        JsonValue::Array(values) => {
            for value in values {
                sort_json_value_keys(value);
            }
        }
        JsonValue::Null | JsonValue::Bool(_) | JsonValue::Number(_) | JsonValue::String(_) => {}
    }
}

fn write_pretty_json(path: &Path, value: &JsonValue) -> Result<(), XtaskError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|source| XtaskError::WriteFile {
        path: parent.display().to_string(),
        source,
    })?;
    let mut output = serde_json::to_string_pretty(value)?;
    output.push('\n');
    fs::write(path, output).map_err(|source| XtaskError::WriteFile {
        path: path.display().to_string(),
        source,
    })
}
