//! Replays a parsed Flowchart or Swimlane and projects its canonical model.

#[cfg(feature = "links")]
use super::ClickAction;
use super::statement_sink::StatementReplay;
use super::{
    EdgeAction, FlowchartAst, LinkToken, NodeAction, ShapeData, StatementEvent, Stmt,
    SubgraphBlock, TitleKind, is_ecmascript_trim_char, link, trim_flowdb_label_text,
};
use crate::flowchart::retained::RetainedMaterialization;
use crate::grid::{InlineGridCoordinates, InlineGridReplay};
use indexmap::IndexMap;
#[cfg(feature = "rich-html")]
use merman_markup::sanitize::{
    sanitize_text_as_html_fragment_controlled, sanitize_text_controlled,
};
#[cfg(feature = "presentation")]
use merman_model::families::flowchart::FlowchartRenderContext;
use merman_model::families::flowchart::{
    FlowDroppedSubgraphMember, FlowEdge, FlowEdgeDefaults, FlowNode, FlowNodeProvenance,
    FlowSubgraph, FlowSubgraphVertexStyle, FlowchartLabelSourceOwner, FlowchartModel,
    FlowchartRenderLabelSources, FlowchartSubgraphStyles, flowchart_svg_text_source,
};
use merman_model::grid::GridPlacementOwner;
use merman_model::source::SourceParseFailure;
use merman_model::warnings::{DiagramWarningFact, FLOWCHART_EXPLICIT_DIRECTION_WARNING_RULE_ID};
use merman_model::{OperationControl, OperationControlResult, SourceSpan, config::MermaidConfig};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

mod build;
#[cfg(not(all(
    feature = "rich-html",
    feature = "links",
    feature = "css-styles",
    feature = "source-config"
)))]
mod capabilities;
mod indexed;
mod model;
mod semantic;
mod shape_data;
mod subgraph;

use build::FlowchartBuildState;
pub use indexed::{
    IndexedFlowchartParseError, parse_indexed_flowchart, parse_indexed_flowchart_checked,
    parse_indexed_flowchart_with_policy_checked,
};
use model::{Edge, EdgeDefaults, EdgeName, Node};
use semantic::{FlowchartSemanticContext, apply_semantic_statements};
use shape_data::{
    ShapeDataDocument, apply_shape_data_value_to_node, prepare_flowchart_shape_data, value_to_bool,
    value_to_string,
};
use subgraph::SubgraphBuilder;

type Result<T> = std::result::Result<T, String>;
type CheckedResult<T> = std::result::Result<T, SourceParseFailure<String>>;

#[derive(Debug, Clone)]
struct FlowSubGraph {
    pub id: String,
    pub nodes: Vec<String>,
    pub title: String,
    pub classes: Vec<String>,
    pub styles: Vec<String>,
    pub dir: Option<String>,
    pub has_explicit_dir: bool,
    pub label_type: String,
    pub metadata: Option<Value>,
}

struct FlowchartSemanticSource<'ast> {
    keyword: String,
    direction: Option<String>,
    acc_title: Option<String>,
    acc_descr: Option<String>,
    class_defs: IndexMap<String, Vec<String>>,
    tooltips: HashMap<String, String>,
    edge_defaults: EdgeDefaults,
    vertex_calls: Vec<usize>,
    nodes: Vec<Node<'ast>>,
    edges: Vec<Edge<'ast>>,
    shared_edge_labels: Vec<(usize, usize)>,
    retained: RetainedMaterialization,
    subgraphs: Vec<FlowSubGraph>,
    subgraph_declaration_owners: Vec<usize>,
    dropped_subgraph_members: Vec<FlowDroppedSubgraphMember>,
    subgraph_vertex_styles: FlowchartSubgraphStyles,
    #[cfg(feature = "presentation")]
    collapsed_subgraphs: Option<rustc_hash::FxHashSet<String>>,
    grid_coordinates: InlineGridCoordinates,
    warning_facts: Vec<DiagramWarningFact>,
}

impl<Text: AsRef<str>> FlowchartAst<Text> {
    /// Consumes the parsed statements and constructs the canonical model.
    ///
    /// `acc_title` and `acc_descr` come from the same lexer that produced this AST.
    /// A model error carries the message for the caller's fallback parse diagnostic.
    #[doc(hidden)]
    pub fn into_model(
        self,
        diagram_type: &str,
        config: &MermaidConfig,
        acc_title: Option<String>,
        acc_descr: Option<String>,
        control: &OperationControl,
    ) -> OperationControlResult<Result<FlowchartModel>> {
        Ok(self
            .into_model_with_grid_coordinates(diagram_type, config, acc_title, acc_descr, control)?
            .map(|(model, _)| model))
    }

