use super::{
    InkRect, label_rect, marker_envelopes, overlaps, overlaps_x, point, rect, shaft_bounds,
};
use crate::Result;
use crate::architecture::shoal::ROUTE_CORNER_RADIUS;
use crate::graph_layout::canonical::RouteContours;
use crate::graph_layout::contour::ShapePortProfile;
use crate::graph_layout::ir::{MeasuredGraph, SolvedGraph};
use crate::graph_layout::route_paint::RouteStyle;
use crate::layout_work::OperationLayoutWorkControl;
use merman_layout_shoal::geom::{Bounds, Bvh, BvhEntry};
use merman_layout_shoal::{LayoutError, RoutePoint, grid::JunctionWires};
use std::ops::ControlFlow::Continue;

pub(in crate::architecture::shoal) fn seat_group_titles(
    graph: &MeasuredGraph,
    solved: &mut SolvedGraph,
    (profiles, group_radius): (&[ShapePortProfile], f64),
    (clearance, route_style): (f64, RouteStyle),
    junction_wires: &[JunctionWires],
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    if solved.edges.is_empty() || solved.groups.iter().all(|group| group.title.is_none()) {
        return Ok(());
    }

    let corner = match route_style {
        RouteStyle::Curved => ROUTE_CORNER_RADIUS,
        RouteStyle::Rounded(radius) => radius,
        _ => 0.0,
    };
    let mut obstacles = Vec::new();
    for edge in &solved.edges {
        collect_shaft(&mut obstacles, &edge.points, corner, work)?;
        if let Some(label) = &edge.label {
            work.try_reserve_vec(&mut obstacles, 1)?;
            obstacles.push(label_rect(label));
        }
    }
    for wire in junction_wires.iter().flat_map(|wire| &wire.points) {
        collect_shaft(&mut obstacles, wire, corner, work)?;
    }
    let markers = marker_envelopes(
        graph,
        RouteContours { solved, profiles },
        group_radius,
        work,
    )?;
    obstacles
        .try_reserve(markers.len())
        .map_err(|_| work.map_shoal_error(LayoutError::AllocationLimit))?;
    obstacles.extend(markers.into_iter().map(|(_, marker)| marker));
    let index = Bvh::build_controlled(obstacles, spatial_bounds, work)
        .map_err(|error| work.map_shoal_error(error))?;

    let mut intervals = Vec::new();
    for group in &mut solved.groups {
        work.charge_adapter(1)?;
        let Some(title) = &mut group.title else {
            continue;
        };
        let title_ink = label_rect(title);
        let start = free_title_start(
            &index,
            rect(group.rect),
            title_ink,
            clearance,
            &mut intervals,
            work,
        )?;
        group.title_struck = start.is_none();
        if let Some(x) = start {
            title.x += x - title_ink.x0;
        }
    }
    Ok(())
}

