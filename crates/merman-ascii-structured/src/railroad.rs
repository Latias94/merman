use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::railroad::RailroadDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    visual(model, options, &ctx.execution).map(RenderedPrimary::diagrammatic)
}

use crate::safe_text::SafeTextLine;
use RailroadAstNode as Node;
use merman_ascii_core::{AsciiColorRole as Role, canvas::Canvas, primitives::Glyphs};
struct Track<'a> {
    node: &'a Node,
    children: std::ops::Range<usize>,
    width: usize,
    above: usize,
    below: usize,
    text: String,
    depth: usize,
}
impl<'a> Track<'a> {
    fn new(node: &'a Node, depth: usize) -> Self {
        Self {
            node,
            children: 0..0,
            width: 1,
            above: 0,
            below: 0,
            text: String::new(),
            depth,
        }
    }
}
fn bounds(min: RailroadRepeatBound, max: RailroadRepeatBound) -> String {
    let upper = if max.is_infinite() {
        "*".into()
    } else {
        max.as_f64().to_string()
    };
    format!("{}..{upper}", min.as_f64())
}
fn plan<'a>(
    node: &'a Node,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
) -> Result<Vec<Track<'a>>> {
    let mut tracks = vec![Track::new(node, 1)];
    let mut index = 0;
    while index < tracks.len() {
        let depth = tracks[index].depth;
        resources.check_nesting_depth(depth)?;
        resources.charge_layout_work(1)?;
        let start = tracks.len();
        let node = tracks[index].node;
        let mut add = |child: &'a Node| -> Result<()> {
            resources.charge_layout_work(1)?;
            tracks.push(Track::new(child, depth + 1));
            Ok(())
        };
        match node {
            Node::Sequence { elements, .. }
            | Node::Choice {
                alternatives: elements,
                ..
            } => {
                for child in elements {
                    add(child)?;
                }
            }
            Node::Optional { element, .. } => add(element)?,
            Node::Repetition {
                element, separator, ..
            } => {
                add(element)?;
                if let Some(separator) = separator {
                    add(separator)?;
                }
            }
            _ => {}
        }
        tracks[index].children = start..tracks.len();
        index += 1;
    }
    for index in (0..tracks.len()).rev() {
        let children = &tracks[tracks[index].children.clone()];
        let mut width = 1;
        let mut above = 0;
        let mut below = 0;
        let mut text = String::new();
        match tracks[index].node {
            Node::Terminal { value, .. }
            | Node::NonTerminal { name: value, .. }
            | Node::Special { text: value, .. } => {
                let label =
                    SafeTextLine::try_from_raw(value, options.terminal_width_profile, resources)?;
                text = label.as_str().to_owned();
                width = label.width() + 4;
                above = 1;
                below = 1;
            }
            Node::Sequence { .. } => {
                for child in children {
                    width = resources.checked_grid_add(width, child.width + 2)?;
                    above = above.max(child.above);
                    below = below.max(child.below);
                }
                width = width.saturating_sub(3).max(1);
            }
            Node::Choice { .. } | Node::Optional { .. } | Node::Repetition { .. } => {
                if let Some(first) = children.first() {
                    above = first.above;
                    below = first.below;
                    width = first.width;
                    for child in &children[1..] {
                        width = width.max(child.width);
                        below = resources.checked_grid_add(below, child.above + child.below + 2)?;
                    }
                }
                match tracks[index].node {
                    Node::Optional { .. } => above += 2,
                    Node::Repetition { min, max, .. } => {
                        if min.as_f64() == 0.0 {
                            above += 2;
                        }
                        if children.len() == 1 {
                            below += 2;
                        }
                        if !max.is_infinite() || min.as_f64() > 1.0 {
                            text = bounds(*min, *max);
                            width = width.max(text.len() + 2);
                            below += 1;
                        }
                    }
                    _ => {}
                }
                width += 6;
            }
        }
        resources.grid_extent(width, above + below + 1)?;
        let track = &mut tracks[index];
        track.width = width;
        track.above = above;
        track.below = below;
        track.text = text;
    }
    Ok(tracks)
}