    /// Retains the final inline Grid coordinates for post-parse admission in Core.
    #[doc(hidden)]
    pub fn into_model_with_grid_coordinates(
        self,
        diagram_type: &str,
        config: &MermaidConfig,
        acc_title: Option<String>,
        acc_descr: Option<String>,
        control: &OperationControl,
    ) -> OperationControlResult<Result<(FlowchartModel, InlineGridCoordinates)>> {
        Ok(self
            .into_model_with_grid_coordinates_checked(
                diagram_type,
                config,
                acc_title,
                acc_descr,
                control,
            )?
            .map_err(|error| error.into_legacy(|message| message)))
    }

    /// Retains structured input capability failures for the canonical parser.
    #[doc(hidden)]
    pub fn into_model_with_grid_coordinates_checked(
        self,
        diagram_type: &str,
        config: &MermaidConfig,
        acc_title: Option<String>,
        acc_descr: Option<String>,
        control: &OperationControl,
    ) -> OperationControlResult<CheckedResult<(FlowchartModel, InlineGridCoordinates)>> {
        Ok(self
            .build_model(diagram_type, config, acc_title, acc_descr, false, control)?
            .map(|projection| (projection.model, projection.grid_coordinates)))
    }

    /// Consumes the same parsed statements and collects render-only context during replay.
    #[cfg(feature = "presentation")]
    #[doc(hidden)]
    pub fn into_model_with_render_context(
        self,
        diagram_type: &str,
        config: &MermaidConfig,
        acc_title: Option<String>,
        acc_descr: Option<String>,
        control: &OperationControl,
    ) -> OperationControlResult<Result<(FlowchartModel, FlowchartRenderContext)>> {
        Ok(self
            .into_model_with_render_context_and_grid_coordinates(
                diagram_type,
                config,
                acc_title,
                acc_descr,
                control,
            )?
            .map(|(model, render_context, _)| (model, render_context)))
    }

    /// Collects render context and inline Grid coordinates during the same replay.
    #[cfg(feature = "presentation")]
    #[doc(hidden)]
    pub fn into_model_with_render_context_and_grid_coordinates(
        self,
        diagram_type: &str,
        config: &MermaidConfig,
        acc_title: Option<String>,
        acc_descr: Option<String>,
        control: &OperationControl,
    ) -> OperationControlResult<
        Result<(
            FlowchartModel,
            FlowchartRenderContext,
            InlineGridCoordinates,
        )>,
    > {
        Ok(self
            .into_model_with_render_context_and_grid_coordinates_checked(
                diagram_type,
                config,
                acc_title,
                acc_descr,
                control,
            )?
            .map_err(|error| error.into_legacy(|message| message)))
    }

    /// Retains structured input capability failures for typed render-model consumers.
    #[cfg(feature = "presentation")]
    #[doc(hidden)]
    pub fn into_model_with_render_context_and_grid_coordinates_checked(
        self,
        diagram_type: &str,
        config: &MermaidConfig,
        acc_title: Option<String>,
        acc_descr: Option<String>,
        control: &OperationControl,
    ) -> OperationControlResult<
        CheckedResult<(
            FlowchartModel,
            FlowchartRenderContext,
            InlineGridCoordinates,
        )>,
    > {
        Ok(self
            .build_model(diagram_type, config, acc_title, acc_descr, true, control)?
            .map(|projection| {
                (
                    projection.model,
                    projection
                        .render_context
                        .expect("render context is collected for render-model consumers"),
                    projection.grid_coordinates,
                )
            }))
    }

    fn build_model(
        self,
        diagram_type: &str,
        config: &MermaidConfig,
        acc_title: Option<String>,
        acc_descr: Option<String>,
        collect_render_context: bool,
        control: &OperationControl,
    ) -> OperationControlResult<CheckedResult<FlowchartModelProjection>> {
        let source = match build_flowchart_source(
            &self,
            acc_title,
            acc_descr,
            config,
            collect_render_context,
            control,
        )? {
            Ok(source) => source,
            Err(error) => return Ok(Err(error)),
        };
        Ok(source
            .into_model_parts_controlled(diagram_type, config, collect_render_context, control)?
            .map_err(SourceParseFailure::Parse))
    }
}

