use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::railroad::RailroadDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    crate::render_railroad_model(model, options, &ctx.execution).map(RenderedPrimary::structured)
}

pub fn render_fallback(
    _model: &merman_model::families::railroad::RailroadDiagramModel,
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
use merman_model::OperationPhase;
use merman_model::families::railroad::{
    RailroadAstNode, RailroadDiagramModel, RailroadRepeatBound,
};

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_railroad_diagram(
    model: &RailroadDiagramModel,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let layout_resources = execution.new_resource_context(OperationPhase::Layout);
    let mut document = BudgetedTextDocument::from_resources(layout_resources, options);
    let chars = TreeOutlineChars::from_options(options);
    execution.rebind_resource_context(document.resources_mut(), OperationPhase::Emit);

    push_optional_document_field(&mut document, "title", model.title.as_deref())?;
    push_optional_document_field(&mut document, "accTitle", model.acc_title.as_deref())?;
    push_optional_document_field(&mut document, "accDescr", model.acc_descr.as_deref())?;
    execution.checkpoint(OperationPhase::Emit)?;

    let mut outline = TreeOutlineBuffers::new();
    let mut stack = Vec::new();
    for rule in &model.rules {
        execution.checkpoint(OperationPhase::Emit)?;
        document.resources_mut().charge_layout_work(1)?;
        document.push_wrapped_prefixed_line_with("", "  ", SUMMARY_WRAP_WIDTH, |line| {
            line.push_str("rule ")?;
            push_wrapped_field(line, "", "name", &rule.name)
        })?;

        debug_assert!(stack.is_empty());
        outline.clear();
        render_ast(
            &rule.definition,
            &chars,
            &mut outline,
            &mut stack,
            &mut document,
            options,
            execution,
        )?;
    }

    document.finish_with_execution(execution)
}

enum RailroadFrame<'a> {
    Enter(RailroadEnterFrame<'a>),
    Exit(usize),
}

struct RailroadEnterFrame<'a> {
    node: &'a RailroadAstNode,
    is_last: bool,
    is_separator: bool,
    depth: usize,
}

fn render_ast<'a>(
    root: &'a RailroadAstNode,
    chars: &TreeOutlineChars,
    outline: &mut TreeOutlineBuffers,
    stack: &mut Vec<RailroadFrame<'a>>,
    document: &mut BudgetedTextDocument,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    push_enter_frame(
        stack,
        RailroadEnterFrame {
            node: root,
            is_last: true,
            is_separator: false,
            depth: 0,
        },
        document.resources_mut(),
    )?;

    while let Some(frame) = stack.pop() {
        match frame {
            RailroadFrame::Exit(prev_prefix_len) => {
                outline.truncate_prefix(prev_prefix_len);
            }
            RailroadFrame::Enter(enter) => {
                execution.checkpoint(OperationPhase::Emit)?;
                document.resources_mut().charge_layout_work(1)?;
                let branch = if enter.is_last {
                    chars.last_branch
                } else {
                    chars.branch
                };
                outline.push_wrapped_line(Some(branch), document, options, |line, _| {
                    if enter.is_separator {
                        line.push_str("separator: ")?;
                    }
                    write_ast_node(line, enter.node)
                })?;

                if !has_children(enter.node) {
                    continue;
                }
                let child_depth = enter.depth.checked_add(1).ok_or_else(|| {
                    document
                        .resources_mut()
                        .policy()
                        .overflow(AsciiResourceLimitId::MaxNestingDepth)
                })?;
                document.resources_mut().check_nesting_depth(child_depth)?;
                let prev_prefix_len = outline.prefix_len();
                outline.push_segment(
                    if enter.is_last {
                        chars.child_empty
                    } else {
                        chars.child_continue
                    },
                    document.resources_mut(),
                )?;
                push_exit_frame(stack, prev_prefix_len, document.resources_mut())?;
                push_children(
                    stack,
                    enter.node,
                    child_depth,
                    document.resources_mut(),
                    execution,
                )?;
            }
        }
    }

    Ok(())
}

fn has_children(node: &RailroadAstNode) -> bool {
    match node {
        RailroadAstNode::Sequence { elements, .. } => !elements.is_empty(),
        RailroadAstNode::Choice { alternatives, .. } => !alternatives.is_empty(),
        RailroadAstNode::Optional { .. } | RailroadAstNode::Repetition { .. } => true,
        RailroadAstNode::Terminal { .. }
        | RailroadAstNode::NonTerminal { .. }
        | RailroadAstNode::Special { .. } => false,
    }
}

