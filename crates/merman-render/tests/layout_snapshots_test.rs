#[allow(unused_imports)]
use crate::common;

#[cfg(all(feature = "layout-elk", feature = "layout-cytoscape"))]
use common::legacy_init_theme_compat_config;
#[cfg(all(feature = "layout-elk", feature = "layout-cytoscape"))]
use merman_core::{MermaidEngine, ParseOptions};
#[cfg(all(feature = "layout-elk", feature = "layout-cytoscape"))]
use merman_fixture_render_context::RenderContextCatalog;
#[cfg(all(feature = "layout-elk", feature = "layout-cytoscape"))]
use merman_model::time::CivilDate;
#[cfg(all(feature = "layout-elk", feature = "layout-cytoscape"))]
use merman_render::{LayoutOptions, family};
use regex::Regex;
use serde_json::Value as JsonValue;
use std::path::Path;
#[cfg(all(feature = "layout-elk", feature = "layout-cytoscape"))]
use std::{fs, path::PathBuf};

#[cfg(all(feature = "layout-elk", feature = "layout-cytoscape"))]
fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn round_f64(v: f64, decimals: u32) -> f64 {
    let p = 10_f64.powi(decimals as i32);
    (v * p).round() / p
}

#[cfg(all(feature = "layout-elk", feature = "layout-cytoscape"))]
fn round_json_numbers(v: &mut JsonValue, decimals: u32) {
    match v {
        JsonValue::Number(n) => {
            let Some(f) = n.as_f64() else {
                return;
            };
            let r = round_f64(f, decimals);
            if let Some(nn) = serde_json::Number::from_f64(r) {
                *v = JsonValue::Number(nn);
            }
        }
        JsonValue::Array(arr) => {
            for item in arr {
                round_json_numbers(item, decimals);
            }
        }
        JsonValue::Object(map) => {
            for (_k, val) in map.iter_mut() {
                round_json_numbers(val, decimals);
            }
        }
        _ => {}
    }
}

fn first_json_mismatch(expected: &JsonValue, actual: &JsonValue, path: &str) -> Option<String> {
    match (expected, actual) {
        (JsonValue::Array(expected), JsonValue::Array(actual)) => {
            for (index, (expected, actual)) in expected.iter().zip(actual).enumerate() {
                let child_path = format!("{path}/{index}");
                if let Some(mismatch) = first_json_mismatch(expected, actual, &child_path) {
                    return Some(mismatch);
                }
            }
            (expected.len() != actual.len()).then(|| {
                format!(
                    "{path}: expected array length {}, actual {}",
                    expected.len(),
                    actual.len()
                )
            })
        }
        (JsonValue::Object(expected), JsonValue::Object(actual)) => {
            for (key, expected) in expected {
                let escaped_key = key.replace('~', "~0").replace('/', "~1");
                let child_path = format!("{path}/{escaped_key}");
                let Some(actual) = actual.get(key) else {
                    return Some(format!("{child_path}: missing from actual value"));
                };
                if let Some(mismatch) = first_json_mismatch(expected, actual, &child_path) {
                    return Some(mismatch);
                }
            }
            actual
                .keys()
                .find(|key| !expected.contains_key(*key))
                .map(|key| format!("{path}/{key}: unexpected in actual value"))
        }
        (JsonValue::Number(expected), JsonValue::Number(actual)) if expected != actual => {
            let delta = expected
                .as_f64()
                .zip(actual.as_f64())
                .map(|(expected, actual)| (expected - actual).abs());
            Some(match delta {
                Some(delta) => format!(
                    "{path}: expected {expected}, actual {actual}, absolute delta {delta:e}"
                ),
                None => format!("{path}: expected {expected}, actual {actual}"),
            })
        }
        _ if expected != actual => Some(format!("{path}: expected {expected}, actual {actual}")),
        _ => None,
    }
}

