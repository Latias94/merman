pub(crate) mod admission;
pub(crate) mod architecture;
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
use std::process::{Command, Output};

const VENDORED_RENDER_PACKAGES: &[&str] = &[
    "merman-krilla",
    "merman-krilla-svg",
    "merman-resvg",
    "merman-usvg",
];

fn vendored_render_clippy_exclusions() -> impl Iterator<Item = &'static str> {
    VENDORED_RENDER_PACKAGES
        .iter()
        .flat_map(|&package| ["--exclude", package])
}

fn run_format_checks(
    workspace_root: &Path,
    cargo: &str,
    run_checked: &mut impl FnMut(&str, &mut Command) -> Result<(), XtaskError>,
) -> Result<(), XtaskError> {
    #[cfg(windows)]
    {
        let packages = artifact_profiles::load_workspace_packages(workspace_root, cargo, true)
            .map_err(XtaskError::VerifyFailed)?;
        for package in packages {
            let what = format!("cargo fmt --package {} --check", package.name);
            let mut command = Command::new(cargo);
            command
                .args(["fmt", "--package", &package.name, "--check"])
                .current_dir(workspace_root);
            run_checked(&what, &mut command)?;
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let mut command = Command::new(cargo);
        command
            .args(["fmt", "--all", "--check"])
            .current_dir(workspace_root);
        run_checked("cargo fmt --all --check", &mut command)
    }
}

struct VerificationPython {
    program: &'static str,
    launcher_args: &'static [&'static str],
}

impl VerificationPython {
    fn resolve(workspace_root: &Path) -> Result<Self, XtaskError> {
        Self::resolve_with_probe(workspace_root, cfg!(windows), |command| command.output())
    }

    fn resolve_with_probe(
        workspace_root: &Path,
        windows: bool,
        mut probe: impl FnMut(&mut Command) -> std::io::Result<Output>,
    ) -> Result<Self, XtaskError> {
        let (candidates, tried): (&[(&str, &[&str])], _) = if windows {
            (
                &[("python", &[]), ("py", &["-3"]), ("python3", &[])],
                "python, py -3, and python3",
            )
        } else {
            (&[("python3", &[]), ("python", &[])], "python3 and python")
        };
        candidates
            .iter()
            .map(|&(program, launcher_args)| Self {
                program,
                launcher_args,
            })
            .find(|candidate| {
                // The verification scripts depend on tomllib.
                probe(candidate.command(workspace_root).args([
                    "-c",
                    "import sys, tomllib; sys.stdout.write('merman-xtask-python')",
                ]))
                .is_ok_and(|output| {
                    output.status.success() && output.stdout.ends_with(b"merman-xtask-python")
                })
            })
            .ok_or_else(|| {
                XtaskError::VerifyFailed(format!("no runnable Python with tomllib (tried {tried})"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_python_discovery_rejects_aliases_and_preserves_launcher_arguments() {
        let programs = ["python", "py", "python3"];
        let workspace_root = Path::new("workspace");

        for (index, program) in programs.into_iter().enumerate() {
            let mut attempted = Vec::new();
            let python = VerificationPython::resolve_with_probe(workspace_root, true, |command| {
                let candidate = command.get_program().to_str().unwrap();
                attempted.push(candidate.to_owned());
                let mut expected_args = Vec::new();
                if candidate == "py" {
                    expected_args.push("-3");
                }
                expected_args.extend([
                    "-B",
                    "-c",
                    "import sys, tomllib; sys.stdout.write('merman-xtask-python')",
                ]);
                assert_eq!(command.get_current_dir(), Some(workspace_root));
                assert!(command.get_args().eq(expected_args));
                Ok(Output {
                    status: Default::default(),
                    stdout: if candidate == program {
                        b"merman-xtask-python".to_vec()
                    } else {
                        Vec::new()
                    },
                    stderr: Vec::new(),
                })
            })
            .unwrap();
            assert_eq!(attempted, programs[..=index]);

            let mut command = python.command(workspace_root);
            command.args(["scripts/ci_plan.py", "plan"]);
            let mut expected_args = Vec::new();
            if program == "py" {
                expected_args.push("-3");
            }
            expected_args.extend(["-B", "scripts/ci_plan.py", "plan"]);
            assert_eq!(command.get_program(), program);
            assert_eq!(command.get_current_dir(), Some(workspace_root));
            assert!(command.get_args().eq(expected_args));
        }
    }

    #[test]
    fn python_discovery_fails_when_no_candidate_runs() {
        let result = VerificationPython::resolve_with_probe(Path::new("workspace"), true, |_| {
            Err(std::io::ErrorKind::NotFound.into())
        });
        assert!(matches!(result, Err(XtaskError::VerifyFailed(_))));
    }

    #[cfg(windows)]
    fn formatting_workspace() -> tempfile::TempDir {
        let workspace = tempfile::tempdir().unwrap();
        fs::write(
            workspace.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"first\", \"second\"]\nresolver = \"3\"\n",
        )
        .unwrap();
        for package in ["first", "second"] {
            let dir = workspace.path().join(package);
            fs::create_dir_all(dir.join("src")).unwrap();
            fs::write(
                dir.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"
                ),
            )
            .unwrap();
            fs::write(dir.join("src/lib.rs"), "pub fn example() {}\n").unwrap();
        }
        workspace
    }

    #[cfg(windows)]
    #[test]
    fn windows_format_checks_cover_each_workspace_package_separately() {
        let workspace = formatting_workspace();
        let cargo = env!("CARGO");
        let mut packages = std::collections::BTreeSet::new();
        run_format_checks(workspace.path(), cargo, &mut |_, command| {
            assert_eq!(command.get_program(), cargo);
            assert_eq!(command.get_current_dir(), Some(workspace.path()));
            let args = command.get_args().collect::<Vec<_>>();
            assert_eq!(args.len(), 4);
            assert_eq!(args[0], "fmt");
            assert_eq!(args[1], "--package");
            assert_eq!(args[3], "--check");
            assert!(packages.insert(args[2].to_str().unwrap().to_owned()));
            Ok(())
        })
        .unwrap();
        assert_eq!(packages, ["first".into(), "second".into()].into());
    }

    #[cfg(windows)]
    #[test]
    fn windows_format_checks_use_selected_cargo_for_metadata() {
        let workspace = formatting_workspace();
        let missing_cargo = workspace.path().join("missing-cargo.exe");
        let result = run_format_checks(
            workspace.path(),
            missing_cargo.to_str().unwrap(),
            &mut |_, _| panic!("formatting cannot run when the selected Cargo cannot run metadata"),
        );
        assert!(
            matches!(result, Err(XtaskError::VerifyFailed(message)) if message.contains("cannot execute") && message.contains("missing-cargo.exe"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_format_checks_propagate_package_failure() {
        let workspace = formatting_workspace();
        let mut calls = 0;
        let result = run_format_checks(workspace.path(), env!("CARGO"), &mut |_, _| {
            calls += 1;
            Err(XtaskError::VerifyFailed("formatting failed".into()))
        });
        assert_eq!(calls, 1);
        assert!(
            matches!(result, Err(XtaskError::VerifyFailed(message)) if message == "formatting failed")
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_format_checks_run_one_workspace_command() {
        let workspace_root = Path::new("workspace");
        let mut calls = 0;
        run_format_checks(workspace_root, "cargo", &mut |_, command| {
            calls += 1;
            assert_eq!(command.get_current_dir(), Some(workspace_root));
            assert!(command.get_args().eq(["fmt", "--all", "--check"]));
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, 1);
    }
}
