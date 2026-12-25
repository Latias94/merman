#[cfg(feature = "layout-shoal")]
use super::bounds::include_xywh;
use super::context::{ClassEmitCheckpoint, ClassRenderDetails};
use super::groups::{
    ClassSplitEdgeGroupsRenderContext, ClassSplitEdgeGroupsRenderState,
    render_class_split_edge_groups, render_class_split_edge_labels, render_class_split_edge_paths,
};
use super::interface::{
    ClassInterfaceRenderContext, ClassInterfaceRenderState, render_class_interface_node,
};
use super::namespace::{
    ClassNamespaceClusterGroupContext, class_namespace_root_offset,
    render_class_namespace_cluster_group, render_class_namespace_clusters_in_root,
};
use super::node::{
    ClassHtmlNodeBodyContext, ClassNodeBasicContainerContext, ClassNodeRenderPosition,
    ClassNodeRenderState, ClassNodeShellContext, ClassSvgNodeBodyContext,
    render_class_html_node_body, render_class_node_basic_container, render_class_node_shell_open,
    render_class_svg_node_body,
};
use super::note::{ClassNoteRenderContext, ClassNoteRenderState, render_class_note_node};
use super::relation_ink::ClassRelationInk;
use super::*;
use super::{ClassSvgInterface, ClassSvgNode, ClassSvgNote};
use crate::class::ClassRenderConfig;
use crate::class::model::{
    Bounds, ClassDiagramLayout, ClassRenderItem, ClassRenderRootId, LayoutEdge,
};
use merman_render_core::svg_output::timing::RenderTiming;
#[cfg(feature = "layout-shoal")]
use merman_render_core::theme_svg::{
    contrast::divider_ink,
    edge_label_background::{adaptive_text_ink, literal_fill, literal_opacity, text_ink_style},
};
use merman_render_core::{Error, Result};
use rustc_hash::FxHashMap;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy)]
struct ClassNodeRootOffsets {
    namespace_root_dx: f64,
    namespace_root_dy: f64,
    in_namespace_root: bool,
}

pub(super) struct ClassNodesRenderState<'a, O: SvgOutput> {
    pub(super) out: &'a mut O,
    pub(super) content_bounds: &'a mut Option<Bounds>,
    pub(super) detail: &'a mut ClassRenderDetails,
}

pub(super) struct ClassNodesRenderContext<'a> {
    pub(super) layout: &'a ClassDiagramLayout,
    pub(super) namespace_ids: &'a HashMap<&'a str, String>,
    pub(super) element_ids: &'a HashMap<&'a str, String>,
    pub(super) prepared_labels: &'a crate::class::ClassPreparedLabels,
    pub(super) prepared_svg_titles: &'a FxHashMap<String, crate::class::ClassPreparedSvgTitle>,
    pub(super) class_nodes_by_id: &'a FxHashMap<&'a str, ClassSvgNode<'a>>,
    pub(super) class_color_indices: &'a FxHashMap<&'a str, usize>,
    pub(super) note_by_id: &'a FxHashMap<&'a str, ClassSvgNote<'a>>,
    pub(super) iface_by_id: &'a FxHashMap<&'a str, ClassSvgInterface<'a>>,
    pub(super) settings: &'a ClassRenderConfig,
    #[cfg(feature = "rough-svg")]
    pub(super) hand_drawn_seed: &'a merman_render_core::rough_svg::RoughRandomness,
    pub(super) diagram_id: SvgDiagramId<'a>,
    pub(super) measurer: &'a dyn TextMeasurer,
    pub(super) mermaid_config: &'a merman_model::presentation::PresentationConfig,
    pub(super) math_renderer:
        Option<&'a (dyn merman_render_core::math::MathRenderer + Send + Sync)>,
    pub(super) node_visual_plan: &'a crate::class::ClassNodeVisualPlan,
    pub(super) typography_theme: &'a crate::class::ClassTextThemePlan,
    pub(super) relation_theme: &'a crate::class::ClassRelationThemePlan,
    pub(super) content_tx: f64,
    pub(super) content_ty: f64,
    pub(super) uses_canonical_routes: bool,
    #[cfg(feature = "layout-shoal")]
    pub(super) fit_width: bool,
    #[cfg(feature = "layout-shoal")]
    pub(super) struck_group_titles: Option<&'a rustc_hash::FxHashSet<String>>,
    pub(super) rough_backing: bool,
    pub(super) timing: RenderTiming,
    pub(super) emit: ClassEmitCheckpoint<'a>,
}

impl<'a> ClassNodesRenderContext<'a> {
    fn element_dom_id<'id>(&'id self, suffix: &'id str) -> &'id str {
        self.element_ids.get(suffix).map_or(suffix, String::as_str)
    }

    fn relation_ink(&self) -> Result<Option<ClassRelationInk<'a>>> {
        if self.layout.clusters.is_empty()
            || !(self.uses_canonical_routes || self.settings.native_style.is_some())
        {
            return Ok(None);
        }
        ClassRelationInk::new(self.relation_theme, self.emit.work_meter)
    }
}

