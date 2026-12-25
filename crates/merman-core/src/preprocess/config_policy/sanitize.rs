//! Admission checks for values authored through Mermaid directives and frontmatter.

use crate::generated::ConfigSchemaNode;
use crate::{CompatibilityPolicy, OperationControl, OperationControlResult};
use merman_model::family::FAMILY_CATALOG;
use merman_model::text::is_ecmascript_whitespace;
use serde_json::{Map, Value};

#[derive(Clone, Copy)]
enum SourceConfigLocation<'a> {
    #[cfg_attr(not(feature = "source-config"), allow(dead_code))]
    Root,
    Section(&'a str),
    Nested,
}

#[derive(Clone, Copy)]
enum SchemaState<'a> {
    Known(&'a ConfigSchemaNode),
    ThemeVariables,
    ExtensionSection,
}

#[derive(Clone, Copy)]
enum SourceConfigSyntax<'a> {
    Directive,
    #[cfg_attr(not(feature = "source-config"), allow(dead_code))]
    Frontmatter(&'a dyn Fn(&str) -> bool),
}

#[derive(Clone, Copy)]
enum SourceDictionaryKind {
    NodeColors,
    IconReferences,
}

#[cfg(all(test, feature = "source-config"))]
pub(in crate::preprocess) fn sanitize_directive(value: &mut Value) {
    let control = OperationControl::new();
    sanitize_directive_controlled(value, CompatibilityPolicy::Mermaid12, &control)
        .expect("a private parse control cannot be cancelled");
}

#[cfg(feature = "source-config")]
pub(in crate::preprocess) fn sanitize_directive_controlled(
    value: &mut Value,
    policy: CompatibilityPolicy,
    control: &OperationControl,
) -> OperationControlResult<()> {
    sanitize_source_shape(
        value,
        SourceConfigLocation::Root,
        SchemaState::Known(crate::generated::default_config_schema()),
        SourceConfigSyntax::Directive,
        policy,
        control,
    )
}

#[cfg(feature = "source-config")]
pub(super) fn sanitize_frontmatter_config_controlled(
    config: &mut Value,
    admits_extension: &dyn Fn(&str) -> bool,
    policy: CompatibilityPolicy,
    control: &OperationControl,
) -> OperationControlResult<()> {
    if !config.is_object() {
        return Ok(());
    }
    sanitize_source_shape(
        config,
        SourceConfigLocation::Root,
        SchemaState::Known(crate::generated::default_config_schema()),
        SourceConfigSyntax::Frontmatter(admits_extension),
        policy,
        control,
    )
}

pub(in crate::preprocess) fn sanitize_grid_config_controlled(
    config: &mut Value,
    control: &OperationControl,
) -> OperationControlResult<()> {
    let Some(config_object) = config.as_object_mut() else {
        return Ok(());
    };
    let grid_schema = crate::generated::default_config_schema()
        .child("grid")
        .expect("generated config schema includes grid");
    match config_object.get_mut("grid") {
        Some(Value::Null) => {
            config_object.remove("grid");
        }
        Some(grid) => sanitize_source_shape(
            grid,
            SourceConfigLocation::Section("grid"),
            SchemaState::Known(grid_schema),
            SourceConfigSyntax::Directive,
            CompatibilityPolicy::Mermaid12,
            control,
        )?,
        None => {}
    }
    Ok(())
}

