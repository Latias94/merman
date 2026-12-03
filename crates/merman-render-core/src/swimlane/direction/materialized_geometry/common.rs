pub(super) use crate::LayoutPoint;
use crate::Result;
pub(super) use crate::swimlane::direction::geometry::{
    EPSILON, NodeBoundsInfo, OrthogonalSegment, RectBounds, RectEntry, RectSide,
    build_orthogonal_port_path, build_same_side_track_path, collect_node_rect_entries,
    collect_real_node_bounds, count_orthogonal_bends, dedupe_consecutive_points,
    is_horizontal_segment, is_vertical_segment, orthogonal_bend_points,
    orthogonal_segments_for_points, orthogonal_segments_strictly_cross, overlap_length,
    port_for_rect_side, rect_of_node_bounds, same_axis_segment_overlap_length, same_point, same_x,
    same_y, segment_hits_any_rect, segments_touch_at_bend, simplify_polyline,
};
use crate::swimlane::direction::{LayoutWorkBudget, unordered_pair_count};
pub(super) use crate::swimlane::working::{WorkingEdge, WorkingLayout, WorkingNode};
use indexmap::{IndexMap, IndexSet};

pub(super) const MINIMUM_SHARED_LENGTH: f64 = 8.0;
pub(super) type ReplacementMap = IndexMap<usize, Vec<LayoutPoint>>;
pub(super) type ReplacementSegments = IndexMap<usize, Vec<OrthogonalSegment>>;

pub(super) fn points_for(
    edges: &[WorkingEdge],
    edge_index: usize,
    replacements: &ReplacementMap,
) -> Vec<LayoutPoint> {
    dedupe_consecutive_points(
        replacements
            .get(&edge_index)
            .unwrap_or(&edges[edge_index].points),
        EPSILON,
    )
}

pub(super) fn segments_for(points: &[LayoutPoint]) -> Vec<OrthogonalSegment> {
    orthogonal_segments_for_points(points, EPSILON)
}

pub(super) fn deduped_segments_for(points: &[LayoutPoint]) -> Vec<OrthogonalSegment> {
    segments_for(&dedupe_consecutive_points(points, EPSILON))
}

pub(super) fn crossing_count_between_segments(
    first: &[OrthogonalSegment],
    second: &[OrthogonalSegment],
) -> usize {
    first
        .iter()
        .map(|first_segment| {
            second
                .iter()
                .filter(|second_segment| {
                    orthogonal_segments_strictly_cross(
                        &first_segment.a,
                        &first_segment.b,
                        &second_segment.a,
                        &second_segment.b,
                        EPSILON,
                    )
                })
                .count()
        })
        .sum()
}

pub(super) fn segments_by_edge(edges: &[WorkingEdge]) -> Vec<Vec<OrthogonalSegment>> {
    edges
        .iter()
        .map(|edge| deduped_segments_for(&edge.points))
        .collect()
}

fn count_crossings(segments: &[Vec<OrthogonalSegment>]) -> usize {
    let mut count = 0;
    for (first_index, first) in segments.iter().enumerate() {
        for second in &segments[first_index + 1..] {
            count += crossing_count_between_segments(first, second);
        }
    }
    count
}

#[cfg(test)]
pub(super) fn strict_crossing_count(edges: &[WorkingEdge], replacements: &ReplacementMap) -> usize {
    let segments: Vec<_> = (0..edges.len())
        .map(|edge_index| segments_for(&points_for(edges, edge_index, replacements)))
        .collect();
    count_crossings(&segments)
}

pub(super) struct CrossingBaseline {
    pub(super) segments: Vec<Vec<OrthogonalSegment>>,
    pub(super) count: usize,
}

impl CrossingBaseline {
    pub(super) fn checked(
        edges: &[WorkingEdge],
        work_budget: &mut LayoutWorkBudget,
    ) -> Result<Self> {
        work_budget.charge(unordered_pair_count(edges.len()))?;
        let segments = segments_by_edge(edges);
        let count = count_crossings(&segments);
        Ok(Self { segments, count })
    }

    pub(super) fn affected_pairs<'a>(
        &self,
        changed: &'a ReplacementSegments,
    ) -> impl Iterator<Item = (usize, usize)> + 'a {
        let edge_count = self.segments.len();
        changed.keys().flat_map(move |&edge| {
            (0..edge_count)
                .filter(move |&other| {
                    other != edge && (other > edge || !changed.contains_key(&other))
                })
                .map(move |other| (edge.min(other), edge.max(other)))
        })
    }

    pub(super) fn segments_after<'a>(
        &'a self,
        edge: usize,
        changed: &'a ReplacementSegments,
    ) -> &'a [OrthogonalSegment] {
        changed.get(&edge).unwrap_or(&self.segments[edge])
    }

    pub(super) fn checked_count_after(
        &self,
        changed: &ReplacementSegments,
        work_budget: &mut LayoutWorkBudget,
    ) -> Result<usize> {
        work_budget.charge(unordered_pair_count(self.segments.len()))?;
        let mut removed = 0;
        let mut added = 0;
        for (first, second) in self.affected_pairs(changed) {
            removed +=
                crossing_count_between_segments(&self.segments[first], &self.segments[second]);
            added += crossing_count_between_segments(
                self.segments_after(first, changed),
                self.segments_after(second, changed),
            );
        }
        Ok(self.count - removed + added)
    }

    pub(super) fn checked_count_with_edge(
        &self,
        edge: usize,
        points: &[LayoutPoint],
        work_budget: &mut LayoutWorkBudget,
    ) -> Result<usize> {
        work_budget.charge(unordered_pair_count(self.segments.len()))?;
        let candidate = deduped_segments_for(points);
        let mut removed = 0;
        let mut added = 0;
        for (other, segments) in self.segments.iter().enumerate() {
            if other < edge {
                removed += crossing_count_between_segments(segments, &self.segments[edge]);
                added += crossing_count_between_segments(segments, &candidate);
            } else if other > edge {
                removed += crossing_count_between_segments(&self.segments[edge], segments);
                added += crossing_count_between_segments(&candidate, segments);
            }
        }
        Ok(self.count - removed + added)
    }

    pub(super) fn checked_bend_count(&self, work_budget: &mut LayoutWorkBudget) -> Result<usize> {
        work_budget.charge(self.segments.len())?;
        Ok(self
            .segments
            .iter()
            .map(|segments| orthogonal_bend_points(segments).count())
            .sum())
    }

    pub(super) fn checked_bends_after(
        &self,
        baseline_bends: usize,
        changed: &ReplacementSegments,
        work_budget: &mut LayoutWorkBudget,
    ) -> Result<usize> {
        work_budget.charge(self.segments.len())?;
        let removed: usize = changed
            .keys()
            .map(|&edge| orthogonal_bend_points(&self.segments[edge]).count())
            .sum();
        let added: usize = changed
            .values()
            .map(|segments| orthogonal_bend_points(segments).count())
            .sum();
        Ok(baseline_bends - removed + added)
    }
}

