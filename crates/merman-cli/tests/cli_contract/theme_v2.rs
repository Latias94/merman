use super::support;

use merman::theme::{BuiltinPreset, ThemeCompiler};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
#[cfg(feature = "diagram-flowchart")]
use support::run_with_stdin_in_dir;
use support::{exit_code, run_with_stdin};

#[cfg(feature = "diagram-flowchart")]
const DOCUMENT: &str = r#"{"schema_version":2,"extends":"studio"}"#;
#[cfg(feature = "diagram-flowchart")]
const SOURCE: &str = "flowchart LR\nA --> B\n";

fn run(directory: &Path, args: &[&str]) -> Output {
    Command::new(assert_cmd::cargo_bin!("merman-cli"))
        .current_dir(directory)
        .args(args)
        .output()
        .expect("run merman-cli")
}

fn success(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).expect("JSON stdout")
}

#[test]
fn list_uses_the_shared_catalog_and_keeps_piped_output_plain() {
    let directory = tempfile::tempdir().unwrap();
    let machine = run(directory.path(), &["theme", "list", "--json"]);
    success(&machine);
    let catalog = json(&machine);
    assert_eq!(
        catalog,
        serde_json::to_value(merman::theme::catalog().unwrap()).unwrap()
    );
    assert_eq!(catalog["schema_version"], 2);
    assert_eq!(
        catalog["presets"].as_array().unwrap().len(),
        BuiltinPreset::ALL.len()
    );
    assert_eq!(
        catalog["presets"][0]["swatches"].as_array().unwrap().len(),
        6
    );
    assert_eq!(
        catalog["mermaid_themes"],
        serde_json::json!(merman::supported_themes())
    );

    let human = run(directory.path(), &["theme", "list"]);
    success(&human);
    let text = String::from_utf8(human.stdout).unwrap();
    for preset in BuiltinPreset::ALL {
        assert!(text.lines().any(|line| line.starts_with(preset.as_str())));
    }
    assert!(text.contains("Studio") && text.contains("light/dark"));
    assert!(!text.contains('\x1b'));
}

#[test]
fn full_and_minimal_exports_check_to_the_same_palette() {
    let directory = tempfile::tempdir().unwrap();
    let full = run(directory.path(), &["theme", "export", "studio"]);
    success(&full);
    assert_eq!(json(&full)["id"], "studio");
    assert_eq!(json(&full)["schema_version"], 2);
    assert!(String::from_utf8_lossy(&full.stdout).lines().count() > 20);

    let minimal = run(
        directory.path(),
        &["theme", "export", "studio", "--minimal", "-o", "theme.json"],
    );
    success(&minimal);
    assert!(minimal.stdout.is_empty());
    let bytes = fs::read(directory.path().join("theme.json")).unwrap();
    assert!(bytes.len() < full.stdout.len());
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["extends"],
        "studio"
    );

    let full_check = run_with_stdin(
        &["theme", "check", "-", "--appearance", "dark", "--json"],
        std::str::from_utf8(&full.stdout).unwrap(),
    );
    let piped_check = run_with_stdin(
        &["theme", "check", "--appearance", "dark", "--json"],
        std::str::from_utf8(&full.stdout).unwrap(),
    );
    let minimal_check = run(
        directory.path(),
        &[
            "theme",
            "check",
            "theme.json",
            "--appearance",
            "dark",
            "--json",
        ],
    );
    success(&full_check);
    success(&piped_check);
    assert_eq!(full_check.stdout, piped_check.stdout);
    success(&minimal_check);
    let full = json(&full_check);
    let minimal = json(&minimal_check);
    assert_eq!(minimal["ok"], true);
    assert_eq!(minimal["resolved"]["appearance"], "dark");
    assert_eq!(minimal["resolved"]["roles"], full["resolved"]["roles"]);
    assert_eq!(minimal["contrast"], full["contrast"]);
    let rows = minimal["contrast"].as_array().unwrap();
    assert_eq!(rows.len(), 13);
    for (row, (foreground, background)) in rows[9..].iter().zip([
        ("stroke.connector", "canvas"),
        ("data.ink[0]", "canvas"),
        ("data.fill_ink[0]", "data.fill"),
        ("data.fill_ink[0]", "pie.data.fill"),
    ]) {
        assert_eq!(row["foreground"], foreground);
        assert_eq!(row["background"], background);
    }
    let details = minimal["detailed_contrast"].as_array().unwrap();
    assert_eq!(minimal["detailed_contrast"], full["detailed_contrast"]);
    assert!(rows.iter().all(|row| details.contains(row)));
    for role in ["stroke.connector", "stroke.border", "status.info"] {
        assert!(
            details
                .iter()
                .any(|row| row["foreground"] == role && row["background"] == "surface.node")
        );
    }

    let text = run(directory.path(), &["theme", "check", "theme.json"]);
    success(&text);
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains("WCAG ratio") && text.contains("text.primary"));
    assert!(text.contains("Theme appearance: light") && text.contains("Theme appearance: dark"));
}

