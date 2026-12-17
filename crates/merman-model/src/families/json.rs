//! Canonical semantic model for the single logical `json` diagram family
//! (`json`, `json-beta`, `yaml`, and `yaml-beta`).

#[cfg(feature = "compat-json")]
pub mod compat;

use crate::resources::ModelComplexity;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Default layout direction for JSON/YAML diagrams (matches Mermaid 13).
pub const DEFAULT_JSON_DIRECTION: &str = "LR";

/// A single value in a JSON or YAML diagram document.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum JsonValue {
    Null,
    Bool {
        value: bool,
    },
    /// Exact authored numeric text (for example `1.0` or `1e3`).
    Number {
        text: String,
    },
    String {
        value: String,
        #[serde(default, skip_serializing_if = "is_false")]
        multiline: bool,
    },
    /// Preserves source key order and repeated keys.
    Object {
        members: Vec<JsonMember>,
    },
    Array {
        items: Vec<JsonValue>,
    },
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl Default for JsonValue {
    fn default() -> Self {
        Self::Null
    }
}

/// A single key/value entry inside a [`JsonValue::Object`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonMember {
    pub key: String,
    pub value: JsonValue,
}

impl Clone for JsonValue {
    fn clone(&self) -> Self {
        enum BuildFrame<'a> {
            Object {
                members: &'a [JsonMember],
                next: usize,
                out: Vec<JsonMember>,
            },
            Array {
                items: &'a [JsonValue],
                next: usize,
                out: Vec<JsonValue>,
            },
        }
        let mut stack: Vec<BuildFrame<'_>> = Vec::new();
        let mut current = self;
        loop {
            let mut produced = match current {
                JsonValue::Null => JsonValue::Null,
                JsonValue::Bool { value } => JsonValue::Bool { value: *value },
                JsonValue::Number { text } => JsonValue::Number { text: text.clone() },
                JsonValue::String { value, multiline } => JsonValue::String {
                    value: value.clone(),
                    multiline: *multiline,
                },
                JsonValue::Object { members } if members.is_empty() => JsonValue::Object {
                    members: Vec::new(),
                },
                JsonValue::Object { members } => {
                    let first = &members[0].value;
                    stack.push(BuildFrame::Object {
                        members,
                        next: 1,
                        out: Vec::with_capacity(members.len()),
                    });
                    current = first;
                    continue;
                }
                JsonValue::Array { items } if items.is_empty() => {
                    JsonValue::Array { items: Vec::new() }
                }
                JsonValue::Array { items } => {
                    let first = &items[0];
                    stack.push(BuildFrame::Array {
                        items,
                        next: 1,
                        out: Vec::with_capacity(items.len()),
                    });
                    current = first;
                    continue;
                }
            };
            loop {
                match stack.last_mut() {
                    None => return produced,
                    Some(BuildFrame::Object { members, next, out }) => {
                        let key = members[*next - 1].key.clone();
                        out.push(JsonMember {
                            key,
                            value: produced,
                        });
                        if let Some(member) = members.get(*next) {
                            *next += 1;
                            current = &member.value;
                            break;
                        }
                        produced = match stack.pop() {
                            Some(BuildFrame::Object { out, .. }) => {
                                JsonValue::Object { members: out }
                            }
                            _ => unreachable!(),
                        };
                    }
                    Some(BuildFrame::Array { items, next, out }) => {
                        out.push(produced);
                        if let Some(item) = items.get(*next) {
                            *next += 1;
                            current = item;
                            break;
                        }
                        produced = match stack.pop() {
                            Some(BuildFrame::Array { out, .. }) => JsonValue::Array { items: out },
                            _ => unreachable!(),
                        };
                    }
                }
            }
        }
    }
}

impl Drop for JsonValue {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            JsonValue::Object { members } => {
                stack.extend(std::mem::take(members).into_iter().map(|m| m.value));
            }
            JsonValue::Array { items } => {
                stack.extend(std::mem::take(items));
            }
            _ => return,
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                JsonValue::Object { members } => {
                    stack.extend(std::mem::take(members).into_iter().map(|m| m.value));
                }
                JsonValue::Array { items } => {
                    stack.extend(std::mem::take(items));
                }
                _ => {}
            }
        }
    }
}

/// Formats a child object member path segment from a parent path (`$` root -> `key`, else `parent.key`).
pub fn child_key_path(parent: &str, key: &str) -> String {
    let bare = is_bare_path_ident(key);
    if parent == "$" {
        if bare {
            key.to_owned()
        } else {
            format!("$[\"{}\"]", escape_path_key(key))
        }
    } else if bare {
        format!("{parent}.{key}")
    } else {
        format!("{parent}[\"{}\"]", escape_path_key(key))
    }
}

