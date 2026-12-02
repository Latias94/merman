use super::RequirementPreparedArtifact;
use crate::graph_layout::canonical::{CanonicalRoutes, CaptionClearance, theme_routing_style};
use crate::graph_layout::contour::{ShapePortProfile, shoal_contour};
use crate::graph_layout::ir::{
    Direction, Endpoint, Marker, MeasuredEdge, MeasuredGraph, MeasuredNode, Side, Size, SolvedGraph,
};
use crate::graph_layout::placement::layered as placement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{Bounds, LayoutPoint, RequirementDiagramLayout};
use crate::resources::OperationWorkMeter;
use crate::text::TextMeasurer;
use crate::{LayoutAdaptation, Result};
use merman_model::MermaidConfig;
use merman_model::families::requirement::RequirementDiagramModel;
use merman_render_graph::requirement::{
    REQUIREMENT_VIEWPORT_PADDING, RequirementConfigView, RequirementCssBinding,
    RequirementEdgeLabels, RequirementMeasurements, RequirementPreparedArtifact as GraphPrepared,
    measure_requirement, measure_requirement_relationship, missing_relationship_node,
    relationship_node_index, requirement_layout_node,
};
use std::sync::Arc;

pub(super) fn layout(
    model: &RequirementDiagramModel,
    config: &MermaidConfig,
    text_measurer: &dyn TextMeasurer,
    css_binding: &RequirementCssBinding,
    work_meter: &Arc<OperationWorkMeter>,
    execution: Option<&crate::LayoutExecution<'_>>,
) -> Result<RequirementPreparedArtifact> {
    OperationLayoutWorkControl::scope(Arc::clone(work_meter), |work| {
        layout_with_work(model, config, text_measurer, css_binding, execution, work)
    })
}

