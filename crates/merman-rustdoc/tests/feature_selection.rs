use std::fs;
use std::process::Command;
use tempfile::TempDir;

mod support;
use support::proc_macro_artifact;

#[test]
fn proc_macro_accepts_only_selected_diagram_families() {
    let temp = TempDir::new().expect("create unique test directory");
    let (dependencies, artifact) = proc_macro_artifact();

    for (family, selected, source, diagram_type) in [
        (
            "agentflow",
            cfg!(feature = "diagram-agentflow"),
            "agentflow-beta\nA[Selected family] --> B[Rendered]\n",
            "agentflow",
        ),
        (
            "usecase",
            cfg!(feature = "diagram-usecase"),
            "usecase-beta\nactor User\nUser --> Login(Sign in)\n",
            "usecase",
        ),
        (
            "flowchart",
            cfg!(feature = "diagram-flowchart"),
            "flowchart TD\nA[Selected family] --> B[Rendered]\n",
            "flowchart-v2",
        ),
        (
            "gantt",
            cfg!(feature = "diagram-gantt"),
            "gantt\ndateFormat YYYY-MM-DD\ntodayMarker off\nsection Build\nFeature check :task, 2026-01-01, 1d\n",
            "gantt",
        ),
    ] {
        let source_path = temp.path().join(format!("{family}.rs"));
        let documentation = format!("```mermaid\n{source}```");
        let mut rust_source = format!(
            "#[merman_rustdoc::merman(theme = \"default\")]\n#[doc = {documentation:?}]\npub fn selected_diagram() {{}}\n"
        );
        const INCLUDE_MARKER: &str = "INERT_FEATURE_SELECTION_FIXTURE";
        if !selected {
            let include_name = format!("{family}.mmd");
            fs::write(
                temp.path().join(&include_name),
                format!("{source}%% {INCLUDE_MARKER}\n"),
            )
            .unwrap();
            let include = format!("include_mmd!({include_name:?})");
            rust_source.push_str(&format!(
                "#[merman_rustdoc::merman(theme = \"default\")]\n#[doc = {include:?}]\npub fn included_diagram() {{}}\n"
            ));
        }
        fs::write(&source_path, rust_source).unwrap();
        let output_dir = temp.path().join(format!("{family}-doc"));
        let output = Command::new(std::env::var_os("RUSTDOC").unwrap_or_else(|| "rustdoc".into()))
            .env("CARGO_MANIFEST_DIR", temp.path())
            .arg("--edition=2024")
            .args(["--crate-name", family])
            .arg("--extern")
            .arg(format!("merman_rustdoc={}", artifact.display()))
            .args(support::dependency_args(&dependencies))
            .arg("-o")
            .arg(&output_dir)
            .arg(&source_path)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        let layout_missing = family != "gantt"
            && !cfg!(any(
                feature = "layout-dagre",
                feature = "layout-elk",
                feature = "layout-shoal"
            ));
        if selected && layout_missing {
            assert!(
                !output.status.success(),
                "{family} rendered without a graph backend"
            );
            assert!(stderr.contains("lacks capability `layout-elk`"), "{stderr}");
        } else if selected {
            assert!(
                output.status.success(),
                "selected {family} failed: {stderr}"
            );
            let html = fs::read_to_string(output_dir.join(family).join("fn.selected_diagram.html"))
                .unwrap();
            assert!(
                html.contains(r#"class="merman-rustdoc-diagram""#),
                "{family}"
            );
            assert!(html.contains("<svg"), "selected {family} must render SVG");
        } else {
            assert!(!output.status.success(), "unselected {family} was accepted");
            assert!(
                stderr.contains(&format!("Unsupported diagram type: {diagram_type}")),
                "unselected {family} must report its missing parser: {stderr}"
            );
            assert!(
                stderr.contains(&format!(
                    "Enable the `diagram-{family}` or `all-diagrams` Cargo feature on the `merman-rustdoc` dependency."
                )),
                "included {family} must suggest its feature: {stderr}"
            );
            assert!(!stderr.contains(INCLUDE_MARKER), "{stderr}");
        }
    }
}
