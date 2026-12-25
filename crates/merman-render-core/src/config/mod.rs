//! Borrowed render configuration lookups, independent of CSS parsing.

use merman_model::config::CompatibilityPolicy;
pub use merman_model::config::UNBALANCED_CSS_SENTINEL;
use serde_json::Value;

#[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
mod css;
#[cfg(any(feature = "css-style", feature = "lean-text-layout"))]
pub use css::*;
mod resolved;
pub use resolved::*;

pub trait ConfigLookup {
    fn get(&self, key: &str) -> Option<&Value>;

    fn compatibility_policy(&self) -> CompatibilityPolicy {
        CompatibilityPolicy::default()
    }
}

impl ConfigLookup for Value {
    fn get(&self, key: &str) -> Option<&Value> {
        Value::get(self, key)
    }
}

impl ConfigLookup for merman_model::MermaidConfig {
    fn get(&self, key: &str) -> Option<&Value> {
        Self::get(self, key)
    }
}

impl ConfigLookup for merman_model::presentation::PresentationConfig {
    fn get(&self, key: &str) -> Option<&Value> {
        Self::get(self, key)
    }

    fn compatibility_policy(&self) -> CompatibilityPolicy {
        Self::compatibility_policy(self)
    }
}

pub const DEFAULT_DIAGRAM_LOOK: &str = "classic";

/// Unified work-metered `themeCSS` admission shared by all NativeCompact / DrawList entries.
///
/// Charges emit work proportional to the `themeCSS` byte length (`1 + css.len().div_ceil(32)`)
/// with periodic cancellation checkpoints for large strings, ignores blank strings and
/// [`UNBALANCED_CSS_SENTINEL`], rejects untrusted authored CSS with
/// [`Error::UntrustedThemeCss`](crate::Error::UntrustedThemeCss), and rejects trusted authored CSS
/// with [`Error::UnsupportedSvgOutputProfile`](crate::Error::UnsupportedSvgOutputProfile) so
/// `Auto` output profile selection falls back cleanly to Parity SVG.
#[cfg(all(feature = "resources", feature = "svg-profile"))]
pub fn admit_compact_theme_css(
    config: &(impl ConfigLookup + ?Sized),
    trusted_theme_css: bool,
    meter: &crate::resources::OperationWorkMeter,
    reason: &'static str,
) -> crate::Result<()> {
    let Some(raw) = config.get("themeCSS") else {
        return Ok(());
    };
    if raw.is_null() {
        return Ok(());
    }
    let reject = || {
        if trusted_theme_css {
            crate::Error::UnsupportedSvgOutputProfile {
                profile: crate::svg_output::SvgOutputProfile::NativeCompact,
                reason,
            }
        } else {
            crate::Error::UntrustedThemeCss
        }
    };
    let Some(css) = raw.as_str() else {
        meter.charge_emit_work(1)?;
        return Err(reject());
    };
    const CHECKPOINT_CHUNK: usize = 64 * 1024;
    if css.len() > CHECKPOINT_CHUNK {
        for chunk in css.as_bytes().chunks(CHECKPOINT_CHUNK) {
            meter.checkpoint(merman_model::OperationPhase::Emit)?;
            meter.charge_emit_work(chunk.len().div_ceil(32))?;
        }
        meter.charge_emit_work(1)?;
    } else {
        meter.charge_emit_work(1 + css.len().div_ceil(32))?;
    }
    let trimmed = css.trim();
    if !trimmed.is_empty() && trimmed != UNBALANCED_CSS_SENTINEL {
        return Err(reject());
    }
    Ok(())
}

pub fn value_at<'a>(cfg: &'a (impl ConfigLookup + ?Sized), path: &[&str]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    rest.iter()
        .try_fold(cfg.get(first)?, |value, key| value.get(*key))
}

pub fn config_string(cfg: &(impl ConfigLookup + ?Sized), path: &[&str]) -> Option<String> {
    value_at(cfg, path).and_then(|v| v.as_str().map(str::to_string))
}

/// Selects a string and its actual origin together; empty strings remain CSS tokens.
pub fn selected_config_string<'a>(
    cfg: &'a (impl ConfigLookup + ?Sized),
    paths: &[&'static str],
) -> Option<(&'static str, &'a str)> {
    paths.iter().find_map(|&path| {
        let mut keys = path.split('.');
        let first = cfg.get(keys.next()?)?;
        let value = keys.try_fold(first, |value, key| value.get(key))?;
        Some((path, value.as_str()?))
    })
}

