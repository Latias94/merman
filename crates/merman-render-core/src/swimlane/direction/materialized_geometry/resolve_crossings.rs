use super::common::*;
use crate::Result;
use crate::swimlane::config::ROUTE_TOUCH_TOLERANCE;
use crate::swimlane::direction::{LayoutWorkBudget, unordered_pair_count};
use indexmap::{IndexMap, IndexSet};

const ANCHOR: f64 = 20.0;
const EXTRA_CHANNEL_COUNT: usize = 2;
const MAX_ITERATIONS: usize = 4;
const MAX_PAIR_CANDIDATES_PER_EDGE: usize = 48;
const SIDES: [RectSide; 4] = [
    RectSide::Top,
    RectSide::Bottom,
    RectSide::Left,
    RectSide::Right,
];

#[derive(Debug, Clone, Copy)]
struct OutsideTracks {
    top: f64,
    bottom: f64,
    left: f64,
    right: f64,
}

impl OutsideTracks {
    fn for_side(self, side: RectSide) -> f64 {
        match side {
            RectSide::Top => self.top,
            RectSide::Bottom => self.bottom,
            RectSide::Left => self.left,
            RectSide::Right => self.right,
        }
    }
}

#[derive(Debug, Clone)]
struct CrossingPair {
    first: usize,
    second: usize,
}

#[derive(Debug, Clone)]
struct CrossingSnapshot {
    count: usize,
    pairs: Vec<CrossingPair>,
    edge_set: IndexSet<usize>,
    edges: Vec<usize>,
    base_segments: Vec<Vec<OrthogonalSegment>>,
    crossings_by_edge: Vec<usize>,
}

#[derive(Debug, Clone)]
struct PairCandidate {
    path: Vec<LayoutPoint>,
    segments: Vec<OrthogonalSegment>,
    shared_track_conflicts: ConflictSummary,
    replacement_affected: usize,
    total_bends: usize,
    length: f64,
}

#[derive(Debug, Clone, Copy)]
enum ConflictSummary {
    None,
    Single(usize),
    Multiple,
}

#[derive(Debug, Clone)]
struct PairOption {
    edge_index: usize,
    candidates: Vec<PairCandidate>,
}

#[derive(Debug, Clone)]
struct PairReplacementScore<'a> {
    paths: Option<[(usize, &'a [LayoutPoint]); 2]>,
    crossings: usize,
    bends: usize,
    length: f64,
}

struct PairCandidateSearch<'a> {
    edges: &'a [WorkingEdge],
    current: &'a CrossingSnapshot,
    node_info_by_id: &'a IndexMap<String, NodeBoundsInfo>,
    real_node_rects: &'a [RectEntry],
    outside: OutsideTracks,
}

struct PairScoringContext<'a> {
    edges: &'a [WorkingEdge],
    current: &'a CrossingSnapshot,
    current_bends: usize,
    current_length: f64,
    base_bends: &'a IndexMap<usize, usize>,
    base_lengths: &'a IndexMap<usize, f64>,
}

fn outside_tracks(node_info_by_id: &IndexMap<String, NodeBoundsInfo>) -> Option<OutsideTracks> {
    (!node_info_by_id.is_empty()).then(|| OutsideTracks {
        top: node_info_by_id
            .values()
            .map(|node| node.rect.top)
            .fold(f64::INFINITY, f64::min)
            - ANCHOR,
        bottom: node_info_by_id
            .values()
            .map(|node| node.rect.bottom)
            .fold(f64::NEG_INFINITY, f64::max)
            + ANCHOR,
        left: node_info_by_id
            .values()
            .map(|node| node.rect.left)
            .fold(f64::INFINITY, f64::min)
            - ANCHOR,
        right: node_info_by_id
            .values()
            .map(|node| node.rect.right)
            .fold(f64::NEG_INFINITY, f64::max)
            + ANCHOR,
    })
}

fn outward_tracks_for_side(
    side: RectSide,
    outside: OutsideTracks,
) -> [f64; EXTRA_CHANNEL_COUNT + 1] {
    let outward = if matches!(side, RectSide::Left | RectSide::Top) {
        -1.0
    } else {
        1.0
    };
    std::array::from_fn(|channel| outside.for_side(side) + outward * ANCHOR * channel as f64)
}

fn crossing_snapshot(edges: &[WorkingEdge]) -> CrossingSnapshot {
    let base_segments = segments_by_edge(edges);
    let mut count = 0;
    let mut pairs = Vec::new();
    let mut edge_set = IndexSet::new();
    let mut edge_order = Vec::new();
    let mut crossings_by_edge = vec![0; edges.len()];
    for (first, first_segments) in base_segments.iter().enumerate() {
        for (offset, second_segments) in base_segments[first + 1..].iter().enumerate() {
            let second = first + 1 + offset;
            let pair_count = crossing_count_between_segments(first_segments, second_segments);
            if pair_count == 0 {
                continue;
            }
            count += pair_count;
            crossings_by_edge[first] += pair_count;
            crossings_by_edge[second] += pair_count;
            pairs.push(CrossingPair { first, second });
            if edge_set.insert(first) {
                edge_order.push(first);
            }
            if edge_set.insert(second) {
                edge_order.push(second);
            }
        }
    }
    edge_order.sort_unstable();
    CrossingSnapshot {
        count,
        pairs,
        edge_set,
        edges: edge_order,
        base_segments,
        crossings_by_edge,
    }
}

