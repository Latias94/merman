use super::*;

pub(super) fn state_is_hidden(ctx: &StateRenderCtx<'_>, id: &str) -> bool {
    ctx.style_plan
        .svg_visibility(ctx.states, ctx.edges, ctx.work_meter)
        .map_or(true, |visibility| visibility.is_hidden(id))
}

pub(super) fn state_data_look<'a>(ctx: &'a StateRenderCtx<'_>) -> &'a str {
    let look = ctx.serialized_diagram_look.trim();
    if look.is_empty() { "classic" } else { look }
}

pub(super) fn state_effective_look<'a>(ctx: &'a StateRenderCtx<'_>) -> &'a str {
    let look = ctx.diagram_look.trim();
    if look.is_empty() { "classic" } else { look }
}

pub(super) fn state_note_owner_id(id: &str) -> &str {
    id.rsplit_once("----parent")
        .map(|(owner, _)| owner)
        .filter(|owner| !owner.is_empty())
        .unwrap_or(id)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct StateScopedDomId<'a, 'b> {
    diagram_id: SvgDiagramId<'a>,
    id: &'b str,
}

impl std::fmt::Display for StateScopedDomId<'_, '_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{}-{}",
            self.diagram_id,
            escape_attr_display(self.id)
        )
    }
}

pub(super) fn state_scoped_dom_id<'a, 'b>(
    ctx: &StateRenderCtx<'a>,
    id: &'b str,
) -> StateScopedDomId<'a, 'b> {
    StateScopedDomId {
        diagram_id: ctx.diagram_id,
        id,
    }
}

pub(super) fn state_node_scoped_dom_id<'a, 'b>(
    ctx: &'b StateRenderCtx<'a>,
    node_id: &'b str,
) -> StateScopedDomId<'a, 'b> {
    ctx.nodes_by_id
        .get(node_id)
        .map(|node| node.dom_id.trim())
        .filter(|dom_id| !dom_id.is_empty())
        .map(|dom_id| state_scoped_dom_id(ctx, dom_id))
        .unwrap_or_else(|| state_scoped_dom_id(ctx, node_id))
}

pub(super) fn state_is_shadowed_self_loop_edge(
    ctx: &StateRenderCtx<'_>,
    edge: &StateSvgEdge,
) -> bool {
    ctx.style_plan
        .svg_visibility(ctx.states, ctx.edges, ctx.work_meter)
        .map_or(true, |visibility| {
            visibility.is_shadowed_self_loop_edge(&edge.id)
        })
}
