use merman_model::families::railroad::{
    MAX_RAILROAD_EXPR_DEPTH, RailroadAstNode, RailroadDiagramModel, RailroadRepeatBound,
    RailroadRuleModel,
};
use merman_render_core::{
    Bounds, Error, Result,
    text::{TextMeasurer, TextStyle},
};

use super::{
    RailroadDiagramLayout, RailroadElementLayout, RailroadPathLayout, RailroadRuleLayout,
    RailroadStyle, RailroadWork,
};

pub(super) struct ExprLayout {
    width: f64,
    height: f64,
    pub(super) up: f64,
    down: f64,
    pub(super) render_node: RailroadRenderNode,
}

#[derive(Debug)]
pub(super) struct RailroadRenderDefinition {
    pub(super) node: RailroadRenderNode,
    pub(super) up: f64,
    #[cfg(feature = "native-compact")]
    pub(super) rule_name_metrics: (f64, f64),
    #[cfg(feature = "native-compact")]
    pub(super) connector_commands: [Vec<RailroadPathCommand>; 2],
}

#[derive(Debug)]
pub(super) enum RailroadRenderNode {
    Group {
        class: &'static str,
        transform: Option<(f64, f64)>,
        children: Vec<RailroadRenderNode>,
    },
    Element {
        layout: RailroadElementLayout,
        transform: Option<(f64, f64)>,
        #[cfg(feature = "native-compact")]
        text_metrics: (f64, f64),
    },
    Path(RailroadRenderPath),
}

impl RailroadRenderNode {
    fn set_transform(&mut self, x: f64, y: f64) -> Result<()> {
        check_finite([x, y])?;
        match self {
            Self::Group { transform, .. } | Self::Element { transform, .. } => {
                *transform = Some((x, y));
            }
            Self::Path(path) => {
                path.layout.x = x;
                path.layout.y = y;
            }
        }
        Ok(())
    }
}

fn rendered_children(node: &RailroadAstNode) -> &[RailroadAstNode] {
    match node {
        RailroadAstNode::Sequence { elements, .. } => elements,
        RailroadAstNode::Choice { alternatives, .. } => alternatives,
        RailroadAstNode::Optional { element, .. } | RailroadAstNode::Repetition { element, .. } => {
            std::slice::from_ref(element.as_ref())
        }
        _ => &[],
    }
}

pub(super) fn preflight_railroad_model(
    model: &RailroadDiagramModel,
    work: &RailroadWork<'_>,
) -> Result<()> {
    work.charge(0)?;
    model
        .validate_railroad_nesting_depth_with(MAX_RAILROAD_EXPR_DEPTH, || work.charge(1))?
        .map_err(|error| Error::InvalidModel {
            message: error.to_string(),
        })
}

pub(super) fn check_finite<const COUNT: usize>(values: [f64; COUNT]) -> Result<()> {
    if values.into_iter().all(f64::is_finite) {
        Ok(())
    } else {
        Err(non_finite_geometry())
    }
}

fn non_finite_geometry() -> Error {
    Error::InvalidModel {
        message: "railroad geometry contains a non-finite dimension or coordinate".to_owned(),
    }
}

pub(super) fn validate_style_geometry(style: &RailroadStyle) -> Result<()> {
    check_finite([
        style.padding * 2.0,
        style.vertical_separation,
        style.horizontal_separation,
        style.arc_radius * 4.0,
        style.font_size,
        style.terminal_radius,
        style.stroke_width,
        style.connector_width.unwrap_or_default(),
        style.marker_radius,
    ])
}

pub(super) fn validate_rule_geometry(rule: &RailroadRuleLayout) -> Result<()> {
    check_finite([
        rule.x,
        rule.y,
        rule.width,
        rule.height,
        rule.baseline_y,
        rule.name_width,
        rule.definition_x,
        rule.start_marker_x,
        rule.end_marker_x,
        rule.marker_radius,
    ])
}

/// Lays out a typed Railroad diagram using the caller's raw SVG text bbox measurements.
pub(super) fn layout_railroad_diagram_typed(
    model: &RailroadDiagramModel,
    diagram_type: &str,
    style: &RailroadStyle,
    work: &RailroadWork<'_>,
    retain_definitions: bool,
) -> Result<(RailroadDiagramLayout, Vec<RailroadRenderDefinition>)> {
    preflight_railroad_model(model, work)?;
    validate_style_geometry(style)?;
    let mut y = style.padding;
    let mut max_width: f64 = 0.0;
    let mut rules = Vec::new();
    let mut render_definitions = Vec::new();

    for rule in &model.rules {
        let (rule_layout, render_definition) = layout_rule(rule, y, style, work)?;
        y += rule_layout.height + style.vertical_separation;
        check_finite([y])?;
        max_width = max_width.max(rule_layout.width);
        rules.push(rule_layout);
        if retain_definitions {
            render_definitions.push(render_definition);
        }
    }

    let width = if rules.is_empty() {
        200.0
    } else {
        max_width + style.padding * 2.0
    };
    let height = if rules.is_empty() {
        100.0
    } else {
        y + style.padding
    };

    check_finite([width, height])?;
    Ok((
        RailroadDiagramLayout {
            bounds: Some(Bounds {
                min_x: 0.0,
                min_y: 0.0,
                max_x: width,
                max_y: height,
            }),
            diagram_type: normalized_railroad_diagram_type(diagram_type).to_string(),
            width,
            height,
            use_max_width: style.use_max_width,
            rules,
        },
        render_definitions,
    ))
}

