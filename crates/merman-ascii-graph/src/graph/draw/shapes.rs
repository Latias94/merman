use super::{Canvas, CooperativeSurface, RawCanvas};
use crate::color::AsciiColorRole;
use crate::error::{AsciiError, Result};
use crate::graph::charset::GraphCharset;
use crate::graph::layout::NodeLayout;
use crate::graph::model::{GraphNodeShape, GraphNodeStyle};
use crate::graph::shape::GraphNodeShapeSemantics;
use crate::graph::surface::OutputTransform;
use crate::operation::AsciiExecution;
use crate::options::GraphLayoutPolicy;

pub(super) fn draw_node_foreground(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
    layout_policy: &GraphLayoutPolicy,
) -> Result<()> {
    match layout.shape {
        GraphNodeShape::Rect => draw_rect_node(canvas, layout, charset),
        GraphNodeShape::StateWithTitle => draw_rect_node(canvas, layout, charset),
        GraphNodeShape::Rounded => draw_rounded_node(canvas, layout, charset),
        GraphNodeShape::Circle => draw_circle_node(canvas, layout, charset),
        GraphNodeShape::Stadium => draw_stadium_node(canvas, layout, charset),
        GraphNodeShape::DoubleCircle => draw_double_circle_node(canvas, layout, charset),
        GraphNodeShape::Diamond => draw_diamond_node(canvas, layout, charset),
        GraphNodeShape::Subroutine => draw_subroutine_node(canvas, layout, charset, layout_policy),
        GraphNodeShape::Cylinder => draw_cylinder_node(canvas, layout, charset, layout_policy),
        GraphNodeShape::LeanRight => draw_lean_node(canvas, layout, charset),
        GraphNodeShape::LeanLeft => draw_lean_node(canvas, layout, charset),
        GraphNodeShape::ManualInput => draw_manual_input_node(canvas, layout, charset),
        GraphNodeShape::Datastore => draw_datastore_node(canvas, layout, charset),
        GraphNodeShape::BowTie => draw_bow_tie_node(canvas, layout, charset),
        GraphNodeShape::Document => draw_document_node(canvas, layout, charset),
        GraphNodeShape::StackedDocument => draw_stacked_document_node(canvas, layout, charset),
        GraphNodeShape::LinedDocument => draw_lined_document_node(canvas, layout, charset),
        GraphNodeShape::TaggedDocument => draw_tagged_document_node(canvas, layout, charset),
        GraphNodeShape::StackedRect => draw_stacked_rect_node(canvas, layout, charset),
        GraphNodeShape::LinedRect => draw_lined_rect_node(canvas, layout, charset),
        GraphNodeShape::TaggedRect => draw_tagged_rect_node(canvas, layout, charset),
        GraphNodeShape::PaperTape => draw_paper_tape_node(canvas, layout, charset),
        GraphNodeShape::Text => Ok(()),
        GraphNodeShape::Hexagon => draw_hexagon_node(canvas, layout, charset),
        GraphNodeShape::Asymmetric => draw_asymmetric_node(canvas, layout, charset),
        GraphNodeShape::Trapezoid => draw_trapezoid_node(canvas, layout, charset),
        GraphNodeShape::TrapezoidAlt => draw_trapezoid_alt_node(canvas, layout, charset),
        GraphNodeShape::StateStart => draw_state_start_node(canvas, layout, charset),
        GraphNodeShape::StateEnd => draw_state_end_node(canvas, layout, charset),
        GraphNodeShape::ForkJoinHorizontal => draw_fork_join_node(canvas, layout, charset, false),
        GraphNodeShape::ForkJoinVertical => draw_fork_join_node(canvas, layout, charset, true),
        GraphNodeShape::Choice => draw_choice_node(canvas, layout),
    }
}

fn set_node_border(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    ch: char,
    style: GraphNodeStyle,
) -> Result<()> {
    if let Some(color) = style.border {
        canvas.set_color(x, y, ch, color)
    } else {
        canvas.set_role(x, y, ch, AsciiColorRole::NodeBorder)
    }
}

