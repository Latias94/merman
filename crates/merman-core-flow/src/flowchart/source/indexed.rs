use super::{
    EdgeLabelProjection, EdgeName, FlowchartSemanticSource, Node, TitleKind,
    append_missing_subgraph_nodes, build_flowchart_source, layout_shape_for_node, link,
    project_edge_label, project_node_label, project_subgraph_label,
    render_label_source_needs_provenance, strip_label_quotes,
};
use crate::flowchart::parser::parse_into;
use crate::flowchart::statement_sink::RenderSink;
use crate::flowchart::{FlowchartSyntaxDiagnostic, Lexer};
use crate::grid::InlineGridCoordinates;
#[cfg(not(feature = "rich-html"))]
use merman_markup::plain::borrow_unchanged_sanitized_text;
#[cfg(feature = "rich-html")]
use merman_markup::sanitize::borrow_unchanged_sanitized_text;
use merman_model::config::CompatibilityPolicy;
use merman_model::families::flowchart::{
    EdgeId, FlowLabelKind, IndexedFlowDroppedSubgraphMember, IndexedFlowEdge,
    IndexedFlowEdgeDefaults, IndexedFlowEdgeName, IndexedFlowLabelSources, IndexedFlowNode,
    IndexedFlowNodeLink, IndexedFlowSubgraph, IndexedFlowSubgraphVertexStyle,
    IndexedFlowWarningFact, IndexedFlowchart, NodeId, SubgraphId, TextArena, TextRef,
};
use merman_model::source::SourceParseFailure;
use merman_model::{OperationControl, OperationControlResult, SourceSpan, config::MermaidConfig};
use rustc_hash::FxHashMap;
use std::collections::HashMap;
use std::sync::Arc;

#[doc(hidden)]
#[derive(Debug)]
pub enum IndexedFlowchartParseError {
    Syntax(FlowchartSyntaxDiagnostic),
    Semantic(String),
}

/// Parses through the render statement sink and projects numeric graph slots directly.
#[doc(hidden)]
pub fn parse_indexed_flowchart(
    source: Arc<str>,
    diagram_type: &str,
    config: &MermaidConfig,
    max_edges: usize,
    control: &OperationControl,
) -> OperationControlResult<
    Result<(IndexedFlowchart, InlineGridCoordinates), IndexedFlowchartParseError>,
> {
    Ok(
        parse_indexed_flowchart_checked(source, diagram_type, config, max_edges, control)?
            .map_err(|error| error.into_legacy(IndexedFlowchartParseError::Semantic)),
    )
}

/// Parses the same indexed model, retaining structured capability failures.
#[doc(hidden)]
pub fn parse_indexed_flowchart_checked(
    source: Arc<str>,
    diagram_type: &str,
    config: &MermaidConfig,
    max_edges: usize,
    control: &OperationControl,
) -> OperationControlResult<
    Result<
        (IndexedFlowchart, InlineGridCoordinates),
        SourceParseFailure<IndexedFlowchartParseError>,
    >,
> {
    parse_indexed_flowchart_with_policy_checked(
        source,
        diagram_type,
        config,
        max_edges,
        CompatibilityPolicy::Mermaid12,
        control,
    )
}

/// Parses an indexed model under the selected syntax and inline YAML contract.
#[doc(hidden)]
pub fn parse_indexed_flowchart_with_policy_checked(
    source: Arc<str>,
    diagram_type: &str,
    config: &MermaidConfig,
    max_edges: usize,
    policy: CompatibilityPolicy,
    control: &OperationControl,
) -> OperationControlResult<
    Result<
        (IndexedFlowchart, InlineGridCoordinates),
        SourceParseFailure<IndexedFlowchartParseError>,
    >,
> {
    control.checkpoint()?;
    let mut lexer = Lexer::new(&source).with_control(control);
    let statements = match parse_into::<_, _, RenderSink<_>>(
        lexer.scanned_events(),
        control,
        max_edges,
        source.len(),
        policy,
    )? {
        Ok(statements) => statements,
        Err(error) => {
            return Ok(Err(SourceParseFailure::Parse(
                IndexedFlowchartParseError::Syntax(error),
            )));
        }
    };
    let accessibility = lexer.into_accessibility().value_spans();
    let semantic = match build_flowchart_source(&statements, None, None, config, true, control)? {
        Ok(semantic) => semantic,
        Err(error) => return Ok(Err(error.map_parse(IndexedFlowchartParseError::Semantic))),
    };
    Ok(semantic
        .into_indexed(
            Arc::clone(&source),
            diagram_type,
            config,
            accessibility,
            control,
        )?
        .map_err(SourceParseFailure::Parse))
}

