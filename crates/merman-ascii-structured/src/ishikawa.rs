use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::ishikawa::IshikawaDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    visual(model, options, &ctx.execution).map(RenderedPrimary::diagrammatic)
}

use merman_ascii_core::{
    AsciiColorRole as Role,
    canvas::Canvas,
    primitives::{Glyphs, label},
};
pub fn render_fallback(model: &IshikawaDiagramModel, ctx: FallbackContext<'_>) -> Result<String> {
    let mut doc = ctx.reading()?;
    if let Some(title) = &model.title {
        doc.title(title)?;
    }
    if let Some(root) = model.root {
        let mut stack = vec![(root, 0)];
        while let Some((index, depth)) = stack.pop() {
            let node = &model.nodes[index];
            doc.indented(depth, &node.text)?;
            for &child in node.children.iter().rev() {
                stack.push((child, depth + 1));
            }
        }
    }
    doc.finish()
}
fn visual(
    model: &IshikawaDiagramModel,
    options: &AsciiRenderOptions,
    execution: &AsciiExecution<'_>,
) -> Result<String> {
    let resources = execution.new_resource_context(OperationPhase::Layout);
    let glyphs = Glyphs::new(options);
    let profile = options.terminal_width_profile;
    let Some(root) = model.root else {
        return Ok(String::new());
    };
    validate_ishikawa_model(model, root, &resources, *execution)?;
    let effect = &model.nodes[root];
    let name = crate::safe_text::SafeTextLine::try_from_raw(&effect.text, profile, &resources)?;
    let mut upper = 0;
    let mut lower = 0;
    let mut ribs = Vec::new();
    let mut widths = Vec::new();
    for (index, &category) in effect.children.iter().enumerate() {
        let mut stack = vec![(category, 0usize)];
        let mut lines = Vec::new();
        let mut span = 0;
        while let Some((id, depth)) = stack.pop() {
            let node = &model.nodes[id];
            resources.charge_layout_work(depth + 1)?;
            for text in label::wrap(&node.text, 28, options, &resources)? {
                let indent = depth.saturating_sub(1) * 2;
                span = span.max(indent + label::width(&text, options));
                lines.push((indent, text));
            }
            for &child in node.children.iter().rev() {
                stack.push((child, depth + 1));
            }
        }
        let size = span + lines.len() + 4;
        if index % 2 == 0 {
            upper = upper.max(lines.len());
            widths.push(size);
        } else {
            lower = lower.max(lines.len());
            widths[index / 2] = widths[index / 2].max(size);
        }
        ribs.push(lines);
    }
    let mut end = 3;
    for &width in &widths {
        end = resources.checked_grid_add(end, width)?;
    }
    let title = if let Some(title) = model.title.as_deref().filter(|title| *title != effect.text) {
        label::wrap(title, end + name.width() + 4, options, &resources)?
    } else {
        Vec::new()
    };
    let axis = title.len() + upper;
    let width = end + name.width() + 4;
    let height = axis + 1 + lower;
    execution.admit_primary_extent(width, height, profile)?;
    let mut canvas = Canvas::try_with_controlled_resources(width, height, profile, &resources)?;
    for (row, line) in title.iter().enumerate() {
        canvas.write_text_role(0, row, line, Role::Title)?;
    }
    for col in 0..end {
        canvas.try_set_role(col, axis, glyphs.horizontal, Role::ChartAxis)?;
    }
    canvas.try_set_role(end, axis, glyphs.arrows[2], Role::EdgeArrow)?;
    canvas.write_text_role(end + 2, axis, &format!("[{}]", name.as_str()), Role::Title)?;
    let mut origin = 0;
    for (index, lines) in ribs.iter().enumerate() {
        let above = index % 2 == 0;
        let role = Role::ChartSeries(index);
        let joint = origin + lines.len();
        canvas.try_set_role(
            joint,
            axis,
            if canvas.get(joint, axis) != Some(glyphs.horizontal) {
                glyphs.cross
            } else if above {
                glyphs.tees[3]
            } else {
                glyphs.tees[1]
            },
            role,
        )?;
        for (row, (indent, text)) in lines.iter().enumerate() {
            let x = origin + row;
            let y = if above {
                axis - lines.len() + row
            } else {
                axis + lines.len() - row
            };
            canvas.try_set_role(x, y, if above { '\\' } else { '/' }, role)?;
            for col in x + 1..x + 3 + indent {
                canvas.try_set_role(col, y, glyphs.horizontal, role)?;
            }
            canvas.write_text_role(
                x + 4 + indent,
                y,
                text,
                if row == 0 { role } else { Role::Text },
            )?;
        }
        if !above {
            origin += widths[index / 2];
        }
    }
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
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