fn write_node_text(
    canvas: &mut Canvas<'_>,
    x: usize,
    y: usize,
    text: &str,
    style: GraphNodeStyle,
) -> Result<()> {
    if let Some(color) = style.text {
        canvas.write_text_color(x, y, text, color)
    } else {
        canvas.write_text_role(x, y, text, AsciiColorRole::Text)
    }
}

fn draw_rect_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let right = layout.right();
    let bottom = layout.bottom();

    set_node_border(canvas, layout.x, layout.y, charset.top_left, layout.style)?;
    set_node_border(canvas, right, layout.y, charset.top_right, layout.style)?;
    set_node_border(canvas, layout.x, bottom, charset.bottom_left, layout.style)?;
    set_node_border(canvas, right, bottom, charset.bottom_right, layout.style)?;

    for x in (layout.x + 1)..right {
        set_node_border(canvas, x, layout.y, charset.horizontal, layout.style)?;
        set_node_border(canvas, x, bottom, charset.horizontal, layout.style)?;
    }

    for y in (layout.y + 1)..bottom {
        set_node_border(canvas, layout.x, y, charset.vertical, layout.style)?;
        set_node_border(canvas, right, y, charset.vertical, layout.style)?;
    }

    Ok(())
}

fn draw_rounded_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: charset.rounded_top_left,
            top_right: charset.rounded_top_right,
            bottom_left: charset.rounded_bottom_left,
            bottom_right: charset.rounded_bottom_right,
        },
    )
}

fn draw_circle_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: if charset.unicode { '◯' } else { 'o' },
            top_right: if charset.unicode { '◯' } else { 'o' },
            bottom_left: if charset.unicode { '◯' } else { 'o' },
            bottom_right: if charset.unicode { '◯' } else { 'o' },
        },
    )
}

fn draw_stadium_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let corners = if layout.height == 3 || !charset.unicode {
        RoundedCorners {
            top_left: '(',
            top_right: ')',
            bottom_left: '(',
            bottom_right: ')',
        }
    } else {
        RoundedCorners {
            top_left: charset.rounded_top_left,
            top_right: charset.rounded_top_right,
            bottom_left: charset.rounded_bottom_left,
            bottom_right: charset.rounded_bottom_right,
        }
    };

    draw_node_with_corners(canvas, layout, charset, corners)
}

fn draw_double_circle_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: if charset.unicode { '◎' } else { '@' },
            top_right: if charset.unicode { '◎' } else { '@' },
            bottom_left: if charset.unicode { '◎' } else { '@' },
            bottom_right: if charset.unicode { '◎' } else { '@' },
        },
    )
}

#[derive(Debug, Clone, Copy)]
struct RoundedCorners {
    top_left: char,
    top_right: char,
    bottom_left: char,
    bottom_right: char,
}

fn draw_node_with_corners(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
    corners: RoundedCorners,
) -> Result<()> {
    let right = layout.right();
    let bottom = layout.bottom();

    set_node_border(canvas, layout.x, layout.y, corners.top_left, layout.style)?;
    set_node_border(canvas, right, layout.y, corners.top_right, layout.style)?;
    set_node_border(canvas, layout.x, bottom, corners.bottom_left, layout.style)?;
    set_node_border(canvas, right, bottom, corners.bottom_right, layout.style)?;

    for x in (layout.x + 1)..right {
        set_node_border(canvas, x, layout.y, charset.horizontal, layout.style)?;
        set_node_border(canvas, x, bottom, charset.horizontal, layout.style)?;
    }

    for y in (layout.y + 1)..bottom {
        set_node_border(canvas, layout.x, y, charset.vertical, layout.style)?;
        set_node_border(canvas, right, y, charset.vertical, layout.style)?;
    }

    Ok(())
}

