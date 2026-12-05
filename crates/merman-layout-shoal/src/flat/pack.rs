//! Translate complete components together, including middle/terminal labels and fixed-side detours.

use super::component_cache::{ComponentCache, ReusedLayout};
use super::route_scene::marker_footprints;
use super::*;
use crate::geom::Bounds;
use crate::work::reserved;
use crate::{
    ComponentPacking, EdgeGeometry, Endpoint, LayoutOutput, LayoutStats, PackingPolicy, Point,
    Rect, ShapeContourHint, Side, WidthPolicy,
};
use std::collections::VecDeque;

const PRECISION: LayoutError = LayoutError::Precision("layout exceeds coordinate precision");
const WIDTH_SCALES: [f64; 4] = [0.75, 1.0, 1.25, 1.5];
const SPAN_VISITS_PER_TILE: usize = 32;
const MAX_SPAN_VISITS: usize = 131_072;
type Placement = (Vec<Point>, Size);

fn orient(vertical: bool, x: f64, y: f64) -> (f64, f64) {
    if vertical { (y, x) } else { (x, y) }
}

/// Keep a collapsed footprint in the packer's occupied interval even with no padding.
fn reserve_zero_extent(start: f64, padded_end: f64, extent: f64) -> f64 {
    if extent == 0.0 && padded_end == start {
        start.next_up()
    } else {
        padded_end
    }
}

impl Drawing {
    fn transform(&mut self, direction: Direction, origin: Point, at: Point) {
        let point = |x: f64, y: f64| {
            let (x, y) = match direction {
                Direction::Down => (x, y),
                Direction::Up => (x, -y),
                Direction::Right => (y, x),
                Direction::Left => (-y, x),
            };
            Point {
                // Normalize first so a small packing step survives a large local origin.
                x: (x - origin.x) + at.x,
                y: (y - origin.y) + at.y,
            }
        };
        let swap_axes = matches!(direction, Direction::Right | Direction::Left);
        for rect in &mut self.nodes {
            let far = point(rect.x + rect.width, rect.y + rect.height);
            let near = point(rect.x, rect.y);
            rect.x = near.x.min(far.x);
            rect.y = near.y.min(far.y);
            if swap_axes {
                std::mem::swap(&mut rect.width, &mut rect.height);
            }
        }
        for (_, e) in &mut self.edges {
            e.ports = (
                physical_side(direction, e.ports.0),
                physical_side(direction, e.ports.1),
            );
            for p in &mut e.points {
                let q = point(p.x, p.y);
                (p.x, p.y) = (q.x, q.y);
                if swap_axes {
                    p.axis = match p.axis {
                        crate::Axis::Vertical => crate::Axis::Horizontal,
                        crate::Axis::Horizontal => crate::Axis::Vertical,
                    };
                }
            }
            for p in [
                &mut e.label_center,
                &mut e.start_label_center,
                &mut e.end_label_center,
            ]
            .into_iter()
            .flatten()
            {
                *p = point(p.x, p.y);
            }
        }
    }

    fn bounds(
        &self,
        graph: &Graph,
        include_markers: bool,
        work: &mut Work<'_>,
    ) -> LayoutResult<Rect> {
        let mut box_ = Bounds {
            x: [f64::INFINITY, f64::NEG_INFINITY],
            y: [f64::INFINITY, f64::NEG_INFINITY],
        };
        let mut include = |b: Bounds| -> LayoutResult<()> {
            if !b.finite() {
                return Err(PRECISION);
            }
            box_ = box_.union(b);
            Ok(())
        };
        for &r in &self.nodes {
            work.visit(1)?;
            include(Bounds::of(r))?;
        }
        for (id, geom) in &self.edges {
            let e = &graph.edges[*id as usize];
            for (center, size) in [
                (geom.label_center, e.label),
                (geom.start_label_center, e.start_label),
                (geom.end_label_center, e.end_label),
            ] {
                match (center, size) {
                    (Some(p), Some(s)) => {
                        work.visit(1)?;
                        include(Bounds::centered(p, s))?;
                    }
                    (None, None) => {}
                    _ => {
                        return Err(LayoutError::InvalidInput(
                            "missing or unexpected label geometry",
                        ));
                    }
                }
            }
            for p in &geom.points {
                work.visit(1)?;
                include(Bounds {
                    x: [p.x; 2],
                    y: [p.y; 2],
                })?;
            }
            if include_markers {
                for (contact, side, marker) in [
                    (geom.points.first(), geom.ports.0, e.start_marker),
                    (geom.points.last(), geom.ports.1, e.end_marker),
                ] {
                    if marker.length == 0.0 || marker.width == 0.0 {
                        continue;
                    }
                    work.visit(1)?;
                    let contact = contact.ok_or(PRECISION)?;
                    if let Some(m) = Bounds::marker_footprint(
                        Point {
                            x: contact.x,
                            y: contact.y,
                        },
                        side,
                        marker,
                    ) {
                        include(m)?;
                    }
                }
            }
        }
        let (width, height) = (box_.x[1] - box_.x[0], box_.y[1] - box_.y[0]);
        if !width.is_finite() || !height.is_finite() {
            return Err(PRECISION);
        }
        Ok(Rect {
            x: box_.x[0],
            y: box_.y[0],
            width,
            height,
        })
    }
}

