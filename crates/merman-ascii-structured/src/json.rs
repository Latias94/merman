use crate::Result;
use crate::error::AsciiError;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::resource::{AsciiResourceLimitId, AsciiResourceLimitPhase, ResourceContext};
use crate::safe_text::{BudgetedTextDocument, BudgetedWrappedText, push_optional_document_field};
use crate::tree_outline::{TreeOutlineBuffers, TreeOutlineChars};
use merman_model::families::json::{
    JsonDiagramModel, JsonValue, assign_ast_id, child_index_path, child_key_path,
};
use merman_model::resources::ModelComplexity;
use std::collections::{HashMap, HashSet};

/// Iteratively measures complexity with resource checkpoints and depth bounds so deeply nested
/// direct `JsonDiagramModel` values never overflow the stack or bypass admission budgets.
pub fn complexity(
    model: &JsonDiagramModel,
    resources: &ResourceContext,
) -> Result<ModelComplexity> {
    let mut items = 1usize;
    let mut text_bytes = model.direction.len();
    let mut nesting_depth = 0usize;
    let check_progress = |items: usize, text_bytes: usize, depth: usize| -> Result<()> {
        resources.checkpoint()?;
        resources.check_nesting_depth(depth)?;
        resources.check(AsciiResourceLimitId::MaxOutputBytes, text_bytes)?;
        resources.check_usage(items, 0)
    };
    check_progress(items, text_bytes, nesting_depth)?;

    for text in [&model.title, &model.acc_title, &model.acc_descr]
        .into_iter()
        .flatten()
    {
        items = items.saturating_add(1);
        text_bytes = text_bytes.saturating_add(text.len());
        check_progress(items, text_bytes, nesting_depth)?;
    }
    for def in &model.class_defs {
        items = items.saturating_add(1).saturating_add(def.styles.len());
        text_bytes = text_bytes
            .saturating_add(def.name.len())
            .saturating_add(def.styles.iter().map(String::len).sum::<usize>());
        check_progress(items, text_bytes, nesting_depth)?;
    }
    for styled in &model.styled {
        items = items
            .saturating_add(1)
            .saturating_add(styled.classes.len())
            .saturating_add(styled.styles.len());
        text_bytes = text_bytes
            .saturating_add(styled.ast.len())
            .saturating_add(styled.classes.iter().map(String::len).sum::<usize>())
            .saturating_add(styled.styles.iter().map(String::len).sum::<usize>());
        check_progress(items, text_bytes, nesting_depth)?;
    }
    for list in [&model.folded, &model.expanded, &model.warnings] {
        items = items.saturating_add(list.len());
        text_bytes = text_bytes.saturating_add(list.iter().map(String::len).sum::<usize>());
        check_progress(items, text_bytes, nesting_depth)?;
    }

    if let Some(root) = &model.root {
        let mut stack = Vec::new();
        stack
            .try_reserve(1)
            .map_err(|_| layout_allocation_error())?;
        stack.push((root, 0usize));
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
                    let child_depth = depth.checked_add(1).ok_or_else(|| {
                        resources
                            .policy()
                            .overflow(AsciiResourceLimitId::MaxNestingDepth)
                    })?;
                    if !members.is_empty() {
                        resources.check_nesting_depth(child_depth)?;
                        stack
                            .try_reserve(members.len())
                            .map_err(|_| layout_allocation_error())?;
                    }
                    for member in members {
                        text_bytes = text_bytes.saturating_add(member.key.len());
                        stack.push((&member.value, child_depth));
                    }
                }
                JsonValue::Array { items: children } => {
                    let child_depth = depth.checked_add(1).ok_or_else(|| {
                        resources
                            .policy()
                            .overflow(AsciiResourceLimitId::MaxNestingDepth)
                    })?;
                    if !children.is_empty() {
                        resources.check_nesting_depth(child_depth)?;
                        stack
                            .try_reserve(children.len())
                            .map_err(|_| layout_allocation_error())?;
                    }
                    for child in children {
                        stack.push((child, child_depth));
                    }
                }
            }
            check_progress(items, text_bytes, nesting_depth)?;
        }
    }

    Ok(ModelComplexity::new(items, text_bytes, nesting_depth))
}