fn draw_diamond_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let right = layout.right();
    let bottom = layout.bottom();
    let center_y = layout.center_y();

    set_node_border(
        canvas,
        layout.x,
        layout.y,
        charset.rounded_top_left,
        layout.style,
    )?;
    set_node_border(
        canvas,
        right,
        layout.y,
        charset.rounded_top_right,
        layout.style,
    )?;
    // The second row is the sloped shoulder of the diamond. Repeating the
    // rounded corners here makes Unicode output look like two stacked boxes.
    let (top_left_slope, top_right_slope) = if charset.unicode {
        ('╱', '╲')
    } else {
        ('/', '\\')
    };
    if layout.y + 1 < center_y {
        set_node_border(canvas, layout.x, layout.y + 1, top_left_slope, layout.style)?;
        set_node_border(canvas, right, layout.y + 1, top_right_slope, layout.style)?;
    }
    set_node_border(canvas, layout.x, center_y, '<', layout.style)?;
    set_node_border(canvas, right, center_y, '>', layout.style)?;
    let (bottom_left_slope, bottom_right_slope) = if charset.unicode {
        ('╲', '╱')
    } else {
        ('\\', '/')
    };
    if bottom - 1 > center_y {
        set_node_border(
            canvas,
            layout.x,
            bottom - 1,
            bottom_left_slope,
            layout.style,
        )?;
        set_node_border(canvas, right, bottom - 1, bottom_right_slope, layout.style)?;
    }
    set_node_border(
        canvas,
        layout.x,
        bottom,
        charset.rounded_bottom_left,
        layout.style,
    )?;
    set_node_border(
        canvas,
        right,
        bottom,
        charset.rounded_bottom_right,
        layout.style,
    )?;

    for x in (layout.x + 1)..right {
        set_node_border(canvas, x, layout.y, charset.horizontal, layout.style)?;
        set_node_border(canvas, x, bottom, charset.horizontal, layout.style)?;
    }

    Ok(())
}

fn draw_subroutine_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
    layout_policy: &GraphLayoutPolicy,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;
    if layout.width > 3 {
        let decoration_inset = 1 + usize::from(layout_policy.node_padding_x > 0);
        let left_inner = layout.x + decoration_inset;
        let right_inner = layout.right().saturating_sub(decoration_inset);
        for y in (layout.y + 1)..layout.bottom() {
            set_node_border(canvas, left_inner, y, charset.vertical, layout.style)?;
            set_node_border(canvas, right_inner, y, charset.vertical, layout.style)?;
        }
        let text_y = layout.y + 1 + layout_policy.node_padding_y;
        for x in (left_inner + 1)..right_inner {
            canvas.set(x, text_y, ' ')?;
        }
    }
    Ok(())
}

fn draw_cylinder_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
    layout_policy: &GraphLayoutPolicy,
) -> Result<()> {
    draw_rounded_node(canvas, layout, charset)?;
    if !layout_policy.expands_routing_space() {
        // Cylinder sizing reserves a cell on either side of the text and its padding.
        // Use those cells for the lid even when the first interior row contains text.
        let lid_y = layout.y + 1;
        let left = layout.x + 1;
        let right = layout.right() - 1;
        set_node_border(
            canvas,
            left,
            lid_y,
            charset.rounded_bottom_left,
            layout.style,
        )?;
        set_node_border(
            canvas,
            right,
            lid_y,
            charset.rounded_bottom_right,
            layout.style,
        )?;
        if label_content_y(layout) > lid_y {
            for x in (left + 1)..right {
                set_node_border(canvas, x, lid_y, charset.horizontal, layout.style)?;
            }
        }
        return Ok(());
    }
    if layout.height > 3 {
        for x in (layout.x + 1)..layout.right() {
            set_node_border(canvas, x, layout.y + 1, charset.horizontal, layout.style)?;
        }
    }
    let text_y = layout.y + 1 + layout_policy.node_padding_y;
    for x in (layout.x + 1)..layout.right() {
        canvas.set(x, text_y, ' ')?;
    }
    Ok(())
}