fn build_flowchart_source<'ast, Text: AsRef<str> + 'ast>(
    ast: &'ast impl StatementReplay<Text>,
    acc_title: Option<String>,
    acc_descr: Option<String>,
    config: &MermaidConfig,
    collect_render_context: bool,
    control: &OperationControl,
) -> OperationControlResult<CheckedResult<FlowchartSemanticSource<'ast>>> {
    #[cfg(not(all(
        feature = "rich-html",
        feature = "links",
        feature = "css-styles",
        feature = "source-config"
    )))]
    if let Err(capability) = capabilities::validate_statements(ast, control)? {
        return Ok(Err(SourceParseFailure::UnsupportedCapability {
            capability,
        }));
    }
    let use_grid = config.get_str("layout") == Some("grid");
    let reject_yaml_anchors = ast.arena().compatibility_policy.is_mermaid_13()
        || config.get_str("securityLevel") == Some("stricter")
        || control.input_resource_policy().is_some_and(|policy| {
            policy.profile() == merman_model::resources::ResourceProfile::Constrained
        });
    let shape_data_documents =
        prepare_flowchart_shape_data(ast, use_grid, reject_yaml_anchors, control)?;
    #[cfg(all(
        feature = "source-config",
        not(all(feature = "rich-html", feature = "links"))
    ))]
    if let Err(capability) = capabilities::validate_shape_data(&shape_data_documents, control)? {
        return Ok(Err(SourceParseFailure::UnsupportedCapability {
            capability,
        }));
    }
    control.checkpoint()?;
    let inherit_dir = config
        .get_path(&["flowchart", "inheritDir"])
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let (keyword, direction, header_span) = ast.header();
    let mut builder = SubgraphBuilder::new(inherit_dir, direction.map(str::to_owned));
    builder.visit_statements(ast, control)?;

    let subgraph_ids: HashSet<String> = builder
        .subgraphs
        .iter()
        .map(|subgraph| subgraph.id.clone())
        .collect();

    let mut build = FlowchartBuildState::new(subgraph_ids);
    if let Err(error) = build.add_statements(ast, control)? {
        return Ok(Err(SourceParseFailure::Parse(error)));
    }
    let FlowchartBuildState {
        mut nodes,
        occurrence_slots,
        node_index,
        mut edges,
        shared_edge_labels,
        mut retained,
        first_edge_indices,
        ..
    } = build;

    let mut class_defs: IndexMap<String, Vec<String>> = IndexMap::new();
    let mut subgraph_vertex_styles = FlowchartSubgraphStyles::default();
    #[cfg(feature = "presentation")]
    let mut collapsed_subgraphs = collect_render_context.then(rustc_hash::FxHashSet::default);
    let mut vertex_calls = Vec::with_capacity(ast.arena().occurrences.len());
    let mut warning_facts = Vec::new();
    let mut grid_replay = use_grid.then(|| InlineGridReplay::new(collect_render_context));
    let tooltips = HashMap::<String, String>::new();
    #[cfg(feature = "links")]
    let mut tooltips = tooltips;
    let mut edge_defaults = EdgeDefaults {
        style: Vec::new(),
        interpolate: None,
    };

    // Preserve the checkpoint cadence of the former index-rebuild pass.
    for _ in (0..nodes.len()).step_by(128) {
        control.checkpoint()?;
    }
    #[cfg(feature = "links")]
    let security_level_loose = config.get_str("securityLevel") == Some("loose");
    {
        let mut semantic_ctx = FlowchartSemanticContext {
            nodes: &mut nodes,
            occurrence_slots: occurrence_slots.into_iter(),
            node_index,
            edges: &mut edges,
            first_edge_indices: &first_edge_indices,
            active_edge_count: 0,
            retained: &mut retained,
            subgraphs: &mut builder.subgraphs,
            subgraph_declaration_owners: &builder.declaration_owners,
            subgraph_vertex_styles: &mut subgraph_vertex_styles,
            #[cfg(feature = "presentation")]
            collapsed_subgraphs: collapsed_subgraphs.as_mut(),
            grid_replay: grid_replay.as_mut(),
            retain_manual_pins: ast.arena().compatibility_policy.is_mermaid_13() && !use_grid,
            vertex_calls: &mut vertex_calls,
            warning_facts: &mut warning_facts,
            class_defs: &mut class_defs,
            #[cfg(feature = "links")]
            tooltips: &mut tooltips,
            edge_defaults: &mut edge_defaults,
            #[cfg(feature = "links")]
            security_level_loose,
            #[cfg(feature = "links")]
            config,
            shape_data_documents: &shape_data_documents,
            control,
        };
        if let Err(error) = apply_semantic_statements(ast, &mut semantic_ctx)? {
            return Ok(Err(SourceParseFailure::Parse(error)));
        }
    }

    let grid_coordinates = match grid_replay {
        Some(replay) => replay.finish(
            |slot| {
                Ok((
                    nodes[slot].id.as_ref(),
                    collect_render_context.then_some(GridPlacementOwner::Vertex(slot)),
                ))
            },
            |slot| {
                let subgraph = &builder.subgraphs[slot];
                // The upstream Flowchart renderer omits metadata from collapsed groups.
                let collapsed = subgraph
                    .metadata
                    .as_ref()
                    .and_then(|metadata| metadata.get("view").and_then(Value::as_str))
                    == Some("collapsed");
                (
                    subgraph.id.as_str(),
                    (collect_render_context && !collapsed)
                        .then_some(GridPlacementOwner::Subgraph(slot)),
                )
            },
            control,
        )?,
        None => InlineGridCoordinates::default(),
    };
    let direction = direction.map(str::to_owned);
    warning_facts.extend(flowchart_warning_facts(&direction, header_span));
    if ast.arena().compatibility_policy.is_mermaid_13()
        && !use_grid
        && !shape_data_documents.is_empty()
    {
        for (index, node) in nodes.iter().enumerate() {
            if index.is_multiple_of(128) {
                control.checkpoint()?;
            }
            if let Some((_, span)) = node.pin {
                warning_facts.push(DiagramWarningFact::new(
                    "merman.semantic.flowchart.pin_ignored",
                    "Manual x/y coordinates are preserved in the model but ignored during automatic layout",
                ).with_span(span));
            }
        }
    }
    control.checkpoint()?;
    Ok(Ok(FlowchartSemanticSource {
        keyword: keyword.to_owned(),
        direction,
        acc_descr,
        acc_title,
        class_defs,
        tooltips,
        edge_defaults,
        vertex_calls,
        nodes,
        edges,
        shared_edge_labels,
        retained,
        subgraphs: builder.subgraphs,
        subgraph_declaration_owners: builder.declaration_owners,
        dropped_subgraph_members: builder.dropped_subgraph_members,
        subgraph_vertex_styles,
        #[cfg(feature = "presentation")]
        collapsed_subgraphs,
        grid_coordinates,
        warning_facts,
    }))
}