pub fn json_string_or_first_array(value: &Value) -> Option<String> {
    value.as_str().map(str::to_string).or_else(|| {
        value
            .as_array()
            .and_then(|values| values.first()?.as_str())
            .map(str::to_string)
    })
}

pub fn config_string_or_first_array(
    cfg: &(impl ConfigLookup + ?Sized),
    path: &[&str],
) -> Option<String> {
    value_at(cfg, path).and_then(json_string_or_first_array)
}

pub fn json_string_vec(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

pub fn config_string_vec(cfg: &(impl ConfigLookup + ?Sized), path: &[&str]) -> Vec<String> {
    value_at(cfg, path).map_or_else(Vec::new, json_string_vec)
}

pub fn config_bool(cfg: &(impl ConfigLookup + ?Sized), path: &[&str]) -> Option<bool> {
    value_at(cfg, path).and_then(Value::as_bool)
}

pub fn json_bool(v: &Value) -> Option<bool> {
    v.as_bool()
        .or_else(|| v.as_i64().map(|n| n != 0))
        .or_else(|| v.as_u64().map(|n| n != 0))
        .or_else(|| {
            v.as_str()
                .and_then(|s| match s.trim().to_ascii_lowercase().as_str() {
                    "true" | "yes" | "on" | "1" => Some(true),
                    "false" | "no" | "off" | "0" => Some(false),
                    _ => None,
                })
        })
}

// Theme overrides retain their JSON types; source drawing guards use JavaScript truthiness.
pub fn json_value_is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64() != Some(0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

pub fn config_effective_html_labels(cfg: &(impl ConfigLookup + ?Sized)) -> bool {
    config_bool(cfg, &["htmlLabels"])
        .or_else(|| config_bool(cfg, &["flowchart", "htmlLabels"]))
        .unwrap_or(true)
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct DiagramLook<'a> {
    /// The effective look used by layout and renderer behavior.
    value: &'a str,
    /// The allow-listed token preserved when a renderer serializes `data-look`.
    ///
    /// Mermaid's State v2 fixtures can contain the historical `default` token. It behaves like
    /// `classic`, but the token is still observable in the generated DOM. Keep that compatibility
    /// spelling separate from the effective behavior so accepting it does not open an arbitrary
    /// selector-valued input path.
    serialized_value: &'a str,
}

pub fn requests_rough_rendering(
    look: Option<&str>,
    theme: Option<&str>,
    native_sketch: bool,
) -> bool {
    native_sketch
        || matches!(look.map(str::trim), Some("handDrawn" | "sketch"))
        || theme.map(str::trim) == Some("sketch")
}

#[cfg(feature = "theme-geometry")]
pub fn is_sketch_edge(style: merman_theme_contract::v2::EdgeStyle) -> bool {
    style == merman_theme_contract::v2::EdgeStyle::Sketch
}

impl<'a> DiagramLook<'a> {
    pub fn from_raw(raw: Option<&'a str>) -> Self {
        let serialized_value = if requests_rough_rendering(raw, None, false) {
            "handDrawn"
        } else {
            raw.map(str::trim)
                .filter(|look| matches!(*look, "classic" | "neo" | "default"))
                .unwrap_or(DEFAULT_DIAGRAM_LOOK)
        };
        let value = match serialized_value {
            "default" => DEFAULT_DIAGRAM_LOOK,
            value => value,
        };
        Self {
            value,
            serialized_value,
        }
    }

    pub fn into_static(self) -> DiagramLook<'static> {
        let serialized_value = match self.serialized_value {
            "handDrawn" => "handDrawn",
            "neo" => "neo",
            "default" => "default",
            _ => DEFAULT_DIAGRAM_LOOK,
        };
        DiagramLook::from_raw(Some(serialized_value))
    }

    pub fn as_str(&self) -> &'a str {
        self.value
    }

    pub fn serialized(&self) -> &'a str {
        self.serialized_value
    }

    pub fn is_neo(&self) -> bool {
        self.value == "neo"
    }

    pub fn is_hand_drawn(&self) -> bool {
        self.value == "handDrawn"
    }
}

impl std::fmt::Display for DiagramLook<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.value)
    }
}

pub fn config_diagram_look(cfg: &(impl ConfigLookup + ?Sized)) -> DiagramLook<'_> {
    DiagramLook::from_raw(value_at(cfg, &["look"]).and_then(Value::as_str))
}

pub fn mermaid_config_diagram_look(
    cfg: &merman_model::presentation::PresentationConfig,
) -> DiagramLook<'_> {
    DiagramLook::from_raw(cfg.get_str("look"))
}

pub use merman_model::json::finite_number as json_f64;