fn draw_lean_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let lean_right = layout.shape == GraphNodeShape::LeanRight;
    let top = layout.y;
    let bottom = layout.bottom();
    let semantics = GraphNodeShapeSemantics::new(layout.shape);
    let (top_left, top_right) =
        semantics
            .horizontal_span(layout, top)
            .ok_or(AsciiError::UnsupportedFeature {
                diagram_type: "flowchart",
                feature: "nodes without a top contour",
            })?;
    let (bottom_left, bottom_right) =
        semantics
            .horizontal_span(layout, bottom)
            .ok_or(AsciiError::UnsupportedFeature {
                diagram_type: "flowchart",
                feature: "nodes without a bottom contour",
            })?;

    set_node_border(
        canvas,
        top_left,
        top,
        if lean_right { '/' } else { '\\' },
        layout.style,
    )?;
    set_node_border(
        canvas,
        top_right,
        top,
        if lean_right { '\\' } else { '/' },
        layout.style,
    )?;
    set_node_border(
        canvas,
        bottom_left,
        bottom,
        if lean_right { '\\' } else { '/' },
        layout.style,
    )?;
    set_node_border(
        canvas,
        bottom_right,
        bottom,
        if lean_right { '/' } else { '\\' },
        layout.style,
    )?;

    let top_inner_start = top_left + 1;
    let top_inner_end = top_right;
    for x in top_inner_start..top_inner_end {
        set_node_border(canvas, x, top, charset.horizontal, layout.style)?;
    }

    let bottom_inner_start = bottom_left + 1;
    let bottom_inner_end = bottom_right;
    for x in bottom_inner_start..bottom_inner_end {
        set_node_border(canvas, x, bottom, charset.horizontal, layout.style)?;
    }

    let start_y = top + 1;
    let end_y = bottom.saturating_sub(1);
    for y in start_y..=end_y {
        let (left_x, right_x) =
            semantics
                .horizontal_span(layout, y)
                .ok_or(AsciiError::UnsupportedFeature {
                    diagram_type: "flowchart",
                    feature: "nodes without a row contour",
                })?;
        set_node_border(
            canvas,
            left_x,
            y,
            if lean_right { '/' } else { '\\' },
            layout.style,
        )?;
        set_node_border(
            canvas,
            right_x,
            y,
            if lean_right { '\\' } else { '/' },
            layout.style,
        )?;
        for x in (left_x + 1)..right_x {
            canvas.set(x, y, ' ')?;
        }
    }

    Ok(())
}

fn draw_datastore_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;

    let right = layout.right();
    for y in (layout.y + 1)..layout.bottom() {
        set_node_border(canvas, layout.x, y, ' ', layout.style)?;
        set_node_border(canvas, right, y, ' ', layout.style)?;
    }
    Ok(())
}

fn draw_document_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;

    let bottom = layout.bottom();
    let fold_start = layout.right().saturating_sub(2);
    for x in layout.x..=layout.right() {
        let ch = if x >= fold_start { '/' } else { '~' };
        set_node_border(canvas, x, bottom, ch, layout.style)?;
    }
    Ok(())
}

fn draw_stacked_rect_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;
    draw_stacked_decorator(canvas, layout, charset)
}

fn draw_lined_rect_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;
    draw_lined_decorator(canvas, layout, charset)
}

fn draw_tagged_rect_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;
    draw_tagged_decorator(canvas, layout)
}

fn draw_stacked_document_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_document_node(canvas, layout, charset)?;
    draw_stacked_decorator(canvas, layout, charset)
}

fn draw_lined_document_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_document_node(canvas, layout, charset)?;
    draw_lined_decorator(canvas, layout, charset)
}

fn draw_tagged_document_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_document_node(canvas, layout, charset)?;
    draw_tagged_decorator(canvas, layout)
}

fn draw_stacked_decorator(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    if layout.width < 6 || layout.height < 4 {
        return Ok(());
    }
    let inner_right = layout.right().saturating_sub(2);
    let inner_bottom = layout.bottom().saturating_sub(1);
    for y in (layout.y + 1)..inner_bottom {
        set_node_border(canvas, inner_right, y, charset.vertical, layout.style)?;
    }
    for x in (layout.x + 2)..inner_right {
        set_node_border(canvas, x, inner_bottom, charset.horizontal, layout.style)?;
    }
    Ok(())
}

fn draw_lined_decorator(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    if layout.width < 7 {
        return Ok(());
    }
    let left_inner = layout.x + 2;
    let right_inner = layout.right().saturating_sub(2);
    for y in (layout.y + 1)..layout.bottom() {
        set_node_border(canvas, left_inner, y, charset.vertical, layout.style)?;
        set_node_border(canvas, right_inner, y, charset.vertical, layout.style)?;
    }
    Ok(())
}

