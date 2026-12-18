use merman_model::{OperationPhase, families::ishikawa::IshikawaDiagramModel};
use merman_render_core::{
    Result,
    number_format::canonicalize_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    text::TextMeasurer,
};

use super::{
    IshikawaBranchLayout, IshikawaDiagramLayout, IshikawaLineLayout, IshikawaTextLayout,
    IshikawaTextThemePlan,
};

const ARROW_MARKER_COMMANDS: [ScenePathCommand; 4] = [
    ScenePathCommand::MoveTo([10.0, 0.0]),
    ScenePathCommand::LineTo([0.0, 5.0]),
    ScenePathCommand::LineTo([10.0, 10.0]),
    ScenePathCommand::Close,
];

struct IshikawaEmitCtx<'a> {
    line_stroke: Option<SceneStroke>,
    sub_branch_stroke: Option<SceneStroke>,
    label_box_paint: ScenePaint,
    body_style: StyledLabelStyle<'a>,
    measurer: &'a dyn TextMeasurer,
    work_meter: &'a OperationWorkMeter,
    has_marker: bool,
}

/// Projects the prepared classic Ishikawa fishbone diagram directly into native paint.
#[allow(clippy::too_many_arguments)]
pub fn with_ishikawa_compact_scene<T>(
    layout: &IshikawaDiagramLayout,
    model: &IshikawaDiagramModel,
    text_theme: &IshikawaTextThemePlan,
    measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    work_meter.checkpoint(OperationPhase::Emit)?;

    let theme = text_theme.css_binding();
    if theme.look == "handDrawn" {
        #[cfg(not(feature = "rough-svg"))]
        return Err(super::missing_rough_svg());
        #[cfg(feature = "rough-svg")]
        return Err(unsupported("ishikawa hand-drawn look"));
    }
    let typography = text_theme.typography();
    if !typography.has_resolved_font_size() {
        return Err(unsupported("unresolved ishikawa font size"));
    }

    let bounds = rect(
        layout.viewbox_x,
        layout.viewbox_y,
        layout.total_width,
        layout.total_height,
    )?;
    if canonicalize_number(bounds.width()) <= 0.0 || canonicalize_number(bounds.height()) <= 0.0 {
        return Err(unsupported("ishikawa viewport has zero size"));
    }
    let scene_viewport = viewport(bounds, root_viewport, canvas)?;

    let line_stroke = fill(&theme.line_color)?.map(|color| SceneStroke::new(color, 2.0));
    let sub_branch_stroke =
        fill(theme.sub_branch_stroke())?.map(|color| SceneStroke::new(color, 1.0));
    let marker_fill = fill(&theme.marker_fill)?;
    let head_paint = paint(theme.head_fill(), &theme.node_stroke, 2.0)?;
    let label_box_paint = paint(&theme.main_bkg, &theme.node_stroke, 2.0)?;
    let body_ink = ink(&theme.text_color)?;
    let head_ink = ink(theme
        .native
        .as_ref()
        .map_or(theme.text_color.as_str(), |native| native.head_ink.as_str()))?;
    let body_style = StyledLabelStyle::from_text_style(typography.text_style(""), body_ink)?;
    let head_style =
        StyledLabelStyle::from_text_style(typography.text_style("ishikawa-head-label"), head_ink)?;

    let mut ctx = IshikawaEmitCtx {
        line_stroke,
        sub_branch_stroke,
        label_box_paint,
        body_style,
        measurer,
        work_meter,
        has_marker: false,
    };
    let mut groups = Vec::new();

    if let Some(spine) = &layout.spine {
        let mut group = PositionedGroup::new("spine", SceneRole::Edge);
        if push_line(&mut group, spine, &mut ctx)? {
            groups.push(group);
        }
    }

    if let Some(head) = &layout.head {
        work_meter.charge_emit_work(1)?;
        if !head.x.is_finite()
            || !head.y.is_finite()
            || !head.width.is_finite()
            || !head.height.is_finite()
            || head.width < 0.0
            || head.height < 0.0
        {
            return Err(unsupported("non-finite ishikawa head geometry"));
        }
        let half_h = head.height / 2.0;
        let top = [head.x, head.y - half_h];
        let bottom = [head.x, head.y + half_h];
        let control = [head.x + head.width * 2.4, head.y];
        if !top[1].is_finite() || !bottom[1].is_finite() || !control[0].is_finite() {
            return Err(unsupported("non-finite ishikawa head geometry"));
        }
        if !head.path_d.is_empty() {
            let expected = format!(
                "M 0 {} L 0 {} Q {} 0 0 {} Z",
                -head.height / 2.0,
                head.height / 2.0,
                head.width * 2.4,
                -head.height / 2.0
            );
            if head.path_d != expected {
                return Err(unsupported("custom ishikawa head path"));
            }
        }
        let mut group = PositionedGroup::new("head", SceneRole::Node);
        group.path(
            vec![
                ScenePathCommand::MoveTo(top),
                ScenePathCommand::LineTo(bottom),
                ScenePathCommand::QuadTo { control, end: top },
                ScenePathCommand::Close,
            ],
            head_paint,
        );
        push_text(
            &mut group,
            &head.label,
            head_style,
            false,
            measurer,
            work_meter,
        )?;
        groups.push(group);
    }

    for (pair_index, pair) in layout.pairs.iter().enumerate() {
        ctx.work_meter.charge_emit_work(1)?;
        let upper_prefix = format!("pair-{pair_index}-upper");
        push_branch(&mut groups, &pair.upper, &upper_prefix, &mut ctx)?;
        if let Some(lower) = &pair.lower {
            let lower_prefix = format!("pair-{pair_index}-lower");
            push_branch(&mut groups, lower, &lower_prefix, &mut ctx)?;
        }
    }

    let markers = if ctx.has_marker {
        vec![SceneMarker {
            view_box: Some(SceneBox {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            }),
            reference: [0.0, 5.0],
            width: 6.0,
            height: 6.0,
            units: SceneMarkerUnits::StrokeWidth,
            orient: SceneMarkerOrient::Auto,
            round_stroke: false,
            commands: &ARROW_MARKER_COMMANDS,
            paint: ScenePaint {
                fill: marker_fill,
                stroke: None,
            },
            extra_parts: &[],
            overflow_visible: None,
        }]
    } else {
        Vec::new()
    };

    with_scene_and_markers(
        &groups,
        &markers,
        scene_viewport,
        SceneMetadata {
            title: model.acc_title.as_deref().filter(|value| !value.is_empty()),
            description: model.acc_descr.as_deref().filter(|value| !value.is_empty()),
        },
        work_meter,
        visit,
    )
}