pub(super) struct Tile {
    ids: Vec<u32>,
    ranks: Vec<u32>,
    drawing: TileDrawing,
    bounds: Rect,
    x_outsets: [f64; 2],
}

enum TileDrawing {
    Owned(Drawing),
    Shared(ReusedLayout),
}

impl Tile {
    pub(super) fn new(
        ids: Vec<u32>,
        ranks: Vec<u32>,
        mut drawing: Drawing,
        graph: &Graph,
        width_policy: WidthPolicy,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        drawing.transform(graph.direction, Point::default(), Point::default());
        let bounds = drawing.bounds(
            graph,
            matches!(width_policy, WidthPolicy::FitWidth(_)),
            work,
        )?;
        let mut x_outsets = [0.0_f64; 2];
        if matches!(width_policy, WidthPolicy::FitWidth(_))
            && !graph.fit_width_node_outsets.is_empty()
        {
            for (&id, rect) in ids.iter().zip(&drawing.nodes) {
                work.visit(1)?;
                let [left, right] = graph.fit_width_node_outsets[id as usize];
                x_outsets[0] = x_outsets[0].max(left - (rect.x - bounds.x));
                x_outsets[1] =
                    x_outsets[1].max((rect.x - bounds.x) + rect.width + right - bounds.width);
            }
        }
        Ok(Self {
            ids,
            ranks,
            drawing: TileDrawing::Owned(drawing),
            bounds,
            x_outsets,
        })
    }

    pub(super) fn reused(ids: Vec<u32>, cached: ReusedLayout, bounds: Rect) -> Self {
        Self {
            ids,
            ranks: Vec::new(),
            bounds,
            drawing: TileDrawing::Shared(cached),
            x_outsets: [0.0; 2],
        }
    }

    pub(super) fn owned(&self) -> (&Drawing, &[u32]) {
        match &self.drawing {
            TileDrawing::Owned(drawing) => (drawing, &self.ranks),
            TileDrawing::Shared(_) => unreachable!("only fresh tiles record local geometry"),
        }
    }

    pub(super) fn bounds(&self) -> Rect {
        self.bounds
    }

    pub(super) fn ids(&self) -> &[u32] {
        &self.ids
    }

    fn include_x_paint(&self, [lo, hi]: [f64; 2], x: f64) -> [f64; 2] {
        [
            lo.min(x - self.x_outsets[0]),
            hi.max(x + self.bounds.width + self.x_outsets[1]),
        ]
    }

    /// Include empty swimlanes in the single tile and return its cross-axis translation.
    #[cfg(feature = "lanes")]
    pub(super) fn cover_columns(&mut self, span: f64, direction: Direction) -> LayoutResult<f64> {
        let (start, length) = match direction.axis() {
            crate::Axis::Vertical => (&mut self.bounds.x, &mut self.bounds.width),
            crate::Axis::Horizontal => (&mut self.bounds.y, &mut self.bounds.height),
        };
        let end = (*start + *length).max(span);
        *start = start.min(0.0);
        *length = end - *start;
        if !length.is_finite() {
            return Err(PRECISION);
        }
        Ok(-*start)
    }
}