fn normalized_railroad_diagram_type(diagram_type: &str) -> &'static str {
    match diagram_type {
        "railroadEbnf" => "railroadEbnf",
        "railroadAbnf" => "railroadAbnf",
        "railroadPeg" => "railroadPeg",
        _ => "railroad",
    }
}

fn layout_rule(
    rule: &RailroadRuleModel,
    y: f64,
    style: &RailroadStyle,
    work: &RailroadWork<'_>,
) -> Result<(RailroadRuleLayout, RailroadRenderDefinition)> {
    work.charge(1)?;
    let rule_name = format!("{} =", rule.name);
    let rule_name_metrics = measure_text(
        &rule_name,
        style.rule_name_font_family(),
        style.font_size,
        style.rule_name_weight(),
        work.measurer(),
    )?;
    let name_width = rule_name_metrics.0 + 20.0;
    let definition_x = name_width + 20.0;
    let definition = layout_render_definition(&rule.definition, style, work)?;
    let baseline_y = 20.0_f64.max(definition.up);
    let definition_y = baseline_y - definition.up;
    let (elements, mut paths) =
        flatten_definition(&definition.render_node, (definition_x, definition_y), work)?;

    work.charge(2)?;
    let start_path = PathBuilder::new()
        .move_to(name_width + style.marker_radius, baseline_y)
        .line_to(definition_x, baseline_y)
        .build()?;
    let end_path = PathBuilder::new()
        .move_to(definition_x + definition.width, baseline_y)
        .line_to(
            definition_x + definition.width + 10.0 - style.marker_radius,
            baseline_y,
        )
        .build()?;
    paths.extend([start_path.layout, end_path.layout]);

    let layout = RailroadRuleLayout {
        name: rule.name.clone(),
        x: 0.0,
        y,
        width: definition_x + definition.width + 10.0 + style.marker_radius,
        height: 40.0_f64.max(definition_y + definition.height + style.padding * 2.0),
        baseline_y,
        name_width,
        definition_x,
        start_marker_x: name_width,
        end_marker_x: definition_x + definition.width + 10.0,
        marker_radius: style.marker_radius,
        elements,
        paths,
    };
    check_finite([layout.width, layout.height, layout.y, layout.end_marker_x])?;
    Ok((
        layout,
        RailroadRenderDefinition {
            node: definition.render_node,
            up: definition.up,
            #[cfg(feature = "native-compact")]
            rule_name_metrics,
            #[cfg(feature = "native-compact")]
            connector_commands: [start_path.commands, end_path.commands],
        },
    ))
}

pub(super) fn layout_render_definition(
    node: &RailroadAstNode,
    style: &RailroadStyle,
    work: &RailroadWork<'_>,
) -> Result<ExprLayout> {
    let mut stack = vec![(node, rendered_children(node).iter(), 0)];
    let mut layouts = Vec::new();
    while let Some((node, children, start)) = stack.last_mut() {
        if let Some(child) = children.next() {
            stack.push((child, rendered_children(child).iter(), layouts.len()));
            continue;
        }
        work.charge(1)?;
        let layout = match node {
            RailroadAstNode::Terminal { value, .. } => {
                layout_box("terminal", value, style, work.measurer())?
            }
            RailroadAstNode::NonTerminal { name, .. } => {
                layout_box("nonterminal", name, style, work.measurer())?
            }
            RailroadAstNode::Special { text, .. } => {
                layout_box("special", &format!("? {text} ?"), style, work.measurer())?
            }
            RailroadAstNode::Sequence { .. } => {
                layout_sequence(layouts.drain(*start..), style, work)?
            }
            RailroadAstNode::Choice { .. } => layout_choice(layouts.drain(*start..), style, work)?,
            RailroadAstNode::Optional { .. } => {
                layout_optional(layouts.pop().expect("laid out optional body"), style, work)?
            }
            RailroadAstNode::Repetition { min, max, .. } => layout_repetition(
                layouts.pop().expect("laid out repetition body"),
                *min,
                *max,
                style,
                work,
            )?,
        };
        check_finite([layout.width, layout.height, layout.up, layout.down])?;
        layouts.push(layout);
        stack.pop();
    }
    work.charge(0)?;
    Ok(layouts.pop().expect("laid out root expression"))
}

