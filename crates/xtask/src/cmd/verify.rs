use crate::XtaskError;
use crate::cmd;
use std::process::Command;

const NODE_TRANSPORT_PACKAGE: &str = "merman-node-candidate";
const VENDORED_RENDER_PACKAGES: &[&str] = &[
    "merman-krilla",
    "merman-krilla-svg",
    "merman-resvg",
    "merman-usvg",
];
const STRICT_WEB_SCRIPTS: [&str; 3] = ["build", "test", "smoke"];
const STRICT_PLAYGROUND_SCRIPTS: [&str; 8] = [
    "verify:dependencies",
    "verify:security",
    "prepare:browser-runtime",
    "test:prepared",
    "lint",
    "build:prepared",
    "test:browser:smoke:non-chromium:built",
    "test:browser:chromium:desktop:built",
];

fn verification_dom_modes(include_root: bool) -> &'static str {
    if include_root {
        "structure,parity,parity-root"
    } else {
        "structure,parity"
    }
}

#[derive(Debug, Default)]
struct VerifyOptions {
    clippy: bool,
    all_features: bool,
    feature_matrix: bool,
    root_parity: bool,
    strict: bool,
}

pub(crate) fn verify(args: Vec<String>) -> Result<(), XtaskError> {
    let options = parse_verify_options(args)?;

    fn parse_verify_options(args: Vec<String>) -> Result<VerifyOptions, XtaskError> {
        let mut options = VerifyOptions::default();

        for arg in args {
            match arg.as_str() {
                "--clippy" => options.clippy = true,
                "--all-features" => options.all_features = true,
                "--feature-matrix" => options.feature_matrix = true,
                "--root-parity" => options.root_parity = true,
                "--strict" => {
                    options.strict = true;
                    options.clippy = true;
                    options.all_features = true;
                    options.feature_matrix = true;
                    options.root_parity = true;
                }
                "--help" | "-h" => {
                    print_verify_usage();
                    return Err(XtaskError::Usage);
                }
                _ => return Err(XtaskError::Usage),
            }
        }

        Ok(options)
    }

    fn print_verify_usage() {
        println!(
            "usage: xtask verify [--clippy] [--all-features] [--feature-matrix] [--root-parity] [--strict]"
        );
        println!();
        println!("Default gates:");
        println!("  cargo fmt --all --check (per-package checks on Windows)");
        println!(
            "  cargo nextest run --workspace --features dugong-graphlib/json,merman/compat-json,merman/editor-facts,xtask/render-parity"
        );
        println!(
            "  cargo test -p merman-core --no-default-features --features diagram-flowchart,diagram-sequence,diagram-state --doc"
        );
        println!("  cargo test -p merman-render --doc");
        println!("  cargo test -p merman --doc --features svg");
        println!(
            "  compare-all-svgs --check-dom --dom-modes structure,parity --dom-decimals 3 --diagnostic-browser-text-layout"
        );
        println!();
        println!("Optional gates:");
        println!("  --clippy        lint workspace targets outside the vendored renderer packages");
        println!("  --all-features  run cargo check --workspace --all-features");
        println!("                  also applies --all-features to clippy when combined");
        println!("                  the Node candidates use separate transport recipes");
        println!("  --feature-matrix");
        println!(
            "                  validate public Cargo capability closures and build critical combinations"
        );
        println!("  --root-parity   add parity-root to the single SVG DOM comparison suite");
        println!("  --strict        run every optional gate plus materialized release, generated,");
        println!("                  Web, Playground browser, and VS Code evidence, plus xtask");
        println!("                  Wasm host tests and cargo test --workspace --doc");
    }

    let workspace_root = crate::cmd::workspace_root();

    fn run_checked(what: &str, cmd: &mut Command) -> Result<(), XtaskError> {
        let status = cmd.status().map_err(|e| {
            XtaskError::VerifyFailed(format!("{what}: failed to spawn process: {e}"))
        })?;
        if status.success() {
            Ok(())
        } else {
            Err(XtaskError::VerifyFailed(format!(
                "{what}: exited with {status}"
            )))
        }
    }

    println!("\n== cargo fmt ==");
    run_format_checks(&workspace_root, &mut run_checked)?;

    if !options.strict {
        println!("\n== editor language contract ==");
        cmd::verify_editor_language_contract(Vec::new())?;
    }

    if options.all_features {
        println!("\n== cargo check --workspace --all-features (excluding Node transport) ==");
        let mut check_cmd = Command::new("cargo");
        check_cmd
            .arg("check")
            .arg("--workspace")
            .arg("--all-features")
            .args(["--exclude", NODE_TRANSPORT_PACKAGE])
            .current_dir(&workspace_root);
        run_checked("cargo check --workspace --all-features", &mut check_cmd)?;
    }

    if options.clippy {
        let mut clippy_cmd = Command::new("cargo");
        clippy_cmd.args(["clippy", "--workspace", "--all-targets", "--no-deps"]);
        for package in VENDORED_RENDER_PACKAGES {
            clippy_cmd.args(["--exclude", package]);
        }
        if options.all_features {
            clippy_cmd.args(["--all-features", "--exclude", NODE_TRANSPORT_PACKAGE]);
        } else {
            clippy_cmd.args(["--features", "xtask/render-parity"]);
        }
        clippy_cmd.args(["--", "-D", "warnings"]);
        println!("\n== {clippy_cmd:?} ==");
        run_checked("cargo clippy", clippy_cmd.current_dir(&workspace_root))?;
    }

    if options.feature_matrix {
        println!("\n== feature matrix ==");
        let args = options
            .strict
            .then(|| "--strict".to_string())
            .into_iter()
            .collect();
        cmd::verify_feature_matrix(args)?;
    }

    if options.strict {
        println!("\n== materialized Mermaid reference bundle ==");
        cmd::verify_mermaid_reference(vec!["--materialized".to_string()])?;

        println!("\n== all generated contracts ==");
        cmd::verify_generated(Vec::new())?;

        println!("\n== alignment evidence ==");
        cmd::check_alignment(Vec::new())?;

        println!("\n== open-source release materials ==");
        let python = cmd::VerificationPython::resolve(&workspace_root)?;
        for (what, script, argument) in [
            (
                "governed RustSec exceptions",
                "scripts/verify_rustsec_exceptions.py",
                None,
            ),
            (
                "target-scoped artifact dependency closures",
                "scripts/verify_artifact_dependency_closures.py",
                None,
            ),
            (
                "third-party source and license contract",
                "scripts/verify-third-party-licenses.py",
                None,
            ),
            (
                "Rust dependency license report",
                "scripts/generate-rust-license-report.py",
                Some("--check"),
            ),
            (
                "release legal material projections",
                "scripts/sync-release-legal-materials.py",
                Some("--check"),
            ),
            (
                "Cargo package legal materials",
                "scripts/verify_crate_package_legal_materials.py",
                None,
            ),
        ] {
            let mut legal_cmd = python.command(&workspace_root);
            legal_cmd.arg(script);
            if let Some(argument) = argument {
                legal_cmd.arg(argument);
            }
            run_checked(what, &mut legal_cmd)?;
        }
        for package_dir in ["playground", "tools/vscode-extension"] {
            run_npm_script(
                &workspace_root,
                package_dir,
                "licenses:check",
                &mut run_checked,
            )?;
        }
    }

    println!("\n== cargo nextest ==");
    let test_features = if options.strict {
        "dugong-graphlib/json,merman/compat-json,merman/editor-facts,xtask/render-parity,xtask/wasm-host"
    } else {
        "dugong-graphlib/json,merman/compat-json,merman/editor-facts,xtask/render-parity"
    };
    let mut nextest_cmd = Command::new("cargo");
    nextest_cmd
        .args(["nextest", "run", "--workspace", "--features", test_features])
        .current_dir(&workspace_root);
    run_checked(
        &format!("cargo nextest run --workspace --features {test_features}"),
        &mut nextest_cmd,
    )?;

    println!("\n== architecture compile-fail contracts ==");
    let mut lean_doctest_cmd = Command::new("cargo");
    lean_doctest_cmd
        .args([
            "test",
            "-p",
            "merman-core",
            "--no-default-features",
            "--features",
            "diagram-flowchart,diagram-sequence,diagram-state",
            "--doc",
        ])
        .current_dir(&workspace_root);
    run_checked(
        "isolated lean core compile-fail contracts",
        &mut lean_doctest_cmd,
    )?;
    for (what, package, features) in [
        ("cargo test -p merman-render --doc", "merman-render", None),
        (
            "cargo test -p merman --doc --features svg",
            "merman",
            Some("svg"),
        ),
    ] {
        let mut doctest_cmd = Command::new("cargo");
        doctest_cmd.args(["test", "-p", package, "--doc"]);
        if let Some(features) = features {
            doctest_cmd.args(["--features", features]);
        }
        doctest_cmd.current_dir(&workspace_root);
        run_checked(what, &mut doctest_cmd)?;
    }
    if options.strict {
        let mut workspace_doctest_cmd = Command::new("cargo");
        workspace_doctest_cmd
            .args(["test", "--workspace", "--doc"])
            .current_dir(&workspace_root);
        run_checked("cargo test --workspace --doc", &mut workspace_doctest_cmd)?;
    }

    println!("\n== svg dom comparison suite ==");
    cmd::compare_all_svgs(vec![
        "--check-dom".to_string(),
        "--dom-modes".to_string(),
        verification_dom_modes(options.root_parity).to_string(),
        "--dom-decimals".to_string(),
        "3".to_string(),
        "--diagnostic-browser-text-layout".to_string(),
    ])?;

    if options.strict {
        println!("\n== Web package ==");
        for script in STRICT_WEB_SCRIPTS {
            run_npm_script(&workspace_root, "platforms/web", script, &mut run_checked)?;
        }

        println!("\n== Playground package and browsers ==");
        for script in STRICT_PLAYGROUND_SCRIPTS {
            run_npm_script(&workspace_root, "playground", script, &mut run_checked)?;
        }

        println!("\n== VS Code extension ==");
        run_npm_script(
            &workspace_root,
            "tools/vscode-extension",
            "test",
            &mut run_checked,
        )?;
    }

    Ok(())
}

