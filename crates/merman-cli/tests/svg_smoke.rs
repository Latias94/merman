#![cfg(feature = "svg")]

use std::io::Write;
use std::process::{Command, Output, Stdio};
#[cfg(feature = "parallel-markdown")]
use std::time::{Duration, Instant};

#[cfg(all(
    feature = "diagram-flowchart",
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal"
    )
))]
const SOURCE: &str = "flowchart TD\nA[Start] --> B{Ready?}\nB -->|Yes| C[Ship]\n";

fn run_with_stdin(args: &[&str], input: &str) -> Output {
    let exe = assert_cmd::cargo_bin!("merman-cli");
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn CLI");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write stdin");
    child.wait_with_output().expect("wait for CLI")
}

#[test]
#[cfg(all(
    feature = "diagram-flowchart",
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal"
    )
))]
fn cli_renders_svg_from_stdin_to_stdout() {
    let output = run_with_stdin(&["render", "--format", "svg", "-"], SOURCE);

    assert!(output.status.success(), "stderr: {:?}", output.stderr);
    let svg = String::from_utf8(output.stdout).expect("SVG should be UTF-8");
    assert!(svg.trim_start().starts_with("<svg"), "{svg}");
    if cfg!(feature = "draw-list") {
        assert!(svg.contains("data-scene-role"), "{svg}");
    } else {
        assert!(svg.contains("<foreignObject"), "{svg}");
    }
    let doc = roxmltree::Document::parse(&svg).expect("valid SVG");
    assert!(
        !doc.root_element()
            .attribute("style")
            .unwrap_or_default()
            .contains("background"),
        "native SVG rendering should leave the canvas unpainted"
    );
}

#[cfg(all(
    feature = "diagram-flowchart",
    feature = "layout-shoal",
    feature = "layout-dagre"
))]
#[test]
fn cli_svg_layout_and_compatibility_preset_select_legacy_geometry() {
    let render = |extra: &[&str]| {
        let mut args = vec!["render", "--format", "svg", "-"];
        args.extend_from_slice(extra);
        let output = run_with_stdin(&args, SOURCE);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    let dagre = render(&["--layout", "dagre"]);
    let default = render(&[]);
    assert!(dagre != default, "--layout must override implicit Shoal");
    let legacy_backend = if cfg!(feature = "layout-elk") {
        "elk"
    } else {
        "dagre"
    };
    let legacy = render(&["--compat", "mermaid12", "--fast"]);
    assert!(
        legacy != default,
        "the v12 preset must disable implicit Shoal"
    );
    assert!(legacy == render(&["--compat", "mermaid-12", "--layout", legacy_backend]));
    assert!(default == render(&["--compat", "mermaid-13", "--layout", "shoal"]));
}

#[cfg(all(
    feature = "markdown",
    feature = "diagram-flowchart",
    feature = "layout-shoal",
    feature = "layout-dagre"
))]
#[test]
fn cli_batch_layout_and_compatibility_preset_reach_the_renderer() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("input.md"),
        format!("~~~mermaid\n{SOURCE}~~~\n"),
    )
    .unwrap();
    let batch = |directory, extra: &[&str]| {
        let output = Command::new(assert_cmd::cargo_bin!("merman-cli"))
            .current_dir(temp.path())
            .args(["batch", "input.md", "--output-dir", directory])
            .args(extra)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        std::fs::read(temp.path().join(directory).join("input-1.svg")).unwrap()
    };
    let dagre = batch("dagre", &["--layout", "dagre"]);
    let default = batch("default", &[]);
    assert!(
        dagre != default,
        "--layout must override implicit Shoal in the batch"
    );
    let legacy_backend = if cfg!(feature = "layout-elk") {
        "elk"
    } else {
        "dagre"
    };
    let legacy = batch("legacy", &["--compat", "mermaid-12"]);
    assert!(
        legacy != default,
        "the v12 preset must disable implicit Shoal in the batch"
    );
    assert!(
        legacy
            == batch(
                "legacy-explicit",
                &["--compat", "mermaid12", "--layout", legacy_backend]
            )
    );
}