fn flowchart_warning_facts(
    direction: &Option<String>,
    header_span: SourceSpan,
) -> Vec<DiagramWarningFact> {
    if direction.is_some() {
        return Vec::new();
    }

    vec![
        DiagramWarningFact::new(
            FLOWCHART_EXPLICIT_DIRECTION_WARNING_RULE_ID,
            "flowchart headers should declare an explicit direction such as `TB`, `TD`, `BT`, `LR`, or `RL`",
        )
        .with_span(header_span)
        .with_fix_span(SourceSpan::new(header_span.end, header_span.end)),
    ]
}

struct FlowchartModelProjection {
    model: FlowchartModel,
    grid_coordinates: InlineGridCoordinates,
    #[cfg(feature = "presentation")]
    render_context: Option<FlowchartRenderContext>,
}

impl FlowchartSemanticSource<'_> {
    fn into_model_parts_controlled(
        self,
        diagram_type: &str,
        config: &MermaidConfig,
        _collect_render_context: bool,
        control: &OperationControl,
    ) -> OperationControlResult<Result<FlowchartModelProjection>> {
        control.checkpoint()?;
        let FlowchartSemanticSource {
            acc_descr,
            acc_title,
            class_defs,
            edge_defaults,
            vertex_calls,
            mut nodes,
            edges,
            shared_edge_labels,
            mut retained,
            subgraphs,
            subgraph_declaration_owners: _,
            dropped_subgraph_members,
            subgraph_vertex_styles,
            #[cfg(feature = "presentation")]
            collapsed_subgraphs,
            grid_coordinates,
            warning_facts,
            tooltips,
            keyword,
            direction,
        } = self;

        if diagram_type == "flowchart-elk" {
            append_missing_subgraph_nodes(&mut nodes, &subgraphs, control)?;
        }

        let mut render_nodes = Vec::with_capacity(nodes.len());
        let mut label_sources = FlowchartRenderLabelSources::default();
        let preserve_svg_text = matches!(
            diagram_type,
            "flowchart" | "flowchart-v2" | "flowchart-elk" | "swimlane"
        );
        for (index, node) in nodes.into_iter().enumerate() {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            if let Some((pin, _)) = node.pin {
                label_sources.insert_node_pin(node.id.to_string(), pin);
            }
            let node =
                flow_node_to_model(node, config, preserve_svg_text, &mut label_sources, control)?;
            render_nodes.push(node);
        }
        let mut render_edges = Vec::with_capacity(edges.len());
        let mut shared_edge_labels = shared_edge_labels.into_iter().peekable();
        let mut shared_end = 0;
        let mut projection = EdgeLabelProjection::default();
        let mut copy_budget = LABEL_COPY_CHECKPOINT_BYTES;
        for (index, edge) in edges.into_iter().enumerate() {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            if index >= shared_end {
                let mut copies = 1;
                if shared_edge_labels
                    .peek()
                    .is_some_and(|&(start, _)| start == index)
                {
                    copies = shared_edge_labels.next().map_or(1, |(_, count)| count);
                }
                shared_end = index + copies;
                projection = EdgeLabelProjection::default();
                if let Some(label) = edge.label {
                    let raw = &label.text;
                    projection =
                        project_edge_label(raw, &label.kind, config, preserve_svg_text, control)?;
                    if let Err(error) =
                        retained.charge(copies, projection.bytes().saturating_sub(raw.len()), 0)
                    {
                        return Ok(Err(error.to_owned()));
                    }
                }
            }
            let label = if index + 1 == shared_end {
                std::mem::take(&mut projection)
            } else {
                projection.copy_controlled(&mut copy_budget, control)?
            };
            render_edges.push(flow_edge_to_model(edge, label, index, &mut label_sources));
        }
        let mut render_subgraphs = Vec::with_capacity(subgraphs.len());
        for (index, subgraph) in subgraphs.into_iter().enumerate() {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            let subgraph = flow_subgraph_to_model(
                subgraph,
                config,
                index,
                preserve_svg_text,
                &mut label_sources,
                control,
            )?;
            render_subgraphs.push(subgraph);
        }
        let mut render_tooltips = rustc_hash::FxHashMap::default();
        render_tooltips.reserve(tooltips.len());
        for (index, (id, tooltip)) in tooltips.into_iter().enumerate() {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            render_tooltips.insert(id, tooltip);
        }

        let mut render_vertex_calls = Vec::with_capacity(vertex_calls.len());
        for (index, slot) in vertex_calls.into_iter().enumerate() {
            if index.is_multiple_of(128) {
                control.checkpoint()?;
            }
            render_vertex_calls.push(render_nodes[slot].id.clone());
        }
        control.checkpoint()?;
        let model = FlowchartModel {
            keyword,
            acc_descr,
            acc_title,
            class_defs,
            direction: direction.or_else(|| Some("TB".to_string())),
            edge_defaults: Some(FlowEdgeDefaults {
                style: edge_defaults.style,
                interpolate: edge_defaults.interpolate,
            }),
            vertex_calls: render_vertex_calls,
            nodes: render_nodes,
            edges: render_edges,
            subgraphs: render_subgraphs,
            label_sources,
            dropped_subgraph_members,
            subgraph_vertex_styles,
            tooltips: render_tooltips,
            warning_facts,
        };
        #[cfg(feature = "presentation")]
        let render_context = if _collect_render_context {
            Some(FlowchartRenderContext::new(
                model.label_sources.clone(),
                model.subgraph_vertex_styles.clone(),
                collapsed_subgraphs
                    .expect("collapsed subgraphs are collected for render consumers"),
                &model.subgraphs,
            ))
        } else {
            None
        };
        Ok(Ok(FlowchartModelProjection {
            model,
            grid_coordinates,
            #[cfg(feature = "presentation")]
            render_context,
        }))
    }
}

