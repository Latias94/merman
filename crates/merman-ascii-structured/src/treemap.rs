use crate::Result;
use crate::error::AsciiError;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::resource::{AsciiResourceLimitId, AsciiResourceLimitPhase, ResourceContext};
use crate::safe_text::{
    BudgetedTextDocument, BudgetedWrappedText, push_optional_document_field, push_wrapped_field,
    push_wrapped_list,
};
use crate::tree_outline::{TreeOutlineBuffers, TreeOutlineChars};
use merman_model::families::treemap::{TreemapDiagramModel, TreemapNode};
use merman_model::{ManagedJson, OperationPhase};
use std::collections::HashSet;
use std::io::{self, Write};

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_treemap_diagram(
    model: &TreemapDiagramModel,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let layout_resources = execution.new_resource_context(OperationPhase::Layout);
    let mut document = BudgetedTextDocument::from_resources(layout_resources, options);
    validate_treemap_model(model, document.resources_mut(), execution)?;
    let chars = TreeOutlineChars::from_options(options);
    execution.rebind_resource_context(document.resources_mut(), OperationPhase::Emit);

    push_optional_document_field(&mut document, "title", model.title.as_deref())?;
    push_optional_document_field(&mut document, "accTitle", model.acc_title.as_deref())?;
    push_optional_document_field(&mut document, "accDescr", model.acc_descr.as_deref())?;
    execution.checkpoint(OperationPhase::Emit)?;

    let mut outline = TreeOutlineBuffers::new();
    emit_treemap_node(
        &mut outline,
        None,
        &model.root,
        &mut document,
        options,
        execution,
    )?;

    let mut stack = Vec::new();
    if let Some(children) = model.root.children.as_deref() {
        for (index, &child) in children.iter().enumerate().rev() {
            execution.checkpoint(OperationPhase::Emit)?;
            push_enter_frame(
                &mut stack,
                TreemapEnterFrame {
                    node: &model.nodes[child],
                    is_last: index + 1 == children.len(),
                    depth: 1,
                },
                document.resources_mut(),
            )?;
        }
    }

    while let Some(frame) = stack.pop() {
        execution.checkpoint(OperationPhase::Emit)?;
        match frame {
            TreemapFrame::Exit(prev_prefix_len) => {
                outline.truncate_prefix(prev_prefix_len);
            }
            TreemapFrame::Enter(frame) => {
                document.resources_mut().charge_layout_work(1)?;
                let TreemapEnterFrame {
                    node,
                    is_last,
                    depth,
                } = frame;
                let branch = if is_last {
                    chars.last_branch
                } else {
                    chars.branch
                };
                emit_treemap_node(
                    &mut outline,
                    Some(branch),
                    node,
                    &mut document,
                    options,
                    execution,
                )?;

                let Some(children) = node.children.as_deref() else {
                    continue;
                };
                if children.is_empty() {
                    continue;
                }
                let child_depth = depth
                    .checked_add(1)
                    .ok_or_else(|| document.resources_mut().nesting_overflow())?;
                document.resources_mut().check_nesting_depth(child_depth)?;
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

                for (index, &child) in children.iter().enumerate().rev() {
                    execution.checkpoint(OperationPhase::Emit)?;
                    push_enter_frame(
                        &mut stack,
                        TreemapEnterFrame {
                            node: &model.nodes[child],
                            is_last: index + 1 == children.len(),
                            depth: child_depth,
                        },
                        document.resources_mut(),
                    )?;
                }
            }
        }
    }

    for class_def in model.classes.values() {
        execution.checkpoint(OperationPhase::Emit)?;
        document.resources_mut().charge_layout_work(1)?;
        document.push_wrapped_prefixed_line_with(
            "classDef ",
            "  ",
            SUMMARY_WRAP_WIDTH,
            |line| {
                push_wrapped_field(line, "", "id", &class_def.id)?;
                if !class_def.styles.is_empty() {
                    push_wrapped_list(
                        line,
                        " ",
                        "styles",
                        class_def.styles.iter().map(String::as_str),
                    )?;
                }
                if !class_def.text_styles.is_empty() {
                    push_wrapped_list(
                        line,
                        " ",
                        "textStyles",
                        class_def.text_styles.iter().map(String::as_str),
                    )?;
                }
                Ok(())
            },
        )?;
    }

    document.finish_with_execution(execution)
}

