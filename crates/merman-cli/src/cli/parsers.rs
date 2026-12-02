#[cfg(feature = "analysis")]
use super::LintRuleSeverityOverride;
use super::{MAX_FIXED_UNIX_MILLIS, ResourceLimitOverride};
use clap::builder::{PossibleValue, PossibleValuesParser, TypedValueParser};
use merman::model::time::{CivilDate, UtcOffset};
#[cfg(any(feature = "svg", feature = "ascii"))]
use merman::theme::{Appearance, BuiltinPreset, ThemePrecedence};
#[cfg(feature = "analysis")]
use merman_analysis::{AnalysisRuleProfile, DiagnosticSeverity, configurable_rule_descriptor};
use std::str::FromStr;

pub(crate) type ResourceProfile = merman::model::resources::ResourceProfile;

pub(super) fn resource_profile_value_parser() -> impl TypedValueParser<Value = ResourceProfile> {
    PossibleValuesParser::new(
        merman::model::resources::RESOURCE_PROFILE_DESCRIPTORS
            .iter()
            .map(|descriptor| PossibleValue::new(descriptor.id).help(descriptor.purpose)),
    )
    .map(|id| {
        ResourceProfile::from_id(&id).expect("possible values come from the resource descriptor")
    })
}

pub(super) fn theme_value_parser() -> impl TypedValueParser<Value = String> {
    PossibleValuesParser::new(merman::supported_themes().iter().copied())
}

#[cfg(any(feature = "svg", feature = "ascii"))]
pub(super) fn builtin_preset_value_parser() -> impl TypedValueParser<Value = BuiltinPreset> {
    PossibleValuesParser::new(BuiltinPreset::ALL.iter().map(|preset| preset.as_str()))
        .map(|id| BuiltinPreset::from_id(&id).expect("listed built-in preset"))
}

#[cfg(any(feature = "svg", feature = "ascii"))]
pub(super) fn appearance_value_parser() -> impl TypedValueParser<Value = Appearance> {
    PossibleValuesParser::new([Appearance::Light.as_str(), Appearance::Dark.as_str()]).map(
        |value| match value.as_str() {
            "light" => Appearance::Light,
            _ => Appearance::Dark,
        },
    )
}

#[cfg(any(feature = "svg", feature = "ascii"))]
pub(super) fn theme_precedence_value_parser() -> impl TypedValueParser<Value = ThemePrecedence> {
    PossibleValuesParser::new(["host", "source"]).map(|value| match value.as_str() {
        "host" => ThemePrecedence::Host,
        _ => ThemePrecedence::Source,
    })
}

pub(super) fn parse_resource_limit_override(value: &str) -> Result<ResourceLimitOverride, String> {
    let Some((stable_id, raw_value)) = value.split_once('=') else {
        return Err("expected STABLE_ID=POSITIVE_U64".to_string());
    };
    if stable_id.is_empty() || stable_id.trim() != stable_id {
        return Err(
            "resource limit id must be non-empty and contain no surrounding whitespace".to_string(),
        );
    }
    if raw_value.trim() != raw_value {
        return Err("resource limit value must contain no surrounding whitespace".to_string());
    }
    Ok(ResourceLimitOverride {
        stable_id: stable_id.to_string(),
        value: parse_positive_u64(raw_value)?,
    })
}

pub(super) fn parse_detect_resource_limit_override(
    value: &str,
) -> Result<ResourceLimitOverride, String> {
    let resource_override = parse_resource_limit_override(value)?;
    if resource_override.stable_id
        != merman::model::resources::InputResourceLimitId::MaxSourceBytes.as_str()
    {
        return Err(
            "detect only accepts the `max_source_bytes` resource limit override".to_string(),
        );
    }
    Ok(resource_override)
}