#[test]
fn all_builtin_presets_pass_strict_contrast_without_notices() {
    let mut appearance_count = 0;
    for &preset in BuiltinPreset::ALL {
        let check = run_with_stdin(
            &["theme", "check", "-", "--strict-contrast", "--json"],
            preset.json(),
        );
        assert!(
            check.status.success(),
            "{preset}: {}\n{}",
            String::from_utf8_lossy(&check.stderr),
            String::from_utf8_lossy(&check.stdout)
        );
        assert!(check.stderr.is_empty(), "{preset}");
        let result = json(&check);
        let reports = result["appearances"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(&result));
        assert_eq!(
            reports.len(),
            preset.supported_appearances().len(),
            "{preset}"
        );
        for (report, appearance) in reports.iter().zip(preset.supported_appearances()) {
            assert_eq!(
                report["resolved"]["appearance"],
                appearance.to_string(),
                "{preset}"
            );
            assert_eq!(report["ok"], true, "{preset}:{appearance}");
            assert_eq!(
                report["notices"],
                serde_json::json!([]),
                "{preset}:{appearance}"
            );
            appearance_count += 1;
        }
    }
    assert_eq!(BuiltinPreset::ALL.len(), 21);
    assert_eq!(appearance_count, 31);
}

#[test]
fn check_help_describes_the_default_appearance_scope_and_json_status() {
    let directory = tempfile::tempdir().unwrap();
    let output = run(directory.path(), &["theme", "check", "--help"]);
    success(&output);
    let help = String::from_utf8(output.stdout).unwrap();
    let text = help.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(text.contains("When omitted, check all available appearances"));
    assert!(text.contains("including those inherited via `extends`"));
    assert!(text.contains("Exit with status 1 if any checked appearance"));
    assert!(text.contains("an aggregate `ok`"));
    assert!(text.contains("per-appearance results in `appearances`"));
}