#[cfg(all(feature = "diagram-flowchart", feature = "layout-dagre"))]
#[test]
fn cli_auto_profile_tracks_the_compiled_capability() {
    let output = Command::new(assert_cmd::cargo_bin!("merman-cli"))
        .args(["capabilities", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let capabilities: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(capabilities["native_compact"], cfg!(feature = "draw-list"));

    for args in [
        ["render", "-", "-o", "-", "--svg-profile", "auto"].as_slice(),
        &["render", "-", "-o", "-", "--fast"],
        &["mmdc", "-i", "-", "-o", "-", "--fast"],
    ] {
        let output = run_with_stdin(args, "flowchart LR\nA[Plan] --> B[Ship]");
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let svg = String::from_utf8(output.stdout).unwrap();
        assert_eq!(svg.contains("data-points"), !cfg!(feature = "draw-list"));
        if args[0] == "mmdc" {
            assert!(svg.contains("background-color: white;"));
        }
    }
}

#[cfg(all(
    feature = "draw-list",
    feature = "diagram-flowchart",
    feature = "layout-shoal"
))]
#[test]
fn fast_prefers_shoal_and_respects_explicit_profile_and_layout() {
    let source = "flowchart LR\nA --> B & C\nB & C --> D";
    let render = |source: &str, extra: &[&str]| {
        let args: Vec<_> = ["render", "-", "-o", "-"]
            .into_iter()
            .chain(extra.iter().copied())
            .collect();
        let output = run_with_stdin(&args, source);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let fast = render(source, &["--fast"]);
    let shoal_source = format!("---\nconfig:\n  layout: shoal\n---\n{source}");
    assert_eq!(fast, render(&shoal_source, &["--svg-profile", "auto"]));
    #[cfg(feature = "layout-dagre")]
    {
        let dagre_source = format!("---\nconfig:\n  layout: dagre\n---\n{source}");
        let dagre = render(&dagre_source, &["--fast"]);
        assert_eq!(dagre, render(&dagre_source, &["--svg-profile", "auto"]));
        assert_ne!(dagre, fast);
    }
    assert!(render(source, &["--fast", "--svg-profile", "parity"]).contains("data-points"));
}

#[cfg(all(
    feature = "draw-list",
    feature = "diagram-flowchart",
    feature = "layout-dagre",
    feature = "markdown"
))]
#[test]
fn fast_batch_and_cancelled_export_preserve_published_output() {
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    fs::write(
        temp.path().join("input.md"),
        "```mermaid\nflowchart LR\nA --> B\n```\n",
    )
    .unwrap();
    let run = |extra: &[&str]| {
        Command::new(assert_cmd::cargo_bin!("merman-cli"))
            .current_dir(temp.path())
            .args(["batch", "input.md", "--output-dir", "out", "--fast"])
            .args(extra)
            .output()
            .unwrap()
    };
    let output = run(&[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let artifact = temp.path().join("out/input-1.svg");
    let previous = fs::read_to_string(&artifact).unwrap();
    assert!(!previous.contains("data-points"));
    let output = run(&["--operation-timeout-ms", "0"]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read_to_string(artifact).unwrap(), previous);
}

#[cfg(all(
    feature = "draw-list",
    feature = "diagram-flowchart",
    feature = "layout-dagre",
    feature = "png"
))]
#[test]
fn failed_opted_in_export_keeps_stdout_and_file_intact() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("diagram.png");
    std::fs::write(&path, b"previous output").unwrap();
    for destination in ["-", path.to_str().unwrap()] {
        let output = run_with_stdin(
            &[
                "render",
                "-",
                "-f",
                "png",
                "-o",
                destination,
                "--fast",
                "--background",
                "white",
                "--resource-limit",
                "max_layout_work_units=1",
            ],
            SOURCE,
        );
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("max_layout_work_units"));
        assert_eq!(std::fs::read(&path).unwrap(), b"previous output");
    }
}