fn validate_treemap_model(
    model: &TreemapDiagramModel,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Layout)?;
    resources.check_nesting_depth(0)?;
    resources.charge_layout_work(1)?;

    let mut seen = HashSet::new();
    let mut stack = Vec::new();
    stack
        .try_reserve(1)
        .map_err(|_| layout_allocation_error())?;
    stack.push((&model.root, 0usize));

    while let Some((node, depth)) = stack.pop() {
        execution.checkpoint(OperationPhase::Layout)?;
        if let Some(value) = node.value.as_ref() {
            validate_json_value(value, depth, resources, execution)?;
        }
        let Some(children) = node.children.as_deref() else {
            continue;
        };
        if children.is_empty() {
            continue;
        }
        let child_depth = depth
            .checked_add(1)
            .ok_or_else(|| resources.nesting_overflow())?;
        resources.check_nesting_depth(child_depth)?;

        for &child in children.iter().rev() {
            execution.checkpoint(OperationPhase::Layout)?;
            resources.charge_layout_work(1)?;
            let Some(child_node) = model.nodes.get(child) else {
                return Err(AsciiError::UnsupportedFeature {
                    diagram_type: "treemap",
                    feature: "child index out of range",
                });
            };
            seen.try_reserve(1).map_err(|_| layout_allocation_error())?;
            if !seen.insert(child) {
                return Err(AsciiError::UnsupportedFeature {
                    diagram_type: "treemap",
                    feature: "cyclic or repeated child index",
                });
            }
            stack
                .try_reserve(1)
                .map_err(|_| layout_allocation_error())?;
            stack.push((child_node, child_depth));
        }
    }

    Ok(())
}

fn validate_json_value(
    value: &ManagedJson,
    base_depth: usize,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    if !value.is_array() && !value.is_object() {
        return Ok(());
    }
    let mut stack = Vec::new();
    resources.charge_layout_work(1)?;
    stack
        .try_reserve(1)
        .map_err(|_| layout_allocation_error())?;
    stack.push((value.as_value(), base_depth));

    while let Some((current, depth)) = stack.pop() {
        execution.checkpoint(OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        if let Some(items) = current.as_array() {
            if items.is_empty() {
                continue;
            }
            let child_depth = depth
                .checked_add(1)
                .ok_or_else(|| resources.nesting_overflow())?;
            resources.check_nesting_depth(child_depth)?;
            for item in items.iter().rev() {
                execution.checkpoint(OperationPhase::Layout)?;
                resources.charge_layout_work(1)?;
                stack
                    .try_reserve(1)
                    .map_err(|_| layout_allocation_error())?;
                stack.push((item, child_depth));
            }
        } else if let Some(entries) = current.as_object() {
            if entries.is_empty() {
                continue;
            }
            let child_depth = depth
                .checked_add(1)
                .ok_or_else(|| resources.nesting_overflow())?;
            resources.check_nesting_depth(child_depth)?;
            for item in entries.values().rev() {
                execution.checkpoint(OperationPhase::Layout)?;
                resources.charge_layout_work(1)?;
                stack
                    .try_reserve(1)
                    .map_err(|_| layout_allocation_error())?;
                stack.push((item, child_depth));
            }
        }
    }

    Ok(())
}

fn emit_treemap_node(
    outline: &mut TreeOutlineBuffers,
    branch: Option<&str>,
    node: &TreemapNode,
    document: &mut BudgetedTextDocument,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    let compound_value = match node.value.as_ref() {
        Some(value) if value.is_array() || value.is_object() => Some(format_compound_json(
            value,
            document.resources_mut(),
            execution,
        )?),
        _ => None,
    };
    outline.push_wrapped_line(branch, document, options, |line, _| {
        write_node_fields(line, node, compound_value.as_deref())
    })
}

fn write_node_fields(
    line: &mut BudgetedWrappedText<'_>,
    node: &TreemapNode,
    compound_value: Option<&str>,
) -> Result<()> {
    push_wrapped_field(line, "", "name", &node.name)?;
    if let Some(value) = node.value.as_ref() {
        if value.is_null() {
            line.push_str(" value=null")?;
        } else if let Some(flag) = value.as_bool() {
            line.push_str(if flag { " value=true" } else { " value=false" })?;
        } else if let Some(number) = value.as_number() {
            line.write_fmt(format_args!(" value={number}"))?;
        } else if let Some(text) = value.as_str() {
            push_wrapped_field(line, " ", "value", text)?;
        } else if let Some(json) = compound_value {
            push_wrapped_field(line, " ", "valueJson", json)?;
        }
    }
    if let Some(class_selector) = node.class_selector.as_deref() {
        push_wrapped_field(line, " ", "classSelector", class_selector)?;
    }
    Ok(())
}

struct BoundedJsonWriter<'a> {
    bytes: Vec<u8>,
    resources: &'a ResourceContext,
    error: Option<AsciiError>,
}