#[test]
fn check_reports_syntax_location_and_strict_contrast() {
    let bad_color = "{\n  \"schema_version\": 2,\n  \"extends\": \"studio\",\n  \"seed\": {\"accent\": 17}\n}\n";
    let output = run_with_stdin(&["theme", "check", "-", "--json"], bad_color);
    assert_eq!(exit_code(output.status), 2);
    let error = json(&output);
    assert_eq!(error["ok"], false);
    assert_eq!(error["line"], 4);
    assert!(error["column"].as_u64().unwrap() > 0);
    assert_eq!(error["path"], "seed.accent");

    let duplicate = run_with_stdin(
        &["theme", "check", "-", "--json"],
        r#"{"schema_version":2,"extends":"studio","extends":"paper"}"#,
    );
    assert_eq!(exit_code(duplicate.status), 2);
    assert!(
        json(&duplicate)["message"]
            .as_str()
            .unwrap()
            .contains("duplicate key")
    );

    let low_contrast = r##"{
        "schema_version": 2,
        "extends": "studio",
        "appearances": {"dark": {"roles": {"text.primary": "#0F141C"}}}
    }"##;
    let advisory = run_with_stdin(&["theme", "check", "-", "--json"], low_contrast);
    success(&advisory);
    assert_eq!(json(&advisory)["ok"], true);
    let strict = run_with_stdin(
        &["theme", "check", "-", "--strict-contrast", "--json"],
        low_contrast,
    );
    assert_eq!(exit_code(strict.status), 1);
    let result = json(&strict);
    assert_eq!(result["ok"], false);
    let reports = result["appearances"].as_array().unwrap();
    let [light, dark] = reports.as_slice() else {
        panic!("expected one report per appearance: {reports:?}");
    };
    assert_eq!(light["resolved"]["appearance"], "light");
    assert_eq!(light["ok"], true);
    assert_eq!(dark["resolved"]["appearance"], "dark");
    assert_eq!(dark["ok"], false);
    for field in ["resolved", "contrast", "notices", "detailed_contrast"] {
        assert_eq!(result[field], light[field], "top-level {field}");
    }
    assert_eq!(result["contrast"].as_array().unwrap().len(), 13);
    assert_eq!(dark["contrast"].as_array().unwrap().len(), 13);
    assert!(dark["notices"].as_array().unwrap().iter().any(|notice| {
        notice["kind"] == "low_contrast" && notice["foreground"] == "text.primary"
    }));
    for (appearance, report, status) in [("light", light, 0), ("dark", dark, 1)] {
        let selected = run_with_stdin(
            &[
                "theme",
                "check",
                "-",
                "--strict-contrast",
                "--json",
                "--appearance",
                appearance,
            ],
            low_contrast,
        );
        assert_eq!(exit_code(selected.status), status);
        let selected = json(&selected);
        assert!(selected.get("appearances").is_none());
        assert_eq!(&selected, report);
    }
}

#[test]
fn check_accepts_all_standalone_appearances_without_a_default() {
    let document = r##"{
            "schema_version":2,
            "seed":{"accent":"#666"},
            "appearances":{
                "light":{"seed":{"canvas":"transparent","ink":"#111"}},
                "dark":{"seed":{"canvas":"#FFF","ink":"#111"}}
            }
        }"##;
    let output = run_with_stdin(&["theme", "check", "-", "--json"], document);
    success(&output);
    let result = json(&output);
    let [light, dark] = result["appearances"].as_array().unwrap().as_slice() else {
        panic!("expected light and dark reports: {result}");
    };
    assert_eq!(light["resolved"]["appearance"], "light");
    assert_eq!(dark["resolved"]["appearance"], "dark");
    assert_eq!(result["resolved"], light["resolved"]);
    assert!(dark["notices"].as_array().unwrap().iter().any(|notice| {
        notice["kind"] == "appearance_polarity_mismatch" && notice["appearance"] == "dark"
    }));
    let human = run_with_stdin(&["theme", "check", "-"], document);
    success(&human);
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("Theme appearance: light") && text.contains("Theme appearance: dark"));
    for notice in [text.as_str(), std::str::from_utf8(&output.stderr).unwrap()] {
        assert!(notice.contains("omits default_appearance"));
        assert!(notice.contains("--appearance <name>"));
    }
    let explicit = run_with_stdin(&["theme", "check", "-", "--appearance", "dark"], document);
    success(&explicit);
    assert!(!String::from_utf8_lossy(&explicit.stdout).contains("omits default_appearance"));
}

#[test]
fn check_uses_the_declared_default_for_the_top_level_report() {
    let output = run_with_stdin(
        &["theme", "check", "-", "--json"],
        r#"{"schema_version":2,"extends":"studio","default_appearance":"dark"}"#,
    );
    success(&output);
    let result = json(&output);
    let [light, dark] = result["appearances"].as_array().unwrap().as_slice() else {
        panic!("expected light and dark reports: {result}");
    };
    assert_eq!(light["resolved"]["appearance"], "light");
    assert_eq!(dark["resolved"]["appearance"], "dark");
    for field in ["ok", "resolved", "contrast", "notices", "detailed_contrast"] {
        assert_eq!(result[field], dark[field], "top-level {field}");
    }
}