fn append_missing_subgraph_nodes(
    nodes: &mut Vec<Node<'_>>,
    subgraphs: &[FlowSubGraph],
    control: &OperationControl,
) -> OperationControlResult<()> {
    let mut existing_ids = HashSet::with_capacity(nodes.len());
    for (index, node) in nodes.iter().enumerate() {
        if index % 128 == 0 {
            control.checkpoint()?;
        }
        existing_ids.insert(node.id.as_ref());
    }
    let mut anchors = Vec::new();
    for (index, subgraph) in subgraphs.iter().enumerate() {
        if index % 128 == 0 {
            control.checkpoint()?;
        }
        if existing_ids.insert(subgraph.id.as_str()) {
            anchors.push(Node::new(
                Cow::Owned(subgraph.id.clone()),
                FlowNodeProvenance::SubgraphAnchor,
            ));
        }
    }
    nodes.extend(anchors);
    control.checkpoint()
}

fn flow_node_to_model(
    n: Node<'_>,
    config: &MermaidConfig,
    preserve_svg_text: bool,
    label_sources: &mut FlowchartRenderLabelSources,
    control: &OperationControl,
) -> OperationControlResult<FlowNode> {
    let layout_shape = layout_shape_for_node(&n).to_owned();
    let projection = project_node_label(&n, config, preserve_svg_text, control)?;
    if let Some(source) = projection.render_source {
        label_sources.insert_node(n.id.to_string(), source);
    }
    if let Some(source) = projection.svg_source {
        label_sources.insert_svg_text(FlowchartLabelSourceOwner::Node(&n.id), source);
    }
    Ok(FlowNode {
        id: n.id.into_owned(),
        provenance: n.provenance,
        label: projection.label,
        label_type: Some(n.label_type.as_str().to_string()),
        layout_shape: Some(layout_shape),
        shape: n.shape.map(Cow::into_owned),
        icon: n.icon,
        form: n.form,
        pos: n.pos,
        img: n.img,
        constraint: n.constraint,
        asset_width: n.asset_width,
        asset_height: n.asset_height,
        classes: n.classes,
        styles: n.styles,
        link: n.link,
        link_target: n.link_target,
        have_callback: n.have_callback,
    })
}

