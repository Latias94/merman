use std::path::Path;
use std::process::Command;

use super::{VerificationPython, run_format_checks, vendored_render_clippy_exclusions};
use crate::XtaskError;

#[derive(Debug, Default)]
struct CiOptions {
    plan: bool,
    lint: bool,
    test: bool,
    ascii: bool,
    audit: bool,
    workflows: bool,
    base: String,
    packages: Vec<String>,
}

pub(crate) fn run(args: Vec<String>) -> Result<(), XtaskError> {
    let options = parse_args(args)?;
    let root = super::workspace_root();

    if options.plan {
        run_plan(&root, &options.base)?;
    }
    if options.lint {
        run_lint(&root, &options.packages)?;
    }
    if options.test {
        run_tests(&root, &options.packages)?;
    }
    if options.ascii {
        run_ascii(&root)?;
    }
    if options.audit {
        run_audit(&root)?;
    }
    if options.workflows {
        run_workflow_tests(&root)?;
    }
    Ok(())
}

fn parse_args(args: Vec<String>) -> Result<CiOptions, XtaskError> {
    let mut options = CiOptions {
        base: "origin/main".to_string(),
        ..CiOptions::default()
    };
    let mut explicit_stage = false;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                std::process::exit(0);
            }
            "--plan" => {
                options.plan = true;
                explicit_stage = true;
            }
            "--lint" => {
                options.lint = true;
                explicit_stage = true;
            }
            "--test" => {
                options.test = true;
                explicit_stage = true;
            }
            "--ascii" => {
                options.ascii = true;
                explicit_stage = true;
            }
            "--audit" => {
                options.audit = true;
                explicit_stage = true;
            }
            "--workflows" => {
                options.workflows = true;
                explicit_stage = true;
            }
            "--all" => {
                options.plan = true;
                options.lint = true;
                options.test = true;
                options.workflows = true;
                explicit_stage = true;
            }
            "--base" => {
                let value = iter.next().ok_or_else(|| {
                    XtaskError::VerifyFailed("`xtask ci --base` requires a git ref".to_string())
                })?;
                options.base = value;
            }
            "-p" | "--package" => {
                let value = iter.next().ok_or_else(|| {
                    XtaskError::VerifyFailed(
                        "`xtask ci --package` requires a crate name".to_string(),
                    )
                })?;
                options.packages.push(value);
            }
            other => {
                return Err(XtaskError::VerifyFailed(format!(
                    "unknown `xtask ci` argument `{other}`; run `cargo run -p xtask -- ci --help`"
                )));
            }
        }
    }
    if !explicit_stage {
        // Default local PR preflight mirrors the fastest high-signal remote gates.
        options.plan = true;
        options.lint = true;
        options.test = true;
    }
    Ok(options)
}

fn print_help() {
    println!("usage: cargo run --locked -p xtask -- ci [OPTIONS]");
    println!();
    println!("Run local CI checks before pushing (default: --plan --lint --test).");
    println!();
    println!("Stages:");
    println!("  --plan              Print ci_plan.py selected owners and lanes for <base>..HEAD");
    println!("  --lint              Run cargo fmt --check and cargo clippy --no-deps -D warnings");
    println!("  --test              Run cargo nextest run (or cargo test fallback)");
    println!(
        "  --ascii             Run ASCII clippy profiles, nextest suite, and capability check"
    );
    println!("  --audit             Run tracked npm and Cargo dependency audits via audit_plan.py");
    println!("  --workflows         Run Python CI planner, workflow, and security unit tests");
    println!("  --all               Run --plan, --lint, --test, and --workflows");
    println!();
    println!("Options:");
    println!("  --base <git-ref>    Base ref for --plan (default: origin/main)");
    println!("  -p, --package <pkg> Scope --lint / --test to one or more workspace crates");
}

fn run_plan(root: &Path, base_ref: &str) -> Result<(), XtaskError> {
    println!("==> [ci] Resolving CI plan against {base_ref}..HEAD");
    let base_sha = git_output(root, &["merge-base", base_ref, "HEAD"])?;
    let head_sha = git_output(root, &["rev-parse", "HEAD"])?;
    let python = VerificationPython::resolve(root)?;
    run_step(python.command(root).args([
        "scripts/ci_plan.py",
        "plan",
        "--base",
        base_sha.trim(),
        "--head",
        head_sha.trim(),
    ]))
}

fn run_lint(root: &Path, packages: &[String]) -> Result<(), XtaskError> {
    println!("==> [ci] Checking architecture contracts");
    super::architecture::verify_architecture(Vec::new())?;

    println!("==> [ci] Checking formatting");
    run_format_checks(root, &cargo_bin(), &mut |_, command| run_step(command))?;

    println!("==> [ci] Running clippy (-D warnings)");
    run_cargo(root, &clippy_args(packages))
}

fn clippy_args(packages: &[String]) -> Vec<&str> {
    let mut args = vec!["clippy", "--locked", "--no-deps"];
    if packages.is_empty() {
        args.push("--workspace");
        for arg in vendored_render_clippy_exclusions() {
            args.push(arg);
        }
    } else {
        for pkg in packages {
            args.push("-p");
            args.push(pkg.as_str());
        }
    }
    args.extend(["--all-targets", "--", "-D", "warnings"]);
    args
}

fn run_tests(root: &Path, packages: &[String]) -> Result<(), XtaskError> {
    run_tests_with_features(root, packages, false)
}