fn free_title_start(
    index: &Bvh<InkRect>,
    frame: InkRect,
    title: InkRect,
    clearance: f64,
    intervals: &mut Vec<(f64, f64)>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<f64>> {
    let margin = (title.y0 - frame.y0).max(0.0);
    let left = (frame.x0 + margin).min(title.x0);
    let right = (frame.x1 - margin).max(title.x1);
    let band = InkRect::new(left, title.y0, right, title.y1)
        .inflate(0.0, clearance)
        .intersect(frame);
    let padded_ink_in_band = |ink: InkRect| {
        // Require frame overlap before reserving stroke and baseline clearance.
        let padded = ink.inflate(clearance, 0.0);
        (overlaps(frame, ink) && overlaps(band, padded)).then_some(padded)
    };
    intervals.clear();
    let mut crosses_title = false;
    let _ = index.visit(|entry| -> Result<_> {
        work.charge_adapter(1)?;
        let ink = match entry {
            BvhEntry::Node(bounds) => {
                let ink = InkRect::new(bounds.x[0], bounds.y[0], bounds.x[1], bounds.y[1]);
                return Ok(Continue(padded_ink_in_band(ink).is_some()));
            }
            BvhEntry::Item(&ink) => padded_ink_in_band(ink),
        };
        if let Some(ink) = ink {
            crosses_title |= overlaps_x(title, ink);
            intervals
                .try_reserve(1)
                .map_err(|_| work.map_shoal_error(LayoutError::AllocationLimit))?;
            intervals.push((ink.x0.max(left), ink.x1.min(right)));
        }
        Ok(Continue(true))
    })?;
    if !crosses_title {
        return Ok(Some(title.x0));
    }
    work.charge_adapter(
        work.checked_mul(intervals.len(), intervals.len().max(1).ilog2() as usize + 1)?,
    )?;
    intervals.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    Ok(nearest_free_start(left, right, title, intervals))
}

fn collect_shaft(
    obstacles: &mut Vec<InkRect>,
    points: &[RoutePoint],
    corner: f64,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    work.charge_adapter(points.len())?;
    let entries = work.checked_mul(points.len(), 1 + usize::from(corner > 0.0))?;
    obstacles
        .try_reserve(entries)
        .map_err(|_| work.map_shoal_error(LayoutError::AllocationLimit))?;
    for (i, leg) in points.windows(2).enumerate() {
        obstacles.push(shaft_bounds(leg));
        if corner > 0.0
            && let Some(&next) = points.get(i + 2)
        {
            let (a, b, c) = (point(leg[0]), point(leg[1]), point(next));
            let incoming = a - b;
            let outgoing = c - b;
            if (incoming.x * outgoing.y != 0.0 || incoming.y * outgoing.x != 0.0)
                && incoming.dot(outgoing) == 0.0
            {
                let radius = corner.min(incoming.hypot()).min(outgoing.hypot());
                // Keep the corner envelope local to the bend's height.
                obstacles.push(InkRect::from_points(
                    b + incoming.normalize() * radius,
                    b + outgoing.normalize() * radius,
                ));
            }
        }
    }
    Ok(())
}

fn nearest_free_start(
    left: f64,
    right: f64,
    title: InkRect,
    intervals: &[(f64, f64)],
) -> Option<f64> {
    let mut start = left;
    let mut best = None;
    let mut distance = f64::INFINITY;
    for (lo, hi) in intervals.iter().copied().chain([(right, right)]) {
        let end = lo - title.width();
        if start <= end {
            let x = title.x0.clamp(start, end);
            let shift = (x - title.x0).abs();
            if shift < distance {
                best = Some(x);
                distance = shift;
            }
        }
        start = start.max(hi);
    }
    best
}

fn spatial_bounds(ink: &InkRect) -> Bounds {
    Bounds {
        x: [ink.x0, ink.x1],
        y: [ink.y0, ink.y1],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph_layout::ir::Axis;
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};

    #[test]
    fn architecture_title_gap_localizes_bends_to_the_title_band() {
        let mut work = OperationLayoutWorkControl::new(std::sync::Arc::new(
            OperationWorkMeter::new(RenderResourcePolicy::constrained()),
        ));
        let frame = InkRect::new(0.0, 0.0, 165.0, 100.0);
        let title = InkRect::new(52.0, 24.0, 92.0, 36.0);
        let knot = |(x, y)| RoutePoint::new(x, y, Axis::Vertical);
        let b = [
            (34.0, -5.0),
            (34.0, 0.0),
            (34.0, 31.0),
            (62.0, 31.0),
            (62.0, 80.0),
        ]
        .map(knot);
        let mut intervals = Vec::new();
        for (x, expected) in [(115.0, Some(64.0)), (100.0, None)] {
            let straight = [(x, -5.0), (x, 0.0), (x, 80.0)].map(knot);
            let mut legs = Vec::new();
            collect_shaft(&mut legs, &b, 0.0, &mut work).unwrap();
            collect_shaft(&mut legs, &straight, 0.0, &mut work).unwrap();
            let index = Bvh::build_controlled(legs, spatial_bounds, &mut work).unwrap();
            assert_eq!(
                free_title_start(&index, frame, title, 2.0, &mut intervals, &mut work).unwrap(),
                expected
            );
        }
        let distant_bend = [(44.0, 80.0), (44.0, 4.0), (82.0, 4.0)].map(knot);
        let mut legs = Vec::new();
        collect_shaft(&mut legs, &distant_bend, 10.0, &mut work).unwrap();
        let index = Bvh::build_controlled(legs, spatial_bounds, &mut work).unwrap();
        assert_eq!(
            free_title_start(&index, frame, title, 2.0, &mut intervals, &mut work).unwrap(),
            Some(title.x0)
        );
    }

    #[test]
    fn title_padding_does_not_reseat_a_heading_for_a_shaft_outside_its_group() {
        let mut work = OperationLayoutWorkControl::new(std::sync::Arc::new(
            OperationWorkMeter::new(RenderResourcePolicy::constrained()),
        ));
        let frame = InkRect::new(0.0, 0.0, 165.0, 100.0);
        let title = InkRect::new(24.0, 6.0, 96.0, 26.0);
        let shaft = InkRect::new(4.0, -4.0, 161.0, -2.0);
        let index = Bvh::build_controlled(vec![shaft], spatial_bounds, &mut work).unwrap();
        assert_eq!(
            free_title_start(&index, frame, title, 12.0, &mut Vec::new(), &mut work).unwrap(),
            Some(title.x0)
        );
    }

    #[test]
    fn title_clearance_ignores_exterior_side_shafts() {
        let mut work = OperationLayoutWorkControl::new(std::sync::Arc::new(
            OperationWorkMeter::new(RenderResourcePolicy::constrained()),
        ));
        let frame = InkRect::new(0.0, 0.0, 165.0, 100.0);
        let mut intervals = Vec::new();
        for (title_x, shaft_x, expected_start) in
            [(6.0, -2.0, 6.0), (87.0, 167.0, 87.0), (6.0, 16.0, 28.0)]
        {
            let title = InkRect::new(title_x, 6.0, title_x + 72.0, 26.0);
            let shaft = InkRect::new(shaft_x, -4.0, shaft_x, 40.0);
            let index = Bvh::build_controlled(vec![shaft], spatial_bounds, &mut work).unwrap();
            assert_eq!(
                free_title_start(&index, frame, title, 12.0, &mut intervals, &mut work).unwrap(),
                Some(expected_start),
                "shaft at {shaft_x}"
            );
        }
    }
}
