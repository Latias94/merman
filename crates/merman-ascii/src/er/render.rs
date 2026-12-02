use super::projection::{
    ErComponent, ErEndpoint, ErProjection, ErRelation, allocation_failed, reserved,
};
use crate::canvas::finish_surface_rows;
use crate::color::AsciiColorRole;
use crate::graph::{
    AsciiGraph, DeferredGraphLabelSectionPlan, DeferredGraphNodeLabelPlan, GraphEdgeAttrs,
    GraphEdgeMarker, GraphEdgeStroke, GraphNodeSemantics, GraphNodeShape, GraphNodeStyle,
    render_graph_canvas,
};
use crate::operation::AsciiExecution;
use crate::options::{
    AsciiCharset, AsciiGraphRoutingSpace, AsciiRenderOptions, GraphLayoutPolicy,
    TerminalWidthProfile,
};
use crate::resource::{CheckedOutput, LogicalExtent, ResourceContext};
use crate::safe_text::{
    LabelBreakPolicy, SafeTextLine, charge_text_layout,
    terminal_single_line_text_requires_normalization, terminal_text_requires_normalization,
    try_clone_layout_text,
};
use crate::text::StyledLine;
use crate::{AsciiError, Result};
use merman_model::OperationPhase;
use merman_model::families::er::{ErAttribute, ErDiagramModel, ErEntity};
use std::collections::HashSet;

const FAMILY: &str = "er";
const COMPONENT_ROUTING_WORK: usize = 450_000;

pub(crate) fn render_er_diagram_with_execution(
    model: &ErDiagramModel,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(OperationPhase::Semantic)?;
    let resources = execution.new_resource_context(OperationPhase::Semantic);
    resources.transaction(|_| {
        let result = resources.transaction_preserving_layout_work(|_| {
            render_er_diagram(model, options, &resources, execution)
        });
        match result {
            // The whole-diagram fallback shares the work ledger with the primary.
            Err(error @ AsciiError::PrimaryViewportOverflow { .. }) => Ok(Err(error)),
            Ok(rendered) => Ok(Ok(rendered)),
            Err(error) => Err(error),
        }
    })?
}