fn run_tests_with_features(
    root: &Path,
    packages: &[String],
    all_features: bool,
) -> Result<(), XtaskError> {
    let has_nextest = Command::new(cargo_bin())
        .args(["nextest", "--version"])
        .current_dir(root)
        .output()
        .is_ok_and(|out| out.status.success());

    let mut args: Vec<&str> = if has_nextest {
        println!("==> [ci] Running tests via cargo nextest");
        vec!["nextest", "run", "--locked"]
    } else {
        println!("==> [ci] Running tests via cargo test (install cargo-nextest for faster runs)");
        vec!["test", "--locked"]
    };

    if packages.is_empty() {
        args.push("--workspace");
    } else {
        for pkg in packages {
            args.push("-p");
            args.push(pkg.as_str());
        }
    }
    if all_features {
        args.push("--all-features");
    }
    run_cargo(root, &args)
}

fn run_ascii(root: &Path) -> Result<(), XtaskError> {
    const ASCII_PACKAGES: &[&str] = &[
        "merman-ascii-core",
        "merman-ascii-graph",
        "merman-ascii-sequence",
        "merman-ascii-structured",
        "merman-ascii",
    ];
    println!("==> [ci] Checking merman-ascii workspace clippy matrix");
    let mut workspace_clippy = vec!["clippy", "--locked", "--no-deps"];
    for pkg in ASCII_PACKAGES {
        workspace_clippy.extend(["-p", pkg]);
    }
    workspace_clippy.extend(["--all-features", "--all-targets", "--", "-D", "warnings"]);
    run_cargo(root, &workspace_clippy)?;

    for profile in [
        &["--no-default-features", "--features", "diagram-class"][..],
        &["--no-default-features", "--features", "diagram-er"],
        &["--no-default-features", "--features", "diagram-flowchart"],
        &["--no-default-features"],
    ] {
        let mut args = vec!["clippy", "--locked", "--no-deps", "-p", "merman-ascii"];
        args.extend_from_slice(profile);
        args.extend(["--", "-D", "warnings"]);
        run_cargo(root, &args)?;
    }

    println!("==> [ci] Running merman-ascii cluster tests");
    let packages: Vec<String> = ASCII_PACKAGES
        .iter()
        .map(|pkg| (*pkg).to_string())
        .collect();
    run_tests_with_features(root, &packages, true)?;

    println!("==> [ci] Checking ASCII capability contract");
    let python = VerificationPython::resolve(root)?;
    run_step(
        python
            .command(root)
            .args(["scripts/ascii_capability_contract.py", "--check"]),
    )
}

fn run_audit(root: &Path) -> Result<(), XtaskError> {
    let python = VerificationPython::resolve(root)?;
    println!("==> [ci] Auditing tracked npm lockfiles");
    run_step(
        python
            .command(root)
            .args(["scripts/audit_plan.py", "--run", "npm"]),
    )?;
    println!("==> [ci] Auditing tracked Cargo lockfiles");
    run_step(
        python
            .command(root)
            .args(["scripts/audit_plan.py", "--run", "cargo"]),
    )
}

fn run_workflow_tests(root: &Path) -> Result<(), XtaskError> {
    println!("==> [ci] Running Python CI workflow, planner, and security unit tests");
    let python = VerificationPython::resolve(root)?;
    let mut args = vec![
        "-m",
        "unittest",
        "scripts.test_ci_plan",
        "scripts.test_ci_workflows",
        "scripts.test_audit_plan",
        "scripts.test_pages_workflow",
        "scripts.test_fuzz_config",
    ];
    if cfg!(windows) {
        println!(
            "    (skipping scripts.test_release_workflow_security on Windows; run on Linux/macOS/WSL for POSIX bash shell tests)"
        );
    } else {
        args.push("scripts.test_release_workflow_security");
    }
    run_step(python.command(root).args(args))
}

fn cargo_bin() -> String {
    std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string())
}

fn run_cargo(root: &Path, args: &[&str]) -> Result<(), XtaskError> {
    run_step(Command::new(cargo_bin()).args(args).current_dir(root))
}

fn run_step(command: &mut Command) -> Result<(), XtaskError> {
    let status = command.status().map_err(|error| {
        let program = command.get_program().to_string_lossy();
        XtaskError::VerifyFailed(format!("failed to spawn `{program}`: {error}"))
    })?;
    if !status.success() {
        let program = command.get_program().to_string_lossy();
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>();
        return Err(XtaskError::VerifyFailed(format!(
            "`{program} {}` exited with status {}",
            args.join(" "),
            status.code().unwrap_or(1)
        )));
    }
    Ok(())
}

fn git_output(root: &Path, args: &[&str]) -> Result<String, XtaskError> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|error| XtaskError::VerifyFailed(format!("failed to run git: {error}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(XtaskError::VerifyFailed(format!(
            "`git {}` failed: {}",
            args.join(" "),
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::clippy_args;

    #[test]
    fn workspace_clippy_excludes_vendored_renderers() {
        let args = clippy_args(&[]);
        let (cargo_args, rustc_args) =
            args.split_at(args.iter().position(|&arg| arg == "--").unwrap());
        assert!(cargo_args.contains(&"--workspace"));
        for package in [
            "merman-krilla",
            "merman-krilla-svg",
            "merman-resvg",
            "merman-usvg",
        ] {
            assert!(
                cargo_args
                    .windows(2)
                    .any(|pair| pair == ["--exclude", package])
            );
        }
        assert_eq!(rustc_args, ["--", "-D", "warnings"]);
    }

    #[test]
    fn package_clippy_preserves_explicit_selection() {
        let packages = ["merman-usvg".to_owned()];
        assert_eq!(
            clippy_args(&packages),
            [
                "clippy",
                "--locked",
                "--no-deps",
                "-p",
                "merman-usvg",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ]
        );
    }
}
