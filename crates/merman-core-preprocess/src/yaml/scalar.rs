use granit_parser::{ScalarStyle, Tag};
use serde_json::{Number, Value};

use super::charge_yaml_arena;

#[derive(Clone, Copy, Debug)]
pub(super) enum YamlNonfiniteNumber {
    NaN,
    Infinity,
    NegativeInfinity,
}

impl YamlNonfiniteNumber {
    pub(super) fn as_f64(self) -> f64 {
        match self {
            Self::NaN => f64::NAN,
            Self::Infinity => f64::INFINITY,
            Self::NegativeInfinity => f64::NEG_INFINITY,
        }
    }
}

pub(super) fn yaml_nonfinite_number(raw: &str) -> Option<YamlNonfiniteNumber> {
    // Mermaid's js-yaml JSON schema resolves these exact spellings.
    match raw {
        ".nan" | ".NaN" | ".NAN" => Some(YamlNonfiniteNumber::NaN),
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => {
            Some(YamlNonfiniteNumber::Infinity)
        }
        "-.inf" | "-.Inf" | "-.INF" => Some(YamlNonfiniteNumber::NegativeInfinity),
        _ => None,
    }
}

pub(super) fn yaml_string_value(raw: &str, remaining: &mut usize) -> Result<Value, String> {
    charge_yaml_arena(remaining, raw.len())?;
    Ok(Value::String(raw.to_owned()))
}

pub(super) fn scalar_to_value(
    raw: &str,
    style: ScalarStyle,
    tag: Option<&Tag>,
    remaining: &mut usize,
) -> Result<Value, String> {
    if let Some(tag) = tag {
        if let Some(core_suffix) = tag.core_suffix() {
            return scalar_to_tagged_value(raw, core_suffix, remaining);
        }
        if tag.parts() == ("", "!") {
            return yaml_string_value(raw, remaining);
        }
    }

    if !matches!(style, ScalarStyle::Plain { .. }) {
        return yaml_string_value(raw, remaining);
    }

    if is_yaml_null(raw) {
        return Ok(Value::Null);
    }
    if let Some(value) = parse_yaml_bool(raw) {
        return Ok(Value::Bool(value));
    }
    if let Some(number) = parse_yaml_int(raw) {
        return Ok(Value::Number(number));
    }
    if let Some(number) = parse_yaml_float(raw) {
        return Ok(Value::Number(number));
    }

    yaml_string_value(raw, remaining)
}

fn scalar_to_tagged_value(
    raw: &str,
    core_suffix: &str,
    remaining: &mut usize,
) -> Result<Value, String> {
    match core_suffix {
        "null" if is_yaml_null(raw) || raw.is_empty() => Ok(Value::Null),
        "bool" => parse_yaml_bool(raw)
            .map(Value::Bool)
            .ok_or_else(|| format!("invalid YAML bool scalar: {raw:?}")),
        "int" => parse_yaml_int(raw)
            .map(Value::Number)
            .ok_or_else(|| format!("invalid YAML integer scalar: {raw:?}")),
        "float" if yaml_nonfinite_number(raw).is_some() => Ok(Value::Null),
        "float" => parse_yaml_float(raw)
            .map(Value::Number)
            .ok_or_else(|| format!("invalid YAML float scalar: {raw:?}")),
        _ => yaml_string_value(raw, remaining),
    }
}

fn is_yaml_null(raw: &str) -> bool {
    matches!(raw, "" | "~" | "null" | "Null" | "NULL")
}

fn parse_yaml_bool(raw: &str) -> Option<bool> {
    match raw {
        "true" | "True" | "TRUE" => Some(true),
        "false" | "False" | "FALSE" => Some(false),
        _ => None,
    }
}

fn parse_yaml_int(raw: &str) -> Option<Number> {
    let (negative, body) = match raw.as_bytes().first()? {
        b'-' => (true, &raw[1..]),
        b'+' => (false, &raw[1..]),
        _ => (false, raw),
    };
    if body.is_empty() {
        return None;
    }

    if body == "0" {
        return Some(Number::from(0));
    }

    if let Some(digits) = body.strip_prefix("0b") {
        return parse_nondecimal_int(digits, 2, negative);
    }
    if let Some(digits) = body.strip_prefix("0o") {
        return parse_nondecimal_int(digits, 8, negative);
    }
    if let Some(digits) = body.strip_prefix("0x") {
        return parse_nondecimal_int(digits, 16, negative);
    }

    if !body.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    parse_decimal_int(body, negative)
}

fn parse_yaml_float(raw: &str) -> Option<Number> {
    let body = raw.strip_prefix(['-', '+']).unwrap_or(raw);
    match body.as_bytes().first()? {
        b'0'..=b'9' => {}
        b'.' if body.len() == raw.len() => {}
        _ => return None,
    }

    Number::from_f64(raw.parse().ok()?)
}

fn parse_decimal_int(body: &str, negative: bool) -> Option<Number> {
    let unsigned = body.parse::<u128>().ok()?;
    if negative {
        let signed = i128::try_from(unsigned).ok()?.checked_neg()?;
        if let Ok(value) = i64::try_from(signed) {
            Some(Number::from(value))
        } else {
            Number::from_f64(signed as f64)
        }
    } else if let Ok(value) = u64::try_from(unsigned) {
        Some(Number::from(value))
    } else {
        Number::from_f64(unsigned as f64)
    }
}

fn parse_nondecimal_int(digits: &str, radix: u32, negative: bool) -> Option<Number> {
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_digit(radix)) {
        return None;
    }
    let unsigned = u128::from_str_radix(digits, radix).ok()?;
    if negative {
        let signed = i128::try_from(unsigned).ok()?.checked_neg()?;
        if let Ok(value) = i64::try_from(signed) {
            Some(Number::from(value))
        } else {
            Number::from_f64(signed as f64)
        }
    } else if let Ok(value) = u64::try_from(unsigned) {
        Some(Number::from(value))
    } else {
        Number::from_f64(unsigned as f64)
    }
}