pub(super) fn render_json_diagram(
    model: &JsonDiagramModel,
    collapse_depth: Option<usize>,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let layout_resources = execution.new_resource_context(merman_model::OperationPhase::Layout);
    let mut document = BudgetedTextDocument::from_resources(layout_resources, options);
    let chars = TreeOutlineChars::from_options(options);

    let mut folded: HashSet<&str> = HashSet::new();
    if !model.folded.is_empty() {
        document
            .resources_mut()
            .charge_layout_work(model.folded.len())?;
        folded
            .try_reserve(model.folded.len())
            .map_err(|_| layout_allocation_error())?;
        for path in &model.folded {
            folded.insert(path.as_str());
        }
    }
    let mut expanded: HashSet<&str> = HashSet::new();
    if !model.expanded.is_empty() {
        document
            .resources_mut()
            .charge_layout_work(model.expanded.len())?;
        expanded
            .try_reserve(model.expanded.len())
            .map_err(|_| layout_allocation_error())?;
        for path in &model.expanded {
            expanded.insert(path.as_str());
        }
    }

    execution.rebind_resource_context(document.resources_mut(), merman_model::OperationPhase::Emit);
    push_optional_document_field(&mut document, "title", model.title.as_deref())?;
    push_optional_document_field(&mut document, "accTitle", model.acc_title.as_deref())?;
    push_optional_document_field(&mut document, "accDescr", model.acc_descr.as_deref())?;
    execution.checkpoint(merman_model::OperationPhase::Emit)?;

    let Some(root) = &model.root else {
        document.push_line("(empty)")?;
        return document.finish_with_execution(execution);
    };

    let mut outline = TreeOutlineBuffers::new();
    let mut stack = Vec::new();
    push_enter_frame(
        &mut stack,
        JsonEnterFrame {
            label: NodeLabel::Root,
            value: root,
            ast_id: "$".to_owned(),
            is_last: true,
            depth: 0,
        },
        document.resources_mut(),
    )?;

    while let Some(frame) = stack.pop() {
        match frame {
            JsonFrame::Exit(prev_prefix_len) => {
                outline.truncate_prefix(prev_prefix_len);
            }
            JsonFrame::Enter(frame) => {
                execution.checkpoint(merman_model::OperationPhase::Emit)?;
                let JsonEnterFrame {
                    label,
                    value,
                    ast_id,
                    is_last,
                    depth,
                } = frame;
                let has_children = match value {
                    JsonValue::Object { members } => !members.is_empty(),
                    JsonValue::Array { items } => !items.is_empty(),
                    _ => false,
                };
                let is_folded = has_children
                    && is_node_folded(ast_id.as_str(), depth, collapse_depth, &folded, &expanded);
                let branch = if matches!(label, NodeLabel::Root) {
                    None
                } else if is_last {
                    Some(chars.last_branch)
                } else {
                    Some(chars.branch)
                };
                outline.push_wrapped_line(branch, &mut document, options, |line, _| {
                    write_node_line(line, &label, value, is_folded)
                })?;

                if !has_children || is_folded {
                    continue;
                }

                let child_depth = depth.checked_add(1).ok_or_else(|| {
                    document
                        .resources_mut()
                        .policy()
                        .overflow(AsciiResourceLimitId::MaxNestingDepth)
                })?;
                document.resources_mut().check_nesting_depth(child_depth)?;

                if !matches!(label, NodeLabel::Root) {
                    let prev_prefix_len = outline.prefix_len();
                    outline.push_segment(
                        if is_last {
                            chars.child_empty
                        } else {
                            chars.child_continue
                        },
                        document.resources_mut(),
                    )?;
                    push_exit_frame(&mut stack, prev_prefix_len, document.resources_mut())?;
                }

                match value {
                    JsonValue::Object { members } => {
                        let mut seen: HashMap<String, usize> = HashMap::new();
                        let mut child_ids = Vec::new();
                        child_ids
                            .try_reserve(members.len())
                            .map_err(|_| layout_allocation_error())?;
                        for member in members {
                            let base = child_key_path(&ast_id, &member.key);
                            child_ids.push(assign_ast_id(&mut seen, &base));
                        }
                        for (index, (member, child_ast)) in
                            members.iter().zip(child_ids).enumerate().rev()
                        {
                            execution.checkpoint(merman_model::OperationPhase::Emit)?;
                            push_enter_frame(
                                &mut stack,
                                JsonEnterFrame {
                                    label: NodeLabel::Key(&member.key),
                                    value: &member.value,
                                    ast_id: child_ast,
                                    is_last: index + 1 == members.len(),
                                    depth: child_depth,
                                },
                                document.resources_mut(),
                            )?;
                        }
                    }
                    JsonValue::Array { items } => {
                        for (index, item) in items.iter().enumerate().rev() {
                            execution.checkpoint(merman_model::OperationPhase::Emit)?;
                            push_enter_frame(
                                &mut stack,
                                JsonEnterFrame {
                                    label: NodeLabel::Index(index),
                                    value: item,
                                    ast_id: child_index_path(&ast_id, index),
                                    is_last: index + 1 == items.len(),
                                    depth: child_depth,
                                },
                                document.resources_mut(),
                            )?;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    document.finish_with_execution(execution)
}

fn is_node_folded(
    ast_id: &str,
    depth: usize,
    collapse_depth: Option<usize>,
    folded: &HashSet<&str>,
    expanded: &HashSet<&str>,
) -> bool {
    if folded.contains(ast_id) {
        true
    } else if expanded.contains(ast_id) {
        false
    } else {
        collapse_depth.is_some_and(|limit| depth >= limit)
    }
}

enum NodeLabel<'a> {
    Root,
    Key(&'a str),
    Index(usize),
}

enum JsonFrame<'a> {
    Enter(JsonEnterFrame<'a>),
    Exit(usize),
}

struct JsonEnterFrame<'a> {
    label: NodeLabel<'a>,
    value: &'a JsonValue,
    ast_id: String,
    is_last: bool,
    depth: usize,
}

fn push_enter_frame<'a>(
    stack: &mut Vec<JsonFrame<'a>>,
    frame: JsonEnterFrame<'a>,
    resources: &mut ResourceContext,
) -> Result<()> {
    resources.check_nesting_depth(frame.depth)?;
    resources.charge_layout_work(1)?;
    stack
        .try_reserve(1)
        .map_err(|_| layout_allocation_error())?;
    stack.push(JsonFrame::Enter(frame));
    Ok(())
}

fn push_exit_frame<'a>(
    stack: &mut Vec<JsonFrame<'a>>,
    prev_prefix_len: usize,
    resources: &mut ResourceContext,
) -> Result<()> {
    resources.charge_layout_work(1)?;
    stack
        .try_reserve(1)
        .map_err(|_| layout_allocation_error())?;
    stack.push(JsonFrame::Exit(prev_prefix_len));
    Ok(())
}

fn layout_allocation_error() -> AsciiError {
    AsciiError::AllocationFailed {
        phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
    }
}

fn is_plain_numeric_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'-' | b'+' | b'.' | b'e' | b'E'))
}

