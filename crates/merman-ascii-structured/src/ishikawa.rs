use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::ishikawa::IshikawaDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    crate::render_ishikawa_model(model, options, &ctx.execution).map(RenderedPrimary::structured)
}

pub fn render_fallback(
    _model: &merman_model::families::ishikawa::IshikawaDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    (ctx.legacy)()
}

use crate::Result;
use crate::error::AsciiError;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::resource::{AsciiResourceLimitPhase, ResourceContext};
use crate::safe_text::{BudgetedTextDocument, push_optional_document_field, push_wrapped_field};
use crate::tree_outline::{TreeOutlineBuffers, TreeOutlineChars};
use merman_model::OperationPhase;
use merman_model::families::ishikawa::IshikawaDiagramModel;
use std::collections::HashSet;

pub(super) fn render_ishikawa_diagram(
    model: &IshikawaDiagramModel,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let layout_resources = execution.new_resource_context(OperationPhase::Layout);
    let mut document = BudgetedTextDocument::from_resources(layout_resources, options);
    if let Some(root) = model.root {
        validate_ishikawa_model(model, root, document.resources_mut(), execution)?;
    }
    let chars = TreeOutlineChars::from_options(options);
    execution.rebind_resource_context(document.resources_mut(), OperationPhase::Emit);

    push_optional_document_field(&mut document, "title", model.title.as_deref())?;
    push_optional_document_field(&mut document, "accTitle", model.acc_title.as_deref())?;
    push_optional_document_field(&mut document, "accDescr", model.acc_descr.as_deref())?;
    execution.checkpoint(OperationPhase::Emit)?;

    let Some(root) = model.root else {
        document.resources_mut().charge_layout_work(1)?;
        document.push_line("root=none")?;
        return document.finish_with_execution(execution);
    };

    let root_node = &model.nodes[root];
    let mut outline = TreeOutlineBuffers::new();
    outline.push_wrapped_line(None, &mut document, options, |line, _| {
        push_wrapped_field(line, "", "text", &root_node.text)
    })?;

    let mut stack = Vec::new();
    for (index, &child) in root_node.children.iter().enumerate().rev() {
        execution.checkpoint(OperationPhase::Emit)?;
        push_enter_frame(
            &mut stack,
            IshikawaEnterFrame {
                node_index: child,
                is_last: index + 1 == root_node.children.len(),
                depth: 1,
            },
            document.resources_mut(),
        )?;
    }

    while let Some(frame) = stack.pop() {
        execution.checkpoint(OperationPhase::Emit)?;
        match frame {
            IshikawaFrame::Exit(prev_prefix_len) => {
                outline.truncate_prefix(prev_prefix_len);
            }
            IshikawaFrame::Enter(frame) => {
                document.resources_mut().charge_layout_work(1)?;
                let IshikawaEnterFrame {
                    node_index,
                    is_last,
                    depth,
                } = frame;
                let node = &model.nodes[node_index];
                let branch = if is_last {
                    chars.last_branch
                } else {
                    chars.branch
                };
                outline.push_wrapped_line(Some(branch), &mut document, options, |line, _| {
                    push_wrapped_field(line, "", "text", &node.text)
                })?;

                if node.children.is_empty() {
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

                for (index, &child) in node.children.iter().enumerate().rev() {
                    execution.checkpoint(OperationPhase::Emit)?;
                    push_enter_frame(
                        &mut stack,
                        IshikawaEnterFrame {
                            node_index: child,
                            is_last: index + 1 == node.children.len(),
                            depth: child_depth,
                        },
                        document.resources_mut(),
                    )?;
                }
            }
        }
    }

    document.finish_with_execution(execution)
}

fn validate_ishikawa_model(
    model: &IshikawaDiagramModel,
    root: usize,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Layout)?;
    if root >= model.nodes.len() {
        return Err(AsciiError::UnsupportedFeature {
            diagram_type: "ishikawa",
            feature: "root index out of range",
        });
    }
    resources.check_nesting_depth(0)?;
    resources.charge_layout_work(1)?;

    let mut seen = HashSet::new();
    seen.try_reserve(1).map_err(|_| layout_allocation_error())?;
    seen.insert(root);

    let mut stack = Vec::new();
    stack
        .try_reserve(1)
        .map_err(|_| layout_allocation_error())?;
    stack.push((root, 0usize));

    while let Some((node_index, depth)) = stack.pop() {
        execution.checkpoint(OperationPhase::Layout)?;
        let node = &model.nodes[node_index];
        if node.children.is_empty() {
            continue;
        }
        let child_depth = depth
            .checked_add(1)
            .ok_or_else(|| resources.nesting_overflow())?;
        resources.check_nesting_depth(child_depth)?;

        for &child in node.children.iter().rev() {
            execution.checkpoint(OperationPhase::Layout)?;
            resources.charge_layout_work(1)?;
            if child >= model.nodes.len() {
                return Err(AsciiError::UnsupportedFeature {
                    diagram_type: "ishikawa",
                    feature: "child index out of range",
                });
            }
            seen.try_reserve(1).map_err(|_| layout_allocation_error())?;
            if !seen.insert(child) {
                return Err(AsciiError::UnsupportedFeature {
                    diagram_type: "ishikawa",
                    feature: "cyclic or repeated child index",
                });
            }
            stack
                .try_reserve(1)
                .map_err(|_| layout_allocation_error())?;
            stack.push((child, child_depth));
        }
    }

    Ok(())
}

