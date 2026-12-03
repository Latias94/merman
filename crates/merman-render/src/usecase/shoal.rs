use super::UsecaseDiagramLayout;
use crate::graph_layout::canonical::{CanonicalRoutes, CaptionClearance};
use crate::graph_layout::contour::{ShapePortProfile, shoal_contour, usecase_actor};
use crate::graph_layout::ir::{
    Direction, Endpoint, MeasuredEdge, MeasuredGraph, MeasuredGroup, MeasuredNode, Side, Size,
    SolvedEdge, SolvedGroup, TitlePosition,
};
use crate::graph_layout::placement::layered as placement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{Bounds, LayoutLabel, LayoutPoint};
use crate::{Error, LayoutExecution, Result};
use kurbo::{Insets, Rect};
use merman_layout_shoal::geom::{Bounds as ShoalBounds, Bvh, BvhEntry};
use merman_model::families::usecase::{UsecaseDiagramModel, UsecaseNodeKind};
use merman_render_graph::usecase::{
    UsecaseLabelPlan, UsecaseMeasured, configured_usecase_spacing,
    layout::{edge as layout_edge, node as layout_node},
    package_tab_geometry, package_tab_size, usecase_diagram_padding,
};
use rustc_hash::FxHashMap;
use serde_json::Value;
use std::collections::HashMap;
use std::ops::ControlFlow::Continue;

const BOUNDARY_PADDING: f64 = 20.0;

#[derive(Debug)]
pub(super) struct UsecaseCanonicalLayout {
    pub(super) titles: HashMap<String, (LayoutLabel, bool)>,
    pub(super) boundary_order: Vec<(usize, usize)>,
    pub(super) panel_captions: Vec<Option<usize>>,
}

fn dimensions(label: &UsecaseLabelPlan) -> (f64, f64) {
    (label.metrics.width, label.metrics.height)
}

fn label_size(label: &UsecaseLabelPlan) -> Option<Size> {
    let (width, height) = dimensions(label);
    (width > 0.0 && height > 0.0).then_some(Size { width, height })
}

fn group_index(endpoint: Endpoint) -> Option<u32> {
    match endpoint {
        Endpoint::Node(_) => None,
        Endpoint::Group(index) => Some(index),
    }
}

fn set_parent(slot: &mut Option<u32>, group: u32, id: &str) -> Result<()> {
    if slot.is_some_and(|existing| existing != group) {
        return Err(Error::InvalidModel {
            message: format!("Usecase endpoint {id} belongs to more than one boundary"),
        });
    }
    *slot = Some(group);
    Ok(())
}

