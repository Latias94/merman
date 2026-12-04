use super::*;
use crate::MarkerMetrics;
use crate::flat::{ports::face_port_span, route_scene::point, routing::simple_fan::FanGap};

pub(super) fn star(
    graph: &Graph,
    options: &Options,
    hub: usize,
    incoming: bool,
    incidents: &[Incident],
    work: &mut Work<'_>,
) -> LayoutResult<Option<ArenaLayoutGeometry>> {
    if options.routing != RoutingStyle::Curved || options.spacing.node == 0.0 {
        return Ok(None);
    }
    let hub_end = usize::from(incoming);
    let leaf_end = 1 - hub_end;
    let n = graph.nodes.len();
    let m = graph.edges.len();
    let hub_node = &graph.nodes[hub];
    let hub_size = canonical_size(graph.direction, hub_node.size);
    let spacing = options.spacing;
    let markers = |spec: &crate::EdgeSpec| [spec.start_marker, spec.end_marker];
    let common = markers(&graph.edges[0]);
    let runways = graph.edges[0].sweep_runways();
    let hub_marker = common[hub_end];
    let marker_width = if hub_marker.length > 0.0 {
        hub_marker.width
    } else {
        0.0
    };
    let primary = face_port_span(
        hub_node,
        Axis::Vertical,
        hub_size.width,
        spacing.corner_clearance,
    );
    let sides = face_port_span(
        hub_node,
        Axis::Horizontal,
        hub_size.height,
        spacing.corner_clearance,
    );
    let pitch = spacing.min_port_pitch.max(marker_width);
    let required = spacing.min_port_pitch.min(spacing.edge).max(marker_width);
    let capacity = |span: f64| 1 + ((span / pitch).floor() as usize).min(m - 1);
    let main = primary.min((hub_size.width - marker_width).max(0.0));
    let side = sides.min((hub_size.height - marker_width).max(0.0));
    // Pigeonhole proof that the ordinary port pass selects one shared trunk. A hub with
    // enough room to spread onto its other faces keeps the general solver's docking policy.
    if m < 3
        || required <= 0.0
        || primary / (m - 1) as f64 >= required
        || (main > 0.0 && side > 0.0 && (m - capacity(main)).div_ceil(2) <= capacity(side))
    {
        return Ok(None);
    }
    work.charge(n)?;
    let mut nodes = filled(n, Rect::default())?;
    work.charge(m)?;
    let mut contacts = filled(m, [0.0; 2])?;
    work.charge(m)?;
    let mut leaf_slots = filled(m, 0usize)?;
    let (mut top_height, mut first, mut last) = (None, None, None::<usize>);
    let mut right = 0.0_f64;
    let mut separation = f64::INFINITY;
    for (id, node) in graph.nodes.iter().enumerate() {
        work.visit(1)?;
        if id == hub {
            continue;
        }
        let size = canonical_size(graph.direction, node.size);
        let height = *top_height.get_or_insert(size.height);
        if size.height != height || last.is_some_and(|id| graph.nodes[id].seq > node.seq) {
            return Ok(None);
        }
        let x = last.map_or(0.0, |_| right + spacing.node);
        let edge = incidents[id].edge as usize;
        if markers(&graph.edges[edge]) != common
            || graph.edges[edge].sweep_runways() != runways
            || graph.edges[edge].weight != 1.0
        {
            return Ok(None);
        }
        nodes[id] = Rect {
            x,
            y: 0.0,
            width: size.width,
            height,
        };
        contacts[edge][leaf_end] = nodes[id].center().x;
        leaf_slots[edge] = id;
        if last.is_some() {
            separation = separation.min(x - right);
        }
        right = x + size.width;
        first.get_or_insert(id);
        last = Some(id);
    }
    let (first, last) = (first.unwrap(), last.unwrap());
    let center = nodes[first].center().x.midpoint(nodes[last].center().x);
    nodes[hub] = Rect {
        x: center - hub_size.width * 0.5,
        y: 0.0,
        width: hub_size.width,
        height: hub_size.height,
    };
    work.visit(m)?;
    let roundoff = 4.0 * n as f64 * f64::EPSILON * right.max(hub_size.width);
    for at in &mut contacts {
        at[hub_end] = nodes[hub].center().x;
        // Rounding in the general solver's mirrored placement passes can turn a
        // near-alignment into a straight route. Let those passes decide in this case.
        let [from, to] = *at;
        if from != to && (from - to).abs() <= roundoff {
            return Ok(None);
        }
    }
    let mut heights = [top_height.unwrap(); 2];
    heights[hub_end] = hub_size.height;
    let Some(gap) = FanGap::new(graph, &contacts, heights, hub_end, options, work)? else {
        return Ok(None);
    };
    for (id, node) in nodes.iter_mut().enumerate() {
        work.visit(1)?;
        let upper = (id == hub) != incoming;
        if !upper {
            node.y = gap.lower_top();
        }
        let (top, bottom) = if upper {
            (0.0, heights[0])
        } else {
            (gap.lower_top(), gap.lower_bottom())
        };
        if !valid_rank_box(*node, top, bottom) {
            return Ok(None);
        }
    }
    let mark = common[leaf_end];
    // The single hub marker is owned by every route at this contact. Leaf markers are
    // ordered in one strip and have equal dimensions. Only the immediate neighbors need
    // individual evaluation when the remaining strips cannot change the certificate.
    let marker = |rect: Rect| marker_at_leaf(rect, incoming, mark);
    if mark.length > 0.0 && mark.width > 0.0 && separation < mark.width {
        return Ok(None);
    }
    let mut drawing = SimpleDrawing::new(nodes, m, 6, work)?;
    work.charge(6)?;
    let mut points = reserved(6)?;
    for (edge, &leaf) in leaf_slots.iter().enumerate() {
        work.visit(1)?;
        gap.route(edge, &mut points, options, work)?;
        let runways = graph.edges[edge].marker_runways();
        let mut clearance = 0.0;
        if let Some((shaft, radius)) =
            gap.clearance(edge, &points, separation, runways, options, work)?
        {
            clearance = radius;
            if mark.length > 0.0 && mark.width > 0.0 {
                for (outer, sign) in [(first, -1isize), (last, 1)] {
                    if leaf == outer {
                        continue;
                    }
                    let neighbor = leaf.checked_add_signed(sign).unwrap();
                    let neighbor = if neighbor == hub {
                        neighbor.checked_add_signed(sign).unwrap()
                    } else {
                        neighbor
                    };
                    clearance = shaft.limit(marker(drawing.nodes[neighbor]), clearance, work)?;
                    if neighbor != outer {
                        let rest = neighbor.checked_add_signed(sign).unwrap();
                        let rest = if rest == hub {
                            rest.checked_add_signed(sign).unwrap()
                        } else {
                            rest
                        };
                        let strip = marker(drawing.nodes[rest]).union(marker(drawing.nodes[outer]));
                        if shaft.may_limit(strip, clearance, work)?
                            && shaft.limit(strip, clearance, work)? < clearance
                        {
                            return Ok(None);
                        }
                    }
                }
            }
        }
        drawing.push(&points, clearance, work)?;
    }
    drawing.finish(graph, work)
}

fn marker_at_leaf(rect: Rect, incoming: bool, marker: MarkerMetrics) -> Bounds {
    let (y, side) = if incoming {
        (rect.y + rect.height, Side::Bottom)
    } else {
        (rect.y, Side::Top)
    };
    Bounds::marker(
        point(RoutePoint::new(rect.center().x, y, Axis::Vertical)),
        side,
        marker,
    )
}