fn normalize_dynamic_fields(diagram_type: &str, v: &mut JsonValue) {
    // Radar stores curve coordinates inside path strings. Apply the layout snapshot's
    // existing numeric precision there too, without normalizing labels or commands.
    if diagram_type == "radar" {
        let Some(curves) = v
            .pointer_mut("/layout/RadarDiagram/curves")
            .and_then(JsonValue::as_array_mut)
        else {
            return;
        };
        let number = Regex::new(r"[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?")
            .expect("path number regex must compile");
        for curve in curves {
            if let Some(JsonValue::String(path)) = curve.get_mut("path_d") {
                *path = number
                    .replace_all(path, |captures: &regex::Captures<'_>| {
                        let value = captures[0].parse::<f64>().expect("matched path number");
                        let rounded = round_f64(value, 3);
                        let normalized = if !rounded.is_finite() {
                            captures[0].to_owned()
                        } else if rounded == 0.0 {
                            "0".to_owned()
                        } else {
                            rounded.to_string()
                        };
                        // Comparison-only delimiters preserve sign-separated operand boundaries.
                        format!("[{normalized}]")
                    })
                    .into_owned();
            }
        }
        return;
    }

    // Mermaid gitGraph auto-generates commit ids using random hex suffixes.
    // Normalize these ids so snapshots are stable across runs.
    if diagram_type == "gitGraph" {
        let re = Regex::new(r"\b(\d+)-[0-9a-f]{7}\b").expect("gitGraph id regex must compile");

        fn walk(re: &Regex, v: &mut JsonValue) {
            match v {
                JsonValue::String(s) if re.is_match(s) => {
                    *s = re.replace_all(s, "$1-<dynamic>").to_string();
                }
                JsonValue::Array(arr) => {
                    for item in arr {
                        walk(re, item);
                    }
                }
                JsonValue::Object(map) => {
                    for (_k, val) in map.iter_mut() {
                        walk(re, val);
                    }
                }
                _ => {}
            }
        }

        walk(&re, v);
        return;
    }

    // Mermaid block diagram auto-generates internal ids using random base36 suffixes.
    if diagram_type == "block" {
        let re = Regex::new(r"id-[a-z0-9]+-(\d+)").expect("block id regex must compile");

        fn walk(re: &Regex, v: &mut JsonValue) {
            match v {
                JsonValue::String(s) if re.is_match(s) => {
                    *s = re.replace_all(s, "id-<id>-$1").to_string();
                }
                JsonValue::Array(arr) => {
                    for item in arr {
                        walk(re, item);
                    }
                }
                JsonValue::Object(map) => {
                    for (_k, val) in map.iter_mut() {
                        walk(re, val);
                    }
                }
                _ => {}
            }
        }

        walk(&re, v);
    }
}

fn project_legacy_flowchart_snapshot(expected: &JsonValue, actual: &mut JsonValue) {
    let (Some(expected), Some(actual)) = (expected.get("layout"), actual.get_mut("layout")) else {
        return;
    };
    for family in ["FlowchartV2", "AgentflowDiagram"] {
        if let Some(expected) = expected.get(family)
            && expected.get("shapeGeometries").is_none()
            && let Some(actual) = actual.get_mut(family).and_then(JsonValue::as_object_mut)
        {
            actual.remove("shapeGeometries");
        }
    }
}

fn is_parser_only_fixture(path: &Path) -> bool {
    let diagram = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str());
    let stem = path.file_stem().and_then(|name| name.to_str());
    diagram
        .zip(stem)
        .and_then(|(diagram, stem)| {
            merman_fixture_render_context::parser_only_fixture_reason(diagram, stem)
        })
        .is_some()
}