/// Formats a child array element path segment (`$` -> `$[0]`, else `parent[0]`).
pub fn child_index_path(parent: &str, index: usize) -> String {
    format!("{parent}[{index}]")
}

/// Assigns a deterministic AST id for a base path (appending `@n` for repeated keys in an object).
pub fn assign_ast_id(seen: &mut HashMap<String, usize>, base_path: &str) -> String {
    let count = seen.entry(base_path.to_owned()).or_insert(0);
    *count += 1;
    if *count == 1 {
        base_path.to_owned()
    } else {
        format!("{base_path}@{count}")
    }
}

fn is_bare_path_ident(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn escape_path_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for ch in key.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

/// `classDef name styles` declaration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonClassDef {
    pub name: String,
    #[serde(default)]
    pub styles: Vec<String>,
}

/// `class` and/or `style` attachment targeting a resolved value path / AST id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonStyled {
    pub ast: String,
    #[serde(default)]
    pub classes: Vec<String>,
    #[serde(default)]
    pub styles: Vec<String>,
}

/// Canonical model for a parsed `json`, `json-beta`, `yaml`, or `yaml-beta` diagram.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonDiagramModel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default = "default_direction")]
    pub direction: String,
    #[serde(default, rename = "classDefs")]
    pub class_defs: Vec<JsonClassDef>,
    #[serde(default)]
    pub styled: Vec<JsonStyled>,
    #[serde(default)]
    pub folded: Vec<String>,
    #[serde(default)]
    pub expanded: Vec<String>,
    #[serde(default, rename = "accTitle", skip_serializing_if = "Option::is_none")]
    pub acc_title: Option<String>,
    #[serde(default, rename = "accDescr", skip_serializing_if = "Option::is_none")]
    pub acc_descr: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

fn default_direction() -> String {
    DEFAULT_JSON_DIRECTION.to_owned()
}

impl Default for JsonDiagramModel {
    fn default() -> Self {
        Self {
            root: None,
            title: None,
            direction: default_direction(),
            class_defs: Vec::new(),
            styled: Vec::new(),
            folded: Vec::new(),
            expanded: Vec::new(),
            acc_title: None,
            acc_descr: None,
            warnings: Vec::new(),
        }
    }
}

impl JsonDiagramModel {
    /// Iteratively computes complexity without recursing on arbitrary nesting depth.
    pub fn model_complexity(&self) -> ModelComplexity {
        let mut items = 1usize;
        let mut text_bytes = self.direction.len();
        let mut nesting_depth = 1usize;
        for opt in [&self.title, &self.acc_title, &self.acc_descr] {
            if let Some(text) = opt {
                items = items.saturating_add(1);
                text_bytes = text_bytes.saturating_add(text.len());
            }
        }
        for def in &self.class_defs {
            items = items.saturating_add(1 + def.styles.len());
            text_bytes = text_bytes
                .saturating_add(def.name.len())
                .saturating_add(def.styles.iter().map(String::len).sum::<usize>());
        }
        for styled in &self.styled {
            items = items.saturating_add(1 + styled.classes.len() + styled.styles.len());
            text_bytes = text_bytes
                .saturating_add(styled.ast.len())
                .saturating_add(styled.classes.iter().map(String::len).sum::<usize>())
                .saturating_add(styled.styles.iter().map(String::len).sum::<usize>());
        }
        for list in [&self.folded, &self.expanded, &self.warnings] {
            items = items.saturating_add(list.len());
            text_bytes = text_bytes.saturating_add(list.iter().map(String::len).sum::<usize>());
        }
        if let Some(root) = &self.root {
            let mut stack = vec![(root, 1usize)];
            while let Some((value, depth)) = stack.pop() {
                items = items.saturating_add(1);
                nesting_depth = nesting_depth.max(depth);
                match value {
                    JsonValue::Null | JsonValue::Bool { .. } => {}
                    JsonValue::Number { text } => {
                        text_bytes = text_bytes.saturating_add(text.len());
                    }
                    JsonValue::String { value, .. } => {
                        text_bytes = text_bytes.saturating_add(value.len());
                    }
                    JsonValue::Object { members } => {
                        for member in members {
                            text_bytes = text_bytes.saturating_add(member.key.len());
                            stack.push((&member.value, depth.saturating_add(1)));
                        }
                    }
                    JsonValue::Array { items: children } => {
                        for child in children {
                            stack.push((child, depth.saturating_add(1)));
                        }
                    }
                }
            }
        }
        ModelComplexity::new(items, text_bytes, nesting_depth)
    }
}
