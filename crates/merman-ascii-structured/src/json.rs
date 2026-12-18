use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::json::JsonDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;
    visual(model, collapse_depth(ctx), options, ctx.execution).map(RenderedPrimary::diagrammatic)
}

fn collapse_depth(ctx: FamilyContext<'_>) -> Option<usize> {
    ctx.source
        .semantic_config
        .get_path(&["json", "collapseDepth"])
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_i64().filter(|n| *n >= 0).map(|n| n as u64))
        })
        .map(|depth| usize::try_from(depth).unwrap_or(usize::MAX))
}

pub fn render_fallback(
    model: &merman_model::families::json::JsonDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    let mut doc = ctx.reading()?;
    if let Some(title) = &model.title {
        doc.title(title)?;
    }
    let Some(root) = &model.root else {
        doc.line("(empty)")?;
        return doc.finish();
    };
    let mut resources = ctx
        .family
        .execution
        .new_resource_context(merman_model::OperationPhase::Semantic);
    visit_tree(
        model,
        root,
        collapse_depth(ctx.family),
        &mut resources,
        |event, resources| {
            let TreeEvent::Node {
                label,
                value,
                depth,
                ..
            } = event
            else {
                return Ok(None);
            };
            let key = match label {
                NodeLabel::Root => "$".into(),
                NodeLabel::Index(index) => format!("[{index}]"),
                NodeLabel::Key(key) => {
                    resources.charge_layout_work(key.len())?;
                    format!("{key:?}")
                }
            };
            if let JsonValue::String { value: text, .. } | JsonValue::Number { text } = value {
                resources.charge_layout_work(text.len())?;
            }
            let separator = if depth == 0 && is_container_value(value) {
                " "
            } else {
                ": "
            };
            doc.indented(depth, &format!("{key}{separator}{}", summary(value)))?;
            Ok(None)
        },
    )?;
    doc.finish()
}

use crate::Result;
use crate::error::AsciiError;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::resource::{AsciiResourceLimitId, AsciiResourceLimitPhase, ResourceContext};
use crate::safe_text::{BudgetedTextDocument, BudgetedWrappedText};
use crate::tree_outline::{TreeOutlineBuffers, TreeOutlineChars};
use merman_model::families::json::{JsonDiagramModel, JsonValue, child_index_path, child_key_path};
use merman_model::resources::ModelComplexity;
use std::collections::{HashMap, HashSet};