fn crossing_count_with_replaced_edge(
    current: &CrossingSnapshot,
    edge_index: usize,
    candidate_segments: &[OrthogonalSegment],
) -> usize {
    let current_affected = current.crossings_by_edge[edge_index];
    let mut replacement_affected = 0;
    for (other_index, other_segments) in current.base_segments.iter().enumerate() {
        if other_index == edge_index {
            continue;
        }
        replacement_affected += if other_index < edge_index {
            crossing_count_between_segments(other_segments, candidate_segments)
        } else {
            crossing_count_between_segments(candidate_segments, other_segments)
        };
    }
    current.count - current_affected + replacement_affected
}

fn crossing_components(snapshot: &CrossingSnapshot) -> Vec<Vec<usize>> {
    let mut neighbors: IndexMap<usize, IndexSet<usize>> = IndexMap::new();
    for pair in &snapshot.pairs {
        neighbors.entry(pair.first).or_default().insert(pair.second);
        neighbors.entry(pair.second).or_default().insert(pair.first);
    }
    let mut components = Vec::new();
    let mut seen = IndexSet::new();
    for &edge_index in &snapshot.edges {
        if seen.contains(&edge_index) {
            continue;
        }
        let mut queue = vec![edge_index];
        let mut component = Vec::new();
        seen.insert(edge_index);
        while let Some(current) = queue.pop() {
            component.push(current);
            if let Some(next_edges) = neighbors.get(&current) {
                for &next in next_edges {
                    if seen.insert(next) {
                        queue.push(next);
                    }
                }
            }
        }
        component.sort_unstable();
        if component.len() > 1 {
            components.push(component);
        }
    }
    components
}

fn pair_search_groups(
    edges: &[WorkingEdge],
    snapshot: &CrossingSnapshot,
    work_budget: &mut LayoutWorkBudget,
) -> Result<Vec<Vec<usize>>> {
    work_budget.charge(
        snapshot
            .pairs
            .len()
            .saturating_mul(3)
            .saturating_add(snapshot.edges.len()),
    )?;
    let mut groups = Vec::new();
    for component in crossing_components(snapshot) {
        work_budget.charge(component.len().saturating_mul(3))?;
        let component_set: IndexSet<_> = component.iter().copied().collect();
        let endpoint_ids: IndexSet<_> = component
            .iter()
            .flat_map(|&edge_index| [edges[edge_index].from.clone(), edges[edge_index].to.clone()])
            .collect();
        let mut group = component;
        work_budget.charge(edges.len())?;
        for (edge_index, edge) in edges.iter().enumerate() {
            if !component_set.contains(&edge_index)
                && (endpoint_ids.contains(&edge.from) || endpoint_ids.contains(&edge.to))
            {
                group.push(edge_index);
            }
        }
        group.sort_unstable();
        groups.push(group);
    }
    Ok(groups)
}

fn path_has_segment_conflict(
    base_segments: &[Vec<OrthogonalSegment>],
    edge_index: usize,
    candidate_segments: &[OrthogonalSegment],
    work_budget: &mut LayoutWorkBudget,
) -> Result<bool> {
    work_budget.charge(base_segments.len().saturating_sub(1))?;
    Ok(base_segments
        .iter()
        .enumerate()
        .any(|(other_index, other_segments)| {
            other_index != edge_index
                && (shared_track_conflicts(candidate_segments, other_segments)
                    || segments_touch_at_bend(
                        candidate_segments,
                        other_segments,
                        ROUTE_TOUCH_TOLERANCE,
                    ))
        }))
}

fn path_hits_node(
    edge: &WorkingEdge,
    segments: &[OrthogonalSegment],
    real_node_rects: &[RectEntry],
    work_budget: &mut LayoutWorkBudget,
) -> Result<bool> {
    let excluded = endpoint_id_slices(edge);
    work_budget.charge(segments.len().saturating_mul(real_node_rects.len()))?;
    Ok(segments.iter().any(|segment| {
        segment_hits_any_rect(&segment.a, &segment.b, real_node_rects, &excluded, -2.0)
    }))
}

fn side_is_horizontal(side: RectSide) -> bool {
    matches!(side, RectSide::Left | RectSide::Right)
}

fn local_track_for_same_side(
    source: &LayoutPoint,
    side: RectSide,
    destination: &LayoutPoint,
) -> f64 {
    match side {
        RectSide::Left => source.x.min(destination.x) - ANCHOR,
        RectSide::Right => source.x.max(destination.x) + ANCHOR,
        RectSide::Top => source.y.min(destination.y) - ANCHOR,
        RectSide::Bottom => source.y.max(destination.y) + ANCHOR,
    }
}

fn visit_same_side_candidates(
    visit: &mut impl FnMut(&[LayoutPoint]) -> Result<()>,
    source: &LayoutPoint,
    source_side: RectSide,
    destination: &LayoutPoint,
    outside: OutsideTracks,
) -> Result<()> {
    let outward = if matches!(source_side, RectSide::Left | RectSide::Top) {
        -1.0
    } else {
        1.0
    };
    let seeds = [
        local_track_for_same_side(source, source_side, destination),
        outside.for_side(source_side),
    ];
    for seed in seeds {
        for channel in 0..=EXTRA_CHANNEL_COUNT {
            visit(&same_side_track_points(
                source,
                source_side,
                destination,
                seed + outward * ANCHOR * channel as f64,
            ))?;
        }
    }
    Ok(())
}

