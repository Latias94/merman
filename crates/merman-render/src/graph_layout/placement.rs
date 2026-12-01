mod anchors;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-class",
    feature = "diagram-er",
    feature = "diagram-flowchart",
    feature = "diagram-requirement",
    feature = "diagram-state",
    feature = "diagram-swimlane",
    feature = "diagram-usecase"
))]
pub(crate) mod layered;

use super::ir::{Direction, MeasuredGraph, Point, Size, SolvedGraph};
use super::shoal_bridge::{NodeHint, OrderHint};
#[cfg(any(
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-state"
))]
use crate::layout_frame::GraphPlacement;
use crate::layout_frame::{FrameDirection, ShoalFrameNode, ShoalFrameNodes};
use crate::layout_work::OperationLayoutWorkControl;
use crate::{Error, LayoutExecution, Result, ShoalLayoutFrame};
#[cfg(any(
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-state"
))]
use crate::{LayoutAdaptation, LayoutAdaptationObservation};
use rustc_hash::FxHashMap;
#[cfg(any(
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-state",
    all(test, feature = "diagram-flowchart")
))]
use std::sync::Arc;

fn previous_frame<'a>(execution: &'a LayoutExecution<'_>) -> Option<&'a ShoalLayoutFrame> {
    let family = execution.family_id().as_str();
    execution
        .previous_shoal_frame
        .as_deref()
        .filter(|frame| frame.family == family && !frame.nodes.is_empty())
}

#[cfg(any(
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-state"
))]
pub(crate) fn previous_order_hints<'id>(
    graph: &MeasuredGraph,
    nodes: impl ExactSizeIterator<Item = &'id str> + Clone,
    groups: impl ExactSizeIterator<Item = &'id str>,
    execution: &LayoutExecution<'_>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<Option<NodeHint>>> {
    let Some(previous) = previous_frame(execution) else {
        return Ok(Vec::new());
    };
    if nodes.len() != graph.nodes.len() || groups.len() != graph.groups.len() {
        return Err(Error::InvalidModel {
            message: "Shoal frame identities do not match the measured graph".into(),
        });
    }
    hints(graph, nodes, groups, previous, None, work)
}

#[cfg(any(
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-state"
))]
pub(crate) fn placement_for_solved<'id>(
    graph: &MeasuredGraph,
    solved: &SolvedGraph,
    node_ids: impl ExactSizeIterator<Item = &'id str>,
    group_ids: impl ExactSizeIterator<Item = &'id str>,
    execution: &LayoutExecution<'_>,
    work: &mut OperationLayoutWorkControl,
) -> Result<GraphPlacement> {
    let frame = if execution.capture_shoal_frame {
        Some(Arc::new(frame(
            graph,
            solved,
            node_ids,
            group_ids,
            execution.family_id().as_str(),
            None,
            work,
        )?))
    } else {
        None
    };
    Ok(GraphPlacement {
        adaptation: (execution.adaptation == LayoutAdaptation::FitWidth).then(|| {
            LayoutAdaptationObservation::fit_width(execution.container_width, solved.bounds.width)
        }),
        frame,
    })
}

fn hints<'id>(
    graph: &MeasuredGraph,
    nodes: impl ExactSizeIterator<Item = &'id str> + Clone,
    groups: impl ExactSizeIterator<Item = &'id str>,
    previous: &ShoalLayoutFrame,
    anchors: Option<&anchors::Components>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<Option<NodeHint>>> {
    let comparisons = previous.nodes.len().ilog2() as usize + 1;
    work.charge_adapter(work.checked_mul(nodes.len(), comparisons)?)?;
    work.charge_adapter(previous.groups.len())?;
    let mut previous_groups: FxHashMap<_, _> = work.try_hash_map(previous.groups.len())?;
    for (index, id) in previous.groups.iter().enumerate() {
        work.charge_adapter(id.len())?;
        previous_groups.insert(id.as_str(), index);
    }
    let mut parents = work.try_vec_with_capacity(groups.len())?;
    for id in groups {
        work.charge_adapter(id.len())?;
        parents.push(previous_groups.get(id).copied());
    }
    let matching = anchors
        .map(|anchors| anchors.matches(nodes.clone(), previous, work))
        .transpose()?;
    let mut hints = work.try_vec_with_capacity(nodes.len())?;
    for (index, (id, measured)) in nodes.zip(&graph.nodes).enumerate() {
        work.charge_adapter(id.len())?;
        let hint = previous.nodes.get(id).and_then(|node| {
            let same_parent = match (measured.parent, node.parent) {
                (None, None) => true,
                (Some(group), Some(previous_group)) => {
                    parents[group as usize] == Some(previous_group as usize)
                }
                _ => false,
            };
            same_parent.then(|| NodeHint {
                order: OrderHint {
                    rank: i32::try_from(node.rank).unwrap_or(i32::MAX),
                    cross_key: node.cross_key,
                },
                direction: Direction::from(node.direction),
                position: anchors
                    .zip(node.position)
                    .filter(|_| matching.as_ref().is_some_and(|matching| matching[index]))
                    .map(|(anchors, position)| {
                        (
                            merman_layout_shoal::PositionHint {
                                center: Point {
                                    x: position.x,
                                    y: position.y,
                                },
                                size: Size {
                                    width: position.width,
                                    height: position.height,
                                },
                                incident_signature: Some(position.incident_signature.bits()),
                            },
                            anchors.signature(index),
                        )
                    }),
            })
        });
        hints.push(hint);
    }
    Ok(hints)
}

