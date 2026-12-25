//! Retained node and container terminals and their metered SVG document order.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::sync::{Arc, OnceLock};

use indexmap::IndexMap;
use merman_model::{
    OperationPhase,
    families::flowchart::{
        FlowSubgraph, FlowchartRenderContext, render_graph::RenderGraph as FlowchartModel,
        render_graph::RenderNode as FlowNode,
    },
    presentation::PresentationConfig,
};
use merman_render_core::{
    Error, LayoutCluster, LayoutNode, Result, SwimlaneDirection, SwimlaneLaneLayout,
    SwimlaneNodeLayout,
    mermaid_style::visit_parsed_style_declarations,
    number_format::canonical_number,
    resources::{OperationWorkMeter, PreparedTextRetainedReservation},
    text::{TextMeasurer, TextStyle, WrapMode},
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::svg::FlowchartLayoutDom;
use crate::{
    class_style::{
        FlowchartClassDefinitions, FlowchartLabelDom, FlowchartStructuralLabelTypography,
    },
    cluster_shell::{swimlane_terminal_geometry, uses_solved_classic_group_size},
    graph::{FlowchartNodeRootOrder, FlowchartNodeRootSchedule},
    hierarchy::{
        FlowchartEffectiveParentIndex, flowchart_inventory_dom_indices, flowchart_physical_parents,
    },
    layout_config::FlowchartRenderConfig,
    projection::{FlowchartEdgeOwners, FlowchartRenderModelRef, flowchart_helper_node_ids},
    shape_geometry::{FlowchartShapeGeometry, LocalShapeInput},
    shapes::FlowchartShape,
    style::{
        FlowchartLayoutClassStyles,
        compiled::{FlowchartCompiledStyles, FlowchartNodeClassStyles},
        flowchart_effective_text_style_for_node_classes,
        node::{NodeSelectionInputs, PreparedNodeTerminal},
    },
    svg_label::{FlowchartNodeSourceTypography, FlowchartSvgLabelSidecar},
    theme::FlowchartPreparedTheme,
};
use order::{FlowchartDomCandidateBuckets, flowchart_dom_order_for_root, flowchart_flat_dom_order};

mod order;

/// The admitted layout geometry and route facts used to plan Flow SVG nodes.
#[derive(Clone, Copy)]
pub enum FlowchartNodeLayoutView<'a> {
    Flowchart {
        nodes: &'a [LayoutNode],
        clusters: &'a [LayoutCluster],
        dom_node_order_by_root: &'a std::collections::HashMap<String, Vec<String>>,
        edge_owners: &'a FlowchartEdgeOwners,
        solved_parents: Option<&'a [Option<u32>]>,
        dom: FlowchartLayoutDom,
        uses_projected_edges: bool,
        canonical: bool,
    },
    Swimlane {
        nodes: &'a [SwimlaneNodeLayout],
        lanes: &'a [SwimlaneLaneLayout],
        edge_owners: &'a FlowchartEdgeOwners,
        direction: SwimlaneDirection,
        canonical: bool,
    },
}

impl FlowchartNodeLayoutView<'_> {
    pub const fn uses_elk_adapter_dom(self) -> bool {
        match self {
            Self::Flowchart { dom, .. } => dom.is_elk(),
            Self::Swimlane { .. } => false,
        }
    }

    pub const fn is_swimlane(self) -> bool {
        matches!(self, Self::Swimlane { .. })
    }
}