#[test]
fn check_reports_shared_and_pie_fill_contrast_at_their_rendered_opacities() {
    let output = run_with_stdin(
        &[
            "theme",
            "check",
            "-",
            "--appearance",
            "light",
            "--strict-contrast",
            "--json",
        ],
        r##"{
            "schema_version":2,"extends":"studio",
            "form":{"chart":{"pie_opacity":0.65}},
            "appearances":{"light":{"data":{
                "fill":["#444444","#444444","#444444","#444444"],"fill_ink":"auto"
            }}}
        }"##,
    );
    success(&output);
    let result = json(&output);
    let rows = result["detailed_contrast"].as_array().unwrap();
    for (background, expected) in [("data.fill", 9.30), ("pie.data.fill", 4.76)] {
        let ratio = rows
            .iter()
            .find(|row| row["foreground"] == "data.fill_ink[0]" && row["background"] == background)
            .and_then(|row| row["ratio"].as_f64())
            .unwrap();
        assert!((ratio - expected).abs() < 0.05, "{background}: {ratio}");
    }
}

#[test]
fn check_reports_the_same_gradient_contrast_in_rows_and_notices() {
    let document = r##"{
        "schema_version": 2,
        "extends": "studio",
        "roles": {
            "canvas": {"kind": "linear_gradient", "angle_deg": 90, "stops": [
                {"offset": 0, "color": "#FF0000"}, {"offset": 1, "color": "#008A00"}
            ]},
            "stroke.connector": "#000000",
            "text.primary": "#000000",
            "text.muted": "#000000",
            "text.title": "#000000"
        },
        "appearances": {"light": {"data": {
            "ink": ["#000000", "#000000", "#000000", "#000000"],
            "fill": ["#FFFFFF", "#FFFFFF", "#FFFFFF", "#FFFFFF"],
            "fill_ink": "#000000"
        }}}
    }"##;
    let strict = run_with_stdin(
        &[
            "theme",
            "check",
            "-",
            "--appearance",
            "light",
            "--strict-contrast",
            "--json",
        ],
        document,
    );
    assert_eq!(exit_code(strict.status), 1);
    let result = json(&strict);
    assert_eq!(result["ok"], false);
    let rows = result["detailed_contrast"].as_array().unwrap();
    assert!(
        rows.iter()
            .all(|row| row["ratio"].as_f64().is_some_and(f64::is_finite))
    );
    let canvas_ratio = |foreground: &str| {
        rows.iter()
            .find(|row| row["foreground"] == foreground && row["background"] == "canvas")
            .and_then(|row| row["ratio"].as_f64())
            .unwrap()
    };
    let ratio = canvas_ratio("text.primary");
    assert!((ratio - 2.75317).abs() < 0.001, "{ratio}");
    assert_eq!(canvas_ratio("stroke.connector"), ratio);
    let notice = result["notices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|notice| {
            notice["kind"] == "low_contrast"
                && notice["foreground"] == "text.primary"
                && notice["background"] == "canvas"
        })
        .unwrap();
    assert_eq!(notice["ratio"].as_f64().unwrap(), ratio);
    assert_eq!(notice["minimum"], 4.5);
}

#[test]
fn document_limits_apply_before_decoding() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("theme.json");
    fs::File::create(&path)
        .unwrap()
        .set_len(ThemeCompiler::new().max_bytes() as u64 + 1)
        .unwrap();
    let output = run(directory.path(), &["theme", "check", "theme.json"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("max_theme_encoded_bytes"));
}