const INDEX_CAPACITY_ERROR: &str = "Flowchart exceeds the indexed graph address range";

#[cfg(all(test, feature = "diagram-flowchart"))]
#[test]
fn indexed_labels_and_shadowed_occurrences_match_owned_replay() {
    let config = MermaidConfig::empty_object();
    let control = OperationControl::new();
    for source in [
        "flowchart TD\nA[ plain ] --> B(\"round\")\nA[\"joined \"tail] --> B[updated]",
        "flowchart TD\nL_A_B_C_0[before]\nA_B --> C\nA --> B_C\nL_A_B_C_0[after] --> D",
        "flowchart TD\nA[first] e@--> B\ne[shadowed] --> A[second]\nA e@--> B",
    ] {
        let expected = super::tests::parse_ast(source)
            .into_model("flowchart-v2", &config, None, None, &control)
            .unwrap()
            .unwrap();
        let (indexed, _) =
            parse_indexed_flowchart(source.into(), "flowchart-v2", &config, 500, &control)
                .unwrap()
                .unwrap();
        assert_eq!(
            serde_json::to_value(indexed.to_flowchart_model()).unwrap(),
            serde_json::to_value(expected).unwrap(),
            "{source}"
        );
    }
}

fn ordinal(index: usize) -> u32 {
    u32::try_from(index).expect("indexed projection admitted the ordinal domain")
}

fn can_index(count: usize) -> bool {
    u32::try_from(count).is_ok()
}

