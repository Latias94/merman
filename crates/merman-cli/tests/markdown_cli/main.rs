#![cfg(feature = "markdown")]

#[path = "../support/mod.rs"]
mod support;

mod scanner;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const TWO_CHARTS: &str = concat!(
    "# Diagrams\n\n",
    "```mermaid\n",
    "flowchart LR\n",
    "A[First]-->B[One]\n",
    "```\n\n",
    "```mermaid\n",
    "sequenceDiagram\n",
    "Alice->>Bob: Second\n",
    "```\n",
);

#[cfg(feature = "diagram-er")]
const ISSUE_276_ER: &str = concat!(
    "```mermaid\n",
    "erDiagram\n",
    "    accDescr: Test Description\n",
    "\n",
    "    a ::: A {\n",
    "        uuid id\n",
    "    }\n",
    "```\n",
);

fn cli() -> PathBuf {
    assert_cmd::cargo::cargo_bin!("merman-cli").to_path_buf()
}

fn run_in(directory: &Path, args: &[&str]) -> Output {
    Command::new(cli())
        .current_dir(directory)
        .args(args)
        .output()
        .expect("run merman-cli")
}

fn run_with_stdin(directory: &Path, args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(cli())
        .current_dir(directory)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn merman-cli");
    child
        .stdin
        .take()
        .expect("child stdin")
        .write_all(stdin.as_bytes())
        .expect("write child stdin");
    child.wait_with_output().expect("wait for merman-cli")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn exit_code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "exit={:?}\nstderr:\n{}",
        output.status.code(),
        stderr(output)
    );
}

#[test]
fn markdown_backup_budget_rejects_aggregate_existing_outputs_for_both_dialects() {
    for (command, manifest_name) in [
        (
            &["batch", "input.md", "--output-dir", "out"][..],
            ".merman-manifest.json",
        ),
        (
            &["mmdc", "-i", "input.md", "-o", "out/input.md"][..],
            "input.md.merman-manifest.json",
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("input.md"), TWO_CHARTS).unwrap();
        let root = temp.path().join("out");
        fs::create_dir(&root).unwrap();
        let mut args = command.to_vec();
        args.extend(["--resource-limit", "max_staged_bytes=65536", "--quiet"]);
        assert_success(&run_in(temp.path(), &args));
        let wire = manifest(&root.join(manifest_name));
        if command[0] == "mmdc" {
            assert_eq!(wire["version"], 2);
            assert!(wire.get("artifact_sha256").is_none() && wire.get("artifact_bytes").is_none());
        } else {
            assert_eq!(wire["version"], 3);
            assert_eq!(wire["artifact_sha256"].as_array().unwrap().len(), 2);
            assert_eq!(wire["artifact_bytes"].as_array().unwrap().len(), 2);
        }

        let targets = [
            ("input.md", vec![b'd'; 40 * 1024]),
            ("input-1.svg", vec![b'a'; 40 * 1024]),
            ("input-2.svg", fs::read(root.join("input-2.svg")).unwrap()),
            (manifest_name, fs::read(root.join(manifest_name)).unwrap()),
        ];
        for (path, bytes) in &targets[..2] {
            fs::write(root.join(path), bytes).unwrap();
        }
        let failure = run_in(temp.path(), &args);
        assert_eq!(exit_code(&failure), 1, "{}", stderr(&failure));
        let stderr = stderr(&failure);
        assert!(
            stderr.contains("resource limit exceeded: max_staged_bytes"),
            "{stderr}"
        );
        for (path, bytes) in targets {
            assert_eq!(fs::read(root.join(path)).unwrap(), bytes, "{path}");
        }
        assert!(!root.join(".merman.transaction").exists());
    }
}