fn render_er_diagram(
    model: &ErDiagramModel,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let projection = ErProjection::new(model, resources)?;
    if projection.components.is_empty() {
        return Ok(String::new());
    }
    preflight_er_text(model, resources)?;
    let resources = execution.resource_context(resources, OperationPhase::Layout);
    let policy = GraphLayoutPolicy {
        routing_space: AsciiGraphRoutingSpace::Expand,
        node_padding_x: options.box_border_padding,
        node_padding_y: 0,
        rank_gap_x: 7,
        rank_gap_y: 4,
        group_padding_x: 3,
        group_padding_y: 3,
        group_title_clearance: 3,
        edge_label_lane_radius: GraphLayoutPolicy::DEFAULT_EDGE_LABEL_LANE_RADIUS,
        structural_charset: options.structural_charset(),
        terminal_width_profile: options.terminal_width_profile,
    };
    let mut regions = reserved(projection.components.len())?;
    let mut extent = resources.grid_extent(0, 0)?;
    for component in &projection.components {
        resources.checkpoint()?;
        let mut graph = project_component(&projection, component, &resources, options)?;
        let gap = usize::from(!regions.is_empty());
        let mut append_extent = |width, height| {
            extent = extend_document(
                extent,
                width,
                resources.checked_grid_add(height, gap)?,
                &resources,
            )?;
            Ok(())
        };
        let (canvas, summarize_all) = match render_graph_canvas(
            &graph,
            &policy,
            &resources,
            execution,
            Some(COMPONENT_ROUTING_WORK),
            &mut append_extent,
        ) {
            Ok(canvas) => (canvas, false),
            Err(
                AsciiError::PortCapacityExceeded { .. }
                | AsciiError::RoutingSearchExhausted { .. }
                | AsciiError::PlanningWorkAllowanceExhausted,
            ) => {
                // Failed layout work stays charged. Replan only this component's boxes and groups.
                graph.clear_edges();
                let mut summary_policy = policy;
                if group_free(&projection.endpoints) {
                    graph.try_reserve_projection(
                        0,
                        component.endpoints.len().saturating_sub(1),
                        0,
                    )?;
                    add_order_edges(&mut graph, &projection, component, &resources)?;
                    summary_policy.rank_gap_x = 4;
                    summary_policy.rank_gap_y = 1;
                }
                let canvas = render_graph_canvas(
                    &graph,
                    &summary_policy,
                    &resources,
                    execution,
                    None,
                    &mut append_extent,
                )?;
                (canvas, true)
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
        regions.push((canvas, summary));
    }
    execution.admit_primary_extent(
        extent.width(),
        extent.height(),
        policy.terminal_width_profile,
    )?;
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
    projection: &ErProjection<'_>,
    component: &ErComponent,
    resources: &ResourceContext,
    options: &AsciiRenderOptions,
) -> Result<AsciiGraph> {
    let profile = options.terminal_width_profile;
    let mut graph = AsciiGraph::new_for_diagram(FAMILY, projection.direction);
    graph.use_incoming_edge_roots();
    let group_count = component
        .endpoints
        .iter()
        .take_while(|&&index| matches!(projection.endpoints[index], ErEndpoint::Group { .. }))
        .count();
    let order_edges = if component.relationships.is_empty() && group_count == 0 {
        component.endpoints.len().saturating_sub(1)
    } else {
        0
    };
    graph.try_reserve_projection(
        component.endpoints.len() - group_count,
        resources.checked_work_add(component.relationships.len(), order_edges)?,
        group_count,
    )?;
    let mut ordered = reserved(component.endpoints.len())?;
    if group_count == 0 && !component.relationships.is_empty() {
        resources.charge_layout_work_product(component.relationships.len(), 2)?;
        let mut seen = HashSet::new();
        seen.try_reserve(component.endpoints.len())
            .map_err(|_| allocation_failed())?;
        for &index in &component.relationships {
            resources.checkpoint()?;
            for endpoint in projection.relationships[index].endpoints {
                if seen.insert(endpoint) {
                    ordered.push(endpoint);
                }
            }
        }
        debug_assert_eq!(ordered.len(), component.endpoints.len());
    } else {
        ordered.extend_from_slice(&component.endpoints);
    }
    for index in ordered {
        resources.checkpoint()?;
        let endpoint = &projection.endpoints[index];
        let id = try_clone_layout_text(endpoint.id(), resources)?;
        match endpoint {
            ErEndpoint::Entity(authored, entity) => {
                let sections = entity_sections(authored, entity, profile, resources)?;
                let title = join_text_rows(&sections[0], resources)?;
                let title = graph_section(&title, profile, resources)?;
                let attributes = sections
                    .get(1)
                    .map(|lines| join_text_rows(lines, resources))
                    .transpose()?;
                let mut body = reserved(usize::from(attributes.is_some()))?;
                if let Some(attributes) = attributes.as_deref() {
                    body.push(graph_section(attributes, profile, resources)?);
                }
                let plan = DeferredGraphNodeLabelPlan::table_sections(
                    title, body, FAMILY, profile, resources,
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
            ErEndpoint::Group {
                group,
                direction,
                members,
            } => {
                let mut title = SafeTextLine::try_present_label_lines_with_authored_disclosure(
                    &group.title,
                    "authored(bytes=",
                    profile,
                    resources,
                )?;
                title.try_reserve(1).map_err(|_| allocation_failed())?;
                title.push(SafeTextLine::try_framed_value(
                    "group(bytes=",
                    &group.id,
                    profile,
                    resources,
                )?);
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
                    *direction,
                    member_ids,
                );
            }
        }
    }
    if order_edges != 0 {
        add_order_edges(&mut graph, projection, component, resources)?;
    }
    for &index in &component.relationships {
        resources.checkpoint()?;
        let relation = &projection.relationships[index];
        if relation.is_ancestor_member() {
            continue;
        }
        let [start, end] = relation.cardinalities;
        let roles = relationship_label(projection, relation, profile, resources)?;
        let label = (!roles.is_empty())
            .then(|| join_text_rows(&roles, resources))
            .transpose()?;
        graph.add_edge_with_label_policy(
            try_clone_layout_text(projection.endpoints[relation.routes[0]].id(), resources)?,
            try_clone_layout_text(projection.endpoints[relation.routes[1]].id(), resources)?,
            GraphEdgeAttrs {
                label,
                stroke: relation.stroke,
                start_marker: start.marker(),
                end_marker: end.marker(),
                ..GraphEdgeAttrs::default()
            },
            LabelBreakPolicy::LiteralRows,
        );
    }
    Ok(graph)
}

fn add_order_edges(
    graph: &mut AsciiGraph,
    projection: &ErProjection<'_>,
    component: &ErComponent,
    resources: &ResourceContext,
) -> Result<()> {
    for pair in component.endpoints.windows(2) {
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
}

fn graph_section<'a>(
    text: &'a str,
    profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<DeferredGraphLabelSectionPlan<'a>> {
    DeferredGraphLabelSectionPlan::try_single_with_break_policy(
        text,
        None,
        FAMILY,
        profile,
        LabelBreakPolicy::LiteralRows,
        resources,
    )
}

fn join_text_rows(lines: &[SafeTextLine], resources: &ResourceContext) -> Result<String> {
    let mut text = CheckedOutput::new(resources);
    for (index, line) in lines.iter().enumerate() {
        resources.charge_layout_work(line.plain_bytes().max(1))?;
        if index != 0 {
            text.push_char('\n')?;
        }
        text.push_str(line.as_str())?;
    }
    Ok(text.finish())
}

fn relationship_label(
    projection: &ErProjection<'_>,
    relation: &ErRelation<'_>,
    profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<Vec<SafeTextLine>> {
    if relation.endpoints == relation.routes || relation.is_ancestor_member() {
        return Ok(SafeTextLine::try_label_lines_with_authored_disclosure(
            relation.role,
            Some("authored(bytes="),
            false,
            profile,
            resources,
        )?
        .unwrap_or_default());
    }
    let mut lines = reserved(5)?;
    if !relation.role.is_empty() {
        lines.push(SafeTextLine::try_framed_value(
            "role(bytes=",
            relation.role,
            profile,
            resources,
        )?);
    }
    for (index, (endpoint, route)) in relation
        .endpoints
        .into_iter()
        .zip(relation.routes)
        .enumerate()
    {
        if endpoint == route {
            continue;
        }
        let endpoint = &projection.endpoints[endpoint];
        let prefix = match (endpoint, index) {
            (ErEndpoint::Entity(..), 0) => "source-entity(bytes=",
            (ErEndpoint::Entity(..), _) => "target-entity(bytes=",
            (ErEndpoint::Group { .. }, 0) => "source-group(bytes=",
            (ErEndpoint::Group { .. }, _) => "target-group(bytes=",
        };
        lines.push(SafeTextLine::try_framed_value(
            prefix,
            endpoint.identity(),
            profile,
            resources,
        )?);
        let prefix = if index == 0 {
            "source-via-group(bytes="
        } else {
            "target-via-group(bytes="
        };
        lines.push(SafeTextLine::try_framed_value(
            prefix,
            projection.endpoints[route].identity(),
            profile,
            resources,
        )?);
    }
    Ok(lines)
}

struct SummaryRow {
    fields: [SafeTextLine; 3],
    labels: Vec<SafeTextLine>,
}

fn build_summary(
    projection: &ErProjection<'_>,
    component: &ErComponent,
    summarize_all: bool,
    options: &AsciiRenderOptions,
    resources: &ResourceContext,
) -> Result<Vec<StyledLine>> {
    let profile = options.terminal_width_profile;
    let unicode = options.structural_charset() == AsciiCharset::Unicode;
    let mut rows = Vec::new();
    let mut widths = [0usize; 3];
    let mut height = 1;
    for &index in &component.relationships {
        resources.checkpoint()?;
        let relation = &projection.relationships[index];
        if !summarize_all && !relation.is_ancestor_member() {
            continue;
        }
        let endpoint = |index| {
            let endpoint: &ErEndpoint<'_> = &projection.endpoints[index];
            let prefix = match endpoint {
                ErEndpoint::Entity(..) if group_free(&projection.endpoints) => "id(bytes=",
                ErEndpoint::Entity(..) => "entity(bytes=",
                ErEndpoint::Group { .. } => "group(bytes=",
            };
            SafeTextLine::try_framed_value(prefix, endpoint.identity(), profile, resources)
        };
        let [start, end] = relation.cardinalities;
        let connector = SafeTextLine::try_from_raw_fragments(profile, resources, |push| {
            push(start.glyphs(unicode).left)?;
            push(if relation.stroke == GraphEdgeStroke::Dotted {
                ".."
            } else {
                "--"
            })?;
            push(end.glyphs(unicode).right)
        })?;
        let fields = [
            endpoint(relation.endpoints[0])?,
            connector,
            endpoint(relation.endpoints[1])?,
        ];
        for (width, field) in widths.iter_mut().zip(&fields) {
            *width = (*width).max(field.width());
        }
        let labels = relationship_label(projection, relation, profile, resources)?;
        height = resources.checked_grid_add(height, labels.len().max(1))?;
        rows.try_reserve(1).map_err(|_| allocation_failed())?;
        rows.push(SummaryRow { fields, labels });
    }
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let diagnostic = summarize_all && options.relation_summary_diagnostics;
    height = resources.checked_grid_add(height, usize::from(diagnostic))?;
    let label_column = widths
        .into_iter()
        .try_fold(5, |width, field| resources.checked_grid_add(width, field))?;
    let width = rows
        .iter()
        .flat_map(|row| &row.labels)
        .try_fold(label_column, |width, line| {
            Ok::<_, AsciiError>(width.max(resources.checked_grid_add(label_column, line.width())?))
        })?;
    resources.charge_layout_work(resources.grid_extent(width, height)?.cells())?;
    let rows_resources = resources.scoped();
    let new_line = || StyledLine::with_resources(profile, &rows_resources);
    let mut lines = reserved(height)?;
    let mut heading = new_line();
    heading.try_push_role_text("relations:", AsciiColorRole::Section)?;
    lines.push(heading);
    if diagnostic {
        let mut line = new_line();
        line.try_push_role_text("reason: route_collision", AsciiColorRole::Diagnostic)?;
        lines.push(line);
    }
    let role = AsciiColorRole::EdgeLabel;
    for row in rows {
        let mut line = new_line();
        for (index, (field, width)) in row.fields.iter().zip(widths).enumerate() {
            line.try_push_safe_line(field, role)?;
            if index < 2 || !row.labels.is_empty() {
                line.try_push_role_repeat(
                    ' ',
                    width - field.width() + usize::from(index < 2),
                    role,
                )?;
            }
        }
        if let Some(first) = row.labels.first() {
            line.try_push_role_text(" : ", role)?;
            line.try_push_safe_line(first, role)?;
        }
        lines.push(line);
        for label in row.labels.iter().skip(1) {
            let mut continuation = new_line();
            continuation.try_push_role_repeat(' ', label_column, role)?;
            continuation.try_push_safe_line(label, role)?;
            lines.push(continuation);
        }
    }
    Ok(lines)
}

fn group_free(endpoints: &[ErEndpoint<'_>]) -> bool {
    !matches!(endpoints.first(), Some(ErEndpoint::Group { .. }))
}

fn entity_sections(
    authored_identity: &str,
    entity: &ErEntity,
    width_profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<Vec<Vec<SafeTextLine>>> {
    let mut header = Vec::new();
    let (display_owner, display_label) = entity_display(entity);
    let disclose_display =
        terminal_single_line_text_requires_normalization(display_label, resources)?;
    let disclose_identity = display_label != authored_identity
        || terminal_text_requires_normalization(authored_identity, resources)?;
    header
        .try_reserve_exact(1 + usize::from(disclose_display) + usize::from(disclose_identity))
        .map_err(|_| allocation_failed())?;
    header.push(SafeTextLine::try_from_raw(
        display_label,
        width_profile,
        resources,
    )?);
    if disclose_display {
        header.push(SafeTextLine::try_framed_value(
            display_owner,
            display_label,
            width_profile,
            resources,
        )?);
    }
    if disclose_identity {
        header.push(SafeTextLine::try_framed_value(
            "id(bytes=",
            authored_identity,
            width_profile,
            resources,
        )?);
    }
    let mut sections = Vec::new();
    sections
        .try_reserve_exact(2)
        .map_err(|_| allocation_failed())?;
    sections.push(header);

    let mut attributes = Vec::new();
    attributes
        .try_reserve_exact(entity.attributes.len())
        .map_err(|_| allocation_failed())?;
    for attribute in &entity.attributes {
        let line = build_er_attribute_line(attribute, width_profile, resources)?;
        if line.width() > 0 {
            attributes.push(line);
        }
    }
    if !attributes.is_empty() {
        sections.push(attributes);
    }

    Ok(sections)
}

fn entity_display(entity: &ErEntity) -> (&'static str, &str) {
    if entity.alias.is_empty() {
        ("label(bytes=", &entity.label)
    } else {
        ("alias(bytes=", &entity.alias)
    }
}

fn entity_display_label(entity: &ErEntity) -> &str {
    entity_display(entity).1
}

fn build_er_attribute_line(
    attribute: &ErAttribute,
    width_profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<SafeTextLine> {
    resources.transaction(|resources| {
        let ty =
            SafeTextLine::try_framed_value("type(bytes=", &attribute.ty, width_profile, resources)?;
        let name = SafeTextLine::try_framed_value(
            " name(bytes=",
            &attribute.name,
            width_profile,
            resources,
        )?;
        let keys = build_er_framed_keys(&attribute.keys, width_profile, resources)?;
        let comment = SafeTextLine::try_framed_value(
            " comment(bytes=",
            &attribute.comment,
            width_profile,
            resources,
        )?;
        SafeTextLine::try_concat(&[&ty, &name, &keys, &comment], resources)
    })
}

fn build_er_framed_keys(
    keys: &[String],
    width_profile: TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<SafeTextLine> {
    SafeTextLine::try_build(width_profile, resources, |builder| {
        builder.push_static(" keys=[")?;
        for (index, key) in keys.iter().enumerate() {
            let key_line = SafeTextLine::try_from_raw(key, width_profile, resources)?;
            builder.push_static(if index == 0 { "bytes=" } else { ", bytes=" })?;
            builder.push_decimal(key.len())?;
            builder.push_static(" ")?;
            builder.push_quoted_line(&key_line)?;
        }
        builder.push_static("]")
    })
}

fn preflight_er_text(model: &ErDiagramModel, resources: &ResourceContext) -> Result<()> {
    for group in &model.subgraphs {
        charge_text_layout(resources, &group.id)?;
        charge_text_layout(resources, &group.title)?;
        if let Some(direction) = &group.dir {
            charge_text_layout(resources, direction)?;
        }
        for member in &group.nodes {
            charge_text_layout(resources, member)?;
        }
    }
    for entity in model.entities.values() {
        charge_text_layout(resources, &entity.id)?;
        charge_text_layout(resources, entity_display_label(entity))?;
        for attribute in &entity.attributes {
            charge_text_layout(resources, &attribute.ty)?;
            charge_text_layout(resources, &attribute.name)?;
            for key in &attribute.keys {
                charge_text_layout(resources, key)?;
            }
            charge_text_layout(resources, &attribute.comment)?;
        }
    }

    for relationship in &model.relationships {
        charge_text_layout(resources, &relationship.entity_a)?;
        charge_text_layout(resources, &relationship.role_a)?;
        charge_text_layout(resources, &relationship.entity_b)?;
        charge_text_layout(resources, &relationship.rel_spec.card_a)?;
        charge_text_layout(resources, &relationship.rel_spec.card_b)?;
        charge_text_layout(resources, &relationship.rel_spec.rel_type)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::{AsciiResourceLimitId, AsciiResourcePolicy};
    use merman_model::resources::ResourceProfile;
    use std::cell::Cell;

    fn unbounded_policy() -> AsciiResourcePolicy {
        AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
    }

    fn composite_attribute() -> ErAttribute {
        ErAttribute {
            ty: "string".into(),
            name: "owner_id".into(),
            keys: vec!["PK".into(), "FK".into()],
            comment: "record owner".into(),
        }
    }

    fn attribute_text_with_probe(
        attribute: &ErAttribute,
        resources: &mut ResourceContext,
        before_materialize: impl FnOnce(),
    ) -> Result<String> {
        resources.transaction(|resources| {
            let options = AsciiRenderOptions::ascii();
            let profile = options.terminal_width_profile;
            let line = build_er_attribute_line(attribute, profile, resources)?;
            let mut styled = StyledLine::with_resources(profile, resources);
            styled.try_push_safe_line(&line, AsciiColorRole::Text)?;
            finish_surface_rows(
                std::iter::once(styled.surface_row()),
                &options,
                true,
                resources,
                AsciiExecution::for_test(&resources.policy()),
                before_materialize,
            )
        })
    }

    #[test]
    fn er_attribute_composition_admits_exact_work_before_materializing() {
        let attribute = composite_attribute();
        let expected = concat!(
            "type(bytes=6)=\"string\" name(bytes=8)=\"owner_id\" ",
            "keys=[bytes=2 \"PK\", bytes=2 \"FK\"] ",
            "comment(bytes=12)=\"record owner\"\n",
        );
        let prior_work = 2;
        let prior_document = 3;
        let expected_document = expected.len() - 1;

        let mut measured = ResourceContext::new(unbounded_policy());
        measured
            .charge_usage(prior_work, prior_document)
            .expect("the test checkpoint should fit");
        let measured_probe = Cell::new(false);
        let rendered =
            attribute_text_with_probe(&attribute, &mut measured, || measured_probe.set(true))
                .expect("unbounded ER attribute composition should render");
        let exact_work = measured.layout_work_used();
        assert_eq!(rendered, expected);
        assert!(measured_probe.get());
        assert!(exact_work > prior_work);
        assert_eq!(
            measured.document_cells_used(),
            prior_document + expected_document
        );

        let exact_policy = unbounded_policy()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, exact_work)
            .expect("exact ER attribute work limit should be valid");
        let mut exact_resources = ResourceContext::new(exact_policy);
        exact_resources
            .charge_usage(prior_work, prior_document)
            .expect("the exact checkpoint should fit");
        let exact_probe = Cell::new(false);
        let exact_rendered =
            attribute_text_with_probe(&attribute, &mut exact_resources, || exact_probe.set(true))
                .expect("exact ER attribute work should permit materialization");
        assert_eq!(exact_rendered, expected);
        assert!(exact_probe.get());
        assert_eq!(exact_resources.layout_work_used(), exact_work);
        assert_eq!(
            exact_resources.document_cells_used(),
            prior_document + expected_document
        );

        let below_policy = unbounded_policy()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, exact_work - 1)
            .expect("max-minus-one ER attribute work limit should be valid");
        let mut below_resources = ResourceContext::new(below_policy);
        below_resources
            .charge_usage(prior_work, prior_document)
            .expect("the below-limit checkpoint should fit");
        let below_probe = Cell::new(false);
        let error =
            attribute_text_with_probe(&attribute, &mut below_resources, || below_probe.set(true))
                .expect_err("max-minus-one ER attribute work must reject before materialization");
        assert!(!below_probe.get());
        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits
                    && details.actual == exact_work
                    && details.max == exact_work - 1
        ));
        assert_eq!(below_resources.layout_work_used(), prior_work);
        assert_eq!(below_resources.document_cells_used(), prior_document);
    }

    #[test]
    fn er_attribute_composition_admits_exact_output_before_materializing() {
        let attribute = composite_attribute();
        let expected = concat!(
            "type(bytes=6)=\"string\" name(bytes=8)=\"owner_id\" ",
            "keys=[bytes=2 \"PK\", bytes=2 \"FK\"] ",
            "comment(bytes=12)=\"record owner\"\n",
        );
        let prior_work = 2;
        let prior_document = 3;
        let expected_document = expected.len() - 1;

        let exact_policy = unbounded_policy()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, expected.len())
            .expect("exact ER attribute output limit should be valid");
        let mut exact_resources = ResourceContext::new(exact_policy);
        exact_resources
            .charge_usage(prior_work, prior_document)
            .expect("the exact checkpoint should fit");
        let exact_probe = Cell::new(false);
        let rendered =
            attribute_text_with_probe(&attribute, &mut exact_resources, || exact_probe.set(true))
                .expect("exact ER attribute output should permit materialization");
        assert_eq!(rendered, expected);
        assert!(exact_probe.get());
        assert!(exact_resources.layout_work_used() > prior_work);
        assert_eq!(
            exact_resources.document_cells_used(),
            prior_document + expected_document
        );

        let below_policy = unbounded_policy()
            .with_limit(AsciiResourceLimitId::MaxOutputBytes, expected.len() - 1)
            .expect("max-minus-one ER attribute output limit should be valid");
        let mut below_resources = ResourceContext::new(below_policy);
        below_resources
            .charge_usage(prior_work, prior_document)
            .expect("the below-limit checkpoint should fit");
        let below_probe = Cell::new(false);
        let error =
            attribute_text_with_probe(&attribute, &mut below_resources, || below_probe.set(true))
                .expect_err("max-minus-one ER attribute output must reject before materialization");
        assert!(!below_probe.get());
        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxOutputBytes
                    && details.actual == expected.len()
                    && details.max == expected.len() - 1
        ));
        assert_eq!(below_resources.layout_work_used(), prior_work);
        assert_eq!(below_resources.document_cells_used(), prior_document);
    }

    #[test]
    fn er_attribute_frames_a_leading_combining_grapheme_at_exact_limit() {
        let attribute = ErAttribute {
            ty: "string".to_string(),
            name: "\u{301}".to_string(),
            keys: Vec::new(),
            comment: String::new(),
        };
        let exact_policy = unbounded_policy()
            .with_limit(AsciiResourceLimitId::MaxGraphemeBytes, 2)
            .expect("grapheme resource limit should be valid");
        let mut exact_resources = ResourceContext::new(exact_policy);
        exact_resources
            .charge_usage(3, 5)
            .expect("test checkpoint should fit");
        let exact_probe = Cell::new(false);
        let rendered =
            attribute_text_with_probe(&attribute, &mut exact_resources, || exact_probe.set(true))
                .expect("the exact raw grapheme limit should permit framed output");
        assert!(exact_probe.get());
        assert!(rendered.contains(r#"name(bytes=2)="\u{301}""#));

        let below_policy = unbounded_policy()
            .with_limit(AsciiResourceLimitId::MaxGraphemeBytes, 1)
            .expect("grapheme resource limit should be valid");
        let mut below_resources = ResourceContext::new(below_policy);
        below_resources
            .charge_usage(3, 5)
            .expect("test checkpoint should fit");
        let materialized = Cell::new(false);
        let error =
            attribute_text_with_probe(&attribute, &mut below_resources, || materialized.set(true))
                .expect_err(
                    "one byte below the authored grapheme must reject before materialization",
                );
        assert!(!materialized.get());
        assert!(matches!(
            error,
            AsciiError::ResourceLimitExceeded(details)
                if details.limit == AsciiResourceLimitId::MaxGraphemeBytes
                    && details.actual == 2
                    && details.max == 1
        ));
        assert_eq!(below_resources.layout_work_used(), 3);
        assert_eq!(below_resources.document_cells_used(), 5);
    }
}