fn layout_with_work(
    model: &RequirementDiagramModel,
    config: &MermaidConfig,
    text_measurer: &dyn TextMeasurer,
    css_binding: &RequirementCssBinding,
    execution: Option<&crate::LayoutExecution<'_>>,
    work: &mut OperationLayoutWorkControl,
) -> Result<RequirementPreparedArtifact> {
    let node_count = work.checked_add(model.requirements.len(), model.elements.len())?;
    work.charge_adapter(work.checked_add(node_count, model.relationships.len())?)?;
    let fit_execution =
        execution.filter(|execution| execution.adaptation == LayoutAdaptation::FitWidth);
    let canvas_padding = fit_execution
        .and_then(|execution| execution.family.session().native_theme())
        .map_or(0.0, |theme| theme.resolved().canvas().padding_px);
    let viewport_x_outset = REQUIREMENT_VIEWPORT_PADDING + canvas_padding;
    let fit_settings = fit_execution.map(|execution| {
        css_binding
            .layout
            .clone()
            .with_shoal_text_fit_width(execution.container_width - 2.0 * viewport_x_outset)
    });
    let settings = fit_settings.as_ref().unwrap_or(&css_binding.layout);
    let RequirementMeasurements {
        direction,
        mut nodes,
        styles,
        binding: measurement_binding,
    } = work.with_direct_meter(|meter| {
        measure_requirement(model, config, text_measurer, settings, meter)
    })?;
    u32::try_from(nodes.len()).map_err(|_| work.record_arithmetic_overflow())?;

    let project_node = |index: usize, width, height| {
        let size = Size { width, height };
        let profile = ShapePortProfile::rectangle(width, height);
        let (face, perpendicular) = match direction {
            Direction::Down | Direction::Up => (Side::Top, Side::Left),
            Direction::Right | Direction::Left => (Side::Left, Side::Top),
        };
        let node = MeasuredNode {
            size,
            contour: shoal_contour(&profile, size),
            seq: index as u32,
            parent: None,
            port_span: Some(profile.port_span(face)),
            perpendicular_port_span: Some(profile.port_span(perpendicular)),
            anchor_y: None,
        };
        (node, profile)
    };
    let mut graph = MeasuredGraph {
        direction,
        routing: theme_routing_style(css_binding.edge_style()),
        node_spacing: settings.nodesep,
        rank_spacing: settings.ranksep,
        component_spacing: settings.nodesep.max(settings.ranksep),
        inherit_crossed_group_direction: false,
        nodes: work.try_vec_with_capacity(nodes.len())?,
        groups: Vec::new(),
        edges: work.try_vec_with_capacity(model.relationships.len())?,
    };
    let mut profiles = work.try_vec_with_capacity(nodes.len())?;
    let track_outsets = fit_execution.is_some_and(|run| run.native_family_theme().is_some());
    let mut node_outsets = Vec::new();
    let mut has_outsets = false;
    if track_outsets {
        let lookup_work = node_count
            .checked_ilog2()
            .map_or(1, |levels| levels as usize + 1);
        work.charge_adapter(work.checked_mul(nodes.len(), lookup_work)?)?;
        work.try_reserve_vec(&mut node_outsets, nodes.len())?;
    }
    for (index, (id, measured)) in nodes.iter().enumerate() {
        work.charge_adapter(id.len())?;
        let (node, profile) = project_node(index, measured.width, measured.height);
        graph.nodes.push(node);
        profiles.push(profile);
        if track_outsets {
            let outset = css_binding.native_card_stroke_outset(measured.source_ordinal());
            node_outsets.push([outset; 2]);
            has_outsets |= outset > 0.0;
        }
    }
    let node_outsets = if has_outsets {
        node_outsets.as_slice()
    } else {
        &[]
    };

    let (contains_marker, arrow_marker) =
        css_binding.canonical_relation_markers(&RequirementConfigView::new(config.as_value()));
    let endpoint = |id: &str, terminal: &str| {
        relationship_node_index(&nodes, id)
            .map(|index| Endpoint::Node(index as u32))
            .ok_or_else(|| missing_relationship_node(terminal, id))
    };
    let mut measured_edges = work.try_vec_with_capacity(graph.edges.capacity())?;
    for (index, relationship) in model.relationships.iter().enumerate() {
        work.charge_adapter(work.checked_add(
            relationship.rel_type.len(),
            work.checked_add(relationship.src.len(), relationship.dst.len())?,
        )?)?;
        let source = endpoint(&relationship.src, "src")?;
        let target = endpoint(&relationship.dst, "dst")?;
        let edge = measure_requirement_relationship(relationship, index, text_measurer, &styles)?;
        let (start_marker, end_marker) = if edge.plan.marker_start {
            (contains_marker, Marker::default())
        } else {
            (Marker::default(), arrow_marker)
        };
        graph.edges.push(MeasuredEdge {
            source,
            target,
            min_rank_span: 1,
            weight: 1.0,
            label: Some(css_binding.shoal_caption_size(edge.label_size)),
            start_label: None,
            end_label: None,
            start_marker,
            end_marker,
        });
        measured_edges.push(edge);
    }

    let fit = (fit_execution.is_some(), viewport_x_outset);
    let (mut solved, mut placement) = solve(
        &graph,
        nodes.keys().map(AsRef::as_ref),
        execution,
        fit,
        node_outsets,
        work,
    )?;
    if let Some(execution) = fit_execution
        && let Some(mut observation) = placement.adaptation
    {
        let width = (execution.container_width - 2.0 * viewport_x_outset).max(1.0);
        // Reflow can move a caption farther outside the card span as its edge follows
        // the narrower rank. Recheck the measured overhang within a bounded trial count.
        for _ in 0..5 {
            if !observation.overflowed() {
                break;
            }
            let caps = crowded_rank_widths(&solved, width, node_outsets, work)?;
            let mut trial = work.try_vec_with_capacity(caps.len())?;
            for (index, cap) in caps {
                if let Some(measured) = work.with_direct_meter(|meter| {
                    nodes[index].fit_shoal_width(cap, text_measurer, &styles, meter)
                })? {
                    let (node, profile) = project_node(index, measured.width, measured.height);
                    let old_node = std::mem::replace(&mut graph.nodes[index], node);
                    trial.push((index, old_node, measured, profile));
                }
            }
            if trial.is_empty() {
                break;
            }
            let (candidate, fit_placement) = solve(
                &graph,
                nodes.keys().map(AsRef::as_ref),
                Some(execution),
                fit,
                node_outsets,
                work,
            )?;
            if let Some(candidate_observation) = fit_placement.adaptation
                && candidate_observation.actual_width() < observation.actual_width()
            {
                for (index, _, node, profile) in trial {
                    nodes[index] = node;
                    profiles[index] = profile;
                }
                (solved, placement) = (candidate, fit_placement);
                observation = candidate_observation;
            } else {
                for (index, node, _, _) in trial {
                    graph.nodes[index] = node;
                }
                break;
            }
        }
    }
    let mut canonical_routes = CanonicalRoutes::from_solved(
        &graph,
        &solved,
        &profiles,
        |_| 0.0,
        measured_edges.iter().map(|edge| edge.identity().name),
        CaptionClearance::Avoid,
        work,
    )?;
    canonical_routes.placement = placement;
    let mut layout_nodes = work.try_vec_with_capacity(nodes.len())?;
    let mut prepared_nodes = work.try_hash_map(nodes.len())?;
    for ((id, measured), rect) in nodes.into_iter().zip(solved.nodes) {
        work.charge_adapter(id.len())?;
        layout_nodes.push(requirement_layout_node(id.as_ref().to_owned(), rect));
        prepared_nodes.insert(id.into_owned(), measured.into_render_plan());
    }

    let mut layout_edges = work.try_vec_with_capacity(measured_edges.len())?;
    let mut prepared_edges = RequirementEdgeLabels::new();
    prepared_edges
        .try_reserve(measured_edges.len())
        .map_err(|_| work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit))?;
    for (measured, edge) in measured_edges.into_iter().zip(solved.edges) {
        let identity = measured.identity();
        work.charge_adapter(work.checked_add(edge.points.len(), identity.name.len())?)?;
        // Shoal seats the complete caption; the SVG writer applies the backing to the measured text.
        let label = edge.label.map(|mut label| {
            label.width = measured.label_size.width;
            label.height = measured.label_size.height;
            label
        });
        let mut points = work.try_vec_with_capacity(edge.points.len())?;
        points.extend(edge.points.into_iter().map(|point| LayoutPoint {
            x: point.x,
            y: point.y,
        }));
        layout_edges.push(identity.layout_edge(points, label));
        prepared_edges.insert(identity.into_owned(), measured.plan);
    }

    let bounds = (!layout_nodes.is_empty()).then_some(Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: solved.bounds.width,
        max_y: solved.bounds.height,
    });
    Ok(RequirementPreparedArtifact {
        prepared: GraphPrepared::from_shoal(
            RequirementDiagramLayout {
                nodes: layout_nodes,
                edges: layout_edges,
                bounds,
            },
            prepared_nodes,
            prepared_edges,
            measurement_binding,
        ),
        canonical_routes: Some(Box::new(canonical_routes)),
    })
}