#[test]
fn native_batch_backup_budget_includes_deleted_stale_artifacts() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("input.md");
    fs::write(&input, TWO_CHARTS).unwrap();
    let root = temp.path().join("out");
    let mut args = [
        "batch",
        "input.md",
        "--output-dir",
        "out",
        "--resource-limit",
        "max_staged_bytes=65536",
        "--quiet",
    ];
    assert_success(&run_in(temp.path(), &args));

    let stale = root.join("input-2.svg");
    let old = fs::read(&stale).unwrap();
    let manifest = root.join(".merman-manifest.json");
    let previous = fs::read(&manifest).unwrap();
    let backup_bytes = [
        "input.md",
        "input-1.svg",
        "input-2.svg",
        ".merman-manifest.json",
    ]
    .iter()
    .map(|name| fs::metadata(root.join(name)).unwrap().len())
    .sum::<u64>();
    let reduced_limit = format!("max_staged_bytes={}", backup_bytes - 1);
    args[5] = &reduced_limit;
    fs::write(&input, "# No charts\n").unwrap();
    let failure = run_in(temp.path(), &args);
    assert_eq!(exit_code(&failure), 1, "{}", stderr(&failure));
    assert!(
        stderr(&failure).contains("resource limit exceeded: max_staged_bytes"),
        "{}",
        stderr(&failure)
    );
    assert_eq!(fs::read(stale).unwrap(), old);
    assert_eq!(fs::read(manifest).unwrap(), previous);
    assert!(!root.join(".merman.transaction").exists());
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn batch_reports_all_failed_charts_without_publishing_successes() {
    let root = tempfile::tempdir().unwrap();
    let mut args = vec!["batch", "input.md", "--output-dir", "out"];
    if cfg!(feature = "parallel-markdown") {
        args.extend(["--jobs", "2"]);
    }
    fs::write(
        root.path().join("input.md"),
        "```mermaid\nflowchart TD\nA --> B\n```\n",
    )
    .unwrap();
    assert_success(&run_in(root.path(), &args));
    fs::write(
        root.path().join("input.md"),
        "```mermaid\nnot a diagram\n```\n\n```mermaid\nflowchart LR\nA --> B\n```\n\n```mermaid\nalso not a diagram\n```\n",
    )
    .unwrap();
    let before = snapshot_tree(root.path());
    let output = run_in(root.path(), &args);
    let stderr = stderr(&output);
    assert_eq!(exit_code(&output), 1, "{stderr}");
    assert!(
        stderr.contains("Markdown chart 1 at line 1, column 1"),
        "{stderr}"
    );
    assert!(
        stderr.contains("Markdown chart 3 at line 10, column 1"),
        "{stderr}"
    );
    assert!(!stderr.contains("Markdown chart 2"), "{stderr}");
    assert_eq!(snapshot_tree(root.path()), before);
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn batch_uses_the_requested_site_font_family() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("input.md"),
        "```mermaid\nflowchart LR\nA --> B\n```\n",
    )
    .unwrap();
    assert_success(&run_in(
        root.path(),
        &[
            "batch",
            "input.md",
            "--output-dir",
            "out",
            "--font-family",
            "Site font",
        ],
    ));
    let svg = fs::read_to_string(root.path().join("out/input-1.svg")).unwrap();
    assert!(svg.contains("Site font"));
}

fn manifest(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(path).expect("read generation manifest"))
        .expect("parse generation manifest")
}

fn encoded_path_component(value: &str) -> String {
    use std::fmt::Write as _;

    #[cfg(windows)]
    let units = value.encode_utf16().map(u32::from);
    #[cfg(not(windows))]
    let units = value.as_bytes().iter().copied().map(u32::from);

    let mut encoded = String::new();
    for unit in units {
        #[cfg(windows)]
        write!(&mut encoded, "{unit:04x}").expect("encode Windows path component");
        #[cfg(not(windows))]
        write!(&mut encoded, "{unit:02x}").expect("encode path component");
    }
    encoded
}

fn snapshot_tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(root: &Path, directory: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let mut entries = fs::read_dir(directory)
            .expect("read snapshot directory")
            .collect::<Result<Vec<_>, _>>()
            .expect("read snapshot entries");
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let file_type = entry.file_type().expect("snapshot file type");
            if file_type.is_dir() {
                visit(root, &entry.path(), out);
            } else if file_type.is_file() {
                let relative = entry
                    .path()
                    .strip_prefix(root)
                    .expect("snapshot entry under root")
                    .to_path_buf();
                out.insert(
                    relative,
                    fs::read(entry.path()).expect("read snapshot file"),
                );
            }
        }
    }

    let mut snapshot = BTreeMap::new();
    visit(root, root, &mut snapshot);
    snapshot
}

#[cfg(feature = "diagram-er")]
fn assert_svg_accessibility(path: &Path, title: Option<&str>, desc: Option<&str>) {
    let svg = fs::read_to_string(path).expect("read generated SVG");
    let document = roxmltree::Document::parse(&svg).expect("valid generated SVG XML");
    let root = document.root_element();
    assert!(root.has_tag_name(("http://www.w3.org/2000/svg", "svg")));
    let text = |tag| {
        root.children()
            .find(|node| node.has_tag_name(("http://www.w3.org/2000/svg", tag)))
            .map(|node| {
                node.descendants()
                    .filter(|child| child.is_text())
                    .filter_map(|child| child.text())
                    .collect::<String>()
            })
    };
    assert_eq!(text("title").as_deref(), title, "{}", path.display());
    assert_eq!(text("desc").as_deref(), desc, "{}", path.display());
}

#[cfg(feature = "diagram-er")]
#[test]
fn mmdc_markdown_issue_276_exact_er_description_becomes_image_alt() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("test.md"), ISSUE_276_ER).expect("write issue 276 input");

    let output = run_in(
        temp.path(),
        &["mmdc", "-i", "test.md", "-o", "test_converted.md"],
    );
    assert_success(&output);

    assert_svg_accessibility(
        &temp.path().join("test_converted-1.svg"),
        None,
        Some("Test Description"),
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("test_converted.md"))
            .expect("read issue 276 Markdown output"),
        "![Test Description](./test_converted-1.svg)\n"
    );
}