#[test]
#[cfg(all(
    feature = "diagram-flowchart",
    any(feature = "layout-dagre", feature = "layout-elk")
))]
fn mmdc_svg_canvas_defaults_to_white_and_accepts_overrides() {
    for color in [None, Some("transparent"), Some("#112233")] {
        let mut args = vec!["mmdc", "-i", "-", "-o", "-"];
        if let Some(color) = color {
            args.extend(["-b", color]);
        }
        let output = run_with_stdin(&args, SOURCE);
        assert!(output.status.success(), "stderr: {:?}", output.stderr);
        let svg = String::from_utf8(output.stdout).expect("UTF-8 SVG");
        let doc = roxmltree::Document::parse(&svg).expect("valid SVG");
        assert!(
            doc.root_element()
                .attribute("style")
                .unwrap()
                .contains(&format!("background-color: {};", color.unwrap_or("white"))),
            "{svg}"
        );
    }
}

#[test]
#[cfg(all(
    feature = "diagram-flowchart",
    any(feature = "layout-dagre", feature = "layout-elk")
))]
fn native_svg_canvas_accepts_explicit_host_colors() {
    for (color, expected) in [
        ("transparent", None),
        ("white", Some("#FFFFFF")),
        ("#112233", Some("#112233")),
    ] {
        let output = run_with_stdin(
            &["render", "--format", "svg", "--background", color, "-"],
            SOURCE,
        );
        assert!(output.status.success(), "stderr: {:?}", output.stderr);
        let svg = String::from_utf8(output.stdout).expect("UTF-8 SVG");
        let doc = roxmltree::Document::parse(&svg).expect("valid SVG");
        let canvas = doc
            .root_element()
            .children()
            .find(|node| node.attribute("class") == Some("merman-theme-canvas"));
        let fill = canvas
            .and_then(|canvas| canvas.children().find(|node| node.has_tag_name("rect")))
            .or_else(|| {
                doc.root_element().children().find(|node| {
                    node.has_tag_name("rect") && node.attribute("aria-hidden") == Some("true")
                })
            })
            .and_then(|rect| rect.attribute("fill"));
        assert_eq!(fill, expected, "{svg}");
    }
}

#[test]
#[cfg(all(
    feature = "diagram-flowchart",
    any(feature = "layout-dagre", feature = "layout-elk")
))]
fn cli_renders_named_input_to_a_sibling_svg_by_default() {
    use std::fs;

    let tmp = tempfile::tempdir().expect("tempdir");
    let input = tmp.path().join("diagram.mmd");
    fs::write(&input, SOURCE).expect("write input");

    let exe = assert_cmd::cargo_bin!("merman-cli");
    let output = Command::new(exe)
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .args(["render", input.to_string_lossy().as_ref()])
        .output()
        .expect("run CLI");

    assert!(output.status.success(), "stderr: {:?}", output.stderr);
    let svg = fs::read_to_string(input.with_extension("svg")).expect("read sibling SVG");
    assert!(svg.trim_start().starts_with("<svg"), "{svg}");
}