#[cfg(feature = "native-fonts")]
pub(super) fn parse_font_max_bytes(value: &str) -> Result<usize, String> {
    let digits = value.bytes().take_while(u8::is_ascii_digit).count();
    let (amount, unit) = value.split_at(digits);
    let multiplier = match unit.to_ascii_lowercase().as_str() {
        "" => 1,
        "k" | "kb" | "kib" => 1 << 10,
        "m" | "mb" | "mib" => 1 << 20,
        "g" | "gb" | "gib" => 1 << 30,
        _ => return Err("expected a positive byte count or a size such as 256MiB".to_owned()),
    };
    parse_positive_usize(amount)?
        .checked_mul(multiplier)
        .ok_or_else(|| "font byte budget is too large for this platform".to_owned())
}

#[cfg(all(test, feature = "native-fonts"))]
#[test]
fn font_byte_budget_accepts_case_insensitive_binary_units() {
    for (suffix, multiplier) in [
        ("k", 1 << 10),
        ("KB", 1 << 10),
        ("kiB", 1 << 10),
        ("M", 1 << 20),
        ("mB", 1 << 20),
        ("mib", 1 << 20),
        ("g", 1 << 30),
        ("Gb", 1 << 30),
        ("GIB", 1 << 30),
    ] {
        assert_eq!(parse_font_max_bytes(&format!("1{suffix}")), Ok(multiplier));
    }
    assert!(parse_font_max_bytes(&format!("{}KB", usize::MAX)).is_err());
}

#[cfg(any(
    feature = "ascii",
    feature = "parallel-markdown",
    feature = "native-fonts"
))]
pub(super) fn parse_positive_usize(value: &str) -> Result<usize, String> {
    let parsed = value
        .parse::<usize>()
        .map_err(|_| "expected a positive integer".to_string())?;
    if parsed == 0 {
        return Err("expected a positive integer".to_string());
    }
    Ok(parsed)
}

#[cfg(feature = "analysis")]
pub(super) fn parse_lint_rule_severity_override(
    value: &str,
) -> Result<LintRuleSeverityOverride, String> {
    let Some((rule_id, severity)) = value.split_once('=') else {
        return Err("expected RULE_ID=SEVERITY".to_string());
    };
    if rule_id.trim().is_empty() {
        return Err("rule id must not be empty".to_string());
    }
    if configurable_rule_descriptor(rule_id).is_none() {
        return Err(format!(
            "unknown or non-configurable lint rule id `{rule_id}`"
        ));
    }

    Ok(LintRuleSeverityOverride {
        rule_id: rule_id.to_string(),
        severity: parse_lint_severity(severity.trim())?,
    })
}

#[cfg(feature = "analysis")]
pub(super) fn parse_lint_rule_id(value: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        return Err("rule id must not be empty".to_string());
    }
    if configurable_rule_descriptor(value).is_none() {
        return Err(format!(
            "unknown or non-configurable lint rule id `{value}`"
        ));
    }
    Ok(value.to_string())
}

#[cfg(feature = "fixes")]
pub(super) fn parse_fix_rule_id(value: &str) -> Result<String, String> {
    let Some(descriptor) = configurable_rule_descriptor(value) else {
        return Err(format!(
            "unknown or non-configurable lint rule id `{value}`"
        ));
    };
    if !descriptor.fixable {
        return Err(format!("lint rule `{value}` does not provide fixes"));
    }
    Ok(value.to_string())
}

#[cfg(feature = "fixes")]
pub(super) fn parse_fix_id(value: &str) -> Result<merman_analysis::FixId, String> {
    value
        .parse::<merman_analysis::FixId>()
        .map_err(|error| error.to_string())
}

#[cfg(feature = "analysis")]
pub(super) fn parse_lint_profile(value: &str) -> Result<AnalysisRuleProfile, String> {
    match value.to_ascii_lowercase().as_str() {
        "core" => Ok(AnalysisRuleProfile::Core),
        "recommended" => Ok(AnalysisRuleProfile::Recommended),
        "strict" => Ok(AnalysisRuleProfile::Strict),
        _ => Err("expected profile core, recommended, or strict".to_string()),
    }
}