#[cfg(all(feature = "layout-elk", feature = "layout-cytoscape"))]
fn collect_mmd_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.starts_with('_'))
        {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n == "upstream-svgs") {
                    continue;
                }
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.starts_with('_'))
                {
                    continue;
                }
                stack.push(path);
                continue;
            }
            if path.extension().is_some_and(|e| e == "mmd") {
                if is_parser_only_fixture(&path) {
                    continue;
                }
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn parser_only_layout_exclusions_use_exact_family_facts() {
    assert!(is_parser_only_fixture(Path::new(
        "fixtures/xychart/upstream_xychart_header_only_jison_spec_parser_only_.mmd"
    )));
    assert!(!is_parser_only_fixture(Path::new(
        "fixtures/xychart/new_parser_only_spec.mmd"
    )));
    assert!(!is_parser_only_fixture(Path::new(
        "fixtures/sequence/upstream_xychart_header_only_jison_spec_parser_only_.mmd"
    )));
}

// These committed snapshots use both optional layout engines. Reduced feature profiles have
// independent capability and fallback tests rather than this complete-backend golden set.
#[cfg(all(feature = "layout-elk", feature = "layout-cytoscape"))]
#[test]
fn fixtures_match_layout_golden_snapshots_when_present() {
    let runtime_policy = merman_model::runtime::RuntimePolicy::deterministic()
        .try_with_fixed_local_offset_minutes(0)
        .expect("valid UTC offset")
        .with_fixed_today(Some(CivilDate::new(2026, 2, 15).expect("valid date")));
    let environment = merman_render::environment::RenderEnvironment::deterministic()
        .with_text_measurement_policy(
            merman_render::environment::TextMeasurementPolicy::deterministic(),
        )
        .with_runtime_policy(runtime_policy.clone());
    let fixtures_root = workspace_root().join("fixtures");
    let render_contexts = RenderContextCatalog::load(&fixtures_root)
        .expect("load committed fixture render-context catalog");
    let mmd_files = collect_mmd_files(&fixtures_root);
    assert!(
        !mmd_files.is_empty(),
        "no .mmd fixtures found under {}",
        fixtures_root.display()
    );

    // Keep time-dependent diagrams (e.g. Gantt) deterministic for fixtures.
    // Pre-v0.13 layout goldens pin Mermaid 12.4.1 semantics; `json` is Mermaid 13-only.
    let engine = MermaidEngine::new()
        .with_compatibility_policy(merman_model::config::CompatibilityPolicy::Mermaid12)
        .with_upstream_compat_site_config(legacy_init_theme_compat_config())
        .with_runtime_policy(runtime_policy);
    let layout_opts = LayoutOptions::default();
    let mut failures: Vec<String> = Vec::new();

    for mmd_path in mmd_files {
        let golden_path = mmd_path.with_extension("layout.golden.json");
        if !golden_path.is_file() {
            continue;
        }

        let text = match fs::read_to_string(&mmd_path) {
            Ok(v) => v,
            Err(err) => {
                failures.push(format!("failed to read {}: {err}", mmd_path.display()));
                continue;
            }
        };

        let fixture_site_config = render_contexts
            .context_for_fixture(&mmd_path)
            .unwrap_or_else(|error| {
                panic!(
                    "failed to resolve fixture render context for {}: {error}",
                    mmd_path.display()
                )
            })
            .map(|context| common::presentation_config(context.site_config_value()));
        let fixture_engine = match fixture_site_config {
            Some(site_config) => engine.clone().with_site_config(
                merman_core::presentation::SourcePresentationConfig::from_config(
                    site_config.as_config().clone(),
                ),
            ),
            None => engine.clone(),
        };
        let fixture_engine = if mmd_path
            .strip_prefix(&fixtures_root)
            .is_ok_and(|rel| rel.starts_with("json"))
        {
            fixture_engine
                .with_compatibility_policy(merman_model::config::CompatibilityPolicy::Mermaid13)
        } else {
            fixture_engine
        };

        let parsed =
            match futures::executor::block_on(fixture_engine.parse_diagram_for_render_model(
                &text,
                ParseOptions {
                    suppress_errors: true,
                },
            )) {
                Ok(Some(v)) => v.into_presentation(),
                Ok(None) => {
                    failures.push(format!("no diagram detected in {}", mmd_path.display()));
                    continue;
                }
                Err(err) => {
                    failures.push(format!("parse failed for {}: {err}", mmd_path.display()));
                    continue;
                }
            };

        let diagram_type = parsed.metadata().diagram_type.clone();
        let session = environment.begin_session().expect("begin render session");
        let artifact = match family::prepare(&parsed, &layout_opts, session) {
            Ok(v) => v,
            Err(
                merman_render::Error::UnsupportedDiagram { .. }
                | merman_render::Error::MissingCapability { .. },
            ) => {
                continue;
            }
            Err(err) => {
                failures.push(format!("layout failed for {}: {err}", mmd_path.display()));
                continue;
            }
        };

        let mut layout_json = match artifact.layout_json() {
            Ok(artifact_json) => artifact_json
                .get("layout")
                .map(|value| merman_model::ManagedJson::from(value).into_unmanaged_value())
                .expect("layout artifact contains layout projection"),
            Err(err) => {
                failures.push(format!(
                    "layout serialization failed for {}: {err}",
                    mmd_path.display()
                ));
                continue;
            }
        };
        round_json_numbers(&mut layout_json, 3);

        let mut actual = serde_json::json!({
            "diagramType": diagram_type,
            "layout": layout_json,
        });
        normalize_dynamic_fields(&diagram_type, &mut actual);

        let expected_text = match fs::read_to_string(&golden_path) {
            Ok(v) => v,
            Err(err) => {
                failures.push(format!(
                    "failed to read golden {}: {err}",
                    golden_path.display()
                ));
                continue;
            }
        };

        let mut expected: JsonValue = match serde_json::from_str(&expected_text) {
            Ok(v) => v,
            Err(err) => {
                failures.push(format!(
                    "failed to parse golden {}: {err}",
                    golden_path.display()
                ));
                continue;
            }
        };
        normalize_dynamic_fields(&diagram_type, &mut expected);
        project_legacy_flowchart_snapshot(&expected, &mut actual);

        if actual != expected {
            let first_mismatch = first_json_mismatch(&expected, &actual, "")
                .unwrap_or_else(|| "unable to locate unequal values".to_owned());
            failures.push(format!(
                "layout snapshot mismatch for {}\n  expected: {}\n  first mismatch: {}\n  hint: regenerate via `cargo run -p xtask --features render-parity -- update-layout-snapshots --filter {}`",
                mmd_path.display(),
                golden_path.display(),
                first_mismatch,
                mmd_path.file_stem().and_then(|s| s.to_str()).unwrap_or("")
            ));
        }
    }

    if !failures.is_empty() {
        panic!("{}", failures.join("\n\n"));
    }
}

#[test]
fn legacy_flowchart_goldens_keep_checking_their_recorded_layout_fields() {
    for family in ["FlowchartV2", "AgentflowDiagram"] {
        let legacy = serde_json::json!({"layout": {family: {"nodes": ["A"]}}});
        let current = serde_json::json!({
            "layout": {family: {"nodes": ["A"], "shapeGeometries": [{"id": "A"}]}}
        });
        let mut actual = current.clone();
        project_legacy_flowchart_snapshot(&legacy, &mut actual);
        assert_eq!(actual, legacy);

        let mut actual = current.clone();
        actual["layout"][family]["shapeGeometries"][0]["id"] = serde_json::json!("B");
        project_legacy_flowchart_snapshot(&current, &mut actual);
        assert_ne!(actual, current);
    }
}

#[test]
fn layout_snapshot_mismatch_diagnostic_reports_the_first_json_path() {
    let expected = serde_json::json!({"layout": {"nodes": [{"x": 1.25}]}});
    let actual = serde_json::json!({"layout": {"nodes": [{"x": 1.251}]}});

    let mismatch = first_json_mismatch(&expected, &actual, "").expect("values differ");
    assert!(mismatch.contains("/layout/nodes/0/x"));
    assert!(mismatch.contains("absolute delta"));
}

#[test]
fn radar_layout_snapshot_rounds_only_curve_path_coordinates() {
    let snapshot = |path: &str| {
        serde_json::json!({
            "diagramType": "radar",
            "layout": {"RadarDiagram": {"curves": [{
                "path_d": path,
                "label": "Release 1.23456e-7",
                "points": [{"x": 1.23456, "y": -0.0}]
            }]}}
        })
    };
    let mut expected = snapshot(
        "M1.2858791391047208e-14,-210 C-260.58704399873767,-68.8499999999998 -220.83647796503195,-127.49999999999983 0,0 Z",
    );
    let mut actual = snapshot(
        "M1.2858791391047208e-14,-210 C-260.58704399873767,-68.84999999999982 -220.83647796503195,-127.49999999999984 0,0 Z",
    );
    let original = actual.clone();
    normalize_dynamic_fields("radar", &mut expected);
    normalize_dynamic_fields("radar", &mut actual);
    assert_eq!(expected, actual);
    let curve = &actual["layout"]["RadarDiagram"]["curves"][0];
    assert_eq!(curve["label"], "Release 1.23456e-7");
    assert_eq!(
        curve["points"],
        original["layout"]["RadarDiagram"]["curves"][0]["points"]
    );
    assert_eq!(
        curve["path_d"],
        "M[0],[-210] C[-260.587],[-68.85] [-220.836],[-127.5] [0],[0] Z"
    );

    for path in [
        "M0,-210 C-260.587,-68.852 -220.836,-127.5 0,0 Z",
        "M0,-210 c-260.587,-68.85 -220.836,-127.5 0,0 Z",
        "M0,-210 L-260.587,-68.85 -220.836,-127.5 0,0 Z",
        "M0,-210 C-260.587,-68.85 -220.836,-127.5 0,0",
    ] {
        let mut changed = snapshot(path);
        normalize_dynamic_fields("radar", &mut changed);
        assert_ne!(
            expected, changed,
            "path regression must remain visible: {path}"
        );
    }

    let mut nonfinite = snapshot("MNaN,-Infinity CInfinity,NaN -0.0000001,+1.25e2 0,0 Z");
    normalize_dynamic_fields("radar", &mut nonfinite);
    assert_eq!(
        nonfinite["layout"]["RadarDiagram"]["curves"][0]["path_d"],
        "MNaN,-Infinity CInfinity,NaN [0],[125] [0],[0] Z"
    );

    let mut huge = snapshot("M1e308,0 C1e309,0 2e308,0 0,0 Z");
    normalize_dynamic_fields("radar", &mut huge);
    assert_eq!(
        huge["layout"]["RadarDiagram"]["curves"][0]["path_d"],
        "M[1e308],[0] C[1e309],[0] [2e308],[0] [0],[0] Z"
    );

    for (first, second) in [
        (
            "M0,0 C12,34 56,78 90,12 Z",
            "M0,0 C1+2,3+4 5+6,7+8 9+0,1+2 Z",
        ),
        ("M10,20 Z", "M1-0.0000001,2-0.0000001 Z"),
    ] {
        let mut first = snapshot(first);
        let mut second = snapshot(second);
        normalize_dynamic_fields("radar", &mut first);
        normalize_dynamic_fields("radar", &mut second);
        assert_ne!(first, second, "operand boundaries must remain distinct");
    }

    let mut other_family = original.clone();
    normalize_dynamic_fields("flowchart", &mut other_family);
    assert_eq!(other_family, original);
}
