use super::super::grid::{AxisSizes, separator_expansion_base, set_axis_size};
use super::super::{GridCoord, NodeLayout, charge_sort_work};
use super::bounds::{RawBounds, raw_group_bounds_batch_with_feedback};
use super::layout_work_allocation_failed;
use super::members::group_member_indices;
use crate::error::Result;
use crate::graph::model::{AsciiGraph, GraphDirection};
use crate::graph::topology::GraphGroupTopology;
use crate::operation::AsciiExecution;
use crate::options::GraphLayoutPolicy;
use crate::resource::ResourceContext;
use merman_model::OperationPhase;

/// One visibly empty cell separates unrelated frames and their contents.
#[cfg(test)]
const COMPOUND_READING_GUTTER: isize = 1;

#[derive(Clone, Copy)]
struct GridBounds {
    x: usize,
    y: usize,
    right: usize,
    bottom: usize,
}

impl GridBounds {
    fn for_node(coord: GridCoord, resources: &ResourceContext) -> Result<Self> {
        Ok(Self {
            x: coord.x,
            y: coord.y,
            right: resources.checked_grid_add(coord.x, 2)?,
            bottom: resources.checked_grid_add(coord.y, 2)?,
        })
    }

    fn include(&mut self, other: Self) {
        self.x = self.x.min(other.x);
        self.y = self.y.min(other.y);
        self.right = self.right.max(other.right);
        self.bottom = self.bottom.max(other.bottom);
    }
}

struct GroupEnvelope {
    members: Vec<usize>,
    grid: GridBounds,
    canvas: RawBounds,
    gutter: (isize, isize),
}

#[derive(Clone, Copy)]
struct SpacingItem {
    grid: GridBounds,
    canvas: RawBounds,
}

impl SpacingItem {
    fn start(self, horizontal: bool) -> (usize, isize) {
        if horizontal {
            (self.grid.x, self.canvas.x)
        } else {
            (self.grid.y, self.canvas.y)
        }
    }

    fn end(self, horizontal: bool) -> (usize, isize) {
        if horizontal {
            (self.grid.right, self.canvas.right)
        } else {
            (self.grid.bottom, self.canvas.bottom)
        }
    }
}