pub fn config_f64(cfg: &(impl ConfigLookup + ?Sized), path: &[&str]) -> Option<f64> {
    value_at(cfg, path).and_then(json_f64)
}

pub fn config_f64_or(cfg: &(impl ConfigLookup + ?Sized), path: &[&str], default: f64) -> f64 {
    config_f64(cfg, path).unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn json_f64_accepts_json_numbers_and_plain_numeric_strings() {
        assert_eq!(json_f64(&json!(100)), Some(100.0));
        assert_eq!(json_f64(&json!(70.5)), Some(70.5));
        assert_eq!(json_f64(&json!("100")), Some(100.0));
        assert_eq!(json_f64(&json!(" 70.5 ")), Some(70.5));
    }

    #[test]
    fn json_f64_rejects_css_or_nonfinite_strings() {
        assert_eq!(json_f64(&json!("100px")), None);
        assert_eq!(json_f64(&json!("NaN")), None);
        assert_eq!(json_f64(&json!("inf")), None);
    }

    #[test]
    fn config_f64_walks_paths_and_accepts_yaml_string_numbers() {
        let cfg = json!({
            "flowchart": {
                "rankSpacing": "100",
                "nodeSpacing": "70.5"
            }
        });

        assert_eq!(config_f64(&cfg, &["flowchart", "rankSpacing"]), Some(100.0));
        assert_eq!(config_f64(&cfg, &["flowchart", "nodeSpacing"]), Some(70.5));
        assert_eq!(config_f64(&cfg, &["missing", "rankSpacing"]), None);
    }

    #[test]
    fn config_string_or_first_array_accepts_string_and_array_first_item() {
        let cfg = json!({
            "themeVariables": {
                "fontFamily": ["Courier", "Ignored"],
                "textColor": "#333"
            }
        });

        assert_eq!(
            config_string_or_first_array(&cfg, &["themeVariables", "fontFamily"]),
            Some("Courier".to_string())
        );
        assert_eq!(
            config_string_or_first_array(&cfg, &["themeVariables", "textColor"]),
            Some("#333".to_string())
        );
        assert_eq!(
            config_string_or_first_array(&cfg, &["themeVariables", "missing"]),
            None
        );
    }

    #[test]
    fn config_string_vec_accepts_string_arrays_and_ignores_non_arrays() {
        let cfg = json!({
            "journey": {
                "actorColours": ["#111", 2, "#333"],
                "sectionFills": "not-an-array"
            }
        });

        assert_eq!(
            config_string_vec(&cfg, &["journey", "actorColours"]),
            vec!["#111".to_string(), "#333".to_string()]
        );
        assert_eq!(
            config_string_vec(&cfg, &["journey", "sectionFills"]),
            Vec::<String>::new()
        );
        assert_eq!(
            config_string_vec(&cfg, &["journey", "missing"]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn config_bool_accepts_only_json_bool() {
        let cfg = json!({
            "a": true,
            "b": "true"
        });

        assert_eq!(config_bool(&cfg, &["a"]), Some(true));
        assert_eq!(config_bool(&cfg, &["b"]), None);
    }

    #[test]
    fn config_diagram_look_trims_and_defaults_to_classic() {
        assert_eq!(
            config_diagram_look(&json!({ "look": " neo " })).as_str(),
            "neo"
        );
        assert!(config_diagram_look(&json!({ "look": "neo" })).is_neo());
        assert_eq!(
            config_diagram_look(&json!({ "look": "handDrawn" })).as_str(),
            "handDrawn"
        );
        assert_eq!(
            config_diagram_look(&json!({})).as_str(),
            DEFAULT_DIAGRAM_LOOK
        );
        assert_eq!(
            config_diagram_look(&json!({ "look": "" })).as_str(),
            DEFAULT_DIAGRAM_LOOK
        );
        assert_eq!(
            config_diagram_look(&json!({ "look": "neo\"]{color:red}" })).as_str(),
            DEFAULT_DIAGRAM_LOOK
        );
        let default_cfg = json!({ "look": " default " });
        let default = config_diagram_look(&default_cfg);
        assert_eq!(default.as_str(), DEFAULT_DIAGRAM_LOOK);
        assert_eq!(default.serialized(), "default");
        assert_eq!(default.into_static().serialized(), "default");
        assert_eq!(default.into_static().as_str(), DEFAULT_DIAGRAM_LOOK);
        let missing_cfg = json!({});
        let missing = config_diagram_look(&missing_cfg);
        assert_eq!(missing.serialized(), DEFAULT_DIAGRAM_LOOK);
    }
}