fn visit_horizontal_to_vertical_candidates(
    visit: &mut impl FnMut(&[LayoutPoint]) -> Result<()>,
    source: &LayoutPoint,
    source_side: RectSide,
    destination: &LayoutPoint,
    destination_side: RectSide,
    outside: OutsideTracks,
) -> Result<()> {
    for x_track in outward_tracks_for_side(source_side, outside) {
        for y_track in outward_tracks_for_side(destination_side, outside) {
            visit(&[
                source.clone(),
                LayoutPoint {
                    x: x_track,
                    y: source.y,
                },
                LayoutPoint {
                    x: x_track,
                    y: y_track,
                },
                LayoutPoint {
                    x: destination.x,
                    y: y_track,
                },
                destination.clone(),
            ])?;
        }
    }
    Ok(())
}

fn visit_vertical_to_horizontal_candidates(
    visit: &mut impl FnMut(&[LayoutPoint]) -> Result<()>,
    source: &LayoutPoint,
    source_side: RectSide,
    destination: &LayoutPoint,
    destination_side: RectSide,
    outside: OutsideTracks,
) -> Result<()> {
    for y_track in outward_tracks_for_side(source_side, outside) {
        for x_track in outward_tracks_for_side(destination_side, outside) {
            visit(&[
                source.clone(),
                LayoutPoint {
                    x: source.x,
                    y: y_track,
                },
                LayoutPoint {
                    x: x_track,
                    y: y_track,
                },
                LayoutPoint {
                    x: x_track,
                    y: destination.y,
                },
                destination.clone(),
            ])?;
        }
    }
    Ok(())
}

fn visit_horizontal_pair_candidates(
    visit: &mut impl FnMut(&[LayoutPoint]) -> Result<()>,
    source: &LayoutPoint,
    source_side: RectSide,
    destination: &LayoutPoint,
    destination_side: RectSide,
    outside: OutsideTracks,
) -> Result<()> {
    let y_tracks =
        [RectSide::Top, RectSide::Bottom].map(|side| outward_tracks_for_side(side, outside));
    for source_track in outward_tracks_for_side(source_side, outside) {
        for destination_track in outward_tracks_for_side(destination_side, outside) {
            for &y_track in y_tracks.as_flattened() {
                visit(&[
                    source.clone(),
                    LayoutPoint {
                        x: source_track,
                        y: source.y,
                    },
                    LayoutPoint {
                        x: source_track,
                        y: y_track,
                    },
                    LayoutPoint {
                        x: destination_track,
                        y: y_track,
                    },
                    LayoutPoint {
                        x: destination_track,
                        y: destination.y,
                    },
                    destination.clone(),
                ])?;
            }
        }
    }
    Ok(())
}

fn visit_vertical_pair_candidates(
    visit: &mut impl FnMut(&[LayoutPoint]) -> Result<()>,
    source: &LayoutPoint,
    source_side: RectSide,
    destination: &LayoutPoint,
    destination_side: RectSide,
    outside: OutsideTracks,
) -> Result<()> {
    let x_tracks =
        [RectSide::Left, RectSide::Right].map(|side| outward_tracks_for_side(side, outside));
    for source_track in outward_tracks_for_side(source_side, outside) {
        for destination_track in outward_tracks_for_side(destination_side, outside) {
            for &x_track in x_tracks.as_flattened() {
                visit(&[
                    source.clone(),
                    LayoutPoint {
                        x: source.x,
                        y: source_track,
                    },
                    LayoutPoint {
                        x: x_track,
                        y: source_track,
                    },
                    LayoutPoint {
                        x: x_track,
                        y: destination_track,
                    },
                    LayoutPoint {
                        x: destination.x,
                        y: destination_track,
                    },
                    destination.clone(),
                ])?;
            }
        }
    }
    Ok(())
}

fn visit_candidates_for_sides(
    source: &LayoutPoint,
    source_side: RectSide,
    destination: &LayoutPoint,
    destination_side: RectSide,
    outside: OutsideTracks,
    visit: &mut impl FnMut(&[LayoutPoint]) -> Result<()>,
) -> Result<()> {
    if let Some(result) = map_orthogonal_port_path(
        source,
        source_side,
        destination,
        destination_side,
        ANCHOR,
        EPSILON,
        &mut *visit,
    ) {
        result?;
    }
    if source_side == destination_side {
        visit_same_side_candidates(visit, source, source_side, destination, outside)?;
    }
    let source_horizontal = side_is_horizontal(source_side);
    let destination_horizontal = side_is_horizontal(destination_side);
    if source_horizontal && !destination_horizontal {
        visit_horizontal_to_vertical_candidates(
            visit,
            source,
            source_side,
            destination,
            destination_side,
            outside,
        )
    } else if !source_horizontal && destination_horizontal {
        visit_vertical_to_horizontal_candidates(
            visit,
            source,
            source_side,
            destination,
            destination_side,
            outside,
        )
    } else if source_horizontal {
        visit_horizontal_pair_candidates(
            visit,
            source,
            source_side,
            destination,
            destination_side,
            outside,
        )
    } else {
        visit_vertical_pair_candidates(
            visit,
            source,
            source_side,
            destination,
            destination_side,
            outside,
        )
    }
}