pub fn render_fallback(model: &RailroadDiagramModel, ctx: FallbackContext<'_>) -> Result<String> {
    let resources = ctx
        .family
        .execution
        .new_resource_context(OperationPhase::Layout);
    let mut doc = ctx.reading()?;
    if let Some(title) = &model.title {
        doc.title(title)?;
    }
    for rule in &model.rules {
        doc.line(&format!("{} =", rule.name))?;
        let tracks = plan(&rule.definition, &ctx.family.policies.options, &resources)?;
        let mut stack = vec![(0, false)];
        while let Some((index, separator)) = stack.pop() {
            let track = &tracks[index];
            let description = match track.node {
                Node::Terminal { .. } => format!("{:?}", track.text),
                Node::NonTerminal { .. } | Node::Special { .. } => track.text.clone(),
                Node::Sequence { .. } => "Sequence".into(),
                Node::Choice { .. } => "One of".into(),
                Node::Optional { .. } => "Optional".into(),
                Node::Repetition { min, max, .. } => format!("Repeat {}", bounds(*min, *max)),
            };
            if separator {
                doc.indented(track.depth, &format!("Separator {description}"))?;
            } else {
                doc.indented(track.depth, &description)?;
            }
            for child in track.children.clone().rev() {
                stack.push((
                    child,
                    matches!(track.node, Node::Repetition { .. }) && child != track.children.start,
                ));
            }
        }
    }
    doc.finish()
}

