use crate::json_value::{
    ManagedJson, clone_value_nonrecursive, clone_value_nonrecursive_with_control,
    drop_value_nonrecursive,
};
use crate::presentation::SourcePresentationConfig;
use crate::theme_color::{self, ColorAdjustment, ColorError};
use crate::{OperationCancelled, OperationControl, OperationControlResult};
use merman_model::config::{MermaidThemeId, SectionOverride};
use merman_model::presentation::ThemeEvaluationLimitExceeded;
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, OnceLock};

mod staged;
use staged::{ResolvedThemeVariables, ThemeProgram, ThemeState};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ThemeResolutionError {
    #[error(transparent)]
    Color(#[from] ColorError),
    #[error(transparent)]
    EvaluationLimit(#[from] ThemeEvaluationLimitExceeded),
    #[error(transparent)]
    Cancelled(#[from] OperationCancelled),
}

type ThemeResult<T> = Result<T, ThemeResolutionError>;

impl From<ThemeResolutionError> for crate::Error {
    fn from(error: ThemeResolutionError) -> Self {
        match error {
            ThemeResolutionError::Color(error) => Self::ThemeColor(error),
            ThemeResolutionError::EvaluationLimit(error) => Self::ThemeEvaluationLimit(error),
            ThemeResolutionError::Cancelled(error) => Self::from(error),
        }
    }
}

const THEME_RUNTIME_SCHEMA_VERSION: u32 = 6;
const THEME_ORACLE_CASE_COUNT: usize = MermaidThemeId::ALL.len() * 5 + 12;
const GOLDEN_ONLY_RESOLVED_THEMES: [MermaidThemeId; 4] = [
    MermaidThemeId::Base,
    MermaidThemeId::Dark,
    MermaidThemeId::Forest,
    MermaidThemeId::Neutral,
];
#[cfg(test)]
const THEME_AUDIT_SCHEMA_VERSION: u32 = 3;

// Generated from the content-pinned Mermaid runtime by `xtask gen-theme-snapshot`.
static GENERATED_THEME_RUNTIME: OnceLock<GeneratedThemeRuntime<'static>> = OnceLock::new();

#[cfg(test)]
static GENERATED_THEME_ORACLES: OnceLock<GeneratedThemeOracles<'static>> = OnceLock::new();

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GeneratedThemeRuntime<'a> {
    schema_version: u32,
    provenance: GeneratedThemeProvenance,
    key_table: Vec<Box<str>>,
    value_table: Vec<Value>,
    #[serde(borrow)]
    prepared_constructors: GeneratedThemeConstructors<'a>,
    #[serde(borrow)]
    themes: BTreeMap<String, CompactThemeMap<'a>>,
    #[serde(borrow)]
    dark_mode_true_overrides: BTreeMap<String, CompactThemeMap<'a>>,
    oracle_case_count: usize,
}

impl<'a> GeneratedThemeRuntime<'a> {
    fn resolved_snapshot<'s>(
        &'s self,
        snapshot: &'s CompactThemeMap<'a>,
    ) -> &'s Map<String, Value> {
        snapshot.resolved(&self.key_table, &self.value_table)
    }

    fn resolved_override<'s, 'base>(
        &'s self,
        snapshot: &'s CompactThemeMap<'a>,
        base: impl FnOnce() -> &'base Map<String, Value>,
    ) -> &'s Map<String, Value> {
        snapshot.resolved_with_base(&self.key_table, &self.value_table, base)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GeneratedThemeConstructors<'a> {
    #[serde(borrow)]
    base: CompactThemeMap<'a>,
    #[serde(borrow)]
    dark: CompactThemeMap<'a>,
    #[serde(borrow)]
    default: GeneratedDefaultConstructor<'a>,
    #[serde(borrow)]
    forest: CompactThemeMap<'a>,
    #[serde(borrow)]
    neutral: CompactThemeMap<'a>,
}