fn visit_vertical_departure_outer_track_candidates(
    visit: &mut impl FnMut(&[LayoutPoint]) -> Result<()>,
    first: &LayoutPoint,
    departure: &LayoutPoint,
    destination_node: &NodeBoundsInfo,
    outside: OutsideTracks,
) -> Result<()> {
    let external_x_tracks =
        [RectSide::Left, RectSide::Right].map(|side| outward_tracks_for_side(side, outside));
    let external_y_tracks =
        [RectSide::Top, RectSide::Bottom].map(|side| outward_tracks_for_side(side, outside));
    for side in SIDES {
        let destination = port_for_rect_side(destination_node, side);
        let side_tracks = outward_tracks_for_side(side, outside);
        let target_y_tracks = if side_is_horizontal(side) {
            external_y_tracks.as_flattened()
        } else {
            side_tracks.as_slice()
        };
        for &track in external_x_tracks.as_flattened() {
            if side_is_horizontal(side) {
                visit(&[
                    first.clone(),
                    departure.clone(),
                    LayoutPoint {
                        x: track,
                        y: departure.y,
                    },
                    LayoutPoint {
                        x: track,
                        y: destination.y,
                    },
                    destination.clone(),
                ])?;
            }
            for &target_track in target_y_tracks {
                visit(&[
                    first.clone(),
                    departure.clone(),
                    LayoutPoint {
                        x: track,
                        y: departure.y,
                    },
                    LayoutPoint {
                        x: track,
                        y: target_track,
                    },
                    LayoutPoint {
                        x: destination.x,
                        y: target_track,
                    },
                    destination.clone(),
                ])?;
            }
        }
    }
    Ok(())
}

fn visit_horizontal_departure_outer_track_candidates(
    visit: &mut impl FnMut(&[LayoutPoint]) -> Result<()>,
    first: &LayoutPoint,
    departure: &LayoutPoint,
    destination_node: &NodeBoundsInfo,
    outside: OutsideTracks,
) -> Result<()> {
    let external_x_tracks =
        [RectSide::Left, RectSide::Right].map(|side| outward_tracks_for_side(side, outside));
    let external_y_tracks =
        [RectSide::Top, RectSide::Bottom].map(|side| outward_tracks_for_side(side, outside));
    for side in SIDES {
        let destination = port_for_rect_side(destination_node, side);
        let side_tracks = outward_tracks_for_side(side, outside);
        let target_x_tracks = if side_is_horizontal(side) {
            side_tracks.as_slice()
        } else {
            external_x_tracks.as_flattened()
        };
        for &track in external_y_tracks.as_flattened() {
            if !side_is_horizontal(side) {
                visit(&[
                    first.clone(),
                    departure.clone(),
                    LayoutPoint {
                        x: departure.x,
                        y: track,
                    },
                    LayoutPoint {
                        x: destination.x,
                        y: track,
                    },
                    destination.clone(),
                ])?;
            }
            for &target_track in target_x_tracks {
                visit(&[
                    first.clone(),
                    departure.clone(),
                    LayoutPoint {
                        x: departure.x,
                        y: track,
                    },
                    LayoutPoint {
                        x: target_track,
                        y: track,
                    },
                    LayoutPoint {
                        x: target_track,
                        y: destination.y,
                    },
                    destination.clone(),
                ])?;
            }
        }
    }
    Ok(())
}

fn visit_terminal_preserving_outer_track_candidates(
    edge: &WorkingEdge,
    destination_node: &NodeBoundsInfo,
    outside: OutsideTracks,
    visit: &mut impl FnMut(&[LayoutPoint]) -> Result<()>,
) -> Result<()> {
    if edge.from.is_empty() {
        return Ok(());
    }
    let points = dedupe_consecutive_points(&edge.points, EPSILON);
    if points.len() < 4 {
        return Ok(());
    }
    let first = &points[0];
    let departure = &points[1];
    if is_vertical_segment(first, departure, EPSILON) {
        visit_vertical_departure_outer_track_candidates(
            visit,
            first,
            departure,
            destination_node,
            outside,
        )?;
    } else if is_horizontal_segment(first, departure, EPSILON) {
        visit_horizontal_departure_outer_track_candidates(
            visit,
            first,
            departure,
            destination_node,
            outside,
        )?;
    }
    Ok(())
}

#[derive(Default)]
struct CandidateScratch {
    points: Vec<LayoutPoint>,
    segments: Vec<OrthogonalSegment>,
}

impl CandidateScratch {
    fn normalize(&mut self, points: &[LayoutPoint]) -> bool {
        dedupe_consecutive_points_into(points, EPSILON, &mut self.points);
        simplify_polyline_in_place(&mut self.points);
        self.segments.clear();
        self.segments
            .extend(orthogonal_segments(&self.points, EPSILON));
        self.segments.len() == self.points.len().saturating_sub(1)
    }
}

#[derive(Default)]
struct CandidateDedupe {
    seen: IndexSet<Vec<[u64; 2]>>,
    key: Vec<[u64; 2]>,
}

impl CandidateDedupe {
    fn insert(&mut self, points: &[LayoutPoint]) -> bool {
        self.key.clear();
        self.key.extend(candidate_key_coordinates(points));
        !self.seen.contains(self.key.as_slice()) && self.seen.insert(self.key.clone())
    }
}