#[cfg(feature = "analysis")]
pub(super) fn parse_lint_severity(value: &str) -> Result<DiagnosticSeverity, String> {
    match value.to_ascii_lowercase().as_str() {
        "error" => Ok(DiagnosticSeverity::Error),
        "warning" | "warn" => Ok(DiagnosticSeverity::Warning),
        "info" => Ok(DiagnosticSeverity::Info),
        "hint" => Ok(DiagnosticSeverity::Hint),
        _ => Err("expected severity error, warning, info, or hint".to_string()),
    }
}

#[cfg(any(feature = "png", feature = "jpeg"))]
pub(super) fn parse_positive_u32(value: &str) -> Result<u32, String> {
    let parsed = value
        .parse::<u32>()
        .map_err(|_| "expected a positive integer".to_string())?;
    if parsed == 0 {
        return Err("expected a positive integer".to_string());
    }
    Ok(parsed)
}

pub(super) fn parse_positive_u64(value: &str) -> Result<u64, String> {
    let parsed = value
        .parse::<u64>()
        .map_err(|_| "expected a positive integer".to_string())?;
    if parsed == 0 {
        return Err("expected a positive integer".to_string());
    }
    Ok(parsed)
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
pub(super) fn parse_positive_f32(value: &str) -> Result<f32, String> {
    let parsed = value
        .parse::<f32>()
        .map_err(|_| "expected a positive number".to_string())?;
    if !(parsed.is_finite() && parsed > 0.0) {
        return Err("expected a positive number".to_string());
    }
    Ok(parsed)
}

#[cfg(feature = "svg")]
pub(super) fn parse_positive_f64(value: &str) -> Result<f64, String> {
    let parsed = value
        .parse::<f64>()
        .map_err(|_| "expected a positive number".to_string())?;
    if !(parsed.is_finite() && parsed > 0.0) {
        return Err("expected a positive number".to_string());
    }
    Ok(parsed)
}

#[cfg(feature = "svg")]
pub(super) fn parse_mmdc_positive_integer(value: &str) -> Result<f64, String> {
    let value = value.trim_start();
    let (negative, digits) = match value.as_bytes().first() {
        Some(b'+') => (false, &value[1..]),
        Some(b'-') => (true, &value[1..]),
        _ => (false, value),
    };
    let digit_count = digits
        .as_bytes()
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if negative || digit_count == 0 {
        return Err("expected a positive integer".to_string());
    }
    let parsed = digits[..digit_count]
        .parse::<u64>()
        .map_err(|_| "expected a positive integer".to_string())?;
    if parsed == 0 {
        return Err("expected a positive integer".to_string());
    }
    Ok(parsed as f64)
}

pub(super) fn parse_civil_date(value: &str) -> Result<CivilDate, String> {
    CivilDate::from_str(value).map_err(|_| {
        "expected a canonical civil date such as YYYY-MM-DD or +10000-MM-DD".to_string()
    })
}

pub(super) fn parse_fixed_local_offset_minutes(value: &str) -> Result<i32, String> {
    let parsed = value
        .parse::<i32>()
        .map_err(|_| "expected a timezone offset in minutes".to_string())?;
    if UtcOffset::from_minutes(parsed).is_none() {
        return Err("expected a timezone offset in minutes between -1439 and 1439".to_string());
    }
    Ok(parsed)
}

pub(super) fn parse_fixed_unix_millis(value: &str) -> Result<i64, String> {
    let parsed = value
        .parse::<i64>()
        .map_err(|_| "expected an integer Unix timestamp in milliseconds".to_string())?;
    if !(-MAX_FIXED_UNIX_MILLIS..=MAX_FIXED_UNIX_MILLIS).contains(&parsed) {
        return Err(format!(
            "expected Unix milliseconds between -{MAX_FIXED_UNIX_MILLIS} and {MAX_FIXED_UNIX_MILLIS}"
        ));
    }
    Ok(parsed)
}