fn layout_box(
    kind: &str,
    label: &str,
    style: &RailroadStyle,
    measurer: &dyn TextMeasurer,
) -> Result<ExprLayout> {
    let font_family = if kind == "terminal" {
        style.terminal_font_family()
    } else {
        &style.font_family
    };
    let (text_width, text_height) =
        measure_text(label, font_family, style.font_size, None, measurer)?;
    let width = text_width + style.padding * 2.0;
    let height = text_height + style.padding * 2.0;
    check_finite([width, height])?;
    let element = RailroadElementLayout {
        kind: kind.to_string(),
        label: label.to_string(),
        x: 0.0,
        y: 0.0,
        width,
        height,
        text_x: width / 2.0,
        text_y: height / 2.0,
    };
    Ok(ExprLayout {
        width,
        height,
        up: height / 2.0,
        down: height / 2.0,
        render_node: RailroadRenderNode::Element {
            layout: element,
            transform: None,
            #[cfg(feature = "native-compact")]
            text_metrics: (text_width, text_height),
        },
    })
}

fn layout_sequence(
    rendered: std::vec::Drain<'_, ExprLayout>,
    style: &RailroadStyle,
    work: &RailroadWork<'_>,
) -> Result<ExprLayout> {
    let child_count = rendered.len();
    if child_count == 0 {
        return Ok(empty_expr());
    }

    let mut width = -0.0;
    let mut up = 0.0_f64;
    let mut down = 0.0_f64;
    for item in rendered.as_slice() {
        work.charge(1)?;
        width += item.width;
        up = up.max(item.up);
        down = down.max(item.down);
    }
    width += (child_count - 1) as f64 * style.horizontal_separation;
    let mut render_children = Vec::new();
    let mut x = 0.0;
    for (idx, mut child) in rendered.enumerate() {
        let has_connector = idx + 1 < child_count;
        work.charge(1 + usize::from(has_connector))?;
        let y = up - child.up;
        let child_width = child.width;
        child.render_node.set_transform(x, y)?;
        render_children.push(child.render_node);
        if has_connector {
            let line_x1 = x + child_width;
            let line_x2 = line_x1 + style.horizontal_separation;
            let path = PathBuilder::new()
                .move_to(line_x1, up)
                .line_to(line_x2, up)
                .build()?;
            render_children.push(RailroadRenderNode::Path(path));
        }
        x += child_width + style.horizontal_separation;
    }
    Ok(ExprLayout {
        width,
        height: up + down,
        up,
        down,
        render_node: RailroadRenderNode::Group {
            class: "railroad-sequence",
            transform: None,
            children: render_children,
        },
    })
}

fn layout_choice(
    rendered: std::vec::Drain<'_, ExprLayout>,
    style: &RailroadStyle,
    work: &RailroadWork<'_>,
) -> Result<ExprLayout> {
    if rendered.as_slice().is_empty() {
        return Ok(empty_expr());
    }

    let mut max_width = 0.0_f64;
    let mut total_height = -0.0;
    for item in rendered.as_slice() {
        work.charge(1)?;
        max_width = max_width.max(item.width);
        total_height += item.height;
    }
    total_height += (rendered.len() - 1) as f64 * style.vertical_separation;
    let arc_radius = style.arc_radius;
    let total_width = max_width + arc_radius * 4.0;
    let center_y = total_height / 2.0;
    let mut render_children = Vec::new();

    let mut y = 0.0;
    for mut child in rendered {
        work.charge(3)?;
        let elem_y = y;
        let elem_center_y = elem_y + child.up;
        let elem_x = arc_radius * 2.0 + (max_width - child.width) / 2.0;
        let is_center = same_layout_coordinate(elem_center_y, center_y);
        let left_path = if is_center {
            PathBuilder::new()
                .move_to(0.0, center_y)
                .line_to(elem_x, elem_center_y)
                .build()?
        } else {
            choice_turn(
                PathBuilder::new().move_to(0.0, center_y),
                [arc_radius, arc_radius * 2.0],
                center_y,
                elem_center_y,
                arc_radius,
            )
            .line_to(elem_x, elem_center_y)
            .build()?
        };
        let right_start = elem_x + child.width;
        let right_lane_x = total_width - arc_radius * 2.0;
        let right_path = if is_center {
            PathBuilder::new()
                .move_to(right_start, elem_center_y)
                .line_to(total_width, center_y)
                .build()?
        } else {
            choice_turn(
                PathBuilder::new()
                    .move_to(right_start, elem_center_y)
                    .line_to(right_lane_x, elem_center_y),
                [total_width - arc_radius, total_width],
                elem_center_y,
                center_y,
                arc_radius,
            )
            .build()?
        };
        child.render_node.set_transform(elem_x, elem_y)?;
        render_children.push(child.render_node);
        render_children.push(RailroadRenderNode::Path(left_path));
        render_children.push(RailroadRenderNode::Path(right_path));
        y += child.height + style.vertical_separation;
    }

    Ok(ExprLayout {
        width: total_width,
        height: total_height,
        up: center_y,
        down: total_height - center_y,
        render_node: RailroadRenderNode::Group {
            class: "railroad-choice",
            transform: None,
            children: render_children,
        },
    })
}