fn run_format_checks(
    workspace_root: &std::path::Path,
    run_checked: &mut impl FnMut(&str, &mut Command) -> Result<(), XtaskError>,
) -> Result<(), XtaskError> {
    #[cfg(windows)]
    {
        let packages = super::artifact_profiles::load_workspace_packages(workspace_root, true)
            .map_err(XtaskError::VerifyFailed)?;
        for package in packages {
            let what = format!("cargo fmt --package {} --check", package.name);
            let mut command = Command::new("cargo");
            command
                .args(["fmt", "--package", &package.name, "--check"])
                .current_dir(workspace_root);
            run_checked(&what, &mut command)?;
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let mut command = Command::new("cargo");
        command
            .args(["fmt", "--all", "--check"])
            .current_dir(workspace_root);
        run_checked("cargo fmt --all --check", &mut command)
    }
}

fn run_npm_script(
    workspace_root: &std::path::Path,
    package_dir: &str,
    script: &str,
    run_checked: &mut impl FnMut(&str, &mut Command) -> Result<(), XtaskError>,
) -> Result<(), XtaskError> {
    let what = format!("npm run {script} ({package_dir})");
    println!("{what}");
    #[cfg(windows)]
    let mut command = Command::new("npm.cmd");
    #[cfg(not(windows))]
    let mut command = Command::new("npm");
    command
        .args(["run", script])
        .current_dir(workspace_root.join(package_dir));
    run_checked(&what, &mut command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_web_scripts_exist_in_workspace_manifest() {
        assert_manifest_scripts("platforms/web/package.json", &STRICT_WEB_SCRIPTS);
    }

    #[test]
    fn strict_playground_scripts_exist_in_workspace_manifest() {
        assert_manifest_scripts("playground/package.json", &STRICT_PLAYGROUND_SCRIPTS);
    }

    #[test]
    fn root_verification_extends_the_single_dom_suite() {
        assert_eq!(verification_dom_modes(false), "structure,parity");
        assert_eq!(verification_dom_modes(true), "structure,parity,parity-root");
    }

    #[test]
    fn windows_python_discovery_preserves_order_and_launcher_arguments() {
        let programs = ["python", "py", "python3"];
        let workspace_root = std::path::Path::new("workspace");

        for (index, program) in programs.into_iter().enumerate() {
            let mut attempted = Vec::new();
            let python = cmd::VerificationPython::resolve_windows(|candidate| {
                attempted.push(candidate.program);
                candidate.program == program
            })
            .unwrap();
            assert_eq!(attempted, programs[..=index]);

            let mut command = python.command(workspace_root);
            command.args(["scripts/generate-rust-license-report.py", "--check"]);
            let mut expected_args = Vec::new();
            if program == "py" {
                expected_args.push("-3");
            }
            expected_args.extend(["-B", "scripts/generate-rust-license-report.py", "--check"]);
            assert_eq!(command.get_program(), program);
            assert_eq!(command.get_current_dir(), Some(workspace_root));
            assert_eq!(
                command
                    .get_args()
                    .map(|arg| arg.to_str().unwrap())
                    .collect::<Vec<_>>(),
                expected_args
            );
        }
    }

    #[test]
    fn windows_python_discovery_fails_when_no_candidate_runs() {
        let result = cmd::VerificationPython::resolve_windows(|_| false);
        assert!(matches!(result, Err(XtaskError::VerifyFailed(_))));
    }

    #[cfg(windows)]
    fn formatting_workspace() -> tempfile::TempDir {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(
            workspace.path().join("Cargo.toml"),
            "[workspace]\nmembers = [\"first\", \"second\"]\nresolver = \"3\"\n",
        )
        .unwrap();
        for package in ["first", "second"] {
            let dir = workspace.path().join(package);
            std::fs::create_dir_all(dir.join("src")).unwrap();
            std::fs::write(
                dir.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"
                ),
            )
            .unwrap();
            std::fs::write(dir.join("src/lib.rs"), "pub fn example() {}\n").unwrap();
        }
        workspace
    }

    #[cfg(windows)]
    #[test]
    fn windows_format_checks_cover_each_workspace_package_separately() {
        let workspace = formatting_workspace();
        let mut packages = std::collections::BTreeSet::new();
        run_format_checks(workspace.path(), &mut |_, command| {
            assert_eq!(command.get_program(), "cargo");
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
    fn windows_format_checks_propagate_package_failure() {
        let workspace = formatting_workspace();
        let mut calls = 0;
        let result = run_format_checks(workspace.path(), &mut |_, _| {
            calls += 1;
            Err(XtaskError::VerifyFailed("formatting failed".into()))
        });
        assert_eq!(calls, 1);
        assert!(
            matches!(result, Err(XtaskError::VerifyFailed(message)) if message == "formatting failed")
        );
    }

    fn assert_manifest_scripts(manifest: &str, expected: &[&str]) {
        let manifest_path = crate::cmd::workspace_root().join(manifest);
        let manifest_json: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&manifest_path)
                .unwrap_or_else(|error| panic!("read {}: {error}", manifest_path.display())),
        )
        .unwrap_or_else(|error| panic!("parse {}: {error}", manifest_path.display()));
        let scripts = manifest_json["scripts"]
            .as_object()
            .unwrap_or_else(|| panic!("{manifest} must define scripts"));

        for script in expected {
            assert!(
                scripts
                    .get(*script)
                    .is_some_and(serde_json::Value::is_string),
                "strict verification script `{script}` is missing from {manifest}"
            );
        }
    }
}
