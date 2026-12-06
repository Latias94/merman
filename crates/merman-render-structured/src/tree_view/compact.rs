use merman_model::{
    OperationPhase, families::tree_view::TreeViewDiagramModel, presentation::PresentationConfig,
};
use merman_render_core::{
    Result,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    text::TextMeasurer,
};

use super::{
    TREE_VIEW_DIRECTORY_NODE_TYPE, TreeViewCssBinding, TreeViewDiagramLayout, TreeViewNodeLayout,
    highlight_allowance, highlight_rect_width, is_tree_view_highlight_class,
    svg::{check_portable_label_font_size, root_viewport_spec},
    tree_view_text_styles,
};

#[cfg(test)]
mod tests;

/// Projects the prepared, iconless Tree View into native paint.
#[allow(clippy::too_many_arguments)]
pub fn with_tree_view_compact_scene<T>(
    layout: &TreeViewDiagramLayout,
    model: &TreeViewDiagramModel,
    theme: &TreeViewCssBinding,
    _effective_config: &PresentationConfig,
    require_portable: bool,
    measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    check_portable_label_font_size(theme, require_portable)?;
    work_meter.checkpoint(OperationPhase::Emit)?;
    if !theme.label_font_size_verified {
        return Err(unsupported("treeView font size"));
    }

    let mut highlight_count = 0;
    for node in &layout.nodes {
        work_meter.charge_emit_work(1 + class_work(node))?;
        // The prepared icon includes per-node overrides and filename/extension resolution.
        if node.resolved_icon.is_some() {
            return Err(unsupported("treeView node icons"));
        }
        if let Some(css_class) = node.css_class.as_deref()
            && css_class
                .split_whitespace()
                .any(|token| token.starts_with("treeView-"))
        {
            return Err(unsupported("treeView built-in css class"));
        }
        highlight_count += usize::from(is_tree_view_highlight_class(node.css_class.as_deref()));
    }
    let mut width_before_highlight =
        layout.total_width - highlight_allowance(highlight_count, theme);
    let view_box = root_viewport
        .plan(root_viewport_spec(layout, theme)?)?
        .view_box()
        .ok_or_else(|| unsupported("treeView scene requires a viewBox"))?;
    let viewport = SceneViewport {
        view_box: SceneBox {
            x: view_box.min_x,
            y: view_box.min_y,
            width: view_box.width,
            height: view_box.height,
        },
        width: view_box.width,
        height: view_box.height,
        canvas,
    };
    let [label, directory, description] =
        tree_view_text_styles(&theme.font_family, theme.label_font_size, theme);
    let label_color = ink(&theme.label_color)?;
    let native = theme
        .native
        .as_ref()
        .map(|style| -> Result<_> {
            Ok(NativePaint {
                surface: paint(&style.node_fill.to_string(), "none", 0.0)?,
                on_highlight: ink(&style.on_highlight.to_string())?,
            })
        })
        .transpose()?;
    let style = TreeViewPaint {
        label: StyledLabelStyle::from_text_style(&label, label_color)?,
        directory: StyledLabelStyle::from_text_style(&directory, label_color)?,
        description: StyledLabelStyle::from_text_style(
            &description,
            ink(&theme.description_color)?,
        )?,
        highlight: paint(&theme.highlight_bg, &theme.highlight_stroke, 1.0)?,
        native,
    };
    let guide = ink(&theme.line_color)?;

    let mut groups = Vec::new();
    let mut nodes = layout.nodes.iter();
    for (index, line) in layout.lines.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        if line.kind == "horizontal"
            && let Some(node) = nodes.next()
        {
            groups.push(node_group(
                node,
                &mut width_before_highlight,
                theme,
                &style,
                measurer,
                work_meter,
            )?);
        }
        work_meter.charge_emit_work(2)?;
        if [line.x1, line.y1, line.x2, line.y2, line.stroke_width]
            .into_iter()
            .any(|value| !value.is_finite())
            || line.stroke_width < 0.0
        {
            return Err(unsupported("treeView guide geometry"));
        }
        let mut group = PositionedGroup::new(format!("guide-{index}"), SceneRole::Edge);
        group.line(
            [line.x1, line.y1],
            [line.x2, line.y2],
            SceneStroke::new(guide, line.stroke_width),
        );
        groups.push(group);
    }
    for node in nodes {
        groups.push(node_group(
            node,
            &mut width_before_highlight,
            theme,
            &style,
            measurer,
            work_meter,
        )?);
    }
    with_scene(
        &groups,
        viewport,
        SceneMetadata {
            title: model.acc_title.as_deref().filter(|text| !text.is_empty()),
            description: model.acc_descr.as_deref().filter(|text| !text.is_empty()),
        },
        work_meter,
        visit,
    )
}