#[derive(Clone, Copy)]
pub(super) enum NodeGeometry<'a> {
    Flowchart(&'a LayoutNode),
    Swimlane(&'a SwimlaneNodeLayout),
}
impl NodeGeometry<'_> {
    pub(super) fn position(self) -> (f64, f64) {
        match self {
            Self::Flowchart(n) => (n.x, n.y),
            Self::Swimlane(n) => (n.x, n.y),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum ClusterGeometry<'a> {
    Flowchart(&'a LayoutCluster),
    Swimlane(&'a SwimlaneLaneLayout, SwimlaneDirection, bool),
}
impl<'a> ClusterGeometry<'a> {
    pub(super) fn top_left(self) -> (f64, f64) {
        match self {
            Self::Flowchart(c) => (c.x - c.width / 2.0, c.y - c.height / 2.0),
            Self::Swimlane(c, dir, canonical) => {
                let geometry = swimlane_terminal_geometry(c, dir, canonical);
                (c.x - geometry.width / 2.0, c.y - geometry.height / 2.0)
            }
        }
    }
    pub(super) fn direction(self) -> &'a str {
        match self {
            Self::Flowchart(c) => &c.effective_dir,
            Self::Swimlane(c, dir, true) => c.requested_dir.as_deref().unwrap_or(dir.as_str()),
            Self::Swimlane(_, dir, false) => dir.as_str(),
        }
    }
}

pub(super) struct FlowchartNodeInventoryInput<'a> {
    pub(super) model: &'a FlowchartModel,
    pub(super) model_nodes: &'a [FlowNode],
    has_indexed_nodes: bool,
    pub(super) nodes_by_id: FxHashMap<&'a str, Option<&'a FlowNode>>,
    pub(super) subgraphs_by_id: FxHashMap<&'a str, &'a FlowSubgraph>,
    pub(super) subgraph_indices_by_id: FxHashMap<&'a str, usize>,
    pub(super) recursive_clusters: FxHashSet<&'a str>,
    pub(super) parent: FxHashMap<&'a str, &'a str>,
    dense_layout_nodes: Option<&'a [LayoutNode]>,
    pub(super) layout_nodes_by_id: FxHashMap<&'a str, NodeGeometry<'a>>,
    pub(super) layout_clusters_by_id: FxHashMap<&'a str, ClusterGeometry<'a>>,
    pub(super) dom_node_order_by_root:
        std::borrow::Cow<'a, std::collections::HashMap<String, Vec<String>>>,
    node_dom_indices: FxHashMap<&'a str, usize>,
    frozen_dom: Option<&'a merman_model::families::flowchart::render_graph::RenderNodeIndex>,
    pub(super) uses_flat_adapter_dom: bool,
    subgraph_ids_with_children: FxHashSet<&'a str>,
    pub(super) work_meter: &'a OperationWorkMeter,
}

impl<'a> FlowchartNodeInventoryInput<'a> {
    fn prepare(
        model: &'a FlowchartModel,
        render_context: &'a FlowchartRenderContext,
        layout: FlowchartNodeLayoutView<'a>,
        solved_node_parents: Option<&[Option<u32>]>,
        helper_ids: &'a std::collections::BTreeSet<String>,
        work_meter: &'a OperationWorkMeter,
    ) -> Result<Self> {
        let has_indexed_nodes = model.indexed_endpoints().is_some();
        let mut nodes_by_id = FxHashMap::default();
        if !has_indexed_nodes {
            nodes_by_id.reserve(model.nodes.len() + helper_ids.len());
            for node in &model.nodes {
                nodes_by_id.insert(node.id.as_str(), Some(node));
            }
        }
        for id in helper_ids {
            if !has_indexed_nodes || model.indexed_node(id).is_none() {
                nodes_by_id.entry(id.as_str()).or_insert(None);
            }
        }
        let mut subgraphs_by_id = FxHashMap::default();
        let mut subgraph_indices_by_id = FxHashMap::default();
        let mut subgraph_ids_with_children = FxHashSet::default();
        for (index, subgraph) in model.subgraphs.iter().enumerate() {
            let id = subgraph.id.as_str();
            if let std::collections::hash_map::Entry::Vacant(entry) = subgraphs_by_id.entry(id) {
                entry.insert(subgraph);
                subgraph_indices_by_id.insert(id, index);
            }
            if !layout.is_swimlane()
                && !subgraph.nodes.is_empty()
                && !render_context.is_subgraph_collapsed(id)
                && render_context.collapsed_replacement(id).is_none()
            {
                subgraph_ids_with_children.insert(id);
            }
        }
        let render_model = FlowchartRenderModelRef::new(model, render_context);
        let mut parent = match layout {
            FlowchartNodeLayoutView::Flowchart {
                nodes,
                clusters,
                solved_parents,
                ..
            } => {
                if model.subgraphs.is_empty() && clusters.is_empty() {
                    FxHashMap::default()
                } else {
                    flowchart_physical_parents(
                        render_model,
                        (nodes, clusters),
                        (solved_node_parents, solved_parents),
                        &mut subgraph_ids_with_children,
                        work_meter,
                        OperationPhase::Layout,
                    )?
                }
            }
            FlowchartNodeLayoutView::Swimlane {
                nodes,
                lanes,
                edge_owners,
                canonical,
                ..
            } => {
                let hierarchy =
                    edge_owners
                        .swimlane_hierarchy()
                        .ok_or_else(|| Error::InvalidModel {
                            message: "missing prepared Swimlane hierarchy".into(),
                        })?;
                hierarchy.project(
                    nodes,
                    lanes,
                    canonical,
                    &mut subgraph_ids_with_children,
                    work_meter,
                    OperationPhase::Layout,
                )?
            }
        };
        for id in helper_ids {
            if let Some((base, _)) = id.split_once("---")
                && let Some(owner) = parent.get(base).copied()
            {
                parent.insert(id, owner);
            }
        }
        let (
            dense_layout_nodes,
            layout_nodes_by_id,
            layout_clusters_by_id,
            dom_node_order_by_root,
            recursive_clusters,
            uses_flat_adapter_dom,
        ) = match layout {
            FlowchartNodeLayoutView::Flowchart {
                nodes,
                clusters,
                dom_node_order_by_root,
                dom,
                ..
            } => {
                let is_dense = has_indexed_nodes
                    && nodes.len() == model.nodes.len()
                    && nodes
                        .iter()
                        .zip(&model.nodes)
                        .all(|(layout_node, model_node)| model_node.id == layout_node.id);
                let (dense_layout_nodes, layout_nodes_by_id) = if is_dense {
                    (Some(nodes), FxHashMap::default())
                } else {
                    (
                        None,
                        nodes
                            .iter()
                            .map(|node| (node.id.as_str(), NodeGeometry::Flowchart(node)))
                            .collect(),
                    )
                };
                (
                    dense_layout_nodes,
                    layout_nodes_by_id,
                    clusters
                        .iter()
                        .map(|cluster| (cluster.id.as_str(), ClusterGeometry::Flowchart(cluster)))
                        .collect(),
                    std::borrow::Cow::Borrowed(dom_node_order_by_root),
                    dom_node_order_by_root
                        .keys()
                        .filter(|id| !id.is_empty())
                        .map(String::as_str)
                        .collect(),
                    dom.is_flat(),
                )
            }
            FlowchartNodeLayoutView::Swimlane {
                nodes,
                lanes,
                direction,
                canonical,
                ..
            } => {
                // FlowDB emits visible collapsed groups before authored vertices.
                let order = nodes
                    .iter()
                    .filter(|node| {
                        !node.is_edge_label && render_context.is_subgraph_collapsed(&node.id)
                    })
                    .map(|node| node.id.clone())
                    .chain(
                        model
                            .nodes
                            .iter()
                            .filter(|node| {
                                !render_context.is_subgraph_collapsed(&node.id)
                                    && render_context.collapsed_replacement(&node.id).is_none()
                            })
                            .map(|node| node.id.to_string()),
                    )
                    .chain(
                        nodes
                            .iter()
                            .filter(|node| node.is_edge_label)
                            .map(|node| node.id.clone()),
                    )
                    .collect();
                (
                    None,
                    nodes
                        .iter()
                        .filter(|node| !node.is_edge_label)
                        .map(|node| (node.id.as_str(), NodeGeometry::Swimlane(node)))
                        .collect(),
                    lanes
                        .iter()
                        .map(|lane| {
                            (
                                lane.id.as_str(),
                                ClusterGeometry::Swimlane(lane, direction, canonical),
                            )
                        })
                        .collect(),
                    std::borrow::Cow::Owned(std::collections::HashMap::from([(
                        String::new(),
                        order,
                    )])),
                    FxHashSet::default(),
                    false,
                )
            }
        };
        let (node_dom_indices, frozen_dom) = if dom_node_order_by_root
            .get("")
            .is_some_and(|order| !order.is_empty())
            && (uses_flat_adapter_dom || model.subgraphs.is_empty())
        {
            (FxHashMap::default(), None)
        } else {
            (
                flowchart_inventory_dom_indices(model, render_context),
                crate::hierarchy::frozen_dom_index(model, render_context),
            )
        };
        Ok(Self {
            model,
            model_nodes: &model.nodes,
            has_indexed_nodes,
            nodes_by_id,
            subgraphs_by_id,
            subgraph_indices_by_id,
            recursive_clusters,
            parent,
            dense_layout_nodes,
            layout_nodes_by_id,
            layout_clusters_by_id,
            dom_node_order_by_root,
            node_dom_indices,
            frozen_dom,
            uses_flat_adapter_dom,
            subgraph_ids_with_children,
            work_meter,
        })
    }

    pub(super) fn node_count(&self) -> usize {
        if self.has_indexed_nodes {
            self.model_nodes.len() + self.nodes_by_id.len()
        } else {
            self.nodes_by_id.len()
        }
    }

    pub(super) fn for_each_node_id(&self, mut visit: impl FnMut(&'a str)) {
        if self.has_indexed_nodes {
            for node in self.model_nodes {
                visit(node.id.as_str());
            }
            for &id in self.nodes_by_id.keys() {
                visit(id);
            }
        } else {
            for &id in self.nodes_by_id.keys() {
                visit(id);
            }
        }
    }

    fn node_entry(&self, id: &str) -> Option<Option<&'a FlowNode>> {
        if self.has_indexed_nodes
            && let Some(node) = self.model.indexed_node(id)
        {
            return Some(Some(node));
        }
        self.nodes_by_id.get(id).copied()
    }

    fn layout_node_count(&self) -> usize {
        match self.dense_layout_nodes {
            Some(nodes) => nodes.len(),
            None => self.layout_nodes_by_id.len(),
        }
    }

    pub(super) fn layout_node(&self, id: &str) -> Option<NodeGeometry<'a>> {
        if let Some(nodes) = self.dense_layout_nodes {
            return self
                .model
                .indexed_node_position(id)
                .and_then(|pos| nodes.get(pos))
                .map(NodeGeometry::Flowchart);
        }
        self.layout_nodes_by_id.get(id).copied()
    }

    pub(super) fn node_dom_index(&self, id: &str) -> Option<usize> {
        match self.frozen_dom {
            Some(index) => index.dom_ordinal(id).copied(),
            None => self.node_dom_indices.get(id).copied(),
        }
    }

    pub(super) fn subgraph_has_children(&self, id: &str) -> bool {
        self.subgraph_ids_with_children.contains(id)
    }
}

#[derive(Debug)]
pub struct FlowchartPreparedNodes {
    schedule: FlowchartNodeRootSchedule,
    dense_terminals: Vec<PreparedNodeTerminal>,
    dense_index: OnceLock<FxHashMap<Arc<str>, usize>>,
    terminals: FxHashMap<Arc<str>, PreparedNodeTerminal>,
    cluster_ids: Vec<String>,
    clusters: FxHashMap<String, FlowchartPreparedCluster>,
    pub(super) shape_geometries: Vec<FlowchartShapeGeometry>,
    _cluster_retained_reservation: PreparedTextRetainedReservation,
    _cluster_paint_reservations: Vec<PreparedTextRetainedReservation>,
}

#[cfg(all(feature = "test-support", feature = "diagram-flowchart"))]
thread_local! {
    static PAINT_TABLE_ENTRIES_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Debug)]
