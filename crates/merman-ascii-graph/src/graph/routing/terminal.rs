use super::geometry::{CompoundRouteGeometry, FrameSegment};
use super::occupancy::RouteCandidateScore;
use super::path::{RouteObstacles, StepDirection};
use super::plan::{
    EdgeRouteRequest, EndpointGeometry, MarkerEndpoint, NodeAttachment, NodeAttachments, RoutePlan,
};
use super::{admit_route_candidate, layout_allocation_failed};
use crate::error::Result;
use crate::graph::charset::GraphCharset;
use crate::graph::layout::{CanvasCoord, ROUTING_GRID_MARGIN};
use crate::graph::model::{GraphDirection, GraphEdgeMarker, GraphGroupKind, GraphNodeShape};
use crate::graph::routing::cell::{DIR_DOWN, DIR_LEFT, DIR_RIGHT, DIR_UP};
use crate::graph::routing::label::RoutedLabelDescriptor;
use crate::operation::{AsciiExecution, SearchAllowance};
use crate::resource::ResourceContext;
use crate::text::display_width_with_profile;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, VecDeque};

const DIRECTIONS: [StepDirection; 4] = [
    StepDirection::Right,
    StepDirection::Down,
    StepDirection::Left,
    StepDirection::Up,
];
const REPLACEMENT_PAIR_BATCH: usize = 16;

// One scene shares this quality-repair bound across all its edges and port pairs.
// Resource and cancellation failures still propagate through the operation's shared ledger.
pub(super) const MAX_REPAIR_EXPANSIONS: usize = 4_096;