#[test]
#[cfg(all(
    feature = "diagram-flowchart",
    any(feature = "layout-dagre", feature = "layout-elk")
))]
fn cli_selects_the_resvg_safe_svg_pipeline() {
    let output = run_with_stdin(
        &[
            "render",
            "--format",
            "svg",
            "--svg-pipeline",
            "resvg-safe",
            "-",
        ],
        SOURCE,
    );

    assert!(output.status.success(), "stderr: {:?}", output.stderr);
    let svg = String::from_utf8(output.stdout).expect("SVG should be UTF-8");
    assert!(!svg.contains("<foreignObject"), "{svg}");
    assert!(
        svg.contains(r#"data-merman-foreignobject="fallback""#),
        "{svg}"
    );
}

#[test]
fn render_help_exposes_raw_svg_input_only_with_a_compiled_encoder() {
    let exe = assert_cmd::cargo_bin!("merman-cli");
    let has_encoder = cfg!(any(feature = "png", feature = "jpeg", feature = "pdf"));
    for help_flag in ["-h", "--help"] {
        let output = Command::new(exe)
            .args(["render", help_flag])
            .output()
            .unwrap();
        assert!(output.status.success(), "stderr: {:?}", output.stderr);
        let help = String::from_utf8(output.stdout).unwrap();
        assert_eq!(help.contains("--input-kind"), has_encoder, "{help}");
        if has_encoder {
            assert!(help.contains("[possible values: mermaid, svg]"), "{help}");
        }
    }
}

#[cfg(feature = "native-fonts")]
#[test]
fn render_help_exposes_font_system_on_only_with_system_fonts() {
    let output = Command::new(assert_cmd::cargo_bin!("merman-cli"))
        .args(["render", "--help"])
        .output()
        .expect("run render help");
    assert!(output.status.success(), "{:?}", output.stderr);
    let help = String::from_utf8(output.stdout).expect("UTF-8 help");
    assert!(help.contains("--font-system"));
    assert_eq!(
        help.contains("Enable the build's default system font provider"),
        cfg!(feature = "system-fonts"),
        "{help}"
    );
    #[cfg(not(feature = "system-fonts"))]
    assert!(help.contains("[possible values: off]"), "{help}");
}

#[test]
fn working_set_is_rejected_before_the_svg_backend_runs() {
    let output = run_with_stdin(
        &[
            "render",
            "--format",
            "svg",
            "--resource-limit",
            "max_scheduling_weight_bytes=1",
            "-",
        ],
        "this is not Mermaid",
    );

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).expect("stderr should be UTF-8");
    assert!(stderr.contains("max_scheduling_weight_bytes"), "{stderr}");
    assert!(!stderr.contains("UnknownDiagram"), "{stderr}");
}

#[cfg(all(feature = "diagram-sequence", not(feature = "math")))]
#[test]
fn math_labels_require_the_cli_owned_capability() {
    let output = run_with_stdin(
        &["render", "--format", "svg", "-"],
        "sequenceDiagram\nA->>B: $$x^2$$\n",
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).expect("stderr should be UTF-8");
    assert!(stderr.contains("lacks capability `math`"), "{stderr}");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("<svg"));
}

#[cfg(all(feature = "diagram-flowchart", not(feature = "layout-dagre")))]
#[test]
fn dagre_requires_the_cli_owned_capability() {
    let output = run_with_stdin(
        &["render", "--format", "svg", "-"],
        "---\nconfig:\n  layout: dagre\n---\nflowchart TD\nA --> B\n",
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).expect("stderr should be UTF-8");
    assert!(
        stderr.contains("lacks capability `layout-dagre`"),
        "{stderr}"
    );
    assert!(output.stdout.is_empty());
}

#[cfg(not(feature = "math"))]
#[test]
fn svg_only_build_does_not_advertise_ratex() {
    let output = run_with_stdin(
        &["render", "--math-renderer", "ratex", "--format", "svg", "-"],
        "info",
    );

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).expect("stderr should be UTF-8");
    assert!(stderr.contains("invalid value 'ratex'"), "{stderr}");
    assert!(stderr.contains("possible values: none"), "{stderr}");
}

#[cfg(all(
    feature = "parallel-markdown",
    feature = "diagram-flowchart",
    any(feature = "layout-dagre", feature = "layout-elk")
))]
#[test]
fn parallel_markdown_progresses_with_capacity_for_one_backend() {
    use std::fs;

    let tmp = tempfile::tempdir().expect("tempdir");
    let input = tmp.path().join("input.md");
    let output_dir = tmp.path().join("rendered");
    fs::write(
        &input,
        "```mermaid\nflowchart LR\nA-->B\n```\n\n```mermaid\nflowchart LR\nB-->C\n```\n",
    )
    .expect("write Markdown");

    let exe = assert_cmd::cargo_bin!("merman-cli");
    let mut command = Command::new(exe);
    command.args([
        "batch",
        input.to_string_lossy().as_ref(),
        "--output-dir",
        output_dir.to_string_lossy().as_ref(),
        "--jobs",
        "2",
        "--resource-profile",
        "constrained",
        "--resource-limit",
        // The constrained SVG estimate fits once, but not twice, in 48 MiB.
        "max_scheduling_weight_bytes=50331648",
    ]);
    let output = run_with_timeout(command, Duration::from_secs(10));

    assert!(output.status.success(), "stderr: {:?}", output.stderr);
    let svg_count = fs::read_dir(&output_dir)
        .expect("read output directory")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "svg"))
        .count();
    assert_eq!(svg_count, 2);
}