pub struct FlowchartPreparedCluster {
    pub compiled: FlowchartCompiledStyles,
    pub rect_style: String,
    pub fill: String,
    pub stroke: String,
    pub title_text_style: std::sync::Arc<FlowchartNodeSourceTypography>,
}

fn cluster_rect_style(
    compiled: &FlowchartCompiledStyles,
    solved_frame: Option<[f64; 2]>,
    work: &OperationWorkMeter,
) -> Result<String> {
    let source = compiled.node_style.trim();
    let Some(frame) = solved_frame.filter(|_| compiled.rectangle_size != [None; 2]) else {
        return Ok(source.to_owned());
    };
    work.charge(source.len().div_ceil(64).max(1))?;
    let mut style = String::new();
    let allocation_error = |_| Error::LayoutAllocationFailed {
        backend: "flowchart cluster style",
    };
    style.try_reserve(source.len()).map_err(allocation_error)?;
    visit_parsed_style_declarations(source, |declaration| {
        let axis = match declaration.property() {
            "width" => Some(0),
            "height" => Some(1),
            _ => None,
        };
        if axis.is_some_and(|index| compiled.rectangle_size[index].is_some()) {
            return;
        }
        if !style.is_empty() {
            style.push(';');
        }
        let _ = write!(
            &mut style,
            "{}:{}",
            declaration.property_css(),
            declaration.source_value(),
        );
    });
    for ((property, value), authored) in ["width", "height"]
        .into_iter()
        .zip(frame)
        .zip(compiled.rectangle_size)
    {
        if authored.is_some() {
            let value = canonical_number(value.max(1.0)).to_string();
            style
                .try_reserve(property.len() + value.len() + ";:px !important".len())
                .map_err(allocation_error)?;
            if !style.is_empty() {
                style.push(';');
            }
            let _ = write!(&mut style, "{property}:{value}px !important");
        }
    }
    Ok(style)
}

impl FlowchartPreparedCluster {
    fn prepare(
        compiled: FlowchartCompiledStyles,
        (fill, stroke): (&str, &str),
        agentflow: bool,
        solved_frame: Option<[f64; 2]>,
        title_text_style: Option<std::sync::Arc<FlowchartNodeSourceTypography>>,
        work: &std::sync::Arc<OperationWorkMeter>,
    ) -> Result<(Option<Self>, PreparedTextRetainedReservation)> {
        let fill = if agentflow {
            compiled.fill.as_deref().unwrap_or(fill)
        } else {
            fill
        };
        let rect_style = cluster_rect_style(&compiled, solved_frame, work)?;
        let bytes = rect_style
            .len()
            .saturating_add(fill.len())
            .saturating_add(stroke.len());
        work.charge(bytes.div_ceil(64))?;
        let reservation = work.reserve_prepared_text_retained_bytes(bytes)?;
        let Some(title_text_style) = title_text_style else {
            return Ok((None, reservation));
        };
        let cluster = Self {
            rect_style,
            fill: fill.to_owned(),
            stroke: stroke.to_owned(),
            compiled,
            title_text_style,
        };
        Ok((Some(cluster), reservation))
    }
}

