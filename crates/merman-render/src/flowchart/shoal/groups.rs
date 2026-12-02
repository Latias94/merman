use super::{FlowchartMeasurement, FlowchartRenderModelRef, direction, direction_name, index};
use crate::Result;
use crate::flowchart::FlowchartLayoutSettings;
use crate::graph_layout::ir::{
    Direction, Endpoint, MeasuredGraph, MeasuredGroup, Side, Size, SolvedGraph, SolvedGroup,
    TitlePosition,
};
use crate::layout_frame::GraphPlacement;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{LayoutCluster, LayoutLabel};
use kurbo::Insets;
use merman_model::presentation::PresentationConfig;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::HashSet;

pub(super) struct GroupBindings<'a> {
    pub(super) declarations: Vec<usize>,
    pub(super) collapsed: Vec<usize>,
    pub(super) parents: FxHashMap<&'a str, u32>,
    pub(super) directions: Vec<Direction>,
}

/// A crossed group inherits its parent's flow. A width trial can also turn the root
/// and the authored horizontal groups. Reserve each physical axis those solves can use.
pub(super) fn bundle_faces(
    graph: &MeasuredGraph,
    fit_width: bool,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<[bool; 2]>> {
    let horizontal = |direction| matches!(direction, Direction::Left | Direction::Right);
    let root_horizontal = horizontal(graph.direction);
    let root = [!root_horizontal || fit_width, root_horizontal];
    work.charge_adapter(graph.groups.len())?;
    let mut faces = work.try_filled(graph.groups.len(), [false; 2])?;
    let mut visited = work.try_filled(graph.groups.len(), false)?;
    let mut path = work.try_vec_with_capacity(graph.groups.len())?;
    for index in 0..faces.len() {
        let mut next = Some(index);
        let mut inherited = loop {
            let Some(group) = next else { break root };
            let axes = faces[group];
            if axes[0] || axes[1] {
                break axes;
            }
            if visited[group] {
                // The solver rejects cyclic containment.
                break [true, true];
            }
            work.charge_adapter(1)?;
            visited[group] = true;
            path.push(group);
            next = graph.groups[group].parent.map(|parent| parent as usize);
        };
        for group in path.drain(..).rev() {
            if let Some(direction) = graph.groups[group].direction {
                inherited[usize::from(horizontal(direction))] = true;
            }
            faces[group] = inherited;
        }
    }
    Ok(faces)
}

fn title_position(raw: &str) -> Option<TitlePosition> {
    Some(match raw {
        "top-left" => TitlePosition::TopLeft,
        "top-center" => TitlePosition::TopCenter,
        "top-right" => TitlePosition::TopRight,
        "bottom-left" => TitlePosition::BottomLeft,
        "bottom-center" => TitlePosition::BottomCenter,
        "bottom-right" => TitlePosition::BottomRight,
        _ => return None,
    })
}

pub(super) fn measure<'a>(
    view: FlowchartRenderModelRef<'a>,
    measurement: &FlowchartMeasurement<'_>,
    config: &PresentationConfig,
    graph: &mut MeasuredGraph,
    endpoints: &mut FxHashMap<&'a str, Endpoint>,
    work: &mut OperationLayoutWorkControl,
) -> Result<GroupBindings<'a>> {
    let count = view.subgraphs.len();
    work.charge_adapter(count)?;
    let mut seen = HashSet::new();
    seen.try_reserve(count)
        .map_err(|_| work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit))?;
    let mut declarations = work.try_vec_with_capacity(count)?;
    graph.groups = work.try_vec_with_capacity(count)?;
    let mut collapsed = Vec::new();
    let mut parents = FxHashMap::default();
    let settings = &measurement.settings;
    let title_path = "flowchart.subGraphTitlePosition";
    let title_position_is_explicit = config.explicit_config_owns_path(title_path);
    let default_position = config
        .get_str(title_path)
        .and_then(title_position)
        .filter(|&position| title_position_is_explicit || at_bottom(position))
        .unwrap_or(TitlePosition::TopAuto);
    for (ordinal, group) in view.semantic.subgraphs.iter().enumerate() {
        work.charge_adapter(group.id.len())?;
        if view.collapsed_replacement(&group.id).is_some() || !seen.insert(group.id.as_str()) {
            continue;
        }
        if view.is_subgraph_collapsed(&group.id) {
            collapsed.try_reserve(1).map_err(|_| {
                work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit)
            })?;
            collapsed.push(ordinal);
            continue;
        }
        let id = index(graph.groups.len(), work)?;
        endpoints.insert(&group.id, Endpoint::Group(id));
        declarations.push(ordinal);
        let metrics =
            measurement.subgraph_title(group, ordinal, |units| work.charge_adapter(units))?;
        let title = (!super::super::flowchart_label_is_empty_for_render(
            view.subgraph_title_for_render(ordinal, group),
        ))
        .then_some(Size {
            width: metrics.width,
            height: metrics.height,
        });
        let position = group
            .metadata
            .as_ref()
            .and_then(|value| value.get("titlePosition"))
            .and_then(|value| value.as_str())
            .and_then(title_position)
            .unwrap_or(default_position);
        let padding = settings.cluster_padding;
        let title_band = padding
            + title.map_or(0.0, |size| {
                size.height
                    + settings.title_margin_top.max(0.0)
                    + settings.title_margin_bottom.max(0.0)
                    + padding
            });
        let (top, bottom) = if at_bottom(position) {
            (padding, title_band)
        } else {
            (title_band, padding)
        };
        graph.groups.push(MeasuredGroup {
            seq: index(work.checked_add(view.nodes.len(), ordinal)?, work)?,
            parent: None,
            direction: group.dir.as_deref().map(direction).transpose()?,
            padding: Insets::new(padding, top, padding, bottom),
            min_size: Size {
                width: padding * 2.0 + title.map_or(0.0, |size| size.width),
                height: top + bottom,
            },
            title,
            title_position: position,
        });
    }
    for (member, parent) in view.visible_memberships() {
        work.charge_adapter(1)?;
        if let Some(Endpoint::Group(id)) = endpoints.get(parent) {
            if parents.len() == parents.capacity() && !parents.contains_key(member) {
                parents.try_reserve(1).map_err(|_| {
                    work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit)
                })?;
            }
            parents.insert(member, *id);
        }
    }
    for (&ordinal, group) in declarations.iter().zip(&mut graph.groups) {
        group.parent = parents.get(view.subgraphs[ordinal].id.as_str()).copied();
    }
    let directions = shape_directions(graph, work)?;
    Ok(GroupBindings {
        declarations,
        collapsed,
        parents,
        directions,
    })
}

