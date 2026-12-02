//! Keep Swimlane caption backplates clear of foreign painted routes.

use crate::{edge_labels::SwimlaneLabelBacking, projection::FlowchartEdgeKey};
use kurbo::{BezPath, Line, ParamCurveExtrema, PathSeg, Point, Rect, Vec2};
use merman_model::{OperationPhase, families::flowchart::FlowEdgeVisibility};
use merman_render_core::LayoutPoint;
use merman_render_core::graph_layout::spatial::{Bvh, BvhEntry};
use merman_render_core::resources::OperationWorkMeter;
use std::ops::ControlFlow::{Break, Continue};

use crate::svg::edge_fill::{EdgeInk, segment_enters_surface, spatial_bounds};
use crate::svg::{FlowchartEdgePathCacheEntry, FlowchartRenderCtx};
use merman_render_core::{Error, Result};
use rustc_hash::FxHashMap;

pub(in crate::svg) fn applies(ctx: &FlowchartRenderCtx<'_>) -> bool {
    ctx.swimlane_direction.is_some()
        && ctx.edge_order.len() > 1
        && !ctx.swimlane_edge_label_edges_by_node_id.is_empty()
        && ctx.layout.route_contract.is_canonical_axis()
        && ctx.recursive_clusters.is_empty()
}

#[derive(Clone, Copy)]
enum Obstacle {
    Shaft(FlowchartEdgeKey, PathSeg, f64),
    Label(FlowchartEdgeKey, Point),
    Solid,
}

struct Ink {
    bounds: Rect,
    kind: Obstacle,
}

#[derive(Clone, Copy)]
enum Check {
    Shaft,
    ShaftAndLabel,
    All,
}

impl Check {
    fn for_backing(backing: SwimlaneLabelBacking, native: bool) -> Self {
        if native || !matches!(backing, SwimlaneLabelBacking::Transparent) {
            Self::ShaftAndLabel
        } else {
            Self::Shaft
        }
    }
}

fn overlaps_ink(
    scene: &Bvh<Ink>,
    rect: Rect,
    owner: FlowchartEdgeKey,
    check: Check,
    positions: Option<&FxHashMap<FlowchartEdgeKey, LayoutPoint>>,
    work: &OperationWorkMeter,
) -> Result<bool> {
    let hit = scene.visit(|entry| -> Result<_> {
        work.charge(1)?;
        let ink = match entry {
            BvhEntry::Node(bounds) => {
                return Ok(Continue(rect.overlaps(Rect::new(
                    bounds.x[0],
                    bounds.y[0],
                    bounds.x[1],
                    bounds.y[1],
                ))));
            }
            BvhEntry::Item(ink) if ink.bounds.overlaps(rect) => ink,
            BvhEntry::Item(_) => return Ok(Continue(true)),
        };
        let overlaps = match ink.kind {
            Obstacle::Shaft(key, segment, outset) => {
                key != owner
                    && segment_enters_surface(
                        segment,
                        rect.inflate(outset, outset).to_rounded_rect(0.0),
                        0,
                        work,
                        OperationPhase::Layout,
                    )?
            }
            Obstacle::Label(key, center) => {
                !matches!(check, Check::Shaft)
                    && key != owner
                    && positions.is_none_or(|positions| {
                        positions
                            .get(&key)
                            .is_some_and(|p| (p.x, p.y) == (center.x, center.y))
                    })
            }
            Obstacle::Solid => matches!(check, Check::All),
        };
        Ok(if overlaps { Break(()) } else { Continue(true) })
    })?;
    Ok(hit.is_break())
}

fn collect_seats(line: Line, anchor: Point, label: Rect, seats: &mut Vec<Point>) {
    let delta = line.p1 - line.p0;
    let along = if delta.y == 0.0 && delta.x != 0.0 {
        Vec2::new(delta.x.signum(), 0.0)
    } else if delta.x == 0.0 && delta.y != 0.0 {
        Vec2::new(0.0, delta.y.signum())
    } else {
        return;
    };
    let offset = anchor - line.p0;
    let length = delta.dot(along);
    let at = offset.dot(along);
    if offset.cross(along).abs() > 1e-6 || !(0.0..=length).contains(&at) {
        return;
    }
    let span = if delta.y == 0.0 {
        label.width()
    } else {
        label.height()
    };
    // Keep at least half the label's extent on this uninterrupted run. Sample
    // within one label span of its current position to retain its association and lane.
    let low = span * 0.25;
    let high = length - low;
    if low >= high {
        return;
    }
    for distance in [0.25, 0.5, 0.75, 1.0] {
        for sign in [-1.0, 1.0] {
            let candidate = (at + sign * distance * span).clamp(low, high);
            seats.push(line.p0 + along * candidate);
        }
    }
}

