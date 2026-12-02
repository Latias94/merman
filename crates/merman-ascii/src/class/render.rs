use super::projection::{ClassComponent, ClassEndpoint, ClassProjection, FAMILY};
use super::summary::build_summary;
use super::text::{multiplicity_lines, namespace_title, node_sections, routed_relation_label};
use crate::canvas::finish_surface_rows;
use crate::graph::relation::{allocation_failed, join_text_rows, reserved, try_push};
use crate::graph::{
    AsciiGraph, DeferredGraphLabelSectionPlan, DeferredGraphNodeLabelPlan, GraphEdgeAttrs,
    GraphEdgeMarker, GraphEdgeStroke, GraphNodeSemantics, GraphNodeShape, GraphNodeStyle,
    prepare_graph_canvas,
};
use crate::operation::AsciiExecution;
use crate::options::{AsciiGraphRoutingSpace, AsciiRenderOptions, GraphLayoutPolicy};
use crate::resource::{LogicalExtent, ResourceContext};
use crate::safe_text::{LabelBreakPolicy, SafeTextLine, try_clone_layout_text};
use crate::text::StyledLine;
use crate::{AsciiError, Result};
use merman_model::OperationPhase;
use merman_model::families::class::ClassTopologyView;
use std::collections::HashSet;

const COMPONENT_ROUTING_WORK: usize = 450_000;

pub(crate) fn render_class_diagram_with_execution(
    model: &ClassTopologyView<'_>,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(OperationPhase::Semantic)?;
    let resources = execution.new_resource_context(OperationPhase::Semantic);
    resources.transaction(|_| {
        let result = resources.transaction_preserving_layout_work(|_| {
            render_class_diagram(model, options, &resources, execution)
        });
        match result {
            // The whole-diagram fallback shares the work ledger with the primary.
            Err(error @ AsciiError::PrimaryViewportOverflow { .. }) => Ok(Err(error)),
            Ok(rendered) => Ok(Ok(rendered)),
            Err(error) => Err(error),
        }
    })?
}

fn render_class_diagram(
    model: &ClassTopologyView<'_>,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let projection = ClassProjection::new(model, resources)?;
    if projection.components.is_empty() {
        return Ok(String::new());
    }
    let resources = execution.resource_context(resources, OperationPhase::Layout);
    let policy = GraphLayoutPolicy {
        routing_space: AsciiGraphRoutingSpace::Expand,
        node_padding_x: options.box_border_padding,
        node_padding_y: 0,
        rank_gap_x: 5,
        rank_gap_y: 2,
        group_padding_x: 3,
        group_padding_y: 3,
        group_title_clearance: 3,
        edge_label_lane_radius: GraphLayoutPolicy::DEFAULT_EDGE_LABEL_LANE_RADIUS,
        structural_charset: options.structural_charset(),
        terminal_width_profile: options.terminal_width_profile,
    };
    let mut planned = reserved(projection.components.len())?;
    let mut extent = resources.grid_extent(0, 0)?;
    for component in &projection.components {
        resources.checkpoint()?;
        let mut graph = project_component(&projection, component, &resources, options)?;
        let mut component_policy = policy;
        if component.endpoints[0] < projection.members.len() {
            component_policy.rank_gap_x = 7;
            component_policy.rank_gap_y = 4;
        }
        let gap = usize::from(!planned.is_empty());
        let mut append_extent = |width, height| {
            extent = extend_document(
                extent,
                width,
                resources.checked_grid_add(height, gap)?,
                &resources,
            )?;
            Ok(())
        };
        let (prepared, summarize_all) = match prepare_graph_canvas(
            &graph,
            &component_policy,
            &resources,
            execution,
            Some(COMPONENT_ROUTING_WORK),
            &mut append_extent,
        ) {
            Ok(prepared) => (prepared, false),
            Err(
                AsciiError::PortCapacityExceeded { .. }
                | AsciiError::RoutingSearchExhausted { .. }
                | AsciiError::PlanningWorkAllowanceExhausted,
            ) => {
                // Failed layout work stays charged. Replan only this component's boxes and groups.
                graph.clear_edges();
                let mut summary_policy = component_policy;
                summary_policy.rank_gap_x = 4;
                summary_policy.rank_gap_y = 1;
                add_component_order(&mut graph, &projection, component, true, &resources)?;
                let prepared = prepare_graph_canvas(
                    &graph,
                    &summary_policy,
                    &resources,
                    execution,
                    None,
                    &mut append_extent,
                )?;
                (prepared, true)
            }
            Err(error) => return Err(error),
        };
        let summary = build_summary(&projection, component, summarize_all, options, &resources)?;
        if !summary.is_empty() {
            let width = summary.iter().map(StyledLine::len).max().unwrap_or(0);
            extent = extend_document(
                extent,
                width,
                resources.checked_grid_add(summary.len(), 1)?,
                &resources,
            )?;
        }
        planned.push((prepared, summary));
    }
    execution.admit_primary_extent(
        extent.width(),
        extent.height(),
        policy.terminal_width_profile,
    )?;
    let mut regions = reserved(planned.len())?;
    for (prepared, summary) in planned {
        let canvas = prepared.paint(&resources, execution)?;
        regions.push((canvas, summary));
    }
    let blank = StyledLine::with_resources(policy.terminal_width_profile, &resources);
    let rows = regions
        .iter()
        .enumerate()
        .flat_map(|(index, (canvas, summary))| {
            (index != 0)
                .then(|| blank.surface_row())
                .into_iter()
                .chain(canvas.surface_rows())
                .chain((!summary.is_empty()).then(|| blank.surface_row()))
                .chain(summary.iter().map(StyledLine::surface_row))
        });
    finish_surface_rows(rows, options, true, &resources, execution, || {})
}

