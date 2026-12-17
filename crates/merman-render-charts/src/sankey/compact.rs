#![forbid(unsafe_code)]

use merman_model::{OperationPhase, text::is_xml_1_0_char};
use merman_render_core::{
    Result,
    number_format::canonicalize_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::{DiagramBounds, RootMaxWidth, RootViewportContext, RootViewportSpec},
    text::{TextMeasurer, TextStyle, parse_css_font_stack, svg_text_vertical_extents_px},
};

use super::{
    SankeyDiagramLayout, SankeyStyle,
    svg::SankeySvgBodyStyle,
    theme::{SankeyLinkPaint, SankeyNodePalette, SankeyPreparedLabel},
};

const DEFAULT_ASCENT_EM: f64 = 0.928_571_428_6;
const DEFAULT_DESCENT_EM: f64 = 0.262;

/// Projects the prepared Sankey diagram into a borrowed native-compact paint scene.
pub fn with_sankey_compact_scene<T>(
    layout: &SankeyDiagramLayout,
    style: &SankeyStyle,
    measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    work_meter.checkpoint(OperationPhase::Emit)?;
    let node_palette = &style.palette;
    let label_texts = node_palette.labels();
    if label_texts.len() != layout.nodes.len() {
        return Err(unsupported("sankey label count mismatch"));
    }
    if style.outlined_labels {
        return Err(unsupported("sankey outlined labels"));
    }
    if !positive_svg_number(layout.width) || !positive_svg_number(layout.height) {
        return Err(unsupported("sankey viewport geometry"));
    }
    if !nonnegative_svg_number(style.label_size)
        || (style.label_size > 0.0 && canonicalize_number(style.label_size) <= 0.0)
    {
        return Err(unsupported("sankey label font size"));
    }
    if style
        .label_weight
        .is_some_and(|weight| !(1..=1000).contains(&weight))
    {
        return Err(unsupported("sankey label font weight"));
    }
    let link_opacity = parse_opacity(node_palette.link_stroke_opacity())?;

    let mut max_value = 0.0;
    let mut central_node_layer = 0usize;
    for node in &layout.nodes {
        work_meter.charge_emit_work(1)?;
        if node.value > max_value {
            max_value = node.value;
            central_node_layer = node.layer;
        }
    }

    let label_font_size = style.label_size;
    let body_style = SankeySvgBodyStyle {
        links_before_nodes: node_palette.links_before_nodes(),
        link_blend_mode_css: node_palette.link_blend_mode_css(),
        link_stroke_opacity: node_palette.link_stroke_opacity(),
        outlined_labels: false,
        show_values: style.show_values,
        label_font_size,
        label_weight: style.label_weight,
        central_node_layer,
    };

    let layout_width = layout.width.max(1.0);
    let layout_height = layout.height.max(1.0);
    let font_family = style.common_css.font_family();
    let has_visible_labels =
        label_font_size > 0.0 && label_texts.iter().any(|item| !item.text().is_empty());
    let text_fill = if has_visible_labels {
        validate_font_stack(font_family, work_meter)?;
        Some(checked_color(ink(style.common_css.text_color())?)?)
    } else {
        None
    };

    let measure_style = TextStyle {
        font_family: Some(font_family.to_owned()),
        font_size: label_font_size,
        font_weight: style.label_weight.map(|weight| weight.to_string()),
        font_style: None,
    };

    let mut min_x: f64 = 0.0;
    let mut min_y: f64 = 0.0;
    let mut max_x = layout_width;
    let mut max_y = layout_height;

    for (node, prepared_label) in layout.nodes.iter().zip(label_texts) {
        work_meter.charge_emit_work(1)?;
        if ![node.x0, node.x1, node.y0, node.y1]
            .into_iter()
            .all(svg_number)
            || node.x1 < node.x0
            || node.y1 < node.y0
        {
            return Err(unsupported("sankey node geometry"));
        }
        min_x = min_x.min(node.x0);
        min_y = min_y.min(node.y0);
        max_x = max_x.max(node.x1);
        max_y = max_y.max(node.y1);

        let (label_x, anchor) = body_style.label_position(node, layout_width);
        let label_width =
            measurer.measure_svg_raw_text_bbox_width_px(prepared_label.text(), &measure_style);
        if !svg_number(label_x) || !label_width.is_finite() {
            return Err(unsupported("sankey label geometry"));
        }
        if label_width > 0.0 {
            let label_left = if anchor == "end" {
                label_x - label_width
            } else {
                label_x
            };
            min_x = min_x.min(label_left);
            max_x = max_x.max(label_left + label_width);
        }

        let baseline_y = (node.y0 + node.y1) / 2.0 + body_style.label_dy_em() * label_font_size;
        let (ascent, descent) = svg_text_vertical_extents_px(
            measurer,
            prepared_label.text(),
            &measure_style,
            (
                label_font_size * DEFAULT_ASCENT_EM,
                label_font_size * DEFAULT_DESCENT_EM,
            ),
        );
        if ![baseline_y, ascent, descent].into_iter().all(svg_number) {
            return Err(unsupported("sankey label geometry"));
        }
        min_y = min_y.min(baseline_y - ascent);
        max_y = max_y.max(baseline_y + descent);
    }

    for link in &layout.links {
        work_meter.charge_emit_work(1)?;
        if !nonnegative_svg_number(link.width) || !svg_number(link.y0) || !svg_number(link.y1) {
            return Err(unsupported("sankey link geometry"));
        }
        let stroke_width = link.width.max(1.0);
        let half = stroke_width / 2.0;
        let y0 = link.y0.min(link.y1);
        let y1 = link.y0.max(link.y1);
        min_y = min_y.min(y0 - half);
        max_y = max_y.max(y1 + half);
    }

    let vb_w = (max_x - min_x).max(1.0);
    let vb_h = (max_y - min_y).max(1.0);
    if ![min_x, min_y, vb_w, vb_h].into_iter().all(svg_number) {
        return Err(unsupported("sankey viewport geometry"));
    }
    let root_spec = RootViewportSpec::mermaid(
        DiagramBounds::from_view_box(min_x, min_y, vb_w, vb_h),
        style.use_max_width,
    )
    .with_max_width(RootMaxWidth::SvgNumber(vb_w));
    let view_box = root_viewport
        .plan(root_spec)
        .map_err(|_| unsupported("sankey viewport geometry"))?
        .view_box()
        .ok_or_else(|| unsupported("sankey scene requires a viewBox"))?;
    let view = rect(
        view_box.min_x,
        view_box.min_y,
        view_box.width,
        view_box.height,
    )?;
    if !positive_svg_number(view.width())
        || !positive_svg_number(view.height())
        || ![view.x0, view.y0, view.x1, view.y1]
            .into_iter()
            .all(svg_number)
    {
        return Err(unsupported("sankey viewport geometry"));
    }
    let scene_viewport = SceneViewport {
        view_box: scene_box(view),
        width: view_box.width,
        height: view_box.height,
        canvas: canvas.map(checked_color).transpose()?,
    };

    let mut groups = Vec::with_capacity(
        layout
            .links
            .len()
            .saturating_add(layout.nodes.len().saturating_mul(2)),
    );
    if body_style.links_before_nodes {
        push_links(layout, node_palette, link_opacity, work_meter, &mut groups)?;
    }
    push_nodes(layout, node_palette, work_meter, &mut groups)?;
    if let Some(fill_color) = text_fill {
        let label_style = LabelStyle {
            family: font_family,
            size: label_font_size,
            weight: style.label_weight,
            fill: fill_color,
        };
        push_labels(
            layout,
            label_texts,
            &body_style,
            label_style,
            measurer,
            work_meter,
            &mut groups,
        )?;
    }
    if !body_style.links_before_nodes {
        push_links(layout, node_palette, link_opacity, work_meter, &mut groups)?;
    }

    with_scene(
        &groups,
        scene_viewport,
        SceneMetadata::default(),
        work_meter,
        visit,
    )
}

