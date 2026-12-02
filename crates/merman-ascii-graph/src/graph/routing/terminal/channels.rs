use super::{NodeAttachments, Position, SearchGeometry, TerminalPort, axis_mask, direction_mask};
use crate::error::Result;
use crate::graph::layout::{CanvasCoord, charge_sort_work};
use crate::graph::routing::layout_allocation_failed;
use crate::graph::routing::path::{RouteObstacles, StepDirection};
use crate::operation::AsciiExecution;
use crate::resource::ResourceContext;
use merman_model::OperationPhase;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct ChannelPoint {
    column: usize,
    row: usize,
}

impl ChannelPoint {
    #[inline]
    pub(super) const fn new(column: usize, row: usize) -> Self {
        Self { column, row }
    }

    #[inline]
    pub(super) const fn column(self) -> usize {
        self.column
    }

    #[inline]
    pub(super) const fn row(self) -> usize {
        self.row
    }
}

/// An implicit orthogonal graph: only the axes are stored, never their Cartesian product.
/// All port pairs in one search share the same scene and terminal escape coordinates.
pub(super) struct ChannelAxes {
    pub(super) x: Vec<usize>,
    pub(super) y: Vec<usize>,
}

impl ChannelAxes {
    #[cfg(test)]
    pub(super) fn new(
        obstacles: RouteObstacles<'_>,
        starts: &[TerminalPort],
        ends: &[TerminalPort],
        bounds: CanvasCoord,
        resources: &ResourceContext,
        execution: AsciiExecution<'_>,
    ) -> Result<Self> {
        Self::new_for_groups(obstacles, None, starts, ends, bounds, resources, execution)
    }

    pub(super) fn new_for_groups(
        obstacles: RouteObstacles<'_>,
        groups: Option<super::CompoundRouteGeometry<'_>>,
        starts: &[TerminalPort],
        ends: &[TerminalPort],
        bounds: CanvasCoord,
        resources: &ResourceContext,
        execution: AsciiExecution<'_>,
    ) -> Result<Self> {
        execution.checkpoint(OperationPhase::Layout)?;
        let (x, y) = obstacles.scene.routing_channel_coordinates_for_route(
            obstacles.routes,
            Some(obstacles.owner),
            groups,
            resources,
        )?;
        let mut axes = Self { x, y };
        axes.push(CanvasCoord { x: 0, y: 0 }, resources, execution)?;
        axes.push(bounds, resources, execution)?;
        for port in starts.iter().chain(ends) {
            for coord in [port.berth, port.attachment.contact] {
                // Include the first possible bend after departure and before arrival,
                // including contacts inset from a nonrectangular node's bounding box.
                for offset in 0..=port.marker_span.max(2) {
                    execution.checkpoint(OperationPhase::Layout)?;
                    resources.charge_layout_work(1)?;
                    for x in [coord.x.checked_sub(offset), coord.x.checked_add(offset)]
                        .into_iter()
                        .flatten()
                    {
                        push_axis(&mut axes.x, x, resources, execution)?;
                    }
                    for y in [coord.y.checked_sub(offset), coord.y.checked_add(offset)]
                        .into_iter()
                        .flatten()
                    {
                        push_axis(&mut axes.y, y, resources, execution)?;
                    }
                }
            }
        }
        finish_axis(&mut axes.x, bounds.x, resources, execution)?;
        finish_axis(&mut axes.y, bounds.y, resources, execution)?;
        Ok(axes)
    }

    fn push(
        &mut self,
        coord: CanvasCoord,
        resources: &ResourceContext,
        execution: AsciiExecution<'_>,
    ) -> Result<()> {
        push_axis(&mut self.x, coord.x, resources, execution)?;
        push_axis(&mut self.y, coord.y, resources, execution)
    }

    pub(super) fn locate(
        &self,
        coord: CanvasCoord,
        resources: &ResourceContext,
        execution: AsciiExecution<'_>,
    ) -> Result<Option<ChannelPoint>> {
        let Some(column) = locate_axis(&self.x, coord.x, resources, execution)? else {
            return Ok(None);
        };
        let Some(row) = locate_axis(&self.y, coord.y, resources, execution)? else {
            return Ok(None);
        };
        Ok(Some(ChannelPoint { column, row }))
    }

    pub(super) fn coord(&self, point: ChannelPoint) -> Option<CanvasCoord> {
        Some(CanvasCoord {
            x: *self.x.get(point.column)?,
            y: *self.y.get(point.row)?,
        })
    }

    #[inline]
    pub(super) fn state_count(&self) -> Option<usize> {
        self.x
            .len()
            .checked_mul(self.y.len())
            .and_then(|points| points.checked_mul(4))
    }

    #[inline]
    pub(super) fn neighbor_unchecked(
        &self,
        point: ChannelPoint,
        heading: StepDirection,
    ) -> Option<ChannelPoint> {
        let mut next = point;
        let adjacent = match heading {
            StepDirection::Left => point.column.checked_sub(1),
            StepDirection::Right => point.column.checked_add(1),
            StepDirection::Up => point.row.checked_sub(1),
            StepDirection::Down => point.row.checked_add(1),
        }?;
        match heading {
            StepDirection::Left | StepDirection::Right => next.column = adjacent,
            StepDirection::Up | StepDirection::Down => next.row = adjacent,
        }
        self.coord(next).map(|_| next)
    }

