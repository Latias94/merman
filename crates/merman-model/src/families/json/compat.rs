//! Compatibility JSON projection for the `json` diagram family.

use super::{JsonDiagramModel, JsonValue, assign_ast_id, child_index_path, child_key_path};
use crate::json::ManagedJson;
use crate::presentation::compat::{CompatJsonMetadata, CompatProjectionError};
use crate::{OperationControl, OperationControlResult};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

pub fn project_controlled(
    model: &JsonDiagramModel,
    meta: &CompatJsonMetadata<'_>,
    control: &OperationControl,
) -> OperationControlResult<Result<Value, CompatProjectionError>> {
    control.checkpoint()?;
    let mut out = Map::new();
    out.insert(
        "type".to_owned(),
        Value::String(meta.diagram_type.to_owned()),
    );
    out.insert("title".to_owned(), json!(&model.title));
    out.insert("direction".to_owned(), json!(&model.direction));
    out.insert("accTitle".to_owned(), json!(&model.acc_title));
    out.insert("accDescr".to_owned(), json!(&model.acc_descr));
    out.insert("classDefs".to_owned(), json!(&model.class_defs));
    out.insert("styled".to_owned(), json!(&model.styled));
    out.insert("folded".to_owned(), json!(&model.folded));
    out.insert("expanded".to_owned(), json!(&model.expanded));
    if let Some(root) = &model.root {
        let mut remaining_bytes = MAX_COMPAT_JSON_BYTES;
        match project_value_controlled(root, &mut remaining_bytes, control)? {
            Ok(projected) => {
                out.insert("root".to_owned(), projected.into_unmanaged_value());
            }
            Err(err) => return Ok(Err(err)),
        }
    } else {
        out.insert("root".to_owned(), Value::Null);
    }
    let managed = ManagedJson::from_value(Value::Object(out));
    control.checkpoint()?;
    Ok(Ok(managed.into_unmanaged_value()))
}

const MAX_COMPAT_JSON_BYTES: usize = 16 * 1024 * 1024;

fn charge_compat(remaining: &mut usize, bytes: usize) -> Result<(), CompatProjectionError> {
    if *remaining < bytes {
        *remaining = 0;
        return Err(CompatProjectionError::invalid_model(
            "json",
            "compatibility JSON projection exceeded byte budget",
        ));
    }
    *remaining -= bytes;
    Ok(())
}