fn sanitize_source_shape(
    value: &mut Value,
    location: SourceConfigLocation<'_>,
    schema: SchemaState<'_>,
    syntax: SourceConfigSyntax<'_>,
    policy: CompatibilityPolicy,
    control: &OperationControl,
) -> OperationControlResult<()> {
    control.checkpoint()?;
    let directive = matches!(syntax, SourceConfigSyntax::Directive);
    let mut stack = vec![(value, location, schema, true, false)];
    let mut visited = 0usize;

    while let Some((current, location, schema, literal_path, in_presentation)) = stack.pop() {
        if visited.is_multiple_of(64) {
            control.checkpoint()?;
        }
        visited = visited.saturating_add(1);

        match current {
            Value::Object(map) => {
                retain_config_keys(map, control, |key, value| {
                    !(directive && value.is_null())
                        && if policy.is_mermaid_13()
                            && matches!(location, SourceConfigLocation::Root)
                            && let Some(admits) =
                                crate::config::compatibility::admits_root_overlay(key, value)
                        {
                            admits
                        } else if policy.is_mermaid_13()
                            && let SourceConfigLocation::Section(section) = location
                            && let Some(admits) =
                                crate::config::compatibility::admits_section_overlay(
                                    section, key, value,
                                )
                        {
                            admits
                        } else {
                            admits_config_key(syntax, location, schema, key)
                        }
                })?;
                for (key, child) in map.iter_mut().rev() {
                    // Defer frontmatter Grid until source merging and ordered coordinate
                    // validation. A direct placement dictionary always belongs to Grid.
                    if literal_path {
                        match (location, key.as_str()) {
                            (SourceConfigLocation::Root, "grid") if !directive => continue,
                            (SourceConfigLocation::Section("grid"), "placements") => continue,
                            _ => {}
                        }
                    }
                    if let Some(kind) = source_dictionary_kind(location, key)
                        && (child.is_object() || child.is_array())
                    {
                        sanitize_source_dictionary(child, kind, directive, control)?;
                        continue;
                    }

                    let check_unbalanced_css = !in_presentation
                        && ((key.contains("themeCSS"))
                            || (directive
                                && (key.contains("fontFamily") || key.contains("altFontFamily"))));
                    if check_unbalanced_css
                        && let Value::String(css) = child
                        && !css_braces_are_balanced(css)
                    {
                        *css = merman_model::config::UNBALANCED_CSS_SENTINEL.to_owned();
                    }
                    let in_presentation =
                        in_presentation || crate::config::is_presentation_field(key);
                    let child_schema = match (location, key.as_str(), schema) {
                        (SourceConfigLocation::Root, "themeVariables", _) if !directive => {
                            SchemaState::ThemeVariables
                        }
                        (_, _, SchemaState::Known(node)) => node
                            .child(key)
                            .map_or(SchemaState::ExtensionSection, SchemaState::Known),
                        (
                            _,
                            _,
                            state @ (SchemaState::ThemeVariables | SchemaState::ExtensionSection),
                        ) => state,
                    };
                    let child_location = match location {
                        SourceConfigLocation::Root => SourceConfigLocation::Section(key),
                        _ => SourceConfigLocation::Nested,
                    };
                    stack.push((
                        child,
                        child_location,
                        child_schema,
                        literal_path,
                        in_presentation,
                    ));
                }
            }
            Value::Array(items) => stack.extend(
                items
                    .iter_mut()
                    .rev()
                    .map(|child| (child, location, schema, false, in_presentation)),
            ),
            _ => {}
        }
    }
    control.checkpoint()
}

fn retain_config_keys(
    map: &mut Map<String, Value>,
    control: &OperationControl,
    mut admits: impl FnMut(&str, &Value) -> bool,
) -> OperationControlResult<()> {
    let mut rejected = Vec::new();
    for (index, (key, value)) in map.iter().enumerate() {
        if index != 0 && index.is_multiple_of(64) {
            control.checkpoint()?;
        }
        if !admits(key, value) {
            rejected.push(key.clone());
        }
    }
    for key in rejected {
        if let Some(old) = map.remove(&key) {
            crate::json_value::drop_value_nonrecursive(old);
        }
    }
    Ok(())
}

fn admits_config_key(
    syntax: SourceConfigSyntax<'_>,
    location: SourceConfigLocation<'_>,
    schema: SchemaState<'_>,
    key: &str,
) -> bool {
    if key == "secure"
        || key == "dompurifyConfig"
        || is_reserved_object_key(key)
        || is_suspicious_directive_key(key)
        || is_misplaced_host_key(location, key)
    {
        return false;
    }
    match schema {
        SchemaState::Known(node) => match (syntax, location) {
            (SourceConfigSyntax::Frontmatter(admits_extension), SourceConfigLocation::Root) => {
                node.child(key).is_some() || is_builtin_section(key) || admits_extension(key)
            }
            _ => node.child(key).is_some(),
        },
        SchemaState::ThemeVariables | SchemaState::ExtensionSection => true,
    }
}