impl Write for BoundedJsonWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let result = (|| -> Result<()> {
            self.resources.charge_layout_work(buf.len().max(1))?;
            let next_len = self.bytes.len().checked_add(buf.len()).ok_or_else(|| {
                self.resources
                    .overflow(AsciiResourceLimitId::MaxOutputBytes)
            })?;
            self.resources
                .check(AsciiResourceLimitId::MaxOutputBytes, next_len)?;
            self.bytes
                .try_reserve(buf.len())
                .map_err(|_| layout_allocation_error())?;
            self.bytes.extend_from_slice(buf);
            Ok(())
        })();
        match result {
            Ok(()) => Ok(buf.len()),
            Err(error) => {
                self.error = Some(error);
                Err(io::Error::other("bounded JSON write aborted"))
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn format_compound_json(
    value: &ManagedJson,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let control = execution.cloned_control();
    let mut writer = BoundedJsonWriter {
        bytes: Vec::new(),
        resources,
        error: None,
    };
    match value.write_json_controlled(&mut writer, &control) {
        Ok(Ok(())) => String::from_utf8(writer.bytes).map_err(|_| AsciiError::InvalidOption {
            field: "output",
            message: "invalid UTF-8 in JSON value",
        }),
        Ok(Err(_)) => Err(writer.error.unwrap_or(AsciiError::UnsupportedFeature {
            diagram_type: "treemap",
            feature: "unserializable node value",
        })),
        Err(cancelled) => Err(AsciiError::Cancelled(cancelled)),
    }
}

enum TreemapFrame<'a> {
    Enter(TreemapEnterFrame<'a>),
    Exit(usize),
}

struct TreemapEnterFrame<'a> {
    node: &'a TreemapNode,
    is_last: bool,
    depth: usize,
}

fn push_enter_frame<'a>(
    stack: &mut Vec<TreemapFrame<'a>>,
    frame: TreemapEnterFrame<'a>,
    resources: &ResourceContext,
) -> Result<()> {
    resources.check_nesting_depth(frame.depth)?;
    resources.charge_layout_work(1)?;
    stack
        .try_reserve(1)
        .map_err(|_| layout_allocation_error())?;
    stack.push(TreemapFrame::Enter(frame));
    Ok(())
}

fn push_exit_frame(
    stack: &mut Vec<TreemapFrame<'_>>,
    prev_prefix_len: usize,
    resources: &ResourceContext,
) -> Result<()> {
    resources.charge_layout_work(1)?;
    stack
        .try_reserve(1)
        .map_err(|_| layout_allocation_error())?;
    stack.push(TreemapFrame::Exit(prev_prefix_len));
    Ok(())
}

fn layout_allocation_error() -> AsciiError {
    AsciiError::AllocationFailed {
        phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::AsciiResourcePolicy;
    use merman_model::families::treemap::TreemapClassDef;
    use std::collections::BTreeMap;

    #[test]
    fn renders_treemap_tree_and_class_defs() {
        let mut classes = BTreeMap::new();
        classes.insert(
            "c".to_string(),
            TreemapClassDef {
                id: "c".to_string(),
                styles: vec!["a".to_string()],
                text_styles: vec!["b".to_string()],
            },
        );
        let model = TreemapDiagramModel {
            title: Some("Budget".to_string()),
            root: TreemapNode {
                name: "Total".to_string(),
                children: Some(vec![0, 1]),
                ..Default::default()
            },
            nodes: vec![
                TreemapNode {
                    name: "Ops".to_string(),
                    value: Some(ManagedJson::from_value(merman_model::json::number_value(
                        10.0,
                    ))),
                    class_selector: Some("c".to_string()),
                    ..Default::default()
                },
                TreemapNode {
                    name: "Rnd".to_string(),
                    value: Some(ManagedJson::default()),
                    ..Default::default()
                },
            ],
            classes,
            ..Default::default()
        };

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let rendered = render_treemap_diagram(&model, &options, AsciiExecution::for_test(&policy))
            .expect("treemap diagram should render");

        assert_eq!(
            rendered,
            concat!(
                "title(bytes=6)=\"Budget\"\n",
                "name(bytes=5)=\"Total\"\n",
                "|-- name(bytes=3)=\"Ops\" value=10 classSelector(bytes=1)=\"c\"\n",
                "\\-- name(bytes=3)=\"Rnd\" value=null\n",
                "classDef id(bytes=1)=\"c\" styles=[bytes=1 \"a\"] textStyles=[bytes=1 \"b\"]",
            )
        );
    }

    #[test]
    fn rejects_invalid_treemap_child_indices_and_cycles() {
        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();

        let out_of_range = TreemapDiagramModel {
            root: TreemapNode {
                name: "Root".to_string(),
                children: Some(vec![0]),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            render_treemap_diagram(&out_of_range, &options, AsciiExecution::for_test(&policy))
                .expect_err("out-of-range child must be rejected"),
            AsciiError::UnsupportedFeature {
                diagram_type: "treemap",
                feature: "child index out of range",
            }
        );

        let repeated = TreemapDiagramModel {
            root: TreemapNode {
                name: "Root".to_string(),
                children: Some(vec![0, 0]),
                ..Default::default()
            },
            nodes: vec![TreemapNode::default()],
            ..Default::default()
        };
        assert_eq!(
            render_treemap_diagram(&repeated, &options, AsciiExecution::for_test(&policy))
                .expect_err("repeated child must be rejected"),
            AsciiError::UnsupportedFeature {
                diagram_type: "treemap",
                feature: "cyclic or repeated child index",
            }
        );

        let cyclic = TreemapDiagramModel {
            root: TreemapNode {
                name: "Root".to_string(),
                children: Some(vec![0]),
                ..Default::default()
            },
            nodes: vec![TreemapNode {
                name: "Loop".to_string(),
                children: Some(vec![0]),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            render_treemap_diagram(&cyclic, &options, AsciiExecution::for_test(&policy))
                .expect_err("cyclic child must be rejected"),
            AsciiError::UnsupportedFeature {
                diagram_type: "treemap",
                feature: "cyclic or repeated child index",
            }
        );
    }
}
