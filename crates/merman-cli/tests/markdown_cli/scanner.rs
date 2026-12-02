use super::support;

use std::fs;
use std::path::Path;
use std::process::Command;
use support::exit_code;

fn run(cwd: &Path, args: &[&str]) -> std::process::Output {
    Command::new(assert_cmd::cargo_bin!("merman-cli"))
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("run merman-cli")
}

fn svg_count(directory: &Path) -> usize {
    fs::read_dir(directory)
        .expect("read output directory")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "svg"))
        .count()
}

#[test]
fn native_and_mmdc_route_to_distinct_scanner_snapshots() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let input = tmp.path().join("dialects.md");
    let source = concat!(
        "# Dialects\n",
        "```mermaid\nflowchart LR\nA-->B\n```\n",
        "```Mermaid\nflowchart LR\nB-->C\n```\n",
        "~~~mermaid\nflowchart LR\nC-->D\n~~~\n",
        "```` mermaid\nflowchart LR\nD-->E\n````\n",
        ":::mermaid title=Native\nflowchart LR\nE-->F\n:::\n",
        "~~~mermaid\nflowchart LR\nF-->G\n",
    );
    fs::write(&input, source).expect("write Markdown");

    let strict = run(
        tmp.path(),
        &["mmdc", "-i", "dialects.md", "-o", "strict.md", "--quiet"],
    );
    assert_eq!(exit_code(strict.status), 0, "{:?}", strict.stderr);
    assert_eq!(svg_count(tmp.path()), 1);
    let strict_document = fs::read_to_string(tmp.path().join("strict.md")).expect("strict output");
    assert_eq!(strict_document.matches("![diagram]").count(), 1);
    assert!(strict_document.contains("```Mermaid"));
    assert!(strict_document.contains("~~~mermaid"));

    let native = run(
        tmp.path(),
        &["batch", "dialects.md", "--output-dir", "native", "--quiet"],
    );
    assert_eq!(exit_code(native.status), 0, "{:?}", native.stderr);
    assert_eq!(svg_count(&tmp.path().join("native")), 6);
    let native_document =
        fs::read_to_string(tmp.path().join("native/dialects.md")).expect("native output");
    assert_eq!(native_document.matches("![diagram]").count(), 6);
}

#[test]
fn native_batch_rewrites_quoted_diagrams_and_rebases_only_markdown_destinations() {
    let temp = tempfile::tempdir().expect("tempdir");
    let docs = temp.path().join("docs");
    fs::create_dir(&docs).unwrap();
    let protected = concat!(
        "<!--\n",
        "```mermaid\nnot a diagram\n```\n",
        ":::mermaid\nnot a diagram\n:::\n",
        "[comment](./hidden.md)\n",
        "-->\n\n",
        "    ```mermaid\n    not a diagram\n    ```\n\n",
        "`[code](./hidden.md)` [local](#here) [root](/root.md) ",
        "[remote](https://example.test/doc) [cdn](//example.test/img)\n\n",
    );
    let quoted = concat!(
        "> - ```Mermaid\n",
        ">   flowchart LR\n",
        ">   A[Quoted diagram]-->B\n",
        ">   ```\n",
        ">   After\n\n",
    );
    let links = concat!(
        "[![icon](./image%20one.png?light=1&dark=2#view)](<./notes (final).md> \"literal ](title)\")\n\n",
        "![ref][pic] [query](?raw=1)\n\n",
        "> [pic]:\n",
        ">   <./image two.png> 'ref title'\n",
        "> [continued](\n",
        ">   ./notes\\(draft\\).md)\n\n",
        "> > [guide\n",
        "> > ](./intro.md \"literal ](title)\")\n",
    );
    let source = format!("{protected}{quoted}{links}");
    fs::write(docs.join("guide.md"), &source).unwrap();

    let output = run(temp.path(), &["batch", "docs/guide.md", "--quiet"]);
    assert_eq!(exit_code(output.status), 0, "{:?}", output.stderr);
    let destination = docs.join("guide.merman");
    assert_eq!(svg_count(&destination), 1);
    let svg = fs::read_to_string(destination.join("guide-1.svg")).unwrap();
    assert!(svg.contains("Quoted diagram"));
    let rewritten = fs::read_to_string(destination.join("guide.md")).unwrap();
    let expected_links = concat!(
        "[![icon](../image%20one.png?light=1&dark=2#view)](<../notes (final).md> \"literal ](title)\")\n\n",
        "![ref][pic] [query](../guide.md?raw=1)\n\n",
        "> [pic]:\n",
        ">   <../image two.png> 'ref title'\n",
        "> [continued](\n",
        ">   ../notes\\(draft\\).md)\n\n",
        "> > [guide\n",
        "> > ](../intro.md \"literal ](title)\")\n",
    );
    assert_eq!(
        rewritten,
        format!("{protected}> - ![diagram](./guide-1.svg)\n>   After\n\n{expected_links}")
    );
}