fn push_links(
    layout: &SankeyDiagramLayout,
    node_palette: &SankeyNodePalette,
    link_opacity: f64,
    work_meter: &OperationWorkMeter,
    groups: &mut Vec<PositionedGroup<'_>>,
) -> Result<()> {
    for (link_index, link) in layout.links.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        let prepared = node_palette
            .terminal_link(link_index)
            .ok_or_else(|| unsupported("sankey missing prepared link"))?;
        let source = layout
            .nodes
            .get(prepared.source_layout_index)
            .ok_or_else(|| unsupported("sankey link source out of bounds"))?;
        let target = layout
            .nodes
            .get(prepared.target_layout_index)
            .ok_or_else(|| unsupported("sankey link target out of bounds"))?;
        let stroke_css = match prepared.paint {
            SankeyLinkPaint::Solid(css) => css,
            SankeyLinkPaint::Gradient { .. } => {
                return Err(unsupported("sankey gradient link"));
            }
        };
        let Some(base_color) = fill(stroke_css)? else {
            continue;
        };
        // PaintScene has no CSS `mix-blend-mode` primitive; solid default-theme links
        // approximate Parity SVG's `mix-blend-mode: multiply` using `source-over` alpha.
        let color = opacity_color(checked_color(base_color)?, link_opacity)?;
        let sx = source.x1;
        let tx = target.x0;
        let mx = (sx + tx) / 2.0;
        let stroke_width = link.width.max(1.0);
        if ![sx, tx, mx, link.y0, link.y1, stroke_width]
            .into_iter()
            .all(svg_number)
        {
            return Err(unsupported("sankey link geometry"));
        }
        let mut group = PositionedGroup::new(format!("link-{link_index}"), SceneRole::Edge);
        group.path(
            vec![
                ScenePathCommand::MoveTo([sx, link.y0]),
                ScenePathCommand::CubicTo {
                    control1: [mx, link.y0],
                    control2: [mx, link.y1],
                    end: [tx, link.y1],
                },
            ],
            ScenePaint {
                fill: None,
                stroke: Some(SceneStroke::new(color, stroke_width)),
            },
        );
        groups.push(group);
    }
    Ok(())
}