fn solve<'id>(
    graph: &MeasuredGraph,
    node_ids: impl ExactSizeIterator<Item = &'id str> + Clone,
    execution: Option<&crate::LayoutExecution<'_>>,
    (capture_ranks, viewport_x_outset): (bool, f64),
    fit_width_node_outsets: &[[f64; 2]],
    work: &mut OperationLayoutWorkControl,
) -> Result<(SolvedGraph, crate::layout_frame::GraphPlacement)> {
    // Every Requirement relation has a caption. Vertical ranks need room for its height and
    // the marker while leaving a visible run of the dashed shaft.
    let default_vertical_rank_spacing = (execution
        .is_some_and(|run| run.native_family_theme().is_some())
        && !graph.edges.is_empty())
    .then_some(72.0);
    let authored_spacing = execution
        .filter(|run| {
            run.native_family_theme().is_some() || run.adaptation != LayoutAdaptation::None
        })
        .and_then(|run| run.presentation_config)
        .map(|config| RequirementConfigView::new(config).shoal_authored_spacing());
    placement::solve(
        graph,
        node_ids,
        std::iter::empty(),
        execution,
        placement::Constraints {
            allow_turn: true,
            capture_ranks,
            viewport_x_outset,
            fit_width_node_outsets,
            default_vertical_rank_spacing,
            authored_spacing,
            ..Default::default()
        },
        work,
    )
}