fn push_branch<'a>(
    groups: &mut Vec<PositionedGroup<'a>>,
    branch: &'a IshikawaBranchLayout,
    prefix: &str,
    ctx: &mut IshikawaEmitCtx<'a>,
) -> Result<()> {
    let mut line_group = PositionedGroup::new(format!("{prefix}-line"), SceneRole::Edge);
    if push_line(&mut line_group, &branch.line, ctx)? {
        groups.push(line_group);
    }

    let label_box = &branch.label_group.label_box;
    let box_rect = rect(label_box.x, label_box.y, label_box.width, label_box.height)?;
    let mut label_group = PositionedGroup::new(format!("{prefix}-label"), SceneRole::Node);
    label_group.push(SceneItem::Rect(SceneRect {
        bounds: scene_box(box_rect),
        radius: 0.0,
        paint: ctx.label_box_paint,
    }));
    push_text(
        &mut label_group,
        &branch.label_group.label,
        ctx.body_style,
        true,
        ctx.measurer,
        ctx.work_meter,
    )?;
    groups.push(label_group);

    for (sub_index, sub_group) in branch.sub_groups.iter().enumerate() {
        ctx.work_meter.charge_emit_work(1)?;
        let mut sub_line_group =
            PositionedGroup::new(format!("{prefix}-sub-{sub_index}-line"), SceneRole::Edge);
        if push_line(&mut sub_line_group, &sub_group.line, ctx)? {
            groups.push(sub_line_group);
        }
        let mut sub_label_group = PositionedGroup::new(
            format!("{prefix}-sub-{sub_index}-label"),
            SceneRole::Annotation,
        );
        if push_text(
            &mut sub_label_group,
            &sub_group.label,
            ctx.body_style,
            true,
            ctx.measurer,
            ctx.work_meter,
        )? {
            groups.push(sub_label_group);
        }
    }
    Ok(())
}

