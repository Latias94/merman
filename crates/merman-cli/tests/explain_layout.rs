#![cfg(all(
    feature = "diagram-flowchart",
    any(
        feature = "ascii",
        all(feature = "parity-svg", feature = "layout-dagre")
    )
))]

mod support;

use std::process::Output;
use support::run_with_stdin;

const FLOW: &str = "flowchart LR\nA --> B\nA --> C\n";

fn success(output: Output) -> String {
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{stderr}");
    stderr
}

fn compare_stdout(args: &[&str], source: &str) -> String {
    let plain = run_with_stdin(args, source);
    let mut explained = args.to_vec();
    explained.push("--explain-layout");
    let output = run_with_stdin(&explained, source);
    assert!(!String::from_utf8_lossy(&plain.stderr).contains("layout explain"));
    assert_eq!(plain.stdout, output.stdout, "{args:?}");
    assert!(
        !output.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = success(output);
    assert_eq!(stderr.matches("layout explain [").count(), 1, "{stderr}");
    stderr
}

#[cfg(feature = "ascii")]
#[test]
fn text_and_report_use_the_ascii_backend() {
    for format in ["ascii", "unicode"] {
        let mut args = vec!["render", "-", "-o", "-", "--format", format, "--quiet"];
        for report in [false, true] {
            if report {
                args.extend(["--ascii-report", "--ascii-color", "plain"]);
            }
            let stderr = compare_stdout(&args, FLOW);
            assert_eq!(
                stderr.trim(),
                "layout explain [<stdin>]: family=flowchart compat=mermaid-13 backend=ascii source=family-default profile=n/a requested_profile=n/a"
            );
        }
    }
}

#[cfg(all(feature = "svg", feature = "parity-svg", feature = "layout-dagre"))]
mod graphical {
    use super::*;
    use std::fs;

    #[test]
    fn layout_source_tracks_the_winning_layer_including_equal_values() {
        let dir = tempfile::tempdir().unwrap();
        let site = dir.path().join("config.json");
        for (config, cli, header, expected) in [
            (r#"{"layout":"dagre"}"#, false, "", "site-config"),
            (r#"{"layout":"dagre"}"#, true, "", "cli-layout"),
            (
                r#"{"flowchart":{"layout":"dagre"}}"#,
                true,
                "",
                "family-site-config",
            ),
            (
                r#"{"flowchart":{"layout":"dagre"}}"#,
                true,
                "---\nconfig:\n  layout: dagre\n---\n",
                "frontmatter",
            ),
            ("{}", true, "%%{init: {layout: 'dagre'}}%%\n", "directive"),
            (
                "{}",
                true,
                "%%{initialize: {config: {layout: 'dagre'}}}%%\n",
                "directive",
            ),
            (
                "{}",
                true,
                "---\nconfig:\n  flowchart:\n    layout: dagre\n---\n%%{init: {layout: 'elk'}}%%\n",
                "frontmatter",
            ),
            (
                "{}",
                true,
                "---\nconfig:\n  layout: elk\n---\n%%{init: {layout: 'dagre'}}%%\n",
                "directive",
            ),
            (
                "{}",
                true,
                "---\ntitle: \"%%{init: {layout: 'dagre'}}%%\"\nconfig:\n  layout: dagre\n---\n",
                "frontmatter",
            ),
            ("{}", true, "%% unrelated layout: elk\n", "cli-layout"),
        ] {
            fs::write(&site, config).unwrap();
            let mut args = vec![
                "render",
                "-",
                "--explain-layout",
                "-c",
                site.to_str().unwrap(),
            ];
            if cli {
                args.extend(["--layout", "dagre"]);
            }
            let stderr = success(run_with_stdin(&args, &format!("{header}{FLOW}")));
            assert!(
                stderr.contains(&format!("backend=dagre source={expected} ")),
                "{header} {stderr}"
            );
        }
    }

    #[cfg(feature = "layout-elk")]
    #[test]
    fn diagram_layout_overrides_cli_on_both_single_render_commands() {
        let source = format!("---\nconfig:\n  layout: elk\n---\n{FLOW}");
        for mut args in [
            vec!["render", "-", "-o", "-"],
            vec!["mmdc", "-i", "-", "-o", "-", "-e", "svg"],
        ] {
            args.extend(["--layout", "dagre", "--quiet"]);
            let cli = compare_stdout(&args, FLOW);
            assert!(cli.contains("backend=dagre source=cli-layout "), "{cli}");
            let frontmatter = compare_stdout(&args, &source);
            assert!(
                frontmatter.contains("backend=elk source=frontmatter "),
                "{frontmatter}"
            );
        }
    }

    #[test]
    fn legacy_and_disabled_preference_use_compiled_family_defaults() {
        let backend = if cfg!(feature = "layout-elk") {
            "elk"
        } else {
            "dagre"
        };
        for (flags, compat) in [
            (&["--compat", "mermaid-12"][..], "mermaid-12"),
            (&["--no-prefer-shoal"][..], "mermaid-13"),
        ] {
            let mut args = vec!["render", "-", "--explain-layout"];
            args.extend_from_slice(flags);
            let stderr = success(run_with_stdin(&args, FLOW));
            assert!(
                stderr.contains(&format!(
                    "compat={compat} backend={backend} source=family-default "
                )),
                "{stderr}"
            );
        }
    }

    #[test]
    fn legacy_reports_the_original_profile_before_forcing_parity() {
        for (flags, expected) in [
            (&["--svg-profile", "auto"][..], "auto"),
            (&["--svg-profile", "parity"][..], "parity"),
            (&[][..], "auto"),
        ] {
            let mut args = vec!["render", "-", "--compat", "mermaid12"];
            args.extend_from_slice(flags);
            let stderr = compare_stdout(&args, FLOW);
            assert!(
                stderr.contains(&format!("profile=parity requested_profile={expected}")),
                "{stderr}"
            );
        }
    }

    #[cfg(all(feature = "diagram-er", feature = "diagram-mindmap"))]
    #[test]
    fn swimlane_requires_no_optional_capability_and_keeps_its_origin() {
        for (family, diagram) in [
            ("er", "erDiagram\nCUSTOMER ||--o{ ORDER : places\n"),
            ("mindmap", "mindmap\n  root\n    child\n"),
        ] {
            for (header, origin) in [
                ("---\nconfig:\n  layout: swimlane\n---\n", "frontmatter"),
                ("%%{init: {layout: 'swimlane'}}%%\n", "directive"),
            ] {
                let stderr = compare_stdout(&["render", "-"], &format!("{header}{diagram}"));
                assert!(
                    stderr.contains(&format!(
                        "family={family} compat=mermaid-13 backend=swimlane source={origin} "
                    )),
                    "{stderr}"
                );
            }
        }
    }

    #[cfg(all(feature = "diagram-architecture", feature = "layout-cytoscape"))]
    #[test]
    fn legacy_architecture_does_not_credit_ignored_layouts() {
        let source = "architecture-beta\n  service db(database)[Database]\n";
        let mut args = vec!["render", "-", "--compat", "mermaid12"];
        let default = compare_stdout(&args, source);
        assert!(
            default.contains("backend=cose-bilkent source=family-default "),
            "{default}"
        );
        args.extend(["--layout", "dagre"]);
        assert_eq!(compare_stdout(&args, source), default);
        let authored = format!("---\nconfig:\n  layout: dagre\n---\n{source}");
        assert_eq!(compare_stdout(&args, &authored), default);
        let alias = format!("---\nconfig:\n  layout: cytoscape\n---\n{source}");
        assert!(compare_stdout(&args, &alias).contains("backend=cose-bilkent source=frontmatter "));
    }

    #[cfg(feature = "layout-shoal")]
    fn assert_compact_rejection(args: &[&str], source: &str, label: &str) {
        let dir = tempfile::tempdir().unwrap();
        let run = |flags: &[&str]| support::run_with_stdin_in_dir(flags, source, Some(dir.path()));
        let plain = run(args);
        let mut flags = args.to_vec();
        flags.push("--explain-layout");
        let output = run(&flags);
        assert!(!plain.status.success());
        assert_eq!(output.status.code(), plain.status.code());
        assert!(plain.stdout.is_empty() && output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        let expected = format!(
            "layout explain [{label}]: family=flowchart compat=mermaid-13 backend=shoal source=prefer-shoal profile=n/a requested_profile=compact"
        );
        assert_eq!(stderr.matches("layout explain [").count(), 1, "{stderr}");
        let line = stderr
            .split_inclusive('\n')
            .find(|line| line.trim_end() == expected)
            .unwrap_or_else(|| panic!("{stderr}"));
        assert_eq!(stderr.replacen(line, "", 1).as_bytes(), plain.stderr);
        assert!(stderr.contains("unsupported"), "{stderr}");
    }

    #[cfg(feature = "layout-shoal")]
    #[test]
    fn compact_rejection_reports_the_planned_backend_once() {
        assert_compact_rejection(
            &["render", "-", "--svg-profile", "compact"],
            FLOW,
            "<stdin>",
        );
    }

    #[cfg(all(feature = "layout-shoal", feature = "markdown"))]
    #[test]
    fn compact_rejection_identifies_the_failed_markdown_block_once() {
        assert_compact_rejection(
            &[
                "batch",
                "-",
                "--stdin-file-name",
                "guide.md",
                "-o",
                "out",
                "--quiet",
                "--svg-profile",
                "compact",
            ],
            &format!("~~~mermaid\n{FLOW}~~~\n"),
            "<stdin>#block-1",
        );
    }

    #[test]
    fn layout_and_snapshot_json_are_unchanged() {
        for args in [
            &["layout", "-"][..],
            &["layout", "-", "--snapshot", "--pretty"],
        ] {
            let stderr = compare_stdout(args, FLOW);
            assert!(
                stderr.contains("profile=n/a requested_profile=n/a"),
                "{stderr}"
            );
        }
    }

    #[cfg(feature = "draw-list")]
    #[test]
    fn draw_list_has_layout_but_no_svg_profile() {
        let source = format!(
            "---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: false\n  flowchart:\n    curve: linear\n---\n{FLOW}"
        );
        let stderr = compare_stdout(&["render", "-", "-f", "draw-list-json", "-o", "-"], &source);
        assert!(
            stderr.contains("backend=dagre source=frontmatter profile=n/a requested_profile=n/a"),
            "{stderr}"
        );
    }

    #[cfg(all(feature = "layout-shoal", feature = "draw-list"))]
    #[test]
    fn auto_reports_the_actual_svg_producer_and_preserves_bytes() {
        let stderr = compare_stdout(&["render", "-", "-o", "-"], FLOW);
        assert_eq!(
            stderr.trim(),
            "layout explain [<stdin>]: family=flowchart compat=mermaid-13 backend=shoal source=prefer-shoal profile=compact requested_profile=auto"
        );
        let html = format!("---\nconfig:\n  htmlLabels: true\n---\n{FLOW}");
        let stderr = compare_stdout(&["render", "-", "-o", "-"], &html);
        assert!(
            stderr.contains("profile=parity requested_profile=auto"),
            "{stderr}"
        );
    }

    #[cfg(feature = "png")]
    #[test]
    fn encoded_stdout_stays_binary_and_reports_the_producer() {
        let stderr = compare_stdout(
            &[
                "render",
                "-",
                "-o",
                "-",
                "-f",
                "png",
                "--svg-profile",
                "parity",
            ],
            FLOW,
        );
        assert!(
            stderr.contains("profile=parity requested_profile=parity"),
            "{stderr}"
        );
    }

    #[cfg(all(feature = "draw-list", feature = "png", feature = "pdf"))]
    #[test]
    fn compact_direct_paint_reports_the_selected_producer() {
        for format in ["png", "pdf"] {
            let stderr = success(run_with_stdin(
                &[
                    "render",
                    "-",
                    "-o",
                    "-",
                    "-f",
                    format,
                    "--layout",
                    "dagre",
                    "--background",
                    "#fff",
                    "--explain-layout",
                ],
                FLOW,
            ));
            assert!(
                stderr.contains(
                    "backend=dagre source=cli-layout profile=compact requested_profile=auto"
                ),
                "{stderr}"
            );
        }
    }

    #[cfg(feature = "diagram-pie")]
    const PIE: &str = "pie\n\"Ready\" : 3\n\"Open\" : 1\n";

    #[cfg(feature = "diagram-pie")]
    #[test]
    fn rejected_layout_preserves_the_error_and_reports_its_origin() {
        for (header, origin) in [
            ("", "cli-layout"),
            ("---\nconfig:\n  layout: dagre\n---\n", "frontmatter"),
            ("%%{init: {layout: 'dagre'}}%%\n", "directive"),
        ] {
            let source = format!("{header}{PIE}");
            let args = ["render", "-", "--layout", "dagre"];
            let plain = run_with_stdin(&args, &source);
            let mut flags = args.to_vec();
            flags.push("--explain-layout");
            let output = run_with_stdin(&flags, &source);
            assert!(!output.status.success());
            assert_eq!(plain.status.code(), output.status.code());
            assert!(output.stdout.is_empty());
            let stderr = String::from_utf8(output.stderr).unwrap();
            let (line, error) = stderr.split_once('\n').unwrap();
            assert_eq!(
                line.trim_end(),
                format!(
                    "layout explain [<stdin>]: family=pie compat=mermaid-13 backend=dagre source={origin} profile=n/a requested_profile=auto"
                )
            );
            assert_eq!(error.as_bytes(), plain.stderr);
            assert!(error.contains("unsupported"));
        }
    }

    #[cfg(all(feature = "markdown", feature = "diagram-pie"))]
    #[test]
    fn failed_batch_reports_the_rejected_block_before_the_chart_error() {
        let dir = tempfile::tempdir().unwrap();
        let markdown = format!(
            "~~~mermaid\n{FLOW}~~~\n~~~mermaid\n---\nconfig:\n  layout: dagre\n---\n{PIE}~~~\n"
        );
        let output = support::run_with_stdin_in_dir(
            &[
                "batch",
                "-",
                "--stdin-file-name",
                "guide.md",
                "-o",
                "out",
                "--explain-layout",
            ],
            &markdown,
            Some(dir.path()),
        );
        assert!(!output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        let (_, error) = stderr.split_once("layout explain [<stdin>#block-2]: family=pie compat=mermaid-13 backend=dagre source=frontmatter profile=n/a").unwrap_or_else(|| panic!("{stderr}"));
        assert!(error.contains("unsupported"), "{stderr}");
    }

    #[cfg(all(
        feature = "markdown",
        feature = "layout-shoal",
        feature = "diagram-pie"
    ))]
    #[test]
    fn markdown_reports_each_artifact_with_a_private_block_label() {
        for command in ["batch", "mmdc"] {
            let dir = tempfile::tempdir().unwrap();
            let input = dir.path().join("guide.md");
            fs::write(
                &input,
                format!("```mermaid\n{FLOW}```\n\n```mermaid\n{PIE}```\n"),
            )
            .unwrap();
            let path = input.to_str().unwrap();
            let args = if command == "batch" {
                vec![command, path, "-o", "out", "--quiet", "--explain-layout"]
            } else {
                vec![
                    command,
                    "-i",
                    path,
                    "-o",
                    "result.md",
                    "--quiet",
                    "--explain-layout",
                ]
            };
            let stderr = success(support::run_with_stdin_in_dir(&args, "", Some(dir.path())));
            let lines: Vec<_> = stderr
                .lines()
                .filter(|line| line.starts_with("layout explain ["))
                .collect();
            assert_eq!(lines.len(), 2, "{command} {stderr}");
            for (index, family, backend, origin) in [
                (1, "flowchart", "shoal", "prefer-shoal"),
                (2, "pie", "native", "family-default"),
            ] {
                let expected = format!(
                    "layout explain [guide.md#block-{index}]: family={family} compat=mermaid-13 backend={backend} source={origin} profile="
                );
                assert!(
                    lines.iter().any(|line| line.starts_with(&expected)
                        && line.ends_with(" requested_profile=auto")),
                    "{stderr}"
                );
            }
        }
    }
}