fn draw_tagged_decorator(canvas: &mut Canvas<'_>, layout: &NodeLayout) -> Result<()> {
    let right = layout.right();
    let center_y = layout.center_y();
    if center_y > layout.y {
        set_node_border(canvas, right, center_y - 1, '\\', layout.style)?;
    }
    set_node_border(canvas, right, center_y, '>', layout.style)?;
    if center_y < layout.bottom() {
        set_node_border(canvas, right, center_y + 1, '/', layout.style)?;
    }
    Ok(())
}

fn draw_manual_input_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let right = layout.right();
    let bottom = layout.bottom();
    let sloped_left_y = (layout.y + 1).min(bottom);

    set_node_border(canvas, layout.x, sloped_left_y, '/', layout.style)?;
    set_node_border(canvas, right, layout.y, charset.top_right, layout.style)?;
    set_node_border(canvas, layout.x, bottom, charset.bottom_left, layout.style)?;
    set_node_border(canvas, right, bottom, charset.bottom_right, layout.style)?;
    for x in (layout.x + 1)..right {
        set_node_border(canvas, x, layout.y, charset.horizontal, layout.style)?;
        set_node_border(canvas, x, bottom, charset.horizontal, layout.style)?;
    }
    for y in (sloped_left_y + 1)..bottom {
        set_node_border(canvas, layout.x, y, charset.vertical, layout.style)?;
    }
    for y in (layout.y + 1)..bottom {
        set_node_border(canvas, right, y, charset.vertical, layout.style)?;
    }
    Ok(())
}

fn draw_bow_tie_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let right = layout.right();
    let bottom = layout.bottom();

    set_node_border(canvas, layout.x, layout.y, charset.top_left, layout.style)?;
    set_node_border(canvas, right, layout.y, charset.top_right, layout.style)?;
    set_node_border(canvas, layout.x, bottom, charset.bottom_left, layout.style)?;
    set_node_border(canvas, right, bottom, charset.bottom_right, layout.style)?;
    for x in (layout.x + 1)..right {
        set_node_border(canvas, x, layout.y, charset.horizontal, layout.style)?;
        set_node_border(canvas, x, bottom, charset.horizontal, layout.style)?;
    }
    for y in (layout.y + 1)..bottom {
        set_node_border(canvas, layout.x, y, ')', layout.style)?;
        set_node_border(canvas, right, y, '(', layout.style)?;
    }
    Ok(())
}

fn draw_paper_tape_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_rect_node(canvas, layout, charset)?;
    for x in (layout.x + 1)..layout.right() {
        set_node_border(canvas, x, layout.y, '~', layout.style)?;
        set_node_border(canvas, x, layout.bottom(), '~', layout.style)?;
    }
    Ok(())
}

fn draw_hexagon_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: if charset.unicode { '⌜' } else { '*' },
            top_right: if charset.unicode { '⌝' } else { '*' },
            bottom_left: if charset.unicode { '⌞' } else { '*' },
            bottom_right: if charset.unicode { '⌟' } else { '*' },
        },
    )
}

fn draw_asymmetric_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: if charset.unicode { '▷' } else { '>' },
            top_right: if charset.unicode { '┐' } else { '+' },
            bottom_left: if charset.unicode { '▷' } else { '>' },
            bottom_right: if charset.unicode { '┘' } else { '+' },
        },
    )
}

fn draw_trapezoid_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: '/',
            top_right: '\\',
            bottom_left: if charset.unicode { '└' } else { '+' },
            bottom_right: if charset.unicode { '┘' } else { '+' },
        },
    )
}

fn draw_trapezoid_alt_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: if charset.unicode { '┌' } else { '+' },
            top_right: if charset.unicode { '┐' } else { '+' },
            bottom_left: '\\',
            bottom_right: '/',
        },
    )
}

fn draw_state_start_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let symbol = if charset.unicode { '●' } else { '*' };
    draw_state_pseudo_node(canvas, layout, charset, symbol)
}

fn draw_state_end_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
) -> Result<()> {
    let symbol = if charset.unicode { '◎' } else { '@' };
    draw_state_pseudo_node(canvas, layout, charset, symbol)
}