pub(super) fn total_bends(edges: &[WorkingEdge], replacements: &ReplacementMap) -> usize {
    (0..edges.len())
        .map(|edge_index| {
            count_orthogonal_bends(&points_for(edges, edge_index, replacements), EPSILON)
        })
        .sum()
}

pub(super) fn checked_total_bends(
    edges: &[WorkingEdge],
    replacements: &ReplacementMap,
    work_budget: &mut LayoutWorkBudget,
) -> Result<usize> {
    work_budget.charge(edges.len())?;
    Ok(total_bends(edges, replacements))
}

pub(super) fn euclidean_path_length(points: &[LayoutPoint]) -> f64 {
    segments_for(points)
        .iter()
        .map(|segment| (segment.a.x - segment.b.x).hypot(segment.a.y - segment.b.y))
        .sum()
}

pub(super) fn manhattan_path_length(points: &[LayoutPoint]) -> f64 {
    points
        .windows(2)
        .map(|pair| (pair[1].x - pair[0].x).abs() + (pair[1].y - pair[0].y).abs())
        .sum()
}

pub(super) fn endpoint_id_slices(edge: &WorkingEdge) -> [&str; 2] {
    [edge.from.as_str(), edge.to.as_str()]
}

pub(super) fn path_hits_rects(
    edge: &WorkingEdge,
    path: &[LayoutPoint],
    real_node_rects: &[RectEntry],
    label_rects: &[RectEntry],
    buffer: f64,
) -> bool {
    let excluded = endpoint_id_slices(edge);
    segments_for(path).iter().any(|segment| {
        segment_hits_any_rect(&segment.a, &segment.b, real_node_rects, &excluded, -buffer)
            || segment_hits_any_rect(&segment.a, &segment.b, label_rects, &[], -buffer)
    })
}

pub(super) fn shared_track_conflicts(
    candidate_segments: &[OrthogonalSegment],
    other_segments: &[OrthogonalSegment],
) -> bool {
    candidate_segments.iter().any(|candidate| {
        other_segments.iter().any(|other| {
            same_axis_segment_overlap_length(candidate, other, 0.5) >= MINIMUM_SHARED_LENGTH
        })
    })
}

pub(super) fn apply_replacements(edges: &mut [WorkingEdge], replacements: ReplacementMap) {
    for (edge_index, points) in replacements {
        edges[edge_index].points = points;
    }
}

pub(super) fn push_orthogonal_candidate(
    candidates: &mut Vec<Vec<LayoutPoint>>,
    points: Vec<LayoutPoint>,
) {
    let candidate = simplify_polyline(&dedupe_consecutive_points(&points, EPSILON));
    if segments_for(&candidate).len() == candidate.len().saturating_sub(1) {
        candidates.push(candidate);
    }
}

fn coordinate_key(value: f64) -> u64 {
    const SCALE: f64 = 1000.0;
    // Above 2^43, adjacent floats are more than one thousandth apart.
    const DISTINCT_AT_THREE_DECIMALS: f64 = (1_u64 << 43) as f64;

    let magnitude = value.abs();
    if value.is_nan() {
        return f64::NAN.to_bits();
    }
    if magnitude >= DISTINCT_AT_THREE_DECIMALS {
        return value.to_bits();
    }
    let scaled = magnitude * SCALE;
    // Only a rounded midpoint needs the sign of the exact multiplication's residual.
    let rounded = if scaled.fract() == 0.5 {
        match magnitude.mul_add(SCALE, -scaled).partial_cmp(&0.0) {
            Some(std::cmp::Ordering::Less) => scaled.floor(),
            Some(std::cmp::Ordering::Greater) => scaled.ceil(),
            _ => scaled.round_ties_even(),
        }
    } else {
        scaled.round_ties_even()
    };
    (value.to_bits() & (1 << 63)) | rounded as u64
}

pub(super) fn candidate_key(points: &[LayoutPoint]) -> Vec<[u64; 2]> {
    points
        .iter()
        .map(|point| [coordinate_key(point.x), coordinate_key(point.y)])
        .collect()
}

pub(super) fn dedupe_candidate_paths(
    candidates: impl IntoIterator<Item = Vec<LayoutPoint>>,
) -> Vec<Vec<LayoutPoint>> {
    let mut seen = IndexSet::new();
    candidates
        .into_iter()
        .map(|candidate| dedupe_consecutive_points(&candidate, EPSILON))
        .filter(|candidate| candidate.len() >= 2 && seen.insert(candidate_key(candidate)))
        .collect()
}