impl FlowchartSemanticSource<'_> {
    fn into_indexed(
        self,
        source: Arc<str>,
        diagram_type: &str,
        config: &MermaidConfig,
        (title, description): (Option<SourceSpan>, Option<SourceSpan>),
        control: &OperationControl,
    ) -> OperationControlResult<
        Result<(IndexedFlowchart, InlineGridCoordinates), IndexedFlowchartParseError>,
    > {
        control.checkpoint()?;
        let Self {
            keyword,
            direction,
            class_defs,
            edge_defaults,
            vertex_calls,
            mut nodes,
            edges,
            shared_edge_labels,
            mut retained,
            subgraphs,
            subgraph_declaration_owners,
            dropped_subgraph_members,
            subgraph_vertex_styles,
            tooltips,
            warning_facts,
            grid_coordinates,
            ..
        } = self;
        if diagram_type == "flowchart-elk" {
            append_missing_subgraph_nodes(&mut nodes, &subgraphs, control)?;
        }
        if !can_index(nodes.len().saturating_add(edges.len().saturating_mul(2)))
            || !can_index(vertex_calls.len())
            || !can_index(subgraphs.len())
            || !can_index(source.len())
        {
            return Ok(Err(IndexedFlowchartParseError::Semantic(
                INDEX_CAPACITY_ERROR.into(),
            )));
        }

        let mut arena = TextArena::new(Arc::clone(&source));
        let keyword = arena.push(&keyword);
        let mut graph = IndexedFlowchart::new(arena, keyword);
        let mut text = IndexedText {
            source: &source,
            arena: &mut graph.text,
            static_refs: FxHashMap::default(),
            recent_static_ref: None,
            control,
        };
        graph.direction = Some(text.capture(direction.as_deref().unwrap_or("TB")));
        graph.acc_title = title.map(|span| text.capture(&source[span.start..span.end]));
        graph.acc_descr = description.map(|span| text.capture(&source[span.start..span.end]));
        for (index, fact) in warning_facts.into_iter().enumerate() {
            checkpoint(control, index)?;
            graph.warning_facts.push(IndexedFlowWarningFact {
                rule_id: text.capture(&fact.rule_id),
                message: text.capture(&fact.message),
                span: fact.span,
                fix_span: fact.fix_span,
            });
        }
        graph.edge_defaults = Some(IndexedFlowEdgeDefaults {
            interpolate: text.optional(edge_defaults.interpolate.as_deref()),
            style: text.list(&edge_defaults.style)?,
        });
        for (index, (name, styles)) in class_defs.into_iter().enumerate() {
            checkpoint(control, index)?;
            graph
                .class_defs
                .push((text.capture(&name), text.list(&styles)?));
        }

        let preserve_svg_text = matches!(
            diagram_type,
            "flowchart" | "flowchart-v2" | "flowchart-elk" | "swimlane"
        );
        let node_count = nodes.len();
        let mut endpoint_nodes = HashMap::new();
        if edges.iter().any(|edge| edge.endpoint_nodes.contains(&None)) {
            for (index, node) in nodes.iter().enumerate() {
                checkpoint(control, index)?;
                endpoint_nodes.insert(node.id.as_ref(), NodeId(ordinal(index)));
            }
        }
        graph.nodes.reserve(nodes.len());
        for (index, node) in nodes.iter().enumerate() {
            checkpoint(control, index)?;
            graph
                .nodes
                .push(text.node(node, config, preserve_svg_text)?);
        }
        graph.vertex_calls.reserve(vertex_calls.len());
        for (index, slot) in vertex_calls.into_iter().enumerate() {
            checkpoint(control, index)?;
            let first_dom = &mut graph.nodes[slot].first_dom_ordinal;
            if *first_dom == u32::MAX {
                *first_dom = ordinal(index);
            }
            graph.vertex_calls.push(NodeId(ordinal(slot)));
        }

        let mut shared = shared_edge_labels.into_iter().peekable();
        let mut shared_end = 0;
        let mut label = None;
        let mut label_sources = IndexedFlowLabelSources::default();
        graph.edges.reserve(edges.len());
        for (index, edge) in edges.into_iter().enumerate() {
            checkpoint(control, index)?;
            if index >= shared_end {
                let copies = if shared.peek().is_some_and(|&(start, _)| start == index) {
                    shared.next().expect("peeked shared label").1
                } else {
                    1
                };
                shared_end = index + copies;
                (label, label_sources) = (None, IndexedFlowLabelSources::default());
                if let Some(raw) = &edge.label {
                    let authored = authored_text(text.source, &raw.text, raw.selection);
                    if let Some(plain) = unchanged_label(authored, config) {
                        label = Some(text.capture(plain));
                    } else {
                        let projection = project_edge_label(
                            &raw.text,
                            &raw.kind,
                            config,
                            preserve_svg_text,
                            control,
                        )?;
                        if let Err(error) = retained.charge(
                            copies,
                            projection.bytes().saturating_sub(raw.text.len()),
                            0,
                        ) {
                            return Ok(Err(IndexedFlowchartParseError::Semantic(error.into())));
                        }
                        (label, label_sources) = text.label(projection, authored);
                    }
                }
            }
            let mut endpoint = |slot: Option<usize>, spelling| {
                slot.map_or_else(
                    || {
                        *endpoint_nodes.entry(spelling).or_insert_with(|| {
                            let slot = NodeId(ordinal(node_count + graph.dangling_endpoints.len()));
                            graph.dangling_endpoints.push(text.capture(spelling));
                            slot
                        })
                    },
                    |slot| NodeId(ordinal(slot)),
                )
            };
            let from = endpoint(edge.endpoint_nodes[0], edge.from);
            let to = endpoint(edge.endpoint_nodes[1], edge.to);
            graph.edges.push(IndexedFlowEdge {
                id: match edge.id {
                    EdgeName::Authored(name) => IndexedFlowEdgeName::Authored(text.capture(name)),
                    EdgeName::Generated { counter, .. } => {
                        IndexedFlowEdgeName::Generated(ordinal(counter))
                    }
                },
                from,
                to,
                label,
                label_type: Some(
                    edge.label
                        .map_or(FlowLabelKind::Text, |raw| flow_kind(&raw.kind)),
                ),
                label_sources,
                edge_type: Some(text.static_text(link::compatibility_edge_type(&edge.link))),
                arrow: text.capture(edge.link.end),
                start_marker: edge.link.start_marker,
                end_marker: edge.link.end_marker,
                stroke_kind: edge.link.stroke_kind,
                visibility: edge.link.visibility,
                interpolate: text.optional(edge.interpolate.as_deref()),
                classes: text.list(&edge.classes)?,
                style: text.list(&edge.style)?,
                animate: edge.animate,
                animation: text.optional(edge.animation.as_deref()),
                step: edge.step,
                length: edge.link.length,
                semantic_edge_ordinal: EdgeId(ordinal(index)),
                first_dom_ordinal: ordinal(edge.first_id_ordinal),
            });
        }
        for (index, subgraph) in subgraphs.into_iter().enumerate() {
            checkpoint(control, index)?;
            let (label, label_sources) =
                if let Some(plain) = unchanged_label(&subgraph.title, config) {
                    (
                        Some(text.capture(plain)),
                        IndexedFlowLabelSources::default(),
                    )
                } else {
                    let projection =
                        project_subgraph_label(&subgraph, config, preserve_svg_text, control)?;
                    text.label(projection, &subgraph.title)
                };
            graph.subgraphs.push(IndexedFlowSubgraph {
                declaration_ordinal: SubgraphId(ordinal(index)),
                id: text.capture(&subgraph.id),
                title: label.expect("subgraphs always have a title"),
                dir: text.optional(subgraph.dir.as_deref()),
                has_explicit_dir: subgraph.has_explicit_dir,
                label_type: Some(match subgraph.label_type.as_str() {
                    "markdown" => FlowLabelKind::Markdown,
                    "string" => FlowLabelKind::String,
                    _ => FlowLabelKind::Text,
                }),
                label_sources,
                classes: text.list(&subgraph.classes)?,
                styles: text.list(&subgraph.styles)?,
                nodes: text.list(&subgraph.nodes)?,
                metadata: subgraph.metadata,
            });
        }
        for (index, owner) in subgraph_declaration_owners.into_iter().enumerate() {
            checkpoint(control, index)?;
            graph
                .subgraph_declaration_owners
                .push(SubgraphId(ordinal(owner)));
        }
        for (index, (_, owner, css)) in subgraph_vertex_styles.iter().enumerate() {
            checkpoint(control, index)?;
            graph.subgraph_vertex_styles.push((
                SubgraphId(ordinal(owner)),
                IndexedFlowSubgraphVertexStyle {
                    classes: text.list(&css.classes)?,
                    styles: text.list(&css.styles)?,
                },
            ));
        }
        for (index, dropped) in dropped_subgraph_members.into_iter().enumerate() {
            checkpoint(control, index)?;
            graph
                .dropped_subgraph_members
                .push(IndexedFlowDroppedSubgraphMember {
                    node: text.capture(&dropped.node),
                    kept_by: text.capture(&dropped.kept_by),
                    dropped_from: text.capture(&dropped.dropped_from),
                });
        }
        for (index, (id, tooltip)) in tooltips.into_iter().enumerate() {
            checkpoint(control, index)?;
            graph
                .tooltips
                .push((text.capture(&id), text.capture(&tooltip)));
        }
        control.checkpoint()?;
        Ok(Ok((graph, grid_coordinates)))
    }
}