fn push_line(
    group: &mut PositionedGroup<'_>,
    line: &IshikawaLineLayout,
    ctx: &mut IshikawaEmitCtx<'_>,
) -> Result<bool> {
    if !line.x1.is_finite() || !line.y1.is_finite() || !line.x2.is_finite() || !line.y2.is_finite()
    {
        return Err(unsupported("non-finite ishikawa line geometry"));
    }
    let stroke = if line.class_name == "ishikawa-sub-branch" {
        ctx.sub_branch_stroke
    } else {
        ctx.line_stroke
    };
    let start_marker = if line.marker_start {
        ctx.has_marker = true;
        Some(SceneMarkerRef(0))
    } else {
        None
    };
    if stroke.is_none() && start_marker.is_none() {
        return Ok(false);
    }
    group.path_with_markers(
        vec![
            ScenePathCommand::MoveTo([line.x1, line.y1]),
            ScenePathCommand::LineTo([line.x2, line.y2]),
        ],
        ScenePaint { fill: None, stroke },
        start_marker,
        None,
    );
    Ok(true)
}

fn push_text<'a>(
    group: &mut PositionedGroup<'a>,
    text: &'a IshikawaTextLayout,
    style: StyledLabelStyle<'a>,
    fallback_to_text: bool,
    measurer: &dyn TextMeasurer,
    work_meter: &OperationWorkMeter,
) -> Result<bool> {
    if !text.x.is_finite() || !text.y.is_finite() || !text.line_height.is_finite() {
        return Err(unsupported("non-finite ishikawa text geometry"));
    }
    let (anchor, baseline) = text_anchor_and_baseline(text);
    let mut emitted = false;
    if text.lines.is_empty() {
        if fallback_to_text {
            work_meter.charge_emit_work(1)?;
            if let Some(positioned) = label_styled(
                &text.text,
                Point::new(text.x, text.y),
                anchor,
                baseline,
                style,
                measurer,
            )? {
                group.push_label(positioned);
                emitted = true;
            }
        }
        return Ok(emitted);
    }

    let first_y = text.y - ((text.lines.len().saturating_sub(1)) as f64 * text.line_height) / 2.0;
    for (index, line) in text.lines.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        let y = first_y + index as f64 * text.line_height;
        if let Some(positioned) = label_styled(
            line,
            Point::new(text.x, y),
            anchor,
            baseline,
            style,
            measurer,
        )? {
            group.push_label(positioned);
            emitted = true;
        }
    }
    Ok(emitted)
}

fn text_anchor_and_baseline(text: &IshikawaTextLayout) -> (SceneTextAnchor, LabelBaseline) {
    let mut is_head = false;
    let mut is_label = false;
    let mut has_cause = false;
    let mut has_align = false;
    let mut has_up = false;
    let mut has_down = false;
    for token in text.class_name.split_whitespace() {
        match token {
            "ishikawa-head-label" => is_head = true,
            "ishikawa-label" => is_label = true,
            "cause" => has_cause = true,
            "align" => has_align = true,
            "up" => has_up = true,
            "down" => has_down = true,
            _ => {}
        }
    }
    if is_head {
        return (SceneTextAnchor::Middle, LabelBaseline::Middle);
    }
    if is_label {
        let anchor = if has_cause && !has_align {
            SceneTextAnchor::Middle
        } else {
            SceneTextAnchor::End
        };
        let baseline = if has_down {
            LabelBaseline::Hanging
        } else if !has_up && (has_align || has_cause) {
            LabelBaseline::Middle
        } else {
            LabelBaseline::Alphabetic
        };
        return (anchor, baseline);
    }
    let anchor = match text.anchor.as_str() {
        "middle" => SceneTextAnchor::Middle,
        "end" => SceneTextAnchor::End,
        _ => SceneTextAnchor::Start,
    };
    (anchor, LabelBaseline::Alphabetic)
}
