use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::tree_view::TreeViewDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    crate::render_tree_view_model(model, options, &ctx.execution).map(RenderedPrimary::structured)
}

pub fn render_fallback(
    _model: &merman_model::families::tree_view::TreeViewDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    (ctx.legacy)()
}

use crate::Result;
use crate::error::AsciiError;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::resource::{AsciiResourceLimitId, AsciiResourceLimitPhase, ResourceContext};
use crate::safe_text::{
    BudgetedTextDocument, BudgetedWrappedText, push_optional_document_field, push_wrapped_field,
};
use crate::tree_outline::{TreeOutlineBuffers, TreeOutlineChars};
use merman_model::families::tree_view::{TreeViewDiagramModel, TreeViewNode};
use std::collections::HashSet;

pub(super) fn render_tree_view_diagram(
    model: &TreeViewDiagramModel,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let layout_resources = execution.new_resource_context(merman_model::OperationPhase::Layout);
    let mut document = BudgetedTextDocument::from_resources(layout_resources, options);
    validate_tree_view_model(&model.root, document.resources_mut())?;
    let chars = TreeOutlineChars::from_options(options);
    execution.rebind_resource_context(document.resources_mut(), merman_model::OperationPhase::Emit);
    push_optional_document_field(&mut document, "title", model.title.as_deref())?;
    push_optional_document_field(&mut document, "accTitle", model.acc_title.as_deref())?;
    push_optional_document_field(&mut document, "accDescr", model.acc_descr.as_deref())?;
    execution.checkpoint(merman_model::OperationPhase::Emit)?;
    let mut outline = TreeOutlineBuffers::new();
    outline.push_wrapped_line(None, &mut document, options, |line, _| {
        write_node_fields(line, &model.root)
    })?;

    let mut stack = Vec::new();
    for (index, child) in model.root.children.iter().enumerate().rev() {
        execution.checkpoint(merman_model::OperationPhase::Emit)?;
        push_enter_frame(
            &mut stack,
            TreeEnterFrame {
                node: child,
                is_last: index + 1 == model.root.children.len(),
                depth: 1,
            },
            document.resources_mut(),
        )?;
    }

    while let Some(frame) = stack.pop() {
        match frame {
            TreeFrame::Exit(prev_prefix_len) => {
                outline.truncate_prefix(prev_prefix_len);
            }
            TreeFrame::Enter(frame) => {
                execution.checkpoint(merman_model::OperationPhase::Emit)?;
                let TreeEnterFrame {
                    node,
                    is_last,
                    depth,
                } = frame;
                let branch = if is_last {
                    chars.last_branch
                } else {
                    chars.branch
                };
                outline.push_wrapped_line(Some(branch), &mut document, options, |line, _| {
                    write_node_fields(line, node)
                })?;

                if node.children.is_empty() {
                    continue;
                }
                let child_depth = depth.checked_add(1).ok_or_else(|| {
                    document
                        .resources_mut()
                        .policy()
                        .overflow(AsciiResourceLimitId::MaxNestingDepth)
                })?;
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

                for (index, child) in node.children.iter().enumerate().rev() {
                    execution.checkpoint(merman_model::OperationPhase::Emit)?;
                    push_enter_frame(
                        &mut stack,
                        TreeEnterFrame {
                            node: child,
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

fn validate_tree_view_model(root: &TreeViewNode, resources: &mut ResourceContext) -> Result<()> {
    let mut seen_ids = HashSet::new();
    let mut stack = Vec::new();
    resources.charge_layout_work(1)?;
    stack
        .try_reserve(1)
        .map_err(|_| AsciiError::AllocationFailed {
            phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
        })?;
    stack.push((root, 0usize));

    while let Some((node, depth)) = stack.pop() {
        resources.check_nesting_depth(depth)?;
        resources.charge_layout_work(1)?;
        seen_ids
            .try_reserve(1)
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
            })?;
        if !seen_ids.insert(node.id) {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type: "treeView",
                feature: "duplicate node ids",
            });
        }
        if !matches!(node.node_type.as_str(), "file" | "directory") {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type: "treeView",
                feature: "unknown node types",
            });
        }

        if node.children.is_empty() {
            continue;
        }
        let child_depth = depth.checked_add(1).ok_or_else(|| {
            resources
                .policy()
                .overflow(AsciiResourceLimitId::MaxNestingDepth)
        })?;
        resources.check_nesting_depth(child_depth)?;
        resources.charge_layout_work(node.children.len())?;
        stack
            .try_reserve(node.children.len())
            .map_err(|_| AsciiError::AllocationFailed {
                phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
            })?;
        stack.extend(node.children.iter().rev().map(|child| (child, child_depth)));
    }

    Ok(())
}

enum TreeFrame<'a> {
    Enter(TreeEnterFrame<'a>),
    Exit(usize),
}

struct TreeEnterFrame<'a> {
    node: &'a TreeViewNode,
    is_last: bool,
    depth: usize,
}