fn choice_turn(
    path: PathBuilder,
    [mid_x, end_x]: [f64; 2],
    from_y: f64,
    to_y: f64,
    radius: f64,
) -> PathBuilder {
    let down = to_y > from_y;
    let half_gap = (to_y - from_y).abs() / 2.0;
    let radius_y = radius.min(half_gap);
    let (first_y, second_y) = if half_gap < radius {
        let middle = from_y.midpoint(to_y);
        (middle, middle)
    } else {
        let step = if down { radius } else { -radius };
        (from_y + step, to_y - step)
    };
    path.arc_to(radius, radius_y, 0.0, false, down, mid_x, first_y)
        .line_to(mid_x, second_y)
        .arc_to(radius, radius_y, 0.0, false, !down, end_x, to_y)
}

fn same_layout_coordinate(left: f64, right: f64) -> bool {
    // Distinct addition orders can drift while still producing the same emitted coordinate.
    left.is_finite() && right.is_finite() && fmt_number(left) == fmt_number(right)
}

fn layout_optional(
    mut inner: ExprLayout,
    style: &RailroadStyle,
    work: &RailroadWork<'_>,
) -> Result<ExprLayout> {
    work.charge(3)?;
    let arc_radius = style.arc_radius;
    let arc_height = arc_radius * 2.0;
    let total_width = inner.width + arc_radius * 4.0;
    let total_height = inner.height + arc_height;
    let elem_x = arc_radius * 2.0;
    let elem_y = arc_height;
    let center_y = elem_y + inner.up;
    inner.render_node.set_transform(elem_x, elem_y)?;

    let lower_path = PathBuilder::new()
        .move_to(0.0, center_y)
        .line_to(arc_radius * 2.0, center_y)
        .build()?;
    let lower_path_2 = PathBuilder::new()
        .move_to(elem_x + inner.width, center_y)
        .line_to(total_width, center_y)
        .build()?;
    let bypass = bypass_path(total_width, center_y, arc_radius)?;
    Ok(ExprLayout {
        width: total_width,
        height: total_height,
        up: center_y,
        down: total_height - center_y,
        render_node: RailroadRenderNode::Group {
            class: "railroad-optional",
            transform: None,
            children: vec![
                inner.render_node,
                RailroadRenderNode::Path(lower_path),
                RailroadRenderNode::Path(lower_path_2),
                RailroadRenderNode::Path(bypass),
            ],
        },
    })
}

fn bypass_path(total_width: f64, center_y: f64, arc_radius: f64) -> Result<RailroadRenderPath> {
    PathBuilder::new()
        .move_to(0.0, center_y)
        .arc_to(
            arc_radius,
            arc_radius,
            0.0,
            false,
            false,
            arc_radius,
            center_y - arc_radius,
        )
        .line_to(arc_radius, arc_radius)
        .arc_to(
            arc_radius,
            arc_radius,
            0.0,
            false,
            true,
            arc_radius * 2.0,
            0.0,
        )
        .line_to(total_width - arc_radius * 2.0, 0.0)
        .arc_to(
            arc_radius,
            arc_radius,
            0.0,
            false,
            true,
            total_width - arc_radius,
            arc_radius,
        )
        .line_to(total_width - arc_radius, center_y - arc_radius)
        .arc_to(
            arc_radius,
            arc_radius,
            0.0,
            false,
            false,
            total_width,
            center_y,
        )
        .build()
}