#[cfg(all(
    feature = "diagram-er",
    feature = "diagram-flowchart",
    feature = "diagram-sequence"
))]
#[test]
fn markdown_accessibility_metadata_stays_with_each_chart_in_mixed_batches() {
    let source = [
        ISSUE_276_ER,
        concat!(
            "```mermaid\nsequenceDiagram\n",
            "    accTitle: Calls \"quoted\" \\ route\n",
            "    accDescr: Second [chart] \\ path & \"quoted\"\n",
            "    Alice->>Bob: Hello\n```\n",
        ),
        concat!(
            "```mermaid\nflowchart LR\n",
            "    accDescr {\n",
            "        First [line] & one\n",
            "        Second \\ line\n",
            "    }\n",
            "    A-->B\n```\n",
        ),
        concat!(
            "```mermaid\nerDiagram\n",
            "    accTitle: Title only\n",
            "    a {\n        uuid id\n    }\n```\n",
        ),
        concat!(
            "```mermaid\nerDiagram\n",
            "    accDescr {}\n",
            "    a {\n        uuid id\n    }\n```\n",
        ),
        "```mermaid\nerDiagram\n    a {\n        uuid id\n    }\n```\n",
    ]
    .join("\n");
    let job_counts = [
        None,
        #[cfg(feature = "parallel-markdown")]
        Some("3"),
    ];
    for jobs in job_counts {
        let temp = tempfile::tempdir().expect("tempdir");
        fs::write(temp.path().join("mixed.md"), &source).expect("write mixed Markdown input");

        for (mut args, markdown_path, artifact_directory, stem) in [
            (
                vec!["mmdc", "-i", "mixed.md", "-o", "mixed_converted.md"],
                "mixed_converted.md",
                "",
                "mixed_converted",
            ),
            (
                vec!["batch", "mixed.md", "--output-dir", "generated"],
                "generated/mixed.md",
                "generated",
                "mixed",
            ),
        ] {
            if let Some(jobs) = jobs {
                args.extend(["--jobs", jobs]);
            }
            args.push("--quiet");
            let output = run_in(temp.path(), &args);
            assert_success(&output);

            let expected = format!(
                r#"![Test Description](./{stem}-1.svg)

![Second \[chart\] \\ path & "quoted"](./{stem}-2.svg "Calls \"quoted\" \\ route")

![First \[line\] & one
Second \\ line](./{stem}-3.svg)

![diagram](./{stem}-4.svg "Title only")

![diagram](./{stem}-5.svg)

![diagram](./{stem}-6.svg)
"#
            );
            let rewritten = fs::read_to_string(temp.path().join(markdown_path))
                .expect("read mixed Markdown output");
            assert_eq!(rewritten, expected, "args={args:?}, jobs={jobs:?}");

            for (index, (title, desc)) in [
                (None, Some("Test Description")),
                (
                    Some(r#"Calls "quoted" \ route"#),
                    Some(r#"Second [chart] \ path & "quoted""#),
                ),
                (None, Some("First [line] & one\nSecond \\ line")),
                (Some("Title only"), None),
                (None, None),
                (None, None),
            ]
            .into_iter()
            .enumerate()
            {
                assert_svg_accessibility(
                    &temp
                        .path()
                        .join(artifact_directory)
                        .join(format!("{stem}-{}.svg", index + 1)),
                    title,
                    desc,
                );
            }
        }
    }
}

#[test]
fn native_batch_applies_the_selected_theme_preset() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("input.md"), TWO_CHARTS).expect("write Markdown input");

    let output = run_in(
        temp.path(),
        &[
            "batch",
            "--svg-profile",
            "parity",
            "input.md",
            "--output-dir",
            "generated",
            "--theme",
            "studio",
            "--appearance",
            "dark",
            "--quiet",
        ],
    );
    assert_success(&output);

    let svg = fs::read_to_string(temp.path().join("generated/input-1.svg"))
        .expect("read generated Flowchart SVG");
    assert!(
        svg.contains(r#"class="merman-theme-canvas""#),
        "batch rendering should compile the selected theme preset through the typed theme path: {svg}"
    );
    let baseline = run_in(
        temp.path(),
        &[
            "batch",
            "--svg-profile",
            "parity",
            "input.md",
            "--output-dir",
            "baseline",
            "--quiet",
        ],
    );
    assert_success(&baseline);
    let baseline = fs::read_to_string(temp.path().join("baseline/input-1.svg"))
        .expect("baseline Flowchart SVG");
    let node_looks = |svg: &str| {
        roxmltree::Document::parse(svg)
            .expect("valid SVG")
            .descendants()
            .filter(|node| {
                node.attribute("class")
                    .is_some_and(|classes| classes.split_whitespace().any(|class| class == "node"))
            })
            .map(|node| node.attribute("data-look").unwrap_or_default().to_owned())
            .collect::<Vec<_>>()
    };
    let baseline_looks = node_looks(&baseline);
    assert!(!baseline_looks.is_empty());
    assert_eq!(
        node_looks(&svg),
        baseline_looks,
        "a visual preset must preserve the configured default look"
    );
}

#[test]
fn native_zero_chart_generation_publishes_document_and_cleans_only_owned_stale_files() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("input.md"), TWO_CHARTS).expect("write Markdown input");

    let first = run_in(
        temp.path(),
        &["batch", "input.md", "--output-dir", "generated", "--quiet"],
    );
    assert_success(&first);

    let output_root = temp.path().join("generated");
    assert!(output_root.join("input-1.svg").is_file());
    assert!(output_root.join("input-2.svg").is_file());
    fs::write(output_root.join("unowned.keep"), b"not owned by Merman")
        .expect("write unowned file");

    let empty = "# No diagrams\n\nPlain text.\n";
    fs::write(temp.path().join("input.md"), empty).expect("replace Markdown input");
    let second = run_in(
        temp.path(),
        &["batch", "input.md", "--output-dir", "generated", "--quiet"],
    );
    assert_success(&second);

    assert_eq!(
        fs::read_to_string(output_root.join("input.md")).expect("read rewritten document"),
        empty
    );
    assert!(!output_root.join("input-1.svg").exists());
    assert!(!output_root.join("input-2.svg").exists());
    assert_eq!(
        fs::read(output_root.join("unowned.keep")).expect("read unowned file"),
        b"not owned by Merman"
    );
    assert!(output_root.join(".merman.lock").is_file());
    assert!(!output_root.join(".merman.transaction").exists());

    let manifest = manifest(&output_root.join(".merman-manifest.json"));
    assert_eq!(manifest["owner"]["dialect"], "native_batch_v1");
    assert_eq!(manifest["artifacts"].as_array().map(Vec::len), Some(0));
    assert!(!manifest["document"].is_null());
}