fn draw_state_pseudo_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
    symbol: char,
) -> Result<()> {
    draw_node_with_corners(
        canvas,
        layout,
        charset,
        RoundedCorners {
            top_left: charset.rounded_top_left,
            top_right: charset.rounded_top_right,
            bottom_left: charset.rounded_bottom_left,
            bottom_right: charset.rounded_bottom_right,
        },
    )?;
    let symbol = symbol.to_string();
    write_node_text(
        canvas,
        layout.center_x(),
        layout.center_y(),
        &symbol,
        layout.style,
    )
}

fn draw_fork_join_node(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    charset: &GraphCharset,
    vertical: bool,
) -> Result<()> {
    if vertical {
        for y in layout.y..=layout.bottom() {
            set_node_border(
                canvas,
                layout.center_x(),
                y,
                charset.thick_vertical,
                layout.style,
            )?;
        }
    } else {
        for x in layout.x..=layout.right() {
            set_node_border(
                canvas,
                x,
                layout.center_y(),
                charset.thick_horizontal,
                layout.style,
            )?;
        }
    }
    Ok(())
}

fn draw_choice_node(canvas: &mut Canvas<'_>, layout: &NodeLayout) -> Result<()> {
    let center_x = layout.center_x();
    let center_y = layout.center_y();
    set_node_border(
        canvas,
        center_x.saturating_sub(1),
        layout.y,
        '/',
        layout.style,
    )?;
    set_node_border(canvas, center_x + 1, layout.y, '\\', layout.style)?;
    set_node_border(canvas, layout.x, center_y, '<', layout.style)?;
    set_node_border(canvas, layout.right(), center_y, '>', layout.style)?;
    set_node_border(
        canvas,
        center_x.saturating_sub(1),
        layout.bottom(),
        '\\',
        layout.style,
    )?;
    set_node_border(canvas, center_x + 1, layout.bottom(), '/', layout.style)
}

pub(super) fn redraw_transformed_node_compartments(
    canvas: &mut RawCanvas,
    layouts: &[NodeLayout],
    charset: &GraphCharset,
    transform: OutputTransform,
    width: usize,
    height: usize,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    let mut surface = CooperativeSurface::new(canvas, execution);
    for layout in layouts {
        execution.checkpoint(merman_model::OperationPhase::Emit)?;
        if !matches!(
            layout.shape,
            GraphNodeShape::Rect | GraphNodeShape::StateWithTitle
        ) {
            continue;
        }
        if layout.label.compartment_breaks().is_empty() {
            continue;
        }
        let node_left = transform.text_x(layout.x, layout.width, width);
        let node_top = match transform {
            OutputTransform::VerticalMirror => transform.text_y(layout.bottom(), height),
            OutputTransform::Identity | OutputTransform::HorizontalMirror => layout.y,
        };
        let node_right = node_left.saturating_add(layout.width.saturating_sub(1));
        let node_bottom = node_top.saturating_add(layout.height.saturating_sub(1));
        let content_y = transformed_label_content_y(layout, transform, height);
        for &section_start in layout.label.compartment_breaks() {
            let divider_y = content_y
                .saturating_add(layout.label.line_y_offset(section_start).saturating_sub(1));
            if divider_y <= node_top || divider_y >= node_bottom {
                continue;
            }

            set_node_border(
                &mut surface,
                node_left,
                divider_y,
                charset.compartment_left,
                layout.style,
            )?;
            set_node_border(
                &mut surface,
                node_right,
                divider_y,
                charset.compartment_right,
                layout.style,
            )?;
            for x in (node_left + 1)..node_right {
                set_node_border(&mut surface, x, divider_y, charset.horizontal, layout.style)?;
            }
        }
    }
    Ok(())
}

pub(super) fn redraw_transformed_node_labels(
    canvas: &mut Canvas<'_>,
    layouts: &[NodeLayout],
    transform: OutputTransform,
    width: usize,
    height: usize,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    let mut surface = CooperativeSurface::new(canvas, execution);
    for layout in layouts {
        execution.checkpoint(merman_model::OperationPhase::Emit)?;
        if !node_shape_draws_centered_label(layout.shape) {
            continue;
        }
        redraw_transformed_node_label(&mut surface, layout, transform, width, height)?;
    }
    Ok(())
}