#[test]
fn native_and_mmdc_treat_relocation_differently_even_without_diagrams() {
    let temp = tempfile::tempdir().expect("tempdir");
    let output_dir = temp.path().join("out");
    fs::create_dir(&output_dir).unwrap();
    let source = "[guide](\x0c./guide.md)\n\n[unused]: ./unused.md\n";
    fs::write(temp.path().join("plain.md"), source).unwrap();

    let output = run(
        temp.path(),
        &["batch", "plain.md", "--output-dir", "out", "--quiet"],
    );
    assert_eq!(exit_code(output.status), 0, "{:?}", output.stderr);
    assert_eq!(
        fs::read_to_string(output_dir.join("plain.md")).unwrap(),
        "[guide](\x0c../guide.md)\n\n[unused]: ../unused.md\n"
    );
    let output = run(
        temp.path(),
        &["mmdc", "-i", "plain.md", "-o", "out/strict.md", "--quiet"],
    );
    assert_eq!(exit_code(output.status), 0, "{:?}", output.stderr);
    assert_eq!(
        fs::read_to_string(output_dir.join("strict.md")).unwrap(),
        source
    );
}

#[test]
fn strict_scanner_preserves_the_pinned_regex_quirks() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fs::write(
        tmp.path().join("quirks.md"),
        concat!(
            "````text\n",
            "`::mermaid\n",
            "flowchart LR\n",
            "A-->B\n",
            ":`:\n",
            "````\n",
            ":::mermaid\n",
            "flowchart LR\n",
            "B-->C:::\n",
        ),
    )
    .expect("write strict fixture");

    let output = run(
        tmp.path(),
        &["mmdc", "-i", "quirks.md", "-o", "quirks.svg", "--quiet"],
    );

    assert_eq!(exit_code(output.status), 0, "{:?}", output.stderr);
    assert!(tmp.path().join("quirks-1.svg").exists());
    assert!(tmp.path().join("quirks-2.svg").exists());
    assert!(!tmp.path().join("quirks-3.svg").exists());
    assert!(!tmp.path().join("quirks.svg").exists());
}

#[test]
fn native_accepts_mdx_and_mmdc_accepts_uppercase_markdown() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let source = "```mermaid\nflowchart LR\nA-->B\n```\n";
    fs::write(tmp.path().join("input.mdx"), source).expect("write MDX");
    fs::write(tmp.path().join("input.MD"), source).expect("write uppercase Markdown");

    let native = run(
        tmp.path(),
        &[
            "batch",
            "input.mdx",
            "--output-dir",
            "native-mdx",
            "--quiet",
        ],
    );
    assert_eq!(exit_code(native.status), 0, "{:?}", native.stderr);
    assert!(tmp.path().join("native-mdx/input-1.svg").exists());

    let mdx = run(
        tmp.path(),
        &["mmdc", "-i", "input.mdx", "-o", "mdx.svg", "--quiet"],
    );
    assert_eq!(exit_code(mdx.status), 1, "{:?}", mdx.stderr);
    assert!(!tmp.path().join("mdx.svg").exists());
    assert!(!tmp.path().join("mdx-1.svg").exists());

    let uppercase = run(
        tmp.path(),
        &["mmdc", "-i", "input.MD", "-o", "uppercase.SVG", "--quiet"],
    );
    assert_eq!(exit_code(uppercase.status), 0, "{:?}", uppercase.stderr);
    let entries: Vec<String> = fs::read_dir(tmp.path())
        .expect("read tempdir")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        entries.iter().any(|name| name == "uppercase-1.SVG"),
        "expected exact uppercase-1.SVG preserving output extension case, found: {entries:?}"
    );
}