impl<'a> GeneratedThemeConstructors<'a> {
    fn snapshots(&self) -> [&CompactThemeMap<'a>; 5] {
        [
            &self.base,
            &self.dark,
            &self.default.xy_chart,
            &self.forest,
            &self.neutral,
        ]
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GeneratedDefaultConstructor<'a> {
    #[serde(borrow)]
    xy_chart: CompactThemeMap<'a>,
}

#[derive(Debug, Deserialize)]
#[serde(transparent)]
struct CompactThemeMap<'a> {
    #[serde(borrow)]
    encoded: &'a RawValue,
    #[serde(skip)]
    decoded: OnceLock<Arc<SectionOverride>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum CompactToken {
    Index(usize),
    Object(Vec<CompactToken>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompactOverride {
    set: Vec<CompactToken>,
    remove: Vec<usize>,
}

fn decode_compact_entries(
    entries: &[CompactToken],
    keys: &[Box<str>],
    values: &[Value],
) -> Map<String, Value> {
    let (pairs, remainder) = entries.as_chunks::<2>();
    assert!(
        remainder.is_empty(),
        "generated compact theme entries must be key/value pairs"
    );
    let mut map = Map::with_capacity(pairs.len());
    for [key_token, value_token] in pairs {
        let CompactToken::Index(key_idx) = key_token else {
            panic!("generated compact theme key must be a key-table index");
        };
        let key = keys[*key_idx].as_ref().to_owned();
        let value = match value_token {
            CompactToken::Index(val_idx) => clone_theme_value(&values[*val_idx]),
            CompactToken::Object(nested) => {
                Value::Object(decode_compact_entries(nested, keys, values))
            }
        };
        map.insert(key, value);
    }
    map
}

impl CompactThemeMap<'_> {
    fn resolved(&self, keys: &[Box<str>], values: &[Value]) -> &Map<String, Value> {
        theme_section_map(self.resolved_section(keys, values))
    }

    fn resolved_section(&self, keys: &[Box<str>], values: &[Value]) -> &Arc<SectionOverride> {
        self.decoded.get_or_init(|| {
            let entries: Vec<CompactToken> = serde_json::from_str(self.encoded.get())
                .expect("generated compact theme snapshot has an encoded array");
            Arc::new(SectionOverride::from_value(Value::Object(
                decode_compact_entries(&entries, keys, values),
            )))
        })
    }

    fn resolved_with_base<'base>(
        &self,
        keys: &[Box<str>],
        values: &[Value],
        base: impl FnOnce() -> &'base Map<String, Value>,
    ) -> &Map<String, Value> {
        theme_section_map(self.decoded.get_or_init(|| {
            let changes: CompactOverride = serde_json::from_str(self.encoded.get())
                .expect("generated compact dark mode delta is valid");
            let mut restored = clone_theme_map(base());
            for key_idx in changes.remove {
                let key = keys[key_idx].as_ref();
                assert!(
                    restored.remove(key).is_some(),
                    "generated removal requires a base key"
                );
            }
            restored.extend(decode_compact_entries(&changes.set, keys, values));
            Arc::new(SectionOverride::from_value(Value::Object(restored)))
        }))
    }
}

fn theme_section_map(section: &SectionOverride) -> &Map<String, Value> {
    section
        .as_value()
        .as_object()
        .expect("theme variables are an object")
}

#[cfg(test)]
#[derive(Debug, Deserialize)]
#[serde(transparent)]
struct GeneratedThemeMap<'a> {
    #[serde(borrow)]
    encoded: &'a RawValue,
    #[serde(skip)]
    decoded: OnceLock<Map<String, Value>>,
}

#[cfg(test)]
impl GeneratedThemeMap<'_> {
    fn resolved(&self) -> &Map<String, Value> {
        self.decoded.get_or_init(|| {
            serde_json::from_str(self.encoded.get())
                .expect("generated theme snapshot has an object")
        })
    }

    fn resolved_with_base<'base>(
        &self,
        base: impl FnOnce() -> &'base Map<String, Value>,
    ) -> &Map<String, Value> {
        self.decoded.get_or_init(|| {
            let changes = serde_json::from_str(self.encoded.get())
                .expect("generated dark mode delta has an object");
            restore_theme_overrides(base(), changes)
        })
    }
}

#[cfg(test)]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GeneratedThemeOracles<'a> {
    schema_version: u32,
    provenance: GeneratedThemeProvenance,
    #[serde(borrow)]
    themes: BTreeMap<String, GeneratedThemeMap<'a>>,
    #[serde(borrow)]
    dark_mode_true_overrides: BTreeMap<String, GeneratedThemeMap<'a>>,
    oracle_cases: Vec<Value>,
    stage_oracle_cases: Vec<Value>,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GeneratedThemeProvenance {
    generator: String,
    mermaid_version: String,
    mermaid_package_sha256: String,
    mermaid_source_tag: String,
    mermaid_source_commit: String,
}

