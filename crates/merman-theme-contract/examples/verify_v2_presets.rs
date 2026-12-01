//! Single-source-of-truth Theme v2 preset verifier backed by `merman-theme-contract`.
//!
//! Validates every `*.theme.json` file in the selected directory using the Rust
//! [`ThemeCompiler`], checking:
//! 1. Strict schema + WCAG 2.1 contrast gates (`ThemeCompiler::with_strict_contrast(true)`).
//! 2. Cross-platform font stack portability (no leading `system-ui` or macOS-only faces;
//!    trailing generic CSS family).
//! 3. Perceptual uniqueness across same-mode appearances via OKLab Delta-E (`>= 0.035`).
//! 4. Optional `--check-colors PATH` / `--write-colors PATH` against the golden color table.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use merman_theme_contract::v2::{Appearance, Color, PIE_FAMILY_ID, ThemeCompiler};
use serde_json::{Value, json};

const GENERIC_FAMILIES: &[&str] = &["sans-serif", "serif", "monospace"];
const MACOS_ONLY_FIRST: &[&str] = &[
    "Avenir",
    "Avenir Next",
    "Avenir Next Condensed",
    "Menlo",
    "Helvetica Neue",
    "SF Pro",
    "SF Mono",
];
const REQUIRED_TOP_KEYS: &[&str] = &[
    "schema_version",
    "id",
    "name",
    "description",
    "category",
    "appearances",
];
const MIN_PERCEPTUAL_OKLAB_DELTA: f64 = 0.035;

struct Signature {
    tag: String,
    mode: Appearance,
    canvas: Color,
    node: Color,
    ink: Color,
    accent: Color,
    min_text_cr: f64,
    min_series_cr: f64,
    min_fill_text_cr: f64,
    bytes: usize,
    lines: usize,
    colors: Value,
}

fn default_preset_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/presets")
}

fn main() -> ExitCode {
    let mut preset_dir: Option<PathBuf> = None;
    let mut check_colors: Option<PathBuf> = None;
    let mut write_colors: Option<PathBuf> = None;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check-colors" => {
                let Some(path) = args.next() else {
                    eprintln!("--check-colors requires a path argument");
                    return ExitCode::FAILURE;
                };
                check_colors = Some(PathBuf::from(path));
            }
            "--write-colors" => {
                let Some(path) = args.next() else {
                    eprintln!("--write-colors requires a path argument");
                    return ExitCode::FAILURE;
                };
                write_colors = Some(PathBuf::from(path));
            }
            "-h" | "--help" => {
                println!(
                    "Usage: verify_v2_presets [PRESET_DIR] [--check-colors PATH | --write-colors PATH]"
                );
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("Unknown option: {other}");
                return ExitCode::FAILURE;
            }
            other => {
                if preset_dir.is_some() {
                    eprintln!("Unexpected extra argument: {other}");
                    return ExitCode::FAILURE;
                }
                preset_dir = Some(PathBuf::from(other));
            }
        }
    }

    if check_colors.is_some() && write_colors.is_some() {
        eprintln!("--check-colors and --write-colors are mutually exclusive");
        return ExitCode::FAILURE;
    }

    let preset_dir = preset_dir.unwrap_or_else(default_preset_dir);
    let mut files: Vec<PathBuf> = match fs::read_dir(&preset_dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(".theme.json"))
            })
            .collect(),
        Err(error) => {
            eprintln!(
                "Could not read preset directory {}: {error}",
                preset_dir.display()
            );
            return ExitCode::FAILURE;
        }
    };
    files.sort();
    if files.is_empty() {
        eprintln!("No presets found in {}", preset_dir.display());
        return ExitCode::FAILURE;
    }

    let compiler = ThemeCompiler::new().with_strict_contrast(true);
    let mut all_errors: Vec<String> = Vec::new();
    let mut all_sigs: Vec<Signature> = Vec::new();

    for path in &files {
        verify_preset(path, &compiler, &mut all_errors, &mut all_sigs);
    }

    let mut min_pair = (f64::INFINITY, String::new(), String::new());
    for i in 0..all_sigs.len() {
        for j in (i + 1)..all_sigs.len() {
            let (a, b) = (&all_sigs[i], &all_sigs[j]);
            if a.mode != b.mode {
                continue;
            }
            let delta = (a.canvas.oklab_distance(b.canvas)
                + a.node.oklab_distance(b.node)
                + a.accent.oklab_distance(b.accent)
                + a.ink.oklab_distance(b.ink))
                / 4.0;
            if delta < min_pair.0 {
                min_pair = (delta, a.tag.clone(), b.tag.clone());
            }
            if delta < MIN_PERCEPTUAL_OKLAB_DELTA {
                all_errors.push(format!(
                    "REDUNDANCY FAIL: {} vs {} avg OKLab delta = {delta:.4} < {MIN_PERCEPTUAL_OKLAB_DELTA}",
                    a.tag, b.tag
                ));
            }
        }
    }

    println!(
        "Verified {} presets ({} concrete appearances):",
        files.len(),
        all_sigs.len()
    );
    println!(
        "{:<22} {:>5} {:>6} {:>8} {:>8} {:>8}",
        "Preset:Mode", "Lines", "Bytes", "MinText", "MinLine", "MinFill"
    );
    println!("{}", "-".repeat(65));
    for sig in &all_sigs {
        println!(
            "{:<22} {:>5} {:>6} {:>7.2}:1 {:>7.2}:1 {:>7.2}:1",
            sig.tag, sig.lines, sig.bytes, sig.min_text_cr, sig.min_series_cr, sig.min_fill_text_cr
        );
    }
    println!("{}", "-".repeat(65));
    if min_pair.0.is_finite() {
        println!(
            "Closest same-mode pair: {} <-> {} (avg OKLab delta = {:.4})",
            min_pair.1, min_pair.2, min_pair.0
        );
    }

    if !all_errors.is_empty() {
        println!("\nFAILURES:");
        for err in &all_errors {
            println!("  - {err}");
        }
        return ExitCode::FAILURE;
    }

    let colors: BTreeMap<String, Value> = all_sigs
        .into_iter()
        .map(|sig| (sig.tag, sig.colors))
        .collect();

    if let Some(out_path) = write_colors {
        let formatted = format_colors(&colors);
        if let Err(error) = fs::write(&out_path, formatted) {
            eprintln!("Could not write {}: {error}", out_path.display());
            return ExitCode::FAILURE;
        }
    } else if let Some(expected_path) = check_colors {
        let expected: Value = match fs::read_to_string(&expected_path)
            .map_err(|error| error.to_string())
            .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))
        {
            Ok(value) => value,
            Err(error) => {
                eprintln!(
                    "Could not read preset colors from {} ({error})",
                    expected_path.display()
                );
                return ExitCode::FAILURE;
            }
        };
        let actual = Value::Object(colors.into_iter().collect());
        if expected != actual {
            eprintln!(
                "Preset colors differ from {}. Regenerate with --write-colors.",
                expected_path.display()
            );
            return ExitCode::FAILURE;
        }
    }

    println!("\nALL GATES PASSED (0 errors).");
    ExitCode::SUCCESS
}