#[test]
fn strict_zero_chart_and_native_line_endings_remain_observable() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let plain = "# No diagrams\r\n\r\nPlain text.\r\n";
    fs::write(tmp.path().join("plain.md"), plain).expect("write plain Markdown");

    let image = run(
        tmp.path(),
        &["mmdc", "-i", "plain.md", "-o", "plain.svg", "--quiet"],
    );
    assert_eq!(exit_code(image.status), 0, "{:?}", image.stderr);
    assert!(!tmp.path().join("plain.svg").exists());
    assert!(!tmp.path().join("plain-1.svg").exists());

    let document = run(
        tmp.path(),
        &["mmdc", "-i", "plain.md", "-o", "plain.out.md", "--quiet"],
    );
    assert_eq!(exit_code(document.status), 0, "{:?}", document.stderr);
    assert_eq!(
        fs::read(tmp.path().join("plain.out.md")).expect("read passthrough"),
        plain.as_bytes()
    );

    fs::write(
        tmp.path().join("crlf.md"),
        "```Mermaid\r\nflowchart LR\r\nA-->B\r\n```\r\nafter\r\n",
    )
    .expect("write CRLF Markdown");
    let native = run(
        tmp.path(),
        &["batch", "crlf.md", "--output-dir", "native-crlf", "--quiet"],
    );
    assert_eq!(exit_code(native.status), 0, "{:?}", native.stderr);
    let rewritten = fs::read(tmp.path().join("native-crlf/crlf.md")).expect("rewritten");
    assert!(
        rewritten
            .windows(b"\r\nafter\r\n".len())
            .any(|window| window == b"\r\nafter\r\n"),
        "native rewrite must retain the closing CRLF: {:?}",
        String::from_utf8_lossy(&rewritten)
    );
}

#[test]
fn chart_limit_errors_name_the_rejected_fence_location() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fs::write(
        tmp.path().join("limit.md"),
        concat!(
            "```mermaid\nflowchart LR\nA-->B\n```\n",
            "标题\n",
            "  ```Mermaid\nflowchart LR\nB-->C\n```\n",
        ),
    )
    .expect("write limit fixture");

    let output = run(
        tmp.path(),
        &[
            "batch",
            "limit.md",
            "--output-dir",
            "limited",
            "--resource-limit",
            "max_markdown_charts=1",
        ],
    );
    let stderr = String::from_utf8(output.stderr).expect("stderr UTF-8");

    assert_eq!(exit_code(output.status), 1, "{stderr}");
    assert!(stderr.contains("Markdown chart 2"), "{stderr}");
    assert!(stderr.contains("line 6, column 3"), "{stderr}");
    assert!(!tmp.path().join("limited/limit-1.svg").exists());

    fs::write(
        tmp.path().join("strict-limit.md"),
        concat!(
            "```mermaid\nflowchart LR\nA-->B\n```\n",
            "\u{2028}\t```mermaid\nflowchart LR\nB-->C\n```\n",
        ),
    )
    .expect("write strict limit fixture");
    let strict = run(
        tmp.path(),
        &[
            "mmdc",
            "-i",
            "strict-limit.md",
            "-o",
            "strict-limit.svg",
            "--resource-limit",
            "max_markdown_charts=1",
        ],
    );
    let strict_stderr = String::from_utf8(strict.stderr).expect("strict stderr UTF-8");

    assert_eq!(exit_code(strict.status), 1, "{strict_stderr}");
    assert!(
        strict_stderr.contains("Markdown chart 2"),
        "{strict_stderr}"
    );
    assert!(
        strict_stderr.contains("line 6, column 2"),
        "{strict_stderr}"
    );
    assert!(!tmp.path().join("strict-limit-1.svg").exists());
}

#[test]
fn render_errors_name_the_chart_and_native_fence_location() {
    let tmp = tempfile::tempdir().expect("tempdir");
    fs::write(
        tmp.path().join("render-error.md"),
        "# Document\n\n ```Mermaid\nflowchart LR\nA-->B\n```\n",
    )
    .expect("write render error fixture");

    let output = run(
        tmp.path(),
        &[
            "batch",
            "render-error.md",
            "--output-dir",
            "render-error",
            "--resource-limit",
            "max_staged_bytes=1",
        ],
    );
    let stderr = String::from_utf8(output.stderr).expect("stderr UTF-8");

    assert_eq!(exit_code(output.status), 1, "{stderr}");
    assert!(stderr.contains("Markdown chart 1"), "{stderr}");
    assert!(stderr.contains("line 3, column 2"), "{stderr}");
    assert!(!tmp.path().join("render-error/render-error-1.svg").exists());
}