#[test]
fn check_json_reports_oversized_documents_and_keeps_io_and_cancellation_on_stderr() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("oversized.json");
    let length = ThemeCompiler::new().max_bytes() + 1;
    fs::File::create(&path)
        .unwrap()
        .set_len(length as u64)
        .unwrap();

    for output in [
        run(
            directory.path(),
            &["theme", "check", "oversized.json", "--json"],
        ),
        run_with_stdin(&["theme", "check", "-", "--json"], &" ".repeat(length)),
    ] {
        assert_eq!(exit_code(output.status), 2);
        assert!(output.stderr.is_empty(), "{:?}", output.stderr);
        let report = json(&output);
        assert_eq!(report["ok"], false);
        assert_eq!(report["path"], ".");
        assert_eq!(report["line"], Value::Null);
        assert_eq!(report["column"], Value::Null);
        assert!(
            report["message"]
                .as_str()
                .unwrap()
                .contains("max_theme_encoded_bytes")
        );
    }

    fs::create_dir(directory.path().join("directory.json")).unwrap();
    let io = run(
        directory.path(),
        &["theme", "check", "directory.json", "--json"],
    );
    assert_eq!(exit_code(io.status), 3);
    assert!(io.stdout.is_empty());
    assert!(String::from_utf8_lossy(&io.stderr).contains("directory.json"));

    let expired = run(
        directory.path(),
        &[
            "theme",
            "check",
            "oversized.json",
            "--json",
            "--operation-timeout-ms",
            "0",
        ],
    );
    assert_eq!(exit_code(expired.status), 1);
    assert!(expired.stdout.is_empty());
    assert!(String::from_utf8_lossy(&expired.stderr).contains("deadline_exceeded"));
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn custom_theme_file_and_stdin_select_the_same_appearance() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("diagram.mmd"), SOURCE).unwrap();
    fs::write(directory.path().join("theme.JSON"), DOCUMENT).unwrap();
    fs::write(directory.path().join("custom-theme"), DOCUMENT).unwrap();
    fs::write(directory.path().join("studio"), "not a theme document").unwrap();
    let render = |theme, appearance| {
        run_with_stdin_in_dir(
            &[
                "render",
                "diagram.mmd",
                "-o",
                "-",
                "--theme",
                theme,
                "--appearance",
                appearance,
            ],
            DOCUMENT,
            Some(directory.path()),
        )
    };
    let file = render("theme.JSON", "dark");
    let extensionless = render("custom-theme", "dark");
    let stdin = render("-", "dark");
    let light = render("studio", "light");
    for output in [&file, &extensionless, &stdin, &light] {
        success(output);
    }
    assert_eq!(file.stdout, extensionless.stdout);
    assert_eq!(file.stdout, stdin.stdout);
    assert_ne!(canvas_fill(&light.stdout), canvas_fill(&file.stdout));
    assert!(canvas_fill(&file.stdout).is_some());

    let conflict = run_with_stdin(&["render", "-", "--theme", "-"], DOCUMENT);
    assert_eq!(exit_code(conflict.status), 2);
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("cannot both read from stdin"));
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn native_theme_selection_and_background_follow_precedence() {
    let source = format!("---\nconfig:\n  theme: forest\n---\n{SOURCE}");
    let host = run_with_stdin(&["render", "-", "--theme", "studio"], &source);
    let source_first = run_with_stdin(
        &[
            "render",
            "-",
            "--theme",
            "studio",
            "--theme-precedence",
            "source",
        ],
        &source,
    );
    let background = run_with_stdin(
        &[
            "render",
            "-",
            "--theme",
            "studio",
            "--background",
            "#112233",
        ],
        &source,
    );
    let transparent = run_with_stdin(
        &[
            "render",
            "-",
            "--theme",
            "studio",
            "--background",
            "transparent",
        ],
        &source,
    );
    for output in [&host, &source_first, &background, &transparent] {
        success(output);
    }
    assert!(canvas_fill(&host.stdout).is_some());
    assert!(canvas_fill(&source_first.stdout).is_none());
    assert!(
        String::from_utf8_lossy(&source_first.stderr).contains("source selected a Mermaid theme")
    );
    assert_eq!(canvas_fill(&background.stdout).as_deref(), Some("#112233"));
    assert!(canvas_fill(&transparent.stdout).is_none());
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn source_precedence_defers_appearance_selection_for_exported_themes() {
    let directory = tempfile::tempdir().unwrap();
    success(&run(
        directory.path(),
        &["theme", "export", "lacquer", "-o", "lacquer.json"],
    ));
    let source = format!("---\nconfig:\n  theme: forest\n---\n{SOURCE}");
    let render = |theme, source| {
        run_with_stdin_in_dir(
            &[
                "render",
                "-",
                "--theme",
                theme,
                "--appearance",
                "light",
                "--theme-precedence",
                "source",
            ],
            source,
            Some(directory.path()),
        )
    };
    let preset = render("lacquer", &source);
    let exported = render("lacquer.json", &source);
    success(&preset);
    success(&exported);
    assert_eq!(preset.stdout, exported.stdout);
    let selected = render("lacquer.json", SOURCE);
    assert!(!selected.status.success());
    assert!(String::from_utf8_lossy(&selected.stderr).contains("does not have a light appearance"));

    for invalid in ["{", r#"{"schema_version":3,"extends":"lacquer"}"#] {
        fs::write(directory.path().join("invalid.json"), invalid).unwrap();
        let rejected = render("invalid.json", &source);
        assert_eq!(exit_code(rejected.status), 2);
        assert!(String::from_utf8_lossy(&rejected.stderr).contains("invalid theme document"));
    }
}

#[cfg(feature = "diagram-flowchart")]
#[test]
fn mermaid_selector_overrides_config_and_honors_source_precedence() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("config.json"),
        r#"{"theme":"dark","flowchart":{"theme":"dark"}}"#,
    )
    .unwrap();
    let render = |args: &[&str], source| {
        let mut command = vec!["render", "--svg-profile", "parity", "-"];
        command.extend_from_slice(args);
        let output = run_with_stdin_in_dir(&command, source, Some(directory.path()));
        success(&output);
        let svg = std::str::from_utf8(&output.stdout).unwrap();
        let document = roxmltree::Document::parse(svg).unwrap();
        document
            .root_element()
            .children()
            .find(|node| node.has_tag_name("style"))
            .and_then(|node| node.text())
            .unwrap()
            .to_owned()
    };
    let authored = format!("---\nconfig:\n  theme: dark\n---\n{SOURCE}");
    let forest = render(&["--theme", "forest"], SOURCE);
    let dark = render(&["--theme", "dark"], SOURCE);
    assert_ne!(forest, dark);
    assert_eq!(
        forest,
        render(
            &["--theme", "forest", "--config-file", "config.json"],
            SOURCE
        )
    );
    assert_eq!(forest, render(&["--theme", "forest"], &authored));
    assert_eq!(
        dark,
        render(
            &["--theme", "forest", "--theme-precedence", "source"],
            &authored
        )
    );
}