fn get_truthy_string(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

pub(crate) fn is_js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|value| value != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn required_color(
    map: &Map<String, Value>,
    key: &str,
    control: &OperationControl,
) -> ThemeResult<String> {
    if let Some(color) = get_truthy_string(map, key) {
        return Ok(color);
    }
    let input = match map.get(key) {
        Some(value) => format_theme_input(value, control)?,
        None => format!("missing theme color `{key}`"),
    };
    Err(ColorError::UnsupportedFormat { input }.into())
}

fn format_theme_input(value: &Value, control: &OperationControl) -> OperationControlResult<String> {
    match value {
        Value::Array(_) | Value::Object(_) => {
            let value =
                ManagedJson::from_value(clone_value_nonrecursive_with_control(value, control)?);
            let mut bytes = Vec::new();
            value
                .write_json_controlled(&mut bytes, control)?
                .expect("JSON can be written to a byte buffer");
            Ok(String::from_utf8(bytes).expect("JSON is UTF-8"))
        }
        scalar => Ok(scalar.to_string()),
    }
}

fn clone_theme_value(value: &Value) -> Value {
    match value {
        Value::Array(_) | Value::Object(_) => clone_value_nonrecursive(value),
        scalar => scalar.clone(),
    }
}

fn clone_theme_map(map: &Map<String, Value>) -> Map<String, Value> {
    map.iter()
        .map(|(key, value)| (key.clone(), clone_theme_value(value)))
        .collect()
}

fn insert_theme_value(map: &mut Map<String, Value>, key: String, value: Value) {
    if let Some(old) = map.insert(key, value) {
        drop_value_nonrecursive(old);
    }
}

#[derive(Default)]
struct ManagedThemeMap(Map<String, Value>);

impl ManagedThemeMap {
    fn into_map(mut self) -> Map<String, Value> {
        std::mem::take(&mut self.0)
    }
}

impl Deref for ManagedThemeMap {
    type Target = Map<String, Value>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for ManagedThemeMap {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for ManagedThemeMap {
    fn drop(&mut self) {
        drop_value_nonrecursive(Value::Object(std::mem::take(&mut self.0)));
    }
}

fn value_is_missing(map: &Map<String, Value>, key: &str) -> bool {
    map.get(key).is_none_or(|value| !is_js_truthy(value))
}

fn set_if_missing(map: &mut Map<String, Value>, key: &str, value: Value) {
    if value_is_missing(map, key) {
        insert_theme_value(map, key.to_string(), value);
    } else {
        drop_value_nonrecursive(value);
    }
}

fn set_string_if_missing(map: &mut Map<String, Value>, key: &str, value: impl Into<String>) {
    set_if_missing(map, key, Value::String(value.into()));
}

fn set_derived_string_unless_explicit(
    map: &mut Map<String, Value>,
    explicit: &Map<String, Value>,
    key: &str,
    value: impl Into<String>,
) {
    if !explicit.contains_key(key) {
        insert_theme_value(map, key.to_string(), Value::String(value.into()));
    }
}

#[cfg(test)]
fn theme_variables_map(config: &crate::MermaidConfig) -> Map<String, Value> {
    match config.get("themeVariables") {
        Some(Value::Object(map)) => clone_theme_map(map),
        _ => Map::new(),
    }
}

fn generated_theme_runtime() -> &'static GeneratedThemeRuntime<'static> {
    GENERATED_THEME_RUNTIME.get_or_init(parse_generated_theme_runtime)
}

fn parse_generated_theme_runtime() -> GeneratedThemeRuntime<'static> {
    let artifact: GeneratedThemeRuntime<'_> =
        serde_json::from_str(include_str!("generated/theme_variables.json"))
            .expect("generated Mermaid theme runtime JSON is valid");
    assert_eq!(artifact.schema_version, THEME_RUNTIME_SCHEMA_VERSION);
    assert_generated_theme_provenance(&artifact.provenance);
    assert_eq!(artifact.oracle_case_count, THEME_ORACLE_CASE_COUNT);
    assert!(!artifact.key_table.is_empty());
    assert!(!artifact.value_table.is_empty());
    for snapshot in artifact.prepared_constructors.snapshots() {
        assert!(snapshot.encoded.get().starts_with('['));
    }
    let runtime_themes = MermaidThemeId::ALL
        .iter()
        .filter(|theme| !GOLDEN_ONLY_RESOLVED_THEMES.contains(theme));
    let theme_count = runtime_themes.clone().count();
    assert_eq!(artifact.themes.len(), theme_count);
    assert_eq!(artifact.dark_mode_true_overrides.len(), theme_count);
    for theme in runtime_themes {
        assert!(
            artifact.themes[theme.as_str()]
                .encoded
                .get()
                .starts_with('[')
        );
        assert!(
            artifact.dark_mode_true_overrides[theme.as_str()]
                .encoded
                .get()
                .starts_with('{')
        );
    }
    artifact
}

#[cfg(test)]
fn assert_generated_resolved_snapshots<'theme>(
    sections: [&BTreeMap<String, GeneratedThemeMap<'_>>; 2],
    themes: impl Iterator<Item = &'theme MermaidThemeId> + Clone,
) {
    let theme_count = themes.clone().count();
    for section in sections {
        assert_eq!(section.len(), theme_count);
        for theme in themes.clone() {
            assert!(section[theme.as_str()].encoded.get().starts_with('{'));
        }
    }
}

#[test]
fn generated_theme_sections_decode_on_demand() {
    let artifact = parse_generated_theme_runtime();
    let name = MermaidThemeId::ReduxColor.as_str();
    let light = &artifact.themes[name];
    let dark = &artifact.dark_mode_true_overrides[name];
    assert!(light.decoded.get().is_none());
    assert!(dark.decoded.get().is_none());
    assert!(std::ptr::eq(
        artifact.resolved_snapshot(light),
        artifact.resolved_snapshot(light)
    ));
    let dark_values = artifact.resolved_override(dark, || artifact.resolved_snapshot(light));
    assert!(std::ptr::eq(
        dark_values,
        artifact.resolved_override(dark, || panic!("dark map was decoded already"))
    ));
    assert!(
        artifact
            .themes
            .iter()
            .all(|(other, snapshot)| (other == name) == snapshot.decoded.get().is_some())
    );
    assert!(
        artifact
            .dark_mode_true_overrides
            .iter()
            .all(|(other, snapshot)| (other == name) == snapshot.decoded.get().is_some())
    );
    assert!(
        artifact
            .prepared_constructors
            .snapshots()
            .into_iter()
            .all(|snapshot| snapshot.decoded.get().is_none())
    );
}

// The test-only oracle artifact stores exact top-level set/remove deltas. Assigned nulls and
// objects replace whole values, unlike JSON merge patch.
#[cfg(test)]
fn restore_theme_overrides(base: &Map<String, Value>, changes: Value) -> Map<String, Value> {
    let Value::Object(mut changes) = changes else {
        panic!("generated theme overrides are an object");
    };
    let Value::Object(assignments) = changes.remove("set").expect("generated overrides have set")
    else {
        panic!("generated theme assignments are an object");
    };
    let Value::Array(removals) = changes
        .remove("remove")
        .expect("generated overrides have remove")
    else {
        panic!("generated theme removals are an array");
    };
    assert!(
        changes.is_empty(),
        "unknown generated theme override fields"
    );
    let mut restored = clone_theme_map(base);
    for key in removals {
        let key = key.as_str().expect("generated theme removal is a string");
        assert!(
            restored.remove(key).is_some(),
            "generated removal requires a base key"
        );
    }
    restored.extend(assignments);
    restored
}

fn assert_generated_theme_provenance(provenance: &GeneratedThemeProvenance) {
    assert_eq!(
        provenance.mermaid_version,
        crate::baseline::PINNED_MERMAID_BASELINE_VERSION
    );
    assert_eq!(
        provenance.mermaid_source_tag,
        crate::baseline::PINNED_MERMAID_BASELINE_TAG
    );
    assert_eq!(
        provenance.generator,
        "cargo run -p xtask -- gen-theme-snapshot"
    );
    assert_eq!(provenance.mermaid_source_commit.len(), 40);
    assert_eq!(provenance.mermaid_package_sha256.len(), 64);
}

#[cfg(test)]
fn generated_theme_oracles() -> &'static GeneratedThemeOracles<'static> {
    GENERATED_THEME_ORACLES.get_or_init(|| {
        let artifact: GeneratedThemeOracles<'_> = serde_json::from_str(include_str!(
            "../../../fixtures/_verification/theme_variables_oracle.json"
        ))
        .expect("generated Mermaid theme oracle JSON is valid");
        assert_eq!(artifact.schema_version, THEME_AUDIT_SCHEMA_VERSION);
        assert_generated_theme_provenance(&artifact.provenance);
        assert_eq!(
            &artifact.provenance,
            &generated_theme_runtime().provenance,
            "runtime and test-only theme artifacts must share one provenance"
        );
        assert_generated_resolved_snapshots(
            [&artifact.themes, &artifact.dark_mode_true_overrides],
            GOLDEN_ONLY_RESOLVED_THEMES.iter(),
        );
        assert_eq!(artifact.oracle_cases.len(), THEME_ORACLE_CASE_COUNT);
        assert!(!artifact.stage_oracle_cases.is_empty());
        artifact
    })
}