pub(super) fn render_class_render_tree<O: SvgOutput>(
    state: ClassNodesRenderState<'_, O>,
    ctx: &ClassNodesRenderContext<'_>,
    edge_ctx: &ClassSplitEdgeGroupsRenderContext<'_>,
) -> Result<()> {
    let ClassNodesRenderState {
        out,
        content_bounds,
        detail,
    } = state;
    let layout_nodes_by_id = ctx
        .layout
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect::<FxHashMap<_, _>>();
    let clusters_by_id = ctx
        .layout
        .clusters
        .iter()
        .map(|cluster| (cluster.id.as_str(), cluster))
        .collect::<HashMap<_, _>>();
    let edges_by_id = ctx
        .layout
        .edges
        .iter()
        .map(|edge| (edge.id.as_str(), edge))
        .collect::<HashMap<_, _>>();
    validate_class_render_tree(ctx, &layout_nodes_by_id, &clusters_by_id, &edges_by_id)?;
    let mut relation_ink = ctx.relation_ink()?;

    enum RenderFrame<'a> {
        Enter {
            root_id: ClassRenderRootId,
            parent_origin: (f64, f64),
        },
        Node {
            id: &'a str,
            origin: (f64, f64),
            in_namespace_root: bool,
        },
        Close {
            in_namespace_root: bool,
        },
    }

    let mut stack = vec![RenderFrame::Enter {
        root_id: ctx.layout.render_tree.top,
        parent_origin: (0.0, 0.0),
    }];
    while let Some(frame) = stack.pop() {
        match frame {
            RenderFrame::Enter {
                root_id,
                parent_origin,
            } => {
                let root = ctx
                    .layout
                    .render_tree
                    .roots
                    .get(root_id.0)
                    .expect("validated Class render root id");
                let namespace_id = root.namespace_id.as_deref();
                let origin = namespace_id
                    .map(|id| {
                        clusters_by_id
                            .get(id)
                            .copied()
                            .expect("validated Class namespace root cluster")
                    })
                    .map(class_namespace_root_offset)
                    .unwrap_or((0.0, 0.0));
                let in_namespace_root = namespace_id.is_some();

                let mut struck_titles = String::new();
                let title_halo_color = ctx.relation_theme.cluster_css_defaults().0;
                if let Some(namespace_id) = namespace_id {
                    if ctx.emit.writes_svg() {
                        let _ = write!(
                            out,
                            r#"<g class="root" transform="translate({}, {})">"#,
                            fmt(origin.0 - parent_origin.0),
                            fmt(origin.1 - parent_origin.1)
                        );
                        out.checkpoint()?;
                    }
                    render_class_namespace_clusters_in_root(
                        out,
                        content_bounds,
                        &clusters_by_id,
                        &root
                            .cluster_ids
                            .iter()
                            .map(String::as_str)
                            .collect::<Vec<_>>(),
                        ClassNamespaceClusterGroupContext {
                            #[cfg(feature = "native-compact")]
                            scene_text: (ctx.settings.text_style(), ctx.relation_theme),
                            prepared_labels: ctx.prepared_labels,
                            diagram_id: ctx.diagram_id,
                            namespace_ids: ctx.namespace_ids,
                            content_tx: ctx.content_tx,
                            content_ty: ctx.content_ty,
                            bounds_dx: 0.0,
                            bounds_dy: 0.0,
                            uses_canonical_routes: ctx.uses_canonical_routes,
                            use_html_labels: ctx.settings.edge_use_html_labels,
                            look: ctx.settings.look.as_str(),
                            mermaid_config: Some(ctx.mermaid_config),
                            math_renderer: ctx.math_renderer,
                            timing: ctx.timing,
                            emit: ctx.emit,
                            #[cfg(feature = "layout-shoal")]
                            struck_group_titles: ctx.struck_group_titles,
                            title_halo_color,
                        },
                        namespace_id,
                        origin.0,
                        origin.1,
                        relation_ink.as_mut(),
                        Some(&mut struck_titles),
                    )?;
                } else {
                    let clusters = root
                        .cluster_ids
                        .iter()
                        .map(|id| {
                            clusters_by_id
                                .get(id.as_str())
                                .copied()
                                .expect("validated Class render cluster")
                                .clone()
                        })
                        .collect::<Vec<_>>();
                    detail.clusters += render_class_namespace_cluster_group(
                        out,
                        content_bounds,
                        &clusters,
                        ClassNamespaceClusterGroupContext {
                            #[cfg(feature = "native-compact")]
                            scene_text: (ctx.settings.text_style(), ctx.relation_theme),
                            prepared_labels: ctx.prepared_labels,
                            diagram_id: ctx.diagram_id,
                            namespace_ids: ctx.namespace_ids,
                            content_tx: ctx.content_tx,
                            content_ty: ctx.content_ty,
                            bounds_dx: 0.0,
                            bounds_dy: 0.0,
                            uses_canonical_routes: ctx.uses_canonical_routes,
                            use_html_labels: ctx.settings.edge_use_html_labels,
                            look: ctx.settings.look.as_str(),
                            mermaid_config: Some(ctx.mermaid_config),
                            math_renderer: ctx.math_renderer,
                            timing: ctx.timing,
                            emit: ctx.emit,
                            #[cfg(feature = "layout-shoal")]
                            struck_group_titles: ctx.struck_group_titles,
                            title_halo_color,
                        },
                        relation_ink.as_mut(),
                        Some(&mut struck_titles),
                    )?;
                }

                let edges = root
                    .edge_ids
                    .iter()
                    .map(|id| {
                        edges_by_id
                            .get(id.as_str())
                            .copied()
                            .expect("validated Class render edge")
                            .clone()
                    })
                    .collect::<Vec<_>>();
                render_class_split_edges_for_namespace(
                    out,
                    content_bounds,
                    detail,
                    edge_ctx,
                    &edges,
                    origin.0,
                    origin.1,
                    in_namespace_root,
                    relation_ink.as_mut(),
                )?;
                if ctx.emit.writes_svg() {
                    if !struck_titles.is_empty() {
                        out.push_str(r#"<g class="merman-struck-cluster-titles">"#);
                        out.push_str(&struck_titles);
                        out.push_str("</g>");
                    }
                    out.push_str(r#"<g class="nodes">"#);
                }

                stack.push(RenderFrame::Close { in_namespace_root });
                for item in root.items.iter().rev() {
                    match item {
                        ClassRenderItem::Node(id) => stack.push(RenderFrame::Node {
                            id,
                            origin,
                            in_namespace_root,
                        }),
                        ClassRenderItem::Subgraph(child) => stack.push(RenderFrame::Enter {
                            root_id: *child,
                            parent_origin: origin,
                        }),
                    }
                }
            }
            RenderFrame::Node {
                id,
                origin,
                in_namespace_root,
            } => {
                render_class_node_id(
                    ClassNodesRenderState {
                        out,
                        content_bounds,
                        detail,
                    },
                    ctx,
                    &layout_nodes_by_id,
                    id,
                    ClassNodeRootOffsets {
                        namespace_root_dx: origin.0,
                        namespace_root_dy: origin.1,
                        in_namespace_root,
                    },
                )?;
            }
            RenderFrame::Close { in_namespace_root } => {
                if ctx.emit.writes_svg() {
                    out.push_str("</g>");
                    if in_namespace_root {
                        out.push_str("</g>");
                    }
                }
            }
        }
        out.checkpoint()?;
    }
    Ok(())
}

pub(super) fn render_class_flat_adapter_dom<O: SvgOutput>(
    state: ClassNodesRenderState<'_, O>,
    ctx: &ClassNodesRenderContext<'_>,
    edge_ctx: &ClassSplitEdgeGroupsRenderContext<'_>,
) -> Result<()> {
    let ClassNodesRenderState {
        out,
        content_bounds,
        detail,
    } = state;
    let layout_nodes_by_id = ctx
        .layout
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect::<FxHashMap<_, _>>();
    let clusters_by_id = ctx
        .layout
        .clusters
        .iter()
        .map(|cluster| (cluster.id.as_str(), cluster))
        .collect::<HashMap<_, _>>();
    // Consume the prepared paint routes, including terminal straightening and label updates.
    let edges_by_id = edge_ctx
        .edges
        .iter()
        .map(|edge| (edge.id.as_str(), edge))
        .collect::<HashMap<_, _>>();
    validate_class_render_tree(ctx, &layout_nodes_by_id, &clusters_by_id, &edges_by_id)?;

    let root = ctx
        .layout
        .render_tree
        .roots
        .get(ctx.layout.render_tree.top.0)
        .expect("validated flat Class render root");
    if root.namespace_id.is_some()
        || root
            .items
            .iter()
            .any(|item| matches!(item, ClassRenderItem::Subgraph(_)))
    {
        return Err(Error::InvalidModel {
            message: "Class registered layout requires one flat render root".to_string(),
        });
    }

    // Mermaid 12 paints clusters before paths so namespace fills cannot cover relations.
    let mut relation_ink = ctx.relation_ink()?;
    #[cfg_attr(not(feature = "layout-layered"), allow(clippy::unused_enumerate_index))]
    let paint_clusters = root.cluster_ids.iter().enumerate().map(|(_index, id)| {
        #[cfg(feature = "layout-layered")]
        if let Some(layered) = edge_ctx.layered {
            return &ctx.layout.clusters[layered.cluster_order[_index]];
        }
        clusters_by_id[id.as_str()]
    });
    detail.clusters += render_class_namespace_cluster_group(
        out,
        content_bounds,
        paint_clusters,
        ClassNamespaceClusterGroupContext {
            #[cfg(feature = "native-compact")]
            scene_text: (ctx.settings.text_style(), ctx.relation_theme),
            prepared_labels: ctx.prepared_labels,
            diagram_id: ctx.diagram_id,
            namespace_ids: ctx.namespace_ids,
            content_tx: ctx.content_tx,
            content_ty: ctx.content_ty,
            bounds_dx: 0.0,
            bounds_dy: 0.0,
            uses_canonical_routes: ctx.uses_canonical_routes,
            use_html_labels: ctx.settings.edge_use_html_labels,
            look: ctx.settings.look.as_str(),
            mermaid_config: Some(ctx.mermaid_config),
            math_renderer: ctx.math_renderer,
            timing: ctx.timing,
            emit: ctx.emit,
            #[cfg(feature = "layout-shoal")]
            struck_group_titles: ctx.struck_group_titles,
            title_halo_color: ctx.relation_theme.cluster_css_defaults().0,
        },
        relation_ink.as_mut(),
        None,
    )?;

    let path_emission = render_class_split_edge_paths(
        out,
        content_bounds,
        detail,
        edge_ctx,
        0.0,
        0.0,
        relation_ink.as_mut(),
    )?;
    render_class_split_edge_labels(
        out,
        content_bounds,
        detail,
        edge_ctx,
        0.0,
        0.0,
        &path_emission,
    )?;

    if ctx.emit.writes_svg() {
        out.push_str(r#"<g class="nodes">"#);
    }
    out.checkpoint()?;
    for item in &root.items {
        let ClassRenderItem::Node(id) = item else {
            unreachable!("Class registered layout root was validated as flat")
        };
        render_class_node_id(
            ClassNodesRenderState {
                out,
                content_bounds,
                detail,
            },
            ctx,
            &layout_nodes_by_id,
            id,
            ClassNodeRootOffsets {
                namespace_root_dx: 0.0,
                namespace_root_dy: 0.0,
                in_namespace_root: false,
            },
        )?;
        out.checkpoint()?;
    }
    #[cfg(feature = "layout-grid")]
    if edge_ctx.grid.is_some() {
        super::grid::write_labels(
            out,
            content_bounds,
            &ctx.layout.nodes,
            &super::groups::local_edge_context(edge_ctx, 0.0, 0.0),
            path_emission.grid_occupied_ids,
        )?;
    }
    if ctx.emit.writes_svg() {
        out.push_str("</g>");
    }
    out.checkpoint()?;
    Ok(())
}

fn validate_class_render_tree(
    ctx: &ClassNodesRenderContext<'_>,
    layout_nodes_by_id: &FxHashMap<&str, &crate::class::model::LayoutNode>,
    clusters_by_id: &HashMap<&str, &merman_render_core::LayoutCluster>,
    edges_by_id: &HashMap<&str, &LayoutEdge>,
) -> Result<()> {
    let tree = &ctx.layout.render_tree;
    if tree.roots.is_empty() || tree.top.0 >= tree.roots.len() {
        return Err(Error::InvalidModel {
            message: format!(
                "invalid Class render tree top {} for {} roots",
                tree.top.0,
                tree.roots.len()
            ),
        });
    }
    if layout_nodes_by_id.len() != ctx.layout.nodes.len()
        || clusters_by_id.len() != ctx.layout.clusters.len()
        || edges_by_id.len() != ctx.layout.edges.len()
    {
        return Err(Error::InvalidModel {
            message: "duplicate identifiers in Class layout artifact".to_string(),
        });
    }

    enum ValidationFrame {
        Enter(ClassRenderRootId),
        Exit(ClassRenderRootId),
    }

    let mut root_state = vec![0_u8; tree.roots.len()];
    let mut owned_nodes = HashSet::new();
    let mut owned_clusters = HashSet::new();
    let mut owned_edges = HashSet::new();
    let mut stack = vec![ValidationFrame::Enter(tree.top)];
    while let Some(frame) = stack.pop() {
        match frame {
            ValidationFrame::Enter(root_id) => {
                let Some(root) = tree.roots.get(root_id.0) else {
                    return Err(Error::InvalidModel {
                        message: format!("missing Class render root {}", root_id.0),
                    });
                };
                match root_state[root_id.0] {
                    1 => {
                        return Err(Error::InvalidModel {
                            message: format!("cycle in Class render tree at root {}", root_id.0),
                        });
                    }
                    2 => {
                        return Err(Error::InvalidModel {
                            message: format!("Class render root {} has multiple owners", root_id.0),
                        });
                    }
                    _ => {}
                }
                root_state[root_id.0] = 1;
                stack.push(ValidationFrame::Exit(root_id));

                if let Some(namespace_id) = root.namespace_id.as_deref()
                    && !clusters_by_id.contains_key(namespace_id)
                {
                    return Err(Error::InvalidModel {
                        message: format!(
                            "Class render root {} references missing namespace cluster {namespace_id}",
                            root_id.0
                        ),
                    });
                }
                for cluster_id in &root.cluster_ids {
                    if !clusters_by_id.contains_key(cluster_id.as_str()) {
                        return Err(Error::InvalidModel {
                            message: format!(
                                "Class render root {} references missing cluster {cluster_id}",
                                root_id.0
                            ),
                        });
                    }
                    if !owned_clusters.insert(cluster_id.as_str()) {
                        return Err(Error::InvalidModel {
                            message: format!(
                                "Class cluster {cluster_id} has multiple render owners"
                            ),
                        });
                    }
                }
                for edge_id in &root.edge_ids {
                    if !edges_by_id.contains_key(edge_id.as_str()) {
                        return Err(Error::InvalidModel {
                            message: format!(
                                "Class render root {} references missing edge {edge_id}",
                                root_id.0
                            ),
                        });
                    }
                    if !owned_edges.insert(edge_id.as_str()) {
                        return Err(Error::InvalidModel {
                            message: format!("Class edge {edge_id} has multiple render owners"),
                        });
                    }
                }
                for item in root.items.iter().rev() {
                    match item {
                        ClassRenderItem::Node(node_id) => {
                            let Some(node) = layout_nodes_by_id.get(node_id.as_str()) else {
                                return Err(Error::InvalidModel {
                                    message: format!(
                                        "Class render root {} references missing node {node_id}",
                                        root_id.0
                                    ),
                                });
                            };
                            if node.is_cluster {
                                return Err(Error::InvalidModel {
                                    message: format!(
                                        "Class render item {node_id} is a cluster, not a leaf node"
                                    ),
                                });
                            }
                            if !ctx.class_nodes_by_id.contains_key(node_id.as_str())
                                && !ctx.note_by_id.contains_key(node_id.as_str())
                                && !ctx.iface_by_id.contains_key(node_id.as_str())
                            {
                                return Err(Error::InvalidModel {
                                    message: format!(
                                        "Class render node {node_id} has no semantic node payload"
                                    ),
                                });
                            }
                            if !owned_nodes.insert(node_id.as_str()) {
                                return Err(Error::InvalidModel {
                                    message: format!(
                                        "Class node {node_id} has multiple render owners"
                                    ),
                                });
                            }
                        }
                        ClassRenderItem::Subgraph(child_id) => {
                            if child_id.0 >= tree.roots.len() {
                                return Err(Error::InvalidModel {
                                    message: format!(
                                        "Class render root {} references missing child root {}",
                                        root_id.0, child_id.0
                                    ),
                                });
                            }
                            stack.push(ValidationFrame::Enter(*child_id));
                        }
                    }
                }
            }
            ValidationFrame::Exit(root_id) => root_state[root_id.0] = 2,
        }
    }

    if let Some(unattached) = root_state.iter().position(|state| *state == 0) {
        return Err(Error::InvalidModel {
            message: format!("unattached Class render root {unattached}"),
        });
    }
    for node in &ctx.layout.nodes {
        if !node.is_cluster && !owned_nodes.contains(node.id.as_str()) {
            return Err(Error::InvalidModel {
                message: format!("Class node {} has no render owner", node.id),
            });
        }
    }
    for cluster in &ctx.layout.clusters {
        if !owned_clusters.contains(cluster.id.as_str()) {
            return Err(Error::InvalidModel {
                message: format!("Class cluster {} has no render owner", cluster.id),
            });
        }
    }
    for edge in &ctx.layout.edges {
        if !owned_edges.contains(edge.id.as_str()) {
            return Err(Error::InvalidModel {
                message: format!("Class edge {} has no render owner", edge.id),
            });
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render_class_split_edges_for_namespace<O: SvgOutput>(
    out: &mut O,
    content_bounds: &mut Option<Bounds>,
    detail: &mut ClassRenderDetails,
    edge_ctx: &ClassSplitEdgeGroupsRenderContext<'_>,
    edges: &[LayoutEdge],
    root_dx: f64,
    root_dy: f64,
    in_namespace_root: bool,
    relation_ink: Option<&mut ClassRelationInk<'_>>,
) -> Result<()> {
    let local_ctx = ClassSplitEdgeGroupsRenderContext {
        edges,
        missing_section_points: edge_ctx.missing_section_points,
        work_meter: edge_ctx.work_meter,
        line_hop_paths: edge_ctx.line_hop_paths,
        relations_by_id: edge_ctx.relations_by_id,
        relation_index_by_id: edge_ctx.relation_index_by_id,
        prepared_labels: edge_ctx.prepared_labels,
        #[cfg(feature = "layout-grid")]
        grid: None,
        #[cfg(feature = "layout-layered")]
        layered: None,
        #[cfg(feature = "layout-shoal")]
        canonical_routes: edge_ctx.canonical_routes,
        #[cfg(feature = "layout-shoal")]
        title_cutouts: edge_ctx.title_cutouts,
        diagram_marker_class: edge_ctx.diagram_marker_class,
        used_markers: edge_ctx.used_markers,
        diagram_id: edge_ctx.diagram_id,
        content_tx: if in_namespace_root {
            // The recursive Class root's x origin already folds in Dagre's fixed graph margin.
            // Adding the top-level content translation again moves only the edge route 8px to the
            // right of nodes rendered in the same local coordinate frame.
            -root_dx
        } else {
            edge_ctx.content_tx
        },
        content_ty: if in_namespace_root {
            edge_ctx.content_ty - root_dy
        } else {
            edge_ctx.content_ty
        },
        edge_use_html_labels: edge_ctx.edge_use_html_labels,
        text_measurer: edge_ctx.text_measurer,
        terminal_text_style: edge_ctx.terminal_text_style,
        mermaid_config: edge_ctx.mermaid_config,
        math_renderer: edge_ctx.math_renderer,
        look: edge_ctx.look,
        #[cfg(feature = "rough-svg")]
        hand_drawn_seed: edge_ctx.hand_drawn_seed.clone(),
        timing: edge_ctx.timing,
        uses_elk_adapter_dom: edge_ctx.uses_elk_adapter_dom,
        edge_paths_class: edge_ctx.edge_paths_class,
        relation_theme: edge_ctx.relation_theme,
        clusters: edge_ctx.clusters,
        native_style: edge_ctx.native_style,
        emit: edge_ctx.emit,
    };
    render_class_split_edge_groups(
        out,
        ClassSplitEdgeGroupsRenderState {
            content_bounds,
            detail,
        },
        &local_ctx,
        if in_namespace_root { root_dx } else { 0.0 },
        if in_namespace_root { root_dy } else { 0.0 },
        relation_ink,
    )
}

fn render_class_node_id<O: SvgOutput>(
    state: ClassNodesRenderState<'_, O>,
    ctx: &ClassNodesRenderContext<'_>,
    layout_nodes_by_id: &FxHashMap<&str, &crate::class::model::LayoutNode>,
    id: &str,
    offsets: ClassNodeRootOffsets,
) -> Result<()> {
    let ClassNodesRenderState {
        out,
        content_bounds,
        detail,
    } = state;
    let settings = ctx.settings;

    let n = layout_nodes_by_id
        .get(id)
        .copied()
        .expect("validated Class render node id");

    let node_tx = if offsets.in_namespace_root {
        n.x - offsets.namespace_root_dx
    } else {
        n.x + ctx.content_tx
    };
    let node_ty = if offsets.in_namespace_root {
        n.y + ctx.content_ty - offsets.namespace_root_dy
    } else {
        n.y + ctx.content_ty
    };
    let node_bounds_tx = node_tx + offsets.namespace_root_dx;
    let node_bounds_ty = node_ty + offsets.namespace_root_dy;
    let position = ClassNodeRenderPosition {
        node_tx,
        node_ty,
        node_bounds_tx,
        node_bounds_ty,
    };

    #[cfg(feature = "layout-shoal")]
    if ctx.fit_width {
        let default_width = settings
            .native_style
            .as_ref()
            .map_or(1.3, |style| style.width.parse().unwrap_or(1.3));
        let outset = ctx.node_visual_plan.node_stroke_outset(id, default_width);
        include_xywh(
            content_bounds,
            node_bounds_tx - n.width / 2.0 - outset,
            node_bounds_ty - n.height / 2.0 - outset,
            n.width + 2.0 * outset,
            n.height + 2.0 * outset,
        );
    }

    if let Some(note) = ctx.note_by_id.get(n.id.as_str()).copied() {
        let use_html_labels = settings.diagram_use_html_labels
            || merman_render_core::math::contains_delimited_math(&note.text);
        let stats = render_class_note_node(
            ClassNoteRenderState {
                out,
                content_bounds,
            },
            note,
            n,
            position,
            &ClassNoteRenderContext {
                diagram_id: ctx.diagram_id,
                dom_id: ctx.element_dom_id(note.id),
                measurer: ctx.measurer,
                text_style: settings.text_style(),
                line_height: settings.line_height,
                use_html_labels,
                #[cfg(feature = "rough-svg")]
                uses_canonical_routes: ctx.uses_canonical_routes,
                #[cfg(feature = "rough-svg")]
                rough_backing: ctx.rough_backing,
                mermaid_config: ctx.mermaid_config,
                relation_theme: ctx.relation_theme,
                #[cfg(feature = "native-compact")]
                note_ink: &ctx.typography_theme.css_binding().note_text,
                math_renderer: ctx.math_renderer,
                prepared_math: ctx
                    .prepared_labels
                    .note_math
                    .get(&n.id)
                    .map(|math| math.label.browser_xhtml()),
                look: settings.look.as_str(),
                #[cfg(feature = "rough-svg")]
                hand_drawn_seed: ctx.hand_drawn_seed.clone(),
                timing: ctx.timing,
                emit: ctx.emit,
            },
        )?;
        detail.notes_sanitize += stats.notes_sanitize;
        detail.path_bounds += stats.path_bounds;
        detail.path_bounds_calls += stats.path_bounds_calls;

        return Ok(());
    }

    if let Some(iface) = ctx.iface_by_id.get(n.id.as_str()).copied() {
        let prepared_math = ctx
            .prepared_labels
            .interface_math
            .get(&n.id)
            .map(|math| math.label.browser_xhtml());
        return render_class_interface_node(
            ClassInterfaceRenderState {
                out,
                content_bounds,
            },
            iface,
            n,
            position,
            &ClassInterfaceRenderContext {
                diagram_id: ctx.diagram_id,
                dom_id: ctx.element_dom_id(iface.id),
                measurer: ctx.measurer,
                text_style: settings.text_style(),
                use_html_labels: settings.diagram_use_html_labels || prepared_math.is_some(),
                uses_canonical_routes: ctx.uses_canonical_routes,
                wrapping_width: settings.interface_wrapping_width,
                look: settings.look.as_str(),
                mermaid_config: Some(ctx.mermaid_config),
                math_renderer: ctx.math_renderer,
                prepared_math,
                emit: ctx.emit,
            },
        );
    }

    let node = ctx
        .class_nodes_by_id
        .get(n.id.as_str())
        .copied()
        .expect("validated Class semantic node payload");

    let binding = ctx.node_visual_plan.node(n.id.as_str());
    let node_label_plan = ctx
        .layout
        .class_label_plans_by_id
        .get(n.id.as_str())
        .map(|plan| plan.as_ref());
    let defaults = ctx.typography_theme.css_binding();
    let node_fill = binding.fill(defaults);
    let node_stroke = binding.stroke(defaults);
    let node_style = binding.style.as_str();
    let native = settings.native_style.as_ref();
    let node_stroke_width =
        binding.stroke_width(native.map_or("1.3", |style| style.width.as_str()));
    let guide_stroke = native.map_or(node_stroke, |style| binding.guide_stroke(&style.guide));
    let paint_heading =
        native.is_some() && !binding.has_fill_override() && settings.look != "handDrawn";
    #[cfg(feature = "layout-shoal")]
    let authored_surface = (ctx.uses_canonical_routes
        && binding.has_fill_override()
        && binding.opacity_style.is_empty()
        && binding
            .fill_opacity
            .as_deref()
            .is_none_or(|opacity| literal_opacity(opacity) == Some(1.0)))
    .then_some(node_fill);
    #[cfg(feature = "layout-shoal")]
    let adaptive_ink = authored_surface
        .filter(|_| binding.svg_label_style.is_empty())
        .and_then(|fill| {
            adaptive_text_ink(literal_fill(fill)?, literal_fill(&defaults.class_text)?)
        });
    #[cfg(feature = "layout-shoal")]
    let guide_paint = divider_ink(
        guide_stroke,
        authored_surface.filter(|_| !binding.has_stroke_override()),
    );
    #[cfg(feature = "layout-shoal")]
    let adapted_divider_style = matches!(guide_paint, std::borrow::Cow::Owned(_)).then(|| {
        if node_style.is_empty() {
            format!("stroke:{} !important;", guide_paint.as_ref())
        } else {
            format!("{node_style};stroke:{} !important;", guide_paint.as_ref())
        }
    });
    #[cfg(feature = "layout-shoal")]
    let guide_stroke = guide_paint.as_ref();
    #[cfg(feature = "layout-shoal")]
    let divider_stroke_style = adapted_divider_style.as_deref().unwrap_or(node_style);
    #[cfg(not(feature = "layout-shoal"))]
    let divider_stroke_style = node_style;
    // Neo's bounding-box gradient cannot paint a horizontal divider with zero height.
    let use_neo_line_class = settings.look == "neo"
        && (ctx.uses_canonical_routes || !defaults.look_defs.uses_gradient());
    let node_stroke_dasharray = binding.stroke_dasharray();

    #[cfg(feature = "native-compact")]
    if let Some(mut scene) = ctx.emit.scene() {
        use super::compact::{Interaction, plain, unsupported};
        use merman_render_core::paint_scene::SceneRole;
        if !node_style.is_empty() || !binding.opacity_style.is_empty() {
            return Err(unsupported("class-authored-node-style"));
        }
        if crate::class::class_node_requires_math(node.node) {
            return Err(unsupported("class-math-label"));
        }
        plain(&node.text)?;
        if let Some(annotation) = node.annotations.first() {
            plain(annotation)?;
        }
        for member in node.members.iter().chain(&node.methods) {
            for text in [&member.id, &member.parameters, &member.return_type] {
                plain(text)?;
            }
        }
        scene.begin(SceneRole::Node, Some(&n.id));
        if scene.include_interactions {
            use merman_render_core::svg_security::{
                MermaidNavigationSecurity, resolve_mermaid_navigation_href,
            };
            let link_security =
                if settings.navigation_security == MermaidNavigationSecurity::RelativeOnly {
                    MermaidNavigationSecurity::RelativeOnly
                } else {
                    MermaidNavigationSecurity::Sanitized
                };
            let href = node
                .link
                .as_deref()
                .filter(|href| !href.is_empty())
                .and_then(|href| resolve_mermaid_navigation_href(href, link_security));
            let target = href
                .as_ref()
                .and(node.link_target.as_deref())
                .map(str::trim)
                .filter(|target| !target.is_empty());
            let tooltip = node
                .tooltip
                .as_deref()
                .map(str::trim)
                .filter(|tooltip| !tooltip.is_empty());
            if href.is_some() || tooltip.is_some() || node.have_callback {
                scene.interaction(Interaction {
                    owner: n.id.clone(),
                    href: href.map(|href| href.as_str().to_owned()),
                    target: target.map(str::to_owned),
                    tooltip: tooltip.map(str::to_owned),
                });
            }
        }
    }
    let node_link_open = ctx.emit.writes_svg()
        && render_class_node_shell_open(
            out,
            node,
            position,
            &ClassNodeShellContext {
                diagram_id: ctx.diagram_id,
                dom_id: ctx.element_dom_id(node.dom_id),
                emit: ctx.emit,
                look: settings.look.as_str(),
                security_level_loose: settings.security_level_loose,
                navigation_security: settings.navigation_security,
                color_index: ctx.class_color_indices.get(n.id.as_str()).copied(),
                palette_size: ctx.typography_theme.css_binding().palette.len(),
                opacity_style: &binding.opacity_style,
            },
        )?;
    #[cfg(feature = "rough-svg")]
    let hand_drawn_seed = if ctx.uses_canonical_routes && settings.look == "handDrawn" {
        ctx.emit.work_meter.charge_emit_work(node.id.len())?;
        merman_render_core::rough_svg::element_randomness(
            ctx.hand_drawn_seed,
            "class.node",
            &node.id,
        )
    } else {
        ctx.hand_drawn_seed.clone()
    };
    let basic_container = render_class_node_basic_container(
        ClassNodeRenderState {
            out,
            content_bounds,
        },
        n,
        position,
        &ClassNodeBasicContainerContext {
            #[cfg(any(feature = "rough-svg", feature = "native-compact"))]
            work_meter: ctx.emit.work_meter,
            node_fill_style_attr: node_style,
            node_stroke_style_attr: node_style,
            node_fill,
            node_stroke,
            node_stroke_width,
            node_stroke_dasharray,
            #[cfg(feature = "rough-svg")]
            fill_opacity: binding.fill_opacity.as_deref(),
            rough_outline_style: &binding.rough_outline_style,
            rough_backing: ctx.rough_backing,
            #[cfg(feature = "rough-svg")]
            compact_rough: ctx.uses_canonical_routes,
            look: settings.look.as_str(),
            radius: native.map(|style| style.radius),
            #[cfg(feature = "rough-svg")]
            hand_drawn_seed,
            timing: ctx.timing,
        },
        ctx.emit,
    )?;
    detail.path_bounds += basic_container.stats.path_bounds;
    detail.path_bounds_calls += basic_container.stats.path_bounds_calls;

    let use_html_labels =
        settings.diagram_use_html_labels || crate::class::class_node_requires_math(node.node);
    let node_label_style = if use_html_labels {
        node_style
    } else {
        binding.svg_label_style.as_str()
    };
    #[cfg(feature = "layout-shoal")]
    let adaptive_style = text_ink_style(node_label_style, adaptive_ink, use_html_labels);
    #[cfg(feature = "layout-shoal")]
    let node_label_style = adaptive_style.as_ref();
    if use_html_labels {
        let html_stats = render_class_html_node_body(
            ClassNodeRenderState {
                out,
                content_bounds,
            },
            position,
            node,
            basic_container.geometry,
            node_label_plan,
            &ClassHtmlNodeBodyContext {
                #[cfg(any(feature = "rough-svg", feature = "native-compact"))]
                work_meter: ctx.emit.work_meter,
                measurer: ctx.measurer,
                text_style: settings.text_style(),
                html_calc_text_style: settings.html_calc_text_style(),
                line_height: settings.line_height,
                class_padding: settings.class_padding,
                hide_empty_members_box: settings.hide_empty_members_box(),
                node_stroke_style_attr: divider_stroke_style,
                node_label_style_attr: node_label_style,
                node_stroke: guide_stroke,
                node_stroke_width,
                node_stroke_dasharray,
                #[cfg(any(feature = "rough-svg", feature = "native-compact"))]
                look: settings.look.as_str(),
                use_neo_line_class,
                uses_canonical_routes: ctx.uses_canonical_routes,
                mermaid_config: Some(ctx.mermaid_config),
                math_renderer: ctx.math_renderer,
                timing: ctx.timing,
                native,
                paint_heading,
                #[cfg(feature = "native-compact")]
                scene: ctx.emit.scene,
            },
        )?;
        detail.path_bounds += html_stats.path_bounds;
        detail.path_bounds_calls += html_stats.path_bounds_calls;
    } else {
        let Some(prepared_title) = ctx.prepared_svg_titles.get(n.id.as_str()) else {
            return Err(merman_render_core::Error::InvalidModel {
                message: format!("missing prepared Class SVG title for `{}`", n.id),
            });
        };
        let font_family =
            native.and_then(|_| crate::class::class_native_svg_font_family(node.node));
        let svg_stats = render_class_svg_node_body(
            ClassNodeRenderState {
                out,
                content_bounds,
            },
            position,
            node,
            basic_container.geometry,
            prepared_title,
            &ClassSvgNodeBodyContext {
                work_meter: ctx.emit.work_meter,
                measurer: ctx.measurer,
                text_style: settings.text_style(),
                html_calc_text_style: settings.html_calc_text_style(),
                wrap_probe_font_size: settings.wrap_probe_font_size(),
                class_padding: settings.class_padding,
                hide_empty_members_box: settings.hide_empty_members_box(),
                node_stroke_style_attr: divider_stroke_style,
                node_label_style_attr: node_label_style,
                font_family: font_family.as_deref(),
                node_stroke: guide_stroke,
                node_stroke_width,
                node_stroke_dasharray,
                #[cfg(any(feature = "rough-svg", feature = "native-compact"))]
                look: settings.look.as_str(),
                use_neo_line_class,
                uses_canonical_routes: ctx.uses_canonical_routes,
                timing: ctx.timing,
                native,
                paint_heading,
                #[cfg(feature = "native-compact")]
                scene: ctx.emit.scene,
            },
        )?;
        detail.path_bounds += svg_stats.path_bounds;
        detail.path_bounds_calls += svg_stats.path_bounds_calls;
    }

    if ctx.emit.writes_svg() {
        out.push_str("</g>");
        if node_link_open {
            out.push_str("</a>");
        }
    }
    Ok(())
}