fn visual(
    model: &RailroadDiagramModel,
    options: &AsciiRenderOptions,
    execution: &AsciiExecution<'_>,
) -> Result<String> {
    let resources = execution.new_resource_context(OperationPhase::Layout);
    let glyphs = Glyphs::new(options);
    let profile = options.terminal_width_profile;
    let title = model
        .title
        .as_deref()
        .map(|text| SafeTextLine::try_from_raw(text, profile, &resources))
        .transpose()?;
    let mut height = usize::from(title.is_some());
    let mut width = title.as_ref().map_or(1, SafeTextLine::width);
    let mut rules = Vec::new();
    for rule in &model.rules {
        let tracks = plan(&rule.definition, options, &resources)?;
        let name = SafeTextLine::try_from_raw(&rule.name, profile, &resources)?;
        width = width.max(resources.checked_grid_add(name.width() + 7, tracks[0].width)?);
        let entry = height + tracks[0].above;
        height = resources.checked_grid_add(entry, tracks[0].below + 2)?;
        rules.push((name, tracks, entry));
    }
    height = height.saturating_sub(1).max(1);
    execution.admit_primary_extent(width, height, profile)?;
    resources.charge_layout_work_product(width, height)?;
    let mut canvas = Canvas::try_with_controlled_resources(width, height, profile, &resources)?;
    if let Some(title) = title {
        canvas.write_text_role(0, 0, title.as_str(), Role::Title)?;
    }
    for (name, tracks, entry) in rules {
        let start = name.width() + 3;
        let exit = start + 3 + tracks[0].width;
        canvas.write_text_role(0, entry, &format!("{} = ", name.as_str()), Role::Section)?;
        for col in [start, exit] {
            canvas.try_set_role(col, entry, glyphs.markers[0], Role::StatusEmphasis)?;
        }
        for col in [start + 1, exit - 1] {
            canvas.try_set_role(col, entry, glyphs.horizontal, Role::EdgeLine)?;
        }
        let mut stack = vec![(0, start + 2, entry)];
        while let Some((index, x, y)) = stack.pop() {
            let track = &tracks[index];
            resources.charge_layout_work(track.width)?;
            let right = x + track.width - 1;
            let edge = Role::EdgeLine;
            match track.node {
                Node::Terminal { .. } | Node::Special { .. } | Node::NonTerminal { .. } => {
                    let rounded = matches!(track.node, Node::Terminal { .. });
                    let corners = if rounded {
                        glyphs.rounded
                    } else {
                        glyphs.sharp
                    };
                    for (row, offset) in [(y - 1, 0), (y + 1, 2)] {
                        canvas.try_set_role(x, row, corners[offset], Role::NodeBorder)?;
                        canvas.try_set_role(right, row, corners[offset + 1], Role::NodeBorder)?;
                        for col in x + 1..right {
                            canvas.try_set_role(col, row, glyphs.horizontal, Role::NodeBorder)?;
                        }
                    }
                    let ports = if glyphs.horizontal == '-' {
                        ['|', '|']
                    } else {
                        ['┤', '├']
                    };
                    canvas.try_set_role(x, y, ports[0], Role::NodeBorder)?;
                    canvas.try_set_role(right, y, ports[1], Role::NodeBorder)?;
                    canvas.write_text_role(
                        x + 2,
                        y,
                        &track.text,
                        if rounded {
                            Role::StatusEmphasis
                        } else {
                            Role::Text
                        },
                    )?;
                }
                Node::Sequence { .. } => {
                    let mut col = x;
                    for child in track.children.clone() {
                        if col > x {
                            for offset in 0..2 {
                                canvas.try_set_role(col + offset, y, glyphs.horizontal, edge)?;
                            }
                            col += 2;
                        }
                        stack.push((child, col, y));
                        col += tracks[child].width;
                    }
                    if track.children.is_empty() {
                        canvas.try_set_role(x, y, glyphs.horizontal, edge)?;
                    }
                }
                _ => {
                    let repeat = matches!(track.node, Node::Repetition { .. });
                    let bypass = matches!(track.node, Node::Optional { .. })
                        || matches!(track.node,Node::Repetition{min,..}if min.as_f64()==0.0);
                    let mut paths = Vec::new();
                    if bypass {
                        paths.push((y - track.above, None));
                    }
                    let mut row = y;
                    for child in track.children.clone() {
                        if child != track.children.start {
                            row += tracks[child - 1].below + tracks[child].above + 2;
                        }
                        paths.push((row, Some(child)));
                    }
                    if repeat && track.children.len() == 1 {
                        paths.push((row + tracks[track.children.start].below + 2, None));
                    }
                    if paths.is_empty() {
                        paths.push((y, None));
                    }
                    let top = paths[0].0;
                    let bottom = paths[paths.len() - 1].0;
                    for row in top..=bottom {
                        for col in [x + 1, right - 1] {
                            canvas.try_set_role(col, row, glyphs.vertical, edge)?;
                        }
                    }
                    for (row, child) in paths {
                        resources.charge_layout_work(track.width)?;
                        for col in x + 1..right {
                            canvas.try_set_role(col, row, glyphs.horizontal, edge)?;
                        }
                        let (left_joint, right_joint) = if row == y {
                            for col in [x, right] {
                                canvas.try_set_role(col, row, glyphs.horizontal, edge)?;
                            }
                            let joint = if top == bottom {
                                glyphs.horizontal
                            } else if row == top {
                                glyphs.tees[1]
                            } else if row == bottom {
                                glyphs.tees[3]
                            } else {
                                glyphs.cross
                            };
                            (joint, joint)
                        } else if row == top {
                            (glyphs.rounded[0], glyphs.rounded[1])
                        } else if row == bottom {
                            (glyphs.rounded[2], glyphs.rounded[3])
                        } else {
                            (glyphs.tees[0], glyphs.tees[2])
                        };
                        canvas.try_set_role(x + 1, row, left_joint, edge)?;
                        canvas.try_set_role(right - 1, row, right_joint, edge)?;
                        if repeat && row > y {
                            canvas.try_set_role(x + 2, row, glyphs.arrows[0], Role::EdgeArrow)?;
                        }
                        if let Some(child) = child {
                            let start = x + (track.width - tracks[child].width) / 2;
                            for col in start..start + tracks[child].width {
                                canvas.try_set_role(col, row, ' ', Role::Text)?;
                            }
                            stack.push((child, start, row));
                        }
                    }
                    if !track.text.is_empty() {
                        canvas.write_text_role(
                            x + 3,
                            y + track.below,
                            &track.text,
                            Role::EdgeLabel,
                        )?;
                    }
                }
            }
        }
    }
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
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