#[cfg(feature = "pdf")]
#[test]
fn native_format_migration_replaces_only_the_owned_artifact_namespace() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("input.md"), TWO_CHARTS).expect("write Markdown input");

    let first = run_in(
        temp.path(),
        &["batch", "input.md", "--output-dir", "generated", "--quiet"],
    );
    assert_success(&first);

    let output_root = temp.path().join("generated");
    assert!(output_root.join("input-1.svg").is_file());
    assert!(output_root.join("input-2.svg").is_file());
    fs::write(output_root.join("unowned.keep"), b"not owned by Merman")
        .expect("write unowned file");

    let second = run_in(
        temp.path(),
        &[
            "batch",
            "input.md",
            "--output-dir",
            "generated",
            "--format",
            "pdf",
            "--quiet",
        ],
    );
    assert_success(&second);

    assert!(!output_root.join("input-1.svg").exists());
    assert!(!output_root.join("input-2.svg").exists());
    for index in 1..=2 {
        let bytes = fs::read(output_root.join(format!("input-{index}.pdf")))
            .expect("read migrated PDF artifact");
        assert!(bytes.starts_with(b"%PDF-"), "artifact {index} is not a PDF");
    }
    assert_eq!(
        fs::read(output_root.join("unowned.keep")).expect("read unowned file"),
        b"not owned by Merman"
    );
    let rewritten =
        fs::read_to_string(output_root.join("input.md")).expect("read rewritten document");
    assert!(rewritten.contains("![diagram](./input-1.pdf)"));
    assert!(rewritten.contains("![diagram](./input-2.pdf)"));

    let empty = "# No diagrams after migration\n";
    fs::write(temp.path().join("input.md"), empty).expect("write empty generation");
    let third = run_in(
        temp.path(),
        &["batch", "input.md", "--output-dir", "generated", "--quiet"],
    );
    assert_success(&third);
    assert!(!output_root.join("input-1.pdf").exists());
    assert!(!output_root.join("input-2.pdf").exists());
    assert!(!output_root.join("input-1.svg").exists());
    assert_eq!(
        fs::read_to_string(output_root.join("input.md")).expect("read empty generation"),
        empty
    );
    assert_eq!(
        fs::read(output_root.join("unowned.keep")).expect("read retained unowned file"),
        b"not owned by Merman"
    );
}

#[test]
fn forged_native_namespace_is_never_deletion_authority() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(
        temp.path().join("input.md"),
        "```mermaid\nflowchart LR\nA-->B\n```\n",
    )
    .expect("write Markdown input");

    let baseline = run_in(
        temp.path(),
        &["batch", "input.md", "--output-dir", "generated", "--quiet"],
    );
    assert_success(&baseline);

    let output_root = temp.path().join("generated");
    let manifest_path = output_root.join(".merman-manifest.json");
    let protected = output_root.join("input-1.txt");
    fs::write(&protected, b"not a Merman artifact").expect("write protected file");

    let mut forged = manifest(&manifest_path);
    forged["owner"]["namespace"]["extension"] =
        serde_json::Value::String(encoded_path_component("txt"));
    forged["artifacts"] = serde_json::json!([[encoded_path_component("input-1.txt")]]);
    fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&forged).expect("encode forged manifest"),
    )
    .expect("write forged manifest");

    let rerun = run_in(
        temp.path(),
        &["batch", "input.md", "--output-dir", "generated", "--quiet"],
    );
    assert_eq!(exit_code(&rerun), 3, "stderr:\n{}", stderr(&rerun));
    assert!(
        stderr(&rerun).contains("unsupported native artifact namespace"),
        "stderr:\n{}",
        stderr(&rerun)
    );
    assert_eq!(
        fs::read(&protected).expect("read protected file"),
        b"not a Merman artifact"
    );
    assert!(!output_root.join(".merman.transaction").exists());
}