/// Each rank shares the width left after its measured gaps. Narrow cards keep their full width.
fn crowded_rank_widths(
    solved: &SolvedGraph,
    width: f64,
    node_outsets: &[[f64; 2]],
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<(usize, f64)>> {
    if solved.nodes.is_empty()
        || matches!(solved.direction, Direction::Left | Direction::Right)
        || solved.node_ranks.len() != solved.nodes.len()
    {
        return Ok(Vec::new());
    }
    let count = solved.nodes.len();
    work.charge_adapter(count)?;
    let card_paint = |index: usize| {
        let node = solved.nodes[index];
        let [left, right] = node_outsets.get(index).copied().unwrap_or_default();
        (node.x - left, node.x + node.width + right)
    };
    let (left, right) = (0..count).map(card_paint).fold(
        (f64::INFINITY, f64::NEG_INFINITY),
        |(left, right), (low, high)| (left.min(low), right.max(high)),
    );
    let overhang = left.max(0.0) + (solved.bounds.width - right).max(0.0);
    let width = (width - overhang).max(1.0);
    let comparisons = count
        .checked_ilog2()
        .map_or(0, |levels| levels as usize + 1);
    work.charge_adapter(work.checked_mul(count, comparisons)?)?;
    let mut cards = work.try_vec_with_capacity(count)?;
    let mut caps = work.try_vec_with_capacity(count)?;
    cards.extend(
        solved
            .nodes
            .iter()
            .enumerate()
            .map(|(i, node)| (i, node.width)),
    );
    cards.sort_unstable_by(|&(i, a), &(j, b)| {
        solved.node_ranks[i]
            .cmp(&solved.node_ranks[j])
            .then(a.total_cmp(&b))
            .then(i.cmp(&j))
    });
    for rank in cards.chunk_by(|&(i, _), &(j, _)| solved.node_ranks[i] == solved.node_ranks[j]) {
        work.charge_adapter(rank.len())?;
        let (low, high, used) = rank.iter().fold(
            (f64::INFINITY, f64::NEG_INFINITY, 0.0),
            |(low, high, used), &(index, card_width)| {
                let (left, right) = card_paint(index);
                (low.min(left), high.max(right), used + card_width)
            },
        );
        let span = high - low;
        if span <= width {
            continue;
        }
        let mut available = width - (span - used).max(0.0);
        for (small, &(index, card_width)) in rank.iter().enumerate() {
            let cap = (available / (rank.len() - small) as f64).max(1.0);
            if card_width > cap {
                caps.push((index, cap));
                available -= cap;
            } else {
                available -= card_width;
            }
        }
    }
    Ok(caps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_layout_shoal::Rect;

    #[test]
    fn a_one_sided_caption_consumes_its_actual_overhang_once() {
        for x in [0.0, 200.0] {
            let solved = SolvedGraph {
                nodes: vec![Rect {
                    x,
                    y: 0.0,
                    width: 300.0,
                    height: 60.0,
                }],
                node_ranks: vec![0],
                groups: Vec::new(),
                edges: Vec::new(),
                border_stitches: Vec::new(),
                direction: Direction::Down,
                bounds: Size {
                    width: 500.0,
                    height: 60.0,
                },
            };
            let meter = Arc::new(OperationWorkMeter::new(
                crate::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
            ));
            let mut work = OperationLayoutWorkControl::new(meter);
            assert_eq!(
                crowded_rank_widths(&solved, 404.0, &[], &mut work).unwrap(),
                [(0, 204.0)]
            );
            assert_eq!(
                crowded_rank_widths(&solved, 404.0, &[[20.0; 2]], &mut work).unwrap(),
                [(0, 184.0)]
            );
        }
    }
}