    pub(super) fn neighbor(
        &self,
        point: ChannelPoint,
        heading: StepDirection,
        resources: &ResourceContext,
        execution: AsciiExecution<'_>,
    ) -> Result<Option<ChannelPoint>> {
        execution.checkpoint(OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        Ok(self.neighbor_unchecked(point, heading))
    }
}

fn locate_axis(
    axis: &[usize],
    value: usize,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Option<usize>> {
    execution.checkpoint(OperationPhase::Layout)?;
    let mut first = 0;
    let mut last = axis.len();
    while first < last {
        execution.checkpoint(OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        let middle = first + (last - first) / 2;
        if axis[middle] < value {
            first = middle + 1;
        } else {
            last = middle;
        }
    }
    Ok((axis.get(first) == Some(&value)).then_some(first))
}

fn push_axis(
    axis: &mut Vec<usize>,
    value: usize,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Layout)?;
    resources.charge_layout_work(1)?;
    axis.try_reserve(1)
        .map_err(|_| layout_allocation_failed())?;
    axis.push(value);
    Ok(())
}

fn finish_axis(
    axis: &mut Vec<usize>,
    bound: usize,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Layout)?;
    charge_sort_work(axis.len(), resources)?;
    axis.sort_unstable();
    let mut retained = 0;
    for index in 0..axis.len() {
        execution.checkpoint(OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        let value = axis[index];
        if value <= bound && (retained == 0 || axis[retained - 1] != value) {
            axis[retained] = value;
            retained += 1;
        }
    }
    axis.truncate(retained);
    Ok(())
}

pub(super) struct SegmentCost {
    pub(super) length: usize,
    pub(super) shared: usize,
}

/// A graph edge skips search states, not occupancy checks. The departure cell gets its
/// actual corner mask; every traversed cell and group step retains the unit semantics.
pub(super) fn segment_cost(
    geometry: SearchGeometry<'_>,
    from: Position,
    to: CanvasCoord,
    heading: StepDirection,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Option<SegmentCost>> {
    let attachments = Some(NodeAttachments {
        start: geometry.start.attachment,
        end: geometry.end.attachment,
    });
    segment_cost_with_attachments(
        geometry.bounds,
        geometry.obstacles,
        geometry.groups,
        from,
        to,
        heading,
        |_| attachments,
        resources,
        execution,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn segment_cost_with_attachments(
    bounds: CanvasCoord,
    obstacles: RouteObstacles<'_>,
    groups: super::CompoundRouteGeometry<'_>,
    from: Position,
    to: CanvasCoord,
    heading: StepDirection,
    mut resolve_attachments: impl FnMut(CanvasCoord) -> Option<NodeAttachments>,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Option<SegmentCost>> {
    execution.checkpoint(OperationPhase::Layout)?;
    let corner = direction_mask(from.heading.opposite()) | direction_mask(heading);
    let mut pending_work = 1usize;
    if let Some(miss_work) = obstacles
        .scene
        .route_cell_fast_clear_uncongested(from.coord, corner)
    {
        pending_work = pending_work
            .checked_add(miss_work)
            .ok_or_else(|| resources.work_overflow())?;
    } else {
        resources.charge_layout_work(pending_work)?;
        pending_work = 0;
        if !obstacles.scene.route_cell_is_clear(
            obstacles.routes,
            obstacles.owner,
            resolve_attachments(from.coord),
            from.coord,
            corner,
            resources,
        )? {
            return Ok(None);
        }
    }
    let check_group_per_step = groups.has_group_endpoint();
    if !check_group_per_step
        && from.coord != to
        && !groups.allows_segment(from.coord, to, resources, execution)?
    {
        if pending_work > 0 {
            resources.charge_layout_work(pending_work)?;
        }
        return Ok(None);
    }
    let mut cost = SegmentCost {
        length: 0,
        shared: 0,
    };
    let axis = axis_mask(heading);
    let mut previous = from.coord;
    let mut step_index = 0usize;
    while previous != to {
        if step_index > 0 && step_index.is_multiple_of(64) {
            execution.checkpoint(OperationPhase::Layout)?;
            if pending_work > 0 {
                resources.charge_layout_work(pending_work)?;
                pending_work = 0;
            }
        }
        step_index += 1;
        pending_work = pending_work
            .checked_add(1)
            .ok_or_else(|| resources.work_overflow())?;
        let Some(next) = super::unit_neighbor(previous, heading, bounds) else {
            if pending_work > 0 {
                resources.charge_layout_work(pending_work)?;
            }
            return Ok(None);
        };
        if !check_group_per_step
            && let Some(miss_work) = obstacles
                .scene
                .route_cell_fast_clear_uncongested(next, axis)
        {
            pending_work = pending_work
                .checked_add(miss_work)
                .ok_or_else(|| resources.work_overflow())?;
            cost.length = cost
                .length
                .checked_add(1)
                .ok_or_else(|| resources.work_overflow())?;
            previous = next;
            continue;
        }
        if pending_work > 0 {
            resources.charge_layout_work(pending_work)?;
            pending_work = 0;
        }
        let next_attachments = resolve_attachments(next);
        if (check_group_per_step && !groups.allows_segment(previous, next, resources, execution)?)
            || !obstacles.scene.route_cell_is_clear(
                obstacles.routes,
                obstacles.owner,
                next_attachments,
                next,
                axis,
                resources,
            )?
        {
            return Ok(None);
        }
        let congestion = obstacles.scene.route_cell_congestion(
            obstacles.routes,
            obstacles.owner,
            next_attachments,
            next,
            resources,
        )?;
        cost.shared = cost
            .shared
            .checked_add(congestion)
            .ok_or_else(|| resources.work_overflow())?;
        cost.length = cost
            .length
            .checked_add(1)
            .ok_or_else(|| resources.work_overflow())?;
        previous = next;
    }
    if pending_work > 0 {
        resources.charge_layout_work(pending_work)?;
    }
    Ok(Some(cost))
}