fn project_node_label(
    n: &Node<'_>,
    config: &MermaidConfig,
    preserve_svg_text: bool,
    control: &OperationControl,
) -> OperationControlResult<EdgeLabelProjection> {
    let label = sanitized_node_label(n, config, control)?;
    let label_raw = n.label.as_deref().unwrap_or(&n.id);
    let render_source = render_label_source_needs_provenance(label_raw)
        .then(|| sanitized_node_render_label_source(n, config, control))
        .transpose()?
        .filter(|source| *source != label);
    let svg_source = if preserve_svg_text && n.label_type != TitleKind::Markdown {
        flowchart_svg_text_source(
            strip_label_quotes(label_raw),
            render_source.as_deref().unwrap_or(&label),
        )
    } else {
        None
    };
    Ok(EdgeLabelProjection {
        label: Some(label),
        render_source,
        svg_source,
    })
}

const LABEL_COPY_CHECKPOINT_BYTES: usize = 64 * 1024;

#[derive(Default)]
struct EdgeLabelProjection {
    label: Option<String>,
    render_source: Option<String>,
    svg_source: Option<String>,
}

impl EdgeLabelProjection {
    fn bytes(&self) -> usize {
        [&self.label, &self.render_source, &self.svg_source]
            .into_iter()
            .flatten()
            .map(String::len)
            .sum()
    }

    fn copy_controlled(
        &self,
        copy_budget: &mut usize,
        control: &OperationControl,
    ) -> OperationControlResult<Self> {
        let mut copy = |text: &Option<String>| {
            text.as_deref()
                .map(|text| copy_label_text(text, copy_budget, control))
                .transpose()
        };
        Ok(Self {
            label: copy(&self.label)?,
            render_source: copy(&self.render_source)?,
            svg_source: copy(&self.svg_source)?,
        })
    }
}

fn copy_label_text(
    mut text: &str,
    copy_budget: &mut usize,
    control: &OperationControl,
) -> OperationControlResult<String> {
    if text.len() <= *copy_budget {
        *copy_budget -= text.len();
        return Ok(text.to_owned());
    }
    let mut output = String::with_capacity(text.len());
    while !text.is_empty() {
        let end = text.floor_char_boundary(*copy_budget);
        if end == 0 {
            control.checkpoint()?;
            *copy_budget = LABEL_COPY_CHECKPOINT_BYTES;
        } else {
            let (chunk, rest) = text.split_at(end);
            output.push_str(chunk);
            *copy_budget -= end;
            text = rest;
        }
    }
    Ok(output)
}

