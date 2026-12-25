mod support;

#[cfg(all(
    feature = "draw-list",
    any(
        feature = "diagram-sequence",
        all(
            feature = "layout-dagre",
            any(
                feature = "diagram-flowchart",
                feature = "diagram-class",
                feature = "diagram-state",
                feature = "diagram-er"
            )
        )
    )
))]
mod rendering {
    use super::support::run_with_stdin;
    use serde_json::Value;

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
    const FLOWCHART: &str = "---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: false\n  flowchart:\n    curve: linear\n---\nflowchart LR\nA[Start] --> B[Done]\n";

    fn draw_list(bytes: &[u8], family: &str) -> Value {
        let json = serde_json::from_slice::<Value>(bytes).expect("DrawList JSON");
        assert_eq!(json["schemaVersion"], 1);
        assert_eq!(json["family"], family);
        assert!(!json["groups"].as_array().expect("groups array").is_empty());
        json
    }

    fn assert_rendered_family(source: &str, family: &str) {
        for format in ["draw-list-json", "draw-list"] {
            let output = run_with_stdin(&["render", "-", "--format", format, "-o", "-"], source);
            assert!(
                output.status.success(),
                "{family} with {format}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            draw_list(&output.stdout, family);
        }
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
    #[test]
    fn flowchart_renders_with_both_format_names() {
        assert_rendered_family(FLOWCHART, "flowchart");
    }

    #[cfg(feature = "diagram-sequence")]
    #[test]
    fn sequence_renders_with_both_format_names() {
        assert_rendered_family(
            "---\nconfig:\n  look: classic\n  theme: default\n---\nsequenceDiagram\nAlice->>Bob: Ready\n",
            "sequence",
        );
    }

    #[cfg(all(feature = "diagram-class", feature = "layout-dagre"))]
    #[test]
    fn class_renders_with_both_format_names() {
        assert_rendered_family(
            "---\nconfig:\n  layout: dagre\n  look: classic\n---\nclassDiagram\nAlpha --> Beta : uses\n",
            "class",
        );
    }

    #[cfg(all(feature = "diagram-state", feature = "layout-dagre"))]
    #[test]
    fn state_renders_with_both_format_names() {
        assert_rendered_family(
            "---\nconfig:\n  layout: dagre\n  look: classic\n---\nstateDiagram-v2\nAlpha --> Beta : next\n",
            "state",
        );
    }

    #[cfg(all(feature = "diagram-er", feature = "layout-dagre"))]
    #[test]
    fn er_renders_with_both_format_names() {
        assert_rendered_family(
            "---\nconfig:\n  layout: dagre\n  look: classic\n---\nerDiagram\nAlpha ||--o{ Beta : owns\n",
            "er",
        );
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
    mod flowchart {
        use super::{FLOWCHART, draw_list, run_with_stdin};
        use crate::support::run_with_stdin_in_dir;
        use serde_json::{Value, json};
        use std::fs;
        use std::process::Output;

        #[test]
        fn layout_flag_matches_frontmatter_selection() {
            let args = ["render", "-", "--format", "draw-list-json", "--quiet"];
            for (backend, routing_config) in [
                ("dagre", "  flowchart:\n    curve: linear\n"),
                #[cfg(feature = "layout-elk")]
                ("elk", "  elk:\n    lineHops: false\n"),
            ] {
                let source = format!(
                    "---\nconfig:\n  look: classic\n  htmlLabels: false\n{routing_config}---\nflowchart LR\nA[Start] --> B[Done]\n"
                );
                let mut explicit_args = args.to_vec();
                explicit_args.extend(["--layout", backend]);
                let explicit = successful_draw_list(&run_with_stdin(&explicit_args, &source));
                let configured_source =
                    source.replacen("config:\n", &format!("config:\n  layout: {backend}\n"), 1);
                let configured = successful_draw_list(&run_with_stdin(&args, &configured_source));
                assert_eq!(explicit, configured, "{backend}");
            }
        }

        #[test]
        fn marker_expansion_replaces_references_with_paths() {
            let mut args = vec!["render", "-", "--format", "draw-list-json", "--quiet"];
            let referenced = run_with_stdin(&args, FLOWCHART);
            args.push("--draw-list-expand-markers");
            let expanded = run_with_stdin(&args, FLOWCHART);
            let referenced = successful_draw_list(&referenced);
            let expanded = successful_draw_list(&expanded);
            assert!(!referenced["markers"].as_array().unwrap().is_empty());
            assert_eq!(expanded["markers"], json!([]));
            assert!(paths(&referenced).any(|path| !path["endMarker"].is_null()));
            assert!(
                paths(&expanded)
                    .all(|path| { path["startMarker"].is_null() && path["endMarker"].is_null() })
            );
            assert!(paths(&expanded).count() > paths(&referenced).count());
        }

        #[test]
        fn explicit_format_defaults_to_json_suffix_and_honors_render_options() {
            let temp = tempfile::tempdir().expect("tempdir");
            fs::write(
                temp.path().join("input.mmd"),
                FLOWCHART.replace("  layout: dagre\n", ""),
            )
            .expect("write input");
            fs::write(temp.path().join("site.json"), r#"{"layout":"elk"}"#).expect("write config");
            let args = [
                "render",
                "input.mmd",
                "--format",
                "draw-list",
                "--config-file",
                "site.json",
                "--layout",
                "dagre",
                "--theme",
                "monograph",
                "--background",
                "#123456",
                "--quiet",
            ];
            let file = run_with_stdin_in_dir(&args, "", Some(temp.path()));
            assert!(
                file.status.success(),
                "{}",
                String::from_utf8_lossy(&file.stderr)
            );
            assert!(file.stdout.is_empty());
            assert!(file.stderr.is_empty());
            let from_file = draw_list(
                &fs::read(temp.path().join("input.json")).unwrap(),
                "flowchart",
            );
            assert_eq!(
                from_file["viewport"]["canvas"],
                json!({"red": 18.0, "green": 52.0, "blue": 86.0, "alpha": 1.0})
            );
            let mut explicit = args.to_vec();
            explicit.extend(["-o", "explicit.json"]);
            let output = run_with_stdin_in_dir(&explicit, "", Some(temp.path()));
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.stdout.is_empty());
            assert_eq!(
                fs::read(temp.path().join("explicit.json")).unwrap(),
                fs::read(temp.path().join("input.json")).unwrap()
            );

            let mut args = vec![
                "render",
                "-",
                "--format",
                "draw-list-json",
                "--background",
                "#123456",
                "-o",
                "-",
            ];
            let default_theme = successful_draw_list(&run_with_stdin(&args, FLOWCHART));
            assert_ne!(default_theme["groups"], from_file["groups"]);
            args.extend(["--theme", "monograph"]);
            let themed = successful_draw_list(&run_with_stdin(&args, FLOWCHART));
            assert_eq!(from_file, themed);
        }

        #[test]
        fn byte_limit_preserves_stdout_and_file_targets() {
            assert_atomic_failure(
                FLOWCHART,
                &["--resource-limit", "max_layout_json_bytes=1"],
                "max_layout_json_bytes",
            );
        }

        #[test]
        fn unsupported_compact_construct_preserves_stdout_and_file_targets() {
            let source = FLOWCHART.replace("look: classic", "look: handDrawn");
            assert_atomic_failure(&source, &[], "compact");
        }

        fn paths(scene: &Value) -> impl Iterator<Item = &Value> {
            scene["groups"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|group| group["items"].as_array().unwrap())
                .filter(|item| item["kind"] == "path")
        }

        fn successful_draw_list(output: &Output) -> Value {
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                output.stderr.is_empty(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            draw_list(&output.stdout, "flowchart")
        }

        fn assert_atomic_failure(source: &str, extra_args: &[&str], expected: &str) {
            let temp = tempfile::tempdir().expect("tempdir");
            let path = temp.path().join("output.json");
            let render = |destination| {
                let mut args = vec![
                    "render",
                    "-",
                    "--format",
                    "draw-list-json",
                    "-o",
                    destination,
                ];
                args.extend_from_slice(extra_args);
                let output = run_with_stdin_in_dir(&args, source, Some(temp.path()));
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert_eq!(output.status.code(), Some(1), "{stderr}");
                assert!(stderr.contains(expected), "{stderr}");
                assert!(output.stdout.is_empty());
            };
            render("-");
            render("output.json");
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
            fs::write(&path, b"previous output").expect("existing output");
            render("output.json");
            assert_eq!(fs::read(&path).unwrap(), b"previous output");
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        }
    }
}

#[cfg(feature = "draw-list")]
#[test]
fn marker_flag_requires_draw_list_json() {
    let output = support::run_before_stdin_close_in_dir(
        &[
            "render",
            "-",
            "--format",
            "svg",
            "--draw-list-expand-markers",
        ],
        None,
        std::time::Duration::from_secs(5),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("--draw-list-expand-markers requires --format draw-list-json"),
        "{stderr}"
    );
    assert!(output.stdout.is_empty());
}

#[cfg(feature = "svg")]
#[test]
fn json_and_draw_list_suffixes_require_an_explicit_format() {
    for path in ["output.json", "output.draw-list-json", "output.draw-list"] {
        let output = support::run_before_stdin_close_in_dir(
            &["render", "-", "-o", path],
            None,
            std::time::Duration::from_secs(5),
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.contains("cannot infer a compiled output format"),
            "{stderr}"
        );
        assert!(output.stdout.is_empty());
    }
}

#[cfg(all(not(feature = "draw-list"), any(feature = "svg", feature = "ascii")))]
#[test]
fn draw_list_format_names_report_the_missing_capability() {
    for format in ["draw-list-json", "draw-list", "draw-list-bin", "mdlb"] {
        let output = support::run_before_stdin_close_in_dir(
            &["render", "-", "--format", format],
            None,
            std::time::Duration::from_secs(5),
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(stderr.contains("missing capability: draw-list"), "{stderr}");
        assert!(output.stdout.is_empty());
    }
}

#[cfg(all(
    feature = "draw-list",
    feature = "diagram-flowchart",
    feature = "layout-dagre"
))]
mod binary_and_batch {
    use super::support::{run_with_stdin, run_with_stdin_in_dir};
    use std::fs;

    const FLOWCHART: &str = "---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: false\n  flowchart:\n    curve: linear\n---\nflowchart LR\nA[Start] --> B[Done]\n";

    #[test]
    fn render_draw_list_bin_emits_valid_mdlb_for_format_and_alias() {
        let mut outputs = Vec::new();
        for format in ["draw-list-bin", "mdlb"] {
            let output = run_with_stdin(&["render", "-", "--format", format, "-o", "-"], FLOWCHART);
            assert!(
                output.status.success(),
                "{format}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                output.stdout.starts_with(b"MDLB"),
                "{format} must start with MDLB magic header"
            );
            let decoded =
                merman::DrawList::from_binary(&output.stdout).expect("round-trip MDLB decode");
            assert_eq!(decoded.family(), "flowchart");
            assert!(!decoded.groups().is_empty());
            outputs.push(output.stdout);
        }
        assert_eq!(outputs[0], outputs[1]);
    }

    #[test]
    fn render_draw_list_bin_writes_mdlb_file_and_expands_markers() {
        let temp = tempfile::tempdir().expect("tempdir");
        let output = run_with_stdin_in_dir(
            &[
                "render",
                "-",
                "--format",
                "draw-list-bin",
                "--draw-list-expand-markers",
                "-o",
                "scene.mdlb",
            ],
            FLOWCHART,
            Some(temp.path()),
        );
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let bytes = fs::read(temp.path().join("scene.mdlb")).expect("read scene.mdlb");
        assert!(bytes.starts_with(b"MDLB"));
        let decoded = merman::DrawList::from_binary(&bytes).expect("decode scene.mdlb");
        assert_eq!(decoded.family(), "flowchart");
        assert!(decoded.markers().is_empty());
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn batch_renders_draw_list_json_and_draw_list_bin_artifacts() {
        let temp = tempfile::tempdir().expect("tempdir");
        let markdown = format!("# Diagrams\n\n```mermaid\n{FLOWCHART}```\n");
        fs::write(temp.path().join("doc.md"), &markdown).expect("write doc.md");

        let json_run = run_with_stdin_in_dir(
            &[
                "batch",
                "doc.md",
                "--format",
                "draw-list-json",
                "--output-dir",
                "out-json",
                "--quiet",
            ],
            "",
            Some(temp.path()),
        );
        assert!(
            json_run.status.success(),
            "batch draw-list-json stderr: {}",
            String::from_utf8_lossy(&json_run.stderr)
        );
        let json_bytes = fs::read(temp.path().join("out-json").join("doc-1.json"))
            .expect("read batch doc-1.json");
        let json: serde_json::Value =
            serde_json::from_slice(&json_bytes).expect("parse batch DrawList JSON");
        assert_eq!(json["schemaVersion"], 1);
        assert_eq!(json["family"], "flowchart");

        let bin_run = run_with_stdin_in_dir(
            &[
                "batch",
                "doc.md",
                "--format",
                "draw-list-bin",
                "--draw-list-expand-markers",
                "--output-dir",
                "out-bin",
                "--quiet",
            ],
            "",
            Some(temp.path()),
        );
        assert!(
            bin_run.status.success(),
            "batch draw-list-bin stderr: {}",
            String::from_utf8_lossy(&bin_run.stderr)
        );
        let mdlb_bytes = fs::read(temp.path().join("out-bin").join("doc-1.mdlb"))
            .expect("read batch doc-1.mdlb");
        assert!(mdlb_bytes.starts_with(b"MDLB"));
        let decoded = merman::DrawList::from_binary(&mdlb_bytes).expect("decode batch doc-1.mdlb");
        assert_eq!(decoded.family(), "flowchart");
        assert!(decoded.markers().is_empty());
    }
}