fn frame<'id>(
    graph: &MeasuredGraph,
    solved: &SolvedGraph,
    node_ids: impl ExactSizeIterator<Item = &'id str>,
    group_ids: impl ExactSizeIterator<Item = &'id str>,
    family: &str,
    anchors: Option<anchors::Components>,
    work: &mut OperationLayoutWorkControl,
) -> Result<ShoalLayoutFrame> {
    if solved.node_ranks.len() != node_ids.len() {
        return Err(Error::InvalidModel {
            message: "Shoal omitted the requested node ranks".into(),
        });
    }
    let comparisons = node_ids.len().checked_ilog2().unwrap_or(0) as usize + 1;
    work.charge_adapter(work.checked_mul(node_ids.len(), comparisons)?)?;
    let mut groups = work.try_vec_with_capacity(group_ids.len())?;
    for id in group_ids {
        groups.push(copy_frame_id(id, work)?);
    }
    let mut nodes = work.try_vec_with_capacity(node_ids.len())?;
    let positions = anchors
        .map(|anchors| anchors.positions(&solved.nodes, work))
        .transpose()?;
    for (index, ((id, measured), (&rank, rect))) in node_ids
        .zip(&graph.nodes)
        .zip(solved.node_ranks.iter().zip(&solved.nodes))
        .enumerate()
    {
        let id = copy_frame_id(id, work)?;
        let direction = measured.parent.map_or(solved.direction, |index| {
            solved.groups[index as usize].direction
        });
        let center = rect.center();
        let cross_key = match direction {
            Direction::Down | Direction::Up => center.x,
            Direction::Right | Direction::Left => center.y,
        };
        nodes.push((
            id,
            ShoalFrameNode {
                parent: measured.parent,
                rank,
                cross_key,
                direction: direction.into(),
                position: positions.as_ref().map(|positions| positions[index]),
            },
        ));
    }
    let nodes = ShoalFrameNodes::from_entries(nodes).ok_or_else(|| Error::InvalidModel {
        message: "duplicate Shoal preview node ID".into(),
    })?;
    Ok(ShoalLayoutFrame {
        family: copy_frame_id(family, work)?,
        groups,
        nodes,
        scratch: None,
    })
}

fn copy_frame_id(id: &str, work: &mut OperationLayoutWorkControl) -> Result<String> {
    work.charge_adapter(id.len())?;
    work.try_string(id)
}

impl From<FrameDirection> for Direction {
    fn from(direction: FrameDirection) -> Self {
        match direction {
            FrameDirection::Down => Self::Down,
            FrameDirection::Up => Self::Up,
            FrameDirection::Left => Self::Left,
            FrameDirection::Right => Self::Right,
        }
    }
}

impl From<Direction> for FrameDirection {
    fn from(direction: Direction) -> Self {
        match direction {
            Direction::Down => Self::Down,
            Direction::Up => Self::Up,
            Direction::Left => Self::Left,
            Direction::Right => Self::Right,
        }
    }
}

#[cfg(all(test, feature = "diagram-flowchart"))]
#[test]
fn flat_preview_reuses_scratch_only_from_its_in_memory_frame() {
    use crate::environment::RenderEnvironment;
    use crate::{LayoutOptions, RenderResourcePolicy, ResourceLimitId};
    use merman_core::{MermaidEngine, ParseOptions};

    let parse = |source| {
        MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation()
    };
    let before = parse(
        "---\nconfig:\n  layout: shoal\n---\nflowchart TB\nA --> B --> C --> D --> E --> F\nX --> Y",
    );
    let after = parse(
        "---\nconfig:\n  layout: shoal\n---\nflowchart TB\nA --> B --> C --> D --> E --> F\nX[Edited] --> Y",
    );
    let render = |parsed, policy, previous| {
        let session = RenderEnvironment::deterministic()
            .with_resource_policy(policy)
            .begin_session()
            .unwrap();
        let options = LayoutOptions::default().with_shoal_layout_frame(previous);
        let svg = crate::family::prepare(parsed, &options, session)
            .unwrap()
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let frame = svg.shoal_layout_frame().unwrap();
        let (svg, report) = svg.into_completion().into_output_and_report();
        (svg, frame, report.session_report().layout_work_units())
    };

    let interactive = RenderResourcePolicy::interactive();
    let (_, first, _) = render(&before, interactive, None);
    let (_, independent, _) = render(&before, interactive, None);
    assert!(!Arc::ptr_eq(
        first.scratch.as_ref().unwrap(),
        independent.scratch.as_ref().unwrap(),
    ));
    let wire = serde_json::to_value(&*first).unwrap();
    assert!(!wire.as_object().unwrap().contains_key("scratch"));
    let decoded = Arc::new(serde_json::from_value::<ShoalLayoutFrame>(wire).unwrap());
    assert_eq!(first, decoded);
    assert!(decoded.scratch.is_none());

    let constrained = RenderResourcePolicy::constrained();
    let mut restricted = interactive;
    let limit = ResourceLimitId::MaxLayoutWorkUnits;
    restricted
        .apply_limit(limit, constrained.value(limit).unwrap())
        .unwrap();
    for policy in [constrained, restricted] {
        let (_, next, _) = render(&after, policy, Some(first.clone()));
        assert!(next.scratch.is_none());
    }

    let (cold, cold_frame, cold_work) = render(&after, interactive, Some(decoded));
    let (warm, warm_frame, warm_work) = render(&after, interactive, Some(first.clone()));
    assert_eq!(warm, cold);
    assert_eq!(warm_frame, cold_frame);
    assert!(warm_work < cold_work, "{warm_work} >= {cold_work}");
    assert!(first.take_scratch().is_none());
}