impl FlowchartPreparedNodes {
    #[cfg(all(feature = "test-support", feature = "diagram-flowchart"))]
    pub fn paint_table_entries_built() -> usize {
        PAINT_TABLE_ENTRIES_BUILT.get()
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "Node terminals bind existing layout and label artifacts to the operation theme"
    )]
    pub fn prepare(
        model: &FlowchartModel,
        render_context: &FlowchartRenderContext,
        class_defs: &FlowchartClassDefinitions<'_>,
        layout: FlowchartNodeLayoutView<'_>,
        svg_labels: &FlowchartSvgLabelSidecar,
        config: &PresentationConfig,
        prepared_theme: &FlowchartPreparedTheme,
        render_config: &FlowchartRenderConfig,
        work: &std::sync::Arc<OperationWorkMeter>,
        prepare_paint: bool,
    ) -> Result<Self> {
        Self::prepare_with_geometry(
            model,
            render_context,
            class_defs,
            layout,
            svg_labels,
            config,
            prepared_theme,
            render_config,
            work,
            prepare_paint,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_with_geometry(
        model: &FlowchartModel,
        render_context: &FlowchartRenderContext,
        class_defs: &FlowchartClassDefinitions<'_>,
        layout: FlowchartNodeLayoutView<'_>,
        svg_labels: &FlowchartSvgLabelSidecar,
        config: &PresentationConfig,
        prepared_theme: &FlowchartPreparedTheme,
        render_config: &FlowchartRenderConfig,
        work: &std::sync::Arc<OperationWorkMeter>,
        prepare_paint: bool,
        shape_measurer: Option<&dyn TextMeasurer>,
    ) -> Result<Self> {
        let swimlane = layout.is_swimlane();
        let source_base = if render_config.node_wrap_mode == WrapMode::HtmlLike {
            &render_config.html_label_text_style
        } else {
            &render_config.text_style
        };
        let (owners, use_projected_edges, canonical) = match layout {
            FlowchartNodeLayoutView::Flowchart {
                edge_owners,
                uses_projected_edges,
                canonical,
                ..
            } => (edge_owners, uses_projected_edges, canonical),
            FlowchartNodeLayoutView::Swimlane {
                edge_owners,
                canonical,
                ..
            } => (edge_owners, canonical, canonical),
        };
        let use_classic_group_size = canonical
            && !swimlane
            && uses_solved_classic_group_size(
                model.keyword == "agentflow-beta",
                prepared_theme.native.is_some(),
                prepared_theme.compatibility.look,
            );
        let use_solved_group_frame = use_classic_group_size
            || (canonical
                && !swimlane
                && model.keyword != "agentflow-beta"
                && prepared_theme.native.is_some());
        let helper_ids =
            flowchart_helper_node_ids(model, render_context, owners, use_projected_edges);
        let input = FlowchartNodeInventoryInput::prepare(
            model,
            render_context,
            layout,
            owners.solved_node_parents(),
            &helper_ids,
            work,
        )?;
        let schedule = prepare_flowchart_node_root_schedule(&input)?;
        let uses_theme_ordinals = prepare_paint
            && prepared_theme
                .native
                .as_ref()
                .is_some_and(|native| native.uses_node_ordinal_palette());
        let ordinals = uses_theme_ordinals.then(|| {
            flowchart_node_theme_ordinals(
                &model.nodes,
                &model.subgraphs,
                render_context,
                use_projected_edges,
            )
        });
        let mut render_model = FlowchartRenderModelRef::new(model, render_context);
        if canonical {
            render_model = render_model.with_shoal_svg_text(
                render_config.node_html_labels,
                render_config.edge_html_labels,
            );
        }
        let selection_inputs = NodeSelectionInputs::new(
            &prepared_theme.compatibility,
            render_config,
            prepared_theme.native.as_ref(),
        )
        .with_agentflow_palette_border(model.keyword == "agentflow-beta");
        let mut node_classes = FlowchartNodeClassStyles::new(class_defs.source());
        let mut layout_styles = FlowchartLayoutClassStyles::default();
        let node_count = input.layout_node_count();
        let flat_dense_schedule = input.has_indexed_nodes
            && !swimlane
            && schedule.nested().is_empty()
            && input.dense_layout_nodes.is_some()
            && input.subgraphs_by_id.is_empty()
            && schedule.top().len() == model.nodes.len()
            && schedule
                .top()
                .iter()
                .zip(&model.nodes)
                .all(|(id, node)| id.as_ref() == node.id);
        let mut dense_terminals = Vec::new();
        let mut terminals = FxHashMap::default();
        let mut admitted_nodes = FxHashSet::default();
        let mut shape_geometries = Vec::new();
        let allocation_error = |_| Error::LayoutAllocationFailed {
            backend: "Flowchart node inventory",
        };
        if prepare_paint {
            if flat_dense_schedule {
                dense_terminals
                    .try_reserve(node_count)
                    .map_err(allocation_error)?;
            } else {
                terminals
                    .try_reserve(node_count)
                    .map_err(allocation_error)?;
            }
        } else {
            admitted_nodes
                .try_reserve(node_count)
                .map_err(allocation_error)?;
        }
        if shape_measurer.is_some() {
            crate::shape_geometry::reserve_geometry(&mut shape_geometries, node_count)?;
        }
        // Any typography missing from the label sidecar still reserves retained bytes.
        // Hold those reservations through cluster admission on both paths.
        let mut layout_typography = Vec::new();
        for (slot, id) in schedule
            .top()
            .iter()
            .chain(schedule.nested().iter().flat_map(|(_, order)| order.iter()))
            .enumerate()
        {
            let id_text = id.as_ref();
            work.checkpoint(OperationPhase::Layout)?;
            work.charge(1)?;
            let layout_node = if flat_dense_schedule {
                input
                    .dense_layout_nodes
                    .and_then(|nodes| nodes.get(slot))
                    .map(NodeGeometry::Flowchart)
            } else {
                input.layout_node(id_text)
            };
            let Some(layout_node) = layout_node else {
                continue;
            };
            let (source_styles, terminal_shape, label_source, authored_node) =
                if flat_dense_schedule {
                    let node = &model.nodes[slot];
                    (
                        (node.classes.as_slice(), node.styles.as_slice()),
                        Some(node.layout_shape.as_deref().unwrap_or("squareRect")),
                        (
                            render_model
                                .node_label_for_render(node)
                                .unwrap_or(node.id.as_str()),
                            node.label_type.as_deref().unwrap_or("text"),
                        ),
                        Some(node),
                    )
                } else if let Some(subgraph) = input.subgraphs_by_id.get(id_text)
                    && (render_context.is_subgraph_collapsed(id_text)
                        || !input.subgraph_has_children(id))
                {
                    let Some(index) = input.subgraph_indices_by_id.get(id_text).copied() else {
                        continue;
                    };
                    let shape = if render_context.is_subgraph_collapsed(id_text) {
                        "collapsedGroup"
                    } else {
                        "squareRect"
                    };
                    (
                        render_model.effective_subgraph_css(index, subgraph),
                        Some(shape),
                        (
                            render_model.subgraph_title_for_render(index, subgraph),
                            subgraph.label_type.as_deref().unwrap_or("text"),
                        ),
                        None,
                    )
                } else if let Some(node) = input.node_entry(id_text) {
                    (
                        node.map_or((&[][..], &[][..]), |node| {
                            (node.classes.as_slice(), node.styles.as_slice())
                        }),
                        node.as_ref().map(|node| {
                            // Match resolve_node_render_info, including the direct-model fallback.
                            node.layout_shape.as_deref().unwrap_or("squareRect")
                        }),
                        node.map_or((id_text, "text"), |node| {
                            (
                                render_model
                                    .node_label_for_render(node)
                                    .unwrap_or(node.id.as_str()),
                                node.label_type.as_deref().unwrap_or("text"),
                            )
                        }),
                        node,
                    )
                } else {
                    continue;
                };
            let label_dom = (
                prepared_theme.compatibility.html_labels,
                FlowchartLabelDom::node(
                    terminal_shape.unwrap_or("squareRect"),
                    label_source.0,
                    label_source.1,
                    render_config.node_html_labels,
                    prepared_theme.compatibility.look.is_hand_drawn(),
                ),
            );
            let structural = FlowchartStructuralLabelTypography::prepare(
                class_defs,
                label_dom.0,
                label_dom.1,
                |units| work.charge(units).map_err(Into::into),
            )?;
            let include_default_class = !render_context.is_subgraph_collapsed(id_text);
            let (classes, styles) = source_styles;
            let label_owner = if flat_dense_schedule {
                svg_labels.node_owner_for_dense_slot(
                    model.nodes.len(),
                    true,
                    slot,
                    id_text,
                    swimlane,
                )
            } else {
                svg_labels.node_owner(id_text, swimlane)
            };
            let source_text_style =
                match label_owner.and_then(|owner| svg_labels.node_source_style(owner)) {
                    Some(style) => std::borrow::Cow::Borrowed(style),
                    None => {
                        let parent =
                            structural.apply_to_parent(std::borrow::Cow::Borrowed(source_base));
                        let cascade = layout_styles.prepare(
                            class_defs.source(),
                            classes,
                            styles,
                            include_default_class,
                            |units| work.charge(units).map_err(Into::into),
                        )?;
                        let mut style = cascade
                            .resolve(
                                parent.as_ref(),
                                |_| {},
                                |units| work.charge(units).map_err(Into::into),
                            )?
                            .0
                            .style;
                        structural.apply_to_content(&mut style);
                        std::borrow::Cow::Owned(std::sync::Arc::new(
                            FlowchartNodeSourceTypography::prepare(
                                std::borrow::Cow::Owned(style.into_owned()),
                                Some(work),
                            )?,
                        ))
                    }
                };
            let geometry = shape_measurer.and_then(|measurer| {
                let NodeGeometry::Flowchart(node) = layout_node else {
                    return None;
                };
                if input.layout_clusters_by_id.contains_key(id_text)
                    || render_context.collapsed_replacement(id).is_some()
                {
                    return None;
                }
                let authored = authored_node.or_else(|| input.node_entry(id_text).flatten());
                let shape = FlowchartShape::resolve(terminal_shape?)?;
                if authored.is_some_and(|node| node.is_subgraph_anchor())
                    && !input.subgraphs_by_id.contains_key(id_text)
                {
                    return None;
                }
                Some((node, authored, shape, measurer))
            });
            let bbox_y_offset = if let Some((_, _, shape, measurer)) = geometry
                && !render_config.node_html_labels
                && crate::preparation::shape_uses_label_bbox_y(shape, label_source)
            {
                work.charge(1 + label_source.0.len().div_ceil(64))?;
                measurer.measure_svg_create_text_bbox_y_offset_px(
                    label_source.0,
                    source_text_style.as_ref().as_ref(),
                )
            } else {
                0.0
            };
            let source_text_style = if prepare_paint {
                Some(source_text_style.into_owned())
            } else {
                if let std::borrow::Cow::Owned(style) = source_text_style {
                    layout_typography.push(style);
                }
                None
            };
            let occurrence_inputs = if model.keyword == "agentflow-beta"
                && render_context.is_subgraph_collapsed(id_text)
            {
                selection_inputs.for_collapsed_agentflow()
            } else {
                selection_inputs
            };
            let prepare_radii = geometry.is_some_and(|(_, _, shape, _)| {
                matches!(
                    shape,
                    FlowchartShape::Process | FlowchartShape::RoundedRectangle
                )
            });
            let (terminal, radii) = PreparedNodeTerminal::prepare(
                class_defs,
                &mut node_classes,
                (classes, styles, include_default_class),
                terminal_shape,
                &structural,
                (source_text_style, prepare_radii),
                ordinals
                    .as_ref()
                    .and_then(|ordinals| ordinals.get(id_text).copied()),
                &occurrence_inputs,
                work,
            )?;
            if let Some((node, authored, shape, _)) = geometry {
                let label = crate::preparation::retained_shape_label(
                    node,
                    authored,
                    label_source.0,
                    config,
                    canonical,
                );
                let icon = authored
                    .and_then(|node| node.icon.as_deref())
                    .is_some_and(|name| !name.trim().is_empty());
                use crate::node_geometry::{
                    FlowchartRectangleGeometry, PreparedFlowchartNodeGeometry,
                };
                let prepared = if swimlane {
                    svg_labels.node_geometry(id_text, false)
                } else {
                    label_owner.and_then(|owner| svg_labels.node_geometry_for_owner(owner))
                };
                let rectangle = match prepared {
                    Some(PreparedFlowchartNodeGeometry::Rectangle(rectangle)) => rectangle,
                    _ => FlowchartRectangleGeometry::from_layout_node(node),
                };
                let local = LocalShapeInput {
                    shape,
                    node,
                    label,
                    radii,
                    rectangle: rectangle.shape,
                    bbox_y_offset,
                    canonical,
                    padding: render_config.node_padding,
                    neo: prepared_theme.compatibility.look.is_neo(),
                    html_labels: render_config.node_html_labels,
                    icon_size: authored.map(|node| {
                        crate::shape_geometry::details::asset_icon_size(
                            node.asset_width,
                            node.asset_height,
                        )
                    }),
                    asset_present: icon,
                    asset_label_on_top: authored.and_then(|node| node.pos.as_deref()) == Some("t"),
                    image: match prepared {
                        Some(PreparedFlowchartNodeGeometry::ImageSquare(image)) => Some(image),
                        _ => None,
                    },
                    agentflow: model.keyword == "agentflow-beta",
                };
                if let Some(geometry) = crate::preparation::prepare_local_shape(local, work)? {
                    crate::shape_geometry::reserve_geometry(&mut shape_geometries, 1)?;
                    shape_geometries.push(geometry);
                }
            }
            let duplicate = if let Some(terminal) = terminal {
                #[cfg(all(feature = "test-support", feature = "diagram-flowchart"))]
                PAINT_TABLE_ENTRIES_BUILT.set(PAINT_TABLE_ENTRIES_BUILT.get() + 1);
                if flat_dense_schedule {
                    dense_terminals.push(terminal);
                    false
                } else {
                    terminals.insert(Arc::clone(id), terminal).is_some()
                }
            } else {
                !admitted_nodes.insert(id_text)
            };
            if duplicate {
                return Err(Error::InvalidModel {
                    message: format!("Flowchart emits themed node `{id}` more than once"),
                });
            }
        }
        let cluster_ids = prepared_cluster_ids(model, layout, &input, &schedule)?;
        let render_model = FlowchartRenderModelRef::new(model, render_context);
        let mut clusters = FxHashMap::default();
        let cluster_retained_bytes = cluster_ids.iter().fold(0usize, |bytes, id| {
            bytes
                .saturating_add(std::mem::size_of::<FlowchartPreparedCluster>())
                .saturating_add(std::mem::size_of::<PreparedTextRetainedReservation>())
                .saturating_add(std::mem::size_of::<String>() * 2)
                .saturating_add(id.len().saturating_mul(2))
        });
        let cluster_retained_reservation =
            work.reserve_prepared_text_retained_bytes(cluster_retained_bytes)?;
        let mut cluster_paint_reservations = Vec::with_capacity(cluster_ids.len());
        let mut remaining = cluster_ids
            .iter()
            .map(String::as_str)
            .collect::<FxHashSet<_>>();
        let top_lane_ids = match layout {
            FlowchartNodeLayoutView::Swimlane { lanes, .. } => lanes
                .iter()
                .filter(|lane| lane.parent_id.is_none())
                .map(|lane| lane.id.as_str())
                .collect::<FxHashSet<_>>(),
            FlowchartNodeLayoutView::Flowchart { .. } => FxHashSet::default(),
        };
        let lane_ids = match layout {
            FlowchartNodeLayoutView::Swimlane { lanes, .. } => lanes
                .iter()
                .map(|lane| lane.id.as_str())
                .collect::<Vec<_>>(),
            FlowchartNodeLayoutView::Flowchart { .. } => Vec::new(),
        };
        for id in model
            .subgraphs
            .iter()
            .map(|subgraph| subgraph.id.as_str())
            .chain(lane_ids)
        {
            work.charge(1)?;
            if !remaining.remove(id) {
                continue;
            }
            let source = input
                .subgraphs_by_id
                .get(id)
                .zip(input.subgraph_indices_by_id.get(id))
                .map(|(subgraph, index)| render_model.effective_subgraph_css(*index, subgraph))
                .unwrap_or_default();
            let lane = top_lane_ids.contains(id);
            let owner = if lane {
                svg_labels.swimlane_group_title_owner(id)
            } else {
                svg_labels.subgraph_title_owner(id)
            };
            let title_text_style = match owner
                .and_then(|owner| svg_labels.node_source_style(owner))
                .cloned()
            {
                Some(style) => style,
                None => {
                    let base = if !lane && render_config.edge_html_labels {
                        &render_config.html_label_text_style
                    } else {
                        &render_config.text_style
                    };
                    let cascade = layout_styles.prepare(
                        class_defs.source(),
                        source.0,
                        source.1,
                        false,
                        |units| work.charge(units).map_err(Into::into),
                    )?;
                    let style = cascade
                        .resolve(base, |_| {}, |units| work.charge(units).map_err(Into::into))?
                        .0
                        .style
                        .into_owned();
                    std::sync::Arc::new(FlowchartNodeSourceTypography::prepare(
                        std::borrow::Cow::Owned(style),
                        Some(work),
                    )?)
                }
            };
            let compiled = if use_classic_group_size {
                node_classes.compile_group_with_meter(source.0, source.1, work)?
            } else {
                node_classes
                    .compile_with_charge(source.0, source.1, false, |units| work.charge(units))?
            };
            let solved_frame = if use_solved_group_frame {
                match input.layout_clusters_by_id.get(id) {
                    Some(ClusterGeometry::Flowchart(cluster)) => {
                        Some([cluster.width, cluster.height])
                    }
                    _ => None,
                }
            } else {
                None
            };
            let paint_title = if prepare_paint {
                Some(title_text_style)
            } else {
                layout_typography.push(title_text_style);
                None
            };
            let (cluster, reservation) = FlowchartPreparedCluster::prepare(
                compiled,
                (
                    &render_config.cluster_fill_color,
                    &render_config.cluster_stroke_color,
                ),
                model.keyword == "agentflow-beta",
                solved_frame,
                paint_title,
                work,
            )?;
            cluster_paint_reservations.push(reservation);
            if let Some(cluster) = cluster {
                #[cfg(all(feature = "test-support", feature = "diagram-flowchart"))]
                PAINT_TABLE_ENTRIES_BUILT.set(PAINT_TABLE_ENTRIES_BUILT.get() + 1);
                clusters.insert(id.to_owned(), cluster);
            }
        }
        if !remaining.is_empty() {
            return Err(Error::InvalidModel {
                message: "Flowchart hierarchy emits clusters outside the semantic inventory".into(),
            });
        }
        Ok(Self {
            schedule,
            dense_terminals,
            dense_index: OnceLock::new(),
            terminals,
            cluster_ids,
            clusters,
            shape_geometries,
            _cluster_retained_reservation: cluster_retained_reservation,
            _cluster_paint_reservations: cluster_paint_reservations,
        })
    }

    pub fn schedule(&self) -> &FlowchartNodeRootSchedule {
        &self.schedule
    }
    pub fn node(&self, id: &str) -> Option<&PreparedNodeTerminal> {
        if !self.dense_terminals.is_empty() {
            let index = self.dense_index.get_or_init(|| {
                let mut map = FxHashMap::with_capacity_and_hasher(
                    self.dense_terminals.len(),
                    Default::default(),
                );
                for (slot, key) in self.schedule.top().iter().enumerate() {
                    map.insert(Arc::clone(key), slot);
                }
                map
            });
            return index
                .get(id)
                .and_then(|&slot| self.dense_terminals.get(slot));
        }
        self.terminals.get(id)
    }
    #[cfg(all(
        feature = "native-compact",
        any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
        any(
            feature = "layout-dagre",
            feature = "layout-elk",
            feature = "layout-shoal-flat"
        )
    ))]
    pub(crate) fn node_at(&self, slot: usize, id: &str) -> Option<&PreparedNodeTerminal> {
        if !self.dense_terminals.is_empty()
            && self
                .schedule
                .top()
                .get(slot)
                .is_some_and(|key| key.as_ref() == id)
        {
            return self.dense_terminals.get(slot);
        }
        self.node(id)
    }
    pub fn cluster_ids(&self) -> impl Iterator<Item = &str> {
        self.cluster_ids.iter().map(String::as_str)
    }
    pub fn cluster(&self, id: &str) -> Result<&FlowchartPreparedCluster> {
        self.clusters.get(id).ok_or_else(|| Error::InvalidModel {
            message: format!("missing prepared Flowchart cluster `{id}`"),
        })
    }
}