fn boundary_paint_order(
    groups: &[SolvedGroup],
    plan_indices: &[usize],
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<(usize, usize)>> {
    work.charge_adapter(work.checked_mul(groups.len(), 3)?)?;
    let mut children = work.try_filled(groups.len(), Vec::new())?;
    let mut order = work.try_vec_with_capacity(groups.len())?;
    for (index, group) in groups.iter().enumerate() {
        work.charge_adapter(0)?;
        if let Some(parent) = group.parent {
            work.try_reserve_vec(&mut children[parent as usize], 1)?;
            children[parent as usize].push((index, plan_indices[index]));
        } else {
            order.push((index, plan_indices[index]));
        }
    }
    let mut next = 0;
    while let Some(&(parent, _)) = order.get(next) {
        work.charge_adapter(0)?;
        order.extend_from_slice(&children[parent]);
        next += 1;
    }
    Ok(order)
}

fn panel_captions(
    groups: &[SolvedGroup],
    edges: &[SolvedEdge],
    boundary_order: &[(usize, usize)],
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<Option<usize>>> {
    if groups.is_empty() {
        return Ok(Vec::new());
    }
    work.charge_adapter(edges.len())?;
    if !edges.iter().any(|edge| edge.label.is_some()) {
        return Ok(Vec::new());
    }
    work.charge_adapter(work.checked_add(groups.len(), edges.len())?)?;
    let mut panels = work.try_vec_with_capacity(groups.len())?;
    for (paint_index, &(group, _)) in boundary_order.iter().enumerate() {
        work.charge_adapter(0)?;
        let rect = groups[group].rect;
        panels.push((
            Rect::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height),
            paint_index,
        ));
    }
    let panels = Bvh::build_controlled(
        panels,
        |(panel, _)| ShoalBounds {
            x: [panel.x0, panel.x1],
            y: [panel.y0, panel.y1],
        },
        work,
    )
    .map_err(|error| work.map_shoal_error(error))?;
    let mut captions = work.try_vec_with_capacity(edges.len())?;
    for edge in edges {
        work.charge_adapter(0)?;
        let mut panel = None;
        if let Some(label) = &edge.label {
            let ink = Rect::from_center_size((label.x, label.y), (label.width, label.height));
            let _ = panels.visit(|entry| -> Result<_> {
                work.charge_adapter(1)?;
                Ok(match entry {
                    BvhEntry::Node(bounds) => {
                        let [left, right] = bounds.x;
                        let [top, bottom] = bounds.y;
                        Continue(Rect::new(left, top, right, bottom).intersect(ink).area() > 0.0)
                    }
                    BvhEntry::Item((bounds, paint_index)) => {
                        if bounds.intersect(ink).area() > 0.0 {
                            let priority = (bounds.contains(ink.center()), *paint_index);
                            if panel.is_none_or(|current| priority > current) {
                                panel = Some(priority);
                            }
                        }
                        Continue(true)
                    }
                })
            })?;
        }
        captions.push(panel.map(|(_, paint_index)| paint_index));
    }
    Ok(captions)
}

pub(super) fn layout(
    model: &UsecaseDiagramModel,
    config: &Value,
    measured: &UsecaseMeasured,
    execution: Option<&LayoutExecution<'_>>,
    work: &mut OperationLayoutWorkControl,
) -> Result<(
    UsecaseDiagramLayout,
    UsecaseCanonicalLayout,
    CanonicalRoutes,
)> {
    let plans = &measured.nodes;
    let edge_plans = &measured.edges;
    work.charge_adapter(work.checked_add(plans.len(), model.nodes.len())?)?;
    let direction = match model.direction.as_str() {
        "LR" => Direction::Right,
        "RL" => Direction::Left,
        "BT" => Direction::Up,
        _ => Direction::Down,
    };
    let (face, perpendicular) = match direction {
        Direction::Up | Direction::Down => (Side::Top, Side::Left),
        Direction::Left | Direction::Right => (Side::Left, Side::Top),
    };
    let node_spacing = configured_usecase_spacing(config, "nodeSpacing");
    let rank_spacing = configured_usecase_spacing(config, "rankSpacing");
    let routing = measured.canonical_route_style(config).routing_style();
    let mut graph = MeasuredGraph {
        direction,
        routing,
        node_spacing,
        rank_spacing,
        component_spacing: node_spacing.max(rank_spacing),
        inherit_crossed_group_direction: false,
        nodes: work.try_vec_with_capacity(plans.len())?,
        groups: work.try_vec_with_capacity(model.boundaries.len())?,
        edges: work.try_vec_with_capacity(edge_plans.len())?,
    };
    let mut endpoints: FxHashMap<_, _> = work.try_hash_map(plans.len())?;
    let mut actors = HashMap::new();
    for node in model
        .nodes
        .iter()
        .filter(|node| node.kind == UsecaseNodeKind::Actor)
    {
        actors
            .try_reserve(1)
            .map_err(|_| work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit))?;
        actors.insert(node.id.as_str(), node.actor_type);
    }
    let mut profiles = work.try_vec_with_capacity(plans.len())?;
    let mut node_ids = work.try_vec_with_capacity(plans.len())?;
    let fit_width = execution.is_some_and(|e| e.adaptation == crate::LayoutAdaptation::FitWidth);
    let mut node_outsets = if fit_width {
        work.try_vec_with_capacity(plans.len())?
    } else {
        Vec::new()
    };
    let mut boundary_plans = work.try_vec_with_capacity(model.boundaries.len())?;
    let index = |len: usize, work: &OperationLayoutWorkControl| {
        u32::try_from(len).map_err(|_| Error::from(work.record_arithmetic_overflow()))
    };
    let title_margin = config
        .pointer("/flowchart/subGraphTitleMargin/top")
        .and_then(Value::as_f64)
        .filter(|margin| margin.is_finite() && *margin >= 0.0)
        .unwrap_or_default();
    for (plan_index, plan) in plans.iter().enumerate() {
        work.charge_adapter(0)?;
        let seq = index(plan_index, work)?;
        let endpoint = if plan.is_boundary {
            let group = Endpoint::Group(index(graph.groups.len(), work)?);
            boundary_plans.push(plan_index);
            let title = if plan.package {
                let (width, height) = package_tab_size(&plan.label);
                Some(Size { width, height })
            } else {
                label_size(&plan.label)
            };
            let title_band = title.map_or(0.0, |title| title.height + title_margin);
            graph.groups.push(MeasuredGroup {
                seq,
                parent: None,
                direction: None,
                padding: Insets::new(
                    BOUNDARY_PADDING,
                    2.0 * BOUNDARY_PADDING + title_band,
                    BOUNDARY_PADDING,
                    BOUNDARY_PADDING,
                ),
                min_size: Size {
                    width: plan.width,
                    height: plan.height,
                },
                title,
                title_position: if plan.package {
                    TitlePosition::TopLeft
                } else {
                    TitlePosition::TopAuto
                },
            });
            group
        } else {
            let node = Endpoint::Node(index(graph.nodes.len(), work)?);
            let (profile, size, anchor_y) = if let Some(&variant) = actors.get(plan.id.as_str()) {
                let actor = super::actor::ActorPlacement::canonical(plan, variant);
                (
                    usecase_actor(
                        variant,
                        actor.placement,
                        actor.caption_contact_size,
                        plan.stereotype.as_ref().map(dimensions),
                    ),
                    actor.layout_size,
                    Some(actor.anchor_y),
                )
            } else {
                let profile = if plan.ellipse {
                    ShapePortProfile::ellipse(plan.width, plan.height)
                } else {
                    ShapePortProfile::rectangle(plan.width, plan.height)
                };
                (
                    profile,
                    Size {
                        width: plan.width,
                        height: plan.height,
                    },
                    None,
                )
            };
            graph.nodes.push(MeasuredNode {
                size,
                contour: shoal_contour(&profile, size),
                seq,
                parent: None,
                port_span: Some(profile.port_span(face)),
                perpendicular_port_span: Some(profile.port_span(perpendicular)),
                anchor_y,
            });
            node_ids.push(plan.id.as_str());
            profiles.push(profile);
            if fit_width {
                node_outsets.push([plan.stroke_outset(); 2]);
            }
            node
        };
        endpoints.insert(plan.id.as_str(), endpoint);
    }
    let endpoint = |id: &str| {
        endpoints
            .get(id)
            .copied()
            .ok_or_else(|| Error::InvalidModel {
                message: format!("missing Usecase endpoint {id}"),
            })
    };
    let group = |id: &str| {
        group_index(endpoint(id)?).ok_or_else(|| Error::InvalidModel {
            message: format!("invalid Usecase boundary {id}"),
        })
    };
    for plan in plans {
        if let Some(parent) = &plan.parent {
            work.charge_adapter(1)?;
            let parent = group(parent)?;
            let slot = match endpoint(&plan.id)? {
                Endpoint::Node(node) => &mut graph.nodes[node as usize].parent,
                Endpoint::Group(node) => &mut graph.groups[node as usize].parent,
            };
            set_parent(slot, parent, &plan.id)?;
        }
    }
    for boundary in &model.boundaries {
        work.charge_adapter(boundary.members.len().saturating_add(1))?;
        let parent = group(&boundary.id)?;
        for id in &boundary.members {
            work.charge_adapter(0)?;
            let slot = match endpoint(id)? {
                Endpoint::Node(node) => &mut graph.nodes[node as usize].parent,
                Endpoint::Group(node) => &mut graph.groups[node as usize].parent,
            };
            set_parent(slot, parent, id)?;
        }
    }
    work.charge_adapter(edge_plans.len())?;
    let mut edge_shaft_widths = work.try_vec_with_capacity(edge_plans.len())?;
    for plan in edge_plans {
        work.charge_adapter(0)?;
        edge_shaft_widths.push(plan.stroke_width());
        let marker = |start| {
            measured
                .marker_for_edge(plan, start)
                .map_or_else(Default::default, |marker| marker.metrics())
        };
        graph.edges.push(MeasuredEdge {
            source: endpoint(&plan.source)?,
            target: endpoint(&plan.target)?,
            min_rank_span: index(plan.minlen.max(1), work)?,
            weight: 1.0,
            label: plan.label.as_ref().and_then(label_size),
            start_label: None,
            end_label: None,
            start_marker: marker(true),
            end_marker: marker(false),
        });
    }
    let (mut solved, placement) = placement::solve(
        &graph,
        node_ids.iter().copied(),
        boundary_plans.iter().map(|&index| plans[index].id.as_str()),
        execution,
        placement::Constraints {
            edge_shaft_widths: &edge_shaft_widths,
            allow_turn: true,
            flush_top_left_titles: true,
            viewport_x_outset: usecase_diagram_padding(config)
                + execution.map_or(0.0, LayoutExecution::canvas_padding),
            fit_width_node_outsets: &node_outsets,
            ..Default::default()
        },
        work,
    )?;
    let boundary_order = boundary_paint_order(&solved.groups, &boundary_plans, work)?;
    let panel_captions = panel_captions(&solved.groups, &solved.edges, &boundary_order, work)?;
    work.charge_adapter(work.checked_add(plans.len(), edge_plans.len())?)?;
    let mut nodes = work.try_vec_with_capacity(plans.len())?;
    let mut titles = work.try_hash_map(solved.groups.len())?;
    for plan in plans {
        work.charge_adapter(plan.id.len())?;
        let rect = match endpoint(&plan.id)? {
            Endpoint::Node(node) => solved.nodes[node as usize],
            Endpoint::Group(group) => {
                let group = &mut solved.groups[group as usize];
                if let Some(title) = &mut group.title {
                    titles.insert(plan.id.clone(), (title.clone(), group.title_struck));
                    if plan.package {
                        // The drawn tab reaches the outer border above the placed title.
                        let (left, width, height) = package_tab_geometry(
                            group.rect.x,
                            group.rect.y,
                            group.rect.width,
                            &plan.label,
                            Some(title),
                        );
                        *title = LayoutLabel {
                            x: left + width / 2.0,
                            y: group.rect.y + height / 2.0,
                            width,
                            height,
                        };
                    }
                }
                group.rect
            }
        };
        let center = rect.center();
        nodes.push(layout_node(
            plan,
            center.x,
            center.y,
            rect.width,
            rect.height,
        ));
    }
    let mut routes = CanonicalRoutes::from_solved(
        &graph,
        &solved,
        &profiles,
        |_| 0.0,
        edge_plans.iter().map(|plan| plan.id.as_str()),
        CaptionClearance::Avoid,
        work,
    )?;
    routes.placement = placement;
    let mut edges = work.try_vec_with_capacity(edge_plans.len())?;
    for (plan, edge) in edge_plans.iter().zip(solved.edges) {
        let strings = work.checked_add(
            plan.id.len(),
            work.checked_add(plan.source.len(), plan.target.len())?,
        )?;
        work.charge_adapter(work.checked_add(strings, edge.points.len())?)?;
        let mut points = work.try_vec_with_capacity(edge.points.len())?;
        points.extend(
            edge.points
                .into_iter()
                .map(|p| LayoutPoint { x: p.x, y: p.y }),
        );
        let mut projected = layout_edge(plan, points, edge.label);
        projected.from_cluster = group_index(endpoint(&plan.source)?).map(|_| plan.source.clone());
        projected.to_cluster = group_index(endpoint(&plan.target)?).map(|_| plan.target.clone());
        edges.push(projected);
    }
    let bounds = (!nodes.is_empty()).then_some(Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: solved.bounds.width,
        max_y: solved.bounds.height,
    });
    Ok((
        UsecaseDiagramLayout {
            nodes,
            edges,
            bounds,
        },
        UsecaseCanonicalLayout {
            titles,
            boundary_order,
            panel_captions,
        },
        routes,
    ))
}