fn layout_repetition(
    mut inner: ExprLayout,
    min: RailroadRepeatBound,
    max: RailroadRepeatBound,
    style: &RailroadStyle,
    work: &RailroadWork<'_>,
) -> Result<ExprLayout> {
    let has_bypass = min.is_zero();
    work.charge(3 + usize::from(has_bypass))?;
    let count = if style.is_native() {
        if let Some(count) = repeat_count(min, max) {
            work.charge(1)?;
            Some(layout_box("repeat-count", &count, style, work.measurer())?)
        } else {
            None
        }
    } else {
        None
    };
    let arc_radius = style.arc_radius;
    let arc_height = arc_radius * 2.0;
    let body_width = count
        .as_ref()
        .map_or(inner.width, |count| inner.width.max(count.width));
    let total_width = body_width + arc_radius * 4.0;
    let mut total_height = inner.height + arc_height + if has_bypass { arc_height } else { 0.0 };
    let loop_left = arc_radius * 2.0;
    let loop_right = loop_left + body_width;
    let elem_x = loop_left + (body_width - inner.width) / 2.0;
    let elem_y = if has_bypass { arc_height } else { 0.0 };
    let center_y = elem_y + inner.up;
    inner.render_node.set_transform(elem_x, elem_y)?;
    let forward_path = PathBuilder::new()
        .move_to(0.0, center_y)
        .line_to(elem_x, center_y)
        .build()?;
    let forward_path_2 = PathBuilder::new()
        .move_to(elem_x + inner.width, center_y)
        .line_to(total_width, center_y)
        .build()?;

    let loop_y = elem_y + inner.height + arc_radius;
    let loop_path = PathBuilder::new()
        .move_to(loop_right, center_y)
        .arc_to(
            arc_radius,
            arc_radius,
            0.0,
            false,
            true,
            loop_right + arc_radius,
            center_y + arc_radius,
        )
        .line_to(loop_right + arc_radius, loop_y)
        .arc_to(
            arc_radius,
            arc_radius,
            0.0,
            false,
            true,
            loop_right,
            loop_y + arc_radius,
        )
        .line_to(loop_left, loop_y + arc_radius)
        .arc_to(arc_radius, arc_radius, 0.0, false, true, arc_radius, loop_y)
        .line_to(arc_radius, center_y + arc_radius)
        .arc_to(
            arc_radius, arc_radius, 0.0, false, true, loop_left, center_y,
        )
        .build()?;

    let mut render_children = vec![
        inner.render_node,
        RailroadRenderNode::Path(forward_path),
        RailroadRenderNode::Path(forward_path_2),
        RailroadRenderNode::Path(loop_path),
    ];
    if has_bypass {
        let path = bypass_path(total_width, center_y, arc_radius)?;
        render_children.push(RailroadRenderNode::Path(path));
    }
    if let Some(mut count) = count {
        let x = (total_width - count.width) / 2.0;
        count.render_node.set_transform(x, total_height)?;
        total_height += count.height;
        render_children.push(count.render_node);
    }

    Ok(ExprLayout {
        width: total_width,
        height: total_height,
        up: center_y,
        down: total_height - center_y,
        render_node: RailroadRenderNode::Group {
            class: "railroad-repetition",
            transform: None,
            children: render_children,
        },
    })
}

fn repeat_count(min: RailroadRepeatBound, max: RailroadRepeatBound) -> Option<String> {
    if max.is_infinite() && (min.is_zero() || min.is_one()) {
        return None;
    }
    let minimum = fmt_number(min.as_f64());
    Some(if min == max {
        format!("×{minimum}")
    } else if max.is_infinite() {
        format!("≥{minimum}")
    } else {
        format!("{minimum}–{}", fmt_number(max.as_f64()))
    })
}

fn empty_expr() -> ExprLayout {
    ExprLayout {
        width: 0.0,
        height: 0.0,
        up: 0.0,
        down: 0.0,
        render_node: RailroadRenderNode::Group {
            class: "railroad-group",
            transform: None,
            children: Vec::new(),
        },
    }
}

fn measure_text(
    text: &str,
    font_family: &str,
    font_size: f64,
    font_weight: Option<u16>,
    measurer: &dyn TextMeasurer,
) -> Result<(f64, f64)> {
    let text_style = TextStyle {
        font_family: Some(font_family.to_owned()),
        font_size,
        font_weight: font_weight.map(|weight| weight.to_string()),
        font_style: None,
    };
    let width = measurer.measure_svg_raw_text_bbox_width_px(text, &text_style);
    let height = measurer.measure_svg_raw_text_bbox_height_px(text, &text_style);
    check_finite([width, height])?;
    Ok((width, height))
}

#[derive(Clone, Copy, Default)]
struct CompensatedSum {
    sum: f64,
    compensation: f64,
}

impl CompensatedSum {
    fn add(self, value: f64) -> Self {
        let sum = self.sum + value;
        let residual = if self.sum.abs() >= value.abs() {
            (self.sum - sum) + value
        } else {
            (value - sum) + self.sum
        };
        Self {
            sum,
            compensation: self.compensation + residual,
        }
    }