#[cfg(feature = "pdf")]
#[test]
fn native_format_migration_rejects_a_stale_artifact_hardlinked_to_the_input() {
    let temp = tempfile::tempdir().expect("tempdir");
    let input = temp.path().join("input.md");
    fs::write(&input, "```mermaid\nflowchart LR\nA-->B\n```\n").expect("write Markdown input");

    let baseline = run_in(
        temp.path(),
        &["batch", "input.md", "--output-dir", "generated", "--quiet"],
    );
    assert_success(&baseline);

    let output_root = temp.path().join("generated");
    let stale = output_root.join("input-1.svg");
    fs::remove_file(&stale).expect("remove prior artifact");
    fs::hard_link(&input, &stale).expect("hardlink stale artifact to input");
    let expected_input = fs::read(&input).expect("read input");

    let migration = run_in(
        temp.path(),
        &[
            "batch",
            "input.md",
            "--output-dir",
            "generated",
            "--format",
            "pdf",
            "--quiet",
        ],
    );
    assert_eq!(exit_code(&migration), 2, "stderr:\n{}", stderr(&migration));
    assert!(
        stderr(&migration).contains("aliases protected Input file"),
        "stderr:\n{}",
        stderr(&migration)
    );
    assert_eq!(
        fs::read(&input).expect("read preserved input"),
        expected_input
    );
    assert_eq!(
        fs::read(&stale).expect("read preserved stale hardlink"),
        expected_input
    );
    assert!(!output_root.join("input-1.pdf").exists());
    assert!(!output_root.join(".merman.transaction").exists());
}

#[test]
fn native_zero_chart_generation_skips_renderer_configuration() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("input.md"), "# No diagrams\n").expect("write Markdown input");
    fs::write(temp.path().join("invalid.json"), b"not valid JSON")
        .expect("write invalid configuration");

    let output = run_in(
        temp.path(),
        &[
            "batch",
            "input.md",
            "--output-dir",
            "generated",
            "--config-file",
            "invalid.json",
            "--quiet",
        ],
    );
    assert_success(&output);
    assert_eq!(
        fs::read_to_string(temp.path().join("generated/input.md"))
            .expect("read rewritten document"),
        "# No diagrams\n"
    );
    assert!(
        temp.path()
            .join("generated/.merman-manifest.json")
            .is_file()
    );
}

#[test]
fn renderer_configuration_failure_precedes_output_root_and_lock_creation() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(
        temp.path().join("input.md"),
        "```mermaid\nflowchart LR\nA-->B\n```\n",
    )
    .expect("write Markdown input");
    fs::write(temp.path().join("invalid.json"), b"not valid JSON")
        .expect("write invalid configuration");

    let output = run_in(
        temp.path(),
        &[
            "batch",
            "input.md",
            "--output-dir",
            "generated",
            "--config-file",
            "invalid.json",
            "--quiet",
        ],
    );

    assert!(!output.status.success(), "renderer configuration must fail");
    assert!(
        stderr(&output).contains("invalid.json"),
        "stderr:\n{}",
        stderr(&output)
    );
    assert!(!temp.path().join("generated").exists());
    assert!(!temp.path().join("generated/.merman.lock").exists());
}

#[test]
fn strict_document_generations_never_delete_extra_numbered_outputs() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("input.md"), TWO_CHARTS).expect("write Markdown input");

    let first = run_in(
        temp.path(),
        &["mmdc", "-i", "input.md", "-o", "out.md", "--quiet"],
    );
    assert_success(&first);
    let second_artifact = fs::read(temp.path().join("out-2.svg")).expect("read second artefact");

    fs::write(
        temp.path().join("input.md"),
        "```mermaid\nflowchart LR\nA-->B\n```\n",
    )
    .expect("write one-chart input");
    let second = run_in(
        temp.path(),
        &["mmdc", "-i", "input.md", "-o", "out.md", "--quiet"],
    );
    assert_success(&second);
    assert_eq!(
        fs::read(temp.path().join("out-2.svg")).expect("read retained second artefact"),
        second_artifact,
        "strict mmdc shrink must retain extra numbered outputs"
    );

    let empty = "# No diagrams\n";
    fs::write(temp.path().join("input.md"), empty).expect("write zero-chart input");
    let third = run_in(
        temp.path(),
        &["mmdc", "-i", "input.md", "-o", "out.md", "--quiet"],
    );
    assert_success(&third);
    assert_eq!(
        fs::read_to_string(temp.path().join("out.md")).expect("read strict document"),
        empty
    );
    assert!(temp.path().join("out-1.svg").is_file());
    assert_eq!(
        fs::read(temp.path().join("out-2.svg")).expect("read retained second artefact"),
        second_artifact
    );

    let manifest = manifest(&temp.path().join("out.md.merman-manifest.json"));
    assert_eq!(manifest["owner"]["dialect"], "mmdc11_16_0");
    assert_eq!(manifest["artifacts"].as_array().map(Vec::len), Some(0));
}