#[cfg(feature = "parallel-markdown")]
fn run_with_timeout(mut command: Command, timeout: Duration) -> Output {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().expect("spawn CLI");
    let deadline = Instant::now() + timeout;
    loop {
        if child.try_wait().expect("poll CLI").is_some() {
            return child.wait_with_output().expect("collect CLI output");
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let output = child.wait_with_output().expect("collect timed-out CLI");
            panic!("CLI did not finish within {timeout:?}: {:?}", output.stderr);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(all(feature = "diagram-class", feature = "layout-elk"))]
#[test]
fn native_defaults_render_nested_class_in_every_graphical_format() {
    use std::fs;

    let tmp = tempfile::tempdir().expect("tempdir");
    let input = tmp.path().join("nested.mmd");
    fs::write(
        &input,
        include_str!("../../merman-rustdoc/tests/fixtures/class_nested_namespaces.mmd"),
    )
    .expect("write Class diagram");
    let formats = [
        "svg",
        #[cfg(feature = "png")]
        "png",
        #[cfg(feature = "jpeg")]
        "jpg",
        #[cfg(feature = "pdf")]
        "pdf",
    ];
    for format in formats {
        let output = tmp.path().join(format!("nested.{format}"));
        let mut command = Command::new(assert_cmd::cargo_bin!("merman-cli"));
        command
            .args([
                "render",
                "--format",
                format,
                "--operation-timeout-ms",
                "30000",
                "--output",
            ])
            .arg(&output)
            .arg(&input);
        if matches!(format, "png" | "jpg") {
            command.args(["--raster-fit-width", "256", "--raster-fit-height", "256"]);
        } else if format == "pdf" {
            // Exercise native admission/output without high-resolution blur work in debug tests.
            command.args(["--pdf-filter-scale", "0.1"]);
        }
        let result = command.output().expect("render Class diagram");
        assert!(
            result.status.success(),
            "{format}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let bytes = fs::read(output).expect("read diagram");
        match format {
            "svg" => assert!(String::from_utf8(bytes).unwrap().contains("C19")),
            "png" => assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n")),
            "jpg" => assert!(bytes.starts_with(b"\xff\xd8")),
            "pdf" => assert!(bytes.starts_with(b"%PDF-")),
            _ => unreachable!(),
        }
    }
}

#[cfg(all(
    feature = "diagram-class",
    feature = "layout-elk",
    feature = "parallel-markdown"
))]
#[test]
fn native_batch_completes_multiple_nested_class_diagrams() {
    use std::fs;

    let tmp = tempfile::tempdir().expect("tempdir");
    let input = tmp.path().join("input.md");
    let output_dir = tmp.path().join("rendered");
    let source = include_str!("../../merman-rustdoc/tests/fixtures/class_nested_namespaces.mmd");
    fs::write(
        &input,
        format!("```mermaid\n{source}\n```\n\n```mermaid\n{source}\n```\n"),
    )
    .expect("write Markdown");
    let mut command = Command::new(assert_cmd::cargo_bin!("merman-cli"));
    command
        .args(["batch", "--jobs", "2", "--output-dir"])
        .arg(&output_dir)
        .arg(&input);
    let result = run_with_timeout(command, Duration::from_secs(30));
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let svgs = fs::read_dir(output_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "svg"))
        .collect::<Vec<_>>();
    assert_eq!(svgs.len(), 2);
    for svg in svgs {
        assert!(fs::read_to_string(svg.path()).unwrap().contains("C19"));
    }
}