#[cfg(feature = "diagram-flowchart")]
fn canvas_fill(svg: &[u8]) -> Option<String> {
    let document = roxmltree::Document::parse(std::str::from_utf8(svg).unwrap()).unwrap();
    document
        .root_element()
        .children()
        .find(|node| node.attribute("class") == Some("merman-theme-canvas"))?
        .children()
        .find(|node| {
            node.has_tag_name("rect")
                && node
                    .attribute("fill")
                    .is_some_and(|fill| fill.starts_with('#'))
        })
        .and_then(|node| node.attribute("fill"))
        .map(str::to_owned)
}

#[cfg(all(feature = "ascii", feature = "diagram-flowchart"))]
#[test]
fn terminal_color_projects_the_native_appearance() {
    for format in ["ascii", "unicode"] {
        let render = |appearance, color| {
            run_with_stdin(
                &[
                    "render",
                    "-",
                    "-f",
                    format,
                    "--theme",
                    "studio",
                    "--appearance",
                    appearance,
                    "--ascii-color",
                    color,
                ],
                SOURCE,
            )
        };
        let light = render("light", "truecolor");
        let dark = render("dark", "truecolor");
        let plain_light = render("light", "plain");
        let plain_dark = render("dark", "plain");
        for output in [&light, &dark, &plain_light, &plain_dark] {
            success(output);
        }
        assert!(light.stdout.contains(&0x1b) && dark.stdout.contains(&0x1b));
        assert_ne!(light.stdout, dark.stdout);
        assert_eq!(plain_light.stdout, plain_dark.stdout);
    }
}
