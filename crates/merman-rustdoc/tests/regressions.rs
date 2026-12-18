#![cfg(all(feature = "svg", feature = "diagram-flowchart"))]

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

mod support;
use support::proc_macro_artifact;

#[test]
fn conditional_documentation_retains_source_order() {
    let temp = TempDir::new().expect("create unique test directory");
    let output = rustdoc(
        temp.path(),
        r#"
#[merman_rustdoc::merman(scope = "tree")]
pub mod ordered {
    /// First
    #[cfg_attr(all(not(feature = "a"), not(feature = "b")), doc = "Second")]
    /// Third
    #[cfg_attr(any(), doc = "Absent")]
    /// Fourth
    #[cfg_attr(all(doc, not(any(feature = "a", feature = "b"))), cfg_attr(any(doc, test), doc = "Fifth"))]
    /// Sixth
    pub struct Example;
}
"#,
    );
    assert_success(&output);
    let html = fs::read_to_string(
        temp.path()
            .join("doc/merman_regressions/ordered/struct.Example.html"),
    )
    .unwrap();
    let positions: Vec<_> = ["First", "Second", "Third", "Fourth", "Fifth", "Sixth"]
        .map(|text| html.find(text).expect(text))
        .into();
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "conditional doc order changed"
    );
    assert!(!html.contains("Absent"));
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
#[test]
fn non_doc_cfg_attrs_inside_a_mermaid_fence_preserve_the_diagram() {
    let temp = TempDir::new().unwrap();
    let output = rustdoc(
        temp.path(),
        r#"
#[merman_rustdoc::merman(scope = "tree")]
pub mod diagrams {
    /// ```mermaid
    #[cfg_attr(feature = "legacy", deprecated)]
    /// flowchart LR
    #[cfg_attr(all(doc, not(feature = "legacy")), cfg_attr(any(test, doctest), deprecated, doc(hidden)), allow(dead_code))]
    /// A --> B
    /// ```
    pub fn conditional() {}
}
"#,
    );
    assert_success(&output);
    let html = fs::read_to_string(
        temp.path()
            .join("doc/merman_regressions/diagrams/fn.conditional.html"),
    )
    .unwrap();
    assert!(html.contains("<svg"));
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
#[test]
fn facade_reexport_works_without_a_direct_macro_dependency() {
    let temp = TempDir::new().expect("create unique test directory");
    let (deps_dir, macro_artifact) = proc_macro_artifact();
    let facade = temp.path().join("facade.rs");
    fs::write(&facade, "pub use merman_rustdoc::{merman, __render_doc};").unwrap();
    let facade_artifact = temp.path().join("libfacade.rlib");
    let output = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .args(["--edition=2024", "--crate-type=rlib", "--crate-name=facade"])
        .arg("--extern")
        .arg(format!("merman_rustdoc={}", macro_artifact.display()))
        .args(support::dependency_args(&deps_dir))
        .arg("-o")
        .arg(&facade_artifact)
        .arg(facade)
        .output()
        .unwrap();
    assert_success(&output);
    fs::write(
        temp.path().join("Cargo.toml"),
        r#"[package]
name = "merman-regressions"
version = "0.0.0"
edition = "2024"
[dependencies]
facade = "*"
"#,
    )
    .unwrap();
    let input = temp.path().join("lib.rs");
    fs::write(
        &input,
        r#"
#[facade::merman(crate_path = "::facade", scope = "tree")]
/// Facade documentation.
pub mod example {
    /// ```mermaid
    /// flowchart LR
    /// A-->B
    /// ```
    pub struct Diagram;
}
"#,
    )
    .unwrap();
    let output = Command::new(std::env::var_os("RUSTDOC").unwrap_or_else(|| "rustdoc".into()))
        .env("CARGO_MANIFEST_DIR", temp.path())
        .env("CARGO_PKG_NAME", "merman-regressions")
        .args(["--edition=2024", "--crate-name=merman_regressions"])
        .arg("--extern")
        .arg(format!("facade={}", facade_artifact.display()))
        .args(support::dependency_args(&deps_dir))
        .arg("-o")
        .arg(temp.path().join("doc"))
        .arg(input)
        .output()
        .unwrap();
    assert_success(&output);
    let page = fs::read_to_string(
        temp.path()
            .join("doc/merman_regressions/example/index.html"),
    )
    .unwrap();
    assert!(page.contains("Facade documentation."));
    let diagram = fs::read_to_string(
        temp.path()
            .join("doc/merman_regressions/example/struct.Diagram.html"),
    )
    .unwrap();
    assert!(diagram.contains("<svg"));
}

#[test]
fn unspaced_doc_intro_preserves_four_space_code_blocks() {
    let temp = TempDir::new().expect("create unique test directory");
    let output = rustdoc(
        temp.path(),
        r#"
#[merman_rustdoc::merman]
///Summary
///
///    ```mermaid
///    flowchart TD
///    EXAMPLE-->B
///    ```
///
///    let x = 1;
///    include_mmd!("missing-example.mmd")
pub fn indented_examples() {}
"#,
    );
    assert_success(&output);

    let html = read_page(temp.path(), "fn.indented_examples.html");
    assert!(!html.contains("data-merman-rustdoc=\"true\""));
    assert_eq!(
        preformatted_text(&html, "EXAMPLE").trim(),
        "```mermaid\nflowchart TD\nEXAMPLE-->B\n```\n\nlet x = 1;\ninclude_mmd!(\"missing-example.mmd\")"
    );
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
#[test]
fn doc_alias_preserves_indentation_and_fence_continuity() {
    let temp = TempDir::new().expect("create unique test directory");
    let output = rustdoc(
        temp.path(),
        r#"
#[merman_rustdoc::merman]
#[doc(alias = "indented")]
///     ```mermaid
///     flowchart TD
///     A-->B
///     ```
pub fn with_indentation() {}

#[merman_rustdoc::merman]
/// ```mermaid
#[doc(alias = "interleaved")]
/// flowchart TD
/// A-->B
/// ```
pub fn with_interleaved_metadata() {}
"#,
    );
    assert_success(&output);

    for page in [
        "fn.with_indentation.html",
        "fn.with_interleaved_metadata.html",
    ] {
        assert_eq!(
            diagram_svgs(&read_page(temp.path(), page)).len(),
            2,
            "{page}"
        );
    }
}

#[test]
fn doc_hidden_does_not_disable_indented_fence_processing() {
    let temp = TempDir::new().expect("create unique test directory");
    let output = rustdoc(
        temp.path(),
        r#"
#[merman_rustdoc::merman]
#[doc(hidden)]
///     ```mermaid
///     invalid mermaid input
///     ```
pub fn hidden_with_indentation() {}
"#,
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("Mermaid block at doc line 1, column 1"),
        "{stderr}"
    );
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
#[test]
fn rustdoc_preserves_markdown_and_scopes_diagrams_to_their_embedding() {
    let temp = TempDir::new().expect("create unique test directory");
    let output = rustdoc(
        temp.path(),
        r####"
#[merman_rustdoc::merman]
#[doc = "Introduction.\n\n```mermaid\nflowchart TD\nA-->B\n```\n**After the diagram**"]
pub fn multiline_attribute() {}

#[merman_rustdoc::merman]
/** Introduction.

```mermaid
flowchart TD
A-->B
```
*/
pub fn block_comment() {}

#[merman_rustdoc::merman]
/**
 * Introduction.
 *
 * ```mermaid
 * flowchart TD
 * A-->B
 * ```
 */
pub fn decorated_block_comment() {}

#[merman_rustdoc::merman]
#[doc = "Intro"]
///
///    ```mermaid
///    flowchart TD
///    A-->B
///    ```
pub fn mixed_raw_and_line_comments() {}

#[merman_rustdoc::merman]
#[doc = concat!("Intro", ".")]
///
///     ```mermaid
///     flowchart TD
///     DYNAMIC_EXAMPLE-->B
///     ```
pub fn dynamic_intro_with_example() {}

#[merman_rustdoc::merman]
#[doc = "```mermaid\nflowchart TD\nA-->B\n```"]
#[doc = concat!("**Dynamic", " tail**")]
pub fn diagram_before_dynamic_documentation() {}

#[merman_rustdoc::merman]
#[doc = "```mermaid"]
#[allow(dead_code)]
#[doc = "flowchart TD\nA-->B\n```"]
pub fn interleaved_attributes() {}

#[merman_rustdoc::merman]
/// An example, not a diagram.
///
///     ```mermaid
///     flowchart TD
///     EXAMPLE_ONLY-->B
///     ```
///
/// <!--
/// include_mmd!("missing-comment.mmd")
/// -->
pub fn literal_markdown() {}

#[merman_rustdoc::merman(scope = "tree")]
pub mod conditional {
    #[cfg(any())]
    /// include_mmd!("missing-disabled-function.mmd")
    pub fn disabled_function() {}

    pub struct Fields {
        #[cfg(any())]
        /// include_mmd!("missing-disabled-field.mmd")
        pub disabled: u8,
        /// ```mermaid
        /// flowchart TD
        /// A-->B
        /// ```
        pub enabled: u8,
    }

    pub enum Variants {
        #[cfg(any())]
        /// include_mmd!("missing-disabled-variant.mmd")
        Disabled,
        Enabled {
            #[cfg(any())]
            /// include_mmd!("missing-disabled-variant-field.mmd")
            disabled: u8,
        },
    }
}

#[merman_rustdoc::merman(theme = "dark")]
/// ```mermaid
/// flowchart TD
/// A-->B
/// ```
pub struct RepeatedDiagram;

impl RepeatedDiagram {
    #[merman_rustdoc::merman(theme = "forest")]
    /// ```mermaid
    /// flowchart TD
    /// A-->B
    /// ```
    pub fn repeated(&self) {}
}

#[merman_rustdoc::merman(background = "#123456", id_prefix = "custom-doc")]
/// ```mermaid
/// flowchart TD
/// A-->B
/// ```
pub fn custom_background() {}

#[merman_rustdoc::merman(source = "details")]
/// ```mermaid
/// flowchart TD
/// %% <script>alert("x")</script> & 'quoted'
/// A-->B
/// ```
pub fn escaped_source() {}

#[merman_rustdoc::merman(scope = "tree", theme = "dark", background = "#112233", source = "details")]
pub mod inherited {
    /// ```mermaid
    /// flowchart TD
    /// A-->B
    /// ```
    pub fn parent_options() {}

    #[merman_rustdoc::merman(theme = "forest")]
    /// ```mermaid
    /// flowchart TD
    /// A-->B
    /// ```
    pub fn local_options() {}

    #[cfg_attr(any(), merman_rustdoc::merman(theme = "forest"))]
    /// ```mermaid
    /// flowchart TD
    /// A-->B
    /// ```
    pub fn inactive_override() {}

    #[cfg_attr(all(), merman_rustdoc::merman(theme = "forest"))]
    /// ```mermaid
    /// flowchart TD
    /// A-->B
    /// ```
    pub fn active_override() {}
}
"####,
    );
    assert_success(&output);

    for page in [
        "fn.multiline_attribute.html",
        "fn.block_comment.html",
        "fn.decorated_block_comment.html",
        "fn.mixed_raw_and_line_comments.html",
        "fn.interleaved_attributes.html",
        "conditional/struct.Fields.html",
    ] {
        let html = read_page(temp.path(), page);
        assert_eq!(
            diagram_svgs(&html).len(),
            2,
            "light and dark SVGs in {page}"
        );
        assert_background(&html, "transparent");
    }
    let multiline = read_page(temp.path(), "fn.multiline_attribute.html");
    assert!(multiline.contains("<strong>After the diagram</strong>"));
    let dynamic_tail = read_page(temp.path(), "fn.diagram_before_dynamic_documentation.html");
    assert_eq!(diagram_svgs(&dynamic_tail).len(), 2);
    assert!(dynamic_tail.contains("<strong>Dynamic tail</strong>"));
    let literal = read_page(temp.path(), "fn.literal_markdown.html");
    assert!(diagram_svgs(&literal).is_empty());
    assert!(literal.contains("EXAMPLE_ONLY"));
    assert_eq!(
        preformatted_text(&literal, "EXAMPLE_ONLY").trim(),
        "```mermaid\nflowchart TD\nEXAMPLE_ONLY-->B\n```"
    );
    let dynamic = read_page(temp.path(), "fn.dynamic_intro_with_example.html");
    assert!(diagram_svgs(&dynamic).is_empty());
    assert!(dynamic.contains("Intro."));
    assert_eq!(
        preformatted_text(&dynamic, "DYNAMIC_EXAMPLE").trim(),
        "```mermaid\nflowchart TD\nDYNAMIC_EXAMPLE-->B\n```"
    );

    let repeated = read_page(temp.path(), "struct.RepeatedDiagram.html");
    let svgs = diagram_svgs(&repeated);
    assert_eq!(
        svgs.len(),
        2,
        "both independently attributed diagrams render"
    );
    assert_unique_svg_ids(&svgs);

    let custom = read_page(temp.path(), "fn.custom_background.html");
    assert_eq!(diagram_svgs(&custom).len(), 2);
    assert_background(&custom, "#123456");
    for svg in diagram_svgs(&custom) {
        let document = roxmltree::Document::parse(svg).unwrap();
        assert!(
            document
                .root_element()
                .attribute("id")
                .unwrap()
                .contains("custom-doc"),
            "explicit ID namespace must reach the output"
        );
    }

    let source = read_page(temp.path(), "fn.escaped_source.html");
    let details_start = source
        .find("<details class=\"merman-rustdoc-source\"")
        .unwrap();
    let details = &source[details_start..];
    let details_end = details.find("</details>").unwrap() + "</details>".len();
    let document = roxmltree::Document::parse(&details[..details_end]).unwrap();
    assert!(
        !document
            .descendants()
            .any(|node| node.has_tag_name("script"))
    );
    let code = document
        .descendants()
        .find(|node| node.has_tag_name("code"))
        .unwrap();
    assert!(
        code.text()
            .unwrap()
            .contains("%% <script>alert(\"x\")</script> & 'quoted'")
    );

    for page in ["parent_options", "inactive_override"] {
        let html = read_page(temp.path(), &format!("inherited/fn.{page}.html"));
        assert_eq!(diagram_svgs(&html).len(), 1, "parent fixed theme in {page}");
        assert_background(&html, "#112233");
        assert!(html.contains("class=\"merman-rustdoc-source\""));
    }
    for page in ["local_options", "active_override"] {
        let html = read_page(temp.path(), &format!("inherited/fn.{page}.html"));
        assert_eq!(diagram_svgs(&html).len(), 1, "local fixed theme in {page}");
        assert_background(&html, "#112233");
        assert!(html.contains("class=\"merman-rustdoc-source\""));
    }
}

#[cfg(all(feature = "diagram-class", feature = "layout-elk"))]
#[test]
fn rustdoc_layout_budgets_are_configurable_inherited_and_per_diagram() {
    let temp = TempDir::new().expect("create unique test directory");
    let diagram = concat!(
        "---\nconfig:\n  layout: elk\n---\n",
        include_str!("fixtures/class_nested_namespaces.mmd")
    );
    let documentation = format!("```mermaid\n{diagram}\n```");
    let default_output = rustdoc(
        temp.path(),
        &format!(
            "#[merman_rustdoc::merman]\n#[doc = {documentation:?}]\npub fn default_budget() {{}}"
        ),
    );
    assert_success(&default_output);
    let default_html = read_page(temp.path(), "fn.default_budget.html");
    assert_eq!(diagram_svgs(&default_html).len(), 2);

    let strict_output = rustdoc(
        temp.path(),
        &format!(
            "#[merman_rustdoc::merman(resource_profile = \"interactive\", max_layout_work_units = 800_000)]\n#[doc = {documentation:?}]\npub fn strict_budget() {{}}"
        ),
    );
    assert!(!strict_output.status.success());
    let stderr = String::from_utf8_lossy(&strict_output.stderr);
    assert!(stderr.contains("max_layout_work_units"), "{stderr}");

    let repeated_documentation = format!("{documentation}\n\n{documentation}");
    let output = rustdoc(
        temp.path(),
        &format!(
            r#"
#[merman_rustdoc::merman(scope = "tree", resource_profile = "interactive", max_layout_work_units = 2_000_000)]
pub mod resource_options {{
    pub mod nested {{
        #[doc = {repeated_documentation:?}]
        pub fn inherited_budget() {{}}
    }}

    #[merman_rustdoc::merman(resource_profile = "constrained")]
    #[doc = {documentation:?}]
    pub fn inherited_limit_with_local_profile() {{}}

    #[merman_rustdoc::merman(max_layout_work_units = 1, fail = "keep-source")]
    #[doc = {documentation:?}]
    pub fn local_limit() {{}}

    #[merman_rustdoc::merman(inherit = "off", fail = "keep-source")]
    #[doc = {documentation:?}]
    pub fn reset_budget() {{}}
}}
"#,
        ),
    );
    assert_success(&output);
    let repeated = read_page(
        temp.path(),
        "resource_options/nested/fn.inherited_budget.html",
    );
    let svgs = diagram_svgs(&repeated);
    assert_eq!(
        svgs.len(),
        4,
        "each diagram and theme must receive its own inherited budget"
    );
    assert_unique_svg_ids(&svgs);
    let local_profile = read_page(
        temp.path(),
        "resource_options/fn.inherited_limit_with_local_profile.html",
    );
    assert_eq!(
        diagram_svgs(&local_profile).len(),
        2,
        "changing the resource profile must preserve the inherited explicit limit"
    );
    let reset = read_page(temp.path(), "resource_options/fn.reset_budget.html");
    assert_eq!(
        diagram_svgs(&reset).len(),
        2,
        "inherit=off restores offline defaults"
    );
    let rejected = read_page(temp.path(), "resource_options/fn.local_limit.html");
    assert!(diagram_svgs(&rejected).is_empty());
    assert_eq!(
        preformatted_text(&rejected, "classDiagram")
            .trim()
            .lines()
            .collect::<Vec<_>>(),
        diagram.trim().lines().collect::<Vec<_>>(),
        "keep-source must retain the complete rejected diagram"
    );
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
#[test]
fn renamed_dependency_supports_macro_generated_items_with_distinct_ids() {
    let temp = TempDir::new().expect("create unique test directory");
    fs::write(
        temp.path().join("Cargo.toml"),
        r#"[package]
name = "merman-regressions"
version = "0.0.0"
edition = "2024"

[dependencies]
diagrams = { package = "merman-rustdoc", version = "*" }
"#,
    )
    .unwrap();
    let output = rustdoc_with_dependency(
        temp.path(),
        r#"
pub struct Generated;

macro_rules! documented_methods {
    ($($name:ident),*) => {
        $(
            #[diagrams::merman]
            /// ```mermaid
            /// flowchart TD
            /// A-->B
            /// ```
            pub fn $name(&self) {}
        )*
    };
}

impl Generated {
    documented_methods!(first, second);
}

pub trait First {
    fn run(&self);
}

pub trait Second {
    fn run(&self);
}

pub struct SeparateInvocations;

macro_rules! implement {
    ($trait:ident) => {
        impl $trait for SeparateInvocations {
            #[diagrams::merman]
            /// ```mermaid
            /// flowchart TD
            /// A-->B
            /// ```
            fn run(&self) {}
        }
    };
}

implement!(First);
implement!(Second);

pub struct TreeGenerated;

macro_rules! implement_together {
    ($($trait:ident),*) => {
        $(
            #[diagrams::merman(scope = "tree")]
            impl $trait for TreeGenerated {
                /// ```mermaid
                /// flowchart TD
                /// A-->B
                /// ```
                fn run(&self) {}
            }
        )*
    };
}

implement_together!(First, Second);

#[diagrams::merman(scope = "tree")]
pub mod nested {
    #[cfg(any())]
    /// include_mmd!("missing-disabled.mmd")
    pub fn disabled() {}

    /// ```mermaid
    /// flowchart TD
    /// A-->B
    /// ```
    pub fn enabled() {}
}
"#,
        "diagrams",
    );
    assert_success(&output);
    let generated = read_page(temp.path(), "struct.Generated.html");
    let svgs = diagram_svgs(&generated);
    assert_eq!(
        svgs.len(),
        4,
        "two macro-generated methods each have light and dark diagrams"
    );
    assert_unique_svg_ids(&svgs);
    for page in [
        "struct.SeparateInvocations.html",
        "struct.TreeGenerated.html",
    ] {
        let html = read_page(temp.path(), page);
        let svgs = diagram_svgs(&html);
        assert_eq!(svgs.len(), 4, "both trait implementations render in {page}");
        assert_unique_svg_ids(&svgs);
    }
    let nested = read_page(temp.path(), "nested/fn.enabled.html");
    assert_eq!(diagram_svgs(&nested).len(), 2);
}

fn preformatted_text(html: &str, marker: &str) -> String {
    let example = html
        .split("<pre")
        .skip(1)
        .find(|block| block.split("</pre>").next().unwrap().contains(marker))
        .expect("indented example remains inside a preformatted block");
    let example = format!(
        "<pre{}",
        &example[..example.find("</pre>").unwrap() + "</pre>".len()]
    );
    let example = roxmltree::Document::parse(&example).unwrap();
    let code = example
        .descendants()
        .find(|node| node.has_tag_name("code"))
        .unwrap();
    code.descendants()
        .filter(roxmltree::Node::is_text)
        .filter_map(|node| node.text())
        .collect::<String>()
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
fn assert_unique_svg_ids(svgs: &[&str]) {
    let mut ids = HashSet::new();
    for svg in svgs {
        let document = roxmltree::Document::parse(svg).unwrap();
        let mut diagram_ids = 0;
        for node in document.descendants().filter(roxmltree::Node::is_element) {
            if let Some(id) = node.attribute("id") {
                diagram_ids += 1;
                assert!(ids.insert(id.to_owned()), "duplicate embedded SVG ID: {id}");
            }
        }
        assert!(diagram_ids > 1, "check internal IDs as well as the root");
    }
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
#[test]
#[cfg(feature = "parity-svg")]
fn strict_mode_rejects_html_resources_and_preserves_css_resource_filtering() {
    for (name, source, evidence, reaches_svg) in [
        (
            "html_resource",
            "flowchart TD\nA[<img src='https://example.invalid/image.png'>]",
            "https://example.invalid/image.png",
            true,
        ),
        (
            "escaped_css",
            r#"flowchart TD
A-->B
style A fill:u\72l(https://example.invalid/image.svg)"#,
            "https://example.invalid/image.svg",
            false,
        ),
    ] {
        let temp = TempDir::new().expect("create unique test directory");
        let fixture = |mode| {
            format!(
                "#[merman_rustdoc::merman(sanitize = {mode:?}, theme = \"default\")]\n{doc}\npub fn {name}() {{}}",
                doc = format!("```mermaid\n{source}\n```")
                    .lines()
                    .map(|line| format!("/// {line}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        };
        let permissive = rustdoc(temp.path(), &fixture("off"));
        assert_success(&permissive);
        let html = read_page(temp.path(), &format!("fn.{name}.html"));
        let svgs = diagram_svgs(&html);
        assert_eq!(svgs.len(), 1);
        assert_eq!(
            svgs[0].contains(evidence),
            reaches_svg,
            "unexpected renderer resource filtering: {name}"
        );

        let strict = rustdoc(temp.path(), &fixture("strict"));
        if !reaches_svg {
            // Mermaid style admission already rejects resource functions, including
            // escaped URLs. Strict embedding must preserve that safe output.
            assert_success(&strict);
            let html = read_page(temp.path(), &format!("fn.{name}.html"));
            let svgs = diagram_svgs(&html);
            assert_eq!(svgs.len(), 1);
            assert!(!svgs[0].contains(evidence));
            continue;
        }
        assert!(!strict.status.success(), "strict mode accepted {name}");
        let stderr = String::from_utf8_lossy(&strict.stderr);
        assert!(
            stderr.contains("strict") || stderr.contains("resource") || stderr.contains("sanit"),
            "expected resource validation diagnostic for {name}: {stderr}"
        );
        assert!(
            !stderr.contains("failed to parse"),
            "payload must parse: {stderr}"
        );
    }
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
#[test]
fn cargo_build_script_tracks_included_diagram_changes_and_recovery() {
    let temp = TempDir::new().expect("create unique test directory");
    let consumer = temp.path().join("consumer");
    let diagrams = consumer.join("diagrams");
    fs::create_dir(&consumer).unwrap();
    fs::create_dir(&diagrams).unwrap();
    fs::write(
        consumer.join("Cargo.toml"),
        "[package]\nname = \"tracked-diagrams\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[lib]\npath = \"lib.rs\"\n[workspace]\n",
    )
    .unwrap();
    fs::write(
        consumer.join("build.rs"),
        "fn main() { println!(\"cargo::rerun-if-changed=diagrams\"); }\n",
    )
    .unwrap();
    fs::write(
        consumer.join("lib.rs"),
        r#"
#[cfg_attr(doc, merman_rustdoc::merman(scope = "tree", fail = "keep-source", theme = "default"))]
pub struct Diagram {
    /// include_mmd!("diagrams/architecture.mmd")
    pub active: u8,
    #[cfg(any())]
    /// include_mmd!("diagrams/never-created.mmd")
    pub disabled: u8,
}
"#,
    )
    .unwrap();
    let diagram = diagrams.join("architecture.mmd");
    fs::write(&diagram, "flowchart TD\nA[FIRST_REVISION]-->B\n").unwrap();
    let (deps_dir, macro_artifact) = proc_macro_artifact();
    let flags = [
        std::ffi::OsString::from("--extern"),
        std::ffi::OsString::from(format!("merman_rustdoc={}", macro_artifact.display())),
    ]
    .into_iter()
    .chain(support::dependency_args(&deps_dir))
    .enumerate()
    .fold(std::ffi::OsString::new(), |mut encoded, (index, flag)| {
        if index != 0 {
            encoded.push("\u{1f}");
        }
        encoded.push(flag);
        encoded
    });
    let build = || {
        Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .args(["doc", "--offline", "--no-deps", "--quiet"])
            .current_dir(&consumer)
            .env("CARGO_TARGET_DIR", temp.path().join("target"))
            .env("CARGO_ENCODED_RUSTDOCFLAGS", &flags)
            .output()
            .unwrap()
    };
    let page = temp
        .path()
        .join("target/doc/tracked_diagrams/struct.Diagram.html");
    assert_success(&build());
    let html = fs::read_to_string(&page).unwrap();
    assert!(html.contains("FIRST_REVISION"));
    assert_eq!(diagram_svgs(&html).len(), 1);
    let unchanged = fs::metadata(&page).unwrap().modified().unwrap();
    assert_success(&build());
    assert_eq!(fs::metadata(&page).unwrap().modified().unwrap(), unchanged);

    std::thread::sleep(std::time::Duration::from_millis(1100));
    fs::write(&diagram, "flowchart TD\nA[SECOND_REVISION]-->B\n").unwrap();
    assert_success(&build());
    let html = fs::read_to_string(&page).unwrap();
    assert!(html.contains("SECOND_REVISION"));
    assert!(!html.contains("FIRST_REVISION"));

    std::thread::sleep(std::time::Duration::from_millis(1100));
    fs::remove_file(&diagram).unwrap();
    assert_success(&build());
    let html = fs::read_to_string(&page).unwrap();
    assert!(diagram_svgs(&html).is_empty());
    assert!(html.contains("include_mmd!"));

    std::thread::sleep(std::time::Duration::from_millis(1100));
    fs::write(&diagram, "flowchart TD\nA[RESTORED_REVISION]-->B\n").unwrap();
    assert_success(&build());
    let html = fs::read_to_string(&page).unwrap();
    assert!(html.contains("RESTORED_REVISION"));
    assert_eq!(diagram_svgs(&html).len(), 1);
}

#[test]
fn rustdoc_include_diagnostic_keeps_location_without_echoing_source() {
    let temp = TempDir::new().expect("create unique test directory");
    fs::write(
        temp.path().join("Cargo.toml"),
        "[package]\nname = \"merman-regressions\"\nversion = \"0.0.0\"\n",
    )
    .unwrap();
    let marker = "INERT_RUSTDOC_DIAGNOSTIC_FIXTURE";
    fs::write(temp.path().join("diagram.mmd"), marker).unwrap();
    let output = rustdoc(
        temp.path(),
        r#"
#[merman_rustdoc::merman(theme = "default")]
/// include_mmd!("diagram.mmd")
pub fn invalid_diagram() {}
"#,
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Mermaid block at doc line 1, column 1"),
        "{stderr}"
    );
    assert!(
        stderr.contains("failed to render Mermaid diagram #1"),
        "{stderr}"
    );
    assert!(!stderr.contains(marker), "{stderr}");
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
#[test]
fn rustdoc_renders_diagrams_inside_markdown_containers() {
    let temp = TempDir::new().expect("create unique test directory");
    fs::write(
        temp.path().join("Cargo.toml"),
        "[package]\nname = \"merman-regressions\"\nversion = \"0.0.0\"\n",
    )
    .unwrap();
    fs::write(temp.path().join("diagram.mmd"), "flowchart TD\nA-->B\n").unwrap();
    let output = rustdoc(
        temp.path(),
        r#"
#[merman_rustdoc::merman(theme = "default")]
/// > Quoted diagram.
/// >
/// > ```mermaid
/// > flowchart TD
/// > A-->B
/// > ```
/// >
/// > **Quoted tail**
///
/// **Outside quote**
pub fn quoted() {}

#[merman_rustdoc::merman(theme = "default")]
/// 1. Diagram item.
///
///    include_mmd!("diagram.mmd")
///
///    **Item tail**
///
/// 2. **Next item**
pub fn listed() {}

#[merman_rustdoc::merman(theme = "default")]
/// Reference[^diagram].
///
/// [^diagram]:
///     ```mermaid
///     flowchart TD
///     A-->B
///     ```
///
///     **Footnote tail**
pub fn footnoted() {}
"#,
    );
    assert_success(&output);
    let quoted = read_page(temp.path(), "fn.quoted.html");
    let quote_start = quoted.find("<blockquote>").unwrap();
    let quote_end = quoted[quote_start..].find("</blockquote>").unwrap() + quote_start;
    assert_eq!(diagram_svgs(&quoted[quote_start..quote_end]).len(), 1);
    assert!(quoted[quote_start..quote_end].contains("<strong>Quoted tail</strong>"));
    assert!(quoted[quote_end..].contains("<strong>Outside quote</strong>"));
    let listed = read_page(temp.path(), "fn.listed.html");
    let item_start = listed.find("Diagram item.").unwrap();
    let item_end = listed[item_start..].find("</li>").unwrap() + item_start;
    assert_eq!(diagram_svgs(&listed[item_start..item_end]).len(), 1);
    assert!(listed[item_start..item_end].contains("<strong>Item tail</strong>"));
    assert!(listed[item_end..].contains("<strong>Next item</strong>"));
    let footnoted = read_page(temp.path(), "fn.footnoted.html");
    let note_start = footnoted.find("id=\"fn1\"").unwrap();
    let note_end = footnoted[note_start..].find("</li>").unwrap() + note_start;
    assert_eq!(diagram_svgs(&footnoted[note_start..note_end]).len(), 1);
    assert!(footnoted[note_start..note_end].contains("<strong>Footnote tail</strong>"));
}

#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-shoal"
))]
#[test]
fn rustdoc_math_requires_explicit_feature() {
    let temp = TempDir::new().expect("create unique test directory");
    let output = rustdoc(
        temp.path(),
        r####"
#[merman_rustdoc::merman(theme = "default")]
/// ```mermaid
/// flowchart TD
/// A["$$x^2$$"] --> B
/// ```
pub fn math_diagram() {}
"####,
    );

    #[cfg(feature = "math")]
    {
        assert_success(&output);
        let html = read_page(temp.path(), "fn.math_diagram.html");
        assert!(html.contains(r#"class="merman-rustdoc-diagram""#));
        assert!(html.contains("<svg"));
        assert!(!html.contains("$$x^2$$"));
    }

    #[cfg(not(feature = "math"))]
    {
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("lacks capability `math`"), "{stderr}");
        assert!(
            stderr.contains("enable the `math` feature on the `merman-rustdoc` dependency"),
            "{stderr}"
        );
    }
}

fn read_page(temp: &Path, relative: &str) -> String {
    let path = temp.join("doc/merman_regressions").join(relative);
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
fn diagram_svgs(html: &str) -> Vec<&str> {
    let mut remaining = html;
    let mut result = Vec::new();
    while let Some(start) = remaining.find("<svg") {
        remaining = &remaining[start..];
        let end = remaining.find("</svg>").expect("closed inline SVG") + "</svg>".len();
        let svg = &remaining[..end];
        let document = roxmltree::Document::parse(svg).expect("inline SVG is valid XML");
        if document
            .root_element()
            .attribute("id")
            .is_some_and(|id| id.contains("merman-rustdoc-"))
        {
            result.push(svg);
        }
        remaining = &remaining[end..];
    }
    result
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
fn assert_background(html: &str, expected: &str) {
    let svgs = diagram_svgs(html);
    assert!(
        !svgs.is_empty(),
        "background assertion needs a rendered diagram"
    );
    for svg in svgs {
        let document = roxmltree::Document::parse(svg).unwrap();
        let style = document
            .root_element()
            .attribute("style")
            .unwrap_or_default();
        let background = style
            .split(';')
            .filter_map(|rule| rule.split_once(':'))
            .find_map(|(name, value)| (name.trim() == "background-color").then_some(value.trim()));
        assert_eq!(background, Some(expected), "root style: {style}");
    }
}

fn rustdoc(temp: &Path, source: &str) -> Output {
    rustdoc_with_dependency(temp, source, "merman_rustdoc")
}

fn rustdoc_with_dependency(temp: &Path, source: &str, dependency: &str) -> Output {
    let input = temp.join("lib.rs");
    fs::write(&input, source).unwrap();
    let (deps_dir, macro_artifact) = proc_macro_artifact();
    let mut command = Command::new(std::env::var_os("RUSTDOC").unwrap_or_else(|| "rustdoc".into()));
    if temp.join("Cargo.toml").exists() {
        command
            .env("CARGO_MANIFEST_DIR", temp)
            .env("CARGO_PKG_NAME", "merman-regressions");
    }
    command
        .arg("--edition=2024")
        .args(["--crate-name", "merman_regressions"])
        .arg("--extern")
        .arg(format!("{dependency}={}", macro_artifact.display()))
        .args(support::dependency_args(&deps_dir))
        .arg("-o")
        .arg(temp.join("doc"))
        .arg(input)
        .output()
        .unwrap()
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "rustdoc failed: {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}