fn push_nodes(
    layout: &SankeyDiagramLayout,
    node_palette: &SankeyNodePalette,
    work_meter: &OperationWorkMeter,
    groups: &mut Vec<PositionedGroup<'_>>,
) -> Result<()> {
    for (node_index, node) in layout.nodes.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        let bounds = scene_box(rect(
            node.x0,
            node.y0,
            node.x1 - node.x0,
            node.y1 - node.y0,
        )?);
        let fill_css = node_palette
            .fill_for(node_index, &node.id)
            .ok_or_else(|| unsupported("sankey missing node fill"))?;
        let Some(fill_color) = fill(fill_css)? else {
            continue;
        };
        let fill_color = checked_color(fill_color)?;
        let mut group = PositionedGroup::new(format!("node-{node_index}"), SceneRole::Node);
        group.push(SceneItem::Rect(SceneRect {
            bounds,
            radius: 0.0,
            paint: ScenePaint {
                fill: Some(fill_color),
                stroke: None,
            },
        }));
        groups.push(group);
    }
    Ok(())
}

fn push_labels<'a>(
    layout: &SankeyDiagramLayout,
    label_texts: &'a [SankeyPreparedLabel],
    body_style: &SankeySvgBodyStyle<'_>,
    label_style: LabelStyle<'a>,
    measurer: &dyn TextMeasurer,
    work_meter: &OperationWorkMeter,
    groups: &mut Vec<PositionedGroup<'a>>,
) -> Result<()> {
    let layout_width = layout.width.max(1.0);
    let dy_px = body_style.label_dy_em() * body_style.label_font_size;
    for (node_index, (node, prepared_label)) in layout.nodes.iter().zip(label_texts).enumerate() {
        let text = prepared_label.text();
        work_meter.charge_emit_work(1 + text.len().div_ceil(32))?;
        if text.is_empty() {
            continue;
        }
        let (x, anchor_str) = body_style.label_position(node, layout_width);
        let baseline_y = (node.y0 + node.y1) / 2.0 + dy_px;
        if !svg_number(x) || !svg_number(baseline_y) {
            return Err(unsupported("sankey label geometry"));
        }
        let anchor = if anchor_str == "end" {
            SceneTextAnchor::End
        } else {
            SceneTextAnchor::Start
        };
        if let Some(positioned) = label(
            text,
            Point::new(x, baseline_y),
            anchor,
            LabelBaseline::Alphabetic,
            label_style,
            measurer,
        )? {
            let mut group =
                PositionedGroup::new(format!("label-{node_index}"), SceneRole::Annotation);
            group.push_label(positioned);
            groups.push(group);
        }
    }
    Ok(())
}

fn parse_opacity(raw: &str) -> Result<f64> {
    let value = raw
        .trim()
        .parse::<f64>()
        .map_err(|_| unsupported("sankey link opacity"))?;
    if !(0.0..=1.0).contains(&value) {
        return Err(unsupported("sankey link opacity"));
    }
    Ok(value)
}

fn validate_font_stack(family: &str, work_meter: &OperationWorkMeter) -> Result<()> {
    work_meter.charge_emit_work(1 + family.len().div_ceil(32))?;
    let stack = parse_css_font_stack(family).ok_or_else(|| unsupported("sankey font stack"))?;
    let mut count = 0usize;
    for (name, generic) in stack.resolved_families() {
        count += 1;
        if count > 32
            || (generic.is_none()
                && (name.len() > 256
                    || name.trim().is_empty()
                    || name
                        .chars()
                        .any(|ch| ch.is_control() || !is_xml_1_0_char(ch))))
        {
            return Err(unsupported("sankey font stack"));
        }
    }
    if count == 0 {
        return Err(unsupported("sankey font stack"));
    }
    Ok(())
}

fn checked_color(color: SceneColor) -> Result<SceneColor> {
    if ![color.red, color.green, color.blue]
        .into_iter()
        .all(|channel| (0.0..=255.0).contains(&channel))
        || !(0.0..=1.0).contains(&color.alpha)
    {
        return Err(unsupported("sankey color channels"));
    }
    Ok(color)
}

fn svg_number(value: f64) -> bool {
    value.is_finite() && value.abs() <= f64::from(f32::MAX)
}

fn nonnegative_svg_number(value: f64) -> bool {
    value >= 0.0 && svg_number(value)
}

fn positive_svg_number(value: f64) -> bool {
    svg_number(value) && canonicalize_number(value) > 0.0
}