fn visit_candidate_paths(
    edge: &WorkingEdge,
    node_info_by_id: &IndexMap<String, NodeBoundsInfo>,
    outside: OutsideTracks,
    mut visit: impl FnMut(&[LayoutPoint], &[OrthogonalSegment]) -> Result<()>,
) -> Result<()> {
    let (Some(source_node), Some(destination_node)) = (
        node_info_by_id.get(&edge.from),
        node_info_by_id.get(&edge.to),
    ) else {
        return Ok(());
    };
    let mut scratch = CandidateScratch::default();
    let mut dedupe = CandidateDedupe::default();
    for source_side in SIDES {
        let source_port = port_for_rect_side(source_node, source_side);
        for destination_side in SIDES {
            dedupe.seen.clear();
            visit_candidates_for_sides(
                &source_port,
                source_side,
                &port_for_rect_side(destination_node, destination_side),
                destination_side,
                outside,
                &mut |points| {
                    if scratch.normalize(points)
                        && scratch.points.len() >= 2
                        && dedupe.insert(&scratch.points)
                    {
                        visit(&scratch.points, &scratch.segments)?;
                    }
                    Ok(())
                },
            )?;
        }
    }
    visit_terminal_preserving_outer_track_candidates(
        edge,
        destination_node,
        outside,
        &mut |points| {
            if scratch.normalize(points) {
                visit(&scratch.points, &scratch.segments)?;
            }
            Ok(())
        },
    )
}

fn shared_track_conflicts_for(
    edge_index: usize,
    candidate_segments: &[OrthogonalSegment],
    base_segments: &[Vec<OrthogonalSegment>],
    work_budget: &mut LayoutWorkBudget,
) -> Result<ConflictSummary> {
    work_budget.charge(base_segments.len().saturating_sub(1))?;
    let mut conflicts = ConflictSummary::None;
    for (other_index, other_segments) in base_segments.iter().enumerate() {
        if other_index == edge_index {
            continue;
        }
        if shared_track_conflicts(candidate_segments, other_segments)
            || segments_touch_at_bend(candidate_segments, other_segments, ROUTE_TOUCH_TOLERANCE)
        {
            conflicts = match conflicts {
                ConflictSummary::None => ConflictSummary::Single(other_index),
                ConflictSummary::Single(_) | ConflictSummary::Multiple => ConflictSummary::Multiple,
            };
        }
    }
    Ok(conflicts)
}

fn pair_candidates_for(
    search: &PairCandidateSearch<'_>,
    edge_index: usize,
    work_budget: &mut LayoutWorkBudget,
) -> Result<Vec<PairCandidate>> {
    struct ScoredCandidate {
        path: Vec<LayoutPoint>,
        segments: Vec<OrthogonalSegment>,
        crossings: usize,
        bends: usize,
        length: f64,
    }

    let edges = search.edges;
    let unaffected_crossings = search.current.count - search.current.crossings_by_edge[edge_index];
    let mut dedupe = CandidateDedupe::default();
    let mut candidates = Vec::new();
    visit_candidate_paths(
        &edges[edge_index],
        search.node_info_by_id,
        search.outside,
        |candidate, candidate_segments| {
            work_budget.charge(1)?;
            if path_hits_node(
                &edges[edge_index],
                candidate_segments,
                search.real_node_rects,
                work_budget,
            )? || candidate.len() < 2
                || !dedupe.insert(candidate)
            {
                return Ok(());
            }
            work_budget.charge(edges.len().saturating_sub(1))?;
            let replacement_affected: usize = (0..edges.len())
                .filter(|&other_index| other_index != edge_index)
                .map(|other_index| {
                    crossing_count_between_segments(
                        candidate_segments,
                        &search.current.base_segments[other_index],
                    )
                })
                .sum();
            let crossings = unaffected_crossings + replacement_affected;
            if crossings <= search.current.count {
                candidates.push(ScoredCandidate {
                    path: candidate.to_vec(),
                    segments: candidate_segments.to_vec(),
                    crossings,
                    bends: orthogonal_bend_points(candidate_segments).count(),
                    length: manhattan_path_length(candidate),
                });
            }
            Ok(())
        },
    )?;
    candidates.sort_by(|first, second| {
        first
            .crossings
            .cmp(&second.crossings)
            .then_with(|| first.bends.cmp(&second.bends))
            .then_with(|| first.length.total_cmp(&second.length))
    });
    let mut retained = Vec::with_capacity(candidates.len().min(MAX_PAIR_CANDIDATES_PER_EDGE));
    for candidate in candidates.into_iter().take(MAX_PAIR_CANDIDATES_PER_EDGE) {
        retained.push(PairCandidate {
            shared_track_conflicts: shared_track_conflicts_for(
                edge_index,
                &candidate.segments,
                &search.current.base_segments,
                work_budget,
            )?,
            path: candidate.path,
            segments: candidate.segments,
            replacement_affected: candidate.crossings - unaffected_crossings,
            total_bends: candidate.bends,
            length: candidate.length,
        });
    }
    Ok(retained)
}