struct TreeViewPaint<'a> {
    label: StyledLabelStyle<'a>,
    directory: StyledLabelStyle<'a>,
    description: StyledLabelStyle<'a>,
    highlight: ScenePaint,
    native: Option<NativePaint>,
}

struct NativePaint {
    surface: ScenePaint,
    on_highlight: SceneColor,
}

fn node_group<'a>(
    node: &'a TreeViewNodeLayout,
    width_before_highlight: &mut f64,
    theme: &TreeViewCssBinding,
    style: &TreeViewPaint<'a>,
    measurer: &dyn TextMeasurer,
    meter: &OperationWorkMeter,
) -> Result<PositionedGroup<'a>> {
    meter.charge_emit_work(1 + class_work(node))?;
    let highlighted = is_tree_view_highlight_class(node.css_class.as_deref());
    let mut group = PositionedGroup::new(format!("node-{}", node.id), SceneRole::Node);
    let surface = if highlighted {
        let width = highlight_rect_width(width_before_highlight, node.x, theme);
        Some((width, 3.0, style.highlight))
    } else {
        style
            .native
            .as_ref()
            .map(|native| (node.width, 0.0, native.surface))
    };
    if let Some((width, radius, paint)) = surface {
        let x = node.x;
        let y = node.y + 1.0;
        let height = (node.height - 2.0).max(0.0);
        rect(x, y, width, height)?;
        if width > 0.0 && height > 0.0 {
            group.push(SceneItem::Rect(SceneRect {
                bounds: SceneBox {
                    x,
                    y,
                    width,
                    height,
                },
                radius,
                paint,
            }));
        }
    }

    let mut label = if node.node_type == TREE_VIEW_DIRECTORY_NODE_TYPE {
        style.directory
    } else {
        style.label
    };
    let mut description = style.description;
    if highlighted && let Some(native) = &style.native {
        label.base.fill = native.on_highlight;
        description.base.fill = native.on_highlight;
    }
    push_label(
        &mut group,
        &node.name,
        Point::new(node.label_x, node.label_y),
        label,
        measurer,
        meter,
    )?;
    if let (Some(text), Some(x)) = (node.description.as_deref(), node.description_x) {
        push_label(
            &mut group,
            text,
            Point::new(x, node.label_y),
            description,
            measurer,
            meter,
        )?;
    }
    Ok(group)
}

fn class_work(node: &TreeViewNodeLayout) -> usize {
    node.css_class
        .as_deref()
        .map_or(0, |text| text.len().div_ceil(32))
}

fn push_label<'a>(
    group: &mut PositionedGroup<'a>,
    text: &'a str,
    at: Point,
    style: StyledLabelStyle<'a>,
    measurer: &dyn TextMeasurer,
    meter: &OperationWorkMeter,
) -> Result<()> {
    meter.charge_emit_work(1 + text.len().div_ceil(32))?;
    // Parity labels use white-space: pre, which PaintScene v1 cannot express.
    if text.starts_with(' ')
        || text.ends_with(' ')
        || text.contains(['\t', '\r', '\n'])
        || text.as_bytes().windows(2).any(|pair| pair == b"  ")
    {
        return Err(unsupported("treeView preserved whitespace"));
    }
    if let Some(label) = label_styled(
        text,
        at,
        SceneTextAnchor::Start,
        LabelBaseline::Middle,
        style,
        measurer,
    )? {
        group.push_label(label);
    }
    Ok(())
}
