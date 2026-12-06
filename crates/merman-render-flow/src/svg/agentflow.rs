//! The facade supplies container ordinals from the prepared Flowchart projection.

use merman_render_core::theme_svg::edge_label_background::{adaptive_text_ink, literal_fill};
use merman_theme_contract::v2::Color;

use crate::style::node::PreparedNodeTerminal;

use super::FlowchartRenderCtx;

pub(super) use crate::stylesheet::ContainerPalette;

pub(super) fn container_color_slot(ctx: &FlowchartRenderCtx<'_>, id: &str) -> Option<usize> {
    let ordinal = ctx.model.subgraph_color_ordinal(id)?;
    ctx.palette.slot_for_ordinal(ctx.diagram_type, ordinal)
}

pub(super) fn collapsed_palette_fill(
    ctx: &FlowchartRenderCtx<'_>,
    terminal: &PreparedNodeTerminal,
    color_slot: Option<usize>,
) -> Option<Color> {
    if ctx.native.is_some()
        || terminal.source.fill.is_some()
        || terminal.has_structural_fill
        || terminal.source.resets_paint
        || terminal.source.known_fill_opacity != Some(1.0)
        || ctx.root.has_theme_css()
    {
        return None;
    }
    literal_fill(ctx.palette.background_color(color_slot?)?)
}

pub(super) fn collapsed_palette_label_ink(
    ctx: &FlowchartRenderCtx<'_>,
    terminal: &PreparedNodeTerminal,
    fill: Color,
    default_ink: &str,
) -> Option<&'static str> {
    if terminal.has_structural_label_foreground
        || terminal.source.has_source_label_foreground()
        || ctx.root.explicit().node_or_root_text_color()
    {
        return None;
    }
    adaptive_text_ink(fill, literal_fill(default_ink)?)
}