fn clear_seat(
    (key, original): (FlowchartEdgeKey, Rect),
    runs: &[Line],
    room: Rect,
    (scene, positions): (&Bvh<Ink>, Option<&FxHashMap<FlowchartEdgeKey, LayoutPoint>>),
    moved: &[Rect],
    seats: &mut Vec<Point>,
    work: &OperationWorkMeter,
) -> Result<Option<(Point, Rect)>> {
    let anchor = original.center();
    seats.clear();
    work.charge(runs.len())?;
    for &line in runs {
        collect_seats(line, anchor, original, seats);
    }
    work.charge(
        seats
            .len()
            .saturating_mul(seats.len().checked_ilog2().unwrap_or(0) as usize + 1),
    )?;
    seats.sort_by(|a, b| (*a - anchor).hypot2().total_cmp(&(*b - anchor).hypot2()));
    for &at in seats.iter() {
        work.charge(1)?;
        let candidate = original + (at - anchor);
        if !room.contains_rect(candidate)
            || overlaps_ink(scene, candidate, key, Check::All, positions, work)?
        {
            continue;
        }
        work.charge(moved.len())?;
        if moved.iter().all(|bounds| !bounds.overlaps(candidate)) {
            return Ok(Some((at, candidate)));
        }
    }
    Ok(None)
}