/// Borrows prepared typography or resolves the source cascade for a standalone probe.
pub fn flowchart_node_source_text_style<'a>(
    prepared_nodes: &'a FlowchartPreparedNodes,
    node_id: Option<&str>,
    label_base_style: &TextStyle,
    class_defs: &IndexMap<String, Vec<String>>,
    node_classes: &[String],
    node_styles: &[String],
) -> Cow<'a, TextStyle> {
    if let Some(prepared) = node_id.and_then(|id| prepared_nodes.node(id)) {
        return Cow::Borrowed(prepared.source_text_style.as_ref());
    }
    Cow::Owned(
        flowchart_effective_text_style_for_node_classes(
            label_base_style,
            class_defs,
            node_classes,
            node_styles,
        )
        .into_owned(),
    )
}

fn prepared_cluster_ids(
    model: &FlowchartModel,
    layout: FlowchartNodeLayoutView<'_>,
    input: &FlowchartNodeInventoryInput<'_>,
    schedule: &FlowchartNodeRootSchedule,
) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    let scheduled_roots = schedule
        .nested()
        .iter()
        .map(|(id, _)| id.as_str())
        .collect::<FxHashSet<_>>();
    if input.uses_flat_adapter_dom {
        ids.extend(
            input
                .dom_node_order_by_root
                .get("")
                .into_iter()
                .flatten()
                .filter(|id| {
                    input.subgraphs_by_id.contains_key(id.as_str())
                        && input.layout_clusters_by_id.contains_key(id.as_str())
                })
                .cloned(),
        );
        if ids.is_empty() {
            let mut seen = FxHashSet::default();
            ids.extend(
                model
                    .subgraphs
                    .iter()
                    .filter(|subgraph| {
                        seen.insert(subgraph.id.as_str())
                            && input
                                .layout_clusters_by_id
                                .contains_key(subgraph.id.as_str())
                    })
                    .map(|subgraph| subgraph.id.clone()),
            );
        }
    } else if let FlowchartNodeLayoutView::Swimlane { lanes, .. } = layout {
        ids.extend(
            lanes
                .iter()
                .filter(|lane| input.subgraph_has_children(&lane.id))
                .map(|lane| lane.id.clone()),
        );
    } else {
        for id in input.subgraphs_by_id.keys().copied() {
            if !input.subgraph_has_children(id) || !input.layout_clusters_by_id.contains_key(id) {
                continue;
            }
            let root = if input.recursive_clusters.contains(id) {
                Some(id)
            } else {
                schedule.effective_parents().parent(id)
            };
            if root.is_none_or(|root| scheduled_roots.contains(root)) {
                ids.push(id.to_owned());
            }
        }
    }
    let mut seen = FxHashSet::default();
    for id in &ids {
        input.work_meter.charge(1)?;
        if !seen.insert(id.as_str()) {
            return Err(Error::InvalidModel {
                message: format!("Flowchart hierarchy emits cluster `{id}` more than once"),
            });
        }
    }
    Ok(ids)
}