use merman_ascii_core::{
    AsciiColorRole as Role, canvas::Canvas, primitives::Glyphs, safe_text::SafeTextLine,
};
struct Panel {
    rows: Vec<(String, String, Option<usize>)>,
    key_width: usize,
    width: usize,
    height: usize,
    x: usize,
    y: usize,
}
fn summary(value: &JsonValue) -> String {
    match value {
        JsonValue::Null => "null".into(),
        JsonValue::Bool { value } => value.to_string(),
        JsonValue::Number { text } if is_plain_numeric_token(text) => text.clone(),
        JsonValue::Number { text } | JsonValue::String { value: text, .. } => format!("{text:?}"),
        JsonValue::Array { items } if items.is_empty() => "[]".into(),
        JsonValue::Object { members } if members.is_empty() => "{}".into(),
        JsonValue::Object { members } => format!(
            "{{{} {}}}",
            members.len(),
            if members.len() == 1 { "key" } else { "keys" }
        ),
        JsonValue::Array { items } => format!(
            "[{} {}]",
            items.len(),
            if items.len() == 1 { "item" } else { "items" }
        ),
    }
}
fn visual(
    model: &JsonDiagramModel,
    collapse: Option<usize>,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let outline = || render_json_diagram(model, collapse, options, execution);
    let Some(root) = &model.root else {
        return outline();
    };
    if !model.folded.is_empty()
        || !model.expanded.is_empty()
        || collapse.is_some()
        || execution.max_width().is_some_and(|width| width < 32)
    {
        return outline();
    }
    let resources = execution.new_resource_context(merman_model::OperationPhase::Layout);
    let profile = options.terminal_width_profile;
    let glyphs = Glyphs::new(options);
    let title = model
        .title
        .as_deref()
        .map(|text| SafeTextLine::try_from_raw(text, profile, &resources))
        .transpose()?;
    let mut width = title.as_ref().map_or(0, SafeTextLine::width);
    let mut pending = vec![(root, 0, 0)];
    let mut panels = Vec::new();
    while panels.len() < pending.len() {
        let (value, x, depth) = pending[panels.len()];
        resources.check_nesting_depth(depth)?;
        let mut entries = Vec::new();
        match value {
            JsonValue::Object { members } => {
                resources.charge_layout_work(members.len())?;
                for member in members {
                    resources.charge_layout_work(member.key.len())?;
                    entries.push((format!("{:?}", member.key), &member.value));
                }
            }
            JsonValue::Array { items } => {
                resources.charge_layout_work(items.len())?;
                for (index, item) in items.iter().enumerate() {
                    entries.push((format!("[{index}]"), item));
                }
            }
            _ => {}
        }
        if entries.is_empty() {
            entries.push(("$".to_owned(), value));
        }
        let mut rows = Vec::new();
        let mut key_width = 0;
        let mut value_width = 0;
        let start = pending.len();
        for (key, item) in entries {
            let key = SafeTextLine::try_from_raw(&key, profile, &resources)?;
            let text = SafeTextLine::try_from_raw(&summary(item), profile, &resources)?;
            key_width = key_width.max(key.width());
            value_width = value_width.max(text.width());
            let nested = matches!(item,JsonValue::Object{members}if !members.is_empty())
                || matches!(item,JsonValue::Array{items}if !items.is_empty());
            let child = nested.then(|| {
                pending.push((item, 0, depth + 1));
                pending.len() - 1
            });
            rows.push((key.as_str().to_owned(), text.as_str().to_owned(), child));
        }
        let cols = key_width + value_width + 7;
        let right = resources.checked_grid_add(x, cols)?;
        width = width.max(right);
        if width > execution.max_width().unwrap_or(140) {
            return outline();
        }
        for child in &mut pending[start..] {
            child.1 = right + 4;
        }
        panels.push(Panel {
            rows,
            key_width,
            width: cols,
            height: 0,
            x,
            y: usize::from(title.is_some()),
        });
    }
    for index in (0..panels.len()).rev() {
        let mut height = 2;
        for (_, _, child) in &panels[index].rows {
            height =
                resources.checked_grid_add(height, child.map_or(1, |id| panels[id].height + 1))?;
        }
        panels[index].height = height;
    }
    let height = panels[0].height + panels[0].y;
    resources.charge_layout_work_product(width, height)?;
    let mut canvas = Canvas::try_with_controlled_resources(width, height, profile, &resources)?;
    if let Some(title) = title {
        canvas.write_text_role(0, 0, title.as_str(), Role::Title)?;
    }
    for index in 0..panels.len() {
        let Panel {
            x,
            y,
            width: cols,
            key_width,
            height,
            ..
        } = panels[index];
        let right = x + cols - 1;
        let divider = x + key_width + 3;
        let bottom = y + height - 1;
        for row in y..=bottom {
            let border = Role::NodeBorder;
            if row == y || row == bottom {
                let offset = if row == y { 0 } else { 2 };
                for col in x..=right {
                    let ch = if col == x {
                        glyphs.sharp[offset]
                    } else if col == right {
                        glyphs.sharp[offset + 1]
                    } else if col == divider {
                        glyphs.tees[offset + 1]
                    } else {
                        glyphs.horizontal
                    };
                    canvas.try_set_role(col, row, ch, border)?;
                }
            } else {
                for col in [x, divider, right] {
                    canvas.try_set_role(col, row, glyphs.vertical, border)?;
                }
            }
        }
        let mut row = y + 1;
        for (key, value, child) in std::mem::take(&mut panels[index].rows) {
            if let Some(id) = child {
                panels[id].y = row;
                row += 1;
                canvas.try_set_role(right, row, glyphs.tees[0], Role::EdgeLine)?;
                for col in right + 1..right + 4 {
                    canvas.try_set_role(col, row, glyphs.horizontal, Role::EdgeLine)?;
                }
                canvas.try_set_role(right + 4, row, glyphs.arrows[2], Role::EdgeArrow)?;
            }
            canvas.write_text_role(x + 2, row, &key, Role::Section)?;
            canvas.write_text_role(divider + 2, row, &value, Role::ChartSeries(index))?;
            row += child.map_or(1, |id| panels[id].height);
        }
    }
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
}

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
        check_progress(items, text_bytes, nesting_depth)?;
    }
    for styled in &model.styled {
        items = items
            .saturating_add(1)
            .saturating_add(styled.classes.len())
            .saturating_add(styled.styles.len());
        check_progress(items, text_bytes, nesting_depth)?;
    }
    for list in [&model.folded, &model.expanded, &model.warnings] {
        items = items.saturating_add(list.len());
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
                        resources.check_usage(items.saturating_add(members.len()), 0)?;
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
                        resources.check_usage(items.saturating_add(children.len()), 0)?;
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

    execution.rebind_resource_context(document.resources_mut(), merman_model::OperationPhase::Emit);
    if let Some(title) = &model.title {
        document.push_line(title)?;
    }
    execution.checkpoint(merman_model::OperationPhase::Emit)?;

    let Some(root) = &model.root else {
        document.push_line("(empty)")?;
        return document.finish_with_execution(execution);
    };

    let mut outline = TreeOutlineBuffers::new();
    let mut resources = document.resources_mut().clone();
    visit_tree(
        model,
        root,
        collapse_depth,
        &mut resources,
        |event, resources| {
            match event {
                TreeEvent::Exit(prefix) => outline.truncate_prefix(prefix),
                TreeEvent::Node {
                    label,
                    value,
                    is_last,
                    folded,
                    descend,
                    ..
                } => {
                    let root = matches!(label, NodeLabel::Root);
                    let branch = if root {
                        None
                    } else if is_last {
                        Some(chars.last_branch)
                    } else {
                        Some(chars.branch)
                    };
                    outline.push_wrapped_line(branch, &mut document, options, |line, _| {
                        write_node_line(line, &label, value, folded)
                    })?;
                    if descend && !root {
                        let prefix = outline.prefix_len();
                        outline.push_segment(
                            if is_last {
                                chars.child_empty
                            } else {
                                chars.child_continue
                            },
                            resources,
                        )?;
                        return Ok(Some(prefix));
                    }
                }
            }
            Ok(None)
        },
    )?;
    document.finish_with_execution(execution)
}