fn pair_crossing_count(
    context: &PairScoringContext<'_>,
    first_edge: usize,
    first_candidate: &PairCandidate,
    second_edge: usize,
    second_candidate: &PairCandidate,
    work_budget: &mut LayoutWorkBudget,
) -> Result<usize> {
    work_budget.charge(context.current.pairs.len())?;
    let base = &context.current.base_segments;
    let between = crossing_count_between_segments(
        &base[first_edge.min(second_edge)],
        &base[first_edge.max(second_edge)],
    );
    let current_affected = context.current.crossings_by_edge[first_edge] - between
        + context.current.crossings_by_edge[second_edge];
    work_budget
        .charge(1usize.saturating_add(context.edges.len().saturating_sub(2).saturating_mul(2)))?;
    let first_affected = first_candidate.replacement_affected
        - crossing_count_between_segments(&first_candidate.segments, &base[second_edge]);
    let second_affected = second_candidate.replacement_affected
        - crossing_count_between_segments(&second_candidate.segments, &base[first_edge]);
    let replacement_affected = first_affected
        + second_affected
        + crossing_count_between_segments(&first_candidate.segments, &second_candidate.segments);
    Ok(context.current.count - current_affected + replacement_affected)
}

fn conflicts_only_with(candidate: &PairCandidate, edge_index: usize) -> bool {
    match candidate.shared_track_conflicts {
        ConflictSummary::None => true,
        ConflictSummary::Single(conflict) => conflict == edge_index,
        ConflictSummary::Multiple => false,
    }
}

fn candidates_share_track(first: &PairCandidate, second: &PairCandidate) -> bool {
    shared_track_conflicts(&first.segments, &second.segments)
        || segments_touch_at_bend(&first.segments, &second.segments, ROUTE_TOUCH_TOLERANCE)
}

fn pair_candidates_are_compatible(
    first: &PairOption,
    first_candidate: &PairCandidate,
    second: &PairOption,
    second_candidate: &PairCandidate,
) -> bool {
    conflicts_only_with(first_candidate, second.edge_index)
        && conflicts_only_with(second_candidate, first.edge_index)
        && !candidates_share_track(first_candidate, second_candidate)
}

fn score_pair_replacement<'a>(
    context: &PairScoringContext<'_>,
    first: &PairOption,
    first_candidate: &'a PairCandidate,
    second: &PairOption,
    second_candidate: &'a PairCandidate,
    work_budget: &mut LayoutWorkBudget,
) -> Result<Option<PairReplacementScore<'a>>> {
    let crossings = pair_crossing_count(
        context,
        first.edge_index,
        first_candidate,
        second.edge_index,
        second_candidate,
        work_budget,
    )?;
    if crossings >= context.current.count {
        return Ok(None);
    }
    Ok(Some(PairReplacementScore {
        paths: Some([
            (first.edge_index, &first_candidate.path),
            (second.edge_index, &second_candidate.path),
        ]),
        crossings,
        bends: context.current_bends
            - context.base_bends[&first.edge_index]
            - context.base_bends[&second.edge_index]
            + first_candidate.total_bends
            + second_candidate.total_bends,
        length: context.current_length
            - context.base_lengths[&first.edge_index]
            - context.base_lengths[&second.edge_index]
            + first_candidate.length
            + second_candidate.length,
    }))
}

fn pair_score_is_better(
    candidate: &PairReplacementScore<'_>,
    best: &PairReplacementScore<'_>,
) -> bool {
    candidate.crossings < best.crossings
        || (candidate.crossings == best.crossings
            && (candidate.bends < best.bends
                || (candidate.bends == best.bends && candidate.length < best.length)))
}

fn best_score_for_option_pair<'a>(
    context: &PairScoringContext<'_>,
    first: &'a PairOption,
    second: &'a PairOption,
    mut best: PairReplacementScore<'a>,
    work_budget: &mut LayoutWorkBudget,
) -> Result<PairReplacementScore<'a>> {
    for first_candidate in &first.candidates {
        for second_candidate in &second.candidates {
            work_budget.charge(1)?;
            if !pair_candidates_are_compatible(first, first_candidate, second, second_candidate) {
                continue;
            }
            let Some(score) = score_pair_replacement(
                context,
                first,
                first_candidate,
                second,
                second_candidate,
                work_budget,
            )?
            else {
                continue;
            };
            if pair_score_is_better(&score, &best) {
                best = score;
            }
        }
    }
    Ok(best)
}