#[test]
fn strict_artefacts_directory_migration_preserves_the_previous_namespace() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("input.md"), TWO_CHARTS).expect("write Markdown input");

    let first = run_in(
        temp.path(),
        &[
            "mmdc",
            "-i",
            "input.md",
            "-o",
            "out.md",
            "--artefacts",
            "assets-a",
            "--quiet",
        ],
    );
    assert_success(&first);
    let old_first =
        fs::read(temp.path().join("assets-a/out-1.svg")).expect("read previous artifact");

    let second = run_in(
        temp.path(),
        &[
            "mmdc",
            "-i",
            "input.md",
            "-o",
            "out.md",
            "--artefacts",
            "assets-b",
            "--quiet",
        ],
    );
    assert_success(&second);

    assert_eq!(
        fs::read(temp.path().join("assets-a/out-1.svg")).expect("read retained artifact"),
        old_first,
        "strict mmdc migration must not delete previous numbered outputs"
    );
    assert!(temp.path().join("assets-a/out-2.svg").is_file());
    assert!(temp.path().join("assets-b/out-1.svg").is_file());
    assert!(temp.path().join("assets-b/out-2.svg").is_file());
    let rewritten = fs::read_to_string(temp.path().join("out.md")).expect("read strict rewrite");
    assert!(rewritten.contains("![diagram](./assets-b/out-1.svg)"));
    assert!(rewritten.contains("![diagram](./assets-b/out-2.svg)"));

    #[cfg(feature = "pdf")]
    {
        let third = run_in(
            temp.path(),
            &[
                "mmdc",
                "-i",
                "input.md",
                "-o",
                "out.md",
                "--artefacts",
                "assets-b",
                "-e",
                "pdf",
                "--quiet",
            ],
        );
        assert_success(&third);
        assert!(temp.path().join("assets-b/out-1.svg").is_file());
        assert!(temp.path().join("assets-b/out-2.svg").is_file());
        for index in 1..=2 {
            let bytes = fs::read(temp.path().join(format!("assets-b/out-{index}.pdf")))
                .expect("read migrated strict PDF artifact");
            assert!(bytes.starts_with(b"%PDF-"));
        }
        let rewritten =
            fs::read_to_string(temp.path().join("out.md")).expect("read PDF strict rewrite");
        assert!(rewritten.contains("![diagram](./assets-b/out-1.pdf)"));
        assert!(rewritten.contains("![diagram](./assets-b/out-2.pdf)"));
    }
}

#[test]
fn strict_image_zero_chart_run_only_locks_and_recovers() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("input.md"), "# Nothing to render\n").expect("write input");
    fs::write(temp.path().join("out.svg"), b"template sentinel").expect("write template");
    fs::write(
        temp.path().join("out.svg.merman-manifest.json"),
        b"manifest sentinel that is deliberately not JSON",
    )
    .expect("write manifest sentinel");
    fs::write(temp.path().join("out-9.svg"), b"stale sentinel").expect("write stale sentinel");

    let output = run_in(temp.path(), &["mmdc", "-i", "input.md", "-o", "out.svg"]);
    assert_success(&output);
    assert!(stderr(&output).contains("No mermaid charts found in Markdown input"));
    assert_eq!(
        fs::read(temp.path().join("out.svg")).expect("read template"),
        b"template sentinel"
    );
    assert_eq!(
        fs::read(temp.path().join("out.svg.merman-manifest.json")).expect("read manifest"),
        b"manifest sentinel that is deliberately not JSON"
    );
    assert_eq!(
        fs::read(temp.path().join("out-9.svg")).expect("read stale artifact"),
        b"stale sentinel"
    );
    assert!(!temp.path().join("out-1.svg").exists());
    assert!(temp.path().join(".merman.lock").is_file());
    assert!(!temp.path().join(".merman.transaction").exists());
}

#[test]
fn strict_split_root_is_rejected_before_any_publication_side_effect() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::create_dir(temp.path().join("docs")).expect("create docs");
    fs::write(temp.path().join("docs/input.md"), TWO_CHARTS).expect("write input");

    let output = run_in(
        temp.path(),
        &[
            "mmdc",
            "-i",
            "docs/input.md",
            "-o",
            "docs/out.md",
            "--artefacts",
            "assets",
        ],
    );

    assert_eq!(exit_code(&output), 2, "stderr:\n{}", stderr(&output));
    assert!(
        stderr(&output).contains("split-root"),
        "unexpected stderr:\n{}",
        stderr(&output)
    );
    assert!(!temp.path().join("assets").exists());
    assert!(!temp.path().join("docs/.merman.lock").exists());
    assert!(!temp.path().join("docs/out.md").exists());
    assert!(
        !temp
            .path()
            .join("docs/out.md.merman-manifest.json")
            .exists()
    );
}