    fn value(self) -> f64 {
        self.sum + self.compensation
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct RailroadOffset {
    x: CompensatedSum,
    y: CompensatedSum,
}

impl RailroadOffset {
    pub(super) fn translated(self, (x, y): (f64, f64)) -> Result<Self> {
        let offset = Self {
            x: self.x.add(x),
            y: self.y.add(y),
        };
        let (x, y) = offset.coordinates();
        check_finite([x, y])?;
        Ok(offset)
    }

    pub(super) fn coordinates(self) -> (f64, f64) {
        (self.x.value(), self.y.value())
    }
}

fn flatten_definition(
    node: &RailroadRenderNode,
    definition_offset: (f64, f64),
    work: &RailroadWork<'_>,
) -> Result<(Vec<RailroadElementLayout>, Vec<RailroadPathLayout>)> {
    let mut elements = Vec::new();
    let mut paths = Vec::new();
    let mut stack = vec![(
        projection_order(std::slice::from_ref(node), false),
        RailroadOffset::default().translated(definition_offset)?,
    )];
    while let Some((children, offset)) = stack.last_mut() {
        let Some(node) = children.next() else {
            stack.pop();
            continue;
        };
        work.charge(1)?;
        match node {
            RailroadRenderNode::Group {
                class,
                transform,
                children,
            } => {
                let offset = offset.translated(transform.unwrap_or_default())?;
                stack.push((
                    projection_order(children, *class == "railroad-choice"),
                    offset,
                ));
            }
            RailroadRenderNode::Element {
                layout, transform, ..
            } => {
                let mut element = layout.clone();
                (element.x, element.y) = offset
                    .translated(transform.unwrap_or_default())?
                    .coordinates();
                elements.push(element);
            }
            RailroadRenderNode::Path(path) => {
                let mut path = path.layout.clone();
                (path.x, path.y) = offset.translated((path.x, path.y))?.coordinates();
                paths.push(path);
            }
        }
    }
    Ok((elements, paths))
}

fn projection_order(
    children: &[RailroadRenderNode],
    is_choice: bool,
) -> impl Iterator<Item = &RailroadRenderNode> {
    (0..children.len()).map(move |index| {
        if is_choice {
            let branch_start = index / 3 * 3;
            &children[branch_start + (index + 1) % 3]
        } else {
            &children[index]
        }
    })
}

#[derive(Debug)]
pub(super) struct RailroadRenderPath {
    pub(super) layout: RailroadPathLayout,
    #[cfg(feature = "native-compact")]
    pub(super) commands: Vec<RailroadPathCommand>,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum RailroadPathCommand {
    Move([f64; 2]),
    Line([f64; 2]),
    Arc {
        radii: [f64; 2],
        rotation: f64,
        large_arc: bool,
        sweep: bool,
        end: [f64; 2],
    },
}

struct PathBuilder {
    d: String,
    finite: bool,
    #[cfg(feature = "native-compact")]
    commands: Vec<RailroadPathCommand>,
}

impl PathBuilder {
    fn new() -> Self {
        Self {
            d: String::new(),
            finite: true,
            #[cfg(feature = "native-compact")]
            commands: Vec::new(),
        }
    }

    fn move_to(self, x: f64, y: f64) -> Self {
        self.command(RailroadPathCommand::Move([x, y]))
    }

    fn line_to(self, x: f64, y: f64) -> Self {
        self.command(RailroadPathCommand::Line([x, y]))
    }

    #[allow(clippy::too_many_arguments)]
    fn arc_to(
        self,
        rx: f64,
        ry: f64,
        rotation: f64,
        large_arc: bool,
        sweep: bool,
        x: f64,
        y: f64,
    ) -> Self {
        self.command(RailroadPathCommand::Arc {
            radii: [rx, ry],
            rotation,
            large_arc,
            sweep,
            end: [x, y],
        })
    }

    fn command(mut self, command: RailroadPathCommand) -> Self {
        match command {
            RailroadPathCommand::Move(point) => self.push_command("M", &point),
            RailroadPathCommand::Line(point) => self.push_command("L", &point),
            RailroadPathCommand::Arc {
                radii: [rx, ry],
                rotation,
                large_arc,
                sweep,
                end: [x, y],
            } => self.push_command(
                "A",
                &[
                    rx,
                    ry,
                    rotation,
                    f64::from(u8::from(large_arc)),
                    f64::from(u8::from(sweep)),
                    x,
                    y,
                ],
            ),
        }
        #[cfg(feature = "native-compact")]
        self.commands.push(command);
        self
    }

    fn build(self) -> Result<RailroadRenderPath> {
        if self.finite {
            Ok(RailroadRenderPath {
                layout: RailroadPathLayout {
                    x: 0.0,
                    y: 0.0,
                    d: self.d,
                },
                #[cfg(feature = "native-compact")]
                commands: self.commands,
            })
        } else {
            Err(non_finite_geometry())
        }
    }

    fn push_command(&mut self, command: &str, values: &[f64]) {
        if !self.d.is_empty() {
            self.d.push(' ');
        }
        self.d.push_str(command);
        for value in values {
            self.finite &= value.is_finite();
            self.d.push(' ');
            self.d.push_str(&fmt_number(*value));
        }
    }
}

/// Local path operands are rounded before the SVG group's translation is applied.
pub(super) fn round_path_number(value: f64) -> f64 {
    if !value.is_finite() || value.abs() < 0.0005 {
        return 0.0;
    }
    if value.abs() <= f64::MAX / 1000.0 {
        (value * 1000.0).round() / 1000.0
    } else {
        value
    }
}

fn fmt_number(value: f64) -> String {
    let rounded = round_path_number(value);
    if rounded == 0.0 {
        return "0".to_owned();
    }
    let mut s = format!("{rounded:.3}");
    while s.contains('.') && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" { "0".to_string() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::railroad::style::railroad_style;
    use merman_model::{OperationPhase, SourceSpan};
    use merman_render_core::{
        resources::{OperationWorkMeter, RenderResourcePolicy},
        text::TextMetrics,
    };
    use svgtypes::{PathParser, PathSegment};

    const SPAN: SourceSpan = SourceSpan { start: 0, end: 0 };

    fn terminal(value: &str) -> RailroadAstNode {
        RailroadAstNode::Terminal {
            value: value.to_owned(),
            span: SPAN,
            selection: SPAN,
        }
    }

    fn nonterminal(name: &str) -> RailroadAstNode {
        RailroadAstNode::NonTerminal {
            name: name.to_owned(),
            span: SPAN,
            selection: SPAN,
        }
    }

    fn repetition(element: RailroadAstNode, min: RailroadRepeatBound) -> RailroadAstNode {
        RailroadAstNode::Repetition {
            element: Box::new(element),
            min,
            max: RailroadRepeatBound::INFINITY,
            separator: None,
            span: SPAN,
        }
    }

    struct TestMeasurer;

    fn test_work(meter: &OperationWorkMeter) -> RailroadWork<'_> {
        RailroadWork {
            meter,
            measurer: Some(&TestMeasurer),
            phase: OperationPhase::Layout,
        }
    }

    impl TextMeasurer for TestMeasurer {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            TextMetrics {
                width: text.len() as f64 * style.font_size / 2.0,
                height: style.font_size * 1.1,
                line_count: 1,
            }
        }
    }

    #[test]
    fn railroad_flattening_preserves_small_offsets_after_large_sequence_offset() {
        struct WideMeasurer;

        impl TextMeasurer for WideMeasurer {
            fn measure(&self, text: &str, _: &TextStyle) -> TextMetrics {
                TextMetrics {
                    width: if text == "wide" {
                        (1_u64 << 53) as f64
                    } else {
                        2.0
                    },
                    height: 2.0,
                    line_count: 1,
                }
            }
        }

        let optional = |element| RailroadAstNode::Optional {
            element: Box::new(element),
            span: SPAN,
        };
        let node = RailroadAstNode::Sequence {
            elements: vec![terminal("wide"), optional(optional(terminal("leaf")))],
            span: SPAN,
        };
        let style = railroad_style(&serde_json::json!({
            "railroad": { "padding": 0.0, "horizontalSeparation": 0.0, "arcRadius": 0.5 }
        }));
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let work = RailroadWork {
            measurer: Some(&WideMeasurer),
            ..test_work(&meter)
        };
        let definition = layout_render_definition(&node, &style, &work).unwrap();
        let (elements, _) = flatten_definition(&definition.render_node, (0.0, 0.0), &work).unwrap();
        assert_eq!(elements[1].label, "leaf");
        assert_eq!(elements[1].x, ((1_u64 << 53) + 2) as f64);
    }

    #[test]
    fn railroad_rejects_non_finite_measurements_and_derived_sizes() {
        struct InvalidMeasurer(f64);

        impl TextMeasurer for InvalidMeasurer {
            fn measure_svg_raw_text_bbox_width_px(&self, _: &str, _: &TextStyle) -> f64 {
                self.0
            }

            fn measure(&self, _: &str, _: &TextStyle) -> TextMetrics {
                TextMetrics {
                    width: self.0,
                    height: 10.0,
                    line_count: 1,
                }
            }
        }

        let node = RailroadAstNode::Sequence {
            elements: vec![terminal("a"), terminal("b")],
            span: SPAN,
        };
        let style = railroad_style(&serde_json::json!({}));
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        for width in [f64::NAN, f64::INFINITY, 1e308] {
            let measurer = InvalidMeasurer(width);
            let work = RailroadWork {
                measurer: Some(&measurer),
                ..test_work(&meter)
            };
            assert!(matches!(
                layout_render_definition(&node, &style, &work),
                Err(Error::InvalidModel { .. })
            ));
        }
    }

    fn choice_branch_connector_paths(
        branches: &[&str],
        effective_config: &serde_json::Value,
        branch_label: &str,
    ) -> (String, String) {
        let choice = RailroadAstNode::Choice {
            alternatives: branches.iter().map(|&label| nonterminal(label)).collect(),
            span: SPAN,
        };
        let style = railroad_style(effective_config);
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let render_node = layout_render_definition(&choice, &style, &test_work(&meter))
            .unwrap()
            .render_node;
        let RailroadRenderNode::Group {
            class, children, ..
        } = render_node
        else {
            panic!("expected railroad choice render group");
        };
        assert_eq!(class, "railroad-choice");
        let (branches, remainder) = children.as_chunks::<3>();
        assert!(
            remainder.is_empty(),
            "choice render children must be branch/left-path/right-path triples"
        );
        let mut branches = branches.iter();
        let mut matching_branches = branches.by_ref().filter_map(|branch| {
            let [
                branch,
                RailroadRenderNode::Path(left_path),
                RailroadRenderNode::Path(right_path),
            ] = branch
            else {
                panic!("choice render children must be branch/left-path/right-path triples");
            };
            matches!(
                branch,
                RailroadRenderNode::Element { layout, .. } if layout.label == branch_label
            )
            .then_some((left_path, right_path))
        });
        let (left_path, right_path) = matching_branches
            .next()
            .unwrap_or_else(|| panic!("choice branch render node: {branch_label}"));
        assert!(
            matching_branches.next().is_none(),
            "choice branch label must be unique: {branch_label}"
        );

        (left_path.layout.d.clone(), right_path.layout.d.clone())
    }

    fn connector_segments(path: &str) -> Vec<PathSegment> {
        PathParser::from(path)
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap_or_else(|error| panic!("valid connector path {path:?}: {error}"))
    }

    fn assert_straight_connector(path: &str) {
        assert!(
            matches!(
                connector_segments(path).as_slice(),
                [PathSegment::MoveTo { .. }, PathSegment::LineTo { .. }]
            ),
            "expected a straight connector: {path}"
        );
    }

    fn assert_curved_connector(path: &str) {
        assert!(
            connector_segments(path)
                .iter()
                .any(|segment| matches!(segment, PathSegment::EllipticalArc { .. })),
            "expected an arc connector: {path}"
        );
    }

    fn repetition_render_path_count(min: RailroadRepeatBound) -> usize {
        let node = repetition(terminal("item"), min);
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let render_node = layout_render_definition(
            &node,
            &railroad_style(&serde_json::json!({})),
            &test_work(&meter),
        )
        .unwrap()
        .render_node;
        let RailroadRenderNode::Group {
            class, children, ..
        } = render_node
        else {
            panic!("expected railroad repetition render group");
        };
        assert_eq!(class, "railroad-repetition");
        children
            .iter()
            .filter(|child| matches!(child, RailroadRenderNode::Path(_)))
            .count()
    }

    #[test]
    fn railroad_repetition_bypass_depends_only_on_zero_minimum() {
        assert_eq!(repetition_render_path_count(RailroadRepeatBound::ZERO), 4);
        assert_eq!(repetition_render_path_count(RailroadRepeatBound::ONE), 3);
        assert_eq!(
            repetition_render_path_count(RailroadRepeatBound::INFINITY),
            3
        );
    }

    #[test]
    fn railroad_layout_handles_sequence_choice_and_repetition() {
        let model = RailroadDiagramModel {
            acc_title: None,
            acc_descr: None,
            title: None,
            rules: vec![RailroadRuleModel {
                name: "expr".to_owned(),
                definition: RailroadAstNode::Sequence {
                    elements: vec![
                        nonterminal("term"),
                        repetition(terminal("+"), RailroadRepeatBound::ZERO),
                    ],
                    span: SPAN,
                },
            }],
        };
        let style = railroad_style(&serde_json::json!({}));
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let (layout, _) =
            layout_railroad_diagram_typed(&model, "railroad", &style, &test_work(&meter), false)
                .unwrap();

        assert_eq!(layout.rules.len(), 1);
        assert!(layout.rules[0].width > 0.0);
        assert!(
            layout.rules[0]
                .paths
                .iter()
                .any(|path| path.d.contains('A'))
        );
        assert_eq!(layout.rules[0].elements.len(), 2);
        assert_eq!(layout.diagram_type, "railroad");

        let (ebnf_layout, _) = layout_railroad_diagram_typed(
            &model,
            "railroadEbnf",
            &style,
            &test_work(&meter),
            false,
        )
        .unwrap();
        assert_eq!(ebnf_layout.diagram_type, "railroadEbnf");
        assert_eq!(
            serde_json::to_value(&ebnf_layout).unwrap()["diagram_type"],
            "railroadEbnf"
        );
    }

    #[test]
    fn railroad_choice_keeps_center_branch_connectors_straight() {
        let effective_config = serde_json::json!({
            "themeVariables": { "fontSize": 16 }
        });
        let branches = ["a", "b", "c", "number", "e", "f", "g"];
        let (left_path, right_path) =
            choice_branch_connector_paths(&branches, &effective_config, "number");

        assert_straight_connector(&left_path);
        assert_straight_connector(&right_path);

        let (upper_left_path, upper_right_path) =
            choice_branch_connector_paths(&branches, &effective_config, "a");
        assert_curved_connector(&upper_left_path);
        assert_curved_connector(&upper_right_path);
    }

    #[test]
    fn railroad_lane_coordinate_equality_matches_path_serialization() {
        assert!(same_layout_coordinate(56.5004, 56.50049));
        assert!(!same_layout_coordinate(56.5004, 56.5006));
        assert!(!same_layout_coordinate(f64::INFINITY, f64::INFINITY));
        assert!(!same_layout_coordinate(f64::NAN, f64::NAN));
        assert_ne!(fmt_number(f64::MAX), "inf");
    }

    #[test]
    fn railroad_choice_keeps_center_branch_connectors_straight_with_fractional_spacing() {
        let effective_config = serde_json::json!({
            "themeVariables": { "fontSize": 16 },
            "railroad": { "verticalSeparation": 0.1 }
        });
        let (left_path, right_path) =
            choice_branch_connector_paths(&["a", "b", "c"], &effective_config, "b");

        assert_straight_connector(&left_path);
        assert_straight_connector(&right_path);
    }
}