fn best_paired_replacement(
    edges: &[WorkingEdge],
    current: &CrossingSnapshot,
    node_info_by_id: &IndexMap<String, NodeBoundsInfo>,
    real_node_rects: &[RectEntry],
    outside: OutsideTracks,
    work_budget: &mut LayoutWorkBudget,
) -> Result<Option<ReplacementMap>> {
    let empty = ReplacementMap::new();
    let current_bends = checked_total_bends(edges, &empty, work_budget)?;
    work_budget.charge(edges.len())?;
    let current_length: f64 = (0..edges.len())
        .map(|edge_index| manhattan_path_length(&points_for(edges, edge_index, &empty)))
        .sum();
    work_budget.charge(edges.len())?;
    work_budget.charge(current.pairs.len())?;
    work_budget.charge(edges.len())?;
    let base_bends: IndexMap<_, _> = (0..edges.len())
        .map(|edge_index| {
            (
                edge_index,
                count_orthogonal_bends(&points_for(edges, edge_index, &empty), EPSILON),
            )
        })
        .collect();
    work_budget.charge(edges.len())?;
    let base_lengths: IndexMap<_, _> = (0..edges.len())
        .map(|edge_index| {
            (
                edge_index,
                manhattan_path_length(&points_for(edges, edge_index, &empty)),
            )
        })
        .collect();
    let candidate_search = PairCandidateSearch {
        edges,
        current,
        node_info_by_id,
        real_node_rects,
        outside,
    };
    let groups = pair_search_groups(edges, current, work_budget)?;
    let mut options_by_edge = IndexMap::new();
    for group in &groups {
        for &edge_index in group {
            if options_by_edge.contains_key(&edge_index) {
                continue;
            }
            let candidates = pair_candidates_for(&candidate_search, edge_index, work_budget)?;
            if !candidates.is_empty() {
                options_by_edge.insert(
                    edge_index,
                    PairOption {
                        edge_index,
                        candidates,
                    },
                );
            }
        }
    }

    let scoring = PairScoringContext {
        edges,
        current,
        current_bends,
        current_length,
        base_bends: &base_bends,
        base_lengths: &base_lengths,
    };

    let mut best = PairReplacementScore {
        paths: None,
        crossings: current.count,
        bends: current_bends,
        length: current_length,
    };
    for group in groups {
        let crossing_edge_set: IndexSet<_> = group
            .iter()
            .copied()
            .filter(|edge_index| current.edge_set.contains(edge_index))
            .collect();
        let options: Vec<_> = group
            .iter()
            .filter_map(|edge_index| options_by_edge.get(edge_index))
            .collect();
        for first_index in 0..options.len() {
            for second_index in first_index + 1..options.len() {
                work_budget.charge(1)?;
                let first = options[first_index];
                let second = options[second_index];
                if !crossing_edge_set.contains(&first.edge_index)
                    && !crossing_edge_set.contains(&second.edge_index)
                {
                    continue;
                }
                best = best_score_for_option_pair(&scoring, first, second, best, work_budget)?;
            }
        }
    }
    Ok(best.paths.map(|paths| {
        paths
            .into_iter()
            .map(|(edge_index, path)| (edge_index, path.to_vec()))
            .collect()
    }))
}