#[test]
fn strict_nested_artefacts_directory_stays_inside_the_document_transaction() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::create_dir(temp.path().join("docs")).expect("create docs");
    fs::write(temp.path().join("docs/input.md"), TWO_CHARTS).expect("write input");

    let output = run_in(
        temp.path(),
        &[
            "mmdc",
            "-i",
            "docs/input.md",
            "-o",
            "docs/out.md",
            "--artefacts",
            "docs/assets",
            "--quiet",
        ],
    );
    assert_success(&output);

    assert!(temp.path().join("docs/assets/out-1.svg").is_file());
    assert!(temp.path().join("docs/assets/out-2.svg").is_file());
    let rewritten =
        fs::read_to_string(temp.path().join("docs/out.md")).expect("read strict rewrite");
    assert!(rewritten.contains("![diagram](./assets/out-1.svg)"));
    assert!(rewritten.contains("![diagram](./assets/out-2.svg)"));
    assert!(temp.path().join("docs/.merman.lock").is_file());
    assert!(!temp.path().join("docs/assets/.merman.lock").exists());
}

#[cfg(unix)]
#[test]
fn strict_nested_artefacts_symlink_keeps_requested_url_and_uses_approved_directory() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("tempdir");
    fs::create_dir(temp.path().join("docs")).expect("create docs");
    fs::create_dir(temp.path().join("docs/real-assets")).expect("create real artefacts directory");
    symlink("real-assets", temp.path().join("docs/assets")).expect("create artefacts symlink");
    fs::write(temp.path().join("docs/input.md"), TWO_CHARTS).expect("write input");

    let output = run_in(
        temp.path(),
        &[
            "mmdc",
            "-i",
            "docs/input.md",
            "-o",
            "docs/out.md",
            "--artefacts",
            "docs/assets",
            "--quiet",
        ],
    );
    assert_success(&output);

    assert!(temp.path().join("docs/real-assets/out-1.svg").is_file());
    assert!(temp.path().join("docs/real-assets/out-2.svg").is_file());
    let rewritten =
        fs::read_to_string(temp.path().join("docs/out.md")).expect("read strict rewrite");
    assert!(rewritten.contains("![diagram](./assets/out-1.svg)"));
    assert!(rewritten.contains("![diagram](./assets/out-2.svg)"));
}

#[test]
fn malformed_or_wrong_owner_manifest_fails_closed_before_rendering() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("input.md"), TWO_CHARTS).expect("write input");
    fs::write(
        temp.path().join("out.md.merman-manifest.json"),
        b"not valid JSON",
    )
    .expect("write malformed manifest");

    let malformed = run_in(
        temp.path(),
        &["mmdc", "-i", "input.md", "-o", "out.md", "--quiet"],
    );
    assert_eq!(exit_code(&malformed), 3, "stderr:\n{}", stderr(&malformed));
    assert!(!temp.path().join("out.md").exists());
    assert!(!temp.path().join("out-1.svg").exists());
    assert!(!temp.path().join(".merman.transaction").exists());

    fs::remove_file(temp.path().join("out.md.merman-manifest.json"))
        .expect("remove malformed manifest");
    let baseline = run_in(
        temp.path(),
        &["mmdc", "-i", "input.md", "-o", "out.md", "--quiet"],
    );
    assert_success(&baseline);
    fs::copy(
        temp.path().join("out.md.merman-manifest.json"),
        temp.path().join("other.md.merman-manifest.json"),
    )
    .expect("copy manifest to another owner");

    let wrong_owner = run_in(
        temp.path(),
        &["mmdc", "-i", "input.md", "-o", "other.md", "--quiet"],
    );
    assert_eq!(
        exit_code(&wrong_owner),
        3,
        "stderr:\n{}",
        stderr(&wrong_owner)
    );
    assert!(stderr(&wrong_owner).contains("different Markdown dialect, owner"));
    assert!(!temp.path().join("other.md").exists());
    assert!(!temp.path().join("other-1.svg").exists());
    assert!(!temp.path().join(".merman.transaction").exists());
}

