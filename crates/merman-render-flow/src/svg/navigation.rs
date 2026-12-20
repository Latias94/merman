use merman_model::families::flowchart::render_graph::RenderNode as FlowNode;
use merman_render_core::svg_security::{
    MermaidNavigationSecurity, ResolvedMermaidNavigationHref, resolve_mermaid_navigation_href,
};

pub(super) struct NodeNavigation<'a> {
    pub(super) href: Option<ResolvedMermaidNavigationHref<'a>>,
    pub(super) target: Option<&'a str>,
}

pub(super) fn resolve_node_navigation(
    node: &FlowNode,
    security: MermaidNavigationSecurity,
) -> Option<NodeNavigation<'_>> {
    let link = node.link.as_deref().filter(|href| !href.is_empty())?;
    let href = resolve_mermaid_navigation_href(link, security);
    let target = if security.is_loose() && href.is_some() {
        node.link_target
            .as_deref()
            .map(str::trim)
            .filter(|target| !target.is_empty())
    } else {
        None
    };
    Some(NodeNavigation { href, target })
}