fn push_enter_frame<'a>(
    stack: &mut Vec<TreeFrame<'a>>,
    frame: TreeEnterFrame<'a>,
    resources: &mut ResourceContext,
) -> Result<()> {
    resources.check_nesting_depth(frame.depth)?;
    resources.charge_layout_work(1)?;
    stack
        .try_reserve(1)
        .map_err(|_| AsciiError::AllocationFailed {
            phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
        })?;
    stack.push(TreeFrame::Enter(frame));
    Ok(())
}

fn push_exit_frame<'a>(
    stack: &mut Vec<TreeFrame<'a>>,
    prev_prefix_len: usize,
    resources: &mut ResourceContext,
) -> Result<()> {
    resources.charge_layout_work(1)?;
    stack
        .try_reserve(1)
        .map_err(|_| AsciiError::AllocationFailed {
            phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
        })?;
    stack.push(TreeFrame::Exit(prev_prefix_len));
    Ok(())
}

fn write_node_fields(line: &mut BudgetedWrappedText<'_>, node: &TreeViewNode) -> Result<()> {
    match node.node_type.as_str() {
        "file" => line.push_str("[file] ")?,
        "directory" => line.push_str("[directory] ")?,
        _ => {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type: "treeView",
                feature: "unknown node types",
            });
        }
    }
    push_wrapped_field(line, "", "name", &node.name)?;
    if node.node_type == "directory" && !node.name.ends_with('/') {
        line.push_str("/")?;
    }

    line.push_str(" [id=")?;
    line.write_fmt(format_args!("{}", node.id))?;
    line.push_str(", level=")?;
    line.write_fmt(format_args!("{}", node.level))?;

    let metadata = [
        ("icon", node.icon.as_deref()),
        ("class", node.css_class.as_deref()),
    ];
    for (key, value) in metadata
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key, value)))
    {
        push_wrapped_field(line, ", ", key, value)?;
    }
    line.push_str("]")?;
    if let Some(description) = node.description.as_deref() {
        push_wrapped_field(line, " ", "description", description)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::{AsciiResourceLimitId, AsciiResourcePolicy};
    use merman_model::OperationControl;
    use merman_model::resources::ResourceProfile;

    const DEEP_NESTING: usize = 256;

    fn node(id: i64, name: &str, children: Vec<TreeViewNode>) -> TreeViewNode {
        TreeViewNode {
            id,
            level: id - 1,
            name: name.to_string(),
            children,
            ..Default::default()
        }
    }

    fn chain(depth: usize) -> TreeViewDiagramModel {
        let mut current = node(depth as i64, "leaf", Vec::new());
        for level in (1..depth).rev() {
            current = node(level as i64, &format!("level-{level}"), vec![current]);
        }
        TreeViewDiagramModel {
            root: node(0, "/", vec![current]),
            ..Default::default()
        }
    }

    fn policy_with_nesting_limit(limit: usize) -> AsciiResourcePolicy {
        AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(AsciiResourceLimitId::MaxNestingDepth, limit)
            .expect("positive nesting limit")
    }

    #[test]
    fn tree_view_accepts_exact_nesting_limit() {
        let options = AsciiRenderOptions::ascii();
        let resources = policy_with_nesting_limit(DEEP_NESTING);
        let control = OperationControl::new();
        let rendered = render_tree_view_diagram(
            &chain(DEEP_NESTING),
            &options,
            AsciiExecution::new(&control, &resources),
        )
        .expect("deep nesting equal to the limit should render iteratively");

        assert!(rendered.contains("leaf"));
    }

    #[test]
    fn tree_view_rejects_limit_minus_one_before_descending() {
        let options = AsciiRenderOptions::ascii();
        let resources = policy_with_nesting_limit(DEEP_NESTING - 1);
        let control = OperationControl::new();
        let error = render_tree_view_diagram(
            &chain(DEEP_NESTING),
            &options,
            AsciiExecution::new(&control, &resources),
        )
        .expect_err("deep nesting above the limit should fail before the final descent");

        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxNestingDepth
                    && details.actual == DEEP_NESTING
                    && details.max == DEEP_NESTING - 1
        ));
    }

    #[test]
    fn tree_view_rejects_duplicate_node_ids_before_rendering() {
        let model = TreeViewDiagramModel {
            root: node(
                0,
                "/",
                vec![node(1, "first", Vec::new()), node(1, "second", Vec::new())],
            ),
            ..Default::default()
        };

        let options = AsciiRenderOptions::ascii();
        let resources = AsciiResourcePolicy::default();
        let control = OperationControl::new();
        let error =
            render_tree_view_diagram(&model, &options, AsciiExecution::new(&control, &resources))
                .expect_err("duplicate public node identities must not be rendered ambiguously");

        assert_eq!(
            error,
            AsciiError::UnsupportedFeature {
                diagram_type: "treeView",
                feature: "duplicate node ids",
            }
        );
    }
}