fn project_edge_label(
    raw: &str,
    kind: &TitleKind,
    config: &MermaidConfig,
    preserve_svg_text: bool,
    control: &OperationControl,
) -> OperationControlResult<EdgeLabelProjection> {
    let label = sanitized_label(raw, config, control)?;
    let render_source = render_label_source_needs_provenance(raw)
        .then(|| sanitized_render_label_source(raw, config, control))
        .transpose()?
        .filter(|source| *source != label);
    let svg_source = if preserve_svg_text && *kind != TitleKind::Markdown {
        flowchart_svg_text_source(raw, render_source.as_deref().unwrap_or(&label))
    } else {
        None
    };
    Ok(EdgeLabelProjection {
        label: Some(label),
        render_source,
        svg_source,
    })
}

fn flow_edge_to_model(
    edge: Edge<'_>,
    projection: EdgeLabelProjection,
    semantic_index: usize,
    label_sources: &mut FlowchartRenderLabelSources,
) -> FlowEdge {
    if let Some(source) = projection.render_source {
        label_sources.insert_edge(semantic_index, source);
    }
    if let Some(source) = projection.svg_source {
        label_sources.insert_svg_text(FlowchartLabelSourceOwner::Edge(semantic_index), source);
    }
    let edge_type = link::compatibility_edge_type(&edge.link).to_owned();
    let stroke = link::compatibility_stroke(&edge.link).to_owned();

    FlowEdge {
        id: edge.id.into_string(),
        from: edge.from.to_owned(),
        to: edge.to.to_owned(),
        label: projection.label,
        label_type: Some(
            edge.label
                .map_or("text", |label| label.kind.as_str())
                .to_owned(),
        ),
        edge_type: Some(edge_type),
        arrow: edge.link.end.to_owned(),
        start_marker: edge.link.start_marker,
        end_marker: edge.link.end_marker,
        is_user_defined_id: matches!(edge.id, EdgeName::Authored(_)),
        stroke: Some(stroke),
        stroke_kind: edge.link.stroke_kind,
        visibility: edge.link.visibility,
        length: edge.link.length,
        style: edge.style,
        classes: edge.classes,
        interpolate: edge.interpolate,
        animate: edge.animate,
        animation: edge.animation,
        step: edge.step,
    }
}

fn layout_shape_for_node<'node>(n: &'node Node<'_>) -> &'node str {
    // Mirrors Mermaid FlowDB `getTypeFromVertex` logic at the pinned Mermaid baseline.
    if n.img.is_some() {
        return "imageSquare";
    }
    if n.icon.is_some() {
        match n.form.as_deref() {
            Some("circle") => return "iconCircle",
            Some("square") => return "iconSquare",
            Some("rounded") => return "iconRounded",
            _ => return "icon",
        }
    }
    match n.shape.as_deref() {
        Some("square") | None => "squareRect",
        Some("round") => "roundedRect",
        Some(other) => other,
    }
}