fn shelves(
    tiles: &[Tile],
    gap: f64,
    limit: f64,
    vertical: bool,
    fit_paint: bool,
    work: &mut Work<'_>,
) -> LayoutResult<Placement> {
    work.charge(tiles.len())?;
    let mut positions = reserved(tiles.len())?;
    let (mut row, mut col, mut height, mut width) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    let mut painted = [0.0; 2];
    for tile in tiles {
        let (w, h) = orient(vertical, tile.bounds.width, tile.bounds.height);
        // Ink participates in the width test while the layout gaps still separate the boxes.
        let exceeds_paint = fit_paint && {
            let [lo, hi] = tile.include_x_paint(painted, col);
            hi - lo > limit.max(painted[1] - painted[0])
        };
        if col > 0.0 && (col + w > limit || exceeds_paint) {
            row = reserve_zero_extent(row, row + (height + gap), height);
            col = 0.0;
            height = 0.0;
        }
        if fit_paint {
            painted = tile.include_x_paint(painted, col);
        }
        let (x, y) = orient(vertical, col, row);
        if (w > 0.0 && col + w <= col) || (h > 0.0 && row + h <= row) {
            return Err(PRECISION);
        }
        positions.push(Point { x, y });
        width = width.max(col + w);
        height = height.max(h);
        col = reserve_zero_extent(col, col + (w + gap), w);
    }
    let (w, h) = orient(vertical, width, row + height);
    if !w.is_finite() || !h.is_finite() {
        return Err(PRECISION);
    }
    Ok((
        positions,
        Size {
            width: w,
            height: h,
        },
    ))
}

fn aspect_measure(
    tiles: &[Tile],
    gap: f64,
    vertical: bool,
    work: &mut Work<'_>,
) -> LayoutResult<(f64, f64)> {
    let (mut area, mut widest) = (0.0, 0.0_f64);
    for tile in tiles {
        work.visit(1)?;
        let b = tile.bounds;
        area += (b.width + gap) * (b.height + gap);
        widest = widest.max(if vertical { b.height } else { b.width });
    }
    Ok((area, widest))
}

fn aspect_shelves(
    tiles: &[Tile],
    gap: f64,
    limit: f64,
    vertical: bool,
    root_ratio: f64,
    work: &mut Work<'_>,
) -> LayoutResult<Placement> {
    let wrap = shelves(tiles, gap, limit, vertical, false, work)?;
    let strip = shelves(tiles, gap, f64::INFINITY, vertical, false, work)?;
    let error = |s: Size| {
        let (w, h) = (s.width / root_ratio, s.height * root_ratio);
        if w > 0.0 && h > 0.0 {
            w.max(h) / w.min(h)
        } else {
            f64::INFINITY
        }
    };
    Ok(if error(strip.1) < error(wrap.1) {
        strip
    } else {
        wrap
    })
}

/// A span begins at the preceding end, with a final zero-depth span extending to infinity.
#[derive(Clone, Copy)]
struct Span {
    end: f64,
    depth: f64,
}

fn skyline_place(
    tiles: &[Tile],
    gap: f64,
    limit: f64,
    vertical: bool,
    work: &mut Work<'_>,
) -> LayoutResult<Option<Placement>> {
    let slots = tiles
        .len()
        .checked_add(1)
        .ok_or(WorkError::ArithmeticOverflow)?;
    let allocation_charge = tiles
        .len()
        .checked_add(slots)
        .and_then(|v| v.checked_add(slots))
        .ok_or(WorkError::ArithmeticOverflow)?;
    work.charge(allocation_charge)?;
    let mut remaining = (tiles.len() * SPAN_VISITS_PER_TILE)
        .min(MAX_SPAN_VISITS)
        .saturating_sub(allocation_charge);
    let mut positions = reserved(tiles.len())?;
    let mut spans = reserved(slots)?;
    let mut peaks: VecDeque<usize> = VecDeque::from(reserved(slots)?);
    spans.push(Span {
        end: f64::INFINITY,
        depth: 0.0,
    });
    let (mut across, mut along) = (0.0_f64, 0.0_f64);
    for tile in tiles {
        if spans.len() > remaining {
            return Ok(None);
        }
        remaining -= spans.len();
        work.visit(spans.len())?;
        let (w, h) = orient(vertical, tile.bounds.width, tile.bounds.height);
        peaks.clear();
        let (mut x, mut next, mut best) = (0.0, 0, None::<(usize, f64, f64)>);
        for (first, span) in spans.iter().enumerate() {
            let right = x + w;
            let end = reserve_zero_extent(x, right + gap, w);
            if right > limit || !end.is_finite() {
                break;
            }
            if peaks.front().is_some_and(|&i| i < first) {
                peaks.pop_front();
            }
            while next <= first || spans[next - 1].end < end {
                while peaks
                    .back()
                    .is_some_and(|&i| spans[i].depth <= spans[next].depth)
                {
                    peaks.pop_back();
                }
                peaks.push_back(next);
                next += 1;
            }
            let y = spans[peaks[0]].depth;
            if best.is_none_or(|(_, _, best_y)| y < best_y) {
                best = Some((first, x, y));
            }
            if y == 0.0 {
                break;
            }
            x = span.end;
        }
        let Some((mut first, x, y)) = best else {
            return Ok(None);
        };
        let (right, bottom) = (x + w, y + h);
        let mut end = reserve_zero_extent(x, right + gap, w);
        let depth = reserve_zero_extent(y, bottom + gap, h);
        if !end.is_finite()
            || !depth.is_finite()
            || end <= x
            || depth <= y
            || (w > 0.0 && right <= x)
            || (h > 0.0 && bottom <= y)
            || (gap > 0.0 && (end <= right || depth <= bottom))
        {
            return Ok(None);
        }
        let (physical_x, physical_y) = orient(vertical, x, y);
        positions.push(Point {
            x: physical_x,
            y: physical_y,
        });
        across = across.max(right);
        along = along.max(bottom);
        let mut past = spans.partition_point(|span| span.end <= end);
        if first > 0 && spans[first - 1].depth == depth {
            first -= 1;
        }
        if spans[past].depth == depth {
            end = spans[past].end;
            past += 1;
        }
        drop(spans.splice(first..past, [Span { end, depth }]));
    }
    let (width, height) = orient(vertical, across, along);
    Ok(Some((positions, Size { width, height })))
}