fn checkpoint(control: &OperationControl, index: usize) -> OperationControlResult<()> {
    if index.is_multiple_of(128) {
        control.checkpoint()?;
    }
    Ok(())
}

fn flow_kind(kind: &TitleKind) -> FlowLabelKind {
    match kind {
        TitleKind::Text => FlowLabelKind::Text,
        TitleKind::String => FlowLabelKind::String,
        TitleKind::Markdown => FlowLabelKind::Markdown,
    }
}

fn authored_text<'text>(
    source: &'text str,
    text: &'text str,
    span: Option<SourceSpan>,
) -> &'text str {
    span.and_then(|span| source.get(span.start..span.end))
        .filter(|slice| *slice == text)
        .unwrap_or(text)
}

fn unchanged_label<'text>(raw: &'text str, config: &MermaidConfig) -> Option<&'text str> {
    if raw.len() > super::LABEL_COPY_CHECKPOINT_BYTES || render_label_source_needs_provenance(raw) {
        return None;
    }
    borrow_unchanged_sanitized_text(raw, config)
}

struct IndexedText<'a> {
    source: &'a str,
    arena: &'a mut TextArena,
    static_refs: FxHashMap<&'static str, TextRef>,
    recent_static_ref: Option<(&'static str, TextRef)>,
    control: &'a OperationControl,
}