fn write_node_line(
    line: &mut BudgetedWrappedText<'_>,
    label: &NodeLabel<'_>,
    value: &JsonValue,
    is_folded: bool,
) -> Result<()> {
    let is_container = matches!(value, JsonValue::Object { .. } | JsonValue::Array { .. });
    match label {
        NodeLabel::Root => {
            line.push_str(if is_container { "$ " } else { "$: " })?;
        }
        NodeLabel::Key(key) => {
            line.push_quoted_text(key)?;
            line.push_str(": ")?;
        }
        NodeLabel::Index(index) => {
            line.write_fmt(format_args!("[{index}]: "))?;
        }
    }

    match value {
        JsonValue::Null => line.push_str("null"),
        JsonValue::Bool { value } => line.push_str(if *value { "true" } else { "false" }),
        JsonValue::Number { text } => {
            if is_plain_numeric_token(text) {
                line.push_str(text)
            } else {
                line.push_quoted_text(text)
            }
        }
        JsonValue::String { value, multiline } => {
            line.push_quoted_text(value)?;
            if *multiline {
                line.push_str(" [multiline]")?;
            }
            Ok(())
        }
        JsonValue::Object { members } => {
            if members.is_empty() {
                line.push_str("{}")
            } else {
                let unit = if members.len() == 1 { "key" } else { "keys" };
                if is_folded {
                    line.write_fmt(format_args!("{{{} {unit}, collapsed}}", members.len()))
                } else {
                    line.write_fmt(format_args!("{{{} {unit}}}", members.len()))
                }
            }
        }
        JsonValue::Array { items } => {
            if items.is_empty() {
                line.push_str("[]")
            } else {
                let unit = if items.len() == 1 { "item" } else { "items" };
                if is_folded {
                    line.write_fmt(format_args!("[{} {unit}, collapsed]", items.len()))
                } else {
                    line.write_fmt(format_args!("[{} {unit}]", items.len()))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::{AsciiResourceLimitId, AsciiResourcePolicy};
    use merman_model::OperationControl;
    use merman_model::families::json::JsonMember;
    use merman_model::resources::ResourceProfile;

    fn sample_model() -> JsonDiagramModel {
        JsonDiagramModel {
            title: Some("Config".to_owned()),
            root: Some(JsonValue::Object {
                members: vec![
                    JsonMember {
                        key: "name".to_owned(),
                        value: JsonValue::String {
                            value: "merman".to_owned(),
                            multiline: false,
                        },
                    },
                    JsonMember {
                        key: "version".to_owned(),
                        value: JsonValue::Number {
                            text: "13.0".to_owned(),
                        },
                    },
                    JsonMember {
                        key: "version".to_owned(),
                        value: JsonValue::Number {
                            text: "1e3".to_owned(),
                        },
                    },
                    JsonMember {
                        key: "tags".to_owned(),
                        value: JsonValue::Array {
                            items: vec![
                                JsonValue::String {
                                    value: "rust".to_owned(),
                                    multiline: false,
                                },
                                JsonValue::Bool { value: true },
                                JsonValue::Null,
                            ],
                        },
                    },
                ],
            }),
            ..Default::default()
        }
    }

    #[test]
    fn json_renders_ascii_and_unicode_outlines_preserving_numbers_and_duplicate_keys() {
        let model = sample_model();
        let control = OperationControl::new();
        let resources = AsciiResourcePolicy::default();

        let ascii = render_json_diagram(
            &model,
            None,
            &AsciiRenderOptions::ascii(),
            AsciiExecution::new(&control, &resources),
        )
        .expect("ascii json render");
        assert!(ascii.contains("$ {4 keys}"), "{ascii}");
        assert!(ascii.contains("|-- \"name\": \"merman\""), "{ascii}");
        assert!(ascii.contains("|-- \"version\": 13.0"), "{ascii}");
        assert!(ascii.contains("|-- \"version\": 1e3"), "{ascii}");
        assert!(ascii.contains("\\-- \"tags\": [3 items]"), "{ascii}");
        assert!(ascii.contains("    \\-- [2]: null"), "{ascii}");

        let unicode = render_json_diagram(
            &model,
            None,
            &AsciiRenderOptions::unicode(),
            AsciiExecution::new(&control, &resources),
        )
        .expect("unicode json render");
        assert!(unicode.contains("├── \"name\": \"merman\""), "{unicode}");
        assert!(unicode.contains("└── \"tags\": [3 items]"), "{unicode}");
    }

    #[test]
    fn json_respects_collapse_depth_and_folded_overrides() {
        let mut model = sample_model();
        model.expanded.push("tags".to_owned());
        let control = OperationControl::new();
        let resources = AsciiResourcePolicy::default();

        let collapsed = render_json_diagram(
            &sample_model(),
            Some(1),
            &AsciiRenderOptions::ascii(),
            AsciiExecution::new(&control, &resources),
        )
        .expect("collapsed render");
        assert!(collapsed.contains("[3 items, collapsed]"), "{collapsed}");
        assert!(!collapsed.contains("[0]: \"rust\""), "{collapsed}");

        let expanded = render_json_diagram(
            &model,
            Some(1),
            &AsciiRenderOptions::ascii(),
            AsciiExecution::new(&control, &resources),
        )
        .expect("expanded override render");
        assert!(expanded.contains("[0]: \"rust\""), "{expanded}");
    }

    #[test]
    fn json_enforces_exact_nesting_limit_iteratively() {
        const DEPTH: usize = 256;
        let mut current = JsonValue::Null;
        for _ in 0..DEPTH {
            current = JsonValue::Array {
                items: vec![current],
            };
        }
        let model = JsonDiagramModel {
            root: Some(current),
            ..Default::default()
        };
        let control = OperationControl::new();
        let options = AsciiRenderOptions::ascii();
        let exact = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(AsciiResourceLimitId::MaxNestingDepth, DEPTH)
            .unwrap();
        let rendered = render_json_diagram(
            &model,
            None,
            &options,
            AsciiExecution::new(&control, &exact),
        )
        .expect("exact depth should pass");
        assert!(rendered.contains("null"));

        let below = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(AsciiResourceLimitId::MaxNestingDepth, DEPTH - 1)
            .unwrap();
        let err = render_json_diagram(
            &model,
            None,
            &options,
            AsciiExecution::new(&control, &below),
        )
        .expect_err("depth above limit should fail");
        assert!(matches!(
            err,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxNestingDepth
                    && details.actual == DEPTH
                    && details.max == DEPTH - 1
        ));
    }

    #[test]
    fn json_escapes_adversarial_direct_model_number_and_string() {
        let model = JsonDiagramModel {
            root: Some(JsonValue::Object {
                members: vec![JsonMember {
                    key: "k\x1b[31m".to_owned(),
                    value: JsonValue::Number {
                        text: "1\x1b[31m".to_owned(),
                    },
                }],
            }),
            ..Default::default()
        };
        let control = OperationControl::new();
        let resources = AsciiResourcePolicy::default();
        let rendered = render_json_diagram(
            &model,
            None,
            &AsciiRenderOptions::ascii(),
            AsciiExecution::new(&control, &resources),
        )
        .expect("adversarial model should render safely");
        assert!(!rendered.contains('\x1b'), "{rendered:?}");
    }
}