fn balanced_skyline(
    tiles: &[Tile],
    gap: f64,
    target_ratio: f64,
    vertical: bool,
    work: &mut Work<'_>,
) -> LayoutResult<Placement> {
    if tiles.len() < 2 {
        return shelves(tiles, gap, f64::INFINITY, vertical, false, work);
    }
    let (area, widest) = aspect_measure(tiles, gap, vertical, work)?;
    let root_ratio = target_ratio.sqrt();
    let estimate = if vertical {
        area.sqrt() / root_ratio
    } else {
        area.sqrt() * root_ratio
    };
    let mut best = aspect_shelves(tiles, gap, estimate.max(widest), vertical, root_ratio, work)?;
    if tiles.len() > MAX_SPAN_VISITS || !estimate.is_finite() {
        return Ok(best);
    }
    let score = |s: Size| {
        if s.width <= 0.0 || s.height <= 0.0 {
            return (f64::INFINITY, f64::INFINITY);
        }
        (
            (s.width / root_ratio).max(s.height * root_ratio),
            s.width * s.height,
        )
    };
    let mut best_score = score(best.1);
    let mut previous_limit = -1.0;
    for scale in WIDTH_SCALES {
        let limit = (estimate * scale).max(widest);
        if limit <= previous_limit || !limit.is_finite() {
            continue;
        }
        previous_limit = limit;
        if let Some(trial) = skyline_place(tiles, gap, limit, vertical, work)? {
            let trial_score = score(trial.1);
            if trial_score < best_score {
                best = trial;
                best_score = trial_score;
            }
        }
    }
    Ok(best)
}