fn project_value_controlled(
    root: &JsonValue,
    remaining: &mut usize,
    control: &OperationControl,
) -> OperationControlResult<Result<ManagedJson, CompatProjectionError>> {
    let mut seen = HashMap::new();
    enum Frame<'a> {
        Object {
            path: String,
            ast: String,
            members: &'a [super::JsonMember],
            next: usize,
            out: Vec<ManagedJson>,
        },
        Array {
            path: String,
            ast: String,
            items: &'a [JsonValue],
            next: usize,
            out: Vec<ManagedJson>,
        },
    }
    let mut stack: Vec<Frame<'_>> = Vec::new();
    let mut cur_val = root;
    let mut cur_path = "$".to_owned();
    let mut cur_ast = assign_ast_id(&mut seen, "$");
    loop {
        control.checkpoint()?;
        if let Err(err) = charge_compat(
            remaining,
            cur_path
                .len()
                .saturating_add(cur_ast.len())
                .saturating_add(64),
        ) {
            return Ok(Err(err));
        }
        let mut produced = match cur_val {
            JsonValue::Null => make_node("null", cur_path, cur_ast, |m| {
                m.insert("value".to_owned(), Value::Null);
            }),
            JsonValue::Bool { value } => make_node("boolean", cur_path, cur_ast, |m| {
                m.insert("value".to_owned(), Value::Bool(*value));
            }),
            JsonValue::Number { text } => make_node("number", cur_path, cur_ast, |m| {
                m.insert("text".to_owned(), Value::String(text.clone()));
            }),
            JsonValue::String { value, multiline } => make_node("string", cur_path, cur_ast, |m| {
                m.insert("value".to_owned(), Value::String(value.clone()));
                if *multiline {
                    m.insert("multiline".to_owned(), Value::Bool(true));
                }
            }),
            JsonValue::Object { members } if members.is_empty() => {
                make_node("object", cur_path, cur_ast, |m| {
                    m.insert("members".to_owned(), Value::Array(Vec::new()));
                })
            }
            JsonValue::Object { members } => {
                let next_path = child_key_path(&cur_path, &members[0].key);
                let next_ast = assign_ast_id(&mut seen, &next_path);
                let first = &members[0].value;
                stack.push(Frame::Object {
                    path: cur_path,
                    ast: cur_ast,
                    members,
                    next: 1,
                    out: Vec::with_capacity(members.len()),
                });
                cur_val = first;
                cur_path = next_path;
                cur_ast = next_ast;
                continue;
            }
            JsonValue::Array { items } if items.is_empty() => {
                make_node("array", cur_path, cur_ast, |m| {
                    m.insert("items".to_owned(), Value::Array(Vec::new()));
                })
            }
            JsonValue::Array { items } => {
                let next_path = child_index_path(&cur_path, 0);
                let next_ast = assign_ast_id(&mut seen, &next_path);
                let first = &items[0];
                stack.push(Frame::Array {
                    path: cur_path,
                    ast: cur_ast,
                    items,
                    next: 1,
                    out: Vec::with_capacity(items.len()),
                });
                cur_val = first;
                cur_path = next_path;
                cur_ast = next_ast;
                continue;
            }
        };
        loop {
            control.checkpoint()?;
            match stack.last_mut() {
                None => return Ok(Ok(produced)),
                Some(Frame::Object {
                    path,
                    members,
                    next,
                    out,
                    ..
                }) => {
                    let key = members[*next - 1].key.clone();
                    let mut entry = Map::new();
                    entry.insert("key".to_owned(), Value::String(key));
                    entry.insert("value".to_owned(), produced.into_unmanaged_value());
                    out.push(ManagedJson::from_value(Value::Object(entry)));
                    if let Some(member) = members.get(*next) {
                        *next += 1;
                        cur_path = child_key_path(path, &member.key);
                        cur_ast = assign_ast_id(&mut seen, &cur_path);
                        cur_val = &member.value;
                        break;
                    }
                    produced = match stack.pop() {
                        Some(Frame::Object { path, ast, out, .. }) => {
                            make_node("object", path, ast, |m| {
                                m.insert(
                                    "members".to_owned(),
                                    Value::Array(
                                        out.into_iter()
                                            .map(ManagedJson::into_unmanaged_value)
                                            .collect(),
                                    ),
                                );
                            })
                        }
                        _ => unreachable!(),
                    };
                }
                Some(Frame::Array {
                    path,
                    items,
                    next,
                    out,
                    ..
                }) => {
                    out.push(produced);
                    if let Some(item) = items.get(*next) {
                        let idx = *next;
                        *next += 1;
                        cur_path = child_index_path(path, idx);
                        cur_ast = assign_ast_id(&mut seen, &cur_path);
                        cur_val = item;
                        break;
                    }
                    produced = match stack.pop() {
                        Some(Frame::Array { path, ast, out, .. }) => {
                            make_node("array", path, ast, |m| {
                                m.insert(
                                    "items".to_owned(),
                                    Value::Array(
                                        out.into_iter()
                                            .map(ManagedJson::into_unmanaged_value)
                                            .collect(),
                                    ),
                                );
                            })
                        }
                        _ => unreachable!(),
                    };
                }
            }
        }
    }
}

fn make_node(
    kind: &str,
    path: String,
    ast: String,
    fill: impl FnOnce(&mut Map<String, Value>),
) -> ManagedJson {
    let mut map = Map::new();
    map.insert("type".to_owned(), Value::String(kind.to_owned()));
    map.insert("path".to_owned(), Value::String(path));
    map.insert("ast".to_owned(), Value::String(ast));
    fill(&mut map);
    ManagedJson::from_value(Value::Object(map))
}