fn sanitized_node_label(
    n: &Node<'_>,
    config: &MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<String> {
    let label_raw = n.label.as_ref().unwrap_or(&n.id);
    let mut label = sanitized_label(label_raw, config, control)?;
    if label.len() >= 2 && label.starts_with('\"') && label.ends_with('\"') {
        label = label[1..label.len() - 1].to_string();
    }
    Ok(label)
}

fn sanitized_node_render_label_source(
    n: &Node<'_>,
    config: &MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<String> {
    let label_raw = n.label.as_ref().unwrap_or(&n.id);
    let mut label = sanitized_render_label_source(label_raw, config, control)?;
    if label.len() >= 2 && label.starts_with('"') && label.ends_with('"') {
        label = label[1..label.len() - 1].to_string();
    }
    Ok(label)
}

fn strip_label_quotes(text: &str) -> &str {
    text.strip_prefix('"')
        .and_then(|body| body.strip_suffix('"'))
        .unwrap_or(text)
}

fn sanitized_label(
    raw: &str,
    config: &MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<String> {
    #[cfg(feature = "rich-html")]
    {
        let decoded = decode_mermaid_hash_entities(raw);
        sanitize_text_controlled(&decoded, config, control)
    }
    #[cfg(not(feature = "rich-html"))]
    {
        // Tokenize authored breaks before decoding entities. An escaped spelling of a tag
        // remains text even if decoding produces angle brackets.
        control.checkpoint()?;
        let label = flowchart_svg_text_source(raw, raw).unwrap_or_else(|| raw.to_owned());
        let _ = config;
        control.checkpoint()?;
        Ok(label)
    }
}

fn sanitized_render_label_source(
    raw: &str,
    config: &MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<String> {
    #[cfg(feature = "rich-html")]
    {
        let flow_db_label = sanitize_text_controlled(raw, config, control)?;
        let decoded = merman_model::text::restore_mermaid_entity_spelling(&flow_db_label);
        sanitize_text_as_html_fragment_controlled(decoded.as_ref(), config, control)
    }
    #[cfg(not(feature = "rich-html"))]
    sanitized_label(raw, config, control)
}

fn render_label_source_needs_provenance(raw: &str) -> bool {
    raw.contains(['&', '#', 'ﬂ', '¶', '<', '>'])
}

#[cfg(feature = "rich-html")]
fn decode_mermaid_hash_entities(input: &str) -> std::borrow::Cow<'_, str> {
    // Mermaid runs `encodeEntities(...)` before parsing and later decodes with browser
    // `entityDecode(...)`. In our headless pipeline we decode into Unicode during parsing so
    // layout + SVG output match upstream.
    merman_model::text::decode_mermaid_entities_to_unicode(input)
}

fn flow_subgraph_to_model(
    sg: FlowSubGraph,
    config: &MermaidConfig,
    declaration_ordinal: usize,
    preserve_svg_text: bool,
    label_sources: &mut FlowchartRenderLabelSources,
    control: &OperationControl,
) -> OperationControlResult<FlowSubgraph> {
    let projection = project_subgraph_label(&sg, config, preserve_svg_text, control)?;
    if let Some(source) = projection.render_source {
        label_sources.insert_subgraph(sg.id.clone(), declaration_ordinal, Some(source));
    }
    if let Some(source) = projection.svg_source {
        label_sources.insert_svg_text(
            FlowchartLabelSourceOwner::Subgraph(declaration_ordinal, &sg.id),
            source,
        );
    }
    Ok(FlowSubgraph {
        id: sg.id,
        nodes: sg.nodes,
        title: projection.label.expect("subgraphs always have a title"),
        classes: sg.classes,
        styles: sg.styles,
        dir: sg.dir,
        has_explicit_dir: sg.has_explicit_dir,
        label_type: Some(sg.label_type),
        metadata: sg.metadata,
    })
}

fn project_subgraph_label(
    sg: &FlowSubGraph,
    config: &MermaidConfig,
    preserve_svg_text: bool,
    control: &OperationControl,
) -> OperationControlResult<EdgeLabelProjection> {
    #[cfg(feature = "rich-html")]
    let title = {
        let sanitized_title = sanitize_text_controlled(&sg.title, config, control)?;
        decode_mermaid_hash_entities(&sanitized_title).into_owned()
    };
    #[cfg(not(feature = "rich-html"))]
    let title = sanitized_label(&sg.title, config, control)?;
    let render_source = render_label_source_needs_provenance(&sg.title)
        .then(|| sanitized_render_label_source(&sg.title, config, control))
        .transpose()?
        .filter(|source| *source != title);
    let svg_source = if preserve_svg_text && sg.label_type != "markdown" {
        flowchart_svg_text_source(&sg.title, render_source.as_deref().unwrap_or(&title))
    } else {
        None
    };
    Ok(EdgeLabelProjection {
        label: Some(title),
        render_source,
        svg_source,
    })
}

#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-swimlane")))]
mod tests;

#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-swimlane")))]
#[test]
fn semantic_label_projection_can_cancel_inside_a_single_label() {
    use merman_model::{CancelReason, OperationCancelled, OperationPhase};

    let config = MermaidConfig::from_value(serde_json::json!({"securityLevel": "loose"}));
    let ast = tests::parse_ast("flowchart TD\nA[\"<b>Readable label</b>\"]\n");
    let source = build_flowchart_source(&ast, None, None, &config, false, &OperationControl::new())
        .unwrap()
        .unwrap();
    let control = OperationControl::new().for_phase(OperationPhase::Semantic);
    // Without the label's checkpoints, the entry, node batch, and exit all succeed.
    control.cancel_after_checkpoints(3);
    assert!(matches!(
        source.into_model_parts_controlled("flowchart-v2", &config, false, &control),
        Err(OperationCancelled {
            phase: OperationPhase::Semantic,
            reason: CancelReason::Requested,
        })
    ));
}