fn merge_theme_variable_defaults(target: &mut Map<String, Value>, defaults: &Map<String, Value>) {
    for (key, default_value) in defaults {
        match (target.get_mut(key), default_value) {
            (Some(Value::Object(target_map)), Value::Object(default_map)) => {
                merge_theme_variable_defaults(target_map, default_map);
            }
            (Some(Value::Null), _) => {
                insert_theme_value(target, key.clone(), clone_theme_value(default_value));
            }
            (Some(Value::String(current)), _) if current.trim().is_empty() => {
                insert_theme_value(target, key.clone(), clone_theme_value(default_value));
            }
            (None, _) => {
                insert_theme_value(target, key.clone(), clone_theme_value(default_value));
            }
            _ => {}
        }
    }
}

fn mk_border(color: &str, dark_mode: bool) -> Result<String, ColorError> {
    theme_color::adjust(
        color,
        ColorAdjustment::hsl(0.0, -40.0, if dark_mode { 10.0 } else { -10.0 }),
    )
}

const XYCHART_TEXT_COLOR_KEYS: &[&str] = &[
    "titleColor",
    "dataLabelColor",
    "legendTextColor",
    "xAxisTitleColor",
    "xAxisLabelColor",
    "xAxisTickColor",
    "xAxisLineColor",
    "yAxisTitleColor",
    "yAxisLabelColor",
    "yAxisTickColor",
    "yAxisLineColor",
];