enum IshikawaFrame {
    Enter(IshikawaEnterFrame),
    Exit(usize),
}

struct IshikawaEnterFrame {
    node_index: usize,
    is_last: bool,
    depth: usize,
}

fn push_enter_frame(
    stack: &mut Vec<IshikawaFrame>,
    frame: IshikawaEnterFrame,
    resources: &ResourceContext,
) -> Result<()> {
    resources.check_nesting_depth(frame.depth)?;
    resources.charge_layout_work(1)?;
    stack
        .try_reserve(1)
        .map_err(|_| layout_allocation_error())?;
    stack.push(IshikawaFrame::Enter(frame));
    Ok(())
}

fn push_exit_frame(
    stack: &mut Vec<IshikawaFrame>,
    prev_prefix_len: usize,
    resources: &ResourceContext,
) -> Result<()> {
    resources.charge_layout_work(1)?;
    stack
        .try_reserve(1)
        .map_err(|_| layout_allocation_error())?;
    stack.push(IshikawaFrame::Exit(prev_prefix_len));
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
    use merman_model::families::ishikawa::IshikawaNode;

    #[test]
    fn renders_empty_and_nested_ishikawa_diagrams() {
        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();

        let empty = render_ishikawa_diagram(
            &IshikawaDiagramModel::default(),
            &options,
            AsciiExecution::for_test(&policy),
        )
        .expect("empty ishikawa diagram should render");
        assert_eq!(empty, "root=none");

        let model = IshikawaDiagramModel {
            title: Some("Quality".to_string()),
            root: Some(0),
            nodes: vec![
                IshikawaNode {
                    text: "Defect".to_string(),
                    children: vec![1, 2],
                },
                IshikawaNode {
                    text: "People".to_string(),
                    children: vec![3],
                },
                IshikawaNode {
                    text: "Tools".to_string(),
                    children: Vec::new(),
                },
                IshikawaNode {
                    text: "Training".to_string(),
                    children: Vec::new(),
                },
            ],
            ..Default::default()
        };

        let rendered = render_ishikawa_diagram(&model, &options, AsciiExecution::for_test(&policy))
            .expect("nested ishikawa diagram should render");
        assert_eq!(
            rendered,
            concat!(
                "title(bytes=7)=\"Quality\"\n",
                "text(bytes=6)=\"Defect\"\n",
                "|-- text(bytes=6)=\"People\"\n",
                "|   \\-- text(bytes=8)=\"Training\"\n",
                "\\-- text(bytes=5)=\"Tools\"",
            )
        );
    }

    #[test]
    fn rejects_invalid_ishikawa_indices_and_cycles() {
        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();

        let bad_root = IshikawaDiagramModel {
            root: Some(0),
            nodes: Vec::new(),
            ..Default::default()
        };
        assert_eq!(
            render_ishikawa_diagram(&bad_root, &options, AsciiExecution::for_test(&policy))
                .expect_err("out-of-range root must be rejected"),
            AsciiError::UnsupportedFeature {
                diagram_type: "ishikawa",
                feature: "root index out of range",
            }
        );

        let bad_child = IshikawaDiagramModel {
            root: Some(0),
            nodes: vec![IshikawaNode {
                text: "Root".to_string(),
                children: vec![1],
            }],
            ..Default::default()
        };
        assert_eq!(
            render_ishikawa_diagram(&bad_child, &options, AsciiExecution::for_test(&policy))
                .expect_err("out-of-range child must be rejected"),
            AsciiError::UnsupportedFeature {
                diagram_type: "ishikawa",
                feature: "child index out of range",
            }
        );

        let cyclic = IshikawaDiagramModel {
            root: Some(0),
            nodes: vec![IshikawaNode {
                text: "Root".to_string(),
                children: vec![0],
            }],
            ..Default::default()
        };
        assert_eq!(
            render_ishikawa_diagram(&cyclic, &options, AsciiExecution::for_test(&policy))
                .expect_err("cyclic child must be rejected"),
            AsciiError::UnsupportedFeature {
                diagram_type: "ishikawa",
                feature: "cyclic or repeated child index",
            }
        );
    }
}