fn is_builtin_section(key: &str) -> bool {
    FAMILY_CATALOG.iter().any(|family| match family.config {
        Some(config) => config.namespace == key,
        // Appearance selection uses the diagram type for families without a namespace.
        None => family
            .variants
            .iter()
            .any(|variant| variant.metadata.is_some() && variant.id == key),
    })
}

fn is_misplaced_host_key(location: SourceConfigLocation<'_>, key: &str) -> bool {
    !matches!(location, SourceConfigLocation::Root)
        && matches!(
            key,
            "themeCSS"
                | "securityLevel"
                | "startOnLoad"
                | "maxTextSize"
                | "suppressErrorRendering"
                | "maxEdges"
                | "dompurifyConfig"
        )
}

fn is_reserved_object_key(key: &str) -> bool {
    matches!(key, "__proto__" | "prototype" | "constructor")
}

fn is_suspicious_directive_key(key: &str) -> bool {
    key.starts_with("__") || key.contains("proto") || key.contains("constr")
}

fn css_braces_are_balanced(css: &str) -> bool {
    let mut depth = 0usize;
    for ch in css.chars() {
        match ch {
            '{' => depth += 1,
            '}' => {
                let Some(next) = depth.checked_sub(1) else {
                    return false;
                };
                depth = next;
            }
            _ => {}
        }
    }
    depth == 0
}

fn source_dictionary_kind(
    location: SourceConfigLocation<'_>,
    key: &str,
) -> Option<SourceDictionaryKind> {
    // Source: Mermaid 11.16 `sanitizeDirective.ts` DICTIONARY_CONFIG_PATTERNS.
    match (location, key) {
        (SourceConfigLocation::Section("sankey"), "nodeColors") => {
            Some(SourceDictionaryKind::NodeColors)
        }
        (SourceConfigLocation::Section("treeView"), "filenameIcons" | "extensionIcons") => {
            Some(SourceDictionaryKind::IconReferences)
        }
        _ => None,
    }
}

fn sanitize_source_dictionary(
    value: &mut Value,
    kind: SourceDictionaryKind,
    directive: bool,
    control: &OperationControl,
) -> OperationControlResult<()> {
    let is_valid_value = |value: &Value| {
        value.as_str().is_some_and(|value| match kind {
            SourceDictionaryKind::NodeColors => !directive || is_valid_node_color(value),
            SourceDictionaryKind::IconReferences => is_valid_icon_reference(value),
        })
    };

    match value {
        Value::Object(map) => retain_config_keys(map, control, |key, value| {
            !is_reserved_object_key(key)
                && !(directive && is_suspicious_directive_key(key))
                && is_valid_value(value)
        })?,
        Value::Array(values) => {
            for (index, value) in values.iter_mut().enumerate() {
                if index.is_multiple_of(64) {
                    control.checkpoint()?;
                }
                if !is_valid_value(value) {
                    crate::config::replace_value_nonrecursive(value, Value::Null);
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn is_valid_icon_reference(value: &str) -> bool {
    let mut segments = value.split(':');
    let Some(first) = segments.next() else {
        return false;
    };
    let second = segments.next();

    is_valid_icon_reference_segment(first)
        && second.is_none_or(is_valid_icon_reference_segment)
        && segments.next().is_none()
}

fn is_valid_icon_reference_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn is_valid_node_color(value: &str) -> bool {
    if let Some(hex) = value.strip_prefix('#') {
        return (3..=8).contains(&hex.len()) && hex.bytes().all(|byte| byte.is_ascii_hexdigit());
    }

    if is_valid_node_color_function(value, "rgb(") || is_valid_node_color_function(value, "hsl(") {
        return true;
    }

    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_alphabetic())
}

fn is_valid_node_color_function(value: &str, prefix: &str) -> bool {
    let Some(actual_prefix) = value.get(..prefix.len()) else {
        return false;
    };
    if !actual_prefix.eq_ignore_ascii_case(prefix) || !value.ends_with(')') {
        return false;
    }

    let inner = &value[prefix.len()..value.len() - 1];
    !inner.is_empty()
        && inner.chars().all(|ch| {
            ch.is_ascii_digit() || is_ecmascript_whitespace(ch) || matches!(ch, '%' | ',' | '.')
        })
}