pub(super) fn assemble(
    tiles: Vec<Tile>,
    graph: &Graph,
    options: &Options,
    stats: LayoutStats,
    cache: Option<&ComponentCache>,
    work: &mut Work<'_>,
) -> LayoutResult<LayoutOutput> {
    let gap = options.spacing.component;
    let horizontal = matches!(graph.direction, Direction::Left | Direction::Right);
    let (positions, bounds) = match options.component_packing() {
        ComponentPacking::Standard(PackingPolicy::Strip) => {
            shelves(&tiles, gap, f64::INFINITY, horizontal, false, work)?
        }
        ComponentPacking::FitWidth { max_width } => {
            let fit_paint = !graph.fit_width_node_outsets.is_empty();
            let rows = shelves(&tiles, gap, max_width, false, fit_paint, work)?;
            if tiles.len() >= 3
                && let Some(packed) = skyline_place(&tiles, gap, max_width, false, work)?
                && packed.1.height < rows.1.height
                && packed.1.width <= rows.1.width.max(max_width)
                && (!fit_paint || {
                    work.charge(tiles.len())?;
                    let [lo, hi] = tiles
                        .iter()
                        .zip(&packed.0)
                        .fold([0.0; 2], |extent, (tile, pos)| {
                            tile.include_x_paint(extent, pos.x)
                        });
                    hi - lo <= max_width
                })
            {
                packed
            } else {
                rows
            }
        }
        ComponentPacking::Standard(PackingPolicy::AspectTargeted { target_ratio }) => {
            let (area, widest) = aspect_measure(&tiles, gap, horizontal, work)?;
            let root = target_ratio.sqrt();
            let limit = (area.sqrt() * root).max(widest);
            let physical = if horizontal { root.recip() } else { root };
            aspect_shelves(&tiles, gap, limit, horizontal, physical, work)?
        }
        ComponentPacking::BalancedAspect { target_ratio } => {
            balanced_skyline(&tiles, gap, target_ratio, horizontal, work)?
        }
    };
    work.charge(graph.nodes.len())?;
    let mut nodes = filled(graph.nodes.len(), Rect::default())?;
    let mut node_ranks = if options.capture_node_ranks {
        work.charge(graph.nodes.len())?;
        filled(graph.nodes.len(), 0)?
    } else {
        Vec::new()
    };
    work.charge(graph.edges.len())?;
    let mut edges = filled(graph.edges.len(), None)?;
    let packed = tiles.len() > 1;
    let check_overhang = packed && gap > 0.0;
    let mut ink_overhang = 0.0_f64;
    for (mut tile, at) in tiles.into_iter().zip(positions) {
        let origin = Point {
            x: tile.bounds.x,
            y: tile.bounds.y,
        };
        let overhang = |ink: Bounds| {
            (at.x - ink.x[0])
                .max(ink.x[1] - (at.x + tile.bounds.width))
                .max(at.y - ink.y[0])
                .max(ink.y[1] - (at.y + tile.bounds.height))
        };
        let mut place_node = |id: u32, r: Rect, work: &mut Work<'_>| -> LayoutResult<()> {
            work.visit(1)?;
            if (r.width > 0.0 && r.x + r.width <= r.x) || (r.height > 0.0 && r.y + r.height <= r.y)
            {
                return Err(PRECISION);
            }
            if check_overhang
                && let contour @ ShapeContourHint::OffsetDiamond { .. } =
                    graph.nodes[id as usize].contour
            {
                let (ink, _) = node_envelope(r, contour, Direction::Down);
                ink_overhang = ink_overhang.max(overhang(ink));
            }
            nodes[id as usize] = r;
            Ok(())
        };
        let shift = |x: f64, y: f64| Point {
            x: (x - origin.x) + at.x,
            y: (y - origin.y) + at.y,
        };
        let cached_geometry = |reused: &ReusedLayout| {
            cache
                .expect("shared tiles require a cache")
                .geometry(reused.geometry)
        };
        match &mut tile.drawing {
            TileDrawing::Owned(drawing) => {
                drawing.transform(Direction::Down, origin, at);
                for (&id, rank) in tile.ids.iter().zip(tile.ranks) {
                    work.visit(1)?;
                    node_ranks[id as usize] = rank;
                }
                for (&id, &rect) in tile.ids.iter().zip(&drawing.nodes) {
                    place_node(id, rect, work)?;
                }
            }
            TileDrawing::Shared(reused) => {
                let geometry = cached_geometry(reused);
                for (&id, node) in tile.ids.iter().zip(&geometry.nodes) {
                    let rect = node.rect;
                    let far = shift(rect.x + rect.width, rect.y + rect.height);
                    let near = shift(rect.x, rect.y);
                    place_node(
                        id,
                        Rect {
                            x: near.x.min(far.x),
                            y: near.y.min(far.y),
                            ..rect
                        },
                        work,
                    )?;
                    if options.capture_node_ranks {
                        work.visit(1)?;
                        node_ranks[id as usize] = node.rank;
                    }
                }
            }
        }
        let mut place_edge = |id: u32, e: EdgeGeometry| -> LayoutResult<()> {
            if check_overhang {
                let spec = &graph.edges[id as usize];
                let (Endpoint::Node(source), Endpoint::Node(target)) = (spec.source, spec.target)
                else {
                    return Err(LayoutError::Unsupported("subgraphs"));
                };
                let ends = [source.0 as usize, target.0 as usize];
                let markers = marker_footprints(&e, spec, Direction::Down, |end| {
                    let node = ends[end];
                    (nodes[node], &graph.nodes[node])
                });
                for mark in markers.into_iter().flatten() {
                    ink_overhang = ink_overhang.max(overhang(mark));
                }
            }
            edges[id as usize] = Some(e);
            Ok(())
        };
        match tile.drawing {
            TileDrawing::Owned(drawing) => {
                for (id, edge) in drawing.edges {
                    work.visit(edge.points.len())?;
                    place_edge(id, edge)?;
                }
            }
            TileDrawing::Shared(reused) => {
                let geometry = cached_geometry(&reused);
                for ((id, mut points), edge) in reused.edges.into_iter().zip(&geometry.edges) {
                    work.visit(1)?;
                    let saved = &geometry.points[edge.points.clone()];
                    work.charge(saved.len())?;
                    for chunk in saved.chunks(128) {
                        work.check()?;
                        points.extend(chunk.iter().map(|&point| {
                            let Point { x, y } = shift(point.x, point.y);
                            crate::RoutePoint { x, y, ..point }
                        }));
                    }
                    let shift_label = |point: Point| shift(point.x, point.y);
                    place_edge(
                        id,
                        EdgeGeometry {
                            points,
                            label_center: edge.geometry.label_center.map(shift_label),
                            start_label_center: edge.geometry.start_label_center.map(shift_label),
                            end_label_center: edge.geometry.end_label_center.map(shift_label),
                            ..edge.geometry
                        },
                    )?;
                }
            }
        }
    }
    // Labels are inside the packed tile, but node contours and marker ink can overhang it.
    let tile_clearance = if packed {
        let roundoff = 16.0 * f64::EPSILON * bounds.width.max(bounds.height).max(1.0);
        0.49 * (gap - ink_overhang - roundoff).max(0.0)
    } else {
        f64::INFINITY
    };
    work.charge(edges.len())?;
    let mut routes = reserved(edges.len())?;
    for (pending, spec) in edges.into_iter().zip(&graph.edges) {
        work.visit(1)?;
        let mut route = pending.ok_or(LayoutError::InvalidInput("missing edge occurrence"))?;
        let (Endpoint::Node(from), Endpoint::Node(to)) = (spec.source, spec.target) else {
            return Err(LayoutError::Unsupported("subgraphs"));
        };
        snap_to_faces(&mut route, nodes[from.0 as usize], nodes[to.0 as usize])?;
        route.corridor_clearance = route.corridor_clearance.min(tile_clearance);
        routes.push(route);
    }
    Ok(LayoutOutput {
        geometry: crate::LayoutGeometry {
            nodes,
            node_ranks,
            groups: Vec::new(),
            edges: routes,
            truncated_routes: Vec::new(),
            border_stitches: Vec::new(),
            direction: graph.direction,
            bounds,
        },
        stats,
    })
}