fn verify_preset(
    path: &Path,
    compiler: &ThemeCompiler,
    errors: &mut Vec<String>,
    signatures: &mut Vec<Signature>,
) {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("unknown");
    let raw = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => {
            errors.push(format!("{file_name}: failed to read file ({error})"));
            return;
        }
    };
    let doc_json: Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(error) => {
            errors.push(format!("{file_name}: invalid JSON ({error})"));
            return;
        }
    };
    let Some(obj) = doc_json.as_object() else {
        errors.push(format!("{file_name}: top-level value must be an object"));
        return;
    };

    if obj.get("schema_version") != Some(&json!(2)) {
        errors.push(format!("{file_name}: schema_version must be 2"));
    }
    if obj.contains_key("mermaid") {
        errors.push(format!(
            "{file_name}: forbidden legacy `mermaid` compatibility backdoor found"
        ));
    }
    let missing: Vec<&str> = REQUIRED_TOP_KEYS
        .iter()
        .copied()
        .filter(|key| !obj.contains_key(*key))
        .collect();
    if !missing.is_empty() {
        errors.push(format!("{file_name}: missing required keys {missing:?}"));
    }

    if let Some(typo) = obj.get("typography").and_then(Value::as_object) {
        for slot in ["sans", "mono", "serif"] {
            let Some(stack) = typo.get(slot).and_then(Value::as_array) else {
                continue;
            };
            if stack.len() < 2 {
                errors.push(format!(
                    "{file_name}: typography.{slot} needs at least 2 entries"
                ));
                continue;
            }
            if let Some(first) = stack.first().and_then(Value::as_str) {
                if first == "system-ui" {
                    errors.push(format!(
                        "{file_name}: typography.{slot} puts `system-ui` first (breaks resvg fallback)"
                    ));
                }
                if MACOS_ONLY_FIRST.contains(&first) {
                    errors.push(format!(
                        "{file_name}: typography.{slot} puts macOS-only `{first}` first"
                    ));
                }
            }
            if let Some(last) = stack.last().and_then(Value::as_str)
                && !GENERIC_FAMILIES.contains(&last)
            {
                errors.push(format!(
                    "{file_name}: typography.{slot} must end with a generic family"
                ));
            }
        }
    }

    let document = match compiler.parse_json(raw.as_bytes()) {
        Ok(doc) => doc,
        Err(error) => {
            errors.push(format!("{file_name}: {error}"));
            return;
        }
    };
    let appearances: Vec<Appearance> = document.appearances().collect();
    if appearances.len() > 1 {
        let default_mode = obj.get("default_appearance").and_then(Value::as_str);
        if !default_mode.is_some_and(|mode| appearances.iter().any(|entry| entry.as_str() == mode))
        {
            errors.push(format!(
                "{file_name}: multi-appearance theme must declare valid default_appearance"
            ));
        }
    }

    let id = document.id().unwrap_or(file_name);
    for mode in appearances {
        let tag = format!("{id}:{mode}");
        let resolved = match compiler.compile(&document, Some(mode)) {
            Ok(resolved) => resolved,
            Err(error) => {
                errors.push(format!("{tag}: {error}"));
                continue;
            }
        };
        let rows = resolved.contrast_rows();
        let min_text_cr = rows[..9]
            .iter()
            .map(|row| row.ratio)
            .fold(f64::INFINITY, f64::min);
        let min_series_cr = resolved
            .data()
            .ink
            .iter()
            .map(|ink| {
                merman_theme_contract::v2::Paint::Solid(*ink).minimum_contrast_over(
                    &resolved.roles().canvas,
                    1.0,
                    None,
                    mode,
                )
            })
            .fold(f64::INFINITY, f64::min);
        let pie = resolved.family(PIE_FAMILY_ID);
        let min_fill_text_cr = resolved
            .data()
            .fill
            .iter()
            .enumerate()
            .map(|(idx, &fill)| {
                let full = merman_theme_contract::v2::Paint::Solid(resolved.data().fill_ink(idx))
                    .minimum_contrast_over(
                        &merman_theme_contract::v2::Paint::Solid(fill),
                        1.0,
                        Some(&resolved.roles().canvas),
                        mode,
                    );
                let pie_cr = merman_theme_contract::v2::Paint::Solid(pie.data.fill_ink(idx))
                    .minimum_contrast_over(
                        &merman_theme_contract::v2::Paint::Solid(pie.data.fill(idx)),
                        pie.form.chart.pie_opacity,
                        Some(&pie.roles.canvas),
                        mode,
                    );
                full.min(pie_cr)
            })
            .fold(f64::INFINITY, f64::min);

        let accent = obj
            .get("appearances")
            .and_then(|a| a.get(mode.as_str()))
            .and_then(|layer| layer.get("seed"))
            .and_then(|seed| seed.get("accent"))
            .and_then(Value::as_str)
            .and_then(|hex| Color::parse(hex).ok())
            .unwrap_or(resolved.roles().status_info);

        let colors = json!({
            "roles": resolved.roles(),
            "ink": resolved.data().ink,
            "fill": resolved.data().fill,
            "fill_ink": resolved.data().fill_ink,
            "pie_fill_ink": pie.data.fill_ink,
        });

        signatures.push(Signature {
            tag,
            mode,
            canvas: resolved.roles().canvas.first_color(),
            node: resolved.roles().surface_node,
            ink: resolved.roles().text_primary,
            accent,
            min_text_cr,
            min_series_cr,
            min_fill_text_cr,
            bytes: raw.len(),
            lines: raw.matches('\n').count() + 1,
            colors,
        });
    }
}

fn format_colors(colors: &BTreeMap<String, Value>) -> String {
    let mut entries = Vec::with_capacity(colors.len());
    for (tag, palette) in colors {
        let roles = serde_json::to_string_pretty(&palette["roles"])
            .expect("roles serialize")
            .replace('\n', "\n    ");
        let ink = serde_json::to_string(&palette["ink"]).expect("ink serializes");
        let fill = serde_json::to_string(&palette["fill"]).expect("fill serializes");
        let fill_ink = serde_json::to_string(&palette["fill_ink"]).expect("fill_ink serializes");
        let pie_fill_ink =
            serde_json::to_string(&palette["pie_fill_ink"]).expect("pie_fill_ink serializes");
        entries.push(format!(
            "  {}: {{\n    \"roles\": {roles},\n    \"ink\": {ink},\n    \"fill\": {fill},\n    \"fill_ink\": {fill_ink},\n    \"pie_fill_ink\": {pie_fill_ink}\n  }}",
            serde_json::to_string(tag).expect("tag serializes"),
        ));
    }
    format!("{{\n{}\n}}\n", entries.join(",\n"))
}