fn push_children<'a>(
    stack: &mut Vec<RailroadFrame<'a>>,
    node: &'a RailroadAstNode,
    child_depth: usize,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    match node {
        RailroadAstNode::Sequence {
            elements: children, ..
        }
        | RailroadAstNode::Choice {
            alternatives: children,
            ..
        } => {
            for (index, child) in children.iter().enumerate().rev() {
                execution.checkpoint(OperationPhase::Emit)?;
                push_enter_frame(
                    stack,
                    RailroadEnterFrame {
                        node: child,
                        is_last: index + 1 == children.len(),
                        is_separator: false,
                        depth: child_depth,
                    },
                    resources,
                )?;
            }
        }
        RailroadAstNode::Optional { element, .. } => {
            push_enter_frame(
                stack,
                RailroadEnterFrame {
                    node: element.as_ref(),
                    is_last: true,
                    is_separator: false,
                    depth: child_depth,
                },
                resources,
            )?;
        }
        RailroadAstNode::Repetition {
            element, separator, ..
        } => {
            if let Some(separator) = separator.as_deref() {
                push_enter_frame(
                    stack,
                    RailroadEnterFrame {
                        node: separator,
                        is_last: true,
                        is_separator: true,
                        depth: child_depth,
                    },
                    resources,
                )?;
                push_enter_frame(
                    stack,
                    RailroadEnterFrame {
                        node: element.as_ref(),
                        is_last: false,
                        is_separator: false,
                        depth: child_depth,
                    },
                    resources,
                )?;
            } else {
                push_enter_frame(
                    stack,
                    RailroadEnterFrame {
                        node: element.as_ref(),
                        is_last: true,
                        is_separator: false,
                        depth: child_depth,
                    },
                    resources,
                )?;
            }
        }
        RailroadAstNode::Terminal { .. }
        | RailroadAstNode::NonTerminal { .. }
        | RailroadAstNode::Special { .. } => {}
    }
    Ok(())
}

fn push_enter_frame<'a>(
    stack: &mut Vec<RailroadFrame<'a>>,
    frame: RailroadEnterFrame<'a>,
    resources: &mut ResourceContext,
) -> Result<()> {
    resources.check_nesting_depth(frame.depth)?;
    resources.charge_layout_work(1)?;
    stack
        .try_reserve(1)
        .map_err(|_| AsciiError::AllocationFailed {
            phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
        })?;
    stack.push(RailroadFrame::Enter(frame));
    Ok(())
}

fn push_exit_frame(
    stack: &mut Vec<RailroadFrame<'_>>,
    prev_prefix_len: usize,
    resources: &mut ResourceContext,
) -> Result<()> {
    resources.charge_layout_work(1)?;
    stack
        .try_reserve(1)
        .map_err(|_| AsciiError::AllocationFailed {
            phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
        })?;
    stack.push(RailroadFrame::Exit(prev_prefix_len));
    Ok(())
}

fn write_ast_node(line: &mut BudgetedWrappedText<'_>, node: &RailroadAstNode) -> Result<()> {
    match node {
        RailroadAstNode::Terminal { value, .. } => {
            line.push_str("terminal ")?;
            push_wrapped_field(line, "", "value", value)
        }
        RailroadAstNode::NonTerminal { name, .. } => {
            line.push_str("nonterminal ")?;
            push_wrapped_field(line, "", "name", name)
        }
        RailroadAstNode::Sequence { .. } => line.push_str("sequence"),
        RailroadAstNode::Choice { .. } => line.push_str("choice"),
        RailroadAstNode::Optional { .. } => line.push_str("optional"),
        RailroadAstNode::Repetition { min, max, .. } => {
            line.push_str("repetition min=")?;
            write_repeat_bound(line, *min)?;
            line.push_str(" max=")?;
            write_repeat_bound(line, *max)
        }
        RailroadAstNode::Special { text, .. } => {
            line.push_str("special ")?;
            push_wrapped_field(line, "", "text", text)
        }
    }
}

fn write_repeat_bound(
    line: &mut BudgetedWrappedText<'_>,
    bound: RailroadRepeatBound,
) -> Result<()> {
    if bound.is_infinite() {
        return line.push_str("*");
    }
    let value = bound.as_f64();
    let u64_exclusive_upper = (1u128 << 64) as f64;
    if (0.0..u64_exclusive_upper).contains(&value) && value.fract() == 0.0 {
        line.write_fmt(format_args!("{}", value as u64))
    } else {
        write_f64(line, value)
    }
}