fn apply_quadrant_theme_defaults(
    tv: &mut ThemeState<'_>,
    fill_base: &str,
    text_base: &str,
    border_base: &str,
) -> ThemeResult<()> {
    set_string_if_missing(tv, "quadrant1Fill", fill_base);
    for (key, adjustment) in [
        ("quadrant2Fill", 5.0),
        ("quadrant3Fill", 10.0),
        ("quadrant4Fill", 15.0),
    ] {
        set_string_if_missing(
            tv,
            key,
            theme_color::adjust(
                fill_base,
                ColorAdjustment::rgb(adjustment, adjustment, adjustment),
            )?,
        );
    }

    set_string_if_missing(tv, "quadrant1TextFill", text_base);
    for (key, adjustment) in [
        ("quadrant2TextFill", -5.0),
        ("quadrant3TextFill", -10.0),
        ("quadrant4TextFill", -15.0),
    ] {
        set_string_if_missing(
            tv,
            key,
            theme_color::adjust(
                text_base,
                ColorAdjustment::rgb(adjustment, adjustment, adjustment),
            )?,
        );
    }

    // Upstream omits the amount argument. Khroma therefore preserves the hue and saturation but
    // serializes the lightness as NaN. Evaluate this even when the point color is explicit: the
    // JavaScript expression computes it during updateColors() before replaying explicit values.
    let quadrant1_fill = tv.required_color("quadrant1Fill")?;
    let point_fill = if theme_color::is_dark(&quadrant1_fill)? {
        theme_color::lighten(&quadrant1_fill, f64::NAN)?
    } else {
        theme_color::darken(&quadrant1_fill, f64::NAN)?
    };
    set_string_if_missing(tv, "quadrantPointFill", point_fill);

    for key in [
        "quadrantPointTextFill",
        "quadrantXAxisTextFill",
        "quadrantYAxisTextFill",
        "quadrantTitleFill",
    ] {
        set_string_if_missing(tv, key, text_base);
    }
    for key in [
        "quadrantInternalBorderStrokeFill",
        "quadrantExternalBorderStrokeFill",
    ] {
        set_string_if_missing(tv, key, border_base);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
enum ColorTransform {
    Darken(f64),
    Lighten(f64),
}

impl ColorTransform {
    fn apply(self, color: &str) -> Result<String, ColorError> {
        match self {
            Self::Darken(amount) => theme_color::darken(color, amount),
            Self::Lighten(amount) => theme_color::lighten(color, amount),
        }
    }
}

const THEME_GIT_KEYS: [&str; 8] = [
    "git0", "git1", "git2", "git3", "git4", "git5", "git6", "git7",
];
const THEME_SCALE_KEYS: [&str; 12] = [
    "cScale0", "cScale1", "cScale2", "cScale3", "cScale4", "cScale5", "cScale6", "cScale7",
    "cScale8", "cScale9", "cScale10", "cScale11",
];
const THEME_SCALE_INVERSE_KEYS: [&str; 12] = [
    "cScaleInv0",
    "cScaleInv1",
    "cScaleInv2",
    "cScaleInv3",
    "cScaleInv4",
    "cScaleInv5",
    "cScaleInv6",
    "cScaleInv7",
    "cScaleInv8",
    "cScaleInv9",
    "cScaleInv10",
    "cScaleInv11",
];
const THEME_SCALE_PEER_KEYS: [&str; 12] = [
    "cScalePeer0",
    "cScalePeer1",
    "cScalePeer2",
    "cScalePeer3",
    "cScalePeer4",
    "cScalePeer5",
    "cScalePeer6",
    "cScalePeer7",
    "cScalePeer8",
    "cScalePeer9",
    "cScalePeer10",
    "cScalePeer11",
];
const THEME_SCALE_LABEL_KEYS: [&str; 12] = [
    "cScaleLabel0",
    "cScaleLabel1",
    "cScaleLabel2",
    "cScaleLabel3",
    "cScaleLabel4",
    "cScaleLabel5",
    "cScaleLabel6",
    "cScaleLabel7",
    "cScaleLabel8",
    "cScaleLabel9",
    "cScaleLabel10",
    "cScaleLabel11",
];
fn validate_explicit_git_transforms(
    tv: &ThemeState<'_>,
    explicit: &Map<String, Value>,
    transform: ColorTransform,
) -> ThemeResult<()> {
    for key in THEME_GIT_KEYS.iter().copied() {
        if explicit.contains_key(key) {
            transform.apply(&tv.required_color(key)?)?;
        }
    }
    Ok(())
}

pub(crate) fn apply_theme_defaults(
    config: &mut SourcePresentationConfig,
) -> Result<(), ThemeResolutionError> {
    apply_theme_defaults_controlled(config, &OperationControl::new())
        .expect("a private operation control cannot be cancelled")
}

pub(crate) fn apply_theme_defaults_controlled(
    config: &mut SourcePresentationConfig,
    control: &OperationControl,
) -> OperationControlResult<Result<(), ThemeResolutionError>> {
    let requested = config.get_str("theme").unwrap_or("default");
    // Mermaid's raw configuration runtime falls back to `default` for unknown strings. Typed
    // Merman theme APIs use `MermaidThemeId::parse` and never enter this compatibility branch.
    let theme = MermaidThemeId::parse(requested).unwrap_or_default();
    let raw = config.get("themeVariables").and_then(Value::as_object);
    let resolved = ThemeProgram::resolve(theme).resolve_variables_controlled(raw, control)?;
    Ok(resolved.map(|resolved| match resolved {
        ResolvedThemeVariables::Shared(section) => {
            config.set_computed_shared_section("themeVariables", section);
        }
        ResolvedThemeVariables::Owned(resolved) => {
            config.set_computed_value("themeVariables", Value::Object(resolved.into_map()));
        }
    }))
}

#[cfg(test)]
pub(crate) fn materialize_selected_theme(
    effective_config: SourcePresentationConfig,
    selected_theme: MermaidThemeId,
) -> Result<SourcePresentationConfig, ThemeResolutionError> {
    materialize_selected_theme_controlled(
        effective_config,
        selected_theme,
        &OperationControl::new(),
    )
    .expect("a private operation control cannot be cancelled")
}

pub(crate) fn materialize_selected_theme_controlled(
    mut effective_config: SourcePresentationConfig,
    selected_theme: MermaidThemeId,
    control: &OperationControl,
) -> OperationControlResult<Result<SourcePresentationConfig, ThemeResolutionError>> {
    #[cfg(test)]
    crate::config::record_config_work(|work| work.selected_theme_materializations += 1);
    effective_config
        .set_computed_value("theme", Value::String(selected_theme.as_str().to_string()));
    Ok(apply_theme_defaults_controlled(&mut effective_config, control)?.map(|()| effective_config))
}

#[cfg(test)]
mod tests;