pub(super) enum SearchBudget<'a> {
    #[cfg(test)]
    Required,
    Optional(&'a mut usize),
    Limited(&'a SearchAllowance),
    Replacement(&'a SearchAllowance),
}

mod channels;
mod direct;
mod loops;
pub(super) use direct::direct_path;
pub(super) use direct::plan_direct_route;
pub(super) use loops::plan_self_loop_candidates;

#[derive(Clone, Copy)]
struct TerminalPort {
    attachment: NodeAttachment,
    berth: CanvasCoord,
    usage: usize,
    ordinal: usize,
    marker_span: usize,
}

#[derive(Default)]
struct TerminalPortIndex {
    berths: HashMap<CanvasCoord, usize>,
    escapes: HashMap<(StepDirection, usize), (usize, TerminalPort)>,
}

impl TerminalPortIndex {
    fn try_new(
        len: usize,
        ports: impl Iterator<Item = TerminalPort>,
        resources: &ResourceContext,
        execution: AsciiExecution<'_>,
    ) -> Result<Self> {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        resources.charge_layout_work(len)?;
        let mut index = Self::default();
        index
            .berths
            .try_reserve(len)
            .map_err(|_| layout_allocation_failed())?;
        index
            .escapes
            .try_reserve(len)
            .map_err(|_| layout_allocation_failed())?;
        for (ordinal, port) in ports.enumerate() {
            execution.checkpoint(merman_model::OperationPhase::Layout)?;
            index.berths.entry(port.berth).or_insert(ordinal);
            let attachment = port.attachment;
            index
                .escapes
                .entry((
                    attachment.outward,
                    escape_intercept(attachment.outward, attachment.contact),
                ))
                .or_insert((ordinal, port));
        }
        Ok(index)
    }

    /// Each port comes from the same endpoint. Its side and intercept uniquely determine
    /// its contact, including for interior attachments and shaped node outlines.
    fn first_escape(&self, coord: CanvasCoord) -> Option<TerminalPort> {
        DIRECTIONS
            .iter()
            .filter_map(|&outward| {
                self.escapes
                    .get(&(outward, escape_intercept(outward, coord)))
            })
            .filter(|(_, port)| port.attachment.allows_escape(coord))
            .min_by_key(|(index, _)| *index)
            .map(|(_, port)| *port)
    }
}

fn escape_intercept(outward: StepDirection, coord: CanvasCoord) -> usize {
    match outward {
        StepDirection::Left | StepDirection::Right => coord.y,
        StepDirection::Up | StepDirection::Down => coord.x,
    }
}

fn port_usage_tiers(
    ports: &[TerminalPort],
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Vec<usize>> {
    resources.charge_layout_work(ports.len())?;
    let mut seen = HashSet::default();
    let mut usages = Vec::new();
    for port in ports {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        if !seen.contains(&port.usage) {
            seen.try_reserve(1)
                .map_err(|_| layout_allocation_failed())?;
            usages
                .try_reserve(1)
                .map_err(|_| layout_allocation_failed())?;
            seen.insert(port.usage);
            usages.push(port.usage);
        }
    }
    crate::graph::layout::charge_sort_work(usages.len(), resources)?;
    usages.sort_unstable();
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    Ok(usages)
}

fn horizontal_marker_span(
    marker: GraphEdgeMarker,
    outward: StepDirection,
    charset: &GraphCharset,
    direction: GraphDirection,
) -> usize {
    if !matches!(outward, StepDirection::Left | StepDirection::Right) {
        return 1;
    }
    let Some(glyphs) = marker.glyphs(charset.unicode) else {
        return 1;
    };
    let point_direction = outward.opposite();
    let heading = match (direction, point_direction) {
        (GraphDirection::RightLeft, StepDirection::Left | StepDirection::Right) => {
            point_direction.opposite()
        }
        _ => point_direction,
    };
    let text = match heading {
        StepDirection::Left => glyphs.left,
        StepDirection::Right => glyphs.right,
        StepDirection::Up => glyphs.up,
        StepDirection::Down => glyphs.down,
    };
    display_width_with_profile(text, charset.width_profile).max(1)
}

fn coord_in_terminal_berth_span(coord: CanvasCoord, port: TerminalPort) -> bool {
    if port.marker_span <= 1 {
        return coord == port.berth;
    }
    if coord.y != port.berth.y {
        return false;
    }
    match port.attachment.outward {
        StepDirection::Right => {
            coord.x >= port.berth.x && coord.x - port.berth.x < port.marker_span
        }
        StepDirection::Left => coord.x <= port.berth.x && port.berth.x - coord.x < port.marker_span,
        _ => coord == port.berth,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PortPairEntry {
    priority: (usize, bool, usize, usize, usize),
    end_index: usize,
    end_limit: usize,
    increasing: bool,
}

impl Ord for PortPairEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        other.priority.cmp(&self.priority)
    }
}

impl PartialOrd for PortPairEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

// Within a usage tier and one endpoint side, berth coordinates lie on a straight line.
// Manhattan distance increases away from the nearest intercept in either direction. Merge
// those two streams per source, retaining at most eight entries per source instead of the
// Cartesian product. Usage tiers and original ordinals preserve exhaustive-sort ordering.
struct PortPairs {
    starts: Vec<TerminalPort>,
    ends: Vec<TerminalPort>,
    frontier: BinaryHeap<PortPairEntry>,
    next_usage_group: usize,
    preferred: Option<StepDirection>,
    allow_fallback: bool,
}

impl PortPairs {
    fn new(
        starts: Vec<TerminalPort>,
        mut ends: Vec<TerminalPort>,
        resources: &ResourceContext,
    ) -> Result<Self> {
        crate::graph::layout::charge_sort_work(ends.len(), resources)?;
        ends.sort_unstable_by_key(|port| {
            (
                port.usage,
                direction_mask(port.attachment.outward),
                port_intercept(*port),
            )
        });
        Ok(Self {
            starts,
            ends,
            frontier: BinaryHeap::new(),
            next_usage_group: 0,
            preferred: None,
            allow_fallback: true,
        })
    }

    fn prefer_forward(&mut self, forward: Option<StepDirection>, allow_fallback: bool) {
        self.preferred = forward;
        self.allow_fallback = allow_fallback;
    }

    fn next(
        &mut self,
        resources: &ResourceContext,
        execution: AsciiExecution<'_>,
    ) -> Result<Option<(TerminalPort, TerminalPort)>> {
        if self.starts.is_empty() || self.ends.is_empty() {
            return Ok(None);
        }
        while self.frontier.is_empty() {
            if self.next_usage_group == self.ends.len() {
                return Ok(None);
            }
            let usage = self.ends[self.next_usage_group].usage;
            while self.next_usage_group < self.ends.len()
                && self.ends[self.next_usage_group].usage == usage
            {
                let first = self.next_usage_group;
                let outward = self.ends[first].attachment.outward;
                while self.next_usage_group < self.ends.len()
                    && self.ends[self.next_usage_group].usage == usage
                    && self.ends[self.next_usage_group].attachment.outward == outward
                {
                    execution.checkpoint(merman_model::OperationPhase::Layout)?;
                    resources.charge_layout_work(1)?;
                    self.next_usage_group += 1;
                }
                let last = self.next_usage_group;
                for start_index in 0..self.starts.len() {
                    let start = self.starts[start_index];
                    if !self.allow_fallback
                        && let Some(forward) = self.preferred
                    {
                        resources.checkpoint()?;
                        resources.charge_layout_work(1)?;
                        let preferred_pair =
                            start.attachment.outward == forward && outward == forward.opposite();
                        if !preferred_pair {
                            continue;
                        }
                    }
                    let intercept = match outward {
                        StepDirection::Left | StepDirection::Right => start.berth.y,
                        StepDirection::Up | StepDirection::Down => start.berth.x,
                    };
                    let mut lower = first;
                    let mut upper = last;
                    while lower < upper {
                        execution.checkpoint(merman_model::OperationPhase::Layout)?;
                        resources.charge_layout_work(1)?;
                        let middle = lower + (upper - lower) / 2;
                        if port_intercept(self.ends[middle]) < intercept {
                            lower = middle + 1;
                        } else {
                            upper = middle;
                        }
                    }
                    if lower > first {
                        self.push(start_index, lower - 1, first, false, resources)?;
                    }
                    if lower < last {
                        self.push(start_index, lower, last, true, resources)?;
                    }
                }
            }
        }
        let Some(entry) = self.frontier.pop() else {
            return Ok(None);
        };
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        let start_index = entry.priority.3;
        let next = if entry.increasing {
            entry
                .end_index
                .checked_add(1)
                .filter(|next| *next < entry.end_limit)
        } else {
            entry
                .end_index
                .checked_sub(1)
                .filter(|next| *next >= entry.end_limit)
        };
        if let Some(next) = next {
            self.push(
                start_index,
                next,
                entry.end_limit,
                entry.increasing,
                resources,
            )?;
        }
        Ok(Some((self.starts[start_index], self.ends[entry.end_index])))
    }

    fn push(
        &mut self,
        start_index: usize,
        end_index: usize,
        end_limit: usize,
        increasing: bool,
        resources: &ResourceContext,
    ) -> Result<()> {
        resources.checkpoint()?;
        resources.charge_layout_work(1)?;
        let start = self.starts[start_index];
        let end = self.ends[end_index];
        let entry = PortPairEntry {
            priority: (
                start.usage,
                self.preferred.is_some_and(|forward| {
                    start.attachment.outward != forward
                        || end.attachment.outward != forward.opposite()
                }),
                distance(start.berth, end.berth, resources)?,
                start_index,
                end.ordinal,
            ),
            end_index,
            end_limit,
            increasing,
        };
        self.frontier
            .try_reserve(1)
            .map_err(|_| layout_allocation_failed())?;
        self.frontier.push(entry);
        Ok(())
    }
}

fn port_intercept(port: TerminalPort) -> usize {
    match port.attachment.outward {
        StepDirection::Left | StepDirection::Right => port.berth.y,
        StepDirection::Up | StepDirection::Down => port.berth.x,
    }
}

/// Resolve congestion at actual terminal-cell ports after finite channels have been compared.
/// The finite scene bounds and the operation ledger bound every search.
#[cfg(test)]
pub(super) fn plan_terminal_route(
    request: EdgeRouteRequest<'_>,
    obstacles: RouteObstacles<'_>,
    label: Option<RoutedLabelDescriptor>,
    incumbent: Option<RouteCandidateScore>,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Option<(RouteCandidateScore, RoutePlan)>> {
    let mut repair_expansions = MAX_REPAIR_EXPANSIONS;
    plan_terminal_route_with_budget(
        request,
        obstacles,
        label,
        incumbent.map(|score| (score, None)),
        if incumbent.is_some() {
            SearchBudget::Optional(&mut repair_expansions)
        } else {
            SearchBudget::Required
        },
        resources,
        execution,
    )
}

pub(super) fn plan_terminal_route_with_budget(
    request: EdgeRouteRequest<'_>,
    obstacles: RouteObstacles<'_>,
    label: Option<RoutedLabelDescriptor>,
    incumbent: Option<(RouteCandidateScore, Option<NodeAttachments>)>,
    budget: SearchBudget<'_>,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Option<(RouteCandidateScore, RoutePlan)>> {
    let initial_expansions = match &budget {
        #[cfg(test)]
        SearchBudget::Required => usize::MAX,
        SearchBudget::Optional(remaining) => **remaining,
        SearchBudget::Limited(allowance) | SearchBudget::Replacement(allowance) => {
            allowance.remaining().0
        }
    };
    let work_start = resources.layout_work_used();
    let work_allowance = match &budget {
        SearchBudget::Limited(allowance) | SearchBudget::Replacement(allowance) => {
            allowance.remaining().1
        }
        _ => usize::MAX,
    };
    let share_pairs = matches!(&budget, SearchBudget::Replacement(_)) && incumbent.is_none();
    let mut expansions_left = initial_expansions;
    let result = plan_terminal_route_inner(
        request,
        obstacles,
        label,
        incumbent,
        &mut expansions_left,
        share_pairs,
        work_start.saturating_add(work_allowance),
        resources,
        execution,
    );
    match budget {
        SearchBudget::Limited(allowance) | SearchBudget::Replacement(allowance) => allowance.debit(
            initial_expansions - expansions_left,
            resources.layout_work_used().saturating_sub(work_start),
        ),
        SearchBudget::Optional(remaining) => *remaining = expansions_left,
        #[cfg(test)]
        SearchBudget::Required => {}
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn plan_terminal_route_inner(
    request: EdgeRouteRequest<'_>,
    obstacles: RouteObstacles<'_>,
    label: Option<RoutedLabelDescriptor>,
    incumbent: Option<(RouteCandidateScore, Option<NodeAttachments>)>,
    expansions_left: &mut usize,
    share_pairs: bool,
    work_end: usize,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Option<(RouteCandidateScore, RoutePlan)>> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    if *expansions_left == 0 || resources.layout_work_used() >= work_end {
        return Ok(None);
    }
    let forward = super::forward_route_direction(request, resources)?;
    let incumbent_is_preferred = forward.is_some()
        && incumbent
            .is_some_and(|(_, attachments)| super::contacts_follow_direction(forward, attachments));
    let allow_fallback =
        incumbent.is_none_or(|(score, _)| !incumbent_is_preferred || score.port_reuse() != (0, 0));
    for group in &request.graph_layout.groups {
        resources.checkpoint()?;
        resources.charge_layout_work(1)?;
        if (group.id == request.from.id || group.id == request.to.id)
            && group.kind != GraphGroupKind::Container
        {
            return Ok(None);
        }
    }
    let from = EndpointGeometry::for_request(request, MarkerEndpoint::Start, resources)?;
    let to = EndpointGeometry::for_request(request, MarkerEndpoint::End, resources)?;
    let self_loop = request.from.id == request.to.id;
    let mut starts = terminal_ports(from, request, resources, execution)?;
    let mut ends = terminal_ports(to, request, resources, execution)?;
    for start in &mut starts {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        if request.edge.start_marker != GraphEdgeMarker::Open {
            start.usage = obstacles.scene.source_port_usage(start.attachment);
        }
        start.marker_span = horizontal_marker_span(
            request.edge.start_marker,
            start.attachment.outward,
            request.charset,
            request.graph.direction,
        );
    }
    for end in &mut ends {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        end.usage = obstacles.scene.target_port_usage(end.attachment);
        end.marker_span = horizontal_marker_span(
            request.edge.end_marker,
            end.attachment.outward,
            request.charset,
            request.graph.direction,
        );
    }
    let extent = obstacles.scene.occupied_extent();
    let bounds = CanvasCoord {
        x: resources.checked_grid_add(extent.x, ROUTING_GRID_MARGIN)?,
        y: resources.checked_grid_add(extent.y, ROUTING_GRID_MARGIN)?,
    };
    let base_groups =
        CompoundRouteGeometry::new(request.graph_layout, request.from, request.to, None);
    let channels = channels::ChannelAxes::new_for_groups(
        obstacles,
        Some(base_groups),
        &starts,
        &ends,
        bounds,
        resources,
        execution,
    )?;

    if !self_loop && !base_groups.has_group_endpoint() && starts.len() <= u16::MAX as usize {
        // Fast path: try the single highest-priority center-aligned pair first so uncongested
        // edges preserve center-out port preference with zero multi-target table overhead.
        // Only when that primary pair cannot admit a route do we fan out to multi-source /
        // multi-target A*, collapsing up to S*E congested searches into one shared frontier.
        let mut primary_pairs = PortPairs::new(starts.clone(), ends.clone(), resources)?;
        primary_pairs.prefer_forward(forward, allow_fallback);
        if let Some((first_start, first_end)) = primary_pairs.next(resources, execution)? {
            let total_pairs = resources.checked_work_mul(starts.len(), ends.len())?;
            let pair_allowance = if share_pairs {
                (*expansions_left).div_ceil(total_pairs.clamp(1, REPLACEMENT_PAIR_BATCH))
            } else {
                *expansions_left
            };
            let geometry = SearchGeometry {
                start: first_start,
                end: first_end,
                bounds,
                obstacles,
                groups: base_groups.with_attachments(Some(NodeAttachments {
                    start: first_start.attachment,
                    end: first_end.attachment,
                })),
            };
            let mut pair_remaining = pair_allowance;
            let path = find_path_with_allowance(
                geometry,
                &channels,
                &mut pair_remaining,
                work_end,
                resources,
                execution,
            );
            *expansions_left -= pair_allowance - pair_remaining;
            if let Some(path) = path?
                && let Some(winner) = try_admit_terminal_path(
                    request,
                    obstacles,
                    &path,
                    first_start,
                    first_end,
                    label,
                    forward,
                    incumbent,
                    resources,
                    execution,
                )?
            {
                return Ok(Some(winner));
            }
        }
        if *expansions_left == 0 || resources.layout_work_used() >= work_end {
            return Ok(None);
        }
        return plan_terminal_route_multi_source_target(
            request,
            obstacles,
            base_groups,
            label,
            incumbent,
            forward,
            allow_fallback,
            &starts,
            &ends,
            bounds,
            &channels,
            expansions_left,
            share_pairs,
            work_end,
            resources,
            execution,
        );
    }

    let mut remaining_pairs = resources.checked_work_mul(starts.len(), ends.len())?;
    let mut pairs = PortPairs::new(starts, ends, resources)?;
    pairs.prefer_forward(forward, allow_fallback);
    while *expansions_left != 0 && resources.layout_work_used() < work_end {
        let Some((start, end)) = pairs.next(resources, execution)? else {
            break;
        };
        let pair_allowance = if share_pairs {
            (*expansions_left).div_ceil(remaining_pairs.clamp(1, REPLACEMENT_PAIR_BATCH))
        } else {
            *expansions_left
        };
        remaining_pairs = remaining_pairs.saturating_sub(1);
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        if self_loop && start.attachment.contact == end.attachment.contact {
            continue;
        }
        let geometry = SearchGeometry {
            start,
            end,
            bounds,
            obstacles,
            groups: base_groups.with_attachments(Some(NodeAttachments {
                start: start.attachment,
                end: end.attachment,
            })),
        };
        let mut pair_remaining = pair_allowance;
        let path = find_path_with_allowance(
            geometry,
            &channels,
            &mut pair_remaining,
            work_end,
            resources,
            execution,
        );
        *expansions_left -= pair_allowance - pair_remaining;
        let path = path?;
        let Some(path) = path else {
            if *expansions_left == 0 {
                break;
            }
            continue;
        };
        if let Some(winner) = try_admit_terminal_path(
            request, obstacles, &path, start, end, label, forward, incumbent, resources, execution,
        )? {
            return Ok(Some(winner));
        }
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn try_admit_terminal_path(
    request: EdgeRouteRequest<'_>,
    obstacles: RouteObstacles<'_>,
    path: &[CanvasCoord],
    start: TerminalPort,
    end: TerminalPort,
    label: Option<RoutedLabelDescriptor>,
    forward: Option<StepDirection>,
    incumbent: Option<(RouteCandidateScore, Option<NodeAttachments>)>,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Option<(RouteCandidateScore, RoutePlan)>> {
    let hosts = super::plan::orthogonal::terminal_label_hosts(path, label, resources)?;
    for host in hosts {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        let Some(plan) = super::plan::orthogonal::plan_terminal_path(
            path,
            NodeAttachments {
                start: start.attachment,
                end: end.attachment,
            },
            request.edge,
            host,
            request.charset,
            resources,
        )?
        else {
            continue;
        };
        let Some((score, plan)) = admit_route_candidate(request, obstacles, plan, resources)?
        else {
            continue;
        };
        if incumbent.is_none_or(|incumbent| {
            super::route_candidate_is_better(forward, (score, plan.attachments), incumbent)
        }) {
            return Ok(Some((score, plan)));
        }
    }
    Ok(None)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct MultiOpenEntry {
    position: ChannelPosition,
    start_idx: u16,
    cost: Cost,
    priority: Cost,
    sequence: usize,
}

impl Ord for MultiOpenEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .priority
            .cmp(&self.priority)
            .then_with(|| self.cost.length.cmp(&other.cost.length))
            .then_with(|| other.sequence.cmp(&self.sequence))
    }
}

impl PartialOrd for MultiOpenEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy)]
struct MarginBox {
    min_x: usize,
    min_y: usize,
    max_x: usize,
    max_y: usize,
}

impl MarginBox {
    fn around_node(node: &crate::graph::layout::NodeLayout) -> Self {
        Self {
            min_x: node.x.saturating_sub(1),
            min_y: node.y.saturating_sub(1),
            max_x: node.right().saturating_add(1),
            max_y: node.bottom().saturating_add(1),
        }
    }

    #[inline]
    fn contains(self, coord: CanvasCoord) -> bool {
        coord.x >= self.min_x
            && coord.x <= self.max_x
            && coord.y >= self.min_y
            && coord.y <= self.max_y
    }
}

#[inline]
fn multi_target_heuristic(
    coord: CanvasCoord,
    open_ends: &[TerminalPort],
    bbox: (usize, usize, usize, usize),
) -> usize {
    if open_ends.len() <= 16 {
        let mut best = usize::MAX;
        for end in open_ends {
            let d = coord
                .x
                .abs_diff(end.berth.x)
                .saturating_add(coord.y.abs_diff(end.berth.y));
            if d < best {
                best = d;
            }
        }
        best
    } else {
        let (min_x, max_x, min_y, max_y) = bbox;
        let dx = min_x
            .saturating_sub(coord.x)
            .max(coord.x.saturating_sub(max_x));
        let dy = min_y
            .saturating_sub(coord.y)
            .max(coord.y.saturating_sub(max_y));
        dx.saturating_add(dy)
    }
}

/// Multi-source / multi-target A* grouped by `(end.usage, start.usage, preferred_forward)` tiers.
/// Explores the shared channel graph once per tier instead of restarting A* for every `(start, end)` pair.
#[allow(clippy::too_many_arguments)]
fn plan_terminal_route_multi_source_target(
    request: EdgeRouteRequest<'_>,
    obstacles: RouteObstacles<'_>,
    base_groups: CompoundRouteGeometry<'_>,
    label: Option<RoutedLabelDescriptor>,
    incumbent: Option<(RouteCandidateScore, Option<NodeAttachments>)>,
    forward: Option<StepDirection>,
    allow_fallback: bool,
    starts: &[TerminalPort],
    ends: &[TerminalPort],
    bounds: CanvasCoord,
    channels: &channels::ChannelAxes,
    expansions_left: &mut usize,
    share_pairs: bool,
    work_end: usize,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Option<(RouteCandidateScore, RoutePlan)>> {
    if starts.is_empty() || ends.is_empty() {
        return Ok(None);
    }

    let end_usages = port_usage_tiers(ends, resources, execution)?;
    let start_usages = port_usage_tiers(starts, resources, execution)?;

    let from_margin = MarginBox::around_node(request.from);
    let to_margin = MarginBox::around_node(request.to);
    let sample_end = ends[0];
    let sample_start = starts[0];
    let end_ports =
        TerminalPortIndex::try_new(ends.len(), ends.iter().copied(), resources, execution)?;

    // Preflight each start and end port at most once (O(S + E)) instead of per tier/pair.
    let mut preflighted_starts = Vec::new();
    preflighted_starts
        .try_reserve(starts.len())
        .map_err(|_| layout_allocation_failed())?;
    for &start in starts {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        let match_end = end_ports.first_escape(start.berth).unwrap_or(sample_end);
        let attachments = Some(NodeAttachments {
            start: start.attachment,
            end: match_end.attachment,
        });
        if base_groups.segment(start.attachment.contact, start.berth, resources, execution)?
            == FrameSegment::Blocked
            || !obstacles.scene.route_cell_is_clear(
                obstacles.routes,
                obstacles.owner,
                attachments,
                start.berth,
                axis_mask(start.attachment.outward),
                resources,
            )?
        {
            continue;
        }
        let shares_berth = end_ports.berths.contains_key(&start.berth);
        let corridor_open = if shares_berth {
            true
        } else {
            let geometry = SearchGeometry {
                start,
                end: match_end,
                bounds,
                obstacles,
                groups: base_groups.with_attachments(attachments),
            };
            terminal_corridor_is_open(geometry, start, resources, execution)?
        };
        if !corridor_open {
            continue;
        }
        let Some(point) = channels.locate(start.berth, resources, execution)? else {
            continue;
        };
        preflighted_starts.push((start, point));
    }

    drop(end_ports);
    let start_ports = TerminalPortIndex::try_new(
        preflighted_starts.len(),
        preflighted_starts.iter().map(|&(port, _)| port),
        resources,
        execution,
    )?;
    let mut preflighted_ends = Vec::new();
    preflighted_ends
        .try_reserve(ends.len())
        .map_err(|_| layout_allocation_failed())?;
    for &end in ends {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        let match_start = start_ports.first_escape(end.berth).unwrap_or(sample_start);
        let attachments = Some(NodeAttachments {
            start: match_start.attachment,
            end: end.attachment,
        });
        if base_groups.segment(end.attachment.contact, end.berth, resources, execution)?
            == FrameSegment::Blocked
            || !obstacles.scene.route_cell_is_clear(
                obstacles.routes,
                obstacles.owner,
                attachments,
                end.berth,
                axis_mask(end.attachment.outward),
                resources,
            )?
        {
            continue;
        }
        let shares_berth = start_ports.berths.contains_key(&end.berth);
        let corridor_open = if shares_berth {
            true
        } else {
            let geometry = SearchGeometry {
                start: match_start,
                end,
                bounds,
                obstacles,
                groups: base_groups.with_attachments(attachments),
            };
            terminal_corridor_is_open(geometry, end, resources, execution)?
        };
        if !corridor_open {
            continue;
        }
        let Some(point) = channels.locate(end.berth, resources, execution)? else {
            continue;
        };
        preflighted_ends.push((end, point));
    }
    drop(start_ports);

    if preflighted_starts.is_empty() || preflighted_ends.is_empty() {
        return Ok(None);
    }

    let mut open_starts = Vec::new();
    let mut open_start_points = Vec::new();
    let mut open_ends = Vec::new();
    let mut open_end_points = Vec::new();

    for &end_usage in &end_usages {
        for &start_usage in &start_usages {
            let modes: &[bool] = match (forward.is_some(), allow_fallback) {
                (true, true) => &[true, false],
                (true, false) => &[true],
                (false, _) => &[false],
            };
            for &preferred_only in modes {
                if *expansions_left == 0 || resources.layout_work_used() >= work_end {
                    return Ok(None);
                }
                execution.checkpoint(merman_model::OperationPhase::Layout)?;

                open_starts.clear();
                open_start_points.clear();
                resources.charge_layout_work(preflighted_starts.len())?;
                for &(start, point) in &preflighted_starts {
                    execution.checkpoint(merman_model::OperationPhase::Layout)?;
                    if start.usage == start_usage
                        && (!preferred_only || Some(start.attachment.outward) == forward)
                    {
                        open_starts
                            .try_reserve(1)
                            .map_err(|_| layout_allocation_failed())?;
                        open_start_points
                            .try_reserve(1)
                            .map_err(|_| layout_allocation_failed())?;
                        open_starts.push(start);
                        open_start_points.push(point);
                    }
                }
                open_ends.clear();
                open_end_points.clear();
                resources.charge_layout_work(preflighted_ends.len())?;
                for &(end, point) in &preflighted_ends {
                    execution.checkpoint(merman_model::OperationPhase::Layout)?;
                    if end.usage == end_usage
                        && (!preferred_only
                            || forward.is_some_and(|dir| end.attachment.outward == dir.opposite()))
                    {
                        open_ends
                            .try_reserve(1)
                            .map_err(|_| layout_allocation_failed())?;
                        open_end_points
                            .try_reserve(1)
                            .map_err(|_| layout_allocation_failed())?;
                        open_ends.push(end);
                        open_end_points.push(point);
                    }
                }
                if open_starts.is_empty() || open_ends.is_empty() {
                    continue;
                }

                let mut end_bbox = (usize::MAX, 0usize, usize::MAX, 0usize);
                let mut goal_targets = HashMap::<ChannelPosition, Vec<usize>>::default();
                let end_ports = TerminalPortIndex::try_new(
                    open_ends.len(),
                    open_ends.iter().copied(),
                    resources,
                    execution,
                )?;
                goal_targets
                    .try_reserve(open_ends.len())
                    .map_err(|_| layout_allocation_failed())?;
                resources.charge_layout_work(open_ends.len())?;
                for (end_idx, (&end, &point)) in open_ends.iter().zip(&open_end_points).enumerate()
                {
                    execution.checkpoint(merman_model::OperationPhase::Layout)?;
                    end_bbox.0 = end_bbox.0.min(end.berth.x);
                    end_bbox.1 = end_bbox.1.max(end.berth.x);
                    end_bbox.2 = end_bbox.2.min(end.berth.y);
                    end_bbox.3 = end_bbox.3.max(end.berth.y);
                    let goal_pos = ChannelPosition {
                        point,
                        heading: end.attachment.outward.opposite(),
                    };
                    let entry = goal_targets.entry(goal_pos).or_default();
                    entry
                        .try_reserve(1)
                        .map_err(|_| layout_allocation_failed())?;
                    entry.push(end_idx);
                }

                // An initial state that is also a goal has an overlapping berth and opposite ports.
                resources.charge_layout_work(open_starts.len())?;
                for (&start, &point) in open_starts.iter().zip(&open_start_points) {
                    execution.checkpoint(merman_model::OperationPhase::Layout)?;
                    let initial = ChannelPosition {
                        point,
                        heading: start.attachment.outward,
                    };
                    if let Some(end_indices) = goal_targets.get(&initial) {
                        for &end_idx in end_indices {
                            execution.checkpoint(merman_model::OperationPhase::Layout)?;
                            resources.charge_layout_work(1)?;
                            if let Some(winner) = try_admit_terminal_path(
                                request,
                                obstacles,
                                &[start.berth],
                                start,
                                open_ends[end_idx],
                                label,
                                forward,
                                incumbent,
                                resources,
                                execution,
                            )? {
                                return Ok(Some(winner));
                            }
                        }
                    }
                }

                let mut admit_rejected_any = false;
                let mut tier_disconnected = false;
                {
                    let mut scratch_guard = obstacles.scene.astar_scratch.borrow_mut();
                    let mut table = AStarStateTable::try_new(&mut scratch_guard, channels)?;
                    let zero = Cost {
                        total: 0,
                        shared: 0,
                        length: 0,
                        bends: 0,
                    };
                    let mut open = BinaryHeap::new();
                    open.try_reserve(open_starts.len())
                        .map_err(|_| layout_allocation_failed())?;
                    resources.charge_layout_work(open_starts.len())?;
                    let mut sequence = 0usize;
                    for (start_idx, (&start, &point)) in
                        open_starts.iter().zip(&open_start_points).enumerate()
                    {
                        execution.checkpoint(merman_model::OperationPhase::Layout)?;
                        let initial = ChannelPosition {
                            point,
                            heading: start.attachment.outward,
                        };
                        if table.contains(initial) {
                            continue;
                        }
                        table.insert(initial, zero, None)?;
                        let h = multi_target_heuristic(start.berth, &open_ends, end_bbox);
                        open.push(MultiOpenEntry {
                            position: initial,
                            start_idx: start_idx as u16,
                            cost: zero,
                            priority: Cost {
                                total: h,
                                shared: 0,
                                length: h,
                                bends: 0,
                            },
                            sequence,
                        });
                        sequence = resources.checked_work_add(sequence, 1)?;
                    }

                    let fallback_end = open_ends[0].attachment;
                    let mut tier_expansions = 0usize;
                    let mut probed_pocket = false;

                    while let Some(entry) = open.pop() {
                        execution.checkpoint(merman_model::OperationPhase::Layout)?;
                        resources.charge_layout_work(1)?;
                        if table
                            .get_cost(entry.position)
                            .is_some_and(|cost| entry.cost > cost)
                        {
                            continue;
                        }
                        if *expansions_left == 0 || resources.layout_work_used() >= work_end {
                            return Ok(None);
                        }
                        if !probed_pocket && tier_expansions == 64 {
                            probed_pocket = true;
                            let start_ports = TerminalPortIndex::try_new(
                                open_starts.len(),
                                open_starts.iter().copied(),
                                resources,
                                execution,
                            )?;
                            if ends_are_trapped_in_small_pocket(
                                &open_starts,
                                &open_start_points,
                                &start_ports,
                                &open_ends,
                                &open_end_points,
                                from_margin,
                                bounds,
                                obstacles,
                                base_groups,
                                channels,
                                expansions_left,
                                work_end,
                                resources,
                                execution,
                            )? {
                                open.clear();
                                break;
                            }
                            if *expansions_left == 0 || resources.layout_work_used() >= work_end {
                                return Ok(None);
                            }
                        }
                        *expansions_left -= 1;
                        tier_expansions += 1;
                        let Some(coord) = channels.coord(entry.position.point) else {
                            break;
                        };
                        if let Some(end_indices) = goal_targets.get(&entry.position) {
                            let start = open_starts[entry.start_idx as usize];
                            if let Some(path) = reconstruct_path_from(
                                entry.position,
                                entry.cost.length,
                                &table,
                                channels,
                                resources,
                                execution,
                            )? {
                                for &end_idx in end_indices {
                                    let end = open_ends[end_idx];
                                    if let Some(winner) = try_admit_terminal_path(
                                        request, obstacles, &path, start, end, label, forward,
                                        incumbent, resources, execution,
                                    )? {
                                        return Ok(Some(winner));
                                    }
                                    admit_rejected_any = true;
                                }
                            }
                            continue;
                        }

                        let start_port = open_starts[entry.start_idx as usize];
                        let start_attachment = start_port.attachment;
                        let is_initial = entry.cost.length == 0;
                        let mut dir_work = 0usize;
                        for heading in DIRECTIONS {
                            dir_work += 1;
                            if heading == entry.position.heading.opposite()
                                || (is_initial && heading != entry.position.heading)
                                || (start_port.marker_span > 1
                                    && coord_in_terminal_berth_span(coord, start_port)
                                    && heading != start_port.attachment.outward)
                            {
                                continue;
                            }
                            dir_work += 1;
                            let Some(next_point) =
                                channels.neighbor_unchecked(entry.position.point, heading)
                            else {
                                continue;
                            };
                            let Some(next) = channels.coord(next_point) else {
                                break;
                            };
                            if let Some(&end_idx) = end_ports.berths.get(&next) {
                                let end = open_ends[end_idx];
                                if !goal_targets.contains_key(&ChannelPosition {
                                    point: next_point,
                                    heading,
                                }) || (end.marker_span > 1
                                    && coord_in_terminal_berth_span(coord, end)
                                    && entry.position.heading != heading)
                                {
                                    continue;
                                }
                            }
                            if dir_work > 0 {
                                resources.charge_layout_work(dir_work)?;
                                dir_work = 0;
                            }
                            let Some(segment) = channels::segment_cost_with_attachments(
                                bounds,
                                obstacles,
                                base_groups,
                                Position {
                                    coord,
                                    heading: entry.position.heading,
                                },
                                next,
                                heading,
                                |cell| {
                                    let end_attachment = if to_margin.contains(cell)
                                        || obstacles.scene.has_route_or_marker(cell)
                                    {
                                        end_ports
                                            .first_escape(cell)
                                            .map_or(fallback_end, |end| end.attachment)
                                    } else {
                                        fallback_end
                                    };
                                    Some(NodeAttachments {
                                        start: start_attachment,
                                        end: end_attachment,
                                    })
                                },
                                resources,
                                execution,
                            )?
                            else {
                                continue;
                            };
                            let position = ChannelPosition {
                                point: next_point,
                                heading,
                            };
                            let shared = entry
                                .cost
                                .shared
                                .checked_add(segment.shared)
                                .ok_or_else(|| resources.work_overflow())?;
                            let length = entry
                                .cost
                                .length
                                .checked_add(segment.length)
                                .ok_or_else(|| resources.work_overflow())?;
                            let cost = Cost {
                                total: length
                                    .checked_add(shared)
                                    .ok_or_else(|| resources.work_overflow())?,
                                shared,
                                length,
                                bends: entry
                                    .cost
                                    .bends
                                    .checked_add(usize::from(heading != entry.position.heading))
                                    .ok_or_else(|| resources.work_overflow())?,
                            };
                            if table
                                .get_cost(position)
                                .is_some_and(|current| current <= cost)
                            {
                                continue;
                            }
                            table.insert(position, cost, Some(entry.position))?;
                            sequence = sequence
                                .checked_add(1)
                                .ok_or_else(|| resources.work_overflow())?;
                            let h = multi_target_heuristic(next, &open_ends, end_bbox);
                            open.try_reserve(1)
                                .map_err(|_| layout_allocation_failed())?;
                            open.push(MultiOpenEntry {
                                position,
                                start_idx: entry.start_idx,
                                cost,
                                sequence,
                                priority: Cost {
                                    total: cost
                                        .total
                                        .checked_add(h)
                                        .ok_or_else(|| resources.work_overflow())?,
                                    shared: cost.shared,
                                    length: cost
                                        .length
                                        .checked_add(h)
                                        .ok_or_else(|| resources.work_overflow())?,
                                    bends: cost.bends,
                                },
                            });
                        }
                        if dir_work > 0 {
                            resources.charge_layout_work(dir_work)?;
                        }
                    }

                    // If all source ports exhausted the entire reachable channel graph without
                    // reaching any goal (not even a rejected one), higher end_usage tiers cannot
                    // reach any target in a disconnected component either unless an unvisited
                    // target berth lies adjacent to the reached frontier.
                    if !admit_rejected_any
                        && !preferred_only
                        && open.is_empty()
                        && open_starts.len() == preflighted_starts.len()
                    {
                        let mut any_higher_end_reachable = false;
                        resources.charge_layout_work(ends.len())?;
                        for &(end, point) in &preflighted_ends {
                            execution.checkpoint(merman_model::OperationPhase::Layout)?;
                            if end.usage <= end_usage {
                                continue;
                            }
                            if let Some(approach) = channels.neighbor(
                                point,
                                end.attachment.outward,
                                resources,
                                execution,
                            )? && DIRECTIONS.iter().any(|&heading| {
                                table.contains(ChannelPosition {
                                    point: approach,
                                    heading,
                                })
                            }) {
                                any_higher_end_reachable = true;
                                break;
                            }
                        }
                        if !any_higher_end_reachable {
                            tier_disconnected = true;
                        }
                    }
                }
                if tier_disconnected {
                    return Ok(None);
                }

                // If multi-source reached a goal whose path failed label/marker admission and
                // no other target succeeded, fall back to exact per-pair search for this tier
                // so a pruned secondary source/path with an open marker or label host can still win.
                if admit_rejected_any
                    && *expansions_left != 0
                    && resources.layout_work_used() < work_end
                {
                    let mut remaining_pairs =
                        resources.checked_work_mul(open_starts.len(), open_ends.len())?;
                    let mut pairs =
                        PortPairs::new(open_starts.clone(), open_ends.clone(), resources)?;
                    pairs.prefer_forward(forward, !preferred_only);
                    while *expansions_left != 0 && resources.layout_work_used() < work_end {
                        let Some((start, end)) = pairs.next(resources, execution)? else {
                            break;
                        };
                        let pair_allowance = if share_pairs {
                            (*expansions_left)
                                .div_ceil(remaining_pairs.clamp(1, REPLACEMENT_PAIR_BATCH))
                        } else {
                            *expansions_left
                        };
                        remaining_pairs = remaining_pairs.saturating_sub(1);
                        let geometry = SearchGeometry {
                            start,
                            end,
                            bounds,
                            obstacles,
                            groups: base_groups.with_attachments(Some(NodeAttachments {
                                start: start.attachment,
                                end: end.attachment,
                            })),
                        };
                        let mut pair_remaining = pair_allowance;
                        let path = find_path_with_allowance(
                            geometry,
                            channels,
                            &mut pair_remaining,
                            work_end,
                            resources,
                            execution,
                        );
                        *expansions_left -= pair_allowance - pair_remaining;
                        let Some(path) = path? else {
                            if *expansions_left == 0 {
                                break;
                            }
                            continue;
                        };
                        if let Some(winner) = try_admit_terminal_path(
                            request, obstacles, &path, start, end, label, forward, incumbent,
                            resources, execution,
                        )? {
                            return Ok(Some(winner));
                        }
                    }
                }
            }
        }
    }
    Ok(None)
}

const POCKET_PROBE_MAX_EXPANSIONS: usize = 128;

/// Bounded backward BFS from `open_ends` that detects when all target ports are sealed inside
/// a small disconnected pocket (<= `POCKET_PROBE_MAX_EXPANSIONS` channel states), avoiding a
/// full-scene forward flood-fill. Returns `Ok(true)` only when the backward frontier empties
/// completely without reaching any source port, which is mathematically sound because all
/// non-group-endpoint cell and compound-frame checks are symmetric under path reversal.
#[allow(clippy::too_many_arguments)]
fn ends_are_trapped_in_small_pocket(
    open_starts: &[TerminalPort],
    open_start_points: &[channels::ChannelPoint],
    start_ports: &TerminalPortIndex,
    open_ends: &[TerminalPort],
    open_end_points: &[channels::ChannelPoint],
    from_margin: MarginBox,
    bounds: CanvasCoord,
    obstacles: RouteObstacles<'_>,
    base_groups: CompoundRouteGeometry<'_>,
    channels: &channels::ChannelAxes,
    expansions_left: &mut usize,
    work_end: usize,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<bool> {
    if open_starts.is_empty() || open_ends.is_empty() {
        return Ok(true);
    }
    let fallback_start = open_starts[0].attachment;
    let mut start_goals = HashMap::<ChannelPosition, ()>::default();
    start_goals
        .try_reserve(open_starts.len())
        .map_err(|_| layout_allocation_failed())?;
    resources.charge_layout_work(open_starts.len())?;
    for (&start, &point) in open_starts.iter().zip(open_start_points) {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        start_goals.insert(
            ChannelPosition {
                point,
                heading: start.attachment.outward.opposite(),
            },
            (),
        );
    }

    let mut visited = HashMap::<ChannelPosition, ()>::default();
    let mut queue = VecDeque::<(ChannelPosition, usize, bool)>::new();
    visited
        .try_reserve(open_ends.len())
        .map_err(|_| layout_allocation_failed())?;
    queue
        .try_reserve(open_ends.len())
        .map_err(|_| layout_allocation_failed())?;
    resources.charge_layout_work(open_ends.len())?;
    for (end_idx, (&end, &point)) in open_ends.iter().zip(open_end_points).enumerate() {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        let initial = ChannelPosition {
            point,
            heading: end.attachment.outward,
        };
        if visited.insert(initial, ()).is_none() {
            queue.push_back((initial, end_idx, true));
        }
    }

    let mut probed = 0usize;
    while let Some((pos, end_idx, is_initial)) = queue.pop_front() {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        if *expansions_left == 0
            || resources.layout_work_used() >= work_end
            || probed >= POCKET_PROBE_MAX_EXPANSIONS
        {
            return Ok(false);
        }
        *expansions_left -= 1;
        probed += 1;
        if start_goals.contains_key(&pos) {
            return Ok(false);
        }
        let Some(coord) = channels.coord(pos.point) else {
            return Ok(false);
        };
        let end_attachment = open_ends[end_idx].attachment;
        for heading in DIRECTIONS {
            resources.checkpoint()?;
            resources.charge_layout_work(1)?;
            if heading == pos.heading.opposite() || (is_initial && heading != pos.heading) {
                continue;
            }
            let Some(next_point) = channels.neighbor(pos.point, heading, resources, execution)?
            else {
                continue;
            };
            let next_pos = ChannelPosition {
                point: next_point,
                heading,
            };
            if visited.contains_key(&next_pos) {
                continue;
            }
            let Some(next) = channels.coord(next_point) else {
                return Ok(false);
            };
            if channels::segment_cost_with_attachments(
                bounds,
                obstacles,
                base_groups,
                Position {
                    coord,
                    heading: pos.heading,
                },
                next,
                heading,
                |cell| {
                    let start_attachment = if from_margin.contains(cell)
                        || obstacles.scene.has_route_or_marker(cell)
                    {
                        start_ports
                            .first_escape(cell)
                            .map_or(fallback_start, |start| start.attachment)
                    } else {
                        fallback_start
                    };
                    Some(NodeAttachments {
                        start: start_attachment,
                        end: end_attachment,
                    })
                },
                resources,
                execution,
            )?
            .is_none()
            {
                continue;
            }
            if start_goals.contains_key(&next_pos) {
                return Ok(false);
            }
            visited
                .try_reserve(1)
                .map_err(|_| layout_allocation_failed())?;
            visited.insert(next_pos, ());
            queue
                .try_reserve(1)
                .map_err(|_| layout_allocation_failed())?;
            queue.push_back((next_pos, end_idx, false));
        }
    }
    Ok(true)
}

fn terminal_ports(
    geometry: EndpointGeometry<'_>,
    request: EdgeRouteRequest<'_>,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Vec<TerminalPort>> {
    let node = geometry.layout;
    let mut ports = Vec::new();
    for outward in DIRECTIONS {
        let (first, center, last) = match outward {
            StepDirection::Left | StepDirection::Right => (node.y, node.center_y(), node.bottom()),
            StepDirection::Up | StepDirection::Down => (node.x, node.center_x(), node.right()),
        };
        for offset in 0..=center.abs_diff(first).max(last.abs_diff(center)) {
            let contacts = [
                center.checked_sub(offset),
                (offset != 0).then(|| center.checked_add(offset)).flatten(),
            ];
            for intercept in contacts.into_iter().flatten() {
                execution.checkpoint(merman_model::OperationPhase::Layout)?;
                resources.charge_layout_work(1)?;
                if intercept < first
                    || intercept > last
                    || (node.shape != GraphNodeShape::Text
                        && (intercept == first || intercept == last))
                {
                    continue;
                }
                let berth = match outward {
                    StepDirection::Left | StepDirection::Right => {
                        let y = intercept;
                        let x = match outward {
                            StepDirection::Left => {
                                let Some(x) = (if geometry.interior {
                                    node.x.checked_add(1)
                                } else {
                                    node.x.checked_sub(1)
                                }) else {
                                    continue;
                                };
                                x
                            }
                            _ if geometry.interior => node.right() - 1,
                            _ => resources.checked_grid_add(node.right(), 1)?,
                        };
                        CanvasCoord { x, y }
                    }
                    StepDirection::Up | StepDirection::Down => {
                        let x = intercept;
                        let y = match outward {
                            StepDirection::Up => {
                                let Some(y) = (if geometry.interior {
                                    node.y.checked_add(1)
                                } else {
                                    node.y.checked_sub(1)
                                }) else {
                                    continue;
                                };
                                y
                            }
                            _ if geometry.interior => node.bottom() - 1,
                            _ => resources.checked_grid_add(node.bottom(), 1)?,
                        };
                        CanvasCoord { x, y }
                    }
                };
                let departure = if geometry.interior {
                    outward.opposite()
                } else {
                    outward
                };
                if let Some(attachment) =
                    geometry.resolve(berth, departure.opposite(), request.charset)
                {
                    ports
                        .try_reserve(1)
                        .map_err(|_| layout_allocation_failed())?;
                    ports.push(TerminalPort {
                        attachment,
                        berth,
                        usage: 0,
                        ordinal: ports.len(),
                        marker_span: 1,
                    });
                }
            }
        }
    }
    Ok(ports)
}

#[derive(Clone, Copy)]
struct SearchGeometry<'a> {
    start: TerminalPort,
    end: TerminalPort,
    bounds: CanvasCoord,
    obstacles: RouteObstacles<'a>,
    groups: CompoundRouteGeometry<'a>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Position {
    coord: CanvasCoord,
    heading: StepDirection,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ChannelPosition {
    point: channels::ChannelPoint,
    heading: StepDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Cost {
    total: usize,
    shared: usize,
    length: usize,
    bends: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct OpenEntry {
    position: ChannelPosition,
    cost: Cost,
    priority: Cost,
    sequence: usize,
}

impl Ord for OpenEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .priority
            .cmp(&self.priority)
            .then_with(|| self.cost.length.cmp(&other.cost.length))
            .then_with(|| other.sequence.cmp(&self.sequence))
    }
}

#[inline]
fn min_remaining_bends(
    from: CanvasCoord,
    heading: StepDirection,
    to: CanvasCoord,
    goal_heading: StepDirection,
) -> usize {
    if heading == goal_heading {
        let aligned = match heading {
            StepDirection::Right => from.y == to.y && from.x <= to.x,
            StepDirection::Left => from.y == to.y && from.x >= to.x,
            StepDirection::Down => from.x == to.x && from.y <= to.y,
            StepDirection::Up => from.x == to.x && from.y >= to.y,
        };
        if aligned { 0 } else { 2 }
    } else if heading == goal_heading.opposite() {
        2
    } else {
        1
    }
}

impl PartialOrd for OpenEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

const MAX_FLAT_ASTAR_STATES: usize = 262_144;
const NO_FLAT_PARENT: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, Default)]
struct FlatStateSlot {
    generation: u32,
    parent: u32,
    total: u32,
    shared: u32,
    length: u32,
    bends: u32,
}

/// Reusable generation-stamped state storage shared across A* runs on one `SceneOccupancy`.
/// Eliminates per-edge allocations and `FxHashMap` probing on channel graphs up to 262,144 states.
#[derive(Debug, Default)]
pub(super) struct AStarScratch {
    slots: Vec<FlatStateSlot>,
    generation: u32,
}

#[inline]
const fn heading_to_index(heading: StepDirection) -> usize {
    match heading {
        StepDirection::Right => 0,
        StepDirection::Down => 1,
        StepDirection::Left => 2,
        StepDirection::Up => 3,
    }
}

#[inline]
const fn index_to_heading(index: usize) -> StepDirection {
    match index {
        0 => StepDirection::Right,
        1 => StepDirection::Down,
        2 => StepDirection::Left,
        _ => StepDirection::Up,
    }
}

enum AStarStateTable<'a> {
    Flat {
        slots: &'a mut [FlatStateSlot],
        generation: u32,
        cols: usize,
    },
    Sparse {
        costs: HashMap<ChannelPosition, Cost>,
        parents: HashMap<ChannelPosition, ChannelPosition>,
    },
}

impl<'a> AStarStateTable<'a> {
    fn try_new(scratch: &'a mut AStarScratch, channels: &channels::ChannelAxes) -> Result<Self> {
        let Some(state_count) = channels.state_count() else {
            return Ok(Self::Sparse {
                costs: HashMap::default(),
                parents: HashMap::default(),
            });
        };
        if state_count == 0 || state_count > MAX_FLAT_ASTAR_STATES {
            return Ok(Self::Sparse {
                costs: HashMap::default(),
                parents: HashMap::default(),
            });
        }
        scratch.generation = scratch.generation.wrapping_add(1);
        if scratch.generation == 0 {
            scratch.slots.fill(FlatStateSlot::default());
            scratch.generation = 1;
        }
        if scratch.slots.len() < state_count {
            scratch
                .slots
                .try_reserve_exact(state_count - scratch.slots.len())
                .map_err(|_| layout_allocation_failed())?;
            scratch.slots.resize(state_count, FlatStateSlot::default());
        }
        Ok(Self::Flat {
            slots: &mut scratch.slots[..state_count],
            generation: scratch.generation,
            cols: channels.x.len(),
        })
    }

    #[inline]
    fn flat_index(cols: usize, pos: ChannelPosition) -> usize {
        (pos.point.row() * cols + pos.point.column()) * 4 + heading_to_index(pos.heading)
    }

    #[inline]
    fn decode_index(cols: usize, idx: usize) -> ChannelPosition {
        let heading = index_to_heading(idx & 3);
        let cell = idx >> 2;
        let row = cell / cols;
        let column = cell - row * cols;
        ChannelPosition {
            point: channels::ChannelPoint::new(column, row),
            heading,
        }
    }

    #[inline]
    fn contains(&self, pos: ChannelPosition) -> bool {
        match self {
            Self::Flat {
                slots,
                generation,
                cols,
            } => slots[Self::flat_index(*cols, pos)].generation == *generation,
            Self::Sparse { costs, .. } => costs.contains_key(&pos),
        }
    }

    #[inline]
    fn get_cost(&self, pos: ChannelPosition) -> Option<Cost> {
        match self {
            Self::Flat {
                slots,
                generation,
                cols,
            } => {
                let slot = slots[Self::flat_index(*cols, pos)];
                (slot.generation == *generation).then_some(Cost {
                    total: slot.total as usize,
                    shared: slot.shared as usize,
                    length: slot.length as usize,
                    bends: slot.bends as usize,
                })
            }
            Self::Sparse { costs, .. } => costs.get(&pos).copied(),
        }
    }

    #[inline]
    fn get_parent(&self, pos: ChannelPosition) -> Option<ChannelPosition> {
        match self {
            Self::Flat {
                slots,
                generation,
                cols,
            } => {
                let slot = slots[Self::flat_index(*cols, pos)];
                if slot.generation == *generation && slot.parent != NO_FLAT_PARENT {
                    Some(Self::decode_index(*cols, slot.parent as usize))
                } else {
                    None
                }
            }
            Self::Sparse { parents, .. } => parents.get(&pos).copied(),
        }
    }

    fn promote_to_sparse(&mut self) -> Result<()> {
        let Self::Flat {
            slots,
            generation,
            cols,
        } = self
        else {
            return Ok(());
        };
        let generation = *generation;
        let cols = *cols;
        let mut costs = HashMap::default();
        let mut parents = HashMap::default();
        for (idx, slot) in slots.iter().enumerate() {
            if slot.generation != generation {
                continue;
            }
            let pos = Self::decode_index(cols, idx);
            costs
                .try_reserve(1)
                .map_err(|_| layout_allocation_failed())?;
            costs.insert(
                pos,
                Cost {
                    total: slot.total as usize,
                    shared: slot.shared as usize,
                    length: slot.length as usize,
                    bends: slot.bends as usize,
                },
            );
            if slot.parent != NO_FLAT_PARENT {
                parents
                    .try_reserve(1)
                    .map_err(|_| layout_allocation_failed())?;
                parents.insert(pos, Self::decode_index(cols, slot.parent as usize));
            }
        }
        *self = Self::Sparse { costs, parents };
        Ok(())
    }

    #[inline]
    fn insert(
        &mut self,
        pos: ChannelPosition,
        cost: Cost,
        parent: Option<ChannelPosition>,
    ) -> Result<()> {
        if let Self::Flat {
            slots,
            generation,
            cols,
        } = self
        {
            if let (Ok(total), Ok(shared), Ok(length), Ok(bends)) = (
                u32::try_from(cost.total),
                u32::try_from(cost.shared),
                u32::try_from(cost.length),
                u32::try_from(cost.bends),
            ) {
                let idx = Self::flat_index(*cols, pos);
                let parent_idx = match parent {
                    Some(parent_pos) => Self::flat_index(*cols, parent_pos) as u32,
                    None => NO_FLAT_PARENT,
                };
                slots[idx] = FlatStateSlot {
                    generation: *generation,
                    parent: parent_idx,
                    total,
                    shared,
                    length,
                    bends,
                };
                return Ok(());
            }
            self.promote_to_sparse()?;
        }
        if let Self::Sparse { costs, parents } = self {
            if !costs.contains_key(&pos) {
                costs
                    .try_reserve(1)
                    .map_err(|_| layout_allocation_failed())?;
                if parent.is_some() {
                    parents
                        .try_reserve(1)
                        .map_err(|_| layout_allocation_failed())?;
                }
            }
            costs.insert(pos, cost);
            if let Some(parent_pos) = parent {
                parents.insert(pos, parent_pos);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
fn find_path(
    geometry: SearchGeometry<'_>,
    channels: &channels::ChannelAxes,
    expansions_left: &mut usize,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Option<Vec<CanvasCoord>>> {
    find_path_with_allowance(
        geometry,
        channels,
        expansions_left,
        usize::MAX,
        resources,
        execution,
    )
}

fn find_path_with_allowance(
    geometry: SearchGeometry<'_>,
    channels: &channels::ChannelAxes,
    expansions_left: &mut usize,
    work_end: usize,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Option<Vec<CanvasCoord>>> {
    let attachments = Some(NodeAttachments {
        start: geometry.start.attachment,
        end: geometry.end.attachment,
    });
    for port in [geometry.start, geometry.end] {
        if geometry
            .groups
            .segment(port.attachment.contact, port.berth, resources, execution)?
            == FrameSegment::Blocked
            || !geometry.obstacles.scene.route_cell_is_clear(
                geometry.obstacles.routes,
                geometry.obstacles.owner,
                attachments,
                port.berth,
                axis_mask(port.attachment.outward),
                resources,
            )?
        {
            return Ok(None);
        }
        if geometry.start.berth != geometry.end.berth
            && !terminal_corridor_is_open(geometry, port, resources, execution)?
        {
            return Ok(None);
        }
    }
    let Some(point) = channels.locate(geometry.start.berth, resources, execution)? else {
        return Ok(None);
    };
    let initial = ChannelPosition {
        point,
        heading: geometry.start.attachment.outward,
    };
    let zero = Cost {
        total: 0,
        shared: 0,
        length: 0,
        bends: 0,
    };
    let mut open = BinaryHeap::new();
    let mut scratch_guard = geometry.obstacles.scene.astar_scratch.borrow_mut();
    let mut table = AStarStateTable::try_new(&mut scratch_guard, channels)?;
    table.insert(initial, zero, None)?;
    open.try_reserve(1)
        .map_err(|_| layout_allocation_failed())?;
    let goal_heading = geometry.end.attachment.outward.opposite();
    let initial_dist = distance(geometry.start.berth, geometry.end.berth, resources)?;
    let initial_bends = min_remaining_bends(
        geometry.start.berth,
        initial.heading,
        geometry.end.berth,
        goal_heading,
    );
    open.push(OpenEntry {
        position: initial,
        cost: zero,
        priority: Cost {
            total: initial_dist,
            shared: 0,
            length: initial_dist,
            bends: initial_bends,
        },
        sequence: 0,
    });
    let mut sequence = 0usize;
    while let Some(entry) = open.pop() {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        if table
            .get_cost(entry.position)
            .is_some_and(|cost| entry.cost > cost)
        {
            continue;
        }
        if *expansions_left == 0 || resources.layout_work_used() >= work_end {
            return Ok(None);
        }
        *expansions_left -= 1;
        let Some(coord) = channels.coord(entry.position.point) else {
            return Ok(None);
        };
        if coord == geometry.end.berth
            && entry.position.heading == geometry.end.attachment.outward.opposite()
        {
            return reconstruct_path(entry, &table, channels, resources, execution);
        }
        let mut dir_work = 0usize;
        for heading in DIRECTIONS {
            dir_work += 1;
            if heading == entry.position.heading.opposite()
                || (entry.position == initial && heading != initial.heading)
                || (geometry.start.marker_span > 1
                    && coord_in_terminal_berth_span(coord, geometry.start)
                    && heading != geometry.start.attachment.outward)
                || (geometry.end.marker_span > 1
                    && coord_in_terminal_berth_span(coord, geometry.end)
                    && heading != goal_heading)
            {
                continue;
            }
            dir_work += 1;
            let Some(next_point) = channels.neighbor_unchecked(entry.position.point, heading)
            else {
                continue;
            };
            let Some(next) = channels.coord(next_point) else {
                return Ok(None);
            };
            if (next == geometry.end.berth
                || (geometry.end.marker_span > 1
                    && coord_in_terminal_berth_span(next, geometry.end)))
                && heading != goal_heading
            {
                continue;
            }
            if dir_work > 0 {
                resources.charge_layout_work(dir_work)?;
                dir_work = 0;
            }
            let Some(segment) = channels::segment_cost(
                geometry,
                Position {
                    coord,
                    heading: entry.position.heading,
                },
                next,
                heading,
                resources,
                execution,
            )?
            else {
                continue;
            };
            let position = ChannelPosition {
                point: next_point,
                heading,
            };
            let shared = entry
                .cost
                .shared
                .checked_add(segment.shared)
                .ok_or_else(|| resources.work_overflow())?;
            let length = entry
                .cost
                .length
                .checked_add(segment.length)
                .ok_or_else(|| resources.work_overflow())?;
            let cost = Cost {
                total: length
                    .checked_add(shared)
                    .ok_or_else(|| resources.work_overflow())?,
                shared,
                length,
                bends: entry
                    .cost
                    .bends
                    .checked_add(usize::from(heading != entry.position.heading))
                    .ok_or_else(|| resources.work_overflow())?,
            };
            if table
                .get_cost(position)
                .is_some_and(|current| current <= cost)
            {
                continue;
            }
            table.insert(position, cost, Some(entry.position))?;
            sequence = sequence
                .checked_add(1)
                .ok_or_else(|| resources.work_overflow())?;
            open.try_reserve(1)
                .map_err(|_| layout_allocation_failed())?;
            let h_dist = next
                .x
                .abs_diff(geometry.end.berth.x)
                .checked_add(next.y.abs_diff(geometry.end.berth.y))
                .ok_or_else(|| resources.work_overflow())?;
            let h_bends = min_remaining_bends(next, heading, geometry.end.berth, goal_heading);
            open.push(OpenEntry {
                position,
                cost,
                sequence,
                priority: Cost {
                    total: cost
                        .total
                        .checked_add(h_dist)
                        .ok_or_else(|| resources.work_overflow())?,
                    shared: cost.shared,
                    length: cost
                        .length
                        .checked_add(h_dist)
                        .ok_or_else(|| resources.work_overflow())?,
                    bends: cost
                        .bends
                        .checked_add(h_bends)
                        .ok_or_else(|| resources.work_overflow())?,
                },
            });
        }
        if dir_work > 0 {
            resources.charge_layout_work(dir_work)?;
        }
    }
    Ok(None)
}

fn reconstruct_path(
    winner: OpenEntry,
    table: &AStarStateTable<'_>,
    channels: &channels::ChannelAxes,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Option<Vec<CanvasCoord>>> {
    reconstruct_path_from(
        winner.position,
        winner.cost.length,
        table,
        channels,
        resources,
        execution,
    )
}

fn reconstruct_path_from(
    end_position: ChannelPosition,
    expected_length: usize,
    table: &AStarStateTable<'_>,
    channels: &channels::ChannelAxes,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<Option<Vec<CanvasCoord>>> {
    execution.checkpoint(merman_model::OperationPhase::Layout)?;
    let mut path = Vec::new();
    path.try_reserve(resources.checked_work_add(expected_length, 1)?)
        .map_err(|_| layout_allocation_failed())?;
    let mut cursor = end_position;
    let Some(mut coord) = channels.coord(cursor.point) else {
        return Ok(None);
    };
    path.push(coord);
    while let Some(previous) = table.get_parent(cursor) {
        let Some(previous_coord) = channels.coord(previous.point) else {
            return Ok(None);
        };
        while coord != previous_coord {
            execution.checkpoint(merman_model::OperationPhase::Layout)?;
            resources.charge_layout_work(1)?;
            // Parent links join adjacent critical coordinates on one axis. Expand only
            // this winning chain; the frontier never stores intervening terminal cells.
            if coord.x < previous_coord.x {
                coord.x += 1;
            } else if coord.x > previous_coord.x {
                coord.x -= 1;
            } else if coord.y < previous_coord.y {
                coord.y += 1;
            } else {
                coord.y -= 1;
            }
            path.try_reserve(1)
                .map_err(|_| layout_allocation_failed())?;
            path.push(coord);
        }
        cursor = previous;
    }
    for index in 0..path.len() / 2 {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        let opposite = path.len() - 1 - index;
        path.swap(index, opposite);
    }
    Ok(Some(path))
}

// Unit traversal is used only for semantic inspection and forced-port preflight,
// never to generate search states.
fn unit_neighbor(
    coord: CanvasCoord,
    heading: StepDirection,
    bounds: CanvasCoord,
) -> Option<CanvasCoord> {
    match heading {
        StepDirection::Left => coord.x.checked_sub(1).map(|x| CanvasCoord { x, ..coord }),
        StepDirection::Up => coord.y.checked_sub(1).map(|y| CanvasCoord { y, ..coord }),
        StepDirection::Right if coord.x < bounds.x => Some(CanvasCoord {
            x: coord.x + 1,
            ..coord
        }),
        StepDirection::Down if coord.y < bounds.y => Some(CanvasCoord {
            y: coord.y + 1,
            ..coord
        }),
        _ => None,
    }
}

fn terminal_corridor_is_open(
    geometry: SearchGeometry<'_>,
    port: TerminalPort,
    resources: &mut ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<bool> {
    let attachments = Some(NodeAttachments {
        start: geometry.start.attachment,
        end: geometry.end.attachment,
    });
    let outward = port.attachment.outward;
    let mut previous = port.berth;
    loop {
        execution.checkpoint(merman_model::OperationPhase::Layout)?;
        resources.charge_layout_work(1)?;
        let Some(transit) = unit_neighbor(previous, outward, geometry.bounds) else {
            return Ok(false);
        };
        if geometry
            .groups
            .segment(previous, transit, resources, execution)?
            == FrameSegment::Blocked
            || !geometry.obstacles.scene.route_cell_is_clear(
                geometry.obstacles.routes,
                geometry.obstacles.owner,
                attachments,
                transit,
                axis_mask(outward),
                resources,
            )?
        {
            return Ok(false);
        }
        if transit == geometry.start.berth || transit == geometry.end.berth {
            return Ok(true);
        }
        // A frame crossing requires a straight run. Continue that forced corridor until
        // a legal turn is possible, rather than searching the scene for a sealed approach.
        for heading in DIRECTIONS {
            if heading == outward || heading == outward.opposite() {
                continue;
            }
            let Some(next) = unit_neighbor(transit, heading, geometry.bounds) else {
                continue;
            };
            let mask = direction_mask(outward.opposite()) | direction_mask(heading);
            if geometry
                .groups
                .segment(transit, next, resources, execution)?
                != FrameSegment::Blocked
                && geometry.obstacles.scene.route_cell_is_clear(
                    geometry.obstacles.routes,
                    geometry.obstacles.owner,
                    attachments,
                    transit,
                    mask,
                    resources,
                )?
                && geometry.obstacles.scene.route_cell_is_clear(
                    geometry.obstacles.routes,
                    geometry.obstacles.owner,
                    attachments,
                    next,
                    axis_mask(heading),
                    resources,
                )?
            {
                return Ok(true);
            }
        }
        previous = transit;
    }
}

fn axis_mask(heading: StepDirection) -> u8 {
    match heading {
        StepDirection::Left | StepDirection::Right => DIR_LEFT | DIR_RIGHT,
        StepDirection::Up | StepDirection::Down => DIR_UP | DIR_DOWN,
    }
}

fn direction_mask(heading: StepDirection) -> u8 {
    match heading {
        StepDirection::Left => DIR_LEFT,
        StepDirection::Right => DIR_RIGHT,
        StepDirection::Up => DIR_UP,
        StepDirection::Down => DIR_DOWN,
    }
}

fn distance(from: CanvasCoord, to: CanvasCoord, resources: &ResourceContext) -> Result<usize> {
    resources.checked_work_add(from.x.abs_diff(to.x), from.y.abs_diff(to.y))
}

#[cfg(test)]
mod tests;