fn extend_document(
    document: LogicalExtent,
    width: usize,
    rows: usize,
    resources: &ResourceContext,
) -> Result<LogicalExtent> {
    resources.grid_extent(
        document.width().max(width),
        resources.checked_grid_add(document.height(), rows)?,
    )
}

fn project_component(
    projection: &ClassProjection<'_>,
    component: &ClassComponent,
    resources: &ResourceContext,
    options: &AsciiRenderOptions,
) -> Result<AsciiGraph> {
    let profile = options.terminal_width_profile;
    let mut graph = AsciiGraph::new_for_diagram(FAMILY, projection.direction);
    graph.use_incoming_edge_roots();
    let groups = component
        .endpoints
        .iter()
        .take_while(|&&index| index < projection.members.len())
        .count();
    graph.try_reserve_projection(
        component.endpoints.len() - groups,
        component.edges.len(),
        groups,
    )?;
    let mut ordered = reserved(component.endpoints.len())?;
    if groups == 0 && !component.edges.is_empty() {
        // Use the relation declaration order so rearranging class declarations does not recut cycles.
        let mut seen = HashSet::new();
        seen.try_reserve(component.endpoints.len())
            .map_err(|_| allocation_failed())?;
        for &index in &component.edges {
            resources.charge_layout_work(2)?;
            for end in projection.edges[index].ends {
                if seen.insert(end.index) {
                    ordered.push(end.index);
                }
            }
        }
    } else {
        ordered.extend_from_slice(&component.endpoints);
    }
    for index in ordered {
        resources.checkpoint()?;
        let endpoint = projection.endpoints[index];
        let id = try_clone_layout_text(endpoint.id(), resources)?;
        if let ClassEndpoint::Namespace(namespace) = endpoint {
            let title = namespace_title(namespace.namespace, profile, resources)?;
            let members = &projection.members[index];
            let mut member_ids = reserved(members.len())?;
            for &member in members {
                member_ids.push(try_clone_layout_text(
                    projection.endpoints[member].id(),
                    resources,
                )?);
            }
            graph.add_group_with_unwrapped_title(
                id,
                join_text_rows(&title, resources)?,
                projection.direction,
                member_ids,
            );
        } else {
            let sections = node_sections(endpoint, profile, resources)?;
            let mut text = reserved(sections.len())?;
            for section in &sections {
                text.push(join_text_rows(section, resources)?);
            }
            let section = |value| {
                DeferredGraphLabelSectionPlan::try_single_with_break_policy(
                    value,
                    None,
                    FAMILY,
                    profile,
                    LabelBreakPolicy::LiteralRows,
                    resources,
                )
            };
            let mut body = reserved(text.len() - 1)?;
            for rows in &text[1..] {
                body.push(section(rows.as_str())?);
            }
            let plan = DeferredGraphNodeLabelPlan::table_sections(
                section(text[0].as_str())?,
                body,
                FAMILY,
                profile,
                resources,
            )?;
            resources.check_usage(
                plan.source_materialization_work_units(),
                plan.document_cells(),
            )?;
            resources.charge_layout_work(plan.source_materialization_work_units())?;
            graph.add_node_with_prepared_text(
                id,
                plan.materialize_after_admission(resources)?,
                GraphNodeShape::Rect,
                GraphNodeStyle::default(),
                GraphNodeSemantics::default(),
            );
        }
    }
    add_component_order(&mut graph, projection, component, false, resources)?;
    for &index in &component.edges {
        resources.checkpoint()?;
        let edge = &projection.edges[index];
        if edge.summary_only {
            continue;
        }
        let mut lines = routed_relation_label(edge.label, profile, resources)?;
        for (end, route) in edge.ends.into_iter().zip(edge.routes) {
            if end.multiplicity == Some("") {
                let prefix = if end.authored_position == 1 {
                    "endpoint1: authored(bytes="
                } else {
                    "endpoint2: authored(bytes="
                };
                try_push(
                    &mut lines,
                    SafeTextLine::try_framed_value(prefix, "", profile, resources)?,
                )?;
            }
            let resolved_id = projection.endpoints[end.index].id();
            if end.authored_id != resolved_id {
                try_push(
                    &mut lines,
                    SafeTextLine::try_framed_value(
                        "endpointRef(bytes=",
                        end.authored_id,
                        profile,
                        resources,
                    )?,
                )?;
            }
            if end.index != route {
                try_push(
                    &mut lines,
                    SafeTextLine::try_framed_value(
                        "member(bytes=",
                        resolved_id,
                        profile,
                        resources,
                    )?,
                )?;
            }
        }
        let [start, end] = edge.ends;
        let label = |lines: &[SafeTextLine]| {
            (!lines.is_empty())
                .then(|| join_text_rows(lines, resources))
                .transpose()
        };
        graph.add_edge_with_label_policy(
            try_clone_layout_text(projection.endpoints[edge.routes[0]].id(), resources)?,
            try_clone_layout_text(projection.endpoints[edge.routes[1]].id(), resources)?,
            GraphEdgeAttrs {
                label: label(&lines)?,
                start_label: label(&multiplicity_lines(start, profile, resources)?)?,
                end_label: label(&multiplicity_lines(end, profile, resources)?)?,
                stroke: edge.stroke,
                start_marker: start.marker.graph_marker(),
                end_marker: end.marker.graph_marker(),
                ..GraphEdgeAttrs::default()
            },
            LabelBreakPolicy::LiteralRows,
        );
    }
    Ok(graph)
}