enum TreeEvent<'a> {
    Node {
        label: NodeLabel<'a>,
        value: &'a JsonValue,
        depth: usize,
        is_last: bool,
        folded: bool,
        descend: bool,
    },
    Exit(usize),
}

// Both projections share selector paths, duplicate-key suffixes and expansion inheritance.
// The outline returns a prefix to restore on exit. Reading documents need no exit frames.
fn visit_tree<'a>(
    model: &'a JsonDiagramModel,
    root: &'a JsonValue,
    collapse_depth: Option<usize>,
    resources: &mut ResourceContext,
    mut visit: impl FnMut(TreeEvent<'a>, &ResourceContext) -> Result<Option<usize>>,
) -> Result<()> {
    let mut folded: HashSet<&str> = HashSet::new();
    if !model.folded.is_empty() {
        resources.charge_layout_work(model.folded.len())?;
        folded
            .try_reserve(model.folded.len())
            .map_err(|_| layout_allocation_error())?;
        for path in &model.folded {
            folded.insert(path.as_str());
        }
    }
    let mut expanded: HashSet<&str> = HashSet::new();
    if !model.expanded.is_empty() {
        resources.charge_layout_work(model.expanded.len())?;
        expanded
            .try_reserve(model.expanded.len())
            .map_err(|_| layout_allocation_error())?;
        for path in &model.expanded {
            expanded.insert(path.as_str());
        }
    }

    let max_selector_len = folded
        .iter()
        .chain(expanded.iter())
        .map(|s| s.len())
        .max()
        .unwrap_or(0);

    let mut stack = Vec::new();
    push_enter_frame(
        &mut stack,
        JsonEnterFrame {
            label: NodeLabel::Root,
            value: root,
            ast_id: (max_selector_len > 0).then(|| "$".to_owned()),
            force_expanded: false,
            is_last: true,
            depth: 0,
        },
        resources,
    )?;

    while let Some(frame) = stack.pop() {
        match frame {
            JsonFrame::Exit(prev_prefix_len) => {
                visit(TreeEvent::Exit(prev_prefix_len), resources)?;
            }
            JsonFrame::Enter(frame) => {
                resources.checkpoint()?;
                let JsonEnterFrame {
                    label,
                    value,
                    ast_id,
                    force_expanded,
                    is_last,
                    depth,
                } = frame;
                let has_children = match value {
                    JsonValue::Object { members } => !members.is_empty(),
                    JsonValue::Array { items } => !items.is_empty(),
                    _ => false,
                };
                let is_explicit_expanded =
                    force_expanded || ast_id.as_deref().is_some_and(|a| expanded.contains(a));
                let is_folded = has_children
                    && (ast_id.as_deref().is_some_and(|a| folded.contains(a))
                        || (!is_explicit_expanded
                            && collapse_depth.is_some_and(|limit| depth >= limit)));
                let descend = has_children && !is_folded;
                let prefix = visit(
                    TreeEvent::Node {
                        label,
                        value,
                        depth,
                        is_last,
                        folded: is_folded,
                        descend,
                    },
                    resources,
                )?;
                if !descend {
                    continue;
                }

                let child_depth = depth.checked_add(1).ok_or_else(|| {
                    resources
                        .policy()
                        .overflow(AsciiResourceLimitId::MaxNestingDepth)
                })?;
                resources.check_nesting_depth(child_depth)?;

                if let Some(prefix) = prefix {
                    push_exit_frame(&mut stack, prefix, resources)?;
                }

                match value {
                    JsonValue::Object { members } => {
                        let parent_ref = ast_id.as_deref();
                        let track_ast =
                            parent_ref.is_some_and(|p| p == "$" || p.len() < max_selector_len);
                        let mut seen: HashMap<&str, usize> = HashMap::new();
                        let mut child_ids: Vec<Option<String>> = Vec::new();
                        if track_ast {
                            resources.charge_layout_work(members.len())?;
                            child_ids
                                .try_reserve(members.len())
                                .map_err(|_| layout_allocation_error())?;
                            let parent = parent_ref.unwrap();
                            for member in members {
                                if !is_container_value(&member.value)
                                    || member.key.len() > max_selector_len
                                {
                                    child_ids.push(None);
                                    continue;
                                }
                                let count = seen.entry(member.key.as_str()).or_insert(0);
                                *count += 1;
                                let base = child_key_path(parent, &member.key);
                                let candidate = if *count == 1 {
                                    base
                                } else {
                                    format!("{base}@{}", *count)
                                };
                                if candidate.len() <= max_selector_len {
                                    resources
                                        .charge_layout_work(candidate.len().div_ceil(16).max(1))?;
                                    child_ids.push(Some(candidate));
                                } else {
                                    child_ids.push(None);
                                }
                            }
                        }
                        for index in (0..members.len()).rev() {
                            resources.checkpoint()?;
                            let member = &members[index];
                            let child_ast = if track_ast {
                                child_ids[index].take()
                            } else {
                                None
                            };
                            push_enter_frame(
                                &mut stack,
                                JsonEnterFrame {
                                    label: NodeLabel::Key(&member.key),
                                    value: &member.value,
                                    ast_id: child_ast,
                                    force_expanded: is_explicit_expanded,
                                    is_last: index + 1 == members.len(),
                                    depth: child_depth,
                                },
                                resources,
                            )?;
                        }
                    }
                    JsonValue::Array { items } => {
                        let parent_ref = ast_id.as_deref();
                        let track_ast =
                            parent_ref.is_some_and(|p| p == "$" || p.len() < max_selector_len);
                        for (index, item) in items.iter().enumerate().rev() {
                            resources.checkpoint()?;
                            let child_ast = if track_ast && is_container_value(item) {
                                let candidate = child_index_path(parent_ref.unwrap(), index);
                                if candidate.len() <= max_selector_len {
                                    resources
                                        .charge_layout_work(candidate.len().div_ceil(16).max(1))?;
                                    Some(candidate)
                                } else {
                                    None
                                }
                            } else {
                                None
                            };
                            push_enter_frame(
                                &mut stack,
                                JsonEnterFrame {
                                    label: NodeLabel::Index(index),
                                    value: item,
                                    ast_id: child_ast,
                                    force_expanded: is_explicit_expanded,
                                    is_last: index + 1 == items.len(),
                                    depth: child_depth,
                                },
                                resources,
                            )?;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    Ok(())
}

fn is_container_value(value: &JsonValue) -> bool {
    matches!(value, JsonValue::Object { .. } | JsonValue::Array { .. })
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
    ast_id: Option<String>,
    force_expanded: bool,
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