#[test]
fn render_failures_preserve_the_complete_previous_generation() {
    let temp = tempfile::tempdir().expect("tempdir");
    let input = temp.path().join("input.md");
    fs::write(
        &input,
        concat!(
            "```mermaid\nflowchart LR\nA-->B\n```\n",
            "```mermaid\nflowchart LR\nB-->C\n```\n",
            "```mermaid\nflowchart LR\nC-->D\n```\n",
        ),
    )
    .expect("write baseline");
    let baseline = run_in(
        temp.path(),
        &["batch", "input.md", "--output-dir", "generated", "--quiet"],
    );
    assert_success(&baseline);
    let output_root = temp.path().join("generated");
    let expected = snapshot_tree(&output_root);

    let job_counts = [
        None,
        #[cfg(feature = "parallel-markdown")]
        Some("3"),
    ];
    for jobs in job_counts {
        for failed_index in 0..3 {
            let definitions = [
                "flowchart LR\nA-->B\n",
                "flowchart LR\nB-->C\n",
                "flowchart LR\nC-->D\n",
            ];
            let mut source = String::new();
            for (index, definition) in definitions.iter().enumerate() {
                source.push_str("```mermaid\n");
                if index == failed_index {
                    source.push_str("definitely not a Mermaid diagram\n");
                } else {
                    source.push_str(definition);
                }
                source.push_str("```\n");
            }
            fs::write(&input, source).expect("write failing generation");

            let mut args = vec!["batch", "input.md", "--output-dir", "generated"];
            if let Some(jobs) = jobs {
                args.extend(["--jobs", jobs]);
            }
            args.push("--quiet");
            let output = run_in(temp.path(), &args);
            assert_eq!(exit_code(&output), 1, "stderr:\n{}", stderr(&output));
            assert!(
                stderr(&output).contains(&format!("Markdown chart {}", failed_index + 1)),
                "error must be stable by source index:\n{}",
                stderr(&output)
            );
            assert_eq!(
                snapshot_tree(&output_root),
                expected,
                "failed chart {failed_index} with jobs={jobs:?} changed the prior generation"
            );
            assert!(!output_root.join(".merman.transaction").exists());
        }
    }
}

#[cfg(feature = "parallel-markdown")]
#[test]
fn parallel_batch_rewrite_and_manifest_use_source_order() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(
        temp.path().join("ordered.md"),
        concat!(
            "one\n```mermaid\nflowchart LR\nA-->B\n```\n",
            "two\n```mermaid\nflowchart LR\nB-->C\n```\n",
            "three\n```mermaid\nflowchart LR\nC-->D\n```\n",
        ),
    )
    .expect("write Markdown input");

    let output = run_in(
        temp.path(),
        &[
            "batch",
            "ordered.md",
            "--output-dir",
            "ordered.merman",
            "--jobs",
            "3",
            "--quiet",
        ],
    );
    assert_success(&output);

    let rewritten =
        fs::read_to_string(temp.path().join("ordered.merman/ordered.md")).expect("read rewrite");
    let first = rewritten.find("./ordered-1.svg").expect("first URL");
    let second = rewritten.find("./ordered-2.svg").expect("second URL");
    let third = rewritten.find("./ordered-3.svg").expect("third URL");
    assert!(first < second && second < third, "{rewritten}");

    let manifest = manifest(&temp.path().join("ordered.merman/.merman-manifest.json"));
    assert_eq!(manifest["artifacts"].as_array().map(Vec::len), Some(3));
    assert!(
        !temp
            .path()
            .join("ordered.merman/.merman.transaction")
            .exists()
    );
}

#[cfg(all(feature = "parallel-markdown", feature = "pdf"))]
#[test]
fn parallel_pdf_batch_publishes_numbered_pdf_artifacts() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("input.md"), TWO_CHARTS).expect("write Markdown input");

    let output = run_in(
        temp.path(),
        &[
            "batch",
            "input.md",
            "--output-dir",
            "pdf.merman",
            "--format",
            "pdf",
            "--jobs",
            "2",
            "--quiet",
        ],
    );
    assert_success(&output);

    for index in 1..=2 {
        let bytes =
            fs::read(temp.path().join(format!("pdf.merman/input-{index}.pdf"))).expect("read PDF");
        assert!(bytes.starts_with(b"%PDF-"), "artifact {index} is not a PDF");
    }
    let rewritten =
        fs::read_to_string(temp.path().join("pdf.merman/input.md")).expect("read rewrite");
    assert!(rewritten.contains("![diagram](./input-1.pdf)"));
    assert!(rewritten.contains("![diagram](./input-2.pdf)"));
}

#[test]
fn native_batch_stdin_requires_a_file_name_and_output_directory() {
    let temp = tempfile::tempdir().expect("tempdir");
    let output = run_with_stdin(
        temp.path(),
        &["batch", "-"],
        "```mermaid\nflowchart LR\nA-->B\n```\n",
    );

    assert_eq!(exit_code(&output), 2, "stderr:\n{}", stderr(&output));
    assert!(stderr(&output).contains("--stdin-file-name"));
    assert!(stderr(&output).contains("--output-dir"));
    assert_eq!(
        fs::read_dir(temp.path()).expect("read tempdir").count(),
        0,
        "invalid stdin invocation must not create output state"
    );
}

#[test]
fn native_batch_rebases_stdin_links_from_the_working_directory() {
    let temp = tempfile::tempdir().expect("tempdir");
    let output = run_with_stdin(
        temp.path(),
        &[
            "batch",
            "-",
            "--stdin-file-name",
            "guide.md",
            "--output-dir",
            "out",
            "--quiet",
        ],
        "[guide](./intro.md)\n",
    );
    assert_success(&output);
    assert_eq!(
        fs::read_to_string(temp.path().join("out/guide.md")).unwrap(),
        "[guide](../intro.md)\n"
    );
}