impl IndexedText<'_> {
    fn capture(&mut self, text: &str) -> TextRef {
        self.arena.capture(self.source, text)
    }

    fn static_text(&mut self, text: &'static str) -> TextRef {
        if let Some((previous, reference)) = self.recent_static_ref
            && previous == text
        {
            return reference;
        }
        let reference = *self
            .static_refs
            .entry(text)
            .or_insert_with(|| self.arena.push(text));
        self.recent_static_ref = Some((text, reference));
        reference
    }

    fn optional(&mut self, text: Option<&str>) -> Option<TextRef> {
        text.map(|text| self.capture(text))
    }

    fn list(&mut self, text: &[String]) -> OperationControlResult<Vec<TextRef>> {
        text.iter()
            .enumerate()
            .map(|(index, text)| {
                checkpoint(self.control, index)?;
                Ok(self.capture(text))
            })
            .collect()
    }

    fn label(
        &mut self,
        projection: EdgeLabelProjection,
        candidate: &str,
    ) -> (Option<TextRef>, IndexedFlowLabelSources) {
        let label = projection
            .label
            .as_deref()
            .map(|label| self.capture(if label == candidate { candidate } else { label }));
        let sources = IndexedFlowLabelSources {
            render: self.optional(projection.render_source.as_deref()),
            svg: self.optional(projection.svg_source.as_deref()),
        };
        (label, sources)
    }

    fn node(
        &mut self,
        node: &Node<'_>,
        config: &MermaidConfig,
        preserve_svg_text: bool,
    ) -> OperationControlResult<IndexedFlowNode> {
        let id = self.capture(&node.id);
        let raw = node.label.as_deref().unwrap_or(&node.id);
        let (label, label_sources) = if let Some(plain) = unchanged_label(raw, config) {
            (
                Some(
                    if node.label.is_none() && strip_label_quotes(plain) == raw {
                        id
                    } else {
                        self.capture(strip_label_quotes(plain))
                    },
                ),
                IndexedFlowLabelSources::default(),
            )
        } else {
            let projection = project_node_label(node, config, preserve_svg_text, self.control)?;
            self.label(projection, strip_label_quotes(raw))
        };
        let href = self.optional(node.link.as_deref());
        let target = self.optional(node.link_target.as_deref());
        let link = match (href, target, node.have_callback) {
            (Some(href), target, true) => IndexedFlowNodeLink::UrlAndCallback { href, target },
            (Some(href), target, false) => IndexedFlowNodeLink::Url { href, target },
            (None, Some(target), have_callback) => IndexedFlowNodeLink::TargetOnly {
                target,
                have_callback,
            },
            (None, None, true) => IndexedFlowNodeLink::Callback,
            (None, None, false) => IndexedFlowNodeLink::None,
        };
        let layout_shape = match layout_shape_for_node(node) {
            "squareRect" => self.static_text("squareRect"),
            "roundedRect" => self.static_text("roundedRect"),
            shape => self.capture(shape),
        };
        Ok(IndexedFlowNode {
            id,
            provenance: node.provenance,
            label,
            label_type: Some(flow_kind(&node.label_type)),
            layout_shape: Some(layout_shape),
            shape: match node.shape.as_deref() {
                Some("square") => Some(self.static_text("square")),
                Some("round") => Some(self.static_text("round")),
                shape => self.optional(shape),
            },
            icon: self.optional(node.icon.as_deref()),
            form: self.optional(node.form.as_deref()),
            pos: self.optional(node.pos.as_deref()),
            img: self.optional(node.img.as_deref()),
            constraint: self.optional(node.constraint.as_deref()),
            asset_width: node.asset_width,
            asset_height: node.asset_height,
            pin: node.pin.map(|(pin, _)| pin),
            classes: self.list(&node.classes)?,
            styles: self.list(&node.styles)?,
            link,
            label_sources,
            first_dom_ordinal: u32::MAX,
        })
    }
}