pub(in crate::svg) fn reseat(
    ctx: &FlowchartRenderCtx<'_>,
    cache: &FxHashMap<FlowchartEdgeKey, FlowchartEdgePathCacheEntry>,
    positions: &mut FxHashMap<FlowchartEdgeKey, LayoutPoint>,
) -> Result<()> {
    let Some(swimlane) = ctx.swimlane_layout else {
        return Ok(());
    };
    let work = ctx.work_meter;
    let backing = super::label_backing(ctx);
    let mut inks = Vec::new();
    let mut labels = Vec::new();
    let mut shafts = FxHashMap::default();
    for edge in &ctx.edge_order {
        work.charge(1)?;
        let key = edge.key;
        if let Some((position, label)) = positions
            .get(&key)
            .zip(ctx.layout_edge(key).and_then(|edge| edge.label()))
            && label.width > 0.0
            && label.height > 0.0
        {
            let center = Point::new(position.x, position.y);
            let rect =
                backing.footprint(Rect::from_center_size(center, (label.width, label.height)));
            labels.push((key, rect));
            inks.push(Ink {
                bounds: rect,
                kind: Obstacle::Label(key, center),
            });
        }
        if edge.edge.visibility == FlowEdgeVisibility::Invisible {
            continue;
        }
        let Some(entry) = cache.get(&key) else {
            continue;
        };
        let geom = &entry.geom;
        let d = geom.emitted_d_for_label.as_deref().unwrap_or(&geom.d);
        work.charge(d.len().div_ceil(16))?;
        let shaft = BezPath::from_svg(d).map_err(|error| Error::InvalidModel {
            message: format!("could not read painted Swimlane edge path: {error}"),
        })?;
        let outset = ctx
            .edge_style_plan
            .stroke_outset_for(key)?
            .unwrap_or_default();
        let offset = Vec2::new(entry.origin_x - ctx.tx, entry.origin_y - ctx.ty);
        let to_layout = kurbo::Affine::translate(offset);
        let has_label = positions.contains_key(&key);
        let rough = geom.emitted_d_for_label.is_some();
        let mut register_run = |segment| {
            if let PathSeg::Line(line) = segment {
                shafts.entry(key).or_insert_with(Vec::new).push(line);
            }
        };
        let markers = ctx.marker_metrics(key, edge.edge)?;
        let ink = EdgeInk::new(&shaft, markers, geom, offset, outset);
        inks.extend(ink.marker_bounds().map(|bounds| Ink {
            bounds: bounds.inflate(outset, outset),
            kind: Obstacle::Solid,
        }));
        for segment in shaft.segments() {
            work.charge(1)?;
            let segment = to_layout * segment;
            inks.push(Ink {
                bounds: segment.bounding_box().inflate(outset, outset),
                kind: Obstacle::Shaft(key, segment, outset),
            });
            if has_label && !rough {
                register_run(segment);
            }
        }
        if has_label && rough {
            // RoughJS replaces straight runs with cubic subpaths. Seat labels on the logical
            // centerline, while testing clearance against the painted paths above.
            work.charge(geom.d.len().div_ceil(16))?;
            let logical = BezPath::from_svg(&geom.d).map_err(|error| Error::InvalidModel {
                message: format!("could not read logical Swimlane edge path: {error}"),
            })?;
            for segment in logical.segments() {
                work.charge(1)?;
                register_run(to_layout * segment);
            }
        }
    }
    work.charge(ctx.layout.nodes.len())?;
    inks.extend(ctx.layout.nodes.iter().map(|node| Ink {
        bounds: Rect::from_center_size((node.x, node.y), (node.width, node.height)),
        kind: Obstacle::Solid,
    }));
    work.charge(swimlane.lanes.len())?;
    let lanes: Vec<_> = swimlane
        .lanes
        .iter()
        .filter(|lane| super::is_lane_or_pool_cluster(ctx, &lane.id))
        .map(|lane| {
            let geometry = super::swimlane_terminal_geometry(lane, swimlane.direction, true);
            let (body, title) = geometry.frame_parts((lane.x, lane.y), swimlane.direction, true);
            inks.push(Ink {
                bounds: title,
                kind: Obstacle::Solid,
            });
            body
        })
        .collect();
    // The Flow projection carries geometry instead of the facade's optional layout bounds.
    // Include existing routes and label extents so a seat cannot expand the viewport.
    work.charge(inks.len().saturating_add(ctx.layout.clusters.len()))?;
    let viewport = inks
        .iter()
        .map(|ink| ink.bounds)
        .chain(ctx.layout.clusters.iter().map(|cluster| {
            Rect::from_center_size((cluster.x, cluster.y), (cluster.width, cluster.height))
        }))
        .reduce(|bounds, rect| bounds.union(rect));
    work.charge(
        inks.len()
            .saturating_mul(inks.len().checked_ilog2().unwrap_or(0) as usize + 1),
    )?;
    let scene = Bvh::build(inks, |ink| spatial_bounds(ink.bounds)).map_err(|error| {
        Error::InvalidModel {
            message: format!("could not index painted Swimlane ink: {error}"),
        }
    })?;
    let mut moved: Vec<Rect> = Vec::new();
    let mut seats = Vec::new();
    let trigger = Check::for_backing(backing, ctx.native.is_some());
    for (key, original) in labels {
        let Some(runs) = shafts.get(&key) else {
            continue;
        };
        let positions_at_check = Some(&*positions);
        if !overlaps_ink(&scene, original, key, trigger, positions_at_check, work)? {
            continue;
        }
        work.charge(lanes.len())?;
        let room = lanes
            .iter()
            .filter(|body| body.contains_rect(original))
            .fold(
                viewport.map_or(original, |bounds| bounds.union(original)),
                |room, body| room.intersect(*body),
            );
        if let Some((at, candidate)) = clear_seat(
            (key, original),
            runs,
            room,
            (&scene, positions_at_check),
            &moved,
            &mut seats,
            work,
        )? {
            moved.push(candidate);
            positions.insert(key, LayoutPoint { x: at.x, y: at.y });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::CubicBez;
    use merman_render_core::resources::RenderResourcePolicy;

    #[test]
    fn reseats_native_and_classic_backplates_using_their_painted_dimensions() {
        use crate::theme::FlowchartPreparedTheme;
        use merman_render_core::theme_svg::edge_label_background::{
            TransparentCanvasCaption, prepare_backplate,
        };
        use merman_theme_contract::v2::{BuiltinPreset, Color, EdgeLabelBackground, ThemeCompiler};

        let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let owner = FlowchartEdgeKey::new(0);
        let text = Rect::from_center_size((76.0, 24.0), (40.0, 20.0));
        let sibling_text = Rect::from_center_size((110.0, 30.0), (20.0, 14.0));
        assert!(!text.overlaps(sibling_text));
        let classic = SwimlaneLabelBacking::resolve(None, "#FFFFFF", false);
        let resolved = ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Studio, None)
            .unwrap();
        let mut native = FlowchartPreparedTheme::resolve(
            &serde_json::Value::Null,
            Some(resolved.family("swimlane")),
            Some(Color::TRANSPARENT),
        )
        .native
        .unwrap();
        native.form.edge_label_bg = EdgeLabelBackground::Pill;
        let pill = SwimlaneLabelBacking::resolve(Some(&native), "", false);
        let pill_paint = prepare_backplate(text, pill.mode(), native.node, native.border).unwrap();
        native.form.edge_label_bg = EdgeLabelBackground::Auto;
        let auto = SwimlaneLabelBacking::resolve(Some(&native), "", false);
        let auto_paint = TransparentCanvasCaption::resolve(
            auto.mode(),
            native.canvas,
            native.container,
            native.caption_theme_surface,
        )
        .unwrap()
        .prepare(text)
        .unwrap();
        for (backing, is_native, paint, padding) in [
            (classic, false, classic.classic_plate(text).unwrap(), 0.0),
            (pill, true, pill_paint, 0.75),
            (auto, true, auto_paint, 0.0),
        ] {
            let original = backing.footprint(text);
            assert_eq!(
                (original.width(), original.height()),
                (48.0 + padding, 24.0 + padding)
            );
            assert_eq!(original, paint.paint_bounds());
            let sibling = backing.footprint(sibling_text);
            let scene = Bvh::build(
                vec![Ink {
                    bounds: sibling,
                    kind: Obstacle::Label(FlowchartEdgeKey::new(1), sibling.center()),
                }],
                |ink| spatial_bounds(ink.bounds),
            )
            .unwrap();
            assert!(!overlaps_ink(&scene, original, owner, Check::Shaft, None, &work).unwrap());
            assert!(
                overlaps_ink(
                    &scene,
                    original,
                    owner,
                    Check::for_backing(backing, is_native),
                    None,
                    &work
                )
                .unwrap()
            );
            let (_, seat) = clear_seat(
                (owner, original),
                &[Line::new((0.0, 24.0), (160.0, 24.0))],
                Rect::new(0.0, 0.0, 160.0, 60.0),
                (&scene, None),
                &[],
                &mut Vec::new(),
                &work,
            )
            .unwrap()
            .unwrap();
            assert!(!seat.overlaps(sibling));
        }
        native.form.edge_label_bg = EdgeLabelBackground::Canvas;
        for backing in [
            SwimlaneLabelBacking::resolve(None, "#FFFFFF", true),
            SwimlaneLabelBacking::resolve(None, "transparent", false),
            SwimlaneLabelBacking::resolve(Some(&native), "", false),
        ] {
            assert_eq!(backing.footprint(text), text);
        }
    }

    #[test]
    fn reseats_only_the_label_whose_plate_hides_the_foreign_cubic() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let key = FlowchartEdgeKey::new(0);
        let segment = PathSeg::Cubic(CubicBez::new(
            (78.0, 0.0),
            (67.0, 17.0),
            (92.0, 34.0),
            (81.0, 52.0),
        ));
        let scene = Bvh::build(
            vec![Ink {
                bounds: segment.bounding_box().inflate(0.5, 0.5),
                kind: Obstacle::Shaft(FlowchartEdgeKey::new(1), segment, 0.5),
            }],
            |ink| spatial_bounds(ink.bounds),
        )
        .unwrap();
        let original = Rect::from_center_size((80.0, 24.0), (40.0, 20.0));
        let run = Line::new((0.0, 24.0), (160.0, 24.0));
        let room = Rect::new(0.0, 0.0, 160.0, 60.0);
        assert!(overlaps_ink(&scene, original, key, Check::Shaft, None, &work).unwrap());
        let (at, seat) = clear_seat(
            (key, original),
            &[run],
            room,
            (&scene, None),
            &[],
            &mut Vec::new(),
            &work,
        )
        .unwrap()
        .unwrap();
        assert_eq!(at.y, original.center().y);
        assert!(room.contains_rect(seat));
        assert!(!overlaps_ink(&scene, seat, key, Check::All, None, &work).unwrap());
    }
}