fn at_bottom(position: TitlePosition) -> bool {
    matches!(
        position,
        TitlePosition::BottomLeft | TitlePosition::BottomCenter | TitlePosition::BottomRight
    )
}

fn shape_directions(
    graph: &MeasuredGraph,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<Direction>> {
    work.charge_adapter(graph.groups.len())?;
    let mut resolved = work.try_vec_with_capacity(graph.groups.len())?;
    resolved.extend(graph.groups.iter().map(|group| group.direction));
    let mut visited = work.try_filled(resolved.len(), false)?;
    let mut path = work.try_vec_with_capacity(resolved.len())?;
    for start in 0..resolved.len() {
        let mut next = Some(start);
        let direction = loop {
            let Some(group) = next else {
                break graph.direction;
            };
            if let Some(dir) = resolved[group] {
                break dir;
            }
            if visited[group] {
                break graph.direction;
            }
            work.charge_adapter(1)?;
            visited[group] = true;
            path.push(group);
            next = graph.groups[group].parent.map(|parent| parent as usize);
        };
        for group in path.drain(..) {
            resolved[group] = Some(direction);
        }
    }
    let mut directions = work.try_vec_with_capacity(resolved.len())?;
    directions.extend(
        resolved
            .into_iter()
            .map(|dir| dir.unwrap_or(graph.direction)),
    );
    Ok(directions)
}

pub(super) fn project(
    declarations: &[usize],
    solved: Vec<SolvedGroup>,
    model: FlowchartRenderModelRef<'_>,
    settings: &FlowchartLayoutSettings,
) -> (Vec<LayoutCluster>, FxHashSet<String>) {
    let mut struck_group_titles = FxHashSet::default();
    let clusters = declarations
        .iter()
        .zip(solved)
        .map(|(&ordinal, geometry)| {
            let group = &model.subgraphs[ordinal];
            let center = geometry.rect.center();
            if geometry.title_struck {
                struck_group_titles.insert(group.id.clone());
            }
            LayoutCluster {
                id: group.id.clone(),
                x: center.x,
                y: center.y,
                width: geometry.rect.width,
                height: geometry.rect.height,
                diff: 0.0,
                offset_y: 0.0,
                title: model.subgraph_title_for_render(ordinal, group).to_owned(),
                title_label: geometry.title.unwrap_or(LayoutLabel {
                    x: center.x,
                    y: center.y,
                    width: 0.0,
                    height: 0.0,
                }),
                requested_dir: group.dir.clone(),
                effective_dir: direction_name(geometry.direction).into(),
                padding: settings.cluster_padding,
                title_margin_top: settings.title_margin_top,
                title_margin_bottom: settings.title_margin_bottom,
            }
        })
        .collect();
    (clusters, struck_group_titles)
}

pub(super) fn protect_agentflow_titles(
    graph: &mut MeasuredGraph,
    solved: &SolvedGraph,
    solve: impl FnOnce(
        &MeasuredGraph,
        &mut OperationLayoutWorkControl,
    ) -> Result<(SolvedGraph, GraphPlacement)>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<(SolvedGraph, GraphPlacement)>> {
    if solved.border_stitches.is_empty() {
        return Ok(None);
    }
    let pressure = agentflow_title_pressure(solved, work)?;
    let mut changed = false;
    for ((group, placed), &pressed) in graph.groups.iter_mut().zip(&solved.groups).zip(&pressure) {
        work.charge_adapter(0)?;
        if pressed
            && group.title_position == TitlePosition::TopAuto
            && let Some(title) = &placed.title
        {
            // Reserve the opposite shoulder so the return can keep its own approach.
            group.title_position = if title.x >= placed.rect.center().x {
                TitlePosition::TopLeft
            } else {
                TitlePosition::TopRight
            };
            changed = true;
        }
    }
    if !changed {
        return Ok(None);
    }
    let (candidate, placement) = solve(graph, work)?;
    let remaining = agentflow_title_pressure(&candidate, work)?;
    let improved = remaining != pressure
        && remaining
            .iter()
            .zip(&pressure)
            .all(|(&after, &before)| !after || before)
        && candidate
            .groups
            .iter()
            .zip(&solved.groups)
            .all(|(after, before)| !after.title_struck || before.title_struck);
    Ok(improved.then_some((candidate, placement)))
}

fn agentflow_title_pressure(
    solved: &SolvedGraph,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<bool>> {
    let pitch = merman_layout_shoal::Spacing::default().port_pitch;
    work.charge_adapter(work.checked_add(solved.groups.len(), solved.border_stitches.len())?)?;
    let mut pressure = work.try_vec_with_capacity(solved.groups.len())?;
    pressure.extend(solved.groups.iter().map(|group| group.title_struck));
    let mut lanes = work.try_vec_with_capacity(solved.border_stitches.len())?;
    for stitch in &solved.border_stitches {
        work.charge_adapter(0)?;
        if stitch.side != Side::Top || solved.groups[stitch.group as usize].title.is_none() {
            continue;
        }
        let points = &solved.edges[stitch.edge].points;
        let port = points[stitch.point];
        let (Some(before), Some(after)) = (
            stitch.point.checked_sub(1).and_then(|i| points.get(i)),
            points.get(stitch.point + 1),
        ) else {
            continue;
        };
        if (before.y > port.y) != (after.y > port.y) {
            lanes.push((stitch.group as usize, port.x, after.y > port.y));
        }
    }
    let levels = lanes.len().checked_ilog2().unwrap_or(0) as usize + 1;
    work.charge_adapter(work.checked_mul(lanes.len(), levels)?)?;
    lanes.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    for pair in lanes.windows(2) {
        work.charge_adapter(0)?;
        let (group, a, enters) = pair[0];
        let (peer, b, peer_enters) = pair[1];
        if group == peer && enters != peer_enters && b - a < pitch {
            let title = solved.groups[group].title.as_ref().expect("title lane");
            if (a.midpoint(b) - title.x).abs() <= title.width / 2.0 + pitch {
                pressure[group] = true;
            }
        }
    }
    Ok(pressure)
}