fn add_component_order(
    graph: &mut AsciiGraph,
    projection: &ClassProjection<'_>,
    component: &ClassComponent,
    summary: bool,
    resources: &ResourceContext,
) -> Result<()> {
    let mut add_order = |ends: &[usize]| -> Result<()> {
        graph.try_reserve_projection(0, ends.len().saturating_sub(1), 0)?;
        for pair in ends.windows(2) {
            graph.add_edge_with_attrs(
                try_clone_layout_text(projection.endpoints[pair[0]].id(), resources)?,
                try_clone_layout_text(projection.endpoints[pair[1]].id(), resources)?,
                GraphEdgeAttrs {
                    stroke: GraphEdgeStroke::Invisible,
                    end_marker: GraphEdgeMarker::Open,
                    ..GraphEdgeAttrs::default()
                },
            );
        }
        Ok(())
    };
    let groups = projection.members.len();
    for &index in component
        .endpoints
        .iter()
        .take_while(|&&index| index < groups)
    {
        resources.checkpoint()?;
        if summary || !projection.scoped_edges[index] {
            add_order(&projection.members[index])?;
        }
    }
    if component
        .endpoints
        .first()
        .is_some_and(|&index| index >= groups)
        && (summary || component.edges.is_empty())
    {
        add_order(&component.endpoints)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::{AsciiResourceLimitId, AsciiResourcePolicy};
    use merman_core::{MermaidEngine, ParseOptions};
    use merman_model::families::class::{ClassDiagram, ClassInterface};
    use merman_model::presentation::RenderSemanticModel;
    use merman_model::resources::ResourceProfile;

    fn unbounded_policy() -> AsciiResourcePolicy {
        AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
    }

    fn parsed_class_model(input: &str) -> ClassDiagram {
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(input, ParseOptions::strict())
            .expect("class diagram should parse")
            .expect("class diagram should be detected");
        match parsed.into_parts().1 {
            RenderSemanticModel::Class(model) => model,
            other => panic!("expected class render model, got {}", other.kind()),
        }
    }

    #[test]
    fn canonical_class_topology_preserves_full_terminal_output_and_borrowed_payloads() {
        for source in [
            "classDiagram\nclass Domain\nnamespace Domain {\nclass Service\n}\nDomain --> Service",
            "%%{init: {\"class\": {\"hierarchicalNamespaces\": false}}}%%\nclassDiagram\nnamespace Company.Project {\nclass Service\n}\n",
            "classDiagram\nnamespace N {\nclass C\n}\nclass N.C[\"Distinct\"]\nclass D\nN.C --> D",
            "classDiagram\nnamespace Domain {\nclass Service\n}\nclass note0\nclass interface0\nnote for Service \"Note\"\nIService ()-- Domain.Service",
            "classDiagram\nnamespace A {\nclass Service\n}\nnamespace B {\nclass Client\n}\nB.Client --> A.Service : calls",
            "classDiagram\nclass Service\ncssClass \"Service\" accent\nclassDef accent fill:red\nclass Client\nClient --> Service : uses",
        ] {
            let parsed = merman_core::SemanticParser::new()
                .parse_diagram_sync(source)
                .expect("canonical Class fixture should parse");
            let merman_model::SemanticDiagramModel::Class(model) = &parsed.model else {
                panic!("expected a canonical Class model");
            };
            let control = merman_model::OperationControl::new();
            let topology_resources = ResourceContext::new(unbounded_policy())
                .controlled(control.clone(), merman_model::OperationPhase::Semantic);
            let topology = model
                .topology_with_admission(&parsed.metadata.semantic_config, &control, |units| {
                    topology_resources.charge_layout_work(units)
                })
                .expect("canonical Class topology should build");
            assert!(topology_resources.layout_work_used() > 0);
            assert!(std::ptr::eq(topology.model(), model));
            for (id, class) in topology.classes() {
                assert!(std::ptr::eq(class.node, &model.classes[id]));
            }
            let full = parsed_class_model(source);
            for options in [AsciiRenderOptions::ascii(), AsciiRenderOptions::unicode()] {
                let policy = unbounded_policy();
                let canonical = render_class_diagram_with_execution(
                    &topology,
                    &options,
                    AsciiExecution::for_test(&policy),
                )
                .expect("canonical topology should render");
                let full_output = render_class_diagram_with_execution(
                    &full.topology_view(),
                    &options,
                    AsciiExecution::for_test(&policy),
                )
                .expect("full topology should render");
                assert_eq!(
                    canonical, full_output,
                    "source={source:?}, options={options:?}"
                );
            }
        }
    }

    #[test]
    fn canonical_class_topology_uses_exact_ascii_work_admission() {
        let parsed = merman_core::SemanticParser::new()
            .parse_diagram_sync(
                "classDiagram\nnamespace A.B {\nclass C\n}\nclass note0\nnote for C \"Note\"\n",
            )
            .unwrap();
        let merman_model::SemanticDiagramModel::Class(model) = &parsed.model else {
            panic!("expected a canonical Class model");
        };
        let control = merman_model::OperationControl::new();
        let measured = ResourceContext::new(unbounded_policy())
            .controlled(control.clone(), merman_model::OperationPhase::Semantic);
        model
            .topology_with_admission(&parsed.metadata.semantic_config, &control, |units| {
                measured.charge_layout_work(units)
            })
            .unwrap();
        let required = measured.layout_work_used();
        assert!(required > 0);
        for limit in [required, required - 1] {
            let policy = unbounded_policy()
                .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, limit)
                .unwrap();
            let control = merman_model::OperationControl::new();
            let resources = ResourceContext::new(policy)
                .controlled(control.clone(), merman_model::OperationPhase::Semantic);
            let result = model.topology_with_admission(
                &parsed.metadata.semantic_config,
                &control,
                |units| resources.charge_layout_work(units),
            );
            if limit == required {
                assert!(result.is_ok());
                assert_eq!(resources.layout_work_used(), required);
            } else {
                let error = result.unwrap_err();
                assert!(matches!(error, AsciiError::ResourceLimitExceeded(_)));
                assert_eq!(resources.checkpoint().unwrap_err(), error);
                assert!(resources.layout_work_used() <= limit);
            }
        }
    }

    #[test]
    fn canonical_class_topology_replays_first_ascii_terminal_before_cancellation() {
        let parsed = merman_core::SemanticParser::new()
            .parse_diagram_sync("classDiagram\nclass C\n")
            .unwrap();
        let merman_model::SemanticDiagramModel::Class(model) = &parsed.model else {
            panic!("expected a canonical Class model");
        };
        let policy = unbounded_policy()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 1)
            .unwrap();
        let control = merman_model::OperationControl::new();
        let resources = ResourceContext::new(policy)
            .controlled(control.clone(), merman_model::OperationPhase::Semantic);
        let first = resources.charge_layout_work(2).unwrap_err();
        control.cancel();
        let replayed = model
            .topology_with_admission(&parsed.metadata.semantic_config, &control, |units| {
                resources.charge_layout_work(units)
            })
            .unwrap_err();
        assert_eq!(replayed, first);
        assert_eq!(resources.layout_work_used(), 0);
    }

    #[test]
    fn class_interface_targets_reject_interface_ids_independent_of_declaration_order() {
        for reversed in [false, true] {
            let model = parsed_class_model("classDiagram\nclass Target");
            let mut full =
                serde_json::to_value(model).expect("full Class fixture should serialize");
            let mut interfaces = vec![
                ClassInterface {
                    id: "interface0".to_string(),
                    label: "IBase".to_string(),
                    class_id: "Target".to_string(),
                },
                ClassInterface {
                    id: "interface1".to_string(),
                    label: "IForged".to_string(),
                    class_id: "interface0".to_string(),
                },
            ];
            if reversed {
                interfaces.reverse();
            }

            full["interfaces"] =
                serde_json::to_value(interfaces).expect("interface fixture should serialize");
            let model: ClassDiagram =
                serde_json::from_value(full).expect("full Class fixture should deserialize");

            let policy = unbounded_policy();
            let error = render_class_diagram_with_execution(
                &model.topology_view(),
                &AsciiRenderOptions::ascii(),
                AsciiExecution::for_test(&policy),
            )
            .expect_err("interface targets must resolve to authored classes");

            assert_eq!(
                error,
                AsciiError::UnsupportedFeature {
                    diagram_type: "class",
                    feature: "interfaces with missing target classes",
                },
                "interface declaration order must not change validation"
            );
        }
    }
}