fn node_shape_draws_centered_label(shape: GraphNodeShape) -> bool {
    !matches!(
        shape,
        GraphNodeShape::StateStart
            | GraphNodeShape::StateEnd
            | GraphNodeShape::Choice
            | GraphNodeShape::ForkJoinHorizontal
            | GraphNodeShape::ForkJoinVertical
    )
}

fn redraw_transformed_node_label(
    canvas: &mut Canvas<'_>,
    layout: &NodeLayout,
    transform: OutputTransform,
    width: usize,
    height: usize,
) -> Result<()> {
    let content_y = label_content_y(layout);
    let transformed_content_y = transformed_label_content_y(layout, transform, height);

    for (line_index, line) in layout.label.lines().iter().enumerate() {
        let text_width = layout.label.line_width(line);
        let text_y = if layout.label.is_tabular() {
            transform.text_y(
                transformed_content_y + layout.label.line_y_offset(line_index),
                height,
            )
        } else {
            content_y + layout.label.line_y_offset(line_index)
        };
        let block_width = if layout.label.uses_tabular_block_width(line_index) {
            layout.label.width()
        } else {
            text_width
        };
        let text_x = node_label_x(layout, text_y, block_width);
        clear_text_span(
            canvas,
            transform.text_x(text_x, block_width, width),
            transform.text_y(text_y, height),
            text_width,
        )?;
    }

    for (line_index, line) in layout.label.lines().iter().enumerate() {
        let text_width = layout.label.line_width(line);
        let transformed_y = transformed_content_y + layout.label.line_y_offset(line_index);
        let contour_y = transform.text_y(transformed_y, height);
        let block_width = if layout.label.uses_tabular_block_width(line_index) {
            layout.label.width()
        } else {
            text_width
        };
        let text_x = node_label_x(layout, contour_y, block_width);
        let transformed_x = transform.text_x(text_x, block_width, width);
        let role = if layout.label.is_tabular() && line_index == 0 && layout.label.lines().len() > 1
        {
            AsciiColorRole::Title
        } else if layout.label.is_tabular()
            && line
                .split_whitespace()
                .any(|word| matches!(word.trim_end_matches(','), "PK" | "FK" | "UK"))
        {
            AsciiColorRole::StatusEmphasis
        } else {
            AsciiColorRole::Text
        };
        if layout.style.text.is_some() {
            write_node_text(canvas, transformed_x, transformed_y, line, layout.style)?;
        } else {
            canvas.write_text_role(transformed_x, transformed_y, line, role)?;
        }
    }
    Ok(())
}

pub(super) fn node_label_x(layout: &NodeLayout, y: usize, text_width: usize) -> usize {
    let (left, right) = GraphNodeShapeSemantics::new(layout.shape)
        .horizontal_span(layout, y)
        .unwrap_or((layout.x, layout.right()));
    left + centered_label_offset(right - left + 1, text_width)
}

pub(super) fn label_content_y(layout: &NodeLayout) -> usize {
    if layout.shape == GraphNodeShape::Text {
        layout.y
    } else {
        let inner_height = layout.height.saturating_sub(2);
        layout.y + 1 + inner_height.saturating_sub(layout.label.content_height()) / 2
    }
}

fn transformed_label_content_y(
    layout: &NodeLayout,
    transform: OutputTransform,
    height: usize,
) -> usize {
    let content_y = label_content_y(layout);
    let last_line_y = content_y
        + layout
            .label
            .line_y_offset(layout.label.lines().len().saturating_sub(1));
    match transform {
        OutputTransform::VerticalMirror => height.saturating_sub(1).saturating_sub(last_line_y),
        OutputTransform::Identity | OutputTransform::HorizontalMirror => content_y,
    }
}

fn clear_text_span(canvas: &mut Canvas<'_>, x: usize, y: usize, text_width: usize) -> Result<()> {
    for offset in 0..text_width {
        canvas.set(x + offset, y, ' ')?;
    }
    Ok(())
}

pub(super) fn centered_label_offset(width: usize, text_width: usize) -> usize {
    let center = width.saturating_sub(1) / 2 + 1;
    center.saturating_sub(text_width.div_ceil(2))
}
