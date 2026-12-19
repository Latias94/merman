#![cfg(all(
    feature = "markdown",
    feature = "diagram-flowchart",
    feature = "diagram-pie",
    feature = "layout-shoal",
    feature = "layout-elk",
    feature = "draw-list",
    feature = "parity-svg"
))]

mod support;

use std::{fs, process::Command};
use support::run_with_stdin;

const FLOW: &str = "flowchart LR\nA --> B\nA --> C\n";
const PIE: &str = "pie\n\"Ready\" : 3\n\"Open\" : 1\n";

fn render(source: &str, extra: &[&str]) -> String {
    let mut args = vec!["render", "-"];
    args.extend_from_slice(extra);
    let output = run_with_stdin(&args, source);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn mixed_markdown_batch_respects_preferences_and_rolls_back_strict_failure() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let write = |flow| {
        fs::write(
            root.join("guide.md"),
            format!("~~~mermaid\n{flow}~~~\n\n~~~mermaid\n{PIE}~~~\n"),
        )
        .unwrap()
    };
    write(FLOW);
    let run = |extra: &[&str]| {
        Command::new(assert_cmd::cargo_bin!("merman-cli"))
            .current_dir(root)
            .args(["batch", "guide.md", "--output-dir", "out"])
            .args(extra)
            .output()
            .unwrap()
    };
    let snapshot = || {
        let mut files = fs::read_dir(root.join("out"))
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (entry.file_name(), fs::read(entry.path()).unwrap())
            })
            .collect::<Vec<_>>();
        files.sort();
        files
    };
    let success = |extra: &[&str]| {
        let output = run(extra);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        fs::read(root.join("out/guide-1.svg")).unwrap()
    };
    let default = success(&[]);
    assert!(root.join("out/guide-2.svg").is_file());
    assert_eq!(success(&["--prefer-shoal"]), default);
    assert_ne!(success(&["--no-prefer-shoal"]), default);
    let before = snapshot();
    write("flowchart LR\nNew --> Content\n");
    for args in [
        &["--layout", "shoal"][..],
        &["--layout", "shoal", "--prefer-shoal"][..],
    ] {
        let failure = run(args);
        assert!(!failure.status.success());
        let stderr = String::from_utf8(failure.stderr).unwrap();
        for text in [
            "`shoal`",
            "`pie`",
            "--layout",
            "every diagram",
            "omit --layout",
            "--prefer-shoal",
        ] {
            assert!(stderr.contains(text), "{stderr}");
        }
        assert_eq!(snapshot(), before);
    }
}

#[test]
fn source_layout_failure_points_to_the_document() {
    let source = format!("---\nconfig:\n  layout: shoal\n---\n{PIE}");
    let output = run_with_stdin(&["render", "-", "--prefer-shoal"], &source);
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("frontmatter") && stderr.contains("directive"),
        "{stderr}"
    );
    assert!(!stderr.contains("--layout"), "{stderr}");
}

#[test]
fn explicit_compact_requires_compatible_labels_and_fast_respects_explicit_choices() {
    for args in [
        vec!["render", "-", "--svg-profile", "compact"],
        vec!["render", "-", "--fast", "--svg-profile", "compact"],
    ] {
        let output = run_with_stdin(&args, FLOW);
        assert!(!output.status.success());
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(message.contains("--svg-profile auto"), "{message}");
    }
    assert_eq!(render(FLOW, &["--svg-profile", "auto"]), render(FLOW, &[]));
    let legacy = render(FLOW, &["--compat", "mermaid12", "--fast"]);
    assert_eq!(legacy, render(FLOW, &["--compat", "mermaid12"]));
    let preferred = render(FLOW, &["--compat", "mermaid12", "--prefer-shoal"]);
    assert_ne!(preferred, legacy);
    assert_eq!(
        preferred,
        render(FLOW, &["--compat", "mermaid12", "--layout", "shoal"])
    );
}

#[test]
fn pie_background_paints_a_white_canvas() {
    let svg = render(PIE, &["--background", "white"]);
    let document = roxmltree::Document::parse(&svg).unwrap();
    assert!(
        document
            .descendants()
            .any(|node| node.has_tag_name("rect") && node.attribute("fill") == Some("#FFFFFF")),
        "{svg}"
    );
}