pub(in crate::swimlane::direction) fn resolve_rendered_orthogonal_crossings(
    layout: &mut WorkingLayout,
    work_budget: &mut LayoutWorkBudget,
) -> Result<()> {
    work_budget.charge(layout.nodes.len())?;
    let (node_info_by_id, real_node_rects) = collect_real_node_bounds(layout);
    work_budget.charge(node_info_by_id.len().saturating_mul(4))?;
    let Some(outside) = outside_tracks(&node_info_by_id) else {
        return Ok(());
    };

    for _ in 0..MAX_ITERATIONS {
        work_budget.charge(unordered_pair_count(layout.original_edges.len()))?;
        let current = crossing_snapshot(&layout.original_edges);
        if current.count == 0 {
            return Ok(());
        }
        let mut best_edge = None;
        let mut best_path = Vec::new();
        let mut best_crossings = current.count;
        let mut best_bends = usize::MAX;

        for &edge_index in &current.edges {
            let current_edge_bends =
                orthogonal_bend_points(&current.base_segments[edge_index]).count();
            visit_candidate_paths(
                &layout.original_edges[edge_index],
                &node_info_by_id,
                outside,
                |candidate, candidate_segments| {
                    work_budget.charge(1)?;
                    let rejected = path_hits_node(
                        &layout.original_edges[edge_index],
                        candidate_segments,
                        &real_node_rects,
                        work_budget,
                    )? || path_has_segment_conflict(
                        &current.base_segments,
                        edge_index,
                        candidate_segments,
                        work_budget,
                    )?;
                    // Both scoring charges apply to every candidate, even one rejected for a conflict.
                    work_budget.charge(current.pairs.len())?;
                    work_budget.charge(unordered_pair_count(layout.original_edges.len()))?;
                    if rejected {
                        return Ok(());
                    }
                    let candidate_crossings =
                        crossing_count_with_replaced_edge(&current, edge_index, candidate_segments);
                    let candidate_bends = orthogonal_bend_points(candidate_segments).count();
                    let improves_current_edge = candidate_crossings < current.count
                        || (candidate_crossings == current.count
                            && candidate_bends < current_edge_bends);
                    if !improves_current_edge
                        || candidate_crossings > best_crossings
                        || (candidate_crossings == best_crossings && candidate_bends >= best_bends)
                    {
                        return Ok(());
                    }
                    best_edge = Some(edge_index);
                    best_path.clear();
                    best_path.extend_from_slice(candidate);
                    best_crossings = candidate_crossings;
                    best_bends = candidate_bends;
                    Ok(())
                },
            )?;
        }
        if let Some(edge_index) = best_edge {
            layout.original_edges[edge_index].points = best_path;
            continue;
        }

        let Some(replacements) = best_paired_replacement(
            &layout.original_edges,
            &current,
            &node_info_by_id,
            &real_node_rects,
            outside,
            work_budget,
        )?
        else {
            return Ok(());
        };
        apply_replacements(&mut layout.original_edges, replacements);
    }
    Ok(())
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use crate::resources::{RenderResourcePolicy, ResourceLimitId};

    fn edge(id: &str, y: f64) -> WorkingEdge {
        WorkingEdge {
            id: id.to_string(),
            from: format!("{id}-from"),
            to: format!("{id}-to"),
            reference_id: id.to_string(),
            label_node_id: None,
            reversed_for_layout: false,
            points: vec![LayoutPoint { x: 0.0, y }, LayoutPoint { x: 20.0, y }],
        }
    }

    #[test]
    fn single_edge_crossing_count_matches_full_replacement() {
        let point = |x, y| LayoutPoint { x, y };
        let offset = EPSILON * 0.75;
        let bent = WorkingEdge {
            points: vec![
                point(5.0, -5.0),
                point(5.0, -5.0),
                point(5.0 + offset, -5.0),
                point(5.0 - offset, 15.0),
                point(15.0, 5.0),
                point(15.0, -5.0),
            ],
            ..edge("bent", 0.0)
        };
        let edges = [edge("top", 0.0), bent, edge("bottom", 10.0)];
        let current = crossing_snapshot(&edges);
        assert_eq!(current.count, 3);

        for (edge_index, candidate, expected) in [
            (0, &[][..], 1),
            (1, &edges[1].points[..4], 2),
            (2, edges[0].points.as_slice(), 4),
        ] {
            let full = strict_crossing_count(
                &edges,
                &ReplacementMap::from_iter([(edge_index, candidate.to_vec())]),
            );
            assert_eq!(full, expected, "edge {edge_index}");
            assert_eq!(
                crossing_count_with_replaced_edge(
                    &current,
                    edge_index,
                    &segments_for(&dedupe_consecutive_points(candidate, EPSILON)),
                ),
                full,
                "edge {edge_index}"
            );
        }
    }

    fn pair_candidate(path: Vec<LayoutPoint>, replacement_affected: usize) -> PairCandidate {
        PairCandidate {
            segments: segments_for(&path),
            length: manhattan_path_length(&path),
            total_bends: count_orthogonal_bends(&path, EPSILON),
            path,
            shared_track_conflicts: ConflictSummary::None,
            replacement_affected,
        }
    }

    #[test]
    fn paired_candidate_unit_can_pass_before_internal_edge_pair_scoring_is_rejected() {
        let edges = vec![
            edge("first", 0.0),
            edge("second", 10.0),
            edge("third", 20.0),
            edge("fourth", 30.0),
        ];
        let current = crossing_snapshot(&edges);
        let base_bends = (0..edges.len()).map(|index| (index, 0)).collect();
        let base_lengths = (0..edges.len()).map(|index| (index, 20.0)).collect();
        let context = PairScoringContext {
            edges: &edges,
            current: &current,
            current_bends: 0,
            current_length: 80.0,
            base_bends: &base_bends,
            base_lengths: &base_lengths,
        };
        let first = PairOption {
            edge_index: 0,
            candidates: vec![pair_candidate(edges[0].points.clone(), 0)],
        };
        let second = PairOption {
            edge_index: 1,
            candidates: vec![pair_candidate(edges[1].points.clone(), 0)],
        };
        let best = PairReplacementScore {
            paths: None,
            crossings: 1,
            bends: 0,
            length: 80.0,
        };
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
            .unwrap();
        let mut budget = LayoutWorkBudget::new(policy, 0).unwrap();

        let error =
            best_score_for_option_pair(&context, &first, &second, best, &mut budget).unwrap_err();
        let crate::Error::ResourceLimitExceeded(error) = error else {
            panic!("expected max_layout_work_units resource limit error");
        };
        assert_eq!(error.actual, 6);
        assert_eq!(error.max, 1);
        assert_eq!(budget.used(), 1);
    }

    #[test]
    fn paired_crossing_count_matches_full_replacement_at_the_work_boundary() {
        let vertical_path = |track| {
            vec![
                LayoutPoint { x: track, y: -10.0 },
                LayoutPoint { x: track, y: 20.0 },
            ]
        };
        let edges = [
            edge("first", 0.0),
            WorkingEdge {
                points: vertical_path(10.0),
                ..edge("second", 0.0)
            },
            edge("third", 5.0),
            WorkingEdge {
                points: vertical_path(15.0),
                ..edge("fourth", 0.0)
            },
        ];
        let current = crossing_snapshot(&edges);
        let first_candidate = pair_candidate(edge("replacement", 10.0).points, 2);
        let second_candidate = pair_candidate(vertical_path(5.0), 2);
        let full = strict_crossing_count(
            &edges,
            &ReplacementMap::from_iter([
                (0, first_candidate.path.clone()),
                (1, second_candidate.path.clone()),
            ]),
        );
        assert_eq!(full, 4);

        let context = PairScoringContext {
            edges: &edges,
            current: &current,
            current_bends: 0,
            current_length: 100.0,
            base_bends: &IndexMap::new(),
            base_lengths: &IndexMap::new(),
        };
        let budget_at = |max| {
            let policy = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, max)
                .unwrap();
            LayoutWorkBudget::new(policy, 0).unwrap()
        };
        let score = |budget: &mut LayoutWorkBudget| {
            pair_crossing_count(&context, 0, &first_candidate, 1, &second_candidate, budget)
        };

        let mut exact = budget_at(9);
        assert_eq!(score(&mut exact).unwrap(), full);
        assert_eq!(exact.used(), 9);
        let mut short = budget_at(8);
        let crate::Error::ResourceLimitExceeded(error) = score(&mut short).unwrap_err() else {
            panic!("expected max_layout_work_units resource limit error");
        };
        assert_eq!(error.max, 8);
        assert_eq!(error.actual, 9);
        assert_eq!(short.used(), 4);
    }
}