/// Perform the final face sum in the same coordinate frame as the returned rectangle.
fn snap_to_faces(edge: &mut EdgeGeometry, source: Rect, target: Rect) -> LayoutResult<()> {
    snap_points_to_faces(&mut edge.points, edge.ports, source, target)
}

pub(super) fn snap_points_to_faces(
    points: &mut [crate::RoutePoint],
    ports: (Side, Side),
    source: Rect,
    target: Rect,
) -> LayoutResult<()> {
    let [first, .., last] = points else {
        return Err(LayoutError::InvalidInput("missing route endpoints"));
    };
    for (p, side, r) in [(first, ports.0, source), (last, ports.1, target)] {
        match side {
            Side::Top | Side::Bottom => {
                p.x = p.x.clamp(r.x, r.x + r.width);
                p.y = if side == Side::Top {
                    r.y
                } else {
                    r.y + r.height
                };
            }
            Side::Left | Side::Right => {
                p.y = p.y.clamp(r.y, r.y + r.height);
                p.x = if side == Side::Left {
                    r.x
                } else {
                    r.x + r.width
                };
            }
        }
        p.axis = side.axis();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        EdgeSpec, FitWidthOptions, NodeId, NodeSpec, NoopWorkControl, RoutePoint, Spacing, layout,
    };
    #[cfg(feature = "adaptive")]
    use crate::{GroupId, GroupSpec};

    #[test]
    fn neighboring_offset_diamond_clamps_clearance_without_repacking() {
        let node = Rect {
            width: 20.0,
            height: 20.0,
            ..Default::default()
        };
        let neighbor = Rect {
            height: 80.0,
            ..node
        };
        let graph = Graph {
            nodes: [node, node, neighbor]
                .into_iter()
                .enumerate()
                .map(|(id, rect)| {
                    NodeSpec::new(
                        Size {
                            width: rect.width,
                            height: rect.height,
                        },
                        id as u32,
                    )
                })
                .collect(),
            edges: vec![EdgeSpec::new(NodeId(0).into(), NodeId(1).into())],
            ..Default::default()
        };
        let mut diamond = graph.clone();
        diamond.nodes[2].contour = ShapeContourHint::OffsetDiamond { x: -8.0, y: 0.0 };
        // The shaft follows the first tile's right edge, within reach of the shifted diamond.
        let route = EdgeGeometry {
            points: vec![
                RoutePoint::new(20.0, 20.0, Axis::Vertical),
                RoutePoint::new(20.0, 60.0, Axis::Vertical),
            ],
            ports: (Side::Bottom, Side::Top),
            label_center: None,
            start_label_center: None,
            end_label_center: None,
            shared_bus: false,
            corridor_clearance: 8.0,
            reversed_for_ranking: false,
        };
        let solve = |graph: &Graph, options: &Options| {
            let mut control = NoopWorkControl;
            let mut work = Work::new(&mut control);
            let mut tile = |ids, nodes, edges| {
                Tile::new(
                    ids,
                    Vec::new(),
                    Drawing { nodes, edges },
                    graph,
                    options.width_policy,
                    &mut work,
                )
                .unwrap()
            };
            let tiles = vec![
                tile(
                    vec![0, 1],
                    vec![node, Rect { y: 60.0, ..node }],
                    vec![(0, route.clone())],
                ),
                tile(vec![2], vec![neighbor], Vec::new()),
            ];
            assemble(
                tiles,
                graph,
                options,
                LayoutStats::default(),
                None,
                &mut work,
            )
            .unwrap()
        };

        let mut options = Options {
            packing: PackingPolicy::Strip,
            spacing: Spacing {
                component: 6.0,
                ..Default::default()
            },
            ..Default::default()
        };
        for width_policy in [
            WidthPolicy::Natural,
            WidthPolicy::FitWidth(FitWidthOptions::new(100.0)),
        ] {
            options.width_policy = width_policy;
            options.packing_override = matches!(width_policy, WidthPolicy::FitWidth(_))
                .then_some(ComponentPacking::FitWidth { max_width: 100.0 });
            let rectangular = solve(&graph, &options);
            let shifted = solve(&diamond, &options);
            assert_eq!(rectangular.nodes[2].x, 26.0);
            assert!(rectangular.edges[0].corridor_clearance > 2.9);
            assert_eq!(shifted.edges[0].corridor_clearance, 0.0);
            assert_eq!(shifted.nodes, rectangular.nodes);
            assert_eq!(shifted.edges[0].points, rectangular.edges[0].points);
            assert_eq!(shifted.bounds, rectangular.bounds);
        }
    }

    #[cfg(feature = "adaptive")]
    #[test]
    fn scope_packing_overrides_only_the_natural_group() {
        let size = Size {
            width: 40.0,
            height: 30.0,
        };
        for (direction, inherited_width) in [(Direction::Down, 40.0), (Direction::Right, 136.0)] {
            let groups = (0..2)
                .map(|seq| GroupSpec {
                    direction: Some(direction),
                    ..GroupSpec::new(seq)
                })
                .collect();
            let mut graph = Graph {
                nodes: (0..6)
                    .map(|seq| NodeSpec {
                        parent: Some(GroupId(seq / 3)),
                        ..NodeSpec::new(size, seq)
                    })
                    .collect(),
                groups,
                ..Default::default()
            };
            let options = Options {
                spacing: Spacing {
                    component: 8.0,
                    ..Default::default()
                },
                packing_override: Some(ComponentPacking::FitWidth {
                    max_width: inherited_width,
                }),
                ..Default::default()
            };
            let mut fit_width = options;
            fit_width.width_policy = WidthPolicy::FitWidth(crate::FitWidthOptions {
                max_width: 44.0,
                allow_turn: false,
                turn_breakpoint: 640.0,
                fold_wide_ranks: false,
                ..crate::FitWidthOptions::new(44.0)
            });
            let fitted = layout(&graph, &fit_width).unwrap();
            assert_eq!(graph.groups[0].packing, None);
            graph.groups[0].packing = Some(PackingPolicy::Strip);

            let out = layout(&graph, &options).unwrap();
            let steps = |nodes: &[Rect]| {
                nodes
                    .windows(2)
                    .map(|pair| (pair[1].x - pair[0].x, pair[1].y - pair[0].y))
                    .collect::<Vec<_>>()
            };
            let (across, inherited) = match direction {
                Direction::Down => ((48.0, 0.0), (0.0, 38.0)),
                Direction::Right => ((0.0, 38.0), (48.0, 0.0)),
                _ => unreachable!(),
            };
            assert_eq!(steps(&out.nodes[..3]), [across; 2]);
            assert_eq!(steps(&out.nodes[3..]), [inherited; 2]);
            assert_eq!(layout(&graph, &fit_width).unwrap(), fitted);
        }
    }

    #[test]
    fn width_limited_shelves_advance_past_zero_height_rows() {
        let size = Size {
            width: 20.0,
            height: 0.0,
        };
        let graph = Graph {
            nodes: (0..3).map(|id| NodeSpec::new(size, id)).collect(),
            ..Default::default()
        };
        let options = Options {
            spacing: Spacing {
                component: 0.0,
                ..Default::default()
            },
            packing_override: Some(ComponentPacking::FitWidth {
                max_width: size.width,
            }),
            ..Default::default()
        };
        let out = layout(&graph, &options).unwrap();
        assert!(out.nodes.windows(2).all(|pair| pair[0].y < pair[1].y));
        assert!(
            out.nodes
                .iter()
                .all(|node| node.x == 0.0 && node.height == 0.0)
        );
        assert_eq!(out.bounds.width, size.width);
        assert_eq!(out.bounds.height, out.nodes[2].y);
    }

    #[test]
    fn zero_width_shelf_tiles_keep_distinct_origins_after_translation() {
        let options = Options {
            spacing: Spacing {
                component: 0.0,
                ..Default::default()
            },
            packing: PackingPolicy::Strip,
            ..Default::default()
        };
        let size = Size {
            width: 0.0,
            height: 20.0,
        };
        let graph = Graph {
            nodes: (0..3).map(|id| NodeSpec::new(size, id)).collect(),
            ..Default::default()
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let mut tiles = Vec::new();
        for id in 0..3 {
            let origin = f64::from(id) * 2.0 - 10.0;
            let bounds = Rect {
                x: origin,
                y: -15.0,
                width: size.width,
                height: size.height,
            };
            tiles.push(Tile {
                ids: vec![id],
                ranks: Vec::new(),
                drawing: TileDrawing::Owned(Drawing {
                    nodes: vec![bounds],
                    edges: Vec::new(),
                }),
                bounds,
                x_outsets: [0.0; 2],
            });
        }
        let out = assemble(
            tiles,
            &graph,
            &options,
            LayoutStats::default(),
            None,
            &mut work,
        )
        .unwrap();
        assert!(out.nodes.windows(2).all(|pair| pair[0].x < pair[1].x));
        assert!(
            out.nodes
                .iter()
                .all(|node| node.y == 0.0 && node.width == 0.0)
        );
        assert_eq!(out.bounds.width, out.nodes[2].x);
        assert_eq!(out.bounds.height, size.height);
    }

    #[test]
    fn skyline_keeps_zero_width_zero_depth_and_points_on_distinct_spans() {
        for vertical in [false, true] {
            for (w, h) in [(0.0, 20.0), (20.0, 0.0), (0.0, 0.0)] {
                let (width, height) = orient(vertical, w, h);
                let tiles: [Tile; 3] = std::array::from_fn(|_| Tile {
                    ids: Vec::new(),
                    ranks: Vec::new(),
                    drawing: TileDrawing::Owned(Drawing::default()),
                    bounds: Rect {
                        width,
                        height,
                        ..Default::default()
                    },
                    x_outsets: [0.0; 2],
                });
                let mut control = NoopWorkControl;
                let mut work = Work::new(&mut control);
                let (positions, bounds) = skyline_place(&tiles, 0.0, w, vertical, &mut work)
                    .unwrap()
                    .unwrap();
                assert!(positions.windows(2).all(|pair| pair[0] != pair[1]));
                let last = positions[2];
                assert_eq!(
                    bounds,
                    Size {
                        width: last.x + width,
                        height: last.y + height
                    }
                );
            }
        }
    }
}