fn prepare_flowchart_node_root_schedule(
    ctx: &FlowchartNodeInventoryInput<'_>,
) -> Result<FlowchartNodeRootSchedule> {
    let effective_parents = FlowchartEffectiveParentIndex::prepare(
        &ctx.parent,
        |id| {
            (ctx.subgraphs_by_id.contains_key(id) || ctx.layout_clusters_by_id.contains_key(id))
                && !ctx.recursive_clusters.contains(id)
        },
        ctx.work_meter,
    )?;
    let mut candidates = FlowchartDomCandidateBuckets::prepare(ctx, &effective_parents)?;
    let order = if ctx.uses_flat_adapter_dom {
        FlowchartNodeRootOrder::flat(flowchart_flat_dom_order(ctx, candidates.take(None))?)
    } else {
        FlowchartNodeRootOrder::prepare_nested(
            &ctx.subgraphs_by_id,
            &ctx.subgraph_ids_with_children,
            &ctx.recursive_clusters,
            ctx.work_meter,
            |root| flowchart_dom_order_for_root(ctx, root, candidates.take(root)),
        )?
    };
    Ok(FlowchartNodeRootSchedule::new(effective_parents, order))
}

pub(crate) fn flowchart_node_theme_ordinals<'a>(
    nodes: &'a [FlowNode],
    subgraphs: &'a [FlowSubgraph],
    render_context: &FlowchartRenderContext,
    uses_elk_adapter_dom: bool,
) -> FxHashMap<&'a str, usize> {
    let subgraph_ids: FxHashSet<&str> = subgraphs
        .iter()
        .map(|subgraph| subgraph.id.as_str())
        .collect();
    let mut ordinals = FxHashMap::default();
    let mut next_ordinal = 1usize;

    // Theme ordinals describe surfaces that reach the Node emitter, not Graphlib/ELK vertices.
    // ELK materializes every subgraph as a node in the semantic model, but renders it as a
    // cluster. Collapsed groups are nodes in either backend; hidden descendants own no slot.
    for node in nodes {
        if subgraph_ids.contains(node.id.as_str())
            || render_context
                .collapsed_replacement(node.id.as_str())
                .is_some()
        {
            continue;
        }
        if let std::collections::hash_map::Entry::Vacant(entry) = ordinals.entry(node.id.as_str()) {
            entry.insert(next_ordinal);
            next_ordinal += 1;
        }
    }

    for subgraph in subgraphs.iter().filter(|subgraph| {
        render_context.collapsed_replacement(&subgraph.id).is_none()
            && (render_context.is_subgraph_collapsed(&subgraph.id)
                || !uses_elk_adapter_dom && subgraph.nodes.is_empty())
    }) {
        if let std::collections::hash_map::Entry::Vacant(entry) =
            ordinals.entry(subgraph.id.as_str())
        {
            entry.insert(next_ordinal);
            next_ordinal += 1;
        }
    }

    ordinals
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanded_clusters_reserve_each_copy_of_shared_rectangle_style() {
        use merman_render_core::resources::{RenderResourcePolicy, ResourceLimitId};
        use std::sync::Arc;

        let definitions = IndexMap::from([(
            "shared".to_owned(),
            vec![format!("--custom:{}", "x".repeat(16_384))],
        )]);
        let compiled =
            FlowchartNodeClassStyles::new(&definitions).compile(&["shared".to_owned()], &[], false);
        let colors = ("#fff", "#000");
        let budget = compiled.node_style.len() + colors.0.len() + colors.1.len();
        let work = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::default()
                .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, budget)
                .unwrap(),
        ));
        let title = Arc::new(
            FlowchartNodeSourceTypography::prepare(Cow::Owned(TextStyle::default()), None).unwrap(),
        );
        let (first, reservation) = FlowchartPreparedCluster::prepare(
            compiled.clone(),
            colors,
            false,
            None,
            Some(Arc::clone(&title)),
            &work,
        )
        .unwrap();
        assert_eq!(first.as_ref().unwrap().rect_style, compiled.node_style);
        assert_eq!(work.prepared_text_retained_bytes(), budget);
        assert!(matches!(
            FlowchartPreparedCluster::prepare(compiled, colors, false, None, Some(title), &work),
            Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_prepared_text_retained_bytes"
        ));
        drop((first, reservation));
        assert_eq!(work.prepared_text_retained_bytes(), 0);
    }

    fn node(id: &str) -> FlowNode {
        FlowNode {
            id: id.into(),
            provenance: Default::default(),
            label: None,
            label_type: None,
            layout_shape: None,
            shape: None,
            icon: None,
            form: None,
            pos: None,
            img: None,
            constraint: None,
            asset_width: None,
            asset_height: None,
            classes: Vec::new(),
            styles: Vec::new(),
            link: None,
            link_target: None,
            have_callback: false,
        }
    }

    fn subgraph(id: &str, nodes: &[&str]) -> FlowSubgraph {
        FlowSubgraph {
            id: id.to_string(),
            title: id.to_string(),
            dir: None,
            has_explicit_dir: false,
            label_type: None,
            classes: Vec::new(),
            styles: Vec::new(),
            nodes: nodes.iter().map(|node| (*node).to_string()).collect(),
            metadata: Default::default(),
        }
    }

    #[test]
    fn node_theme_ordinals_follow_actual_node_emitter_surfaces() {
        let nodes = vec![node("A"), node("group"), node("A"), node("empty")];
        let subgraphs = vec![subgraph("group", &["A"]), subgraph("empty", &[])];

        let context = FlowchartRenderContext::default();
        let dagre = flowchart_node_theme_ordinals(&nodes, &subgraphs, &context, false);
        assert_eq!(dagre.len(), 2);
        assert_eq!(dagre.get("A"), Some(&1));
        assert_eq!(dagre.get("empty"), Some(&2));
        assert!(!dagre.contains_key("group"));

        let elk = flowchart_node_theme_ordinals(&nodes, &subgraphs, &context, true);
        assert_eq!(elk.len(), 1);
        assert_eq!(elk.get("A"), Some(&1));
        assert!(!elk.contains_key("group"));
        assert!(!elk.contains_key("empty"));
    }
}