fn write_f64(line: &mut BudgetedWrappedText<'_>, value: f64) -> Result<()> {
    if value.is_nan() {
        line.push_str("NaN")
    } else if value.is_infinite() {
        line.push_str(if value.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        })
    } else {
        line.write_fmt(format_args!("{value}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::AsciiResourcePolicy;
    use merman_model::SourceSpan;
    use merman_model::families::railroad::RailroadRuleModel;
    use merman_model::resources::ResourceProfile;

    fn span() -> SourceSpan {
        SourceSpan::new(0, 0)
    }

    fn terminal(value: &str) -> RailroadAstNode {
        RailroadAstNode::Terminal {
            value: value.to_string(),
            span: span(),
            selection: span(),
        }
    }

    #[test]
    fn renders_all_ast_variants_and_separator() {
        let model = RailroadDiagramModel {
            title: Some("Grammar".to_string()),
            acc_title: Some("Grammar Rules".to_string()),
            acc_descr: Some("List syntax".to_string()),
            rules: vec![RailroadRuleModel {
                name: "list".to_string(),
                definition: RailroadAstNode::Sequence {
                    elements: vec![
                        RailroadAstNode::Repetition {
                            element: Box::new(RailroadAstNode::NonTerminal {
                                name: "item".to_string(),
                                span: span(),
                                selection: span(),
                            }),
                            min: RailroadRepeatBound::ONE,
                            max: RailroadRepeatBound::INFINITY,
                            separator: Some(Box::new(terminal(","))),
                            span: span(),
                        },
                        RailroadAstNode::Choice {
                            alternatives: vec![
                                RailroadAstNode::Optional {
                                    element: Box::new(terminal(";")),
                                    span: span(),
                                },
                                RailroadAstNode::Special {
                                    text: "EOF".to_string(),
                                    span: span(),
                                    selection: span(),
                                },
                            ],
                            span: span(),
                        },
                        RailroadAstNode::Repetition {
                            element: Box::new(terminal("x")),
                            min: RailroadRepeatBound::ZERO,
                            max: RailroadRepeatBound::from(3u64),
                            separator: None,
                            span: span(),
                        },
                    ],
                    span: span(),
                },
            }],
        };

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let rendered = render_railroad_diagram(&model, &options, AsciiExecution::for_test(&policy))
            .expect("railroad diagram should render");

        assert!(rendered.contains("title(bytes=7)=\"Grammar\""));
        assert!(rendered.contains("rule name(bytes=4)=\"list\""));
        assert!(rendered.contains("\\-- sequence"));
        assert!(rendered.contains("repetition min=1 max=*"));
        assert!(rendered.contains("nonterminal name(bytes=4)=\"item\""));
        assert!(rendered.contains("separator: terminal value(bytes=1)=\",\""));
        assert!(rendered.contains("choice"));
        assert!(rendered.contains("optional"));
        assert!(rendered.contains("special text(bytes=3)=\"EOF\""));
        assert!(rendered.contains("repetition min=0 max=3"));
    }

    #[test]
    fn enforces_nesting_depth_iteratively() {
        const DEEP_NESTING: usize = 256;
        let mut node = terminal("leaf");
        for _ in 0..DEEP_NESTING {
            node = RailroadAstNode::Optional {
                element: Box::new(node),
                span: span(),
            };
        }
        let model = RailroadDiagramModel {
            title: None,
            acc_title: None,
            acc_descr: None,
            rules: vec![RailroadRuleModel {
                name: "deep".to_string(),
                definition: node,
            }],
        };
        let options = AsciiRenderOptions::ascii();

        let exact = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(AsciiResourceLimitId::MaxNestingDepth, DEEP_NESTING)
            .expect("positive nesting limit");
        let rendered = render_railroad_diagram(&model, &options, AsciiExecution::for_test(&exact))
            .expect("nesting equal to limit should succeed iteratively");
        assert!(rendered.contains("terminal value(bytes=4)=\"leaf\""));

        let below = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(AsciiResourceLimitId::MaxNestingDepth, DEEP_NESTING - 1)
            .expect("positive nesting limit");
        let error = render_railroad_diagram(&model, &options, AsciiExecution::for_test(&below))
            .expect_err("nesting above limit should fail");
        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxNestingDepth
                    && details.actual == DEEP_NESTING
                    && details.max == DEEP_NESTING - 1
        ));
    }
}