/// Convert measured frame overhang into shared axis dimensions before final projection. A
/// constraint expands the separator band, so both member nodes and all containing frames move
/// together. The existing ranking and group membership remain the placement authority.
#[allow(clippy::too_many_arguments)]
pub(in crate::graph::layout) fn reserve_compound_axis_spacing(
    graph: &AsciiGraph,
    nodes: &[NodeLayout],
    topology: &GraphGroupTopology<'_>,
    policy: &GraphLayoutPolicy,
    demand: &crate::graph::demand::SceneDemand<'_>,
    feedback: &super::super::LayoutFeedback,
    column_widths: &mut AxisSizes,
    row_heights: &mut AxisSizes,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    resources.transaction(|resources| {
        reserve_compound_axis_spacing_inner(
            graph,
            nodes,
            topology,
            policy,
            demand,
            feedback,
            column_widths,
            row_heights,
            resources,
            execution,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn reserve_compound_axis_spacing_inner(
    graph: &AsciiGraph,
    nodes: &[NodeLayout],
    topology: &GraphGroupTopology<'_>,
    policy: &GraphLayoutPolicy,
    demand: &crate::graph::demand::SceneDemand<'_>,
    feedback: &super::super::LayoutFeedback,
    column_widths: &mut AxisSizes,
    row_heights: &mut AxisSizes,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Layout)?;
    resources.charge_layout_work(graph.groups.len())?;
    let mut envelopes = Vec::new();
    envelopes
        .try_reserve(graph.groups.len())
        .map_err(|_| layout_work_allocation_failed())?;
    let group_bounds = raw_group_bounds_batch_with_feedback(
        graph, nodes, topology, policy, feedback, resources, execution,
    )?;
    let mut membership_resources = resources.clone();
    for (group_index, group) in graph.groups.iter().enumerate() {
        execution.checkpoint_loop(OperationPhase::Layout, group_index)?;
        let members = group_member_indices(topology, group_index, &mut membership_resources)?;
        let Some(first) = members.first().and_then(|index| nodes.get(*index)) else {
            // Zero-node subtrees are packed as complete physical envelopes in their immediate
            // scopes by raw_group_bounds_batch. They have no node bands to expand; every anchored
            // parent includes their full overhang in its own axis-separator requirements.
            continue;
        };
        let mut grid = GridBounds::for_node(first.grid, resources)?;
        resources.charge_layout_work(members.len())?;
        for (member_index, index) in members.iter().copied().enumerate() {
            execution.checkpoint_loop(OperationPhase::Layout, member_index)?;
            if let Some(node) = nodes.get(index) {
                grid.include(GridBounds::for_node(node.grid, resources)?);
            }
        }
        let Some(canvas) = group_bounds.get(group_index).copied().flatten() else {
            continue;
        };
        envelopes.push(GroupEnvelope {
            members,
            grid,
            canvas,
            gutter: demand.group_clearance(&group.id, !group.wrap_title, resources)?,
        });
    }

    reserve_envelope_spacing(
        &envelopes,
        nodes,
        graph.direction,
        column_widths,
        row_heights,
        resources,
        execution,
    )
}

/// Admit one finite envelope comparison pass before applying either shared-axis result.
#[allow(clippy::too_many_arguments)]
fn reserve_envelope_spacing(
    envelopes: &[GroupEnvelope],
    nodes: &[NodeLayout],
    direction: GraphDirection,
    column_widths: &mut AxisSizes,
    row_heights: &mut AxisSizes,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    let mut column_requirements = AxisSizes::default();
    let mut row_requirements = AxisSizes::default();
    if envelopes.is_empty() {
        return Ok(());
    }
    let mut compare = |before: SpacingItem, after: SpacingItem, gutter| {
        reserve_pair_spacing(
            before.grid,
            before.canvas,
            after.grid,
            after.canvas,
            direction,
            gutter,
            column_widths,
            row_heights,
            &mut column_requirements,
            &mut row_requirements,
            resources,
        )
    };
    let item_count = resources.checked_work_add(envelopes.len(), nodes.len())?;
    let group_count = envelopes.len();
    let pair_work = group_count
        .saturating_mul(nodes.len())
        .saturating_add(group_count.saturating_mul(group_count - 1) / 2);
    let sort_height = (usize::BITS - (item_count - 1).leading_zeros()).max(1);
    let sort_work = item_count.saturating_mul(sort_height as usize);
    if group_count == 1 || pair_work <= sort_work {
        resources.charge_layout_work(pair_work)?;
        for (index, envelope) in envelopes.iter().enumerate() {
            execution.checkpoint_loop(OperationPhase::Layout, index)?;
            let item = SpacingItem {
                grid: envelope.grid,
                canvas: envelope.canvas,
            };
            for (node_index, node) in nodes.iter().enumerate() {
                execution.checkpoint_loop(OperationPhase::Layout, node_index)?;
                if envelope.members.binary_search(&node_index).is_err() {
                    compare(
                        item,
                        spacing_item_for_node(node, resources)?,
                        envelope.gutter,
                    )?;
                }
            }
            for (other_index, other) in envelopes.iter().enumerate().skip(index + 1) {
                execution.checkpoint_loop(OperationPhase::Layout, other_index)?;
                compare(
                    item,
                    SpacingItem {
                        grid: other.grid,
                        canvas: other.canvas,
                    },
                    pair_gutter(envelope, other),
                )?;
            }
        }
    } else {
        compare_indexed_envelopes(
            envelopes,
            nodes,
            item_count,
            &mut compare,
            resources,
            execution,
        )?;
    }

    // Admission and all measurements finish before mutating either axis.
    resources.charge_layout_work(
        resources.checked_work_add(column_requirements.len(), row_requirements.len())?,
    )?;
    column_widths
        .try_reserve(column_requirements.len())
        .map_err(|_| layout_work_allocation_failed())?;
    row_heights
        .try_reserve(row_requirements.len())
        .map_err(|_| layout_work_allocation_failed())?;
    for (index, requirement) in column_requirements {
        set_axis_size(column_widths, index, requirement);
    }
    for (index, requirement) in row_requirements {
        set_axis_size(row_heights, index, requirement);
    }
    Ok(())
}

fn pair_gutter(first: &GroupEnvelope, second: &GroupEnvelope) -> (isize, isize) {
    (
        first.gutter.0.max(second.gutter.0),
        first.gutter.1.max(second.gutter.1),
    )
}

fn spacing_item_for_node(node: &NodeLayout, resources: &ResourceContext) -> Result<SpacingItem> {
    Ok(SpacingItem {
        grid: GridBounds::for_node(node.grid, resources)?,
        canvas: node_canvas_bounds(node, resources)?,
    })
}

fn compare_indexed_envelopes(
    envelopes: &[GroupEnvelope],
    nodes: &[NodeLayout],
    item_count: usize,
    compare: &mut impl FnMut(SpacingItem, SpacingItem, (isize, isize)) -> Result<()>,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    resources.charge_layout_work(item_count)?;
    let mut items = Vec::new();
    let mut starts = Vec::new();
    let mut ends = Vec::new();
    items
        .try_reserve_exact(item_count)
        .map_err(|_| layout_work_allocation_failed())?;
    starts
        .try_reserve_exact(item_count)
        .map_err(|_| layout_work_allocation_failed())?;
    ends.try_reserve_exact(item_count)
        .map_err(|_| layout_work_allocation_failed())?;
    let mut maximum_gutter = (0, 0);
    for (index, envelope) in envelopes.iter().enumerate() {
        execution.checkpoint_loop(OperationPhase::Layout, index)?;
        maximum_gutter.0 = maximum_gutter.0.max(envelope.gutter.0);
        maximum_gutter.1 = maximum_gutter.1.max(envelope.gutter.1);
        items.push(SpacingItem {
            grid: envelope.grid,
            canvas: envelope.canvas,
        });
    }
    for (index, node) in nodes.iter().enumerate() {
        execution.checkpoint_loop(OperationPhase::Layout, index)?;
        items.push(spacing_item_for_node(node, resources)?);
    }
    for horizontal in [true, false] {
        starts.clear();
        ends.clear();
        resources.charge_layout_work(item_count)?;
        let mut earliest_end = usize::MAX;
        let mut earliest_group_end = usize::MAX;
        let mut latest_start = 0;
        let mut latest_group_start = 0;
        for (index, &item) in items.iter().enumerate() {
            execution.checkpoint_loop(OperationPhase::Layout, index)?;
            let (grid_start, canvas_start) = item.start(horizontal);
            let (grid_end, canvas_end) = item.end(horizontal);
            earliest_end = earliest_end.min(grid_end);
            latest_start = latest_start.max(grid_start);
            if index < envelopes.len() {
                earliest_group_end = earliest_group_end.min(grid_end);
                latest_group_start = latest_group_start.max(grid_start);
            }
            starts.push((grid_start, canvas_start, index));
            ends.push((canvas_end, index, grid_end));
        }
        if latest_start.saturating_sub(earliest_group_end) <= 1
            && latest_group_start.saturating_sub(earliest_end) <= 1
        {
            continue;
        }
        charge_sort_work(item_count, resources)?;
        starts.sort_unstable();
        execution.checkpoint(OperationPhase::Layout)?;
        let (group_ends, node_ends) = ends.split_at_mut(envelopes.len());
        let group_ends = SpacingEndIndex::try_new(group_ends, resources, execution)?;
        let node_ends = SpacingEndIndex::try_new(node_ends, resources, execution)?;
        let gutter_bound = if horizontal {
            maximum_gutter.0
        } else {
            maximum_gutter.1
        };
        for &(grid_start, canvas_start, after) in &starts {
            execution.checkpoint(OperationPhase::Layout)?;
            resources.charge_layout_work(1)?;
            let after_group = envelopes.get(after);
            let minimum_end = canvas_start.saturating_sub(gutter_bound);
            let Some(latest_end) = grid_start.checked_sub(2) else {
                continue;
            };
            group_ends.visit(minimum_end, latest_end, resources, execution, |before| {
                let first = &envelopes[before];
                let gutter = after_group.map_or(first.gutter, |second| pair_gutter(first, second));
                compare(items[before], items[after], gutter)
            })?;
            if let Some(group) = after_group {
                node_ends.visit(minimum_end, latest_end, resources, execution, |before| {
                    compare(items[before], items[after], group.gutter)
                })?;
            }
        }
    }

    Ok(())
}

/// Canvas-ordered ends with a minimum grid end for each subtree. A query visits only
/// the canvas suffix whose subtrees can reach the requested grid separator.
struct SpacingEndIndex<'a> {
    ends: &'a [(isize, usize, usize)],
    minimum_grid_ends: Vec<usize>,
    leaf_base: usize,
}

impl<'a> SpacingEndIndex<'a> {
    fn try_new(
        ends: &'a mut [(isize, usize, usize)],
        resources: &ResourceContext,
        execution: AsciiExecution<'_>,
    ) -> Result<Self> {
        if ends.is_empty() {
            return Ok(Self {
                ends,
                minimum_grid_ends: Vec::new(),
                leaf_base: 0,
            });
        }
        charge_sort_work(ends.len(), resources)?;
        ends.sort_unstable();
        execution.checkpoint(OperationPhase::Layout)?;
        let leaf_base = ends
            .len()
            .checked_next_power_of_two()
            .ok_or_else(|| resources.work_overflow())?;
        let slots = resources.checked_work_mul(leaf_base, 2)?;
        resources.charge_layout_work(slots)?;
        let mut minimum_grid_ends = Vec::new();
        minimum_grid_ends
            .try_reserve_exact(slots)
            .map_err(|_| layout_work_allocation_failed())?;
        minimum_grid_ends.resize(slots, usize::MAX);
        for (rank, &(_, _, grid_end)) in ends.iter().enumerate() {
            execution.checkpoint_loop(OperationPhase::Layout, rank)?;
            minimum_grid_ends[leaf_base + rank] = grid_end;
        }
        for slot in (1..leaf_base).rev() {
            execution.checkpoint_loop(OperationPhase::Layout, slot)?;
            minimum_grid_ends[slot] =
                minimum_grid_ends[slot * 2].min(minimum_grid_ends[slot * 2 + 1]);
        }
        Ok(Self {
            ends,
            minimum_grid_ends,
            leaf_base,
        })
    }

    fn visit(
        &self,
        minimum_end: isize,
        latest_end: usize,
        resources: &ResourceContext,
        execution: AsciiExecution<'_>,
        mut compare: impl FnMut(usize) -> Result<()>,
    ) -> Result<()> {
        let first = self
            .ends
            .partition_point(|&(canvas_end, _, _)| canvas_end < minimum_end);
        if first == self.ends.len() {
            return Ok(());
        }
        let mut left = self.leaf_base + first;
        let mut right = self.leaf_base + self.ends.len();
        let mut right_slots = [0; usize::BITS as usize];
        let mut slots_used = 0;
        while left < right {
            resources.charge_layout_work(1)?;
            if left % 2 == 1 {
                self.visit_subtree(left, latest_end, resources, execution, &mut compare)?;
                left += 1;
            }
            if right % 2 == 1 {
                right -= 1;
                right_slots[slots_used] = right;
                slots_used += 1;
            }
            left /= 2;
            right /= 2;
        }
        for &slot in right_slots[..slots_used].iter().rev() {
            self.visit_subtree(slot, latest_end, resources, execution, &mut compare)?;
        }
        Ok(())
    }

    fn visit_subtree(
        &self,
        slot: usize,
        latest_end: usize,
        resources: &ResourceContext,
        execution: AsciiExecution<'_>,
        compare: &mut impl FnMut(usize) -> Result<()>,
    ) -> Result<()> {
        execution.checkpoint(OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        if self.minimum_grid_ends[slot] > latest_end {
            return Ok(());
        }
        if slot >= self.leaf_base {
            return compare(self.ends[slot - self.leaf_base].1);
        }
        self.visit_subtree(slot * 2, latest_end, resources, execution, compare)?;
        self.visit_subtree(slot * 2 + 1, latest_end, resources, execution, compare)
    }
}

#[allow(clippy::too_many_arguments)]
fn reserve_pair_spacing(
    left_grid: GridBounds,
    left_canvas: RawBounds,
    right_grid: GridBounds,
    right_canvas: RawBounds,
    direction: GraphDirection,
    gutter: (isize, isize),
    columns: &AxisSizes,
    rows: &AxisSizes,
    column_requirements: &mut AxisSizes,
    row_requirements: &mut AxisSizes,
    resources: &ResourceContext,
) -> Result<()> {
    // A disjoint pair can still abut on an axis. Prefer the root axis only when it has
    // a complete separator band; otherwise use the other axis's available band.
    let separated_x = right_grid
        .x
        .checked_sub(left_grid.right)
        .is_some_and(|gap| gap > 1)
        || left_grid
            .x
            .checked_sub(right_grid.right)
            .is_some_and(|gap| gap > 1);
    let separated_y = right_grid
        .y
        .checked_sub(left_grid.bottom)
        .is_some_and(|gap| gap > 1)
        || left_grid
            .y
            .checked_sub(right_grid.bottom)
            .is_some_and(|gap| gap > 1);
    if !separated_x && !separated_y {
        return Ok(());
    }
    let horizontal =
        separated_x && (!separated_y || direction.canonical() == GraphDirection::LeftRight);
    let gutter = if horizontal { gutter.0 } else { gutter.1 };
    let (before_end, after_start, before_border, after_border, sizes, requirements) = if horizontal
    {
        if left_grid.right < right_grid.x {
            (
                left_grid.right,
                right_grid.x,
                left_canvas.right,
                right_canvas.x,
                columns,
                column_requirements,
            )
        } else {
            (
                right_grid.right,
                left_grid.x,
                right_canvas.right,
                left_canvas.x,
                columns,
                column_requirements,
            )
        }
    } else if left_grid.bottom < right_grid.y {
        (
            left_grid.bottom,
            right_grid.y,
            left_canvas.bottom,
            right_canvas.y,
            rows,
            row_requirements,
        )
    } else {
        (
            right_grid.bottom,
            left_grid.y,
            right_canvas.bottom,
            left_canvas.y,
            rows,
            row_requirements,
        )
    };
    // A separator band must be outside both member blocks. Placement handles any blocks whose
    // coarse envelopes have no separator; axis sizing cannot change their relative membership.
    let separator = resources.checked_grid_add(before_end, 1)?;
    if separator >= after_start {
        return Ok(());
    }
    let current_gutter = after_border
        .checked_sub(before_border)
        .and_then(|gap| gap.checked_sub(1))
        .ok_or_else(|| resources.grid_overflow())?;
    let extra = gutter
        .checked_sub(current_gutter)
        .ok_or_else(|| resources.grid_overflow())?;
    if extra <= 0 {
        return Ok(());
    }
    let extra = usize::try_from(extra).map_err(|_| resources.grid_overflow())?;
    let required_size =
        resources.checked_grid_add(separator_expansion_base(sizes, separator), extra)?;
    if !requirements.contains_key(&separator) {
        requirements
            .try_reserve(1)
            .map_err(|_| layout_work_allocation_failed())?;
    }
    set_axis_size(requirements, separator, required_size);
    Ok(())
}

fn node_canvas_bounds(node: &NodeLayout, resources: &ResourceContext) -> Result<RawBounds> {
    let right = resources.checked_grid_add(node.x, node.width.saturating_sub(1))?;
    let bottom = resources.checked_grid_add(node.y, node.height.saturating_sub(1))?;
    Ok(RawBounds {
        x: isize::try_from(node.x).map_err(|_| resources.grid_overflow())?,
        y: isize::try_from(node.y).map_err(|_| resources.grid_overflow())?,
        right: isize::try_from(right).map_err(|_| resources.grid_overflow())?,
        bottom: isize::try_from(bottom).map_err(|_| resources.grid_overflow())?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::label::GraphLabel;
    use crate::graph::model::{GraphNodeShape, GraphNodeStyle};
    use crate::resource::{
        AsciiResourceLimitCause, AsciiResourceLimitId, AsciiResourceLimitPhase, AsciiResourcePolicy,
    };
    use merman_model::resources::ResourceProfile;
    use merman_model::{CancelReason, OperationControl};

    fn sibling_nodes_and_envelopes() -> (Vec<NodeLayout>, Vec<GroupEnvelope>) {
        let nodes = vec![
            NodeLayout {
                id: "A".into(),
                label: GraphLabel::new("A"),
                shape: GraphNodeShape::Rect,
                style: GraphNodeStyle::default(),
                grid: GridCoord { x: 0, y: 0 },
                x: 2,
                y: 4,
                width: 3,
                height: 3,
            },
            NodeLayout {
                id: "B".into(),
                label: GraphLabel::new("B"),
                shape: GraphNodeShape::Rect,
                style: GraphNodeStyle::default(),
                grid: GridCoord { x: 4, y: 0 },
                x: 6,
                y: 4,
                width: 3,
                height: 3,
            },
        ];
        let envelopes = vec![
            GroupEnvelope {
                members: vec![0],
                gutter: (COMPOUND_READING_GUTTER, COMPOUND_READING_GUTTER),
                grid: GridBounds {
                    x: 0,
                    y: 0,
                    right: 2,
                    bottom: 2,
                },
                canvas: RawBounds {
                    x: 0,
                    y: 0,
                    right: 6,
                    bottom: 8,
                },
            },
            GroupEnvelope {
                members: vec![1],
                gutter: (COMPOUND_READING_GUTTER, COMPOUND_READING_GUTTER),
                grid: GridBounds {
                    x: 4,
                    y: 0,
                    right: 6,
                    bottom: 2,
                },
                canvas: RawBounds {
                    x: 4,
                    y: 0,
                    right: 10,
                    bottom: 8,
                },
            },
        ];
        (nodes, envelopes)
    }

    #[test]
    fn compound_pair_spacing_uses_the_available_cross_axis_separator() {
        let resources = ResourceContext::new(AsciiResourcePolicy::unbounded());
        let columns = AxisSizes::default();
        let rows = AxisSizes::default();
        let mut column_requirements = AxisSizes::default();
        let mut row_requirements = AxisSizes::default();
        reserve_pair_spacing(
            GridBounds {
                x: 0,
                y: 0,
                right: 2,
                bottom: 2,
            },
            RawBounds {
                x: 0,
                y: 0,
                right: 6,
                bottom: 7,
            },
            GridBounds {
                x: 3,
                y: 4,
                right: 5,
                bottom: 6,
            },
            RawBounds {
                x: 4,
                y: 5,
                right: 6,
                bottom: 8,
            },
            GraphDirection::LeftRight,
            (COMPOUND_READING_GUTTER, 7),
            &columns,
            &rows,
            &mut column_requirements,
            &mut row_requirements,
            &resources,
        )
        .unwrap();
        assert!(column_requirements.is_empty());
        assert_eq!(
            row_requirements.get(&3),
            Some(&(separator_expansion_base(&rows, 3) + 10))
        );
    }

    #[test]
    fn compound_pair_spacing_admits_exact_work_and_rolls_back_max_minus_one() {
        const EXPECTED_WORK: usize = 6;
        let (nodes, envelopes) = sibling_nodes_and_envelopes();
        let unbounded = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput);
        for max in [EXPECTED_WORK, EXPECTED_WORK - 1] {
            let policy = unbounded
                .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, max)
                .expect("small layout budget should be valid");
            let resources = ResourceContext::new(policy);
            let mut columns = AxisSizes::default();
            let mut rows = AxisSizes::default();
            columns.insert(3, 2);
            rows.insert(3, 7);
            let original_columns = columns.clone();
            let original_rows = rows.clone();
            let result = resources.transaction(|resources| {
                reserve_envelope_spacing(
                    &envelopes,
                    &nodes,
                    GraphDirection::TopDown,
                    &mut columns,
                    &mut rows,
                    resources,
                    AsciiExecution::for_test(&policy),
                )
            });
            if max == EXPECTED_WORK {
                result.expect("exact pair-work and commit budget should pass");
                assert_eq!(resources.layout_work_used(), EXPECTED_WORK);
                assert_eq!(columns.get(&3), Some(&6));
                assert_eq!(rows, original_rows);
            } else {
                let error = result.expect_err("commit work must reject max-minus-one");
                assert!(
                    matches!(error, crate::AsciiError::ResourceLimitExceeded(details)
                    if details.limit == AsciiResourceLimitId::MaxLayoutWorkUnits
                        && details.actual == EXPECTED_WORK && details.max == max
                        && details.phase() == AsciiResourceLimitPhase::LayoutWork
                        && details.cause == AsciiResourceLimitCause::Ceiling
                        && details.profile == ResourceProfile::UnboundedForTrustedInput)
                );
                assert_eq!(resources.layout_work_used(), 0);
                assert_eq!(columns, original_columns);
                assert_eq!(rows, original_rows);
            }
        }
    }

    #[test]
    fn single_group_uses_only_pair_and_commit_work() {
        let (nodes, envelopes) = sibling_nodes_and_envelopes();
        let policy = AsciiResourcePolicy::unbounded()
            .with_limit(AsciiResourceLimitId::MaxLayoutWorkUnits, 3)
            .unwrap();
        let resources = ResourceContext::new(policy);
        let mut columns = AxisSizes::default();
        reserve_envelope_spacing(
            &envelopes[..1],
            &nodes,
            GraphDirection::TopDown,
            &mut columns,
            &mut AxisSizes::default(),
            &resources,
            AsciiExecution::for_test(&policy),
        )
        .unwrap();
        assert_eq!(resources.layout_work_used(), 3);
        assert_eq!(
            columns.get(&3),
            Some(&(separator_expansion_base(&AxisSizes::default(), 3) + 2))
        );
    }

    #[test]
    fn indexed_spacing_ends_keep_canvas_order_and_inclusive_thresholds() {
        let policy = AsciiResourcePolicy::unbounded();
        let resources = ResourceContext::new(policy);
        let execution = AsciiExecution::for_test(&policy);
        let mut ends = [(8, 0, 3), (2, 1, 0), (4, 2, 4), (4, 3, 3), (10, 4, 1)];
        let index = SpacingEndIndex::try_new(&mut ends, &resources, execution).unwrap();
        let mut found = Vec::new();
        index
            .visit(4, 3, &resources, execution, |before| {
                found.push(before);
                Ok(())
            })
            .unwrap();
        assert_eq!(found, [3, 0, 4]);
    }

    #[test]
    fn compound_pair_spacing_cancels_without_partial_axes() {
        let (nodes, envelopes) = sibling_nodes_and_envelopes();
        let policy = AsciiResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput);
        for transactional in [false, true] {
            let control = OperationControl::new();
            control.cancel_after_checkpoints(6);
            let resources =
                ResourceContext::new(policy).controlled(control.clone(), OperationPhase::Layout);
            let mut columns = AxisSizes::default();
            let mut rows = AxisSizes::default();
            columns.insert(3, 2);
            rows.insert(3, 7);
            let original_columns = columns.clone();
            let original_rows = rows.clone();
            let mut compare = |resources: &ResourceContext| {
                reserve_envelope_spacing(
                    &envelopes,
                    &nodes,
                    GraphDirection::TopDown,
                    &mut columns,
                    &mut rows,
                    resources,
                    AsciiExecution::new(&control, &policy),
                )
            };
            let result = if transactional {
                resources.transaction(compare)
            } else {
                compare(&resources)
            };
            let error =
                result.expect_err("cancellation must interrupt the envelope comparison stage");
            assert!(matches!(error, crate::AsciiError::Cancelled(cancelled)
                if cancelled.phase == OperationPhase::Layout && cancelled.reason == CancelReason::Requested));
            assert_eq!(
                resources.layout_work_used(),
                if transactional { 0 } else { 5 },
                "the unwrapped pass charges the pair comparisons and the wrapped pass rolls back"
            );
            assert_eq!(columns, original_columns);
            assert_eq!(rows, original_rows);
        }
    }
}
